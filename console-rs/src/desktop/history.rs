//! One-way history observations. No feed, reply queue, desktop tool or navigation.
//! A detached window is usable in the background when both the group and its
//! unique main-window session were verified by the same projection.
use super::{hint_matches_body, tree::preview_fields, Desktop};
use crate::{
    recovery::clock,
    store::{hash, Rule},
    workspace::text,
};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::{Mutex, MutexGuard},
    time::{Duration, Instant},
};

#[cfg(test)]
mod tests;

const FRESH: Duration = Duration::from_secs(8);
// The longest configurable history interval is one hour. Allow one
// additional minute for a busy worker while retaining at most LIMIT rows.
const RETAIN: Duration = Duration::from_secs(3660);
const LIMIT: usize = 128;

#[derive(Clone)]
pub(crate) struct HistoryRow {
    pub(crate) uid: String,
    pub(crate) at: i64,
    pub(crate) sender: String,
    pub(crate) body: String,
    pub(crate) kind: String,
    pub(crate) verified: bool,
    pub(crate) reason: String,
}

struct Observation {
    key: String,
    row: HistoryRow,
}

impl Observation {
    fn continues(&self, next: &Self, unchanged: bool) -> bool {
        let (a, b) = (&self.row, &next.row);
        if self.key != next.key
            || (!a.sender.is_empty() && !b.sender.is_empty() && a.sender != b.sender)
        {
            return false;
        }
        a.at == b.at || a.at == 0 || b.at == 0
            // Qt may replace the send minute with an earlier divider.
            // The same words under a later divider are separate history.
            || (!b.verified && (0..=300).contains(&(a.at - b.at)))
            // A stale relative label can remain until a redraw at midnight.
            || (unchanged && a.at % 86400 == b.at % 86400)
    }
}

#[derive(Default)]
struct Room {
    owner: String,
    sampled: Option<Instant>,
    visible: Vec<Observation>,
    prior: VecDeque<(Instant, HistoryRow)>,
}

impl Room {
    fn prune(&mut self, now: Instant) {
        if self
            .sampled
            .is_some_and(|t| now.saturating_duration_since(t) >= RETAIN)
        {
            self.sampled = None;
            self.visible.clear();
        }
        self.prior
            .retain(|(at, _)| now.saturating_duration_since(*at) < RETAIN);
    }

    fn remember(&mut self, owner: &str, mut next: Vec<Observation>, now: Instant) {
        if self.owner != owner {
            *self = Self {
                owner: owner.into(),
                ..Self::default()
            };
        }
        self.prune(now);
        // Qt replaces a former tail's sidebar clock with a less precise
        // divider as messages arrive. Follow only an ordered suffix, never
        // search for a speaker by matching arbitrary older message bodies.
        let old = &self.visible;
        let overlap = (1..=old.len().min(next.len()))
            .rev()
            .find(|&n| {
                old[old.len() - n..]
                    .iter()
                    .zip(&next)
                    .all(|(a, b)| a.continues(b, n == old.len() && n == next.len()))
            })
            .unwrap_or(0);
        let mut ids = BTreeSet::new();
        for (i, observation) in next.iter_mut().enumerate() {
            let current = &mut observation.row;
            // A redraw can present the same minute and text under different
            // names without ever showing the two rows together. Retain the
            // first witness and keep the conflicting one out of memory.
            if current.verified
                && old
                    .iter()
                    .map(|o| &o.row)
                    .chain(self.prior.iter().map(|(_, r)| r))
                    .any(|r| r.uid == current.uid && r.verified && r.sender != current.sender)
            {
                current.uid = hash(&json!(["conflict", current.uid, current.sender]).to_string());
                current.verified = false;
                current.sender.clear();
                current.reason = "同一时段相同内容出现不同作者，等待核对".into();
            }
            if i < overlap {
                let previous = &old[old.len() - overlap + i].row;
                current.uid.clone_from(&previous.uid);
                if previous.verified || (previous.at > 0 && current.at == 0 && !current.verified) {
                    *current = previous.clone();
                }
            }
            // A repeated message can move to the first visible position.
            // Do not reuse its carried ID for a later identical sibling.
            while !ids.insert(current.uid.clone()) {
                current.uid = hash(&format!("next:{}", current.uid));
            }
        }
        for old in self.visible.drain(..) {
            if !ids.contains(&old.row.uid) {
                self.prior.push_back((self.sampled.unwrap_or(now), old.row));
            }
        }
        // Re-reading a window, including after a scroll back to an older
        // position, must not downgrade earlier native evidence.
        for item in &mut next {
            if let Some((_, old)) = self.prior.iter().find(|(_, r)| r.uid == item.row.uid) {
                if old.verified {
                    item.row = old.clone();
                }
            }
        }
        self.prior.retain(|(_, row)| !ids.contains(&row.uid));
        while self.prior.len() > LIMIT.saturating_sub(next.len()) {
            self.prior.pop_front();
        }
        self.sampled = Some(now);
        self.visible = next;
    }

