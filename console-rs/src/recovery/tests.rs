use super::*;

fn blocked_rooms() -> ([Rule; 2], Value) {
    let rules = ["模拟甲群", "模拟乙群"].map(|name| Rule {
        chat: name.to_owned(),
        mode: "auto".into(),
        ..Default::default()
    });
    let source = json!({"window_id":1,"logged_in":true,"switchable":true,"draft":false,"popup":false,
        "sessions":rules.iter().map(|r|json!({"name":r.chat,"duplicate":false,"time":"10:20","preview":"甲: 原消息","unread":0})).collect::<Vec<_>>(),
        "detached":rules.iter().map(|r|json!({"active":r.chat,"detached_verified":true,"draft":false,
            "searching":false,"popup":false,"panel_open":false})).collect::<Vec<_>>()});
    (rules, source)
}

#[test]
fn each_blocked_window_keeps_its_unread_badge_when_others_are_healthy() {
    for flag in [
        "draft",
        "popup",
        "panel_open",
        "searching",
        "desktop_read_only",
    ] {
        let (rules, mut frame) = blocked_rooms();
        let mut state = State::default();
        state.observe(Some(Sample::read(&frame)), &rules);
        assert_eq!(state.queue.len(), 2);
        state.queue.clear();
        frame["detached"][1][flag] = json!(true);
        frame["sessions"][1]["unread"] = json!(10);
        frame["sessions"][1]["preview"] = json!("[10条] 甲: 原消息");
        state.observe(Some(Sample::read(&frame)), &rules);
        assert!(state.queue.is_empty());
        assert_eq!(state.blocked.len(), 1);
        assert_eq!(state.blocked[&rules[1].chat]["unread"], 10);
        frame["sessions"][1]["unread"] = json!(0);
        frame["sessions"][1]["preview"] = json!("甲: 原消息");
        state.observe(Some(Sample::read(&frame)), &rules);
        frame["detached"][1][flag] = json!(false);
        state.observe(Some(Sample::read(&frame)), &rules);
        state.observe(Some(Sample::read(&frame)), &rules);
        assert_eq!(state.queue.len(), 1);
        let ticket = state.queue.pop_front().unwrap();
        assert_eq!(ticket.name, rules[1].chat);
        let original = ticket.original.unwrap();
        assert_eq!(original["unread"], 10);
        assert_eq!(original["preview"], "[10条] 甲: 原消息");
    }
}

#[test]
fn an_existing_scan_or_pending_ticket_does_not_swallow_another_gap() {
    let (rules, mut frame) = blocked_rooms();
    let mut state = State::default();
    state.observe(Some(Sample::read(&frame)), &rules);
    state.queue.pop_front();
    state.current = Some(rules[0].chat.clone());
    for index in 0..2 {
        frame["detached"][index]["draft"] = json!(true);
        frame["sessions"][index]["unread"] = json!(9);
        frame["sessions"][index]["preview"] = json!("[9条] 甲: 新消息");
    }
    state.observe(Some(Sample::read(&frame)), &rules);
    for index in 0..2 {
        frame["detached"][index]["draft"] = json!(false);
        frame["sessions"][index]["unread"] = json!(0);
        frame["sessions"][index]["preview"] = json!("乙: 更晚的消息");
    }
    state.observe(Some(Sample::read(&frame)), &rules);
    assert_eq!(state.blocked.len(), 1);
    assert_eq!(state.queue.len(), 1);
    state.current = None;
    state.observe(Some(Sample::read(&frame)), &rules);
    assert_eq!(state.queue.len(), 2);
    assert!(state
        .queue
        .iter()
        .all(|t| t.original.as_ref().unwrap()["unread"] == 9));
    assert!(state
        .queue
        .iter()
        .all(|t| t.original.as_ref().unwrap()["preview"] == "[9条] 甲: 新消息"));
}

#[test]
fn wechat_clocks_use_beijing_time_and_never_date_future_messages_as_yesterday() {
    let now = chrono::DateTime::parse_from_rfc3339("2026-12-30T08:41:19+08:00")
        .unwrap()
        .timestamp();
    assert_eq!(clock_at("08:41", now), Some(now - 19));
    assert_eq!(clock_at("昨天 上午8:41", now), Some(now - 86400 - 19));
    assert_eq!(clock_at("2026年12月30日 08:40", now), Some(now - 79));
    assert_eq!(clock_at("09:42", now), None);
    assert_eq!(clock_at("昨天", now), None);
}
use evidence::clock as clock_at;

