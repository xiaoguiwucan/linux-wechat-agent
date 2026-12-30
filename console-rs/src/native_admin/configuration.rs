use super::{runtime, text, R};
use serde_json::{json, Value};
use std::{
    fs::{self, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex},
};
use uuid::Uuid;

static WRITE: Mutex<()> = Mutex::new(());
static DEFAULTS: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!("defaults.json")).expect("validated native defaults")
});

pub(super) fn config_path() -> PathBuf {
    std::env::var_os("CONSOLE_CONFIG")
        .map(PathBuf::from)
        .unwrap_or_else(|| runtime().join("agent-console/config.json"))
}
pub(super) fn admin_file(name: &str) -> PathBuf {
    config_path().with_file_name(name)
}

pub(crate) fn load_json(p: &Path) -> R<Value> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let f = options.open(p).map_err(|_| "无法读取配置文件")?;
    let info = f.metadata().map_err(|_| "无法读取文件属性")?;
    if !info.is_file() || info.len() > 8 * 1024 * 1024 {
        return Err("配置文件不属于普通文件或内容过大".into());
    }
    serde_json::from_reader(f.take(8 * 1024 * 1024))
        .map_err(|_| "配置文件内容无效，原文件未被覆盖".into())
}

pub(super) fn stage(p: &Path, v: &Value) -> R<PathBuf> {
    let dir = p.parent().ok_or("未设置配置目录")?;
    let mut dirs = fs::DirBuilder::new();
    dirs.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        dirs.mode(0o700);
    }
    dirs.create(dir)
        .map_err(|_| "无法创建配置目录，请检查可写挂载")?;
    let tmp = dir.join(format!(".{}.tmp", Uuid::new_v4()));
    let mut options = OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut f = options
        .open(&tmp)
        .map_err(|_| "无法写入配置目录，请检查可写挂载")?;
    let bytes = serde_json::to_vec_pretty(v).map_err(|_| "配置数据无法序列化")?;
    if bytes.len() > 8 * 1024 * 1024 || f.write_all(&bytes).and_then(|_| f.sync_all()).is_err() {
        let _ = fs::remove_file(&tmp);
        return Err("配置过大或文件写入失败".into());
    }
    Ok(tmp)
}

pub(crate) fn atomic_save(p: &Path, v: &Value) -> R<()> {
    let tmp = stage(p, v)?;
    if fs::rename(&tmp, p).is_err() {
        let _ = fs::remove_file(&tmp);
        return Err("无法原子更新配置，请核对目录权限".into());
    }
    Ok(())
}

fn fill(dst: &mut Value, default: &Value) {
    if let (Some(target), Some(fields)) = (dst.as_object_mut(), default.as_object()) {
        for (k, v) in fields {
            if let Some(item) = target.get_mut(k) {
                fill(item, v)
            } else {
                target.insert(k.to_owned(), v.clone());
            }
        }
    }
}

pub(super) fn read_at(p: &Path) -> R<Value> {
    let mut cfg = match p.symlink_metadata() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(DEFAULTS.clone()),
        _ => load_json(p)?,
    };
    if !cfg.is_object() {
        return Err("主配置必须为对象".into());
    }
    if cfg["llm_profiles"]
        .as_array()
        .is_none_or(|rows| rows.is_empty())
    {
        let mut first = if cfg["llm"].is_object() {
            cfg["llm"].clone()
        } else {
            json!({})
        };
        fill(&mut first, &DEFAULTS["llm_profiles"][0]);
        cfg["active_llm_profile_id"] = first["id"].clone();
        cfg["llm_profiles"] = json!([first]);
    }
    cfg.as_object_mut().unwrap().remove("llm");
    let fallback = cfg["llm_profiles"][0]["id"].clone();
    if cfg.get("active_llm_profile_id").is_none() && fallback.is_string() {
        cfg["active_llm_profile_id"] = fallback;
    }
    fill(&mut cfg, &DEFAULTS);
    for (name, section) in DEFAULTS.as_object().unwrap() {
        if section.is_object() && !cfg[name].is_object() {
            return Err(format!("配置节 {name} 不是对象"));
        }
    }
    let mut ids = std::collections::HashSet::new();
    for item in cfg["llm_profiles"].as_array_mut().unwrap() {
        if !item.is_object() || !ids.insert(text(item, "id").to_owned()) {
            return Err("模型配置重复或无效".into());
        }
        fill(item, &DEFAULTS["llm_profiles"][0]);
    }
    if !ids.contains(text(&cfg, "active_llm_profile_id")) {
        return Err("当前模型标识无效".into());
    }
    Ok(cfg)
}

