//! A short-lived, confirmed exchange is stronger evidence than a room score.
//! No member names, media IDs or score thresholds are sent to the router.
use super::{contains, enabled, language, number, recent, text, Link};
use serde_json::{json, Value};

pub(super) const SEMANTIC: &str = "同一成员在确认回复后继续简短发言，单独核对对话对象";
pub(super) const ROUTER: &str = " 当前群友刚收到你的回复。结合他的上一问和已经发出的回答，核对这次是否在追问、质疑、补充条件或回答你刚才的问题。省略主语、无问号也可以是针对助手的追问。确实在承接本轮对话才用 assistant、same 和 reply。自言自语、单纯分享、对别人说、换话题或指向不明时保持安静。";

pub(super) fn paired(cfg: &Value, input: &Value) -> bool {
    let photo = &input["image_context"];
    input["image_request"] == true
        && photo["blocked"] != true
        && !text(photo, "uid").is_empty()
        && photo["sender"] == input["sender"]
        && input["quoted_target"].is_null()
        && cfg["image_capture"] == true
        && cfg["image_analyze"] == true
        && cfg["image_casual"] != false
        && cfg["sender_ambiguous"] != true
}

// Without a confirmed exchange only accept an explicit inspection request
// with one newly witnessed photo and no competing speaker. This is an active
// reply: rate, occupancy and room participation limits still apply.
pub(super) fn standalone_photo(input: &Value, body: &str) -> bool {
    let context = &input["image_context"];
    // A fresh attachment can break desktop adjacency after a confirmed
    // reply. The thread selector proves whether the only live slot belongs
    // to the sender. A count of one alone says nothing about ownership.
    let sole_sender = input["parallel_count"] == 1
        && input["single_speaker_thread"] == true
        && input["interrupted"] == true;
    if context["verified"] != true
        || context["single"] != true
        || !matches!(text(context, "position"), "before" | "after")
        || !context["index"].is_u64()
        || !text(context, "uid")
            .strip_prefix("rc_")
            .is_some_and(|id| digest(id, 64))
        || input["multiple_turns"] == true
        || input["interleaved"] == true
        || (input["parallel_count"] != 0 && !sole_sender)
        || input["atmosphere_speakers"] != 1
        || !recent(input).is_empty()
        || language::public(body)
        || body.chars().count() > 32
    {
        return false;
    }
    super::picture_prompt(body)
}

fn correction(s: &str) -> bool {
    [
        "我问的是",
        "我指的是",
        "我说的是",
        "我想问的是",
        "我说错了",
        "刚才说错了",
        "更正一下",
        "只看",
        "只算",
    ]
    .iter()
    .any(|s0| {
        s.strip_prefix(s0)
            .is_some_and(|rest| !rest.trim().is_empty())
    })
}

fn brief_question(s: &str) -> bool {
    s.chars().count() <= 42
        && (contains(
            s,
            &[
                "确定",
                "真的吗",
                "啥",
                "什么",
                "哪",
                "多少",
                "如何",
                "几",
                "多久",
                "多大",
                "怎么",
                "为啥",
                "有没有",
            ],
        ) || s.ends_with(['吗', '呢', '么', '嘛', '？', '?']))
}

