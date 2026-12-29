use crate::conversation::*;

fn config() -> Value {
    json!({"semantic":true, "semantic_low":20,"semantic_high":64,"threshold":88,
           "followup_seconds":120,"session_seconds":180,"task_seconds":600,
           "pending_seconds":300,"self_mention":"阿陶"})
}
fn opening() -> Vec<Value> {
    vec![
        json!({"sender":"橙子","text":"@阿陶 最近如何","age_seconds":9,"is_self_message":false,
            "lane":"direct","addressee":"assistant","decision":"reply"}),
        json!({"text":"刚好有空，怎么啦","age_seconds":4,"is_self_message":true,"lane":"direct"}),
    ]
}
fn input(parts: &[&str], rows: &[Value]) -> Value {
    json!({"chat":"周末骑行","sender":"橙子","text":parts.join(" "),"self_mention":"阿陶","parts":parts,"recent":rows})
}
fn record(body: &str, d: &Value, age: u64) -> Value {
    let mut row = d.clone();
    row["age_seconds"] = json!(age);
    row["is_self_message"] = json!(false);
    row["sender"] = json!("橙子");
    row["text"] = json!(body);
    row
}
fn reply(s: &str, age: u64) -> Value {
    json!({"is_self_message":true,"text":s,"age_seconds":age,"lane":"passive"})
}
const STORY: [&str; 4] = [
    "我想做一张自动轮岗表",
    "我们总共十个人",
    "每天安排三人看场地",
    "还要尽量保证轮换公平",
];

#[test]
fn split_messages_and_unanswered_edits_survive_restart_with_no_keyword_bonus() {
    let cfg = config();
    let mut rows = opening();
    for (idx, line) in STORY.iter().enumerate() {
        let d = local(&cfg, &input(&[line], &rows));
        assert_eq!(d["lane"], "passive", "{d}");
        assert_eq!(d["decision"], "reply", "{d}");
        assert_eq!(d["task_goal"], STORY[0]);
        assert_eq!(d["task_topic"], "自动轮岗表");
        assert_eq!(d["task_constraints"], json!(&STORY[1..=idx]));
        assert_eq!(d["semantic_candidate"], false);
        if idx == 0 {
            assert_eq!(d["score"], 0);
            assert_eq!(d["topic"], "new");
        } else {
            assert_eq!(d["topic"], "same");
        }
        let mut row = record(line, &d, 4);
        row["limited"] = json!(true);
        row["decision"] = json!("silent");
        // A single persisted inbound suffices; no in-memory task cache.
        rows = vec![serde_json::from_str(&row.to_string()).unwrap()];
    }
    rows[0]["age_seconds"] = json!(103);
    let what_if = "那如果周末不轮岗呢？";
    let d = local(&cfg, &input(&[what_if], &rows));
    assert_eq!(d["session_state"], "pending");
    assert_eq!(d["decision"], "reply");
    assert_eq!(d["task_constraints"][3], what_if);
    let rows = [record(what_if, &d, 420), reply("可以把这两天划掉。", 410)];
    let change = "每天改成两人";
    let d = local(&cfg, &input(&[change], &rows));
    assert_eq!(d["lane"], "passive", "{d}");
    assert_eq!(
        d["task_constraints"],
        json!([STORY[1], STORY[3], what_if, change])
    );
    let rows = [record(change, &d, 5)];
    let d = local(&cfg, &input(&["了解了，谢谢！"], &rows));
    assert_eq!(d["task_goal"], "");
    assert_eq!(d["session_state"], "closed");
    assert_eq!(d["decision"], "silent");
}

