use super::*;
use crate::indexer::history_fixture;
use serde_json::json;

fn configure(log: &Connection) {
    log.execute_batch(include_str!("../recovery/schema.sql"))
        .unwrap();
    log.execute_batch(include_str!("../history_sync/schema.sql"))
        .unwrap();
    log.execute_batch(include_str!("history_changes.sql"))
        .unwrap();
    log.execute_batch("INSERT INTO history_settings(chat,enabled) VALUES ('值班群',1);")
        .unwrap();
}
fn add(log: &Connection, uid: &str, sender: &str, at: i64, body: &str) {
    log.execute(
        "INSERT INTO history_items(uid,chat,at,sender,body,kind,source,source_key,digest,
        verified,precision_seconds,first_seen,status,reason)
        VALUES(?1,'值班群',?2,?3,?4,'text','desktop',?1,'digest',1,1,?2,'recovered','')",
        params![uid, at, sender, body],
    )
    .unwrap();
}
fn count(db: &Connection) -> i64 {
    db.query_row(
        "SELECT count(*) FROM messages WHERE message_table='history_items'",
        [],
        |r| r.get(0),
    )
    .unwrap()
}

#[test]
fn only_verified_recovered_text_in_an_enabled_trusted_room_is_projected() {
    let (tmp, dir, log) = tests::setup();
    let root = tmp.path();
    configure(&log);
    for (id, name) in [
        ("hs_one", "小王"),
        ("hs_ambiguous", "小李"),
        ("hs_owner", "我"),
        ("hs_review", "小陈"),
        ("hs_unverified", "小王"),
        ("hs_image", "小陈"),
        ("hs_other", "小王"),
        ("hs_untrusted", "小陈"),
        ("hs_unknown_id", "小陈"),
    ] {
        add(&log, id, name, 150, id);
    }
    log.execute_batch(
        "UPDATE history_items SET status='review' WHERE uid='hs_review';
        UPDATE history_items SET kind='image' WHERE uid='hs_image';
        UPDATE history_items SET verified=0 WHERE uid='hs_unverified';
        UPDATE history_items SET source='archive' WHERE uid='hs_unknown_id';
        UPDATE history_items SET chat='读书会' WHERE uid='hs_other';
        UPDATE history_items SET chat='私聊' WHERE uid='hs_untrusted';
        INSERT INTO history_settings(chat,enabled) VALUES('私聊',1);",
    )
    .unwrap();
    for _ in 0..2 {
        refresh(root, &dir, 180).unwrap();
        let local = open(root).unwrap();
        assert_eq!(count(&local), 1);
        let uid = local
            .query_row(
                "SELECT message_uid FROM messages WHERE message_table='history_items'",
                [],
                |r| r.get::<_, String>(0),
            )
            .unwrap();
        assert_eq!(uid, "hs_one");
    }
    for change in [
        "UPDATE history_settings SET memory_enabled=0",
        "UPDATE history_settings SET enabled=0",
        "UPDATE history_items SET status='matched' WHERE uid='hs_one'",
        "DELETE FROM history_items WHERE uid='hs_one'",
    ] {
        log.execute_batch(change).unwrap();
        refresh(root, &dir, 180).unwrap();
        assert_eq!(count(&open(root).unwrap()), 0);
        log.execute_batch(
            "UPDATE history_settings SET memory_enabled=1,enabled=1;
            UPDATE history_items SET status='recovered' WHERE uid='hs_one';",
        )
        .unwrap();
        refresh(root, &dir, 181).unwrap();
    }
    assert_eq!(
        log.query_row("SELECT count(*) FROM records", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        8
    );
}

#[test]
fn late_live_match_consumes_one_occurrence_and_never_merges_distinct_replies() {
    let (tmp, dir, log) = tests::setup();
    let root = tmp.path();
    configure(&log);
    add(&log, "hs_first", "小王", 600, "好");
    add(&log, "hs_second", "小王", 601, "好");
    add(&log, "hs_other", "小陈", 600, "好");
    add(&log, "hs_minute", "小王", 720, "好");
    add(&log, "hs_later", "小王", 900, "好");
    log.execute_batch("UPDATE history_items SET precision_seconds=60 WHERE uid='hs_minute'")
        .unwrap();
    let check = |n| {
        refresh(root, &dir, 1000).unwrap();
        let local = open(root).unwrap();
        assert_eq!(count(&local), n);
        let total = local
            .query_row(
                "SELECT count(*) FROM messages WHERE message_content='好'",
                [],
                |r| r.get::<_, i64>(0),
            )
            .unwrap();
        assert_eq!(total, 5);
    };
    check(5);
    log.execute_batch("INSERT INTO records VALUES(9,'值班群',603,'received','好','小王')")
        .unwrap();
    check(4);
    // Reconciliation pairs by occurrence, even if the closest timestamp
    // provisional match was the other instance.
    log.execute_batch(
        "UPDATE history_items SET status='matched',match_record_seq=9 WHERE uid='hs_first'",
    )
    .unwrap();
    check(4);
    log.execute_batch("INSERT INTO records VALUES(10,'值班群',790,'received','好','小王')")
        .unwrap();
    check(3);
    log.execute_batch(
        "UPDATE history_items SET status='matched',match_record_seq=10 WHERE uid='hs_minute'",
    )
    .unwrap();
    check(3);
    log.execute_batch("INSERT INTO records VALUES(11,'值班群',604,'received','好','小王')")
        .unwrap();
    check(2);
    log.execute_batch(
        "UPDATE history_items SET status='matched',match_record_seq=11 WHERE uid='hs_second'",
    )
    .unwrap();
    check(2);
    let ids = open(root)
        .unwrap()
        .prepare("SELECT message_uid FROM messages WHERE message_table='history_items' ORDER BY 1")
        .unwrap()
        .query_map([], |r| r.get::<_, String>(0))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(ids, vec!["hs_later", "hs_other"]);
}

#[test]
fn legacy_recovery_is_migrated_once_and_the_revision_survives_large_batches() {
    let (tmp, dir, log) = tests::setup();
    let root = tmp.path();
    log.execute_batch(include_str!("../recovery/schema.sql"))
        .unwrap();
    log.execute_batch("INSERT INTO recovery_items(uid,chat,at,sender,body,kind,source,evidence,status,mention,clock,created_at)
        VALUES('rc_first','值班群',320,'小王','旧补收','text','pelorus','preview_tail','recovered',0,'08:41',332)").unwrap();
    refresh(root, &dir, 400).unwrap();
    configure(&log);
    add(&log, "hs_migrated", "小王", 320, "旧补收");
    log.execute_batch(
        "UPDATE history_items SET source='recovery',source_key='rc_first';
        BEGIN;",
    )
    .unwrap();
    for n in 0..520 {
        add(&log, &format!("hs_{n}"), "小陈", 330, &format!("第{n}次"));
    }
    log.execute_batch("COMMIT;").unwrap();
    refresh(root, &dir, 400).unwrap();
    assert_eq!(count(&open(root).unwrap()), 512);
    log.execute_batch(include_str!("history_changes.sql"))
        .unwrap();
    refresh(root, &dir, 402).unwrap();
    let local = open(root).unwrap();
    assert_eq!(count(&local), 521);
    assert_eq!(
        local
            .query_row(
                "SELECT count(*) FROM messages WHERE message_content='旧补收'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        1
    );
    assert_eq!(
        log.query_row("SELECT count(*) FROM history_changes", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        521
    );
}

#[tokio::test]
async fn hybrid_lookup_uses_one_identity_live_and_history_and_withdraws_stale_hits() {
    let (tmp, dir, log) = tests::setup();
    let root = tmp.path();
    let now = chrono::Utc::now().timestamp();
    log.execute("UPDATE records SET at=at+?1", [now - 900])
        .unwrap();
    let local_id = workspace_id("值班群");
    refresh(root, &dir, now).unwrap();
    let raw = Connection::open(source_path(root, "")).unwrap();
    raw.execute_batch("CREATE TABLE chats(username TEXT PRIMARY KEY,display_name TEXT,is_group INTEGER,sort_timestamp INTEGER,last_timestamp INTEGER);
        CREATE TABLE messages(message_uid TEXT PRIMARY KEY,chat_username TEXT,chat_display_name TEXT,local_id INTEGER,
            type_label TEXT,create_time INTEGER,source TEXT,message_content TEXT,compress_content TEXT,content_sha256 TEXT);
        CREATE TABLE message_media(message_uid TEXT PRIMARY KEY,chat_username TEXT,media_path TEXT,thumb_path TEXT,mime_type TEXT,status TEXT);
        INSERT INTO chats VALUES('real@chatroom','值班群',1,0,0);
        INSERT INTO messages VALUES('external','real@chatroom','值班群',1,'text',unixepoch()-520,NULL,'wxid_a:'||char(10)||'东区交接班',NULL,'old');").unwrap();
    // Existing imports remain usable under their original id until a
    // trusted pair is configured. Display names alone never authorize it.
    refresh(root, &dir, now).unwrap();
    let page = archive::Archive::new(root.into());
    assert!(binding(root, "值班群").unwrap().is_none());
    assert!(overlays(root).unwrap().is_empty());
    assert_eq!(
        page.search(json!({"kind":"messages","chat":"real@chatroom"}))
            .await
            .unwrap()["items"][0]["id"],
        "external"
    );
    let visible = crate::lab::chats_at(root, "值班群").unwrap();
    assert!(visible.iter().any(|row| row["username"] == "real@chatroom"));
    assert!(visible
        .iter()
        .any(|row| row["username"] == local_id && row["archived_only"] == true));
    let ai = Connection::open(root.join("ai-memory/ai_memory.sqlite")).unwrap();
    ai.execute_batch("CREATE TABLE native_cursors(chat TEXT PRIMARY KEY,seen INTEGER NOT NULL);
        CREATE TABLE extract_retry(chat TEXT PRIMARY KEY,failures INTEGER NOT NULL,until INTEGER NOT NULL);
        INSERT INTO native_cursors VALUES ('real@chatroom',0)").unwrap();
    let cfg = json!({"min_new_messages":1,"limit":10,"chat_username":"real@chatroom"});
    let pending = || super::super::pending(root, &cfg, now).unwrap();
    let old = pending();
    assert_eq!(old.len(), 1);
    assert_eq!(old[0].chat, "real@chatroom");
    assert!(history_fixture(root, "real@chatroom", true)["results"]
        .to_string()
        .contains("external"));
    configure(&log);
    log.execute_batch("UPDATE history_settings SET enabled=0;")
        .unwrap();
    refresh(root, &dir, now).unwrap();
    assert!(binding(root, "值班群").unwrap().is_none());
    assert_eq!(pending()[0].chat, "real@chatroom");
    log.execute_batch("UPDATE history_settings SET enabled=1,mode='desktop';")
        .unwrap();
    add(&log, "hs_east", "小王", now - 520, "东区交接班");
    add(&log, "hs_enemy", "小陈", now - 518, "南区交接班");
    log.execute_batch("UPDATE history_items SET source='archive' WHERE uid='hs_east';")
        .unwrap();
    refresh(root, &dir, now).unwrap();
    assert_eq!(
        binding(root, "值班群").unwrap(),
        Some((String::new(), true))
    );
    assert_eq!(active_id(root, "值班群").unwrap(), local_id);
    assert!(overlays(root).unwrap().is_empty());
    assert!(pending().is_empty());
    assert_eq!(count(&open(root).unwrap()), 1);
    assert!(!history_fixture(root, &local_id, true)["results"]
        .to_string()
        .contains("东区交接班"));
    let visible = crate::lab::chats_at(root, "值班群").unwrap();
    assert_eq!(visible.len(), 2);
    assert_eq!(visible[0]["username"], local_id);
    assert_eq!(visible[0]["archived_only"], false);
    assert_eq!(visible[1]["username"], "real@chatroom");
    assert_eq!(visible[1]["archived_only"], true);
    log.execute_batch("UPDATE history_settings SET enabled=0;")
        .unwrap();
    refresh(root, &dir, now).unwrap();
    assert_eq!(active_id(root, "值班群").unwrap(), local_id);
    assert!(pending().is_empty());
    assert_eq!(count(&open(root).unwrap()), 0);
    log.execute_batch(
        "UPDATE history_settings SET enabled=1,mode='auto',archive_chat='real@chatroom';",
    )
    .unwrap();
    refresh(root, &dir, now).unwrap();
    assert_eq!(active_id(root, "值班群").unwrap(), local_id);
    assert_eq!(overlays(root).unwrap()["real@chatroom"], local_id);
    assert!(pending().iter().all(|w| w.chat == local_id && w.history));
    for term in ["值班群", "real@chatroom"] {
        let visible = crate::lab::chats_at(root, term).unwrap();
        assert_eq!(visible.len(), 1);
        assert_eq!(visible[0]["username"], local_id);
        assert_eq!(visible[0]["archived_only"], false);
        assert_eq!(visible[0]["message_count"], 4);
    }
    for scope in ["值班群", "real@chatroom", &local_id, ""] {
        let results = page
            .search(json!({"kind":"messages","chat":scope,"q":"东区交接班"}))
            .await
            .unwrap();
        let items = results["items"].as_array().unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["id"], "hs_east");
        assert_eq!(items[0]["sender"], "小王");
        assert_eq!(items[0]["source"], "history");
    }
    let overview = page.overview().await.unwrap();
    assert_eq!(overview["messages"], 5);
    assert_eq!(overview["groups"], 2);
    let query = |index| history_fixture(root, "real@chatroom", index)["results"].to_string();
    let text = query(true);
    let status = &history_fixture(root, "real@chatroom", false)["status"];
    assert_eq!(status["source_messages"], 5);
    assert_eq!(status["source_chats"], 2);
    assert_eq!(status["indexed_messages"], 5);
    assert_eq!(status["indexed_chunks"], 5);
    assert!(
        text.contains("hs_east") && text.contains("hello: 交接班") && !text.contains("external")
    );
    crate::memories::ensure_schema(&ai).unwrap();
    let local = open(root).unwrap();
    let evidence =
        || crate::memories::fixture_context(&ai, &local, &local_id, "还记得交接班吗", "小王", now);
    let context = evidence();
    assert!(
        context.contains("东区交接班")
            && context.contains("hello: 交接班")
            && !context.contains("南区交接班"),
        "{context}"
    );
    log.execute_batch("UPDATE history_settings SET memory_enabled=0")
        .unwrap();
    refresh(root, &dir, now).unwrap();
    assert!(pending().is_empty());
    assert!(!query(false).contains("external"));
    assert!(evidence().contains("hello: 交接班") && !evidence().contains("东区交接班"));
    assert!(!query(false).contains("hs_east"));
    assert!(!query(true).contains("hs_east"));
    for table in [
        "ai_chunks",
        "ai_vectors",
        "ai_indexed_messages",
        "ai_chunks_fts",
    ] {
        let sql = format!("SELECT count(*) FROM {table} WHERE chunk_uid LIKE 'hs_%'");
        assert_eq!(ai.query_row(&sql, [], |r| r.get::<_, i64>(0)).unwrap(), 0);
    }
    log.execute_batch("UPDATE history_settings SET memory_enabled=1")
        .unwrap();
    refresh(root, &dir, now).unwrap();
    assert!(query(true).contains("hs_east"));
    log.execute_batch("UPDATE history_settings SET enabled=0")
        .unwrap();
    refresh(root, &dir, now).unwrap();
    assert!(pending().is_empty());
    assert_eq!(overlays(root).unwrap()["real@chatroom"], local_id);
    assert!(!query(false).contains("external"));
    assert!(!query(true).contains("hs_east"));
    assert!(!evidence().contains("东区交接班"));
    assert_eq!(
        raw.query_row("SELECT count(*) FROM messages", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        1
    );
    log.execute_batch("UPDATE history_settings SET enabled=1")
        .unwrap();
    refresh(root, &dir, now).unwrap();
    assert!(query(true).contains("hs_east"));
    log.execute_batch("UPDATE history_settings SET mode='desktop';")
        .unwrap();
    refresh(root, &dir, now).unwrap();
    assert!(!query(true).contains("hs_east"));
    assert!(query(false).contains("hs_enemy"));
    assert!(pending().iter().all(|w| w.chat == local_id && w.history));
    assert_eq!(overlays(root).unwrap()["real@chatroom"], local_id);
    log.execute_batch("UPDATE history_settings SET mode='auto';")
        .unwrap();
    refresh(root, &dir, now).unwrap();
    assert!(query(true).contains("hs_east"));
    raw.execute_batch("INSERT INTO chats VALUES('other@chatroom','值班群',1,0,0)")
        .unwrap();
    refresh(root, &dir, now).unwrap();
    assert!(active_id(root, "值班群").unwrap().is_empty());
    assert!(overlays(root).unwrap().is_empty());
    assert!(pending().is_empty());
    assert!(page
        .search(json!({"kind":"messages","chat":"值班群"}))
        .await
        .is_err());
    assert_eq!(count(&local), 0);
}

#[test]
fn backfill_respects_existing_recall_and_shorter_history_retention() {
    let (tmp, dir, log) = tests::setup();
    let root = tmp.path();
    let day = 86400;
    configure(&log);
    log.execute_batch("CREATE TABLE config(k TEXT PRIMARY KEY,v TEXT);
        INSERT INTO config VALUES('rules','[{\"chat\":\"值班群\",\"policy\":{\"recall_days\":90}}]');
        UPDATE history_settings SET lookback_days=45;").unwrap();
    add(&log, "hs_then", "小王", day, "上次轮班");
    refresh(root, &dir, 44 * day).unwrap();
    let db = open(root).unwrap();
    assert_eq!(count(&db), 1);
    refresh(root, &dir, 47 * day).unwrap();
    assert_eq!(count(&db), 0);
    log.execute_batch("UPDATE history_settings SET lookback_days=180;")
        .unwrap();
    refresh(root, &dir, 48 * day).unwrap();
    assert_eq!(count(&db), 1);
    refresh(root, &dir, 92 * day).unwrap();
    assert_eq!(count(&db), 0);
}

#[test]
fn verified_history_schedules_rate_limited_live_first_extraction_and_withdraws_cleanly() {
    let (tmp, dir, log) = tests::setup();
    let root = tmp.path();
    configure(&log);
    refresh(root, &dir, 400).unwrap();
    let ai = Connection::open(root.join("ai-memory/ai_memory.sqlite")).unwrap();
    crate::memories::ensure_schema(&ai).unwrap();
    ai.execute_batch("CREATE TABLE IF NOT EXISTS native_cursors(chat TEXT PRIMARY KEY,seen INTEGER NOT NULL);
        CREATE TABLE IF NOT EXISTS extract_retry(chat TEXT PRIMARY KEY,failures INTEGER NOT NULL,until INTEGER NOT NULL);").unwrap();
    let cfg = json!({"min_new_messages":1,"limit":10,"history_cooldown_seconds":120,"history_batch_limit":2});
    let pending = |now: i64| super::super::pending(root, &cfg, now).unwrap();
    assert!(pending(800).is_empty());

    add(&log, "hs_archived_1", "小王", 200, "历史背景一");
    add(&log, "hs_archived_2", "小王", 201, "历史背景二");
    add(&log, "hs_archived_3", "小王", 202, "历史背景三");
    refresh(root, &dir, 401).unwrap();

    let before_records: i64 = log
        .query_row("SELECT count(*) FROM records", [], |r| r.get(0))
        .unwrap();
    // History schedules a bounded batch (limit=2) when enabled=1 && memory_enabled=1.
    let jobs = pending(800);
    assert_eq!(jobs.len(), 1);
    assert!(jobs[0].history);
    assert_eq!(jobs[0].chat, workspace_id("值班群"));
    let hist_ids = crate::memories::window_ids(&open(root).unwrap(), &jobs[0]);
    assert_eq!(hist_ids, vec!["hs_archived_1", "hs_archived_2"]);

    // Live messages always appear before historical windows in pending().
    log.execute_batch("INSERT INTO records VALUES(9,'值班群',402,'received','实时新问题','小王')")
        .unwrap();
    refresh(root, &dir, 403).unwrap();
    let jobs = pending(800);
    assert_eq!(jobs.len(), 2);
    assert!(!jobs[0].history);
    assert!(jobs[1].history);
    assert_eq!(
        crate::memories::window_ids(&open(root).unwrap(), &jobs[0]),
        vec![record_uid("值班群", 9, 402)]
    );

    // Completing the first history batch enforces per-group cooldown before the next batch.
    super::super::record_outcome(root, &jobs[1], true, 800).unwrap();
    assert!(pending(850).iter().all(|w| !w.history));
    let after_cooldown = pending(921);
    assert_eq!(after_cooldown.iter().filter(|w| w.history).count(), 1);
    let next_hist = after_cooldown.iter().find(|w| w.history).unwrap();
    assert_eq!(
        crate::memories::window_ids(&open(root).unwrap(), next_hist),
        vec!["hs_archived_3"]
    );

    // Turning memory_enabled=0 immediately stops scheduling history extraction and resets cursor.
    log.execute_batch("UPDATE history_settings SET memory_enabled=0")
        .unwrap();
    refresh(root, &dir, 930).unwrap();
    assert!(pending(950).iter().all(|w| !w.history));
    let cursor_count: i64 = ai
        .query_row("SELECT count(*) FROM history_extract_cursors", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(cursor_count, 0);

    // Zero spurious rows written to live records by history extraction.
    assert_eq!(
        log.query_row("SELECT count(*) FROM records", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        before_records + 1
    );
}
