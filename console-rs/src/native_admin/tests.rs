use super::configuration::{atomic_save, read_at};
use super::*;
use tempfile::tempdir;

#[test]
fn fresh_install_gets_public_defaults_and_no_binding() {
    let root = tempdir().unwrap();
    let path = root.path().join("config.json");
    let cfg = read_at(&path).unwrap();
    assert_eq!(cfg["agent"]["enabled"], true);
    assert_eq!(cfg["reply_sender"]["enabled"], false);
    assert_eq!(cfg["style_clone"]["chat_username"], "");
    assert_eq!(cfg["talk_modes"]["normal"]["threshold"], 38);
    assert_eq!(cfg["login_guard"]["enabled"], false);
    assert_eq!(cfg["llm_profiles"][0]["api_key"], "");
    assert_eq!(cfg["llm_profiles"][0]["health_check_enabled"], false);
    assert!(!path.exists());
}

#[test]
fn public_settings_never_disclose_provider_or_webhook_secrets() {
    let root = tempdir().unwrap();
    let path = root.path().join("config.json");
    let mut c = read_at(&path).unwrap();
    c["llm_profiles"][0]["base_url"] = json!("https://private:marker@localhost/");
    c["llm_profiles"][0]["api_key"] = json!("marker");
    c["llm_profiles"][0]["unused_bad_field"] = json!("marker");
    c["login_guard"]["notify_webhook_url"] = json!("https://example.invalid/marker");
    c["login_guard"]["notify_token"] = json!("marker");
    c["skills"]["image_understanding"]["api_key"] = json!("marker");
    c["skills"]["web_search"]["tavily_api_key"] = json!("marker");
    c["skills"]["official_account_reader"]["tavily_api_key"] = json!("marker");
    c["skills"]["meme_sender"]["api_url"] = json!("https://example.invalid/?token=marker");
    c["other_secret"] = json!("marker");
    atomic_save(&path, &c).unwrap();
    let view = patch_at(&path, &json!({"login_guard":{"notify_repeat_minutes":30}})).unwrap();
    assert!(!view.to_string().contains("marker"));
    assert_eq!(view["login_guard"]["notify_webhook_configured"], true);
    assert_eq!(view["active_llm_profile"]["api_key_configured"], true);
    let after = read_at(&path).unwrap();
    assert_eq!(after["other_secret"], c["other_secret"]);
    assert_eq!(after["login_guard"]["notify_token"], "marker");
    assert_eq!(after["login_guard"]["notify_repeat_minutes"], 30);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o077,
            0
        );
    }
}

#[test]
fn changing_webhook_or_image_endpoint_does_not_move_credentials() {
    let d = tempdir().unwrap();
    let p = d.path().join("config.json");
    patch_at(&p,&json!({"login_guard":{"notify_channel":"generic_webhook","notify_token":"first","notify_webhook_url":"https://a.invalid/path"},
        "skills":{"image_understanding":{"base_url":"https://a.invalid/v1","api_key":"first"}}})).unwrap();
    patch_at(
        &p,
        &json!({"login_guard":{"notify_token_configured":true,"enabled":false,"notify_token":""}}),
    )
    .unwrap();
    assert_eq!(read_at(&p).unwrap()["login_guard"]["notify_token"], "first");
    patch_at(&p,&json!({"login_guard":{"notify_token_configured":true,"notify_webhook_url":"https://b.invalid/path"},
        "skills":{"image_understanding":{"base_url":"https://b.invalid/v1","api_key_configured":true}}})).unwrap();
    let got = read_at(&p).unwrap();
    assert_eq!(got["login_guard"]["notify_token"], "");
    assert_eq!(got["skills"]["image_understanding"]["api_key"], "");
}

