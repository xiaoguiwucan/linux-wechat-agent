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
        && (crate::conversation::picture_prompt(body)
            || [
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
            .any(|word| body.contains(word)))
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
    if crate::conversation::picture_prompt(body) {
        return true;
    }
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

pub(super) fn question_lookback(rule: &Rule, body: &str) -> Duration {
    if !asks_about_picture(body)
        || crate::photos::previous_reference(body)
        || rule.policy["image_analyze"] == false
    {
        return Duration::ZERO;
    }
    Duration::from_secs(
        rule.policy["image_late_seconds"]
            .as_u64()
            .unwrap_or(30)
            .clamp(5, 120),
    )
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
    pub(super) single_uid: Option<String>,
}
impl Images {
    pub(super) fn is_empty(&self) -> bool {
        self.offsets.is_empty()
    }
    pub(super) fn advance(&mut self, frame: &Value, added: usize) {
        let window = frame["window_id"].as_u64();
        if self.window != window || added != 0 {
            // A subsequent message always gets normal merge precedence.
            self.single_uid = None;
        }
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
            if image(row)
                && row["own"] != true
                && !quoted_photo(row)
                && !self.offsets.contains(&back)
            {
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

// The desktop attests these rows separately. A quoted image is a boundary,
// never a candidate upload, question, mention or source of a text author.
pub(crate) fn quoted_photo(row: &Value) -> bool {
    let sha = text(row, "quoted_image_sha");
    row["kind"] == "image"
        && row["image_candidate"] == true
        && row["text"] == "[图片]"
        && !text(row, "quoted_target").trim().is_empty()
        && !text(row, "quote_text").trim().is_empty()
        && sha.len() == 64
        && sha.bytes().all(|b| b.is_ascii_hexdigit())
}

// Retain the previous live text's speaker. Only its Batch proof reaches
// resolution. The private confirmation key pins both rows across redraws.
fn quoted_boundary(frame: &Value, speaker: &str) -> Option<Hint> {
    let rows = frame["messages"].as_array()?;
    let [.., prior, photo] = rows.as_slice() else {
        return None;
    };
    let body = text(prior, "text");
    if !quoted_photo(photo)
        || photo["own"] == true
        || text(photo, "sender").is_empty()
        || speaker.is_empty()
        || body.is_empty()
        || prior["kind"] != "text"
        || prior["own"] == true
        || !prior["quoted_target"].is_null()
        || !prior["quote_text"].is_null()
        || (!text(prior, "sender").is_empty() && prior["sender"] != speaker)
        || frame["verified_authors"]
            .get((rows.len() - 2).to_string())
            .is_some_and(|s| s != speaker)
        || frame["verified_authors"]
            .get((rows.len() - 1).to_string())
            .is_some_and(|s| *s != photo["sender"])
        || rows
            .iter()
            .filter(|m| m["kind"] == "text" && m["text"] == body)
            .count()
            != 1
    {
        return None;
    }
    let key = crate::store::hash(
        &json!([
            frame["window_id"],
            frame["active"],
            frame["members"],
            speaker,
            body,
            prior["quoted_target"],
            prior["quote_text"],
            photo["sender"],
            photo["quoted_target"],
            photo["quote_text"],
            photo["quoted_image_sha"]
        ])
        .to_string(),
    );
    Some(Hint {
        sender: speaker.to_owned(),
        body: format!("quoted-image/{key}"),
    })
}

pub(super) fn matches_image(frame: &Value, hint: &Hint) -> bool {
    tail(frame).is_some_and(|row| {
        if !row["quoted_target"].is_null() {
            return quoted_boundary(frame, &hint.sender).as_ref() == Some(hint);
        }
        row["kind"] == "image"
            && row["own"] != true
            && row["sender"] == hint.sender
            && row["text"] == hint.body
            && row["quote_text"].is_null()
            && row["quoted_image_sha"].is_null()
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

fn single_id(rule: &Rule, frame: &Value) -> Option<String> {
    let rows = frame["messages"].as_array()?;
    let row = rows.last()?;
    let i = rows.len() - 1;
    let sender = text(row, "sender");
    if rule.mode != "auto"
        || rule.strategy != "persona"
        || !matches!(text(&rule.policy, "topic_mode"), "auto" | "observe")
        || rule.policy["topic_image_enabled"] == false
        || rule.policy["image_capture"] != true
        // Older groups inherit analysis from the global vision settings.
        // The policy layer rechecks the merged value before any model call.
        || rule.policy["image_analyze"] == false
        || rule.policy["quote_mode"] == "off"
        || rule.policy["natural_chat"] == false
        || rule.policy["semantic"] == false
        || rule.policy["atmosphere_enabled"] == false
        || !usable(frame)
        || frame["active"] != rule.chat
        || frame["desktop_read_only"] == true
        || row["kind"] != "image"
        || row["image_candidate"] != true
        || !matches!(text(row, "text"), "[图片]" | "[Image]")
        || row["own"] == true
        || !row["quoted_target"].is_null()
        || !row["quote_text"].is_null()
        || !row["quoted_image_sha"].is_null()
        || !recent_clock(text(row, "time"))
        || matches!(sender, "" | "我" | "自己" | "Me" | "You")
        || sender.eq_ignore_ascii_case(&rule.self_name)
        || crate::scope::ambiguous_for_merge(&rule.chat, sender)
        || frame["verified_authors"]
            .get(i.to_string())
            .is_some_and(|who| who != sender)
        || crate::photos::image_witness(frame, i).is_some_and(|who| who != sender)
        || i > 0 && image(&rows[i - 1])
    {
        return None;
    }
    crate::recovery::image_uid(frame, i)
}

pub(super) fn single_turn(
    pending: &Pending,
    rule: &Rule,
    frame: &Value,
    now: Instant,
    rate: usize,
) -> Option<Turn> {
    let uid = pending.images.single_uid.as_ref()?;
    let elapsed = pending.batch.age(now);
    if !pending.image_tail
        || !pending.live
        || pending.batch.priority()
        || pending.batch.observed_rows() != 1
        || elapsed < interval(rule)
        || pending.images.window != frame["window_id"].as_u64()
        || pending.members != frame["members"].as_u64()
        || !matches_image(frame, &pending.hint)
        || single_id(rule, frame).as_ref() != Some(uid)
    {
        return None;
    }
    let mut transcript = frame["messages"].as_array()?.clone();
    let anchor = transcript.len().checked_sub(1)?;
    let row = transcript.last_mut()?;
    let sender = &pending.hint.sender;
    row["parts"] = json!([row["text"]]);
    row["standalone_image"] = json!(true);
    row["interleaved_batch"] = json!(true);
    row["merge_wait_ms"] = json!(elapsed.as_millis() as u64);
    row["recent_per_minute"] = json!(rate);
    row["merge_reason"] = json!("图文合并等待结束，仅判断这一张新图");
    row["image_context"] = json!({"index":anchor,"position":"single","single":true,"uid":uid,
        "clock":row["time"],"sender":sender,"verified":true,
        "pending":crate::photos::capture_pending(&rule.chat,sender)});
    Some(Turn {
        newest: row.clone(),
        transcript,
        anchor,
    })
}

pub(super) fn observe(
    slot: &mut Chat,
    rule: &Rule,
    frame: &Value,
    now: Instant,
    appended_one: bool,
) {
    slot.intervals.boundary();
    if !slot.active || slot.image_added == 0 {
        return;
    }
    let Some((who, _)) = &slot.image else { return };
    let Some(row) = tail(frame) else { return };
    let quoted = quoted_photo(row);
    let hint = if quoted {
        let Some(p) = slot.pending.as_ref() else {
            return;
        };
        let Some(rows) = frame["messages"].as_array() else {
            return;
        };
        if !p.live
            || p.image_tail
            || !p.images.is_empty()
            || slot.image_added != 1
            || frame["active"] != rule.chat
            || !usable(frame)
            || p.members.is_none()
            || p.members != frame["members"].as_u64()
            || row["sender"] != *who
            || rows.len() < 2
            || rows[rows.len() - 2]["text"] != p.hint.body
        {
            return;
        }
        let Some(key) = quoted_boundary(frame, &p.hint.sender) else {
            return;
        };
        key
    } else {
        Hint {
            sender: who.clone(),
            body: text(row, "text").into(),
        }
    };
    if !quoted && !matches_image(frame, &hint) {
        slot.status = "等待核对图片消息";
        return;
    }
    let added = std::mem::take(&mut slot.image_added);
    let standalone = appended_one && added == 1 && slot.pending.is_none() && slot.ahead.is_empty();
    let rows = frame["messages"].as_array().unwrap();
    let enriched = corroborate(rule, frame, rows, added, slot);
    slot.ahead.clear();
    let mut pending = slot.pending.take().unwrap_or_else(|| Pending {
        hint: hint.clone(),
        batch: Batch::new(rule, now),
        members: None,
        image_tail: true,
        live: true,
        needs_clock: false,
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
        if standalone && !quoted {
            if let Some(uid) = single_id(rule, frame) {
                pending.images.record(frame, 1);
                pending.images.single_uid = Some(uid);
                pending.batch.wait_for_caption(interval(rule));
                pending.members = members;
                slot.status = "等待新图片的文字补充";
                slot.pending = Some(pending);
                return;
            }
        }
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
    if quoted {
        crate::trace::emit(
            &rule.chat,
            &pending.hint.sender,
            "merge",
            "ok",
            "后续图片引用了其他消息，仅保留已核实的文字",
            0,
        );
        slot.status = "已保留引用图片之前的文字";
        slot.pending = Some(pending);
        return;
    }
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
    let age = question_lookback(rule, text(&turn.newest, "text"));
    with_witness(rule, frame, turn, images, |frame, index| {
        if turn.anchor == index + 1 && age > Duration::ZERO {
            crate::photos::question_witness(frame, index, age)
        } else {
            crate::photos::image_witness(frame, index)
        }
    })
}

fn with_witness(
    rule: &Rule,
    frame: &Value,
    turn: &Turn,
    images: &Images,
    witness: impl FnOnce(&Value, usize) -> Option<String>,
) -> Option<Value> {
    let rows = frame["messages"].as_array()?;
    let before = turn.anchor.checked_sub(1);
    let after = turn.anchor + turn.newest["parts"].as_array()?.len();
    let mut candidates = [(before, "before"), (Some(after), "after")]
        .into_iter()
        .filter_map(|(i, pos)| Some((i?, pos)))
        .filter(|(i, _)| images.permits(frame, *i) && rows.get(*i).is_some_and(image));
    let (index, position) = candidates.next()?;
    // A question between two pictures, or beside a newly arrived album,
    // cannot identify which one was meant. Never pick the closest by guess.
    if candidates.next().is_some()
        || [index.checked_sub(1), Some(index + 1)]
            .into_iter()
            .flatten()
            .any(|i| images.permits(frame, i) && rows.get(i).is_some_and(image))
    {
        return Some(json!({"blocked":true}));
    }
    let row = &rows[index];
    let sender = text(&turn.newest, "sender");
    let witness = witness(frame, index);
    let name = text(row, "sender");
    if frame["active"] != rule.chat
        || row["own"] == true
        || turn.newest["own"] == true
        || !row["quoted_target"].is_null()
        || !turn.newest["quoted_target"].is_null()
        || sender.is_empty()
        || witness.as_deref().is_some_and(|w| w != sender)
        || (!name.is_empty() && name != sender)
        || frame["verified_authors"]
            .get(index.to_string())
            .is_some_and(|who| who != sender)
        || crate::scope::ambiguous_for_merge(&rule.chat, sender)
    {
        return Some(json!({"blocked":true}));
    }
    let uid = crate::recovery::image_uid(frame, index)?;
    if witness.is_none()
        && (name.is_empty() || row["kind"] != "image" || !recent_clock(text(row, "time")))
    {
        // This remains blocked. Only a fresh, uniquely identified row without
        // contrary authorship can be handed to the independent verifier.
        if rule.policy["image_capture"] == true
            && images.offsets.len() == 1
            && frame["window_id"].is_u64()
            && !matches!(sender, "我" | "自己" | "Me" | "You")
            && !sender.eq_ignore_ascii_case(&rule.self_name)
        {
            return Some(
                json!({"blocked":true,"recover_index":index,"position":position,
                "recover_uid":uid,"recover_window":frame["window_id"],"recover_rows":rows.len()}),
            );
        }
        return Some(json!({"blocked":true}));
    }
    Some(
        json!({"index":index,"position":position,"uid":uid,"clock":text(row,"time"),
        "sender":sender,"verified":true,"pending":crate::photos::capture_pending(&rule.chat,sender)}),
    )
}

fn attach(turn: &mut Turn, context: Value) {
    // The policy transcript already has the original text parts collapsed
    // into one turn. Keep the real quote anchor and desktop frame unchanged.
    if let Some(tail) = turn.transcript.last_mut() {
        tail["image_context"] = context.clone();
    }
    turn.newest["image_context"] = context;
    turn.newest["interleaved_batch"] = json!(true);
}

/// Consumption of a newly acquired author witness never searches for a
/// replacement. Even another upload from this same sender cannot be used.
pub(crate) fn rebind_photo(rule: &Rule, frame: &Value, turn: &mut Turn, index: usize) -> bool {
    rebind(rule, frame, turn, index, crate::photos::image_witness)
}

fn rebind(
    rule: &Rule,
    frame: &Value,
    turn: &mut Turn,
    index: usize,
    witness: impl FnOnce(&Value, usize) -> Option<String>,
) -> bool {
    let blocked = &turn.newest["image_context"];
    let Some(rows) = frame["messages"].as_array() else {
        return false;
    };
    let Some(parts) = turn.newest["parts"].as_array() else {
        return false;
    };
    let sender = text(&turn.newest, "sender");
    if blocked["blocked"] != true
        || blocked["recover_index"].as_u64() != Some(index as u64)
        || blocked["recover_window"] != frame["window_id"]
        || blocked["recover_rows"].as_u64() != Some(rows.len() as u64)
        || rule.policy["image_capture"] != true
        || rule.mode == "off"
        || index >= rows.len()
        || parts.is_empty()
        || turn.anchor.saturating_add(parts.len()) > rows.len()
        || rows[turn.anchor..].iter().zip(parts).any(|(row, part)| {
            row["kind"] != "text"
                || row["own"] == true
                || row["text"] != *part
                || !row["quoted_target"].is_null()
                || (!text(row, "sender").is_empty() && row["sender"] != sender)
        })
    {
        return false;
    }
    let author = witness(frame, index);
    if author.as_deref() != Some(sender) {
        return false;
    }
    let original = Images {
        window: frame["window_id"].as_u64(),
        offsets: vec![rows.len() - index - 1],
        single_uid: None,
    };
    let Some(mut value) = with_witness(rule, frame, turn, &original, |_, _| author) else {
        return false;
    };
    if value["verified"] != true
        || value["uid"] != blocked["recover_uid"]
        || value["position"] != blocked["position"]
        || value["index"] != blocked["recover_index"]
    {
        return false;
    }
    value["single"] = blocked["single"].clone();
    attach(turn, value);
    true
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
    let single = turns.len() == 1;
    for turn in turns {
        let mut detail = "已复核文字与发言人";
        if tail(frame).is_some_and(quoted_photo) {
            turn.newest["interleaved_batch"] = json!(true);
            detail = "仅处理引用图片前的文字，回复须引用原文";
        }
        if !images.is_empty() {
            if let Some(mut value) = context(rule, frame, turn, images) {
                if value["verified"] == true || value["recover_index"].is_u64() {
                    value["single"] = json!(single && images.offsets.len() == 1);
                }
                detail = if value["recover_index"].is_u64() {
                    "已定位图片，等待微信引用核对作者"
                } else if value["blocked"] == true {
                    "图文归属不明确，保留原文字引用"
                } else {
                    "已合并同一位群友的相邻图文"
                };
                attach(turn, value);
            }
        }
        crate::trace::emit(
            &rule.chat,
            text(&turn.newest, "sender"),
            "merge",
            if turn.newest["image_context"]["recover_index"].is_u64() {
                "wait"
            } else if turn.newest["image_context"]["blocked"] == true {
                "skip"
            } else {
                "ok"
            },
            detail,
            turn.newest["merge_wait_ms"].as_u64().unwrap_or(0),
        );
    }
}

#[cfg(test)]
mod question_tests {
    use super::*;

    fn pending_photo() -> (Rule, Value, Turn, Images) {
        let r = Rule {
            chat: "图文证据演练".into(),
            self_name: "蒲草".into(),
            strategy: "persona".into(),
            mode: "auto".into(),
            policy: json!({"image_capture":true,"image_analyze":true}),
            ..Default::default()
        };
        let newest = json!({"kind":"text","sender":"青鸟","text":"看这是啥","parts":["看这是啥"]});
        let frame = json!({"active":r.chat,"window_id":501,"messages":[
            {"kind":"text","text":"刚忙完","own":true},
            {"kind":"text","text":"图片","image_candidate":true,"sender":""},newest]});
        let mut images = Images::default();
        images.record(&frame, 2);
        let turn = Turn {
            transcript: frame["messages"].as_array().unwrap().clone(),
            anchor: 2,
            newest,
        };
        (r, frame, turn, images)
    }

    #[test]
    fn colloquial_photo_requests_use_the_same_language_before_and_after_author_checks() {
        let (mut r, _, _, _) = pending_photo();
        let mut row = json!({"sender":"青鸟","image_context":{"sender":"青鸟","uid":"rc_example"}});
        for question in [
            "这是啥啊",
            "这是啥图啊描述下",
            "帮我描述一下这张图片",
            "图里有什么？简单说说",
            "这是什么",
            "这个是啥",
            "看这是啥",
            "这款是什么牌子",
            "这张图上写的啥",
        ] {
            row["text"] = json!(question);
            assert!(expects_image(&r, question), "{question}");
            assert!(asks_about_picture(question), "{question}");
            assert_eq!(question_lookback(&r, question), Duration::from_secs(30));
            assert!(photo_question(&r, &row), "{question}");
            row["image_context"]["sender"] = json!("白鹭");
            assert!(!photo_question(&r, &row));
            row["image_context"]["sender"] = json!("青鸟");
        }
        r.policy["image_capture"] = json!(false);
        assert!(!expects_image(&r, "这是啥啊"));
        assert!(!photo_question(&r, &row));
    }

    #[test]
    fn recovery_is_pinned_to_the_original_non_tail_row_author_question_and_window() {
        let (r, frame, mut turn, images) = pending_photo();
        let raw = frame.clone();
        annotate(&r, &frame, std::slice::from_mut(&mut turn), &images);
        let initial = turn.newest["image_context"].clone();
        assert_eq!(initial["blocked"], true);
        assert_eq!(initial["recover_index"], 1);
        assert_eq!(initial["position"], "before");
        assert!(initial["uid"].is_null());
        assert!(!photo_question(&r, &turn.newest));
        assert!(!rebind_photo(&r, &frame, &mut turn, 1));
        let proof = |_: &Value, _: usize| Some("青鸟".to_owned());
        assert!(!rebind(&r, &frame, &mut turn, 0, proof));
        assert!(!rebind(&r, &frame, &mut turn, 1, |_, _| Some(
            "白鹭".to_owned()
        )));
        for (path, val) in [
            ("/window_id", json!(502)),
            ("/active", json!("别的群")),
            ("/messages/0/text", json!("另一轮的图")),
            ("/messages/1/sender", json!("白鹭")),
            ("/messages/2/sender", json!("白鹭")),
            ("/messages/2/text", json!("另一句话")),
        ] {
            let mut broken = frame.clone();
            *broken.pointer_mut(path).unwrap() = val;
            assert!(!rebind(&r, &broken, &mut turn, 1, proof), "{path}");
            assert_eq!(turn.newest["image_context"], initial);
        }
        assert!(rebind(&r, &frame, &mut turn, 1, proof));
        assert!(photo_question(&r, &turn.newest));
        assert_eq!(turn.newest["image_context"]["uid"], initial["recover_uid"]);
        assert_eq!(
            turn.newest["image_context"],
            turn.transcript[2]["image_context"]
        );
        assert_eq!(turn.anchor, 2);
        assert_eq!(raw, frame);
        assert!(!rebind(&r, &frame, &mut turn, 1, proof));
    }

    #[test]
    fn existing_conflicts_and_multiple_photos_never_start_author_recovery() {
        for key in [
            "own",
            "quoted_target",
            "sender",
            "other_photo",
            "album",
            "disabled",
            "self",
            "quoted_question",
            "author",
        ] {
            let (mut r, mut frame, mut turn, mut images) = pending_photo();
            let picture = frame["messages"][1].clone();
            match key {
                "own" => frame["messages"][1]["own"] = json!(true),
                "quoted_target" => frame["messages"][1]["quoted_target"] = json!("白鹭"),
                "sender" => frame["messages"][1]["sender"] = json!("白鹭"),
                "other_photo" => {
                    frame["messages"].as_array_mut().unwrap().push(picture);
                    images.advance(&frame, 1);
                    images.record(&frame, 1);
                }
                "album" => {
                    frame["messages"][0] = picture;
                    images.record(&frame, 3);
                }
                "disabled" => r.policy["image_capture"] = json!(false),
                "self" => r.self_name = "青鸟".into(),
                "quoted_question" => turn.newest["quoted_target"] = json!("别人的消息"),
                "author" => frame["verified_authors"] = json!({"1":"白鹭"}),
                _ => unreachable!(),
            }
            let ctx = context(&r, &frame, &turn, &images).unwrap();
            assert_eq!(ctx, json!({"blocked":true}), "{key}");
        }
    }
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
