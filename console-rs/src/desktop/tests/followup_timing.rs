//! Synthetic Qt events exercise the full scheduler, author binding, planner
//! and send checks. The loopback model never supplies an arithmetic result.
//! Both the model input and the verified correction are checked independently.
use super::multichat::{display, screen};
use super::*;
use crate::{store::Rule, workspace};
use std::time::Instant;

const ROOM: &str = "演练甲群";
const ELSEWHERE: &str = "演练乙群";
const OUTSIDE: &str = "小禾: 去逛公园";
const GOAL: &str = "帮我算一下明天几点出门";
const ARRIVAL: &str = "早上九点半要到公司";
const JOURNEY: &str = "路上要四十分钟还得提前十五分钟到";
const FACTS: [&str; 3] = [ARRIVAL, "路上要四十分钟", "还得提前十五分钟到"];

async fn fixture() -> MonitorFixture {
    let f = monitor_with_responder(|request, _| {
        // In a multi-turn exchange each missing slot needs its own question.
        // Repeating one canned answer would trigger duplicate-send protection.
        let payload: Value =
            serde_json::from_str(request["messages"][1]["content"].as_str().unwrap()).unwrap();
        let departure = &payload["departure"];
        if departure["arrival"].is_null() {
            "你几点要到？"
        } else if departure["travel_minutes"].is_null() {
            "路上得多久？"
        } else {
            "模拟答复"
        }
        .into()
    })
    .await;
    f.app
        .store
        .save_rules(&[Rule {
            chat: ROOM.into(),
            strategy: "persona".into(),
            mode: "auto".into(),
            self_name: "小风".into(),
            policy: json!({
                "merge_enabled":true, "adaptive_merge":true,
                "merge_direct_ms":800, "merge_task_ms":5000, "merge_max_wait_ms":15000,
                "session_enabled":true, "task_enabled":true, "followup_seconds":120,
                "task_seconds":600, "passive_min_interval_seconds":0,
                "send_delay_min_seconds":0, "send_delay_max_seconds":0
            }),
            ..Rule::default()
        }])
        .await
        .unwrap();
    // Only the other room is open when the watcher establishes its baseline.
    display(
        &f.shared,
        screen(ELSEWHERE, "甲: 早", OUTSIDE, &["去逛公园"]),
        None,
    );
    workspace::poll(&f.app).await.unwrap();
    f
}

fn preview(f: &MonitorFixture, sender: &str, lines: &[&str]) {
    let tail = format!("{sender}: {}", lines.last().unwrap());
    let unread = format!("[{}条] {tail}", lines.len());
    let mut transcript = vec!["早"];
    transcript.extend_from_slice(lines);
    // Clicking the correct row clears the unread badge. Older message rows
    // in the selected group do not expose their author through the Qt tree.
    display(
        &f.shared,
        screen(ELSEWHERE, &unread, OUTSIDE, &["去逛公园"]),
        Some(screen(ROOM, &tail, OUTSIDE, &transcript)),
    );
}

async fn tick(f: &MonitorFixture, start: Instant, ms: u64) {
    f.app
        .monitor
        .lock()
        .await
        .set_clock(start + Duration::from_millis(ms));
    workspace::poll(&f.app).await.unwrap();
}

async fn assert_one_delivery(f: &MonitorFixture) -> Value {
    let summary = f.app.store.summary().await.unwrap();
    assert_eq!(summary["sent"], 1, "{summary}");
    assert_eq!(summary["items"][0]["chat"], ROOM);
    assert_eq!(summary["items"][0]["state"], "confirmed");
    assert_eq!(f.app.desktop.snapshot().await.unwrap()["active"], ROOM);
    let decisions = f.app.store.decisions(ROOM.into()).await.unwrap();
    let [decision] = decisions["items"].as_array().unwrap().as_slice() else {
        panic!("{decisions}")
    };
    assert_eq!(decision["sender"], "甲");
    assert_eq!(decision["lane"], "direct");
    assert_eq!(decision["delivery"], "confirmed");
    let fake = f.shared.lock().unwrap();
    assert_eq!(fake.actions.len(), 3, "{:?}", fake.actions);
    assert_eq!(
        fake.actions[0],
        json!({"name":"click","arguments":{"at":[155,110]}})
    );
    assert_eq!(fake.actions[1]["name"], "type");
    assert_eq!(fake.actions[2]["arguments"]["keys"], "Return");
    decision.clone()
}

fn model_input(f: &MonitorFixture, n: usize) -> Value {
    let calls = f.requests.lock().unwrap();
    assert_eq!(calls.len(), n);
    serde_json::from_str(calls[n - 1]["messages"][1]["content"].as_str().unwrap()).unwrap()
}

fn assert_trip(f: &MonitorFixture, payload: &Value) {
    assert_eq!(payload["task"]["goal"], GOAL, "{payload}");
    assert_eq!(payload["task"]["constraints"], json!(FACTS), "{payload}");
    let trip = &payload["departure"];
    assert_eq!(trip["arrival"], "09:30", "{payload}");
    assert_eq!(trip["travel_minutes"], 40);
    assert_eq!(trip["early_minutes"], 15);
    assert_eq!(trip["arrive_by"], "09:15");
    assert_eq!(trip["leave_at"], "08:35");
    let fake = f.shared.lock().unwrap();
    let typed = fake
        .actions
        .iter()
        .rev()
        .find(|a| a["name"] == "type")
        .unwrap();
    assert!(
        typed["arguments"]["text"]
            .as_str()
            .unwrap()
            .contains("08:35"),
        "{typed}"
    );
    assert!(!payload.to_string().contains("去逛公园"));
}

