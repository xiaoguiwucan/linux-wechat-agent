use super::*;

const GROUP: &str = "演练历史甲群";
const SELF: &str = "演练本机";

fn ts(time: &str) -> i64 {
    chrono::DateTime::parse_from_rfc3339(&format!("{time}+08:00"))
        .unwrap()
        .timestamp()
}

fn incoming(body: &str, minute: &str) -> Value {
    json!({"kind":"text","text":body,"time":minute,"sender":""})
}

fn view(messages: Vec<Value>, author: &str, time: &str) -> Value {
    let mut messages = messages;
    let last = messages.last_mut().unwrap();
    last["sender"] = json!(author);
    let preview = format!("{}: {}", author, text(last, "text"));
    json!({"window_id":19,"logged_in":true,"verified":true,"detached_verified":true,
        "focused":false,"popup":false,"draft":false,"panel_open":false,"searching":false,
        "group":true,"active":GROUP,"sessions":[{"name":GROUP,"selected":true,"duplicate":false,"preview":preview,"time":time}],
        "messages":messages})
}

#[test]
fn only_the_matching_named_tail_has_an_independent_clock() {
    let frame = view(
        vec![
            incoming("先前消息", "昨天 23:41"),
            incoming("现在接着聊", "昨天 23:41"),
        ],
        "小禾",
        "00:03",
    );
    let parsed = extract(&frame, GROUP, SELF, ts("2026-12-31T00:03:15")).unwrap();
    assert_eq!(parsed.len(), 2);
    assert!(!parsed[0].row.verified);
    assert!(parsed[0].row.sender.is_empty());
    assert_eq!(parsed[0].row.at, ts("2026-12-30T23:41:00"));
    let r = &parsed[1].row;
    assert!(r.verified);
    assert_eq!(r.body, "现在接着聊");
    assert_eq!(r.sender, "小禾");
    assert_eq!(r.at, ts("2026-12-31T00:03:00"));
}

fn mark(room: &mut Room, frame: &Value, now: i64, tick: Instant) -> Vec<HistoryRow> {
    room.remember(SELF, extract(frame, GROUP, SELF, now).unwrap(), tick);
    room.recent(SELF, tick).unwrap()
}

#[test]
fn native_agreement_is_required_even_for_mentions_and_replies() {
    let now = ts("2027-01-01T20:10:33");
    let mut frame = view(vec![incoming("@演练本机 在吗", "20:10")], "小禾", "20:10");
    let r = &mut frame["messages"][0];
    r["quoted_target"] = json!(SELF);
    r["quote_text"] = json!("只是前一句");
    let first = extract(&frame, GROUP, SELF, now).unwrap().remove(0).row;
    assert!(first.verified);
    assert_eq!(first.sender, "小禾");
    assert_eq!(first.body, "@演练本机 在吗");
    for (pointer, value) in [
        ("/logged_in", json!(false)),
        ("/verified", json!(false)),
        ("/active", json!("其他群")),
        ("/group", json!(false)),
        ("/window_id", Value::Null),
        ("/detached_verified", json!(false)),
        ("/draft", json!(true)),
        ("/popup", json!(true)),
        ("/panel_open", json!(true)),
        ("/searching", json!(true)),
        ("/sessions/0/selected", json!(false)),
        ("/sessions/0/duplicate", json!(true)),
        ("/sessions/0/name", json!("别的群")),
    ] {
        let mut unsafe_frame = frame.clone();
        *unsafe_frame.pointer_mut(pointer).unwrap() = value;
        assert!(
            extract(&unsafe_frame, GROUP, SELF, now).is_err(),
            "{pointer}"
        );
    }
    for alternative in ["小禾: 不同原文", "小白：@演练本机 在吗", "未知"] {
        let mut changed = frame.clone();
        changed["sessions"][0]["preview"] = json!(alternative);
        let row = extract(&changed, GROUP, SELF, now).unwrap().remove(0).row;
        assert!(!row.verified && row.sender.is_empty());
    }
    frame["verified_authors"] = json!({"0":"小白"});
    let row = extract(&frame, GROUP, SELF, now).unwrap().remove(0).row;
    assert!(!row.verified && row.sender.is_empty());
    assert!(!row.reason.contains("小白") && !row.reason.contains("小禾"));
}

