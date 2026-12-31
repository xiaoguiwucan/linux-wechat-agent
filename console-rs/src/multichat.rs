//! One read per idle poll. Only a newly observed message may authorize a
//! single visible-row inspection. Nothing here types, submits or searches.

mod intake;
mod media;
#[cfg(test)]
mod tests;
mod windows;
pub(crate) use media::{
    asks_about_picture, image_question_wait, photo_question, quoted_photo, rebind_photo,
    verified_late_image,
};

use crate::{
    burst::{Batch, Intervals, Options, Turn},
    desktop::{image_hint, session_hint, Desktop, Hint},
    store::Rule,
    workspace::text,
};
use chrono::Timelike;
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, VecDeque},
    time::{Duration, Instant},
};

// Briefly retain evidence across a Qt tab change or a transient read error.
// A login screen, new window or a prolonged outage always starts afresh.
const GRACE: Duration = Duration::from_secs(60);

#[derive(Clone)]
struct Pending {
    hint: Hint,
    batch: Batch,
    members: Option<u64>,
    image_tail: bool,
    live: bool,
    // A promoted sidebar preview without a clock may justify inspection,
    // but cannot start a reply until the selected session supplies a time.
    needs_clock: bool,
    images: media::Images,
}

#[derive(Clone, Default)]
struct Chat {
    during_send: intake::Samples,
    // Newly seen non-tail album rows awaiting a native author check.
    photos: VecDeque<(Value, Vec<usize>)>,
    visible: bool,
    hidden: bool,
    last_seen: Option<Instant>,
    initialized: bool,
    active: bool,
    status: &'static str,
    previous: Option<Hint>,
    displayed: Option<Hint>,
    awaiting_clock: Option<(Instant, Hint)>,
    unread: u64,
    pending: Option<Pending>,
    image: Option<(String, String)>,
    image_pending: bool,
    image_added: usize,
    image_at: Option<(Instant, u64)>,
    intervals: Intervals,
    activity: VecDeque<Instant>,
    ahead: VecDeque<(Hint, Instant)>,
}

#[derive(Clone, Default)]
pub(crate) struct Scheduler {
    chats: BTreeMap<String, Chat>,
    window: Option<u64>,
    members: Option<u64>,
    sampled: Option<Instant>,
    paused: bool,
    read_only: bool,
    // Only the row names are needed to detect a chat promoted into view.
    sidebar: Vec<String>,
    active: String,
    transcript: Vec<String>,
    mention_cursor: Option<intake::Cursor>,
    late: u8,
    late_rows: usize,
    cadence: Option<Duration>,
    idle: u32,
    #[cfg(test)]
    pub(crate) clock: Option<Instant>,
    // Independent cursors prevent a noisy high-priority group from starving
    // normal groups, even when the sidebar reorders itself on each message.
    cursor: [usize; 2],
    last_priority: bool,
    image_cursor: usize,
    hold_image: bool,
    // Separate overlap, late-preview and window-id cursors. The parent
    // owns each Chat exactly once for cross-window round-robin scheduling.
    windows: BTreeMap<String, Box<Scheduler>>,
    archived: Vec<crate::history_sync::LiveArchive>,
}

fn lines(frame: &Value) -> Vec<String> {
    frame["messages"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|msg| {
            if media::image(msg) {
                "[图片]".into()
            } else {
                text(msg, "text").to_owned()
            }
        })
        .collect()
}

fn tail(frame: &Value) -> Option<&Value> {
    frame["messages"].as_array()?.last()
}

pub(crate) fn appended(old: &[String], new: &[String]) -> usize {
    (1..=old.len().min(new.len()))
        .rev()
        .find(|&n| old[old.len() - n..] == new[..n])
        .map_or(0, |overlap| new.len() - overlap)
}

fn usable(frame: &Value) -> bool {
    frame["verified"] == true
        && frame["panel_open"] != true
        && (frame["focused"] == true || frame["detached_verified"] == true)
        && frame["popup"] == false
        && frame["searching"] == false
        && frame["group"] == true
        && (frame["editable"] == true || frame["detached_verified"] == true)
        && frame["draft"] == false
        && !text(frame, "active").is_empty()
        && frame["window_id"].is_u64()
}

fn source_ready(frame: &Value) -> bool {
    frame["signed_out"] != true
        && frame["popup"] != true
        && frame["searching"] != true
        && frame["draft"] != true
        && frame["window_id"].is_u64()
        && (frame["switchable"] == true || frame["detached_verified"] == true)
        && frame["sessions"].as_array().is_some_and(|s| !s.is_empty())
}

fn recovery_period(rule: &Rule) -> Duration {
    Duration::from_secs(
        rule.policy["room_recovery_seconds"]
            .as_u64()
            .unwrap_or(15)
            .clamp(5, 120),
    )
}

pub(crate) fn recent_clock(clock: &str) -> bool {
    let now = chrono::Local::now();
    // In a minimal runtime without zoneinfo, chrono::Local falls back to UTC.
    let offset = if now.offset().local_minus_utc() == 0
        && std::env::var("TZ").is_ok_and(|tz| tz == "Asia/Shanghai")
    {
        8
    } else {
        0
    };
    recent_minute(clock, (now.hour() + offset) % 24 * 60 + now.minute())
}

