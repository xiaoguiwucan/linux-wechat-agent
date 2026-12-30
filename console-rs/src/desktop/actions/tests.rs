//! Only synthetic controls from a loopback-only mock. No credentials, real
//! desktop actions, database reads, clipboard operations or Docker access.
use super::*;
use axum::{
    extract::State,
    routing::{get, post},
    Json, Router,
};
use std::sync::{Arc, Mutex};
use tokio::sync::RwLock;

fn desktop() -> Value {
    json!({"wm":true,"windows":[{"id":4,"pid":56,"app_id":"wechat","title":"微信","rect":[0,0,1200,800],"type":"normal","mapped":true,"scale":1,"focused":true}]})
}

fn node(role: &str, name: &str, bounds: [i32; 4]) -> Value {
    json!({"role":role,"name":name,"text":null,"states":{"showing":true,"enabled":true},"bounds":bounds,"children":[]})
}
fn payload(title: &str) -> Value {
    let mut root = node("frame", "微信", [0, 0, 1200, 800]);
    let mut header = node("label", &format!("{title}(8)"), [350, 15, 300, 30]);
    header["children"] = json!([
        node("label", title, [350, 15, 130, 30]),
        node("label", "(8)", [480, 15, 18, 30])
    ]);
    let mut field = node("text", title, [320, 650, 805, 80]);
    field["states"]["focused"] = json!(true);
    field["states"]["editable"] = json!(true);
    let mut send = node("button", "发送", [1120, 750, 60, 36]);
    send["states"]["enabled"] = json!(false);
    let mut sessions = node("list", "会话", [30, 80, 250, 720]);
    let mut row = node(
        "list item",
        &format!("{title}\n小禾：好的\n09:18"),
        [30, 80, 250, 60],
    );
    row["states"]["selected"] = json!(true);
    sessions["children"] = json!([row]);
    let mut messages = node("list", "消息", [280, 80, 920, 540]);
    messages["children"] = json!([node("list item", "好的", [280, 240, 920, 74])]);
    let search = node("text", "搜索", [40, 10, 200, 30]);
    root["children"] = json!([header, field, send, sessions, messages, search]);
    json!({"id":4,"rect":[0,0,1200,800],"tree":root})
}
fn list(mention: bool) -> Value {
    let mut view = node(
        "list",
        if mention { "提醒谁" } else { "搜索结果" },
        [350, 120, 360, 440],
    );
    view["children"] = if mention {
        json!([
            node("list item", "所有人", [350, 120, 360, 32]),
            node("list item", "阿棠", [350, 152, 360, 32])
        ])
    } else {
        json!([
            node("list item", "联系人", [350, 120, 360, 32]),
            node("list item", "目标群", [350, 152, 360, 64]),
            node("list item", "群聊", [350, 216, 360, 32]),
            node("list item", "目标群", [350, 248, 360, 64])
        ])
    };
    view
}

