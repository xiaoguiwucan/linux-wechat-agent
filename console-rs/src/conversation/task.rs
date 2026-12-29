//! A task belongs to an adjacent exchange, never to a room-wide keyword.
//! Keep user-supplied spans only. The router cannot manufacture task facts.
use super::{contains, enabled, language, language::Call, number, text};
use regex::Regex;
use serde_json::{json, Value};
use std::sync::LazyLock;

pub(super) mod departure;
#[cfg(test)]
mod tests;

pub(super) const IMPLICIT: &str = "同一成员在对话中描述了需求或困难，单独核对是否希望继续帮忙";

#[derive(Clone, Debug)]
pub(super) struct Task {
    goal: String,
    topic: String,
    constraints: Vec<String>,
}

#[derive(Default)]
pub(super) struct Input {
    pub goal: Option<Task>,
    pub implicit: bool,
    pub public: bool,
    pub constraints: Vec<String>,
    // Keep travel-specific details isolated. A commute in a group discussion
    // about a rota is not a new shift length for that rota.
    departure: Vec<String>,
}

pub(super) fn available(cfg: &Value) -> bool {
    enabled(cfg, "session_enabled", true)
        && enabled(cfg, "task_enabled", true)
        && number(cfg, "task_seconds", 600) > 0
        && number(cfg, "followup_seconds", 120) > 0
}

fn clip(s: &str, limit: usize) -> String {
    s.trim().chars().take(limit).collect()
}

// The intent, action and object must occur together. A personal plan or a
// bare "I want ..." is not enough evidence of an actionable request.
fn goal(line: &str, addressed: bool) -> Option<Task> {
    static ASK_GROUP: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"^(?:请问|想请教|麻烦)?(?:大家|各位|群里)?(?:有没有人|有人|有谁|谁|哪位)?(?:知道|能|会|可以)?(?:怎么|如何|怎样|帮我)"
    ).unwrap()
    });
    static ACTION: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?x)^
        (?:(?:那|其实|是这样|对了|现在|最近|这次|目前|还有|另外|接下来)[，,：:\s]*)?
        (?P<intent>
            (?:我(?:们|这边)?|咱们)?(?:最近|现在|这次|目前|正在|正)?
                (?:想让你帮我|想请你帮忙|想要?|需要|打算|准备|计划|希望|得|要)
            | (?:能不能|可不可以|能|可以|麻烦你|请你?|你能)?(?:帮忙|帮我们|帮我|给我)
            | 我们?有个需求[:：]?
        )?\s*
        (?:(?:用|通过|基于)\s*[\p{Latin}0-9+\#.]{1,24}\s*)?
        (?P<action>设计|制作|编写|生成|实现|开发|搭建|定制|整理|优化|统计|规划|安排|编排|
            计算|分析|汇总|自动化|拟定|拟|起草|写|做|弄|搞|建|列|改|画|出)?
        (?:一下|一?[个份张套版篇段款条场本])?\s*
        (?P<object>.+)$",
        )
        .unwrap()
    });
    static ARTIFACT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?ix)(?:表格?|方案|程序|计划|安排|系统|页面|网站|网页|脚本|文档|合同|攻略|
            模板|模型|规则|工具|应用|报告|总结|日历|流程|算法|代码|公式|函数|图表?|
            清单|预算|账单|问卷|邮件|通知|文案|演讲稿|简历|日程|名单|排期|统计|自动化|
            excel|ppt|word|sql|app)(?:出来|试试|一下|用|的|呢|啊|呀|吗|么|嘛|吧|啦|了)*$",
        )
        .unwrap()
    });
    let raw = line.trim_end_matches(['。', '？', '?', '！', '!']);
    let public = language::public_help(raw);
    let target = if public {
        ASK_GROUP.find(raw).map(|m| &raw[m.end()..]).unwrap_or(raw)
    } else {
        raw
    };
    let cap = ACTION.captures(target)?;
    let action = cap.name("action").map(|m| m.as_str()).unwrap_or("");
    let object = cap.name("object")?.as_str().trim();
    let intent = cap.name("intent").map(|m| m.as_str()).unwrap_or("");
    if (intent.is_empty() && !addressed && !public)
        || object.chars().count() < 2
        || contains(
            raw,
            &[
                "不用帮",
                "已经做",
                "已经写",
                "自己做",
                "自己写",
                "别人帮",
                "他帮我",
                "她帮我",
            ],
        )
        || (action.is_empty() && !intent.starts_with("我需") && !intent.starts_with("我们需"))
    {
        return None;
    }
    let concrete = ARTIFACT.is_match(object)
        || matches!(
            action,
            "开发"
                | "搭建"
                | "编写"
                | "统计"
                | "计算"
                | "编排"
                | "拟定"
                | "起草"
                | "汇总"
                | "规划"
                | "设计"
                | "生成"
                | "整理"
                | "自动化"
        )
        || (!action.is_empty() && contains(intent, &["帮", "给我"]) && !object.starts_with("什么"));
    concrete.then(|| Task::new(raw, object))
}

