//! Exercise the real router with isolated storage. The desktop cannot issue
//! commands and model profiles are synthetic. Only the compatibility test
//! uses a socket, bound to a disposable loopback server.

use super::*;
use axum::http::{HeaderMap, HeaderValue};
use std::fs;
use tempfile::{tempdir, TempDir};
use tower::ServiceExt;

const HOST: &str = "console.test:8078";
const MODEL_SECRET: &str = "fixture-only-model-private";
const PRIVATE_URL: &str = "fixture-only-private-url";
const CLIENT_SECRET: &str = "fixture-only-client-auth";
const UPSTREAM_SECRET: &str = "fixture-only-upstream-header";

struct Fixture {
    router: Router,
    _root: TempDir,
}

impl Fixture {
    fn offline() -> Self {
        Self::new(String::new())
    }

    fn new(legacy: String) -> Self {
        let tmp = tempdir().unwrap();
        let public = tmp.path().join("public");
        fs::create_dir_all(public.join("assets")).unwrap();
        fs::write(public.join("index.html"), "<main>mock workspace</main>").unwrap();
        fs::write(public.join("assets/theme.css"), ":root { color: green }").unwrap();
        let config = tmp.path().join("config.json");
        let data = json!({
            "active_llm_profile_id":"demo",
            "llm_profiles":[
                {"id":"demo","name":"Demo","model":"model-test","api_key":MODEL_SECRET,
                 "base_url":"http://127.0.0.1:0/v1","provider_error":MODEL_SECRET},
                {"id":"legacy","name":"Legacy","model":"legacy-test","api_key":MODEL_SECRET,
                 "base_url":format!("http://127.0.0.1:0/v1?key={PRIVATE_URL}")}
            ],
            "login_guard":{"notify_token":MODEL_SECRET}
        });
        fs::write(&config, data.to_string()).unwrap();
        let shared = Arc::new(App {
            legacy,
            http: reqwest::Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(2))
                .build()
                .unwrap(),
            store: store::Store::init(tmp.path().join("workspace")).unwrap(),
            archive: archive::Archive::new(tmp.path().join("archive")),
            models: models::Models::offline(config),
            desktop: desktop::Desktop::offline(),
            write: Mutex::new(()),
            monitor: Mutex::new(Default::default()),
        });
        Self {
            router: app(shared, public),
            _root: tmp,
        }
    }

    async fn call(&self, req: Request, status: StatusCode) -> (HeaderMap, String) {
        let res = self.router.clone().oneshot(req).await.unwrap();
        assert_eq!(res.status(), status);
        let (parts, body) = res.into_parts();
        // Error and cross-origin rejection branches must also pass through
        // the outer response policy.
        assert_eq!(parts.headers[header::CACHE_CONTROL], "no-store");
        assert_eq!(parts.headers[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
        assert_eq!(parts.headers[header::X_FRAME_OPTIONS], "SAMEORIGIN");
        assert_eq!(parts.headers[header::REFERRER_POLICY], "same-origin");
        let bytes = to_bytes(body, 1024 * 1024).await.unwrap();
        let text = String::from_utf8(bytes.to_vec()).unwrap();
        for marker in [MODEL_SECRET, PRIVATE_URL, CLIENT_SECRET, UPSTREAM_SECRET] {
            assert!(!text.contains(marker));
            assert!(!parts
                .headers
                .values()
                .any(|v| v.to_str().unwrap_or("").contains(marker)));
        }
        (parts.headers, text)
    }

    async fn json(&self, req: Request, status: StatusCode) -> Value {
        let (headers, text) = self.call(req, status).await;
        assert!(headers[header::CONTENT_TYPE]
            .to_str()
            .unwrap()
            .starts_with("application/json"));
        serde_json::from_str(&text).unwrap()
    }
}

fn get_request(path: &str) -> Request {
    Request::get(path)
        .header(header::HOST, HOST)
        .body(Body::empty())
        .unwrap()
}

fn submit(path: &str, data: Value) -> Request {
    Request::post(path)
        .header(header::HOST, HOST)
        .header(header::ORIGIN, format!("https://{HOST}"))
        .header(header::CONTENT_TYPE, "application/json; charset=utf-8")
        .body(Body::from(data.to_string()))
        .unwrap()
}

#[tokio::test]
async fn health_and_assets_have_private_response_headers() {
    let f = Fixture::offline();
    let (_, data) = f.call(get_request("/v1/health"), StatusCode::OK).await;
    assert_eq!(
        serde_json::from_str::<Value>(&data).unwrap(),
        json!({"ok":true,"runtime":"rust","version":VERSION})
    );
    let (_, index) = f.call(get_request("/"), StatusCode::OK).await;
    assert!(index.contains("mock workspace"));
    let (h, css) = f
        .call(get_request("/assets/theme.css"), StatusCode::OK)
        .await;
    assert!(css.contains("color: green"));
    assert!(h[header::CONTENT_TYPE]
        .to_str()
        .unwrap()
        .starts_with("text/css"));
    for path in [
        "/config.json",
        "/workspace/workspace.sqlite3",
        "/v1/missing",
        "/assets/missing.js",
    ] {
        f.call(get_request(path), StatusCode::NOT_FOUND).await;
    }
}

#[tokio::test]
async fn csrf_and_content_type_checks_apply_before_native_or_classic_operations() {
    let f = Fixture::offline();
    for path in ["/v1/rule", "/api/config"] {
        for (name, value) in [
            ("origin", "https://foreign.test"),
            ("origin", "https://console.test:9000"),
            ("origin", "null"),
            ("content-type", "text/plain"),
            ("content-type", "application/x-www-form-urlencoded"),
            ("sec-fetch-site", "cross-site"),
        ] {
            let mut req = submit(path, json!({}));
            req.headers_mut()
                .insert(name, HeaderValue::from_static(value));
            let err = f.json(req, StatusCode::FORBIDDEN).await;
            assert_eq!(err["ok"], false);
        }
        let mut req = submit(path, json!({}));
        req.headers_mut().remove(header::CONTENT_TYPE);
        f.call(req, StatusCode::FORBIDDEN).await;
    }
    let get_rule = || get_request("/v1/rule");
    let original = f.json(get_rule(), StatusCode::OK).await;
    assert_eq!(original["rule"]["mode"], "off");
    let saved = f
        .json(
            submit(
                "/v1/rule",
                json!({"rule":{"mode":"off","cooldown":90,"trigger":"示例"}}),
            ),
            StatusCode::OK,
        )
        .await;
    assert_eq!(saved["rule"]["trigger"], "示例");
    assert_eq!(
        f.json(get_rule(), StatusCode::OK).await["rule"],
        saved["rule"]
    );
}

#[tokio::test]
async fn malformed_recipient_body_or_confirmation_never_reach_the_desktop_or_outbox() {
    let f = Fixture::offline();
    let message = json!({"chat":"模拟群","text":"模拟正文","confirmed":true,"request_id":"request-test-123456"});
    for (key, value) in [
        ("chat", json!("")),
        ("chat", json!(" 模拟群")),
        ("chat", json!("模拟\n群")),
        ("text", json!("")),
        ("text", json!("  ")),
        ("text", json!("@所有人")),
        ("confirmed", Value::Null),
        ("confirmed", json!(false)),
        ("confirmed", json!("true")),
        ("request_id", json!("short")),
    ] {
        let mut body = message.clone();
        body[key] = value;
        let result = f
            .json(submit("/v1/send", body), StatusCode::UNPROCESSABLE_ENTITY)
            .await;
        assert_eq!(result["ok"], false);
        assert_ne!(result["error"], "模拟桌面未启用");
    }
    let mut implicit = message.clone();
    implicit.as_object_mut().unwrap().remove("confirmed");
    let result = f
        .json(
            submit("/v1/send", implicit),
            StatusCode::UNPROCESSABLE_ENTITY,
        )
        .await;
    assert!(result["error"].as_str().unwrap().contains("确认"));
    let offline = f
        .json(
            submit("/v1/send", message),
            StatusCode::UNPROCESSABLE_ENTITY,
        )
        .await;
    assert_eq!(offline["error"], "模拟桌面未启用");
    assert_eq!(
        f.json(get_request("/v1/deliveries"), StatusCode::OK).await["items"],
        json!([])
    );
}

#[tokio::test]
async fn models_and_overview_only_expose_public_metadata() {
    let f = Fixture::offline();
    let catalog = f.json(get_request("/v1/models"), StatusCode::OK).await;
    assert_eq!(catalog["profiles"][0]["active"], true);
    assert_eq!(catalog["profiles"][0]["configured"], true);
    assert_eq!(catalog["profiles"][1]["base_url"], "");
    for row in catalog["profiles"].as_array().unwrap() {
        for key in ["api_key", "api_key_tail", "provider_error", "notify_token"] {
            assert!(row.get(key).is_none());
        }
    }
    let overview = f.json(get_request("/v1/overview"), StatusCode::OK).await;
    assert_eq!(overview["models"], catalog);
    for body in [
        json!({"profile_id":"missing","prompt":"fixture"}),
        json!({"prompt":""}),
        json!({"profile_id":"legacy","prompt":"fixture"}),
    ] {
        let result = f
            .json(
                submit("/v1/generate", body),
                StatusCode::UNPROCESSABLE_ENTITY,
            )
            .await;
        assert_eq!(result["ok"], false);
    }
}

#[tokio::test]
async fn classic_configuration_cannot_replace_model_secrets_or_open_a_chat_directly() {
    let f = Fixture::offline();
    for profile in [
        json!({"id":"demo","api_key":MODEL_SECRET,"base_url":"http://127.0.0.1:0/v1"}),
        json!({"id":"demo","base_url":"http://127.0.0.1:0/different"}),
    ] {
        let cfg = json!({"llm_profiles":[profile]});
        for (path, body) in [
            ("/api/config", cfg.clone()),
            ("/api/test-llm", json!({"config":cfg})),
        ] {
            f.call(submit(path, body), StatusCode::BAD_REQUEST).await;
        }
    }
    f.call(get_request("/api/desktop/open"), StatusCode::NOT_FOUND)
        .await;
    f.call(
        submit("/api/desktop/open", json!({"chat":"模拟群"})),
        StatusCode::NOT_FOUND,
    )
    .await;
}

#[tokio::test]
async fn workspace_rule_excludes_legacy_sender_and_manual_polling() {
    let f = Fixture::offline();
    let store = store::Store::init(f._root.path().join("workspace")).unwrap();
    let rule = store::Rule {
        mode: "auto".into(),
        chat: "模拟群".into(),
        strategy: "persona".into(),
        ..store.rule().await.unwrap()
    };
    store.save(&rule).await.unwrap();
    for (path, body) in [
        ("/api/config", json!({"reply_sender":{"enabled":true}})),
        ("/api/reply/auto-run-once", json!({})),
    ] {
        f.call(submit(path, body), StatusCode::CONFLICT).await;
    }
    f.call(
        get_request("/internal/workspace/plan"),
        StatusCode::NOT_FOUND,
    )
    .await;
}

#[tokio::test]
async fn compatibility_headers_are_isolated_in_both_directions() {
    let upstream = Router::new()
        .route(
            "/",
            get(|| async { axum::response::Html("<body>classic</body>") }),
        )
        .route(
            "/api/mock",
            get(|h: HeaderMap| async move {
                let private = h.contains_key(header::COOKIE)
                    || h.contains_key(header::AUTHORIZATION)
                    || h.contains_key("x-api-key")
                    || h[header::HOST] == HOST;
                Response::builder()
                    .status(200)
                    .header(header::SET_COOKIE, UPSTREAM_SECRET)
                    .header(header::WWW_AUTHENTICATE, UPSTREAM_SECRET)
                    .header("x-internal-detail", UPSTREAM_SECRET)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(json!({"private":private}).to_string()))
                    .unwrap()
            }),
        )
        .route(
            "/api/redirect",
            get(|| async {
                Response::builder()
                    .status(307)
                    .header(header::LOCATION, "/api/mock")
                    .body(Body::empty())
                    .unwrap()
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let f = Fixture::new(format!("http://{}", listener.local_addr().unwrap()));
    let server = tokio::spawn(async move { axum::serve(listener, upstream).await.unwrap() });
    let mut req = get_request("/api/mock");
    for key in ["authorization", "cookie", "x-api-key"] {
        req.headers_mut()
            .insert(key, HeaderValue::from_static(CLIENT_SECRET));
    }
    let body = f.json(req, StatusCode::OK).await;
    assert_eq!(body, json!({"private":false}));
    let (h, _) = f
        .call(get_request("/api/redirect"), StatusCode::TEMPORARY_REDIRECT)
        .await;
    assert!(!h.contains_key(header::LOCATION));
    for path in ["/classic", "/classic/", "/styles.css", "/app.js"] {
        f.call(get_request(path), StatusCode::NOT_FOUND).await;
    }
    server.abort();
}
