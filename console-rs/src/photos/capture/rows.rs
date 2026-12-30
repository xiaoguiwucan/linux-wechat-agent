//! A Qt preview only names the last sender. A newly appended non-tail
//! picture must prove its own author before we can export it. Never attach
//! the next text's sender, and never overwrite an independent tail claim.
use super::*;
use crate::store::Rule;
use std::sync::Weak;

type Gate = tokio::sync::Mutex<()>;
static GATES: LazyLock<Mutex<HashMap<Key, Weak<Gate>>>> = LazyLock::new(Default::default);
static READY: LazyLock<Mutex<HashMap<Key, Receipt>>> = LazyLock::new(Default::default);
#[cfg(test)]
mod tests;

// Hash labels, not geometry or mutable tail-only metadata. Image labels
// change from "[图片]" to "图片" when the next message arrives.
fn mark(row: &Value) -> String {
    if CaptureProof::picture(row) {
        return String::new();
    }
    crate::store::hash(
        &json!([
            row["kind"],
            row["text"],
            row["quoted_target"],
            row["quote_text"]
        ])
        .to_string(),
    )
}

#[derive(Clone)]
struct Row {
    title: String,
    id: String,
    window: u64,
    members: u64,
    before: Vec<String>,
    after: Vec<String>,
    clock: String,
    started: Instant,
}

impl Row {
    fn candidate(v: &Value) -> bool {
        CaptureProof::picture(v)
            && v["image_candidate"] == true
            && v["own"] != true
            && v["quoted_target"].is_null()
    }
    fn read(frame: &Value, index: usize) -> Option<Self> {
        let title = sv(frame, "active");
        let messages = frame["messages"].as_array()?;
        if !available(frame) || title.is_empty() || !Self::candidate(messages.get(index)?) {
            return None;
        }
        let clock = messages[index..]
            .iter()
            .map(|r| sv(r, "time"))
            .find(|t| crate::multichat::recent_clock(t))
            .or_else(|| {
                // A following video or an unexpanded preview may have no
                // timestamp in the transcript. Only the known room's own
                // unique sidebar session may supply the clock, never author.
                let mut hits = frame["sessions"]
                    .as_array()?
                    .iter()
                    .filter(|s| s["name"] == title && s["duplicate"] != true);
                let clock = sv(hits.next()?, "time");
                (hits.next().is_none() && crate::multichat::recent_clock(&clock)).then_some(clock)
            })?;
        let row = Self {
            title,
            id: crate::recovery::image_uid(frame, index)?,
            window: frame["window_id"].as_u64()?,
            members: frame["members"].as_u64()?,
            before: messages[..index].iter().rev().take(24).map(mark).collect(),
            after: messages[index + 1..].iter().take(24).map(mark).collect(),
            clock,
            started: Instant::now(),
        };
        (row.locate(frame) == Some(index)).then_some(row)
    }
    fn key(&self) -> Key {
        (self.title.clone(), self.id.clone())
    }
    // Focusing the room or closing a quote can trim the top of the list.
    // Keep the complete known suffix after the target. Messages arriving
    // later need not have been present in the original sample.
    fn locate(&self, frame: &Value) -> Option<usize> {
        if !available(frame)
            || frame["window_id"] != self.window
            || frame["members"] != self.members
            || frame["active"] != self.title
        {
            return None;
        }
        let messages = frame["messages"].as_array()?;
        let marks: Vec<_> = messages.iter().map(mark).collect();
        let mut matches = messages.iter().enumerate().filter(|(i, m)| {
            if !Self::candidate(m) || !marks[*i + 1..].starts_with(&self.after) {
                return false;
            }
            let count = self.before.len().min(*i);
            if !marks[..*i]
                .iter()
                .rev()
                .take(count)
                .eq(&self.before[..count])
            {
                return false;
            }
            // A unique text neighbour can survive a completely cropped
            // prefix. Anonymous repeated image runs have no such proof.
            self.before[..count]
                .iter()
                .chain(&self.after)
                .any(|s| !s.is_empty())
                || (*i == self.before.len() && *i + 1 + self.after.len() == marks.len())
        });
        let (index, _) = matches.next()?;
        matches.next().is_none().then_some(index)
    }
    fn check(&self, frame: &Value, sender: &str) -> Option<usize> {
        let index = self.locate(frame)?;
        let name = sv(&frame["messages"][index], "sender");
        (name.is_empty() || name == sender).then_some(index)
    }
    fn photo(&self, sender: &str) -> Photo {
        Photo {
            sender: sender.into(),
            title: self.title.clone(),
            time: self.clock.clone(),
            seen: chrono::Utc::now().timestamp() - self.started.elapsed().as_secs() as i64,
            anchor: String::new(),
            fingerprint: crate::store::hash(
                &json!(["native-photo", self.title, sender, self.id]).to_string(),
            ),
        }
    }
}

