use super::{now, Store, R};
use rusqlite::params;

impl Store {
    /// A room's recent topic joins, newest first. This is independent of the
    /// visible history limit. Pending or uncertain writes may already be on
    /// screen, so they spend a slot until the receipt is resolved or expires.
    pub(crate) async fn topic_history(&self, chat: &str) -> R<Vec<(i64, String)>> {
        let chat = chat.to_owned();
        self.run(move |c| {
            // Keep SQLite on delivery_chat_time -> decision_links_request ->
            // decision PK. An unrestricted join can scan all 30 days of the
            // room's decisions (and parse their JSON) for each recent send.
            let mut stmt = c.prepare(
                "SELECT d.rowid, ?2-d.at,
                        COALESCE(r.text, CASE WHEN json_type(h.detail,'$.message')='text'
                            THEN json_extract(h.detail,'$.message') ELSE '' END)
                 FROM deliveries d
                 CROSS JOIN decision_links l ON l.request_id=d.id
                 CROSS JOIN decisions h ON h.seq=l.decision_seq AND h.chat=d.chat
                 LEFT JOIN records r ON r.seq=l.record_seq AND r.chat=d.chat AND r.kind='received'
                 WHERE d.chat=?1 AND d.at BETWEEN ?2-7200 AND ?2
                   AND d.mode='auto' AND d.state IN ('confirmed','pending','uncertain')
                   AND CASE WHEN json_valid(h.detail) THEN json_type(h.detail,'$.topic_join')='true'
                            ELSE 0 END
                 ORDER BY d.at DESC,d.rowid DESC,h.seq DESC",
            )?;
            let mut rows = stmt.query(params![chat, now()])?;
            let mut history = Vec::new();
            let mut previous = None;
            // A recheck may detach the old record or log another decision for
            // the same request. Only the delivery spends a slot, never the log.
            while let Some(row) = rows.next()? {
                let receipt = row.get::<_, i64>(0)?;
                if previous != Some(receipt) {
                    history.push((row.get(1)?, row.get(2)?));
                    previous = Some(receipt);
                }
            }
            Ok(history)
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn topic_budget_counts_actual_room_receipts_once_and_keeps_original_triggers() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::init(dir.path().into()).unwrap();
        for (id, mode, state, joined) in [
            ("echo", "auto", "confirmed", json!(true)),
            ("writing", "auto", "pending", json!(true)),
            ("unknown", "auto", "uncertain", json!(true)),
            ("old", "auto", "confirmed", json!(true)),
            ("other", "auto", "confirmed", json!(true)),
            ("manual", "manual", "confirmed", json!(true)),
            ("failed", "auto", "failed", json!(true)),
            ("ordinary", "auto", "confirmed", json!(false)),
            ("invalid", "auto", "confirmed", json!(1)),
            ("observed", "auto", "unreserved", json!(true)),
        ] {
            let chat = if id == "other" { "乙组" } else { "甲组" };
            let body = format!("消息-{id}");
            let answer = format!("回复-{id}");
            store
                .receive(chat.into(), Some((body.clone(), "甲".into())))
                .await
                .unwrap();
            let decision = json!({"request_id":id,"message":body,"sender":"甲",
                "topic_join":joined,"topic_public":true,"delivery":"pending"});
            store
                .log_decision(chat.into(), decision.clone())
                .await
                .unwrap();
            if state == "unreserved" {
                continue;
            }
            store
                .reserve(id.into(), chat.into(), &answer, mode)
                .await
                .unwrap();
            if state != "pending" {
                store.finish(id.into(), state, answer).await.unwrap();
            }
            if id == "echo" {
                store.log_decision(chat.into(), decision).await.unwrap();
                // A new decision supersedes the original link to the row, but
                // must not release this confirmed receipt's topic budget.
                store
                    .log_decision(chat.into(), json!({"message":body,"sender":"甲"}))
                    .await
                    .unwrap();
            }
        }
        store
            .open()
            .unwrap()
            .execute(
                "UPDATE deliveries SET at=?1-CASE id WHEN 'old' THEN 7201 WHEN 'writing' THEN 80
                WHEN 'unknown' THEN 4100 ELSE 20 END",
                [now()],
            )
            .unwrap();
        let history = store.topic_history("甲组").await.unwrap();
        assert_eq!(
            history.iter().map(|x| x.1.as_str()).collect::<Vec<_>>(),
            ["消息-echo", "消息-writing", "消息-unknown"]
        );
        assert!(history[0].0 >= 20 && history[1].0 >= 80 && history[2].0 >= 4100);
        assert_eq!(
            store.topic_history("乙组").await.unwrap()[0].1,
            "消息-other"
        );
        assert!(store.topic_history("").await.unwrap().is_empty());
        let restarted = Store::init(dir.path().into()).unwrap();
        assert_eq!(restarted.topic_history("甲组").await.unwrap().len(), 3);
    }

    #[tokio::test]
    async fn recent_topic_flags_require_real_booleans_and_a_linked_inbound() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::init(dir.path().into()).unwrap();
        for (body, joined, public) in [
            ("公开讨论", json!(false), json!(true)),
            ("格式异常", json!(1), json!("true")),
        ] {
            store
                .receive("群".into(), Some((body.into(), "乙".into())))
                .await
                .unwrap();
            store
                .log_decision(
                    "群".into(),
                    json!({"sender":"乙","message":body,
                "topic_join":joined,"topic_public":public}),
                )
                .await
                .unwrap();
        }
        let recent = store.recent("群".into(), String::new(), 5).await.unwrap();
        assert_eq!(recent["items"][1]["topic_join"], false);
        assert_eq!(recent["items"][1]["topic_public"], true);
        assert!(recent["items"][0].get("topic_join").is_none());
        assert!(recent["items"][0].get("topic_public").is_none());
    }
}
