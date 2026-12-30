//! Pictures can follow a question before the next Qt poll. Keep the raw
//! snapshot immutable. Author evidence belongs to a particular text row,
//! never to a range inferred from the most recent image sender.
use super::*;

pub(super) fn image(row: &Value) -> bool {
    row["kind"] == "image" || row["image_candidate"] == true
}
pub(super) fn interval(rule: &Rule) -> Duration {
    Duration::from_millis(
        rule.policy["image_merge_ms"]
            .as_u64()
            .unwrap_or(3500)
            .clamp(500, 10000),
    )
}
pub(super) fn expects_image(rule: &Rule, body: &str) -> bool {
    Options::enabled(rule)
        && rule.policy["image_capture"] == true
        && !crate::photos::previous_reference(body)
        && [
            "这是啥",
            "这啥",
            "这是什么",
            "这个是什么",
            "这个是啥",
            "这是个什么",
            "这是个啥",
            "哪种",
            "看看这个",
            "看一下这个",
            "这张",
            "图片",
            "看图",
            "识图",
            "照片",
            "这只",
            "图里",
            "图中",
            "什么动物",
            "啥动物",
            "什么品种",
            "图上",
            "这图",
            "下图",
            "截图",
            "发张图",
            "发个图",
            "看这个图",
        ]
        .iter()
        .any(|word| body.contains(word))
}
/// The merger has already bound this one photo to a single sender. A
/// caption, a bare image or a third-party mention is not a request.
pub(crate) fn photo_question(rule: &Rule, row: &Value) -> bool {
    let image = &row["image_context"];
    let body = text(row, "text");
    if rule.policy["image_capture"] != true
        || rule.policy["image_analyze"] != true
        || image["blocked"] == true
        || text(image, "uid").is_empty()
        || text(row, "sender").is_empty()
        || image["sender"] != row["sender"]
        || row["own"] == true
        || !row["quoted_target"].is_null()
    {
        return false;
    }
    rule.policy["image_casual"] != false && asks_about_picture(body)
}
pub(crate) fn asks_about_picture(body: &str) -> bool {
    let contains = |words: &[&str]| words.iter().any(|word| body.contains(word));
    contains(&[
        "这是啥",
        "这是个啥",
        "这个是啥",
        "这啥",
        "这是什么",
        "这是什么东西",
        "这是个什么",
        "这个是什么",
        "这是谁",
        "看一下这个",
        "看看这个",
        "看看这",
        "帮我看看",
        "帮我看下",
        "帮忙看看",
        "看这张",
        "识别一下",
        "读图",
        "看图",
        "认得吗",
        "什么字",
        "猜猜这是",
        "能看出",
        "看得出",
    ]) || (contains(&[
        "图",
        "这个",
        "这只",
        "这款",
        "这张",
        "这人",
        "这上面",
        "照片",
        "截图",
        "画面",
        "表情包",
        "上面写",
        "这东西",
    ]) && contains(&[
        "什么",
        "啥",
        "认得",
        "识别",
        "谁",
        "哪",
        "几",
        "多少",
        "看看",
        "怎么样",
        "写的",
        "?",
        "？",
        "意思",
        "咋",
        "怎么",
        "如何",
    ]))
}

pub(crate) fn image_question_wait(rule: &Rule, body: &str) -> Option<Duration> {
    (expects_image(rule, body) && crate::conversation::bound_mention(body, &rule.self_name)).then(
        || {
            Duration::from_millis(
                rule.policy["image_question_wait_ms"]
                    .as_u64()
                    .unwrap_or(12000)
                    .clamp(1000, 30000),
            )
        },
    )
}

// Offset from the current tail keeps the identity of each new picture
// when older rows scroll out of the window. Never admit a pre-existing
// picture merely because it sits immediately above the new question.
#[derive(Default, Clone)]
pub(super) struct Images {
    window: Option<u64>,
    offsets: Vec<usize>,
}
impl Images {
    pub(super) fn is_empty(&self) -> bool {
        self.offsets.is_empty()
    }
    pub(super) fn advance(&mut self, frame: &Value, added: usize) {
        let window = frame["window_id"].as_u64();
        if self.window != window {
            self.offsets.clear();
        }
        self.window = window;
        self.offsets.retain_mut(|back| {
            *back += added;
            *back < 24
        });
    }
    pub(super) fn record(&mut self, frame: &Value, count: usize) {
        let Some(rows) = frame["messages"].as_array() else {
            return;
        };
        self.window = frame["window_id"].as_u64();
        for (back, row) in rows.iter().rev().take(count.min(24)).enumerate() {
            if image(row) && row["own"] != true && !self.offsets.contains(&back) {
                self.offsets.push(back);
            }
        }
    }
    fn permits(&self, frame: &Value, index: usize) -> bool {
        self.window.is_some()
            && self.window == frame["window_id"].as_u64()
            && frame["messages"]
                .as_array()
                .and_then(|rows| rows.len().checked_sub(index + 1))
                .is_some_and(|back| self.offsets.contains(&back))
    }
}

