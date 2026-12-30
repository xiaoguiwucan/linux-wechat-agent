use super::*;
use crate::store::Rule;

const CALL: &str = "@青禾3号\u{2005}下周活动安排敲定了吗";
const QUOTED: &str = "现在进度呢？\n引用 青禾3号 的消息 : 刚开始做";
const QUESTION: &str = "现在进度呢？";

#[tokio::test]
async fn direct_native_quote_of_bot_uses_actual_speaker_and_only_their_question() {
    let (driver, shared) = local().await;
    let (data, rule) = sample(&["前文", QUOTED, "其他人的话"], "其他人的话");
    shared.lock().unwrap().tree = data;
    let mut frame = driver.snapshot().await.unwrap();
    assert_eq!(frame["messages"][1]["quote_text"], "刚开始做");
    driver.attest_mentions(&mut frame, &rule, 2).await;
    assert_eq!(frame["verified_authors"], json!({"1":"甲"}));
    assert_eq!(frame["messages"][1]["text"], QUESTION);
    let q = Quote {
        sender: "甲".into(),
        text: QUESTION.into(),
    };
    let revision = crate::workspace::revision(&frame);
    let out = driver
        .send_bound(&rule.chat, "还在调试", &revision, Some(&q))
        .await
        .unwrap();
    assert_eq!(out["confirmed_by"], "native_quote_echo");
    let state = shared.lock().unwrap();
    let typed = state
        .actions
        .iter()
        .filter(|v| v["name"] == "type")
        .collect::<Vec<_>>();
    assert_eq!(typed.len(), 1);
    assert_eq!(typed[0]["arguments"]["text"], "还在调试");
    assert_eq!(
        state
            .actions
            .iter()
            .filter(|v| v["arguments"]["keys"] == "Return")
            .count(),
        1
    );
}

#[tokio::test]
async fn never_open_another_speakers_quote_or_unstructured_label() {
    let (driver, shared) = local().await;
    for body in [
        "听到了\n引用 别人 的消息 : @青禾3号\u{2005} 在吗",
        "还好\n引用 青禾3号同名 的消息 : 正文",
        "未核验\n引用  青禾3号 的消息 : 不合法",
        "引用 青禾3号 的消息 : 只有文字",
    ] {
        let (data, rule) = sample(&[body, "末行"], "末行");
        shared.lock().unwrap().tree = data;
        let mut frame = driver.snapshot().await.unwrap();
        driver.attest_mentions(&mut frame, &rule, 2).await;
        assert!(frame["verified_authors"].is_null());
    }
    assert!(shared.lock().unwrap().actions.is_empty());
}

#[test]
fn native_card_requires_the_right_outer_author_and_unchanged_inner_quote() {
    let (data, _) = sample(&[QUOTED, "后文"], "后文");
    let before = read(&data);
    let q = Quote {
        sender: "甲".into(),
        text: QUESTION.into(),
    };
    let mut changed = data.clone();
    changed["tree"]["children"][4]["children"][0]["name"] =
        json!(QUOTED.replace("刚开始做", "改了"));
    assert!(before.quote_point(&changed, &q).is_err());
    let card = |label: &str| {
        let mut d = data.clone();
        let children = d["tree"]["children"].as_array_mut().unwrap();
        children.push(control("invalid", label, geometry(300, 688, 100, 24)));
        children.push(control(
            "button",
            "删除引用消息",
            geometry(404, 688, 16, 16),
        ));
        read(&d)
    };
    for label in [
        format!("引用 甲 的消息 : {QUESTION}"),
        format!("引用 甲 的消息 ： {QUOTED}"),
    ] {
        let f = card(&label);
        assert!(f.empty_card(&q));
        assert_eq!(f.author_of_card(QUESTION).as_deref(), Some("甲"));
    }
    let wrong = card(&format!("引用 乙 的消息 : {QUOTED}"));
    assert!(!wrong.empty_card(&q));
    let changed = card(&format!(
        "引用 甲 的消息 : {}",
        QUOTED.replace("刚开始做", "伪造")
    ));
    assert!(!changed.empty_card(&q));
    assert!(changed.author_of_card(QUESTION).is_none());
}

