//! Foreground-only Pelorus operations. The scheduler cannot invoke searches
//! or type names into dialogs. Only the current window's own utility popup is
//! admitted, only during one query, and only while the editor still agrees.
use super::{validate_name, Desktop, Endpoint, Frame, Window, UNCERTAIN};
use crate::workspace::revision;
use serde_json::{json, Value};
use std::time::Duration;
use tokio::time::sleep;
#[cfg(target_os = "linux")]
mod atspi;
#[cfg(test)]
mod tests;

type R<T> = Result<T, String>;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Search,
    Mention,
}
impl Kind {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Search => "search",
            Self::Mention => "mention",
        }
    }
}
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Candidate {
    pub label: String,
    pub height: i64,
    pub point: Option<[i64; 2]>,
}
pub(super) struct Query<'a> {
    pub kind: Kind,
    pub name: &'a str,
}
fn section(name: &str) -> bool {
    matches!(
        name,
        "群聊"
            | "联系人"
            | "搜索网络结果"
            | "聊天记录"
            | "功能"
            | "常用"
            | "最近"
            | "Group Chats"
            | "Contacts"
            | "Web Search"
            | "Chat history"
            | "Chats"
    )
}
fn single_name(name: &str) -> R<()> {
    validate_name(name)?;
    if name.chars().count()>128 || name.chars().any(|ch|matches!(ch,'\u{fffc}'|'\u{200b}'..='\u{200f}'|'\u{2028}'..='\u{202e}'|'\u{2060}'..='\u{2069}'|'\u{feff}')){
        return Err("名称过长或含不可见字符".into());
    }
    Ok(())
}
fn member_name(name: &str) -> R<()> {
    single_name(name)?;
    let compact = name.split_whitespace().collect::<String>().to_lowercase();
    if matches!(
        compact.as_str(),
        "所有人" | "全体" | "全体成员" | "everyone" | "all" | "allmembers"
    ) || name.contains(['@', '＠'])
    {
        return Err("请选择唯一的群成员，不能提及全体".into());
    }
    Ok(())
}

impl Query<'_> {
    // A Qt utility has unnamed flat rows. Section headings and local results
    // have a 1:2 height ratio in the current Qt client. Never treat the first
    // highlighted row or a web/contact result as a group.
    pub(super) fn pick(
        &self,
        rows: &[Candidate],
        named_group: bool,
        flat: bool,
    ) -> R<Option<[i64; 2]>> {
        let mut group = named_group;
        let mut match_row = None;
        let unit = rows.first().map_or(0, |r| r.height);
        if self.kind == Kind::Search
            && flat
            && !rows.first().is_some_and(|r| section(&r.label) && unit > 0)
        {
            return Ok(None);
        }
        for row in rows {
            let hit = match self.kind {
                Kind::Search => {
                    if (flat && row.height == unit) || (!flat && section(&row.label)) {
                        group = matches!(row.label.as_str(), "群聊" | "Group Chats")
                            && row.point.is_some();
                        continue;
                    }
                    group && (!flat || row.height == 2 * unit) && row.label == self.name
                }
                Kind::Mention => {
                    if section(&row.label) {
                        return Err("成员候选结构不匹配".into());
                    }
                    row.label.strip_prefix('@').unwrap_or(&row.label).trim() == self.name
                }
            };
            if hit && match_row.replace(row).is_some() {
                return Err("存在多个同名候选，请在微信中核对".into());
            }
        }
        match_row
            .map(|r| r.point.ok_or_else(|| "候选未完整显示或不可用".to_owned()))
            .transpose()
    }
}

