//! An optional second chance for public discussion only. It can never
//! promote a message to a direct or passive turn or override a model veto.
use super::{pacing, text, threads, App};
use crate::conversation::{offer, topic};
use serde_json::{json, Value};

pub(super) fn enabled(cfg: &Value) -> bool {
    matches!(text(cfg, "topic_mode"), "auto" | "observe")
        && cfg["quote_mode"] != "off"
        && cfg["natural_chat"] == true
        && cfg["semantic"] == true
        && cfg["atmosphere_enabled"] == true
        && cfg["enabled"] != false
        && cfg["auto_reply_enabled"] == true
}

// A gallery job can still be running when a standalone image becomes
// eligible. Respect the room's vision and planning timeouts, leaving time
// for the model and the final preflight within the 30 s freshness limit.
fn image_wait(cfg: &Value) -> std::time::Duration {
    let seconds = cfg["vision_wait_seconds"]
        .as_u64()
        .unwrap_or(45)
        .clamp(5, 90);
    let deadline = cfg["async_plan_timeout_seconds"]
        .as_u64()
        .unwrap_or(60)
        .clamp(10, 30);
    std::time::Duration::from_secs(seconds.min(deadline - 8))
}

// Resolve only this inbound item. Never use another speaker's latest
// upload, a guessed link destination or a previous article's body.
async fn image_evidence(cfg: &Value, input: &Value) -> Result<String, String> {
    let chat = text(input, "chat");
    let sender = text(input, "sender");
    let ctx = &input["image_context"];
    if ctx["single"] != true
        || ctx["verified"] != true
        || ctx["sender"] != sender
        || cfg["image_capture"] != true
        || cfg["image_analyze"] != true
    {
        return Err("图片未绑定".into());
    }
    let mut policy = cfg.clone();
    policy["image_context"] = ctx.clone();
    let group = crate::scope::group_id(chat)?;
    let settings = crate::vision::settings(chat, cfg)?;
    let (_, data, uid) = crate::photos::recent_image(chat, sender, &policy).await?;
    // The capture commit can precede registration of the gallery job.
    // Let that job claim the row. Never pay for a second inference.
    let mut hit = None;
    for ms in [0, 120, 260, 520, 1000] {
        if ms > 0 {
            tokio::time::sleep(std::time::Duration::from_millis(ms)).await;
        }
        crate::photos::confirm_context(chat, sender, ctx, &uid)?;
        hit = crate::photos::cached_reply(&group, &uid, &settings, &data).await;
        if hit.is_some() {
            break;
        }
    }
    let hit = hit.ok_or("未取得本图摘要")?;
    crate::photos::confirm_context(chat, sender, ctx, &uid)?;
    Ok(text(&hit, "description").to_string())
}

fn excerpt(kind: &str, row: &Value) -> String {
    let raw = match kind {
        "article" if !text(row, "share_title").trim().is_empty() => [
            text(row, "share_title"),
            text(row, "share_summary"),
            text(row, "share_source"),
        ]
        .into_iter()
        .filter(|s| !s.trim().is_empty())
        .collect::<Vec<_>>()
        .join(" · "),
        "folded" if row["share_verified"] == true && row["share_truncated"] != true => {
            text(row, "share_body").to_string()
        }
        "image" => text(row, "topic_evidence").to_string(),
        _ => return String::new(),
    };
    // Forwarded clips often append a URL, tracking code and an @-like
    // token. None is part of what the model needs to understand.
    let lower = raw.to_ascii_lowercase();
    let stop = ["https://", "http://", "www."]
        .iter()
        .filter_map(|p| lower.find(p))
        .min()
        .unwrap_or(raw.len());
    raw[..stop]
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(720)
        .collect()
}