#[test]
fn popup_must_be_a_single_same_process_transient() {
    let pin = Window::parse(&desktop()).unwrap();
    let mut screen = desktop();
    let child = json!({"id":6,"type":"utility","pid":56,"app_id":"wechat","parent":4,"mapped":true,"rect":[30,80,320,400]});
    screen["windows"]
        .as_array_mut()
        .unwrap()
        .push(child.clone());
    let popup = pin.transient(&screen).unwrap().unwrap();
    assert!(popup.covers([40, 90]));
    assert!(!popup.covers([30, 480]));
    for (k, v) in [
        ("parent", json!(9)),
        ("pid", json!(91)),
        ("app_id", json!("other")),
        ("type", json!("dialog")),
    ] {
        let mut wrong = screen.clone();
        wrong["windows"][1][k] = v;
        assert!(pin.transient(&wrong).is_err());
    }
    screen["windows"].as_array_mut().unwrap().push(child);
    assert!(pin.transient(&screen).is_err());
}
#[test]
fn no_web_previews_duplicate_hidden_or_partial_candidates() {
    let q = Query {
        kind: Kind::Search,
        name: "演练组",
    };
    let mut rows = Vec::new();
    let row = |label: &str, height, point| Candidate {
        label: label.into(),
        height,
        point,
    };
    rows.push(row("搜索网络结果", 32, Some([42, 12])));
    rows.push(row("演练组", 64, Some([42, 42])));
    rows.push(row("联系人", 32, Some([42, 48])));
    rows.push(row("演练组", 64, Some([42, 50])));
    rows.push(row("群聊", 32, Some([42, 120])));
    rows.push(row("另一组\n演练组", 64, Some([42, 140])));
    assert_eq!(q.pick(&rows, false, true).unwrap(), None);
    rows.push(row("演练组", 64, Some([42, 156])));
    assert_eq!(q.pick(&rows, false, true).unwrap(), Some([42, 156]));
    rows.push(row("演练组", 64, None));
    assert!(q.pick(&rows, false, true).is_err());
    assert!(q.pick(&rows[4..], false, true).is_err());
    let q = Query {
        kind: Kind::Mention,
        name: "阿棠",
    };
    assert!(q.pick(&rows, false, true).is_err());
    let mut data = payload("演练组");
    let pin = Window::parse(&desktop()).unwrap();
    data["tree"]["children"][4]["children"][0]["children"] = json!([list(true)]);
    assert_eq!(pin.choice(&data, &q).unwrap(), None);
    let mut clipped = list(true);
    clipped["children"][1]["bounds"] = json!([350, 540, 360, 32]);
    data["tree"]["children"]
        .as_array_mut()
        .unwrap()
        .push(clipped);
    assert!(pin.choice(&data, &q).is_err());
    for name in [
        "@所有人",
        "全体成员",
        "every one",
        "All Members",
        "@张三",
        "@",
        "a\nb",
        "\u{200b}张三",
    ] {
        assert!(member_name(name).is_err());
    }
}

#[test]
fn login_only_targets_a_real_enabled_control_outside_chat() {
    let mut data = payload("演练组");
    let button = node("push button", "进入微信", [800, 500, 90, 40]);
    let at = |p: &Value| {
        Frame::parse(Window::parse(&desktop()).unwrap(), p)
            .unwrap()
            .login_point(p)
    };
    data["tree"]["children"]
        .as_array_mut()
        .unwrap()
        .push(button.clone());
    assert!(at(&data).is_err());
    data["tree"]["children"] = json!([button]);
    assert_eq!(at(&data).unwrap(), [845, 520]);
    data["tree"]["children"][0]["states"]["enabled"] = json!(false);
    assert!(at(&data).is_err());
    data["tree"]["children"] = json!([button, button]);
    assert!(at(&data).is_err());
    for (role, name, state) in [
        ("image", "二维码", "qr_required"),
        ("label", "请使用手机微信扫码登录", "qr_required"),
        ("label", "请在手机上确认登录", "waiting_mobile_confirm"),
    ] {
        data["tree"]["children"] = json!([button, node(role, name, [770, 360, 180, 80])]);
        let frame = Frame::parse(Window::parse(&desktop()).unwrap(), &data).unwrap();
        assert_eq!(frame.summary()["login_state"], state);
        assert!(at(&data).is_err());
    }
}

struct Server {
    tree: Value,
    rich: bool,
    ambiguous: bool,
    events: Vec<Value>,
}
type Shared = Arc<Mutex<Server>>;

