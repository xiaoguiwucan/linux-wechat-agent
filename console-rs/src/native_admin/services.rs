//! Restricted Docker operations used by the diagnostics and desktop panels.
//! Actions use fixed container names. A read-only probe also handles Compose gateway aliases.
use super::schedule::Schedule;
use super::{
    configuration::{load_json, patch},
    runtime, text, App, R,
};
use reqwest::{Client, Url};
use serde_json::{json, Value};
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

const DESKTOP: &str = "wechat-selkies";
const BOT: &str = "weclawbot-api";
const IMAGE: &str = "cp0204/weclawbot-api:latest";
const BINARY: &str = "/opt/wechat-controller/wechat-console";
const ERR: &str = "无法访问桌面服务，请核对 Docker 接口和容器状态";
#[cfg(unix)]
fn docker_for(deadline: Duration) -> R<Client> {
    Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .unix_socket("/var/run/docker.sock")
        .timeout(deadline)
        .build()
        .map_err(|_| ERR.into())
}
#[cfg(not(unix))]
fn docker_for(_: Duration) -> R<Client> {
    Err(ERR.into())
}
fn docker() -> R<Client> {
    docker_for(Duration::from_secs(12))
}
async fn call(client: &Client, path: &str, data: Option<Value>) -> R<reqwest::Response> {
    let url = format!("http://localhost{path}");
    let request = match data {
        None => client.get(url),
        Some(v) => client.post(url).json(&v),
    };
    request.send().await.map_err(|_| ERR.into())
}
async fn describe(c: &Client, name: &str) -> R<Option<Value>> {
    let resp = call(c, &format!("/containers/{name}/json"), None).await?;
    if resp.status().as_u16() == 404 {
        return Ok(None);
    }
    if !resp.status().is_success() {
        return Err(ERR.into());
    }
    resp.json().await.map(Some).map_err(|_| ERR.into())
}
fn stdout(bytes: &[u8]) -> R<Vec<u8>> {
    let mut input = bytes;
    let mut out = vec![];
    while !input.is_empty() {
        if input.len() < 8 || !matches!(input[0], 1 | 2) || input[1..4] != [0, 0, 0] {
            return Err(ERR.into());
        }
        let n = u32::from_be_bytes(input[4..8].try_into().unwrap()) as usize;
        if n > input.len() - 8 {
            return Err(ERR.into());
        }
        if input[0] == 1 {
            out.extend_from_slice(&input[8..8 + n]);
        }
        input = &input[8 + n..];
    }
    Ok(out)
}
async fn start_exec(
    c: &Client,
    name: &str,
    user: &str,
    cmd: &[&str],
    detach: bool,
) -> R<reqwest::Response> {
    let body =
        json!({"AttachStdout":!detach,"AttachStderr":!detach,"Tty":false,"Cmd":cmd,"User":user});
    let resp = call(c, &format!("/containers/{name}/exec"), Some(body)).await?;
    if resp.status().as_u16() != 201 {
        return Err("无法在目标容器中执行管理命令".into());
    }
    let created: Value = resp.json().await.map_err(|_| ERR)?;
    let id = text(&created, "Id");
    if id.len() != 64 || !id.bytes().all(|v| v.is_ascii_hexdigit()) {
        return Err(ERR.into());
    }
    let response = call(
        c,
        &format!("/exec/{id}/start"),
        Some(json!({"Detach":detach,"Tty":false})),
    )
    .await?;
    if !response.status().is_success() {
        return Err(ERR.into());
    }
    Ok(response)
}
async fn exec(c: &Client, name: &str, user: &str, cmd: &[&str], detach: bool) -> R<Vec<u8>> {
    let mut response = start_exec(c, name, user, cmd, detach).await?;
    if detach {
        return Ok(vec![]);
    }
    let mut data = vec![];
    while let Some(chunk) = response.chunk().await.map_err(|_| ERR)? {
        if data.len() + chunk.len() > 32768 {
            return Err(ERR.into());
        }
        data.extend_from_slice(&chunk);
    }
    stdout(&data)
}
// Read-only notification bridge. The desktop image already ships the DBus
// and GObject bindings. No shell, arbitrary commands, nicknames or messages
// are accepted here. Limit the lifetime even if the caller disconnects.
pub(crate) async fn feed_stream(groups: &[String]) -> R<reqwest::Response> {
    if groups.is_empty() || groups.len() > 512 {
        return Err(ERR.into());
    }
    let hashes = groups
        .iter()
        .map(|g| crate::store::hash(g))
        .collect::<Vec<_>>()
        .join(",");
    let command = [
        "/usr/bin/timeout",
        "-k",
        "3",
        "180",
        "/usr/bin/python3",
        "-I",
        "-u",
        "-c",
        include_str!("../feed/bridge.py"),
        &hashes,
    ];
    start_exec(
        &docker_for(Duration::from_secs(195))?,
        DESKTOP,
        &desktop_uid()?,
        &command,
        false,
    )
    .await
}
fn desktop_uid() -> R<String> {
    let uid = std::env::var("WECHAT_DESKTOP_UID").unwrap_or_else(|_| "1000".into());
    if uid.starts_with('0')
        || uid.len() > 9
        || uid.is_empty()
        || !uid.bytes().all(|x| x.is_ascii_digit())
    {
        return Err("微信桌面用户配置无效".into());
    }
    Ok(uid)
}
/// The only desktop-side data exported by this fixed command is one bounded
/// image stream. No user-selected paths, contacts or message bodies enter argv.
pub(crate) async fn save_photo(
    pid: u64,
    title: &str,
    sender: &str,
    source: crate::desktop::PhotoSource<'_>,
    limit: usize,
) -> R<Vec<u8>> {
    use crate::desktop::PhotoSource;
    if std::env::var("WORKSPACE_READ_ONLY_TEST").as_deref() == Ok("1") {
        return Err("只读演练不操作微信图片菜单".into());
    }
    if pid == 0 || title.is_empty() || sender.is_empty() || limit > 8_000_000 {
        return Err("照片来源不明确".into());
    }
    let encoded;
    let (stamp, anchor) = match source {
        PhotoSource::Latest { stamp, anchor }
            if !stamp.is_empty()
                && stamp.len() <= 32
                && !stamp.chars().any(char::is_control)
                && (anchor.is_empty()
                    || anchor.len() == 64 && anchor.bytes().all(|b| b.is_ascii_hexdigit()))
                && stamp.contains(':') =>
        {
            (stamp, anchor)
        }
        PhotoSource::History(row)
            if row["rect"]
                .as_array()
                .is_some_and(|a| a.len() == 4 && a.iter().all(Value::is_i64))
                && row.to_string().len() < 512 =>
        {
            encoded = row.to_string();
            ("history", encoded.as_str())
        }
        _ => return Err("照片行校验信息不完整".into()),
    };
    let command = [
        "/usr/bin/timeout",
        "-k",
        "1",
        "7",
        "/usr/bin/python3",
        "-I",
        "-u",
        "-c",
        include_str!("../desktop/original.py"),
        &pid.to_string(),
        &crate::store::hash(title),
        &crate::store::hash(sender),
        stamp,
        anchor,
        &limit.to_string(),
    ];
    let mut response = start_exec(
        &docker_for(Duration::from_secs(10))?,
        DESKTOP,
        &desktop_uid()?,
        &command,
        false,
    )
    .await?;
    let mut data = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| ERR)? {
        if data.len() + chunk.len() > limit + 65536 {
            return Err("微信图片超过本群限制".into());
        }
        data.extend_from_slice(&chunk);
    }
    let payload = stdout(&data)?;
    match payload.as_slice() {
        [b'O', b'K', b'\n', bytes @ ..] if bytes.len() <= limit => Ok(bytes.to_vec()),
        b"changed" => Err("群、作者或图片行已变化，已丢弃".into()),
        b"reflow" => Err("原图位置或邻近消息变化，等待重新核验".into()),
        b"loading" => Err("微信原图仍在加载".into()),
        b"popup" | b"menu" => Err("微信未显示可核验的图片另存为菜单".into()),
        b"dialog" | b"control" => Err("无法核对微信另存为控件".into()),
        b"format" => Err("微信返回了不支持的图片格式".into()),
        b"limit" => Err("图片为空或超过本群限制".into()),
        _ => Err("微信未能导出完整图片，请检查桌面状态".into()),
    }
}

