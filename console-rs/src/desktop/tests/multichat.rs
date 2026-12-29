//! Poll the real desktop client against synthetic Qt trees served on loopback.
use super::*;
use crate::{multichat::Scheduler, store::Rule};

const A: &str = "演练甲群";
const B: &str = "演练乙群";
const FIRST: &str = "小禾: 好的";
const SECOND: &str = "小叶: 早";

#[tokio::test]
async fn native_photo_preview_only_inspects_the_opted_in_room_once_and_never_starts_a_text_turn() {
    let mut now = chrono::Local::now();
    if now.offset().local_minus_utc() == 0
        && std::env::var("TZ").is_ok_and(|tz| tz == "Asia/Shanghai")
    {
        now += chrono::Duration::hours(8);
    }
    let clock = now.format("%H:%M").to_string();
    for enabled in [false, true] {
        let (desktop, shared) = local().await;
        let mut scheduler = Scheduler::default();
        let mut rules = rules();
        rules[1].policy["image_capture"] = json!(enabled);
        display(&shared, screen(A, FIRST, SECOND, &["好的"]), None);
        assert!(scheduler
            .next_turn(&desktop, &rules)
            .await
            .unwrap()
            .is_none());
        let mut source = screen(A, FIRST, "[1条] 小叶: [图片] ", &["好的"]);
        let mut target = screen(B, FIRST, "小叶: [图片] ", &["早", "图片"]);
        for frame in [&mut source, &mut target] {
            let row = &mut frame["tree"]["children"][3]["children"][1]["name"];
            *row = json!(row.as_str().unwrap().replace("09:18", &clock));
        }
        display(&shared, source, Some(target));
        let seen = std::cell::Cell::new(false);
        for _ in 0..3 {
            let batch = scheduler
                .capture(&desktop, &rules, &Default::default(), |frame| {
                    if frame["active"] == B {
                        assert_eq!(frame["messages"][1]["kind"], "image");
                        assert_eq!(frame["messages"][1]["sender"], "小叶");
                        seen.set(true);
                    }
                })
                .await
                .unwrap();
            assert!(batch.is_none());
        }
        assert_eq!(seen.get(), enabled);
        assert_eq!(shared.lock().unwrap().actions.len(), usize::from(enabled));
    }
}

