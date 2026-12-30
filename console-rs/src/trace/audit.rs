use super::*;
use crate::workspace::text;
use std::time::Duration;

// This projection deliberately excludes message bodies, raw model output,
// file paths, installed prompts and the source text of a memory.
pub(super) fn meta(d: &Value, seq: i64) -> Value {
    let mut m = json!({"decision_seq":seq});
    for key in [
        "lane",
        "session_state",
        "session_reason",
        "reason",
        "score",
        "threshold",
        "followup",
        "image_request",
        "quote_target",
        "skill_id",
        "skill_status",
        "continuity_kind",
        "self_mention",
        "self_quote",
        "topic_join",
        "topic_observed",
        "topic_candidate",
        "topic_limited",
    ] {
        if let Some(v) = d.get(key).filter(|x| {
            x.is_boolean() || x.is_number() || x.as_str().is_some_and(|s| s.chars().count() <= 90)
        }) {
            if matches!(key, "reason" | "session_reason")
                && v.as_str().is_some_and(|s| {
                    s.contains("生成失败")
                        || s.contains("未投递。")
                        || s.contains("://")
                        || s.contains('\n')
                        || ["reply", "message"]
                            .iter()
                            .any(|k| !text(d, k).is_empty() && s.contains(text(d, k)))
                })
            {
                continue;
            }
            m[key] = v.clone();
        }
    }
    if d["recall"].is_object() {
        let mut kinds = std::collections::BTreeSet::new();
        for v in d["recall"]["items"].as_array().into_iter().flatten() {
            let k = text(v, "kind");
            if !k.is_empty()
                && k.len() <= 28
                && k.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
            {
                kinds.insert(k);
            }
        }
        m["recall_sources"] = json!(kinds);
        m["recall_count"] = json!(d["recall"]["count"].as_u64().unwrap_or(0));
    }
    m
}
fn message(code: &str) -> &'static str {
    match code {
        "image_skipped" => "已核对图文提问，接话策略跳过。请核对对话对象和评分",
        "image_unanswered" => "本轮图片未得到可核验的答复，请查看图片分析及投递",
        "followup_skipped" => "同一成员近期对话未续接，请核对语义判断和限频",
        "direct_timeout" => "明确 @ 超过本群等待时间仍未确认送达，请核对投递，勿重复发送",
        "vision_slow" => "视觉处理超过本群提醒阈值，请查看排队和推理耗时",
        "recall_failed" => "记忆读取异常或只读取到部分来源，本轮已降级",
        "delivery_uncertain" => "微信投递未确认，请先核对回显，不自动重发",
        "duplicate_blocked" => "重复任务已拦截，没有再次提交",
        _ => "请核对本轮接话记录",
    }
}
pub(crate) fn warn(chat: &str, sender: &str, code: &str, ms: u64) {
    super::record(
        chat,
        sender,
        "audit",
        "warn",
        message(code),
        ms,
        json!({"code":code}),
    );
}
pub(crate) fn decision(r: &Rule, sender: &str, d: &Value, seq: i64, elapsed: u64) {
    let reply = d["decision"] == "reply";
    let summary = if d["topic_observed"] == true {
        "仅观察，适合顺着话题接一句，未发送"
    } else if d["topic_join"] == true && reply {
        "群里正在讨论同一话题，准备简短接话"
    } else if !reply {
        "本轮策略未触发回复"
    } else if d["self_quote"] == true {
        "已确认微信原生引用本人，直接回复"
    } else if d["self_mention"] == true {
        "已确认 @本人，直接回复"
    } else if d["followup"] == true {
        "已承接同一成员的追问"
    } else {
        "已触发本群回复策略"
    };
    super::record(
        &r.chat,
        sender,
        "decision",
        if reply { "ok" } else { "skip" },
        summary,
        elapsed,
        meta(d, seq),
    );
    if r.mode != "auto" || d["decision"] == "ignore" {
        return;
    }
    if !reply && d["image_request"] == true {
        warn(&r.chat, sender, "image_skipped", elapsed);
    } else if !reply
        && (d["followup"] == true
            || (d["context_stage"] == "strong" && d["addressee"] == "assistant"))
    {
        warn(&r.chat, sender, "followup_skipped", elapsed);
    } else if d["image_request"] == true && d["skill_status"] != "success" {
        warn(&r.chat, sender, "image_unanswered", elapsed);
    }
    if d["recall"]["status"] == "unavailable"
        || d["recall"]["partial"] == true
        || d["recall"]["warning"].is_string()
    {
        warn(
            &r.chat,
            sender,
            "recall_failed",
            d["recall"]["elapsed_ms"].as_u64().unwrap_or(0),
        );
    }
}
pub(crate) fn delivered(chat: &str, sender: &str, native: bool, ms: u64) {
    let (detail, kind) = if native {
        ("微信已回显原生引用和正文", "native_quote_echo")
    } else {
        ("微信已回显回复正文", "desktop_echo")
    };
    super::record(
        chat,
        sender,
        "delivery",
        "ok",
        detail,
        ms,
        json!({"confirmed_by":kind}),
    );
}
// Expiring the alert timer never cancels generation or resubmits a reply.
pub(crate) async fn watch<F: std::future::Future>(
    rule: &Rule,
    sender: &str,
    start: Instant,
    direct: bool,
    job: F,
) -> F::Output {
    if !direct
        || rule.mode != "auto"
        || rule.policy["missed_alerts"] == false
        || rule.policy["trace_enabled"] == false
    {
        return job.await;
    }
    let max = Duration::from_secs(
        rule.policy["reply_alert_seconds"]
            .as_u64()
            .unwrap_or(45)
            .clamp(5, 180),
    );
    tokio::pin!(job);
    tokio::select! {
        biased;
        value=&mut job=>value,
        _=tokio::time::sleep(max.saturating_sub(start.elapsed()))=>{
            warn(&rule.chat,sender,"direct_timeout",start.elapsed().as_millis()as u64);
            job.await
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn no_transcripts_credentials_or_raw_recall_in_trace() {
        let d = json!({"reply":"sensitive","message":"sensitive","session_reason":"sensitive","reason":"未投递。sensitive","quote_target":"甲",
        "recall":{"count":2,"items":[{"kind":"image","content":"sensitive"},{"kind":"image","url":"sensitive"}]}});
        let m = meta(&d, 13);
        assert!(!m.to_string().contains("sensitive"));
        assert_eq!(m["recall_sources"], json!(["image"]));
        assert_eq!(m["decision_seq"], 13);
    }
    #[tokio::test]
    async fn an_expired_alert_does_not_cancel_or_replay_the_operation() {
        let r = Rule {
            chat: "过期提醒用例".into(),
            mode: "auto".into(),
            policy: json!({"reply_alert_seconds":5}),
            ..Default::default()
        };
        let mut count = 0;
        let result = watch(
            &r,
            "测试",
            Instant::now() - Duration::from_secs(7),
            true,
            async {
                count += 1;
                tokio::time::sleep(Duration::from_millis(35)).await;
                52
            },
        )
        .await;
        assert_eq!(result, 52);
        assert_eq!(count, 1);
    }
}
