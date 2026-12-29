use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use rusqlite::{params_from_iter, types::Value as Sql, Connection, OpenFlags};
use serde_json::{json, Map, Value};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

const MAX_BYTES: usize = 12_000_000;
const MAX_ROWS: usize = 150_000;
const CHAT: &str = "chat_username=?1";
const CHUNK_SCOPE: &str = "chunk_uid IN (SELECT chunk_uid FROM ai_chunks WHERE chat_username=?1)";
const APP: &str = "wechat-agent";

struct Module {
    key: &'static str,
    label: &'static str,
    db: &'static str,
    table: &'static str,
    filter: &'static str,
}

const fn m(
    key: &'static str,
    label: &'static str,
    db: &'static str,
    table: &'static str,
    filter: &'static str,
) -> Module {
    Module {
        key,
        label,
        db,
        table,
        filter,
    }
}

// Dependency order is also the restoration order. Keep v1 key names stable.
// Run logs, reply queues and account settings must never be replayed from backups.
const MODULES: &[Module] = &[
    m("chat", "群信息", "memory", "chats", "username=?1"),
    m("messages", "原始消息", "memory", "messages", CHAT),
    m("media", "媒体索引", "memory", "message_media", CHAT),
    m("chunks", "向量文本块", "ai", "ai_chunks", CHAT),
    m("vectors", "向量数据", "ai", "ai_vectors", CHUNK_SCOPE),
    m(
        "indexed_messages",
        "消息索引映射",
        "ai",
        "ai_indexed_messages",
        CHUNK_SCOPE,
    ),
    m("facts", "长期事实", "ai", "ai_facts", CHAT),
    m("people", "人物画像", "ai", "ai_people_profiles", CHAT),
    m("summaries", "群摘要", "ai", "ai_group_summaries", CHAT),
    m("edges", "关系边", "ai", "ai_graph_edges", CHAT),
    m(
        "photos",
        "图片解析",
        "ai",
        "image_understanding_cache",
        CHAT,
    ),
];
const PHOTOS: &[&str] = &["media", "photos"];

pub async fn dispatch(
    _s: &crate::App,
    method: &str,
    path: &str,
    query: &Value,
    payload: &Value,
) -> Option<Result<Value, String>> {
    let method = method.to_ascii_uppercase();
    let job: fn(Value) -> Result<Value, String> = match (method.as_str(), path) {
        ("GET", "/api/memory/databases") => get_databases,
        ("POST", "/api/memory/export") => memory_export,
        ("POST", "/api/memory/import") => memory_import,
        ("POST", "/api/photos/export") => photos_export,
        ("POST", "/api/photos/import") => photos_import,
        _ => return None,
    };
    let input = if method == "GET" {
        query.clone()
    } else {
        merge_chat(payload, query)
    };
    Some(run(job, input).await)
}

async fn run(job: fn(Value) -> Result<Value, String>, input: Value) -> Result<Value, String> {
    tokio::task::spawn_blocking(move || job(input))
        .await
        .map_err(|e| format!("后台任务失败: {e}"))?
}

fn merge_chat(payload: &Value, query: &Value) -> Value {
    let mut out = match payload {
        Value::Object(o) => o.clone(),
        _ => Map::new(),
    };
    if chat_of(payload).is_empty() {
        let q = chat_of(query);
        if !q.is_empty() {
            out.insert("chat".into(), Value::String(q));
        }
    }
    Value::Object(out)
}

fn chat_of(v: &Value) -> String {
    for k in ["chat", "chat_username"] {
        if let Some(s) = v.get(k).and_then(Value::as_str) {
            let t = s.trim();
            if !t.is_empty() {
                return t.to_string();
            }
        }
    }
    String::new()
}

fn ai_db() -> PathBuf {
    crate::runtime().join("ai-memory").join("ai_memory.sqlite")
}

fn mem_db(chat: &str) -> PathBuf {
    crate::maintenance::source_path(&crate::runtime(), chat)
}

fn open(path: &Path, readonly: bool) -> Result<Connection, String> {
    let conn = if readonly {
        Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
    } else {
        Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
    }
    .map_err(|e| format!("打开数据库失败: {e}"))?;
    conn.busy_timeout(Duration::from_secs(5))
        .map_err(|e| format!("设置数据库超时失败: {e}"))?;
    Ok(conn)
}

fn open_ro(path: &Path) -> Option<Connection> {
    if path.exists() {
        open(path, true).ok()
    } else {
        None
    }
}

fn now_iso() -> String {
    chrono::Local::now()
        .format("%Y-%m-%dT%H:%M:%S%:z")
        .to_string()
}

