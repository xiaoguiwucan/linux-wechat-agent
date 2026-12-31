//! A small, incremental projection of already-visible incoming messages.
//! Never writes the importer's DB, harvests private sessions, or replays
//! deliveries. The same title cannot be bound to two sources for automation.
use crate::{archive, directory, store::hash};
use chrono::{SecondsFormat, Utc};
use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    time::Duration,
};
#[path = "history.rs"]
mod history;
pub(super) use history::extraction_reservations;
pub(crate) use history::{binding, overlays};

pub(crate) const WORKSPACE: &str = "ai-memory/workspace_memory.sqlite";
const IMPORT: &str = "memory/wechat_memory.sqlite";
pub(crate) fn workspace_path(root: &Path) -> PathBuf {
    root.join(WORKSPACE)
}
pub(crate) fn workspace_id(title: &str) -> String {
    format!("ws_{}@chatroom", hash(&format!("workspace:group:{title}")))
}
pub(crate) fn record_uid(title: &str, seq: i64, at: i64) -> String {
    format!(
        "ws_{}",
        hash(&format!("workspace:record:{seq}:{at}:{title}"))
    )
}
pub(crate) fn is_workspace(chat: &str) -> bool {
    chat.strip_prefix("ws_")
        .and_then(|s| s.strip_suffix("@chatroom"))
        .is_some_and(|s| s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit()))
}
pub(crate) fn source_name(chat: &str) -> &'static str {
    if is_workspace(chat) {
        WORKSPACE
    } else {
        IMPORT
    }
}
pub(crate) fn source_path(root: &Path, chat: &str) -> PathBuf {
    root.join(source_name(chat))
}
pub(crate) fn active_id(root: &Path, title: &str) -> Result<String, String> {
    let Some(db) = archive::open(root, WORKSPACE)? else {
        return Ok(String::new());
    };
    let id = workspace_id(title);
    let active = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM workspace_progress p JOIN chats c ON c.username=p.chat
        WHERE p.chat=?1 AND c.display_name=?2 AND c.is_group=1 AND p.active=1)",
            params![id, title],
            |r| r.get::<_, bool>(0),
        )
        .map_err(|_| "工作台群组索引暂不可用")?;
    Ok(if active { id } else { String::new() })
}

fn workdir() -> PathBuf {
    std::env::var_os("WORKSPACE_DATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| "/data".into())
}

fn open(root: &Path) -> rusqlite::Result<Connection> {
    let db = Connection::open_with_flags(
        workspace_path(root),
        OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_CREATE
            | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    db.busy_timeout(Duration::from_secs(2))?;
    Ok(db)
}
pub(super) fn initialize(root: &Path) -> Result<(), String> {
    open(root)
        .and_then(|db| db.execute_batch(include_str!("projection.sql")))
        .map_err(|_| "初始化工作台消息库失败")?;
    if let Err(e) = refresh(root, &workdir(), Utc::now().timestamp()) {
        tracing::warn!(error=%e,"工作台记忆首次同步未完成，稍后重试");
    }
    Ok(())
}

fn refresh(root: &Path, dir: &Path, now: i64) -> Result<(), String> {
    let records = archive::open(dir, "workspace.sqlite3")?;
    let settings = history::settings(root, records.as_ref()).map_err(|_| "历史记忆设置读取失败")?;
    let bindings = settings
        .iter()
        .map(|(name, s)| (name.clone(), s.archive.clone()))
        .collect();
    let groups = directory::memory_groups(root, dir, &bindings)?;
    project(root, records.as_ref(), groups, settings, now)
        .map_err(|_| "工作台消息投影未完成".into())
}

pub(super) async fn watch() {
    let root = crate::runtime();
    let dir = workdir();
    loop {
        tokio::time::sleep(Duration::from_secs(3)).await;
        let (root, dir) = (root.clone(), dir.clone());
        if !matches!(
            tokio::task::spawn_blocking(move || refresh(&root, &dir, Utc::now().timestamp())).await,
            Ok(Ok(_))
        ) {
            tracing::warn!("工作台记录同步失败，一分钟后重试");
            tokio::time::sleep(Duration::from_secs(60)).await;
        }
    }
}

// Keep the workspace event log and delivery receipts on their original
// schedules. Only a verified group's incoming memory projection can opt in
// to a longer window. Older installations do not have config.rules yet.
fn retention(records: Option<&Connection>) -> rusqlite::Result<HashMap<String, i64>> {
    let mut overrides = HashMap::new();
    let Some(db) = records else {
        return Ok(overrides);
    };
    if !db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='config')",
        [],
        |r| r.get::<_, bool>(0),
    )? {
        return Ok(overrides);
    }
    let raw = db
        .query_row("SELECT v FROM config WHERE k='rules'", [], |r| {
            r.get::<_, String>(0)
        })
        .optional()?;
    if let Some(raw) = raw {
        let rules = serde_json::from_str::<Vec<serde_json::Value>>(&raw)
            .map_err(|_| rusqlite::Error::InvalidQuery)?;
        for rule in rules {
            let policy = &rule["policy"];
            if policy["recall_enabled"] == false {
                continue;
            }
            if let (Some(title), Some(days @ 31..=365)) =
                (rule["chat"].as_str(), policy["recall_days"].as_i64())
            {
                overrides.insert(title.to_owned(), days);
            }
        }
    }
    Ok(overrides)
}

