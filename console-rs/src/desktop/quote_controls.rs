//! Bind a native reply to a single inbound Qt row. The menu is only a
//! candidate. The native quote card must then attest the author AND body.
use super::{
    children, quotation, quote_payload, quoted, role, visible, Controls, Frame, Message, Rect,
    Value,
};
use crate::desktop::Quote;
use serde_json::json;
type R<T> = Result<T, String>;
use crate::desktop::AMBIGUOUS_QUOTE as STALE;

impl Frame {
    fn quote_row(&self, q: &Quote, author_only: bool) -> R<&Message> {
        let mut matching = self
            .messages
            .iter()
            .filter(|m| m.kind == "text" && m.text == q.text);
        let row = matching.next().ok_or(STALE)?;
        if matching.next().is_some()
            || (!row.sender.is_empty() && row.sender != q.sender)
            || (author_only && (!q.sender.is_empty() || !row.sender.is_empty()))
            || (!author_only && q.sender.trim().is_empty())
            || q.text.trim().is_empty()
            || q.text.contains(['\r', '\n'])
            || (row.share.is_some() && (row.sender.is_empty() || author_only))
        {
            return Err(STALE.into());
        }
        Ok(row)
    }
    pub(in crate::desktop) fn quote_point(
        &self,
        payload: &Value,
        q: &Quote,
    ) -> R<([i64; 2], Value)> {
        if matches!(q.text.as_str(), "[图片]" | "[Image]") {
            let index = self.image_quote_index(q).ok_or(STALE)?;
            return self
                .photo_quote_point(payload, index)
                .ok_or_else(|| STALE.into());
        }
        self.text_point(payload, self.quote_row(q, false)?)
    }
    fn image_quote_index(&self, q: &Quote) -> Option<usize> {
        let index = self.messages.len().checked_sub(1)?;
        let row = &self.messages[index];
        (row.kind == "image"
            && row.text == q.text
            && row.sender == q.sender
            && !q.sender.trim().is_empty()
            && row.own != Some(true)
            && row.image_candidate == Some(true)
            && row.photo_row.is_some()
            && row.quoted_target.is_none()
            && row.quote_text.is_none()
            && self.messages[..index].last().is_none_or(|m| {
                m.kind != "image" && m.image_candidate != Some(true) && m.text != q.text
            }))
        .then_some(index)
    }
    pub(in crate::desktop) fn image_quote_proof(&self, q: &Quote) -> Option<String> {
        // Old non-adjacent pictures may use the same generic label. Pin the
        // latest named row and all visible history across the two card reads.
        let index = self.image_quote_index(q)?;
        let view = self.summary();
        let id = crate::recovery::image_uid(&view, index)?;
        let row = self.photo_row(index)?;
        Some(crate::store::hash(
            &json!([
                self.window.id,
                self.members,
                self.active,
                index,
                id,
                row["name"],
                row["previous"],
                view["messages"]
            ])
            .to_string(),
        ))
    }
    // Only the no-send author lookup may start from an unnamed row.
    pub(in crate::desktop) fn author_point(
        &self,
        payload: &Value,
        q: &Quote,
    ) -> R<([i64; 2], Value)> {
        self.text_point(payload, self.quote_row(q, true)?)
    }
    fn text_point(&self, payload: &Value, row: &Message) -> R<([i64; 2], Value)> {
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
            role(n) == "list item"
                && visible(n)
                && n["states"]["stale"] != true
                && row.share.as_ref().map_or_else(
                    || quoted(raw).map_or(raw, |p| p.0) == row.text,
                    |s| raw.replace("\r\n", "\n") == s.raw,
                )
        });
        let n = hits.next().ok_or(STALE)?;
        let source = quotation(n["name"].as_str().ok_or(STALE)?);
        if hits.next().is_some()
            || source.map(|v| v.1) != row.quoted_target.as_deref()
            || source.map(|v| v.2) != row.quote_text.as_deref()
        {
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
        let at = self.pointer.point(root, &probe, Some(list)).ok_or(STALE)?;
        let mut query = json!({"kind":"quote","name":"引用","pid":self.window.pid,
                        "rect":[root.x,root.y,root.w,root.h],"anchor":[x,y]});
        if row.share.as_ref().is_some_and(|s| s.article()) {
            query["article"] = json!(true);
        }
        self.bind_popup(&mut query, root);
        Ok((at, query))
    }
    fn popup_area(&self, root: Rect) -> Option<Value> {
        let area = self.pointer.workarea?;
        (self.pointer.focused && self.pointer.rect == root && root.intersect(area) == Some(root))
            .then(|| json!([area.x, area.y, area.w, area.h]))
    }
    pub(super) fn bind_popup(&self, query: &mut Value, root: Rect) {
        if let Some(v) = &self.native {
            query["native"] = v.clone();
        }
        if let Some(area) = self.popup_area(root) {
            query["workarea"] = area;
        }
    }
    pub(in crate::desktop) fn menu_point(&self, query: &Value, out: &Value) -> R<[i64; 2]> {
        if out["ok"] != true || out["count"] != 1 {
            let reason =
                crate::desktop::quote::quote_error(out["code"].as_str().unwrap_or("ambiguous"));
            return Err(reason.into());
        }
        if query.get("native") != self.native.as_ref() || query.get("native") != out.get("native") {
            return Err(STALE.into());
        }
        let root = Rect::parse(&query["rect"]).ok_or(STALE)?;
        if query.get("workarea") != self.popup_area(root).as_ref()
            || query["kind"] != "quote"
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
            if query["article"] == true || self.native.is_some() || query.get("workarea").is_some()
            {
                return Err(STALE.into());
            }
            return self.pointer.point(root, &p, None).ok_or(STALE.into());
        }
        let [x, y] = Self::verified_quote_popup(query, out).ok_or(STALE)?;
        if let Some(at) = self.pointer.point(root, &p, None) {
            return Ok(at);
        }
        let (sx, sy) = self.pointer.logical_scale(root).ok_or(STALE)?;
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
            convert(x, root.x, self.pointer.rect.x, sx).ok_or(STALE)?,
            convert(y, root.y, self.pointer.rect.y, sy).ok_or(STALE)?,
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
            || out.get("workarea") != query.get("workarea")
        {
            return None;
        }
        let root = Rect::parse(&query["rect"])?;
        let [x, y] = serde_json::from_value::<[i32; 2]>(query["anchor"].clone())
            .ok()?
            .map(i64::from);
        let menu = Rect::parse(&out["popup"])?;
        let quote = Rect::parse(&out["item"])?;
        let secondary = if query["article"] == true {
            if out.get("copy").is_some() {
                return None;
            }
            Rect::parse(&out["favorite"])?
        } else {
            if out.get("favorite").is_some() {
                return None;
            }
            Rect::parse(&out["copy"])?
        };
        // Qt may flip a menu or slide it upward against the bottom panel.
        // Only accept the slide in a verified 1:1 output, with the anchor
        // on the same vertical edge and up to 3px of native drop shadow.
        let clamped = query
            .get("workarea")
            .and_then(Rect::parse)
            .is_some_and(|area| {
                let bottom = area.y + area.h;
                root.intersect(area) == Some(root)
                    && menu.x >= area.x
                    && menu.x + menu.w <= area.x + area.w
                    && menu.y >= area.y
                    && (menu.y..menu.y + menu.h).contains(&y)
                    && y + menu.h > bottom
                    && (bottom - menu.y - menu.h).abs() <= 3
            });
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
            || !(edge(y, menu.y, menu.h) || clamped)
            || !row(quote)
            || !row(secondary)
            || quote.intersect(secondary).is_some()
        {
            return None;
        }
        let center = [quote.x + quote.w / 2, quote.y + quote.h / 2];
        (out["x"] == center[0] && out["y"] == center[1]).then_some(center)
    }
    pub(in crate::desktop) fn quote_matches(&self, q: &Quote) -> bool {
        self.quote_visible
            && self.quote_remove.is_some()
            && self.quote_label.as_ref().is_some_and(|v| {
                if matches!(q.text.as_str(), "[图片]" | "[Image]") {
                    return self.image_quote_index(q).is_some()
                        && quote_payload(v).is_some_and(|(name, body)| {
                            name == q.sender && image_label(&q.text, body)
                        });
                }
                let Ok(row) = self.quote_row(q, false) else {
                    return false;
                };
                if let Some(share) = &row.share {
                    return quote_payload(v)
                        .is_some_and(|(name, body)| name == q.sender && share.accepts(body));
                }
                q.matches(v) || self.nested_author(v, &q.text) == Some(q.sender.as_str())
            })
    }
    pub(in crate::desktop) fn card_text(&self) -> Option<(&str, &str)> {
        quote_payload(self.quote_label.as_deref()?)
    }
    pub(super) fn exact_echo(&self, echo: &Message, q: &Quote) -> bool {
        if echo.quoted_target.as_deref() != Some(&q.sender) {
            return false;
        }
        let Some(payload) = echo.quote_text.as_deref() else {
            return false;
        };
        if matches!(q.text.as_str(), "[图片]" | "[Image]") {
            return self.quote_matches(q) && image_label(&q.text, payload);
        }
        if let Ok(row) = self.quote_row(q, false) {
            if let Some(share) = &row.share {
                // The complete text in the native editor immediately before
                // Return is the receipt contract. Never accept a prefix.
                return self.quote_matches(q)
                    && self.card_text().is_some_and(|(_, original)| {
                        original == payload || (share.article() && share.accepts(payload))
                    });
            }
        }
        echo.echo_quote_matches(Some(q))
    }
    pub(in crate::desktop) fn empty_card(&self, q: &Quote) -> bool {
        self.quote_matches(q)
            && self.editor_text.as_deref() == Some("")
            && self.send_enabled == Some(false)
    }
    // Some native cards retain the previous quotation. Only accept the
    // outer author if the entire inner quote matches the unique source
    // still displayed. Never use a name or @ inside it as the speaker.
    pub(super) fn nested_author<'a>(&self, label: &'a str, body: &str) -> Option<&'a str> {
        let (author, payload) = quote_payload(label)?;
        let (first, target, snippet) = quotation(payload)?;
        let mut rows = self
            .messages
            .iter()
            .filter(|row| row.kind == "text" && row.text == body);
        let source = rows.next()?;
        (first == body
            && rows.next().is_none()
            && (source.sender.is_empty() || source.sender == author)
            && source.quoted_target.as_deref() == Some(target)
            && source.quote_text.as_deref() == Some(snippet))
        .then_some(author)
    }
    pub(in crate::desktop) fn author_of_card(&self, body: &str) -> Option<String> {
        let label = self.quote_label.as_deref()?;
        self.remove_point()?;
        let (author, payload) = quote_payload(label)?;
        if payload == body {
            return Some(author.to_owned());
        }
        self.nested_author(label, body).map(str::to_owned)
    }
    pub(in crate::desktop) fn remove_point(&self) -> Option<[i64; 2]> {
        self.quote_remove
            .filter(|_| self.editor_text.as_deref() == Some("") && self.send_enabled == Some(false))
    }
}

fn image_label(expected: &str, actual: &str) -> bool {
    matches!(
        (expected, actual),
        ("[图片]", "图片" | "[图片]") | ("[Image]", "Image" | "[Image]")
    )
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
