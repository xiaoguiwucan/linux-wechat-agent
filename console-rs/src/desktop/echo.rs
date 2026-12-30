//! Read-only verification after Return. A new picture or follow-up may
//! already be below the outgoing message in the very first snapshot.
use super::{Frame, Message};
use crate::desktop::Quote;

pub(in crate::desktop) enum Echo {
    Pending,
    Conflict,
    Confirmed { trailing: usize },
}

impl Message {
    fn foreign_author(&self) -> bool {
        self.own == Some(false)
            || !matches!(self.sender.as_str(), "" | "我" | "自己" | "Me" | "You")
            || !self.self_mention.is_empty()
    }
    fn same_original(&self, now: &Self) -> bool {
        // Qt changes 图片 to [图片] while it is the sidebar preview and
        // drops the sender and preview clock when a newer row appears.
        let same_image = self.image_candidate == Some(true)
            && now.image_candidate == Some(true)
            && self.text.trim_matches(['[', ']']) == now.text.trim_matches(['[', ']']);
        (same_image || self.text == now.text && self.kind == now.kind)
            && self.share.as_ref().map(|s| &s.raw) == now.share.as_ref().map(|s| &s.raw)
            && self.quoted_target == now.quoted_target
            && self.quote_text == now.quote_text
            && self.own == now.own
            && (self.sender == now.sender || now.sender.is_empty())
    }
}

// The visible viewport may lose leading rows as new messages arrive, or
// regain them when the quote editor collapses. Keep the *entire* overlap,
// require the original tail and reject more than one possible alignment.
fn appended<'a>(old: &[Message], live: &'a [Message]) -> Option<&'a [Message]> {
    let last = old.last()?;
    let mut ends = live.iter().enumerate().filter_map(|(i, row)| {
        if !last.same_original(row) {
            return None;
        }
        let end = i + 1;
        let len = old.len().min(end);
        let prior = &old[old.len() - len..];
        prior
            .iter()
            .zip(&live[end - len..end])
            .all(|(a, b)| a.same_original(b))
            .then_some(end)
    });
    let end = ends.next()?;
    let prior = &old[old.len().saturating_sub(end)..];
    // A cropped, repeated anchor can be a scroll back to an older
    // occurrence in this same conversation, not a fresh append.
    let repeated = old[..old.len() - 1]
        .windows(prior.len())
        .any(|window| prior.iter().zip(window).all(|(a, b)| a.same_original(b)));
    (!repeated && ends.next().is_none()).then_some(&live[end..])
}

impl Frame {
    // The independent receiver can see a named sender before the writer
    // gets its first post-Return frame. Qt then erases non-tail senders.
    pub(in crate::desktop) fn foreign_echo(&self, before: &Self, body: &str) -> bool {
        self.window == before.window
            && self.members == before.members
            && self.require_group(&before.active).is_ok()
            && appended(&before.messages, &self.messages)
                .and_then(|added| added.first())
                .is_some_and(|row| row.text == body && row.foreign_author())
    }

    pub(in crate::desktop) fn text_echo(
        &self,
        before: &Self,
        body: &str,
        quote: Option<&Quote>,
    ) -> Echo {
        if self.window != before.window
            || self.members != before.members
            || self.require_group(&before.active).is_err()
        {
            return Echo::Conflict;
        }
        if self
            .editor_text
            .as_deref()
            .is_some_and(|s| !s.is_empty() && s != body)
            || self.quote_visible && !quote.is_some_and(|q| self.quote_matches(q))
        {
            return Echo::Conflict;
        }
        let Some(added) = appended(&before.messages, &self.messages) else {
            return Echo::Conflict;
        };
        let Some((echo, next)) = added.split_first() else {
            return Echo::Pending;
        };
        // A reply to a quoted row can keep both quotation lines. Never
        // treat a free-form three-line message as an incoming native card.
        // For this receipt alone require a named self preview, both original
        // layers, and the precise unique source before and after Return.
        if let Some(q) = quote.filter(|_| echo.text != body) {
            let nested = echo
                .text
                .strip_prefix(body)
                .and_then(|s| s.strip_prefix('\n'));
            let mine = self
                .session(&self.active)
                .ok()
                .and_then(|s| super::preview_fields(&s.preview))
                .is_some_and(|(sender, text, badge, _)| {
                    !badge && text == body && matches!(sender, "我" | "自己" | "Me" | "You")
                });
            if !next.is_empty()
                || echo.kind != "text"
                || echo.foreign_author()
                || !mine
                || before
                    .messages
                    .iter()
                    .any(|m| m.text == body || m.text == echo.text)
                || !nested.is_some_and(|label| {
                    before.nested_author(label, &q.text) == Some(q.sender.as_str())
                        && self.nested_author(label, &q.text) == Some(q.sender.as_str())
                })
            {
                return Echo::Conflict;
            }
            return if self.require_empty().is_ok() {
                Echo::Confirmed { trailing: 0 }
            } else {
                Echo::Pending
            };
        }
        // The first appended row must be this exact draft. Never search
        // ahead for a better match or borrow a quotation from another row.
        // Explicit contrary evidence must not disappear on the next poll
        // when Qt forgets the sender of a formerly last row.
        if echo.kind != "text"
            || echo.text != body
            || echo.foreign_author()
            || next.iter().any(|row| row.text == body)
            || echo.sender.is_empty()
                && self.messages.iter().filter(|m| m.text == body).count()
                    <= before.messages.iter().filter(|m| m.text == body).count()
        {
            return Echo::Conflict;
        }
        if !quote.map_or_else(
            || echo.echo_quote_matches(None),
            |q| before.exact_echo(echo, q),
        ) {
            // The body and its native quote can be published in successive
            // frames. An absent quotation alone is not a positive receipt.
            if quote.is_some() && echo.quoted_target.is_none() && echo.quote_text.is_none() {
                return Echo::Pending;
            }
            return Echo::Conflict;
        }
        if self.require_empty().is_err() {
            return Echo::Pending;
        }
        Echo::Confirmed {
            trailing: next.len(),
        }
    }
}
