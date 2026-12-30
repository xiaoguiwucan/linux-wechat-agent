//! While a write is in progress the ordinary poll cannot take its lease.
//! Preserve short-lived, individually witnessed message previews in order.
//! No snapshot here can start a job by itself: the next normal live frame
//! must still contain the message, and must belong to the same room.
use super::*;

#[derive(Default, Clone)]
pub(super) struct Samples(VecDeque<(Instant, Value)>);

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
