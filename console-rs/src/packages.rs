//! 技能包导入/导出：支持 SKILL.md、OpenAPI（JSON/YAML）和 ZIP（Base64）。
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use regex::Regex;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Map, Value};
use std::collections::BTreeSet;
use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

const MAX_FILES: usize = 200;
const MAX_FILE: u64 = 4 << 20;
const MAX_TOTAL: u64 = 16 << 20;
const MAX_DEPTH: usize = 8;
const ALLOWED_EXT: &[&str] = &[
    "md", "markdown", "txt", "json", "yaml", "yml", "csv", "png", "jpg", "jpeg", "gif", "webp",
    "svg",
];

type Files = Vec<(String, Vec<u8>)>;

pub fn transfer(path: &str, payload: &Value) -> Result<Value, String> {
    let root = crate::runtime();
    match path {
        "/api/skills/import" => import_skill(&root, payload),
        "/api/skills/export" => export_skill(&root, payload),
        _ => Err(format!("未知的技能包接口：{path}")),
    }
}

fn rx(cell: &'static OnceLock<Regex>, pat: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pat).expect("内置正则无效"))
}
fn secret_key_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    rx(
        &R,
        r"(?i)(^|[_-])(api_?key|secret|token|password|passwd|cookie|authorization|access_?key|private_?key)$",
    )
}
fn secret_line_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    rx(
        &R,
        r#"(?i)^\s*-?\s*["']?[A-Za-z0-9_-]*?(api_?key|secret|token|password|passwd|cookie|authorization|access_?key|private_?key)["']?\s*[:=]\s*[^\s{\[|>#]"#,
    )
}
fn secret_file_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    rx(
        &R,
        r"(?i)^(credentials?(\..*)?|secrets?(\..*)?|.*\.(pem|key|p12|pfx|jks|keystore)|id_(rsa|dsa|ecdsa|ed25519)(\.pub)?|.*[_-](secrets?|credentials?|tokens?)\.(json|txt|ya?ml))$",
    )
}
fn frontmatter_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    rx(&R, r"(?s)^---\s*\n(.*?)\n---\s*\n?(.*)$")
}
fn token_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    rx(&R, r"[A-Za-z0-9_\-]{3,}|[\x{4e00}-\x{9fa5}]{2,12}")
}

fn db_err(e: rusqlite::Error) -> String {
    format!("数据库错误：{e}")
}
fn io_err(e: std::io::Error) -> String {
    format!("文件操作失败：{e}")
}
fn zip_err(e: zip::result::ZipError) -> String {
    format!("ZIP 处理失败：{e}")
}
fn text(v: &Value, k: &str) -> String {
    v.get(k)
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("")
        .to_string()
}
fn now() -> String {
    chrono::Local::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, false)
}

const SCHEMA: &str = "CREATE TABLE IF NOT EXISTS agent_skills (
        skill_id TEXT PRIMARY KEY, name TEXT NOT NULL, description TEXT NOT NULL DEFAULT '',
        skill_type TEXT NOT NULL DEFAULT 'skill_md', version TEXT NOT NULL DEFAULT '',
        source TEXT NOT NULL DEFAULT '', path TEXT NOT NULL DEFAULT '', enabled INTEGER NOT NULL DEFAULT 0,
        permissions_json TEXT NOT NULL DEFAULT '[]', config_json TEXT NOT NULL DEFAULT '{}',
        triggers_json TEXT NOT NULL DEFAULT '[]', metadata_json TEXT NOT NULL DEFAULT '{}',
        created_at TEXT NOT NULL, updated_at TEXT NOT NULL);";

pub(crate) fn open_db(root: &Path) -> Result<Connection, String> {
    let dir = root.join("ai-memory");
    std::fs::create_dir_all(&dir).map_err(io_err)?;
    let c = Connection::open(dir.join("ai_memory.sqlite")).map_err(db_err)?;
    c.busy_timeout(Duration::from_secs(5)).map_err(db_err)?;
    c.execute_batch(SCHEMA).map_err(db_err)?;
    Ok(c)
}
fn imports_dir(root: &Path) -> PathBuf {
    root.join("agent-console").join("skills").join("imported")
}

/// Preserve case and Unicode for existing IDs. Invalid input cannot alias a
/// different installed skill by truncation or punctuation replacement.
pub(crate) fn valid_id(id: &str) -> Result<&str, String> {
    if id.is_empty()
        || id.chars().count() > 128
        || !id
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_'))
    {
        return Err("技能标识无效".into());
    }
    Ok(id)
}

