//! Historical captures never enter live turn resolution. An accessibility row
//! alone does not identify its author. Require independent evidence or an
//! explicit operator confirmation bound to the exact currently visible row.
use super::*;
use capture::Photo;
use std::sync::Arc;
type R<T> = Result<T, String>;

fn image_row(row: &Value) -> bool {
    row["image_candidate"] == true
        && row["own"] != true
        && row.get("quoted_target").is_none()
        && matches!(
            row["text"].as_str(),
            Some("图片" | "Image" | "[图片]" | "[Image]")
        )
}
fn token(frame: &Value, index: usize) -> String {
    crate::store::hash(
        &json!([
            "photo-confirm-v1",
            frame["window_id"],
            frame["active"],
            frame["members"],
            frame["messages"],
            index
        ])
        .to_string(),
    )
}
fn valid_uid(id: &str) -> bool {
    id.strip_prefix("rc_").is_some_and(|s| {
        s.len() == 64
            && s.bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    })
}
pub(super) fn fingerprint(title: &str, id: &str) -> String {
    format!(
        "history_{}",
        crate::store::hash(&json!([title, id]).to_string())
    )
}
fn verify_frame(frame: &Value, title: &str) -> R<()> {
    if !capture::available(frame)
        || frame["active"] != title
        || frame["window_id"].as_u64().is_none()
    {
        return Err("请在微信打开目标群，保持图片可见并关闭弹窗，保留原有草稿".into());
    }
    Ok(())
}
async fn context(app: &crate::App, query: &Value) -> R<(String, String, Value)> {
    let input = chat_of(query);
    let title = if crate::maintenance::is_workspace(&input) {
        title_for(&input)?
    } else {
        input
    };
    if title.is_empty() || crate::discovery::ambiguous(&title) {
        return Err("请选择唯一的群名".into());
    }
    let chat = crate::scope::group_id(&title)?;
    if chat != crate::maintenance::workspace_id(&title) {
        return Err("请先同步该群到工作台群目录".into());
    }
    let rule = app
        .store
        .for_chat(&title)
        .await?
        .filter(capture::enabled)
        .ok_or("请先启用本群图片采集")?;
    let cfg = crate::policy::merged(app, &title, &rule.policy).await?;
    crate::policy::available(&cfg)?;
    if cfg["enabled"] != true {
        return Err("本群已关闭".into());
    }
    let frame = app.desktop.room_snapshot(&title).await?;
    verify_frame(&frame, &title)?;
    Ok((chat, title, frame))
}
// Return only verified local originals. A recovery ledger row, a preview,
// or a dangling index on its own cannot prove an image has been stored.
pub(crate) fn history_stored(title: &str, uid: &str, sender: &str) -> bool {
    if !valid_uid(uid) || sender.trim().is_empty() || title.trim().is_empty() {
        return false;
    }
    let chat = crate::maintenance::workspace_id(title);
    let Ok(Some(db)) = mem_db(&chat) else {
        return false;
    };
    let key = format!("wechat_{}", fingerprint(title, uid));
    local::verified_history(&crate::runtime(), &db, &chat, &key)
        .is_ok_and(|v| v.is_some_and(|(_, author)| author == sender))
}
pub(super) async fn candidates(app: &crate::App, q: &Value) -> R<Value> {
    let (chat, title, frame) = context(app, q).await?;
    let rule = app.store.for_chat(&title).await?.ok_or("找不到本群设置")?;
    let linked = crate::recovery::linked_photo(app, &rule, &frame).await?;
    let db = mem_db(&chat)?.ok_or("群索引暂不可用")?;
    let members=query(&db,"SELECT display_name FROM chat_members m JOIN workspace_progress p ON p.chat=m.chat_username WHERE chat_username=?1 AND p.active=1 AND display_name<>'' AND display_name<>?2 GROUP BY display_name HAVING COUNT(*)=1 ORDER BY display_name",params![chat,rule.self_name],|r|r.get::<_,String>(0)).map_err(db_err)?;
    let rows = frame["messages"].as_array().ok_or("未读取到聊天记录")?;
    let mut result = vec![];
    for (index, row) in rows.iter().enumerate().filter(|(_, row)| image_row(row)) {
        let Some(id) = crate::recovery::image_uid(&frame, index).filter(|v| valid_uid(v)) else {
            continue;
        };
        let prior = linked.as_ref().filter(|(i, ..)| *i == index);
        let id = prior.map_or(&id, |(_, key, ..)| key);
        let uid = format!("wechat_{}", fingerprint(&title, id));
        let author =
            local::verified_history(&crate::runtime(), &db, &chat, &uid)?.map(|(_, author)| author);
        let clock = sv(row, "time");
        let suggestion = prior
            .map(|(_, _, _, at, _)| *at)
            .or_else(|| crate::recovery::clock(&clock, chrono::Utc::now().timestamp()));
        let excerpt = |i: usize| {
            rows.get(i)
                .map(|v| trunc(&sv(v, "text"), 48))
                .unwrap_or_default()
        };
        result.push(json!({"index":index,"time":clock,"needs_time":true,"suggested_timestamp":suggestion,
            "previous":index.checked_sub(1).map(excerpt).unwrap_or_default(),"next":excerpt(index+1),
            "token":token(&frame,index),"sender":author.as_deref().unwrap_or_else(||row["sender"].as_str().unwrap_or_default()),
            "captured":author.is_some()}));
    }
    Ok(
        json!({"ok":true,"chat_username":chat,"chat_display_name":title,"members":members,"items":result}),
    )
}

