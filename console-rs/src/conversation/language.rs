//! Resolve explicit addressees before looking at vocabulary or model output.
//! A configured nickname is evidence only in an actual @ token, never in prose.
use super::{contains, enabled, text};
use regex::Regex;
use serde_json::Value;
use std::{borrow::Cow, collections::HashSet, sync::LazyLock};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Call {
    Direct,
    AliasAt,
    Alias,
    Other,
    None,
}

pub(super) enum PictureIntent {
    Identify,
    Describe,
}

/// Read the whole utterance. A question may be followed by a separate
/// request for details. A picture noun alone is not an invitation to reply.
pub(super) fn picture_intent(body: &str) -> Option<PictureIntent> {
    static ASK: LazyLock<Regex> = LazyLock::new(|| {
        let polite = r"(?:麻烦|请|能不能|能|可以)?你?(?:帮我|帮忙|给我)?再?(?:详细|简单|仔细|具体|简短|大致|大概)?地?";
        let inspect = r"(?:看(?:看|下|一下)?|识别(?:一下|下)?)";
        let describe = r"(?:描述|介绍|解读|解释|形容|分析|说说|讲讲|说一说|讲一讲|说一下|说下|讲一下|讲下)(?:一下|下|两句)?";
        let image = r"(?:这(?:个|张)?|该)?(?:图片?|照片|相片|截图|画面|表情包)";
        let position = r"(?:上面|上|里面|里|中)?";
        let subject = format!(r"{image}{position}(?:的?(?:内容|画面|细节|主体|文字|东西))?");
        let target = format!(r"(?:{image}|这(?:个|只|款|东西|张)?){position}");
        let question = format!(
            r"{target}(?:(?:写|画|拍)(?:的|了|的是)|都有|有|是(?:一?个|一?张)?)?(?:啥|什么|谁)(?:类型的?|样的?|风格的?)?(?:图片?|照片|相片|截图|画面|表情包|内容|东西|字|动物|品种|意思|花|植物|牌子|型号|游戏|梗)?"
        );
        let ending = r"[呀啊呢呗吗嘛吧啦哦哈，,？?。！!~～]*";
        Regex::new(&format!(
            r"^(?P<lead>{polite}(?:{inspect}|(?P<describe>{describe}))[，,]*)?(?:(?P<question>{question})|{subject}){ending}(?P<more>{polite}{describe}(?:{subject})?{ending})?$"
        )).unwrap()
    });
    let body = body.trim();
    if body.chars().count() > 32 || body.chars().any(char::is_control) {
        return None;
    }
    let compact: String = body.split_whitespace().collect();
    let matched = ASK.captures(&compact)?;
    if matched.name("more").is_some() || matched.name("describe").is_some() {
        Some(PictureIntent::Describe)
    } else if matched.name("question").is_some() || matched.name("lead").is_some() {
        Some(PictureIntent::Identify)
    } else {
        None
    }
}

fn names<'a>(cfg: &'a Value, key: &str) -> impl Iterator<Item = &'a str> {
    cfg[key]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::trim)
        .filter(|name| !name.is_empty())
}

fn separator(c: char) -> bool {
    c.is_whitespace() || ",，:：。!！?？、;；".contains(c)
}

fn mention_matches(body: &str, name: &str) -> bool {
    let Some(next) = body.strip_prefix(name) else {
        return false;
    };
    next.is_empty()
        || next
            .chars()
            .next()
            .is_some_and(|c| separator(c) || ")）】]”".contains(c))
        || next
            .strip_prefix('.')
            .is_some_and(|s| s.is_empty() || s.starts_with(char::is_whitespace))
}

pub(super) fn invalid_sender(cfg: &Value, sender: &str, binding: &str) -> bool {
    let s = sender.to_lowercase();
    matches!(s.as_str(), "我" | "自己" | "me" | "you" | "未知成员")
        || s == binding.to_lowercase()
        || s == text(cfg, "agent_name").to_lowercase()
        || names(cfg, "owner_names")
            .chain(names(cfg, "aliases"))
            .any(|n| n.to_lowercase() == s)
}

