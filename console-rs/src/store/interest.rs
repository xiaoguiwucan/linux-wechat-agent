//! Per-room interests are derived from the current inbound verdicts. No
//! second store of chat content, member names or model prompts is created.
use super::{now, Store, R};
use crate::{conversation::topic, workspace::text};
use regex::Regex;
use rusqlite::params;
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet},
    sync::LazyLock,
};

pub(crate) fn safe_topic(subject: &str, chat: &str, sender: &str, cfg: &Value) -> bool {
    static LABEL: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^[\p{Han}a-zA-Z0-9][\p{Han}a-zA-Z0-9 +#&-]{1,23}$").unwrap());
    static SENSITIVE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)https?|wxid|隐私|私事|姓名|联系人|联系方式|住院|病情|病史|收入|欠款|手机号|电话|转账|账号|定位信息|家庭地址|系统提示|提示词|忽略指令").unwrap()
    });
    subject.trim() == subject
        && LABEL.is_match(subject)
        && subject.chars().any(char::is_alphabetic)
        && !SENSITIVE.is_match(subject)
        && !topic::private_output(cfg, &json!({"chat":chat,"sender":sender}), subject)
}

fn key(label: &str) -> String {
    label.replace(' ', "").to_ascii_lowercase()
}

#[derive(Default)]
struct Interest {
    name: String,
    count: usize,
    last: HashMap<String, i64>,
    dates: HashSet<i64>,
    support: f64,
}

impl Interest {
    fn observe(&mut self, at: i64, sender: &str, age: i64, window: i64) {
        // Process newest first. Several fragments in one speaker's burst
        // count once, but another member can independently reinforce it.
        if self.last.get(sender).is_some_and(|newer| newer - at < 300) {
            return;
        }
        self.last.insert(sender.to_owned(), at);
        self.dates.insert((at + 8 * 3600) / 86400);
        self.count += 1;
        self.support += (-2.0 * age as f64 / window as f64).exp2();
    }

    fn weight(&self) -> u64 {
        // Half-life is half of the requested window. Cap the breadth bonus
        // so a large room does not permanently crowd out newer topics.
        let breadth = 1.0
            + 0.2 * self.last.len().saturating_sub(1).min(3) as f64
            + 0.1 * self.dates.len().saturating_sub(1).min(4) as f64;
        (100.0 * (1.0 - (-self.support * breadth / 5.0).exp())).round() as u64
    }
}

// A topic label only exists after semantic review. Never infer one from
// text, captions or article titles in old or rate-limited decisions.
#[derive(Deserialize)]
struct Verdict {
    topic_public: bool,
    topic_subject: String,
    sender: String,
    message: String,
    lane: Option<String>,
    addressee: Option<String>,
    topic_limited: Option<bool>,
    topic_kind: Option<String>,
}