pub(crate) fn package_dir(root: &Path, raw: &str) -> Result<PathBuf, String> {
    let invalid = "技能路径不在安装目录内";
    let root = root.canonicalize().map_err(|_| invalid)?;
    let path = if let Some(rel) = raw
        .strip_prefix("/app/runtime/")
        .or_else(|| raw.strip_prefix("/runtime/"))
    {
        root.join(rel)
    } else {
        PathBuf::from(raw)
    };
    let path = path.canonicalize().map_err(|_| "技能目录不存在")?;
    let base = root.join("agent-console/skills");
    if !path.is_dir()
        || !["imported", "installed"].iter().any(|kind| {
            let dir = base.join(kind);
            path != dir && path.starts_with(dir)
        })
    {
        return Err(invalid.into());
    }
    Ok(path)
}

pub(crate) fn instructions(root: &Path, raw: &str) -> Result<String, String> {
    let file = package_dir(root, raw)?.join("SKILL.md");
    let meta = file.symlink_metadata().map_err(|_| "技能说明不存在")?;
    if !meta.is_file() || meta.len() > MAX_FILE {
        return Err("无法安全读取技能说明".into());
    }
    let clean = sanitize("SKILL.md", std::fs::read(file).map_err(io_err)?);
    String::from_utf8(clean).map_err(|_| "技能说明须为 UTF-8".into())
}

pub(crate) fn safe_id(raw: &str) -> String {
    let mut out = String::new();
    let mut dash = false;
    for c in raw.trim().chars() {
        if c.is_alphanumeric() || c == '_' {
            out.extend(c.to_lowercase());
            dash = false;
        } else if !dash && !out.is_empty() {
            out.push('-');
            dash = true;
        }
    }
    let s: String = out.trim_matches('-').chars().take(64).collect();
    let s = s.trim_matches('-').to_string();
    const RESERVED: [&str; 6] = ["con", "prn", "aux", "nul", "com1", "lpt1"];
    if s.is_empty() {
        "skill".into()
    } else if RESERVED.contains(&s.as_str()) {
        format!("{s}-skill")
    } else {
        s
    }
}

fn strip_secrets(v: Value) -> Value {
    match v {
        Value::Object(m) => Value::Object(
            m.into_iter()
                .filter(|(k, v)| {
                    !(secret_key_re().is_match(k) && v.as_str().is_some_and(|s| !s.is_empty()))
                })
                .map(|(k, v)| (k, strip_secrets(v)))
                .collect(),
        ),
        Value::Array(a) => Value::Array(a.into_iter().map(strip_secrets).collect()),
        o => o,
    }
}

struct Parsed {
    has_name: bool,
    name: String,
    display_name: String,
    description: String,
    version: String,
    frontmatter: Map<String, Value>,
    body: String,
}

