//! Native settings, service inspection and lifecycle tasks.
//! The HTML-facing API never returns private configuration or upstream bodies.
use crate::{workspace::text, App};
use chrono::{DateTime, Utc};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, LazyLock, Mutex},
    time::{Duration, Instant},
};
mod configuration;
mod guard;
mod schedule;
mod services;
#[cfg(test)]
mod tests;
pub(crate) use configuration::{atomic_save, config, edit, load_json, patch, patch_at, public};
pub(crate) use schedule::desktop_cli;
pub(crate) use services::{feed_stream, image_clipboard, popup, save_photo};
type R<T> = Result<T, String>;
type Output = R<Value>;
static DESKTOP_CHANGE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
static HEALTH: LazyLock<Mutex<HashMap<String, Value>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn runtime() -> PathBuf {
    std::env::var_os("RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| "/runtime".into())
}
fn now() -> String {
    Utc::now().to_rfc3339()
}
fn age(raw: &str) -> Option<i64> {
    let at = DateTime::parse_from_rfc3339(raw).ok()?;
    Some((Utc::now().timestamp() - at.timestamp()).max(0))
}
fn sync_age(v: &Value) -> Option<i64> {
    ["finished_at", "updated_at", "checked_at", "started_at"]
        .into_iter()
        .find_map(|k| age(text(v, k)))
}

async fn status(s: &App) -> Output {
    let cfg = config()?;
    let mut view = public(&cfg);
    if let Ok(cache) = HEALTH.lock() {
        for item in view["llm_profiles"].as_array_mut().into_iter().flatten() {
            if let Some(health) = cache
                .get(text(item, "id"))
                .filter(|x| x["model"] == item["model"])
            {
                item["health"] = health.clone();
            }
        }
    }
    let archive = s
        .archive
        .overview()
        .await
        .unwrap_or_else(|_| json!({"ready":false}));
    let memory = json!({"ready":archive["ready"],"messages":archive["messages"],"groups":archive["groups"],
        "chats":archive["chats"],"facts":archive["facts"],"sync_state":archive["sync_state"],"sync_time":archive["sync_time"]});
    let guard = guard::state(&cfg);
    let rules = s.store.rules().await?;
    let active = rules.iter().filter(|r| r.mode == "auto").count();
    Ok(
        json!({"ok":true,"generated_at":now(),"config":view,"memory":memory,"login_guard":guard,
        "auto_reply":{"enabled":active>0,"active_rules":active,"maintenance_paused":cfg["reply_sender"]["maintenance_paused"]},
        "semantic_runs":recent_runs(),"last_test":{}}),
    )
}
fn recent_runs() -> Vec<Value> {
    let mut out = vec![];
    let path = runtime().join("ai-memory/ai_memory.sqlite");
    if !path.is_file() {
        return out;
    }
    if let Ok(db) =
        rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
    {
        if let Ok(mut stmt)=db.prepare("SELECT run_id, started_at, finished_at, ok, message_count, facts_count, people_count, graph_edges_count FROM ai_memory_extract_runs ORDER BY run_id DESC LIMIT 5"){
            if let Ok(rows)=stmt.query_map([],|row|Ok(json!({"run_id":row.get::<_,i64>(0)?,
                "started_at":row.get::<_,String>(1)?,"finished_at":row.get::<_,Option<String>>(2)?,
                "ok":row.get::<_,bool>(3)?, "message_count":row.get::<_,i64>(4)?, "facts_count":row.get::<_,i64>(5)?, "people_count":row.get::<_,i64>(6)?, "graph_edges_count":row.get::<_,i64>(7)?}))){
                out.extend(rows.flatten());
            }
        }
    }
    out
}

async fn update_config(v: &Value) -> Output {
    let _lock = DESKTOP_CHANGE.lock().await;
    if v.get("llm_profiles").is_some() || v.get("active_llm_profile_id").is_some() {
        return Err("请在模型管理中修改配置".into());
    }
    if v["reply_sender"]["enabled"] == true {
        return Err("请在自动接话中按群开启发送".into());
    }
    if v["login_guard"]["enabled"] == true {
        services::guard_available().await?;
    }
    let saved = patch(v)?;
    Ok(json!({"ok":true,"config":saved}))
}
async fn model_list(s: &App) -> Output {
    let cfg = config()?;
    let p = cfg["llm_profiles"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|p| p["id"] == cfg["active_llm_profile_id"])
        .ok_or("请先选择模型")?;
    let base = text(p, "base_url").trim_end_matches('/');
    let mut endpoint = reqwest::Url::parse(base).map_err(|_| "无效模型地址")?;
    if !matches!(endpoint.scheme(), "https" | "http")
        || !endpoint.username().is_empty()
        || endpoint.password().is_some()
        || endpoint.query().is_some()
        || endpoint.fragment().is_some()
    {
        return Err("无效模型地址".into());
    }
    endpoint
        .path_segments_mut()
        .map_err(|_| "无效模型地址")?
        .pop_if_empty()
        .push("models");
    let key = text(p, "api_key");
    if key.is_empty() && p["allow_empty_api_key"] != true {
        return Err("请先配置模型凭据".into());
    }
    let start = Instant::now();
    let mut request = s
        .models
        .provider(&endpoint)
        .await?
        .get(endpoint)
        .timeout(Duration::from_secs(25));
    if !key.is_empty() {
        request = request.bearer_auth(key);
    }
    let mut response = request.send().await.map_err(|_| "无法连接模型服务")?;
    if !response.status().is_success() {
        return Err("获取模型列表失败".into());
    }
    let mut data = vec![];
    while let Some(part) = response.chunk().await.map_err(|_| "读取模型列表失败")? {
        if data.len() + part.len() > 4 * 1024 * 1024 {
            return Err("模型列表响应过大".into());
        }
        data.extend_from_slice(&part);
    }
    let parsed: Value = serde_json::from_slice(&data).map_err(|_| "模型列表格式无效")?;
    let models = parsed["data"]
        .as_array()
        .ok_or("未收到模型列表")?
        .iter()
        .map(|p| text(p, "id"))
        .filter(|s| {
            !s.is_empty()
                && s.len() <= 200
                && !s.chars().any(char::is_control)
                && (key.is_empty() || !s.contains(key))
        })
        .take(5000)
        .collect::<Vec<_>>();
    Ok(
        json!({"ok":true,"models":models,"elapsed_ms":start.elapsed().as_millis(),"fetched_at":now()}),
    )
}
async fn check_model(s: &App, id: &str) -> Output {
    let cfg = config()?;
    let active = if id.is_empty() {
        text(&cfg, "active_llm_profile_id")
    } else {
        id
    };
    let profile = cfg["llm_profiles"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|p| p["id"] == active)
        .ok_or("该配置已更改，请刷新后再检查")?;
    let start = Instant::now();
    let result = s
        .models
        .generate(json!({"profile_id":active,"prompt":"只回答两个字，正常"}))
        .await;
    let success = result.is_ok_and(|v| {
        v["profile_id"] == active && v["model"] == profile["model"] && !text(&v, "text").is_empty()
    });
    let health = json!({"ok":success,"profile_id":active,"model":profile["model"],"elapsed_ms":start.elapsed().as_millis(),"checked_at":now(),"checked_epoch":Utc::now().timestamp()});
    if let Ok(mut cache) = HEALTH.lock() {
        cache.insert(active.to_owned(), health.clone());
    }
    if !success {
        return Err("模型检查失败，请核对配置及连接".into());
    }
    Ok(health)
}
async fn scheduled_checks(s: Arc<App>) {
    loop {
        tokio::time::sleep(Duration::from_secs(5)).await;
        let Ok(cfg) = config() else {
            continue;
        };
        for p in cfg["llm_profiles"].as_array().into_iter().flatten() {
            if p["health_check_enabled"] != true
                || (text(p, "api_key").is_empty() && p["allow_empty_api_key"] != true)
            {
                continue;
            }
            let id = text(p, "id");
            let interval = p["health_check_interval_seconds"]
                .as_i64()
                .unwrap_or(120)
                .clamp(15, 3600);
            let last = HEALTH
                .lock()
                .ok()
                .and_then(|cache| cache.get(id)?.get("checked_epoch")?.as_i64())
                .unwrap_or(0);
            if Utc::now().timestamp() - last >= interval {
                let _ = check_model(&s, id).await;
            }
        }
    }
}
fn cleanup_at(root: &std::path::Path, v: &Value) -> Output {
    if v["confirm_action"] != true {
        return Err("请先确认清理运行记录".into());
    }
    let dry = v["dry_run"] == true;
    let mut deleted = json!({});
    let mut limits = json!({});
    for (path, tables) in [
        (
            "memory/wechat_memory.sqlite",
            &[("ingest_runs", "id", "id", 1000)][..],
        ),
        (
            "ai-memory/ai_memory.sqlite",
            &[
                ("ai_index_runs", "id", "id", 1000),
                ("ai_memory_extract_runs", "run_id", "run_id", 300),
                ("agent_skill_runs", "run_id", "created_at", 500),
                ("reply_outbox", "outbox_id", "created_at", 300),
            ][..],
        ),
    ] {
        let file = root.join(path);
        let mut conn = if !dry && file.is_file() {
            Some(
                rusqlite::Connection::open_with_flags(
                    file,
                    rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE,
                )
                .map_err(|_| "运行记录数据库不可写")?,
            )
        } else {
            None
        };
        let tx = conn
            .as_mut()
            .map(|db| db.transaction())
            .transpose()
            .map_err(|_| "数据库正忙")?;
        for &(name, id, order, default) in tables {
            let keep = v["limits"][name]
                .as_i64()
                .unwrap_or(default)
                .clamp(50, 10000);
            limits[name] = json!(keep);
            deleted[name] = json!(0);
            let Some(db) = &tx else {
                continue;
            };
            let exists: bool = db
                .query_row(
                    "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
                    [name],
                    |row| row.get(0),
                )
                .map_err(|_| "无法核对运行记录表")?;
            if !exists {
                continue;
            }
            // SQL identifiers are constants from the table above, not client input.
            let sql=format!("DELETE FROM {name} WHERE {id} IN (SELECT {id} FROM {name} ORDER BY {order} DESC, {id} DESC LIMIT -1 OFFSET ?1)");
            deleted[name] = json!(db
                .execute(&sql, [keep])
                .map_err(|_| "清理运行记录失败，已取消本库更改")?);
        }
        if let Some(t) = tx {
            t.commit().map_err(|_| "清理结果未提交")?;
        }
    }
    Ok(json!({"ok":true,"dry_run":dry,"limits":limits,"deleted":deleted}))
}

pub(crate) fn start(s: Arc<App>) {
    if let Err(reason) = configuration::initialize() {
        tracing::warn!("配置初始化失败，保留原文件 {reason}");
    }
    tokio::spawn(scheduled_checks(s.clone()));
    tokio::spawn(guard::watch(s));
}

pub(crate) async fn dispatch(
    s: &App,
    method: &str,
    path: &str,
    _query: &Value,
    payload: &Value,
) -> Option<Output> {
    Some(match (method, path) {
        ("GET", "/api/status-lite" | "/api/status") => status(s).await,
        ("POST", "/api/config") => update_config(payload).await,
        ("GET", "/api/models") => model_list(s).await,
        ("POST", "/api/check-llm") => check_model(s, text(payload, "profile_id")).await,
        ("POST", "/api/test-llm") => s
            .models
            .generate(
                json!({"profile_id":text(payload,"profile_id"),"prompt":text(payload,"prompt")}),
            )
            .await,
        ("GET", "/api/controller/status") => services::controller(s).await,
        ("GET", "/api/suite-status") => services::suite().await,
        ("GET", "/api/desktop-settings") => services::desktop(None).await,
        ("POST", "/api/desktop-settings") => {
            let _lock = DESKTOP_CHANGE.lock().await;
            services::desktop(Some(payload)).await
        }
        ("GET", "/api/login-guard/state") => {
            config().map(|cfg| json!({"ok":true,"login_guard":guard::state(&cfg)}))
        }
        ("POST", "/api/login-guard/run-once") => {
            if payload["confirm_action"] != true {
                Err("请确认执行一次登录检查".into())
            } else {
                guard::once(s).await
            }
        }
        ("GET", "/api/clawbot/status") => services::claw("status", payload).await,
        ("POST", "/api/clawbot/start" | "/api/clawbot/login" | "/api/clawbot/apply") => {
            let _lock = DESKTOP_CHANGE.lock().await;
            services::claw(path.trim_start_matches("/api/clawbot/"), payload).await
        }
        ("POST", "/api/maintenance/cleanup") => {
            let payload = payload.clone();
            tokio::task::spawn_blocking(move || cleanup_at(&runtime(), &payload))
                .await
                .unwrap_or_else(|_| Err("清理任务已中止".into()))
        }
        _ => return None,
    })
}
