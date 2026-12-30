use super::*;

fn rule(title: &str) -> Rule {
    Rule {
        chat: title.into(),
        self_name: "风".into(),
        mode: "auto".into(),
        ..Default::default()
    }
}

#[test]
fn native_clock_newlines_and_own_quote_are_handled_without_losing_at() {
    let mut feed = Feed::default();
    let room = rule("一群");
    feed.configure(std::slice::from_ref(&room));
    let t = Instant::now();
    let mut local = chrono::Local::now();
    if local.offset().local_minus_utc() == 0
        && std::env::var("TZ").is_ok_and(|tz| tz == "Asia/Shanghai")
    {
        local += chrono::Duration::hours(8);
    }
    let clock = local.format("%H:%M");
    let row = |body: &str| {
        json!({"kind":"atspi", "chat":"一群", "at":100,
        "preview":format!("{body}\n{clock}\n"),"previous":"旧消息\n昨天\n"})
    };
    for msg in [
        "那就周末吧",
        "那就周末吧\n引用 乙 的消息 : @风\u{2005}明天吗",
        "风: 那就周末吧\n引用 乙 的消息 : @风\u{2005}明天吗",
        "我: 那就周末吧",
    ] {
        feed.input(&row(msg), 100, t);
    }
    assert_eq!(feed.status("一群")["events"], 0);
    feed.input(&row("甲: @风\u{2005}"), 100, t);
    let hint = session_hint("甲: @风\u{2005}", "风").unwrap().0;
    assert!(feed.get(&room).unwrap().claim(&hint, t));
    let alt = format!("甲: @风\u{2005}\r\n  {clock}  \r\n");
    assert_eq!(preview(&alt).unwrap().0.body, "@风\u{2005}");
}

#[test]
fn muted_atspi_row_keeps_the_author_and_body_and_does_not_replay_status_changes() {
    let mut feed = Feed::default();
    let room = Rule {
        self_name: "演示助手".into(),
        ..rule("模拟项目组")
    };
    feed.configure(std::slice::from_ref(&room));
    let mut local = chrono::Local::now();
    if local.offset().local_minus_utc() == 0
        && std::env::var("TZ").is_ok_and(|tz| tz == "Asia/Shanghai")
    {
        local += chrono::Duration::hours(8);
    }
    let clock = local.format("%H:%M");
    let body = "@演示助手\u{2005}这是正文";
    let previous = format!("[13条] 乙: 上一条\n{clock}\n消息免打扰\n");
    let active = format!("[14条] 甲: {body}\n{clock}\n");
    let muted = format!("{active}消息免打扰\n");
    let at = Instant::now();
    let event = |old: &str, new: &str| json!({"kind":"atspi","chat":room.chat,"at":100,"previous":old,"preview":new});
    feed.input(&event(&active, &muted), 100, at);
    feed.input(&event(&muted, &active), 100, at);
    assert_eq!(feed.status(&room.chat)["events"], 0);
    feed.input(&event(&previous, &muted), 100, at);
    let hint = Hint {
        sender: "甲".into(),
        body: body.into(),
    };
    assert!(feed.get(&room).unwrap().claim(&hint, at));
    assert!(!feed.get(&room).unwrap().claim(&hint, at));
    assert_eq!(preview(&muted.replace('\n', "\r\n")).unwrap().0.body, body);
    for label in ["Mute Notifications", "Muted"] {
        assert_eq!(preview(&format!("{active}{label}\n")).unwrap().0.body, body);
    }
    assert_eq!(
        preview(&format!("甲: 消息免打扰\n{clock}\n消息免打扰\n"))
            .unwrap()
            .0
            .body,
        "消息免打扰"
    );
    assert!(preview("[14条] 甲: 旧消息\n昨天 09:45\n消息免打扰\n").is_none());
    assert!(preview("[14条] 甲: 缺少时钟\n消息免打扰\n").is_none());
}
fn notice(room: &str, body: &str) -> Value {
    json!({"kind":"notifications","chat":room,"preview":body,"at":100})
}
fn live(author: &str, msg: &str) -> Value {
    json!({"sender":author,"text":msg,"kind":"text"})
}

