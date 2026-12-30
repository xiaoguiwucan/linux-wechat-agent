use super::*;

fn snapshot() -> Value {
    let now = chrono::Local::now();
    let offset = if now.offset().local_minus_utc() == 0
        && std::env::var("TZ").is_ok_and(|v| v == "Asia/Shanghai")
    {
        8
    } else {
        0
    };
    let time = (now + chrono::Duration::hours(offset))
        .format("%H:%M")
        .to_string();
    json!({"active":"图片取证测试群","window_id":42,"members":8,"logged_in":true,"verified":true,
    "group":true,"detached_verified":true,"draft":false,"panel_open":false,
    "searching":false,"popup":false,"focused":false,"editable":false,
    "sessions":[{"name":"图片取证测试群","time":time,"preview":"其他人：[视频]"}],
    "messages":[
      {"kind":"text","text":"更早的消息"},
      {"kind":"text","text":"首句回显","quoted_target":"甲"},
      {"kind":"text","text":"图片","image_candidate":true,"sender":"","time":""},
      {"kind":"text","text":"看看这是啥","sender":"甲","time":time}
    ]})
}
fn receipt(frame: &Value, index: usize, uid: &str) -> Receipt {
    Receipt {
        row: Row::read(frame, index).unwrap(),
        sender: "甲".into(),
        uid: uid.into(),
    }
}

#[test]
fn image_after_echo_survives_cropped_top_and_later_video() {
    let frame = snapshot();
    let r = receipt(&frame, 2, "first");
    let mut later = frame.clone();
    let rows = later["messages"].as_array_mut().unwrap();
    rows[3]["sender"] = json!("");
    rows[3]["time"] = json!("");
    rows.push(json!({"kind":"video","text":"[视频]","sender":"另一位"}));
    rows.remove(0);
    assert_eq!(r.row.locate(&later), Some(1));
    assert_eq!(Row::read(&later, 1).unwrap().locate(&later), Some(1));
    later["messages"].as_array_mut().unwrap().remove(0);
    assert_eq!(r.row.locate(&later), Some(0));
    assert_eq!(r.row.locate(&frame), Some(2));
    assert_eq!(
        r.value(2)["uid"],
        crate::recovery::image_uid(&frame, 2).unwrap()
    );
    later["messages"][1]["text"] = json!("另一个问题");
    assert!(r.row.locate(&later).is_none());
}

#[test]
fn unverified_own_quoted_stale_or_changed_rows_never_prove_ownership() {
    let frame = snapshot();
    let r = receipt(&frame, 2, "first");
    for (path, value) in [
        ("/window_id", json!(43)),
        ("/members", json!(9)),
        ("/active", json!("另一群")),
        ("/draft", json!(true)),
        ("/messages/2/image_candidate", json!(false)),
        ("/messages/1/text", json!("前文被替换")),
        ("/messages/3/text", json!("问题被替换")),
        ("/messages/2/sender", json!("乙")),
    ] {
        let mut changed = frame.clone();
        *changed.pointer_mut(path).unwrap() = value;
        assert!(r.row.check(&changed, "甲").is_none(), "{path}");
    }
    for (field, value) in [("own", json!(true)), ("quoted_target", json!("乙"))] {
        let mut changed = frame.clone();
        changed["messages"][2][field] = value;
        assert!(Row::read(&changed, 2).is_none());
    }
    let mut old = frame;
    old["messages"][3]["time"] = json!("昨天 18:08");
    old["sessions"][0]["time"] = json!("昨天 18:08");
    assert!(Row::read(&old, 2).is_none());
}

#[test]
fn consecutive_photos_in_one_minute_have_distinct_ids_and_indices() {
    let mut frame = snapshot();
    let rows = frame["messages"].as_array_mut().unwrap();
    for _ in 1..6 {
        rows.insert(2, rows[2].clone());
    }
    let mut keys = HashSet::new();
    for i in 2..8 {
        let row = Row::read(&frame, i).unwrap();
        assert_eq!(row.locate(&frame), Some(i));
        assert!(keys.insert(row.id));
    }
    // Repeated anonymous picture+text pairs are unsafe when the matching
    // row cannot be chosen after the first pair scrolls out.
    let mut duplicate = snapshot();
    let r = receipt(&duplicate, 2, "first");
    let rows = duplicate["messages"].as_array_mut().unwrap();
    rows.extend(rows.clone());
    assert!(r.row.locate(&duplicate).is_none());
}

