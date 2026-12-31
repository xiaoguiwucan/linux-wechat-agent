//! While a write is in progress the ordinary poll cannot take its lease.
//! Preserve short-lived, individually witnessed message previews in order.
//! No snapshot here can start a job by itself: the next normal live frame
//! must still contain the message, and must belong to the same room.
use super::*;

#[derive(Default, Clone)]
pub(super) struct Samples(VecDeque<(Instant, Value)>);
// The general cursor can advance on a read-only/unread viewport. Author
// checks need the last usable named tail before the interruption instead.
#[derive(Clone)]
pub(super) struct Cursor {
    seen: Instant,
    chat: String,
    window: u64,
    members: u64,
    lines: Vec<String>,
    displayed: Option<Hint>,
}

fn sample_ok(f: &Value) -> bool {
    usable(f)
        && source_ready(f)
        && tail(f).is_some_and(|t| {
            !text(t, "sender").is_empty()
                && recent_clock(text(t, "time"))
                && t["own"] != true
                && (t["kind"] == "text" || t["kind"] == "image")
        })
}

fn can_apply(before: &[String], sample: &Value, live: &Value) -> bool {
    if !sample_ok(sample)
        || !usable(live)
        || !source_ready(live)
        || ["window_id", "active", "members", "detached_verified"]
            .iter()
            .any(|k| sample[*k] != live[*k])
    {
        return false;
    }
    let mid = lines(sample);
    let end = lines(live);
    let Some(key) = mid.last() else { return false };
    if mid == end
        || appended(before, &mid) == 0
        || appended(&mid, &end) == 0
        || end.iter().filter(|line| *line == key).count() != 1
    {
        return false;
    }
    // Prove the same transition on both sides. A scroll alone may have
    // an overlapping suffix but cannot extend the verified named tail.
    let a = appended(before, &mid);
    let b = appended(&mid, &end);
    if a + b != appended(before, &end) || a + b > 24 {
        return false;
    }
    let Some(index) = end.len().checked_sub(b + 1) else {
        return false;
    };
    let Some(mid_tail) = tail(sample) else {
        return false;
    };
    let after = &live["messages"][index];
    let sender = text(mid_tail, "sender");
    after["own"] != true
        && (text(after, "sender").is_empty() || after["sender"] == sender)
        && after["quoted_target"] == mid_tail["quoted_target"]
        && after["quote_text"] == mid_tail["quote_text"]
        && media::image(after) == media::image(mid_tail)
        && live["verified_authors"]
            .get(index.to_string())
            .is_none_or(|v| v == sender)
}
impl Scheduler {
    /// Count a proven suffix on one existing room cursor. Never treat the
    /// first visible page, a switch or a replacement viewport as arrivals.
    pub(crate) fn new_rows(&self, frame: &Value, rule: &Rule) -> usize {
        let child = self.windows.get(&rule.chat);
        let cursor = if frame["detached_verified"] == true {
            let Some(window) = child else { return 0 };
            window.as_ref()
        } else if child.is_some() {
            return 0;
        } else {
            self
        };
        let Some(slot) = self.chats.get(&rule.chat) else {
            return 0;
        };
        cursor
            .delta(frame, rule, slot, self.now())
            .unwrap_or_default()
    }
    fn delta(&self, frame: &Value, rule: &Rule, slot: &Chat, now: Instant) -> Option<usize> {
        let before = self.mention_cursor.as_ref()?;
        if rule.mode != "auto"
            || rule.strategy != "persona"
            || rule.self_name.trim().is_empty()
            || rule.policy["paused"] == true
            || rule.policy["enabled"] == false
            || crate::discovery::ambiguous(&rule.chat)
            || !slot.initialized
            || slot.hidden
            || frame["desktop_read_only"] == true
            || !usable(frame)
            || !source_ready(frame)
            || frame["logged_in"] == false
            || self.active != rule.chat
            || frame["active"] != rule.chat
            || self.window != frame["window_id"].as_u64()
            || self.members.is_none()
            || self.members != frame["members"].as_u64()
            || before.chat != rule.chat
            || before.window != frame["window_id"].as_u64()?
            || before.members != frame["members"].as_u64()?
            || now.saturating_duration_since(before.seen) >= GRACE
        {
            return None;
        }
        let mut same = frame["sessions"]
            .as_array()?
            .iter()
            .filter(|s| s["name"] == rule.chat);
        let session = same.next()?;
        if same.next().is_some()
            || session["duplicate"] == true
            || !recent_clock(text(session, "time"))
            || !recent_clock(text(tail(frame)?, "time"))
        {
            return None;
        }
        let current = lines(frame);
        if current == before.lines {
            return Some(0);
        }
        if before.displayed.as_ref().is_some_and(|h| {
            matches_tail(frame, h)
                && (before.lines.last() != current.last()
                    || current.iter().filter(|s| **s == h.body).count()
                        <= before.lines.iter().filter(|s| **s == h.body).count())
        }) {
            // Scrolling back down to the exact previously named tail
            // cannot attest the older rows that returned into view.
            return None;
        }
        let n = appended(&before.lines, &current);
        (n > 0 && n <= 24 && n < current.len()).then_some(n)
    }
    pub(super) async fn attest_new(&self, desktop: &Desktop, frame: &mut Value, rules: &[Rule]) {
        if self.window != frame["window_id"].as_u64()
            || frame["signed_out"] == true
            || frame["desktop_read_only"] == true
            || frame["draft"] == true
            || frame["popup"] == true
            || frame["searching"] == true
        {
            return;
        }
        for rule in rules {
            let mut matches = frame["detached"]
                .as_array()
                .into_iter()
                .flatten()
                .enumerate()
                .filter(|(_, w)| w["active"] == rule.chat);
            let index = matches.next().map(|(i, _)| i);
            if matches.next().is_some() {
                continue;
            }
            let room = if let Some(i) = index {
                &mut frame["detached"][i]
            } else {
                &mut *frame
            };
            let added = self.new_rows(room, rule);
            if added < 2 {
                continue;
            }
            let Some(rows) = room["messages"].as_array() else {
                continue;
            };
            if !rows[rows.len() - added..rows.len() - 1].iter().any(|row| {
                row["kind"] == "text"
                    && row["own"] != true
                    && text(row, "sender").is_empty()
                    && (crate::conversation::bound_mention(text(row, "text"), &rule.self_name)
                        || crate::conversation::quotes_self(row, &rule.self_name))
            }) {
                continue;
            }
            // Only read configuration when a new @ actually needs a card.
            let allowed = crate::native_admin::config()
                .and_then(|cfg| crate::scope::merged(&rule.chat, &rule.policy, &cfg))
                .is_ok_and(|cfg| cfg["enabled"] == true && crate::policy::available(&cfg).is_ok());
            if allowed {
                desktop.attest_mentions(room, rule, added).await;
            }
        }
    }