pub(super) fn identify(
    cfg: &Value,
    body: &str,
    binding: &str,
    recent: &[Value],
    sender: &str,
) -> Call {
    let lower = body.to_lowercase();
    let aliases: Vec<String> = names(cfg, "aliases")
        .chain([text(cfg, "agent_name")])
        .filter(|n| !n.is_empty())
        .map(str::to_lowercase)
        .collect();
    let mut own = names(cfg, "owner_names")
        .map(str::to_lowercase)
        .collect::<Vec<_>>();
    if own.is_empty() && !binding.is_empty() {
        own.push(binding.to_lowercase());
    }
    let other: Vec<_> = names(cfg, "other_names").map(str::to_lowercase).collect();
    if lower.contains(['@', '＠']) {
        let compact = lower
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect::<String>()
            .replace('＠', "@");
        if contains(&compact, &["@所有人", "@全体", "@all", "@everyone"]) {
            return Call::Other;
        }
        let mut result = Call::AliasAt;
        for (pos, symbol) in lower.match_indices(['@', '＠']) {
            if lower[..pos]
                .chars()
                .next_back()
                .is_some_and(|c| !separator(c) && !"(（【[“".contains(c))
            {
                return Call::Other;
            }
            let tail = lower[pos + symbol.len()..].trim_start();
            let Some(name) = own
                .iter()
                .chain(&aliases)
                .chain(&other)
                .filter(|n| mention_matches(tail, n))
                .max_by_key(|n| n.len())
            else {
                return Call::Other;
            };
            if other.contains(name) {
                return Call::Other;
            }
            if own.contains(name) {
                result = Call::Direct;
            }
        }
        return result;
    }
    if enabled(cfg, "address_check", true) {
        let lhs = lower
            .trim_start_matches(
                ["请问", "麻烦", "请", "想问下", "帮忙问下"]
                    .into_iter()
                    .find(|prefix| lower.starts_with(prefix))
                    .unwrap_or(""),
            )
            .trim_start();
        let known = other
            .iter()
            .map(String::as_str)
            .chain(recent.iter().rev().filter_map(|r| {
                let n = text(r, "sender");
                (!n.is_empty() && n != sender && r["is_self_message"] == false).then_some(n)
            }))
            .any(|n| vocative(lhs, &n.to_lowercase()));
        // Common Chinese forms remain useful on installations without a synced
        // address book. A name inside the subject of a sentence is not a call.
        static ADDRESS: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(
            r"^(?:[老小阿][\p{Han}]{1,2}|[\p{Han}]{1,3}(?:总|老师|师傅|医生|主管|经理|主任|哥|姐|同学|博士|工|叔|姨)|爸爸|妈妈|老婆|老公)(?:[，,：:\s、]|你|在吗|麻烦|能不能)"
        ).unwrap()
        });
        if known || (ADDRESS.is_match(lhs) && !aliases.iter().chain(&own).any(|n| vocative(lhs, n)))
        {
            return Call::Other;
        }
    }
    if aliases.iter().any(|name| {
        if matches!(name.as_str(), "ai" | "agent") {
            return mention_matches(&lower, name)
                && contains(body, &["在吗", "帮", "回答", "怎么看", "出来", "说话"]);
        }
        vocative(&lower, name)
    }) {
        Call::Alias
    } else {
        Call::None
    }
}

fn vocative(msg: &str, name: &str) -> bool {
    !name.is_empty()
        && (mention_matches(msg, name)
            || msg.strip_prefix(name).is_some_and(|tail| {
                [
                    "在吗",
                    "你",
                    "麻烦",
                    "能不能",
                    "帮我",
                    "请问",
                    "出来",
                    "回答",
                    "呢",
                    "好呀",
                    "怎么看",
                    "会不会",
                    "怎么",
                ]
                .iter()
                .any(|p| tail.starts_with(p))
            }))
}

