//! Direct Pelorus control. Treat the UI as untrusted, changing input. No
//! desktop write is replayed, even if the HTTP outcome is unknown.

mod actions;
mod catalog;
pub(crate) mod history;
pub(crate) use history::HistoryRow;
mod intake;
pub(crate) use intake::EchoWatch;
mod pages;
mod quote;
mod receipt;
mod rooms;
pub(crate) use quote::{quote_failure, Quote};
mod roster;
pub(crate) use actions::popup_cli;
#[cfg(test)]
mod tests;
mod tree;

use std::{env, fs, sync::Arc, time::Duration};

use reqwest::{redirect::Policy, Client, Url};
use serde_json::{json, Value};
use tokio::{sync::RwLock, time::sleep};

pub(crate) use tree::{image_hint, redact_quote_text, session_hint, Hint};
use tree::{Echo, Frame, Window};

// The sidebar of a folded share can be much longer than the visible row.
// Only the freshly projected tail can attest this alternate representation.
pub(crate) fn hint_matches_body(row: &Value, body: &str) -> bool {
    if row["share_kind"].is_string() {
        return row["share_preview_hash"] == crate::store::hash(body);
    }
    row["text"] == body
}

pub(crate) enum PhotoSource<'a> {
    Latest { stamp: &'a str, anchor: &'a str },
    History(&'a Value),
}

const MAX_RESPONSE: usize = 8 * 1024 * 1024;
/// This error is returned only before any UI action, so an exact-name search
/// may be attempted by an independent controller.
pub(crate) const ROSTER_YIELDED: &str = "有新消息，暂停同步";
pub const NOT_VISIBLE: &str = "未在可见会话中找到该名称";
pub(crate) const AMBIGUOUS_QUOTE: &str = "引用原文不唯一或不可见，已停止发送";
const UNCERTAIN: &str = "微信提交结果不明，请到原群核对，勿重复发送";

// A window identity or group mismatch must never be treated as a transient
// transport error. This is only used for GETs after the one keyboard action.
fn transient_echo_read(reason: &str) -> bool {
    matches!(
        reason,
        "Pelorus 连接失败或超时"
            | "Pelorus 响应中断"
            | "Pelorus 响应格式无效"
            | "Pelorus HTTP 408"
            | "Pelorus HTTP 429"
            | "Pelorus HTTP 500"
            | "Pelorus HTTP 502"
            | "Pelorus HTTP 503"
            | "Pelorus HTTP 504"
    )
}

struct Endpoint {
    http: Client,
    base: String,
    user: String,
    password: String,
    probes: receipt::Probes,
    folded: quote::FoldedProofs,
}

impl Endpoint {
    fn from_env() -> Result<Self, String> {
        let base =
            env::var("PELORUS_BASE_URL").unwrap_or_else(|_| "http://wechat-selkies:3000".into());
        let user = env::var("PELORUS_USER").unwrap_or_default();
        let password = match env::var("PELORUS_PASSWORD_FILE") {
            Ok(file) if !file.is_empty() => fs::read_to_string(file)
                .map_err(|_| "无法读取 Pelorus 密码文件")?
                .trim_end_matches(['\r', '\n'])
                .to_owned(),
            _ => env::var("PELORUS_PASSWORD").unwrap_or_default(),
        };
        let timeout = env::var("PELORUS_TIMEOUT").unwrap_or_else(|_| "5".into());
        let timeout: f64 = timeout.parse().map_err(|_| "Pelorus 超时时间无效")?;
        if !timeout.is_finite() || !(0.05..=60.0).contains(&timeout) {
            return Err("Pelorus 超时时间无效".into());
        }
        Self::new(
            &base,
            if user.is_empty() { "abc".into() } else { user },
            password,
            Duration::from_secs_f64(timeout),
        )
    }