fn parse_skill_md(raw: &str) -> Parsed {
    let mut fm = Map::new();
    let mut body = raw.to_string();
    if raw.starts_with("---") {
        if let Some(c) = frontmatter_re().captures(raw) {
            body = c.get(2).map(|m| m.as_str().to_string()).unwrap_or_default();
            for line in c.get(1).map(|m| m.as_str()).unwrap_or("").lines() {
                if let Some((k, v)) = line.split_once(':') {
                    let k = k.trim();
                    let v = v.trim().trim_matches('"').trim_matches('\'');
                    if !k.is_empty() {
                        fm.insert(k.to_string(), Value::String(v.to_string()));
                    }
                }
            }
        }
    }
    let get = |k: &str| {
        fm.get(k)
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    let raw_name = get("name");
    let name = safe_id(raw_name.as_deref().unwrap_or("skill"));
    Parsed {
        has_name: raw_name.is_some(),
        display_name: get("display_name")
            .or(raw_name)
            .unwrap_or_else(|| name.clone()),
        description: get("description").unwrap_or_default(),
        version: get("version").unwrap_or_default(),
        name,
        body: body.trim().to_string(),
        frontmatter: fm,
    }
}

fn infer_triggers(p: &Parsed) -> Vec<String> {
    const STOP: [&str; 10] = [
        "使用", "支持", "技能", "需要", "默认", "输出", "输入", "触发", "执行", "一个",
    ];
    let text = format!("{}\n{}", p.description, p.body);
    let mut out: Vec<String> = Vec::new();
    for m in token_re().find_iter(&text) {
        let t = m.as_str();
        if STOP.contains(&t) || out.iter().any(|x| x == t) {
            continue;
        }
        out.push(t.to_string());
        if out.len() >= 12 {
            break;
        }
    }
    out
}

fn infer_permissions(p: &Parsed, has_openapi: bool) -> Vec<String> {
    let text = format!("{}\n{}", p.description, p.body).to_lowercase();
    let has = |ws: &[&str]| ws.iter().any(|w| text.contains(w));
    let mut set = BTreeSet::from(["llm"]);
    if has(&["message", "聊天", "群聊", "read_messages", "记忆", "上下文"]) {
        set.insert("read_messages");
    }
    if has_openapi
        || has(&[
            "http", "api", "url", "抓取", "下载", "network", "网页", "文章",
        ])
    {
        set.insert("network");
    }
    if has(&["send_image", "图片", "表情", "斗图", "image"]) {
        set.insert("send_image");
    }
    if has(&["send_text", "回复", "发送文字", "摘要"]) {
        set.insert("send_text");
    }
    set.into_iter().map(String::from).collect()
}

fn build_manifest(files: &[(String, Vec<u8>)], fallback: &str) -> Result<Value, String> {
    let md = files
        .iter()
        .find(|(n, _)| n == "SKILL.md")
        .ok_or("技能包必须包含 SKILL.md")?;
    let raw = std::str::from_utf8(&md.1).map_err(|_| "技能说明须为 UTF-8")?;
    if raw.trim().is_empty() {
        return Err("技能说明不能为空".into());
    }
    let p = parse_skill_md(raw.trim_start_matches('\u{feff}'));
    let id = if p.has_name {
        p.name.clone()
    } else {
        safe_id(fallback)
    };
    let has_openapi = files
        .iter()
        .any(|(n, _)| matches!(n.as_str(), "openapi.json" | "openapi.yaml" | "openapi.yml"));
    let has_dir = |d: &str| files.iter().any(|(n, _)| n.starts_with(&format!("{d}/")));
    let display = if p.has_name {
        p.display_name.clone()
    } else {
        id.clone()
    };
    Ok(json!({
        "skill_id": id,
        "name": display,
        "description": p.description,
        "version": p.version,
        "skill_type": if has_openapi { "openapi" } else { "skill_md" },
        "permissions": infer_permissions(&p, has_openapi),
        "triggers": infer_triggers(&p),
        "metadata": {
            "frontmatter": strip_secrets(Value::Object(p.frontmatter.clone())),
            "has_references": has_dir("references"),
            "has_assets": has_dir("assets"),
            "has_scripts": false,
            "has_openapi": has_openapi,
        },
    }))
}

fn clean_rel(name: &str) -> Result<Option<String>, String> {
    let norm = name.replace('\\', "/");
    if norm.starts_with('/') || norm.contains('\0') || norm.contains(':') {
        return Err(format!("压缩包包含非法路径：{name}"));
    }
    let parts: Vec<&str> = norm
        .split('/')
        .filter(|s| !s.is_empty() && *s != ".")
        .collect();
    if parts
        .iter()
        .any(|p| *p == ".." || p.ends_with([' ', '.']) || p.chars().any(char::is_control))
    {
        return Err(format!("压缩包包含越界路径：{name}"));
    }
    if parts.len() > MAX_DEPTH {
        return Err(format!("目录层级过深：{name}"));
    }
    if parts.is_empty() || parts.iter().any(|p| p.starts_with('.') || *p == "__MACOSX") {
        return Ok(None);
    }
    Ok(Some(parts.join("/")))
}

fn check_allowed(rel: &str) -> Result<(), String> {
    let first = rel.split('/').next().unwrap_or("");
    if first.eq_ignore_ascii_case("scripts") || first.eq_ignore_ascii_case("bin") {
        return Err("技能包不允许包含脚本或可执行文件".into());
    }
    let file = rel.rsplit('/').next().unwrap_or(rel);
    let ok = match file.rsplit_once('.') {
        Some((_, e)) => ALLOWED_EXT.contains(&e.to_ascii_lowercase().as_str()),
        None => matches!(
            file.to_ascii_uppercase().as_str(),
            "LICENSE" | "NOTICE" | "README"
        ),
    };
    if ok {
        Ok(())
    } else {
        Err(format!("不允许的文件类型：{rel}"))
    }
}

fn read_zip(bytes: &[u8]) -> Result<Files, String> {
    let mut ar =
        zip::ZipArchive::new(Cursor::new(bytes)).map_err(|e| format!("ZIP 无法解析：{e}"))?;
    if ar.len() > MAX_FILES * 2 {
        return Err("压缩包文件过多".into());
    }
    let mut raw: Files = Vec::new();
    let mut total = 0u64;
    for i in 0..ar.len() {
        let mut f = ar
            .by_index(i)
            .map_err(|e| format!("ZIP 条目读取失败：{e}"))?;
        let name = f.name().to_string();
        if f.unix_mode().is_some_and(|m| m & 0o170000 == 0o120000) {
            return Err(format!("压缩包不允许包含符号链接：{name}"));
        }
        if f.is_dir() {
            clean_rel(&name)?;
            continue;
        }
        let Some(rel) = clean_rel(&name)? else {
            continue;
        };
        if f.size() > MAX_FILE {
            return Err(format!("单个文件超过 4MB：{rel}"));
        }
        let mut buf = Vec::new();
        f.by_ref()
            .take(MAX_FILE + 1)
            .read_to_end(&mut buf)
            .map_err(io_err)?;
        if buf.len() as u64 > MAX_FILE {
            return Err(format!("单个文件超过 4MB：{rel}"));
        }
        total += buf.len() as u64;
        if total > MAX_TOTAL {
            return Err("技能包解压后超过 16MB".into());
        }
        raw.push((rel, buf));
        if raw.len() > MAX_FILES {
            return Err("压缩包文件过多".into());
        }
    }
    let prefix = if raw.iter().any(|(n, _)| n == "SKILL.md") {
        String::new()
    } else {
        let roots: BTreeSet<&str> = raw
            .iter()
            .filter_map(|(n, _)| n.strip_suffix("/SKILL.md"))
            .filter(|p| !p.contains('/'))
            .collect();
        match roots.len() {
            0 => return Err("技能包必须包含 SKILL.md".into()),
            1 => format!("{}/", roots.iter().next().copied().unwrap_or("")),
            _ => return Err("压缩包包含多个技能，请分别导入".into()),
        }
    };
    let mut files: Files = Vec::new();
    for (n, data) in raw {
        if let Some(rel) = n.strip_prefix(&prefix) {
            check_allowed(rel)?;
            if files.iter().any(|(x, _)| x.eq_ignore_ascii_case(rel)) {
                return Err(format!("压缩包包含重复文件：{rel}"));
            }
            files.push((rel.to_string(), data));
        }
    }
    Ok(files)
}

fn openapi_title(content: &str, yaml: bool) -> Result<String, String> {
    static VER: OnceLock<Regex> = OnceLock::new();
    static TITLE: OnceLock<Regex> = OnceLock::new();
    if content.trim().is_empty() {
        return Err("OpenAPI 内容不能为空".into());
    }
    let title = if yaml {
        if !rx(&VER, r"(?m)^(openapi|swagger)\s*:").is_match(content) {
            return Err("不是有效的 OpenAPI 文档（缺少 openapi/swagger 字段）".into());
        }
        rx(&TITLE, r"(?m)^\s*title:\s*(.+)$")
            .captures(content)
            .and_then(|c| c.get(1))
            .map(|m| m.as_str().trim().trim_matches(&['"', '\''][..]).to_string())
            .unwrap_or_default()
    } else {
        let v: Value =
            serde_json::from_str(content).map_err(|e| format!("OpenAPI JSON 解析失败：{e}"))?;
        if v.get("openapi").or_else(|| v.get("swagger")).is_none() {
            return Err("不是有效的 OpenAPI 文档（缺少 openapi/swagger 字段）".into());
        }
        v.pointer("/info/title")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string()
    };
    Ok(if title.is_empty() {
        "openapi-skill".into()
    } else {
        title
    })
}

fn import_skill(root: &Path, payload: &Value) -> Result<Value, String> {
    let st = text(payload, "source_type");
    let source_type = if st.is_empty() {
        "skill_md".to_string()
    } else {
        st
    };
    let content = payload.get("content").and_then(Value::as_str).unwrap_or("");
    let content = content.strip_prefix('\u{feff}').unwrap_or(content);
    if content.len() as u64 > MAX_TOTAL * 2 {
        return Err("导入内容过大".into());
    }
    let hint = text(payload, "name");
    let fallback = if hint.is_empty() {
        "imported-skill".to_string()
    } else {
        safe_id(&hint)
    };
    let mut config = json!({});
    if content.trim().is_empty() {
        return Err("导入内容不能为空".into());
    }
    let files: Files = match source_type.as_str() {
        "skill_md" | "text" => {
            vec![("SKILL.md".into(), content.as_bytes().to_vec())]
        }
        "openapi" | "openapi_json" | "openapi_yaml" => {
            let yaml = source_type == "openapi_yaml"
                || (source_type == "openapi" && serde_json::from_str::<Value>(content).is_err());
            let title = openapi_title(content, yaml)?;
            let id = safe_id(if hint.is_empty() { &title } else { &hint });
            let md = format!(
                "---\nname: {id}\ndescription: OpenAPI/HTTP 技能：{title}。\n---\n\n# OpenAPI Skill\n\n这是从 OpenAPI/HTTP 描述导入的技能。执行时只能进行已配置的 HTTP 请求，不允许执行本地脚本。\n"
            );
            let spec = if yaml { "openapi.yaml" } else { "openapi.json" };
            vec![
                (spec.into(), content.as_bytes().to_vec()),
                ("SKILL.md".into(), md.into_bytes()),
            ]
        }
        "zip_base64" => {
            let b64: String = content
                .rsplit_once("base64,")
                .map(|(_, b)| b)
                .unwrap_or(content)
                .chars()
                .filter(|c| !c.is_whitespace())
                .collect();
            let bytes = STANDARD
                .decode(b64)
                .map_err(|_| "ZIP Base64 解码失败".to_string())?;
            let files = read_zip(&bytes)?;
            if let Some((_, d)) = files.iter().find(|(n, _)| n == "skill.json") {
                if let Some(c) = serde_json::from_slice::<Value>(d)
                    .ok()
                    .and_then(|v| v.get("config").cloned())
                {
                    if c.is_object() {
                        config = strip_secrets(c);
                    }
                }
            }
            files
        }
        other => return Err(format!("暂不支持的导入类型：{other}")),
    };
    if files
        .iter()
        .any(|(_, content)| content.len() as u64 > MAX_FILE)
    {
        return Err("单个文件不能超过 4MB".into());
    }
    let manifest = build_manifest(&files, &fallback)?;
    install(root, &files, manifest, config)
}

fn write_files(dir: &Path, files: &[(String, Vec<u8>)]) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(io_err)?;
    for (rel, data) in files {
        if rel == "skill.json" {
            continue;
        }
        let p = rel.split('/').fold(dir.to_path_buf(), |acc, c| acc.join(c));
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent).map_err(io_err)?;
        }
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&p)
            .map_err(io_err)?;
        f.write_all(data).map_err(io_err)?;
    }
    Ok(())
}

