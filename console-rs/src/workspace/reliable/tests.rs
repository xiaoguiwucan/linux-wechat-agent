use super::*;

fn sample() -> (Rule, Value, Turn, Value) {
    let rule = Rule {
        chat: "摄影练习".into(),
        self_name: "蒲草".into(),
        strategy: "persona".into(),
        mode: "auto".into(),
        policy: json!({"merge_enabled":true,"image_capture":true,"image_analyze":true,"quote_mode":"auto"}),
        ..Default::default()
    };
    let q = "@蒲草 帮我看看这是什么花？";
    let mut now = chrono::Local::now();
    if now.offset().local_minus_utc() == 0
        && std::env::var("TZ").is_ok_and(|s| s == "Asia/Shanghai")
    {
        now += chrono::Duration::hours(8);
    }
    let time = now.format("%H:%M").to_string();
    let old = json!({"active":rule.chat,"window_id":11,"verified":true,"group":true,"members":6,
        "editable":true,"draft":false,"focused":true,"popup":false,"searching":false,
        "messages":[{"text":"今天去拍花","kind":"text","sender":""},
            {"sender":"方方","text":q,"kind":"text","time":time}]});
    let mut newest = old["messages"][1].clone();
    newest["parts"] = json!([q]);
    newest["merge_wait_ms"] = json!(12000);
    let turn = Turn {
        anchor: 1,
        transcript: vec![old["messages"][0].clone(), newest.clone()],
        newest,
    };
    let mut live = old.clone();
    live["messages"][1]["sender"] = json!("");
    live["messages"]
        .as_array_mut()
        .unwrap()
        .push(json!({"sender":"方方","kind":"image","text":"[图片]","time":time}));
    (rule, old, turn, live)
}

#[test]
fn native_quote_has_direct_protection_and_distinct_evidence_even_with_identical_bodies() {
    let (rule, mut f, mut turn, _) = sample();
    turn.newest = json!({"sender":"乙","kind":"text","text":"为什么","quoted_target":"蒲草","quote_text":"第一句话"});
    f["messages"][1] = turn.newest.clone();
    assert!(direct(&rule, &turn.newest));
    let old = proof(&rule, &f, &turn);
    let first = revision(&f);
    turn.newest["quote_text"] = json!("第二句话");
    f["messages"][1] = turn.newest.clone();
    assert_ne!(proof(&rule, &f, &turn), old);
    assert_ne!(revision(&f), first);
    let output = annotated(f);
    assert!(output["messages"][1]["quote_text"].is_null());
    turn.newest["quoted_target"] = json!("甲");
    assert!(!direct(&rule, &turn.newest));
    turn.newest = json!({"kind":"text","sender":"乙","text":"引用 蒲草 的消息 : 第一句话"});
    assert!(!direct(&rule, &turn.newest));
}

#[test]
fn late_image_pairs_only_one_same_member_adjacent_upload_during_the_original_window() {
    let (rule, old, turn, live) = sample();
    assert!(wait_for_image(&rule, &old, &turn));
    let attached = paired(&rule, &old, &live, &turn).unwrap();
    assert!(!wait_for_image(&rule, &live, &attached));
    assert_eq!(attached.newest["image_context"]["sender"], "方方");
    assert_eq!(attached.newest["image_context"]["position"], "after");
    assert!(!text(&attached.newest["image_context"], "uid").is_empty());
    assert_eq!(proof(&rule, &old, &turn), proof(&rule, &live, &attached));
    for (path, value) in [
        ("/active", json!("隔壁群")),
        ("/members", json!(7)),
        ("/window_id", json!(5)),
        ("/messages/1/sender", json!("不相干的成员")),
        ("/messages/1/text", json!("别的问题")),
        ("/messages/2/sender", json!("小齐")),
        ("/messages/2/own", json!(true)),
        ("/messages/2/kind", json!("text")),
        ("/popup", json!(true)),
        ("/draft", json!(true)),
        ("/messages/2/time", json!("昨天")),
    ] {
        let mut changed = live.clone();
        let (base, field) = path.rsplit_once('/').unwrap();
        changed.pointer_mut(base).unwrap()[field] = value;
        assert!(paired(&rule, &old, &changed, &turn).is_none(), "{path}");
    }
    let mut more = live.clone();
    more["messages"]
        .as_array_mut()
        .unwrap()
        .push(live["messages"][2].clone());
    assert!(paired(&rule, &old, &more, &turn).is_none());
    let mut interrupted = live.clone();
    interrupted["messages"].as_array_mut().unwrap().insert(
        2,
        json!({"text":"我也有一张","kind":"text","sender":"小齐"}),
    );
    assert!(paired(&rule, &old, &interrupted, &turn).is_none());
}

#[test]
fn quote_preferences_never_bypass_speaker_safety_or_an_explicit_off_switch() {
    let (mut rule, old, mut turn, live) = sample();
    let d = json!({"self_mention":true});
    let tail = &old["messages"][1];
    assert!(quote_for_turn(&rule, &turn.newest, tail, &d)
        .unwrap()
        .is_none());
    rule.policy["quote_direct"] = json!(true);
    assert!(quote_for_turn(&rule, &turn.newest, tail, &d)
        .unwrap()
        .is_some());
    rule.policy["quote_direct"] = json!(false);
    turn.newest["image_context"] = json!({"uid":"image-id"});
    assert!(quote_for_turn(&rule, &turn.newest, tail, &d)
        .unwrap()
        .is_some());
    rule.policy["quote_image"] = json!(false);
    assert!(quote_for_turn(&rule, &turn.newest, tail, &d)
        .unwrap()
        .is_none());
    rule.policy["quote_mode"] = json!("off");
    rule.policy["quote_direct"] = json!(true);
    assert!(quote_for_turn(&rule, &turn.newest, tail, &d)
        .unwrap()
        .is_none());
    assert!(quote_for_turn(&rule, &turn.newest, &live["messages"][2], &d).is_err());
}