pub(super) fn greeting(body: &str) -> bool {
    static GREETING: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"(?i)^(?:(?:大家|群里|这里|还有|都|人呢|有人在吗|有没人|有人吗|有人没|有人|在不在|在吗|在嘛|在么|在不|在的没|说句话|出来聊聊|你好|哈喽|早上好|早安|嗨|hi|hello|啊|呀|呢|噢|哇|啦|哈|没|吗|嘛|么|还在吗|你在吗|[，,！!。.?？~～\s]))+$"
    ).unwrap()
    });
    contains(
        &body.to_lowercase(),
        &[
            "在吗",
            "在嘛",
            "在么",
            "在不",
            "有人吗",
            "有人没",
            "人呢",
            "说句话",
            "出来聊聊",
            "你好",
            "哈喽",
            "早上好",
            "早安",
            "嗨",
            "hi",
            "hello",
        ],
    ) && GREETING.is_match(body)
}

pub(super) fn ending(body: &str) -> bool {
    static END: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"(?i)^(?:好的?|好吧|好的呢|可以了?|行了?|嗯|哦|噢|我?(?:知道了|懂了|明白了|了解了?)|已?收到|没问题|辛苦了?|有道理|那?(?:谢谢你?|多谢|感谢|谢了|谢啦)|不客气|笑死|ok|okay|thanks|晚安|拜拜|再见|回聊|回见|回头再说|先这样吧?|不聊了|结束对话|不用回了|不用了|不用回复|别回了|不必了|算了|没事了|(?:已经)?(?:解决了|搞定了)|我先试试|我试试看|[.，,！!。~～、\s啊呀啦哈]+|[😂👍🙏👌])+$"
    ).unwrap()
    });
    END.is_match(body)
        || [
            "先别回复",
            "不用回复",
            "别回了",
            "别再回复",
            "不要回复",
            "无需回复",
            "先不聊了",
        ]
        .iter()
        .any(|p| {
            body.trim_end_matches(['。', '！', '!', '~', '～', '.'])
                .ends_with(p)
        })
}

pub(super) fn unsupported(body: &str, paired: bool) -> bool {
    (!paired && contains(body, &["识图", "看这张图"]))
        || matches!(
            body,
            "[图片]"
                | "[文件]"
                | "[视频]"
                | "[语音]"
                | "[动画表情]"
                | "[表情]"
                | "[Image]"
                | "[Voice]"
                | "[Video]"
                | "[Sticker]"
        )
        || contains(
            &body.to_lowercase(),
            &[
                "http://",
                "https://",
                "群聊日报",
                "群日报",
                "总结今天的群聊",
                "帮我发一张",
                "帮我发文件",
                "发个表情包",
                "请转发",
                "帮我转发",
                "帮我提醒",
                "帮我艾特",
                "联网搜",
                "联网查",
                "搜一下",
                "上网查",
            ],
        )
}

pub(super) fn question(body: &str) -> bool {
    contains(
        body,
        &[
            "?",
            "？",
            "怎么",
            "为什么",
            "为啥",
            "有没有",
            "谁知道",
            "帮我",
            "求",
            "咋",
            "哪位",
            "懂吗",
            "会不会",
            "能不能",
        ],
    )
}
pub(super) fn public(body: &str) -> bool {
    public_help(body)
        || contains(
            body,
            &[
                "谁知道",
                "谁能",
                "请问大家",
                "大家",
                "大伙",
                "各位",
                "有人",
                "群里",
                "来个人",
                "有懂的",
                "你们",
                "有没有人",
                "求推荐",
                "请教下",
                "征集",
                "哪位",
            ],
        )
}

