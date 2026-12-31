//! Read-only views over the two application databases and the console event log.
//! Neither a missing database nor a first run should create or migrate a file.

use chrono::{DateTime, FixedOffset, SecondsFormat, Utc};
use regex::Regex;
use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use serde_json::{json, Value};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
    time::{Duration, Instant},
};
use tokio::sync::Semaphore;

const MEMORY: &str = "memory/wechat_memory.sqlite";
const AI: &str = "ai-memory/ai_memory.sqlite";
const EVENTS: &str = "agent-console/system_events.jsonl";
const SYNC: &str = "memory/sync_status.json";
const LOG_BYTES: u64 = 4 * 1024 * 1024;
const DB_ERROR: &str = "历史归档暂时不可读，请检查同步状态或稍后重试";
const LOG_ERROR: &str = "暂时无法读取系统日志";
const DAY: i64 = 86_400;
const OFFSET: i32 = 8 * 3600;

type Response = Result<Value, String>;

#[derive(Clone)]
pub struct Archive {
    root: PathBuf,
    readers: Arc<Semaphore>,
}

impl Archive {
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            readers: Arc::new(Semaphore::new(4)),
        }
    }

    async fn read(&self, f: impl FnOnce(&Path) -> Response + Send + 'static) -> Response {
        let slot = self
            .readers
            .clone()
            .try_acquire_owned()
            .map_err(|_| "归档查询繁忙，请稍后重试")?;
        let root = self.root.clone();
        tokio::task::spawn_blocking(move || {
            let _slot = slot;
            f(&root)
        })
        .await
        .map_err(|_| "归档查询中断")?
    }

    pub async fn overview(&self) -> Response {
        self.read(|root| summary(root, Utc::now().timestamp()))
            .await
    }

    pub async fn search(&self, query: Value) -> Response {
        let p = Page::parse(&query)?;
        let kind = field(&query, "kind", 16)?;
        let chat = field(&query, "chat", 256)?;
        self.read(move |root| search(root, &p, &kind, &chat)).await
    }

    pub async fn logs(&self, query: Value) -> Response {
        let p = Page::parse(&query)?;
        let level = field(&query, "level", 20)?;
        let source = field(&query, "source", 40)?;
        self.read(move |root| logs(root, &p, &level, &source)).await
    }
}

fn field(v: &Value, key: &str, max: usize) -> Result<String, String> {
    match &v[key] {
        Value::Null => Ok(String::new()),
        Value::String(s) if s.chars().count() <= max && !s.contains('\0') => {
            Ok(s.trim().to_owned())
        }
        _ => Err(format!("查询参数 {key} 无效")),
    }
}

struct Page {
    q: String,
    offset: usize,
    limit: usize,
}

impl Page {
    fn parse(query: &Value) -> Result<Self, String> {
        if !query.is_object() {
            return Err("查询参数必须为对象".into());
        }
        fn number(v: &Value, default: usize) -> Result<usize, String> {
            match v {
                Value::Null => Ok(default),
                Value::Number(n) => n
                    .as_u64()
                    .and_then(|n| n.try_into().ok())
                    .ok_or("分页参数无效".into()),
                Value::String(s) => s.parse().map_err(|_| "分页参数无效".into()),
                _ => Err("分页参数无效".into()),
            }
        }
        let offset = number(&query["offset"], 0)?;
        if offset > 10_000 {
            return Err("请缩小搜索范围后继续翻页".into());
        }
        Ok(Self {
            q: field(query, "q", 128)?,
            offset,
            limit: number(&query["limit"], 40)?.clamp(1, 100),
        })
    }

    fn result(&self, mut items: Vec<Value>, available: bool) -> Value {
        let has_more = items.len() > self.limit;
        items.truncate(self.limit);
        json!({"items":items, "has_more":has_more, "limit":self.limit,
               "offset":self.offset, "available":available})
    }
}

fn existing(root: &Path, name: &str) -> Result<Option<PathBuf>, &'static str> {
    let path = root.join(name);
    if path.parent().is_some_and(Path::is_symlink) || path.is_symlink() {
        return Err(DB_ERROR);
    }
    match path.metadata() {
        Ok(meta) if meta.is_file() => Ok(Some(path)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        _ => Err(DB_ERROR),
    }
}

pub(crate) fn open(root: &Path, name: &str) -> Result<Option<Connection>, String> {
    let Some(path) = existing(root, name)? else {
        return Ok(None);
    };
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .map_err(|_| DB_ERROR)?;
    conn.busy_timeout(Duration::from_millis(400))
        .map_err(|_| DB_ERROR)?;
    conn.execute_batch("PRAGMA query_only=ON; PRAGMA trusted_schema=OFF;")
        .map_err(|_| DB_ERROR)?;
    let deadline = Instant::now() + Duration::from_secs(2);
    conn.progress_handler(10_000, Some(move || Instant::now() >= deadline));
    Ok(Some(conn))
}