fn install(
    root: &Path,
    files: &[(String, Vec<u8>)],
    m: Value,
    config: Value,
) -> Result<Value, String> {
    let id = m["skill_id"].as_str().unwrap_or("skill").to_string();
    valid_id(&id)?;
    if crate::skills::builtin(&id) {
        return Err("不能覆盖内置技能，请修改名称".into());
    }
    let conn = open_db(root)?;
    let exists: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM agent_skills WHERE skill_id=?1)",
            [&id],
            |r| r.get(0),
        )
        .map_err(db_err)?;
    let base = imports_dir(root);
    if exists {
        return Err(format!(
            "技能“{id}”已存在，不会覆盖，请先删除或改名后再导入"
        ));
    }
    // Old versions removed only the registry entry. Leave those files
    // untouched when the operator reinstalls a previously removed skill.
    std::fs::create_dir_all(&base).map_err(io_err)?;
    if base.canonicalize().map_err(io_err)?
        != root
            .canonicalize()
            .map_err(io_err)?
            .join("agent-console/skills/imported")
    {
        return Err("技能安装目录无效".into());
    }
    let mut target = base.join(&id);
    if target.exists() {
        target = base.join(format!("{id}-{}", uuid::Uuid::new_v4().simple()));
    }
    let staging = base.join(format!(".staging-{}", uuid::Uuid::new_v4().simple()));
    let res = write_files(&staging, files)
        .and_then(|_| std::fs::rename(&staging, &target).map_err(io_err));
    if let Err(e) = res {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(e);
    }
    let ts = now();
    let s = |k: &str| m[k].as_str().unwrap_or("").to_string();
    let path = target.to_string_lossy().to_string();
    let inserted = conn.execute(
        "INSERT INTO agent_skills (skill_id, name, description, skill_type, version, source, path, enabled,
            permissions_json, config_json, triggers_json, metadata_json, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, 'imported', ?6, 0, ?7, ?8, ?9, ?10, ?11, ?11)",
        params![id, s("name"), s("description"), s("skill_type"), s("version"), path,
            m["permissions"].to_string(), config.to_string(), m["triggers"].to_string(), m["metadata"].to_string(), ts],
    );
    if let Err(e) = inserted {
        let _ = std::fs::remove_dir_all(&target);
        return Err(db_err(e));
    }
    Ok(json!({"ok": true, "skill": {
        "skill_id": id, "name": s("name"), "description": s("description"), "skill_type": s("skill_type"),
        "version": s("version"), "source": "imported", "enabled": false,
        "permissions": m["permissions"], "config": config, "triggers": m["triggers"],
        "metadata": m["metadata"], "created_at": ts, "updated_at": ts,
    }}))
}

