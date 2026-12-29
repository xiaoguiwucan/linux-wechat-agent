use super::*;

fn policy() -> Value {
    json!({"agent_name":"青禾","aliases":["小白","助手","AI"],"semantic":true,
        "mode":"normal","threshold":38,"followup_seconds":120,
        "semantic_low":20,"semantic_high":64,"address_check":true,"topic_check":true})
}

fn incoming(body: &str) -> Value {
    json!({"sender":"云杉","chat":"内部演练群","text":body,"self_mention":"阿禾",
    "recent":[
        {"sender":"云杉","text":"表格里的两列怎么合并","age_seconds":20,"is_self_message":false},
        {"sender":"","text":"用 Excel 的公式可以合并两列。","age_seconds":15,"is_self_message":true}
    ]})
}

#[test]
fn direct_mentions_are_exact_and_cannot_be_granted_by_score_or_plain_name() {
    let mut cfg = policy();
    cfg["auto_reply_enabled"] = json!(false);
    cfg["threshold"] = json!(100);
    for body in [
        "@阿禾\u{2005}嗯",
        "＠阿禾，在吗",
        "请问，@阿禾。",
        "@阿禾",
        "@阿禾 好的",
    ] {
        let d = local(&cfg, &incoming(body));
        assert_eq!(d["self_mention"], true, "{body}");
        assert_eq!(d["lane"], "direct");
        assert_eq!(d["decision"], "reply");
        assert_ne!(d["semantic_candidate"], true);
    }
    for body in [
        "提到阿禾",
        "阿禾，你在吗？",
        "@阿禾苗 你好",
        "abc@阿禾.test",
        "@阿禾\u{2005}@小李 帮忙",
        "＠所有人 在吗？",
        "@阿禾 @所有人",
        "@阿禾\u{200b}苗",
        "@全体成员 你好",
        "@别人 请问怎么办？",
    ] {
        let d = local(&cfg, &incoming(body));
        assert_eq!(d["decision"], "ignore", "{body}");
        assert_eq!(d["self_mention"], false);
    }
    for body in ["@小白 你好", "小白你在吗", "小白，在吗", "小白"] {
        let d = local(&cfg, &incoming(body));
        assert_eq!(d["lane"], "passive", "{body}");
        assert_eq!(d["decision"], "reply");
        assert_eq!(d["self_mention"], false);
    }
    for (gate, state) in [
        ("allowed", false),
        ("sender_allowed", false),
        ("agent_enabled", false),
        ("paused", true),
        ("sender_enabled", true),
    ] {
        let mut closed = cfg.clone();
        closed[gate] = json!(state);
        assert_eq!(
            local(&closed, &incoming("@阿禾 在吗"))["decision"],
            "ignore"
        );
    }
    for name in ["我", "青禾", "小白", "阿禾", "Me", "自己", "小何\n小王"] {
        let mut i = incoming("@阿禾 在吗");
        i["sender"] = json!(name);
        assert_eq!(local(&cfg, &i)["decision"], "ignore");
    }
}

#[test]
fn roster_prevents_alias_prefix_collisions_and_conflicting_bindings() {
    let mut cfg = policy();
    cfg["owner_names"] = json!(["小禾", "禾同学"]);
    cfg["other_names"] = json!(["小禾 同事", "青禾", "小李"]);
    for body in [
        "@小禾 同事 请问",
        "@阿禾 在吗",
        "@青禾 在吗",
        "@小李 请问",
        "小李，昨天那个合同弄好了吗？",
    ] {
        assert_eq!(local(&cfg, &incoming(body))["decision"], "ignore", "{body}");
    }
    assert_eq!(local(&cfg, &incoming("@禾同学 在吗"))["lane"], "direct");
    cfg["other_names"] = json!(["小禾"]);
    assert_eq!(local(&cfg, &incoming("@小禾 在吗"))["decision"], "ignore");
}

