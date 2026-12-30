//! Admit a verified preview tail or a specific row attested by its own
//! native quote. A later message never supplies the author of a picture.
mod rows;
use super::*;
pub(crate) use rows::acquire_row;
pub(super) use rows::fresh_history;
use std::sync::{Arc, LazyLock};
type R<T> = Result<T, String>;

#[derive(Default)]
struct State {
    id: String,
    shared_original: Option<String>,
    row_id: String,
    source: Option<(Photo, CaptureProof)>,
    shifted_id: Option<String>,
    capture_failed: bool,
    busy: bool,
    held: bool,
    retries_left: Option<i64>,
    resume: Arc<tokio::sync::Notify>,
    updated: Option<Instant>,
    error: String,
}
type Key = (String, String);
type Ledger = HashMap<Key, State>;
static STATE: LazyLock<Mutex<Ledger>> = LazyLock::new(Default::default);
const MAX_WINDOW: Duration = Duration::from_secs(3600);
// A foreground reply may leave the export running. Never cancel a worker
// while it owns a native context menu or Save As dialog.
const REPLY_WAIT: Duration = Duration::from_secs(7);

fn register(states: &mut Ledger, key: &Key, uid: &str) -> bool {
    states.retain(|_, state| state.updated.is_some_and(|t| t.elapsed() <= MAX_WINDOW));
    if states.get(key).is_some_and(|state| state.id == uid) {
        return false;
    }
    // Register a new claim before waiting for the desktop. Older results
    // must not clear a new claim, even when the sender has not changed.
    if let Some(old) = states.get(key) {
        old.resume.notify_one();
    }
    states.insert(
        key.clone(),
        State {
            id: uid.to_owned(),
            busy: true,
            updated: Some(Instant::now()),
            ..Default::default()
        },
    );
    true
}
fn finish(states: &mut Ledger, key: &Key, uid: &str, error: Option<String>) {
    if let Some(state) = states.get_mut(key).filter(|state| state.id == uid) {
        state.busy = false;
        state.held = false;
        state.capture_failed = error.is_some();
        state.error = error.unwrap_or_default();
    }
}

fn current(image: &Photo) -> bool {
    STATE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&(image.title.clone(), image.sender.clone()))
        .is_some_and(|state| state.id == image.uid())
}

pub(super) fn max_bytes(policy: &Value) -> usize {
    clamp(policy, "image_max_mb", 8, 1, 8) as usize * 1_000_000
}

