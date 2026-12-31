use super::{evidence::Item, *};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};

pub(crate) async fn confirm_image(
    s: &App,
    chat: &str,
    uid: &str,
    sender: &str,
    evidence: &str,
    timestamp: i64,
) -> R<()> {
    let rule = s.store.for_chat(chat).await?.ok_or("指定群规则不存在")?;
    if !enabled(&rule)
        || rule.policy["image_capture"] != true
        || !matches!(
            evidence,
            "native_history" | "manual" | "preview_tail" | "archive_member"
        )
        || !uid
            .strip_prefix("rc_")
            .is_some_and(|v| v.len() == 64 && v.bytes().all(|c| c.is_ascii_hexdigit()))
        || !evidence::trusted(&rule, sender)
        || timestamp <= 0
        || timestamp > Utc::now().timestamp() + 30
    {
        return Err("图片身份或作者信息未通过校验".into());
    }
    let (chat, uid, sender, evidence) = (
        chat.to_owned(),
        uid.to_owned(),
        sender.to_owned(),
        evidence.to_owned(),
    );
    let changed=s.store.run(move|db|{
        let tx=db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let n=if matches!(evidence.as_str(),"preview_tail"|"archive_member"){
            // Only confirm an exact, previously witnessed candidate. A batch
            // count or another sender's successful save cannot prove this row.
            tx.execute("UPDATE recovery_items SET status='recovered' WHERE uid=?1 AND chat=?2
                AND at=?3 AND sender=?4 AND evidence=?5 AND kind='image'",
                params![uid,chat,timestamp,sender,evidence])?
        }else{
            tx.execute("INSERT INTO recovery_items(uid,chat,at,sender,body,kind,source,evidence,status,mention,clock,created_at)
                VALUES(?1,?2,?3,?4,'[图片]','image','pelorus',?5,'recovered',0,'',?6)
                ON CONFLICT(uid) DO UPDATE SET sender=excluded.sender,at=excluded.at,evidence=excluded.evidence,status='recovered'
                WHERE chat=excluded.chat AND kind='image' AND (sender='' OR sender=excluded.sender)",
                params![uid,chat,timestamp,sender,evidence,Utc::now().timestamp()])?
        };
        if n==1 {
            tx.execute("INSERT OR REPLACE INTO recovery_photo_receipts(uid,chat,sender,at) VALUES(?1,?2,?3,?4)",
                params![uid,chat,sender,timestamp])?;
            tx.execute("UPDATE recovery_cursor SET cursor_at=MAX(cursor_at,?2),
                cursor_uid=CASE WHEN ?2>=cursor_at THEN ?3 ELSE cursor_uid END,
                last_error=CASE WHEN last_error LIKE '微信正在处理消息%' OR last_error LIKE '原图待补收%' THEN '' ELSE last_error END
                WHERE chat=?1",params![chat,timestamp,uid])?;
        }
        tx.commit()?;
        Ok(n)
    }).await?;
    if changed == 1 {
        Ok(())
    } else {
        Err("图片已存在其他归属".into())
    }
}

// Repair only candidates that can be independently matched against the
// original gallery. No desktop access, navigation or downloads at startup.
pub(super) async fn reconcile(s: &App) -> R<()> {
    let candidates = s
        .store
        .run(|db| {
            let mut stmt = db.prepare(
                "SELECT chat,uid,sender,evidence,at FROM recovery_items
            WHERE kind='image' AND status='review' AND sender<>'' AND at>0
            AND evidence IN ('preview_tail','archive_member') ORDER BY seq DESC",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, i64>(4)?,
                ))
            })?;
            rows.collect::<rusqlite::Result<Vec<_>>>()
        })
        .await?;
    let confirmed = tokio::task::spawn_blocking(move || {
        candidates
            .into_iter()
            .filter(|(chat, uid, sender, _, _)| crate::photos::history_stored(chat, uid, sender))
            .collect::<Vec<_>>()
    })
    .await
    .map_err(|_| "历史图库核对中断")?;
    for (name, uid, sender, evidence, at) in confirmed {
        let _ = confirm_image(s, &name, &uid, &sender, &evidence, at).await;
    }
    Ok(())
}