    // A later preview may be empty, a self-echo or a reply to someone
    // else. Preserve independently checked mentions across those branches.
    pub(super) fn observe_single(&mut self, frame: &Value, rules: &[Rule]) {
        let rule = rules.iter().find(|r| frame["active"] == r.chat);
        let mentions = rule.and_then(|r| {
            let slot = self.chats.get(&r.chat)?;
            let added = self.delta(frame, r, slot, self.now())?;
            let rows = frame["messages"].as_array()?;
            if !frame["verified_authors"].is_object()
                && !slot.pending.as_ref().is_some_and(|p| p.batch.priority())
            {
                return None;
            }
            let mut items = Vec::new();
            for (i, row) in rows.iter().enumerate().take(rows.len().saturating_sub(1)) {
                let back = rows.len() - 1 - i;
                let native = frame["verified_authors"]
                    .get(i.to_string())
                    .and_then(Value::as_str);
                let author = if back < added {
                    native
                } else {
                    slot.pending
                        .as_ref()
                        .filter(|p| p.live)
                        .and_then(|p| p.batch.known_direct(back - added, row))
                        .filter(|a| native.is_none_or(|n| n == *a))
                };
                let Some(sender) = author else { continue };
                let body = text(row, "text");
                // On return from an inaccessible room a pending photo may
                // belong to someone other than the person who asked. Never
                // bypass resume_direct's attribution check for this pair.
                if self.paused
                    && back == 1
                    && media::image(rows.last()?)
                    && image_question_wait(r, body).is_some()
                    && text(rows.last()?, "sender") != sender
                {
                    continue;
                }
                if sender.trim().is_empty()
                    || sender.chars().any(char::is_control)
                    || matches!(sender, "我" | "自己" | "Me" | "You")
                    || sender.eq_ignore_ascii_case(&r.self_name)
                    || row["own"] == true
                    || row["kind"] != "text"
                    || media::image(row)
                    || (!text(row, "sender").is_empty() && row["sender"] != sender)
                    || !(crate::conversation::bound_mention(body, &r.self_name)
                        || crate::conversation::quotes_self(row, &r.self_name))
                    || rows.iter().filter(|v| v["text"] == body).count() != 1
                    || crate::scope::ambiguous_for_merge(&r.chat, sender)
                {
                    continue;
                }
                items.push((
                    back,
                    Hint {
                        sender: sender.into(),
                        body: body.into(),
                    },
                ));
                if back < added {
                    crate::trace::emit(
                        &r.chat,
                        sender,
                        "receive",
                        "ok",
                        "已核实新增非末行的 @ 或引用本人，按原发言人保留",
                        0,
                    );
                }
            }
            (!items.is_empty()).then_some(items)
        });
        let now = self.now();
        let before = self.mention_cursor.take();
        self.observe_base(frame, rules);
        if let Some(r) = rule {
            if let (Some(window), Some(members), Some(slot)) =
                (self.window, self.members, self.chats.get(&r.chat))
            {
                let valid = before
                    .filter(|c| c.chat == r.chat && c.window == window && c.members == members);
                if !self.read_only
                    && !self.paused
                    && slot.active
                    && slot.initialized
                    && usable(frame)
                    && source_ready(frame)
                    && (valid.is_none()
                        || mentions.is_some()
                        || tail(frame).is_some_and(|m| !text(m, "sender").is_empty()))
                {
                    self.mention_cursor = Some(Cursor {
                        seen: now,
                        chat: r.chat.clone(),
                        window,
                        members,
                        lines: self.transcript.clone(),
                        displayed: slot.displayed.clone(),
                    });
                } else if frame["detached_verified"] == true && frame["signed_out"] != true {
                    self.mention_cursor = valid;
                }
            }
        }
        let (Some(r), Some(items)) = (rule, mentions) else {
            return;
        };
        let Some(slot) = self
            .chats
            .get_mut(&r.chat)
            .filter(|s| s.active && s.visible)
        else {
            return;
        };
        let pending = slot.pending.get_or_insert_with(|| Pending {
            hint: items[0].1.clone(),
            batch: Batch::new(r, now),
            members: self.members,
            image_tail: false,
            live: true,
            needs_clock: false,
            images: media::Images::default(),
        });
        if pending.members != self.members {
            return;
        }
        pending
            .batch
            .protect(items, frame["messages"].as_array().unwrap(), r);
        slot.status = "已核实中间消息中的 @ 或引用本人，优先回复";
    }
    pub(crate) fn accept_samples(&mut self, samples: Vec<Value>) {
        for s in samples {
            let title = text(&s, "active");
            let Some(slot) = self.chats.get_mut(title) else {
                continue;
            };
            if !slot.initialized || !slot.visible || !sample_ok(&s) {
                continue;
            }
            let prev = slot.during_send.0.back().map(|(_, v)| v);
            if prev
                .is_some_and(|v| v["messages"] == s["messages"] && v["window_id"] == s["window_id"])
            {
                continue;
            }
            let list = &mut slot.during_send.0;
            if list.len() >= 16 {
                list.pop_front();
            }
            list.push_back((Instant::now(), s));
        }
    }
    pub(super) fn merge_witnesses(&mut self, frame: &Value, rules: &[Rule]) {
        let now = self.now();
        for r in rules {
            let Some(slot) = self.chats.get_mut(&r.chat) else {
                continue;
            };
            let pending = std::mem::take(&mut slot.during_send.0);
            if pending.is_empty()
                || !source_ready(frame)
                || self.window != frame["window_id"].as_u64()
            {
                continue;
            }
            let Some(child) = self.windows.get_mut(&r.chat) else {
                continue;
            };
            let Some(live) = frame["detached"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|v| v["active"] == r.chat)
            else {
                continue;
            };
            if child.paused || child.window != live["window_id"].as_u64() {
                continue;
            }
            for (at, v) in pending {
                if now.saturating_duration_since(at) > Duration::from_secs(15)
                    || !can_apply(&child.transcript, &v, live)
                {
                    continue;
                }
                let Some(slot) = self.chats.remove(&r.chat) else {
                    break;
                };
                child.chats.insert(r.chat.clone(), slot);
                child.observe_single(&v, std::slice::from_ref(r));
                if let Some(slot) = child.chats.remove(&r.chat) {
                    self.chats.insert(r.chat.clone(), slot);
                }
            }
        }
    }
}

