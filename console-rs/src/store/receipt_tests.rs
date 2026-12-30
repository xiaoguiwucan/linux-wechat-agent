//! The inbox may promote only an existing, matching automatic reservation.
//! Use a real, isolated SQLite file so independent callers and restarts
//! exercise the same transactions as the monitor.
use super::*;
use crate::desktop::Quote;

const ROOM: &str = "演练值班群";
const MEMBER: &str = "甲";
const QUESTION: &str = "@小风 在忙吗";
const ANSWER: &str = "没忙啥";
const REQUEST: &str = "echo-inbox-test";

fn fixture() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::init(dir.path().into()).unwrap();
    (dir, store)
}

async fn register(store: &Store, id: &str) {
    assert!(store
        .receive_direct(ROOM, MEMBER, QUESTION, format!("proof-{id}"), id, None)
        .await
        .unwrap()
        .is_some());
    store
        .log_decision(
            ROOM.into(),
            json!({
                "request_id": id, "lane": "direct", "self_mention": true, "sender": MEMBER,
                "message": QUESTION, "decision": "reply", "delivery": "pending", "session_ttl": 120
            }),
        )
        .await
        .unwrap();
}

async fn reserve(store: &Store) {
    register(store, REQUEST).await;
    assert!(store.can_retry_direct(REQUEST, ROOM).await.unwrap());
    store
        .reserve_lane(REQUEST.into(), ROOM.into(), ANSWER, "auto", "direct")
        .await
        .unwrap();
    assert!(!store.can_retry_direct(REQUEST, ROOM).await.unwrap());
}

async fn uncertain(store: &Store) {
    reserve(store).await;
    store
        .finish(REQUEST.into(), "uncertain", ANSWER.into())
        .await
        .unwrap();
}

// Count all rows, independent of the local calendar day or a UI filter.
fn counts(store: &Store) -> (i64, i64, i64, i64) {
    store.open().unwrap().query_row(
        "SELECT (SELECT COUNT(*) FROM deliveries), (SELECT COUNT(*) FROM records WHERE kind='sent'),
         (SELECT COUNT(*) FROM sent_links), (SELECT COUNT(*) FROM record_lane)", [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    ).unwrap()
}

#[tokio::test]
async fn late_quote_updates_exact_request_and_preserves_submission_time() {
    let (dir, s) = fixture();
    uncertain(&s).await;
    let submitted = now() - 8;
    s.open()
        .unwrap()
        .execute(
            "UPDATE deliveries SET at=?1 WHERE id=?2",
            params![submitted, REQUEST],
        )
        .unwrap();
    // This member arrived while the first readback was unavailable.
    s.note_from(ROOM.into(), "received", QUESTION.into(), "乙".into())
        .await
        .unwrap();
    let quote = Quote {
        sender: MEMBER.into(),
        text: QUESTION.into(),
    };
    s.reconcile_echo(REQUEST.into(), ANSWER.into(), Some(quote))
        .await
        .unwrap();
    drop(s);
    let restored = Store::init(dir.path().into()).unwrap();
    assert_eq!(counts(&restored), (1, 1, 1, 1));
    let records = restored
        .recent(ROOM.into(), String::new(), 10)
        .await
        .unwrap();
    let rows = records["items"].as_array().unwrap();
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0]["kind"], "sent");
    assert_eq!(rows[0]["text"], ANSWER);
    assert_eq!(rows[0]["time"], stamp(submitted));
    assert_eq!(rows[0]["lane"], "direct");
    assert_eq!(rows[0]["reply_to"], rows[2]["id"]);
    assert_eq!(rows[1]["sender"], "乙");
    assert!(rows[1].get("delivery").is_none());
    assert_eq!(rows[2]["sender"], MEMBER);
    assert_eq!(rows[2]["delivery"], "confirmed");
    let d = restored.decisions(ROOM.into()).await.unwrap();
    let decision = &d["items"][0];
    assert_eq!(decision["quote_target"], MEMBER);
    assert_eq!(decision["delivery"], "confirmed");
    assert_eq!(decision["session_expires_at"], stamp(submitted + 120));
    assert!(decision["delivery_reason"]
        .as_str()
        .is_some_and(|s| s.contains("未重新发送")));
    assert!(!restored.can_retry_direct(REQUEST, ROOM).await.unwrap());
}

#[tokio::test]
async fn wrong_request_or_even_one_changed_character_leaves_receipt_uncertain() {
    let (_dir, s) = fixture();
    uncertain(&s).await;
    for (id, body) in [
        ("missing", ANSWER),
        (REQUEST, "没忙啥 "),
        (REQUEST, "没忙啥？"),
    ] {
        assert!(s
            .reconcile_echo(id.into(), body.into(), None)
            .await
            .is_err());
        assert_eq!(counts(&s), (1, 0, 0, 0));
        assert_eq!(
            s.delivery_state(REQUEST).await.unwrap().as_deref(),
            Some("uncertain")
        );
        assert!(!s.can_retry_direct(REQUEST, ROOM).await.unwrap());
    }
    s.reconcile_echo(REQUEST.into(), ANSWER.into(), None)
        .await
        .unwrap();
    assert_eq!(counts(&s), (1, 1, 1, 1));
}

