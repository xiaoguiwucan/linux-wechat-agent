#![recursion_limit = "512"]
mod archive;
mod attachments;
mod burst;
mod conversation;
use conversation::commute;
mod desktop;
mod directory;
mod discovery;
mod feed;
mod guard;
mod history_sync;
#[cfg(test)]
mod http_tests;
mod indexer;
mod lab;
mod maintenance;
mod memories;
mod models;
mod multichat;
mod native_admin;
mod packages;
mod personas;
mod photos;
mod policy;
mod recovery;
mod report;
mod scope;
mod skills;
mod store;
mod trace;
mod vault;
mod vision;
mod workspace;
use axum::{
    body::to_bytes,
    extract::{DefaultBodyLimit, Query, Request, State},
    http::{header, Method, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use serde_json::{json, Value};
use std::{collections::HashMap, env, path::PathBuf, sync::Arc};
use tokio::sync::Mutex;
use tower_http::services::ServeDir;
use workspace::text;
type Shared = Arc<App>;
struct App {
    store: store::Store,
    archive: archive::Archive,
    models: models::Models,
    desktop: desktop::Desktop,
    write: Mutex<()>,
    monitor: Mutex<workspace::Monitor>,
}
const VERSION: &str = env!("CARGO_PKG_VERSION");
fn error(code: StatusCode, e: impl Into<String>) -> Response {
    (code, Json(json!({"ok":false,"error":e.into()}))).into_response()
}
fn result(r: Result<Value, String>) -> Response {
    match r {
        Ok(v) => Json(v).into_response(),
        Err(e) => error(StatusCode::UNPROCESSABLE_ENTITY, e),
    }
}
async fn view(
    State(s): State<Shared>,
    axum::extract::Path(page): axum::extract::Path<String>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let params = json!(q);
    result(match page.as_str() {
        "health" => Ok(json!({"ok":true,"version":VERSION,"runtime":"rust"})),
        "groups" => directory::view(&s, &params).await.map(discovery::annotate),
        "live" => s.desktop.live().await.map(workspace::annotated),
        "models" => s.models.list().await,
        "rule" => s.store.rule().await.map(|r| json!({"rule":r})),
        "merge-queue" => Ok(s.monitor.lock().await.merge_feed()),
        "topic-insights" => policy::topic::insights(&s, text(&params, "chat")).await,
        "decisions" => s.store.decisions(text(&params, "chat").to_owned()).await,
        "rules" => match s.store.rules().await {
            Ok(rules) => {
                let monitors = s.monitor.lock().await.groups(&rules);
                Ok(json!({"rules":rules,"monitors":monitors}))
            }
            Err(e) => Err(e),
        },
        "recovery" => recovery::status(&s, text(&params, "chat")).await,
        "recovery-history" => recovery::history(&s, &params).await,
        "traces" => Ok(trace::view(
            &s.store.rules().await.unwrap_or_default(),
            text(&params, "chat"),
        )),
        "diagnostics" => vision::diagnostics(&s, text(&params, "chat")).await,
        "policy" => policy::settings(&s, text(&params, "chat")).await,
        "overview" => {
            let (a, d, r, models, history) = tokio::join!(
                s.archive.overview(),
                s.store.summary(),
                s.store.rules(),
                s.models.list(),
                history_sync::overview(&s.store)
            );
            let rules = r.unwrap_or_default();
            let r = rules
                .iter()
                .find(|r| r.mode == "auto")
                .or_else(|| rules.iter().find(|r| r.mode != "off"))
                .or_else(|| rules.first())
                .cloned();
            let selected = match r {
                Some(r) => r,
                None => s.store.rule().await.unwrap_or_default(),
            };
            let m = s.monitor.lock().await.info();
            let model = models.unwrap_or_else(|e| json!({"error":e,"profiles":[]}));
            Ok(
                json!({"version":VERSION,"history_sync":history.unwrap_or(Value::Null),"archive":a.unwrap_or_else(|e|json!({"error":e})),"deliveries":d.unwrap_or_else(|e|json!({"error":e})),
 "rule":selected,"active_rules":rules.iter().filter(|r|r.mode!="off").count(),"monitor":m,"models":model}),
            )
        }
        "archive" => s.archive.search(params).await,
        "logs" => s.archive.logs(params).await,
        "deliveries" => s.store.summary().await,
        "records" => {
            s.store
                .recent(
                    text(&params, "chat").to_owned(),
                    text(&params, "q").to_owned(),
                    text(&params, "limit").parse().unwrap_or(100),
                )
                .await
        }
        _ => return error(StatusCode::NOT_FOUND, "接口不存在"),
    })
}
async fn update(
    State(s): State<Shared>,
    axum::extract::Path(page): axum::extract::Path<String>,
    Json(v): Json<Value>,
) -> Response {
    result(match page.as_str() {
        "refresh-members" => {
            tokio::spawn(async move { directory::refresh(&s, text(&v, "chat")).await })
                .await
                .unwrap_or_else(|_| Err("读取群成员时中断，请核对微信窗口".into()))
        }
        "open" => workspace::open(&s, &v).await,
        "generate" => {
            let mut v = v;
            if let Some(body) = v.as_object_mut() {
                body.remove("memory_extract");
            }
            s.models.generate(v).await
        }
        "models" => s.models.save(v).await,
        "capture" => workspace::capture(&s, &v).await,
        "recovery" => recovery::scan(&s, text(&v, "chat")).await,
        "group-runtime" => vision::save(&s, &v).await,
        "diagnostics" => vision::test(&s, text(&v, "chat")).await,
        "rule" => workspace::configure(&s, v).await,
        "remove-rule" => workspace::manage(&s, Some(text(&v, "chat"))).await,
        "stop-all" => workspace::manage(&s, None).await,
        "simulate" => policy::simulate(&s, &v).await,
        "send" => tokio::spawn(workspace::deliver(s, v, "manual"))
            .await
            .unwrap_or_else(|_| {
                Ok(json!({"ok":false,"uncertain":true,"error":"发送结果未确认，请勿重试"}))
            }),
        _ => return error(StatusCode::NOT_FOUND, "接口不存在"),
    })
}
async fn protect(req: Request, next: Next) -> Response {
    let allowed = if req.method() != Method::GET && req.method() != Method::HEAD {
        let h = req.headers();
        let valid = h
            .get("content-type")
            .and_then(|s| s.to_str().ok())
            .is_some_and(|s| s.split(';').next().unwrap_or("").trim() == "application/json");
        let same = h.get("origin").is_none_or(|origin| {
            let host = h.get("host").and_then(|s| s.to_str().ok()).unwrap_or("");
            origin == format!("https://{host}").as_str()
                || origin == format!("http://{host}").as_str()
        });
        valid
            && same
            && !h
                .get("sec-fetch-site")
                .is_some_and(|site| site == "cross-site")
    } else {
        true
    };
    let mut res = if allowed {
        next.run(req).await
    } else {
        error(StatusCode::FORBIDDEN, "仅接受本站 JSON 操作")
    };
    let h = res.headers_mut();
    h.insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    h.insert(header::X_CONTENT_TYPE_OPTIONS, "nosniff".parse().unwrap());
    h.insert(header::X_FRAME_OPTIONS, "SAMEORIGIN".parse().unwrap());
    h.insert(header::REFERRER_POLICY, "same-origin".parse().unwrap());
    res
}
fn runtime() -> PathBuf {
    env::var_os("RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| "/runtime".into())
}
async fn manage_api(State(s): State<Shared>, req: Request) -> Response {
    let path = req.uri().path().to_owned();
    let method = req.method().as_str().to_owned();
    if path.contains("..") || path.contains('\\') || path == "/api/desktop/open" {
        return error(StatusCode::NOT_FOUND, "接口不存在");
    }
    if method == "GET"
        && ["/api/avatar/", "/api/media/", "/media/"]
            .iter()
            .any(|p| path.starts_with(p))
    {
        return attachments::media(&path).await;
    }
    let query = match serde_urlencoded::from_str::<HashMap<String, String>>(
        req.uri().query().unwrap_or(""),
    ) {
        Ok(q) => json!(q),
        Err(_) => return error(StatusCode::BAD_REQUEST, "无效的查询参数"),
    };
    let mut payload = json!({});
    let _config_lock = if req.method() == Method::POST
        && matches!(path.as_str(), "/api/config" | "/api/reply/auto-run-once")
    {
        Some(s.write.lock().await)
    } else {
        None
    };
    if req.method() == Method::POST {
        let Ok(data) = to_bytes(req.into_body(), 12_000_000).await else {
            return error(StatusCode::PAYLOAD_TOO_LARGE, "提交内容过大");
        };
        let Ok(v) = serde_json::from_slice::<Value>(&data) else {
            return error(StatusCode::BAD_REQUEST, "无效的 JSON");
        };
        let cfg = if path == "/api/config" {
            &v
        } else {
            &v["config"]
        };
        if cfg["llm_profiles"].is_array() {
            // Other settings must never switch the provider
            // associated with a stored key. Credentials are edited in the Rust model view.
            let Ok(profiles) = s.models.list().await else {
                return error(StatusCode::SERVICE_UNAVAILABLE, "读取模型配置失败");
            };
            if cfg["llm_profiles"].as_array().unwrap().iter().any(|p| {
                !text(p, "api_key").is_empty()
                    || !profiles["profiles"].as_array().is_some_and(|all| {
                        all.iter()
                            .any(|q| p["id"] == q["id"] && p["base_url"] == q["base_url"])
                    })
            }) {
                return error(
                    StatusCode::BAD_REQUEST,
                    "请在新版「模型管理」中修改服务地址与密钥",
                );
            }
        }
        if (path == "/api/reply/auto-run-once" || cfg["reply_sender"]["enabled"] == true)
            && !s
                .store
                .rules()
                .await
                .is_ok_and(|rs| rs.iter().all(|r| r.mode == "off"))
        {
            return error(StatusCode::CONFLICT, "请先关闭工作台自动接话");
        }
        if path == "/api/config"
            && (v.get("llm_profiles").is_some() || v.get("active_llm_profile_id").is_some())
        {
            return error(StatusCode::BAD_REQUEST, "请在模型管理中编辑模型配置");
        }
        if matches!(
            path.as_str(),
            "/api/memory/import"
                | "/api/photos/import"
                | "/api/skills/run"
                | "/api/skills/delete"
                | "/api/reports/group-daily"
                | "/api/reply/send"
                | "/api/maintenance/cleanup"
        ) && v["confirm_action"] != true
        {
            return error(StatusCode::FORBIDDEN, "此操作需要显式确认");
        }
        payload = v;
    }
    if method == "POST" && path == "/api/reports/group-daily" {
        return result(report::daily(&s, &payload).await);
    }
    macro_rules! route {
        ($($module:ident),*)=>{$(
            if let Some(r)=$module::dispatch(&s,&method,&path,&query,&payload).await{return result(r);}
        )*}
    }
    route!(native_admin, personas, memories, vault, photos, skills, lab);
    error(StatusCode::NOT_FOUND, "接口不存在")
}
async fn history_view(
    State(s): State<Shared>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    result(history_sync::view(&s, &json!(q)).await)
}
async fn history_update(State(s): State<Shared>, Json(body): Json<Value>) -> Response {
    result(history_sync::update(&s, body).await)
}
fn app(s: Shared, public: PathBuf) -> Router {
    Router::new()
        .route("/v1/{page}", get(view).post(update))
        .route("/api/{*path}", get(manage_api).post(manage_api))
        .route("/media/{*path}", get(manage_api))
        .fallback_service(ServeDir::new(public))
        .layer(DefaultBodyLimit::max(256 * 1024))
        .route(
            "/v1/history-sync",
            get(history_view)
                .post(history_update)
                .layer(DefaultBodyLimit::max(512 * 1024)),
        )
        .layer(middleware::from_fn(protect))
        .with_state(s)
}
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = env::args().skip(1);
    if args.next().as_deref() == Some("desktop-popup") {
        println!("{}", desktop::popup_cli(&args.next().unwrap_or_default()));
        return Ok(());
    }
    if env::args().nth(1).as_deref() == Some("install-controller") {
        let dest = PathBuf::from("/target");
        let tmp = dest.join(format!(".controller-{}", uuid::Uuid::new_v4()));
        std::fs::copy(env::current_exe()?, &tmp)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755))?;
        }
        std::fs::rename(tmp, dest.join("wechat-console"))?;
        return Ok(());
    }
    if native_admin::desktop_cli() {
        return Ok(());
    }
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(serve())
}
async fn serve() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt().with_target(false).init();
    if env::args().nth(1).as_deref() == Some("indexer") {
        return indexer::serve().await;
    }
    let root = runtime();
    maintenance::initialize(&root)?;
    let state = Arc::new(App {
        archive: archive::Archive::new(root),
        store: store::Store::init(PathBuf::from(
            env::var("WORKSPACE_DATA").unwrap_or_else(|_| "/data".into()),
        ))?,
        desktop: desktop::Desktop::from_env(),
        models: models::Models::new(),
        write: Mutex::new(()),
        monitor: Mutex::new(Default::default()),
    });
    let listener =
        tokio::net::TcpListener::bind(env::var("BIND").unwrap_or_else(|_| "127.0.0.1:8079".into()))
            .await?;
    let public = env::var("PUBLIC_DIR").unwrap_or_else(|_| "ui/build".into());
    tracing::info!(
        "WeChat console {} listening on {}",
        VERSION,
        listener.local_addr()?
    );
    if env::var("WORKSPACE_READ_ONLY_TEST").as_deref() != Ok("1") {
        native_admin::start(state.clone());
        tokio::spawn(maintenance::scheduled(state.clone()));
        tokio::spawn(directory::watch(state.clone()));
        tokio::spawn(discovery::watch(state.clone()));
        feed::start(state.clone());
        tokio::spawn(history_sync::watch(state.clone()));
        tokio::spawn(workspace::watcher(state.clone()));
    }
    axum::serve(listener, app(state, public.into())).await?;
    Ok(())
}