pub(super) async fn prepare(cfg: &Value, input: &mut Value, row: &Value, simulated: bool) {
    let kind = if row["standalone_image"] == true {
        "image"
    } else if simulated && row["share_kind"].is_null() {
        text(row, "kind")
    } else {
        text(row, "share_kind")
    };
    if !matches!(kind, "article" | "image" | "folded") {
        input["review_public"] = json!(enabled(cfg) && input["multiple_turns"] != true);
        return;
    }
    input["topic_kind"] = json!(kind);
    if !enabled(cfg)
        || cfg[format!("topic_{kind}_enabled")] == false
        || cfg["sender_ambiguous"] == true
        || cfg["sender_allowed"] == false
        || !input["quoted_target"].is_null()
        || input["multiple_turns"] == true
        || input["parts"].as_array().is_some_and(|p| p.len() > 1)
    {
        return;
    }
    let evidence = if kind == "image" && !simulated {
        let started = std::time::Instant::now();
        let hit = tokio::time::timeout(image_wait(cfg), image_evidence(cfg, input)).await;
        let timed_out = hit.is_err();
        let description = hit.ok().and_then(Result::ok).unwrap_or_default();
        let ok = !description.is_empty();
        crate::trace::emit(
            text(input, "chat"),
            text(input, "sender"),
            "vision",
            if ok { "ok" } else { "skip" },
            if ok {
                "主动接话复用本图摘要"
            } else if timed_out {
                "本图识别等待超时，不补发过时的主动接话"
            } else {
                "未获得已核实的本图摘要，跳过主动接话"
            },
            started.elapsed().as_millis() as u64,
        );
        excerpt(kind, &json!({"topic_evidence":description}))
    } else {
        excerpt(kind, row)
    };
    if !evidence.is_empty() {
        input["topic_evidence"] = json!(evidence);
    }
}

pub(crate) fn trigger<'a>(v: &'a Value, body: &'a str) -> &'a str {
    v["topic_evidence"]
        .as_str()
        .filter(|s| !s.is_empty())
        .unwrap_or(body)
}

pub(super) fn require_quote(cfg: &Value, decision: &mut Value) {
    if decision["topic_join"] == true
        || (enabled(cfg)
            && cfg["topic_mode"] == "auto"
            && decision["lane"] == "active"
            && decision["decision"] == "reply")
    {
        decision["require_quote"] = json!(true);
    }
}

fn blocked(cfg: &Value, body: &str, sent: &[(i64, String)]) -> Option<&'static str> {
    let gap = cfg["topic_gap_minutes"].as_i64().unwrap_or(10).clamp(5, 60) * 60;
    let cap = cfg["topic_hourly_limit"].as_u64().unwrap_or(5).clamp(1, 5);
    let repeat = cfg["topic_repeat_minutes"]
        .as_i64()
        .unwrap_or(30)
        .clamp(10, 120)
        * 60;
    if sent.iter().filter(|(age, _)| *age < 3600).count() >= cap as usize {
        Some("本群最近一小时跟话题次数已满")
    } else if sent.iter().any(|(age, _)| *age < gap) {
        Some("刚主动聊过，先让群友聊")
    } else if sent
        .iter()
        .any(|(age, line)| *age < repeat && topic::related(body, line))
    {
        Some("刚聊过同一话题，不重复插话")
    } else {
        None
    }
}

pub(crate) async fn recheck(s: &App, chat: &str, cfg: &Value, body: &str) -> Result<(), String> {
    if !enabled(cfg) || cfg["topic_mode"] != "auto" || body.is_empty() {
        return Err("本群未开启低频接话".into());
    }
    if let Some(reason) = blocked(cfg, body, &s.store.topic_history(chat).await?) {
        return Err(reason.into());
    }
    Ok(())
}

pub(super) struct Budget {
    pub counts: (i64, i64, i64),
    pub traffic: i64,
    pub simulated: bool,
}