#[test]
fn only_an_unconsumed_direct_during_the_gap_can_outlive_the_normal_wakeup() {
    let mut rule = rule("恢复范围验证");
    rule.strategy = "persona".into();
    let t = Instant::now();
    let at = |s| t + Duration::from_secs(s);
    let h = Hint {
        sender: "甲".into(),
        body: "@风 在吗".into(),
    };
    let mut feed = Feed::default();
    feed.configure(std::slice::from_ref(&rule));
    feed.input(&notice(&rule.chat, "甲: @风 在吗"), 100, at(2));
    let room = feed.get(&rule).unwrap();
    assert!(!room.claim(&h, at(6)));
    assert!(!room.resume_direct(&rule, &h, at(3), at(16), false));
    assert!(!room.resume_direct(&rule, &h, at(0), at(27), false));
    rule.policy = json!({"image_late_seconds":10});
    assert!(!room.resume_direct(&rule, &h, at(0), at(16), true));
    assert!(!room.resume_direct(
        &rule,
        &Hint {
            sender: "乙".into(),
            ..h.clone()
        },
        at(0),
        at(16),
        false
    ));
    assert!(room.resume_direct(&rule, &h, at(0), at(16), false));
    assert!(!room.resume_direct(&rule, &h, at(0), at(16), false));
    assert_eq!(room.matched, 1);
    for body in ["普通消息", "@他人 你好"] {
        let hint = Hint {
            sender: "甲".into(),
            body: body.into(),
        };
        room.insert(hint.clone(), "atspi", 1, at(17));
        assert!(!room.resume_direct(&rule, &hint, at(16), at(23), false));
    }
    room.insert(h.clone(), "atspi", 1, at(30));
    room.insert(
        Hint {
            sender: "乙".into(),
            ..h.clone()
        },
        "notifications",
        1,
        at(31),
    );
    assert!(!room.resume_direct(
        &rule,
        &Hint {
            sender: "乙".into(),
            ..h
        },
        at(29),
        at(35),
        false
    ));
}

#[test]
fn exact_unique_sequence_only_and_one_shot_wakeup() {
    let mut feed = Feed::default();
    let a = rule("一群");
    let b = rule("二群");
    feed.configure(&[a.clone(), b.clone()]);
    let now = Instant::now();
    let first = json!({"kind":"atspi","chat":"一群","preview":"[1条] 甲: @风 你在吗","previous":"我: 上一条","at":100});
    feed.input(&first, 100, now);
    feed.input(&notice("一群", "甲: @风 你在吗"), 100, now);
    feed.input(&notice("一群", "乙: 好呀"), 100, now);
    let hint = session_hint("乙: 好呀", "").unwrap().0;
    assert!(!feed.get(&b).unwrap().claim(&hint, now));
    let room = feed.get(&a).unwrap();
    assert_eq!(room.events, 2);
    assert!(room.claim(&hint, now));
    assert!(!room.claim(&hint, now));
    let mut wrong = vec![live("", "@风 你在吗"), live("丙", "好呀")];
    room.bind(&mut wrong, now, 24);
    assert_eq!(wrong[0]["sender"], "");
    let mut good = vec![live("", "@风 你在吗"), live("乙", "好呀")];
    room.bind(&mut good, now, 24);
    assert_eq!(good[0]["sender"], "甲");
    assert_eq!(good[0]["message_source"], "notifications");
    assert_eq!(room.matched, 2);
    room.bind(&mut good, now, 24);
    assert_eq!(room.matched, 2);
    let status = feed.status("一群").to_string();
    assert!(!status.contains("你在吗") && !status.contains('乙'));
}

#[test]
fn reject_stale_self_private_disabled_and_badge_only_changes() {
    let mut feed = Feed::default();
    let a = rule("一群");
    let mut b = rule("二群");
    b.policy = json!({"independent_source":false});
    feed.configure(&[a.clone(), b.clone()]);
    let t = Instant::now();
    feed.input(&notice("一群", "甲: 旧"), 109, t);
    feed.input(&notice("一群", "风: 你好"), 100, t);
    feed.input(&notice("二群", "甲: 你好"), 100, t);
    feed.input(&notice("私聊", "甲: 你好"), 100, t);
    feed.input(&json!({"kind":"atspi","chat":"一群","preview":"[2条] 甲: 你好","previous":"[1条] 甲: 你好","at":100}),100,t);
    assert_eq!(feed.status("一群")["events"], 0);
    assert_eq!(feed.status("二群")["enabled"], false);
    feed.input(&notice("一群", "甲: 你好"), 100, t);
    let room = feed.get(&a).unwrap();
    assert!(room.pending(t + Duration::from_secs(4)).is_none());
    let mut rows = vec![live("甲", "你好")];
    room.bind(&mut rows, t + Duration::from_secs(25), 24);
    assert_eq!(room.matched, 0);
    feed.configure(&[]);
    assert!(feed.rooms.is_empty());
}

#[test]
fn equal_text_cannot_assign_a_speaker_or_cross_a_missing_message() {
    for pair in [("甲: 重复", "乙: 重复"), ("甲: 重复", "乙: 收到")] {
        let now = Instant::now();
        let mut feed = Feed::default();
        let rule = rule("群");
        feed.configure(std::slice::from_ref(&rule));
        feed.input(&notice("群", pair.0), 100, now);
        feed.input(&notice("群", pair.1), 100, now);
        let mut rows = vec![
            live("", "重复"),
            live("", "缺口"),
            live("乙", pair.1.split_once(": ").unwrap().1),
        ];
        feed.get(&rule).unwrap().bind(&mut rows, now, 24);
        assert_eq!(rows[0]["sender"], "");
        assert_eq!(rows[1]["sender"], "");
    }
}

