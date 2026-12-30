//! One worker per active room. The capture loop only enqueues verified
//! snapshots. No model or delay holds the monitor, store or desktop lock.
use super::*;
use futures_util::FutureExt;
use std::{
    collections::{BTreeMap, VecDeque},
    future::Future,
    panic::AssertUnwindSafe,
};
use tokio::sync::{oneshot, watch};

pub(super) struct Batch {
    pub rule: Rule,
    pub frame: Value,
    pub turns: Vec<crate::burst::Turn>,
    pub epoch: u64,
    pub seed: String,
    pub recheck: Option<i64>,
    pub received: Instant,
}

impl Batch {
    fn direct(&self) -> bool {
        self.recheck.is_some()
            || self.turns.iter().any(|t| {
                !text(&t.newest, "self_mention").is_empty()
                    || crate::conversation::quotes_self(&t.newest, &self.rule.self_name)
                    || (!self.rule.self_name.is_empty()
                        && crate::conversation::bound_mention(
                            text(&t.newest, "text"),
                            &self.rule.self_name,
                        ))
            })
    }
    fn expired(&self) -> bool {
        // TTL applies to *waiting*, not generation, and must never expire
        // explicit @ requests. All sends still undergo fresh verification.
        !self.direct()
            && self.received.elapsed().as_secs()
                >= self.rule.policy["async_queue_ttl_seconds"]
                    .as_u64()
                    .unwrap_or(120)
                    .clamp(15, 600)
    }
}

fn limit(rule: &Rule) -> usize {
    rule.policy["async_queue_limit"]
        .as_u64()
        .unwrap_or(8)
        .clamp(1, 32) as usize
}

struct Job {
    batch: Batch,
    done: oneshot::Sender<R<()>>,
}

#[derive(Default)]
struct Lane {
    waiting: VecDeque<Job>,
    previous: Option<follow::Previous>,
    // Newest *accepted* snapshot plus strictly confirmed self echoes.
    // Never use an arbitrary live desktop update to extend a direct turn.
    latest: Value,
    echoes: Vec<String>,
    running: bool,
    started: Option<Instant>,
    phase: &'static str,
    cancel: watch::Sender<()>,
    completed: u64,
    expired: u64,
    rejected: u64,
    failed: u64,
    last_error: String,
    last_error_at: String,
    last_ms: u64,
}

impl Lane {
    fn error(&mut self, reason: &str) {
        self.last_error = reason.chars().take(180).collect();
        self.last_error_at = chrono::Utc::now().to_rfc3339();
    }
    fn invalidate(&mut self) {
        self.previous = None;
        self.cancel.send_replace(());
        self.latest = Value::Null;
        self.echoes.clear();
        let reason = "本群设置已变更，取消排队中的任务";
        if !self.waiting.is_empty() {
            self.rejected += self.waiting.len() as u64;
            self.error(reason);
        }
        for job in self.waiting.drain(..) {
            let _ = job.done.send(Err(reason.into()));
        }
    }
    fn push(&mut self, mut job: Job) -> Result<Option<Job>, Box<Job>> {
        let direct = job.batch.direct();
        // A priority @ must not overtake its question while both are
        // waiting behind another task. Transfer that turn into the direct job.
        if direct
            && self
                .waiting
                .back()
                .and_then(|j| follow::Previous::remember(&j.batch))
                .is_some_and(|p| p.connect(&mut job.batch))
        {
            if let Some(folded) = self.waiting.pop_back() {
                let _ = folded.done.send(Ok(()));
            }
        }
        let mut displaced = None;
        let first_normal = self.waiting.iter().position(|j| !j.batch.direct());
        if self.waiting.len() >= limit(&job.batch.rule) {
            match (direct, first_normal) {
                (true, Some(index)) => displaced = self.waiting.remove(index),
                _ => return Err(Box::new(job)),
            }
        }
        self.latest = job.batch.frame.clone();
        self.echoes.clear();
        // FIFO within each class; a direct address takes precedence over
        // casual chatter, but never interrupts an in-flight submission.
        if let (true, Some(index)) = (direct, first_normal) {
            self.waiting.insert(index, job);
        } else {
            self.waiting.push_back(job);
        }
        Ok(displaced)
    }
    fn take(&mut self) -> Option<Job> {
        let job = self.waiting.pop_front();
        if job.is_none() {
            self.latest = Value::Null;
            self.echoes.clear();
        }
        self.running = job.is_some();
        self.started = job.as_ref().map(|_| Instant::now());
        self.phase = if self.running { "planning" } else { "idle" };
        job
    }
}