fn fixture() -> (Rule, Value, Ticket) {
    let rule = Rule {
        chat: "演练群".into(),
        self_name: "小风".into(),
        strategy: "persona".into(),
        mode: "auto".into(),
        policy: json!({"recovery_enabled":true,"image_capture":true}),
        ..Default::default()
    };
    let frame = json!({"window_id":7,"verified":true,"switchable":true,"group":true,"draft":false,
        "active":"演练群","logged_in":true,
        "messages":[
            {"text":"旧记录","kind":"text","time":"前天 上午9:00","sender":""},
            {"text":"图片","kind":"text","time":"08:40","image_candidate":true,"sender":""},
            {"text":"这是哪种鸟","kind":"text","time":"08:41","sender":"小予"}
        ],
        "sessions":[{"name":"演练群","duplicate":false,"selected":true,
            "preview":"小予: 这是哪种鸟","time":"08:41","unread":0}]});
    let mut ticket = Ticket::new(
        "演练群",
        Some(&json!({"preview":"[2条] \n小予: 这是哪种鸟","time":"08:41","unread":2})),
        false,
    );
    ticket.at = chrono::DateTime::parse_from_rfc3339("2026-12-30T08:45:00+08:00")
        .unwrap()
        .timestamp();
    (rule, frame, ticket)
}

fn app(dir: &std::path::Path) -> Arc<App> {
    Arc::new(App {
        store: crate::store::Store::init(dir.to_owned()).unwrap(),
        archive: crate::archive::Archive::new(dir.to_owned()),
        desktop: crate::desktop::Desktop::offline(),
        models: crate::models::Models::offline(dir.to_owned()),
        write: Default::default(),
        monitor: Default::default(),
    })
}

#[tokio::test]
async fn managed_history_never_reimports_a_legacy_archive_as_desktop_evidence() {
    let tmp = tempfile::tempdir().unwrap();
    let s = app(tmp.path());
    let (rule, frame, ticket) = fixture();
    let (mut items, _) = evidence::visible(&frame, &ticket, &rule, 0).unwrap();
    let desktop = items.pop().unwrap();
    let mut legacy = desktop.clone();
    legacy.uid = "old".into();
    legacy.source = "archive";
    legacy.evidence = "archive_member";
    legacy.index = None;
    assert!(persist::allow_legacy_archive(&s, &rule.chat).await.unwrap());
    persist::save(&s, &rule, vec![], vec![legacy.clone()], String::new())
        .await
        .unwrap();
    let db = rusqlite::Connection::open(tmp.path().join("workspace.sqlite3")).unwrap();
    let count = |source: &str| {
        db.query_row(
            "SELECT count(*) FROM recovery_items WHERE source=?1",
            [source],
            |r| r.get::<_, i64>(0),
        )
        .unwrap()
    };
    assert_eq!(count("archive"), 1);
    // The user can activate history after the archive read, before save.
    db.execute(
        "INSERT INTO history_settings(chat,enabled,mode) VALUES(?1,1,'desktop')",
        [&rule.chat],
    )
    .unwrap();
    assert!(!persist::allow_legacy_archive(&s, &rule.chat).await.unwrap());
    assert!(persist::allow_legacy_archive(&s, "演练二群").await.unwrap());
    legacy.uid = "stale".into();
    persist::save(
        &s,
        &rule,
        vec![desktop],
        vec![legacy.clone()],
        String::new(),
    )
    .await
    .unwrap();
    assert_eq!(count("archive"), 1);
    assert_eq!(count("pelorus"), 1);
    for (enabled, mode) in [(1, "auto"), (1, "archive"), (0, "desktop"), (0, "auto")] {
        db.execute(
            "UPDATE history_settings SET enabled=?1, mode=?2",
            rusqlite::params![enabled, mode],
        )
        .unwrap();
        assert!(!persist::allow_legacy_archive(&s, &rule.chat).await.unwrap());
        legacy.uid = format!("stale-{enabled}-{mode}");
        legacy.body = "@小风 旧消息".into();
        legacy.mention = true;
        persist::save(&s, &rule, vec![], vec![legacy.clone()], String::new())
            .await
            .unwrap();
        assert_eq!(count("archive"), 1);
    }
    for table in ["records", "decisions", "history_items"] {
        assert_eq!(
            db.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            0
        );
    }
    assert_eq!(s.store.summary().await.unwrap()["items"], json!([]));
}

