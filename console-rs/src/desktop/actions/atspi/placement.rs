//! Resolve a scaled detached window using the active X11 client. This helper
//! only reads properties. The title and PID are compared as data, never
//! supplied as command arguments. It cannot select, move or type into a window.
use super::{reenter, Rect, R};
use serde_json::{json, Value};

fn parse(raw: &str) -> Option<Value> {
    let mut lines = raw.lines();
    let pid = lines.next()?.parse::<u32>().ok()?;
    let mut field = |prefix: &str| lines.next()?.strip_prefix(prefix)?.parse::<i32>().ok();
    let id = field("WINDOW=")?;
    let rect = Rect {
        x: field("X=")?,
        y: field("Y=")?,
        w: field("WIDTH=")?,
        h: field("HEIGHT=")?,
    };
    if field("SCREEN=")? < 0 || !rect.valid() || pid == 0 || id <= 0 {
        return None;
    }
    let title = lines.next()?;
    if title.is_empty()
        || title.chars().any(char::is_control)
        || lines.next()?.parse::<i32>().ok()? != id
        || lines.next().is_some()
    {
        return None;
    }
    Some(json!({"pid":pid,"title":title,"xid":id,"rect":rect.bounds()}))
}

pub(super) fn active() -> R<Value> {
    let result = std::process::Command::new("/usr/bin/xdotool")
        .args([
            "getactivewindow",
            "getwindowpid",
            "getwindowgeometry",
            "--shell",
            "getwindowname",
            "getactivewindow",
        ])
        .output()
        .map_err(|_| "geometry")?;
    if !result.status.success() {
        return Err("geometry");
    }
    parse(std::str::from_utf8(&result.stdout).map_err(|_| "geometry")?).ok_or("geometry")
}

pub(in crate::desktop::actions) fn lookup(raw: &str) -> R<Value> {
    let q: Value = serde_json::from_str(raw).map_err(|_| "request")?;
    if q["kind"] != "placement"
        || !q["pid"]
            .as_u64()
            .is_some_and(|p| p > 0 && p <= u32::MAX as u64)
        || !q["title"].as_str().is_some_and(|s| {
            !s.trim().is_empty() && s.chars().count() <= 128 && !s.chars().any(char::is_control)
        })
    {
        return Err("request");
    }
    if std::env::var("DISPLAY").unwrap_or_default().is_empty() {
        return reenter(raw);
    }
    let proof = active()?;
    if proof["title"] != q["title"] || proof["pid"] != q["pid"] {
        return Err("stale");
    }
    Ok(json!({"ok":true,"native":proof}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_client_is_one_complete_stable_focused_window() {
        let good = "77\nWINDOW=45\nX=906\nY=250\nWIDTH=1360\nHEIGHT=461\nSCREEN=0\n测试群\n45\n";
        assert_eq!(
            parse(good).unwrap(),
            json!({"title":"测试群","pid":77,"xid":45,"rect":[906,250,1360,461]})
        );
        for bad in [
            good.replace("\n45\n", "\n46\n"),
            good.replace("=1360", "=0"),
            good.replace("测试群", "测试\n群"),
            good.replace("X=906", "Y=906"),
            format!("{good}extra\n"),
        ] {
            assert!(parse(&bad).is_none());
        }
    }
}
