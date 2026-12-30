//! Bind a native reply to a single inbound Qt row. The menu is only a
//! candidate. The native quote card must then attest the author AND body.
use super::{children, quoted, role, visible, Controls, Frame, Rect, Value};
use crate::desktop::Quote;
use serde_json::json;
type R<T> = Result<T, String>;
use crate::desktop::AMBIGUOUS_QUOTE as STALE;

impl Frame {
    fn quote_row(&self, q: &Quote) -> R<()> {
        let mut matching = self
            .messages
            .iter()
            .filter(|m| m.text == q.text && m.kind == "text");
        let row = matching.next().ok_or(STALE)?;
        if matching.next().is_some()
            || (!row.sender.is_empty() && row.sender != q.sender)
            || q.sender.trim().is_empty()
            || q.text.trim().is_empty()
            || q.text.contains(['\r', '\n'])
        {
            return Err(STALE.into());
        }
        Ok(())
    }
    pub(in crate::desktop) fn quote_point(
        &self,
        payload: &Value,
        q: &Quote,
    ) -> R<([i64; 2], Value)> {
        self.quote_row(q)?;
        self.require_empty()?;
        if self.panel_open {
            return Err(STALE.into());
        }
        let tree = &payload["tree"];
        let mut c = Controls::default();
        c.visit(tree);
        let [list] = c.transcripts.as_slice() else {
            return Err(STALE.into());
        };
        let root = Rect::parse(&tree["bounds"]).ok_or(STALE)?;
        let mut hits = children(list).filter(|n| {
            let raw = n["name"].as_str().unwrap_or_default();
            role(n) == "list item" && visible(n) && quoted(raw).map_or(raw, |p| p.0) == q.text
        });
        let n = hits.next().ok_or(STALE)?;
        if hits.next().is_some() {
            return Err(STALE.into());
        }
        let b = Rect::parse(&n["bounds"]).ok_or(STALE)?;
        let viewport = Rect::parse(&list["bounds"]).ok_or(STALE)?;
        if b.h < 52 || b.w < 180 || b.x != viewport.x {
            return Err(STALE.into());
        }
        // WeChat supplies the whole row, not the bubble. Probe near the
        // leading edge of its first text line, never in the avatar column.
        let x = b.x + 86;
        let y = b.y + if b.h >= 76 { 47 } else { b.h / 2 };
        if children(list)
            .filter(|row| {
                role(row) == "list item"
                    && visible(row)
                    && Rect::parse(&row["bounds"]).is_some_and(|r| {
                        (r.x..r.x + r.w).contains(&x) && (r.y..r.y + r.h).contains(&y)
                    })
            })
            .count()
            != 1
        {
            return Err(STALE.into());
        }
        let probe = json!({"bounds":[x,y,1,1]});
        let at = self.window.point(root, &probe, Some(list)).ok_or(STALE)?;
        Ok((
            at,
            json!({"kind":"quote","name":"引用","pid":self.window.pid,
                        "rect":[root.x,root.y,root.w,root.h],"anchor":[x,y]}),
        ))
    }
    pub(in crate::desktop) fn menu_point(&self, query: &Value, out: &Value) -> R<[i64; 2]> {
        if out["ok"] != true || out["count"] != 1 {
            return Err("微信未提供唯一的引用菜单".into());
        }
        let root = Rect::parse(&query["rect"]).ok_or(STALE)?;
        if query["kind"] != "quote"
            || query["name"] != "引用"
            || !self
                .window
                .pid
                .is_some_and(|pid| pid > 0 && query["pid"] == pid)
        {
            return Err(STALE.into());
        }
        let p = json!({"bounds":[out["x"],out["y"],1,1]});
        // Existing in-window results still use the normal clipped conversion.
        // A bare coordinate can never authorize a click outside this frame.
        if out.get("popup").is_none() {
            return self.window.point(root, &p, None).ok_or(STALE.into());
        }
        let [x, y] = Self::verified_quote_popup(query, out).ok_or(STALE)?;
        if let Some(at) = self.window.point(root, &p, None) {
            return Ok(at);
        }
        let (sx, sy) = self.window.logical_scale(root).ok_or(STALE)?;
        // A Qt popup is an independent surface in the same logical screen
        // coordinates. Preserve the root's origin and scale, without clamping
        // to the underlying chat window or choosing a nearby pixel.
        let convert = |v: i64, origin: i64, base: i64, scale: f64| -> Option<i64> {
            let low = ((v - origin) as f64 * scale).ceil() as i64;
            let high = ((v + 1 - origin) as f64 * scale).ceil() as i64;
            let pos = base + (low + high).div_euclid(2);
            (high > low && (0..65536).contains(&pos)).then_some(pos)
        };
        Ok([
            convert(x, root.x, self.window.rect.x, sx).ok_or(STALE)?,
            convert(y, root.y, self.window.rect.y, sy).ok_or(STALE)?,
        ])
    }

