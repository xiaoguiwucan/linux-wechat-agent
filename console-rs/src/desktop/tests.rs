//! Local, synthetic Qt trees. No environment credentials or external endpoints.

use super::*;
use axum::{
    extract::State,
    routing::{get, post},
    Json, Router,
};
use std::sync::Mutex;

mod attest;
mod echo;
mod followup_timing;
mod multichat;
mod photo_evidence;
mod placement;
mod roster;
mod shares;

fn desktop() -> Value {
    json!({"wm":true, "windows":[{
        "id":4,"app_id":"wechat","title":"微信","type":"normal",
        "pid":400,"mapped":true,"focused":true,"rect":[0,0,1200,800],"scale":1
    }]})
}

fn geometry(x: i32, y: i32, w: i32, h: i32) -> Value {
    json!({"x":x,"y":y,"w":w,"h":h})
}

fn control(role: &str, name: &str, bounds: Value) -> Value {
    json!({"role":role,"name":name,"states":{"showing":true,"enabled":true},
            "text":null,"bounds":bounds,"children":[]})
}

fn item(name: &str, y: i32, h: i32) -> Value {
    control("list item", name, geometry(280, y, 920, h))
}

pub(super) fn current_minute() -> String {
    let mut now = chrono::Local::now();
    if now.offset().local_minus_utc() == 0
        && std::env::var("TZ").is_ok_and(|tz| tz == "Asia/Shanghai")
    {
        now += chrono::Duration::hours(8);
    }
    now.format("%H:%M").to_string()
}

pub(super) fn payload() -> Value {
    let bounds = geometry(0, 0, 1200, 800);
    let mut root = control("frame", "微信", bounds.clone());
    let mut title = control("label", "演练甲群(8)", Value::Null);
    title["children"] = json!([
        control("label", "演练甲群", Value::Null),
        control("label", "(8)", Value::Null)
    ]);
    let mut field = control("text", "演练甲群", geometry(280, 620, 920, 90));
    field["states"]["editable"] = json!(true);
    field["states"]["focused"] = json!(true);
    let mut send = control("button", "发送", geometry(1120, 725, 60, 36));
    send["states"]["enabled"] = json!(false);
    let mut sessions = control("list", "会话", geometry(30, 80, 250, 720));
    let mut current = control(
        "list item",
        "演练甲群\n小禾：好的\n09:18",
        geometry(30, 80, 250, 60),
    );
    current["states"]["selected"] = json!(true);
    sessions["children"] = json!([
        current,
        control(
            "list item",
            "演练乙群\n[2条] 演练丙群\n昨天 17:29",
            geometry(30, 140, 250, 60)
        ),
        control("list item", "不可见", geometry(30, 900, 250, 60))
    ]);
    let mut messages = control("list", "消息", geometry(280, 80, 920, 540));
    messages["children"] = json!([
        item("不在视口", 0, 79),
        item("周一 09:10", 80, 41),
        item("第一行\n第二行", 121, 130),
        item("09:15", 251, 80),
        item("好的", 331, 80)
    ]);
    root["children"] = json!([
        title,
        field,
        send,
        sessions,
        messages,
        control("text", "搜索", Value::Null)
    ]);
    json!({"id":4,"tree":root,"rect":bounds})
}

pub(super) fn muted_room() -> (Value, Value, Value) {
    let mut d = desktop();
    d["windows"][0]["minimized"] = json!(true);
    let mut sibling = d["windows"][0].clone();
    sibling["minimized"] = json!(false);
    sibling["id"] = json!(18);
    sibling["title"] = json!("演练甲群");
    d["windows"].as_array_mut().unwrap().push(sibling);
    let mut main = payload();
    main["tree"]["children"][3]["children"][0]["name"] =
        json!("演练甲群\n[14条] 小禾: 好的\n09:45\n消息免打扰\n");
    let mut child = payload();
    child["id"] = json!(18);
    child["title"] = json!("演练甲群");
    child["tree"]["name"] = json!("演练甲群");
    child["tree"]["children"][1]["name"] = json!("输入");
    child["tree"]["children"].as_array_mut().unwrap().remove(3);
    (d, main, child)
}

#[test]
fn detached_room_attests_a_muted_preview_while_main_is_minimized() {
    let (mut d, main, mut child) = muted_room();
    let main = Frame::parse(Window::parse(&d).unwrap(), &main).unwrap();
    assert!(main.ready().is_err());
    let pin = main.window.room(&d, "演练甲群").unwrap().unwrap();
    let row = main.session("演练甲群").unwrap();
    let f = Frame::project(pin.clone(), &child, Some(row)).unwrap();
    let s = f.summary();
    assert_eq!(s["detached_verified"], true);
    assert_eq!(s["sessions"][0]["unread"], 14);
    assert_eq!(s["messages"][2]["sender"], "小禾");
    assert_eq!(s["messages"][2]["time"], "09:45");
    assert!(f.require_group("演练甲群").is_ok());
    assert!(f.require_group("其他群").is_err());
    child["tree"]["children"][0]["children"][0]["name"] = json!("不同的群");
    assert!(Frame::project(pin, &child, Some(row)).is_err());
    let duplicate = d["windows"][1].clone();
    d["windows"].as_array_mut().unwrap().push(duplicate);
    assert!(main.window.room(&d, "演练甲群").is_err());
    d["windows"].as_array_mut().unwrap().truncate(1);
    assert!(Window::parse(&d).is_err());
}

#[tokio::test]
async fn detached_poll_and_live_validate_only_the_focused_room() {
    let (desktop, main, room) = muted_room();
    let service = Router::new()
        .route(
            "/api/pelorus/desktop",
            get(move || {
                let v = desktop.clone();
                async move { Json(v) }
            }),
        )
        .route(
            "/api/pelorus/window/4/tree",
            get(move || {
                let v = main.clone();
                async move { Json(v) }
            }),
        )
        .route(
            "/api/pelorus/window/18/tree",
            get(move || {
                let v = room.clone();
                async move { Json(v) }
            }),
        );
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let ep = Endpoint::new(
        &format!("http://{}", socket.local_addr().unwrap()),
        "mock".into(),
        "sample".into(),
        Duration::from_secs(2),
    );
    tokio::spawn(async move { axum::serve(socket, service).await.unwrap() });
    let driver = Desktop {
        endpoint: Arc::new(ep),
        lock: Arc::new(RwLock::new(())),
    };
    let rules = [crate::store::Rule {
        chat: "演练甲群".into(),
        mode: "auto".into(),
        ..Default::default()
    }];
    let observed = driver.poll_rooms(&rules).await.unwrap();
    assert_eq!(observed["detached"][0]["window_id"], 18);
    assert_eq!(driver.live().await.unwrap()["active"], "演练甲群");
    assert!(driver
        .delivery_snapshot("演练甲群", &json!(19))
        .await
        .is_err());
    assert_eq!(
        driver
            .delivery_snapshot("演练甲群", &json!(18))
            .await
            .unwrap()["window_id"],
        18
    );
}

