mod automatic;
mod readiness;
mod search;
mod sticker;
pub(crate) use automatic::{append_sticker, recheck, reply};
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use regex::Regex;
use rusqlite::{params, Connection};
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

const BUILTINS: [(&str, &str, &str, &[&str]); 4] = [
    (
        "official-account-reader",
        "公众号文章识别",
        "识别公众号文章标题、来源和链接",
        &["read_messages", "network", "send_text"],
    ),
    (
        "meme-sender",
        "表情包发送",
        "按关键词查询表情包，确认后发送到已核对的群聊",
        &["read_messages", "network", "send_image"],
    ),
    (
        "web-search",
        "网络搜索",
        "使用必应 RSS 或 Tavily 搜索，再由模型根据结果回答",
        &["network", "llm", "send_text"],
    ),
    (
        "image-understanding",
        "图片理解",
        "调用视觉模型理解图片内容",
        &["read_messages", "llm", "send_text"],
    ),
];
pub(crate) fn builtin(id: &str) -> bool {
    BUILTINS.iter().any(|x| x.0 == id)
}
const PERMS: &[&str] = &[
    "network",
    "read_messages",
    "llm",
    "send_text",
    "send_image",
    "script_exec",
];
const LIMITS: &[(&str, &str, f64, f64)] = &[
    ("image-understanding", "max_tokens", 64., 8192.),
    ("image-understanding", "temperature", 0., 2.),
    ("image-understanding", "timeout_seconds", 3., 180.),
    ("image-understanding", "cache_hours", 0., 8760.),
    ("web-search", "tavily_search_max_results", 1., 10.),
    ("web-search", "tavily_timeout_seconds", 5., 60.),
    ("official-account-reader", "cache_hours", 0., 8760.),
    ("meme-sender", "probability", 0., 1.),
    ("meme-sender", "page", 1., 99.),
    ("meme-sender", "num", 1., 80.),
];
const PNG1: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";
type Out = Result<(Value, Vec<String>), String>;

pub async fn dispatch(
    s: &crate::App,
    method: &str,
    path: &str,
    query: &Value,
    payload: &Value,
) -> Option<Result<Value, String>> {
    let path = path.trim_end_matches('/');
    if path != "/api/skills" && !path.starts_with("/api/skills/") {
        return None;
    }
    let mut p = if payload.is_object() {
        payload.clone()
    } else {
        json!({})
    };
    if sid(&p).is_empty() {
        let q = st(query.get("skill_id"));
        if !q.is_empty() {
            p["skill_id"] = json!(q);
        }
    }
    let p = &p;
    Some(match (method.to_ascii_uppercase().as_str(), path) {
        ("GET", "/api/skills") => status(),
        ("GET", "/api/skills/runs") => runs(
            query["limit"]
                .as_str()
                .and_then(|v| v.parse().ok())
                .unwrap_or(30)
                .clamp(1, 200),
            &sid(p),
        )
        .map(|runs| json!({"ok":true,"runs":runs})),
        ("POST", "/api/skills/config") => update_config(p),
        ("POST", "/api/skills/enable") => enable(p),
        ("POST", "/api/skills/delete") if p["confirm_action"] == true => delete(p),
        ("POST", "/api/skills/test") | ("POST", "/api/skills/run") => {
            run(s, p, path == "/api/skills/run").await
        }
        ("POST", "/api/skills/image-understanding/models") => models(s, p).await,
        ("POST", "/api/skills/image-understanding/test-model") => test_model(s, p).await,
        ("POST", "/api/skills/import") | ("POST", "/api/skills/export") => {
            crate::packages::transfer(path, p)
        }
        _ => return None,
    })
}

fn e<E: std::fmt::Display>(x: E) -> String {
    format!("数据库错误：{x}")
}
fn re(p: &str) -> Regex {
    Regex::new(p).expect("内置正则无效")
}
fn now() -> String {
    let tz = chrono::FixedOffset::east_opt(8 * 3600).expect("时区");
    chrono::Utc::now()
        .with_timezone(&tz)
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, false)
}
fn st(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}
fn numf(v: Option<&Value>, d: f64) -> f64 {
    match v {
        Some(Value::Number(n)) => n.as_f64().unwrap_or(d),
        Some(Value::String(s)) => s.trim().parse().unwrap_or(d),
        _ => d,
    }
}
fn truthy(v: &Value) -> bool {
    match v {
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|x| x != 0.0),
        Value::String(s) => !s.is_empty() && s != "0" && s != "false",
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
        Value::Null => false,
    }
}
fn clip(s: &str, n: usize) -> String {
    if s.chars().count() > n {
        format!("{}…", s.chars().take(n).collect::<String>())
    } else {
        s.to_string()
    }
}
fn sid(p: &Value) -> String {
    let a = st(p.get("skill_id"));
    if a.trim().is_empty() {
        st(p.get("id"))
    } else {
        a
    }
}
fn field(p: &Value, k: &str) -> String {
    let a = st(p["input"].get(k));
    if a.trim().is_empty() {
        st(p.get(k))
    } else {
        a
    }
}
fn first(p: &Value, ks: &[&str]) -> String {
    ks.iter()
        .map(|k| field(p, k))
        .find(|x| !x.trim().is_empty())
        .unwrap_or_default()
        .trim()
        .to_string()
}
fn is_secret(k: &str) -> bool {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| re(r"(?i)(^|[_-])(api_?key|secret|token|password|passwd|cookie|authorization|access_?key|private_?key)$")).is_match(k)
}
fn real_secret(v: Option<&Value>) -> bool {
    v.and_then(Value::as_str).is_some_and(|s| {
        let t = s.trim();
        !t.is_empty() && !t.chars().all(|c| "•*●·".contains(c))
    })
}
fn mask(v: &Value) -> Value {
    match v {
        Value::Object(o) => Value::Object(
            o.iter()
                .map(|(k, x)| {
                    (
                        k.clone(),
                        if is_secret(k)
                            || matches!(
                                k.as_str(),
                                "image_upload"
                                    | "image_base64"
                                    | "image_data_url"
                                    | "image"
                                    | "preview_data_url"
                                    | "_settings"
                            )
                        {
                            json!("***")
                        } else {
                            mask(x)
                        },
                    )
                })
                .collect(),
        ),
        Value::Array(a) => Value::Array(a.iter().map(mask).collect()),
        _ => v.clone(),
    }
}
fn shrink(v: &Value, n: usize) -> Value {
    match v {
        Value::String(s) => json!(clip(s, n)),
        Value::Object(o) => {
            Value::Object(o.iter().map(|(k, x)| (k.clone(), shrink(x, n))).collect())
        }
        Value::Array(a) => Value::Array(a.iter().take(50).map(|x| shrink(x, n)).collect()),
        _ => v.clone(),
    }
}
fn sniff(b: &[u8]) -> Option<&'static str> {
    if b.starts_with(&[0x89, b'P', b'N', b'G']) {
        Some("image/png")
    } else if b.starts_with(&[0xff, 0xd8, 0xff]) {
        Some("image/jpeg")
    } else if b.starts_with(b"GIF8") {
        Some("image/gif")
    } else if b.len() > 12 && &b[0..4] == b"RIFF" && &b[8..12] == b"WEBP" {
        Some("image/webp")
    } else {
        None
    }
}

