//! Read-only long-term evidence for a single reply. Never return message
//! bodies, identifiers, provider settings or private nicknames in diagnostics.
use super::*;
use chrono::{DateTime, Utc};
use std::time::Instant;

static READERS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);
#[cfg(test)]
pub(super) fn fixture_context(
    ai: &Connection,
    archive: &Connection,
    chat: &str,
    body: &str,
    sender: &str,
    now: i64,
) -> String {
    let q = Query::new(
        &json!({"recall_chat_id":chat,"recall_sender":sender}),
        &json!({}),
        body,
        now,
    );
    retrieve(ai, archive, &q).unwrap().0
}
const DAY: i64 = 86_400;

struct Query {
    chat: String,
    sender: String,
    body: String,
    current: Vec<String>,
    now: i64,
    days: i64,
    image_window: i64,
    current_photo: Option<String>,
    photo_blocked: bool,
    paired: bool,
    half_life: f64,
    min_confidence: f64,
    min_score: u64,
    limit: usize,
    sources: HashSet<&'static str>,
}

impl Query {
    fn new(cfg: &Value, input: &Value, body: &str, now: i64) -> Self {
        let mut current = strs(&input["parts"]);
        current.push(sv(&input["text"]));
        let sources = [
            ("fact", "recall_facts"),
            ("event", "recall_events"),
            ("person", "recall_people"),
            ("group", "recall_group"),
            ("image", "recall_images"),
            ("dialogue", "recall_dialogue"),
        ]
        .into_iter()
        .filter_map(|(kind, key)| (cfg[key] != false).then_some(kind))
        .collect();
        let paired = input["image_context"].is_object();
        let claim = crate::photos::followup_claim(
            &sv(&input["chat"]),
            &sv(&input["sender"]),
            &input["image_context"],
        );
        let photo_blocked = claim.is_err()
            || (paired
                && (cfg["image_casual"] == false || input["sender"] != cfg["recall_sender"]));
        Self {
            paired,
            photo_blocked,
            current_photo: claim.ok().flatten(),
            chat: sv(&cfg["recall_chat_id"]),
            sender: sv(&cfg["recall_sender"]),
            body: clip(body, 256),
            current,
            now,
            sources,
            days: cfg["recall_days"].as_i64().unwrap_or(30).clamp(1, 365),
            image_window: cfg["image_followup_seconds"]
                .as_i64()
                .unwrap_or(600)
                .clamp(30, 3600),
            half_life: cfg["recall_half_life_days"]
                .as_u64()
                .unwrap_or(14)
                .clamp(1, 365) as f64,
            min_confidence: cfg["recall_min_confidence_pct"].as_u64().unwrap_or(65) as f64 / 100.,
            min_score: cfg["recall_min_score_pct"].as_u64().unwrap_or(25),
            limit: cfg["recall_limit"].as_u64().unwrap_or(6).clamp(1, 12) as usize,
        }
    }
    fn valid_time(&self, at: i64) -> bool {
        at > 0 && (self.now - self.days * DAY..=self.now).contains(&at)
    }
    fn valid(&self, m: &Msg) -> bool {
        m.sender == self.sender
            && self.valid_time(m.time)
            && !(m.time >= self.now - 300 && self.current.iter().any(|s| s.trim() == m.text.trim()))
    }
}

