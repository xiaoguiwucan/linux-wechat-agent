use super::*;

const Q: &str = "@演示助手\u{2005}这是啥？";
#[test]
fn single_new_image_waits_for_caption_and_binds_the_exact_original_once() {
    let start = Instant::now();
    for mode in ["observe", "auto"] {
        let mut r = rule("等候图片文字");
        r.policy["topic_mode"] = json!(mode);
        if mode == "auto" {
            r.policy["image_analyze"] = json!(true);
        }
        let rules = std::slice::from_ref(&r);
        let mut w = Scheduler::default();
        w.observe(&frame(&r.chat, "甲", &["先前文字"]), rules);
        w.clock = Some(start);
        let mut photo = frame(&r.chat, "乙", &["先前文字", "[图片]"]);
        photo["messages"][1]["image_candidate"] = json!(true);
        w.observe(&photo, rules);
        w.clock = Some(start + Duration::from_millis(3499));
        w.observe(&photo, rules);
        assert!(w.choose(rules, &BTreeMap::new()).is_none());
        let mut with_text = w.clone();
        let mut follow = frame(&r.chat, "乙", &["先前文字", "[图片]", Q]);
        follow["messages"][1]["image_candidate"] = json!(true);
        follow["messages"][1]["sender"] = json!("乙");
        with_text.observe(&follow, rules);
        let turns = resolve(&mut with_text, &r, &follow);
        assert_eq!(turns.len(), 1);
        assert_eq!(turns[0].newest["text"], Q);
        assert_eq!(turns[0].newest["image_context"]["position"], "before");
        assert!(turns[0].newest["standalone_image"].is_null());
        w.clock = Some(start + Duration::from_millis(3500));
        assert_eq!(w.choose(rules, &BTreeMap::new()), Some(0));
        let p = w.confirm(&photo, &r.chat).unwrap();
        let t = media::single_turn(&p, &r, &photo, w.now(), 1).unwrap();
        assert_eq!(t.newest["standalone_image"], true);
        assert_eq!(t.newest["kind"], "image");
        assert_eq!(t.newest["parts"], json!(["[图片]"]));
        assert_eq!(
            t.newest["image_context"]["uid"],
            crate::recovery::image_uid(&photo, 1).unwrap()
        );
        assert_eq!(t.newest["image_context"]["sender"], "乙");
        assert_eq!(t.newest["image_context"]["verified"], true);
        for (path, v) in [
            ("/messages/0/text", json!("先前文字变化")),
            ("/messages/1/sender", json!("其他人")),
            ("/messages/1/image_candidate", json!(false)),
            ("/window_id", json!(99)),
            ("/members", json!(999)),
        ] {
            let mut changed = photo.clone();
            *changed.pointer_mut(path).unwrap() = v;
            assert!(
                media::single_turn(&p, &r, &changed, w.now(), 1).is_none(),
                "{path}"
            );
        }
        for (key, v) in [
            ("topic_mode", json!("off")),
            ("topic_image_enabled", json!(false)),
            ("quote_mode", json!("off")),
            ("image_analyze", json!(false)),
        ] {
            let mut disabled = r.clone();
            disabled.policy[key] = v;
            assert!(
                media::single_turn(&p, &disabled, &photo, w.now(), 1).is_none(),
                "{key}"
            );
        }
        w.observe(&photo, rules);
        assert!(w.choose(rules, &BTreeMap::new()).is_none());
    }
}

#[test]
fn confirmed_folded_preview_resolves_as_one_share_and_never_as_a_mention() {
    let r = rule("折叠转发确定性");
    let rules = std::slice::from_ref(&r);
    let mut w = Scheduler::default();
    w.observe(&frame(&r.chat, "甲", &["旧消息"]), rules);
    let short = "示例文字复制...更多";
    let preview = "示例文字复制打开抖音，@演示助手\u{2005} 仅在分享中出现";
    let mut msg = frame(&r.chat, "乙", &["旧消息", short]);
    msg["sessions"][0]["preview"] = json!(format!("乙: {preview}"));
    msg["messages"][1]["share_kind"] = json!("folded");
    msg["messages"][1]["share_preview_hash"] = json!(crate::store::hash(preview));
    msg["messages"][1]["share_body"] = json!(preview);
    w.observe(&msg, rules);
    assert!(!w.chats[&r.chat].pending.as_ref().unwrap().batch.priority());
    let turns = resolve(&mut w, &r, &msg);
    assert_eq!(turns.len(), 1);
    assert_eq!(turns[0].newest["text"], short);
    assert_eq!(turns[0].newest["share_body"], preview);
    assert_eq!(turns[0].newest["sender"], "乙");
    assert!(turns[0].newest["self_mention"].is_null());
}
#[test]
fn adjacent_shares_never_absorb_ordinary_text_or_a_direct_question() {
    let r = rule("文字和卡片的分界");
    let rules = std::slice::from_ref(&r);
    let title = "[链接]向日葵什么时候开花";
    for body in ["春天到了", Q] {
        for first in [true, false] {
            let (a, b) = if first { (title, body) } else { (body, title) };
            let mut w = Scheduler::default();
            w.observe(&frame(&r.chat, "甲", &["上一条"]), rules);
            let mut start = frame(&r.chat, "乙", &["上一条", a]);
            let mut end = frame(&r.chat, "乙", &["上一条", a, b]);
            if first {
                start["messages"][1]["share_kind"] = json!("article");
                start["messages"][1]["share_preview_hash"] = json!(crate::store::hash(title));
            }
            let share = &mut end["messages"][if first { 1 } else { 2 }];
            share["share_kind"] = json!("article");
            if !first {
                share["share_preview_hash"] = json!(crate::store::hash(title));
            }
            w.observe(&start, rules);
            w.observe(&end, rules);
            let turns = resolve(&mut w, &r, &end);
            assert!(turns.iter().any(|t| t.newest["text"] == body
                && t.newest["share_kind"].is_null()
                && t.newest["parts"] == json!([body])));
            assert!(turns
                .iter()
                .all(|t| t.newest["parts"].as_array().unwrap().len() == 1));
        }
    }
}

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
fn recent_minutes_honor_midnight_and_explicit_day_labels() {
    for raw in [
        "昨天 23:59",
        "昨天 晚上11:59",
        "23:59",
        "00:00",
        "今天 凌晨12:00",
    ] {
        assert!(recent_minute(raw, 0), "{raw}");
    }
    for raw in [
        "",
        "前天 23:59",
        "昨天 00:00",
        "昨天 23:58",
        "今天 23:59",
        "00:01",
    ] {
        assert!(!recent_minute(raw, 0), "{raw}");
    }
    assert!(!recent_minute("昨天 23:59", 1));
    assert!(!recent_minute("昨天 09:20", 560));
    assert!(recent_minute("今天 09:19", 560));
    assert!(!recent_minute("09:18", 560));
}

