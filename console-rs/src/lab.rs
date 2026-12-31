//! 群聊回复实验台：会话、成员和消息读取，评分调试，回复预览，草稿粘贴，以及经确认后的发送。
use chrono::{SecondsFormat, Utc};
use rusqlite::types::{Value as Sv, ValueRef};
use rusqlite::{
    params, params_from_iter, Connection, OpenFlags, OptionalExtension, TransactionBehavior,
};
use serde_json::{json, Map, Value};
use std::{collections::HashMap, time::Duration};

type Obj = Map<String, Value>;
const NAME_KEYS: &[&str] = &[
    "group_nickname",
    "nickname",
    "remark",
    "alias",
    "display_name",
];
const SENDER_KEYS: &[&str] = &[
    "sender_display_name",
    "sender_name",
    "sender_nickname",
    "group_nickname",
    "sender_hint",
    "sender_username",
    "sender",
];
const TEXT_KEYS: &[&str] = &["display_content", "content", "text", "message_content"];

pub async fn dispatch(
    s: &crate::App,
    method: &str,
    path: &str,
    query: &Value,
    payload: &Value,
) -> Option<Result<Value, String>> {
    let m = method.to_ascii_uppercase();
    Some(match (m.as_str(), path) {
        ("GET", "/api/chats") => get_chats(query).await,
        ("GET", "/api/chat-members") => get_members(query).await,
        ("GET", "/api/chats/messages") => get_messages(query).await,
        ("GET", "/api/reply/outbox") => get_outbox(query).await,
        ("POST", "/api/debug-talk") => talk(s, payload, false).await,
        ("POST", "/api/preview-reply") => talk(s, payload, true).await,
        ("POST", "/api/reply/draft") => deliver(s, payload, false).await,
        ("POST", "/api/reply/send") => deliver(s, payload, true).await,
        _ => return None,
    })
}