pub(crate) fn config() -> R<Value> {
    read_at(&config_path())
}

pub(super) fn initialize() -> R<()> {
    let _lock = WRITE.lock().map_err(|_| "配置暂不可用")?;
    let path = config_path();
    let cfg = read_at(&path)?;
    if !path.exists() || load_json(&path)? != cfg {
        atomic_save(&path, &cfg)?;
    }
    Ok(())
}

fn mask(v: &mut Value, k: &str) {
    let has = !text(v, k).trim().is_empty();
    v[k] = json!("");
    v[format!("{k}_configured")] = json!(has);
    v[format!("{k}_tail")] = json!("");
}
fn safe_base(raw: &str) -> bool {
    reqwest::Url::parse(raw).is_ok_and(|u| {
        matches!(u.scheme(), "https" | "http")
            && u.has_host()
            && u.username().is_empty()
            && u.password().is_none()
            && u.query().is_none()
            && u.fragment().is_none()
    })
}
fn only_fields(item: &Value, defaults: &Value) -> Value {
    let mut out = json!({});
    if let Some(obj) = defaults.as_object() {
        for (k, default) in obj {
            if let Some(v) = item.get(k) {
                out[k] = if default.as_object().is_some_and(|m| !m.is_empty()) {
                    only_fields(v, default)
                } else {
                    v.clone()
                };
            }
        }
    }
    out
}
pub(crate) fn public(cfg: &Value) -> Value {
    let mut out = only_fields(cfg, &DEFAULTS);
    let profiles = cfg["llm_profiles"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|p| {
            let mut item = only_fields(p, &DEFAULTS["llm_profiles"][0]);
            if !safe_base(text(p, "base_url")) {
                item["base_url"] = json!("");
            }
            mask(&mut item, "api_key");
            item
        })
        .collect::<Vec<_>>();
    out["active_llm_profile"] = profiles
        .iter()
        .find(|p| p["id"] == cfg["active_llm_profile_id"])
        .cloned()
        .unwrap_or(Value::Null);
    out["llm_profiles"] = Value::Array(profiles);
    let guard = &mut out["login_guard"];
    mask(guard, "notify_token");
    guard["notify_webhook_configured"] = json!(!text(guard, "notify_webhook_url").is_empty());
    guard["notify_webhook_url"] = json!("");
    mask(&mut out["skills"]["web_search"], "tavily_api_key");
    mask(&mut out["skills"]["image_understanding"], "api_key");
    for (section, k) in [
        ("meme_sender", "api_url"),
        ("image_understanding", "base_url"),
    ] {
        let item = &mut out["skills"][section];
        if !safe_base(text(item, k)) {
            item[k] = json!("");
        }
    }
    out
}