// Only incoming deltas qualify for capture. No viewport-wide scan of old
// photos, and no carryover across a gap, room change or ambiguous scroll.
pub(super) fn collect_images(slot: &mut Chat, frame: &Value, added: usize, now: Instant) {
    let Some(rows) = frame["messages"].as_array() else {
        return;
    };
    let Some(window) = frame["window_id"].as_u64() else {
        return;
    };
    if added > 24 || added == 0 || added >= rows.len() {
        return;
    }
    let start = rows.len() - added;
    let mut indices = Vec::new();
    for i in start..rows.len() - 1 {
        let row = &rows[i];
        if row["image_candidate"] != true || row["own"] == true || !row["quoted_target"].is_null() {
            continue;
        }
        // The question worker acquires a single picture after its debounce.
        // Do not compete with it for the desktop.
        if i + 2 == rows.len()
            && !media::image(&rows[i + 1])
            && rows[i + 1]["kind"] == "text"
            && !text(&rows[i + 1], "sender").is_empty()
            && !(i > start && media::image(&rows[i - 1]))
        {
            continue;
        }
        indices.push(i);
    }
    if !indices.is_empty() {
        if slot.photos.len() >= 4 {
            slot.photos.pop_front();
        }
        slot.photos.push_back((frame.clone(), indices));
    }
    if tail(frame).is_some_and(media::image) {
        slot.image_at = Some((now, window));
    }
}
