//! Natural speech uses one style budget for the prompt and the final text.
//! Keep confirmed facts intact; never synthesize a personal anecdote.
use super::{contains, enabled, language, number, recent, text};
use regex::Regex;
use serde_json::Value;
use std::sync::LazyLock;

fn task(message: &str) -> bool {
    contains(
        &message.to_lowercase(),
        &[
            "excel",
            "wps",
            "vba",
            "sql",
            "python",
            "docker",
            "接口",
            "服务器",
            "数据库",
            "脚本",
            "代码",
            "编程",
            "公式",
            "函数",
            "宏命令",
            "表格",
            "统计",
            "报错",
            "故障",
            "排查",
            "配置",
            "部署",
            "设置",
            "操作步骤",
            "具体步骤",
            "详细",
            "怎么解决",
            "怎么办",
            "怎么做",
            "如何",
            "教程",
            "方案",
            "写个",
            "写一",
            "总结",
            "分析",
            "计算",
            "修复",
            "安装",
            "原理",
            "解释一下",
            "帮我整理",
            "举个例子",
            "详细讲",
            "对比一下",
        ],
    )
}
fn equipment_followup(input: &Value, d: &Value) -> bool {
    d["followup"] == true
        && recent(input).last().is_some_and(|r| {
            r["is_self_message"] == true
                && language::equipment_detail(text(input, "text"), text(r, "text"))
        })
}

fn describe_photo(cfg: &Value, input: &Value, d: &Value) -> bool {
    (d["image_request"] == true
        || d["visual_thread"] == true
        || !text(cfg, "photo_evidence").is_empty())
        && super::picture_description(&language::writer_text(cfg, input, d))
}

fn max_chars(cfg: &Value, input: &Value, d: &Value) -> (bool, usize) {
    let current = text(input, "text");
    let casual = number(cfg, "casual_max_chars", 36).clamp(8, 200);
    if short_salutation(cfg, input, d) {
        let limit = casual.min(number(cfg, "greeting_max_chars", 16).clamp(4, 60));
        return (false, limit as usize);
    }
    let detailed = describe_photo(cfg, input, d)
        || equipment_followup(input, d)
        || !text(d, "task_goal").is_empty()
        || d["help_request"] == true
        || task(current)
        || (d["topic"] == "same"
            && !language::social_question(current)
            && recent(input)
                .iter()
                .rev()
                .take(2)
                .any(|r| task(text(r, "text"))));
    if detailed {
        (
            true,
            number(cfg, "technical_max_chars", 180).clamp(30, 1000) as usize,
        )
    } else {
        (false, casual as usize)
    }
}

fn extension_offer(body: &str) -> bool {
    contains(
        body,
        &["给你", "帮你", "让你", "我来", "我能做什么", "我可以接"],
    ) && contains(
        &body.to_lowercase(),
        &[
            "开发",
            "功能",
            "接入",
            "接口",
            "api",
            "对接",
            "插件",
            "扩展",
            "工具",
            "接个",
            "加个模块",
        ],
    ) && !contains(
        body,
        &[
            "详细",
            "完整",
            "分步骤",
            "具体步骤",
            "代码",
            "教程",
            "列出来",
            "逐条",
            "示例",
        ],
    )
}

