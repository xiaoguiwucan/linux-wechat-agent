//! Only the live desktop is authoritative for sign-in. A missing archive,
//! blocked controller, stale sync, or open ancillary tab is not a logout.
//! Commit reservations before any click or HTTP call, never replay on restart.
use super::{
    config,
    configuration::{admin_file, atomic_save, load_json},
    runtime, services, sync_age, text, App, Output, DESKTOP_CHANGE, R,
};
use chrono::{DateTime, Utc};
use reqwest::Url;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::VecDeque,
    path::Path,
    sync::{Arc, OnceLock},
    time::{Duration, Instant},
};
use tokio::sync::Mutex;
static RUN: Mutex<()> = Mutex::const_new(());
static STARTED: OnceLock<Instant> = OnceLock::new();
const NAME: &str = "login_guard_state.json";
const HISTORY: usize = 24;
const PRIOR_TEMPLATE: &str = "微信 Agent 掉线，已自动点击登录，请在手机微信确认登录。";

#[cfg(test)]
mod tests;

fn number(g: &Value, name: &str, default: i64, min: i64, max: i64) -> i64 {
    g[name].as_i64().unwrap_or(default).clamp(min, max)
}
fn interval(g: &Value) -> i64 {
    number(g, "check_interval_seconds", 60, 15, 3600)
}
fn elapsed(now: i64, at: i64) -> i64 {
    now.saturating_sub(at).max(0)
}
fn stamp(at: i64) -> String {
    if at <= 0 {
        return String::new();
    }
    DateTime::from_timestamp(at, 0)
        .map(|d| d.to_rfc3339())
        .unwrap_or_default()
}
fn external(g: &Value) -> bool {
    matches!(
        text(g, "notify_channel"),
        "generic_webhook" | "clawbot_http"
    ) && !text(g, "notify_webhook_url").trim().is_empty()
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Signal {
    #[default]
    Unknown,
    Online,
    Offline,
    Button,
    Qr,
    Mobile,
}
impl Signal {
    fn read(live: &Value) -> Self {
        if live["ok"] != true {
            return Self::Unknown;
        }
        if live["logged_in"] == true && live["signed_out"] == false {
            return Self::Online;
        }
        if live["logged_in"] != false || live["signed_out"] != true {
            return Self::Unknown;
        }
        match text(live, "login_state") {
            "login_button" => Self::Button,
            "qr_required" => Self::Qr,
            "waiting_mobile_confirm" => Self::Mobile,
            "offline" => Self::Offline,
            _ => Self::Unknown,
        }
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Action {
    #[default]
    None,
    Manual,
    NoFocus,
    Maintenance,
    Upstream,
    Unavailable,
    Cooldown,
    Limit,
    Reserved,
    Clicked,
    Unconfirmed,
}
impl Action {
    fn reason(self) -> &'static str {
        match self {
            Self::None => "已确认掉线，未检测到唯一可用的登录按钮",
            Self::Manual => "已确认掉线，自动点击已关闭",
            Self::NoFocus => "登录窗口未聚焦或有其他控件遮挡，未点击",
            Self::Maintenance => "处于上游夜间维护时段，未点击",
            Self::Upstream => "等待桌面自动登录，宽限期内暂停点击",
            Self::Unavailable => "无法核对上游计划，仅监测并提醒",
            Self::Cooldown => "登录操作冷却中，暂不重复点击",
            Self::Limit => "本次掉线已达自动点击上限，请人工检查微信",
            Self::Reserved => "已登记登录操作，等待核实结果",
            Self::Clicked => "已点击登录，请在手机微信确认",
            Self::Unconfirmed => "按钮发生变化或点击结果未确认，请人工检查微信",
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Kind {
    Offline,
    Recovery,
    Login,
    QrRequired,
    WaitingMobileConfirm,
}
impl Kind {
    fn message(self) -> &'static str {
        match self {
            Self::Offline => "检测到微信掉线",
            Self::Recovery => "微信已恢复在线",
            Self::Login => "自动点击登录",
            Self::QrRequired => "请打开微信桌面，使用手机微信扫码登录",
            Self::WaitingMobileConfirm => "请在手机微信确认登录",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ResultCode {
    Local,
    Reserved,
    Clicked,
    ClickFailed,
    Sent,
    Invalid,
    Blocked,
    Failed,
    Http,
}
impl ResultCode {
    fn reason(self) -> &'static str {
        match self {
            Self::Local => "已记录到站内通知",
            Self::Reserved => "操作已登记，结果尚未确认",
            Self::Clicked => "已点击登录",
            Self::ClickFailed => "未能确认登录操作",
            Self::Sent => "通知渠道已接收",
            Self::Invalid => "通知地址或账号配置无效",
            Self::Blocked => "通知地址不可用，请核对 HTTPS 和服务访问设置",
            Self::Failed => "连接失败或超时，请检查通知服务",
            Self::Http => "通知服务未接受请求，请核对地址和认证配置",
        }
    }
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
struct Receipt {
    code: ResultCode,
    status: Option<u16>,
    elapsed_ms: Option<u64>,
}
impl Receipt {
    fn new(code: ResultCode) -> Self {
        Self {
            code,
            status: None,
            elapsed_ms: None,
        }
    }
    fn ok(self) -> bool {
        matches!(
            self.code,
            ResultCode::Sent | ResultCode::Local | ResultCode::Clicked
        )
    }
    fn view(self) -> Value {
        json!({"ok":self.ok(),"reason":self.code.reason(),"status":self.status,"elapsed_ms":self.elapsed_ms})
    }
}
#[derive(Debug, Serialize, Deserialize)]
struct Event {
    at: i64,
    kind: Kind,
    external: bool,
    #[serde(default)]
    clawbot: bool,
    receipt: Receipt,
}
impl Event {
    fn view(&self) -> Value {
        json!({"at":stamp(self.at),"kind":self.kind,"text":self.kind.message(),"ok":self.receipt.ok(),
               "channel":if !self.external {"local"} else if self.clawbot {"clawbot_http"} else {"generic_webhook"},
               "external":self.external,"reason":self.receipt.code.reason(),"status":self.receipt.status})
    }
}

// No arbitrary strings from config, Pelorus, Clawbot or HTTP in the ledger.
// A malformed existing ledger fails closed instead of losing deduplication.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Ledger {
    last_checked: i64,
    last_online: i64,
    first_offline: i64,
    seen_since: i64,
    last_action: i64,
    action_count: u32,
    offline_streak: u32,
    online_streak: u32,
    incident_active: bool,
    signal: Signal,
    action: Action,
    last_notify: i64,
    last_notify_kind: Option<Kind>,
    last_notify_result: Option<Receipt>,
    notify_count: u32,
    events: VecDeque<Event>,
    sync_stale: Option<bool>,
}
impl Ledger {
    fn load(path: &Path) -> R<Self> {
        if path.try_exists().is_ok_and(|exists| !exists) {
            return Ok(Self::default());
        }
        let raw = load_json(path)?;
        if raw["version"] == 2 {
            let mut state: Self =
                serde_json::from_value(raw).map_err(|_| "登录守护记录无法核对，已暂停操作")?;
            state.events.truncate(HISTORY);
            return Ok(state);
        }
        if !raw.is_object() || raw.get("version").is_some() {
            return Err("登录守护记录版本无效，已暂停操作".into());
        }
        // Older releases trusted stale sync. Keep prior cooldowns only,
        // requiring fresh login evidence before declaring any incident.
        let when = |key| {
            DateTime::parse_from_rfc3339(text(&raw, key))
                .map(|v| v.timestamp())
                .unwrap_or(0)
        };
        Ok(Self {
            last_action: when("last_action_at"),
            last_notify: when("last_notify_at"),
            last_online: when("last_online_at"),
            ..Default::default()
        })
    }
    fn save(&self, path: &Path) -> R<()> {
        let mut v = json!(self);
        v["version"] = json!(2);
        atomic_save(path, &v)
    }
    fn record(&mut self, now: i64, kind: Kind, outbound: bool, code: ResultCode) {
        self.events.push_front(Event {
            at: now,
            kind,
            external: outbound,
            clawbot: false,
            receipt: Receipt::new(code),
        });
        self.events.truncate(HISTORY);
    }
    fn cooldown(&self, g: &Value, now: i64) -> i64 {
        (number(g, "relogin_cooldown_seconds", 300, 60, 86400) - elapsed(now, self.last_action))
            .max(0)
    }
    fn phase(&self, g: &Value) -> (&'static str, &'static str) {
        if g["enabled"] != true {
            return ("disabled", "登录守护已关闭");
        }
        match self.signal {
            Signal::Unknown => ("unknown", "无法确认微信登录状态，本次不操作"),
            Signal::Online if self.incident_active => {
                ("recovering", "正在连续核实微信是否已恢复在线")
            }
            Signal::Online => ("online", "已识别到微信会话列表"),
            _ if !self.incident_active => ("suspected_logout", "识别到登录界面，等待连续核实"),
            Signal::Qr => ("qr_required", Kind::QrRequired.message()),
            Signal::Mobile => (
                "waiting_mobile_confirm",
                Kind::WaitingMobileConfirm.message(),
            ),
            Signal::Button if self.action == Action::Clicked => {
                ("waiting_mobile_confirm", self.action.reason())
            }
            _ => ("offline", self.action.reason()),
        }
    }
    fn view(&self, g: &Value, now: i64) -> Value {
        let (phase, reason) = self.phase(g);
        let mut v = json!({"ok":true,"phase":phase,"reason":reason,"enabled":g["enabled"],
            "last_checked_at":stamp(self.last_checked),"last_online_at":stamp(self.last_online),
            "last_action_at":stamp(self.last_action),"logout_detected_at":stamp(self.first_offline),
            "last_notify_at":stamp(self.last_notify),"last_notify_kind":self.last_notify_kind,
            "last_notify_result":self.last_notify_result.map(Receipt::view),
            "notify_count":self.notify_count,"action_count":self.action_count,"notify_configured":external(g),
            "effective_channel":if external(g){text(g,"notify_channel")}else{"local"},
            "offline_streak":self.offline_streak,"online_streak":self.online_streak,
            "incident_active":self.incident_active,"action_cooldown_remaining":self.cooldown(g,now),
            "events":self.events.iter().map(Event::view).collect::<Vec<_>>(),"sync_stale":self.sync_stale});
        for key in [
            "offline_confirmations",
            "recovery_confirmations",
            "relogin_grace_seconds",
            "relogin_cooldown_seconds",
            "relogin_max_attempts",
            "auto_click_relogin",
            "check_interval_seconds",
            "stale_sync_minutes",
            "notify_enabled",
            "notify_repeat_minutes",
            "recovery_notify_enabled",
            "notify_channel",
        ] {
            v[key] = g[key].clone();
        }
        v
    }
    // Only independent readings count. Unknown observations interrupt the
    // streak but cannot erase an ongoing incident or emit a recovery.
    fn observe(&mut self, g: &Value, now: i64, signal: Signal) -> Option<Kind> {
        if elapsed(now, self.last_checked) > interval(g) * 2 + 15 {
            self.offline_streak = 0;
            self.online_streak = 0;
        }
        let previous = self.signal;
        self.last_checked = now;
        self.signal = signal;
        self.action = Action::None;
        if signal == Signal::Unknown {
            self.offline_streak = 0;
            self.online_streak = 0;
            return None;
        }
        if signal == Signal::Online {
            self.offline_streak = 0;
            self.online_streak = self.online_streak.saturating_add(1);
            if self.incident_active
                && self.online_streak < number(g, "recovery_confirmations", 2, 1, 6) as u32
            {
                return None;
            }
            let recovered = self.incident_active;
            self.last_online = now;
            self.first_offline = 0;
            self.incident_active = false;
            self.action_count = 0;
            return recovered.then_some(Kind::Recovery);
        }
        self.online_streak = 0;
        if self.offline_streak == 0 {
            self.seen_since = now;
        }
        self.offline_streak = self.offline_streak.saturating_add(1);
        if self.offline_streak < number(g, "offline_confirmations", 2, 2, 6) as u32 {
            return None;
        }
        let opened = !self.incident_active;
        if opened {
            self.first_offline = self.seen_since;
            self.incident_active = true;
            self.notify_count = 0;
        }
        if opened || previous != signal {
            let change = match signal {
                Signal::Qr => Some(Kind::QrRequired),
                Signal::Mobile => Some(Kind::WaitingMobileConfirm),
                _ => None,
            };
            if let Some(kind) = change {
                self.record(now, kind, false, ResultCode::Local);
            }
        }
        let due =
            elapsed(now, self.last_notify) >= number(g, "notify_repeat_minutes", 10, 1, 1440) * 60;
        if opened || (due && g["notify_enabled"] == true) {
            Some(Kind::Offline)
        } else {
            None
        }
    }
    fn gate(
        &self,
        g: &Value,
        live: &Value,
        now: i64,
        upstream: Option<(bool, bool)>,
        uptime: i64,
    ) -> Action {
        if !self.incident_active
            || self.signal != Signal::Button
            || self.offline_streak < number(g, "offline_confirmations", 2, 2, 6) as u32
        {
            return Action::None;
        }
        if g["auto_click_relogin"] != true {
            return Action::Manual;
        }
        if live["focused"] != true
            || live["popup"] != false
            || live["draft"] != false
            || live["searching"] != false
        {
            return Action::NoFocus;
        }
        if self.action_count >= number(g, "relogin_max_attempts", 2, 1, 5) as u32 {
            return Action::Limit;
        }
        if self.cooldown(g, now) > 0 {
            return Action::Cooldown;
        }
        match upstream {
            None => Action::Unavailable,
            Some((_, true)) => Action::Maintenance,
            Some((true, false))
                if uptime.min(elapsed(now, self.seen_since))
                    < number(g, "relogin_grace_seconds", 90, 75, 900) =>
            {
                Action::Upstream
            }
            _ => Action::Reserved,
        }
    }
    fn reserve_click(&mut self, now: i64) {
        self.last_action = now;
        self.action_count = self.action_count.saturating_add(1);
        self.record(now, Kind::Login, false, ResultCode::Reserved);
    }
    fn finish_click(&mut self, ok: bool) {
        self.action = if ok {
            Action::Clicked
        } else {
            Action::Unconfirmed
        };
        if let Some(e) = self.events.front_mut() {
            e.receipt = Receipt::new(if ok {
                ResultCode::Clicked
            } else {
                ResultCode::ClickFailed
            });
        }
    }
    fn reserve_notice(&mut self, g: &Value, now: i64, kind: Kind) -> bool {
        let active = g["notify_enabled"] == true
            && (kind != Kind::Recovery || g["recovery_notify_enabled"] == true);
        let outbound = active && external(g);
        let code = if outbound {
            ResultCode::Reserved
        } else {
            ResultCode::Local
        };
        self.record(now, kind, outbound, code);
        if let Some(event) = self.events.front_mut() {
            event.clawbot = outbound && g["notify_channel"] == "clawbot_http";
        }
        if active {
            self.last_notify = now;
            self.last_notify_kind = Some(kind);
            self.last_notify_result = Some(Receipt::new(code));
            self.notify_count = self.notify_count.saturating_add(1);
        }
        outbound
    }
    fn finish_notice(&mut self, result: Receipt) {
        self.last_notify_result = Some(result);
        if let Some(e) = self.events.front_mut() {
            e.receipt = result;
        }
    }
}

pub(super) fn state(cfg: &Value) -> Value {
    let g = &cfg["login_guard"];
    let now = Utc::now().timestamp();
    match Ledger::load(&admin_file(NAME)) {
        Ok(log) => log.view(g, now),
        Err(_) => {
            let mut v = Ledger::default().view(g, now);
            v["ok"] = json!(false);
            v["reason"] = json!("守护记录不可用，已暂停登录操作和通知");
            v
        }
    }
}

fn notification(g: &Value, state: &Ledger, kind: Kind) -> Value {
    let recovery = kind == Kind::Recovery;
    let title = if recovery {
        "微信 Agent 已恢复"
    } else {
        "微信 Agent 登录提醒"
    };
    let content = if recovery {
        "微信 Agent 已恢复在线。".to_string()
    } else {
        let template = text(g, "notify_template").trim();
        // A migrated default used to claim a click even on a QR-only screen.
        let prefix = if template.is_empty() || template == PRIOR_TEMPLATE {
            "微信 Agent 已掉线。"
        } else {
            template
        };
        format!("{prefix}\n{}", state.phase(g).1)
    };
    let target = text(g, "notify_target");
    json!({"title":title,"text":content,"content":content,"message":content,"msg":content,"target":target,"to":target})
}
fn checked_url(g: &Value) -> Option<Url> {
    let url = Url::parse(text(g, "notify_webhook_url")).ok()?;
    if !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || !matches!(url.scheme(), "http" | "https")
        || !url.has_host()
    {
        return None;
    }
    match text(g, "notify_channel") {
        "generic_webhook" => Some(url),
        "clawbot_http" => {
            if !matches!(
                url.host_str(),
                Some("host.docker.internal" | "weclawbot-api")
            ) || url.scheme() != "http"
                || url.port() != Some(26322)
                || url.query().is_some()
                || text(g, "notify_token").is_empty()
                || text(g, "notify_target").is_empty()
            {
                return None;
            }
            let mut expected = url.clone();
            expected
                .path_segments_mut()
                .ok()?
                .clear()
                .push("bots")
                .push(text(g, "notify_target"))
                .push("messages");
            (expected == url).then_some(url)
        }
        _ => None,
    }
}
async fn notify(s: &App, g: &Value, body: Value) -> Result<Receipt, ResultCode> {
    let url = checked_url(g).ok_or(ResultCode::Invalid)?;
    let client = if g["notify_channel"] == "clawbot_http" {
        reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .build()
            .map_err(|_| ResultCode::Failed)?
    } else {
        s.models
            .provider(&url)
            .await
            .map_err(|_| ResultCode::Blocked)?
    };
    let start = Instant::now();
    let mut req = client
        .post(url)
        .timeout(Duration::from_secs(12))
        .json(&body);
    let token = text(g, "notify_token");
    if !token.is_empty() {
        req = req.bearer_auth(token);
    }
    let response = req.send().await.map_err(|_| ResultCode::Failed)?;
    // Do not retain response bodies, request URLs, credentials or bot IDs.
    Ok(Receipt {
        code: if response.status().is_success() {
            ResultCode::Sent
        } else {
            ResultCode::Http
        },
        status: Some(response.status().as_u16()),
        elapsed_ms: Some(start.elapsed().as_millis() as u64),
    })
}
fn response(log: &Ledger, g: &Value, now: i64, skipped: &str) -> Value {
    let state = log.view(g, now);
    json!({"ok":true,"state":state,"online":state["phase"]=="online","skipped":!skipped.is_empty(),"reason":skipped})
}
pub(super) async fn once(s: &App) -> Output {
    let _run = RUN.lock().await;
    let settings = DESKTOP_CHANGE.lock().await;
    let cfg = config()?;
    let g = &cfg["login_guard"];
    let path = admin_file(NAME);
    let mut log = Ledger::load(&path)?;
    let now = Utc::now().timestamp();
    if g["enabled"] != true {
        return Ok(response(&log, g, now, "disabled"));
    }
    if std::env::var("WORKSPACE_READ_ONLY_TEST").as_deref() == Ok("1") {
        return Ok(response(&log, g, now, "read_only"));
    }
    if log.last_checked <= now && elapsed(now, log.last_checked) < 5 {
        return Ok(response(&log, g, now, "recent_check"));
    }
    let live = s.desktop.snapshot().await.unwrap_or_default();
    let signal = Signal::read(&live);
    let now = Utc::now().timestamp();
    log.sync_stale = load_json(&runtime().join("memory/sync_status.json"))
        .ok()
        .filter(|sync| sync["state"] != "waiting_for_account")
        .and_then(|sync| {
            sync_age(&sync).map(|age| {
                sync["ok"] == false || age > number(g, "stale_sync_minutes", 5, 1, 1440) * 60
            })
        });
    let was_active = log.incident_active;
    let notice = log.observe(g, now, signal);
    let uptime = STARTED.get_or_init(Instant::now).elapsed().as_secs() as i64;
    log.action = log.gate(g, &live, now, None, uptime);
    if log.action == Action::Unavailable {
        // Query the desktop policy only when a verified button is actionable.
        let upstream = services::guard_context().await.ok();
        log.action = log.gate(g, &live, now, upstream, uptime);
    }
    if log.action == Action::Reserved {
        let _write = s.write.lock().await;
        let fresh = s.desktop.snapshot().await.unwrap_or_default();
        if Signal::read(&fresh) != Signal::Button
            || !live["window_id"].is_u64()
            || fresh["window_id"] != live["window_id"]
            || fresh["focused"] != true
            || fresh["popup"] != false
        {
            // Do not send an outdated warning if the desktop just changed.
            log.signal = Signal::Unknown;
            if !was_active {
                log.incident_active = false;
                log.first_offline = 0;
            }
            log.offline_streak = 0;
            log.action = Action::None;
            log.save(&path)?;
            return Ok(response(&log, g, now, "desktop_changed"));
        }
        log.reserve_click(Utc::now().timestamp());
        log.save(&path)?;
        log.finish_click(s.desktop.click_login().await.is_ok());
    }
    let outbound = notice.filter(|k| log.reserve_notice(g, now, *k));
    log.save(&path)?;
    drop(settings);
    if let Some(kind) = outbound {
        let body = notification(g, &log, kind);
        let result = notify(s, g, body).await.unwrap_or_else(Receipt::new);
        log.finish_notice(result);
        log.save(&path)?;
    }
    let skipped = if signal == Signal::Unknown {
        "desktop_unverified"
    } else {
        ""
    };
    Ok(response(&log, g, Utc::now().timestamp(), skipped))
}
pub(super) async fn watch(s: Arc<App>) {
    STARTED.get_or_init(Instant::now);
    loop {
        tokio::time::sleep(Duration::from_secs(5)).await;
        let Ok(cfg) = config() else { continue };
        let g = &cfg["login_guard"];
        if g["enabled"] != true {
            continue;
        }
        let Ok(log) = Ledger::load(&admin_file(NAME)) else {
            continue;
        };
        let now = Utc::now().timestamp();
        if log.last_checked > now || elapsed(now, log.last_checked) >= interval(g) {
            let _ = once(&s).await;
        }
    }
}