    // Shared by the read-only AT-SPI helper and the client. The only point
    // accepted is the exact center of the uniquely named, enabled Quote row.
    pub(in crate::desktop) fn verified_quote_popup(query: &Value, out: &Value) -> Option<[i64; 2]> {
        if query["kind"] != "quote"
            || query["name"] != "引用"
            || !query["pid"]
                .as_u64()
                .is_some_and(|v| v > 0 && v <= u32::MAX as u64)
            || out["ok"] != true
            || out["count"] != 1
            || out["kind"] != "quote"
            || out["pid"] != query["pid"]
            || out["rect"] != query["rect"]
            || out["anchor"] != query["anchor"]
        {
            return None;
        }
        let root = Rect::parse(&query["rect"])?;
        let [x, y] = serde_json::from_value::<[i32; 2]>(query["anchor"].clone())
            .ok()?
            .map(i64::from);
        let menu = Rect::parse(&out["popup"])?;
        let quote = Rect::parse(&out["item"])?;
        let copy = Rect::parse(&out["copy"])?;
        // Typical native menu is 162 x 360 logical pixels. At a screen
        // edge Qt may flip it up or left. Require a corner at the original
        // right click, not merely an intersection with the parent frame.
        let edge =
            |v: i64, start: i64, size: i64| (v - start).abs().min((v - start - size).abs()) <= 16;
        let row = |r: Rect| {
            r.intersect(menu) == Some(r)
                && (14..=80).contains(&r.h)
                && r.w >= menu.w / 2
                && (r.x + r.w / 2 - menu.x - menu.w / 2).abs() <= 16
        };
        if !(root.x..root.x + root.w).contains(&x)
            || !(root.y..root.y + root.h).contains(&y)
            || !(80..=384).contains(&menu.w)
            || !(56..=720).contains(&menu.h)
            || !edge(x, menu.x, menu.w)
            || !edge(y, menu.y, menu.h)
            || !row(quote)
            || !row(copy)
            || quote.intersect(copy).is_some()
        {
            return None;
        }
        let center = [quote.x + quote.w / 2, quote.y + quote.h / 2];
        (out["x"] == center[0] && out["y"] == center[1]).then_some(center)
    }
    pub(in crate::desktop) fn quote_matches(&self, q: &Quote) -> bool {
        self.quote_visible
            && self.quote_remove.is_some()
            && self.quote_label.as_ref().is_some_and(|v| q.matches(v))
    }
    pub(in crate::desktop) fn empty_card(&self, q: &Quote) -> bool {
        self.quote_matches(q)
            && self.editor_text.as_deref() == Some("")
            && self.send_enabled == Some(false)
    }
    pub(in crate::desktop) fn author_of_card(&self, body: &str) -> Option<String> {
        let s = self.quote_label.as_deref()?.strip_prefix("引用 ")?;
        let author = [" 的消息 : ", " 的消息 ： "]
            .iter()
            .find_map(|sep| s.strip_suffix(body)?.strip_suffix(sep))?;
        (super::valid_sender(author) && self.remove_point().is_some()).then(|| author.to_owned())
    }
    pub(in crate::desktop) fn remove_point(&self) -> Option<[i64; 2]> {
        self.quote_remove
            .filter(|_| self.editor_text.as_deref() == Some("") && self.send_enabled == Some(false))
    }
}

impl super::Message {
    pub(super) fn echo_quote_matches(&self, expected: Option<&Quote>) -> bool {
        match expected {
            Some(q) => {
                self.quoted_target.as_deref() == Some(q.sender.as_str())
                    && self.quote_text.as_deref() == Some(q.text.as_str())
            }
            None => self.quoted_target.is_none() && self.quote_text.is_none(),
        }
    }
}
