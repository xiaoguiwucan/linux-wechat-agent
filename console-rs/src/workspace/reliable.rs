//! Retry only the read-only preflight of an automatic, verified direct turn.
//! Nothing below retries a desktop submission. A delayed photo can supersede
//! the draft once, before either a decision or a draft has been published.
use super::*;
use crate::burst::Turn;

pub(super) fn direct(rule: &Rule, newest: &Value) -> bool {
    let binding = if rule.self_name.is_empty() {
        text(newest, "self_mention")
    } else {
        &rule.self_name
    };
    !newest["share_kind"].is_string()
        && rule.mode == "auto"
        && rule.strategy == "persona"
        && (crate::conversation::bound_mention(text(newest, "text"), binding)
            || crate::conversation::quotes_self(newest, &rule.self_name))
}

// The body alone cannot distinguish a repeated greeting after a confirmed
// echo. Bind the neighbouring transcript but ignore unstable Qt sender hints,
// the current window ID, capture source and a subsequently appended photo.
pub(super) fn proof(rule: &Rule, frame: &Value, turn: &Turn) -> String {
    let anchor = turn.anchor;
    let rows = frame["messages"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let before = rows
        .get(anchor.saturating_sub(2)..anchor)
        .unwrap_or_default()
        .iter()
        .map(|r| (&r["kind"], &r["text"], &r["quoted_target"]))
        .collect::<Vec<_>>();
    let original = hash(
        &json!([
            (chrono::Utc::now().timestamp() + 28800).div_euclid(86400),
            rule.chat,
            turn.newest["sender"],
            turn.newest["text"],
            turn.newest["time"],
            turn.newest["quoted_target"],
            before
        ])
        .to_string(),
    );
    // Keep the old idempotency keys for ordinary @ messages across upgrades.
    if crate::conversation::quotes_self(&turn.newest, &rule.self_name) {
        hash(&json!([original, turn.newest["quote_text"]]).to_string())
    } else {
        original
    }
}

pub(super) struct Source<'a> {
    pub recent: &'a Value,
    pub counts: crate::store::ReplyCounts,
    pub recheck: bool,
    pub received: Instant,
}

fn wait_for_image(rule: &Rule, frame: &Value, turn: &Turn) -> bool {
    let v = &turn.newest;
    direct(rule, v)
        && v["multiple_turns"] != true
        && v["image_context"].is_null()
        && !crate::conversation::quotes_self(v, &rule.self_name)
        && crate::multichat::image_question_wait(rule, text(v, "text")).is_some()
        && frame["messages"]
            .as_array()
            .zip(v["parts"].as_array())
            .is_some_and(|(rows, parts)| {
                !parts.is_empty()
                    && (turn.anchor + parts.len() == rows.len() || at_cutoff(frame, turn))
            })
}

// The first poll after the merge timer can already contain the upload.
// Its age is still measured from the question, not this new tail.
fn at_cutoff(frame: &Value, turn: &Turn) -> bool {
    let Some(rows) = frame["messages"].as_array() else {
        return false;
    };
    let Some(parts) = turn.newest["parts"].as_array() else {
        return false;
    };
    !parts.is_empty()
        && turn.anchor + parts.len() + 1 == rows.len()
        && rows
            .last()
            .is_some_and(|r| r["kind"] == "image" || r["image_candidate"] == true)
}

fn image_budget(rule: &Rule, turn: &Turn, received: Instant) -> Duration {
    let late = rule.policy["image_late_seconds"]
        .as_u64()
        .unwrap_or(30)
        .clamp(5, 120);
    Duration::from_secs(late)
        .saturating_sub(Duration::from_millis(
            turn.newest["merge_wait_ms"].as_u64().unwrap_or(0),
        ))
        .saturating_sub(received.elapsed())
}

