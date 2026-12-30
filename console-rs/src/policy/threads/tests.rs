use super::*;
use crate::policy::{decision, history_for};
use crate::store::Store;

fn q(name: &str, body: &str, age: u64) -> Value {
    json!({"sender":name,"text":body,"age_seconds":age,"is_self_message":false})
}
fn a(body: &str, age: u64) -> Value {
    json!({"sender":"","text":body,"age_seconds":age,"is_self_message":true})
}
fn input(sender: &str, body: &str) -> Value {
    json!({"chat":"测试群","sender":sender,"text":body,"self_mention":"小风"})
}
#[test]
fn only_a_recent_confirmed_link_can_resume_after_a_new_photo_scrolls_out_the_prior_question() {
    let mut question = q("甲", "这是啥啊", 21);
    question["id"] = json!(3);
    question["lane"] = json!("direct");
    question["decision"] = json!("reply");
    question["delivery"] = json!("confirmed");
    let mut echo = a("像个小头像", 14);
    echo["reply_to"] = json!(3);
    echo["lane"] = json!("direct");
    for (sender, changed, ok) in [
        ("甲", "", true),
        ("乙", "", false),
        ("甲", "timeout", false),
        ("甲", "pending", false),
        ("甲", "unlinked", false),
        ("甲", "other", false),
    ] {
        let mut rows = vec![question.clone(), echo.clone()];
        let mut cfg = json!({"followup_seconds":120,"parallel_limit":2});
        match changed {
            "timeout" => cfg["continuity_seconds"] = json!(11),
            "unlinked" => rows[1]["reply_to"] = json!(4),
            "pending" => rows[0]["delivery"] = json!("pending"),
            "other" => rows.push(q("乙", "你好", 3)),
            _ => {}
        }
        let mut i = input(sender, "这图呢");
        prepare(&mut cfg, &mut i, &rows, Source::Live { adjacent: false });
        assert_eq!(i["recent_confirmed_peer"], ok, "{changed}");
        if changed == "other" {
            assert!(i["recent"]
                .as_array()
                .unwrap()
                .iter()
                .all(|msg| msg["sender"] != "乙"));
        } else {
            assert!(
                i["recent"].as_array().unwrap().is_empty(),
                "{sender}{changed}"
            );
        }
    }
}

fn active() -> Value {
    json!({"lane":"active","decision":"reply"})
}

#[tokio::test]
async fn interleaved_photos_use_only_the_speakers_confirmed_thread_and_a_native_quote() {
    let model = crate::models::Models::offline(std::path::PathBuf::new());
    let make = |name: &str, id: i64, tag: &str, age: u64| {
        let mut question = q(name, "看看这是啥", age + 4);
        question["id"] = json!(id);
        question["delivery"] = json!("confirmed");
        question["decision"] = json!("reply");
        question["session_state"] = json!("engaged");
        question["lane"] = json!("passive");
        question["paired_image"] = json!(format!("rc_{}", tag.repeat(64)));
        let mut echo = a("这是张游戏截图", age);
        echo["reply_to"] = json!(id);
        echo["lane"] = json!("passive");
        [question, echo]
    };
    let [first, reply] = make("青鸟", 1, "a", 14);
    let [second, reply2] = make("白鹭", 2, "b", 6);
    let rows = [first, reply, second, reply2];
    let mut cfg = json!({"parallel_limit":2,"image_capture":true,"image_analyze":true});
    for (who, tag, native) in [
        ("青鸟", "a", true),
        ("白鹭", "b", false),
        ("旁观", "", true),
    ] {
        let mut i = input(who, "他头上是啥");
        prepare(&mut cfg, &mut i, &rows, Source::Live { adjacent: !native });
        let mut d = crate::conversation::classify(&model, &cfg, &i).await;
        apply(&cfg, &i, &mut d);
        if tag.is_empty() {
            assert_ne!(d["lane"], "passive");
            assert!(d["visual_row_uid"].is_null());
        } else {
            assert_eq!(d["lane"], "passive", "{d}");
            assert_eq!(d["visual_row_uid"], format!("rc_{}", tag.repeat(64)));
            assert_eq!(d["require_quote"], native);
        }
    }
}

