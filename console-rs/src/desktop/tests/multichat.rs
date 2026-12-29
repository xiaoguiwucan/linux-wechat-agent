//! Poll the real desktop client against synthetic Qt trees served on loopback.
use super::*;
use crate::{multichat::Scheduler, store::Rule};

const A: &str = "演练甲群";
const B: &str = "演练乙群";
const FIRST: &str = "小禾: 好的";
const SECOND: &str = "小叶: 早";

fn rules() -> [Rule; 2] {
    [A, B].map(|chat| Rule {
        chat: chat.to_owned(),
        strategy: "persona".into(),
        mode: "auto".into(),
        self_name: "小风".into(),
        ..Rule::default()
    })
}

fn screen(active: &str, first: &str, second: &str, bodies: &[&str]) -> Value {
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

fn display(shared: &Shared, frame: Value, after_click: Option<Value>) {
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
