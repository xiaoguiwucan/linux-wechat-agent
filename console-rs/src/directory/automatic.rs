//! Discover the current verified room even when no rules are configured.
//! Only request a member panel after quiet, unchanged foreground samples.
use super::*;
use crate::workspace::revision;
use std::time::Instant;

const POLL: Duration = Duration::from_secs(4);
const BACKOFF: [u64; 2] = [90, 600];

// This is process-local UI progress, never part of auto-reply configuration.
// Track only in-flight or incomplete reads, keyed by verified group title.
#[derive(Default)]
struct Attempt {
    count: usize,
    failures: usize,
    last: Option<Instant>,
    error: Option<String>,
}

impl Attempt {
    fn due(&self, now: Instant) -> bool {
        let Some(last) = self.last else { return false };
        // Slow down after two failed retries; never permanently abandon a
        // room because one desktop session did not expose its full list.
        let delay = self
            .failures
            .checked_sub(1)
            .and_then(|i| BACKOFF.get(i))
            .copied()
            .unwrap_or(3600);
        now.saturating_duration_since(last) >= Duration::from_secs(delay)
    }
}

static ATTEMPTS: Mutex<BTreeMap<String, Attempt>> = Mutex::new(BTreeMap::new());

pub(super) fn clear_completed(names: &[String]) {
    let mut attempts = ATTEMPTS.lock().unwrap_or_else(|e| e.into_inner());
    for name in names {
        attempts.remove(name);
    }
}

pub(super) fn annotate(
    group: &mut Value,
    chat: &str,
    count: Option<usize>,
    complete: bool,
    has_snapshot: bool,
) {
    let attempts = ATTEMPTS.lock().unwrap_or_else(|e| e.into_inner());
    let status = match attempts.get(chat).filter(|a| Some(a.count) == count) {
        Some(a) if a.last.is_none() => "reading",
        Some(a) if a.error.is_some() => {
            group["auto_error"] = json!(a.error);
            "failed"
        }
        _ if complete => "ready",
        _ if has_snapshot => "partial",
        _ => "waiting",
    };
    group["auto_status"] = json!(status);
}

pub(super) fn can_refresh(live: &Value) -> bool {
    live["focused"] == true
        && live["editable"] == true
        && live["draft"] == false
        && live["popup"] == false
        && live["searching"] == false
}

fn verified(frame: &Value) -> Option<(&str, usize)> {
    let name = text(frame, "active");
    let count = usize::try_from(frame["members"].as_u64()?).ok()?;
    if frame["logged_in"] != true
        || frame["verified"] != true
        || frame["group"] != true
        || !frame["window_id"].is_u64()
        || !valid(name)
        || crate::discovery::ambiguous(name)
        || !(1..=LIMIT).contains(&count)
    {
        return None;
    }
    let sessions = frame["sessions"].as_array()?;
    let mut matching = sessions.iter().filter(|r| r["name"] == name);
    let row = matching.next()?;
    (matching.next().is_none() && row["selected"] == true && row["duplicate"] == false)
        .then_some((name, count))
}

// Discovery and a member capture are separate. An unavailable or collapsed
// panel must not erase the room on switch, or overwrite a good snapshot.
fn remember_at(root: &Path, dir: &Path, name: &str, count: usize) -> R<Option<Duration>> {
    if !valid(name) || !(1..=LIMIT).contains(&count) {
        return Err("微信群名或人数无效".into());
    }
    unique(root, name)?;
    let _lock = ROSTER_LOCK.lock().map_err(|_| "名单保存中断")?;
    let path = dir.join("rosters.json");
    let mut all = read_snapshots(&path)?;
    if all.note_count(name, count) {
        persist(&path, &all)?;
    }
    let fresh = all
        .groups
        .iter()
        .find(|g| g.chat == name)
        .and_then(|g| g.fresh_for(count, Utc::now().timestamp(), refresh_secs()));
    Ok(fresh)
}
async fn remember(name: &str, count: usize) -> R<Option<Duration>> {
    let chat = name.to_owned();
    tokio::task::spawn_blocking(move || remember_at(&crate::runtime(), &workspace(), &chat, count))
        .await
        .map_err(|_| "群资料登记中断")?
}