#[derive(Clone)]
pub(super) struct Photo {
    pub(super) title: String,
    pub(super) sender: String,
    pub(super) seen: i64,
    pub(super) time: String,
    pub(super) fingerprint: String,
    pub(super) anchor: String,
}
pub(super) fn available(frame: &Value) -> bool {
    ["verified", "group", "logged_in"]
        .iter()
        .all(|k| frame[*k] == true)
        && (frame["detached_verified"] == true
            || (frame["focused"] == true && frame["editable"] == true))
        && ["searching", "draft", "popup", "panel_open"]
            .iter()
            .all(|k| frame[*k] == false)
}
impl Photo {
    fn parse(frame: &Value) -> Option<Self> {
        let rows = frame["messages"].as_array()?;
        let last = rows.last()?;
        if last["kind"] != "image"
            || last["own"] == true
            || (last.get("quoted_target").is_some() || last.get("quoted_image_sha").is_some())
                && (!crate::multichat::quoted_photo(last)
                    || !frame["window_id"].is_u64()
                    || !frame["members"].is_u64())
            || !matches!(last["text"].as_str()?, "[图片]" | "[Image]")
            || !available(frame)
        {
            return None;
        }
        let title = sv(frame, "active");
        let sender = sv(last, "sender");
        let time = sv(last, "time");
        if title.is_empty()
            || sender.is_empty()
            || sender.chars().count() > 128
            || sender.chars().any(char::is_control)
            || matches!(
                sender.to_lowercase().as_str(),
                "我" | "自己" | "you" | "me" | "系统消息"
            )
            || !crate::multichat::recent_clock(&time)
        {
            return None;
        }
        // WeChat offers no server id. Hash a bounded transcript tail and the
        // minute. Indistinguishable repeats collapse rather than being guessed.
        let mark = rows
            .iter()
            .rev()
            .take(4)
            .map(|r| &r["text"])
            .collect::<Vec<_>>();
        let seen = chrono::Utc::now().timestamp();
        let day = (seen + 28800) / 86400;
        let run = rows
            .iter()
            .rev()
            .take_while(|r| CaptureProof::picture(r))
            .count();
        let fingerprint = if crate::multichat::quoted_photo(last) {
            crate::store::hash(
                &json!([
                    "quoted",
                    day,
                    title,
                    sender,
                    time,
                    mark,
                    run,
                    last["quoted_image_sha"]
                ])
                .to_string(),
            )
        } else if run > 4 {
            crate::store::hash(&json!([day, title, sender, time, mark, run]).to_string())
        } else {
            crate::store::hash(&json!([day, title, sender, time, mark]).to_string())
        };
        let anchor = rows
            .iter()
            .rev()
            .nth(1)
            .filter(|r| r["kind"] == "text" && r.get("quoted_target").is_none())
            .and_then(|r| r["text"].as_str())
            .filter(|s| !s.is_empty())
            .map(crate::store::hash)
            .unwrap_or_default();
        Some(Self {
            title,
            sender,
            time,
            seen,
            fingerprint,
            anchor,
        })
    }
    pub(super) fn uid(&self) -> String {
        format!("wechat_{}", self.fingerprint)
    }
    pub(super) fn verify_member(&self, db: &Connection, chat: &str) -> R<()> {
        if chat!=crate::maintenance::workspace_id(&self.title) || self.sender.is_empty()
            || db.query_row("SELECT COUNT(*) FROM chat_members m JOIN workspace_progress p ON p.chat=m.chat_username
                    WHERE m.chat_username=?1 AND m.display_name=?2 AND p.active=1",params![chat,self.sender],|r|r.get::<_,i64>(0))
                    .map_err(db_err)?!=1 {
            return Err("无法核对唯一发言人，请同步本群成员".into())
        }
        Ok(())
    }
}

// A focus change can add or crop older rows. Match the overlapping
// transcript immediately before a candidate, retaining picture positions,
// but never treating an anonymous picture label as a text anchor.
#[derive(Clone)]
struct CaptureProof {
    window: Option<u64>,
    members: Option<u64>,
    prior: Vec<String>,
    quoted: Option<String>,
}
impl CaptureProof {
    fn picture(row: &Value) -> bool {
        (row["kind"] == "image" || row["image_candidate"] == true)
            && matches!(
                row["text"].as_str(),
                Some("图片" | "Image" | "[图片]" | "[Image]")
            )
    }
    fn history(rows: &[Value]) -> Vec<String> {
        rows.iter()
            .rev()
            .take(6)
            .map(|row| {
                if Self::picture(row) {
                    String::new()
                } else if row["kind"] == "text"
                    && !matches!(
                        row["text"].as_str(),
                        None | Some("" | "图片" | "Image" | "[图片]" | "[Image]")
                    )
                {
                    // A preceding native text reply is often the only
                    // surviving neighbour after focusing a small window.
                    // Its quoted author never supplies the image sender.
                    if row.get("quoted_target").is_some() {
                        crate::store::hash(
                            &json!([row["text"], row["quoted_target"], row["quote_text"]])
                                .to_string(),
                        )
                    } else {
                        crate::store::hash(&sv(row, "text"))
                    }
                } else {
                    format!("#{}", crate::store::hash(&sv(row, "text")))
                }
            })
            .collect()
    }
    fn new(frame: &Value) -> Self {
        let rows = frame["messages"].as_array().expect("verified image row");
        Self {
            window: frame["window_id"].as_u64(),
            members: frame["members"].as_u64(),
            prior: Self::history(&rows[..rows.len() - 1]),
            quoted: rows
                .last()
                .and_then(|row| row["quoted_image_sha"].as_str())
                .map(str::to_owned),
        }
    }
    fn locate(&self, image: &Photo, frame: &Value) -> Option<usize> {
        self.locate_within(image, frame, 12)
    }
    fn locate_within(&self, image: &Photo, frame: &Value, seconds: i64) -> Option<usize> {
        if !available(frame)
            || frame["active"] != image.title
            || self.window.is_some_and(|id| frame["window_id"] != id)
            || self.members.is_some_and(|n| frame["members"] != n)
        {
            return None;
        }
        let rows = frame["messages"].as_array()?;
        let last = rows.last()?;
        let tail = Photo::parse(frame);
        let exact = tail
            .as_ref()
            .is_some_and(|v| v.fingerprint == image.fingerprint);
        // The sidebar identifies the poster, never the quoted author.
        // Require the exact new tail and full native label throughout export.
        if let Some(tag) = &self.quoted {
            return (exact
                && crate::multichat::quoted_photo(last)
                && last["quoted_image_sha"] == *tag
                && last["sender"] == image.sender
                && self.prior == Self::history(&rows[..rows.len() - 1]))
            .then_some(rows.len() - 1);
        }
        if !exact
            && (chrono::Utc::now().timestamp() - image.seen > seconds
                || last["own"] == true
                || sv(last, "sender").is_empty()
                || !crate::multichat::recent_clock(&sv(last, "time")))
        {
            return None;
        }
        let mut hits = rows.iter().enumerate().rev().take(8).filter(|(i, row)| {
            if !Self::picture(row)
                || row.get("quoted_target").is_some()
                || row["own"] == true
                || (!sv(row, "sender").is_empty() && row["sender"] != image.sender)
            {
                return false;
            }
            let at_tail = *i + 1 == rows.len();
            if at_tail
                && tail
                    .as_ref()
                    .is_none_or(|p| p.sender != image.sender || p.time != image.time)
            {
                return false;
            }
            let before = Self::history(&rows[..*i]);
            let n = self.prior.len().min(before.len());
            if self.prior[..n] != before[..n] {
                return false;
            }
            if at_tail && exact {
                // A repeated anonymous run with no visible text cannot
                // distinguish an additional same-minute picture from a crop.
                return n == 0 || before[..n].iter().any(|v| !v.is_empty());
            }
            let anchors = before[..n]
                .iter()
                .filter(|s| !s.is_empty() && !s.starts_with('#'))
                .count();
            if last["sender"] != image.sender {
                return self.window.is_some() && self.members.is_some() && anchors >= 2;
            }
            anchors >= 1
        });
        let (i, _) = hits.next()?;
        hits.next().is_none().then_some(i)
    }
}

fn latest<'a>(states: &'a Ledger, key: &Key) -> Option<&'a State> {
    states
        .get(key)
        .filter(|state| state.updated.is_some_and(|t| t.elapsed() <= MAX_WINDOW))
}

pub(super) async fn wait_for_capture(title: &str, sender: &str) -> R<Option<String>> {
    let key = (title.to_string(), sender.to_string());
    let deadline = tokio::time::Instant::now() + REPLY_WAIT;
    while tokio::time::Instant::now() < deadline {
        {
            let states = STATE.lock().unwrap_or_else(|e| e.into_inner());
            match latest(&states, &key) {
                Some(state) if state.busy => {}
                Some(state) if state.capture_failed => {
                    return Err("最近的图片未能核验，未使用更早的图片".into())
                }
                state => {
                    return Ok(state.map(|s| s.shared_original.as_ref().unwrap_or(&s.id).clone()))
                }
            }
        }
        tokio::time::sleep(Duration::from_millis(75)).await;
    }
    Err("本条图片尚未完成核验，未使用更早的图片".into())
}

pub(super) fn confirm_selection(
    title: &str,
    sender: &str,
    expected: Option<&str>,
    uid: &str,
) -> R<()> {
    let states = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let key = (title.to_string(), sender.to_string());
    if expected.is_some_and(|id| id != uid)
        || latest(&states, &key).is_some_and(|s| {
            s.busy || s.capture_failed || s.shared_original.as_ref().unwrap_or(&s.id) != uid
        })
    {
        return Err("最新图片与所选原图不一致，未使用更早的图片".into());
    }
    Ok(())
}

pub(super) fn busy(title: &str) -> bool {
    capture_pending(title, "")
}
pub(crate) fn capture_pending(title: &str, sender: &str) -> bool {
    STATE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .any(|((group, who), s)| {
            group == title
                && (sender.is_empty() || sender == who)
                && s.busy
                && s.updated.is_some_and(|t| t.elapsed() <= MAX_WINDOW)
        })
}
fn witness(states: &Ledger, title: &str, row_id: &str) -> Option<String> {
    let mut found = states.iter().filter(|((group, _), s)| {
        group == title
            && !row_id.is_empty()
            && s.row_id == row_id
            && !s.capture_failed
            && s.updated.is_some_and(|t| t.elapsed() <= MAX_WINDOW)
    });
    let ((_, who), _) = found.next()?;
    found.next().is_none().then(|| who.clone())
}
// When the first text after a photo arrives Qt can replace the exact
// timestamp with the preceding divider. A replacement ID may be linked
// only to a previously verified tail in the same window and transcript.
fn owner(states: &mut Ledger, frame: &Value, index: usize) -> Option<String> {
    owner_within(states, frame, index, Duration::from_secs(12))
}

