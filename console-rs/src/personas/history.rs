//! Compatible with both previous memory databases. Keep all lookups scoped by
//! the chat username, including when the same sender appears in several rooms.
use super::*;
use regex::Regex;
use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use std::sync::LazyLock;

fn source(file: &str) -> Option<Connection> {
    let conn = Connection::open_with_flags(
        crate::runtime().join(file),
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .ok()?;
    conn.busy_timeout(Duration::from_secs(3)).ok()?;
    Some(conn)
}
fn memory(chat: &str) -> Option<Connection> {
    source(crate::maintenance::source_name(chat))
}
fn ai() -> Option<Connection> {
    source("ai-memory/ai_memory.sqlite")
}

pub(super) fn chat_name(chat: &str) -> String {
    memory(chat)
        .and_then(|c| {
            c.query_row(
                "SELECT display_name FROM chats WHERE username=?1",
                [chat],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .ok()
            .flatten()
        })
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| chat.into())
}

fn level(n: i64) -> &'static str {
    match n {
        20000.. => "水王",
        10000.. => "超神",
        5000.. => "SSS",
        2000.. => "SS",
        500.. => "S",
        100.. => "A",
        60.. => "B",
        30.. => "C",
        _ => "D",
    }
}

#[derive(Default)]
struct Activity {
    total: i64,
    text: i64,
    latest: i64,
    source: &'static str,
}

// Aggregate in SQLite instead of copying the whole conversation to the API.
// Legacy ingestion never wrote a sender column to messages: group messages
// begin with "member:\n" and own messages have no member prefix.
const COUNT_MESSAGES:&str="
WITH m AS (
 SELECT COALESCE(NULLIF(message_content,''),compress_content,'') AS content, type_label,create_time
 FROM messages WHERE chat_username=?1
), p AS (
 SELECT trim(substr(content,1,instr(content,':')-1)) AS sender,
        substr(content,instr(content,':')+1,8) AS prefix, type_label,create_time
 FROM m WHERE instr(content,':') BETWEEN 2 AND 201
)
SELECT sender,count(*), sum(CASE WHEN type_label='text' THEN 1 ELSE 0 END), max(create_time) FROM p
WHERE sender<>'' AND sender NOT GLOB '*[^A-Za-z0-9_@.-]*'
  AND (substr(prefix,1,1)=char(10) OR substr(prefix,1,2)=char(13)||char(10)
       OR prefix GLOB '<msg*' OR prefix GLOB '<[?]xml*' OR prefix GLOB '<sysmsg*' OR prefix GLOB '<voipmsg*')
GROUP BY sender";
const COUNT_CHUNKS: &str = "
SELECT sender_hint,count(*),sum(CASE WHEN type_label='text' THEN 1 ELSE 0 END),max(end_time)
FROM ai_chunks WHERE chat_username=?1 AND sender_hint<>'' GROUP BY sender_hint";

fn activity(
    db: &Connection,
    chat: &str,
    chunks: bool,
) -> rusqlite::Result<HashMap<String, Activity>> {
    let mut query = db.prepare(if chunks { COUNT_CHUNKS } else if crate::maintenance::is_workspace(chat) {
        "SELECT sender_display_name,COUNT(*),SUM(type_label='text'),MAX(create_time)
        FROM messages WHERE chat_username=?1 AND source_message_db='workspace' AND sender_display_name<>'' GROUP BY sender_display_name"
    } else { COUNT_MESSAGES })?;
    let out = query
        .query_map([chat], |r| {
            Ok((
                r.get(0)?,
                Activity {
                    total: r.get(1)?,
                    text: r.get(2)?,
                    latest: r.get::<_, Option<i64>>(3)?.unwrap_or(0),
                    source: if chunks {
                        "ai_chunks"
                    } else {
                        "memory_messages"
                    },
                },
            ))
        })?
        .collect();
    out
}
pub(super) fn candidates(chat: &str, min: i64) -> Vec<Value> {
    let mut people = memory(chat)
        .and_then(|db| activity(&db, chat, false).ok())
        .unwrap_or_default();
    if people.is_empty() {
        people = ai()
            .and_then(|db| activity(&db, chat, true).ok())
            .unwrap_or_default();
    }
    let names = crate::lab::member_names(chat);
    let conf = cfg().unwrap_or_default();
    let agent = &conf["agent"];
    let exclude: HashSet<_> = agent["aliases"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .chain([
            agent["name"].as_str().unwrap_or_default(),
            "me",
            "我",
            "自己",
        ])
        .map(|s| s.trim().to_lowercase())
        .collect();
    let mut people: Vec<_> = people
        .into_iter()
        .filter_map(|(key, item)| {
            let name = names.get(&key).cloned().unwrap_or_else(|| key.clone());
            if key.trim().is_empty()
                || exclude.contains(&key.to_lowercase())
                || exclude.contains(&name.to_lowercase())
            {
                return None;
            }
            Some((key, name, item))
        })
        .collect();
    people.sort_by(|a, b| {
        b.2.total
            .cmp(&a.2.total)
            .then_with(|| b.2.latest.cmp(&a.2.latest))
            .then_with(|| a.0.cmp(&b.0))
    });
    people.into_iter().take(10).enumerate().map(|(i,(key,name,a))|{
        json!({"chat_username":chat,"person_key":key,"display_name":name,"rank":i+1,"avatar_url":"",
            "level":level(a.total),"message_count":a.total,"text_message_count":a.text,"latest_time":a.latest,
            "sample_threshold":min,"sample_status":if a.text>=min{"ok"}else{"insufficient"},"source":a.source})
    }).collect()
}

fn clean_message(raw: &str) -> String {
    static NOISE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)^引用\s+[^:：]{1,30}[:：]\s*|https?://\S+").unwrap());
    let body = NOISE.replace_all(raw, "");
    let text = body.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.starts_with('<')
        || matches!(
            text.as_str(),
            "[图片]" | "[视频]" | "[表情]" | "[语音]" | "[文件]"
        )
        || text.contains("当前微信版本不支持展示该内容")
    {
        return String::new();
    }
    cut(&text, 500)
}

