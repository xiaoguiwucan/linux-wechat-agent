//! One cancellable lease per group. Never take the desktop write lock.
//! Scans may take seconds but database write transactions cover small slices.
use super::*;
use std::sync::LazyLock;
use tokio::sync::Semaphore;
static SLOTS: LazyLock<Arc<Semaphore>> = LazyLock::new(|| Arc::new(Semaphore::new(3)));

pub(super) async fn claim(
    store: &Store,
    title: String,
    own: String,
    manual: bool,
) -> R<Option<Job>> {
    store.run(move|db|{
        let tx=db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let cfg=settings(&tx,&title)?;
        if !cfg.enabled || !cfg.valid(){return Ok(None)}
        let token=uuid::Uuid::new_v4().to_string();
        let start=now();
        if tx.execute("UPDATE history_runs SET state='running',token=?2,started_at=?3,detail='正在核对历史来源与实时记录'
            WHERE chat=?1 AND (state<>'running' OR started_at<?3-180) AND (?4 OR next_at<=?3)",
            params![title,token,start,manual])?!=1{return Ok(None)}
        let job=tx.query_row("SELECT s.archive_chat,r.cursor,r.anchor,r.recovery_seq,r.live_seq,r.sweep_at
            FROM history_settings s JOIN history_runs r ON r.chat=s.chat WHERE s.chat=?1",
            [&title],|r|Ok(Job{chat:title.clone(),token,cfg,binding:r.get(0)?,cursor:r.get(1)?,anchor:r.get(2)?,
                 recovery_seq:r.get(3)?,live_seq:r.get(4)?,sweep_at:r.get(5)?,start,own}))?;
        tx.commit()?;
        Ok(Some(job))
    }).await
}
pub(super) async fn apply(store: &Store, j: &Job, rows: Vec<Item>) -> R<()> {
    let mut carry: Option<Item> = None;
    let mut idx = 0;
    while idx < rows.len() {
        let end = (idx + 64).min(rows.len());
        let page = rows[idx..end].to_vec();
        let next_dated = rows[end..].iter().find(|r| r.at > 0).map(|r| r.at);
        let prev = carry.replace(rows[end - 1].clone());
        let j = j.clone();
        let keep = store
            .run(move |db| {
                let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
                if !j.current(&tx)? {
                    return Ok(false);
                }
                for row in &page {
                    ingest::insert(&tx, &j.chat, &j.own, row, j.start)?;
                }
                let window: Vec<_> = prev.into_iter().chain(page).collect();
                ingest::ordered(&tx, &j.chat, &window, next_dated)?;
                tx.commit()?;
                Ok(true)
            })
            .await?;
        if !keep {
            return Err("设置已变更，停止本轮同步".into());
        }
        idx = end;
        tokio::task::yield_now().await;
    }
    Ok(())
}

async fn finish(
    s: &Store,
    j: &Job,
    phase: &'static str,
    detail: String,
    more: bool,
    desktop: bool,
) -> R<()> {
    let j = j.clone();
    s.run(move|db|{
        let tx=db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if !j.current(&tx)?{return Ok(())}
        let (cursor,other)=ingest::late(&tx,&j.chat,j.live_seq,j.cfg.batch_size.min(256))?;
        let stamp=now();
        let wait=if more||other{2}else{j.cfg.interval_seconds};
        tx.execute("UPDATE history_runs SET state=?3,detail=?4,token='',last_at=?5,next_at=?6,live_seq=?7,
          error_count=0,desktop_at=CASE WHEN ?8 THEN ?5 ELSE desktop_at END WHERE chat=?1 AND token=?2",
           params![j.chat,j.token,phase,detail,stamp,stamp+wait,cursor,desktop])?;
        tx.commit()
    }).await
}
async fn fail(store: &Store, j: &Job, detail: &'static str) {
    let j = j.clone();
    let _ = store
        .run(move |db| {
            db.execute(
                "UPDATE history_runs SET token='',state='error',last_at=?3,detail=?4,
          next_at=?3+min(900,?5*(1<<min(error_count,4))),error_count=error_count+1
          WHERE chat=?1 AND token=?2",
                params![j.chat, j.token, now(), detail, j.cfg.interval_seconds],
            )?;
            Ok(())
        })
        .await;
}

