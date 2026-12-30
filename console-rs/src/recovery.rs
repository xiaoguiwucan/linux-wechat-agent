//! Passive catch-up after startup or reconnect. This module owns no model,
//! live-message queue or delivery capability. It stores separate historical
//! evidence, including unverified rows that must never be used as memory.
use crate::{store::Rule, workspace::text, App};
use chrono::{SecondsFormat, Utc};
use serde_json::{json, Value};
use std::{
    collections::{BTreeSet, VecDeque},
    sync::Arc,
    time::{Duration, Instant},
};

mod evidence;
mod persist;
pub(crate) use evidence::{clock, former_tail, image_uid};
pub(crate) use persist::{confirm_image, history, linked_photo};
type R<T> = Result<T, String>;

fn enabled(rule: &Rule) -> bool {
    rule.mode != "off"
        && rule.policy["recovery_enabled"] != false
        && !rule.chat.trim().is_empty()
        && !crate::discovery::ambiguous(&rule.chat)
}
fn limit(rule: &Rule) -> usize {
    rule.policy["recovery_limit"]
        .as_u64()
        .unwrap_or(100)
        .clamp(10, 500) as usize
}
fn cutoff(rule: &Rule, now: i64) -> i64 {
    now - rule.policy["recovery_lookback_hours"]
        .as_i64()
        .unwrap_or(24)
        .clamp(1, 168)
        * 3600
}
fn stamp(at: i64) -> String {
    chrono::DateTime::from_timestamp(at, 0)
        .filter(|_| at > 0)
        .map(|t| t.to_rfc3339_opts(SecondsFormat::Secs, true))
        .unwrap_or_default()
}
fn unique<'a>(rows: &'a [Value], name: &str) -> Option<&'a Value> {
    let mut iter = rows.iter().filter(|r| r["name"] == name);
    let row = iter.next()?;
    (row["duplicate"] == false && iter.next().is_none()).then_some(row)
}

// Share the existing monitor's first observation. Another poller would race
// the live scheduler for unread badges and double the desktop read traffic.
pub(crate) struct Sample {
    window: Option<u64>,
    sessions: Vec<Value>,
    safe: bool,
}
impl Sample {
    pub(crate) fn read(frame: &Value) -> Self {
        Self {
            window: frame["window_id"]
                .as_u64()
                .filter(|_| frame["signed_out"] != true && frame["logged_in"] == true),
            safe: frame["draft"] == false
                && frame["popup"] != true
                && (frame["switchable"] == true
                    || frame["detached"].as_array().is_some_and(|a| {
                        a.iter().any(|r| {
                            r["detached_verified"] == true
                                && r["draft"] == false
                                && r["panel_open"] == false
                        })
                    })),
            sessions: frame["sessions"].as_array().cloned().unwrap_or_default(),
        }
    }
}

struct Ticket {
    name: String,
    original: Option<Value>,
    manual: bool,
    at: i64,
    created: Instant,
    ready: Instant,
    attempts: usize,
    retry: Option<PhotoRetry>,
}
struct PhotoRetry {
    entries: Vec<Value>,
    origin: Option<String>,
    revision: String,
}
impl Ticket {
    fn new(name: &str, row: Option<&Value>, manual: bool) -> Self {
        Self {
            name: name.into(),
            original: row.cloned(),
            manual,
            at: Utc::now().timestamp(),
            created: Instant::now(),
            ready: Instant::now(),
            attempts: 0,
            retry: None,
        }
    }
    fn defer(&mut self, now: Instant) -> bool {
        let Some(&secs) = [3_u64, 8, 20, 45, 90].get(self.attempts) else {
            return false;
        };
        if now.saturating_duration_since(self.created) > Duration::from_secs(240) {
            return false;
        }
        self.ready = now + Duration::from_secs(secs);
        self.attempts += 1;
        true
    }
}
#[derive(Default)]
pub(crate) struct State {
    window: Option<u64>,
    seen: BTreeSet<String>,
    queue: VecDeque<Ticket>,
    current: Option<String>,
    heartbeat: Option<Instant>,
}