fn set_clock_text(view: &mut Value, clock: &str) {
    view["sessions"][0]["time"] = json!(clock);
    for row in view["messages"].as_array_mut().unwrap() {
        row["time"] = json!(clock);
    }
}

#[test]
fn redrawing_an_old_or_undated_mention_cannot_wake_a_room_even_after_a_popup() {
    for popup in [false, true] {
        for clock in ["昨天 08:15", ""] {
            let r = rule("演练时间缺失");
            let rules = std::slice::from_ref(&r);
            let mut w = Scheduler::default();
            let first = child_view(&r, &["起点"]);
            let mut replay = child_view(&r, &["起点", Q]);
            set_clock_text(&mut replay["detached"][0], clock);
            let mut initial = Scheduler::default();
            initial.observe(&replay, rules);
            assert!(initial.queue().is_empty());
            w.observe(&first, rules);
            if popup {
                let mut blocked = first.clone();
                blocked["detached"][0]["popup"] = json!(true);
                w.observe(&blocked, rules);
            }
            for _ in 0..3 {
                w.observe(&replay, rules);
                assert!(w.queue().is_empty(), "{popup} {clock}");
                assert!(w.choose(rules, &BTreeMap::new()).is_none());
            }
            let fresh = child_view(&r, &["起点", Q, "@演示助手 还有多久"]);
            w.observe(&fresh, rules);
            let turns = resolve(&mut w, &r, &fresh["detached"][0]);
            assert_eq!(turns.len(), 1);
            assert_eq!(turns[0].newest["parts"], json!(["@演示助手 还有多久"]));
            assert_eq!(turns[0].newest["self_mention"], r.self_name);
        }
    }
}

#[test]
fn incomplete_clock_waits_for_the_same_live_preview_or_an_exact_event_once() {
    for case in ["先通知", "迟通知", "迟时间", "通知不符", "过期时间"] {
        let mut r = rule(&format!("演练补时{case}"));
        r.policy["independent_source"] = json!(true);
        let rules = std::slice::from_ref(&r);
        let start = Instant::now();
        let mut w = Scheduler::default();
        w.observe(&child_view(&r, &["起点"]), rules);
        w.clock = Some(start);
        let fresh = child_view(&r, &["起点", Q]);
        let mut waiting = fresh.clone();
        set_clock_text(&mut waiting["detached"][0], "");
        if case == "先通知" {
            crate::feed::test_notification(&r, &format!("测试甲: {Q}"), Instant::now());
        }
        w.observe(&waiting, rules);
        if case != "先通知" {
            assert!(w.queue().is_empty());
        }
        w.clock = Some(start + Duration::from_millis(if case == "过期时间" { 3500 } else { 300 }));
        match case {
            "迟时间" | "过期时间" => waiting = fresh,
            "迟通知" => {
                crate::feed::test_notification(&r, &format!("测试甲: {Q}"), Instant::now())
            }
            "通知不符" => {
                crate::feed::test_notification(&r, &format!("测试乙: {Q}"), Instant::now())
            }
            _ => {}
        }
        w.observe(&waiting, rules);
        if matches!(case, "通知不符" | "过期时间") {
            assert!(w.queue().is_empty(), "{case}");
            continue;
        }
        assert_eq!(w.queue().len(), 1, "{case}");
        let turns = resolve(&mut w, &r, &waiting["detached"][0]);
        assert_eq!(turns.len(), 1);
        assert_eq!(turns[0].newest["parts"], json!([Q]));
        assert_eq!(turns[0].newest["self_mention"], r.self_name);
        w.observe(&waiting, rules);
        assert!(w.queue().is_empty());
    }
}

#[test]
fn a_stale_mention_cannot_block_a_live_quote_in_another_detached_room() {
    let rules = [rule("演练过期甲群"), rule("演练新引用乙群")];
    let mut w = Scheduler::default();
    w.observe(&during_send(&rules, &["起点"], &["起点"]), &rules);
    let mut frame = during_send(&rules, &["起点", Q], &["起点", "怎么判断的"]);
    set_clock_text(&mut frame["detached"][0], "昨天 08:15");
    let quote = &mut frame["detached"][1]["messages"][1];
    quote["quoted_target"] = json!(rules[1].self_name);
    quote["quote_text"] = json!("上一句答复");
    w.observe(&frame, &rules);
    assert_eq!(w.queue().len(), 1);
    assert!(w.chats[&rules[0].chat].pending.is_none());
    let turns = resolve(&mut w, &rules[1], &frame["detached"][1]);
    assert_eq!(turns.len(), 1);
    assert_eq!(turns[0].newest["direct_quote"], true);
    assert_eq!(turns[0].newest["parts"], json!(["怎么判断的"]));
    w.observe(&frame, &rules);
    assert!(w.queue().is_empty());
}

