//! Independent, receive-only evidence. None of these observations are a send
//! request. The scheduler requires a live, unique group and a matching tail.
//! A short-lived per-room ring holds body hashes, never a second chat log.
mod archive;
mod stream;
#[cfg(test)]
mod tests;

use crate::{
    desktop::{session_hint, Hint},
    store::{hash, Rule},
    workspace::text,
    App,
};
use chrono::Utc;
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, VecDeque},
    sync::{Arc, LazyLock, Mutex, MutexGuard},
    time::{Duration, Instant},
};

const FRESH: Duration = Duration::from_secs(24);
const WAKE: Duration = Duration::from_secs(3);

struct Evidence {
    digest: String,
    sender: String,
    source: &'static str,
    received: Instant,
    claimed: bool,
    matched: bool,
    ambiguous: bool,
}

#[derive(Default)]
struct Room {
    login: String,
    rows: VecDeque<Evidence>,
    // Only hashes of the suffix at the most recent live confirmation.
    // A late provider may enrich new positions but cannot replay this one.
    confirmed: Option<(Instant, Vec<String>)>,
    archive: bool,
    atspi: bool,
    events: u64,
    matched: u64,
    last_at: Option<i64>,
}

#[derive(Default)]
struct Feed {
    rooms: BTreeMap<String, Room>,
    heartbeat: Option<Instant>,
    notifications: bool,
}
static FEED: LazyLock<Mutex<Feed>> = LazyLock::new(|| Mutex::new(Feed::default()));
fn state() -> MutexGuard<'static, Feed> {
    FEED.lock().unwrap_or_else(|e| e.into_inner())
}

fn enabled(rule: &Rule) -> bool {
    rule.mode != "off" && !rule.chat.is_empty() && rule.policy["independent_source"] != false
}

fn preview(line: &str) -> Option<(Hint, bool)> {
    // Qt's accessibility row ends in "HH:mm\n", optionally followed by
    // the mute indicator on its own line. Keep all message whitespace,
    // including WeChat's U+2005 mention terminator. A status line alone
    // can never substitute for a fresh clock or make old unread text new.
    let line = line.trim_end_matches(['\n', '\r']);
    let (line, muted) = line
        .rsplit_once('\n')
        .filter(|(_, status)| {
            matches!(status.trim(), "消息免打扰" | "Mute Notifications" | "Muted")
        })
        .map_or((line, false), |(raw, _)| (raw.trim_end_matches('\r'), true));
    let (body, recent) = line
        .rsplit_once('\n')
        .filter(|(_, last)| crate::multichat::recent_clock(last.trim()))
        .map_or((line, false), |(body, _)| {
            (body.strip_suffix('\r').unwrap_or(body), true)
        });
    if muted && !recent {
        return None;
    }
    let (hint, unread, _) = session_hint(body, "")?;
    Some((hint, recent || unread))
}

impl Room {
    fn prune(&mut self, now: Instant) {
        self.rows
            .retain(|item| now.saturating_duration_since(item.received) <= FRESH);
    }
    fn insert(&mut self, hint: Hint, source: &'static str, at: i64, now: Instant) {
        if matches!(hint.sender.as_str(), "我" | "自己" | "Me" | "You")
            || hint.sender.eq_ignore_ascii_case(&self.login)
        {
            return;
        }
        self.prune(now);
        let digest = hash(&hint.body);
        let mut conflict = false;
        for row in self.rows.iter_mut().filter(|e| e.digest == digest) {
            if row.sender == hint.sender {
                // The same text can be observed on all three transports. Don't
                // restart the expiry or re-arm a previously consumed event.
                if !row.matched && (source == "archive" || row.source == "atspi") {
                    row.source = source;
                }
                return;
            }
            conflict = true;
            row.ambiguous = true;
        }
        if self.rows.len() == 64 {
            self.rows.pop_front();
        }
        self.events += 1;
        self.last_at = Some(at);
        self.rows.push_back(Evidence {
            digest,
            sender: hint.sender,
            source,
            received: now,
            claimed: false,
            matched: false,
            ambiguous: conflict,
        });
    }

    fn pending(&mut self, now: Instant) -> Option<&mut Evidence> {
        self.rows.back_mut().filter(|e| {
            !e.claimed
                && !e.ambiguous
                && !e.matched
                && now.saturating_duration_since(e.received) <= WAKE
        })
    }

    fn claim(&mut self, hint: &Hint, now: Instant) -> bool {
        let Some(event) = self.pending(now) else {
            return false;
        };
        if event.sender != hint.sender || event.digest != hash(&hint.body) {
            return false;
        }
        event.claimed = true;
        true
    }

