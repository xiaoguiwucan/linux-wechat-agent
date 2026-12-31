use super::*;
use crate::{
    desktop::{image_hint, session_hint},
    store::hash,
};
use chrono::{Datelike, FixedOffset, NaiveDate, NaiveTime, TimeZone, Timelike};
use rusqlite::{params, OptionalExtension};

#[derive(Clone)]
pub(super) struct Item {
    pub uid: String,
    pub at: i64,
    pub clock: String,
    pub sender: String,
    pub body: String,
    pub kind: &'static str,
    pub source: &'static str,
    pub evidence: &'static str,
    pub index: Option<usize>,
    pub mention: bool,
}
impl Item {
    pub fn status(&self) -> &'static str {
        if self.kind == "image" || self.sender.is_empty() || self.at <= 0 || self.mention {
            "review"
        } else {
            "recovered"
        }
    }
    fn eligible(&self) -> bool {
        self.kind == "image"
            && self.index.is_some()
            && self.at > 0
            && !self.sender.is_empty()
            && matches!(
                (self.source, self.evidence),
                ("pelorus", "preview_tail") | ("archive", "archive_member")
            )
    }
    pub fn photo(&self, name: &str) -> Value {
        json!({"uid":self.uid,"chat":name,"index":self.index,"clock":self.clock,
            "time":stamp(self.at),"timestamp":self.at,"sender":self.sender,"text":self.body,
            "kind":"image","status":self.status(),"eligible":self.eligible(),"author_evidence":self.evidence,"source":self.source})
    }
}

fn id(fields: Value) -> String {
    format!("rc_{}", hash(&fields.to_string()))
}
fn image(row: &Value) -> bool {
    row["kind"] == "image" || row["image_candidate"] == true
}
pub(crate) fn image_uid(frame: &Value, index: usize) -> Option<String> {
    image_id(frame, index, None)
}
fn image_id(frame: &Value, index: usize, observed: Option<i64>) -> Option<String> {
    let rows = frame["messages"].as_array()?;
    let row = rows.get(index)?;
    if !image(row) || text(frame, "active").is_empty() {
        return None;
    }
    // A native row called "图片" may later become "[图片]" when selected.
    // Do not depend on its current selection, absolute screen index or UID
    // of a neighbouring message that may not have arrived yet.
    let prior = rows[..index]
        .iter()
        .rev()
        .take(3)
        .map(|v| {
            if image(v) {
                "[图片]"
            } else {
                text(v, "text")
            }
        })
        .collect::<Vec<_>>();
    let now = Utc::now().timestamp();
    let minute = observed
        .or_else(|| clock(text(row, "time"), now))
        .map(|t| t / 60);
    let unknown_day = minute.is_none().then_some((now + 8 * 3600) / 86400);
    // Consecutive native picture rows share their label and minute. Beyond
    // the third predecessor the old key collapsed an entire run. Preserve
    // existing IDs for the first four and disambiguate later visible rows.
    let run = rows[..index].iter().rev().take_while(|r| image(r)).count();
    if crate::multichat::quoted_photo(row) {
        return Some(id(json!([
            "quoted-image",
            frame["active"],
            minute,
            unknown_day,
            prior,
            run,
            row["quoted_image_sha"]
        ])));
    }
    if run > 3 {
        return Some(id(json!([
            "image",
            frame["active"],
            minute,
            unknown_day,
            prior,
            run
        ])));
    }
    Some(id(json!([
        "image",
        frame["active"],
        minute,
        unknown_day,
        prior
    ])))
}