fn file_size(p: &Path) -> i64 {
    std::fs::metadata(p).map(|m| m.len() as i64).unwrap_or(0)
}

fn fmt_bytes(n: i64) -> String {
    let units = ["B", "KB", "MB", "GB", "TB"];
    let n = n.max(0);
    let mut v = n as f64;
    let mut i = 0;
    while v >= 1024.0 && i < units.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{n} B")
    } else {
        format!("{v:.1} {}", units[i])
    }
}

fn exists(c: &Connection, t: &str) -> bool {
    c.query_row(
        "SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1",
        [t],
        |_| Ok(()),
    )
    .is_ok()
}

fn table_info(c: &Connection, schema: &str, t: &str) -> Result<Vec<(String, i64)>, String> {
    let mut st = c
        .prepare(&format!("PRAGMA {schema}.table_info(\"{t}\")"))
        .map_err(|e| format!("读取表结构失败: {e}"))?;
    let cols = st
        .query_map([], |r| Ok((r.get::<_, String>(1)?, r.get::<_, i64>(5)?)))
        .map_err(|e| format!("读取表结构失败: {e}"))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("读取表结构失败: {e}"))?;
    Ok(cols)
}

fn count(c: &Connection, t: &str, scope: Option<(&str, &str)>) -> i64 {
    if !exists(c, t) {
        return 0;
    }
    let r: rusqlite::Result<i64> = match scope {
        Some((f, chat)) => c.query_row(
            &format!("SELECT COUNT(*) FROM \"{t}\" WHERE {f}"),
            [chat],
            |r| r.get(0),
        ),
        None => c.query_row(&format!("SELECT COUNT(*) FROM \"{t}\""), [], |r| r.get(0)),
    };
    r.unwrap_or(0)
}

fn estimate(c: &Connection, t: &str, scope: Option<(&str, &str)>) -> i64 {
    if !exists(c, t) {
        return 0;
    }
    let cols = table_info(c, "main", t).unwrap_or_default();
    if cols.is_empty() {
        return 0;
    }
    let expr = cols
        .iter()
        .map(|(n, _)| format!("COALESCE(length(CAST(\"{n}\" AS BLOB)),0)"))
        .collect::<Vec<_>>()
        .join("+");
    let r: rusqlite::Result<i64> = match scope {
        Some((f, chat)) => c.query_row(
            &format!("SELECT COALESCE(SUM({expr}),0) FROM \"{t}\" WHERE {f}"),
            [chat],
            |r| r.get(0),
        ),
        None => c.query_row(
            &format!("SELECT COALESCE(SUM({expr}),0) FROM \"{t}\""),
            [],
            |r| r.get(0),
        ),
    };
    r.unwrap_or(0)
}

fn to_json(v: Sql) -> Value {
    match v {
        Sql::Null => Value::Null,
        Sql::Integer(i) => json!(i),
        Sql::Real(f) => serde_json::Number::from_f64(f)
            .map(Value::Number)
            .unwrap_or(Value::Null),
        Sql::Text(s) => Value::String(s),
        Sql::Blob(b) => json!({ "__type": "bytes_base64", "value": B64.encode(b) }),
    }
}

fn from_json(v: &Value) -> Result<Sql, String> {
    Ok(match v {
        Value::Null => Sql::Null,
        Value::Bool(b) => Sql::Integer(*b as i64),
        Value::Number(n) => match n.as_i64() {
            Some(i) => Sql::Integer(i),
            None if n.is_f64() => Sql::Real(n.as_f64().ok_or("数值无效")?),
            None => return Err("整数超出 SQLite 64 位范围".into()),
        },
        Value::String(s) => Sql::Text(s.clone()),
        Value::Object(o) if o.len() == 2 && v["__type"] == "bytes_base64" => {
            let s = v["value"].as_str().ok_or("二进制字段格式错误")?;
            Sql::Blob(B64.decode(s).map_err(|_| "二进制字段 base64 无效")?)
        }
        Value::Object(o)
            if o.len() == 1 && (o.contains_key("$base64") || o.contains_key("__base64__")) =>
        {
            let s = o
                .get("$base64")
                .or_else(|| o.get("__base64__"))
                .and_then(Value::as_str)
                .ok_or("二进制字段格式错误")?;
            Sql::Blob(
                B64.decode(s)
                    .map_err(|e| format!("二进制字段 base64 无效: {e}"))?,
            )
        }
        _ => return Err("备份字段不是 SQLite 标量".into()),
    })
}

