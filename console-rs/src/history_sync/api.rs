use super::*;

pub(crate) async fn overview(store: &Store) -> R<Value> {
    store.run(|db|db.query_row("SELECT count(*),coalesce(sum(c.recovered),0),coalesce(sum(c.review),0),coalesce(max(r.last_at),0)
        FROM history_settings s LEFT JOIN history_counts c USING(chat) LEFT JOIN history_runs r USING(chat) WHERE s.enabled",
        [],|r|Ok(json!({"enabled":r.get::<_,i64>(0)?,"recovered":r.get::<_,i64>(1)?,"review":r.get::<_,i64>(2)?,"last_at":r.get::<_,i64>(3)?}))))
        .await
}
fn count_memory(root: &Path, title: &str) -> (i64, i64, i64) {
    let Some(db) = archive::open(root, crate::maintenance::WORKSPACE)
        .ok()
        .flatten()
    else {
        return (0, 0, 0);
    };
    let chat_id = crate::maintenance::workspace_id(title);
    let total: i64 = db
        .query_row(
            "SELECT count(*) FROM messages WHERE chat_username=?1 AND message_table='history_items' AND type_label='text'",
            [&chat_id],
            |r| r.get(0),
        )
        .unwrap_or(0);
    let seen: i64 = archive::open(root, "ai-memory/ai_memory.sqlite")
        .ok()
        .flatten()
        .and_then(|ai| {
            ai.query_row(
                "SELECT seen FROM history_extract_cursors WHERE chat=?1",
                [&chat_id],
                |r| r.get::<_, i64>(0),
            )
            .ok()
        })
        .unwrap_or(0);
    let extracted: i64 = if seen > 0 {
        db.query_row(
            "SELECT count(*) FROM messages WHERE chat_username=?1 AND message_table='history_items' AND type_label='text' AND rowid<=?2",
            params![&chat_id, seen],
            |r| r.get(0),
        )
        .unwrap_or(0)
    } else {
        0
    };
    (total, extracted, (total - extracted).max(0))
}
fn summary_rows(db: &Connection, mut names: BTreeMap<String, Rule>) -> Sql<Vec<Value>> {
    let mut q=db.prepare("SELECT s.chat,s.enabled,r.state,coalesce(c.recovered,0),coalesce(c.review,0)
       FROM history_settings s JOIN history_runs r USING(chat) LEFT JOIN history_counts c USING(chat)
       ORDER BY s.enabled DESC,s.chat")?;
    let mut rows = q.query([])?;
    let mut out = vec![];
    while let Some(r) = rows.next()? {
        let chat: String = r.get(0)?;
        let enabled: bool = r.get(1)?;
        let mut state: String = r.get(2)?;
        let verified = names.remove(&chat).is_some();
        if !verified && enabled {
            state = "error".into();
        }
        out.push(json!({"chat":chat,"enabled":enabled,"state":state,"recovered":r.get::<_,i64>(3)?,"review":r.get::<_,i64>(4)?}))
    }
    let mut pending: Vec<_> = names.into_iter().collect();
    pending.sort_by_key(|(_, r)| r.mode != "auto");
    out.extend(pending.into_iter().map(|(chat,_)|json!({"chat":chat,"enabled":false,"state":"disabled","recovered":0,"review":0})));
    Ok(out)
}
pub(super) fn progress(db: &Connection, chat: &str) -> Sql<Value> {
    let mut info=db.query_row("SELECT state,detail,last_at,next_at,processed,total,archive_at,desktop_at
          FROM history_runs WHERE chat=?1",[chat],|r|{
        Ok(json!({"state":r.get::<_,String>(0)?,"detail":r.get::<_,String>(1)?,
            "last_at":r.get::<_,i64>(2)?,"next_at":r.get::<_,i64>(3)?,"processed":r.get::<_,i64>(4)?,
            "total":r.get::<_,i64>(5)?,"archive_at":r.get::<_,i64>(6)?,"desktop_at":r.get::<_,i64>(7)?}))
    }).optional()?.unwrap_or_else(||json!({"state":"disabled","detail":"此群未开启历史同步","last_at":0,"next_at":0,
        "processed":0,"total":0,"archive_at":0,"desktop_at":0}));
    let (recovered, matched, review) = db
        .query_row(
            "SELECT recovered,matched,review FROM history_counts WHERE chat=?1",
            [chat],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            },
        )
        .optional()?
        .unwrap_or_default();
    let live: i64 = db.query_row(
        "SELECT coalesce(max(at),0) FROM records WHERE chat=?1 AND kind='received'",
        [chat],
        |r| r.get(0),
    )?;
    info["scanned"] = json!(recovered + matched + review);
    info["recovered"] = json!(recovered);
    info["matched"] = json!(matched);
    info["review"] = json!(review);
    info["live_at"] = json!(live);
    Ok(info)
}
pub(crate) async fn view(s: &App, v: &Value) -> R<Value> {
    let names = catalog(s).await?;
    let verified: HashSet<String> = names.keys().cloned().collect();
    let requested = text(v, "chat").to_string();
    let status = text(v, "status").to_string();
    if !matches!(
        status.as_str(),
        "" | "all" | "matched" | "recovered" | "review"
    ) {
        return Err("无效的记录状态".into());
    }
    let offset = text(v, "offset")
        .parse::<usize>()
        .unwrap_or(0)
        .min(10_000_000);
    let limit = text(v, "limit")
        .parse::<usize>()
        .unwrap_or(30)
        .clamp(1, 100);
    let (mut result,chat,binding)=s.store.run(move|db|{
        let tx=db.transaction()?;
        if !requested.is_empty() && !verified.contains(&requested) {
            let exists: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM history_settings WHERE chat=?1)",
                [&requested],
                |r| r.get(0),
            )?;
            if !exists {
                return Err(rusqlite::Error::InvalidQuery);
            }
        }
        let groups=summary_rows(&tx,names)?;
        let chat=if requested.is_empty(){groups.first().map_or("",|g|text(g,"chat")).to_owned()}else{requested};
        let cfg=settings(&tx,&chat)?;
        let binding=tx.query_row("SELECT archive_chat FROM history_settings WHERE chat=?1",[&chat],|r|r.get::<_,String>(0)).optional()?.unwrap_or_default();
        let mut p=progress(&tx,&chat)?;
        if !chat.is_empty() && !verified.contains(&chat) && cfg.enabled {
            p["state"] = json!("error");
            if p["detail"].as_str().is_none_or(|d| !d.contains("冲突") && !d.contains("身份")) {
                p["detail"] = json!("群身份存在冲突或尚未唯一核验，已暂停合并；可先停用本群同步");
            }
        }
        let specific=!matches!(status.as_str(),""|"all");
        let total=&p[if specific{status.as_str()}else{"scanned"}];
        let filter=if specific{"AND status=?4"}else{""};
        let sql=format!("SELECT uid,at,sender,body,kind,source,status,reason FROM history_items
                   WHERE chat=?1 {filter} ORDER BY seq DESC LIMIT ?2 OFFSET ?3");
        let mut stmt=tx.prepare(&sql)?;
        let mut args:Vec<&dyn rusqlite::ToSql>=vec![&chat,&limit,&offset];
        if specific{args.push(&status)}
        let items=stmt.query_map(args.as_slice(),|r|Ok(json!({"id":r.get::<_,String>(0)?,"at":r.get::<_,i64>(1)?,
            "sender":r.get::<_,String>(2)?,"text":r.get::<_,String>(3)?,"kind":r.get::<_,String>(4)?,
            "source":r.get::<_,String>(5)?,"status":r.get::<_,String>(6)?,"reason":r.get::<_,String>(7)?})))?
            .collect::<Sql<Vec<_>>>()?;
        Ok((json!({"ok":true,"groups":groups,"chat":chat,"settings":cfg,"progress":p,
            "items":items,"total":total,"offset":offset,"limit":limit}),chat,binding))
    }).await.map_err(|_| "群不存在或名称有冲突，请重新选择".to_owned())?;
    let (source, (count, extracted, pending)) = tokio::task::spawn_blocking(move || {
        let root = crate::runtime();
        (
            sources::status(&root, &chat, &binding),
            count_memory(&root, &chat),
        )
    })
    .await
    .map_err(|_| "历史来源统计中断")?;
    result["source"] = source;
    result["progress"]["memory_count"] = json!(count);
    result["progress"]["extracted_history_count"] = json!(extracted);
    result["progress"]["pending_history_count"] = json!(pending);
    Ok(result)
}

