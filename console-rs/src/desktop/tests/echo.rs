//! Synthetic frames served by the same loopback test driver as send_bound.
use super::*;
use axum::http::StatusCode;

pub(super) async fn tree(State(s): State<Shared>) -> Result<Json<Value>, StatusCode> {
    let mut fake = s.lock().unwrap();
    if fake
        .actions
        .last()
        .is_some_and(|v| v["arguments"]["keys"] == "Return")
    {
        match fake.after_return.pop_front() {
            Some(None) => return Err(StatusCode::SERVICE_UNAVAILABLE),
            Some(Some(tree)) => fake.tree = tree,
            None => {}
        }
    }
    Ok(Json(fake.tree.clone()))
}

const GROUP: &str = "演练甲群";
const BODY: &str = "没忙啥";
const CARD: &str = "没忙啥\n引用 小禾 的消息 : 好的";

fn incoming(rows: &[&str], preview: &str) -> Value {
    let mut data = payload();
    data["tree"]["children"][3]["children"][0]["name"] =
        json!(format!("{GROUP}\n{preview}\n18:08"));
    let list = data["tree"]["children"][4]["children"]
        .as_array_mut()
        .unwrap();
    *list = rows
        .iter()
        .enumerate()
        .map(|(i, text)| item(text, 80 + i as i32 * 75, 75))
        .collect();
    data
}

fn quote() -> Quote {
    Quote {
        sender: "小禾".to_owned(),
        text: "好的".to_owned(),
    }
}

fn trailing(text: &str) -> Value {
    // The viewport has scrolled, hiding the original first line.
    incoming(
        &["09:15", "好的", text, "图片", "看看这是啥"],
        "小禾：看看这是啥",
    )
}

#[tokio::test]
async fn initial_body_without_its_quote_waits_for_the_card_but_never_retypes() {
    let (driver, shared) = local().await;
    shared.lock().unwrap().after_return = [Some(trailing(BODY)), Some(trailing(CARD))].into();
    let revision = crate::workspace::revision(&driver.snapshot().await.unwrap());
    let out = driver
        .send_bound(GROUP, BODY, &revision, Some(&quote()))
        .await
        .unwrap();
    assert_eq!(out["confirmed_by"], "native_quote_echo");
    one_submit(&shared);
}

#[tokio::test]
async fn an_explicitly_conflicting_card_stays_unconfirmed_even_if_it_disappears() {
    let (driver, shared) = local().await;
    shared.lock().unwrap().after_return = [
        Some(trailing("没忙啥\n引用 另一位 的消息 : 好的")),
        Some(trailing(CARD)),
    ]
    .into();
    let revision = crate::workspace::revision(&driver.snapshot().await.unwrap());
    let out = driver
        .send_bound(GROUP, BODY, &revision, Some(&quote()))
        .await
        .unwrap();
    assert_eq!(out["uncertain"], true);
    assert!(out.get("_receipt_probe").is_none());
    one_submit(&shared);
}

fn one_submit(shared: &Shared) {
    let state = shared.lock().unwrap();
    assert_eq!(
        state.actions.iter().filter(|v| v["name"] == "type").count(),
        1
    );
    assert_eq!(
        state.actions.iter().filter(|v| v["name"] == "key").count(),
        1
    );
    assert_eq!(state.actions.last().unwrap()["arguments"]["keys"], "Return");
}

#[tokio::test]
async fn transient_get_then_immediate_picture_and_question_never_replays_return() {
    for (text, q) in [(BODY, None), (CARD, Some(quote()))] {
        let (driver, shared) = local().await;
        shared.lock().unwrap().after_return = [None, Some(trailing(text))].into();
        let revision = crate::workspace::revision(&driver.snapshot().await.unwrap());
        let out = driver
            .send_bound(GROUP, BODY, &revision, q.as_ref())
            .await
            .unwrap();
        assert_eq!(out["confirmed"], true, "{out}");
        assert_eq!(out["echo_trailing_rows"], 2);
        assert_eq!(
            out["confirmed_by"],
            if q.is_some() {
                "native_quote_echo"
            } else {
                "desktop_echo"
            }
        );
        assert!(out["echo_revision"].is_null());
        assert_eq!(
            driver.snapshot().await.unwrap()["messages"][4]["text"],
            "看看这是啥"
        );
        one_submit(&shared);
    }
}

