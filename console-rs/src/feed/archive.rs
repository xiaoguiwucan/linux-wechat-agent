//! Optional, already-imported plaintext messages. Only read new rowids and
//! accept fresh group text with a unique member mapping. First connection,
//! table replacement and a renamed room always establish a new baseline.
use super::{session_hint, state, BTreeMap, Hint, Instant};
use rusqlite::{Connection, OptionalExtension};
use std::collections::HashMap;

#[derive(Default)]
pub(super) struct Cursor(BTreeMap<String, (String, i64)>);

fn room(db: &Connection, title: &str) -> rusqlite::Result<Option<String>> {
    db.query_row(
        "SELECT username FROM chats WHERE trim(display_name)=?1
         GROUP BY trim(display_name) HAVING count(*)=1 AND is_group=1
         AND username LIKE '%@chatroom'",
        [title],
        |r| r.get(0),
    )
    .optional()
}

fn parse(raw: &str, names: &HashMap<String, String>, own: &str) -> Option<Hint> {
    let (id, body) = crate::lab::split_group_sender(raw);
    if id.is_empty() || id == own || body.contains(['\n', '\r']) {
        return None;
    }
    let name = names.get(id)?;
    if names.values().filter(|n| *n == name).take(2).count() != 1 {
        return None;
    }
    let (hint, _, _) = session_hint(&format!("{name}: {body}"), "")?;
    (hint.sender == *name && hint.body == body).then_some(hint)
}

fn fresh(
    db: &Connection,
    id: &str,
    after: i64,
    through: i64,
    now: i64,
) -> rusqlite::Result<Vec<(String, i64)>> {
    let mut q = db.prepare(
        "SELECT coalesce(nullif(message_content,''),compress_content,''),create_time
         FROM messages WHERE chat_username=?1 AND rowid>?2 AND rowid<=?3
         AND create_time BETWEEN ?4-12 AND ?4 AND type_label='text'
         AND length(coalesce(nullif(message_content,''),compress_content,''))<=2300
         ORDER BY create_time DESC,local_id DESC LIMIT 32",
    )?;
    let result = q
        .query_map(rusqlite::params![id, after, through, now], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })?
        .collect();
    result
}

fn import(
    db: &Connection,
    title: &str,
    id: &str,
    after: i64,
    through: i64,
    now: i64,
) -> rusqlite::Result<()> {
    let rows = fresh(db, id, after, through, now)?;
    if rows.is_empty() {
        return Ok(());
    }
    let names = crate::lab::member_names(id);
    let own = std::env::var("WECHAT_ACCOUNT_USERNAME").unwrap_or_default();
    for (body, at) in rows.into_iter().rev() {
        if let Some(hint) = parse(&body, &names, &own) {
            if let Some(room) = state().rooms.get_mut(title) {
                room.insert(hint, "archive", at, Instant::now());
            }
        }
    }
    Ok(())
}

impl Cursor {
    fn scan(&self, titles: Vec<String>, now: i64) -> Option<Self> {
        if titles.is_empty() {
            return None;
        }
        let db = crate::archive::open(&crate::runtime(), "memory/wechat_memory.sqlite").ok()??;
        let through: i64 = db
            .query_row("SELECT coalesce(max(rowid),0) FROM messages", [], |r| {
                r.get(0)
            })
            .ok()?;
        let mut next = Self::default();
        for title in titles {
            let Ok(Some(id)) = room(&db, &title) else {
                continue;
            };
            if let Some((old, after)) = self.0.get(&title) {
                if *after < through
                    && old == &id
                    && import(&db, &title, &id, *after, through, now).is_err()
                {
                    continue;
                }
            }
            next.0.insert(title, (id, through));
        }
        Some(next)
    }

    pub(super) fn read(&mut self, titles: Vec<String>, now: i64) {
        *self = self.scan(titles, now).unwrap_or_default();
        for (name, room) in &mut state().rooms {
            room.archive = self.0.contains_key(name);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn imported_rows_require_unique_room_recent_text_and_a_verified_person() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE chats(display_name TEXT,username TEXT,is_group INTEGER);
         INSERT INTO chats VALUES ('一群','a@chatroom',1),('二群','b@chatroom',1),('二群','b',0);
         CREATE TABLE messages(chat_username TEXT,message_content TEXT,compress_content TEXT,create_time INTEGER,local_id INTEGER,type_label TEXT);
         INSERT INTO messages VALUES ('a@chatroom','baseline','',100,1,'text'),
           ('a@chatroom','expired','',70,2,'text'),('b@chatroom','other','',100,3,'text'),
           ('a@chatroom','future','',110,4,'text'),('a@chatroom','right','',99,5,'text'),
           ('a@chatroom','photo','',100,6,'image');").unwrap();
        assert_eq!(room(&db, "一群").unwrap().as_deref(), Some("a@chatroom"));
        assert_eq!(room(&db, "二群").unwrap(), None);
        assert_eq!(
            fresh(&db, "a@chatroom", 1, 6, 100).unwrap(),
            vec![("right".to_string(), 99)]
        );
        let mut names = HashMap::from([("u1".to_string(), "甲".to_string())]);
        assert_eq!(parse("u1:\n你好", &names, "u2").unwrap().sender, "甲");
        assert!(parse("u1:\n你好", &names, "u1").is_none());
        names.insert("u2".into(), "甲".into());
        assert!(parse("u1:\n你好", &names, "u3").is_none());
    }
}