fn owner_within(states: &mut Ledger, frame: &Value, index: usize, age: Duration) -> Option<String> {
    let rows = frame["messages"].as_array()?;
    let row = rows.get(index)?;
    if row["own"] == true || row.get("quoted_target").is_some() {
        return None;
    }
    let id = crate::recovery::image_uid(frame, index)?;
    let title = sv(frame, "active");
    if let Some(who) = witness(states, &title, &id) {
        if rows.iter().enumerate().any(|(i, m)| {
            i != index
                && CaptureProof::picture(m)
                && crate::recovery::image_uid(frame, i).as_deref() == Some(&id)
        }) {
            return None;
        }
        if states
            .get(&(title.clone(), who.clone()))
            .and_then(|s| s.source.as_ref())
            .is_some_and(|(_, proof)| {
                proof.window.is_some_and(|v| frame["window_id"] != v)
                    || proof.members.is_some_and(|v| frame["members"] != v)
            })
        {
            return None;
        }
        return (sv(row, "sender").is_empty() || row["sender"] == who).then_some(who);
    }
    if !available(frame)
        || index + 1 >= rows.len()
        || rows.len() - index > 6
        || states
            .iter()
            .any(|((group, _), s)| group == &title && s.row_id == id)
    {
        return None;
    }
    let mut candidates = states.iter_mut().filter(|((group, _), s)| {
        group == &title
            && s.updated.is_some_and(|t| t.elapsed() <= age)
            && s.source.as_ref().is_some_and(|(image, proof)| {
                proof.window.is_some()
                    && proof.members.is_some()
                    && proof.locate_within(image, frame, age.as_secs() as i64) == Some(index)
            })
    });
    let ((_, who), candidate) = candidates.next()?;
    if candidates.next().is_some()
        || candidate.capture_failed
        || candidate.shifted_id.as_ref().is_some_and(|v| v != &id)
        || (!sv(row, "sender").is_empty() && row["sender"] != *who)
        || rows.last()?["sender"] != *who
        || !crate::multichat::recent_clock(&sv(rows.last()?, "time"))
        || rows[index + 1..].iter().any(|r| {
            r["kind"] != "text"
                || r["own"] == true
                || r.get("quoted_target").is_some()
                || (!sv(r, "sender").is_empty() && r["sender"] != *who)
        })
    {
        return None;
    }
    candidate.shifted_id = Some(id);
    Some(who.clone())
}

// The scheduler already checked when the question followed this photo.
// Allow time for debounce but never extend a desktop export's write lease.
pub(crate) fn question_witness(frame: &Value, index: usize, lookback: Duration) -> Option<String> {
    if let Some(author) = image_witness(frame, index) {
        return Some(author);
    }
    let rows = frame["messages"].as_array()?;
    if index + 2 != rows.len() || index == 0 || CaptureProof::picture(&rows[index - 1]) {
        return None;
    }
    owner_within(
        &mut STATE.lock().unwrap_or_else(|e| e.into_inner()),
        frame,
        index,
        lookback.min(Duration::from_secs(120)) + Duration::from_secs(5),
    )
}

pub(crate) fn image_witness(frame: &Value, index: usize) -> Option<String> {
    if let Some(author) = rows::witness(frame, index) {
        return author;
    }
    owner(
        &mut STATE.lock().unwrap_or_else(|e| e.into_inner()),
        frame,
        index,
    )
}

// A newer failed or pending claim must never fall back to an older photo.
pub(crate) fn followup_claim(title: &str, sender: &str, context: &Value) -> R<Option<String>> {
    if context.is_object() {
        if context["blocked"] == true || context["sender"] != sender || sender.is_empty() {
            return Err("图片行或发言人已变化".into());
        }
        if let Some(id) = rows::confirmed(title, sender, &sv(context, "uid"))? {
            return Ok(Some(id));
        }
    }
    let states = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let s = latest(&states, &(title.to_owned(), sender.to_owned()));
    if context.is_object()
        && (context["sender"] != sender
            || sv(context, "uid").is_empty()
            || s.is_none_or(|v| {
                context["uid"] != v.row_id && v.shifted_id.as_deref() != context["uid"].as_str()
            }))
    {
        return Err("图片行或发言人已变化".into());
    }
    match s {
        Some(v) if v.capture_failed || v.busy => Err("最近图片暂未完成核验".into()),
        Some(v) => Ok(Some(v.shared_original.as_ref().unwrap_or(&v.id).clone())),
        None => Ok(None),
    }
}

pub(crate) fn confirm_context(title: &str, sender: &str, context: &Value, uid: &str) -> R<()> {
    if !context.is_object() {
        return confirm_selection(title, sender, None, uid);
    }
    if followup_claim(title, sender, context)?.as_deref() == Some(uid) {
        Ok(())
    } else {
        Err("核验图片与本轮原图不符".into())
    }
}

const WRITABLE_WAIT: Duration = Duration::from_secs(15);
const HOLD_TIMEOUT: &str = "等待微信桌面可写超时，未沿用旧图片";

// A read-only snapshot is valid sender evidence, never an export permit.
// A follow-up text can replace the image at the tail before the next poll.
// Recheck the actual attested row even when this frame has no new image.
fn refresh_permits(states: &mut Ledger, frame: &Value) {
    if frame["detached_verified"] != true {
        return;
    }
    for ((title, _), state) in states.iter_mut() {
        if !state.busy || frame["active"] != *title {
            continue;
        }
        let Some((image, proof)) = state.source.as_ref() else {
            continue;
        };
        if frame["desktop_read_only"] == true {
            state.held = true;
        } else if state.held
            && proof.window.is_some()
            && proof.members.is_some()
            && proof.locate(image, frame).is_some()
        {
            state.held = false;
            state.resume.notify_one();
        }
    }
}

