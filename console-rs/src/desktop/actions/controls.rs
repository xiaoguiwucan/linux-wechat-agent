//! Views used by one foreground user action. Never make popup exceptions to
//! Window::require_same in the normal delivery path.
use super::super::actions::{Candidate, Kind, Query};
use super::*;

impl Window {
    // Only the current main window's one mapped nonmodal Qt utility popup
    // (same PID and application) may cover the desktop during a query.
    pub(in crate::desktop) fn transient(&self, desktop: &Value) -> Result<Option<Self>, String> {
        let mut now = Self::parse(desktop)?;
        let visible_popup = now.popup;
        now.popup = false;
        now.require_same(self)?;
        if !visible_popup {
            return Ok(None);
        }
        let windows = desktop["windows"].as_array().ok_or("窗口列表不可用")?;
        let mut possible = windows.iter().filter(|w| {
            mapped(w)
                && w["id"] != self.id
                && (w["parent"] == self.id
                    || (is_wechat(w)
                        && (w["modal"] == true
                            || matches!(
                                w["type"].as_str(),
                                Some("utility" | "dialog" | "popup" | "menu")
                            ))))
        });
        let w = possible.next().ok_or("找不到候选窗口")?;
        let pid = self.pid.filter(|n| *n > 0).ok_or("缺少微信进程标识")?;
        if possible.next().is_some()
            || w["type"] != "utility"
            || w["parent"] != self.id
            || w["pid"] != pid
            || !is_wechat(w)
            || w["modal"] == true
        {
            return Err("存在其他弹窗或候选窗口身份不符".into());
        }
        let id = w["id"]
            .as_u64()
            .and_then(|v| u32::try_from(v).ok())
            .filter(|id| *id > 0)
            .ok_or("候选窗口编号无效")?;
        let rect = Rect::parse(&w["rect"]).ok_or("候选窗口边界无效")?;
        let scale = w["scale"].as_f64().unwrap_or(self.scale);
        if !(0.01..=16.).contains(&scale) {
            return Err("候选窗口比例无效".into());
        }
        Ok(Some(Self {
            room: None,
            id,
            pid: Some(pid),
            rect,
            scale,
            x11: w["protocol"] == "x11",
            workarea: None,
            focused: false,
            popup: true,
        }))
    }

    pub(in crate::desktop) fn popup_query(&self, q: &Query<'_>) -> Value {
        let r = self.rect;
        json!({"pid":self.pid,"rect":[r.x,r.y,r.w,r.h],"kind":q.kind.as_str(),"name":q.name,"alias":"","group":true})
    }

    pub(in crate::desktop) fn covers(&self, [x, y]: [i64; 2]) -> bool {
        let r = self.rect;
        x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h
    }

    pub(in crate::desktop) fn choice(
        &self,
        payload: &Value,
        q: &Query<'_>,
    ) -> Result<Option<[i64; 2]>, String> {
        if payload["id"] != self.id || Rect::parse(&payload["rect"]) != Some(self.rect) {
            // Some Pelorus versions return the main tree for an independent
            // utility. Never interpret it as a popup or use its coordinates.
            return if self.popup {
                Ok(None)
            } else {
                Err("候选树与微信窗口不符".into())
            };
        }
        let root = &payload["tree"];
        let bounds = Rect::parse(&root["bounds"]).ok_or("候选树缺少有效边界")?;
        let mut controls = Actions::default();
        controls.visit(root, self.popup);
        let lists: Vec<_> = controls
            .lists
            .into_iter()
            .filter(|n| {
                if self.popup && name(n).is_empty() {
                    return true;
                }
                match q.kind {
                    Kind::Search => matches!(
                        name(n),
                        "搜索结果"
                            | "搜索结果列表"
                            | "Search results"
                            | "Search Results"
                            | "群聊"
                            | "Group Chats"
                    ),
                    Kind::Mention => matches!(
                        name(n),
                        "提醒谁"
                            | "选择提醒的人"
                            | "选择要提醒的人"
                            | "选择群成员"
                            | "@群成员"
                            | "提及建议"
                            | "Mentions"
                    ),
                }
            })
            .collect();
        let list = match lists.as_slice() {
            [] => return Ok(None),
            [list] => *list,
            _ => return Err("存在多处候选列表，未操作".into()),
        };
        let viewport = Rect::parse(&list["bounds"]).ok_or("无法核对候选区")?;
        let mut rows = vec![];
        for row in children(list) {
            if !matches!(
                role(row),
                "list item" | "menu item" | "table row" | "tree item" | "table cell" | "label"
            ) {
                return Err("无法确认候选列表结构".into());
            }
            let rect = Rect::parse(&row["bounds"]);
            let safe = rect.is_some_and(|r| {
                r.intersect(bounds) == Some(r) && r.intersect(viewport) == Some(r)
            });
            let point = self.point(bounds, row, Some(list));
            rows.push(Candidate {
                label: name(row).to_string(),
                height: rect.map(|r| r.h).unwrap_or(0),
                point: point.filter(|_| {
                    safe && visible(row)
                        && row["states"]["enabled"] == true
                        && row["states"]["stale"] != true
                }),
            });
        }
        q.pick(
            &rows,
            matches!(name(list), "群聊" | "Group Chats"),
            self.popup && name(list).is_empty(),
        )
    }
}

