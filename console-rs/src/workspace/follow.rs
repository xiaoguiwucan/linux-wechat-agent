//! A direct nudge may settle as its own batch while the previous question
//! is still waiting for a photo. Carry one verified turn, never a search
//! through older messages or through a different room's history.
use super::*;
use crate::burst::bare_mention;

pub(super) struct Previous {
    frame: Value,
    question: Value,
    seed: String,
    received: Instant,
    epoch: u64,
}

fn question(body: &str) -> bool {
    !body.contains(['@', '＠'])
        && (crate::multichat::asks_about_picture(body)
            || [
                "？",
                "?",
                "怎么",
                "为什么",
                "啥",
                "什么",
                "哪",
                "吗",
                "多少",
                "是谁",
                "咋",
                "能不能",
                "有没有",
                "帮我",
                "几点",
                "多久",
            ]
            .iter()
            .any(|q| body.contains(q)))
}

impl Previous {
    pub fn remember(batch: &jobs::Batch) -> Option<Self> {
        let [turn] = batch.turns.as_slice() else {
            return None;
        };
        let v = &turn.newest;
        let body = text(v, "text");
        let rows = batch.frame["messages"].as_array()?;
        if batch.rule.mode != "auto"
            || batch.rule.strategy != "persona"
            || batch.recheck.is_some()
            || batch.frame["active"] != batch.rule.chat
            || !batch.frame["window_id"].is_u64()
            || v["kind"] != "text"
            || v["own"] == true
            || !v["quoted_target"].is_null()
            || text(v, "sender").is_empty()
            || !question(body)
            || turn.anchor + 1 != rows.len()
            || rows.last()?["text"] != body
            || v["parts"].as_array()?.len() != 1
            // Media attachment sets interleaved_batch to require a native
            // quote even on a single, verified speaker. The one-turn and
            // exact-tail checks above exclude genuinely interleaved jobs.
            || v["standalone_image"]==true || v["share_kind"].is_string()
            || (v["interleaved_batch"] == true && v["image_context"]["single"] != true)
        {
            return None;
        }
        Some(Self {
            frame: batch.frame.clone(),
            question: v.clone(),
            seed: batch.seed.clone(),
            received: batch.received,
            epoch: batch.epoch,
        })
    }

    pub fn connect(&self, batch: &mut jobs::Batch) -> bool {
        let [turn] = batch.turns.as_mut_slice() else {
            return false;
        };
        let rule = &batch.rule;
        let v = &turn.newest;
        let sender = text(v, "sender");
        let mention = text(v, "text");
        let old = &self.question;
        let body = text(old, "text");
        let binding = if rule.self_name.is_empty() {
            text(v, "self_mention")
        } else {
            &rule.self_name
        };
        let Some(rows) = batch.frame["messages"].as_array() else {
            return false;
        };
        let Some(i) = turn.anchor.checked_sub(1) else {
            return false;
        };
        let limit = rule.policy["followup_seconds"]
            .as_u64()
            .unwrap_or(60)
            .min(120);
        if self.epoch != batch.epoch
            || batch.recheck.is_some()
            || limit == 0
            || !batch
                .received
                .checked_duration_since(self.received)
                .is_some_and(|d| d <= Duration::from_secs(limit))
            || turn.anchor + 1 != rows.len()
            || batch.frame["active"] != rule.chat
            || rows[turn.anchor]["text"] != mention
            || rows[i]["text"] != body
            || v["sender"] != old["sender"]
            || v["own"] == true
            || !v["quoted_target"].is_null()
            || !bare_mention(mention, binding)
            || !reliable::direct(rule, v)
            || rows.iter().filter(|r| r["text"] == body).count() != 1
            || batch.frame["verified_authors"]
                .get(i.to_string())
                .is_some_and(|s| s != sender)
            || !appended_to(
                &self.frame,
                &batch.frame,
                self.frame["messages"].as_array().unwrap().len() - 1,
            )
            || crate::scope::ambiguous_for_merge(&rule.chat, sender)
        {
            return false;
        }
        let mut image = old["image_context"].clone();
        if image.is_object() {
            let (key, uid) = if image["verified"] == true && image["sender"] == sender {
                ("index", "uid")
            } else {
                ("recover_index", "recover_uid")
            };
            let Some(idx) = i.checked_sub(1) else {
                return false;
            };
            let Some(original) = image[key].as_u64().map(|n| n as usize) else {
                return false;
            };
            let prior = &self.frame["messages"][original];
            let current = &rows[idx];
            if image["position"] != "before"
                || image["single"] != true
                || original.checked_add(2) != self.frame["messages"].as_array().map(Vec::len)
                || batch.frame["verified_authors"]
                    .get(idx.to_string())
                    .is_some_and(|a| a != sender)
                || current["own"] == true
                || !current["quoted_target"].is_null()
                || !text(current, "sender").is_empty() && current["sender"] != sender
                || (current["kind"] != "image" && current["image_candidate"] != true)
                || !crate::recovery::image_uid(&self.frame, original)
                    .is_some_and(|id| image[uid] == id)
            {
                return false;
            }
            // The row key includes up to three preceding visible lines. An
            // appended @ scrolls those lines out of a detached viewport. Keep
            // the ORIGINAL certified key (never substitute the new digest)
            // only for an exact cropped suffix containing both photo and
            // question. The photo service independently rechecks the claim.
            if !crate::recovery::image_uid(&batch.frame, idx).is_some_and(|id| image[uid] == id)
                && !(key == "index"
                    && original > idx
                    && self.frame["detached_verified"] == true
                    && batch.frame["detached_verified"] == true
                    && (text(prior, "time").is_empty()
                        || text(current, "time").is_empty()
                        || current["time"] == prior["time"])
                    && rows[..=idx]
                        .iter()
                        .filter(|r| r["kind"] == "image" || r["image_candidate"] == true)
                        .count()
                        == 1)
            {
                return false;
            }
            image[key] = json!(idx);
            if key == "recover_index" {
                image["recover_rows"] = json!(rows.len());
            }
        }
        let mut next = v.clone();
        next["nudge_proof"] = json!(reliable::proof(rule, &batch.frame, turn));
        next["prior_request"] = json!(self.seed);
        next["parts"] = json!([body, mention]);
        next["text"] = json!(format!("{body} {mention}"));
        if old["interleaved_batch"] == true {
            next["interleaved_batch"] = json!(true);
        }
        next["image_context"] = image;
        turn.anchor = i;
        turn.transcript = rows[..i].to_vec();
        turn.transcript.push(next.clone());
        turn.newest = next;
        true
    }
}