#[tokio::test]
async fn cross_chat_departure_request_waits_for_two_five_second_additions() {
    for separator in [" ", "\u{2005}"] {
        let f = fixture().await;
        let start = Instant::now();
        let direct = format!("@小风{separator}{GOAL}");
        let parts = [direct.as_str(), ARRIVAL, JOURNEY];
        for (index, at) in [0, 5000, 10000].into_iter().enumerate() {
            preview(&f, "甲", &parts[..=index]);
            tick(&f, start, at).await;
            if index < 2 {
                // Do not skip the old fast reply deadline when fast-forwarding.
                for dt in [800, 4999] {
                    tick(&f, start, at + dt).await;
                    assert!(
                        f.requests.lock().unwrap().is_empty(),
                        "replied too early at {}ms",
                        at + dt
                    );
                }
            }
        }
        for ms in [10800, 15000, 16000, 21000] {
            tick(&f, start, ms).await;
        }
        let decision = assert_one_delivery(&f).await;
        assert_eq!(decision["parts"], json!(parts));
        assert_trip(&f, &model_input(&f, 1));
        f.server.abort();
    }
}

#[tokio::test]
async fn another_speakers_arrival_is_not_a_condition_of_the_direct_request() {
    let f = fixture().await;
    let start = Instant::now();
    let direct = format!("@小风\u{2005}{GOAL}");
    preview(&f, "甲", &[&direct]);
    tick(&f, start, 0).await;
    preview(&f, "乙", &[&direct, ARRIVAL]);
    for ms in [350, 800, 6100, 15500] {
        tick(&f, start, ms).await;
    }
    let report = f.app.store.decisions(ROOM.into()).await.unwrap();
    let [other, decision] = report["items"].as_array().unwrap().as_slice() else {
        panic!("{report}")
    };
    assert_eq!(other["sender"], "乙");
    assert_eq!(other["delivery"], "skipped");
    assert_eq!(decision["sender"], "甲");
    assert_eq!(decision["quote_target"], "甲");
    assert_eq!(decision["lane"], "direct");
    assert_eq!(decision["delivery"], "confirmed");
    assert_eq!(f.app.store.summary().await.unwrap()["sent"], 1);
    assert_eq!(decision["parts"], json!([direct]));
    let payload = model_input(&f, 1);
    assert!(!payload.to_string().contains(ARRIVAL), "{payload}");
    f.server.abort();
}

// Keep wall-clock age inside this test's SQLite fixture in step with the
// simulated scheduler clock. No sleeps or changes to the machine's time.
fn advance_store(f: &MonitorFixture, seconds: u64) {
    let path = f._tmp.path().join("workspace/workspace.sqlite3");
    let db =
        rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)
            .unwrap();
    for table in ["records", "decisions", "deliveries"] {
        db.execute(&format!("UPDATE {table} SET at=at-?1"), [seconds])
            .unwrap();
    }
}

#[tokio::test]
async fn timed_out_merge_still_retains_the_task_after_22_and_67_seconds() {
    let f = fixture().await;
    let start = Instant::now();
    let direct = format!("@小风 {GOAL}");
    preview(&f, "甲", &[&direct]);
    tick(&f, start, 0).await;
    tick(&f, start, 7500).await;
    let first = assert_one_delivery(&f).await;
    assert_eq!(first["task_goal"], GOAL, "{first}");
    let mut elapsed = 7500;
    for (seconds, body) in [(22, ARRIVAL), (67, JOURNEY)] {
        advance_store(&f, seconds);
        elapsed += seconds * 1000;
        let before = f.app.desktop.snapshot().await.unwrap();
        let mut rows = before["messages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["text"].as_str().unwrap())
            .collect::<Vec<_>>();
        rows.push(body);
        // Only the five newest rows remain visible on the desktop.
        let visible = &rows[rows.len().saturating_sub(5)..];
        display(
            &f.shared,
            screen(ROOM, &format!("甲: {body}"), OUTSIDE, visible),
            None,
        );
        tick(&f, start, elapsed - 7500).await;
        tick(&f, start, elapsed).await;
        tick(&f, start, elapsed + 1).await;
    }
    let decisions = f.app.store.decisions(ROOM.into()).await.unwrap();
    let rows = decisions["items"].as_array().unwrap();
    assert_eq!(rows.len(), 3, "{decisions}");
    for row in &rows[..2] {
        assert_eq!(row["lane"], "passive", "{decisions}");
        assert_eq!(row["delivery"], "confirmed", "{decisions}");
        assert_eq!(row["sender"], "甲");
    }
    assert_eq!(rows[1]["task_constraints"], json!([ARRIVAL]));
    assert_eq!(rows[0]["task_constraints"], json!(FACTS));
    let summary = f.app.store.summary().await.unwrap();
    assert_eq!(summary["sent"], 3, "{summary}");
    assert!(summary["items"]
        .as_array()
        .unwrap()
        .iter()
        .all(|r| r["chat"] == ROOM));
    assert_trip(&f, &model_input(&f, 3));
    f.server.abort();
}