fn table_rows(
    c: &Connection,
    t: &str,
    filter: &str,
    chat: &str,
    bytes: &mut usize,
) -> Result<Vec<Value>, String> {
    let mut st = c
        .prepare(&format!("SELECT * FROM \"{t}\" WHERE {filter}"))
        .map_err(|e| e.to_string())?;
    let names: Vec<String> = st.column_names().iter().map(|s| s.to_string()).collect();
    let mut out = Vec::new();
    let mut rs = st.query([chat]).map_err(|e| e.to_string())?;
    while let Some(r) = rs.next().map_err(|e| e.to_string())? {
        let mut o = Map::new();
        for (i, n) in names.iter().enumerate() {
            let v: Sql = r.get(i).map_err(|e| e.to_string())?;
            o.insert(n.clone(), to_json(v));
        }
        let row = Value::Object(o);
        *bytes += row.to_string().len();
        if *bytes > MAX_BYTES || out.len() >= MAX_ROWS {
            return Err(TOO_LARGE.into());
        }
        out.push(row);
    }
    Ok(out)
}

fn chat_name(chat: &str, mem: &Path, ai: &Path) -> String {
    let queries = [
        (mem, "SELECT COALESCE(NULLIF(display_name,''),username) FROM chats WHERE username=?1"),
        (ai, "SELECT chat_display_name FROM ai_group_summaries WHERE chat_username=?1 AND COALESCE(chat_display_name,'')<>''"),
    ];
    for (p, sql) in queries {
        if let Some(c) = open_ro(p) {
            let r: rusqlite::Result<String> = c.query_row(sql, [chat], |r| r.get(0));
            if let Ok(name) = r {
                if !name.trim().is_empty() {
                    return name;
                }
            }
        }
    }
    chat.to_string()
}

fn get_databases(q: Value) -> Result<Value, String> {
    let chat = chat_of(&q);
    let scoped = !chat.is_empty();
    let (mut mp, ap) = (mem_db(&chat), ai_db());
    if !scoped {
        let projected = crate::maintenance::workspace_path(&crate::runtime());
        if projected.is_file() && open_ro(&mp).is_none_or(|old| count(&old, "chats", None) == 0) {
            mp = projected;
        }
    }
    let (mem, ai) = (open_ro(&mp), open_ro(&ap));
    let mut modules = Vec::new();
    let mut stats: Vec<(&str, Value, i64)> = Vec::new();
    for md in MODULES {
        let conn = if md.db == "memory" {
            mem.as_ref()
        } else {
            ai.as_ref()
        };
        let (total, sc, est) = match conn {
            Some(c) => {
                let scope = if scoped {
                    Some((md.filter, chat.as_str()))
                } else {
                    None
                };
                let t = count(c, md.table, None);
                let s = if scoped { count(c, md.table, scope) } else { t };
                (t, s, estimate(c, md.table, scope))
            }
            None => (0, 0, 0),
        };
        modules.push(json!({
            "key": md.key, "label": md.label, "database": md.db, "table": md.table,
            "total_rows": total, "scoped_rows": sc, "estimated_bytes": est,
            "exportable": scoped, "importable": true,
        }));
        stats.push((
            md.db,
            json!({ "table": md.table, "rows": total, "scoped_rows": sc }),
            est,
        ));
    }
    let mut databases = Vec::new();
    for (kind, path) in [("memory", &mp), ("ai", &ap)] {
        let tables: Vec<Value> = stats
            .iter()
            .filter(|s| s.0 == kind)
            .map(|s| s.1.clone())
            .collect();
        let est: i64 = stats.iter().filter(|s| s.0 == kind).map(|s| s.2).sum();
        let size = file_size(path);
        databases.push(json!({
            "type": kind, "path": path.to_string_lossy(), "exists": path.exists(),
            "bytes": size, "size": fmt_bytes(size),
            "scoped_estimated_bytes": est, "scoped_estimated_size": fmt_bytes(est), "tables": tables,
        }));
    }
    let total = file_size(&mp) + file_size(&ap);
    let mut importable: Vec<&str> = MODULES.iter().map(|m| m.key).collect();
    importable.sort();
    Ok(json!({
        "ok": true,
        "chat_username": chat,
        "chat_display_name": if scoped { chat_name(&chat, &mp, &ap) } else { "全部会话".to_string() },
        "generated_at": now_iso(),
        "total_bytes": total,
        "total_size": fmt_bytes(total),
        "databases": databases,
        "modules": modules,
        "export_modules": MODULES.iter().map(|m| json!({"key": m.key, "label": m.label, "importable": true})).collect::<Vec<_>>(),
        "importable_modules": importable,
    }))
}