pub(super) fn matches_image(frame: &Value, hint: &Hint) -> bool {
    tail(frame).is_some_and(|row| {
        row["kind"] == "image"
            && row["own"] != true
            && row["sender"] == hint.sender
            && row["text"] == hint.body
            && row["quoted_target"].is_null()
    })
}

// Preview-first, quote-card and independent evidence can fill a missing
// author only in the newly appended interval. Repeated bodies, conflicting
// names and quoted text stay unresolved.
pub(super) fn corroborate(
    rule: &Rule,
    frame: &Value,
    rows: &[Value],
    added: usize,
    slot: &Chat,
) -> Option<Vec<Value>> {
    if rows.len() < 2 || added < 2 || !Options::enabled(rule) {
        return None;
    }
    let mut copy = rows.to_vec();
    let start = rows.len().saturating_sub(added.min(24));
    let last = rows.len() - 1;
    let mut next = 0;
    for i in start..last {
        let row = &rows[i];
        let body = text(row, "text");
        if body.is_empty()
            || row["kind"] != "text"
            || image(row)
            || row["own"] == true
            || !text(row, "sender").is_empty()
            || !row["quoted_target"].is_null()
            || rows.iter().filter(|r| r["text"] == body).count() != 1
        {
            continue;
        }
        let mut previews = slot
            .ahead
            .iter()
            .enumerate()
            .skip(next)
            .filter(|(_, (p, _))| p.body == body);
        let preview = previews
            .next()
            .filter(|_| previews.next().is_none())
            .map(|(idx, (h, _))| {
                next = idx + 1;
                h.sender.clone()
            });
        let author = frame["verified_authors"]
            .get(i.to_string())
            .and_then(Value::as_str)
            .filter(|v| !v.is_empty());
        if author.is_some_and(|name| preview.as_ref().is_some_and(|p| p != name)) {
            continue;
        }
        let name = author.map(str::to_owned).or(preview).or_else(|| {
            if i + 1 == last && image(&rows[last]) {
                crate::feed::recent_author(rule, body)
            } else {
                None
            }
        });
        if let Some(name) = name {
            copy[i]["sender"] = json!(name);
        }
    }
    Some(copy)
}

pub(super) fn observe(slot: &mut Chat, rule: &Rule, frame: &Value, now: Instant) {
    slot.intervals.boundary();
    if !slot.active || slot.image_added == 0 {
        return;
    }
    let Some((who, _)) = &slot.image else { return };
    let Some(row) = tail(frame) else { return };
    let hint = Hint {
        sender: who.clone(),
        body: text(row, "text").into(),
    };
    if !matches_image(frame, &hint) {
        slot.status = "等待核对图片消息";
        return;
    }
    let added = std::mem::take(&mut slot.image_added);
    let rows = frame["messages"].as_array().unwrap();
    let enriched = corroborate(rule, frame, rows, added, slot);
    slot.ahead.clear();
    let mut pending = slot.pending.take().unwrap_or_else(|| Pending {
        hint: hint.clone(),
        batch: Batch::new(rule, now),
        members: None,
        image_tail: true,
        live: true,
        images: Images::default(),
    });
    let wait = image_question_wait(rule, &pending.hint.body).unwrap_or_else(|| interval(rule));
    let in_time = pending.batch.age(now) <= wait;
    pending.images.advance(frame, added);
    if Options::enabled(rule) && (in_time || added > 1) && rule.policy["image_capture"] == true {
        pending.images.record(frame, added);
    }
    let members = frame["members"].as_u64();
    if pending.members.is_some() && pending.members != members {
        return;
    }
    if !pending
        .batch
        .observe_image(rule, enriched.as_deref().unwrap_or(rows), added, now)
    {
        if added > 1 {
            crate::trace::emit(
                &rule.chat,
                "",
                "merge",
                "skip",
                "图片前的文字未能核实发言人，未归给图片作者",
                0,
            );
        }
        return;
    }
    if added > 1 {
        crate::trace::emit(&rule.chat, who, "receive", "ok", "已分别核实图文消息", 0);
    }
    pending.image_tail = true;
    pending.hint = hint;
    pending.members = members;
    slot.pending = Some(pending);
    slot.status = "等待核对图文消息";
    crate::trace::emit(
        &rule.chat,
        who,
        "merge",
        "wait",
        "保留已核实文字并等待原图",
        0,
    );
}

