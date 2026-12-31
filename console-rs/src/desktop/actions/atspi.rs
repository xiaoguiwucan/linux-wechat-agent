//! Read-only fallback for a Qt popup when Pelorus exposes its parent tree.
//! This module runs only in a single-purpose CLI process in the GUI container.
//! Dynamically load the installed desktop library so the server image has no
//! extra system dependency. Only fixed introspection symbols are resolved.
pub(super) mod catalog;
pub(super) mod placement;
use super::{member_name, single_name, Candidate, Frame, Kind, Query};
use serde_json::{json, Value};
use std::{
    ffi::{c_char, c_int, c_uint, c_void, CStr},
    ptr::null_mut,
};

type R<T> = Result<T, &'static str>;
type Object = *mut c_void;
type Error = *mut *mut c_void;
const ACCESS: &str = "accessibility";

#[link(name = "dl")]
unsafe extern "C" {
    fn dlopen(name: *const c_char, flags: c_int) -> Object;
    fn dlsym(handle: Object, name: *const c_char) -> Object;
}
#[derive(PartialEq, Eq, Clone, Copy)]
#[repr(C)]
struct Rect {
    x: c_int,
    y: c_int,
    w: c_int,
    h: c_int,
}

impl Rect {
    fn bounds(self) -> [i32; 4] {
        [self.x, self.y, self.w, self.h]
    }
    fn valid(self) -> bool {
        self.w > 0 && self.h > 0 && self.w < 65536 && self.h < 65536
    }
    fn inside(self, parent: Self) -> bool {
        self.valid()
            && parent.valid()
            && self.x >= parent.x
            && self.y >= parent.y
            && i64::from(self.x) + i64::from(self.w) <= i64::from(parent.x) + i64::from(parent.w)
            && i64::from(self.y) + i64::from(self.h) <= i64::from(parent.y) + i64::from(parent.h)
    }
    fn center(self) -> [i64; 2] {
        [
            i64::from(self.x) + i64::from(self.w) / 2,
            i64::from(self.y) + i64::from(self.h) / 2,
        ]
    }
}

#[derive(PartialEq, Eq)]
struct QuoteMenu {
    popup: Rect,
    item: Rect,
    secondary: Rect,
}

// GEnumValue starts with the signed integer value, then name and nick.
// Query the runtime enum rather than assuming distribution-specific numbers.
#[repr(C)]
struct EnumValue {
    value: c_int,
    name: *const c_char,
    nick: *const c_char,
}

macro_rules! library {
    ($($name:ident($($arg:ty),*) -> $out:ty;)+) => {
        struct Library { $($name:unsafe extern "C" fn($($arg),*) -> $out,)+ }
        impl Library{
            fn load()->R<Self>{
                // SAFETY: Fixed soname and C signatures of libatspi.so.0 and
                // GObject. No symbol, signature or library path is user input.
                // The library remains loaded until this short-lived CLI exits.
                unsafe {
                    let handle=dlopen(c"libatspi.so.0".as_ptr(),2);
                    if handle.is_null(){return Err(ACCESS);}
                    Ok(Self{$($name:{
                        let ptr=dlsym(handle,concat!(stringify!($name),"\0").as_ptr().cast());
                        if ptr.is_null(){return Err(ACCESS);}
                        std::mem::transmute::<Object,unsafe extern "C" fn($($arg),*) -> $out>(ptr)
                    },)+})
                }
            }
        }
    }
}

library! {
    atspi_init()->c_int;
    atspi_set_timeout(c_int,c_int)->();
    atspi_get_desktop(c_int)->Object;
    atspi_accessible_get_name(Object,Error)->*mut c_char;
    atspi_accessible_get_role_name(Object,Error)->*mut c_char;
    atspi_accessible_get_child_count(Object,Error)->c_int;
    atspi_accessible_get_child_at_index(Object,c_int,Error)->Object;
    atspi_accessible_get_process_id(Object,Error)->c_uint;
    atspi_accessible_get_component_iface(Object)->Object;
    atspi_component_get_extents(Object,c_int,Error)->*mut Rect;
    atspi_accessible_get_state_set(Object)->Object;
    atspi_state_set_contains(Object,c_int)->c_int;
    atspi_state_type_get_type()->usize;
    atspi_coord_type_get_type()->usize;
    g_type_class_ref(usize)->Object;
    g_enum_get_value_by_name(Object,*const c_char)->*const EnumValue;
    g_free(Object)->();
}

