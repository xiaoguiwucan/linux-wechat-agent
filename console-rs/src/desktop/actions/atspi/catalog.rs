//! The native "existing group" chooser is a separate Qt utility. In this
//! build of Qt each section header is an unnamed check box. Only the first
//! section can contain existing rooms. Never read past the contacts divider.
use super::*;
use serde_json::json;

pub(in crate::desktop::actions) fn catalog(raw: &str) -> R<Value> {
    let q: Value = serde_json::from_str(raw).map_err(|_| "request")?;
    let pid = q["pid"]
        .as_u64()
        .and_then(|v| u32::try_from(v).ok())
        .filter(|p| *p > 0)
        .ok_or("request")?;
    if q["kind"] != "catalog" || raw.len() > 1024 {
        return Err("request");
    }
    if std::env::var("DISPLAY").unwrap_or_default().is_empty() {
        let out = std::process::Command::new(std::env::current_exe().map_err(|_| ACCESS)?)
            .args(["desktop-popup", raw])
            .env("DISPLAY", display()?)
            .output()
            .map_err(|_| ACCESS)?;
        return serde_json::from_slice(&out.stdout).map_err(|_| ACCESS);
    }
    let r = Reader::new()?;
    let mut found = None;
    for x in r.children(r.application(pid)?)? {
        if r.showing(x, false)?
            && r.label(x, true)? == "filler"
            && r.label(x, false)? == "微信发起群聊"
            && found.replace(x).is_some()
        {
            return Err("ambiguous");
        }
    }
    let window = found.ok_or("popup")?;
    let root = r.rect(window)?;
    let mut todo = vec![window];
    let mut seen = 0;
    let mut list = None;
    let mut empty = false;
    let mut disabled = false;
    while let Some(node) = todo.pop() {
        seen += 1;
        if seen > 128 {
            return Err("layout");
        }
        if !r.showing(node, false)? {
            continue;
        }
        match r.label(node, true)?.as_str() {
            "filler" => todo.extend(r.children(node)?),
            "list" if r.label(node, false)? == "请勾选需要添加的联系人" => {
                if list.replace(node).is_some() {
                    return Err("ambiguous");
                }
            }
            "label" if r.label(node, false)? == "已选择0个联系人" => empty = true,
            "button" if r.label(node, false)? == "完成" => disabled = !r.showing(node, true)?,
            _ => (),
        }
    }
    let list = list.ok_or("layout")?;
    let view = r.rect(list)?;
    if !view.inside(root) || !empty || !disabled || view.x != root.x || view.w >= root.w / 2 + 16 {
        return Err("layout");
    }
    let mut rows = Vec::new();
    for node in r.children(list)? {
        if r.label(node, true)? != "check box" {
            return Err("layout");
        }
        let rect = r.rect(node)?;
        let label = r.label(node, false)?;
        let end = !rows.is_empty() && label.is_empty() && rect.h == 35;
        rows.push((label, rect, r.showing(node, true)?));
        if end {
            break;
        }
    }
    if r.rect(window)? != root || r.rect(list)? != view {
        return Err("stale");
    }
    page(root, view, &rows)
}

// The header, row and divider heights are Qt logical pixels. Fail closed on
// a different section layout. Off-screen room names may be read, not clicked.
fn page(root: Rect, view: Rect, rows: &[(String, Rect, bool)]) -> R<Value> {
    let mut rooms = vec![];
    let mut header = None;
    let mut end = false;
    let mut prev = None;
    for (i, (label, b, enabled)) in rows.iter().enumerate() {
        if b.x != view.x || b.w != view.w || prev.is_some_and(|y| y != b.y) {
            return Err("layout");
        }
        prev = b.y.checked_add(b.h);
        if label.is_empty() && b.h == 35 {
            end = true;
            break;
        }
        let point = (*enabled && b.inside(view)).then(|| b.center());
        if i == 0 && label.is_empty() && b.h == 55 {
            header = point;
        } else if b.h == 50
            && !label.is_empty()
            && label.chars().count() <= 128
            && !label.chars().any(char::is_control)
        {
            rooms.push(json!({"name":label,"point":point}));
        } else {
            return Err("layout");
        }
    }
    if rows.is_empty() {
        return Err("layout");
    }
    Ok(
        json!({"ok":true,"root":[root.x,root.y,root.w,root.h],"header":header,"scroll":view.center(),"end":end,"rooms":rooms}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    fn rect(y: i32, h: i32) -> Rect {
        Rect { x: 0, y, w: 322, h }
    }
    #[test]
    fn divider_stops_before_contacts_and_never_clicks_clipped_names() {
        let rows = [
            ("".into(), rect(56, 55), true),
            ("一群".into(), rect(111, 50), true),
            ("二群".into(), rect(161, 50), true),
            ("".into(), rect(211, 35), true),
            ("联系人".into(), rect(246, 50), true),
        ];
        let v = page(rect(0, 562), rect(56, 128), &rows).unwrap();
        assert_eq!(v["rooms"].as_array().unwrap().len(), 2);
        assert!(v["rooms"][1]["point"].is_null());
        assert_eq!(v["end"], true);
        assert!(page(
            rect(0, 562),
            rect(56, 500),
            &[("".into(), rect(56, 40), true)]
        )
        .is_err());
    }
}
