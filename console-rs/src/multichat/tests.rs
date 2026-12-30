use super::*;

const Q: &str = "@演示助手\u{2005}这是啥？";
fn rule(name: &str) -> Rule {
    Rule {
        chat: name.into(),
        self_name: "演示助手".into(),
        strategy: "persona".into(),
        mode: "auto".into(),
        policy: json!({"image_capture":true,"image_merge_ms":3500,"independent_source":false,"merge_enabled":true}),
        ..Default::default()
    }
}
fn frame(chat: &str, sender: &str, words: &[&str]) -> Value {
    let mut local = chrono::Local::now();
    if local.offset().local_minus_utc() == 0
        && std::env::var("TZ").is_ok_and(|v| v == "Asia/Shanghai")
    {
        local += chrono::Duration::hours(8);
    }
    let clock = local.format("%H:%M").to_string();
    let rows = words
        .iter()
        .enumerate()
        .map(|(idx, word)| {
            json!({
                "text":word,"sender":if idx+1==words.len(){sender}else{""},"time":clock,
                "kind":if *word=="[图片]" {"image"}else{"text"}
            })
        })
        .collect::<Vec<_>>();
    json!({"active":chat,"messages":rows,"window_id":1,"group":true,"editable":true,"draft":false,
        "focused":true,"popup":false,"searching":false,"verified":true,"switchable":true,"members":8,
        "sessions":[{"name":chat,"preview":format!("{sender}: {}",words.last().unwrap()),"time":clock}]})
}
fn resolve(watcher: &mut Scheduler, rule: &Rule, view: &Value) -> Vec<Turn> {
    let p = watcher.confirm(view, &rule.chat).unwrap();
    let mut turns = p
        .batch
        .resolve(view["messages"].as_array().unwrap(), rule, watcher.now(), 1)
        .unwrap();
    media::annotate(rule, view, &mut turns, &p.images);
    turns
}
#[test]
fn named_mention_survives_loss_of_its_sender_after_photo_and_quotes_the_text_only() {
    for sender in ["测试甲", "测试乙"] {
        let r = rule("测试图文群");
        let mut w = Scheduler::default();
        let rules = std::slice::from_ref(&r);
        w.observe(&frame(&r.chat, "测试甲", &["好"]), rules);
        w.observe(&frame(&r.chat, "测试甲", &["好", Q]), rules);
        assert!(w.chats[&r.chat].pending.as_ref().unwrap().batch.priority());
        assert!(
            w.chats[&r.chat]
                .pending
                .as_ref()
                .unwrap()
                .batch
                .remaining(w.now())
                > Duration::from_secs(2)
        );
        let image = frame(&r.chat, sender, &["好", Q, "[图片]"]);
        w.observe(&image, rules);
        w.observe(&image, rules);
        let turns = resolve(&mut w, &r, &image);
        assert_eq!(turns.len(), 1);
        assert_eq!(turns[0].anchor, 1);
        let row = &turns[0].newest;
        assert_eq!(row["parts"], json!([Q]));
        assert_eq!(row["sender"], "测试甲");
        assert_eq!(row["self_mention"], "演示助手");
        assert_eq!(row["interleaved_batch"], true);
        if sender == "测试甲" {
            assert_eq!(row["image_context"]["position"], "after");
            assert_eq!(row["image_context"]["index"], 2);
        } else {
            assert_eq!(row["image_context"]["blocked"], true);
        }
        w.observe(&image, rules);
        assert!(w.queue().is_empty());
    }
}
#[test]
fn one_poll_mention_and_image_require_separate_author_evidence() {
    for proven in [false, true] {
        let rules = [rule("测试首见群")];
        let r = &rules[0];
        let mut w = Scheduler::default();
        w.observe(&frame(&r.chat, "测试甲", &["好"]), &rules);
        let mut image = frame(&r.chat, "测试甲", &["好", Q, "[图片]"]);
        if proven {
            image["verified_authors"] = json!({"1":"测试甲"});
        }
        w.observe(&image, &rules);
        assert_eq!(w.queue().len(), usize::from(proven));
        assert_eq!(image["messages"][1]["sender"], "");
        if proven {
            let turns = resolve(&mut w, r, &image);
            assert_eq!(turns[0].newest["self_mention"], "演示助手");
        }
    }
}
#[test]
fn photo_before_text_requires_a_named_photo_and_never_becomes_a_text_turn() {
    let rules = [rule("图片先行测试")];
    let r = &rules[0];
    let mut w = Scheduler::default();
    w.observe(&frame(&r.chat, "测试甲", &["好"]), &rules);
    w.observe(&frame(&r.chat, "测试甲", &["好", "[图片]"]), &rules);
    assert!(w.queue().is_empty());
    let mut latest = frame(&r.chat, "测试甲", &["好", "[图片]", Q]);
    latest["messages"][1]["sender"] = json!("测试甲");
    w.observe(&latest, &rules);
    let turns = resolve(&mut w, r, &latest);
    assert_eq!(turns[0].newest["image_context"]["position"], "before");
    assert_eq!(turns[0].newest["parts"], json!([Q]));
}
#[test]
fn detached_window_owns_one_cursor_without_focus_or_main_sidebar() {
    let rules = [rule("独立演练群")];
    let r = &rules[0];
    let mut w = Scheduler::default();
    let mut view = frame(&r.chat, "测试甲", &["好"]);
    view["sessions"] = json!([]);
    view["switchable"] = json!(false);
    for lines in [vec!["好"], vec!["好", Q]] {
        let mut window = frame(&r.chat, "测试甲", &lines);
        window["window_id"] = json!(101);
        window["detached_verified"] = json!(true);
        window["focused"] = json!(false);
        window["editable"] = json!(false);
        view["detached"] = json!([window]);
        w.observe(&view, &rules);
    }
    assert_eq!(w.queue().len(), 1);
    w.clock = Some(Instant::now() + Duration::from_secs(13));
    assert_eq!(w.choose(&rules, &BTreeMap::new()), Some(0));
    let turns = resolve(&mut w, r, &view["detached"][0]);
    assert_eq!(turns[0].newest["sender"], "测试甲");
    w.observe(&view, &rules);
    assert!(w.queue().is_empty());
}

