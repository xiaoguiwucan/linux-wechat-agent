//! The room supplies counts, never another member's conversational context.
//! Rebuild the bounded set of active speakers from confirmed reply links in
//! the workbench. This survives restarts and never treats a draft as a reply.
use super::text;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy)]
pub(super) enum Source {
    Live { adjacent: bool },
    Recorded,
    Simulated,
}

fn number(cfg: &Value, key: &str, default: u64) -> u64 {
    cfg[key].as_u64().unwrap_or(default)
}

struct Turn<'a> {
    question: &'a Value,
    echo: Option<&'a Value>,
    index: usize,
}

impl Turn<'_> {
    fn manual_quote(&self) -> bool {
        self.echo.is_some_and(|row| {
            row["lane"] == "manual"
                && row["reply_to"].is_i64()
                && row["reply_to"] == self.question["id"]
        })
    }

    fn age(&self) -> u64 {
        number(self.echo.unwrap_or(self.question), "age_seconds", u64::MAX)
    }
    fn ttl(&self, cfg: &Value) -> u64 {
        let q = self.question;
        let follow = number(cfg, "followup_seconds", 120);
        // A room aside does not turn its speaker into a personal thread.
        if follow == 0
            || q["topic_join"] == true
            || q["isolated_sender"] == true
            || q["addressee"] == "other"
            || (!self.manual_quote()
                && (q["room_limited"] == true
                    || q["decision"] == "ignore"
                    || matches!(text(q, "session_state"), "closed" | "interrupted")
                    || matches!(
                        text(q, "delivery"),
                        "uncertain" | "failed" | "cancelled" | "draft"
                    )))
        {
            return 0;
        }
        let session = cfg["session_enabled"] != false;
        let pending = q["session_state"] == "pending"
            || q["help_request"] == true
            || q["id"].is_null()
                && q["delivery"].is_null()
                && q["decision"].is_null()
                && (text(q, "text").contains(['@', '＠'])
                    || crate::conversation::public_invitation(text(q, "text")));
        if self.echo.is_none() && (!session || !pending) {
            return 0;
        }
        let seconds = if session && cfg["task_enabled"] != false && !text(q, "task_goal").is_empty()
        {
            number(cfg, "task_seconds", 600)
        } else if self.echo.is_none() {
            number(cfg, "pending_seconds", 300)
        } else if session && cfg["cross_topic"] != false {
            follow.max(number(cfg, "session_seconds", 180))
        } else {
            follow
        };
        if cfg["time_decay"] != false {
            seconds.min(number(cfg, "decay_reset_seconds", 1800).saturating_sub(1))
        } else {
            seconds
        }
    }
}

fn turns(rows: &[Value], source: Source) -> Vec<Turn<'_>> {
    let ids: HashMap<_, _> = rows
        .iter()
        .enumerate()
        .filter(|(_, r)| r["is_self_message"] == false)
        .filter_map(|(i, r)| Some((r["id"].as_i64()?, i)))
        .collect();
    let mut echoes = HashMap::new();
    for (i, row) in rows.iter().enumerate().skip(1) {
        if row["is_self_message"] != true || text(row, "text").is_empty() {
            continue;
        }
        if row["lane"] == "manual" && !row["reply_to"].is_i64() {
            continue;
        }
        let q = if matches!(source, Source::Simulated) {
            i - 1
        } else if let Some(id) = row["reply_to"].as_i64() {
            let Some(&index) = ids.get(&id) else { continue };
            index
        } else if matches!(source, Source::Live { adjacent: true }) && i + 1 == rows.len() {
            // Pre-upgrade receipts have no link. Only reuse the most recent
            // one, after validating both sides against the live transcript.
            i - 1
        } else {
            continue;
        };
        if q >= i
            || rows[q]["is_self_message"] != false
            || rows[q]["age_seconds"].as_u64() < row["age_seconds"].as_u64()
        {
            continue;
        }
        let manual =
            row["lane"] == "manual" && row["reply_to"].is_i64() && row["reply_to"] == rows[q]["id"];
        if !matches!(source, Source::Simulated)
            && !manual
            && (rows[q]["delivery"] != "confirmed"
                || rows[q]["decision"] != "reply"
                || row["lane"] != rows[q]["lane"]
                || !matches!(text(row, "lane"), "direct" | "passive" | "active"))
        {
            continue;
        }
        echoes.insert(q, (i, row));
    }
    let mut events = rows
        .iter()
        .enumerate()
        .filter(|(_, r)| r["is_self_message"] == false && !text(r, "sender").is_empty())
        .map(|(i, question)| {
            let echo = echoes.get(&i);
            Turn {
                question,
                echo: echo.map(|e| e.1),
                index: echo.map_or(i, |e| e.0),
            }
        })
        .collect::<Vec<_>>();
    events.sort_by_key(|e| e.index);
    events
}