pub(crate) async fn image_clipboard(file: &str, mime: &str) -> R<()> {
    super::schedule::check_image(file, mime)?;
    let uid = desktop_uid()?;
    let raw = exec(
        &docker()?,
        DESKTOP,
        &uid,
        &[BINARY, "desktop-policy", "image-clipboard", file, mime],
        false,
    )
    .await?;
    let v: Value = serde_json::from_slice(&raw).map_err(|_| "微信剪贴板助手未响应")?;
    if v["ok"] != true {
        return Err(v["error"]
            .as_str()
            .unwrap_or("图片未写入微信剪贴板")
            .chars()
            .take(100)
            .collect());
    }
    Ok(())
}
pub(crate) async fn popup(query: &Value) -> R<Value> {
    if !matches!(
        text(query, "kind"),
        "catalog"
            | "placement"
            | "quote"
            | "search"
            | "mention"
            | "chat-info"
            | "roster-more"
            | "roster-scroll"
    ) || query.to_string().len() > 4096
    {
        return Err("无效的弹窗定位请求".into());
    }
    let uid = desktop_uid()?;
    let args = [BINARY, "desktop-popup", &query.to_string()];
    let raw = exec(&docker()?, DESKTOP, &uid, &args, false).await?;
    serde_json::from_slice(&raw).map_err(|_| "桌面弹窗辅助程序未返回有效结果".into())
}
pub(super) async fn desktop(data: Option<&Value>) -> R<Value> {
    let uid = desktop_uid()?;
    let c = docker()?;
    let mut args = vec![BINARY, "desktop-policy"];
    let encoded;
    if let Some(v) = data {
        let checked = Schedule::parse(v)?;
        encoded = json!(checked).to_string();
        args.extend(["apply", &encoded]);
    } else {
        args.push("status");
    }
    let raw = exec(&c, DESKTOP, &uid, &args, false).await?;
    let result: Value = serde_json::from_slice(&raw)
        .map_err(|_| "未收到有效桌面设置，请检查控制器挂载与用户权限")?;
    if result["ok"] != true {
        return Err(result["error"]
            .as_str()
            .unwrap_or(ERR)
            .chars()
            .take(100)
            .collect());
    }
    let checked = Schedule::parse(&result["settings"])?;
    let running = result["running"].as_bool().ok_or(ERR)?;
    Ok(
        json!({"ok":true,"settings":checked,"running":running,"timezone":text(&result,"timezone"),
        "maintenance_window":result["maintenance_window"].as_bool()}),
    )
}
pub(super) async fn guard_context() -> R<(bool, bool)> {
    let state = desktop(None).await?;
    let cfg = &state["settings"];
    let nightly = cfg["nightly_restart"] == true || state["running"] == true;
    // An older helper cannot confirm that it is safe to act during a schedule.
    Ok((
        cfg["auto_login"] == true,
        nightly && state["maintenance_window"] != false,
    ))
}
pub(super) async fn controller(s: &App) -> R<Value> {
    let now = Instant::now();
    let v = s.desktop.snapshot().await?;
    Ok(
        json!({"ok":true,"backend":"pelorus","latency_ms":now.elapsed().as_millis(),
        "controller":{"available":true,"login_window":v["logged_in"]==false,
            "accessibility":{"available":true,"input":v["editable"]==true,"search":v["searching"]==true}}}),
    )
}