// A worker can time out before the read-only window is released. A fresh,
// writable, matching sample may spend the remainder of its original budget.
fn retry_claim(states: &mut Ledger, frame: &Value) -> Option<(Photo, CaptureProof)> {
    if frame["desktop_read_only"] == true || frame["detached_verified"] != true || !available(frame)
    {
        return None;
    }
    for ((group, _), state) in states.iter_mut() {
        if frame["active"] != *group
            || state.busy
            || !state.capture_failed
            || !(temporary(&state.error) || state.error == HOLD_TIMEOUT)
            || state.retries_left.unwrap_or(0) <= 0
            || !state
                .updated
                .is_some_and(|t| t.elapsed() <= Duration::from_secs(60))
        {
            continue;
        }
        let Some((image, proof)) = state.source.as_ref() else {
            continue;
        };
        if proof.window.is_none() || proof.members.is_none() || proof.locate(image, frame).is_none()
        {
            continue;
        }
        state.retries_left = state.retries_left.map(|n| n - 1);
        state.capture_failed = false;
        state.error.clear();
        state.busy = true;
        return Some((image.clone(), proof.clone()));
    }
    None
}

fn observe_claim(states: &mut Ledger, frame: &Value) -> Option<(Photo, CaptureProof)> {
    if frame["detached"].as_array().is_some_and(|rooms| {
        rooms
            .iter()
            .any(|v| v["active"] == frame["active"] && v["detached_verified"] == true)
    }) {
        return None;
    }
    refresh_permits(states, frame);
    register_frame(states, frame).or_else(|| retry_claim(states, frame))
}

fn register_frame(states: &mut Ledger, frame: &Value) -> Option<(Photo, CaptureProof)> {
    let image = Photo::parse(frame)?;
    let proof = CaptureProof::new(frame);
    let uid = image.uid();
    let key = (image.title.clone(), image.sender.clone());
    let row_id = frame["messages"]
        .as_array()
        .and_then(|rows| rows.len().checked_sub(1))
        .and_then(|index| crate::recovery::image_uid(frame, index))
        .unwrap_or_default();
    {
        if latest(states, &key).is_some_and(|v| {
            (!row_id.is_empty() && v.row_id == row_id)
                || ((v.busy || v.capture_failed)
                    && proof.window.is_some()
                    && proof.members.is_some()
                    && v.source.as_ref().is_some_and(|(prev, pin)| {
                        pin.window == proof.window
                            && pin.members == proof.members
                            && pin.locate(prev, frame).is_some_and(|i| {
                                i + 1 == frame["messages"].as_array().map_or(0, Vec::len)
                            })
                    }))
        }) {
            return None;
        }
        if !register(states, &key, &uid) {
            return None;
        }
        if let Some(v) = states.get_mut(&key) {
            v.row_id = row_id;
            v.held = frame["desktop_read_only"] == true;
            v.source = Some((image.clone(), proof.clone()));
        }
    }
    Some((image, proof))
}
pub(crate) fn observe(s: &Arc<crate::App>, frame: &Value) {
    let Some((image, proof)) =
        observe_claim(&mut STATE.lock().unwrap_or_else(|e| e.into_inner()), frame)
    else {
        return;
    };
    let uid = image.uid();
    let key = (image.title.clone(), image.sender.clone());
    let app = Arc::clone(s);
    let trace_id = crate::trace::current(&image.title, &image.sender);
    tokio::spawn(crate::trace::scope(trace_id, async move {
        let t = Instant::now();
        let result = with_retry(&app, &image, &proof).await;
        let (status, detail) = match &result {
            Ok(Some(_)) => ("ok", "微信原图已核验入库"),
            Ok(None) => ("skip", "已有原图或已被新消息取代"),
            Err(e) => ("error", capture_reason(e)),
        };
        crate::trace::emit(
            &image.title,
            &image.sender,
            "capture",
            status,
            detail,
            t.elapsed().as_millis() as u64,
        );
        {
            let mut states = STATE.lock().unwrap_or_else(|e| e.into_inner());
            finish(&mut states, &key, &uid, result.as_ref().err().cloned());
        }
        // A slow model must not prevent capturing the next photo. The
        // persisted queue also recovers after restarts and overload.
        if let Ok(Some(chat)) = result {
            if let Ok(_permit) = JOBS.try_acquire() {
                if let Err(e) = analyze_new(&app, &chat, &image).await {
                    let mut states = STATE.lock().unwrap_or_else(|e| e.into_inner());
                    if let Some(state) = states.get_mut(&key).filter(|s| s.id == uid) {
                        state.error = e;
                    }
                }
            }
        }
    }));
}

pub(super) static JOBS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
pub(super) fn authorize(config: &Value, rule: &crate::store::Rule, image: &Photo) -> R<()> {
    if !enabled(rule) || rule.chat != image.title || crate::discovery::ambiguous(&image.title) {
        return Err("本群未允许采集新图片或群名不唯一".into());
    }
    let mut cfg = crate::scope::merged(&image.title, &rule.policy, config)?;
    crate::policy::available(&cfg)?;
    if cfg["enabled"] != true || cfg["image_capture"] != true {
        return Err("群规则未允许采集图片".into());
    }
    cfg["style_enabled"] = json!(false);
    crate::scope::enrich(
        &mut cfg,
        config,
        &image.title,
        &image.sender,
        &rule.self_name,
        "",
    )?;
    if cfg["sender_allowed"] != true || cfg["sender_ambiguous"] != false {
        return Err("发言人被排除或身份不唯一，已跳过".into());
    }
    Ok(())
}