#[derive(Default)]
pub(super) struct Queues(BTreeMap<String, Lane>);

impl Queues {
    pub(super) fn connect(&mut self, batch: &mut Batch) {
        if let Some(previous) = self
            .0
            .get_mut(&batch.rule.chat)
            .and_then(|l| l.previous.take())
        {
            if batch
                .turns
                .first()
                .is_some_and(|t| t.newest["prior_request"].is_null())
            {
                previous.connect(batch);
            }
        }
    }
    pub(super) fn remember(&mut self, batch: &Batch) {
        if let Some(lane) = self.0.get_mut(&batch.rule.chat) {
            lane.previous = follow::Previous::remember(batch);
        }
    }
    pub(super) fn verified(&self, rule: &Rule, live: &Value) -> bool {
        self.0.get(&rule.chat).is_some_and(|lane| {
            lane.running && still_visible(rule, &lane.latest, live, &lane.echoes, 0)
        })
    }
    pub(super) fn confirmed(&mut self, chat: &str, echo: &str) {
        if let Some(lane) = self.0.get_mut(chat).filter(|l| l.running) {
            lane.echoes.push(echo.to_owned());
        }
    }
    pub fn busy(&self) -> bool {
        self.0.values().any(|l| l.running)
    }
    pub fn clear(&mut self) {
        self.0.values_mut().for_each(Lane::invalidate);
        self.0.retain(|_, lane| lane.running);
    }
    pub fn invalidate(&mut self, chat: &str) {
        if let Some(lane) = self.0.get_mut(chat) {
            lane.invalidate();
            if !lane.running {
                self.0.remove(chat);
            }
        }
    }
    /// A full lane can still accept a direct address if any waiting
    /// item is ordinary. Otherwise leave the batch in its merge window.
    pub fn full(&self, rules: &[Rule]) -> BTreeMap<String, bool> {
        rules
            .iter()
            .filter_map(|r| {
                let lane = self.0.get(&r.chat)?;
                (lane.waiting.len() >= limit(r)).then(|| {
                    (
                        r.chat.clone(),
                        lane.waiting.iter().any(|j| !j.batch.direct()),
                    )
                })
            })
            .collect()
    }
    pub fn info(&self, rule: &Rule) -> Value {
        let idle = Lane::default();
        let lane = self.0.get(&rule.chat).unwrap_or(&idle);
        json!({
            "running":lane.running,
            "phase":if lane.running {lane.phase} else {"idle"},
            "queued":lane.waiting.len(),
            "priority_queued":lane.waiting.iter().filter(|j| j.batch.direct()).count(),
            "saturated":lane.waiting.len()>=limit(rule),
            "oldest_seconds":lane.waiting.iter().map(|j| j.batch.received.elapsed().as_secs()).max().unwrap_or(0),
            "active_seconds":lane.started.map_or(0, |t| t.elapsed().as_secs()),
            "completed":lane.completed,"expired":lane.expired,"rejected":lane.rejected,"failed":lane.failed,
            "last_error":lane.last_error,"last_error_at":lane.last_error_at,"last_ms":lane.last_ms
        })
    }
    pub fn submit(&mut self, s: &Arc<App>, batch: Batch) -> R<oneshot::Receiver<R<()>>> {
        let chat = batch.rule.chat.clone();
        let lane = self.0.entry(chat.clone()).or_default();
        let (done, receiver) = oneshot::channel();
        let displaced = match lane.push(Job { batch, done }) {
            Ok(displaced) => displaced,
            Err(job) => {
                let reason = "群任务队列已满，未提交该批次";
                lane.rejected += 1;
                lane.error(reason);
                record_skip(s, *job, reason);
                return Err(reason.into());
            }
        };
        if let Some(job) = displaced {
            let reason = "队列已满，普通批次为明确 @ 本人让位";
            lane.rejected += 1;
            lane.error(reason);
            record_skip(s, job, reason);
        }
        if !lane.running {
            lane.running = true;
            lane.phase = "queued";
            tokio::spawn(worker(s.clone(), chat));
        }
        Ok(receiver)
    }
}

