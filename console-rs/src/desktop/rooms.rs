//! Read each chat through its own verified top-level window. Only bring a
//! window forward under the exclusive desktop lease, never for a normal poll.
use super::{Desktop, Endpoint, Frame, Quote, Window};
mod evidence;
use crate::{
    store::Rule,
    trace,
    workspace::{revision, text},
};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    sync::{LazyLock, Mutex},
    time::{Duration, Instant},
};
use tokio::time::sleep;
type R<T> = Result<T, String>;
static ATTEMPTS: LazyLock<Mutex<HashMap<String, Instant>>> = LazyLock::new(Default::default);
fn permit(key: String, secs: u64) -> bool {
    if std::env::var("WORKSPACE_READ_ONLY_TEST").as_deref() == Ok("1") {
        return false;
    }
    let mut map = ATTEMPTS.lock().unwrap_or_else(|e| e.into_inner());
    map.retain(|_, t| t.elapsed().as_secs() < 180);
    if map.get(&key).is_some_and(|t| t.elapsed().as_secs() < secs) {
        return false;
    }
    map.insert(key, Instant::now());
    true
}
// Only the unique holder of Desktop.lock.write() may set this marker.
// During an export all writes still queue on that lock. Other windows can
// be sampled by GET only, including while the file chooser is mapped.
static EXPORT: Mutex<Option<String>> = Mutex::new(None);
pub(super) struct Export;
impl Export {
    pub(super) fn start(title: &str) -> Self {
        *EXPORT.lock().unwrap_or_else(|e| e.into_inner()) = Some(title.into());
        Self
    }
}
impl Drop for Export {
    fn drop(&mut self) {
        *EXPORT.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}
fn reading_only(d: &Value, id: u32, policy: &Value, global: bool) -> bool {
    // Never ignore a child dialog belonging to this room. Even when a
    // global modal blocks input, unrelated verified lists are still readable.
    global
        && policy["room_isolation"] != false
        && d["windows"].as_array().is_some_and(|ws| {
            !ws.iter()
                .any(|w| w["parent"] == id && w["mapped"] == true && w["minimized"] != true)
        })
}
impl Endpoint {
    pub(super) async fn pinned_window(&self, pin: Option<&Window>) -> R<Window> {
        let Some(title) = pin.and_then(|w| w.room.as_deref()) else {
            return self.window().await;
        };
        let d = self.request("/desktop", None).await?;
        Window::parse(&d)?
            .room(&d, title)?
            .ok_or_else(|| "独立群窗已关闭".into())
    }
    pub(super) async fn read_main(&self, w: Window) -> R<Frame> {
        let path = format!("/window/{}/tree", w.id);
        Frame::parse(w, &self.request(&path, None).await?)
    }
    pub(super) async fn project(&self, w: &Window, payload: &Value) -> R<Frame> {
        if let Some(title) = w.room.as_ref() {
            let main = self.read_main(self.window().await?).await?;
            let native = if let Some(query) = w.placement(payload) {
                #[cfg(not(test))]
                let result = crate::native_admin::popup(&query).await?;
                #[cfg(test)]
                let result = self.request("/test-placement", Some(query)).await?;
                if result["ok"] != true {
                    return Err("微信前台群窗位置或缩放未核实，未执行点击".into());
                }
                Some(result["native"].clone())
            } else {
                None
            };
            Frame::project_on(w.clone(), payload, Some(main.session(title)?), native)
        } else {
            Frame::parse(w.clone(), payload)
        }
    }
    async fn front(&self, w: &Window) -> R<Window> {
        if w.popup {
            return Err("微信有弹窗，请处理后重试".into());
        }
        if w.focused {
            return Ok(w.clone());
        }
        let mut expected = w.clone();
        expected.focused = true;
        let result = self
            .request(
                "/tool",
                Some(json!({"name":"look","arguments":{"window":w.id}})),
            )
            .await?;
        if result["failed"] != false {
            return Err("微信窗口未能置前".into());
        }
        sleep(Duration::from_millis(70)).await;
        self.pinned_window(Some(w)).await?.require_same(&expected)?;
        Ok(expected)
    }
    pub(super) async fn active_room(&self, title: &str, id: Option<u64>) -> R<Frame> {
        let d = self.request("/desktop", None).await?;
        let main = Window::parse(&d)?;
        if id == Some(main.id.into()) {
            return self.read_main(main).await;
        }
        let Some(w) = main.room(&d, title)? else {
            if id.is_some() {
                return Err("原群窗不存在，已停止操作".into());
            }
            return self.read_main(main).await;
        };
        if id.is_some_and(|raw| raw != u64::from(w.id)) {
            return Err("群窗已更换".into());
        }
        let before = self
            .project(
                &w,
                &self
                    .request(&format!("/window/{}/tree", w.id), None)
                    .await?,
            )
            .await?;
        let snap = before.summary();
        if snap["detached_verified"] != true
            || snap["draft"] != false
            || snap["panel_open"] != false
            || snap["searching"] != false
        {
            return Err("群窗未就绪或有草稿".into());
        }
        let focused = self.front(&w).await?;
        let frame = self.frame(Some(&focused)).await?;
        frame.require_group(title)?;
        frame.require_empty()?;
        Ok(frame)
    }
    pub(super) async fn focused_frame(&self, title: &str) -> R<Frame> {
        let d = self.request("/desktop", None).await?;
        let main = Window::parse(&d)?;
        if main.focused {
            return self.read_main(main).await;
        }
        let room = main
            .room(&d, title)?
            .filter(|w| w.focused)
            .ok_or("目标窗口失去焦点")?;
        self.frame(Some(&room)).await
    }
    async fn open_room(&self, title: &str, main: &Frame) -> R<()> {
        let w = self.front(&main.window).await?;
        let before = self.frame(Some(&w)).await?;
        if !before.switchable() || before.summary()["panel_open"] != false {
            return Err("主窗口忙，稍后重试".into());
        }
        let at = before.session(title)?.point.ok_or("目标群当前不可见")?;
        if main.session(title)?.point != Some(at) {
            return Err("会话位置变化，稍后重试".into());
        }
        self.tool(&w, "click", json!({"at":at,"count":2})).await?;
        sleep(Duration::from_millis(260)).await;
        let d = self.request("/desktop", None).await?;
        let main = Window::parse(&d)?;
        let w = main.room(&d, title)?.ok_or("微信未确认打开独立群窗")?;
        let v = self
            .project(
                &w,
                &self
                    .request(&format!("/window/{}/tree", w.id), None)
                    .await?,
            )
            .await?
            .summary();
        if v["detached_verified"] != true {
            return Err("群窗标题与会话不符".into());
        }
        Ok(())
    }
}
impl Desktop {
    pub(crate) fn exporting(&self) -> bool {
        EXPORT.lock().unwrap_or_else(|e| e.into_inner()).is_some()
    }
    pub(crate) async fn live(&self) -> R<Value> {
        let _r = self.lock.read().await;
        let ep = self.endpoint()?;
        let d = ep.request("/desktop", None).await?;
        let main = ep.read_main(Window::parse(&d)?).await?;
        if !main.window.focused {
            if let Some(title) = d["windows"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|w| {
                    w["focused"] == true
                        && w["type"] == "normal"
                        && w["pid"].as_u64() == main.window.process_id()
                })
                .and_then(|w| w["title"].as_str())
            {
                if let (Ok(Some(w)), Ok(row)) = (main.window.room(&d, title), main.session(title)) {
                    let payload = ep.request(&format!("/window/{}/tree", w.id), None).await?;
                    if let Ok(room) = Frame::project(w, &payload, Some(row)) {
                        let mut v = room.summary();
                        if v["detached_verified"] == true {
                            let mut sessions = main.summary()["sessions"].take();
                            if let Some(items) = sessions.as_array_mut() {
                                for s in items {
                                    s["selected"] = json!(s["name"] == title)
                                }
                            }
                            v["sessions"] = sessions;
                            return Ok(v);
                        }
                    }
                }
            }
        }
        Ok(main.summary())
    }
    /// Read detached history without focusing, switching, or typing.
    pub(crate) async fn room_snapshot(&self, title: &str) -> R<Value> {
        let _r = self.lock.read().await;
        self.peek_room(title).await
    }
    // GETs only. History can sample an existing room without holding the
    // desktop lock across network requests or queuing ahead of a live write.
    pub(super) async fn peek_room(&self, title: &str) -> R<Value> {
        let ep = self.endpoint()?;
        let d = ep.request("/desktop", None).await?;
        let main = ep.read_main(Window::parse(&d)?).await?;
        let Some(w) = main.window.room(&d, title)? else {
            return Ok(main.summary());
        };
        let payload = ep.request(&format!("/window/{}/tree", w.id), None).await?;
        Ok(Frame::project(w, &payload, Some(main.session(title)?))?.summary())
    }
    pub(super) async fn existing_room(&self, title: &str) -> R<Option<Value>> {
        let _w = self.lock.write().await;
        let ep = self.endpoint()?;
        let d = ep.request("/desktop", None).await?;
        let main = Window::parse(&d)?;
        let Some(w) = main.room(&d, title)? else {
            return Ok(None);
        };
        let f = ep.active_room(title, Some(w.id.into())).await?;
        Ok(Some(f.opened("detached")))
    }
    pub(crate) async fn config_snapshot(&self, title: &str) -> R<Value> {
        if !cfg!(test) {
            if let Some(v) = self.existing_room(title).await? {
                return Ok(v);
            }
        }
        self.snapshot().await
    }
    pub(crate) async fn delivery_snapshot(&self, name: &str, id: &Value) -> R<Value> {
        let _w = self.lock.write().await;
        let id = id.as_u64().ok_or("缺少窗口编号")?;
        Ok(self
            .endpoint()?
            .active_room(name, Some(id))
            .await?
            .summary())
    }
    pub(crate) async fn poll_rooms(&self, rules: &[Rule]) -> R<Value> {
        self.read_rooms(rules).await.inspect_err(|reason| {
            // A failed inventory used to leave the previous "ok" or
            // "read-only" marker on every room until a successful read.
            for rule in rules {
                trace::window(&rule.chat, "error", reason);
            }
        })
    }
    async fn read_rooms(&self, rules: &[Rule]) -> R<Value> {
        if rules.iter().all(|r| r.policy["window_monitor"] == false) {
            for r in rules {
                trace::window(&r.chat, "skip", "使用主窗口会话预览")
            }
            return self.poll_snapshot().await;
        }
        let ep = self.endpoint()?;
        let (lease, exporter) = match self.lock.try_write() {
            Ok(guard) => (Some(guard), None),
            Err(_) => {
                let title = EXPORT.lock().unwrap_or_else(|e| e.into_inner()).clone();
                if title.is_some() {
                    (None, title)
                } else {
                    (Some(self.lock.write().await), None)
                }
            }
        };
        let readonly = lease.is_none();
        let d = ep.request("/desktop", None).await?;
        let main = ep.read_main(Window::parse(&d)?).await?;
        let mut frame = main.summary();
        if frame["logged_in"] != true {
            let reason = main.blocked_tree.unwrap_or(if frame["signed_out"] == true {
                "微信已退出登录，暂停收件，等待重新登录"
            } else if main.return_tab.is_some() && !readonly {
                "主窗口不在聊天页，等待返回后核验各群"
            } else {
                "无法核对主窗口会话列表，暂停收件，保留各群读取位置"
            });
            for rule in rules {
                trace::window(&rule.chat, "wait", reason);
            }
            if main.return_tab.is_some() && !readonly {
                drop(lease);
                return self.poll_snapshot().await;
            }
            return Ok(frame);
        }
        let mut rooms = Vec::new();
        let mut opened = readonly || main.window.popup;
        if readonly {
            frame["switchable"] = json!(false);
            frame["editable"] = json!(false);
        }
        for r in rules {
            let title = &r.chat;
            if r.policy["window_monitor"] == false {
                trace::window(title, "skip", "使用主窗口会话预览");
                continue;
            }
            let cooldown = r.policy["room_recovery_seconds"]
                .as_u64()
                .unwrap_or(15)
                .clamp(5, 120);
            let w = match main.window.room(&d, title) {
                Ok(Some(w)) => w,
                Ok(None) => {
                    trace::window(title, "wait", "等待自动打开独立群窗，保留会话预览");
                    if !opened
                        && !cfg!(test)
                        && r.mode == "auto"
                        && frame["popup"] == false
                        && frame["draft"] == false
                        && frame["searching"] == false
                        && main.session(title).is_ok()
                        && permit(format!("open/{}/{title}", main.window.id), cooldown)
                    {
                        opened = true;
                        if let Err(e) = ep.open_room(title, &main).await {
                            trace::window(title, "error", &e)
                        }
                    }
                    continue;
                }
                Err(e) => {
                    trace::window(title, "error", &e);
                    continue;
                }
            };
            let found = async {
                let payload = ep.request(&format!("/window/{}/tree", w.id), None).await?;
                let f = Frame::project(w.clone(), &payload, Some(main.session(title)?))?;
                let mut summary = f.summary();
                if summary["detached_verified"] != true {
                    return Err("无法确认群标题及输入框".to_owned());
                }
                if (reading_only(&d, w.id, &r.policy, w.popup || readonly)
                    || exporter.as_deref() == Some(title.as_str())
                        && r.policy["room_isolation"] != false)
                    && summary["draft"] == false
                    && summary["panel_open"] == false
                    && summary["searching"] == false
                {
                    summary["popup"] = json!(false);
                    summary["desktop_read_only"] = json!(true);
                    summary["editable"] = json!(false);
                    let reason = if f.new_messages_at(&payload).is_some() {
                        "群窗只读，有未读提示，等待恢复后核对最新位置"
                    } else {
                        "已核对独立群窗，只读收件，等待桌面恢复后复核投递"
                    };
                    trace::window(title, "wait", reason);
                    return Ok(summary);
                }
                if readonly {
                    summary["popup"] = json!(true);
                }
                // This badge can point *back* to the first unread message.
                // Never steal focus or scroll if the actual tail is current.
                let has_tail = summary["messages"]
                    .as_array()
                    .and_then(|a| a.last())
                    .is_some_and(|row| !text(row, "sender").is_empty());
                if let Some(at) = f.new_messages_at(&payload).filter(|_| {
                    !has_tail
                        && crate::multichat::recent_clock(text(&summary["sessions"][0], "time"))
                }) {
                    if !opened
                        && summary["popup"] == false
                        && summary["draft"] == false
                        && summary["panel_open"] == false
                        && permit(format!("tail/{}/{}", w.id, revision(&summary)), cooldown)
                    {
                        let pin = ep.front(&w).await?;
                        let now = ep.frame(Some(&pin)).await?;
                        now.require_group(title)?;
                        now.require_empty()?;
                        ep.tool(
                            &pin,
                            "scroll",
                            json!({"direction":"down","amount":15,"at":at}),
                        )
                        .await?;
                        sleep(Duration::from_millis(100)).await;
                        summary = ep.frame(Some(&pin)).await?.summary();
                    }
                    trace::window(title, "wait", "存在未读消息，正在核对最新位置");
                } else if summary["draft"] == true
                    || summary["popup"] == true
                    || summary["panel_open"] == true
                    || summary["searching"] == true
                {
                    trace::window(title, "wait", "保留群窗草稿、搜索、面板或弹窗，暂停收件");
                } else {
                    trace::window(title, "ok", "已核对群标题、消息列表及输入框")
                }
                Ok::<_, String>(summary)
            }
            .await;
            match found {
                Ok(mut v) => {
                    if !readonly && !w.popup {
                        ep.attest(&mut v, r).await;
                    }
                    rooms.push(v)
                }
                Err(e) => trace::window(title, "error", &e),
            }
        }
        if let Some(r) = rules
            .iter()
            .find(|r| frame["active"] == r.chat && rooms.iter().all(|v| v["active"] != r.chat))
        {
            if !readonly {
                ep.attest(&mut frame, r).await;
            }
        }
        if !rooms.is_empty() {
            frame["detached"] = json!(rooms)
        }
        Ok(frame)
    }
}

// A normal poll may only attest the existing text-before-photo case.
// The scheduler can additionally attest a small, proven newly appended
// suffix. A divider time on a non-tail row is not the time it arrived.
fn mention_rows(frame: &Value, rule: &Rule, added: Option<usize>) -> Vec<usize> {
    let Some(rows) = frame["messages"].as_array().filter(|a| a.len() >= 2) else {
        return vec![];
    };
    let end = rows.len() - 1;
    let last = &rows[end];
    if frame["active"] != rule.chat
        || rule.chat.is_empty()
        || rule.self_name.trim().is_empty()
        || frame["window_id"].as_u64().is_none()
        || frame["members"].as_u64().is_none()
        || frame["desktop_read_only"] == true
        || !(frame["detached_verified"] == true
            || frame["focused"] == true && frame["editable"] == true)
        || ["group", "logged_in", "verified"]
            .iter()
            .any(|k| frame[*k] != true)
        || ["draft", "panel_open", "popup", "searching"]
            .iter()
            .any(|k| frame[*k] != false)
        || !crate::multichat::recent_clock(text(last, "time"))
        || !(frame["verified_authors"].is_null() || frame["verified_authors"].is_object())
    {
        return vec![];
    }
    let count = match added {
        Some(n) if rule.mode == "auto" && (2..=rows.len().min(24)).contains(&n) => n,
        None if last["kind"] == "image" && !text(last, "sender").is_empty() => 2,
        _ => return vec![],
    };
    (rows.len() - count..end)
        .rev()
        .filter(|&i| {
            let a = &rows[i];
            let body = text(a, "text");
            a["kind"] == "text"
                && a["own"] != true
                && text(a, "sender").is_empty()
                && a["image_candidate"] != true
                && (crate::conversation::quotes_self(a, &rule.self_name)
                    || (a["quoted_target"].is_null()
                        && a["quote_text"].is_null()
                        && body.contains(['@', '＠'])
                        && crate::conversation::bound_mention(body, &rule.self_name)))
                && frame["verified_authors"].get(i.to_string()).is_none()
                && (added.is_some()
                    || text(a, "time").is_empty()
                    || crate::multichat::recent_clock(text(a, "time")))
                && !body.chars().any(char::is_control)
                && rows.iter().filter(|v| v["text"] == body).count() == 1
        })
        .take(2)
        .collect()
}

impl Desktop {
    /// `added` includes the current tail, not previously visible history.
    /// Do not queue behind a send/export or interrupt a card while removing it.
    pub(crate) async fn attest_mentions(&self, frame: &mut Value, rule: &Rule, added: usize) {
        let start = Instant::now();
        for i in mention_rows(frame, rule, Some(added)) {
            if start.elapsed() > Duration::from_millis(850) {
                break;
            }
            let Ok(_lease) = self.lock.try_write() else {
                break;
            };
            let Ok(ep) = self.endpoint() else { break };
            ep.attest_row(frame, rule, i).await;
        }
    }
}

impl Endpoint {
    async fn attest(&self, frame: &mut Value, r: &Rule) {
        for i in mention_rows(frame, r, None) {
            self.attest_row(frame, r, i).await;
        }
    }