async fn dispatch(State(server): State<Shared>, Json(event): Json<Value>) -> Json<Value> {
    let mut s = server.lock().unwrap();
    s.events.push(event.clone());
    let rich = s.rich;
    let ambiguous = s.ambiguous;
    let tree = &mut s.tree["tree"]["children"];
    match event["name"].as_str().unwrap() {
        "type" => {
            let value = event["arguments"]["text"].as_str().unwrap();
            if tree[5]["states"]["focused"] == true {
                tree[5]["text"] = json!(value);
                tree.as_array_mut().unwrap().push(list(false));
            } else {
                let prev = tree[1]["text"].as_str().unwrap_or_default();
                tree[1]["text"] = json!(format!("{prev}{value}"));
                tree[2]["states"]["enabled"] = json!(true);
                if value.starts_with('@') {
                    tree.as_array_mut().unwrap().push(list(true));
                }
            }
        }
        "click" => {
            let at = &event["arguments"]["at"];
            if at == &json!([140, 25]) {
                tree[5]["states"]["focused"] = json!(true);
                tree[1]["states"]["focused"] = json!(false);
            } else if at == &json!([530, 280]) {
                s.tree = payload("目标群");
            } else if at == &json!([530, 168]) {
                tree[1]["text"] = if rich {
                    json!("\u{fffc} ")
                } else {
                    json!("@阿棠")
                };
                tree.as_array_mut().unwrap().pop();
            } else {
                panic!("unexpected click {at}");
            }
        }
        "key" => {
            assert_eq!(event["arguments"]["keys"], "Return");
            if ambiguous {
                return Json(json!({"failed":true,"text":"not confirmed"}));
            }
            let value = tree[1]["text"].take();
            let body = value
                .as_str()
                .unwrap()
                .trim_start_matches('\u{fffc}')
                .trim();
            let message = format!("@阿棠\u{2005}{body}");
            tree[3]["children"][0]["name"] = json!(format!("演练组\n我：{message}\n09:20"));
            tree[4]["children"].as_array_mut().unwrap().push(node(
                "list item",
                &message,
                [280, 380, 920, 74],
            ));
            tree[2]["states"]["enabled"] = json!(false);
        }
        _ => panic!("unexpected desktop action"),
    }
    Json(json!({"failed":false,"text":"ok"}))
}

async fn server() -> (Desktop, Shared) {
    let shared = Arc::new(Mutex::new(Server {
        tree: payload("演练组"),
        rich: true,
        ambiguous: false,
        events: vec![],
    }));
    let router = Router::new()
        .route("/api/pelorus/desktop", get(|| async { Json(desktop()) }))
        .route(
            "/api/pelorus/window/4/tree",
            get(|State(s): State<Shared>| async move { Json(s.lock().unwrap().tree.clone()) }),
        )
        .route("/api/pelorus/tool", post(dispatch))
        .with_state(shared.clone());
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", socket.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(socket, router).await.unwrap() });
    let ep = Endpoint::new(
        &origin,
        "mock".into(),
        "mock".into(),
        Duration::from_secs(2),
    )
    .unwrap();
    (
        Desktop {
            endpoint: Arc::new(Ok(ep)),
            lock: Arc::new(RwLock::new(())),
        },
        shared,
    )
}

#[tokio::test]
async fn search_uses_group_section_and_verifies_the_opened_recipient() {
    let (d, state) = server().await;
    let view = d.search_group("目标群").await.unwrap();
    assert_eq!(view["active"], "目标群");
    assert_eq!(view["group"], true);
    assert_eq!(state.lock().unwrap().events.len(), 3);
}

#[tokio::test]
async fn draft_never_submits_and_existing_text_is_not_replaced() {
    let (d, state) = server().await;
    let view = d
        .compose("演练组", "留给人工检查", "", false)
        .await
        .unwrap();
    assert_eq!(view["sent"], false);
    assert!(d.compose("演练组", "覆盖", "阿棠", true).await.is_err());
    assert!(d.search_group("目标群").await.is_err());
    assert_eq!(state.lock().unwrap().events.len(), 1);
}

#[tokio::test]
async fn mention_requires_a_native_token_and_matching_echo() {
    let (d, state) = server().await;
    assert!(d.compose("演练组", "请确认", "所有人", true).await.is_err());
    assert!(d.compose("演练乙群", "请确认", "阿棠", true).await.is_err());
    assert!(state.lock().unwrap().events.is_empty());
    let result = d
        .compose("演练组", "@阿棠 请确认", "阿棠", true)
        .await
        .unwrap();
    assert_eq!(result["confirmed"], true);
    assert_eq!(result["mention"]["rich"], true);
    assert_eq!(state.lock().unwrap().events.len(), 4);

    let (d, state) = server().await;
    state.lock().unwrap().rich = false;
    assert!(d.compose("演练组", "请确认", "阿棠", true).await.is_err());
    assert_eq!(state.lock().unwrap().events.len(), 2);
}
#[tokio::test]
async fn mention_never_retries_after_an_uncertain_submit() {
    let (d, state) = server().await;
    state.lock().unwrap().ambiguous = true;
    let result = d.compose("演练组", "请确认", "阿棠", true).await.unwrap();
    assert_eq!(result["uncertain"], true);
    assert_eq!(state.lock().unwrap().events.len(), 4);
}
