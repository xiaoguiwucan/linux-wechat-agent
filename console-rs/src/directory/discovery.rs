//! Ingest trusted directory entries and schedule bounded rechecks of the
//! actual member grid. A title, or even an unchanged count, is not evidence
//! that a previous list of people is still current.
use super::*;

fn interval(value: Option<&str>) -> u64 {
    value
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(1800)
        .clamp(60, 86_400)
}

pub(crate) fn refresh_secs() -> u64 {
    interval(
        std::env::var("WORKSPACE_ROSTER_REFRESH_SECS")
            .ok()
            .as_deref(),
    )
}

impl Snapshot {
    pub(super) fn fresh_for(&self, count: usize, now: i64, interval: u64) -> Option<Duration> {
        if !self.complete
            || self.invalidated
            || self.members.len() != count
            || self.member_count != count
        {
            return None;
        }
        let at = DateTime::parse_from_rfc3339(&self.captured_at)
            .ok()?
            .timestamp();
        // A clock correction must never postpone an update indefinitely.
        let age = u64::try_from(now - at).ok()?;
        (age < interval).then(|| Duration::from_secs(interval - age))
    }
}

impl Index {
    fn unambiguous(&self, name: &str) -> bool {
        !self.private.contains(name) && self.groups.get(name).is_none_or(|ids| ids.len() <= 1)
    }
}

type Room = (String, Option<usize>, Vec<String>);

/// The caller must already have verified that each entry is a group.
/// Accept member names only from a complete list with an independent count.
/// In particular, an enumeration of titles cannot renew an old roster.
pub(crate) async fn ingest(rooms: Vec<Room>) -> R<usize> {
    tokio::task::spawn_blocking(move || ingest_at(&crate::runtime(), &workspace(), rooms))
        .await
        .map_err(|_| "群目录登记中断")?
}

fn ingest_at(root: &Path, dir: &Path, rooms: Vec<Room>) -> R<usize> {
    if rooms.is_empty() {
        return Ok(0);
    }
    let index = index(root)?;
    let mut unique = BTreeMap::new();
    for (name, count, members) in rooms {
        if valid(&name) && index.unambiguous(&name) {
            unique
                .entry(name)
                .and_modify(|row| *row = None)
                .or_insert(Some((count, members)));
        }
    }
    let _guard = ROSTER_LOCK.lock().map_err(|_| "名单保存中断")?;
    let path = dir.join("rosters.json");
    let mut all = read_snapshots(&path)?;
    let now = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
    let mut accepted = 0;
    let mut changed = false;
    let mut completed = Vec::new();
    for (name, entry) in unique {
        let Some((count, members)) = entry else {
            continue;
        };
        if let Some(n) = count {
            if !(1..=LIMIT).contains(&n) {
                continue;
            }
            if members.len() == n && members.iter().all(|m| valid(m)) {
                all.replace(&name, members, n, &now);
                completed.push(name);
                changed = true;
            } else {
                changed |= all.note_count(&name, n);
            }
        } else if !all.known.contains_key(&name) && !all.groups.iter().any(|s| s.chat == name) {
            changed |= all.uncounted.insert(name);
        }
        accepted += 1;
    }
    if changed {
        persist(&path, &all)?;
        automatic::clear_completed(&completed);
    }
    Ok(accepted)
}

/// Titles from the archive alone may be groups the user has already left.
/// Expose only trusted directory entries and previously verified rooms to
/// the background navigator. Sort missing lists before the oldest stale one.
pub(crate) async fn due_rooms() -> R<Vec<String>> {
    tokio::task::spawn_blocking(|| {
        due_at(
            &crate::runtime(),
            &workspace(),
            Utc::now().timestamp(),
            refresh_secs(),
        )
    })
    .await
    .map_err(|_| "群成员复查队列读取中断")?
}

