//! Group-scoped configuration. No raw provider state or other group's
//! context is ever included in the public policy response.
use crate::workspace::text;
use rusqlite::{Connection, OpenFlags};
use serde_json::{json, Value};
type R<T> = Result<T, String>;

fn ro(file: &str) -> R<Option<Connection>> {
    let path = crate::runtime().join(file);
    if !path.exists() {
        return Ok(None);
    }
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|_| "无法打开群索引")?;
    Ok(Some(db))
}
pub fn group_id(title: &str) -> R<String> {
    identity(title).map(|(id, _)| id)
}

// A successfully paired room keeps the workspace id that owns its live
// messages and captured media. The immutable archive id remains an alias
// for prior settings, exclusions, owner identity and persona selection.
fn identity(title: &str) -> R<(String, String)> {
    identity_at(&crate::runtime(), title)
}

pub(crate) fn identity_at(root: &std::path::Path, title: &str) -> R<(String, String)> {
    if title.is_empty() {
        return Ok(Default::default());
    }
    let binding = crate::maintenance::binding(root, title).map_err(|_| "无法核对工作台群绑定")?;
    let id = imported_id(
        root,
        title,
        binding.as_ref().map_or("", |(s, _)| s.as_str()),
    )?;
    if let Some((bound, active)) = binding {
        if !active
            || (!bound.is_empty() && !id.is_empty() && id != bound)
            || crate::discovery::ambiguous(title)
        {
            return Err("群组身份与历史同步绑定不一致，已暂停合并".into());
        }
        return Ok((crate::maintenance::workspace_id(title), bound));
    }
    if !id.is_empty() || crate::discovery::ambiguous(title) {
        return Ok((id, String::new()));
    }
    crate::maintenance::active_id(root, title).map(|id| (id, String::new()))
}