fn temporary(reason: &str) -> bool {
    matches!(
        reason,
        "微信有弹窗，请处理后重试"
            | "微信窗口没有获得焦点，请先打开微信桌面"
            | "Pelorus 连接失败或超时"
            | "微信窗口未能置前"
            | "微信未显示可核验的图片另存为菜单"
            | "无法核对微信另存为控件"
            | "微信未能导出完整图片，请检查桌面状态"
            | "群目录尚未就绪"
            | "群组目录尚未就绪"
            | "图片暂未就绪"
            | "微信原图仍在加载"
            | "原图位置或邻近消息变化，等待重新核验"
    )
}
fn retry_delay(reason: &str, attempt: i64, limit: i64, elapsed: Duration) -> Option<Duration> {
    let pause = Duration::from_millis(420 << attempt.min(3));
    (temporary(reason) && attempt < limit && elapsed + pause < Duration::from_secs(12))
        .then_some(pause)
}
// Keep native failure diagnostics specific but never pass through arbitrary
// storage, subprocess or network errors that may contain private paths.
fn capture_reason(reason: &str) -> &str {
    match reason {
        s if temporary(s) => s,
        HOLD_TIMEOUT
        | "原群窗不存在，已停止操作"
        | "群窗已更换"
        | "获取图片时窗口已变化"
        | "群窗未就绪或有草稿"
        | "原图对应消息已经变化"
        | "图片位置无法核对"
        | "群、作者或图片行已变化，已丢弃"
        | "图片引用标记已变化"
        | "获取图片时会话或消息已变化，已丢弃"
        | "无法核对唯一发言人，请同步本群成员"
        | "发言人被排除或身份不唯一，已跳过"
        | "图片为空或超过本群限制"
        | "微信图片超过本群限制"
        | "微信返回了不支持的图片格式"
        | "群设置已变化，已丢弃图片"
        | "群配置已变化，停止采集"
        | "图片为空、不完整或超过 8 MB"
        | "图片尺寸无效或超过 2400 万像素"
        | "群组名称已变化"
        | "已有照片的归属、文件或摘要不一致，未覆盖"
        | "已有图片映射冲突，未覆盖"
        | "已有索引缺少原图，请核对照片备份后恢复"
        | "照片目录不可用"
        | "已有原图归属不符" => reason,
        _ => "本次原图未完成核验，禁止沿用旧图片",
    }
}
// Only one worker owns a claim. The original retry budget survives a
// pause, and duplicate polling cannot start an additional export.
async fn admission<'a>(
    app: &'a crate::App,
    image: &Photo,
) -> R<Option<tokio::sync::MutexGuard<'a, ()>>> {
    let deadline = tokio::time::Instant::now() + WRITABLE_WAIT;
    let key = (image.title.clone(), image.sender.clone());
    let uid = image.uid();
    loop {
        let guard = app.write.lock().await;
        let resume = {
            let states = STATE.lock().unwrap_or_else(|e| e.into_inner());
            let Some(state) = latest(&states, &key).filter(|s| s.id == uid && s.busy) else {
                return Ok(None);
            };
            if !state.held {
                return Ok(Some(guard));
            }
            state.resume.clone()
        };
        drop(guard);
        crate::trace::emit(
            &image.title,
            &image.sender,
            "capture",
            "wait",
            "桌面只读，等待同窗原图重新核验",
            0,
        );
        tokio::time::timeout_at(deadline, resume.notified())
            .await
            .map_err(|_| HOLD_TIMEOUT.to_owned())?;
    }
}

async fn with_retry(s: &crate::App, image: &Photo, proof: &CaptureProof) -> R<Option<String>> {
    let Some(rule) = s.store.for_chat(&image.title).await?.filter(enabled) else {
        return Ok(None);
    };
    crate::trace::emit(
        &image.title,
        &image.sender,
        "capture",
        "wait",
        "等待核对微信原图",
        0,
    );
    let limit = clamp(&rule.policy, "image_capture_retries", 3, 0, 5);
    let key = (image.title.clone(), image.sender.clone());
    let uid = image.uid();
    let retries = {
        let mut states = STATE.lock().unwrap_or_else(|e| e.into_inner());
        let Some(state) = states.get_mut(&key).filter(|v| v.id == uid) else {
            return Ok(None);
        };
        let n = state.retries_left.unwrap_or(limit).min(limit);
        state.retries_left = Some(n);
        n
    };
    let start = Instant::now();
    for attempt in 0..=retries {
        if !current(image) {
            return Ok(None);
        }
        match process(s, image, &rule, proof).await {
            Err(error) => {
                let Some(pause) = retry_delay(&error, attempt, retries, start.elapsed()) else {
                    return Err(error);
                };
                {
                    let mut states = STATE.lock().unwrap_or_else(|e| e.into_inner());
                    let Some(state) = states.get_mut(&key).filter(|v| v.id == uid) else {
                        return Ok(None);
                    };
                    state.retries_left = Some(retries - attempt - 1);
                }
                crate::trace::emit(
                    &image.title,
                    &image.sender,
                    "capture",
                    "wait",
                    &format!("第 {} 次重试，{error}", attempt + 1),
                    start.elapsed().as_millis() as u64,
                );
                tokio::time::sleep(pause).await;
            }
            other => return other,
        }
    }
    Err("图片导出未成功".to_owned())
}

async fn process(
    s: &crate::App,
    image: &Photo,
    initial: &crate::store::Rule,
    proof: &CaptureProof,
) -> R<Option<String>> {
    let chat;
    let uid = image.uid();
    {
        // Only desktop access is serialized. Storage/model calls never hold
        // the desktop lock, allowing ordinary replies to proceed independently.
        let Some(_turn) = admission(s, image).await? else {
            return Ok(None);
        };
        let Some(rule) = s.store.for_chat(&image.title).await?.filter(enabled) else {
            return Ok(None);
        };
        if json!(rule) != json!(initial) {
            return Err("群配置已变化，停止采集".into());
        }
        authorize(&s.models.settings()?, &rule, image)?;
        chat = crate::scope::group_id(&image.title)?;
        if chat != crate::maintenance::workspace_id(&image.title) {
            return Err("工作台群索引尚未确认，请检查同名群或同步状态".into());
        }
        let db = mem_db(&chat)?.ok_or("群目录尚未就绪")?;
        image.verify_member(&db, &chat)?;
        if let Some((_, owner)) = local::verified_history(&crate::runtime(), &db, &chat, &uid)? {
            if owner != image.sender {
                return Err("已有原图归属不符".into());
            }
            return Ok(Some(chat));
        }
        drop(db);
        // A slow Save As dialog owns the input device, not the scheduler.
        // Keep the foreground lease in capture_photo, then recheck the grant
        // under the workspace lock before allowing the bytes into storage.
        drop(_turn);
        let _export = rows::export_gate(image).await;
        {
            let states = STATE.lock().unwrap_or_else(|e| e.into_inner());
            let key = (image.title.clone(), image.sender.clone());
            if latest(&states, &key).is_none_or(|v| v.id != uid || v.shared_original.is_some()) {
                return Ok(None);
            }
        }
        let bytes = s
            .desktop
            .capture_photo(
                &image.title,
                proof.window,
                &image.sender,
                (&image.time, &image.anchor),
                max_bytes(&rule.policy),
                |v| {
                    if v["desktop_read_only"] == true || !current(image) {
                        None
                    } else {
                        proof.locate(image, v)
                    }
                },
            )
            .await?;
        if !current(image) {
            return Ok(None);
        }
        let _turn = s.write.lock().await;
        if !current(image) {
            return Ok(None);
        }
        let Some(current) = s.store.for_chat(&image.title).await?.filter(enabled) else {
            return Ok(None);
        };
        if json!(current) != json!(rule)
            || current.self_name != rule.self_name
            || crate::scope::group_id(&image.title)? != chat
        {
            return Err("群设置已变化，已丢弃图片".into());
        }
        authorize(&s.models.settings()?, &current, image)?;
        let (row, shifted) = {
            let states = STATE.lock().unwrap_or_else(|e| e.into_inner());
            let Some(state) = states
                .get(&(image.title.clone(), image.sender.clone()))
                .filter(|v| v.id == uid)
            else {
                return Ok(None);
            };
            (state.row_id.clone(), state.shifted_id.clone())
        };
        let stored = local::captured(&chat, image, &bytes, (&row, shifted.as_deref()))?;
        if stored["duplicate"] == true && stored["message_uid"] != uid {
            let key = (image.title.clone(), image.sender.clone());
            let mut states = STATE.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(state) = states.get_mut(&key).filter(|v| v.id == uid) {
                state.shared_original = Some(sv(&stored, "message_uid"));
            }
            return Ok(None);
        }
    }
    Ok(Some(chat))
}
pub(super) async fn analyze_new(s: &crate::App, chat: &str, image: &Photo) -> R<()> {
    let uid = image.uid();
    let Some(rule) = s.store.for_chat(&image.title).await? else {
        return Ok(());
    };
    authorize(&s.models.settings()?, &rule, image)?;
    let policy = rule.policy;
    let global = image_settings(&crate::native_admin::config()?);
    if group_enabled(&global, chat, &policy) {
        let settings = group_settings(&global, chat, &policy)?;
        let result = analyze(s, &settings, chat, &uid, true).await;
        if result["ok"] != true {
            return Err(sv(&result, "error"));
        }
    }
    Ok(())
}