fn record_skip(s: &Arc<App>, job: Job, reason: &'static str) {
    let s = s.clone();
    let chat = job.batch.rule.chat.clone();
    let detail = json!({"chat":chat,"time":chrono::Utc::now().to_rfc3339(),
        "self_mention":job.batch.direct(),"decision":"silent","delivery":"skipped","reason":reason,
        "request_id":job.batch.seed,"message_source":"async_queue"});
    let _ = job.done.send(Err(reason.into()));
    tokio::spawn(async move {
        if s.store.log_decision(chat, detail).await.is_err() {
            tracing::warn!("群异步任务跳过记录写入失败");
        }
    });
}

async fn worker(s: Arc<App>, chat: String) {
    loop {
        let job = {
            let mut m = s.monitor.lock().await;
            let Some(lane) = m.jobs.0.get_mut(&chat) else {
                return;
            };
            let Some(job) = lane.take() else { return };
            if job.batch.expired() {
                let reason = "普通批次排队超时，已跳过投递";
                lane.expired += 1;
                lane.error(reason);
                record_skip(&s, job, reason);
                continue;
            }
            job
        };
        let epoch = job.batch.epoch;
        let result = AssertUnwindSafe(process(&s, job.batch))
            .catch_unwind()
            .await
            .unwrap_or_else(|_| Err("群任务执行中断，请核对微信投递记录".into()));
        let mut m = s.monitor.lock().await;
        let unchanged = m.unchanged(&chat, epoch);
        if let Some(lane) = m.jobs.0.get_mut(&chat) {
            lane.last_ms = lane
                .started
                .take()
                .map_or(0, |t| t.elapsed().as_millis() as u64);
            if unchanged {
                match &result {
                    Ok(()) => lane.completed += 1,
                    Err(reason) => {
                        lane.failed += 1;
                        lane.error(reason);
                        tracing::warn!(group = %hash(&chat), "群异步任务未完成，请查看工作台诊断");
                    }
                }
            }
        }
        let _ = job.done.send(result);
    }
}

/// Only cancellable phases subscribe to this signal. Never drop a desktop
/// operation after typing has begun, even if the timeout is reached.
pub(super) async fn phase(
    s: &App,
    chat: &str,
    epoch: u64,
    phase: &'static str,
) -> R<watch::Receiver<()>> {
    let mut m = s.monitor.lock().await;
    if !m.unchanged(chat, epoch) {
        return Err("群规则已变更，任务已取消".into());
    }
    let lane = m.jobs.0.get_mut(chat).ok_or("群任务已停止")?;
    lane.phase = phase;
    Ok(lane.cancel.subscribe())
}

pub(super) async fn plan<T>(
    s: &App,
    rule: &Rule,
    epoch: u64,
    future: impl Future<Output = R<T>>,
) -> R<T> {
    let seconds = rule.policy["async_plan_timeout_seconds"]
        .as_u64()
        .unwrap_or(60)
        .clamp(10, 180);
    let mut cancel = phase(s, &rule.chat, epoch, "planning").await?;
    tokio::select! {
        _ = cancel.changed() => Err("群规则已变更，取消生成回复".into()),
        result = tokio::time::timeout(Duration::from_secs(seconds), future) =>
            result.map_err(|_| format!("生成超过 {seconds} 秒，未发送回复"))?,
    }
}