/// If the last part is only a call for attention, quote the actual question.
/// With quotes disabled the current tail remains the delivery anchor.
pub(super) fn quote_text<'a>(rule: &Rule, newest: &'a Value) -> &'a str {
    let Some(parts) = newest["parts"].as_array() else {
        return text(newest, "text");
    };
    let last = parts
        .last()
        .and_then(Value::as_str)
        .unwrap_or_else(|| text(newest, "text"));
    let name = if rule.self_name.is_empty() {
        text(newest, "self_mention")
    } else {
        &rule.self_name
    };
    if rule.policy["quote_mode"] != "off"
        && bare_mention(last, name)
        && reliable::direct(rule, newest)
    {
        if let Some(q) = parts
            .iter()
            .rev()
            .skip(1)
            .filter_map(Value::as_str)
            .find(|p| !bare_mention(p, name))
        {
            if question(q) {
                return q;
            }
        }
    }
    last
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::burst::Turn;

    fn sequence() -> (jobs::Batch, jobs::Batch) {
        let time = Instant::now();
        let mut rows = vec![
            json!({"text":"旧消息","kind":"text"}),
            json!({"kind":"image","text":"图片","sender":""}),
        ];
        let mut make = |body: &str, ms, id: &str| {
            let mut newest = json!({"kind":"text","text":body,"sender":"甲","parts":[body]});
            let anchor = rows.len();
            rows.push(newest.clone());
            let frame = json!({"active":"演练群","members":5,"window_id":7,"detached_verified":true,"messages":rows});
            if anchor == 2 {
                newest["interleaved_batch"] = json!(true);
                newest["image_context"] = json!({"verified":true,"sender":"甲","single":true,"position":"before","index":1,
                    "uid":crate::recovery::image_uid(&frame,1).unwrap()});
                rows[anchor]["sender"] = json!("");
            }
            jobs::Batch {
                rule: Rule {
                    chat: "演练群".into(),
                    mode: "auto".into(),
                    strategy: "persona".into(),
                    self_name: "小助手".into(),
                    policy: json!({"image_capture":true,"image_analyze":true}),
                    ..Default::default()
                },
                frame,
                turns: vec![Turn {
                    anchor,
                    newest,
                    transcript: rows.clone(),
                }],
                seed: id.into(),
                epoch: 2,
                recheck: None,
                received: time + Duration::from_millis(ms),
            }
        };
        (
            make("这是啥啊", 4853, "question"),
            make("@小助手", 11188, "mention"),
        )
    }

    #[test]
    fn attention_in_a_later_batch_keeps_photo_quote_and_original_proof() {
        let (q, mut m) = sequence();
        let proof = reliable::proof(&m.rule, &m.frame, &m.turns[0]);
        assert!(Previous::remember(&q).unwrap().connect(&mut m));
        let t = &m.turns[0];
        assert_eq!(t.anchor, 2);
        assert_eq!(t.transcript.last(), Some(&t.newest));
        assert_eq!(
            t.newest["image_context"],
            q.turns[0].newest["image_context"]
        );
        assert_eq!(t.newest["nudge_proof"], proof);
        assert_eq!(t.newest["prior_request"], "question");
        assert!(reliable::direct(&m.rule, &t.newest));
        assert_eq!(quote_text(&m.rule, &t.newest), "这是啥啊");
        assert!(crate::multichat::photo_question(&m.rule, &t.newest));
        assert!(Previous::remember(&m).is_none());
    }
    #[test]
    fn nudge_scrolls_out_preceding_lines_but_keeps_the_exact_original_claim() {
        for conflict in ["", "window", "uid", "sender", "another", "weak", "author"] {
            let (mut q, mut m) = sequence();
            let original = q.turns[0].newest["image_context"]["uid"].clone();
            m.frame["messages"].as_array_mut().unwrap().remove(0);
            m.turns[0].anchor -= 1;
            assert_ne!(crate::recovery::image_uid(&m.frame, 0).unwrap(), original);
            match conflict {
                "window" => m.frame["window_id"] = json!(90),
                "uid" => q.turns[0].newest["image_context"]["uid"] = json!("other"),
                "sender" => m.frame["messages"][0]["sender"] = json!("乙"),
                "another" => m.frame["messages"][1]["kind"] = json!("image"),
                "weak" => q.turns[0].newest["image_context"]["verified"] = json!(false),
                "author" => m.frame["verified_authors"] = json!({"0":"乙"}),
                _ => {}
            }
            assert_eq!(
                Previous::remember(&q).unwrap().connect(&mut m),
                conflict.is_empty(),
                "{conflict}"
            );
            if conflict.is_empty() {
                assert_eq!(m.turns[0].newest["image_context"]["uid"], original);
                assert_eq!(m.turns[0].newest["image_context"]["index"], 0);
                assert_eq!(quote_text(&m.rule, &m.turns[0].newest), "这是啥啊");
            }
        }
    }
    #[test]
    fn attention_does_not_borrow_an_answer_across_evidence_boundaries() {
        for n in 0..12 {
            let (mut q, mut m) = sequence();
            match n {
                0 => m.epoch += 1,
                1 => m.frame["members"] = json!(6),
                2 => m.frame["window_id"] = json!(12),
                3 => m.turns[0].newest["sender"] = json!("乙"),
                4 => m.turns[0].newest["text"] = json!("@另一个人"),
                5 => m.frame["messages"][1]["text"] = json!("他人发言"),
                6 => m.received += Duration::from_secs(121),
                7 => m.frame["verified_authors"] = json!({"2":"乙"}),
                8 => m.turns[0].newest["quoted_target"] = json!("乙"),
                9 => q.turns[0].newest["image_context"]["uid"] = json!("other"),
                10 => m.frame["messages"][2]["text"] = json!("机器人已经答过"),
                _ => m.frame["messages"][0]["text"] = json!("这是啥啊"),
            }
            assert!(!Previous::remember(&q).unwrap().connect(&mut m), "{n}");
        }
    }

    #[test]
    fn a_plain_question_can_also_be_nudged_but_a_greeting_cannot() {
        let (mut q, mut m) = sequence();
        for (body, expected) in [
            ("现在几点了", true),
            ("行", false),
            ("@其他人 有空吗", false),
        ] {
            q.turns[0].newest["interleaved_batch"] = json!(false);
            q.turns[0].newest["image_context"] = Value::Null;
            q.turns[0].newest["text"] = json!(body);
            q.frame["messages"][2]["text"] = json!(body);
            m.frame["messages"][2]["text"] = json!(body);
            assert_eq!(
                Previous::remember(&q).is_some_and(|old| old.connect(&mut m)),
                expected
            );
        }
    }
}