// Only reuse an earlier verified preview. No ordinal, author, timestamp
// or message identifier is accepted from the HTTP request.
pub(crate) async fn linked_photo(
    s: &App,
    rule: &Rule,
    frame: &Value,
) -> R<Option<(usize, String, String, i64, bool)>> {
    if frame["active"] != rule.chat || !enabled(rule) || rule.policy["image_capture"] != true {
        return Ok(None);
    }
    let since = cutoff(rule, Utc::now().timestamp());
    let name = rule.chat.clone();
    let rows=s.store.run(move|db|{
        let mut st=db.prepare("SELECT uid,sender,at,status='review' FROM recovery_items
            WHERE chat=?1 AND kind='image' AND evidence='preview_tail' AND sender<>'' AND at>=?2 ORDER BY seq DESC LIMIT 501")?;
        let items=st.query_map(params![name,since],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,i64>(2)?,r.get::<_,bool>(3)?)))?;
        items.collect::<rusqlite::Result<Vec<_>>>()
    }).await?;
    if rows.len() > 500 {
        return Ok(None);
    }
    let mut hits = rows.into_iter().filter_map(|(uid, sender, at, pending)| {
        let i = evidence::former_tail(frame, &uid, at, &sender)?;
        Some((i, uid, sender, at, pending))
    });
    let result = hits.next().filter(|_| hits.next().is_none());
    Ok(result.filter(|(_, _, who, _, _)| evidence::trusted(rule, who)))
}

pub(super) async fn pending_photo(s: &App, t: &Ticket, r: &Rule) -> R<Option<i64>> {
    let Some(row) = t
        .original
        .as_ref()
        .filter(|_| r.policy["image_capture"] == true)
    else {
        return Ok(None);
    };
    if row["selected"] == true {
        let name = r.chat.clone();
        let min = cutoff(r, t.at);
        let pending=s.store.run(move|db|db.query_row("SELECT max(at) FROM recovery_items WHERE chat=?1
            AND at>=?2 AND status='review' AND kind='image' AND evidence='preview_tail' AND sender<>''",
            params![name,min],|row|row.get::<_,Option<i64>>(0))).await?;
        if pending.is_some() {
            return Ok(pending);
        }
    }
    let Some(sender) =
        crate::desktop::image_hint(text(row, "preview")).filter(|v| evidence::trusted(r, v))
    else {
        return Ok(None);
    };
    let Some(at) = clock(text(row, "time"), t.at).filter(|v| *v >= cutoff(r, t.at)) else {
        return Ok(None);
    };
    let (chat, sender) = (r.chat.clone(), sender.to_owned());
    s.store
        .run(move |db| {
            db.query_row(
                "SELECT at FROM recovery_items WHERE chat=?1 AND sender=?2 AND at=?3
        AND evidence='preview_tail' AND status='review' AND kind='image' LIMIT 1",
                params![chat, sender, at],
                |r| r.get::<_, i64>(0),
            )
            .optional()
        })
        .await
}

pub(super) async fn heartbeat(s: &App, names: BTreeSet<String>) -> R<()> {
    s.store
        .run(move |db| {
            let tx = db.transaction()?;
            let now = Utc::now().timestamp();
            for name in names {
                tx.execute(
                    "INSERT INTO recovery_cursor(chat,last_online) VALUES(?1,?2)
                ON CONFLICT(chat) DO UPDATE SET last_online=MAX(last_online,excluded.last_online)",
                    params![name, now],
                )?;
            }
            tx.commit()
        })
        .await
}

pub(super) async fn boundary(s: &App, t: &Ticket, rule: &Rule) -> R<(i64, i64)> {
    let since = cutoff(rule, t.at);
    if t.manual {
        return Ok((since, 0));
    }
    let name = t.name.clone();
    let at = t.at;
    let cursor = s
        .store
        .run(move |db| {
            db.query_row(
                "SELECT MAX(COALESCE((SELECT MAX(cursor_at,CASE WHEN last_error='' THEN last_scan ELSE 0 END) FROM recovery_cursor WHERE chat=?1),0),
                    COALESCE((SELECT MAX(at) FROM records WHERE chat=?1 AND kind='received' AND at<?2),0))",
                params![name,at],
                |r| r.get::<_, i64>(0),
            )
            .optional()
        })
        .await?
        .unwrap_or(0);
    // The UI exposes minute precision; reread that boundary after a crash.
    Ok((since.max(cursor.min(t.at) - 60), cursor))
}

pub(super) async fn error(s: &App, chat: &str, reason: &str) -> R<()> {
    let (chat, err) = (
        chat.to_owned(),
        reason.chars().take(180).collect::<String>(),
    );
    s.store.run(move|db|db.execute("INSERT INTO recovery_cursor(chat,last_scan,last_error)
        VALUES(?1,?2,?3) ON CONFLICT(chat) DO UPDATE SET last_scan=excluded.last_scan,last_error=excluded.last_error",
        params![chat,Utc::now().timestamp(),err])).await.map(|_|())
}