impl State {
    fn due(&mut self, now: Instant) -> Option<Ticket> {
        self.queue
            .iter()
            .position(|item| item.ready <= now)
            .and_then(|index| self.queue.remove(index))
    }
    pub(crate) fn disconnected(&self, sample: Option<&Sample>) -> bool {
        self.window.is_some() && self.window != sample.and_then(|s| s.window)
    }
    pub(crate) fn forget(&mut self, chat: &str) {
        self.queue.retain(|t| t.name != chat);
        self.seen.remove(chat);
    }
    pub(crate) fn observe(&mut self, sample: Option<Sample>, rules: &[Rule]) {
        let window = sample.as_ref().and_then(|s| s.window);
        if window != self.window {
            self.window = window;
            self.seen.clear();
            self.heartbeat = None;
            self.queue.retain(|t| t.manual);
        }
        let Some(s) = sample.filter(|s| s.safe && s.window.is_some()) else {
            return;
        };
        for rule in rules.iter().filter(|r| enabled(r)) {
            let name = &rule.chat;
            if self.seen.contains(name) {
                continue;
            }
            let Some(row) = unique(&s.sessions, name) else {
                continue;
            };
            self.seen.insert(name.clone());
            if self.current.as_ref() != Some(name) && !self.queue.iter().any(|t| &t.name == name) {
                self.queue.push_back(Ticket::new(name, Some(row), false));
            }
        }
    }
    fn phase(&self, name: &str) -> &'static str {
        if self.current.as_deref() == Some(name) {
            "scanning"
        } else if self.queue.iter().any(|t| t.name == name) {
            "queued"
        } else if self.window.is_none() {
            "offline"
        } else if !self.seen.contains(name) {
            "hidden"
        } else {
            "idle"
        }
    }
}

pub(crate) async fn status(s: &App, chat: &str) -> R<Value> {
    let rule = s.store.for_chat(chat).await?.ok_or("请先选择已有群规则")?;
    let mut report = persist::status(s, chat).await?;
    let phase = if enabled(&rule) {
        s.monitor.lock().await.recovery.phase(chat)
    } else {
        "disabled"
    };
    report["phase"] = json!(phase);
    report["running"] = json!(matches!(phase, "scanning" | "queued"));
    report["enabled"] = json!(enabled(&rule));
    Ok(report)
}
pub(crate) async fn scan(s: &Arc<App>, chat: &str) -> R<Value> {
    let rule = s.store.for_chat(chat).await?.ok_or("请先选择已有群规则")?;
    if !enabled(&rule) {
        return Err("本群未启用补收或群名不唯一".into());
    }
    if std::env::var("WORKSPACE_READ_ONLY_TEST").as_deref() == Ok("1") {
        // QA has no watcher. Capture the *currently selected* group only.
        // Never open, restore, download, enqueue or send from this branch.
        let frame = s.desktop.snapshot().await?;
        let t = Ticket::new(chat, None, true);
        let (items, warning) = evidence::visible(&frame, &t, &rule, cutoff(&rule, t.at))?;
        let count = items.len();
        persist::save(s, &rule, items, vec![], warning).await?;
        let mut report = status(s, chat).await?;
        report["ok"] = json!(true);
        report["queued"] = json!(false);
        report["scanned"] = json!(count);
        report["phase"] = json!("idle");
        return Ok(report);
    }
    let mut m = s.monitor.lock().await;
    let state = &mut m.recovery;
    if state.current.as_deref() != Some(chat) {
        state.queue.retain(|t| t.name != chat);
        state.queue.push_front(Ticket::new(chat, None, true));
    }
    Ok(json!({"ok":true,"queued":true,"chat":chat,"phase":state.phase(chat)}))
}

struct Selection {
    frame: Value,
    origin: Option<String>,
}
async fn inspect(s: &App, t: &Ticket, rules: &[Rule]) -> R<Option<Selection>> {
    // Busy desktop, pending speech or user input means retry later. Never
    // queue a write behind a real reply and never search or touch the editor.
    if t.attempts > 0 && !crate::directory::available(s).await {
        return Ok(None);
    }
    let Ok(_lock) = s.write.try_lock() else {
        return Ok(None);
    };
    let frame = s.desktop.snapshot().await?;
    if rules
        .iter()
        .any(|r| r.chat == t.name && r.policy["window_monitor"] != false)
        && !crate::discovery::ambiguous(&t.name)
        && frame["popup"] != true
        && !s.monitor.lock().await.reserved(&frame, rules)
    {
        let room = s.desktop.room_snapshot(&t.name).await?;
        if room["detached_verified"] == true {
            if room["draft"] != false
                || room["popup"] != false
                || room["panel_open"] != false
                || room["searching"] != false
            {
                return Ok(None);
            }
            return Ok(Some(Selection {
                frame: room,
                origin: None,
            }));
        }
    }
    if frame["switchable"] != true || frame["draft"] != false || frame["panel_open"] == true {
        return Ok(None);
    }
    if crate::discovery::ambiguous(&t.name) {
        return Err("同名群无法安全核验".into());
    }
    let row = unique(
        frame["sessions"].as_array().ok_or("未找到微信会话列表")?,
        &t.name,
    )
    .ok_or("目标群未在会话列表中唯一显示")?;
    if s.monitor.lock().await.reserved(&frame, rules) {
        return Ok(None);
    }
    if row["selected"] == true && frame["active"] == t.name {
        return Ok(Some(Selection {
            frame,
            origin: None,
        }));
    }
    if t.retry.is_some() {
        // A user or a live turn has switched away. A deferred download
        // is not authority to drag them back to the previous room.
        return Err("原图待补收，当前会话已切换，请回到原群核对".into());
    }
    if let Some(old) = &t.original {
        let prior = crate::desktop::image_hint(text(old, "preview"));
        if prior.is_some()
            && (prior != crate::desktop::image_hint(text(row, "preview"))
                || text(old, "time") != text(row, "time"))
        {
            return Err("原图待补收，原会话预览已变化".into());
        }
    }
    // An unseen change belongs to the live watcher. Do not clear that badge.
    if t.original.as_ref().is_some_and(|old| {
        text(old, "preview") != text(row, "preview") && row["unread"].as_u64().unwrap_or(0) > 0
    }) {
        return Ok(None);
    }
    let origin = (frame["verified"] == true).then(|| text(&frame, "active").to_owned());
    let selected = s.desktop.inspect_session(&frame, &t.name).await?;
    Ok(Some(Selection {
        frame: selected,
        origin,
    }))
}
async fn restore(s: &App, selection: &Selection, rules: &[Rule]) {
    let Some(name) = selection.origin.as_deref().filter(|s| !s.is_empty()) else {
        return;
    };
    let Ok(_lock) = s.write.try_lock() else {
        return;
    };
    let Ok(current) = s.desktop.snapshot().await else {
        return;
    };
    if current != selection.frame
        || current["switchable"] != true
        || !current["sessions"]
            .as_array()
            .and_then(|a| unique(a, name))
            .is_some_and(|r| r["unread"] == 0)
        || s.monitor.lock().await.reserved(&current, rules)
    {
        return;
    }
    let _ = s.desktop.restore_chat(&current, name).await;
}