#[test]
fn historical_rows_do_not_infer_owners_or_store_controls_and_echoes() {
    let now = ts("2027-01-01T12:10:21");
    let mut owned = incoming("自己的话", "12:08");
    owned["own"] = json!(true);
    let mut frame = view(
        vec![
            owned,
            json!({"kind":"system","text":"有人撤回了一条消息"}),
            incoming("我说了：谢谢", "12:08"),
            incoming("同意", "12:08"),
            incoming("自己已收到", "12:09"),
        ],
        SELF,
        "12:10",
    );
    frame["verified_authors"] = json!({"3":"小予"});
    let rows = extract(&frame, GROUP, SELF, now).unwrap();
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|v| !v.row.verified));
    assert!(rows[0].row.sender.is_empty());
    assert_eq!(rows[1].row.sender, "小予");
    for author in ["我", "自己", "Me", "YOU", SELF] {
        let view = view(vec![incoming("本机回复", "12:10")], author, "12:10");
        assert!(extract(&view, GROUP, SELF, now).unwrap().is_empty());
    }
}

#[test]
fn same_content_preserves_multiplicity_but_never_guesses_an_author() {
    let frame = view(
        vec![incoming("收到", "11:50"), incoming("收到", "11:50")],
        "小禾",
        "11:50",
    );
    let now = ts("2027-01-01T11:50:33");
    let first = extract(&frame, GROUP, SELF, now).unwrap();
    let later = extract(&frame, GROUP, SELF, now + 6).unwrap();
    assert_eq!(first.len(), 2);
    assert_ne!(first[0].row.uid, first[1].row.uid);
    for i in 0..2 {
        let r = &first[i].row;
        assert!(!r.verified && r.sender.is_empty());
        assert_eq!(r.uid, later[i].row.uid);
        assert_eq!(r.uid.len(), 64);
        assert!(r.uid.chars().all(|c| c.is_ascii_hexdigit()));
    }
    let a = view(vec![incoming("收到", "11:50")], "小禾", "11:50");
    let b = view(vec![incoming("收到", "11:50")], "小予", "11:50");
    let mut room = Room::default();
    let tick = Instant::now();
    let first = mark(&mut room, &a, now, tick).remove(0);
    for frame in [&b, &b] {
        let rows = mark(&mut room, frame, now, tick);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].uid, first.uid);
        assert_eq!(rows[0].sender, "小禾");
        assert!(rows[0].verified && !rows[1].verified && rows[1].sender.is_empty());
    }
}

#[test]
fn a_verified_tail_survives_a_sliding_view_and_later_divider() {
    let now = ts("2027-01-01T08:54:27");
    let tick = Instant::now();
    let mut room = Room::default();
    let a = view(
        vec![incoming("开头", "08:51"), incoming("甲说的话", "08:51")],
        "小禾",
        "08:53",
    );
    let b = view(
        vec![incoming("甲说的话", "08:51"), incoming("乙说的话", "08:51")],
        "小予",
        "08:54",
    );
    let first = mark(&mut room, &a, now, tick);
    for seconds in [1, 2] {
        let rows = mark(&mut room, &b, now, tick + Duration::from_secs(seconds));
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[1].uid, first[1].uid);
        assert_eq!(rows[1].at, ts("2027-01-01T08:53:00"));
        assert!(rows[1].verified && rows[2].verified);
        assert_eq!(rows[1].sender, "小禾");
        assert_eq!(rows[2].sender, "小予");
    }
    assert!(room.recent(SELF, tick + Duration::from_secs(12)).is_none());
    room.prune(tick + RETAIN + Duration::from_secs(3));
    assert!(room.visible.is_empty() && room.prior.is_empty());
}