fn history(
    db: &Connection,
    chat: &str,
    person: &str,
    limit: i64,
    chunks: bool,
) -> rusqlite::Result<Vec<(String, i64)>> {
    let workspace = crate::maintenance::is_workspace(chat);
    let mut q = db.prepare(if chunks{
        "SELECT text,coalesce(end_time,start_time,0) FROM ai_chunks WHERE chat_username=?1 AND sender_hint=?2 AND type_label IN ('text','link_or_file') ORDER BY end_time DESC LIMIT ?3"
    }else if workspace {
        "SELECT message_content,create_time FROM messages WHERE chat_username=?1 AND sender_display_name=?2
         AND source_message_db='workspace' AND type_label='text' ORDER BY create_time DESC,local_id DESC LIMIT ?3"
    }else{
        "SELECT coalesce(nullif(message_content,''),compress_content,''),coalesce(create_time,0) FROM messages
        WHERE chat_username=?1 AND type_label='text' AND instr(coalesce(nullif(message_content,''),compress_content,''),?2||':')=1
        ORDER BY create_time DESC,local_id DESC LIMIT ?3"
    })?;
    let mut texts = Vec::new();
    let mut rows = q.query(params![chat, person, limit.clamp(1, 30000)])?;
    while let Some(row) = rows.next()? {
        let raw = row.get::<_, String>(0)?;
        let body = if chunks {
            raw.split_once("\ncontent:")
                .map_or(raw.as_str(), |(_, s)| s)
        } else if workspace {
            raw.as_str()
        } else {
            let (who, body) = crate::lab::split_group_sender(&raw);
            if who != person {
                continue;
            }
            body
        };
        let text = clean_message(body);
        if !text.is_empty() {
            texts.push((text, row.get(1)?))
        }
    }
    texts.reverse();
    Ok(texts)
}
pub(super) fn person_texts(chat: &str, person: &str, limit: i64) -> Vec<(String, i64)> {
    let raw = memory(chat)
        .and_then(|db| history(&db, chat, person, limit, false).ok())
        .unwrap_or_default();
    if raw.is_empty() {
        ai().and_then(|db| history(&db, chat, person, limit, true).ok())
            .unwrap_or_default()
    } else {
        raw
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn old_ingest_body_produces_scoped_candidates_and_evidence() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE messages(chat_username TEXT,local_id INTEGER PRIMARY KEY,create_time INTEGER,type_label TEXT,message_content TEXT,compress_content TEXT);
        INSERT INTO messages VALUES
        ('g',1,10,'text','wxid_1:'||char(10)||'一句话 https://example.invalid',null),
        ('g',2,20,'text',null,'wxid_1:'||char(10)||'第二句'),
        ('g',3,21,'image','wxid_1:<msg/>',null),
        ('g',4,22,'text','我自己发的话',null),
        ('g',5,23,'text','wxid_11:'||char(10)||'别人的话',null),
        ('h',6,30,'text','wxid_1:'||char(10)||'另一个群',null);").unwrap();
        let counts = activity(&db, "g", false).unwrap();
        assert_eq!(counts.len(), 2);
        assert_eq!((counts["wxid_1"].total, counts["wxid_1"].text), (3, 2));
        assert_eq!(
            history(&db, "g", "wxid_1", 100, false).unwrap(),
            vec![("一句话".into(), 10), ("第二句".into(), 20)]
        );
    }
    #[test]
    fn indexed_import_uses_only_content_not_the_source_envelope() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE ai_chunks(chat_username TEXT,sender_hint TEXT,type_label TEXT,start_time INTEGER,end_time INTEGER,text TEXT);
        INSERT INTO ai_chunks VALUES('g','wxid_1','text',11,12,'chat: test'||char(10)||'sender: wxid_1'||char(10)||'content: 好的呀');").unwrap();
        assert_eq!(activity(&db, "g", true).unwrap()["wxid_1"].text, 1);
        assert_eq!(
            history(&db, "g", "wxid_1", 100, true).unwrap(),
            vec![("好的呀".into(), 12)]
        );
    }
}