#[test]
fn health_is_per_group_and_never_exposes_titles_or_digest() {
    let mut feed = Feed::default();
    feed.configure(&[rule("一群"), rule("二群")]);
    let now = Instant::now();
    feed.input(
        &json!({"kind":"health","at":100,"notifications":false,"available":[hash("一群")]}),
        100,
        now,
    );
    assert_eq!(feed.status("一群")["atspi"], true);
    assert_eq!(feed.status("二群")["connected"], false);
    assert!(!feed.status("一群").to_string().contains(&hash("一群")));
}

#[test]
fn two_mentions_in_one_poll_are_bound_to_independent_speakers() {
    let mut feed = Feed::default();
    let rule = Rule {
        strategy: "persona".into(),
        ..rule("群")
    };
    feed.configure(std::slice::from_ref(&rule));
    let now = Instant::now();
    let mut rows = vec![
        live("", "@风\u{2005}明天几点"),
        live("乙", "@风\u{2005}路上多久"),
    ];
    let second = session_hint("乙: @风\u{2005}路上多久", "风").unwrap().0;
    let mut batch = crate::burst::Batch::new(&rule, now);
    batch.observe(&rule, &second, true, &rows, 2, now);
    feed.input(&notice("群", "甲: @风\u{2005}明天几点"), 100, now);
    feed.input(&notice("群", "乙: @风\u{2005}路上多久"), 100, now);
    feed.get(&rule).unwrap().bind(&mut rows, now, 24);
    let turns = batch
        .resolve(&rows, &rule, now + Duration::from_secs(2), 2)
        .unwrap();
    assert_eq!(turns.len(), 2);
    assert_eq!(turns[0].newest["sender"], "甲");
    assert_eq!(turns[1].newest["sender"], "乙");
    assert_eq!(turns[0].newest["parts"], json!(["@风\u{2005}明天几点"]));
    assert_eq!(turns[1].newest["parts"], json!(["@风\u{2005}路上多久"]));
}

#[test]
fn late_accessibility_suffix_does_not_replay_two_consumed_desktop_rows() {
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let r = Rule {
        strategy: "persona".into(),
        self_name: "演示助手".into(),
        policy: json!({"feed_dedup_seconds":30}),
        ..rule("去重模拟")
    };
    // First poll received two separately named rows at 13.327 and 15.349.
    // Their accessibility events arrived after the desktop decision.
    for foreground in [true, false] {
        let mut room = Room::default();
        let mut first = vec![live("甲", "第一个问题"), live("乙", "第二个问题")];
        room.bind_new(&mut first, at(15349), &r, 2, true);
        for (sender, body, t) in [
            ("甲", "第一个问题", 15400),
            ("乙", "第二个问题", 15401),
            ("甲", "新问题", 24588),
        ] {
            room.insert(
                Hint {
                    sender: sender.into(),
                    body: body.into(),
                },
                "atspi",
                1,
                at(t),
            );
        }
        let mut next = vec![
            live("", "第一个问题"),
            live("", "第二个问题"),
            live("甲", "新问题"),
        ];
        room.bind_new(&mut next, at(29853), &r, 1, foreground);
        assert!(next[..2]
            .iter()
            .all(|row| row["sender"] == "" && row["message_source"].is_null()));
        assert_eq!(next[2]["message_source"], "atspi");
        assert_eq!(room.matched, 1);
        let mut batch = crate::burst::Batch::new(&r, at(24588));
        let h = Hint {
            sender: "甲".into(),
            body: "新问题".into(),
        };
        batch.observe(&r, &h, false, &next, 1, at(24588));
        let turns = batch.resolve(&next, &r, at(29853), 1).unwrap();
        assert_eq!(turns.len(), 1);
        assert_eq!(turns[0].newest["parts"], json!(["新问题"]));
    }
}

#[test]
fn muted_suffix_may_extend_after_the_consumed_position_only() {
    let rule = rule("模拟群");
    let now = Instant::now();
    let mut room = Room::default();
    let mut seen = vec![live("甲", "已收录")];
    room.bind_new(&mut seen, now, &rule, 1, true);
    for (name, body) in [("甲", "已收录"), ("乙", "新甲"), ("丙", "新乙")] {
        room.insert(
            Hint {
                sender: name.into(),
                body: body.into(),
            },
            "atspi",
            1,
            now,
        );
    }
    let mut rows = vec![live("", "已收录"), live("", "新甲"), live("丙", "新乙")];
    room.bind_new(&mut rows, now + Duration::from_secs(1), &rule, 1, false);
    assert_eq!(rows[0]["sender"], "");
    assert_eq!(rows[1]["sender"], "乙");
    assert_eq!(rows[2]["message_source"], "atspi");
    assert_eq!(room.matched, 2);
}