/// Only the prompt gets the evidence. A timeout or incomplete schema has no
/// impact on classification, @ priority, or delivery of an ordinary response.
pub(crate) async fn recall(cfg: &mut Value, input: &Value, d: &Value) -> Value {
    let start = Instant::now();
    cfg["memory_context"] = json!("");
    cfg["recall_ranked"] = json!(false);
    let enabled = cfg["recall_enabled"] != false;
    let report = |status: &str, reason: &str, items: Vec<Value>| {
        let level = match status {
            "hit" => "ok",
            "unavailable" => "error",
            _ => "skip",
        };
        crate::trace::emit(
            &sv(&input["chat"]),
            &sv(&input["sender"]),
            "recall",
            level,
            reason,
            start.elapsed().as_millis() as u64,
        );
        json!({
            "status":status,"enabled":enabled,"reason":reason,"count":items.len(),"items":items,
            "elapsed_ms":start.elapsed().as_millis()
        })
    };
    if !enabled {
        return report("skipped", "本群已关闭长期记忆召回", vec![]);
    }
    if d["decision"] == "ignore"
        || cfg["sender_allowed"] != true
        || cfg["sender_ambiguous"] != false
    {
        return report("skipped", "发言人未通过身份或接话范围核对", vec![]);
    }
    let Some(body) = crate::conversation::recall_query(cfg, input, d) else {
        return report("skipped", "简短问候无需历史记录", vec![]);
    };
    let q = Query::new(cfg, input, &body, Utc::now().timestamp());
    if q.chat.is_empty() || q.sender.is_empty() {
        return report("skipped", "尚未绑定唯一群组和发言人", vec![]);
    }
    if q.sources.is_empty() {
        return report("skipped", "本群未选择记忆来源", vec![]);
    }
    let Ok(permit) = READERS.try_acquire() else {
        return report("unavailable", "记忆检索繁忙，本轮继续接话", vec![]);
    };
    let worker = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        read(&crate::runtime(), &q)
    });
    match tokio::time::timeout(Duration::from_millis(450), worker).await {
        Ok(Ok(Ok((context, items)))) if !items.is_empty() => {
            cfg["memory_context"] = json!(context);
            cfg["recall_ranked"] = json!(true);
            report("hit", "已核对本群历史来源并按相关度排序", items)
        }
        Ok(Ok(Ok(_))) => report("empty", "没有符合身份、时效和相关度要求的历史证据", vec![]),
        Err(_) => report("unavailable", "记忆检索超时，本轮继续接话", vec![]),
        _ => report(
            "unavailable",
            "群消息或记忆索引暂时不可读，本轮继续接话",
            vec![],
        ),
    }
}

type ResultList = rusqlite::Result<(String, Vec<Value>)>;
fn read(root: &std::path::Path, q: &Query) -> ResultList {
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let mut ai = Connection::open_with_flags(root.join("ai-memory/ai_memory.sqlite"), flags)?;
    let mut store =
        Connection::open_with_flags(crate::maintenance::source_path(root, &q.chat), flags)?;
    for db in [&ai, &store] {
        db.busy_timeout(Duration::from_millis(80))?;
    }
    let a = ai.transaction()?;
    let s = store.transaction()?;
    retrieve(&a, &s, q)
}

struct Candidate {
    kind: &'static str,
    id: String,
    text: String,
    at: i64,
    confidence: Option<f64>,
    semantic: f64,
    reviewed: bool,
}

fn ids(raw: &str) -> Vec<String> {
    serde_json::from_str::<Vec<String>>(raw).unwrap_or_default()
}

// A short deictic question may have no terms in common with the model's
// description. Link it only to one recent, attributable source picture.
// Count originals, including pending analyses, before inspecting the cache.
fn image_followup(body: &str) -> bool {
    let text = body.trim();
    if crate::photos::visual_detail(text) {
        return true;
    }
    text.chars().count() <= 48
        && [
            "这是啥",
            "这是什么",
            "这是个啥",
            "这是个什么",
            "这是什么品种",
            "它是什么",
            "它是啥",
            "啥品种",
            "什么品种",
            "这只",
            "这个图",
            "这张图",
            "这张照片",
            "照片里",
            "图里",
            "图上",
            "图中",
            "图片里",
            "刚才那张",
            "刚刚那张",
            "刚才那只",
            "刚刚那只",
            "它吃什么",
            "它会咬",
            "这是什么牌子",
            "这张拍",
            "图里的",
            "这张里",
            "图上的",
            "刚发的图",
            "刚发的照片",
        ]
        .iter()
        .any(|cue| text.contains(cue))
}
fn nearby_photo(store: &Connection, q: &Query) -> rusqlite::Result<Option<String>> {
    if !crate::maintenance::is_workspace(&q.chat)
        || !q.sources.contains("image")
        || q.photo_blocked
        || !(q.paired || image_followup(&q.body))
    {
        return Ok(None);
    }
    // Only a currently paired message can disambiguate two nearby
    // photos. An unqualified follow-up still requires a unique candidate.
    let paired = q.current_photo.as_deref().filter(|_| q.paired);
    let id:Option<String>=store.query_row(
        "SELECT CASE WHEN COUNT(*)=1 THEN MAX(message_uid) END FROM messages
        WHERE chat_username=?1 AND sender_display_name=?2 AND type_label='image'
        AND source_message_db='wechat_capture' AND create_time BETWEEN ?3 AND ?4 AND (?5 IS NULL OR message_uid=?5)",
        params![q.chat, q.sender, q.now - q.image_window, q.now,paired],
        |r| r.get(0),
    )?;
    Ok(id.filter(|uid| q.current_photo.as_ref().is_none_or(|v| v == uid)))
}

