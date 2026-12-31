use super::*;
use crate::desktop::{tests::muted_room, Endpoint};
use axum::{extract::Request, http::StatusCode, Json, Router};
use std::sync::{Arc, Mutex};
use tokio::sync::RwLock;

const GROUP: &str = "演练甲群";
const CAPTION: &str = "\"演练甲群\"的聊天记录(8)";
const DATE: &str = "2026年12月31日 09:55";

fn stamp() -> i64 {
    chrono::DateTime::parse_from_rfc3339("2026-12-31T09:55:52+08:00")
        .unwrap()
        .timestamp()
}

fn node(role: &str, name: &str, bounds: Value) -> Value {
    json!({"role":role,"name":name,"states":{"showing":true,"enabled":true},
        "text":null,"bounds":bounds,"children":[]})
}
fn fixture(lines: &[&str]) -> (Value, Value, Value, Value) {
    let (mut desktop, main, chat) = muted_room();
    desktop["windows"][1]["focused"] = json!(false);
    desktop["windows"].as_array_mut().unwrap().push(json!({
        "id":73,"app_id":"wechat","type":"normal","pid":400,"title":CAPTION,
        "rect":[1003,273,560,720],"mapped":true,"parent":null,"modal":false,
        "minimized":false,"focused":true,"scale":1
    }));
    let bounds = json!({"x":1003,"y":273,"w":560,"h":720});
    let mut list = node(
        "list",
        "聊天记录",
        json!({"x":1004,"y":412,"w":560,"h":580}),
    );
    list["children"] = json!(lines
        .iter()
        .enumerate()
        .map(|(i, line)| node("list item", line, json!([1004, 415 + 95 * i, 558, 91])))
        .collect::<Vec<_>>());
    let mut filler = node("filler", "", bounds.clone());
    filler["children"] = json!([node("text", "搜索", json!([1004, 370, 320, 28])), list]);
    let mut root = node("frame", CAPTION, bounds.clone());
    root["children"] = json!([filler]);
    (
        desktop,
        main,
        chat,
        json!({"id":73,"rect":bounds,"tree":root}),
    )
}
fn surface(d: &Value) -> Result<Surface, String> {
    Surface::find(d, &Window::parse(d)?, GROUP)
}
fn page(d: &Value, p: &Value) -> Result<Vec<HistoryRow>, String> {
    surface(d)?.page(p, GROUP, stamp())
}
const LIST: &str = "/tree/children/0/children/1";

#[test]
fn native_page_keeps_only_visible_complete_dates_no_sender_or_history_claim() {
    let (d, _, _, p) = fixture(&[
        "小禾: @演练本机 在吗 2026年12月31日 09:55",
        "正文带时间 2026年12月30日 15:01\n还有一行 2026年12月31日 09:54",
        "没有日期 09:54",
        "过期日期格式 2026年02月29日 08:00",
        "超前时间 2026年12月31日 10:05",
        "用户贴出的时间 2026年12月31日 09:52 还有下文",
        "[图片] 2026年12月31日 09:51",
        "不在视口 2026年12月31日 09:23",
    ]);
    let rows = page(&d, &p).unwrap();
    assert_eq!(rows.len(), 3);
    assert!(rows
        .iter()
        .all(|r| !r.verified && r.sender.is_empty() && r.reason.contains("待核对")));
    assert_eq!(rows[0].body, "小禾: @演练本机 在吗");
    assert_eq!(rows[0].at, stamp() - 52);
    assert_eq!(rows[1].body, "正文带时间 2026年12月30日 15:01\n还有一行");
    assert_eq!(rows[2].kind, "image"); // partially clipped last row
    let mut filtered = p.clone();
    filtered.pointer_mut(LIST).unwrap()["children"][0]["states"]["showing"] = json!(false);
    filtered.pointer_mut(LIST).unwrap()["children"][1]["states"]["stale"] = json!(true);
    let shown = page(&d, &filtered).unwrap();
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0].uid, rows[2].uid);
}

#[test]
fn revisiting_or_reordering_a_page_does_not_create_new_ids_or_merge_equal_lines() {
    let (d, _, _, first) = fixture(&[
        "甲 2026年12月31日 09:55",
        "甲 2026年12月31日 09:55",
        "乙 2026年12月31日 09:54",
    ]);
    let (_, _, _, again) = fixture(&[
        "新内容 2026年12月31日 09:55",
        "甲 2026年12月31日 09:55",
        "甲 2026年12月31日 09:55",
    ]);
    let a = page(&d, &first).unwrap();
    let b = page(&d, &again).unwrap();
    assert_ne!(a[0].uid, a[1].uid);
    assert_eq!(a[0].uid, b[1].uid);
    assert_eq!(a[1].uid, b[2].uid);
    assert_eq!(a[0].uid.len(), 64);
    assert!(a[0].uid.chars().all(|c| c.is_ascii_hexdigit()));
    assert_ne!(
        a[0].uid,
        page(&d, &fixture(&["甲 2026年12月30日 09:55"]).3).unwrap()[0].uid
    );
}