pub(super) fn save(db: &mut Connection, chat: &str, cfg: &Settings) -> Sql<()> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let old = settings(&tx, chat)?;
    let reset = old.lookback_days != cfg.lookback_days || old.mode != cfg.mode || !old.enabled;
    tx.execute("INSERT INTO history_settings(chat,enabled,mode,interval_seconds,lookback_days,batch_size,memory_enabled)
          VALUES(?1,?2,?3,?4,?5,?6,?7) ON CONFLICT(chat) DO UPDATE SET enabled=excluded.enabled,
          mode=excluded.mode,interval_seconds=excluded.interval_seconds,lookback_days=excluded.lookback_days,
          batch_size=excluded.batch_size,memory_enabled=excluded.memory_enabled,generation=generation+1",
          params![chat,cfg.enabled,cfg.mode,cfg.interval_seconds,cfg.lookback_days,cfg.batch_size,cfg.memory_enabled])?;
    let (phase, detail, next) = if cfg.enabled {
        ("idle", "已加入后台同步队列", now())
    } else {
        ("disabled", "已停用自动补收，保留已核对的记录", 0)
    };
    tx.execute("INSERT INTO history_runs(chat,state,detail,next_at) VALUES(?1,?2,?3,?4)
        ON CONFLICT(chat) DO UPDATE SET token='',state=excluded.state,detail=excluded.detail,next_at=excluded.next_at,error_count=0",
        params![chat,phase,detail,next])?;
    if reset {
        tx.execute("UPDATE history_runs SET cursor=0,anchor='',recovery_seq=0,sweep_at=0,processed=0,total=0 WHERE chat=?1",[chat])?;
    }
    tx.commit()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Import {
    id: String,
    at: i64,
    sender: String,
    text: String,
    kind: Option<String>,
}
pub(super) fn parse(messages: Value, stamp: i64) -> R<Vec<Item>> {
    if !messages
        .as_array()
        .is_some_and(|v| (1..=500).contains(&v.len()))
    {
        return Err("一次请导入 1–500 条消息".into());
    }
    if messages.as_array().is_none_or(|items| {
        items
            .iter()
            .any(|m| !m.is_object() || m.get("kind").is_some_and(|k| !k.is_string()))
    }) {
        return Err("每条历史消息须为对象，类型须为文字".into());
    }
    let rows: Vec<Import> =
        serde_json::from_value(messages).map_err(|_| "导入消息的字段不符合格式")?;
    rows.into_iter()
        .enumerate()
        .map(|(i, m)| {
            let key = m.id.trim();
            let who = m.sender.trim();
            let body = ingest::normalize(&m.text);
            let kind = m.kind.unwrap_or_else(|| "text".to_string());
            if !label(key, 192)
                || !label(who, 128)
                || body.is_empty()
                || body.contains('\0')
                || body.chars().count() > 8192
                || !(EARLIEST..=stamp + 60).contains(&m.at)
                || !KINDS.contains(&kind.as_str())
            {
                return Err(format!(
                    "第 {} 条消息的 ID、时间、发言人、内容或类型不符合要求",
                    i + 1
                ));
            }
            Ok(Item {
                key: hash(key),
                source: "export",
                at: m.at,
                sender: who.to_owned(),
                body,
                kind,
                precision: 1,
                verified: true,
                reason: String::new(),
            })
        })
        .collect()
}