fn compose_project(data: &Value) -> Option<&str> {
    let project = data["Config"]["Labels"]["com.docker.compose.project"].as_str()?;
    (!project.is_empty()
        && project.len() <= 100
        && project.as_bytes()[0].is_ascii_alphanumeric()
        && project
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"-_".contains(&b)))
    .then_some(project)
}
fn same_gateway(data: &Value, project: &str) -> bool {
    compose_project(data) == Some(project)
        && data["Config"]["Labels"]["com.docker.compose.service"] == "wechat-gateway"
}
async fn gateway_probe(client: &Client, project: &str) -> R<Option<Value>> {
    let direct = describe(client, "wechat-gateway").await?;
    if project.is_empty() || direct.as_ref().is_some_and(|d| same_gateway(d, project)) {
        return Ok(direct);
    }
    for sep in ['-', '_'] {
        let name = format!("{project}{sep}wechat-gateway{sep}1");
        if let Some(gateway) = describe(client, &name)
            .await?
            .filter(|d| same_gateway(d, project))
        {
            return Ok(Some(gateway));
        }
    }
    Ok(None)
}
#[cfg(test)]
#[test]
fn gateway_probe_scopes_generated_names_to_own_project() {
    let mut d = json!({"Config":{"Labels":{"com.docker.compose.project":"test-agent","com.docker.compose.service":"wechat-gateway"}}});
    assert!(same_gateway(&d, "test-agent"));
    assert!(!same_gateway(&d, "other"));
    d["Config"]["Labels"]["com.docker.compose.service"] = json!("other");
    assert!(!same_gateway(&d, "test-agent"));
    for name in ["", "-test", "a/b", "../", "a?b", "a#b"] {
        d["Config"]["Labels"]["com.docker.compose.project"] = json!(name);
        assert!(compose_project(&d).is_none());
    }
}

