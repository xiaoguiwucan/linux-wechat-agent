//! A queue entry represents fresh observations in one chat only. WeChat's Qt
//! tree often names only the very last row. Never assign that nickname to an
//! older line merely because it happened to arrive in the same polling cycle.
use crate::{desktop::Hint, store::Rule, workspace::text};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, VecDeque},
    sync::Arc,
    time::{Duration, Instant},
};

#[derive(Clone, Copy)]
pub(crate) struct Options {
    quiet: Duration,
    maximum: Duration,
    count: usize,
    direct: Duration,
    mention: Duration,
    task: Duration,
    adaptive: bool,
    learn: bool,
}
impl Options {
    pub(crate) fn enabled(r: &Rule) -> bool {
        r.strategy == "persona" && r.policy["merge_enabled"] != false
    }
    pub(crate) fn from_rule(r: &Rule) -> Self {
        if !Self::enabled(r) {
            return Self::from_policy(&json!({"merge_enabled":false}));
        }
        Self::from_policy(&r.policy)
    }
    fn from_policy(policy: &Value) -> Self {
        let ms = |key: &str, default: u64, min: u64, max: u64| {
            Duration::from_millis(policy[key].as_u64().unwrap_or(default).clamp(min, max))
        };
        let enabled = policy["merge_enabled"] != false;
        let adaptive = enabled && policy["adaptive_merge"] != false;
        Self {
            quiet: ms("merge_wait_ms", 1800, 200, 8000),
            maximum: if enabled {
                ms("merge_max_wait_ms", 15000, 500, 15000)
            } else {
                Duration::ZERO
            },
            count: if enabled {
                policy["merge_max_messages"]
                    .as_u64()
                    .unwrap_or(8)
                    .clamp(2, 12) as usize
            } else {
                1
            },
            direct: ms("merge_direct_ms", 800, 200, 2000),
            mention: ms("merge_mention_ms", 4000, 500, 8000),
            task: ms("merge_task_ms", 5000, 1000, 10000),
            adaptive,
            learn: adaptive && policy["learn_intervals"] != false,
        }
    }
    fn wait(self, parts: &[&str], direct: bool, binding: &str) -> (Duration, &'static str) {
        if self.count == 1 {
            return (Duration::ZERO, "未开启消息合并");
        }
        if parts.len() >= self.count {
            return (Duration::ZERO, "达到合并条数上限");
        }
        let (wait, reason) = if !self.adaptive {
            (self.quiet, "固定静默等待")
        } else if direct {
            if parts.iter().all(|line| bare_mention(line, binding)) {
                (self.mention, "仅 @ 本人，等对方补充正文")
            } else if crate::commute::missing(parts) {
                // A second message sent exactly at the quiet deadline may
                // appear one poll later in the sidebar and another in the
                // transcript. Keep the direct lane while details are missing.
                // Re-evaluate the entire speaker's turn on each observation.
                (
                    self.direct.max(self.task + self.cadence() * 2),
                    "已 @ 本人，等对方补充到达时间或路程用时",
                )
            } else {
                (self.direct, "明确 @ 本人且已有正文，快速回应")
            }
        } else {
            // Share the parser with the conversation policy. Only the timer
            // changes here, adding a task signal cannot authorize a reply.
            let mut goal = false;
            let mut details = false;
            for line in parts {
                let (task, extra) = crate::conversation::task_signal(line);
                goal |= task;
                details |= extra;
                if goal {
                    break;
                }
            }
            match (goal, details) {
                (true, _) if parts.len() > 1 => (self.task, "任务条件仍在补充，等待说完"),
                (true, _) => (self.task, "提出任务需求，等待补充条件"),
                (false, true) => (self.task, "补充条件，等待说完"),
                _ => (self.quiet, "普通消息，短暂等待"),
            }
        };
        if wait > self.maximum {
            (self.maximum, "按本轮最长等待时间截断")
        } else {
            (wait, reason)
        }
    }
    pub(crate) fn cadence(self) -> Duration {
        (self.quiet / 3).clamp(Duration::from_millis(150), Duration::from_millis(650))
    }
}

pub(crate) fn bare_mention(body: &str, binding: &str) -> bool {
    let Some(name) = body.trim().strip_prefix(['@', '＠']) else {
        return false;
    };
    let name = name
        .trim_start()
        .trim_end_matches(|c: char| c.is_whitespace() || "：:,，".contains(c));
    if !binding.is_empty() {
        name.eq_ignore_ascii_case(binding)
    } else {
        !name.is_empty()
            && !name.chars().any(char::is_whitespace)
            && !name.contains(['@', '＠', '：', ':', '，', ',', '？', '?', '！', '!'])
    }
}
pub(crate) fn estimate(policy: &Value, parts: &[String], direct: bool) -> (u64, String) {
    let options = Options::from_policy(policy);
    let words = parts.iter().map(String::as_str).collect::<Vec<_>>();
    let (delay, reason) = options.wait(&words, direct, "");
    (delay.as_millis() as u64, reason.into())
}