fn parse_backup(p: &Value) -> Result<Map<String, Value>, String> {
    if let Some(b) = p.get("backup").and_then(Value::as_object) {
        return Ok(b.clone());
    }
    let mut raw = String::new();
    for k in ["backup_json", "json", "content"] {
        match p.get(k) {
            Some(Value::Object(o)) => return Ok(o.clone()),
            Some(Value::String(s)) if !s.trim().is_empty() => {
                raw = s.clone();
                break;
            }
            _ => {}
        }
    }
    if raw.is_empty() {
        if let Some(b) = p.get("backup_base64").and_then(Value::as_str) {
            let b = b.trim();
            let b = if b.starts_with("data:") {
                b.split_once(',').map(|x| x.1).unwrap_or("")
            } else {
                b
            };
            let bytes = B64
                .decode(b.trim())
                .map_err(|e| format!("备份 base64 无效: {e}"))?;
            raw = String::from_utf8(bytes).map_err(|e| format!("备份 base64 无效: {e}"))?;
        }
    }
    if raw.trim().is_empty() {
        return Err("缺少备份 JSON".into());
    }
    if raw.len() > MAX_BYTES {
        return Err("备份文件过大，已拒绝导入".into());
    }
    match serde_json::from_str::<Value>(raw.trim_start_matches('\u{feff}')) {
        Ok(Value::Object(o)) => Ok(o),
        Ok(_) => Err("备份内容必须是 JSON 对象".into()),
        Err(e) => Err(format!("备份 JSON 格式错误: {e}")),
    }
}

const TOO_LARGE: &str = "导入请求会超过 12 MB，请按模块拆分备份";
fn group(p: &Value) -> Result<String, String> {
    let chat = chat_of(p);
    if !chat
        .strip_suffix("@chatroom")
        .is_some_and(|id| !id.is_empty() && !id.contains(['@', ' ']))
        || chat.chars().any(char::is_control)
    {
        return Err("请选择具体的微信群组".into());
    }
    Ok(chat)
}

fn selected(p: &Value, photos: bool) -> Result<Vec<&'static Module>, String> {
    let scope = p
        .get("scope")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_lowercase();
    let wants: Vec<&str> = if photos {
        PHOTOS.to_vec()
    } else if matches!(scope.as_str(), "full" | "all" | "全部" | "全量")
        || (scope.is_empty() && p.get("items").is_none())
    {
        return Ok(MODULES.iter().collect());
    } else {
        if !matches!(scope.as_str(), "" | "selected") {
            return Err("未知的备份范围".into());
        }
        match p.get("items") {
            Some(Value::String(s)) => s.split(',').map(str::trim).collect(),
            Some(Value::Array(a)) => a.iter().map(|v| v.as_str().unwrap_or("").trim()).collect(),
            _ => return Err("缺少备份模块".into()),
        }
    };
    if wants.is_empty() || wants.iter().any(|k| !MODULES.iter().any(|m| m.key == *k)) {
        return Err("请选择有效的备份模块".into());
    }
    Ok(MODULES.iter().filter(|m| wants.contains(&m.key)).collect())
}