pub(super) async fn delay(s: &App, chat: &str, epoch: u64, wait: Duration) -> R<()> {
    let mut cancel = phase(s, chat, epoch, "delay").await?;
    tokio::select! {
        _ = cancel.changed() => Err("群规则已变更，取消待发送草稿".into()),
        _ = tokio::time::sleep(wait) => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(id: &str, direct: bool) -> Job {
        let rule = Rule {
            chat: "演练群".into(),
            self_name: "小风".into(),
            policy: json!({"async_queue_limit":2,"async_queue_ttl_seconds":15}),
            ..Default::default()
        };
        let newest = json!({"sender":"甲","kind":"text","text":if direct {"@小风\u{2005}在吗"} else {"好的"}});
        Job {
            batch: Batch {
                rule,
                seed: id.into(),
                epoch: 1,
                recheck: None,
                received: Instant::now() - Duration::from_secs(16),
                frame: json!({"active":"演练群","messages":[newest]}),
                turns: vec![crate::burst::Turn {
                    anchor: 0,
                    newest,
                    transcript: vec![],
                }],
            },
            done: oneshot::channel().0,
        }
    }

    #[test]
    fn saturated_queue_reserves_direct_turns_and_preserves_their_order() {
        let mut lane = Lane::default();
        assert!(job("ordinary", false).batch.expired());
        assert!(!job("direct", true).batch.expired());
        assert!(lane.push(job("one", false)).is_ok());
        assert!(lane.push(job("two", true)).is_ok());
        assert!(lane.push(job("three", false)).is_err());
        let displaced = lane.push(job("four", true)).ok().flatten().unwrap();
        assert_eq!(displaced.batch.seed, "one");
        let rule = displaced.batch.rule;
        let mut queues = Queues::default();
        queues.0.insert(rule.chat.clone(), lane);
        assert!(!queues.full(std::slice::from_ref(&rule))[&rule.chat]);
        assert_eq!(queues.info(&rule)["priority_queued"], 2);
        let lane = queues.0.get_mut(&rule.chat).unwrap();
        assert_eq!(lane.take().unwrap().batch.seed, "two");
        assert_eq!(lane.take().unwrap().batch.seed, "four");
        assert!(lane.take().is_none());
        assert!(lane.latest.is_null());
    }

    #[test]
    fn policy_accepts_only_bounded_integer_queue_and_planning_settings() {
        for (key, min, max) in [
            ("async_queue_limit", 1, 32),
            ("async_queue_ttl_seconds", 15, 600),
            ("async_plan_timeout_seconds", 10, 180),
        ] {
            for n in [json!(min), json!(max)] {
                assert!(crate::store::validate_policy(&json!({(key):n})).is_ok());
            }
            for n in [
                json!(min - 1),
                json!(max + 1),
                json!(min as f64 + 0.5),
                json!("30"),
                Value::Null,
            ] {
                assert!(crate::store::validate_policy(&json!({(key):n})).is_err());
            }
        }
    }

    #[test]
    fn detached_append_needs_a_unique_overlapping_anchor() {
        let old = json!({"window_id":7,"active":"演练群","members":3,"detached_verified":true,
          "messages":[{"text":"旧话题"},{"text":"问题甲","kind":"text","sender":"甲"}]});
        let mut new = old.clone();
        new["messages"] = json!([{"text":"问题甲","kind":"text","sender":""},{"text":"问题乙","kind":"text","sender":"乙"}]);
        assert!(appended_to(&old, &new, 1));
        assert!(!appended_to(&old, &new, 0));
        new["messages"][0]["sender"] = json!("乙");
        assert!(!appended_to(&old, &new, 1));
        new["messages"][0]["sender"] = json!("甲");
        new["window_id"] = json!(5);
        assert!(!appended_to(&old, &new, 1));
    }

    #[test]
    fn an_append_requires_a_witness_and_preserves_the_earlier_body_sender_and_members() {
        let old = json!({"window_id":7,"active":"演练群","members":3,
            "messages":[{"sender":"甲","kind":"text","text":"原句"}]});
        let mut live = old.clone();
        live["messages"]
            .as_array_mut()
            .unwrap()
            .push(json!({"sender":"乙","kind":"text","text":"另一个问题"}));
        assert!(appended_to(&old, &live, 0));
        assert!(!Queues::default().verified(&job("a", true).batch.rule, &live));
        for (pointer, bad) in [
            ("/members", json!(4)),
            ("/active", json!("另一群")),
            ("/window_id", json!(8)),
            ("/messages/0/text", json!("已修改")),
            ("/messages/0/sender", json!("丙")),
            ("/messages/0/kind", json!("image")),
        ] {
            let mut changed = live.clone();
            *changed.pointer_mut(pointer).unwrap() = bad;
            assert!(!appended_to(&old, &changed, 0), "{pointer}");
        }
    }
}