fn context(rule: &Rule, frame: &Value, turn: &Turn, images: &Images) -> Option<Value> {
    let rows = frame["messages"].as_array()?;
    let before = turn.anchor.checked_sub(1);
    let after = turn.anchor + turn.newest["parts"].as_array()?.len();
    let mut candidates = [(before, "before"), (Some(after), "after")]
        .into_iter()
        .filter_map(|(i, pos)| Some((i?, pos)))
        .filter(|(i, _)| images.permits(frame, *i) && rows.get(*i).is_some_and(image));
    let (index, position) = candidates.next()?;
    // A question between two pictures has no unambiguous target.
    if candidates.next().is_some() {
        return Some(json!({"blocked":true}));
    }
    let row = &rows[index];
    let sender = text(&turn.newest, "sender");
    let witness = crate::photos::image_witness(frame, index);
    let name = text(row, "sender");
    if row["own"] == true
        || !row["quoted_target"].is_null()
        || sender.is_empty()
        || (!name.is_empty() && name != sender)
        || (name.is_empty() && witness.as_deref() != Some(sender))
        || (row["kind"] != "image" && witness.as_deref() != Some(sender))
        || (witness.is_none() && !recent_clock(text(row, "time")))
        || crate::scope::ambiguous_for_merge(&rule.chat, sender)
    {
        return Some(json!({"blocked":true}));
    }
    let uid = crate::recovery::image_uid(frame, index)?;
    Some(
        json!({"index":index,"position":position,"uid":uid,"clock":text(row,"time"),
        "sender":sender,"pending":crate::photos::capture_pending(&rule.chat,sender)}),
    )
}

/// Re-check a delayed upload against the exact question. The original window
/// and elapsed-time guards are owned by the dispatcher's delivery lease.
pub(crate) fn verified_late_image(rule: &Rule, frame: &Value, turn: &Turn) -> Option<Value> {
    if !usable(frame)
        || frame["active"] != rule.chat
        || rule.mode == "off"
        || rule.policy["image_capture"] != true
    {
        return None;
    }
    let rows = frame["messages"].as_array()?;
    let parts = turn.newest["parts"]
        .as_array()
        .filter(|parts| !parts.is_empty())?;
    let first = rows.len().checked_sub(parts.len() + 1)?;
    let sender = text(&turn.newest, "sender");
    let question = parts.last()?.as_str()?;
    if sender.is_empty() || rows.iter().filter(|m| m["text"] == question).count() != 1 {
        return None;
    }
    if rows[first..]
        .iter()
        .zip(parts)
        .enumerate()
        .any(|(i, (r, p))| {
            r["kind"] != "text"
                || r["own"] == true
                || r["text"] != *p
                || (!text(r, "sender").is_empty() && r["sender"] != sender)
                || frame["verified_authors"]
                    .get((first + i).to_string())
                    .is_some_and(|name| name != sender)
        })
    {
        return None;
    }
    let mut images = Images::default();
    images.record(frame, 1);
    let adjusted = Turn {
        newest: turn.newest.clone(),
        transcript: vec![],
        anchor: first,
    };
    context(rule, frame, &adjusted, &images)
        .filter(|v| v["blocked"] != true && v["position"] == "after" && v["sender"] == sender)
}

pub(super) fn annotate(rule: &Rule, frame: &Value, turns: &mut [Turn], images: &Images) {
    for turn in turns {
        let mut detail = "已复核文字与发言人";
        if !images.is_empty() {
            if let Some(value) = context(rule, frame, turn, images) {
                detail = if value["blocked"] == true {
                    "图文归属不明确，保留原文字引用"
                } else {
                    "已合并同一位群友的相邻图文"
                };
                turn.newest["image_context"] = value;
                turn.newest["interleaved_batch"] = json!(true);
            }
        }
        crate::trace::emit(
            &rule.chat,
            text(&turn.newest, "sender"),
            "merge",
            "ok",
            detail,
            turn.newest["merge_wait_ms"].as_u64().unwrap_or(0),
        );
    }
}

#[cfg(test)]
mod question_tests {
    use super::*;
    #[test]
    fn paired_image_needs_both_request_and_concordant_author() {
        let mut r = Rule {
            policy: json!({"image_capture":true,"image_analyze":true}),
            ..Default::default()
        };
        let mut v = json!({"sender":"Alice","text":"看看这是啥","image_context":{"sender":"Alice","uid":"rc_example"}});
        assert!(photo_question(&r, &v));
        for body in [
            "今晚吃什么？",
            "什么时间开会",
            "图片发完啦",
            "看看天气",
            "？",
        ] {
            v["text"] = json!(body);
            assert!(!photo_question(&r, &v), "{body}");
        }
        v["text"] = json!("这张上面写的啥");
        assert!(photo_question(&r, &v));
        v["sender"] = json!("Bob");
        assert!(!photo_question(&r, &v));
        v["sender"] = json!("Alice");
        r.policy["image_casual"] = json!(false);
        assert!(!photo_question(&r, &v));
    }
}