fn db() -> Result<Connection, String> {
    open(&crate::runtime())
}
fn open(root: &Path) -> Result<Connection, String> {
    let c = crate::packages::open_db(root)?;
    c.execute_batch("CREATE TABLE IF NOT EXISTS agent_skill_runs(
        run_id TEXT PRIMARY KEY, skill_id TEXT NOT NULL,created_at TEXT NOT NULL,
        chat_username TEXT, chat_display_name TEXT, message_uid TEXT,
        status TEXT NOT NULL, input_json TEXT NOT NULL DEFAULT '{}', output_json TEXT NOT NULL DEFAULT '{}',
        error TEXT, elapsed_ms INTEGER NOT NULL DEFAULT 0, artifacts_json TEXT NOT NULL DEFAULT '[]');").map_err(e)?;
    let n: i64 = c
        .query_row(
            "SELECT COUNT(*) FROM agent_skills WHERE skill_id IN (?1,?2,?3,?4)",
            BUILTINS.map(|b| b.0),
            |r| r.get(0),
        )
        .map_err(e)?;
    if n == BUILTINS.len() as i64 {
        return Ok(c);
    }
    let t = now();
    // Match the existing installation defaults. Never overwrite a saved
    // enabled flag or the permissions of an already registered skill.
    for (id, name, desc, perms) in BUILTINS {
        let triggers = match id {
            "official-account-reader" => {
                json!(["公众号文章", "看看这个标题", "mp.weixin.qq.com", "文章标题"])
            }
            "meme-sender" => json!(["斗图", "表情包", "上下文随机斗图", "图片表情"]),
            "web-search" => json!(["搜索", "查一下", "联网查", "最新", "新闻", "网络资讯"]),
            _ => json!(["图片理解", "看图", "识图", "截图", "这图", "引用图片"]),
        };
        c.execute(
            "INSERT OR IGNORE INTO agent_skills(skill_id,name,description,skill_type,version,source,path,enabled,
                permissions_json,config_json,triggers_json,metadata_json,created_at,updated_at)
             VALUES(?1,?2,?3,'native','1.0.0','builtin','',1,?4,'{}',?5,'{}',?6,?6)",
            params![id,name,desc,json!(perms).to_string(),triggers.to_string(),t]
        ).map_err(e)?;
    }
    Ok(c)
}
fn rows<P: rusqlite::Params>(
    c: &Connection,
    sql: &str,
    p: P,
) -> Result<Vec<Map<String, Value>>, String> {
    let mut stmt = c.prepare(sql).map_err(e)?;
    let cols: Vec<String> = stmt.column_names().iter().map(|x| x.to_string()).collect();
    let out = stmt
        .query_map(p, |r| {
            let mut m = Map::new();
            for (i, n) in cols.iter().enumerate() {
                use rusqlite::types::ValueRef::*;
                let v = match r.get_ref(i)? {
                    Null => Value::Null,
                    Integer(x) => json!(x),
                    Real(x) => json!(x),
                    Text(t) => json!(String::from_utf8_lossy(t)),
                    Blob(_) => Value::Null,
                };
                m.insert(n.clone(), v);
            }
            Ok(m)
        })
        .map_err(e)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(e)?;
    Ok(out)
}

fn parse_row(m: Map<String, Value>) -> Map<String, Value> {
    let mut o = Map::new();
    for (k, v) in m {
        if let Some(b) = k.strip_suffix("_json") {
            o.insert(
                b.into(),
                v.as_str()
                    .and_then(|s| serde_json::from_str(s).ok())
                    .unwrap_or(Value::Null),
            );
        } else if k == "enabled" {
            o.insert(k, json!(v.as_i64().unwrap_or(0) != 0));
        } else {
            o.insert(k, v);
        }
    }
    o
}

fn skill_raw(id: &str) -> Result<Option<Map<String, Value>>, String> {
    let c = db()?;
    let r = rows(
        &c,
        "SELECT * FROM agent_skills WHERE skill_id=?1",
        params![crate::packages::valid_id(id)?],
    )?;
    Ok(r.into_iter().next().map(parse_row))
}

fn effective(id: &str, sk: &Map<String, Value>, config: &Value) -> Map<String, Value> {
    let mut set = sk
        .get("config")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    if builtin(id) {
        if let Some(config) = config["skills"][id.replace('-', "_").as_str()].as_object() {
            set.extend(config.clone());
        }
        normalize(id, &mut set);
    }
    set
}
fn public(mut m: Map<String, Value>, config: &Value) -> Value {
    let id = st(m.get("skill_id"));
    let settings = effective(&id, &m, config);
    m.insert("config".into(), Value::Object(settings));
    let state = readiness::inspect(&id, &m, config, None);
    m.insert("readiness".into(), state);
    masked_row(m)
}
fn masked_row(mut m: Map<String, Value>) -> Value {
    let id = st(m.get("skill_id"));
    let raw = m
        .get("config")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let mut cfg: Map<String, Value> = raw
        .iter()
        .filter(|(k, _)| !is_secret(k))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    if id == "image-understanding" {
        let k: Vec<char> = st(raw.get("api_key")).chars().collect();
        cfg.insert("api_key_configured".into(), json!(!k.is_empty()));
        let tail: String = if k.len() > 12 {
            k[k.len() - 6..].iter().collect()
        } else {
            String::new()
        };
        cfg.insert("api_key_tail".into(), json!(tail));
    } else if id == "web-search" || id == "meme-sender" {
        cfg.insert(
            "tavily_api_key_configured".into(),
            json!(id == "web-search" && !search::key(&Value::Object(raw.clone())).is_empty()),
        );
    }
    for key in ["base_url", "api_url"] {
        if cfg.get(key).and_then(Value::as_str).is_some_and(|raw| {
            url::Url::parse(raw).is_ok_and(|u| {
                !u.username().is_empty()
                    || u.password().is_some()
                    || u.query().is_some()
                    || u.fragment().is_some()
            })
        }) {
            cfg.insert(key.to_string(), json!(""));
        }
    }
    m.insert("config".into(), mask(&Value::Object(cfg)));
    m.remove("path");
    let md = m
        .get("metadata")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let md: Map<String, Value> = ["has_references", "has_assets", "has_scripts", "has_openapi"]
        .iter()
        .filter_map(|k| md.get(*k).map(|v| (k.to_string(), json!(truthy(v)))))
        .collect();
    m.insert("metadata".into(), Value::Object(md));
    Value::Object(m)
}

fn runs(limit: i64, id: &str) -> Result<Vec<Value>, String> {
    recent_runs(&db()?, limit, id)
}
fn recent_runs(c: &Connection, limit: i64, id: &str) -> Result<Vec<Value>, String> {
    let r = rows(c, "SELECT * FROM agent_skill_runs WHERE (?2='' OR skill_id=?2) ORDER BY created_at DESC LIMIT ?1", params![limit,id])?;
    Ok(r.into_iter()
        .map(|m| {
            let mut o = parse_row(m);
            o.remove("input");
            if let Some(out) = o.get("output").cloned() {
                let sum = ["summary", "result", "description", "reply", "error"]
                    .iter()
                    .find_map(|k| {
                        out.get(*k)
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                            .map(|s| clip(s, 160))
                    });
                if let Some(s) = sum {
                    if o.get("summary").is_none_or(Value::is_null) {
                        o.insert("summary".into(), json!(s));
                    }
                }
                o.insert("output".into(), shrink(&mask(&out), 600));
            }
            Value::Object(o)
        })
        .collect())
}

fn status() -> Result<Value, String> {
    registry(&db()?, &crate::native_admin::config()?)
}
fn registry(c: &Connection, config: &Value) -> Result<Value, String> {
    let mut last = c.prepare("SELECT created_at, status, output_json FROM agent_skill_runs WHERE skill_id=?1 ORDER BY created_at DESC, rowid DESC LIMIT 1").map_err(e)?;
    let skills: Vec<Value> = rows(
        c,
        "SELECT * FROM agent_skills ORDER BY source='builtin' DESC, name",
        params![],
    )?
    .into_iter()
    .map(|m| {
        use rusqlite::OptionalExtension;
        let mut row = parse_row(m);
        let id = st(row.get("skill_id"));
        row.insert("config".into(), Value::Object(effective(&id, &row, config)));
        let recent = last
            .query_row([&id], |r| {
                let data: String = r.get(2)?;
                let out: Value = serde_json::from_str(&data).unwrap_or_default();
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, out))
            })
            .optional()
            .map_err(e)?;
        let state = readiness::inspect(&id, &row, config, recent.as_ref());
        row.insert("readiness".into(), state);
        Ok(masked_row(row))
    })
    .collect::<Result<_, String>>()?;
    let runs = recent_runs(c, 20, "")?;
    let tz = chrono::FixedOffset::east_opt(8 * 3600).expect("时区");
    let today = chrono::Utc::now()
        .with_timezone(&tz)
        .format("%Y-%m-%d")
        .to_string();
    let (today_runs,failed):(u64,u64)=c.query_row(
        "SELECT COUNT(*),COUNT(CASE WHEN status='failed' THEN 1 END) FROM agent_skill_runs WHERE substr(created_at,1,10)=?1",
        [&today],|r|Ok((r.get(0)?,r.get(1)?))).map_err(e)?;
    Ok(json!({
        "ok": true,
        "stats": {
            "installed": skills.len(),
            "enabled": skills.iter().filter(|s| s["enabled"] == json!(true)).count(),
            "verified": skills.iter().filter(|s| s["readiness"]["state"] == "verified").count(),
            "blocked": skills.iter().filter(|s| s["readiness"]["state"] == "blocked").count(),
            "today_runs": today_runs,
            "failed": failed,
        },
        "runs": runs,
        "skills": skills,
    }))
}

