//! Native group policy and dispatch. No desktop effects occur in this module.
mod pacing;
mod threads;
pub(crate) mod topic;
use crate::{conversation, scope, workspace::text, App};
use serde_json::{json, Value};
type R<T> = Result<T, String>;

fn config(s: &App) -> R<Value> {
    s.models.settings()
}
pub async fn settings(s: &App, chat: &str) -> R<Value> {
    let policy = s
        .store
        .for_chat(chat)
        .await?
        .map(|r| r.policy)
        .unwrap_or_default();
    merged(s, chat, &policy).await
}
pub async fn merged(s: &App, chat: &str, policy: &Value) -> R<Value> {
    scope::merged(chat, policy, &config(s)?)
}
pub fn available(cfg: &Value) -> R<()> {
    if cfg["sender_enabled"] == true {
        return Err("历史发件器已启用，请先在接话策略中停用".into());
    }
    if cfg["paused"] != false {
        return Err("原接话策略已暂停".into());
    }
    if cfg["agent_enabled"] != true {
        return Err("请先在「人格设置」中启用助手".into());
    }
    if cfg["allowed"] != true {
        return Err("当前群不在原规则允许范围内".into());
    }
    Ok(())
}
pub async fn check_simple(
    s: &App,
    rule: &crate::store::Rule,
    sender: &str,
    counts: (i64, i64, i64),
) -> R<Option<Value>> {
    let c = config(s)?;
    let cfg = scope::merged(&rule.chat, &rule.policy, &c)?;
    available(&cfg)?;
    let mut scoped = cfg.clone();
    scope::enrich(&mut scoped, &c, &rule.chat, sender, &rule.self_name, "")?;
    let allowed = scoped["sender_allowed"] == true && scoped["sender_ambiguous"] != true;
    if !allowed || restricted(&cfg, counts).is_some() {
        return Ok(None);
    }
    Ok(Some(cfg))
}
pub fn interval(cfg: &Value) -> f64 {
    cfg["poll_interval_seconds"]
        .as_f64()
        .unwrap_or(5.)
        .clamp(1., 300.)
}
const GAP: &str = "还未达到最短回复间隔";
fn restricted(cfg: &Value, (elapsed, hourly, streak): (i64, i64, i64)) -> Option<&'static str> {
    let limit = |field: &str| cfg[field].as_i64().unwrap_or(0);
    if limit("hourly_limit") > 0 && hourly >= limit("hourly_limit") {
        Some("已达到本群每小时回复上限")
    } else if limit("streak_limit") > 0 && streak >= limit("streak_limit") {
        Some("连续回复已达上限，跳过这条消息")
    } else if limit("min_interval_seconds") > 0 && elapsed < limit("min_interval_seconds") {
        Some(GAP)
    } else {
        None
    }
}

fn restricted_lane(cfg: &Value, lane: &str, counts: (i64, i64, i64)) -> Option<&'static str> {
    match lane {
        "direct" => None,
        "passive" => restricted(
            &json!({"min_interval_seconds":cfg["passive_min_interval_seconds"],"hourly_limit":cfg["passive_hourly_limit"],"streak_limit":cfg["passive_streak_limit"]}),
            counts,
        ),
        "active"
            if cfg["topic_mode"] == "auto"
                && counts.1 >= cfg["topic_hourly_limit"].as_i64().unwrap_or(5).clamp(1, 5) =>
        {
            Some("本群最近一小时主动接话次数已满")
        }
        _ => restricted(cfg, counts),
    }
}

fn history_for(chat: &str, recent: &Value) -> Vec<Value> {
    let now = chrono::Utc::now().timestamp();
    // Store::recent returns descending insertion sequence. A small backward
    // system clock adjustment must not make a confirmed echo older than
    // its trigger. Never reorder inputs or accept a larger clock discrepancy.
    let mut newer_age = 0_i64;
    let mut history:Vec<_>=recent["items"].as_array().into_iter().flatten()
        .filter(|item|item["chat"]==chat && matches!(text(item,"kind"),"received"|"sent"))
        .take(300)
        .filter_map(|item|{
            let age=now-chrono::DateTime::parse_from_rfc3339(text(item,"time")).ok()?.timestamp();
            if !(-2..=86400).contains(&age){return None;}
            let age=if (1..=2).contains(&(newer_age-age)){newer_age}else{age.max(0)};
            newer_age=age;
            let mut row=json!({"chat":chat,"id":item["id"],"reply_to":item["reply_to"],"text":text(item,"text").chars().take(1000).collect::<String>(),
                "part_count":item["parts"].as_array().map_or(1,Vec::len),
                "sender":text(item,"sender"),"is_self_message":item["kind"]=="sent","age_seconds":age});
            inherit_turn(&mut row,item);
            Some(row)
        }).collect();
    history.reverse();
    history
}

fn inherit_turn(row: &mut Value, src: &Value) {
    for key in ["paired_image", "visual_row_uid"] {
        if let Some(v) = src[key].as_str().filter(|s| {
            s.len() == 67 && s.starts_with("rc_") && s[3..].bytes().all(|b| b.is_ascii_hexdigit())
        }) {
            row[key] = json!(v);
        }
    }
    if let Some(id) = src["visual_anchor"]
        .as_str()
        .filter(|s| s.len() == 16 && s.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        row["visual_anchor"] = json!(id);
    }
    // History can also come from the simulator. Apply the same limits used by
    // the task extractor before the next turn reaches a model.
    for (k, n) in [("task_topic", 80), ("task_goal", 180)] {
        if let Some(t) = src[k].as_str().filter(|s| !s.trim().is_empty()) {
            row[k] = json!(t.chars().take(n).collect::<String>());
        }
    }
    if let Some(items) = src["task_constraints"].as_array() {
        let mut values = items
            .iter()
            .rev()
            .filter_map(Value::as_str)
            .take(10)
            .map(|v| v.chars().take(140).collect::<String>())
            .collect::<Vec<_>>();
        values.reverse();
        row["task_constraints"] = json!(values);
    }
    if src["topic_public"] == true
        && matches!(text(src, "topic_kind"), "article" | "folded" | "image")
    {
        row["topic_kind"] = src["topic_kind"].clone();
        row["topic_evidence"] = json!(text(src, "topic_evidence")
            .chars()
            .take(720)
            .collect::<String>());
    }
    for key in [
        "lane",
        "decision",
        "addressee",
        "topic",
        "limited",
        "session_state",
        "help_request",
        "image_request",
        "visual_thread",
        "isolated_sender",
        "topic_public",
        "topic_join",
        "room_limited",
        "delivery",
    ] {
        if let Some(v) = src
            .get(key)
            .filter(|v| v.is_boolean() || v.as_str().is_some_and(|s| s.len() <= 24))
        {
            row[key] = v.clone();
        }
    }
}