async fn pair(store: &Store, name: &str, trigger: &str, answer: &str) {
    let chat = "测试群".to_owned();
    store
        .receive(chat.clone(), Some((trigger.into(), name.into())))
        .await
        .unwrap();
    store.log_decision(chat.clone(),json!({"sender":name,"message":trigger,"request_id":name,
        "lane":"direct","delivery":"pending","decision":"reply","addressee":"assistant",
        "session_state":"started","task_goal":trigger,"task_constraints":[format!("{name}的条件")]})).await.unwrap();
    store
        .note(chat.clone(), "draft", answer.into())
        .await
        .unwrap();
    store
        .reserve_lane(name.into(), chat, answer, "auto", "direct")
        .await
        .unwrap();
    store
        .finish(name.into(), "confirmed", answer.into())
        .await
        .unwrap();
}

#[tokio::test]
async fn confirmed_links_survive_restart_and_reconstruct_two_distinct_tasks() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::init(temp.path().into()).unwrap();
    pair(&store, "甲", "@小风 几点出门", "需要多少路程").await;
    pair(&store, "乙", "@小风 做个表格", "把表头发来").await;
    drop(store);
    let store = Store::init(temp.path().into()).unwrap();
    let rows = store.recent("测试群".into(), "".into(), 300).await.unwrap();
    let history = history_for("测试群", &rows);
    assert_eq!(history.len(), 4);
    assert_eq!(history[0]["delivery"], "confirmed");
    assert_eq!(history[1]["reply_to"], history[0]["id"]);
    assert_eq!(history[2]["delivery"], "confirmed", "{history:?}");
    assert_eq!(history[3]["reply_to"], history[2]["id"], "{history:?}");
    assert_eq!(history[3]["lane"], history[2]["lane"], "{history:?}");
    let mut cfg = json!({"parallel_limit":2});
    for (name, answer, forbidden, interleaved) in [
        ("甲", "需要多少路程", "表格", true),
        ("乙", "把表头发来", "出门", false),
    ] {
        let mut next = input(name, "接着刚才的说");
        prepare(
            &mut cfg,
            &mut next,
            &history,
            Source::Live {
                adjacent: !interleaved,
            },
        );
        assert_eq!(next["parallel_count"], 2, "{next}");
        assert_eq!(next["recent"][1]["text"], answer);
        assert_eq!(
            next["recent"][0]["task_constraints"][0],
            format!("{name}的条件")
        );
        assert!(!next.to_string().contains(forbidden));
        let mut out = json!({"lane":"passive","decision":"reply"});
        apply(&cfg, &next, &mut out);
        assert_eq!(out["decision"], "reply");
        assert_eq!(decision(&out, "测试群")["require_quote"], interleaved);
    }
    for (key, value) in [
        ("delivery", "uncertain"),
        ("delivery", "failed"),
        ("lane", "manual"),
    ] {
        let mut broken = history.clone();
        broken[0][key] = json!(value);
        let mut next = input("甲", "继续");
        prepare(&mut cfg, &mut next, &broken, Source::Recorded);
        assert_eq!(next["recent"], json!([]));
    }
    let mut broken = history.clone();
    broken[1]["reply_to"] = json!(99999);
    let mut next = input("甲", "继续");
    prepare(&mut cfg, &mut next, &broken, Source::Recorded);
    assert_eq!(next["recent"], json!([]));
}

#[test]
fn linked_history_tolerates_small_clock_corrections_only() {
    let now = chrono::Utc::now().timestamp();
    for (backward, expected) in [(0, 1), (1, 1), (2, 1), (5, 0)] {
        let stamp = |seconds: i64| {
            chrono::DateTime::from_timestamp(now - seconds, 0)
                .unwrap()
                .to_rfc3339()
        };
        let rows = json!({"items":[
           {"id":3,"reply_to":1,"kind":"sent","text":"什么时间？","chat":"测试群","lane":"direct","time":stamp(10+backward)},
           {"id":1,"sender":"甲","kind":"received","text":"接着说","chat":"测试群","lane":"direct","time":stamp(10),"delivery":"confirmed","decision":"reply","session_state":"started"}
        ]});
        let mut next = input("甲", "刚才的计划呢");
        let history = history_for("测试群", &rows);
        prepare(
            &mut json!({"parallel_limit":2}),
            &mut next,
            &history,
            Source::Recorded,
        );
        assert_eq!(next["parallel_count"], expected, "{backward} {history:?}");
    }
}

