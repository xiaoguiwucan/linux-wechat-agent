//! Explicit, operator-confirmed quote of an unanswered mention followed by
//! its recovered photo. Never schedule a historical message automatically.
//! The native quote card must still attest the sender AND the original text.
use super::*;
use rusqlite::{params, Connection};

const STALE: &str = "补收图文、作者或投递状态无法唯一核对，未发送";
fn pair(frame: &Value, rule: &Rule, q: &Quote, uid: &str, request: &str, now: i64) -> Option<i64> {
    let rows = frame["messages"].as_array()?;
    let [.., question, image] = &rows[..] else {
        return None;
    };
    let clock = text(image, "time");
    let at = crate::recovery::clock(clock, now)?;
    if frame["verified"] != true
        || frame["group"] != true
        || frame["active"] != rule.chat
        || frame["draft"] != false
        || frame["popup"] != false
        || frame["editable"] != true
        || rule.mode == "off"
        || rule.policy["recovery_enabled"] == false
        || rule.policy["image_capture"] != true
        || rule.self_name.is_empty()
        || q.sender.trim().is_empty()
        || q.sender == rule.self_name
        || matches!(q.sender.as_str(), "我" | "自己" | "Me" | "You")
        || !crate::conversation::bound_mention(&q.text, &rule.self_name)
        || !((120..=7200).contains(&(now - at)))
        || request != format!("review_{uid}")
        || question["kind"] != "text"
        || question["text"] != q.text
        || question["time"] != clock
        || question["own"] == true
        || !question["quoted_target"].is_null()
        || (!text(question, "sender").is_empty() && question["sender"] != q.sender)
        || image["kind"] != "image"
        || image["image_candidate"] != true
        || image["sender"] != q.sender
        || image["own"] == true
        || !image["quoted_target"].is_null()
        || crate::recovery::image_uid(frame, rows.len() - 1)? != uid
        || rows
            .iter()
            .filter(|r| r["kind"] == "text" && r["text"] == q.text)
            .count()
            != 1
    {
        return None;
    }
    Some(at)
}
fn unanswered(
    db: &Connection,
    chat: &str,
    uid: &str,
    who: &str,
    body: &str,
    at: i64,
) -> rusqlite::Result<bool> {
    db.query_row(
    "SELECT
      (SELECT count(*) FROM recovery_items t
        JOIN recovery_items i ON i.chat=t.chat AND i.at=t.at AND i.seq=t.seq+1
        JOIN recovery_photo_receipts p ON p.chat=i.chat AND p.at=i.at AND p.uid=i.uid AND p.sender=i.sender
        WHERE i.chat=?1 AND i.uid=?2 AND i.sender=?3 AND i.kind='image' AND i.at=?5
        AND i.evidence='preview_tail' AND i.status='recovered' AND t.body=?4 AND t.mention=1
        AND t.kind='text' AND t.status='review' AND (t.sender='' OR t.sender=i.sender))=1
    AND NOT EXISTS(SELECT 1 FROM deliveries WHERE chat=?1 AND at>=?5)
    AND NOT EXISTS(SELECT 1 FROM records WHERE chat=?1 AND at>=?5 AND kind IN ('sent','received','draft'))",
    params![chat,uid,who,body,at],|r|r.get(0))
}
pub(super) async fn verify(s: &App, frame: &Value, q: &Quote, uid: &str, request: &str) -> R<()> {
    let chat = text(frame, "active").to_owned();
    let rule = s.store.for_chat(&chat).await?.ok_or(STALE)?;
    let at = pair(
        frame,
        &rule,
        q,
        uid,
        request,
        chrono::Utc::now().timestamp(),
    )
    .ok_or(STALE)?;
    if !crate::photos::history_stored(&chat, uid, &q.sender) {
        return Err(STALE.into());
    }
    let (who, body, uid) = (q.sender.clone(), q.text.clone(), uid.to_owned());
    let ok = s
        .store
        .run(move |db| unanswered(db, &chat, &uid, &who, &body, at))
        .await?;
    if !ok {
        return Err(STALE.into());
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_review_is_bound_to_the_operator_selected_photo_and_question() {
        let now = chrono::Utc::now().timestamp();
        let time = chrono::DateTime::from_timestamp(now - 300, 0)
            .unwrap()
            .with_timezone(&chrono::FixedOffset::east_opt(8 * 3600).unwrap())
            .format("%H:%M")
            .to_string();
        let rule = Rule {
            chat: "示例群".into(),
            self_name: "橘子".into(),
            mode: "auto".into(),
            policy: json!({"image_capture":true}),
            ..Default::default()
        };
        let q = Quote {
            sender: "小蓝".into(),
            text: "@橘子 看看这个".into(),
        };
        let f = json!({"active":rule.chat,"verified":true,"group":true,"editable":true,"popup":false,"draft":false,
            "messages":[{"time":time,"text":q.text,"kind":"text","sender":""},
            {"time":time,"kind":"image","image_candidate":true,"sender":q.sender}]});
        let uid = crate::recovery::image_uid(&f, 1).unwrap();
        let req = format!("review_{uid}");
        assert!(pair(&f, &rule, &q, &uid, &req, now).is_some());
        for key in ["draft", "popup"] {
            let mut changed = f.clone();
            changed[key] = json!(true);
            assert!(pair(&changed, &rule, &q, &uid, &req, now).is_none());
        }
        for i in 0..=1 {
            let mut changed = f.clone();
            changed["messages"][i]["sender"] = json!("其他人");
            assert!(pair(&changed, &rule, &q, &uid, &req, now).is_none());
        }
        assert!(pair(&f, &rule, &q, &uid, "other", now).is_none());
        assert!(pair(&f, &rule, &q, &uid, &req, now + 8000).is_none());
    }
    #[test]
    fn a_review_requires_photo_receipt_and_no_later_delivery() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE recovery_items(seq,chat,uid,sender,at,kind,evidence,status,body,mention);
        CREATE TABLE recovery_photo_receipts(chat,uid,sender,at); CREATE TABLE records(chat,at,kind);
        CREATE TABLE deliveries(chat,at,state);
        INSERT INTO recovery_items VALUES(1,'g','a','',20,'text','unverified','review','q',1),(2,'g','b','s',20,'image','preview_tail','recovered','[图片]',0);").unwrap();
        let ok = || unanswered(&db, "g", "b", "s", "q", 20).unwrap();
        assert!(!ok());
        db.execute_batch("INSERT INTO recovery_photo_receipts VALUES('g','b','s',20);INSERT INTO deliveries VALUES('other',22,'confirmed')").unwrap();
        assert!(ok());
        db.execute_batch("INSERT INTO deliveries VALUES('g',21,'uncertain')")
            .unwrap();
        assert!(!ok());
    }
}
