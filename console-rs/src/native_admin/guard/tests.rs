use super::*;

const T: i64 = 1_700_000_000;
fn settings() -> Value {
    json!({"enabled":true,"auto_click_relogin":true,"notify_enabled":true,"recovery_notify_enabled":true,
        "notify_channel":"generic_webhook","notify_webhook_url":"https://example.invalid/test",
        "notify_token":"secret-password","notify_template":PRIOR_TEMPLATE,"notify_repeat_minutes":10})
}
fn live() -> Value {
    json!({"ok":true,"logged_in":false,"signed_out":true,"login_state":"login_button",
        "focused":true,"popup":false,"searching":false,"draft":false,"window_id":42,
        "active":"private-group","messages":[{"text":"private-message"}]})
}
#[test]
fn only_explicit_login_surfaces_confirm_a_logout_and_recovery_needs_evidence() {
    let mut log = Ledger {
        sync_stale: Some(true),
        ..Default::default()
    };
    let g = settings();
    for unavailable in [
        json!({}),
        json!({"ok":true,"logged_in":false,"signed_out":false}),
        json!({"ok":true,"logged_in":false}),
        json!({"ok":true,"logged_in":true,"signed_out":true,"login_state":"qr_required"}),
    ] {
        assert_eq!(Signal::read(&unavailable), Signal::Unknown);
    }
    assert_eq!(log.observe(&g, T, Signal::Online), None);
    assert_eq!(log.phase(&g).0, "online");
    assert_eq!(log.observe(&g, T + 60, Signal::Button), None);
    assert_eq!(log.phase(&g).0, "suspected_logout");
    assert_eq!(log.observe(&g, T + 120, Signal::Unknown), None);
    assert_eq!(log.observe(&g, T + 180, Signal::Button), None);
    assert_eq!(log.observe(&g, T + 900, Signal::Button), None);
    assert_eq!(log.observe(&g, T + 960, Signal::Qr), Some(Kind::Offline));
    assert_eq!(log.phase(&g).0, "qr_required");
    assert!(log.reserve_notice(&g, T + 960, Kind::Offline));
    assert_eq!(log.observe(&g, T + 1020, Signal::Online), None);
    assert_eq!(log.phase(&g).0, "recovering");
    assert_eq!(log.observe(&g, T + 1080, Signal::Unknown), None);
    assert!(log.incident_active);
    assert_eq!(log.observe(&g, T + 1140, Signal::Online), None);
    assert_eq!(
        log.observe(&g, T + 1200, Signal::Online),
        Some(Kind::Recovery)
    );
    assert!(log.reserve_notice(&g, T + 1200, Kind::Recovery));
    assert_eq!(log.observe(&g, T + 1260, Signal::Online), None);
    assert_eq!(log.phase(&g).0, "online");
    assert!(!log.incident_active);
    assert_eq!(log.last_notify_kind, Some(Kind::Recovery));
}

