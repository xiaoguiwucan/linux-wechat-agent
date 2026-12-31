//! Group directory. Never infer a group from a sidebar row, join two rooms
//! on partial names or turn observed senders into a "complete" roster.
use crate::{
    archive, lab, native_admin,
    store::{hash, Rule},
    workspace::text,
    App,
};
use chrono::{DateTime, SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::Mutex,
    time::Duration,
};

type R<T> = Result<T, String>;
const BROKEN: &str = "名单快照不可读，已保留原文件";
const AMBIGUOUS: &str = "同名会话无法区分，请先在微信中确认群名唯一";
const LIMIT: usize = 5000;
const DB: &str = "memory/wechat_memory.sqlite";
static ROSTER_LOCK: Mutex<()> = Mutex::new(());

mod automatic;
mod discovery;
pub(crate) use automatic::{available, refresh, refresh_locked, watch};
pub(crate) use discovery::{due_rooms, ingest, refresh_secs};

fn workspace() -> PathBuf {
    std::env::var_os("WORKSPACE_DATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| "/data".into())
}

fn valid(s: &str) -> bool {
    !s.is_empty() && s.trim() == s && s.chars().count() <= 256 && !s.chars().any(char::is_control)
}

// Private on-disk format. Do not keep full desktop payloads, previews,
// message bodies or raw archive identities in the snapshot.
#[derive(Deserialize, Serialize)]
#[serde(untagged)]
enum Label {
    Raw(String),
    Named { name: String },
}
impl Label {
    fn name(&self) -> &str {
        match self {
            Self::Raw(s) | Self::Named { name: s } => s,
        }
    }
}
#[derive(Deserialize, Serialize)]
struct Snapshot {
    chat: String,
    member_count: usize,
    captured_at: String,
    complete: bool,
    // Keep the last complete snapshot even if the count briefly drops
    // then returns to the old value before we can inspect the new list.
    #[serde(default)]
    invalidated: bool,
    members: Vec<Label>,
}
#[derive(Deserialize, Serialize, Default)]
struct Snapshots {
    groups: Vec<Snapshot>,
    // A verified room remains in the directory even if the panel is not
    // available yet. Do not mark a previous roster current on a count change.
    #[serde(default)]
    known: BTreeMap<String, usize>,
    // A trusted directory may list titles without counts. Keep older readers
    // compatible: never invent a count or write a null into `known`.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    uncounted: BTreeSet<String>,
}

impl Snapshots {
    fn note_count(&mut self, chat: &str, count: usize) -> bool {
        self.uncounted.remove(chat);
        let previous = self.known.insert(chat.to_owned(), count);
        if previous == Some(count) {
            return false;
        }
        if let Some(old) = self.groups.iter_mut().find(|s| s.chat == chat) {
            old.invalidated |= old.member_count != count || previous.is_some();
        }
        true
    }

    fn replace(&mut self, chat: &str, members: Vec<String>, count: usize, at: &str) {
        self.note_count(chat, count);
        self.groups.retain(|g| g.chat != chat);
        self.groups.push(Snapshot {
            chat: chat.into(),
            member_count: count,
            complete: members.len() == count,
            invalidated: false,
            captured_at: at.to_owned(),
            members: members
                .into_iter()
                .map(|name| Label::Named { name })
                .collect(),
        });
    }
}

fn read_snapshots(path: &Path) -> R<Snapshots> {
    if path.parent().is_some_and(Path::is_symlink) {
        return Err(BROKEN.into());
    }
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Snapshots::default()),
        Ok(meta) if meta.is_file() => {}
        _ => return Err(BROKEN.into()),
    }
    let value = native_admin::load_json(path).map_err(|_| BROKEN)?;
    let snapshots: Snapshots = serde_json::from_value(value).map_err(|_| BROKEN)?;
    if snapshots
        .known
        .iter()
        .any(|(chat, count)| !valid(chat) || !(1..=LIMIT).contains(count))
        || snapshots.uncounted.iter().any(|name| !valid(name))
    {
        return Err(BROKEN.into());
    }
    let mut names = HashSet::new();
    for row in &snapshots.groups {
        if !names.insert(&row.chat)
            || !valid(&row.chat)
            || row.members.is_empty()
            || row.members.len() > row.member_count
            || row.member_count > LIMIT
            || row.members.iter().any(|m| !valid(m.name()))
            || DateTime::parse_from_rfc3339(&row.captured_at).is_err()
        {
            return Err(BROKEN.into());
        }
    }
    Ok(snapshots)
}

