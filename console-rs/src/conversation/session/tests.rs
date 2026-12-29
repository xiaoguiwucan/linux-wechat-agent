use crate::conversation::*;

fn incoming(sender: &str, body: &str, history: &[Value]) -> Value {
    json!({"chat":"读书交流","sender":sender,"self_mention":"阿陶","text":body,"recent":history})
}
fn message(sender: &str, body: &str, age: u64) -> Value {
    json!({"sender":sender,"text":body,"age_seconds":age,"is_self_message":sender.is_empty()})
}
fn cfg() -> Value {
    json!({"semantic":true,"followup_seconds":120,"session_seconds":150,"threshold":38})
}
#[test]
fn restart_reconstructs_the_current_participant_separately_from_the_subject() {
    let settings = cfg();
    let mut history = vec![];
    let ask = |body: &str, history: &[Value]| local(&settings, &incoming("叶子", body, history));
    let d = ask("@阿陶\u{2005}在不在", &history);
    assert_eq!(
        (&d["lane"], &d["session_state"]),
        (&json!("direct"), &json!("started"))
    );
    assert_ne!(d["semantic_candidate"], true);
    history.push(message("叶子", "@阿陶\u{2005}在不在", 8));
    history.push(message("", "在呀", 5));
    let d = ask("最近在忙什么呢？", &history);
    assert_eq!(d["lane"], "passive");
    assert_eq!(d["topic"], "new");
    assert_eq!(d["session_state"], "engaged");
    assert_eq!(d["addressee"], "assistant");
    assert_eq!(d["followup"], true);
    history.push(message("叶子", "最近在忙什么呢？", 5));
    history.push(message("", "在看大家聊天。", 4));
    let help = "群里有没有人知道怎么用 Excel 自动统计每个月的借阅量？";
    let mut d = ask(help, &history);
    assert_eq!(d["session_state"], "started");
    assert_eq!(d["lane"], "active");
    assert_eq!(d["topic"], "new");
    assert_eq!(d["addressee"], "group");
    assert_eq!(d["semantic_candidate"], true);
    assert_eq!(d["help_request"], true);
    assert_eq!(d["confidence"], 0.0);
    let v = verdict(r#"{"decision":"reply","addressee":"group","topic":"new","confidence":0.94}"#);
    apply_verdict(&mut d, v, false, 0.75);
    assert_eq!(d["confidence"], 0.94);
    assert_eq!(d["lane"], "active");
    assert_eq!(d["decision"], "reply");
    let answer = "用数据透视表按月汇总就行。";
    for r in &mut history {
        r["age_seconds"] = json!(r["age_seconds"].as_u64().unwrap() + 30);
    }
    history.push(message("叶子", help, 15));
    history.push(message("", answer, 6));
    let persisted = serde_json::to_string(&history).unwrap();
    let history: Vec<Value> = serde_json::from_str(&persisted).unwrap();
    let question = "那用宏命令也可以吗？";
    let d = ask(question, &history);
    assert_eq!(d["lane"], "passive");
    assert_eq!(d["topic"], "same");
    assert_eq!(d["session_state"], "engaged");
    assert_eq!(d["help_request"], false);
    let prompt = voice::writer_input(
        &settings,
        &incoming("叶子", question, &history),
        &d,
        &[0; 16],
    );
    assert!(text(&prompt, "prompt").contains("借阅量"));
    assert!(!text(&prompt, "prompt").contains("在忙什么"));
    let d = ask("好的知道了。", &history);
    assert_eq!(d["decision"], "silent");
    assert_eq!(d["session_state"], "closed");
}
#[test]
fn recipient_bearing_supplements_wait_for_a_real_answer_before_switching_lanes() {
    let settings = cfg();
    for (question, lane, help) in [
        ("各位有谁知道怎么做物资盘点？", "active", true),
        ("@阿陶 怎么做物资盘点？", "passive", false),
    ] {
        let history = vec![message("小鹿", question, 16)];
        for line in ["只统计本周的", "还要按仓库分组", "那换成扫码也行吗？"] {
            let input = incoming("小鹿", line, &history);
            let d = local(&settings, &input);
            assert_eq!(d["session_state"], "pending", "{question} / {line}");
            assert_eq!(d["lane"], lane, "{line}");
            assert_eq!(d["help_request"], help);
            assert_eq!(d["decision"], "reply");
            assert_eq!(d["self_mention"], false);
            assert_eq!(d["semantic_candidate"] == true, help);
            let prompt = voice::writer_input(&settings, &input, &d, &[0; 16]);
            assert!(text(&prompt, "prompt").contains("物资盘点"));
        }
    }
    let mut history = vec![message("小鹿", "各位有谁知道怎么做盘点？", 15)];
    history[0]["limited"] = json!(true);
    history[0]["decision"] = json!("silent");
    let input = incoming("小鹿", "只要本周记录", &history);
    for (field, n) in [
        ("pending_seconds", 0),
        ("pending_seconds", 10),
        ("followup_seconds", 0),
    ] {
        let mut c = settings.clone();
        c[field] = json!(n);
        let d = local(&c, &input);
        assert_ne!(d["session_state"], "pending");
        assert!(!d["help_request"].as_bool().unwrap());
    }
    let mut c = settings;
    c["session_seconds"] = json!(10);
    c["followup_seconds"] = json!(5);
    assert_eq!(local(&c, &input)["session_state"], "pending");
}
#[test]
fn context_discontinuity_blocks_implicit_but_never_explicit_addressing() {
    let mut settings = cfg();
    let history = vec![message("乙", "今晚借书吗", 17), message("", "可以", 7)];
    let ask = |who, body| incoming(who, body, &history);
    for field in ["session_enabled", "cross_topic"] {
        settings[field] = json!(false);
        let d = local(&settings, &ask("乙", "最近忙啥呢？"));
        assert_ne!(d["lane"], "passive");
        settings[field] = json!(true);
    }
    for line in ["这两天忙什么呢？", "你最近怎么样？", "那你呢？"] {
        let d = local(&settings, &ask("乙", line));
        assert_eq!(d["lane"], "passive", "{line}");
    }
    let mut broken = ask("乙", "再讲一遍");
    broken["interrupted"] = json!(true);
    let d = local(&settings, &broken);
    assert_eq!(d["session_state"], "interrupted");
    assert_eq!(d["decision"], "silent");
    broken["text"] = json!("@阿陶 请解释一下");
    assert_eq!(local(&settings, &broken)["lane"], "direct");
    let mut other = ask("丙", "那换成周末可以吗？");
    let d = local(&settings, &other);
    assert_eq!(d["session_state"], "interrupted");
    assert_eq!(d["decision"], "silent");
    other["text"] = json!("请问大家怎么给书分类？");
    assert_eq!(local(&settings, &other)["help_request"], true);
    let mut expired = ask("乙", "接下来呢？");
    expired["recent"][0]["age_seconds"] = json!(308);
    expired["recent"][1]["age_seconds"] = json!(121);
    let d = local(&settings, &expired);
    assert_eq!(d["session_state"], "expired");
    assert_ne!(d["lane"], "passive");
    let mut closing = ask("乙", "继续");
    closing["recent"]
        .as_array_mut()
        .unwrap()
        .push(message("乙", "收到，感谢！", 3));
    assert_eq!(local(&settings, &closing)["session_state"], "closed");
}
#[test]
fn help_requires_both_a_public_request_and_a_real_problem() {
    for text in [
        "谁知道明天去哪里办证？",
        "请问各位怎么修复文档？",
        "有哪位老师能讲讲这个公式吗",
        "求推荐一款记账软件",
        "有没有人懂打印机维修？",
    ] {
        assert!(language::public_help(text), "{text}");
    }
    for text in [
        "谁知道呢？",
        "大家中午想吃什么？",
        "群里有人吗？",
        "他说明天有人知道吗",
        "“谁知道怎么安装？”",
        "我已经搞定了，不用帮忙",
        "今天群里有人分享过这个",
    ] {
        assert!(!language::public_help(text), "{text}");
    }
    for text in [
        "嗯嗯，我明白了！",
        "行，那谢谢你啦",
        "知道了。",
        "已经搞定了，不用回复。",
        "了解了，多谢！",
    ] {
        let d = local(&cfg(), &incoming("乙", text, &[]));
        assert_eq!(d["session_state"], "closed", "{text}");
    }
    let d = local(
        &cfg(),
        &incoming("乙", "谢谢，还想问下大家怎么处理这个报错？", &[]),
    );
    assert_ne!(d["session_state"], "closed");
}
#[test]
fn a_new_scored_answer_reopens_dialogue_for_its_own_recipient() {
    let settings =
        json!({"semantic":false,"threshold":24,"session_seconds":150,"followup_seconds":120});
    let ask = "明天几点开门？";
    let previous = [
        message("甲", "请问大家怎么借书？", 22),
        message("", "用借阅证。", 17),
    ];
    let d = local(&settings, &incoming("乙", ask, &previous));
    assert_eq!(d["source"], "score");
    assert_eq!(d["decision"], "reply");
    assert_eq!(d["lane"], "active");
    assert_eq!(d["session_state"], "started");
    let mut question = message("乙", ask, 164);
    question["lane"] = d["lane"].clone();
    question["decision"] = d["decision"].clone();
    let mut answer = message("", "明天九点。", 115);
    answer["lane"] = json!("active");
    for state in ["started", "interrupted", "closed"] {
        question["session_state"] = json!(state);
        let h = [question.clone(), answer.clone()];
        for line in ["再详细点", "最近忙啥呢？"] {
            let followup = local(&settings, &incoming("乙", line, &h));
            assert_eq!(followup["session_state"], "engaged");
            assert_eq!(followup["lane"], "passive");
        }
        assert_ne!(
            local(&settings, &incoming("甲", "再详细点", &h))["lane"],
            "passive"
        );
    }
    question["text"] = json!("好，谢谢！");
    assert_eq!(
        local(&settings, &incoming("乙", "继续", &[question, answer]))["session_state"],
        "closed"
    );
}

#[test]
fn same_subject_and_social_windows_can_expire_in_either_order() {
    let h = [
        message("阿山", "怎么核对表格？", 130),
        message("", "可以逐行检查。", 125),
    ];
    let same = incoming("阿山", "如果换成公式也可以吗？", &h);
    let social = incoming("阿山", "最近在忙啥呢？", &h);
    let mut settings = cfg();
    assert_eq!(local(&settings, &same)["session_state"], "expired");
    assert_eq!(local(&settings, &social)["session_state"], "engaged");
    settings["followup_seconds"] = json!(200);
    settings["session_seconds"] = json!(80);
    assert_eq!(local(&settings, &same)["session_state"], "engaged");
    assert_eq!(local(&settings, &social)["session_state"], "expired");
    settings["session_seconds"] = json!(200);
    settings["decay_reset_seconds"] = json!(130);
    for q in [&same, &social] {
        assert_eq!(local(&settings, q)["session_state"], "expired");
    }
    settings["time_decay"] = json!(false);
    assert_eq!(local(&settings, &social)["session_state"], "engaged");
    settings["followup_seconds"] = json!(0);
    for q in [&same, &social] {
        assert_ne!(local(&settings, q)["lane"], "passive");
    }
}

#[test]
fn public_help_never_fabricates_model_confidence_or_passive_priority() {
    let mut settings = cfg();
    let q = incoming("雨田", "请问大家怎么安装应用？", &[]);
    let d = local(&settings, &q);
    assert_eq!(d["help_request"], true);
    assert_eq!(d["semantic_candidate"], true);
    for v in [
        None,
        verdict(r#"{"decision":"reply","addressee":"group","topic":"new","confidence":0.4}"#),
    ] {
        let mut silent = d.clone();
        apply_verdict(&mut silent, v, false, 0.75);
        assert_eq!(silent["decision"], "silent");
    }
    let mut answer = d;
    let v =
        verdict(r#"{"decision":"reply","addressee":"assistant","topic":"same","confidence":0.94}"#);
    apply_verdict(&mut answer, v, false, 0.75);
    assert_eq!(answer["help_request"], false);
    assert_eq!(answer["lane"], "active");
    settings["semantic_high"] = json!(35);
    let local_only = local(&settings, &q);
    assert_ne!(local_only["semantic_candidate"], true);
    assert_eq!(local_only["confidence"], 0.0);
}

#[test]
fn explicit_mentions_and_burst_parts_cannot_become_other_people() {
    assert!(bound_mention("@阿陶\u{2005}在吗", "阿陶"));
    assert!(!bound_mention("@阿陶同学 在吗", "阿陶"));
    assert!(!bound_mention("@其他人 @阿陶 在吗", "阿陶"));
    assert!(!bound_mention("@所有人 在吗", "阿陶"));
    let mut i = incoming("丙", "@阿陶 问个问题 我用的是电脑版", &[]);
    i["parts"] = json!(["@阿陶 问个问题", "我用的是电脑版"]);
    let d = local(&cfg(), &i);
    assert_eq!(d["lane"], "direct");
    let req = voice::writer_input(&cfg(), &i, &d, &[10; 16]);
    assert!(text(&req, "system").contains("只回复一次"));
    let mut prior = message("丙", "@阿陶\u{2005}在吗", 9);
    prior["lane"] = json!("direct");
    prior["addressee"] = json!("assistant");
    prior["decision"] = json!("reply");
    let mut i = incoming("丙", "最近忙什么呀？", &[prior, message("", "在呢", 6)]);
    i["self_mention"] = json!("");
    let d = local(&cfg(), &i);
    assert_eq!(d["lane"], "passive");
    assert_eq!(d["self_mention"], false);
    i["text"] = json!("请问大家怎么换墨盒？ 谢谢");
    i["parts"] = json!(["请问大家怎么换墨盒？", "谢谢"]);
    assert_eq!(local(&cfg(), &i)["help_request"], true);
    i["text"] = json!("请问大家怎么换墨盒？ 我已经搞定了，不用回复");
    i["parts"] = json!(["请问大家怎么换墨盒？", "我已经搞定了，不用回复"]);
    assert_eq!(local(&cfg(), &i)["session_state"], "closed");
}
#[test]
fn remove_service_asides_only_when_asked_about_wellbeing() {
    let mut config = cfg();
    config["greeting_max_chars"] = json!(36);
    let greeting = incoming("丙", "你最近怎么样呀", &[]);
    let task = incoming("丙", "你的工作是什么", &[]);
    let fit = |c: &Value, input: &Value, s| {
        voice::finish(s, c, input, &local(c, input), &[0; 16]).unwrap()
    };
    let raw = "群里待命，有问必答，这会儿很闲呀。";
    assert_eq!(fit(&config, &greeting, raw), "这会儿很闲呀。");
    assert_eq!(
        fit(&config, &greeting, "挺好啊，看到消息就回一句。"),
        "挺好啊"
    );
    assert_eq!(fit(&config, &greeting, "有问必答。"), "有问必答。");
    assert_eq!(fit(&config, &task, raw), raw);
    config["avoid_service_tone"] = json!(false);
    assert_eq!(fit(&config, &greeting, raw), raw);
}
#[test]
fn voice_limits_differ_for_chitchat_and_problems_and_can_be_disabled() {
    let mut config = json!({"casual_max_chars":10,"technical_max_chars":35});
    let ordinary = incoming("丙", "你好", &[]);
    let issue = incoming("丙", "各位怎么修复 Excel 公式？", &[]);
    let raw = "您好，很高兴为您服务！在看群消息。你刚才说的那种情况要具体看一下。";
    let fit = |c: &Value, input: &Value| {
        voice::finish(raw, c, input, &local(c, input), &[0; 16]).unwrap()
    };
    assert_eq!(fit(&config, &ordinary), "在看群消息。");
    assert_eq!(
        fit(&config, &issue),
        "在看群消息。你刚才说的那种情况要具体看一下。"
    );
    let chars = voice::finish(&"星".repeat(90), &config, &ordinary, &json!({}), &[0; 16]).unwrap();
    assert_eq!(chars.chars().count(), 10);
    config["avoid_service_tone"] = json!(false);
    assert!(fit(&config, &issue).starts_with("您好"));
    config["natural_voice"] = json!(false);
    assert_eq!(fit(&config, &ordinary), raw);
}
