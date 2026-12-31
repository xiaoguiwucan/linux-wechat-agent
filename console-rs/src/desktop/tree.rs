//! Projection of one accessibility snapshot. Never select controls from
//! message bodies, contact previews, embedded documents or hidden panels.

use std::{collections::HashMap, sync::LazyLock};

use regex::Regex;
use serde::Serialize;
use serde_json::{json, Value};

#[path = "actions/controls.rs"]
mod action_controls;
#[path = "history/native.rs"]
mod native_history;
#[path = "photo_evidence.rs"]
mod photo_evidence;
#[path = "quote_controls.rs"]
mod quote_controls;
#[path = "roster_controls.rs"]
mod roster_controls;
#[path = "shares.rs"]
mod shares;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Rect {
    x: i64,
    y: i64,
    w: i64,
    h: i64,
}

impl Rect {
    fn parse(v: &Value) -> Option<Self> {
        let [x, y, w, h] = if v.is_array() {
            [&v[0], &v[1], &v[2], &v[3]]
        } else {
            [&v["x"], &v["y"], &v["w"], &v["h"]]
        };
        let r = Self {
            x: x.as_i64()?,
            y: y.as_i64()?,
            w: w.as_i64()?,
            h: h.as_i64()?,
        };
        (r.w > 0
            && r.h > 0
            && [r.x, r.y, r.w, r.h]
                .iter()
                .all(|n| i32::try_from(*n).is_ok()))
        .then_some(r)
    }

    fn intersect(self, clip: Self) -> Option<Self> {
        let x = self.x.max(clip.x);
        let y = self.y.max(clip.y);
        let w = (self.x + self.w).min(clip.x + clip.w) - x;
        let h = (self.y + self.h).min(clip.y + clip.h) - y;
        (w > 0 && h > 0).then_some(Self { x, y, w, h })
    }
}

#[derive(Clone, PartialEq)]
pub(super) struct Window {
    pub id: u32,
    pub(super) room: Option<String>,
    pid: Option<u64>,
    rect: Rect,
    scale: f64,
    x11: bool,
    workarea: Option<Rect>,
    pub(super) focused: bool,
    pub(super) popup: bool,
}

fn is_wechat(w: &Value) -> bool {
    w["app_id"]
        .as_str()
        .is_some_and(|id| id.eq_ignore_ascii_case("wechat"))
}

fn mapped(w: &Value) -> bool {
    w["mapped"] == true
        && ["minimized", "other_desktop", "shaded"]
            .iter()
            .all(|k| w[*k] != true)
}

impl Window {
    // Keep the output in the window pin. A menu clipped by the panel can
    // only be identified from the matching output, never the chat size.
    fn workarea(desktop: &Value, w: &Value) -> Option<Rect> {
        let id = w["output"].as_u64()?;
        if w["protocol"] != "x11" {
            return None;
        }
        let mut matches = desktop["outputs"]
            .as_array()?
            .iter()
            .filter(|o| o["id"] == id);
        let output = matches.next()?;
        let screen = Rect::parse(&output["rect"])?;
        let area = Rect::parse(&output["workarea"])?;
        (matches.next().is_none() && area.intersect(screen) == Some(area)).then_some(area)
    }
    pub(super) fn process_id(&self) -> Option<u64> {
        self.pid
    }
    pub fn parse(desktop: &Value) -> Result<Self, String> {
        let windows = desktop["windows"]
            .as_array()
            .filter(|_| desktop["wm"] == true)
            .ok_or("无法读取微信桌面窗口")?;
        // Qt continues exposing the sidebar after the main frame is
        // minimized. It is a read-only witness for sibling chat windows.
        // The hidden frame itself can never pass ready()/require_same().
        let minimized_main = |w: &Value| {
            w["mapped"] == true
                && w["minimized"] == true
                && w["other_desktop"] != true
                && w["shaded"] != true
                && w["pid"].is_u64()
                && windows.iter().any(|s| {
                    is_wechat(s)
                        && mapped(s)
                        && s["pid"] == w["pid"]
                        && s["id"] != w["id"]
                        && s["modal"] != true
                        && s["type"] == "normal"
                        && s["parent"].as_u64().unwrap_or_default() == 0
                })
        };
        let mut frames = windows.iter().filter(|w| {
            (mapped(w) || minimized_main(w))
                && is_wechat(w)
                && matches!(w["title"].as_str(), Some("微信" | "WeChat"))
                && w["modal"] != true
                && w["parent"].as_u64().unwrap_or_default() == 0
                && !matches!(w["type"].as_str(), Some("utility" | "dialog" | "popup"))
                && Rect::parse(&w["rect"]).is_some_and(|b| b.w >= 240 && b.h >= 320)
        });
        let w = frames.next().ok_or("微信主窗口不可见，请检查桌面")?;
        if frames.next().is_some() {
            return Err("微信主窗口不唯一，已停止操作".into());
        }
        let id = w["id"]
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .ok_or("窗口编号无效")?;
        let scale = w["scale"]
            .as_f64()
            .filter(|s| *s > 0.0 && *s <= 16.0)
            .ok_or("窗口缩放比例无效")?;
        let popup = windows.iter().any(|other| {
            mapped(other)
                && other["id"] != w["id"]
                && (other["parent"] == w["id"]
                    || (is_wechat(other)
                        && (other["modal"] == true
                            // The Qt save-result notice can be an unparented
                            // normal frame named WeChat. It is never a main
                            // window, but still blocks keyboard/mouse input.
                            || (other["pid"].as_u64().is_some_and(|pid| pid > 0)
                                && other["pid"] == w["pid"]
                                && matches!(other["title"].as_str(), Some("微信" | "WeChat"))
                                && Rect::parse(&other["rect"]).is_some_and(|r| r.h < 320))
                            || matches!(
                                other["type"].as_str(),
                                Some("utility" | "dialog" | "popup" | "menu")
                            ))))
        });
        Ok(Self {
            room: None,
            id,
            pid: w["pid"].as_u64(),
            rect: Rect::parse(&w["rect"]).ok_or("窗口坐标无效")?,
            scale,
            x11: w["protocol"] == "x11",
            workarea: Self::workarea(desktop, w),
            focused: mapped(w) && w["focused"] == true,
            popup,
        })
    }

