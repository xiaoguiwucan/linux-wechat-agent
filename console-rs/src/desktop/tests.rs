//! Local, synthetic Qt trees. No environment credentials or external endpoints.

use super::*;
use axum::{
    extract::State,
    routing::{get, post},
    Json, Router,
};
use std::sync::Mutex;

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

fn payload() -> Value {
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

fn read(data: &Value) -> Frame {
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
fn existing_matching_body_is_not_a_confirmation() {
    let before = read(&payload());
    assert!(!before.has_new_echo(&read(&payload()), "好的"));
    let mut data = payload();
    data["tree"]["children"][4]["children"]
        .as_array_mut()
        .unwrap()
        .push(item("好的", 411, 80));
    assert!(read(&data).has_new_echo(&before, "好的"));
}

#[derive(Default)]
struct Fake {
    tree: Value,
    actions: Vec<Value>,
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
            state.tree["tree"]["children"][3]["children"][0]["name"] =
                json!(format!("演练甲群\n我：{body}\n09:20"));
            let rows = state.tree["tree"]["children"][4]["children"]
                .as_array_mut()
                .unwrap();
            let last = &rows.last().unwrap()["bounds"];
            let y = last["y"].as_i64().unwrap() + last["h"].as_i64().unwrap();
            rows.push(item(body, y as i32, 80));
        }
        Some("click") => {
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
        .route(
            "/base/api/pelorus/window/4/tree",
            get(|State(s): State<Shared>| async move { Json(s.lock().unwrap().tree.clone()) }),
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

/// Exercise one real monitoring cycle at a time, without timers or a real
/// desktop. Both the model and legacy settings endpoint are loopback fixtures.
async fn monitor_flow(mode: &str) {
    use crate::{archive::Archive, models::tests::model_fixture, store::Store, workspace, App};
    type Requests = Arc<Mutex<Vec<Value>>>;
    let requests = Requests::default();
    let provider = Router::new()
        .route(
            "/api/status-lite",
            get(|| async { Json(json!({"config":{"reply_sender":{"enabled":false}}})) }),
        )
        .route(
            "/v1/chat/completions",
            post(
                |State(calls): State<Requests>, Json(request): Json<Value>| async move {
                    calls.lock().unwrap().push(request);
                    Json(json!({"choices":[{"message":{"content":"模拟答复"}}]}))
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
        legacy: origin,
        http: reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(2))
            .build()
            .unwrap(),
        store: Store::init(tmp.path().join("workspace")).unwrap(),
        archive: Archive::new(tmp.path().join("archive")),
        desktop: driver,
        models,
        write: tokio::sync::Mutex::new(()),
        monitor: Default::default(),
    });
    let chat = "演练甲群";
    let rule = json!({"rule":{"mode":mode,"chat":chat,"trigger":"小助手","cooldown":30},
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
    {
        let mut state = shared.lock().unwrap();
        let controls = &mut state.tree["tree"]["children"];
        controls[3]["children"][0]["name"] = json!("演练甲群\n小禾：小助手：新问题\n09:19");
        controls[4]["children"]
            .as_array_mut()
            .unwrap()
            .push(item("小助手：新问题", 411, 80));
    }
    workspace::poll(&app).await.unwrap();
    // Repeated polls and re-enabling the same rule must not replay history.
    workspace::poll(&app).await.unwrap();
    workspace::configure(&app, rule).await.unwrap();
    workspace::poll(&app).await.unwrap();
    server.abort();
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
    let mut expected = vec![("received", "小助手：新问题"), ("draft", "模拟答复")];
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
    monitor_flow("draft").await;
}

#[tokio::test]
async fn monitor_auto_submits_once_and_does_not_reply_to_its_own_echo() {
    monitor_flow("auto").await;
}
