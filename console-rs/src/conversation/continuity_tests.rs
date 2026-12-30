use super::*;

fn config() -> Value {
    json!({"semantic":true,"semantic_low":20,"threshold":38,"continuity_seconds":120,
        "followup_seconds":175,"image_capture":true,"image_analyze":true,"image_casual":true,
        "sender_allowed":true,"sender_ambiguous":false,"session_seconds":180,"session_enabled":true})
}

fn photo() -> Value {
    json!({"chat":"演练","sender":"梧桐","text":"看看这是啥","self_mention":"山谷",
      "image_request":true,"image_context":{"uid":format!("rc_{}","c".repeat(64)),"sender":"梧桐","position":"after"},
      "recent":[
       {"text":"@山谷 在忙啥？","sender":"梧桐","decision":"reply","delivery":"confirmed","lane":"direct","addressee":"assistant",
        "id":11,"is_self_message":false,"age_seconds":18},
       {"text":"刚闲下来。","sender":"","age_seconds":10,"reply_to":11,"lane":"direct","is_self_message":true}]})
}

#[test]
fn paired_picture_just_after_an_answer_is_a_passive_request_even_at_zero_points() {
    let mut cfg = config();
    cfg["threshold"] = json!(100);
    cfg["semantic"] = json!(false);
    let d = local(&cfg, &photo());
    assert_eq!(d["score"], 0);
    assert_eq!(d["decision"], "reply", "{d}");
    assert_eq!(d["lane"], "passive");
    assert_eq!(d["image_request"], true);
    assert_eq!(d["followup"], true);
    assert_eq!(d["session_state"], "engaged");
    assert_eq!(d["self_mention"], false);
    assert_eq!(d["semantic_candidate"], false);
}

#[test]
fn isolated_inspection_request_requires_a_real_single_pair_and_stays_active() {
    let mut c = config();
    c["threshold"] = json!(100);
    let mut row = photo();
    row["recent"] = json!([]);
    row["atmosphere_speakers"] = json!(1);
    row["parallel_count"] = json!(0);
    row["image_context"]["single"] = json!(true);
    row["image_context"]["verified"] = json!(true);
    row["image_context"]["index"] = json!(1);
    for (position, body) in [
        ("before", "看这是啥"),
        ("before", "帮我看看这张图"),
        ("after", "看看这是什么？"),
    ] {
        row["text"] = json!(body);
        row["image_context"]["position"] = json!(position);
        let d = local(&c, &row);
        assert_eq!(d["source"], "image", "{d}");
        assert_eq!(d["decision"], "reply");
        assert_eq!(d["lane"], "active");
        assert_eq!(d["self_mention"], false);
        assert_eq!(d["semantic_candidate"], false);
        assert_eq!(d["followup"], false);
    }
    for (k, v) in [
        ("sender", json!("其他人")),
        ("uid", json!("bad")),
        ("verified", json!(false)),
        ("blocked", json!(true)),
        ("single", json!(false)),
        ("position", json!("old")),
        ("index", Value::Null),
    ] {
        let mut changed = row.clone();
        changed["image_context"][k] = v;
        assert_ne!(local(&c, &changed)["source"], "image", "{k}");
    }
    for (k, v) in [
        ("quoted_target", json!("其他人")),
        ("multiple_turns", json!(true)),
        ("atmosphere_speakers", json!(2)),
        ("parallel_count", json!(1)),
        ("interleaved", json!(true)),
        ("text", json!("大家看看这是啥")),
        ("text", json!("他说看看这是啥")),
        ("text", json!("@其他人 看看这是啥")),
        ("text", json!("看看这个周末做什么")),
    ] {
        let mut changed = row.clone();
        changed[k] = v;
        assert_ne!(local(&c, &changed)["source"], "image", "{k}");
    }
    row["text"] = json!("@山谷 看这是啥");
    row["image_context"]["blocked"] = json!(true);
    assert_eq!(local(&c, &row)["lane"], "direct");
}