// A late image must be the only new row, immediately following the unique
// original question. It cannot come from an older capture, another window,
// another member, a quoted forward, or a room that has been reconfigured.
fn paired(rule: &Rule, old: &Value, live: &Value, turn: &Turn) -> Option<Turn> {
    if !old["window_id"].is_u64()
        || !old["members"].is_u64()
        || !(appended_to(old, live, turn.anchor)
            || (at_cutoff(old, turn)
                && old["window_id"] == live["window_id"]
                && old["members"] == live["members"]
                && old["active"] == live["active"]
                && visible_history(old) == visible_history(live)))
        || require(live, &rule.chat).is_err()
    {
        return None;
    }
    let context = crate::multichat::verified_late_image(rule, live, turn)?;
    let parts = turn.newest["parts"].as_array()?;
    let anchor = live["messages"]
        .as_array()?
        .len()
        .checked_sub(parts.len() + 1)?;
    let mut newest = turn.newest.clone();
    newest["image_context"] = context;
    newest["interleaved_batch"] = json!(true);
    newest["merge_reason"] = json!("已核对同一成员迟到的图片，重新生成一次");
    let mut transcript = turn.transcript.clone();
    *transcript.last_mut()? = newest.clone();
    Some(Turn {
        anchor,
        newest,
        transcript,
    })
}

async fn await_photo(
    s: &Arc<App>,
    rule: &Rule,
    frame: &Value,
    turn: &Turn,
    epoch: u64,
    budget: Duration,
) -> R<Option<(Value, Turn)>> {
    let sender = text(&turn.newest, "sender");
    let mut cancel = jobs::phase(s, &rule.chat, epoch, "awaiting_image").await?;
    let started = Instant::now();
    crate::trace::emit(
        &rule.chat,
        sender,
        "merge",
        "wait",
        "等待核对同一位群友补发的图片，未提交回复",
        0,
    );
    let observe = async {
        loop {
            // A read-only snapshot does not focus the room or take the
            // workspace write lock. Other rooms remain free to submit.
            if let Ok(live) = s.desktop.room_snapshot(&rule.chat).await {
                if live["active"] == rule.chat && live["verified"] == true {
                    if live["members"] != frame["members"]
                        || live["window_id"] != frame["window_id"]
                    {
                        return Err(REVISION_CHANGED.to_string());
                    }
                    if let Some(attached) = paired(rule, frame, &live, turn) {
                        if !s.monitor.lock().await.unchanged(&rule.chat, epoch) {
                            return Err("接话规则已变更，取消图片核对".into());
                        }
                        crate::photos::observe(s, &live);
                        return Ok(Some((live, attached)));
                    }
                    if appended_to(frame, &live, turn.anchor)
                        && live["messages"]
                            .as_array()
                            .and_then(|r| r.last())
                            .is_some_and(|r| r["kind"] == "text" && r["image_candidate"] != true)
                    {
                        // Let another verified question proceed. The original
                        // still needs queue evidence and a native quote.
                        return Ok(None);
                    }
                }
            }
            tokio::time::sleep(Duration::from_millis(800)).await;
        }
    };
    let result = tokio::select! {
        _=cancel.changed()=>Err("接话规则已变更，取消图片核对".to_owned()),
        r=tokio::time::timeout(budget,observe)=>r.unwrap_or(Ok(None)),
    }?;
    let (status, detail) = if result.is_some() {
        ("ok", "已核对同群同人迟到图片，替换未提交草稿")
    } else {
        ("skip", "等待期内没有可唯一核对的相邻图片，保留文字回应")
    };
    crate::trace::emit(
        &rule.chat,
        sender,
        "merge",
        status,
        detail,
        started.elapsed().as_millis() as u64,
    );
    Ok(result)
}

