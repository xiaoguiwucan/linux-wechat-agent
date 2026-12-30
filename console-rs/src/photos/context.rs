//! Resolve the picture *before* looking for a caption. A delayed, missing or
//! invalid caption must never promote a different photo to the requested slot.
use super::*;
use rusqlite::OptionalExtension;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Reference {
    Previous(usize),
    Latest,
    Unspecified,
    Ambiguous,
}

fn reference(body: &str) -> Reference {
    let body = body.trim();
    if [
        "倒数第二张",
        "倒数第2张",
        "倒数第三张",
        "倒数第3张",
        "上上张",
        "前前张",
        "上上一张",
    ]
    .iter()
    .any(|s| body.contains(s))
    {
        return Reference::Previous(if body.contains("倒数第二") || body.contains("倒数第2") {
            1
        } else {
            2
        });
    }
    let previous = [
        "上一张",
        "上张图",
        "那张之前",
        "前一张",
        "前一幅",
        "上一个图",
        "前一张图",
        "上张呢",
        "前张图",
    ]
    .iter()
    .any(|s| body.contains(s));
    let latest = explicit_latest(body) || body.contains("这张图") || body.contains("这张照片");
    if (latest && previous)
        || [
            "第一张",
            "第二张",
            "第三张",
            "第1张",
            "第2张",
            "第3张",
            "前两张",
            "这两张",
            "那两张",
            "两张图",
            "哪张",
            "哪一张",
        ]
        .iter()
        .any(|s| body.contains(s))
    {
        Reference::Ambiguous
    } else if previous {
        Reference::Previous(1)
    } else if latest {
        Reference::Latest
    } else {
        Reference::Unspecified
    }
}

fn explicit_latest(body: &str) -> bool {
    [
        "最新一张",
        "最新那张",
        "最后一张",
        "刚发这张",
        "刚发那张",
        "刚发的图",
        "刚才那张",
        "刚刚那张",
        "刚才的图",
        "刚才发的图",
        "刚刚发的图",
        "刚发的照片",
        "刚才的照片",
        "刚才发的照片",
        "刚刚发的照片",
    ]
    .iter()
    .any(|s| body.contains(s))
}

// A reference to an already sent picture must not request a new upload.
// Present-tense “这张图” alone can still precede a new attachment.
pub(crate) fn previous_reference(body: &str) -> bool {
    explicit_latest(body)
        || matches!(
            reference(body),
            Reference::Previous(_) | Reference::Ambiguous
        )
}

pub(crate) struct PhotoScope<'a> {
    pub chat: &'a str,
    pub sender: &'a str,
    pub range: std::ops::RangeInclusive<i64>,
    pub body: &'a str,
    pub expected: Option<&'a str>,
    pub anchor: Option<&'a str>,
    pub limit: usize,
    pub paired: bool,
}

pub(crate) struct Caption {
    pub id: String,
    pub at: i64,
    pub summary: String,
    pub offset: usize,
}

impl PhotoScope<'_> {
    pub fn caption(
        &self,
        store: &Connection,
        ai: &Connection,
    ) -> rusqlite::Result<Option<Caption>> {
        if self.chat.is_empty() || self.sender.trim().is_empty() || self.range.is_empty() {
            return Ok(None);
        }
        let limit = self.limit.clamp(1, 8);
        let reference = if self.paired {
            // Only the verified newly attached image may answer this turn.
            if self.expected.is_none() {
                return Ok(None);
            }
            Reference::Latest
        } else {
            reference(self.body)
        };
        let mut offset = match reference {
            Reference::Previous(n) if n < limit => n,
            Reference::Latest | Reference::Unspecified => 0,
            _ => return Ok(None),
        };
        // A quote-verified attachment can finish after a newer upload. Fetch
        // its exact UID even if it is outside the newest N rows. Without a
        // verified pair we still reject equal-time ambiguity at the boundary.
        let mut stmt = store.prepare(
            "SELECT message_uid,content_sha256,create_time FROM messages
             WHERE chat_username=?1 AND sender_display_name=?2 AND source_message_db='wechat_capture'
             AND type_label='image' AND create_time BETWEEN ?3 AND ?4
             AND (?6 IS NULL OR message_uid=?6)
             ORDER BY create_time DESC,message_uid DESC LIMIT ?5")?;
        let photos = stmt
            .query_map(
                params![
                    self.chat,
                    self.sender,
                    self.range.start(),
                    self.range.end(),
                    limit + 1,
                    if self.paired { self.expected } else { None }
                ],
                |row| Ok((txt(row, 0), txt(row, 1), int(row, 2))),
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let Some((latest, _, latest_at)) = photos.first() else {
            return Ok(None);
        };
        // A previous-reference answer may have selected an older photo.
        // Keep the same verified identity on "那它呢" instead of jumping back
        // to the newest one. A new attachment or explicit selector wins.
        if reference == Reference::Unspecified {
            if let Some(anchor) = self.anchor {
                let mut matches = photos
                    .iter()
                    .take(limit)
                    .enumerate()
                    .filter(|(_, (id, ..))| {
                        crate::memories::photo_source_id(self.chat, id) == anchor
                    });
                let Some((index, _)) = matches.next() else {
                    return Ok(None);
                };
                if matches.next().is_some() {
                    return Ok(None);
                }
                offset = index;
            } else if photos.len() > 1 && self.expected.is_none() {
                return Ok(None);
            }
        }
        if self.expected.is_some_and(|uid| uid != latest)
            || photos
                .windows(2)
                .take(offset + 1)
                .any(|pair| pair[0].2 == pair[1].2)
            || *latest_at <= 0
        {
            return Ok(None);
        }
        let Some((id, sha, at)) = photos.get(offset) else {
            return Ok(None);
        };
        if id.is_empty() || sha.len() != 64 || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Ok(None);
        }
        let summary = ai
            .query_row(
                "SELECT summary FROM image_understanding_cache
             WHERE chat_username=?1 AND message_uid=?2 AND media_sha256=?3
             ORDER BY updated_at DESC LIMIT 1",
                params![self.chat, id, sha],
                |row| Ok(txt(row, 0)),
            )
            .optional()?;
        Ok(summary
            .filter(|s| !stale_summary(s))
            .map(|summary| Caption {
                id: id.clone(),
                at: *at,
                summary,
                offset,
            }))
    }
}