struct Evidence {
    index: usize,
    uid: String,
    sender: String,
    at: i64,
    origin: &'static str,
}
fn from_record(frame: &Value, entry: &Value) -> Option<Evidence> {
    if entry["chat"] != frame["active"]
        || !(entry["status"] == "recovered"
            || (entry["status"] == "review" && entry["eligible"] == true))
        || entry["kind"] != "image"
    {
        return None;
    }
    let index = usize::try_from(entry["index"].as_u64()?).ok()?;
    let row = frame["messages"].as_array()?.get(index)?;
    let uid = sv(entry, "uid");
    let sender = sv(entry, "sender");
    let prior = entry["author_evidence"] == "preview_tail"
        && entry["eligible"] == true
        && crate::recovery::former_tail(frame, &uid, entry["timestamp"].as_i64()?, &sender)
            == Some(index);
    if sender.is_empty()
        || !valid_uid(&uid)
        || !image_row(row)
        || (!prior && crate::recovery::image_uid(frame, index)? != uid)
    {
        return None;
    }
    let origin = match (
        entry["source"].as_str()?,
        entry["author_evidence"].as_str()?,
    ) {
        ("pelorus", "preview_tail")
            if prior
                || (row["sender"] == sender
                    && index + 1 == frame["messages"].as_array()?.len()) =>
        {
            "preview_tail"
        }
        ("archive", "archive_member") => "archive_member",
        ("native_history", "native_history") => "native_history",
        _ => return None,
    };
    Some(Evidence {
        index,
        uid,
        sender,
        at: entry["timestamp"].as_i64()?,
        origin,
    })
}
fn validate(frame: &Value, e: &Evidence, now: i64) -> R<()> {
    let row = frame["messages"]
        .as_array()
        .and_then(|r| r.get(e.index))
        .ok_or("消息位置已失效")?;
    if !valid_uid(&e.uid)
        || !image_row(row)
        || e.at <= 0
        || e.at > now + 30
        || e.sender.is_empty()
        || e.sender.chars().any(char::is_control)
        || !sv(row, "sender").is_empty() && row["sender"] != e.sender
    {
        return Err("图片、时间或作者证据不一致，未采集".into());
    }
    Ok(())
}
async fn recheck(
    app: &crate::App,
    rule: &crate::store::Rule,
    image: &Photo,
    chat: &str,
    e: &Evidence,
) -> R<()> {
    let current = app
        .store
        .for_chat(&image.title)
        .await?
        .ok_or("该群已移除")?;
    if json!(rule) != json!(current) || crate::scope::group_id(&image.title)? != chat {
        return Err("核验期间设置已变化，未保存".into());
    }
    capture::authorize(&app.models.settings()?, &current, image)?;
    let check_id = e.uid.clone();
    let check_chat = image.title.clone();
    let check_sender = e.sender.clone();
    if app
        .store
        .run(move |db| {
            db.query_row(
                "SELECT EXISTS(SELECT 1 FROM recovery_items WHERE uid=?1 AND
            (kind<>'image' OR chat<>?2 OR (sender<>'' AND sender<>?3)))",
                params![check_id, check_chat, check_sender],
                |r| r.get::<_, bool>(0),
            )
        })
        .await?
    {
        return Err("该条记录已有不同的作者或群标识，未采集".into());
    }
    let db = mem_db(chat)?.ok_or("群索引暂不可用")?;
    image.verify_member(&db, chat)
}

// Leave scheduler writes available while Desktop holds the exclusive
// input lease. Reacquire before the final permission check and persist.
async fn export<'a>(
    lock: &'a tokio::sync::Mutex<()>,
    frame: &Value,
    title: &str,
    check: impl std::future::Future<Output = R<()>>,
    save: impl std::future::Future<Output = R<Vec<u8>>>,
) -> R<Option<(tokio::sync::MutexGuard<'a, ()>, Vec<u8>)>> {
    let Ok(guard) = lock.try_lock() else {
        return Ok(None);
    };
    if frame["desktop_read_only"] == true || capture::busy(title) {
        return Ok(None);
    }
    check.await?;
    drop(guard);
    let bytes = save.await?;
    Ok(Some((lock.lock().await, bytes)))
}