// Qt substitutes the previous time divider for a photo once a later
// message becomes the tail. Never infer its author from the new preview.
// Require a unique image, three unchanged preceding text controls and a
// later time boundary. Compare to the identity stored while it was the tail.
pub(crate) fn former_tail(frame: &Value, uid: &str, at: i64, sender: &str) -> Option<usize> {
    let rows = frame["messages"].as_array()?;
    let mut indices = rows.iter().enumerate().filter(|(_, r)| image(r));
    let (index, row) = indices.next()?;
    if indices.next().is_some()
        || index < 3
        || index + 1 >= rows.len()
        || row["own"] == true
        || sender.is_empty()
        || (!text(row, "sender").is_empty() && text(row, "sender") != sender)
        || rows[index - 3..index]
            .iter()
            .any(|r| r["kind"] != "text" || text(r, "text").trim().is_empty())
    {
        return None;
    }
    let now = Utc::now().timestamp();
    let divider = clock(text(row, "time"), now)?;
    let next = rows[index + 1..]
        .iter()
        .filter_map(|r| clock(text(r, "time"), now))
        .find(|ts| *ts > divider)?;
    if !(0..=300).contains(&(at - divider)) || at > next || image_id(frame, index, Some(at))? != uid
    {
        return None;
    }
    Some(index)
}

// Only parse clock forms actually emitted by Qt. Floating or unsupported
// dividers stay unverified; never substitute the scanner's wall clock.
pub(crate) fn clock(raw: &str, now: i64) -> Option<i64> {
    let zone = FixedOffset::east_opt(8 * 3600)?;
    let today = zone.timestamp_opt(now, 0).single()?.date_naive();
    let line = raw.trim();
    let colon = line.rfind(':')?;
    let begin = line[..colon]
        .trim_end_matches(|c: char| c.is_ascii_digit())
        .len();
    let mut time = NaiveTime::parse_from_str(&line[begin..], "%H:%M").ok()?;
    let mut prefix = line[..begin].trim();
    for part in ["上午", "下午", "晚上", "凌晨", "中午"] {
        if let Some(day) = prefix.strip_suffix(part) {
            let hour = match (part, time.hour()) {
                ("凌晨" | "上午", 12) => 0,
                ("下午" | "晚上", h @ 1..=11) | ("中午", h @ 1..=2) => h + 12,
                (_, h) => h,
            };
            time = time.with_hour(hour)?;
            prefix = day.trim();
            break;
        }
    }
    let date = match prefix {
        "" | "今天" => today,
        "昨天" => today.pred_opt()?,
        "前天" => today.pred_opt()?.pred_opt()?,
        _ if prefix.starts_with('周') || prefix.starts_with("星期") => {
            let c = prefix.chars().last()?;
            let index = "一二三四五六日"
                .chars()
                .position(|d| d == c || (d == '日' && c == '天'))? as i64;
            let diff = (today.weekday().num_days_from_monday() as i64 - index).rem_euclid(7);
            today.checked_sub_signed(chrono::Duration::days(diff))?
        }
        _ => {
            let mut date = prefix.replace(['年', '月', '/'], "-").replace('日', "");
            let no_year = date.matches('-').count() == 1;
            if no_year {
                date = format!("{}-{date}", today.year())
            }
            let value = NaiveDate::parse_from_str(&date, "%Y-%m-%d").ok()?;
            if no_year && value > today {
                value.with_year(today.year() - 1)?
            } else {
                value
            }
        }
    };
    let at = zone
        .from_local_datetime(&date.and_time(time))
        .single()?
        .timestamp();
    (at <= now && at > 0).then_some(at)
}
fn login(rule: &Rule, sender: &str) -> bool {
    matches!(sender, "我" | "自己" | "You" | "Me" | "系统消息")
        || (!rule.self_name.is_empty() && rule.self_name.eq_ignore_ascii_case(sender))
}