#[derive(Default)]
struct Actions<'a> {
    login: Vec<&'a Value>,
    search: Vec<&'a Value>,
    lists: Vec<&'a Value>,
    has_chat_ui: bool,
}

impl<'a> Actions<'a> {
    fn visit(&mut self, n: &'a Value, popup: bool) {
        if !visible(n) || n["states"]["stale"] == true {
            return;
        }
        match role(n) {
            "list" | "list box" | "table" | "tree" | "tree table" | "menu" | "popup menu" => {
                self.has_chat_ui |= matches!(
                    name(n),
                    "会话"
                        | "会话列表"
                        | "聊天列表"
                        | "Chats"
                        | "Conversations"
                        | "消息"
                        | "消息列表"
                        | "Messages"
                        | "Chat history"
                );
                self.lists.push(n);
            }
            "list item" | "tree item" | "table row" | "table cell" | "menu item"
            | "document web" | "document text" | "log" | "image" => {}
            "button" | "push button" | "toggle button" => {
                if matches!(
                    name(n),
                    "登录" | "重新登录" | "进入微信" | "Log in" | "Log In"
                ) {
                    self.login.push(n);
                }
                self.has_chat_ui |= matches!(name(n), "发送" | "Send");
            }
            "entry" | "text" | "editable text" | "paragraph" | "search box" => {
                if role(n) == "search box"
                    || matches!(name(n), "搜索" | "搜索框" | "搜索联系人、群聊" | "Search")
                {
                    self.search.push(n);
                }
                self.has_chat_ui = true;
            }
            _ if label(n) => {}
            _ if !popup
                && matches!(
                    name(n),
                    "消息列表"
                        | "聊天记录"
                        | "聊天消息"
                        | "聊天内容"
                        | "消息"
                        | "Messages"
                        | "Chat history"
                ) => {}
            _ => {
                for child in children(n) {
                    self.visit(child, popup);
                }
            }
        }
    }
}

impl Frame {
    pub(in crate::desktop) fn login_point(&self, payload: &Value) -> Result<[i64; 2], String> {
        self.window.ready()?;
        let root = &payload["tree"];
        let mut controls = Actions::default();
        controls.visit(root, false);
        if self.login_state != "login_button"
            || self.logged_in
            || self.searching
            || controls.has_chat_ui
        {
            return Err("当前并非独立的微信登录界面".into());
        }
        let [button] = controls.login.as_slice() else {
            return Err("需且仅需一个登录按钮".into());
        };
        if button["states"]["enabled"] != true {
            return Err("登录按钮暂不可用".into());
        }
        let bounds = Rect::parse(&root["bounds"]).ok_or("登录页边界异常")?;
        self.window
            .point(bounds, button, None)
            .ok_or_else(|| "登录按钮不在可点击区域".into())
    }
    pub(in crate::desktop) fn search_field(
        &self,
        payload: &Value,
        expect: Option<&str>,
    ) -> Result<Option<[i64; 2]>, String> {
        let root = &payload["tree"];
        let mut controls = Actions::default();
        controls.visit(root, false);
        let [field] = controls.search.as_slice() else {
            return Err("未找到唯一的微信搜索框".into());
        };
        if field["states"]["enabled"] != true
            || (expect.is_some() && field["states"]["focused"] != true)
            || !(field["text"] == expect.unwrap_or_default()
                || (expect.unwrap_or_default().is_empty() && field["text"].is_null()))
        {
            return Err("搜索框失焦或内容改变，已停止".into());
        }
        if field["bounds"].is_null() {
            return Ok(None);
        }
        let bounds = Rect::parse(&root["bounds"]).ok_or("搜索页边界异常")?;
        self.window
            .point(bounds, field, None)
            .map(Some)
            .ok_or_else(|| "搜索框不可见".into())
    }
    pub(in crate::desktop) fn rich_draft(&self, body: &str) -> Result<(), String> {
        let tail = self
            .editor_text
            .as_deref()
            .and_then(|s| s.strip_prefix('\u{fffc}'))
            .ok_or("未识别到微信原生提及，未提交消息")?;
        if !self.editor_focused
            || self.send_enabled != Some(true)
            || (!body.is_empty() && !tail.starts_with(char::is_whitespace))
            || tail.trim_start() != body
        {
            return Err("原生提及、焦点或正文已经变化，请检查草稿".into());
        }
        Ok(())
    }
    pub(in crate::desktop) fn new_mention_echo(
        &self,
        before: &Self,
        member: &str,
        body: &str,
    ) -> bool {
        let Some(last) = self.messages.last() else {
            return false;
        };
        if !(last.sender.is_empty() || matches!(last.sender.as_str(), "我" | "自己" | "Me" | "You"))
        {
            return false;
        }
        let Some(tail) = last.text.strip_prefix(&format!("@{member}")) else {
            return false;
        };
        tail.starts_with(char::is_whitespace)
            && tail.trim_start() == body
            && self.has_new_echo(before, &last.text)
    }
}