fn ambiguous(line: &str) -> bool {
    static DIFFICULTY: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"^(?:我(?:们|这边|现在|最近|目前)?|这边|现在|最近|手上|这个|这里|这一步|有个|刚好|目前|想请教|不知道).{0,48}(?:卡在|卡住|没搞懂|没弄明白|不太会|不知道怎么|不清楚怎么|不会弄|弄不出来|搞不定|做不出|没思路|有个需求|遇到.{0,8}(?:问题|困难)|报错|出错|不知从哪|没有头绪|想实现|想做|想弄|想搞|想写|想建|想把|需要把|想让|想请教).{0,100}$"
    ).unwrap()
    });
    DIFFICULTY.is_match(line)
        && !contains(
            line,
            &[
                "不用帮",
                "自己做",
                "自己解决",
                "没事了",
                "已经解决",
                "不想",
                "他说",
                "她说",
                "说过",
                "转述",
                "引用",
            ],
        )
}

// A constraint is evidence only in an existing task. Preserve hypothetical
// edits verbatim so that a "what if" never silently becomes a fixed value.
fn constraint(s: &str) -> bool {
    static DETAIL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"(?x)^
        (?:那如果|那要是|如果|假如|要是|那|再|另外|还有|而且|然后|并且|同时|但是?|补充一下|不对|现在|其实|改一下)?
        [，,：:\s]*
        (?:
            (?:(?:我们|咱们|我这边|全组|班里|这边|总人数|人数|预算|总共|一共|共有|合计|
                总计|大约|大概|只有|不超过|限制在|控制在|加到|减少到|增加到|变成|需要|要用|按|有|共).{0,12})?
                [0-9０-９零〇一二两三四五六七八九十百千万]+\s*
                (?:[个位名人组班条列张份套次天周月年页字块元万台项种行点%％]|小时|分钟|以内|左右|起|到|$)
            | (?:每(?:个|天|日|人|晚|次|轮|班|组|周|月|年|小时|页|行|列)|周末|工作日|双休|节假日|
                 (?:星期|周|礼拜)[一二三四五六日天1-7]|平时|晚上|白天|早上|上午|下午)
                 (?:(?:也|一律|尽量|能|可以|最好|是否|全都|就|都|改成|统一|一起)*
                     (?:要|不|只|得|排|限|均|轮|按|休息|放假|跳过|停用|关闭|开放|启用|保留|取消|留空|暂停|停工|照常)
                    | .{0,10}[0-9０-９零〇一二两三四五六七八九十])
            | (?:只在|只能|只要|只用|只算|不含|除了|除去|排除|不包括|至少|最多|必须|务必|尽可能|
                 尽量|最好|希望能|要保证|需要保证|要求是|条件是|限制是|还要|也要|还得|不要|不能|
                 不允许|不需要|不用|可以不|支持|加上|加个|加一|去掉|取消|换成|改为|改成|调整为|
                 改用|按月|按周|按天|用的是|总人数|预算|上限|下限|人数|数量|时间是|范围是|格式是|版本是|期限是).+
        )"
    ).unwrap()
    });
    (DETAIL.is_match(s) || language::supplement(s))
        && !contains(
            s,
            &[
                "换个话题",
                "题外话",
                "顺便问",
                "不说这个",
                "新问题",
                "换个问题",
                "另外问",
            ],
        )
}