#[test]
fn eviction_is_group_scoped_and_direct_mentions_bypass_capacity() {
    let mut rows = vec![
        q("甲", "请问?", 34),
        a("甲的答复", 30),
        q("乙", "怎么做", 22),
        a("乙的答复", 20),
    ];
    let mut cfg = json!({"parallel_limit":1,"atmosphere_enabled":false});
    let mut next = input("甲", "之前说的呢");
    prepare(&mut cfg, &mut next, &rows, Source::Simulated);
    assert_eq!(next["parallel_count"], 1);
    assert_eq!(next["recent"], json!([]));
    let mut out = active();
    apply(&cfg, &next, &mut out);
    assert_eq!(out["decision"], "silent");
    let mut direct = json!({"lane":"direct","decision":"reply","self_mention":true});
    apply(&cfg, &next, &mut direct);
    assert_eq!(direct["decision"], "reply");
    cfg["parallel_limit"] = json!(2);
    prepare(&mut cfg, &mut next, &rows, Source::Simulated);
    assert_eq!(next["recent"][1]["text"], "甲的答复");
    cfg["parallel_limit"] = json!(1);
    let mut close = q("乙", "谢谢", 12);
    close["session_state"] = json!("closed");
    rows.push(close);
    prepare(&mut cfg, &mut next, &rows, Source::Simulated);
    assert_eq!(next["recent"], json!([]));
    assert_eq!(next["parallel_count"], 0);
}

#[tokio::test]
async fn interleaved_departure_tasks_keep_their_own_times_and_never_send_both_to_the_model() {
    let models = crate::models::Models::offline(std::path::PathBuf::new());
    for merged in [true, false] {
        let mut cfg = json!({"parallel_limit":2,"session_enabled":true,"task_enabled":true,
        "followup_seconds":120,"semantic":false,"participation_pct":5});
        let mut rows = Vec::new();
        for (name, age, arrival, ask) in [
            ("甲", 29, "明天九点半到公司", "路上要多久？"),
            ("乙", 14, "明天十点到公司", "通勤大概多久？"),
        ] {
            let question = "@小禾2号 帮我算一下明天几点出门";
            let mut first = input(name, &format!("@小禾2号 {arrival}，帮我算一下出门时间"));
            first["self_mention"] = json!("小禾2号");
            if merged {
                first["text"] = json!(format!("{question} {arrival}"));
                first["parts"] = json!([question, arrival]);
            }
            prepare(&mut cfg, &mut first, &rows, Source::Simulated);
            let mut d = crate::conversation::classify(&models, &cfg, &first).await;
            apply(&cfg, &first, &mut d);
            assert_eq!(d["decision"], "reply", "{d}");
            assert_eq!(d["lane"], "direct");
            assert_eq!(d["require_quote"], name == "乙");
            let mut row = q(name, text(&first, "text"), age);
            if merged {
                crate::policy::inherit_turn(&mut row, &d);
            }
            rows.push(row);
            rows.push(a(ask, age - 5));
        }
        for (name, departure, forbidden) in [("甲", "08:35", "十点"), ("乙", "09:05", "九点半")]
        {
            let mut next = input(name, "路上四十分钟，还要提前十五分钟到");
            next["self_mention"] = json!("小禾2号");
            prepare(&mut cfg, &mut next, &rows, Source::Simulated);
            let mut d = crate::conversation::classify(&models, &cfg, &next).await;
            apply(&cfg, &next, &mut d);
            assert_eq!(d["lane"], "passive", "{d}");
            assert_eq!(d["decision"], "reply");
            assert_eq!(d["followup"], true);
            assert_eq!(crate::commute::facts(&d).unwrap()["leave_at"], departure);
            assert!(!d.to_string().contains(forbidden));
            assert!(!next.to_string().contains(forbidden));
        }
    }
}

#[test]
fn ambiguous_sender_can_only_answer_a_fresh_bound_mention_by_quotation() {
    let mut cfg = json!({"sender_ambiguous":true});
    let rows = [q("甲", "旧任务", 30), a("旧内容", 25)];
    let mut next = input("甲", "@小风 根据刚才的条件算一下");
    prepare(&mut cfg, &mut next, &rows, Source::Simulated);
    assert_eq!(next["recent"], json!([]));
    let mut direct = json!({"lane":"direct","decision":"reply","self_mention":true});
    apply(&cfg, &next, &mut direct);
    assert_eq!(direct["require_quote"], true);
    assert_eq!(direct["isolated_sender"], true);
    let mut follow = json!({"lane":"passive","decision":"reply"});
    apply(&cfg, &next, &mut follow);
    assert_eq!(follow["decision"], "silent");
}

