use chrono::{FixedOffset, Utc};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{path::PathBuf, time::Duration};

#[derive(Clone)]
pub struct Store(PathBuf);

/// One snapshot before a received row is inserted. Each tuple contains the
/// elapsed seconds since confirmation, the last hour's count, and the streak.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ReplyCounts {
    pub active: (i64, i64, i64),
    pub passive: (i64, i64, i64),
}
impl ReplyCounts {
    fn read(c: &Connection, chat: &str, ts: i64) -> rusqlite::Result<Self> {
        let mut result = Self {
            active: (ts, 0, 0),
            passive: (ts, 0, 0),
        };
        let mut by_lane = c.prepare(
            "SELECT COALESCE(l.lane,'active'),MAX(d.at),COUNT(*) FILTER (WHERE d.at>?2-3600)
             FROM deliveries d LEFT JOIN response_lane l ON d.id=l.id
             WHERE d.chat=?1 AND d.mode='auto' AND d.state='confirmed' AND d.at>=?2-86400
             GROUP BY COALESCE(l.lane,'active')",
        )?;
        let mut rows = by_lane.query(params![chat, ts])?;
        while let Some(row) = rows.next()? {
            let counts = (ts - row.get::<_, i64>(1)?, row.get(2)?, 0);
            match row.get::<_, String>(0)?.as_str() {
                "active" => result.active = counts,
                "passive" => result.passive = counts,
                _ => {}
            }
        }
        // A skipped inbound message ends the streak. An answered message in
        // another lane keeps continuity but does not spend this lane's budget.
        let mut history=c.prepare(
            "SELECT kind,at,l.lane FROM records r LEFT JOIN record_lane l ON l.seq=r.seq
             WHERE chat=?1 AND at>=?2 AND kind IN ('sent','received') ORDER BY r.seq DESC LIMIT 8000")?;
        let mut records = history.query(params![chat, ts - 86400])?;
        let (mut unanswered, mut previous) = (true, ts);
        while let Some(row) = records.next()? {
            let at = row.get::<_, i64>(1)?;
            if previous - at > 300 {
                break;
            }
            if row.get::<_, String>(0)? == "received" {
                if unanswered {
                    break;
                }
                unanswered = true;
            } else {
                unanswered = false;
                match row.get::<_, Option<String>>(2)?.as_deref() {
                    Some("active") => result.active.2 += 1,
                    Some("passive") => result.passive.2 += 1,
                    _ => {}
                }
            }
            previous = at;
        }
        Ok(result)
    }
}
type R<T> = Result<T, String>;
fn db_err(_: rusqlite::Error) -> String {
    "工作台记录不可用，请检查存储空间与权限".into()
}
fn now() -> i64 {
    Utc::now().timestamp()
}
fn stamp(n: i64) -> String {
    chrono::DateTime::from_timestamp(n, 0)
        .unwrap_or_default()
        .with_timezone(&FixedOffset::east_opt(28800).unwrap())
        .to_rfc3339()
}
pub fn hash(data: &str) -> String {
    format!("{:x}", Sha256::digest(data.as_bytes()))
}
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    pub mode: String,
    #[serde(default = "simple_strategy")]
    pub strategy: String,
    #[serde(default)]
    pub chat: String,
    #[serde(default)]
    pub self_name: String,
    #[serde(default)]
    pub policy: Value,
    // Empty explicitly opts into all eligible texts. An omitted field must
    // never widen a rule submitted by an older or incomplete client.
    pub trigger: String,
    #[serde(default)]
    pub instruction: String,
    pub cooldown: u64,
}
fn simple_strategy() -> String {
    "simple".into()
}
pub fn validate_policy(value: &Value) -> R<()> {
    if value.is_null() {
        return Ok(());
    }
    let data = value.as_object().ok_or("群策略必须为对象")?;
    for (key, v) in data {
        let valid = match key.as_str() {
            "mode" => matches!(v.as_str(), Some("quiet" | "normal" | "active" | "wild")),
            "semantic" | "topic_check" | "address_check" | "time_decay" | "dynamic_delay" => {
                v.is_boolean()
            }
            "ask_back_pct" | "emoji_pct" | "humor_pct" | "casual_pct" | "continue_pct"
            | "brief_pct" | "familiarity" => v.as_u64().is_some_and(|n| n <= 100),
            "typing_ms_per_char" => v.as_u64().is_some_and(|n| n <= 1000),
            "decay_strong_seconds"
            | "decay_recent_seconds"
            | "decay_weak_seconds"
            | "decay_reset_seconds" => v.as_u64().is_some_and(|n| (1..=86400).contains(&n)),
            "reply_length" => matches!(v.as_str(), Some("short" | "balanced" | "detailed")),
            "member_familiarity" => v.as_object().is_some_and(|obj| {
                obj.len() <= 300
                    && obj.iter().all(|(k, n)| {
                        !k.trim().is_empty()
                            && k.trim() == k
                            && k.chars().count() <= 128
                            && !k.chars().any(char::is_control)
                            && n.as_u64().is_some_and(|x| x <= 100)
                    })
            }),
            "persona_text" => v
                .as_str()
                .is_some_and(|t| t.chars().count() <= 2000 && !t.contains('\0')),
            "persona_id" => v
                .as_str()
                .is_some_and(|t| t.chars().count() <= 256 && !t.chars().any(char::is_control)),
            "threshold" | "semantic_low" | "semantic_high" | "semantic_confidence_pct" => {
                v.as_u64().is_some_and(|n| n <= 100)
            }
            "min_interval_seconds" | "passive_min_interval_seconds" => {
                v.as_u64().is_some_and(|n| n <= 86400)
            }
            "hourly_limit" | "streak_limit" | "passive_hourly_limit" | "passive_streak_limit" => {
                v.as_u64().is_some_and(|n| n <= 1000)
            }
            "send_delay_min_seconds" | "send_delay_max_seconds" => {
                v.as_f64().is_some_and(|n| (0.0..=120.0).contains(&n))
            }
            "instruction" => v.as_str().is_some_and(|t| t.chars().count() <= 1200),
            "followup_seconds" => v.as_u64().is_some_and(|n| n <= 3600),
            _ => false,
        };
        if !valid {
            return Err("群策略字段或取值无效".into());
        }
    }
    let windows = [
        ("decay_strong_seconds", 30),
        ("decay_recent_seconds", 120),
        ("decay_weak_seconds", 600),
        ("decay_reset_seconds", 1800),
    ]
    .map(|(key, n)| value[key].as_u64().unwrap_or(n));
    if windows.windows(2).any(|w| w[0] >= w[1]) {
        return Err("四个衰减时间应逐级递增".into());
    }
    if value["semantic_low"].as_u64().unwrap_or(20) > value["semantic_high"].as_u64().unwrap_or(64)
    {
        return Err("语义判断分数范围不正确".into());
    }
    if let (Some(a), Some(b)) = (
        value["send_delay_min_seconds"].as_f64(),
        value["send_delay_max_seconds"].as_f64(),
    ) {
        if a > b {
            return Err("最短延时不能超过最长延时".into());
        }
    }
    Ok(())
}
impl Rule {
    pub fn validate(&self) -> R<()> {
        validate_policy(&self.policy)?;
        if !matches!(self.strategy.as_str(), "simple" | "persona") {
            return Err("请选择接话策略".into());
        }
        if !matches!(self.mode.as_str(), "off" | "draft" | "auto") {
            return Err("请选择接话模式".into());
        }
        if self.self_name.chars().count() > 64
            || self.self_name.trim() != self.self_name
            || self.self_name.contains(['@', '＠'])
            || self.self_name.chars().any(char::is_control)
            || matches!(self.self_name.as_str(), "所有人" | "全体成员" | "全体")
        {
            return Err("请填写本群的完整昵称，无需 @ 符号".into());
        }
        if self.mode != "off"
            && (self.chat.trim().is_empty()
                || self.chat.trim() != self.chat
                || self.chat.chars().any(char::is_control)
                || self.chat.chars().count() > 128
                || self.instruction.chars().count() > 1200
                || (self.strategy == "simple"
                    && ((!self.trigger.is_empty() && self.trigger.chars().count() < 2)
                        || self.trigger.chars().any(char::is_control)
                        || self.trigger.trim() != self.trigger
                        || self.trigger.chars().count() > 32
                        || !(30..=3600).contains(&self.cooldown))))
        {
            return Err(
                "请选择当前群，设置 2–32 字的触发词或选择无需触发词，冷却时间为 30–3600 秒".into(),
            );
        }
        Ok(())
    }
}
fn default_rule() -> Rule {
    Rule {
        mode: "off".into(),
        strategy: "persona".into(),
        trigger: "小助手".into(),
        cooldown: 120,
        ..Default::default()
    }
}
impl Store {
    pub fn init(dir: PathBuf) -> R<Self> {
        std::fs::create_dir_all(&dir).map_err(|_| "无法创建工作台目录")?;
        let db = Self(dir.join("workspace.sqlite3"));
        let conn = db.open()?;
        conn.execute_batch("PRAGMA journal_mode=WAL;
 CREATE TABLE IF NOT EXISTS deliveries(id TEXT PRIMARY KEY, chat TEXT NOT NULL, fingerprint TEXT NOT NULL, state TEXT NOT NULL, at INTEGER NOT NULL, mode TEXT NOT NULL);
 CREATE INDEX IF NOT EXISTS delivery_recent ON deliveries(chat,fingerprint,at);
 CREATE TABLE IF NOT EXISTS records(seq INTEGER PRIMARY KEY, chat TEXT NOT NULL, at INTEGER NOT NULL, kind TEXT NOT NULL, text TEXT NOT NULL);
 CREATE INDEX IF NOT EXISTS records_history ON records(chat,seq);
 CREATE INDEX IF NOT EXISTS records_at ON records(at);
 CREATE INDEX IF NOT EXISTS delivery_time ON deliveries(at);
 CREATE INDEX IF NOT EXISTS delivery_chat_time ON deliveries(chat,at);
 CREATE TABLE IF NOT EXISTS record_lane(seq INTEGER PRIMARY KEY,lane TEXT NOT NULL);
 CREATE TABLE IF NOT EXISTS response_lane(id TEXT PRIMARY KEY, lane TEXT NOT NULL);
 CREATE TABLE IF NOT EXISTS decisions(seq INTEGER PRIMARY KEY,chat TEXT NOT NULL,at INTEGER NOT NULL,detail TEXT NOT NULL);
 CREATE INDEX IF NOT EXISTS decisions_chat ON decisions(chat,seq);
 CREATE TABLE IF NOT EXISTS simple_cooldown(chat TEXT PRIMARY KEY,at INTEGER NOT NULL);
 CREATE TABLE IF NOT EXISTS config(k TEXT PRIMARY KEY,v TEXT NOT NULL);
 UPDATE deliveries SET state='uncertain' WHERE state='pending';").map_err(db_err)?;
        if !conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_table_info('records') WHERE name='sender')",
                [],
                |r| r.get::<_, bool>(0),
            )
            .map_err(db_err)?
        {
            conn.execute_batch("ALTER TABLE records ADD COLUMN sender TEXT NOT NULL DEFAULT ''")
                .map_err(db_err)?;
        }
        conn.execute("DELETE FROM records WHERE at<?1", [now() - 30 * 86400])
            .map_err(db_err)?;
        Ok(db)
    }
    fn open(&self) -> R<Connection> {
        let c = Connection::open(&self.0).map_err(db_err)?;
        c.busy_timeout(Duration::from_secs(2)).map_err(db_err)?;
        Ok(c)
    }
    async fn run<T: Send + 'static>(
        &self,
        job: impl FnOnce(&mut Connection) -> rusqlite::Result<T> + Send + 'static,
    ) -> R<T> {
        let store = self.clone();
        tokio::task::spawn_blocking(move || {
            let mut conn = store.open()?;
            job(&mut conn).map_err(db_err)
        })
        .await
        .map_err(|_| "工作台存储任务中断")?
    }
    // config.rule is kept as the v0.6 fallback. All writes go through the
    // workspace write lock and replace both keys atomically for rollbacks.
    pub async fn rules(&self) -> R<Vec<Rule>> {
        let raw: Option<(String, String)> = self
            .run(|c| {
                c.query_row(
                    "SELECT k,v FROM config WHERE k IN ('rules','rule') ORDER BY k DESC LIMIT 1",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
            })
            .await?;
        let rules: Vec<Rule> = match raw {
            Some((k, v)) if k == "rules" => {
                serde_json::from_str(&v).map_err(|_| "群规则格式错误")?
            }
            Some((_, v)) => vec![serde_json::from_str(&v).map_err(|_| "接话规则格式错误")?],
            None => vec![],
        };
        let mut names = std::collections::HashSet::new();
        for rule in &rules {
            rule.validate()?;
            if !names.insert(&rule.chat) {
                return Err("发现重复的群规则，请检查配置".into());
            }
        }
        Ok(rules)
    }
    pub async fn rule(&self) -> R<Rule> {
        Ok(self
            .rules()
            .await?
            .into_iter()
            .next()
            .unwrap_or_else(default_rule))
    }
    pub async fn for_chat(&self, chat: &str) -> R<Option<Rule>> {
        Ok(self.rules().await?.into_iter().find(|r| r.chat == chat))
    }
    pub async fn save(&self, rule: &Rule) -> R<()> {
        rule.validate()?;
        let mut rules = self.rules().await?;
        if rule.chat.is_empty() && rules.iter().any(|r| !r.chat.is_empty()) {
            return Err("请选择要修改的群".into());
        }
        rules.retain(|r| !r.chat.is_empty() && r.chat != rule.chat);
        rules.insert(0, rule.clone());
        self.save_rules(&rules).await
    }
    pub async fn save_rules(&self, rules: &[Rule]) -> R<()> {
        for r in rules {
            r.validate()?;
        }
        let text = json!(rules).to_string();
        let mut legacy = rules.first().cloned().unwrap_or_else(default_rule);
        if rules.len() > 1 {
            legacy.mode = "off".into();
        }
        let mut old = json!(legacy);
        old.as_object_mut().unwrap().remove("policy");
        let previous = old.to_string();
        self.run(move |c| {
            c.execute(
                "INSERT OR REPLACE INTO config(k,v) VALUES ('rule',?1),('rules',?2)",
                params![previous, text],
            )
        })
        .await
        .map(|_| ())
    }
    // Reserve before the first desktop write. A crashed or timed-out send is never replayed.
    #[cfg(test)]
    pub async fn reserve(&self, id: String, chat: String, body: &str, mode: &'static str) -> R<()> {
        self.reserve_lane(id, chat, body, mode, "active").await
    }
    pub async fn reserve_lane(
        &self,
        id: String,
        chat: String,
        body: &str,
        mode: &'static str,
        lane: &str,
    ) -> R<()> {
        let lane = match lane {
            "passive" => "passive",
            "direct" => "direct",
            _ => "active",
        };
        let fp = hash(body);
        let permitted = self
            .run(move |c| {
                let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
                let inserted = tx.execute(
                    "INSERT OR IGNORE INTO deliveries
                 SELECT ?1,?2,?3,'pending',?4,?5 WHERE NOT EXISTS (
                  SELECT 1 FROM deliveries WHERE chat=?2 AND fingerprint=?3
                   AND (at>?4-90 OR state IN ('pending','uncertain')))",
                    params![id, chat, fp, now(), mode],
                )?;
                if inserted > 0 && mode == "auto" {
                    tx.execute(
                        "INSERT INTO response_lane(id,lane) VALUES(?1,?2)",
                        params![id, lane],
                    )?;
                }
                tx.commit()?;
                Ok(inserted > 0)
            })
            .await?;
        if permitted {
            Ok(())
        } else {
            Err("重复操作或上次发送结果未确认，请先检查原群".into())
        }
    }
    pub async fn finish(&self, id: String, state: &'static str, body: String) -> R<()> {
        self.run(move |c| {
            let tx = c.transaction()?;
            let changed = tx.execute(
                "UPDATE deliveries SET state=?2,at=CASE WHEN ?2='confirmed' THEN ?3 ELSE at END WHERE id=?1 AND state='pending'",
                params![id, state, now()],
            )?;
            if changed != 1 {
                return Err(rusqlite::Error::QueryReturnedNoRows);
            }
            if state == "confirmed" {
                tx.execute(
                    "INSERT INTO records(chat,at,kind,text)
                     SELECT chat,at,'sent',?2 FROM deliveries WHERE id=?1",
                    params![id, body],
                )?;
                let seq=tx.last_insert_rowid();
                tx.execute("INSERT OR REPLACE INTO record_lane(seq,lane) SELECT ?1,COALESCE(l.lane,d.mode)
                    FROM deliveries d LEFT JOIN response_lane l ON l.id=d.id WHERE d.id=?2",params![seq,id])?;
            }
            tx.commit()
        })
        .await
    }
    pub async fn note(&self, chat: String, kind: &'static str, body: String) -> R<()> {
        self.note_from(chat, kind, body, String::new()).await
    }
    pub async fn note_from(
        &self,
        chat: String,
        kind: &'static str,
        body: String,
        sender: String,
    ) -> R<()> {
        self.run(move |c| {
            c.execute(
                "INSERT INTO records(chat,at,kind,text,sender) VALUES(?1,?2,?3,?4,?5)",
                params![chat, now(), kind, body, sender],
            )
        })
        .await
        .map(|_| ())
    }
    pub async fn prune(&self) -> R<usize> {
        self.run(|c| {
            c.execute(
                "DELETE FROM record_lane WHERE seq IN (SELECT seq FROM records WHERE at<?1)",
                [now() - 30 * 86400],
            )?;
            c.execute("DELETE FROM decisions WHERE at<?1", [now() - 30 * 86400])?;
            c.execute("DELETE FROM records WHERE at<?1", [now() - 30 * 86400])
        })
        .await
    }
    pub async fn claim_simple(&self, chat: String, seconds: u64) -> R<bool> {
        self.run(move |c| {
            let ts = now();
            c.execute(
                "INSERT INTO simple_cooldown(chat,at) VALUES (?1,?2)
             ON CONFLICT(chat) DO UPDATE SET at=excluded.at WHERE simple_cooldown.at<=?3",
                params![chat, ts, ts - seconds as i64],
            )
            .map(|n| n == 1)
        })
        .await
    }
    pub async fn log_decision(&self, chat: String, detail: Value) -> R<()> {
        self.run(move |c| {
            c.execute(
                "INSERT INTO decisions(chat,at,detail) VALUES(?1,?2,?3)",
                params![chat, now(), detail.to_string()],
            )?;
            Ok(())
        })
        .await
    }
    pub async fn decisions(&self, chat: String) -> R<Value> {
        self.run(move |c| {
            let mut stmt = c.prepare(
                "SELECT detail FROM decisions WHERE chat=?1 AND at>=?2 ORDER BY seq DESC LIMIT 60",
            )?;
            let mut items = Vec::new();
            for row in stmt.query_map(params![chat, now() - 30 * 86400], |row| {
                row.get::<_, String>(0)
            })? {
                if let Ok(v) = serde_json::from_str::<Value>(&row?) {
                    items.push(v);
                }
            }
            Ok(json!({"items":items}))
        })
        .await
    }
    /// Capture both limits at precisely the same point, before the new
    /// question itself would look like a previously unanswered message.
    /// Explicit rechecks pass None since the received row already exists.
    pub(crate) async fn receive(
        &self,
        chat: String,
        message: Option<(String, String)>,
    ) -> R<ReplyCounts> {
        self.run(move |c| {
            let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let ts = now();
            let counts = ReplyCounts::read(&tx, &chat, ts)?;
            if let Some((body, sender)) = message {
                tx.execute(
                    "INSERT INTO records(chat,at,kind,text,sender) VALUES(?1,?2,'received',?3,?4)",
                    params![chat, ts, body, sender],
                )?;
            }
            tx.commit()?;
            Ok(counts)
        })
        .await
    }
    pub async fn recent(&self, chat: String, q: String, limit: usize) -> R<Value> {
        self.run(move |c| {
            let mut st = c.prepare(
                "SELECT seq,chat,at,kind,text,sender FROM records
                 WHERE (?1='' OR chat=?1) AND (?2='' OR instr(text,?2))
                 ORDER BY seq DESC LIMIT ?3",
            )?;
            let items = st.query_map(params![chat,q,limit.clamp(1,300)], |r| {
                Ok(json!({
                    "id":r.get::<_,i64>(0)?, "chat":r.get::<_,String>(1)?,
                    "time":stamp(r.get(2)?), "kind":r.get::<_,String>(3)?, "text":r.get::<_,String>(4)?,
                    "sender":r.get::<_,String>(5)?
                }))
            })?.collect::<Result<Vec<_>,_>>()?;
            Ok(json!({"items":items}))
        }).await
    }
    pub async fn summary(&self) -> R<Value> {
        self.run(move |c| {
            let start = (now()+28800).div_euclid(86400)*86400-28800;
            let mut st = c.prepare("SELECT id,chat,at,state,mode FROM deliveries ORDER BY at DESC,rowid DESC LIMIT 50")?;
            let items = st.query_map([], |r| {
                Ok(json!({
                    "id":r.get::<_,String>(0)?, "chat":r.get::<_,String>(1)?, "time":stamp(r.get(2)?),
                    "state":r.get::<_,String>(3)?, "mode":r.get::<_,String>(4)?
                }))
            })?.collect::<Result<Vec<_>,_>>()?;
            let counts = c.query_row(
                "SELECT COUNT(*) FILTER (WHERE kind='sent'), COUNT(*) FILTER (WHERE kind='received'),
                 COUNT(*) FILTER (WHERE kind='draft') FROM records WHERE at>=?1 AND at<?1+86400",
                [start], |r| Ok((r.get::<_,u64>(0)?,r.get::<_,u64>(1)?,r.get::<_,u64>(2)?)),
            )?;
            let mut hourly=[0u32;24];
            let mut hours=c.prepare(
                "SELECT (at-?1)/3600,COUNT(*) FROM records WHERE at>=?1 AND at<?1+86400
                 AND kind IN ('received','sent') GROUP BY 1",
            )?;
            for row in hours.query_map([start],|r|Ok((r.get::<_,usize>(0)?,r.get::<_,u32>(1)?)))? {
                let (i,n) = row?;
                hourly[i] = n;
            }
            Ok(json!({"items":items,"sent":counts.0,"received":counts.1,"drafts":counts.2,"hourly":hourly}))
        }).await
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ordinary_text_requires_an_explicit_empty_trigger() {
        let mut data = json!({"mode":"auto","chat":"示例群","cooldown":120});
        assert!(serde_json::from_value::<Rule>(data.clone()).is_err());
        for (value, ok) in [
            ("", true),
            (" ", false),
            ("一", false),
            ("甲\n乙", false),
            ("助手", true),
        ] {
            data["trigger"] = json!(value);
            let rule: Rule = serde_json::from_value(data.clone()).unwrap();
            assert_eq!(rule.validate().is_ok(), ok);
        }
    }
    #[tokio::test]
    async fn remembered_sender_and_confirmed_automatic_frequency_survive_restart() {
        let d = tempfile::tempdir().unwrap();
        let s = Store::init(d.path().into()).unwrap();
        let chat = "模拟群";
        s.note_from(chat.into(), "received", "a".into(), "成员".into())
            .await
            .unwrap();
        s.reserve("once".into(), chat.into(), "b", "auto")
            .await
            .unwrap();
        s.finish("once".into(), "confirmed", "b".into())
            .await
            .unwrap();
        s.note(chat.into(), "draft", "c".into()).await.unwrap();
        let s = Store::init(d.path().into()).unwrap();
        let (_, hourly, streak) = s.receive(chat.into(), None).await.unwrap().active;
        assert_eq!((hourly, streak), (1, 1));
        assert_eq!(
            s.recent(chat.into(), "a".into(), 10).await.unwrap()["items"][0]["sender"],
            "成员"
        );
        s.open()
            .unwrap()
            .execute("UPDATE records SET at=at-301", [])
            .unwrap();
        assert_eq!(s.receive(chat.into(), None).await.unwrap().active.2, 0);
        s.open()
            .unwrap()
            .execute("UPDATE records SET at=at+301", [])
            .unwrap();
        s.note(chat.into(), "received", "d".into()).await.unwrap();
        assert_eq!(s.receive(chat.into(), None).await.unwrap().active.2, 0);
        assert_eq!(s.receive("别群".into(), None).await.unwrap().active.1, 0);
    }
    #[tokio::test]
    async fn lane_limits_and_decisions_are_independent_after_restart() {
        let d = tempfile::tempdir().unwrap();
        let s = Store::init(d.path().into()).unwrap();
        for (i, lane) in ["direct", "passive", "active", "passive"]
            .into_iter()
            .enumerate()
        {
            let id = format!("id-{i}");
            s.note("甲".into(), "received", "问题".into())
                .await
                .unwrap();
            s.reserve_lane(id.clone(), "甲".into(), &id, "auto", lane)
                .await
                .unwrap();
            s.finish(id.clone(), "confirmed", id).await.unwrap();
        }
        s.log_decision("甲".into(), json!({"lane":"passive"}))
            .await
            .unwrap();
        let s = Store::init(d.path().into()).unwrap();
        let (_, hourly, streak) = s.receive("甲".into(), None).await.unwrap().passive;
        assert_eq!((hourly, streak), (2, 2));
        assert_eq!(s.receive("甲".into(), None).await.unwrap().active.1, 1);
        assert_eq!(
            s.decisions("甲".into()).await.unwrap()["items"][0]["lane"],
            "passive"
        );
        assert_eq!(s.decisions("乙".into()).await.unwrap()["items"], json!([]));
    }
    #[tokio::test]
    async fn only_confirmed_automatic_deliveries_consume_lane_capacity() {
        let d = tempfile::tempdir().unwrap();
        let s = Store::init(d.path().into()).unwrap();
        for (i, (mode, lane, state)) in [
            ("manual", "active", "confirmed"),
            ("auto", "passive", "pending"),
            ("auto", "active", "uncertain"),
            ("auto", "passive", "failed"),
            ("auto", "direct", "confirmed"),
        ]
        .into_iter()
        .enumerate()
        {
            let id = format!("sample-{i}");
            s.reserve_lane(id.clone(), "群".into(), &id, mode, lane)
                .await
                .unwrap();
            if state != "pending" {
                s.finish(id.clone(), state, id).await.unwrap();
            }
        }
        let counts = s.receive("群".into(), None).await.unwrap();
        for (elapsed, hourly, streak) in [counts.active, counts.passive] {
            assert!(elapsed > 86400);
            assert_eq!((hourly, streak), (0, 0));
        }
        s.open()
            .unwrap()
            .execute("UPDATE deliveries SET at=at-4000 WHERE id='sample-1'", [])
            .unwrap();
        s.finish("sample-1".into(), "confirmed", "sample-1".into())
            .await
            .unwrap();
        let counts = s.receive("群".into(), None).await.unwrap();
        assert_eq!((counts.passive.1, counts.passive.2), (1, 1));
        assert_eq!((counts.active.1, counts.active.2), (0, 0));
    }
    #[tokio::test]
    async fn simple_cooldown_is_local_and_durable() {
        let d = tempfile::tempdir().unwrap();
        let s = Store::init(d.path().into()).unwrap();
        assert!(s.claim_simple("甲".into(), 120).await.unwrap());
        let s = Store::init(d.path().into()).unwrap();
        assert!(!s.claim_simple("甲".into(), 120).await.unwrap());
        assert!(s.claim_simple("乙".into(), 120).await.unwrap());
        s.open()
            .unwrap()
            .execute("UPDATE simple_cooldown SET at=at-121", [])
            .unwrap();
        assert!(s.claim_simple("甲".into(), 120).await.unwrap());
    }
    #[tokio::test]
    async fn reserve_once_and_recover() {
        let d = tempfile::tempdir().unwrap();
        let s = Store::init(d.path().into()).unwrap();
        let a = || s.reserve("id1".into(), "group".into(), "abc", "manual");
        let (x, y) = tokio::join!(a(), a());
        assert_ne!(x.is_ok(), y.is_ok());
        let s = Store::init(d.path().into()).unwrap();
        assert_eq!(s.summary().await.unwrap()["items"][0]["state"], "uncertain");
        assert!(s
            .reserve("id2".into(), "group".into(), "abc", "manual")
            .await
            .is_err());
    }
    #[tokio::test]
    async fn retention_preserves_delivery_receipts() {
        let d = tempfile::tempdir().unwrap();
        let s = Store::init(d.path().into()).unwrap();
        s.reserve("receipt".into(), "group".into(), "hello", "manual")
            .await
            .unwrap();
        s.finish("receipt".into(), "confirmed", "hello".into())
            .await
            .unwrap();
        assert!(s
            .finish("receipt".into(), "confirmed", "hello".into())
            .await
            .is_err());
        s.open()
            .unwrap()
            .execute("UPDATE records SET at=1", [])
            .unwrap();
        assert_eq!(s.prune().await.unwrap(), 1);
        assert_eq!(s.summary().await.unwrap()["items"][0]["state"], "confirmed");
        assert_eq!(
            s.recent("".into(), "".into(), 20).await.unwrap()["items"],
            json!([])
        );
    }
    #[tokio::test]
    async fn migrate_old_rule_preserve_overrides_and_reopen() {
        let d = tempfile::tempdir().unwrap();
        let s = Store::init(d.path().into()).unwrap();
        let old = json!({"mode":"auto","strategy":"persona","chat":"甲","trigger":"","self_name":"昵称","cooldown":120});
        s.open()
            .unwrap()
            .execute(
                "INSERT INTO config(k,v) VALUES('rule',?1)",
                [old.to_string()],
            )
            .unwrap();
        let mut r = s.rule().await.unwrap();
        assert_eq!(r.self_name, "昵称");
        r.chat = "乙".into();
        r.policy = json!({"semantic":true,"followup_seconds":120,"threshold":60});
        s.save(&r).await.unwrap();
        let s = Store::init(d.path().into()).unwrap();
        assert_eq!(s.rules().await.unwrap().len(), 2);
        assert_eq!(s.for_chat("乙").await.unwrap().unwrap().policy, r.policy);
        assert!(s.for_chat("甲").await.unwrap().unwrap().policy.is_null());
        r.policy = json!({"semantic_low":56,"semantic_high":30});
        assert!(s.save(&r).await.is_err());
        assert_eq!(
            s.for_chat("乙").await.unwrap().unwrap().policy["threshold"],
            60
        );
        s.save_rules(&[]).await.unwrap();
        assert!(s.rules().await.unwrap().is_empty());
        assert_eq!(s.rule().await.unwrap().mode, "off");
    }
    #[tokio::test]
    async fn history_and_rules() {
        let d = tempfile::tempdir().unwrap();
        let s = Store::init(d.path().into()).unwrap();
        let mut r = s.rule().await.unwrap();
        assert_eq!(r.mode, "off");
        r.mode = "auto".into();
        assert!(s.save(&r).await.is_err());
        r.chat = "测试".into();
        s.save(&r).await.unwrap();
        assert_eq!(s.rule().await.unwrap().chat, "测试");
        s.note("a".into(), "draft", "中文测试".into())
            .await
            .unwrap();
        assert_eq!(
            s.recent("a".into(), "中".into(), 5).await.unwrap()["items"][0]["text"],
            "中文测试"
        );
        assert_eq!(s.summary().await.unwrap()["drafts"], 1);
    }
}