pub(super) fn instruction(cfg: &Value, input: &Value, d: &Value) -> String {
    if !enabled(cfg, "natural_voice", true) {
        return String::new();
    }
    let (detailed, limit) = max_chars(cfg, input, d);
    let offer = extension_offer(text(input, "text"));
    let description = describe_photo(cfg, input, d);
    let mut line = if description {
        format!("对方明确请你描述图片，最多 {limit} 字。先说是什么，再用一两句带出最能说明主体的可见细节。只说有依据的内容，别重复上次的短答。")
    } else if equipment_followup(input, d) {
        let brief = limit.min(90);
        format!("对方在补充刚才问过的设备。接着原问题说一两句，最多 {brief} 字。只给出已能确认的判断和一个具体验证方法。只有品牌和品类、缺少型号时别断言兼容性，别编造功能或参数。说完完整的句子。")
    } else if offer {
        let brief = limit.min(60);
        format!("这次新问的是对方愿意动手补功能。像和一起做项目的群友商量，只回一两句，总共最多 {brief} 字。第一句直接提议接什么数据或功能，顺带说清需要什么输入，结果怎么传给回复流程。把缺的环节自然带出来就够了。不要复述上次的拒绝，不讨论未问的平台配置或授权，不许诺告诉你接口就能调用。")
    } else if detailed {
        format!("本次是具体问题，最多 {limit} 字。先给结论，再挑最有用的一步说明，沿用对方说的条件，别重述整道题。")
    } else {
        format!("这是日常聊天，最多 {limit} 字。尽量一句说完，接住对方的语气和情绪。招呼可以随口应一声。被问到近况只说真实的聊天当下，别杜撰线下生活，别主动介绍功能。")
    };
    if enabled(cfg, "avoid_service_tone", true) {
        line.push_str("像平等的群友接话，省略客服式开场、自我介绍、敬语套话和邀约式结尾。不要反复叫名字或用固定的招呼。上下文已知的信息不用重复问，缺条件时只问缺的那一项，别加“发我就能帮你算”之类的尾巴。");
    }
    if enabled(cfg, "casual_brevity", true) && !detailed && !offer {
        line.push_str("短问只接一句有用的话，不重复对方的问题和上一轮的结论。顺着对方的语气聊，不硬加感叹、玩笑或反问。");
        if d["visual_thread"] == true || d["image_request"] == true {
            line.push_str("像一起看图那样说。只点出最显眼或被问到的细节，不逐项描述背景。看不出名字、出处或画面之外的事就直说拿不准。");
        } else if d["continuity_kind"] == "answer" {
            line.push_str("对方已经答了你刚才的问题，沿用这个答案往下说，不重复问。");
        }
    }
    if small_talk(cfg, input, d) {
        line.push_str("对方在随口寒暄，只说当下有没有空，简短自然。省略对方言、拟人动作、工作职责、等人聊天的表演性描写。");
    } else if short_salutation(cfg, input, d) {
        line.push_str("对方只是在打招呼，简短应声就好，不追问来意。");
    } else {
        if detailed && !offer && !description {
            line.push_str("给出能立刻用的做法。涉及数字、分组和轮换时先核算，保持人数和次数准确，不重复罗列已知条件。");
        }
        if d["followup"] == true || d["session_state"] == "engaged" {
            line.push_str(
                "先回应对方这次新问的部分。上轮讲过的限制不用重讲，对方没表现出困扰时别擅自安慰。",
            );
        }
    }
    if enabled(cfg, "style_memory", true) {
        line.push_str(&style_notes(cfg, input));
    }
    if d["session_state"] == "pending" {
        line.push_str("把前一条未答的问题和当前补充一起回应，不假设自己已经回答过。");
    }
    if input["parts"].as_array().is_some_and(|p| p.len() > 1) {
        line.push_str(
            "当前消息合并了对方连发的几句话，结合全部条件只回复一次，优先采用最后的更正。",
        );
    }
    line
}

// A stalled provider must not occupy the whole desktop polling loop for
// an explicit ping. Only answer a bare call or a conventional greeting.
// No local answer to a substantive question, forwarded text or group call.
pub(super) fn quick_greeting(cfg: &Value, input: &Value, d: &Value) -> Option<String> {
    if d["lane"] != "direct"
        || d["self_mention"] != true
        || d["decision"] != "reply"
        || !enabled(cfg, "natural_voice", true)
        || !short_salutation(cfg, input, d)
        || number(cfg, "greeting_timeout_ms", 3500) == 0
    {
        return None;
    }
    let body = language::addressed_text(cfg, input);
    let key = body.trim_end_matches(['！', '!', '?', '？', '。', '~', '～', '呀', '啊', '呢']);
    let text = if matches!(
        key,
        "在干嘛"
            | "忙啥"
            | "在忙啥"
            | "在忙什么"
            | "你在干嘛"
            | "你忙啥"
            | "你在忙什么"
            | "干嘛"
            | "你在做什么"
    ) {
        "没忙啥"
    } else if language::greeting(&body) || body == "[群友刚点名叫你]" {
        "在呢"
    } else {
        return None;
    };
    Some(fit(text, cfg, input, d))
}