struct Reader {
    api: Library,
    showing: c_int,
    enabled: c_int,
    stale: c_int,
    defunct: c_int,
    screen: c_int,
}
fn object(ptr: Object) -> R<Object> {
    if ptr.is_null() {
        Err(ACCESS)
    } else {
        Ok(ptr)
    }
}

impl Reader {
    fn new() -> R<Self> {
        let api = Library::load()?;
        // SAFETY: Each enum pointer is used with the corresponding class and
        // remains owned by GLib. The CLI holds class refs until process exit.
        unsafe {
            (api.atspi_set_timeout)(500, 800);
            if (api.atspi_init)() != 0 {
                return Err(ACCESS);
            }
            let states = object((api.g_type_class_ref)((api.atspi_state_type_get_type)()))?;
            let coords = object((api.g_type_class_ref)((api.atspi_coord_type_get_type)()))?;
            let value = |kind: Object, name: &CStr| {
                let attr = (api.g_enum_get_value_by_name)(kind, name.as_ptr());
                attr.as_ref().map(|v| v.value).ok_or(ACCESS)
            };
            Ok(Self {
                showing: value(states, c"ATSPI_STATE_SHOWING")?,
                enabled: value(states, c"ATSPI_STATE_ENABLED")?,
                stale: value(states, c"ATSPI_STATE_STALE")?,
                defunct: value(states, c"ATSPI_STATE_DEFUNCT")?,
                screen: value(coords, c"ATSPI_COORD_TYPE_SCREEN")?,
                api,
            })
        }
    }

    fn children(&self, parent: Object) -> R<Vec<Object>> {
        // SAFETY: parent is obtained only from get_desktop or child_at_index,
        // both return referenced accessibles. Nodes remain alive until exit.
        unsafe {
            let n = (self.api.atspi_accessible_get_child_count)(parent, null_mut());
            if !(0..=1024).contains(&n) {
                return Err("layout");
            }
            (0..n)
                .map(|i| {
                    object((self.api.atspi_accessible_get_child_at_index)(
                        parent,
                        i,
                        null_mut(),
                    ))
                })
                .collect()
        }
    }
    fn label(&self, node: Object, role: bool) -> R<String> {
        let accessor = if role {
            self.api.atspi_accessible_get_role_name
        } else {
            self.api.atspi_accessible_get_name
        };
        // SAFETY: Both accessors return caller-owned, NUL-terminated UTF-8
        // or null. Copy to owned storage before releasing with GLib.
        unsafe {
            let p = accessor(node, null_mut());
            if p.is_null() {
                return Err(ACCESS);
            }
            let out = CStr::from_ptr(p)
                .to_str()
                .map(|s| s.trim().to_owned())
                .map_err(|_| ACCESS);
            (self.api.g_free)(p.cast());
            out
        }
    }
    fn rect(&self, node: Object) -> R<Rect> {
        // SAFETY: A valid component's extents are a caller-owned AtspiRect.
        unsafe {
            let component = object((self.api.atspi_accessible_get_component_iface)(node))?;
            let ptr = (self.api.atspi_component_get_extents)(component, self.screen, null_mut());
            let value = *ptr.as_ref().ok_or(ACCESS)?;
            (self.api.g_free)(ptr.cast());
            Ok(value)
        }
    }
    fn showing(&self, node: Object, require_enabled: bool) -> R<bool> {
        // SAFETY: This state set belongs to a referenced accessible; the
        // state numbers were resolved from the loaded library's enum.
        unsafe {
            let fields = object((self.api.atspi_accessible_get_state_set)(node))?;
            let has = |flag| (self.api.atspi_state_set_contains)(fields, flag) != 0;
            Ok(has(self.showing)
                && !has(self.defunct)
                && !has(self.stale)
                && (!require_enabled || has(self.enabled)))
        }
    }
    fn sole_visible_child(&self, parent: Object, role: &str) -> R<Object> {
        let mut child = None;
        for item in self.children(parent)? {
            if self.showing(item, false)?
                && (child.replace(item).is_some() || self.label(item, true)? != role)
            {
                return Err("layout");
            }
        }
        child.ok_or("stale")
    }
    fn application(&self, pid: u32) -> R<Object> {
        // SAFETY: An initialized AT-SPI session, index 0 is the local desktop.
        let desktop = unsafe { object((self.api.atspi_get_desktop)(0))? };
        let mut app = None;
        for node in self.children(desktop)? {
            // SAFETY: Referenced application node owned by this process.
            let id = unsafe { (self.api.atspi_accessible_get_process_id)(node, null_mut()) };
            if id == pid
                && matches!(
                    self.label(node, false)?.to_lowercase().as_str(),
                    "wechat" | "微信"
                )
                && app.replace(node).is_some()
            {
                return Err("application");
            }
        }
        app.ok_or("application")
    }