#[test]
fn detached_cursor_outlives_main_tab_grace_and_accepts_only_new_verified_tail() {
    let rules = [rule("小群窗演练")];
    let r = &rules[0];
    let mut w = Scheduler::default();
    let mut view = frame("其他页面", "测试甲", &["主窗口内容"]);
    let start = Instant::now();
    for tick in [0, 20, 40, 59, 61] {
        let lines = if tick == 61 {
            vec![Q]
        } else {
            vec!["旧窗口", "已经顶掉的上一行"]
        };
        let mut window = frame(&r.chat, "测试甲", &lines);
        window["window_id"] = json!(112);
        window["detached_verified"] = json!(true);
        window["focused"] = json!(false);
        view["detached"] = json!([window]);
        view["switchable"] = json!(tick == 0);
        w.clock = Some(start + Duration::from_secs(tick));
        w.observe(&view, &rules);
        assert_eq!(w.queue().len(), usize::from(tick == 61));
    }
    w.clock = Some(start + Duration::from_secs(62));
    w.cadence = Some(Duration::from_millis(650));
    assert!(w.delay().unwrap() <= 0.3);
    w.clock = Some(start + Duration::from_secs(74));
    assert_eq!(w.choose(&rules, &BTreeMap::new()), Some(0));
    let t = resolve(&mut w, r, &view["detached"][0]);
    assert_eq!(t[0].newest["parts"], json!([Q]));
}