fn short_salutation(cfg: &Value, input: &Value, d: &Value) -> bool {
    if d["self_quote"] == true
        || !text(d, "task_goal").is_empty()
        || d["help_request"] == true
        || d["visual_thread"] == true
    {
        return false;
    }
    let line = language::writer_text(cfg, input, d);
    matches!(
        line.as_ref(),
        "[群友刚点名叫你]" | "在干嘛呢" | "在干嘛呢？" | "忙啥呢" | "干嘛呢"
    ) || language::greeting(&line)
        || language::social_question(&line)
}

// Only confirmed outgoing messages from this group contribute to style.
// Never send a quote, sender, or fragment from an unrelated turn to the model.
fn replies<'a>(cfg: &Value, input: &'a Value) -> impl Iterator<Item = &'a str> {
    let count = number(cfg, "style_history_count", 6).clamp(1, 12) as usize;
    recent(input)
        .iter()
        .rev()
        .filter(|r| {
            r["is_self_message"] == true
                && r["age_seconds"].as_u64().is_some_and(|age| age <= 86400)
                && (text(r, "chat").is_empty() || r["chat"] == input["chat"])
                && !matches!(text(r, "decision"), "failed" | "draft" | "uncertain")
        })
        .map(|r| text(r, "text").trim())
        .filter(|s| !s.is_empty())
        .take(count)
}

fn style_notes(cfg: &Value, input: &Value) -> String {
    let history: Vec<_> = replies(cfg, input).collect();
    if history.is_empty() {
        return String::new();
    }
    let mut line = String::from("沿用本群口吻。");
    if history.iter().filter(|s| s.chars().count() < 24).count() * 2 > history.len() {
        line.push_str("最近多用短句，继续简洁，有具体条件时仍需把方法说清。");
    }
    if !enabled(cfg, "avoid_repeat", true) {
        return line;
    }
    let mut openings = vec![];
    for prefix in [
        "在呢",
        "在的",
        "在啊",
        "在呀",
        "可以",
        "没问题",
        "好的",
        "当然",
        "其实",
        "直接",
        "先把",
        "哈哈",
        "这会儿",
        "没忙",
        "刚好",
        "建议",
        "这个",
    ] {
        if history.iter().any(|s| s.starts_with(prefix)) {
            openings.push(prefix);
        }
    }
    if !openings.is_empty() {
        line.push_str(&format!(
            "最近用过这些开头「{}」，这次尽量直接换种表达。",
            openings.join("、")
        ));
    }
    if history.iter().take(2).any(|s| s.ends_with(['?', '？'])) {
        line.push_str("刚反问过，有足够信息就直接回答。");
    }
    if history
        .iter()
        .take(2)
        .any(|s| s.ends_with(['呀', '啊', '嘛', '呢', '啦', '哈', '～', '~']))
    {
        line.push_str("上次句尾带语气词，这次收短。");
    }
    line
}

fn refine_greeting(mut body: String, cfg: &Value, input: &Value, d: &Value) -> String {
    let waiting = enabled(cfg, "avoid_service_tone", true)
        && contains(
            &body,
            &[
                "等你来",
                "等着你",
                "正等你",
                "候着",
                "随时待命",
                "有问必答",
                "等人来",
                "在这儿等",
                "等你发",
                "等你问",
                "等你说",
                "随时为你",
                "随时为您",
            ],
        );
    let normalize = |s: &str| {
        s.trim_matches(|c: char| c.is_whitespace() || "。？?，,~～！!".contains(c))
            .to_lowercase()
    };
    let repeated = enabled(cfg, "style_memory", true) && enabled(cfg, "avoid_repeat", true);
    let used = |candidate: &str| {
        repeated && replies(cfg, input).any(|s| normalize(s) == normalize(candidate))
    };
    if waiting || used(&body) {
        let line = language::writer_text(cfg, input, d);
        let pool: &[&str] = if contains(&line, &["干嘛", "忙", "干啥", "做什么", "干什么", "有空"])
        {
            &["没忙啥", "这会儿有空", "不忙", "刚好有空", "在呢"]
        } else if language::greeting(&line) || line == "[群友刚点名叫你]" {
            &["在呢", "嗯，在", "在啊", "我在", "在的"]
        } else {
            return body;
        };
        if let Some(next) = pool.iter().find(|s| !used(s)) {
            body = next.to_string();
        }
    }
    body
}