/// Neither a preview nor a desktop notification can distinguish two
/// different members with the same display name. A partial roster can
/// prove a collision, but never prove uniqueness.
pub(crate) fn ambiguous_sender(chat: &str, sender: &str) -> bool {
    let Some(roster) = read_snapshots(&workspace().join("rosters.json"))
        .ok()
        .and_then(|s| s.groups.into_iter().find(|g| g.chat == chat))
    else {
        return false;
    };
    let name = sender.trim().to_lowercase();
    roster
        .members
        .iter()
        .filter(|m| m.name().to_lowercase() == name)
        .nth(1)
        .is_some()
}

/// Only rooms established by a trusted directory or a verified desktop
/// roster. Rules, sidebar hints and raw message rows cannot create a room.
pub(crate) fn memory_groups(
    root: &Path,
    dir: &Path,
    bindings: &std::collections::HashMap<String, String>,
) -> R<BTreeMap<String, Vec<String>>> {
    let mut archive = index(root)?;
    if !bindings.is_empty() {
        if let Some(db) = archive::open(root, DB)? {
            for (title, id) in bindings {
                if !id.is_empty() && !archive::identity_ok(&db, title, id) {
                    archive.revoked.insert(title.clone());
                }
            }
        }
    }
    let saved = read_snapshots(&dir.join("rosters.json"))?;
    let mut groups = BTreeMap::new();
    // A pinned id can bring an existing workspace group and its unique
    // archive together. A shared label, duplicates and private chats cannot.
    for (title, id) in bindings {
        if id.ends_with("@chatroom")
            && !crate::maintenance::is_workspace(id)
            && archive
                .groups
                .get(title)
                .is_some_and(|ids| ids.len() == 1 && &ids[0] == id)
            && !archive.private.contains(title)
            && !archive.revoked.contains(title)
            && !crate::discovery::ambiguous(title)
        {
            groups.insert(title.clone(), vec![]);
        }
    }
    for title in saved
        .known
        .keys()
        .chain(saved.uncounted.iter())
        .chain(saved.groups.iter().map(|g| &g.chat))
    {
        if archive.private.contains(title)
            || archive.revoked.contains(title)
            // A trusted desktop room may continue working while the
            // importer verifies its first id, or in desktop-only mode.
            // Without a pin it may not alias or read that native group.
            || archive.groups.get(title).is_some_and(|ids| {
                ids.len()!=1 || !bindings.get(title).is_some_and(String::is_empty)
            })
            || bindings.get(title).is_some_and(|id| {
                !id.is_empty() && archive.groups.values().any(|ids| ids.contains(id))
            })
            || crate::discovery::ambiguous(title)
        {
            continue;
        }
        groups.insert(title.clone(), vec![]);
    }
    for row in saved.groups {
        if let Some(members) = groups.get_mut(&row.chat) {
            if !row.invalidated
                && row.complete
                && row.members.len() == row.member_count
                && saved
                    .known
                    .get(&row.chat)
                    .is_none_or(|n| *n == row.member_count)
            {
                *members = row.members.iter().map(|m| m.name().to_owned()).collect();
            }
        }
    }
    Ok(groups)
}

fn unique(root: &Path, chat: &str) -> R<()> {
    if let Some(db) = archive::open(root, DB)? {
        if has_chats(&db)? {
            let (same,private): (usize,usize) = db
                .query_row(
                    "SELECT count(*), count(*) FILTER (WHERE coalesce(is_group,0)<>1 AND
                     coalesce(username,'') NOT LIKE '%@chatroom') FROM chats WHERE trim(display_name)=?1",
                    [chat],
                    |r| Ok((r.get(0)?,r.get(1)?)),
                )
                .map_err(|_| "无法核对同名群")?;
            if same > 1 || private > 0 || archive::revoked_titles(&db)?.contains(chat) {
                return Err(AMBIGUOUS.into());
            }
        }
    }
    Ok(())
}