#[test]
fn a_normal_history_surface_is_unique_pinned_and_separate_from_chat_controls() {
    let (d, _, _, p) = fixture(&["小禾 2026年12月31日 09:54"]);
    for (key, value) in [
        ("title", json!("\"别群\"的聊天记录(8)")),
        ("title", json!("“演练甲群”的聊天记录(8)")),
        ("title", json!("\"演练甲群\"的聊天记录(8) 分享")),
        ("title", json!("\"演练甲群\"的聊天记录(0)")),
        ("app_id", json!("other")),
        ("pid", json!(401)),
        ("id", json!(18)),
        ("parent", json!(18)),
        ("type", json!("utility")),
        ("minimized", json!(true)),
        ("mapped", json!(false)),
        ("modal", json!(true)),
    ] {
        let mut invalid = d.clone();
        invalid["windows"][2][key] = value;
        assert!(surface(&invalid).is_err(), "{key}");
    }
    let mut duplicate = d.clone();
    let mut second = d["windows"][2].clone();
    second["id"] = json!(74);
    second["title"] = json!("\"演练甲群\"的聊天记录(9)");
    duplicate["windows"].as_array_mut().unwrap().push(second);
    assert!(surface(&duplicate).is_err());
    let mut duplicate = p.clone();
    let list = p.pointer(LIST).unwrap().clone();
    duplicate["tree"]["children"]
        .as_array_mut()
        .unwrap()
        .push(list);
    assert!(page(&d, &duplicate).is_err());
    for (path, v) in [
        ("/id", json!(18)),
        ("/tree/role", json!("panel")),
        ("/tree/name", json!("演练甲群")),
        ("/rect/x", json!(999)),
        ("/tree/bounds/w", json!(1000)),
        ("/tree/children/0/role", json!("document")),
        ("/tree/children/0/children/1/name", json!("消息")),
    ] {
        let mut invalid = p.clone();
        *invalid.pointer_mut(path).unwrap() = v;
        assert!(page(&d, &invalid).is_err(), "{path}");
    }
}

async fn read(
    d: Value,
    main: Value,
    chat: Value,
    p: Value,
    after: Value,
) -> (Result<Vec<HistoryRow>, String>, Vec<String>) {
    let requests = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&requests);
    let api = Router::new().fallback(move |req: Request| {
        let mut log = log.lock().unwrap();
        let route = format!("{} {}", req.method(), req.uri().path());
        let response = match route.as_str() {
            "GET /api/pelorus/desktop" if log.is_empty() => Some(d.clone()),
            "GET /api/pelorus/desktop" => Some(after.clone()),
            "GET /api/pelorus/window/4/tree" => Some(main.clone()),
            "GET /api/pelorus/window/18/tree" => Some(chat.clone()),
            "GET /api/pelorus/window/73/tree" => Some(p.clone()),
            _ => None,
        };
        log.push(route);
        async move { response.map(Json).ok_or(StatusCode::METHOD_NOT_ALLOWED) }
    });
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let ep = Endpoint::new(
        &format!("http://{}", socket.local_addr().unwrap()),
        "test".into(),
        "test".into(),
        Duration::from_secs(2),
    );
    let driver = Desktop {
        endpoint: Arc::new(ep),
        lock: Arc::new(RwLock::new(())),
    };
    let task = tokio::spawn(async move { axum::serve(socket, api).await.unwrap() });
    let result = driver.native_history(GROUP, stamp()).await;
    task.abort();
    let calls = requests.lock().unwrap().clone();
    assert!(calls.iter().all(|path| path.starts_with("GET ")));
    (result, calls)
}

#[tokio::test]
async fn observing_an_already_open_window_does_not_navigate_or_change_focus() {
    let (d, main, chat, p) = fixture(&[&format!("第一条 {DATE}")]);
    let run =
        |first: Value, after: Value| read(first, main.clone(), chat.clone(), p.clone(), after);
    let (result, calls) = run(d.clone(), d.clone()).await;
    assert_eq!(result.unwrap().len(), 1);
    assert_eq!(calls.len(), 5);
    let mut missing = d.clone();
    missing["windows"].as_array_mut().unwrap().pop();
    let (unopened, calls) = run(missing.clone(), missing.clone()).await;
    assert!(unopened.is_err());
    assert_eq!(calls, ["GET /api/pelorus/desktop"]);
    assert!(run(d.clone(), missing).await.0.is_err());
    let mut wrong_count = d.clone();
    wrong_count["windows"][2]["title"] = json!("\"演练甲群\"的聊天记录(12)");
    let (result, calls) = run(wrong_count.clone(), wrong_count).await;
    assert!(result.is_err());
    assert!(!calls.iter().any(|p| p.contains("window/73")));
    let mut main_only = d.clone();
    main_only["windows"].as_array_mut().unwrap().remove(1);
    let (result, calls) = run(main_only.clone(), main_only).await;
    assert_eq!(result.unwrap().len(), 1);
    assert!(!calls.iter().any(|p| p.contains("window/18")));
}