#[test]
fn a_later_unattributed_repeat_cannot_inherit_the_first_speaker() {
    let now = ts("2027-01-01T12:30:01");
    let tick = Instant::now();
    let mut room = Room::default();
    let old = view(vec![incoming("同意", "11:05")], "小禾", "11:05");
    let later = view(
        vec![incoming("同意", "12:24"), incoming("继续", "12:24")],
        "小予",
        "12:29",
    );
    mark(&mut room, &old, now, tick);
    let rows = mark(&mut room, &later, now, tick + Duration::from_secs(1));
    assert_eq!(rows.len(), 3);
    assert_ne!(rows[0].uid, rows[1].uid);
    assert!(rows[0].verified && rows[0].sender == "小禾");
    assert!(!rows[1].verified && rows[1].sender.is_empty());
    assert!(rows[2].verified && rows[2].sender == "小予");
    assert!(room.recent("别的账号", tick).is_none());
    assert!(room.recent(SELF, tick).is_none());
}

#[test]
fn stable_uid_for_relative_beijing_times_and_no_wall_time_guess() {
    let before = ts("2026-12-31T23:59:46");
    let after = ts("2027-01-01T00:03:18");
    let sample = |clock: &str| view(vec![incoming("跨年", "23:52")], "小禾", clock);
    let original = extract(&sample("23:59"), GROUP, SELF, before)
        .unwrap()
        .remove(0)
        .row;
    for observed in [
        "昨天 23:59",
        "昨天 晚上11:59",
        "12月31日 23:59",
        "2026-12-31 23:59",
    ] {
        let row = extract(&sample(observed), GROUP, SELF, after)
            .unwrap()
            .remove(0)
            .row;
        assert!(row.verified);
        assert_eq!(row.at, ts("2026-12-31T23:59:00"));
        assert_eq!(row.uid, original.uid);
    }
    for observed in ["", "昨天", "23:59", "00:05"] {
        let row = extract(&sample(observed), GROUP, SELF, after)
            .unwrap()
            .remove(0)
            .row;
        assert!(!row.verified);
        assert_eq!(row.at, 0);
    }
    let mut room = Room::default();
    let tick = Instant::now();
    let first = mark(&mut room, &sample("昨天 23:59"), after, tick);
    let frozen = mark(
        &mut room,
        &sample("昨天 23:59"),
        after + 86400,
        tick + Duration::from_secs(4),
    );
    assert_eq!(frozen.len(), 1);
    assert_eq!(frozen[0].uid, first[0].uid);
    assert_eq!(frozen[0].at, first[0].at);
}

#[test]
fn named_preview_can_promote_a_review_under_the_same_identifier() {
    let mut room = Room::default();
    let now = ts("2027-01-01T00:02:30");
    let tick = Instant::now();
    let named = view(vec![incoming("明天一起出发", "")], "小禾", "00:02");
    let mut pending = named.clone();
    pending["messages"][0]["sender"] = json!("");
    pending["sessions"][0]["preview"] = json!("加载中");
    let earlier = mark(&mut room, &pending, now, tick);
    let actual = mark(&mut room, &named, now, tick + Duration::from_secs(1));
    assert_eq!(actual.len(), 1);
    assert_eq!(actual[0].uid, earlier[0].uid);
    assert!(actual[0].verified && !earlier[0].verified);
}

#[test]
fn classify_only_supported_media_and_never_invent_file_contents() {
    let now = ts("2027-01-01T12:02:21");
    let frame = view(
        vec![
            json!({"kind":"sticker","text":"[表情]"}),
            json!({"kind":"voice","text":"[语音]"}),
            json!({"kind":"video","text":"[视频]"}),
            json!({"kind":"text","text":"[文件] 资料"}),
            json!({"kind":"image","text":"[图片]","image_candidate":true}),
        ],
        "小禾",
        "12:02",
    );
    let rows = extract(&frame, GROUP, SELF, now).unwrap();
    assert_eq!(
        rows.iter().map(|v| v.row.kind.as_str()).collect::<Vec<_>>(),
        ["sticker", "voice", "video", "link_or_file", "image"]
    );
    assert!(rows[4].row.verified);
    assert_eq!(rows[4].row.body, "[图片]");
    let mut fake = frame;
    fake["messages"][4]["image_candidate"] = json!(false);
    assert!(!extract(&fake, GROUP, SELF, now).unwrap()[4].row.verified);
}