    pub(super) fn room(&self, desktop: &Value, title: &str) -> Result<Option<Self>, String> {
        let Some(pid) = self.pid.filter(|n| *n > 0) else {
            return Ok(None);
        };
        if title.is_empty() || matches!(title, "微信" | "WeChat") {
            return Ok(None);
        }
        let mut choices = desktop["windows"]
            .as_array()
            .ok_or("窗口列表不可用")?
            .iter()
            .filter(|w| w["title"] == title && w["pid"] == pid && is_wechat(w));
        let Some(w) = choices.next() else {
            return Ok(None);
        };
        if choices.next().is_some()
            || !mapped(w)
            || w["modal"] == true
            || w["type"] != "normal"
            || w["parent"].as_u64().unwrap_or_default() != 0
        {
            return Err("群窗重名、最小化或类型不符".into());
        }
        let rect = Rect::parse(&w["rect"])
            .filter(|r| r.w >= 320 && r.h >= 320)
            .ok_or("群窗区域不可用")?;
        let id = w["id"]
            .as_u64()
            .and_then(|v| u32::try_from(v).ok())
            .filter(|id| *id != self.id)
            .ok_or("群窗编号无效")?;
        let scale = w["scale"]
            .as_f64()
            .filter(|v| *v > 0. && *v <= 16.)
            .ok_or("群窗比例无效")?;
        let popup = self.popup
            || desktop["windows"]
                .as_array()
                .unwrap()
                .iter()
                .any(|other| mapped(other) && other["parent"] == id);
        Ok(Some(Self {
            room: Some(title.into()),
            id,
            pid: Some(pid),
            rect,
            scale,
            x11: w["protocol"] == "x11",
            workarea: Self::workarea(desktop, w),
            focused: w["focused"] == true,
            popup,
        }))
    }
    fn ready(&self) -> Result<(), String> {
        if !self.focused {
            return Err("微信窗口没有获得焦点，请先打开微信桌面".into());
        }
        if self.popup {
            return Err("微信有弹窗，请处理后重试".into());
        }
        Ok(())
    }

    pub fn require_same(&self, pin: &Self) -> Result<(), String> {
        self.ready()?;
        if self != pin {
            return Err("微信窗口、进程、位置或缩放发生变化，已中止操作".into());
        }
        Ok(())
    }

    // Pelorus can retain the old scaled client size across a resolution
    // change. AT-SPI may also legitimately report logical Qt dimensions.
    // Ask a third source only for a foreground X11 client with disagreement.
    pub(in crate::desktop) fn placement(&self, payload: &Value) -> Option<Value> {
        let root = Rect::parse(&payload["tree"]["bounds"])?;
        if !self.x11
            || !self.focused
            || self.popup
            || self.room.is_none()
            || payload["id"] != self.id
            || Rect::parse(&payload["rect"]) != Some(self.rect)
            || (self.rect.w == root.w && self.rect.h == root.h)
        {
            return None;
        }
        Some(json!({"kind":"placement","pid":self.pid,"title":self.room}))
    }

    // Keep the original window untouched for pinning, display and echo
    // checks. Only the pointer projection may use independent coordinates.
    fn pointer_for(&self, root: Rect, observed: &Value) -> Result<Self, String> {
        let fail = "微信前台群窗位置或缩放未核实，未执行点击";
        let rect = Rect::parse(&observed["rect"]).ok_or(fail)?;
        if !self.x11
            || !self.focused
            || self.popup
            || self.room.is_none()
            || !self
                .pid
                .is_some_and(|pid| pid > 0 && observed["pid"] == pid)
            || observed["title"].as_str() != self.room.as_deref()
            || !observed["xid"]
                .as_u64()
                .is_some_and(|i| i > 0 && i <= u32::MAX as u64)
            || (rect != self.rect && rect != root)
            || (rect != self.rect && (rect.x != self.rect.x || rect.y != self.rect.y))
        {
            return Err(fail.into());
        }
        let mut mapped = self.clone();
        mapped.rect = rect;
        Ok(mapped)
    }

    fn logical_scale(&self, root: Rect) -> Option<(f64, f64)> {
        // The compositor's reported scale may be 1 even when Qt uses
        // fractional logical coordinates (e.g. 2752 logical = 3440 pixels).
        let sx = self.rect.w as f64 / root.w as f64;
        let sy = self.rect.h as f64 / root.h as f64;
        if !(0.25..=8.).contains(&sx) || (sx - sy).abs() > 0.015 {
            return None;
        }
        Some((sx, sy))
    }

    /// AT-SPI bounds are relative to the root's logical origin, while Pelorus
    /// expects screen pixels. Clip using the list viewport as well as the root.
    fn point(&self, root: Rect, node: &Value, list: Option<&Value>) -> Option<[i64; 2]> {
        let mut rect = Rect::parse(&node["bounds"])?.intersect(root)?;
        if let Some(list) = list {
            if !list["bounds"].is_null() {
                rect = rect.intersect(Rect::parse(&list["bounds"])?)?;
            }
        }
        let (sx, sy) = self.logical_scale(root)?;
        let middle = |origin: i64, start: i64, size: i64, limit: i64, scale: f64| {
            let low = ((start - origin) as f64 * scale).ceil() as i64;
            let high = (((start + size - origin) as f64 * scale).ceil() as i64).min(limit);
            (high > low).then_some((low + high) / 2)
        };
        Some([
            self.rect.x + middle(root.x, rect.x, rect.w, self.rect.w, sx)?,
            self.rect.y + middle(root.y, rect.y, rect.h, self.rect.h, sy)?,
        ])
    }
}

fn visible(node: &Value) -> bool {
    node["states"]["showing"] == true && node["states"]["defunct"] != true
}

fn role(node: &Value) -> &str {
    node["role"].as_str().unwrap_or_default()
}

fn name(node: &Value) -> &str {
    node["name"].as_str().unwrap_or_default().trim()
}

fn children(node: &Value) -> impl Iterator<Item = &Value> {
    node["children"].as_array().into_iter().flatten()
}

