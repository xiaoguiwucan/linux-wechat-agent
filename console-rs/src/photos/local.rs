//! Store manual imports separately from native WeChat captures. Only the
//! latter have an attested group member and can be used for automatic replies.
use super::*;
use base64::{engine::general_purpose::STANDARD, Engine};
use rusqlite::OptionalExtension;
use std::{fs, io::Write, process::Stdio};
use tokio::io::AsyncWriteExt;

pub(crate) fn use_local_ocr(settings: &Value) -> bool {
    match sv(settings, "vision_engine").as_str() {
        "ocr" => true,
        "remote" => false,
        _ if truthy(&settings["use_active_profile"]) || !sv(settings, "profile_id").is_empty() => {
            false
        }
        _ => {
            let base = sv(settings, "base_url");
            let placeholder = "http://host.docker.internal:8080";
            base.is_empty()
                || (base.trim_end_matches('/') == "http://host.docker.internal:8080/v1"
                    && !std::env::var("MODEL_ALLOWED_ORIGINS")
                        .unwrap_or_default()
                        .split(',')
                        .any(|s| s.trim().trim_end_matches('/') == placeholder))
        }
    }
}

// A 4K desktop title can disappear entirely from the resized VLM input.
// Only inspect the local, original top strip for a short visible word.
// Discard the rest of the OCR (paths, account names, keys and document text).
pub(super) fn wide_png(settings: &Value, data: &[u8]) -> bool {
    if settings["local_slot"] != true
        || use_local_ocr(settings)
        || !data.starts_with(b"\x89PNG\r\n\x1a\n")
        || data.len() < 33
    {
        return false;
    }
    let w = u32::from_be_bytes(data[16..20].try_into().unwrap());
    let h = u32::from_be_bytes(data[20..24].try_into().unwrap());
    w >= 1440
        && h >= 640
        && w >= h
        && w.saturating_mul(h) <= 10_000_000
        && u64::from(w)
            >= settings["image_max_edge"]
                .as_u64()
                .unwrap_or(640)
                .saturating_mul(2)
}

fn heading(s: &str) -> Option<String> {
    let line = s.strip_prefix("图片文字 · ")?.lines().next()?;
    let title = line
        .split_whitespace()
        .find(|word| word.chars().filter(|c| c.is_alphabetic()).count() >= 3)?;
    if !(4..=24).contains(&title.len())
        || !title.chars().all(|c| c.is_ascii_alphabetic())
        || !title.starts_with(|c: char| c.is_ascii_uppercase())
        || !title.chars().any(|c| c.is_ascii_lowercase())
    {
        return None;
    }
    Some(title.to_owned())
}
pub(super) async fn screen_heading(settings: &Value, data: &[u8]) -> Option<String> {
    if !wide_png(settings, data) {
        return None;
    }
    let src = data.to_vec();
    let preview = tokio::task::spawn_blocking(move || {
        let img = image::load_from_memory_with_format(&src, image::ImageFormat::Png).ok()?;
        let tile = img.crop_imm(
            0,
            0,
            img.width().min(1120),
            (img.height() / 10).clamp(96, 180),
        );
        let mut out = std::io::Cursor::new(Vec::new());
        tile.write_to(&mut out, image::ImageFormat::Png).ok()?;
        Some(out.into_inner())
    })
    .await
    .ok()??;
    heading(&ocr(&preview).await.ok()?)
}

#[test]
fn only_a_short_heading_is_retained_from_a_downsampled_local_screen() {
    let mut img = vec![0u8; 33];
    img[..8].copy_from_slice(b"\x89PNG\r\n\x1a\n");
    img[16..20].copy_from_slice(&3840_u32.to_be_bytes());
    img[20..24].copy_from_slice(&1920_u32.to_be_bytes());
    let cfg = json!({"local_slot":true,"vision_engine":"remote","image_max_edge":640});
    assert!(wide_png(&cfg, &img));
    assert!(!wide_png(&json!({"local_slot":false}), &img));
    assert_eq!(
        heading("图片文字 · 7 | PaperBox & private_name\n其他内容").as_deref(),
        Some("PaperBox")
    );
    for s in [
        "图片文字 · me@example.org",
        "图片文字 · 192.168.0.1/home",
        "图片文字 · 登录名 PrivateName",
        "图片文字 · Token_abcdef",
        "图片文字 · 123\nExample",
    ] {
        assert_eq!(heading(s), None);
    }
}