fn due_at(root: &Path, dir: &Path, now: i64, interval: u64) -> R<Vec<String>> {
    let all = read_snapshots(&dir.join("rosters.json"))?;
    let index = index(root)?;
    let mut rooms = BTreeMap::new();
    for name in &all.uncounted {
        rooms.insert(name, (0, None));
    }
    for (name, &n) in &all.known {
        rooms.insert(name, (n, None));
    }
    for row in &all.groups {
        rooms.entry(&row.chat).or_insert((row.member_count, None)).1 = Some(row);
    }
    let mut due = Vec::new();
    for (name, (count, row)) in rooms {
        if !index.unambiguous(name)
            || crate::discovery::ambiguous(name)
            || !automatic::due(name, count)
        {
            continue;
        }
        if let Some(row) = row {
            if row.fresh_for(count, now, interval).is_some() {
                continue;
            }
        }
        let at = row.and_then(|s| DateTime::parse_from_rfc3339(&s.captured_at).ok());
        let stale = row.is_some_and(|s| s.complete && !s.invalidated && s.member_count == count);
        due.push((stale, at, name.to_owned()));
    }
    due.sort_unstable();
    Ok(due.into_iter().map(|(_, _, chat)| chat).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;
    use tempfile::tempdir;

    #[test]
    fn duration_is_bounded_and_members_are_independent_of_the_count() {
        assert_eq!(interval(None), 1800);
        assert_eq!(interval(Some("broken")), 1800);
        assert_eq!(interval(Some("30")), 60);
        assert_eq!(interval(Some(" 180 ")), 180);
        assert_eq!(interval(Some("90000")), 86400);
        let dir = tempdir().unwrap();
        let root = dir.path();
        let chat = "徒步群";
        let now = save_at(root, root, chat, vec!["甲".into(), "乙".into()], 2).unwrap();
        let at = DateTime::parse_from_rfc3339(text(&now, "captured_at"))
            .unwrap()
            .timestamp();
        assert!(due_at(root, root, at + 59, 60).unwrap().is_empty());
        assert_eq!(due_at(root, root, at + 60, 60).unwrap(), [chat]);
        assert_eq!(due_at(root, root, at - 1, 60).unwrap(), [chat]);
        // A same-count listing must not mark the original roster as fresh.
        let path = root.join("rosters.json");
        let earlier = fs::read(&path).unwrap();
        ingest_at(root, root, vec![(chat.into(), Some(2), vec![])]).unwrap();
        ingest_at(root, root, vec![(chat.into(), None, vec!["未知".into()])]).unwrap();
        assert_eq!(fs::read(&path).unwrap(), earlier);
        ingest_at(
            root,
            root,
            vec![(chat.into(), Some(2), vec!["乙".into(), "丙".into()])],
        )
        .unwrap();
        let detail = directory(root, root, &[], &Value::Null, Some(&hash("title:徒步群"))).unwrap();
        assert_eq!(detail["group"]["complete"], true);
        assert_eq!(detail["members"][0]["name"], "乙");
        assert_eq!(detail["members"][1]["name"], "丙");
    }

    #[test]
    fn a_count_change_then_reversal_keeps_the_last_snapshot_but_forces_a_new_read() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        let chat = "阅读群";
        save_at(root, root, chat, vec!["夏".into(), "秋".into()], 2).unwrap();
        for n in [1, 2] {
            ingest_at(root, root, vec![(chat.into(), Some(n), vec![])]).unwrap();
        }
        let id = hash("title:阅读群");
        let previous = directory(root, root, &[], &Value::Null, Some(&id)).unwrap();
        assert_eq!(previous["group"]["complete"], false);
        assert_eq!(previous["members"][1]["name"], "秋");
        assert_eq!(
            due_at(root, root, Utc::now().timestamp(), 1800).unwrap(),
            [chat]
        );
        save_at(root, root, chat, vec!["夏".into(), "冬".into()], 2).unwrap();
        let next = directory(root, root, &[], &Value::Null, Some(&id)).unwrap();
        assert_eq!(next["group"]["complete"], true);
        assert_eq!(next["members"][1]["name"], "冬");
        assert!(due_at(root, root, Utc::now().timestamp(), 1800)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn incremental_listing_skips_ambiguous_names_and_preserves_good_data() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        fs::create_dir_all(root.join("memory")).unwrap();
        Connection::open(root.join(DB))
            .unwrap()
            .execute_batch(
                "
            CREATE TABLE chats (username TEXT PRIMARY KEY, display_name TEXT, is_group INTEGER);
            INSERT INTO chats VALUES ('a@chatroom','撞名',1),('b@chatroom','撞名',1),
                ('c@chatroom','归档群',1),('x','个人',0);
        ",
            )
            .unwrap();
        let rooms = vec![
            ("跑步".into(), None, vec![]),
            ("羽毛球".into(), Some(2), vec!["风".into(), "风".into()]),
            ("排球".into(), Some(4), vec!["少了成员".into()]),
            ("重名".into(), None, vec![]),
            ("重名".into(), Some(3), vec![]),
            ("撞名".into(), Some(2), vec!["罗".into(), "丹".into()]),
            ("个人".into(), None, vec![]),
            ("".into(), None, vec![]),
            ("无效人数".into(), Some(0), vec![]),
        ];
        assert_eq!(ingest_at(root, root, rooms).unwrap(), 3);
        let all = read_snapshots(&root.join("rosters.json")).unwrap();
        assert_eq!(all.known.len(), 2);
        assert_eq!(all.uncounted.len(), 1);
        assert_eq!(all.groups.len(), 1);
        assert_eq!(all.groups[0].members.len(), 2);
        let active = directory(root, root, &[], &Value::Null, Some(&hash("title:跑步"))).unwrap();
        assert!(active["group"]["member_count"].is_null());
        assert_eq!(active["group"]["configured"], false);
        assert_eq!(active["group"]["mode"], "off");
        let at = DateTime::parse_from_rfc3339(&all.groups[0].captured_at)
            .unwrap()
            .timestamp();
        assert_eq!(due_at(root, root, at, 60).unwrap(), ["排球", "跑步"]);
        assert_eq!(
            due_at(root, root, at + 60, 60).unwrap(),
            ["排球", "跑步", "羽毛球"]
        );
        ingest_at(
            root,
            root,
            vec![
                ("跑步".into(), Some(2), vec!["陈".into(), "严".into()]),
                ("羽毛球".into(), Some(4), vec!["陌生人".into()]),
            ],
        )
        .unwrap();
        let changed =
            directory(root, root, &[], &Value::Null, Some(&hash("title:羽毛球"))).unwrap();
        assert_eq!(changed["group"]["member_count"], 4);
        assert_eq!(changed["group"]["complete"], false);
        assert_eq!(changed["members"][0]["name"], "风");
        assert_eq!(changed["members"][1]["name"], "风");
        assert!(read_snapshots(&root.join("rosters.json"))
            .unwrap()
            .uncounted
            .is_empty());
    }
}
