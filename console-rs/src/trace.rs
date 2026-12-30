//! Bounded diagnostics. No transcript, photo, model payload or access token is recorded.
pub(crate) mod audit;
use crate::store::Rule;
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, HashSet, VecDeque},
    sync::{LazyLock, Mutex},
    time::Instant,
};

#[derive(Default)]
struct Log {
    seq: u64,
    rows: VecDeque<Value>,
    off: HashSet<String>,
    quiet: HashSet<String>,
    slow: BTreeMap<String, u64>,
    windows: BTreeMap<String, Value>,
    recent: BTreeMap<(String, String), (String, Instant)>,
}
static LOG: LazyLock<Mutex<Log>> = LazyLock::new(Default::default);
fn lock() -> std::sync::MutexGuard<'static, Log> {
    LOG.lock().unwrap_or_else(|e| e.into_inner())
}
pub(crate) fn policies(rules: &[Rule]) {
    let mut l = lock();
    let active = |s: &str| rules.iter().any(|r| r.chat == s && r.mode != "off");
    l.windows.retain(|s, _| active(s));
    l.off = rules
        .iter()
        .filter(|r| r.policy["trace_enabled"] == false || r.mode == "off")
        .map(|r| r.chat.clone())
        .collect();
    l.quiet = rules
        .iter()
        .filter(|r| r.policy["missed_alerts"] == false)
        .map(|r| r.chat.clone())
        .collect();
    l.slow = rules
        .iter()
        .map(|r| {
            (
                r.chat.clone(),
                r.policy["vision_slow_seconds"]
                    .as_u64()
                    .unwrap_or(10)
                    .clamp(2, 60)
                    * 1000,
            )
        })
        .collect();
    let off = l.off.clone();
    l.rows.retain(|v| {
        v["chat"]
            .as_str()
            .is_some_and(|c| active(c) && !off.contains(c))
    });
    l.recent
        .retain(|(c, _), (_, t)| active(c) && !off.contains(c) && t.elapsed().as_secs() < 180);
}
pub(crate) fn window(chat: &str, status: &str, detail: &str) {
    let row = json!({"chat":chat,"status":status,"detail":detail});
    if lock().windows.insert(chat.to_owned(), row.clone()).as_ref() != Some(&row) {
        emit(chat, "", "window", status, detail, 0);
    }
}
tokio::task_local! {static TURN:String;}
pub(crate) fn current(chat: &str, sender: &str) -> String {
    lock()
        .recent
        .get(&(chat.to_owned(), sender.to_owned()))
        .map(|(s, _)| s.clone())
        .unwrap_or_default()
}
pub(crate) async fn scope<F: std::future::Future>(id: String, f: F) -> F::Output {
    TURN.scope(id, f).await
}
pub(crate) fn emit(
    chat: &str,
    sender: &str,
    stage: &str,
    status: &str,
    detail: &str,
    elapsed_ms: u64,
) {
    record(chat, sender, stage, status, detail, elapsed_ms, Value::Null);
    if stage == "vision"
        && status == "ok"
        && detail == "图片分析完成并写入记忆"
        && elapsed_ms >= lock().slow.get(chat).copied().unwrap_or(10000)
    {
        audit::warn(chat, sender, "vision_slow", elapsed_ms);
    }
}
fn record(
    chat: &str,
    sender: &str,
    stage: &str,
    status: &str,
    detail: &str,
    elapsed_ms: u64,
    meta: Value,
) {
    let mut l = lock();
    if chat.is_empty() || l.off.contains(chat) || (stage == "audit" && l.quiet.contains(chat)) {
        return;
    }
    let key = (chat.to_owned(), sender.to_owned());
    l.seq += 1;
    let id = l.seq;
    let start = stage == "receive"
        || stage == "capture" && status == "wait" && !l.recent.contains_key(&key);
    if !sender.is_empty() && (start || !l.recent.contains_key(&key)) {
        l.recent.insert(
            key.clone(),
            (
                format!("{}-{id}", chrono::Utc::now().timestamp_millis()),
                Instant::now(),
            ),
        );
    }
    let trace_id = TURN
        .try_with(Clone::clone)
        .ok()
        .filter(|v| !v.is_empty())
        .or_else(|| l.recent.get(&key).map(|p| p.0.clone()))
        .unwrap_or_default();
    let mut row = json!({"id":id,"at":chrono::Utc::now().to_rfc3339(),"chat":chat,"sender":sender,"stage":stage,
        "status":status,"detail":detail.chars().take(180).collect::<String>(),"elapsed_ms":elapsed_ms,"trace_id":trace_id});
    if stage == "audit" {
        row["code"] = meta["code"].clone();
    } else if meta.is_object() {
        row["meta"] = meta;
    }
    l.rows.push_front(row);
    l.rows.truncate(1200);
}
pub(crate) fn view(rules: &[Rule], chat: &str) -> Value {
    let l = lock();
    let allowed = |name: &str| {
        (chat.is_empty() || chat == name) && rules.iter().any(|r| r.chat == name && r.mode != "off")
    };
    let items: Vec<_> = l
        .rows
        .iter()
        .filter(|v| {
            v["chat"].as_str().is_some_and(|c| {
                allowed(c)
                    && rules
                        .iter()
                        .any(|r| r.chat == c && r.policy["trace_enabled"] != false)
            })
        })
        .take(400)
        .collect();
    let windows: Vec<_> = l
        .windows
        .iter()
        .filter(|(s, _)| allowed(s))
        .map(|(_, v)| v)
        .collect();
    json!({"items":items,"windows":windows})
}