fn profiles(cfg: &mut Value, delta: &Value) -> R<()> {
    if let Some(list) = delta.get("llm_profiles") {
        let list = list
            .as_array()
            .filter(|x| !x.is_empty() && x.len() <= 256)
            .ok_or("模型列表无效")?;
        let mut seen = std::collections::HashSet::new();
        let mut next = Vec::new();
        for change in list {
            let id = text(change, "id");
            if id.is_empty() || id.len() > 256 || !seen.insert(id) {
                return Err("模型标识为空或重复".into());
            }
            let old = cfg["llm_profiles"]
                .as_array()
                .unwrap()
                .iter()
                .find(|p| p["id"] == id);
            let mut profile = old
                .cloned()
                .unwrap_or_else(|| DEFAULTS["llm_profiles"][0].clone());
            let new_base = change["base_url"]
                .as_str()
                .unwrap_or(text(&profile, "base_url"))
                .trim_end_matches('/');
            let old_key = text(&profile, "api_key");
            let new_key = text(change, "api_key").trim();
            if old.is_none() || new_base != text(&profile, "base_url").trim_end_matches('/') {
                if !safe_base(new_base) {
                    return Err("无效模型地址".into());
                }
                if !old_key.is_empty() && (new_key.is_empty() || old_key == new_key) {
                    return Err("更换模型地址后请设置新的密钥".into());
                }
            }
            for (k, v) in change.as_object().ok_or("无效模型字段")? {
                if DEFAULTS["llm_profiles"][0].get(k).is_none()
                    || (k == "api_key" && v.as_str().is_none_or(|s| s.trim().is_empty()))
                {
                    continue;
                }
                profile[k] = v.clone();
            }
            next.push(profile);
        }
        cfg["llm_profiles"] = Value::Array(next);
    }
    if let Some(id) = delta.get("active_llm_profile_id") {
        cfg["active_llm_profile_id"] = id.clone();
    }
    if !cfg["llm_profiles"]
        .as_array()
        .unwrap()
        .iter()
        .any(|p| p["id"] == cfg["active_llm_profile_id"])
    {
        return Err("活动模型配置已更改，请刷新".into());
    }
    Ok(())
}

fn range(key: &str) -> Option<(f64, f64, bool)> {
    Some(match key {
        "threshold" | "threshold_override" => (0., 100., true),
        "min_interval_seconds" => (0., 86400., true),
        "hourly_limit" | "streak_limit" => (0., 1000., true),
        "poll_interval_seconds" => (1., 300., false),
        "max_messages_per_cycle" => (1., 100., true),
        "retry_failed_attempts" => (0., 10., true),
        "send_delay_min_seconds" | "switch_delay_min_seconds" => (0., 30., false),
        "switch_delay_max_seconds" => (0., 60., false),
        "send_delay_max_seconds" => (0., 120., false),
        "strength" | "meme_probability" => (0., 1., false),
        "cache_hours" => (0., 720., true),
        "refresh_interval_hours" => (1., 720., true),
        "min_text_messages" => (20., 2000., true),
        "max_reply_chars" => (40., 1200., true),
        "check_interval_seconds" => (15., 3600., true),
        "offline_confirmations" => (2., 6., true),
        "recovery_confirmations" => (1., 6., true),
        "relogin_grace_seconds" => (75., 900., true),
        "relogin_cooldown_seconds" => (60., 86400., true),
        "relogin_max_attempts" => (1., 5., true),
        "stale_sync_minutes" | "notify_repeat_minutes" => (1., 1440., true),
        "interval_seconds" => (5., 86400., true),
        "batch_size" => (1., 10., true),
        "limit" | "min_new_messages" => (1., 500., true),
        _ => return None,
    })
}