fn digest(value: &str, len: usize) -> bool {
    value.len() == len
        && value
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

fn bind_photo(question: &Value, out: &mut Value) -> bool {
    let uid = ["paired_image", "visual_row_uid"]
        .iter()
        .map(|key| text(question, key))
        .find(|uid| uid.strip_prefix("rc_").is_some_and(|s| digest(s, 64)));
    let anchor = text(question, "visual_anchor");
    if let Some(uid) = uid {
        out["visual_row_uid"] = json!(uid);
    }
    let anchored = digest(anchor, 16);
    if anchored {
        out["visual_anchor"] = json!(anchor);
    }
    uid.is_some() || anchored
}

pub(super) fn asks_about_photo(s: &str) -> bool {
    !s.starts_with(['“', '「', '『', '"'])
        && !contains(
            s,
            &["他说", "她说", "转述", "他问", "她问", "别人问", "不是问你"],
        )
        && (super::picture_prompt(s)
            || brief_question(s)
            || correction(s)
            || contains(
                s,
                &["看看", "看一下", "再看", "我说的", "我指的", "最下面那一行"],
            ))
}

fn detail(s: &str) -> bool {
    if !asks_about_photo(s)
        || contains(
            s,
            &[
                "明天",
                "今天穿",
                "我穿",
                "穿什么好",
                "你觉得我",
                "我买",
                "现在几点",
                "天气",
            ],
        )
    {
        return false;
    }
    if crate::photos::visual_detail(s)
        || matches!(
            s.trim_end_matches(['?', '？', '。', '!', '！']),
            "你确定吗" | "确定吗" | "你确定" | "真的吗" | "你再看看" | "再看一眼"
        )
    {
        return true;
    }
    contains(
        s,
        &[
            "这张",
            "图",
            "画面",
            "配字",
            "手上",
            "底部",
            "上面",
            "下面",
            "旁边",
            "右上",
            "左上",
            "左下",
            "右下",
            "游戏里",
            "角色",
            "哪个游戏",
            "什么游戏",
            "出自",
            "颜色",
            "写着",
            "哪一行",
            "那行字",
            "最后一行",
        ],
    ) || [
        "它", "他", "她", "这", "那他", "那她", "那它", "上面", "下面",
    ]
    .iter()
    .any(|p| s.starts_with(p))
        && contains(
            s,
            &[
                "是啥",
                "是谁",
                "是什么",
                "哪个",
                "哪里",
                "在干",
                "干嘛",
                "拿",
                "戴",
                "穿",
            ],
        )
}

fn answers_prompt(s: &str, answer: &str) -> bool {
    let Some(question) = answer
        .trim_end_matches(['？', '?'])
        .rsplit(['。', '！', '，', '；'])
        .next()
    else {
        return false;
    };
    let numeric = s
        .chars()
        .any(|c| c.is_ascii_digit() || "零一二三四五六七八九十两".contains(c));
    answer.ends_with(['？', '?'])
        && s.chars().count() <= 32
        && !brief_question(s)
        && ((contains(question, &["哪天", "几点", "多久", "什么时候", "几号"])
            && (matches!(
                s,
                "昨天" | "今天" | "明天" | "后天" | "周末" | "晚上" | "上午" | "下午"
            ) || numeric
                && contains(
                    s,
                    &["点", "周", "星期", "号", "天", "小时", "分钟", ":", "："],
                )))
            || (contains(question, &["几个", "多少", "几人", "几位", "多长", "几次"])
                && numeric
                && contains(
                    s,
                    &["个", "人", "元", "位", "次", "米", "天", "分钟", "小时"],
                )))
}

/// The preceding answer has already been linked to this sender by threads::select.
/// Keep that proof local to the same exchange even for classifier simulations.
pub(super) fn probe(
    cfg: &Value,
    input: &Value,
    link: Link,
    body: &str,
    out: &mut Value,
) -> Option<&'static str> {
    let [.., question, answer] = recent(input) else {
        return None;
    };
    if link != Link::Answered
        || !enabled(cfg, "continuity_guard", true)
        || !enabled(cfg, "session_enabled", true)
        || input["interrupted"] == true
        || !input["quoted_target"].is_null()
        || question["sender"] != input["sender"]
        || question["is_self_message"] != false
        || answer["is_self_message"] != true
        || (!question["delivery"].is_null() && question["delivery"] != "confirmed")
        || (answer["reply_to"].is_number() && answer["reply_to"] != question["id"])
        || language::public(body)
        || language::greeting(body)
        || language::ending(body)
        || body.starts_with(['“', '「', '『', '"'])
        || contains(
            body,
            &[
                "他说",
                "她说",
                "转述",
                "他问",
                "她问",
                "别人问",
                "转发",
                "题外话",
                "换个话题",
                "说点别的",
                "不说这个",
                "另外问",
                "顺便问",
                "不是问你",
            ],
        )
    {
        return None;
    }
    let seconds = number(cfg, "continuity_seconds", 120)
        .clamp(10, 300)
        .min(number(cfg, "followup_seconds", 120))
        .min(number(cfg, "session_seconds", 180));
    if seconds == 0 || answer["age_seconds"].as_u64()? > seconds {
        return None;
    }
    if input["image_context"].is_object() {
        return (out["image_request"] == true && enabled(cfg, "cross_topic", true))
            .then_some("image");
    }
    if detail(body)
        && cfg["image_capture"] == true
        && cfg["image_analyze"] == true
        && cfg["recall_enabled"] != false
        && cfg["recall_images"] != false
        && cfg["image_casual"] != false
        && cfg["recall_min_score_pct"]
            .as_u64()
            .is_none_or(|pct| pct <= 96)
        && answer["age_seconds"]
            .as_u64()
            .is_some_and(|age| age <= number(cfg, "image_followup_seconds", 600))
        && bind_photo(question, out)
    {
        out["visual_thread"] = json!(true);
        return Some("visual");
    }
    if correction(body) {
        return Some("correction");
    }
    if answers_prompt(body, text(answer, "text")) {
        return Some("answer");
    }
    let ambiguous = brief_question(body)
        || (text(answer, "text").ends_with(['？', '?']) && body.chars().count() <= 24);
    (cfg["semantic"] == true && enabled(cfg, "semantic_followup", true) && ambiguous)
        .then_some("semantic")
}
