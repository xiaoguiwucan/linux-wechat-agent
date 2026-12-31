//! A history observation may match a live row or another source, at most
//! once per provider and occurrence. A short phrase is not a message ID.
use super::*;

pub(super) fn normalize(body: &str) -> String {
    body.replace("\r\n", "\n").trim().to_owned()
}

fn time_window(at: i64, precision: i64) -> (i64, i64) {
    if precision == 60 {
        (at, at + 71)
    } else {
        (at - 3, at + 15)
    }
}
fn content(kind: &str, body: &str) -> String {
    match kind {
        "image" => "[图片]".into(),
        "voice" => "[语音]".into(),
        "sticker" => "[表情]".into(),
        "video" => "[视频]".into(),
        "link_or_file" => "[文件]".into(),
        _ => normalize(body),
    }
}
fn same(who: &str, name: &str) -> bool {
    !name.is_empty() && !who.is_empty() && who.eq_ignore_ascii_case(name.trim())
}

struct Entry<'a> {
    uid: &'a str,
    chat: &'a str,
    source: &'a str,
    sender: &'a str,
    body: &'a str,
    kind: &'a str,
    at: i64,
    precision: i64,
}
impl Entry<'_> {
    fn matches_live(&self, db: &Connection) -> Sql<Option<i64>> {
        if self.at <= 0 || self.sender.is_empty() {
            return Ok(None);
        }
        let (a, b) = time_window(self.at, self.precision);
        let mut q=db.prepare_cached("SELECT r.seq,r.sender,r.text,r.kind,
           (SELECT json_extract(d.detail,'$.parts') FROM decision_links l JOIN decisions d ON d.seq=l.decision_seq
             WHERE l.record_seq=r.seq AND d.chat=r.chat AND json_valid(d.detail) LIMIT 1)
          FROM records r WHERE r.chat=?1 AND r.kind IN ('received','sent') AND r.at BETWEEN ?2 AND ?3
          AND NOT EXISTS(SELECT 1 FROM history_items h WHERE h.chat=r.chat AND h.source=?4
            AND h.match_record_seq=r.seq AND h.uid<>?5 AND h.digest=?7)
          ORDER BY abs(r.at-?6),r.seq LIMIT 501")?;
        let expected = content(self.kind, self.body);
        let digest = hash(&expected);
        let mut rows = q.query(params![
            self.chat,
            a,
            b,
            self.source,
            self.uid,
            self.at,
            digest
        ])?;
        while let Some(r) = rows.next()? {
            let who: String = r.get(1)?;
            let body: String = r.get(2)?;
            let is_own = r.get::<_, String>(3)? == "sent";
            if is_own || !same(self.sender, &who) {
                continue;
            }
            if normalize(&body) != expected
                && !(self.kind == "sticker" && body == "[动画表情]")
                && !r
                    .get::<_, Option<String>>(4)?
                    .and_then(|s| serde_json::from_str::<Vec<String>>(&s).ok())
                    .is_some_and(|parts| {
                        parts.len() > 1 && parts.iter().any(|v| normalize(v) == expected)
                    })
            {
                continue;
            }
            return r.get(0).map(Some);
        }
        Ok(None)
    }
    fn prior(&self, db: &Connection, digest: &str) -> Sql<Option<String>> {
        if self.at <= 0 || self.sender.is_empty() {
            return Ok(None);
        }
        db.query_row(
            "SELECT h.uid FROM history_items h
          WHERE h.chat=?1 AND h.digest=?2 AND h.at BETWEEN ?3-71 AND ?3+71
           AND h.kind=?4 AND h.sender=?5 COLLATE NOCASE AND h.source<>?6
           AND h.status='recovered' AND (
             (h.precision_seconds=60 AND ?3 BETWEEN h.at AND h.at+59)
             OR (?7=60 AND h.at BETWEEN ?3 AND ?3+59)
             OR (h.precision_seconds=1 AND ?7=1 AND abs(h.at-?3)<=2))
           AND NOT EXISTS(SELECT 1 FROM history_items a WHERE a.match_uid=h.uid AND a.source=?6)
          ORDER BY abs(h.at-?3),h.seq LIMIT 1",
            params![
                self.chat,
                digest,
                self.at,
                self.kind,
                self.sender,
                self.source,
                self.precision
            ],
            |r| r.get(0),
        )
        .optional()
    }
}