#[test]
fn no_overlap_never_replays_history_and_only_binds_an_attested_pair() {
    let rules = [rule("更换视口测试")];
    let r = &rules[0];
    let mut w = Scheduler::default();
    w.observe(&frame(&r.chat, "测试甲", &["之前的消息"]), &rules);
    let mut stale = frame(&r.chat, "测试甲", &["往回翻的内容"]);
    stale["sessions"][0]["time"] = json!("昨天 12:34");
    w.observe(&stale, &rules);
    assert!(w.queue().is_empty());
    let mut now = frame(&r.chat, "测试甲", &["不是本次内容", Q, "[图片]"]);
    now["verified_authors"] = json!({"1":"测试甲"});
    w.observe(&now, &rules);
    let turns = resolve(&mut w, r, &now);
    assert_eq!(turns.len(), 1);
    assert_eq!(turns[0].newest["parts"], json!([Q]));
    assert_eq!(turns[0].newest["image_context"]["index"], 2);
}

#[test]
fn an_identical_body_requires_an_actual_new_position_not_a_preview_redraw() {
    let rules = [rule("模拟重复文本")];
    let r = &rules[0];
    let mut w = Scheduler::default();
    w.observe(&frame(&r.chat, "甲", &["前文"]), &rules);
    let first = frame(&r.chat, "甲", &["前文", "嗯"]);
    w.observe(&first, &rules);
    assert_eq!(resolve(&mut w, r, &first).len(), 1);
    let mut badge = first.clone();
    badge["sessions"][0]["unread"] = json!(3);
    w.observe(&badge, &rules);
    assert!(w.queue().is_empty());
    let repeat = frame(&r.chat, "甲", &["前文", "嗯", "嗯"]);
    w.observe(&repeat, &rules);
    let next = resolve(&mut w, r, &repeat);
    assert_eq!(next.len(), 1);
    assert_eq!(next[0].anchor, 2);
    assert_eq!(next[0].newest["parts"], json!(["嗯"]));
    w.observe(&repeat, &rules);
    assert!(w.queue().is_empty());
}

#[test]
fn direct_picture_question_waits_for_upload_and_ignores_older_photo_in_view() {
    let mut r = rule("模拟上传间隔");
    r.policy["merge_max_wait_ms"] = json!(5000);
    let rules = std::slice::from_ref(&r);
    let mut w = Scheduler::default();
    let earlier = frame(&r.chat, "甲", &["前文", "[图片]"]);
    w.observe(&earlier, rules);
    let start = Instant::now();
    w.clock = Some(start);
    let mut question = frame(&r.chat, "甲", &["前文", "[图片]", Q]);
    question["messages"][1]["time"] = json!("昨天 12:34");
    w.observe(&question, rules);
    assert_eq!(w.queue()[0]["remaining_ms"], 12000);
    for ms in [3734, 5001, 11889] {
        w.clock = Some(start + Duration::from_millis(ms));
        w.observe(&question, rules);
        assert_eq!(w.choose(rules, &BTreeMap::new()), None);
    }
    // Reproduce an 11.890 second gap between first text and image frames.
    let mut with_photo = frame(&r.chat, "甲", &["前文", "[图片]", Q, "[图片]"]);
    with_photo["messages"][1]["time"] = json!("昨天 12:34");
    w.clock = Some(start + Duration::from_millis(11890));
    w.observe(&with_photo, rules);
    w.observe(&with_photo, rules);
    assert_eq!(w.choose(rules, &BTreeMap::new()), Some(0));
    let turns = resolve(&mut w, &r, &with_photo);
    assert_eq!(turns.len(), 1);
    let message = &turns[0].newest;
    assert_eq!(message["merge_wait_ms"], 11890);
    assert_eq!(message["parts"], json!([Q]));
    assert_eq!(message["image_context"]["index"], 3);
    assert_eq!(message["image_context"]["position"], "after");
    assert_eq!(
        message["image_context"]["uid"],
        crate::recovery::image_uid(&with_photo, 3).unwrap()
    );
    let later = verified_late_image(&r, &with_photo, &turns[0]).unwrap();
    assert_eq!(later["index"], 3);
    for (k, v) in [
        ("sender", json!("乙")),
        ("time", json!("昨天 12:34")),
        ("own", json!(true)),
    ] {
        let mut bad = with_photo.clone();
        bad["messages"][3][k] = v;
        assert!(verified_late_image(&r, &bad, &turns[0]).is_none());
    }
    let mut conflict = with_photo.clone();
    conflict["messages"][2]["sender"] = json!("乙");
    assert!(verified_late_image(&r, &conflict, &turns[0]).is_none());
    let mut other = with_photo.clone();
    other["active"] = json!("另一个群");
    assert!(verified_late_image(&r, &other, &turns[0]).is_none());
}