pub(crate) async fn ocr(bytes: &[u8]) -> Result<String, String> {
    static JOBS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
    let _permit = JOBS
        .try_acquire()
        .map_err(|_| "本地识别正在运行，请稍后重试")?;
    limits(bytes)?;
    let job = async {
        let mut cmd = tokio::process::Command::new("/usr/bin/tesseract");
        cmd.args(["stdin", "stdout", "-l", "chi_sim+eng", "--psm", "6"])
            .env_clear()
            .env("OMP_THREAD_LIMIT", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        // Restrict resource usage on malformed or extremely dense images.
        #[cfg(target_os = "linux")]
        unsafe {
            cmd.pre_exec(|| {
                let mem = libc::rlimit {
                    rlim_cur: 768 * 1024 * 1024,
                    rlim_max: 768 * 1024 * 1024,
                };
                if libc::setrlimit(libc::RLIMIT_AS, &mem) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let mut child = cmd
            .spawn()
            .map_err(|_| "本机未安装中英文 Tesseract，请使用工作台镜像或配置视觉模型")?;
        let mut input = child.stdin.take().ok_or("无法打开图片输入")?;
        input
            .write_all(bytes)
            .await
            .map_err(|_| "本地识别无法读取图片")?;
        drop(input);
        let output = child
            .wait_with_output()
            .await
            .map_err(|_| "读取本地识别结果失败")?;
        if !output.status.success() {
            return Err("本地 OCR 无法处理这张图片，请检查图片格式与语言包".into());
        }
        let text = String::from_utf8_lossy(&output.stdout);
        let body = trunc(text.trim(), 2048);
        if !body.chars().any(char::is_alphanumeric) {
            return Err("图片中未识别出文字。如需理解画面，请在技能管理配置视觉模型。".into());
        }
        Ok(format!("图片文字 · {body}"))
    };
    tokio::time::timeout(Duration::from_secs(20), job)
        .await
        .map_err(|_| "本地识别超时，请缩小图片后重试")?
}

pub(super) fn limits(bytes: &[u8]) -> Result<(&'static str, &'static str), String> {
    if bytes.len() > 8_000_000 || bytes.len() < 20 {
        return Err("图片为空、不完整或超过 8 MB".into());
    }
    let fmt = crate::attachments::mime(bytes).ok_or("请上传 PNG、JPEG、GIF 或 WebP 图片")?;
    let pair = |b: &[u8]| {
        (
            u16::from_le_bytes([b[0], b[1]]) as u32,
            u16::from_le_bytes([b[2], b[3]]) as u32,
        )
    };
    let size = match fmt.1 {
        "png" if bytes.get(12..16) == Some(b"IHDR") && bytes.len() >= 33 => Some((
            u32::from_be_bytes(bytes[16..20].try_into().unwrap()),
            u32::from_be_bytes(bytes[20..24].try_into().unwrap()),
        )),
        "gif" => Some(pair(&bytes[6..10])),
        "jpg" => {
            let mut i = 2;
            let mut size = None;
            while i + 9 < bytes.len() && bytes[i] == 255 {
                if bytes[i + 1] == 255 {
                    i += 1;
                    continue;
                }
                let n = u16::from_be_bytes([bytes[i + 2], bytes[i + 3]]) as usize;
                if n < 2 || i + 2 + n > bytes.len() {
                    break;
                }
                if matches!(bytes[i+1],0xc0..=0xc3|0xc5..=0xc7|0xc9..=0xcb|0xcd..=0xcf) && n >= 8 {
                    size = Some((
                        u16::from_be_bytes([bytes[i + 7], bytes[i + 8]]) as u32,
                        u16::from_be_bytes([bytes[i + 5], bytes[i + 6]]) as u32,
                    ));
                    break;
                }
                i += 2 + n;
            }
            size
        }
        "webp" if bytes.len() >= 30 => match &bytes[12..16] {
            b"VP8 " => {
                let (w, h) = pair(&bytes[26..]);
                Some((w & 16383, h & 16383))
            }
            b"VP8L" => {
                let raw = u32::from_le_bytes(bytes[21..25].try_into().unwrap());
                Some((1 + (raw & 16383), 1 + ((raw >> 14) & 16383)))
            }
            b"VP8X" => {
                let dim = |b: &[u8]| 1 + u32::from_le_bytes([b[0], b[1], b[2], 0]);
                Some((dim(&bytes[24..]), dim(&bytes[27..])))
            }
            _ => None,
        },
        _ => None,
    };
    if !size.is_some_and(|(w, h)| {
        w > 0 && h > 0 && w <= 16384 && h <= 16384 && w.saturating_mul(h) <= 24_000_000
    }) {
        return Err("图片尺寸无效或超过 2400 万像素".into());
    }
    Ok(fmt)
}

pub(super) fn upload(p: &Value) -> Result<Value, String> {
    let chat = chat_of(p);
    let bytes = STANDARD
        .decode(sv(p, "base64"))
        .map_err(|_| "上传内容编码不正确")?;
    let root = crate::runtime();
    let mut db = Connection::open_with_flags(
        crate::maintenance::source_path(&root, &chat),
        OpenFlags::SQLITE_OPEN_READ_WRITE,
    )
    .map_err(|_| "群组目录尚未就绪")?;
    db.busy_timeout(Duration::from_secs(3)).map_err(db_err)?;
    save(&root, &mut db, &chat, &bytes)
}
fn save(root: &Path, db: &mut Connection, chat: &str, bytes: &[u8]) -> Result<Value, String> {
    persist(root, db, chat, bytes, None, ("", None))
}

pub(super) fn captured(
    chat: &str,
    image: &super::capture::Photo,
    bytes: &[u8],
    rows: (&str, Option<&str>),
) -> Result<Value, String> {
    let root = crate::runtime();
    let mut db = Connection::open_with_flags(
        crate::maintenance::source_path(&root, chat),
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .map_err(|_| "群组目录尚未就绪")?;
    db.busy_timeout(Duration::from_secs(2)).map_err(db_err)?;
    persist(&root, &mut db, chat, bytes, Some(image), rows)
}

// A real-time capture and an independently verified history row have
// different identifiers. Retain the correspondence, not a second image.
pub(super) fn verified_history(
    root: &Path,
    db: &Connection,
    chat: &str,
    uid: &str,
) -> Result<Option<(String, String)>, String> {
    let linked = db.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='workspace_photo_links')",[],|r| r.get::<_,bool>(0)).map_err(db_err)?;
    let id = if linked {
        db.query_row(
            "SELECT message_uid FROM workspace_photo_links WHERE chat=?1 AND history_uid=?2",
            params![chat, uid],
            |r| r.get::<_, String>(0),
        )
        .optional()
        .map_err(db_err)?
    } else {
        None
    };
    let id = id.as_deref().unwrap_or(uid);
    let row = db
        .query_row(
            "SELECT m.sender_display_name,m.content_sha256,mm.media_path FROM messages m
        JOIN message_media mm ON mm.message_uid=m.message_uid AND mm.chat_username=m.chat_username
        WHERE m.chat_username=?1 AND m.message_uid=?2 AND m.source_message_db='wechat_capture'
        AND m.type_label='image' AND mm.media_type='image' AND mm.status='ready'",
            params![chat, id],
            |r| Ok((txt(r, 0), txt(r, 1), txt(r, 2))),
        )
        .optional()
        .map_err(db_err)?;
    let Some((sender, hash, file)) = row else {
        return Ok(None);
    };
    Ok(valid_original(root, &file, &hash).then(|| (id.to_owned(), sender)))
}

fn valid_original(root: &Path, file: &str, hash: &str) -> bool {
    gallery_path(root, file).is_some_and(|p| {
        p.metadata()
            .is_ok_and(|m| (1..=8_000_000).contains(&m.len()))
            && fs::read(p).is_ok_and(|bytes| {
                format!("{:x}", Sha256::digest(&bytes)) == hash && limits(&bytes).is_ok()
            })
    })
}
fn persist(
    root: &Path,
    db: &mut Connection,
    chat: &str,
    bytes: &[u8],
    image: Option<&super::capture::Photo>,
    rows: (&str, Option<&str>),
) -> Result<Value, String> {
    let (mime, ext) = limits(bytes)?;
    let tx = db
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(db_err)?;
    let title:String=tx.query_row("SELECT display_name FROM chats WHERE is_group=1 AND username=? AND username LIKE '%@chatroom' AND display_name<>''",[chat],|r|r.get(0)).map_err(|_|"请重新选择已核验的群组")?;
    let sha = format!("{:x}", Sha256::digest(bytes));
    let uid = match image {
        Some(img) => {
            if img.title != title {
                return Err("群组名称已变化".into());
            }
            img.verify_member(&tx, chat)?;
            img.uid()
        }
        None => format!("upload_{:x}", Sha256::digest(format!("{chat}:{sha}"))),
    };
    let t = now();
    let ts = image.map_or_else(|| chrono::Utc::now().timestamp(), |img| img.seen);
    let n = if let Some(img)=image {
        let history=img.fingerprint.starts_with("history_");
        // Recovery can win the race with live export. A second upload of
        // identical bytes by the same person is still a new message. Only
        // merge a live capture with the original or verified shifted row.
        let history_id = |id:&str| format!("wechat_{}",history::fingerprint(&title,id));
        let primary=history_id(rows.0);
        let shifted=rows.1.map(history_id);
        let prior=tx.query_row("SELECT m.message_uid, m.sender_display_name, m.content_sha256, mm.media_path
            FROM messages m LEFT JOIN message_media mm ON m.message_uid=mm.message_uid AND m.chat_username=mm.chat_username AND mm.status='ready' AND mm.media_type='image'
            WHERE m.chat_username=?1 AND m.source_message_db='wechat_capture' AND m.type_label='image' AND (m.message_uid=?2 OR
            ((?6 OR (m.message_table='gallery_history' AND m.message_uid IN (?7,?8)))
             AND m.content_sha256=?3 AND m.sender_display_name=?4 AND m.create_time BETWEEN ?5-120 AND ?5+120))
            ORDER BY m.message_uid=?2 DESC, ABS(m.create_time-?5),m.message_uid LIMIT 1",params![chat,uid,sha,img.sender,ts,history,primary,shifted],|r|Ok((txt(r,0),txt(r,1),txt(r,2),txt(r,3)))).optional().map_err(db_err)?;
        if let Some((previous,author,hash,file))=prior{
            if author!=img.sender || hash!=sha || !valid_original(root,&file,&hash){
                return Err("已有照片的归属、文件或摘要不一致，未覆盖".into())
            }
            if history && previous!=uid {
                tx.execute_batch("CREATE TABLE IF NOT EXISTS workspace_photo_links (
                    chat TEXT NOT NULL,history_uid TEXT NOT NULL,message_uid TEXT NOT NULL REFERENCES messages(message_uid) ON DELETE CASCADE,
                    PRIMARY KEY(chat,history_uid))").map_err(db_err)?;
                let changed=tx.execute("INSERT INTO workspace_photo_links(chat,history_uid,message_uid) VALUES(?1,?2,?3)
                    ON CONFLICT(chat,history_uid) DO UPDATE SET message_uid=excluded.message_uid
                    WHERE message_uid=excluded.message_uid",params![chat,uid,previous]).map_err(db_err)?;
                if changed!=1{return Err("已有图片映射冲突，未覆盖".into())}
                tx.commit().map_err(db_err)?;
            }
            return Ok(json!({"ok":true,"chat_username":chat,"message_uid":previous,"duplicate":true}));
        }
        let table=if history{"gallery_history"}else{"gallery"};
        tx.execute("INSERT OR IGNORE INTO messages (message_uid,chat_username,chat_display_name,message_table,source_message_db,local_id,base_type,local_type,type_label,create_time,message_content,content_sha256,ingested_at,sender_display_name) VALUES (?1,?2,?3,?10,'wechat_capture',?4,3,3,'image',?7,?8,?5,?6,?9)",params![uid,chat,title,-ts,sha,t,ts,format!("{}:\n[图片]",img.sender),img.sender,table])
    } else {
        tx.execute("INSERT OR IGNORE INTO messages (message_uid,chat_username,chat_display_name,message_table,source_message_db,local_id,base_type,local_type,type_label,create_time,message_content,content_sha256,ingested_at) VALUES (?1,?2,?3,'gallery','upload',?4,3,3,'image',?7,'手动导入的原图',?5,?6)",params![uid,chat,title,-ts,sha,t,ts])
    }.map_err(db_err)?;
    let previous: Option<String> = tx
        .query_row(
            "SELECT media_path FROM message_media WHERE message_uid=?1 AND chat_username=?2",
            params![uid, chat],
            |r| r.get(0),
        )
        .optional()
        .map_err(db_err)?;
    if previous
        .as_ref()
        .is_some_and(|s| gallery_path(root, s).is_some())
    {
        return Ok(json!({"ok":true,"chat_username":chat,"message_uid":uid,"duplicate":true}));
    }
    if n == 0 {
        return Err("已有索引缺少原图，请核对照片备份后恢复".into());
    }
    let dir = root.join("ai-memory/gallery");
    fs::create_dir_all(&dir).map_err(|_| "无法创建照片目录")?;
    if dir.is_symlink() {
        return Err("照片目录不可用".into());
    }
    let name = format!("{}.{}", uuid::Uuid::new_v4(), ext);
    let path = dir.join(&name);
    let relative = format!("workspace-gallery/{name}");
    tx.execute("INSERT INTO message_media(message_uid,chat_username,local_id,media_type,media_path,mime_type,status,updated_at) VALUES (?1,?2,?3,'image',?4,?5,'ready',?6)",params![uid,chat,-ts,relative,mime,t]).map_err(db_err)?;
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts.open(&path).map_err(|_| "照片目录不可写")?;
    let result = f
        .write_all(bytes)
        .and_then(|_| f.sync_all())
        .map_err(|_| "照片保存失败".to_string())
        .and_then(|_| tx.commit().map_err(db_err));
    if let Err(e) = result {
        drop(f);
        let _ = fs::remove_file(path);
        return Err(e);
    }
    Ok(json!({"ok":true,"chat_username":chat,"message_uid":uid,"duplicate":false}))
}
pub(crate) fn gallery_path(root: &Path, name: &str) -> Option<PathBuf> {
    let name = name.strip_prefix("workspace-gallery/")?;
    let (id, ext) = name.split_once('.')?;
    if uuid::Uuid::parse_str(id).ok()?.to_string() != id
        || !matches!(ext, "jpg" | "png" | "gif" | "webp")
    {
        return None;
    }
    let dir = root.join("ai-memory/gallery");
    let path = dir.join(name);
    (!dir.is_symlink() && !path.is_symlink() && path.is_file()).then_some(path)
}

pub(crate) fn stored_image(chat: &str, uid: &str) -> Result<(String, Vec<u8>, String), String> {
    let m = media_by_uid(chat, uid)?
        .filter(|m| m.chat == chat && m.status == "ready")
        .ok_or("该群未找到可用图片")?;
    let path = resolve_file(&[&m.media_path]).ok_or("原图不可用")?;
    if !path.metadata().is_ok_and(|m| m.len() <= 8_000_000) {
        return Err("图片过大".into());
    }
    let bytes = fs::read(path).map_err(|_| "原图读取失败")?;
    Ok((limits(&bytes)?.0.to_owned(), bytes, m.uid))
}
pub(crate) async fn recent_image(
    title: &str,
    sender: &str,
    policy: &Value,
) -> Result<(String, Vec<u8>, String), String> {
    let context = &policy["image_context"];
    let expected = if context.is_object() {
        if context["blocked"] == true
            || context["sender"] != sender
            || sv(context, "uid").is_empty()
        {
            return Err("图片归属不明确".into());
        }
        match capture::followup_claim(title, sender, context) {
            Ok(Some(uid)) => Some(uid),
            _ => {
                // A live tail may still be exporting. Never substitute the
                // current sender's newest picture for an older linked row.
                capture::wait_for_capture(title, sender).await?;
                capture::followup_claim(title, sender, context)?
            }
        }
    } else {
        capture::wait_for_capture(title, sender).await?
    };
    let chat = crate::scope::group_id(title)?;
    if sender.trim().is_empty()
        || chat.is_empty()
        || crate::discovery::ambiguous(title)
        || crate::directory::ambiguous_sender(title, sender)
        || !group_enabled(
            &image_settings(&crate::native_admin::config()?),
            &chat,
            policy,
        )
    {
        return Err("未开启本群图片识别，或无法确认发言者".into());
    }
    let db = mem_db(&chat)?.ok_or("群消息尚未就绪")?;
    let seconds = clamp(policy, "image_window_seconds", 120, 30, 300);
    let now = chrono::Utc::now().timestamp();
    if context.is_object() {
        let id = expected.as_deref().ok_or("图片尚未核验")?;
        if !db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM messages WHERE chat_username=?1
            AND sender_display_name=?2 AND message_uid=?3 AND source_message_db='wechat_capture'
            AND type_label='image' AND (create_time BETWEEN ?4-?5 AND ?4
                OR (?6 AND message_table='gallery_history' AND create_time BETWEEN ?4-?5-120 AND ?4)))",
                params![chat, sender, id, now, seconds,capture::fresh_history(title,sender,context,id,seconds)],
                |r| r.get::<_, bool>(0),
            )
            .map_err(db_err)?
        {
            return Err("配对图片已过期或作者不符".into());
        }
        capture::confirm_context(title, sender, context, id)?;
        let photo = stored_image(&chat, id)?;
        capture::confirm_context(title, sender, context, &photo.2)?;
        if photo.1.len() > capture::max_bytes(policy) {
            return Err("图片超过本群图片大小限制".into());
        }
        return Ok(photo);
    }
    let mut rows = recent_within(&db, &chat, sender, now, seconds)?;
    // A verified live export can share an original saved moments earlier
    // by recovery. Only an exact in-memory live claim admits that one UID.
    if let Some(id) = expected
        .as_ref()
        .filter(|uid| uid.starts_with("wechat_history_"))
    {
        if db.query_row("SELECT EXISTS(SELECT 1 FROM messages WHERE chat_username=?1 AND sender_display_name=?2
            AND message_uid=?3 AND message_table='gallery_history' AND source_message_db='wechat_capture'
            AND create_time BETWEEN ?4-?5 AND ?4)",params![chat,sender,id,now,seconds],|r|r.get::<_,bool>(0)).map_err(db_err)?{
            rows.push(id.clone());
        }
    }
    if rows.len() != 1 {
        return Err(format!("未找到同一发言者 {seconds} 秒内唯一的图片"));
    }
    capture::confirm_selection(title, sender, expected.as_deref(), &rows[0])?;
    let photo = stored_image(&chat, &rows[0])?;
    capture::confirm_selection(title, sender, expected.as_deref(), &photo.2)?;
    if photo.1.len() > capture::max_bytes(policy) {
        return Err("图片超过本群图片大小限制".into());
    }
    Ok(photo)
}

// Compare exact structured identity, never search by a partial nickname or by
// image recency alone. Operator imports have no group sender and are excluded.
#[cfg(test)]
fn recent_candidates(
    db: &Connection,
    chat: &str,
    sender: &str,
    now: i64,
) -> Result<Vec<String>, String> {
    recent_within(db, chat, sender, now, 120)
}
fn recent_within(
    db: &Connection,
    chat: &str,
    sender: &str,
    now: i64,
    seconds: i64,
) -> Result<Vec<String>, String> {
    let sql = if crate::maintenance::is_workspace(chat) {
        "SELECT message_uid FROM messages WHERE chat_username=?1 AND sender_display_name=?2 AND source_message_db IN ('workspace','wechat_capture')
        AND message_table<>'gallery_history' AND type_label='image' AND create_time BETWEEN ?3-?4 AND ?3 ORDER BY create_time DESC LIMIT 2"
    } else {
        "SELECT message_uid FROM messages WHERE chat_username=?1 AND source_message_db<>'upload'
         AND type_label='image' AND instr(message_content,?2||':'||char(10))=1
         AND create_time BETWEEN ?3-?4 AND ?3 ORDER BY create_time DESC LIMIT 2"
    };
    query(db, sql, params![chat, sender, now, seconds], |row| {
        row.get(0)
    })
    .map_err(db_err)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn setup() -> (tempfile::TempDir, Connection, String, String) {
        let root = tempfile::tempdir().unwrap();
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!("../maintenance/projection.sql"))
            .unwrap();
        let a = crate::maintenance::workspace_id("A");
        let b = "import@chatroom".to_string();
        db.execute(
            "INSERT INTO chats(username,display_name,updated_at) VALUES (?1,'A',''),(?2,'B','')",
            params![a, b],
        )
        .unwrap();
        (root, db, a, b)
    }
    #[test]
    fn scoped_originals_are_idempotent_and_never_attributed_to_members() {
        let (root, mut db, a, b) = setup();
        let bytes=STANDARD.decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=").unwrap();
        let first = save(root.path(), &mut db, &a, &bytes).unwrap();
        assert_eq!(first["duplicate"], false);
        assert_eq!(
            save(root.path(), &mut db, &a, &bytes).unwrap()["duplicate"],
            true
        );
        let second = save(root.path(), &mut db, &b, &bytes).unwrap();
        assert_ne!(first["message_uid"], second["message_uid"]);
        assert!(save(root.path(), &mut db, "absent@chatroom", &bytes).is_err());
        assert!(save(root.path(), &mut db, &a, b"invalid").is_err());
        assert_eq!(
            db.query_row("select count(*) from messages", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            2
        );
        let path: String = db
            .query_row(
                "select media_path from message_media where chat_username=?1",
                [&a],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(
            fs::read(gallery_path(root.path(), &path).unwrap()).unwrap(),
            bytes
        );
        assert!(gallery_path(root.path(), "workspace-gallery/../secret").is_none());
        assert!(
            recent_candidates(&db, &a, "A", chrono::Utc::now().timestamp())
                .unwrap()
                .is_empty()
        );
    }
    #[test]
    fn wechat_capture_requires_unique_roster_and_distinct_chat_sender_and_clock() {
        let (root, mut db, a, b) = setup();
        let png=STANDARD.decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=").unwrap();
        let image = super::super::capture::Photo {
            title: "A".into(),
            sender: "人 甲".into(),
            time: "10:21".into(),
            seen: 710,
            fingerprint: "first".into(),
            anchor: String::new(),
        };
        db.execute("INSERT INTO workspace_progress VALUES(?1,0,'',1)", [&a])
            .unwrap();
        db.execute(
            "INSERT INTO chat_members VALUES(?1,'one','人 甲','人 甲'),(?1,'two','人 甲','人 甲')",
            [&a],
        )
        .unwrap();
        let row = ("rc_a", None);
        assert!(persist(root.path(), &mut db, &a, &png, Some(&image), row).is_err());
        db.execute("DELETE FROM chat_members WHERE member_username='two'", [])
            .unwrap();
        assert!(persist(root.path(), &mut db, &b, &png, Some(&image), row).is_err());
        let manual = save(root.path(), &mut db, &a, &png).unwrap();
        let saved = persist(root.path(), &mut db, &a, &png, Some(&image), row).unwrap();
        assert_ne!(manual["message_uid"], saved["message_uid"]);
        assert_eq!(saved["message_uid"], image.uid());
        assert_eq!(
            persist(root.path(), &mut db, &a, &png, Some(&image), row).unwrap()["duplicate"],
            true
        );
        assert_eq!(
            recent_within(&db, &a, "人 甲", 740, 30).unwrap(),
            vec![image.uid()]
        );
        assert!(recent_within(&db, &a, "人 甲", 741, 30).unwrap().is_empty());
        assert!(recent_within(&db, &a, "人", 740, 30).unwrap().is_empty());
        let sql = format!("{MEDIA_SQL} WHERE m.message_uid=?1");
        let item = db.query_row(&sql, [image.uid()], map_media).unwrap();
        assert_eq!(
            build_item(&item, &a, "A", "pending", None, None, "")["sender_name"],
            "人 甲"
        );
        db.execute("UPDATE workspace_progress SET active=0", [])
            .unwrap();
        assert!(image.verify_member(&db, &a).is_err());
    }
    #[test]
    fn historical_photo_does_not_overwrite_a_live_capture_or_enter_live_commands() {
        let (root, mut db, a, _) = setup();
        db.execute("INSERT INTO workspace_progress VALUES(?1,0,'',1)", [&a])
            .unwrap();
        db.execute(
            "INSERT INTO chat_members VALUES(?1,'1','甲','甲'),(?1,'2','乙','乙')",
            [&a],
        )
        .unwrap();
        let png=STANDARD.decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=").unwrap();
        let mut img = super::super::capture::Photo {
            title: "A".into(),
            sender: "甲".into(),
            time: "10:21".into(),
            seen: 710,
            fingerprint: "live".into(),
            anchor: String::new(),
        };
        let one = ("rc_a", None);
        let two = ("rc_b", None);
        let live = persist(root.path(), &mut db, &a, &png, Some(&img), one).unwrap();
        img.fingerprint = history::fingerprint("A", one.0);
        let same = persist(root.path(), &mut db, &a, &png, Some(&img), one).unwrap();
        assert_eq!(same["message_uid"], live["message_uid"]);
        assert_eq!(same["duplicate"], true);
        assert_eq!(
            verified_history(root.path(), &db, &a, &img.uid()).unwrap(),
            Some(("wechat_live".to_owned(), "甲".to_owned()))
        );
        assert!(verified_history(root.path(), &db, "other", &img.uid())
            .unwrap()
            .is_none());
        img.fingerprint = history::fingerprint("A", two.0);
        img.seen = 1200;
        let new = persist(root.path(), &mut db, &a, &png, Some(&img), two).unwrap();
        assert_eq!(new["duplicate"], false);
        assert_eq!(
            persist(root.path(), &mut db, &a, &png, Some(&img), two).unwrap()["duplicate"],
            true
        );
        assert!(recent_within(&db, &a, "甲", 1210, 120).unwrap().is_empty());
        let historical_id = img.uid();
        img.fingerprint = "live_after_history".into();
        let shared = persist(root.path(), &mut db, &a, &png, Some(&img), two).unwrap();
        assert_eq!(shared["duplicate"], true);
        assert_eq!(shared["message_uid"], historical_id);
        let shifted = persist(
            root.path(),
            &mut db,
            &a,
            &png,
            Some(&img),
            ("rc_shifted", Some(two.0)),
        )
        .unwrap();
        assert_eq!(shifted["message_uid"], historical_id);
        img.fingerprint = history::fingerprint("A", two.0);
        img.sender = "乙".into();
        assert!(persist(root.path(), &mut db, &a, &png, Some(&img), two).is_err());
        assert_eq!(
            db.query_row("SELECT COUNT(*) FROM message_media", [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            2
        );
        // A genuine re-send within the old +/-120s window must own a
        // fresh UID, including when the earlier analysis failed.
        for (id, who) in [("rc_c", "甲"), ("rc_d", "甲"), ("rc_e", "乙")] {
            img.seen += 1;
            img.fingerprint = id.to_owned();
            img.sender = who.to_owned();
            let fresh = persist(root.path(), &mut db, &a, &png, Some(&img), (id, None)).unwrap();
            assert_eq!(fresh["message_uid"], img.uid());
            assert_eq!(fresh["duplicate"], false);
            assert_eq!(
                verified_history(root.path(), &db, &a, &img.uid()).unwrap(),
                Some((img.uid(), who.to_owned()))
            );
        }
    }
    #[test]
    fn image_author_timing_and_group_are_all_required() {
        let (_root, db, a, b) = setup();
        for (index, group, who, ts) in [
            (1, &a, "tt", 4),
            (2, &a, "ttt", 209),
            (3, &a, "tt", 220),
            (4, &a, "tt", 221),
            (5, &b, "tt", 219),
        ] {
            db.execute("INSERT INTO messages(message_uid,chat_username,message_table,source_message_db,local_id,create_time,sender_display_name,type_label,message_content,content_sha256,ingested_at)
                VALUES(?1,?2,'records','workspace',?3,?4,?5,'image',?6,'','')",params![index.to_string(),group,index,ts,who,format!("{who}:\n[图片]")]).unwrap();
        }
        assert_eq!(recent_candidates(&db, &a, "tt", 220).unwrap(), vec!["3"]);
        assert_eq!(recent_candidates(&db, &a, "tt", 222).unwrap().len(), 2);
        assert_eq!(recent_candidates(&db, &b, "tt", 220).unwrap(), vec!["5"]);
        assert!(recent_candidates(&db, &b, "t", 220).unwrap().is_empty());
    }
    #[test]
    fn ocr_is_local_only_and_remote_profiles_are_respected() {
        assert!(use_local_ocr(&json!({})));
        assert!(use_local_ocr(
            &json!({"vision_engine":"ocr","profile_id":"any"})
        ));
        assert!(!use_local_ocr(&json!({"use_active_profile":true})));
        assert!(!use_local_ocr(&json!({"vision_engine":"remote"})));
        assert!(!use_local_ocr(
            &json!({"base_url":"https://test.example/api/v1"})
        ));
        let mut oversized = vec![0; 33];
        oversized[..16].copy_from_slice(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR");
        oversized[16..24].fill(255);
        assert!(limits(&oversized).is_err());
    }
}
