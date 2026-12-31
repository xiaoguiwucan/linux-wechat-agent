//! One-way projection of reconciled, attributable text into local memory.
//! The live event log is opened read-only. Nothing here owns a sender, a
//! model client, a desktop endpoint, or a handle to the reply queue.
use super::{archive, hash, workspace_id, HashMap, Path, WORKSPACE};
use rusqlite::{params, Connection, OptionalExtension, Result};
use std::collections::HashSet;

pub(super) struct Setting {
    pub archive: String,
    sync_enabled: bool,
    pub enabled: bool,
    mode: String,
    days: i64,
    ambiguous: HashSet<String>,
}

impl Setting {
    pub fn verify(&mut self, members: &[String]) {
        let mut seen = HashSet::new();
        for member in members {
            let key = member.trim().to_lowercase();
            if !seen.insert(key.clone()) {
                self.ambiguous.insert(key);
            }
        }
    }
}

fn has(db: &Connection, table: &str) -> Result<bool> {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name=?1)",
        [table],
        |r| r.get(0),
    )
}

pub(super) fn settings(
    root: &Path,
    source: Option<&Connection>,
) -> Result<HashMap<String, Setting>> {
    let Some(db) = source else {
        return Ok(HashMap::new());
    };
    if !has(db, "history_settings")? {
        return Ok(HashMap::new());
    }
    let mut stmt=db.prepare("SELECT chat,archive_chat,enabled=1 AND memory_enabled=1,lookback_days,enabled=1,mode FROM history_settings")?;
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get(0)?,
            Setting {
                archive: r.get(1)?,
                enabled: r.get(2)?,
                sync_enabled: r.get(4)?,
                mode: r.get(5)?,
                days: r.get::<_, i64>(3)?.clamp(1, 365),
                ambiguous: HashSet::new(),
            },
        ))
    })?;
    let mut settings = rows.collect::<Result<HashMap<String, Setting>>>()?;
    // A disabled default saved before first use must not shadow an existing
    // archive. After activation the desktop room keeps its identity across
    // pauses, including when it has no pinned native id.
    if settings
        .values()
        .any(|s| !s.sync_enabled && s.archive.is_empty())
    {
        let managed = managed_titles(root)?;
        settings
            .retain(|title, s| s.sync_enabled || !s.archive.is_empty() || managed.contains(title));
    }
    Ok(settings)
}