#[derive(Clone)]
struct Receipt {
    row: Row,
    sender: String,
    uid: String,
}
impl Receipt {
    fn value(&self, index: usize) -> Value {
        json!({"index":index, "uid":self.row.id, "sender":self.sender,
            "message_uid":self.uid, "clock":self.row.clock})
    }
    fn latest(&self, states: &mut Ledger, frame: &Value, index: usize) {
        // Keep implicit follow-up questions on the just-verified picture,
        // without replacing a newer or still-running live tail capture.
        let key = (self.row.title.clone(), self.sender.clone());
        if let Some(old) = states.get_mut(&key).filter(|s| s.busy) {
            // A tail worker may start while the native path exports this
            // very row. Hand over the result while holding the export gate.
            if old.source.as_ref().is_some_and(|(photo, proof)| {
                proof.window == Some(self.row.window)
                    && proof.members == Some(self.row.members)
                    && proof.locate(photo, frame) == Some(index)
                    && self.row.check(frame, &self.sender) == Some(index)
            }) {
                old.shared_original = Some(self.uid.clone());
            }
            return;
        }
        if let Some(old) = latest(states, &key) {
            if old.updated.is_some_and(|t| t >= self.row.started)
                || (!old.capture_failed
                    && (old.row_id == self.row.id || old.shifted_id.as_ref() == Some(&self.row.id)))
                || frame["messages"].as_array().is_some_and(|rows| {
                    rows.iter().enumerate().skip(index + 1).any(|(i, m)| {
                        CaptureProof::picture(m)
                            && crate::recovery::image_uid(frame, i).is_some_and(|id| {
                                id == old.row_id || old.shifted_id.as_ref() == Some(&id)
                            })
                    })
                })
            {
                return;
            }
        }
        states.insert(
            key,
            State {
                id: self.uid.clone(),
                row_id: self.row.id.clone(),
                updated: Some(self.row.started),
                ..Default::default()
            },
        );
    }
}

fn get(key: &Key) -> Option<Receipt> {
    READY
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(key)
        .filter(|r| r.row.started.elapsed() <= MAX_WINDOW)
        .cloned()
}

// A cache hit with a changed window, author or position is a hard conflict,
// not permission to retry against an unrelated preview from the same group.
pub(super) fn witness(frame: &Value, index: usize) -> Option<Option<String>> {
    let key = (
        sv(frame, "active"),
        crate::recovery::image_uid(frame, index)?,
    );
    let receipt = get(&key)?;
    Some((receipt.row.check(frame, &receipt.sender) == Some(index)).then_some(receipt.sender))
}
pub(super) fn confirmed(title: &str, sender: &str, id: &str) -> R<Option<String>> {
    let Some(r) = get(&(title.into(), id.into())) else {
        return Ok(None);
    };
    if r.sender != sender {
        return Err("本图的已核验作者不同".into());
    }
    Ok(Some(r.uid))
}

// History deduplication can return the very same bytes with an older
// create_time. Only a verified live capture may renew that exact binding.
pub(in crate::photos) fn fresh_history(
    title: &str,
    sender: &str,
    context: &Value,
    id: &str,
    seconds: i64,
) -> bool {
    if !id.starts_with("wechat_history_") || seconds <= 0 || context["sender"] != sender {
        return false;
    }
    let limit = Duration::from_secs(seconds as u64);
    let row = sv(context, "uid");
    if let Some(r) = get(&(title.into(), row.clone())) {
        return r.sender == sender && r.uid == id && r.row.started.elapsed() <= limit;
    }
    let states = STATE.lock().unwrap_or_else(|e| e.into_inner());
    latest(&states, &(title.into(), sender.into())).is_some_and(|s| {
        !s.capture_failed
            && !s.busy
            && s.shared_original.as_deref() == Some(id)
            && (s.row_id == row || s.shifted_id.as_ref() == Some(&row))
            && s.updated.is_some_and(|t| t.elapsed() <= limit)
    })
}

fn gate(key: Key) -> Arc<Gate> {
    let mut gates = GATES.lock().unwrap_or_else(|e| e.into_inner());
    gates.retain(|_, g| g.strong_count() > 0);
    if let Some(g) = gates.get(&key).and_then(Weak::upgrade) {
        return g;
    }
    let g = Arc::new(Gate::default());
    gates.insert(key, Arc::downgrade(&g));
    g
}

// A row ID can change when Qt removes the tail clock. Serialize exports
// by group + verified author, separately from the per-row lookup gate.
// Never wait for a tail worker while holding its export gate.
pub(super) async fn export_gate(photo: &Photo) -> tokio::sync::OwnedMutexGuard<()> {
    gate((photo.title.clone(), format!("sender/{}", photo.sender)))
        .lock_owned()
        .await
}