fn sanitize(rel: &str, data: Vec<u8>) -> Vec<u8> {
    let ext = rel
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();
    if !matches!(
        ext.as_str(),
        "md" | "markdown" | "txt" | "json" | "yaml" | "yml" | "ini" | "toml" | "cfg" | "conf"
    ) {
        return data;
    }
    let text = match String::from_utf8(data) {
        Ok(t) => t,
        Err(e) => return e.into_bytes(),
    };
    if ext == "json" {
        if let Ok(v) = serde_json::from_str::<Value>(&text) {
            let cleaned = strip_secrets(v.clone());
            if cleaned == v {
                return text.into_bytes();
            }
            return serde_json::to_vec_pretty(&cleaned).unwrap_or_default();
        }
    }
    text.split_inclusive('\n')
        .filter(|l| !secret_line_re().is_match(l))
        .collect::<String>()
        .into_bytes()
}

fn collect(
    dir: &Path,
    prefix: &str,
    depth: usize,
    out: &mut Files,
    total: &mut u64,
) -> Result<(), String> {
    if depth > MAX_DEPTH {
        return Err("技能目录层级过深".into());
    }
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .map_err(io_err)?
        .filter_map(Result::ok)
        .collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let name = e.file_name().to_string_lossy().to_string();
        let ft = e.file_type().map_err(io_err)?;
        if ft.is_symlink()
            || name.starts_with('.')
            || secret_file_re().is_match(&name)
            || (depth == 0 && name == "skill.json")
        {
            continue;
        }
        let rel = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}/{name}")
        };
        if ft.is_dir() {
            collect(&e.path(), &rel, depth + 1, out, total)?;
        } else if ft.is_file() {
            clean_rel(&rel)?;
            check_allowed(&rel)?;
            let len = e.metadata().map_err(io_err)?.len();
            *total += len;
            if len > MAX_FILE || *total > MAX_TOTAL || out.len() >= MAX_FILES {
                return Err("技能包过大，无法导出".into());
            }
            let data = std::fs::read(e.path()).map_err(io_err)?;
            let clean = sanitize(&rel, data);
            out.push((rel, clean));
        }
    }
    Ok(())
}

