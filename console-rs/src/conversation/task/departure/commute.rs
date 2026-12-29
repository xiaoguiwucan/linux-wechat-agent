//! A calculation is grounded only in the current speaker's task slots.
//! Unknown times or ambiguous alternatives are never filled from room history.
use super::{parse, Slot};
use regex::Regex;
use serde_json::{json, Value};
use std::sync::LazyLock;

pub(crate) fn missing(parts: &[&str]) -> bool {
    let (mut asked, mut time, mut trip) = (false, false, false);
    for part in parts {
        let mut body = part.trim();
        if body.starts_with(['@', '＠']) {
            if let Some((_, rest)) = body
                .split_once('\u{2005}')
                .or_else(|| body.split_once(char::is_whitespace))
            {
                body = rest.trim()
            }
        }
        for clause in body.split(['，', ',', '。', '！', '!', '；', ';', '？', '?', '\n']) {
            let p = parse(clause.trim());
            asked |= p.question.is_some();
            for (k, _) in p.details {
                time |= k == Slot::Arrival;
                trip |= k == Slot::Travel;
            }
        }
    }
    asked && !(time && trip)
}

fn normalize(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_whitespace())
        .map(|c| match c {
            '０'..='９' => char::from(b'0' + (c as u32 - '０' as u32) as u8),
            '：' => ':',
            _ => c,
        })
        .collect()
}
fn number(s: &str) -> Option<u32> {
    if s.is_empty() {
        return None;
    }
    if s.bytes().all(|c| c.is_ascii_digit()) {
        return s.parse::<u32>().ok().filter(|n| *n < 1440);
    }
    let digit = |c| match c {
        '零' | '〇' => Some(0),
        '一' => Some(1),
        '二' | '两' => Some(2),
        '三' => Some(3),
        '四' => Some(4),
        '五' => Some(5),
        '六' => Some(6),
        '七' => Some(7),
        '八' => Some(8),
        '九' => Some(9),
        _ => None,
    };
    if let Some((t, u)) = s.split_once('十') {
        if t.chars().count() > 1 || u.chars().count() > 1 {
            return None;
        }
        let tens = if let Some(c) = t.chars().next() {
            digit(c)?
        } else {
            1
        };
        let units = if let Some(c) = u.chars().next() {
            digit(c)?
        } else {
            0
        };
        Some(tens * 10 + units)
    } else if s.chars().count() <= 2 {
        s.chars().try_fold(0, |n, c| Some(10 * n + digit(c)?))
    } else {
        None
    }
}
const NUM: &str = r"[0-9零〇一二两三四五六七八九十]+";
static CLOCK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
 r"(?P<period>明早|明晚|早上|早晨|上午|凌晨|中午|下午|晚上)?(?P<h>{NUM})(?:[:](?P<m>[0-9]{{2}})|[点时](?P<ch>半|一刻|三刻|{NUM}分?)?)")).unwrap()
});
fn clock(c: &regex::Captures<'_>) -> Option<i32> {
    let mut h = number(&c["h"])?;
    match c.name("period").map(|v| v.as_str()) {
        Some("明晚" | "下午" | "晚上") if (1..12).contains(&h) => h += 12,
        Some("中午") if (1..=3).contains(&h) => h += 12,
        Some("凌晨") if h == 12 => h = 0,
        Some("早上" | "早晨" | "明早" | "上午" | "凌晨") if h > 12 => return None,
        _ => (),
    }
    let m = match c.name("m").or_else(|| c.name("ch")).map(|s| s.as_str()) {
        None => 0,
        Some("半") => 30,
        Some("一刻") => 15,
        Some("三刻") => 45,
        Some(raw) => number(raw.trim_end_matches('分'))?,
    };
    (h < 24 && m < 60).then_some((h * 60 + m) as i32)
}
fn duration(s: &str) -> Option<i32> {
    static D: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(&format!(
      r"(?:(?P<n>{NUM})个?(?P<unit>分钟|分|刻钟|半小时|小时)(?P<tail>半|{NUM}分钟)?|半个?小时)"
    )).unwrap()
    });
    if s.contains("不用提前") || s.contains("不必提前") || s.contains("不需要提前") {
        return Some(0);
    }
    let c = D.captures(s)?;
    let Some(raw) = c.name("n") else {
        return Some(30);
    };
    let n = number(raw.as_str())? as i32;
    let minutes = match &c["unit"] {
        "分钟" | "分" => n,
        "刻钟" => n * 15,
        "半小时" => n * 60 + 30,
        "小时" => {
            n * 60
                + match c.name("tail").map(|s| s.as_str()) {
                    Some("半") => 30,
                    Some(t) => number(t.trim_end_matches("分钟"))? as i32,
                    None => 0,
                }
        }
        _ => return None,
    };
    (minutes < 1440).then_some(minutes)
}
fn time(min: i32) -> String {
    let m = min.rem_euclid(1440);
    format!("{:02}:{:02}", m / 60, m % 60)
}
pub(crate) fn facts(d: &Value) -> Option<Value> {
    if !super::is_request(d["task_goal"].as_str()?) {
        return None;
    }
    let (mut target, mut travel, mut early) = (None, None, None);
    for item in d["task_constraints"].as_array()? {
        let line = item.as_str()?;
        let s = normalize(line);
        let c = super::fixed_slot(line)?;
        match c {
            Slot::Arrival if target.is_none() => target = Some(clock(&CLOCK.captures(&s)?)?),
            Slot::Travel if travel.is_none() => travel = Some(duration(&s)?),
            Slot::Early if early.is_none() => early = Some(duration(&s)?),
            _ => return None,
        }
    }
    let mut v = json!({"arrival":target.map(time),"travel_minutes":travel,"early_minutes":early});
    if let (Some(end), Some(trip)) = (target, travel) {
        let depart = end - trip - early.unwrap_or(0);
        if depart < -1440 {
            return None;
        }
        v["leave_at"] = json!(time(depart));
        v["previous_day"] = json!(depart < 0);
        v["arrive_by"] = json!(time(end - early.unwrap_or(0)));
    }
    Some(v)
}