#[tokio::test]
async fn known_other_sender_or_changed_room_cannot_be_forgotten_on_a_later_snapshot() {
    let mut changed = trailing(BODY);
    changed["tree"]["children"][0]["name"] = json!("演练甲群(9)");
    changed["tree"]["children"][0]["children"][1]["name"] = json!("(9)");
    for conflict in [incoming(&["好的", BODY], "小禾：没忙啥"), changed] {
        let (driver, shared) = local().await;
        shared.lock().unwrap().after_return = [Some(conflict), Some(trailing(BODY))].into();
        let revision = crate::workspace::revision(&driver.snapshot().await.unwrap());
        let out = driver
            .send_bound(GROUP, BODY, &revision, None)
            .await
            .unwrap();
        assert_eq!(out["uncertain"], true, "{out}");
        assert!(out.get("_receipt_probe").is_none());
        assert_eq!(shared.lock().unwrap().after_return.len(), 1);
        one_submit(&shared);
    }
}

#[tokio::test]
async fn late_quoted_readback_is_single_use_scoped_and_get_only() {
    let (driver, shared) = local().await;
    shared.lock().unwrap().after_return =
        [None, None, None, None, None, None, Some(trailing(CARD))].into();
    let revision = crate::workspace::revision(&driver.snapshot().await.unwrap());
    let out = driver
        .send_bound(GROUP, BODY, &revision, Some(&quote()))
        .await
        .unwrap();
    assert_eq!(out["uncertain"], true, "{out}");
    assert!(out.get("window_id").is_none());
    assert!(!out.to_string().contains(BODY));
    let token = out["_receipt_probe"].as_u64().unwrap();
    assert_eq!(
        driver.recheck_echo("其他群", token).await.unwrap(),
        Some(false)
    );
    assert_eq!(
        driver.recheck_echo(GROUP, token + 1).await.unwrap(),
        Some(false)
    );
    assert_eq!(driver.recheck_echo(GROUP, token).await.unwrap(), None);
    let (a, b) = tokio::join!(
        driver.recheck_echo(GROUP, token),
        driver.recheck_echo(GROUP, token)
    );
    let results = [a.unwrap(), b.unwrap()];
    assert!(results.contains(&Some(true)) && results.contains(&Some(false)));
    assert_eq!(
        driver.recheck_echo(GROUP, token).await.unwrap(),
        Some(false)
    );
    one_submit(&shared);
}

#[tokio::test]
async fn late_conflict_is_terminal_even_if_next_frame_would_match() {
    let (driver, shared) = local().await;
    let client = driver.endpoint().unwrap();
    let token = client
        .probes
        .keep(GROUP, read(&payload()), BODY, Some(&quote()));
    assert_eq!(driver.recheck_echo(GROUP, token).await.unwrap(), None);
    shared.lock().unwrap().tree = trailing("没忙啥\n引用 另一个人 的消息 : 好的");
    assert_eq!(
        driver.recheck_echo(GROUP, token).await.unwrap(),
        Some(false)
    );
    shared.lock().unwrap().tree = trailing(CARD);
    assert_eq!(
        driver.recheck_echo(GROUP, token).await.unwrap(),
        Some(false)
    );
    assert!(shared.lock().unwrap().actions.is_empty());
}

#[tokio::test]
async fn later_submission_invalidates_previous_probe_even_for_identical_reply() {
    let (driver, shared) = local().await;
    let client = driver.endpoint().unwrap();
    let old = client.probes.keep(GROUP, read(&payload()), BODY, None);
    let new = client.probes.keep(GROUP, read(&payload()), BODY, None);
    assert_eq!(driver.recheck_echo(GROUP, old).await.unwrap(), Some(false));
    assert_eq!(driver.recheck_echo(GROUP, new).await.unwrap(), None);
    let out = driver.send(GROUP, BODY).await.unwrap();
    assert_eq!(out["confirmed"], true);
    assert!(out["echo_revision"].is_string());
    assert_eq!(out["echo_trailing_rows"], 0);
    assert_eq!(driver.recheck_echo(GROUP, new).await.unwrap(), Some(false));
    one_submit(&shared);
}

#[test]
fn quote_and_answer_must_share_one_exact_row() {
    let before = read(&payload());
    for rows in [
        vec!["好的", BODY, "另一句\n引用 小禾 的消息 : 好的"],
        vec!["好的", "没忙啥\n引用 小禾 的消息 : 不是这句", "图片"],
        vec!["好的", "没忙啥\n引用 其他人 的消息 : 好的", "图片"],
        vec!["好的", CARD, BODY],
    ] {
        let after = read(&incoming(&rows, ""));
        assert!(!matches!(
            after.text_echo(&before, BODY, Some(&quote())),
            Echo::Confirmed { .. }
        ));
    }
    assert!(matches!(
        read(&trailing(CARD)).text_echo(&before, BODY, None),
        Echo::Conflict
    ));
}