// Only the native left navigation bar can return an idle secondary
// tab to Chats. Ignore embedded web pages, conversations and item content.
fn navigation(tree: &Value) -> Option<&Value> {
    let root = Rect::parse(&tree["bounds"])?;
    let mut todo = vec![tree];
    let mut found = None;
    while let Some(n) = todo.pop() {
        if !visible(n) {
            continue;
        }
        match role(n) {
            "tool bar" if matches!(name(n), "导航" | "Navigation") => {
                let bar = Rect::parse(&n["bounds"])?;
                if bar.x > root.x + root.w / 8 || bar.w > root.w / 4 || bar.h < root.h / 2 {
                    continue;
                }
                for item in children(n) {
                    if visible(item)
                        && role(item) == "button"
                        && matches!(name(item), "微信" | "WeChat" | "Chats")
                        && item["states"]["enabled"] == true
                    {
                        let r = Rect::parse(&item["bounds"])?;
                        if r.intersect(bar) != Some(r) || found.replace(item).is_some() {
                            return None;
                        }
                    }
                }
            }
            "frame" | "filler" | "panel" | "layered pane" | "root pane" | "section" => {
                todo.extend(children(n))
            }
            _ => (),
        }
    }
    found
}
fn label(node: &Value) -> bool {
    matches!(role(node), "label" | "static" | "static text" | "heading")
}

/// A Qt group title has a compound parent and two independently exposed labels.
fn group_title(n: &Value) -> Option<(&str, u32)> {
    let mut labels = children(n).filter(|c| visible(c) && label(c));
    let title = name(labels.next()?);
    let count = name(labels.next()?);
    if title.is_empty()
        || labels.next().is_some()
        || name(n).replace(' ', "") != format!("{title}{count}").replace(' ', "")
    {
        return None;
    }
    let digits = count
        .strip_prefix('(')
        .and_then(|v| v.strip_suffix(')'))
        .or_else(|| count.strip_prefix('（').and_then(|v| v.strip_suffix('）')))?;
    if !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let members = digits.parse().ok()?;
    (members > 0).then_some((title, members))
}

#[derive(Default)]
struct Controls<'a> {
    quote: Vec<&'a Value>,
    remove_quote: Vec<&'a Value>,
    info: Vec<&'a Value>,
    roster: Vec<&'a Value>,
    expand: Vec<&'a Value>,
    sessions: Vec<&'a Value>,
    transcripts: Vec<&'a Value>,
    editors: Vec<&'a Value>,
    send: Vec<&'a Value>,
    labels: Vec<&'a str>,
    groups: Vec<(&'a str, u32)>,
    login: bool,
    login_buttons: Vec<&'a Value>,
    qr_required: bool,
    waiting_mobile: bool,
    searching: bool,
}

impl<'a> Controls<'a> {
    fn visit(&mut self, n: &'a Value) {
        if !visible(n) {
            return;
        }
        if role(n) == "invalid" && name(n).starts_with("引用 ") {
            self.quote.push(n)
        }
        match role(n) {
            "list" | "list box" | "tree" | "tree table" | "table" => {
                match name(n) {
                    "聊天成员" | "Chat Members" => self.roster.push(n),
                    "会话" | "会话列表" | "聊天列表" | "Chats" | "Conversations" => {
                        self.sessions.push(n)
                    }
                    "消息" | "消息列表" | "聊天记录" | "聊天消息" | "聊天内容" | "Messages"
                    | "Chat history" => self.transcripts.push(n),
                    _ => {}
                }
                return;
            }
            "list item" | "tree item" | "table row" | "table cell" | "menu" | "popup menu"
            | "menu item" | "log" | "document web" | "document text" => return,
            "button" | "push button" | "toggle button" | "image" => {
                match name(n) {
                    "查看更多群成员" | "View All Members" if role(n) != "image" => {
                        self.expand.push(n)
                    }
                    "聊天信息" | "Chat Info" if role(n) != "image" => self.info.push(n),
                    "删除引用消息" | "Remove Quote" if role(n) != "image" => {
                        self.remove_quote.push(n)
                    }
                    "二维码" | "扫码登录" | "QR Code" | "Scan QR Code"
                        if n["states"]["stale"] != true =>
                    {
                        // A profile QR image alone does not prove sign-out.
                        self.login |= !matches!(name(n), "二维码" | "QR Code");
                        self.qr_required = true;
                    }
                    "登录" | "重新登录" | "进入微信" | "Log in" | "Log In"
                        if role(n) != "image" && n["states"]["stale"] != true =>
                    {
                        self.login = true;
                        self.login_buttons.push(n);
                    }
                    "发送" | "Send" if role(n) != "image" => self.send.push(n),
                    _ => {}
                }
                return;
            }
            "entry" | "text" | "editable text" | "paragraph" | "search box" => {
                if role(n) == "search box"
                    || matches!(name(n), "搜索" | "搜索框" | "搜索联系人、群聊" | "Search")
                {
                    self.searching |= n["states"]["focused"] == true
                        || n["text"].as_str().is_some_and(|s| !s.is_empty());
                } else if n["states"]["editable"] == true && n["states"]["enabled"] == true {
                    self.editors.push(n);
                }
                return;
            }
            _ if label(n) => {
                self.labels.push(name(n));
                if let Some(group) = group_title(n) {
                    self.groups.push(group);
                }
                if n["states"]["stale"] != true {
                    match name(n) {
                        "请使用手机微信扫码登录"
                        | "请使用微信扫码登录"
                        | "请用手机微信扫码登录"
                        | "请使用手机微信扫描二维码登录"
                        | "扫码登录"
                        | "Scan QR code to log in" => {
                            self.login = true;
                            self.qr_required = true;
                        }
                        "请在手机上确认登录"
                        | "请在手机微信上确认登录"
                        | "请在手机微信确认登录"
                        | "Confirm login on your phone" => {
                            self.login = true;
                            self.waiting_mobile = true;
                        }
                        _ => {}
                    }
                }
                return;
            }
            _ => {}
        }
        for child in children(n) {
            self.visit(child);
        }
    }
}

#[derive(Serialize, Clone)]
pub(super) struct Session {
    name: String,
    pub selected: bool,
    preview: String,
    time: String,
    unread: u32,
    duplicate: bool,
    #[serde(skip)]
    pub point: Option<[i64; 2]>,
}

