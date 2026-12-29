//! One read per idle poll. Only a newly observed message may authorize a
//! single visible-row inspection. Nothing here types, submits or searches.

use crate::{
    burst::{Batch, Intervals, Options, Turn},
    desktop::{session_hint, Desktop, Hint},
    store::Rule,
    workspace::text,
};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, VecDeque},
    time::{Duration, Instant},
};

#[derive(Clone)]
struct Pending {
    hint: Hint,
    batch: Batch,
    members: Option<u64>,
    // A verified foreground message may have yielded its turn to another chat.
    // It remains eligible even though the unread badge is already gone.
    foreground: bool,
}

#[derive(Clone, Default)]
struct Chat {
    visible: bool,
    initialized: bool,
    active: bool,
    status: &'static str,
    previous: Option<Hint>,
    displayed: Option<Hint>,
    unread: u64,
    pending: Option<Pending>,
    intervals: Intervals,
    activity: VecDeque<Instant>,
    ahead: VecDeque<(Hint, Instant)>,
}

#[derive(Clone, Default)]
pub(crate) struct Scheduler {
    chats: BTreeMap<String, Chat>,
    window: Option<u64>,
    active: String,
    transcript: Vec<String>,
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
}

fn lines(frame: &Value) -> Vec<String> {
    frame["messages"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|msg| text(msg, "text").to_owned())
        .collect()
}

fn tail(frame: &Value) -> Option<&Value> {
    frame["messages"].as_array()?.last()
}

fn appended(old: &[String], new: &[String]) -> usize {
    (1..=old.len().min(new.len()))
        .rev()
        .find(|&n| old[old.len() - n..] == new[..n])
        .map_or(0, |overlap| new.len() - overlap)
}

fn usable(frame: &Value) -> bool {
    frame["verified"] == true
        && frame["focused"] == true
        && frame["popup"] == false
        && frame["searching"] == false
        && frame["group"] == true
        && frame["editable"] == true
        && frame["draft"] == false
        && !text(frame, "active").is_empty()
        && frame["window_id"].is_u64()
}

fn matches_tail(frame: &Value, hint: &Hint) -> bool {
    tail(frame).is_some_and(|m| {
        m["kind"] == "text"
            && m["own"] != true
            && text(m, "sender") == hint.sender
            && text(m, "text") == hint.body
    })
}

impl Scheduler {
    fn now(&self) -> Instant {
        #[cfg(test)]
        if let Some(at) = self.clock {
            return at;
        }
        Instant::now()
    }
    pub(crate) fn queue(&self) -> Vec<Value> {
        let now = self.now();
        self.chats
            .iter()
            .filter_map(|(name, slot)| slot.pending.as_ref().map(|p| p.batch.queue_item(name, now)))
            .collect()
    }
    pub(crate) fn forget(&mut self, chat: &str) {
        self.chats.remove(chat);
    }