    fn new(base: &str, user: String, password: String, timeout: Duration) -> Result<Self, String> {
        let url = Url::parse(base).map_err(|_| "Pelorus 地址无效")?;
        if !matches!(url.scheme(), "http" | "https")
            || !url.has_host()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err("Pelorus 地址无效".into());
        }
        if user.is_empty() || user.contains(':') || password.is_empty() {
            return Err("请先配置 Pelorus 登录信息".into());
        }
        let base = url.as_str().trim_end_matches('/');
        let base = base.strip_suffix("/api/pelorus").unwrap_or(base);
        let http = Client::builder()
            .no_proxy()
            .redirect(Policy::none())
            .retry(reqwest::retry::never())
            .timeout(timeout)
            .build()
            .map_err(|_| "无法初始化 Pelorus 客户端")?;
        Ok(Self {
            http,
            base: format!("{base}/api/pelorus"),
            user,
            password,
            probes: receipt::Probes::default(),
            folded: quote::FoldedProofs::default(),
        })
    }

    async fn request(&self, path: &str, payload: Option<Value>) -> Result<Value, String> {
        let url = format!("{}{path}", self.base);
        let req = match payload {
            Some(body) => self.http.post(url).json(&body),
            None => self.http.get(url),
        };
        let mut response = req
            .basic_auth(&self.user, Some(&self.password))
            .send()
            .await
            .map_err(|_| "Pelorus 连接失败或超时")?;
        if response.status() != reqwest::StatusCode::OK {
            return Err(format!("Pelorus HTTP {}", response.status().as_u16()));
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| "Pelorus 响应中断")? {
            if bytes.len() + chunk.len() > MAX_RESPONSE {
                return Err("Pelorus 响应超过大小限制".into());
            }
            bytes.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&bytes).map_err(|_| "Pelorus 响应格式无效".into())
    }

    async fn window(&self) -> Result<Window, String> {
        Window::parse(&self.request("/desktop", None).await?)
    }

    async fn frame(&self, pin: Option<&Window>) -> Result<Frame, String> {
        let window = self.pinned_window(pin).await?;
        if let Some(initial) = pin {
            window.require_same(initial)?;
        }
        let path = format!("/window/{}/tree", window.id);
        let payload = self.request(&path, None).await?;
        self.project(&window, &payload).await
    }

    // Saving a file can finish before Qt unmaps its dialog. Wait for
    // readback only. A moved window, different process or changed row
    // must still fail the caller's pre/post identity checks.
    async fn after_export(&self, pin: &Window) -> Result<Frame, String> {
        for ms in [65, 120, 210, 350, 550] {
            let now = self.pinned_window(Some(pin)).await?;
            if !now.popup && now.focused {
                break;
            }
            if now.id != pin.id || now.process_id() != pin.process_id() {
                return Err("获取图片时窗口已变化".into());
            }
            sleep(Duration::from_millis(ms)).await;
        }
        self.frame(Some(pin)).await
    }

    async fn tool(&self, window: &Window, name: &str, arguments: Value) -> Result<(), String> {
        // Window geometry and focus can change while AT-SPI enumerates rows.
        self.pinned_window(Some(window))
            .await?
            .require_same(window)?;
        let body = json!({"name":name,"arguments":arguments});
        let reply = self.request("/tool", Some(body)).await?;
        if reply["failed"] != false || !reply["text"].is_string() {
            return Err("微信桌面操作未确认".into());
        }
        Ok(())
    }
}

/// Clones share the HTTP pool and the desktop lock. Polls never see a
/// half-composed message during an open/send operation in this service.
#[derive(Clone)]
pub struct Desktop {
    endpoint: Arc<Result<Endpoint, String>>,
    lock: Arc<RwLock<()>>,
}

impl Desktop {
    // HTTP route tests must never load actual credentials or dispatch input.
    #[cfg(test)]
    pub(crate) fn offline() -> Self {
        Self {
            endpoint: Arc::new(Err("模拟桌面未启用".into())),
            lock: Arc::new(RwLock::new(())),
        }
    }

