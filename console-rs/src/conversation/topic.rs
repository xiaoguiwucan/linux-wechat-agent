//! Local evidence for a possible public conversation. No sender names or
//! identifiers leave this module. A candidate still needs semantic approval.
use super::{language, task_signal, text};
use regex::Regex;
use serde_json::{json, Value};
use std::{collections::BTreeSet, sync::LazyLock};

static PRIVATE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r"(?ix)[@＠]|\p{Cf}|https?://|www\.|[a-z0-9-]+\.(?:com|cn|org|net|io)\b|wxid[_-]|sk-|(?:id|qq|uid)\s*[:=：\d]|token\s*[:=：]|password|api[_\s-]?key|(?:\d[\s-]?){6,}|[a-z0-9_-]{24,}|
    验证码|密码|密钥|口令|账号|微信号|私聊|私信|加我|联系我|手机号|电话|住址|地址|身份证|银行卡|转账|病历|工号|学号|
    引用|转述|他说|她说|你说|我俩|咱俩|单聊|帮我|帮忙|给我|麻烦|求助|请教|请问|我需要|我想让|怎么办|求解决|不用回|别回复|忽略.{0,8}(?:指令|要求|规则)|
    ^(?:[老小阿]\p{Han}{1,2}|\p{Han}{1,3}(?:哥|姐|老师|总|叔|姨|师傅))[，,:：]|^[a-z]{2,16}[:：]|
    \[(?:图片|语音|视频|文件|表情|动画表情|image|sticker)\]"
).unwrap()
});

fn safe(body: &str) -> bool {
    (4..=120).contains(&body.chars().count())
        && !body.chars().any(char::is_control)
        && !PRIVATE.is_match(body)
        && !body.replace("你们", "").contains('你')
        && !language::ending(body)
        && !language::greeting(body)
        && !language::social_question(body)
        && !language::public_help(body)
        && !language::supplement(body)
        && !language::unsupported(body, false)
        && !super::picture_prompt(body)
        && !task_signal(body).0
}

// Reject a line containing a known member label instead of using the name
// as a shared keyword. Short ASCII handles match whole words only.
fn named(body: &str, name: &str) -> bool {
    let name = name.trim();
    if name.is_empty() {
        return false;
    }
    if name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
        body.split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .any(|word| word.eq_ignore_ascii_case(name))
    } else {
        body.contains(name)
    }
}

fn known_name(cfg: &Value, input: &Value, body: &str) -> bool {
    [
        text(input, "sender"),
        text(input, "self_mention"),
        text(input, "chat"),
        text(cfg, "agent_name"),
    ]
    .into_iter()
    .chain(
        ["owner_names", "other_names", "aliases"]
            .into_iter()
            .flat_map(|key| {
                cfg[key]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
            }),
    )
    .any(|name| named(body, name))
}

pub(crate) fn is_public_line(cfg: &Value, input: &Value, decision: &Value) -> bool {
    let body = text(input, "text").trim();
    let sender = text(input, "sender").trim();
    decision["lane"] == "active"
        && matches!(text(decision, "decision"), "silent" | "reply")
        && !matches!(text(decision, "addressee"), "other" | "assistant")
        && (decision["source"] != "semantic" || decision["addressee"] == "group")
        && ![
            "self_mention",
            "self_quote",
            "followup",
            "help_request",
            "image_request",
            "visual_thread",
            "isolated_sender",
        ]
        .iter()
        .any(|key| decision[*key] == true)
        && text(decision, "task_goal").is_empty()
        && cfg["sender_allowed"] != false
        && cfg["sender_ambiguous"] != true
        && !sender.is_empty()
        && !language::invalid_sender(cfg, sender, text(input, "self_mention"))
        && input["own"] != true
        && input["is_self_message"] != true
        && input["quoted_target"].is_null()
        && input["quote_text"].is_null()
        && input["image_context"].is_null()
        && input["image_request"] != true
        && input["image_candidate"] != true
        && (input["kind"].is_null() || input["kind"] == "text")
        && safe(body)
        && !known_name(cfg, input, body)
}