    // A detached chat and its popup are sibling AT-SPI surfaces. The item
    // has to belong to the popup, which can extend beyond the chat frame.
    fn quote_point(&self, pid: u32, rect: Rect, article: bool) -> R<QuoteMenu> {
        let mut frame = None;
        let mut menu = None;
        for n in self.children(self.application(pid)?)? {
            if !self.showing(n, false)? {
                continue;
            }
            match self.label(n, true)?.as_str() {
                "frame" if self.rect(n)? != rect => {}
                "frame" if frame.replace(n).is_none() => {}
                "popup menu" if menu.replace(n).is_none() => {}
                _ => return Err("ambiguous"),
            }
        }
        let f = frame.ok_or("stale")?;
        let m = menu.ok_or("popup")?;
        let r = self.rect(m)?;
        let mut quote = None;
        let mut secondary = None;
        for i in self.children(m)? {
            if !self.showing(i, true)? || self.label(i, true)? != "menu item" {
                continue;
            }
            match self.label(i, false)?.as_str() {
                // Article cards expose 收藏 but no 复制. This never permits
                // ordinary text or image lookups to use another menu row.
                "收藏" if article && secondary.replace(i).is_some() => return Err("ambiguous"),
                "复制" | "Copy" if !article && secondary.replace(i).is_some() => {
                    return Err("ambiguous")
                }
                "引用" | "Quote" if quote.replace(i).is_some() => return Err("ambiguous"),
                _ => {}
            }
        }
        let node = quote.ok_or("not_found")?;
        let other = secondary.ok_or("not_found")?;
        let secondary = self.rect(other)?;
        let item = self.rect(node)?;
        if !secondary.inside(r)
            || !item.inside(r)
            || !self.showing(node, true)?
            || !self.showing(other, true)?
            || !self.showing(m, false)?
            || !self.showing(f, false)?
            || self.rect(m)? != r
            || self.rect(f)? != rect
        {
            return Err("stale");
        }
        Ok(QuoteMenu {
            popup: r,
            item,
            secondary,
        })
    }
    fn group_point(&self, pid: u32, rect: Rect, kind: &str) -> R<[i64; 2]> {
        let mut frame = None;
        for node in self.children(self.application(pid)?)? {
            if self.label(node, true)? == "frame"
                && self.showing(node, false)?
                && self.rect(node)? == rect
                && frame.replace(node).is_some()
            {
                return Err("ambiguous");
            }
        }
        let frame = frame.ok_or("stale")?;
        let mut todo = vec![frame];
        let mut remaining = 1024usize;
        let mut found = None;
        while let Some(node) = todo.pop() {
            remaining = remaining.checked_sub(1).ok_or("layout")?;
            if !self.showing(node, false)? {
                continue;
            }
            match self.label(node, true)?.as_str() {
                "button" | "push button" | "toggle button" => {
                    if kind == "chat-info"
                        && matches!(self.label(node, false)?.as_str(), "聊天信息" | "Chat Info")
                        && self.showing(node, true)?
                        && found.replace(node).is_some()
                    {
                        return Err("ambiguous");
                    }
                }
                "list" | "list box" => {
                    if kind != "chat-info"
                        && matches!(
                            self.label(node, false)?.as_str(),
                            "聊天成员" | "Chat Members"
                        )
                        && found.replace(node).is_some()
                    {
                        return Err("ambiguous");
                    }
                }
                "list item" | "tree" | "table" | "log" | "document web" | "document text"
                | "text" | "label" | "menu" => (),
                _ => todo.extend(self.children(node)?),
            }
        }
        let node = found.ok_or("not_found")?;
        let bounds = self.rect(node)?;
        if !bounds.inside(rect) || !self.showing(node, true)? || self.rect(frame)? != rect {
            return Err("stale");
        }
        if kind != "roster-more" {
            return Ok(bounds.center());
        }
        let children = self.children(node)?;
        if children.len() != 16
            || !matches!(self.label(children[15], false)?.as_str(), "添加" | "Add")
        {
            return Err("layout");
        }
        let mut tiles = Vec::with_capacity(16);
        for row in children {
            if !self.showing(row, false)? || self.label(row, true)? != "list item" {
                return Err("layout");
            }
            tiles.push(self.rect(row)?);
        }
        if self.rect(node)? != bounds || self.rect(frame)? != rect {
            return Err("stale");
        }
        collapsed_grid(bounds, &tiles).ok_or("layout")
    }