// Expiry and eviction are replayed in chronological order. Closing a newer
// conversation cannot resurrect an older one which already lost its slot.
struct Slot<'a> {
    name: &'a str,
    age: u64,
    ttl: u64,
    history: Vec<Value>,
}

fn select(cfg: &Value, input: &mut Value, rows: &[Value], source: Source) {
    let sender = text(input, "sender");
    let limit = number(cfg, "parallel_limit", 3).clamp(1, 12) as usize;
    let mut live: Vec<Slot<'_>> = vec![];
    let mut last_sender = "";
    let mut last_index = None;
    for event in turns(rows, source) {
        let name = text(event.question, "sender");
        let age = event.age();
        let ttl = event.ttl(cfg);
        last_sender = name;
        if name == sender {
            last_index = Some(event.index);
        }
        // An explicit reply can arrive much later than the two lines
        // forming the question. Retain only that speaker's immediately
        // preceding, then-pending request. Age every other thread normally.
        let asked = number(event.question, "age_seconds", age);
        let quoted =
            event.manual_quote() || matches!(source, Source::Simulated) && event.echo.is_some();
        live.retain_mut(|s| {
            if s.age >= age && s.age - age <= s.ttl {
                return true;
            }
            if quoted
                && s.name == name
                && s.age >= asked
                && s.age - asked <= s.ttl.min(120)
                && s.history.last().is_some_and(|r| {
                    r["is_self_message"] == false
                        && (r["help_request"] == true
                            || r["session_state"] == "pending"
                            || crate::conversation::public_invitation(text(r, "text")))
                })
            {
                s.history.drain(..s.history.len() - 1);
                return true;
            }
            false
        });
        let old = live
            .iter()
            .position(|s| s.name == name)
            .map(|n| live.remove(n));
        if ttl == 0 || age == u64::MAX {
            continue;
        }
        let mut history = old.map_or_else(Vec::new, |s| s.history);
        let mut question = event.question.clone();
        if event.manual_quote() {
            // An explicit, confirmed native quotation can supersede a silent
            // verdict on that exact row. It does not grant direct priority.
            question["decision"] = json!("reply");
            question["delivery"] = json!("confirmed");
            question["addressee"] = json!("assistant");
            question["lane"] = json!("manual");
            question["session_state"] = json!("engaged");
            question["topic"] = json!("unclear");
        }
        if question["topic"] == "new" {
            history.clear();
        }
        history.push(question);
        if let Some(answer) = event.echo {
            history.push(answer.clone());
        }
        live.push(Slot {
            name,
            age,
            ttl,
            history,
        });
        if live.len() > limit {
            live.remove(0);
        }
    }
    live.retain(|s| s.age <= s.ttl);
    let count = live.len();
    let another_active = live.iter().any(|s| s.name != sender);
    let interleaved = last_index.is_some() && last_sender != sender;
    let intact = match source {
        Source::Live { adjacent } => adjacent || interleaved || another_active,
        _ => true,
    };
    // A newly posted photo may scroll the previous question offscreen.
    // A confirmed link to this member can establish the pacing lane, but
    // cannot restore old context or authorise using any earlier picture.
    let answered_here = matches!(source, Source::Live { adjacent: false })
        && count == 1
        && !another_active
        && !interleaved
        && cfg["sender_ambiguous"] != true
        && cfg["continuity_guard"] != false
        && live.first().is_some_and(|s| {
            s.age
                <= number(cfg, "followup_seconds", 120).min(number(cfg, "continuity_seconds", 120))
                && s.history.last().is_some_and(|echo| {
                    echo["is_self_message"] == true
                        && echo["reply_to"].is_i64()
                        && rows.last() == Some(echo)
                })
        });
    let selected = live
        .into_iter()
        .find(|s| s.name == sender && intact && cfg["sender_ambiguous"] != true);
    let interrupted = !rows.is_empty() && selected.is_none();
    let needs_quote = interleaved && selected.is_some()
        || another_active
            && (last_sender != sender || matches!(source, Source::Live { adjacent: false }));
    input["parallel_count"] = json!(count);
    input["recent_confirmed_peer"] = json!(answered_here);
    input["single_speaker_thread"] = json!(count == 1 && !another_active);
    input["parallel_limit"] = json!(limit);
    input["parallel_full"] = json!(selected.is_none() && count >= limit);
    input["interleaved"] = json!(needs_quote);
    input["interrupted"] = json!(interrupted);
    input["recent"] = json!(selected.map(|s| s.history).unwrap_or_default());
}

