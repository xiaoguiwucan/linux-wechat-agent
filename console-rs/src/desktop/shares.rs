//! A share is still one physical WeChat message. The sidebar, the source
//! item and the quote editor use different projections of that same row.
//! Only read accessibility text on the item itself. Never open the link,
//! traverse an embedded document or activate the “更多” affordance.
use super::{single_line, Serialize, Value};
use crate::store::hash;

#[derive(Serialize)]
pub(super) struct Share {
    #[serde(skip)]
    pub(super) raw: String,
    share_kind: &'static str,
    share_title: String,
    share_summary: String,
    share_source: String,
    share_body: String,
    share_truncated: bool,
    share_hash: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    share_preview_hash: Option<String>,
}

fn clean(s: &str) -> bool {
    !s.trim().is_empty()
        && single_line(s)
        && !s.chars().any(|c| c.is_control() || c == '\u{fffc}')
        && !s.trim_start().starts_with("引用 ")
}

fn folded_prefix(s: &str) -> Option<&str> {
    let prefix = s
        .strip_suffix("...更多")
        .or_else(|| s.strip_suffix("…更多"))?;
    (clean(prefix) && prefix.trim() == prefix && prefix.chars().count() >= 6).then_some(prefix)
}

fn unclip(s: &str) -> &str {
    s.strip_suffix('…')
        .or_else(|| s.strip_suffix("..."))
        .unwrap_or(s)
}

impl Share {
    pub(super) fn from_item(n: &Value) -> Option<Self> {
        let raw = n["name"].as_str()?.replace("\r\n", "\n");
        if raw.len() > 8000 || n["states"]["stale"] == true {
            return None;
        }
        let h = super::Rect::parse(&n["bounds"])?.h;
        let mut card = Self {
            share_hash: hash(&raw),
            share_kind: "article",
            share_title: String::new(),
            share_summary: String::new(),
            share_body: String::new(),
            share_source: String::new(),
            share_truncated: true,
            share_preview_hash: None,
            raw,
        };
        if let Some(data) = card.raw.strip_prefix("[链接]") {
            let mut lines = data.split('\n');
            let title = lines.next()?.trim();
            let summary = lines.next()?.trim();
            let source = lines.next()?.trim();
            if h < 72
                || lines.next().is_some()
                || !clean(title)
                || !clean(source)
                || (!summary.is_empty() && !clean(summary))
                || title.chars().count() > 512
                || source.chars().count() > 128
            {
                return None;
            }
            card.share_title = title.into();
            card.share_source = source.into();
            card.share_summary = summary.into();
        } else {
            let prefix = folded_prefix(&card.raw)?;
            if h < 52 || prefix.chars().count() > 512 {
                return None;
            }
            card.share_kind = "folded";
            card.share_title = prefix.into();
            if let Some(s) = n["text"].as_str().filter(|s| {
                s.len() <= 8000
                    && clean(s)
                    && s.starts_with(prefix)
                    && s.len() > prefix.len()
                    && *s != card.raw
                    && folded_prefix(s).is_none()
            }) {
                card.share_body = s.into();
                card.share_truncated = unclip(s) != s;
            }
        }
        Some(card)
    }

    pub(super) fn line(&self) -> &str {
        self.raw.split('\n').next().unwrap_or_default()
    }

    pub(super) fn article(&self) -> bool {
        self.share_kind == "article"
    }

    fn article_label(&self, s: &str) -> bool {
        self.share_kind == "article"
            && (s == self.raw
                || s.strip_prefix("[链接]")
                    .is_some_and(|title| title.trim() == self.share_title))
    }

    pub(super) fn bind_preview(&mut self, preview: &str) -> bool {
        let body = preview.trim_end();
        if self.share_kind == "article" {
            if !self.article_label(body) {
                return false;
            }
        } else {
            if !clean(body)
                || !body.starts_with(&self.share_title)
                || body.len() <= self.share_title.len()
                || body == self.raw
                || folded_prefix(body).is_some()
            {
                return false;
            }
            if !self.share_body.is_empty()
                && !self.share_body.starts_with(unclip(body))
                && !body.starts_with(unclip(&self.share_body))
            {
                return false;
            }
            if self.share_body.is_empty() || body.len() > self.share_body.len() {
                self.share_body = body.into();
                // A preview is never proof of the full article or video.
                self.share_truncated = true;
            }
            if body.contains("复制打开抖音") {
                self.share_source = "抖音".into();
            }
            self.share_hash = hash(&format!("{}\n{}", self.raw, self.share_body));
        }
        self.share_preview_hash = Some(hash(preview));
        true
    }

    pub(super) fn expanded(&self, payload: &str) -> bool {
        if self.share_kind != "folded"
            || self.share_body.is_empty()
            || payload.len() > 8000
            || !clean(payload)
            || unclip(payload) != payload
            || folded_prefix(payload).is_some()
        {
            return false;
        }
        // The abbreviated list item is not an attestation. Match the whole
        // long sidebar excerpt, allowing only Qt's final clipping marker.
        let prefix = unclip(&self.share_body);
        payload == self.share_body
            || (self.share_truncated
                && prefix.chars().count() >= 16
                && payload.len() > prefix.len()
                && payload.starts_with(prefix))
    }

    pub(super) fn accepts(&self, payload: &str) -> bool {
        let payload = payload.replace("\r\n", "\n");
        if self.share_kind == "article" {
            return self.article_label(&payload) || payload == self.share_title;
        }
        self.expanded(&payload)
    }
}