// A separate in-memory learner lives in each chat. Only adjacent observations
// from the same verified author train it; a clock gap or a coalesced poll is
// not a measurement of typing speed. Retain no message bodies in the learner.
type Members = BTreeMap<String, (Instant, VecDeque<u64>)>;
#[derive(Clone, Default)]
pub(crate) struct Intervals {
    // Scheduler snapshots on idle polls share the history without copying
    // up to 128 deques per room. Only a fresh observation mutates it.
    people: Arc<Members>,
    previous: Option<(String, Instant)>,
}
impl Intervals {
    pub(crate) fn boundary(&mut self) {
        self.previous = None;
    }
    pub(crate) fn sample(&mut self, sender: &str, at: Instant, one_row: bool) -> Option<Duration> {
        let people = Arc::make_mut(&mut self.people);
        people
            .retain(|_, (seen, _)| at.saturating_duration_since(*seen) < Duration::from_secs(1800));
        if people.len() >= 128 && !people.contains_key(sender) {
            if let Some(name) = people
                .iter()
                .min_by_key(|(_, entry)| entry.0)
                .map(|(k, _)| k.clone())
            {
                people.remove(&name);
            }
        }
        let (last, samples) = people
            .entry(sender.to_owned())
            .or_insert_with(|| (at, VecDeque::new()));
        *last = at;
        if let Some((prev, time)) = self.previous.take() {
            let gap = at.saturating_duration_since(time).as_millis() as u64;
            if one_row && prev == sender && (200..=8000).contains(&gap) {
                if samples.len() == 8 {
                    samples.pop_front();
                }
                samples.push_back(gap);
            }
        }
        if one_row {
            self.previous = Some((sender.to_owned(), at));
        }
        if samples.len() < 2 {
            return None;
        }
        let mut gaps = samples.iter().copied().collect::<Vec<_>>();
        gaps.sort_unstable();
        // Cover most observed pauses plus one poll. Ignore isolated outliers
        // after the initial learning phase. Never lower the configured floor.
        let upper = gaps[(3 * gaps.len() - 1) / 4];
        Some(Duration::from_millis(upper + 400))
    }
}

#[derive(Clone)]
struct Proof {
    sender: String,
    body: String,
    binding: String,
    direct: bool,
    quote: Option<(String, String)>,
}
fn quote(v: &Value) -> Option<(String, String)> {
    v["quoted_target"]
        .as_str()
        .map(|name| (name.to_owned(), text(v, "quote_text").to_owned()))
}
// A group member replying to a different person is not continuing
// our conversation, unless the new body itself addresses this account.
fn quote_for_me(v: &Value, binding: &str) -> bool {
    v["quoted_target"]
        .as_str()
        .is_none_or(|target| !binding.is_empty() && target.eq_ignore_ascii_case(binding))
}
impl Proof {
    fn from_hint(hint: &Hint, binding: &str, direct: bool) -> Self {
        Self {
            sender: hint.sender.clone(),
            body: hint.body.clone(),
            binding: binding.into(),
            direct,
            quote: None,
        }
    }
    fn from_row(v: &Value, rule: &Rule) -> Option<Self> {
        Self::check_row(v, rule).ok()
    }
    fn check_row(v: &Value, rule: &Rule) -> Result<Self, &'static str> {
        let sender = text(v, "sender");
        let body = text(v, "text");
        if sender.is_empty() {
            return Err("当前消息未显示发言人");
        }
        if matches!(sender, "我" | "自己" | "Me" | "You")
            || (!rule.self_name.is_empty() && sender.eq_ignore_ascii_case(&rule.self_name))
            || v["own"] == true
        {
            return Err("登录账号自己的消息，不参与接话");
        }
        if v["kind"] != "text" {
            return Err("末条不是文字，未找到可核对的提问");
        }
        if v["share_kind"].is_string() && !v["share_preview_hash"].is_string() {
            return Err("分享卡片未能与会话预览核对");
        }
        if body.trim().is_empty() {
            return Err("消息正文为空");
        }
        let binding = if rule.self_name.is_empty() {
            text(v, "self_mention")
        } else {
            &rule.self_name
        };
        let direct = !v["share_kind"].is_string()
            && !binding.is_empty()
            && (crate::conversation::bound_mention(body, binding)
                || crate::conversation::quotes_self(v, &rule.self_name));
        if !direct && !quote_for_me(v, binding) {
            return Err(if binding.is_empty() {
                "无法确认引用对象是登录账号，已跳过"
            } else {
                "该消息引用其他群友，正文未明确 @ 本人，已跳过"
            });
        }
        let mut proof = Self::from_hint(
            &Hint {
                body: body.into(),
                sender: sender.into(),
            },
            binding,
            direct,
        );
        proof.quote = quote(v);
        Ok(proof)
    }
    fn verified(&self, v: &Value) -> bool {
        v["kind"] == "text"
            && (self.direct || quote_for_me(v, &self.binding))
            && v["own"] != true
            && v["text"] == self.body
            && self.quote == quote(v)
            && (text(v, "sender").is_empty() || v["sender"] == self.sender)
    }
}

/// Report the same eligibility check used by resolution. Never copy the
/// body, quoted text or target into diagnostics.
pub(crate) fn skip_reason(rows: &[Value], rule: &Rule) -> &'static str {
    let Some(tail) = rows.last() else {
        return "当前群窗没有可核对的消息";
    };
    Proof::check_row(tail, rule)
        .err()
        .unwrap_or("当前文字与接收时核对的内容或发言人不一致")
}

#[derive(Clone)]
pub(crate) struct Batch {
    options: Options,
    first: Instant,
    last: Instant,
    // None is a real boundary, not evidence that the next speaker owns it.
    evidence: Vec<Option<Proof>>,
    // Distance from the end is relative to the sampled room, not a Qt
    // screen coordinate. Rebound only across a confirmed transcript overlap.
    protected: Vec<(usize, Proof)>,
    interrupted: bool,
    wait: Duration,
    reason: String,
}

pub(crate) struct Turn {
    pub(crate) newest: Value,
    pub(crate) transcript: Vec<Value>,
    pub(crate) anchor: usize,
}