#[tokio::test]
async fn explicit_manual_quote_accepts_the_equipment_detail_from_its_own_author_only() {
    let models = crate::models::Models::offline(std::path::PathBuf::new());
    let mut cfg = json!({"parallel_limit":2,"followup_seconds":120,"session_enabled":true,
        "agent_name":"小禾","semantic":false,"participation_pct":5});
    let mut original = q("甲", "谁知道智能设备怎么连到新网关？", 1340);
    original["help_request"] = json!(true);
    original["id"] = json!(10);
    let mut ping = q("甲", "小禾知道吗", 1314);
    ping["id"] = json!(11);
    ping["decision"] = json!("silent");
    ping["session_state"] = json!("interrupted");
    let mut answer = a("你说的是哪款设备？有型号吗？", 29);
    answer["lane"] = json!("manual");
    answer["reply_to"] = json!(11);
    let mut rows = vec![original, ping, answer];
    for (name, body, expected) in [
        ("甲", "晨星的灯能吗", true),
        ("甲", "那飞利浦灯泡呢？", true),
        ("甲", "明天的天气呢", false),
        ("甲", "周末的计划", false),
        ("乙", "晨星的灯能吗", false),
        ("甲", "@其他人 晨星的灯能吗", false),
    ] {
        let mut next = input(name, body);
        prepare(&mut cfg, &mut next, &rows, Source::Live { adjacent: true });
        let mut d = crate::conversation::classify(&models, &cfg, &next).await;
        apply(&cfg, &next, &mut d);
        assert_eq!(d["lane"] == "passive", expected, "{d}");
        assert_eq!(d["followup"], expected, "{d}");
        if expected {
            assert_eq!(d["decision"], "reply");
            assert!(next["recent"][0]["text"]
                .as_str()
                .unwrap()
                .contains("新网关"));
        } else if name == "乙" {
            assert!(!next.to_string().contains("新网关"));
        }
    }
    for invalid in [Value::Null, json!(9999)] {
        rows[2]["reply_to"] = invalid;
        let mut next = input("甲", "晨星的灯能吗");
        prepare(&mut cfg, &mut next, &rows, Source::Live { adjacent: true });
        assert_eq!(next["recent"], json!([]));
    }
}

#[test]
fn atmosphere_counts_each_merged_message_and_only_blocks_unsolicited_interruptions() {
    let mut rows = vec![
        q("甲", "开头", 44),
        q("乙", "第二句", 32),
        q("甲", "回应", 22),
    ];
    let mut cfg = json!({"parallel_limit":3,"busy_messages":4,"participation_pct":25});
    let mut next = input("乙", "继续讨论");
    prepare(&mut cfg, &mut next, &rows, Source::Simulated);
    let run = |cfg: &Value, next: &Value, mut out: Value| {
        apply(cfg, next, &mut out);
        decision(&out, "测试群")
    };
    let quiet = run(&cfg, &next, active());
    assert_eq!(quiet["atmosphere"], "pair");
    assert_eq!(quiet["atmosphere_messages"], 4);
    assert_eq!(quiet["atmosphere_speakers"], 2);
    assert_eq!(quiet["decision"], "silent");
    let mut help = active();
    help["help_request"] = json!(true);
    assert_eq!(run(&cfg, &next, help.clone())["decision"], "reply");
    rows.push(a("工作台发送", 18));
    next["parts"] = json!(["补充条件", "再加一个"]);
    prepare(&mut cfg, &mut next, &rows, Source::Simulated);
    let busy = run(&cfg, &next, active());
    assert_eq!(busy["atmosphere"], "busy");
    assert_eq!(busy["participation_pct"], 16);
    assert_eq!(busy["atmosphere_messages"], 6);
    assert_eq!(busy["decision"], "silent");
    rows.push(a("补充答复", 12));
    prepare(&mut cfg, &mut next, &rows, Source::Simulated);
    assert_eq!(run(&cfg, &next, help)["decision"], "silent");
    for lane in ["direct", "passive"] {
        assert_eq!(
            run(
                &cfg,
                &next,
                json!({"lane":lane,"self_mention":lane=="direct","decision":"reply"})
            )["decision"],
            "reply"
        );
    }
    cfg["atmosphere_enabled"] = json!(false);
    prepare(&mut cfg, &mut next, &rows, Source::Simulated);
    assert_eq!(run(&cfg, &next, active())["decision"], "reply");
    cfg["atmosphere_enabled"] = json!(true);
    cfg["atmosphere_window_seconds"] = json!(30);
    let mut current = input("乙", "在吗");
    prepare(
        &mut cfg,
        &mut current,
        &[a("旧消息", 31), a("近期", 15)],
        Source::Simulated,
    );
    let short = run(&cfg, &current, active());
    assert_eq!(short["participation_pct"], 50);
    assert_eq!(short["decision"], "reply");
    assert_eq!(short["atmosphere"], "quiet");
}