fn atmosphere(cfg: &Value, input: &mut Value, rows: &[Value]) {
    let window = number(cfg, "atmosphere_window_seconds", 120);
    let mut own = 0;
    let mut messages = 0;
    let mut speakers = HashSet::new();
    let mut alternating = 0;
    let mut previous = "";
    let current = json!({"sender":input["sender"],"is_self_message":false,"age_seconds":0,
        "part_count":input["parts"].as_array().map_or(1,Vec::len)});
    for r in rows.iter().chain([&current]) {
        if number(r, "age_seconds", u64::MAX) > window {
            continue;
        }
        if r["is_self_message"] == true {
            own += 1;
            messages += 1;
            previous = "";
            alternating = 0;
        } else {
            let sender = text(r, "sender");
            if sender.is_empty() {
                continue;
            }
            messages += number(r, "part_count", 1).clamp(1, 12);
            speakers.insert(sender);
            if previous != sender {
                alternating += 1;
                previous = sender;
            }
        }
    }
    let participation = 100 * own / messages.max(1);
    let mode = if cfg["atmosphere_enabled"] == false {
        "off"
    } else if speakers.len() == 2 && alternating >= 4 {
        "pair"
    } else if messages >= number(cfg, "busy_messages", 12) {
        "busy"
    } else if messages < 3 {
        "quiet"
    } else {
        "normal"
    };
    input["atmosphere"] = json!(mode);
    input["atmosphere_messages"] = json!(messages);
    input["atmosphere_speakers"] = json!(speakers.len());
    input["participation_pct"] = json!(participation);
}

pub(super) fn prepare(cfg: &mut Value, input: &mut Value, rows: &[Value], source: Source) {
    let mut names = cfg["other_names"].as_array().cloned().unwrap_or_default();
    for r in rows {
        // Keep only the names required to recognize "Bob, ..." locally.
        // The writer and the semantic router only get the selected thread.
        if r["is_self_message"] == false
            && r["sender"] != input["sender"]
            && !text(r, "sender").is_empty()
            && !names.contains(&r["sender"])
        {
            names.push(r["sender"].clone());
        }
    }
    cfg["other_names"] = json!(names);
    atmosphere(cfg, input, rows);
    crate::conversation::signals(cfg, input, rows);
    select(cfg, input, rows, source);
}

pub(super) const METRICS: &[&str] = &[
    "parallel_count",
    "parallel_limit",
    "atmosphere",
    "atmosphere_messages",
    "atmosphere_speakers",
    "participation_pct",
];

/// Final gate, after semantic routing. The model cannot waive a group limit
/// or promote a public question to a direct mention.
pub(super) fn apply(cfg: &Value, input: &Value, out: &mut Value) {
    for &key in METRICS {
        out[key] = input[key].clone();
    }
    let isolated = cfg["sender_ambiguous"] == true;
    out["isolated_sender"] = json!(isolated);
    out["require_quote"] = json!(isolated || input["interleaved"] == true);
    let active = out["lane"] == "active";
    let direct = out["self_mention"] == true && out["lane"] == "direct";
    let mode = text(input, "atmosphere");
    let share = mode != "off"
        && number(input, "atmosphere_messages", 0) >= 4
        && number(input, "participation_pct", 0) >= number(cfg, "participation_pct", 25);
    let public = out["help_request"] == true
        || (out["addressee"] == "group"
            && crate::conversation::public_invitation(text(input, "text")));
    let (block, reason) = if direct {
        (false, "明确 @ 本人优先，不受群聊氛围和参与比例限制")
    } else if isolated {
        (true, "本群存在同名成员，仅回应能引用原文的明确 @")
    } else if !active {
        (false, "回应正在交流的成员，沿用被动回复限制")
    } else if input["parallel_full"] == true {
        (true, "本群并行对话已满，暂不向新成员主动接话")
    } else if share {
        (true, "近期发言占比达到本群上限，暂不主动接话")
    } else if mode == "pair" && out["topic_join"] == true && cfg["topic_pair_enabled"] != false {
        (false, "双人聊天只参与适合公开交流的话题")
    } else if mode == "pair" && !public {
        (true, "两位群友正在交谈，暂不插话")
    } else if mode == "busy" && !public {
        (true, "本群正在热聊，给群友留出交流空间")
    } else if mode == "off" {
        (false, "本群未开启氛围判断")
    } else if matches!(mode, "busy" | "pair") {
        (false, "面向全群的消息，按本群接话规则判断")
    } else if mode == "quiet" {
        (false, "群里比较安静，可自然回应公开邀请")
    } else {
        (false, "群聊节奏正常，按本群接话规则判断")
    };
    out["atmosphere_reason"] = json!(reason);
    if block && out["decision"] == "reply" {
        out["room_limited"] = json!(true);
        out["limited"] = json!(true);
        out["decision"] = json!("silent");
        out["reason"] = json!(reason);
        out["session_state"] = json!("idle");
        out["session_reason"] = json!("本轮未开启新的对话");
        if let Some(fields) = out.as_object_mut() {
            fields.remove("session_ttl");
            fields.remove("session_expires_at");
        }
    }
}

#[cfg(test)]
mod tests;
