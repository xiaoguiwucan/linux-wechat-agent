//! Read the current group's own member pane. No search, typing, clipboard
//! or group switch. Revalidate the window and chat before each toggle.
use super::{json, sleep, validate_name, Desktop, Duration, Endpoint, Frame, Value, Window};

type R<T> = Result<T, String>;
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Page {
    pub rows: Vec<String>,
    pub actions: usize,
}

pub(super) struct Pane {
    pub traffic: String,
    pub group: Option<R<Page>>,
    pub expand: Option<[i64; 2]>,
    pub scroll: Option<[i64; 2]>,
    pub count: usize,
    pub query: Value,
    pub logical: Option<[i64; 2]>,
    pub root: [i64; 4],
    pub screen: [i64; 4],
}

fn map_header(point: [i64; 2], root: [i64; 4], screen: [i64; 4]) -> R<[i64; 2]> {
    map_point(point, root, screen, true)
}
fn map_point(
    [x, y]: [i64; 2],
    [a, b, w, h]: [i64; 4],
    [ox, oy, sw, sh]: [i64; 4],
    header: bool,
) -> R<[i64; 2]> {
    // Qt may scale independently from the compositor. Use the verified
    // logical root of this frame, not the scaling of an earlier capture.
    let sx = sw as f64 / w as f64;
    let sy = sh as f64 / h as f64;
    if !(0.25..=8.).contains(&sx)
        || (sx - sy).abs() > 0.015
        || !(a + w / 2..a + w).contains(&x)
        || !(b..b + h).contains(&y)
        || (header && y >= b + h / 4)
        || (!header && y < b + h / 12)
    {
        return Err("控件位置与微信窗口不匹配，已停止操作".into());
    }
    Ok([
        ox + ((x - a) as f64 * sx).round() as i64,
        oy + ((y - b) as f64 * sy).round() as i64,
    ])
}

