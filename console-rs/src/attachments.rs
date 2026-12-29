//! Explicit operator actions and a checked attachment to a confirmed reply.
//! Never automatically change the chat or
//! submit a draft after an uncertain result.
use crate::{workspace::revision, App};
use axum::{
    http::{header, StatusCode},
    response::{IntoResponse, Response},
};
use serde_json::{json, Value};
use std::{
    fs,
    io::Write,
    path::{Component, Path},
};

type Output = Result<Value, String>;
pub(crate) async fn text(s: &App, chat: &str, body: &str, member: &str, send: bool) -> Output {
    let _lock = s.write.lock().await;
    let current = s.desktop.snapshot().await?;
    if current["active"] != chat
        || current["verified"] != true
        || current["draft"] != false
        || current["group"] != true
        || current["editable"] != true
    {
        return Err("请在微信中打开正确的目标群并清空草稿".into());
    }
    if body.trim().is_empty() || body.chars().count() > 4000 || body.contains(['\0', '\u{fffc}']) {
        return Err("回复正文不符合要求".into());
    }
    let mut output = if member.is_empty() && send {
        s.desktop
            .send_checked(chat, body, &revision(&current))
            .await?
    } else {
        s.desktop.compose(chat, body, member, send).await?
    };
    if send && output["confirmed"] != true && output["sent"] != true {
        return Err("微信发送结果未确认，请先人工核对会话，切勿重复发送".into());
    }
    output["ok"] = json!(true);
    output["sent"] = json!(send);
    output["sent_confirmed"] = json!(send);
    Ok(output)
}
pub(crate) fn mime(bytes: &[u8]) -> Option<(&'static str, &'static str)> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some(("image/png", "png"))
    } else if bytes.starts_with(&[255, 216, 255]) {
        Some(("image/jpeg", "jpg"))
    } else if bytes.starts_with(b"GIF89a") || bytes.starts_with(b"GIF87a") {
        Some(("image/gif", "gif"))
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        Some(("image/webp", "webp"))
    } else {
        None
    }
}
pub(crate) async fn send_image(s: &App, chat: &str, bytes: &[u8], send: bool) -> Output {
    let _lock = s.write.lock().await;
    image_locked(s, chat, bytes, send, None).await
}
/// Caller holds the workspace write lock. Automatic attachments must still
/// match the exact revision captured at confirmation of the preceding text.
pub(crate) async fn image_locked(
    s: &App,
    chat: &str,
    bytes: &[u8],
    send: bool,
    echo: Option<&str>,
) -> Output {
    let (mime, ext) = mime(bytes)
        .filter(|(_, ext)| *ext != "webp")
        .ok_or("仅支持 PNG、JPG 或 GIF")?;
    if bytes.len() > 8_000_000 {
        return Err("图片太大".into());
    }
    let current = s.desktop.snapshot().await?;
    if echo.is_some_and(|r| r != revision(&current)) || crate::discovery::ambiguous(chat) {
        return Err("会话有变化，已跳过附图".into());
    }
    if current["active"] != chat
        || current["verified"] != true
        || current["draft"] != false
        || current["group"] != true
        || current["editable"] != true
    {
        return Err("请先打开正确的群聊，确保输入框为空".into());
    }
    let name = format!("{}.{}", uuid::Uuid::new_v4(), ext);
    let path = crate::runtime()
        .join("wechat-decrypt/outgoing-reports")
        .join(&name);
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|_| "无法创建图片中转文件")?;
    let result = async {
        file.write_all(bytes).map_err(|_| "图片写入失败")?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(fs::Permissions::from_mode(0o644))
                .map_err(|_| "无法设置图片读取权限")?;
        }
        drop(file);
        crate::native_admin::image_clipboard(&name, mime).await?;
        s.desktop.paste_image(chat, &revision(&current), send).await
    }
    .await;
    let _ = fs::remove_file(&path);
    result
}
fn media_bytes(url: &str) -> Option<Vec<u8>> {
    let path = percent_encoding::percent_decode_str(url)
        .decode_utf8()
        .ok()?;
    if let Some(id) = path.strip_prefix("/api/avatar/") {
        if id.len() > 256 || id.contains(['/', '\\']) {
            return None;
        }
        let p = crate::runtime().join("wechat-decrypt/decrypted/head_image/head_image.db");
        let db =
            rusqlite::Connection::open_with_flags(p, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
                .ok()?;
        return db.query_row("SELECT image_buffer FROM head_image WHERE username=?1 AND length(image_buffer)<=5000000",[id],|r|r.get(0)).ok();
    }
    let name = path
        .strip_prefix("/api/media/")
        .or_else(|| path.strip_prefix("/media/"))?;
    if name.contains('\\')
        || Path::new(name)
            .components()
            .any(|c| !matches!(c, Component::Normal(_)))
    {
        return None;
    }
    if name.starts_with("workspace-gallery/") {
        let f = crate::photos::gallery_path(&crate::runtime(), name)?;
        return (f.metadata().ok()?.len() <= 8_000_000)
            .then(|| fs::read(f).ok())
            .flatten();
    }
    let root = crate::runtime().join("media").canonicalize().ok()?;
    let file = root.join(name).canonicalize().ok()?;
    if !file.starts_with(&root) || !file.is_file() || file.metadata().ok()?.len() > 18_000_000 {
        return None;
    }
    fs::read(file).ok()
}
pub async fn media(path: &str) -> Response {
    let path = path.to_string();
    if let Ok(Some(data)) = tokio::task::spawn_blocking(move || media_bytes(&path)).await {
        if let Some((mime, _)) = mime(&data) {
            return ([(header::CONTENT_TYPE, mime)], data).into_response();
        }
    }
    StatusCode::NOT_FOUND.into_response()
}