pub(super) async fn status(s: &App, chat: &str) -> R<Value> {
    let chat = chat.to_owned();
    s.store.run(move|db|{
        let (scan,online,at,err)=db.query_row("SELECT last_scan,last_online,cursor_at,last_error
            FROM recovery_cursor WHERE chat=?1",[&chat],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?,
                r.get::<_,i64>(2)?,r.get::<_,String>(3)?))).optional()?.unwrap_or_default();
        let incoming=db.query_row("SELECT seq,at,sender,text FROM records WHERE chat=?1 AND kind='received' ORDER BY seq DESC LIMIT 1",
            [&chat],|r|Ok(json!({"id":r.get::<_,i64>(0)?,"time":stamp(r.get(1)?),"sender":r.get::<_,String>(2)?,
                "text":r.get::<_,String>(3)?}))).optional()?.unwrap_or_default();
        let sent=db.query_row("SELECT id,at,mode FROM deliveries WHERE chat=?1 AND state='confirmed' ORDER BY at DESC,rowid DESC LIMIT 1",
            [&chat],|r|Ok(json!({"id":r.get::<_,String>(0)?,"time":stamp(r.get(1)?),"mode":r.get::<_,String>(2)?}))).optional()?.unwrap_or_default();
        db.query_row("SELECT COUNT(*) FILTER(WHERE status='recovered'),COUNT(*) FILTER(WHERE status='review'),
            COUNT(*) FILTER(WHERE mention=1),COUNT(*) FROM recovery_items WHERE chat=?1",[&chat],|r|Ok(json!({
            "chat":chat,"last_scan_at":stamp(scan),"last_online_at":stamp(online),"cursor_at":stamp(at),
            "last_received_at":text(&incoming,"time"),"last_confirmed_at":text(&sent,"time"),
            "last_received":incoming,"last_confirmed":sent,
            "last_error":err,"recovered":r.get::<_,i64>(0)?,"pending":r.get::<_,i64>(1)?,
            "mentions":r.get::<_,i64>(2)?,"total":r.get::<_,i64>(3)?
        })))
    }).await
}

pub(crate) async fn history(s: &App, params: &Value) -> R<Value> {
    let chat = text(params, "chat").to_owned();
    if chat.is_empty() || s.store.for_chat(&chat).await?.is_none() {
        return Err("请先选择已有群规则".into());
    }
    let number = |k: &str| params[k].as_i64().or_else(|| text(params, k).parse().ok());
    let before = number("before_seq").filter(|i| *i > 0).unwrap_or(i64::MAX);
    let limit = number("limit").unwrap_or(50).clamp(1, 500) as usize;
    s.store.run(move|db|{
        let mut st=db.prepare("SELECT seq,uid,at,sender,body,kind,source,evidence,status,mention,clock,created_at
            FROM recovery_items WHERE chat=?1 AND seq<?2 ORDER BY seq DESC LIMIT ?3")?;
        let mut items=st.query_map(params![chat,before,limit+1],|r|{
            let at=r.get::<_,i64>(2)?;
            Ok(json!({"seq":r.get::<_,i64>(0)?,"uid":r.get::<_,String>(1)?,"chat":chat,
                "time":stamp(at),"timestamp":at,"sender":r.get::<_,String>(3)?,"text":r.get::<_,String>(4)?,
                "kind":r.get::<_,String>(5)?,"source":r.get::<_,String>(6)?,"author_evidence":r.get::<_,String>(7)?,
                "status":r.get::<_,String>(8)?,"mention":r.get::<_,bool>(9)?,"clock":r.get::<_,String>(10)?,
                "created_at":stamp(r.get::<_,i64>(11)?)}))
        })?.collect::<rusqlite::Result<Vec<_>>>()?;
        let more=items.len()>limit;
        items.truncate(limit);
        Ok(json!({"ok":true,"chat":chat,"has_more":more,
            "next_before_seq":items.last().map(|v|&v["seq"]),"items":items}))
    }).await
}

// Check a whole incoming record as well as the original components of
// merged turns. Unknown senders are never promoted by a matching string.
fn already_live(db: &Connection, name: &str, item: &Item) -> rusqlite::Result<bool> {
    if item.kind != "text" || item.at == 0 {
        return Ok(false);
    }
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM records r
        LEFT JOIN decision_links l ON l.record_seq=r.seq
        LEFT JOIN decisions d ON d.seq=l.decision_seq AND d.chat=r.chat
        WHERE r.chat=?1 AND r.kind IN ('received','sent') AND r.at BETWEEN ?2-2 AND ?2+119
        AND (?3='' OR (r.kind='received' AND r.sender=?3))
        AND (r.text=?4 OR (json_valid(d.detail) AND EXISTS(
            SELECT 1 FROM json_each(d.detail,'$.parts') p WHERE p.value=?4))))",
        params![name, item.at, item.sender, item.body],
        |r| r.get(0),
    )
}
fn insert(db: &Connection, name: &str, item: &Item, now: i64) -> rusqlite::Result<bool> {
    if already_live(db, name, item)? {
        return Ok(false);
    }
    let duplicate = item.kind == "text"
        && item.at > 0
        && db.query_row(
            "SELECT EXISTS(SELECT 1 FROM recovery_items WHERE chat=?1 AND kind='text' AND body=?2
            AND sender=?3 AND at/60=?4/60 AND (source<>?5 OR uid=?6)
            AND (source<>'archive' OR NOT EXISTS (SELECT 1 FROM history_settings WHERE chat=?1)))",
            params![name, item.body, item.sender, item.at, item.source, item.uid],
            |r| r.get::<_, bool>(0),
        )?;
    if !duplicate {
        db.execute("INSERT INTO recovery_items(uid,chat,at,sender,body,kind,source,evidence,status,mention,clock,created_at)
            VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)
            ON CONFLICT(uid) DO UPDATE SET sender=excluded.sender,evidence=excluded.evidence,at=excluded.at,
               clock=excluded.clock,source=excluded.source
            WHERE recovery_items.chat=excluded.chat AND recovery_items.kind='image' AND excluded.kind='image'
              AND recovery_items.status='review' AND recovery_items.sender='' AND excluded.sender<>'' AND excluded.at>0",
            params![item.uid,name,item.at,item.sender,item.body,item.kind,item.source,item.evidence,item.status(),
                item.mention,item.clock,now])?;
    }
    if item.kind == "image" {
        return db.query_row(
            "SELECT EXISTS(SELECT 1 FROM recovery_items WHERE uid=?1 AND chat=?2 AND sender=?3
              AND kind='image' AND status='review' AND at=?4 AND evidence=?5)",
            params![item.uid, name, item.sender, item.at, item.evidence],
            |r| r.get(0),
        );
    }
    Ok(true)
}
// Once this room is managed, the history worker alone owns its archive
// binding, source mode and enable switch. A paused room stays managed.
fn legacy_archive(db: &Connection, name: &str) -> rusqlite::Result<bool> {
    db.query_row(
        "SELECT NOT EXISTS (SELECT 1 FROM history_settings WHERE chat=?1)",
        [name],
        |r| r.get(0),
    )
}
pub(super) async fn allow_legacy_archive(s: &App, chat: &str) -> R<bool> {
    let name = chat.to_owned();
    s.store.run(move |db| legacy_archive(db, &name)).await
}