fn persist(path: &Path, all: &Snapshots) -> R<()> {
    let data = serde_json::to_value(all).map_err(|_| "无法序列化成员名单")?;
    native_admin::atomic_save(path, &data)
        .map_err(|_| "群成员名单保存失败，请检查工作台数据目录".into())
}

// No two overlapping Pelorus captures may lose each other's saved group.
// Hold the lock only while merging and atomically replacing a local file.
fn save_at(
    root: &Path,
    dir: &Path,
    chat: &str,
    members: Vec<String>,
    member_count: usize,
) -> R<Value> {
    let loaded = members.len();
    if !valid(chat)
        || loaded == 0
        || loaded > member_count
        || member_count > LIMIT
        || members.iter().any(|s| !valid(s))
    {
        return Err("群名、成员或人数不一致，原名单未更新".into());
    }
    unique(root, chat)?;
    let _guard = ROSTER_LOCK.lock().map_err(|_| "名单保存中断")?;
    let path = dir.join("rosters.json");
    let mut all = read_snapshots(&path)?;
    let complete = loaded == member_count;
    if !complete
        && all.groups.iter().any(|g| {
            g.chat == chat
                && (g.complete || (g.member_count == member_count && g.members.len() > loaded))
        })
    {
        return Err(format!(
            "微信只载入 {loaded}/{member_count} 位成员，已保留上次名单"
        ));
    }
    let captured_at = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
    all.replace(chat, members, member_count, &captured_at);
    persist(&path, &all)?;
    Ok(
        json!({"ok":true,"member_count":member_count,"loaded_count":loaded,
        "complete":complete,"captured_at":captured_at}),
    )
}

async fn save_roster(chat: &str, members: Vec<String>, member_count: usize) -> R<Value> {
    let name = chat.to_owned();
    tokio::task::spawn_blocking(move || {
        save_at(
            &crate::runtime(),
            &workspace(),
            &name,
            members,
            member_count,
        )
    })
    .await
    .map_err(|_| "群成员名单保存中断")?
}

fn has_chats(db: &rusqlite::Connection) -> R<bool> {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='chats')",
        [],
        |r| r.get(0),
    )
    .map_err(|_| "无法读取历史群组".into())
}

#[derive(Default)]
struct Index {
    // Duplicate display names must keep their immutable archive ids. Never
    // associate a title-bound live rule or capture with one of them.
    groups: BTreeMap<String, Vec<String>>,
    private: HashSet<String>,
    revoked: HashSet<String>,
}
fn index(root: &Path) -> R<Index> {
    let mut index = Index::default();
    let Some(db) = archive::open(root, DB)? else {
        return Ok(index);
    };
    if !has_chats(&db)? {
        return Ok(index);
    }
    index.revoked = archive::revoked_titles(&db)?;
    // The directory does not touch the message table or aggregate history.
    let mut statement = db
        .prepare("SELECT username,coalesce(display_name,''),coalesce(is_group,0) FROM chats")
        .map_err(|_| "无法读取历史群组")?;
    let chats = statement
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
            ))
        })
        .map_err(|_| "无法读取历史群组")?;
    for row in chats {
        let (id, caption, is_group) = row.map_err(|_| "群组索引不完整")?;
        let name = caption.trim();
        if !valid(name) || !valid(&id) {
            continue;
        }
        if is_group == 1 || id.ends_with("@chatroom") {
            index.groups.entry(name.to_owned()).or_default().push(id);
        } else {
            index.private.insert(name.to_owned());
        }
    }
    Ok(index)
}

fn member(name: &str, source: &str) -> Value {
    json!({"name":name,"group_nickname":"","remark":"","nickname":"","alias":"","source":source})
}

