//! OpenAI-compatible models. Credential updates share the native settings file lock.
use reqwest::{redirect::Policy, Client, Response, Url};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    net::{IpAddr, Ipv4Addr, SocketAddr},
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{net::lookup_host, sync::Mutex, time::timeout};
use uuid::Uuid;

type Output = Result<Value, String>;

#[derive(Clone)]
pub struct Models {
    config: PathBuf,
    local_origins: Vec<String>,
    writer: Arc<Mutex<()>>,
}

#[derive(Deserialize)]
struct Config {
    active_llm_profile_id: String,
    llm_profiles: Vec<Profile>,
}

// Positive list of public fields. Never forward arbitrary config, provider
// diagnostics, partial keys, or the legacy health cache to the browser.
#[derive(Deserialize, Serialize)]
#[serde(default)]
struct Profile {
    id: String,
    name: String,
    base_url: String,
    model: String,
    #[serde(skip_serializing)]
    api_key: String,
    #[serde(skip_serializing)]
    allow_empty_api_key: bool,
    temperature: f64,
    context_window: u32,
    max_tokens: u32,
    timeout_seconds: u32,
    health_check_enabled: bool,
    health_check_interval_seconds: u32,
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            base_url: String::new(),
            model: String::new(),
            api_key: String::new(),
            allow_empty_api_key: false,
            temperature: 0.4,
            context_window: 1_000_000,
            max_tokens: 512,
            timeout_seconds: 30,
            health_check_enabled: false,
            health_check_interval_seconds: 120,
        }
    }
}

impl Profile {
    fn public(&self, active: &str) -> Value {
        let mut item = json!(self);
        if base_url(&self.base_url).is_err() {
            // A migrated URL may contain embedded credentials.
            item["base_url"] = json!("");
        }
        item["active"] = json!(self.id == active);
        item["configured"] = json!(!self.api_key.trim().is_empty() || self.allow_empty_api_key);
        item
    }

    fn validate(&self) -> Result<(), String> {
        if self.id.is_empty()
            || self.id.len() > 128
            || self.id.starts_with('-')
            || self.id.ends_with('-')
            || !self
                .id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
        {
            return Err("模型配置 ID 无效".into());
        }
        if self.model.is_empty()
            || self.model.len() > 256
            || self.name.len() > 256
            || [&self.model, &self.name, &self.api_key]
                .iter()
                .any(|s| s.chars().any(char::is_control))
            || self.api_key.len() > 8192
        {
            return Err("请检查配置名称、模型名称和密钥格式".into());
        }
        if !(0.0..=2.0).contains(&self.temperature)
            || !(4096..=2_000_000).contains(&self.context_window)
            || !(16..=8192).contains(&self.max_tokens)
            || !(3..=120).contains(&self.timeout_seconds)
            || !(15..=3600).contains(&self.health_check_interval_seconds)
        {
            return Err("模型参数超出范围，请检查温度、上下文、输出长度和时间设置".into());
        }
        Ok(())
    }
}

fn base_url(raw: &str) -> Result<Url, String> {
    let invalid = "请使用不含用户、密码、查询参数或片段的模型服务地址";
    let url = Url::parse(raw).map_err(|_| invalid)?;
    if raw.len() > 2048
        || raw
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || c == '\\')
        || !matches!(url.scheme(), "https" | "http")
        || !url.has_host()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(invalid.into());
    }
    Ok(url)
}

fn public_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !ip.is_private()
        && !ip.is_loopback()
        && !ip.is_link_local()
        && !ip.is_documentation()
        && !matches!(
            (a, b, c),
            (0 | 224..=255, _, _)
                | (100, 64..=127, _)
                | (192, 0, 0)
                | (192, 88, 99)
                | (198, 18 | 19, _)
        )
}

pub(crate) fn public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => public_v4(ip),
        IpAddr::V6(ip) => {
            let [a, b, ..] = ip.segments();
            (0x2000..=0x3fff).contains(&a)
                && !matches!(
                    (a, b),
                    (0x2001, 0..=0x1ff | 0xdb8) | (0x2002, _) | (0x3fff, 0..=0xfff)
                )
        }
    }
}