#[test]
fn nested_echo_needs_unchanged_layers_and_named_self_preview() {
    let q = Quote {
        sender: "甲".into(),
        text: QUESTION.into(),
    };
    let (data, _) = sample(&[QUOTED, "后文"], "后文");
    let before = read(&data);
    for (who, author, inner) in [
        ("乙", "甲", QUOTED),
        ("我", "丙", QUOTED),
        ("我", "甲", "现在进度呢？\n引用 别人 的消息 : 刚开始做"),
    ] {
        let raw = format!("还在调试\n引用 {author} 的消息 : {inner}");
        let (mut live, _) = sample(&[QUOTED, "后文", &raw], "还在调试");
        live["tree"]["children"][3]["children"][0]["name"] =
            json!(format!("演练甲群\n{who}：还在调试\n20:10"));
        assert!(matches!(
            read(&live).text_echo(&before, "还在调试", Some(&q)),
            Echo::Conflict
        ));
    }
}

#[test]
fn quotation_snippets_are_internal_to_main_and_detached_windows() {
    let (data, _) = sample(&[QUOTED], QUOTED);
    let mut frame = read(&data).summary();
    assert_eq!(frame["messages"][0]["quote_text"], "刚开始做");
    frame["detached"] = json!([frame.clone()]);
    let public = crate::workspace::annotated(frame);
    assert_eq!(public["messages"][0]["text"], QUESTION);
    assert_eq!(public["messages"][0]["quoted_target"], "青禾3号");
    assert!(!public.to_string().contains("刚开始做"));
    assert!(!public.to_string().contains("quote_text"));
}
fn sample(rows: &[&str], tail: &str) -> (Value, Rule) {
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
    let mut data = payload();
    data["tree"]["children"][3]["children"][0]["name"] =
        json!(format!("演练甲群\n小禾: {tail}\n{time}"));
    data["tree"]["children"][4]["children"] = Value::Array(
        rows.iter()
            .enumerate()
            .map(|(i, t)| item(t, 80 + (i as i32) * 80, 80))
            .collect(),
    );
    let r = Rule {
        chat: "演练甲群".into(),
        self_name: "青禾3号".into(),
        mode: "auto".into(),
        ..Default::default()
    };
    (data, r)
}