fn archived(root: &Path, id: &str) -> R<Vec<Value>> {
    let rows = lab::read_members_at(root, id, LIMIT as i64)?;
    let mut names = Vec::new();
    for row in rows {
        if row.get("chat_username").and_then(Value::as_str) != Some(id) {
            continue;
        }
        let field = |key: &str| {
            row.get(key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| valid(s))
                .unwrap_or("")
        };
        let Some(name) = [
            "group_nickname",
            "nickname",
            "remark",
            "alias",
            "display_name",
            "member_username",
        ]
        .into_iter()
        .map(field)
        .find(|s| !s.is_empty()) else {
            continue;
        };
        let mut item = member(name, "archive");
        for key in ["group_nickname", "nickname", "remark", "alias"] {
            item[key] = json!(field(key));
        }
        names.push(item);
    }
    Ok(names)
}

fn observed(dir: &Path, chat: &str, live: &Value) -> R<Vec<Value>> {
    let mut names = Vec::new();
    let mut seen = HashSet::new();
    let mut add = |s: &str| {
        if valid(s) && !matches!(s, "我" | "自己" | "You" | "Me") && seen.insert(s.to_owned()) {
            names.push(member(s, "observed"));
        }
    };
    if live["active"] == chat
        && live["group"] == true
        && live["verified"] == true
        && live["logged_in"] == true
    {
        for m in live["messages"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|m| m["own"] != true)
        {
            add(text(m, "sender"));
        }
    }
    if let Some(db) = archive::open(dir, "workspace.sqlite3")? {
        let mut stmt = db
            .prepare(
                "SELECT sender FROM records WHERE chat=?1 AND kind='received' AND at>=?2
            AND sender<>'' ORDER BY seq DESC LIMIT 2000",
            )
            .map_err(|_| "无法读取近期发言人")?;
        for sender in stmt
            .query_map(
                rusqlite::params![chat, Utc::now().timestamp() - 30 * 86400],
                |r| r.get::<_, String>(0),
            )
            .map_err(|_| "无法读取近期发言人")?
        {
            add(&sender.map_err(|_| "无法读取近期发言人")?);
        }
    }
    Ok(names)
}