    pub fn from_env() -> Self {
        Self {
            endpoint: Arc::new(Endpoint::from_env()),
            lock: Arc::new(RwLock::new(())),
        }
    }

    fn endpoint(&self) -> Result<&Endpoint, String> {
        self.endpoint.as_ref().as_ref().map_err(Clone::clone)
    }

    pub async fn snapshot(&self) -> Result<Value, String> {
        let _read = self.lock.read().await;
        Ok(self.endpoint()?.frame(None).await?.summary())
    }

    pub(crate) async fn capture_photo(
        &self,
        title: &str,
        window: Option<u64>,
        sender: &str,
        (stamp, anchor): (&str, &str),
        limit: usize,
        verify: impl Fn(&Value) -> Option<usize>,
    ) -> Result<Vec<u8>, String> {
        let _write = self.lock.write().await;
        let ep = self.endpoint()?;
        let _photo = rooms::Export::start(title);
        let before = ep.active_room(title, window).await?;
        before.require_group(title)?;
        before.require_empty()?;
        let before_view = before.summary();
        let row = verify(&before_view).ok_or("原图对应消息已经变化")?;
        let len = before_view["messages"]
            .as_array()
            .ok_or("缺少群窗图片行")?
            .len();
        let pid = before.window.process_id().ok_or("无法核对微信进程")?;
        // Bind the actual observed row, not the last photo in the list:
        // another image may have arrived while we waited for the lease.
        let quoted = !before_view["messages"][row]["quoted_target"].is_null();
        let proof = if before.window.room.is_some() || row + 1 != len || quoted {
            let exact = before.photo_row(row).ok_or(
                if !quoted && before_view["messages"][row]["kind"] == "image" {
                    "微信原图仍在加载"
                } else {
                    "图片位置无法核对"
                },
            )?;
            if quoted != (exact["quoted"] == true)
                || (quoted
                    && (!exact["name"].is_string()
                        || before_view["messages"][row]["quoted_image_sha"] != exact["name"]))
            {
                return Err("图片引用标记已变化".into());
            }
            Some(exact)
        } else {
            None
        };
        let source = proof
            .map(PhotoSource::History)
            .unwrap_or(PhotoSource::Latest { stamp, anchor });
        let bytes = crate::native_admin::save_photo(pid, title, sender, source, limit).await?;
        let after = ep.after_export(&before.window).await?;
        after.require_group(title)?;
        after.require_empty()?;
        let confirmed = verify(&after.summary()).ok_or("获取图片时会话或消息已变化，已丢弃")?;
        if quoted && after.photo_row(confirmed) != proof {
            return Err("获取图片时会话或消息已变化，已丢弃".into());
        }
        Ok(bytes)
    }

    /// Export exactly a previously attested row. The HTTP request cannot
    /// supply geometry. It is read afresh from the pinned Pelorus window.
    pub(crate) async fn capture_history(
        &self,
        title: &str,
        sender: &str,
        expected: &Value,
        index: usize,
        limit: usize,
    ) -> Result<Vec<u8>, String> {
        let _write = self.lock.write().await;
        let ep = self.endpoint()?;
        let _photo = rooms::Export::start(title);
        let check = |f: &Frame| -> Result<Value, String> {
            f.require_group(title)?;
            f.require_empty()?;
            let frame = f.summary();
            if frame["window_id"] != expected["window_id"]
                || frame["active"] != expected["active"]
                || frame["members"] != expected["members"]
                || frame["messages"] != expected["messages"]
                || frame["panel_open"] != false
            {
                return Err("群或图片上下文已变化，请刷新核对".into());
            }
            f.photo_row(index)
                .cloned()
                .ok_or_else(|| "历史图片不在当前可见列表".into())
        };
        let before = ep
            .active_room(title, expected["window_id"].as_u64())
            .await?;
        let proof = check(&before)?;
        let pid = before.window.process_id().ok_or("无法核对微信进程")?;
        let bytes = crate::native_admin::save_photo(
            pid,
            title,
            sender,
            PhotoSource::History(&proof),
            limit,
        )
        .await?;
        let after = ep.after_export(&before.window).await?;
        if check(&after)? != proof {
            return Err("图片位置或邻近消息已变化，已丢弃".into());
        }
        Ok(bytes)
    }