fn small_talk(cfg: &Value, input: &Value, d: &Value) -> bool {
    language::social_question(&language::writer_text(cfg, input, d))
}

// Strip standalone descriptions of the assistant's job only from greetings
// about how it's doing. Keep the model's words and never emit an empty reply.
fn conversational_clauses(body: String) -> String {
    static DUTY: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(?:我|也|就|在|平时|一直|主要是|主要|一般|还在|偶尔)*(?:守着?群|在?群里(?:待着|呆着|守着|待命|答疑)|随时待命|有问就答|有问必答|(?:看|收)到消息就(?:回|答)(?:一句|一下)?|帮大家答疑)(?:呢|呀|啊|啦|了)?$").unwrap()
    });
    let mut kept = String::new();
    for part in body.split_inclusive(['，', ',', '。', '！', '!', '；', ';']) {
        let clause = part
            .trim()
            .trim_end_matches(['，', ',', '。', '！', '!', '；', ';'])
            .trim();
        if !DUTY.is_match(clause) {
            kept.push_str(part);
        }
    }
    let remaining = kept.trim().trim_end_matches(['，', ',', '；', ';']).trim();
    if remaining.is_empty() {
        body
    } else {
        remaining.to_owned()
    }
}

fn plain(body: &str) -> String {
    static HEADER: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"^(?:(?:您好|您好呀|亲爱的用户|很高兴为您服务|很荣幸为您服务|感谢您的提问|感谢您的咨询|您的问题我已收到)[，,。！!\s]+)+"
    ).unwrap()
    });
    static FOOTER: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"(?:如(?:果)?(?:您|你)?还有(?:其他|什么|任何)?问题[，,]?)?(?:请随时(?:告诉我|联系我|咨询|提问)|欢迎随时(?:联系我|咨询|提问)|希望(?:以上内容|这)?(?:能|可以)?(?:帮助到|帮到|对)(?:你|您)(?:有所帮助|有帮助)?)[！!。~～\s]*$"
    ).unwrap()
    });
    let no_header = HEADER.replace(body, "");
    let no_footer = FOOTER.replace(&no_header, "");
    let trimmed = no_footer.trim().trim_end_matches(['，', ',']).trim();
    if trimmed.is_empty() {
        body.to_owned()
    } else {
        trimmed.to_owned()
    }
}