pub(super) fn due(name: &str, count: usize) -> bool {
    ATTEMPTS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(name)
        .is_none_or(|attempt| attempt.count != count || attempt.due(Instant::now()))
}

// Both callers hold App::write. Desktop::roster then independently verifies
// identity, focus and draft before each toggle and restores its own pane.
async fn capture(s: &App, chat: &str, count: usize) -> R<Value> {
    {
        let mut attempts = ATTEMPTS.lock().unwrap_or_else(|e| e.into_inner());
        let entry = attempts.entry(chat.to_owned()).or_default();
        if entry.count != count {
            entry.failures = 0
        }
        entry.count = count;
        entry.last = None;
        entry.error = None;
    }
    let outcome = async {
        let (members, actual) = s.desktop.roster(chat).await?;
        if actual != count {
            return Err("群人数已变化，请稍后重试".into());
        }
        save_roster(chat, members, count).await
    }
    .await;
    let mut attempts = ATTEMPTS.lock().unwrap_or_else(|e| e.into_inner());
    // A deliberate handoff to the reply worker is not a broken roster.
    // Resume after the next quiet window without accumulating an hour-long
    // backoff merely because a room received messages during scrolling.
    if outcome.as_ref().is_ok_and(|r| r["complete"] == true)
        || outcome
            .as_ref()
            .is_err_and(|e| e == crate::desktop::ROSTER_YIELDED)
    {
        attempts.remove(chat);
    } else if let Some(entry) = attempts.get_mut(chat) {
        entry.failures += 1;
        entry.last = Some(Instant::now());
        entry.error = outcome.as_ref().err().cloned();
    }
    outcome
}

pub(crate) async fn refresh(s: &App, chat: &str) -> R<Value> {
    let _lock = s.write.lock().await;
    refresh_verified(s, chat, true).await
}

// Called by the directory navigator after switching, with App::write held.
// A manual refresh may have completed while the background job was queued.
pub(crate) async fn refresh_locked(s: &App, chat: &str) -> R<Value> {
    refresh_verified(s, chat, false).await
}

async fn refresh_verified(s: &App, chat: &str, manual: bool) -> R<Value> {
    let frame = s.desktop.snapshot().await?;
    let (_, count) = verified(&frame)
        .filter(|(name, _)| *name == chat && can_refresh(&frame))
        .ok_or("请先核对当前微信群、焦点和草稿")?;
    let fresh = remember(chat, count).await?;
    if !manual && (fresh.is_some() || !due(chat, count)) {
        return Err("当前群成员暂不需要复查".into());
    }
    if !permitted(s, &frame).await {
        return Err("微信正在接话或有新消息，请稍后重试".into());
    }
    capture(s, chat, count).await
}

// A foreground Qt chat can retain its unread badge even after being
// opened. Count changes are evidence of activity, a static badge is not.
// For a badged chat wait for a third stable frame and compare the preview
// as well as the transcript. Only fingerprints are retained in memory.
fn idle(frame: &Value) -> Option<(String, u64)> {
    if !can_refresh(frame) || frame["panel_open"] == true {
        return None;
    }
    let row = frame["sessions"]
        .as_array()?
        .iter()
        .find(|row| row["selected"] == true && row["name"] == frame["active"])?;
    Some((
        hash(&json!([revision(frame), row["preview"]]).to_string()),
        row["unread"].as_u64()?,
    ))
}
type Sample = Option<(String, u64)>;
fn stable(current: &Sample, last: &Sample, older: &Sample) -> bool {
    current
        .as_ref()
        .is_some_and(|(_, unread)| current == last && (*unread == 0 || last == older))
}

pub(crate) async fn available(s: &App) -> bool {
    let info = s.monitor.lock().await.info();
    if info["last_decision"]["delivery"] == "pending"
        || !info["merge_queue"].as_array().is_some_and(Vec::is_empty)
    {
        return false;
    }
    // The model releases the writer during generation. Defer while an
    // inbound turn is fresh, and give the sender time to finish typing.
    let Ok(rows) = s.store.recent(String::new(), String::new(), 1).await else {
        return false;
    };
    quiet_since(&rows["items"][0], Utc::now().timestamp())
}