fn mark_live(db: &Connection, uid: &str, record: i64) -> Sql<()> {
    // Also move aliases onto this occurrence. Keep their source identity
    // so a second legitimate copy of the same sentence has a free slot.
    db.execute("UPDATE history_items SET status='matched',reason='已在实时记录中核对',match_record_seq=?2,match_uid=NULL
       WHERE uid=?1 OR match_uid=?1",params![uid,record])?;
    Ok(())
}

/// Returns true only for a previously unseen provider ID. A proof upgrade
/// never increments progress twice. This module has no access to Desktop.
pub(super) fn insert(
    db: &Connection,
    chat: &str,
    own_name: &str,
    row: &Item,
    stamp: i64,
) -> Sql<bool> {
    let uid = row.uid(chat);
    let prev = db
        .query_row(
            "SELECT status,verified FROM history_items WHERE uid=?1",
            [&uid],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?)),
        )
        .optional()?;
    if prev
        .as_ref()
        .is_some_and(|(status, verified)| status != "review" || *verified || !row.verified)
    {
        return Ok(false);
    }
    if row.body.trim().is_empty() || row.body.contains('\0') || row.key.is_empty() {
        return Ok(false);
    }
    let body = normalize(&row.body);
    let digest = hash(&content(&row.kind, &body));
    let author = row.sender.trim();
    let who = if label(author, 128) { author } else { "" };
    let t = row.at;
    let e = Entry {
        uid: &uid,
        chat,
        source: row.source,
        sender: who,
        body: &body,
        kind: &row.kind,
        at: t,
        precision: row.precision,
    };
    let live = e.matches_live(db)?;
    let valid = row.verified
        && !who.is_empty()
        && (EARLIEST..=stamp + 60).contains(&t)
        && !own(who, own_name)
        && !matches!(who, "系统消息" | "系统通知")
        && KINDS.contains(&row.kind.as_str());
    let other = if valid && live.is_none() {
        e.prior(db, &digest)?
    } else {
        None
    };
    let (status, reason) = if live.is_some() {
        ("matched", "已在实时记录中核对")
    } else if own(who, own_name) {
        ("matched", "登录账号发出的消息，不计为漏收")
    } else if other.is_some() {
        ("matched", "同一条消息已由其他来源补收")
    } else if valid {
        (
            "recovered",
            safe_reason(&row.reason, "已补入历史，不触发回复"),
        )
    } else {
        (
            "review",
            safe_reason(&row.reason, "时间或发言人缺少独立证据"),
        )
    };
    db.prepare_cached("INSERT INTO history_items(uid,chat,at,sender,body,kind,source,source_key,
          digest,verified,precision_seconds,first_seen,status,reason,match_record_seq,match_uid)
          VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16)
          ON CONFLICT(uid) DO UPDATE SET at=excluded.at,sender=excluded.sender,body=excluded.body,kind=excluded.kind,
          verified=excluded.verified,precision_seconds=excluded.precision_seconds,digest=excluded.digest,
          status=excluded.status,reason=excluded.reason,match_record_seq=excluded.match_record_seq,match_uid=excluded.match_uid
          WHERE history_items.chat=excluded.chat AND history_items.status='review' AND history_items.verified=0 AND excluded.verified=1")?
        .execute(params![uid,chat,t,who,body,row.kind,row.source,row.key,digest,valid,row.precision,stamp,
             status,reason,live,other])?;
    Ok(prev.is_none())
}