// None means admission failed due to desktop contention. Only this
// outcome can be retried automatically, always with fresh window evidence.
async fn ingest(app: &Arc<crate::App>, frame: &Value, e: Evidence) -> R<Option<Value>> {
    if std::env::var("WORKSPACE_READ_ONLY_TEST").as_deref() == Ok("1") {
        return Err("只读演练不操作微信，也不写入照片库".into());
    }
    let title = sv(frame, "active");
    verify_frame(frame, &title)?;
    validate(frame, &e, chrono::Utc::now().timestamp())?;
    let chat = crate::scope::group_id(&title)?;
    if chat != crate::maintenance::workspace_id(&title) {
        return Err("当前群无法绑定工作台索引".into());
    }
    let rule = app.store.for_chat(&title).await?.ok_or("未配置该群")?;
    if rule.policy["recovery_enabled"] == false {
        return Err("本群未开启历史补收".into());
    }
    let image = Photo {
        title: title.clone(),
        sender: e.sender.clone(),
        seen: e.at,
        time: sv(&frame["messages"][e.index], "time"),
        fingerprint: fingerprint(&title, &e.uid),
        anchor: String::new(),
    };
    let known = {
        let db = mem_db(&chat)?.ok_or("群索引暂不可用")?;
        local::verified_history(&crate::runtime(), &db, &chat, &image.uid())?
    };
    let mut result = if let Some((uid, author)) = known {
        recheck(app, &rule, &image, &chat, &e).await?;
        if author != image.sender {
            return Err("该图片已有其他归属，未覆盖".into());
        }
        json!({"ok":true,"duplicate":true,"message_uid":uid})
    } else {
        // Let live capture and replies take priority. In particular, never
        // enqueue a recovery click behind an active desktop interaction.
        let Some((_commit, bytes)) = export(
            &app.write,
            frame,
            &title,
            recheck(app, &rule, &image, &chat, &e),
            app.desktop.capture_history(
                &title,
                &image.sender,
                frame,
                e.index,
                capture::max_bytes(&rule.policy),
            ),
        )
        .await?
        else {
            return Ok(None);
        };
        recheck(app, &rule, &image, &chat, &e).await?;
        local::captured(&chat, &image, &bytes, (&e.uid, None))?
    };
    // This write follows (and never anticipates) the photo commit. Retry
    // ledger confirmation even if an earlier attempt already stored the file.
    if crate::recovery::confirm_image(app, &title, &e.uid, &e.sender, e.origin, e.at)
        .await
        .is_err()
    {
        result["warning"] = json!("原图已保存，历史补收记录暂未更新");
    }
    if result["duplicate"] == true {
        result["analysis_status"] = json!("existing");
        return Ok(Some(result));
    }
    let analyze = group_enabled(
        &image_settings(&crate::native_admin::config()?),
        &chat,
        &rule.policy,
    );
    result["analysis_status"] = if analyze {
        let shared = app.clone();
        tokio::spawn(async move {
            if let Ok(_permit) = capture::JOBS.try_acquire() {
                let _ = capture::analyze_new(&shared, &chat, &image).await;
            }
        });
        json!("pending")
    } else {
        json!("disabled")
    };
    Ok(Some(result))
}

pub(super) async fn confirm(app: &Arc<crate::App>, p: &Value) -> R<Value> {
    if p["confirmed"] != true {
        return Err("请先在微信中确认图片作者和发送时间".into());
    }
    let (_, _, frame) = context(app, p).await?;
    let requested = sv(p, "token");
    let index = frame["messages"]
        .as_array()
        .and_then(|rows| {
            rows.iter()
                .enumerate()
                .position(|(i, row)| image_row(row) && token(&frame, i) == requested)
        })
        .ok_or("可见记录已变化，请刷新后重新核对")?;
    let mut uid = crate::recovery::image_uid(&frame, index).ok_or("无法定位该条历史记录")?;
    let rule = app
        .store
        .for_chat(&sv(&frame, "active"))
        .await?
        .ok_or("本群规则不可用")?;
    if let Some((_, key, sender, at, _)) = crate::recovery::linked_photo(app, &rule, &frame)
        .await?
        .filter(|(i, ..)| *i == index)
    {
        if p["sender"] != sender || p["timestamp"] != at {
            return Err("与原始会话预览的时间或作者不符，请核对".into());
        }
        uid = key;
    }
    let evidence = Evidence {
        index,
        uid,
        origin: "manual",
        sender: sv(p, "sender"),
        at: p["timestamp"].as_i64().ok_or("请确认该图的实际发送时间")?,
    };
    ingest(app, &frame, evidence)
        .await?
        .ok_or_else(|| "微信正在处理消息，请稍后重试".into())
}