    // Only a natively attested card can supply a missing author. Never type
    // or submit anything during this check. Keep the transcript immutable.
    async fn attest_row(&self, frame: &mut Value, r: &Rule, i: usize) {
        let rows = &frame["messages"];
        let body = text(&rows[i], "text");
        let clock = rows
            .as_array()
            .and_then(|rows| rows.last())
            .map(|row| text(row, "time"))
            .unwrap_or_default();
        let key = format!(
            "check/{}/{clock}/{}",
            revision(frame),
            crate::store::hash(
                &json!([body, rows[i]["quoted_target"], rows[i]["quote_text"]]).to_string()
            )
        );
        if !permit(key, 150) {
            return;
        }
        let result = async {
            let f = self
                .active_room(&r.chat, frame["window_id"].as_u64())
                .await?;
            let pin = &f.window;
            let check = |cur: &Frame| -> R<()> {
                cur.require_group(&r.chat)?;
                let live = cur.summary();
                if live["window_id"] != frame["window_id"]
                    || live["members"] != frame["members"]
                    || live["panel_open"] != false
                    || live["detached_verified"] != frame["detached_verified"]
                {
                    return Err("群窗或群信息已变化".into());
                }
                // The quote bar can hide earlier rows. Always remove our
                // unchanged card before comparing the restored transcript.
                if live["messages"] != frame["messages"] && cur.author_of_card(body).is_none() {
                    return Err("消息已变化".into());
                }
                Ok(())
            };
            check(&f)?;
            f.require_empty()?;
            let q = Quote {
                sender: String::new(),
                text: body.into(),
            };
            let opened = self.open_card(pin, &q, &check, true).await?;
            let author = opened.author_of_card(body).ok_or("未核实提问者")?;
            let card = self.frame(Some(pin)).await?;
            check(&card)?;
            if !card.editor_focused()
                || card.author_of_card(body).as_ref() != Some(&author)
                || card.remove_point() != opened.remove_point()
            {
                return Err("引用卡片已改变".to_string());
            }
            let point = card.remove_point().ok_or("引用栏已变化")?;
            self.tool(pin, "click", json!({"at":point})).await?;
            for delay in [80, 140, 220] {
                sleep(Duration::from_millis(delay)).await;
                let done = self.frame(Some(pin)).await?;
                done.require_group(&r.chat)?;
                if done.require_empty().is_ok() && check(&done).is_ok() {
                    if author.trim() != author
                        || author.chars().count() > 128
                        || author.chars().any(char::is_control)
                        || author.contains(['@', '＠'])
                        || author.eq_ignore_ascii_case(&r.self_name)
                        || matches!(
                            author.to_ascii_lowercase().as_str(),
                            "我" | "自己" | "me" | "you" | "系统消息" | "未知成员"
                        )
                    {
                        return Err("引用作者不明确或为当前帐号".into());
                    }
                    return Ok::<_, String>(author);
                }
            }
            Err("移除引用后未能复核群消息".into())
        }
        .await;
        if let Ok(author) = result {
            frame["verified_authors"][i.to_string()] = json!(author);
        } else {
            trace::emit(
                &r.chat,
                "",
                "merge",
                "wait",
                "提问者核验未通过，等待独立消息证据",
                0,
            );
        }
    }
}

#[cfg(test)]
mod isolate_tests {
    use super::*;
    fn desktop_with_notice() -> Value {
        json!({"wm":true,"windows":[
            {"id":19,"pid":100,"app_id":"wechat","type":"normal","title":"微信","scale":1,
             "mapped":true,"focused":false,"rect":[0,0,3440,1162]},
            {"id":20,"pid":100,"app_id":"wechat","type":"normal","title":"演练群","scale":1,
             "mapped":true,"focused":false,"rect":[450,100,598,640]},
            {"id":21,"pid":100,"app_id":"wechat","type":"normal","title":"微信","scale":1,
             "mapped":true,"focused":true,"rect":[0,0,420,130]}
        ]})
    }
    #[test]
    fn save_notice_cannot_impersonate_main_tree_or_login() {
        let d = desktop_with_notice();
        let main = Window::parse(&d).unwrap();
        assert_eq!(main.id, 19);
        assert!(main.popup);
        let mut payload = json!({"id":19,"rect":[0,0,3440,1162],"tree":{
            "role":"frame","name":"微信","bounds":[0,0,420,130],"states":{"showing":true},
            "children":[{"role":"label","name":"已保存0个文件，1个文件未能保存",
                "states":{"showing":true}}]}});
        let f = Frame::parse(main.clone(), &payload).unwrap();
        assert!(f.blocked_tree.unwrap().contains("保存失败"));
        assert_eq!(f.summary()["signed_out"], false);
        assert_eq!(f.summary()["switchable"], false);
        assert!(f.session("演练群").is_err());
        // Even a login control on a wrongly-sized sibling cannot start login recovery.
        payload["tree"]["children"][0]["name"] = json!("请使用手机微信扫码登录");
        let f = Frame::parse(main, &payload).unwrap();
        assert!(f.blocked_tree.unwrap().contains("尺寸"));
        assert_eq!(f.summary()["signed_out"], false);
        assert_eq!(f.summary()["login_state"], "unknown");
    }
    #[tokio::test]
    async fn save_notice_allows_verified_sibling_read_only_until_dismissed() {
        use axum::{routing::get, Json, Router};
        use std::sync::Arc;
        let windows = Arc::new(Mutex::new(desktop_with_notice()));
        let inventory = windows.clone();
        let main = json!({"id":19,"rect":[0,0,3440,1162],"tree":{
            "role":"frame","name":"","bounds":[0,0,3440,1162],"states":{"showing":true},
            "children":[{"role":"list","name":"会话","bounds":[0,0,300,800],"states":{"showing":true},
            "children":[{"role":"list item","name":"演练群\n小星: 在吗\n09:30","bounds":[0,0,300,50],
            "states":{"showing":true}}]}]}});
        let room = json!({"id":20,"title":"演练群","rect":[450,100,598,640],
            "tree":{"role":"frame","name":"演练群","bounds":[0,0,598,640],"states":{"showing":true},"children":[
                {"role":"label","name":"演练群(3)","states":{"showing":true},"children":[
                    {"role":"label","name":"演练群","states":{"showing":true}},
                    {"role":"label","name":"(3)","states":{"showing":true}}]},
                {"role":"text","name":"输入","states":{"showing":true,"enabled":true,"editable":true}},
                {"role":"button","name":"发送","states":{"showing":true,"enabled":false}},
                {"role":"list","name":"消息","bounds":[0,80,598,400],"states":{"showing":true},
                    "children":[{"role":"list item","name":"在吗","bounds":[0,140,598,72],
                    "states":{"showing":true}}]}]}});
        let service = Router::new()
            .route(
                "/api/pelorus/desktop",
                get(move || {
                    let d = inventory.lock().unwrap().clone();
                    async move { Json(d) }
                }),
            )
            .route(
                "/api/pelorus/window/19/tree",
                get(move || {
                    let v = main.clone();
                    async move { Json(v) }
                }),
            )
            .route(
                "/api/pelorus/window/20/tree",
                get(move || {
                    let v = room.clone();
                    async move { Json(v) }
                }),
            );
        let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let driver = Desktop {
            endpoint: Arc::new(Endpoint::new(
                &format!("http://{}", socket.local_addr().unwrap()),
                "mock".into(),
                "test".into(),
                Duration::from_secs(2),
            )),
            lock: Arc::default(),
        };
        tokio::spawn(async move { axum::serve(socket, service).await.unwrap() });
        let rules = [Rule {
            chat: "演练群".into(),
            mode: "auto".into(),
            ..Default::default()
        }];
        let observed = driver.poll_rooms(&rules).await.unwrap();
        let sibling = &observed["detached"][0];
        assert_eq!(sibling["desktop_read_only"], true);
        assert_eq!(sibling["editable"], false);
        assert_eq!(sibling["messages"][0]["sender"], "小星");
        assert!(driver
            .delivery_snapshot("演练群", &json!(20))
            .await
            .is_err());
        windows.lock().unwrap()["windows"]
            .as_array_mut()
            .unwrap()
            .pop();
        let after = driver.poll_rooms(&rules).await.unwrap();
        assert_eq!(after["detached"][0]["detached_verified"], true);
        assert!(after["detached"][0]["desktop_read_only"].is_null());
    }

    #[test]
    fn sibling_dialog_keeps_other_room_readable_without_input_permission() {
        let d = json!({"windows":[{"id":20,"parent":17,"mapped":true,"type":"dialog"}]});
        assert!(reading_only(&d, 5, &json!({}), true));
        assert!(!reading_only(&d, 17, &json!({}), true));
        assert!(!reading_only(&d, 5, &json!({"room_isolation":false}), true));
        assert!(!reading_only(&d, 5, &json!({}), false));
    }
}