fn imported_id(root: &std::path::Path, title: &str, bound: &str) -> R<String> {
    let Some(db) = crate::archive::open(root, "memory/wechat_memory.sqlite")? else {
        return Ok(String::new());
    };
    if !db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
            ["chats"],
            |r| r.get::<_, bool>(0),
        )
        .map_err(|_| "无法核对群目录")?
    {
        return Ok(String::new());
    }
    let mut q = db
        .prepare("SELECT username,is_group FROM chats WHERE trim(display_name)=? LIMIT 2")
        .map_err(|_| "群目录格式不兼容")?;
    let rows = q
        .query_map([title], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
        })
        .map_err(|_| "群目录暂不可用")?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| "群信息不完整")?;
    let id = match rows.as_slice() {
        [] => "",
        [(name, 1)] if !name.is_empty() => name.as_str(),
        _ => return Err("存在同名会话或目标不是微信群".into()),
    };
    let expected = if id.is_empty() { bound } else { id };
    if (expected.is_empty() && crate::archive::revoked_titles(&db)?.contains(title))
        || (!expected.is_empty() && !crate::archive::identity_ok(&db, title, expected))
    {
        return Err("最新归档的群身份未通过核对，已暂停合并".into());
    }
    Ok(id.to_string())
}
fn labels(v: &Value) -> impl Iterator<Item = &str> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::trim)
        .filter(|x| !x.is_empty())
}
pub fn merged(title: &str, policy: &Value, config: &Value) -> R<Value> {
    crate::store::validate_policy(policy)?;
    if title.chars().any(char::is_control) || title.chars().count() > 128 {
        return Err("群名不正确".into());
    }
    let (id, alias) = identity(title)?;
    let groups = &config["chat_reply_settings"];
    let specific = groups
        .get(&id)
        .filter(|_| !id.is_empty())
        .or_else(|| groups.get(&alias).filter(|_| !alias.is_empty()))
        .unwrap_or(&groups[title]);
    let use_global = specific["use_global"] != false;
    let a = &config["agent"];
    let f = &config["reply_sender"];
    let mode = policy["mode"]
        .as_str()
        .or_else(|| {
            if use_global {
                None
            } else {
                specific["reply_mode"].as_str()
            }
        })
        .or_else(|| a["reply_mode"].as_str())
        .unwrap_or("normal");
    let preset = &config["talk_modes"][mode];
    let threshold = (!use_global && mode == text(specific, "reply_mode"))
        .then(|| specific["threshold_override"].as_u64())
        .flatten()
        .or_else(|| preset["threshold"].as_u64())
        .unwrap_or(38);
    let mut names = labels(&a["aliases"]).map(str::to_owned).collect::<Vec<_>>();
    let name = text(a, "name");
    if !name.is_empty() && !names.iter().any(|n| n == name) {
        names.insert(0, name.to_owned())
    }
    let mut allow = labels(&f["allowed_chats"]).collect::<Vec<_>>();
    if let Some(gs) = groups.as_object() {
        allow.extend(
            gs.iter()
                .filter(|(_, v)| v["enabled"] != false)
                .map(|(k, _)| k.as_str()),
        );
    }
    let unresolved = alias.is_empty()
        && (id.is_empty() || crate::maintenance::is_workspace(&id))
        && [groups, &f["excluded_members_by_chat"]]
            .iter()
            .filter_map(|a| a.as_object())
            .flat_map(|o| o.keys())
            .any(|k| k.ends_with("@chatroom") && !crate::maintenance::is_workspace(k));
    let allowed = !unresolved
        && (allow.is_empty()
            || allow.contains(&title)
            || allow.contains(&id.as_str())
            || (!alias.is_empty() && allow.contains(&alias.as_str())));
    let styles = &config["style_personas"];
    let legacy = &config["style_clone"];
    let fallback = (legacy["chat_username"] == id
        || (!alias.is_empty() && legacy["chat_username"] == alias))
        && legacy["enabled"] == true
        && legacy["rewrite_enabled"] != false;
    let old_selected = styles["selected_by_chat"][&id]
        .as_str()
        .or_else(|| {
            styles["selected_by_chat"][&alias]
                .as_str()
                .filter(|_| !alias.is_empty())
        })
        .filter(|v| {
            !v.is_empty() && styles["enabled"] == true && styles["rewrite_enabled"] != false
        });
    let selected = policy["persona_id"]
        .as_str()
        .or(old_selected)
        .or_else(|| fallback.then(|| text(legacy, "person_key")))
        .unwrap_or_default();
    let style = !id.is_empty()
        && !selected.is_empty()
        && (policy.get("persona_id").is_some() || a["style_rewrite_enabled"] != false);
    let delay = |key: &str, default: f64| {
        (!use_global)
            .then(|| specific[key].as_f64())
            .flatten()
            .or_else(|| f[key].as_f64())
            .unwrap_or(default)
    };
    let mut result = json!({
        "ok":true,"mode":mode,"mode_label":preset["label"].as_str().unwrap_or(mode),"threshold":threshold,
        "configured":specific.is_object(),"use_global":use_global,"allowed":allowed,"enabled":specific["enabled"]!=false,
        "agent_enabled":a["enabled"]!=false,"agent_name":name,"aliases":names,"personality":text(a,"personality"),
        "style_enabled":style,"auto_reply_enabled":a["auto_reply_enabled"]==true,"sender_enabled":f["enabled"]==true,
        "paused":f["maintenance_paused"]==true,"poll_interval_seconds":f["poll_interval_seconds"].as_f64().unwrap_or(5.0),
        "send_delay_min_seconds":delay("send_delay_min_seconds",1.2),
        "send_delay_max_seconds":delay("send_delay_max_seconds",4.8),
        "semantic":false,"semantic_low":20,"semantic_high":64,"semantic_confidence_pct":75,"followup_seconds":0,"instruction":"",
        "passive_min_interval_seconds":0,"passive_hourly_limit":0,"passive_streak_limit":12,
        "address_check":true,"topic_check":true,"time_decay":true,"dynamic_delay":true,
        "decay_strong_seconds":30,"decay_recent_seconds":120,"decay_weak_seconds":600,"decay_reset_seconds":1800,
        "session_enabled":true,"session_seconds":180,"cross_topic":true,"pending_seconds":300,
        "task_enabled":true,"task_seconds":600,"implicit_semantic":true,
        "adaptive_merge":true,"learn_intervals":true,"merge_direct_ms":800,"merge_mention_ms":4000,"merge_task_ms":5000,
        "style_memory":true,"style_history_count":6,"avoid_repeat":true,"greeting_max_chars":16,"greeting_timeout_ms":3500,
        "recall_enabled":true,"recall_dialogue":true,"recall_facts":true,"recall_people":true,
        "recall_events":true,"recall_group":true,"recall_images":true,"recall_public_history":true,"recall_limit":6,"recall_days":30,
        "recall_half_life_days":14,"recall_min_confidence_pct":65,"recall_min_score_pct":25,
        "merge_enabled":true,"merge_wait_ms":1800,"merge_max_wait_ms":15000,"merge_max_messages":8,
        "dynamic_cooldown":true,"help_confidence_pct":90,"help_min_interval_seconds":5,
        "parallel_limit":3,"quote_mode":"auto","independent_source":true,"atmosphere_enabled":true,
        "recovery_enabled":true,"recovery_lookback_hours":24,"recovery_limit":100,
        "async_queue_limit":8,"async_queue_ttl_seconds":120,"async_plan_timeout_seconds":60,
        "atmosphere_window_seconds":120,"busy_messages":12,"participation_pct":25,
        "busy_messages_per_minute":8,"busy_cooldown_pct":180,
        "natural_voice":true,"casual_max_chars":36,"technical_max_chars":180,"avoid_service_tone":true,
        "reply_length":"balanced","ask_back_pct":15,"emoji_pct":12,"humor_pct":30,"casual_pct":75,"continue_pct":20,
        "brief_pct":55,"familiarity":45,"typing_ms_per_char":90,"member_familiarity":{},"persona_text":"","persona_id":selected
    });
    for key in ["min_interval_seconds", "hourly_limit", "streak_limit"] {
        let values = [f, preset]
            .into_iter()
            .filter_map(|v| v[key].as_u64())
            .filter(|n| *n > 0);
        result[key] = json!(if key == "min_interval_seconds" {
            values.max()
        } else {
            values.min()
        }
        .unwrap_or(0));
    }
    result.as_object_mut().unwrap().extend(
        crate::vision::defaults(&id, config)
            .as_object()
            .unwrap()
            .clone(),
    );
    if let Some(values) = policy.as_object() {
        result.as_object_mut().unwrap().extend(values.clone());
    }
    if result["send_delay_min_seconds"].as_f64() > result["send_delay_max_seconds"].as_f64() {
        return Err("最短延时不能超过最长延时".into());
    }
    if !text(&result, "persona_text").trim().is_empty() {
        result["personality"] = result["persona_text"].clone();
    }
    let active = text(config, "active_llm_profile_id");
    let model = config["llm_profiles"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|v| v["id"] == active)
        .map(|v| json!([active, v["model"], v["base_url"], v["temperature"]]));
    result["policy_revision"] = json!(crate::store::hash(
        &json!([
            title,
            id,
            model,
            result,
            a["safety_policy"],
            f["excluded_members_by_chat"][title],
            f["excluded_members_by_chat"][&id],
            f["excluded_members_by_chat"][&alias],
            styles["strength"],
            styles["max_reply_chars"]
        ])
        .to_string()
    ));
    Ok(result)
}