fn has(db: &Connection, table: &str) -> Result<bool, String> {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
        [table],
        |row| row.get(0),
    )
    .map_err(|_| DB_ERROR.into())
}

// The importer's chat table deliberately preserves older records. A newer
// snapshot can revoke a title even when no replacement rows were imported.
// Legacy archives and unselected titles have no identity row.
pub(crate) fn identity_ok(db: &Connection, title: &str, username: &str) -> bool {
    match has(db, "history_identity") {
        Ok(false) => true,
        Err(_) => false,
        Ok(true) => db
            .query_row(
                "SELECT count(*)=0 OR (count(*)=1 AND min(state)='verified'
             AND min(chat_username)=?2 AND ?2<>'') FROM history_identity WHERE title=?1",
                params![title, username],
                |r| r.get::<_, bool>(0),
            )
            .unwrap_or(false),
    }
}

// Read only the small list of managed titles. A missing source with no
// archived rows need not disable an unrelated, desktop-only group.
pub(crate) fn revoked_titles(db: &Connection) -> Result<std::collections::HashSet<String>, String> {
    let mut invalid = std::collections::HashSet::new();
    if !has(db, "history_identity")? {
        return Ok(invalid);
    }
    let mut stmt = db
        .prepare(
            "SELECT title FROM history_identity WHERE state NOT IN ('verified','missing')
        UNION
        SELECT i.title FROM chats c JOIN history_identity i ON i.title=trim(c.display_name)
        WHERE i.state<>'verified' OR i.chat_username<>c.username OR i.chat_username=''",
        )
        .map_err(|_| DB_ERROR)?;
    for name in stmt
        .query_map([], |r| r.get::<_, String>(0))
        .map_err(|_| DB_ERROR)?
    {
        invalid.insert(name.map_err(|_| DB_ERROR)?);
    }
    Ok(invalid)
}

fn iso(epoch: i64) -> String {
    DateTime::from_timestamp(epoch, 0)
        .map(|dt| {
            dt.with_timezone(&FixedOffset::east_opt(OFFSET).unwrap())
                .to_rfc3339_opts(SecondsFormat::Secs, false)
        })
        .unwrap_or_default()
}

fn sync(root: &Path, now: i64) -> (&'static str, String) {
    let status = existing(root, SYNC)
        .ok()
        .flatten()
        .and_then(|path| File::open(path).ok())
        .and_then(|file| serde_json::from_reader::<_, Value>(file.take(1024 * 1024)).ok())
        .unwrap_or(Value::Null);
    let finished = status["finished_at"]
        .as_str()
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|d| d.timestamp());
    let state = if status["state"] == "waiting_for_access" {
        "waiting_for_access"
    } else if status["state"] == "ambiguous_account" {
        "ambiguous_account"
    } else if status["state"] == "snapshot_changed" {
        "snapshot_changed"
    } else if status["state"] == "missing_source" {
        "missing_source"
    } else if status["state"] == "waiting_for_account" {
        "waiting_for_account"
    } else if status["state"] == "identity_pending" {
        "identity_pending"
    } else if status["ok"] == false {
        "error"
    } else if status["ok"] == true {
        let threshold =
            (status["interval_seconds"].as_f64().unwrap_or(5.) * 3.).clamp(300., 86_400.) as i64;
        match finished {
            Some(t) if now.saturating_sub(t) > threshold => "stale",
            Some(_) => "ok",
            None => "unknown",
        }
    } else {
        "unknown"
    };
    (state, finished.map(iso).unwrap_or_default())
}

pub(crate) fn visible_messages(db: &Connection, hidden: &str) -> rusqlite::Result<i64> {
    // Preserve SQLite's fast total count and use the chat index only for
    // those rooms that now have a canonical workspace projection.
    if hidden == "[]" {
        return db.query_row("SELECT COUNT(*) FROM messages", [], |r| r.get(0));
    }
    db.query_row(
        "SELECT (SELECT COUNT(*) FROM messages) - COUNT(*) FROM messages
        WHERE chat_username IN (SELECT value FROM json_each(?1))",
        [hidden],
        |r| r.get(0),
    )
}

