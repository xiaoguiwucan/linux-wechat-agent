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

mod projection;
pub(crate) use projection::{
    active_id, binding, is_workspace, overlays, source_name, source_path, workspace_id,
    workspace_path, WORKSPACE,
};

pub(crate) fn initialize(root: &Path) -> Result<(), String> {
    std::fs::create_dir_all(root.join("ai-memory")).map_err(|_| "无法创建记忆目录")?;
    crate::memories::init()?;
    projection::initialize(root)?;
    let db = Connection::open(root.join("ai-memory/ai_memory.sqlite"))
        .map_err(|_| "无法初始化后台数据库")?;
    db.busy_timeout(Duration::from_secs(6))
        .map_err(|_| "设置数据库等待时间失败")?;
    db.execute_batch("CREATE TABLE IF NOT EXISTS native_cursors (chat TEXT PRIMARY KEY,seen INTEGER NOT NULL);
        CREATE TABLE IF NOT EXISTS extract_retry(chat TEXT PRIMARY KEY, failures INTEGER NOT NULL, until INTEGER NOT NULL);
        CREATE TABLE IF NOT EXISTS history_extract_cursors(chat TEXT PRIMARY KEY, seen INTEGER NOT NULL, last_run_at INTEGER NOT NULL DEFAULT 0);
        CREATE TABLE IF NOT EXISTS history_extract_retry(chat TEXT PRIMARY KEY, failures INTEGER NOT NULL, until INTEGER NOT NULL);
        CREATE INDEX IF NOT EXISTS idx_reply_outbox_created ON reply_outbox(created_at DESC);
        CREATE INDEX IF NOT EXISTS idx_reply_outbox_message ON reply_outbox(message_uid,mode);
        CREATE INDEX IF NOT EXISTS idx_agent_skill_runs_skill ON agent_skill_runs(skill_id,created_at DESC);
        CREATE INDEX IF NOT EXISTS idx_image_understanding_message ON image_understanding_cache(message_uid,updated_at DESC);").map_err(|_|"无法创建工作台数据索引")?;
    Ok(())
}

pub(crate) struct Window {
    pub chat: String,
    pub after: i64,
    pub through: i64,
    pub history: bool,
}

fn pending(root: &Path, settings: &Value, now: i64) -> rusqlite::Result<Vec<Window>> {
    let mut db = Connection::open(root.join("ai-memory/ai_memory.sqlite"))?;
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS history_extract_cursors(chat TEXT PRIMARY KEY, seen INTEGER NOT NULL, last_run_at INTEGER NOT NULL DEFAULT 0);
         CREATE TABLE IF NOT EXISTS history_extract_retry(chat TEXT PRIMARY KEY, failures INTEGER NOT NULL, until INTEGER NOT NULL);",
    )?;
    let merged = projection::extraction_reservations(root)?;
    let requested = text(settings, "chat_username");
    let requested = merged
        .get(requested)
        .filter(|s| !s.is_empty())
        .map_or(requested, String::as_str);
    let mut out = vec![];
    for (file, local) in [("memory/wechat_memory.sqlite", false), (WORKSPACE, true)] {
        let path = root.join(file);
        if !path.is_file() {
            continue;
        }
        let source = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        let ready=source.query_row("SELECT count(*)=2 FROM sqlite_master WHERE type='table' AND name IN ('chats','messages')",[],|r|r.get::<_,bool>(0))?;
        if !ready {
            continue;
        }
        let scope = if local {
            "AND EXISTS(SELECT 1 FROM workspace_progress p WHERE p.chat=c.username AND p.active=1)"
        } else {
            ""
        };
        let mut q=source.prepare(&format!("SELECT c.username,COALESCE((SELECT MAX(rowid) FROM messages WHERE chat_username=c.username),0)
            FROM chats c WHERE c.is_group=1 AND (?1='' OR c.username=?1) {scope}"))?;
        let tx = db.transaction()?;
        for row in q.query_map([requested], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
        })? {
            let (chat, last) = row?;
            if is_workspace(&chat) != local || merged.contains_key(&chat) {
                continue;
            }
            let cursor: Option<(i64, i64)> = tx
                .query_row(
                    "SELECT seen,COALESCE((SELECT until FROM extract_retry WHERE chat=?1),0)
                FROM native_cursors WHERE chat=?1",
                    [&chat],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let Some((prev, retry)) = cursor.filter(|(seen, _)| *seen <= last) else {
                tx.execute(
                    "INSERT OR REPLACE INTO native_cursors(chat,seen) VALUES(?1,?2)",
                    params![chat, last],
                )?;
                continue;
            };
            if prev == last || retry > now {
                continue;
            }
            let min = settings["min_new_messages"]
                .as_i64()
                .unwrap_or(5)
                .clamp(1, 10000);
            let limit = settings["limit"].as_i64().unwrap_or(80).clamp(1, 500);
            // A burst larger than the limit must not skip older rows. Pick
            // the first window, freeze it, and let the next pass catch up.
            // Historical backfill is locally searchable. Never bill the model
            // for a backlog solely because reconciliation inserted old rows.
            let live = if local {
                "AND message_table<>'history_items'"
            } else {
                ""
            };
            let mut ids=source.prepare_cached(&format!("SELECT rowid FROM messages WHERE chat_username=?1 AND rowid>?2 AND rowid<=?3
                {live} AND type_label='text' AND trim(COALESCE(NULLIF(message_content,''),compress_content,''))<>'' ORDER BY rowid LIMIT ?4"))?;
            let ids = ids
                .query_map(params![chat, prev, last, min.max(limit)], |r| {
                    r.get::<_, i64>(0)
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            if ids.len() >= min as usize {
                let through = ids[ids.len().min(limit as usize) - 1];
                out.push(Window {
                    chat,
                    after: prev,
                    through,
                    history: false,
                });
            }
        }
        tx.commit()?;
    }
    // Phase 2: automatic, rate-limited structured memory extraction for verified history_items.
    if settings["history_extract_enabled"] != false {
        let ws_path = root.join(WORKSPACE);
        if ws_path.is_file() {
            let source = Connection::open_with_flags(
                ws_path,
                OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
            )?;
            let ready = source.query_row(
                "SELECT count(*)=2 FROM sqlite_master WHERE type='table' AND name IN ('chats','messages')",
                [],
                |r| r.get::<_, bool>(0),
            )?;
            if ready {
                let enabled_titles: std::collections::HashSet<String> = {
                    let app_db = root.join("workspace/workspace.sqlite3");
                    if app_db.is_file() {
                        Connection::open_with_flags(
                            app_db,
                            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
                        )
                        .and_then(|c| {
                            let has_tbl: bool = c.query_row(
                                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='history_settings')",
                                [],
                                |r| r.get(0),
                            )?;
                            if !has_tbl {
                                return Ok(std::collections::HashSet::new());
                            }
                            let mut st = c.prepare(
                                "SELECT chat FROM history_settings WHERE enabled=1 AND memory_enabled=1",
                            )?;
                            let rows = st
                                .query_map([], |r| r.get::<_, String>(0))?
                                .collect::<rusqlite::Result<std::collections::HashSet<_>>>()?;
                            Ok(rows)
                        })
                        .unwrap_or_default()
                    } else {
                        std::collections::HashSet::new()
                    }
                };
                if !enabled_titles.is_empty() {
                    let cooldown = settings["history_cooldown_seconds"]
                        .as_i64()
                        .unwrap_or(120)
                        .clamp(0, 86400);
                    let history_limit = settings["history_batch_limit"]
                        .as_i64()
                        .unwrap_or(24)
                        .clamp(1, 80);
                    let mut q = source.prepare(
                        "SELECT c.username, c.display_name,
                            COALESCE((SELECT MAX(rowid) FROM messages WHERE chat_username=c.username AND message_table='history_items' AND source_message_db='workspace' AND type_label='text' AND sender_display_name<>''), 0)
                         FROM chats c
                         WHERE c.is_group=1 AND (?1='' OR c.username=?1)
                           AND EXISTS(SELECT 1 FROM workspace_progress p WHERE p.chat=c.username AND p.active=1)",
                    )?;
                    let tx = db.transaction()?;
                    for row in q.query_map([requested], |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, i64>(2)?,
                        ))
                    })? {
                        let (chat, title, max_row) = row?;
                        if max_row <= 0
                            || !is_workspace(&chat)
                            || merged.contains_key(&chat)
                            || !enabled_titles.contains(&title)
                        {
                            continue;
                        }
                        let cursor: Option<(i64, i64, i64)> = tx
                            .query_row(
                                "SELECT seen, last_run_at, COALESCE((SELECT until FROM history_extract_retry WHERE chat=?1), 0)
                                 FROM history_extract_cursors WHERE chat=?1",
                                [&chat],
                                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                            )
                            .optional()?;
                        let (prev, last_run_at, retry_until) = match cursor {
                            Some((seen, last, until)) if seen <= max_row => (seen, last, until),
                            _ => {
                                tx.execute(
                                    "INSERT OR REPLACE INTO history_extract_cursors(chat, seen, last_run_at) VALUES(?1, 0, 0)",
                                    [&chat],
                                )?;
                                (0, 0, 0)
                            }
                        };
                        if prev >= max_row
                            || retry_until > now
                            || (last_run_at > 0 && now.saturating_sub(last_run_at) < cooldown)
                        {
                            continue;
                        }
                        let mut ids = source.prepare_cached(
                            "SELECT rowid FROM messages
                             WHERE chat_username=?1 AND rowid>?2 AND rowid<=?3
                               AND message_table='history_items' AND source_message_db='workspace'
                               AND type_label='text' AND sender_display_name<>''
                               AND trim(COALESCE(NULLIF(message_content,''),compress_content,''))<>''
                             ORDER BY rowid LIMIT ?4",
                        )?;
                        let ids = ids
                            .query_map(params![chat, prev, max_row, history_limit], |r| {
                                r.get::<_, i64>(0)
                            })?
                            .collect::<rusqlite::Result<Vec<_>>>()?;
                        if let Some(&through) = ids.last() {
                            out.push(Window {
                                chat,
                                after: prev,
                                through,
                                history: true,
                            });
                        }
                    }
                    tx.commit()?;
                }
            }
        }
    }
    Ok(out)
}

fn record_outcome(root: &Path, window: &Window, ok: bool, now: i64) -> rusqlite::Result<i64> {
    let mut db = Connection::open(root.join("ai-memory/ai_memory.sqlite"))?;
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS history_extract_cursors(chat TEXT PRIMARY KEY, seen INTEGER NOT NULL, last_run_at INTEGER NOT NULL DEFAULT 0);
         CREATE TABLE IF NOT EXISTS history_extract_retry(chat TEXT PRIMARY KEY, failures INTEGER NOT NULL, until INTEGER NOT NULL);",
    )?;
    let tx = db.transaction()?;
    let mut delay = 0;
    if window.history {
        if ok {
            tx.execute(
                "INSERT OR REPLACE INTO history_extract_cursors(chat, seen, last_run_at) VALUES(?1, ?2, ?3)",
                params![window.chat, window.through, now],
            )?;
            tx.execute(
                "DELETE FROM history_extract_retry WHERE chat=?1",
                [&window.chat],
            )?;
        } else {
            let failures: i64 = tx
                .query_row(
                    "SELECT failures FROM history_extract_retry WHERE chat=?1",
                    [&window.chat],
                    |r| r.get(0),
                )
                .optional()?
                .unwrap_or(0);
            delay = (180_i64 << failures.clamp(0, 5)).min(3600);
            tx.execute(
                "INSERT OR REPLACE INTO history_extract_retry(chat, failures, until) VALUES(?1, ?2, ?3)",
                params![window.chat, failures + 1, now + delay],
            )?;
        }
    } else if ok {
        tx.execute(
            "UPDATE native_cursors SET seen=?2 WHERE chat=?1 AND seen=?3",
            params![window.chat, window.through, window.after],
        )?;
        tx.execute("DELETE FROM extract_retry WHERE chat=?1", [&window.chat])?;
    } else {
        let failures: i64 = tx
            .query_row(
                "SELECT failures FROM extract_retry WHERE chat=?1",
                [&window.chat],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(0);
        delay = (180_i64 << failures.clamp(0, 5)).min(3600);
        tx.execute(
            "INSERT OR REPLACE INTO extract_retry(chat,failures,until) VALUES(?1,?2,?3)",
            params![window.chat, failures + 1, now + delay],
        )?;
    }
    tx.commit()?;
    Ok(delay)
}

fn event(root: &Path, level: &str, message: &str) {
    use std::io::Write;
    let file = root.join("agent-console/system_events.jsonl");
    if file.is_symlink() || file.parent().is_some_and(Path::is_symlink) {
        return;
    }
    if let Ok(mut out) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(file)
    {
        let line = json!({"category":"memory","epoch":chrono::Utc::now().timestamp(),"level":level,"message":message});
        let _ = out.write_all(format!("{line}\n").as_bytes());
    }
}

async fn extract_due(s: &App, sem: &Value) {
    let settings = sem.clone();
    let Ok(Ok(list)) = tokio::task::spawn_blocking(move || {
        pending(&crate::runtime(), &settings, chrono::Utc::now().timestamp())
    })
    .await
    else {
        tracing::warn!("记忆调度读取失败");
        return;
    };
    let (live_list, hist_list): (Vec<_>, Vec<_>) = list.into_iter().partition(|w| !w.history);
    let queue: Vec<_> = live_list
        .into_iter()
        .take(3)
        .chain(hist_list.into_iter().take(1))
        .collect();
    for window in queue {
        // A previous job can spend seconds inside the model while another
        // room changes its history settings. Recheck before reading raw data.
        let chat = window.chat.clone();
        let allowed = tokio::task::spawn_blocking(move || {
            projection::extraction_reservations(&crate::runtime())
                .is_ok_and(|reserved| !reserved.contains_key(&chat))
        })
        .await;
        if !matches!(allowed, Ok(true)) {
            continue;
        }
        let data = if window.history {
            let batch_size = sem["history_batch_size"]
                .as_u64()
                .unwrap_or_else(|| sem["batch_size"].as_u64().unwrap_or(12).max(12));
            let limit = sem["history_batch_limit"].as_u64().unwrap_or(24);
            json!({"chat":window.chat,"limit":limit,"batch_size":batch_size})
        } else {
            json!({"chat":window.chat,"limit":sem["limit"],"batch_size":sem["batch_size"]})
        };
        let result = crate::memories::extract(s, &Value::Null, &data, Some(&window)).await;
        if result.as_ref().is_err_and(|s| s == "记忆提取正在运行") {
            break;
        }
        let root = crate::runtime();
        let Ok(delay) = record_outcome(
            &root,
            &window,
            result.is_ok(),
            chrono::Utc::now().timestamp(),
        ) else {
            tracing::warn!("记忆调度进度暂时无法保存");
            continue;
        };
        match result {
            Ok(data) => event(
                &root,
                "success",
                &format!(
                    "自动记忆抽取完成，共 {} 条消息，{} 条事实，{} 份人物画像",
                    data["message_count"],
                    data["counts"]["facts"],
                    data["counts"]["people_profiles"]
                ),
            ),
            Err(e) => event(
                &root,
                "error",
                &format!(
                    "自动记忆抽取失败，{}。本群 {delay} 秒后重试",
                    crate::memories::public_error(&e)
                ),
            ),
        }
    }
}

pub(crate) async fn scheduled(s: Arc<App>) {
    tokio::spawn(projection::watch());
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
            extract_due(&s, sem).await;
        }
        let img = &cfg["skills"]["image_understanding"];
        // Group-specific vision opts in independently of the legacy list.
        // The queue resolves each group again before calling a model.
        if img["enabled"] != false
            && img["auto_enabled"] != false
            && last_photo.elapsed().as_secs()
                >= img["auto_analyze_interval_seconds"]
                    .as_u64()
                    .unwrap_or(360)
                    .max(30)
        {
            last_photo = Instant::now();
            let app = s.clone();
            let batch = json!({"limit":img["auto_analyze_batch_size"]});
            tokio::spawn(async move {
                let _ = crate::photos::dispatch(
                    &app,
                    "POST",
                    "/api/photos/auto-run",
                    &Value::Null,
                    &batch,
                )
                .await;
            });
        }
    }
}