async fn archive_page(store: &Store, j: &Job, page: sources::Page) -> R<bool> {
    // Pin the archive identity BEFORE any row can enter the projection.
    let job = j.clone();
    let bind = page.binding.clone();
    let ok=store.run(move|db|{
        let tx=db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if !job.current(&tx)?{return Ok(false)}
        let ok=tx.execute("UPDATE history_settings SET archive_chat=?2 WHERE chat=?1 AND (archive_chat='' OR archive_chat=?2)",
          params![job.chat,bind])?==1;
        tx.commit()?;
        Ok(ok)
    }).await?;
    if !ok {
        return Err("群身份或设置已变化，暂停合并".into());
    }
    apply(store, j, page.items).await?;
    let j = j.clone();
    store.run(move|db|{
        db.execute("UPDATE history_runs SET cursor=?3,anchor=?4,processed=?5,total=?6,archive_at=?7,sweep_at=?8
             WHERE chat=?1 AND token=?2",
             params![j.chat,j.token,page.through,page.anchor,page.processed,page.total,now(),page.swept])?;
        Ok(())
    }).await?;
    Ok(page.more)
}

async fn run(s: &App, j: &Job) -> R<()> {
    let mut details: Vec<String> = Vec::new();
    let (mut got_archive, mut archive_fresh, mut got_desktop, mut more, mut has_recovery) =
        (false, false, false, false, false);
    if j.cfg.archive() {
        let job = j.clone();
        let result = tokio::task::spawn_blocking(move || {
            let root = crate::runtime();
            let page = sources::page(&root, &job)?;
            let fresh = if page.is_some() {
                text(&sources::status(&root, &job.chat, &job.binding), "state") == "ready"
            } else {
                false
            };
            Ok::<_, String>((page, fresh))
        })
        .await
        .map_err(|_| "历史库读取中断")?;
        match result {
            Ok((Some(page), fresh)) => {
                more = archive_page(&s.store, j, page).await?;
                got_archive = true;
                archive_fresh = fresh;
                details.push(if !fresh {
                    "仅核对已有归档（历史源未更新或待授权，部分可用）".into()
                } else if more {
                    "正在分批核对历史库".into()
                } else {
                    "已核对历史库".into()
                });
            }
            Ok((None, _)) => details.push("本群尚无可读历史库".into()),
            Err(e) => {
                if e.contains("身份已变化") || e.contains("重名会话") {
                    crate::feed::archive_status(&j.chat, false);
                    fail(&s.store, j, "同名或群身份不一致，已停止合并").await;
                    return Ok(());
                }
                details.push("历史库暂不可读，原进度已保留".into());
            }
        }
    }
    if j.cfg.desktop() {
        let job = j.clone();
        let (items, seq, recovery_more) =
            s.store.run(move |db| sources::recovery(db, &job)).await?;
        has_recovery = !items.is_empty();
        more |= recovery_more;
        apply(&s.store, j, items).await?;
        let job = j.clone();
        s.store.run(move|db|{
            db.execute("UPDATE history_runs SET recovery_seq=?3 WHERE chat=?1 AND token=?2 AND recovery_seq=?4",params![job.chat,job.token,seq,job.recovery_seq])?;
            Ok(())
        }).await?;
        if has_recovery {
            details.push("已核对断线补收".into())
        }
        let (visible, history) = tokio::join!(
            sources::desktop(s, j),
            tokio::time::timeout(
                Duration::from_secs(4),
                s.desktop.native_history(&j.chat, j.start)
            )
        );
        if let Ok(Ok(rows)) = history {
            let items = rows
                .into_iter()
                .filter(|r| r.at >= j.cutoff() && r.at <= j.start + 60)
                .map(|r| Item {
                    key: r.uid,
                    source: "native",
                    at: r.at,
                    sender: String::new(),
                    body: r.body,
                    kind: r.kind,
                    precision: 60,
                    verified: false,
                    reason: r.reason,
                })
                .collect::<Vec<_>>();
            if !items.is_empty() {
                got_desktop = true;
                details.push(format!("已核对聊天记录窗的 {} 行", items.len()));
                apply(&s.store, j, items).await?;
            }
        }
        match visible {
            Ok(items) => {
                got_desktop = true;
                apply(&s.store, j, items).await?;
                details.push("已核对微信窗口".into());
            }
            Err(_) => details.push("当前群窗口不可读，未操作微信".into()),
        }
    }
    let archive_ok = !j.cfg.archive() || (got_archive && archive_fresh);
    let desktop_ok = !j.cfg.desktop() || got_desktop;
    let phase = if archive_ok && desktop_ok {
        "ready"
    } else if got_archive || got_desktop || has_recovery {
        "partial"
    } else {
        "waiting"
    };
    finish(&s.store, j, phase, details.join("，"), more, got_desktop).await?;
    crate::feed::archive_status(&j.chat, got_archive);
    Ok(())
}