#[test]
fn recovery_uses_the_named_tail_but_never_lends_its_author_to_an_earlier_image() {
    let (rule, frame, t) = fixture();
    let (items, warning) = evidence::visible(&frame, &t, &rule, cutoff(&rule, t.at)).unwrap();
    assert!(warning.is_empty());
    assert_eq!(items.len(), 2);
    assert_eq!(items[0].kind, "image");
    assert!(items[0].sender.is_empty());
    assert_eq!(items[0].status(), "review");
    assert_eq!(items[0].photo(&rule.chat)["eligible"], false);
    assert_eq!(items[1].kind, "text");
    assert_eq!(items[1].status(), "recovered");
    assert_eq!(items[1].sender, "小予");
    assert_eq!(items[1].evidence, "preview_tail");
    assert_eq!(items[1].at - items[0].at, 60);
    let mut changed = frame.clone();
    changed["messages"][2]["sender"] = json!("其他人");
    assert!(evidence::visible(&changed, &t, &rule, 0).is_err());
    for (path, v) in [
        ("/sessions/0/duplicate", json!(true)),
        ("/active", json!("其他房间")),
        ("/draft", json!(true)),
        ("/verified", json!(false)),
        ("/group", json!(false)),
    ] {
        let mut other = frame.clone();
        *other.pointer_mut(path).unwrap() = v;
        assert!(evidence::visible(&other, &t, &rule, 0).is_err(), "{path}");
    }
}

#[tokio::test]
async fn recovery_photo_requires_a_matching_capture_receipt_even_after_cursor_advance_and_restart()
{
    let tmp = tempfile::tempdir().unwrap();
    let s = app(tmp.path());
    let (r, mut frame, mut t) = fixture();
    s.store.save_rules(std::slice::from_ref(&r)).await.unwrap();
    let now = Utc::now().timestamp();
    let at = (now / 60 - 6) * 60;
    let local = chrono::DateTime::from_timestamp(at, 0)
        .unwrap()
        .with_timezone(&chrono::FixedOffset::east_opt(28800).unwrap())
        .format("%Y年%m月%d日 %H:%M")
        .to_string();
    t.at = now;
    t.original = Some(json!({"preview":"小予: [图片] ","unread":0,"time":local}));
    frame["sessions"][0]["time"] = json!(local);
    frame["sessions"][0]["preview"] = json!("小予: [图片] ");
    frame["messages"] = json!([{"image_candidate":true,"kind":"image","time":local,"sender":"小予","text":"[图片]"}]);
    let (items, _) = evidence::visible(&frame, &t, &r, 0).unwrap();
    assert_eq!(items.len(), 1);
    let uid = &items[0].uid;
    let pending = persist::save(&s, &r, items.clone(), vec![], String::new())
        .await
        .unwrap();
    assert_eq!(pending[0]["eligible"], true);
    assert_eq!(pending[0]["status"], "review");
    let before = status(&s, &r.chat).await.unwrap();
    assert_eq!(before["recovered"], 0);
    assert_eq!(before["cursor_at"], "");
    // Legacy code marked a preview successful and advanced both watermarks,
    // even though the desktop was busy and no original had been saved.
    s.store.run(move|db|{
        db.execute("UPDATE recovery_items SET status='recovered'",[])?;
        db.execute("UPDATE recovery_cursor SET cursor_at=?1,last_scan=?1,last_error='微信正在处理消息，请稍后重试'",[now])?;
        Ok(())
    }).await.unwrap();
    drop(s);
    let s = app(tmp.path());
    let report = status(&s, &r.chat).await.unwrap();
    assert_eq!(report["pending"], 1);
    let (after, previous) = persist::boundary(&s, &t, &r).await.unwrap();
    assert!(after > at);
    assert!(!evidence::worth_opening(&t, &r, previous));
    assert_eq!(persist::pending_photo(&s, &t, &r).await.unwrap(), Some(at));
    assert!(
        confirm_image(&s, &r.chat, uid, "另一个人", "preview_tail", at)
            .await
            .is_err()
    );
    assert!(
        confirm_image(&s, &r.chat, uid, "小予", "preview_tail", at + 1)
            .await
            .is_err()
    );
    confirm_image(&s, &r.chat, uid, "小予", "preview_tail", at)
        .await
        .unwrap();
    drop(s);
    let s = app(tmp.path());
    let report = status(&s, &r.chat).await.unwrap();
    assert_eq!(report["pending"], 0);
    assert_eq!(report["recovered"], 1);
    assert_eq!(report["last_error"], "");
    assert!(persist::pending_photo(&s, &t, &r).await.unwrap().is_none());
    assert!(persist::save(&s, &r, items, vec![], String::new())
        .await
        .unwrap()
        .is_empty());
}