// Apply identical active and room limits before spending any model tokens.
// The ordinary pacing call then records the final session and rate metrics.
pub(super) async fn consider(
    s: &App,
    cfg: &Value,
    input: &Value,
    out: &mut Value,
    history: &[Value],
    budget: Budget,
) {
    if !enabled(cfg)
        || out["lane"] != "active"
        || out["decision"] != "silent"
        || input["multiple_turns"] == true
        || (input["image_context"].is_object() && input["topic_kind"] != "image")
        || !input["quoted_target"].is_null()
        || input["image_request"] == true
        || out["self_mention"] == true
        || out["followup"] == true
        || out["help_request"] == true
        || out["visual_thread"] == true
        || !text(out, "task_goal").is_empty()
        || out["addressee"] == "other"
    {
        return;
    }
    if !topic::is_public_line(cfg, input, out) {
        return;
    }
    out["topic_public"] = json!(true);
    if input["topic_kind"].is_string() {
        out["topic_kind"] = input["topic_kind"].clone();
        out["topic_evidence"] = input["topic_evidence"].clone();
    }
    let Some(candidate) = topic::candidate(cfg, input, out, history) else {
        return;
    };
    out["topic_candidate"] = candidate["kind"].clone();
    let mut probe = out.clone();
    probe["decision"] = json!("reply");
    probe["topic_join"] = json!(true);
    probe["addressee"] = json!("group");
    pacing::apply(cfg, input, &mut probe, budget.counts, budget.traffic);
    threads::apply(cfg, input, &mut probe);
    if probe["decision"] != "reply" {
        out["reason"] = probe["reason"].clone();
        out["topic_limited"] = json!(true);
        return;
    }
    if !budget.simulated {
        let Ok(entries) = s.store.topic_history(text(input, "chat")).await else {
            out["reason"] = json!("暂时无法核对本群接话次数，保持安静");
            return;
        };
        if let Some(reason) = blocked(cfg, trigger(input, text(input, "text")), &entries) {
            out["reason"] = json!(reason);
            out["topic_limited"] = json!(true);
            return;
        }
    }
    if input["evaluate_only"] == true {
        out["reason"] = json!("有可接的话题，未开启本次语义验证");
        return;
    }
    let verdict = offer::consider(&s.models, cfg, input, &candidate).await;
    apply(cfg, out, verdict, budget.simulated);
}

