//! HTTP service for the already-imported plaintext archive. This process opens
//! the archive read-only and keeps every derived artifact under ai-memory.
use axum::{
    body::Bytes,
    extract::{DefaultBodyLimit, OriginalUri, Query, State},
    http::StatusCode,
    routing::{get, post},
    Json, Router,
};
use chrono::{DateTime, FixedOffset, SecondsFormat, Utc};
use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

mod message;
pub(crate) fn parse_message(content: &str, kind: &str, source: &str) -> (String, String) {
    message::parse(content, kind, source)
}
mod search;
pub(crate) use search::ranked as recall_dialogue;
pub(crate) use search::ranked_group_text as recall_group_dialogue;
#[cfg(test)]
mod tests;
mod worker;
#[cfg(test)]
pub(crate) fn history_fixture(root: &Path, chat: &str, index: bool) -> Value {
    let paths = Files::new(root, 5.);
    if index {
        worker::run(&paths, 5000, 0, DIM).unwrap();
    }
    let mut result = search::find(&paths, "交接班", chat, 50, 0).unwrap();
    result["status"] = status(&paths).unwrap();
    result
}
type ResultValue = Result<Value, String>;
const DIM: usize = 384;
#[derive(Clone)]
struct Files {
    source: PathBuf,
    ai: PathBuf,
    status: PathBuf,
    interval: Duration,
    gate: Arc<Mutex<()>>,
}

impl Files {
    fn new(root: &Path, interval: f64) -> Self {
        Self {
            source: root.join("memory/wechat_memory.sqlite"),
            ai: root.join("ai-memory/ai_memory.sqlite"),
            status: root.join("ai-memory/ai_status.json"),
            interval: Duration::from_secs_f64(interval.clamp(1.0, 86400.0)),
            gate: Arc::new(Mutex::new(())),
        }
    }
    fn workspace(&self) -> Self {
        Self {
            source: self.ai.with_file_name("workspace_memory.sqlite"),
            ..self.clone()
        }
    }

    fn local(&self) -> bool {
        self.source.ends_with("workspace_memory.sqlite")
    }

    fn overlays(&self) -> rusqlite::Result<HashMap<String, String>> {
        let root = self
            .ai
            .parent()
            .and_then(Path::parent)
            .ok_or(rusqlite::Error::InvalidPath(self.ai.clone()))?;
        crate::maintenance::overlays(root)
    }

    fn sources(&self) -> impl Iterator<Item = Self> {
        [self.clone(), self.workspace()]
            .into_iter()
            .filter(|f| f.source.is_file() && !f.source.is_symlink())
            // The legacy sync process can create an empty file while still
            // waiting for an account. Do not block the independent source.
            .filter(|f| {
                read(&f.source)
                    .and_then(|db| {
                        db.query_row(
                            "SELECT count(*)=3 FROM sqlite_master WHERE type='table'
                     AND name IN ('chats','messages','message_media')",
                            [],
                            |r| r.get::<_, bool>(0),
                        )
                    })
                    .unwrap_or(false)
            })
    }

    fn initialized(&self) -> rusqlite::Result<Connection> {
        let conn = Connection::open(&self.ai)?;
        conn.busy_timeout(Duration::from_secs(20))?;
        conn.execute_batch(include_str!("semantic.sql"))?;
        Ok(conn)
    }
}