#[tokio::test]
async fn readback_waits_for_qt_dialog_without_reissuing_an_export() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let seen = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&seen);
    let service=Router::new()
        .route("/api/pelorus/desktop",get(move||{
            let before=counter.fetch_add(1,Ordering::Relaxed);
            async move{
                let mut d=desktop();
                if before<2{
                    d["windows"].as_array_mut().unwrap().push(json!({"id":8,"app_id":"wechat","parent":4,"type":"dialog","mapped":true,"modal":true}))
                }
                Json(d)
            }
        }))
        .route("/api/pelorus/window/4/tree",get(||async{Json(payload())}));
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let ep = Endpoint::new(
        &format!("http://{}", socket.local_addr().unwrap()),
        "test".into(),
        "sample".into(),
        Duration::from_secs(2),
    )
    .unwrap();
    tokio::spawn(async move { axum::serve(socket, service).await.unwrap() });
    let mut pin = Window::parse(&desktop()).unwrap();
    let after = ep.after_export(&pin).await.unwrap();
    after.require_group("演练甲群").unwrap();
    assert!(seen.load(Ordering::Relaxed) >= 3);
    pin.id = 33;
    assert!(ep.after_export(&pin).await.is_err());
}

pub(super) fn read(data: &Value) -> Frame {
    Frame::parse(Window::parse(&desktop()).unwrap(), data).unwrap()
}

#[test]
fn projection_respects_bounds_timestamps_and_unknown_direction() {
    let result = read(&payload()).summary();
    assert_eq!(result["sessions"].as_array().unwrap().len(), 2);
    assert_eq!(result["sessions"][1]["unread"], 2);
    assert_eq!(result["active"], "演练甲群");
    assert_eq!(result["members"], 8);
    assert_eq!(result["editable"], true);
    assert_eq!(result["draft"], false);
    let rows = result["messages"].as_array().unwrap();
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0]["text"], "第一行\n第二行");
    assert_eq!(rows[0]["time"], "周一 09:10");
    assert_eq!(rows[1]["text"], "09:15");
    assert_eq!(rows[2]["sender"], "小禾");
    assert_eq!(rows[2]["time"], "09:18");
    assert!(rows.iter().all(|m| m["own"].is_null()));
}

#[test]
fn qt_image_label_requires_a_matching_preview_and_preserves_the_author() {
    for (preview, kind, sender) in [
        ("小 禾: [图片] ", "image", "小 禾"),
        ("[图片] ", "image", ""),
        ("小禾: 图片", "text", "小禾"),
        ("图示: 小禾: [图片] ", "image", ""),
    ] {
        let mut data = payload();
        data["tree"]["children"][3]["children"][0]["name"] =
            json!(format!("演练甲群\n{preview}\n09:18"));
        data["tree"]["children"][4]["children"][4] = item("图片", 331, 180);
        let frame = read(&data).summary();
        let last = &frame["messages"][2];
        assert_eq!(last["kind"], kind);
        assert_eq!(last["sender"], sender);
    }
}

fn quoted_photo_tree(raw: &str, preview: &str, width: i32, height: i32) -> Value {
    let mut data = payload();
    data["tree"]["children"][3]["children"][0]["name"] =
        json!(format!("演练甲群\n{preview}\n09:18"));
    data["tree"]["children"][4]["children"][4] =
        control("list item", raw, geometry(280, 331, width, height));
    data
}

#[test]
fn quoted_photo_uses_the_named_sidebar_author_and_exact_raw_control_hash() {
    for (separator, preview) in [("\n", "另一人: [图片] "), ("\r\n", "[1条] 另一人：[图片] ")]
    {
        let raw = format!("图片{separator}引用 某某 的消息 : 早先文字");
        let frame = read(&quoted_photo_tree(&raw, preview, 2038, 153));
        let summary = frame.summary();
        let row = &summary["messages"][2];
        let sha = crate::store::hash(&raw);
        assert_eq!(row["kind"], "image");
        assert_eq!(row["text"], "[图片]");
        assert_eq!(row["sender"], "另一人");
        assert_eq!(row["quoted_target"], "某某");
        assert_eq!(row["image_candidate"], true);
        assert_eq!(row["quoted_image_sha"], sha);
        assert_eq!(row["self_mention"], "");
        assert_eq!(row["quote_text"], "早先文字");
        assert!(crate::multichat::quoted_photo(row));
        let mut public = summary.clone();
        redact_quote_text(&mut public);
        assert!(public["messages"][2].get("quote_text").is_none());
        assert!(row.get("photo_row").is_none());
        let proof = frame.photo_row(2).unwrap();
        assert_eq!(proof["quoted"], true);
        assert_eq!(proof["name"], sha);
        assert_eq!(proof["rect"], json!([280, 331, 2038, 153]));
    }
}

#[test]
fn quoted_photo_requires_an_exact_native_label_size_and_unambiguous_sidebar() {
    let raw = "图片\n引用 某某 的消息 : 早先文字";
    let preview = "另一人: [图片] ";
    for (label, hint, w, h) in [
        (raw, preview, 179, 153),
        (raw, preview, 2038, 71),
        (raw, "[图片] ", 2038, 153),
        (raw, "另一人: 图片", 2038, 153),
        (raw, "另一人: 文字 [图片] ", 2038, 153),
        (raw, "另一人: [Image]", 2038, 153),
        (raw, "转述: 另一人: [图片]", 2038, 153),
        (raw, "另一人: [图片]\n引用 其他人 的消息 : 文字", 2038, 153),
        ("[图片]\n引用 某某 的消息 : 文字", preview, 2038, 153),
        ("普通文字\n引用 某某 的消息 : 图片", preview, 2038, 153),
        ("图片\n引用 某某 的消息 : ", preview, 2038, 153),
        ("图片\n引用 某某 的消息 : 文字\n多一行", preview, 2038, 153),
    ] {
        let frame = read(&quoted_photo_tree(label, hint, w, h));
        let summary = frame.summary();
        let row = &summary["messages"][2];
        assert_eq!(row["kind"], "text", "{label:?} {hint:?} {w} {h}");
        assert!(row.get("quoted_image_sha").is_none());
        assert!(row.get("image_candidate").is_none());
        assert!(frame.photo_row(2).is_none());
    }
}

#[test]
fn sidebar_cannot_bind_an_earlier_quote_or_mark_an_ordinary_photo_as_quoted() {
    for y in [490, 860] {
        let mut data = quoted_photo_tree(
            "图片\n引用 某某 的消息 : @小风 是什么",
            "另一人: [图片] ",
            2038,
            153,
        );
        data["tree"]["children"][4]["children"]
            .as_array_mut()
            .unwrap()
            .push(item("图片", y, 100));
        let frame = read(&data);
        let summary = frame.summary();
        let old = &summary["messages"][2];
        assert_eq!(old["kind"], "text");
        assert_eq!(old["sender"], "");
        assert_eq!(old["quoted_target"], "某某");
        assert!(old.get("quoted_image_sha").is_none());
        assert!(frame.photo_row(2).is_none());
        if y == 490 {
            let ordinary = &summary["messages"][3];
            assert_eq!(ordinary["kind"], "image");
            assert_eq!(ordinary["sender"], "另一人");
            assert!(ordinary.get("quoted_image_sha").is_none());
            assert!(frame.photo_row(3).unwrap().get("quoted").is_none());
            assert_eq!(
                frame.photo_row(3).unwrap()["name"],
                crate::store::hash("图片")
            );
        }
    }
}

