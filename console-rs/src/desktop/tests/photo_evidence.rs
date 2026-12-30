use super::*;

fn image_then_text() -> Value {
    let mut tree = payload();
    let list = &mut tree["tree"]["children"][4]["children"];
    *list = json!([
        item("开头", 80, 70),
        item("图片", 150, 130),
        item("好的", 280, 80),
    ]);
    tree
}

#[tokio::test]
async fn image_owner_comes_from_the_removed_quote_not_the_later_text() {
    let (driver, shared) = local().await;
    let tree = image_then_text();
    let mut restored = tree.clone();
    restored["tree"]["children"][4]["children"]
        .as_array_mut()
        .unwrap()
        .remove(0);
    {
        let mut state = shared.lock().unwrap();
        state.tree = tree;
        state.on_select = Some(restored);
    }
    let frame = driver.snapshot().await.unwrap();
    assert_eq!(frame["messages"][1]["kind"], "text");
    assert_eq!(frame["messages"][1]["image_candidate"], true);
    assert_eq!(frame["messages"][1]["sender"], "");
    assert_eq!(frame["messages"][2]["sender"], "小禾");
    let result = driver
        .image_author("演练甲群", 4, |v| {
            v["messages"]
                .as_array()?
                .iter()
                .position(|r| r["image_candidate"] == true)
        })
        .await
        .unwrap();
    assert_eq!(result, "甲");
    assert_eq!(driver.snapshot().await.unwrap()["draft"], false);
    let state = shared.lock().unwrap();
    assert_eq!(state.actions.len(), 3);
    assert!(state.actions.iter().all(|v| v["name"] == "click"));
    assert_eq!(state.actions[0]["arguments"]["button"], "right");
    assert_eq!(state.actions[0]["arguments"]["at"], json!([382, 224]));
    assert_eq!(state.actions[2]["arguments"]["at"], json!([412, 696]));
}

#[tokio::test]
async fn stale_row_or_draft_prevents_any_photo_click() {
    for draft in [false, true] {
        let (driver, shared) = local().await;
        let mut tree = image_then_text();
        if draft {
            tree["tree"]["children"][1]["text"] = json!("用户的草稿");
            tree["tree"]["children"][2]["states"]["enabled"] = json!(true);
        }
        shared.lock().unwrap().tree = tree;
        let res = driver
            .image_author("演练甲群", 4, |_| Some(usize::from(draft)))
            .await;
        assert!(res.is_err());
        assert!(shared.lock().unwrap().actions.is_empty());
    }
}

#[test]
fn do_not_probe_a_row_covered_by_another_item_or_outside_the_viewport() {
    let mut tree = image_then_text();
    assert!(read(&tree).photo_quote_point(&tree, 1).is_some());
    tree["tree"]["children"][4]["children"][2]["bounds"]["y"] = json!(215);
    assert!(read(&tree).photo_quote_point(&tree, 1).is_none());
    tree["tree"]["children"][4]["children"][1]["bounds"]["y"] = json!(596);
    assert!(read(&tree).photo_quote_point(&tree, 1).is_none());
}