// A question may clear the ordinary debounce timer while the sender is
// picking an attachment. Only extend this wait after a confirmed same-user
// exchange. Never delay a follow-up about an already anchored picture.
fn awaiting_attachment(rule: &Rule, turn: &Turn, recent: &Value) -> bool {
    let question = &turn.newest;
    let body = text(question, "text");
    if rule.mode != "auto"
        || rule.strategy != "persona"
        || direct(rule, question)
        || rule.policy["continuity_guard"] == false
        || rule.policy["image_capture"] != true
        || rule.policy["image_analyze"] != true
        || rule.policy["image_casual"] == false
        || rule.policy["session_enabled"] == false
        || rule.policy["merge_enabled"] == false
        || rule.policy["cross_topic"] == false
        || question["multiple_turns"] == true
        || !question["image_context"].is_null()
        || !question["quoted_target"].is_null()
        || body.contains('@')
        || !crate::multichat::asks_about_picture(body)
        || crate::photos::previous_reference(body)
    {
        return false;
    }
    let mut rows = recent["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|r| r["chat"] == rule.chat && matches!(text(r, "kind"), "received" | "sent"));
    let (Some(answer), Some(previous)) = (rows.next(), rows.next()) else {
        return false;
    };
    let window = rule.policy["continuity_seconds"]
        .as_i64()
        .unwrap_or(120)
        .min(rule.policy["followup_seconds"].as_i64().unwrap_or(0))
        .min(rule.policy["session_seconds"].as_i64().unwrap_or(180));
    let Ok(at) = chrono::DateTime::parse_from_rfc3339(text(answer, "time")) else {
        return false;
    };
    answer["kind"] == "sent"
        && previous["kind"] == "received"
        && previous["delivery"] == "confirmed"
        && answer["reply_to"].is_i64()
        && answer["reply_to"] == previous["id"]
        && !text(previous, "sender").is_empty()
        && previous["sender"] == question["sender"]
        && text(previous, "paired_image").is_empty()
        && text(previous, "visual_row_uid").is_empty()
        && text(previous, "visual_anchor").is_empty()
        && previous["visual_thread"] != true
        && window > 0
        && (0..=window).contains(&(chrono::Utc::now().timestamp() - at.timestamp()))
}
pub(super) async fn plan(
    s: &Arc<App>,
    rule: &Rule,
    frame: &Value,
    turn: &Turn,
    epoch: u64,
    source: Source<'_>,
) -> R<(Value, Option<(Value, Turn)>)> {
    if !source.recheck && awaiting_attachment(rule, turn, source.recent) {
        let budget = image_budget(rule, turn, source.received);
        if !budget.is_zero() {
            let found = if at_cutoff(frame, turn) {
                paired(rule, frame, frame, turn).map(|v| (frame.clone(), v))
            } else {
                await_photo(s, rule, frame, turn, epoch, budget).await?
            };
            if let Some((live, attached)) = found {
                let d = jobs::plan(
                    s,
                    rule,
                    epoch,
                    policy::plan(
                        s,
                        rule,
                        &attached.newest,
                        source.recent,
                        source.counts,
                        false,
                        &attached.transcript,
                    ),
                )
                .await?;
                return Ok((d, Some((live, attached))));
            }
        }
    }
    let waiting = wait_for_image(rule, frame, turn);
    let mut newest = turn.newest.clone();
    if waiting {
        // Do not answer a present-tense visual question with an older photo.
        newest["image_context"] = json!({"blocked":true,"awaiting_late":true});
    }
    let first = jobs::plan(
        s,
        rule,
        epoch,
        policy::plan(
            s,
            rule,
            &newest,
            source.recent,
            source.counts,
            source.recheck,
            &turn.transcript,
        ),
    )
    .await?;
    if !waiting || first["lane"] != "direct" || first["self_mention"] != true {
        return Ok((first, None));
    }
    let budget = image_budget(rule, turn, source.received);
    if budget.is_zero() {
        return Ok((first, None));
    }
    let found = if at_cutoff(frame, turn) {
        // The scheduler has already started capture for this frame. Do not
        // ask for a second snapshot that could race a subsequent upload.
        paired(rule, frame, frame, turn).map(|attached| (frame.clone(), attached))
    } else {
        await_photo(s, rule, frame, turn, epoch, budget).await?
    };
    let Some((live, attached)) = found else {
        return Ok((first, None));
    };
    if at_cutoff(frame, turn) {
        crate::trace::emit(
            &rule.chat,
            text(&turn.newest, "sender"),
            "merge",
            "ok",
            "合并期结束时已出现相邻图片，核对后重新生成一次",
            0,
        );
    }
    if policy::settings(s, &rule.chat).await? != first["checked_config"] {
        return Err("等待补图时设置已变更，已停止本轮回复".into());
    }
    let mut fresh = jobs::plan(
        s,
        rule,
        epoch,
        policy::plan(
            s,
            rule,
            &attached.newest,
            source.recent,
            source.counts,
            source.recheck,
            &attached.transcript,
        ),
    )
    .await?;
    if fresh["checked_config"] != first["checked_config"]
        || fresh["self_mention"] != true
        || fresh["lane"] != "direct"
    {
        return Err("图片复核时配置或发言人发生变化，已停止本轮回复".into());
    }
    fresh["merge_reason"] = attached.newest["merge_reason"].clone();
    Ok((fresh, Some((live, attached))))
}

fn transient(reason: &str) -> bool {
    matches!(
        reason,
        REVISION_CHANGED | "群窗未就绪或有草稿" | "微信有弹窗，请处理后重试"
    )
}

#[cfg(test)]
mod tests;

pub(super) async fn submit(
    s: &Arc<App>,
    input: Value,
    direct: Option<(&Rule, &Value, &Turn)>,
) -> R<Value> {
    let Some((rule, _, turn)) = direct else {
        return deliver_checked(s.clone(), input, "auto", None).await;
    };
    let id = text(&input, "request_id");
    let sender = text(&turn.newest, "sender");
    let epoch = input["epoch"].as_u64().ok_or("缺少群规则版本")?;
    let limit = rule.policy["direct_retry_limit"]
        .as_u64()
        .unwrap_or(2)
        .min(3);
    let window = Duration::from_secs(
        rule.policy["direct_retry_seconds"]
            .as_u64()
            .unwrap_or(45)
            .clamp(5, 180),
    );
    let start = Instant::now();
    let mut retries = 0;
    loop {
        let error = match deliver_checked(s.clone(), input.clone(), "auto", direct).await {
            Ok(v) => return Ok(v),
            Err(err) => err,
        };
        if !s.store.can_retry_direct(id, &rule.chat).await? {
            return Err(error);
        }
        let delay = Duration::from_millis(800u64 << retries);
        let retry = transient(&error) && retries < limit && start.elapsed() + delay < window;
        let reason = if retry {
            "首次现场核验未通过，已启动提交前复核"
        } else if transient(&error) {
            "现场未恢复或已达到复核上限，本轮没有提交"
        } else {
            "投递前核验不通过，本轮没有提交"
        };
        retries += u64::from(retry);
        s.store.record_retry(id, retries, reason).await?;
        {
            let mut m = s.monitor.lock().await;
            let update = |v: &mut Value| {
                if v["request_id"] == id {
                    v["direct_retries"] = json!(retries);
                    v["delivery_reason"] = json!(reason);
                }
            };
            if let Some(item) = m.decisions.get_mut(&rule.chat) {
                update(item);
            }
            update(&mut m.last_decision);
        }
        crate::trace::emit(
            &rule.chat,
            sender,
            "delivery",
            if retry { "wait" } else { "error" },
            reason,
            start.elapsed().as_millis() as u64,
        );
        if !retry {
            return Err(error);
        }
        jobs::delay(s, &rule.chat, epoch, delay).await?;
        if start.elapsed() >= window || !s.store.can_retry_direct(id, &rule.chat).await? {
            return Err(error);
        }
        jobs::phase(s, &rule.chat, epoch, "sending").await?;
    }
}