// Build list and detail through the same lookup. A client cannot request
// private contacts by supplying a raw username or an unverified title.
pub(crate) fn directory(
    root: &Path,
    dir: &Path,
    rules: &[Rule],
    live: &Value,
    id: Option<&str>,
) -> R<Value> {
    let mut warnings = vec![];
    let mut chats = index(root).unwrap_or_else(|_| {
        warnings.push("同步库暂不可用，仅显示工作台和微信已核验的群。");
        Index::default()
    });
    let saved = read_snapshots(&dir.join("rosters.json")).unwrap_or_else(|_| {
        warnings.push(BROKEN);
        Snapshots::default()
    });
    let snapshots: BTreeMap<_, _> = saved.groups.iter().map(|s| (s.chat.as_str(), s)).collect();
    let modes: BTreeMap<_, _> = rules
        .iter()
        .filter(|r| valid(&r.chat))
        .map(|r| (r.chat.as_str(), r.mode.as_str()))
        .collect();
    let mut ambiguous = HashSet::new();
    for row in live["sessions"].as_array().into_iter().flatten() {
        if row["duplicate"] == true {
            ambiguous.insert(text(row, "name"));
        }
    }
    let active = text(live, "active");
    let active = if live["logged_in"] == true
        && live["verified"] == true
        && live["group"] == true
        && valid(active)
        && live["members"].as_u64().is_some_and(|n| n > 0)
    {
        chats.groups.entry(active.to_owned()).or_default();
        active
    } else {
        if live["logged_in"] != true {
            warnings.push("微信暂不可用，仅显示已保存和已同步的群。");
        }
        ""
    };
    for name in modes
        .keys()
        .chain(snapshots.keys())
        .copied()
        .chain(saved.known.keys().map(String::as_str))
        .chain(saved.uncounted.iter().map(String::as_str))
    {
        if !chats.private.contains(name) || snapshots.contains_key(name) {
            chats.groups.entry(name.to_owned()).or_default();
        }
    }
    let can_refresh = automatic::can_refresh(live);
    let mut groups = vec![];
    for (name, ids) in &chats.groups {
        let current = name == active;
        let configured = modes.get(name.as_str());
        let conflict = ids.len() > 1
            || ambiguous.contains(name.as_str())
            || chats.private.contains(name)
            || chats.revoked.contains(name)
            || crate::discovery::ambiguous(name);
        let snapshot = snapshots.get(name.as_str()).filter(|_| !conflict);
        // If multiple archives share a title keep the rule separate and do
        // not display any of their people on the title-only entry.
        let local = ids.is_empty()
            || (conflict
                && (current || configured.is_some() || snapshots.contains_key(name.as_str())));
        for archive_id in ids.iter().map(Some).chain(local.then_some(None)) {
            let is_local = archive_id.is_none() || !conflict;
            let key = match archive_id {
                Some(uid) => hash(&format!("archive:{uid}")),
                None => hash(&format!("title:{name}")),
            };
            if id.is_some_and(|v| v != key) {
                continue;
            }
            let here = current && is_local;
            let count = if here {
                live["members"].as_u64().map(|n| n as usize)
            } else if !conflict {
                saved
                    .known
                    .get(name)
                    .copied()
                    .or_else(|| snapshot.map(|s| s.member_count))
            } else {
                None
            };
            let complete = snapshot.is_some_and(|s| {
                s.complete
                    && !s.invalidated
                    && Some(s.members.len()) == count
                    && s.members.len() == s.member_count
            });
            let mode = if is_local {
                configured.copied().unwrap_or("off")
            } else {
                "off"
            };
            let source = if snapshot.is_some() {
                "snapshot"
            } else if archive_id.is_some() {
                "archive"
            } else {
                "none"
            };
            let mut group = json!({"id":key,"name":name,"mode":mode,"configured":is_local&&configured.is_some(),
                "archived":archive_id.is_some(),"active":here,"can_refresh":here&&can_refresh&&!conflict,
                "ambiguous":conflict,"member_count":count,"complete":complete,"source":source,
                "captured_at":snapshot.map(|s|&s.captured_at)});
            if !conflict {
                automatic::annotate(&mut group, name, count, complete, snapshot.is_some());
            }
            if id.is_none() {
                groups.push(group);
                continue;
            }
            if conflict {
                warnings.push(AMBIGUOUS);
            }
            let mut members = if let Some(s) = snapshot {
                if count != Some(s.member_count) || s.invalidated {
                    warnings.push("微信群人数有变化，当前显示上次名单。");
                }
                s.members
                    .iter()
                    .map(|m| member(m.name(), "snapshot"))
                    .collect()
            } else if let Some(uid) = archive_id {
                archived(root, uid).unwrap_or_else(|_| {
                    warnings.push("同步成员资料暂不可用。");
                    vec![]
                })
            } else {
                vec![]
            };
            if members.is_empty() && !conflict && (configured.is_some() || current) {
                members = observed(dir, name, live).unwrap_or_else(|_| {
                    warnings.push("近期发言人暂不可用。");
                    vec![]
                });
                if !members.is_empty() {
                    group["source"] = json!("observed");
                }
            }
            if members.is_empty() {
                group["source"] = json!("none");
            }
            return Ok(json!({"group":group,"members":members,"warnings":warnings}));
        }
    }
    if id.is_some() {
        return Err("群组已变化，请刷新目录后重新选择".into());
    }
    groups.sort_by_key(|g| (g["active"] != true, g["configured"] != true));
    Ok(json!({"groups":groups,"warnings":warnings}))
}

fn attach_status(list: &mut Value, monitors: &Value) {
    for group in list["groups"].as_array_mut().into_iter().flatten() {
        if group["configured"] != true || group["mode"] == "off" || group["ambiguous"] == true {
            continue;
        }
        if let Some(status) = monitors[text(group, "name")]["status"].as_str() {
            group["watch_status"] = json!(status);
        }
    }
}

