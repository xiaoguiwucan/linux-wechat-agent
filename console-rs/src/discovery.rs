//! Low priority, incremental maintenance. A single bounded desktop action
//! per quiet period, never a loop that owns the writer for the whole catalog.
use crate::{
    directory,
    store::{hash, Rule},
    workspace::{revision, text},
    App, Shared,
};
use chrono::{SecondsFormat, Utc};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Mutex,
    time::{Duration, Instant},
};
use tokio::time::sleep;

const SCAN: Duration = Duration::from_secs(600);
static DUPLICATES: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
pub(crate) fn ambiguous(name: &str) -> bool {
    DUPLICATES
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .contains(name)
}
static STATUS: Mutex<Option<Value>> = Mutex::new(None);

pub(crate) fn annotate(mut response: Value) -> Value {
    let mut v = STATUS
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clone()
        .unwrap_or_else(
            || json!({"phase":"等待微信空闲","source":"微信已有群","count":0,"checked_at":""}),
        );
    v["refresh_secs"] = json!(directory::refresh_secs());
    response["discovery"] = v;
    response
}
fn phase(label: &str, count: Option<usize>) {
    let mut status = STATUS.lock().unwrap_or_else(|p| p.into_inner());
    let v = status.get_or_insert_with(|| json!({"source":"微信已有群","count":0,"checked_at":""}));
    v["phase"] = json!(label);
    if let Some(n) = count {
        v["count"] = json!(n);
        v["checked_at"] = json!(Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true));
    }
}
fn fingerprint(f: &Value) -> Option<String> {
    if f["switchable"] != true || f["draft"] != false || f["panel_open"] == true {
        return None;
    }
    Some(hash(&json!([revision(f), f["sessions"]]).to_string()))
}
fn unique(names: Vec<String>) -> (BTreeSet<String>, BTreeSet<String>) {
    let mut seen = BTreeSet::new();
    let mut dup = BTreeSet::new();
    for name in names {
        if !seen.insert(name.clone()) {
            dup.insert(name);
        }
    }
    seen.retain(|s| !dup.contains(s));
    (seen, dup)
}
async fn reserved(s: &App, frame: &Value, rules: &[Rule]) -> bool {
    !directory::available(s).await || s.monitor.lock().await.reserved(frame, rules)
}
fn target_visible(frame: &Value, name: &str) -> Option<bool> {
    frame["sessions"]
        .as_array()?
        .iter()
        .find(|r| r["name"] == name)
        .map(|r| r["duplicate"] == false && r["unread"] == 0)
}
// Stable unread badges may last indefinitely on muted chats. Give the
// listener first refusal for a full minute before opening an old unread row.
fn can_visit(frame: &Value, name: &str, stable: Duration) -> bool {
    target_visible(frame, name) != Some(false)
        || (stable >= Duration::from_secs(60)
            && frame["sessions"].as_array().is_some_and(|rows| {
                rows.iter().any(|r| {
                    r["name"] == name
                        && r["duplicate"] == false
                        && r["unread"].as_u64().is_some_and(|n| n > 0)
                })
            }))
}
async fn inspect(s: &App, frame: &Value, target: &str, rules: &[Rule]) -> Result<(), String> {
    let origin = text(frame, "active");
    match target_visible(frame, target) {
        Some(_) => {
            s.desktop.inspect_session(frame, target).await?;
        }

        None => {
            s.desktop.catalog(frame, Some(target)).await?;
        }
    }
    let arrived = s.desktop.snapshot().await?;
    if text(&arrived, "active") != target
        || arrived["verified"] != true
        || arrived["group"] != true
        || fingerprint(&arrived).is_none()
    {
        return Err("切换群组后有其他操作".into());
    }
    let outcome = directory::refresh_locked(s, target).await;
    // Never switch back over a pending reply, draft, message, user tab switch,
    // or new unread preview. The next poll will observe this same frame.
    if !origin.is_empty() && frame["verified"] == true {
        let current = s.desktop.snapshot().await?;
        if fingerprint(&arrived) == fingerprint(&current)
            && target_visible(&current, origin) == Some(true)
            && !reserved(s, &current, rules).await
        {
            let _ = s.desktop.restore_chat(&current, origin).await;
        }
    }
    outcome.map(|_| ())
}
pub(crate) async fn watch(s: Shared) {
    let mut rooms = BTreeSet::new();
    let mut retry = BTreeMap::<String, Instant>::new();
    let mut scan_at = Instant::now();
    let mut previous = None;
    let mut stable_since = Instant::now();
    loop {
        sleep(Duration::from_secs(5)).await;
        let Ok(frame) = s.desktop.snapshot().await else {
            previous = None;
            continue;
        };
        let idle = fingerprint(&frame);
        let same = idle.is_some() && idle == previous;
        previous = idle;
        if !same {
            stable_since = Instant::now();
            continue;
        }
        let now = Instant::now();
        let refresh = now >= scan_at;
        let target = if refresh {
            None
        } else {
            let Ok(names) = directory::due_rooms().await else {
                continue;
            };
            let Some(name) = names.into_iter().find(|name| {
                rooms.contains(name)
                    && !ambiguous(name)
                    && name != text(&frame, "active")
                    && retry.get(name).is_none_or(|t| now >= *t)
                    && can_visit(&frame, name, stable_since.elapsed())
            }) else {
                continue;
            };
            Some(name)
        };
        let Ok(_lock) = s.write.try_lock() else {
            continue;
        };
        let Ok(rules) = s.store.rules().await else {
            continue;
        };
        let Ok(check) = s.desktop.snapshot().await else {
            continue;
        };
        if check != frame || reserved(&s, &frame, &rules).await {
            continue;
        }
        previous = None;
        if let Some(name) = target {
            phase("复查群成员", None);
            let success = inspect(&s, &frame, &name, &rules).await.is_ok();
            if !success {
                retry.insert(name, now + Duration::from_secs(90));
            }
            phase("已核验群目录", None);
        } else {
            phase("正在读取微信已有群", None);
            scan_at = now + Duration::from_secs(90);
            if let Ok(names) = s.desktop.catalog(&frame, None).await {
                let candidates = names.iter().map(|n| (n.clone(), None, vec![])).collect();
                let total = names.len();
                let (safe, dup) = unique(names);
                *DUPLICATES.lock().unwrap_or_else(|p| p.into_inner()) = dup;
                rooms = safe;
                if let Ok(n) = directory::ingest(candidates).await {
                    retry.retain(|k, t| rooms.contains(k) && now < *t);
                    scan_at = now + SCAN;
                    phase(
                        if n == total {
                            "已核验群目录"
                        } else {
                            "跳过名称冲突的群"
                        },
                        Some(n),
                    );
                    continue;
                }
            }
            phase("目录未能核验，稍后重试", None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn idle_check_skips_popups_drafts_and_new_previews() {
        let f = json!({"switchable":true,"draft":false,"active":"模拟","sessions":[{"name":"测试","unread":0,"duplicate":false}]});
        assert_eq!(target_visible(&f, "测试"), Some(true));
        let mut changed = f.clone();
        changed["sessions"][0]["unread"] = json!(1);
        assert_ne!(fingerprint(&f), fingerprint(&changed));
        assert_eq!(target_visible(&changed, "测试"), Some(false));
        assert!(!can_visit(&changed, "测试", Duration::from_secs(59)));
        assert!(can_visit(&changed, "测试", Duration::from_secs(60)));
        changed["sessions"][0]["duplicate"] = json!(true);
        assert!(!can_visit(&changed, "测试", Duration::from_secs(61)));
        changed["draft"] = json!(true);
        assert!(fingerprint(&changed).is_none());
        assert_eq!(unique(vec!["a".into(), "b".into(), "a".into()]).0.len(), 1);
    }
}