fn export_backup(p: &Value, photos: bool, mp: &Path, ap: &Path) -> Result<Value, String> {
    let chat = group(p)?;
    let mods = selected(p, photos)?;
    let snapshot = |db: &str, path: &Path| -> Result<Option<Connection>, String> {
        if !mods.iter().any(|m| m.db == db) {
            return Ok(None);
        }
        let conn = open(path, true)?;
        conn.execute_batch("BEGIN DEFERRED")
            .map_err(|e| e.to_string())?;
        Ok(Some(conn))
    };
    let mem = snapshot("memory", mp)?;
    let ai = snapshot("ai", ap)?;
    let mut data = Map::new();
    let mut tables = Map::new();
    let mut bytes = 0;
    for md in &mods {
        let conn = if md.db == "memory" { &mem } else { &ai };
        let c = conn.as_ref().ok_or("无法读取选定数据库")?;
        let rows = if exists(c, md.table) {
            table_rows(c, md.table, md.filter, &chat, &mut bytes)
                .map_err(|e| format!("导出 {} 失败，{e}", md.label))?
        } else {
            vec![]
        };
        tables.insert(md.table.into(), json!(rows.len()));
        data.insert(md.table.into(), Value::Array(rows));
    }
    let items = mods.iter().map(|m| m.key).collect::<Vec<_>>();
    let note = if photos {
        "照片备份仅包含媒体索引和解析结果，不包含原始图片文件。"
    } else {
        "导入时按群组核对数据归属。"
    };
    let manifest = json!({
        "app":APP,"version":1,"created_at":now_iso(),"chat_username":chat,
        "chat_display_name":chat_name(&chat,mp,ap),"items":items,"tables":tables,
        "importable_items":items,"note":note
    });
    let backup = Value::Object(Map::from_iter([
        ("manifest".into(), manifest.clone()),
        ("data".into(), Value::Object(data)),
    ]));
    let raw = serde_json::to_string(&backup).map_err(|e| e.to_string())?;
    // DataVault submits a JSON string inside an authenticated JSON request.
    // A successful download must fit the same 12 MB request limit on restore.
    let envelope = json!({"backup_json":"","confirm_action":true,"chat":chat})
        .to_string()
        .len()
        - 2;
    if raw.len() > MAX_BYTES
        || envelope + serde_json::to_vec(&raw).map_err(|e| e.to_string())?.len() > MAX_BYTES
    {
        return Err(TOO_LARGE.into());
    }
    let n = raw.len() as i64;
    let mut out = json!({"ok":true,"manifest":manifest,"bytes":n,"size":fmt_bytes(n)});
    out["backup"] = backup;
    out["json"] = Value::String(raw);
    Ok(out)
}

fn memory_export(p: Value) -> Result<Value, String> {
    export_backup(&p, false, &mem_db(&chat_of(&p)), &ai_db())
}
fn photos_export(p: Value) -> Result<Value, String> {
    export_backup(&p, true, &mem_db(&chat_of(&p)), &ai_db())
}

fn field<'a>(row: &'a Value, name: &str) -> Result<&'a str, String> {
    row[name]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| format!("备份缺少标识 {name}"))
}

fn verify_owner(
    c: &Connection,
    schema: &str,
    md: &Module,
    row: &Value,
    target: &str,
) -> Result<(), String> {
    // Never infer ownership from an untrusted list of IDs in the file.
    // The enclosing transaction already contains any validated parent records.
    let query = |sql: &str, key: &str| -> Result<bool, String> {
        c.prepare_cached(sql)
            .and_then(|mut s| s.query_row((key, target), |r| r.get(0)))
            .map_err(|_| format!("无法核验{}的群组归属", md.label))
    };
    let scoped=match md.key{
        "chat"=>field(row,"username")?==target && (row["is_group"]==1 || row["is_group"]==true),
        "vectors"|"indexed_messages"=>{
            let chunk=field(row,"chunk_uid")?;
            query(&format!("SELECT EXISTS(SELECT 1 FROM {schema}.ai_chunks WHERE chunk_uid=?1 AND chat_username=?2)"),chunk)?
            && (md.key!="indexed_messages" || query(&format!(
                "SELECT NOT EXISTS(SELECT 1 FROM {schema}.ai_indexed_messages i LEFT JOIN {schema}.ai_chunks a
                  ON i.chunk_uid=a.chunk_uid WHERE i.message_uid=?1 AND a.chat_username IS NOT ?2)"
            ),field(row,"message_uid")?)?)
        }
        "media"=>field(row,"chat_username")?==target && query(
            "SELECT EXISTS(SELECT 1 FROM main.messages WHERE message_uid=?1 AND chat_username=?2)",field(row,"message_uid")?
        )?,
        _=>field(row,"chat_username")?==target
    };
    if !scoped {
        return Err(format!(
            "{}归属不匹配或缺少关联记录，已取消整个导入",
            md.label
        ));
    }
    Ok(())
}

