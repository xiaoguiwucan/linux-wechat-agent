use super::*;

pub(super) fn run(files: &Files, batch: i64, overlap: i64, dim: usize) -> ResultValue {
    let _lock = files
        .gate
        .try_lock()
        .map_err(|_| "Indexer is already running")?;
    let result = index_all(files, batch, overlap, dim).map_err(|e| format!("database error: {e}"));
    let mut report = result
        .clone()
        .unwrap_or_else(|e| json!({"ok":false,"finished_at":now(),"error":e}));
    report["interval_seconds"] = json!(files.interval.as_secs_f64());
    let tmp = files.status.with_extension("json.tmp");
    fs::write(&tmp, report.to_string())
        .and_then(|_| fs::rename(tmp, &files.status))
        .map_err(|e| e.to_string())?;
    result
}

fn index_all(files: &Files, batch: i64, overlap: i64, dim: usize) -> rusqlite::Result<Value> {
    let mut combined: Option<Value> = None;
    for source in files.sources() {
        let mut result = index(&source, batch, overlap, dim)?;
        if let Some(previous) = combined {
            for k in ["scanned_messages", "indexed_messages", "skipped_messages"] {
                result[k] =
                    json!(result[k].as_i64().unwrap_or(0) + previous[k].as_i64().unwrap_or(0));
            }
            if let Some(types) = previous["type_counts"].as_object() {
                for (k, v) in types {
                    result["type_counts"][k] = json!(
                        result["type_counts"][k].as_i64().unwrap_or(0) + v.as_i64().unwrap_or(0)
                    );
                }
            }
        }
        combined = Some(result);
    }
    Ok(combined.unwrap_or_else(
        || json!({"ok":true,"state":"waiting_for_source","finished_at":now(),"indexed_messages":0}),
    ))
}

const CONTENT:&str="SELECT m.rowid,m.message_uid,m.chat_username,coalesce(NULLIF(m.chat_display_name,''),m.chat_username),
          m.local_id,m.type_label,m.create_time,substr(m.source,1,131072),
          substr(coalesce(NULLIF(m.message_content,''),m.compress_content,''),1,131072),m.content_sha256,
          mm.media_path,mm.thumb_path,mm.mime_type,mm.status
        FROM messages m LEFT JOIN message_media mm ON mm.message_uid=m.message_uid AND mm.chat_username=m.chat_username ";
struct Chunk {
    rowid: i64,
    id: String,
    chat: String,
    display: String,
    sender: String,
    time: Option<i64>,
    kind: Option<String>,
    text: String,
    source: String,
    hash: String,
}
fn build(row: &rusqlite::Row<'_>) -> rusqlite::Result<Chunk> {
    let id: String = row.get(1)?;
    let chat: String = row.get(2)?;
    let display: String = row.get(3)?;
    let kind = row.get::<_, Option<String>>(5)?;
    let label = kind
        .as_deref()
        .filter(|s| !s.is_empty())
        .unwrap_or("unknown");
    let time = row.get(6)?;
    let at = local(time);
    let raw = row.get::<_, String>(8)?;
    let (sender, body) = if row.as_ref().column_count() > 14 {
        (row.get::<_, String>(14)?, raw)
    } else {
        message::parse(
            &raw,
            label,
            &row.get::<_, Option<String>>(7)?.unwrap_or_default(),
        )
    };
    let speaker = if sender.is_empty() { "me" } else { &sender };
    let when = if at.is_empty() {
        String::new()
    } else {
        format!("\ntime: {at}")
    };
    let text = format!("chat: {display}\nsender: {speaker}{when}\ntype: {label}\ncontent: {body}");
    let source=json!({"message_uid":id,"chat_username":chat,"chat_display_name":display,"sender_hint":sender,
        "local_id":row.get::<_,i64>(4)?,"type_label":kind,"create_time":time,"content":body,
        "media_path":row.get::<_,Option<String>>(10)?,"thumb_path":row.get::<_,Option<String>>(11)?,
        "mime_type":row.get::<_,Option<String>>(12)?,"media_status":row.get::<_,Option<String>>(13)?}).to_string();
    let hash = message::chunk_hash(&row.get::<_, String>(9)?, &text);
    Ok(Chunk {
        rowid: row.get(0)?,
        id,
        chat,
        display,
        sender,
        time,
        kind,
        text,
        source,
        hash,
    })
}