    // Only the first good poll of the same detached room may use this.
    // The normal three-second preview wakeup remains unchanged. Never
    // revive an older notification, a consumed row, or a different author.
    fn resume_direct(
        &mut self,
        rule: &Rule,
        hint: &Hint,
        since: Instant,
        now: Instant,
        paired: bool,
    ) -> bool {
        let Some(e) = self.rows.back_mut() else {
            return false;
        };
        let ttl = if paired {
            FRESH.min(Duration::from_secs(
                rule.policy["image_late_seconds"]
                    .as_u64()
                    .unwrap_or(30)
                    .clamp(5, 120),
            ))
        } else {
            FRESH
        };
        if e.claimed
            || e.matched
            || e.ambiguous
            || e.received <= since
            || e.received > now
            || now.duration_since(e.received) > ttl
            || e.sender != hint.sender
            || e.digest != hash(&hint.body)
            || self.login != rule.self_name
            || rule.strategy != "persona"
            || rule.mode != "auto"
            || !crate::conversation::bound_mention(&hint.body, &rule.self_name)
        {
            return false;
        }
        e.claimed = true;
        e.matched = true;
        self.matched += 1;
        true
    }

    fn bind_new(
        &mut self,
        rows: &mut [Value],
        now: Instant,
        rule: &Rule,
        observed: usize,
        live: bool,
    ) {
        let digests = rows
            .iter()
            .map(|row| hash(text(row, "text")))
            .collect::<Vec<_>>();
        let ttl = dedup_period(rule);
        let overlapping = self
            .confirmed
            .as_ref()
            .filter(|(when, _)| now.saturating_duration_since(*when) <= ttl)
            .map(|(_, prior)| crate::multichat::appended(prior, &digests));
        // Foreground deltas are authoritative even if the independent
        // source lagged. Sidebar counts can be absent in muted groups.
        let limit = match overlapping {
            _ if live => observed,
            Some(0) => observed,
            Some(added) => added,
            None => 24,
        };
        self.confirmed = Some((now, digests));
        self.bind(rows, now, limit);
    }

    fn bind(&mut self, rows: &mut [Value], now: Instant, limit: usize) {
        self.prune(now);
        // Require exact order up to a named tail in the live UI. Never search
        // backward across an unknown, a quotation, or two equal messages.
        let mut seen = BTreeMap::<String, usize>::new();
        for row in rows.iter() {
            *seen.entry(hash(text(row, "text"))).or_default() += 1;
        }
        for (offset, (row, event)) in rows
            .iter_mut()
            .rev()
            .take(limit.min(24))
            .zip(self.rows.iter_mut().rev())
            .enumerate()
        {
            let name = text(row, "sender");
            if event.ambiguous
                || event.matched
                || row["kind"] != "text"
                || row["own"] == true
                || (offset == 0 && name.is_empty())
                || (!name.is_empty() && name != event.sender)
                || (name.is_empty() && !row["quoted_target"].is_null())
                || hash(text(row, "text")) != event.digest
                || seen.get(&event.digest) != Some(&1)
            {
                break;
            }
            row["sender"] = json!(event.sender);
            row["message_source"] = json!(event.source);
            event.matched = true;
            self.matched += 1;
        }
    }
}

impl Feed {
    fn configure(&mut self, rules: &[Rule]) -> Vec<String> {
        let mut rooms = BTreeMap::new();
        for rule in rules.iter().filter(|r| enabled(r)) {
            let mut room = self
                .rooms
                .remove(&rule.chat)
                .filter(|room| room.login == rule.self_name)
                .unwrap_or_else(|| Room {
                    login: rule.self_name.clone(),
                    ..Default::default()
                });
            let now = Instant::now();
            room.prune(now);
            if room
                .confirmed
                .as_ref()
                .is_some_and(|(at, _)| now.saturating_duration_since(*at) > dedup_period(rule))
            {
                room.confirmed = None;
            }
            rooms.insert(rule.chat.clone(), room);
        }
        self.rooms = rooms;
        self.rooms.keys().cloned().collect()
    }
    fn input(&mut self, v: &Value, at: i64, now: Instant) {
        let Some(when) = v["at"].as_i64() else { return };
        if !(0..=4).contains(&at.saturating_sub(when)) {
            return;
        }
        let target = text(v, "chat");
        let source = match text(v, "kind") {
            "health" => {
                self.heartbeat = Some(now);
                self.notifications = v["notifications"] == true;
                let available = v["available"].as_array().map_or(&[][..], |x| x.as_slice());
                for (name, room) in &mut self.rooms {
                    let key = hash(name);
                    room.atspi = available.iter().any(|item| item == &key);
                }
                return;
            }
            "atspi" => "atspi",
            "notifications" => "notifications",
            _ => return,
        };
        let Some(room) = self.rooms.get_mut(target) else {
            return;
        };
        let body = text(v, "preview");
        let hint = if source == "atspi" {
            let Some((hint, true)) = preview(body) else {
                return;
            };
            let before = text(v, "previous");
            if before.is_empty() || preview(before).is_some_and(|(last, _)| hint == last) {
                return;
            }
            hint
        } else {
            let Some((hint, _, _)) = session_hint(body.trim_end_matches(['\n', '\r']), "") else {
                return;
            };
            hint
        };
        room.insert(hint, source, when, now);
    }