#[test]
fn question_wait_is_per_room_and_bounded_separately_from_ordinary_images() {
    for (configured, expected) in [(5, 1000), (7300, 7300), (40000, 30000)] {
        let mut r = rule("演练边界");
        r.policy["image_question_wait_ms"] = json!(configured);
        let mut w = Scheduler::default();
        let rules = std::slice::from_ref(&r);
        w.observe(&frame(&r.chat, "甲", &["之前"]), rules);
        let start = Instant::now();
        w.clock = Some(start);
        w.observe(&frame(&r.chat, "甲", &["之前", Q]), rules);
        w.clock = Some(start + Duration::from_millis(expected - 1));
        assert!(w.choose(rules, &BTreeMap::new()).is_none());
        w.clock = Some(start + Duration::from_millis(expected));
        assert_eq!(w.choose(rules, &BTreeMap::new()), Some(0));
    }
    let r = rule("其他群");
    assert_eq!(image_question_wait(&r, Q), Some(Duration::from_secs(12)));
    assert_eq!(image_question_wait(&r, "@演示助手 在吗"), None);
    assert_eq!(image_question_wait(&r, "@另外一位 这是什么动物"), None);
    assert_eq!(media::interval(&r), Duration::from_millis(3500));
}

fn child_view(r: &Rule, words: &[&str]) -> Value {
    let mut view = frame("主窗", "主窗甲", &["正文"]);
    let mut child = frame(&r.chat, "测试甲", words);
    child["detached_verified"] = json!(true);
    child["window_id"] = json!(52);
    child["focused"] = json!(false);
    child["editable"] = json!(false);
    view["detached"] = json!([child]);
    view
}

#[test]
fn transient_tree_loss_recovers_only_a_new_proven_mention_once_with_or_without_a_photo() {
    for (case, delay, picture) in [
        ("仅文字", 18, false),
        ("独立图文", 18, true),
        ("短时图文", 10, true),
    ] {
        let mut r = rule(&format!("恢复验证{case}"));
        r.policy["independent_source"] = json!(true);
        let rules = std::slice::from_ref(&r);
        let mut w = Scheduler::default();
        let start = Instant::now();
        w.clock = Some(start);
        w.observe(&child_view(&r, &["旧内容"]), rules);
        w.clock = Some(start + Duration::from_secs(1));
        w.observe(
            &json!({"window_id":1,"sessions":[],"logged_in":false}),
            rules,
        );
        crate::feed::test_notification(&r, &format!("测试甲: {Q}"), start + Duration::from_secs(3));
        w.clock = Some(start + Duration::from_secs(delay));
        let view = if picture {
            child_view(&r, &["旧内容", Q, "[图片]"])
        } else {
            child_view(&r, &["旧内容", Q])
        };
        w.observe(&view, rules);
        assert_eq!(w.queue().len(), 1, "{case}");
        assert_eq!(crate::feed::status(&r.chat)["matched"], 1);
        let turns = resolve(&mut w, &r, &view["detached"][0]);
        assert_eq!(turns.len(), 1);
        assert_eq!(turns[0].newest["sender"], "测试甲");
        assert_eq!(turns[0].newest["parts"], json!([Q]));
        if picture {
            assert_eq!(turns[0].newest["image_context"]["index"], 2);
            assert_eq!(view["detached"][0]["messages"][1]["sender"], "");
        }
        w.observe(&view, rules);
        assert!(w.queue().is_empty());
        let mut restarted = Scheduler::default();
        restarted.observe(&view, rules);
        assert!(restarted.queue().is_empty());
    }
}