#[test]
fn only_one_strict_unread_badge_may_precede_an_exact_sender_and_body() {
    for badge in [
        "[1条] \n",
        "[2条未读消息]\n",
        "[3条]\t \r\n",
        "[4条] ",
        "[5条未读消息]  ",
    ] {
        let mut data = payload();
        data["tree"]["children"][3]["children"][0]["name"] =
            json!(format!("演练甲群\n{badge}小禾: 好的\n09:18"));
        let frame = read(&data).summary();
        let last = &frame["messages"][2];
        assert_eq!(last["sender"], "小禾", "{badge:?}");
        assert_eq!(last["time"], "09:18");
        assert!(last["own"].is_null());
        assert!(frame["sessions"][0]["unread"].as_u64().unwrap() > 0);
    }
}

#[test]
fn ambiguous_or_spoofed_previews_never_identify_a_sender() {
    for preview in [
        "[0条] 小禾: 好的",
        "[01条] 小禾: 好的",
        "[1条]小禾: 好的",
        "[提醒]\n小禾: 好的",
        "转发\n小禾: 好的",
        "[1条]\n\n小禾: 好的",
        "[1条] [2条] 小禾: 好的",
        "[1条]\n小禾: \n好的",
        "[1条]\n小禾:\u{2028}好的",
        "[1条]\n小禾: 小雨: 好的",
        "[1条]\n小禾: 好的…",
        "[1条]\n好的",
    ] {
        let mut data = payload();
        data["tree"]["children"][3]["children"][0]["name"] =
            json!(format!("演练甲群\n{preview}\n09:18"));
        assert_eq!(
            read(&data).summary()["messages"][2]["sender"],
            "",
            "{preview:?}"
        );
    }
}

#[test]
fn native_self_mention_requires_one_unread_and_an_exact_selected_preview() {
    for (badges, body, name) in [
        ("[1条] \n[有人@我] ", "@林禾\u{2005} 在吗？", "林禾"),
        (
            "[有人＠我]\n[1条] \n",
            "早，＠雾岚 🌿\u{2005} 请看",
            "雾岚 🌿",
        ),
        ("[有人@我][1条未读消息] ", "@Robin Lee\u{2005}", "Robin Lee"),
        (
            "[1条]\t[有人＠我]　",
            "@阿蓝（测试）\u{2005}你好",
            "阿蓝（测试）",
        ),
    ] {
        let mut data = payload();
        let nodes = &mut data["tree"]["children"];
        nodes[3]["children"][0]["name"] = json!(format!("演练甲群\n{badges}小禾：{body}\n09:18"));
        nodes[4]["children"][4]["name"] = json!(body);
        let frame = read(&data).summary();
        assert_eq!(frame["sessions"][0]["unread"], 1);
        let rows = frame["messages"].as_array().unwrap();
        assert_eq!(rows[2]["sender"], "小禾");
        assert_eq!(rows[2]["self_mention"], name, "{badges:?}");
        assert_eq!(rows[2]["text"], body);
        assert!(rows[2]["own"].is_null());
        assert!(rows[..2].iter().all(|r| r["self_mention"] == ""));

        // A previous snapshot's badge must never bind to the current message.
        data["tree"]["children"][3]["children"][0]["name"] =
            json!(format!("演练甲群\n[1条] 小禾：{body}\n09:18"));
        assert_eq!(read(&data).summary()["messages"][2]["self_mention"], "");
    }
}

#[test]
fn mention_only_tail_must_be_the_last_row_even_when_the_clock_is_absent() {
    let mut data = payload();
    let body = "@林禾\u{2005}";
    let nodes = &mut data["tree"]["children"];
    nodes[3]["children"][0]["name"] = json!(format!("演练甲群\n[有人@我] [1条] 小禾：{body}"));
    nodes[4]["children"][4]["name"] = json!(body);
    assert_eq!(read(&data).summary()["messages"][2]["self_mention"], "林禾");
    data["tree"]["children"][4]["children"]
        .as_array_mut()
        .unwrap()
        .push(item("当前视口以下还有消息", 710, 80));
    assert_eq!(read(&data).summary()["messages"][2]["self_mention"], "");
}

#[test]
fn stale_or_ambiguous_mention_badges_never_bind_to_the_tail() {
    let body = "@林禾\u{2005} 早";
    for prefix in [
        "小禾: ",
        "[有人@我] 小禾: ",
        "[1条] 小禾: ",
        "[2条] [有人@我] 小禾: ",
        "[有人@我] [01条] 小禾: ",
        "[有人@我] [1+条] 小禾: ",
        "[1条] [有人@我] [1条] 小禾: ",
        "[有人@我] [1条] [有人@我] 小禾: ",
        "[1条] [有人@我] ",
        "[1条] [有人@我] 我：",
        "[1条] [有人@我] 小禾: 另一人: ",
        "[1条]\n转发\n[有人@我] 小禾: ",
        "[1条]\n[有人@我] 小禾: 前文",
    ] {
        let mut data = payload();
        let nodes = &mut data["tree"]["children"];
        nodes[3]["children"][0]["name"] = json!(format!("演练甲群\n{prefix}{body}\n09:18"));
        nodes[4]["children"][4]["name"] = json!(body);
        assert_eq!(
            read(&data).summary()["messages"][2]["self_mention"],
            "",
            "{prefix:?}"
        );
    }
    let mut data = payload();
    let nodes = &mut data["tree"]["children"];
    nodes[3]["children"][0]["name"] =
        json!(format!("演练甲群\n[1条] [有人@我] 小禾: {body}\n09:18"));
    nodes[4]["children"][3]["name"] = json!(body);
    nodes[4]["children"][4]["name"] = json!(body);
    assert!(read(&data).summary()["messages"]
        .as_array()
        .unwrap()
        .iter()
        .all(|row| row["self_mention"] == ""));
}

#[test]
fn native_self_mention_rejects_plain_multiple_broadcast_and_malformed_names() {
    let check = |body: &str| {
        let mut data = payload();
        let nodes = &mut data["tree"]["children"];
        nodes[3]["children"][0]["name"] =
            json!(format!("演练甲群\n[1条] [有人@我] 小禾: {body}\n09:18"));
        nodes[4]["children"][4]["name"] = json!(body);
        read(&data).summary()["messages"][2]["self_mention"].clone()
    };
    for body in [
        "林禾\u{2005}你好",
        "@林禾 你好",
        "@林禾\u{2004}你好",
        "@林禾\u{2005} ＠小叶\u{2005}早",
        "@林禾\u{2005} 邮件 a@b",
        "@所有人\u{2005}",
        "＠全体成员\u{2005}",
        "@全体\u{2005}好",
        "@ALL\u{2005}",
        "@Everyone\u{2005}",
        "@所 有 人\u{2005}",
        "@\u{2005}好",
        "@ 林禾\u{2005}你好",
        "@林\n禾\u{2005}你好",
        "@林\u{2028}禾\u{2005}你好",
        "@林\u{200b}禾\u{2005}你好",
    ] {
        assert_eq!(check(body), "", "{body:?}");
    }
    let boundary = "林".repeat(64);
    assert_eq!(check(&format!("@{boundary}\u{2005}早")), boundary);
    assert_eq!(check(&format!("@{boundary}禾\u{2005}早")), "");
}