fn read(path: &Path) -> rusqlite::Result<Connection> {
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.busy_timeout(Duration::from_secs(10))?;
    conn.pragma_update(None, "query_only", true)?;
    Ok(conn)
}
fn meta(conn: &Connection, key: &str) -> rusqlite::Result<Option<String>> {
    conn.query_row("SELECT value FROM ai_meta WHERE key=?1", [key], |r| {
        r.get(0)
    })
    .optional()
}
fn now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Secs, false)
}
fn local(at: Option<i64>) -> String {
    let Some(at) = at.filter(|t| *t != 0) else {
        return String::new();
    };
    DateTime::from_timestamp(at, 0)
        .map(|dt| {
            dt.with_timezone(&FixedOffset::east_opt(8 * 3600).unwrap())
                .format("%Y-%m-%d %H:%M:%S")
                .to_string()
        })
        .unwrap_or_else(|| at.to_string())
}
fn status(paths: &Files) -> rusqlite::Result<Value> {
    let mut out = json!({"ok":paths.ai.is_file(),"source_memory_db":paths.source,"ai_db":paths.ai});
    let overlays = paths.overlays()?;
    let aliases = json!(overlays.keys().collect::<Vec<_>>()).to_string();
    for files in paths.sources() {
        let db = read(&files.source)?;
        let hidden = if files.local() { "[]" } else { &aliases };
        let messages = crate::archive::visible_messages(&db, hidden)?;
        let chats = db.query_row(
            "SELECT count(*) FROM chats WHERE ?1='[]' OR
            username NOT IN (SELECT value FROM json_each(?1))",
            [hidden],
            |r| r.get::<_, i64>(0),
        )?;
        out["source_messages"] =
            json!(out["source_messages"].as_i64().unwrap_or_default() + messages);
        out["source_chats"] = json!(out["source_chats"].as_i64().unwrap_or_default() + chats);
    }
    if paths.ai.is_file() {
        let db = read(&paths.ai)?;
        for (k, t) in [
            ("indexed_chunks", "ai_chunks"),
            ("indexed_messages", "ai_indexed_messages"),
        ] {
            out[k] = json!(
                out[k].as_i64().unwrap_or_default()
                    + db.query_row(&format!("SELECT COUNT(*) FROM {t}"), [], |r| r
                        .get::<_, i64>(0))?
            );
        }
        if !overlays.is_empty() {
            let (chunks, messages) = db.query_row(
                "SELECT count(*), count(m.message_uid)
                FROM ai_chunks c LEFT JOIN ai_indexed_messages m ON m.message_uid=c.chunk_uid
                WHERE c.chat_username IN (SELECT value FROM json_each(?1))",
                [&aliases],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
            )?;
            out["indexed_chunks"] =
                json!(out["indexed_chunks"].as_i64().unwrap_or_default() - chunks);
            out["indexed_messages"] =
                json!(out["indexed_messages"].as_i64().unwrap_or_default() - messages);
        }
        let mut latest = 0;
        for key in ["last_source_create_time", "workspace_source_create_time"] {
            latest = latest.max(
                meta(&db, key)?
                    .and_then(|t| t.parse::<i64>().ok())
                    .unwrap_or_default(),
            );
        }
        out["last_source_create_time"] = json!(latest.to_string());
        out["updated_at"] = json!(meta(&db, "updated_at")?.unwrap_or_default());
        out["last_run"]=db.query_row(
            "SELECT started_at,finished_at,scanned_messages,indexed_messages,skipped_messages,details_json
                FROM ai_index_runs ORDER BY id DESC LIMIT 1",[],|r|Ok(json!({
                "started_at":r.get::<_,String>(0)?,"finished_at":r.get::<_,Option<String>>(1)?,
                "scanned_messages":r.get::<_,i64>(2)?,"indexed_messages":r.get::<_,i64>(3)?,
                "skipped_messages":r.get::<_,i64>(4)?,"details_json":r.get::<_,String>(5)?
            }))).optional()?.unwrap_or(Value::Null);
    }
    if let Some(v) = fs::read(&paths.status)
        .ok()
        .and_then(|data| serde_json::from_slice(&data).ok())
    {
        out["worker"] = v;
    }
    Ok(out)
}
fn chats(paths: &Files) -> rusqlite::Result<Value> {
    let overlays = paths.overlays()?;
    let mut indexed = HashMap::new();
    if paths.ai.is_file() {
        let ai = read(&paths.ai)?;
        let mut statement =
            ai.prepare("SELECT chat_username,COUNT(*) FROM ai_chunks GROUP BY chat_username")?;
        for entry in
            statement.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?
        {
            let (key, val) = entry?;
            indexed.insert(key, val);
        }
    }
    let mut all = vec![];
    for files in paths.sources() {
        let source = read(&files.source)?;
        let mut stmt = source.prepare(
            "SELECT c.username,c.display_name,c.is_group,COUNT(m.message_uid),MAX(m.create_time)
         FROM chats c LEFT JOIN messages m ON c.username=m.chat_username GROUP BY c.username
         ORDER BY COALESCE(MAX(m.create_time),c.sort_timestamp,c.last_timestamp,0) DESC",
        )?;
        let chats=stmt.query_map([],|r|{
        let chat=r.get::<_,String>(0)?;
        let latest=r.get::<_,Option<i64>>(4)?;
        Ok(json!({"username":chat,"display_name":r.get::<_,Option<String>>(1)?,"is_group":r.get::<_,i64>(2)?,
            "message_count":r.get::<_,i64>(3)?,"indexed_count":indexed.get(&chat).copied().unwrap_or(0),
            "latest_time":latest,"latest_time_text":local(latest)}))
    })?.collect::<rusqlite::Result<Vec<_>>>()?;
        all.extend(
            chats
                .into_iter()
                .filter(|c| !overlays.contains_key(text(c, "username"))),
        );
    }
    all.sort_by_key(|v| std::cmp::Reverse(v["latest_time"].as_i64().unwrap_or_default()));
    Ok(json!({"chats":all}))
}
fn number(v: &Value, key: &str, default: i64, min: i64, max: i64) -> i64 {
    v[key]
        .as_i64()
        .or_else(|| v[key].as_str()?.trim().parse().ok())
        .unwrap_or(default)
        .clamp(min, max)
}
fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or("")
}
fn handle(paths: &Files, path: &str, p: &Value) -> ResultValue {
    let q = if text(p, "q").is_empty() {
        text(p, "query")
    } else {
        text(p, "q")
    };
    let chat = text(p, "chat");
    if q.chars().count() > 3000 {
        return Err("query exceeds 3000 characters".into());
    }
    match path {
        "/" | "/api/status" => status(paths),
        "/api/chats" if paths.sources().next().is_none() => {
            return Ok(json!({"chats":[],"error":"source memory db not found"}))
        }
        "/api/chats" => chats(paths),
        "/api/index" => {
            return worker::run(
                paths,
                number(p, "batch_size", 5000, 1, 100000),
                number(p, "overlap_seconds", 3600, 0, 86400),
                number(p, "vector_dim", DIM as i64, 64, 4096) as usize,
            )
        }
        "/api/search" if !paths.ai.is_file() => {
            return Ok(json!({"query":q,"results":[],"error":"ai memory db not found"}))
        }
        "/api/search" => search::find(
            paths,
            q,
            chat,
            number(p, "limit", 8, 1, 50) as usize,
            number(p, "days", 0, 0, 3650),
        ),
        "/api/context" if chat.trim().is_empty() => return Ok(json!({"error":"chat is required"})),
        "/api/context" => search::context(
            paths,
            q,
            chat,
            number(p, "recent_limit", 20, 1, 100),
            number(p, "memory_limit", 8, 1, 50) as usize,
        ),
        _ => return Ok(json!({"error":"not found"})),
    }
    .map_err(|e| format!("database error: {e}"))
}
type Reply = (StatusCode, Json<Value>);
async fn request(paths: Files, path: String, params: Value) -> Reply {
    let result = tokio::task::spawn_blocking(move || handle(&paths, &path, &params)).await;
    match result {
        Ok(Ok(v)) if v.get("error").is_some() => (StatusCode::NOT_FOUND, Json(v)),
        Ok(Ok(v)) => (StatusCode::OK, Json(v)),
        Ok(Err(msg)) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error":msg})),
        ),
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error":"worker stopped"})),
        ),
    }
}
async fn get_route(
    State(paths): State<Files>,
    OriginalUri(uri): OriginalUri,
    Query(q): Query<HashMap<String, String>>,
) -> Reply {
    request(paths, uri.path().into(), json!(q)).await
}
async fn post_route(
    State(paths): State<Files>,
    OriginalUri(uri): OriginalUri,
    body: Bytes,
) -> Reply {
    let payload = if body.is_empty() {
        json!({})
    } else {
        match serde_json::from_slice::<Value>(&body) {
            Ok(v) if v.is_object() => v,
            _ => {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({"error":"invalid json"})),
                )
            }
        }
    };
    request(paths, uri.path().into(), payload).await
}
fn router(paths: Files) -> Router {
    Router::new()
        .route("/", get(get_route))
        .route("/api/status", get(get_route))
        .route("/api/chats", get(get_route))
        .route("/api/index", post(post_route))
        .route("/api/search", get(get_route).post(post_route))
        .route("/api/context", get(get_route).post(post_route))
        .fallback(|| async { (StatusCode::NOT_FOUND, Json(json!({"error":"not found"}))) })
        .layer(DefaultBodyLimit::max(2_000_000))
        .with_state(paths)
}
pub(crate) async fn serve() -> Result<(), Box<dyn std::error::Error>> {
    let bind = std::env::var("BIND").unwrap_or_else(|_| "0.0.0.0:8090".into());
    let interval = std::env::var("AI_MEMORY_INTERVAL")
        .ok()
        .and_then(|s| s.parse::<f64>().ok())
        .filter(|n| n.is_finite())
        .unwrap_or(5.);
    let files = Files::new(&crate::runtime(), interval);
    fs::create_dir_all(files.ai.parent().unwrap())?;
    files.initialized()?;
    let listener = tokio::net::TcpListener::bind(&bind).await?;
    let state = files.clone();
    tokio::spawn(async move {
        loop {
            let files = state.clone();
            match tokio::task::spawn_blocking(move || worker::run(&files, 2000, 3600, DIM)).await {
                Ok(Ok(_)) => {}
                Ok(Err(e)) => tracing::warn!(error=%e,"Memory index update failed"),
                Err(e) => tracing::warn!(error=%e,"Indexing task stopped"),
            }
            tokio::time::sleep(state.interval).await;
        }
    });
    axum::serve(listener, router(files)).await?;
    Ok(())
}