fn retrieve(ai: &Connection, store: &Connection, q: &Query) -> ResultList {
    let Some(schema) = source(store) else {
        return Err(rusqlite::Error::InvalidQuery);
    };
    let workspace = if crate::maintenance::is_workspace(&q.chat) {
        " AND source_message_db IN ('workspace','wechat_capture')"
    } else if table_cols(store, &schema.table)
        .iter()
        .any(|s| s == "source_message_db")
    {
        " AND coalesce(source_message_db,'')<>'upload'"
    } else {
        ""
    };
    let mut stmt = store.prepare(&format!(
        "{} WHERE {}=?1 AND {}=?2 AND {}=?3 {workspace}",
        message_select(&schema),
        schema.chat,
        schema.uid,
        schema.kind
    ))?;
    let mut witness = |uid: &str, kind: &str| -> rusqlite::Result<Option<Msg>> {
        let m = stmt
            .query_row([q.chat.as_str(), uid, kind], message_row)
            .optional()?;
        Ok(m.filter(|m| q.valid(m)))
    };
    let mut pool = vec![];
    let mut blocked = HashSet::new();
    // An edit, deletion or disable must also suppress the old raw passage.
    // This remains true when only raw dialogue retrieval has been enabled.
    let mut last_review = 0;
    let mut reviews = ai.prepare(
        "SELECT before_json,coalesce(unixepoch(created_at),0) FROM ai_memory_review_events
        WHERE kind IN ('fact','person') AND action IN ('update','delete','disable')
        AND json_extract(before_json,'$.chat_username')=?1",
    )?;
    let mut rows = reviews.query([&q.chat])?;
    while let Some(r) = rows.next()? {
        let before: Value = serde_json::from_str(&r.get::<_, String>(0)?).unwrap_or_default();
        last_review = last_review.max(r.get::<_, i64>(1)?);
        blocked.extend(ids(&sv(&before["source_message_uids"])));
    }
    let mut seen = HashSet::new();
    let mut facts = ai.prepare(
        "SELECT fact_id,predicate,object,category,confidence,status,
        source_message_uids,reviewed_at IS NOT NULL FROM ai_facts
        WHERE chat_username=?1 AND subject=?2 AND last_seen_time BETWEEN ?3 AND ?4
        ORDER BY last_seen_time DESC,reviewed_at DESC,confidence DESC,fact_id LIMIT 300",
    )?;
    let mut rows = facts.query(params![q.chat, q.sender, q.now - q.days * DAY, q.now])?;
    while let Some(r) = rows.next()? {
        let predicate = r.get::<_, String>(1)?;
        let object = r.get::<_, String>(2)?;
        let cat = r.get::<_, String>(3)?;
        let confidence = r.get::<_, f64>(4)?;
        let sources = ids(&r.get::<_, String>(6)?);
        let manual = r.get::<_, bool>(7)?;
        let kind = if matches!(cat.as_str(), "plan" | "event") {
            "event"
        } else {
            "fact"
        };
        let mut at = 0;
        for id in sources.iter().rev() {
            if let Some(m) = witness(id, "text")? {
                at = at.max(m.time);
            }
        }
        if at == 0 {
            continue;
        }
        // Keep only the latest version of a single-valued claim. Historical
        // events, plans and multiple interests can legitimately coexist.
        let singleton = [
            "生日",
            "居住地",
            "住址",
            "职业",
            "昵称",
            "所在地",
            "口味",
            "最喜欢",
            "常住",
            "工作单位",
            "改为",
        ]
        .iter()
        .any(|s| predicate.contains(s));
        let stale = singleton && !seen.insert(predicate.clone());
        if r.get::<_, String>(5)? != "active" || stale || confidence < q.min_confidence {
            blocked.extend(sources);
            continue;
        }
        if !q.sources.contains(kind) || (!manual && sources.iter().any(|id| blocked.contains(id))) {
            continue;
        }
        pool.push(Candidate {
            kind,
            id: r.get(0)?,
            text: format!("{predicate} {object}"),
            at,
            confidence: Some(confidence),
            semantic: 0.,
            reviewed: manual,
        });
    }
    if q.sources.contains("person") {
        let mut stmt = ai.prepare(
            "SELECT profile_id,traits_json,preferences_json,confidence,
            source_message_uids,evidence_json,reviewed_at IS NOT NULL
            FROM ai_people_profiles WHERE chat_username=?1 AND person_key=?2 AND status='active'
            AND confidence>=?3 LIMIT 2",
        )?;
        let mut rows = stmt.query(params![q.chat, q.sender, q.min_confidence])?;
        if let Some(r) = rows.next()? {
            let mut sources = ids(&r.get::<_, String>(4)?);
            if sources.is_empty() {
                // v0.14 stored quotes instead of source IDs. Require a verbatim,
                // same-author match before using an older profile.
                let quotes = ids(&r.get::<_, String>(5)?);
                if !quotes.is_empty() {
                    let recent = load_messages(store, &q.chat, 256)
                        .map_err(|_| rusqlite::Error::InvalidQuery)?;
                    sources = recent
                        .into_iter()
                        .filter(|m| {
                            q.valid(m)
                                && quotes.iter().any(|s| {
                                    s == &m.uid || (s.chars().count() >= 3 && m.text.contains(s))
                                })
                        })
                        .map(|m| m.uid)
                        .collect();
                }
            }
            let manual = r.get::<_, bool>(6)?;
            let mut at = 0;
            for id in &sources {
                if let Some(m) = witness(id, "text")? {
                    at = at.max(m.time);
                }
            }
            let text = [kv(&r.get::<_, String>(1)?), kv(&r.get::<_, String>(2)?)]
                .into_iter()
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join("；");
            let profile = Candidate {
                kind: "person",
                id: r.get(0)?,
                text,
                at,
                confidence: Some(r.get(3)?),
                semantic: 0.,
                reviewed: manual,
            };
            if at > 0
                && !profile.text.is_empty()
                && (manual || !sources.iter().any(|id| blocked.contains(id)))
                && rows.next()?.is_none()
            {
                pool.push(profile);
            }
        }
    }
    if q.sources.contains("group") && group_recall(&q.body) {
        let mut stmt = ai.prepare(
            "SELECT summary,end_time,reviewed_at IS NOT NULL,coalesce(start_time,0) FROM ai_group_summaries
            WHERE chat_username=?1 AND status='active' AND message_count>0
            AND end_time BETWEEN ?2 AND ?3",
        )?;
        let mut rows = stmt.query(params![q.chat, q.now - q.days * DAY, q.now])?;
        if let Some(r) = rows.next()? {
            let at = r.get::<_, i64>(1)?;
            let manual = r.get::<_, bool>(2)?;
            let found = store.query_row(
                &format!(
                    "SELECT EXISTS(SELECT 1 FROM {} WHERE {}=?1
                AND {}=?2 {workspace})",
                    schema.table, schema.chat, schema.t
                ),
                params![q.chat, at],
                |r| r.get::<_, bool>(0),
            )?;
            // A low-confidence personal claim should not disable every
            // future group summary. Discard only pre-correction windows.
            if found && (manual || last_review == 0 || r.get::<_, i64>(3)? > last_review) {
                pool.push(Candidate {
                    kind: "group",
                    id: format!("{}-{at}", q.chat),
                    text: r.get(0)?,
                    at,
                    confidence: None,
                    semantic: 0.,
                    reviewed: manual,
                });
            }
        }
    }
    if q.sources.contains("image") {
        let mut stmt = ai.prepare(
            "SELECT message_uid,summary FROM image_understanding_cache
            WHERE chat_username=?1 AND message_uid<>'' ORDER BY updated_at DESC LIMIT 200",
        )?;
        let mut rows = stmt.query([&q.chat])?;
        let mut visited = HashSet::new();
        while let Some(r) = rows.next()? {
            let id = r.get::<_, String>(0)?;
            let text = r.get::<_, String>(1)?;
            if crate::photos::stale_summary(&text) || !visited.insert(id.clone()) {
                continue;
            }
            if let Some(m) = witness(&id, "image")? {
                pool.push(Candidate {
                    kind: "image",
                    id,
                    text,
                    at: m.time,
                    confidence: None,
                    semantic: 0.,
                    reviewed: false,
                });
            }
        }
    }
    if q.sources.contains("dialogue") {
        let hits = crate::indexer::recall_dialogue(ai, &q.body, &q.chat, 48, q.days, &q.sender)?;
        for hit in arr(&hits["results"]) {
            let id = sv(&hit["chunk_uid"]);
            if blocked.contains(&id) {
                continue;
            }
            if let Some(m) = witness(&id, "text")? {
                pool.push(Candidate {
                    kind: "dialogue",
                    id,
                    text: m.text,
                    at: m.time,
                    confidence: None,
                    semantic: hit["semantic_score"].as_f64().unwrap_or(0.).clamp(0., 1.),
                    reviewed: false,
                });
            }
        }
    }
    let nearby = nearby_photo(store, q)?;
    Ok(rank_with_photo(q, pool, nearby.as_deref()))
}