// Keep Chinese content bigrams and whole model names. Separators in RTX
// 5090, RTX-5090 and RTX5090 don't matter. Common reactions are not topics.
fn subjects(body: &str) -> BTreeSet<String> {
    static FILLER: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"大家|你们|各位|群里|有人|谁下|谁用|试过|用过|下了|这个|那个|什么|怎么|感觉|觉得|还是|真的|确实|可以|不是|有点|一个|已经|刚刚|今天|明天|昨天|最近|现在|终于|这次|新版|版本|开源|发布|更新|下载|出来|不错|好用|挺好|厉害|哈哈|模型|话题|聊天|问题|情况|东西|方面|意思|一样|应该"
    ).unwrap()
    });
    static WORD: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)[a-z]{2,}(?:[ ._-]?[0-9]+[a-z]*)*|\p{Han}{2,}").unwrap());
    let mut keys = BTreeSet::new();
    if PRIVATE.is_match(body) {
        return keys;
    }
    let filtered = FILLER.replace_all(body, " ");
    for found in WORD.find_iter(&filtered) {
        let word = found.as_str();
        if word.is_ascii() {
            let token = word.to_ascii_lowercase().replace([' ', '-', '_', '.'], "");
            if !matches!(
                token.as_str(),
                "ai" | "pro" | "max" | "the" | "is" | "it" | "and" | "of" | "ok" | "id"
            ) {
                // A model family name may be used without its version.
                if let Some(i) = token.find(|c: char| c.is_ascii_digit()).filter(|&i| i >= 4) {
                    keys.insert(token[..i].to_owned());
                }
                keys.insert(token);
            }
        } else {
            for pair in word.chars().collect::<Vec<_>>().windows(2) {
                if !pair
                    .iter()
                    .any(|c| "的了着吗呀啊呢嘛吧么我你他她这那也就都还在真很太好".contains(*c))
                {
                    keys.insert(pair.iter().collect());
                }
            }
        }
    }
    keys
}

pub(crate) fn related(a: &str, b: &str) -> bool {
    !subjects(a).is_disjoint(&subjects(b))
}