fn client() -> reqwest::ClientBuilder {
    Client::builder()
        .no_proxy()
        .redirect(Policy::none())
        .connect_timeout(Duration::from_secs(6))
}

async fn response_json(mut response: Response) -> Output {
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|err| {
        if err.is_timeout() {
            "模型响应超时，未收到完整内容"
        } else {
            "未完整收到服务响应"
        }
    })? {
        if bytes.len() + chunk.len() > 3_000_000 {
            return Err("服务响应过大".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|_| "服务返回的 JSON 格式无效".into())
}

impl Models {
    #[cfg(test)]
    pub(crate) fn offline(config: PathBuf) -> Self {
        Self {
            config,
            local_origins: vec![],
            writer: Arc::new(Mutex::new(())),
        }
    }

    pub fn new() -> Self {
        Self {
            config: std::env::var_os("CONSOLE_CONFIG")
                .map(PathBuf::from)
                .unwrap_or_else(|| "/runtime/agent-console/config.json".into()),
            local_origins: std::env::var("MODEL_ALLOWED_ORIGINS")
                .unwrap_or_default()
                .split(',')
                .map(|s| s.trim().trim_end_matches('/').to_owned())
                .filter(|s| !s.is_empty())
                .collect(),
            writer: Arc::new(Mutex::new(())),
        }
    }

    pub(crate) fn settings(&self) -> Output {
        #[cfg(test)]
        {
            serde_json::from_slice(&std::fs::read(&self.config).map_err(|_| "读取测试配置失败")?)
                .map_err(|_| "配置无效".to_owned())
        }
        #[cfg(not(test))]
        {
            crate::native_admin::config()
        }
    }

    async fn load(&self) -> Result<Config, String> {
        let bytes = tokio::fs::read(&self.config)
            .await
            .map_err(|_| "无法读取模型配置，请检查 CONSOLE_CONFIG 和目录挂载")?;
        let cfg: Config =
            serde_json::from_slice(&bytes).map_err(|_| "模型配置格式无效，请检查 llm_profiles")?;
        if cfg.llm_profiles.is_empty()
            || !cfg
                .llm_profiles
                .iter()
                .any(|p| p.id == cfg.active_llm_profile_id)
        {
            return Err("没有可用的当前模型配置".into());
        }
        Ok(cfg)
    }

    pub async fn list(&self) -> Output {
        let cfg = self.load().await?;
        let profiles: Vec<_> = cfg
            .llm_profiles
            .iter()
            .map(|p| p.public(&cfg.active_llm_profile_id))
            .collect();
        Ok(json!({"ok": true, "active_id": cfg.active_llm_profile_id, "profiles": profiles}))
    }

    // The model endpoint is selected exclusively from persisted server settings.
    // Resolve once and pin the checked addresses for this one request. Only
    // deployment operators can opt a specific private/model origin into use.
    pub(crate) async fn provider(&self, url: &Url) -> Result<Client, String> {
        let trusted = self
            .local_origins
            .contains(&url.origin().ascii_serialization());
        Self::checked_client(url, trusted).await
    }

    // Never allow external content, e.g. candidate image URLs, to select a
    // private model origin explicitly allowed for the operator's own models.
    pub(crate) async fn public_client(url: &Url) -> Result<Client, String> {
        Self::checked_client(url, false).await
    }

    async fn checked_client(url: &Url, trusted: bool) -> Result<Client, String> {
        if !trusted && url.scheme() != "https" {
            return Err("请使用 HTTPS。自建服务须由管理员设置 MODEL_ALLOWED_ORIGINS".into());
        }
        let host = url
            .host_str()
            .ok_or("缺少模型服务主机")?
            .trim_matches(['[', ']']);
        let port = url.port_or_known_default().ok_or("无效的模型服务端口")?;
        let addrs: Vec<SocketAddr> = timeout(Duration::from_secs(5), lookup_host((host, port)))
            .await
            .map_err(|_| "解析模型服务地址超时")?
            .map_err(|_| "无法解析模型服务地址")?
            .collect();
        if addrs.is_empty() || (!trusted && addrs.iter().any(|s| !public_ip(s.ip()))) {
            return Err("该地址无法公网访问。自建服务须由管理员设置 MODEL_ALLOWED_ORIGINS".into());
        }
        client()
            .resolve_to_addrs(host, &addrs)
            .build()
            .map_err(|_| "无法初始化模型连接".into())
    }

    pub async fn save(&self, input: Value) -> Output {
        let _guard = self.writer.lock().await;
        let cfg = self.load().await?;
        let (patch, changed_url) = model_patch(&cfg, &input)?;
        if let Some(url) = changed_url {
            self.provider(&url).await?;
        }
        crate::native_admin::patch_at(&self.config, &patch)?;
        self.list().await
    }

    pub async fn generate(&self, input: Value) -> Output {
        let cfg = self.load().await?;
        let id = input
            .get("profile_id")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or(&cfg.active_llm_profile_id);
        let p = cfg
            .llm_profiles
            .iter()
            .find(|p| p.id == id)
            .ok_or("找不到指定的模型配置")?;
        p.validate()?;
        if p.api_key.is_empty() && !p.allow_empty_api_key {
            return Err("请先为所选模型配置 API 密钥".into());
        }
        let prompt = input["prompt"].as_str().unwrap_or("").trim();
        let system = input["system"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("请用简洁自然的中文回答。只给出最终回复。");
        if prompt.is_empty() || prompt.len() > 65_536 || system.len() > 32_768 {
            return Err("请输入有效的测试内容，提示与正文不能过长".into());
        }
        let start = Instant::now();
        let url = base_url(&p.base_url)?;
        let endpoint = format!("{}/chat/completions", url.as_str().trim_end_matches('/'));
        let extract = input["memory_extract"] == true;
        let (max_tokens, temperature, timeout_seconds) = if extract {
            (
                p.max_tokens.max(4096),
                p.temperature.min(0.35),
                p.timeout_seconds.max(90),
            )
        } else if input["topic_review"] == true {
            // One structured verdict, including the model's reasoning token
            // budget. A truncated result is never retried or partially sent.
            (p.max_tokens.max(1024), p.temperature, p.timeout_seconds)
        } else {
            (p.max_tokens, p.temperature, p.timeout_seconds)
        };
        let mut request = self
            .provider(&url)
            .await?
            .post(endpoint)
            .timeout(Duration::from_secs(timeout_seconds as u64))
            .json(&json!({
                "model": p.model, "temperature": temperature, "max_tokens": max_tokens,
                "messages": [{"role":"system","content":system},{"role":"user","content":prompt}],
                "stream": false
            }));
        if !p.api_key.is_empty() {
            request = request.bearer_auth(&p.api_key);
        }
        let response = request.send().await.map_err(|e| {
            if e.is_timeout() {
                "模型响应超时，请检查服务或增加超时时间"
            } else {
                "模型连接失败，请检查地址、网络和证书"
            }
        })?;
        if !response.status().is_success() {
            return Err(match response.status().as_u16() {
                401 | 403 => "模型认证失败，请检查密钥和模型权限".into(),
                402 => "模型服务余额不足".into(),
                404 => "模型或接口不存在，请检查模型名称与基础地址".into(),
                429 => "模型请求过于频繁或额度不足".into(),
                code => format!("模型服务返回 HTTP {code}"),
            });
        }
        let data = response_json(response).await?;
        let text = completion_text(&data, &p.api_key)?;
        let usage = &data["usage"];
        Ok(
            json!({"ok":true, "profile_id":p.id, "model":p.model, "text":text,
            "elapsed_ms":start.elapsed().as_millis(),
            "usage":{"prompt_tokens":usage["prompt_tokens"].as_u64(),
                     "completion_tokens":usage["completion_tokens"].as_u64(),
                     "total_tokens":usage["total_tokens"].as_u64()}}),
        )
    }
}

fn model_patch(cfg: &Config, input: &Value) -> Result<(Value, Option<Url>), String> {
    let mut active = input["active_id"]
        .as_str()
        .unwrap_or(&cfg.active_llm_profile_id)
        .to_owned();
    let mut payload = json!({});
    let mut changed_url = None;
    let mut ids: Vec<_> = cfg
        .llm_profiles
        .iter()
        .map(|p| json!({"id":p.id}))
        .collect();
    if input.get("profile").is_some() || input.get("id").is_some() || input.get("model").is_some() {
        let raw = input.get("profile").unwrap_or(input);
        let fields = raw.as_object().ok_or("请提交有效的模型配置")?;
        let id = raw["id"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| format!("model-{}", Uuid::new_v4().simple()));
        let index = cfg.llm_profiles.iter().position(|p| p.id == id);
        let old = index.map(|i| &cfg.llm_profiles[i]);
        let mut item = old
            .map(|p| json!(p))
            .unwrap_or_else(|| json!(Profile::default()));
        item["id"] = json!(id);
        for (key, val) in fields {
            if (item.get(key).is_some() && key != "id") || key == "api_key" {
                item[key] = val
                    .as_str()
                    .map(|s| json!(s.trim()))
                    .unwrap_or_else(|| val.clone());
            }
        }
        let mut profile: Profile = serde_json::from_value(item).map_err(|_| "模型字段类型无效")?;
        profile.validate()?;
        let url = base_url(&profile.base_url)?;
        profile.base_url = url.as_str().trim_end_matches('/').to_owned();
        if old
            .and_then(|p| base_url(&p.base_url).ok())
            .as_ref()
            .map(|u| u.as_str().trim_end_matches('/'))
            != Some(&profile.base_url)
        {
            if let Some(previous) = old.filter(|p| !p.api_key.is_empty()) {
                if profile.api_key.is_empty() || profile.api_key == previous.api_key {
                    return Err("变更模型地址后请填写新的密钥，不能沿用原地址的密钥".into());
                }
            }
            changed_url = Some(url);
        }
        let mut wire = json!(profile);
        if !profile.api_key.is_empty() {
            wire["api_key"] = json!(profile.api_key);
        }
        if let Some(i) = index {
            ids[i] = wire;
        } else {
            ids.push(wire);
        }
        if raw["active"] == true || input["active"] == true {
            active = id;
        }
        payload["llm_profiles"] = json!(ids);
    } else if input["active_id"].as_str().is_none() {
        return Err("请选择需要修改的模型配置".into());
    }
    if !ids.iter().any(|entry| entry["id"] == active) {
        return Err("找不到指定的当前模型".into());
    }
    payload["active_llm_profile_id"] = json!(active);
    Ok((payload, changed_url))
}

pub(crate) fn completion_text(data: &Value, key: &str) -> Result<String, String> {
    let choice = &data["choices"][0];
    match choice["finish_reason"].as_str() {
        Some("length") => return Err("模型输出已截断，请增加最大输出长度".into()),
        Some("stop" | "end_turn") | None => {}
        _ => return Err("模型没有给出完整的文本答复".into()),
    }
    let content = &choice["message"]["content"];
    let text = match content {
        Value::Array(parts) => parts
            .iter()
            .filter(|p| matches!(p["type"].as_str(), Some("text" | "output_text") | None))
            .filter_map(|p| p["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n"),
        _ => content
            .as_str()
            .or_else(|| choice["text"].as_str())
            .unwrap_or("")
            .to_owned(),
    };
    let text = text.trim();
    if text.is_empty() || text.contains("<think>") || (!key.is_empty() && text.contains(key)) {
        return Err("未获得可用的最终答复，请检查模型输出".into());
    }
    Ok(text.to_owned())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use axum::{http::HeaderMap, response::Redirect, routing::post, Json, Router};
    use tempfile::TempDir;
    use tokio::net::TcpListener;

    fn fixture(base: &str) -> Value {
        json!({
            "active_llm_profile_id":"demo",
            "llm_profiles":[
                {"id":"demo","name":"测试","base_url":base,"model":"deepseek-chat",
                 "api_key":"mock-secret","health":{"message":"private diagnostic"}},
                {"id":"backup","model":"backup","base_url":"https://other.invalid/v1","api_key":"other-key"}
            ],
            "agent":{"enabled":true,"auto_reply_enabled":true,"name":"模拟","aliases":["小风"],"personality":"谨慎"},
            "reply_sender":{"enabled":false,"send_delay_min_seconds":0,"send_delay_max_seconds":0},
            "talk_modes":{"normal":{"label":"正常","threshold":38}},
            "unrelated":{"token":"unrelated-secret"}
        })
    }

    pub(crate) fn model_fixture(origin: &str) -> (TempDir, Models) {
        let root = tempfile::tempdir().unwrap();
        let mut service = Models::new();
        service.config = root.path().join("config.json");
        service.local_origins = vec![origin.to_owned()];
        let config = fixture(&format!("{origin}/v1"));
        std::fs::write(&service.config, config.to_string()).unwrap();
        (root, service)
    }

    #[tokio::test]
    async fn redact_and_select_without_overwriting_settings() {
        let (_tmp, service) = model_fixture("https://model.invalid");
        let public = service.list().await.unwrap();
        assert_eq!(public["active_id"], "demo");
        assert_eq!(public["profiles"][0]["configured"], true);
        assert_eq!(public["profiles"][1]["active"], false);
        for hidden in [
            "api_key",
            "mock-secret",
            "other-key",
            "diagnostic",
            "unrelated",
        ] {
            assert!(!public.to_string().contains(hidden));
        }
        let config = service.load().await.unwrap();
        let (patch, url) = model_patch(&config, &json!({"active_id":"backup"})).unwrap();
        assert_eq!(patch, json!({"active_llm_profile_id":"backup"}));
        assert!(url.is_none());
        assert!(model_patch(&config, &json!({"active_id":"missing"})).is_err());
    }

    #[test]
    fn patch_uses_ids_only_for_unchanged_profiles_and_omits_saved_keys() {
        let config: Config = serde_json::from_value(fixture("https://model.invalid/v1")).unwrap();
        let (patch, url) = model_patch(&config, &json!({
            "profile":{"id":"demo","temperature":0.2,"api_key":" ","base_url":"https://model.invalid/v1/",
                       "allow_empty_api_key":true,"dangerous":"ignored"},
            "reply_sender":{"enabled":true}
        })).unwrap();
        assert!(url.is_none());
        assert_eq!(patch["llm_profiles"][0]["temperature"], 0.2);
        assert_eq!(patch["llm_profiles"][1], json!({"id":"backup"}));
        for hidden in [
            "api_key",
            "mock-secret",
            "dangerous",
            "reply_sender",
            "other-key",
        ] {
            assert!(!patch.to_string().contains(hidden));
        }
        let (new, url) = model_patch(
            &config,
            &json!({"profile":{
                "model":"new","base_url":"https://new.invalid/v1","api_key":"new-key","active":true
            }}),
        )
        .unwrap();
        assert!(url.is_some());
        assert_eq!(new["active_llm_profile_id"], new["llm_profiles"][2]["id"]);
        assert_eq!(new["llm_profiles"][2]["api_key"], "new-key");
    }

    #[test]
    fn address_changes_cannot_forward_an_existing_key() {
        let config: Config = serde_json::from_value(fixture("https://model.invalid/v1")).unwrap();
        for address in [
            "https://other.invalid/v1",
            "https://model.invalid/other",
            "https://model.invalid:8888/v1",
            "http://model.invalid/v1",
        ] {
            for key in ["", "mock-secret"] {
                assert!(model_patch(
                    &config,
                    &json!({
                        "id":"demo","base_url":address,"api_key":key
                    })
                )
                .is_err());
            }
        }
        for raw in [
            "file:///etc/",
            "https://me:key@a.invalid",
            "https://a.invalid?secret=1",
            "https://a.invalid/#data",
            "https://a.invalid/\r\n",
        ] {
            assert!(base_url(raw).is_err());
        }
        assert!(model_patch(&config, &json!({"id":"demo","max_tokens":100000})).is_err());
    }

    #[tokio::test]
    async fn reject_non_public_addresses_and_plain_http_without_operator_opt_in() {
        for addr in [
            "0.0.0.0",
            "127.0.0.1",
            "192.168.0.1",
            "10.0.0.1",
            "172.16.1.1",
            "100.64.0.3",
            "169.254.169.254",
            "::1",
            "::ffff:127.0.0.1",
            "fd00::1",
            "fe80::1",
        ] {
            assert!(!public_ip(addr.parse().unwrap()));
        }
        let (_tmp, mut service) = model_fixture("https://127.0.0.1");
        service.local_origins.clear();
        for target in ["https://127.1", "http://127.0.0.1:8080", "https://[::1]"] {
            assert!(service.provider(&base_url(target).unwrap()).await.is_err());
        }
    }

    #[test]
    fn no_partial_reasoning_truncation_or_secret_in_completion() {
        let message = |value| json!({"choices":[{"message":{"content":value,"reasoning_content":"private"}}]});
        let secret = "test-secret";
        let blocks =
            message(json!([{"type":"reasoning","text":"private"},{"type":"text","text":"完成"}]));
        assert_eq!(completion_text(&blocks, secret).unwrap(), "完成");
        for data in [
            message(Value::Null),
            message(json!(secret)),
            message(json!("<think>private")),
            json!({"choices":[{"finish_reason":"length","text":"一半"}]}),
        ] {
            assert!(completion_text(&data, secret).is_err());
        }
    }

    #[tokio::test]
    async fn native_save_and_completion_use_only_configured_endpoints() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let (_tmp, service) = model_fixture(&origin);
        let app = Router::new().route(
            "/v1/chat/completions",
            post(|headers: HeaderMap, Json(input): Json<Value>| async move {
                assert_eq!(headers["authorization"], "Bearer mock-secret");
                assert_eq!(input["model"], "deepseek-chat");
                assert_eq!(input["messages"][0]["content"], "提示");
                assert_eq!(input["messages"][1]["content"], "测试");
                Json(json!({
                    "choices":[{"message":{"content":"连接正常","reasoning_content":"private"}}],
                    "usage":{"total_tokens":10,"private_message":"private"}
                }))
            }),
        );
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let saved = service
            .save(json!({"profile":{"id":"demo","name":"改名"}}))
            .await
            .unwrap();
        assert_eq!(saved["profiles"][0]["name"], "改名");
        assert!(!saved.to_string().contains("not-for-users"));
        let output = service.generate(json!({
            "prompt":"测试", "system":"提示", "base_url":"http://127.0.0.1:1", "api_key":"not-used"
        })).await.unwrap();
        assert_eq!(output["text"], "连接正常");
        assert_eq!(output["usage"]["total_tokens"], 10);
        assert!(!output.to_string().contains("private"));
        server.abort();
    }

    #[tokio::test]
    async fn never_follow_provider_redirects_or_bubble_up_provider_errors() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let (_tmp, service) = model_fixture(&origin);
        let app = Router::new()
            .route(
                "/v1/chat/completions",
                post(|| async { Redirect::temporary("/wrong?credential=private") }),
            )
            .route(
                "/wrong",
                post(|| async { Json(json!({"choices":[{"message":{"content":"redirected"}}]})) }),
            );
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let error = service
            .generate(json!({"prompt":"测试"}))
            .await
            .unwrap_err();
        assert!(error.contains("307"));
        assert!(!error.contains("private"));
        server.abort();
    }
}