// A question mark alone does not establish a request to the whole group.
// A clear, collective bid for help still goes through the semantic gate.
pub(super) fn public_help(body: &str) -> bool {
    static ASK: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"谁(?:知道|能帮|会用|懂|有办法|能教|能告诉)|(?:有没)?有人(?:懂|了解|知道|会|清楚|用过|能帮|可以帮)|哪位(?:朋友|大神|老师|同学|大佬)?(?:懂|知道|了解|能|会|有)|(?:求助|求教|求推荐|求个办法|求解|求指导|来个人帮|有懂.{0,16}的[吗么嘛])"
    ).unwrap()
    });
    let compact = body.split_whitespace().collect::<String>();
    let s = compact.trim_end_matches(['。', '，', '!', '！', '？', '?', '~', '～']);
    if s.is_empty()
        || s.starts_with(['「', '“', '"', '『'])
        || contains(
            s,
            &[
                "转述",
                "引用",
                "他说",
                "她说",
                "不是求助",
                "不用帮忙",
                "不用回复",
                "不需要帮忙",
                "没人知道",
                "谁知道呢",
                "谁知道啊",
                "谁知道呀",
                "谁知道他",
                "谁知道她",
                "谁知道居然",
            ],
        )
    {
        return false;
    }
    if s.contains("没有人知道") && !s.contains("有没有人知道") {
        return false;
    }
    if let Some(m) = ASK.find(s) {
        if m.as_str().starts_with("有人")
            && !contains(
                body,
                &[
                    "?",
                    "？",
                    "吗",
                    "么",
                    "怎么",
                    "如何",
                    "哪",
                    "谁",
                    "能帮",
                    "可以帮",
                    "求",
                    "请问",
                ],
            )
        {
            return false;
        }
        let tail = s[m.end()..].trim_matches([
            '？', '?', '！', '!', '，', ',', '。', '：', ':', '吗', '嘛', '呢', '呀', '啊',
        ]);
        if tail.chars().count() >= 2 || s[..m.start()].chars().count() >= 4 && question(body) {
            return true;
        }
    }
    contains(
        s,
        &[
            "大家",
            "大伙",
            "各位",
            "朋友们",
            "群友",
            "群里",
            "你们",
            "有谁",
        ],
    ) && contains(
        s,
        &[
            "请教",
            "帮忙",
            "帮我",
            "请问",
            "麻烦",
            "怎么",
            "如何",
            "办法",
            "能帮",
            "谁会",
            "谁懂",
            "哪里能",
            "推荐一下",
            "有推荐",
        ],
    )
}

// A short, second-person question can follow an acknowledgement with no
// overlap in subject words. This is only a cue to ask the semantic router.
pub(super) fn capability_question(body: &str) -> bool {
    static ASK: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(?:(?:好吧|好的|好|行吧|行|嗯|明白了|知道了)[，,。！!]*)?那你(?:还|也|现在)?(?:能不能|会不会|可不可以|能|会|可以)[^@＠。，,？?!！；;：“”]{1,24}(?:吗|不|么|嘛|呢|[？?])[？?]*$").unwrap()
    });
    ASK.is_match(&body.split_whitespace().collect::<String>())
}

pub(super) fn social_question(body: &str) -> bool {
    static SOCIAL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"^(?:(?:那|对了|诶|哎|话说)[，,\s]*)?(?:你(?:最近|这两天|今天|现在|刚才|平时)?|最近|这两天|近来|这阵子|这段时间|现在|刚才|今天|这几天)(?:你|都|又|还|在)?(?:在忙什么|忙什么|忙啥|忙不忙|忙吗|在干嘛|干嘛|干什么|在做什么|做什么|干啥|做啥|在忙啥|怎么样|还好吗|好吗|还好吧|过得怎么样|过得如何|过得咋样|还顺利吗|吃饭了没|吃了吗|睡了吗|有空吗|下班了吗|咋样)[呢呀啊啦吗么嘛~～。！？?!]*$"
    ).unwrap()
    });
    let compact = body.split_whitespace().collect::<String>();
    matches!(
        compact.trim_end_matches(['。', '?', '？', '!', '！']),
        "你呢" | "那你呢" | "那你呢呀" | "忙啥呢" | "在忙什么呢" | "在干啥呢"
    ) || SOCIAL.is_match(&compact)
}

