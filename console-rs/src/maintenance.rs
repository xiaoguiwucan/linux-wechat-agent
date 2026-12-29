//! Background work uses an independent cursor for each indexed group. A fresh
//! installation establishes a baseline before it can bill a model for new text.
use crate::{native_admin, workspace::text, App};
use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use serde_json::{json, Value};
use std::{
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

pub(crate) fn initialize(root: &Path) -> Result<(), String> {
    std::fs::create_dir_all(root.join("ai-memory")).map_err(|_| "无法创建记忆目录")?;
    crate::memories::init()?;
    let db = Connection::open(root.join("ai-memory/ai_memory.sqlite"))
        .map_err(|_| "无法初始化后台数据库")?;
    db.busy_timeout(Duration::from_secs(6))
        .map_err(|_| "设置数据库等待时间失败")?;
    db.execute_batch("CREATE TABLE IF NOT EXISTS native_cursors (chat TEXT PRIMARY KEY,seen INTEGER NOT NULL);
        CREATE INDEX IF NOT EXISTS idx_reply_outbox_created ON reply_outbox(created_at DESC);
        CREATE INDEX IF NOT EXISTS idx_reply_outbox_message ON reply_outbox(message_uid,mode);
        CREATE INDEX IF NOT EXISTS idx_agent_skill_runs_skill ON agent_skill_runs(skill_id,created_at DESC);
        CREATE INDEX IF NOT EXISTS idx_image_understanding_message ON image_understanding_cache(message_uid,updated_at DESC);").map_err(|_|"无法创建工作台数据索引")?;
    Ok(())
}

fn pending(settings: &Value) -> rusqlite::Result<Vec<(String, i64)>> {
    let root = crate::runtime();
    let mut db = Connection::open(root.join("ai-memory/ai_memory.sqlite"))?;
    let path = root.join("memory/wechat_memory.sqlite");
    if !path.is_file() {
        return Ok(vec![]);
    }
    let source = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let mut q=source.prepare("SELECT m.chat_username,MAX(m.rowid) FROM messages m JOIN chats c ON c.username=m.chat_username WHERE c.is_group=1 AND (?1='' OR c.username=?1) GROUP BY m.chat_username")?;
    let mut out = vec![];
    let tx = db.transaction()?;
    for row in q.query_map([text(settings, "chat_username")], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
    })? {
        let (chat, last) = row?;
        let seen: Option<i64> = tx
            .query_row(
                "SELECT seen FROM native_cursors WHERE chat=?1",
                [&chat],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(prev) = seen.filter(|s| *s <= last) {
            if prev == last {
                continue;
            }
            let count:i64=source.query_row("SELECT COUNT(*) FROM messages WHERE chat_username=?1 AND rowid>?2 AND type_label='text'",params![chat,prev],|r|r.get(0))?;
            if count >= settings["min_new_messages"].as_i64().unwrap_or(5).max(1) {
                out.push((chat, last));
            }
        } else {
            tx.execute(
                "INSERT OR REPLACE INTO native_cursors(chat,seen) VALUES(?1,?2)",
                params![chat, last],
            )?;
        }
    }
    tx.commit()?;
    Ok(out)
}

pub(crate) async fn scheduled(s: Arc<App>) {
    let pc = s.clone();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(600)).await;
            crate::personas::refresh(&pc).await;
        }
    });
    let mut last_photo = Instant::now();
    let mut last_extract = Instant::now();
    loop {
        tokio::time::sleep(Duration::from_secs(5)).await;
        let Ok(cfg) = native_admin::config() else {
            continue;
        };
        let sem = &cfg["semantic_extract"];
        if sem["enabled"] == true
            && last_extract.elapsed().as_secs()
                >= sem["interval_seconds"].as_u64().unwrap_or(10).max(5)
        {
            last_extract = Instant::now();
            if let Ok(list) = pending(sem) {
                for (chat, id) in list.into_iter().take(3) {
                    let data =
                        json!({"chat":chat,"limit":sem["limit"],"batch_size":sem["batch_size"]});
                    let outcome = crate::memories::dispatch(
                        &s,
                        "POST",
                        "/api/extract-memory",
                        &Value::Null,
                        &data,
                    )
                    .await;
                    if let Some(Ok(_)) = outcome {
                        if let Ok(db) =
                            Connection::open(crate::runtime().join("ai-memory/ai_memory.sqlite"))
                        {
                            let _ = db.execute(
                                "UPDATE native_cursors SET seen=?2 WHERE chat=?1",
                                params![chat, id],
                            );
                        }
                    } else {
                        tracing::warn!("定时提取未完成，稍后重试");
                        last_extract = Instant::now() + Duration::from_secs(180);
                        break;
                    }
                }
            }
        }
        let img = &cfg["skills"]["image_understanding"];
        if img["enabled"] == true
            && img["auto_analyze_image_messages"] == true
            && img["auto_analyze_chats"]
                .as_array()
                .is_some_and(|a| !a.is_empty())
            && last_photo.elapsed().as_secs()
                >= img["auto_analyze_interval_seconds"]
                    .as_u64()
                    .unwrap_or(360)
                    .max(30)
        {
            last_photo = Instant::now();
            let _ = crate::photos::dispatch(
                &s,
                "POST",
                "/api/photos/auto-run",
                &Value::Null,
                &json!({"limit":img["auto_analyze_batch_size"]}),
            )
            .await;
        }
    }
}
