use super::*;

fn round(n: f64) -> f64 {
    (n * 1_000_000.).round() / 1_000_000.
}

struct Hit {
    id: String,
    score: f64,
    semantic: f64,
    keyword: f64,
    recency: f64,
}
fn fts_query(terms: &[String]) -> String {
    // Trigram FTS silently ignores terms shorter than three characters.
    // Prioritise the longer Chinese terms within the bounded query.
    let mut unique = std::collections::HashSet::new();
    terms
        .iter()
        .filter(|t| t.chars().count() >= 3 && unique.insert(t.as_str()))
        .take(16)
        .map(|t| format!("\"{t}\""))
        .collect::<Vec<_>>()
        .join(" OR ")
}
pub(super) fn find(
    files: &Files,
    q: &str,
    chat: &str,
    limit: usize,
    days: i64,
) -> rusqlite::Result<Value> {
    let merged = files.overlays()?;
    let chat = merged.get(chat).map_or(chat, String::as_str);
    let mut conn = read(&files.ai)?;
    let tx = conn.transaction()?;
    let hidden = json!(merged.keys().collect::<Vec<_>>()).to_string();
    let mut result = rank_filtered(
        &tx,
        q,
        chat,
        limit,
        days,
        RankScope {
            sender: "",
            hidden: &hidden,
            text_only: false,
        },
    )?;
    // A history switch or a late real-time match can precede asynchronous
    // vector cleanup. Never serve an unverified, withdrawn history passage.
    if let Some(items) = result["results"].as_array_mut() {
        let historical = |v: &Value| {
            text(v, "chunk_uid").starts_with("hs_") || text(v, "chunk_uid").starts_with("rc_")
        };
        if items.iter().any(historical) {
            let workspace = read(&files.workspace().source)?;
            let mut live = workspace.prepare(
                "SELECT EXISTS(SELECT 1 FROM messages WHERE message_uid=?1
                AND chat_username=?2 AND sender_display_name=?3 AND message_content=?4)",
            )?;
            items.retain(|v| {
                !historical(v)
                    || live
                        .query_row(
                            params![
                                text(v, "chunk_uid"),
                                text(v, "chat_username"),
                                text(v, "sender_hint"),
                                text(&v["source"], "content")
                            ],
                            |r| r.get::<_, bool>(0),
                        )
                        .unwrap_or(false)
            });
        }
    }
    Ok(result)
}

struct RankScope<'a> {
    sender: &'a str,
    hidden: &'a str,
    text_only: bool,
}

pub(crate) fn ranked(
    ai: &Connection,
    q: &str,
    chat: &str,
    limit: usize,
    days: i64,
    sender: &str,
) -> rusqlite::Result<Value> {
    rank_filtered(
        ai,
        q,
        chat,
        limit,
        days,
        RankScope {
            sender,
            hidden: "[]",
            text_only: false,
        },
    )
}

pub(crate) fn ranked_group_text(
    ai: &Connection,
    q: &str,
    chat: &str,
    limit: usize,
    days: i64,
) -> rusqlite::Result<Value> {
    rank_filtered(
        ai,
        q,
        chat,
        limit,
        days,
        RankScope {
            sender: "",
            hidden: "[]",
            text_only: true,
        },
    )
}