pub(super) fn supplement(body: &str) -> bool {
    static EXTRA: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"^(?:(?:那|如果|要是|那如果|那要是)(?:换成|用|改用|改成|换|不用|再加|加上|去掉|只用|只算|不加).{1,28}(?:可以|能行|行不行|怎么样|行吗|能不能|有没有|可不可以|呢|吗|么)|(?:改成|改用|换成|换用|换成用).{1,20}(?:行吗|可以吗|好吗|呢)|(?:只(?:算|统计|要|看|保留|考虑|需要)|还要(?:加|按|分|考虑|算)|最好(?:是|能|用)|补充[下一下]?|再加上|另外还要|不包括|不要算|前提是|限定在|具体是|我(?:用|说|指)的是|版本是|每个.{1,6}单独).{1,80})[。？！?!]*$"
    ).unwrap()
    });
    !public(body)
        && !contains(
            body,
            &[
                "另外问",
                "换个话题",
                "新问题",
                "换个问题",
                "题外话",
                "顺便问",
            ],
        )
        && EXTRA.is_match(body)
}

fn subjects(msg: &str) -> HashSet<String> {
    // Keep useful Han bigrams and whole Latin terms. Matching punctuation,
    // common pronouns and question words do not count as topic overlap.
    static TOKEN: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\p{Han}{2,}|[a-zA-Z][a-zA-Z0-9_+#.]+").unwrap());
    let mut tokens = HashSet::new();
    for m in TOKEN.find_iter(msg) {
        let word = m.as_str();
        if word.is_ascii() {
            tokens.insert(word.to_ascii_lowercase());
            continue;
        }
        for pair in word.chars().collect::<Vec<_>>().windows(2) {
            let token: String = pair.iter().collect();
            if ![
                "怎么", "什么", "这个", "那个", "今天", "明天", "哪里", "可以", "能不", "不能",
                "没有", "不是", "还有", "请问", "大家", "知道", "我们", "你们", "帮我", "一下",
                "问题", "有没", "多少", "的呢", "在吗", "么样", "有人", "觉得", "能做", "一个",
                "还是", "然后", "就是", "是不", "为什", "么做", "你知", "能否", "你能", "能帮",
                "下这", "想问", "问下", "再问", "那你", "以用", "么用", "想知", "道吗", "我想",
                "想做", "想要", "需要", "做个", "做一", "一张", "一份", "自动",
            ]
            .contains(&token.as_str())
            {
                tokens.insert(token);
            }
        }
    }
    tokens
}
pub(super) fn shares_topic(body: &str, earlier: &str) -> bool {
    !subjects(body).is_disjoint(&subjects(earlier))
}

// The answer to "which model?" often contains a new product name and none of
// the original question's words. Require an actual request for specifics in
// the last confirmed reply before treating an elliptical product as a detail.
pub(super) fn equipment_detail(body: &str, answer: &str) -> bool {
    if !contains(
        answer,
        &[
            "哪款",
            "哪一款",
            "哪种",
            "什么设备",
            "哪个牌子",
            "什么品牌",
            "什么牌子",
            "型号",
            "哪台",
            "哪家的",
            "什么版本",
            "哪个版本",
        ],
    ) || !contains(
        answer,
        &[
            "？",
            "?",
            "说下",
            "告诉",
            "发个",
            "发一下",
            "发来",
            "具体",
            "提供",
        ],
    ) || contains(
        body,
        &[
            "别人",
            "他说",
            "她说",
            "几点",
            "天气",
            "明天",
            "今天",
            "晚上",
            "怎么",
            "为什么",
            "多少钱",
            "能不能帮",
        ],
    ) {
        return false;
    }
    static ITEM: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"(?x)^(?:(?:那|我的是|是|比如|换成|如果是|用的是|我家)\s*)?
        (?:
            [\p{Han}A-Za-z0-9]{1,12}的[\p{Han}A-Za-z0-9]{1,12}(?:能吗|能接吗|能用吗|可以用吗|支持吗)
          | (?:
                [\p{Han}A-Za-z0-9]{1,12}(?:灯|灯泡|音箱|开关|插座|网关|电视|空调|摄像头|窗帘|门锁|手机|电脑|路由器)
              | [a-zA-Z][a-zA-Z0-9\x20-]{0,12}\d[A-Za-z0-9\x20-]{0,10}
            )(?:也|还)?(?:可以吗|能吗|能接吗|能用吗|可以用吗|支持吗|行吗|行不行|呢|能不能|可以不)?
        )[。？！!?]*$"
    ).unwrap()
    });
    ITEM.is_match(body)
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub(super) enum Relation {
    Same,
    New,
    Unclear,
}