pub(super) fn late(db: &Connection, chat: &str, after: i64, limit: i64) -> Sql<(i64, bool)> {
    let mut live = db.prepare_cached(
        "SELECT seq,at FROM records WHERE chat=?1 AND seq>?2
        AND kind IN('received','sent') ORDER BY seq LIMIT ?3",
    )?;
    let mut records = live
        .query_map(params![chat, after, limit + 1], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))
        })?
        .collect::<Sql<Vec<_>>>()?;
    let more = records.len() > limit as usize;
    records.truncate(limit as usize);
    let mut cursor = after;
    let mut seen = HashSet::new();
    let mut changes = db.prepare_cached(
        "SELECT uid,source,sender,body,kind,at,precision_seconds FROM history_items
       WHERE chat=?1 AND status IN ('recovered','review') AND at BETWEEN ?2-71 AND ?2+3
       ORDER BY abs(at-?2),seq",
    )?;
    for (seq, time) in records {
        cursor = seq;
        let mut rows = changes.query(params![chat, time])?;
        while let Some(r) = rows.next()? {
            let uid: String = r.get(0)?;
            if !seen.insert(uid.clone()) {
                continue;
            }
            let row = Entry {
                uid: &uid,
                chat,
                source: &r.get::<_, String>(1)?,
                sender: &r.get::<_, String>(2)?,
                body: &r.get::<_, String>(3)?,
                kind: &r.get::<_, String>(4)?,
                at: r.get(5)?,
                precision: r.get(6)?,
            };
            if let Some(id) = row.matches_live(db)? {
                mark_live(db, &uid, id)?;
            }
        }
    }
    Ok((cursor, more))
}

fn item_state(db: &Connection, chat: &str, item: &Item) -> Sql<(String, String, Option<i64>)> {
    let uid = item.uid(chat);
    let stored = db
        .query_row(
            "SELECT sender,status,match_record_seq FROM history_items WHERE uid=?1 AND chat=?2",
            params![uid, chat],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<i64>>(2)?,
                ))
            },
        )
        .optional()?;
    if let Some((sender, status, matched)) = stored {
        let known = if !item.sender.is_empty() {
            item.sender.clone()
        } else {
            sender
        };
        Ok((known, status, matched))
    } else {
        Ok((item.sender.clone(), String::new(), None))
    }
}

fn author_ok(known: &str, rec_kind: &str, rec_sender: &str) -> bool {
    known.is_empty() || (rec_kind == "received" && same(known, rec_sender))
}