#[test]
fn restored_photo_never_credits_an_unwitnessed_or_mismatched_question_to_its_sender() {
    for case in [
        "无凭证",
        "超时",
        "重启",
        "他人",
        "过期",
        "旧消息",
        "重复",
        "作者冲突",
        "人数变化",
        "换窗",
        "换主窗",
        "仅普通消息",
    ] {
        let mut r = rule(&format!("拒绝续接{case}"));
        r.policy["independent_source"] = json!(true);
        let rules = std::slice::from_ref(&r);
        let mut w = Scheduler::default();
        let start = Instant::now();
        w.clock = Some(start);
        let prior = if case == "旧消息" { Q } else { "旧内容" };
        w.observe(&child_view(&r, &[prior]), rules);
        w.clock = Some(start + Duration::from_secs(1));
        w.observe(
            &json!({"window_id":1,"sessions":[],"logged_in":false}),
            rules,
        );
        let body = if case == "仅普通消息" {
            "看图"
        } else {
            Q
        };
        let sender = if case == "他人" {
            "测试乙"
        } else {
            "测试甲"
        };
        if case != "无凭证" {
            crate::feed::test_notification(
                &r,
                &format!("{sender}: {body}"),
                start + Duration::from_secs(2),
            );
        }
        let delay = if case == "超时" { 27 } else { 18 };
        if case == "重启" {
            w = Scheduler::default();
        }
        w.clock = Some(start + Duration::from_secs(delay));
        let mut view = child_view(&r, &["旧内容", body, "[图片]"]);
        match case {
            "过期" => view["detached"][0]["messages"][1]["time"] = json!("昨天 12:34"),
            "重复" => view["detached"][0]["messages"][0]["text"] = json!(Q),
            "作者冲突" => view["detached"][0]["verified_authors"] = json!({"1":"测试乙"}),
            "人数变化" => view["detached"][0]["members"] = json!(9),
            "换窗" => view["detached"][0]["window_id"] = json!(56),
            "换主窗" => view["window_id"] = json!(2),
            _ => {}
        }
        w.observe(&view, rules);
        assert!(w.queue().is_empty(), "{case}");
        assert_eq!(crate::feed::status(&r.chat)["matched"], 0, "{case}");
    }
}

#[test]
fn main_popup_keeps_read_only_child_pending_until_writable() {
    let rules = [rule("演练独立群")];
    let r = &rules[0];
    let mut w = Scheduler::default();
    w.observe(&child_view(r, &["之前"]), &rules);
    let start = Instant::now();
    let mut held = child_view(r, &["之前", Q]);
    held["popup"] = json!(true);
    held["detached"][0]["desktop_read_only"] = json!(true);
    w.clock = Some(start);
    w.observe(&held, &rules);
    assert_eq!(w.queue().len(), 1);
    w.clock = Some(start + Duration::from_secs(13));
    assert_eq!(w.choose(&rules, &BTreeMap::new()), None);
    let open = child_view(r, &["之前", Q]);
    w.observe(&open, &rules);
    assert_eq!(w.choose(&rules, &BTreeMap::new()), Some(0));
    assert_eq!(
        resolve(&mut w, r, &open["detached"][0])[0].newest["parts"],
        json!([Q])
    );
    w.observe(&open, &rules);
    assert!(w.queue().is_empty());
}

#[test]
fn child_draft_does_not_advance_cursor_and_long_pause_does_not_replay() {
    for (secs, expected) in [(12, 1), (18, 0)] {
        let rules = [rule("草稿恢复演练")];
        let r = &rules[0];
        let mut w = Scheduler::default();
        w.observe(&child_view(r, &["之前"]), &rules);
        let start = Instant::now();
        let mut held = child_view(r, &["之前", Q]);
        held["detached"][0]["draft"] = json!(true);
        w.clock = Some(start + Duration::from_secs(2));
        w.observe(&held, &rules);
        assert!(w.queue().is_empty());
        assert_eq!(w.windows[&r.chat].transcript, vec!["之前"]);
        w.clock = Some(start + Duration::from_secs(secs));
        let clean = child_view(r, &["之前", Q]);
        w.observe(&clean, &rules);
        assert_eq!(w.queue().len(), expected);
        if expected != 0 {
            assert_eq!(resolve(&mut w, r, &clean["detached"][0]).len(), 1);
        }
        w.observe(&clean, &rules);
        assert!(w.queue().is_empty());
    }
}

