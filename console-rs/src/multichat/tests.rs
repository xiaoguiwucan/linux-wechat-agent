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
    media::annotate(rule, view, &mut turns, p.has_image);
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
    w.clock = Some(Instant::now() + Duration::from_secs(5));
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
    w.clock = Some(start + Duration::from_secs(65));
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
