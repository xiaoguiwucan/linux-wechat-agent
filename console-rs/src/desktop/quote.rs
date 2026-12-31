use super::{Desktop, Endpoint, Frame, Window};
use crate::{store::hash, workspace::text};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{collections::HashMap, sync::Mutex, time::Instant};
use tokio::time::{sleep, Duration};

const QUOTE_ERRORS: &[(&str, &str)] = &[
    ("popup", "微信未弹出引用菜单，未输入或发送消息"),
    ("not_found", "微信菜单缺少可核验的引用项，未发送"),
    ("geometry", "微信引用期间前台窗口或缩放发生变化，未发送"),
    ("stale", "微信引用菜单位置已变化，未发送"),
    ("accessibility", "微信引用菜单暂时不可读，未发送"),
    ("placement", "微信前台群窗位置或缩放未核实，未执行点击"),
    ("ambiguous", "微信未提供唯一的引用菜单"),
];
pub(super) fn quote_error(code: &str) -> &'static str {
    QUOTE_ERRORS
        .iter()
        .find(|x| x.0 == code)
        .map_or("微信未提供唯一的引用菜单", |x| x.1)
}
pub(crate) fn quote_failure(error: &str) -> Option<&'static str> {
    QUOTE_ERRORS.iter().find(|x| x.1 == error).map(|x| x.1)
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Quote {
    pub sender: String,
    pub text: String,
}
impl Quote {
    pub(super) fn matches(&self, label: &str) -> bool {
        [" : ", " ： "]
            .into_iter()
            .any(|sep| label == format!("引用 {} 的消息{}{}", self.sender, sep, self.text))
    }
}

// Only short-lived hashes cross the planning boundary. Match the entire
// expanded card again immediately before typing, even if the clipped list
// item and the sidebar still look exactly the same.
#[derive(Default)]
pub(super) struct FoldedProofs(Mutex<HashMap<String, (Instant, String)>>);
fn folded_key(frame: &Value, q: &Quote) -> Option<String> {
    let row = frame["messages"].as_array()?.last()?;
    (row["share_kind"] == "folded"
        && row["sender"] == q.sender
        && row["text"] == q.text
        && row["share_preview_hash"].is_string())
    .then(|| {
        hash(
            &json!([
                frame["window_id"],
                frame["active"],
                frame["members"],
                row["sender"],
                row["time"],
                row["share_hash"],
                row["share_preview_hash"]
            ])
            .to_string(),
        )
    })
}
impl FoldedProofs {
    fn remember(&self, key: String, body: &str) {
        let mut map = self.0.lock().unwrap_or_else(|e| e.into_inner());
        map.retain(|_, (at, _)| at.elapsed() < Duration::from_secs(180));
        if map.len() >= 64 {
            if let Some(oldest) = map
                .iter()
                .min_by_key(|(_, (at, _))| *at)
                .map(|(k, _)| k.clone())
            {
                map.remove(&oldest);
            }
        }
        map.insert(key, (Instant::now(), hash(body)));
    }
    fn matches(&self, key: &str, body: &str) -> bool {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(key)
            .is_some_and(|(at, expected)| {
                at.elapsed() < Duration::from_secs(180) && *expected == hash(body)
            })
    }
}

impl Desktop {
    // Called only after the scheduler consumed a newly observed, named tail.
    // Never queue behind a send, click a URL or expand a document in WeChat.
    pub(crate) async fn expand_folded(&self, frame: &Value) -> Result<String, String> {
        let title = text(frame, "active");
        let row = frame["messages"]
            .as_array()
            .and_then(|r| r.last())
            .ok_or("没有新增折叠行")?;
        let q = Quote {
            sender: text(row, "sender").into(),
            text: text(row, "text").into(),
        };
        let key = folded_key(frame, &q).ok_or("未核实折叠消息预览")?;
        if title.is_empty()
            || q.sender.is_empty()
            || !frame["window_id"].is_u64()
            || frame["draft"] != false
            || frame["desktop_read_only"] == true
            || std::env::var("WORKSPACE_READ_ONLY_TEST").as_deref() == Ok("1")
        {
            return Err("桌面只读或折叠消息不可核验".into());
        }
        let _lease = self.lock.try_write().map_err(|_| "桌面忙，暂不展开消息")?;
        let ep = self.endpoint()?;
        let ready = ep.active_room(title, frame["window_id"].as_u64()).await?;
        let check = |cur: &Frame| -> Result<(), String> {
            cur.require_group(title)?;
            let live = cur.summary();
            if live["window_id"] != frame["window_id"]
                || live["members"] != frame["members"]
                || live["panel_open"] != false
                || live["detached_verified"] != frame["detached_verified"]
                || (cur.photo_card().is_none() && live["messages"] != frame["messages"])
            {
                return Err("核验折叠原文时群窗或消息变化".into());
            }
            Ok(())
        };
        check(&ready)?;
        ready.require_empty()?;
        let pin = &ready.window;
        let card = ep.open_candidate(pin, &q, &check, false, true).await?;
        let result = card
            .card_text()
            .filter(|_| card.empty_card(&q))
            .map(|(_, body)| body.to_owned())
            .ok_or("折叠原文或作者未通过微信引用核验");
        ep.dismiss_card(pin, &card, &check).await?;
        let body = result?;
        ep.folded.remember(key, &body);
        Ok(body)
    }
}