#[test]
fn recovery_busy_photo_waits_without_blocking_another_room_or_repeating_confirmed_rows() {
    let entries = vec![
        json!({"uid":"a","eligible":true}),
        json!({"uid":"b","eligible":true}),
        json!({"uid":"c","eligible":false}),
        json!({"uid":"d","eligible":true}),
    ];
    let report =
        json!({"pending_uids":["a","b","c","d"],"captured_uids":["a"],"duplicate_uids":["b"]});
    let only = pending(entries, &report);
    assert_eq!(only, vec![json!({"uid":"d","eligible":true})]);
    let mut ticket = Ticket::new("甲", None, false);
    let other = Ticket::new("乙", None, false);
    let mut now = Instant::now();
    assert!(ticket.defer(now));
    let mut state = State::default();
    state.queue.push_back(ticket);
    state.queue.push_back(other);
    assert_eq!(state.due(now).unwrap().name, "乙");
    assert!(state.due(now + Duration::from_secs(2)).is_none());
    now += Duration::from_secs(3);
    let mut waiting = state.due(now).unwrap();
    for wait in [8, 20, 45, 90] {
        assert!(waiting.defer(now));
        now += Duration::from_secs(wait);
        assert_eq!(waiting.ready, now);
    }
    assert!(!waiting.defer(now));
}

#[test]
fn recovery_initial_read_and_self_previews_do_not_authorize_background_navigation() {
    let (rule, frame, mut t) = fixture();
    assert!(evidence::worth_opening(&t, &rule, 0));
    t.original = Some(frame["sessions"][0].clone());
    assert!(!evidence::worth_opening(&t, &rule, 0));
    assert!(evidence::worth_opening(&t, &rule, t.at - 360));
    for name in ["我", "自己", "Me", "You", "小风"] {
        t.original =
            Some(json!({"unread":2,"preview":format!("[2条] {name}: [图片]"),"time":"08:41"}));
        assert!(!evidence::worth_opening(&t, &rule, t.at - 360));
    }
}

#[tokio::test]
async fn recovery_repeated_scans_restart_and_manual_approval_do_not_create_live_messages() {
    let tmp = tempfile::tempdir().unwrap();
    let s = app(tmp.path());
    let (rule, frame, mut t) = fixture();
    s.store
        .save_rules(std::slice::from_ref(&rule))
        .await
        .unwrap();
    t.manual = true;
    let (items, _) = evidence::visible(&frame, &t, &rule, cutoff(&rule, t.at)).unwrap();
    let uid = items[0].uid.clone();
    for _ in 0..2 {
        persist::save(&s, &rule, items.clone(), vec![], String::new())
            .await
            .unwrap();
    }
    let report = status(&s, &rule.chat).await.unwrap();
    assert_eq!(report["total"], 2);
    assert_eq!(report["pending"], 1);
    assert_eq!(report["cursor_at"], stamp(items[1].at));
    let first = history(&s, &json!({"chat":rule.chat,"limit":"1"}))
        .await
        .unwrap();
    assert_eq!(first["has_more"], true);
    assert_eq!(first["items"][0]["sender"], "小予");
    let second = history(
        &s,
        &json!({"chat":rule.chat,"before_seq":first["next_before_seq"]}),
    )
    .await
    .unwrap();
    assert_eq!(second["items"][0]["uid"], uid);
    assert_eq!(second["items"][0]["sender"], "");
    assert_eq!(second["has_more"], false);
    let now = Utc::now().timestamp();
    confirm_image(&s, &rule.chat, &uid, "另一位", "manual", now - 30)
        .await
        .unwrap();
    assert!(
        confirm_image(&s, &rule.chat, &uid, "小予", "manual", now - 30)
            .await
            .is_err()
    );
    drop(s);
    let restarted = app(tmp.path());
    let status = status(&restarted, &rule.chat).await.unwrap();
    assert_eq!(status["recovered"], 2);
    assert_eq!(status["pending"], 0);
    assert_eq!(restarted.store.summary().await.unwrap()["items"], json!([]));
    assert_eq!(
        restarted
            .store
            .recent(rule.chat.clone(), String::new(), 300)
            .await
            .unwrap()["items"],
        json!([])
    );
    assert_eq!(
        restarted.store.decisions(rule.chat).await.unwrap()["items"],
        json!([])
    );
}