#[test]
fn one_exact_claim_per_image_and_history_file_never_crosses_a_sender() {
    let mut frame = snapshot();
    frame["active"] = json!("图片独立原图回执测试群");
    let rows = frame["messages"].as_array_mut().unwrap();
    rows.insert(2, rows[2].clone());
    let first = receipt(&frame, 2, "wechat_history_abc");
    let second = receipt(&frame, 3, "wechat_next");
    let title = &first.row.title;
    let context = json!({"sender":"甲","uid":first.row.id});
    let mut ledger = Ledger::new();
    second.latest(&mut ledger, &frame, 3);
    first.latest(&mut ledger, &frame, 2);
    assert_eq!(ledger[&(title.clone(), "甲".into())].id, second.uid);
    {
        let mut cache = READY.lock().unwrap();
        cache.insert(first.row.key(), first.clone());
        cache.insert(second.row.key(), second.clone());
    }
    assert_eq!(image_witness(&frame, 2), Some("甲".into()));
    assert_eq!(
        followup_claim(title, "甲", &context).unwrap(),
        Some(first.uid.clone())
    );
    assert!(confirm_context(title, "甲", &context, &second.uid).is_err());
    assert!(confirm_context(title, "甲", &context, &first.uid).is_ok());
    assert!(confirm_context(title, "乙", &context, &first.uid).is_err());
    assert!(confirm_context("另一群", "甲", &context, &first.uid).is_err());
    assert!(fresh_history(title, "甲", &context, &first.uid, 30));
    assert!(!fresh_history(title, "甲", &context, &second.uid, 30));
    let mut changed = frame;
    changed["window_id"] = json!(987);
    assert!(image_witness(&changed, 2).is_none());
    let mut cache = READY.lock().unwrap();
    cache.remove(&first.row.key());
    cache.remove(&second.row.key());
}

#[test]
fn gate_allows_only_one_export_for_an_identical_image() {
    let id = ("取证锁测试".into(), "row-1".into());
    let first = gate(id.clone());
    let _worker = first.try_lock().unwrap();
    assert!(gate(id).try_lock().is_err());
    assert!(gate(("取证锁测试".into(), "row-2".into()))
        .try_lock()
        .is_ok());
}

#[test]
fn successful_readback_replaces_a_failed_tail_but_not_a_later_one() {
    let frame = snapshot();
    let mut ledger = Ledger::new();
    let key = ("图片取证测试群".into(), "甲".into());
    register(&mut ledger, &key, "failed");
    ledger.get_mut(&key).unwrap().row_id = crate::recovery::image_uid(&frame, 2).unwrap();
    ledger.get_mut(&key).unwrap().updated = Some(Instant::now() - Duration::from_secs(1));
    finish(&mut ledger, &key, "failed", Some("未成功".into()));
    let saved = receipt(&frame, 2, "fresh");
    saved.latest(&mut ledger, &frame, 2);
    assert_eq!(ledger[&key].id, "fresh");
    assert!(!ledger[&key].capture_failed);
    register(&mut ledger, &key, "pending");
    saved.latest(&mut ledger, &frame, 2);
    assert_eq!(ledger[&key].id, "pending");
    assert!(ledger[&key].busy);
}

#[test]
fn verified_attachment_looks_up_exact_original_even_when_newer_photos_exist() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(
        "CREATE TABLE messages(
          chat_username TEXT,sender_display_name TEXT,source_message_db TEXT,type_label TEXT,
          message_uid TEXT,content_sha256 TEXT,create_time INTEGER);
        CREATE TABLE image_understanding_cache(
          chat_username TEXT,message_uid TEXT,media_sha256 TEXT,summary TEXT,updated_at INTEGER);
        INSERT INTO messages VALUES
          ('g','甲','wechat_capture','image','a',hex(zeroblob(32)),100),
          ('g','甲','wechat_capture','image','b',hex(zeroblob(32)),101);
        INSERT INTO image_understanding_cache VALUES
          ('g','a',hex(zeroblob(32)),'甲先发的书',10),
          ('g','b',hex(zeroblob(32)),'甲后发的花',11);",
    )
    .unwrap();
    let mut scope = PhotoScope {
        chat: "g",
        sender: "甲",
        body: "看看这是啥",
        expected: Some("a"),
        anchor: None,
        range: 90..=120,
        limit: 1,
        paired: true,
    };
    assert_eq!(
        scope.caption(&db, &db).unwrap().unwrap().summary,
        "甲先发的书"
    );
    scope.paired = false;
    assert!(scope.caption(&db, &db).unwrap().is_none());
    scope.paired = true;
    scope.sender = "乙";
    assert!(scope.caption(&db, &db).unwrap().is_none());
    scope.sender = "甲";
    scope.range = 101..=120;
    assert!(scope.caption(&db, &db).unwrap().is_none());
}
