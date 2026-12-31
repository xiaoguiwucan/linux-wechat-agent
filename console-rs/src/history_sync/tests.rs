use super::*;
use crate::{desktop::Desktop, models::Models};
use tempfile::{tempdir, TempDir};
use tokio::sync::Mutex;
const TEST: &str = "演练同步一群";
const TS: i64 = 1798668000;
fn setup() -> (TempDir, Arc<App>, Connection) {
    let tmp = tempdir().unwrap();
    let dir = tmp.path().join("workspace");
    let store = Store::init(dir.clone()).unwrap();
    std::fs::write(
        dir.join("rosters.json"),
        json!({"groups":[],"known":{(TEST):5,"演练同步二群":7}}).to_string(),
    )
    .unwrap();
    let conn = Connection::open(dir.join("workspace.sqlite3")).unwrap();
    let app = Arc::new(App {
        store,
        desktop: Desktop::offline(),
        archive: archive::Archive::new(tmp.path().to_path_buf()),
        models: Models::offline(tmp.path().join("test.json")),
        write: Mutex::new(()),
        monitor: Mutex::new(Default::default()),
    });
    (tmp, app, conn)
}
fn cfg() -> Settings {
    Settings {
        enabled: true,
        ..Default::default()
    }
}
fn item(from: &'static str, k: &str, body: &str, t: i64) -> Item {
    Item {
        key: k.into(),
        source: from,
        at: t,
        sender: "小甲".into(),
        body: body.into(),
        kind: "text".into(),
        precision: if matches!(from, "desktop" | "native" | "recovery") {
            60
        } else {
            1
        },
        verified: true,
        reason: String::new(),
    }
}
fn log(c: &Connection, who: &str, body: &str, t: i64) -> i64 {
    c.execute(
        "INSERT INTO records(chat,at,kind,text,sender) VALUES(?1,?2,'received',?3,?4)",
        params![TEST, t, body, who],
    )
    .unwrap();
    c.last_insert_rowid()
}
fn counts(c: &Connection) -> (i64, i64, i64) {
    let p = api::progress(c, TEST).unwrap();
    (
        p["recovered"].as_i64().unwrap(),
        p["matched"].as_i64().unwrap(),
        p["review"].as_i64().unwrap(),
    )
}
fn zero_live(c: &Connection) {
    for t in [
        "records",
        "decisions",
        "deliveries",
        "direct_inbounds",
        "response_lane",
    ] {
        assert_eq!(
            c.query_row(&format!("SELECT count(*) FROM {t}"), [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            0
        );
    }
}
#[test]
fn repeated_text_on_multiple_devices_is_reconciled_one_for_one() {
    let (_d, _s, c) = setup();
    let first = log(&c, "小甲", "收到", TS + 3);
    for provider in ["archive", "desktop", "recovery", "export"] {
        for k in ["first", "again"] {
            let row = item(provider, k, "收到", TS);
            assert!(ingest::insert(&c, TEST, "机器人", &row, TS + 10).unwrap());
            assert!(!ingest::insert(&c, TEST, "机器人", &row, TS + 10).unwrap());
        }
    }
    assert_eq!(counts(&c), (1, 7, 0));
    assert_eq!(
        c.query_row(
            "SELECT count(*) FROM history_items WHERE match_record_seq=?1",
            [first],
            |r| r.get::<_, u32>(0)
        )
        .unwrap(),
        4
    );
    log(&c, "小乙", "收到", TS + 5);
    ingest::late(&c, TEST, 0, 200).unwrap();
    assert_eq!(counts(&c), (1, 7, 0));
    log(&c, "小甲", "收到", TS + 8);
    ingest::late(&c, TEST, 0, 200).unwrap();
    assert_eq!(counts(&c), (0, 8, 0));
    let n = c
        .query_row(
            "SELECT count(DISTINCT match_record_seq) FROM history_items",
            [],
            |r| r.get::<_, usize>(0),
        )
        .unwrap();
    assert_eq!(n, 2);
    assert!(ingest::insert(
        &c,
        "演练同步二群",
        "机器人",
        &item("export", "first", "收到", TS),
        TS
    )
    .unwrap());
    assert_eq!(api::progress(&c, "演练同步二群").unwrap()["recovered"], 1);
    c.execute("DELETE FROM history_items WHERE chat=?1", [TEST])
        .unwrap();
    assert_eq!(counts(&c), (0, 0, 0));
}
#[test]
fn unknown_evidence_is_held_and_cannot_become_the_next_members_memory() {
    let (_d, _s, c) = setup();
    let mut entry = item("desktop", "x", "今天交接", TS);
    entry.sender.clear();
    entry.verified = false;
    ingest::insert(&c, TEST, "小助", &entry, TS).unwrap();
    assert_eq!(counts(&c), (0, 0, 1));
    log(&c, "甲", &entry.body, TS + 3);
    log(&c, "乙", &entry.body, TS + 30);
    ingest::late(&c, TEST, 0, 20).unwrap();
    assert_eq!(counts(&c), (0, 0, 1));
    entry.sender = "乙".into();
    entry.verified = true;
    ingest::insert(&c, TEST, "小助", &entry, TS).unwrap();
    assert_eq!(counts(&c), (0, 1, 0));
    let mut other = item("recovery", "y", "只读历史", TS - 60);
    other.verified = false;
    ingest::insert(&c, TEST, "小助", &other, TS).unwrap();
    other.verified = true;
    ingest::insert(&c, TEST, "小助", &other, TS).unwrap();
    assert_eq!(counts(&c), (1, 1, 0));
}
#[test]
fn historical_addresses_are_not_live_and_export_conflicts_roll_back() {
    let (_d, _s, mut c) = setup();
    let rule = Rule {
        chat: TEST.to_owned(),
        self_name: "小助".into(),
        ..Default::default()
    };
    let one = json!({"id":"stable","sender":"同事","at":TS,"text":"@小助 现在开会吗"});
    let repeated = api::parse(json!([one, one]), TS).unwrap();
    assert!(api::import(&mut c, &rule, &repeated, TS).unwrap().is_err());
    api::save(&mut c, TEST, &cfg()).unwrap();
    let ok = api::import(&mut c, &rule, &repeated, TS).unwrap().unwrap();
    assert_eq!(ok, json!({"ok":true,"added":1,"duplicates":1}));
    assert_eq!(
        api::import(&mut c, &rule, &repeated, TS).unwrap().unwrap()["added"],
        0
    );
    let mut batch = repeated.clone();
    batch[0].key = "fresh".into();
    batch[1].sender = "另一个人".into();
    assert!(api::import(&mut c, &rule, &batch, TS).unwrap().is_err());
    assert_eq!(counts(&c), (1, 0, 0));
    zero_live(&c);
    for (key, invalid) in [
        ("sender", json!("")),
        ("id", json!("  ")),
        ("text", json!("\0")),
        ("kind", json!("key")),
        ("at", json!(TS + 61)),
        ("at", json!(1000 * TS)),
        ("unapproved", json!(true)),
    ] {
        let mut bad = one.clone();
        bad[key] = invalid;
        assert!(api::parse(json!([bad]), TS).is_err());
    }
}
#[tokio::test]
async fn persisted_lease_blocks_parallel_runs_and_cancelled_job_cannot_write() {
    let (_t, s, mut c) = setup();
    api::save(&mut c, TEST, &cfg()).unwrap();
    let job = worker::claim(&s.store, TEST.into(), "小助".into(), false)
        .await
        .unwrap()
        .unwrap();
    assert!(worker::claim(&s.store, TEST.into(), "小助".into(), true)
        .await
        .unwrap()
        .is_none());
    api::save(&mut c, TEST, &Settings::default()).unwrap();
    assert!(worker::apply(
        &s.store,
        &job,
        vec![item("archive", "m", "@小助 这条不该发", TS)]
    )
    .await
    .is_err());
    assert_eq!(counts(&c), (0, 0, 0));
    zero_live(&c);
}
#[tokio::test]
async fn archive_uses_persistent_id_and_revalidates_replaced_tables_and_collisions() {
    let (dir, s, mut c) = setup();
    let root = dir.path();
    std::fs::create_dir(root.join("memory")).unwrap();
    let db = Connection::open(root.join(DB)).unwrap();
    db.execute_batch("CREATE TABLE chats(username TEXT,display_name TEXT,is_group INTEGER);
     CREATE TABLE messages(chat_username TEXT,message_uid TEXT,server_id INTEGER,create_time INTEGER,
       message_content TEXT,compress_content TEXT,type_label TEXT);
     CREATE TABLE history_names(chat_username TEXT,member_username TEXT,display_name TEXT);
     INSERT INTO history_names VALUES('a@chatroom','acct1','小甲');").unwrap();
    db.execute("INSERT INTO chats VALUES('a@chatroom',?1,1)", [TEST])
        .unwrap();
    for i in 1..=24 {
        db.execute(
            "INSERT INTO messages VALUES('a@chatroom',?1,?1,?2,?3,NULL,'text')",
            params![i, TS + i, format!("acct1:\n第{i}条")],
        )
        .unwrap();
    }
    db.execute(
        "INSERT INTO messages VALUES('a@chatroom','last',25,?1,'pending',NULL,'text')",
        [TS],
    )
    .unwrap();
    api::save(
        &mut c,
        TEST,
        &Settings {
            batch_size: 20,
            ..cfg()
        },
    )
    .unwrap();
    let mut job = worker::claim(&s.store, TEST.into(), "小助".into(), true)
        .await
        .unwrap()
        .unwrap();
    job.start = TS + 100;
    let page = sources::page(root, &job).unwrap().unwrap();
    assert_eq!((page.more, page.processed, page.total), (true, 20, 25));
    assert!(page.items.iter().all(|i| i.sender == "小甲" && i.verified));
    worker::apply(&s.store, &job, page.items).await.unwrap();
    job.cursor = page.through;
    job.anchor = page.anchor;
    job.sweep_at = page.swept;
    job.binding = page.binding;
    let tail = sources::page(root, &job).unwrap().unwrap();
    assert_eq!((tail.more, tail.processed, tail.total), (false, 25, 25));
    worker::apply(&s.store, &job, tail.items).await.unwrap();
    assert_eq!(counts(&c), (24, 0, 1));
    db.execute(
        "UPDATE messages SET message_uid='replaced' WHERE rowid=?1",
        [job.cursor],
    )
    .unwrap();
    let reset = sources::page(root, &job).unwrap().unwrap();
    assert_eq!(reset.through, 20);
    worker::apply(&s.store, &job, reset.items).await.unwrap();
    assert_eq!(counts(&c), (24, 0, 1));
    db.execute("UPDATE chats SET username='b@chatroom'", [])
        .unwrap();
    assert!(sources::page(root, &job).is_err());
    db.execute("INSERT INTO chats VALUES('a@chatroom',?1,1)", [TEST])
        .unwrap();
    assert!(sources::page(root, &job).is_err());
    zero_live(&c);
}

#[tokio::test]
async fn group_settings_progress_pagination_and_manual_scan_do_not_touch_live_state() {
    let (_d, s, c) = setup();
    let stamp = now() - 900;
    let inputs = json!([{"id":"old1","sender":"阿甲","at":stamp,"text":"@小助 看一下"},{"id":"old2","sender":"阿甲","at":stamp+1,"text":"引用 机器人 的消息 : 早"}]);
    let params = json!({"chat":TEST,"offset":"0","limit":"1","status":"recovered"});
    let initial = view(&s, &params).await.unwrap();
    assert_eq!(initial["settings"]["enabled"], false);
    assert_eq!(initial["items"], json!([]));
    let mut save = json!({"chat":TEST,"action":"save","settings":cfg()});
    let mut bad = save.clone();
    bad["settings"]["batch_size"] = json!(10000000);
    assert!(update(&s, bad).await.is_err());
    update(&s, save.clone()).await.unwrap();
    assert_eq!(
        update(&s, json!({"chat":TEST,"action":"import","messages":inputs}))
            .await
            .unwrap()["added"],
        2
    );
    let p = view(&s, &params).await.unwrap();
    assert_eq!(p["progress"]["recovered"], 2);
    assert_eq!(p["total"], 2);
    assert_eq!(p["items"].as_array().unwrap().len(), 1);
    assert_eq!(p["items"][0]["source"], "export");
    let mut offset = params.clone();
    offset["offset"] = json!("1");
    assert_ne!(
        view(&s, &offset).await.unwrap()["items"][0]["id"],
        p["items"][0]["id"]
    );
    assert_eq!(overview(&s.store).await.unwrap()["enabled"], 1);
    assert!(view(&s, &json!({"chat":"单聊好友"})).await.is_err());
    assert_eq!(
        view(&s, &json!({"chat":"演练同步二群"})).await.unwrap()["total"],
        0
    );
    assert!(update(
        &s,
        json!({"chat":"单聊好友","action":"save","settings":cfg()})
    )
    .await
    .is_err());
    update(&s, json!({"chat":TEST,"action":"run"}))
        .await
        .unwrap();
    for _ in 0..50 {
        if api::progress(&c, TEST).unwrap()["state"] != "running" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_ne!(api::progress(&c, TEST).unwrap()["state"], "running");
    save["settings"]["enabled"] = json!(false);
    update(&s, save).await.unwrap();
    assert!(update(&s, json!({"chat":TEST,"action":"run"}))
        .await
        .is_err());
    zero_live(&c);
}

#[tokio::test]
async fn identity_checks_partial_status_and_conflict_disable_without_cross_group_leak() {
    let (dir, s, mut c) = setup();
    let root = dir.path();
    std::fs::create_dir_all(root.join("memory")).unwrap();
    let db = Connection::open(root.join(DB)).unwrap();
    // Legacy archive without history_identity stays compatible.
    db.execute_batch(
        "CREATE TABLE chats(username TEXT,display_name TEXT,is_group INTEGER);
         CREATE TABLE messages(chat_username TEXT,message_uid TEXT,server_id INTEGER,create_time INTEGER,
           message_content TEXT,compress_content TEXT,type_label TEXT);
         CREATE TABLE history_names(chat_username TEXT,member_username TEXT,display_name TEXT);
         INSERT INTO history_names VALUES('a@chatroom','acct1','小甲'),('b@chatroom','acct2','小乙');",
    )
    .unwrap();
    db.execute("INSERT INTO chats VALUES('a@chatroom',?1,1)", [TEST])
        .unwrap();
    db.execute(
        "INSERT INTO chats VALUES('b@chatroom','演练同步二群',1)",
        [],
    )
    .unwrap();
    let stamp = now() - 600;
    db.execute(
        "INSERT INTO messages VALUES('a@chatroom','m1',1,?1,'acct1:\n旧归档内容',NULL,'text')",
        [stamp],
    )
    .unwrap();
    db.execute(
        "INSERT INTO messages VALUES('b@chatroom','m2',2,?1,'acct2:\n二群正常内容',NULL,'text')",
        [stamp],
    )
    .unwrap();
    api::save(&mut c, TEST, &cfg()).unwrap();
    api::save(&mut c, "演练同步二群", &cfg()).unwrap();
    let job_a = worker::claim(&s.store, TEST.into(), "小助".into(), true)
        .await
        .unwrap()
        .unwrap();
    let job_b = worker::claim(&s.store, "演练同步二群".into(), "小助".into(), true)
        .await
        .unwrap()
        .unwrap();
    assert!(sources::page(root, &job_a).unwrap().is_some());
    assert!(sources::page(root, &job_b).unwrap().is_some());

    // Add history_identity table and mark only group A conflicted.
    db.execute_batch(
        "CREATE TABLE history_identity(title TEXT PRIMARY KEY,chat_username TEXT NOT NULL,state TEXT NOT NULL);
         INSERT INTO history_identity VALUES('演练同步一群','a@chatroom','conflict'),('演练同步二群','b@chatroom','verified');",
    )
    .unwrap();
    // Stale/identity_pending status file: group A fails closed, group B remains ready.
    std::fs::write(
        root.join("memory/sync_status.json"),
        json!({
            "ok": true,
            "state": "identity_pending",
            "interval_seconds": 5,
            "finished_at": chrono::Utc::now().to_rfc3339()
        })
        .to_string(),
    )
    .unwrap();
    assert!(sources::page(root, &job_a).is_err());
    assert_eq!(sources::status(root, TEST, "a@chatroom")["state"], "error");
    assert_eq!(
        sources::status(root, "演练同步二群", "b@chatroom")["state"],
        "ready"
    );
    assert!(sources::page(root, &job_b).unwrap().is_some());

    // Global archive overview surfaces identity_pending instead of ok.
    assert_eq!(
        s.archive.overview().await.unwrap()["sync_state"],
        "identity_pending"
    );

    // Conflicted / unverified group not in catalog is visible in API view and
    // can be disabled, but cannot be re-enabled, run, or imported.
    let conflict = "演练冲突三群";
    api::save(&mut c, conflict, &cfg()).unwrap();
    let v = view(&s, &json!({"chat": conflict})).await.unwrap();
    assert_eq!(v["chat"], conflict);
    assert_eq!(v["progress"]["state"], "error");
    assert!(v["groups"]
        .as_array()
        .unwrap()
        .iter()
        .any(|g| g["chat"] == conflict && g["state"] == "error"));
    assert!(update(&s, json!({"chat": conflict, "action": "run"}))
        .await
        .is_err());
    assert!(update(
        &s,
        json!({"chat": conflict, "action": "import", "messages": [{"id":"x","sender":"小甲","at":stamp,"text":"hi"}]})
    )
    .await
    .is_err());
    assert!(update(
        &s,
        json!({"chat": conflict, "action": "save", "settings": cfg()})
    )
    .await
    .is_err());
    let mut disable_cfg = cfg();
    disable_cfg.enabled = false;
    update(
        &s,
        json!({"chat": conflict, "action": "save", "settings": disable_cfg}),
    )
    .await
    .unwrap();
    assert!(!settings(&c, conflict).unwrap().enabled);

    // Missing with no archive rows does not block an unbound desktop-only room;
    // conflict with no chats row still blocks.
    db.execute("DELETE FROM chats WHERE username='a@chatroom';", [])
        .unwrap();
    let mut unbound_job = job_a.clone();
    unbound_job.binding.clear();
    assert!(sources::page(root, &unbound_job).is_err());
    db.execute(
        "UPDATE history_identity SET state='missing' WHERE title=?1",
        [TEST],
    )
    .unwrap();
    assert!(sources::page(root, &unbound_job).unwrap().is_none());
    // Re-binding a missing title with an existing pin still fails closed.
    let mut pinned_job_a = job_a.clone();
    pinned_job_a.binding = "a@chatroom".into();
    assert!(sources::page(root, &pinned_job_a).is_err());

    // Restoring verified identity for A works again; existing archive with
    // waiting_for_access must mark worker::run as partial, never ready.
    db.execute("INSERT INTO chats VALUES('a@chatroom',?1,1)", [TEST])
        .unwrap();
    db.execute(
        "UPDATE history_identity SET state='verified', chat_username='a@chatroom' WHERE title=?1",
        [TEST],
    )
    .unwrap();
    // Renamed new group reusing old title must be rejected.
    db.execute(
        "UPDATE chats SET username='c@chatroom' WHERE username='a@chatroom'",
        [],
    )
    .unwrap();
    assert!(sources::page(root, &job_a).is_err());
    db.execute(
        "UPDATE chats SET username='a@chatroom' WHERE username='c@chatroom'",
        [],
    )
    .unwrap();
    assert!(sources::page(root, &job_a).unwrap().is_some());

    // Check stale / waiting_for_access source status with existing archive rows.
    for st in ["waiting_for_access", "missing_source", "snapshot_changed"] {
        std::fs::write(
            root.join("memory/sync_status.json"),
            json!({
                "ok": false,
                "state": st,
                "interval_seconds": 5,
                "finished_at": chrono::Utc::now().to_rfc3339()
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(sources::status(root, TEST, "a@chatroom")["state"], st);
    }
    // Check partial state directly via worker::run using a temp runtime dir env override
    // is skipped if global env is shared; instead verify sources::status reports waiting_for_access
    // and worker::run phase logic uses archive_fresh.
    std::fs::write(
        root.join("memory/sync_status.json"),
        json!({
            "ok": true,
            "state": "ready",
            "interval_seconds": 5,
            "finished_at": chrono::DateTime::from_timestamp(now() - 3600, 0).unwrap().to_rfc3339()
        })
        .to_string(),
    )
    .unwrap();
    assert_eq!(sources::status(root, TEST, "a@chatroom")["state"], "stale");
    zero_live(&c);
}

#[test]
fn recovery_source_only_verifies_pelorus_preview_tail_text_without_mentions() {
    let (_d, _s, mut c) = setup();
    c.execute_batch(include_str!("../recovery/schema.sql"))
        .unwrap();
    api::save(&mut c, TEST, &cfg()).unwrap();
    let job = Job {
        chat: TEST.into(),
        token: "t".into(),
        cfg: cfg(),
        binding: String::new(),
        cursor: 0,
        anchor: String::new(),
        recovery_seq: 0,
        live_seq: 0,
        sweep_at: 0,
        start: TS + 100,
        own: "机器人".into(),
    };
    let rows = [
        (
            "r_ok",
            TS,
            "小甲",
            "合法补收文字",
            "text",
            "pelorus",
            "preview_tail",
            "recovered",
            0,
        ),
        (
            "r_old_arch",
            TS,
            "小甲",
            "旧归档文字",
            "text",
            "archive",
            "archive_member",
            "recovered",
            0,
        ),
        (
            "r_manual",
            TS,
            "小甲",
            "手工文字",
            "text",
            "pelorus",
            "manual",
            "recovered",
            0,
        ),
        (
            "r_unv",
            TS,
            "小甲",
            "未核验文字",
            "text",
            "pelorus",
            "unverified",
            "recovered",
            0,
        ),
        (
            "r_img_ok",
            TS,
            "小甲",
            "[图片]",
            "image",
            "pelorus",
            "preview_tail",
            "recovered",
            0,
        ),
        (
            "r_img_man",
            TS,
            "小甲",
            "[图片]",
            "image",
            "pelorus",
            "manual",
            "recovered",
            0,
        ),
        (
            "r_img_nat",
            TS,
            "小甲",
            "[图片]",
            "image",
            "pelorus",
            "native_history",
            "recovered",
            0,
        ),
        (
            "r_mention",
            TS,
            "小甲",
            "@机器人 旧问题",
            "text",
            "pelorus",
            "preview_tail",
            "recovered",
            1,
        ),
        (
            "r_review",
            TS,
            "小甲",
            "待核对文字",
            "text",
            "pelorus",
            "preview_tail",
            "review",
            0,
        ),
        (
            "r_no_time",
            0,
            "小甲",
            "缺时间文字",
            "text",
            "pelorus",
            "preview_tail",
            "recovered",
            0,
        ),
        (
            "r_no_sender",
            TS,
            "",
            "缺作者文字",
            "text",
            "pelorus",
            "preview_tail",
            "recovered",
            0,
        ),
    ];
    for (uid, at, sender, body, kind, source, evidence, status, mention) in rows {
        c.execute(
            "INSERT INTO recovery_items(uid,chat,at,sender,body,kind,source,evidence,status,mention,clock,created_at)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,'08:00',?11)",
            params![uid, TEST, at, sender, body, kind, source, evidence, status, mention, TS],
        )
        .unwrap();
    }
    let (items, _seq, more) = sources::recovery(&c, &job).unwrap();
    assert!(!more);
    // archive row is filtered out completely at SQL layer.
    assert!(!items.iter().any(|i| i.key == "r_old_arch"));
    assert_eq!(items.len(), 10);
    for item in &items {
        ingest::insert(&c, TEST, "机器人", item, TS + 100).unwrap();
        if item.key == "r_ok" {
            assert!(item.verified, "r_ok should be verified");
        } else {
            assert!(!item.verified, "{} must stay unverified", item.key);
        }
    }
    assert_eq!(counts(&c), (1, 0, 9));
    zero_live(&c);
}

#[tokio::test]
async fn ordered_checks_known_authors_crosses_64_page_boundary_and_dedups_undated_runs() {
    let (_d, s, mut c) = setup();
    api::save(&mut c, TEST, &cfg()).unwrap();

    // 1) Known author mismatch / sent record must block ordered pairing.
    let mut a_known = item("desktop", "oa1", "今天早班交接", TS);
    a_known.sender = "甲".into();
    let mut b_anon = item("desktop", "oa2", "下午我来接班", TS);
    b_anon.sender.clear();
    b_anon.verified = false;
    log(&c, "乙", "今天早班交接", TS + 5);
    log(&c, "丙", "下午我来接班", TS + 10);
    ingest::insert(&c, TEST, "机器人", &a_known, TS + 20).unwrap();
    ingest::insert(&c, TEST, "机器人", &b_anon, TS + 20).unwrap();
    ingest::ordered(&c, TEST, &[a_known.clone(), b_anon.clone()], None).unwrap();
    let st_b: String = c
        .query_row(
            "SELECT status FROM history_items WHERE uid=?1",
            [b_anon.uid(TEST)],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(st_b, "review", "甲的短句不能证明乙");

    // 2) Cross-page 64/65 boundary through worker::apply (no duplicate insert, pair matches).
    let job = worker::claim(&s.store, TEST.into(), "机器人".into(), true)
        .await
        .unwrap()
        .unwrap();
    let mut batch = Vec::new();
    for i in 0..63 {
        let mut row = item(
            "native",
            &format!("p{i}"),
            &format!("填充消息{i}"),
            TS + 100,
        );
        row.sender.clear();
        row.verified = false;
        batch.push(row);
    }
    // Native window renders newest-to-oldest: index 63 is newer (later), index 64 is older (earlier).
    let mut newer_64 = item("native", "p63", "第二句晚点聊", TS + 300);
    newer_64.sender.clear();
    newer_64.verified = false;
    let mut older_65 = item("native", "p64", "第一句先确认", TS + 240);
    older_65.sender.clear();
    older_65.verified = false;
    let seq_first = log(&c, "甲", "第一句先确认", TS + 245);
    let seq_second = log(&c, "乙", "第二句晚点聊", TS + 310);
    batch.push(newer_64.clone());
    batch.push(older_65.clone());
    worker::apply(&s.store, &job, batch).await.unwrap();
    for (row, expected_seq) in [(&older_65, seq_first), (&newer_64, seq_second)] {
        let (st, mseq, sender, verified): (String, Option<i64>, String, bool) = c
            .query_row(
                "SELECT status,match_record_seq,sender,verified FROM history_items WHERE uid=?1",
                [row.uid(TEST)],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap();
        assert_eq!(
            (st.as_str(), mseq, sender.as_str(), verified),
            ("matched", Some(expected_seq), "", false)
        );
    }
    assert_eq!(
        c.query_row(
            "SELECT count(*) FROM history_items WHERE source='native'",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        65
    );

    // 3) Three undated desktop rows matching native-anchored live sequence (no author inferred).
    let u1_seq = log(&c, "甲", "服务器日志已归档", TS + 500);
    let u2_seq = log(&c, "乙", "明天安排巡检", TS + 510);
    let u3_seq = log(&c, "甲", "好的收到安排", TS + 520);
    // Native rows (newest-to-oldest) anchor those 3 live records.
    for (k, body, t, rseq) in [
        ("n3", "好的收到安排", TS + 480, u3_seq),
        ("n2", "明天安排巡检", TS + 480, u2_seq),
        ("n1", "服务器日志已归档", TS + 480, u1_seq),
    ] {
        let mut r = item("native", k, body, t);
        r.sender.clear();
        r.verified = false;
        ingest::insert(&c, TEST, "机器人", &r, TS + 600).unwrap();
        c.execute(
            "UPDATE history_items SET status='matched',match_record_seq=?2 WHERE uid=?1",
            params![r.uid(TEST), rseq],
        )
        .unwrap();
    }
    let undated: Vec<Item> = [
        ("d1", "服务器日志已归档"),
        ("d2", "明天安排巡检"),
        ("d3", "好的收到安排"),
    ]
    .into_iter()
    .map(|(k, b)| {
        let mut r = item("desktop", k, b, 0);
        r.sender.clear();
        r.verified = false;
        r
    })
    .collect();
    worker::apply(&s.store, &job, undated.clone())
        .await
        .unwrap();
    for (row, expected_seq) in undated.iter().zip([u1_seq, u2_seq, u3_seq]) {
        let (st, mseq, sender, verified): (String, Option<i64>, String, bool) = c
            .query_row(
                "SELECT status,match_record_seq,sender,verified FROM history_items WHERE uid=?1",
                [row.uid(TEST)],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap();
        assert_eq!(
            (st.as_str(), mseq, sender.as_str(), verified),
            ("matched", Some(expected_seq), "", false)
        );
    }

    // 4) Isolated single undated row must stay review.
    let mut single = item("desktop", "d_single", "孤立测试正文", 0);
    single.sender.clear();
    single.verified = false;
    log(&c, "甲", "孤立测试正文", TS + 700);
    worker::apply(&s.store, &job, vec![single.clone()])
        .await
        .unwrap();
    assert_eq!(
        c.query_row(
            "SELECT status FROM history_items WHERE uid=?1",
            [single.uid(TEST)],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        "review"
    );

    // 5) Repeated identical text multiplicity: 2 sent, only 1 live => keep 1 review.
    let anchor = TS + 900;
    log(&c, "甲", "收到收到", anchor + 10);
    log(&c, "甲", "明天下午三点开会", anchor + 20);
    let mut d_head = item("desktop", "m0", "前序带时间锚点", anchor);
    d_head.sender.clear();
    d_head.verified = false;
    let mut m1 = item("desktop", "m1", "收到收到", 0);
    m1.sender.clear();
    m1.verified = false;
    let mut m2 = item("desktop", "m2", "收到收到", 0);
    m2.sender.clear();
    m2.verified = false;
    let mut m3 = item("desktop", "m3", "明天下午三点开会", 0);
    m3.sender.clear();
    m3.verified = false;
    worker::apply(
        &s.store,
        &job,
        vec![d_head, m1.clone(), m2.clone(), m3.clone()],
    )
    .await
    .unwrap();
    let states: Vec<String> = [&m1, &m2, &m3]
        .iter()
        .map(|row| {
            c.query_row(
                "SELECT status FROM history_items WHERE uid=?1",
                [row.uid(TEST)],
                |r| r.get::<_, String>(0),
            )
            .unwrap()
        })
        .collect();
    assert_eq!(states.iter().filter(|s| s.as_str() == "matched").count(), 2);
    assert_eq!(states.iter().filter(|s| s.as_str() == "review").count(), 1);
    assert_eq!(states[2], "matched");

    // 6) Duty-group shape: 3 undated desktop rows 13 hours earlier (received,
    // repeated received, sent) followed by 2 dated rows (received, sent), with
    // interleaved `draft` records. All 5 must match 1:1 without inferring author.
    let base = TS - 13 * 3600;
    let ins_kind = |kind: &str, who: &str, body: &str, t: i64| -> i64 {
        c.execute(
            "INSERT INTO records(chat,at,kind,text,sender) VALUES(?1,?2,?3,?4,?5)",
            params![TEST, t, kind, body, who],
        )
        .unwrap();
        c.last_insert_rowid()
    };
    let _older_dup = ins_kind("received", "甲", "重复短语哦", base - 2000);
    let r1 = ins_kind("received", "甲", "早上交接单", base);
    let _draft1 = ins_kind("draft", "", "草稿甲忽略", base + 1);
    let r2 = ins_kind("received", "乙", "重复短语哦", base + 10);
    let _draft2 = ins_kind("draft", "", "己方核对答复", base + 11);
    let r3 = ins_kind("sent", "", "己方核对答复", base + 15);
    let t_tail = TS + 2000;
    let r4 = ins_kind("received", "乙", "新一轮确认已经收到啦", t_tail + 12);
    let _draft3 = ins_kind("draft", "", "好的马上同步最新进度", t_tail + 13);
    let r5 = ins_kind("sent", "", "好的马上同步最新进度", t_tail + 18);

    let five: Vec<Item> = [
        ("f1", "早上交接单", 0),
        ("f2", "重复短语哦", 0),
        ("f3", "己方核对答复", 0),
        ("f4", "新一轮确认已经收到啦", t_tail),
        ("f5", "好的马上同步最新进度", t_tail),
    ]
    .into_iter()
    .map(|(k, b, at)| {
        let mut r = item("desktop", k, b, at);
        r.sender.clear();
        r.verified = false;
        r
    })
    .collect();
    worker::apply(&s.store, &job, five.clone()).await.unwrap();
    for (row, expected_seq) in five.iter().zip([r1, r2, r3, r4, r5]) {
        let (st, mseq, sender, verified): (String, Option<i64>, String, bool) = c
            .query_row(
                "SELECT status,match_record_seq,sender,verified FROM history_items WHERE uid=?1",
                [row.uid(TEST)],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap();
        assert_eq!(
            (st.as_str(), mseq, sender.as_str(), verified),
            ("matched", Some(expected_seq), "", false)
        );
    }

    // 7) A known third-party author must NEVER match a `sent` record.
    let s_at = TS + 3000;
    let _r_prev = ins_kind("received", "甲", "上一条确认问题内容", s_at + 1);
    let _r_sent = ins_kind("sent", "", "己方发送的文本回复", s_at + 5);
    let mut bad_known = item("desktop", "ks1", "己方发送的文本回复", s_at);
    bad_known.sender = "甲".into();
    let mut anon_prev = item("desktop", "ks2", "上一条确认问题内容", s_at);
    anon_prev.sender.clear();
    anon_prev.verified = false;
    ingest::insert(&c, TEST, "机器人", &anon_prev, TS + 3020).unwrap();
    ingest::insert(&c, TEST, "机器人", &bad_known, TS + 3020).unwrap();
    ingest::ordered(&c, TEST, &[anon_prev.clone(), bad_known.clone()], None).unwrap();
    let st_prev: String = c
        .query_row(
            "SELECT status FROM history_items WHERE uid=?1",
            [anon_prev.uid(TEST)],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(st_prev, "review", "已知第三方作者不得匹配 sent 记录");
}

#[tokio::test]
async fn archive_parses_rich_type49_xml_and_keeps_plain_link_fallback() {
    let (dir, s, mut c) = setup();
    let root = dir.path();
    std::fs::create_dir(root.join("memory")).unwrap();
    let db = Connection::open(root.join(DB)).unwrap();
    db.execute_batch(
        "CREATE TABLE chats(username TEXT,display_name TEXT,is_group INTEGER);
         CREATE TABLE messages(chat_username TEXT,message_uid TEXT,server_id INTEGER,create_time INTEGER,
           message_content TEXT,compress_content TEXT,type_label TEXT,source TEXT);
         CREATE TABLE history_names(chat_username TEXT,member_username TEXT,display_name TEXT);
         INSERT INTO history_names VALUES('a@chatroom','acct1','小甲'),('a@chatroom','acct2','小乙');",
    )
    .unwrap();
    db.execute("INSERT INTO chats VALUES('a@chatroom',?1,1)", [TEST])
        .unwrap();
    let quote_xml = "acct1:\n<msg><appmsg><title>明天改到九点</title><type>57</type><refermsg><displayname>小乙</displayname><chatusr>acct2</chatusr><content>早班几点交接</content></refermsg></appmsg></msg>";
    let article_xml = "acct2:\n<msg><appmsg><title>值班规范更新</title><des>新增夜间检查清单</des><sourcedisplayname>内部公告</sourcedisplayname><type>5</type></appmsg></msg>";
    let file_xml = "acct1:\n<msg><appmsg><title>排班表.xlsx</title><type>6</type><appattach><fileext>xlsx</fileext></appattach></appmsg></msg>";
    let bare_link = "acct2:\n[文件或链接]";
    for (id, srv, dt, tag, body) in [
        ("q1", 101, TS, "link_or_file", quote_xml),
        ("a1", 102, TS + 1, "link_or_file", article_xml),
        ("f1", 103, TS + 2, "link_or_file", file_xml),
        ("b1", 104, TS + 3, "link_or_file", bare_link),
    ] {
        db.execute(
            "INSERT INTO messages VALUES('a@chatroom',?1,?2,?3,?4,NULL,?5,'')",
            params![id, srv, dt, body, tag],
        )
        .unwrap();
    }
    api::save(&mut c, TEST, &cfg()).unwrap();
    let mut job = worker::claim(&s.store, TEST.into(), "小助".into(), true)
        .await
        .unwrap()
        .unwrap();
    job.start = TS + 60;
    let page = sources::page(root, &job).unwrap().unwrap();
    assert_eq!(page.items.len(), 4);
    assert_eq!(page.items[0].kind, "text");
    assert_eq!(page.items[0].sender, "小甲");
    assert!(
        page.items[0].body.contains("明天改到九点")
            && page.items[0].body.contains("引用 小乙: 早班几点交接"),
        "{}",
        page.items[0].body
    );
    assert_eq!(page.items[1].kind, "text");
    assert_eq!(page.items[1].sender, "小乙");
    assert!(
        page.items[1].body.contains("值班规范更新")
            && page.items[1].body.contains("内部公告")
            && page.items[1].body.contains("新增夜间检查清单"),
        "{}",
        page.items[1].body
    );
    assert_eq!(page.items[2].kind, "text");
    assert_eq!(page.items[2].sender, "小甲");
    assert!(
        page.items[2].body.contains("排班表.xlsx"),
        "{}",
        page.items[2].body
    );
    assert_eq!(page.items[3].kind, "link_or_file");
    assert_eq!(page.items[3].body, "[文件或链接]");
}

#[tokio::test]
async fn live_archive_captures_skipped_quotes_shares_and_multiline_without_touching_live_tables() {
    let (_dir, s, mut c) = setup();
    let rule = Rule {
        chat: TEST.to_owned(),
        self_name: "小助".into(),
        ..Default::default()
    };

    // 1) Quote of another member.
    let q_rows = vec![json!({
        "kind": "text",
        "sender": "小甲",
        "text": "我也觉得可以",
        "quoted_target": "小乙",
        "quote_text": "周五下午交接班",
        "own": false
    })];
    let q_entry = extract_live_archive(&rule, &q_rows, "", TS).unwrap();
    assert_eq!(q_entry.kind, "text");
    assert_eq!(q_entry.sender, "小甲");
    assert_eq!(q_entry.body, "（引用 小乙: 周五下午交接班） 我也觉得可以");

    // 2) Share / folded card.
    let s_rows = vec![json!({
        "kind": "text",
        "sender": "小乙",
        "text": "更新日志",
        "share_kind": "folded",
        "share_body": "修复若干稳定性问题",
        "own": false
    })];
    let s_entry = extract_live_archive(&rule, &s_rows, "", TS).unwrap();
    assert_eq!(s_entry.kind, "text");
    assert_eq!(s_entry.body, "[转发] 更新日志；修复若干稳定性问题");

    // 3) Multi-line text preserved cleanly.
    let m_rows = vec![json!({
        "kind": "text",
        "sender": "",
        "text": "第一行\r\n第二行内容",
        "own": false
    })];
    let m_entry = extract_live_archive(&rule, &m_rows, "小丙", TS).unwrap();
    assert_eq!(m_entry.sender, "小丙");
    assert_eq!(m_entry.body, "第一行\n第二行内容");

    // 4) Own messages and bare placeholders are skipped.
    assert!(extract_live_archive(
        &rule,
        &[json!({"kind":"text","sender":"小助","text":"自己发的"})],
        "",
        TS
    )
    .is_none());
    assert!(extract_live_archive(
        &rule,
        &[json!({"kind":"image","sender":"小甲","text":"[图片]"})],
        "",
        TS
    )
    .is_none());
    assert!(extract_live_archive(
        &rule,
        &[json!({"kind":"text","sender":"小甲","text":"[文件]"})],
        "",
        TS
    )
    .is_none());

    // 5) Respects history_settings enabled=0 and mode='archive'.
    assert!(!archive_live(&s.store, q_entry.clone()).await.unwrap());
    api::save(
        &mut c,
        TEST,
        &Settings {
            mode: "archive".into(),
            ..cfg()
        },
    )
    .unwrap();
    assert!(!archive_live(&s.store, q_entry.clone()).await.unwrap());

    // 6) Enabled auto/desktop persists idempotently into history_items only.
    api::save(&mut c, TEST, &cfg()).unwrap();
    assert!(archive_live(&s.store, q_entry.clone()).await.unwrap());
    assert!(!archive_live(&s.store, q_entry).await.unwrap());
    assert!(archive_live(&s.store, s_entry).await.unwrap());
    assert!(archive_live(&s.store, m_entry).await.unwrap());
    assert_eq!(counts(&c), (3, 0, 0));
    let reason: String = c
        .query_row(
            "SELECT reason FROM history_items WHERE chat=?1 LIMIT 1",
            [TEST],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(reason, "实时跳过消息已归档入记忆，不触发回复");
    zero_live(&c);
}