impl Batch {
    pub(crate) fn new(rule: &Rule, now: Instant) -> Self {
        Self {
            options: Options::from_rule(rule),
            first: now,
            last: now,
            evidence: vec![],
            protected: Vec::new(),
            interrupted: false,
            wait: Duration::ZERO,
            reason: String::new(),
        }
    }
    pub(crate) fn priority(&self) -> bool {
        self.guarded() || self.evidence.iter().flatten().any(|e| e.direct)
    }
    pub(crate) fn guarded(&self) -> bool {
        !self.protected.is_empty()
    }
    pub(crate) fn known_direct(&self, back: usize, row: &Value) -> Option<&str> {
        self.protected
            .iter()
            .find(|(i, h)| *i == back && h.verified(row))
            .map(|(_, h)| h.sender.as_str())
            .or_else(|| {
                self.evidence
                    .iter()
                    .rev()
                    .nth(back)?
                    .as_ref()
                    .filter(|p| p.direct && p.verified(row))
                    .map(|p| p.sender.as_str())
            })
    }
    pub(crate) fn protect(&mut self, items: Vec<(usize, Hint)>, rows: &[Value], rule: &Rule) {
        self.protected = items
            .into_iter()
            .filter_map(|(back, h)| {
                let mut row = rows.get(rows.len().checked_sub(back + 1)?)?.clone();
                row["sender"] = json!(h.sender);
                Proof::from_row(&row, rule)
                    .filter(|p| p.direct)
                    .map(|p| (back, p))
            })
            .collect();
        self.interrupted = true;
        self.reason = "已核实前文 @ 或引用本人，按原发言人单独处理".into();
        self.wait = Duration::ZERO;
    }
    // A contradictory author invalidates only that participant's proof.
    pub(crate) fn check_authors(&mut self, frame: &Value) {
        let Some(rows) = frame["messages"].as_array() else {
            return;
        };
        let consistent = |back: usize, sender: &str| {
            let Some(index) = rows.len().checked_sub(back + 1) else {
                return false;
            };
            frame["verified_authors"]
                .get(index.to_string())
                .is_none_or(|v| v == sender)
        };
        self.protected
            .retain(|(back, h)| consistent(*back, &h.sender));
        for (back, item) in self.evidence.iter_mut().rev().enumerate() {
            if item.as_ref().is_some_and(|p| !consistent(back, &p.sender)) {
                *item = None;
            }
        }
    }
    pub(crate) fn age(&self, now: Instant) -> Duration {
        now.saturating_duration_since(self.last)
    }
    pub(crate) fn observed_rows(&self) -> usize {
        self.evidence.len()
    }
    // An image occupies one position in the transcript. Preserve it as a
    // boundary so no later message can shift a proof onto a neighbouring row.
    pub(crate) fn observe_image(
        &mut self,
        rule: &Rule,
        rows: &[Value],
        added: usize,
        now: Instant,
    ) -> bool {
        let first = rows.len().saturating_sub(added.clamp(1, 24));
        if added > 24 {
            self.evidence.clear();
        }
        for row in &rows[first..rows.len().saturating_sub(1)] {
            self.push(Proof::from_row(row, rule));
        }
        self.push(None);
        self.last = now;
        self.reason = "图片已到，核对原图和发言人".into();
        self.evidence.iter().any(Option::is_some)
    }
    pub(crate) fn await_image(&mut self, delay: Duration, explicit: bool) {
        if !self.interrupted && (explicit || self.wait < delay) {
            // An explicitly addressed picture question has a separate
            // upload deadline. It must survive a shorter text-only cap.
            let elapsed = self.last.saturating_duration_since(self.first);
            if explicit {
                self.options.maximum = self.options.maximum.max(elapsed + delay);
            }
            self.wait = delay.min(self.options.maximum.saturating_sub(elapsed));
            self.reason = "等待同一位群友补充图片".into();
        }
    }
    pub(crate) fn wait_for_caption(&mut self, delay: Duration) {
        self.wait = delay;
        self.options.maximum = self.options.maximum.max(delay);
        self.reason = "等待新图片的文字补充".into();
    }
    pub(crate) fn remaining(&self, now: Instant) -> Duration {
        if self.interrupted || self.evidence.len() >= self.options.count {
            return Duration::ZERO;
        }
        (self.first + self.options.maximum)
            .min(self.last + self.wait)
            .saturating_duration_since(now)
    }
    pub(crate) fn observe(
        &mut self,
        rule: &Rule,
        hint: &Hint,
        priority: bool,
        rows: &[Value],
        added: usize,
        now: Instant,
    ) -> usize {
        self.last = now;
        // The merge count limits the reply, not mention detection. An early
        // direct address in a longer same-poll burst must remain visible.
        let count = if self.options.count == 1 {
            1
        } else {
            added.clamp(1, 24)
        };
        let mut observed = 0;
        if self.options.count == 1 || added > 24 {
            self.evidence.clear();
        }
        for back in (1..count).rev() {
            let item = rows
                .len()
                .checked_sub(back + 1)
                .and_then(|i| Proof::from_row(&rows[i], rule));
            if item.is_some() {
                observed += 1;
            }
            self.push(item);
        }
        let explicit = rows.last().and_then(|v| Proof::from_row(v, rule));
        let binding = explicit
            .as_ref()
            .map(|item| item.binding.as_str())
            .unwrap_or(&rule.self_name);
        let share = rows.last().is_some_and(|v| v["share_kind"].is_string());
        let direct = !share
            && (priority
                || explicit
                    .as_ref()
                    .is_some_and(|p| p.direct && p.sender == hint.sender && p.body == hint.body)
                || (!binding.is_empty()
                    && crate::conversation::bound_mention(&hint.body, binding)));
        let mut proof = Proof::from_hint(hint, binding, direct);
        if let Some(row) = rows.last().filter(|v| v["text"] == hint.body) {
            proof.quote = quote(row);
        }
        self.push(Some(proof));
        let parts = self
            .evidence
            .iter()
            .flatten()
            .map(|p| p.body.as_str())
            .collect::<Vec<_>>();
        let (wait, reason) = self.options.wait(&parts, self.priority(), binding);
        self.reason = reason.into();
        self.wait = wait;
        if self.interrupted {
            self.reason = "有人插话，优先处理已确认的 @".into();
            self.wait = Duration::ZERO;
        } else if self.evidence.len() >= self.options.count {
            self.reason = "达到合并条数上限".into();
            self.wait = Duration::ZERO;
        }
        observed + 1
    }
    pub(crate) fn adapt(&mut self, history: &mut Intervals, sender: &str, single: bool) {
        if !self.options.learn {
            history.boundary();
        } else if let Some(learned) = history.sample(sender, self.last, single) {
            if !self.priority() && !self.wait.is_zero() && learned > self.wait {
                self.wait = learned.min(self.wait + Duration::from_millis(2500));
                self.reason = "根据这位成员近期的发言间隔延长等待".into();
            }
        }
        let budget = self
            .options
            .maximum
            .saturating_sub(self.last.saturating_duration_since(self.first));
        if self.wait > budget {
            self.wait = budget;
            self.reason = "按本轮最长等待时间截断".into();
        }
    }
    pub(crate) fn queue_item(&self, chat: &str, now: Instant) -> Value {
        let extra = self
            .protected
            .iter()
            .filter(|(back, h)| {
                self.evidence
                    .iter()
                    .rev()
                    .nth(*back)
                    .and_then(Option::as_ref)
                    .is_none_or(|p| p.sender != h.sender || p.body != h.body)
            })
            .count();
        json!({"chat":chat,"parts":self.evidence.iter().flatten().count()+extra,
            "remaining_ms":self.remaining(now).as_millis() as u64,
            "elapsed_ms":now.saturating_duration_since(self.first).as_millis() as u64,
            "wait_ms":self.wait.as_millis() as u64,"reason":self.reason})
    }
    fn push(&mut self, item: Option<Proof>) {
        if let Some(prev) = self.evidence.last().and_then(Option::as_ref) {
            let boundary = item.as_ref().is_none_or(|next| {
                prev.sender != next.sender
                    || (self.priority() && !next.direct && next.body.contains(['@', '＠']))
                    || (next.direct && !prev.direct && prev.body.contains(['@', '＠']))
            });
            if boundary {
                // A different verified participant gets a separate turn.
                // Keep the previous evidence until the live row is checked.
                self.interrupted = true;
            }
        }
        self.evidence.push(item);
        // Bounded even when one busy chat has yielded its turn to others.
        if self.evidence.len() > 24 {
            self.evidence.remove(0);
        }
    }