#[allow(clippy::too_many_arguments)]
fn record(
    id: &str,
    status: &str,
    input: &Value,
    output: &Value,
    err: &str,
    ms: u128,
    arts: &[String],
    signature: &str,
) -> Result<String, String> {
    let c = db()?;
    let mut saved = shrink(&mask(output), 20000);
    saved["_settings"] = json!(signature);
    let cols: Vec<String> = {
        let mut q = c
            .prepare("PRAGMA table_info(agent_skill_runs)")
            .map_err(e)?;
        let v = q
            .query_map([], |r| r.get::<_, String>(1))
            .map_err(e)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(e)?;
        v
    };
    let rid = uuid::Uuid::new_v4().simple().to_string();
    let t = now();
    let cand: Vec<(&str, rusqlite::types::Value)> = vec![
        ("run_id", rid.clone().into()),
        ("skill_id", id.to_string().into()),
        ("created_at", t.clone().into()),
        ("updated_at", t.clone().into()),
        ("finished_at", t.into()),
        ("status", status.to_string().into()),
        ("elapsed_ms", (ms as i64).into()),
        ("message_uid", st(input.get("message_uid")).into()),
        ("chat_username", st(input.get("chat_username")).into()),
        (
            "chat_display_name",
            st(input.get("chat_display_name")).into(),
        ),
        (
            "input_json",
            if output["source"] == "pasted" {
                json!({"source":"pasted"}).to_string()
            } else {
                shrink(&mask(input), 2000).to_string()
            }
            .into(),
        ),
        ("output_json", saved.to_string().into()),
        ("error", err.to_string().into()),
        ("duration_ms", (ms as i64).into()),
        ("artifacts_json", json!(arts).to_string().into()),
    ];
    let used: Vec<_> = cand
        .into_iter()
        .filter(|(k, _)| cols.iter().any(|c| c == k))
        .collect();
    let sql = format!(
        "INSERT INTO agent_skill_runs({}) VALUES({})",
        used.iter().map(|x| x.0).collect::<Vec<_>>().join(","),
        vec!["?"; used.len()].join(",")
    );
    c.execute(&sql, rusqlite::params_from_iter(used.iter().map(|x| &x.1)))
        .map_err(e)?;
    Ok(rid)
}

fn normalize(id: &str, m: &mut Map<String, Value>) {
    for &(sk, k, lo, hi) in LIMITS.iter() {
        if sk != id {
            continue;
        }
        let x = match m.get(k) {
            Some(v) => numf(Some(v), f64::NAN),
            None => continue,
        };
        if x.is_finite() {
            let c = x.clamp(lo, hi);
            m.insert(
                k.into(),
                if c.fract() == 0.0 {
                    json!(c as i64)
                } else {
                    json!(c)
                },
            );
        } else {
            m.remove(k);
        }
    }
    if let Some(Value::String(u)) = m.get_mut("base_url") {
        *u = u.trim().trim_end_matches('/').to_string();
    }
}

fn sync_runtime(id: &str, cfg: &Map<String, Value>) -> Result<(), String> {
    let key = id.replace('-', "_");
    crate::native_admin::patch(&json!({"skills":{(key):cfg}}))?;
    Ok(())
}

fn update_config(p: &Value) -> Result<Value, String> {
    let id = crate::packages::valid_id(&sid(p))?.to_owned();
    let sk = skill_raw(&id)?.ok_or("技能不存在")?;
    let native = sk.get("source").and_then(Value::as_str) == Some("builtin") && builtin(&id);
    let mut cfg = if native {
        effective(&id, &sk, &crate::native_admin::config()?)
    } else {
        sk.get("config")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default()
    };
    let mut delta = Map::new();
    if let Some(inc) = p.get("config").and_then(Value::as_object) {
        if id == "image-understanding" {
            let nu = st(inc.get("base_url"))
                .trim()
                .trim_end_matches('/')
                .to_string();
            let ou = st(cfg.get("base_url"))
                .trim()
                .trim_end_matches('/')
                .to_string();
            if inc.contains_key("base_url")
                && nu != ou
                && real_secret(cfg.get("api_key"))
                && !real_secret(inc.get("api_key"))
                && inc.get("use_active_profile") != Some(&Value::Bool(true))
                && st(inc.get("profile_id")).is_empty()
            {
                return Err("图片模型地址已更改，请重新填写该地址的密钥".into());
            }
        }
        for (k, v) in inc {
            if k.ends_with("_configured")
                || k == "api_key_tail"
                || (is_secret(k) && !real_secret(Some(v)))
            {
                continue;
            }
            delta.insert(k.clone(), v.clone());
            cfg.insert(k.clone(), v.clone());
        }
    }
    if native {
        if id == "web-search"
            && !matches!(
                delta.get("search_provider").map(Value::as_str),
                None | Some(Some("auto" | "bing" | "tavily"))
            )
        {
            return Err("请选择有效的搜索来源".into());
        }
        normalize(&id, &mut delta);
        // Runtime config is authoritative. Never duplicate keys in exported skill data.
        cfg.retain(|k, _| !is_secret(k));
    }
    let psrc = p
        .get("permissions")
        .filter(|v| v.is_array())
        .or(sk.get("permissions"));
    let mut perms: Vec<String> = psrc
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .filter(|x| PERMS.contains(x))
                .map(String::from)
                .collect()
        })
        .unwrap_or_default();
    perms.sort();
    perms.dedup();
    let tsrc = p
        .get("triggers")
        .filter(|v| v.is_array())
        .or(sk.get("triggers"));
    let mut trig: Vec<String> = Vec::new();
    for x in tsrc.and_then(Value::as_array).cloned().unwrap_or_default() {
        let t = st(Some(&x)).trim().to_string();
        if !t.is_empty() && !trig.contains(&t) {
            trig.push(t);
        }
    }
    trig.truncate(40);
    {
        let mut c = db()?;
        let c = c.transaction().map_err(e)?;
        c.execute("UPDATE agent_skills SET config_json=?1, permissions_json=?2, triggers_json=?3, updated_at=?4 WHERE skill_id=?5",
            params![Value::Object(cfg.clone()).to_string(), json!(perms).to_string(), json!(trig).to_string(), now(), id]).map_err(e)?;
        if native && !delta.is_empty() {
            sync_runtime(&id, &delta)?;
        }
        c.commit().map_err(e)?;
    }
    Ok(
        json!({ "ok": true, "skill": public(skill_raw(&id)?.ok_or("技能不存在")?,&crate::native_admin::config()?) }),
    )
}

fn enable(p: &Value) -> Result<Value, String> {
    let id = crate::packages::valid_id(&sid(p))?.to_owned();
    let on = p["enabled"].as_bool().ok_or("请明确技能的启用状态")?;
    let n = {
        let c = db()?;

        c.execute(
            "UPDATE agent_skills SET enabled=?1, updated_at=?2 WHERE skill_id=?3",
            params![on as i64, now(), id],
        )
        .map_err(e)?
    };
    if n == 0 {
        return Err("技能不存在".into());
    }
    Ok(
        json!({ "ok": true, "skill": public(skill_raw(&id)?.ok_or("技能不存在")?,&crate::native_admin::config()?) }),
    )
}

fn delete(p: &Value) -> Result<Value, String> {
    let id = crate::packages::valid_id(&sid(p))?.to_owned();
    let sk = skill_raw(&id)?.ok_or("技能不存在")?;
    if sk.get("source").and_then(Value::as_str) == Some("builtin") {
        return Err("内置技能不能删除，只能禁用".into());
    }
    let c = db()?;
    c.execute("DELETE FROM agent_skills WHERE skill_id=?1", params![id])
        .map_err(e)?;
    Ok(json!({ "ok": true, "skill_id": id }))
}