fn upsert(
    c: &Connection,
    schema: &str,
    md: &Module,
    rows: &[Value],
    target: &str,
) -> Result<usize, String> {
    if rows.is_empty() {
        return Ok(0);
    }
    let table = md.table;
    let info = table_info(c, schema, table)?;
    let mut pks: Vec<_> = info.iter().filter(|(_, p)| *p > 0).collect();
    pks.sort_by_key(|(_, p)| *p);
    if pks.is_empty() {
        return Err(format!("缺少{}数据表或主键，导入已撤销", md.label));
    }
    let conflict = pks
        .iter()
        .map(|(k, _)| format!("\"{k}\""))
        .collect::<Vec<_>>()
        .join(",");
    let guard = if info.iter().any(|(k, _)| k == "chat_username") {
        format!(" WHERE \"{table}\".chat_username=excluded.chat_username")
    } else {
        String::new()
    };
    let mut ids = HashSet::new();
    for row in rows {
        verify_owner(c, schema, md, row, target)?;
        let key = pks
            .iter()
            .map(|(col, _)| field(row, col))
            .collect::<Result<Vec<_>, _>>()?;
        if !ids.insert(key) {
            return Err(format!("{}含有重复主键", md.label));
        }
        let cols: Vec<_> = info
            .iter()
            .filter(|(name, _)| row.get(name).is_some())
            .collect();
        let vals = cols
            .iter()
            .map(|(k, _)| from_json(&row[k]))
            .collect::<Result<Vec<_>, _>>()?;
        let names = cols
            .iter()
            .map(|(k, _)| format!("\"{k}\""))
            .collect::<Vec<_>>()
            .join(",");
        let ph = vec!["?"; cols.len()].join(",");
        let updates = cols
            .iter()
            .filter(|(_, pk)| *pk == 0)
            .map(|(k, _)| format!("\"{k}\"=excluded.\"{k}\""))
            .collect::<Vec<_>>()
            .join(",");
        if updates.is_empty() {
            return Err(format!("{}仅含主键，备份不完整", md.label));
        }
        let sql=format!("INSERT INTO {schema}.\"{table}\" ({names}) VALUES ({ph}) ON CONFLICT({conflict}) DO UPDATE SET {updates}{guard}");
        let changed = c
            .prepare_cached(&sql)
            .and_then(|mut s| s.execute(params_from_iter(vals.iter())))
            .map_err(|e| format!("写入{}失败，{e}", md.label))?;
        if changed != 1 {
            return Err(format!("{}主键与其他群组冲突，导入已撤销", md.label));
        }
    }
    Ok(rows.len())
}

fn import_backup(p: &Value, photos: bool, mp: &Path, ap: &Path) -> Result<Value, String> {
    if p["confirm_action"] != true {
        return Err("导入需要明确确认".into());
    }
    let target = group(p)?;
    let backup = parse_backup(p)?;
    let manifest = backup.get("manifest").ok_or("备份缺少清单")?;
    if manifest["app"] != APP || manifest["version"] != 1 {
        return Err("无法识别备份应用或版本".into());
    }
    if field(manifest, "chat_username")? != target {
        return Err("备份群标识与当前群不一致".into());
    }
    let tables = manifest["tables"].as_object().ok_or("缺少表清单")?;
    let data = backup
        .get("data")
        .and_then(Value::as_object)
        .ok_or("备份缺少数据")?;
    if data.len() != tables.len() || data.is_empty() {
        return Err("备份数据表与清单不符".into());
    }
    let mut total = 0;
    for (table, rows) in data {
        if !MODULES.iter().any(|m| m.table == table) {
            return Err("包含不可恢复的数据表".into());
        }
        let rows = rows.as_array().ok_or("备份数据表必须是数组")?;
        total += rows.len();
        if total > MAX_ROWS {
            return Err("备份行数过多".into());
        }
        if tables.get(table).and_then(Value::as_u64) != Some(rows.len() as u64)
            || !rows.iter().all(Value::is_object)
        {
            return Err(format!("{table} 的行数或格式与清单不符"));
        }
    }
    let mods = selected(p, photos)?
        .into_iter()
        .filter(|m| data.contains_key(m.table))
        .collect::<Vec<_>>();
    if mods.is_empty() {
        return Err("没有可导入的模块".into());
    }
    let needed = |db: &str| {
        mods.iter()
            .any(|m| m.db == db && data[m.table].as_array().is_some_and(|a| !a.is_empty()))
    };
    let mem = needed("memory");
    let ai = needed("ai");
    if !mem && !ai {
        return Err("备份中没有可写入的记录".into());
    }
    let mut c = open(if mem { mp } else { ap }, false)?;
    c.pragma_update(None, "foreign_keys", true)
        .map_err(|e| e.to_string())?;
    if mem && ai {
        if !ap.is_file() {
            return Err("未找到记忆数据库".into());
        }
        c.execute(
            "ATTACH DATABASE ?1 AS derived",
            [ap.to_str().ok_or("无效的数据库路径")?],
        )
        .map_err(|e| format!("无法连接记忆数据库，{e}"))?;
    }
    // One transaction covers both stores. A mismatch, invalid BLOB, FK error
    // or conflicting key in a later table rolls back earlier writes as well.
    let tx = c
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(|e| format!("开启导入事务失败，{e}"))?;
    let mut imported = Map::new();
    for md in mods {
        let rows = data[md.table].as_array().ok_or("无效备份表")?;
        let schema = if mem && md.db == "ai" {
            "derived"
        } else {
            "main"
        };
        let n = upsert(&tx, schema, md, rows, &target)?;
        imported.insert(md.key.into(), json!(n));
    }
    tx.commit().map_err(|e| format!("提交事务失败，{e}"))?;
    Ok(
        json!({"ok":true,"chat_username":target,"chat_display_name":chat_name(&target,mp,ap),
        "imported":imported,"message":"已恢复当前群的数据。"}),
    )
}