fn next(body: &str) -> Value {
    let mut input = photo();
    input["image_request"] = json!(false);
    input["image_context"] = Value::Null;
    input["text"] = json!(body);
    input
}

#[test]
fn fresh_pair_requires_a_confirmed_exchange_and_current_owner() {
    let c = config();
    for (path, value) in [
        ("/sender", json!("另一位")),
        ("/recent/0/sender", json!("另一位")),
        ("/recent/0/delivery", json!("uncertain")),
        ("/recent/1/reply_to", json!(20)),
        ("/image_request", json!(false)),
        ("/image_context/sender", json!("另一位")),
        ("/image_context/uid", json!("")),
        ("/text", json!("大家看看这是啥")),
        ("/text", json!("@小林 看看这是啥")),
        ("/text", json!("有人知道这是啥")),
        ("/text", json!("不用回复")),
        ("/text", json!("他说看看这是啥")),
    ] {
        let mut input = photo();
        *input.pointer_mut(path).unwrap() = value;
        let d = local(&c, &input);
        assert_ne!(d["lane"], "passive", "{path} {d}");
        assert_ne!(d["self_mention"], true);
    }
    let mut bad = photo();
    bad["image_context"]["blocked"] = json!(true);
    assert_eq!(local(&c, &bad)["decision"], "silent");
    bad["text"] = json!("@山谷 再看看");
    let direct = local(&c, &bad);
    assert_eq!(direct["lane"], "direct");
    assert_eq!(direct["decision"], "reply");
    assert_eq!(direct["image_request"], false);
}

#[test]
fn each_room_can_shorten_but_not_extend_their_existing_exchange_deadline() {
    let mut input = photo();
    input["recent"][0]["age_seconds"] = json!(175);
    input["recent"][1]["age_seconds"] = json!(120);
    assert_eq!(local(&config(), &input)["lane"], "passive");
    for (k, v) in [
        ("continuity_seconds", json!(119)),
        ("followup_seconds", json!(119)),
        ("session_seconds", json!(119)),
        ("continuity_guard", json!(false)),
        ("session_enabled", json!(false)),
        ("cross_topic", json!(false)),
        ("image_capture", json!(false)),
        ("image_analyze", json!(false)),
        ("image_casual", json!(false)),
        ("sender_ambiguous", json!(true)),
        ("sender_allowed", json!(false)),
    ] {
        let mut c = config();
        c[k] = v;
        assert_ne!(local(&c, &input)["lane"], "passive", "{k}");
    }
    input["recent"][1]["age_seconds"] = json!(121);
    assert_ne!(local(&config(), &input)["lane"], "passive");
    let mut other = config();
    other["continuity_seconds"] = json!(140);
    assert_eq!(local(&other, &input)["lane"], "passive");
}

#[test]
fn a_followup_to_an_older_caption_keeps_the_resolved_anchor() {
    let mut q = next("你再看看");
    let key = "89ab001122334455";
    q["recent"][0]["visual_anchor"] = json!(key);
    let d = local(&config(), &q);
    assert_eq!(d["visual_thread"], true);
    assert_eq!(d["visual_anchor"], key);
    assert!(!voice::writer_input(&config(), &q, &d, &[0; 16])
        .to_string()
        .contains(key));
    q["text"] = json!("明天穿什么颜色合适");
    assert_ne!(local(&config(), &q)["visual_thread"], true);
    q["text"] = json!("上一张呢");
    q["recent"][0]["visual_anchor"] = json!("bad-id");
    assert!(local(&config(), &q)["visual_anchor"].is_null());
}

