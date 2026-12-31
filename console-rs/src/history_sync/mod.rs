//! History is a sink, never a producer of reply events. The only bridge
//! to conversation generation is the scoped, read-only memory projection.
mod api;
mod ingest;
mod sources;
#[cfg(test)]
mod tests;
mod worker;

use crate::{
    archive,
    store::{hash, Rule, Store},
    workspace::text,
    App,
};
pub(crate) use api::{overview, update, view};
use chrono::Utc;
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::Path,
    sync::Arc,
    time::Duration,
};
pub(crate) use worker::watch;
type R<T> = Result<T, String>;
type Sql<T> = rusqlite::Result<T>;
const EARLIEST: i64 = 946684800;
const DAY: i64 = 86400;
const DB: &str = "memory/wechat_memory.sqlite";
const KINDS: [&str; 6] = ["text", "image", "sticker", "voice", "video", "link_or_file"];

fn now() -> i64 {
    Utc::now().timestamp()
}
fn label(s: &str, limit: usize) -> bool {
    !s.is_empty() && s.trim() == s && s.chars().count() <= limit && !s.chars().any(char::is_control)
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Settings {
    enabled: bool,
    mode: String,
    interval_seconds: i64,
    lookback_days: i64,
    batch_size: i64,
    memory_enabled: bool,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: false,
            mode: "auto".into(),
            interval_seconds: 60,
            lookback_days: 30,
            batch_size: 300,
            memory_enabled: true,
        }
    }
}
impl Settings {
    fn valid(&self) -> bool {
        matches!(self.mode.as_str(), "auto" | "desktop" | "archive")
            && (15..=3600).contains(&self.interval_seconds)
            && (1..=365).contains(&self.lookback_days)
            && (20..=2000).contains(&self.batch_size)
    }
    fn desktop(&self) -> bool {
        self.mode != "archive"
    }
    fn archive(&self) -> bool {
        self.mode != "desktop"
    }
}
fn settings(db: &Connection, title: &str) -> Sql<Settings> {
    Ok(db
        .query_row(
            "SELECT enabled,mode,interval_seconds,lookback_days,batch_size,memory_enabled
     FROM history_settings WHERE chat=?1",
            [title],
            |r| {
                Ok(Settings {
                    enabled: r.get(0)?,
                    mode: r.get(1)?,
                    interval_seconds: r.get(2)?,
                    lookback_days: r.get(3)?,
                    batch_size: r.get(4)?,
                    memory_enabled: r.get(5)?,
                })
            },
        )
        .optional()?
        .unwrap_or_default())
}

