//! Native group policy and dispatch. No desktop effects occur in this module.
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
    let allowed = scoped["sender_allowed"] == true;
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
        _ => restricted(cfg, counts),
    }
}

fn history_for(chat: &str, recent: &Value) -> Vec<Value> {
    let now = chrono::Utc::now().timestamp();
    let mut history:Vec<_>=recent["items"].as_array().into_iter().flatten()
        .filter(|item|item["chat"]==chat && matches!(text(item,"kind"),"received"|"sent"))
        .take(16)
        .filter_map(|item|{
            let age=now-chrono::DateTime::parse_from_rfc3339(text(item,"time")).ok()?.timestamp();
            if !(0..=86400).contains(&age){return None;}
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
    let mut turns = recent["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|row| row["chat"] == rule.chat && matches!(text(row, "kind"), "sent" | "received"));
    let latest = turns.next();
    // Qt often labels only the latest row. A repeated copy of our answer
    // must not hide an intervening message from another group member.
    let same_question = match transcript {
        [.., question, _, _] => turns.next().is_some_and(|r| {
            r["kind"] == "received"
                && question["kind"] == "text"
                && question["own"] != true
                && question["text"] == r["text"]
                && (text(question, "sender").is_empty() || question["sender"] == r["sender"])
        }),
        _ => true,
    };
    let adjacent = same_question
        && match (latest, transcript) {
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
    let policy = live_policy(rule, recent, transcript);
    let mut history = history_for(chat, recent);
    // Do not let the semantic model reconnect a visibly interrupted turn.
    if policy["followup_seconds"] != rule.policy["followup_seconds"]
        && history
            .last()
            .is_some_and(|last| last["is_self_message"] == true)
    {
        history.clear();
    }
    let input = json!({"chat":chat,"text":body,"sender":sender,"recent":history,"self_mention":binding,"policy":policy});
    let mut scoped = cfg.clone();
    scope::enrich(&mut scoped, &config(s)?, chat, sender, binding, body)?;
    if policy.get("followup_seconds").is_some() {
        scoped["followup_seconds"] = policy["followup_seconds"].clone();
    }
    let mut output = conversation::classify(&s.models, &scoped, &input).await;
    if recheck && output["self_mention"] != true {
        output["decision"] = json!("silent");
        output["reason"] = json!("仅允许复核明确提及本人的消息");
    }
    if output["decision"] == "reply" {
        let lane = text(&output, "lane");
        let counts = if lane == "passive" {
            counts.passive
        } else {
            counts.active
        };
        if let Some(reason) = restricted_lane(&cfg, lane, counts) {
            output["decision"] = json!("silent");
            output["reason"] = json!(reason);
            output["limited"] = json!(true);
        } else {
            match conversation::generate(&s.models, &scoped, &input, &output).await {
                Ok(v) => {
                    output["reply"] = v["reply"].clone();
                    output["send_delay_seconds"] = v["send_delay_seconds"].clone();
                }
                Err(reason) => {
                    output["decision"] = json!("silent");
                    output["reason"] = json!(format!("生成失败，已停止投递。{reason}"));
                }
            }
        }
    }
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
    let rows = s.store.recent(chat.to_owned(), String::new(), 32).await?;
    let history = recent
        .as_array()
        .filter(|a| !a.is_empty())
        .cloned()
        .unwrap_or_else(|| history_for(chat, &rows));
    let input = json!({"chat":chat,"sender":name,"self_mention":r.self_name,"text":body,"recent":history,"evaluate_only":!generate});
    let mut output = conversation::classify(&s.models, &cfg, &input).await;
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
    let mut recent = vec![];
    if v["use_recent"] == true {
        let rows = s.store.recent(chat.to_string(), String::new(), 32).await?;
        recent = history_for(chat, &rows);
    } else if let Some(lines) = v["recent"].as_array() {
        for line in lines.iter().rev().take(6).rev() {
            recent.push(json!({"sender":text(line,"sender"),"text":text(line,"text").chars().take(500).collect::<String>(),"age_seconds":line["age_seconds"].as_u64().unwrap_or(0).min(86400),"is_self_message":line["is_self_message"]==true}));
        }
    }
    let mut cfg = merged(s, chat, policy).await?;
    scope::enrich(&mut cfg, &config(s)?, chat, sender, binding, body)?;
    let preview = v["preview"] == true;
    let mut input = json!({"chat":chat,"sender":sender,"text":body,"recent":recent,"self_mention":binding,"evaluate_only":v["semantic"]!=true,"classify_only":!preview});
    let judged = conversation::classify(&s.models, &cfg, &input).await;
    input["evaluate_only"] = json!(false);
    let mut result = decision(&judged, chat);
    if preview && judged["decision"] == "reply" {
        let reply = conversation::generate(&s.models, &cfg, &input, &judged).await?;
        result["preview_reply"] = reply["reply"].clone();
        result["send_delay_seconds"] = reply["send_delay_seconds"].clone();
    }
    Ok(result)
}

pub fn decision(v: &Value, chat: &str) -> Value {
    json!({"time":chrono::Utc::now().to_rfc3339(),"chat":chat,"score":v["score"],
        "threshold":v["threshold"],"mode_label":v["mode_label"],"decision":v["decision"],
        "lane":v["lane"],"limited":v["limited"],"context_stage":v["context_stage"],"context_age":v["context_age"],"topic":v["topic"],"addressee":v["addressee"],"source":v["source"],"confidence":v["confidence"],"followup":v["followup"],"reason":v["reason"],"hits":v["hits"],"self_mention":v["self_mention"]==true})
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