fn canonical(text: &str) -> String {
    let mut result = text.to_lowercase();
    for (from, to) in [
        ("喜爱", "喜欢"),
        ("偏好", "喜欢"),
        ("爱喝", "喜欢喝"),
        ("爱吃", "喜欢吃"),
        ("打算", "计划"),
        ("出游", "旅行"),
        ("旅游", "旅行"),
        ("照相", "照片"),
        ("图片", "照片"),
        ("居住地", "住在"),
        ("住址", "住在"),
        ("工作单位", "公司"),
        ("上班", "工作"),
    ] {
        result = result.replace(from, to);
    }
    result
}
fn keywords(body: &str) -> Vec<String> {
    let mut text = canonical(body);
    for phrase in [
        "还记得",
        "记不记得",
        "记得",
        "你知道",
        "帮我",
        "我之前",
        "我上次",
        "我说过",
        "群里",
        "之前",
        "上次",
        "刚才",
        "今天",
        "明天",
        "我的",
        "我们",
        "可以",
        "一下",
        "那个",
        "有没有",
        "是不是",
        "什么",
        "怎么",
        "时候",
        "哪里",
        "为什么",
        "多少",
        "怎么样",
        "这个",
        "说过",
        "吗",
    ] {
        text = text.replace(phrase, " ");
    }
    terms(&text)
        .into_iter()
        .filter(|s| s.chars().count() > 1)
        .collect()
}