fn apply(cfg: &Value, out: &mut Value, verdict: offer::Outcome, preview: bool) {
    out["source"] = json!("semantic");
    match verdict {
        offer::Outcome::Declined { reason, confidence } => {
            out["confidence"] = json!(confidence);
            out["reason"] = json!(reason);
            if reason == offer::DIRECTED {
                out["topic_public"] = json!(false);
                out["addressee"] = json!("other");
                out.as_object_mut().unwrap().remove("topic_evidence");
            }
        }
        offer::Outcome::Silent => out["reason"] = json!("群友正在聊，没有合适的新内容可补充"),
        offer::Outcome::Unavailable => out["reason"] = json!("跟话题模型返回格式异常，未发送"),
        offer::Outcome::Failed(reason) => out["reason"] = json!(reason),
        offer::Outcome::Join {
            line,
            confidence,
            delay,
        } => {
            out["confidence"] = json!(confidence);
            out["addressee"] = json!("group");
            if cfg["topic_mode"] != "auto" {
                out["topic_observed"] = json!(true);
                out["reason"] = json!("仅观察，适合顺着话题接一句，未发送");
                if preview {
                    out["preview_reply"] = json!(line);
                }
                return;
            }
            out["topic_join"] = json!(true);
            out["decision"] = json!("reply");
            out["reply"] = json!(line);
            out["send_delay_seconds"] = json!(delay);
            out["reason"] = json!("主动跟话题，补充一句新内容");
            out["session_state"] = json!("idle");
            out["session_reason"] = json!("参与公开讨论，未开启个人连续对话");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn observe_never_becomes_a_draft_or_a_private_thread() {
        let cfg = json!({"topic_mode":"observe","natural_chat":true,"semantic":true,"atmosphere_enabled":true,"auto_reply_enabled":true});
        let mut d = json!({"lane":"active","decision":"silent"});
        let reply = || offer::Outcome::Join {
            line: "先看下峰值显存".into(),
            confidence: 0.95,
            delay: 1.2,
        };
        apply(&cfg, &mut d, reply(), false);
        assert!(enabled(&cfg));
        let mut no_quote = cfg.clone();
        no_quote["quote_mode"] = json!("off");
        assert!(!enabled(&no_quote));
        assert_eq!(d["decision"], "silent");
        assert_eq!(d["topic_observed"], true);
        assert!(!d.to_string().contains("峰值"));
        for key in [
            "natural_chat",
            "semantic",
            "atmosphere_enabled",
            "auto_reply_enabled",
            "enabled",
        ] {
            let mut c = cfg.clone();
            c[key] = json!(false);
            assert!(!enabled(&c));
        }
        let mut d = json!({"lane":"active","decision":"silent"});
        apply(&json!({"topic_mode":"auto"}), &mut d, reply(), false);
        assert_eq!(d["decision"], "reply");
        assert_eq!(d["topic_join"], true);
        assert_eq!(d["lane"], "active");
        assert_eq!(d["session_state"], "idle");
    }
    #[test]
    fn gallery_can_finish_after_the_old_nine_second_cutoff() {
        let live = json!({"vision_wait_seconds":45,"async_plan_timeout_seconds":60});
        assert!(image_wait(&live) > std::time::Duration::from_millis(12_306));
        assert_eq!(image_wait(&live).as_secs(), 22);
        assert_eq!(image_wait(&json!({"vision_wait_seconds":7})).as_secs(), 7);
        assert_eq!(
            image_wait(&json!({"async_plan_timeout_seconds":10})).as_secs(),
            2
        );
    }
    #[test]
    fn share_evidence_excludes_raw_links_and_unverified_folds() {
        let mut row = json!({"share_body":"昨日新书推介 https://example.invalid/a @登录名","share_truncated":false});
        assert!(excerpt("folded", &row).is_empty());
        row["share_verified"] = json!(true);
        assert_eq!(excerpt("folded", &row), "昨日新书推介");
        row["share_truncated"] = json!(true);
        assert!(excerpt("folded", &row).is_empty());
        assert_eq!(
            excerpt(
                "article",
                &json!({"share_title":"小城","share_summary":"小桥流水","share_source":"杂志"})
            ),
            "小城 · 小桥流水 · 杂志"
        );
    }
    #[test]
    fn pair_permission_cannot_bypass_room_limits_or_promote_private_context() {
        let cfg = json!({"topic_mode":"auto","topic_pair_enabled":true,"participation_pct":20});
        let mut input = json!({"atmosphere":"pair","atmosphere_messages":5,"participation_pct":0});
        let active =
            json!({"decision":"reply","lane":"active","topic_join":true,"addressee":"group"});
        let mut d = active.clone();
        threads::apply(&cfg, &input, &mut d);
        require_quote(&cfg, &mut d);
        assert_eq!(d["decision"], "reply");
        assert_eq!(d["require_quote"], true);
        input["participation_pct"] = json!(20);
        threads::apply(&cfg, &input, &mut d);
        assert_eq!(d["decision"], "silent");
        let mut d = json!({"topic_public":true,"topic_evidence":"仅供判断"});
        apply(
            &cfg,
            &mut d,
            offer::Outcome::Declined {
                reason: offer::DIRECTED,
                confidence: 0.98,
            },
            false,
        );
        assert_eq!(d["topic_public"], false);
        assert!(d["topic_evidence"].is_null());
        assert!(super::super::restricted_lane(&cfg, "active", (9999, 5, 0)).is_some());
        assert!(super::super::restricted_lane(&cfg, "direct", (0, 90, 90)).is_none());
    }
    #[test]
    fn hourly_gap_and_repeat_are_separate_rolling_limits() {
        let five: Vec<_> = (1..=5).map(|n| (n * 600, "窗外大雨".to_owned())).collect();
        assert!(blocked(&json!({}), "硬盘散热", &five[..4]).is_none());
        assert!(blocked(&json!({}), "硬盘散热", &five).is_some());
        let cfg = json!({"topic_hourly_limit":2});
        let now = "显卡的散热风扇一直在转";
        let other = "今天这雨好大";
        assert!(blocked(&cfg, now, &[(599, other.into())]).is_some());
        assert!(blocked(&cfg, now, &[(600, other.into())]).is_none());
        assert!(blocked(&cfg, now, &[(1799, now.into())]).is_some());
        assert!(blocked(&cfg, now, &[(1800, now.into())]).is_none());
        assert!(blocked(&cfg, now, &[(1800, other.into()), (3599, other.into())]).is_some());
        assert!(blocked(&cfg, now, &[(1800, other.into()), (3600, other.into())]).is_none());
    }
}