#[derive(Serialize)]
struct Message {
    sender: String,
    #[serde(flatten)]
    share: Option<shares::Share>,
    #[serde(skip_serializing_if = "Option::is_none")]
    quoted_target: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    quote_text: Option<String>,
    // A native mention of this account requires evidence from this exact row
    // and this snapshot's selected session. Never reuse a previous badge.
    self_mention: String,
    text: String,
    kind: &'static str,
    // Qt exposes each message as a full-width row. Horizontal alignment
    // and sender direction cannot be inferred from this rectangle.
    own: Option<bool>,
    time: String,
    // A possible image is not evidence of a sender. Only the native menu
    // can distinguish a picture from a literal message reading "图片".
    #[serde(skip_serializing_if = "Option::is_none")]
    image_candidate: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    quoted_image_sha: Option<String>,
    #[serde(skip)]
    photo_row: Option<Value>,
}

static CLOCK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r"^(?:(?:今天|昨天|前天|周[一二三四五六日天]|星期[一二三四五六日天]|(?:[0-9]{4}年)?[0-9]{1,2}月[0-9]{1,2}日|[0-9]{2,4}[-/][0-9]{1,2}[-/][0-9]{1,2})\s*)?(?:上午|下午|晚上|凌晨|中午)?\s*(?:[01]?[0-9]|2[0-3]):[0-5][0-9]$"
).expect("valid time regex")
});
static UNREAD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^(?:\[有人[@＠]我\][\p{Zs}\t]*\n?[\p{Zs}\t]*)?\[([0-9]{1,6})\+?条(?:未读(?:消息)?)?\]",
    )
    .expect("valid unread regex")
});
// A display count (UNREAD) alone is insufficient evidence to discard arbitrary
// preview text. Accept one strict count, optionally paired with one Qt alert.
static PREVIEW_BADGE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\[[1-9][0-9]{0,5}条(?:未读消息)?\](?:[ \t　]*\n|[ \t　]+)")
        .expect("valid preview badge regex")
});
static MENTION_BADGES: LazyLock<Regex> = LazyLock::new(|| {
    let alert = r"\[有人[@＠]我\]";
    let count = r"\[[1-9][0-9]{0,5}条(?:未读消息)?\]";
    let gap = r"[\p{Zs}\t]*\n?[\p{Zs}\t]*";
    let separator = r"(?:[\p{Zs}\t]*\n|[\p{Zs}\t]+)";
    Regex::new(&format!(
        "^(?:{alert}{gap}{count}|{count}{gap}{alert}){separator}"
    ))
    .expect("valid paired mention badges")
});

fn single_line(text: &str) -> bool {
    !text.contains([
        '\n', '\r', '\u{b}', '\u{c}', '\u{85}', '\u{2028}', '\u{2029}',
    ])
}

fn native_mention_name(text: &str) -> Option<&str> {
    let mut markers = text.match_indices(['@', '＠']);
    let (start, marker) = markers.next()?;
    if markers.next().is_some() {
        return None;
    }
    // U+2005 is the terminator used by WeChat for a native mention. Ordinary
    // spaces in the nickname must survive, including between Latin words.
    let (name, _) = text[start + marker.len()..].split_once('\u{2005}')?;
    if name.is_empty()
        || name.trim() != name
        || name.chars().count() > 64
        || name.chars().any(|c| {
            c.is_control()
                || matches!(c,
            '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' |
            '\u{2060}'..='\u{2069}' | '\u{feff}' | '\u{fffc}')
        })
    {
        return None;
    }
    let compact = name
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .to_ascii_lowercase();
    if compact.starts_with("所有人")
        || compact.starts_with("全体")
        || matches!(compact.as_str(), "all" | "allmembers" | "everyone")
    {
        return None;
    }
    Some(name)
}

// Qt appends a second line for an inline quotation. Only the top line
// belongs to this speaker. Never use an @ in the quoted text for routing.
fn quoted(raw: &str) -> Option<(&str, &str)> {
    quotation(raw).map(|(body, target, _)| (body, target))
}
fn quotation(raw: &str) -> Option<(&str, &str, &str)> {
    let (first, quoted) = raw.split_once('\n')?;
    let body = first.strip_suffix('\r').unwrap_or(first);
    if body.trim().is_empty() || !single_line(body) || !single_line(quoted) {
        return None;
    }
    let (target, snippet) = quote_payload(quoted)?;
    Some((body, target, snippet))
}

fn quote_payload(quoted: &str) -> Option<(&str, &str)> {
    let quote = quoted.strip_prefix("引用 ")?;
    let (target, snippet) = [" 的消息 : ", " 的消息 ： "]
        .iter()
        .filter_map(|sep| quote.split_once(sep))
        .min_by_key(|(target, _)| target.len())?;
    if snippet.trim().is_empty()
        || !single_line(target)
        || target.trim() != target
        || target.chars().any(char::is_control)
        || target.chars().count() > 128
        || !valid_sender(target)
        || target.contains(['@', '＠'])
    {
        return None;
    }
    Some((target, snippet))
}

/// The private scheduler needs exact text to distinguish two otherwise
/// identical quoted turns. Keep the public live/open payload free of it.
pub(crate) fn redact_quote_text(frame: &mut Value) {
    if let Some(rows) = frame.get_mut("messages").and_then(Value::as_array_mut) {
        for row in rows.iter_mut().filter_map(Value::as_object_mut) {
            row.remove("quote_text");
        }
    }
    if let Some(sessions) = frame.get_mut("sessions").and_then(Value::as_array_mut) {
        for session in sessions {
            if let Some(preview) = session.get_mut("preview") {
                if let Some((body, _, _)) = preview.as_str().and_then(quotation) {
                    *preview = Value::from(body);
                }
            }
        }
    }
    if let Some(rooms) = frame.get_mut("detached").and_then(Value::as_array_mut) {
        for room in rooms {
            redact_quote_text(room);
        }
    }
}
fn valid_sender(name: &str) -> bool {
    !name.is_empty() && !name.contains([':', '：']) && !name.starts_with('[')
}

