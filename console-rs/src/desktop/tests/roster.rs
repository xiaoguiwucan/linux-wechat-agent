//! Exercise the whole roster reader against a loopback Pelorus with a
//! collapsed member grid and a scrolling, virtualized Qt list.
use super::*;

const GROUP: &str = "演练甲群";

fn nickname(index: usize) -> String {
    // Equal display names on opposite sides of the page boundary are two
    // different people. Only the contiguous viewport overlap may be removed.
    match index {
        9 | 51 => "同名成员".to_owned(),
        _ => format!("群友{index:02}"),
    }
}

#[derive(Clone, Copy)]
enum Screen {
    Closed,
    Collapsed,
    Expanded,
    Scrolled,
}

fn frame(screen: Screen) -> Value {
    let mut data = payload();
    let nodes = data["tree"]["children"].as_array_mut().unwrap();
    nodes[0]["name"] = json!(format!("{GROUP}(53)"));
    nodes[0]["children"][1]["name"] = json!("(53)");
    nodes.push(control("button", "聊天信息", geometry(1152, 28, 32, 32)));
    let (members, add) = match screen {
        Screen::Closed => return data,
        Screen::Collapsed => (0..15, true),
        Screen::Expanded => (0..48, false),
        Screen::Scrolled => (12..53, true),
    };
    let mut pane = control("filler", "", geometry(930, 82, 270, 718));
    let mut list = control("list", "聊天成员", geometry(934, 124, 256, 624));
    let rows = members
        .map(nickname)
        .chain(add.then(|| "添加".to_owned()))
        .enumerate()
        .map(|(i, name)| {
            let x = 942 + (i % 4) as i32 * 60;
            let y = 124 + (i / 4) as i32 * 52;
            control("list item", &name, geometry(x, y, 52, 52))
        })
        .collect();
    list["children"] = Value::Array(rows);
    let mut siblings = vec![list];
    if matches!(screen, Screen::Collapsed) {
        siblings.push(control(
            "button",
            "查看更多群成员",
            geometry(954, 340, 216, 32),
        ));
    } else if matches!(screen, Screen::Expanded) {
        siblings.push(control("label", "收起", Value::Null));
    }
    pane["children"] = Value::Array(siblings);
    nodes.push(pane);
    data
}

async fn tool(State(s): State<Shared>, Json(action): Json<Value>) -> Json<Value> {
    let mut state = s.lock().unwrap();
    let args = &action["arguments"];
    let name = action["name"].as_str().unwrap_or_default();
    let header = name == "click" && args["at"] == json!([1168, 44]);
    let next = match state.actions.len() {
        0 if header => Some(Screen::Collapsed),
        1 if name == "click" && args["at"] == json!([1062, 356]) => Some(Screen::Expanded),
        2 if name == "scroll"
            && args["direction"] == "down"
            && args["amount"] == 3
            && args["at"][0]
                .as_i64()
                .is_some_and(|x| (934..1190).contains(&x))
            && args["at"][1]
                .as_i64()
                .is_some_and(|y| (124..748).contains(&y)) =>
        {
            Some(Screen::Scrolled)
        }
        3 if header => Some(Screen::Closed),
        _ => None,
    };
    state.actions.push(action);
    if let Some(screen) = next {
        state.tree = frame(screen);
    }
    Json(json!({"failed":next.is_none(),"text":"fixture"}))
}

async fn roster_fixture(tree: Value) -> (Desktop, Shared) {
    let shared = Arc::new(Mutex::new(Fake {
        tree,
        ..Fake::default()
    }));
    let router = Router::new()
        .route("/api/pelorus/desktop", get(|| async { Json(desktop()) }))
        .route(
            "/api/pelorus/window/4/tree",
            get(|State(s): State<Shared>| async move { Json(s.lock().unwrap().tree.clone()) }),
        )
        .route("/api/pelorus/tool", post(tool))
        .with_state(shared.clone());
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", socket.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(socket, router).await.unwrap() });
    let driver = Desktop {
        endpoint: Arc::new(Endpoint::new(
            &origin,
            "mock".into(),
            "fixture".into(),
            Duration::from_secs(2),
        )),
        lock: Arc::new(RwLock::new(())),
    };
    (driver, shared)
}

#[tokio::test]
async fn joins_overlapping_member_pages_and_restores_the_panel() {
    let original = frame(Screen::Closed);
    let (driver, shared) = roster_fixture(original.clone()).await;
    let (names, total) = driver.roster(GROUP).await.unwrap();
    assert_eq!(total, 53);
    assert_eq!(names, (0..53).map(nickname).collect::<Vec<_>>());
    let state = shared.lock().unwrap();
    assert_eq!(state.actions.len(), 4, "{:?}", state.actions);
    assert_eq!(state.tree, original);
}

#[tokio::test]
async fn leaves_a_user_opened_panel_alone_and_returns_just_the_visible_names() {
    let original = frame(Screen::Collapsed);
    let (driver, shared) = roster_fixture(original.clone()).await;
    let (names, total) = driver.roster(GROUP).await.unwrap();
    assert_eq!(total, 53);
    assert_eq!(names, (0..15).map(nickname).collect::<Vec<_>>());
    let state = shared.lock().unwrap();
    assert!(state.actions.is_empty());
    assert_eq!(state.tree, original);
}

#[tokio::test]
async fn refuses_a_different_room_or_a_draft_before_touching_the_panel() {
    let (driver, shared) = roster_fixture(frame(Screen::Closed)).await;
    assert!(driver.roster("演练乙群").await.is_err());
    let mut draft = frame(Screen::Closed);
    draft["tree"]["children"][1]["text"] = json!("保留中的文字");
    draft["tree"]["children"][2]["states"]["enabled"] = json!(true);
    shared.lock().unwrap().tree = draft.clone();
    assert!(driver.roster(GROUP).await.is_err());
    let state = shared.lock().unwrap();
    assert!(state.actions.is_empty());
    assert_eq!(state.tree, draft);
}