fn rank_with_photo(q: &Query, pool: Vec<Candidate>, nearby: Option<&str>) -> (String, Vec<Value>) {
    let keys = keywords(&q.body);
    let general = explicit_recall(&q.body) && !group_recall(&q.body) && keys.is_empty();
    let picture_request = [
        "上次的图",
        "之前的图",
        "我发的图",
        "我传的图",
        "那张图",
        "我之前发的图",
        "上次发的图",
        "那张照片",
        "我发的照片",
        "之前的照片",
        "上次的照片",
    ]
    .iter()
    .any(|t| q.body.contains(t))
        || (explicit_recall(&q.body)
            && ["图片", "照片", "截图"].iter().any(|s| q.body.contains(s)));
    let mut ranked = vec![];
    for item in pool {
        if item.kind == "image"
            && (q.paired || (image_followup(&q.body) && !picture_request))
            && Some(item.id.as_str()) != nearby
        {
            continue;
        }
        let text = canonical(&item.text);
        let matched = keys.iter().filter(|s| text.contains(*s)).count();
        let (relevance, reason) = if item.kind == "image" && Some(item.id.as_str()) == nearby {
            (0.96, "已核实同群同一发言者在关联时间内的图片")
        } else if item.kind == "group" && group_recall(&q.body) {
            (0.95, "明确回顾本群，已核对消息时间")
        } else if matched > 0 {
            let coverage = (matched as f64 / keys.len() as f64).sqrt();
            let reason = if item.reviewed {
                "同群复核记录，话题匹配"
            } else if item.kind == "dialogue" {
                "同群同人原话，关键词与向量检索"
            } else if item.kind == "image" {
                "同群同人图片摘要，话题匹配"
            } else {
                "同群同人证据，话题匹配"
            };
            (
                (0.45
                    + 0.35 * coverage
                    + 0.10 * item.semantic
                    + if item.reviewed { 0.1 } else { 0. })
                .min(1.),
                reason,
            )
        } else if item.kind == "image" && picture_request {
            (0.55, "明确回顾同一成员的历史图片")
        } else if general && matches!(item.kind, "person" | "fact" | "event") {
            (0.55, "本人明确回顾历史，已核对来源")
        } else {
            continue;
        };
        let age_days = (q.now - item.at) as f64 / DAY as f64;
        let decay = 0.50 + 0.50 * 2.0_f64.powf(-age_days / q.half_life);
        let confidence = item.confidence.unwrap_or(1.).clamp(0., 1.);
        let score = (100. * relevance * confidence * decay).round() as u64;
        if score >= q.min_score {
            ranked.push((score, item, reason));
        }
    }
    ranked.sort_by(|(x, a, _), (y, b, _)| y.cmp(x).then(b.at.cmp(&a.at)).then(a.id.cmp(&b.id)));
    let mut context = String::new();
    let mut items = vec![];
    let mut seen = HashSet::new();
    let mut remaining = 1300;
    for (score, item, reason) in ranked {
        if items.len() >= q.limit || remaining < 60 {
            break;
        }
        let kind = match item.kind {
            "fact" => "本人事实",
            "event" => "本人事件或计划",
            "person" => "本人画像",
            "dialogue" => "本人原话",
            "image" => "本人图片摘要",
            "group" => "群聊摘要",
            _ => continue,
        };
        let text = item.text.split_whitespace().collect::<Vec<_>>().join(" ");
        let normalized = canonical(&text)
            .chars()
            .filter(|c| c.is_alphanumeric())
            .collect::<String>();
        if normalized.is_empty() || !seen.insert(normalized) {
            continue;
        }
        let Some(date) = DateTime::<Utc>::from_timestamp(item.at + 8 * 3600, 0) else {
            continue;
        };
        let line = format!(
            "【{kind} {}】{}\n",
            date.format("%Y-%m-%d %H:%M"),
            clip(&text, (remaining - 32).min(190))
        );
        remaining -= line.chars().count();
        context.push_str(&line);
        items.push(json!({
            "kind":item.kind,"score_pct":score,"age_days":(q.now-item.at)/DAY,
            "confidence_pct":item.confidence.map(|c|(100.*c).round() as u64),
            "source_id":&stable_id(&[&q.chat,item.kind,&item.id])[..16],"reason":reason
        }));
    }
    (context, items)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn setup() -> (tempfile::TempDir, Connection, Connection, Query) {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("ai-memory")).unwrap();
        let ai = Connection::open(root.path().join("ai-memory/ai_memory.sqlite")).unwrap();
        ensure_schema(&ai).unwrap();
        let chat = crate::maintenance::workspace_id("值班群");
        let source = Connection::open(crate::maintenance::source_path(root.path(), &chat)).unwrap();
        source.execute_batch("CREATE TABLE messages(message_uid TEXT PRIMARY KEY,chat_username TEXT,
            sender_display_name TEXT,create_time INTEGER,message_content TEXT,type_label TEXT,source_message_db TEXT)").unwrap();
        let q = Query::new(
            &json!({"recall_chat_id":chat,"recall_sender":"张三"}),
            &json!({}),
            "还记得我上次的咖啡吗",
            Utc::now().timestamp(),
        );
        (root, ai, source, q)
    }
    fn message(store: &Connection, q: &Query, id: &str, kind: &str, text: &str, seconds: i64) {
        store
            .execute(
                "INSERT INTO messages VALUES(?1,?2,?3,?4,?5,?6,'workspace')",
                params![id, q.chat, q.sender, q.now - seconds, text, kind],
            )
            .unwrap();
    }
    fn index(ai: &Connection, source: &Connection, q: &Query, id: &str, seconds: i64) {
        message(source, q, id, "text", "咖啡喝无糖的", seconds);
        ai.execute("INSERT INTO ai_chunks(chunk_uid,chat_username,sender_hint,end_time,type_label,text,source_json,content_sha256,indexed_at)
            VALUES(?1,?2,?3,?4,'text','过期内容绝不能直接使用','{}','','')",params![id,q.chat,q.sender,q.now-seconds]).unwrap();
        ai.execute(
            "INSERT INTO ai_vectors VALUES (?1,64,1,zeroblob(256))",
            [id],
        )
        .unwrap();
    }
    #[test]
    fn short_followup_requires_one_verified_photo_in_the_configured_window() {
        let (_tmp, ai, source, mut q) = setup();
        q.body = "这是什么动物".into();
        q.sources.retain(|k| *k == "image");
        message(&source, &q, "first", "image", "[图片]", 60);
        ai.execute("INSERT INTO image_understanding_cache(cache_key,message_uid,chat_username,summary,created_at,updated_at)
             VALUES('first','first',?1,'户外有一只大狗','','')",[&q.chat]).unwrap();
        assert!(retrieve(&ai, &source, &q).unwrap().1.is_empty());
        source
            .execute("UPDATE messages SET source_message_db='wechat_capture'", [])
            .unwrap();
        assert!(retrieve(&ai, &source, &q).unwrap().0.contains("大狗"));
        q.body = "她穿的什么颜色？".into();
        ai.execute(
            "UPDATE image_understanding_cache SET summary='一名穿黄上衣的女性' ",
            [],
        )
        .unwrap();
        assert!(retrieve(&ai, &source, &q).unwrap().0.contains("黄上衣"));
        ai.execute(
            "UPDATE image_understanding_cache SET summary='户外有一只大狗'",
            [],
        )
        .unwrap();
        q.image_window = 59;
        assert!(retrieve(&ai, &source, &q).unwrap().1.is_empty());
        q.image_window = 120;
        q.body = "下班吃什么".into();
        assert!(retrieve(&ai, &source, &q).unwrap().1.is_empty());
        q.body = "它是啥品种".into();
        message(&source, &q, "second", "image", "[图片]", 30);
        source
            .execute(
                "UPDATE messages SET source_message_db='wechat_capture' WHERE message_uid='second'",
                [],
            )
            .unwrap();
        assert!(retrieve(&ai, &source, &q).unwrap().1.is_empty());
        source
            .execute(
                "UPDATE messages SET sender_display_name='其他成员' WHERE message_uid='second'",
                [],
            )
            .unwrap();
        assert!(retrieve(&ai, &source, &q).unwrap().0.contains("大狗"));
        q.sender = "其他成员".into();
        assert!(retrieve(&ai, &source, &q).unwrap().1.is_empty());
    }
    #[test]
    fn photo_claim_does_not_fall_back_or_echo_a_different_image() {
        let (_tmp, ai, source, mut q) = setup();
        q.sources.retain(|k| *k == "image");
        q.body = "刚才那只是什么".into();
        for (id, ts, desc) in [("first", 410, "第一张猫"), ("second", 300, "第二张狗")] {
            message(&source, &q, id, "image", "[图片]", ts);
            ai.execute("INSERT INTO image_understanding_cache(cache_key,message_uid,chat_username,summary,created_at,updated_at)
                 VALUES(?1,?1,?2,?3,'','')",params![id,q.chat,desc]).unwrap();
        }
        source
            .execute("UPDATE messages SET source_message_db='wechat_capture'", [])
            .unwrap();
        assert!(retrieve(&ai, &source, &q).unwrap().1.is_empty());
        q.current_photo = Some("second".into());
        q.paired = true;
        let answer = retrieve(&ai, &source, &q).unwrap().0;
        assert!(answer.contains("第二张狗") && !answer.contains("第一张猫"));
        q.image_window = 180;
        assert!(retrieve(&ai, &source, &q).unwrap().1.is_empty());
        q.image_window = 600;
        q.photo_blocked = true;
        assert!(retrieve(&ai, &source, &q).unwrap().1.is_empty());
        q.photo_blocked = false;
        q.sender = "别人".into();
        assert!(retrieve(&ai, &source, &q).unwrap().1.is_empty());
    }

    #[test]
    fn recall_rechecks_speaker_chat_current_message_and_captured_photos() {
        let (root, ai, source, mut q) = setup();
        for id in ["p", "foreign", "other", "manual", "stale"] {
            message(&source, &q, id, "image", "[图片]", 60);
            ai.execute("INSERT INTO image_understanding_cache(cache_key,message_uid,chat_username,summary,created_at,updated_at)
                VALUES(?1,?1,?2,?3,'','')",params![id,q.chat,format!("咖啡照片{id}")]).unwrap();
        }
        source
            .execute_batch(
                "UPDATE messages SET sender_display_name='李四' WHERE message_uid='other';
            UPDATE messages SET chat_username='别的群' WHERE message_uid='foreign';
            UPDATE messages SET source_message_db='upload' WHERE message_uid='manual';
            UPDATE messages SET source_message_db='wechat_capture' WHERE message_uid='p';
            UPDATE messages SET create_time=1 WHERE message_uid='stale'",
            )
            .unwrap();
        for id in ["m", "copy", "wrong", "cross", "current"] {
            index(&ai, &source, &q, id, 60);
        }
        source
            .execute_batch(
                "UPDATE messages SET sender_display_name='李四' WHERE message_uid='wrong';
            UPDATE messages SET chat_username='别的群' WHERE message_uid='cross';
            UPDATE messages SET message_content='刚才说的咖啡' WHERE message_uid='current'",
            )
            .unwrap();
        q.current = vec!["刚才说的咖啡".into()];
        let (context, items) = read(root.path(), &q).unwrap();
        assert_eq!(items.len(), 2, "{context}");
        assert!(context.contains("咖啡喝无糖的") && context.contains("咖啡照片p"));
        assert!(!context.contains("过期内容") && !context.contains("刚才"));
        assert!(!json!(items).to_string().contains("咖啡"));
        q.sources.remove("image");
        let (context, items) = read(root.path(), &q).unwrap();
        assert!(!context.contains("照片") && items.len() == 1);
        q.sources.remove("dialogue");
        assert!(read(root.path(), &q).unwrap().0.is_empty());
    }
    #[test]
    fn recall_respects_corrections_tombstones_confidence_and_expiry() {
        let (root, mut ai, source, mut q) = setup();
        index(&ai, &source, &q, "m", 600);
        let messages = load_messages(&source, &q.chat, 10).unwrap();
        let data = json!({"facts":[{"subject":"张三","predicate":"咖啡口味","object":"无糖","category":"preference","confidence":0.85,"source_message_uids":["m"]}]});
        let save =
            |ai: &mut Connection| persist(ai, &q.chat, "值班群", &data, &messages, "now").unwrap();
        save(&mut ai);
        q.min_confidence = 0.90;
        assert!(read(root.path(), &q).unwrap().0.is_empty());
        q.min_confidence = 0.65;
        let id = stable_id(&[&q.chat, "张三", "咖啡口味", "无糖"]);
        let review = |ai: &mut Connection, action: &str| {
            mutate_at(
                ai,
                &json!({"kind":"fact","item_id":id,"action":action,"fields":{"object":"微糖"}}),
                &q.chat,
            )
            .unwrap()
        };
        review(&mut ai, "update");
        save(&mut ai);
        let (text, items) = read(root.path(), &q).unwrap();
        assert_eq!(items.len(), 1);
        assert!(text.contains("微糖") && !text.contains("无糖"));
        review(&mut ai, "disable");
        assert!(read(root.path(), &q).unwrap().0.is_empty());
        review(&mut ai, "activate");
        assert!(read(root.path(), &q).unwrap().0.contains("微糖"));
        review(&mut ai, "delete");
        save(&mut ai);
        assert!(read(root.path(), &q).unwrap().0.is_empty());
    }
    #[test]
    fn recall_decay_conflict_limit_and_topic_scope() {
        let (_root, mut ai, source, mut q) = setup();
        message(&source, &q, "1", "text", "咖啡现在喝加冰的", DAY);
        message(&source, &q, "2", "text", "咖啡喝热的", 5 * DAY);
        message(&source, &q, "3", "text", "想去山里喝咖啡", 8 * DAY);
        let data = json!({"facts":[
            {"subject":"张三","predicate":"咖啡口味","object":"加冰","confidence":0.8,"source_message_uids":["1"]},
            {"subject":"张三","predicate":"咖啡口味","object":"热","confidence":0.99,"source_message_uids":["2"]},
            {"subject":"张三","predicate":"计划","object":"去山里喝咖啡","category":"plan","confidence":0.8,"source_message_uids":["3"]}]});
        persist(
            &mut ai,
            &q.chat,
            "值班群",
            &data,
            &load_messages(&source, &q.chat, 10).unwrap(),
            "now",
        )
        .unwrap();
        let (context, items) = retrieve(&ai, &source, &q).unwrap();
        assert!(!context.contains("热") && context.contains("加冰"));
        assert_eq!(items.len(), 2);
        assert!(items[0]["score_pct"].as_u64() > items[1]["score_pct"].as_u64());
        q.half_life = 1.;
        q.limit = 1;
        let (_, short) = retrieve(&ai, &source, &q).unwrap();
        assert_eq!(short.len(), 1);
        assert!(items[0]["score_pct"].as_u64() > short[0]["score_pct"].as_u64());
        q.min_score = 99;
        assert!(retrieve(&ai, &source, &q).unwrap().0.is_empty());
        q.min_score = 0;
        q.limit = 6;
        q.days = 3;
        assert_eq!(retrieve(&ai, &source, &q).unwrap().1.len(), 1);
        q.body = "去哪个城市旅游".into();
        assert!(retrieve(&ai, &source, &q).unwrap().0.is_empty());
    }
    #[tokio::test]
    async fn recall_is_optional_and_never_changes_mention_priority() {
        let mut cfg = json!({"sender_allowed":true,"sender_ambiguous":false,"recall_enabled":false,"memory_context":"不能复用"});
        let d = json!({"self_mention":true,"decision":"reply"});
        let input = json!({"sender":"张三","text":"@小风 在吗","self_mention":"小风"});
        for (key, value) in [
            ("recall_enabled", false),
            ("recall_enabled", true),
            ("sender_ambiguous", true),
        ] {
            cfg[key] = json!(value);
            let report = recall(&mut cfg, &input, &d).await;
            assert_eq!(report["status"], "skipped");
            assert_eq!(cfg["memory_context"], "");
            assert_eq!(d["decision"], "reply");
        }
        for policy in [
            json!({"recall_days":0}),
            json!({"recall_limit":13}),
            json!({"recall_images":1}),
            json!({"recall_min_score_pct":101}),
            json!({"recall_min_confidence_pct":-1}),
            json!({"recall_half_life_days":366}),
        ] {
            assert!(crate::store::validate_policy(&policy).is_err());
        }
    }
}
