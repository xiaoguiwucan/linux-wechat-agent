//! Geometry stays private to a freshly projected WeChat frame. The caller
//! supplies a verified message index, never a point or a popup label.
use super::{children, role, visible, Controls, Frame, Rect, Value};
use serde_json::json;

impl Frame {
    pub(in crate::desktop) fn photo_quote_point(
        &self,
        payload: &Value,
        index: usize,
    ) -> Option<([i64; 2], Value)> {
        self.require_empty().ok()?;
        let row = self.photo_row(index)?;
        let rect = Rect::parse(&row["rect"])?;
        let tree = &payload["tree"];
        let root = Rect::parse(&tree["bounds"])?;
        let mut controls = Controls::default();
        controls.visit(tree);
        let [list] = controls.transcripts.as_slice() else {
            return None;
        };
        let viewport = Rect::parse(&list["bounds"])?;
        if self.panel_open || rect.x != viewport.x || rect.h < 72 || rect.w < 180 {
            return None;
        }
        // The entire Qt row is full width. Probe only the inbound bubble,
        // below the nickname and clear of the avatar and both row edges.
        let x = rect.x + 102;
        let clipped = rect.intersect(viewport)?.intersect(root)?;
        let top = (rect.y + 40).max(clipped.y + 4);
        let bottom = (rect.y + rect.h - 10).min(clipped.y + clipped.h - 5);
        if bottom < top {
            return None;
        }
        let y = (rect.y + 74).clamp(top, bottom);
        let mut hits = children(list).filter(|n| {
            role(n) == "list item"
                && visible(n)
                && Rect::parse(&n["bounds"])
                    .is_some_and(|b| x >= b.x && x < b.x + b.w && y >= b.y && y < b.y + b.h)
        });
        let item = hits.next()?;
        if hits.next().is_some()
            || Rect::parse(&item["bounds"])? != rect
            || crate::store::hash(item["name"].as_str()?) != row["name"]
        {
            return None;
        }
        let at = self
            .pointer
            .point(root, &json!({"bounds":[x,y,1,1]}), Some(list))?;
        let mut query = json!({"kind":"quote","name":"引用","pid":self.window.pid.filter(|p|*p>0)?,
            "rect":[root.x,root.y,root.w,root.h],"anchor":[x,y]});
        self.bind_popup(&mut query, root);
        Some((at, query))
    }

    pub(in crate::desktop) fn photo_card(&self) -> Option<(&str, [i64; 2])> {
        Some((self.quote_label.as_deref()?, self.remove_point()?))
    }
}