fn clauses(part: &str) -> impl Iterator<Item = &str> {
    part.split(['，', ',', '。', '；', ';'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

pub(super) fn signal(raw: &str) -> (bool, bool) {
    clauses(raw).fold((false, false), |(has_task, has_detail), line| {
        let trip = departure::parse(line);
        (
            has_task || trip.question.is_some() || goal(line, false).is_some(),
            has_detail || !trip.details.is_empty() || constraint(line),
        )
    })
}

impl Input {
    pub fn read(cfg: &Value, input: &Value, call: Call) -> Self {
        let mut parsed = Self::default();
        if !available(cfg) {
            return parsed;
        }
        let addressed = matches!(call, Call::Direct | Call::AliasAt | Call::Alias);
        let body = if addressed {
            language::addressed_text(cfg, input)
        } else {
            text(input, "text").to_owned()
        };
        // Collective words inside a constraint ("让大家公平轮换") are not
        // necessarily a new address to the whole group.
        parsed.public = language::public_help(&body)
            || (language::public(&body)
                && (language::question(&body)
                    || ["大家", "各位", "群里", "你们", "大伙"]
                        .iter()
                        .any(|p| body.starts_with(p))));
        let mut parts = input["parts"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>();
        if parts.len() < 2 || parts.join(" ") != text(input, "text") {
            parts = vec![&body];
        }
        for part in parts {
            let stripped;
            let part = if addressed && part.contains(['@', '＠']) {
                stripped = language::addressed_text(
                    cfg,
                    &json!({"text":part,"self_mention":input["self_mention"]}),
                );
                stripped.as_str()
            } else {
                part
            };
            for line in clauses(part) {
                let trip = departure::parse(line);
                if let Some((request, topic)) = trip.question {
                    if parsed.goal.is_some() {
                        parsed.departure.clear();
                    }
                    parsed.goal = Some(Task::new(request, topic));
                    parsed.constraints.clear();
                } else if !trip.details.is_empty() {
                    // A simple clock can also be a condition on a non-travel
                    // task. Preserve that existing behaviour only for clocks.
                    if trip.details.len() == 1
                        && trip.details[0].0 == departure::Slot::Arrival
                        && constraint(line)
                    {
                        parsed.constraints.push(clip(line, 140));
                    }
                } else if let Some(fresh) = goal(line, addressed) {
                    parsed.goal = Some(fresh);
                    parsed.constraints.clear();
                    parsed.departure.clear();
                } else if constraint(line) {
                    parsed.constraints.push(clip(line, 140));
                } else {
                    parsed.implicit |= ambiguous(line);
                }
                parsed
                    .departure
                    .extend(trip.details.into_iter().map(|(_, raw)| clip(raw, 140)));
            }
        }
        parsed
    }
}

fn dimension(s: &str) -> Option<String> {
    static NUMBER: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"([0-9０-９零〇一二两三四五六七八九十百千万]+)\s*(?:个|位|名)?\s*(人|天|周|月|次|小时|分钟|页|条|份|元|组|列|行|个|位|名|字)"
    ).unwrap()
    });
    static PERIOD: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?:每个?|这|本|下|上)?(?:星期|周|礼拜)[一二三四五六日天1-7]|每天|每日|每人|每周|每月|每组|每次|每轮|每班|周末|工作日|节假日|平时|每个(?:人|月|组|班|周)|早上|晚上|白天|上午|下午"
    ).unwrap()
    });
    if contains(
        s,
        &[
            "如果",
            "要是",
            "假如",
            "可以吗",
            "？",
            "?",
            "至少",
            "最多",
            "以上",
            "以下",
            "不超过",
        ],
    ) {
        return None;
    }
    let cap = NUMBER.captures(s)?;
    if NUMBER.find_iter(s).count() != 1 {
        return None;
    }
    // A revision replaces only an identical scope. In particular, a weekday
    // is neither the overall headcount nor another shift on that same day.
    let period = PERIOD
        .find_iter(s)
        .map(|m| match m.as_str() {
            "每日" => "每天".to_owned(),
            "每个人" => "每人".to_owned(),
            other => other
                .replace("星期", "周")
                .replace("礼拜", "周")
                .replace("周天", "周日"),
        })
        .collect::<Vec<_>>()
        .join("/");
    let unit = match &cap[2] {
        "位" | "名" => "人",
        other => other,
    };
    Some(format!("{}:{}", period, unit))
}

impl Task {
    fn new(goal: &str, topic: &str) -> Self {
        Self {
            goal: clip(goal, 180),
            topic: clip(topic, 80),
            constraints: Vec::new(),
        }
    }
    pub fn restore(cfg: &Value, row: &Value, binding: &str, call: Call) -> Option<Self> {
        let goal = text(row, "task_goal").trim();
        let topic = text(row, "task_topic").trim();
        if goal.is_empty() || topic.is_empty() {
            // A simulator or a pre-upgrade row can lack extracted fields.
            // The caller has already checked sender, ordering and addressee.
            // Never parse an assistant response as user-provided evidence.
            let mut prior = row.clone();
            prior["self_mention"] = json!(binding);
            let mut parsed = Input::read(cfg, &prior, call);
            let mut task = parsed.goal.take()?;
            task.apply(&parsed);
            return Some(task);
        }
        let mut task = Self::new(goal, topic);
        for line in row["task_constraints"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .take(10)
        {
            task.add(line);
        }
        Some(task)
    }
    pub fn related(&self, s: &str, current: &Input) -> bool {
        if let Some(fresh) = &current.goal {
            return self.topic == fresh.topic;
        }
        if departure::is_request(&self.goal) {
            return !current.departure.is_empty() || language::shares_topic(s, &self.topic);
        }
        language::shares_topic(s, &self.topic) || !current.constraints.is_empty()
    }
    fn add(&mut self, s: &str) {
        let current = clip(s, 140);
        if current.is_empty() || self.constraints.contains(&current) {
            return;
        }
        if departure::is_request(&self.goal) {
            if let Some(slot) = departure::fixed_slot(&current) {
                self.constraints
                    .retain(|old| departure::fixed_slot(old) != Some(slot));
            }
        } else if let Some(key) = dimension(&current) {
            self.constraints
                .retain(|old| dimension(old).as_ref() != Some(&key));
        }
        if self.constraints.len() >= 10 {
            self.constraints.remove(0);
        }
        self.constraints.push(current);
    }
    fn apply(&mut self, changes: &Input) {
        let changes = if departure::is_request(&self.goal) {
            &changes.departure
        } else {
            &changes.constraints
        };
        for line in changes {
            self.add(line);
        }
    }
    pub fn write(mut self, out: &mut Value, changes: &Input) {
        self.apply(changes);
        out["task_goal"] = json!(self.goal);
        out["task_topic"] = json!(self.topic);
        out["task_constraints"] = json!(self.constraints);
    }
    pub fn confirmed(input: &Value, out: &mut Value) {
        let s = text(input, "text");
        Self::new(s, s).write(out, &Input::default());
    }
}
