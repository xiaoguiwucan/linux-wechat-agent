//! An optional second chance for public discussion only. It can never
//! promote a message to a direct or passive turn or override a model veto.
use super::{pacing, text, threads, App};
use crate::conversation::{offer, topic};
use serde_json::{json, Value};

fn enabled(cfg: &Value) -> bool {
    matches!(text(cfg, "topic_mode"), "auto" | "observe")
        && cfg["quote_mode"] != "off"
        && cfg["natural_chat"] == true
        && cfg["semantic"] == true
        && cfg["atmosphere_enabled"] == true
        && cfg["enabled"] != false
        && cfg["auto_reply_enabled"] == true
}

pub(super) fn require_quote(cfg: &Value, decision: &mut Value) {
    if decision["topic_join"] == true
        || (enabled(cfg)
            && cfg["topic_mode"] == "auto"
            && decision["lane"] == "active"
            && decision["decision"] == "reply"
            && decision["image_request"] != true)
    {
        decision["require_quote"] = json!(true);
    }
}

fn blocked(cfg: &Value, body: &str, sent: &[(i64, String)]) -> Option<&'static str> {
    let gap = cfg["topic_gap_minutes"].as_i64().unwrap_or(10).clamp(5, 60) * 60;
    let cap = cfg["topic_hourly_limit"].as_u64().unwrap_or(5).clamp(1, 6);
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
        || input["image_context"].is_object()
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
    let Some(candidate) = topic::candidate(cfg, input, out, history) else {
        return;
    };
    out["topic_candidate"] = candidate["kind"].clone();
    let mut probe = out.clone();
    probe["decision"] = json!("reply");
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
        if let Some(reason) = blocked(cfg, text(input, "text"), &entries) {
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
        offer::Outcome::Silent => out["reason"] = json!("群友正在聊，没有合适的新内容可补充"),
        offer::Outcome::Unavailable => out["reason"] = json!("未能确认适合跟话题，保持安静"),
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