    fn recent(&mut self, owner: &str, now: Instant) -> Option<Vec<HistoryRow>> {
        self.prune(now);
        if self.owner != owner {
            *self = Room::default();
            return None;
        }
        if now.saturating_duration_since(self.sampled?) >= FRESH {
            return None;
        }
        Some(
            self.prior
                .iter()
                .map(|(_, r)| r.clone())
                .chain(self.visible.iter().map(|o| o.row.clone()))
                .collect(),
        )
    }
}

type Rooms = BTreeMap<String, Room>;
static ROOMS: Mutex<Rooms> = Mutex::new(BTreeMap::new());
fn rooms() -> MutexGuard<'static, Rooms> {
    ROOMS.lock().unwrap_or_else(|e| e.into_inner())
}

pub(crate) fn configure(titles: Vec<String>) {
    configure_rooms(&mut rooms(), titles);
}

fn configure_rooms(cache: &mut Rooms, titles: Vec<String>) {
    let enabled: BTreeSet<_> = titles
        .into_iter()
        .filter(|t| !t.trim().is_empty())
        .collect();
    cache.retain(|t, _| enabled.contains(t));
    let now = Instant::now();
    for title in enabled {
        cache.entry(title).or_default().prune(now);
    }
}

// Called inside the live monitor's first observation. No I/O, no waiting on
// history work. The scheduler may already have attested a speaker for us.
pub(crate) fn observe(frame: &Value, rules: &[Rule]) {
    let Ok(mut cache) = ROOMS.try_lock() else {
        return;
    };
    if cache.is_empty() {
        return;
    }
    let stamp = chrono::Utc::now().timestamp();
    observe_at(&mut cache, frame, rules, stamp, Instant::now());
}

fn observe_at(cache: &mut Rooms, frame: &Value, rules: &[Rule], stamp: i64, now: Instant) {
    if frame["logged_in"] != true || frame["signed_out"] == true {
        for slot in cache.values_mut() {
            *slot = Room::default();
        }
        return;
    }
    for rule in rules {
        let Some(slot) = cache.get_mut(&rule.chat) else {
            continue;
        };
        if rule.mode == "off" || crate::discovery::ambiguous(&rule.chat) {
            *slot = Room::default();
            continue;
        }
        slot.prune(now);
        let mut detached = frame["detached"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|d| d["active"] == rule.chat);
        let first = detached.next();
        if detached.next().is_some() {
            *slot = Room::default();
            continue;
        }
        let selected = first.unwrap_or(frame);
        if first.is_some() && selected["detached_verified"] != true {
            continue;
        }
        if let Ok(rows) = extract(selected, &rule.chat, &rule.self_name, stamp) {
            slot.remember(&rule.self_name, rows, now)
        }
    }
}

fn self_name(name: &str, own: &str) -> bool {
    !name.is_empty()
        && (name.eq_ignore_ascii_case(own)
            || matches!(
                name.to_ascii_lowercase().as_str(),
                "我" | "自己" | "me" | "you" | "系统消息"
            ))
}

fn classify<'a>(row: &Value, body: &'a str) -> Option<(&'static str, &'a str)> {
    if body.trim().is_empty() || body.chars().count() > 4000 || body.contains('\0') {
        return None;
    }
    match text(row, "kind") {
        "image" => Some(("image", "[图片]")),
        "text" if row["image_candidate"] == true => Some(("image", "[图片]")),
        "sticker" => Some(("sticker", body)),
        "voice" => Some(("voice", body)),
        "video" => Some(("video", body)),
        "text"
            if row["share_kind"] == "article"
                || body.starts_with("[链接]")
                || body.starts_with("[文件]")
                || body.starts_with("[File]") =>
        {
            Some(("link_or_file", body))
        }
        "text" => Some(("text", body)),
        _ => None,
    }
}