    pub async fn open(&self, name: &str) -> Result<Value, String> {
        validate_name(name)?;
        if !cfg!(test) {
            if let Some(room) = self.existing_room(name).await? {
                return Ok(room);
            }
        }
        let _write = self.lock.write().await;
        let client = self.endpoint()?;
        let initial = client.frame(None).await?;
        initial.ready()?;
        let target = initial.session(name)?;
        if target.selected && initial.matches(name) {
            return Ok(initial.opened("current_chat"));
        }
        let point = target.point.ok_or("会话控件不在可点击区域")?;
        client
            .tool(&initial.window, "click", json!({"at":point}))
            .await?;
        for ms in [70, 140, 250, 400, 600] {
            sleep(Duration::from_millis(ms)).await;
            let current = client.frame(Some(&initial.window)).await?;
            current.ready()?;
            if current.matches(name) {
                return Ok(current.opened("session_list"));
            }
        }
        Err("切换后无法确认目标会话，已停止操作".into())
    }

    /// Background monitoring may only click a still-visible, unchanged row.
    /// Unlike manual open, this has no search fallback and protects both editors.
    pub(crate) async fn inspect_session(
        &self,
        observed: &Value,
        name: &str,
    ) -> Result<Value, String> {
        self.navigate(observed, name, true).await
    }
    pub(crate) async fn restore_chat(&self, observed: &Value, name: &str) -> Result<Value, String> {
        self.navigate(observed, name, false).await
    }
    async fn navigate(&self, observed: &Value, name: &str, group: bool) -> Result<Value, String> {
        validate_name(name)?;
        let source = observed["active"].as_str().ok_or("当前群不可用")?;
        let row = observed["sessions"]
            .as_array()
            .and_then(|rows| rows.iter().find(|r| r["name"] == name))
            .ok_or(NOT_VISIBLE)?;
        let _write = self.lock.write().await;
        let client = self.endpoint()?;
        let initial = client.frame(None).await?;
        if !initial.switchable() || observed["switchable"] != true {
            return Err("当前会话无法安全切换".into());
        }
        let target = initial.session(name)?;
        if target.selected
            || json!(target) != *row
            || crate::workspace::revision(&initial.summary())
                != crate::workspace::revision(observed)
        {
            return Err("当前群或目标预览已改变，取消切换".into());
        }
        let point = target.point.ok_or("目标会话不可点击")?;
        let pin = &initial.window;
        client.tool(pin, "click", json!({"at":point})).await?;
        for ms in [70, 140, 250, 400, 600] {
            sleep(Duration::from_millis(ms)).await;
            let current = client.frame(Some(pin)).await?;
            current.ready()?;
            if current.matches(name) {
                if group {
                    current.require_group(name)?;
                }
                current.require_empty()?;
                return Ok(current.summary());
            }
            if current.matches(source) {
                current.require_empty()?;
            } else if current.summary()["verified"] == true {
                return Err("切换时打开了其他会话，已停止监听本轮".into());
            }
        }
        Err("未能确认目标群，已停止本轮切换".into())
    }

    #[cfg(test)]
    async fn send(&self, name: &str, body: &str) -> Result<Value, String> {
        let revision = crate::workspace::revision(&self.snapshot().await?);
        self.send_checked(name, body, &revision).await
    }