pub(super) fn worth_opening(t: &Ticket, rule: &Rule, previous: i64) -> bool {
    if t.manual {
        return true;
    }
    let Some(row) = &t.original else { return false };
    let line = text(row, "preview");
    let hint = session_hint(line, &rule.self_name);
    let sender = hint
        .as_ref()
        .map(|v| v.0.sender.as_str())
        .or_else(|| image_hint(line));
    if sender.is_some_and(|s| login(rule, s)) {
        return false;
    }
    let unread = row["unread"].as_u64().unwrap_or_default();
    if hint.is_none() && rule.policy["image_capture"] != true && unread < 2 {
        return false;
    }
    let at = clock(text(row, "time"), t.at);
    if at.is_some_and(|t0| t0 < cutoff(rule, t.at)) {
        return false;
    }
    // On first use an ordinary, already-read preview only sets a baseline.
    // A verified muted preview must be newer than the last successful scan.
    unread > 0 || (previous > 0 && sender.is_some() && at.is_some_and(|v| v > previous))
}
pub(super) fn trusted(rule: &Rule, sender: &str) -> bool {
    !sender.is_empty()
        && sender.trim() == sender
        && sender.chars().count() <= 128
        && !sender.chars().any(char::is_control)
        && !login(rule, sender)
        && !crate::directory::ambiguous_sender(&rule.chat, sender)
}
fn mention(rule: &Rule, body: &str, row: &Value) -> bool {
    !text(row, "self_mention").is_empty()
        || crate::conversation::bound_mention(body, &rule.self_name)
        || crate::conversation::quotes_self(row, &rule.self_name)
        || (rule.self_name.is_empty() && body.contains(['@', '＠']))
}

pub(super) fn visible(frame: &Value, t: &Ticket, r: &Rule, after: i64) -> R<(Vec<Item>, String)> {
    if frame["active"] != r.chat
        || frame["verified"] != true
        || frame["group"] != true
        || frame["draft"] != false
        || (frame["switchable"] != true
            && (frame["detached_verified"] != true
                || frame["popup"] != false
                || frame["panel_open"] != false
                || frame["searching"] != false))
        || !frame["window_id"].is_u64()
        || crate::discovery::ambiguous(&r.chat)
    {
        return Err("当前群未通过安全核验".into());
    }
    let session = unique(
        frame["sessions"].as_array().ok_or("未找到会话列表")?,
        &r.chat,
    )
    .filter(|row| row["selected"] == true)
    .ok_or("无法核对唯一的微信会话")?;
    let rows = frame["messages"].as_array().ok_or("未找到聊天记录")?;
    let Some(last) = rows.last() else {
        return Ok((vec![], "当前窗口没有可见历史记录".into()));
    };
    let original = t.original.as_ref().unwrap_or(session);
    let preview = text(original, "preview");
    let hint = session_hint(preview, &r.self_name).map(|h| h.0);
    let photo = image_hint(preview);
    let unread = original["unread"].as_u64().unwrap_or(0) as usize;
    let mut end = rows.len();
    let mut prior = None;
    if let Some(hint) = &hint {
        if last["text"] != hint.body || last["sender"] != hint.sender {
            // A fresh live message arrived while we were waiting. The saved
            // pre-switch preview can bind only one exact earlier text row.
            let mut hits = rows.iter().enumerate().filter(|(_, v)| {
                v["kind"] == "text"
                    && v["text"] == hint.body
                    && v["own"] != true
                    && v["quoted_target"].is_null()
                    && (text(v, "sender").is_empty() || v["sender"] == hint.sender)
            });
            let Some((i, _)) = hits.next().filter(|_| hits.next().is_none()) else {
                return Err("原预览未能与唯一历史行对应，未自动补收".into());
            };
            if i + 1 == rows.len() {
                return Err("聊天末行作者与原预览不一致".into());
            }
            end = i + 1;
            prior = Some(hint.sender.as_str());
        }
    } else if let Some(sender) = photo {
        if !image(last) || last["sender"] != sender {
            return Err("图片预览与当前末行不一致".into());
        }
    }
    let count = if t.manual {
        limit(r)
    } else {
        unread.max(1).min(limit(r))
    };
    let mut found = vec![];
    let warning = if unread > end.min(limit(r)) {
        format!(
            "未读 {unread} 条，本轮仅可核对 {} 个可见位置，可能缺少较早记录",
            end.min(limit(r))
        )
    } else {
        String::new()
    };
    for (i, v) in rows[..end]
        .iter()
        .enumerate()
        .skip(end.saturating_sub(count))
    {
        let is_photo = image(v);
        let tail = i + 1 == end;
        if v["own"] == true
            || login(r, text(v, "sender"))
            || (!is_photo && v["kind"] != "text")
            || (is_photo && r.policy["image_capture"] != true)
        {
            continue;
        }
        let body = if is_photo {
            "[图片]"
        } else {
            text(v, "text")
        };
        if body.trim().is_empty() || body.chars().count() > 4000 || body.contains('\0') {
            continue;
        }
        let name = if tail {
            prior.unwrap_or_else(|| text(v, "sender"))
        } else {
            ""
        };
        if login(r, name) {
            continue;
        }
        let matched = tail
            && (hint
                .as_ref()
                .is_some_and(|h| !is_photo && h.body == body && h.sender == name)
                || (is_photo && photo == Some(name)));
        let clock_text = if tail && matched && !text(original, "time").is_empty() {
            text(original, "time")
        } else {
            text(v, "time")
        };
        let at = clock(clock_text, t.at).unwrap_or_default();
        if at > 0 && at < after {
            continue;
        }
        let verified = matched && trusted(r, name);
        let sender = if verified { name } else { "" };
        let uid = if is_photo {
            image_uid(frame, i).ok_or("未找到图片位置")?
        } else {
            // Collapse indistinguishable repeated rows; never assign a
            // second person solely because the body matches.
            id(json!(["text", r.chat, at, body, sender]))
        };
        found.push(Item {
            uid,
            at,
            clock: clock_text.into(),
            sender: sender.into(),
            body: body.into(),
            kind: if is_photo { "image" } else { "text" },
            source: "pelorus",
            evidence: if verified {
                "preview_tail"
            } else {
                "unverified"
            },
            index: Some(i),
            mention: !is_photo && mention(r, body, v),
        });
    }
    Ok((found, warning))
}