pub(super) fn relation(body: &str, previous: &str, answer: &str, check_topic: bool) -> Relation {
    let query = question(body) || body.ends_with(['吗', '呢', '么', '嘛']);
    let reference = [
        "再",
        "还",
        "继续",
        "接着",
        "举个例子",
        "举例",
        "展开",
        "具体",
        "详细",
        "说明一下",
        "解释一下",
        "说下去",
        "换一个",
        "换个",
        "说清楚",
        "多说",
        "补充",
        "然后",
        "比如",
        "接下来",
        "下一步",
        "什么意思",
        "没看懂",
        "我用的是",
        "我的是",
        "补充一下",
        "是这样的",
        "刚才",
        "刚刚",
        "前面那个",
        "上面那个",
        "按你说的",
        "我是说",
        "不对",
        "我的意思",
        "有个条件",
        "加个条件",
        "能举",
        "给个例子",
        "为什么",
        "为啥",
        "怎么办",
    ]
    .iter()
    .any(|p| body.starts_with(p));
    if !check_topic {
        return if query || reference || body.starts_with('那') {
            Relation::Same
        } else {
            Relation::Unclear
        };
    }
    if public(body)
        || contains(
            body,
            &[
                "换个话题",
                "说点别的",
                "说个别的",
                "另外问",
                "再问个别的",
                "不说这个",
                "问个新问题",
                "另外一个问题",
                "另一个问题",
                "说个题外话",
                "题外话",
                "顺便问",
                "转个话题",
                "换个问题",
            ],
        )
    {
        return Relation::New;
    }
    let overlap = shares_topic(body, &format!("{previous} {answer}"));
    if overlap || equipment_detail(body, answer) {
        return Relation::Same;
    }
    // Time adverbs anchor a reference only when pointing back to an actual
    // turn. "刚才天气挺好" is a separate observation, not a request to go on.
    if let Some(rest) = body
        .strip_prefix("刚才")
        .or_else(|| body.strip_prefix("刚刚"))
    {
        if ![
            "你说",
            "你提",
            "你讲",
            "的",
            "那个",
            "那条",
            "那句",
            "提到",
            "说的",
            "聊的",
            "讲的",
            "没听",
            "没看",
            "我说",
            "我们说",
        ]
        .iter()
        .any(|p| rest.starts_with(p))
        {
            return if query {
                Relation::New
            } else {
                Relation::Unclear
            };
        }
    }
    // Generic prefixes are not topic evidence. Keep short elliptical
    // continuations, but send a new, self-contained question through the
    // active policy even if it begins with "还", "再" or "为什么".
    let phrase = body.trim_end_matches(['。', '！', '!', '？', '?', '~', '～']);
    let continuation = [
        "再详细",
        "再具体",
        "再解释",
        "再举",
        "再说",
        "再展开",
        "再补充",
        "再来一个",
        "还能",
        "还有别的办法",
        "还有别的方法",
        "还有别的方案",
        "还有其他方法",
        "还可以",
        "那你刚才",
        "那你说的",
        "那你觉得呢",
        "那你能做什么",
        "为什么不行",
        "为什么不能",
        "为什么这样",
        "为什么会这样",
        "为什么要这样",
        "为啥不行",
        "为啥这样",
        "为啥会这样",
    ]
    .iter()
    .any(|p| phrase.starts_with(p));
    let generic = [
        "还",
        "再",
        "为什么",
        "为啥",
        "那你",
        "会不会",
        "怎么做",
        "怎么弄",
    ]
    .iter()
    .any(|p| phrase.starts_with(p));
    if generic && !continuation && phrase.chars().count() > 5 {
        return if query {
            Relation::New
        } else {
            Relation::Unclear
        };
    }
    if reference {
        return Relation::Same;
    }
    // Explicit continuations that do not repeat the topic, e.g. switching
    // from an Excel formula to a macro, often start with a short deictic.
    let deictic = [
        "那你",
        "那能",
        "那可以",
        "那要",
        "那还有",
        "那如果",
        "那这个",
        "那怎么",
        "怎么做",
        "怎么弄",
        "这样",
        "这个",
        "那个",
        "它呢",
        "那就",
        "会不会",
        "这样的话",
        "能不能再",
        "能不能用",
    ]
    .iter()
    .any(|p| body.starts_with(p))
        || (body.starts_with('那')
            && body.ends_with(['呢', '？', '?'])
            && body.chars().count() <= 8);
    if deictic && (query || body.chars().count() <= 18) {
        return Relation::Same;
    }
    if query && body.chars().count() > 8 {
        return Relation::New;
    }
    Relation::Unclear
}

