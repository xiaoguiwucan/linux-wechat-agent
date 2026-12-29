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
        policy: json!({"merge_enabled":false}),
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
        ["type", "key", "type", "key"]
    );
    f.server.abort();
}