#[test]
fn passive_cache_is_opt_in_bounded_and_forgets_a_signed_out_desktop() {
    let tick = Instant::now();
    let stamp = ts("2027-01-01T21:46:27");
    let rules = [Rule {
        chat: GROUP.into(),
        self_name: SELF.into(),
        mode: "auto".into(),
        ..Rule::default()
    }];
    let child = view(
        (0..(LIMIT + 30))
            .map(|i| incoming(&format!("资料{i}"), "21:41"))
            .collect(),
        "小禾",
        "21:46",
    );
    let mut frame = json!({"logged_in":true,"detached":[child]});
    let mut cache = Rooms::new();
    observe_at(&mut cache, &frame, &rules, stamp, tick);
    assert!(cache.is_empty());
    configure_rooms(&mut cache, vec![GROUP.into()]);
    observe_at(&mut cache, &frame, &rules, stamp, tick);
    let held = cache.get_mut(GROUP).unwrap().recent(SELF, tick).unwrap();
    assert_eq!(held.len(), LIMIT);
    assert!(held.last().unwrap().verified);
    frame["detached"][0]["messages"] = json!([incoming("窗口移动", "21:46")]);
    observe_at(&mut cache, &frame, &rules, stamp, tick);
    assert_eq!(
        cache
            .get_mut(GROUP)
            .unwrap()
            .recent(SELF, tick)
            .unwrap()
            .len(),
        LIMIT
    );
    frame["signed_out"] = json!(true);
    observe_at(&mut cache, &frame, &rules, stamp, tick);
    assert!(cache.get_mut(GROUP).unwrap().recent(SELF, tick).is_none());
    configure_rooms(&mut cache, vec![]);
    assert!(cache.is_empty());
}

#[tokio::test]
async fn fallback_from_an_unfocused_room_only_uses_get_and_never_blocks_a_live_write() {
    use crate::desktop::{tests::muted_room, Endpoint};
    use axum::{extract::Request, http::StatusCode, Json, Router};
    use std::sync::{Arc, Mutex};
    use tokio::sync::{Notify, RwLock};
    let (mut desktop, main, child) = muted_room();
    desktop["windows"][1]["focused"] = json!(false);
    let requests = Arc::new(Mutex::new(Vec::new()));
    let reading = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let entry = Arc::clone(&reading);
    let stop = Arc::clone(&release);
    let log = Arc::clone(&requests);
    let api = Router::new().fallback(move |request: Request| {
        let route = format!("{} {}", request.method(), request.uri().path());
        log.lock().unwrap().push(route.clone());
        let response = match route.as_str() {
            "GET /api/pelorus/desktop" => Some(desktop.clone()),
            "GET /api/pelorus/window/4/tree" => Some(main.clone()),
            "GET /api/pelorus/window/18/tree" => Some(child.clone()),
            _ => None,
        };
        let entry = Arc::clone(&entry);
        let stop = Arc::clone(&stop);
        async move {
            if route == "GET /api/pelorus/desktop" {
                entry.notify_one();
                stop.notified().await;
            }
            response.map(Json).ok_or(StatusCode::METHOD_NOT_ALLOWED)
        }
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
    let server = tokio::spawn(async move { axum::serve(socket, api).await.unwrap() });
    let now = ts("2027-01-01T09:46:00");
    {
        let _writing = driver.lock.write().await;
        assert!(driver.read_history("演练甲群", SELF, now).await.is_err());
        assert!(requests.lock().unwrap().is_empty());
    }
    let reader = driver.clone();
    let check = tokio::spawn(async move { reader.read_history("演练甲群", SELF, now).await });
    tokio::time::timeout(Duration::from_secs(2), reading.notified())
        .await
        .unwrap();
    assert!(driver.lock.try_write().is_ok());
    release.notify_one();
    let rows = check.await.unwrap().unwrap();
    let tail = &rows.last().unwrap().row;
    assert!(tail.verified);
    assert_eq!((&*tail.sender, &*tail.body), ("小禾", "好的"));
    assert_eq!(
        *requests.lock().unwrap(),
        [
            "GET /api/pelorus/desktop",
            "GET /api/pelorus/window/4/tree",
            "GET /api/pelorus/window/18/tree"
        ]
    );
    server.abort();
}