#[tokio::test]
async fn recovery_excludes_merged_live_parts_and_preserves_old_mentions_for_manual_review() {
    let tmp = tempfile::tempdir().unwrap();
    let s = app(tmp.path());
    let (rule, frame, t) = fixture();
    s.store
        .save_rules(std::slice::from_ref(&rule))
        .await
        .unwrap();
    let (mut items, _) = evidence::visible(&frame, &t, &rule, 0).unwrap();
    let mut part = items.pop().unwrap();
    part.at = Utc::now().timestamp();
    s.store
        .receive(
            rule.chat.clone(),
            Some(("请问 这是哪种鸟".into(), "小予".into())),
        )
        .await
        .unwrap();
    s.store.log_decision(rule.chat.clone(),json!({"message":"请问 这是哪种鸟","sender":"小予","decision":"silent","parts":["请问","这是哪种鸟"]})).await.unwrap();
    persist::save(&s, &rule, vec![part], vec![], String::new())
        .await
        .unwrap();
    assert_eq!(status(&s, &rule.chat).await.unwrap()["total"], 0);
    let mut current = frame;
    let mut prior = t;
    prior.original =
        Some(json!({"preview":"[1条] 小予: @小风\u{2005}在吗","time":"08:41","unread":1}));
    current["messages"][2]["text"] = json!("@小风\u{2005}在吗");
    current["sessions"][0]["preview"] = json!("小予: @小风\u{2005}在吗");
    let (items, _) = evidence::visible(&current, &prior, &rule, 0).unwrap();
    assert_eq!(items[0].status(), "review");
    persist::save(&s, &rule, items, vec![], String::new())
        .await
        .unwrap();
    assert_eq!(status(&s, &rule.chat).await.unwrap()["mentions"], 1);
    assert_eq!(s.store.summary().await.unwrap()["items"], json!([]));
    assert_eq!(
        s.store.recent(rule.chat, String::new(), 300).await.unwrap()["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn previously_verified_photo_survives_a_new_tail_but_not_a_different_context() {
    let dir = tempfile::tempdir().unwrap();
    let s = app(dir.path());
    let (rule, mut f, mut t) = fixture();
    s.store
        .save_rules(std::slice::from_ref(&rule))
        .await
        .unwrap();
    let at = (Utc::now().timestamp() / 60 - 20) * 60;
    let time = |ts| {
        chrono::DateTime::from_timestamp(ts, 0)
            .unwrap()
            .with_timezone(&chrono::FixedOffset::east_opt(28800).unwrap())
            .format("%Y年%m月%d日 %H:%M")
            .to_string()
    };
    f["messages"] = json!([{"text":"第一条","kind":"text"},{"text":"第二条","kind":"text"},{"text":"第三条","kind":"text"},
    {"text":"[图片]","time":time(at),"sender":"甲","kind":"image","image_candidate":true}]);
    let uid = image_uid(&f, 3).unwrap();
    let row = json!({"name":rule.chat,"selected":true,"duplicate":false,"time":time(at),"preview":"甲: [图片]","unread":1});
    t.at = at + 5;
    t.original = Some(row.clone());
    f["sessions"] = json!([row]);
    let (items, _) = evidence::visible(&f, &t, &rule, at - 180).unwrap();
    persist::save(&s, &rule, items, vec![], String::new())
        .await
        .unwrap();
    f["messages"][3] =
        json!({"text":"图片","kind":"text","sender":"","time":time(at-120),"image_candidate":true});
    f["messages"]
        .as_array_mut()
        .unwrap()
        .push(json!({"kind":"text","sender":"乙","text":"后来的另一位成员","time":time(at+660)}));
    assert_ne!(image_uid(&f, 3), Some(uid.clone()));
    assert_eq!(
        linked_photo(&s, &rule, &f).await.unwrap(),
        Some((3, uid.clone(), "甲".to_owned(), at, true))
    );
    let mut other = f.clone();
    other["messages"][0]["text"] = json!("不一样的前文");
    assert_eq!(linked_photo(&s, &rule, &other).await.unwrap(), None);
    other = f.clone();
    other["messages"][3]["sender"] = json!("乙");
    assert_eq!(linked_photo(&s, &rule, &other).await.unwrap(), None);
    other = f.clone();
    other["messages"]
        .as_array_mut()
        .unwrap()
        .push(json!({"kind":"image","sender":"甲","time":time(at+690)}));
    assert_eq!(linked_photo(&s, &rule, &other).await.unwrap(), None);
    confirm_image(&s, &rule.chat, &uid, "甲", "preview_tail", at)
        .await
        .unwrap();
    assert!(!linked_photo(&s, &rule, &f).await.unwrap().unwrap().4);
}
