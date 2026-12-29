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
fn max_chars(cfg: &Value, input: &Value, d: &Value) -> (bool, usize) {
    let current = text(input, "text");
    let detailed = d["help_request"] == true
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
        (
            false,
            number(cfg, "casual_max_chars", 36).clamp(8, 200) as usize,
        )
    }
}

pub(super) fn instruction(cfg: &Value, input: &Value, d: &Value) -> String {
    if !enabled(cfg, "natural_voice", true) {
        return String::new();
    }
    let (detailed, limit) = max_chars(cfg, input, d);
    let mut line = if detailed {
        format!("本次是具体问题，最多 {limit} 字。先给结论，再挑最有用的一步说明，沿用对方说的条件，别重述整道题。")
    } else {
        format!("这是日常聊天，最多 {limit} 字。尽量一句说完，接住对方的语气和情绪。招呼可以随口应一声。被问到近况只说真实的聊天当下，别杜撰线下生活，别主动介绍功能。")
    };
    if enabled(cfg, "avoid_service_tone", true) {
        line.push_str("像平等的群友接话，省略客服式开场、自我介绍、敬语套话和邀约式结尾。不要反复叫名字或用固定的招呼。");
    }
    if small_talk(cfg, input, d) {
        line.push_str("对方在随口寒暄。只回一个轻松的短句，像‘这会儿倒挺闲的’这样的语气。说完近况就停，别补充日常职责或解释自己平时如何回复。按当下语境变化措辞，不照抄示例。");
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

fn small_talk(cfg: &Value, input: &Value, d: &Value) -> bool {
    if d["self_mention"] == true {
        language::social_question(&language::addressed_text(cfg, input))
    } else {
        language::social_question(text(input, "text"))
    }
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
        if head.chars().count() >= limit / 3 {
            return format!("{}。", head.trim_end());
        }
    }
    let cut = prefix.chars().take(limit - 1).collect::<String>();
    format!(
        "{}…",
        cut.trim_end_matches(['\u{200d}', ' ', '，', ',', '：', ':', '。'])
    )
}