pub(super) fn import(db: &mut Connection, rule: &Rule, rows: &[Item], stamp: i64) -> Sql<R<Value>> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let cfg = settings(&tx, &rule.chat)?;
    if !cfg.enabled || !cfg.archive() {
        return Ok(Err("请先开启本群同步，并允许读取历史来源".into()));
    }
    let mut added = 0;
    for (i, item) in rows.iter().enumerate() {
        let uid = item.uid(&rule.chat);
        let same = tx
            .query_row(
                "SELECT chat=?2 AND at=?3 AND sender=?4 AND body=?5 AND kind=?6
             FROM history_items WHERE uid=?1",
                params![uid, rule.chat, item.at, item.sender, item.body, item.kind],
                |r| r.get::<_, bool>(0),
            )
            .optional()?;
        match same {
            Some(false) => {
                return Ok(Err(format!(
                    "第 {} 条消息的 ID 和已有内容冲突，本次未写入",
                    i + 1
                )))
            }
            Some(true) => continue,
            None => {
                if ingest::insert(&tx, &rule.chat, &rule.self_name, item, stamp)? {
                    added += 1;
                }
            }
        }
    }
    tx.commit()?;
    Ok(Ok(
        json!({"ok":true,"added":added,"duplicates":rows.len()-added}),
    ))
}
pub(crate) async fn update(s: &Arc<App>, mut v: Value) -> R<Value> {
    let title = text(&v, "chat").to_owned();
    let action = text(&v, "action").to_owned();
    let fields = match action.as_str() {
        "save" => "settings",
        "import" => "messages",
        "run" => "",
        _ => return Err("历史操作无效".into()),
    };
    if v.as_object().is_none_or(|p| {
        p.keys()
            .any(|k| !matches!(k.as_str(), "chat" | "action") && (fields.is_empty() || k != fields))
    }) {
        return Err("历史同步请求含多余字段".into());
    }
    let mut verified = catalog(s).await?.remove(&title);
    match action.as_str() {
        "save" => {
            if !v["settings"].is_object() {
                return Err("历史同步设置须为对象".into());
            }
            let cfg: Settings = serde_json::from_value(v["settings"].take())
                .map_err(|_| "历史设置的字段不完整或类型不正确")?;
            if !cfg.valid() {
                return Err("请检查来源、间隔、回溯天数与每批条数".into());
            }
            if verified.is_none() {
                let name = title.clone();
                let managed = !cfg.enabled
                    && s.store
                        .run(move |db| {
                            db.query_row(
                                "SELECT EXISTS(SELECT 1 FROM history_settings WHERE chat=?1)",
                                [&name],
                                |r| r.get::<_, bool>(0),
                            )
                        })
                        .await?;
                if !managed {
                    return Err("请从已核验且名称唯一的群组中选择".into());
                }
            }
            let name = title.clone();
            let disabled = !cfg.enabled || !cfg.archive();
            s.store.run(move |db| save(db, &name, &cfg)).await?;
            worker::refresh_cache(&s.store).await?;
            if disabled {
                crate::feed::archive_status(&title, false)
            }
        }
        "run" => {
            let r = verified.take().ok_or("请从已核验且名称唯一的群组中选择")?;
            if !worker::launch(s, r, true).await? {
                return Err("请确认本群已开启同步，或等待当前任务完成".into());
            }
        }
        "import" => {
            let r = verified.take().ok_or("请从已核验且名称唯一的群组中选择")?;
            let stamp = now();
            let rows = parse(v["messages"].take(), stamp)?;
            return s.store.run(move |db| import(db, &r, &rows, stamp)).await?;
        }
        _ => unreachable!(),
    }
    Ok(json!({"ok":true}))
}