// A sidebar hint may justify one inspection, never a reply. Always compare it
// with the independently projected sender and transcript after selecting a row.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Hint {
    pub sender: String,
    pub body: String,
}

pub(super) fn preview_fields(raw: &str) -> Option<(&str, &str, bool, bool)> {
    let paired = MENTION_BADGES.find(raw);
    let badge = paired.or_else(|| PREVIEW_BADGE.find(raw));
    let line = badge.map_or(raw, |m| &raw[m.end()..]);
    let line = quoted(line).map_or(line, |q| q.0);
    let (sender, body) = line.split_once([':', '：'])?;
    let sender = sender.trim();
    let body = body.trim_start_matches([' ', '\t', '　']);
    if !single_line(line)
        || !valid_sender(sender)
        || sender.chars().count() > 128
        || sender.chars().any(char::is_control)
        || body.trim().is_empty()
        || body.chars().count() > 2000
    {
        return None;
    }
    Some((sender, body, badge.is_some(), paired.is_some()))
}

pub(crate) fn image_hint(raw: &str) -> Option<&str> {
    let (sender, body, _, _) = preview_fields(raw)?;
    matches!(body.trim_end(), "[图片]" | "[Image]").then_some(sender)
}

pub(crate) fn session_hint(raw: &str, self_name: &str) -> Option<(Hint, bool, bool)> {
    let (sender, body, badge, paired) = preview_fields(raw)?;
    if matches!(
        body.trim_end(),
        "[图片]"
            | "[Image]"
            | "[视频]"
            | "[Video]"
            | "[语音]"
            | "[Voice]"
            | "[动画表情]"
            | "[表情]"
            | "[Sticker]"
            | "[文件]"
            | "[File]"
    ) {
        return None;
    }
    let priority = native_mention_name(body).is_some_and(|name| {
        if self_name.is_empty() {
            paired && UNREAD.captures(raw).is_some_and(|m| &m[1] == "1")
        } else {
            name == self_name
        }
    });
    Some((
        Hint {
            sender: sender.to_owned(),
            body: body.to_owned(),
        },
        badge,
        priority,
    ))
}

fn sessions(window: &Window, root: Rect, list: &Value) -> Vec<Session> {
    let mut rows = Vec::new();
    let mut counts = HashMap::new();
    for item in children(list).filter(|i| role(i) == "list item") {
        // A mention-only preview can end in U+2005 when Qt omits its clock.
        // Trimming the whole row would remove the native terminator.
        let mut lines = item["name"].as_str().unwrap_or_default().lines();
        let Some(primary) = lines.next().map(str::trim).filter(|s| !s.is_empty()) else {
            continue;
        };
        *counts.entry(primary).or_insert(0usize) += 1;
        if !visible(item) {
            continue;
        }
        let Some(point) = window.point(root, item, Some(list)) else {
            continue;
        };
        let mut rest: Vec<_> = lines.collect();
        // Qt puts the muted-channel badge AFTER the timestamp. It is not
        // part of the chat text. Require a clock so a literal stays intact.
        if rest.len() >= 3
            && matches!(
                rest.last().map(|s| s.trim()),
                Some("消息免打扰" | "Mute Notifications" | "Muted")
            )
            && CLOCK.is_match(rest[rest.len() - 2].trim())
        {
            rest.pop();
        }
        let time = if rest.len() > 1 && rest.last().is_some_and(|s| CLOCK.is_match(s.trim())) {
            rest.pop().unwrap_or_default().trim().to_owned()
        } else {
            String::new()
        };
        let preview = rest.join("\n");
        let unread = UNREAD
            .captures(&preview)
            .and_then(|c| c[1].parse().ok())
            .unwrap_or_default();
        rows.push(Session {
            name: primary.to_owned(),
            selected: item["states"]["selected"] == true,
            preview,
            time,
            unread,
            duplicate: false,
            point: (item["states"]["enabled"] == true).then_some(point),
        });
    }
    for row in &mut rows {
        row.duplicate = counts[row.name.as_str()] > 1;
    }
    rows
}

