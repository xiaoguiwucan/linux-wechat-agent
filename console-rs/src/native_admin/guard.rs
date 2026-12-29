use super::{
    age, config,
    configuration::{admin_file, atomic_save, load_json},
    now, runtime, services, sync_age, text, App, Output, DESKTOP_CHANGE,
};
use reqwest::Url;
use serde_json::{json, Value};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::Mutex;
static RUN: Mutex<()> = Mutex::const_new(());
const NAME: &str = "login_guard_state.json";

pub(super) fn state(cfg: &Value) -> Value {
    let g = &cfg["login_guard"];
    let raw = load_json(&admin_file(NAME)).unwrap_or_default();
    let phase = if g["enabled"] == true {
        match text(&raw, "phase") {
            x @ ("online"
            | "suspected_logout"
            | "waiting_mobile_confirm"
            | "error"
            | "paused"
            | "notify_failed") => x,
            _ => "unknown",
        }
    } else {
        "disabled"
    };
    let mut view = json!({"ok":true,"enabled":g["enabled"],"phase":phase,
        "notify_configured":!text(g,"notify_webhook_url").is_empty(),"notify_count":raw["notify_count"].as_u64().unwrap_or(0),
        "notify_repeat_minutes":g["notify_repeat_minutes"],"auto_click_relogin":g["auto_click_relogin"],
        "check_interval_seconds":g["check_interval_seconds"]});
    for key in [
        "last_checked_at",
        "last_notify_at",
        "last_action_at",
        "last_online_at",
        "logout_detected_at",
    ] {
        let s = text(&raw, key);
        view[key] = json!(if age(s).is_some() { s } else { "" });
    }
    let notify = &raw["last_notify_result"];
    if notify["ok"].is_boolean() {
        view["last_notify_result"] = json!({"ok":notify["ok"],"status":notify["status"].as_u64(),"elapsed_ms":notify["elapsed_ms"].as_u64()});
    }
    view
}
fn deliver_at(g: &Value, previous: &Value) -> bool {
    g["notify_enabled"] == true
        && age(text(previous, "last_notify_at")).is_none_or(|elapsed| {
            elapsed
                >= 60
                    * g["notify_repeat_minutes"]
                        .as_i64()
                        .unwrap_or(10)
                        .clamp(1, 1440)
        })
}
async fn notify(s: &App, g: &Value, recovery: bool) -> Output {
    let url = Url::parse(text(g, "notify_webhook_url")).map_err(|_| "通知地址未配置")?;
    if !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || !matches!(url.scheme(), "http" | "https")
    {
        return Err("通知地址无效".into());
    }
    let token = text(g, "notify_token");
    let target = text(g, "notify_target");
    let claw = text(g, "notify_channel") == "clawbot_http";
    let client = if claw {
        if !matches!(
            url.host_str(),
            Some("host.docker.internal" | "weclawbot-api")
        ) || url.port() != Some(26322)
            || url.scheme() != "http"
            || !url.path().starts_with("/bots/")
            || !url.path().ends_with("/messages")
        {
            return Err("请重新绑定 Clawbot 账号".into());
        }
        reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .build()
            .map_err(|_| "通知客户端初始化失败")?
    } else {
        s.models.provider(&url).await?
    };
    let msg = if recovery {
        "微信 Agent 已恢复在线，聊天同步信号恢复正常。"
    } else {
        text(g, "notify_template")
    };
    let title = if recovery {
        "微信 Agent 已恢复"
    } else {
        "微信 Agent 登录确认"
    };
    let start = Instant::now();
    let mut req=client.post(url).timeout(Duration::from_secs(15))
        .json(&json!({"title":title,"text":msg,"content":msg,"message":msg,"msg":msg,"target":target,"to":target}));
    if !token.is_empty() {
        req = req.bearer_auth(token);
    }
    let response = req.send().await.map_err(|_| "通知暂时无法投递")?;
    // Webhook bodies may contain URLs, credentials or entire message contents.
    Ok(
        json!({"ok":response.status().is_success(),"status":response.status().as_u16(),"elapsed_ms":start.elapsed().as_millis()}),
    )
}
fn write(state: &Value, skipped: &str) -> Output {
    atomic_save(&admin_file(NAME), state)?;
    Ok(
        json!({"ok":true,"state":state,"online":state["phase"]=="online","skipped":!skipped.is_empty(),"reason":skipped}),
    )
}
fn stale(sync: &Value, g: &Value) -> Option<bool> {
    if sync["state"] == "waiting_for_account" {
        return None;
    }
    sync_age(sync).map(|elapsed| {
        sync["ok"] == false
            || elapsed > g["stale_sync_minutes"].as_i64().unwrap_or(5).clamp(1, 1440) * 60
    })
}
pub(super) async fn once(s: &App) -> Output {
    let _run = RUN.lock().await;
    let _settings = DESKTOP_CHANGE.lock().await;
    let cfg = config()?;
    let g = &cfg["login_guard"];
    let mut view = state(&cfg);
    let checked = json!(now());
    view["last_checked_at"] = checked.clone();
    if g["enabled"] != true {
        return write(&view, "disabled");
    }
    let sync = load_json(&runtime().join("memory/sync_status.json")).unwrap_or_default();
    let Some(outdated) = stale(&sync, g) else {
        view["phase"] = json!("unknown");
        return write(&view, "no_sync_signal");
    };
    if let Err(msg) = services::guard_available().await {
        view["phase"] = json!("paused");
        write(&view, "desktop_policy")?;
        return Err(msg);
    }
    let _action = s.write.lock().await;
    let Ok(live) = s.desktop.snapshot().await else {
        view["phase"] = json!("unknown");
        write(&view, "controller_unavailable")?;
        return Err("无法确认微信桌面，守护未执行操作".into());
    };
    let login = live["logged_in"] == false;
    let online = live["logged_in"] == true && !outdated;
    let recovering = matches!(
        text(&view, "phase"),
        "suspected_logout" | "waiting_mobile_confirm" | "notify_failed" | "error"
    );
    if online {
        view["phase"] = json!("online");
        view["last_online_at"] = checked.clone();
        view["logout_detected_at"] = json!("");
        view["last_action_at"] = json!("");
        view["notify_count"] = json!(0);
        if !recovering {
            view["last_notify_at"] = json!("");
            view["last_notify_result"] = json!({});
        }
    } else {
        if text(&view, "logout_detected_at").is_empty() {
            view["logout_detected_at"] = checked.clone();
        }
        view["phase"] = json!("suspected_logout");
        if login && g["auto_click_relogin"] == true {
            if s.desktop.click_login().await.is_ok() {
                view["phase"] = json!("waiting_mobile_confirm");
                view["last_action_at"] = checked.clone();
            } else {
                view["phase"] = json!("error");
            }
        }
    }
    drop(_action);
    let should_notify = if online {
        recovering && g["recovery_notify_enabled"] == true && g["notify_enabled"] == true
    } else {
        deliver_at(g, &view)
    };
    if should_notify {
        let result = notify(s, g, online)
            .await
            .unwrap_or_else(|_| json!({"ok":false}));
        if result["ok"] != true && !online && view["phase"] != "error" {
            view["phase"] = json!("notify_failed");
        }
        view["last_notify_at"] = checked;
        view["last_notify_result"] = result;
        view["notify_count"] = json!(view["notify_count"].as_u64().unwrap_or(0) + 1);
    }
    write(&view, "")
}
pub(super) async fn watch(s: Arc<App>) {
    loop {
        tokio::time::sleep(Duration::from_secs(10)).await;
        let Ok(cfg) = config() else {
            continue;
        };
        let g = &cfg["login_guard"];
        if g["enabled"] != true {
            continue;
        }
        let interval = g["check_interval_seconds"]
            .as_i64()
            .unwrap_or(60)
            .clamp(15, 3600);
        if age(text(&state(&cfg), "last_checked_at")).is_none_or(|d| d >= interval) {
            let _ = once(&s).await;
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn no_sync_cannot_provoke_login_or_repeat_notification() {
        let cfg = json!({"notify_enabled":true,"stale_sync_minutes":5,"notify_repeat_minutes":10});
        assert_eq!(
            stale(
                &json!({"state":"waiting_for_account","checked_at":now()}),
                &cfg
            ),
            None
        );
        assert_eq!(stale(&json!({}), &cfg), None);
        assert_eq!(
            stale(&json!({"ok":true,"checked_at":now()}), &cfg),
            Some(false)
        );
        assert_eq!(
            stale(&json!({"ok":false,"checked_at":now()}), &cfg),
            Some(true)
        );
        assert!(!deliver_at(&cfg, &json!({"last_notify_at":now()})));
        assert!(deliver_at(&cfg, &json!({})));
    }
}