// Preserve natural wording when it contains the verified result. Supply a
// short correction for a conflicting or omitted departure time.
pub(crate) fn checked(body: String, d: &Value) -> String {
    let Some(v) = facts(d) else { return body };
    let Some(expected) = v["leave_at"].as_str() else {
        return body;
    };
    let prev = v["previous_day"] == true;
    let s = normalize(&body);
    let mut wrong_role = false;
    for cap in CLOCK.captures_iter(&s) {
        let suffix = &s[cap.get(0).unwrap().end()..];
        let Some(t) = clock(&cap).map(time) else {
            wrong_role = true;
            break;
        };
        if (["出门", "出发", "走", "动身"]
            .iter()
            .any(|w| suffix.starts_with(w))
            && t != expected)
            || (["到", "抵达"].iter().any(|w| suffix.starts_with(w))
                && t == expected
                && v["arrive_by"] != t)
        {
            wrong_role = true;
        }
    }
    let found = CLOCK
        .captures_iter(&s)
        .filter_map(|c| clock(&c))
        .map(time)
        .collect::<Vec<_>>();
    if !wrong_role
        && found.iter().any(|x| x == expected)
        && found
            .iter()
            .all(|x| x == expected || v["arrive_by"] == *x || v["arrival"] == *x)
        && (!prev
            || ["前一", "前天", "昨晚", "头天"]
                .iter()
                .any(|t| s.contains(t)))
    {
        return body;
    }
    let day = if prev { "前一天" } else { "" };
    let at = v["arrive_by"].as_str().unwrap_or("");
    if v["early_minutes"].as_i64().is_some_and(|m| m > 0) {
        format!(
            "{day}{expected} 出门，{at} 到，正好提前 {} 分钟。",
            v["early_minutes"]
        )
    } else {
        format!("{day}{expected} 出门，{at} 到。")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn example(slots: &[&str]) -> Value {
        json!({"task_goal":"帮我算一下明天几点出门","task_constraints":slots})
    }
    #[test]
    fn independent_durations_and_real_clock() {
        let d = example(&["早上九点半要到公司", "路上要四十分钟", "还得提前十五分钟到"]);
        let v = facts(&d).unwrap();
        assert_eq!(v["leave_at"], "08:35");
        assert_eq!(v["arrive_by"], "09:15");
        assert!(checked("8:50出门吧".into(), &d).contains("08:35"));
        assert!(checked("8:35到，9:15出门".into(), &d).contains("08:35 出门"));
        let text = "八点三十五分出门刚好。";
        assert_eq!(checked(text.into(), &d), text);
        assert!(facts(&example(&["上午9:30到公司"])).unwrap()["leave_at"].is_null());
        assert!(facts(&example(&["路上要四十分钟", "路上要五十分钟"])).is_none());
    }
    #[test]
    fn previous_day_and_afternoon() {
        let v = facts(&example(&["凌晨零点一刻到", "路上半小时"])).unwrap();
        assert_eq!(v["leave_at"], "23:45");
        assert_eq!(v["previous_day"], true);
        let v = facts(&example(&[
            "下午三点到",
            "路上要1小时20分钟",
            "提前10分钟到",
        ]))
        .unwrap();
        assert_eq!(v["leave_at"], "13:30");
    }
}