#[test]
fn local_dialogue_distinguishes_explicit_calls_followups_public_questions_and_closing() {
    let cfg = policy();
    for body in [
        "那可以使用宏吗",
        "那你能做什么？",
        "再详细点",
        "如果合并三列呢？",
        "我用的是 Mac",
        "然后呢",
        "想合并整张表",
    ] {
        let d = local(&cfg, &incoming(body));
        assert_eq!(d["lane"], "passive", "{body}");
        assert_eq!(d["source"], "followup");
        assert_eq!(d["topic"], "same");
        assert_ne!(d["semantic_candidate"], true);
    }
    for body in [
        "老张，昨天那个合同弄好了吗？",
        "王总你看过了吗",
        "陈老师，在吗",
        "@小李 在吗",
        "@所有人 今晚聚餐",
    ] {
        let d = local(&cfg, &incoming(body));
        assert_eq!(d["decision"], "ignore", "{body}");
        assert_eq!(d["addressee"], "other");
    }
    for body in [
        "谢谢",
        "谢谢啦",
        "好的",
        "哈哈哈",
        "收到",
        "晚安",
        "先这样吧",
        "不用回复",
        "懂了",
    ] {
        let d = local(&cfg, &incoming(body));
        assert_eq!(d["decision"], "silent", "{body}");
        assert_ne!(d["semantic_candidate"], true, "{body}");
    }
    for body in [
        "群里有没有人知道，Excel 里面怎么把两列数据合并到一起？",
        "大家想吃什么？",
        "换个话题，北京今天下雨吗？",
    ] {
        let d = local(&cfg, &incoming(body));
        assert_eq!(d["lane"], "active");
        assert_eq!(d["topic"], "new");
        assert_eq!(d["semantic_candidate"], true, "{body}");
    }
    let mut greeting = incoming("在吗 有人吗");
    greeting["recent"][1]["age_seconds"] = json!(400);
    let d = local(&cfg, &greeting);
    assert_eq!(d["score"], 42);
    assert_eq!(d["decision"], "reply");
    assert_ne!(d["semantic_candidate"], true);
}

#[test]
fn generic_question_words_do_not_turn_an_unrelated_subject_into_a_followup() {
    let cfg = policy();
    for body in [
        "为什么北京明天要下雨？",
        "再问一下，今晚谁值班？",
        "那你觉得周末天气怎么样？",
        "还有一个问题，深圳哪里吃饭好？",
        "题外话，合并两列跟发工资有什么关系？",
    ] {
        let d = local(&cfg, &incoming(body));
        assert_eq!(d["lane"], "active", "{body}");
        assert_eq!(d["topic"], "new", "{body}");
        assert_eq!(d["followup"], false);
    }
    for body in [
        "为什么？",
        "再详细解释一下",
        "还有别的办法吗？",
        "为什么合并两列以后格式错了？",
        "那你刚才说的是什么意思？",
    ] {
        let d = local(&cfg, &incoming(body));
        assert_eq!(d["source"], "followup", "{body}");
    }
}

#[test]
fn no_passive_reply_after_interruption_expiry_or_a_different_sender() {
    let mut cfg = policy();
    let i = incoming("再详细点");
    for (field, value) in [
        ("sender", json!("其他人")),
        ("age_seconds", json!(2)),
        ("text", json!("")),
        ("is_self_message", json!(true)),
    ] {
        let mut changed = i.clone();
        changed["recent"][0][field] = value;
        assert_eq!(local(&cfg, &changed)["followup"], false);
    }
    let mut changed = i.clone();
    changed["recent"][0]["age_seconds"] = json!(135);
    changed["recent"][1]["age_seconds"] = json!(121);
    assert_eq!(local(&cfg, &changed)["followup"], false);
    changed["recent"][1]["age_seconds"] = json!(120);
    assert_eq!(local(&cfg, &changed)["followup"], true);
    let mut changed = i.clone();
    changed["recent"]
        .as_array_mut()
        .unwrap()
        .push(json!({"sender":"另一人","text":"插一句","age_seconds":8,"is_self_message":false}));
    assert_eq!(local(&cfg, &changed)["followup"], false);
    cfg["followup_seconds"] = json!(0);
    assert_eq!(local(&cfg, &i)["followup"], false);
    cfg["followup_seconds"] = json!(120);
    cfg["address_check"] = json!(false);
    assert_ne!(
        local(&cfg, &incoming("老张，合同写好了吗？"))["decision"],
        "ignore"
    );
    assert_eq!(
        local(&cfg, &incoming("@别人 合同写好了吗？"))["decision"],
        "ignore"
    );
    cfg["topic_check"] = json!(false);
    assert_eq!(
        local(&cfg, &incoming("今天换个问题，最近天气怎么样？"))["followup"],
        true
    );
}