// Check the scheduler's baseline, too. A message in another watched group
// may have arrived since the previous poll without reaching its queue yet.
async fn permitted(s: &App, frame: &Value) -> bool {
    if !available(s).await {
        return false;
    }
    let Ok(mut rules) = s.store.rules().await else {
        return false;
    };
    rules.retain(|r| r.mode != "off");
    !s.monitor.lock().await.reserved(frame, &rules)
}

fn quiet_since(last: &Value, now: i64) -> bool {
    let seconds = match text(last, "kind") {
        "received" if last["decision"].is_null() => 90,
        "received" | "sent" | "draft" => 12,
        _ => return true,
    };
    DateTime::parse_from_rfc3339(text(last, "time"))
        .is_ok_and(|time| now - time.timestamp() >= seconds)
}

pub(crate) async fn watch(s: crate::Shared) {
    let mut ready: Option<(String, usize, Instant)> = None;
    let mut previous = None;
    let mut last = None;
    loop {
        tokio::time::sleep(POLL).await;
        let older = last.take();
        last = previous.take();
        if s.write.try_lock().is_err() {
            continue;
        }
        let Ok(frame) = s.desktop.snapshot().await else {
            continue;
        };
        let Some((chat, count)) = verified(&frame) else {
            continue;
        };
        if ready
            .as_ref()
            .is_some_and(|(name, n, until)| name == chat && *n == count && *until > Instant::now())
            || !due(chat, count)
        {
            continue;
        }
        ready = None;
        match remember(chat, count).await {
            Ok(Some(remaining)) => {
                ready = Some((chat.to_owned(), count, Instant::now() + remaining));
                continue;
            }
            Ok(None) => (),
            Err(_) => continue,
        }
        previous = idle(&frame);
        if !stable(&previous, &last, &older) || !available(&s).await {
            continue;
        }
        // No queueing behind a send. Recheck after taking the write lock in
        // case a switch, manual capture or incoming message just completed.
        let Ok(_lock) = s.write.try_lock() else {
            continue;
        };
        let Ok(pin) = s.desktop.snapshot().await else {
            continue;
        };
        if verified(&pin) != Some((chat, count))
            || idle(&pin) != previous
            || !due(chat, count)
            || !matches!(remember(chat, count).await, Ok(None))
            || !permitted(&s, &pin).await
        {
            continue;
        }
        if capture(&s, chat, count)
            .await
            .is_ok_and(|v| v["complete"] == true)
        {
            ready = Some((
                chat.to_owned(),
                count,
                Instant::now() + Duration::from_secs(refresh_secs()),
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn frame() -> Value {
        json!({"window_id":8, "active":"跑步群","verified":true,"logged_in":true,"group":true,
          "members":53,"editable":true,"focused":true,"popup":false,"draft":false,"searching":false,
          "sessions":[{"name":"跑步群","selected":true,"unread":0,"duplicate":false}],
          "messages":[{"text":"仅在内存中比对消息变化"}]})
    }

    #[test]
    fn only_unique_verified_rooms_are_discovered_and_quiet_frames_can_refresh() {
        let f = frame();
        assert_eq!(verified(&f), Some(("跑步群", 53)));
        let rev = idle(&f).unwrap();
        for path in [
            "/verified",
            "/logged_in",
            "/group",
            "/sessions/0/selected",
            "/sessions/0/duplicate",
        ] {
            let mut bad = f.clone();
            *bad.pointer_mut(path).unwrap() = json!(path.ends_with("duplicate"));
            assert_eq!(verified(&bad), None);
        }
        let mut ambiguous = f.clone();
        ambiguous["sessions"]
            .as_array_mut()
            .unwrap()
            .push(json!({"name":"跑步群","selected":false}));
        assert_eq!(verified(&ambiguous), None);
        for k in ["focused", "editable", "popup", "draft", "searching"] {
            let mut busy = f.clone();
            busy[k] = json!(f[k] != true);
            assert!(idle(&busy).is_none());
        }
        let mut reading = f.clone();
        reading["panel_open"] = json!(true);
        assert!(idle(&reading).is_none());
        let mut changed = f;
        changed["sessions"][0]["unread"] = json!(1);
        let badged = idle(&changed);
        assert!(!stable(&badged, &badged, &None));
        assert!(stable(&badged, &badged, &badged));
        changed["sessions"][0]["preview"] = json!("有新消息");
        assert!(!stable(&idle(&changed), &badged, &badged));
        changed["sessions"][0]["preview"] = Value::Null;
        changed["sessions"][0]["unread"] = json!(2);
        assert!(!stable(&idle(&changed), &badged, &badged));
        changed["sessions"][0]["unread"] = json!(0);
        changed["messages"][0]["text"] = json!("新消息");
        assert_ne!(idle(&changed).unwrap(), rev);
    }

    #[test]
    fn discovery_survives_switches_without_a_rule_or_a_saved_member() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        let f = frame();
        let (name, count) = verified(&f).unwrap();
        assert!(remember_at(root, root, name, count).unwrap().is_none());
        let out = directory(root, root, &[], &Value::Null, None).unwrap();
        let group = &out["groups"][0];
        assert_eq!(group["name"], name);
        assert_eq!(group["member_count"], count);
        assert_eq!(group["auto_status"], "waiting");
        assert_eq!(group["configured"], false);
        assert_eq!(group["mode"], "off");
        assert_eq!(group["complete"], false);
        assert_eq!(group["active"], false);
        assert_eq!(group["source"], "none");
        assert!(!fs::read_to_string(root.join("rosters.json"))
            .unwrap()
            .contains("内存"));
    }

    #[test]
    fn load_v011_roster_refresh_only_if_needed_and_keep_better_records() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        let p = root.join("rosters.json");
        fs::write(
            &p,
            json!({"groups":[{"chat":"跑步群","member_count":2,"complete":true,
            "captured_at":Utc::now().to_rfc3339(),"members":["甲","乙"]}]})
            .to_string(),
        )
        .unwrap();
        assert!(remember_at(root, root, "跑步群", 2).unwrap().is_some());
        assert!(remember_at(root, root, "跑步群", 53).unwrap().is_none());
        let before = fs::read(&p).unwrap();
        assert!(save_at(root, root, "跑步群", vec!["丙".into()], 53).is_err());
        assert_eq!(fs::read(&p).unwrap(), before);
        let id = hash("title:跑步群");
        let v = directory(root, root, &[], &Value::Null, Some(&id)).unwrap();
        assert_eq!(v["group"]["member_count"], 53);
        assert_eq!(v["group"]["complete"], false);
        assert_eq!(v["members"][1]["name"], "乙");
        save_at(root, root, "跑步群", vec!["同昵称".into(); 53], 53).unwrap();
        assert!(remember_at(root, root, "跑步群", 53).unwrap().is_some());
        let v = directory(root, root, &[], &Value::Null, Some(&id)).unwrap();
        assert_eq!(v["group"]["auto_status"], "ready");
        assert_eq!(v["members"].as_array().unwrap().len(), 53);
    }

    #[test]
    fn failures_are_bounded_and_auto_capture_waits_for_recent_traffic() {
        let now = Instant::now();
        let mut a = Attempt::default();
        assert!(!a.due(now));
        a.last = Some(now);
        for (idx, seconds) in BACKOFF.into_iter().enumerate() {
            a.failures = idx + 1;
            assert!(!a.due(now + Duration::from_secs(seconds - 1)));
            assert!(a.due(now + Duration::from_secs(seconds)));
        }
        a.failures = 3;
        assert!(!a.due(now + Duration::from_secs(3599)));
        assert!(a.due(now + Duration::from_secs(3600)));
        let n = Utc::now();
        for (kind, wait) in [("received", 90), ("draft", 12), ("sent", 12)] {
            let r = json!({"kind":kind,"time":n.to_rfc3339()});
            assert!(!quiet_since(&r, n.timestamp() + wait - 1));
            assert!(quiet_since(&r, n.timestamp() + wait));
        }
        assert!(quiet_since(&Value::Null, n.timestamp()));
    }
}