#[test]
fn merged_task_has_identical_constraints_and_obeys_owner_and_deadlines() {
    let mut cfg = config();
    let d = local(&cfg, &input(&STORY, &opening()));
    assert_eq!(d["decision"], "reply", "{d}");
    assert_eq!(d["task_constraints"], json!(&STORY[1..]));
    assert_eq!(d["score"], 0);
    let mut q = input(
        &["那如果改成下午呢？"],
        &[record(&STORY.join(" "), &d, 450)],
    );
    let response = local(&cfg, &q);
    assert_eq!(response["lane"], "passive", "{response}");
    assert_eq!(response["session_state"], "pending");
    cfg["pending_seconds"] = json!(0);
    assert_eq!(local(&cfg, &q)["lane"], "passive");
    for (key, v) in [
        ("task_seconds", json!(449)),
        ("followup_seconds", json!(0)),
        ("task_enabled", json!(false)),
        ("decay_reset_seconds", json!(450)),
        ("session_enabled", json!(false)),
    ] {
        let mut off = cfg.clone();
        off[key] = v;
        let d = local(&off, &q);
        assert_ne!(d["lane"], "passive", "{key} {d}");
        assert_eq!(d["task_goal"], "");
    }
    for (key, v) in [
        ("sender", json!("别人")),
        ("interrupted", json!(true)),
        ("text", json!("@小周 帮我看看这个表")),
    ] {
        let mut broken = q.clone();
        broken[key] = v;
        let d = local(&cfg, &broken);
        assert_ne!(d["lane"], "passive", "{d}");
        assert_eq!(d["task_constraints"], json!([]));
    }
    q["text"] = json!("@阿陶 还在吗");
    let d = local(&cfg, &q);
    assert_eq!(d["lane"], "direct");
    assert_eq!(d["task_goal"], "");
    assert_eq!(d["semantic_candidate"], false);
}

