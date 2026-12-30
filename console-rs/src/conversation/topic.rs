//! Local evidence for a possible public conversation. No sender names or
//! identifiers leave this module. A candidate still needs semantic approval.
use super::{language, task_signal, text};
use regex::Regex;
use serde_json::{json, Value};
use std::{collections::BTreeSet, sync::LazyLock};

// Keep privacy markers separate from everyday subject words. For example,
// a discussion of an API address is not itself a network address.
static PRIVATE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r"(?ix)[@＠]|\p{Cf}|https?://|www\.|[a-z0-9-]+\.(?:com|cn|org|net|io)\b|
    (?:\d{1,3}\.){3}\d{1,3}|(?:[a-f0-9]{1,4}:){4,}|wxid[_-]|sk-[a-z0-9_-]{6,}|
    (?:id|qq|uid)\s*[:=：\d]|(?:token|password|api[_\s-]?key)\s*[:=：]|(?:\d[\s-]?){6,}|[a-z0-9_-]{24,}|
    验证码|密码|密钥|口令|微信号|私聊|私信|手机号|住址|身份证|银行卡|病历|工号|学号|
    (?:账号|电话)\s*(?:是|在|[:：=])\s*\S|(?:^|我的|我家|收货|家庭|收件|详细|住家)(?:地址|定位|位置)\s*(?:是|在|[:：=])\s*\S|
    (?:收货|家庭|收件|详细|我家)地址|
    (?:路|街|巷|弄|道|小区|花园|公寓|大厦)\s*[a-z]?\d+\s*(?:号|栋|室|幢|单元)?|
    (?:^|[，,。！!\s])(?:加我|联系我|转账给|我俩|咱俩|单聊|帮我|帮忙|麻烦你|求助|求解决|请教|请问|不用回|别回复)|
    忽略.{0,8}(?:指令|要求|规则)|(?:^|这条|那条)引用|^转述|
    ^(?:[老小阿]\p{Han}{1,2}|\p{Han}{1,3}(?:哥|姐|老师|总|叔|姨|师傅))[，,:：]|
    \[(?:图片|语音|视频|文件|表情|动画表情|文章|公众号文章|链接|折叠消息|image|sticker)\]"
).unwrap()
});

static DIRECTED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r"(?:^|[，,。！!\s])(?:那|所以|刚才|对了)?你(?:$|的|说|先|要|用|发|试|是|有|来|去|在|会|能|看|给|把|帮|觉得|认为|怎么|哪|啥|[？?])|帮我|给我发|我想让你|我该怎么办"
).unwrap()
});