// Verify the real screen tail, including the original parts of a merged turn.
// A known unanswered inbound is eligible for a supplement, never for an
// automatic passive budget. The dialogue module verifies sender and subject.
fn matches_inbound(saved: &Value, visible: &[Value]) -> bool {
    if saved["kind"] != "received" || visible.is_empty() {
        return false;
    }
    let matches = |item: &Value, body: &str| {
        !body.is_empty()
            && item["kind"] == "text"
            && item["own"] != true
            && item["text"] == body
            && (text(item, "sender").is_empty() || item["sender"] == saved["sender"])
    };
    if let Some(parts) = saved["parts"].as_array().filter(|p| p.len() > 1) {
        visible.len() >= parts.len()
            && visible
                .iter()
                .rev()
                .zip(parts.iter().rev())
                .all(|(v, p)| matches(v, p.as_str().unwrap_or("")))
    } else {
        matches(visible.last().unwrap(), text(saved, "text"))
    }
}

fn linked_photo_inbound(
    rule: &crate::store::Rule,
    q: &Value,
    sent: &Value,
    earlier: &[Value],
) -> bool {
    let Some((photo, before)) = earlier.split_last() else {
        return false;
    };
    let sender = text(q, "sender");
    if q["delivery"] != "confirmed"
        || !sent["reply_to"].is_i64()
        || sent["reply_to"] != q["id"]
        || text(q, "paired_image").is_empty()
        || sender.is_empty()
        || !(photo["kind"] == "image" || photo["image_candidate"] == true)
        || photo["own"] == true
        || !photo["quoted_target"].is_null()
        || (!text(photo, "sender").is_empty() && photo["sender"] != sender)
        || (!before.is_empty() && !matches_inbound(q, before))
    {
        return false;
    }
    matches!(
        crate::photos::followup_claim(
            &rule.chat,
            sender,
            &json!({"sender":sender,"uid":q["paired_image"]})
        ),
        Ok(Some(_))
    )
}
// A text-first turn already ends at its question. For a photo-first turn
// the media verifier has attested the row immediately before that question.
// Skip just this one row for adjacency, never an arbitrary prior picture.
fn prior_turn<'a>(rule: &crate::store::Rule, current: &Value, prior: &'a [Value]) -> &'a [Value] {
    let attachment = &current["image_context"];
    let Some((photo, earlier)) = prior.split_last() else {
        return prior;
    };
    if attachment["verified"] != true
        || attachment["position"] != "before"
        || attachment["index"].as_u64() != Some(earlier.len() as u64)
        || !crate::multichat::photo_question(rule, current)
        || (photo["kind"] != "image" && photo["image_candidate"] != true)
        || photo["own"] == true
        || !photo["quoted_target"].is_null()
        || (!text(photo, "sender").is_empty() && photo["sender"] != current["sender"])
    {
        return prior;
    }
    earlier
}