pub(crate) async fn backfill(app: &Arc<crate::App>, frame: &Value, entries: &[Value]) -> R<Value> {
    let mut captured = Vec::new();
    let mut duplicates = Vec::new();
    let mut pending = Vec::new();
    let mut failed = 0u32;
    let mut last_error = String::new();
    let mut retryable = false;
    for e in entries.iter().filter(|e| e["kind"] == "image") {
        let uid = sv(e, "uid");
        let Some(evidence) = from_record(frame, e) else {
            pending.push(uid);
            continue;
        };
        if retryable || !captured.is_empty() {
            pending.push(uid);
            continue;
        }
        match ingest(app, frame, evidence).await {
            Ok(None) => {
                retryable = true;
                pending.push(uid);
                last_error = "微信正在处理消息，请稍后重试".to_owned();
            }
            Ok(Some(v)) => {
                if let Some(warning) = v["warning"].as_str() {
                    last_error = warning.to_owned();
                }
                if v["duplicate"] == true {
                    duplicates.push(uid);
                } else {
                    captured.push(uid);
                }
            }
            Err(err) => {
                failed += 1;
                last_error = err;
            }
        }
    }
    Ok(
        json!({"captured":captured.len(),"duplicates":duplicates.len(),"pending":pending.len(),
        "failed":failed,"last_error":last_error,"retryable":retryable,
        "captured_uids":captured,"duplicate_uids":duplicates,"pending_uids":pending}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample() -> Value {
        json!({"active":"A","window_id":12,"members":8,"messages":[
            {"text":"上文","kind":"text","sender":""},
            {"text":"图片","kind":"text","time":"2026年12月30日 08:40","sender":"","image_candidate":true},
            {"text":"这是什么","kind":"text","sender":"乙"}]})
    }
    #[tokio::test]
    async fn history_yields_scheduler_while_exporting_and_relocks_before_commit() {
        let lock = tokio::sync::Mutex::new(());
        let mut frame = sample();
        let (commit, bytes) = export(
            &lock,
            &frame,
            "隔离测试群",
            async {
                assert!(lock.try_lock().is_err());
                Ok(())
            },
            async {
                assert!(lock.try_lock().is_ok());
                Ok(vec![42])
            },
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(bytes, [42]);
        assert!(lock.try_lock().is_err());
        assert!(
            export(&lock, &frame, "隔离测试群", async { panic!() }, async {
                panic!()
            })
            .await
            .unwrap()
            .is_none()
        );
        drop(commit);
        assert!(export(
            &lock,
            &frame,
            "隔离测试群",
            async { Err("群设置已变化".into()) },
            async { panic!() }
        )
        .await
        .is_err());
        frame["desktop_read_only"] = json!(true);
        assert!(
            export(&lock, &frame, "隔离测试群", async { panic!() }, async {
                panic!()
            })
            .await
            .unwrap()
            .is_none()
        );
    }
    #[test]
    fn followup_author_is_never_an_image_witness() {
        let f = sample();
        let id = crate::recovery::image_uid(&f, 1).unwrap();
        let mut r = json!({"index":1,"uid":id,"kind":"image","chat":"A","status":"review","sender":"乙","timestamp":1798591200,"source":"pelorus","author_evidence":"preview_tail"});
        assert!(from_record(&f, &r).is_none());
        r["status"] = json!("recovered");
        assert!(from_record(&f, &r).is_none());
        r["source"] = json!("archive");
        r["author_evidence"] = json!("archive_member");
        assert!(from_record(&f, &r).is_some());
        r["status"] = json!("review");
        assert!(from_record(&f, &r).is_none());
        r["eligible"] = json!(true);
        assert!(from_record(&f, &r).is_some());
        r["chat"] = json!("B");
        assert!(from_record(&f, &r).is_none());
    }
    #[test]
    fn manual_selection_rejects_changed_tail_or_author_and_future_timestamps() {
        let mut f = sample();
        let t = token(&f, 1);
        let e = Evidence {
            index: 1,
            uid: crate::recovery::image_uid(&f, 1).unwrap(),
            at: 1798591200,
            sender: "甲".into(),
            origin: "manual",
        };
        assert!(validate(&f, &e, 1798591260).is_ok());
        assert!(validate(&f, &e, 1798591100).is_err());
        f["messages"][2]["text"] = json!("其他消息");
        assert_ne!(token(&f, 1), t);
        f["messages"][1]["sender"] = json!("乙");
        assert!(validate(&f, &e, 1798591260).is_err());
        assert!(!image_row(&json!({"text":"图片","kind":"text"})));
        assert!(!image_row(
            &json!({"text":"图片","image_candidate":true,"own":true})
        ));
        assert!(!image_row(
            &json!({"text":"图片","image_candidate":true,"quoted_target":"乙"})
        ));
    }
}