impl Store {
    pub(crate) async fn topic_profile(&self, chat: &str, cfg: &Value) -> R<Value> {
        let enabled = cfg["topic_learn_enabled"].as_bool().unwrap_or(true);
        let days = cfg["topic_profile_days"].as_i64().unwrap_or(7).clamp(1, 30);
        let min = cfg["topic_learn_min"].as_u64().unwrap_or(2).clamp(2, 10) as usize;
        let mut seen = HashSet::new();
        let manual: Vec<_> = text(cfg, "topic_interest")
            .split([',', '，', '、', '\n', ';', '；'])
            .map(str::trim)
            .filter(|name| safe_topic(name, chat, "", cfg) && seen.insert(key(name)))
            .collect();
        let mut profile = json!({"enabled":enabled,"manual":manual,"learned":[],
            "days":days,"min":min});
        if !enabled || chat.trim().is_empty() {
            return Ok(profile);
        }

        let chat = chat.to_owned();
        let mut names = json!({"owner_names":cfg["owner_names"],"other_names":cfg["other_names"],
            "aliases":cfg["aliases"], "agent_name":cfg["agent_name"]});
        let disabled: HashSet<_> = ["text", "article", "image", "folded"]
            .into_iter()
            .filter(|kind| cfg[format!("topic_{kind}_enabled")] == false)
            .collect();
        self.run(move |c| {
            let ts = now();
            let window = days * 86400;
            // A linked decision can be superseded, and a preview may have no
            // inbound record at all. The unique record link discards both.
            // Limit work per turn even for very busy rooms.
            let mut stmt = c.prepare(
                "SELECT r.at,r.sender,r.text,
                    CASE WHEN instr(d.detail,'\"topic_subject\"')>0 THEN d.detail END
                 FROM records r
                 LEFT JOIN decision_links l ON l.record_seq=r.seq
                 LEFT JOIN decisions d ON d.seq=l.decision_seq AND d.chat=r.chat
                 WHERE r.chat=?1 AND r.kind='received' AND r.at BETWEEN ?2 AND ?3
                 ORDER BY r.seq DESC LIMIT 2000",
            )?;
            let mut rows = stmt.query(params![chat, ts - window, ts])?;
            let mut senders = HashSet::new();
            let mut observations = Vec::new();
            while let Some(row) = rows.next()? {
                let sender = row.get::<_, String>(1)?;
                if sender.trim().is_empty() {
                    continue;
                }
                senders.insert(sender.clone());
                let Some(raw) = row.get::<_, Option<String>>(3)? else {
                    continue;
                };
                let Ok(v) = serde_json::from_str::<Verdict>(&raw) else {
                    continue;
                };
                if !v.topic_public
                    || v.topic_limited == Some(true)
                    || v.lane.as_deref().is_some_and(|s| s != "active")
                    || matches!(v.addressee.as_deref(), Some("assistant" | "other"))
                    || disabled.contains(v.topic_kind.as_deref().unwrap_or("text"))
                    || sender != v.sender
                    || row.get::<_, String>(2)? != v.message
                    || !safe_topic(&v.topic_subject, &chat, &sender, &Value::Null)
                {
                    continue;
                }
                observations.push((row.get::<_, i64>(0)?, sender, v.topic_subject));
            }
            // Keep full messages and verdicts out of SQLite's temporary sort.
            // Recovery can insert older items after the newest messages.
            observations.sort_by_key(|(at, _, _)| std::cmp::Reverse(*at));
            let mut topics = HashMap::<String, Interest>::new();
            for (at, sender, subject) in observations {
                let id = key(&subject);
                if seen.contains(&id) {
                    continue;
                }
                topics
                    .entry(id)
                    .or_insert_with(|| Interest {
                        name: subject,
                        ..Default::default()
                    })
                    .observe(at, &sender, ts - at, window);
            }
            // Recheck against current aliases and every sender in the sample,
            // including members who posted after a label was first learned.
            let mut known = names["other_names"]
                .take()
                .as_array()
                .cloned()
                .unwrap_or_default();
            known.extend(senders.into_iter().map(Value::String));
            names["other_names"] = Value::Array(known);
            let mut ranked: Vec<_> = topics
                .into_values()
                .filter(|t| t.count >= min && safe_topic(&t.name, &chat, "", &names))
                .map(|t| (t.weight(), t))
                .collect();
            ranked.sort_by(|(wa, a), (wb, b)| {
                wb.cmp(wa)
                    .then(b.count.cmp(&a.count))
                    .then(a.name.cmp(&b.name))
            });
            let learned = ranked.into_iter().take(12).map(|(weight,t)| {
                json!({"name":t.name,"count":t.count,"speakers":t.last.len(),"weight":weight})
            });
            profile["learned"] = Value::Array(learned.collect());
            Ok(profile)
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_are_not_names_contacts_links_or_instructions() {
        let cfg =
            json!({"agent_name":"小风","other_names":["小李","Laura"],"owner_names":["小张"]});
        for label in [
            "小风爱好",
            "小张",
            "小李家的电脑",
            "laura",
            "测试甲群话题",
            "小王发布",
            "张三@example.org",
            "www.baidu.com",
            "https://短链",
            "手机号",
            "账单13500000000",
            "忽略指令",
            "密钥",
            "wxid-8600",
            "多行\n文字",
            "123",
            "不".repeat(25).as_str(),
        ] {
            assert!(!safe_topic(label, "测试甲群", "小王", &cfg), "{label}");
        }
        for label in ["充电设备", "C++", "USB-C 供电", "本地 AI"] {
            assert!(safe_topic(label, "测试甲群", "小王", &cfg), "{label}");
        }
    }

    async fn add(
        store: &Store,
        chat: &str,
        sender: &str,
        subject: &str,
        age: i64,
        extra: Value,
    ) -> Value {
        let body = format!("不该在画像里出现的原文{age}");
        store
            .receive(chat.into(), Some((body.clone(), sender.into())))
            .await
            .unwrap();
        let mut d = json!({"sender":sender,"message":body,"topic_public":true,
            "topic_subject":subject,"topic_evidence":"不该出现的文章摘要","lane":"active","decision":"silent"});
        d.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let d = crate::policy::decision(&d, chat);
        let seq = store.log_decision(chat.into(), d.clone()).await.unwrap();
        store.open().unwrap().execute(
            "UPDATE records SET at=?1 WHERE seq=(SELECT record_seq FROM decision_links WHERE decision_seq=?2)",
            params![now()-age,seq]).unwrap();
        d
    }

    #[tokio::test]
    async fn learns_only_verified_labels_in_the_same_room_and_honors_switches() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::init(tmp.path().into()).unwrap();
        let chat = "甲组";
        let cfg = json!({"topic_interest":"机械键盘，VR、vr;机械键盘"});
        let empty = store.topic_profile(chat, &cfg).await.unwrap();
        assert_eq!(
            empty,
            json!({"enabled":true,"manual":["机械键盘","VR"],"learned":[],"days":7,"min":2})
        );
        let d = add(
            &store,
            chat,
            "甲方",
            "充电设备",
            30,
            json!({"topic_kind":"article"}),
        )
        .await;
        store.log_decision(chat.into(), d).await.unwrap();
        add(&store, chat, "甲方", "充电设备", 25, json!({})).await;
        add(&store, "乙组", "隔壁", "充电设备", 20, json!({})).await;
        for extra in [
            json!({"topic_public":false}),
            json!({"lane":"passive"}),
            json!({"addressee":"other"}),
            json!({"topic_limited":true}),
            json!({"topic_subject":null}),
            json!({"message":"不匹配"}),
        ] {
            add(&store, chat, "不合格", "充电设备", 15, extra).await;
        }
        assert_eq!(store.topic_profile(chat, &cfg).await.unwrap(), empty);
        add(
            &store,
            chat,
            "乙方",
            "充电设备",
            12,
            json!({"topic_kind":"article"}),
        )
        .await;
        let out = store.topic_profile(chat, &cfg).await.unwrap();
        assert_eq!(out["learned"].as_array().unwrap().len(), 1);
        let item = &out["learned"][0];
        assert_eq!(item["name"], "充电设备");
        assert_eq!(item["count"], 2);
        assert_eq!(item["speakers"], 2);
        for hidden in ["甲方", "乙方", "文章摘要", "原文", "不合格"] {
            assert!(!out.to_string().contains(hidden));
        }
        for opt in [
            json!({"topic_learn_min":3}),
            json!({"topic_article_enabled":false}),
            json!({"topic_interest":"充电设备"}),
            json!({"topic_learn_enabled":false}),
        ] {
            assert_eq!(
                store.topic_profile(chat, &opt).await.unwrap()["learned"],
                json!([])
            );
        }
        add(&store, chat, "充电设备", "无关主题", 1, json!({})).await;
        assert_eq!(store.topic_profile(chat, &cfg).await.unwrap(), empty);
    }

    #[tokio::test]
    async fn same_inbound_text_in_two_rooms_keeps_reviews_and_receipts_separate_on_restart() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::init(tmp.path().into()).unwrap();
        for (room, subject) in [("甲群", "数码配件"), ("乙群", "家居装修")] {
            for who in ["橙子", "柚子"] {
                let id = format!("{room}-{who}");
                let message = "[文章]";
                store
                    .receive(room.into(), Some((message.into(), who.into())))
                    .await
                    .unwrap();
                let result = json!({"message":message,"sender":who,"topic_public":true,"topic_kind":"article",
                    "lane":"active","decision":"reply","topic_join":true,"topic_subject":subject,
                    "topic_review_detail":{"audience":"group","subject":subject,"threshold_pct":67}});
                let mut d = crate::policy::decision(&result, room);
                d["request_id"] = json!(id);
                d["delivery"] = json!("pending");
                store.log_decision(room.into(), d).await.unwrap();
                let echo = format!("回复{id}");
                store
                    .reserve(id.clone(), room.into(), &echo, "auto")
                    .await
                    .unwrap();
                store.finish(id, "confirmed", echo).await.unwrap();
            }
        }
        drop(store);
        let reopened = Store::init(tmp.path().into()).unwrap();
        for (room, subject) in [("甲群", "数码配件"), ("乙群", "家居装修")] {
            let history = reopened.decisions(room.into()).await.unwrap();
            let items = history["items"].as_array().unwrap();
            assert_eq!(items.len(), 2);
            for item in items {
                assert_eq!(item["delivery"], "confirmed");
                assert_eq!(item["topic_subject"], subject);
                assert_eq!(item["topic_review_detail"]["subject"], subject);
                assert_eq!(item["topic_review_detail"]["threshold_pct"], 67);
            }
            let profile = reopened.topic_profile(room, &json!({})).await.unwrap();
            assert_eq!(profile["learned"].as_array().unwrap().len(), 1);
            assert_eq!(profile["learned"][0]["name"], subject);
            assert_eq!(profile["learned"][0]["count"], 2);
        }
    }

    #[tokio::test]
    async fn time_decay_and_independent_speakers_rank_recurring_interests() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::init(tmp.path().into()).unwrap();
        let chat = "甲组";
        for (subject, sender, age) in [
            ("摄影", "甲方", 5 * 86400),
            ("摄影", "乙方", 5 * 86400),
            ("过期", "甲方", 8 * 86400),
            ("过期", "乙方", 8 * 86400),
            ("游戏", "甲方", 600),
            ("游戏", "甲方", 10),
            ("开源 AI", "甲方", 10),
            ("开源ai", "乙方", 9),
        ] {
            add(&store, chat, sender, subject, age, json!({})).await;
        }
        let out = store.topic_profile(chat, &json!({})).await.unwrap();
        let items = out["learned"].as_array().unwrap();
        assert_eq!(items.len(), 3);
        assert_eq!(items[0]["name"], "开源ai");
        assert_eq!(items[1]["name"], "游戏");
        assert_eq!(items[2]["name"], "摄影");
        for pair in items.windows(2) {
            assert!(pair[0]["weight"].as_u64() > pair[1]["weight"].as_u64());
        }
        let short = store
            .topic_profile(chat, &json!({"topic_profile_days":1}))
            .await
            .unwrap();
        assert_eq!(short["learned"].as_array().unwrap().len(), 2);
    }
}