#[tokio::test]
async fn simultaneous_readers_confirm_once_without_a_second_reservation_or_budget_charge() {
    let (_dir, s) = fixture();
    s.receive(ROOM.into(), Some(("你呢".into(), MEMBER.into())))
        .await
        .unwrap();
    s.log_decision(
        ROOM.into(),
        json!({"sender":MEMBER,"message":"你呢","request_id":REQUEST,
        "decision":"reply","lane":"passive","delivery":"pending"}),
    )
    .await
    .unwrap();
    s.reserve_lane(REQUEST.into(), ROOM.into(), ANSWER, "auto", "passive")
        .await
        .unwrap();
    s.finish(REQUEST.into(), "uncertain", ANSWER.into())
        .await
        .unwrap();
    assert_eq!(s.receive(ROOM.into(), None).await.unwrap().passive.1, 0);
    let confirm = || s.reconcile_echo(REQUEST.into(), ANSWER.into(), None);
    let (a, b) = tokio::join!(confirm(), confirm());
    assert_ne!(a.is_ok(), b.is_ok());
    assert!(confirm().await.is_err());
    assert!(s
        .finish(REQUEST.into(), "confirmed", ANSWER.into())
        .await
        .is_err());
    assert!(s
        .reserve_lane(REQUEST.into(), ROOM.into(), "另一句", "auto", "passive")
        .await
        .is_err());
    assert_eq!(counts(&s), (1, 1, 1, 1));
    let budget = s.receive(ROOM.into(), None).await.unwrap();
    assert_eq!(
        (budget.passive.1, budget.passive.2, budget.active.1),
        (1, 1, 0)
    );
}

#[tokio::test]
async fn restart_never_replays_and_unresolved_fingerprint_outlives_the_short_cooldown() {
    for interrupted in [true, false] {
        let (dir, s) = fixture();
        reserve(&s).await;
        if !interrupted {
            s.finish(REQUEST.into(), "uncertain", ANSWER.into())
                .await
                .unwrap();
        }
        s.open()
            .unwrap()
            .execute("UPDATE deliveries SET at=at-180", [])
            .unwrap();
        drop(s);
        let restored = Store::init(dir.path().into()).unwrap();
        assert_eq!(
            restored.delivery_state(REQUEST).await.unwrap().as_deref(),
            Some("uncertain")
        );
        assert!(!restored.can_retry_direct(REQUEST, ROOM).await.unwrap());
        assert!(restored
            .receive_direct(
                ROOM,
                MEMBER,
                QUESTION,
                format!("proof-{REQUEST}"),
                "duplicate",
                None
            )
            .await
            .unwrap()
            .is_none());
        assert!(restored
            .reconcile_echo(REQUEST.into(), ANSWER.into(), None)
            .await
            .is_err());
        register(&restored, "another-mention").await;
        assert!(restored
            .reserve_lane(
                "another-mention".into(),
                ROOM.into(),
                ANSWER,
                "auto",
                "direct"
            )
            .await
            .is_err());
        assert_eq!(counts(&restored), (1, 0, 0, 0));
        // An unresolved fingerprint is scoped to this room and this answer.
        restored
            .reserve("other-group".into(), "其他群".into(), ANSWER, "auto")
            .await
            .unwrap();
        restored
            .reserve_lane(
                "another-mention".into(),
                ROOM.into(),
                "刚忙完",
                "auto",
                "direct",
            )
            .await
            .unwrap();
        assert_eq!(counts(&restored), (3, 0, 0, 0));
    }
}

#[tokio::test]
async fn only_recent_uncertain_automatic_deliveries_can_be_reconciled() {
    for (mode, state, age) in [
        ("auto", "pending", 0),
        ("manual", "uncertain", 0),
        ("auto", "failed", 0),
        ("auto", "uncertain", 56),
        ("auto", "uncertain", -300),
    ] {
        let (_dir, s) = fixture();
        s.reserve(REQUEST.into(), ROOM.into(), ANSWER, mode)
            .await
            .unwrap();
        if state != "pending" {
            s.finish(REQUEST.into(), state, ANSWER.into())
                .await
                .unwrap();
        }
        s.open()
            .unwrap()
            .execute("UPDATE deliveries SET at=at-?1", [age])
            .unwrap();
        assert!(
            s.reconcile_echo(REQUEST.into(), ANSWER.into(), None)
                .await
                .is_err(),
            "{mode} {state} {age}"
        );
        assert_eq!(
            s.delivery_state(REQUEST).await.unwrap().as_deref(),
            Some(state)
        );
        assert_eq!(counts(&s), (1, 0, 0, 0));
    }
}

#[tokio::test]
async fn failed_link_insert_rolls_back_receipt_decision_and_echo_together() {
    let (_dir, s) = fixture();
    uncertain(&s).await;
    let original = s.decisions(ROOM.into()).await.unwrap();
    s.open()
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER reject_sent_link BEFORE INSERT ON sent_links
         BEGIN SELECT RAISE(ABORT,'injected test failure'); END;",
        )
        .unwrap();
    assert!(s
        .reconcile_echo(REQUEST.into(), ANSWER.into(), None)
        .await
        .is_err());
    assert_eq!(s.decisions(ROOM.into()).await.unwrap(), original);
    assert_eq!(counts(&s), (1, 0, 0, 0));
    assert!(!s.can_retry_direct(REQUEST, ROOM).await.unwrap());
    s.open()
        .unwrap()
        .execute_batch("DROP TRIGGER reject_sent_link;")
        .unwrap();
    s.reconcile_echo(REQUEST.into(), ANSWER.into(), None)
        .await
        .unwrap();
    assert_eq!(counts(&s), (1, 1, 1, 1));
}