pub(super) fn archive(r: &Rule, after: i64, through: i64) -> R<Vec<Item>> {
    let Some(db) = crate::archive::open(&crate::runtime(), "memory/wechat_memory.sqlite")? else {
        return Ok(vec![]);
    };
    let err = |_: rusqlite::Error| "已有只读消息库缺少可核对的字段".to_owned();
    let room:Option<String>=db.query_row("SELECT username FROM chats WHERE trim(display_name)=?1
        GROUP BY trim(display_name) HAVING count(*)=1 AND is_group=1 AND username LIKE '%@chatroom'",
        [&r.chat],|row|row.get(0)).optional().map_err(err)?;
    let Some(room) = room else { return Ok(vec![]) };
    if !crate::archive::identity_ok(&db, &r.chat, &room) {
        return Err("原群身份已变化，已暂停旧归档补收".into());
    }
    let mut stmt=db.prepare("SELECT message_uid,create_time,coalesce(nullif(message_content,''),compress_content,'')
        FROM messages WHERE chat_username=?1 AND type_label='text' AND create_time BETWEEN ?2 AND ?3
        AND length(coalesce(nullif(message_content,''),compress_content,''))<=4300
        ORDER BY create_time DESC,local_id DESC LIMIT ?4").map_err(err)?;
    let source = stmt
        .query_map(params![room, after, through, limit(r)], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, String>(2)?,
            ))
        })
        .map_err(err)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(err)?;
    if source.is_empty() {
        return Ok(vec![]);
    }
    let names = crate::lab::member_names(&room);
    let own = std::env::var("WECHAT_ACCOUNT_USERNAME").unwrap_or_default();
    let mut items = Vec::new();
    for (uid, at, raw) in source.into_iter().rev() {
        let (member, body) = crate::lab::split_group_sender(&raw);
        if uid.is_empty()
            || member.is_empty()
            || member == own
            || body.trim().is_empty()
            || body.chars().count() > 4000
        {
            continue;
        }
        let name = names.get(member).map_or("", String::as_str);
        if login(r, name) {
            continue;
        }
        let verified = trusted(r, name)
            && names
                .values()
                .filter(|n| n.as_str() == name)
                .take(2)
                .count()
                == 1;
        items.push(Item {
            uid: id(json!(["archive", room, uid])),
            at,
            clock: String::new(),
            sender: if verified { name.into() } else { String::new() },
            body: body.into(),
            kind: "text",
            source: "archive",
            evidence: if verified {
                "archive_member"
            } else {
                "unverified"
            },
            index: None,
            mention: mention(r, body, &Value::Null),
        });
    }
    Ok(items)
}