impl Endpoint {
    // Only poll the already-open menu. Replaying the click, selecting an
    // ambiguous menu or retrying a write after Return would be unsafe.
    pub(super) async fn wait_quote_menu(
        &self,
        pin: &Window,
        start: &Frame,
        query: &Value,
    ) -> Result<[i64; 2], String> {
        for (attempt, ms) in [90, 115, 210].into_iter().enumerate() {
            sleep(Duration::from_millis(ms)).await;
            if attempt > 0 {
                self.pinned_window(Some(pin)).await?.require_same(pin)?;
            }
            #[cfg(not(test))]
            let out = crate::native_admin::popup(query).await?;
            #[cfg(test)]
            let out = self.request("/test-popup", Some(query.clone())).await?;
            if attempt < 2
                && out["ok"] == false
                && out.get("count").is_none()
                && matches!(
                    out["code"].as_str(),
                    Some("popup" | "not_found" | "accessibility")
                )
            {
                continue;
            }
            return start.menu_point(query, &out);
        }
        Err(quote_error("popup").into())
    }

    pub(super) async fn prepare_quote(
        &self,
        pin: &Window,
        q: &Quote,
        check: &impl Fn(&Frame) -> Result<(), String>,
    ) -> Result<Frame, String> {
        let card = self.open_card(pin, q, check, false).await?;
        if let Some(key) = folded_key(&card.summary(), q) {
            if !card
                .card_text()
                .is_some_and(|(_, body)| self.folded.matches(&key, body))
            {
                self.dismiss_card(pin, &card, check).await?;
                return Err("折叠原文与接收时不符或核验已过期，未发送".into());
            }
        }
        Ok(card)
    }
    async fn dismiss_card(
        &self,
        pin: &Window,
        first: &Frame,
        check: &impl Fn(&Frame) -> Result<(), String>,
    ) -> Result<(), String> {
        let (label, remove) = first.photo_card().ok_or("未能核实引用栏")?;
        let next = self.frame(Some(pin)).await?;
        check(&next)?;
        if !next.editor_focused() || next.photo_card() != Some((label, remove)) {
            return Err("引用或草稿已变化，停止操作".into());
        }
        self.tool(pin, "click", json!({"at":remove})).await?;
        for ms in [70, 140, 210] {
            sleep(Duration::from_millis(ms)).await;
            let restored = self.frame(Some(pin)).await?;
            if restored.require_empty().is_ok() {
                return check(&restored);
            }
        }
        Err("移除临时引用后，未能核实原消息".into())
    }
    pub(super) async fn open_card(
        &self,
        pin: &Window,
        q: &Quote,
        check: &impl Fn(&Frame) -> Result<(), String>,
        author_only: bool,
    ) -> Result<Frame, String> {
        self.open_candidate(pin, q, check, author_only, false).await
    }
    async fn open_candidate(
        &self,
        pin: &Window,
        q: &Quote,
        check: &impl Fn(&Frame) -> Result<(), String>,
        author_only: bool,
        inspect: bool,
    ) -> Result<Frame, String> {
        let path = format!("/window/{}/tree", pin.id);
        let payload = self.request(&path, None).await?;
        let start = self.project(pin, &payload).await?;
        check(&start)?;
        let (at, query) = if author_only {
            start.author_point(&payload, q)?
        } else {
            start.quote_point(&payload, q)?
        };
        self.tool(pin, "click", json!({"at":at,"button":"right"}))
            .await?;
        let action = async {
            let point = self.wait_quote_menu(pin, &start, &query).await?;
            self.tool(pin, "click", json!({"at":point})).await
        }
        .await;
        if let Err(e) = action {
            if let Ok(f) = self.frame(Some(pin)).await {
                if check(&f).is_ok() && f.require_empty().is_ok() && !f.editor_focused() {
                    let _ = self.tool(pin, "key", json!({"keys":"Escape"})).await;
                }
            }
            return Err(e);
        }
        for ms in [75, 140, 250] {
            sleep(Duration::from_millis(ms)).await;
            let f = self.frame(Some(pin)).await?;
            check(&f)?;
            if ((inspect && f.photo_card().is_some())
                || (!author_only && f.empty_card(q))
                || (author_only && f.author_of_card(&q.text).is_some()))
                && f.editor_focused()
            {
                return Ok(f);
            }
            if f.require_empty().is_err() && f.remove_point().is_none() {
                break;
            }
        }
        Err("未能核对微信原生引用的作者和原文，未发送，请检查引用栏".into())
    }
}