#[test]
fn visual_references_stay_with_same_person_and_do_not_leak_to_router_or_writer() {
    let uid = format!("rc_{}", "a".repeat(64));
    for (key, body) in [
        ("paired_image", "他头上是啥"),
        ("visual_row_uid", "他身上什么颜色"),
        ("paired_image", "这是哪个游戏里的"),
        ("visual_row_uid", "我问的是最下面一行"),
        ("visual_row_uid", "你确定吗"),
    ] {
        let mut i = next(body);
        i["recent"][0][key] = json!(uid);
        let c = config();
        let d = local(&c, &i);
        assert_eq!(d["visual_thread"], true, "{body} {d}");
        assert_eq!(d["visual_row_uid"], uid);
        assert_eq!(d["lane"], "passive");
        assert_eq!(d["topic"], "same");
        assert!(!voice::router_input(&c, &i).to_string().contains(&uid));
        assert!(!voice::writer_input(&c, &i, &d, &[0; 16])
            .to_string()
            .contains(&uid));
        assert_eq!(recall_query(&c, &i, &d).as_deref(), Some(body));
        i["sender"] = json!("别的成员");
        assert_ne!(local(&c, &i)["visual_thread"], true);
    }
    for body in [
        "大家看看他头上是什么",
        "换个话题，明天天气如何",
        "谢谢",
        "@小林 你确定吗",
    ] {
        let mut i = next(body);
        i["recent"][0]["paired_image"] = json!(uid);
        assert_ne!(local(&config(), &i)["visual_thread"], true);
    }
    let mut fresh = photo();
    fresh["recent"][0]["paired_image"] = json!(uid);
    assert_ne!(local(&config(), &fresh)["visual_thread"], true);
}

#[test]
fn a_zero_score_can_ask_the_router_but_only_confirmed_same_thread_can_continue() {
    let i = next("你确定吗");
    let c = config();
    let d = local(&c, &i);
    assert_eq!(d["semantic_reason"], continuity::SEMANTIC, "{d}");
    assert_eq!(d["decision"], "silent");
    assert!(d["score"].as_i64().unwrap() < 20);
    for (address, topic, confidence, allowed) in [
        ("assistant", "same", 0.93, true),
        ("assistant", "same", 0.5, false),
        ("assistant", "new", 0.99, false),
        ("other", "same", 0.98, false),
        ("group", "same", 0.94, false),
        ("assistant", "unclear", 0.98, false),
    ] {
        let mut v = d.clone();
        let route = verdict(
            &json!({"decision":"reply","confidence":confidence,"addressee":address,"topic":topic})
                .to_string(),
        );
        apply_verdict(&mut v, route, true, 0.75);
        assert_eq!(v["decision"] == "reply", allowed);
        assert_eq!(v["lane"] == "passive", allowed);
        assert_eq!(v["self_mention"], false);
    }
    for key in [
        "semantic",
        "semantic_followup",
        "continuity_guard",
        "session_enabled",
    ] {
        let mut off = c.clone();
        off[key] = json!(false);
        assert_eq!(local(&off, &i)["semantic_candidate"], false, "{key}");
    }
    let mut broken = i;
    broken["interrupted"] = json!(true);
    assert_eq!(local(&c, &broken)["semantic_candidate"], false);
}

#[test]
fn short_corrections_and_answers_preserve_context_without_forcing_small_talk() {
    let c = config();
    let d = local(&c, &next("我问的是最后一行"));
    assert_eq!(d["continuity_kind"], "correction");
    let mut ans = next("八点半");
    ans["recent"][1]["text"] = json!("具体几点？");
    let d = local(&c, &ans);
    assert_eq!(d["continuity_kind"], "answer");
    assert_eq!(d["lane"], "passive");
    let cue = "短问只接一句";
    assert!(natural::instruction(&c, &ans, &d).contains(cue));
    for switch in ["casual_brevity", "natural_voice"] {
        let mut off = c.clone();
        off[switch] = json!(false);
        assert!(!natural::instruction(&off, &ans, &d).contains(cue));
    }
    assert!(!natural::instruction(&c, &next("具体步骤详细说"), &d).contains(cue));
}