fn summary(root: &Path, now: i64) -> Response {
    let linked = crate::maintenance::overlays(root).map_err(|_| DB_ERROR)?;
    let linked = json!(linked.keys().collect::<Vec<_>>()).to_string();
    let first = (now + OFFSET as i64).div_euclid(DAY) * DAY - OFFSET as i64 - 6 * DAY;
    let mut buckets = [0_i64; 7];
    let (mut chats, mut groups, mut messages, mut members, mut facts) =
        (0_i64, 0_i64, 0_i64, 0_i64, 0_i64);
    let mut ready = false;
    let mut workspace_messages = 0_i64;
    let mut workspace_groups = 0_i64;
    for path in [MEMORY, crate::maintenance::WORKSPACE] {
        let hidden = if path == MEMORY {
            linked.as_str()
        } else {
            "[]"
        };
        let Some(db) = open(root, path)? else {
            continue;
        };
        if has(&db, "chats")? {
            let (c, g): (i64, i64) = db
                .query_row(
                    "SELECT COUNT(*), COUNT(*) FILTER (WHERE is_group=1) FROM chats
                        WHERE ?1='[]' OR username NOT IN (SELECT value FROM json_each(?1))",
                    [hidden],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .map_err(|_| DB_ERROR)?;
            chats += c;
            groups += g;
            if path == crate::maintenance::WORKSPACE {
                workspace_groups = g;
                members = db
                    .query_row("SELECT COUNT(*) FROM chat_members", [], |r| {
                        r.get::<_, i64>(0)
                    })
                    .map_err(|_| DB_ERROR)?;
            }
        }
        if has(&db, "messages")? {
            let n = visible_messages(&db, hidden).map_err(|_| DB_ERROR)?;
            messages += n;
            if path == crate::maintenance::WORKSPACE {
                workspace_messages = db
                    .query_row(
                        "SELECT COUNT(*) FROM messages WHERE source_message_db='workspace'",
                        [],
                        |r| r.get::<_, i64>(0),
                    )
                    .map_err(|_| DB_ERROR)?;
            }
            let mut stmt = db
                .prepare(
                    "SELECT CAST((create_time - ?1) / 86400 AS INTEGER), COUNT(*)
                 FROM messages WHERE create_time >= ?1 AND create_time < ?2
                    AND (?3='[]' OR chat_username NOT IN (SELECT value FROM json_each(?3))) GROUP BY 1",
                )
                .map_err(|_| DB_ERROR)?;
            let mut rows = stmt
                .query(params![first, first + 7 * DAY, hidden])
                .map_err(|_| DB_ERROR)?;
            while let Some(row) = rows.next().map_err(|_| DB_ERROR)? {
                let day = row.get::<_, usize>(0).map_err(|_| DB_ERROR)?;
                if let Some(count) = buckets.get_mut(day) {
                    *count += row.get::<_, i64>(1).map_err(|_| DB_ERROR)?;
                }
            }
            ready |= path == MEMORY || workspace_groups > 0;
        }
    }
    if let Some(db) = open(root, AI)? {
        if has(&db, "ai_facts")? {
            facts = db
                .query_row("SELECT COUNT(*) FROM ai_facts", [], |r| r.get(0))
                .map_err(|_| DB_ERROR)?;
        }
        if has(&db, "chat_member_identity_map")? {
            members += db
                .query_row(
                    "SELECT COUNT(DISTINCT member_username) FROM chat_member_identity_map
                WHERE member_username <> ''",
                    [],
                    |r| r.get::<_, i64>(0),
                )
                .map_err(|_| DB_ERROR)?;
        }
    }
    let trend: Vec<_> = buckets
        .iter()
        .enumerate()
        .map(|(i, count)| {
            let day = iso(first + i as i64 * DAY);
            json!({"day":day.get(..10).unwrap_or_default(), "count":count})
        })
        .collect();
    let (sync_state, sync_time) = sync(root, now);
    Ok(
        json!({"ready":ready, "sync_state":sync_state, "sync_time":sync_time,
              "chats":chats, "groups":groups, "messages":messages, "members":members,
              "workspace_groups":workspace_groups,"workspace_messages":workspace_messages,
              "facts":facts, "today":buckets[6], "trend":trend}),
    )
}

// All three projections expose a small display record. Raw media, source XML,
// file paths, model evidence and debugging payloads stay in the original DB.
const MESSAGES: &str = "
    SELECT message_uid, chat_username, COALESCE(NULLIF(chat_display_name,''),chat_username),
           COALESCE(create_time,0), COALESCE(type_label,''),
           substr(COALESCE(NULLIF(message_content,''),compress_content,''),1,2400)
    FROM messages
    WHERE (?2='' OR message_content LIKE ?2 ESCAPE '!' OR compress_content LIKE ?2 ESCAPE '!')
      /*scope*/
    ORDER BY create_time DESC, local_id DESC, message_uid DESC LIMIT ?3 OFFSET ?4";

const CHATS: &str = "
    SELECT username, username, COALESCE(NULLIF(display_name,''),username),
           COALESCE((SELECT MAX(create_time) FROM messages WHERE chat_username=c.username),
                    sort_timestamp,last_timestamp,0), is_group,
           (SELECT COUNT(*) FROM messages WHERE chat_username=c.username)
    FROM chats c WHERE (?2='' OR display_name LIKE ?2 ESCAPE '!' OR username LIKE ?2 ESCAPE '!')
      /*scope*/
    ORDER BY 4 DESC, username LIMIT ?3 OFFSET ?4";

const FACTS: &str = "
    SELECT fact_id, COALESCE(chat_username,''), COALESCE(chat_username,''),
           COALESCE(NULLIF(last_seen_time,0),unixepoch(updated_at),0),
           substr(subject,1,180),substr(predicate,1,180),substr(object,1,1700),
           category,status,confidence
    FROM ai_facts WHERE (?2='' OR subject LIKE ?2 ESCAPE '!' OR predicate LIKE ?2 ESCAPE '!'
           OR object LIKE ?2 ESCAPE '!' OR category LIKE ?2 ESCAPE '!')
      /*scope*/
    ORDER BY 4 DESC, fact_id LIMIT ?3 OFFSET ?4";

fn chat_id(db: Option<&Connection>, query: &str) -> Result<String, String> {
    if let Some(db) = db {
        if !query.is_empty() && has(db, "chats")? {
            let mut stmt = db
                .prepare(
                    "SELECT username FROM chats WHERE username=?1 OR display_name=?1
                 ORDER BY username=?1 DESC LIMIT 2",
                )
                .map_err(|_| DB_ERROR)?;
            let mut rows = stmt.query([query]).map_err(|_| DB_ERROR)?;
            if let Some(row) = rows.next().map_err(|_| DB_ERROR)? {
                let id: String = row.get(0).map_err(|_| DB_ERROR)?;
                if id != query && !identity_ok(db, query, &id) {
                    return Err("所选群的最新归档身份不一致，已暂停按群名读取".into());
                }
                if id != query && rows.next().map_err(|_| DB_ERROR)?.is_some() {
                    return Err("会话名称重复，请从列表选择会话".into());
                }
                return Ok(id);
            }
        }
    }
    Ok(query.to_string())
}

fn message_parts(kind: &str, raw: &str) -> (String, String) {
    let (sender, body) = raw
        .split_once(':')
        .filter(|(id, body)| {
            !id.is_empty()
                && id.len() <= 200
                && id
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"_@-.".contains(&c))
                && (body.starts_with('\n') || body.starts_with('<'))
        })
        .unwrap_or(("", raw));
    let body = body.trim();
    let text = match kind {
        "image" => "[图片]",
        "video" => "[视频]",
        "voice" => "[语音]",
        "sticker" => "[表情]",
        "link_or_file" => "[链接或文件]",
        _ if body.starts_with('<') || body.contains('\0') => "[结构化消息]",
        _ if body.is_empty() => "[消息]",
        _ => body,
    };
    (sender.to_string(), text.chars().take(2000).collect())
}