#[tokio::test]
async fn mention_displaced_by_other_speakers_reads_only_its_card_once() {
    let (driver, shared) = local().await;
    let (data, rule) = sample(
        &[
            "没事",
            CALL,
            "好的收到\n引用 路人 的消息 : 一句旧话",
            "又在忙活动了？",
        ],
        "又在忙活动了？",
    );
    shared.lock().unwrap().tree = data;
    let mut frame = driver.snapshot().await.unwrap();
    let rows = frame["messages"].clone();
    assert_eq!(rows[3]["sender"], "小禾");
    driver.attest_mentions(&mut frame, &rule, 2).await;
    {
        let _busy = driver.lock.write().await;
        driver.attest_mentions(&mut frame, &rule, 3).await;
    }
    assert!(shared.lock().unwrap().actions.is_empty());
    driver.attest_mentions(&mut frame, &rule, 3).await;
    assert_eq!(frame["verified_authors"], json!({"1":"甲"}));
    assert_eq!(frame["messages"], rows);
    driver.attest_mentions(&mut frame, &rule, 3).await;
    assert_eq!(driver.snapshot().await.unwrap()["draft"], false);
    let state = shared.lock().unwrap();
    assert_eq!(state.actions.len(), 3);
    assert!(state.actions.iter().all(|a| a["name"] == "click"));
    assert!(state.selected_quote.is_none());
}
#[tokio::test]
async fn no_author_from_old_ambiguous_quoted_or_unsafe_mentions() {
    let (driver, shared) = local().await;
    let (data, rule) = sample(&[CALL, "今天"], "今天");
    shared.lock().unwrap().tree = data;
    let frame = driver.snapshot().await.unwrap();
    for (path, v) in [
        ("/window_id", json!(67)),
        ("/members", json!(9)),
        ("/active", json!("别群")),
        ("/draft", json!(true)),
        ("/panel_open", json!(true)),
        ("/popup", json!(true)),
        ("/searching", json!(true)),
        ("/verified", json!(false)),
        ("/messages/0/own", json!(true)),
        ("/messages/0/sender", json!("别人")),
        ("/messages/1/time", json!("昨天 20:16")),
        ("/messages/0/text", json!("@青禾3号同名 在吗")),
        ("/messages/0/text", json!("@青禾3号 在吗 @乙")),
        ("/messages/1/text", json!(CALL)),
    ] {
        let mut other = frame.clone();
        *other.pointer_mut(path).unwrap() = v;
        driver.attest_mentions(&mut other, &rule, 2).await;
        assert!(other["verified_authors"].is_null());
    }
    let mut other = frame.clone();
    other["desktop_read_only"] = json!(true);
    driver.attest_mentions(&mut other, &rule, 2).await;
    other["desktop_read_only"] = json!(false);
    other["messages"][0]["quoted_target"] = json!("乙");
    driver.attest_mentions(&mut other, &rule, 2).await;
    assert!(other["verified_authors"].is_null());
    assert!(shared.lock().unwrap().actions.is_empty());
}
#[tokio::test]
async fn closing_the_card_must_restore_the_same_transcript() {
    let (driver, shared) = local().await;
    let (data, rule) = sample(&["@青禾3号\u{2005}还有多久", "今天"], "今天");
    let (changed, _) = sample(
        &["@青禾3号\u{2005}还有多久", "今天", "新的一条"],
        "新的一条",
    );
    {
        let mut s = shared.lock().unwrap();
        s.tree = data;
        s.on_select = Some(changed);
    }
    let mut frame = driver.snapshot().await.unwrap();
    driver.attest_mentions(&mut frame, &rule, 2).await;
    assert!(frame["verified_authors"].is_null());
    let state = shared.lock().unwrap();
    assert!(state.selected_quote.is_none());
    assert_eq!(state.actions.len(), 3);
}
#[tokio::test]
async fn existing_text_before_photo_path_remains_single_use() {
    let (driver, shared) = local().await;
    let (data, rule) = sample(&["@青禾3号\u{2005}看看这个", "图片"], "[图片]");
    shared.lock().unwrap().tree = data;
    let mut frame = driver
        .poll_rooms(std::slice::from_ref(&rule))
        .await
        .unwrap();
    assert_eq!(frame["verified_authors"], json!({"0":"甲"}));
    driver.attest_mentions(&mut frame, &rule, 2).await;
    let state = shared.lock().unwrap();
    assert!(state.selected_quote.is_none());
    assert_eq!(state.actions.len(), 3);
}

#[tokio::test]
async fn card_may_crop_the_top_only_until_it_is_removed() {
    let (driver, shared) = local().await;
    let (data, rule) = sample(&["上一条", "@青禾3号\u{2005}明天几点", "晚点见"], "晚点见");
    {
        let mut s = shared.lock().unwrap();
        s.tree = data.clone();
        s.crop_quote = true;
        s.on_select = Some(data);
    }
    let mut frame = driver.snapshot().await.unwrap();
    driver.attest_mentions(&mut frame, &rule, 2).await;
    assert_eq!(frame["verified_authors"], json!({"1":"甲"}));
    let state = shared.lock().unwrap();
    assert!(state.selected_quote.is_none());
    assert_eq!(state.actions.len(), 3);
}