fn settings(id: &str) -> Result<Map<String, Value>, String> {
    Ok(effective(
        id,
        &skill_raw(id)?.ok_or("技能不存在")?,
        &crate::native_admin::config()?,
    ))
}

fn overlay(p: &Value) -> Result<Value, String> {
    let mut m = settings("image-understanding")?;
    let inc = if p["config"].is_object() {
        &p["config"]
    } else {
        p
    };
    let old = st(m.get("base_url")).trim_end_matches('/').to_string();
    for k in [
        "base_url",
        "api_key",
        "model",
        "profile_id",
        "use_active_profile",
        "max_tokens",
        "allow_empty_api_key",
        "temperature",
        "timeout_seconds",
    ] {
        if let Some(v) = inc.get(k) {
            if k == "api_key" && !real_secret(Some(v)) {
                continue;
            }
            if k != "profile_id" && v.as_str().is_some_and(|x| x.trim().is_empty()) {
                continue;
            }
            m.insert(k.into(), v.clone());
        }
    }
    normalize("image-understanding", &mut m);
    if st(m.get("base_url")) != old
        && !real_secret(inc.get("api_key"))
        && real_secret(m.get("api_key"))
        && m.get("use_active_profile") != Some(&Value::Bool(true))
        && st(m.get("profile_id")).is_empty()
    {
        return Err("更换图片服务地址请重新填写密钥".into());
    }
    Ok(Value::Object(m))
}

fn profile(set: &Value, need_model: bool) -> Result<(String, String, String), String> {
    profile_from(&crate::native_admin::config()?, set, need_model)
}
fn profile_from(
    cfg: &Value,
    set: &Value,
    need_model: bool,
) -> Result<(String, String, String), String> {
    let link = set["use_active_profile"] == true;
    let id = if link {
        st(cfg.get("active_llm_profile_id"))
    } else {
        st(set.get("profile_id"))
    };
    let linked = link || !id.is_empty();
    let src = if linked {
        cfg["llm_profiles"]
            .as_array()
            .and_then(|a| a.iter().find(|p| !id.is_empty() && p["id"] == id))
            .ok_or("找不到关联的图片模型配置")?
    } else {
        set
    };
    let base = st(src.get("base_url"))
        .trim()
        .trim_end_matches('/')
        .to_owned();
    let url = url::Url::parse(&base).map_err(|_| "图片模型地址无效")?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.has_host()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err("请使用不含凭据和查询参数的图片模型地址".into());
    }
    let key = st(src.get("api_key")).trim().to_owned();
    if key.is_empty() && src["allow_empty_api_key"] != true {
        return Err("请配置图片模型密钥或明确允许空密钥".into());
    }
    let model = st(src.get("model")).trim().to_owned();
    if need_model && model.is_empty() {
        return Err("未配置图片模型名称".into());
    }
    Ok((base, key, model))
}

async fn get_bytes(
    s: &crate::App,
    url: &str,
    max: usize,
    bearer: Option<&str>,
) -> Result<(String, Vec<u8>), String> {
    let u = url::Url::parse(url.trim()).map_err(|_| "链接无效".to_string())?;
    let c = if bearer.is_some() {
        s.models.provider(&u).await?
    } else {
        crate::models::Models::public_client(&u).await?
    };
    let mut rq = c
        .get(u)
        .header(
            "User-Agent",
            "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 Chrome/124 Safari/537.36",
        )
        .timeout(Duration::from_secs(25));
    if let Some(k) = bearer.filter(|v| !v.is_empty()) {
        rq = rq.bearer_auth(k);
    }
    let mut r = rq
        .send()
        .await
        .map_err(|_| "网络请求失败，请检查服务和网络")?;
    if !r.status().is_success() {
        return Err(format!("请求失败：HTTP {}", r.status().as_u16()));
    }
    let ct = r
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_lowercase();
    let mut buf = Vec::new();
    while let Some(ch) = r.chunk().await.map_err(|_| "读取响应失败")? {
        if buf.len() + ch.len() > max {
            return Err("响应内容过大".into());
        }
        buf.extend_from_slice(&ch);
    }
    Ok((ct, buf))
}

async fn post_json(
    s: &crate::App,
    url: &str,
    key: &str,
    body: &Value,
    secs: u64,
) -> Result<Value, String> {
    let u = url::Url::parse(url).map_err(|_| "接口地址无效".to_string())?;
    let c = s.models.provider(&u).await?;
    let mut rq = c
        .post(u)
        .json(body)
        .timeout(Duration::from_secs(secs.clamp(3, 180)));
    if !key.is_empty() {
        rq = rq.bearer_auth(key);
    }
    let mut r = rq
        .send()
        .await
        .map_err(|_| "网络请求失败，请检查服务和网络")?;
    if !r.status().is_success() {
        return Err(format!("服务返回 HTTP {}", r.status().as_u16()));
    }
    let mut buf = Vec::new();
    while let Some(chunk) = r.chunk().await.map_err(|_| "读取响应失败")? {
        if buf.len() + chunk.len() > 4_000_000 {
            return Err("服务响应过大".into());
        }
        buf.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&buf).map_err(|_| "接口未返回有效 JSON".to_string())
}

async fn gen(s: &crate::App, sys: &str, prompt: &str) -> Result<String, String> {
    let v = s
        .models
        .generate(json!({ "system": sys, "prompt": prompt }))
        .await?;
    let t = v["text"].as_str().unwrap_or("").trim().to_string();
    if t.is_empty() {
        Err("模型没有返回内容".into())
    } else {
        Ok(t)
    }
}

pub(crate) fn vision_model(settings: &Value) -> Result<String, String> {
    profile(settings, true).map(|(_, _, model)| model)
}
pub async fn vision(
    s: &crate::App,
    settings: &Value,
    mime: &str,
    bytes: &[u8],
    prompt: &str,
) -> Result<String, String> {
    let (base, key, model) = profile(settings, true)?;
    let resized = crate::vision::model_input(settings, mime, bytes).await?;
    let (mime, bytes) = resized
        .as_ref()
        .map_or((mime, bytes), |(kind, data)| (*kind, data.as_slice()));
    let body = json!({
        "model": model,
        "max_tokens": numf(settings.get("max_tokens"), 256.).clamp(if settings["vision_fast"]==true {32.}else{64.},8192.) as u64,
        "temperature":numf(settings.get("temperature"),0.2).clamp(0.,2.),
        "messages": [{ "role": "user", "content": [
            { "type": "text", "text": prompt },
            { "type": "image_url", "image_url": { "url": format!("data:{mime};base64,{}", B64.encode(bytes)) } }
        ]}]
    });
    let v = post_json(
        s,
        &format!("{base}/chat/completions"),
        &key,
        &body,
        numf(settings.get("timeout_seconds"), 60.0) as u64,
    )
    .await?;
    crate::models::completion_text(&v, &key)
}

async fn models(s: &crate::App, p: &Value) -> Result<Value, String> {
    let set = overlay(p)?;
    let (base, key, _) = profile(&set, false)?;
    let t = Instant::now();
    let (_, b) = get_bytes(s, &format!("{base}/models"), 4_000_000, Some(&key)).await?;
    let v: Value = serde_json::from_slice(&b).map_err(|_| "模型列表不是有效 JSON".to_string())?;
    let arr = v["data"]
        .as_array()
        .or(v["models"].as_array())
        .cloned()
        .unwrap_or_default();
    let mut ids: Vec<String> = arr
        .iter()
        .filter_map(|m| {
            m.as_str()
                .or(m["id"].as_str())
                .or(m["name"].as_str())
                .map(String::from)
        })
        .collect();
    ids.sort();
    ids.dedup();
    Ok(
        json!({ "ok": true, "models": ids, "base_url": base, "latency_ms": t.elapsed().as_millis() as u64 }),
    )
}