#[test]
fn joining_a_discussion_requires_the_original_native_quote() {
    let (mut rule, mut old, mut turn, _) = sample();
    let question = "群里谁玩过这个版本";
    turn.newest["text"] = json!(question);
    turn.newest["parts"] = json!([question]);
    old["messages"][1]["text"] = json!(question);
    let tail = &old["messages"][1];
    let d = json!({"topic_join":true,"lane":"active"});
    let quote = quote_for_turn(&rule, &turn.newest, tail, &d)
        .unwrap()
        .unwrap();
    assert_eq!(quote.sender, "方方");
    assert_eq!(quote.text, question);
    rule.policy["quote_mode"] = json!("off");
    assert!(quote_for_turn(&rule, &turn.newest, tail, &d).is_err());
}

#[test]
fn ordinary_at_never_waits_and_deadlines_include_time_spent_merging() {
    let (rule, old, mut turn, _) = sample();
    let now = Instant::now();
    assert!(image_budget(&rule, &turn, now) <= Duration::from_secs(18));
    assert_eq!(
        image_budget(&rule, &turn, now - Duration::from_secs(19)),
        Duration::ZERO
    );
    turn.newest["text"] = json!("@蒲草 最近好吗？");
    assert!(direct(&rule, &turn.newest));
    assert!(!wait_for_image(&rule, &old, &turn));
    assert!(transient(REVISION_CHANGED));
    for reason in [
        "重复操作或上次发送结果未确认，请先检查原群",
        "接话规则已变更，取消本次回复",
        crate::desktop::AMBIGUOUS_QUOTE,
    ] {
        assert!(!transient(reason));
    }
}

#[test]
fn the_first_poll_just_outside_the_merge_timer_can_already_have_the_image() {
    let (rule, _, mut turn, live) = sample();
    turn.newest["merge_wait_ms"] = json!(12020);
    assert!(at_cutoff(&live, &turn));
    assert!(wait_for_image(&rule, &live, &turn));
    assert!(!image_budget(&rule, &turn, Instant::now()).is_zero());
    let paired_turn = paired(&rule, &live, &live, &turn).unwrap();
    assert_eq!(paired_turn.newest["image_context"]["index"], 2);
    assert!(!wait_for_image(&rule, &live, &paired_turn));
    let mut mismatch = live.clone();
    mismatch["messages"][2]["sender"] = json!("其他人");
    assert!(paired(&rule, &mismatch, &mismatch, &turn).is_none());
    turn.newest["merge_wait_ms"] = json!(30001);
    assert_eq!(image_budget(&rule, &turn, Instant::now()), Duration::ZERO);
}

#[test]
fn delayed_unmentioned_photo_requires_an_unbroken_receipt_and_named_speaker() {
    let (mut r, _, mut turn, _) = sample();
    r.policy["followup_seconds"] = json!(180);
    let now = chrono::Utc::now().to_rfc3339();
    let recent = json!({"items":[{"chat":r.chat,"kind":"sent","time":now,"reply_to":5},
        {"chat":r.chat,"kind":"received","id":5,"sender":"方方","delivery":"confirmed"}]});
    turn.newest["text"] = json!("看看这个是啥");
    assert!(awaiting_attachment(&r, &turn, &recent));
    for (key, val) in [
        ("sender", json!("另一位")),
        ("delivery", json!("uncertain")),
        ("id", json!(4)),
        ("paired_image", json!("first")),
        ("visual_row_uid", json!(format!("rc_{}", "c".repeat(64)))),
        ("visual_anchor", json!("123456789abcdef0")),
        ("visual_thread", json!(true)),
    ] {
        let mut changed = recent.clone();
        changed["items"][1][key] = val;
        assert!(!awaiting_attachment(&r, &turn, &changed));
    }
    turn.newest["text"] = json!("明天几点出发？");
    assert!(!awaiting_attachment(&r, &turn, &recent));
    turn.newest["text"] = json!("看看这是啥");
    r.policy["continuity_guard"] = json!(false);
    assert!(!awaiting_attachment(&r, &turn, &recent));
}

#[test]
fn explicit_mention_about_an_existing_picture_does_not_wait_for_new_media() {
    let (rule, mut frame, mut turn, _) = sample();
    for (body, wait) in [
        ("@蒲草 上一张图片里写了什么？", false),
        ("@蒲草 刚才那张图里写的是哪几个字？", false),
        ("@蒲草 看看刚发的图片", false),
        ("@蒲草 帮我看看这张图", true),
    ] {
        frame["messages"][1]["text"] = json!(body);
        turn.newest["text"] = json!(body);
        turn.newest["parts"] = json!([body]);
        assert!(direct(&rule, &turn.newest));
        assert_eq!(wait_for_image(&rule, &frame, &turn), wait, "{body}");
    }
}
