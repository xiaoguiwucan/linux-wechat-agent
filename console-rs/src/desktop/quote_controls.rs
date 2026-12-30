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
        let probe = json!({"bounds":[x,y,1,1]});
        let at = self.window.point(root, &probe, Some(list)).ok_or(STALE)?;
        Ok((
            at,
            json!({"kind":"quote","name":"引用","pid":self.window.pid,
                        "rect":[root.x,root.y,root.w,root.h]}),
        ))
    }
    pub(in crate::desktop) fn menu_point(&self, query: &Value, out: &Value) -> R<[i64; 2]> {
        if out["ok"] != true || out["count"] != 1 {
            return Err("微信未提供唯一的引用菜单".into());
        }
        let root = Rect::parse(&query["rect"]).ok_or(STALE)?;
        let p = json!({"bounds":[out["x"],out["y"],1,1]});
        self.window.point(root, &p, None).ok_or(STALE.into())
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
    pub(in crate::desktop) fn quoted_echo(&self, q: &Quote) -> bool {
        self.messages.last().is_some_and(|m| {
            m.quoted_target.as_deref() == Some(q.sender.as_str())
                && m.quote_text.as_deref() == Some(q.text.as_str())
        })
    }
}