fn project(
    root: &Path,
    records: Option<&Connection>,
    groups: std::collections::BTreeMap<String, Vec<String>>,
    mut settings: HashMap<String, history::Setting>,
    now: i64,
) -> rusqlite::Result<()> {
    let mut db = open(root)?;
    let stamp = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
    let extended = retention(records)?
        .into_iter()
        .filter(|(title, _)| groups.contains_key(title))
        .map(|(title, days)| (workspace_id(&title), days))
        .collect::<HashMap<_, _>>();
    let mut active = db
        .prepare("SELECT chat FROM workspace_progress WHERE active=1")?
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<std::collections::HashSet<_>>>()?;
    let top = match records {
        Some(c) => c.query_row("SELECT COALESCE(MAX(seq),0) FROM records", [], |r| {
            r.get::<_, i64>(0)
        })?,
        None => 0,
    };
    // Old, now ambiguous rooms stay available for inspection only.
    for (title, members) in groups {
        let id = workspace_id(&title);
        let cutoff = now - extended.get(&id).copied().unwrap_or(30) * 86400;
        active.remove(&id);
        let progress: Option<(i64, String, bool)> = db
            .query_row(
                "SELECT seq,roster,active FROM workspace_progress WHERE chat=?1",
                [&id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let fingerprint = hash(&members.join("\0"));
        if let Some(setting) = settings.get_mut(&title) {
            setting.verify(&members);
        }
        let roster_changed = progress.as_ref().is_none_or(|(_, s, _)| *s != fingerprint);
        let mut previous = progress.as_ref().map_or(0, |p| p.0);
        if records.is_some() && (previous > top || progress.as_ref().is_some_and(|p| !p.2)) {
            // A rebuilt log or a period of ambiguity is not a new conversation.
            previous = top;
        }
        if !roster_changed
            && progress
                .as_ref()
                .is_some_and(|p| p.2 && (p.0 == top || records.is_none()))
        {
            continue;
        }
        let mut incoming = Vec::new();
        let mut last = if records.is_some() { top } else { previous };
        if let Some(c) = records.filter(|_| previous < top) {
            let mut st=c.prepare("SELECT seq,at,sender,text FROM records WHERE chat=?1 AND seq>?2 AND seq<=?3
                AND kind='received' AND at>=?4 AND trim(sender)<>'' AND trim(text)<>'' ORDER BY seq LIMIT 512")?;
            incoming = st
                .query_map(params![title, previous, top, cutoff], |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                    ))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            if incoming.len() == 512 {
                last = incoming.last().unwrap().0
            }
        }
        let mut counts = HashMap::new();
        for member in &members {
            *counts.entry(member.to_lowercase()).or_insert(0) += 1;
        }
        let tx = db.transaction()?;
        tx.execute("INSERT INTO chats(username,display_name,is_group,message_table,source_message_db,updated_at)
            VALUES(?1,?2,1,'records','workspace',?3) ON CONFLICT(username) DO UPDATE SET display_name=excluded.display_name, is_group=1
            WHERE display_name<>excluded.display_name OR is_group<>1",params![id,title,stamp])?;
        if roster_changed {
            tx.execute("DELETE FROM chat_members WHERE chat_username=?1", [&id])?;
            for member in &members {
                if counts[&member.to_lowercase()] != 1 {
                    continue;
                }
                tx.prepare_cached("INSERT INTO chat_members(chat_username,member_username,display_name,group_nickname) VALUES(?1,?2,?2,?2)")?
                    .execute(params![id,member])?;
            }
        }
        for (seq, at, sender, body) in incoming {
            let sender = sender.trim();
            let from = sender.to_lowercase();
            if counts.get(&from).is_some_and(|n| *n > 1)
                || sender.is_empty()
                || sender.chars().any(char::is_control)
                || matches!(from.as_str(), "我" | "自己" | "me" | "you" | "系统消息")
            {
                continue;
            }
            let kind = match body.trim() {
                "[图片]" => "image",
                "[表情]" | "[动画表情]" => "sticker",
                "[视频]" => "video",
                "[语音]" => "voice",
                "[文件]" => "link_or_file",
                _ => "text",
            };
            let uid = record_uid(&title, seq, at);
            let content_hash = hash(&body);
            if let Some(source) = records
                .filter(|_| kind == "text" && settings.get(&title).is_some_and(|s| s.enabled))
            {
                history::prefer_live(&tx, source, &id, &title, (seq, at, sender, &body))?;
            }
            tx.prepare_cached("INSERT INTO messages(message_uid,chat_username,chat_display_name,message_table,source_message_db,
                local_id,create_time,type_label,source,message_content,content_sha256,ingested_at,sender_display_name)
                VALUES(?1,?2,?3,'records','workspace',?4,?5,?6,'',?7,?8,?9,?10) ON CONFLICT(message_uid) DO NOTHING")?
                .execute(params![uid,id,title,seq,at,kind,body,content_hash,stamp,sender])?;
        }
        tx.execute(
            "INSERT INTO workspace_progress(chat,seq,roster,active) VALUES(?1,?2,?3,1)
            ON CONFLICT(chat) DO UPDATE SET seq=excluded.seq,roster=excluded.roster,active=1",
            params![id, last, fingerprint],
        )?;
        tx.commit()?;
    }
    for id in active {
        db.execute("UPDATE workspace_progress SET active=0 WHERE chat=?1", [id])?;
    }
    if let Some(source) = records {
        let reset_chats = history::sync(&mut db, source, &settings, &extended, &stamp, now)?;
        if !reset_chats.is_empty() {
            let ai_path = root.join("ai-memory/ai_memory.sqlite");
            if ai_path.is_file() {
                if let Ok(ai) = Connection::open(ai_path) {
                    for chat_id in reset_chats {
                        let _ = ai.execute(
                            "DELETE FROM history_extract_cursors WHERE chat=?1",
                            [&chat_id],
                        );
                        let _ = ai.execute(
                            "DELETE FROM history_extract_retry WHERE chat=?1",
                            [&chat_id],
                        );
                    }
                }
            }
        }
        project_recovery(&mut db, source, &stamp, now)?;
    }
    let stored = db
        .prepare("SELECT chat,days FROM workspace_retention")?
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?
        .collect::<rusqlite::Result<HashMap<_, _>>>()?;
    let tx = db.transaction()?;
    if stored != extended {
        tx.execute("DELETE FROM workspace_retention", [])?;
        for (chat, days) in extended {
            tx.execute(
                "INSERT INTO workspace_retention(chat,days) VALUES(?1,?2)",
                params![chat, days],
            )?;
        }
    }
    // Keep explicitly stored images and user uploads for gallery and backup.
    tx.execute(
        "DELETE FROM messages WHERE create_time<?1 AND source_message_db='workspace'
        AND NOT EXISTS(SELECT 1 FROM workspace_retention w WHERE w.chat=messages.chat_username
                        AND messages.create_time>=?2-w.days*86400)
        AND NOT EXISTS (SELECT 1 FROM message_media mm WHERE mm.message_uid=messages.message_uid)",
        [now - 30 * 86400, now],
    )?;
    tx.commit()
}

// Recovered text is never inserted in the live workspace event stream. Keep
// an independent cursor so an idle group still receives its memory projection.
// The external importer's messages are already in their original source.
fn project_recovery(
    db: &mut Connection,
    source: &Connection,
    stamp: &str,
    now: i64,
) -> rusqlite::Result<()> {
    if !source.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='recovery_items')",
        [],
        |r| r.get::<_, bool>(0),
    )? {
        return Ok(());
    }
    let groups = db
        .prepare(
            "SELECT p.chat,c.display_name,COALESCE(r.seq,0)
        FROM workspace_progress p JOIN chats c ON c.username=p.chat
        LEFT JOIN workspace_recovery_progress r ON r.chat=p.chat WHERE p.active=1 AND c.is_group=1
        AND NOT EXISTS (SELECT 1 FROM workspace_history h WHERE h.chat=p.chat)",
        )?
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (id, title, cursor) in groups {
        let top = source.query_row(
            "SELECT COALESCE(MAX(seq),0) FROM recovery_items WHERE chat=?1",
            [&title],
            |r| r.get::<_, i64>(0),
        )?;
        if top == 0 || top == cursor {
            continue;
        }
        let mut history = source.prepare(
            "SELECT seq,uid,at,sender,body FROM recovery_items
            WHERE chat=?1 AND seq>?2 AND seq<=?3 AND at>=?4 AND source='pelorus'
            AND kind='text' AND evidence='preview_tail' AND status='recovered'
            AND trim(sender)<>'' AND trim(body)<>'' ORDER BY seq LIMIT 512",
        )?;
        let mut rows = history.query(params![
            title,
            if cursor > top { 0 } else { cursor },
            top,
            now - 30 * 86400
        ])?;
        let tx = db.transaction()?;
        let mut last = top;
        let mut n = 0;
        while let Some(row) = rows.next()? {
            let seq = row.get::<_, i64>(0)?;
            n += 1;
            if n == 512 {
                last = seq;
            }
            let uid = row.get::<_, String>(1)?;
            let at = row.get::<_, i64>(2)?;
            let sender = row.get::<_, String>(3)?;
            let body = row.get::<_, String>(4)?;
            if sender.chars().any(char::is_control)
                || matches!(sender.as_str(), "我" | "自己" | "Me" | "You" | "系统消息")
            {
                continue;
            }
            tx.prepare_cached("INSERT INTO messages(message_uid,chat_username,chat_display_name,message_table,source_message_db,
                local_id,create_time,type_label,source,message_content,content_sha256,ingested_at,sender_display_name)
                SELECT ?1,?2,?3,'recovery_items','workspace',?4,?5,'text','history',?6,?7,?8,?9
                WHERE NOT EXISTS(SELECT 1 FROM messages WHERE chat_username=?2 AND sender_display_name=?9
                    AND message_content=?6 AND create_time BETWEEN ?5-2 AND ?5+119)
                ON CONFLICT(message_uid) DO NOTHING")?
                .execute(params![uid,id,title,-seq,at,body,hash(&body),stamp,sender])?;
        }
        tx.execute(
            "INSERT INTO workspace_recovery_progress(chat,seq) VALUES(?1,?2)
            ON CONFLICT(chat) DO UPDATE SET seq=excluded.seq",
            params![id, last],
        )?;
        tx.commit()?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "history_tests.rs"]
mod history_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    pub(super) fn setup() -> (tempfile::TempDir, PathBuf, Connection) {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("workspace");
        for path in [
            &dir,
            &tmp.path().join("ai-memory"),
            &tmp.path().join("memory"),
        ] {
            std::fs::create_dir_all(path).unwrap();
        }
        open(tmp.path())
            .unwrap()
            .execute_batch(include_str!("projection.sql"))
            .unwrap();
        std::fs::write(dir.join("rosters.json"),json!({
            "groups":[{"chat":"值班群","member_count":4,"captured_at":"2026-12-29T12:10:00Z","complete":true,
                "members":["小王","小李","小李","小陈"]}],
            "known":{"值班群":4,"读书会":8}
        }).to_string()).unwrap();
        let log = Connection::open(dir.join("workspace.sqlite3")).unwrap();
        log.execute_batch("CREATE TABLE records(seq INTEGER PRIMARY KEY,chat TEXT,at INTEGER,kind TEXT,text TEXT,sender TEXT);
        INSERT INTO records VALUES
            (1,'值班群',100,'received','hello: 交接班','小王'),
            (2,'值班群',102,'received','同名成员不应用作记忆','小李'),
            (3,'值班群',103,'received','[图片]','小王'),
            (4,'值班群',104,'sent','己方发出的消息',''),
            (5,'值班群',105,'received','未知发送人',''),
            (6,'私聊',106,'received','不应该入库','小王'),
            (7,'读书会',107,'received','今天读了一本书','小王'),
            (8,'读书会',108,'draft','草稿不能入库','小王');").unwrap();
        (tmp, dir, log)
    }
    #[tokio::test]
    async fn recovery_projects_only_verified_history_in_an_idle_room() {
        let (tmp, dir, log) = setup();
        refresh(tmp.path(), &dir, 1000).unwrap();
        log.execute_batch(include_str!("../recovery/schema.sql"))
            .unwrap();
        for (id, evidence, status, kind) in [
            ("one", "preview_tail", "recovered", "text"),
            ("two", "unverified", "review", "text"),
            ("three", "preview_tail", "review", "text"),
            ("four", "preview_tail", "recovered", "image"),
        ] {
            log.execute("INSERT INTO recovery_items(uid,chat,at,sender,body,kind,source,evidence,status,mention,clock,created_at)
                VALUES(?1,'值班群',301,'小王',?1,?2,'pelorus',?3,?4,0,'08:41',302)",params![id,kind,evidence,status]).unwrap();
        }
        refresh(tmp.path(), &dir, 1000).unwrap();
        refresh(tmp.path(), &dir, 1001).unwrap();
        let db = open(tmp.path()).unwrap();
        let rows=db.prepare("SELECT sender_display_name,message_content FROM messages WHERE message_table='recovery_items'").unwrap()
            .query_map([],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?))).unwrap()
            .collect::<rusqlite::Result<Vec<_>>>().unwrap();
        assert_eq!(rows, vec![("小王".into(), "one".into())]);
    }

    #[tokio::test]
    async fn verified_groups_drive_history_without_an_imported_database() {
        let (tmp, dir, _) = setup();
        let root = tmp.path();
        refresh(root, &dir, 110).unwrap();
        refresh(root, &dir, 110).unwrap();
        assert!(!source_path(root, "").exists());
        let id = workspace_id("值班群");
        assert_eq!(active_id(root, "值班群").unwrap(), id);
        assert!(active_id(root, "私聊").unwrap().is_empty());
        let db = open(root).unwrap();
        let members = crate::lab::read_members_at(root, &id, 100).unwrap();
        assert_eq!(members.len(), 2);
        assert_eq!(
            db.query_row("SELECT COUNT(*) FROM messages", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            3
        );
        let image = db
            .query_row(
                "SELECT message_uid FROM messages WHERE type_label='image'",
                [],
                |r| r.get::<_, String>(0),
            )
            .unwrap();
        assert_eq!(image, record_uid("值班群", 3, 103));
        let archive = archive::Archive::new(root.to_path_buf());
        let summary = archive.overview().await.unwrap();
        assert_eq!(summary["workspace_messages"], 3);
        assert_eq!(summary["groups"], 2);
        let page = archive
            .search(json!({"kind":"messages","chat":"值班群"}))
            .await
            .unwrap();
        assert_eq!(page["items"].as_array().unwrap().len(), 2);
        assert_eq!(page["items"][1]["sender"], "小王");
        assert_eq!(page["items"][1]["text"], "hello: 交接班");
        assert!(!page.to_string().contains("读书会"));
        let imported = Connection::open(source_path(root, "")).unwrap();
        imported
            .execute_batch(
                "CREATE TABLE chats(username TEXT,display_name TEXT,is_group INTEGER);
            INSERT INTO chats VALUES('real@chatroom','值班群',1);",
            )
            .unwrap();
        refresh(root, &dir, 111).unwrap();
        assert!(active_id(root, "值班群").unwrap().is_empty());
        assert_eq!(active_id(root, "读书会").unwrap(), workspace_id("读书会"));
        assert_eq!(
            db.query_row(
                "SELECT COUNT(*) FROM messages WHERE chat_username=?1",
                [id],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            2
        );
    }

    #[test]
    fn recall_retention_extends_only_the_selected_projection() {
        let (tmp, dir, log) = setup();
        let root = tmp.path();
        refresh(root, &dir, 111).unwrap();
        log.execute_batch("CREATE TABLE config(k TEXT PRIMARY KEY,v TEXT)")
            .unwrap();
        let store = |enabled: bool| {
            let rules =
                json!([{"chat":"值班群","policy":{"recall_days":60,"recall_enabled":enabled}}]);
            log.execute(
                "INSERT OR REPLACE INTO config VALUES ('rules',?1)",
                [rules.to_string()],
            )
            .unwrap();
            refresh(root, &dir, 111 + 31 * 86400).unwrap();
            open(root)
                .unwrap()
                .query_row(
                    "SELECT count(*),coalesce(min(chat_display_name),'') FROM messages",
                    [],
                    |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)),
                )
                .unwrap()
        };
        assert_eq!(store(true), (2, "值班群".into()));
        assert_eq!(store(false), (0, "".into()));
    }

    #[test]
    fn expiry_never_erases_saved_media_or_creates_replays() {
        let (tmp, dir, _) = setup();
        let root = tmp.path();
        refresh(root, &dir, 111).unwrap();
        let db = open(root).unwrap();
        db.execute_batch("INSERT INTO message_media(message_uid,chat_username,local_id,media_type,status,updated_at)
            SELECT message_uid,chat_username,local_id,'image','ready','now' FROM messages WHERE type_label='image';").unwrap();
        refresh(root, &dir, 111 + 30 * 86400).unwrap();
        assert_eq!(
            db.query_row("SELECT COUNT(*) FROM messages", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            1
        );
        assert_eq!(
            db.query_row("SELECT COUNT(*) FROM message_media", [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            1
        );
    }

    #[test]
    fn extraction_uses_per_group_windows_and_backoff_without_losing_bursts() {
        let (tmp, dir, log) = setup();
        let root = tmp.path();
        refresh(root, &dir, 111).unwrap();
        let ai = Connection::open(root.join("ai-memory/ai_memory.sqlite")).unwrap();
        ai.execute_batch("CREATE TABLE native_cursors(chat TEXT PRIMARY KEY,seen INTEGER NOT NULL);
            CREATE TABLE extract_retry(chat TEXT PRIMARY KEY,failures INTEGER NOT NULL,until INTEGER NOT NULL);").unwrap();
        let cfg = json!({"min_new_messages":2,"limit":2});
        let pending = |now| super::super::pending(root, &cfg, now).unwrap();
        assert!(pending(111).is_empty());
        log.execute_batch(
            "INSERT INTO records VALUES
            (9,'值班群',112,'received','问题1','小王'),
            (10,'值班群',113,'received','问题2','小王'),
            (11,'值班群',114,'received','问题3','小王'),
            (12,'值班群',115,'received','问题4','小王'),
            (13,'读书会',116,'received','问题5','小王'),
            (14,'读书会',117,'received','问题6','小王');",
        )
        .unwrap();
        refresh(root, &dir, 119).unwrap();
        let rooms = pending(120);
        assert_eq!(rooms.len(), 2);
        let first = rooms
            .iter()
            .find(|r| r.chat == workspace_id("值班群"))
            .unwrap();
        let second = rooms
            .iter()
            .find(|r| r.chat == workspace_id("读书会"))
            .unwrap();
        let result = super::super::record_outcome;
        assert_eq!(result(root, first, false, 120).unwrap(), 180);
        assert_eq!(pending(125).len(), 1);
        result(root, second, true, 125).unwrap();
        assert!(pending(155).is_empty());
        assert_eq!(pending(300)[0].through, first.through);
        assert_eq!(result(root, first, false, 300).unwrap(), 360);
        assert!(pending(620).is_empty());
        result(root, first, true, 660).unwrap();
        let next = &pending(661)[0];
        assert_eq!(next.after, first.through);
        assert!(next.through > first.through);
        result(root, next, true, 662).unwrap();
        assert!(pending(663).is_empty());
    }
}