    pub(crate) fn resolve(
        self,
        rows: &[Value],
        rule: &Rule,
        now: Instant,
        rate: usize,
    ) -> Option<Vec<Turn>> {
        let tail = rows.last()?;
        let latest = Proof::from_row(tail, rule);
        let media = tail["kind"] == "image"
            && tail["own"] != true
            && self.evidence.last().is_some_and(Option::is_none);
        let named = self
            .evidence
            .last()
            .and_then(Option::as_ref)
            .is_some_and(|p| {
                tail["sender"] == p.sender
                    && crate::desktop::hint_matches_body(tail, &p.body)
                    && tail["own"] != true
                    && tail["kind"] == "text"
            });
        if !media && !named && !self.guarded() {
            return None;
        }
        // Muted groups often change their preview without increasing the
        // unread count. A fresh exact suffix can be longer than that delta.
        let bound = if rule.policy["independent_source"] != false && !self.guarded() {
            rows.iter()
                .rev()
                .take(24)
                .take_while(|r| r["message_source"].is_string())
                .count()
        } else {
            0
        };
        let pinned = self
            .protected
            .iter()
            .map(|(back, _)| back + 1)
            .max()
            .unwrap_or(0);
        let size = self.evidence.len().max(bound).max(pinned).min(rows.len());
        let offset = rows.len() - size;
        let mut proofs = vec![None; size.saturating_sub(self.evidence.len())];
        proofs.extend_from_slice(&self.evidence[self.evidence.len().saturating_sub(size)..]);
        let span = &rows[offset..];
        for (proof, row) in proofs.iter_mut().zip(span) {
            if proof.as_ref().is_some_and(|p| !p.verified(row)) {
                *proof = None;
            }
        }
        let last = proofs.last_mut()?;
        // A preview with a native @ badge can be cleared by selecting its
        // session. Only a binding proven on the actual row can authorise it.
        if named {
            *last = latest;
        }
        for (back, p) in &self.protected {
            let Some(i) = size.checked_sub(back + 1) else {
                continue;
            };
            if p.verified(&span[i])
                && (crate::conversation::bound_mention(&p.body, &rule.self_name)
                    || crate::conversation::quotes_self(&span[i], &rule.self_name))
                && rows.iter().filter(|v| v["text"] == p.body).count() == 1
            {
                proofs[i] = Some(p.clone());
            } else {
                proofs[i] = None;
            }
        }
        for (proof, row) in proofs.iter_mut().zip(span) {
            if !self.guarded() && proof.is_none() && row["message_source"].is_string() {
                *proof = Proof::from_row(row, rule)
            }
        }
        if rule.policy["independent_source"] != false
            && !self.guarded()
            && proofs.iter().any(Option::is_none)
            && self.options.count > 1
        {
            align_archive(rule, span, &mut proofs);
        }
        // A direct mention stays attached to its own speaker if someone else
        // interrupts. Never join across a gap, a person change or another @.
        let mut turns = vec![];
        let mut lower = 0;
        while lower < size {
            let Some(relative) = proofs[lower..].iter().position(Option::is_some) else {
                break;
            };
            let first = lower + relative;
            let speaker = &proofs[first].as_ref()?.sender;
            let ambiguous = proofs
                .get(first + 1)
                .and_then(Option::as_ref)
                .is_some_and(|p| &p.sender == speaker)
                && crate::scope::ambiguous_for_merge(&rule.chat, speaker);
            let group = proofs[first..]
                .iter()
                .zip(&span[first..])
                .take(if ambiguous { 1 } else { self.options.count })
                .take_while(|(p, row)| {
                    !row["share_kind"].is_string()
                        && p.as_ref()
                            .is_some_and(|p| &p.sender == speaker && p.quote.is_none())
                })
                .map(|(p, _)| p);
            let target = first
                + group
                    .enumerate()
                    .find_map(|(i, p)| p.as_ref()?.direct.then_some(i))
                    .unwrap_or(0);
            let chosen = proofs[target].as_ref()?;
            let same = |idx: usize| {
                !ambiguous
                    && !span[target]["share_kind"].is_string()
                    && !span[idx]["share_kind"].is_string()
                    && chosen.quote.is_none()
                    && proofs[idx].as_ref().is_some_and(|p| {
                        p.sender == chosen.sender
                            && p.quote.is_none()
                            && !(chosen.direct && !p.direct && p.body.contains(['@', '＠']))
                    })
            };
            let mut start = target;
            let mut end = target + 1;
            let mut length = chosen.body.trim().chars().count();
            while end < size && same(end) && end - start < self.options.count {
                let add = text(&span[end], "text").trim().chars().count() + 1;
                if length + add > 2000 {
                    break;
                }
                length += add;
                end += 1;
            }
            while start > lower && same(start - 1) && end - start < self.options.count {
                let add = text(&span[start - 1], "text").trim().chars().count() + 1;
                if length + add > 2000 {
                    break;
                }
                length += add;
                start -= 1;
            }
            let parts = span[start..end]
                .iter()
                .map(|row| text(row, "text"))
                .collect::<Vec<_>>();
            let body = parts.iter().map(|s| s.trim()).collect::<Vec<_>>().join(" ");
            let mut newest = span[end - 1].clone();
            newest["text"] = json!(body);
            newest["sender"] = json!(chosen.sender);
            newest["parts"] = json!(parts);
            if chosen.direct && !chosen.binding.is_empty() {
                newest["self_mention"] = json!(chosen.binding);
                if crate::conversation::quotes_self(&newest, &rule.self_name) {
                    newest["direct_quote"] = json!(true);
                }
                if end < size {
                    newest["interleaved_batch"] = json!(true);
                }
            }
            newest["merge_wait_ms"] =
                json!(now.saturating_duration_since(self.first).as_millis() as u64);
            newest["recent_per_minute"] = json!(rate);
            newest["merge_reason"] = json!(self.reason);
            newest["merge_target_ms"] = json!(self.wait.as_millis() as u64);
            let mut transcript = rows[..offset + start].to_vec();
            transcript.push(newest.clone());
            turns.push(Turn {
                newest,
                transcript,
                anchor: offset + start,
            });
            // A single sender's consecutive mentions may share a turn. Never
            // consume a second sender's direct address when closing the first.
            lower = end;
        }
        if turns.len() > 1 {
            for turn in &mut turns {
                turn.newest["interleaved_batch"] = json!(true);
            }
        }
        (!turns.is_empty()).then_some(turns)
    }
}

