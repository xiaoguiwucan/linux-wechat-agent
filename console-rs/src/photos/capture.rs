//! Admit only the fully verified tail of a visible, active group. A keyboard
//! shortcut, screenshot or clipboard cannot identify a source photo.
use super::*;
use std::sync::{Arc, LazyLock};
type R<T> = Result<T, String>;

#[derive(Default)]
struct State {
    id: String,
    shared_original: Option<String>,
    capture_failed: bool,
    busy: bool,
    updated: Option<Instant>,
    error: String,
}
type Key = (String, String);
type Ledger = HashMap<Key, State>;
static STATE: LazyLock<Mutex<Ledger>> = LazyLock::new(Default::default);
const MAX_WINDOW: Duration = Duration::from_secs(300);

fn register(states: &mut Ledger, key: &Key, uid: &str) -> bool {
    states.retain(|_, state| state.updated.is_some_and(|t| t.elapsed() <= MAX_WINDOW));
    if states.get(key).is_some_and(|state| state.id == uid) {
        return false;
    }
    // Register a new claim before waiting for the desktop. Older results
    // must not clear a new claim, even when the sender has not changed.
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

pub(super) struct Photo {
    pub(super) title: String,
    pub(super) sender: String,
    pub(super) seen: i64,
    pub(super) time: String,
    pub(super) fingerprint: String,
    pub(super) anchor: String,
}
pub(super) fn available(frame: &Value) -> bool {
    ["verified", "focused", "editable", "group", "logged_in"]
        .iter()
        .all(|k| frame[*k] == true)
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
            || last.get("quoted_target").is_some()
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
        let fingerprint = crate::store::hash(&json!([day, title, sender, time, mark]).to_string());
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
    fn matches(&self, frame: &Value) -> bool {
        if let Some(other) = Self::parse(frame) {
            return other.fingerprint == self.fingerprint;
        }
        // A command can reach WeChat while the collector waits for the desktop.
        // The previous frame already attested the image author. Never infer
        // authorship just from who happened to send the following text.
        if !available(frame)
            || frame["active"] != self.title
            || self.anchor.is_empty()
            || chrono::Utc::now().timestamp() - self.seen > 12
        {
            return false;
        }
        let Some(rows) = frame["messages"].as_array() else {
            return false;
        };
        let Some(last) = rows.last() else {
            return false;
        };
        if last["sender"] != self.sender
            || last["kind"] != "text"
            || last["own"] == true
            || !crate::multichat::recent_clock(&sv(last, "time"))
        {
            return false;
        }
        let mut images = rows.iter().enumerate().rev().take(6).filter(|(_, r)| {
            matches!(
                r["text"].as_str(),
                Some("图片" | "Image" | "[图片]" | "[Image]")
            )
        });
        let Some((i, r)) = images.next() else {
            return false;
        };
        i > 0
            && i + 1 < rows.len()
            && images.next().is_none()
            && r.get("quoted_target").is_none()
            && r["own"] != true
            && (sv(r, "sender").is_empty() || r["sender"] == self.sender)
            && rows[i - 1]["text"]
                .as_str()
                .is_some_and(|s| crate::store::hash(s) == self.anchor)
            && rows[i + 1..].iter().all(|row| row["kind"] == "text")
    }
}

fn latest<'a>(states: &'a Ledger, key: &Key) -> Option<&'a State> {
    states
        .get(key)
        .filter(|state| state.updated.is_some_and(|t| t.elapsed() <= MAX_WINDOW))
}

pub(super) async fn wait_for_capture(title: &str, sender: &str) -> R<Option<String>> {
    let key = (title.to_string(), sender.to_string());
    for _ in 0..40 {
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

pub(crate) fn confirm_selection(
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
    STATE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .any(|((group, _), s)| {
            group == title && s.busy && s.updated.is_some_and(|t| t.elapsed() <= MAX_WINDOW)
        })
}

pub(crate) fn observe(s: &Arc<crate::App>, frame: &Value) {
    let Some(image) = Photo::parse(frame) else {
        return;
    };
    let uid = image.uid();
    let key = (image.title.clone(), image.sender.clone());
    {
        let mut states = STATE.lock().unwrap_or_else(|e| e.into_inner());
        if !register(&mut states, &key, &uid) {
            return;
        }
    }
    let app = Arc::clone(s);
    tokio::spawn(async move {
        let result = process(&app, &image).await;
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
    });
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

async fn process(s: &crate::App, image: &Photo) -> R<Option<String>> {
    let chat;
    let uid = image.uid();
    {
        // Only desktop access is serialized. Storage/model calls never hold
        // the desktop lock, allowing ordinary replies to proceed independently.
        let _turn = s.write.lock().await;
        if !current(image) {
            return Ok(None);
        }
        let Some(rule) = s.store.for_chat(&image.title).await?.filter(enabled) else {
            return Ok(None);
        };
        authorize(&s.models.settings()?, &rule, image)?;
        chat = crate::scope::group_id(&image.title)?;
        if chat != crate::maintenance::workspace_id(&image.title) {
            return Err("工作台群索引尚未确认，请检查同名群或同步状态".into());
        }
        let db = mem_db(&chat)?.ok_or("群目录尚未就绪")?;
        image.verify_member(&db, &chat)?;
        if db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM messages WHERE message_uid=?1 AND chat_username=?2)",
                params![uid, chat],
                |r| r.get::<_, bool>(0),
            )
            .map_err(db_err)?
        {
            return Ok(None);
        }
        drop(db);
        let bytes = s
            .desktop
            .capture_photo(
                &image.title,
                &image.sender,
                &image.time,
                &image.anchor,
                max_bytes(&rule.policy),
                |v| image.matches(v),
            )
            .await?;
        if !current(image) {
            return Ok(None);
        }
        let Some(current) = s.store.for_chat(&image.title).await?.filter(enabled) else {
            return Ok(None);
        };
        if current.policy != rule.policy
            || current.self_name != rule.self_name
            || crate::scope::group_id(&image.title)? != chat
        {
            return Err("群设置已变化，已丢弃图片".into());
        }
        authorize(&s.models.settings()?, &current, image)?;
        drop(_turn);
        let stored = local::captured(&chat, image, &bytes)?;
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
        assert!(image.matches(&frame));
        let mut follow = frame.clone();
        follow["messages"][1] = json!({"kind":"text","text":"图片","sender":""});
        follow["messages"]
            .as_array_mut()
            .unwrap()
            .push(json!({"kind":"text","text":"看图","sender":"小明","time":time}));
        assert!(image.matches(&follow));
        follow["messages"][2]["sender"] = json!("小李");
        assert!(!image.matches(&follow));
        follow["messages"][2]["sender"] = json!("小明");
        follow["messages"][0]["text"] = json!("不同前文");
        assert!(!image.matches(&follow));
        for (key, val) in [
            ("draft", json!(true)),
            ("popup", json!(true)),
            ("verified", json!(false)),
            ("active", json!("另一个群")),
        ] {
            let mut changed = frame.clone();
            changed[key] = val;
            assert!(!image.matches(&changed));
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
            assert!(!image.matches(&changed));
        }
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