fn tail_result(
    states: &Ledger,
    row: &Row,
    frame: &Value,
    index: usize,
    sender: &str,
) -> R<Option<String>> {
    let mut result = None;
    for ((group, who), state) in states {
        if *group != row.title || !state.updated.is_some_and(|t| t.elapsed() <= MAX_WINDOW) {
            continue;
        }
        let same_id = state.row_id == row.id || state.shifted_id.as_ref() == Some(&row.id);
        let pinned = state.source.as_ref().is_some_and(|(image, proof)| {
            proof.window == Some(row.window)
                && proof.members == Some(row.members)
                && proof.locate(image, frame) == Some(index)
        });
        if !same_id && !pinned {
            continue;
        }
        if who != sender || (state.source.is_some() && !pinned) {
            return Err("原图作者或来源窗口与首次采集不符".into());
        }
        if state.busy {
            return Err("同一张原图正在采集，已跳过重复导出".into());
        }
        if !state.capture_failed {
            result = Some(state.shared_original.as_ref().unwrap_or(&state.id).clone());
        }
    }
    Ok(result)
}

async fn export_row(
    app: &crate::App,
    rule: &Rule,
    row: &Row,
    photo: &Photo,
    chat: &str,
) -> R<Vec<u8>> {
    let attempts = clamp(&rule.policy, "image_capture_retries", 3, 0, 5);
    let mut retry = 0;
    loop {
        if grant(app, rule, Some(photo)).await? != chat {
            return Err("采集期间群标识已变化".into());
        }
        let result = app
            .desktop
            .capture_photo(
                &row.title,
                Some(row.window),
                &photo.sender,
                (&row.clock, ""),
                max_bytes(&rule.policy),
                |live| row.check(live, &photo.sender),
            )
            .await;
        let Err(error) = &result else { return result };
        let Some(pause) = retry_delay(error, retry, attempts, row.started.elapsed()) else {
            return result;
        };
        crate::trace::emit(
            &row.title,
            &photo.sender,
            "capture",
            "wait",
            &format!("补取第 {} 次重试，{error}", retry + 1),
            row.started.elapsed().as_millis() as u64,
        );
        tokio::time::sleep(pause).await;
        retry += 1;
    }
}

async fn grant(app: &crate::App, rule: &Rule, image: Option<&Photo>) -> R<String> {
    let current = app
        .store
        .for_chat(&rule.chat)
        .await?
        .filter(enabled)
        .ok_or("本群已停止采集图片")?;
    if json!(current) != json!(rule) || crate::discovery::ambiguous(&rule.chat) {
        return Err("群配置或群名已变化".into());
    }
    let config = app.models.settings()?;
    let chat = crate::scope::group_id(&rule.chat)?;
    if chat != crate::maintenance::workspace_id(&rule.chat) {
        return Err("本群尚未同步工作台成员".into());
    }
    if let Some(photo) = image {
        if photo.sender.trim().is_empty()
            || photo.sender == current.self_name
            || matches!(
                photo.sender.to_ascii_lowercase().as_str(),
                "我" | "自己" | "me" | "you" | "系统消息"
            )
        {
            return Err("图片作者未通过核验".into());
        }
        authorize(&config, &current, photo)?;
        photo.verify_member(&mem_db(&chat)?.ok_or("群目录尚未就绪")?, &chat)?;
    } else {
        let cfg = crate::scope::merged(&rule.chat, &rule.policy, &config)?;
        crate::policy::available(&cfg)?;
        if cfg["enabled"] != true || cfg["image_capture"] != true {
            return Err("本群未授权图片采集".into());
        }
    }
    Ok(chat)
}

fn original(chat: &str, id: &str, sender: &str) -> R<Option<String>> {
    let db = mem_db(chat)?.ok_or("群目录尚未就绪")?;
    let Some((uid, author)) = local::verified_history(&crate::runtime(), &db, chat, id)? else {
        return Ok(None);
    };
    if author != sender {
        return Err("原图与核验作者不一致".into());
    }
    Ok(Some(uid))
}