// Optional corroboration for a same-poll burst. The plaintext archive may lag,
// or may not exist. Require the exact newest sequence from the unique group,
// a current timestamp and the same non-empty member ID as the named live row.
// Unknown authors otherwise remain boundaries. Nothing in this path authorises
// opening a chat, replaying archived messages or selecting an older tail.
fn align_archive(rule: &Rule, rows: &[Value], proofs: &mut [Option<Proof>]) {
    let Ok(group) = crate::scope::group_id(&rule.chat) else {
        return;
    };
    if group.is_empty() {
        return;
    }
    let path = crate::runtime().join("memory/wechat_memory.sqlite");
    let Ok(db) =
        rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
    else {
        return;
    };
    let _ = db.busy_timeout(Duration::from_millis(60));
    let _ = align(&db, &group, rows, proofs, rule);
}
fn align(
    db: &rusqlite::Connection,
    group: &str,
    rows: &[Value],
    proofs: &mut [Option<Proof>],
    rule: &Rule,
) -> rusqlite::Result<()> {
    let Some(tail) = proofs.last().and_then(|v| v.clone()) else {
        return Ok(());
    };
    let mut q = db.prepare(
        "SELECT type_label,coalesce(nullif(message_content,''),compress_content,''),create_time
        FROM messages WHERE chat_username=?1 ORDER BY create_time DESC,local_id DESC LIMIT ?2",
    )?;
    let mut source = q.query(rusqlite::params![group, rows.len()])?;
    let now = chrono::Utc::now().timestamp();
    let mut owner = String::new();
    let mut validated = vec![];
    for i in (0..rows.len()).rev() {
        let Some(r) = source.next()? else {
            break;
        };
        let raw = r.get::<_, String>(1)?;
        let Some((id, body)) = raw.split_once(":\n") else {
            break;
        };
        if r.get::<_, String>(0)? != "text"
            || !(0..=60).contains(&now.saturating_sub(r.get(2)?))
            || id.is_empty()
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"@_-.".contains(&b))
            || rows[i]["kind"] != "text"
            || rows[i]["own"] == true
            || rows[i]["text"] != body
            || proofs[i].as_ref().is_some_and(|p| p.sender != tail.sender)
        {
            break;
        }
        if owner.is_empty() {
            owner = id.to_string();
        }
        if owner != id || std::env::var("WECHAT_ACCOUNT_USERNAME").is_ok_and(|name| name == id) {
            break;
        }
        if proofs[i].is_none() {
            let mut named = rows[i].clone();
            named["sender"] = json!(tail.sender);
            validated.push((i, Proof::from_row(&named, rule)));
        }
    }
    for (i, item) in validated {
        proofs[i] = item;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn rule() -> Rule {
        Rule {
            chat: "演练群".into(),
            self_name: "小风".into(),
            mode: "auto".into(),
            strategy: "persona".into(),
            policy: json!({"merge_enabled":true,"adaptive_merge":false,"merge_wait_ms":500,"merge_max_wait_ms":900,"merge_max_messages":4}),
            ..Default::default()
        }
    }
    fn msg(sender: &str, body: &str) -> Value {
        json!({"kind":"text","sender":sender,"text":body})
    }
    fn feed(b: &mut Batch, rule: &Rule, rows: &[Value], added: usize, at: Instant) {
        let row = rows.last().unwrap();
        b.observe(
            rule,
            &Hint {
                sender: text(row, "sender").into(),
                body: text(row, "text").into(),
            },
            false,
            rows,
            added,
            at,
        );
    }

    #[test]
    fn same_poll_merges_only_verified_consecutive_rows_and_caps_wait() {
        let r = rule();
        let start = Instant::now();
        let mut b = Batch::new(&r, start);
        let mut rows = vec![
            msg("乙", "前面说过"),
            msg("甲", "@小风\u{2005}"),
            msg("甲", "明天"),
        ];
        feed(&mut b, &r, &rows, 2, start);
        assert!(b.priority());
        assert_eq!(b.remaining(start), Duration::from_millis(500));
        rows.push(msg("甲", "几点集合"));
        feed(&mut b, &r, &rows, 1, start + Duration::from_millis(450));
        assert_eq!(
            b.remaining(start + Duration::from_millis(800)),
            Duration::from_millis(100)
        );
        let turn = b
            .resolve(&rows, &r, start + Duration::from_millis(900), 3)
            .unwrap()
            .remove(0);
        assert_eq!(turn.newest["text"], "@小风 明天 几点集合");
        assert_eq!(
            turn.newest["parts"],
            json!(["@小风\u{2005}", "明天", "几点集合"])
        );
        assert_eq!(turn.newest["merge_wait_ms"], 900);
        assert_eq!(turn.newest["recent_per_minute"], 3);
        assert_eq!(turn.transcript.len(), 2);
        assert_eq!(turn.transcript[0]["text"], "前面说过");
    }

    #[test]
    fn interruption_preserves_direct_addressee_and_sender_without_mixing() {
        for (other, body) in [("乙", "路过"), ("甲", "@小明 请你看看")] {
            let t = Instant::now();
            let mut b = Batch::new(&rule(), t);
            let mut rows = vec![msg("甲", "@小风 在吗")];
            feed(&mut b, &rule(), &rows, 1, t);
            rows[0]["sender"] = json!("");
            rows.push(msg(other, body));
            feed(&mut b, &rule(), &rows, 1, t);
            assert!(b.remaining(t).is_zero());
            let turn = b.resolve(&rows, &rule(), t, 2).unwrap().remove(0);
            assert_eq!(turn.newest["sender"], "甲");
            assert_eq!(turn.newest["parts"], json!(["@小风 在吗"]));
            assert_eq!(turn.transcript.len(), 1);
        }
    }

    #[test]
    fn direct_departure_waits_for_missing_inputs_and_speeds_up_when_complete() {
        let mut r = rule();
        r.policy = json!({});
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        for separator in [" ", "\u{2005}"] {
            let mut batch = Batch::new(&r, start);
            let goal = format!("@小风{separator}帮我算一下明天几点出门");
            let arrival = "早上九点半要到公司";
            let travel = "路上要四十分钟，还得提前十五分钟到";
            let mut rows = vec![msg("甲", &goal)];
            feed(&mut batch, &r, &rows, 1, start);
            assert!(batch.priority());
            assert_eq!(batch.remaining(start), Duration::from_millis(6200));
            assert!(!batch.remaining(at(5400)).is_zero());
            rows[0]["sender"] = json!("");
            rows.push(msg("甲", arrival));
            feed(&mut batch, &r, &rows, 1, at(5400));
            assert!(!batch.remaining(at(11000)).is_zero());
            rows[1]["sender"] = json!("");
            rows.push(msg("甲", travel));
            feed(&mut batch, &r, &rows, 1, at(11000));
            assert_eq!(batch.remaining(at(11000)), Duration::from_millis(800));
            assert!(batch.remaining(at(11800)).is_zero());
            let turns = batch.resolve(&rows, &r, at(11800), 3).unwrap();
            assert_eq!(turns.len(), 1);
            assert_eq!(turns[0].newest["sender"], "甲");
            assert_eq!(turns[0].newest["self_mention"], "小风");
            assert_eq!(turns[0].newest["parts"], json!([goal, arrival, travel]));
        }
    }

    #[test]
    fn departure_wait_respects_group_options_and_never_borrows_a_second_speakers_details() {
        let goal = "@小风 帮我算一下明天几点出门";
        let estimate_for = |p: Value, body: &str| estimate(&p, &[body.to_owned()], true).0;
        assert_eq!(estimate_for(json!({"merge_task_ms":2800}), goal), 4000);
        assert_eq!(estimate_for(json!({"merge_max_wait_ms":3000}), goal), 3000);
        assert_eq!(estimate_for(json!({"adaptive_merge":false}), goal), 1800);
        assert_eq!(estimate_for(json!({"merge_enabled":false}), goal), 0);
        assert_eq!(
            estimate_for(
                json!({"merge_direct_ms":450}),
                "@小风 早上九点半要到公司，路上要四十分钟，几点出门？"
            ),
            450
        );
        let start = Instant::now();
        let mut r = rule();
        r.policy = json!({});
        let mut b = Batch::new(&r, start);
        let mut rows = vec![msg("甲", goal)];
        feed(&mut b, &r, &rows, 1, start);
        let next = start + Duration::from_secs(1);
        rows[0]["sender"] = json!("");
        rows.push(msg("乙", "早上九点半要到公司"));
        feed(&mut b, &r, &rows, 1, next);
        assert!(b.priority() && b.remaining(next).is_zero());
        let turns = b.resolve(&rows, &r, next, 2).unwrap();
        assert_eq!(turns.len(), 2);
        assert_eq!(turns[1].newest["sender"], "乙");
        assert_eq!(turns[1].newest["parts"], json!(["早上九点半要到公司"]));
        assert_eq!(turns[0].newest["sender"], "甲");
        assert_eq!(turns[0].newest["parts"], json!([goal]));
        assert_eq!(turns[0].transcript.len(), 1);
    }

    #[test]
    fn unknown_qt_speaker_requires_recent_ordered_group_evidence() {
        let c = rusqlite::Connection::open_in_memory().unwrap();
        c.execute_batch("CREATE TABLE messages(chat_username TEXT,type_label TEXT,message_content TEXT,compress_content TEXT,create_time INTEGER,local_id INTEGER);
            INSERT INTO messages VALUES('G','text','wxid_a:
明天',NULL,unixepoch(),1),('G','text','wxid_a:
几点',NULL,unixepoch(),2),('H','text','wxid_b:
点名',NULL,unixepoch(),3);").unwrap();
        let r = rule();
        let rows = vec![msg("", "明天"), msg("甲", "几点")];
        let evidence = || vec![None, Proof::from_row(&rows[1], &r)];
        let mut proofs = evidence();
        align(&c, "G", &rows, &mut proofs, &r).unwrap();
        assert_eq!(proofs[0].as_ref().unwrap().sender, "甲");
        let mut wrong = evidence();
        align(&c, "H", &rows, &mut wrong, &r).unwrap();
        assert!(wrong[0].is_none());
        for sql in ["UPDATE messages SET message_content='wxid_b:'||char(10)||'明天' WHERE local_id=1",
            "UPDATE messages SET message_content='wxid_a:'||char(10)||'明天',create_time=unixepoch()-600 WHERE local_id=1"]{
            c.execute_batch(sql).unwrap();
            let mut unknown=evidence();
            align(&c,"G",&rows,&mut unknown,&r).unwrap();
            assert!(unknown[0].is_none());
        }
    }

    #[test]
    fn simulation_and_runtime_respect_adaptive_modes_and_caps() {
        let policy = json!({});
        let ms = |policy: &Value, parts: &[&str], direct| {
            estimate(
                policy,
                &parts.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
                direct,
            )
            .0
        };
        assert_eq!(ms(&policy, &["我想制作一份轮转任务表"], false), 5000);
        assert_eq!(ms(&policy, &["我们一共有四组"], false), 5000);
        assert_eq!(ms(&policy, &["每组两名"], false), 5000);
        assert_eq!(ms(&policy, &["刚到"], false), 1800);
        assert_eq!(ms(&policy, &["@林苇\u{2005}"], true), 4000);
        assert_eq!(ms(&policy, &["＠林苇\u{2005}", "最近怎么样"], true), 800);
        assert_eq!(ms(&policy, &["@林苇 帮我做份表格"], true), 800);
        assert_eq!(ms(&json!({"merge_enabled":false}), &["刚到"], false), 0);
        assert_eq!(
            ms(
                &json!({"merge_max_messages":2}),
                &["我想制作一份轮转任务表", "还有个条件"],
                false
            ),
            0
        );
        assert_eq!(
            ms(
                &json!({"merge_max_wait_ms":2500}),
                &["我们一共有四组"],
                false
            ),
            2500
        );
        assert_eq!(
            ms(
                &json!({"adaptive_merge":false,"merge_wait_ms":600}),
                &["@林苇"],
                true
            ),
            600
        );
        assert_eq!(
            ms(&json!({"merge_direct_ms":300}), &["@林苇 好久不见"], true),
            300
        );
    }

    #[test]
    fn interval_samples_are_bounded_ephemeral_and_scoped_to_an_adjacent_speaker() {
        let mut left = Intervals::default();
        let mut right = Intervals::default();
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        assert!(left.sample("甲", at(0), true).is_none());
        assert!(left.sample("甲", at(3000), true).is_none());
        assert!(left.sample("甲", at(6000), false).is_none());
        assert!(left.sample("甲", at(7000), true).is_none());
        assert!(left.sample("乙", at(8000), true).is_none());
        assert!(left.sample("甲", at(9000), true).is_none());
        assert!(right.sample("甲", at(10000), true).is_none());
        assert_eq!(
            left.sample("甲", at(13000), true),
            Some(Duration::from_millis(4400))
        );
        assert!(left.sample("乙", at(15000), true).is_none());
        assert!(right.sample("甲", at(17000), true).is_none());
        left.boundary();
        for i in 0..9 {
            left.sample("甲", at(18000 + i * 2000), true);
        }
        assert_eq!(left.people["甲"].1.len(), 8);
        assert_eq!(
            left.sample("甲", at(41000), true),
            Some(Duration::from_millis(2400))
        );
        assert!(left.sample("甲", at(1900000), true).is_none());
        assert_eq!(left.people.len(), 1);
    }

    #[test]
    fn learned_quiet_time_never_delays_direct_mentions_or_crosses_deadline() {
        let mut intervals = Intervals::default();
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        for t in [0, 4000, 8000] {
            intervals.sample("甲", at(t), true);
        }
        let mut r = rule();
        r.policy = json!({"merge_max_wait_ms":6000});
        let mut b = Batch::new(&r, at(12000));
        feed(&mut b, &r, &[msg("甲", "早")], 1, at(12000));
        b.adapt(&mut intervals, "甲", true);
        // The learned 4400ms is capped at configured quiet + 2500ms.
        assert_eq!(b.queue_item("本群", at(12000))["wait_ms"], 4300);
        assert_eq!(b.queue_item("本群", at(13000))["remaining_ms"], 3300);
        feed(
            &mut b,
            &r,
            &[msg("甲", "早"), msg("甲", "刚才没看见")],
            1,
            at(16000),
        );
        b.adapt(&mut intervals, "甲", true);
        assert_eq!(b.queue_item("本群", at(16000))["wait_ms"], 2000);
        assert!(b.remaining(at(18000)).is_zero());
        for (body, expected) in [("@小风\u{2005}", 4000), ("@小风\u{2005}下午好", 800)] {
            let mut b = Batch::new(&r, at(20000));
            feed(&mut b, &r, &[msg("甲", body)], 1, at(20000));
            b.adapt(&mut intervals, "甲", true);
            assert_eq!(b.queue_item("本群", at(20000))["wait_ms"], expected);
        }
        r.policy["learn_intervals"] = json!(false);
        let mut b = Batch::new(&r, at(24000));
        feed(&mut b, &r, &[msg("甲", "刚才没看见")], 1, at(24000));
        b.adapt(&mut intervals, "甲", true);
        assert_eq!(b.queue_item("本群", at(24000))["wait_ms"], 1800);
        assert!(!b
            .queue_item("本群", at(24000))
            .to_string()
            .contains("没看见"));
    }

    #[test]
    fn muted_room_can_recover_a_verified_suffix_without_backfilling_an_old_row() {
        let r = rule();
        let mut rows = vec![
            msg("", "旧内容"),
            msg("甲", "@小风 在吗"),
            msg("乙", "@小风 有人吗"),
        ];
        for row in rows.iter_mut().skip(1) {
            row["message_source"] = json!("atspi")
        }
        let t = Instant::now();
        let mut b = Batch::new(&r, t);
        feed(&mut b, &r, &rows, 1, t);
        let turns = b.resolve(&rows, &r, t, 2).unwrap();
        assert_eq!(turns.len(), 2);
        assert_eq!(turns[0].newest["sender"], "甲");
        assert_eq!(turns[1].newest["sender"], "乙");
        assert!(turns.iter().all(|t| t.newest["interleaved_batch"] == true));
        rows[2]["quoted_target"] = json!("丙");
        rows[2]["text"] = json!("是吗");
        let mut b = Batch::new(&r, t);
        feed(&mut b, &r, &rows, 1, t);
        let turns = b.resolve(&rows, &r, t, 2).unwrap();
        assert_eq!(turns.len(), 1);
        assert_eq!(turns[0].newest["sender"], "甲");
    }
    #[test]
    fn short_text_and_direct_mentions_survive_but_other_peoples_quotes_have_a_specific_skip_reason()
    {
        let mut r = rule();
        r.self_name = "演示助手".into();
        r.policy["independent_source"] = json!(false);
        let t = Instant::now();
        for (body, quote, allowed) in [
            ("好", None, true),
            ("？", Some("演示助手"), true),
            ("嗯", Some("乙"), false),
            ("@演示助手\u{2005}?", Some("乙"), true),
        ] {
            let mut row = msg("甲", body);
            if let Some(name) = quote {
                row["quoted_target"] = json!(name);
            }
            let rows = [row];
            let mut batch = Batch::new(&r, t);
            feed(&mut batch, &r, &rows, 1, t);
            let result = batch.resolve(&rows, &r, t, 1);
            assert_eq!(result.is_some(), allowed);
            if !allowed {
                assert_eq!(
                    skip_reason(&rows, &r),
                    "该消息引用其他群友，正文未明确 @ 本人，已跳过"
                );
                r.self_name.clear();
                assert_eq!(skip_reason(&rows, &r), "无法确认引用对象是登录账号，已跳过");
                r.self_name = "演示助手".into();
            } else if body.starts_with('@') {
                assert_eq!(result.unwrap()[0].newest["self_mention"], "演示助手");
            }
        }
    }
    #[test]
    fn replies_to_other_people_cannot_join_a_task_except_direct_mentions() {
        let mut r = rule();
        r.self_name = "小风".into();
        let mut item = msg("甲", "路上十分钟");
        item["quoted_target"] = json!("乙");
        assert!(Proof::from_row(&item, &r).is_none());
        item["quoted_target"] = json!("小风");
        assert!(Proof::from_row(&item, &r).is_some());
        item["quoted_target"] = json!("乙");
        item["text"] = json!("@小风 你觉得呢");
        assert!(Proof::from_row(&item, &r).unwrap().direct);
    }
}