#[test]
fn duplicate_or_disputed_recipient_blocks_write() {
    for i in 0..5 {
        let mut data = payload();
        let nodes = &mut data["tree"]["children"];
        match i {
            0 => nodes[0]["children"][0]["name"] = json!("演练乙群"),
            1 => nodes[1]["name"] = json!("演练乙群"),
            2 => nodes[3]["children"][0]["states"]["selected"] = json!(false),
            3 => nodes[3]["children"][2]["name"] = json!("演练甲群"),
            _ => nodes[5]["text"] = json!("人工搜索"),
        }
        let parsed = read(&data);
        assert!(parsed.require_group("演练甲群").is_err());
        if i == 3 {
            assert!(parsed.session("演练甲群").is_err())
        }
    }
}

#[test]
fn absent_text_needs_disabled_button_and_snapshots_hide_drafts() {
    let mut data = payload();
    data["tree"]["children"][2]["states"]["enabled"] = json!(true);
    assert!(read(&data).require_empty().is_err());
    data["tree"]["children"][1]["text"] = json!("私密草稿");
    let parsed = read(&data);
    assert!(parsed.require_empty().is_err());
    assert_eq!(parsed.summary()["draft"], true);
    assert!(!parsed.summary().to_string().contains("私密草稿"));
    assert!(parsed.require_draft("私密草稿").is_ok());
    assert!(parsed.require_draft("私密草稿x").is_err());
}

#[test]
fn fake_controls_inside_messages_are_inert() {
    let mut data = payload();
    let forged = data["tree"]["children"].clone();
    data["tree"]["children"][4]["children"][2]["children"] = forged;
    data["tree"]["children"][0]["states"]["showing"] = json!(false);
    assert!(read(&data).require_group("演练甲群").is_err());
    assert!(read(&data).session("演练丙群").is_err());
}

#[test]
fn pin_rejects_moved_or_unfocused_desktop_and_popups() {
    let pin = Window::parse(&desktop()).unwrap();
    for i in 0..4 {
        let mut d = desktop();
        match i {
            0 => d["windows"][0]["focused"] = json!(false),
            1 => d["windows"][0]["rect"][2] = json!(1280),
            2 => d["windows"][0]["pid"] = json!(401),
            _ => d["windows"]
                .as_array_mut()
                .unwrap()
                .push(json!({"id":8,"type":"utility","parent":4,"mapped":true})),
        }
        assert!(Window::parse(&d).unwrap().require_same(&pin).is_err());
    }
    let mut changed = payload();
    changed["id"] = json!(19);
    assert!(Frame::parse(pin, &changed).is_err());
}

#[test]
fn scaled_point_uses_viewport_and_root_offsets() {
    let mut d = desktop();
    d["windows"][0]["scale"] = json!(2);
    d["windows"][0]["rect"] = json!([100, 200, 2400, 1600]);
    let mut data = payload();
    data["rect"] = geometry(100, 200, 2400, 1600);
    data["tree"]["bounds"] = geometry(10, 20, 1200, 800);
    data["tree"]["children"][3]["bounds"] = geometry(30, 160, 250, 640);
    let frame = Frame::parse(Window::parse(&d).unwrap(), &data).unwrap();
    assert_eq!(frame.session("演练乙群").unwrap().point, Some([390, 520]));
}

#[test]
fn native_image_paste_can_clip_only_the_top_of_the_same_transcript() {
    let before = read(&payload());
    let mut data = payload();
    data["tree"]["children"][4]["children"][2]["bounds"] = Value::Null;
    let clipped = read(&data);
    assert_ne!(
        crate::workspace::revision(&before.summary()),
        crate::workspace::revision(&clipped.summary())
    );
    assert!(clipped.image_reflow(&before));
    // Pelorus drops one leading off-screen row as the editor grows (8 to
    // 7 observed on Linux). The full six-row tail must still be identical.
    let mut full = payload();
    let list = full["tree"]["children"][4]["children"]
        .as_array_mut()
        .unwrap();
    for label in ["old-a", "old-b", "old-c"] {
        list.insert(0, item(label, 0, 20));
    }
    let prior = read(&full);
    let list = full["tree"]["children"][4]["children"]
        .as_array_mut()
        .unwrap();
    list.remove(0);
    list[4]["bounds"] = Value::Null;
    assert!(read(&full).image_reflow(&prior));
    full["tree"]["children"][4]["children"][1]["name"] = json!("changed");
    assert!(!read(&full).image_reflow(&prior));
    assert!(!before.image_reflow(&before));
    for (ptr, new) in [
        ("/tree/children/4/children/2/name", "不可见行被编辑"),
        ("/tree/children/4/children/4/name", "新消息"),
        (
            "/tree/children/3/children/0/name",
            "演练甲群\n其他人：好的\n09:18",
        ),
        (
            "/tree/children/3/children/0/name",
            "演练甲群\n小禾：好的\n09:19",
        ),
    ] {
        let mut changed = data.clone();
        *changed.pointer_mut(ptr).unwrap() = json!(new);
        assert!(!read(&changed).image_reflow(&before));
    }
    data["tree"]["children"][4]["children"]
        .as_array_mut()
        .unwrap()
        .push(item("好的", 411, 80));
    assert!(!read(&data).image_reflow(&before));
}

#[test]
fn existing_matching_body_is_not_a_confirmation() {
    let before = read(&payload());
    assert!(!before.has_new_echo(&read(&payload()), "好的"));
    let mut data = payload();
    data["tree"]["children"][4]["children"]
        .as_array_mut()
        .unwrap()
        .push(item("好的", 411, 80));
    // The initial sidebar still assigns this text to another member.
    assert!(!read(&data).has_new_echo(&before, "好的"));
    data["tree"]["children"][3]["children"][0]["name"] = json!("演练甲群\n我：好的\n09:19");
    assert!(read(&data).has_new_echo(&before, "好的"));
}

#[derive(Default)]
struct Fake {
    tree: Value,
    after_return: std::collections::VecDeque<Option<Value>>,
    menu: Option<String>,
    popup_code: String,
    popup_pending: usize,
    menu_reads: usize,
    selected_quote: Option<String>,
    native_excerpt: Option<String>,
    crop_quote: bool,
    wrong_author: bool,
    corrupt_echo: bool,
    actions: Vec<Value>,
    on_select: Option<Value>,
    change_recipient: bool,
    append_incoming: bool,
    ambiguous: bool,
}
type Shared = Arc<Mutex<Fake>>;