// Normalize only after routing. An alias never grants the priority of an
// actual mention. Keep names in substantive questions and quoted text.
pub(super) fn writer_text<'a>(cfg: &Value, input: &'a Value, d: &Value) -> Cow<'a, str> {
    let body = text(input, "text");
    if d["self_mention"] == true {
        return addressed_text(cfg, input).into();
    }
    if d["addressee"] != "assistant" || d["lane"] != "passive" {
        return body.into();
    }
    if body.contains(['@', '＠']) {
        return addressed_text(cfg, input).into();
    }
    let lower = body.trim().to_lowercase();
    let tail = names(cfg, "aliases")
        .chain([text(cfg, "agent_name")])
        .filter(|n| !n.is_empty())
        .filter_map(|n| lower.strip_prefix(&n.to_lowercase()))
        .min_by_key(|s| s.len());
    if let Some(rest) = tail {
        let greeting_text = rest.trim_start_matches(separator);
        if greeting_text.is_empty() {
            return "[群友刚点名叫你]".into();
        }
        if greeting(greeting_text) || social_question(greeting_text) {
            return greeting_text.to_owned().into();
        }
    }
    body.into()
}

// Only for messages already resolved by identify(). Never ask the model
// to decide if an established group nickname is a different person.
pub(super) fn addressed_text(cfg: &Value, input: &Value) -> String {
    let binding = text(input, "self_mention");
    let aliases = names(cfg, "owner_names")
        .chain(names(cfg, "aliases"))
        .chain([binding, text(cfg, "agent_name")])
        .filter(|n| !n.is_empty())
        .map(str::to_lowercase)
        .collect::<Vec<_>>();
    let body = text(input, "text");
    let mut output = String::new();
    let mut from = 0;
    for (index, symbol) in body.match_indices(['@', '＠']) {
        if index < from {
            continue;
        }
        let tail = body[index + symbol.len()..].trim_start();
        let lower = tail.to_lowercase();
        if let Some(alias) = aliases
            .iter()
            .filter(|n| mention_matches(&lower, n))
            .max_by_key(|n| n.len())
        {
            let Some((len, _)) = tail
                .char_indices()
                .map(|(i, ch)| (i + ch.len_utf8(), ch))
                .find(|(end, _)| tail[..*end].to_lowercase() == **alias)
            else {
                continue;
            };
            output.push_str(&body[from..index]);
            from = body.len() - tail.len() + len;
        }
    }
    output.push_str(&body[from..]);
    let trimmed = output
        .trim()
        .trim_start_matches(['，', ',', '：', ':'])
        .trim();
    if trimmed.is_empty() {
        "[群友刚点名叫你]".into()
    } else {
        trimmed.into()
    }
}