// Unconfigured archives stay on the legacy path. A configured room keeps
// its existing workspace id for live settings, photos and memory witnesses.
pub(crate) fn binding(root: &Path, title: &str) -> Result<Option<(String, bool)>> {
    let Some(db) =
        archive::open(root, WORKSPACE).map_err(|_| rusqlite::Error::InvalidPath(root.into()))?
    else {
        return Ok(None);
    };
    if !has(&db, "workspace_history")? {
        return Ok(None);
    }
    db.query_row(
        "SELECT h.archive_chat,p.active FROM workspace_history h
        JOIN workspace_progress p ON p.chat=h.chat JOIN chats c ON c.username=h.chat
        WHERE h.chat=?1 AND c.display_name=?2 AND c.is_group=1",
        params![workspace_id(title), title],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .optional()
}

// Keep an inactive or conflicting binding reserved. In particular, a room
// must not silently revert to automatic extraction of its raw archive when
// the user turns off memory or a duplicate name appears.
fn reservations(root: &Path) -> Result<HashMap<String, String>> {
    let Some(db) =
        archive::open(root, WORKSPACE).map_err(|_| rusqlite::Error::InvalidPath(root.into()))?
    else {
        return Ok(HashMap::new());
    };
    if !has(&db, "workspace_history")? {
        return Ok(HashMap::new());
    }
    let mut stmt = db.prepare(
        "SELECT archive_chat,CASE WHEN count(*)=1 AND max(p.active)=1 THEN max(h.chat) ELSE '' END,
          max(c.display_name)
        FROM workspace_history h
        JOIN workspace_progress p ON p.chat=h.chat JOIN chats c ON c.username=h.chat
        WHERE h.archive_chat<>'' GROUP BY h.archive_chat",
    )?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?
        .collect::<Result<Vec<_>>>()?;
    if rows.is_empty() {
        return Ok(HashMap::new());
    }
    let raw = archive::open(root, super::IMPORT)
        .map_err(|_| rusqlite::Error::InvalidPath(root.into()))?;
    Ok(rows
        .into_iter()
        .map(|(native, mut local, title)| {
            if raw
                .as_ref()
                .is_some_and(|db| !archive::identity_ok(db, &title, &native))
            {
                local.clear();
            }
            (native, local)
        })
        .collect())
}

fn managed_titles(root: &Path) -> Result<HashSet<String>> {
    let Some(db) =
        archive::open(root, WORKSPACE).map_err(|_| rusqlite::Error::InvalidPath(root.into()))?
    else {
        return Ok(HashSet::new());
    };
    if !has(&db, "workspace_history")? {
        return Ok(HashSet::new());
    }
    let names = db
        .prepare(
            "SELECT c.display_name FROM workspace_history h JOIN chats c ON c.username=h.chat",
        )?
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<Result<HashSet<_>>>()?;
    Ok(names)
}

// An unbound desktop-only room never grants permission to read an old
// archive of the same name. The title may prevent a model job but it can
// never establish equivalence or redirect that job to a different room.
pub(in crate::maintenance) fn extraction_reservations(
    root: &Path,
) -> Result<HashMap<String, String>> {
    let mut result = reservations(root)?;
    let mut names = managed_titles(root)?;
    let Some(raw) = archive::open(root, super::IMPORT)
        .map_err(|_| rusqlite::Error::InvalidPath(root.into()))?
    else {
        return Ok(result);
    };
    if has(&raw, "chats")? {
        // A newly revoked snapshot is authoritative even before the next
        // three-second projection refresh can retire the local room.
        for title in archive::revoked_titles(&raw).map_err(|_| rusqlite::Error::InvalidQuery)? {
            result.insert(workspace_id(&title), String::new());
            names.insert(title);
        }
        if names.is_empty() {
            return Ok(result);
        }
        let mut stmt = raw.prepare(
            "SELECT username FROM chats WHERE is_group=1
            AND trim(display_name) IN (SELECT value FROM json_each(?1))",
        )?;
        for id in stmt.query_map([serde_json::json!(names).to_string()], |r| {
            r.get::<_, String>(0)
        })? {
            result.entry(id?).or_default();
        }
    }
    Ok(result)
}

// Never infer equivalent chat ids from display names in search.
pub(crate) fn overlays(root: &Path) -> Result<HashMap<String, String>> {
    let mut aliases = reservations(root)?;
    aliases.retain(|_, id| !id.is_empty());
    Ok(aliases)
}

fn bounds(at: i64, precision: i64) -> (i64, i64) {
    if precision == 60 {
        (at, at.saturating_add(71))
    } else {
        (at.saturating_sub(3), at.saturating_add(15))
    }
}

fn claimed(source: &Connection, title: &str, seq: i64) -> Result<bool> {
    source
        .prepare_cached(
            "SELECT EXISTS(SELECT 1 FROM history_items WHERE chat=?1
        AND match_record_seq=?2 AND status='matched')",
        )?
        .query_row(params![title, seq], |r| r.get(0))
}

fn retract(tx: &Connection, id: &str, uid: &str) -> Result<()> {
    tx.prepare_cached(
        "DELETE FROM messages WHERE message_uid=?1 AND chat_username=?2
        AND message_table='history_items'",
    )?
    .execute(params![uid, id])?;
    Ok(())
}

fn hold(tx: &Connection, id: &str, uid: &str, seq: i64) -> Result<()> {
    tx.prepare_cached(
        "INSERT INTO workspace_history_hold(uid,chat,live_seq)
        VALUES(?1,?2,?3) ON CONFLICT DO NOTHING",
    )?
    .execute(params![uid, id, seq])?;
    retract(tx, id, uid)
}

// The real-time stream runs more frequently than reconciliation. Hide one
// matching history copy for each new live row until a durable match arrives.
// Do not collapse another person's copy, nor every occurrence of the text.
pub(super) fn prefer_live(
    tx: &Connection,
    source: &Connection,
    id: &str,
    title: &str,
    (seq, at, sender, body): (i64, i64, &str, &str),
) -> Result<()> {
    if claimed(source, title, seq)? {
        return Ok(());
    }
    let mut candidates=tx.prepare_cached("SELECT message_uid,create_time FROM messages
        WHERE chat_username=?1 AND message_table='history_items' AND create_time BETWEEN ?2-71 AND ?2+3
        AND sender_display_name=?3 AND message_content=?4
        ORDER BY abs(create_time-?2),message_uid LIMIT 128")?;
    let mut rows = candidates.query(params![id, at, sender, body])?;
    let mut matched = None;
    while let Some(row) = rows.next()? {
        let uid = row.get::<_, String>(0)?;
        let precision = source
            .prepare_cached(
                "SELECT precision_seconds FROM history_items
            WHERE uid=?1 AND chat=?2 AND status='recovered'",
            )?
            .query_row(params![uid, title], |r| r.get::<_, i64>(0))
            .optional()?;
        if let Some(seconds) = precision {
            let (lo, hi) = bounds(row.get(1)?, seconds);
            if (lo..=hi).contains(&at) {
                matched = Some(uid);
                break;
            }
        }
    }
    drop(rows);
    if let Some(uid) = matched {
        hold(tx, id, &uid, seq)?;
    }
    Ok(())
}

struct Group<'a> {
    id: &'a str,
    title: &'a str,
    setting: &'a Setting,
    cutoff: i64,
    now: i64,
    stamp: &'a str,
}