fn db<E: std::fmt::Display>(e: E) -> String {
    format!("数据库操作失败：{e}")
}
fn now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true)
}
fn ago(secs: i64) -> String {
    (Utc::now() - chrono::Duration::seconds(secs)).to_rfc3339_opts(SecondsFormat::Secs, true)
}
fn truthy(v: &Value) -> bool {
    match v {
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().map(|f| f != 0.0).unwrap_or(false),
        Value::String(s) => matches!(s.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"),
        _ => false,
    }
}
fn sget(m: &Obj, ks: &[&str]) -> String {
    for k in ks {
        let s = match m.get(*k) {
            Some(Value::String(s)) => s.trim().to_string(),
            Some(Value::Number(n)) => n.to_string(),
            _ => String::new(),
        };
        if !s.is_empty() {
            return s;
        }
    }
    String::new()
}
fn vs(v: &Value, ks: &[&str]) -> String {
    v.as_object().map(|m| sget(m, ks)).unwrap_or_default()
}
fn st(v: &Value, k: &str) -> String {
    vs(v, &[k])
}
fn qint(q: &Value, k: &str, def: i64, lo: i64, hi: i64) -> i64 {
    q.get(k)
        .and_then(|v| {
            v.as_i64()
                .or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
        })
        .unwrap_or(def)
        .clamp(lo, hi)
}
fn first(c: &[String]) -> String {
    c.iter()
        .find(|s| !s.is_empty())
        .cloned()
        .unwrap_or_default()
}
fn merge(dst: &mut Value, src: &Value) {
    if !dst.is_object() {
        *dst = json!({});
    }
    if let (Some(d), Some(s)) = (dst.as_object_mut(), src.as_object()) {
        for (k, v) in s {
            d.insert(k.clone(), v.clone());
        }
    }
}

fn mem_db(p: std::path::PathBuf) -> Option<Connection> {
    if !p.is_file() {
        return None;
    }
    let c = Connection::open_with_flags(
        &p,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .ok()?;
    let _ = c.busy_timeout(Duration::from_secs(5));
    Some(c)
}
fn ai_db() -> Result<Connection, String> {
    let p = crate::runtime().join("ai-memory").join("ai_memory.sqlite");
    let c = Connection::open(&p).map_err(|e| format!("无法打开记忆库：{e}"))?;
    c.busy_timeout(Duration::from_secs(5)).map_err(db)?;
    Ok(c)
}
fn cols(c: &Connection, t: &str) -> Vec<String> {
    let Ok(mut stmt) = c.prepare(&format!("PRAGMA table_info(\"{t}\")")) else {
        return vec![];
    };
    let out: Vec<String> = match stmt.query_map([], |r| r.get::<_, String>(1)) {
        Ok(it) => it.filter_map(Result::ok).collect(),
        Err(_) => vec![],
    };
    out
}
fn pick(cs: &[String], c: &[&str]) -> Option<String> {
    c.iter()
        .find(|k| cs.iter().any(|x| x == *k))
        .map(|k| k.to_string())
}
fn rows(c: &Connection, sql: &str, args: &[Sv]) -> Result<Vec<Obj>, String> {
    let mut stmt = c.prepare(sql).map_err(db)?;
    let names: Vec<String> = stmt.column_names().into_iter().map(String::from).collect();
    let out = stmt
        .query_map(params_from_iter(args.iter()), |r| {
            let mut m = Obj::new();
            for (i, n) in names.iter().enumerate() {
                let v = match r.get_ref(i)? {
                    ValueRef::Null | ValueRef::Blob(_) => Value::Null,
                    ValueRef::Integer(x) => json!(x),
                    ValueRef::Real(f) => json!(f),
                    ValueRef::Text(t) => Value::String(String::from_utf8_lossy(t).into_owned()),
                };
                m.insert(n.clone(), v);
            }
            Ok(m)
        })
        .map_err(db)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(db)?;
    Ok(out)
}

fn norm_chat(mut m: Obj) -> Value {
    let u = sget(&m, &["username", "chat_username", "user_name"]);
    let d = sget(
        &m,
        &["display_name", "chat_display_name", "remark", "nickname"],
    );
    let g = m.get("is_group").map(truthy).unwrap_or(false) || u.ends_with("@chatroom");
    let n = m.get("message_count").and_then(|v| v.as_i64()).unwrap_or(0);
    m.insert("username".into(), json!(u));
    m.insert("display_name".into(), json!(d));
    m.insert("is_group".into(), json!(g));
    m.insert("message_count".into(), json!(n));
    Value::Object(m)
}
fn chats_from(c: &Connection, search: &str) -> Result<Vec<Value>, String> {
    let chat_cols = cols(c, "chats");
    if chat_cols.is_empty() {
        return Ok(vec![]);
    }
    let mc = cols(c, "messages");
    let (counts, join) =
        if mc.iter().any(|k| k == "chat_username") && mc.iter().any(|k| k == "create_time") {
            (
                "COUNT(m.chat_username) AS message_count, MAX(m.create_time) AS latest_time",
                "LEFT JOIN messages m ON m.chat_username=c.username",
            )
        } else {
            ("0 AS message_count, NULL AS latest_time", "")
        };
    let order = if ["sort_timestamp", "last_timestamp"]
        .iter()
        .all(|key| chat_cols.iter().any(|x| x == key))
    {
        "COALESCE(latest_time,c.sort_timestamp,c.last_timestamp,0)"
    } else {
        "latest_time"
    };
    let sql=format!("SELECT c.*, {counts} FROM chats c {join} WHERE (?1='' OR instr(c.username,?1)>0 OR instr(c.display_name,?1)>0) GROUP BY c.username ORDER BY {order} DESC,c.username");
    Ok(rows(c, &sql, &[Sv::Text(search.into())])?
        .into_iter()
        .map(norm_chat)
        .collect())
}
fn chats_list() -> Result<Vec<Value>, String> {
    chats_at(&crate::runtime(), "")
}
pub(crate) fn chats_at(root: &std::path::Path, search: &str) -> Result<Vec<Value>, String> {
    let mut all = vec![];
    let merged = crate::maintenance::overlays(root).map_err(db)?;
    if let Some(c) = mem_db(crate::maintenance::source_path(root, "")) {
        all = chats_from(&c, search)?;
        all.retain(|row| !merged.contains_key(&st(row, "username")));
    }
    if let Some(c) = mem_db(crate::maintenance::workspace_path(root)) {
        let mut saved = c
            .prepare("SELECT chat FROM workspace_progress WHERE active=1")
            .map_err(db)?;
        let active = saved
            .query_map([], |r| r.get::<_, String>(0))
            .map_err(db)?
            .collect::<rusqlite::Result<std::collections::HashSet<_>>>()
            .map_err(db)?;
        let term = merged.get(search).map_or(search, String::as_str);
        for mut item in chats_from(&c, term)? {
            let id = st(&item, "username");
            let name = st(&item, "display_name");
            if crate::maintenance::workspace_id(&name) != id {
                continue;
            }
            let retired = !active.contains(&id);
            if !retired {
                // A name collision without an authorized link does not
                // make a verified desktop room historical or inactive.
                for legacy in all.iter_mut().filter(|a| a["display_name"] == name) {
                    legacy["display_name"] = json!(format!("{name}（未合并归档）"));
                    legacy["archived_only"] = json!(true);
                }
            }
            item["source"] = json!("workspace");
            item["source_note"] = if merged.values().any(|linked| linked == &id) {
                json!("按已核验的群身份展示实时记录，历史记录按本群同步和记忆设置收录。")
            } else {
                json!("工作台仅收录已核验群中收到且带发言者的消息，普通记录保留 30 天。")
            };
            item["archived_only"] = json!(retired);
            if retired {
                item["display_name"] = json!(format!("{name}（工作台记录）"));
            }
            all.push(item);
        }
    }
    all.sort_by_key(|r| {
        (
            r["archived_only"] == true,
            std::cmp::Reverse(r["latest_time"].as_i64().unwrap_or(0)),
        )
    });
    Ok(all)
}
pub(crate) fn member_names(chat: &str) -> HashMap<String, String> {
    if chat.is_empty() {
        return HashMap::new();
    }
    load_members(chat, 5000)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|m| {
            let id = sget(&m, &["member_username"]);
            let n = sget(&m, NAME_KEYS);
            (!id.is_empty() && !n.is_empty()).then_some((id, n))
        })
        .collect()
}
fn load_members(chat: &str, limit: i64) -> Result<Vec<Obj>, String> {
    read_members_at(&crate::runtime(), chat, limit)
}
pub(crate) fn read_members_at(
    root: &std::path::Path,
    chat: &str,
    limit: i64,
) -> Result<Vec<Obj>, String> {
    if let Some(c) = crate::archive::open(root, "ai-memory/ai_memory.sqlite")? {
        if !cols(&c, "chat_member_identity_map").is_empty() {
            let members=rows(&c,"SELECT member_username,group_nickname,nickname,remark,alias,avatar_url,chat_username, COALESCE(NULLIF(group_nickname,''),NULLIF(nickname,''),member_username) AS display_name FROM chat_member_identity_map WHERE chat_username=?1 LIMIT ?2",&[Sv::Text(chat.to_owned()),Sv::Integer(limit)])?;
            if !members.is_empty() {
                return Ok(members);
            }
        }
    }
    let Some(c) = crate::archive::open(root, crate::maintenance::source_name(chat))? else {
        return Ok(vec![]);
    };
    for t in [
        "chat_members",
        "group_members",
        "chatroom_members",
        "members",
    ] {
        let cs = cols(&c, t);
        let Some(cc) = pick(
            &cs,
            &[
                "chat_username",
                "chatroom_username",
                "room_username",
                "chatroom",
                "chat",
            ],
        ) else {
            continue;
        };
        let list = rows(
            &c,
            &format!("SELECT * FROM \"{t}\" WHERE \"{cc}\"=?1 LIMIT ?2"),
            &[Sv::Text(chat.to_string()), Sv::Integer(limit)],
        )?;
        return Ok(list
            .into_iter()
            .map(|mut m| {
                let id = sget(&m, &["member_username", "username", "user_name", "wxid"]);
                m.insert("member_username".into(), json!(id));
                m.insert("chat_username".into(), json!(chat));
                m
            })
            .collect());
    }
    Ok(vec![])
}
/// The ingest database stores group senders in the body, not in real_sender_id
/// (that field is a local numeric row index). Keep validation identical for
/// the preview, member evidence and historical timelines.
pub(crate) fn split_group_sender(body: &str) -> (&str, &str) {
    if let Some((name, tail)) = body.split_once(':') {
        if !name.is_empty()
            && name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_-@.".contains(&c))
        {
            if let Some(text) = tail
                .strip_prefix('\n')
                .or_else(|| tail.strip_prefix("\r\n"))
            {
                return (name, text);
            }
            if ["<?xml", "<msg", "<sysmsg", "<voipmsg"]
                .iter()
                .any(|marker| tail.starts_with(marker))
            {
                return (name, tail);
            }
        }
    }
    ("", body)
}
fn norm_msg(mut m: Obj) -> Obj {
    let is_import = m.contains_key("message_content") || m.contains_key("compress_content");
    let t = sget(
        &m,
        &[
            "display_content",
            "content",
            "text",
            "message_content",
            "compress_content",
        ],
    );
    let (prefix, raw) =
        if is_import && !crate::maintenance::is_workspace(&sget(&m, &["chat_username"])) {
            split_group_sender(&t)
        } else {
            ("", t.as_str())
        };
    let sender = first(&[prefix.into(), sget(&m, SENDER_KEYS)]);
    let kind = sget(&m, &["type_label"]);
    let content = match kind.as_str() {
        "image" => "[图片]".to_owned(),
        "video" => "[视频]".to_owned(),
        "voice" => "[语音]".to_owned(),
        "sticker" => "[表情]".to_owned(),
        "link_or_file" if raw.starts_with('<') => "[链接/文件]".to_owned(),
        _ => raw.split_whitespace().collect::<Vec<_>>().join(" "),
    };
    let outgoing = ["is_outgoing", "is_sender", "is_send"]
        .iter()
        .find_map(|k| m.get(*k))
        .map(truthy)
        .unwrap_or(is_import && sender.is_empty());
    m.insert("sender_hint".into(), json!(sender));
    m.insert("display_content".into(), json!(content));
    if sget(&m, &["chat_username"]).is_empty() {
        let c = sget(&m, &["talker", "chat"]);
        m.insert("chat_username".into(), json!(c));
    }
    m.insert("is_outgoing".into(), json!(i64::from(outgoing)));
    m
}
fn load_messages(
    chat: &str,
    typ: &str,
    limit: i64,
    before: Option<i64>,
    after: Option<i64>,
    uid: Option<&str>,
) -> Result<Vec<Obj>, String> {
    let root = crate::runtime();
    let path = if chat.is_empty() && uid.is_some_and(|u| u.starts_with("ws_")) {
        crate::maintenance::workspace_path(&root)
    } else {
        crate::maintenance::source_path(&root, chat)
    };
    let Some(c) = mem_db(path) else {
        return Ok(vec![]);
    };
    messages_from(&c, chat, typ, limit, before, after, uid)
}
fn messages_from(
    c: &Connection,
    chat: &str,
    typ: &str,
    limit: i64,
    before: Option<i64>,
    after: Option<i64>,
    uid: Option<&str>,
) -> Result<Vec<Obj>, String> {
    let cs = cols(c, "messages");
    if cs.is_empty() {
        return Ok(vec![]);
    }
    let (mut wh, mut args): (Vec<String>, Vec<Sv>) = (vec![], vec![]);
    if let Some(u) = uid {
        let Some(k) = pick(&cs, &["message_uid", "uid"]) else {
            return Ok(vec![]);
        };
        wh.push(format!("\"{k}\"=?"));
        args.push(Sv::Text(u.to_string()));
    }
    if !chat.is_empty() {
        let Some(k) = pick(&cs, &["chat_username", "talker", "chat"]) else {
            return Ok(vec![]);
        };
        wh.push(format!("\"{k}\"=?"));
        args.push(Sv::Text(chat.to_string()));
    }
    let tcol = pick(&cs, &["create_time", "timestamp", "time"]);
    if let (Some(b), Some(k)) = (before, &tcol) {
        wh.push(format!("\"{k}\"<?"));
        args.push(Sv::Integer(b));
    }
    if let (Some(a), Some(k)) = (after, &tcol) {
        wh.push(format!("\"{k}\">?"));
        args.push(Sv::Integer(a));
    }
    if !typ.is_empty() {
        if let Some(k) = pick(&cs, &["type_label"]) {
            wh.push(format!("\"{k}\"=?"));
            args.push(Sv::Text(typ.to_owned()));
        } else if let Some(k) =
            pick(&cs, &["local_type", "msg_type", "type"]).filter(|_| typ == "text")
        {
            wh.push(format!("\"{k}\"=1"));
        } else {
            return Ok(vec![]);
        }
    }
    let mut sql = "SELECT * FROM messages".to_string();
    if !wh.is_empty() {
        sql += &format!(" WHERE {}", wh.join(" AND "));
    }
    if let Some(k) = &tcol {
        sql += &format!(" ORDER BY \"{k}\" DESC");
    }
    if tcol.is_some() && cs.iter().any(|k| k == "local_id") {
        sql += ",local_id DESC"
    }
    sql += &format!(" LIMIT {limit}");
    let list = rows(c, &sql, &args)?;
    Ok(list.into_iter().map(norm_msg).collect())
}

async fn get_chats(q: &Value) -> Result<Value, String> {
    let term = st(q, "q");
    let list = tokio::task::spawn_blocking(move || chats_at(&crate::runtime(), &term))
        .await
        .map_err(|_| "群组读取中断")??;
    Ok(json!({"ok": true, "chats": list}))
}
async fn get_members(q: &Value) -> Result<Value, String> {
    let chat = st(q, "chat");
    if chat.is_empty() {
        return Err("缺少群聊参数。".into());
    }
    let list = load_members(&chat, qint(q, "limit", 500, 1, 5000))?;
    Ok(json!({"ok": true, "chat": chat, "members": list}))
}
async fn get_messages(q: &Value) -> Result<Value, String> {
    let chat = st(q, "chat");
    if chat.is_empty() {
        return Ok(json!({"ok":true,"chat":"","messages":[]}));
    }
    let list = load_messages(
        &chat,
        &st(q, "type"),
        qint(q, "limit", 80, 1, 300),
        st(q, "before").parse().ok(),
        st(q, "after").parse().ok(),
        None,
    )?;
    Ok(json!({"ok":true,"chat":chat,"messages":list}))
}
fn norm_out(mut m: Obj) -> Value {
    let d = m
        .remove("details_json")
        .and_then(|v| {
            v.as_str()
                .and_then(|s| serde_json::from_str::<Value>(s).ok())
        })
        .unwrap_or_else(|| json!({}));
    m.insert("details".into(), d);
    Value::Object(m)
}
async fn get_outbox(q: &Value) -> Result<Value, String> {
    let c = ai_db()?;
    let list = rows(
        &c,
        "SELECT * FROM reply_outbox ORDER BY created_at DESC LIMIT ?1",
        &[Sv::Integer(qint(q, "limit", 30, 1, 100))],
    )?;
    Ok(json!({"ok": true, "outbox": list.into_iter().map(norm_out).collect::<Vec<_>>()}))
}

fn talk_ctx(p: &Value) -> Result<Value, String> {
    let uid = st(p, "message_uid");
    let msg = if uid.is_empty() {
        None
    } else {
        Some(
            load_messages("", "", 1, None, None, Some(&uid))?
                .into_iter()
                .next()
                .ok_or_else(|| "找不到这条消息，可能尚未同步。".to_string())?,
        )
    };
    let mo = msg.clone().unwrap_or_default();
    let actual_chat = sget(&mo, &["chat_username"]);
    let chat = first(&[st(p, "chat"), actual_chat.clone()]);
    if msg.is_some() && (chat != actual_chat || mo.get("is_outgoing").is_some_and(truthy)) {
        return Err("只能选择本群收到的消息。".into());
    }
    let chats = chats_list()?;
    let info = chats
        .iter()
        .find(|c| c["username"].as_str() == Some(chat.as_str()))
        .cloned()
        .unwrap_or(Value::Null);
    let title = first(&[
        vs(&info, &["display_name"]),
        st(p, "chat_display_name"),
        sget(&mo, &["chat_display_name"]),
        chat.clone(),
    ]);
    let is_group = truthy(&info["is_group"]) || chat.ends_with("@chatroom");
    let text = first(&[st(p, "text"), sget(&mo, TEXT_KEYS)]);
    if text.is_empty() {
        return Err("消息内容为空，请填写或选择一条消息。".into());
    }
    if text.chars().count() > 4000 {
        return Err("消息内容过长。".into());
    }
    let names = member_names(&chat);
    let speaker = |m: &Obj| {
        let id = sget(m, SENDER_KEYS);
        names.get(&id).cloned().unwrap_or(id)
    };
    let sender = first(&[speaker(&mo), st(p, "sender_hint"), "模拟成员".into()]);
    let ct = mo.get("create_time").and_then(|v| v.as_i64());
    let limit = qint(p, "recent_limit", 16, 4, 60);
    let at = ct.unwrap_or_else(|| Utc::now().timestamp());
    let mut recent: Vec<Value> = if chat.is_empty() {
        vec![]
    } else {
        load_messages(&chat, "", limit, ct, None, None)?
            .into_iter()
            .map(|m| json!({"message_uid": m.get("message_uid"), "sender": speaker(&m), "text": sget(&m, TEXT_KEYS), "create_time": m.get("create_time"), "is_outgoing": m.get("is_outgoing"),"age_seconds": m.get("create_time").and_then(Value::as_i64).map(|ts|at.saturating_sub(ts).max(0)),"is_self_message":m.get("is_outgoing").is_some_and(truthy)}))
            .collect()
    };
    recent.reverse();
    Ok(json!({
        "chat": chat, "title": title, "is_group": is_group, "text": text, "sender": sender,
        "has_msg": msg.is_some(), "message_uid": uid, "create_time": ct.unwrap_or_else(|| Utc::now().timestamp()),
        "type_label": first(&[sget(&mo, &["type_label"]), "custom".into()]), "recent": recent
    }))
}

async fn talk(s: &crate::App, p: &Value, generate: bool) -> Result<Value, String> {
    let ctx = talk_ctx(p)?;
    let cfg = crate::native_admin::config().unwrap_or_else(|_| json!({}));
    let mode = first(&[
        st(p, "mode"),
        vs(&cfg["agent"], &["reply_mode"]),
        "normal".into(),
    ]);
    let (chat, title, sender, text) = (
        st(&ctx, "chat"),
        st(&ctx, "title"),
        st(&ctx, "sender"),
        st(&ctx, "text"),
    );
    if !matches!(mode.as_str(), "quiet" | "normal" | "active" | "wild") {
        return Err("回复模式无效".into());
    }
    let mut scoring =
        crate::policy::lab(s, &title, &sender, &text, generate, &mode, &ctx["recent"]).await?;
    if !scoring.is_object() {
        scoring = json!({ "result": scoring });
    }
    let reply = scoring
        .as_object_mut()
        .and_then(|m| m.remove("reply"))
        .and_then(|v| v.as_str().map(|x| x.trim().to_string()))
        .unwrap_or_default();
    scoring["mode"] = json!(mode);
    if generate && reply.is_empty() {
        return Err(first(&[
            st(&scoring, "reason"),
            "未生成可用回复，请核对模型与群聊设置。".into(),
        ]));
    }
    let decision = vs(&scoring, &["decision"]);
    let mention_req =
        generate && truthy(&ctx["is_group"]) && truthy(&ctx["has_msg"]) && decision == "reply";
    let message = json!({
        "message_uid": ctx["message_uid"], "chat_username": chat, "chat_display_name": title,
        "sender_hint": sender, "type_label": ctx["type_label"], "create_time": ctx["create_time"], "text": text,
        "reply_to_sender": mention_req, "reply_mention_required": mention_req, "reply_target_name": if mention_req { sender.clone() } else { String::new() }
    });
    let mut out = json!({
        "ok": true, "chat": chat, "text": text, "message": message, "recent": ctx["recent"],
        "context": {"chat_title": title, "sender_name": sender, "is_group": ctx["is_group"], "mode": mode},
        "mode_thresholds": cfg.get("talk_modes").cloned().unwrap_or_else(|| json!({})), "scoring": scoring
    });
    if generate {
        out["reply"] = json!(reply);
    }
    Ok(out)
}

fn check_body(b: &str) -> Result<(), String> {
    let b = b.trim();
    if b.is_empty() {
        return Err("请填写回复正文。".into());
    }
    if b.chars().count() > 2000 {
        return Err("回复正文过长，请控制在 2000 字以内。".into());
    }
    if b.contains(['\0', '\u{fffc}']) {
        return Err("正文不能包含特殊控件。".into());
    }
    let all =
        regex::Regex::new(r"(?i)[@＠](?:所有人|全体|everyone|all\b)").map_err(|e| e.to_string())?;
    if all.is_match(&b.split_whitespace().collect::<String>()) {
        return Err("不能提及全体成员。".into());
    }
    if b.starts_with('@') || b.starts_with('＠') {
        return Err("请移除正文开头的文字 @，使用原生蓝色 @ 选择成员。".into());
    }
    Ok(())
}
fn resolve_chat(chats: &[Value], chat: &str) -> Result<String, String> {
    let bad = "目标群重名或不可用，请先核对会话。".to_string();
    let c = chats
        .iter()
        .find(|c| c["username"].as_str() == Some(chat))
        .ok_or_else(|| "目标群不存在或尚未同步，请先核对会话。".to_string())?;
    let title = c["display_name"].as_str().unwrap_or("").trim().to_string();
    if title.is_empty() || !truthy(&c["is_group"]) || c["archived_only"] == true {
        return Err(bad);
    }
    if chats
        .iter()
        .filter(|x| x["display_name"].as_str().map(str::trim) == Some(title.as_str()))
        .count()
        != 1
    {
        return Err(bad);
    }
    Ok(title)
}
fn verify_member(list: &[Obj], mention: &Value) -> Result<(String, Value), String> {
    let dup_err = "群内存在同名成员或名片无效，无法准确核对。".to_string();
    let id = vs(mention, &["member_username", "username"]);
    if id.is_empty() {
        return Err("成员信息无效，无法核对。".into());
    }
    let m = list
        .iter()
        .find(|m| sget(m, &["member_username"]) == id)
        .ok_or_else(|| "无法在群成员中核对该成员，已取消操作。".to_string())?;
    let name = sget(m, NAME_KEYS);
    if name.is_empty() || name.contains("所有人") || name.contains("全体") {
        return Err(dup_err);
    }
    let claimed = vs(mention, NAME_KEYS);
    if !claimed.is_empty() && claimed != name {
        return Err("成员群名片已变化，请重新选择成员。".into());
    }
    if list.iter().any(|o| {
        sget(o, &["member_username"]) != id && NAME_KEYS.iter().any(|k| sget(o, &[k]) == name)
    }) {
        return Err(dup_err);
    }
    Ok((name, Value::Object(m.clone())))
}

struct Prep {
    chat: String,
    title: String,
    body: String,
    member: String,
    mention: Value,
    required: bool,
    uid: String,
    source: String,
    scoring: Value,
}
fn prepare(p: &Value) -> Result<Prep, String> {
    let tgt = p.get("target").cloned().unwrap_or(Value::Null);
    let chat = first(&[
        st(p, "chat"),
        st(p, "chat_username"),
        vs(&tgt, &["username"]),
        tgt.as_str().unwrap_or("").trim().to_string(),
    ]);
    if chat.is_empty() {
        return Err("请先选择目标群聊。".into());
    }
    let body = vs(p, &["body", "reply_text", "reply", "text"]);
    check_body(&body)?;
    let title = resolve_chat(&chats_list()?, &chat)?;
    if [st(p, "chat_display_name"), st(&tgt, "display_name")]
        .iter()
        .any(|v| !v.is_empty() && *v != title)
    {
        return Err("群名称已变更，请重新确认目标群。".into());
    }
    let pv = p.get("preview").cloned().unwrap_or(Value::Null);
    let pchat = vs(&pv["message"], &["chat_username"]);
    if !pchat.is_empty() && pchat != chat {
        return Err("回复预览与目标群不一致，请重新生成。".into());
    }
    let uid = first(&[st(p, "message_uid"), vs(&pv["message"], &["message_uid"])]);
    if !uid.is_empty() && load_messages(&chat, "", 1, None, None, Some(&uid))?.is_empty() {
        return Err("原消息与目标群不一致，请重新选择。".into());
    }
    let mention = match p.get("mention") {
        Some(v @ Value::Object(_)) => v.clone(),
        _ => {
            let id = st(p, "member_username");
            if id.is_empty() {
                Value::Null
            } else {
                json!({ "member_username": id })
            }
        }
    };
    let target = st(p, "mention_target");
    let required = !target.is_empty()
        || !mention.is_null()
        || truthy(&p["details"]["mention_required"])
        || truthy(&p["mention_required"])
        || truthy(&pv["message"]["reply_mention_required"]);
    let (member, mention) = if mention.is_null() {
        if required {
            return Err("请选择要提及的群成员。".into());
        }
        (String::new(), Value::Null)
    } else {
        verify_member(&load_members(&chat, 5000)?, &mention)?
    };
    if !member.is_empty()
        && ((!target.is_empty() && member != target)
            || (!st(&mention, "chat_username").is_empty() && st(&mention, "chat_username") != chat))
    {
        return Err("提及对象与群成员不符，请刷新成员名单。".into());
    }
    let scoring = p
        .get("scoring")
        .filter(|v| v.is_object())
        .or_else(|| pv.get("scoring").filter(|v| v.is_object()))
        .cloned()
        .unwrap_or_else(|| json!({}));
    Ok(Prep {
        uid,
        source: first(&[
            st(p, "source_text"),
            vs(&pv, &["text"]),
            vs(&pv["message"], &["text"]),
        ]),
        chat,
        title,
        body,
        member,
        mention,
        required,
        scoring,
    })
}

fn insert_outbox(c: &Connection, r: &Value) -> Result<String, String> {
    let id = uuid::Uuid::new_v4().simple().to_string();
    let ts = now();
    let sc = &r["scoring"];
    let score = sc["score"].as_f64().unwrap_or(0.0).clamp(-1000.0, 1000.0) as i64;
    let threshold = sc["threshold"].as_f64().unwrap_or(0.0).clamp(0.0, 1000.0) as i64;
    c.execute(
        "INSERT INTO reply_outbox (outbox_id,created_at,updated_at,chat_username,chat_display_name,message_uid,source_text,reply_text,mode,status,error,attempt_count,score,threshold,decision,trigger,sent_confirmed,details_json) VALUES (?1,?2,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,'manual',0,?15)",
        params![id, ts, st(r, "chat_username"), st(r, "chat_display_name"), st(r, "message_uid"), st(r, "source_text"), st(r, "reply_text"), st(r, "mode"), st(r, "status"), r["error"].as_str(), r["attempt_count"].as_i64().unwrap_or(0), score, threshold, vs(sc, &["decision"]), r["details"].to_string()],
    )
    .map_err(db)?;
    Ok(id)
}
fn reserve(c: &mut Connection, r: &Value) -> Result<String, String> {
    let tx = c
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(db)?;
    let dup: Option<String> = tx
        .query_row(
            "SELECT outbox_id FROM reply_outbox WHERE mode='manual_send' AND status IN ('submitting','sent','uncertain') AND ((chat_username=?1 AND reply_text=?2 AND julianday(created_at)>=julianday(?3)) OR (?4<>'' AND message_uid=?4 AND julianday(created_at)>=julianday(?5))) LIMIT 1",
            params![st(r, "chat_username"), st(r, "reply_text"), ago(600), st(r, "message_uid"), ago(86400)],
            |x| x.get(0),
        )
        .optional()
        .map_err(db)?;
    if dup.is_some() {
        return Err("相同回复近期已发送或正在发送，已阻止重复发送。".into());
    }
    let id = insert_outbox(&tx, r)?;
    tx.commit().map_err(db)?;
    Ok(id)
}
fn finish(
    c: &Connection,
    id: &str,
    status: &str,
    err: Option<&str>,
    conf: bool,
    extra: &Value,
) -> Result<(), String> {
    let old: String = c
        .query_row(
            "SELECT details_json FROM reply_outbox WHERE outbox_id=?1",
            [id],
            |r| r.get(0),
        )
        .map_err(db)?;
    let mut d: Value = serde_json::from_str(&old).unwrap_or_else(|_| json!({}));
    merge(&mut d, extra);
    c.execute(
        "UPDATE reply_outbox SET status=?2, error=?3, sent_confirmed=?4, updated_at=?5, details_json=?6 WHERE outbox_id=?1",
        params![id, status, err, conf as i64, now(), d.to_string()],
    )
    .map_err(db)?;
    Ok(())
}
fn outbox_by_id(c: &Connection, id: &str) -> Result<Value, String> {
    let r = rows(
        c,
        "SELECT * FROM reply_outbox WHERE outbox_id=?1",
        &[Sv::Text(id.to_string())],
    )?;
    r.into_iter()
        .next()
        .map(norm_out)
        .ok_or_else(|| "发件记录不存在。".to_string())
}
fn confirmed_action(p: &Value) -> bool {
    p["confirm_action"] == true
}

async fn deliver(s: &crate::App, p: &Value, send: bool) -> Result<Value, String> {
    if !confirmed_action(p) {
        return Err("操作微信前需要明确确认（confirm_action）。".into());
    }
    let pr = prepare(p)?;
    let mode = if send { "manual_send" } else { "draft_only" };
    let mut row = json!({
        "chat_username": pr.chat, "chat_display_name": pr.title, "message_uid": pr.uid, "source_text": pr.source,
        "reply_text": pr.body, "mode": mode, "status": "submitting", "attempt_count": 1, "scoring": pr.scoring,
        "details": {"scoring": pr.scoring, "manual": true, "trigger": "manual", "mention": pr.mention, "mention_target": pr.member,
                    "mention_required": pr.required, "target_message_uid": pr.uid, "stage": "submitting"}
    });
    let reserved = if send {
        let mut c = ai_db()?;
        Some(reserve(&mut c, &row)?)
    } else {
        None
    };
    let res = crate::attachments::text(s, &pr.title, &pr.body, &pr.member, send).await;
    let (mut err, result) = match res {
        Ok(v) if v.get("ok") == Some(&Value::Bool(false)) => (
            Some(first(&[
                vs(&v, &["error", "message"]),
                "桌面端操作失败".into(),
            ])),
            v,
        ),
        Ok(v) => (None, v),
        Err(e) => (Some(e), Value::Null),
    };
    let conf = err.is_none()
        && send
        && (truthy(&result["confirmation"]["ok"])
            || truthy(&result["sent_confirmed"])
            || truthy(&result["confirmed"]));
    // An uncertain Enter may already have sent a message. Retain the
    // reservation and block duplicate attempts just as for a confirmed send.
    let uncertain = send
        && !conf
        && (err.is_none()
            || result["uncertain"] == true
            || err
                .as_deref()
                .is_some_and(|e| e.contains("结果未确认") || e.contains("切勿重复")));
    if uncertain && err.is_none() {
        err = Some("发送结果未确认，请在微信核对。".into())
    }
    let status = if uncertain {
        "uncertain"
    } else if err.is_some() {
        "failed"
    } else if send {
        "sent"
    } else {
        "drafted"
    };
    let extra = json!({"stage": status, "error": err.clone(), "confirmation": {"ok": conf}, "result": result.clone()});
    let c = ai_db()?;
    let id = match reserved {
        Some(id) => {
            finish(&c, &id, status, err.as_deref(), conf, &extra)?;
            id
        }
        None => {
            row["status"] = json!(status);
            row["error"] = json!(err.clone());
            merge(&mut row["details"], &extra);
            insert_outbox(&c, &row)?
        }
    };
    let out = outbox_by_id(&c, &id)?;
    match err {
        Some(e) => Err(format!(
            "{}失败：{e}",
            if send { "发送" } else { "粘贴草稿" }
        )),
        None => Ok(
            json!({"ok": true, "sent": send, "confirmed": conf, "outbox": out, "result": result}),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn outbox_db() -> Connection {
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch("CREATE TABLE reply_outbox (outbox_id TEXT PRIMARY KEY, created_at TEXT NOT NULL, updated_at TEXT NOT NULL, chat_username TEXT, chat_display_name TEXT, message_uid TEXT, source_text TEXT NOT NULL DEFAULT '', reply_text TEXT NOT NULL, mode TEXT NOT NULL, status TEXT NOT NULL, error TEXT, attempt_count INTEGER NOT NULL DEFAULT 0, score INTEGER NOT NULL DEFAULT 0, threshold INTEGER NOT NULL DEFAULT 0, decision TEXT NOT NULL DEFAULT '', trigger TEXT NOT NULL DEFAULT '', sent_confirmed INTEGER NOT NULL DEFAULT 0, details_json TEXT NOT NULL DEFAULT '{}');").unwrap();
        c
    }

    #[test]
    fn real_ingest_chat_counts_and_examples_stay_scoped() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE chats(username TEXT PRIMARY KEY,display_name TEXT,is_group INTEGER,last_timestamp INTEGER,sort_timestamp INTEGER);
        INSERT INTO chats VALUES('g@chatroom','读书会',1,0,0),('h@chatroom','另一个群',1,0,0);
        CREATE TABLE messages(message_uid TEXT PRIMARY KEY,chat_username TEXT,create_time INTEGER,local_id INTEGER,type_label TEXT,message_content TEXT,compress_content TEXT);
        INSERT INTO messages VALUES
        ('a','g@chatroom',10,1,'text','wxid_01:'||char(10)||'在吗',null),
        ('b','g@chatroom',20,2,'text','在的',null),
        ('c','g@chatroom',20,3,'text',null,'wxid_02:'||char(10)||'收到'),
        ('d','g@chatroom',21,4,'image','wxid_01:<msg/>',null),
        ('e','h@chatroom',22,5,'text','wxid_01:'||char(10)||'另一个群的消息',null);").unwrap();
        let all = chats_from(&db, "").unwrap();
        assert_eq!(all.len(), 2);
        assert_eq!(all[0]["display_name"], "另一个群");
        assert_eq!(all[1]["message_count"], 4);
        assert_eq!(chats_from(&db, "读书").unwrap().len(), 1);
        let examples = messages_from(&db, "g@chatroom", "text", 24, Some(21), None, None).unwrap();
        assert_eq!(examples.len(), 3);
        assert_eq!(examples[0]["display_content"], "收到");
        assert_eq!(examples[0]["sender_hint"], "wxid_02");
        assert_eq!(examples[0]["is_outgoing"], 0);
        assert_eq!(examples[1]["is_outgoing"], 1);
        assert_eq!(examples[2]["message_uid"], "a");
        assert!(
            messages_from(&db, "g@chatroom", "", 1, None, None, Some("e"))
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn confirmation_and_uncertain_reservations_are_enforced() {
        assert!(confirmed_action(&json!({"confirm_action":true})));
        for input in [
            json!({}),
            json!({"confirm_action":false}),
            json!({"confirm_action":"not confirmed"}),
        ] {
            assert!(!confirmed_action(&input))
        }
        let mut db = outbox_db();
        let mut record = json!({"chat_username":"g","reply_text":"收到","mode":"manual_send","status":"submitting","message_uid":"uuid","details":{}});
        let id = reserve(&mut db, &record).unwrap();
        finish(&db, &id, "uncertain", Some("未确认"), false, &json!({})).unwrap();
        assert!(reserve(&mut db, &record).is_err());
        record["reply_text"] = json!("已收到");
        assert!(reserve(&mut db, &record).is_err());
    }

    #[test]
    fn body_rules() {
        assert!(check_body("").is_err());
        assert!(check_body("@张三 你好").is_err());
        assert!(check_body("大家好 ＠所有人").is_err());
        assert!(check_body("好的，明天见").is_ok());
    }

    #[test]
    fn chat_resolution() {
        let chats = vec![
            norm_chat(
                json!({"username": "1@chatroom", "display_name": "项目群"})
                    .as_object()
                    .unwrap()
                    .clone(),
            ),
            norm_chat(
                json!({"username": "2@chatroom", "display_name": "重名"})
                    .as_object()
                    .unwrap()
                    .clone(),
            ),
            norm_chat(
                json!({"username": "3@chatroom", "display_name": "重名"})
                    .as_object()
                    .unwrap()
                    .clone(),
            ),
        ];
        assert_eq!(resolve_chat(&chats, "1@chatroom").unwrap(), "项目群");
        assert!(resolve_chat(&chats, "2@chatroom").is_err());
        assert!(resolve_chat(&chats, "x").is_err());
    }

    #[test]
    fn member_verification() {
        let list: Vec<Obj> = vec![
            json!({"member_username": "a", "group_nickname": "小王"})
                .as_object()
                .unwrap()
                .clone(),
            json!({"member_username": "b", "nickname": "小李"})
                .as_object()
                .unwrap()
                .clone(),
            json!({"member_username": "c", "nickname": "小李"})
                .as_object()
                .unwrap()
                .clone(),
        ];
        assert_eq!(
            verify_member(&list, &json!({"member_username": "a"}))
                .unwrap()
                .0,
            "小王"
        );
        assert!(verify_member(&list, &json!({"member_username": "b"})).is_err());
        assert!(verify_member(&list, &json!({"member_username": "z"})).is_err());
        assert!(verify_member(
            &list,
            &json!({"member_username": "a", "group_nickname": "旧名"})
        )
        .is_err());
    }

    #[test]
    fn duplicate_send_blocked() {
        let mut c = outbox_db();
        let row = json!({"chat_username": "1@chatroom", "reply_text": "收到", "mode": "manual_send", "status": "submitting", "scoring": {"score": 80, "threshold": 60, "decision": "reply"}, "details": {}});
        let id = reserve(&mut c, &row).unwrap();
        assert!(reserve(&mut c, &row).is_err());
        finish(
            &c,
            &id,
            "failed",
            Some("x"),
            false,
            &json!({"stage": "failed"}),
        )
        .unwrap();
        assert!(reserve(&mut c, &row).is_ok());
        let out = outbox_by_id(&c, &id).unwrap();
        assert_eq!(out["status"], "failed");
        assert_eq!(out["score"], 80);
        assert_eq!(out["details"]["stage"], "failed");
    }
}
