//! One read per idle poll. Only a newly observed message may authorize a
//! single visible-row inspection. Nothing here types, submits or searches.

use crate::{
    desktop::{session_hint, Desktop, Hint},
    store::Rule,
    workspace::text,
};
use serde_json::{json, Value};
use std::collections::BTreeMap;

#[derive(Clone)]
struct Pending {
    hint: Hint,
    priority: bool,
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
}

#[derive(Clone, Default)]
pub(crate) struct Scheduler {
    chats: BTreeMap<String, Chat>,
    window: Option<u64>,
    active: String,
    transcript: Vec<String>,
    late: u8,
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

fn appended(old: &[String], new: &[String]) -> bool {
    (1..=old.len().min(new.len()))
        .rev()
        .find(|&n| old[old.len() - n..] == new[..n])
        .is_some_and(|overlap| overlap < new.len())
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
    pub(crate) fn forget(&mut self, chat: &str) {
        self.chats.remove(chat);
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

    /// Caller serializes this with workspace writes and passes only enabled
    /// rules. Release the workspace lock before any planner or model request.
    pub(crate) async fn next(
        &mut self,
        desktop: &Desktop,
        rules: &[Rule],
    ) -> Result<Option<(Rule, Value)>, String> {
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
        if !self.confirm(&selected, &rule.chat) {
            return Ok(None);
        }
        Ok(Some((rule.clone(), selected)))
    }

    fn observe(&mut self, frame: &Value, rules: &[Rule]) {
        if !usable(frame) {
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
        let active = text(frame, "active");
        let now = lines(frame);
        let same = active == self.active;
        let new_tail = same && appended(&self.transcript, &now);
        if !same || self.transcript != now {
            self.late = 0;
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
                slot.pending = None;
                continue;
            }
            if foreground
                && (new_tail || late)
                && tail(frame).is_some_and(|m| text(m, "sender").is_empty() && m["kind"] == "text")
            {
                if new_tail {
                    self.late = 2;
                    slot.pending = None;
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
                    if !matches_tail(frame, &waiting.hint) {
                        slot.pending = None;
                        slot.status = "预览与末条消息不一致，已跳过";
                        continue;
                    }
                }
            }
            let Some((hint, unread, priority)) = hint else {
                slot.pending = None;
                continue;
            };
            if matches!(hint.sender.as_str(), "我" | "自己" | "Me" | "You")
                || (!rule.self_name.is_empty() && hint.sender.eq_ignore_ascii_case(&rule.self_name))
            {
                slot.pending = None;
                continue;
            }
            if slot
                .pending
                .as_ref()
                .is_some_and(|p| p.hint != hint || (!p.foreground && !foreground && !unread))
            {
                slot.pending = None;
            }
            let incoming = if foreground {
                // Scrolling back down the same conversation can also create
                // a transcript overlap. Its unchanged tail is not a new event.
                let fresh = slot.displayed.as_ref() != Some(&hint);
                let matched = matches_tail(frame, &hint);
                if matched {
                    slot.displayed = Some(hint.clone());
                }
                (new_tail || late) && fresh && matched
            } else {
                // An old, already unread row that only finishes rendering is
                // not evidence of arrival. Nor is a badge/time change alone.
                unread
                    && previous.as_ref() != Some(&hint)
                    && (previous.is_some() || slot.unread > old_unread)
            };
            if incoming {
                slot.pending = Some(Pending {
                    hint,
                    priority,
                    foreground,
                });
            }
            if slot.pending.is_some() {
                slot.status = "等待核对新消息";
            }
        }
    }

    fn choose(&mut self, rules: &[Rule]) -> Option<usize> {
        // Do not abandon a just-observed message while its preview catches up.
        if self.late > 0 {
            return None;
        }
        for priority in [!self.last_priority, self.last_priority] {
            let cursor = &mut self.cursor[usize::from(priority)];
            for step in 0..rules.len() {
                let index = (*cursor + step) % rules.len();
                let slot = self.chats.get(&rules[index].chat)?;
                if slot
                    .pending
                    .as_ref()
                    .is_some_and(|p| p.priority == priority)
                {
                    *cursor = index + 1;
                    self.last_priority = priority;
                    return Some(index);
                }
            }
        }
        self.last_priority = false;
        None
    }

    fn confirm(&mut self, frame: &Value, target: &str) -> bool {
        if !usable(frame)
            || text(frame, "active") != target
            || frame["window_id"].as_u64() != self.window
        {
            *self = Self::default();
            return false;
        }
        let switched = self.active != target;
        if switched {
            if let Some(old) = self.chats.get_mut(&self.active) {
                old.active = false;
                if old.pending.is_none() {
                    old.status = "正在监听会话预览";
                }
            }
            self.active = target.to_owned();
            self.transcript = lines(frame);
        }
        let Some(slot) = self.chats.get_mut(target) else {
            return false;
        };
        slot.active = true;
        let Some(pending) = slot.pending.take() else {
            return false;
        };
        if matches_tail(frame, &pending.hint) {
            slot.displayed = Some(pending.hint);
            slot.status = "已核对新消息";
            return true;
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
            return false;
        }
        slot.status = "预览与末条消息不一致，已跳过";
        false
    }
}