fn search(root: &Path, p: &Page, kind: &str, chat: &str) -> Response {
    let local = crate::maintenance::WORKSPACE;
    let links = crate::maintenance::overlays(root).map_err(|_| DB_ERROR)?;
    if !chat.is_empty() {
        let primary = chat_id(open(root, MEMORY)?.as_ref(), chat)?;
        let projected = chat_id(open(root, local)?.as_ref(), chat)?;
        if primary != chat && projected != chat && links.get(&primary) != Some(&projected) {
            return Err("会话名称重复，请从列表选择会话".into());
        }
        let id = if let Some(id) = links.get(&primary) {
            id.clone()
        } else if primary != chat {
            primary
        } else {
            projected
        };
        return search_in(root, p, kind, &id, crate::maintenance::source_name(&id));
    }
    if kind == "facts" || existing(root, local).map_err(|_| DB_ERROR)?.is_none() {
        return search_in(root, p, kind, chat, MEMORY);
    }
    if existing(root, MEMORY).map_err(|_| DB_ERROR)?.is_none() {
        return search_in(root, p, kind, chat, local);
    }
    let query = Page {
        q: p.q.clone(),
        offset: 0,
        limit: p.offset + p.limit + 1,
    };
    let mut rows = vec![];
    let mut available = false;
    for source in [MEMORY, local] {
        let mut section = if source == MEMORY && !links.is_empty() {
            let hidden = json!(links.keys().collect::<Vec<_>>()).to_string();
            search_filtered(root, &query, kind, chat, source, &hidden)?
        } else {
            search_in(root, &query, kind, chat, source)?
        };
        available |= section["available"] == true;
        if let Some(items) = section["items"].as_array_mut() {
            rows.append(items);
        }
    }
    rows.sort_by(|a, b| b["time"].as_str().cmp(&a["time"].as_str()));
    Ok(p.result(rows.into_iter().skip(p.offset).collect(), available))
}