fn messages(
    window: &Window,
    root: Rect,
    list: &Value,
    session: &Session,
    group: bool,
) -> Vec<Message> {
    let mut rows = Vec::new();
    let mut time = String::new();
    let mut at_bottom = false;
    let items = list["children"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let paired = MENTION_BADGES.find(&session.preview);
    let preview = paired
        .or_else(|| PREVIEW_BADGE.find(&session.preview))
        .map_or(session.preview.as_str(), |m| &session.preview[m.end()..]);
    // The sidebar describes only the actual last row. A hidden/offscreen
    // successor must also disqualify an earlier quoted image.
    let tail = items.iter().rposition(|i| role(i) == "list item");
    for (row, item) in items
        .iter()
        .enumerate()
        .filter(|(_, i)| role(i) == "list item")
    {
        at_bottom = false;
        if !visible(item) || window.point(root, item, Some(list)).is_none() {
            continue;
        }
        let Some(text) = item["name"].as_str().filter(|s| !s.is_empty()) else {
            continue;
        };
        // Only short divider rows set the timestamp. A chat message whose
        // entire body happens to be a clock reading is still a message.
        if item["bounds"]["h"].as_i64().is_some_and(|h| h <= 50) && CLOCK.is_match(text.trim()) {
            time = text.trim().into();
            continue;
        }
        let short = item["bounds"]["h"].as_i64().is_some_and(|h| h <= 50);
        let raw = text;
        let share = group.then(|| shares::Share::from_item(item)).flatten();
        let (text, quoted_target, quote_text) = quotation(raw)
            .map_or((text, None, None), |(body, target, snippet)| {
                (body, Some(target.to_owned()), Some(snippet.to_owned()))
            });
        // A native photo may itself quote an earlier text. The author is
        // the sidebar's sender, never the person in the quoted excerpt.
        let quoted_photo = group
            && Some(row) == tail
            && text == "图片"
            && quoted_target.is_some()
            && single_line(preview)
            && preview_fields(&session.preview).is_some_and(|(_, body, _, _)| {
                body.trim_end_matches([' ', '\t', '　']) == "[图片]"
            });
        let photo_row = if matches!(text, "图片" | "Image" | "[图片]" | "[Image]")
            && (quoted_target.is_none() || quoted_photo)
        {
            Rect::parse(&item["bounds"])
                .filter(|b| b.h >= 72 && b.w >= 180)
                .map(|b| {
                    let neighbor = |index: usize| {
                        items
                            .get(index)
                            .filter(|n| role(n) == "list item" && visible(n))
                            .and_then(|n| n["name"].as_str())
                            .map(|s| crate::store::hash(&s.replace("\r\n", "\n")))
                    };
                    let mut proof = json!({"rect":[b.x,b.y,b.w,b.h],"name":crate::store::hash(raw),
                    "previous":row.checked_sub(1).and_then(neighbor),"next":neighbor(row+1)});
                    if quoted_photo {
                        proof["quoted"] = json!(true);
                    }
                    proof
                })
        } else {
            None
        };
        // Qt 4.x names a native image row "图片" but renders "[图片] "
        // in the matching sidebar preview. A literal short text remains text.
        let quoted_image_sha = photo_row
            .as_ref()
            .filter(|_| quoted_photo)
            .and_then(|v| v["name"].as_str())
            .map(str::to_owned);
        let text = match text {
            "图片" if quoted_image_sha.is_some() => "[图片]",
            "图片" | "Image"
                if item["bounds"]["h"].as_i64().is_some_and(|h| h >= 72)
                    && quoted_target.is_none()
                    && session.preview.trim_end().ends_with(if text == "图片" {
                        "[图片]"
                    } else {
                        "[Image]"
                    }) =>
            {
                if text == "图片" {
                    "[图片]"
                } else {
                    "[Image]"
                }
            }
            _ => text,
        };
        let kind = match text {
            s if short && s.ends_with("撤回了一条消息") => "system",
            "[图片]" | "[Image]" if quoted_target.is_some() && quoted_image_sha.is_none() => {
                "text"
            }
            "[图片]" | "[Image]" => "image",
            "[视频]" | "[Video]" => "video",
            "[语音]" | "[Voice]" => "voice",
            "[动画表情]" | "[表情]" | "[Sticker]" => "sticker",
            _ => "text",
        };
        at_bottom = true;
        rows.push(Message {
            text: share
                .as_ref()
                .map_or(text, shares::Share::line)
                .replace("\r\n", "\n"),
            share,
            image_candidate: photo_row.as_ref().map(|_| true),
            quoted_image_sha,
            photo_row,
            quoted_target,
            quote_text,
            sender: String::new(),
            self_mention: String::new(),
            kind,
            own: None,
            time: time.clone(),
        });
    }
    if let Some((last, history)) = rows.split_last_mut() {
        let preview = match quoted(preview) {
            Some((first, target)) if last.quoted_target.as_deref() == Some(target) => first,
            _ => preview,
        };
        let preview = if last.kind == "image" {
            preview.trim_end_matches([' ', '\t', '　'])
        } else {
            preview
        };
        if let Some(card) = &mut last.share {
            if let Some((sender, body, _, _)) =
                preview_fields(&session.preview).filter(|_| at_bottom && single_line(preview))
            {
                if card.bind_preview(body) {
                    last.sender = sender.into();
                    if !session.time.is_empty() {
                        last.time.clone_from(&session.time);
                    }
                }
            }
        } else if last.kind != "system" && single_line(&last.text) && single_line(preview) {
            let prefix = preview.strip_suffix(&last.text).unwrap_or("").trim_end();
            if let Some(sender) = prefix.strip_suffix([':', '：']).map(str::trim) {
                if at_bottom && valid_sender(sender) {
                    last.sender = sender.to_owned();
                    if group
                        && paired.is_some()
                        && session.unread == 1
                        && !matches!(sender, "我" | "自己" | "Me" | "You")
                        && !history.iter().any(|row| row.text == last.text)
                    {
                        last.self_mention = native_mention_name(&last.text)
                            .unwrap_or_default()
                            .to_owned();
                    }
                }
            }
            if (preview == last.text || !last.sender.is_empty()) && !session.time.is_empty() {
                last.time.clone_from(&session.time);
            }
        }
    }
    rows
}

pub(super) struct Frame {
    pub window: Window,
    pointer: Window,
    native: Option<Value>,
    pub(super) blocked_tree: Option<&'static str>,
    logged_in: bool,
    signed_out: bool,
    pub(super) login_state: &'static str,
    vacant: bool,
    panel_open: bool,
    pub(super) return_tab: Option<[i64; 2]>,
    searching: bool,
    active: String,
    members: Option<u32>,
    sessions: Vec<Session>,
    messages: Vec<Message>,
    // Private to the desktop driver. Do not expose off-screen chat history.
    transcript_end: Option<String>,
    quote_visible: bool,
    quote_label: Option<String>,
    quote_remove: Option<[i64; 2]>,
    editor_text: Option<String>,
    editor_focused: bool,
    editor_point: Option<[i64; 2]>,
    send_enabled: Option<bool>,
    verified: bool,
}

impl Frame {
    pub(super) fn photo_row(&self, index: usize) -> Option<&Value> {
        self.messages.get(index)?.photo_row.as_ref()
    }

    pub fn parse(window: Window, payload: &Value) -> Result<Self, String> {
        Self::project(window, payload, None)
    }
    pub(super) fn project(
        window: Window,
        payload: &Value,
        row: Option<&Session>,
    ) -> Result<Self, String> {
        Self::project_on(window, payload, row, None)
    }

    pub(super) fn project_on(
        mut window: Window,
        payload: &Value,
        row: Option<&Session>,
        native: Option<Value>,
    ) -> Result<Self, String> {
        let tree = &payload["tree"];
        if payload["id"] != window.id || Rect::parse(&payload["rect"]) != Some(window.rect) {
            return Err("微信控件树不属于当前窗口或窗口已经移动".into());
        }
        let root = Rect::parse(&tree["bounds"]).ok_or("微信控件树缺少有效边界")?;
        let pointer = if let Some(proof) = &native {
            window.pointer_for(root, proof)?
        } else {
            window.clone()
        };
        let mut parts = Controls::default();
        parts.visit(tree);
        // Pelorus can pair the main window's ID and rect with an AT-SPI
        // frame for a different top-level window of the same name. Keep the
        // old cursor while blocked, but never trust its login or session rows.
        let detached = window.room.is_some();
        let blocked_tree = if !detached
            && parts.sessions.is_empty()
            && parts
                .labels
                .iter()
                .any(|s| s.starts_with("已保存") && s.contains("个文件") && s.ends_with("未能保存"))
        {
            Some("微信保存失败提示遮挡主窗口，暂停收件，保留各群读取位置")
        } else if window.logical_scale(root).is_none() {
            if detached {
                return Err("群窗控件树与窗口尺寸不符，暂停读取".into());
            }
            Some("主窗口控件树与窗口尺寸不符，暂停收件，保留各群读取位置")
        } else {
            None
        };
        if blocked_tree.is_some() {
            window.popup = true;
            parts = Controls::default();
        }
        let compact = window.rect.w <= 420 && window.rect.h <= 520;
        parts.login |= compact && parts.qr_required;
        let logged_in = !parts.login && !compact && (parts.sessions.len() == 1 || detached);
        let sessions = if let Some(title) = window.room.as_deref() {
            let mut row = row
                .filter(|r| r.name == title && !r.duplicate)
                .cloned()
                .ok_or("独立群窗缺少唯一会话证据")?;
            if !logged_in
                || !parts.sessions.is_empty()
                || name(tree) != title
                || role(tree) != "frame"
                || payload["title"] != title
                || !matches!(parts.groups.as_slice(),[(t,_)] if *t==title)
            {
                return Err("独立窗口的群标题或控件不符".into());
            }
            row.selected = true;
            row.point = None;
            vec![row]
        } else if logged_in {
            sessions(&window, root, parts.sessions[0])
        } else {
            Vec::new()
        };
        let mut selection = sessions.iter().filter(|s| s.selected);
        let selected = selection.next().filter(|_| selection.next().is_none());
        let active = selected.map(|s| s.name.clone()).unwrap_or_default();
        let members = match parts.groups.as_slice() {
            [(title, count)] if *title == active => Some(*count),
            _ => None,
        };
        let title_matches = members.is_some()
            || (parts.groups.is_empty() && parts.labels.contains(&active.as_str()));
        let editor = match parts.editors.as_slice() {
            [editor]
                if (name(editor) == active
                    || detached && matches!(name(editor), "输入" | "Input" | "Message"))
                    && !active.is_empty() =>
            {
                Some(*editor)
            }
            _ => None,
        };
        let verified = title_matches && editor.is_some() && selected.is_some_and(|s| !s.duplicate);
        let messages = match (selected, parts.transcripts.as_slice()) {
            (Some(row), [list]) if verified => {
                messages(&window, root, list, row, members.is_some())
            }
            _ => Vec::new(),
        };
        // Pasting an image grows Qt's editor and clips visible history. The
        // named control rows still exist without geometry, so use them only
        // to confirm that an existing tail has not changed during the paste.
        let transcript_end = match parts.transcripts.as_slice() {
            [list] if verified => list["children"].as_array().and_then(|rows| {
                let names = rows
                    .iter()
                    .rev()
                    .take(6)
                    .map(|r| {
                        (role(r) == "list item")
                            .then(|| r["name"].as_str().filter(|s| !s.is_empty()))
                            .flatten()
                    })
                    .collect::<Option<Vec<_>>>()?;
                (names.len() >= 3).then(|| crate::store::hash(&json!(names).to_string()))
            }),
            _ => None,
        };
        let send_enabled = match parts.send.as_slice() {
            [send] => send["states"]["enabled"].as_bool(),
            _ => None,
        };
        let editor_text = editor.and_then(|node| match &node["text"] {
            Value::String(text) => Some(text.replace("\r\n", "\n")),
            Value::Null if send_enabled == Some(false) => Some(String::new()),
            _ => None,
        });
        let editor_point = editor.and_then(|node| pointer.point(root, node, None));
        let editor_focused = editor.is_some_and(|n| n["states"]["focused"] == true);
        let vacant = parts.editors.is_empty()
            && parts.send.is_empty()
            && parts.transcripts.is_empty()
            && parts.groups.is_empty()
            && parts.roster.is_empty();
        let return_tab =
            if !logged_in && vacant && !parts.login && !parts.searching && window.ready().is_ok() {
                navigation(tree).and_then(|n| window.point(root, n, None))
            } else {
                None
            };
        // A login-shaped control inside a conversation or a contact's QR
        // card is not evidence that WeChat logged out. Mixed trees are unknown.
        let signed_out = parts.login && vacant && parts.sessions.is_empty() && !parts.searching;
        let login_state = if logged_in {
            "online"
        } else if !signed_out {
            "unknown"
        } else if parts.qr_required {
            "qr_required"
        } else if parts.waiting_mobile {
            "waiting_mobile_confirm"
        } else if matches!(parts.login_buttons.as_slice(), [button]
            if button["states"]["enabled"] == true && window.point(root, button, None).is_some())
        {
            "login_button"
        } else {
            "offline"
        };
        Ok(Self {
            blocked_tree,
            signed_out,
            login_state,
            vacant,
            return_tab,
            panel_open: !parts.roster.is_empty(),
            quote_visible: !parts.quote.is_empty() || !parts.remove_quote.is_empty(),
            quote_label: match (parts.quote.as_slice(), parts.remove_quote.as_slice()) {
                ([q], [_]) => q["name"].as_str().map(str::to_owned),
                _ => None,
            },
            quote_remove: match parts.remove_quote.as_slice() {
                [n] if n["states"]["enabled"] == true => pointer.point(root, n, None),
                _ => None,
            },
            pointer,
            native,
            window,
            logged_in,
            searching: parts.searching,
            active,
            members,
            sessions,
            messages,
            transcript_end,
            editor_text,
            editor_focused,
            editor_point,
            send_enabled,
            verified: verified && parts.transcripts.len() == 1,
        })
    }

    pub(super) fn transcript_point(&self, payload: &Value) -> Option<[i64; 2]> {
        let t = &payload["tree"];
        let mut parts = Controls::default();
        parts.visit(t);
        let [list] = parts.transcripts.as_slice() else {
            return None;
        };
        self.window.point(Rect::parse(&t["bounds"])?, list, None)
    }
    pub(super) fn new_messages_at(&self, payload: &Value) -> Option<[i64; 2]> {
        fn pending(n: &Value) -> bool {
            if !visible(n)
                || matches!(
                    role(n),
                    "list" | "list item" | "text" | "document web" | "menu"
                )
            {
                return false;
            }
            if role(n) == "button"
                && name(n)
                    .strip_suffix("条新消息")
                    .and_then(|s| s.parse::<u32>().ok())
                    .is_some_and(|v| v > 0)
            {
                return true;
            }
            children(n).any(pending)
        }
        let t = &payload["tree"];
        let mut parts = Controls::default();
        parts.visit(t);
        let [list] = parts.transcripts.as_slice() else {
            return None;
        };
        if !pending(t) {
            return None;
        }
        self.window.point(Rect::parse(&t["bounds"])?, list, None)
    }
    pub(super) fn switchable(&self) -> bool {
        self.ready().is_ok() && ((self.verified && self.require_empty().is_ok()) || self.vacant)
    }
    pub fn summary(&self) -> Value {
        json!({
            "ok":true, "detached_verified":self.window.room.is_some()&&self.verified&&self.members.is_some()&&self.editor_text.is_some()&&self.send_enabled.is_some(), "panel_open":self.panel_open, "logged_in":self.logged_in,"signed_out":self.signed_out,"login_state":self.login_state,"switchable":self.switchable(), "focused":self.window.focused,
            "window_id":self.window.id, "popup":self.window.popup, "searching":self.searching,
            "active":self.active, "group":self.members.is_some(), "members":self.members,
            "verified":self.verified, "editable":self.require_group(&self.active).is_ok()
                && self.editor_text.is_some() && self.send_enabled.is_some(),
            "draft":self.quote_visible || self.editor_text.as_deref().is_some_and(|s| !s.is_empty()) || self.send_enabled == Some(true),
            "sessions":self.sessions, "messages":self.messages
        })
    }

    pub fn opened(&self, method: &str) -> Value {
        let mut value = self.summary();
        value["method"] = Value::from(method);
        value
    }

    pub fn session(&self, name: &str) -> Result<&Session, String> {
        let row = self
            .sessions
            .iter()
            .find(|s| s.name == name)
            .ok_or(super::NOT_VISIBLE)?;
        if row.duplicate {
            return Err("发现同名会话，请在微信中人工核对".into());
        }
        Ok(row)
    }

    pub fn ready(&self) -> Result<(), String> {
        self.window.ready()?;
        if !self.logged_in {
            return Err("微信尚未登录或会话列表不可用".into());
        }
        if self.searching {
            return Err("微信正在搜索，已保留现有内容".into());
        }
        Ok(())
    }

    pub fn matches(&self, target: &str) -> bool {
        self.verified && self.active == target
    }

    pub fn require_group(&self, target: &str) -> Result<(), String> {
        self.ready()?;
        if !self.matches(target) || self.members.is_none() {
            return Err("无法同时确认选中群聊、群标题和输入框，已停止操作".into());
        }
        Ok(())
    }

    pub fn editor_focused(&self) -> bool {
        self.editor_focused
    }

    pub fn editor_point(&self) -> Result<[i64; 2], String> {
        self.editor_point
            .ok_or_else(|| "无法确定微信输入框坐标".into())
    }

    pub fn require_empty(&self) -> Result<(), String> {
        if self.quote_visible
            || self.editor_text.as_deref() != Some("")
            || self.send_enabled != Some(false)
        {
            return Err("输入框已有草稿或无法确认其为空，已保留原内容".into());
        }
        Ok(())
    }

    pub fn require_draft(&self, text: &str) -> Result<(), String> {
        if self.quote_visible {
            return Err("已有微信引用，已保留草稿".into());
        }
        self.check_body(text)
    }
    pub(super) fn check_body(&self, text: &str) -> Result<(), String> {
        if !self.editor_focused
            || self.editor_text.as_deref() != Some(text)
            || self.send_enabled != Some(true)
        {
            return Err("输入框焦点或草稿内容不符，未提交消息".into());
        }
        Ok(())
    }

    pub(super) fn image_reflow(&self, before: &Self) -> bool {
        let Ok(a) = self.session(&self.active) else {
            return false;
        };
        let Ok(b) = before.session(&before.active) else {
            return false;
        };
        self.window.id == before.window.id
            && self.active == before.active
            && self.members == before.members
            && self.transcript_end.is_some()
            && self.transcript_end == before.transcript_end
            && a.selected
            && b.selected
            && a.preview == b.preview
            && a.time == b.time
            && a.unread == b.unread
            && !self.messages.is_empty()
            && self.messages.len() < before.messages.len()
            && self
                .messages
                .iter()
                .rev()
                .zip(before.messages.iter().rev())
                .all(|(a, b)| {
                    a.sender == b.sender
                        && a.text == b.text
                        && a.kind == b.kind
                        && a.quoted_target == b.quoted_target
                        && a.quote_text == b.quote_text
                })
    }

    // Native mentions use the same text verification as plain messages.
    // Pasted media has no comparable draft body and remains tail-only.
    pub fn has_new_echo(&self, before: &Self, body: &str) -> bool {
        if !matches!(
            body,
            "[图片]" | "[Image]" | "[动画表情]" | "[表情]" | "[Sticker]"
        ) {
            return matches!(self.text_echo(before, body, None), Echo::Confirmed { .. });
        }
        let Some((tail, previous)) = self.messages.split_last() else {
            return false;
        };
        if tail.text != body
            || self.window != before.window
            || self.active != before.active
            || self.members != before.members
            || !matches!(tail.sender.as_str(), "" | "我" | "自己" | "Me" | "You")
        {
            return false;
        }
        // A matching message that was already visible does not prove anything.
        // Require either a new occurrence or a changed tail with overlap.
        let count = |list: &[Message]| list.iter().filter(|m| m.text == body).count();
        count(&self.messages) > count(&before.messages)
            || before.messages.last().is_some_and(|old| {
                old.text != body && previous.last().is_some_and(|prior| prior.text == old.text)
            })
    }
}

#[path = "echo.rs"]
mod echo;
pub(super) use echo::Echo;