#[test]
fn contextual_implicit_routing_is_selective_and_never_grants_direct_priority() {
    let cfg = config();
    let i = input(&["我这边卡在导出这一步了"], &opening());
    let d = local(&cfg, &i);
    assert_eq!(d["score"], 0);
    assert_eq!(d["semantic_candidate"], true, "{d}");
    assert_eq!(d["semantic_reason"], task::IMPLICIT);
    for value in [
        None,
        verdict(r#"{"decision":"reply","topic":"new","confidence":0.91,"addressee":"other"}"#),
    ] {
        let mut copy = d.clone();
        apply_verdict(&mut copy, value, true, 0.75);
        assert_eq!(copy["decision"], "silent");
        assert_ne!(copy["lane"], "direct");
    }
    let mut copy = d.clone();
    apply_verdict(
        &mut copy,
        verdict(r#"{"decision":"reply","topic":"new","confidence":0.93,"addressee":"assistant"}"#),
        true,
        0.75,
    );
    assert_eq!(copy["lane"], "passive");
    assert_eq!(copy["decision"], "reply");
    assert_eq!(copy["self_mention"], false);
    for (key, v) in [
        ("implicit_semantic", json!(false)),
        ("semantic", json!(false)),
        ("followup_seconds", json!(0)),
        ("cross_topic", json!(false)),
        ("task_enabled", json!(false)),
    ] {
        let mut off = cfg.clone();
        off[key] = v;
        assert_eq!(local(&off, &i)["semantic_candidate"], false, "{key}");
    }
    for body in [
        "我今天打算早点回家",
        "她说我想制作个预算表",
        "我准备自己写个程序",
        "今天有十个人",
        "刚才天气挺好",
    ] {
        let d = local(&cfg, &input(&[body], &opening()));
        assert_eq!(d["decision"], "silent", "{body} {d}");
        assert_eq!(d["semantic_candidate"], false, "{body}");
    }
    let no_history = local(&cfg, &input(&STORY, &[]));
    assert_eq!(no_history["semantic_candidate"], false);
    assert_eq!(no_history["decision"], "silent");
}

#[test]
fn new_goals_do_not_inherit_old_constraints_and_can_start_at_a_direct_call() {
    let cfg = config();
    let d = local(&cfg, &input(&["@阿陶 帮我写个脚本", "每次最多五条"], &[]));
    assert_eq!(d["lane"], "direct");
    assert_eq!(d["task_topic"], "脚本");
    assert_eq!(d["task_goal"], "帮我写个脚本");
    assert_eq!(d["task_constraints"], json!(["每次最多五条"]));
    let recent = [
        record("@阿陶 帮我写个脚本 每次最多五条", &d, 11),
        reply("想在哪运行？", 5),
    ];
    for goal in [
        "我需要一份活动预算模板",
        "想制作一份轮转任务表",
        "我们打算规划一条徒步路线",
        "想用 Excel 统计物资消耗",
    ] {
        let d = local(&cfg, &input(&[goal], &recent));
        assert_eq!(d["lane"], "passive", "{goal} {d}");
        assert_eq!(d["task_goal"], goal);
        assert_eq!(d["topic"], "new");
        assert_eq!(d["task_constraints"], json!([]));
    }
    let public = local(&cfg, &input(&["请问大家如何设计一份借阅表？"], &recent));
    assert_eq!(public["lane"], "active");
    assert_eq!(public["help_request"], true);
    assert_eq!(public["task_topic"], "借阅表");
    assert_eq!(public["task_constraints"], json!([]));
    let inactive = local(
        &cfg,
        &input(&["下周想去爬山"], &[record("散步回来了", &json!({}), 399)]),
    );
    assert_eq!(inactive["session_state"], "idle");
}

#[test]
fn shared_generic_words_are_not_a_license_to_reuse_task_details() {
    let cfg = config();
    let previous = local(&cfg, &input(&STORY, &opening()));
    let history = [
        record(&STORY.join(" "), &previous, 30),
        reply("可以按天轮换。", 21),
    ];
    let fresh = local(
        &cfg,
        &input(&["我想做一张自动收支表", "每周按类别汇总"], &history),
    );
    assert_eq!(fresh["task_topic"], "自动收支表");
    assert_eq!(fresh["task_constraints"], json!(["每周按类别汇总"]));
    let social = local(&cfg, &input(&["周末出去玩吧"], &history));
    assert_eq!(social["task_goal"], "");
    assert_eq!(social["decision"], "silent");
    let public = "请问大家如何设计一份借阅表？";
    let group = local(&cfg, &input(&[public], &history));
    let followup = local(
        &cfg,
        &input(&["最多两千行"], &[record(public, &group, 151)]),
    );
    assert_eq!(followup["lane"], "active");
    assert_eq!(followup["help_request"], true);
    assert_eq!(followup["task_constraints"], json!(["最多两千行"]));
    assert_eq!(task_signal("想做一张预算表，每天限制八十元"), (true, true));
    assert_eq!(task_signal("周末天气不错"), (false, false));
    assert_eq!(task_signal("那如果周末休息呢？"), (false, true));
    assert_eq!(task_signal("工作日停用"), (false, true));
}

#[test]
fn reconstruct_a_confirmed_task_from_plain_history_with_spaced_units() {
    let history = [
        json!({"sender":"橙子","text":"帮我做一张活动分组表","age_seconds":25,"is_self_message":false}),
        reply("一共有几人？", 12),
    ];
    let cfg = config();
    let d = local(&cfg, &input(&["一共 12 个人", "每组至少 3 人"], &history));
    assert_eq!(d["lane"], "passive", "{d}");
    assert_eq!(d["task_topic"], "活动分组表");
    assert_eq!(
        d["task_constraints"],
        json!(["一共 12 个人", "每组至少 3 人"])
    );
    let rows = [record("一共 12 个人 每组至少 3 人", &d, 12)];
    let d = local(&cfg, &input(&["一共改成 18 人"], &rows));
    assert_eq!(
        d["task_constraints"],
        json!(["每组至少 3 人", "一共改成 18 人"])
    );
}

#[test]
fn edits_to_one_weekday_keep_the_total_and_other_days_across_turns() {
    let cfg = config();
    let parts = [
        "帮我做个排班表",
        "一共 8 个人",
        "周一安排 2 个人",
        "周三安排 4 个人",
    ];
    let first = local(&cfg, &input(&parts, &opening()));
    assert_eq!(first["task_constraints"], json!(&parts[1..]));
    let history = [
        record(&parts.join(" "), &first, 28),
        reply("还有别的要求吗？", 18),
    ];
    let q = input(&["周四安排 3 个人", "星期一改成 5 人"], &history);
    let updated = local(&cfg, &q);
    assert_eq!(updated["topic"], "same");
    assert_eq!(
        updated["task_constraints"],
        json!([
            "一共 8 个人",
            "周三安排 4 个人",
            "周四安排 3 个人",
            "星期一改成 5 人"
        ])
    );
    let prompt = voice::writer_input(&cfg, &q, &updated, &[0; 16]);
    let payload: Value = serde_json::from_str(prompt["prompt"].as_str().unwrap()).unwrap();
    assert_eq!(payload["task"]["constraints"], updated["task_constraints"]);
}

#[test]
fn edits_to_one_shift_preserve_the_other_shift_and_separate_recurring_days() {
    let parts = [
        "帮我做个排班表",
        "一共 12 人",
        "周日上午安排 2 人",
        "周日下午安排 3 人",
        "每周二安排 5 人",
        "每周四安排 4 人",
        "星期天上午改成 6 人",
        "总人数改成 16 人",
    ];
    let d = local(&config(), &input(&parts, &opening()));
    assert_eq!(d["task_constraints"], json!(&parts[3..]));
}
