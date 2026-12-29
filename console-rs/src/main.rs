mod archive;
mod desktop;
mod guard;
#[cfg(test)]
mod http_tests;
mod models;
mod multichat;
mod policy;
mod store;
mod workspace;
use axum::{
    body::{to_bytes, Body},
    extract::{DefaultBodyLimit, Query, Request, State},
    http::{header, Method, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use serde_json::{json, Value};
use std::{collections::HashMap, env, path::PathBuf, sync::Arc, time::Duration};
use tokio::sync::Mutex;
use tower_http::services::ServeDir;
use workspace::text;
type Shared = Arc<App>;
struct App {
    legacy: String,
    http: reqwest::Client,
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
        "live" => s.desktop.snapshot().await.map(workspace::annotated),
        "models" => s.models.list().await,
        "rule" => s.store.rule().await.map(|r| json!({"rule":r})),
        "rules" => match s.store.rules().await {
            Ok(rules) => {
                let monitors = s.monitor.lock().await.groups(&rules);
                Ok(json!({"rules":rules,"monitors":monitors}))
            }
            Err(e) => Err(e),
        },
        "policy" => policy::settings(&s, text(&params, "chat")).await,
        "overview" => {
            let (a, d, r, models) = tokio::join!(
                s.archive.overview(),
                s.store.summary(),
                s.store.rules(),
                s.models.list()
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
                json!({"version":VERSION,"archive":a.unwrap_or_else(|e|json!({"error":e})),"deliveries":d.unwrap_or_else(|e|json!({"error":e})),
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
        "open" => workspace::open(&s, &v).await,
        "generate" => s.models.generate(v).await,
        "models" => s.models.save(v).await,
        "capture" => workspace::capture(&s, &v).await,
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
// Limit the compatibility layer to the existing management service. No supplied
// host, credentials, upstream redirects, or cookie headers pass through here.
async fn compat(State(s): State<Shared>, req: Request) -> Response {
    let path = req.uri().path().to_string();
    let resource = req.uri().path_and_query().unwrap().as_str().to_owned();
    if resource.starts_with("//")
        || resource.contains('\\')
        || path.contains("..")
        || path == "/api/desktop/open"
    {
        return error(StatusCode::NOT_FOUND, "接口不存在");
    }
    let mut request = s
        .http
        .request(req.method().clone(), format!("{}{}", s.legacy, resource));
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
            // The classic editor may update unrelated fields but cannot switch the server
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
        request = request
            .header("content-type", "application/json")
            .body(data)
    }
    let Ok(up) = request.send().await else {
        return error(StatusCode::BAD_GATEWAY, "兼容服务暂时不可用");
    };
    let mut b = Response::builder().status(up.status());
    for k in [
        header::CONTENT_TYPE,
        header::CONTENT_DISPOSITION,
        header::CONTENT_RANGE,
        header::ACCEPT_RANGES,
    ] {
        if let Some(v) = up.headers().get(&k) {
            b = b.header(k, v);
        }
    }
    let body = Body::from_stream(up.bytes_stream());
    b.body(body).unwrap()
}
fn app(s: Shared, public: PathBuf) -> Router {
    Router::new()
        .route("/v1/{page}", get(view).post(update))
        .route("/api/{*path}", get(compat).post(compat))
        .route("/media/{*path}", get(compat))
        .fallback_service(ServeDir::new(public))
        .layer(DefaultBodyLimit::max(256 * 1024))
        .layer(middleware::from_fn(protect))
        .with_state(s)
}
#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt().with_target(false).init();
    let root = PathBuf::from(env::var("RUNTIME_DIR").unwrap_or_else(|_| "/runtime".into()));
    let legacy = env::var("LEGACY_URL")
        .unwrap_or_else(|_| "http://wechat-agent-console:8078".into())
        .trim_end_matches('/')
        .to_owned();
    let state = Arc::new(App {
        archive: archive::Archive::new(root),
        store: store::Store::init(PathBuf::from(
            env::var("WORKSPACE_DATA").unwrap_or_else(|_| "/data".into()),
        ))?,
        desktop: desktop::Desktop::from_env(),
        models: models::Models::new(legacy.clone()),
        legacy,
        http: reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(180))
            .connect_timeout(Duration::from_secs(4))
            .redirect(reqwest::redirect::Policy::none())
            .build()?,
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
    tokio::spawn(workspace::watcher(state.clone()));
    axum::serve(listener, app(state, public.into())).await?;
    Ok(())
}