pub(crate) async fn view(s: &App, params: &Value) -> R<Value> {
    let id = params.get("id").and_then(Value::as_str).map(str::to_owned);
    if id
        .as_deref()
        .is_some_and(|id| id.len() != 64 || !id.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return Err("请从目录选择群组".into());
    }
    let (rules, live) = tokio::join!(
        s.store.rules(),
        tokio::time::timeout(Duration::from_millis(1800), s.desktop.snapshot())
    );
    let rules = rules?;
    let monitors = if id.is_none() {
        Some(s.monitor.lock().await.groups(&rules))
    } else {
        None
    };
    let live = live.ok().and_then(Result::ok).unwrap_or_default();
    tokio::task::spawn_blocking(move || {
        let mut result = directory(
            &crate::runtime(),
            &workspace(),
            &rules,
            &live,
            id.as_deref(),
        )?;
        if let Some(monitors) = monitors {
            attach_status(&mut result, &monitors);
        }
        Ok(result)
    })
    .await
    .map_err(|_| "目录加载中断")?
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;
    use tempfile::tempdir;

    fn rule(name: &str) -> Rule {
        Rule {
            chat: name.to_owned(),
            mode: "auto".into(),
            ..Rule::default()
        }
    }

    fn desktop(name: &str) -> Value {
        json!({"group":true, "members":2,"verified":true,"active":name,"focused":true,
                "draft":false,"popup":false,"searching":false,"editable":true,"logged_in":true,
                "sessions":[{"name":name,"selected":true},{"name":"列表中的联系人","selected":false}]})
    }

    fn seed(root: &Path) {
        fs::create_dir_all(root.join("memory")).unwrap();
        Connection::open(root.join(DB)).unwrap().execute_batch("
            CREATE TABLE chats (username TEXT PRIMARY KEY, display_name TEXT, is_group INTEGER);
            INSERT INTO chats VALUES ('a@chatroom','同名群',1),('b@chatroom','同名群',1),
                                      ('c@chatroom','档案群',1),('x','单聊好友',0);
            CREATE TABLE group_members (chat_username TEXT,username TEXT,group_nickname TEXT,nickname TEXT,hidden TEXT);
            INSERT INTO group_members VALUES ('a@chatroom','a','甲','甲名字','敏感字段'),
                                             ('b@chatroom','b','乙','乙名字','敏感字段'),
                                             ('x','x','路人','无关','敏感字段');
        ").unwrap();
    }

    #[test]
    fn a_desktop_contact_never_becomes_a_group_or_member() {
        let dir = tempdir().unwrap();
        let mut live = desktop("联系人");
        live["group"] = json!(false);
        let root = dir.path();
        let d = directory(root, root, &[], &live, None).unwrap();
        assert_eq!(d["groups"], json!([]));
        assert!(!root.join("rosters.json").exists());
        assert!(!root.join(DB).exists());
        assert!(!root.join("workspace.sqlite3").exists());
        assert!(directory(root, root, &[], &live, Some("联系人")).is_err());
    }

    #[test]
    fn show_only_watch_status_for_unambiguous_enabled_groups() {
        let mut list = json!({"groups":[
            {"configured":true,"name":"群一","mode":"auto","ambiguous":false},
            {"configured":true,"name":"群二","mode":"draft","ambiguous":true},
            {"configured":true,"name":"群三","mode":"off","ambiguous":false},
            {"configured":false,"name":"群四","mode":"off","ambiguous":false}
        ]});
        attach_status(
            &mut list,
            &json!({
                "群一":{"status":"等待消息","last_decision":{"body":"隐藏正文"}},
                "群二":{"status":"跳过"},"群三":{"status":"跳过"},"群四":{"status":"跳过"}
            }),
        );
        assert_eq!(list["groups"][0]["watch_status"], "等待消息");
        assert!(!list.to_string().contains("隐藏正文"));
        assert!(!list.to_string().contains("跳过"));
    }

    #[test]
    fn duplicate_archive_groups_keep_identity_and_never_share_a_rule() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        seed(root);
        let rules = [rule("同名群")];
        let live = desktop("同名群");
        let list = directory(root, root, &rules, &live, None).unwrap();
        assert_eq!(list["groups"].as_array().unwrap().len(), 4);
        assert!(!list.to_string().contains("单聊好友"));
        assert_eq!(list["groups"][0]["active"], true);
        assert_eq!(list["groups"][0]["configured"], true);
        assert_eq!(list["groups"][0]["can_refresh"], false);
        for (uid, who) in [("a", "甲"), ("b", "乙")] {
            let id = hash(&format!("archive:{uid}@chatroom"));
            let g = directory(root, root, &rules, &live, Some(&id)).unwrap();
            assert_eq!(g["group"]["ambiguous"], true);
            assert_eq!(g["group"]["configured"], false);
            assert_eq!(g["members"].as_array().unwrap().len(), 1);
            assert_eq!(g["members"][0]["name"], who);
            assert!(!g.to_string().contains("敏感字段"));
            assert!(!g.to_string().contains("路人"));
            assert!(!g.to_string().contains("@chatroom"));
        }
        assert!(save_at(root, root, "同名群", vec!["小江".into()], 1).is_err());
    }

    #[test]
    fn snapshot_requires_matching_count_and_keeps_duplicate_nicknames() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        let r = save_at(root, root, "晨读群", vec!["林".into(), "林".into()], 2).unwrap();
        assert_eq!(r["complete"], true);
        assert_eq!(
            save_at(root, root, "羽毛球", vec!["江".into()], 4).unwrap()["complete"],
            false
        );
        let active = desktop("晨读群");
        let rules = [rule("晨读群")];
        let list = directory(root, root, &rules, &active, None).unwrap();
        assert_eq!(list["groups"].as_array().unwrap().len(), 2);
        assert_eq!(list["groups"][0]["can_refresh"], true);
        assert!(!list.to_string().contains("林"));
        let id = text(&list["groups"][0], "id");
        let detail = directory(root, root, &rules, &active, Some(id)).unwrap();
        assert_eq!(detail["group"]["source"], "snapshot");
        assert_eq!(detail["group"]["complete"], true);
        assert_eq!(detail["members"].as_array().unwrap().len(), 2);
        assert_eq!(detail["members"][1]["name"], "林");
        let mut changed = active.clone();
        changed["members"] = json!(3);
        changed["draft"] = json!(true);
        let stale = directory(root, root, &rules, &changed, Some(id)).unwrap();
        assert_eq!(stale["group"]["member_count"], 3);
        assert_eq!(stale["group"]["can_refresh"], false);
        assert_eq!(stale["group"]["complete"], false);
        assert!(!stale["warnings"].as_array().unwrap().is_empty());
        let raw = fs::read(root.join("rosters.json")).unwrap();
        assert!(save_at(root, root, "晨读群", vec!["未完成".into(), "".into()], 2).is_err());
        assert_eq!(raw, fs::read(root.join("rosters.json")).unwrap());
    }

    #[test]
    fn only_received_senders_in_this_group_form_an_observed_subset() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        let db = Connection::open(root.join("workspace.sqlite3")).unwrap();
        db.execute_batch("CREATE TABLE records(seq INTEGER PRIMARY KEY,chat TEXT,kind TEXT,sender TEXT,at INTEGER);
            INSERT INTO records VALUES (1,'晨读群','received','小江',unixepoch()),(2,'晨读群','draft','草稿',unixepoch()),
             (3,'其他群','received','无关',unixepoch()), (4,'晨读群','received','旧昵称',0);").unwrap();
        let mut live = desktop("晨读群");
        live["messages"] =
            json!([{"sender":"小林","own":false},{"sender":"小江"},{"sender":"他人","own":true}]);
        let id = hash("title:晨读群");
        let r = directory(root, root, &[], &live, Some(&id)).unwrap();
        assert_eq!(r["group"]["source"], "observed");
        assert_eq!(r["group"]["complete"], false);
        assert_eq!(
            r["members"],
            json!([member("小林", "observed"), member("小江", "observed")])
        );
    }

    #[test]
    fn invalid_rosters_are_never_silently_replaced() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        let path = root.join("rosters.json");
        fs::write(&path, b"invalid").unwrap();
        assert!(save_at(root, root, "读书会", vec!["小江".into()], 1).is_err());
        assert_eq!(fs::read(path).unwrap(), b"invalid");
        let d = directory(root, root, &[], &desktop("读书会"), None).unwrap();
        assert_eq!(d["groups"].as_array().unwrap().len(), 1);
        assert!(!d["warnings"].as_array().unwrap().is_empty());
    }
}