fn extract(frame: &Value, title: &str, own: &str, now: i64) -> Result<Vec<Observation>, String> {
    if frame["active"] != title
        || title.trim().is_empty()
        || frame["verified"] != true
        || frame["group"] != true
        || frame["logged_in"] != true
        || frame["signed_out"] == true
        || frame["desktop_read_only"] == true
        || !frame["window_id"].is_u64()
        || (frame["detached_verified"] != true && frame["switchable"] != true)
        || ["draft", "popup", "panel_open", "searching"]
            .iter()
            .any(|key| frame[*key] != false)
    {
        return Err("请保持对应群窗可读，等待下一次只读核对".into());
    }
    let mut sessions = frame["sessions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|s| s["name"] == title);
    let session = sessions
        .next()
        .filter(|s| s["selected"] == true && s["duplicate"] == false && sessions.next().is_none())
        .ok_or("群窗缺少唯一的同名会话证据")?;
    let rows = frame["messages"].as_array().ok_or("未找到群窗消息列表")?;
    let preview = preview_fields(text(session, "preview"));
    let mut counts = BTreeMap::new();
    for row in rows.iter().rev().take(LIMIT) {
        if let Some(value) = classify(row, text(row, "text")) {
            *counts.entry(value).or_insert(0_usize) += 1;
        }
    }
    let mut result = Vec::new();
    let mut ranks = BTreeMap::new();
    for (i, row) in rows
        .iter()
        .enumerate()
        .skip(rows.len().saturating_sub(LIMIT))
    {
        let Some((kind, body)) = classify(row, text(row, "text")) else {
            continue;
        };
        let projected = text(row, "sender").trim();
        let attested = text(&frame["verified_authors"], &i.to_string()).trim();
        if row["own"] == true || self_name(projected, own) || self_name(attested, own) {
            continue;
        }
        let key = hash(
            &json!([
                kind,
                body,
                row["quoted_target"],
                row["quote_text"],
                row["share_hash"]
            ])
            .to_string(),
        );
        let rank = ranks.entry(key.clone()).or_insert(0_usize);
        *rank += 1;
        let repeated = counts[&(kind, body)] > 1;
        // A divider can span several minutes. Only a matching, named
        // sidebar tail supplies the actual send minute. Never infer an
        // author from an embedded quote or append the time of this scan.
        let matched = i + 1 == rows.len()
            && preview.is_some_and(|(author, line, _, _)| {
                !projected.is_empty()
                    && author == projected
                    && (if kind == "image" {
                        row["image_candidate"] == true
                            && matches!(line.trim_end(), "[图片]" | "[Image]")
                    } else {
                        hint_matches_body(row, line)
                    })
            });
        let conflict = !attested.is_empty() && !projected.is_empty() && attested != projected;
        let name = if !attested.is_empty() {
            attested
        } else if matched || matches!(text(row, "message_source"), "atspi" | "notifications") {
            projected
        } else {
            ""
        };
        let trusted = !repeated
            && !conflict
            && !name.is_empty()
            && name != "未知成员"
            && name.chars().count() <= 128
            && !name.chars().any(char::is_control);
        let raw = if matched {
            text(session, "time")
        } else {
            text(row, "time")
        };
        let at = clock(raw, now).unwrap_or(0);
        let verified = trusted && matched && at > 0 && row["share_truncated"] != true;
        let reason = if repeated {
            "多条可见消息内容相同，需核对发送人和顺序"
        } else if conflict {
            "作者证据不一致"
        } else if !trusted {
            "历史行缺少可核对的作者"
        } else if !matched || at == 0 {
            "微信未提供这条消息的独立发送时间"
        } else if !verified {
            "消息内容被折叠，等待完整记录"
        } else {
            "已核对群窗末行、作者和会话时间"
        };
        result.push(Observation {
            key: key.clone(),
            row: HistoryRow {
                uid: hash(&json!([title, key, at, *rank]).to_string()),
                at,
                sender: if trusted { name.into() } else { String::new() },
                body: body.into(),
                kind: kind.into(),
                verified,
                reason: reason.into(),
            },
        });
    }
    Ok(result)
}

impl Desktop {
    // Manual refresh and read-only QA may have no live poller. Do not
    // queue behind an export or hold the desktop lock across network I/O.
    async fn read_history(
        &self,
        title: &str,
        owner: &str,
        now: i64,
    ) -> Result<Vec<Observation>, String> {
        let available = || self.lock.try_read().is_ok();
        if !available() {
            return Err("微信正在处理实时消息，稍后再核对".into());
        }
        let view = tokio::time::timeout(Duration::from_secs(3), self.peek_room(title))
            .await
            .map_err(|_| "群窗历史读取超时")??;
        if !available() {
            return Err("微信正在处理实时消息，稍后再核对".into());
        }
        extract(&view, title, owner, now)
    }

    pub(crate) async fn history_snapshot(
        &self,
        title: &str,
        own_name: &str,
        now: i64,
    ) -> Result<Vec<super::HistoryRow>, String> {
        if crate::discovery::ambiguous(title) {
            return Err("微信存在同名群，暂停读取历史".into());
        }
        let cached = || -> Result<_, String> {
            Ok(rooms()
                .get_mut(title)
                .ok_or("本群未开启历史同步")?
                .recent(own_name, Instant::now()))
        };
        let rows = if let Some(rows) = cached()? {
            rows
        } else {
            // An observation made during the GETs always takes precedence.
            let fresh = self.read_history(title, own_name, now).await?;
            let mut cache = rooms();
            let room = cache.get_mut(title).ok_or("本群历史同步已关闭")?;
            let stamp = Instant::now();
            if let Some(rows) = room.recent(own_name, stamp) {
                rows
            } else {
                room.remember(own_name, fresh, stamp);
                room.recent(own_name, stamp).unwrap_or_default()
            }
        };
        // Reading the local roster may touch disk. Never do that in observe.
        let title = title.to_owned();
        tokio::task::spawn_blocking(move || {
            let mut rows = rows;
            let mut names = BTreeMap::new();
            for row in &mut rows {
                if !row.sender.is_empty()
                    && *names
                        .entry(row.sender.clone())
                        .or_insert_with(|| crate::directory::ambiguous_sender(&title, &row.sender))
                {
                    row.verified = false;
                    row.sender.clear();
                    row.reason = "群内存在同名成员，等待核对".into();
                }
            }
            rows
        })
        .await
        .map_err(|_| "核对历史消息作者失败".into())
    }
}