fn search_in(root: &Path, p: &Page, kind: &str, chat: &str, file: &str) -> Response {
    search_filtered(root, p, kind, chat, file, "[]")
}

fn search_filtered(
    root: &Path,
    p: &Page,
    kind: &str,
    chat: &str,
    file: &str,
    hidden: &str,
) -> Response {
    let (db_name, table, sql) = match kind {
        "" | "messages" => (file, "messages", MESSAGES),
        "chats" => (file, "chats", CHATS),
        "facts" => (AI, "ai_facts", FACTS),
        _ => return Err("不支持的归档类型".into()),
    };
    let Some(db) = open(root, db_name)? else {
        return Ok(p.result(vec![], false));
    };
    if !has(&db, table)? || (table == "chats" && !has(&db, "messages")?) {
        return Ok(p.result(vec![], false));
    }
    let scope = chat;
    let pattern = if p.q.is_empty() {
        String::new()
    } else {
        format!(
            "%{}%",
            p.q.replace('!', "!!").replace('%', "!%").replace('_', "!_")
        )
    };
    // Omitting the predicate completely for all-chat searches lets SQLite use
    // idx_messages_chat_time for a single chat, even on a large history.
    let filter = match (scope.is_empty(), table) {
        (true, _) => "",
        (false, "chats") => "AND username=?1",
        _ => "AND chat_username=?1",
    };
    let key = if table == "chats" {
        "username"
    } else {
        "chat_username"
    };
    let mut sql = sql.replace(
        "/*scope*/",
        &format!("{filter} AND (?5='[]' OR {key} NOT IN (SELECT value FROM json_each(?5)))"),
    );
    if table == "messages" && file == crate::maintenance::WORKSPACE {
        sql = sql.replace(
            "FROM messages",
            ",sender_display_name,message_table FROM messages",
        );
    }
    let mut stmt = db.prepare(&sql).map_err(|_| DB_ERROR)?;
    let rows = stmt
        .query_map(
            params![scope, pattern, p.limit + 1, p.offset, hidden],
            |r| {
                let id: String = r.get(0)?;
                let chat_id: String = r.get(1)?;
                let chat: String = r.get(2)?;
                let timestamp: i64 = r.get(3)?;
                let mut item = json!({"id":id,"chat_id":chat_id,"chat":chat,
            "time":if timestamp>0 {iso(timestamp)} else {String::new()}, "sender":""});
                match table {
                    "chats" => {
                        item["text"] = json!(chat);
                        item["group"] = json!(r.get::<_, bool>(4)?);
                        item["message_count"] = json!(r.get::<_, i64>(5)?);
                    }
                    "ai_facts" => {
                        let (subject, predicate, object): (String, String, String) =
                            (r.get(4)?, r.get(5)?, r.get(6)?);
                        item["text"] = json!(format!("{subject} {predicate} {object}"));
                        item["sender"] = json!(subject);
                        item["category"] = json!(r.get::<_, String>(7)?);
                        item["status"] = json!(r.get::<_, String>(8)?);
                        item["confidence"] = json!(r.get::<_, f64>(9)?);
                    }
                    _ => {
                        let label: String = r.get(4)?;
                        let raw = r.get::<_, String>(5)?;
                        let (sender, text) = if file == crate::maintenance::WORKSPACE {
                            item["source"] = json!(match r.get::<_, String>(7)?.as_str() {
                                "history_items" | "recovery_items" => "history",
                                _ => "workspace",
                            });
                            (r.get::<_, String>(6)?, raw.chars().take(2000).collect())
                        } else {
                            message_parts(&label, &raw)
                        };
                        item["kind"] = json!(label);
                        item["sender"] = json!(sender);
                        item["text"] = json!(text);
                    }
                }
                Ok(item)
            },
        )
        .map_err(|_| DB_ERROR)?;
    let mut items = rows
        .collect::<rusqlite::Result<Vec<Value>>>()
        .map_err(|_| DB_ERROR)?;
    // Optional identity lookups use each group's primary key. Never substitute
    // a nickname from a different chat, even when the sender ID is identical.
    if !items.is_empty() && table == "messages" {
        if let Some(users) = open(root, AI).ok().flatten() {
            if let Ok(mut stmt) = users.prepare(
                "SELECT COALESCE(NULLIF(group_nickname,''),NULLIF(remark,''),NULLIF(nickname,''),member_username)
                 FROM chat_member_identity_map WHERE chat_username=?1 AND member_username=?2"
            ) {
                for row in &mut items {
                    if let (Some(group),Some(sender)) = (row["chat_id"].as_str(),row["sender"].as_str().filter(|s| !s.is_empty())) {
                        if let Ok(nickname) = stmt.query_row([group,sender],|r| r.get::<_,String>(0)) {
                            row["sender"] = json!(nickname);
                        }
                    }
                }
            }
        }
    }
    if db_name == AI {
        for name_db in [MEMORY, crate::maintenance::WORKSPACE] {
            let Some(db) = open(root, name_db)? else {
                continue;
            };
            if has(&db, "chats")? {
                let mut stmt = db
                    .prepare("SELECT display_name FROM chats WHERE username=? AND display_name<>''")
                    .map_err(|_| DB_ERROR)?;
                for row in &mut items {
                    if let Some(name) = stmt
                        .query_row([row["chat_id"].as_str()], |r| r.get::<_, String>(0))
                        .optional()
                        .map_err(|_| DB_ERROR)?
                    {
                        row["chat"] = json!(name);
                    }
                }
            }
        }
    }
    Ok(p.result(items, true))
}