fn recent_minute(clock: &str, minute: u32) -> bool {
    let clock = clock.trim_start();
    let yesterday = clock.starts_with("昨天");
    let today = clock.starts_with("今天");
    let clock = clock
        .strip_prefix("今天")
        .or_else(|| clock.strip_prefix("昨天"))
        .unwrap_or(clock)
        .trim_start();
    let period = ["凌晨", "上午", "中午", "下午", "晚上"]
        .into_iter()
        .find(|s| clock.starts_with(s))
        .unwrap_or("");
    let Ok(time) = chrono::NaiveTime::parse_from_str(clock[period.len()..].trim_start(), "%H:%M")
    else {
        return false;
    };
    let hour = match (period, time.hour()) {
        ("凌晨" | "上午", 12) => 0,
        ("下午" | "晚上", h @ 1..=11) | ("中午", h @ 1..=2) => h + 12,
        (_, h) => h,
    };
    let displayed = hour * 60 + time.minute();
    // The unqualified 23:59 can linger across the midnight redraw.
    // Explicit day labels never roll forward by a whole day.
    if yesterday || displayed > minute {
        return !today && minute == 0 && displayed == 1439;
    }
    minute - displayed <= 1
}

fn absent_or_recent(clock: &str) -> bool {
    clock.is_empty() || recent_clock(clock)
}

// A newly visible row must have displaced a previously seen row, not just
// moved upward because unrelated rows above it disappeared or scrolled out.
fn moved_up(rows: &[Value], previous: &[String], row: &Value) -> bool {
    let prior = previous
        .iter()
        .position(|n| n == text(row, "name"))
        .unwrap_or(previous.len());
    rows.iter()
        .skip_while(|r| r["name"] != row["name"])
        .skip(1)
        .any(|r| r["duplicate"] != true && previous[..prior].iter().any(|n| n == text(r, "name")))
}

fn matches_tail(frame: &Value, hint: &Hint) -> bool {
    tail(frame).is_some_and(|m| {
        m["kind"] == "text"
            && m["own"] != true
            && text(m, "sender") == hint.sender
            && crate::desktop::hint_matches_body(m, &hint.body)
    })
}

// A popup may hide the main tree long enough for a child's cursor to
// expire. Recover only a fresh direct question independently observed
// during this gap. A picture preview alone can never identify its author.
fn resume_direct(
    rule: &Rule,
    frame: &Value,
    before: &(Instant, Vec<String>),
    now: Instant,
    preview: Option<&Hint>,
    image_author: Option<&str>,
) -> Option<Hint> {
    let rows = frame["messages"].as_array()?;
    let last = rows.last()?;
    let paired = image_author.is_some();
    let index = rows.len().checked_sub(1 + usize::from(paired))?;
    let row = &rows[index];
    let body = text(row, "text");
    let sender = text(last, "sender");
    let clock = text(row, "time");
    if row["kind"] != "text"
        || row["own"] == true
        || !row["quoted_target"].is_null()
        || sender.is_empty()
        || !absent_or_recent(text(last, "time"))
        || !absent_or_recent(clock)
        || before.1.iter().any(|v| v == body)
        || rows.iter().filter(|v| v["text"] == body).count() != 1
        || (!text(row, "sender").is_empty() && row["sender"] != sender)
        || frame["verified_authors"]
            .get(index.to_string())
            .is_some_and(|v| v != sender)
        || crate::scope::ambiguous_for_merge(&rule.chat, sender)
    {
        return None;
    }
    if let Some(author) = image_author {
        if author != sender
            || last["kind"] != "image"
            || last["own"] == true
            || !last["quoted_target"].is_null()
            || image_question_wait(rule, body).is_none()
        {
            return None;
        }
    } else if !preview.is_some_and(|h| matches_tail(frame, h)) {
        return None;
    }
    let hint = Hint {
        sender: sender.into(),
        body: body.into(),
    };
    crate::feed::resume_direct(rule, &hint, before.0, now, paired).then_some(hint)
}

impl Scheduler {
    fn now(&self) -> Instant {
        #[cfg(test)]
        if let Some(at) = self.clock {
            return at;
        }
        Instant::now()
    }
    pub(crate) fn take_photos(&mut self, rule: &Rule) -> Option<(Value, Vec<usize>)> {
        self.chats.get_mut(&rule.chat)?.photos.pop_front()
    }
    pub(crate) fn take_archived(&mut self) -> Vec<crate::history_sync::LiveArchive> {
        std::mem::take(&mut self.archived)
    }
    pub(crate) fn queue(&self) -> Vec<Value> {
        let now = self.now();
        self.chats
            .iter()
            .filter_map(|(name, slot)| slot.pending.as_ref().map(|p| p.batch.queue_item(name, now)))
            .collect()
    }
    // Qt often projects our own echo with no author. A subsequent
    // identical question from the same member is a new turn. Keep the
    // transcript and last sidebar hint to prevent preview-only replays.
    pub(crate) fn confirmed_echo(&mut self, chat: &str) {
        if let Some(slot) = self.chats.get_mut(chat) {
            slot.displayed = None;
        }
    }
    pub(crate) fn forget(&mut self, chat: &str) {
        self.chats.remove(chat);
        self.windows.remove(chat);
    }

