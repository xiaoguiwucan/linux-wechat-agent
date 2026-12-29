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
        return Err("人格策略暂时无法执行，已停止本次回复，请检查策略服务和模型".into());
    }
    Ok(v)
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
    if chat.chars().any(char::is_control) || chat.chars().count() > 128 {
        return Err("群名不正确".into());
    }
    let mut input = json!({"chat":chat});
    if !policy.is_null() {
        input["policy"] = policy.clone();
    }
    request(s, input).await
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
    let mut cfg=request(s,json!({"chat":rule.chat,"policy":rule.policy,"check_sender":sender,"self_mention":rule.self_name})).await?;
    available(&cfg)?;
    let allowed = cfg.as_object_mut().and_then(|o| o.remove("sender_allowed")) == Some(json!(true));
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

fn priority(v: &Value, recheck: bool, limit: Option<&str>) -> bool {
    v["self_mention"] == true || (!recheck && limit == Some(GAP) && v["followup"] == true)
}

fn history_for(chat: &str, recent: &Value) -> Vec<Value> {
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
    history
}

// Only the newest inbound line is archived on each poll. A visible line
// between our reply and that message must interrupt the follow-up exception.
fn live_policy(rule: &crate::store::Rule, recent: &Value, transcript: &[Value]) -> Value {
    let mut policy = rule.policy.clone();
    if policy["followup_seconds"].as_u64().unwrap_or(0) == 0 {
        return policy;
    }
    // Compare the original sent body, not the truncated model context. Records
    // are newest first and "sent" is only inserted after a confirmed delivery.
    let latest = recent["items"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|row| row["chat"] == rule.chat && matches!(text(row, "kind"), "sent" | "received"));
    let adjacent = match (latest, transcript) {
        (Some(sent), [.., previous, _]) => {
            let sender = text(previous, "sender");
            sent["kind"] == "sent"
                && previous["kind"] == "text"
                && !text(sent, "text").is_empty()
                && previous["text"] == sent["text"]
                && (previous["own"].is_null() || previous["own"] == true)
                && (matches!(sender, "" | "我" | "自己" | "Me" | "You")
                    || sender.eq_ignore_ascii_case(&rule.self_name))
        }
        _ => false,
    };
    if !adjacent {
        // Apply to both the frequency probe and generation, without changing
        // the stored configuration used to recheck delivery.
        policy["followup_seconds"] = json!(0);
    }
    policy
}

pub async fn plan(
    s: &App,
    rule: &crate::store::Rule,
    newest: &Value,
    recent: &Value,
    counts: (i64, i64, i64),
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
    let history = history_for(chat, recent);
    let policy = live_policy(rule, recent, transcript);
    let input = json!({"chat":chat,"text":body,"sender":sender,"recent":history,"self_mention":binding,"policy":policy});
    let limit = restricted(&cfg, counts);
    let check_mention = recheck || limit.is_some();
    if check_mention {
        let mut probe = input.clone();
        probe["evaluate_only"] = json!(true);
        let evaluated = request(s, probe).await?;
        if !priority(&evaluated, recheck, limit) || evaluated["decision"] != "reply" {
            let reason = limit.unwrap_or("仅允许复核明确提及本人的消息");
            return Ok(
                json!({"decision":"silent","reason":reason,"threshold":cfg["threshold"],
                "mode_label":cfg["mode_label"],"hits":[],"poll_interval_seconds":interval(&cfg)}),
            );
        }
    }
    let mut result = request(s, input).await?;
    if check_mention && !priority(&result, recheck, limit) {
        return Err("无法再次核实接话条件，已取消本次回复".into());
    }
    if !matches!(text(&result, "decision"), "reply" | "ignore" | "silent") {
        return Err("接话判定不完整，已停止本次回复".into());
    }
    result["checked_config"] = cfg;
    Ok(result)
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
    let mut recent = vec![];
    if v["use_recent"] == true {
        let rows = s.store.recent(chat.to_string(), String::new(), 32).await?;
        recent = history_for(chat, &rows);
    } else if let Some(lines) = v["recent"].as_array() {
        for line in lines.iter().rev().take(6).rev() {
            recent.push(json!({"sender":text(line,"sender"),"text":text(line,"text").chars().take(500).collect::<String>(),"age_seconds":line["age_seconds"].as_u64().unwrap_or(0).min(3600),"is_self_message":line["is_self_message"]==true}));
        }
    }
    let result=request(s,json!({"chat":chat,"sender":sender,"text":body,"recent":recent,"self_mention":binding,"policy":policy,"evaluate_only":v["semantic"]!=true,"classify_only":true})).await?;
    Ok(decision(&result, chat))
}

pub fn decision(v: &Value, chat: &str) -> Value {
    json!({"time":chrono::Utc::now().to_rfc3339(),"chat":chat,"score":v["score"],
        "threshold":v["threshold"],"mode_label":v["mode_label"],"decision":v["decision"],
        "source":v["source"],"confidence":v["confidence"],"followup":v["followup"],"reason":v["reason"],"hits":v["hits"],"self_mention":v["self_mention"]==true})
}
#[cfg(test)]
mod tests {
    use super::*;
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

    #[test]
    fn followup_only_skips_short_delay() {
        let cfg = json!({"min_interval_seconds":45,"hourly_limit":12,"streak_limit":2});
        let followup = json!({"followup":true});
        assert!(priority(&followup, false, restricted(&cfg, (2, 1, 1))));
        assert!(!priority(&followup, true, restricted(&cfg, (2, 1, 1))));
        for counts in [(2, 12, 1), (2, 1, 2)] {
            let limit = restricted(&cfg, counts);
            assert!(!priority(&followup, false, limit));
            assert!(priority(&json!({"self_mention":true}), false, limit));
        }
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