#[test]
fn legacy_profile_survives_migration_and_model_switches() {
    let d = tempdir().unwrap();
    let p = d.path().join("config.json");
    atomic_save(&p,&json!({"llm":{"id":"first","name":"示例","api_key":"first-key","base_url":"https://example.invalid/v1"}})).unwrap();
    let payload = json!({"llm_profiles":[{"id":"first","api_key":""},{"id":"second","model":"other","base_url":"https://test.invalid/v1","api_key":"second-key"}],
        "active_llm_profile_id":"second"});
    let view = patch_at(&p, &payload).unwrap();
    assert_eq!(view["active_llm_profile"]["id"], "second");
    assert!(!view.to_string().contains("-key"));
    let cfg = read_at(&p).unwrap();
    assert_eq!(cfg["llm_profiles"][0]["api_key"], "first-key");
    assert_eq!(cfg["llm_profiles"][1]["api_key"], "second-key");
    assert!(cfg.get("llm").is_none());
    let before = std::fs::read(&p).unwrap();
    for invalid in [
        json!({"active_llm_profile_id":"deleted"}),
        json!({"llm_profiles":[{"id":"first","base_url":"https://other.invalid"},{"id":"second"}]}),
        json!({"llm_profiles":[{"id":"second"},{"id":"second"}]}),
        json!({"login_guard":{"notify_webhook_url":"file:///invalid"}}),
    ] {
        assert!(patch_at(&p, &invalid).is_err());
        assert_eq!(std::fs::read(&p).unwrap(), before);
    }
}

#[test]
fn partial_edits_preserve_group_settings_and_reject_bad_ranges() {
    let root = tempdir().unwrap();
    let path = root.path().join("config.json");
    patch_at(&path,&json!({"semantic_extract":{"chat_username":"sample@chatroom"},
        "reply_sender":{"allowed_chats":["示例群,第一组"],"excluded_members_by_chat":{"示例群,第一组":["成员","成员"]}},
        "chat_reply_settings":{"示例群,第一组":{"threshold_override":27,"use_global":false}},
        "talk_modes":{"normal":{"threshold":39}}})).unwrap();
    let cfg = patch_at(
        &path,
        &json!({"semantic_extract":{"limit":"75"},"reply_sender":{"poll_interval_seconds":5.5}}),
    )
    .unwrap();
    assert_eq!(cfg["semantic_extract"]["chat_username"], "sample@chatroom");
    assert_eq!(cfg["semantic_extract"]["limit"], 75);
    assert_eq!(cfg["talk_modes"]["normal"]["threshold"], 39);
    assert_eq!(cfg["reply_sender"]["poll_interval_seconds"], 5.5);
    assert_eq!(
        cfg["reply_sender"]["allowed_chats"],
        json!(["示例群,第一组"])
    );
    assert_eq!(
        cfg["reply_sender"]["excluded_members_by_chat"]["示例群,第一组"],
        json!(["成员"])
    );
    assert_eq!(
        cfg["chat_reply_settings"]["示例群,第一组"]["threshold_override"],
        27
    );
    for v in [
        json!({"agent":{"enabled":1}}),
        json!({"talk_modes":{"normal":{"threshold":101}}}),
        json!({"reply_sender":{"send_delay_min_seconds":5.2,"send_delay_max_seconds":3.1}}),
        json!({"semantic_extract":{"limit":"NaN"}}),
        json!({"login_guard":{"check_interval_seconds":4}}),
    ] {
        assert!(patch_at(&path, &v).is_err());
    }
    let view = patch_at(
        &path,
        &json!({"chat_reply_settings":{},"reply_sender":{"excluded_members_by_chat":{}}}),
    )
    .unwrap();
    assert_eq!(view["chat_reply_settings"], json!({}));
    assert_eq!(view["reply_sender"]["excluded_members_by_chat"], json!({}));
}
#[test]
fn malformed_config_and_symlink_fail_without_overwrite() {
    let root = tempdir().unwrap();
    let path = root.path().join("config.json");
    std::fs::write(&path, b"{partial").unwrap();
    assert!(patch_at(&path, &json!({})).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), b"{partial");
    #[cfg(unix)]
    {
        let alt = root.path().join("link.json");
        std::os::unix::fs::symlink(&path, &alt).unwrap();
        assert!(patch_at(&alt, &json!({})).is_err());
    }
}
#[test]
fn concurrent_partial_edits_preserve_the_other_sections() {
    let root = tempdir().unwrap();
    let path = root.path().join("config.json");
    let changes = [
        json!({"agent":{"name":"示例助手"}}),
        json!({"login_guard":{"notify_repeat_minutes":120}}),
        json!({"reply_sender":{"hourly_limit":42}}),
        json!({"semantic_extract":{"batch_size":6}}),
    ];
    std::thread::scope(|scope| {
        for delta in &changes {
            let path = &path;
            scope.spawn(move || patch_at(path, delta).unwrap());
        }
    });
    let cfg = read_at(&path).unwrap();
    assert_eq!(cfg["agent"]["name"], "示例助手");
    assert_eq!(cfg["login_guard"]["notify_repeat_minutes"], 120);
    assert_eq!(cfg["reply_sender"]["hourly_limit"], 42);
    assert_eq!(cfg["semantic_extract"]["batch_size"], 6);
}