async fn action(State(shared): State<Shared>, Json(action): Json<Value>) -> Json<Value> {
    let mut state = shared.lock().unwrap();
    state.actions.push(action.clone());
    match action["name"].as_str() {
        Some("type") => {
            state.tree["tree"]["children"][1]["text"] = action["arguments"]["text"].clone();
            state.tree["tree"]["children"][2]["states"]["enabled"] = json!(true);
            if state.change_recipient {
                state.tree["tree"]["children"][1]["name"] = json!("演练乙群");
            }
            if state.append_incoming {
                state.tree["tree"]["children"][4]["children"]
                    .as_array_mut()
                    .unwrap()
                    .push(item("新消息", 411, 80));
            }
        }
        Some("key") if state.ambiguous => return Json(json!({"failed":true,"text":"sensitive"})),
        Some("key") => {
            let msg = state.tree["tree"]["children"][1]["text"].take();
            state.tree["tree"]["children"][2]["states"]["enabled"] = json!(false);
            let body = msg.as_str().unwrap();
            let mut echo = body.to_owned();
            if let Some(card) = state.selected_quote.take() {
                state.tree["tree"]["children"]
                    .as_array_mut()
                    .unwrap()
                    .truncate(6);
                if !state.corrupt_echo {
                    echo = format!("{body}\n{card}");
                }
            }
            let selected = state.tree["tree"]["children"][3]["children"]
                .as_array_mut()
                .unwrap()
                .iter_mut()
                .find(|row| row["states"]["selected"] == true)
                .unwrap();
            let chat = selected["name"].as_str().unwrap().lines().next().unwrap();
            selected["name"] = json!(format!("{chat}\n我：{body}\n09:20"));
            let rows = state.tree["tree"]["children"][4]["children"]
                .as_array_mut()
                .unwrap();
            let last = &rows.last().unwrap()["bounds"];
            let y = last["y"].as_i64().unwrap() + last["h"].as_i64().unwrap();
            rows.push(item(&echo, y as i32, 80));
        }
        Some("click") if action["arguments"]["button"] == "right" => {
            let y = action["arguments"]["at"][1].as_i64().unwrap();
            let rows = state.tree["tree"]["children"][4]["children"]
                .as_array()
                .unwrap();
            let row = rows
                .iter()
                .find(|r| {
                    let b = &r["bounds"];
                    let start = b["y"].as_i64().unwrap();
                    (start..start + b["h"].as_i64().unwrap()).contains(&y)
                })
                .unwrap();
            let raw = row["name"].as_str().unwrap();
            let name = if state.wrong_author {
                "异名"
            } else if raw == "好的" {
                "小禾"
            } else if raw.starts_with('＠') {
                "乙"
            } else {
                "甲"
            };
            let excerpt = state.native_excerpt.as_deref().unwrap_or(raw);
            state.menu = Some(format!("引用 {name} 的消息 : {excerpt}"));
        }
        Some("click") if state.menu.is_some() => {
            if state.tree["tree"]["children"][4]["children"][4]["name"]
                .as_str()
                .is_some_and(|s| s.starts_with("[链接]"))
            {
                assert_eq!(action["arguments"]["at"], json!([447, 524]));
            } else {
                assert_eq!(action["arguments"]["at"], json!([404, 310]));
            }
            let label = state.menu.take().unwrap();
            state.selected_quote = Some(label.clone());
            if state.crop_quote {
                state.tree["tree"]["children"][4]["children"]
                    .as_array_mut()
                    .unwrap()
                    .remove(0);
            }
            let nodes = state.tree["tree"]["children"].as_array_mut().unwrap();
            nodes.push(control("invalid", &label, geometry(300, 688, 100, 24)));
            nodes.push(control(
                "button",
                "删除引用消息",
                geometry(404, 688, 16, 16),
            ));
        }
        Some("click")
            if state.selected_quote.is_some() && action["arguments"]["at"] == json!([412, 696]) =>
        {
            state.selected_quote.take();
            state.tree["tree"]["children"]
                .as_array_mut()
                .unwrap()
                .truncate(6);
            if let Some(next) = state.on_select.take() {
                state.tree = next;
            }
        }
        Some("click") => {
            if let Some(next) = state.on_select.take() {
                state.tree = next;
                return Json(json!({"failed":false,"text":"ok"}));
            }
            let children = &mut state.tree["tree"]["children"];
            children[0]["name"] = json!("演练乙群(8)");
            children[0]["children"][0]["name"] = json!("演练乙群");
            children[1]["name"] = json!("演练乙群");
            children[3]["children"][0]["states"]["selected"] = json!(false);
            children[3]["children"][1]["states"]["selected"] = json!(true);
        }
        _ => panic!("unexpected test tool"),
    }
    Json(json!({"failed":false,"text":"ok"}))
}

async fn local() -> (Desktop, Shared) {
    let shared = Arc::new(Mutex::new(Fake {
        tree: payload(),
        ..Fake::default()
    }));
    let fake = Router::new()
        .route(
            "/base/api/pelorus/desktop",
            get(|| async { Json(desktop()) }),
        )
        .route("/base/api/pelorus/window/4/tree", get(echo::tree))
        .route(
            "/base/api/pelorus/test-popup",
            post(|State(s): State<Shared>, Json(q): Json<Value>| async move {
                assert_eq!(q["kind"], "quote");
                {
                    let mut st = s.lock().unwrap();
                    assert!(st.menu.is_some());
                    st.menu_reads += 1;
                    if st.popup_pending > 0 {
                        st.popup_pending -= 1;
                        return Json(json!({"ok":false,"code":st.popup_code}));
                    }
                }
                if q["article"] == true {
                    assert_eq!(q["anchor"], json!([366, 378]));
                    return Json(shares::article_menu(&q));
                }
                Json(json!({"ok":true,"count":1,"x":404,"y":310}))
            }),
        )
        .route("/base/api/pelorus/tool", post(action))
        .with_state(shared.clone());
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}/base/api/pelorus/", socket.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(socket, fake).await.unwrap() });
    let ep = Endpoint::new(
        &origin,
        "mock".into(),
        "fixture".into(),
        Duration::from_secs(2),
    );
    (
        Desktop {
            endpoint: Arc::new(ep),
            lock: Arc::new(RwLock::new(())),
        },
        shared,
    )
}

#[tokio::test]
async fn open_current_and_unknown_are_read_only_then_exact_click() {
    let (driver, shared) = local().await;
    assert_eq!(driver.snapshot().await.unwrap()["logged_in"], true);
    assert_eq!(
        driver.open("演练甲群").await.unwrap()["method"],
        "current_chat"
    );
    assert_eq!(driver.open("演练丙群").await.unwrap_err(), NOT_VISIBLE);
    assert!(shared.lock().unwrap().actions.is_empty());
    assert_eq!(
        driver.open("演练乙群").await.unwrap()["method"],
        "session_list"
    );
    assert_eq!(
        shared.lock().unwrap().actions,
        vec![json!({"name":"click","arguments":{"at":[155,170]}})]
    );
}

#[tokio::test]
async fn fake_send_confirms_only_an_exact_new_local_echo() {
    let (driver, shared) = local().await;
    let result = driver.send("演练甲群", "测试\n回显").await.unwrap();
    assert_eq!(result["confirmed"], true);
    assert_eq!(result["confirmed_by"], "desktop_echo");
    assert_eq!(
        shared.lock().unwrap().actions,
        vec![
            json!({"name":"type","arguments":{"text":"测试\n回显","replace":false}}),
            json!({"name":"key","arguments":{"keys":"Return"}})
        ]
    );
}

#[tokio::test]
async fn wrong_recipient_and_late_switch_never_submit() {
    let (driver, shared) = local().await;
    assert!(driver.send("演练乙群", "测试").await.is_err());
    assert!(shared.lock().unwrap().actions.is_empty());
    shared.lock().unwrap().change_recipient = true;
    assert!(driver.send("演练甲群", "测试").await.is_err());
    assert_eq!(shared.lock().unwrap().actions.len(), 1);
}