pub(super) fn enabled(r: &crate::store::Rule) -> bool {
    r.mode != "off" && r.policy["image_capture"] == true
}

pub(crate) fn diagnostics(title: &str) -> Value {
    let state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let scoped = state
        .iter()
        .filter(|((group, _), _)| group == title)
        .map(|(_, s)| s);
    let working = scoped.clone().any(|s| s.busy);
    let mut error = scoped
        .max_by_key(|s| s.updated)
        .map(|s| s.error.clone())
        .unwrap_or_default();
    drop(state);
    let chat = crate::maintenance::workspace_id(title);
    let working = working
        || ACTIVE
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .any(|(group, _)| group == &chat);
    let media = list_media(&chat).unwrap_or_else(|_| {
        error = "照片库暂不可用".into();
        vec![]
    });
    let (cache, runs) = if media.is_empty() {
        Default::default()
    } else {
        load_state(&chat)
    };
    let captured = media
        .iter()
        .filter(|m| m.uid.starts_with("wechat_"))
        .count();
    let last = media
        .iter()
        .find(|m| m.uid.starts_with("wechat_"))
        .and_then(|m| chrono::DateTime::from_timestamp(m.create_time, 0))
        .map(|d| d.to_rfc3339())
        .unwrap_or_default();
    let count = |target: &str| {
        media
            .iter()
            .filter(|m| classify(&m.uid, &m.status, &cache, &runs) == target)
            .count()
    };
    if error.is_empty() {
        if let Some(failed) = media
            .iter()
            .filter(|m| !cache.contains_key(&m.uid))
            .filter_map(|m| runs.get(&m.uid))
            .find(|r| r.status == "failed")
        {
            error = trunc(&failed.error, 160);
        }
    }
    let status = if working {
        "working"
    } else if !error.is_empty() {
        "error"
    } else if media.is_empty() {
        "idle"
    } else {
        "ok"
    };
    json!({"captured":captured,"analyzed":count("success"),"pending":count("pending"),"failed":count("failed"),"last_capture_at":last,"last_error":error,"status":status})
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn retry_only_transient_and_witness_does_not_cross_senders() {
        for e in [
            "微信有弹窗，请处理后重试",
            "微信窗口没有获得焦点，请先打开微信桌面",
            "微信未显示可核验的图片另存为菜单",
            "微信未能导出完整图片，请检查桌面状态",
        ] {
            assert!(temporary(e))
        }
        for e in [
            "微信图片超过本群限制",
            "无法核对唯一发言人，请同步本群成员",
            "群、作者或图片行已变化，已丢弃",
            "输入框已有草稿",
        ] {
            assert!(!temporary(e))
        }
        let mut states = Ledger::default();
        for n in ["甲", "乙"] {
            let key = ("群".to_owned(), n.to_owned());
            register(&mut states, &key, n);
            states.get_mut(&key).unwrap().row_id = "row".to_owned();
            if n == "甲" {
                assert_eq!(witness(&states, "群", "row").as_deref(), Some("甲"))
            }
        }
        assert!(witness(&states, "群", "row").is_none());
        assert!(witness(&states, "别群", "row").is_none());
        assert!(witness(&states, "群", "other").is_none());
    }

    #[test]
    fn quoted_photo_only_uses_the_verified_sender_and_identical_tail() {
        let time = chrono::Local::now().format("%H:%M").to_string();
        let mut v = json!({"active":"原图核验","group":true,"logged_in":true,"verified":true,
            "window_id":78,"members":12,"detached_verified":true,"searching":false,
            "draft":false,"popup":false,"panel_open":false,
            "messages":[{"text":"前面的问题","kind":"text"},
            {"kind":"image","image_candidate":true,"text":"[图片]","time":time,"sender":"甲",
             "quoted_target":"乙","quote_text":"以前的话","quoted_image_sha":"e".repeat(64)}]});
        let src = Photo::parse(&v).unwrap();
        let proof = CaptureProof::new(&v);
        assert_eq!(src.sender, "甲");
        assert_eq!(proof.locate(&src, &v), Some(1));
        let receipt = crate::recovery::image_uid(&v, 1);
        v["messages"][1]["quoted_image_sha"] = json!("d".repeat(64));
        assert_ne!(receipt, crate::recovery::image_uid(&v, 1));
        assert_ne!(Photo::parse(&v).unwrap().uid(), src.uid());
        assert!(proof.locate(&src, &v).is_none());
        v["messages"][1]["quoted_image_sha"] = json!("e".repeat(64));
        let mut changed = v.clone();
        changed["messages"][1]["sender"] = json!("乙");
        assert!(proof.locate(&src, &changed).is_none());
        changed = v.clone();
        changed["messages"]
            .as_array_mut()
            .unwrap()
            .push(json!({"kind":"text","text":"之后"}));
        assert!(proof.locate(&src, &changed).is_none());
        v["messages"][1]
            .as_object_mut()
            .unwrap()
            .remove("quoted_image_sha");
        assert!(Photo::parse(&v).is_none());
    }
    #[test]
    fn capture_requires_explicit_active_policy_and_fresh_bound_incoming_row() {
        let mut r = crate::store::Rule {
            mode: "auto".into(),
            ..Default::default()
        };
        assert!(!enabled(&r));
        r.policy = json!({"image_capture":true});
        assert!(enabled(&r));
        r.mode = "off".into();
        assert!(!enabled(&r));
        let local = chrono::Local::now();
        let offset = if local.offset().local_minus_utc() == 0
            && std::env::var("TZ").is_ok_and(|tz| tz == "Asia/Shanghai")
        {
            8
        } else {
            0
        };
        let time = (local + chrono::Duration::hours(offset))
            .format("%H:%M")
            .to_string();
        let frame = json!({"active":"值班群","verified":true,"focused":true,"editable":true,"group":true,"logged_in":true,"searching":false,"draft":false,"popup":false,"panel_open":false,
            "messages":[{"text":"最近一条","kind":"text"},{"kind":"image","text":"[图片]","time":time,"sender":"小明"}]});
        let image = Photo::parse(&frame).unwrap();
        let proof = CaptureProof::new(&frame);
        let matches = |f: &Value| proof.locate(&image, f).is_some();
        assert!(matches(&frame));
        let mut background = frame.clone();
        background["focused"] = json!(false);
        background["editable"] = json!(false);
        assert!(!matches(&background));
        background["detached_verified"] = json!(true);
        assert!(matches(&background));
        background["draft"] = json!(true);
        assert!(!matches(&background));
        let mut original = frame.clone();
        original["window_id"] = json!(52);
        original["members"] = json!(10);
        let mut many = original.clone();
        many["messages"] = json!([{"kind":"text","text":"顶部"},{"kind":"text","text":"前文"},{"kind":"text","text":"锚点"},
            {"kind":"text","text":"图片","image_candidate":true},
            {"kind":"image","text":"[图片]","sender":"小明","time":time}]);
        let target = Photo::parse(&many).unwrap();
        let pin = CaptureProof::new(&many);
        many["messages"].as_array_mut().unwrap().remove(0);
        assert_eq!(pin.locate(&target, &many), Some(3));
        many["messages"][3] = json!({"kind":"text","text":"图片","image_candidate":true});
        many["messages"]
            .as_array_mut()
            .unwrap()
            .push(json!({"kind":"text","text":"看下","sender":"小明","time":time}));
        assert_eq!(pin.locate(&target, &many), Some(3));
        let mut multi_ledger = Ledger::default();
        let key = (target.title.clone(), target.sender.clone());
        register(&mut multi_ledger, &key, &target.uid());
        multi_ledger.get_mut(&key).unwrap().source = Some((target.clone(), pin.clone()));
        assert_eq!(owner(&mut multi_ledger, &many, 3), Some("小明".to_owned()));
        assert!(owner(&mut multi_ledger, &many, 2).is_none());
        many["messages"][4]["sender"] = json!("另一人");
        assert!(owner(&mut multi_ledger, &many, 3).is_none());
        assert_eq!(pin.locate(&target, &many), Some(3));
        many["messages"][3]["sender"] = json!("另一人");
        assert_eq!(pin.locate(&target, &many), None);
        many["messages"][3]["sender"] = json!("");
        many["messages"].as_array_mut().unwrap().drain(0..2);
        assert_eq!(pin.locate(&target, &many), None);
        let mut states = Ledger::default();
        let key = (image.title.clone(), image.sender.clone());
        register(&mut states, &key, &image.uid());
        let v = states.get_mut(&key).unwrap();
        v.row_id = crate::recovery::image_uid(&original, 1).unwrap();
        v.source = Some((image.clone(), CaptureProof::new(&original)));
        let mut follow = original.clone();
        follow["messages"][1] =
            json!({"kind":"text","text":"图片","sender":"","image_candidate":true});
        follow["messages"]
            .as_array_mut()
            .unwrap()
            .push(json!({"kind":"text","text":"看图","sender":"小明","time":time}));
        assert!(matches(&follow));
        follow["messages"][1]["image_candidate"] = json!(true);
        follow["messages"][1]["time"] = json!("2000年1月1日 11:22");
        assert_eq!(owner(&mut states, &follow, 1), Some(image.sender.clone()));
        let mut delayed = Ledger::default();
        assert!(register(&mut delayed, &key, &image.uid()));
        let entry = delayed.get_mut(&key).unwrap();
        entry.updated = Some(Instant::now() - Duration::from_secs(20));
        let mut captured = image.clone();
        captured.seen -= 20;
        let proof = CaptureProof::new(&original);
        assert_eq!(proof.locate(&captured, &follow), None);
        entry.source = Some((captured, proof));
        assert_eq!(owner(&mut delayed, &follow, 1), None);
        assert_eq!(
            owner_within(&mut delayed, &follow, 1, Duration::from_secs(30)),
            Some(image.sender.clone())
        );
        follow["window_id"] = json!(53);
        assert!(owner(&mut states, &follow, 1).is_none());
        follow["window_id"] = json!(52);
        follow["messages"][2]["sender"] = json!("小李");
        assert!(!matches(&follow));
        assert!(owner(&mut states, &follow, 1).is_none());
        follow["messages"][2]["sender"] = json!("小明");
        follow["messages"][0]["text"] = json!("不同前文");
        assert!(!matches(&follow));
        for (key, val) in [
            ("draft", json!(true)),
            ("popup", json!(true)),
            ("verified", json!(false)),
            ("active", json!("另一个群")),
        ] {
            let mut changed = frame.clone();
            changed[key] = val;
            assert!(!matches(&changed));
        }
        for (key, val) in [
            ("sender", json!("小李")),
            ("sender", json!("")),
            ("sender", json!("我")),
            ("own", json!(true)),
            ("time", json!("昨天 10:30")),
            ("kind", json!("text")),
        ] {
            let mut changed = frame.clone();
            changed["messages"][1][key] = val;
            assert!(!matches(&changed));
        }
    }
    #[test]
    fn readonly_claim_retains_authorship_and_resumes_only_on_verified_writable_frame() {
        let local = chrono::Local::now();
        let offset = if local.offset().local_minus_utc() == 0
            && std::env::var("TZ").is_ok_and(|v| v == "Asia/Shanghai")
        {
            8
        } else {
            0
        };
        let time = (local + chrono::Duration::hours(offset))
            .format("%H:%M")
            .to_string();
        let mut frame = json!({"active":"隔离测试群","window_id":71,"members":8,"verified":true,"group":true,
            "logged_in":true,"detached_verified":true,"desktop_read_only":true,"editable":false,"focused":false,
            "popup":false,"draft":false,"panel_open":false,"searching":false,
            "messages":[{"kind":"text","text":"前文"},{"kind":"image","text":"[图片]","time":time,"sender":"甲"}]});
        let key = ("隔离测试群".to_owned(), "甲".to_owned());
        let mut states = Ledger::default();
        register(&mut states, &key, "old");
        let (img, _) = observe_claim(&mut states, &frame).unwrap();
        assert!(states[&key].held && states[&key].busy);
        assert_eq!(states[&key].id, img.uid());
        assert!(observe_claim(&mut states, &frame).is_none());
        frame["messages"][1] = json!({"kind":"text","image_candidate":true,"text":"图片"});
        frame["messages"]
            .as_array_mut()
            .unwrap()
            .push(json!({"kind":"text","text":"这是什么","time":time,"sender":"甲"}));
        assert!(observe_claim(&mut states, &frame).is_none());
        assert!(states[&key].held);
        frame["desktop_read_only"] = json!(false);
        for (k, v) in [
            ("window_id", json!(72)),
            ("members", json!(9)),
            ("draft", json!(true)),
            ("active", json!("其他群")),
        ] {
            let mut bad = frame.clone();
            bad[k] = v;
            assert!(observe_claim(&mut states, &bad).is_none());
            assert!(states[&key].held);
        }
        assert!(observe_claim(&mut states, &frame).is_none());
        assert!(!states[&key].held && states[&key].busy);
        states.get_mut(&key).unwrap().retries_left = Some(1);
        finish(
            &mut states,
            &key,
            &img.uid(),
            Some("微信有弹窗，请处理后重试".into()),
        );
        frame["desktop_read_only"] = json!(true);
        assert!(observe_claim(&mut states, &frame).is_none());
        frame["desktop_read_only"] = json!(false);
        let (again, _) = observe_claim(&mut states, &frame).unwrap();
        assert_eq!(again.uid(), img.uid());
        assert!(observe_claim(&mut states, &frame).is_none());
        finish(&mut states, &key, &img.uid(), Some(HOLD_TIMEOUT.into()));
        assert!(observe_claim(&mut states, &frame).is_none());
        states.get_mut(&key).unwrap().retries_left = Some(3);
        finish(
            &mut states,
            &key,
            &img.uid(),
            Some("群、作者或图片行已变化，已丢弃".into()),
        );
        assert!(observe_claim(&mut states, &frame).is_none());
    }
    #[test]
    fn newer_picture_supersedes_only_its_senders_pending_capture() {
        let mut states = Ledger::new();
        let alice = ("群甲".into(), "甲".into());
        let bob = ("群甲".into(), "乙".into());
        assert!(register(&mut states, &alice, "old"));
        assert!(register(&mut states, &alice, "new"));
        assert!(!register(&mut states, &alice, "new"));
        finish(&mut states, &alice, "old", None);
        assert!(latest(&states, &alice).unwrap().busy);
        finish(&mut states, &alice, "new", Some("失败".into()));
        assert!(register(&mut states, &bob, "other"));
        finish(&mut states, &bob, "other", None);
        let failed = latest(&states, &alice).unwrap();
        assert_eq!(failed.id, "new");
        assert!(failed.capture_failed);
        assert!(!latest(&states, &bob).unwrap().capture_failed);
        assert!(confirm_selection("候选群", "甲", Some("new"), "old").is_err());
        assert!(confirm_selection("候选群", "甲", Some("new"), "new").is_ok());
        assert!(confirm_selection("候选群", "甲", None, "legacy").is_ok());
    }
    #[test]
    fn authorization_rechecks_pause_sender_exclusions_and_group_scope() {
        let image = Photo {
            title: "模拟测试群A".into(),
            sender: "甲".into(),
            seen: 0,
            time: String::new(),
            fingerprint: String::new(),
            anchor: String::new(),
        };
        let rule = crate::store::Rule {
            mode: "auto".into(),
            chat: image.title.clone(),
            policy: json!({"image_capture":true}),
            ..Default::default()
        };
        assert!(authorize(&json!({}), &rule, &image).is_ok());
        assert!(authorize(
            &json!({"reply_sender":{"maintenance_paused":true}}),
            &rule,
            &image
        )
        .is_err());
        assert!(authorize(
            &json!({"reply_sender":{"allowed_chats":["别人"]}}),
            &rule,
            &image
        )
        .is_err());
        assert!(authorize(
            &json!({"reply_sender":{"excluded_members_by_chat":{"模拟测试群A":["甲"]}}}),
            &rule,
            &image
        )
        .is_err());
    }
    #[test]
    fn per_group_automatic_policy_and_analysis_claims_are_scoped() {
        let legacy = json!({"auto_analyze_image_messages":true,"auto_analyze_chats":["a"]});
        assert!(group_enabled(&legacy, "a", &Value::Null));
        assert!(!group_enabled(&legacy, "b", &Value::Null));
        assert!(group_enabled(&legacy, "b", &json!({"image_analyze":true})));
        assert!(!group_enabled(
            &legacy,
            "a",
            &json!({"image_analyze":false})
        ));
        assert!(!group_enabled(
            &legacy,
            "a",
            &json!({"_photo_off":true,"image_analyze":true})
        ));
        assert!(!group_enabled(
            &json!({"enabled":false}),
            "a",
            &json!({"image_analyze":true})
        ));
        assert_eq!(max_bytes(&json!({"image_max_mb":3})), 3_000_000);
        let claim = Analysis::start("a", "uid").unwrap();
        assert!(Analysis::start("a", "uid").is_none());
        assert!(Analysis::start("b", "uid").is_some());
        drop(claim);
        assert!(Analysis::start("a", "uid").is_some());
    }
}
