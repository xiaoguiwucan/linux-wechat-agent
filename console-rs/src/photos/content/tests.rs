use super::*;
fn key(chat: &str) -> Key {
    Key::new(
        chat,
        &json!({"vision_engine":"ocr","prompt":"读图"}),
        b"identical",
    )
    .unwrap()
}
fn sample() -> Caption {
    Caption {
        summary: "红色封面".into(),
        tags: vec!["封面".into()],
        elapsed: 18,
        origin: Origin::Model,
    }
}
#[test]
fn matching_bytes_bind_to_the_correct_uid_without_copying_sender_or_file() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch(SCHEMA).unwrap();
    db.execute_batch(
        "CREATE TABLE image_understanding_cache(
        cache_key TEXT PRIMARY KEY,message_uid TEXT,chat_username TEXT,chat_display_name TEXT,
        media_path TEXT,media_sha256 TEXT,model TEXT,prompt_hash TEXT,summary TEXT,
        details_json TEXT,created_at TEXT,updated_at TEXT);",
    )
    .unwrap();
    let k = key("g");
    let a = MediaRow {
        chat: "g".into(),
        uid: "wechat_a".into(),
        content: "甲:\n[图片]".into(),
        media_path: "file-a".into(),
        status: "ready".into(),
        ..Default::default()
    };
    let b = MediaRow {
        uid: "wechat_b".into(),
        media_path: "file-b".into(),
        content: "乙:\n[图片]".into(),
        ..a.clone()
    };
    sample().bind(&mut db, &k, &a, "image/png", 21).unwrap();
    assert!(key("other").find(&db, &b.uid).unwrap().is_none());
    assert!(sample()
        .bind(&mut db, &key("other"), &b, "image/png", 1)
        .is_err());
    let settings = json!({"vision_engine":"ocr","prompt":"读图"});
    assert!(cached_caption(&db, "g", &b.uid, &settings, b"identical").is_none());
    let hit = k.find(&db, &b.uid).unwrap().unwrap();
    let bound = hit.bind(&mut db, &k, &b, "image/png", 2).unwrap();
    assert_eq!(bound["resolve_method"], "same_group_content");
    assert_eq!(bound["elapsed_ms"], 2);
    assert_eq!(bound["model_elapsed_ms"], 0);
    let run: String = db
        .query_row(
            "SELECT details_json FROM image_understanding_runs WHERE
        message_uid=? AND status='success' AND elapsed_ms=2",
            [&b.uid],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(serde_json::from_str::<Value>(&run).unwrap()["cached"], true);
    assert_eq!(bound["tags"], json!(["封面"]));
    let store = Connection::open_in_memory().unwrap();
    store.execute_batch("CREATE TABLE messages(message_uid TEXT,content_sha256 TEXT,chat_username TEXT,sender_display_name TEXT,source_message_db TEXT,type_label TEXT,create_time INTEGER)").unwrap();
    store
        .execute(
            "INSERT INTO messages VALUES (?1,?3,'g','甲','wechat_capture','image',101),
         (?2,?3,'g','乙','wechat_capture','image',102)",
            params![a.uid, b.uid, k.sha],
        )
        .unwrap();
    for (who, uid, valid) in [
        ("甲", &a.uid, true),
        ("乙", &b.uid, true),
        ("甲", &b.uid, false),
        ("乙", &a.uid, false),
    ] {
        let linked = PhotoScope {
            chat: "g",
            sender: who,
            range: 100..=120,
            body: "这个是什么颜色？",
            expected: Some(uid),
            anchor: None,
            limit: 3,
            paired: true,
        }
        .caption(&store, &db)
        .unwrap();
        assert_eq!(linked.is_some(), valid);
        if let Some(c) = linked {
            assert_eq!(&c.id, uid);
            assert_eq!(c.summary, "红色封面");
        }
    }
    for m in [&a, &b] {
        assert_eq!(
            cached_caption(&db, "g", &m.uid, &settings, b"identical")
                .unwrap()
                .0,
            "红色封面"
        );
        let details: String = db
            .query_row(
                "SELECT details_json FROM image_understanding_cache WHERE message_uid=?1",
                params![m.uid],
                |row| row.get(0),
            )
            .unwrap();
        let v: Value = serde_json::from_str(&details).unwrap();
        assert_eq!(v["media"]["media_path"], m.media_path);
        assert_eq!(v["media"]["message_uid"], m.uid);
    }
    let exact = k.find(&db, &b.uid).unwrap().unwrap();
    assert!(matches!(exact.origin,Origin::Cache(ref id) if id==&b.uid));
    db.execute("UPDATE image_understanding_cache SET summary='图片'", [])
        .unwrap();
    assert!(k.find(&db, &a.uid).unwrap().is_none());
}