#[tokio::test]
async fn stale_revision_prevents_typing_and_incoming_during_typing_prevents_return() {
    let (driver, shared) = local().await;
    let stale = driver.send_checked("演练甲群", "演练正文", "stale").await;
    assert!(stale.is_err());
    assert!(shared.lock().unwrap().actions.is_empty());
    shared.lock().unwrap().append_incoming = true;
    let revision = crate::workspace::revision(&driver.snapshot().await.unwrap());
    let changed = driver.send_checked("演练甲群", "演练正文", &revision).await;
    assert!(changed.is_err());
    let state = shared.lock().unwrap();
    assert_eq!(state.actions.len(), 1);
    assert_eq!(state.actions[0]["name"], "type");
    assert_eq!(state.tree["tree"]["children"][1]["text"], "演练正文");
}

#[tokio::test]
async fn ambiguous_result_is_not_retried_or_leaked() {
    let (driver, shared) = local().await;
    shared.lock().unwrap().ambiguous = true;
    let result = driver.send("演练甲群", "测试").await.unwrap();
    assert_eq!(result["uncertain"], true);
    assert_eq!(result["ok"], false);
    assert!(!result.to_string().contains("sensitive"));
    assert_eq!(shared.lock().unwrap().actions.len(), 2);
}

type Requests = Arc<Mutex<Vec<Value>>>;

struct MonitorFixture {
    app: Arc<crate::App>,
    shared: Shared,
    requests: Requests,
    server: tokio::task::JoinHandle<()>,
    _tmp: tempfile::TempDir,
}

/// Exercise one monitoring cycle at a time. The desktop, model and policy
/// endpoints are loopback fixtures and each test has a fresh temporary store.
async fn monitor_fixture() -> MonitorFixture {
    monitor_with_responder(|_, _| "模拟答复".into()).await
}

async fn monitor_with_responder(respond: fn(&Value, usize) -> String) -> MonitorFixture {
    use crate::{archive::Archive, models::tests::model_fixture, store::Store, App};
    let requests = Requests::default();
    let provider = Router::new()
        .route(
            "/v1/chat/completions",
            post(
                move |State(calls): State<Requests>, Json(request): Json<Value>| async move {
                    let mut calls = calls.lock().unwrap();
                    let answer = respond(&request, calls.len());
                    calls.push(request);
                    Json(json!({"choices":[{"message":{"content":answer}}]}))
                },
            ),
        )
        .with_state(requests.clone());
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", socket.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(socket, provider).await.unwrap() });
    let (tmp, models) = model_fixture(&origin);
    let (driver, shared) = local().await;
    let app = Arc::new(App {
        store: Store::init(tmp.path().join("workspace")).unwrap(),
        archive: Archive::new(tmp.path().join("archive")),
        desktop: driver,
        models,
        write: tokio::sync::Mutex::new(()),
        monitor: Default::default(),
    });
    MonitorFixture {
        app,
        shared,
        requests,
        server,
        _tmp: tmp,
    }
}