#[test]
fn decay_controls_the_actual_text_exposed_to_the_writer() {
    let mut cfg = policy();
    for (secs, expected) in [
        (0, "strong"),
        (29, "strong"),
        (30, "recent"),
        (120, "weak"),
        (600, "explicit"),
        (1800, "reset"),
    ] {
        assert_eq!(stage(&cfg, Some(secs)), expected);
    }
    let input = incoming("＠阿禾 在吗");
    let d = local(&cfg, &input);
    let writer = voice::writer_input(&cfg, &input, &d, &[0; 16]);
    assert!(!text(&writer, "prompt").contains("两列"));
    let mut request = incoming("你上次说那个公式是什么？");
    for (age, visible) in [(20, true), (140, true), (700, true), (1900, false)] {
        request["recent"][0]["age_seconds"] = json!(age + 5);
        request["recent"][1]["age_seconds"] = json!(age);
        let d = local(&cfg, &request);
        let writer = voice::writer_input(&cfg, &request, &d, &[0; 16]);
        assert_eq!(text(&writer, "prompt").contains("两列"), visible);
    }
    cfg["time_decay"] = json!(false);
    let writer = voice::writer_input(&cfg, &request, &local(&cfg, &request), &[0; 16]);
    assert!(text(&writer, "prompt").contains("两列"));
    cfg["time_decay"] = json!(true);
    cfg["decay_reset_seconds"] = json!(10);
    assert_eq!(local(&cfg, &incoming("再详细点"))["followup"], false);
}

#[test]
fn routing_is_minimal_and_does_not_include_secrets_or_unrelated_history() {
    let cfg = policy();
    let mut input = incoming("云杉，为什么？");
    input["recent"] = json!([
        {"sender":"黄松","text":"很久以前","age_seconds":900},
        {"sender":"黄松","text":"内部演练群云杉 12345678901 api_key=private-data a@example.invalid","age_seconds":12},
        {"sender":"云杉","text":format!("黄松说{}不传的尾部","很".repeat(300)),"age_seconds":5}
    ]);
    let data = voice::router_input(&cfg, &input).to_string();
    for hidden in [
        "很久以前",
        "内部演练群",
        "黄松",
        "云杉",
        "12345678901",
        "private-data",
        "example.invalid",
        "不传的尾部",
    ] {
        assert!(!data.contains(hidden), "{hidden}");
    }
}

#[test]
fn a_classifier_cannot_grant_priority_or_open_a_passive_lane_without_local_evidence() {
    for raw in [
        r#"{"decision":"reply","confidence":true}"#,
        r#"{"decision":"reply","topic":"same","addressee":"assistant","confidence":1,"send":true}"#,
        r#"{"decision":"reply","topic":"same","addressee":"assistant","confidence":1.01}"#,
        r#"{"decision":"reply","decision":"reply","topic":"same","addressee":"assistant","confidence":1}"#,
        r#"{"decision":"reply","topic":"direct","addressee":"assistant","confidence":1}"#,
        "uncertain",
    ] {
        assert!(verdict(raw).is_none());
    }
    let payload = |addr, confidence| {
        verdict(
            &json!({"decision":"reply","confidence":confidence,"topic":"same","addressee":addr})
                .to_string(),
        )
    };
    for (minimum, expected) in [(0.6, "reply"), (0.75, "silent")] {
        let mut out = result(&incoming("有知道的吗？"), &policy());
        apply_verdict(&mut out, payload("group", 0.6), false, minimum);
        assert_eq!(out["decision"], expected);
    }
    for (evidence, addr, confidence, lane, decision) in [
        (true, "assistant", 0.9, "passive", "reply"),
        (false, "assistant", 0.9, "active", "reply"),
        (true, "group", 0.9, "active", "reply"),
        (true, "other", 1.0, "active", "silent"),
        (true, "unclear", 1.0, "active", "silent"),
        (true, "assistant", 0.74, "active", "silent"),
    ] {
        let mut out = result(&incoming("还要补充什么？"), &policy());
        apply_verdict(&mut out, payload(addr, confidence), evidence, 0.75);
        assert_eq!(out["lane"], lane);
        assert_eq!(out["decision"], decision);
        assert_eq!(out["self_mention"], false);
    }
}