fn ensure_fts(db: &Connection) -> bool {
    ["trigram", "unicode61 remove_diacritics 2"]
        .iter()
        .any(|tokenizer| {
            db.execute_batch(&format!(
                "CREATE VIRTUAL TABLE IF NOT EXISTS ai_chunks_fts
            USING fts5(chunk_uid UNINDEXED,chat_username UNINDEXED,text,tokenize='{tokenizer}')"
            ))
            .is_ok()
        })
}

fn put(c: &Connection, v: &Chunk, dim: usize, fts: bool, stamp: &str) -> rusqlite::Result<bool> {
    let previous=c.prepare_cached("SELECT c.content_sha256, i.content_sha256, v.dim,length(v.vector),
            CASE WHEN c.type_label IN ('image','video','sticker','voice') THEN c.source_json END
            FROM ai_chunks c LEFT JOIN ai_indexed_messages i ON i.chunk_uid=c.chunk_uid AND i.message_uid=c.chunk_uid
            LEFT JOIN ai_vectors v ON v.chunk_uid=c.chunk_uid WHERE c.chunk_uid=?1")?
        .query_row([&v.id],|r|Ok((r.get::<_,String>(0)?,r.get::<_,Option<String>>(1)?,
            r.get::<_,Option<usize>>(2)?,r.get::<_,Option<usize>>(3)?,r.get::<_,Option<String>>(4)?))).optional()?;
    if let Some((hash, indexed, prior_dim, size, media)) = &previous {
        if hash == &v.hash
            && indexed.as_ref() == Some(hash)
            && *prior_dim == Some(dim)
            && *size == Some(4 * dim)
        {
            // A completed media import may add a thumbnail after its message
            // was indexed. Keep the existing vector and refresh only metadata.
            if media.as_ref().is_some_and(|old| old != &v.source) {
                c.prepare_cached("UPDATE ai_chunks SET source_json=?1 WHERE chunk_uid=?2")?
                    .execute(params![v.source, v.id])?;
            }
            return Ok(false);
        }
    }
    let (vec, norm) = message::vector(&message::terms(&v.text), dim);
    c.prepare_cached(
        "INSERT INTO ai_chunks(chunk_uid,chat_username,chat_display_name,sender_hint,start_time,end_time,
             type_label,message_count,text,source_json,content_sha256,indexed_at)
         VALUES(?1,?2,?3,?4,?5,?5,?6,1,?7,?8,?9,?10)
         ON CONFLICT(chunk_uid) DO UPDATE SET chat_username=excluded.chat_username,
             chat_display_name=excluded.chat_display_name,sender_hint=excluded.sender_hint,
             start_time=excluded.start_time,end_time=excluded.end_time,type_label=excluded.type_label,
             message_count=1,text=excluded.text,source_json=excluded.source_json,
             content_sha256=excluded.content_sha256,indexed_at=excluded.indexed_at")?
        .execute(params![v.id,v.chat,v.display,v.sender,v.time,v.kind,v.text,v.source,v.hash,stamp])?;
    c.prepare_cached(
        "INSERT INTO ai_vectors(chunk_uid,dim,norm,vector) VALUES(?1,?2,?3,?4)
         ON CONFLICT(chunk_uid) DO UPDATE SET dim=excluded.dim,norm=excluded.norm,vector=excluded.vector")?
        .execute(params![v.id,dim,norm,message::pack(&vec)])?;
    c.prepare_cached(
        "INSERT INTO ai_indexed_messages(message_uid,content_sha256,chunk_uid,create_time,indexed_at)
         VALUES(?1,?2,?1,?3,?4) ON CONFLICT(message_uid) DO UPDATE SET content_sha256=excluded.content_sha256,
             chunk_uid=excluded.chunk_uid,create_time=excluded.create_time,indexed_at=excluded.indexed_at")?
        .execute(params![v.id,v.hash,v.time,stamp])?;
    if fts {
        // chunk_uid is UNINDEXED in v1's FTS5 table. Avoid a linear delete
        // scan per new message when indexing a fresh archive.
        if previous.is_some() {
            c.prepare_cached("DELETE FROM ai_chunks_fts WHERE chunk_uid=?1")?
                .execute([&v.id])?;
        }
        c.prepare_cached(
            "INSERT INTO ai_chunks_fts(chunk_uid,chat_username,text) VALUES(?1,?2,?3)",
        )?
        .execute(params![v.id, v.chat, v.text])?;
    }
    Ok(true)
}

fn set_meta(db: &Connection, key: &str, val: impl ToString) -> rusqlite::Result<()> {
    db.prepare_cached("INSERT INTO ai_meta(key,value) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value")?
        .execute(params![key,val.to_string()])?;
    Ok(())
}

fn remove_chunks(db: &Connection, uids: &[String], fts: bool) -> rusqlite::Result<()> {
    if uids.is_empty() {
        return Ok(());
    }
    let values = json!(uids).to_string();
    db.execute(
        "DELETE FROM ai_indexed_messages WHERE message_uid IN (SELECT value FROM json_each(?1))",
        [&values],
    )?;
    db.execute(
        "DELETE FROM ai_vectors WHERE chunk_uid IN (SELECT value FROM json_each(?1))",
        [&values],
    )?;
    db.execute(
        "DELETE FROM ai_chunks WHERE chunk_uid IN (SELECT value FROM json_each(?1))",
        [&values],
    )?;
    if fts {
        db.execute(
            "DELETE FROM ai_chunks_fts WHERE chunk_uid IN (SELECT value FROM json_each(?1))",
            [&values],
        )?;
    }
    Ok(())
}

// The search service runs separately and opens its sources read-only.
// Consume only new tombstones, including rows that had already been indexed.
fn retractions(
    source: &Connection,
    ai: &mut Connection,
    fts: bool,
    cursor: &mut i64,
) -> rusqlite::Result<()> {
    if !source.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='workspace_retracted')",
        [],|r|r.get::<_,bool>(0))? {return Ok(());}
    let old = meta(ai, "workspace_retraction")?
        .and_then(|v| v.parse::<i64>().ok())
        .unwrap_or_default();
    let mut changes=source.prepare("SELECT r.revision,r.uid,r.restart_at,m.rowid FROM workspace_retracted r
        LEFT JOIN messages m ON m.message_uid=r.uid WHERE r.revision>?1 ORDER BY r.revision LIMIT 1000")?;
    let mut rows = changes.query([old])?;
    let mut uids = vec![];
    let mut through = old;
    while let Some(r) = rows.next()? {
        through = r.get(0)?;
        uids.push(r.get::<_, String>(1)?);
        for column in [2, 3] {
            if let Some(from) = r.get::<_, Option<i64>>(column)? {
                *cursor = (*cursor).min(from.saturating_sub(1).max(0));
            }
        }
    }
    if through > old {
        let tx = ai.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        remove_chunks(&tx, &uids, fts)?;
        set_meta(&tx, "workspace_retraction", through)?;
        set_meta(&tx, "workspace_source_rowid", *cursor)?;
        tx.commit()?;
    }
    Ok(())
}
fn index(files: &Files, batch: i64, overlap: i64, dim: usize) -> rusqlite::Result<Value> {
    let started = Instant::now();
    let stamp = now();
    let source = read(&files.source)?;
    let mut ai = files.initialized()?;
    let fts = ensure_fts(&ai);
    let number = |key| -> rusqlite::Result<i64> {
        Ok(meta(&ai, key)?.and_then(|s| s.parse().ok()).unwrap_or(0))
    };
    let (cursor_key, review_key, time_key, sql) = if files.local() {
        (
            "workspace_source_rowid",
            "workspace_review_rowid",
            "workspace_source_create_time",
            CONTENT.replace("mm.status", "mm.status,m.sender_display_name"),
        )
    } else {
        (
            "native_source_rowid",
            "native_review_rowid",
            "last_source_create_time",
            CONTENT.to_owned(),
        )
    };
    let mut cursor = number(cursor_key)?;
    let mut review = number(review_key)?;
    let mut latest = number(time_key)?;
    let overlays = if files.local() {
        retractions(&source, &mut ai, fts, &mut cursor)?;
        HashMap::new()
    } else {
        files.overlays()?
    };
    let top: i64 = source.query_row("SELECT COALESCE(MAX(rowid),0) FROM messages", [], |r| {
        r.get(0)
    })?;
    if top < cursor {
        cursor = 0;
        review = 0;
        latest = 0;
    }
    let old = cursor;
    let mut scanned = 0;
    let mut indexed = 0;
    let mut types = HashMap::<String, i64>::new();
    // Forward progress is based on the monotonically assigned archive rowid.
    // A rotating overlap pass catches edits even if one hour spans many pages.
    // A burst of same-second messages cannot starve the forward pass.
    for revisit in [false, true] {
        if scanned >= batch || (revisit && (old == 0 || overlap == 0)) {
            break;
        }
        let filter = if revisit {
            "m.rowid>?1 AND m.rowid<=?2 AND m.chat_username IN (SELECT username FROM chats)
            AND m.create_time>=?3 ORDER BY m.rowid LIMIT ?4"
        } else {
            "m.rowid>?1 AND m.rowid<=?2 AND ?3>=0 ORDER BY m.rowid LIMIT ?4"
        };
        let mut stmt = source.prepare(&format!("{sql} WHERE {filter}"))?;
        let cutoff = latest.saturating_sub(overlap).max(0);
        while scanned < batch {
            let count = (batch - scanned).min(128);
            let (start, end) = if revisit {
                (review, old)
            } else {
                (cursor, top)
            };
            if start >= end {
                if revisit {
                    review = 0;
                }
                break;
            }
            // Drop the source read lock before updating the derived store.
            let chunks = stmt
                .query_map(params![start, end, cutoff, count], build)?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let tx = ai.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            for ch in &chunks {
                scanned += 1;
                latest = latest.max(ch.time.unwrap_or_default());
                if !overlays.contains_key(&ch.chat) && put(&tx, ch, dim, fts, &stamp)? {
                    indexed += 1;
                    *types
                        .entry(ch.kind.clone().unwrap_or_else(|| "unknown".into()))
                        .or_default() += 1;
                }
                if revisit {
                    review = ch.rowid;
                } else {
                    cursor = ch.rowid;
                }
            }
            let done =
                chunks.len() < count as usize || chunks.last().is_some_and(|c| c.rowid == end);
            if done && revisit {
                review = 0;
            }
            set_meta(&tx, cursor_key, cursor)?;
            set_meta(&tx, review_key, review)?;
            set_meta(&tx, time_key, latest)?;
            tx.commit()?;
            if done {
                break;
            }
        }
    }
    let tx = ai.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let finished = now();
    set_meta(&tx, "source_memory_db", files.source.display())?;
    set_meta(&tx, "vector_dim", dim)?;
    set_meta(&tx, "updated_at", &finished)?;
    set_meta(&tx, time_key, latest)?;
    set_meta(&tx, cursor_key, cursor)?;
    if files.local() {
        let now = Utc::now().timestamp();
        let cutoff = now - 30 * 86400;
        let extended = if source.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='workspace_retention')",
            [],
            |r| r.get::<_, bool>(0),
        )? {
            source.query_row(
                "SELECT json_group_object(chat,?1-days*86400) FROM workspace_retention",
                [now],
                |r| r.get::<_, String>(0),
            )?
        } else {
            "{}".into()
        };
        let expired = tx
            .prepare(
                "SELECT chunk_uid FROM ai_chunks WHERE start_time<?1 AND chunk_uid GLOB 'ws_*'
            AND NOT EXISTS(SELECT 1 FROM json_each(?2) WHERE key=ai_chunks.chat_username AND ai_chunks.start_time>=value)
            AND chat_username GLOB 'ws_*@chatroom' AND type_label='text' LIMIT 500",
            )?
            .query_map(params![cutoff,extended], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        remove_chunks(&tx, &expired, fts)?;
    }
    let chunks: i64 = tx.query_row("SELECT COUNT(*) FROM ai_chunks", [], |r| r.get(0))?;
    let total: i64 = tx.query_row("SELECT COUNT(*) FROM ai_indexed_messages", [], |r| r.get(0))?;
    let mut result = json!({"type_counts":types,"last_source_create_time":latest,"total_chunks":chunks,
        "total_indexed_messages":total,"elapsed_seconds":started.elapsed().as_millis() as f64/1000.});
    tx.execute("INSERT INTO ai_index_runs(started_at,finished_at,source_memory_db,scanned_messages,indexed_messages,skipped_messages,details_json)
        VALUES(?1,?2,?3,?4,?5,?6,?7)",params![stamp,finished,files.source.to_string_lossy(),scanned,indexed,scanned-indexed,result.to_string()])?;
    let pruned=tx.execute("DELETE FROM ai_index_runs WHERE id IN (SELECT id FROM ai_index_runs ORDER BY id DESC LIMIT -1 OFFSET 1000)",[])?;
    tx.commit()?;
    let fields = json!({"ok":true,"started_at":stamp,"finished_at":finished,"source_memory_db":files.source,"ai_db":files.ai,
        "scanned_messages":scanned,"indexed_messages":indexed,"skipped_messages":scanned-indexed,"pruned_index_runs":pruned});
    result
        .as_object_mut()
        .unwrap()
        .extend(fields.as_object().unwrap().clone());
    Ok(result)
}