fn ordered_dated(db: &Connection, chat: &str, window: &[Item]) -> Sql<()> {
    // Both native chat-records and Linux Qt group windows can include own `sent`
    // rows without `own=true`. Any known third-party author is still gated by
    // `author_ok`, which requires `rec_kind == "received"` and exact sender match.
    let mut q = db.prepare_cached(
        "SELECT a.seq,a.kind,a.sender,a.text,b.seq,b.kind,b.sender,b.text
        FROM records a JOIN records b ON b.seq=
            (SELECT min(seq) FROM records WHERE chat=a.chat AND kind IN ('sent','received') AND seq>a.seq)
        WHERE a.chat=?1 AND b.chat=a.chat AND a.kind IN ('sent','received')
          AND a.at BETWEEN ?2 AND ?3 AND b.at BETWEEN ?4 AND ?5
          AND trim(a.text)=?6 AND trim(b.text)=?7 LIMIT 100",
    )?;
    for pair in window.windows(2) {
        if pair[0].source != pair[1].source || !matches!(pair[0].source, "native" | "desktop") {
            continue;
        }
        // Native chat-records window renders newest-to-oldest; group windows oldest-to-newest.
        let (a, b) = if pair[0].source == "native" {
            (&pair[1], &pair[0])
        } else {
            (&pair[0], &pair[1])
        };
        if a.at <= 0
            || b.at <= 0
            || a.at > b.at
            || b.at - a.at > 30 * DAY
            || a.kind != "text"
            || b.kind != "text"
        {
            continue;
        }
        let body_a = normalize(&a.body);
        let body_b = normalize(&b.body);
        if body_a == body_b || body_a.chars().count() + body_b.chars().count() < 6 {
            continue;
        }
        let (known_a, status_a, _) = item_state(db, chat, a)?;
        let (known_b, status_b, _) = item_state(db, chat, b)?;
        if !(known_a.is_empty() && status_a == "review")
            && !(known_b.is_empty() && status_b == "review")
        {
            continue;
        }
        let (a_lo, a_hi) = time_window(a.at, 60);
        let (b_lo, b_hi) = time_window(b.at, 60);
        let mut hits = Vec::new();
        let mut rows = q.query(params![chat, a_lo, a_hi, b_lo, b_hi, body_a, body_b])?;
        while let Some(r) = rows.next()? {
            let (a_seq, a_kind, a_sender, a_text): (i64, String, String, String) =
                (r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?);
            let (b_seq, b_kind, b_sender, b_text): (i64, String, String, String) =
                (r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?);
            if normalize(&a_text) != body_a || normalize(&b_text) != body_b {
                continue;
            }
            if !author_ok(&known_a, &a_kind, &a_sender) || !author_ok(&known_b, &b_kind, &b_sender)
            {
                continue;
            }
            hits.push((a_seq, b_seq));
            if hits.len() > 1 {
                break;
            }
        }
        drop(rows);
        let [(x, y)] = hits.as_slice() else {
            continue;
        };
        for (item, known, id) in [(a, &known_a, *x), (b, &known_b, *y)] {
            if !known.is_empty() {
                continue;
            }
            db.execute(
                "UPDATE history_items SET status='matched',match_record_seq=?2,
                  reason='时间和相邻消息均已在实时记录核对，未推断作者'
                WHERE uid=?1 AND chat=?3 AND status='review' AND sender='' AND NOT EXISTS(
                  SELECT 1 FROM history_items WHERE chat=?3 AND match_record_seq=?2 AND source=?4)",
                params![item.uid(chat), id, chat, item.source],
            )?;
        }
    }
    Ok(())
}

struct LiveRec {
    seq: i64,
    at: i64,
    kind: String,
    sender: String,
    body: String,
}