pub(super) async fn save(
    s: &App,
    rule: &Rule,
    mut native: Vec<Item>,
    archive: Vec<Item>,
    warning: String,
) -> R<Vec<Value>> {
    let name = rule.chat.clone();
    let max = limit(rule);
    s.store
        .run(move |db| {
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            // Settings may have changed during the read. Check before
            // allowing a legacy row to displace a verified desktop witness.
            if !archive.is_empty() && legacy_archive(&tx, &name)? {
                merge_legacy(&mut native, archive, max);
            }
            native.sort_by_key(|i| i.at);
            let result = save_tx(&tx, &name, &native, &warning, Utc::now().timestamp())?;
            tx.commit()?;
            Ok(result)
        })
        .await
}

fn merge_legacy(native: &mut Vec<Item>, archive: Vec<Item>, max: usize) {
    // The imported source already has stable IDs. Prefer it to an ambiguous
    // visible copy only when body and minute map to exactly one named row.
    native.retain(|item| {
        item.kind != "text"
            || item.at == 0
            || archive
                .iter()
                .filter(|a| {
                    a.body == item.body
                        && a.at / 60 == item.at / 60
                        && !a.sender.is_empty()
                        && (item.sender.is_empty() || item.sender == a.sender)
                })
                .count()
                != 1
    });
    let available = max.saturating_sub(native.len());
    native.extend(archive.into_iter().rev().take(available));
}

pub(super) fn save_tx(
    db: &Connection,
    name: &str,
    items: &[Item],
    warning: &str,
    now: i64,
) -> rusqlite::Result<Vec<Value>> {
    let mut photos = vec![];
    let mut cursor = (0, "");
    for item in items {
        if insert(db, name, item, now)? && item.kind == "image" && item.index.is_some() {
            photos.push(item.photo(name));
        }
        if item.kind != "image" && !item.sender.is_empty() && item.at > 0 && item.at >= cursor.0 {
            cursor = (item.at, item.uid.as_str());
        }
    }
    db.execute("INSERT INTO recovery_cursor(chat,last_scan,cursor_at,cursor_uid,last_error)
        VALUES(?1,?2,?3,?4,?5) ON CONFLICT(chat) DO UPDATE SET
        last_scan=excluded.last_scan,last_error=excluded.last_error,
        cursor_uid=CASE WHEN excluded.cursor_at>=cursor_at THEN excluded.cursor_uid ELSE cursor_uid END,
        cursor_at=MAX(cursor_at,excluded.cursor_at)",params![name,now,cursor.0,cursor.1,warning])?;
    Ok(photos)
}
