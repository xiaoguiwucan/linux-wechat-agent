//! Bounded lookback on a verified, idle detached chat. Never submit or
//! infer speakers. Only contiguous, unambiguous text overlap joins pages.
use super::*;
use crate::workspace::text;
use std::time::Instant;
type R<T> = Result<T, String>;

fn append_earlier(current: &mut Vec<Value>, earlier: &[Value]) -> bool {
    let mut seams = (1..=current.len().min(earlier.len().saturating_sub(1))).filter(|&n| {
        let suffix = &earlier[earlier.len() - n..];
        let mut anchor = false;
        for (a, b) in suffix.iter().zip(current.iter()) {
            if a["kind"] != b["kind"]
                || a["text"] != b["text"]
                || a["quoted_target"] != b["quoted_target"]
                || a["own"] != b["own"]
                || (!text(a, "sender").is_empty()
                    && !text(b, "sender").is_empty()
                    && a["sender"] != b["sender"])
            {
                return false;
            }
            if a["kind"] == "text"
                && !text(a, "text").trim().is_empty()
                && a.get("quoted_target").is_none()
                && earlier.iter().filter(|x| x["text"] == a["text"]).count() == 1
                && current.iter().filter(|x| x["text"] == b["text"]).count() == 1
            {
                anchor = true;
            }
        }
        anchor && (n >= 2 || text(&suffix[0], "text").chars().count() >= 6)
    });
    let Some(n) = seams.next() else { return false };
    if seams.next().is_some() {
        return false;
    }
    let added = &earlier[..earlier.len() - n];
    current.splice(0..0, added.iter().cloned());
    true
}
async fn scroll(ep: &Endpoint, w: &Window, dir: &str, count: u32) -> R<()> {
    let data = ep.request(&format!("/window/{}/tree", w.id), None).await?;
    let f = ep.project(w, &data).await?;
    f.require_group(w.room.as_deref().ok_or("需要独立群窗")?)?;
    f.require_empty()?;
    let at = f.transcript_point(&data).ok_or("无法核对聊天记录区域")?;
    ep.tool(w, "scroll", json!({"direction":dir,"amount":count,"at":at}))
        .await?;
    sleep(Duration::from_millis(135)).await;
    Ok(())
}
fn same_session(before: &Value, now: &Value) -> bool {
    before["window_id"] == now["window_id"]
        && before["active"] == now["active"]
        && before["members"] == now["members"]
        && before["sessions"][0]["preview"] == now["sessions"][0]["preview"]
        && before["sessions"][0]["time"] == now["sessions"][0]["time"]
        && now["popup"] == false
        && now["draft"] == false
        && now["searching"] == false
        && now["panel_open"] == false
}
impl Desktop {
    pub(crate) async fn earlier(&self, before: &Value, pages: usize, need: usize) -> R<Vec<Value>> {
        if pages <= 1
            || before["detached_verified"] != true
            || std::env::var("WORKSPACE_READ_ONLY_TEST").as_deref() == Ok("1")
        {
            return Ok(vec![]);
        }
        let _write = self.lock.try_write().map_err(|_| "桌面正忙")?;
        let ep = self.endpoint()?;
        let name = text(before, "active");
        let first = ep.active_room(name, before["window_id"].as_u64()).await?;
        let pin = &first.window;
        let view = first.summary();
        if !same_session(before, &view) || before["messages"] != view["messages"] {
            return Err("滚动前群消息已变化".into());
        }
        let mut merged = view["messages"].as_array().ok_or("无法核对群记录")?.clone();
        let initial = merged.len();
        if initial < 2 || text(merged.last().unwrap(), "sender").is_empty() {
            return Ok(vec![]);
        }
        let start = Instant::now();
        let mut moved = 0;
        let scan = async {
            for _ in 1..pages.min(8) {
                if merged.len() >= need || start.elapsed() >= Duration::from_millis(1800) {
                    break;
                }
                moved += 1;
                scroll(ep, pin, "up", 3).await?;
                let f = ep.frame(Some(pin)).await?.summary();
                if !same_session(before, &f) {
                    return Err("翻页时出现新消息，保留补收缺口".to_string());
                }
                if !append_earlier(&mut merged, f["messages"].as_array().ok_or("窗口已变化")?)
                {
                    break;
                }
            }
            Ok::<(), String>(())
        }
        .await;
        if moved > 0 {
            scroll(ep, pin, "down", moved * 3 + 4).await?;
            let end = ep.frame(Some(pin)).await?.summary();
            if !same_session(before, &end) || before["messages"] != end["messages"] {
                return Err("窗口末尾已变化，已停止历史核对".into());
            }
        }
        scan?;
        merged.truncate(merged.len() - initial);
        Ok(merged)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn rows(ts: &[&str]) -> Vec<Value> {
        ts.iter().map(|s| json!({"kind":"text","text":s})).collect()
    }
    #[test]
    fn recovers_ten_unread_from_six_visible_with_two_pages() {
        let mut v = rows(&["5", "6", "7", "8", "9", "10"]);
        assert!(append_earlier(
            &mut v,
            &rows(&["1", "2", "3", "4", "5", "6"])
        ));
        assert_eq!(v.len(), 10);
        assert_eq!(v[9]["text"], "10");
        assert!(!append_earlier(&mut v, &rows(&["x", "1"])));
    }
    #[test]
    fn two_equal_lines_or_an_image_do_not_prove_overlap() {
        let mut v = rows(&["a", "a", "a"]);
        assert!(!append_earlier(&mut v, &rows(&["x", "a", "a"])));
        assert!(!append_earlier(&mut v, &rows(&["x", "gap"])));
    }
}
