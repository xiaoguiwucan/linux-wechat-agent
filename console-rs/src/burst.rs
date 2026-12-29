//! A queue entry represents fresh observations in one chat only. WeChat's Qt
//! tree often names only the very last row. Never assign that nickname to an
//! older line merely because it happened to arrive in the same polling cycle.
use crate::{desktop::Hint, store::Rule, workspace::text};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

#[derive(Clone, Copy)]
pub(crate) struct Options {
    quiet: Duration,
    maximum: Duration,
    count: usize,
}
impl Options {
    pub(crate) fn enabled(r: &Rule) -> bool {
        r.strategy == "persona" && r.policy["merge_enabled"] != false
    }
    pub(crate) fn from_rule(r: &Rule) -> Self {
        if !Self::enabled(r) {
            return Self {
                quiet: Duration::ZERO,
                maximum: Duration::ZERO,
                count: 1,
            };
        }
        let ms = |key: &str, default: u64, min: u64, max: u64| {
            Duration::from_millis(r.policy[key].as_u64().unwrap_or(default).clamp(min, max))
        };
        Self {
            quiet: ms("merge_wait_ms", 1800, 200, 8000),
            maximum: ms("merge_max_wait_ms", 5000, 500, 15000),
            count: r.policy["merge_max_messages"]
                .as_u64()
                .unwrap_or(5)
                .clamp(2, 12) as usize,
        }
    }
    pub(crate) fn cadence(self) -> Duration {
        (self.quiet / 3).clamp(Duration::from_millis(150), Duration::from_millis(650))
    }
}

#[derive(Clone)]
struct Proof {
    sender: String,
    body: String,
    binding: String,
    direct: bool,
}
impl Proof {
    fn from_hint(hint: &Hint, binding: &str, direct: bool) -> Self {
        Self {
            sender: hint.sender.clone(),
            body: hint.body.clone(),
            binding: binding.into(),
            direct,
        }
    }
    fn from_row(v: &Value, rule: &Rule) -> Option<Self> {
        let sender = text(v, "sender");
        let body = text(v, "text");
        if sender.is_empty()
            || matches!(sender, "我" | "自己" | "Me" | "You")
            || (!rule.self_name.is_empty() && sender.eq_ignore_ascii_case(&rule.self_name))
            || v["own"] == true
            || v["kind"] != "text"
            || body.trim().is_empty()
        {
            return None;
        }
        let binding = if rule.self_name.is_empty() {
            text(v, "self_mention")
        } else {
            &rule.self_name
        };
        let direct = !binding.is_empty() && crate::conversation::bound_mention(body, binding);
        Some(Self::from_hint(
            &Hint {
                body: body.into(),
                sender: sender.into(),
            },
            binding,
            direct,
        ))
    }
    fn verified(&self, v: &Value) -> bool {
        v["kind"] == "text"
            && v["own"] != true
            && v["text"] == self.body
            && (text(v, "sender").is_empty() || v["sender"] == self.sender)
    }
}

#[derive(Clone)]
pub(crate) struct Batch {
    options: Options,
    first: Instant,
    last: Instant,
    // None is a real boundary, not evidence that the next speaker owns it.
    evidence: Vec<Option<Proof>>,
    interrupted: bool,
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
            interrupted: false,
        }
    }
    pub(crate) fn priority(&self) -> bool {
        self.evidence.iter().flatten().any(|e| e.direct)
    }
    pub(crate) fn remaining(&self, now: Instant) -> Duration {
        if self.interrupted || self.evidence.len() >= self.options.count {
            return Duration::ZERO;
        }
        (self.first + self.options.maximum)
            .min(self.last + self.options.quiet)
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
        let direct = priority
            || (!binding.is_empty() && crate::conversation::bound_mention(&hint.body, binding));
        self.push(Some(Proof::from_hint(hint, binding, direct)));
        observed + 1
    }
    fn push(&mut self, item: Option<Proof>) {
        if let Some(prev) = self.evidence.last().and_then(Option::as_ref) {
            let boundary = item.as_ref().is_none_or(|next| {
                prev.sender != next.sender
                    || (self.priority() && !next.direct && next.body.contains(['@', '＠']))
                    || (next.direct && !prev.direct && prev.body.contains(['@', '＠']))
            });
            if boundary {
                if self.priority() {
                    self.interrupted = true;
                } else {
                    self.evidence.clear();
                    self.first = self.last;
                }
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
        let latest = Proof::from_row(tail, rule)?;
        let size = self.evidence.len().min(rows.len());
        if size == 0 {
            return None;
        }
        let offset = rows.len() - size;
        let mut proofs = self.evidence[self.evidence.len() - size..].to_vec();
        let span = &rows[offset..];
        for (proof, row) in proofs.iter_mut().zip(span) {
            if proof.as_ref().is_some_and(|p| !p.verified(row)) {
                *proof = None;
            }
        }
        let last = proofs.last_mut()?;
        if last.as_ref()?.sender != latest.sender {
            return None;
        }
        // A preview with a native @ badge can be cleared by selecting its
        // session. Only a binding proven on the actual row can authorise it.
        *last = Some(latest);
        if proofs.iter().any(Option::is_none) && self.options.count > 1 {
            align_archive(rule, span, &mut proofs);
        }
        // A direct mention stays attached to its own speaker if someone else
        // interrupts. Never join across a gap, a person change or another @.
        let mut turns = vec![];
        let mut lower = 0;
        while lower < size {
            let direct = proofs[lower..]
                .iter()
                .position(|v| v.as_ref().is_some_and(|p| p.direct));
            let target = match direct {
                Some(relative) => lower + relative,
                None if turns.is_empty() => size - 1,
                None => break,
            };
            let chosen = proofs[target].as_ref()?;
            let same = |idx: usize| {
                proofs[idx].as_ref().is_some_and(|p| {
                    p.sender == chosen.sender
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
            }
            newest["merge_wait_ms"] =
                json!(now.saturating_duration_since(self.first).as_millis() as u64);
            newest["recent_per_minute"] = json!(rate);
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
        Some(turns)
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
            policy: json!({"merge_enabled":true,"merge_wait_ms":500,"merge_max_wait_ms":900,"merge_max_messages":4}),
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
}