fn live_policy(rule: &crate::store::Rule, recent: &Value, transcript: &[Value]) -> Value {
    let mut policy = rule.policy.clone();
    if policy["followup_seconds"].as_u64().unwrap_or(0) == 0 {
        return policy;
    }
    let mut turns = recent["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|r| r["chat"] == rule.chat && matches!(text(r, "kind"), "sent" | "received"));
    let current_turn = transcript
        .split_last()
        .map(|(current, prior)| (current, prior_turn(rule, current, prior)));
    let adjacent = match (turns.next(), current_turn) {
        (Some(last), Some((current, prior))) if last["kind"] == "received" => {
            policy["session_enabled"] != false
                && (policy["pending_seconds"] != 0
                    || (policy["task_enabled"] != false && !text(last, "task_goal").is_empty()))
                && !text(current, "sender").is_empty()
                && current["sender"] == last["sender"]
                && matches_inbound(last, prior)
        }
        (Some(sent), Some((current, [earlier @ .., prev]))) => {
            let sender = text(prev, "sender");
            sent["kind"] == "sent"
                && prev["kind"] == "text"
                && !text(sent, "text").is_empty()
                && prev["text"] == sent["text"]
                && (prev["own"].is_null() || prev["own"] == true)
                && (matches!(sender, "" | "我" | "自己" | "Me" | "You")
                    || sender.eq_ignore_ascii_case(&rule.self_name))
                && match turns.next() {
                    Some(q) => {
                        !text(current, "sender").is_empty()
                            && current["sender"] == q["sender"]
                            && q["kind"] == "received"
                            && (earlier.is_empty()
                                || matches_inbound(q, earlier)
                                || linked_photo_inbound(rule, q, sent, earlier))
                    }
                    None => earlier.is_empty() && prev["own"] == true,
                }
        }
        _ => false,
    };
    if !adjacent {
        policy["followup_seconds"] = json!(0);
    }
    policy
}

async fn compose(s: &App, cfg: &Value, input: &Value, d: &Value) -> R<Value> {
    let generating = conversation::generate(&s.models, cfg, input, d);
    let Some(brief) = conversation::quick_greeting(cfg, input, d) else {
        return generating.await;
    };
    let ms = cfg["greeting_timeout_ms"]
        .as_u64()
        .unwrap_or(3500)
        .min(8000);
    match tokio::time::timeout(std::time::Duration::from_millis(ms), generating).await {
        Ok(result) => result,
        Err(_) => {
            let low = cfg["send_delay_min_seconds"]
                .as_f64()
                .unwrap_or(1.2)
                .clamp(0., 120.);
            let high = cfg["send_delay_max_seconds"]
                .as_f64()
                .unwrap_or(4.8)
                .clamp(low, 120.);
            let typing = brief.chars().count() as f64
                * cfg["typing_ms_per_char"].as_f64().unwrap_or(90.)
                / 1000.;
            Ok(
                json!({"reply":brief,"send_delay_seconds":typing.clamp(low,high),"greeting_fallback":true}),
            )
        }
    }
}

/// Only a bound group's native row can contribute quoted text. Do this
/// after thread selection, preserving room metrics but no prior person's
/// task, conversation or photo. A fallback @ badge is not a group binding.
fn bind_native_quote(rule: &crate::store::Rule, newest: &Value, input: &mut Value) {
    if conversation::quotes_self(newest, &rule.self_name) {
        input["quote_text"] = newest["quote_text"].clone();
        input["recent"] = json!([]);
        input["image_context"] = Value::Null;
        input["image_request"] = json!(false);
    }
}

// A group member who merely shared an attachment should not be asked
// to transcribe it if a background skill couldn't inspect it. Preserve
// explicit requests, direct quotes, mentions and personal follow-ups.
fn suppress_unsolicited_fallback(out: &mut Value) {
    if out["lane"] == "active"
        && out["decision"] == "reply"
        && out["self_mention"] != true
        && out["self_quote"] != true
        && out["followup"] != true
        && out["image_request"] != true
        && out["help_request"] != true
        && out["addressee"] != "assistant"
        && matches!(
            text(out, "skill_id"),
            "image-understanding" | "official-account-reader"
        )
        && matches!(text(out, "skill_status"), "failed" | "skipped" | "disabled")
    {
        out["decision"] = json!("silent");
        out["reply"] = json!("");
        out["reason"] = json!("分享内容未核实，不主动要求群友补发");
        out["session_state"] = json!("idle");
        out["session_reason"] = json!("本次没有向原作者发起对话");
        for key in ["session_ttl", "session_expires_at"] {
            out.as_object_mut().unwrap().remove(key);
        }
    }
}

pub async fn plan(
    s: &App,
    rule: &crate::store::Rule,
    newest: &Value,
    recent: &Value,
    counts: crate::store::ReplyCounts,
    recheck: bool,
    transcript: &[Value],
) -> R<Value> {
    let chat = rule.chat.as_str();
    let self_name = rule.self_name.as_str();
    let cfg = merged(s, chat, &rule.policy).await?;
    available(&cfg)?;
    let sender = text(newest, "sender");
    let body = text(newest, "text");
    let binding = if !self_name.is_empty() {
        self_name
    } else {
        text(newest, "self_mention")
    };
    let policy = &rule.policy;
    let history = history_for(chat, recent);
    let adjacent =
        live_policy(rule, recent, transcript)["followup_seconds"] == policy["followup_seconds"];
    let mut input = json!({"chat":chat,"text":body,"sender":sender,"self_mention":binding,
        "quoted_target":newest["quoted_target"],"multiple_turns":newest["multiple_turns"],
        "policy":policy,"image_context":newest["image_context"],"parts":newest["parts"],"merge_wait_ms":newest["merge_wait_ms"],
        "merge_reason":newest["merge_reason"],"merge_target_ms":newest["merge_target_ms"]});
    input["image_request"] = json!(crate::multichat::photo_question(rule, newest));
    let mut scoped = cfg.clone();
    scope::enrich(&mut scoped, &config(s)?, chat, sender, binding, body)?;
    if scoped["sender_ambiguous"] == true && newest["parts"].as_array().is_some_and(|a| a.len() > 1)
    {
        return Err("群成员出现重名，未使用合并后的消息".into());
    }
    if policy.get("followup_seconds").is_some() {
        scoped["followup_seconds"] = policy["followup_seconds"].clone();
    }
    threads::prepare(
        &mut scoped,
        &mut input,
        &history,
        threads::Source::Live { adjacent },
    );
    bind_native_quote(rule, newest, &mut input);
    if !recheck && rule.mode == "auto" && newest["prior_request"].is_null() {
        topic::prepare(&scoped, &mut input, newest, false).await;
    }
    let mut output = conversation::classify(&s.models, &scoped, &input).await;
    if input["image_request"] == true {
        output["image_request"] = json!(true);
    }
    if recheck && output["self_mention"] != true {
        output["decision"] = json!("silent");
        output["reason"] = json!("仅允许复核明确提及或原生引用本人的消息");
    }
    let lane_counts = if output["lane"] == "passive" {
        counts.passive
    } else {
        counts.active
    };
    let added = if recheck {
        0
    } else {
        newest["parts"]
            .as_array()
            .map_or(1, |parts| parts.len().max(1)) as i64
    };
    let traffic = (counts.recent_per_minute + added)
        .max(newest["recent_per_minute"].as_i64().unwrap_or_default());
    if !recheck && rule.mode == "auto" && newest["prior_request"].is_null() {
        topic::consider(
            s,
            &scoped,
            &input,
            &mut output,
            &history,
            topic::Budget {
                counts: counts.active,
                traffic,
                simulated: false,
            },
        )
        .await;
    }
    // Screen adjacency controls how we read the past, never the lifespan of
    // a newly confirmed answer. Use the saved group limits for the new turn.
    pacing::apply(&cfg, &input, &mut output, lane_counts, traffic);
    threads::apply(&scoped, &input, &mut output);
    topic::require_quote(&cfg, &mut output);
    if output["self_quote"] == true {
        output["atmosphere_reason"] = json!("原生引用本人优先，不受群聊氛围和参与比例限制");
    }
    if output["decision"] == "reply" && output["topic_join"] != true {
        let response = match crate::skills::reply(s, &scoped, &input, &output).await {
            Some(skill) => Ok(skill),
            None if output["self_quote"] == true => {
                output["recall"] = json!({"status":"skipped","reason":"仅参考本条微信原生引用，不检索其他对话","count":0,"items":[]});
                compose(s, &scoped, &input, &output).await
            }
            None => {
                output["recall"] = crate::memories::recall(&mut scoped, &input, &output).await;
                output.as_object_mut().unwrap().remove("visual_anchor");
                if let Some(items) = output["recall"]["items"].as_array() {
                    let mut images = items.iter().filter(|v| v["kind"] == "image");
                    if let Some(hit) = images.next().filter(|_| images.next().is_none()) {
                        output["visual_anchor"] = hit["source_id"].clone();
                    }
                }
                if input["image_context"].is_null()
                    && (crate::photos::previous_reference(body) || output["visual_thread"] == true)
                    && !output["visual_anchor"].is_string()
                {
                    Ok(json!({"reply":"这张我没对上，能再发一下吗？","send_delay_seconds":1.0}))
                } else {
                    compose(s, &scoped, &input, &output).await
                }
            }
        };
        match response {
            Ok(v) => {
                output["greeting_fallback"] = json!(v["greeting_fallback"] == true);
                for key in [
                    "skill_id",
                    "skill_status",
                    "skill_run_id",
                    "sticker_label",
                    "skill_signature",
                ] {
                    if let Some(value) = v.get(key) {
                        output[key] = value.clone();
                    }
                }
                output["reply"] = v["reply"].clone();
                output["send_delay_seconds"] = v["send_delay_seconds"].clone();
            }
            Err(reason)
                if output["lane"] == "direct"
                    && output["self_mention"] == true
                    && matches!(
                        reason.as_str(),
                        "模型响应超时，请检查服务或增加超时时间"
                            | "模型连接失败，请检查地址、网络和证书"
                            | "模型响应超时，未收到完整内容"
                            | "回复生成超时，请检查模型状态"
                    ) =>
            {
                // A transport outage is different from a rejected answer,
                // unclear identity, disabled skill, or revoked permission.
                output["reply"] = json!("刚才连不上，等会儿再问我一下吧");
                output["reason"] = if output["self_quote"] == true {
                    json!("原生引用本人，模型连接失败，改用简短提示")
                } else {
                    json!("明确 @ 本人，模型连接失败，改用简短提示")
                };
                output["send_delay_seconds"] = json!(1.0);
            }
            Err(reason) => {
                output["decision"] = json!("silent");
                output["reason"] = json!(format!("生成失败，已停止投递。{reason}"));
                if !text(&output, "task_goal").is_empty() && output["session_ttl"].is_number() {
                    output["session_state"] = json!("pending");
                    output["session_reason"] =
                        json!("生成未完成，等待同一成员补充任务，不自动重发");
                }
            }
        }
    }
    suppress_unsolicited_fallback(&mut output);
    output["checked_config"] = cfg;
    Ok(output)
}
pub async fn lab(
    s: &App,
    chat: &str,
    sender: &str,
    body: &str,
    generate: bool,
    mode: &str,
    recent: &Value,
) -> R<Value> {
    let r = s.store.for_chat(chat).await?.unwrap_or_default();
    let mut p = r.policy.clone();
    if matches!(mode, "quiet" | "normal" | "active" | "wild") {
        if !p.is_object() {
            p = json!({})
        }
        p["mode"] = json!(mode);
        let c = config(s)?;
        if let Some(threshold) = c["talk_modes"][mode]["threshold"].as_u64() {
            p["threshold"] = json!(threshold);
        }
    }
    let mut cfg = merged(s, chat, &p).await?;
    let name = if sender.is_empty() {
        "模拟成员"
    } else {
        sender
    };
    scope::enrich(&mut cfg, &config(s)?, chat, name, &r.self_name, body)?;
    let (history, source) = if let Some(rows) = recent.as_array().filter(|a| !a.is_empty()) {
        (simulated_history(chat, rows), threads::Source::Simulated)
    } else {
        let rows = s.store.recent(chat.to_owned(), String::new(), 300).await?;
        (history_for(chat, &rows), threads::Source::Recorded)
    };
    let mut input = json!({"chat":chat,"sender":name,"self_mention":r.self_name,"text":body,"evaluate_only":!generate});
    threads::prepare(&mut cfg, &mut input, &history, source);
    let mut output = conversation::classify(&s.models, &cfg, &input).await;
    threads::apply(&cfg, &input, &mut output);
    output["recall"] = crate::memories::recall(&mut cfg, &input, &output).await;
    if generate && output["decision"] != "ignore" {
        let mut preview = output.clone();
        preview["decision"] = json!("reply");
        let v = conversation::generate(&s.models, &cfg, &input, &preview).await?;
        output["reply"] = v["reply"].clone();
    }
    Ok(output)
}
pub async fn simulate(s: &App, v: &Value) -> R<Value> {
    let chat = text(v, "chat");
    let body = text(v, "text").trim();
    let sender = text(v, "sender").trim();
    if chat.trim().is_empty()
        || chat.chars().count() > 128
        || body.is_empty()
        || body.chars().count() > 2000
        || sender.is_empty()
        || sender.chars().count() > 128
    {
        return Err("请填写群名、发言者和模拟消息".into());
    }
    let saved = s.store.for_chat(chat).await?.unwrap_or_default();
    let policy = v.get("policy").unwrap_or(&saved.policy);
    crate::store::validate_policy(policy)?;
    let binding = v
        .get("self_name")
        .and_then(Value::as_str)
        .unwrap_or(&saved.self_name);
    let (recent, source) = if v["use_recent"] == true {
        let rows = s.store.recent(chat.to_string(), String::new(), 300).await?;
        (history_for(chat, &rows), threads::Source::Recorded)
    } else {
        (
            simulated_history(
                chat,
                v["recent"]
                    .as_array()
                    .map(Vec::as_slice)
                    .unwrap_or_default(),
            ),
            threads::Source::Simulated,
        )
    };
    let mut cfg = merged(s, chat, policy).await?;
    let parts = simulated_parts(&cfg, v, body)?;
    let combined = parts.join(" ");
    scope::enrich(&mut cfg, &config(s)?, chat, sender, binding, &combined)?;
    let preview = v["preview"] == true;
    let direct = !binding.is_empty()
        && parts
            .iter()
            .any(|p| conversation::bound_mention(p, binding));
    let (expected_wait, merge_reason) = crate::burst::estimate(&cfg, &parts, direct);
    let number = |key: &str, default: i64, cap: i64| match v.get(key) {
        Some(x) => x
            .as_i64()
            .filter(|n| (0..=cap).contains(n))
            .ok_or("模拟间隔或群消息数量无效"),
        None => Ok(default),
    };
    let elapsed = number("elapsed_seconds", 86400, 86400)?;
    let traffic = number("recent_per_minute", parts.len() as i64, 1000)?.max(parts.len() as i64);
    let mut input = json!({"chat":chat,"sender":sender,"text":combined,"parts":parts,"merge_wait_ms":expected_wait,
        "merge_reason":merge_reason,"merge_target_ms":expected_wait,
        "self_mention":binding,"evaluate_only":v["semantic"]!=true,"classify_only":!preview});
    threads::prepare(&mut cfg, &mut input, &recent, source);
    topic::prepare(&cfg, &mut input, v, true).await;
    let mut judged = conversation::classify(&s.models, &cfg, &input).await;
    topic::consider(
        s,
        &cfg,
        &input,
        &mut judged,
        &recent,
        topic::Budget {
            counts: (elapsed, 0, 0),
            traffic,
            simulated: true,
        },
    )
    .await;
    pacing::apply(&cfg, &input, &mut judged, (elapsed, 0, 0), traffic);
    threads::apply(&cfg, &input, &mut judged);
    topic::require_quote(&cfg, &mut judged);
    input["evaluate_only"] = json!(false);
    if judged["topic_candidate"].is_string() {
        let mut result = decision(&judged, chat);
        if preview && (judged["decision"] == "reply" || judged["topic_observed"] == true) {
            result["preview_reply"] = if judged["decision"] == "reply" {
                judged["reply"].clone()
            } else {
                judged["preview_reply"].clone()
            };
        }
        return Ok(result);
    }
    judged["recall"] = crate::memories::recall(&mut cfg, &input, &judged).await;
    let mut result = decision(&judged, chat);
    if preview && judged["decision"] == "reply" {
        let reply = compose(s, &cfg, &input, &judged).await?;
        result["greeting_fallback"] = json!(reply["greeting_fallback"] == true);
        result["preview_reply"] = reply["reply"].clone();
        result["send_delay_seconds"] = reply["send_delay_seconds"].clone();
    }
    Ok(result)
}

fn simulated_history(chat: &str, lines: &[Value]) -> Vec<Value> {
    let mut recent = vec![];
    for line in lines.iter().rev().take(120).rev() {
        if !text(line, "chat").is_empty() && line["chat"] != chat {
            continue;
        }
        let mut row = json!({"chat":chat,"sender":text(line,"sender").chars().take(128).collect::<String>(),"text":text(line,"text").chars().take(500).collect::<String>(),"age_seconds":line["age_seconds"].as_u64().unwrap_or(0).min(86400),"is_self_message":line["is_self_message"]==true});
        inherit_turn(&mut row, line);
        recent.push(row);
    }
    recent
}

fn simulated_parts(cfg: &Value, v: &Value, body: &str) -> R<Vec<String>> {
    let max = if cfg["merge_enabled"] == true {
        cfg["merge_max_messages"].as_u64().unwrap_or(8) as usize
    } else {
        1
    };
    let parts: Vec<_> = match v.get("parts") {
        Some(p) => p
            .as_array()
            .filter(|arr| !arr.is_empty() && arr.len() <= max)
            .ok_or("请核对本群的合并条数上限")?
            .iter()
            .map(|line| line.as_str().unwrap_or("").trim().to_owned())
            .collect(),
        None => vec![body.to_owned()],
    };
    if parts.iter().any(|s| {
        s.is_empty() || s.chars().any(char::is_control) || s.contains(['\u{2028}', '\u{2029}'])
    }) || parts.join(" ").chars().count() > 2000
    {
        return Err("每条模拟消息须为非空单行文字，合计不超过 2000 字".into());
    }
    Ok(parts)
}

pub fn decision(v: &Value, chat: &str) -> Value {
    let mut out = json!({"time":chrono::Utc::now().to_rfc3339(),"chat":chat,"self_mention":v["self_mention"]==true});
    for key in [
        "self_quote",
        "topic_public",
        "topic_join",
        "topic_kind",
        "topic_evidence",
        "topic_candidate",
        "topic_subject",
        "topic_review_detail",
        "topic_limited",
        "topic_observed",
        "score",
        "threshold",
        "mode_label",
        "decision",
        "lane",
        "limited",
        "context_stage",
        "context_age",
        "topic",
        "addressee",
        "source",
        "confidence",
        "followup",
        "reason",
        "hits",
        "sender",
        "message",
        "parts",
        "merge_wait_ms",
        "merge_target_ms",
        "greeting_fallback",
        "merge_reason",
        "task_topic",
        "task_goal",
        "task_constraints",
        "skill_id",
        "skill_status",
        "skill_run_id",
        "image_request",
        "visual_thread",
        "visual_row_uid",
        "visual_anchor",
        "continuity_kind",
        "recall",
        "semantic_candidate",
        "semantic_reason",
        "session_state",
        "session_reason",
        "help_request",
        "cooldown_kind",
        "cooldown_seconds",
        "cooldown_remaining",
        "recent_per_minute",
        "session_expires_at",
        "session_ttl",
        "require_quote",
        "isolated_sender",
        "room_limited",
        "atmosphere_reason",
    ]
    .into_iter()
    .chain(threads::METRICS.iter().copied())
    {
        if let Some(value) = v.get(key) {
            out[key] = value.clone();
        }
    }
    out
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unrequested_failed_visual_skill_never_prompts_a_public_retry() {
        let root = json!({"decision":"reply","lane":"active","skill_id":"image-understanding",
            "skill_status":"failed","addressee":"unclear","session_state":"started","score":85,"reply":"请重新发一下"});
        let mut v = root.clone();
        suppress_unsolicited_fallback(&mut v);
        assert_eq!(v["decision"], "silent");
        assert_eq!(v["reply"], "");
        assert_eq!(v["session_state"], "idle");
        for (k, val) in [
            ("self_mention", json!(true)),
            ("self_quote", json!(true)),
            ("image_request", json!(true)),
            ("lane", json!("passive")),
            ("skill_status", json!("success")),
        ] {
            let mut v = root.clone();
            v[k] = val;
            suppress_unsolicited_fallback(&mut v);
            assert_eq!(v["decision"], "reply");
        }
    }
    #[tokio::test]
    async fn verified_quote_is_one_direct_turn_despite_another_thread_and_all_rate_limits() {
        let models = crate::models::Models::offline(std::path::PathBuf::new());
        let rule = crate::store::Rule {
            chat: "演练群".into(),
            self_name: "青禾".into(),
            ..Default::default()
        };
        let mut cfg = json!({"threshold":100,"semantic":true,"parallel_limit":1,"atmosphere_enabled":true,
            "min_interval_seconds":3600,"hourly_limit":1,"streak_limit":1,"passive_min_interval_seconds":3600,
            "passive_hourly_limit":1,"passive_streak_limit":1,"dynamic_cooldown":true,"busy_messages":1});
        let rows = vec![
            json!({"sender":"甲","is_self_message":false,"age_seconds":5,"text":"@青禾 你说呢","id":42,
                "decision":"reply","delivery":"confirmed","lane":"direct","addressee":"assistant","session_state":"started"}),
            json!({"sender":"","is_self_message":true,"age_seconds":3,"text":"我觉得周一行","reply_to":42,"lane":"direct"}),
        ];
        for body in ["为什么", "@青禾 为什么", "@其他人 为什么"] {
            let newest = json!({"kind":"text","sender":"乙","text":body,"quoted_target":"青禾","quote_text":"建议早上出发"});
            let mut input = json!({"sender":"乙","text":body,"chat":rule.chat,"self_mention":rule.self_name,
                "quoted_target":newest["quoted_target"],"parts":[body]});
            threads::prepare(
                &mut cfg,
                &mut input,
                &rows,
                threads::Source::Live { adjacent: false },
            );
            assert_eq!(input["parallel_full"], true);
            assert_eq!(input["atmosphere"], "busy");
            let mut unbound = input.clone();
            bind_native_quote(&crate::store::Rule::default(), &newest, &mut unbound);
            assert!(unbound["quote_text"].is_null());
            input["recent"] = json!(rows);
            bind_native_quote(&rule, &newest, &mut input);
            assert_eq!(input["recent"], json!([]));
            assert_eq!(input["quote_text"], "建议早上出发");
            let mut out = conversation::classify(&models, &cfg, &input).await;
            pacing::apply(&cfg, &input, &mut out, (0, 999, 999), 999);
            threads::apply(&cfg, &input, &mut out);
            assert_eq!(out["decision"], "reply", "{out}");
            assert_eq!(out["self_mention"], true);
            assert_eq!(out["self_quote"], true);
            assert_eq!(out["lane"], "direct");
            assert_eq!(out["sender"], "乙");
            assert_eq!(out["message"], body);
            assert_eq!(out["cooldown_seconds"], 0);
            assert_eq!(out["limited"], false);
            assert_ne!(out["room_limited"], true);
            assert_eq!(out["semantic_candidate"], false);
            let record = decision(&out, &rule.chat);
            assert_eq!(record["self_quote"], true);
            assert!(!record.to_string().contains("建议早上出发"));
        }
    }

    #[tokio::test]
    async fn photo_first_preserves_an_adjacent_confirmed_exchange_and_later_visual_replies() {
        let cfg = json!({"followup_seconds":120,"session_seconds":180,"threshold":100,
            "image_capture":true,"image_analyze":true,"image_casual":true,"semantic":false});
        let rule = crate::store::Rule {
            chat: "图片顺序演练".into(),
            self_name: "蒲草".into(),
            policy: cfg.clone(),
            ..Default::default()
        };
        let at = |seconds| (chrono::Utc::now() - chrono::Duration::seconds(seconds)).to_rfc3339();
        let mut recent = json!({"items":[
            {"chat":rule.chat,"time":at(12),"kind":"sent","text":"刚忙完","reply_to":11,"lane":"direct"},
            {"chat":rule.chat,"time":at(17),"id":11,"kind":"received","text":"@蒲草 忙啥","sender":"青鸟",
             "delivery":"confirmed","decision":"reply","lane":"direct","addressee":"assistant"}
        ]});
        let uid = format!("rc_{}", "c".repeat(64));
        let question = json!({"kind":"text","sender":"青鸟","text":"看这是啥",
            "image_context":{"uid":uid,"index":2,"position":"before","sender":"青鸟","verified":true,"single":true}});
        let mut transcript = vec![
            json!({"kind":"text","text":"@蒲草 忙啥"}),
            json!({"kind":"text","text":"刚忙完","own":true}),
            json!({"kind":"image","text":"[图片]","sender":""}),
            question.clone(),
        ];
        for (path, key, changed) in [
            (2, "own", json!(true)),
            (2, "sender", json!("其他群友")),
            (2, "quoted_target", json!("原作者")),
            (2, "kind", json!("text")),
            (3, "sender", json!("其他群友")),
            (
                3,
                "image_context",
                json!({"position":"before","sender":"青鸟","uid":uid}),
            ),
            (
                3,
                "image_context",
                json!({"position":"before","sender":"青鸟","uid":uid,"verified":true,"index":1}),
            ),
            (
                3,
                "image_context",
                json!({"position":"before","sender":"青鸟","uid":uid,"verified":true,"index":2,"blocked":true}),
            ),
        ] {
            let mut broken = transcript.clone();
            broken[path][key] = changed;
            assert_eq!(
                live_policy(&rule, &recent, &broken)["followup_seconds"],
                0,
                "{key}"
            );
        }
        let models = crate::models::Models::offline(std::path::PathBuf::new());
        for (step, body) in ["看这是啥", "他头上是啥", "你确定吗"]
            .into_iter()
            .enumerate()
        {
            let rows = history_for(&rule.chat, &recent);
            let mut policy = live_policy(&rule, &recent, &transcript);
            assert_eq!(policy, cfg);
            let mut input = transcript.last().unwrap().clone();
            input["self_mention"] = json!(rule.self_name);
            input["chat"] = json!(rule.chat);
            input["image_request"] = json!(crate::multichat::photo_question(&rule, &input));
            threads::prepare(
                &mut policy,
                &mut input,
                &rows,
                threads::Source::Live { adjacent: true },
            );
            let mut out = conversation::classify(&models, &policy, &input).await;
            threads::apply(&policy, &input, &mut out);
            assert_eq!(out["decision"], "reply", "{body} {out}");
            assert_eq!(out["lane"], "passive", "{body} {out}");
            assert_eq!(out["followup"], true);
            if step == 0 {
                assert_eq!(out["continuity_kind"], "image");
                // Only the successful, exact picture skill grants this key.
                out["visual_row_uid"] = json!(uid);
            } else {
                assert_eq!(out["visual_thread"], true);
                assert_eq!(out["visual_row_uid"], uid);
            }
            let Some(next) = ["他头上是啥", "你确定吗"].get(step) else {
                break;
            };
            let mut saved = decision(&out, &rule.chat);
            let id = 12 + step;
            let echo = ["是张游戏截图", "头上戴着帽子"][step];
            let age = [7, 3][step];
            saved["time"] = json!(at(age + 1));
            saved["kind"] = json!("received");
            saved["id"] = json!(id);
            saved["text"] = json!(body);
            saved["sender"] = json!("青鸟");
            saved["delivery"] = json!("confirmed");
            let items = recent["items"].as_array_mut().unwrap();
            items.insert(0, saved);
            items.insert(0,json!({"chat":rule.chat,"time":at(age),"kind":"sent","text":echo,"reply_to":id,"lane":"passive"}));
            transcript.push(json!({"kind":"text","own":true,"text":echo}));
            transcript.push(json!({"kind":"text","sender":"青鸟","text":next}));
        }
    }
    #[test]
    fn followup_requires_an_adjacent_confirmed_reply_in_the_same_chat() {
        let rule = crate::store::Rule {
            chat: "测试群".into(),
            policy: json!({"followup_seconds":120,"threshold":38}),
            ..Default::default()
        };
        let recent = json!({"items":[
            {"chat":"测试群","kind":"snapshot"},
            {"chat":"测试群","kind":"sent","text":"第一步"},
            {"chat":"测试群","kind":"received","text":"怎么做","sender":"甲"}
        ]});
        let reply = json!({"kind":"text","own":null,"sender":"","text":"第一步"});
        let question = json!({"kind":"text","sender":"甲","text":"再具体点"});
        let rows = [reply.clone(), question.clone()];
        assert_eq!(live_policy(&rule, &recent, &rows), rule.policy);
        let disabled = json!({"followup_seconds":0,"threshold":38});
        let other = json!({"kind":"text","sender":"乙","text":"那我呢"});
        assert_eq!(
            live_policy(&rule, &recent, &[reply.clone(), other]),
            disabled
        );
        assert_eq!(live_policy(&rule, &recent, &rows[1..]), disabled);
        for interruption in [
            json!({"kind":"text","text":"乙的插话"}),
            json!({"kind":"text","text":"第一步","sender":"乙","own":null}),
            json!({"kind":"text","text":"第一步","own":false}),
            json!({"kind":"image","text":"第一步"}),
            json!({"kind":"text","text":"第一步 ","own":true}),
        ] {
            let changed = [reply.clone(), interruption, question.clone()];
            assert_eq!(live_policy(&rule, &recent, &changed), disabled);
        }
        let original = json!({"kind":"text","text":"怎么做","sender":"甲"});
        let full = [original, reply.clone(), question.clone()];
        assert_eq!(live_policy(&rule, &recent, &full), rule.policy);
        for prior in [
            json!({"kind":"text","text":"乙的另一个问题"}),
            json!({"kind":"text","text":"怎么做","sender":"乙"}),
            json!({"kind":"text","text":"第一步","sender":""}),
        ] {
            let hidden = [prior, reply.clone(), question.clone()];
            assert_eq!(live_policy(&rule, &recent, &hidden), disabled);
        }
        let mut changed = recent.clone();
        changed["items"][1]["chat"] = json!("其他群");
        assert_eq!(live_policy(&rule, &changed, &rows), disabled);
        changed["items"][1]["chat"] = json!("测试群");
        changed["items"][1]["kind"] = json!("draft");
        assert_eq!(live_policy(&rule, &changed, &rows), disabled);
        assert_eq!(rule.policy["followup_seconds"], 120);
    }

    #[test]
    fn followup_compares_the_entire_confirmed_text() {
        let rule = crate::store::Rule {
            chat: "测试群".into(),
            policy: json!({"followup_seconds":30}),
            ..Default::default()
        };
        let prefix = "文".repeat(1000);
        let body = format!("{prefix}末尾");
        let recent = json!({"items":[{"chat":"测试群","kind":"sent","text":body}]});
        let mut rows = [
            json!({"kind":"text","text":body,"own":true}),
            json!({"kind":"text","sender":"甲","text":"然后呢"}),
        ];
        assert_eq!(live_policy(&rule, &recent, &rows), rule.policy);
        rows[0]["text"] = json!(prefix);
        assert_eq!(live_policy(&rule, &recent, &rows)["followup_seconds"], 0);
    }

    #[tokio::test]
    async fn capture_both_streaks_before_recording_the_next_question() {
        let dir = tempfile::tempdir().unwrap();
        let store = crate::store::Store::init(dir.path().into()).unwrap();
        let cfg = json!({"streak_limit":1,"passive_streak_limit":2});
        let chat = "读书会";
        for (i, lane) in ["passive", "active", "direct", "passive", "direct"]
            .iter()
            .enumerate()
        {
            let id = format!("事件{i}");
            let counts = store
                .receive(chat.into(), Some((format!("追问{i}"), "甲".into())))
                .await
                .unwrap();
            let selected = if *lane == "passive" {
                counts.passive
            } else {
                counts.active
            };
            assert_eq!(restricted_lane(&cfg, lane, selected), None);
            store.note(chat.into(), "draft", id.clone()).await.unwrap();
            store
                .reserve_lane(id.clone(), chat.into(), &id, "auto", lane)
                .await
                .unwrap();
            store.finish(id.clone(), "confirmed", id).await.unwrap();
        }
        let counts = store
            .receive(chat.into(), Some(("继续".into(), "甲".into())))
            .await
            .unwrap();
        assert_eq!((counts.active.1, counts.active.2), (1, 1));
        assert_eq!((counts.passive.1, counts.passive.2), (2, 2));
        assert!(restricted_lane(&cfg, "active", counts.active).is_some());
        assert!(restricted_lane(&cfg, "passive", counts.passive).is_some());
        assert_eq!(restricted_lane(&cfg, "direct", counts.passive), None);
        // No answer to this inbound row: the next turn starts a fresh streak.
        let next = store
            .receive(chat.into(), Some(("新问题".into(), "乙".into())))
            .await
            .unwrap();
        assert_eq!((next.active.2, next.passive.2), (0, 0));
        assert_eq!((next.active.1, next.passive.1), (1, 2));
    }

    #[test]
    fn independent_lanes_never_limit_direct_mentions() {
        let topic_cfg = json!({"topic_mode":"auto","topic_hourly_limit":2});
        assert!(restricted_lane(&topic_cfg, "active", (900, 2, 0)).is_some());
        assert!(restricted_lane(&topic_cfg, "passive", (900, 2, 0)).is_none());
        assert!(restricted_lane(&topic_cfg, "direct", (0, 999, 999)).is_none());
        let cfg = json!({"hourly_limit":1,"streak_limit":1,"min_interval_seconds":60,"passive_hourly_limit":8,"passive_streak_limit":5,"passive_min_interval_seconds":0});
        assert!(restricted_lane(&cfg, "active", (2, 1, 1)).is_some());
        assert!(restricted_lane(&cfg, "passive", (2, 1, 1)).is_none());
        assert!(restricted_lane(&cfg, "passive", (2, 8, 1)).is_some());
        assert!(restricted_lane(&cfg, "direct", (0, 9999, 9999)).is_none());
    }
    #[test]
    fn enforce_nonzero_limits_and_pause() {
        let cfg = json!({"min_interval_seconds":10,"hourly_limit":4,"streak_limit":2});
        assert!(restricted(&cfg, (9, 0, 0)).is_some());
        assert!(restricted(&cfg, (10, 4, 0)).is_some());
        assert!(restricted(&cfg, (10, 0, 2)).is_some());
        assert!(restricted(&cfg, (10, 3, 1)).is_none());
        assert!(restricted(&json!({}), (0, 999, 999)).is_none());
        assert!(available(&json!({"allowed":true,"agent_enabled":true,"paused":true})).is_err());
        assert!(available(
            &json!({"allowed":true,"agent_enabled":true,"paused":false,"sender_enabled":true})
        )
        .is_err());
    }
}

#[cfg(test)]
mod session_tests {
    use super::*;
    #[test]
    fn visible_merged_exchange_and_unanswered_supplements_match_exactly() {
        let rule = crate::store::Rule {
            chat: "书友".into(),
            policy: json!({"followup_seconds":120}),
            ..Default::default()
        };
        let question = json!({"chat":"书友","kind":"received","text":"怎么 自动排版","parts":["怎么","自动排版"],"sender":"乙"});
        let sent = json!({"chat":"书友","kind":"sent","text":"先设置段落"});
        let mut visible = vec![
            json!({"kind":"text","text":"怎么"}),
            json!({"kind":"text","text":"自动排版"}),
            json!({"kind":"text","text":"再举个例子","sender":"乙"}),
        ];
        let pending = json!({"items":[question.clone()]});
        assert_eq!(live_policy(&rule, &pending, &visible), rule.policy);
        visible[0]["sender"] = json!("丙");
        assert_eq!(
            live_policy(&rule, &pending, &visible)["followup_seconds"],
            0
        );
        visible[0]["sender"] = json!("乙");
        visible.insert(2, json!({"kind":"text","text":"先设置段落","own":true}));
        let answered = json!({"items":[sent,question]});
        assert_eq!(live_policy(&rule, &answered, &visible), rule.policy);
        visible.remove(0);
        assert_eq!(
            live_policy(&rule, &answered, &visible)["followup_seconds"],
            0
        );
    }

    #[test]
    fn simulate_caps_parts_and_preserves_boundaries() {
        let config = json!({"merge_enabled":true,"merge_max_messages":2});
        let input = json!({"parts":["有个问题","可以用公式吗"]});
        let parts = simulated_parts(&config, &input, "可以用公式吗").unwrap();
        assert_eq!(parts.join(" "), "有个问题 可以用公式吗");
        assert!(simulated_parts(&json!({"merge_enabled":false}), &input, "末条").is_err());
        for wrong in [
            json!([]),
            json!(["a", "", "b"]),
            json!([0]),
            json!(["z".repeat(2001)]),
        ] {
            assert!(simulated_parts(&config, &json!({"parts":wrong}), "末条").is_err());
        }
    }
}