fn pending(entries: Vec<Value>, report: &Value) -> Vec<Value> {
    let contains = |field: &str, entry: &Value| {
        report[field]
            .as_array()
            .is_some_and(|ids| ids.contains(&entry["uid"]))
    };
    entries
        .into_iter()
        .filter(|e| {
            e["eligible"] == true
                && contains("pending_uids", e)
                && !contains("captured_uids", e)
                && !contains("duplicate_uids", e)
        })
        .collect()
}

async fn capture_photos(
    s: &Arc<App>,
    t: &mut Ticket,
    window: &Selection,
    entries: Vec<Value>,
    rules: &[Rule],
) -> R<bool> {
    if !entries.iter().any(|e| e["eligible"] == true) {
        return Ok(true);
    }
    // Recheck after storing metadata, since a live message may have become
    // ready between the initial snapshot and the media operation.
    let retry = if s.monitor.lock().await.reserved(&window.frame, rules) {
        entries
            .into_iter()
            .filter(|e| e["eligible"] == true)
            .collect()
    } else {
        let report = crate::photos::backfill(s, &window.frame, &entries).await?;
        if !text(&report, "last_error").is_empty() {
            persist::error(s, &t.name, text(&report, "last_error")).await?;
        }
        if report["retryable"] != true {
            return Ok(true);
        }
        pending(entries, &report)
    };
    if retry.is_empty() {
        return Ok(true);
    }
    t.retry = Some(PhotoRetry {
        entries: retry,
        origin: window.origin.clone(),
        revision: crate::workspace::revision(&window.frame),
    });
    persist::error(s, &t.name, "原图待补收，微信繁忙，等待空闲后重试").await?;
    Ok(false)
}