pub(super) async fn suite() -> R<Value> {
    let mut project = String::new();
    let c = docker()?;
    let mut list = vec![];
    for (id, name) in [
        (DESKTOP, "微信桌面"),
        ("wechat-workspace", "工作台"),
        ("wechat-memory-sync", "历史同步"),
        ("wechat-ai-memory", "记忆索引"),
        ("wechat-gateway", "访问网关"),
    ] {
        let start = Instant::now();
        let result = if id == "wechat-gateway" {
            gateway_probe(&c, &project).await
        } else {
            describe(&c, id).await
        };
        let available = result.is_ok();
        let data = result.ok().flatten().unwrap_or(Value::Null);
        if id == "wechat-workspace" {
            project = compose_project(&data).unwrap_or_default().to_string();
        }
        let state = &data["State"];
        let running = state["Running"] == true;
        let healthy = running
            && state["Health"]["Status"]
                .as_str()
                .is_none_or(|v| v == "healthy");
        let image = text(&data["Config"], "Image");
        let image = if image
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-._/:@".contains(c))
        {
            image
        } else {
            ""
        };
        let mut probe = json!({"ok":healthy,"latency_ms":start.elapsed().as_millis()});
        if id == "wechat-memory-sync" {
            if let Ok(status) = load_json(&runtime().join("memory/sync_status.json")) {
                if let Some(age) = super::sync_age(&status) {
                    probe["age_seconds"] = json!(age);
                    probe["stale"] = json!(age > 300);
                }
                if status["ok"] == false {
                    probe["ok"] = json!(false);
                }
            }
        }
        list.push(json!({"id":id,"name":name,"health":probe,
            "container":{"available":available,"ok":running,"restart_count":data["RestartCount"],"status":state["Status"],"image":image}}));
    }
    Ok(json!({"ok":true,"services":list}))
}