fn memory_import(p: Value) -> Result<Value, String> {
    import_backup(&p, false, &mem_db(&chat_of(&p)), &ai_db())
}
fn photos_import(p: Value) -> Result<Value, String> {
    import_backup(&p, true, &mem_db(&chat_of(&p)), &ai_db())
}

#[cfg(test)]
mod tests {
    use super::*;
    const ROOM: &str = "one@chatroom";
    fn fixture() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let mp = dir.path().join("memory.sqlite");
        let ap = dir.path().join("ai.sqlite");
        Connection::open(&mp).unwrap().execute_batch("
            CREATE TABLE chats(username TEXT PRIMARY KEY,display_name TEXT,is_group INTEGER NOT NULL,updated_at TEXT NOT NULL);
            CREATE TABLE messages(message_uid TEXT PRIMARY KEY,chat_username TEXT NOT NULL REFERENCES chats(username),server_id INTEGER);
            CREATE TABLE message_media(message_uid TEXT PRIMARY KEY REFERENCES messages(message_uid),chat_username TEXT NOT NULL,media_type TEXT NOT NULL);
            INSERT INTO chats VALUES('one@chatroom','读书会',1,'today'),('two@chatroom','测试群',1,'today');
            INSERT INTO messages VALUES('m1','one@chatroom',9223372036854775411),('m2','two@chatroom',2);
            INSERT INTO message_media VALUES('m1','one@chatroom','image'),('m2','two@chatroom','image');
        ").unwrap();
        let ai = Connection::open(&ap).unwrap();
        ai.execute_batch("
            CREATE TABLE ai_chunks(chunk_uid TEXT PRIMARY KEY,chat_username TEXT NOT NULL);
            CREATE TABLE ai_vectors(chunk_uid TEXT PRIMARY KEY REFERENCES ai_chunks(chunk_uid),vector BLOB NOT NULL);
            CREATE TABLE ai_indexed_messages(message_uid TEXT PRIMARY KEY,chunk_uid TEXT NOT NULL);
            CREATE TABLE image_understanding_cache(cache_key TEXT PRIMARY KEY,chat_username TEXT NOT NULL,summary TEXT);
            CREATE TABLE reply_outbox(outbox_id TEXT PRIMARY KEY,chat_username TEXT NOT NULL);
            INSERT INTO ai_chunks VALUES('c1','one@chatroom'),('c2','two@chatroom');
            INSERT INTO ai_vectors VALUES('c1',x'000102'),('c2',x'040506');
            INSERT INTO ai_indexed_messages VALUES('m1','c1'),('m2','c2');
            INSERT INTO image_understanding_cache VALUES('photo','one@chatroom','原始摘要');
            INSERT INTO reply_outbox VALUES('secret','one@chatroom');
        ").unwrap();
        (dir, mp, ap)
    }
    fn body(backup: &Value) -> Value {
        json!({"chat":ROOM,"confirm_action":true,"backup_json":backup.to_string()})
    }

    #[test]
    fn selections_and_v1_contract() {
        assert_eq!(fmt_bytes(1536), "1.5 KB");
        assert_eq!(
            selected(&json!({"items":"photos,media,photos"}), false)
                .unwrap()
                .len(),
            2
        );
        assert_eq!(selected(&json!({"scope":"full"}), false).unwrap().len(), 11);
        for p in [
            json!({"items":["bogus"]}),
            json!({"scope":"selected","items":[]}),
            json!({"scope":"broken"}),
        ] {
            assert!(selected(&p, false).is_err());
        }
        assert!(group(&json!({"chat":"私聊"})).is_err());
        assert!(from_json(&json!({"__type":"bytes_base64","value":"!!"})).is_err());
        assert!(from_json(&json!(u64::MAX)).is_err());
    }

    #[test]
    fn full_roundtrip_keeps_int64_and_legacy_binary() {
        let (_dir, mp, ap) = fixture();
        let export = export_backup(&json!({"chat":ROOM}), false, &mp, &ap).unwrap();
        let raw = export["json"].as_str().unwrap();
        assert!(raw.contains("9223372036854775411"));
        assert!(!raw.contains("two@chatroom"));
        assert!(!raw.contains("reply_outbox"));
        assert_eq!(
            export["backup"]["data"]["ai_vectors"][0]["vector"],
            json!({"__type":"bytes_base64","value":"AAEC"})
        );
        let m = open(&mp, false).unwrap();
        m.execute_batch("DELETE FROM message_media; DELETE FROM messages; DELETE FROM chats;")
            .unwrap();
        let a = open(&ap, false).unwrap();
        a.execute_batch(
            "DELETE FROM ai_indexed_messages; DELETE FROM ai_vectors; DELETE FROM ai_chunks;",
        )
        .unwrap();
        let r = import_backup(
            &json!({"chat":ROOM,"backup_json":raw,"confirm_action":true}),
            false,
            &mp,
            &ap,
        )
        .unwrap();
        assert_eq!(r["imported"]["media"], 1);
        assert_eq!(r["imported"]["photos"], 1);
        assert_eq!(r["imported"]["indexed_messages"], 1);
        assert_eq!(
            m.query_row("SELECT server_id FROM messages", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            9223372036854775411
        );
        assert_eq!(
            a.query_row("SELECT vector FROM ai_vectors", [], |r| r
                .get::<_, Vec<u8>>(0))
                .unwrap(),
            [0, 1, 2]
        );
    }

    #[test]
    fn old_photo_scope_does_not_restore_other_records() {
        let (_dir, mp, ap) = fixture();
        let photo = export_backup(&json!({"chat":ROOM}), true, &mp, &ap).unwrap();
        assert_eq!(photo["manifest"]["items"], json!(["media", "photos"]));
        let mut backup =
            export_backup(&json!({"chat":ROOM}), false, &mp, &ap).unwrap()["backup"].take();
        backup["data"]["messages"][0]["server_id"] = json!(99);
        backup["data"]["image_understanding_cache"][0]["summary"] = json!("恢复摘要");
        let r = import_backup(&body(&backup), true, &mp, &ap).unwrap();
        assert_eq!(r["imported"], json!({"media":1,"photos":1}));
        assert_eq!(
            open(&mp, true)
                .unwrap()
                .query_row(
                    "SELECT server_id FROM messages WHERE message_uid='m1'",
                    [],
                    |r| r.get::<_, i64>(0)
                )
                .unwrap(),
            9223372036854775411
        );
        assert_eq!(
            open(&ap, true)
                .unwrap()
                .query_row("SELECT summary FROM image_understanding_cache", [], |r| {
                    r.get::<_, String>(0)
                })
                .unwrap(),
            "恢复摘要"
        );
    }

    #[test]
    fn tampering_and_foreign_keys_roll_back_both_stores() {
        let (_dir, mp, ap) = fixture();
        let mut backup =
            export_backup(&json!({"chat":ROOM}), false, &mp, &ap).unwrap()["backup"].take();
        let mut p = body(&backup);
        p["confirm_action"] = json!(false);
        assert!(import_backup(&p, false, &mp, &ap).is_err());
        backup["data"]["messages"][0]["server_id"] = json!(99);
        for (ptr, value) in [
            ("/manifest/chat_username", json!("two@chatroom")),
            ("/manifest/tables/messages", json!(7)),
            ("/data/chats/0/username", json!("two@chatroom")),
            ("/data/message_media/0/message_uid", json!("m2")),
            ("/data/ai_chunks/0/chunk_uid", json!("c2")),
            ("/data/ai_vectors/0/chunk_uid", json!("c2")),
            ("/data/ai_indexed_messages/0/message_uid", json!("m2")),
            (
                "/data/image_understanding_cache/0/chat_username",
                json!("two@chatroom"),
            ),
        ] {
            let mut wrong = backup.clone();
            *wrong.pointer_mut(ptr).unwrap() = value;
            assert!(
                import_backup(&body(&wrong), false, &mp, &ap).is_err(),
                "{ptr}"
            );
        }
        assert_eq!(
            open(&mp, true)
                .unwrap()
                .query_row(
                    "SELECT server_id FROM messages WHERE message_uid='m1'",
                    [],
                    |r| r.get::<_, i64>(0)
                )
                .unwrap(),
            9223372036854775411
        );
        assert_eq!(
            open(&ap, true)
                .unwrap()
                .query_row(
                    "SELECT chunk_uid FROM ai_indexed_messages WHERE message_uid='m2'",
                    [],
                    |r| r.get::<_, String>(0)
                )
                .unwrap(),
            "c2"
        );
    }
}
