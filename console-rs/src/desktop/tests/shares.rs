use super::*;

const TITLE: &str = "春天去植物园赏花";
const ARTICLE: &str = "[链接]春天去植物园赏花\n这是摘要\n示例花报";
const LINK: &str = "[链接]春天去植物园赏花";
const SHORT: &str = "示例文字复制...更多";
const PREVIEW: &str = "示例文字复制打开抖音，这里是一篇关于种植向日葵的示例文章。花…";
const FULL: &str = "示例文字复制打开抖音，这里是一篇关于种植向日葵的示例文章。花期预计在夏季。示例邮箱 test@example.invalid，标签甲";
const ROOM: &str = "演练甲群";
fn sample(label: &str, preview: &str, h: i32) -> Value {
    let mut v = payload();
    v["tree"]["children"][4]["children"][4] = item(label, 331, h);
    v["tree"]["children"][3]["children"][0]["name"] =
        json!(format!("{ROOM}\n甲: {preview}\n13:35\n消息免打扰"));
    v
}
fn quote(body: &str) -> Quote {
    Quote {
        sender: "甲".into(),
        text: body.into(),
    }
}
pub(super) fn article_menu(q: &Value) -> Value {
    json!({"kind":"quote","ok":true,"count":1,"x":447,"y":524,
        "pid":q["pid"],"rect":q["rect"],"anchor":q["anchor"],
        "popup":[366,378,162,220],"item":[366,508,162,32],"favorite":[366,420,162,32]})
}

#[test]
fn article_projection_is_one_row_and_requires_the_matching_native_menu() {
    let v = sample(ARTICLE, LINK, 175);
    let f = read(&v);
    let s = f.summary();
    let row = &s["messages"][2];
    assert_eq!(row["kind"], "text");
    assert_eq!(row["text"], LINK);
    assert_eq!(row["sender"], "甲");
    assert_eq!(row["share_kind"], "article");
    assert_eq!(row["share_source"], "示例花报");
    assert_eq!(row["share_summary"], "这是摘要");
    assert_eq!(row["share_title"], TITLE);
    assert_eq!(row["share_body"], "");
    assert_eq!(row["share_truncated"], true);
    let (_, query) = f.quote_point(&v, &quote(LINK)).unwrap();
    assert_eq!(query["article"], true);
    let mut out = article_menu(&query);
    assert_eq!(f.menu_point(&query, &out).unwrap(), [447, 524]);
    let mut text_query = query.clone();
    text_query.as_object_mut().unwrap().remove("article");
    assert!(f.menu_point(&text_query, &out).is_err());
    out["favorite"] = out["item"].clone();
    assert!(f.menu_point(&query, &out).is_err());
    let changed = sample(&ARTICLE.replace("这是摘要", "摘要变化"), LINK, 175);
    assert!(f.quote_point(&changed, &quote(LINK)).is_err());
    assert_ne!(
        read(&changed).summary()["messages"][2]["share_hash"],
        row["share_hash"]
    );
    for wrong in ["[链接]春天", "其他消息", "[链接]春天去植物园赏花。"] {
        assert_eq!(
            read(&sample(ARTICLE, wrong, 175)).summary()["messages"][2]["sender"],
            ""
        );
    }
}

#[test]
fn folded_preview_requires_real_clipped_row_and_preserves_the_sender() {
    let mut v = sample(SHORT, PREVIEW, 80);
    let sender = "演示　成员  甲";
    v["tree"]["children"][3]["children"][0]["name"] =
        json!(format!("{ROOM}\n{sender}: {PREVIEW}\n13:35\n消息免打扰"));
    let s = read(&v).summary();
    let row = &s["messages"][2];
    assert_eq!(row["text"], SHORT);
    assert_eq!(row["share_kind"], "folded");
    assert_eq!(row["share_source"], "抖音");
    assert_eq!(row["share_body"], PREVIEW);
    assert_eq!(row["sender"], sender);
    assert_eq!(row["share_truncated"], true);
    assert_eq!(row["self_mention"], "");
    assert!(hint_matches_body(row, PREVIEW));
    assert!(!hint_matches_body(row, SHORT));
    v["tree"]["children"][4]["children"][4]["text"] = json!(FULL);
    assert_eq!(read(&v).summary()["messages"][2]["share_body"], FULL);
    v["tree"]["children"][4]["children"][4]["text"] = json!("示例文字复制打开另一段毫不相关的消息");
    assert_eq!(read(&v).summary()["messages"][2]["sender"], "");
    let bad = sample(SHORT, "其他示例复制打开其他内容", 80);
    assert_eq!(read(&bad).summary()["messages"][2]["sender"], "");
}

