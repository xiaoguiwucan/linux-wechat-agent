//! The separate Qt chat-records window exposes dated rows, including on
//! filtered pages. There is no message ID, author, or total count in this
//! control. Only inspect the currently visible page of an already open window.
use super::{children, is_wechat, mapped, role, visible, Frame, Rect, Window};
#[cfg(test)]
#[path = "native_tests.rs"]
mod tests;
use crate::{
    desktop::{Desktop, HistoryRow},
    recovery::clock,
    store::hash,
    workspace::text,
};
use regex::Regex;
use serde_json::{json, Value};
use std::{collections::BTreeMap, sync::LazyLock, time::Duration};

const UNSAFE: &str = "聊天记录窗口与目标群不符，未导入";
const BUSY: &str = "微信正在处理实时消息，稍后核对聊天记录";
const MISSING: &str = "未找到该群已打开的聊天记录窗口";

#[derive(PartialEq)]
struct Surface {
    pid: u64,
    id: u32,
    name: String,
    members: u32,
    rect: Rect,
}

impl Surface {
    fn find(desktop: &Value, main: &Window, title: &str) -> Result<Self, String> {
        let pid = main.process_id().filter(|v| *v > 0).ok_or(UNSAFE)?;
        let expected = format!("\"{title}\"的聊天记录(");
        let windows = desktop["windows"].as_array().ok_or(UNSAFE)?;
        let mut candidates = windows.iter().filter_map(|w| {
            if !is_wechat(w) || w["pid"] != pid {
                return None;
            }
            let suffix = text(w, "title")
                .strip_prefix(&expected)?
                .strip_suffix(')')?;
            let count = suffix.parse::<u32>().ok()?;
            (count > 0 && count.to_string() == suffix).then_some((w, count))
        });
        let (w, members) = candidates.next().ok_or(MISSING)?;
        let id = w["id"]
            .as_u64()
            .and_then(|i| u32::try_from(i).ok())
            .ok_or(UNSAFE)?;
        if candidates.next().is_some()
            || !mapped(w)
            || w["type"] != "normal"
            || w["modal"] != false
            || !(w["parent"].is_null() || w["parent"] == 0)
            || id == 0
            || id == main.id
            || windows.iter().filter(|v| v["id"] == id).count() != 1
        {
            return Err(UNSAFE.into());
        }
        Ok(Self {
            pid,
            id,
            members,
            name: text(w, "title").into(),
            rect: Rect::parse(&w["rect"]).ok_or(UNSAFE)?,
        })
    }

    fn page(&self, data: &Value, title: &str, now: i64) -> Result<Vec<HistoryRow>, String> {
        let root = &data["tree"];
        if data["id"] != self.id
            || data["pid"].as_u64().is_some_and(|p| p != self.pid)
            || data["title"].as_str().is_some_and(|t| t != self.name)
            || Rect::parse(&data["rect"]) != Some(self.rect)
            || Rect::parse(&root["bounds"]) != Some(self.rect)
            || root["name"] != self.name
            || role(root) != "frame"
            || !showing(root)
        {
            return Err(UNSAFE.into());
        }
        // Only transparent containers may enclose the native list. Ignore
        // user-provided labels, editors, nested list items and documents.
        let mut stack: Vec<_> = children(root).collect();
        let mut records = None;
        while let Some(node) = stack.pop() {
            if !showing(node) {
                continue;
            }
            match role(node) {
                "filler" => stack.extend(children(node)),
                "list" if node["name"] == "聊天记录" => {
                    if records.replace(node).is_some() {
                        return Err(UNSAFE.into());
                    }
                }
                _ => {}
            }
        }
        let list = records.ok_or(UNSAFE)?;
        let viewport = Rect::parse(&list["bounds"])
            .and_then(|v| v.intersect(self.rect))
            .ok_or(UNSAFE)?;
        let mut rows = Vec::new();
        let mut ranks = BTreeMap::new();
        let mut visible_rows = 0;
        for node in children(list).filter(|n| role(n) == "list item" && showing(n)) {
            if Rect::parse(&node["bounds"])
                .and_then(|b| b.intersect(viewport))
                .is_none()
            {
                continue;
            }
            visible_rows += 1;
            let Some((raw, at)) = dated(text(node, "name"), now) else {
                continue;
            };
            let body = raw.replace("\r\n", "\n");
            let digest = hash(&body);
            let ordinal = ranks.entry((at, digest.clone())).or_insert(0_usize);
            *ordinal += 1;
            let kind = kind(&body);
            let clipped = body.chars().count() > 8192;
            rows.push(HistoryRow {
                uid: hash(&json!(["native", title, at, digest, *ordinal]).to_string()),
                at,
                sender: String::new(),
                body: if clipped {
                    body.chars().take(8192).collect()
                } else {
                    body
                },
                kind: kind.into(),
                verified: false,
                reason: if clipped {
                    "聊天记录仅保留长消息片段，作者待核对"
                } else {
                    "聊天记录仅核对了时间，作者待核对"
                }
                .into(),
            });
        }
        if visible_rows > 0 && rows.is_empty() {
            return Err("当前页没有可核对完整日期和时间的消息".into());
        }
        Ok(rows)
    }
}