#[test]
fn background_badges_and_reordering_do_not_authorize_an_undated_mention() {
    for case in [
        "旧未读",
        "无时间未读",
        "升到首行",
        "切换后过期",
        "时间倒退",
        "通知补到",
    ] {
        let mut r = rule(&format!("侧栏演练{case}"));
        r.policy["independent_source"] = json!(true);
        let rules = std::slice::from_ref(&r);
        let mut w = Scheduler::default();
        let mut sidebar = frame("其他群", "甲", &["正文"]);
        sidebar["sessions"].as_array_mut().unwrap().push(json!(
            {"name": r.chat, "preview":"测试乙: 前文", "unread":0}
        ));
        w.observe(&sidebar, rules);
        let recent = sidebar["sessions"][0]["time"].clone();
        let row = &mut sidebar["sessions"][1];
        row["time"] = match case {
            "旧未读" => json!("昨天 09:00"),
            "时间倒退" => recent,
            _ => json!(""),
        };
        let badge = if case == "通知补到" {
            ""
        } else {
            "[1条] "
        };
        row["preview"] = json!(format!("{badge}测试乙: {Q}"));
        row["unread"] = json!(usize::from(!badge.is_empty()));
        if matches!(case, "升到首行" | "切换后过期") {
            sidebar["sessions"].as_array_mut().unwrap().swap(0, 1);
        }
        w.observe(&sidebar, rules);
        let mut selected = frame(&r.chat, "测试乙", &["前文", Q]);
        set_clock_text(
            &mut selected,
            if matches!(case, "切换后过期" | "时间倒退") {
                "昨天 09:00"
            } else {
                ""
            },
        );
        match case {
            "通知补到" => {
                assert!(w.queue().is_empty());
                crate::feed::test_notification(&r, &format!("测试乙: {Q}"), Instant::now());
                w.observe(&sidebar, rules);
                let turns = resolve(&mut w, &r, &selected);
                assert_eq!(turns.len(), 1);
                assert_eq!(turns[0].newest["self_mention"], r.self_name);
            }
            "升到首行" | "切换后过期" | "时间倒退" => {
                assert_eq!(
                    w.chats[&r.chat].pending.as_ref().unwrap().needs_clock,
                    case != "时间倒退"
                );
                assert!(w.confirm(&selected, &r.chat).is_none());
            }
            _ => assert!(w.queue().is_empty(), "{case}"),
        }
    }
}

#[test]
fn attestation_delta_requires_a_live_unchanged_room_and_never_scans_the_first_page() {
    let r = rule("实时增量核验群");
    let other = rule("另一独立窗口");
    let rules = std::slice::from_ref(&r);
    for detached in [true, false] {
        let mut w = Scheduler::default();
        let make = |words: &[&str]| {
            if detached {
                child_view(&r, words)
            } else {
                frame(&r.chat, "乙", words)
            }
        };
        let old = make(&["起点"]);
        let fresh = make(&["起点", Q, "路过"]);
        let single = if detached {
            &fresh["detached"][0]
        } else {
            &fresh
        };
        assert_eq!(w.new_rows(single, &r), 0);
        w.observe(&old, rules);
        assert_eq!(w.new_rows(single, &r), 2);
        assert_eq!(w.new_rows(single, &r), 2);
        assert_eq!(w.new_rows(single, &other), 0);
        for (ptr, value) in [
            ("/members", json!(9)),
            ("/window_id", json!(75)),
            ("/popup", json!(true)),
            ("/draft", json!(true)),
            ("/sessions/0/time", json!("昨天 17:26")),
            ("/messages/2/time", json!("昨天 17:26")),
            ("/messages/0/text", json!("不相交的历史")),
        ] {
            let mut bad = single.clone();
            *bad.pointer_mut(ptr).unwrap() = value;
            assert_eq!(w.new_rows(&bad, &r), 0, "{ptr}");
        }
        for (key, value) in [
            ("signed_out", json!(true)),
            ("desktop_read_only", json!(true)),
            ("logged_in", json!(false)),
        ] {
            let mut bad = single.clone();
            bad[key] = value;
            assert_eq!(w.new_rows(&bad, &r), 0, "{key}");
        }
        let mut bad = single.clone();
        bad["sessions"][0]["duplicate"] = json!(true);
        assert_eq!(w.new_rows(&bad, &r), 0);
        w.observe(&fresh, rules);
        assert_eq!(w.new_rows(single, &r), 0);
    }
}

#[test]
fn displaced_native_mention_keeps_its_own_speaker_and_anchor_despite_a_foreign_quote() {
    let question = "@演示8号\u{2005}新版本做好了吗";
    for merge in [false, true] {
        let mut r = rule("多人插话核验群");
        r.self_name = "演示8号".into();
        r.policy["merge_enabled"] = json!(merge);
        let rules = std::slice::from_ref(&r);
        for kind in ["named", "unknown", "quoted", "own"] {
            let mut w = Scheduler::default();
            w.observe(&child_view(&r, &["没事"]), rules);
            let mut f = child_view(&r, &["没事", question, "好的测试丙", "又开始做项目了？"]);
            let room = &mut f["detached"][0];
            room["verified_authors"] = json!({"1":"测试乙","2":"测试乙"});
            room["messages"][2]["quoted_target"] = json!("测试丙");
            room["messages"][2]["quote_text"] = json!("第三方旧消息");
            match kind {
                "unknown" => {
                    room["messages"][3]["sender"] = json!("");
                    room["sessions"][0]["preview"] = json!("");
                }
                "quoted" => room["messages"][3]["quoted_target"] = json!("测试丙"),
                "own" => room["messages"][3]["own"] = json!(true),
                _ => {}
            }
            w.observe(&f, rules);
            assert_eq!(w.choose(rules, &BTreeMap::new()), Some(0), "{merge} {kind}");
            let turns = resolve(&mut w, &r, &f["detached"][0]);
            assert_eq!(
                turns.len(),
                if kind == "named" { 2 } else { 1 },
                "{merge} {kind}"
            );
            let direct = &turns[0];
            assert_eq!(direct.anchor, 1);
            assert_eq!(direct.newest["sender"], "测试乙");
            assert_eq!(direct.newest["self_mention"], "演示8号");
            assert_eq!(direct.newest["parts"], json!([question]));
            assert_eq!(direct.newest["interleaved_batch"], true);
            assert_eq!(direct.transcript.len(), 2);
            assert!(direct.newest["quote_text"].is_null());
            assert_eq!(f["detached"][0]["messages"][1]["sender"], "");
            w.observe(&f, rules);
            assert!(w.queue().is_empty(), "{merge} {kind}");
        }
    }
}