fn sanitized(k: &str, v: &Value, base: &Value) -> R<Value> {
    let err = || format!("字段 {k} 数值或格式不正确");
    if let Some((min, max, integer)) = range(k) {
        if k == "threshold_override" && v.is_null() {
            return Ok(Value::Null);
        }
        let n = v
            .as_f64()
            .or_else(|| v.as_str()?.parse::<f64>().ok())
            .filter(|x| (min..=max).contains(x))
            .ok_or_else(err)?;
        if integer && n.fract() != 0. {
            return Err(err());
        }
        return Ok(if integer { json!(n as i64) } else { json!(n) });
    }
    match k {
        "reply_mode" if !matches!(v.as_str(), Some("quiet" | "normal" | "active" | "wild")) => {
            return Err(err())
        }
        "notify_channel"
            if !matches!(
                v.as_str(),
                Some("clawbot_http" | "generic_webhook" | "local")
            ) =>
        {
            return Err(err())
        }
        "notify_webhook_url" if !text_url(v) => return Err(err()),
        "notify_template"
            if v.as_str()
                .is_none_or(|s| s.trim().is_empty() || s.chars().count() > 1000) =>
        {
            return Err(err())
        }
        "allowed_chats" | "aliases" => return text_list(v, if k == "aliases" { 30 } else { 1000 }),
        "excluded_members_by_chat" | "selected_by_chat" => {
            let mut map = json!({});
            for (chat, entry) in v.as_object().ok_or_else(err)? {
                if chat.trim().is_empty() || chat.chars().count() > 200 {
                    return Err(err());
                }
                map[chat] = if k == "excluded_members_by_chat" {
                    text_list(entry, 1000)?
                } else {
                    json!(entry.as_str().ok_or_else(err)?.trim())
                };
            }
            return Ok(map);
        }
        _ => {}
    }
    if (base.is_boolean() && !v.is_boolean())
        || (base.is_string()
            && v.as_str()
                .is_none_or(|s| s.len() > 32768 || s.contains('\0')))
    {
        return Err(err());
    }
    Ok(v.clone())
}
fn text_url(v: &Value) -> bool {
    v.as_str()
        .filter(|x| x.len() <= 1000)
        .and_then(|s| reqwest::Url::parse(s).ok())
        .is_some_and(|u| {
            matches!(u.scheme(), "http" | "https")
                && u.has_host()
                && u.username().is_empty()
                && u.password().is_none()
                && u.fragment().is_none()
        })
}
fn text_list(v: &Value, max: usize) -> R<Value> {
    let mut list = Vec::new();
    for s in v.as_array().ok_or("需要传入列表")? {
        let name = s.as_str().ok_or("请填写有效的名称")?.trim();
        if !name.is_empty() && !list.contains(&name) {
            list.push(name);
        }
        if name.chars().count() > 200 || list.len() > max {
            return Err("成员列表或名称超长".into());
        }
    }
    Ok(json!(list))
}
fn update_fields(dst: &mut Value, delta: &Value, schema: &Value) -> R<()> {
    for (k, v) in delta.as_object().ok_or("配置节无效")? {
        let Some(base) = schema.get(k) else { continue };
        dst[k] = sanitized(k, v, base)?;
    }
    for low in ["send_delay_min_seconds", "switch_delay_min_seconds"] {
        let high = low.replace("min", "max");
        if let (Some(l), Some(h)) = (dst[low].as_f64(), dst[high].as_f64()) {
            if l > h {
                return Err("最小延迟不能高于最大延迟".into());
            }
        }
    }
    Ok(())
}
fn merge(cfg: &mut Value, delta: &Value) -> R<()> {
    if !delta.is_object() {
        return Err("请提交配置对象".into());
    }
    profiles(cfg, delta)?;
    for sec in [
        "agent",
        "style_clone",
        "style_personas",
        "reply_sender",
        "semantic_extract",
    ] {
        if let Some(data) = delta.get(sec) {
            update_fields(&mut cfg[sec], data, &DEFAULTS[sec])?;
        }
    }
    if let Some(modes) = delta.get("talk_modes") {
        for (k, item) in modes.as_object().ok_or("接话档位无效")? {
            if DEFAULTS["talk_modes"].get(k).is_none() {
                return Err("未知接话档位".into());
            }
            update_fields(&mut cfg["talk_modes"][k], item, &DEFAULTS["talk_modes"][k])?;
        }
    }
    if let Some(g) = delta.get("login_guard") {
        let guard = &mut cfg["login_guard"];
        let old = text(guard, "notify_webhook_url").to_owned();
        let was = text(guard, "notify_channel").to_owned();
        let mut patch = g.clone();
        if let Some(m) = patch.as_object_mut() {
            for key in ["notify_webhook_url", "notify_token"] {
                if m.get(key)
                    .and_then(Value::as_str)
                    .is_some_and(|x| x.is_empty())
                {
                    m.remove(key);
                }
            }
        }
        update_fields(guard, &patch, &DEFAULTS["login_guard"])?;
        let changed =
            old != text(guard, "notify_webhook_url") || was != text(guard, "notify_channel");
        if patch.get("notify_token").is_none() && (changed || g["notify_token_configured"] == false)
        {
            guard["notify_token"] = json!("");
        }
        if guard["notify_channel"] == "local" {
            guard["notify_webhook_url"] = json!("");
            guard["notify_token"] = json!("");
            guard["notify_target"] = json!("");
        } else if was != text(guard, "notify_channel") && patch.get("notify_webhook_url").is_none()
        {
            return Err("切换通知渠道需要填写新地址".into());
        }
    }
    if let Some(raw) = delta.get("chat_reply_settings") {
        let mut rows = json!({});
        for (chat, v) in raw.as_object().ok_or("分群设置无效")? {
            if chat.trim().is_empty() || chat.chars().count() > 200 {
                return Err("群名称无效".into());
            }
            let sender = &cfg["reply_sender"];
            let schema = json!({"enabled":true,"use_global":true,"reply_mode":cfg["agent"]["reply_mode"],"threshold_override":null,
               "meme_auto_enabled":cfg["skills"]["meme_sender"]["auto_enabled"],"meme_probability":cfg["skills"]["meme_sender"]["probability"],
               "switch_delay_min_seconds":sender["switch_delay_min_seconds"],"switch_delay_max_seconds":sender["switch_delay_max_seconds"],
               "send_delay_min_seconds":sender["send_delay_min_seconds"],"send_delay_max_seconds":sender["send_delay_max_seconds"]});
            let mut row = schema.clone();
            update_fields(&mut row, v, &schema)?;
            rows[chat] = row;
        }
        cfg["chat_reply_settings"] = rows;
    }
    if let Some(v) = delta.get("skills") {
        let mut out = cfg["skills"].clone();
        for (k, item) in v.as_object().ok_or("技能配置无效")? {
            let Some(schema) = DEFAULTS["skills"].get(k) else {
                continue;
            };
            if schema.is_boolean() {
                out[k] = sanitized(k, item, schema)?;
                continue;
            }
            let old = text(&out[k], "base_url").to_owned();
            let mut data = item.clone();
            let fields = data.as_object_mut().ok_or("技能参数无效")?;
            for key in ["api_key", "tavily_api_key"] {
                if fields
                    .get(key)
                    .and_then(Value::as_str)
                    .is_some_and(|s| s.is_empty())
                {
                    fields.remove(key);
                }
            }
            if schema.get("cache_hours").is_some() {
                if let Some(hours) = fields.remove("cache_hours") {
                    out[k]["cache_hours"] = json!(hours
                        .as_u64()
                        .filter(|h| *h <= 8760)
                        .ok_or("技能缓存小时数须在 0 到 8760 之间")?);
                }
            }
            update_fields(&mut out[k], &data, schema)?;
            if k == "image_understanding"
                && ((old.trim_end_matches('/') != text(&out[k], "base_url").trim_end_matches('/')
                    && data.get("api_key").is_none())
                    || out[k]["use_active_profile"] == true
                    || !text(&out[k], "profile_id").is_empty())
            {
                out[k]["api_key"] = json!("");
            }
        }
        cfg["skills"] = out;
    }
    Ok(())
}

pub(crate) fn patch(delta: &Value) -> R<Value> {
    super::edit(|cfg| merge(cfg, delta))
}
pub(crate) fn patch_at(path: &Path, delta: &Value) -> R<Value> {
    edit_at(path, |cfg| merge(cfg, delta))
}
/// Serialize read-modify-write operations shared by models, personas and settings.
/// The return value is public. Only the closure sees stored credentials.
pub(crate) fn edit<F: FnOnce(&mut Value) -> R<()>>(apply: F) -> R<Value> {
    edit_at(&config_path(), apply)
}
fn edit_at<F: FnOnce(&mut Value) -> R<()>>(path: &Path, apply: F) -> R<Value> {
    let _lock = WRITE.lock().map_err(|_| "配置暂不可用")?;
    let mut cfg = read_at(path)?;
    apply(&mut cfg)?;
    atomic_save(path, &cfg)?;
    Ok(public(&cfg))
}