    /// The recipient must already be the selected, uniquely verified group.
    /// Err means Return was never attempted. After Return, even a transport
    /// error is reported as uncertain and must not trigger a retry.
    pub async fn send_checked(
        &self,
        name: &str,
        body: &str,
        expected_revision: &str,
    ) -> Result<Value, String> {
        let mut receipt = self.send_bound(name, body, expected_revision, None).await?;
        if let Some(object) = receipt.as_object_mut() {
            object.remove("_receipt_probe");
        }
        Ok(receipt)
    }
    pub(crate) async fn send_bound(
        &self,
        name: &str,
        body: &str,
        expected_revision: &str,
        quote: Option<&Quote>,
    ) -> Result<Value, String> {
        self.send_watched(name, body, expected_revision, quote, &EchoWatch::default())
            .await
    }
    pub(crate) async fn send_watched(
        &self,
        name: &str,
        body: &str,
        expected_revision: &str,
        quote: Option<&Quote>,
        watch: &EchoWatch,
    ) -> Result<Value, String> {
        validate_name(name)?;
        if body.trim().is_empty()
            || body.chars().count() > 4000
            || body
                .chars()
                .any(|c| c == '\u{fffc}' || c.is_control() && c != '\n')
        {
            return Err("请输入 1 到 4000 字的纯文本消息".into());
        }
        let _write = self.lock.write().await;
        let client = self.endpoint()?;
        let mut frame = client.focused_frame(name).await?;
        let photo = quote
            .filter(|q| matches!(q.text.as_str(), "[图片]" | "[Image]"))
            .map(|q| {
                frame
                    .image_quote_proof(q)
                    .map(|proof| (q, proof))
                    .ok_or(AMBIGUOUS_QUOTE)
            })
            .transpose()?;
        let check_chat = |f: &Frame| -> Result<(), String> {
            f.require_group(name)?;
            if crate::workspace::revision(&f.summary()) != expected_revision
                || photo
                    .as_ref()
                    .is_some_and(|(q, proof)| f.image_quote_proof(q).as_ref() != Some(proof))
            {
                return Err("群成员或消息已变化，未提交消息，请核对会话和草稿".into());
            }
            Ok(())
        };
        check_chat(&frame)?;
        frame.require_empty()?;
        let pin = frame.window.clone();
        if let Some(q) = quote {
            frame = client.prepare_quote(&pin, q, &check_chat).await?;
        } else if !frame.editor_focused() {
            let point = frame.editor_point()?;
            client.tool(&pin, "click", json!({"at":point})).await?;
            frame = client.frame(Some(&pin)).await?;
            check_chat(&frame)?;
            frame.require_empty()?;
        }
        if !frame.editor_focused() {
            return Err("消息输入框没有获得焦点，未输入消息".into());
        }
        client
            .tool(&pin, "type", json!({"text":body,"replace":false}))
            .await
            .map_err(|_| "输入结果未确认，未提交消息，请检查草稿")?;
        let before = client.frame(Some(&pin)).await?;
        check_chat(&before)?;
        if let Some(q) = quote {
            before.check_body(body)?;
            if !before.quote_matches(q) || before.card_text() != frame.card_text() {
                return Err("微信引用在输入期间已变化，保留草稿未发送".into());
            }
        } else {
            before.require_draft(body)?;
        }
        let unknown = || {
            json!({
                "ok":false, "confirmed":false, "uncertain":true, "error":UNCERTAIN
            })
        };
        // An older poll must never claim a subsequent submission in this room.
        client.probes.invalidate(name);
        let before = Arc::new(before);
        watch.arm(before.clone());
        if client
            .tool(&pin, "key", json!({"keys":"Return"}))
            .await
            .is_err()
        {
            return Ok(unknown());
        }
        // Only poll read-only endpoints from here. A cleared editor by itself
        // cannot confirm that the intended text appeared in this conversation.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(6);
        for ms in [80, 150, 300, 500, 750] {
            sleep(Duration::from_millis(ms)).await;
            let now = tokio::time::Instant::now();
            if now >= deadline {
                break;
            }
            let until = deadline.min(now + Duration::from_secs(2));
            let after = match tokio::time::timeout_at(until, client.frame(Some(&pin))).await {
                Ok(Ok(frame)) => frame,
                Err(_) => continue,
                Ok(Err(reason)) if transient_echo_read(&reason) => continue,
                Ok(Err(_)) => return Ok(unknown()),
            };
            if watch.contested() {
                return Ok(unknown());
            }
            let trailing = match after.text_echo(&before, body, quote) {
                Echo::Pending => continue,
                Echo::Conflict => return Ok(unknown()),
                Echo::Confirmed { trailing } => trailing,
            };
            // A follow-on sticker requires the echo to still be the tail.
            // Do not grant a write lease for the new incoming messages.
            let revision = (trailing == 0).then(|| crate::workspace::revision(&after.summary()));
            return Ok(json!({
                "ok":true, "confirmed":true, "uncertain":false, "sent":true,
                "confirmed_by":if quote.is_some(){"native_quote_echo"}else{"desktop_echo"},
                "input_cleared":true,
                "echo_revision":revision,
                "echo_trailing_rows":trailing,
                "window_id":pin.id
            }));
        }
        if watch.contested() {
            return Ok(unknown());
        }
        let mut receipt = unknown();
        receipt["_receipt_probe"] = json!(client.probes.keep(name, before, body, quote));
        Ok(receipt)
    }
}