async fn wait_for_phase(f: &MonitorFixture, rules: &[Rule], chat: &str, phase: &str) {
    tokio::time::timeout(Duration::from_secs(6), async {
        loop {
            let status = f.app.monitor.lock().await.groups(rules);
            if status[chat]["async"]["phase"] == phase {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn asynchronous_rooms_send_b_while_a_waits_then_reverify_a_without_replay() {
    use crate::workspace::{dispatch, poll};
    let f = monitor_fixture().await;
    let mut rules = rules();
    for (rule, delay) in rules.iter_mut().zip([3.0, 0.0]) {
        rule.policy["dynamic_delay"] = json!(false);
        rule.policy["send_delay_min_seconds"] = json!(delay);
        rule.policy["send_delay_max_seconds"] = json!(delay);
    }
    f.app.store.save_rules(&rules).await.unwrap();
    display(&f.shared, screen(A, FIRST, SECOND, &["好的"]), None);
    poll(&f.app).await.unwrap();
    let a = "@小风\u{2005}甲群的问题";
    let b = "@小风\u{2005}乙群的问题";
    let first = format!("甲: {a}");
    let second = format!("乙: {b}");
    display(&f.shared, screen(A, &first, SECOND, &["好的", a]), None);
    let mut slow = dispatch(&f.app).await.unwrap().unwrap();
    wait_for_phase(&f, &rules, A, "delay").await;
    display(
        &f.shared,
        screen(A, &first, &format!("[1条] {second}"), &["好的", a]),
        Some(screen(B, &first, &second, &["早", b])),
    );
    let fast = dispatch(&f.app).await.unwrap().unwrap();
    fast.await.unwrap().unwrap();
    assert!(matches!(
        slow.try_recv(),
        Err(tokio::sync::oneshot::error::TryRecvError::Empty)
    ));
    let records = f.app.store.summary().await.unwrap();
    assert_eq!(records["items"].as_array().unwrap().len(), 1);
    assert_eq!(records["items"][0]["chat"], B);
    assert_eq!(records["items"][0]["state"], "confirmed");
    f.shared.lock().unwrap().on_select = Some(screen(A, &first, "我：模拟答复", &["好的", a]));
    slow.await.unwrap().unwrap();
    poll(&f.app).await.unwrap();
    let records = f.app.store.summary().await.unwrap();
    assert_eq!(records["items"].as_array().unwrap().len(), 2);
    assert_eq!(records["items"][0]["chat"], A);
    assert_eq!(records["items"][0]["state"], "confirmed");
    let groups = f.app.monitor.lock().await.groups(&rules);
    for chat in [A, B] {
        assert_eq!(groups[chat]["async"]["completed"], 1);
        assert_eq!(groups[chat]["async"]["failed"], 0);
        assert_eq!(groups[chat]["last_decision"]["lane"], "direct");
        assert_eq!(groups[chat]["last_decision"]["delivery"], "confirmed");
    }
    assert_eq!(f.requests.lock().unwrap().len(), 2);
    f.server.abort();
}

#[tokio::test]
async fn two_separately_queued_direct_addresses_keep_both_native_quote_recipients() {
    use crate::workspace::{dispatch, poll};
    let f = monitor_fixture().await;
    let mut rules = rules();
    let p = &mut rules[0].policy;
    p["dynamic_delay"] = json!(false);
    p["send_delay_min_seconds"] = json!(0.65);
    p["send_delay_max_seconds"] = json!(0.65);
    f.app.store.save_rules(&rules).await.unwrap();
    display(&f.shared, screen(A, FIRST, SECOND, &["好的"]), None);
    poll(&f.app).await.unwrap();
    let a = "@小风\u{2005}甲的问题";
    let b = "＠小风\u{2005}乙的问题";
    display(
        &f.shared,
        screen(A, &format!("甲: {a}"), SECOND, &["好的", a]),
        None,
    );
    let active = dispatch(&f.app).await.unwrap().unwrap();
    wait_for_phase(&f, &rules, A, "delay").await;
    display(
        &f.shared,
        screen(A, &format!("乙: {b}"), SECOND, &["好的", a, b]),
        None,
    );
    let queued = dispatch(&f.app).await.unwrap().unwrap();
    assert_eq!(f.requests.lock().unwrap().len(), 1);
    active.await.unwrap().unwrap();
    queued.await.unwrap().unwrap();
    poll(&f.app).await.unwrap();
    let decisions = f.app.store.decisions(A.into()).await.unwrap();
    let items = decisions["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    for (decision, sender) in items.iter().zip(["乙", "甲"]) {
        assert_eq!(decision["sender"], sender);
        assert_eq!(decision["quote_target"], sender);
        assert_eq!(decision["delivery"], "confirmed");
    }
    assert_eq!(f.requests.lock().unwrap().len(), 2);
    f.server.abort();
}

#[tokio::test]
async fn disabling_a_room_cancels_its_active_delay_and_pending_turn_before_typing() {
    use crate::workspace::{dispatch, poll};
    let f = monitor_fixture().await;
    let mut rules = rules();
    let p = &mut rules[0].policy;
    p["dynamic_delay"] = json!(false);
    p["send_delay_min_seconds"] = json!(45);
    p["send_delay_max_seconds"] = json!(45);
    f.app.store.save_rules(&rules).await.unwrap();
    display(&f.shared, screen(A, FIRST, SECOND, &["好的"]), None);
    poll(&f.app).await.unwrap();
    let a = "@小风\u{2005}甲的问题";
    let b = "@小风\u{2005}乙的问题";
    display(
        &f.shared,
        screen(A, &format!("甲: {a}"), SECOND, &["好的", a]),
        None,
    );
    let active = dispatch(&f.app).await.unwrap().unwrap();
    wait_for_phase(&f, &rules, A, "delay").await;
    display(
        &f.shared,
        screen(A, &format!("乙: {b}"), SECOND, &["好的", a, b]),
        None,
    );
    let queued = dispatch(&f.app).await.unwrap().unwrap();
    let groups = f.app.monitor.lock().await.groups(&rules);
    assert_eq!(groups[A]["async"]["priority_queued"], 1);
    assert_eq!(groups[B]["async"]["queued"], 0);
    f.app.monitor.lock().await.invalidate(A);
    tokio::time::timeout(Duration::from_secs(2), async {
        assert!(active.await.unwrap().is_err());
        assert!(queued.await.unwrap().is_err());
    })
    .await
    .unwrap();
    assert_eq!(f.requests.lock().unwrap().len(), 1);
    assert!(f.shared.lock().unwrap().actions.is_empty());
    assert_eq!(
        f.app.store.decisions(A.into()).await.unwrap()["items"][0]["delivery"],
        "cancelled"
    );
    f.server.abort();
}

fn rules() -> [Rule; 2] {
    [A, B].map(|chat| Rule {
        chat: chat.to_owned(),
        strategy: "persona".into(),
        mode: "auto".into(),
        self_name: "小风".into(),
        policy: json!({"merge_enabled":false}),
        ..Rule::default()
    })
}

pub(super) fn screen(active: &str, first: &str, second: &str, bodies: &[&str]) -> Value {
    let mut data = payload();
    let nodes = &mut data["tree"]["children"];
    nodes[0]["name"] = json!(format!("{active}(8)"));
    nodes[0]["children"][0]["name"] = json!(active);
    nodes[1]["name"] = json!(active);
    for (i, (name, preview)) in [(A, first), (B, second)].into_iter().enumerate() {
        let row = &mut nodes[3]["children"][i];
        row["name"] = json!(format!("{name}\n{preview}\n09:18"));
        row["states"]["selected"] = json!(active == name);
    }
    nodes[4]["children"] = json!(bodies
        .iter()
        .enumerate()
        .map(|(i, body)| item(body, 90 + 80 * i as i32, 80))
        .collect::<Vec<_>>());
    data
}

pub(super) fn display(shared: &Shared, frame: Value, after_click: Option<Value>) {
    let mut fake = shared.lock().unwrap();
    fake.tree = frame;
    fake.on_select = after_click;
}

#[tokio::test]
async fn baseline_even_with_unread_then_alternate_groups_without_replay_or_idle_clicks() {
    let (driver, fake) = local().await;
    let mut watch = Scheduler::default();
    let rules = rules();
    display(&fake, screen(A, FIRST, "[1条] \n小叶: 早", &["好的"]), None);
    for _ in 0..2 {
        assert!(watch.next(&driver, &rules).await.unwrap().is_none());
    }
    display(&fake, screen(A, FIRST, SECOND, &["好的"]), None);
    assert!(watch.next(&driver, &rules).await.unwrap().is_none());
    assert!(fake.lock().unwrap().actions.is_empty());
    display(
        &fake,
        screen(A, FIRST, "[1条] \n小叶: 新问题", &["好的"]),
        Some(screen(B, FIRST, "小叶: 新问题", &["早", "新问题"])),
    );
    let (rule, frame) = watch.next(&driver, &rules).await.unwrap().unwrap();
    assert_eq!(rule.chat, B);
    assert_eq!(frame["active"], B);
    assert_eq!(frame["messages"][1]["sender"], "小叶");
    assert_eq!(frame["sessions"][1]["unread"], 0);
    assert!(watch.next(&driver, &rules).await.unwrap().is_none());

    display(
        &fake,
        screen(B, "[1条] 小禾：轮到甲", "小叶: 新问题", &["早", "新问题"]),
        Some(screen(
            A,
            "小禾：轮到甲",
            "小叶: 新问题",
            &["好的", "轮到甲"],
        )),
    );
    let (rule, frame) = watch.next(&driver, &rules).await.unwrap().unwrap();
    assert_eq!(rule.chat, A);
    assert_eq!(frame["active"], A);
    assert_eq!(frame["messages"][1]["text"], "轮到甲");
    assert!(watch.next(&driver, &rules).await.unwrap().is_none());
    assert_eq!(
        fake.lock().unwrap().actions,
        vec![
            json!({"name":"click","arguments":{"at":[155,170]}}),
            json!({"name":"click","arguments":{"at":[155,110]}})
        ]
    );
    assert_eq!(watch.info()[A]["active"], true);
    assert_eq!(watch.info()[B]["pending"], false);
    assert!(!watch.info().to_string().contains("新问题"));
}

#[tokio::test]
async fn native_mention_gets_priority_but_another_group_still_gets_its_turn() {
    let (driver, fake) = local().await;
    let mut watch = Scheduler::default();
    let rules = rules();
    display(&fake, screen(A, FIRST, SECOND, &["好的"]), None);
    assert!(watch.next(&driver, &rules).await.unwrap().is_none());
    let mention = "@小风\u{2005}在吗";
    let reply = format!("小叶: {mention}");
    let first = "小禾: 今天几点";
    display(
        &fake,
        screen(A, first, &format!("[1条]\n{reply}"), &["好的", "今天几点"]),
        Some(screen(B, first, &reply, &["早", mention])),
    );
    assert_eq!(
        watch.next(&driver, &rules).await.unwrap().unwrap().0.chat,
        B
    );
    assert_eq!(watch.info()[A]["pending"], true);
    let follow = "＠小风\u{2005}还有一个问题";
    let second = format!("小叶: {follow}");
    display(
        &fake,
        screen(B, first, &second, &["早", mention, follow]),
        Some(screen(A, first, &second, &["好的", "今天几点"])),
    );
    assert_eq!(
        watch.next(&driver, &rules).await.unwrap().unwrap().0.chat,
        A
    );
    assert_eq!(watch.info()[B]["pending"], true);
    fake.lock().unwrap().on_select = Some(screen(B, first, &second, &["早", mention, follow]));
    assert_eq!(
        watch.next(&driver, &rules).await.unwrap().unwrap().0.chat,
        B
    );
    assert!(watch.next(&driver, &rules).await.unwrap().is_none());
    assert_eq!(fake.lock().unwrap().actions.len(), 3);
}

#[tokio::test]
async fn scrolling_back_to_a_known_tail_and_redrawing_unread_badges_are_not_new_arrivals() {
    let (driver, fake) = local().await;
    let mut watch = Scheduler::default();
    let rules = rules();
    for frame in [
        screen(A, FIRST, "[1条] 小叶: 早", &["旧记录", "好的"]),
        screen(A, FIRST, "", &["更早", "旧记录"]),
        screen(A, FIRST, "[1条] \n小叶: 早", &["旧记录", "好的"]),
        screen(A, FIRST, "[2条] \n小叶: 早", &["旧记录", "好的"]),
    ] {
        display(&fake, frame, None);
        assert!(watch.next(&driver, &rules).await.unwrap().is_none());
    }
    assert!(fake.lock().unwrap().actions.is_empty());
}

#[tokio::test]
async fn late_active_preview_has_two_read_only_rechecks_and_no_history_replay() {
    let (driver, fake) = local().await;
    let mut watch = Scheduler::default();
    let rules = rules();
    display(&fake, screen(A, FIRST, SECOND, &["好的"]), None);
    assert!(watch.next(&driver, &rules).await.unwrap().is_none());
    display(&fake, screen(A, FIRST, SECOND, &["好的", "新问题"]), None);
    for _ in 0..2 {
        assert!(watch.next(&driver, &rules).await.unwrap().is_none());
    }
    display(
        &fake,
        screen(A, "小禾: 新问题", SECOND, &["好的", "新问题"]),
        None,
    );
    assert_eq!(
        watch.next(&driver, &rules).await.unwrap().unwrap().0.chat,
        A
    );
    assert!(watch.next(&driver, &rules).await.unwrap().is_none());
    display(
        &fake,
        screen(A, "小禾: 新问题", SECOND, &["新问题", "迟到"]),
        None,
    );
    for _ in 0..3 {
        assert!(watch.next(&driver, &rules).await.unwrap().is_none());
    }
    display(
        &fake,
        screen(A, "小禾: 迟到", SECOND, &["新问题", "迟到"]),
        None,
    );
    assert!(watch.next(&driver, &rules).await.unwrap().is_none());
    assert!(fake.lock().unwrap().actions.is_empty());
}

#[tokio::test]
async fn protected_or_ambiguous_rows_never_authorize_switching_or_catch_up() {
    let (driver, fake) = local().await;
    let rules = rules();
    for case in 0..7 {
        let mut watch = Scheduler::default();
        display(&fake, screen(A, FIRST, SECOND, &["好的"]), None);
        assert!(watch.next(&driver, &rules).await.unwrap().is_none());
        let mut blocked = screen(A, FIRST, "[1条] 小叶: 新问题", &["好的"]);
        let nodes = &mut blocked["tree"]["children"];
        match case {
            0 => nodes[1]["text"] = json!("保留手写草稿"),
            1 => nodes[2]["states"]["enabled"] = json!(true),
            2 => nodes[5]["text"] = json!("正在搜索"),
            3 => nodes[3]["children"][2]["name"] = json!(B),
            4 => nodes[3]["children"][1]["states"]["showing"] = json!(false),
            5 => nodes[3]["children"][1]["name"] = json!("演练丙群\n[1条] 小叶: 新问题"),
            _ => nodes[3]["children"][1]["name"] = json!("演练乙群\n[1条] 小风: 新问题"),
        }
        display(&fake, blocked, None);
        assert!(watch.next(&driver, &rules).await.unwrap().is_none());
        if case < 6 {
            display(
                &fake,
                screen(A, FIRST, "[1条] 小叶: 新问题", &["好的"]),
                None,
            );
            assert!(watch.next(&driver, &rules).await.unwrap().is_none());
        }
        assert!(fake.lock().unwrap().actions.is_empty(), "case {case}");
    }
}

#[tokio::test]
async fn changing_sender_body_or_draft_between_observation_and_selection_is_not_a_delivery() {
    let (driver, fake) = local().await;
    let rules = rules();
    let requested = screen(A, FIRST, "[1条] 小叶: 新问题", &["好的"]);
    let before = read(&requested).summary();
    let mut draft = requested.clone();
    draft["tree"]["children"][1]["text"] = json!("操作员正在输入");
    display(&fake, draft, None);
    assert!(driver.inspect_session(&before, B).await.is_err());
    display(&fake, screen(A, FIRST, SECOND, &["好的"]), None);
    assert!(driver.inspect_session(&before, B).await.is_err());
    assert!(fake.lock().unwrap().actions.is_empty());
    for (preview, body) in [("另一位: 新问题", "新问题"), ("小叶: 旧问题", "旧问题")]
    {
        let mut watch = Scheduler::default();
        display(&fake, screen(A, FIRST, SECOND, &["好的"]), None);
        assert!(watch.next(&driver, &rules).await.unwrap().is_none());
        display(
            &fake,
            requested.clone(),
            Some(screen(B, FIRST, preview, &[body])),
        );
        assert!(watch.next(&driver, &rules).await.unwrap().is_none());
        assert!(watch.next(&driver, &rules).await.unwrap().is_none());
    }
    assert_eq!(fake.lock().unwrap().actions.len(), 2);
}

#[tokio::test]
async fn clearing_badges_before_the_preview_loads_keeps_only_the_exact_pending_sender() {
    let (driver, fake) = local().await;
    let rules = rules();
    for sender in ["小叶", "另一人"] {
        let mut watch = Scheduler::default();
        display(&fake, screen(A, FIRST, SECOND, &["好的"]), None);
        assert!(watch.next(&driver, &rules).await.unwrap().is_none());
        display(
            &fake,
            screen(A, FIRST, "[1条] 小叶: 新问题", &["好的"]),
            Some(screen(B, FIRST, "", &["早", "新问题"])),
        );
        assert!(watch.next(&driver, &rules).await.unwrap().is_none());
        assert_eq!(watch.info()[B]["pending"], true);
        display(
            &fake,
            screen(B, FIRST, &format!("{sender}: 新问题"), &["早", "新问题"]),
            None,
        );
        let item = watch.next(&driver, &rules).await.unwrap();
        assert_eq!(item.is_some(), sender == "小叶");
        assert!(watch.next(&driver, &rules).await.unwrap().is_none());
    }
    assert_eq!(fake.lock().unwrap().actions.len(), 2);
}

#[tokio::test]
async fn drafts_on_the_selected_target_cancel_even_after_a_valid_sidebar_change() {
    let (driver, fake) = local().await;
    let mut watch = Scheduler::default();
    let rules = rules();
    display(&fake, screen(A, FIRST, SECOND, &["好的"]), None);
    assert!(watch.next(&driver, &rules).await.unwrap().is_none());
    let mut selected = screen(B, FIRST, "小叶: 新问题", &["早", "新问题"]);
    selected["tree"]["children"][1]["text"] = json!("保留输入");
    display(
        &fake,
        screen(A, FIRST, "[1条] 小叶: 新问题", &["好的"]),
        Some(selected),
    );
    assert!(watch.next(&driver, &rules).await.is_err());
    let state = fake.lock().unwrap();
    assert_eq!(state.actions.len(), 1);
    assert_eq!(state.tree["tree"]["children"][1]["text"], "保留输入");
}

#[tokio::test]
async fn workspace_poll_uses_the_verified_target_rule_and_keeps_each_group_history_separate() {
    use crate::workspace;
    let f = monitor_fixture().await;
    let mut rules = rules();
    rules[0].mode = "draft".into();
    rules[0].strategy = "simple".into();
    rules[0].trigger = "小助手".into();
    rules[0].cooldown = 120;
    f.app.store.save_rules(&rules).await.unwrap();
    display(&f.shared, screen(A, FIRST, SECOND, &["好的"]), None);
    workspace::poll(&f.app).await.unwrap();
    display(
        &f.shared,
        screen(A, FIRST, "[1条] \n小叶: 小风", &["好的"]),
        Some(screen(B, FIRST, "小叶: 小风", &["早", "小风"])),
    );
    workspace::poll(&f.app).await.unwrap();
    workspace::poll(&f.app).await.unwrap();
    let deliveries = f.app.store.summary().await.unwrap();
    assert_eq!(deliveries["items"].as_array().unwrap().len(), 1);
    assert_eq!(deliveries["items"][0]["chat"], B);
    assert_eq!(deliveries["items"][0]["state"], "confirmed");
    assert_eq!(
        f.app.store.decisions(B.into()).await.unwrap()["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(f.requests.lock().unwrap().len(), 1);

    display(
        &f.shared,
        screen(
            B,
            "[1条] 小禾: 小助手：甲群问题",
            "我：模拟答复",
            &["早", "小风", "模拟答复"],
        ),
        Some(screen(
            A,
            "小禾: 小助手：甲群问题",
            "我：模拟答复",
            &["好的", "小助手：甲群问题"],
        )),
    );
    workspace::poll(&f.app).await.unwrap();
    workspace::poll(&f.app).await.unwrap();
    f.server.abort();
    assert_eq!(f.requests.lock().unwrap().len(), 2);
    assert_eq!(
        f.app.store.decisions(B.into()).await.unwrap()["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        f.app.store.summary().await.unwrap()["items"],
        deliveries["items"]
    );
    let records = f
        .app
        .store
        .recent(A.into(), String::new(), 10)
        .await
        .unwrap();
    assert_eq!(records["items"].as_array().unwrap().len(), 2);
    assert_eq!(records["items"][0]["kind"], "draft");
    assert_eq!(records["items"][1]["text"], "小助手：甲群问题");
    let state = f.shared.lock().unwrap();
    let names: Vec<_> = state
        .actions
        .iter()
        .map(|v| v["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["click", "type", "key", "click"]);
}

fn merging(chat: &str, wait: u64, count: u64) -> Rule {
    Rule {
        chat: chat.into(),
        strategy: "persona".into(),
        mode: "auto".into(),
        self_name: "小风".into(),
        policy: json!({"merge_wait_ms":wait,"merge_max_wait_ms":5000,"merge_max_messages":count,
            "followup_seconds":0,"send_delay_min_seconds":0,"send_delay_max_seconds":0}),
        ..Default::default()
    }
}
#[tokio::test]
async fn one_group_merges_verified_turn_once_and_does_not_replay_startup() {
    use crate::workspace;
    let f = monitor_fixture().await;
    let rule = merging(A, 1800, 2);
    f.app
        .store
        .save_rules(std::slice::from_ref(&rule))
        .await
        .unwrap();
    let previous = "@小风 这是旧消息";
    let direct = "@小风\u{2005}明天";
    display(
        &f.shared,
        screen(A, &format!("甲: {previous}"), SECOND, &[previous]),
        None,
    );
    for _ in 0..3 {
        workspace::poll(&f.app).await.unwrap();
    }
    assert!(f.requests.lock().unwrap().is_empty());
    display(
        &f.shared,
        screen(A, &format!("甲: {direct}"), SECOND, &[previous, direct]),
        None,
    );
    workspace::poll(&f.app).await.unwrap();
    assert_eq!(
        f.app
            .monitor
            .lock()
            .await
            .groups(std::slice::from_ref(&rule))[A]["pending"],
        true
    );
    assert!(f.requests.lock().unwrap().is_empty());
    // The transcript can advance one read before its sidebar preview.
    let rows = [previous, direct, "几点上班"];
    display(
        &f.shared,
        screen(A, &format!("甲: {direct}"), SECOND, &rows),
        None,
    );
    workspace::poll(&f.app).await.unwrap();
    display(&f.shared, screen(A, "甲: 几点上班", SECOND, &rows), None);
    workspace::poll(&f.app).await.unwrap();
    for _ in 0..2 {
        workspace::poll(&f.app).await.unwrap();
    }
    let summary = f.app.store.summary().await.unwrap();
    assert_eq!(summary["received"], 1);
    assert_eq!(summary["sent"], 1);
    assert_eq!(summary["drafts"], 1);
    let decisions = f.app.store.decisions(A.into()).await.unwrap();
    let first = &decisions["items"][0];
    assert_eq!(first["lane"], "direct");
    assert_eq!(first["sender"], "甲");
    assert_eq!(first["parts"], json!([direct, "几点上班"]));
    assert_eq!(first["message"], format!("{direct} 几点上班"));
    assert_eq!(first["delivery"], "confirmed");
    assert_eq!(f.requests.lock().unwrap().len(), 1);
    assert_eq!(f.shared.lock().unwrap().actions.len(), 2);
    f.server.abort();
}

#[tokio::test]
async fn overlapping_group_windows_do_not_block_or_swap_speakers() {
    let (driver, shared) = local().await;
    let rules = [merging(A, 3300, 5), merging(B, 200, 2)];
    let mut watcher = Scheduler::default();
    display(&shared, screen(A, FIRST, SECOND, &["好的"]), None);
    assert!(watcher.next_turn(&driver, &rules).await.unwrap().is_none());
    let question = "@小风\u{2005}在吗";
    let first = format!("甲: {question}");
    display(
        &shared,
        screen(A, &first, "[1条] 叶: 你好", &["好的", question]),
        None,
    );
    assert!(watcher.next_turn(&driver, &rules).await.unwrap().is_none());
    assert!(shared.lock().unwrap().actions.is_empty());
    display(
        &shared,
        screen(A, &first, "[2条] 叶: 明天值班吗", &["好的", question]),
        Some(screen(
            B,
            &first,
            "叶: 明天值班吗",
            &["早", "你好", "明天值班吗"],
        )),
    );
    let (r, frame, turn) = watcher.next_turn(&driver, &rules).await.unwrap().unwrap();
    assert_eq!(r.chat, B);
    assert_eq!(frame["active"], B);
    let turn = turn.first().unwrap();
    assert_eq!(turn.newest["sender"], "叶");
    assert_eq!(turn.newest["parts"], json!(["你好", "明天值班吗"]));
    assert_eq!(watcher.info()[A]["pending"], true);
    display(
        &shared,
        screen(
            B,
            "[1条] 丙: 打扰一下",
            "叶: 明天值班吗",
            &["早", "你好", "明天值班吗"],
        ),
        Some(screen(
            A,
            "丙: 打扰一下",
            "叶: 明天值班吗",
            &["好的", question, "打扰一下"],
        )),
    );
    let (r, frame, turn) = watcher.next_turn(&driver, &rules).await.unwrap().unwrap();
    let turn = turn.first().unwrap();
    assert_eq!(r.chat, A);
    assert_eq!(frame["messages"][2]["sender"], "丙");
    assert_eq!(turn.newest["sender"], "甲");
    assert_eq!(turn.newest["parts"], json!([question]));
    assert!(watcher.next_turn(&driver, &rules).await.unwrap().is_none());
    assert_eq!(shared.lock().unwrap().actions.len(), 2);
}

#[tokio::test]
async fn inactive_or_draft_before_quiet_deadline_discards_the_pending_turn() {
    let (driver, shared) = local().await;
    let rules = [merging(A, 200, 3)];
    let mut watcher = Scheduler::default();
    display(&shared, screen(A, FIRST, SECOND, &["好的"]), None);
    assert!(watcher.next_turn(&driver, &rules).await.unwrap().is_none());
    let fresh = screen(A, "甲: @小风 你好", SECOND, &["好的", "@小风 你好"]);
    display(&shared, fresh.clone(), None);
    assert!(watcher.next_turn(&driver, &rules).await.unwrap().is_none());
    let mut blocked = fresh.clone();
    blocked["tree"]["children"][1]["text"] = json!("用户草稿");
    display(&shared, blocked, None);
    assert!(watcher.next_turn(&driver, &rules).await.unwrap().is_none());
    display(&shared, fresh, None);
    tokio::time::sleep(Duration::from_millis(210)).await;
    assert!(watcher.next_turn(&driver, &rules).await.unwrap().is_none());
    display(
        &shared,
        screen(B, "[1条] 甲: @小风 再试", SECOND, &["早"]),
        None,
    );
    assert!(watcher.next_turn(&driver, &rules).await.unwrap().is_none());
    assert!(shared.lock().unwrap().actions.is_empty());
}

#[tokio::test]
async fn earlier_preview_and_two_new_rows_are_one_verified_turn() {
    let (driver, shared) = local().await;
    let rules = [merging(A, 3000, 2)];
    let mut watcher = Scheduler::default();
    display(&shared, screen(A, FIRST, SECOND, &["好的"]), None);
    assert!(watcher.next_turn(&driver, &rules).await.unwrap().is_none());
    display(
        &shared,
        screen(A, "甲: @小风 明天呢", SECOND, &["好的"]),
        None,
    );
    assert!(watcher.next_turn(&driver, &rules).await.unwrap().is_none());
    assert_eq!(watcher.info()[A]["pending"], false);
    display(
        &shared,
        screen(A, "甲: 早班吗", SECOND, &["好的", "@小风 明天呢", "早班吗"]),
        None,
    );
    let (_, frame, turn) = watcher.next_turn(&driver, &rules).await.unwrap().unwrap();
    assert_eq!(frame["messages"][1]["sender"], "");
    assert_eq!(
        turn.first().unwrap().newest["parts"],
        json!(["@小风 明天呢", "早班吗"])
    );
    assert!(watcher.next_turn(&driver, &rules).await.unwrap().is_none());
    assert!(shared.lock().unwrap().actions.is_empty());
}

#[tokio::test]
async fn stale_sender_before_delivery_cancels_pending_without_typing_or_replay() {
    use crate::workspace;
    let f = monitor_fixture().await;
    let mut rule = merging(A, 5000, 2);
    rule.policy["send_delay_min_seconds"] = json!(0.5);
    rule.policy["send_delay_max_seconds"] = json!(0.5);
    f.app.store.save_rules(&[rule]).await.unwrap();
    display(&f.shared, screen(A, FIRST, SECOND, &["好的"]), None);
    workspace::poll(&f.app).await.unwrap();
    display(
        &f.shared,
        screen(A, "甲: @小风 早安", SECOND, &["好的", "@小风 早安"]),
        None,
    );
    workspace::poll(&f.app).await.unwrap();
    let rows = ["好的", "@小风 早安", "起床了吗"];
    display(&f.shared, screen(A, "甲: 起床了吗", SECOND, &rows), None);
    let app = f.app.clone();
    let worker = tokio::spawn(async move { workspace::poll(&app).await });
    tokio::time::timeout(Duration::from_secs(4), async {
        while f.app.monitor.lock().await.info()["last_decision"]["delivery"] != "pending" {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    display(&f.shared, screen(A, "乙: 起床了吗", SECOND, &rows), None);
    assert!(worker.await.unwrap().is_err());
    workspace::poll(&f.app).await.unwrap();
    let decisions = f.app.store.decisions(A.into()).await.unwrap();
    assert_eq!(decisions["items"][0]["delivery"], "cancelled");
    assert_eq!(f.requests.lock().unwrap().len(), 1);
    assert!(f.shared.lock().unwrap().actions.is_empty());
    f.server.abort();
}

#[tokio::test]
async fn two_observed_mentions_bind_different_senders_to_two_confirmed_echoes_once() {
    use crate::workspace;
    let f = monitor_fixture().await;
    f.app
        .store
        .save_rules(&[merging(A, 2000, 5)])
        .await
        .unwrap();
    let a = "@小风\u{2005}在吗";
    let b = "＠小风\u{2005}几点下班";
    display(&f.shared, screen(A, FIRST, SECOND, &["好的"]), None);
    workspace::poll(&f.app).await.unwrap();
    display(
        &f.shared,
        screen(A, &format!("甲: {a}"), SECOND, &["好的", a]),
        None,
    );
    workspace::poll(&f.app).await.unwrap();
    assert!(f.requests.lock().unwrap().is_empty());
    display(
        &f.shared,
        screen(A, &format!("乙: {b}"), SECOND, &["好的", a, b]),
        None,
    );
    workspace::poll(&f.app).await.unwrap();
    for _ in 0..3 {
        workspace::poll(&f.app).await.unwrap();
    }
    let decisions = f.app.store.decisions(A.into()).await.unwrap();
    let items = decisions["items"].as_array().unwrap();
    assert_eq!(items.len(), 2, "{decisions}");
    for (i, (sender, question)) in [("乙", b), ("甲", a)].into_iter().enumerate() {
        assert_eq!(items[i]["lane"], "direct");
        assert_eq!(items[i]["self_mention"], true);
        assert_eq!(items[i]["sender"], sender);
        assert_eq!(items[i]["parts"], json!([question]));
        assert_eq!(items[i]["quote_target"], sender);
        assert_eq!(items[i]["delivery"], "confirmed");
    }
    let counts = f.app.store.summary().await.unwrap();
    assert_eq!(counts["received"], 2);
    assert_eq!(counts["sent"], 2);
    assert_eq!(counts["drafts"], 2);
    assert_ne!(counts["items"][0]["id"], counts["items"][1]["id"]);
    assert_eq!(f.requests.lock().unwrap().len(), 2);
    let state = f.shared.lock().unwrap();
    assert_eq!(
        state
            .actions
            .iter()
            .map(|v| v["name"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["click", "click", "type", "key", "click", "click", "type", "key"]
    );
    f.server.abort();
}

// A virtual monotonic clock drives the real scheduler. Age only this fixture's
// temporary SQLite records so the planner also sees realistic turn intervals.
struct Timeline {
    start: std::time::Instant,
    at_ms: u64,
}
impl Timeline {
    async fn poll(&mut self, f: &MonitorFixture, at_ms: u64, line: Option<&str>) -> Value {
        let advance = at_ms / 1000 - self.at_ms / 1000;
        if advance > 0 {
            let path = f._tmp.path().join("workspace/workspace.sqlite3");
            let db = rusqlite::Connection::open_with_flags(
                path,
                rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE,
            )
            .unwrap();
            for table in ["records", "deliveries", "decisions"] {
                db.execute(&format!("UPDATE {table} SET at=at-?1"), [advance])
                    .unwrap();
            }
        }
        self.at_ms = at_ms;
        if let Some(body) = line {
            let previous = f.app.desktop.snapshot().await.unwrap();
            let mut rows = previous["messages"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v["text"].as_str().unwrap())
                .collect::<Vec<_>>();
            rows.push(body);
            display(
                &f.shared,
                screen(
                    A,
                    &format!("松: {body}"),
                    SECOND,
                    &rows[rows.len().saturating_sub(6)..],
                ),
                None,
            );
        }
        f.app
            .monitor
            .lock()
            .await
            .set_clock(self.start + std::time::Duration::from_millis(at_ms));
        crate::workspace::poll(&f.app).await.unwrap();
        f.app.monitor.lock().await.merge_feed()
    }
}

#[tokio::test]
async fn adaptive_timeline_at_task_in_four_parts_followup_then_close() {
    let f = monitor_with_responder(|request, n| {
        let system = request["messages"][0]["content"].as_str().unwrap_or_default();
        if system.contains("只判断") || system.contains("addressee") {
            return json!({"decision":"reply","confidence":0.96,"topic":"new","addressee":"assistant"}).to_string();
        }
        match n {
            0 => "刚才在看书",
            1 => "四组每组两人，可以让各组依次轮换。",
            _ => "周末跳过，只在工作日轮换。",
        }.into()
    }).await;
    let rule = Rule {
        self_name: "林苇".into(),
        policy: json!({
            "merge_enabled":true,"adaptive_merge":true,"learn_intervals":true,
            "merge_max_wait_ms":15000,"merge_max_messages":8,
            "merge_wait_ms":1800,"merge_direct_ms":800,"merge_mention_ms":4000,"merge_task_ms":5000,
            "session_enabled":true,"task_enabled":true,"cross_topic":true,"implicit_semantic":true,
            "followup_seconds":120,"session_seconds":180,"pending_seconds":300,"task_seconds":600,
            "send_delay_min_seconds":0,"send_delay_max_seconds":0,"dynamic_delay":false
        }),
        ..merging(A, 1800, 8)
    };
    f.app.store.save_rules(&[rule]).await.unwrap();
    display(&f.shared, screen(A, FIRST, SECOND, &["好的"]), None);
    crate::workspace::poll(&f.app).await.unwrap();
    let mut t = Timeline {
        start: std::time::Instant::now(),
        at_ms: 0,
    };
    let direct = "@林苇\u{2005}最近怎么样";
    let feed = t.poll(&f, 0, Some(direct)).await;
    assert_eq!(feed["items"][0]["remaining_ms"], 800, "{feed}");
    assert!(!feed.to_string().contains("林苇"));
    t.poll(&f, 799, None).await;
    assert!(f.requests.lock().unwrap().is_empty());
    let feed = t.poll(&f, 800, None).await;
    assert!(
        feed["versions"][A]
            .as_str()
            .is_some_and(|v| v.ends_with("|confirmed|reply")),
        "{feed}"
    );
    let parts = [
        "我想制作一份轮转任务表",
        "我们一共有四组",
        "每组两名",
        "还要尽量公平轮换",
    ];
    for (i, at) in [10000, 13000, 17000, 20000].into_iter().enumerate() {
        let feed = t.poll(&f, at, Some(parts[i])).await;
        let item = &feed["items"][0];
        assert_eq!(item["chat"], A, "{feed}");
        assert_eq!(item["parts"], i + 1, "{feed}");
        assert_eq!(item["remaining_ms"], 5000, "{feed}");
        assert_eq!(item["elapsed_ms"], at - 10000);
        assert!(!feed.to_string().contains(parts[i]));
    }
    t.poll(&f, 24999, None).await;
    assert_eq!(f.requests.lock().unwrap().len(), 1);
    let feed = t.poll(&f, 25000, None).await;
    assert!(feed["items"].as_array().unwrap().is_empty());
    assert_eq!(
        f.app.store.summary().await.unwrap()["sent"],
        2,
        "{}",
        f.app.store.decisions(A.into()).await.unwrap()
    );
    for (at, line) in [(120000, "那如果周末休息呢？"), (142000, "知道了，谢谢")] {
        let feed = t.poll(&f, at, Some(line)).await;
        let wait = feed["items"][0]["remaining_ms"].as_u64().unwrap();
        assert!((1800..=5000).contains(&wait), "{feed}");
        t.poll(&f, at + wait, None).await;
    }
    t.poll(&f, 150000, None).await;
    let decisions = f.app.store.decisions(A.into()).await.unwrap();
    let rows = decisions["items"].as_array().unwrap();
    assert_eq!(rows.len(), 4, "{decisions}");
    assert_eq!(rows[3]["lane"], "direct");
    assert_eq!(rows[3]["merge_target_ms"], 800);
    assert_eq!(rows[2]["parts"], json!(parts));
    assert_eq!(rows[2]["merge_wait_ms"], 15000);
    assert_eq!(rows[2]["merge_target_ms"], 5000);
    assert_eq!(rows[2]["lane"], "passive", "{decisions}");
    assert_eq!(rows[2]["task_goal"], parts[0], "{decisions}");
    assert_eq!(
        rows[2]["task_constraints"],
        json!(&parts[1..]),
        "{decisions}"
    );
    assert_eq!(rows[1]["task_goal"], parts[0], "{decisions}");
    assert_eq!(rows[1]["task_topic"], rows[2]["task_topic"]);
    assert_eq!(
        rows[1]["task_constraints"],
        json!([parts[1], parts[2], parts[3], "那如果周末休息呢？"]),
        "{decisions}"
    );
    assert_eq!(rows[1]["lane"], "passive", "{decisions}");
    assert_eq!(rows[0]["delivery"], "skipped", "{decisions}");
    assert!(
        rows[1..].iter().all(|r| r["delivery"] == "confirmed"),
        "{decisions}"
    );
    let totals = f.app.store.summary().await.unwrap();
    assert_eq!(totals["received"], 4);
    assert_eq!(totals["sent"], 3);
    assert_eq!(totals["drafts"], 3);
    assert_eq!(f.shared.lock().unwrap().actions.len(), 6);
    f.server.abort();
}

#[tokio::test]
async fn bare_address_waits_for_body_then_advances_only_its_own_room() {
    let (desktop, shared) = local().await;
    let rules = [merging(A, 1800, 8), merging(B, 1800, 8)];
    let mut scheduler = Scheduler::default();
    display(&shared, screen(A, FIRST, SECOND, &["好的"]), None);
    assert!(scheduler
        .next_turn(&desktop, &rules)
        .await
        .unwrap()
        .is_none());
    let start = std::time::Instant::now();
    let at = |ms| Some(start + std::time::Duration::from_millis(ms));
    scheduler.clock = at(0);
    let task = "[1条] \n松: 我想设计一份阅读计划";
    let bare = "@小风";
    display(
        &shared,
        screen(A, &format!("松: {bare}"), task, &["好的", bare]),
        None,
    );
    assert!(scheduler
        .next_turn(&desktop, &rules)
        .await
        .unwrap()
        .is_none());
    let remaining = |s: &Scheduler, chat: &str| {
        s.queue().iter().find(|v| v["chat"] == chat).unwrap()["remaining_ms"]
            .as_u64()
            .unwrap()
    };
    assert_eq!(remaining(&scheduler, A), 4000);
    assert_eq!(remaining(&scheduler, B), 5000);
    scheduler.clock = at(2900);
    let body = "读到哪里啦";
    display(
        &shared,
        screen(A, &format!("松: {body}"), task, &["好的", bare, body]),
        None,
    );
    assert!(scheduler
        .next_turn(&desktop, &rules)
        .await
        .unwrap()
        .is_none());
    assert_eq!(remaining(&scheduler, A), 800);
    assert_eq!(remaining(&scheduler, B), 2100);
    scheduler.clock = at(3700);
    let (rule, _, turns) = scheduler
        .next_turn(&desktop, &rules)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(rule.chat, A);
    assert_eq!(turns.len(), 1);
    assert_eq!(turns[0].newest["parts"], json!([bare, body]));
    assert_eq!(turns[0].newest["self_mention"], "小风");
    assert_eq!(turns[0].newest["merge_wait_ms"], 3700);
    assert_eq!(turns[0].newest["merge_target_ms"], 800);
    assert_eq!(remaining(&scheduler, B), 1300);
    assert!(shared.lock().unwrap().actions.is_empty());
}

#[tokio::test]
async fn single_rule_in_another_conversation_confirms_one_reply_without_replaying_unread_history() {
    use crate::workspace;
    let f = monitor_fixture().await;
    let rule = rules()[0].clone();
    let rules = std::slice::from_ref(&rule);
    f.app.store.save_rules(rules).await.unwrap();
    let old = "[1条] 甲: @小风 旧问题";
    let body = "@小风\u{2005}值班吗";
    display(&f.shared, screen(B, old, SECOND, &["早"]), None);
    workspace::poll(&f.app).await.unwrap();
    let frame = f.app.desktop.snapshot().await.unwrap();
    assert!(!f.app.monitor.lock().await.reserved(&frame, rules));
    assert!(f.shared.lock().unwrap().actions.is_empty());
    let fresh = screen(B, &format!("[2条] 甲: {body}"), SECOND, &["早"]);
    let seen = read(&fresh).summary();
    assert!(f.app.monitor.lock().await.reserved(&seen, rules));
    display(
        &f.shared,
        fresh,
        Some(screen(A, &format!("甲: {body}"), SECOND, &["旧问题", body])),
    );
    for _ in 0..3 {
        workspace::poll(&f.app).await.unwrap();
    }
    let decisions = f.app.store.decisions(A.into()).await.unwrap();
    let items = decisions["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["message"], body);
    assert_eq!(items[0]["lane"], "direct");
    assert_eq!(items[0]["delivery"], "confirmed");
    assert_eq!(f.requests.lock().unwrap().len(), 1);
    assert_eq!(f.shared.lock().unwrap().actions.len(), 3);
    f.server.abort();
}

#[tokio::test]
async fn a_verified_private_chat_or_empty_session_page_can_be_a_source_but_not_a_target() {
    let (driver, shared) = local().await;
    let rules = &rules()[..1];
    for empty in [false, true] {
        let mut scheduler = Scheduler::default();
        let source = |preview| {
            let mut frame = screen(B, preview, SECOND, &["早"]);
            let nodes = &mut frame["tree"]["children"];
            nodes[0] = control("label", B, Value::Null);
            if empty {
                for index in [0, 1, 2, 4] {
                    nodes[index]["states"]["showing"] = json!(false);
                }
                nodes[3]["children"][1]["states"]["selected"] = json!(false);
            }
            frame
        };
        display(&shared, source(FIRST), None);
        assert!(scheduler.next(&driver, rules).await.unwrap().is_none());
        display(
            &shared,
            source("[1条] 小禾: 新话题"),
            Some(screen(A, "小禾: 新话题", SECOND, &["好的", "新话题"])),
        );
        let (r, frame) = scheduler.next(&driver, rules).await.unwrap().unwrap();
        assert_eq!(r.chat, A);
        assert_eq!(frame["active"], A);
        assert_eq!(frame["group"], true);
        assert!(scheduler.next(&driver, rules).await.unwrap().is_none());
    }
    assert_eq!(shared.lock().unwrap().actions.len(), 2);
}

#[tokio::test]
async fn a_short_tab_change_and_manual_badge_clear_keep_the_verified_merge_window() {
    let (driver, shared) = local().await;
    let rules = [merging(A, 2000, 2)];
    let mut scheduler = Scheduler::default();
    let first = "@小风\u{2005}安排一下";
    display(&shared, screen(B, FIRST, SECOND, &["早"]), None);
    assert!(scheduler.next(&driver, &rules).await.unwrap().is_none());
    display(
        &shared,
        screen(B, &format!("[1条] 甲: {first}"), SECOND, &["早"]),
        None,
    );
    assert!(scheduler.next(&driver, &rules).await.unwrap().is_none());
    assert_eq!(scheduler.info()[A]["pending"], true);
    let mut transition = screen(B, FIRST, SECOND, &["早"]);
    transition["tree"]["children"] = json!([]);
    display(&shared, transition, None);
    assert!(scheduler.next(&driver, &rules).await.unwrap().is_none());
    let switched = screen(A, &format!("甲: {first}"), SECOND, &["好的", first]);
    display(&shared, switched, None);
    assert!(scheduler.next(&driver, &rules).await.unwrap().is_none());
    assert_eq!(scheduler.queue()[0]["parts"], 1);
    display(
        &shared,
        screen(A, "甲: 工作日轮换", SECOND, &["好的", first, "工作日轮换"]),
        None,
    );
    let (r, _, turns) = scheduler.next_turn(&driver, &rules).await.unwrap().unwrap();
    assert_eq!(r.chat, A);
    assert_eq!(turns[0].newest["parts"], json!([first, "工作日轮换"]));
    assert!(scheduler.next(&driver, &rules).await.unwrap().is_none());
    assert!(shared.lock().unwrap().actions.is_empty());
}

#[tokio::test]
async fn a_fresh_row_moved_above_the_old_sidebar_is_inspected_but_not_yesterdays_unread() {
    let (driver, shared) = local().await;
    let rules = &rules()[1..];
    let recent = chrono::Local::now().format("%H:%M").to_string();
    for time in ["昨天 09:18", recent.as_str()] {
        let mut scheduler = Scheduler::default();
        let mut old = screen(A, FIRST, SECOND, &["好的"]);
        old["tree"]["children"][3]["children"][1]["states"]["showing"] = json!(false);
        display(&shared, old, None);
        assert!(scheduler.next(&driver, rules).await.unwrap().is_none());
        let mut update = screen(A, FIRST, SECOND, &["好的"]);
        let rows = update["tree"]["children"][3]["children"]
            .as_array_mut()
            .unwrap();
        rows[1]["name"] = json!(format!("{B}\n[3条] 小叶: 新问题\n{time}"));
        rows.swap(0, 1);
        rows[0]["bounds"]["y"] = json!(80);
        rows[1]["bounds"]["y"] = json!(140);
        display(
            &shared,
            update,
            Some(screen(B, FIRST, "小叶: 新问题", &["旧消息", "新问题"])),
        );
        assert_eq!(
            scheduler.next(&driver, rules).await.unwrap().is_some(),
            time == recent
        );
        assert!(scheduler.next(&driver, rules).await.unwrap().is_none());
    }
    assert_eq!(shared.lock().unwrap().actions.len(), 1);
}

#[tokio::test]
async fn a_muted_group_needs_a_changed_named_preview_and_recent_clock_or_promotion() {
    let (driver, shared) = local().await;
    let rules = &rules()[1..];
    let recent = chrono::Local::now().format("%H:%M").to_string();
    for (time, promoted, preview, expected) in [
        ("昨天 09:18", false, "小叶: 你好", false),
        ("", false, "小叶: 你好", false),
        (&recent, true, SECOND, false),
        (&recent, true, "我: 你好", false),
        (&recent, true, "你好", false),
        (&recent, false, "小叶: 你好", true),
        ("", true, "小叶: 你好", true),
    ] {
        let mut scheduler = Scheduler::default();
        display(&shared, screen(A, FIRST, SECOND, &["好的"]), None);
        assert!(scheduler.next(&driver, rules).await.unwrap().is_none());
        let mut update = screen(A, FIRST, SECOND, &["好的"]);
        let rows = update["tree"]["children"][3]["children"]
            .as_array_mut()
            .unwrap();
        rows[1]["name"] = json!(format!("{B}\n{preview}\n{time}"));
        if promoted {
            rows.swap(0, 1);
            rows[0]["bounds"]["y"] = json!(80);
            rows[1]["bounds"]["y"] = json!(140);
        }
        display(
            &shared,
            update,
            Some(screen(B, FIRST, "小叶: 你好", &["早", "你好"])),
        );
        assert_eq!(
            scheduler.next(&driver, rules).await.unwrap().is_some(),
            expected
        );
        assert!(scheduler.next(&driver, rules).await.unwrap().is_none());
    }
    assert_eq!(shared.lock().unwrap().actions.len(), 2);
}

#[tokio::test]
async fn a_failed_target_inspection_does_not_discard_another_rooms_pending_turn() {
    let (driver, shared) = local().await;
    let rules = rules();
    let mut scheduler = Scheduler::default();
    display(&shared, screen(A, FIRST, SECOND, &["好的"]), None);
    assert!(scheduler.next(&driver, &rules).await.unwrap().is_none());
    let first = "小禾: 自然提问";
    let second = "小叶: @小风\u{2005}优先提问";
    let mut blocked = screen(B, first, second, &["早", "@小风\u{2005}优先提问"]);
    blocked["tree"]["children"][1]["text"] = json!("用户草稿");
    let source = screen(A, first, &format!("[1条] {second}"), &["好的", "自然提问"]);
    display(&shared, source.clone(), Some(blocked));
    assert!(scheduler.next(&driver, &rules).await.is_err());
    assert_eq!(scheduler.info()[A]["pending"], true);
    display(&shared, source, None);
    let (r, _) = scheduler.next(&driver, &rules).await.unwrap().unwrap();
    assert_eq!(r.chat, A);
    assert!(scheduler.next(&driver, &rules).await.unwrap().is_none());
    assert_eq!(shared.lock().unwrap().actions.len(), 1);
}

#[tokio::test]
async fn duplicate_first_quote_does_not_drop_another_identifiable_mention() {
    use crate::workspace;
    let f = monitor_fixture().await;
    f.app
        .store
        .save_rules(&[merging(A, 2000, 5)])
        .await
        .unwrap();
    let a = "@小风 在吗";
    let b = "＠小风 几点下班";
    display(&f.shared, screen(A, FIRST, SECOND, &[a, "好的"]), None);
    workspace::poll(&f.app).await.unwrap();
    display(
        &f.shared,
        screen(A, &format!("甲: {a}"), SECOND, &[a, "好的", a]),
        None,
    );
    workspace::poll(&f.app).await.unwrap();
    display(
        &f.shared,
        screen(A, &format!("乙: {b}"), SECOND, &[a, "好的", a, b]),
        None,
    );
    assert_eq!(
        workspace::poll(&f.app).await.unwrap_err(),
        crate::desktop::AMBIGUOUS_QUOTE
    );
    let history = f.app.store.decisions(A.into()).await.unwrap();
    let items = &history["items"];
    assert_eq!(items[0]["quote_target"], "乙");
    assert_eq!(items[0]["delivery"], "confirmed");
    assert_eq!(items[1]["quote_target"], "甲");
    assert_eq!(items[1]["delivery"], "cancelled");
    assert_eq!(f.app.store.summary().await.unwrap()["sent"], 1);
    f.server.abort();
}

#[tokio::test]
async fn repeated_direct_after_our_confirmed_echo_is_a_new_question() {
    use crate::workspace;
    let f = monitor_fixture().await;
    let mut r = rules()[0].clone();
    r.policy = json!({"merge_enabled":false,"send_delay_min_seconds":0,"send_delay_max_seconds":0});
    f.app.store.save_rules(&[r]).await.unwrap();
    let line = "@小风 在吗";
    display(&f.shared, screen(A, FIRST, SECOND, &["好的"]), None);
    workspace::poll(&f.app).await.unwrap();
    for round in 0..2 {
        let rows = if round == 0 {
            vec!["好的", line]
        } else {
            vec!["好的", line, "模拟答复", line]
        };
        display(
            &f.shared,
            screen(A, &format!("甲: {line}"), SECOND, &rows),
            None,
        );
        workspace::poll(&f.app).await.unwrap();
        workspace::poll(&f.app).await.unwrap();
    }
    let items = f.app.store.decisions(A.into()).await.unwrap();
    assert_eq!(items["items"].as_array().unwrap().len(), 2, "{items}");
    assert_eq!(f.app.store.summary().await.unwrap()["sent"], 2);
    f.server.abort();
}