    // Background navigation calls this with a fresh, read-only snapshot
    // before each switch. It must not consume an arrival or clear a badge
    // while the message watcher has not yet examined the change.
    pub(crate) fn needs_poll(&self, frame: &Value, rules: &[Rule]) -> bool {
        // A detached recovery snapshot has its own window id and transcript,
        // but the parent owns the pending queues for *all* monitored chats.
        let active = text(frame, "active");
        let detached = frame["detached_verified"] == true;
        let cursor = if detached {
            let Some(child) = self.windows.get(active) else {
                return true;
            };
            if !usable(frame)
                || frame["desktop_read_only"] == true
                || child.paused
                || child.read_only
            {
                return true;
            }
            child.as_ref()
        } else {
            self
        };
        if cursor.window != frame["window_id"].as_u64()
            || self.late > 0
            || self.windows.values().any(|child| child.late > 0)
        {
            return true;
        }
        let rows = frame["sessions"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        rules
            .iter()
            .filter(|r| r.mode != "off" && !crate::discovery::ambiguous(&r.chat))
            .any(|rule| {
                let Some(slot) = self.chats.get(&rule.chat) else {
                    return true;
                };
                if slot.pending.is_some()
                    || slot.image_pending
                    || !slot.ahead.is_empty()
                    || crate::feed::waiting(rule)
                {
                    return true;
                }
                let Some(row) = rows.iter().find(|s| s["name"] == rule.chat) else {
                    return false;
                };
                if row["duplicate"] == true {
                    return false;
                }
                !slot.visible
                    || !slot.initialized
                    || row["unread"].as_u64().unwrap_or_default() > slot.unread
                    || session_hint(text(row, "preview"), &rule.self_name)
                        .is_some_and(|(h, _, _)| Some(&h) != slot.previous.as_ref())
                    || (active == rule.chat
                        && (detached || !self.windows.contains_key(active))
                        && cursor.active == rule.chat
                        && cursor.transcript != lines(frame))
            })
    }

    pub(crate) fn delay(&self) -> Option<f64> {
        let cadence = self.cadence?;
        if self.paused && self.windows.values().all(|w| w.paused) {
            return Some(cadence.as_secs_f64());
        }
        let now = self.now();
        let deadline = self
            .chats
            .iter()
            .filter(|(name, c)| c.visible && !self.windows.get(*name).is_some_and(|w| w.read_only))
            .filter_map(|(_, c)| c.pending.as_ref().map(|p| p.batch.remaining(now)))
            .min();
        let delay = if self.late > 0
            || self.windows.values().any(|w| w.late > 0)
            || self.chats.values().any(|c| !c.ahead.is_empty())
        {
            Duration::from_millis(180)
        } else if let Some(d) = deadline {
            d.min(cadence.min(Duration::from_millis(300)))
                .max(Duration::from_millis(50))
        } else if self.idle > 90 {
            (cadence * 2).min(Duration::from_millis(1100))
        } else {
            cadence
        };
        Some(delay.as_secs_f64())
    }
    pub(crate) fn info(&self) -> Value {
        Value::Object(
            self.chats
                .iter()
                .map(|(name, state)| {
                    (
                        name.clone(),
                        json!({
                            "status":state.status,"visible":state.visible,"source":crate::feed::status(name),
                            "active":state.active,"pending":state.pending.is_some()
                        }),
                    )
                })
                .collect(),
        )
    }

    #[cfg(test)]
    pub(crate) async fn next(
        &mut self,
        desktop: &Desktop,
        rules: &[Rule],
    ) -> Result<Option<(Rule, Value)>, String> {
        Ok(self
            .next_turn(desktop, rules)
            .await?
            .map(|(r, v, _)| (r, v)))
    }

    #[cfg(test)]
    pub(crate) async fn next_turn(
        &mut self,
        desktop: &Desktop,
        rules: &[Rule],
    ) -> Result<Option<(Rule, Value, Vec<Turn>)>, String> {
        self.capture(desktop, rules, &BTreeMap::new(), |_| {}).await
    }

    /// Continue observing full lanes while allowing another group to advance.
    /// The caller owns the workspace lock only through capture and selection.
    pub(crate) async fn capture(
        &mut self,
        desktop: &Desktop,
        rules: &[Rule],
        full: &BTreeMap<String, bool>,
        mut observe: impl FnMut(&Value),
    ) -> Result<Option<(Rule, Value, Vec<Turn>)>, String> {
        if rules.is_empty() {
            *self = Self::default();
            return Ok(None);
        }
        let mut frame = match desktop.poll_rooms(rules).await {
            Ok(frame) => frame,
            Err(error) => {
                // Never convert pre-existing unread badges into fresh input
                // after a transport outage. Recovery can inspect them offline.
                self.window = None;
                self.pause(rules, "微信暂不可用，等待重新核对");
                return Err(error);
            }
        };
        self.attest_new(desktop, &mut frame, rules).await;
        self.merge_witnesses(&frame, rules);
        self.observe(&frame, rules);
        observe(&frame);
        for window in frame["detached"].as_array().into_iter().flatten() {
            if self.window_frame(window) {
                observe(window);
            }
        }
        self.idle = if self
            .chats
            .values()
            .any(|c| c.pending.is_some() || c.image_pending)
        {
            0
        } else {
            self.idle.saturating_add(1)
        };
        self.cadence = rules.iter().map(|r| Options::from_rule(r).cadence()).min();
        let Some(index) = self.choose(rules, full) else {
            // Photos never enter text resolution. Prioritize ready text,
            // then inspect at most one fresh named image in a visible room.
            if !self.paused && self.late == 0 && !self.hold_image {
                for offset in 0..rules.len() {
                    let index = (self.image_cursor + offset) % rules.len();
                    let name = &rules[index].chat;
                    let Some(slot) = self.chats.get_mut(name) else {
                        continue;
                    };
                    if !slot.visible || slot.active || !slot.image_pending {
                        continue;
                    }
                    slot.image_pending = false;
                    self.image_cursor = index + 1;
                    let mut selected = desktop.inspect_session(&frame, name).await?;
                    observe(&selected);
                    if let Some(detached) = frame.get("detached") {
                        selected["detached"] = detached.clone();
                    }
                    self.observe(&selected, rules);
                    break;
                }
            }
            return Ok(None);
        };
        let rule = &rules[index];
        let selected = if self.windows.contains_key(&rule.chat) {
            let Some(selected) = frame["detached"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|w| w["active"] == rule.chat && self.window_frame(w))
            else {
                return Ok(None);
            };
            selected.clone()
        } else if rule.chat == self.active {
            frame
        } else {
            match desktop.inspect_session(&frame, &rule.chat).await {
                Ok(selected) => {
                    observe(&selected);
                    selected
                }
                Err(error) => {
                    // No replay after a changed window, failed inspection or
                    // an ambiguous click. Keep all other groups' observations.
                    if let Some(slot) = self.chats.get_mut(&rule.chat) {
                        slot.pending = None;
                        slot.status = "切换未确认，等待核对新消息";
                    }
                    return Err(error);
                }
            }
        };
        let Some(pending) = self.confirm(&selected, &rule.chat) else {
            return Ok(None);
        };
        let turn = if rule.strategy == "persona" {
            // Keep the Pelorus snapshot unmodified for the final delivery check.
            let mut evidence = selected.clone();
            crate::feed::enrich(
                rule,
                &mut evidence,
                pending.batch.observed_rows(),
                pending.live,
            );
            let rows = evidence["messages"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_default();
            let now = self.now();
            let rate = self.chats[&rule.chat]
                .activity
                .iter()
                .filter(|at| now.saturating_duration_since(**at) < Duration::from_secs(60))
                .count();
            let elapsed = pending.batch.age(now).as_millis() as u64;
            if pending.images.single_uid.is_some() {
                let Some(turn) = media::single_turn(&pending, rule, &selected, now, rate) else {
                    return Ok(None);
                };
                crate::trace::emit(
                    &rule.chat,
                    &pending.hint.sender,
                    "merge",
                    "ok",
                    "未收到配文，已核对本群新图片行，等待原图核验",
                    elapsed,
                );
                return Ok(Some((rule.clone(), selected, vec![turn])));
            }
            let Some(mut turn) = pending.batch.resolve(rows, rule, now, rate) else {
                crate::trace::emit(
                    &rule.chat,
                    &pending.hint.sender,
                    "merge",
                    "skip",
                    crate::burst::skip_reason(rows, rule),
                    elapsed,
                );
                if let Some(entry) = crate::history_sync::extract_live_archive(
                    rule,
                    rows,
                    &pending.hint.sender,
                    chrono::Utc::now().timestamp(),
                ) {
                    if self.archived.len() < 32 {
                        self.archived.push(entry);
                    }
                }
                return Ok(None);
            };
            media::annotate(rule, &selected, &mut turn, &pending.images);
            if let [only] = turn.as_mut_slice() {
                if only.newest["share_kind"] == "folded"
                    && matches!(text(&rule.policy, "topic_mode"), "auto" | "observe")
                    && rule.mode == "auto"
                    && rule.policy["topic_folded_enabled"] != false
                    && rule.policy["quote_mode"] != "off"
                    && rule.policy["natural_chat"] != false
                    && rule.policy["semantic"] != false
                    && rule.policy["atmosphere_enabled"] != false
                    && tail(&selected).is_some_and(|v| {
                        v["share_hash"] == only.newest["share_hash"]
                            && recent_clock(text(v, "time"))
                    })
                {
                    let sender = text(&only.newest, "sender").to_owned();
                    match desktop.expand_folded(&selected).await {
                        Ok(body) => {
                            only.newest["share_body"] = json!(body);
                            only.newest["share_verified"] = json!(true);
                            only.newest["share_truncated"] = json!(false);
                            if let Some(last) = only.transcript.last_mut() {
                                last.clone_from(&only.newest);
                            }
                            crate::trace::emit(
                                &rule.chat,
                                &sender,
                                "receive",
                                "ok",
                                "微信原生引用已核对折叠消息作者和完整分享文字",
                                0,
                            );
                        }
                        Err(_) => crate::trace::emit(
                            &rule.chat,
                            &sender,
                            "receive",
                            "wait",
                            "未能复核折叠全文，仅保留已核实预览，禁止按前缀发送",
                            0,
                        ),
                    }
                }
            }
            turn
        } else {
            Vec::new()
        };
        Ok(Some((rule.clone(), selected, turn)))
    }

    fn pause(&mut self, rules: &[Rule], status: &'static str) {
        self.paused = true;
        for rule in rules {
            let slot = self.chats.entry(rule.chat.clone()).or_default();
            slot.status = status;
            slot.active = false;
            slot.visible = false;
        }
    }

    fn observe_base(&mut self, frame: &Value, rules: &[Rule]) {
        self.hold_image = false;
        let instant = self.now();
        let window = frame["window_id"].as_u64();
        let recovering = frame["detached_verified"] == true && self.paused && self.window == window;
        let before = if recovering
            && self.active == text(frame, "active")
            && self.members.is_some()
            && self.members == frame["members"].as_u64()
            && usable(frame)
        {
            self.sampled.map(|at| (at, self.transcript.clone()))
        } else {
            None
        };
        let ttl = if recovering {
            rules.first().map_or(GRACE, recovery_period)
        } else {
            GRACE
        };
        let stale = self.paused
            && self
                .sampled
                .is_some_and(|at| instant.saturating_duration_since(at) >= ttl);
        if self.window != window || stale || frame["signed_out"] == true {
            *self = Self::default();
            self.window = window;
        }
        self.chats
            .retain(|name, _| rules.iter().any(|r| &r.chat == name));
        if !source_ready(frame) {
            let status = if frame["draft"] == true || frame["searching"] == true {
                // Never replay a turn the operator may have handled manually.
                self.chats
                    .retain(|name, c| c.pending.is_some() && frame["active"] != *name);
                self.late = 0;
                self.late_rows = 0;
                "正在输入或搜索，已保留微信内容"
            } else {
                "等待微信会话列表可用"
            };
            self.pause(rules, status);
            return;
        }
        self.sampled = Some(instant);
        self.members = frame["members"].as_u64();
        self.paused = false;
        let was_read_only = self.read_only;
        self.read_only = frame["desktop_read_only"] == true;
        let sessions = frame["sessions"].as_array().unwrap();
        let active = text(frame, "active");
        let now = if rules.iter().any(|r| r.chat == active) {
            lines(frame)
        } else {
            Vec::new()
        };
        let same = active == self.active;
        let added = if same {
            appended(&self.transcript, &now)
        } else {
            0
        };
        // A same-body repeat needs an actual extra row after the old tail.
        // A redrawn badge, an independent wakeup or scrolling back to the
        // previous tail cannot by themselves prove a second occurrence.
        let repeated = added > 0
            && self.transcript.last() == now.last()
            && now.last().is_some_and(|body| {
                now.iter().filter(|s| *s == body).count()
                    > self.transcript.iter().filter(|s| *s == body).count()
            });
        // A compact room can lose every old row in one polling interval.
        // Require a changed preview and a fresh clock in addition to the
        // independently matching live tail, never infer the whole viewport.
        let replaced = same
            && added == 0
            && !self.transcript.is_empty()
            && !now.is_empty()
            && self.transcript.last() != now.last();
        let new_penultimate =
            replaced && now.len() >= 2 && !self.transcript.contains(&now[now.len() - 2]);
        if !same || self.transcript != now {
            self.late = 0;
            self.late_rows = 0;
        }
        let late = self.late > 0;
        self.late = self.late.saturating_sub(1);
        self.active = active.to_owned();
        self.transcript = now;
        for rule in rules {
            let slot = self.chats.entry(rule.chat.clone()).or_default();
            if was_read_only
                && slot.pending.as_ref().is_some_and(|p| {
                    p.batch.age(instant) > recovery_period(rule)
                        && p.batch.remaining(instant).is_zero()
                })
            {
                slot.pending = None;
                slot.ahead.clear();
                crate::trace::emit(
                    &rule.chat,
                    "",
                    "merge",
                    "skip",
                    "群窗持续只读，已超出实时续接时限，保留历史核对",
                    0,
                );
            }
            let mut rows = sessions.iter().filter(|s| s["name"] == rule.chat);
            let Some(row) = rows.next() else {
                if slot
                    .last_seen
                    .is_some_and(|at| instant.saturating_duration_since(at) >= GRACE)
                {
                    *slot = Chat::default();
                }
                slot.active = false;
                slot.visible = false;
                slot.hidden = true;
                slot.image_pending = false;
                slot.ahead.clear();
                slot.status = "等待新消息将会话带入列表";
                continue;
            };
            if row["duplicate"] == true || rows.next().is_some() {
                *slot = Chat {
                    status: "同名会话，已跳过",
                    visible: true,
                    ..Chat::default()
                };
                continue;
            }
            let foreground = active == rule.chat;
            let clock = text(row, "time");
            let promoted =
                slot.hidden && recent_clock(clock) && moved_up(sessions, &self.sidebar, row);
            let known = slot.initialized && !slot.hidden;
            slot.initialized = true;
            slot.hidden = false;
            slot.last_seen = Some(instant);
            slot.visible = true;
            slot.active = foreground;
            slot.status = if foreground {
                "正在监听当前群"
            } else {
                "正在监听会话预览"
            };
            let hint = session_hint(text(row, "preview"), &rule.self_name);
            // A transient empty preview must not make the old text new again.
            let previous = hint
                .as_ref()
                .and_then(|(item, _, _)| slot.previous.replace(item.clone()));
            if slot
                .pending
                .as_ref()
                .is_some_and(|p| p.needs_clock && hint.as_ref().is_none_or(|(h, ..)| h != &p.hint))
            {
                // Never merge a tentative, undated sidebar row into the
                // next real arrival, including an immediate photo.
                slot.pending = None;
            }
            let old_unread = slot.unread;
            slot.unread = row["unread"].as_u64().unwrap_or_default();
            let image = image_hint(text(row, "preview"))
                .filter(|sender| {
                    rule.mode != "off"
                        && (rule.policy["image_capture"] == true
                            || (foreground && rule.strategy == "persona")
                            || slot.pending.as_ref().is_some_and(|p| p.batch.priority()))
                        && !matches!(*sender, "我" | "自己" | "Me" | "You")
                        && !sender.eq_ignore_ascii_case(&rule.self_name)
                        && recent_clock(clock)
                })
                .map(|sender| (sender.to_owned(), clock.to_owned()));
            let changed = slot.image != image || slot.unread > old_unread;
            let replacement = foreground
                && replaced
                && known
                && recent_clock(clock)
                && (hint.as_ref().is_some_and(|(h, _, _)| {
                    matches_tail(frame, h)
                        && (previous.as_ref().is_some_and(|p| p != h)
                            || slot.image.is_some()
                            || slot.ahead.iter().any(|(p, _)| p == h))
                }) || (image.is_some() && changed && tail(frame).is_some_and(media::image)));
            let added = if replacement {
                // A previous @ can only enter this fallback with independent
                // evidence. Never absorb arbitrary visible history.
                let pair = new_penultimate && {
                    let idx = self.transcript.len() - 2;
                    frame["verified_authors"]
                        .get(idx.to_string())
                        .is_some_and(Value::is_string)
                        || slot
                            .ahead
                            .iter()
                            .any(|(p, _)| p.body == self.transcript[idx])
                };
                1 + usize::from(pair)
            } else {
                added
            };
            let new_tail = added > 0;
            if foreground
                && known
                && new_tail
                && !replacement
                && recent_clock(clock)
                && rule.policy["image_capture"] == true
                && usable(frame)
            {
                intake::collect_images(slot, frame, added, instant);
            }
            let fresh = image.is_some()
                && (changed || (foreground && new_tail && tail(frame).is_some_and(media::image)));
            slot.image = image;
            if fresh && (known || promoted) {
                slot.image_at = window.map(|w| (instant, w));
                slot.image_added = if foreground {
                    added.max(self.late_rows).max(1)
                } else if known {
                    slot.unread.saturating_sub(old_unread).clamp(1, 24) as usize
                } else {
                    1
                };
            }
            if foreground
                && known
                && new_tail
                && !replacement
                && rule.policy["image_capture"] == true
                && tail(frame).is_some_and(media::image)
            {
                // In a detached room the image row can arrive before the sidebar
                // preview. Remember its position only, never guess the author.
                slot.image_at = window.map(|w| (instant, w));
            }
            if foreground
                && fresh
                && rule.policy["image_capture"] == true
                && tail(frame).is_some_and(|r| r["kind"] == "image")
            {
                self.hold_image = true;
            }
            slot.image_pending = !foreground
                && slot.image.is_some()
                && (slot.image_pending || (fresh && (known || promoted)));
            if slot.image_pending {
                slot.status = "等待核对图片消息";
            }
            slot.ahead
                .retain(|(_, at)| instant.saturating_duration_since(*at) < Duration::from_secs(2));
            let resumed = if foreground
                && absent_or_recent(clock)
                && slot.pending.is_none()
                && (stale || (slot.image.is_some() && added == 2))
            {
                before.as_ref().and_then(|previous| {
                    resume_direct(
                        rule,
                        frame,
                        previous,
                        instant,
                        hint.as_ref().map(|(h, ..)| h),
                        slot.image.as_ref().map(|(sender, _)| sender.as_str()),
                    )
                })
            } else {
                None
            };
            let restored = resumed.is_some()
                || (recovering
                    && !known
                    && foreground
                    && absent_or_recent(clock)
                    && hint.as_ref().is_some_and(|(h, _, _)| {
                        !crate::conversation::bound_mention(&h.body, &rule.self_name)
                            && matches_tail(frame, h)
                            && self
                                .transcript
                                .iter()
                                .filter(|line| **line == h.body)
                                .count()
                                == 1
                            && crate::feed::take_matching(rule, h)
                    }));
            if let Some(question) = resumed {
                if slot.image.is_some() {
                    // Couple only this verified penultimate text with its
                    // immediate picture. Never admit other history rows.
                    slot.image_added = 2;
                    slot.ahead.clear();
                    slot.ahead.push_back((question, instant));
                }
            }
            if !known && !promoted && !restored && slot.pending.is_none() {
                // First sight and ordinary scrolling only establish a baseline.
                slot.displayed = slot.previous.clone();
                slot.intervals.boundary();
                slot.ahead.clear();
                continue;
            }
            if slot.image.is_some() && rule.strategy == "persona" {
                media::observe(
                    slot,
                    rule,
                    frame,
                    instant,
                    known && same && !replacement && (added == 1 || (late && self.late_rows == 1)),
                );
                if foreground && slot.image_added == 0 {
                    self.late = 0;
                    self.late_rows = 0;
                }
                continue;
            }
            if foreground
                && (new_tail || late)
                && tail(frame).is_some_and(|m| {
                    text(m, "sender").is_empty() && (m["kind"] == "text" || m["kind"] == "image")
                })
            {
                if new_tail {
                    self.late = if frame["detached_verified"] == true {
                        12
                    } else {
                        2
                    };
                    self.late_rows = added;
                } else if self.late == 0 {
                    slot.pending = None;
                }
                slot.status = "等待会话预览同步";
                continue;
            }
            if foreground && late {
                self.late = 0;
                // A click may clear the unread badge a frame before Qt has
                // rebuilt the selected preview. The sender must still match.
                if let Some(waiting) = &slot.pending {
                    if self.late_rows == 0 && !matches_tail(frame, &waiting.hint) {
                        slot.pending = None;
                        slot.status = "预览与末条消息不一致，已跳过";
                        continue;
                    }
                }
            }
            let Some((hint, unread, priority)) = hint else {
                slot.intervals.boundary();
                slot.pending = None;
                continue;
            };
            if matches!(hint.sender.as_str(), "我" | "自己" | "Me" | "You")
                || (!rule.self_name.is_empty() && hint.sender.eq_ignore_ascii_case(&rule.self_name))
            {
                slot.intervals.boundary();
                slot.pending = None;
                slot.ahead.clear();
                continue;
            }
            // Qt occasionally updates the preview first. Cache it briefly as
            // corroboration only. A preview alone never starts a foreground
            // turn; its exact text must subsequently appear as a new row.
            if foreground
                && Options::enabled(rule)
                && recent_clock(clock)
                && !new_tail
                && !late
                && previous.as_ref().is_some_and(|p| p != &hint)
                && !matches_tail(frame, &hint)
                && !self.transcript.contains(&hint.body)
            {
                if slot.ahead.len() >= 12 {
                    slot.ahead.pop_front();
                }
                slot.ahead.push_back((hint, instant));
                slot.status = "等待聊天记录同步";
                continue;
            }
            let independent = restored || crate::feed::take_matching(rule, &hint);
            let timed = recent_clock(clock) || (clock.is_empty() && independent);
            if let Some(p) = slot
                .pending
                .as_mut()
                .filter(|p| p.needs_clock && p.hint == hint)
            {
                if timed {
                    p.needs_clock = false;
                } else if !clock.is_empty() {
                    slot.pending = None;
                }
            }
            let waiting = slot.awaiting_clock.as_ref().is_some_and(|(at, h)| {
                *h == hint && instant.saturating_duration_since(*at) <= Duration::from_secs(3)
            });
            if !waiting || !clock.is_empty() || independent {
                slot.awaiting_clock = None;
            }
            let inspect = !foreground
                && !timed
                && clock.is_empty()
                && known
                && previous.is_some()
                && slot.pending.is_none()
                && moved_up(sessions, &self.sidebar, row);
            let incoming = if foreground {
                // Scrolling back down the same conversation can also create
                // a transcript overlap. Its unchanged tail is not a new event.
                let fresh = slot.displayed.as_ref() != Some(&hint) || repeated;
                let matched = matches_tail(frame, &hint);
                if matched && (timed || !clock.is_empty()) {
                    slot.displayed = Some(hint.clone());
                }
                // Navigation can remove the badge before the next poll. A
                // changed, previously observed preview plus an exact group
                // sender/body match proves the new row across that boundary.
                let switched = !same
                    && ((known && previous.as_ref().is_some_and(|p| p != &hint))
                        || (promoted && previous.as_ref() != Some(&hint)));
                (switched
                    || new_tail
                    || independent
                    || waiting
                    || (late && (self.late_rows > 0 || slot.pending.is_none())))
                    && fresh
                    && matched
            } else {
                // Muted chats may have no numeric badge. Require a changed
                // named preview plus current clock or a verified row move.
                // First appearances also need both a move and a fresh clock.
                (previous.as_ref() != Some(&hint) || waiting)
                    && (promoted
                        || independent
                        || waiting
                        || (unread && (previous.is_some() || slot.unread > old_unread))
                        || (known
                            && previous.is_some()
                            && slot.displayed.as_ref() != Some(&hint)
                            && (timed || clock.is_empty())))
            };
            if incoming && !timed && !inspect {
                // A suffix overlap also happens on startup, scrolling or
                // after a popup. The unread count is not a timestamp. Qt
                // may deliver a live notification or the clock a poll later.
                if clock.is_empty() && !waiting {
                    slot.awaiting_clock = Some((instant, hint.clone()));
                }
                if slot.pending.as_ref().is_some_and(|p| p.hint != hint) {
                    slot.pending = None;
                }
                slot.ahead.clear();
                slot.status = "缺少近期消息时间或实时通知，仅核对历史";
                continue;
            }
            if incoming {
                let rows = if foreground {
                    frame["messages"]
                        .as_array()
                        .map(Vec::as_slice)
                        .unwrap_or_default()
                } else {
                    &[]
                };
                let added = if foreground {
                    added.max(self.late_rows).max(1)
                } else if known && !inspect {
                    slot.unread.saturating_sub(old_unread).clamp(1, 12) as usize
                } else {
                    // The remainder of an off-screen unread count may predate startup.
                    1
                };
                let corroborated = media::corroborate(rule, frame, rows, added, slot);
                slot.ahead.clear();
                let rows = corroborated.as_deref().unwrap_or(rows);
                let mut pending = slot.pending.take().unwrap_or_else(|| Pending {
                    hint: hint.clone(),
                    batch: Batch::new(rule, instant),
                    members: None,
                    image_tail: false,
                    live: foreground,
                    needs_clock: inspect,
                    images: media::Images::default(),
                });
                pending.image_tail = false;
                pending.live &= foreground;
                // Capturing an original can itself use up the ordinary merge
                // timer. A specific question can look back at the adjacent
                // new image without waiting for a second upload.
                let earlier = slot.image_at.is_some_and(|(at, w)| {
                    if Some(w) != window {
                        return false;
                    }
                    let age = instant.saturating_duration_since(at);
                    if age <= media::interval(rule) {
                        return true;
                    }
                    added == 1
                        && !replacement
                        && age <= media::question_lookback(rule, &hint.body)
                        && rows.len() >= 2
                        && media::image(&rows[rows.len() - 2])
                        && (rows.len() < 3 || !media::image(&rows[rows.len() - 3]))
                });
                pending.images.advance(frame, added);
                if foreground && rule.policy["image_capture"] == true && Options::enabled(rule) {
                    pending.images.record(frame, added + usize::from(earlier));
                }
                let n = pending
                    .batch
                    .observe(rule, &hint, priority, rows, added, instant);
                crate::trace::emit(
                    &rule.chat,
                    &hint.sender,
                    "receive",
                    "ok",
                    "已核对新增消息预览",
                    0,
                );
                pending
                    .batch
                    .adapt(&mut slot.intervals, &hint.sender, added == 1);
                if pending.images.is_empty() && media::expects_image(rule, &hint.body) {
                    let direct = image_question_wait(rule, &hint.body);
                    pending.batch.await_image(
                        direct.unwrap_or_else(|| media::interval(rule)),
                        direct.is_some(),
                    );
                }
                pending.hint = hint;
                if foreground {
                    let members = frame["members"].as_u64();
                    if pending.members.is_some() && pending.members != members {
                        continue;
                    }
                    pending.members = members;
                    self.late_rows = 0;
                }
                slot.activity
                    .retain(|t| instant.saturating_duration_since(*t) < Duration::from_secs(60));
                slot.activity.extend(std::iter::repeat_n(instant, n));
                slot.pending = Some(pending);
            } else if !slot.ahead.is_empty() && foreground && !matches_tail(frame, &hint) {
                slot.status = "等待聊天记录同步";
                continue;
            } else if slot.pending.as_ref().is_some_and(|p| p.hint != hint) {
                slot.pending = None;
            }
            // An already observed pending turn survives a manual switch and
            // badge clearing. Selection still requires a fresh tail check.
            if let Some(p) = &mut slot.pending {
                if foreground && matches_tail(frame, &p.hint) && p.members.is_none() {
                    p.members = frame["members"].as_u64();
                }
            }
            if let Some(p) = &slot.pending {
                slot.status = if p.batch.remaining(instant).is_zero() {
                    "等待核对新消息"
                } else {
                    "等待同一位群友说完"
                };
            }
        }
        self.sidebar = sessions
            .iter()
            .take(32)
            .map(|r| text(r, "name").to_owned())
            .collect();
    }

    fn choose(&mut self, rules: &[Rule], full: &BTreeMap<String, bool>) -> Option<usize> {
        let instant = self.now();
        // Do not abandon a just-observed message while its preview catches up.
        if self.paused && self.windows.is_empty() {
            return None;
        }
        for priority in [!self.last_priority, self.last_priority] {
            let cursor = self.cursor[usize::from(priority)];
            for step in 0..rules.len() {
                let index = (cursor + step) % rules.len();
                if let Some(can_admit_direct) = full.get(&rules[index].chat) {
                    if !priority || !can_admit_direct {
                        continue;
                    }
                }
                let Some(slot) = self.chats.get(&rules[index].chat) else {
                    continue;
                };
                let guarded = slot.pending.as_ref().is_some_and(|p| p.batch.guarded());
                let source = self
                    .windows
                    .get(&rules[index].chat)
                    .map_or(&*self, Box::as_ref);
                if !slot.visible
                    || (!guarded && !slot.ahead.is_empty())
                    || slot.image_pending
                    || source.paused
                    || source.read_only
                    || (source.late > 0 && !guarded)
                    || source.hold_image
                {
                    continue;
                }
                if slot.pending.as_ref().is_some_and(|p| {
                    p.batch.priority() == priority
                        && p.batch.remaining(instant).is_zero()
                        && (p.images.single_uid.is_none()
                            || p.batch.age(instant) >= media::interval(&rules[index]))
                        && !(!p.images.is_empty()
                            && p.batch.age(instant) < media::interval(&rules[index])
                            && crate::photos::capture_pending(&rules[index].chat, ""))
                }) {
                    self.cursor[usize::from(priority)] = index + 1;
                    self.last_priority = priority;
                    return Some(index);
                }
            }
        }
        self.last_priority = false;
        None
    }

    fn confirm(&mut self, frame: &Value, target: &str) -> Option<Pending> {
        let detached = self.windows.get(target);
        if !usable(frame)
            || text(frame, "active") != target
            || frame["window_id"].as_u64() != detached.map_or(self.window, |w| w.window)
            || (detached.is_some() && !self.window_frame(frame))
        {
            *self = Self::default();
            return None;
        }
        let switched = detached.is_none() && self.active != target;
        if switched {
            self.late_rows = 0;
            if let Some(old) = self.chats.get_mut(&self.active) {
                old.active = false;
                old.ahead.clear();
                if old.pending.is_none() {
                    old.status = "正在监听会话预览";
                }
            }
            self.active = target.to_owned();
            self.transcript = lines(frame);
        }
        let slot = self.chats.get_mut(target)?;
        slot.active = true;
        let mut pending = slot.pending.take()?;
        pending.batch.check_authors(frame);
        let selected_clock = frame["sessions"]
            .as_array()
            .and_then(|sessions| {
                sessions
                    .iter()
                    .find(|r| r["name"] == target && r["duplicate"] != true)
            })
            .map_or("", |r| text(r, "time"));
        if (pending.needs_clock && selected_clock.is_empty())
            || ((pending.needs_clock || switched) && !absent_or_recent(selected_clock))
        {
            slot.status = "群窗未确认近期消息时间，仅核对历史";
            return None;
        }
        if pending.batch.guarded()
            || (!pending.image_tail && matches_tail(frame, &pending.hint))
            || (pending.image_tail && media::matches_image(frame, &pending.hint))
        {
            if pending.members.is_some() && pending.members != frame["members"].as_u64() {
                crate::trace::emit(
                    target,
                    &pending.hint.sender,
                    "merge",
                    "skip",
                    "核对时群成员数量已变化",
                    0,
                );
                return None;
            }
            if !pending.batch.guarded() || matches_tail(frame, &pending.hint) {
                slot.displayed = Some(pending.hint.clone());
            }
            slot.status = "已核对新消息";
            return Some(pending);
        }
        if switched
            && tail(frame).is_some_and(|m| {
                text(m, "sender").is_empty()
                    && text(m, "text") == pending.hint.body
                    && m["kind"] == "text"
            })
        {
            self.late = 2;
            slot.pending = Some(pending);
            slot.status = "等待会话预览同步";
            return None;
        }
        slot.status = "预览与末条消息不一致，已跳过";
        crate::trace::emit(
            target,
            &pending.hint.sender,
            "merge",
            "skip",
            slot.status,
            0,
        );
        None
    }
}