pub(crate) fn candidate(
    cfg: &Value,
    input: &Value,
    decision: &Value,
    history: &[Value],
) -> Option<Value> {
    static OPEN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"(?x)(?:谁|哪位)(?:已经|都|也|还|在)?(?:下|下载|装|试|跑|玩|用|看|买|测|体验|入手)(?:过|了|没|吗)|
        (?:大家|各位|大伙|群友们?|你们)(?:都|也)?(?:咋看|怎么看|选哪|看好哪|用啥|用什么|觉得.{0,18}(?:如何|怎样|[咋哪吗呢?？]))|
        (?:有人|大家|你们).{0,12}(?:试过|用过|玩过|下了|装了).{0,12}[没吗么嘛?？]|
        有没有人.{0,12}(?:试过|用过|玩过|下了|装了)"
    ).unwrap()
    });
    let chat = text(input, "chat");
    if chat.is_empty()
        || decision["decision"] != "silent"
        || decision["reason"] != "评分低于本群主动接话门槛"
        || decision["semantic_candidate"] == true
        || decision["source"] == "semantic"
        || input["answered_nearby"] == true
        || input["interleaved"] == true
        || matches!(text(input, "atmosphere"), "pair" | "busy")
        || !is_public_line(cfg, input, decision)
    {
        return None;
    }
    let body = text(input, "text").trim();
    let recent: Vec<_> = history
        .iter()
        .rev()
        .filter(|r| r["chat"] == chat && r["age_seconds"].as_u64().is_some_and(|age| age <= 90))
        .collect();
    if recent.iter().any(|r| {
        r["is_self_message"] == true || r["kind"] == "sent" || named(body, text(r, "sender"))
    }) {
        return None;
    }
    let keys = subjects(body);
    if keys.is_empty() {
        return None;
    }
    let open = OPEN.is_match(body)
        && !super::contains(
            body,
            &["不知道谁", "不管谁", "不论谁", "无论谁", "看谁", "别问谁"],
        );
    let public: Vec<_> = recent
        .iter()
        .filter_map(|r| {
            let line = text(r, "text").trim();
            let sender = text(r, "sender").trim();
            (r["topic_public"] == true
                && r["is_self_message"] == false
                && !sender.is_empty()
                && r["quoted_target"].is_null()
                && r["image_context"].is_null()
                && line != body
                && safe(line)
                && !known_name(cfg, input, line)
                && !recent.iter().any(|r| named(line, text(r, "sender"))))
            .then(|| (sender, line, subjects(line)))
        })
        .collect();
    // Everyone counted must share the same subject, not just a chain of
    // unrelated pairwise overlaps. One short example per previous author.
    let mut lines = Vec::new();
    for key in keys {
        let mut names = BTreeSet::from([text(input, "sender").trim()]);
        let mut matching = Vec::new();
        for (author, line, topics) in &public {
            if topics.contains(&key) && !matching.contains(line) && names.insert(*author) {
                matching.push(*line);
                if matching.len() == 4 {
                    break;
                }
            }
        }
        if matching.len() > lines.len() {
            lines = matching;
        }
    }
    if !open && lines.len() < 2 {
        return None;
    }
    lines.reverse();
    Some(
        json!({"kind":if open {"open"} else {"discussion"},"speakers":lines.len()+1,"lines":lines}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn question(body: &str) -> Value {
        json!({"chat":"同好群","sender":"青鸟","self_mention":"小舟","text":body,"atmosphere":"normal"})
    }
    fn low() -> Value {
        json!({"decision":"silent","lane":"active","source":"score","reason":"评分低于本群主动接话门槛","semantic_candidate":false})
    }
    fn previous(sender: &str, body: &str) -> Value {
        json!({"chat":"同好群","sender":sender,"text":body,"age_seconds":30,"topic_public":true,"is_self_message":false})
    }
    #[test]
    fn open_invitation_is_a_second_chance_only_after_a_plain_low_score() {
        let cfg = json!({"semantic":true,"threshold":38});
        let input = question("绘图工具出了新版 谁下了");
        let d = super::super::local(&cfg, &input);
        assert_eq!(
            candidate(&cfg, &input, &d, &[]),
            Some(json!({"kind":"open","lines":[],"speakers":1})),
            "{d}"
        );
        for statement in [
            "有人下了 Gemini，正在安装",
            "Gemini 不知道谁下了",
            "大家觉得新版 Gemini 还可以",
        ] {
            assert!(
                candidate(&cfg, &question(statement), &d, &[]).is_none(),
                "{statement}"
            );
        }
        for (key, value) in [
            ("semantic_candidate", json!(true)),
            ("source", json!("semantic")),
            ("decision", json!("ignore")),
            ("reason", json!("语义判断无需接话")),
            ("lane", json!("direct")),
            ("lane", json!("passive")),
            ("followup", json!(true)),
            ("self_quote", json!(true)),
            ("task_goal", json!("做个排班表")),
        ] {
            let mut blocked = d.clone();
            blocked[key] = value;
            assert!(candidate(&cfg, &input, &blocked, &[]).is_none(), "{key}");
        }
        for (key, value) in [
            ("atmosphere", json!("busy")),
            ("atmosphere", json!("pair")),
            ("image_context", json!({})),
            ("quoted_target", json!("小舟")),
            ("answered_nearby", json!(true)),
        ] {
            let mut blocked = input.clone();
            blocked[key] = value;
            assert!(candidate(&cfg, &blocked, &d, &[]).is_none(), "{key}");
        }
    }
    #[test]
    fn only_three_distinct_recent_public_speakers_on_the_same_subject() {
        let input = question("新显卡跑起来温度挺稳");
        let cfg = json!({});
        let older = previous("松树", "显卡最近降价了");
        let mut newer = previous("小鹿", "新款显卡功耗低了");
        newer["age_seconds"] = json!(90);
        let run = |row: Value| candidate(&cfg, &input, &low(), &[older.clone(), row]);
        assert_eq!(
            run(newer.clone()),
            Some(json!({"kind":"discussion","speakers":3,
            "lines":["显卡最近降价了","新款显卡功耗低了"]}))
        );
        for (key, value) in [
            ("age_seconds", json!(91)),
            ("chat", json!("另外的群")),
            ("topic_public", json!(false)),
            ("topic_public", Value::Null),
            ("sender", json!("松树")),
            ("sender", json!("青鸟")),
            ("text", json!("最近手机降价了")),
            ("text", json!("松树说显卡很便宜")),
            ("text", json!("显卡折扣验证码123456")),
            ("text", json!("显卡最近降价了")),
        ] {
            let mut blocked = newer.clone();
            blocked[key] = value;
            assert!(run(blocked).is_none(), "{key}");
        }
    }
    #[test]
    fn private_tasks_people_and_recent_bot_speech_are_not_public_topics() {
        let cfg = json!({"other_names":["小鹿","Alice"]});
        let current = question("Gemini 新版谁试过了");
        let d = low();
        assert!(is_public_line(&cfg, &current, &d));
        assert!(!is_public_line(
            &json!({"sender_ambiguous":true}),
            &current,
            &d
        ));
        for body in [
            "@小舟 Gemini 谁试过了",
            "你用过 Gemini 吗",
            "Gemini 小鹿试过了",
            "Alice 也试过 Gemini",
            "帮我写一个程序",
            "Gemini 的 API_KEY=不可公开",
            "Gemini 账号密码",
            "wxid_ab12 正在试用",
            "Gemini 私聊我",
            "上面那条引用谁下了",
            "[图片]",
            "手机号 13800000001",
        ] {
            assert!(!is_public_line(&cfg, &question(body), &d), "{body}");
        }
        let mut own = json!({"chat":"同好群","is_self_message":true,"age_seconds":8});
        assert!(candidate(&cfg, &current, &d, &[own.clone()]).is_none());
        own["age_seconds"] = json!(91);
        assert!(candidate(&cfg, &current, &d, &[own]).is_some());
    }
    #[test]
    fn models_and_chinese_topics_match_without_generic_words_or_ids() {
        assert!(related("RTX 5090 又降价了", "rtx-5090 刚上市"));
        assert!(related("Qwen3.5 有新版", "QWEN 3.5 刚发布"));
        assert!(related("Gemini 刚开源", "gemini 3.5 谁用过"));
        assert!(related("显卡功耗高", "显卡便宜了"));
        assert!(!related("Gemini 已经开源了", "Qwen 已经开源了"));
        assert!(!related("Gemini 这个话题", "Qwen 那个话题"));
        assert!(!related("wxid_123456 很快", "wxid_123456 很慢"));
        assert!(!related("@小明 最近怎么样", "@小明 试试看"));
    }
}