struct Item {
    seq: i64,
    at: i64,
    precision: i64,
    sender: String,
    body: String,
    source: String,
}

impl Group<'_> {
    fn item(&self, source: &Connection, uid: &str) -> Result<Option<Item>> {
        let row=source.prepare_cached("SELECT seq,at,precision_seconds,sender,body,source
            FROM history_items WHERE chat=?1 AND uid=?2 AND status='recovered' AND verified=1 AND kind='text'
            AND source IN ('archive','desktop','export','recovery')
            AND at>0 AND at BETWEEN ?3 AND ?4 AND precision_seconds IN(1,60)
            AND length(sender) BETWEEN 1 AND 256 AND length(body) BETWEEN 1 AND 65536")?
            .query_row(params![self.title,uid,self.cutoff,self.now.saturating_add(60)],|r|Ok(Item{seq:r.get(0)?,at:r.get(1)?,
                precision:r.get(2)?,sender:r.get(3)?,body:r.get(4)?,source:r.get(5)?})).optional()?;
        Ok(row.filter(|item| {
            let sender = item.sender.trim().to_lowercase();
            !sender.is_empty()
                && !item.sender.chars().any(char::is_control)
                && !self.setting.ambiguous.contains(&sender)
                && !matches!(
                    sender.as_str(),
                    "我" | "自己" | "me" | "you" | "系统消息" | "系统通知"
                )
                && match item.source.as_str() {
                    "archive" => self.setting.mode != "desktop" && !self.setting.archive.is_empty(),
                    "export" => self.setting.mode != "desktop",
                    "desktop" | "recovery" => self.setting.mode != "archive",
                    _ => false,
                }
                && !item.body.trim().is_empty()
                && !item.body.contains('\0')
        }))
    }

    fn sync_one(&self, tx: &Connection, source: &Connection, uid: &str) -> Result<()> {
        let id = self.id;
        tx.prepare_cached("DELETE FROM workspace_history_hold WHERE uid=?1 AND chat=?2")?
            .execute(params![uid, id])?;
        let Some(item) = self.item(source, uid)? else {
            return retract(tx, id, uid);
        };
        let Item {
            seq,
            at,
            precision,
            sender,
            body,
            ..
        } = item;
        let sender = sender.trim();
        let (lo, hi) = bounds(at, precision);
        let mut q=tx.prepare_cached("SELECT local_id FROM messages m WHERE chat_username=?1 AND message_table='records'
            AND create_time BETWEEN ?2 AND ?3 AND sender_display_name=?4 AND message_content=?5
            AND NOT EXISTS (SELECT 1 FROM workspace_history_hold h WHERE h.chat=?1 AND h.live_seq=m.local_id)
            ORDER BY abs(create_time-?6),local_id")?;
        for candidate in q.query_map(params![id, lo, hi, sender, body, at], |r| {
            r.get::<_, i64>(0)
        })? {
            let live = candidate?;
            if !claimed(source, self.title, live)? {
                return hold(tx, id, uid, live);
            }
        }
        tx.prepare_cached("DELETE FROM messages WHERE message_uid=?1 AND chat_username=?2
            AND message_table='history_items' AND (sender_display_name<>?3 OR message_content<>?4 OR create_time<>?5)")?
            .execute(params![uid,id,sender,body,at])?;
        tx.prepare_cached("INSERT INTO messages(message_uid,chat_username,chat_display_name,message_table,source_message_db,
            local_id,create_time,type_label,source,message_content,content_sha256,ingested_at,sender_display_name)
            VALUES(?1,?2,?3,'history_items','workspace',?4,?5,'text','history',?6,?7,?8,?9)
            ON CONFLICT(message_uid) DO NOTHING")?.execute(params![uid,id,self.title,-seq,at,body,hash(&body),self.stamp,sender])?;
        Ok(())
    }
}

pub(super) fn sync(
    db: &mut Connection,
    source: &Connection,
    settings: &HashMap<String, Setting>,
    extended: &HashMap<String, i64>,
    stamp: &str,
    now: i64,
) -> Result<Vec<String>> {
    let mut reset_chats = Vec::new();
    let groups=db.prepare("SELECT p.chat,c.display_name,p.active,p.roster,h.revision,h.enabled,h.days,h.roster,h.archive_chat
        FROM workspace_progress p JOIN chats c ON c.username=p.chat
        LEFT JOIN workspace_history h ON h.chat=p.chat WHERE c.is_group=1")?
        .query_map([],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,bool>(2)?,r.get::<_,String>(3)?,
            r.get::<_,Option<i64>>(4)?,r.get::<_,Option<bool>>(5)?,r.get::<_,Option<i64>>(6)?,
            r.get::<_,Option<String>>(7)?,r.get::<_,Option<String>>(8)?)))?
        .collect::<Result<Vec<_>>>()?;
    for (id, title, active, roster, cursor, prior, days, old_roster, old_id) in groups {
        let setting = settings.get(&title);
        if setting.is_none() && cursor.is_none() {
            continue;
        }
        let retention = extended.get(&id).copied().unwrap_or(30);
        let keep = retention.min(setting.map_or(30, |s| s.days));
        let enabled = active && setting.is_some_and(|s| s.enabled);
        let bound = setting.map_or("", |s| s.archive.as_str());
        // A source mode change or roster ambiguity invalidates old
        // witnesses immediately, even with a multi-batch archive.
        let roster = format!("{}:{roster}", setting.map_or("", |s| s.mode.as_str()));
        let reset = old_roster.as_ref() != Some(&roster) || old_id.as_deref() != Some(bound);
        let changed = prior != Some(enabled) || days != Some(keep) || reset;
        let high = if enabled {
            source
                .prepare_cached(
                    "SELECT coalesce(max(revision),0) FROM history_changes WHERE chat=?1",
                )?
                .query_row([&title], |r| r.get::<_, i64>(0))?
        } else {
            0
        };
        if enabled && keep < retention {
            db.execute("DELETE FROM messages WHERE chat_username=?1 AND message_table='history_items' AND create_time<?2",
                params![id,now-keep*86400])?;
        }
        if !changed && cursor == Some(high) {
            continue;
        }
        let tx = db.transaction()?;
        let mut revision = 0;
        if !enabled || reset || cursor.is_some_and(|c| c > high) {
            tx.execute(
                "DELETE FROM messages WHERE chat_username=?1 AND message_table='history_items'",
                [&id],
            )?;
            tx.execute("DELETE FROM workspace_history_hold WHERE chat=?1", [&id])?;
            reset_chats.push(id.clone());
        }
        let Some(setting) = setting else {
            tx.execute("DELETE FROM workspace_history WHERE chat=?1", [&id])?;
            tx.commit()?;
            continue;
        };
        // Only the reconciliation ledger may project recovered rows now.
        // Remove this group's obsolete projection once, never its source.
        // Reimporting by stable uid avoids an unsafe text/time range delete
        // when several occurrences of e.g. "好" really were sent.
        if cursor.is_none() {
            tx.execute(
                "DELETE FROM messages WHERE chat_username=?1 AND message_table='recovery_items'",
                [&id],
            )?;
        }
        if enabled {
            let group = Group {
                id: &id,
                title: &title,
                setting,
                cutoff: now - keep * 86400,
                now,
                stamp,
            };
            if !changed {
                revision = cursor.filter(|c| *c <= high).unwrap_or_default();
            }
            let changes = source
                .prepare_cached(
                    "SELECT revision,uid FROM history_changes WHERE chat=?1
                AND revision>?2 AND revision<=?3 ORDER BY revision LIMIT 512",
                )?
                .query_map(params![title, revision, high], |r| {
                    Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
                })?
                .collect::<Result<Vec<_>>>()?;
            let mut seen = HashSet::new();
            for (event, uid) in changes {
                revision = event;
                group.sync_one(&tx, source, &uid)?;
                seen.insert(uid);
            }
            // A different occurrence may have claimed the same incoming row.
            // Re-check provisional pairs whenever reconciliation made progress.
            let held = tx
                .prepare_cached("SELECT uid FROM workspace_history_hold WHERE chat=?1")?
                .query_map([&id], |r| r.get::<_, String>(0))?
                .collect::<Result<Vec<_>>>()?;
            for uid in held {
                if !seen.contains(&uid) {
                    group.sync_one(&tx, source, &uid)?;
                }
            }
        }
        tx.execute("INSERT INTO workspace_history(chat,archive_chat,enabled,revision,days,roster)
            VALUES(?1,?2,?3,?4,?5,?6) ON CONFLICT(chat) DO UPDATE SET archive_chat=excluded.archive_chat,
            enabled=excluded.enabled,revision=excluded.revision,days=excluded.days,roster=excluded.roster",
            params![id,bound,enabled,revision,keep,roster])?;
        tx.commit()?;
    }
    Ok(reset_chats)
}
