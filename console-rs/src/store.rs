use chrono::{FixedOffset, Utc};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{path::PathBuf, time::Duration};
mod direct;
pub(crate) mod interest;
#[cfg(test)]
mod receipt_tests;
mod topic;

#[derive(Clone)]
pub struct Store(PathBuf);

/// One snapshot before a received row is inserted. Each tuple contains the
/// elapsed seconds since confirmation, the last hour's count, and the streak.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ReplyCounts {
    pub active: (i64, i64, i64),
    pub passive: (i64, i64, i64),
    pub recent_per_minute: i64,
}
impl ReplyCounts {
    fn read(c: &Connection, chat: &str, ts: i64) -> rusqlite::Result<Self> {
        let mut result = Self {
            active: (ts, 0, 0),
            passive: (ts, 0, 0),
            recent_per_minute: c.query_row(
                "SELECT COALESCE(SUM(MAX(1,COALESCE(json_array_length(h.detail,'$.parts'),1))),0)
                   FROM records r LEFT JOIN decision_links dl ON dl.record_seq=r.seq
                   LEFT JOIN decisions h ON h.seq=dl.decision_seq AND h.chat=r.chat
                   WHERE r.chat=?1 AND r.kind='received' AND r.at>?2-60",
                params![chat, ts],
                |r| r.get(0),
            )?,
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
    if value["topic_floor_pct"].as_u64().unwrap_or(60)
        > value["topic_ceiling_pct"].as_u64().unwrap_or(90)
    {
        return Err("接话门槛下限不能高于上限".into());
    }
    for (key, v) in data {
        let valid = match key.as_str() {
            "image_capture" | "image_analyze" | "image_casual" | "window_monitor"
            | "trace_enabled" | "quote_direct" | "quote_image" | "room_isolation"
            | "natural_chat" | "continuity_guard" | "semantic_followup" | "casual_brevity"
            | "vision_fast" | "vision_priority" | "missed_alerts" => v.is_boolean(),
            "continuity_seconds" => v.as_u64().is_some_and(|n| (10..=300).contains(&n)),
            "recall_retries" => v.as_u64().is_some_and(|n| n <= 3),
            "recall_retry_ms" => v.as_u64().is_some_and(|n| (20..=300).contains(&n)),
            "image_context_limit" => v.as_u64().is_some_and(|n| (1..=8).contains(&n)),
            "vision_fast_tokens" => v.as_u64().is_some_and(|n| (32..=160).contains(&n)),
            "vision_wait_seconds" => v.as_u64().is_some_and(|n| (5..=90).contains(&n)),
            "vision_slow_seconds" => v.as_u64().is_some_and(|n| (2..=60).contains(&n)),
            "reply_alert_seconds" => v.as_u64().is_some_and(|n| (5..=180).contains(&n)),
            "image_question_wait_ms" => v.as_u64().is_some_and(|n| (1000..=30000).contains(&n)),
            "image_late_seconds" | "room_recovery_seconds" => {
                v.as_u64().is_some_and(|n| (5..=120).contains(&n))
            }
            "direct_retry_limit" => v.as_u64().is_some_and(|n| n <= 3),
            "direct_retry_seconds" => v.as_u64().is_some_and(|n| (5..=180).contains(&n)),
            "recovery_pages" => v.as_u64().is_some_and(|n| (1..=8).contains(&n)),
            "feed_dedup_seconds" => v.as_u64().is_some_and(|n| (3..=90).contains(&n)),
            "topic_mode" => matches!(v.as_str(), Some("off" | "observe" | "auto")),
            "topic_gap_minutes" => v.as_u64().is_some_and(|n| (5..=60).contains(&n)),
            "topic_hourly_limit" => v.as_u64().is_some_and(|n| (1..=5).contains(&n)),
            "topic_repeat_minutes" => v.as_u64().is_some_and(|n| (10..=120).contains(&n)),
            "topic_window_seconds" => v.as_u64().is_some_and(|n| (60..=900).contains(&n)),
            "topic_dynamic_enabled" | "topic_learn_enabled" | "topic_preview_enabled" => {
                v.is_boolean()
            }
            "topic_learn_min" => v.as_u64().is_some_and(|n| (2..=10).contains(&n)),
            "topic_profile_days" => v.as_u64().is_some_and(|n| (1..=30).contains(&n)),
            "topic_interest_weight" => v.as_u64().is_some_and(|n| n <= 25),
            "topic_activity_pct" => v.as_u64().is_some_and(|n| n <= 100),
            "topic_floor_pct" | "topic_ceiling_pct" | "topic_confidence_pct" => {
                v.as_u64().is_some_and(|n| (50..=95).contains(&n))
            }
            "topic_pair_enabled"
            | "topic_text_enabled"
            | "topic_image_enabled"
            | "topic_article_enabled"
            | "topic_folded_enabled" => v.is_boolean(),
            "topic_interest" => v
                .as_str()
                .is_some_and(|s| s.chars().count() <= 160 && !s.contains('\0')),
            "interest_bonus" => v.as_u64().is_some_and(|n| n <= 30),
            "quiet_bonus" => v.as_u64().is_some_and(|n| n <= 20),
            "quiet_minutes" => v.as_u64().is_some_and(|n| (5..=240).contains(&n)),
            "answered_penalty" => v.as_u64().is_some_and(|n| n <= 40),
            "image_max_edge" => v.as_u64().is_some_and(|n| (384..=2048).contains(&n)),
            "image_capture_retries" => v.as_u64().is_some_and(|n| n <= 5),
            "image_followup_seconds" => v.as_u64().is_some_and(|n| (30..=3600).contains(&n)),
            "image_merge_ms" => v.as_u64().is_some_and(|n| (500..=10000).contains(&n)),
            "image_engine" => matches!(v.as_str(), Some("local_vlm" | "ocr" | "custom")),
            "image_max_mb" => v.as_u64().is_some_and(|n| (1..=8).contains(&n)),
            "image_window_seconds" => v.as_u64().is_some_and(|n| (30..=300).contains(&n)),
            "image_max_tokens" => v.as_u64().is_some_and(|n| (64..=512).contains(&n)),
            "image_timeout_seconds" => v.as_u64().is_some_and(|n| (10..=120).contains(&n)),
            "image_prompt" => v
                .as_str()
                .is_some_and(|s| s.chars().count() <= 500 && !s.contains('\0')),
            "recovery_enabled" => v.is_boolean(),
            "recovery_lookback_hours" => v.as_u64().is_some_and(|n| (1..=168).contains(&n)),
            "recovery_limit" => v.as_u64().is_some_and(|n| (10..=500).contains(&n)),
            "async_queue_limit" => v.as_u64().is_some_and(|n| (1..=32).contains(&n)),
            "async_queue_ttl_seconds" => v.as_u64().is_some_and(|n| (15..=600).contains(&n)),
            "async_plan_timeout_seconds" => v.as_u64().is_some_and(|n| (10..=180).contains(&n)),
            "parallel_limit" => v.as_u64().is_some_and(|n| (1..=12).contains(&n)),
            "atmosphere_window_seconds" => v.as_u64().is_some_and(|n| (30..=900).contains(&n)),
            "busy_messages" => v.as_u64().is_some_and(|n| (4..=100).contains(&n)),
            "participation_pct" => v.as_u64().is_some_and(|n| (5..=100).contains(&n)),
            "independent_source" | "atmosphere_enabled" => v.is_boolean(),
            "quote_mode" => matches!(v.as_str(), Some("auto" | "always" | "off")),
            "mode" => matches!(v.as_str(), Some("quiet" | "normal" | "active" | "wild")),
            "session_enabled" | "cross_topic" | "merge_enabled" | "dynamic_cooldown"
            | "natural_voice" | "avoid_service_tone" | "adaptive_merge" | "learn_intervals"
            | "task_enabled" | "implicit_semantic" | "style_memory" | "avoid_repeat" => {
                v.is_boolean()
            }
            "merge_direct_ms" => v.as_u64().is_some_and(|n| (200..=2000).contains(&n)),
            "merge_mention_ms" => v.as_u64().is_some_and(|n| (500..=8000).contains(&n)),
            "merge_task_ms" => v.as_u64().is_some_and(|n| (1000..=10000).contains(&n)),
            "task_seconds" => v.as_u64().is_some_and(|n| (30..=3600).contains(&n)),
            "style_history_count" => v.as_u64().is_some_and(|n| (1..=12).contains(&n)),
            "recall_enabled"
            | "recall_dialogue"
            | "recall_facts"
            | "recall_people"
            | "recall_events"
            | "recall_group"
            | "recall_images"
            | "recall_public_history" => v.is_boolean(),
            "recall_limit" => v.as_u64().is_some_and(|n| (1..=12).contains(&n)),
            "recall_days" | "recall_half_life_days" => {
                v.as_u64().is_some_and(|n| (1..=365).contains(&n))
            }
            "recall_min_confidence_pct" | "recall_min_score_pct" => {
                v.as_u64().is_some_and(|n| n <= 100)
            }
            "greeting_timeout_ms" => v.as_u64().is_some_and(|n| n <= 8000),
            "greeting_max_chars" => v.as_u64().is_some_and(|n| (4..=60).contains(&n)),
            "session_seconds" => v.as_u64().is_some_and(|n| (5..=3600).contains(&n)),
            "pending_seconds" => v.as_u64().is_some_and(|n| n <= 600),
            "casual_max_chars" => v.as_u64().is_some_and(|n| (8..=200).contains(&n)),
            "technical_max_chars" => v.as_u64().is_some_and(|n| (30..=1000).contains(&n)),
            "merge_wait_ms" => v.as_u64().is_some_and(|n| (200..=8000).contains(&n)),
            "merge_max_wait_ms" => v.as_u64().is_some_and(|n| (500..=15000).contains(&n)),
            "merge_max_messages" => v.as_u64().is_some_and(|n| (2..=12).contains(&n)),
            "help_confidence_pct" => v.as_u64().is_some_and(|n| (50..=100).contains(&n)),
            "help_min_interval_seconds" => v.as_u64().is_some_and(|n| n <= 300),
            "busy_messages_per_minute" => v.as_u64().is_some_and(|n| (3..=120).contains(&n)),
            "busy_cooldown_pct" => v.as_u64().is_some_and(|n| (100..=500).contains(&n)),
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
    if value["merge_wait_ms"].as_u64().unwrap_or(1800)
        > value["merge_max_wait_ms"].as_u64().unwrap_or(15000)
    {
        return Err("合并静默等待不能超过最长等待时间".into());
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
        conn.execute_batch(include_str!("recovery/schema.sql"))
            .map_err(db_err)?;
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
 CREATE TABLE IF NOT EXISTS decision_links(decision_seq INTEGER PRIMARY KEY,record_seq INTEGER,request_id TEXT);
 CREATE TABLE IF NOT EXISTS sent_links(sent_seq INTEGER PRIMARY KEY,record_seq INTEGER NOT NULL);
 CREATE INDEX IF NOT EXISTS decision_links_request ON decision_links(request_id);
 CREATE UNIQUE INDEX IF NOT EXISTS decision_links_record ON decision_links(record_seq);
 CREATE TABLE IF NOT EXISTS direct_inbounds(
     proof TEXT PRIMARY KEY,request_id TEXT UNIQUE NOT NULL,record_seq INTEGER NOT NULL,at INTEGER NOT NULL);
 UPDATE decisions SET detail=json_set(detail,'$.delivery','cancelled')
 WHERE seq IN (SELECT dl.decision_seq FROM decision_links dl LEFT JOIN deliveries d ON dl.request_id=d.id
 WHERE d.id IS NULL AND dl.request_id IS NOT NULL)
 AND json_valid(detail) AND json_extract(detail,'$.delivery')='pending';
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
        conn.execute(
            "DELETE FROM sent_links WHERE sent_seq IN (SELECT seq FROM records WHERE at<?1)
            OR record_seq IN (SELECT seq FROM records WHERE at<?1)",
            [now() - 30 * 86400],
        )
        .map_err(db_err)?;
        conn.execute("DELETE FROM decision_links WHERE decision_seq IN (SELECT seq FROM decisions WHERE at<?1)
            OR record_seq IN (SELECT seq FROM records WHERE at<?1)",[now()-30*86400]).map_err(db_err)?;
        conn.execute(
            "DELETE FROM direct_inbounds WHERE at<?1",
            [now() - 30 * 86400],
        )
        .map_err(db_err)?;
        conn.execute("DELETE FROM decisions WHERE at<?1", [now() - 30 * 86400])
            .map_err(db_err)?;
        conn.execute("DELETE FROM records WHERE at<?1", [now() - 30 * 86400])
            .map_err(db_err)?;
        conn.execute_batch(include_str!("history_sync/schema.sql"))
            .map_err(db_err)?;
        conn.execute_batch(include_str!("maintenance/history_changes.sql"))
            .map_err(db_err)?;
        Ok(db)
    }
    pub(crate) fn data_dir(&self) -> &std::path::Path {
        self.0.parent().expect("workspace database has a parent")
    }
    fn open(&self) -> R<Connection> {
        let c = Connection::open(&self.0).map_err(db_err)?;
        c.busy_timeout(Duration::from_secs(2)).map_err(db_err)?;
        Ok(c)
    }
    pub(crate) async fn run<T: Send + 'static>(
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
        let mut rules: Vec<Rule> = match raw {
            Some((k, v)) if k == "rules" => {
                serde_json::from_str(&v).map_err(|_| "群规则格式错误")?
            }
            Some((_, v)) => vec![serde_json::from_str(&v).map_err(|_| "接话规则格式错误")?],
            None => vec![],
        };
        let mut names = std::collections::HashSet::new();
        for rule in &mut rules {
            // v0.22 allowed six joins. Normalize only stored values, before
            // validation, so one old room cannot disable every other room.
            if rule.policy["topic_hourly_limit"] == 6 {
                rule.policy["topic_hourly_limit"] = json!(5);
            }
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
                // Two separately verified mentions may legitimately produce the
                // same short answer. Only relax the time check if the earlier
                // receipt is confirmed and this request has a linked trigger.
                let direct=mode=="auto" && lane=="direct" && tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM decision_links dl
                     JOIN decisions d ON d.seq=dl.decision_seq
                     JOIN records r ON r.seq=dl.record_seq AND r.chat=d.chat
                     WHERE dl.request_id=?1 AND d.chat=?2 AND r.kind='received'
                     AND json_extract(d.detail,'$.self_mention')=1
                     AND json_extract(d.detail,'$.decision')='reply'
                     AND json_extract(d.detail,'$.lane')='direct'
                     AND json_extract(d.detail,'$.delivery')='pending')",params![id,chat],|r|r.get::<_,bool>(0))?;
                // A manual native quote may have answered this question
                // while an automatic worker was waiting for its photo.
                if mode=="auto" && tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM direct_inbounds b WHERE b.request_id=?1
                         AND ((?3 AND NOT ?2) OR EXISTS(SELECT 1 FROM sent_links WHERE record_seq=b.record_seq)))",
                    params![id,direct,lane=="direct"],|r|r.get::<_,bool>(0))? {
                    return Ok(false);
                }
                let inserted = tx.execute(
                    "INSERT OR IGNORE INTO deliveries
                 SELECT ?1,?2,?3,'pending',?4,?5 WHERE NOT EXISTS (
                  SELECT 1 FROM deliveries WHERE chat=?2 AND fingerprint=?3
                   AND ((at>?4-90 AND (NOT ?6 OR state!='confirmed')) OR state IN ('pending','uncertain')))",
                    params![id, chat, fp, now(), mode,direct],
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
    #[cfg(test)]
    pub async fn finish(&self, id: String, state: &'static str, body: String) -> R<()> {
        self.finish_bound(id, state, body, None, None).await
    }
    pub(crate) async fn finish_bound(
        &self,
        id: String,
        state: &'static str,
        body: String,
        quoted: Option<crate::desktop::Quote>,
        reason: Option<&'static str>,
    ) -> R<()> {
        self.settle(id, state, body, quoted, false, reason).await
    }
    // This path has no desktop write capability. Only one state transition
    // can insert a sent record, even when two polls see the same receipt.
    pub(crate) async fn reconcile_echo(
        &self,
        id: String,
        body: String,
        quoted: Option<crate::desktop::Quote>,
    ) -> R<()> {
        self.settle(id, "confirmed", body, quoted, true, None).await
    }
    async fn settle(
        &self,
        id: String,
        state: &'static str,
        body: String,
        quoted: Option<crate::desktop::Quote>,
        late: bool,
        reason: Option<&'static str>,
    ) -> R<()> {
        self.run(move |c| {
            let tx = c.transaction()?;
            let changed = tx.execute(
                "UPDATE deliveries SET state=?2,at=CASE WHEN ?2='confirmed' AND NOT ?4 THEN ?3 ELSE at END
                 WHERE id=?1 AND ((NOT ?4 AND state='pending') OR
                     (?4 AND state='uncertain' AND mode='auto' AND fingerprint=?5 AND at BETWEEN ?3-55 AND ?3))",
                params![id, state, now(),late,hash(&body)],
            )?;
            if changed != 1 {
                return Err(rusqlite::Error::QueryReturnedNoRows);
            }
            // A verified menu failure occurred before any keystroke. Never
            // persist desktop output or conflate it with an uncertain echo.
            if let ("failed",Some(reason))=(state,reason) {
                tx.execute("UPDATE decisions SET detail=json_set(detail,'$.delivery','failed','$.delivery_reason',?2)
                    WHERE seq IN (SELECT decision_seq FROM decision_links WHERE request_id=?1)",
                    params![id,reason])?;
            }
            if state == "confirmed" {
                if late {
                    tx.execute("UPDATE decisions SET detail=json_set(detail,'$.delivery','confirmed','$.delivery_reason','已通过微信新增行复核，未重新发送')
                        WHERE seq IN (SELECT decision_seq FROM decision_links WHERE request_id=?1)",params![id])?;
                }
                tx.execute(
                    "INSERT INTO records(chat,at,kind,text)
                     SELECT chat,at,'sent',?2 FROM deliveries WHERE id=?1",
                    params![id, body],
                )?;
                let seq=tx.last_insert_rowid();
                // Keep the trigger and confirmed echo linked across restarts,
                // even if another group member spoke during model generation.
                // A plain manual send has no trigger. For an explicitly
                // quoted manual reply, only link an exact, recent inbound
                // previously captured in this room, never an older match.
                if let Some(q)=quoted {
                    // A newer verified arrival during generation can require
                    // an additional native quote. Persist the actual recipient.
                    tx.execute("UPDATE decisions SET detail=json_set(detail,'$.quote_target',?2)
                        WHERE seq IN (SELECT decision_seq FROM decision_links WHERE request_id=?1)",
                        params![id,q.sender])?;
                    tx.execute("INSERT INTO sent_links(sent_seq,record_seq)
                        SELECT ?1,r.seq FROM deliveries d JOIN records r ON r.chat=d.chat
                        WHERE d.id=?2 AND d.mode='manual' AND r.kind='received' AND r.sender=?3 AND r.text=?4
                        AND r.at BETWEEN ?5-86400 AND ?5 AND r.seq=(SELECT MAX(seq) FROM records
                        WHERE chat=d.chat AND kind IN ('received','sent') AND seq<?1)",
                        params![seq,id,q.sender,q.text,now()])?;
                }
                tx.execute("INSERT INTO sent_links(sent_seq,record_seq)
                    SELECT ?1,l.record_seq FROM decision_links l
                    JOIN records r ON r.seq=l.record_seq AND r.kind='received'
                    JOIN deliveries d ON d.id=l.request_id AND d.chat=r.chat AND d.mode='auto'
                    WHERE l.request_id=?2",params![seq,id])?;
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
            c.execute("DELETE FROM direct_inbounds WHERE at<?1", [now()-30*86400])?;
            c.execute("DELETE FROM recovery_items WHERE created_at<?1", [now()-30*86400])?;
            c.execute("DELETE FROM sent_links WHERE sent_seq IN (SELECT seq FROM records WHERE at<?1)
                 OR record_seq IN (SELECT seq FROM records WHERE at<?1)",[now()-30*86400])?;
            c.execute(
                "DELETE FROM record_lane WHERE seq IN (SELECT seq FROM records WHERE at<?1)",
                [now() - 30 * 86400],
            )?;
            c.execute("DELETE FROM decision_links WHERE decision_seq IN (SELECT seq FROM decisions WHERE at<?1)
                 OR record_seq IN (SELECT seq FROM records WHERE at<?1)",[now()-30*86400])?;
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
    // A decision is linked to the exact inbound row and, separately, to
    // the delivery receipt. An old decision can never claim a newer send.
    pub async fn log_decision(&self, chat: String, mut detail: Value) -> R<i64> {
        self.run(move |c| {
            let tx=c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let id=detail.as_object_mut().and_then(|d|d.remove("request_id"));
            let id=id.as_ref().and_then(Value::as_str).filter(|s|!s.is_empty());
            let seq:Option<i64>=if let (Some(body),Some(sender))=(detail["message"].as_str(),detail["sender"].as_str()){
                tx.query_row("SELECT seq FROM records WHERE chat=?1 AND kind='received' AND text=?2 AND sender=?3 AND
                    seq=COALESCE((SELECT record_seq FROM direct_inbounds WHERE request_id=?4),
                      (SELECT MAX(seq) FROM records WHERE chat=?1 AND kind='received'))",params![chat,body,sender,id],|r|r.get(0)).optional()?
            }else{None};
            tx.execute("INSERT INTO decisions(chat,at,detail) VALUES(?1,?2,?3)",params![chat,now(),detail.to_string()])?;
            let decision_seq=tx.last_insert_rowid();
            // A user-initiated mention recheck supersedes the prior verdict
            // for that inbound row, but retains both decisions in the log.
            if let Some(inbound)=seq {
                tx.execute("UPDATE decision_links SET record_seq=NULL WHERE record_seq=?1",[inbound])?;
            }
            tx.execute("INSERT INTO decision_links(decision_seq,record_seq,request_id) VALUES(?1,?2,?3)",params![decision_seq,seq,id])?;
            tx.commit()?;
            Ok(decision_seq)
        }).await
    }

    pub(crate) async fn mark_decision(&self, id: &str, state: &str) -> R<()> {
        if id.is_empty() || !matches!(state, "cancelled" | "failed") {
            return Err("判定更新状态不正确".into());
        }
        let id = id.to_owned();
        let state = state.to_owned();
        self.run(move |c| {
            c.execute(
                "UPDATE decisions SET detail=json_set(detail,'$.delivery',?2)
                WHERE seq IN (SELECT decision_seq FROM decision_links WHERE request_id=?1)
                AND json_extract(detail,'$.delivery')='pending'
                AND NOT EXISTS(SELECT 1 FROM deliveries WHERE id=?1)",
                params![id, state],
            )?;
            Ok(())
        })
        .await
    }
    pub async fn decisions(&self, chat: String) -> R<Value> {
        self.run(move |c| {
            let mut stmt = c.prepare(
                "SELECT h.detail,d.state,d.at,h.seq FROM decisions h
                 LEFT JOIN decision_links l ON l.decision_seq=h.seq
                 LEFT JOIN deliveries d ON d.id=l.request_id AND d.chat=h.chat
                 WHERE h.chat=?1 AND h.at>=?2 ORDER BY h.seq DESC LIMIT 60",
            )?;
            let mut items = Vec::new();
            for row in stmt.query_map(params![chat, now() - 30 * 86400], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, Option<i64>>(2)?,
                    row.get::<_, i64>(3)?,
                ))
            })? {
                let (raw, status, at, seq) = row?;
                if let Ok(mut v) = serde_json::from_str::<Value>(&raw) {
                    v["seq"] = json!(seq);
                    if let Some(status) = status {
                        if status == "confirmed" {
                            if let (Some(at), Some(seconds)) = (at, v["session_ttl"].as_i64()) {
                                v["session_expires_at"] = json!(stamp(at + seconds));
                            }
                        }
                        v["delivery"] = json!(status);
                    }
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
                "SELECT r.seq,r.chat,r.at,r.kind,r.text,r.sender,h.detail,l.lane,sl.record_seq,d.state FROM records r
                 LEFT JOIN record_lane l ON l.seq=r.seq
                 LEFT JOIN sent_links sl ON sl.sent_seq=r.seq
                 LEFT JOIN decision_links dl ON dl.record_seq=r.seq
                 LEFT JOIN deliveries d ON d.id=dl.request_id AND d.chat=r.chat
                 LEFT JOIN decisions h ON h.seq=dl.decision_seq AND h.chat=r.chat
                 WHERE (?1='' OR r.chat=?1) AND (?2='' OR instr(r.text,?2))
                 ORDER BY r.seq DESC LIMIT ?3",
            )?;
            let items = st.query_map(params![chat,q,limit.clamp(1,300)], |r| {
                let mut row=json!({
                    "id":r.get::<_,i64>(0)?, "chat":r.get::<_,String>(1)?,
                    "time":stamp(r.get(2)?), "kind":r.get::<_,String>(3)?, "text":r.get::<_,String>(4)?,
                    "sender":r.get::<_,String>(5)?
                });
                if let Some(raw)=r.get::<_,Option<String>>(6)?{
                    if let Ok(detail)=serde_json::from_str::<Value>(&raw){
                        for key in ["lane","decision","addressee","topic","session_state","limited","parts","paired_image","visual_thread","image_request","visual_row_uid","visual_anchor","help_request","task_topic","task_goal","task_constraints","delivery","isolated_sender","room_limited"] {
                            if let Some(value)=detail.get(key){row[key]=value.clone();}
                        }
                        for key in ["topic_join", "topic_public"] {
                            if let Some(value) = detail[key].as_bool() {
                                row[key] = Value::Bool(value);
                            }
                        }
                        // Only carry public, verified material into a later
                        // room discussion. Keep the native trigger text intact.
                        if row["topic_public"] == true && row["kind"] == "received" {
                            for (key, max) in [("topic_kind", 24), ("topic_evidence", 4000)] {
                                if let Some(s) = detail[key].as_str()
                                    .filter(|s| !s.trim().is_empty() && s.chars().count() <= max)
                                {
                                    row[key] = Value::String(s.to_owned());
                                }
                            }
                        }
                    }
                }
                if let Some(lane)=r.get::<_,Option<String>>(7)?{row["lane"]=json!(lane);}
                if let Some(seq)=r.get::<_,Option<i64>>(8)?{row["reply_to"]=json!(seq);}
                if let Some(state)=r.get::<_,Option<String>>(9)?{row["delivery"]=json!(state);}
                Ok(row)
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
    async fn topic_legacy_cap_is_reduced_per_group_and_only_on_read() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::init(dir.path().into()).unwrap();
        let old = Rule {
            chat: "甲群".into(),
            policy: json!({"topic_mode":"auto","topic_hourly_limit":6,"topic_repeat_minutes":45}),
            ..default_rule()
        };
        let other = Rule {
            chat: "乙群".into(),
            policy: json!({"topic_mode":"observe","topic_hourly_limit":1,"topic_pair_enabled":false}),
            ..default_rule()
        };
        store
            .open()
            .unwrap()
            .execute(
                "INSERT INTO config(k,v) VALUES ('rules',?1)",
                [json!([old, other]).to_string()],
            )
            .unwrap();
        let mut migrated = store.rules().await.unwrap();
        assert_eq!(migrated[0].policy["topic_hourly_limit"], 5);
        assert_eq!(migrated[0].policy["topic_repeat_minutes"], 45);
        assert_eq!(migrated[1].policy, other.policy);
        assert!(store.save(&old).await.is_err());
        migrated[0].policy["topic_window_seconds"] = json!(900);
        migrated[0].policy["topic_confidence_pct"] = json!(80);
        migrated[0].policy["topic_image_enabled"] = json!(false);
        store.save_rules(&migrated).await.unwrap();
        let reopened = Store::init(dir.path().into()).unwrap();
        assert_eq!(json!(reopened.rules().await.unwrap()), json!(migrated));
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

#[cfg(test)]
mod trace_tests {
    use super::*;
    #[tokio::test]
    async fn trace_links_only_a_matching_receipt_and_survives_restart() {
        let dir = tempfile::tempdir().unwrap();
        let s = Store::init(dir.path().into()).unwrap();
        let chat = "测试组".to_owned();
        s.receive(chat.clone(), Some(("请问 几点".into(), "甲".into())))
            .await
            .unwrap();
        let mut trace = json!({"message":"请问 几点","parts":["请问","几点"],"sender":"甲","session_state":"started","lane":"active","delivery":"pending","request_id":"r1","session_ttl":110});
        s.log_decision(chat.clone(), trace.clone()).await.unwrap();
        assert_eq!(
            s.receive(chat.clone(), None)
                .await
                .unwrap()
                .recent_per_minute,
            2
        );
        assert_eq!(
            s.receive("乙组".into(), None)
                .await
                .unwrap()
                .recent_per_minute,
            0
        );
        s.reserve_lane("r1".into(), chat.clone(), "三点", "auto", "active")
            .await
            .unwrap();
        s.mark_decision("r1", "cancelled").await.unwrap();
        s.finish("r1".into(), "confirmed", "三点".into())
            .await
            .unwrap();
        s.mark_decision("r1", "failed").await.unwrap();
        for id in ["r2", "r3"] {
            s.receive(chat.clone(), Some(("请问 几点".into(), "甲".into())))
                .await
                .unwrap();
            trace["request_id"] = json!(id);
            s.log_decision(chat.clone(), trace.clone()).await.unwrap();
        }
        s.mark_decision("r2", "failed").await.unwrap();
        let s = Store::init(dir.path().into()).unwrap();
        let items = s.decisions(chat.clone()).await.unwrap();
        assert_eq!(items["items"][2]["delivery"], "confirmed");
        assert!(items["items"][2]["session_expires_at"].is_string());
        assert!(items["items"][2].get("request_id").is_none());
        assert_eq!(items["items"][1]["delivery"], "failed");
        assert_eq!(items["items"][0]["delivery"], "cancelled");
        assert_eq!(
            s.decisions("乙组".into()).await.unwrap()["items"],
            json!([])
        );
        let history = s.recent(chat, "".into(), 8).await.unwrap();
        assert_eq!(history["items"][2]["lane"], "active");
        assert_eq!(history["items"][3]["parts"], json!(["请问", "几点"]));
        assert_eq!(history["items"][3]["session_state"], "started");
    }

    #[tokio::test]
    async fn separate_mentions_can_share_a_short_answer_but_never_replay_a_request() {
        let dir = tempfile::tempdir().unwrap();
        let s = Store::init(dir.path().into()).unwrap();
        for id in ["m1", "m2", "m3", "m4"] {
            s.receive("A".into(), Some(("@小雅 在吗".into(), id.into())))
                .await
                .unwrap();
            s.log_decision("A".into(),json!({"sender":id,"message":"@小雅 在吗","delivery":"pending","lane":"direct","self_mention":true,"request_id":id,"decision":"reply"})).await.unwrap();
            let first = s
                .reserve_lane(id.into(), "A".into(), "在呢", "auto", "direct")
                .await;
            if id == "m3" || id == "m4" {
                assert!(first.is_err());
                if id == "m3" {
                    s.finish("m2".into(), "uncertain", "在呢".into())
                        .await
                        .unwrap();
                }
                continue;
            }
            first.unwrap();
            if id == "m1" {
                s.finish(id.into(), "confirmed", "在呢".into())
                    .await
                    .unwrap();
                assert!(s
                    .reserve_lane(id.into(), "A".into(), "在呢", "auto", "direct")
                    .await
                    .is_err());
                assert!(s
                    .reserve_lane("unlinked".into(), "A".into(), "在呢", "auto", "direct")
                    .await
                    .is_err());
                assert!(s
                    .reserve_lane("manual".into(), "A".into(), "在呢", "manual", "direct")
                    .await
                    .is_err());
            }
        }
    }
    #[test]
    fn group_policy_rejects_out_of_range_and_out_of_order_controls() {
        let valid = json!({"session_enabled":true,"session_seconds":65,"cross_topic":true,"pending_seconds":60,"merge_enabled":true,"merge_wait_ms":2100,
            "merge_max_wait_ms":4700,"merge_max_messages":4,"natural_voice":true,"avoid_service_tone":true,"casual_max_chars":38,"technical_max_chars":140,
            "dynamic_cooldown":true,"help_confidence_pct":89,"help_min_interval_seconds":3,"busy_messages_per_minute":9,"busy_cooldown_pct":160});
        validate_policy(&valid).unwrap();
        for (key, value) in [
            ("merge_wait_ms", json!(5100)),
            ("merge_max_messages", json!(13)),
            ("help_confidence_pct", json!(49)),
            ("session_enabled", json!(1)),
            ("pending_seconds", json!(620)),
            ("casual_max_chars", json!(3)),
            ("session_seconds", json!(0)),
            ("busy_cooldown_pct", json!(55)),
        ] {
            let mut bad = valid.clone();
            bad[key] = value;
            assert!(validate_policy(&bad).is_err(), "{key}");
        }
    }
}

#[cfg(test)]
mod manual_quote_tests {
    use super::*;
    #[tokio::test]
    async fn confirmed_manual_link_requires_exact_latest_author_and_text() {
        for (i, (sender, body, matched)) in [
            ("甲", "刚才那条", true),
            ("乙", "刚才那条", false),
            ("甲", "上条", false),
        ]
        .into_iter()
        .enumerate()
        {
            let d = tempfile::tempdir().unwrap();
            let s = Store::init(d.path().into()).unwrap();
            let chat = "测试群".to_string();
            for (who, what) in [("乙", "刚才那条"), ("甲", "上条"), ("甲", "刚才那条")]
            {
                s.note_from(chat.clone(), "received", what.into(), who.into())
                    .await
                    .unwrap();
            }
            // A human may return to a verified question after a long pause.
            s.open()
                .unwrap()
                .execute("UPDATE records SET at=at-1285", [])
                .unwrap();
            let id = format!("manual-{i}");
            s.reserve(id.clone(), chat.clone(), "答复", "manual")
                .await
                .unwrap();
            let q = crate::desktop::Quote {
                sender: sender.into(),
                text: body.into(),
            };
            s.finish_bound(id, "confirmed", "答复".into(), Some(q), None)
                .await
                .unwrap();
            let items = s.recent(chat, "".into(), 5).await.unwrap();
            let echo = &items["items"][0];
            assert_eq!(echo["lane"], "manual");
            assert_eq!(echo["reply_to"] == items["items"][1]["id"], matched);
        }
    }
}