#[test]
fn displaced_mentions_are_not_recovered_from_old_rows_or_from_a_guessed_sender() {
    let r = rule("非尾行证据门槛群");
    let rules = std::slice::from_ref(&r);
    for kind in ["first", "old", "missing", "wrong", "own", "conflict"] {
        let mut w = Scheduler::default();
        let mut f = frame(&r.chat, "甲", &["起点", Q, "路过"]);
        f["messages"][2]["sender"] = json!("");
        f["sessions"][0]["preview"] = json!("");
        f["verified_authors"] = json!({"1":"乙"});
        if kind != "first" {
            w.observe(
                &frame(
                    &r.chat,
                    "甲",
                    if kind == "old" {
                        &["起点", Q]
                    } else {
                        &["起点"]
                    },
                ),
                rules,
            );
        }
        match kind {
            "missing" => f["verified_authors"] = json!({}),
            "wrong" => f["messages"][1]["text"] = json!("@小明 不是叫你"),
            "own" => f["messages"][1]["own"] = json!(true),
            "conflict" => f["messages"][1]["sender"] = json!("丙"),
            _ => {}
        }
        w.observe(&f, rules);
        assert!(w.queue().is_empty(), "{kind}");
    }
}

#[test]
fn two_verified_non_tail_mentions_survive_a_busy_lane_with_no_cross_room_or_quote_leak() {
    let rules = [rule("插话排队甲群"), rule("插话排队乙群")];
    let q1 = "@演示助手\u{2005}项目完成了吗";
    let q2 = "@演示助手\u{2005}晚上几点开会";
    for conflict in [false, true] {
        let mut w = Scheduler::default();
        w.observe(&during_send(&rules, &["开始"], &["开始"]), &rules);
        let sample = ["开始", q1, "别的事", q2, "甲的插话"];
        let mut live = during_send(&rules, &sample, &sample);
        live["detached"][0]["verified_authors"] = json!({"1":"测试乙","3":"测试丙"});
        w.observe(&live, &rules);
        assert!(w
            .choose(&rules, &BTreeMap::from([(rules[0].chat.clone(), false)]))
            .is_none());
        let mut more = during_send(
            &rules,
            &["开始", q1, "别的事", q2, "甲的插话", "匿名尾行"],
            &sample,
        );
        more["detached"][0]["messages"][5]["sender"] = json!("");
        if conflict {
            more["detached"][0]["verified_authors"] = json!({"1":"其他成员"});
        }
        w.observe(&more, &rules);
        assert_eq!(w.choose(&rules, &BTreeMap::new()), Some(0));
        let turns = resolve(&mut w, &rules[0], &more["detached"][0]);
        let direct = turns
            .iter()
            .filter(|t| t.newest["self_mention"].is_string())
            .collect::<Vec<_>>();
        assert_eq!(direct.len(), if conflict { 1 } else { 2 });
        if !conflict {
            assert_eq!(direct[0].anchor, 1);
            assert_eq!(direct[0].newest["sender"], "测试乙");
            assert_eq!(direct[0].newest["parts"], json!([q1]));
        }
        let last = direct.last().unwrap();
        assert_eq!(last.anchor, 3);
        assert_eq!(last.newest["sender"], "测试丙");
        assert_eq!(last.newest["parts"], json!([q2]));
        let other = resolve(&mut w, &rules[1], &more["detached"][1]);
        assert!(other.iter().all(|t| t.newest["self_mention"].is_null()));
        w.observe(&more, &rules);
        assert!(w.queue().is_empty());
    }
}
#[test]
fn interrupted_window_recovers_only_a_fresh_attested_suffix_at_27_seconds() {
    for scenario in ["popup", "readonly", "unread", "expired", "foreign", "first"] {
        let r = rule("中断后核验测试群");
        let rules = std::slice::from_ref(&r);
        let mut w = Scheduler::default();
        let start = Instant::now();
        let old = child_view(&r, &["起点"]);
        let mut restored = child_view(&r, &["起点", Q, "别人的引用", "新话题"]);
        restored["detached"][0]["messages"][2]["quoted_target"] = json!("其他人");
        let mut blocked = restored.clone();
        blocked["detached"][0]["popup"] = json!(true);
        if scenario != "first" {
            w.observe(&old, rules);
        }
        w.clock = Some(start + Duration::from_secs(1));
        w.observe(&blocked, rules);
        assert_eq!(w.new_rows(&blocked["detached"][0], &r), 0);
        w.clock = Some(start + Duration::from_secs(15));
        if scenario == "readonly" {
            let mut held = restored.clone();
            held["detached"][0]["desktop_read_only"] = json!(true);
            w.observe(&held, rules);
            assert_eq!(w.new_rows(&held["detached"][0], &r), 0);
        } else if scenario == "unread" {
            let mut partial = child_view(&r, &["起点", Q]);
            partial["detached"][0]["messages"][1]["sender"] = json!("");
            partial["detached"][0]["messages"][1]["time"] = json!("");
            w.observe(&partial, rules);
        }
        if scenario == "foreign" {
            restored["detached"][0]["window_id"] = json!(999);
        }
        w.clock = Some(start + Duration::from_secs(if scenario == "expired" { 61 } else { 27 }));
        let recover = matches!(scenario, "popup" | "readonly" | "unread");
        assert_eq!(
            w.new_rows(&restored["detached"][0], &r),
            if recover { 3 } else { 0 },
            "{scenario}"
        );
        if recover {
            restored["detached"][0]["verified_authors"] = json!({"1":"测试乙"});
        }
        w.observe(&restored, rules);
        if recover {
            assert_eq!(w.choose(rules, &BTreeMap::new()), Some(0), "{scenario}");
            let turns = resolve(&mut w, &r, &restored["detached"][0]);
            assert_eq!(turns[0].newest["parts"], json!([Q]));
            assert_eq!(turns[0].newest["sender"], "测试乙");
            assert_eq!(turns[0].anchor, 1);
        }
        w.observe(&restored, rules);
        assert!(w.queue().is_empty(), "{scenario}");
    }
}