#[test]
fn stale_replaced_duplicate_or_unrelated_rows_do_not_acknowledge() {
    let before = read(&incoming(&[BODY, "原始请求", "好的"], "小禾：好的"));
    for rows in [
        vec![BODY, "原始请求", "好的"],
        vec![BODY, "原始请求", "新的问题", BODY],
        vec![BODY, "改动", "好的", BODY],
        vec!["好的", "别人先说话", BODY],
        vec!["好的", BODY, "图片", BODY],
        vec![BODY, "图片", "看看这是啥"],
    ] {
        let after = read(&incoming(&rows, ""));
        assert!(
            !matches!(after.text_echo(&before, BODY, None), Echo::Confirmed { .. }),
            "{rows:?}"
        );
    }
    let repeated = read(&incoming(&["好的", "其他", "好的"], ""));
    let cropped = read(&incoming(&["好的", BODY, "图片"], ""));
    assert!(!matches!(
        cropped.text_echo(&repeated, BODY, None),
        Echo::Confirmed { .. }
    ));
}

#[test]
fn detached_window_identity_and_unmodified_history_are_required() {
    let (d, main, child) = muted_room();
    let main = Frame::parse(Window::parse(&d).unwrap(), &main).unwrap();
    let pin = main.window.room(&d, GROUP).unwrap().unwrap();
    let project = |tree: &Value| {
        Frame::project(pin.clone(), tree, Some(main.session(GROUP).unwrap())).unwrap()
    };
    let before = project(&child);
    let mut after_data = child;
    after_data["tree"]["children"][3]["children"] =
        trailing(BODY)["tree"]["children"][4]["children"].clone();
    let mut after = project(&after_data);
    assert!(matches!(
        after.text_echo(&before, BODY, None),
        Echo::Confirmed { trailing: 2 }
    ));
    after.window.id += 1;
    assert!(matches!(
        after.text_echo(&before, BODY, None),
        Echo::Conflict
    ));
    after_data["tree"]["children"][3]["children"][0]["name"] = json!("已替换");
    assert!(!matches!(
        project(&after_data).text_echo(&before, BODY, None),
        Echo::Confirmed { .. }
    ));
}

#[test]
fn original_photo_label_may_change_when_no_longer_the_sidebar_preview() {
    let before = read(&incoming(&["原始请求", "图片"], "小禾：[图片]"));
    let after = read(&incoming(&["原始请求", "图片", BODY], "我：没忙啥"));
    assert!(matches!(
        after.text_echo(&before, BODY, None),
        Echo::Confirmed { trailing: 0 }
    ));
}

// Let the independent reader witness a named row between the one Return
// and the first readback. The writer sees only the later Qt projection.
async fn send_with_witness(samples: &[Frame], lose_readbacks: bool) -> (Value, bool) {
    let (driver, shared) = local().await;
    let revision = crate::workspace::revision(&driver.snapshot().await.unwrap());
    shared.lock().unwrap().after_return = if lose_readbacks {
        [None, None, None, None, None].into()
    } else {
        [Some(trailing(BODY))].into()
    };
    let watch = EchoWatch::default();
    let sample = async {
        loop {
            let submitted = shared
                .lock()
                .unwrap()
                .actions
                .last()
                .is_some_and(|a| a["arguments"]["keys"] == "Return");
            if submitted {
                for frame in samples {
                    watch.observe(frame, BODY);
                }
                break;
            }
            tokio::task::yield_now().await;
        }
    };
    let send = driver.send_watched(GROUP, BODY, &revision, None, &watch);
    let (receipt, witnessed) =
        tokio::join!(send, tokio::time::timeout(Duration::from_secs(5), sample));
    witnessed.expect("missing Return");
    one_submit(&shared);
    (receipt.unwrap(), watch.contested())
}

#[tokio::test]
async fn independent_named_conflict_blocks_both_immediate_and_delayed_confirmation() {
    for lose_readbacks in [false, true] {
        let other = read(&incoming(&["09:15", "好的", BODY], "乙：没忙啥"));
        assert_eq!(other.summary()["messages"][2]["sender"], "乙");
        let later = read(&trailing(BODY));
        assert_eq!(later.summary()["messages"][2]["sender"], "");
        let (receipt, contested) = send_with_witness(&[other, later], lose_readbacks).await;
        assert!(contested);
        assert_eq!(receipt["confirmed"], false, "{receipt}");
        assert_eq!(receipt["uncertain"], true);
        assert!(receipt.get("_receipt_probe").is_none());
    }
}

#[tokio::test]
async fn independent_next_speaker_and_matching_text_in_another_window_are_not_conflicts() {
    let mut other_window = read(&incoming(&["09:15", "好的", BODY], "乙：没忙啥"));
    other_window.window.id += 1;
    let next = read(&trailing(BODY));
    assert_eq!(next.summary()["messages"][4]["sender"], "小禾");
    let (receipt, contested) = send_with_witness(&[other_window, next], false).await;
    assert!(!contested);
    assert_eq!(receipt["confirmed"], true, "{receipt}");
    assert_eq!(receipt["echo_trailing_rows"], 2);
    assert!(receipt.get("_receipt_probe").is_none());
}