async fn test_model(s: &crate::App, p: &Value) -> Result<Value, String> {
    let set = overlay(p)?;
    let png = B64
        .decode(PNG1)
        .map_err(|_| "内置测试图片损坏".to_string())?;
    let t = Instant::now();
    let (_, _, model) = profile(&set, true)?;
    let reply = vision(
        s,
        &set,
        "image/png",
        &png,
        "这是一张接口连通性测试图片，请用一句中文简短描述它。",
    )
    .await?;
    Ok(
        json!({ "ok": true, "reply": reply, "model": model, "latency_ms": t.elapsed().as_millis() as u64 }),
    )
}

fn permission(p: &Value, id: &str, sk: &Map<String, Value>, run: bool) -> Result<bool, String> {
    if sk.get("enabled") != Some(&Value::Bool(true))
        || sk.get("config").is_some_and(|v| v["enabled"] == false)
    {
        return Err("技能未启用".into());
    }
    let send = match p.get("send") {
        None => false,
        Some(v) => v.as_bool().ok_or("发送选项无效")?,
    };
    if send && (!run || id != "meme-sender" || p["confirm_action"] != true) {
        return Err("仅允许明确确认后向已核对的群发送表情图片".into());
    }
    let permissions = sk
        .get("permissions")
        .and_then(Value::as_array)
        .ok_or("技能缺少权限信息")?;
    let has = |perm: &str| permissions.iter().any(|x| x == perm);
    if has("script_exec") {
        return Err("默认禁止执行第三方技能脚本".into());
    }
    let required: &[&str] = match id {
        "meme-sender" => &["network", "send_image"],
        "web-search" => &["network", "llm"],
        "official-account-reader" => &["network"],
        "image-understanding" if !first(p, &["message_uid", "image_path"]).is_empty() => {
            &["read_messages", "llm"]
        }
        _ => &["llm"],
    };
    if !required.iter().all(|perm| has(perm)) {
        return Err("技能缺少必要权限".into());
    }
    Ok(send)
}
fn target(p: &Value) -> Result<&str, String> {
    let name = p["chat_display_name"]
        .as_str()
        .filter(|v| !v.trim().is_empty() && *v == v.trim())
        .ok_or("请提供目标群名")?;
    let id = p["chat_username"]
        .as_str()
        .filter(|v| !v.trim().is_empty())
        .ok_or("请提供目标群标识")?;
    if crate::scope::group_id(name)? != id {
        return Err("群名和标识不匹配，请重新核对".into());
    }
    Ok(name)
}
fn authorize(id: &str, p: &Value, run: bool) -> Result<(Map<String, Value>, bool), String> {
    let mut sk = skill_raw(id)?.ok_or("技能不存在")?;
    let runtime = crate::native_admin::config()?;
    if runtime["skills"]["enabled"] == false {
        return Err("技能总开关已关闭".into());
    }
    if builtin(id) {
        if sk.get("source").and_then(Value::as_str) != Some("builtin") {
            return Err("技能来源与内置标识冲突".into());
        }
        sk.insert("config".into(), Value::Object(effective(id, &sk, &runtime)));
    }
    let send = permission(p, id, &sk, run)?;
    if send {
        target(p)?;
    }
    Ok((sk, send))
}
pub(crate) fn ensure_image() -> Result<(), String> {
    authorize(
        "image-understanding",
        &json!({"message_uid":"photo"}),
        false,
    )
    .map(|_| ())
}
async fn run(s: &crate::App, p: &Value, run: bool) -> Result<Value, String> {
    let id = crate::packages::valid_id(&sid(p))?.to_owned();
    let (sk, send) = authorize(&id, p, run)?;
    let signature = readiness::fingerprint(&sk, &crate::native_admin::config()?);
    let t = Instant::now();
    let set = &sk["config"];
    let res = match id.as_str() {
        "official-account-reader" => article(s, p, set).await,
        "meme-sender" => meme(s, p, send, set).await,
        "web-search" => search::web(s, set, p).await,
        "image-understanding" => image(s, p, set).await,
        _ => generic(s, &sk, p).await,
    };
    Ok(finish_run(&id, p, res, t, &signature))
}
fn finish_run(id: &str, p: &Value, res: Out, t: Instant, signature: &str) -> Value {
    let ms = t.elapsed().as_millis();
    let (mut out, arts, status, err) = match res {
        Ok((o, a)) => (o, a, "success", String::new()),
        Err(x) => (json!({ "error": x }), vec![], "failed", x),
    };
    out["ok"] = json!(status == "success");
    out["skill_id"] = json!(id);
    out["elapsed_ms"] = json!(ms as u64);
    match record(id, status, p, &out, &err, ms, &arts, signature) {
        Ok(r) => out["run_id"] = json!(r),
        Err(x) => out["record_error"] = json!(x),
    }
    out
}