    fn snapshot(&self, pid: u32, rect: Rect) -> R<Vec<Candidate>> {
        let mut popup = None;
        for node in self.children(self.application(pid)?)? {
            if self.label(node, true)? == "filler"
                && self.showing(node, false)?
                && self.rect(node)? == rect
                && popup.replace(node).is_some()
            {
                return Err("ambiguous");
            }
        }
        let popup = popup.ok_or("popup")?;
        let body = self.sole_visible_child(popup, "filler")?;
        let list = self.sole_visible_child(body, "list")?;
        let viewport = self.rect(list)?;
        if !viewport.inside(rect) {
            return Err("unavailable");
        }
        let mut rows = vec![];
        for node in self.children(list)? {
            if self.label(node, true)? != "list item" {
                return Err("layout");
            }
            let bounds = self.rect(node)?;
            rows.push(Candidate {
                label: self.label(node, false)?,
                height: i64::from(bounds.h),
                point: (bounds.inside(viewport) && self.showing(node, true)?)
                    .then(|| bounds.center()),
            });
        }
        if !self.showing(popup, false)? || self.rect(popup)? != rect {
            return Err("stale");
        }
        Ok(rows)
    }
}

// In this Qt layout the expand link is painted, without its own AT-SPI
// node. Accept only the verified four-by-four collapsed layout ending in
// an invite tile. The target lies BELOW every tile, inside the list.
fn collapsed_grid(list: Rect, tiles: &[Rect]) -> Option<[i64; 2]> {
    if tiles.len() != 16 || !list.valid() {
        return None;
    }
    let first = tiles[0];
    let dx = i64::from(tiles[1].x) - i64::from(first.x);
    if dx < i64::from(first.w)
        || first.h < 30
        || first.w < 20
        || i64::from(first.y) - i64::from(list.y) > i64::from(first.h)
    {
        return None;
    }
    for (i, tile) in tiles.iter().enumerate() {
        if !tile.inside(list)
            || tile.w != first.w
            || tile.h != first.h
            || i64::from(tile.x) != i64::from(first.x) + dx * (i % 4) as i64
            || i64::from(tile.y) != i64::from(first.y) + i64::from(first.h) * (i / 4) as i64
        {
            return None;
        }
    }
    let center = list.center()[0];
    let end = i64::from(tiles[15].y) + i64::from(first.h);
    let y = end + i64::from(first.h) / 3;
    if center < i64::from(tiles[1].x)
        || center > i64::from(tiles[3].x)
        || y >= i64::from(list.y) + i64::from(list.h)
    {
        return None;
    }
    Some([center, y])
}