#[tokio::test]
async fn duplicate_automatic_worker_waits_for_the_owning_row_and_other_chats_run() {
    let owner = Analysis::start("overlap", "uid").unwrap();
    assert!(Analysis::acquire("overlap", "uid", false).await.is_none());
    let other = Analysis::acquire("other", "uid", true).await.unwrap();
    let waiting = Analysis::acquire("overlap", "uid", true);
    tokio::pin!(waiting);
    assert!(
        tokio::time::timeout(Duration::from_millis(10), &mut waiting)
            .await
            .is_err()
    );
    drop(owner);
    assert!(tokio::time::timeout(Duration::from_secs(1), waiting)
        .await
        .unwrap()
        .is_some());
    drop(other);
}

#[test]
fn only_identical_model_settings_and_original_bytes_share_work() {
    let base = json!({"vision_engine":"remote", "prompt":"读图","temperature":0.2,
        "base_url":"https://one.example","max_tokens":400,"image_max_edge":448});
    let build = |cfg: &Value, model: &str, bytes: &[u8]| {
        Key::from_config("g", cfg, bytes, model.to_string(), None).unwrap()
    };
    let current = build(&base, "a", b"x");
    assert!(current != build(&base, "b", b"x"));
    assert!(current != build(&base, "a", b"y"));
    for (name, value) in [
        ("base_url", json!("https://two.example")),
        ("prompt", json!("文字")),
        ("max_tokens", json!(300)),
        ("image_max_edge", json!(640)),
        ("temperature", json!(0.3)),
    ] {
        let mut edited = base.clone();
        edited[name] = value;
        assert!(current != build(&edited, "a", b"x"), "{name}");
    }
    let linked = |u: &str| {
        Key::from_config("g",&json!({"use_active_profile":true}),b"x","m".into(),
        Some(&json!({"active_llm_profile_id":"p","llm_profiles":[{"id":"p","model":"m","base_url":u}]}))).unwrap()
    };
    assert!(linked("one") != linked("two"));
}

#[tokio::test]
async fn overlap_shares_one_inference_but_other_groups_do_not_wait() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let calls = AtomicUsize::new(0);
    let compute = || async {
        calls.fetch_add(1, Ordering::SeqCst);
        tokio::task::yield_now().await;
        Ok(sample())
    };
    let a = Request::join(&key("concurrent"));
    let b = Request::join(&key("concurrent"));
    let c = Request::join(&key("independent"));
    let (first, second, other) =
        tokio::join!(a.once(compute()), b.once(compute()), c.once(compute()));
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert!(matches!(other.unwrap().origin, Origin::Model));
    assert!(matches!(
        (first.unwrap().origin, second.unwrap().origin),
        (Origin::Model, Origin::Concurrent) | (Origin::Concurrent, Origin::Model)
    ));
}

#[tokio::test]
async fn cancellation_leaves_no_permanent_busy_or_failed_entry() {
    let k = key("cancel");
    {
        let owner = Request::join(&k);
        let waiter = Request::join(&k);
        assert!(
            tokio::time::timeout(Duration::from_millis(5), owner.once(std::future::pending()))
                .await
                .is_err()
        );
        assert!(waiter.once(async { Err("failed".into()) }).await.is_err());
        assert!(Request::join(&k).once(async { Ok(sample()) }).await.is_ok());
        assert!(owner.once(async { Ok(sample()) }).await.is_err());
    }
    assert!(Request::join(&k).once(async { Ok(sample()) }).await.is_ok());
}
