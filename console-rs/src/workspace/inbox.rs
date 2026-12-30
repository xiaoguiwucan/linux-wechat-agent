//! Keep receiving while WeChat has the input lease. Intermediate reads
//! can supply authors in an ordered burst, never permission to send.
use super::*;

pub(super) async fn submit(
    s: &Arc<App>,
    chat: &str,
    body: &str,
    revision: &str,
    quote: Option<&Quote>,
    mode: &str,
) -> R<Value> {
    let watch = crate::desktop::EchoWatch::default();
    let send = s.desktop.send_watched(chat, body, revision, quote, &watch);
    if mode != "auto" || cfg!(test) {
        return send.await;
    }
    let receive = async {
        let mut names = vec![chat.to_owned()];
        if let Ok(rules) = s.store.rules().await {
            names.extend(
                rules
                    .into_iter()
                    .filter(|r| {
                        r.mode != "off" && r.chat != chat && r.policy["window_monitor"] != false
                    })
                    .take(15)
                    .map(|r| r.chat),
            );
        }
        loop {
            tokio::time::sleep(Duration::from_millis(250)).await;
            if let Ok(samples) = s.desktop.receive_only(&names, &watch, body).await {
                s.monitor.lock().await.scheduler.accept_samples(samples);
            }
        }
    };
    // Only the GET-only sibling can be dropped on completion. A delayed
    // sampler is never allowed to interrupt a partially typed message.
    tokio::select! { biased; result=send=>result, _=receive=>unreachable!() }
}

pub(super) async fn bind_images(
    s: &Arc<App>,
    r: &Rule,
    f: &Value,
    turns: &mut [crate::burst::Turn],
    epoch: u64,
) {
    if r.policy["image_capture"] != true || r.mode == "off" || r.strategy != "persona" {
        return;
    }
    for turn in turns {
        let ctx = &turn.newest["image_context"];
        let Some(i) = ctx["recover_index"].as_u64().map(|n| n as usize) else {
            continue;
        };
        if ctx["blocked"] != true || !s.monitor.lock().await.unchanged(&r.chat, epoch) {
            continue;
        }
        let id = text(&turn.newest, "trace_id").to_owned();
        crate::trace::scope(id, async {
            let start = Instant::now();
            let ok = match crate::photos::acquire_row(s, r, f, i).await {
                Ok(v)
                    if v["sender"] == turn.newest["sender"]
                        && v["uid"] == turn.newest["image_context"]["recover_uid"] =>
                {
                    crate::multichat::rebind_photo(r, f, turn, i)
                }
                _ => false,
            };
            crate::trace::emit(
                &r.chat,
                text(&turn.newest, "sender"),
                "merge",
                if ok { "ok" } else { "skip" },
                if ok {
                    "微信引用已核验图片作者和原图，已合并本轮图文"
                } else {
                    "图片或作者无法唯一核验，不借用其他图片"
                },
                start.elapsed().as_millis() as u64,
            );
        })
        .await;
    }
}

pub(super) struct Probe {
    token: u64,
    id: String,
    body: String,
    quote: Option<Quote>,
    start: Instant,
    next: Instant,
    sender: String,
    trace: String,
}
impl Probe {
    pub(super) fn new(token: u64, id: &str, body: &str, q: Option<&Quote>, input: &Value) -> Self {
        let start = Instant::now();
        Self {
            token,
            id: id.into(),
            body: body.into(),
            quote: q.map(|q| Quote {
                sender: q.sender.clone(),
                text: q.text.clone(),
            }),
            start,
            next: start,
            sender: text(input, "reply_sender").to_owned(),
            trace: text(input, "trace_id").to_owned(),
        }
    }
}
/// One read per poll at most. No replay on restart or when a room changes.
/// A stale or inconclusive receipt stays uncertain and blocks resubmission.
pub(super) async fn reconcile(s: &Arc<App>) {
    let (name, p) = {
        let mut m = s.monitor.lock().await;
        m.probes
            .retain(|_, v| v.start.elapsed() < Duration::from_secs(45));
        let Some(name) = m
            .probes
            .iter()
            .filter(|(_, p)| p.next <= Instant::now())
            .min_by_key(|(_, p)| p.next)
            .map(|(k, _)| k.clone())
        else {
            return;
        };
        (name.clone(), m.probes.remove(&name).unwrap())
    };
    let mut p = p;
    match tokio::time::timeout(
        Duration::from_millis(950),
        s.desktop.recheck_echo(&name, p.token),
    )
    .await
    {
        Ok(Ok(Some(false))) => return,
        Ok(Ok(Some(true))) => {}
        _ => {
            p.next = Instant::now() + Duration::from_millis(1450);
            s.monitor.lock().await.probes.entry(name).or_insert(p);
            return;
        }
    }
    let native = p.quote.is_some();
    if s.store
        .reconcile_echo(p.id.clone(), p.body.clone(), p.quote)
        .await
        .is_err()
    {
        return;
    }
    let mut m = s.monitor.lock().await;
    let update = |v: &mut Value| {
        if v["request_id"] == p.id {
            v["delivery"] = json!("confirmed");
            v["delivery_reason"] = json!("通过微信回显复核，未重新发送");
        }
    };
    if let Some(d) = m.decisions.get_mut(&name) {
        update(d);
    }
    update(&mut m.last_decision);
    m.scheduler.confirmed_echo(&name);
    drop(m);
    crate::trace::scope(p.trace, async {
        crate::trace::audit::delivered(
            &name,
            &p.sender,
            native,
            p.start.elapsed().as_millis() as u64,
        );
    })
    .await;
}

/// Message selection never waits for a background album. Each row needs
/// its own verified card. An album never implies a reply to each picture.
pub(super) fn archive(s: &Arc<App>, r: &Rule, frame: Value, indices: Vec<usize>, epoch: u64) {
    if r.policy["image_capture"] != true || r.mode == "off" {
        return;
    }
    let app = s.clone();
    let rule = r.clone();
    tokio::spawn(async move {
        for i in indices {
            if !app.monitor.lock().await.unchanged(&rule.chat, epoch) {
                break;
            }
            if crate::photos::image_witness(&frame, i).is_some() {
                continue;
            }
            let _ = crate::photos::acquire_row(&app, &rule, &frame, i).await;
        }
    });
}