fn display() -> R<String> {
    let mut candidates = std::fs::read_dir("/tmp/.X11-unix")
        .map_err(|_| ACCESS)?
        .filter_map(Result::ok)
        .filter_map(|v| {
            v.file_name()
                .to_str()?
                .strip_prefix('X')?
                .parse::<u32>()
                .ok()
        });
    let display = candidates.next().ok_or(ACCESS)?;
    if candidates.next().is_some() {
        return Err(ACCESS);
    }
    Ok(format!(":{display}"))
}

fn reenter(raw: &str) -> R<Value> {
    // Never change the environment of the running Tokio process. Re-enter
    // the same read-only CLI once and retain the complete popup evidence.
    let child = std::process::Command::new(std::env::current_exe().map_err(|_| ACCESS)?)
        .args(["desktop-popup", raw])
        .env("DISPLAY", display()?)
        .output()
        .map_err(|_| ACCESS)?;
    serde_json::from_slice(&child.stdout).map_err(|_| ACCESS)
}

pub(super) fn quote_lookup(raw: &str) -> R<Value> {
    if raw.len() > 8192 {
        return Err("request");
    }
    let q: Value = serde_json::from_str(raw).map_err(|_| "request")?;
    if q["kind"] != "quote" || q["name"] != "引用" {
        return Err("request");
    }
    let pid = q["pid"]
        .as_u64()
        .and_then(|v| u32::try_from(v).ok())
        .filter(|p| *p > 0)
        .ok_or("request")?;
    let [x, y, w, h] =
        serde_json::from_value::<[i32; 4]>(q["rect"].clone()).map_err(|_| "request")?;
    let [ax, ay] =
        serde_json::from_value::<[i32; 2]>(q["anchor"].clone()).map_err(|_| "request")?;
    let bounds = Rect { x, y, w, h };
    if !(Rect {
        x: ax,
        y: ay,
        w: 1,
        h: 1,
    })
    .inside(bounds)
    {
        return Err("request");
    }
    let out = if std::env::var("DISPLAY").unwrap_or_default().is_empty() {
        let result = reenter(raw)?;
        if result["ok"] == false {
            return Ok(result);
        }
        result
    } else {
        if let Some(native) = q.get("native") {
            if native["pid"] != pid || placement::active()? != *native {
                return Err("geometry");
            }
        }
        let reader = Reader::new()?;
        let article = q["article"] == true;
        let menu = reader.quote_point(pid, bounds, article)?;
        if reader.quote_point(pid, bounds, article)? != menu {
            return Err("stale");
        }
        let [cx, cy] = menu.item.center();
        let mut result = json!({"kind":"quote","ok":true,"count":1,"x":cx,"y":cy,
        "pid":pid,"rect":bounds.bounds(),"anchor":[ax,ay],"popup":menu.popup.bounds(),
        "item":menu.item.bounds()});
        if let Some(area) = q.get("workarea") {
            result["workarea"] = area.clone();
        }
        result[if article { "favorite" } else { "copy" }] = json!(menu.secondary.bounds());
        if let Some(native) = q.get("native") {
            if placement::active()? != *native {
                return Err("geometry");
            }
            result["native"] = native.clone();
        }
        result
    };
    Frame::verified_quote_popup(&q, &out).ok_or("stale")?;
    Ok(out)
}

