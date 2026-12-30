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
        && [
            "这是啥东西",
            "这是啥",
            "这啥",
            "这是什么",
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
        ]
        .iter()
        .any(|word| body.contains(word))
}
pub(super) fn preceding(
    rule: &Rule,
    slot: &Chat,
    rows: &[Value],
    added: usize,
    now: Instant,
) -> bool {
    if rule.policy["image_capture"] != true || !Options::enabled(rule) {
        return false;
    }
    let first = rows.len().saturating_sub(added);
    let recent = slot
        .image_at
        .is_some_and(|at| now.saturating_duration_since(at) <= interval(rule));
    rows[first.saturating_sub(usize::from(recent))..]
        .iter()
        .any(image)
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
        has_image: false,
    });
    let in_time = pending.batch.age(now) <= interval(rule);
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
    pending.has_image = Options::enabled(rule) && in_time && rule.policy["image_capture"] == true;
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

fn context(rule: &Rule, frame: &Value, turn: &Turn) -> Option<Value> {
    let rows = frame["messages"].as_array()?;
    let before = turn.anchor.checked_sub(1);
    let after = turn.anchor + turn.newest["parts"].as_array()?.len();
    let mut candidates = [(before, "before"), (Some(after), "after")]
        .into_iter()
        .filter_map(|(i, pos)| Some((i?, pos)))
        .filter(|(i, _)| rows.get(*i).is_some_and(image));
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

pub(super) fn annotate(rule: &Rule, frame: &Value, turns: &mut [Turn], has_image: bool) {
    for turn in turns {
        let mut detail = "已复核文字与发言人";
        if has_image {
            if let Some(value) = context(rule, frame, turn) {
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