// A single-use, read-only helper running as the desktop user in the Selkies
// container. The catalog projection returns only existing group rows.
pub(crate) fn popup_cli(raw: &str) -> Value {
    #[cfg(target_os = "linux")]
    {
        if raw.len() <= 4096
            && serde_json::from_str::<Value>(raw).is_ok_and(|q| q["kind"] == "placement")
        {
            return atspi::placement::lookup(raw)
                .unwrap_or_else(|code| json!({"ok":false,"code":code}));
        }
        if raw.len() <= 1024
            && serde_json::from_str::<Value>(raw).is_ok_and(|q| q["kind"] == "catalog")
        {
            return atspi::catalog::catalog(raw)
                .unwrap_or_else(|code| json!({"ok":false,"code":code}));
        }
        if raw.len() <= 8192
            && serde_json::from_str::<Value>(raw).is_ok_and(|q| q["kind"] == "quote")
        {
            return atspi::quote_lookup(raw).unwrap_or_else(|code| json!({"ok":false,"code":code}));
        }
        match atspi::lookup(raw) {
            Ok(Some([x, y])) => json!({"ok":true,"x":x,"y":y,"count":1}),
            Ok(None) => json!({"ok":false,"code":"not_found"}),
            Err(code) => json!({"ok":false,"code":code}),
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = raw;
        json!({"ok":false,"code":"unsupported"})
    }
}

impl Endpoint {
    async fn payload(&self, pin: &Window) -> R<Value> {
        self.request(&format!("/window/{}/tree", pin.id), None)
            .await
    }

    async fn matching_query(
        &self,
        pin: &Window,
        q: &Query<'_>,
        expected: &str,
        version: &str,
    ) -> R<(Option<Window>, Value)> {
        let popup = pin.transient(&self.request("/desktop", None).await?)?;
        let payload = self.payload(pin).await?;
        // Use the original window identity only after verifying the popup
        // independently. This exception cannot be used by send_checked.
        let f = Frame::parse(pin.clone(), &payload)?;
        match q.kind {
            Kind::Search => {
                f.search_field(&payload, Some(expected))?;
            }
            Kind::Mention => {
                let frame = f.summary();
                f.require_group(frame["active"].as_str().ok_or("无法确认当前群")?)?;
                if revision(&frame) != version {
                    return Err("输入提及时群聊或消息已变化".into());
                }
                f.require_draft(expected)?;
            }
        }
        Ok((popup, payload))
    }

    async fn target_point(
        &self,
        pin: &Window,
        q: &Query<'_>,
        popup: Option<&Window>,
        payload: &Value,
    ) -> R<Option<[i64; 2]>> {
        let Some(window) = popup else {
            return pin.choice(payload, q);
        };
        // A separate Qt popup may not have its own Pelorus tree. If so,
        // resolve just the single matching row using the read-only helper.
        if let Ok(p) = self.payload(window).await {
            if let Some(point) = window.choice(&p, q)? {
                return Ok(Some(point));
            }
        }
        let answer = crate::native_admin::popup(&window.popup_query(q)).await?;
        if answer["ok"] == false
            && matches!(
                answer["code"].as_str(),
                Some("not_found" | "stale" | "popup")
            )
        {
            return Ok(None);
        }
        let (Some(x), Some(y)) = (answer["x"].as_i64(), answer["y"].as_i64()) else {
            return Err("未确认唯一的微信候选项".into());
        };
        if answer["ok"] != true || answer["count"] != 1 || !window.covers([x, y]) {
            return Err("候选项位置或数量异常".into());
        }
        Ok(Some([x, y]))
    }

    async fn query_action(
        &self,
        pin: &Window,
        popup: &Option<Window>,
        point: Option<[i64; 2]>,
    ) -> R<()> {
        if &pin.transient(&self.request("/desktop", None).await?)? != popup {
            return Err("候选窗口有所变化，未点击".into());
        }
        let payload = match point {
            Some(at) => json!({"name":"click","arguments":{"at":at}}),
            None => json!({"name":"key","arguments":{"keys":"Escape"}}),
        };
        let result = self.request("/tool", Some(payload)).await?;
        if result["failed"] != false || !result["text"].is_string() {
            return Err("微信候选操作未确认，请人工检查".into());
        }
        Ok(())
    }

    async fn select(&self, pin: &Window, q: Query<'_>, expected: &str, version: &str) -> R<()> {
        let mut prior = None;
        for ms in [110, 130, 150, 180, 200, 240, 260, 320] {
            sleep(Duration::from_millis(ms)).await;
            let (popup, payload) = self.matching_query(pin, &q, expected, version).await?;
            let Some(at) = self.target_point(pin, &q, popup.as_ref(), &payload).await? else {
                prior = None;
                continue;
            };
            if prior.as_ref() == Some(&(popup.clone(), at)) {
                let (latest, _) = self.matching_query(pin, &q, expected, version).await?;
                if latest != popup {
                    return Err("候选窗口已改变，未选择".into());
                }
                return self.query_action(pin, &popup, Some(at)).await;
            }
            prior = Some((popup, at));
        }
        // Cancel only the popup/search we opened. Do not clear an unknown or
        // changed draft, click a default result, or retry an uncertain write.
        if let Ok((popup, _)) = self.matching_query(pin, &q, expected, version).await {
            if q.kind == Kind::Search || popup.is_some() {
                let _ = self.query_action(pin, &popup, None).await;
            }
        }
        Err("未找到唯一且完整可见的候选，已停止，请核对微信".into())
    }
}

impl Desktop {
    pub(crate) async fn click_login(&self) -> R<()> {
        let _lock = self.lock.write().await;
        let ep = self.endpoint()?;
        let pin = ep.window().await?;
        let point = |payload: &Value| Frame::parse(pin.clone(), payload)?.login_point(payload);
        let at = point(&ep.payload(&pin).await?)?;
        ep.window().await?.require_same(&pin)?;
        if point(&ep.payload(&pin).await?)? != at {
            return Err("登录按钮位置发生变化".into());
        }
        ep.tool(&pin, "click", json!({"at":at})).await
    }

    pub async fn search_group(&self, title: &str) -> R<Value> {
        single_name(title)?;
        let _lock = self.lock.write().await;
        let ep = self.endpoint()?;
        let pin = ep.window().await?;
        let payload = ep.payload(&pin).await?;
        let initial = Frame::parse(pin.clone(), &payload)?;
        initial.ready()?;
        if initial.matches(title) {
            initial.require_group(title)?;
            return Ok(initial.opened("current_chat"));
        }
        if initial.session(title).as_ref().err().map(String::as_str) != Some(super::NOT_VISIBLE) {
            return Err("会话列表已变化，请重新核对目标群".into());
        }
        if initial.summary()["draft"] == true {
            return Err("请先处理当前微信草稿".into());
        }
        match initial.search_field(&payload, None)? {
            Some(at) => ep.tool(&pin, "click", json!({"at":at})).await?,
            None => ep.tool(&pin, "key", json!({"keys":"ctrl+f"})).await?,
        }
        let query = Query {
            kind: Kind::Search,
            name: title,
        };
        ep.matching_query(&pin, &query, "", "").await?;
        ep.tool(&pin, "type", json!({"text":title,"replace":false}))
            .await?;
        ep.select(&pin, query, title, "").await?;
        for ms in [80, 160, 250, 400, 600] {
            sleep(Duration::from_millis(ms)).await;
            let current = ep.frame(Some(&pin)).await?;
            if current.require_group(title).is_ok() {
                return Ok(current.opened("search"));
            }
        }
        Err("搜索后未能核实目标群，已停止".into())
    }

    pub async fn compose(&self, title: &str, body: &str, member: &str, send: bool) -> R<Value> {
        single_name(title)?;
        let mut content = body;
        if !member.is_empty() {
            member_name(member)?;
            if let Some(tail) = body.strip_prefix(&format!("@{member}")) {
                if tail.starts_with(char::is_whitespace) {
                    content = tail.trim_start();
                }
            }
        }
        crate::guard::validate_delivery(title, content, "manual-foreground-action")?;
        if send && member.is_empty() {
            let current = self.snapshot().await?;
            return self.send_checked(title, content, &revision(&current)).await;
        }
        let _lock = self.lock.write().await;
        let ep = self.endpoint()?;
        let mut current = ep.frame(None).await?;
        let pin = current.window.clone();
        let version = revision(&current.summary());
        let stable = |f: &Frame| -> R<()> {
            f.require_group(title)?;
            if revision(&f.summary()) != version {
                return Err("群成员或消息发生变化，已停止，请人工检查输入框".into());
            }
            Ok(())
        };
        stable(&current)?;
        current.require_empty()?;
        if !current.editor_focused() {
            let at = current.editor_point()?;
            ep.tool(&pin, "click", json!({"at":at})).await?;
            current = ep.frame(Some(&pin)).await?;
            stable(&current)?;
            current.require_empty()?;
        }
        if !current.editor_focused() {
            return Err("消息输入框没有获得焦点".into());
        }
        let rich = !member.is_empty();
        if rich {
            let expected = format!("@{member}");
            ep.tool(&pin, "type", json!({"text":expected,"replace":false}))
                .await?;
            ep.select(
                &pin,
                Query {
                    kind: Kind::Mention,
                    name: member,
                },
                &expected,
                &version,
            )
            .await?;
            sleep(Duration::from_millis(100)).await;
            let inserted = ep.frame(Some(&pin)).await?;
            stable(&inserted)?;
            inserted.rich_draft("")?;
        }
        let typed = if rich {
            format!(" {content}")
        } else {
            content.to_owned()
        };
        ep.tool(&pin, "type", json!({"text":typed,"replace":false}))
            .await?;
        let draft = |f: &Frame| -> R<()> {
            stable(f)?;
            if rich {
                f.rich_draft(content)
            } else {
                f.require_draft(content)
            }
        };
        draft(&ep.frame(Some(&pin)).await?)?;
        let mention = if rich {
            json!({"display":member,"rich":true})
        } else {
            json!({})
        };
        if !send {
            return Ok(
                json!({"ok":true,"sent":false,"draft":true,"verified":true,"mention":mention}),
            );
        }
        let before = ep.frame(Some(&pin)).await?;
        draft(&before)?;
        let unknown =
            json!({"ok":false,"sent":false,"confirmed":false,"uncertain":true,"error":UNCERTAIN});
        if ep
            .tool(&pin, "key", json!({"keys":"Return"}))
            .await
            .is_err()
        {
            return Ok(unknown);
        }
        for ms in [90, 160, 300, 500, 750] {
            sleep(Duration::from_millis(ms)).await;
            let Ok(after) = ep.frame(Some(&pin)).await else {
                return Ok(unknown);
            };
            if after.require_group(title).is_err() {
                return Ok(unknown);
            }
            if after.require_empty().is_ok() && after.new_mention_echo(&before, member, content) {
                return Ok(
                    json!({"ok":true,"confirmed":true,"sent":true,"uncertain":false,"mention":mention,"input_cleared":true,"confirmed_by":"desktop_echo"}),
                );
            }
        }
        Ok(unknown)
    }
}