fn public_message(text: &str) -> String {
    static SENSITIVE: OnceLock<Regex> = OnceLock::new();
    let sensitive = SENSITIVE.get_or_init(|| Regex::new(
        r"(?i)(authorization|api[-_ ]?key|access[_-]?token|token|bearer|password|secret|cookie|sk-[a-z0-9]|https?://|密码|口令|密钥)"
    ).unwrap());
    if sensitive.is_match(text) {
        "日志包含敏感信息，已隐藏".into()
    } else {
        text.chars().take(360).collect()
    }
}

fn logs(root: &Path, page: &Page, level: &str, source: &str) -> Response {
    let Some(path) = existing(root, EVENTS).map_err(|_| LOG_ERROR)? else {
        return Ok(page.result(vec![], false));
    };
    let mut file = File::open(path).map_err(|_| LOG_ERROR)?;
    let size = file.metadata().map_err(|_| LOG_ERROR)?.len();
    let start = size.saturating_sub(LOG_BYTES);
    file.seek(SeekFrom::Start(start)).map_err(|_| LOG_ERROR)?;
    let mut bytes = Vec::new();
    file.take(size - start)
        .read_to_end(&mut bytes)
        .map_err(|_| LOG_ERROR)?;
    let mut lines = bytes.split(|&b| b == b'\n');
    if start > 0 {
        // The tail may start halfway through a JSON object.
        lines.next();
    }
    let term = page.q.to_lowercase();
    let mut items = Vec::new();
    let mut skip = page.offset;
    for line in lines
        .rev()
        .filter(|line| !line.is_empty() && line.len() <= 64 * 1024)
    {
        let Ok(event) = serde_json::from_slice::<Value>(line) else {
            continue;
        };
        let Some(msg) = event["message"].as_str() else {
            continue;
        };
        let category = event["category"].as_str().unwrap_or("system");
        let severity = event["level"].as_str().unwrap_or("info");
        if (!level.is_empty() && level != "all" && level != severity)
            || (!source.is_empty() && source != "all" && source != category)
        {
            continue;
        }
        let text = if category == "memory"
            && event["error"] == "no messages found"
            && msg == "自动记忆抽取失败"
        {
            "旧版自动抽取时没有可读消息，未生成记忆".to_string()
        } else {
            public_message(msg)
        };
        if !term.is_empty()
            && !text.to_lowercase().contains(&term)
            && !category.to_lowercase().contains(&term)
        {
            continue;
        }
        if skip > 0 {
            skip -= 1;
            continue;
        }
        let time = event["epoch"]
            .as_i64()
            .or_else(|| {
                let raw = event["created_at"]
                    .as_str()
                    .or_else(|| event["timestamp"].as_str())?;
                DateTime::parse_from_rfc3339(raw)
                    .ok()
                    .map(|dt| dt.timestamp())
            })
            .map(iso)
            .unwrap_or_default();
        // Error responses, stack traces, source messages and details may all
        // contain credentials. Only project public event fields.
        let level = match severity {
            "success" | "error" | "warning" | "debug" => severity,
            _ => "info",
        };
        let source = if category.len() <= 40
            && category
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_')
        {
            category
        } else {
            "system"
        };
        items.push(json!({"time":time,"level":level,"source":source,"text":text}));
        if items.len() > page.limit {
            break;
        }
    }
    let mut result = page.result(items, true);
    result["tail_limited"] = json!(start > 0);
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::{tempdir, TempDir};

    fn fixtures() -> (TempDir, Archive, i64) {
        let dir = tempdir().unwrap();
        let root = dir.path();
        for folder in ["memory", "ai-memory", "agent-console"] {
            fs::create_dir(root.join(folder)).unwrap();
        }
        let day = DateTime::parse_from_rfc3339("2026-09-01T00:00:00+08:00")
            .unwrap()
            .timestamp();
        let memory = Connection::open(root.join(MEMORY)).unwrap();
        memory
            .execute_batch(
                "
            CREATE TABLE chats(username TEXT PRIMARY KEY, display_name TEXT, is_group INTEGER,
                sort_timestamp INTEGER,last_timestamp INTEGER);
            CREATE TABLE messages(message_uid TEXT, chat_username TEXT, chat_display_name TEXT,
                type_label TEXT, create_time INTEGER, local_id INTEGER,
                message_content TEXT, compress_content TEXT);
            CREATE INDEX idx_messages_chat_time ON messages(chat_username,create_time,local_id);
            INSERT INTO chats VALUES ('g1','演示甲',1,0,0), ('g2','演示乙',1,0,0),
                ('p1','同名',0,0,0), ('p2','同名',0,0,0);",
            )
            .unwrap();
        for (id, chat, delta, kind, body) in [
            (1, "g1", -6 * DAY - 1, "text", "最早"),
            (2, "g1", -6 * DAY, "image", "u1:<msg raw='sensitive'/>"),
            (3, "g1", -1, "text", "u1:\n上周"),
            (4, "g1", 0, "text", "u1:\n中文 20%_!"),
            (5, "g2", 0, "text", "u1:\n明天"),
            (6, "g1", DAY, "text", "未来"),
        ] {
            memory
                .execute(
                    "INSERT INTO messages SELECT ?1,?2,display_name,?3,?4,?5,?6,NULL
                FROM chats WHERE username=?2",
                    params![id.to_string(), chat, kind, day + delta, id, body],
                )
                .unwrap();
        }
        let ai = Connection::open(root.join(AI)).unwrap();
        ai.execute_batch("
            CREATE TABLE ai_facts(fact_id TEXT,chat_username TEXT,subject TEXT,predicate TEXT,object TEXT,
                category TEXT,status TEXT,confidence REAL,last_seen_time INTEGER,updated_at TEXT);
            INSERT INTO ai_facts VALUES('f1','g1','小鱼','喜欢','春天','爱好','active',0.8,0,'2026-09-01T00:00:00Z');
            CREATE TABLE chat_member_identity_map(chat_username TEXT,member_username TEXT,
                group_nickname TEXT, remark TEXT,nickname TEXT, PRIMARY KEY(chat_username,member_username));
            INSERT INTO chat_member_identity_map VALUES ('g1','u1','小鱼','',''),('g2','u1','同一人','','');"
        ).unwrap();
        let app = Archive::new(root.to_owned());
        (dir, app, day)
    }

    #[tokio::test]
    async fn no_database_or_log_creation_on_first_visit() {
        let dir = tempdir().unwrap();
        let app = Archive::new(dir.path().to_owned());
        let result = app.overview().await.unwrap();
        assert_eq!(result["ready"], false);
        assert_eq!(result["sync_state"], "unknown");
        assert_eq!(result["trend"].as_array().unwrap().len(), 7);
        for page in [app.search(json!({})).await, app.logs(json!({})).await] {
            let page = page.unwrap();
            assert_eq!(page["items"], json!([]));
            assert_eq!(page["available"], false);
        }
        assert!(fs::read_dir(dir.path()).unwrap().next().is_none());
    }

    #[test]
    fn local_days_are_half_open_and_sync_is_independent() {
        let (dir, _, day) = fixtures();
        fs::write(
            dir.path().join(SYNC),
            br#"{"state":"waiting_for_account","ok":false}"#,
        )
        .unwrap();
        let v = summary(dir.path(), day + 10).unwrap();
        assert_eq!(v["sync_state"], "waiting_for_account");
        assert_eq!(v["messages"], 6);
        assert_eq!(v["chats"], 4);
        assert_eq!(v["groups"], 2);
        assert_eq!(v["members"], 1);
        assert_eq!(v["facts"], 1);
        assert_eq!(v["trend"][0], json!({"day":"2026-08-26","count":1}));
        assert_eq!(v["trend"][5], json!({"day":"2026-08-31","count":1}));
        assert_eq!(v["trend"][6], json!({"day":"2026-09-01","count":2}));
        assert_eq!(v["today"], 2);
        fs::write(
            dir.path().join(SYNC),
            br#"{"ok":true,"finished_at":"2026-08-31T16:00:00Z"}"#,
        )
        .unwrap();
        assert_eq!(sync(dir.path(), day + 3).0, "ok");
        assert_eq!(sync(dir.path(), day + 400).0, "stale");
    }

    #[tokio::test]
    async fn messages_use_scoped_names_bound_parameters_and_stable_pages() {
        let (_dir, app, _) = fixtures();
        let first = app.search(json!({"limit":"2"})).await.unwrap();
        assert_eq!(first["has_more"], true);
        assert_eq!(first["items"][1]["sender"], "同一人");
        let second = app.search(json!({"offset":"2","limit":2})).await.unwrap();
        assert_eq!(second["items"][0]["sender"], "小鱼");
        let exact = app
            .search(json!({"chat":"演示甲","q":"%_!"}))
            .await
            .unwrap();
        assert_eq!(exact["items"].as_array().unwrap().len(), 1);
        assert_eq!(exact["items"][0]["text"], "中文 20%_!");
        assert_eq!(exact["items"][0]["time"], "2026-09-01T00:00:00+08:00");
        let img = app.search(json!({"chat":"g1","q":"<msg"})).await.unwrap();
        assert_eq!(img["items"][0]["text"], "[图片]");
        assert!(!img.to_string().contains("sensitive"));
        assert_eq!(
            app.search(json!({"q":"' OR 1=1 --"})).await.unwrap()["items"],
            json!([])
        );
        assert!(app.search(json!({"chat":"同名"})).await.is_err());
    }

    #[tokio::test]
    async fn chats_and_facts_use_display_names() {
        let (_dir, app, _) = fixtures();
        let c = app
            .search(json!({"kind":"chats","q":"演示甲"}))
            .await
            .unwrap();
        assert_eq!(c["items"][0]["message_count"], 5);
        assert_eq!(c["items"][0]["group"], true);
        let f = app
            .search(json!({"kind":"facts","q":"春天","chat":"演示甲"}))
            .await
            .unwrap();
        assert_eq!(f["items"][0]["chat"], "演示甲");
        assert_eq!(f["items"][0]["text"], "小鱼 喜欢 春天");
        assert_eq!(f["items"][0]["time"], "2026-09-01T08:00:00+08:00");
    }

    #[tokio::test]
    async fn bounded_query_and_database_errors_do_not_expose_paths() {
        let (dir, app, _) = fixtures();
        for q in [
            json!({"q":"a".repeat(129)}),
            json!({"offset":-1}),
            json!({"offset":10001}),
            json!({"limit":"x"}),
            json!({"kind":"raw"}),
        ] {
            assert!(app.search(q).await.is_err());
        }
        assert_eq!(
            app.search(json!({"limit":10000})).await.unwrap()["limit"],
            100
        );
        fs::write(dir.path().join(MEMORY), b"not a database").unwrap();
        assert_eq!(app.overview().await.unwrap_err(), DB_ERROR);
    }

    #[tokio::test]
    async fn tail_filters_before_pagination_and_never_projects_debug_details() {
        let (dir, app, _) = fixtures();
        let mut bytes = vec![b'x'; LOG_BYTES as usize + 1];
        bytes.push(b'\n');
        for (i, msg) in ["读取状态", "API_KEY=test-sensitive", "状态正常"]
            .iter()
            .enumerate()
        {
            let event = json!({"message":msg,"epoch":1000+i,"category":"llm","level":"warning",
                "error":"sensitive","details":{"token":"sensitive"},"source_text":"sensitive"});
            bytes.extend_from_slice(event.to_string().as_bytes());
            bytes.push(b'\n');
        }
        bytes.extend_from_slice(b"{\"message\":");
        fs::write(dir.path().join(EVENTS), bytes).unwrap();
        let page = app
            .logs(json!({"level":"warning","limit":"2"}))
            .await
            .unwrap();
        assert_eq!(page["tail_limited"], true);
        assert_eq!(page["has_more"], true);
        assert_eq!(page["items"][0]["text"], "状态正常");
        assert!(!page.to_string().contains("sensitive"));
        let older = app
            .logs(json!({"source":"llm","offset":1,"q":"状态"}))
            .await
            .unwrap();
        assert_eq!(older["items"][0]["text"], "读取状态");
        assert_eq!(older["has_more"], false);
        assert_eq!(
            app.logs(json!({"level":"error"})).await.unwrap()["items"],
            json!([])
        );
    }
}