async fn monitor_flow(mode: &str, trigger: &str, delayed_preview: bool) {
    use crate::workspace;
    let MonitorFixture {
        app,
        shared,
        requests,
        server,
        _tmp,
    } = monitor_fixture().await;
    let chat = "演练甲群";
    let rule = json!({"rule":{"mode":mode,"chat":chat,"trigger":trigger,"cooldown":30},
                        "confirm_chat":chat});
    // A triggering message is already on screen when the operator enables
    // the rule. It establishes a baseline and must not invoke the model.
    {
        let mut state = shared.lock().unwrap();
        let controls = &mut state.tree["tree"]["children"];
        controls[3]["children"][0]["name"] = json!("演练甲群\n小禾：小助手 旧问题\n09:18");
        controls[4]["children"][4]["name"] = json!("小助手 旧问题");
    }
    workspace::configure(&app, rule.clone()).await.unwrap();
    workspace::poll(&app).await.unwrap();
    assert!(requests.lock().unwrap().is_empty());
    assert!(shared.lock().unwrap().actions.is_empty());
    let body = if trigger.is_empty() {
        "新问题"
    } else {
        "小助手：新问题"
    };
    {
        let mut state = shared.lock().unwrap();
        let controls = &mut state.tree["tree"]["children"];
        controls[4]["children"]
            .as_array_mut()
            .unwrap()
            .push(item(body, 411, 80));
    }
    if delayed_preview {
        // Pelorus may expose the new message before the session row refreshes.
        // The stale preview must never be used to attribute this message.
        workspace::poll(&app).await.unwrap();
        assert!(requests.lock().unwrap().is_empty());
        assert!(shared.lock().unwrap().actions.is_empty());
    }
    {
        let mut state = shared.lock().unwrap();
        let clock = current_minute();
        state.tree["tree"]["children"][3]["children"][0]["name"] =
            json!(format!("演练甲群\n[1条] \n小禾: {body}\n{clock}"));
    }
    workspace::poll(&app).await.unwrap();
    assert_eq!(requests.lock().unwrap().len(), 1);
    if mode == "auto" {
        assert_eq!(shared.lock().unwrap().actions.len(), 2);
    }
    // Repeated polls and re-enabling the same rule must not replay history.
    workspace::poll(&app).await.unwrap();
    workspace::configure(&app, rule).await.unwrap();
    workspace::poll(&app).await.unwrap();
    server.abort();
    assert_eq!(
        app.store.decisions(chat.into()).await.unwrap()["items"],
        json!([])
    );
    let records = app
        .store
        .recent(chat.into(), String::new(), 10)
        .await
        .unwrap();
    let entries = records["items"].as_array().unwrap();
    let deliveries = app.store.summary().await.unwrap();
    let calls = requests.lock().unwrap();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0]["messages"][1]["content"], "新问题");
    assert!(!calls[0].to_string().contains("旧问题"));
    let mut expected = vec![("received", body), ("draft", "模拟答复")];
    let state = shared.lock().unwrap();
    if mode == "auto" {
        expected.push(("sent", "模拟答复"));
        assert_eq!(
            state.actions,
            vec![
                json!({"name":"type","arguments":{"text":"模拟答复","replace":false}}),
                json!({"name":"key","arguments":{"keys":"Return"}})
            ]
        );
        assert_eq!(deliveries["items"].as_array().unwrap().len(), 1);
        assert_eq!(deliveries["items"][0]["state"], "confirmed");
    } else {
        assert!(state.actions.is_empty());
        assert_eq!(deliveries["items"], json!([]));
        assert!(state.tree["tree"]["children"][1]["text"].is_null());
    }
    let actual: Vec<_> = entries
        .iter()
        .rev()
        .map(|entry| {
            (
                entry["kind"].as_str().unwrap(),
                entry["text"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(actual, expected);
}

#[tokio::test]
async fn monitor_generates_one_draft_and_never_touches_the_editor() {
    monitor_flow("draft", "小助手", false).await;
}

#[tokio::test]
async fn monitor_auto_submits_once_and_does_not_reply_to_its_own_echo() {
    monitor_flow("auto", "小助手", false).await;
}

#[tokio::test]
async fn monitor_without_trigger_waits_for_sender_then_submits_only_once() {
    monitor_flow("auto", "", true).await;
}

#[tokio::test]
async fn only_explicitly_rechecked_latest_mention_can_resume_once_after_binding() {
    use crate::workspace;
    let MonitorFixture {
        app,
        shared,
        server,
        _tmp,
        ..
    } = monitor_fixture().await;
    let chat = "演练甲群";
    let mut rule = json!({"rule":{"strategy":"persona","mode":"auto","chat":chat,"trigger":"小助手","cooldown":120,"policy":{"merge_enabled":false}},"confirm_chat":chat});
    workspace::configure(&app, rule.clone()).await.unwrap();
    workspace::poll(&app).await.unwrap();
    {
        let mut state = shared.lock().unwrap();
        let controls = &mut state.tree["tree"]["children"];
        let clock = current_minute();
        controls[3]["children"][0]["name"] =
            json!(format!("演练甲群\n小禾: @演练助手\u{2005}在吗\n{clock}"));
        controls[4]["children"].as_array_mut().unwrap().push(item(
            "@演练助手\u{2005}在吗",
            411,
            56,
        ));
    }
    workspace::poll(&app).await.unwrap();
    assert!(shared.lock().unwrap().actions.is_empty());
    rule["rule"]["self_name"] = json!("演练助手");
    rule["recheck_received_id"] = json!(1);
    rule["revision"] = json!("old");
    assert!(workspace::configure(&app, rule.clone()).await.is_err());
    rule["revision"] = json!(workspace::revision(&app.desktop.snapshot().await.unwrap()));
    workspace::configure(&app, rule.clone()).await.unwrap();
    workspace::poll(&app).await.unwrap();
    workspace::poll(&app).await.unwrap();
    assert!(workspace::configure(&app, rule).await.is_err());
    assert_eq!(shared.lock().unwrap().actions.len(), 2);
    let summary = app.store.summary().await.unwrap();
    assert_eq!(summary["received"], 1);
    assert_eq!(summary["sent"], 1);
    assert_eq!(summary["drafts"], 1);
    assert_eq!(
        app.store.decisions(chat.into()).await.unwrap()["items"][0]["lane"],
        "direct"
    );
    assert_eq!(
        app.monitor.lock().await.info()["last_decision"]["self_mention"],
        true
    );
    server.abort();
}

#[tokio::test]
async fn persona_silence_leaves_next_alias_eligible_and_uses_only_the_planned_reply() {
    use crate::workspace;
    let MonitorFixture {
        app,
        shared,
        requests,
        server,
        _tmp,
    } = monitor_fixture().await;
    let chat = "演练甲群";
    let rule = json!({
        "rule":{"strategy":"persona","mode":"auto","chat":chat,"trigger":"小助手","cooldown":120,"policy":{"merge_enabled":false}},
        "confirm_chat":chat
    });
    workspace::configure(&app, rule).await.unwrap();
    workspace::poll(&app).await.unwrap();
    assert_eq!(
        app.store.decisions(chat.into()).await.unwrap()["items"],
        json!([])
    );
    let incoming = |body: &str, y| {
        let mut state = shared.lock().unwrap();
        let controls = &mut state.tree["tree"]["children"];
        let clock = current_minute();
        controls[3]["children"][0]["name"] =
            json!(format!("{chat}\n[1条] \n小禾: {body}\n{clock}"));
        controls[4]["children"]
            .as_array_mut()
            .unwrap()
            .push(item(body, y, 56));
    };
    incoming("普通文字", 411);
    workspace::poll(&app).await.unwrap();
    let info = app.monitor.lock().await.info();
    assert_eq!(info["last_decision"]["decision"], "silent");
    assert_eq!(info["last_decision"]["score"], -20);
    assert_eq!(
        app.store.decisions(chat.into()).await.unwrap()["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert!(shared.lock().unwrap().actions.is_empty());
    assert_eq!(app.store.summary().await.unwrap()["items"], json!([]));

    // No prefix and no wait for the keyword strategy's 120-second cooldown.
    incoming("小风", 467);
    workspace::poll(&app).await.unwrap();
    let info = app.monitor.lock().await.info();
    assert_eq!(info["last_decision"]["decision"], "reply");
    assert_eq!(info["last_decision"]["lane"], "passive");
    assert_eq!(shared.lock().unwrap().actions.len(), 2);
    // Neither the local echo nor the subsequent unchanged frame can trigger a plan.
    workspace::poll(&app).await.unwrap();
    workspace::poll(&app).await.unwrap();
    server.abort();
    let deliveries = app.store.summary().await.unwrap();
    assert_eq!(deliveries["items"].as_array().unwrap().len(), 1);
    assert_eq!(deliveries["items"][0]["state"], "confirmed");
    assert_eq!(requests.lock().unwrap().len(), 1);
    let data = app.store.decisions(chat.into()).await.unwrap();
    let calls = data["items"].as_array().unwrap();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0]["chat"], chat);
    assert_eq!(calls[0]["decision"], "reply");
    assert_eq!(calls[1]["decision"], "silent");
    assert_eq!(
        shared.lock().unwrap().actions,
        vec![
            json!({"name":"type","arguments":{"text":"模拟答复","replace":false}}),
            json!({"name":"key","arguments":{"keys":"Return"}})
        ]
    );
}

#[test]
fn qt_fractional_scale_can_differ_from_the_compositor() {
    let mut d = desktop();
    d["windows"][0]["rect"] = json!([0, 0, 1500, 1000]);
    let mut data = payload();
    data["rect"] = geometry(0, 0, 1500, 1000);
    let f = Frame::parse(Window::parse(&d).unwrap(), &data).unwrap();
    assert_eq!(f.session("演练乙群").unwrap().point, Some([194, 212]));
}
#[tokio::test]
async fn empty_contacts_can_return_to_chats_but_not_when_search_is_active() {
    let (driver, shared) = local().await;
    let mut data = payload();
    let mut bar = control("tool bar", "导航", geometry(0, 0, 55, 800));
    bar["children"] = json!([control("button", "微信", geometry(0, 80, 55, 40))]);
    let mut field = control("text", "搜索", Value::Null);
    field["states"]["focused"] = json!(true);
    data["tree"]["children"] = json!([
        bar,
        control("list", "通讯录", geometry(55, 0, 260, 800)),
        field
    ]);
    shared.lock().unwrap().tree = data.clone();
    assert_ne!(driver.poll_snapshot().await.unwrap()["verified"], true);
    assert!(shared.lock().unwrap().actions.is_empty());
    data["tree"]["children"][2]["states"]["focused"] = json!(false);
    {
        let mut f = shared.lock().unwrap();
        f.tree = data;
        f.on_select = Some(payload());
    }
    assert_eq!(driver.poll_snapshot().await.unwrap()["verified"], true);
    assert_eq!(
        shared.lock().unwrap().actions,
        vec![json!({"name":"click","arguments":{"at":[27,100]}})]
    );
}

#[test]
fn qt_quote_has_one_author_and_cannot_borrow_a_mention_from_the_excerpt() {
    let quote = "引用 其他人 的消息 : @小风\u{2005}几点下班？";
    for (body, expected) in [("好的", ""), ("@小风\u{2005}在吗", "小风")] {
        let mut data = payload();
        let preview = format!("[1条] [有人@我] 小禾: {body}\n{quote}");
        let (hint, _, priority) = session_hint(&preview, "小风").unwrap();
        assert_eq!(hint.sender, "小禾");
        assert_eq!(hint.body, body);
        assert_eq!(priority, !expected.is_empty());
        data["tree"]["children"][3]["children"][0]["name"] =
            json!(format!("演练甲群\n{preview}\n09:20"));
        data["tree"]["children"][4]["children"][4]["name"] = json!(format!("{body}\n{quote}"));
        let summary = read(&data).summary();
        let last = &summary["messages"][2];
        assert_eq!(last["sender"], "小禾");
        assert_eq!(last["text"], body);
        assert_eq!(last["quoted_target"], "其他人");
        assert_eq!(last["self_mention"], expected);
    }
    assert!(session_hint("甲: 好的\n引用 乙 的消息 : @小风 在吗\n附加行", "小风").is_none());
}
#[test]
fn withdrawal_is_a_boundary_and_keeps_the_previous_row_unattributed() {
    let mut data = payload();
    let body = "某人撤回了一条消息";
    data["tree"]["children"][3]["children"][0]["name"] = json!(format!("演练甲群\n{body}\n09:20"));
    data["tree"]["children"][4]["children"][4] = item(body, 331, 35);
    let summary = read(&data).summary();
    assert_eq!(summary["messages"][2]["kind"], "system");
    assert_eq!(summary["messages"][2]["sender"], "");
    assert_eq!(summary["messages"][1]["sender"], "");
    data["tree"]["children"][4]["children"][4] = item(body, 331, 80);
    assert_eq!(read(&data).summary()["messages"][2]["kind"], "text");
}

#[tokio::test]
async fn native_card_must_match_and_unquoted_echo_is_uncertain() {
    for (wrong, corrupt) in [(true, false), (false, true), (false, false)] {
        let (driver, shared) = local().await;
        {
            let mut state = shared.lock().unwrap();
            state.wrong_author = wrong;
            state.corrupt_echo = corrupt;
        }
        let rev = crate::workspace::revision(&driver.snapshot().await.unwrap());
        let q = Quote {
            sender: "小禾".into(),
            text: "好的".into(),
        };
        let result = driver.send_bound("演练甲群", "了解", &rev, Some(&q)).await;
        if wrong {
            assert!(result.is_err());
            assert!(shared
                .lock()
                .unwrap()
                .actions
                .iter()
                .all(|v| v["name"] == "click"));
            assert_eq!(driver.snapshot().await.unwrap()["draft"], true);
        } else {
            let out = result.unwrap();
            assert_eq!(out["confirmed"], !corrupt);
            assert_eq!(out["uncertain"], corrupt);
            assert_eq!(
                shared
                    .lock()
                    .unwrap()
                    .actions
                    .iter()
                    .filter(|v| v["name"] == "key")
                    .count(),
                1
            );
        }
    }
}
#[test]
fn duplicate_body_or_unverified_author_never_selects_a_quote() {
    let mut p = payload();
    let q = Quote {
        sender: "小禾".into(),
        text: "好的".into(),
    };
    assert!(read(&p).quote_point(&p, &q).is_ok());
    let bad = Quote {
        sender: "另一位".into(),
        text: q.text.clone(),
    };
    assert!(read(&p).quote_point(&p, &bad).is_err());
    p["tree"]["children"][4]["children"][2]["name"] = json!("好的");
    assert!(read(&p).quote_point(&p, &q).is_err());
}

// A real detached chat is shorter than the popup opened on its last row.
// Both the root and the right-click position are in Qt screen coordinates.
fn detached_quote_menu(photo: bool, scale: i32) -> (Frame, Value, Value) {
    let (mut d, main, mut child) = muted_room();
    let rect = json!([1050, 138, 598 * scale, 640 * scale]);
    d["windows"][1]["rect"] = rect.clone();
    child["rect"] = rect;
    child["tree"]["bounds"] = geometry(1050, 138, 598, 640);
    let list = &mut child["tree"]["children"][3];
    list["bounds"] = geometry(1051, 190, 596, 488);
    let (label, y, h) = if photo {
        ("图片", 530, 130)
    } else {
        ("好的", 557, 88)
    };
    list["children"] = json!([control("list item", label, geometry(1051, y, 596, h))]);
    let main = Frame::parse(Window::parse(&d).unwrap(), &main).unwrap();
    let window = main.window.room(&d, "演练甲群").unwrap().unwrap();
    let room = Frame::project(window, &child, Some(main.session("演练甲群").unwrap())).unwrap();
    let (at, query) = if photo {
        room.photo_quote_point(&child, 0).unwrap()
    } else {
        room.quote_point(
            &child,
            &Quote {
                sender: "小禾".into(),
                text: label.into(),
            },
        )
        .unwrap()
    };
    let x = if photo { 1153 } else { 1137 };
    assert_eq!(query["anchor"], json!([x, 604]));
    assert_eq!(query["rect"], json!([1050, 138, 598, 640]));
    assert_eq!(
        at,
        [
            1050 + (x - 1050) * scale as i64 + scale as i64 / 2,
            138 + 466 * scale as i64 + scale as i64 / 2
        ]
    );
    let response = json!({"ok":true,"kind":"quote","count":1,"pid":400,
        "rect":[1050,138,598,640],"anchor":[x,604],"popup":[x,604,162,360],
        "item":[x,884,162,32],"copy":[x,608,162,32],"x":x+81,"y":900});
    (room, query, response)
}

#[test]
fn verified_text_and_image_quote_menu_may_extend_below_the_detached_chat() {
    for photo in [false, true] {
        let (room, query, out) = detached_quote_menu(photo, 1);
        let x = if photo { 1234 } else { 1218 };
        assert_eq!(room.menu_point(&query, &out).unwrap(), [x, 900]);
        let (room, query, out) = detached_quote_menu(photo, 2);
        assert_eq!(
            room.menu_point(&query, &out).unwrap(),
            [1050 + 2 * (x - 1050) + 1, 1663]
        );
    }
}

#[test]
fn outside_quote_requires_the_same_anchor_process_and_exact_popup_rows() {
    let (room, query, out) = detached_quote_menu(false, 1);
    let bare = json!({"ok":true,"count":1,"x":1218,"y":900});
    assert!(room.menu_point(&query, &bare).is_err());
    for (k, v) in [
        ("pid", json!(999)),
        ("count", json!(2)),
        ("kind", json!("search")),
        ("anchor", json!([1137, 600])),
        ("rect", json!([1050, 139, 598, 640])),
        ("popup", json!([1137, 550, 162, 450])),
        ("popup", json!([1137, 604, 162, 4000])),
        ("copy", json!([1137, 884, 162, 32])),
        ("copy", Value::Null),
        ("item", json!([1137, 960, 162, 32])),
        ("x", json!(1219)),
        ("y", json!(899)),
    ] {
        let mut altered = out.clone();
        altered[k] = v;
        assert!(room.menu_point(&query, &altered).is_err(), "{altered}");
    }
    let mut wrong = query.clone();
    wrong["kind"] = json!("mention");
    assert!(room.menu_point(&wrong, &out).is_err());
    // A matching coordinate in both payloads is insufficient if the menu
    // is far from the original right-click, or the click is outside the room.
    for anchor in [json!([1450, 604]), json!([1137, 964])] {
        let mut q = query.clone();
        let mut r = out.clone();
        q["anchor"] = anchor.clone();
        r["anchor"] = anchor;
        assert!(room.menu_point(&q, &r).is_err());
    }
}
