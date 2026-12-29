//! The legacy planner scores text and produces a candidate. It never owns
//! the desktop. Only the Rust delivery transaction may submit a message.
use crate::{workspace::text, App};
use serde_json::{json, Value};
use std::time::Duration;
type R<T> = Result<T, String>;

async fn request(s: &App, input: Value) -> R<Value> {
    let read_only = !input["text"].is_string() || input["evaluate_only"] == true;
    let v = s
        .http
        .post(format!("{}/internal/workspace/plan", s.legacy))
        .timeout(Duration::from_secs(if read_only { 10 } else { 180 }))
        .json(&input)
        .send()
        .await
        .map_err(|_| "无法连接人格与评分服务")?
        .json::<Value>()
        .await
        .map_err(|_| "无法读取接话判定")?;
    if v["ok"] != true {
        return Err("人格策略暂时无法执行，已停止本次回复，请检查经典服务和模型".into());
    }
    Ok(v)
}
pub async fn settings(s: &App, chat: &str) -> R<Value> {
    if chat.chars().any(char::is_control) || chat.chars().count() > 128 {
        return Err("群名不正确".into());
    }
    request(s, json!({"chat":chat})).await
}
pub fn available(cfg: &Value) -> R<()> {
    if cfg["sender_enabled"] == true {
        return Err("经典发件器已启用，请先关闭".into());
    }
    if cfg["paused"] != false {
        return Err("原接话策略已暂停".into());
    }
    if cfg["agent_enabled"] != true {
        return Err("请先在经典控制台启用 Agent 人格".into());
    }
    if cfg["allowed"] != true {
        return Err("当前群不在原规则允许范围内".into());
    }
    Ok(())
}
pub fn interval(cfg: &Value) -> f64 {
    cfg["poll_interval_seconds"]
        .as_f64()
        .unwrap_or(5.)
        .clamp(1., 300.)
}
fn restricted(cfg: &Value, (elapsed, hourly, streak): (i64, i64, i64)) -> Option<&'static str> {
    let limit = |field: &str| cfg[field].as_i64().unwrap_or(0);
    if limit("min_interval_seconds") > 0 && elapsed < limit("min_interval_seconds") {
        Some("还未达到最短回复间隔")
    } else if limit("hourly_limit") > 0 && hourly >= limit("hourly_limit") {
        Some("已达到本群每小时回复上限")
    } else if limit("streak_limit") > 0 && streak >= limit("streak_limit") {
        Some("连续回复已达上限，跳过这条消息")
    } else {
        None
    }
}

pub async fn plan(
    s: &App,
    chat: &str,
    newest: &Value,
    self_name: &str,
    recent: &Value,
    counts: (i64, i64, i64),
    recheck: bool,
) -> R<Value> {
    let cfg = settings(s, chat).await?;
    available(&cfg)?;
    let sender = text(newest, "sender");
    let body = text(newest, "text");
    let binding = if !self_name.is_empty() {
        self_name
    } else {
        text(newest, "self_mention")
    };
    let now = chrono::Utc::now().timestamp();
    let mut history:Vec<_>=recent["items"].as_array().into_iter().flatten()
        .filter(|item|item["chat"]==chat && matches!(text(item,"kind"),"received"|"sent"))
        .take(16)
        .filter_map(|item|{
            let age=now-chrono::DateTime::parse_from_rfc3339(text(item,"time")).ok()?.timestamp();
            if !(0..=3600).contains(&age){return None;}
            Some(json!({"text":text(item,"text").chars().take(1000).collect::<String>(),
                "sender":text(item,"sender"),"is_self_message":item["kind"]=="sent","age_seconds":age}))
        }).collect();
    history.reverse();
    let input =
        json!({"chat":chat,"text":body,"sender":sender,"recent":history,"self_mention":binding});
    let limit = restricted(&cfg, counts);
    let check_mention = recheck || limit.is_some();
    if check_mention {
        let mut probe = input.clone();
        probe["evaluate_only"] = json!(true);
        let evaluated = request(s, probe).await?;
        if evaluated["self_mention"] != true || evaluated["decision"] != "reply" {
            let reason = limit.unwrap_or("仅允许复核明确提及本人的消息");
            return Ok(
                json!({"decision":"silent","reason":reason,"threshold":cfg["threshold"],
                "mode_label":cfg["mode_label"],"hits":[],"poll_interval_seconds":interval(&cfg)}),
            );
        }
    }
    let mut result = request(s, input).await?;
    if check_mention && result["self_mention"] != true {
        return Err("无法再次核实提及对象，已取消本次回复".into());
    }
    if !matches!(text(&result, "decision"), "reply" | "ignore" | "silent") {
        return Err("接话判定不完整，已停止本次回复".into());
    }
    result["checked_config"] = cfg;
    Ok(result)
}

pub fn decision(v: &Value, chat: &str) -> Value {
    json!({"time":chrono::Utc::now().to_rfc3339(),"chat":chat,"score":v["score"],
        "threshold":v["threshold"],"mode_label":v["mode_label"],"decision":v["decision"],
        "reason":v["reason"],"hits":v["hits"],"self_mention":v["self_mention"]==true})
}
#[cfg(test)]
mod tests {
    use super::*;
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
