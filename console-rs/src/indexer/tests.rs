use super::*;
use axum::body::{to_bytes, Body};
use axum::http::Request;
use sha2::Digest;
use tower::ServiceExt;

fn fixture() -> (tempfile::TempDir, Files) {
    let temp = tempfile::tempdir().unwrap();
    let paths = Files::new(temp.path(), 5.);
    fs::create_dir_all(paths.source.parent().unwrap()).unwrap();
    fs::create_dir_all(paths.ai.parent().unwrap()).unwrap();
    let source = Connection::open(&paths.source).unwrap();
    source.execute_batch("CREATE TABLE chats(username TEXT PRIMARY KEY,display_name TEXT,is_group INTEGER,sort_timestamp INTEGER,last_timestamp INTEGER);
        CREATE TABLE messages(message_uid TEXT PRIMARY KEY,chat_username TEXT,chat_display_name TEXT,local_id INTEGER,
             type_label TEXT,create_time INTEGER,source TEXT,message_content TEXT,compress_content TEXT,content_sha256 TEXT);
        CREATE INDEX idx_messages_chat_time ON messages(chat_username,create_time,local_id);
        CREATE TABLE message_media(message_uid TEXT PRIMARY KEY,chat_username TEXT,media_path TEXT,thumb_path TEXT,mime_type TEXT,status TEXT);
        INSERT INTO chats VALUES('A','读书会',1,0,0),('B','其他群',1,0,0);
        INSERT INTO messages VALUES
           ('a','A','读书会',1,'text',1700000000,NULL,'wxid_x:
消息内容',NULL,'plain'),
           ('b','B','其他群',1,'text',unixepoch(),NULL,'另一个群的消息内容',NULL,'other'),
           ('c','A','读书会',2,'text',unixepoch(),NULL,'wxid_x:
交接班通知',NULL,'third'),
           ('d','A','读书会',3,'image',unixepoch(),NULL,'wxid_x:<msg>pic</msg>',NULL,'fourth');
        INSERT INTO message_media VALUES('d','A','pic.jpg',NULL,'image/jpeg','ok');").unwrap();
    paths.initialized().unwrap();
    (temp, paths)
}
#[test]
fn vector_and_chunk_match_v1_fixtures() {
    let terms = message::terms("读书会 交接班？@松果3号 收到收到");
    let (vec, norm) = message::vector(&terms, DIM);
    assert!((norm - 8.638037377842096).abs() < 1e-12);
    assert_eq!(
        format!("{:x}", sha2::Sha256::digest(message::pack(&vec))),
        "b1a93e9b33899726275cf349401b45a1380f653d3c3c1f5ea7fbbcce2fe79d32"
    );
    let (_t, paths) = fixture();
    let before = fs::read(&paths.source).unwrap();
    let out = worker::run(&paths, 100, 3600, 64).unwrap();
    assert_eq!(out["indexed_messages"], 4);
    let ai = read(&paths.ai).unwrap();
    let (hash,blob):(String,Vec<u8>)=ai.query_row("SELECT c.content_sha256,v.vector FROM ai_chunks c JOIN ai_vectors v USING(chunk_uid) WHERE chunk_uid='a'",[],|r|Ok((r.get(0)?,r.get(1)?))).unwrap();
    assert_eq!(
        hash,
        "ae6a49d4a0cc29865b2e44ff01dca3b7e08abbf2155641be75f73fafc9af7fbd"
    );
    assert_eq!(
        format!("{:x}", sha2::Sha256::digest(blob)),
        "c693db150b9ac88a6a6db8235907ffb0299bd6b8735b511d61bb82cb1d57af44"
    );
    assert_eq!(before, fs::read(&paths.source).unwrap());
    assert!(read(&paths.source)
        .unwrap()
        .execute("DELETE FROM messages", [])
        .is_err());
}
#[test]
fn xml_quotation_and_safe_text() {
    let (name,body)=message::parse("wxid_real:<msg><appmsg><title><![CDATA[值班通知]]></title><des>安排</des><refermsg><displayname>小王</displayname><content>&lt;msg&gt;已收到&lt;/msg&gt;</content></refermsg></appmsg></msg>","link_or_file","");
    assert_eq!(name, "wxid_real");
    assert_eq!(body, "值班通知；安排；引用 小王: 已收到");
    assert_eq!(
        message::parse("张三:\n 你好  &#33;", "text", "").1,
        "张三: 你好 !"
    );
    assert_eq!(
        message::parse("wxid_x:<msg>raw</msg>", "image", ""),
        ("wxid_x".into(), "[图片]".into())
    );
}

#[test]
fn rotating_overlap_does_not_stall_or_duplicate_rows() {
    let (_t, files) = fixture();
    for n in 1..=4 {
        let r = worker::run(&files, 1, 3600, DIM).unwrap();
        assert_eq!(r["indexed_messages"], 1);
        assert_eq!(r["total_chunks"], n);
    }
    let source = Connection::open(&files.source).unwrap();
    let ai = read(&files.ai).unwrap();
    let unchanged = worker::run(&files, 1, 3600, DIM).unwrap();
    assert_eq!(unchanged["skipped_messages"], 1);
    source.execute_batch("UPDATE messages SET message_content='改成早班' WHERE message_uid='c';
        UPDATE message_media SET thumb_path='thumbnail.jpg' WHERE message_uid='d';
        INSERT INTO messages VALUES('late','A','读书会',4,'text',100,NULL,'迟到补录',NULL,'older');").unwrap();
    let r = worker::run(&files, 1, 3600, DIM).unwrap();
    assert_eq!(r["total_chunks"], 5);
    for _ in 0..4 {
        worker::run(&files, 1, 3600, DIM).unwrap();
    }
    let content = ai
        .query_row("SELECT text FROM ai_chunks WHERE chunk_uid='c'", [], |r| {
            r.get::<_, String>(0)
        })
        .unwrap();
    assert!(content.contains("改成早班"));
    let media = ai
        .query_row(
            "SELECT source_json FROM ai_chunks WHERE chunk_uid='d'",
            [],
            |r| r.get::<_, String>(0),
        )
        .unwrap();
    assert!(media.contains("thumbnail.jpg"));
    assert_eq!(
        ai.query_row("SELECT COUNT(*) FROM ai_chunks_fts", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        5
    );
    let status = status(&files).unwrap();
    assert_eq!(status["source_messages"], 5);
    assert_eq!(status["indexed_messages"], 5);
    assert_eq!(status["worker"]["ok"], true);
    assert_eq!(status["worker"]["interval_seconds"], 5.0);
}

#[test]
fn mixed_dimensions_fts_recency_and_context_are_scoped() {
    let (_t, files) = fixture();
    worker::run(&files, 2, 0, 64).unwrap();
    worker::run(&files, 2, 0, DIM).unwrap();
    let all = search::find(&files, "消息内容", "A", 8, 0).unwrap();
    assert_eq!(all["results"].as_array().unwrap().len(), 3);
    assert_eq!(all["results"][0]["chunk_uid"], "a");
    let current = search::find(&files, "消息内容", "A", 8, 1).unwrap();
    assert_eq!(current["results"].as_array().unwrap().len(), 2);
    assert!(current["results"]
        .as_array()
        .unwrap()
        .iter()
        .all(|r| r["chat_username"] == "A" && r["chunk_uid"] != "a"));
    let view = search::context(&files, "交接班通知", "A", 2, 1).unwrap();
    assert_eq!(view["recent"][0]["message_uid"], "d");
    assert_eq!(view["recent"][1]["message_uid"], "c");
    assert_eq!(view["memories"][0]["chunk_uid"], "c");
    assert!(text(&view, "prompt_context").contains("# Relevant long-term memories"));
    assert!(!view.to_string().contains("其他群"));
    Connection::open(&files.ai)
        .unwrap()
        .execute_batch("DROP TABLE ai_chunks_fts")
        .unwrap();
    let fallback = search::find(&files, "交接班通知", "A", 1, 0).unwrap();
    assert_eq!(fallback["results"][0]["chunk_uid"], "c");
}
async fn call(paths: &Files, method: &str, url: &str, raw: &str, code: StatusCode) -> Value {
    let response = router(paths.clone())
        .oneshot(
            Request::builder()
                .method(method)
                .uri(url)
                .body(Body::from(raw.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let body = to_bytes(response.into_body(), 500_000).await.unwrap();
    let value: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(status, code, "{value}");
    value
}
#[tokio::test]
async fn api_8090_routes_preserve_v1_shapes() {
    let (_t, paths) = fixture();
    let r = call(&paths, "POST", "/api/index", "{}", StatusCode::OK).await;
    assert_eq!(r["indexed_messages"], 4);
    for route in ["/", "/api/status"] {
        let r = call(&paths, "GET", route, "", StatusCode::OK).await;
        assert_eq!(r["last_run"]["indexed_messages"], 4);
        assert_eq!(r["source_chats"], 2);
    }
    let r = call(&paths, "GET", "/api/chats", "", StatusCode::OK).await;
    assert_eq!(r["chats"].as_array().unwrap().len(), 2);
    let r = call(
        &paths,
        "GET",
        "/api/context?chat=A&recent_limit=1",
        "",
        StatusCode::OK,
    )
    .await;
    assert_eq!(r["recent"].as_array().unwrap().len(), 1);
    let r = call(
        &paths,
        "POST",
        "/api/context",
        r#"{"chat":"A","query":"交接班","memory_limit":1}"#,
        StatusCode::OK,
    )
    .await;
    assert_eq!(r["memories"].as_array().unwrap().len(), 1);
    let r = call(
        &paths,
        "GET",
        "/api/search?chat=A&q=wxid_x&limit=1",
        "",
        StatusCode::OK,
    )
    .await;
    assert_eq!(r["results"].as_array().unwrap().len(), 1);
    let r = call(
        &paths,
        "POST",
        "/api/search",
        r#"{"chat":"B","query":"消息内容"}"#,
        StatusCode::OK,
    )
    .await;
    assert_eq!(r["results"][0]["chunk_uid"], "b");
    call(&paths, "GET", "/api/context", "", StatusCode::NOT_FOUND).await;
    call(
        &paths,
        "POST",
        "/api/index",
        "bad json",
        StatusCode::BAD_REQUEST,
    )
    .await;
    call(&paths, "GET", "/unexpected", "", StatusCode::NOT_FOUND).await;
}

#[test]
fn workspace_and_legacy_index_keep_independent_cursors_and_literal_senders() {
    let (_tmp, files) = fixture();
    let id = crate::maintenance::workspace_id("工作群");
    let db = Connection::open(files.workspace().source).unwrap();
    db.execute_batch(include_str!("../maintenance/projection.sql"))
        .unwrap();
    db.execute(
        "INSERT INTO chats(username,display_name,updated_at) VALUES(?1,'工作群','now')",
        [&id],
    )
    .unwrap();
    db.execute("INSERT INTO messages(message_uid,chat_username,chat_display_name,message_table,source_message_db,
         local_id,type_label,create_time,message_content,sender_display_name,content_sha256,ingested_at)
         VALUES('ws_msg',?1,'工作群','records','workspace',1,'text',unixepoch(),'alex:'||char(10)||'北区交接班','小王','hash','now')",[&id]).unwrap();
    let first = worker::run(&files, 100, 3600, DIM).unwrap();
    assert_eq!(first["indexed_messages"], 5);
    assert_eq!(status(&files).unwrap()["source_chats"], 3);
    let view = search::context(&files, "北区交接班", &id, 10, 3).unwrap();
    assert_eq!(view["recent"][0]["sender_hint"], "小王");
    assert_eq!(view["memories"][0]["sender_hint"], "小王");
    let ai = read(&files.ai).unwrap();
    let own = super::recall_dialogue(&ai, "北区交接班", &id, 10, 3, "小王").unwrap();
    assert_eq!(own["results"][0]["chunk_uid"], "ws_msg");
    assert!(own["results"][0].get("text").is_none());
    for (group, sender) in [("A", "小王"), (&*id, "李四")] {
        assert_eq!(
            super::recall_dialogue(&ai, "北区交接班", group, 10, 3, sender).unwrap()["results"],
            json!([])
        );
    }
    assert!(view["recent"][0]["text"]
        .as_str()
        .unwrap()
        .starts_with("alex:"));
    assert_eq!(
        worker::run(&files, 100, 0, DIM).unwrap()["indexed_messages"],
        0
    );
    let ai = read(&files.ai).unwrap();
    assert_eq!(meta(&ai, "native_source_rowid").unwrap().unwrap(), "4");
    assert_eq!(meta(&ai, "workspace_source_rowid").unwrap().unwrap(), "1");
    Connection::open(&files.source)
        .unwrap()
        .execute_batch("DROP TABLE message_media; DROP TABLE messages; DROP TABLE chats;")
        .unwrap();
    assert_eq!(status(&files).unwrap()["source_chats"], 1);
    assert_eq!(
        worker::run(&files, 100, 0, DIM).unwrap()["indexed_messages"],
        0
    );
}

#[test]
fn recall_retention_covers_only_the_selected_groups_vector_index() {
    let (_tmp, files) = fixture();
    let db = Connection::open(files.workspace().source).unwrap();
    db.execute_batch(include_str!("../maintenance/projection.sql"))
        .unwrap();
    let chat = crate::maintenance::workspace_id("值班群");
    db.execute(
        "INSERT INTO chats(username,display_name,updated_at) VALUES (?1,'值班群','now')",
        [&chat],
    )
    .unwrap();
    db.execute(
        "INSERT INTO workspace_retention(chat,days) VALUES(?1,60)",
        [&chat],
    )
    .unwrap();
    db.execute("INSERT INTO messages(message_uid,chat_username,message_table,source_message_db,
        local_id,type_label,create_time,message_content,sender_display_name,content_sha256,ingested_at)
        VALUES('ws_older',?1,'records','workspace',1,'text',unixepoch()-40*86400,'北区交接班','小王','hash','now')",[&chat]).unwrap();
    let present = || {
        worker::run(&files, 100, 3600, DIM).unwrap();
        read(&files.ai)
            .unwrap()
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM ai_vectors WHERE chunk_uid='ws_older')",
                [],
                |r| r.get::<_, bool>(0),
            )
            .unwrap()
    };
    assert!(present());
    db.execute("DELETE FROM workspace_retention", []).unwrap();
    assert!(!present());
}