#[test]
fn human_style_and_familiarity_are_scoped_and_sampled_once_per_message() {
    let mut cfg = policy();
    cfg["member_familiarity"] = json!({"云杉":95});
    cfg["familiarity"] = json!(10);
    cfg["instruction"] = json!("先回答交接时间");
    cfg["style_prompt"] = json!("用词简短");
    let input = incoming("请具体点");
    let d = local(&cfg, &input);
    let writer = voice::writer_input(&cfg, &input, &d, &[0; 16]);
    let positive = text(&writer, "system");
    for needle in [
        "较熟的群友",
        "先回答交接时间",
        "用词简短",
        "复杂问题",
        "如气氛合适",
        "带点幽默",
        "日常聊天",
        "确实缺少",
        "多补充",
    ] {
        assert!(positive.contains(needle), "{needle}");
    }
    let mut other = input;
    other["sender"] = json!("陌生人");
    cfg["reply_length"] = json!("detailed");
    let writer = voice::writer_input(&cfg, &other, &d, &[255; 16]);
    let negative = text(&writer, "system");
    for needle in [
        "刚认识",
        "4 到 6 句",
        "不用表情",
        "不刻意",
        "不在末尾反问",
        "自然平实",
        "答完就停",
    ] {
        assert!(negative.contains(needle), "{needle}");
    }
    assert_eq!(
        voice::clean("可以。😊你想试试吗？", &cfg, &[255; 16]).unwrap(),
        "可以。"
    );
    assert_eq!(
        voice::clean("可以。😊你想试试吗？", &cfg, &[0; 16]).unwrap(),
        "可以。😊你想试试吗？"
    );
    assert!(voice::clean("@所有人 看这里", &cfg, &[0; 16]).is_err());
}

#[test]
fn a_feasibility_question_is_not_a_request_for_a_code_listing() {
    let mut cfg = policy();
    cfg["reply_length"] = json!("detailed");
    let prompt = |s| {
        let input = incoming(s);
        let decision = local(&cfg, &input);
        voice::writer_input(&cfg, &input, &decision, &[255; 16])
    };
    let reply = prompt("那可以使用宏吗");
    let system = text(&reply, "system");
    for phrase in [
        "纯文本",
        "代码围栏",
        "这次只问可行性",
        "一两句",
        "不要贴代码",
    ] {
        assert!(system.contains(phrase));
    }
    assert!(text(&reply, "prompt").contains("两列"));
    let code = prompt("能不能帮我写一个完整代码？");
    assert!(!text(&code, "system").contains("这次只问可行性"));
    assert!(text(&code, "system").contains("明确索要完整代码"));
}

#[test]
fn full_persona_fits_the_system_prompt() {
    let cfg = json!({"agent_name":"名".repeat(64),"personality":"🦉".repeat(2000),
        "instruction":"🌱".repeat(1200),"style_prompt":"🐦".repeat(1300),"safety_policy":"🪶".repeat(1000)});
    let i = incoming("怎么做");
    let request = voice::writer_input(&cfg, &i, &local(&cfg, &i), &[0; 16]);
    let prompt = text(&request, "system");
    assert_eq!(prompt.matches('🦉').count(), 2000);
    assert!(prompt.len() < 32768);
}
#[test]
fn realistic_typing_stays_within_delay_bounds() {
    let mut cfg =
        json!({"send_delay_min_seconds":1.2,"send_delay_max_seconds":4.8,"typing_ms_per_char":100});
    assert_eq!(voice::delay(&cfg, 2, 0), 1.2);
    assert_eq!(voice::delay(&cfg, 900, 255), 4.8);
    assert!((2.7..=3.31).contains(&voice::delay(&cfg, 30, 33)));
    cfg["dynamic_delay"] = json!(false);
    assert_eq!(voice::delay(&cfg, 10, 0), 1.2);
    assert_eq!(voice::delay(&cfg, 10, 255), 4.8);
}

#[test]
fn writer_treats_a_verified_group_nickname_as_an_address_not_a_third_party() {
    let cfg = json!({"agent_name":"松果","owner_names":["松果 同学","松果"]});
    for (message, body) in [
        ("@松果 同学\u{2005}在吗", "在吗"),
        ("＠松果 同学，帮看看这题", "帮看看这题"),
        ("这道题 @松果 同学 怎么解", "这道题  怎么解"),
    ] {
        let input = json!({"text":message,"sender":"甲","self_mention":"松果 同学"});
        let decision = local(&cfg, &input);
        assert_eq!(decision["lane"], "direct");
        let req = voice::writer_input(&cfg, &input, &decision, &[0; 16]);
        let prompt: Value = serde_json::from_str(text(&req, "prompt")).unwrap();
        assert_eq!(prompt["current"], body);
        assert_eq!(prompt["direct"], true);
        assert_eq!(input["text"], message);
    }
}
