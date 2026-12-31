//! Immutable inputs. History progress is kept outside the source database.
//! Archive title collisions, private sessions and changed bindings fail closed.
use super::*;
use std::{fs::File, io::Read};

pub(super) struct Page {
    pub binding: String,
    pub through: i64,
    pub anchor: String,
    pub processed: i64,
    pub total: i64,
    pub more: bool,
    pub swept: i64,
    pub items: Vec<Item>,
}
fn title_id(db: &Connection, title: &str, expected: &str) -> R<Option<String>> {
    let row: Option<(String, i64, i64)> = db
        .query_row(
            "SELECT coalesce(min(username),''),coalesce(min(is_group),0),count(*) FROM chats
         WHERE trim(display_name)=?1",
            [title],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .map_err(|_| "无法核对历史库群名")?;
    match row {
        None | Some((_, _, 0)) => {
            let blocked = if expected.is_empty() {
                archive::revoked_titles(db)?.contains(title)
            } else {
                !archive::identity_ok(db, title, expected)
            };
            if blocked {
                Err("原群身份已变化或存在重名会话，暂停合并，保留原绑定".into())
            } else {
                Ok(None)
            }
        }
        Some((id, 1, 1)) if id.ends_with("@chatroom") && label(&id, 256) => {
            if (!expected.is_empty() && id != expected) || !archive::identity_ok(db, title, &id) {
                Err("原群身份已变化，暂停合并，保留原绑定".into())
            } else {
                Ok(Some(id))
            }
        }
        _ => Err("发现重名会话或私聊，停止同步".into()),
    }
}
fn state_file(root: &Path) -> Value {
    let p = root.join("memory/sync_status.json");
    if p.is_symlink() || !p.is_file() {
        return Value::Null;
    }
    File::open(p)
        .ok()
        .and_then(|f| serde_json::from_reader(f.take(1_048_576)).ok())
        .unwrap_or(Value::Null)
}

pub(super) fn status(root: &Path, chat: &str, expected: &str) -> Value {
    let status = state_file(root);
    let updated = text(&status, "finished_at")
        .parse::<chrono::DateTime<chrono::FixedOffset>>()
        .map(|d| d.timestamp())
        .unwrap_or(0);
    let opened = archive::open(root, DB);
    let current = match &opened {
        Ok(Some(db)) if !chat.is_empty() => title_id(db, chat, expected).and_then(|room| {
            room.map(|id| {
                db.query_row(
                    "SELECT count(*) FROM messages WHERE chat_username=?1",
                    [id],
                    |r| r.get::<_, i64>(0),
                )
                .map_err(|_| "无法统计历史库".to_owned())
            })
            .transpose()
        }),
        Ok(_) => Ok(None),
        Err(e) => Err(e.clone()),
    };
    let n = current.as_ref().ok().copied().flatten();
    let threshold =
        (status["interval_seconds"].as_f64().unwrap_or(5.) * 3.).clamp(300., 86_400.) as i64;
    let (state, detail) = if let Err(e) = &current {
        ("error", e.as_str())
    } else {
        match text(&status, "state") {
            "disabled" => ("disabled", "尚未启用读取历史库的群"),
            "waiting_for_account" => ("waiting_for_account", "历史库服务等待配置账号及授权数据源"),
            "waiting_for_access" => (
                "waiting_for_access",
                "已检测到本地消息库，等待授权的可读副本或已配置的数据源",
            ),
            "ambiguous_account" => ("ambiguous_account", "检测到多个账号，需先指定历史来源"),
            "snapshot_changed" => ("snapshot_changed", "源数据库仍在写入，稍后重试一致性复制"),
            "missing_source" => ("missing_source", "未找到指定历史来源，保留已有数据"),
            _ if status["ok"] == false => ("error", "历史库最近同步失败，保留上次可读记录"),
            _ if updated != 0 && now().saturating_sub(updated) > threshold => {
                ("stale", "历史库服务近期没有更新")
            }
            "identity_pending" if n.is_some() => ("ready", "本群有可读取的历史库"),
            "identity_pending" => (
                "identity_pending",
                "历史库服务检测到群身份未核实或重名，请核对群名",
            ),
            _ if n.is_some() => ("ready", "本群有可读取的历史库"),
            _ => (
                "waiting",
                "尚无本群的可读历史库，可使用桌面补收或导入群记录",
            ),
        }
    };
    json!({"state":state,"detail":detail,"archive_ready":n.is_some(),"archive_count":n.unwrap_or_default(),"updated_at":updated})
}

fn marker(db: &Connection, room: &str, id: i64) -> Sql<Option<String>> {
    db.query_row(
        "SELECT message_uid,create_time FROM messages WHERE chat_username=?1 AND rowid=?2",
        params![room, id],
        |r| {
            Ok(hash(&format!(
                "{}:{}",
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?
            )))
        },
    )
    .optional()
}
fn names_at(root: &Path, db: &Connection, id: &str) -> HashMap<String, String> {
    let mut names: HashMap<String, String> = crate::lab::read_members_at(root, id, 5000)
        .unwrap_or_default()
        .iter()
        .filter_map(|m| {
            let pick = |k: &str| {
                m.get(k)
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_string()
            };
            let user = pick("member_username");
            let name = ["group_nickname", "nickname", "display_name", "remark"]
                .iter()
                .map(|k| pick(k))
                .find(|s| label(s, 128) && *s != user)?;
            label(&user, 192).then_some((user, name))
        })
        .collect();
    // Optional display names produced by the local, read-only snapshot importer.
    if let Ok(mut q) = db.prepare(
        "SELECT member_username,display_name FROM history_names WHERE chat_username=?1 LIMIT 5000",
    ) {
        if let Ok(m) = q.query_map([id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        }) {
            for (uid, display) in m.flatten() {
                if label(&uid, 192) && label(&display, 128) && uid != display {
                    names.entry(uid).or_insert(display);
                }
            }
        }
    }
    let mut counts = HashMap::new();
    for n in names.values() {
        *counts.entry(n.to_lowercase()).or_insert(0) += 1
    }
    names.retain(|_, n| counts[&n.to_lowercase()] == 1);
    names
}
fn has_column(db: &Connection, table: &str, col: &str) -> bool {
    db.prepare(&format!("PRAGMA table_info({table})"))
        .and_then(|mut st| {
            st.query_map([], |r| r.get::<_, String>(1))?
                .collect::<rusqlite::Result<Vec<_>>>()
        })
        .is_ok_and(|cols| cols.iter().any(|c| c == col))
}

fn is_bare_placeholder(text: &str) -> bool {
    matches!(
        text.trim(),
        "" | "[文件或链接]"
            | "[链接/文件]"
            | "[消息]"
            | "[其他]"
            | "[其他类型消息]"
            | "[link_or_file]"
            | "[link]"
            | "[file]"
            | "[app]"
    )
}

fn classify(tag: &str, raw: &str, source_xml: &str) -> (&'static str, String, String) {
    let raw_trimmed = raw.trim();
    let xml_like = raw_trimmed.contains("<appmsg")
        || raw_trimmed.contains("<refermsg")
        || source_xml.contains("<appmsg")
        || source_xml.contains("<refermsg");
    if matches!(tag, "link_or_file" | "link" | "file" | "app") || (tag == "text" && xml_like) {
        let parse_kind = if xml_like { "link_or_file" } else { tag };
        let (parsed_sender, parsed_text) =
            crate::indexer::parse_message(raw_trimmed, parse_kind, source_xml);
        let parsed_text = parsed_text.trim().to_string();
        if !is_bare_placeholder(&parsed_text) {
            return ("text", parsed_sender, parsed_text);
        }
        return if tag == "text" && !raw_trimmed.is_empty() && !xml_like {
            ("text", String::new(), raw_trimmed.to_string())
        } else {
            ("link_or_file", parsed_sender, "[文件或链接]".into())
        };
    }
    match tag {
        "text" => ("text", String::new(), raw_trimmed.to_string()),
        "image" => ("image", String::new(), "[图片]".into()),
        "sticker" | "emoji" => ("sticker", String::new(), "[表情]".into()),
        "video" => ("video", String::new(), "[视频]".into()),
        "voice" | "audio" => ("voice", String::new(), "[语音]".into()),
        _ => ("unknown", String::new(), "[其他类型消息]".into()),
    }
}

pub(super) fn page(root: &Path, j: &Job) -> R<Option<Page>> {
    let Some(mut db) = archive::open(root, DB)? else {
        return Ok(None);
    };
    let db = db.transaction().map_err(|_| "打开历史库快照失败")?;
    let Some(id) = title_id(&db, &j.chat, &j.binding)? else {
        return Ok(None);
    };
    let source_col = if has_column(&db, "messages", "source") {
        "substr(coalesce(source,''),1,131072)"
    } else {
        "''"
    };
    let read = || -> Sql<Page> {
        let cutoff = j.cutoff();
        let high = j.start + 60;
        // rowid is a cursor, never the message identity. Reset on a replaced
        // database, a changed boundary, or a periodic verification pass.
        let reset = j.cursor <= 0
            || j.sweep_at == 0
            || j.start - j.sweep_at >= 6 * 3600
            || marker(&db, &id, j.cursor)?.as_deref() != Some(j.anchor.as_str());
        let after = if reset { 0 } else { j.cursor };
        let sql = format!(
            "SELECT rowid,message_uid,create_time,type_label,
            substr(coalesce(nullif(message_content,''),compress_content,''),1,131072),
            cast(coalesce(server_id,0) as text),
            {source_col}
            FROM messages WHERE chat_username=?1 AND rowid>?2 AND create_time BETWEEN ?3 AND ?4
            ORDER BY rowid LIMIT ?5"
        );
        let mut q = db.prepare(&sql)?;
        let mut rows = q.query(params![id, after, cutoff, high, j.cfg.batch_size + 1])?;
        let mut items = vec![];
        let mut through = after;
        let mut more = false;
        let mut names = None;
        let login = std::env::var("WECHAT_ACCOUNT_USERNAME").unwrap_or_default();
        while let Some(row) = rows.next()? {
            if items.len() >= j.cfg.batch_size as usize {
                more = true;
                break;
            }
            through = row.get(0)?;
            let foreign: String = row.get(1)?;
            let server: String = row.get(5)?;
            let at: i64 = row.get(2)?;
            let raw: String = row.get(4)?;
            let source_xml: String = row.get(6)?;
            let tag = row.get::<_, Option<String>>(3)?.unwrap_or_default();
            let (split_member, message) = crate::lab::split_group_sender(&raw);
            let (kind, parsed_member, mut body) = classify(&tag, &raw, &source_xml);
            let member = if !parsed_member.is_empty() {
                parsed_member.as_str()
            } else {
                split_member
            };
            // Keep split_group_sender's stripped message body for ordinary plain text.
            if tag == "text"
                && kind == "text"
                && !raw.contains("<appmsg")
                && !raw.contains("<refermsg")
            {
                body = message.trim().to_string();
            }
            let map = names.get_or_insert_with(|| names_at(root, &db, &id));
            let sender = if !login.is_empty() && member == login {
                "我".to_string()
            } else {
                map.get(member).cloned().unwrap_or_default()
            };
            let clipped = body.chars().count() > 8192;
            if clipped {
                body = body.chars().take(8192).collect();
            }
            let mut reason = "".to_owned();
            if body.is_empty() || body.contains('\0') {
                body = "[无法读取正文]".into();
                reason = "原始行缺少可读取的正文".into()
            } else if sender.is_empty() {
                reason = "历史库发言人尚未唯一映射到成员".into()
            } else if kind == "unknown" || clipped {
                reason = "历史消息类型或长度需要核对".into()
            }
            let key = if server.parse::<u64>().is_ok_and(|s| s > 0) {
                format!("server:{server}")
            } else {
                format!("local:{foreign}")
            };
            items.push(Item {
                key: hash(&format!("{id}:{key}")),
                source: "archive",
                at,
                sender,
                kind: kind.into(),
                body,
                precision: 1,
                verified: reason.is_empty(),
                reason,
            });
        }
        let (processed, total) = db.query_row(
            "SELECT count(*) FILTER(WHERE rowid<=?2),count(*) FROM messages
            WHERE chat_username=?1 AND create_time BETWEEN ?3 AND ?4",
            params![id, through, cutoff, high],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        Ok(Page {
            anchor: marker(&db, &id, through)?.unwrap_or_default(),
            through,
            processed,
            total,
            more,
            swept: if reset { j.start } else { j.sweep_at },
            binding: id.clone(),
            items,
        })
    };
    read()
        .map(Some)
        .map_err(|_| "历史库读取未完成，未推进游标".to_owned())
}

pub(super) fn recovery(db: &Connection, j: &Job) -> Sql<(Vec<Item>, i64, bool)> {
    let mut stmt = db.prepare(
        "SELECT seq,uid,at,sender,body,kind,status,evidence,mention
        FROM recovery_items WHERE chat=?1 AND seq>?2 AND source='pelorus' AND
        (at>=?3 OR (at=0 AND created_at>=?3)) ORDER BY seq LIMIT ?4",
    )?;
    let mut seq = j.recovery_seq;
    let mut rows = stmt.query(params![j.chat, seq, j.cutoff(), j.cfg.batch_size + 1])?;
    let mut items = vec![];
    let mut more = false;
    while let Some(r) = rows.next()? {
        if items.len() >= j.cfg.batch_size as usize {
            more = true;
            break;
        }
        seq = r.get(0)?;
        let at: i64 = r.get(2)?;
        let sender: String = r.get(3)?;
        let kind: String = r.get(5)?;
        let status: String = r.get(6)?;
        let evidence: String = r.get(7)?;
        let mention: i64 = r.get(8)?;
        let verified = kind == "text"
            && status == "recovered"
            && evidence == "preview_tail"
            && mention == 0
            && at > 0
            && !sender.trim().is_empty();
        let reason = if kind == "image" {
            "断线补收图片需在照片库或补收明细核对"
        } else if mention != 0 {
            "历史 @ 或引用消息仅待核对，不触发回复"
        } else if verified {
            "已核对断线补收文字证据"
        } else {
            "断线补收缺少完整的时间或作者证据"
        };
        items.push(Item {
            key: r.get(1)?,
            source: "recovery",
            at,
            sender,
            body: r.get(4)?,
            kind,
            precision: 60,
            verified,
            reason: reason.into(),
        });
    }
    Ok((items, seq, more))
}
pub(super) async fn desktop(s: &App, j: &Job) -> R<Vec<Item>> {
    let rows = tokio::time::timeout(
        Duration::from_secs(5),
        s.desktop.history_snapshot(&j.chat, &j.own, j.start),
    )
    .await
    .map_err(|_| "读取群窗口超时")??;
    Ok(rows
        .into_iter()
        .filter(|r| r.at == 0 || (r.at >= j.cutoff() && r.at <= j.start + 60))
        .map(|r| Item {
            key: r.uid,
            source: "desktop",
            at: r.at,
            sender: r.sender,
            body: r.body,
            kind: r.kind,
            verified: r.verified,
            precision: 60,
            reason: r.reason,
        })
        .collect())
}
