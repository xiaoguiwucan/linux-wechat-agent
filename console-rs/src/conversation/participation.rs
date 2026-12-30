//! Only aggregate signals cross thread boundaries. No chat partner's text
//! or interest keywords are copied to the speaker's private context.
use super::*;

fn similar(a: &str, b: &str) -> bool {
    let a = a.trim();
    let b = b.trim();
    !a.is_empty() && !b.is_empty() && (a == b || language::shares_topic(a, b))
}

fn topic(cfg: &Value, body: &str) -> bool {
    let message = body.to_lowercase();
    text(cfg, "topic_interest")
        .split([',', '，', '、', '\n', ';', '；'])
        .map(str::trim)
        .filter(|s| s.chars().count() >= 2)
        .any(|s| message.contains(&s.to_lowercase()))
}
pub(crate) fn signals(cfg: &Value, input: &mut Value, history: &[Value]) {
    if cfg["natural_chat"] != true {
        return;
    }
    let body = text(input, "text");
    let sender = text(input, "sender");
    if body.is_empty() || sender.is_empty() {
        return;
    }
    let topic = topic(cfg, body);
    let last = history.iter().rev().find(|m| m["is_self_message"] == true);
    let quiet = number(cfg, "quiet_minutes", 30) * 60;
    let waited = last
        .or_else(|| history.first())
        .is_some_and(|m| m["age_seconds"].as_u64().is_some_and(|n| n >= quiet));
    let mut earlier = false;
    let mut answered = false;
    for r in history.iter().rev().take(20).rev() {
        let line = text(r, "text");
        if number(r, "age_seconds", u64::MAX) > 180 || line.is_empty() {
            continue;
        }
        if text(r, "sender") == sender && language::question(line) && similar(body, line) {
            earlier = true;
            answered = false;
        } else if earlier
            && text(r, "sender") != sender
            && (r["is_self_message"] == true || !text(r, "sender").is_empty())
            && !language::question(line)
            && line.chars().count() >= 4
            && similar(body, line)
        {
            answered = true;
        }
    }
    input["interest_match"] = json!(topic);
    input["long_absence"] = json!(waited);
    input["answered_nearby"] = json!(answered);
}
pub(super) fn adjust(cfg: &Value, input: &Value, out: &mut Value) {
    if cfg["natural_chat"] != true || out["lane"] != "active" || out["self_mention"] == true {
        return;
    }
    let s = text(input, "text");
    let public = language::public_help(s) || language::public(s) && language::question(s);
    if !public || s.contains(['@', '＠']) {
        return;
    }
    let mut add = |label: &str, delta: i64| {
        if delta == 0 {
            return;
        }
        out["score"] = json!(out["score"].as_i64().unwrap_or_default() + delta);
        if let Some(hits) = out["hits"].as_array_mut() {
            hits.push(json!({"name":label,"score":delta}));
        }
    };
    if input["answered_nearby"] == true {
        add(
            "已有同话题回答，减少重复建议",
            -(number(cfg, "answered_penalty", 20) as i64),
        );
    } else {
        if input["interest_match"] == true {
            add(
                "本群偏好的公开话题",
                number(cfg, "interest_bonus", 12) as i64,
            );
        }
        if input["long_absence"] == true && !matches!(text(input, "atmosphere"), "busy" | "pair") {
            add(
                "近期较少发言，适合回应公开提问",
                number(cfg, "quiet_bonus", 8) as i64,
            );
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn open_questions_get_contextual_points_but_direct_mentions_and_pairs_do_not() {
        let cfg = json!({"natural_chat":true,"topic_interest":"硬件，知识库、部署","quiet_minutes":30,"interest_bonus":12,"quiet_bonus":8});
        let mut q = json!({"text":"你们有没有个人知识库多项目共用的场景？","sender":"甲","atmosphere":"quiet"});
        signals(
            &cfg,
            &mut q,
            &[json!({"is_self_message":true,"age_seconds":1900})],
        );
        let mut d = json!({"score":30,"hits":[],"lane":"active"});
        adjust(&cfg, &q, &mut d);
        assert_eq!(d["score"], 50);
        d["lane"] = json!("direct");
        adjust(&cfg, &q, &mut d);
        assert_eq!(d["score"], 50);
        d["lane"] = json!("active");
        q["text"] = json!("@别人 你们知识库咋做？");
        adjust(&cfg, &q, &mut d);
        assert_eq!(d["score"], 50);
        q["text"] = json!("你们知识库咋做？");
        q["atmosphere"] = json!("pair");
        adjust(&cfg, &q, &mut d);
        assert_eq!(d["score"], 62);
    }
    #[test]
    fn answers_by_another_member_reduce_duplication_and_do_not_cross_threads() {
        let cfg = json!({"natural_chat":true,"topic_interest":"知识库","answered_penalty":20});
        let mut q = json!({"sender":"甲","text":"大家的知识库怎么部署？"});
        signals(
            &cfg,
            &mut q,
            &[
                json!({"sender":"甲","age_seconds":22,"text":"大家的知识库怎么部署？"}),
                json!({"sender":"乙","age_seconds":10,"text":"知识库部署在服务器上就行"}),
            ],
        );
        assert_eq!(q["answered_nearby"], true);
        let mut d = json!({"score":52,"hits":[],"lane":"active"});
        adjust(&cfg, &q, &mut d);
        assert_eq!(d["score"], 32);
        assert!(!q.to_string().contains("服务器"));
        assert!(!topic(&json!({"topic_interest":"白菜"}), "知识库"));
    }
}
