//! Bind a verified direct address to one inbound and at most one submission.
//! This is an idempotency ledger, not a durable outbox. Starting the service
//! must never retype a draft or replay an interrupted keyboard operation.
use super::*;

impl Store {
    pub(crate) async fn receive_direct(
        &self,
        chat: &str,
        sender: &str,
        body: &str,
        proof: String,
        request_id: &str,
        recheck: Option<i64>,
    ) -> R<Option<ReplyCounts>> {
        let (chat, sender, body, id) = (
            chat.to_owned(),
            sender.to_owned(),
            body.to_owned(),
            request_id.to_owned(),
        );
        self.run(move|c|{
            let tx=c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let duplicate=tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM direct_inbounds WHERE proof=?1 OR request_id=?2)
                     OR EXISTS(SELECT 1 FROM deliveries WHERE id=?2)
                     OR EXISTS(SELECT 1 FROM decision_links l JOIN decisions d ON l.decision_seq=d.seq
                         WHERE l.request_id=?2 AND json_extract(d.detail,'$.self_mention')=1)",
                params![proof,id],|r|r.get::<_,bool>(0))?;
            if duplicate {return Ok(None);}
            let ts=now();
            let counts=ReplyCounts::read(&tx,&chat,ts)?;
            let seq=if let Some(seq)=recheck {
                let eligible=tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM records r WHERE r.seq=?1 AND r.kind='received'
                       AND r.chat=?2 AND r.text=?3 AND r.sender=?4
                       AND NOT EXISTS(SELECT 1 FROM sent_links WHERE record_seq=r.seq)
                       AND NOT EXISTS(SELECT 1 FROM decision_links l JOIN deliveries d
                           ON l.request_id=d.id WHERE l.record_seq=r.seq)
                       AND NOT EXISTS(SELECT 1 FROM direct_inbounds WHERE record_seq=r.seq))",
                    params![seq,chat,body,sender],|r|r.get::<_,bool>(0))?;
                if !eligible{return Ok(None);}
                seq
            } else {
                tx.execute("INSERT INTO records(chat,at,kind,text,sender) VALUES(?1,?2,'received',?3,?4)",
                    params![chat,ts,body,sender])?;
                tx.last_insert_rowid()
            };
            tx.execute("INSERT INTO direct_inbounds(proof,request_id,record_seq,at) VALUES(?1,?2,?3,?4)",
                params![proof,id,seq,ts])?;
            tx.commit()?;
            Ok(Some(counts))
        }).await
    }

    /// A single desktop reservation is the irreversible boundary even when
    /// the driver subsequently reports an error. Only preflight may repeat.
    pub(crate) async fn can_retry_direct(&self, id: &str, chat: &str) -> R<bool> {
        let (id, chat) = (id.to_owned(), chat.to_owned());
        self.run(move |c| {
            c.query_row(
                "SELECT EXISTS(SELECT 1 FROM direct_inbounds b
                 JOIN decision_links l ON b.record_seq=l.record_seq AND b.request_id=l.request_id
                 JOIN decisions d ON l.decision_seq=d.seq
                 JOIN records r ON r.seq=b.record_seq AND r.chat=d.chat AND r.kind='received'
                 WHERE b.request_id=?1 AND d.chat=?2
                   AND json_extract(d.detail,'$.self_mention')=1
                   AND json_extract(d.detail,'$.lane')='direct'
                   AND json_extract(d.detail,'$.delivery')='pending'
                   AND json_extract(d.detail,'$.decision')='reply'
                   AND NOT EXISTS(SELECT 1 FROM deliveries WHERE id=?1)
                   AND NOT EXISTS(SELECT 1 FROM sent_links WHERE record_seq=b.record_seq))",
                params![id, chat],
                |r| r.get(0),
            )
        })
        .await
    }

    /// If the original question was submitted while the @ was queued, bind
    /// the additional inbound proof to its original row. Recording another
    /// question after the echo would break adjacency for the next follow-up.
    pub(crate) async fn cover_nudge(
        &self,
        chat: &str,
        prior: &str,
        id: &str,
        proof: &str,
        row: &Value,
    ) -> R<Option<String>> {
        let (chat, prior, id, proof, row) = (
            chat.to_owned(),
            prior.to_owned(),
            id.to_owned(),
            proof.to_owned(),
            row.clone(),
        );
        self.run(move|c|{
            let tx=c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let state:Option<String>=tx.query_row("SELECT state FROM deliveries WHERE id=?1 AND chat=?2",params![prior,chat],|r|r.get(0)).optional()?;
            if state.is_some(){
                let link:Option<(i64,i64)>=tx.query_row(
                   "SELECT r.seq,l.decision_seq FROM decision_links l JOIN records r ON r.seq=l.record_seq
                   WHERE l.request_id=?1 AND r.chat=?2 AND r.sender=?3 AND r.text=?4 AND r.kind='received'",
                   params![prior,chat,row["sender"].as_str(),row["parts"][0].as_str()],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
                if let Some((seq,d))=link {
                    if tx.execute("INSERT OR IGNORE INTO direct_inbounds(proof,request_id,record_seq,at) VALUES(?1,?2,?3,?4)",
                       params![proof,id,seq,now()])? ==1 {
                        tx.execute("UPDATE decisions SET detail=json_set(detail,'$.parts',json(?2),'$.nudge_covered',json('true')) WHERE seq=?1",
                            params![d,row["parts"].to_string()])?;
                    }
                }
            }
            tx.commit()?;
            Ok(state)
        }).await
    }
    pub(crate) async fn delivery_state(&self, id: &str) -> R<Option<String>> {
        let id = id.to_owned();
        self.run(move |c| {
            c.query_row("SELECT state FROM deliveries WHERE id=?1", [id], |r| {
                r.get(0)
            })
            .optional()
        })
        .await
    }

    pub(crate) async fn record_retry(&self, id: &str, attempt: u64, reason: &'static str) -> R<()> {
        let id = id.to_owned();
        self.run(move|c|{
            c.execute("UPDATE decisions SET detail=json_set(detail,'$.direct_retries',?2,'$.delivery_reason',?3)
                WHERE seq IN (SELECT decision_seq FROM decision_links WHERE request_id=?1)
                AND NOT EXISTS(SELECT 1 FROM deliveries WHERE id=?1)",
                params![id,attempt,reason])?;
            Ok(())
        }).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const ROOM: &str = "周末摄影社";
    const ASK: &str = "@云雀 这是什么花？";
    const WHO: &str = "小霖";
    const ID: &str = "test-direct-request-1";
    async fn incoming(s: &Store, proof: &str, id: &str) -> bool {
        s.receive_direct(ROOM, WHO, ASK, proof.into(), id, None)
            .await
            .unwrap()
            .is_some()
    }
    async fn register(s: &Store) {
        assert!(incoming(s, "turn-1", ID).await);
        s.log_decision(
            ROOM.into(),
            json!({"self_mention":true,"message":ASK,"sender":WHO,
            "request_id":ID,"lane":"direct","decision":"reply","delivery":"pending"}),
        )
        .await
        .unwrap();
    }
    #[tokio::test]
    async fn one_atomic_claim_for_two_readers_and_no_replay_after_restart() {
        let dir = tempfile::tempdir().unwrap();
        let s = Store::init(dir.path().into()).unwrap();
        let (a, b) = tokio::join!(
            incoming(&s, "same", "first"),
            incoming(&s, "same", "second")
        );
        assert_ne!(a, b);
        assert_eq!(s.summary().await.unwrap()["received"], 1);
        let other = Store::init(dir.path().into()).unwrap();
        assert!(!incoming(&other, "same", "other-source").await);
        assert!(incoming(&other, "new-after-echo", "other-trigger").await);
        assert_eq!(s.summary().await.unwrap()["received"], 2);
    }
    #[tokio::test]
    async fn nudge_in_flight_uses_one_confirmed_reply_and_no_late_inbound() {
        let dir = tempfile::tempdir().unwrap();
        let s = Store::init(dir.path().into()).unwrap();
        register(&s).await;
        let row = json!({"sender":WHO,"parts":[ASK,"@云雀"]});
        assert_eq!(
            s.cover_nudge(ROOM, ID, "nudge", "proof2", &row)
                .await
                .unwrap(),
            None
        );
        s.reserve_lane(ID.into(), ROOM.into(), "像木槿", "auto", "direct")
            .await
            .unwrap();
        s.finish(ID.into(), "confirmed", "像木槿".into())
            .await
            .unwrap();
        assert_eq!(
            s.cover_nudge(ROOM, ID, "nudge", "proof2", &row)
                .await
                .unwrap()
                .as_deref(),
            Some("confirmed")
        );
        let s = Store::init(dir.path().into()).unwrap();
        assert!(!incoming(&s, "proof2", "other-id").await);
        let items = s.recent(ROOM.into(), "".into(), 30).await.unwrap();
        assert_eq!(items["items"].as_array().unwrap().len(), 2);
        assert_eq!(items["items"][0]["reply_to"], items["items"][1]["id"]);
        assert_eq!(items["items"][1]["parts"], row["parts"]);
    }
    #[tokio::test]
    async fn any_keyboard_reservation_prevents_retry_even_on_error_or_restart() {
        for state in ["pending", "confirmed", "uncertain", "failed"] {
            let dir = tempfile::tempdir().unwrap();
            let s = Store::init(dir.path().into()).unwrap();
            register(&s).await;
            assert!(!s.can_retry_direct(ID, "异群").await.unwrap());
            assert!(s.can_retry_direct(ID, ROOM).await.unwrap());
            s.record_retry(ID, 1, "等待重新核验").await.unwrap();
            s.reserve_lane(ID.into(), ROOM.into(), "看起来像木槿", "auto", "direct")
                .await
                .unwrap();
            assert!(!s.can_retry_direct(ID, ROOM).await.unwrap());
            if state != "pending" {
                s.finish(ID.into(), state, "看起来像木槿".into())
                    .await
                    .unwrap();
            }
            let restored = Store::init(dir.path().into()).unwrap();
            assert!(!restored.can_retry_direct(ID, ROOM).await.unwrap());
            assert!(!incoming(&restored, "turn-1", "late-photo").await);
            assert!(!incoming(&restored, "changed-proof", ID).await);
            assert_eq!(
                restored.delivery_state(ID).await.unwrap().unwrap(),
                if state == "pending" {
                    "uncertain"
                } else {
                    state
                }
            );
            let d = restored.decisions(ROOM.into()).await.unwrap();
            assert_eq!(d["items"].as_array().unwrap().len(), 1);
            assert_eq!(d["items"][0]["direct_retries"], 1);
            let summary = restored.summary().await.unwrap();
            assert_eq!(summary["received"], 1);
            assert_eq!(summary["sent"], if state == "confirmed" { 1 } else { 0 });
        }
    }

    #[tokio::test]
    async fn only_the_pending_decision_can_retry_a_preflight() {
        let dir = tempfile::tempdir().unwrap();
        let s = Store::init(dir.path().into()).unwrap();
        register(&s).await;
        assert!(s.can_retry_direct(ID, ROOM).await.unwrap());
        s.mark_decision(ID, "cancelled").await.unwrap();
        assert!(!s.can_retry_direct(ID, ROOM).await.unwrap());
        let recorded = s.recent(ROOM.into(), "".into(), 1).await.unwrap()["items"][0]["id"]
            .as_i64()
            .unwrap();
        assert!(s
            .receive_direct(
                ROOM,
                WHO,
                ASK,
                "replacement".into(),
                "replacement",
                Some(recorded)
            )
            .await
            .unwrap()
            .is_none());
    }

    #[tokio::test]
    async fn failed_native_menu_keeps_the_specific_reason_without_enabling_resend() {
        let dir = tempfile::tempdir().unwrap();
        let s = Store::init(dir.path().into()).unwrap();
        register(&s).await;
        s.reserve_lane(ID.into(), ROOM.into(), "这就看", "auto", "direct")
            .await
            .unwrap();
        let reason = crate::desktop::quote_failure("微信未弹出引用菜单，未输入或发送消息").unwrap();
        s.finish_bound(ID.into(), "failed", "这就看".into(), None, Some(reason))
            .await
            .unwrap();
        let reopened = Store::init(dir.path().into()).unwrap();
        let d = reopened.decisions(ROOM.into()).await.unwrap();
        assert_eq!(d["items"][0]["delivery"], "failed");
        assert_eq!(d["items"][0]["delivery_reason"], reason);
        assert!(!reopened.can_retry_direct(ID, ROOM).await.unwrap());
        assert_eq!(reopened.summary().await.unwrap()["sent"], 0);
        assert!(crate::desktop::quote_failure("不应记录的聊天原文").is_none());
    }

    #[tokio::test]
    async fn manual_native_quote_while_waiting_consumes_the_trigger() {
        let dir = tempfile::tempdir().unwrap();
        let s = Store::init(dir.path().into()).unwrap();
        register(&s).await;
        assert!(s.can_retry_direct(ID, ROOM).await.unwrap());
        s.reserve("manual".into(), ROOM.into(), "我来看看", "manual")
            .await
            .unwrap();
        s.finish_bound(
            "manual".into(),
            "confirmed",
            "我来看看".into(),
            Some(crate::desktop::Quote {
                sender: WHO.into(),
                text: ASK.into(),
            }),
            None,
        )
        .await
        .unwrap();
        assert!(!s.can_retry_direct(ID, ROOM).await.unwrap());
        assert!(s
            .reserve_lane(ID.into(), ROOM.into(), "这里有张图", "auto", "direct")
            .await
            .is_err());
        assert_eq!(s.delivery_state(ID).await.unwrap(), None);
        assert_eq!(s.summary().await.unwrap()["sent"], 1);
    }
}