fn rank_filtered(
    ai: &Connection,
    q: &str,
    chat: &str,
    limit: usize,
    days: i64,
    scope: RankScope<'_>,
) -> rusqlite::Result<Value> {
    let RankScope {
        sender,
        hidden,
        text_only,
    } = scope;
    let q = q.trim();
    if q.is_empty() {
        return Ok(json!({"query":"","results":[]}));
    }
    let now = Utc::now().timestamp();
    let since = if days > 0 { now - days * 86400 } else { 0 };

    let terms = message::terms(q);
    let fts = fts_query(&terms);
    let has_fts = !fts.is_empty()
        && ai.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='ai_chunks_fts')",
            [],
            |r| r.get::<_, bool>(0),
        )?;
    let filter = match (chat.is_empty(), days > 0) {
        (false, true) => "c.chat_username=?1 AND c.end_time>=?2",
        (false, false) => "c.chat_username=?1 AND ?2=0",
        (true, true) => "?1='' AND c.end_time>=?2",
        (true, false) => "?1='' AND ?2=0",
    };
    // Select the author before limiting candidates. A busy group's more
    // active speakers must never displace the person being answered.
    let type_clause = if text_only {
        " AND c.type_label='text'"
    } else {
        ""
    };
    let filter = format!(
        "{filter} AND (?5='' OR (c.sender_hint=?5 AND c.type_label='text')){type_clause}
        AND (?6='[]' OR c.chat_username NOT IN (SELECT value FROM json_each(?6)))"
    );
    let by_fts = if has_fts {
        format!("SELECT c.chunk_uid,1.0 FROM ai_chunks_fts f JOIN ai_chunks c ON c.chunk_uid=f.chunk_uid
                    WHERE ai_chunks_fts MATCH ?3 AND {filter} ORDER BY c.end_time DESC LIMIT 1200")
    } else {
        "SELECT ?3,1.0 WHERE 0".into()
    };
    // Apply chat and time restrictions on every source, including the final
    // canonical rows, even when the legacy FTS index is stale.
    let sql=format!("WITH
        matched(id,boost) AS ({by_fts}),
        exact(id,boost) AS (SELECT c.chunk_uid,0.8 FROM ai_chunks c WHERE {filter} AND instr(lower(c.text),lower(?4))>0 ORDER BY c.end_time DESC LIMIT 600),
        recent(id,boost) AS (SELECT c.chunk_uid,0.05 FROM ai_chunks c WHERE {filter} ORDER BY c.end_time DESC LIMIT 400),
        candidates(id,boost) AS (SELECT id,MAX(boost) FROM (SELECT * FROM matched UNION ALL SELECT * FROM exact UNION ALL SELECT * FROM recent) GROUP BY id)
        SELECT c.chunk_uid,c.text,c.end_time,v.dim,v.vector,k.boost
        FROM candidates k JOIN ai_chunks c ON c.chunk_uid=k.id JOIN ai_vectors v ON v.chunk_uid=c.chunk_uid
        WHERE {filter} AND v.dim BETWEEN 64 AND 4096 AND length(v.vector)=4*v.dim");
    let mut stmt = ai.prepare(&sql)?;
    let mut rows = stmt.query(params![chat, since, fts, q, sender, hidden])?;
    let mut vectors = HashMap::new();
    let mut ranked = vec![];
    while let Some(row) = rows.next()? {
        let dim = row.get::<_, usize>(3)?;
        let query_vec = vectors
            .entry(dim)
            .or_insert_with(|| message::vector(&terms, dim).0);
        let Ok(bytes) = row.get_ref(4)?.as_blob() else {
            continue;
        };
        let semantic = query_vec
            .iter()
            .zip(bytes.as_chunks::<4>().0)
            .map(|(q, b)| *q * f64::from(f32::from_le_bytes(*b)))
            .sum::<f64>();
        if !semantic.is_finite() {
            continue;
        }
        let lower = row.get::<_, String>(1)?.to_lowercase();
        let n = terms.len().min(512);
        let keyword = terms
            .iter()
            .take(n)
            .filter(|t| lower.contains(t.as_str()))
            .count() as f64
            / n.max(1) as f64;
        let at = row
            .get::<_, Option<i64>>(2)?
            .filter(|t| *t > 0)
            .unwrap_or(now);
        let recency = 1. / (1. + now.saturating_sub(at).max(0) as f64 / 86400. / 30.);
        let score =
            round(0.68 * semantic + 0.22 * keyword + 0.10 * recency + 0.05 * row.get::<_, f64>(5)?);
        ranked.push(Hit {
            id: row.get(0)?,
            score,
            semantic,
            keyword,
            recency,
        });
    }
    ranked.sort_by(|a, b| b.score.total_cmp(&a.score));
    if !sender.is_empty() || text_only {
        // Never use indexed text as evidence. Re-read canonical messages by ID.
        let results = ranked
            .into_iter()
            .take(limit)
            .map(|h| json!({"chunk_uid":h.id,"semantic_score":round(h.semantic)}))
            .collect::<Vec<_>>();
        return Ok(json!({"results":results}));
    }
    let mut detail=ai.prepare("SELECT chat_username,chat_display_name,sender_hint,start_time,end_time,type_label,text,source_json
        FROM ai_chunks WHERE chunk_uid=?1")?;
    let mut results = Vec::new();
    for h in ranked.into_iter().take(limit) {
        results.push(detail.query_row([&h.id],|r|{
            let end=r.get::<_,Option<i64>>(4)?;
            let raw=r.get::<_,String>(7)?;
            let mut source=serde_json::from_str::<Value>(&raw).unwrap_or_else(|_|json!({}));
            let room=r.get::<_,String>(0)?;
            if !source.is_object() || source.get("chat_username").is_some_and(|s|s!=&room){source=json!({});}
            Ok(json!({"score":h.score,"semantic_score":round(h.semantic),"keyword_score":round(h.keyword),
                "recency_score":round(h.recency),"chunk_uid":h.id,"chat_username":room,
                "chat_display_name":r.get::<_,Option<String>>(1)?,"sender_hint":r.get::<_,Option<String>>(2)?,
                "start_time":r.get::<_,Option<i64>>(3)?,"end_time":end,"time_text":local(end),
                "type_label":r.get::<_,Option<String>>(5)?,"text":r.get::<_,String>(6)?,"source":source}))
        })?);
    }
    Ok(json!({"query":q,"results":results}))
}

fn recent(files: &Files, chat: &str, limit: i64) -> rusqlite::Result<Vec<Value>> {
    let files = if crate::maintenance::is_workspace(chat) {
        files.workspace()
    } else {
        files.clone()
    };
    if !files.source.is_file() {
        return Ok(vec![]);
    }
    let conn = read(&files.source)?;
    let speaker = if files.local() {
        "sender_display_name"
    } else {
        "NULL"
    };
    let mut stmt=conn.prepare(&format!("SELECT message_uid,chat_username,chat_display_name,type_label,create_time,
        substr(coalesce(NULLIF(message_content,''),compress_content,''),1,131072),substr(source,1,131072),{speaker}
        FROM messages WHERE chat_username=?1 ORDER BY create_time DESC,local_id DESC LIMIT ?2"))?;
    let rows = stmt.query_map(params![chat, limit], |r| {
        let kind = r.get::<_, Option<String>>(3)?;
        let time = r.get::<_, Option<i64>>(4)?;
        let (sender, text) = if let Some(sender) = r.get::<_, Option<String>>(7)? {
            (sender, r.get::<_, String>(5)?)
        } else {
            message::parse(
                &r.get::<_, String>(5)?,
                kind.as_deref().unwrap_or("unknown"),
                &r.get::<_, Option<String>>(6)?.unwrap_or_default(),
            )
        };
        Ok(
            json!({"message_uid":r.get::<_,String>(0)?,"chat_username":r.get::<_,String>(1)?,
           "chat_display_name":r.get::<_,Option<String>>(2)?,"type_label":kind,"sender_hint":sender,
           "create_time":time,"time_text":local(time),"text":text}),
        )
    })?;
    rows.collect()
}
fn line(v: &Value) -> String {
    let speaker = match text(v, "sender_hint") {
        "" => "me",
        s => s,
    };
    let content = match text(&v["source"], "content") {
        "" => text(v, "text"),
        s => s,
    };
    format!("- {} {speaker}: {content}", text(v, "time_text"))
}
pub(super) fn context(
    files: &Files,
    q: &str,
    chat: &str,
    recent_limit: i64,
    memory_limit: usize,
) -> rusqlite::Result<Value> {
    let merged = files.overlays()?;
    let chat = merged.get(chat).map_or(chat, String::as_str);
    let recent = recent(files, chat, recent_limit)?;
    let memories = if q.trim().is_empty() || !files.ai.is_file() {
        vec![]
    } else {
        find(files, q, chat, memory_limit, 0)?["results"]
            .as_array()
            .cloned()
            .unwrap_or_default()
    };
    let mut lines = vec!["# Recent messages".to_string()];
    lines.extend(recent.iter().rev().map(line));
    if !memories.is_empty() {
        lines.push("\n# Relevant long-term memories".to_string());
        lines.extend(memories.iter().map(line));
    }
    Ok(
        json!({"chat":chat,"query":q,"recent":recent,"memories":memories,"prompt_context":lines.join("\n")}),
    )
}