    fn get(&mut self, rule: &Rule) -> Option<&mut Room> {
        self.rooms
            .get_mut(&rule.chat)
            .filter(|room| enabled(rule) && rule.self_name == room.login)
    }

    fn status(&self, name: &str) -> Value {
        let room = self.rooms.get(name);
        let online = room.is_some()
            && self
                .heartbeat
                .is_some_and(|h| h.elapsed() < Duration::from_secs(7));
        let archive = room.is_some_and(|r| r.archive);
        let atspi = online && room.is_some_and(|r| r.atspi);
        json!({
            "enabled": room.is_some(),
            "connected": archive || atspi || (online && self.notifications),
            "notifications": online && self.notifications,
            "atspi": atspi,
            "archive": archive,
            "events": room.map_or(0, |r| r.events),
            "matched": room.map_or(0, |r| r.matched),
            "last_at": room.and_then(|r| r.last_at)
        })
    }
}

pub(crate) fn status(name: &str) -> Value {
    state().status(name)
}

pub(crate) fn take_matching(rule: &Rule, hint: &Hint) -> bool {
    state()
        .get(rule)
        .is_some_and(|room| room.claim(hint, Instant::now()))
}

pub(crate) fn resume_direct(
    rule: &Rule,
    hint: &Hint,
    since: Instant,
    now: Instant,
    paired: bool,
) -> bool {
    state()
        .get(rule)
        .is_some_and(|r| r.resume_direct(rule, hint, since, now, paired))
}

#[cfg(test)]
pub(crate) fn test_notification(rule: &Rule, line: &str, at: Instant) {
    let mut feed = state();
    feed.rooms.insert(
        rule.chat.clone(),
        Room {
            login: rule.self_name.clone(),
            ..Room::default()
        },
    );
    feed.input(
        &json!({"kind":"notifications", "chat":rule.chat, "at":1,"preview":line}),
        1,
        at,
    );
}

// A photo can replace the preview before the next poll. Only the newest
// unconsumed independent text event can corroborate the immediately preceding
// row, whose uniqueness and direction the scheduler verifies separately.
pub(crate) fn recent_author(rule: &Rule, body: &str) -> Option<String> {
    let mut feed = state();
    let room = feed.get(rule)?;
    let event = room.pending(Instant::now())?;
    if event.digest != hash(body) {
        return None;
    }
    event.matched = true;
    let sender = event.sender.clone();
    room.matched += 1;
    Some(sender)
}

pub(crate) fn waiting(rule: &Rule) -> bool {
    state()
        .get(rule)
        .is_some_and(|room| room.pending(Instant::now()).is_some())
}

pub(crate) fn dedup_period(rule: &Rule) -> Duration {
    Duration::from_secs(
        rule.policy["feed_dedup_seconds"]
            .as_u64()
            .unwrap_or(30)
            .clamp(3, 90),
    )
}

pub(crate) fn enrich(rule: &Rule, frame: &mut Value, observed: usize, live: bool) {
    if frame["verified"] != true || frame["group"] != true || frame["active"] != rule.chat {
        return;
    }
    if let (Some(room), Some(rows)) = (state().get(rule), frame["messages"].as_array_mut()) {
        room.bind_new(rows, Instant::now(), rule, observed, live);
    }
}

pub(crate) fn start(app: Arc<App>) {
    let (tx, rx) = tokio::sync::watch::channel(Vec::<String>::new());
    tokio::spawn(stream::run(rx));
    tokio::spawn(async move {
        let mut cursor = archive::Cursor::default();
        loop {
            let mut rules = app.store.rules().await.unwrap_or_default();
            rules.retain(|r| !crate::discovery::ambiguous(&r.chat));
            let titles = state().configure(&rules);
            if *tx.borrow() != titles {
                tx.send_replace(titles.clone());
            }
            cursor = tokio::task::spawn_blocking(move || {
                cursor.read(titles, Utc::now().timestamp());
                cursor
            })
            .await
            .unwrap_or_default();
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    });
}