pub(super) async fn launch(s: &Arc<App>, rule: Rule, manual: bool) -> R<bool> {
    let Ok(slot) = SLOTS.clone().try_acquire_owned() else {
        return Ok(false);
    };
    let Some(j) = claim(&s.store, rule.chat, rule.self_name, manual).await? else {
        return Ok(false);
    };
    let s = s.clone();
    tokio::spawn(async move {
        let _slot = slot;
        if !matches!(
            tokio::time::timeout(Duration::from_secs(120), run(&s, &j)).await,
            Ok(Ok(()))
        ) {
            fail(&s.store, &j, "本轮未完成，将从最近已核验的进度继续").await;
        }
    });
    Ok(true)
}
pub(super) async fn refresh_cache(s: &Store) -> R<()> {
    let names=s.run(|db|{
        let mut q=db.prepare("SELECT chat FROM history_settings WHERE enabled=1 AND mode<>'archive' ORDER BY chat")?;
        let rows=q.query_map([],|r|r.get::<_,String>(0))?.collect::<Sql<Vec<_>>>()?;
        Ok(rows)
    }).await?;
    crate::desktop::history::configure(names);
    Ok(())
}
async fn tick(s: &Arc<App>) -> R<()> {
    let due = s
        .store
        .run(|db| {
            let mut q = db.prepare(
                "SELECT r.chat FROM history_runs r JOIN history_settings s ON s.chat=r.chat
           WHERE s.enabled AND r.next_at<=?1 AND (r.state<>'running' OR r.started_at<?1-180)
           ORDER BY r.next_at,r.chat LIMIT 12",
            )?;
            let v = q
                .query_map([now()], |r| r.get::<_, String>(0))?
                .collect::<Sql<Vec<_>>>()?;
            Ok(v)
        })
        .await?;
    if due.is_empty() {
        return Ok(());
    }
    let mut catalog = catalog(s).await?;
    for title in due {
        if let Some(r) = catalog.remove(&title) {
            if SLOTS.available_permits() == 0 {
                break;
            }
            launch(s, r, false).await?;
        } else {
            crate::feed::archive_status(&title, false);
            s.store.run(move|db|{
                db.execute("UPDATE history_runs SET state='error',detail='群身份存在冲突或尚未唯一核验，已暂停合并',next_at=?2+60
                    WHERE chat=?1 AND next_at<=?2 AND (state<>'running' OR started_at<?2-180)",params![title,now()])?;
                Ok(())
            }).await?;
        }
    }
    Ok(())
}
// Only evict the local, reproducible cache. Never delete a user import,
// the original archive, or any live message/receipt. Bound each transaction.
pub(super) async fn prune(s: &Store, stamp: i64) -> R<()> {
    let days: HashMap<_, _> = s
        .rules()
        .await?
        .into_iter()
        .map(|r| {
            let n = if r.policy["recall_enabled"] == false {
                30
            } else {
                r.policy["recall_days"]
                    .as_i64()
                    .unwrap_or(30)
                    .clamp(30, 365)
            };
            (r.chat, n)
        })
        .collect();
    let settings = s
        .run(|db| {
            let mut q = db.prepare("SELECT chat,lookback_days FROM history_settings")?;
            let rows = q
                .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?
                .collect::<Sql<Vec<_>>>()?;
            Ok(rows)
        })
        .await?;
    for (chat, lookback) in settings {
        let cutoff = stamp
            - days
                .get(&chat)
                .copied()
                .unwrap_or(30)
                .max(lookback)
                .clamp(30, 365)
                * DAY;
        s.run(move|db|{
            db.execute("DELETE FROM history_items WHERE seq IN
               (SELECT h.seq FROM history_items h WHERE h.chat=?1 AND h.first_seen<?2 AND h.source<>'export'
                AND NOT EXISTS(SELECT 1 FROM history_items a WHERE a.match_uid=h.uid)
                ORDER BY h.first_seen LIMIT 500)",params![chat,cutoff])?;
            Ok(())
        }).await?;
    }
    Ok(())
}
pub(crate) async fn watch(s: Arc<App>) {
    let _ = refresh_cache(&s.store).await;
    let mut next_prune = 0;
    loop {
        if now() >= next_prune {
            let _ = prune(&s.store, now()).await;
            next_prune = now() + 3600;
        }
        if tick(&s).await.is_err() {
            tracing::warn!("历史同步读取任务失败，稍后重试");
            tokio::time::sleep(Duration::from_secs(10)).await;
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
}