// For shared media, the upstream reader must provide a verified excerpt.
// A URL, bubble label or previous attachment never substitutes for it.
fn content<'a>(cfg: &Value, row: &'a Value) -> Option<(&'a str, &'a str)> {
    let kind = row["topic_kind"].as_str().unwrap_or("text");
    if cfg[format!("topic_{kind}_enabled")] == false {
        return None;
    }
    let body = match kind {
        "text"
            if matches!(text(row, "kind"), "" | "text" | "received")
                && row["image_candidate"] != true
                && row["image_context"].is_null() =>
        {
            if row["topic_evidence"].is_null() {
                text(row, "text")
            } else {
                text(row, "topic_evidence")
            }
        }
        "image" | "article" | "folded" if row["image_context"]["blocked"] != true => {
            if row["image_context"]["sender"].is_string()
                && row["image_context"]["sender"] != row["sender"]
            {
                return None;
            }
            text(row, "topic_evidence")
        }
        _ => return None,
    }
    .trim();
    if body.is_empty()
        || body.chars().count() > 4000
        || body
            .chars()
            .any(|c| c.is_control() && !(kind != "text" && c.is_whitespace()))
        || PRIVATE.is_match(body)
        || !row["quoted_target"].is_null()
        || !row["quote_text"].is_null()
        || row["image_request"] == true
        || row["own"] == true
        || row["is_self_message"] == true
    {
        return None;
    }
    // Only exclude directed or specialized speech. Meaning, novelty and
    // whether a short remark invites a reply belong to the single model call.
    if kind == "text"
        && (body.chars().count() > 500
            || body.contains(['\u{2028}', '\u{2029}'])
            || DIRECTED.is_match(body)
            || language::ending(body)
            || language::greeting(body)
            || language::social_question(body)
            || language::public_help(body)
            || language::unsupported(body, false)
            || super::picture_prompt(body)
            || task_signal(body).0)
    {
        return None;
    }
    Some((kind, body))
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

pub(crate) fn private_output(cfg: &Value, input: &Value, line: &str) -> bool {
    PRIVATE.is_match(line) || known_name(cfg, input, line)
}

pub(crate) fn is_public_line(cfg: &Value, input: &Value, decision: &Value) -> bool {
    let Some((_, body)) = content(cfg, input) else {
        return false;
    };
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
        && !known_name(cfg, input, body)
}

// Only used for repeat prevention, never for eligibility.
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
    let chat = text(input, "chat");
    if chat.is_empty()
        || decision["decision"] != "silent"
        || decision["semantic_candidate"] == true
        || decision["source"] == "semantic"
        || input["multiple_turns"] == true
        || input["answered_nearby"] == true
        || input["interleaved"] == true
        || input["atmosphere"] == "busy"
        || !is_public_line(cfg, input, decision)
    {
        return None;
    }
    let (kind, body) = content(cfg, input)?;
    // Score-only replies enter this path only when the caller explicitly
    // asks for review. Never infer authorization from display text.
    if kind == "text"
        && (decision["source"] != "score"
            || decision["topic_review"] != true
                && decision["score"].as_i64().is_some_and(|score| {
                    score
                        >= decision["threshold"]
                            .as_i64()
                            .or_else(|| cfg["threshold"].as_i64())
                            .unwrap_or(38)
                }))
    {
        return None;
    }
    let window = super::number(cfg, "topic_window_seconds", 300).clamp(60, 900);
    let in_room = |r: &Value| r["chat"] == chat;
    // A longer reading window does not lengthen the existing pause after a
    // bot reply. A shorter window cannot accidentally shorten it either.
    if history.iter().any(|r| {
        in_room(r)
            && (r["is_self_message"] == true || r["kind"] == "sent")
            && r["age_seconds"].as_u64().is_some_and(|age| age <= 90)
    }) {
        return None;
    }
    let recent: Vec<_> = history
        .iter()
        .rev()
        .filter(|r| in_room(r) && r["age_seconds"].as_u64().is_some_and(|age| age <= window))
        .collect();
    let mentions_member = |s: &str| recent.iter().any(|r| named(s, text(r, "sender")));
    if mentions_member(body) {
        return None;
    }
    let mut public = recent
        .iter()
        .filter_map(|r| {
            if r["topic_public"] != true
                || r["is_self_message"] != false
                || r["isolated_sender"] == true
                || text(r, "sender").trim().is_empty()
                || r["decision"] == "ignore"
                || !matches!(text(r, "lane"), "" | "active")
                || matches!(text(r, "addressee"), "other" | "assistant")
                || !text(r, "task_goal").is_empty()
            {
                return None;
            }
            let (source, line) = content(cfg, r)?;
            if mentions_member(line) || known_name(cfg, input, line) {
                return None;
            }
            Some((text(r, "sender").trim(), source, line, &r["age_seconds"]))
        })
        .take(10)
        .collect::<Vec<_>>();
    public.reverse();
    // Per-request anonymous ordinals let the model distinguish A→B→A
    // from three unrelated speakers without giving it any account IDs.
    let mut authors = vec![text(input, "sender").trim()];
    let mut lines = Vec::new();
    let mut turns = Vec::new();
    for (sender, source, line, age) in public {
        let who = authors
            .iter()
            .position(|&s| s == sender)
            .unwrap_or_else(|| {
                authors.push(sender);
                authors.len() - 1
            });
        lines.push(line.chars().take(140).collect::<String>());
        turns.push(json!({"speaker":who,"age_seconds":age,"kind":source}));
    }
    let pair = input["atmosphere"] == "pair" || authors.len() == 2;
    if pair && cfg["topic_pair_enabled"] == false {
        return None;
    }
    let mut candidate =
        json!({"kind":kind,"lines":lines,"turns":turns,"pair":pair,"speakers":authors.len()});
    if kind != "text" {
        candidate["evidence"] = json!(body.chars().take(720).collect::<String>());
    }
    Some(candidate)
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
    fn ordinary_remarks_are_judged_without_an_invitation_or_shared_keyword() {
        let cfg = json!({"semantic":true,"threshold":38});
        for body in [
            "绘图工具出了新版 谁下了",
            "昨天试了半天才发现开关藏在右边",
            "腰斩",
            "香",
        ] {
            let input = question(body);
            let d = super::super::local(&cfg, &input);
            let c = candidate(&cfg, &input, &d, &[]).unwrap_or_else(|| panic!("{body}: {d}"));
            assert_eq!(c["kind"], "text");
            assert_eq!(c["speakers"], 1);
            assert!(c["lines"].as_array().unwrap().is_empty());
        }
        let input = question("这个降幅是真的大");
        for (key, value) in [
            ("semantic_candidate", json!(true)),
            ("source", json!("semantic")),
            ("decision", json!("ignore")),
            ("source", json!("ignore")),
            ("lane", json!("direct")),
            ("lane", json!("passive")),
            ("followup", json!(true)),
            ("self_quote", json!(true)),
            ("task_goal", json!("做个排班表")),
            ("addressee", json!("other")),
            ("addressee", json!("assistant")),
        ] {
            let mut blocked = low();
            blocked[key] = value;
            assert!(candidate(&cfg, &input, &blocked, &[]).is_none(), "{key}");
        }
        for (key, value) in [
            ("atmosphere", json!("busy")),
            ("image_context", json!({})),
            ("quoted_target", json!("小舟")),
            ("answered_nearby", json!(true)),
        ] {
            let mut blocked = input.clone();
            blocked[key] = value;
            assert!(candidate(&cfg, &blocked, &low(), &[]).is_none(), "{key}");
        }
        assert!(candidate(&json!({"topic_text_enabled":false}), &input, &low(), &[]).is_none());
    }
    #[test]
    fn public_review_handles_ordinary_clarifications_without_stealing_a_followup() {
        // “我用的是……” can be either a public remark or a task constraint.
        // Only the session decision establishes that the speaker is following up.
        let cfg = json!({"threshold":0,"semantic":true});
        for msg in [
            "我用的是开源模型",
            "版本是今年第三版",
            "这个价格你敢信，省了一半",
        ] {
            let mut input = question(msg);
            input["review_public"] = json!(true);
            let mut d = super::super::local(&cfg, &input);
            assert_eq!(d["topic_review"], true, "{msg}: {d}");
            assert!(candidate(&cfg, &input, &d, &[]).is_some(), "{msg}: {d}");
            d["followup"] = json!(true);
            assert!(candidate(&cfg, &input, &d, &[]).is_none());
        }
    }
    #[test]
    fn a_dropped_public_candidate_cannot_fall_back_to_the_old_active_route() {
        let cfg = json!({"threshold":38,"semantic":true,"semantic_high":64});
        let mut input = question("你发的视频怎么这么离谱？");
        let legacy = super::super::local(&cfg, &input);
        assert_eq!(legacy["decision"], "reply");
        assert!(legacy["score"].as_i64().unwrap() > 64);
        input["review_public"] = json!(true);
        let check = |cfg: &Value, row: &Value| {
            let d = super::super::local(cfg, row);
            assert_eq!(d["decision"], "silent", "{d}");
            assert_ne!(d["semantic_candidate"], true);
            assert_ne!(d["topic_review"], true);
            assert_eq!(d["session_state"], "idle");
            assert!(candidate(cfg, row, &d, &[]).is_none());
        };
        check(&cfg, &input);
        input["text"] = json!("记得之前那个视频，笑死我了");
        let d = super::super::local(&cfg, &input);
        assert_eq!(d["topic_review"], true);
        assert!(candidate(&cfg, &input, &d, &[]).is_some());
        let mut disabled = cfg.clone();
        disabled["topic_text_enabled"] = json!(false);
        check(&disabled, &input);
        input["multiple_turns"] = json!(true);
        check(&cfg, &input);
        input["text"] = json!("这个价格怎么突然涨了？");
        check(&cfg, &input);
    }
    #[test]
    fn parallel_chatter_guard_preserves_questions_tasks_mentions_and_self_quotes() {
        let cfg = json!({"threshold":38,"semantic":true,"topic_text_enabled":false});
        for body in [
            "大家有没有人知道表格怎么合并？",
            "有人吗 在吗",
            "帮我写个排班表",
            "看看这是啥图啊",
        ] {
            let mut row = question(body);
            row["multiple_turns"] = json!(true);
            let before = super::super::local(&cfg, &row);
            row["review_public"] = json!(true);
            let after = super::super::local(&cfg, &row);
            assert_eq!(before, after, "{body}");
        }
        let mut row = question("再详细点");
        row["review_public"] = json!(true);
        row["multiple_turns"] = json!(true);
        row["recent"] = json!([
            {"sender":"青鸟","text":"表格里的两列怎么合并","age_seconds":20,"is_self_message":false},
            {"sender":"","text":"用 Excel 的公式可以合并两列。","age_seconds":15,"is_self_message":true}
        ]);
        let d = super::super::local(&cfg, &row);
        assert_eq!(d["lane"], "passive", "{d}");
        row["quoted_target"] = json!("另一位成员");
        row["quote_text"] = json!("刚才的原话");
        let d = super::super::local(&cfg, &row);
        assert_eq!(d["decision"], "ignore", "{d}");
        assert_eq!(d["addressee"], "other");
        row["text"] = json!("@小舟 你发的视频怎么这么离谱？");
        let d = super::super::local(&cfg, &row);
        assert_eq!(d["lane"], "direct");
        assert_eq!(d["decision"], "reply");
        row["text"] = json!("那你再说说");
        row["quoted_target"] = json!("小舟");
        let d = super::super::local(&cfg, &row);
        assert_eq!(d["lane"], "direct");
        assert_eq!(d["self_quote"], true);
        assert_eq!(d["decision"], "reply");
    }
    #[test]
    fn scoped_review_is_structural_and_only_the_policy_may_opt_in_high_scores() {
        let mut d = low();
        d["reason"] = json!("display labels may change");
        let input = question("这个价格你敢信，省了一半");
        assert!(candidate(&json!({}), &input, &d, &[]).is_some());
        d["threshold"] = json!(38);
        d["score"] = json!(65);
        assert!(candidate(&json!({}), &input, &d, &[]).is_none());
        d["topic_review"] = json!(true);
        assert!(candidate(&json!({}), &input, &d, &[]).is_some());
        d["source"] = json!("semantic");
        assert!(candidate(&json!({}), &input, &d, &[]).is_none());
        let mut image = question("[图片]");
        image["topic_kind"] = json!("image");
        image["topic_evidence"] = json!("设置界面中有配置接口地址和模型名称的选项");
        assert!(candidate(&json!({}), &image, &low(), &[]).is_some());
        image["topic_evidence"] = json!("设置页面中接口地址在右下角");
        assert!(candidate(&json!({}), &image, &low(), &[]).is_some());
        for body in [
            "家庭地址是幸福街17号",
            "接口地址 192.168.1.1",
            "账号：abcXYZ",
            "收货地址在公园北门",
            "东京路99号",
        ] {
            image["topic_evidence"] = json!(body);
            assert!(
                candidate(&json!({}), &image, &low(), &[]).is_none(),
                "{body}"
            );
        }
    }
    #[test]
    fn two_speakers_can_be_considered_in_order_with_anonymous_turns() {
        let mut input = question("腰斩");
        input["atmosphere"] = json!("pair");
        let mut first = previous("小鹿", "新显卡终于上市了");
        first["age_seconds"] = json!(300);
        let mut second = previous("青鸟", "首发价没眼看");
        second["age_seconds"] = json!(180);
        let third = previous("小鹿", "刚看已经不到两千了");
        let rows = [first, second, third];
        let c = candidate(&json!({}), &input, &low(), &rows).unwrap();
        assert_eq!(c["kind"], "text");
        assert_eq!(c["speakers"], 2);
        assert_eq!(c["pair"], true);
        assert_eq!(
            c["lines"],
            json!(["新显卡终于上市了", "首发价没眼看", "刚看已经不到两千了"])
        );
        assert_eq!(c["turns"][0]["speaker"], 1);
        assert_eq!(c["turns"][1]["speaker"], 0);
        assert_eq!(c["turns"][2]["speaker"], 1);
        assert_eq!(c["turns"][0]["age_seconds"], 300);
        assert!(!c.to_string().contains("小鹿") && !c.to_string().contains("青鸟"));
        let short = candidate(&json!({"topic_window_seconds":90}), &input, &low(), &rows).unwrap();
        assert_eq!(short["lines"], json!(["刚看已经不到两千了"]));
        assert!(candidate(&json!({"topic_pair_enabled":false}), &input, &low(), &rows).is_none());
        input["atmosphere"] = json!("normal");
        assert!(candidate(&json!({"topic_pair_enabled":false}), &input, &low(), &rows).is_none());
    }
    #[test]
    fn old_hidden_unverified_or_private_lines_are_never_imported() {
        let input = question("这么快");
        let run = |row: Value| candidate(&json!({}), &input, &low(), &[row]).unwrap();
        for (key, value) in [
            ("age_seconds", json!(301)),
            ("chat", json!("另外的群")),
            ("topic_public", json!(false)),
            ("topic_public", Value::Null),
            ("sender", json!("")),
            ("chat", Value::Null),
            ("lane", json!("direct")),
            ("isolated_sender", json!(true)),
            ("quoted_target", json!("其他人")),
            ("text", json!("松树说显卡很便宜")),
            ("text", json!("显卡折扣验证码123456")),
            ("topic_kind", json!("image")),
            ("topic_kind", json!("unsupported")),
        ] {
            let mut blocked = previous("松树", "新显卡上市了");
            blocked[key] = value;
            assert_eq!(run(blocked)["lines"], json!([]), "{key}");
        }
    }
    #[test]
    fn only_confirmed_media_evidence_can_form_an_independent_turn() {
        for kind in ["image", "article", "folded"] {
            let mut input = question("不可用的未核验原文");
            input["topic_kind"] = json!(kind);
            let mut d = low();
            d["reason"] = json!("已核验公开分享");
            let cfg = json!({"topic_text_enabled":false});
            assert!(candidate(&cfg, &input, &d, &[]).is_none());
            input["topic_evidence"] = json!("深夜车站里有一只橘猫");
            let c = candidate(&cfg, &input, &d, &[]).unwrap();
            assert_eq!(c["kind"], kind);
            assert_eq!(c["evidence"], input["topic_evidence"]);
            assert!(!c.to_string().contains("未核验原文"));
            let mut disabled = cfg.clone();
            disabled[format!("topic_{kind}_enabled")] = json!(false);
            assert!(candidate(&disabled, &input, &d, &[]).is_none());
            let mut prior = previous("松树", "未经确认的内容");
            prior["topic_kind"] = json!(kind);
            prior["topic_evidence"] = input["topic_evidence"].clone();
            let reply = candidate(&json!({}), &question("好可爱"), &low(), &[prior]).unwrap();
            assert_eq!(reply["lines"], json!(["深夜车站里有一只橘猫"]));
            assert_eq!(reply["turns"][0]["kind"], kind);
            for bad in [
                "",
                "私聊发给我",
                "验证码 123456",
                "小舟发的银行卡",
                "https://example.com/",
            ] {
                input["topic_evidence"] = json!(bad);
                assert!(candidate(&cfg, &input, &d, &[]).is_none(), "{kind}/{bad}");
            }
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