async fn capture(
    app: &Arc<crate::App>,
    rule: &Rule,
    row: &Row,
    frame: &Value,
    index: usize,
) -> R<Receipt> {
    let gate = gate(row.key());
    let _single = gate.lock().await;
    let chat = grant(app, rule, None).await?;
    if let Some(saved) = get(&row.key()) {
        if saved.row.check(frame, &saved.sender) != Some(index) {
            return Err("图片位置或来源窗口已变化".into());
        }
        grant(app, rule, Some(&row.photo(&saved.sender))).await?;
        if original(&chat, &saved.uid, &saved.sender)?.is_none() {
            return Err("已登记的原图不再可用".into());
        }
        return Ok(saved);
    }

    // A tail worker can already own the original. Reuse its exact proof
    // even if the timestamp was replaced with a divider on the next poll.
    if index + 1 == frame["messages"].as_array().map_or(0, Vec::len)
        && Photo::parse(frame).is_some()
    {
        observe(app, frame);
    }
    let existing = image_witness(frame, index);
    let sender = match existing.as_ref() {
        Some(name) => name.clone(),
        None => {
            crate::trace::emit(&row.title, "", "capture", "wait", "正在核验原图引用作者", 0);
            app.desktop
                .image_author(&row.title, row.window, |live| row.locate(live))
                .await?
        }
    };
    if row.check(frame, &sender) != Some(index) {
        return Err("原图作者与当前图片行不符".into());
    }
    let photo = row.photo(&sender);
    grant(app, rule, Some(&photo)).await?;
    let context = json!({"sender":sender, "uid":row.id});
    let prior = if existing.is_some() {
        if capture_pending(&row.title, &sender) {
            wait_for_capture(&row.title, &sender).await?;
        }
        followup_claim(&row.title, &sender, &context)?
    } else {
        None
    };
    let _export = export_gate(&photo).await;
    let prior = match prior {
        Some(id) => Some(id),
        None => tail_result(
            &STATE.lock().unwrap_or_else(|e| e.into_inner()),
            row,
            frame,
            index,
            &sender,
        )?,
    };
    let uid = if let Some(id) = prior {
        original(&chat, &id, &sender)?.ok_or("已登记图片未能核实原图")?
    } else {
        // A minute + repeated labels can collide across restarts. With no
        // live witness, require the actual exported bytes to match before
        // reusing any existing gallery original, even with a matching ID.
        let bytes = export_row(app, rule, row, &photo, &chat).await?;
        let _write = app.write.lock().await;
        if grant(app, rule, Some(&photo)).await? != chat {
            return Err("采集期间群标识已变化".into());
        }
        let stored = local::captured(&chat, &photo, &bytes, (&row.id, None))?;
        let id = sv(&stored, "message_uid");
        if id.is_empty() {
            return Err("未能确认原图入库".into());
        }
        if id == photo.uid() && stored["duplicate"] != true {
            if let Ok(permit) = JOBS.try_acquire() {
                let app = Arc::clone(app);
                tokio::spawn(async move {
                    let _permit = permit;
                    if analyze_new(&app, &chat, &photo).await.is_err() {
                        crate::trace::emit(
                            &photo.title,
                            &photo.sender,
                            "vision",
                            "error",
                            "已取得原图，后台分析未完成",
                            0,
                        );
                    }
                });
            }
        }
        id
    };
    let saved = Receipt {
        row: row.clone(),
        sender,
        uid,
    };
    {
        let mut ready = READY.lock().unwrap_or_else(|e| e.into_inner());
        ready.retain(|_, r| r.row.started.elapsed() <= MAX_WINDOW);
        ready.insert(row.key(), saved.clone());
    }
    saved.latest(
        &mut STATE.lock().unwrap_or_else(|e| e.into_inner()),
        frame,
        index,
    );
    Ok(saved)
}

/// Only the scheduler knows which rows are new. Keep its original frame
/// immutable and release its locks before calling. If a caller times out,
/// the short desktop operation must still finish removing its own quote.
pub(crate) async fn acquire_row(
    app: &Arc<crate::App>,
    rule: &Rule,
    frame: &Value,
    index: usize,
) -> R<Value> {
    if !enabled(rule) || frame["active"] != rule.chat {
        return Err("目标群与图片采集规则不一致".into());
    }
    let Some(row) = Row::read(frame, index) else {
        let detail = "图片行不可用、已过期或不唯一";
        crate::trace::emit(&rule.chat, "", "capture", "skip", detail, 0);
        return Err(detail.into());
    };
    let (app, rule, frame) = (Arc::clone(app), rule.clone(), frame.clone());
    let trace_id = crate::trace::current(&rule.chat, "");
    let worker = tokio::spawn(crate::trace::scope(trace_id, async move {
        let result = capture(&app, &rule, &row, &frame, index).await;
        let ms = row.started.elapsed().as_millis() as u64;
        match &result {
            Ok(r) => crate::trace::emit(
                &row.title,
                &r.sender,
                "capture",
                "ok",
                "已核验图片作者与对应原图",
                ms,
            ),
            Err(e) => crate::trace::emit(&row.title, "", "capture", "error", e, ms),
        }
        result.map(|r| r.value(index))
    }));
    tokio::time::timeout(REPLY_WAIT, worker)
        .await
        .map_err(|_| "原图仍在后台核验，未使用更早的图片".to_owned())?
        .map_err(|_| "图片取证任务未完成".to_owned())?
}