#[test]
fn one_temporarily_missing_window_never_consumes_another_rooms_preview() {
    let rules = [rule("模拟独立窗甲"), rule("模拟独立窗乙")];
    let mut w = Scheduler::default();
    let mut view = child_view(&rules[0], &["甲起点"]);
    let mut other = child_view(&rules[1], &["乙起点"]);
    other["detached"][0]["window_id"] = json!(53);
    view["detached"]
        .as_array_mut()
        .unwrap()
        .push(other["detached"][0].clone());
    w.observe(&view, &rules);
    let mut one = child_view(&rules[0], &["甲起点", Q]);
    one["popup"] = json!(true);
    one["detached"][0]["desktop_read_only"] = json!(true);
    w.observe(&one, &rules);
    assert_eq!(w.windows[&rules[1].chat].transcript, vec!["乙起点"]);
    assert!(w.windows[&rules[1].chat].paused);
    assert_eq!(w.queue().len(), 1);
    let mut both = child_view(&rules[0], &["甲起点", Q]);
    let mut restored = child_view(&rules[1], &["乙起点", "恢复时的新问题"]);
    restored["detached"][0]["window_id"] = json!(53);
    both["detached"]
        .as_array_mut()
        .unwrap()
        .push(restored["detached"][0].clone());
    w.observe(&both, &rules);
    assert_eq!(w.queue().len(), 2);
    assert_eq!(
        resolve(&mut w, &rules[1], &both["detached"][1])[0].newest["parts"],
        json!(["恢复时的新问题"])
    );
    assert_eq!(
        resolve(&mut w, &rules[0], &both["detached"][0])[0].newest["parts"],
        json!([Q])
    );
}

#[test]
fn idle_detached_room_allows_recovery_but_pending_or_changed_rooms_still_stop_it() {
    let rules = [rule("独立核对甲"), rule("独立核对乙")];
    let mut main = child_view(&rules[0], &["甲原文"]);
    let mut b = child_view(&rules[1], &["乙原文"]);
    b["detached"][0]["window_id"] = json!(53);
    main["detached"]
        .as_array_mut()
        .unwrap()
        .push(b["detached"][0].clone());
    main["active"] = json!(rules[0].chat);
    main["sessions"] = json!([
        main["detached"][0]["sessions"][0],
        main["detached"][1]["sessions"][0]
    ]);
    main["messages"] = main["detached"][0]["messages"].clone();
    let mut scheduler = Scheduler::default();
    scheduler.observe(&main, &rules);
    let a = main["detached"][0].clone();
    assert!(!scheduler.needs_poll(&main, &rules));
    assert!(!scheduler.needs_poll(&a, &rules));
    let mut wrong = a.clone();
    wrong["window_id"] = json!(53);
    assert!(scheduler.needs_poll(&wrong, &rules));
    let mut changed = a.clone();
    changed["messages"][0]["text"] = json!("尚未读取");
    assert!(scheduler.needs_poll(&changed, &rules));
    let mut protected = a.clone();
    protected["desktop_read_only"] = json!(true);
    assert!(scheduler.needs_poll(&protected, &rules));
    let mut incoming = child_view(&rules[1], &["乙原文", Q]);
    incoming["detached"][0]["window_id"] = json!(53);
    main["detached"][1] = incoming["detached"][0].clone();
    scheduler.observe(&main, &rules);
    assert_eq!(scheduler.queue().len(), 1);
    assert!(scheduler.needs_poll(&a, &rules));
}