fn validate_name(name: &str) -> Result<(), String> {
    if name.is_empty() || name.trim() != name || name.chars().any(char::is_control) {
        return Err("请提供完整的单行会话名称".into());
    }
    Ok(())
}

impl Desktop {
    pub(crate) async fn paste_image(
        &self,
        chat: &str,
        revision: &str,
        send: bool,
    ) -> Result<Value, String> {
        let _lock = self.lock.write().await;
        let client = self.endpoint()?;
        let mut frame = client.focused_frame(chat).await?;
        let check = |frame: &Frame| -> Result<(), String> {
            frame.require_group(chat)?;
            if crate::workspace::revision(&frame.summary()) != revision {
                return Err("群消息已变化，请重新核对".into());
            }
            Ok(())
        };
        check(&frame)?;
        frame.require_empty()?;
        let pin = frame.window.clone();
        if !frame.editor_focused() {
            client
                .tool(&pin, "click", json!({"at":frame.editor_point()?}))
                .await?;
            frame = client.frame(Some(&pin)).await?;
            check(&frame)?;
            frame.require_empty()?;
        }
        if !frame.editor_focused() {
            return Err("输入框未获得焦点".into());
        }
        client.tool(&pin, "key", json!({"keys":"ctrl+v"})).await?;
        sleep(Duration::from_millis(350)).await;
        let draft = client.frame(Some(&pin)).await?;
        draft.require_group(chat)?;
        draft.require_draft("\u{fffc}")?;
        if crate::workspace::revision(&draft.summary()) != revision && !draft.image_reflow(&frame) {
            return Err("粘贴后群消息已变化，未提交。请核对微信图片草稿".into());
        }
        if !send {
            return Ok(json!({"ok":true,"pasted":true,"sent":false}));
        }
        client.tool(&pin, "key", json!({"keys":"Return"})).await?;
        for ms in [120, 250, 450, 900] {
            sleep(Duration::from_millis(ms)).await;
            let after = client.frame(Some(&pin)).await?;
            after.require_group(chat)?;
            if after.require_empty().is_ok()
                && ["[图片]", "[Image]", "[动画表情]", "[表情]", "[Sticker]"]
                    .iter()
                    .any(|tag| after.has_new_echo(&draft, tag))
            {
                return Ok(json!({"ok":true,"pasted":true,"sent":true,"confirmed":true}));
            }
        }
        Err(UNCERTAIN.into())
    }
}