#[test]
fn cleanup_needs_confirmation_and_keeps_chat_bodies() {
    let root = tempdir().unwrap();
    let mem = root.path().join("memory");
    std::fs::create_dir(&mem).unwrap();
    let path = mem.join("wechat_memory.sqlite");
    let conn = rusqlite::Connection::open(&path).unwrap();
    conn.execute_batch("CREATE TABLE ingest_runs(id INTEGER PRIMARY KEY);
        INSERT INTO ingest_runs WITH RECURSIVE seq(id) AS (VALUES(1) UNION ALL SELECT id+1 FROM seq WHERE id<53) SELECT id FROM seq;
        CREATE TABLE messages(body TEXT); INSERT INTO messages VALUES ('保留');").unwrap();
    let mut request = json!({"limits":{"ingest_runs":50}});
    assert!(cleanup_at(root.path(), &request).is_err());
    request["confirm_action"] = json!(true);
    request["dry_run"] = json!(true);
    assert_eq!(
        cleanup_at(root.path(), &request).unwrap()["deleted"]["ingest_runs"],
        0
    );
    request["dry_run"] = json!(false);
    let result = cleanup_at(root.path(), &request).unwrap();
    assert_eq!(result["deleted"]["ingest_runs"], 3);
    assert_eq!(
        conn.query_row("SELECT min(id) FROM ingest_runs", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        4
    );
    assert_eq!(
        conn.query_row("SELECT body FROM messages", [], |r| r.get::<_, String>(0))
            .unwrap(),
        "保留"
    );
}

#[test]
fn clipboard_accepts_only_matching_uuid_images() {
    let id = uuid::Uuid::new_v4();
    assert!(schedule::check_image(&format!("{id}.png"), "image/png").is_ok());
    assert!(schedule::check_image(&format!("{}.gif", id.simple()), "image/gif").is_ok());
    for f in [
        format!("../{id}.png"),
        format!("{id}.jpg"),
        format!("{id}.png/extra"),
        "bad.png".into(),
    ] {
        assert!(schedule::check_image(&f, "image/png").is_err());
    }
}

#[test]
fn lifecycle_policy_validates_limits_and_local_notifications_keep_no_endpoint() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("config.json");
    let cfg = read_at(&path).unwrap();
    assert_eq!(cfg["login_guard"]["offline_confirmations"], 2);
    assert_eq!(cfg["login_guard"]["recovery_confirmations"], 2);
    for (key, value) in [
        ("offline_confirmations", 1),
        ("recovery_confirmations", 0),
        ("relogin_max_attempts", 6),
        ("relogin_grace_seconds", 74),
        ("relogin_grace_seconds", 901),
        ("relogin_cooldown_seconds", 59),
    ] {
        assert!(patch_at(&path, &json!({"login_guard":{(key):value}})).is_err());
    }
    patch_at(&path,&json!({"login_guard":{"notify_channel":"generic_webhook","notify_token":"token",
        "notify_webhook_url":"https://example.invalid/sink","notify_target":"target","offline_confirmations":4}})).unwrap();
    patch_at(&path, &json!({"login_guard":{"notify_channel":"local"}})).unwrap();
    let guard = &read_at(&path).unwrap()["login_guard"];
    assert_eq!(guard["notify_channel"], "local");
    assert_eq!(guard["notify_token"], "");
    assert_eq!(guard["notify_webhook_url"], "");
    assert_eq!(guard["offline_confirmations"], 4);
}