fn reconcile_undated(
    db: &Connection,
    chat: &str,
    window: &[Item],
    next_dated: Option<i64>,
) -> Sql<()> {
    let mut has_target = false;
    for item in window {
        if item.source == "desktop" && item.kind == "text" && item.at == 0 && item.sender.is_empty()
        {
            let (known, status, _) = item_state(db, chat, item)?;
            if known.is_empty() && status == "review" {
                has_target = true;
                break;
            }
        }
    }
    if !has_target {
        return Ok(());
    }
    let mut claimed: HashSet<i64> = {
        let mut q = db.prepare_cached(
            "SELECT match_record_seq FROM history_items
            WHERE chat=?1 AND source='desktop' AND match_record_seq IS NOT NULL",
        )?;
        let rows = q
            .query_map([chat], |r| r.get::<_, i64>(0))?
            .collect::<Sql<HashSet<_>>>()?;
        rows
    };
    let mut start = 0;
    while start < window.len() {
        if window[start].source != "desktop" || window[start].kind != "text" {
            start += 1;
            continue;
        }
        let mut end = start;
        while end < window.len() && window[end].source == "desktop" && window[end].kind == "text" {
            end += 1;
        }
        let slice = &window[start..end];
        if !slice.iter().any(|r| r.at == 0 && r.sender.is_empty()) {
            start = end;
            continue;
        }
        let before_anchor = window[..start]
            .iter()
            .rev()
            .find(|r| r.source == "desktop" && r.at > 0)
            .map(|r| r.at);
        let after_anchor = window[end..]
            .iter()
            .find(|r| r.source == "desktop" && r.at > 0)
            .map(|r| r.at)
            .or(next_dated);

        let mut bodies = Vec::with_capacity(slice.len());
        let mut states = Vec::with_capacity(slice.len());
        for item in slice {
            bodies.push(normalize(&item.body));
            states.push(item_state(db, chat, item)?);
        }

        let has_desktop_anchor =
            before_anchor.is_some() || after_anchor.is_some() || slice.iter().any(|r| r.at > 0);
        let (recs, native_matched) = if has_desktop_anchor {
            let max_t = after_anchor
                .map(|t| t.saturating_add(71))
                .or_else(|| {
                    slice
                        .last()
                        .filter(|r| r.at > 0)
                        .map(|r| r.at.saturating_add(71))
                })
                .unwrap_or_else(|| {
                    let lo = before_anchor
                        .or_else(|| slice.iter().find(|r| r.at > 0).map(|r| r.at))
                        .unwrap_or(EARLIEST);
                    lo.saturating_add(30 * DAY + 71)
                });
            let min_t = before_anchor
                .or_else(|| slice.first().filter(|r| r.at > 0).map(|r| r.at))
                .unwrap_or_else(|| max_t.saturating_sub(30 * DAY).max(EARLIEST));
            let mut q = db.prepare_cached(
                "SELECT seq,at,kind,sender,text FROM records
                WHERE chat=?1 AND kind IN ('sent','received') AND at BETWEEN ?2 AND ?3
                ORDER BY seq ASC LIMIT 5001",
            )?;
            let list = q
                .query_map(params![chat, min_t, max_t], |r| {
                    Ok(LiveRec {
                        seq: r.get(0)?,
                        at: r.get(1)?,
                        kind: r.get(2)?,
                        sender: r.get(3)?,
                        body: normalize(&r.get::<_, String>(4)?),
                    })
                })?
                .collect::<Sql<Vec<_>>>()?;
            if list.len() > 5000 {
                start = end;
                continue;
            }
            (list, HashSet::new())
        } else {
            let range: Option<(Option<i64>, Option<i64>)> = db
                .query_row(
                    "SELECT min(r.at),max(r.at) FROM records r
                    JOIN history_items h ON h.match_record_seq=r.seq
                    WHERE h.chat=?1 AND r.chat=?1 AND r.kind IN ('sent','received')
                      AND h.source='native' AND h.status='matched' AND h.at>0",
                    [chat],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let Some((Some(lo), Some(hi))) = range else {
                start = end;
                continue;
            };
            let native_seqs: HashSet<i64> = {
                let mut q = db.prepare_cached(
                    "SELECT DISTINCT h.match_record_seq FROM history_items h
                    WHERE h.chat=?1 AND h.source='native' AND h.status='matched'
                      AND h.at>0 AND h.match_record_seq IS NOT NULL",
                )?;
                let rows = q
                    .query_map([chat], |r| r.get::<_, i64>(0))?
                    .collect::<Sql<HashSet<_>>>()?;
                rows
            };
            let mut q = db.prepare_cached(
                "SELECT seq,at,kind,sender,text FROM records
                WHERE chat=?1 AND kind IN ('sent','received') AND at BETWEEN ?2 AND ?3
                ORDER BY seq ASC LIMIT 5001",
            )?;
            let list = q
                .query_map(
                    params![chat, lo.saturating_sub(2), hi.saturating_add(71)],
                    |r| {
                        Ok(LiveRec {
                            seq: r.get(0)?,
                            at: r.get(1)?,
                            kind: r.get(2)?,
                            sender: r.get(3)?,
                            body: normalize(&r.get::<_, String>(4)?),
                        })
                    },
                )?
                .collect::<Sql<Vec<_>>>()?;
            if list.len() > 5000 {
                start = end;
                continue;
            }
            (list, native_seqs)
        };

        for len in (2..=slice.len()).rev() {
            for i in 0..=slice.len() - len {
                let j = i + len;
                let has_review = (i..j)
                    .any(|k| slice[k].at == 0 && states[k].0.is_empty() && states[k].1 == "review");
                if !has_review {
                    continue;
                }
                let sub_bodies = &bodies[i..j];
                let distinct: HashSet<&str> = sub_bodies.iter().map(String::as_str).collect();
                if distinct.len() < 2
                    || distinct.iter().map(|s| s.chars().count()).sum::<usize>() < 6
                {
                    continue;
                }
                // Sub-sequence must be unique within this contiguous desktop slice itself.
                if (0..=slice.len() - len)
                    .filter(|&p| &bodies[p..p + len] == sub_bodies)
                    .count()
                    != 1
                {
                    continue;
                }
                let sub_lo = before_anchor
                    .into_iter()
                    .chain(slice[..i].iter().rev().find(|r| r.at > 0).map(|r| r.at))
                    .max();
                let sub_hi = slice[j..]
                    .iter()
                    .find(|r| r.at > 0)
                    .map(|r| r.at)
                    .or(after_anchor);
                if recs.len() < len {
                    continue;
                }
                let mut hits = Vec::new();
                for pos in 0..=recs.len() - len {
                    let cand = &recs[pos..pos + len];
                    if !has_desktop_anchor && cand.iter().any(|r| !native_matched.contains(&r.seq))
                    {
                        continue;
                    }
                    if let Some(lo) = sub_lo {
                        if cand[0].at < lo {
                            continue;
                        }
                    }
                    if let Some(hi) = sub_hi {
                        if cand[len - 1].at > hi.saturating_add(71) {
                            continue;
                        }
                    }
                    let ok = (0..len).all(|k| {
                        let rec = &cand[k];
                        let item = &slice[i + k];
                        let (known, status, existing_match) = &states[i + k];
                        if rec.body != sub_bodies[k] || !author_ok(known, &rec.kind, &rec.sender) {
                            return false;
                        }
                        if item.at > 0 {
                            let (lo, hi) = time_window(item.at, 60);
                            if !(lo..=hi).contains(&rec.at) {
                                return false;
                            }
                        }
                        match existing_match {
                            Some(seq) => *seq == rec.seq,
                            None => status != "review" || !claimed.contains(&rec.seq),
                        }
                    });
                    if ok {
                        hits.push(pos);
                        if hits.len() > 1 {
                            break;
                        }
                    }
                }
                let [pos] = hits.as_slice() else {
                    continue;
                };
                for k in 0..len {
                    let item = &slice[i + k];
                    let rec = &recs[pos + k];
                    if item.at != 0 || !states[i + k].0.is_empty() || states[i + k].1 != "review" {
                        continue;
                    }
                    let changed = db.execute(
                        "UPDATE history_items SET status='matched',match_record_seq=?2,
                          reason='同群连续消息和已知时间锚点均已在实时记录核对，未推断作者'
                        WHERE uid=?1 AND chat=?3 AND status='review' AND sender='' AND NOT EXISTS(
                          SELECT 1 FROM history_items WHERE chat=?3 AND match_record_seq=?2 AND source='desktop')",
                        params![item.uid(chat), rec.seq, chat],
                    )?;
                    if changed == 1 {
                        states[i + k].1 = "matched".into();
                        states[i + k].2 = Some(rec.seq);
                        claimed.insert(rec.seq);
                    }
                }
            }
        }
        start = end;
    }
    Ok(())
}

// A displayed date without a sender is insufficient for single-row
// deduplication. Verify consecutive, distinct message bodies, known authors,
// minutes/anchors and ordering against the same group. No author is inferred.
pub(super) fn ordered(
    db: &Connection,
    chat: &str,
    window: &[Item],
    next_dated: Option<i64>,
) -> Sql<()> {
    if !window
        .iter()
        .any(|r| matches!(r.source, "native" | "desktop") && r.sender.is_empty())
    {
        return Ok(());
    }
    ordered_dated(db, chat, window)?;
    reconcile_undated(db, chat, window, next_dated)
}