    pub(crate) fn delay(&self) -> Option<f64> {
        let cadence = self.cadence?;
        let now = self.now();
        let deadline = self
            .chats
            .values()
            .filter_map(|c| c.pending.as_ref().map(|p| p.batch.remaining(now)))
            .min();
        let delay = if self.late > 0 || self.chats.values().any(|c| !c.ahead.is_empty()) {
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
                            "status":state.status,"visible":state.visible,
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

    /// Caller serializes this with workspace writes and passes only enabled
    /// rules. Release the workspace lock before any planner or model request.
    pub(crate) async fn next_turn(
        &mut self,
        desktop: &Desktop,
        rules: &[Rule],
    ) -> Result<Option<(Rule, Value, Vec<Turn>)>, String> {
        if rules.is_empty() {
            *self = Self::default();
            return Ok(None);
        }
        let frame = match desktop.snapshot().await {
            Ok(frame) => frame,
            Err(error) => {
                *self = Self::default();
                return Err(error);
            }
        };
        self.observe(&frame, rules);
        self.idle = if self.chats.values().any(|c| c.pending.is_some()) {
            0
        } else {
            self.idle.saturating_add(1)
        };
        self.cadence = rules
            .iter()
            .filter(|r| Options::enabled(r))
            .map(|r| Options::from_rule(r).cadence())
            .min();
        let Some(index) = self.choose(rules) else {
            return Ok(None);
        };
        let rule = &rules[index];
        let selected = if rule.chat == self.active {
            frame
        } else {
            match desktop.inspect_session(&frame, &rule.chat).await {
                Ok(selected) => selected,
                Err(error) => {
                    // No replay after a changed window, failed inspection or
                    // an ambiguous click. The next poll establishes a baseline.
                    *self = Self::default();
                    return Err(error);
                }
            }
        };
        let Some(pending) = self.confirm(&selected, &rule.chat) else {
            return Ok(None);
        };
        let turn = if Options::enabled(rule) {
            let rows = selected["messages"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_default();
            let now = self.now();
            let rate = self.chats[&rule.chat]
                .activity
                .iter()
                .filter(|at| now.saturating_duration_since(**at) < Duration::from_secs(60))
                .count();
            let Some(turn) = pending.batch.resolve(rows, rule, now, rate) else {
                return Ok(None);
            };
            turn
        } else {
            Vec::new()
        };
        Ok(Some((rule.clone(), selected, turn)))
    }

    fn observe(&mut self, frame: &Value, rules: &[Rule]) {
        if !usable(frame) || (rules.len() == 1 && frame["active"] != rules[0].chat) {
            *self = Self::default();
            for rule in rules {
                self.chats.insert(
                    rule.chat.clone(),
                    Chat {
                        visible: frame["sessions"]
                            .as_array()
                            .is_some_and(|rows| rows.iter().any(|r| r["name"] == rule.chat)),
                        active: frame["active"] == rule.chat,
                        status: "请核对微信焦点、群聊和草稿",
                        ..Chat::default()
                    },
                );
            }
            return;
        }
        let window = frame["window_id"].as_u64();
        if self.window != window {
            *self = Self::default();
            self.window = window;
        }
        self.chats
            .retain(|name, _| rules.iter().any(|r| &r.chat == name));
        let instant = self.now();
        let active = text(frame, "active");
        let now = lines(frame);
        let same = active == self.active;
        let added = if same {
            appended(&self.transcript, &now)
        } else {
            0
        };
        let new_tail = added > 0;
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
            let mut rows = frame["sessions"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|s| s["name"] == rule.chat);
            let Some(row) = rows.next() else {
                *slot = Chat {
                    status: "等待会话出现在列表",
                    ..Chat::default()
                };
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
            let known = slot.initialized;
            slot.initialized = true;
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
            let old_unread = slot.unread;
            slot.unread = row["unread"].as_u64().unwrap_or_default();
            if !known || (foreground && !same) {
                // First sight, return from off-screen, or a manual chat change.
                slot.displayed = slot.previous.clone();
                slot.intervals.boundary();
                slot.pending = None;
                slot.ahead.clear();
                continue;
            }
            if foreground
                && (new_tail || late)
                && tail(frame).is_some_and(|m| text(m, "sender").is_empty() && m["kind"] == "text")
            {
                if new_tail {
                    self.late = 2;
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
                continue;
            }
            // Qt occasionally updates the preview first. Cache it briefly as
            // corroboration only. A preview alone never starts a foreground
            // turn; its exact text must subsequently appear as a new row.
            slot.ahead
                .retain(|(_, at)| instant.saturating_duration_since(*at) < Duration::from_secs(2));
            if foreground
                && Options::enabled(rule)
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
            let incoming = if foreground {
                // Scrolling back down the same conversation can also create
                // a transcript overlap. Its unchanged tail is not a new event.
                let fresh = slot.displayed.as_ref() != Some(&hint);
                let matched = matches_tail(frame, &hint);
                if matched {
                    slot.displayed = Some(hint.clone());
                }
                (new_tail || (late && (self.late_rows > 0 || slot.pending.is_none())))
                    && fresh
                    && matched
            } else {
                // An old, already unread row that only finishes rendering is
                // not evidence of arrival. Nor is a badge/time change alone.
                unread
                    && previous.as_ref() != Some(&hint)
                    && (previous.is_some() || slot.unread > old_unread)
            };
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
                } else {
                    slot.unread.saturating_sub(old_unread).clamp(1, 12) as usize
                };
                let mut corroborated = vec![];
                if foreground && added > 1 && !slot.ahead.is_empty() {
                    corroborated.extend_from_slice(rows);
                    let span = rows.len().saturating_sub(added);
                    let mut next = span;
                    for (preview, _) in &slot.ahead {
                        let mut hits = (next..rows.len().saturating_sub(1)).filter(|&i| {
                            rows[i]["kind"] == "text"
                                && rows[i]["own"] != true
                                && rows[i]["text"] == preview.body
                        });
                        if let Some(i) = hits.next().filter(|_| hits.next().is_none()) {
                            if text(&rows[i], "sender").is_empty() {
                                corroborated[i]["sender"] = json!(preview.sender);
                            }
                            next = i + 1;
                        }
                    }
                }
                slot.ahead.clear();
                let rows = if corroborated.is_empty() {
                    rows
                } else {
                    &corroborated
                };
                let mut pending = slot.pending.take().unwrap_or_else(|| Pending {
                    hint: hint.clone(),
                    batch: Batch::new(rule, instant),
                    foreground,
                    members: None,
                });
                let n = pending
                    .batch
                    .observe(rule, &hint, priority, rows, added, instant);
                pending
                    .batch
                    .adapt(&mut slot.intervals, &hint.sender, added == 1);
                pending.hint = hint;
                pending.foreground |= foreground;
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
            } else if slot
                .pending
                .as_ref()
                .is_some_and(|p| p.hint != hint || (!p.foreground && !foreground && !unread))
            {
                slot.pending = None;
            }
            if let Some(p) = &slot.pending {
                slot.status = if p.batch.remaining(instant).is_zero() {
                    "等待核对新消息"
                } else {
                    "等待同一位群友说完"
                };
            }
        }
    }

    fn choose(&mut self, rules: &[Rule]) -> Option<usize> {
        let instant = self.now();
        // Do not abandon a just-observed message while its preview catches up.
        if self.late > 0 {
            return None;
        }
        for priority in [!self.last_priority, self.last_priority] {
            let cursor = &mut self.cursor[usize::from(priority)];
            for step in 0..rules.len() {
                let index = (*cursor + step) % rules.len();
                let slot = self.chats.get(&rules[index].chat)?;
                if !slot.ahead.is_empty() {
                    continue;
                }
                if slot.pending.as_ref().is_some_and(|p| {
                    p.batch.priority() == priority && p.batch.remaining(instant).is_zero()
                }) {
                    *cursor = index + 1;
                    self.last_priority = priority;
                    return Some(index);
                }
            }
        }
        self.last_priority = false;
        None
    }

    fn confirm(&mut self, frame: &Value, target: &str) -> Option<Pending> {
        if !usable(frame)
            || text(frame, "active") != target
            || frame["window_id"].as_u64() != self.window
        {
            *self = Self::default();
            return None;
        }
        let switched = self.active != target;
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
        let pending = slot.pending.take()?;
        if matches_tail(frame, &pending.hint) {
            if pending.members.is_some() && pending.members != frame["members"].as_u64() {
                return None;
            }
            slot.displayed = Some(pending.hint.clone());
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
        None
    }
}