// Check exactly the same roster and identity aliases before joining
// adjacent rows as before building model context. No memory is requested.
pub(crate) fn ambiguous_for_merge(title: &str, sender: &str) -> bool {
    let mut cfg = json!({});
    enrich(&mut cfg, &Value::Null, title, sender, "", "").is_err()
        || cfg["sender_ambiguous"] != false
}

pub fn enrich(
    cfg: &mut Value,
    c: &Value,
    title: &str,
    sender: &str,
    binding: &str,
    body: &str,
) -> R<()> {
    let (id, alias) = identity(title)?;
    let norm = |v: &str| v.trim().to_lowercase();
    let deny = &c["reply_sender"]["excluded_members_by_chat"];
    let excluded = labels(&deny[title])
        .chain(labels(&deny[&id]))
        .chain(labels(&deny[&alias]).filter(|_| !alias.is_empty()))
        .map(norm)
        .collect::<Vec<_>>();
    let from = norm(sender);
    let mut blocked = excluded.contains(&from)
        || from.is_empty()
        || ["我", "自己", "me", "you"].contains(&from.as_str())
        || from == norm(binding);
    let mut matched = 0;
    let mut recall_sender = sender.to_owned();
    let mut others = Vec::new();
    let mut owners = Vec::new();
    let account = std::env::var("WECHAT_ACCOUNT_USERNAME").unwrap_or_default();
    let account = account.trim();
    if !id.is_empty() {
        if crate::maintenance::is_workspace(&id) && alias.is_empty() {
            // Workspace names are display labels, not legacy account IDs.
            // Resolve exclusions only against an unambiguous roster member.
            if !excluded.is_empty() {
                if let Some(db) = ro(crate::maintenance::WORKSPACE)? {
                    matched = db.query_row("SELECT COUNT(*) FROM chat_members WHERE chat_username=?1 AND display_name=?2",
                        [id.as_str(),sender], |r|r.get::<_,i64>(0)).map_err(|_|"工作台成员索引读取失败")?;
                }
            }
        } else if let Some(db) = ro("ai-memory/ai_memory.sqlite")? {
            if db
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
                    ["chat_member_identity_map"],
                    |r| r.get::<_, bool>(0),
                )
                .map_err(|_| "成员索引读取失败")?
            {
                let mut stmt=db.prepare("SELECT member_username,group_nickname,nickname,remark,alias FROM chat_member_identity_map WHERE chat_username=?1").map_err(|_|"无法核对群成员信息")?;
                let rows = stmt
                    .query_map([if alias.is_empty() { &id } else { &alias }], |r| {
                        Ok((0..5)
                            .filter_map(|i| r.get::<_, String>(i).ok())
                            .filter(|v| !v.trim().is_empty())
                            .collect::<Vec<_>>())
                    })
                    .map_err(|_| "成员查询失败")?;
                for row in rows {
                    let names = row.map_err(|_| "群成员信息不完整")?;
                    let is_owner = if account.is_empty() {
                        !binding.is_empty() && names.iter().any(|v| norm(v) == norm(binding))
                    } else {
                        names.first().is_some_and(|id| id == account)
                    };
                    if names.iter().any(|v| norm(v) == from) {
                        matched += 1;
                        if alias.is_empty() {
                            recall_sender = names[0].clone();
                        }
                        blocked |= is_owner || names.iter().any(|v| excluded.contains(&norm(v)));
                    }
                    if is_owner {
                        if !owners.is_empty() {
                            others.extend(names.clone())
                        }
                        owners.extend(names);
                    } else {
                        others.extend(names)
                    }
                }
            }
        }
        if cfg["style_enabled"] == true {
            let key = text(cfg, "persona_id");
            let mut style = crate::personas::style_prompt(&id, key);
            if style.is_empty() && !alias.is_empty() {
                style = crate::personas::style_prompt(&alias, key);
            }
            cfg["style_prompt"] = json!(style);
        }
    }
    let ambiguous = matched > 1 || crate::directory::ambiguous_sender(title, sender);
    cfg["sender_ambiguous"] = json!(ambiguous);
    if !ambiguous
        && !blocked
        && !id.is_empty()
        && !body.is_empty()
        && !crate::discovery::ambiguous(title)
    {
        // Only resolve identities here. Run bounded, read-only retrieval
        // after classification so ignored turns never query the index.
        cfg["recall_chat_id"] = json!(id);
        cfg["recall_sender"] = json!(recall_sender);
    }
    if ambiguous {
        cfg["member_familiarity"] = json!({});
    }
    cfg["owner_names"] = json!(owners);
    cfg["other_names"] = json!(others);
    cfg["sender_allowed"] =
        json!(!blocked && (excluded.is_empty() || id.is_empty() || (!ambiguous && matched == 1)));
    cfg["safety_policy"] = c["agent"]["safety_policy"].clone();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_group_policy_overrides_presets_without_leaking_to_another_group() {
        let cfg = json!({"agent":{"personality":"日常","auto_reply_enabled":true,"reply_mode":"normal"},
        "reply_sender":{"send_delay_min_seconds":2,"send_delay_max_seconds":6,"min_interval_seconds":45},
        "talk_modes":{"normal":{"threshold":38},"quiet":{"threshold":70}},
        "chat_reply_settings":{"甲":{"use_global":false,"reply_mode":"normal","threshold_override":51,
            "send_delay_min_seconds":1,"send_delay_max_seconds":4},"乙":{"use_global":true}}});
        let a = merged(
            "甲",
            &json!({"persona_text":"简洁","passive_hourly_limit":6}),
            &cfg,
        )
        .unwrap();
        assert_eq!(a["threshold"], 51);
        assert_eq!(a["passive_hourly_limit"], 6);
        assert_eq!(a["min_interval_seconds"], 45);
        assert_eq!(a["send_delay_min_seconds"], 1.0);
        assert_eq!(a["personality"], "简洁");
        let b = merged("乙", &json!({}), &cfg).unwrap();
        assert_eq!(b["threshold"], 38);
        assert_eq!(b["passive_hourly_limit"], 0);
        assert_eq!(b["send_delay_min_seconds"], 2.0);
        assert_eq!(b["personality"], "日常");
        let quiet = merged("甲", &json!({"mode":"quiet"}), &cfg).unwrap();
        assert_eq!(quiet["threshold"], 70);
        assert_eq!(quiet["send_delay_max_seconds"], 4.0);
        assert!(merged("乙", &json!({"send_delay_min_seconds":7}), &cfg).is_err());
    }
}