fn showing(node: &Value) -> bool {
    visible(node) && node["states"]["stale"] != true
}

fn dated(raw: &str, now: i64) -> Option<(&str, i64)> {
    static SUFFIX: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r" ([0-9]{4}年[0-9]{1,2}月[0-9]{1,2}日 (?:[01][0-9]|2[0-3]):[0-5][0-9])\z")
            .expect("absolute WeChat date")
    });
    let date = SUFFIX.captures(raw)?;
    let body = &raw[..date.get(0)?.start()];
    if body.trim().is_empty() || body.contains('\0') {
        return None;
    }
    Some((body, clock(&date[1], now)?))
}

fn kind(body: &str) -> &'static str {
    match body.trim_end() {
        "[图片]" | "[Image]" => "image",
        "[语音]" | "[Voice]" => "voice",
        "[视频]" | "[Video]" => "video",
        "[表情]" | "[动画表情]" | "[Sticker]" => "sticker",
        s if s.starts_with("[链接]") || s.starts_with("[文件]") || s.starts_with("[File]") => {
            "link_or_file"
        }
        _ => "text",
    }
}

impl Desktop {
    pub(crate) async fn native_history(
        &self,
        title: &str,
        now: i64,
    ) -> Result<Vec<HistoryRow>, String> {
        if title.trim().is_empty()
            || title.trim() != title
            || title.chars().any(char::is_control)
            || crate::discovery::ambiguous(title)
        {
            return Err(UNSAFE.into());
        }
        let ep = self.endpoint()?;
        let get_page = async {
            if self.lock.try_read().is_err() {
                return Err(BUSY.into());
            }
            let desktop = ep.request("/desktop", None).await?;
            let main = Window::parse(&desktop)?;
            let surface = Surface::find(&desktop, &main, title)?;
            // A title alone could be a private chat. Demand independent
            // same-process Qt group labels and member count. Neither the
            // minimized main window nor the group needs keyboard focus.
            let detached = main.room(&desktop, title)?;
            let main = ep.read_main(main).await?;
            let group = if let Some(w) = detached {
                let payload = ep.request(&format!("/window/{}/tree", w.id), None).await?;
                Frame::project(w, &payload, Some(main.session(title)?))?
            } else {
                main
            };
            if !group.logged_in
                || !group.matches(title)
                || group.members != Some(surface.members)
                || group.window.process_id() != Some(surface.pid)
            {
                return Err(UNSAFE.into());
            }
            let page = ep
                .request(&format!("/window/{}/tree", surface.id), None)
                .await?;
            if self.lock.try_read().is_err() {
                return Err(BUSY.into());
            }
            let after = ep.request("/desktop", None).await?;
            if Surface::find(&after, &Window::parse(&after)?, title)? != surface {
                return Err(UNSAFE.into());
            }
            surface.page(&page, title, now)
        };
        tokio::time::timeout(Duration::from_secs(3), get_page)
            .await
            .map_err(|_| "微信聊天记录窗口读取超时")?
    }
}
