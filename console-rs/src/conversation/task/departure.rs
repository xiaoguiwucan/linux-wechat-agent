//! Preserve the user's own clauses for a departure question. No time is
//! inferred here. A minute spent in transit and one reserved for arriving
//! early must never replace one another on the basis of their unit.
use super::{contains, LazyLock, Regex};

pub(crate) mod commute;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Slot {
    Arrival,
    Travel,
    Early,
}

#[derive(Default)]
pub(super) struct Parsed<'a> {
    pub question: Option<(&'a str, &'a str)>,
    pub details: Vec<(Slot, &'a str)>,
}

static REQUEST: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?x)^
        (?:那|请问|麻烦你?|能不能|能|可以|请你?)?\s*
        (?:帮我|给我|帮忙)?\s*(?:计算|算算|算)?(?:一下|下)?\s*
        (?P<topic>(?:我(?:们)?)?(?:明天|今天|后天|明早|明晚|明儿)?(?:一早|早上|上午|中午|下午|晚上)?
        (?:我(?:们)?)?(?:最迟|最晚|应该|需要|得|要|该|差不多)?\s*
        (?:(?:几点钟?|什么时候|多早)\s*(?:左右|前|得|要|就得|就要|该|开始)?(?:出门|出发|动身|走)
          | (?:出门|出发|动身)的?(?:时间|时刻)(?:(?:应该是|是)?(?:几点钟?|什么时候))?(?:呢|啊|呀)?[?？。！!]*$))
        (?:比较合适|合适|才行|才来得及|来得及|呢|啊|呀|好)?",
    )
    .unwrap()
});

static DETAIL: LazyLock<Regex> = LazyLock::new(|| {
    let number = r"[0-9０-９零〇一二两三四五六七八九十百]+";
    let clock =
        format!(r"{number}\s*(?:[点时](?:半|一刻|三刻|{number}分?)?|[:：][0-9０-９][0-9０-９]?)");
    let duration = format!(
        r"(?:半(?:个)?小时|{number}\s*(?:个)?\s*(?:分钟?|刻钟|半小时|小时(?:半|{number}分钟)?))"
    );
    let change = r"(?:改为|改成|改到|调整到|变成|换成|算|约|大约|大概|需要|要|得|是|用|只要|只用|只需|需要花|花|花费|按)";
    Regex::new(&format!(r"(?x)^
        (?:那如果|如果|要是|假如|那|其实|现在|不对|另外|然后|还要|还得|还需|再|还有|并且|也|我)?\s*
        {change}?\s*
        (?:
          (?P<travel>(?:在路上|路上|路程|车程|通勤|路途|途中|路途上|开车|坐车|骑车|地铁|公交|步行|走路|打车|到公司|去公司)
            (?:时间|耗时|用时)?\s*{change}?\s*{duration})
          | (?P<early>(?:提前(?:量|时间)?|早到|预留|留出|留足)\s*{change}?\s*{duration}
            (?:到达?|抵达)?(?:公司|单位|学校|现场)?|(?:不需要|不用|不必)提前(?:到|到了|了)?)
          | (?P<arrival>(?:到达时间|到岗时间|上班时间|到公司时间|到达|到岗)?{change}?\s*
            (?:明天|今天|明早|明晚|后天)?(?:早上|早晨|上午|中午|下午|晚上|凌晨)?\s*{clock}
            (?:之前|以前|前)?(?:必须|就|需要|得|要|准时|最迟|最晚|就要)?
            (?:到岗|到达?|抵达|上班|打卡|开会|开始|签到)?(?:公司|单位|学校|现场|办公室|车站|机场)?)
        )")).unwrap()
});

pub(super) fn is_request(line: &str) -> bool {
    REQUEST.is_match(line)
}

// Each match must start exactly where the previous one ended. In particular,
// don't fish a duration out of a story about someone else's trip.
pub(super) fn parse(mut line: &str) -> Parsed<'_> {
    let mut parsed = Parsed::default();
    while !line.is_empty() {
        if let Some(c) = REQUEST.captures(line) {
            let q = c.get(0).unwrap().as_str();
            parsed.question = Some((q, c.name("topic").unwrap().as_str()));
            line = &line[q.len()..];
        } else if let Some(c) = DETAIL.captures(line) {
            let raw = c.get(0).unwrap().as_str();
            let kind = if c.name("travel").is_some() {
                Slot::Travel
            } else if c.name("early").is_some() {
                Slot::Early
            } else {
                Slot::Arrival
            };
            let rest = line[raw.len()..]
                .trim_start_matches(['？', '?', '吗', '呢', '啊', '呀', '吧', '了']);
            parsed
                .details
                .push((kind, &line[..line.len() - rest.len()]));
            line = rest;
        } else {
            // Partial clauses such as "九点打游戏" are not arrival times.
            parsed.details.clear();
            break;
        }
        line = line
            .trim_start_matches(|c: char| c.is_whitespace() || "、。！？!?呢啊呀吧了".contains(c));
    }
    parsed
}
pub(super) fn fixed_slot(line: &str) -> Option<Slot> {
    if contains(line, &["如果", "要是", "假如", "吗", "？", "?"]) {
        return None;
    }
    match parse(line).details.as_slice() {
        [(slot, _)] => Some(*slot),
        _ => None,
    }
}