fn load_image(p: &Value) -> Result<(String, Vec<u8>, Option<String>), String> {
    let uid = first(p, &["message_uid"]);
    let chat = first(p, &["chat_username"]);
    if !uid.is_empty() && !chat.is_empty() {
        let (mime, bytes, _) = crate::photos::stored_image(&chat, &uid)?;
        return Ok((mime, bytes, None));
    }
    image_input(&crate::runtime(), p)
}
fn image_input(root: &Path, p: &Value) -> Result<(String, Vec<u8>, Option<String>), String> {
    const MAX: usize = 8_000_000;
    let upload = &p["image_upload"];
    let raw = if upload.is_null() {
        first(p, &["image_base64", "image_data_url", "image"])
    } else {
        upload["data"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or("缺少图片上传数据")?
            .to_owned()
    };
    let (bytes, path) = if !raw.is_empty() {
        let data = match raw.split_once(',') {
            Some((h, d)) if h.starts_with("data:") => d,
            _ => raw.as_str(),
        };
        let clean: String = data.chars().filter(|c| !c.is_whitespace()).collect();
        (B64.decode(clean).map_err(|_| "图片 Base64 无效")?, None)
    } else {
        let uid = first(p, &["message_uid"]);
        let rel = if uid.is_empty() {
            first(p, &["image_path"])
        } else {
            let db = Connection::open_with_flags(
                root.join("memory/wechat_memory.sqlite"),
                rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
            )
            .map_err(|_| "请先同步图片消息")?;
            db.query_row("SELECT COALESCE(NULLIF(media_path,''),thumb_path) FROM message_media
                WHERE message_uid=?1 AND media_type IN ('image','sticker') ORDER BY local_id DESC LIMIT 1",
                [&uid],|r|r.get::<_,String>(0)).map_err(|_|"未找到对应图片消息，请核对消息 UID 和同步状态")?
        };
        if rel.is_empty() {
            return Err("请上传图片或提供图片消息 UID".into());
        }
        let media = root.join("media");
        let raw = rel.replace('\\', "/");
        let path = if let Some(relative) = raw
            .strip_prefix("/app/runtime/media/")
            .or_else(|| raw.strip_prefix("/runtime/media/"))
        {
            media.join(relative)
        } else if Path::new(&raw).is_absolute() {
            PathBuf::from(raw)
        } else {
            media.join(raw.strip_prefix("media/").unwrap_or(&raw))
        };
        let media = media.canonicalize().map_err(|_| "媒体目录不可用")?;
        let path = path.canonicalize().map_err(|_| "媒体文件不存在")?;
        let relative = path.strip_prefix(media).map_err(|_| "图片路径无效")?;
        if !path.is_file() || path.metadata().map_err(|_| "无法读取文件")?.len() > MAX as u64
        {
            return Err("图片文件无效或超过 8 MB".into());
        }
        (
            std::fs::read(&path).map_err(|_| "无法读取文件")?,
            Some(relative.display().to_string()),
        )
    };
    if bytes.len() > MAX {
        return Err("图片不能超过 8 MB".into());
    }
    let mime = sniff(&bytes).ok_or("不支持的图片格式")?;
    if upload["mime_type"].as_str().is_some_and(|v| v != mime) {
        return Err("上传格式与图片内容不一致".into());
    }
    Ok((mime.into(), bytes, path))
}

async fn image(s: &crate::App, p: &Value, set: &Value) -> Out {
    let (mime, bytes, path) = load_image(p)?;
    image_data(s, p, set, &mime, bytes, path).await
}
async fn image_data(
    s: &crate::App,
    p: &Value,
    set: &Value,
    mime: &str,
    bytes: Vec<u8>,
    path: Option<String>,
) -> Out {
    if crate::photos::use_local_ocr(set) {
        let text = crate::photos::ocr(&bytes).await?;
        if text.trim().is_empty() {
            return Err("本地 OCR 没有识别到可读文字".into());
        }
        return Ok((
            json!({"source":"ocr","model":"本地 OCR","description":text,"mime":mime,"bytes":bytes.len()}),
            path.into_iter().collect(),
        ));
    }
    let mut prompt = first(p, &["prompt", "text"]);
    if prompt.trim().is_empty() {
        prompt = st(set.get("prompt"));
    }
    if prompt.trim().is_empty() {
        prompt = "请用中文详细描述这张图片的内容，包括文字、人物、场景和可能的含义。".into();
    }
    let text = vision(s, set, mime, &bytes, &prompt).await?;
    Ok((
        json!({ "source":"vision", "model":vision_model(set)?, "description": text, "mime": mime, "bytes": bytes.len() }),
        path.into_iter().collect(),
    ))
}

fn unescape(s: &str) -> String {
    s.replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&amp;", "&")
}
fn cap(h: &str, pat: &str) -> String {
    re(pat)
        .captures(h)
        .map(|c| unescape(c[1].trim()))
        .unwrap_or_default()
}
fn html_text(h: &str) -> String {
    let h = re(r"(?is)<script\b.*?</script>").replace_all(h, " ");
    let h = re(r"(?is)<style\b.*?</style>").replace_all(&h, " ");
    let h = re(r"(?i)<br\s*/?>|</p>|</section>|</div>|</h\d>").replace_all(&h, "\n");
    let h = unescape(&re(r"(?s)<[^>]*>").replace_all(&h, ""));
    let ws = re(r"[ \t\u{a0}\u{3000}]+");
    h.lines()
        .map(|l| ws.replace_all(l.trim(), " ").to_string())
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

fn article_url(raw: &str) -> Result<url::Url, String> {
    let fail = "请提供完整的微信公众号文章链接";
    let mut url = url::Url::parse(raw.trim()).map_err(|_| fail)?;
    if url.host_str() != Some("mp.weixin.qq.com")
        || !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
    {
        return Err(fail.into());
    }
    url.set_scheme("https").map_err(|_| fail)?;
    url.set_fragment(None);
    if !re(r"^/s(?:/[A-Za-z0-9_-]{1,256})?/?$").is_match(url.path()) {
        return Err(fail.into());
    }
    let allowed: Vec<_> = url
        .query_pairs()
        .filter(|(k, v)| {
            matches!(k.as_ref(), "__biz" | "mid" | "idx" | "sn" | "id" | "chksm") && v.len() <= 256
        })
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    url.set_query(None);
    if !allowed.is_empty() {
        url.query_pairs_mut().extend_pairs(allowed);
    } else if url.path().trim_end_matches('/') == "/s" {
        return Err(fail.into());
    }
    Ok(url)
}
// Manual, operator-supplied fields are a distinct offline path. Do not
// request the accompanying link or present the excerpt as fetched content.
fn pasted_article(p: &Value) -> Result<Option<Value>, String> {
    let title = first(p, &["article_title"]);
    let account = first(p, &["article_account"]);
    let body = first(p, &["article_text"]);
    if title.is_empty() && account.is_empty() && body.is_empty() {
        return Ok(None);
    }
    let link = first(p, &["url"]);
    let url = if link.is_empty() {
        None
    } else {
        Some(article_url(&link)?.to_string())
    };
    let flat = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
    let summary = if !body.is_empty() {
        flat(&body)
    } else if !title.is_empty() {
        flat(&title)
    } else {
        flat(&account)
    };
    let heading = if title.is_empty() {
        body.lines().next().unwrap_or_default()
    } else {
        &title
    };
    Ok(Some(
        json!({"source":"pasted","network":false,"title":clip(&flat(heading),256),"account":clip(&flat(&account),128),
        "summary":clip(&summary,180),"url":url,"note":"用户粘贴内容的本地摘录，未联网读取或核验文章"}),
    ))
}

async fn article(s: &crate::App, p: &Value, set: &Value) -> Out {
    if let Some(out) = pasted_article(p)? {
        return Ok((out, vec![]));
    }
    let url = article_url(&first(p, &["url", "text", "content"]))?;
    if set.get("fetch_title_enabled") == Some(&Value::Bool(false)) {
        return Ok((
            json!({"url":url.as_str(),"summary":"已识别公众号链接，标题读取已关闭"}),
            vec![],
        ));
    }
    type Cache = std::sync::Mutex<std::collections::HashMap<String, (Instant, Value)>>;
    static CACHE: std::sync::LazyLock<Cache> = std::sync::LazyLock::new(Default::default);
    let ttl = Duration::from_secs(set["cache_hours"].as_u64().unwrap_or(168).min(8760) * 3600);
    let key = crate::store::hash(&json!([p["chat_username"], url.as_str()]).to_string());
    if p["automatic"] == true {
        if let Some(mut hit) = CACHE.lock().ok().and_then(|c| {
            c.get(&key)
                .filter(|(when, _)| when.elapsed() < ttl)
                .map(|(_, v)| v.clone())
        }) {
            hit["cached"] = json!(true);
            return Ok((hit, vec![]));
        }
    }
    let (_, bytes) = get_bytes(s, url.as_str(), 5_000_000, None).await?;
    let html = String::from_utf8_lossy(&bytes);
    let mut out = article_info(&html)?;
    out["url"] = json!(url.as_str());
    out["source"] = json!("wechat");
    out["network"] = json!(true);
    if !ttl.is_zero() {
        if let Ok(mut c) = CACHE.lock() {
            if c.len() >= 128 {
                c.clear();
            }
            c.insert(key, (Instant::now(), out.clone()));
        }
    }
    Ok((out, vec![]))
}

fn article_info(html: &str) -> Result<Value, String> {
    let mut title = cap(
        html,
        r#"(?i)<meta[^>]+property=["']og:title["'][^>]+content=["']([^"']*)["']"#,
    );
    if title.is_empty() {
        title = html_text(&cap(
            html,
            r#"(?is)<h1[^>]+id=['"]activity-name['"][^>]*>(.*?)</h1>"#,
        ));
    }
    if title.is_empty() {
        title = cap(html, r#"var\s+msg_title\s*=\s*['"]([^'"]*)['"]"#);
    }
    if title.is_empty() {
        if [
            "环境异常",
            "访问过于频繁",
            "完成验证后即可继续访问",
            "请进行验证",
            "wappoc_appmsgcaptcha",
        ]
        .iter()
        .any(|marker| html.contains(marker))
        {
            return Err("微信要求访问验证，未读取到文章标题".into());
        }
        title = html_text(&cap(html, r"(?is)<title[^>]*>(.*?)</title>"));
    }
    let mut account = cap(
        html,
        r#"var\s+nickname\s*=\s*(?:htmlDecode\()?['"]([^'"]*)['"]"#,
    );
    if account.is_empty() {
        account = html_text(&cap(
            html,
            r#"(?is)<a[^>]+id=['"]js_name['"][^>]*>(.*?)</a>"#,
        ));
    }
    if title.is_empty()
        || matches!(
            title.trim(),
            "微信公众平台" | "微信安全中心" | "Weixin Official Accounts Platform" | "验证" | "提示"
        )
        || [
            "环境异常",
            "访问受限",
            "需要验证",
            "内容已被删除",
            "请在微信客户端",
        ]
        .iter()
        .any(|v| title.contains(v))
    {
        return Err("未取得公众号文章标题，链接不可用或微信要求访问验证".into());
    }
    Ok(json!({"title":clip(&title,256),"account":clip(&account,128),"summary":clip(&title,256)}))
}

fn meme_url(set: &Map<String, Value>, keyword: &str) -> Result<url::Url, String> {
    let mut url = url::Url::parse(&st(set.get("api_url"))).map_err(|_| "表情包接口地址无效")?;
    if !url.has_host()
        || !matches!(url.scheme(), "https" | "http")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
    {
        return Err("表情包接口地址无效".into());
    }
    let page = numf(set.get("page"), 1.).clamp(1., 99.) as u32;
    let num = numf(set.get("num"), 40.).clamp(1., 80.) as u32;
    url.query_pairs_mut()
        .append_pair("msg", keyword)
        .append_pair("page", &page.to_string())
        .append_pair("num", &num.to_string());
    Ok(url)
}
async fn fetched_sticker(
    s: &crate::App,
    set: &Value,
    kw: &str,
) -> Result<(&'static str, Vec<u8>), String> {
    let url = meme_url(set.as_object().ok_or("表情配置无效")?, kw)?;
    let (_, raw) = get_bytes(s, url.as_str(), 2_000_000, None).await?;
    let response: Value = serde_json::from_slice(&raw).map_err(|_| "表情包接口返回格式错误")?;
    let images = response["data"].as_array().ok_or("表情包接口未返回图片")?;
    let mut urls: Vec<_> = images
        .iter()
        .filter_map(|x| x["img_url"].as_str())
        .take(12)
        .collect();
    if urls.is_empty() {
        return Err("表情包接口未返回可用图片".into());
    }
    let offset = uuid::Uuid::new_v4().as_u128() as usize % urls.len();
    urls.rotate_left(offset);
    for raw in urls.into_iter().take(4) {
        let Ok(url) = url::Url::parse(raw) else {
            continue;
        };
        if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some() {
            continue;
        }
        let Ok((_, bytes)) = get_bytes(s, url.as_str(), 8_000_000, None).await else {
            continue;
        };
        let Some(mime) = sniff(&bytes).filter(|m| *m != "image/webp") else {
            continue;
        };
        return Ok((mime, bytes));
    }
    Err("未找到可读取的 PNG、JPEG 或 GIF 表情图片".into())
}

async fn meme(s: &crate::App, p: &Value, send: bool, set: &Value) -> Out {
    let mut kw = first(p, &["keyword", "query", "text"]);
    if kw.is_empty() {
        kw = st(set.get("default_keyword"));
    }
    if kw.trim().is_empty() || kw.chars().count() > 24 || kw.chars().any(char::is_control) {
        return Err("请输入 1 至 24 字的表情包关键词".into());
    }
    let local = p["local_only"] == true;
    let remote = if local {
        None
    } else {
        tokio::time::timeout(Duration::from_secs(5), fetched_sticker(s, set, &kw))
            .await
            .ok()
            .and_then(Result::ok)
    };
    let (mime, bytes, source) = match remote {
        Some((mime, data)) => (mime, data, "remote"),
        None => ("image/png", sticker::render(&kw).await?, "local"),
    };
    let fallback = !local && source == "local";
    let mut out = json!({"keyword":kw,"mime":mime,"bytes":bytes.len(),"sent":false,"source":source,"fallback":fallback});
    if send {
        authorize("meme-sender", p, true)?;
        let chat = target(p)?;
        let result = crate::attachments::send_image(s, chat, &bytes, true).await?;
        if result["sent"] != true || result["confirmed"] != true {
            return Err("表情图片投递结果未确认，请检查微信并避免重复发送".into());
        }
        out["sent"] = json!(true);
        out["confirmed"] = json!(true);
        out["summary"] = json!(format!("已向「{chat}」发送表情包"));
    } else {
        out["preview_data_url"] = json!(format!("data:{mime};base64,{}", B64.encode(&bytes)));
        out["summary"] = json!(if fallback {
            "在线接口不可用，已在本地生成表情图，未发送"
        } else if local {
            "已在本地生成表情图，未发送"
        } else {
            "在线获取成功，未发送"
        });
    }
    Ok((out, vec![]))
}

async fn generic(s: &crate::App, sk: &Map<String, Value>, p: &Value) -> Out {
    let path = st(sk.get("path"));
    let md = crate::packages::instructions(&crate::runtime(), &path)?;
    let input = if p.get("input").is_some_and(|v| !v.is_null()) {
        p["input"].clone()
    } else {
        p.clone()
    };
    let prompt = format!("你正在执行一个 SKILL.md 技能。请严格遵循技能说明，输出中文结果。\n\n技能名称：{}\n技能说明：{}\nSKILL.md：\n{}\n\n用户/消息输入：\n{}",
        st(sk.get("name")), st(sk.get("description")), clip(&md, 20000), serde_json::to_string_pretty(&mask(&input)).unwrap_or_default());
    let r = gen(
        s,
        "根据提供的技能说明处理本次输入。只可进行文本处理，无法访问本地文件、运行代码、请求远端接口或发送消息，不能编造执行结果。",
        &prompt,
    )
    .await?;
    Ok((json!({ "result": r }), vec![]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_article_input_never_requires_a_network_call_or_claims_one() {
        for field in ["article_title", "article_account", "article_text"] {
            let p = json!({(field):"从本地粘贴", "url":"https://mp.weixin.qq.com/s/sample?token=hidden"});
            let info = pasted_article(&p).unwrap().unwrap();
            assert_eq!(info["source"], "pasted");
            assert_eq!(info["network"], false);
            assert_eq!(info["summary"], "从本地粘贴");
            assert!(!info.to_string().contains("hidden"));
        }
        let info = pasted_article(&json!({"article_text":"标题\n正文".repeat(200)}))
            .unwrap()
            .unwrap();
        assert_eq!(info["title"], "标题");
        assert!(info["summary"].as_str().unwrap().chars().count() <= 181);
        assert!(
            pasted_article(&json!({"url":"https://mp.weixin.qq.com/s/sample"}))
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn never_report_wechat_access_challenge_as_a_readable_article() {
        let url = article_url("https://mp.weixin.qq.com/s/abc?scene=1&pass_ticket=secret").unwrap();
        assert_eq!(url.as_str(), "https://mp.weixin.qq.com/s/abc");
        assert!(article_url("https://mp.weixin.qq.com/cgi-bin/user").is_err());
        assert!(article_info("<title>微信公众平台</title><b>验证</b>").is_err());
        let page =
            article_info("<h1 id='activity-name'>标题&amp;摘要</h1><a id='js_name'>作者</a>")
                .unwrap();
        assert_eq!(page["title"], "标题&摘要");
        assert_eq!(page["account"], "作者");
    }

    #[test]
    fn readiness_requires_a_run_with_the_current_settings() {
        let temp = tempfile::tempdir().unwrap();
        let db = open(temp.path()).unwrap();
        let mut cfg = json!({"skills":{"web_search":{"search_provider":"tavily","tavily_enabled":false,"tavily_api_key":"secret"}},"active_llm_profile_id":"active","llm_profiles":[{"id":"active","base_url":"https://service.example/v1","api_key":"private","model":"text"}]});
        let status = |c: &Value| {
            let result = registry(&db, c).unwrap();
            assert!(!result.to_string().contains("private"));
            result["skills"]
                .as_array()
                .unwrap()
                .iter()
                .find(|s| s["skill_id"] == "web-search")
                .unwrap()["readiness"]["state"]
                .clone()
        };
        assert_eq!(status(&cfg), "blocked");
        cfg["skills"]["web_search"]["tavily_enabled"] = json!(true);
        assert_eq!(status(&cfg), "unverified");
        let mut sk = parse_row(
            rows(
                &db,
                "SELECT * FROM agent_skills WHERE skill_id='web-search'",
                [],
            )
            .unwrap()
            .remove(0),
        );
        sk.insert(
            "config".into(),
            Value::Object(effective("web-search", &sk, &cfg)),
        );
        let sig = readiness::fingerprint(&sk, &cfg);
        let output = json!({"_settings":sig,"source":"tavily"});
        db.execute("INSERT INTO agent_skill_runs(run_id,skill_id,created_at,status,output_json) VALUES('r','web-search',?1,'success',?2)",params![now(),output.to_string()]).unwrap();
        assert_eq!(status(&cfg), "verified");
        assert!(!registry(&db, &cfg).unwrap().to_string().contains(&sig));
        db.execute("UPDATE agent_skill_runs SET status='failed'", [])
            .unwrap();
        assert_eq!(status(&cfg), "failed");
        cfg["skills"]["web_search"]["tavily_api_key"] = json!("new-key");
        assert_eq!(status(&cfg), "unverified");
        cfg["skills"]["enabled"] = json!(false);
        assert_eq!(status(&cfg), "disabled");
    }

    #[test]
    fn ids_and_secrets() {
        assert_eq!(crate::packages::safe_id("Web Search!"), "web-search");
        assert!(is_secret("api_key") && is_secret("tavily_api_key") && is_secret("token"));
        assert!(!is_secret("base_url"));
        assert!(!real_secret(Some(&json!("••••"))) && real_secret(Some(&json!("sk-x"))));
    }

    #[test]
    fn public_masks_key() {
        let mut m = Map::new();
        m.insert("skill_id".into(), json!("image-understanding"));
        m.insert("path".into(), json!("/x"));
        m.insert(
            "config".into(),
            json!({ "api_key": "sk-1234567890abcdef", "model": "m" }),
        );
        let v = masked_row(m);
        assert!(v["config"].get("api_key").is_none());
        assert_eq!(v["config"]["api_key_tail"], "abcdef");
        assert!(v.get("path").is_none());
    }

    #[test]
    fn clamps_and_html() {
        let mut m = Map::new();
        m.insert("max_tokens".into(), json!("99999"));
        m.insert("base_url".into(), json!(" https://a.b/v1/ "));
        normalize("image-understanding", &mut m);
        assert_eq!(m["max_tokens"], json!(8192));
        assert_eq!(m["base_url"], "https://a.b/v1");
        let t = html_text("<div><p>你好&amp;世界</p><script>bad()</script></div>");
        assert!(t.contains("你好&世界") && !t.contains("bad"));
        assert_eq!(sniff(&B64.decode(PNG1).unwrap()), Some("image/png"));
    }

    #[test]
    fn default_registry_and_meme_permissions() {
        let tmp = tempfile::tempdir().unwrap();
        let db = open(tmp.path()).unwrap();
        let raw = rows(
            &db,
            "SELECT * FROM agent_skills WHERE skill_id='meme-sender'",
            [],
        )
        .unwrap()
        .remove(0);
        let mut skill = parse_row(raw);
        assert_eq!(skill["enabled"], true);
        db.execute(
            "UPDATE agent_skills SET enabled=0 WHERE skill_id='meme-sender'",
            [],
        )
        .unwrap();
        let reopened = open(tmp.path()).unwrap();
        assert_eq!(
            reopened
                .query_row(
                    "SELECT enabled FROM agent_skills WHERE skill_id='meme-sender'",
                    [],
                    |r| r.get::<_, i64>(0)
                )
                .unwrap(),
            0
        );
        skill.insert("enabled".into(), json!(false));
        let request = json!({"confirm_action":true,"send":true});
        assert!(permission(&request, "meme-sender", &skill, true).is_err());
        skill.insert("enabled".into(), json!(true));
        assert!(permission(&request, "meme-sender", &skill, true).unwrap());
        assert!(permission(&request, "meme-sender", &skill, false).is_err());
        assert!(permission(
            &json!({"send":true,"input":{"confirm_action":true}}),
            "meme-sender",
            &skill,
            true
        )
        .is_err());
        assert!(!permission(&json!({"send":false}), "meme-sender", &skill, false).unwrap());
        skill.insert("permissions".into(), json!(["network"]));
        assert!(permission(&request, "meme-sender", &skill, true).is_err());
        skill.insert("permissions".into(), json!(["llm", "script_exec"]));
        assert!(permission(&json!({}), "imported", &skill, false).is_err());
    }

    #[test]
    fn active_profile_never_reuses_an_unrelated_key() {
        let cfg = json!({"active_llm_profile_id":"second","llm_profiles":[
            {"id":"first","base_url":"https://other.example/v1","api_key":"other","model":"wrong"},
            {"id":"second","base_url":"https://selected.example/v1","api_key":"saved","model":"vision"}
        ]});
        let set = json!({"use_active_profile":true,"model":"ignored","api_key":"ignored"});
        let (url, key, model) = profile_from(&cfg, &set, true).unwrap();
        assert_eq!(
            (url.as_str(), key.as_str(), model.as_str()),
            ("https://selected.example/v1", "saved", "vision")
        );
        for bad in [
            json!({"profile_id":"absent","allow_empty_api_key":true,"model":"a","base_url":"https://a.example"}),
            json!({"base_url":"https://selected.example/v1","model":"a"}),
            json!({"base_url":"https://invalid:password@selected.example/v1","model":"a","api_key":"x"}),
        ] {
            assert!(profile_from(&cfg, &bad, true).is_err());
        }
    }

    #[test]
    fn image_upload_and_legacy_media_uid() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let mut p = json!({"image_upload":{"mime_type":"image/png","data":format!("data:image/png;base64,{PNG1}")}});
        let (mime, bytes, _) = image_input(root, &p).unwrap();
        assert_eq!(mime, "image/png");
        assert!(!mask(&p).to_string().contains(PNG1));
        p["image_upload"]["mime_type"] = json!("image/jpeg");
        assert!(image_input(root, &p).is_err());
        std::fs::create_dir(root.join("memory")).unwrap();
        std::fs::create_dir(root.join("media")).unwrap();
        std::fs::write(root.join("media/item.png"), &bytes).unwrap();
        std::fs::write(root.join("unrelated.png"), &bytes).unwrap();
        let db = Connection::open(root.join("memory/wechat_memory.sqlite")).unwrap();
        db.execute_batch("CREATE TABLE message_media(message_uid TEXT,media_type TEXT,media_path TEXT,thumb_path TEXT,local_id INTEGER);
            INSERT INTO message_media VALUES ('uid','image','/app/runtime/media/item.png','',1),
            ('bad','image','/app/runtime/media/../unrelated.png','',2);").unwrap();
        assert_eq!(
            image_input(root, &json!({"message_uid":"uid"})).unwrap().1,
            bytes
        );
        assert!(image_input(root, &json!({"message_uid":"bad"})).is_err());
        assert!(image_input(root, &json!({"message_uid":"unknown"})).is_err());
    }

    #[test]
    fn skill_endpoints_match_editor_fields() {
        let raw = json!({"api_url":"https://meme.example/v1","num":15,"page":3});
        let link = meme_url(raw.as_object().unwrap(), "好呀 & 好梦").unwrap();
        let pairs: std::collections::HashMap<_, _> = link.query_pairs().collect();
        assert_eq!(pairs["msg"], "好呀 & 好梦");
        assert_eq!(pairs["page"], "3");
        assert_eq!(pairs["num"], "15");
        assert_eq!(
            article_url("http://mp.weixin.qq.com/s?id=1#part")
                .unwrap()
                .as_str(),
            "https://mp.weixin.qq.com/s?id=1"
        );
        assert!(article_url("https://news.example/").is_err());
        let mut data=json!({"base_url":"https://service.example/path?token=fixture","extra":{"auth_token":"fixture"}}).as_object().unwrap().clone();
        let mut row = Map::new();
        normalize("image-understanding", &mut data);
        row.insert("config".into(), Value::Object(data));
        assert!(!masked_row(row).to_string().contains("fixture"));
    }

    #[test]
    fn list_reads_effective_config_and_counts_all_todays_runs() {
        let tmp = tempfile::tempdir().unwrap();
        let db = open(tmp.path()).unwrap();
        for i in 0..45 {
            db.execute("INSERT INTO agent_skill_runs(run_id,skill_id,created_at,status) VALUES(?1,'web-search',?2,?3)",
                params![i,now(),if i%3==0{"failed"}else{"success"}]).unwrap();
        }
        let settings = json!({"skills":{"web_search":{"tavily_api_key":"privatefixture","tavily_search_max_results":8}}});
        let data = registry(&db, &settings).unwrap();
        assert_eq!(data["stats"]["today_runs"], 45);
        assert_eq!(data["stats"]["failed"], 15);
        assert_eq!(data["runs"].as_array().unwrap().len(), 20);
        let web = data["skills"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["skill_id"] == "web-search")
            .unwrap();
        assert_eq!(web["config"]["tavily_api_key_configured"], true);
        assert_eq!(web["config"]["tavily_search_max_results"], 8);
        assert!(!data.to_string().contains("privatefixture"));
        assert!(recent_runs(&db, 30, "meme-sender").unwrap().is_empty());
    }
}