fn clawdir() -> PathBuf {
    runtime().join("clawbot/config")
}
fn bot_accounts(v: &Value) -> Vec<(String, String)> {
    let entries: Vec<(&str, &Value)> = if let Some(items) = v["bots"].as_array() {
        items.iter().map(|item| ("", item)).collect()
    } else {
        v.as_object()
            .into_iter()
            .flatten()
            .filter(|(_, item)| item.is_object())
            .map(|(k, item)| (k.as_str(), item))
            .collect()
    };
    entries
        .into_iter()
        .filter_map(|(key, row)| {
            let id = ["bot_id", "id", "user_id", "to_user_id"]
                .into_iter()
                .map(|f| text(row, f))
                .find(|x| !x.is_empty())
                .unwrap_or(key)
                .trim();
            let token = ["api_token", "token", "access_token"]
                .into_iter()
                .map(|f| text(row, f))
                .find(|x| !x.is_empty())
                .unwrap_or("")
                .trim();
            if id.is_empty()
                || id.len() > 200
                || id == token
                || matches!(id, "." | "..")
                || id.chars().any(char::is_control)
            {
                return None;
            }
            Some((id.to_owned(), token.to_owned()))
        })
        .collect()
}
fn accounts() -> Vec<(String, String)> {
    load_json(&clawdir().join("auth.json"))
        .map(|v| bot_accounts(&v))
        .unwrap_or_default()
}
fn qr(text: &str) -> String {
    let ansi = regex::Regex::new(r"\x1b\[[0-9;]*m").expect("valid terminal color expression");
    let clean = ansi.replace_all(text, "");
    let lines: Vec<_> = clean
        .lines()
        .filter(|line| {
            (12..=240).contains(&line.chars().count())
                && !line.trim().is_empty()
                && line.chars().all(|c| " ▀▄█░▒▓■□⬛⬜".contains(c))
        })
        .collect();
    lines[lines.len().saturating_sub(120)..].join("\n")
}
fn login_log() -> Value {
    use std::io::{Read, Seek, SeekFrom};
    let path = clawdir().join("wechatagent-login.log");
    if !path.symlink_metadata().is_ok_and(|m| m.is_file()) {
        return json!({"exists":false,"text":""});
    }
    let Ok(mut f) = std::fs::File::open(path) else {
        return json!({"exists":false,"text":""});
    };
    let Ok(info) = f.metadata() else {
        return json!({"exists":false,"text":""});
    };
    let mut bytes = vec![];
    let _ = f.seek(SeekFrom::Start(info.len().saturating_sub(48000)));
    let _ = f.take(48000).read_to_end(&mut bytes);
    let updated = info
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|t| t.as_secs())
        .unwrap_or(0);
    json!({"exists":true,"text":qr(&String::from_utf8_lossy(&bytes)),"updated_at":updated})
}
async fn claw_status(c: &Client) -> R<Value> {
    let data = describe(c, BOT).await?;
    let running = data.as_ref().is_some_and(|v| v["State"]["Running"] == true);
    let bots = accounts()
        .iter()
        .map(|(id, token)| json!({"bot_id":id,"api_token_configured":!token.is_empty()}))
        .collect::<Vec<_>>();
    Ok(
        json!({"ok":true,"clawbot":{"exists":data.is_some(),"running":running,
        "port":26322,"bots":bots,"bot_count":bots.len(),"login_log":login_log()}}),
    )
}
async fn start_bot(c: &Client) -> R<()> {
    if describe(c, BOT).await?.is_none() {
        let own = describe(c, "wechat-workspace")
            .await?
            .ok_or("未识别工作台挂载")?;
        let source = own["Mounts"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|m| m["Destination"] == "/runtime/clawbot" || m["Destination"] == "/runtime")
            .ok_or("找不到通知配置挂载")?;
        let mut root = PathBuf::from(text(source, "Source"));
        if !root.is_absolute() || root.to_string_lossy().contains(':') {
            return Err("通知挂载无效".into());
        }
        if source["Destination"] == "/runtime" {
            root.push("clawbot");
        }
        root.push("config");
        std::fs::create_dir_all(clawdir()).map_err(|_| "请挂载可写的通知目录")?;
        let network = own["NetworkSettings"]["Networks"]
            .as_object()
            .and_then(|m| {
                m.keys()
                    .find(|key| !matches!(key.as_str(), "bridge" | "none" | "host"))
            })
            .ok_or("通知容器需要工作台所在的专用 Docker 网络")?;
        let body = json!({"Image":IMAGE,"ExposedPorts":{"26322/tcp":{}},"HostConfig":{
            "Binds":[format!("{}:/app/config",root.display())],
            "NetworkMode":network,
            "RestartPolicy":{"Name":"unless-stopped"}}});
        let result = call(c, "/containers/create?name=weclawbot-api", Some(body)).await?;
        if !result.status().is_success() {
            return Err("无法创建通知容器，请确认已安装所需镜像".into());
        }
    }
    let started = call(c, "/containers/weclawbot-api/start", Some(json!({}))).await?;
    if !started.status().is_success() && started.status().as_u16() != 304 {
        return Err("通知容器启动失败".into());
    }
    Ok(())
}
pub(super) async fn claw(op: &str, v: &Value) -> R<Value> {
    let c = docker()?;
    match op {
        "apply" => {
            let id = text(v, "bot_id");
            let matches: Vec<_> = accounts()
                .into_iter()
                .filter(|(key, _)| key == id)
                .collect();
            if matches.len() != 1 || matches[0].1.is_empty() {
                return Err("请选择有效且唯一的通知账号".into());
            }
            let bot = describe(&c, BOT).await?.ok_or("请先启动通知容器")?;
            let own = describe(&c, "wechat-workspace")
                .await?
                .ok_or("请核对工作台网络")?;
            let shared = bot["NetworkSettings"]["Networks"]
                .as_object()
                .is_some_and(|m| {
                    m.keys().any(|name| {
                        !matches!(name.as_str(), "bridge" | "none" | "host")
                            && own["NetworkSettings"]["Networks"].get(name).is_some()
                    })
                });
            let mut url = Url::parse(if shared {
                "http://weclawbot-api:26322/"
            } else {
                "http://host.docker.internal:26322/"
            })
            .unwrap();
            url.path_segments_mut()
                .unwrap()
                .push("bots")
                .push(id)
                .push("messages");
            let cfg = patch(
                &json!({"login_guard":{"notify_enabled":true,"notify_channel":"clawbot_http",
                "notify_webhook_url":url.as_str(),"notify_target":id,"notify_token":matches[0].1}}),
            )?;
            return Ok(json!({"ok":true,"config":cfg,"bot_id":id}));
        }
        "start" | "login" => {
            start_bot(&c).await?;
            if op == "login" {
                // Fixed invocation only. No user data or token is passed to a shell.
                exec(&c,BOT,"",&["/bin/sh","-c","umask 077; printf '/login\\n' | bot >/app/config/wechatagent-login.log 2>&1"],true).await?;
            }
        }
        "status" => {}
        _ => return Err("未知通知操作".into()),
    }
    claw_status(&c).await
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn docker_demux_ignores_stderr_and_rejects_partial_frames() {
        let bytes = b"\x02\0\0\0\0\0\0\x03bad\x01\0\0\0\0\0\0\x02ok";
        assert_eq!(stdout(bytes).unwrap(), b"ok");
        assert!(stdout(&bytes[..bytes.len() - 1]).is_err());
    }
    #[test]
    fn never_disclose_bot_secrets_or_login_links() {
        assert_eq!(
            qr("https://example.invalid/secret\n█▀█▄ ▀█▄▀ ▄█▄▀█\ntoken=bad"),
            "█▀█▄ ▀█▄▀ ▄█▄▀█"
        );
        let b = bot_accounts(
            &json!({"bots":[{"id":"one","token":"hidden"},{"id":"two","token":"two"}]}),
        );
        assert_eq!(b, vec![("one".to_string(), "hidden".to_string())]);
    }
}
