//! Archive availability is diagnostic only. Even a row timestamped "now"
//! must never provide an author, wake the watcher, or resume an @ reply.
use super::state;

pub(crate) fn archive_status(title: &str, available: bool) {
    if let Some(room) = state().rooms.get_mut(title) {
        room.archive = available;
    }
}

#[cfg(test)]
mod tests {
    use super::super::*;
    #[test]
    fn historical_mentions_do_not_act_as_live_evidence_even_with_a_current_clock() {
        let mut feed = Feed::default();
        let r = Rule {
            chat: "甲群".into(),
            self_name: "小助手".into(),
            mode: "auto".into(),
            ..Default::default()
        };
        feed.configure(std::slice::from_ref(&r));
        let t = Instant::now();
        let h = session_hint("甲: @小助手 现在来吗", "").unwrap().0;
        feed.get(&r).unwrap().archive = true;
        for via in ["archive", "desktop", "recovery", "export"] {
            feed.get(&r).unwrap().insert(h.clone(), via, 100, t);
            feed.input(
                &json!({"kind":via,"chat":"甲群","at":100,"preview":"甲: @小助手 现在来吗"}),
                100,
                t,
            );
        }
        assert_eq!(feed.status(&r.chat)["connected"], false);
        assert_eq!(feed.status(&r.chat)["events"], 0);
        assert!(!feed.get(&r).unwrap().claim(&h, t));
    }
}