#[tokio::test]
async fn native_article_and_single_image_confirm_only_the_exact_quote_echo() {
    for (raw, preview, excerpt, height) in [
        (ARTICLE, LINK, TITLE, 175),
        ("图片", "[图片] ", "图片", 151),
    ] {
        let (driver, shared) = local().await;
        {
            let mut fake = shared.lock().unwrap();
            fake.tree = sample(raw, preview, height);
            fake.native_excerpt = Some(excerpt.into());
        }
        let f = driver.snapshot().await.unwrap();
        let q = quote(preview.trim_end());
        let out = driver
            .send_bound(
                ROOM,
                "正在本地演练",
                &crate::workspace::revision(&f),
                Some(&q),
            )
            .await
            .unwrap();
        assert_eq!(out["confirmed_by"], "native_quote_echo", "{out}");
        assert_eq!(
            shared
                .lock()
                .unwrap()
                .actions
                .iter()
                .filter(|a| a["arguments"]["keys"] == "Return")
                .count(),
            1
        );
    }
}

#[test]
fn latest_named_photo_is_pinned_across_nonadjacent_old_photos_but_not_an_album() {
    let mut v = sample("图片", "[图片] ", 148);
    v["tree"]["children"][4]["children"][2] = item("图片", 121, 130);
    let f = read(&v);
    let q = quote("[图片]");
    let proof = f.image_quote_proof(&q).unwrap();
    let (point, _) = f.quote_point(&v, &q).unwrap();
    assert_eq!(point, [382, 405]);
    v["tree"]["children"][4]["children"][3]["name"] = json!("另一条消息");
    assert_ne!(read(&v).image_quote_proof(&q).unwrap(), proof);
    v["tree"]["children"][4]["children"][3]["name"] = json!("图片");
    let album = read(&v);
    assert!(album.image_quote_proof(&q).is_none());
    assert!(album.quote_point(&v, &q).is_err());
}

#[tokio::test]
async fn folded_card_expansion_is_read_only_and_a_different_suffix_blocks_typing() {
    for replacement in [None, Some(FULL.replace("标签甲", "标签乙"))] {
        let (driver, shared) = local().await;
        {
            let mut fake = shared.lock().unwrap();
            fake.tree = sample(SHORT, PREVIEW, 80);
            fake.native_excerpt = Some(FULL.into());
        }
        let f = driver.snapshot().await.unwrap();
        assert_eq!(driver.expand_folded(&f).await.unwrap(), FULL);
        assert_eq!(driver.snapshot().await.unwrap()["draft"], false);
        assert!(shared
            .lock()
            .unwrap()
            .actions
            .iter()
            .all(|a| a["name"] == "click"));
        if let Some(body) = &replacement {
            shared.lock().unwrap().native_excerpt = Some(body.clone());
        }
        let out = driver
            .send_bound(
                ROOM,
                "本地演练",
                &crate::workspace::revision(&f),
                Some(&quote(SHORT)),
            )
            .await;
        if replacement.is_some() {
            assert!(out.is_err());
            assert!(shared
                .lock()
                .unwrap()
                .actions
                .iter()
                .all(|a| a["name"] == "click"));
            assert_eq!(driver.snapshot().await.unwrap()["draft"], false);
        } else {
            assert_eq!(out.unwrap()["confirmed_by"], "native_quote_echo");
        }
    }
}