fn export_skill(root: &Path, payload: &Value) -> Result<Value, String> {
    let raw = text(payload, "skill_id");
    if raw.is_empty() {
        return Err("缺少 skill_id".into());
    }
    let id = valid_id(&raw)?;
    let row = {
        let conn = open_db(root)?;
        let r = conn
            .query_row(
                "SELECT skill_id, name, description, skill_type, version, path, permissions_json, config_json, triggers_json, source
                 FROM agent_skills WHERE skill_id=?1",
                [&id],
                |r| Ok((0..10).map(|i| r.get::<_, String>(i)).collect::<Result<Vec<_>, _>>()),
            )
            .optional()
            .map_err(db_err)?;
        r.transpose().map_err(db_err)?
    };
    let row = row.ok_or("技能不存在")?;
    let mut files: Files = Vec::new();
    if row[9] == "builtin" && crate::skills::builtin(id) {
        // Native builtins no longer have a Python package on disk.
        let doc = format!(
            "---\nname: {id}\ndisplay_name: {}\ndescription: {}\nversion: {}\n---\n\n{}\n",
            row[1], row[2], row[4], row[2]
        );
        files.push(("SKILL.md".into(), doc.into_bytes()));
    } else {
        let dir = package_dir(root, &row[5])?;
        let mut total = 0u64;
        collect(&dir, "", 0, &mut files, &mut total)?;
    }
    if !files.iter().any(|(n, _)| n == "SKILL.md") {
        return Err("技能目录缺少 SKILL.md".into());
    }
    let parse = |s: &str, d: Value| serde_json::from_str::<Value>(s).unwrap_or(d);
    let manifest = json!({
        "format": "wx-agent-skill/1", "skill_id": row[0], "name": row[1], "description": row[2],
        "skill_type": row[3], "version": row[4], "permissions": parse(&row[6], json!([])),
        "config": strip_secrets(parse(&row[7], json!({}))), "triggers": parse(&row[8], json!([])),
    });
    files.push((
        "skill.json".into(),
        serde_json::to_vec_pretty(&manifest).map_err(|e| e.to_string())?,
    ));
    let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let opts = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated)
        .unix_permissions(0o644);
    for (rel, data) in &files {
        w.start_file(format!("{id}/{rel}"), opts).map_err(zip_err)?;
        w.write_all(data).map_err(io_err)?;
    }
    let bytes = w.finish().map_err(zip_err)?.into_inner();
    let tag = uuid::Uuid::new_v4().simple().to_string();
    Ok(json!({
        "ok": true,
        "skill": {"skill_id": row[0], "name": row[1]},
        "filename": format!("{id}-{}.zip", &tag[..8]),
        "files": files.len(),
        "size": bytes.len(),
        "zip_base64": STANDARD.encode(&bytes),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> PathBuf {
        let root =
            std::env::temp_dir().join(format!("wx-skill-test-{}", uuid::Uuid::new_v4().simple()));
        open_db(&root).expect("db");
        root
    }

    fn unzip_all(b64: &str) -> Vec<(String, String)> {
        let bytes = STANDARD.decode(b64).expect("b64");
        let mut ar = zip::ZipArchive::new(Cursor::new(bytes)).expect("zip");
        (0..ar.len())
            .map(|i| {
                let mut f = ar.by_index(i).expect("entry");
                let mut s = String::new();
                f.read_to_string(&mut s).expect("read");
                (f.name().to_string(), s)
            })
            .collect()
    }

    fn zip_of(entries: &[(&str, &str)]) -> String {
        let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (n, d) in entries {
            w.start_file(n.to_string(), zip::write::SimpleFileOptions::default())
                .expect("start");
            w.write_all(d.as_bytes()).expect("write");
        }
        STANDARD.encode(w.finish().expect("finish").into_inner())
    }

    #[test]
    fn markdown_roundtrip_strips_credentials_and_refuses_overwrite() {
        let root = setup();
        let md = "---\nname: Weather Bot\ndescription: 查询天气并回复群聊\nversion: 1.2\napi_key: sk-secret-123\n---\n\n# Weather\n调用 http 接口。\n";
        let r = import_skill(&root, &json!({"source_type": "skill_md", "content": md}))
            .expect("import");
        assert_eq!(r["skill"]["skill_id"], "weather-bot");
        assert!(!r["skill"]["metadata"].to_string().contains("sk-secret-123"));
        assert!(import_skill(&root, &json!({"source_type": "skill_md", "content": md})).is_err());
        let conn = open_db(&root).expect("db");
        conn.execute(
            "UPDATE agent_skills SET config_json=?1 WHERE skill_id='weather-bot'",
            [r#"{"tavily_api_key":"tvly-xyz","max_items":3}"#],
        )
        .expect("update");
        drop(conn);
        let e = export_skill(&root, &json!({"skill_id": "weather-bot"})).expect("export");
        let b64 = e["zip_base64"].as_str().expect("b64").to_string();
        let entries = unzip_all(&b64);
        assert!(entries.iter().any(|(n, _)| n == "weather-bot/SKILL.md"));
        assert!(entries
            .iter()
            .all(|(_, c)| !c.contains("sk-secret-123") && !c.contains("tvly-xyz")));
        let conn = open_db(&root).expect("db");
        conn.execute("DELETE FROM agent_skills", [])
            .expect("delete");
        drop(conn);
        std::fs::remove_dir_all(imports_dir(&root).join("weather-bot")).expect("rm");
        let r2 = import_skill(&root, &json!({"source_type": "zip_base64", "content": b64}))
            .expect("reimport");
        assert_eq!(r2["skill"]["name"], "Weather Bot");
        assert_eq!(r2["skill"]["description"], "查询天气并回复群聊");
        assert_eq!(r2["skill"]["config"]["max_items"], 3);
        assert!(r2["skill"]["config"].get("tavily_api_key").is_none());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn openapi_import_and_export() {
        let root = setup();
        let spec = r#"{"openapi":"3.0.0","info":{"title":"Todo API"},"paths":{}}"#;
        let r = import_skill(
            &root,
            &json!({"source_type": "openapi_json", "content": spec}),
        )
        .expect("import");
        assert_eq!(r["skill"]["skill_id"], "todo-api");
        assert_eq!(r["skill"]["skill_type"], "openapi");
        assert!(r["skill"]["permissions"]
            .as_array()
            .expect("perms")
            .iter()
            .any(|p| p == "network"));
        let e = export_skill(&root, &json!({"skill_id": "todo-api"})).expect("export");
        let entries = unzip_all(e["zip_base64"].as_str().expect("b64"));
        assert!(entries
            .iter()
            .any(|(n, c)| n == "todo-api/openapi.json" && c == spec));
        assert!(import_skill(
            &root,
            &json!({"source_type": "openapi_json", "content": "{}"})
        )
        .is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn unsafe_zip_rejected() {
        let root = setup();
        let md = "---\nname: pkg\n---\n# pkg\n";
        for bad in [
            zip_of(&[("pkg/SKILL.md", md), ("../evil.md", "x")]),
            zip_of(&[("pkg/SKILL.md", md), ("pkg/scripts/run.sh", "rm -rf /")]),
            zip_of(&[("pkg/SKILL.md", md), ("pkg/tool.exe", "MZ")]),
            zip_of(&[("a/SKILL.md", md), ("b/SKILL.md", md)]),
        ] {
            assert!(
                import_skill(&root, &json!({"source_type": "zip_base64", "content": bad})).is_err()
            );
        }
        assert!(!imports_dir(&root).join("pkg").exists());
        assert!(import_skill(&root, &json!({"source_type": "exe", "content": "x"})).is_err());
        assert_eq!(safe_id("../Weather Bot!"), "weather-bot");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn confines_existing_packages_and_supports_old_mounts() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let path = root.join("agent-console/skills/installed/bot");
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(
            path.join("SKILL.md"),
            "---\nname: bot\napi_key: privatefixture\n---\nhello",
        )
        .unwrap();
        let doc = instructions(root, "/app/runtime/agent-console/skills/installed/bot").unwrap();
        assert!(doc.contains("hello") && !doc.contains("privatefixture"));
        assert!(package_dir(root, root.to_str().unwrap()).is_err());
        assert!(package_dir(
            root,
            "/app/runtime/agent-console/skills/installed/bot/../.."
        )
        .is_err());
        assert!(valid_id("bad/id").is_err());
        assert_eq!(valid_id("中英文-Bot").unwrap(), "中英文-Bot");
        assert!(import_skill(root, &json!({"source_type":"skill_md","content":""})).is_err());
        assert!(import_skill(
            root,
            &json!({"source_type":"skill_md","name":"meme-sender","content":"shadow"})
        )
        .is_err());
        assert!(import_skill(
            root,
            &json!({"source_type":"skill_md","name":"中文技能","content":"hello"})
        )
        .is_ok());
        assert!(export_skill(root, &json!({"skill_id":"中文技能"})).is_ok());
    }

    #[test]
    fn builtin_export_uses_docs_not_untrusted_paths() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let db = open_db(root).unwrap();
        db.execute(
            "INSERT INTO agent_skills(skill_id,name,source,path,created_at,updated_at,config_json)
            VALUES ('web-search','搜索','builtin','/not-present','','',?1)",
            [json!({"tavily_api_key":"privatefixture"}).to_string()],
        )
        .unwrap();
        let result = export_skill(root, &json!({"skill_id":"web-search"})).unwrap();
        let entries = unzip_all(result["zip_base64"].as_str().unwrap());
        assert!(entries.iter().any(|(n, _)| n == "web-search/SKILL.md"));
        assert!(entries.iter().all(|(_, s)| !s.contains("privatefixture")));
    }
}