// Append only a uniquely aligned page. Deduplicating display names would
// lose distinct members, and a guessed gap could fake a full roster.
fn append_page(all: &mut Vec<String>, next: &[String], count: usize) -> bool {
    let mut overlaps = (2..=all.len().min(next.len())).filter(|&i| all.ends_with(&next[..i]));
    let Some(n) = overlaps.next() else {
        return false;
    };
    if overlaps.next().is_some() || n == next.len() || all.len() + next.len() - n > count {
        return false;
    }
    all.extend_from_slice(&next[n..]);
    true
}
impl Pane {
    fn page(&self) -> R<&Page> {
        self.group
            .as_ref()
            .ok_or("未读到成员列表")?
            .as_ref()
            .map_err(Clone::clone)
    }
    async fn panel_point(&self, expand: bool) -> R<[i64; 2]> {
        let known = if expand { self.expand } else { self.scroll };
        let logical = if let Some(point) = known {
            point
        } else {
            let mut q = self.query.clone();
            q["kind"] = json!(if expand {
                "roster-more"
            } else {
                "roster-scroll"
            });
            q["name"] = json!("聊天成员");
            let v = crate::native_admin::popup(&q).await?;
            match (v["x"].as_i64(), v["y"].as_i64()) {
                (Some(x), Some(y)) if v["ok"] == true && v["count"] == 1 => [x, y],
                _ => return Err("微信未提供可核验的成员列表位置".into()),
            }
        };
        map_point(logical, self.root, self.screen, false)
    }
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
        if pane.group.is_none() && pane.traffic != now.traffic {
            return Err(super::ROSTER_YIELDED.into());
        }
        if now.group.is_some() != pane.group.is_some()
            || now.query != pane.query
            || now.logical != pane.logical
            || now.count != pane.count
        {
            return Err("群信息已变化，未操作微信".into());
        }
        self.tool(pin, "click", json!({"at":at})).await
    }
    async fn collect_members(&self, pin: &Window, chat: &str, opened: &Pane) -> R<Vec<String>> {
        let first = opened.page()?;
        let mut names = first.rows.clone();
        let mut previous = first.clone();
        let count = opened.count;
        let started = tokio::time::Instant::now();
        let mut expanded = false;
        // Bound both work and UI occupancy. A partial list stays labelled
        // partial even when the viewport or accessibility backend stalls.
        for _ in 0..32 {
            if names.len() >= count || started.elapsed() > Duration::from_secs(8) {
                break;
            }
            let expand = previous.actions > 0 || (!expanded && opened.expand.is_some());
            if expand
                && (expanded
                    || (opened.expand.is_none()
                        && (previous.rows.len() != 15 || previous.actions != 1)))
            {
                break;
            }
            let current = self.member_pane(pin, chat).await?;
            if current.traffic != opened.traffic {
                return Err(super::ROSTER_YIELDED.into());
            }
            if current.count != count
                || current.query != opened.query
                || current.page()? != &previous
            {
                break;
            }
            let Ok(at) = current.panel_point(expand).await else {
                break;
            };
            let check = self.member_pane(pin, chat).await?;
            if check.traffic != opened.traffic {
                return Err(super::ROSTER_YIELDED.into());
            }
            if check.count != count
                || check.query != current.query
                || check.expand != current.expand
                || check.scroll != current.scroll
                || check.page()? != &previous
            {
                break;
            }
            if expand {
                self.tool(pin, "click", json!({"at":at})).await?;
            } else {
                self.tool(
                    pin,
                    "scroll",
                    json!({"at":at,"direction":"down","amount":3}),
                )
                .await?;
            }
            expanded = true;
            let mut changed = None;
            for _ in 0..4 {
                sleep(Duration::from_millis(150)).await;
                let new = self.member_pane(pin, chat).await?;
                if new.traffic != opened.traffic {
                    return Err(super::ROSTER_YIELDED.into());
                }
                if new.count != count || new.query != opened.query {
                    return Err("群组或人数已变化，停止同步".into());
                }
                if let Ok(page) = new.page() {
                    if page != &previous {
                        changed = Some(page.clone());
                        break;
                    }
                }
            }
            let Some(next) = changed else { break };
            if expand {
                if !next.rows.starts_with(&names) || next.rows.len() <= names.len() {
                    break;
                }
                names.clone_from(&next.rows);
            } else if !append_page(&mut names, &next.rows, count) {
                break;
            }
            previous = next;
        }
        Ok(names)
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
            return Ok((names?.rows, initial.count));
        }
        ep.toggle_members(&pin, chat, &initial).await?;
        let opened = ep.await_pane(&pin, chat, true).await?;
        let members = if initial.traffic == opened.traffic {
            ep.collect_members(&pin, chat, &opened).await
        } else {
            Err(super::ROSTER_YIELDED.into())
        };
        // Always restore a pane we opened, including malformed/empty lists.
        // Never toggle on a different chat, new draft or focus change.
        ep.toggle_members(&pin, chat, &opened).await?;
        let closed = ep.await_pane(&pin, chat, false).await?;
        if opened.count != initial.count || closed.count != initial.count {
            return Err("同步期间群人数变化，请稍后再试".into());
        }
        Ok((members?, opened.count))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn split_pages_keep_duplicate_people_and_require_a_unique_boundary() {
        let names: Vec<_> = (0..53)
            .map(|i| {
                if i == 12 || i == 50 {
                    "同名".to_string()
                } else {
                    format!("成员{i}")
                }
            })
            .collect();
        let mut first = names[..48].to_vec();
        assert!(append_page(&mut first, &names[12..], 53));
        assert_eq!(first, names);
        let mut repeated = vec!["同名".to_owned(); 5];
        let page = repeated.clone();
        assert!(!append_page(&mut repeated, &page, 8));
        assert!(!append_page(&mut repeated, &names[..3], 8));
        assert_eq!(repeated.len(), 5);
    }

    #[test]
    fn qt_header_scales_and_fails_closed_off_header() {
        let root = [0, 0, 1280, 720];
        let screen = [60, 20, 1600, 900];
        assert_eq!(map_header([1200, 40], root, screen).unwrap(), [1560, 70]);
        assert!(map_header([1200, 480], root, screen).is_err());
        assert!(map_header([1200, 40], root, [0, 0, 1600, 720]).is_err());
    }
}