#[derive(Clone, Debug)]
struct Job {
    chat: String,
    token: String,
    cfg: Settings,
    binding: String,
    cursor: i64,
    anchor: String,
    recovery_seq: i64,
    live_seq: i64,
    sweep_at: i64,
    start: i64,
    own: String,
}
impl Job {
    fn current(&self, db: &Connection) -> Sql<bool> {
        db.query_row(
            "SELECT EXISTS(SELECT 1 FROM history_runs r JOIN history_settings s ON s.chat=r.chat
                 WHERE s.chat=?1 AND s.enabled AND r.token=?2 AND r.state='running')",
            params![self.chat, self.token],
            |r| r.get(0),
        )
    }
    fn cutoff(&self) -> i64 {
        self.start - self.cfg.lookback_days * DAY
    }
}
#[derive(Clone, Debug)]
struct Item {
    key: String,
    source: &'static str,
    at: i64,
    sender: String,
    body: String,
    kind: String,
    precision: i64,
    verified: bool,
    reason: String,
}
impl Item {
    fn uid(&self, chat: &str) -> String {
        format!(
            "hs_{}",
            hash(&format!("history\0{chat}\0{}\0{}", self.source, self.key))
        )
    }
}
fn own(sender: &str, login: &str) -> bool {
    matches!(sender, "我" | "自己" | "Me" | "You")
        || (!login.is_empty() && sender.eq_ignore_ascii_case(login))
}
fn safe_reason<'a>(v: &'a str, fallback: &'a str) -> &'a str {
    if v.is_empty() || v.chars().count() > 128 || v.chars().any(char::is_control) {
        fallback
    } else {
        v
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct LiveArchive {
    pub chat: String,
    pub own_name: String,
    pub sender: String,
    pub body: String,
    pub kind: String,
    pub at: i64,
}

fn bare_media_placeholder(s: &str) -> bool {
    matches!(
        s.trim(),
        "" | "[图片]"
            | "[Image]"
            | "[语音]"
            | "[视频]"
            | "[表情]"
            | "[动画表情]"
            | "[文件]"
            | "[链接]"
            | "[文件或链接]"
            | "[分享]"
            | "[转发]"
    )
}

/// Extract a readable, read-only archive entry from a real-time message that
/// was intentionally skipped by the reply gate (e.g. quoting another member,
/// share/article/folded card, or multi-line text). Never authorizes a reply.
pub(crate) fn extract_live_archive(
    rule: &Rule,
    rows: &[Value],
    fallback_sender: &str,
    at: i64,
) -> Option<LiveArchive> {
    let tail = rows.last()?;
    if tail["own"] == true {
        return None;
    }
    let sender = {
        let primary = text(tail, "sender").trim();
        let candidate = if !primary.is_empty() {
            primary
        } else {
            fallback_sender.trim()
        };
        if candidate.is_empty()
            || own(candidate, &rule.self_name)
            || matches!(candidate, "系统消息" | "系统通知")
            || !label(candidate, 128)
            || crate::scope::ambiguous_for_merge(&rule.chat, candidate)
        {
            return None;
        }
        candidate.to_owned()
    };

    let raw_kind = text(tail, "kind");
    let raw_text = ingest::normalize(text(tail, "text"));
    let quoted_target = text(tail, "quoted_target").trim();
    let quote_text = text(tail, "quote_text")
        .replace("\r\n", "\n")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let share_kind = text(tail, "share_kind").trim();
    let share_body = ingest::normalize(text(tail, "share_body"));

    let body = if !quoted_target.is_empty() {
        let qt: String = quote_text.chars().take(80).collect();
        let prefix = if qt.is_empty() {
            format!("（引用 {quoted_target}）")
        } else {
            format!("（引用 {quoted_target}: {qt}）")
        };
        if raw_text.is_empty() {
            prefix
        } else {
            format!("{prefix} {raw_text}")
        }
    } else if !share_kind.is_empty() {
        let tag = if share_kind == "folded" {
            "[转发]"
        } else {
            "[分享]"
        };
        let combined = match (raw_text.is_empty(), share_body.is_empty()) {
            (true, true) => String::new(),
            (false, true) => raw_text,
            (true, false) => share_body,
            (false, false) if share_body.contains(&raw_text) => share_body,
            (false, false) if raw_text.contains(&share_body) => raw_text,
            (false, false) => format!("{raw_text}；{share_body}"),
        };
        if bare_media_placeholder(&combined) {
            return None;
        }
        format!("{tag} {combined}")
    } else if raw_kind == "text"
        || raw_kind == "link_or_file"
        || raw_text.starts_with("[链接]")
        || raw_text.starts_with("[文件]")
    {
        if bare_media_placeholder(&raw_text) {
            return None;
        }
        raw_text
    } else {
        return None;
    };

    let body: String = body.chars().take(8192).collect();
    if body.trim().is_empty() || body.contains('\0') {
        return None;
    }
    Some(LiveArchive {
        chat: rule.chat.clone(),
        own_name: rule.self_name.clone(),
        sender,
        body,
        kind: "text".into(),
        at,
    })
}

/// Persist a skipped real-time message into `history_items` strictly for memory
/// indexing and recall. Never writes to `records`, `decisions`, or `deliveries`.
pub(crate) async fn archive_live(store: &Store, entry: LiveArchive) -> R<bool> {
    store
        .run(move |db| {
            let cfg = settings(db, &entry.chat)?;
            if !cfg.enabled || !cfg.desktop() {
                return Ok(false);
            }
            let key = hash(&format!(
                "live-archive:{}:{}:{}:{}:{}",
                entry.chat,
                entry.at / 5,
                entry.sender,
                entry.kind,
                entry.body
            ));
            let item = Item {
                key,
                source: "desktop",
                at: entry.at,
                sender: entry.sender,
                body: entry.body,
                kind: entry.kind,
                precision: 1,
                verified: true,
                reason: "实时跳过消息已归档入记忆，不触发回复".into(),
            };
            ingest::insert(db, &entry.chat, &entry.own_name, &item, entry.at)
        })
        .await
}

// Use the same name/collision checks as the directory without making
// history settings or scrolling the UI require a live desktop request.
async fn catalog(app: &App) -> R<BTreeMap<String, Rule>> {
    let root = crate::runtime();
    let dir = app.store.data_dir().to_owned();
    let rules = app.store.rules().await?;
    let bindings = app
        .store
        .run(|db| {
            let mut q = db
                .prepare("SELECT chat,archive_chat FROM history_settings WHERE archive_chat<>''")?;
            let pairs = q
                .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
                .collect::<Sql<HashMap<_, _>>>()?;
            Ok(pairs)
        })
        .await?;
    tokio::task::spawn_blocking(move || {
        let d = crate::directory::directory(&root, &dir, &rules, &Value::Null, None)?;
        let mut rules: BTreeMap<_, _> = rules.into_iter().map(|r| (r.chat.clone(), r)).collect();
        let mut out = BTreeMap::new();
        for row in d["groups"].as_array().into_iter().flatten() {
            let title = text(row, "name");
            if row["ambiguous"] == true || !label(title, 256) {
                continue;
            }
            if let Some(bound) = bindings.get(title) {
                if row["archived"] == true && row["id"] != hash(&format!("archive:{bound}")) {
                    continue;
                }
            }
            let r = rules.remove(title).unwrap_or_else(|| Rule {
                chat: title.to_string(),
                ..Default::default()
            });
            out.insert(title.to_string(), r);
        }
        Ok(out)
    })
    .await
    .map_err(|_| "读取已核验群组时中断")?
}