async fn process(s: &Arc<App>, t: &mut Ticket) -> R<bool> {
    let rules = s.store.rules().await?;
    let Some(rule) = rules.iter().find(|r| r.chat == t.name && enabled(r)) else {
        return Ok(true);
    };
    if t.retry.is_some() {
        if rule.policy["image_capture"] != true {
            return Ok(true);
        }
        let Some(mut window) = inspect(s, t, &rules).await? else {
            return Ok(false);
        };
        let Some(retry) = t.retry.take() else {
            return Ok(true);
        };
        if crate::workspace::revision(&window.frame) != retry.revision {
            if let Some((index, uid, _, _, true)) = linked_photo(s, rule, &window.frame).await? {
                if retry.entries.len() == 1 && retry.entries[0]["uid"] == uid {
                    let mut entries = retry.entries;
                    entries[0]["index"] = json!(index);
                    return capture_photos(s, t, &window, entries, &rules).await;
                }
            }
        }
        if crate::workspace::revision(&window.frame) != retry.revision
            || !retry.entries.iter().all(|e| {
                e["index"]
                    .as_u64()
                    .and_then(|i| image_uid(&window.frame, i as usize))
                    .is_some_and(|uid| {
                        e["uid"] == uid
                            || former_tail(
                                &window.frame,
                                text(e, "uid"),
                                e["timestamp"].as_i64().unwrap_or_default(),
                                text(e, "sender"),
                            )
                            .is_some_and(|i| e["index"] == i)
                    })
            })
        {
            return Err("原图待补收，原消息位置或内容已变化，请在本群核对".into());
        }
        window.origin = retry.origin;
        let done = capture_photos(s, t, &window, retry.entries, &rules).await?;
        if done {
            restore(s, &window, &rules).await
        }
        return Ok(done);
    }
    let (mut after, previous) = persist::boundary(s, t, rule).await?;
    // A pre-upgrade scan may already have advanced both watermarks despite
    // a busy desktop. Only the same named, timed image can reopen that gap.
    let outstanding = persist::pending_photo(s, t, rule).await?;
    if let Some(at) = outstanding {
        after = after.min(at)
    }
    let request = outstanding.is_some() || evidence::worth_opening(t, rule, previous);
    let selection = if request {
        match inspect(s, t, &rules).await {
            Ok(None) if t.created.elapsed() < Duration::from_secs(120) => return Ok(false),
            other => other,
        }
    } else {
        Ok(None)
    };
    let mut error = String::new();
    let selected = match selection {
        Ok(Some(window)) => Some(window),
        Ok(None) => {
            if request {
                error = "桌面繁忙，本轮仅核对已有导入记录".into();
            }
            None
        }
        Err(reason) => {
            error = reason;
            None
        }
    };
    let mut native = Vec::new();
    if let Some(window) = &selected {
        match evidence::visible(&window.frame, t, rule, after) {
            Ok((items, warning)) => {
                native = items;
                error = warning;
            }
            Err(reason) => error = reason,
        }
    }
    if let Some(window) = &selected {
        if let Some((i, uid, sender, at, pending)) = linked_photo(s, rule, &window.frame).await? {
            native.retain(|item| item.index != Some(i));
            if pending && native.len() < limit(rule) {
                native.push(evidence::Item {
                    uid,
                    sender,
                    at,
                    clock: String::new(),
                    body: "[图片]".into(),
                    kind: "image",
                    source: "pelorus",
                    evidence: "preview_tail",
                    index: Some(i),
                    mention: false,
                });
            }
        }
    }
    let r = rule.clone();
    let at = t.at;
    let archive = tokio::task::spawn_blocking(move || evidence::archive(&r, after, at))
        .await
        .map_err(|_| "只读历史核对中断")?;
    let archive = match archive {
        Ok(rows) => rows,
        Err(e) => {
            error = e;
            Vec::new()
        }
    };
    if s.store
        .for_chat(&rule.chat)
        .await?
        .as_ref()
        .map(|r| json!(r))
        != Some(json!(rule))
        || !enabled(rule)
    {
        return Ok(true);
    }
    let photos = persist::save(s, rule, native, archive, error).await?;
    if let Some(window) = &selected {
        if rule.policy["image_capture"] == true
            && !photos.is_empty()
            && !capture_photos(s, t, window, photos, &rules).await?
        {
            return Ok(false);
        }
        restore(s, window, &rules).await;
    }
    Ok(true)
}

pub(crate) async fn watch(s: Arc<App>) {
    if persist::reconcile(&s).await.is_err() {
        tracing::warn!("历史原图入库状态核对失败");
    }
    loop {
        tokio::time::sleep(Duration::from_millis(850)).await;
        let (ticket, heartbeat) = {
            let mut m = s.monitor.lock().await;
            let state = &mut m.recovery;
            let pulse = if state.window.is_some()
                && state.heartbeat.is_none_or(|t| t.elapsed().as_secs() >= 20)
            {
                state.heartbeat = Some(Instant::now());
                state.seen.clone()
            } else {
                BTreeSet::new()
            };
            let next = state.due(Instant::now());
            state.current = next.as_ref().map(|t| t.name.clone());
            (next, pulse)
        };
        if !heartbeat.is_empty() && persist::heartbeat(&s, heartbeat).await.is_err() {
            tracing::warn!("历史补收在线状态暂时无法写入");
        }
        let Some(mut t) = ticket else { continue };
        let mut done = match process(&s, &mut t).await {
            Ok(done) => done,
            Err(reason) => {
                let _ = persist::error(&s, &t.name, &reason).await;
                true
            }
        };
        if !done && !t.defer(Instant::now()) {
            let reason = if t.retry.is_some() {
                "原图待补收，微信持续繁忙，请稍后手动扫描"
            } else {
                "桌面持续繁忙，请稍后手动扫描"
            };
            let _ = persist::error(&s, &t.name, reason).await;
            done = true;
        }
        let mut m = s.monitor.lock().await;
        let state = &mut m.recovery;
        state.current = None;
        if !done && !state.queue.iter().any(|q| q.name == t.name) {
            state.queue.push_back(t);
        }
    }
}

#[cfg(test)]
mod tests;