pub(super) fn lookup(raw: &str) -> R<Option<[i64; 2]>> {
    if raw.len() > 8192 {
        return Err("request");
    }
    let q: Value = serde_json::from_str(raw).map_err(|_| "request")?;
    let name = q["name"].as_str().ok_or("request")?;
    let kind = match q["kind"].as_str() {
        Some("chat-info") if name == "聊天信息" => None,
        Some("roster-more" | "roster-scroll") if name == "聊天成员" => None,
        Some("search") if q["group"] == true => {
            single_name(name).map_err(|_| "request")?;
            Some(Kind::Search)
        }
        Some("mention") => {
            member_name(name).map_err(|_| "request")?;
            Some(Kind::Mention)
        }
        _ => return Err("request"),
    };
    let pid = q["pid"]
        .as_u64()
        .and_then(|p| u32::try_from(p).ok())
        .filter(|p| *p > 0)
        .ok_or("request")?;
    let [x, y, w, h] =
        serde_json::from_value::<[i32; 4]>(q["rect"].clone()).map_err(|_| "request")?;
    let bounds = Rect { x, y, w, h };
    if !bounds.valid() {
        return Err("request");
    }
    if std::env::var("DISPLAY").unwrap_or_default().is_empty() {
        let result = reenter(raw)?;
        if result["ok"] == false
            && matches!(
                result["code"].as_str(),
                Some("not_found" | "stale" | "popup")
            )
        {
            return Ok(None);
        }
        if result["ok"] != true || result["count"] != 1 {
            return Err(ACCESS);
        }
        return Ok(Some([
            result["x"].as_i64().ok_or(ACCESS)?,
            result["y"].as_i64().ok_or(ACCESS)?,
        ]));
    }
    let reader = Reader::new()?;
    let Some(kind) = kind else {
        return reader
            .group_point(pid, bounds, q["kind"].as_str().ok_or("request")?)
            .map(Some);
    };
    let first = reader.snapshot(pid, bounds)?;
    let point = Query { kind, name }
        .pick(&first, false, true)
        .map_err(|_| "ambiguous")?;
    if point.is_some() && first != reader.snapshot(pid, bounds)? {
        return Err("stale");
    }
    Ok(point)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn expansion_is_below_the_grid_and_only_on_a_verified_layout() {
        let list = Rect {
            x: 300,
            y: 120,
            w: 250,
            h: 460,
        };
        let mut cells = (0..16)
            .map(|i| Rect {
                x: 323 + 53 * (i % 4),
                y: 136 + 66 * (i / 4),
                w: 45,
                h: 66,
            })
            .collect::<Vec<_>>();
        assert_eq!(collapsed_grid(list, &cells), Some([425, 422]));
        assert_eq!(collapsed_grid(list, &cells[..15]), None);
        assert_eq!(collapsed_grid(Rect { h: 291, ..list }, &cells), None);
        cells[8].y += 5;
        assert_eq!(collapsed_grid(list, &cells), None);
    }
    #[test]
    fn boundaries_are_fully_inside_including_extreme_coordinates() {
        let source = Rect {
            x: i32::MAX - 2,
            y: 30,
            w: 260,
            h: 420,
        };
        let ok = Rect {
            x: i32::MAX - 1,
            y: 31,
            w: 200,
            h: 64,
        };
        let overflow = Rect { w: 261, ..ok };
        assert!(ok.inside(source));
        assert!(!overflow.inside(source));
        assert_eq!(ok.center(), [i64::from(i32::MAX) + 99, 63]);
    }
    #[test]
    fn malformed_request_cannot_open_a_session() {
        for s in [
            "",
            r#"{"name":"名称","kind":"mention","pid":0,"rect":[0,0,30,40]}"#,
            r#"{"kind":"search","name":"名称","pid":1,"group":false,"rect":[0,0,100,100]}"#,
            r#"{"name":"所有人","kind":"mention","pid":1,"rect":[0,0,100,100]}"#,
        ] {
            assert_eq!(lookup(s), Err("request"));
        }
    }
}