#[test]
fn qr_and_mobile_confirmation_never_authorize_a_click() {
    let g = settings();
    for (state, signal) in [
        ("qr_required", Signal::Qr),
        ("waiting_mobile_confirm", Signal::Mobile),
        ("offline", Signal::Offline),
    ] {
        let mut v = live();
        v["login_state"] = json!(state);
        let mut log = Ledger::default();
        assert_eq!(Signal::read(&v), signal);
        assert_eq!(log.observe(&g, T, signal), None);
        assert_eq!(log.observe(&g, T + 60, signal), Some(Kind::Offline));
        assert_eq!(
            log.gate(&g, &v, T + 120, Some((false, false)), 999),
            Action::None
        );
        let body = notification(&g, &log, Kind::Offline);
        assert!(!body.to_string().contains("已自动点击登录"));
        assert_eq!(log.phase(&g).0, state);
        for private in [
            "secret-password",
            "example.invalid",
            "private-message",
            "private-group",
        ] {
            assert!(!body.to_string().contains(private));
            assert!(!log.view(&g, T + 120).to_string().contains(private));
        }
    }
}
#[test]
fn upstream_grace_maintenance_and_ui_checks_take_precedence_over_clicking() {
    let mut log = Ledger::default();
    let g = settings();
    let mut frame = live();
    assert_eq!(log.observe(&g, T, Signal::Button), None);
    assert_eq!(log.gate(&g, &frame, T, None, 120), Action::None);
    assert_eq!(log.observe(&g, T + 60, Signal::Button), Some(Kind::Offline));
    assert_eq!(
        log.gate(&g, &frame, T + 60, Some((true, false)), 999),
        Action::Upstream
    );
    assert_eq!(
        log.gate(&g, &frame, T + 120, Some((true, false)), 45),
        Action::Upstream
    );
    assert_eq!(
        log.gate(&g, &frame, T + 120, Some((true, true)), 999),
        Action::Maintenance
    );
    assert_eq!(
        log.gate(&g, &frame, T + 120, None, 999),
        Action::Unavailable
    );
    assert_eq!(
        log.gate(&g, &frame, T + 120, Some((true, false)), 999),
        Action::Reserved
    );
    for key in ["popup", "draft", "searching", "focused"] {
        frame[key] = json!(key != "focused");
        assert_eq!(
            log.gate(&g, &frame, T + 120, Some((false, false)), 999),
            Action::NoFocus
        );
        frame = live();
    }
    let mut off = g;
    off["auto_click_relogin"] = json!(false);
    assert_eq!(
        log.gate(&off, &frame, T + 120, Some((false, false)), 999),
        Action::Manual
    );
}
#[test]
fn crash_after_reservation_preserves_incident_and_cooldowns() {
    let g = settings();
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join(NAME);
    let mut log = Ledger::load(&path).unwrap();
    assert_eq!(log.observe(&g, T, Signal::Button), None);
    assert_eq!(log.observe(&g, T + 60, Signal::Button), Some(Kind::Offline));
    log.reserve_click(T + 60);
    assert!(log.reserve_notice(&g, T + 60, Kind::Offline));
    log.save(&path).unwrap();
    let mut restored = Ledger::load(&path).unwrap();
    assert_eq!(restored.observe(&g, T + 120, Signal::Button), None);
    assert_eq!(
        restored.gate(&g, &live(), T + 120, Some((false, false)), 500),
        Action::Cooldown
    );
    assert_eq!(restored.cooldown(&g, T + 120), 240);
    for sec in [180, 240, 300, 360] {
        assert_eq!(restored.observe(&g, T + sec, Signal::Button), None);
    }
    assert_eq!(
        restored.gate(&g, &live(), T + 360, Some((false, false)), 500),
        Action::Reserved
    );
    restored.reserve_click(T + 360);
    restored.finish_click(false);
    assert_eq!(
        restored.gate(&g, &live(), T + 720, Some((false, false)), 999),
        Action::Limit
    );
    for sec in [420, 480, 540, 600] {
        assert_eq!(restored.observe(&g, T + sec, Signal::Button), None);
    }
    assert_eq!(
        restored.observe(&g, T + 660, Signal::Button),
        Some(Kind::Offline)
    );
    assert!(restored.reserve_notice(&g, T + 660, Kind::Offline));
    restored.finish_notice(Receipt::new(ResultCode::Failed));
    assert_eq!(restored.observe(&g, T + 720, Signal::Online), None);
    assert_eq!(
        restored.observe(&g, T + 780, Signal::Online),
        Some(Kind::Recovery)
    );
    assert!(restored.reserve_notice(&g, T + 780, Kind::Recovery));
    restored.save(&path).unwrap();
    let mut after = Ledger::load(&path).unwrap();
    assert_eq!(after.observe(&g, T + 840, Signal::Online), None);
    assert_eq!(after.action_count, 0);
    assert_eq!(after.last_notify_kind, Some(Kind::Recovery));
    let raw = std::fs::read_to_string(&path).unwrap();
    assert!(!raw.contains("secret-password") && !raw.contains("example.invalid"));
    std::fs::write(&path, b"{broken").unwrap();
    assert!(Ledger::load(&path).is_err());
}
#[test]
fn no_external_destination_falls_back_to_a_bounded_history() {
    let mut log = Ledger::default();
    let mut g = settings();
    g["notify_webhook_url"] = json!("");
    for i in 0..40 {
        assert!(!log.reserve_notice(&g, T + i, Kind::Offline));
    }
    let view = log.view(&g, T + 40);
    assert_eq!(view["effective_channel"], "local");
    assert_eq!(view["events"].as_array().unwrap().len(), HISTORY);
    assert_eq!(view["events"][0]["at"], stamp(T + 39));
    assert_eq!(view["events"][0]["external"], false);
    assert_eq!(view["last_notify_result"]["ok"], true);
    g = settings();
    g["recovery_notify_enabled"] = json!(false);
    assert!(!log.reserve_notice(&g, T + 60, Kind::Recovery));
    g["notify_enabled"] = json!(false);
    assert!(!log.reserve_notice(&g, T + 120, Kind::Offline));
    assert_eq!(log.last_notify, T + 39);
}
#[test]
fn webhook_and_bot_destinations_are_checked_without_network() {
    let mut g = settings();
    assert!(checked_url(&g).is_some());
    for url in [
        "file:///x",
        "http://user:pw@example.invalid",
        "https://example.invalid#x",
    ] {
        g["notify_webhook_url"] = json!(url);
        assert!(checked_url(&g).is_none());
    }
    g["notify_channel"] = json!("clawbot_http");
    g["notify_target"] = json!("bot-a");
    g["notify_webhook_url"] = json!("http://weclawbot-api:26322/bots/bot-a/messages");
    assert!(checked_url(&g).is_some());
    g["notify_target"] = json!("bot-b");
    assert!(checked_url(&g).is_none());
    g["notify_channel"] = json!("local");
    assert!(checked_url(&g).is_none());
    assert!(!external(&g));
}
