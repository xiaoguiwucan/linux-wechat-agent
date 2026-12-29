//! Group-local decision telemetry and frequency gates. Simulation uses
//! exactly the same path with hypothetical elapsed time and no database writes.
use super::{restricted_lane, text};
use serde_json::{json, Value};

pub(super) fn apply(
    cfg: &Value,
    input: &Value,
    out: &mut Value,
    counts: (i64, i64, i64),
    traffic: i64,
) {
    let number = |key: &str, fallback: i64| cfg[key].as_i64().unwrap_or(fallback);
    let lane = text(out, "lane").to_owned();
    let base = number("min_interval_seconds", 0);
    let dynamic = cfg["dynamic_cooldown"] == true;
    // Busy groups take precedence over all ordinary public invitations. The
    // model may shorten a delay but can never grant a new hourly allowance.
    let (kind, required) = if lane == "direct" && out["self_mention"] == true {
        ("direct", 0)
    } else if lane == "passive" {
        ("passive", number("passive_min_interval_seconds", 0))
    } else if dynamic && traffic >= number("busy_messages_per_minute", 8) {
        (
            "busy",
            ((base * number("busy_cooldown_pct", 180) + 99) / 100).min(86400),
        )
    } else if dynamic
        && out["help_request"] == true
        && out["source"] == "semantic"
        && out["addressee"] == "group"
        && out["decision"] == "reply"
        && out["confidence"].as_f64().unwrap_or(0.)
            >= number("help_confidence_pct", 90) as f64 / 100.0
    {
        ("help", base.min(number("help_min_interval_seconds", 5)))
    } else {
        ("normal", base)
    };
    let remaining = if out["decision"] == "reply" {
        (required - counts.0.max(0)).max(0)
    } else {
        0
    };
    let mut limits = cfg.clone();
    limits["min_interval_seconds"] = json!(required);
    let limit = if out["decision"] == "reply" {
        restricted_lane(&limits, &lane, counts)
    } else {
        None
    };
    let parts = input["parts"]
        .as_array()
        .filter(|p| !p.is_empty())
        .cloned()
        .unwrap_or_else(|| vec![input["text"].clone()]);
    out["sender"] = input["sender"].clone();
    out["message"] = input["text"].clone();
    out["parts"] = json!(parts);
    out["merge_wait_ms"] = json!(input["merge_wait_ms"].as_u64().unwrap_or(0));
    for k in ["merge_reason", "merge_target_ms"] {
        if !input[k].is_null() {
            out[k] = input[k].clone();
        }
    }
    let task = cfg["task_enabled"] != false && !text(out, "task_goal").is_empty();
    out["cooldown_kind"] = json!(kind);
    out["cooldown_seconds"] = json!(required);
    out["cooldown_remaining"] = json!(remaining);
    out["recent_per_minute"] = json!(traffic);
    out["limited"] = json!(limit.is_some());
    if let Some(reason) = limit {
        out["decision"] = json!("silent");
        out["reason"] = if reason == super::GAP {
            json!(format!("{reason}，还需等待 {remaining} 秒"))
        } else {
            json!(reason)
        };
        if (task || (out["help_request"] == true && number("pending_seconds", 300) > 0))
            && cfg["session_enabled"] == true
            && number("followup_seconds", 0) > 0
        {
            out["session_state"] = json!("pending");
            out["session_reason"] = json!("求助未答复，保留同一成员后续的补充信息");
        }
    }
    let follow = number("followup_seconds", 0);
    let social = number("session_seconds", 180);
    let reset = if cfg["time_decay"] == true {
        number("decay_reset_seconds", 1800)
    } else {
        86400
    };
    let timeout = match text(out, "session_state") {
        _ if cfg["session_enabled"] != true || follow <= 0 => 0,
        "started" | "engaged" | "pending" if task => number("task_seconds", 600),
        "started" | "engaged" => {
            if cfg["cross_topic"] == true {
                social.max(follow)
            } else {
                follow
            }
        }
        "pending" => number("pending_seconds", 300),
        _ => 0,
    }
    .min(reset);
    if timeout > 0 {
        out["session_ttl"] = json!(timeout);
        out["session_expires_at"] =
            json!((chrono::Utc::now() + chrono::Duration::seconds(timeout)).to_rfc3339());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn policy() -> Value {
        json!({"session_enabled":true,"followup_seconds":120,"min_interval_seconds":45,"hourly_limit":3,"streak_limit":2,
            "passive_min_interval_seconds":3,"passive_hourly_limit":10,"passive_streak_limit":8,"dynamic_cooldown":true,
            "help_confidence_pct":90,"help_min_interval_seconds":5,"busy_messages_per_minute":8,"busy_cooldown_pct":180})
    }
    fn query() -> Value {
        json!({"lane":"active","source":"semantic","decision":"reply","confidence":0.93,"addressee":"group","help_request":true})
    }
    fn run(cfg: &Value, mut d: Value, counts: (i64, i64, i64), traffic: i64) -> Value {
        apply(
            cfg,
            &json!({"sender":"青松","text":"哪位熟悉透视表"}),
            &mut d,
            counts,
            traffic,
        );
        d
    }
    #[test]
    fn urgent_group_help_only_shortens_the_gap() {
        let cfg = policy();
        let q = run(&cfg, query(), (6, 1, 1), 3);
        assert_eq!(q["decision"], "reply");
        assert_eq!(q["cooldown_kind"], "help");
        assert_eq!(q["cooldown_seconds"], 5);
        let early = run(&cfg, query(), (4, 1, 1), 3);
        assert_eq!(early["cooldown_remaining"], 1);
        assert_eq!(early["session_state"], "pending");
        for counts in [(6, 3, 0), (6, 1, 2)] {
            let v = run(&cfg, query(), counts, 3);
            assert_eq!(v["decision"], "silent");
            assert_eq!(v["limited"], true);
        }
        for (key, val) in [
            ("confidence", json!(0.89)),
            ("help_request", json!(false)),
            ("addressee", json!("other")),
            ("source", json!("score")),
        ] {
            let mut q = query();
            q[key] = val;
            let v = run(&cfg, q, (6, 1, 1), 3);
            assert_eq!(v["cooldown_kind"], "normal");
            assert_eq!(v["cooldown_remaining"], 39);
        }
    }
    #[test]
    fn busy_and_fixed_modes_do_not_change_direct_or_passive() {
        let mut cfg = policy();
        let busy = run(&cfg, query(), (46, 0, 0), 8);
        assert_eq!(busy["cooldown_kind"], "busy");
        assert_eq!(busy["cooldown_remaining"], 35);
        let d = run(
            &cfg,
            json!({"lane":"direct","decision":"reply","self_mention":true}),
            (0, 100, 100),
            90,
        );
        assert_eq!(d["decision"], "reply");
        assert_eq!(d["cooldown_seconds"], 0);
        let p = run(
            &cfg,
            json!({"lane":"passive","decision":"reply"}),
            (3, 4, 3),
            90,
        );
        assert_eq!(p["decision"], "reply");
        assert_eq!(p["cooldown_seconds"], 3);
        cfg["dynamic_cooldown"] = json!(false);
        assert_eq!(run(&cfg, query(), (6, 1, 1), 3)["decision"], "silent");
        assert_eq!(run(&cfg, query(), (45, 1, 1), 9)["decision"], "reply");
        cfg["dynamic_cooldown"] = json!(true);
        cfg["min_interval_seconds"] = json!(1);
        assert_eq!(run(&cfg, query(), (1, 1, 1), 3)["cooldown_seconds"], 1);
    }
}

#[cfg(test)]
mod clocks {
    use super::*;
    #[test]
    fn independent_task_and_pending_timers_obey_session_and_reset() {
        let mut cfg = json!({"session_enabled":true,"task_enabled":true,"followup_seconds":120,
            "task_seconds":660,"pending_seconds":300,"time_decay":true,"decay_reset_seconds":610});
        let ttl = |cfg: &Value, state: &str, task: &str| {
            let mut d =
                json!({"lane":"passive","decision":"reply","session_state":state,"task_goal":task});
            apply(cfg, &json!({"text":"继续"}), &mut d, (150, 0, 0), 1);
            d["session_ttl"].as_i64().unwrap_or(0)
        };
        assert_eq!(ttl(&cfg, "pending", ""), 300);
        assert_eq!(ttl(&cfg, "engaged", "编写文档"), 610);
        assert_eq!(ttl(&cfg, "closed", "编写文档"), 0);
        cfg["time_decay"] = json!(false);
        assert_eq!(ttl(&cfg, "pending", "编写文档"), 660);
        cfg["followup_seconds"] = json!(0);
        assert_eq!(ttl(&cfg, "pending", "编写文档"), 0);
    }
}