#[test]
fn direct_native_quote_is_a_single_request_even_with_an_explicit_at() {
    for question in ["具体几点？", "@演示助手\u{2005}具体几点？"] {
        for displaced in [false, true] {
            let r = rule("原生引用独立核验");
            let rules = std::slice::from_ref(&r);
            let mut w = Scheduler::default();
            w.observe(&frame(&r.chat, "甲", &["起点"]), rules);
            let mut f = if displaced {
                frame(&r.chat, "甲", &["起点", question, "外人的事", "路过"])
            } else {
                frame(&r.chat, "乙", &["起点", question])
            };
            f["messages"][1]["quoted_target"] = json!("演示助手");
            f["messages"][1]["quote_text"] = json!("明天上班\n会议照常");
            if displaced {
                f["verified_authors"] = json!({"1":"乙"});
                f["messages"][2]["quoted_target"] = json!("丙");
                f["messages"][2]["quote_text"] = json!("第三方的事");
            }
            w.observe(&f, rules);
            assert!(w.chats[&r.chat].pending.as_ref().unwrap().batch.priority());
            let turns = resolve(&mut w, &r, &f);
            let direct = turns
                .iter()
                .filter(|t| t.newest["self_mention"] == "演示助手")
                .collect::<Vec<_>>();
            assert_eq!(direct.len(), 1);
            let t = direct[0];
            assert_eq!(t.anchor, 1);
            assert_eq!(t.newest["sender"], "乙");
            assert_eq!(t.newest["direct_quote"], true);
            assert_eq!(t.newest["text"], question);
            assert_eq!(t.newest["parts"], json!([question]));
            assert_eq!(t.newest["quote_text"], "明天上班\n会议照常");
            w.observe(&f, rules);
            assert!(w.queue().is_empty());
        }
    }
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

// Exercise the write-lease sampling path in the same order as capture().
// Both rooms deliberately show identical text, so a cross-window lookup
// by body or nickname would incorrectly produce a second task.
fn during_send(rules: &[Rule; 2], a: &[&str], b: &[&str]) -> Value {
    let mut view = child_view(&rules[0], a);
    let mut other = child_view(&rules[1], b)["detached"][0].clone();
    other["window_id"] = json!(53);
    view["detached"].as_array_mut().unwrap().push(other);
    view
}

#[test]
fn send_samples_supply_the_missing_author_in_one_window_exactly_once() {
    let rules = [rule("投递采样甲群"), rule("投递采样乙群")];
    let mut w = Scheduler::default();
    let base = ["起点"];
    let text = ["起点", Q];
    let pair = ["起点", Q, "[图片]"];
    w.observe(&during_send(&rules, &base, &base), &rules);
    let middle = during_send(&rules, &text, &base)["detached"][0].clone();
    let end = during_send(&rules, &pair, &pair);
    assert_eq!(end["detached"][0]["messages"][1]["sender"], "");
    w.accept_samples(vec![middle.clone(), middle.clone(), middle.clone()]);
    assert!(w.queue().is_empty());
    assert_eq!(w.windows[&rules[0].chat].transcript, base);
    w.merge_witnesses(&end, &rules);
    w.observe(&end, &rules);
    assert_eq!(w.queue().len(), 1);
    assert!(w.chats[&rules[1].chat].pending.is_none());
    // The photo gets one capture poll before text can be dispatched.
    assert!(w.choose(&rules, &BTreeMap::new()).is_none());
    w.observe(&end, &rules);
    w.clock = Some(Instant::now() + Duration::from_secs(13));
    assert_eq!(w.choose(&rules, &BTreeMap::new()), Some(0));
    let turns = resolve(&mut w, &rules[0], &end["detached"][0]);
    assert_eq!(turns.len(), 1);
    assert_eq!(turns[0].newest["sender"], "测试甲");
    assert_eq!(turns[0].newest["parts"], json!([Q]));
    assert_eq!(turns[0].newest["image_context"]["index"], 2);
    assert_eq!(turns[0].newest["image_context"]["position"], "after");
    assert_eq!(turns[0].anchor, 1);
    // Re-delivery of the same samples, plus a redraw of the confirmed
    // screen, must not enqueue the already consumed question.
    for _ in 0..2 {
        w.accept_samples(vec![middle.clone(), end["detached"][0].clone()]);
        w.merge_witnesses(&end, &rules);
        w.observe(&end, &rules);
        assert!(w.queue().is_empty());
        assert!(w.choose(&rules, &BTreeMap::new()).is_none());
    }
}

#[test]
fn send_samples_reject_stale_foreign_or_unconfirmed_text_before_a_photo() {
    let rules = [rule("边界采样甲群"), rule("边界采样乙群")];
    let base = ["起点"];
    let text = ["起点", Q];
    let pair = ["起点", Q, "[图片]"];
    for case in [
        "另一群",
        "过期",
        "换窗口",
        "换登录",
        "成员变化",
        "无作者",
        "输入草稿",
        "正文变化",
        "本人回显",
        "引用对象变化",
        "引用正文变化",
        "仅见预览",
        "重复正文",
    ] {
        let mut w = Scheduler::default();
        w.observe(&during_send(&rules, &base, &base), &rules);
        let observed = during_send(&rules, &text, &text);
        let mut middle = observed["detached"][0].clone();
        let mut end = during_send(&rules, &pair, &base);
        match case {
            "另一群" => middle = observed["detached"][1].clone(),
            "换窗口" => middle["window_id"] = json!(71),
            "换登录" => end["window_id"] = json!(72),
            "成员变化" => middle["members"] = json!(9),
            "无作者" => middle["messages"][1]["sender"] = json!(""),
            "输入草稿" => middle["draft"] = json!(true),
            "正文变化" => end["detached"][0]["messages"][1]["text"] = json!("其他文字"),
            "本人回显" => end["detached"][0]["messages"][1]["own"] = json!(true),
            "引用对象变化" => {
                end["detached"][0]["messages"][1]["quoted_target"] = json!("群友")
            }
            "引用正文变化" => {
                end["detached"][0]["messages"][1]["quote_text"] = json!("别的消息")
            }
            "仅见预览" => end = during_send(&rules, &base, &base),
            "重复正文" => end = during_send(&rules, &["起点", Q, Q, "[图片]"], &base),
            "过期" => {}
            _ => unreachable!(),
        }
        w.accept_samples(vec![middle]);
        if case == "过期" {
            w.clock = Some(Instant::now() + Duration::from_secs(16));
        }
        w.merge_witnesses(&end, &rules);
        w.observe(&end, &rules);
        assert!(w.queue().is_empty(), "{case}");
        assert!(w.choose(&rules, &BTreeMap::new()).is_none(), "{case}");
    }
}

#[test]
fn send_samples_preserve_order_across_text_burst_and_do_not_claim_another_users_photo() {
    let r = rule("采样图文分流");
    let rules = std::slice::from_ref(&r);
    let mut w = Scheduler::default();
    w.observe(&child_view(&r, &["起点"]), rules);
    let first = child_view(&r, &["起点", Q])["detached"][0].clone();
    let second = child_view(&r, &["起点", Q, "看右上角"])["detached"][0].clone();
    let mut end = child_view(&r, &["起点", Q, "看右上角", "[图片]"]);
    end["detached"][0]["messages"][3]["sender"] = json!("另一位");
    end["detached"][0]["sessions"][0]["preview"] = json!("另一位: [图片]");
    w.accept_samples(vec![first, second.clone(), second]);
    w.merge_witnesses(&end, rules);
    w.observe(&end, rules);
    let turns = resolve(&mut w, &r, &end["detached"][0]);
    assert_eq!(turns.len(), 1);
    assert_eq!(turns[0].newest["sender"], "测试甲");
    assert_eq!(turns[0].newest["parts"], json!([Q, "看右上角"]));
    assert_eq!(turns[0].newest["image_context"], json!({"blocked":true}));
    assert!(w.queue().is_empty());
}

#[test]
fn send_samples_cannot_override_a_later_native_author_attestation() {
    let r = rule("投递采样作者冲突");
    let rules = std::slice::from_ref(&r);
    let mut w = Scheduler::default();
    w.observe(&child_view(&r, &["起点"]), rules);
    let middle = child_view(&r, &["起点", Q])["detached"][0].clone();
    assert_eq!(middle["messages"][1]["sender"], "测试甲");
    let mut end = child_view(&r, &["起点", Q, "[图片]"]);
    end["detached"][0]["verified_authors"] = json!({"1":"测试乙"});
    w.accept_samples(vec![middle]);
    w.merge_witnesses(&end, rules);
    w.observe(&end, rules);
    // It is also safe to decline an ambiguous question. An intermediate
    // sidebar preview must never supersede the native author evidence.
    if !w.queue().is_empty() {
        let turns = resolve(&mut w, &r, &end["detached"][0]);
        assert_eq!(turns[0].newest["sender"], "测试乙");
        assert_eq!(turns[0].newest["image_context"]["blocked"], true);
    }
}

#[test]
fn send_samples_do_not_assign_an_unnamed_picture_to_the_following_question() {
    let r = rule("投递采样先图后文");
    let rules = std::slice::from_ref(&r);
    for use_middle in [true, false] {
        let mut w = Scheduler::default();
        w.observe(&child_view(&r, &["起点"]), rules);
        if use_middle {
            let mut middle = child_view(&r, &["起点", "[图片]"])["detached"][0].clone();
            middle["messages"][1]["image_candidate"] = json!(true);
            w.accept_samples(vec![middle.clone(), middle]);
        }
        let mut live = child_view(&r, &["起点", "[图片]", "看这是啥"]);
        live["detached"][0]["messages"][1]["image_candidate"] = json!(true);
        w.merge_witnesses(&live, rules);
        w.observe(&live, rules);
        assert!(w.take_photos(&r).is_none(), "单图留给接话任务，不重复补采");
        let turns = resolve(&mut w, &r, &live["detached"][0]);
        assert_eq!(turns.len(), 1);
        assert_eq!(turns[0].newest["sender"], "测试甲");
        assert_eq!(turns[0].newest["parts"], json!(["看这是啥"]));
        let ctx = &turns[0].newest["image_context"];
        assert_eq!(ctx["position"], "before");
        assert_eq!(ctx["recover_index"], 1);
        assert_eq!(ctx["blocked"], true);
        assert!(ctx["uid"].is_null());
        w.observe(&live, rules);
        assert!(w.queue().is_empty());
        assert!(w.take_photos(&r).is_none());
    }
}

#[test]
fn send_samples_multi_photo_delta_is_scoped_and_consumed_once() {
    let rules = [rule("采样多图甲"), rule("采样多图乙")];
    let mut w = Scheduler::default();
    let base = ["[图片]", "起点"];
    w.observe(&during_send(&rules, &base, &base), &rules);
    let mut live = during_send(
        &rules,
        &["[图片]", "起点", "[图片]", "[图片]", "看这是啥"],
        &base,
    );
    for i in [0, 2, 3] {
        live["detached"][0]["messages"][i]["image_candidate"] = json!(true);
    }
    w.merge_witnesses(&live, &rules);
    w.observe(&live, &rules);
    let (proof, indices) = w.take_photos(&rules[0]).unwrap();
    assert_eq!(indices, [2, 3]);
    assert_eq!(proof["window_id"], 52);
    assert_eq!(proof["active"], rules[0].chat);
    assert!(w.take_photos(&rules[1]).is_none());
    let turns = resolve(&mut w, &rules[0], &live["detached"][0]);
    assert_eq!(turns[0].newest["image_context"], json!({"blocked":true}));
    w.observe(&live, &rules);
    assert!(w.take_photos(&rules[0]).is_none());
    assert!(w.queue().is_empty());
}

#[test]
fn transient_tree_loss_recovers_only_a_new_proven_mention_once_with_or_without_a_photo() {
    for (case, delay, picture) in [
        ("仅文字", 18, false),
        ("通知补时", 18, false),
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
        let mut view = if picture {
            child_view(&r, &["旧内容", Q, "[图片]"])
        } else {
            child_view(&r, &["旧内容", Q])
        };
        if case == "通知补时" {
            set_clock_text(&mut view["detached"][0], "");
        }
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

// Relative timings from the field report. All text and identities are fixtures.
// Normal polling sees both the outgoing echo and a photo-only frame. Qt may
// then remove the photo author's name when the question becomes the tail.
fn delayed_photo_turn(
    author: &str,
    hide_author: bool,
    body: &str,
    gap_ms: u64,
    limit: u64,
) -> (Rule, Turn) {
    let mut r = rule("先图后问间隔演练");
    r.policy["image_analyze"] = json!(true);
    r.policy["image_casual"] = json!(true);
    r.policy["image_late_seconds"] = json!(limit);
    assert_eq!(r.policy["image_merge_ms"], 3500);
    let rules = std::slice::from_ref(&r);
    let mut w = Scheduler::default();
    let start = Instant::now();
    let before = ["@演示助手 在吗", "刚忙完"];
    let mut echo = child_view(&r, &before);
    echo["detached"][0]["messages"][1]["sender"] = json!("我");
    echo["detached"][0]["messages"][1]["own"] = json!(true);
    echo["detached"][0]["sessions"][0]["preview"] = json!("我: 刚忙完");
    w.clock = Some(start);
    w.observe(&echo, rules);
    w.confirmed_echo(&r.chat);

    let mut picture = child_view(&r, &[before[0], before[1], "[图片]"]);
    let pane = &mut picture["detached"][0];
    pane["messages"][1]["own"] = json!(true);
    pane["messages"][2]["sender"] = json!(author);
    pane["messages"][2]["image_candidate"] = json!(true);
    pane["sessions"][0]["preview"] = json!(format!("{author}: [图片]"));
    let at = start + Duration::from_millis(2836);
    w.clock = Some(at);
    w.observe(&picture, rules);
    // Redraw just before the question. This must not renew the attachment.
    w.clock = Some(at + Duration::from_millis(gap_ms - 100));
    w.observe(&picture, rules);
    assert!(w.queue().is_empty());

    let mut live = child_view(&r, &[before[0], before[1], "[图片]", body]);
    live["detached"][0]["messages"][1]["own"] = json!(true);
    live["detached"][0]["messages"][2]["image_candidate"] = json!(true);
    if !hide_author {
        live["detached"][0]["messages"][2]["sender"] = json!(author);
    }
    w.clock = Some(at + Duration::from_millis(gap_ms));
    w.observe(&live, rules);
    let mut turns = resolve(&mut w, &r, &live["detached"][0]);
    assert_eq!(turns.len(), 1);
    let turn = turns.pop().unwrap();
    assert_eq!(turn.anchor, 3);
    assert_eq!(turn.newest["sender"], "测试甲");
    assert_eq!(turn.newest["parts"], json!([body]));
    w.observe(&live, rules);
    assert!(w.queue().is_empty());
    (r, turn)
}

#[test]
fn delayed_photo_question_reuses_only_the_verified_adjacent_photo_after_6126_ms() {
    let ask = "看看这个是什么";
    let (rule, named) = delayed_photo_turn("测试甲", false, ask, 6126, 30);
    assert!(photo_question(&rule, &named.newest));
    let ctx = &named.newest["image_context"];
    assert_eq!(ctx["index"], 2);
    assert_eq!(ctx["position"], "before");
    assert_eq!(ctx["sender"], "测试甲");
    assert_eq!(named.transcript[3]["image_context"], *ctx);

    let (_, hidden) = delayed_photo_turn("测试甲", true, ask, 6126, 30);
    let blocked = &hidden.newest["image_context"];
    assert_eq!(blocked["blocked"], true);
    assert_eq!(blocked["recover_index"], 2);
    assert_eq!(blocked["position"], "before");
    assert!(blocked["uid"].is_null());
    assert!(!photo_question(&rule, &hidden.newest));
}

#[test]
fn delayed_photo_question_rejects_expired_foreign_and_unrelated_images() {
    let ask = "看看这个是什么";
    for (who, body, gap, limit) in [
        ("测试甲", ask, 30_001, 30),
        ("测试甲", ask, 6126, 5),
        ("测试乙", ask, 6126, 30),
        ("测试甲", "今天晚饭吃什么", 6126, 30),
    ] {
        let (rule, turn) = delayed_photo_turn(who, false, body, gap, limit);
        let ctx = &turn.newest["image_context"];
        assert!(ctx["uid"].is_null(), "{who} {body} {gap} {ctx}");
        assert!(ctx["recover_index"].is_null(), "{who} {body} {gap} {ctx}");
        assert!(!photo_question(&rule, &turn.newest));
    }
}

fn quoted_image_after_text(r: &Rule, body: &str) -> (Scheduler, Value) {
    let mut w = Scheduler::default();
    let start = Instant::now();
    let rules = std::slice::from_ref(r);
    w.clock = Some(start);
    w.observe(&child_view(r, &["起点"]), rules);
    w.clock = Some(start + Duration::from_millis(100));
    w.observe(&child_view(r, &["起点", body]), rules);
    assert_eq!(w.queue().len(), 1);
    assert_eq!(
        w.chats[&r.chat].pending.as_ref().unwrap().hint.sender,
        "测试甲"
    );
    w.clock = Some(start + Duration::from_millis(1900));
    let mut frame = child_view(r, &["起点", body, "[图片]"]);
    let live = &mut frame["detached"][0];
    live["sessions"][0]["preview"] = json!("测试乙: [图片] ");
    live["messages"][1]["own"] = Value::Null;
    live["verified_authors"] = json!({});
    let photo = &mut live["messages"][2];
    photo["own"] = Value::Null;
    photo["sender"] = json!("测试乙");
    photo["quoted_target"] = json!("测试丙");
    photo["quote_text"] = json!(Q);
    photo["image_candidate"] = json!(true);
    photo["quoted_image_sha"] = json!("5e".repeat(32));
    (w, frame)
}

#[test]
fn quoted_image_keeps_previous_text_without_borrowing_the_image_or_quoted_mention() {
    let mut r = rule("图片引用边界");
    r.policy["image_analyze"] = json!(true);
    let rules = std::slice::from_ref(&r);
    let body = "今天场地布置好了";
    let (mut w, frame) = quoted_image_after_text(&r, body);
    w.observe(&frame, rules);
    w.observe(&frame, rules);
    let pending = w.chats[&r.chat].pending.as_ref().unwrap();
    assert!(pending.image_tail && pending.images.is_empty());
    assert!(!pending.batch.priority(), "引用旧文中的 @ 不得进入本轮");
    assert_eq!(w.choose(rules, &BTreeMap::new()), Some(0));
    let turns = resolve(&mut w, &r, &frame["detached"][0]);
    assert_eq!(turns.len(), 1);
    let t = &turns[0];
    assert_eq!(t.anchor, 1);
    assert_eq!(t.newest["sender"], "测试甲");
    assert_eq!(t.newest["text"], body);
    assert_eq!(t.newest["parts"], json!([body]));
    assert_eq!(t.newest["interleaved_batch"], true);
    assert!(t.newest["image_context"].is_null());
    assert!(!photo_question(&r, &t.newest));
    assert_eq!(t.transcript.len(), 2);
    assert!(!json!(t.transcript).to_string().contains("测试乙"));
    assert!(!json!(t.transcript).to_string().contains("演示助手"));
    w.observe(&frame, rules);
    assert!(w.queue().is_empty());
    assert!(w.take_photos(&r).is_none());
}

#[test]
fn quoted_image_requires_live_text_and_never_becomes_a_standalone_request() {
    let r = rule("图片引用无旧文");
    let rules = std::slice::from_ref(&r);
    let (_, frame) = quoted_image_after_text(&r, "今天开会吗");
    let mut w = Scheduler::default();
    w.observe(&child_view(&r, &["起点"]), rules);
    w.observe(&frame, rules);
    w.observe(&frame, rules);
    assert!(w.queue().is_empty());
    assert!(w.choose(rules, &BTreeMap::new()).is_none());
    assert!(w.take_photos(&r).is_none());
}

#[test]
fn quoted_image_does_not_relax_ordinary_image_or_quote_verification() {
    let r = rule("图片引用校验");
    let rules = std::slice::from_ref(&r);
    for (path, bad) in [
        ("/messages/1/sender", json!("测试乙")),
        ("/messages/1/text", json!("被替换的正文")),
        ("/messages/1/own", json!(true)),
        ("/messages/2/quoted_target", Value::Null),
        ("/messages/2/quote_text", json!("")),
        ("/messages/2/quoted_image_sha", Value::Null),
        ("/messages/2/quoted_image_sha", json!("z".repeat(64))),
        ("/messages/2/image_candidate", json!(false)),
        ("/messages/2/sender", json!("第三位")),
        ("/messages/2/own", json!(true)),
        ("/messages/2/kind", json!("text")),
        ("/verified_authors", json!({"1":"测试乙"})),
        ("/verified_authors", json!({"2":"测试甲"})),
        ("/members", json!(12)),
    ] {
        let (mut w, mut frame) = quoted_image_after_text(&r, "前一条");
        frame["detached"][0]
            .pointer_mut(path)
            .unwrap()
            .clone_from(&bad);
        w.observe(&frame, rules);
        assert!(
            w.confirm(&frame["detached"][0], &r.chat).is_none(),
            "{path}"
        );
    }
    for (path, changed) in [
        ("/messages/2/quote_text", json!("另一段旧文")),
        ("/messages/2/quoted_target", json!("别的作者")),
        ("/messages/2/quoted_image_sha", json!("ac".repeat(32))),
        ("/messages/2/sender", json!("另一位")),
        ("/messages/1/text", json!("变更后的文字")),
        ("/messages/0/text", json!("前一条")),
    ] {
        let (mut w, mut frame) = quoted_image_after_text(&r, "前一条");
        w.observe(&frame, rules);
        assert!(w.chats[&r.chat].pending.as_ref().unwrap().image_tail);
        frame["detached"][0]
            .pointer_mut(path)
            .unwrap()
            .clone_from(&changed);
        assert!(
            w.confirm(&frame["detached"][0], &r.chat).is_none(),
            "{path}"
        );
    }
}
