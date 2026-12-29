//! Read the current group's own member pane. No search, typing, clipboard
//! or group switch. Revalidate the window and chat before each toggle.
use super::{json, sleep, validate_name, Desktop, Duration, Endpoint, Frame, Value, Window};

type R<T> = Result<T, String>;
pub(super) struct Pane {
    pub group: Option<R<Vec<String>>>,
    pub count: usize,
    pub query: Value,
    pub logical: Option<[i64; 2]>,
    pub root: [i64; 4],
    pub screen: [i64; 4],
}

fn map_header([x, y]: [i64; 2], [a, b, w, h]: [i64; 4], [ox, oy, sw, sh]: [i64; 4]) -> R<[i64; 2]> {
    // Qt may scale independently from the compositor. Use the verified
    // logical root of this frame, not the scaling of an earlier capture.
    let sx = sw as f64 / w as f64;
    let sy = sh as f64 / h as f64;
    if !(0.25..=8.).contains(&sx)
        || (sx - sy).abs() > 0.015
        || !(a + w / 2..a + w).contains(&x)
        || !(b..b + h / 4).contains(&y)
    {
        return Err("聊天信息按钮不在当前标题栏，未操作微信".into());
    }
    Ok([
        ox + ((x - a) as f64 * sx).round() as i64,
        oy + ((y - b) as f64 * sy).round() as i64,
    ])
}

impl Endpoint {
    async fn member_pane(&self, pin: &Window, chat: &str) -> R<Pane> {
        self.window().await?.require_same(pin)?;
        let payload = self
            .request(&format!("/window/{}/tree", pin.id), None)
            .await?;
        Frame::parse(pin.clone(), &payload)?.pane(&payload, chat)
    }
    async fn toggle_members(&self, pin: &Window, chat: &str, pane: &Pane) -> R<()> {
        let logical = if let Some(point) = pane.logical {
            point
        } else {
            let v = crate::native_admin::popup(&pane.query).await?;
            match (v["x"].as_i64(), v["y"].as_i64()) {
                (Some(x), Some(y)) if v["ok"] == true && v["count"] == 1 => [x, y],
                _ => return Err("无法定位聊天信息，请检查微信桌面助手版本".into()),
            }
        };
        let at = map_header(logical, pane.root, pane.screen)?;
        let now = self.member_pane(pin, chat).await?;
        if now.group.is_some() != pane.group.is_some()
            || now.query != pane.query
            || now.logical != pane.logical
            || now.count != pane.count
        {
            return Err("群信息已变化，未操作微信".into());
        }
        self.tool(pin, "click", json!({"at":at})).await
    }
    async fn await_pane(&self, pin: &Window, chat: &str, open: bool) -> R<Pane> {
        for _ in 0..6 {
            sleep(Duration::from_millis(120)).await;
            let next = self.member_pane(pin, chat).await?;
            if next.group.is_some() == open {
                return Ok(next);
            }
        }
        Err("未确认成员面板状态，请检查微信桌面".into())
    }
}

impl Desktop {
    pub(crate) async fn roster(&self, chat: &str) -> R<(Vec<String>, usize)> {
        validate_name(chat)?;
        let _guard = self.lock.write().await;
        let ep = self.endpoint()?;
        let pin = ep.window().await?;
        let initial = ep.member_pane(&pin, chat).await?;
        if let Some(names) = initial.group {
            return Ok((names?, initial.count));
        }
        ep.toggle_members(&pin, chat, &initial).await?;
        let opened = ep.await_pane(&pin, chat, true).await?;
        // Always restore a pane we opened, including malformed/empty lists.
        // Never toggle on a different chat, new draft or focus change.
        ep.toggle_members(&pin, chat, &opened).await?;
        let closed = ep.await_pane(&pin, chat, false).await?;
        if opened.count != initial.count || closed.count != initial.count {
            return Err("同步期间群人数变化，请稍后再试".into());
        }
        Ok((opened.group.ok_or("未读到成员列表")??, opened.count))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn qt_header_scales_and_fails_closed_off_header() {
        let root = [0, 0, 1280, 720];
        let screen = [60, 20, 1600, 900];
        assert_eq!(map_header([1200, 40], root, screen).unwrap(), [1560, 70]);
        assert!(map_header([1200, 480], root, screen).is_err());
        assert!(map_header([1200, 40], root, [0, 0, 1600, 720]).is_err());
    }
}