pub(super) fn fit(body: &str, cfg: &Value, input: &Value, d: &Value) -> String {
    if !enabled(cfg, "natural_voice", true) {
        return body.to_owned();
    }
    let body = if enabled(cfg, "avoid_service_tone", true) {
        let clean = plain(body);
        if small_talk(cfg, input, d) {
            conversational_clauses(clean)
        } else {
            clean
        }
    } else {
        body.to_owned()
    };
    let body = if short_salutation(cfg, input, d) {
        refine_greeting(body, cfg, input, d)
    } else {
        body
    };
    let (_, limit) = max_chars(cfg, input, d);
    if body.chars().count() <= limit {
        return body;
    }
    // Prefer complete sentences or clauses over a chopped word. Do not
    // split a Unicode scalar or produce a dangling emoji join character.
    let prefix = body.chars().take(limit).collect::<String>();
    if let Some((i, c)) = prefix
        .char_indices()
        .rev()
        .find(|(_, ch)| matches!(ch, '。' | '！' | '？' | '!' | '?' | '\n'))
    {
        let sentence = prefix[..i + c.len_utf8()].trim();
        if !sentence.is_empty() {
            return sentence.to_owned();
        }
    }
    if let Some((head, _)) = prefix.rsplit_once(['，', ',', '；', ';']) {
        let complete = match head.rsplit_once(['，', ',', '；', ';']) {
            Some((before, fragment))
                if [
                    "想要",
                    "要",
                    "如果",
                    "如果要",
                    "想",
                    "要是",
                    "需要",
                    "若要",
                    "至于",
                    "假如",
                    "为了",
                ]
                .iter()
                .any(|word| fragment.trim().starts_with(word))
                    && fragment.chars().count() <= 8 =>
            {
                before
            }
            _ => head,
        };
        if complete.chars().count() >= limit / 3 {
            return format!("{}。", complete.trim_end());
        }
    }
    let cut = prefix.chars().take(limit - 1).collect::<String>();
    format!(
        "{}…",
        cut.trim_end_matches(['\u{200d}', ' ', '，', ',', '：', ':', '。'])
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn equipment_answer_uses_technical_budget_and_drops_dangling_clauses() {
        let cfg = json!({"casual_max_chars":20,"technical_max_chars":100});
        let input = json!({"text":"云杉的灯能吗","recent":[{"is_self_message":true,"text":"你说的是哪款设备？有型号吗？"}]});
        let d = json!({"followup":true});
        let answer = "要看这盏灯的具体型号，要接入，先看看说明书有没有兼容标记。";
        assert_eq!(fit(answer, &cfg, &input, &d), answer);
        assert_eq!(
            fit(answer, &cfg, &json!({"text":"随便聊聊"}), &json!({})),
            "要看这盏灯的具体型号。"
        );
    }
    #[test]
    fn fast_ping_is_bounded_direct_and_opt_in_per_group() {
        let cfg = json!({"greeting_timeout_ms":1200,"greeting_max_chars":6});
        let mut input = json!({"text":"@青禾 在干嘛呢？","self_mention":"青禾","chat":"示例"});
        let d = json!({"self_mention":true,"lane":"direct","decision":"reply"});
        let reply = quick_greeting(&cfg, &input, &d).unwrap();
        assert!(reply.chars().count() <= 6);
        assert!(quick_greeting(&json!({"greeting_timeout_ms":0}), &input, &d).is_none());
        assert!(quick_greeting(&json!({"natural_voice":false}), &input, &d).is_none());
        assert!(
            quick_greeting(&cfg, &input, &json!({"lane":"passive","decision":"reply"})).is_none()
        );
        assert!(quick_greeting(
            &cfg,
            &input,
            &json!({"lane":"direct","self_mention":true,"decision":"silent"})
        )
        .is_none());
        for body in [
            "@青禾 你好，怎么修改表格？",
            "@青禾 在吗 帮我做套预算",
            "@青禾 你吃了吗？",
        ] {
            input["text"] = json!(body);
            assert!(quick_greeting(&cfg, &input, &d).is_none());
        }
    }
    #[test]
    fn outgoing_style_is_group_scoped_and_excludes_other_content() {
        let input = json!({"chat":"甲","text":"在忙什么呢","recent":[
            {"chat":"乙","is_self_message":true,"text":"可以，机密","age_seconds":4},
            {"chat":"甲","is_self_message":false,"text":"当然啊","age_seconds":3},
            {"chat":"甲","is_self_message":true,"text":"建议核实","age_seconds":2},
            {"chat":"甲","is_self_message":true,"text":"刚好有空","age_seconds":1}]});
        let cfg = json!({"style_history_count":1});
        let note = style_notes(&cfg, &input);
        assert!(note.contains("刚好"));
        for s in ["当然", "可以", "建议", "机密", "有空"] {
            assert!(!note.contains(s));
        }
        let d = json!({});
        assert_ne!(fit("刚好有空", &cfg, &input, &d), "刚好有空");
        assert_eq!(
            fit("刚好有空", &json!({"style_memory":false}), &input, &d),
            "刚好有空"
        );
        assert_eq!(
            fit("刚好有空", &json!({"avoid_repeat":false}), &input, &d),
            "刚好有空"
        );
        assert!(!fit("随时待命，等你来聊天", &cfg, &input, &d).contains("待命"));
    }
}
