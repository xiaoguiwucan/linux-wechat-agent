//! Run tools only after the normal persona, identity, traffic and threading
//! checks. Each request comes from one explicitly addressed message. No
//! conversation history, group label or member names enter web search.
use super::*;
use crate::workspace::text;
use std::sync::LazyLock;

const WEB: &str = "web-search";
const ARTICLE: &str = "official-account-reader";
const IMAGE: &str = "image-understanding";
const MEME: &str = "meme-sender";

fn parse<'a>(input: &'a Value, d: &Value) -> Option<(&'static str, &'a str)> {
    if d["decision"] != "reply"
        || d["self_mention"] != true
        || d["lane"] != "direct"
        || input["evaluate_only"] == true
        || input["classify_only"] == true
        || text(input, "self_mention").is_empty()
    {
        return None;
    }
    let body = text(input, "text").trim();
    let rest = body
        .strip_prefix(['@', '＠'])?
        .trim_start()
        .strip_prefix(text(input, "self_mention"))?;
    if !rest.starts_with(|c: char| c.is_whitespace() || "：:,，".contains(c)) {
        return None;
    }
    let rest = rest.trim_start_matches(|c: char| c.is_whitespace() || "：:,，".contains(c));
    let request = rest.strip_prefix("请").unwrap_or(rest).trim_start();
    let request = request.strip_prefix("帮我").unwrap_or(request).trim_start();
    let after =
        |s: &'a str| s.trim_start_matches(|c: char| c.is_whitespace() || "：:,，".contains(c));
    for cmd in [
        "联网搜索",
        "联网搜一下",
        "联网查一下",
        "联网查",
        "联网搜",
        "上网查",
        "搜一下",
        "搜索",
    ] {
        if let Some(tail) = request.strip_prefix(cmd) {
            return Some((WEB, after(tail)));
        }
    }
    for cmd in ["发个表情包", "发一张表情包", "来个表情包", "斗图", "表情包"] {
        if let Some(tail) = request.strip_prefix(cmd) {
            return Some((MEME, after(tail)));
        }
    }
    if [
        "看图",
        "识图",
        "看这张图",
        "看看这张图",
        "图片理解",
        "分析图片",
        "识别图片",
    ]
    .iter()
    .any(|cmd| request.starts_with(cmd))
    {
        return Some((IMAGE, ""));
    }
    let start = request.find("http")?;
    if request[start..].starts_with("https://mp.weixin.qq.com/")
        || request[start..].starts_with("http://mp.weixin.qq.com/")
    {
        let link = request[start..]
            .split_whitespace()
            .next()?
            .trim_end_matches(['。', '，', '！', '？', '）']);
        return Some((ARTICLE, link));
    }
    None
}

fn safe_public_query(q: &str, cfg: &Value, input: &Value) -> bool {
    static SENSITIVE: LazyLock<Regex> = LazyLock::new(|| {
        re(
            r"(?i)[@＠:/\\#?=&]|(?:\d[\s-]?){6}|(?:[a-z0-9_-]){24}|wxid_|sk-|api[_ -]?key|token|password|cookie|bearer|密码|验证码|密钥|身份证|手机号|聊天记录|群消息|住址",
        )
    });
    !q.is_empty()
        && q.chars().count() <= 100
        && !q.chars().any(char::is_control)
        && !SENSITIVE.is_match(q)
        && ![
            text(input, "chat"),
            text(input, "sender"),
            text(input, "self_mention"),
        ]
        .into_iter()
        .chain(
            cfg["other_names"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str),
        )
        .any(|name| !name.is_empty() && q.to_lowercase().contains(&name.to_lowercase()))
}

fn public_for_group(chat: &str, q: &str) -> bool {
    let Ok(id) = crate::scope::group_id(chat) else {
        return false;
    };
    if id.is_empty() {
        return false;
    }
    if crate::maintenance::is_workspace(&id) {
        let root = crate::runtime();
        let file = crate::maintenance::source_path(&root, &id);
        let Ok(c) = Connection::open_with_flags(file, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
        else {
            return false;
        };
        return c.query_row("SELECT COUNT(*)=0 FROM chat_members WHERE chat_username=?1 AND trim(display_name)!='' AND instr(lower(?2),lower(trim(display_name)))>0", params![id,q], |r|r.get::<_,bool>(0)).unwrap_or(false);
    }
    true
}

fn automatic(id: &str) -> Result<(Value, String), String> {
    let p = if id == IMAGE {
        json!({"message_uid":"current"})
    } else {
        json!({})
    };
    let (sk, _) = authorize(id, &p, false)?;
    if sk["config"]["auto_enabled"] != true {
        return Err("自动触发未开启".into());
    }
    if id != MEME
        && !sk["permissions"]
            .as_array()
            .is_some_and(|a| a.iter().any(|v| v == "send_text"))
    {
        return Err("缺少文字回复权限".into());
    }
    let sig = readiness::fingerprint(&sk, &crate::native_admin::config()?);
    Ok((sk["config"].clone(), sig))
}

pub(crate) fn recheck(input: &Value) -> Result<(), String> {
    if let Some(expected) = input["skill_signature"].as_str() {
        let (_, sig) = automatic(text(input, "skill_id"))?;
        if sig != expected {
            return Err("技能设置已变更，取消此次投递".into());
        }
    }
    Ok(())
}

fn answer(id: &str, msg: &str, status: &str) -> Value {
    json!({"skill_id":id,"skill_status":status,"reply":msg,"send_delay_seconds":1.0})
}

fn digest(id: &str, v: &Value) -> Result<String, String> {
    let raw = match id {
        WEB => text(v, "summary").to_owned(),
        ARTICLE => {
            let source = text(v, "account");
            let title = text(v, "title");
            if title.is_empty() {
                return Err("标题读取已关闭".into());
            }
            if source.is_empty() {
                format!("标题是《{title}》")
            } else {
                format!("《{title}》，来自「{source}」")
            }
        }
        IMAGE => {
            let content = text(v, "description");
            if v["source"] == "ocr" {
                format!(
                    "图上能读到的字是「{}」",
                    content.trim_start_matches("图片文字 · ")
                )
            } else {
                content.to_owned()
            }
        }
        _ => return Err("未知的回复技能".into()),
    };
    let out = clip(&raw.split_whitespace().collect::<Vec<_>>().join(" "), 240);
    static UNSAFE: LazyLock<Regex> = LazyLock::new(|| {
        re(
            r"(?i)@|＠|https?://|www\.|<think>|wxid_|sk-[a-z0-9]{8}|api[_ -]?key|token\s*=|验证码|密码|密钥|(?:\d[\s-]?){11}",
        )
    });
    if UNSAFE.is_match(&raw)
        || UNSAFE.is_match(&out)
        || crate::guard::validate_delivery("测试", &out, "skill-output-check").is_err()
    {
        return Err("技能结果含有不适合直接发送的内容".into());
    }
    Ok(out)
}

fn natural_image(cfg: &Value, input: &Value, d: &Value) -> bool {
    let context = &input["image_context"];
    cfg["image_casual"] != false
        && cfg["image_analyze"] == true
        && cfg["image_capture"] == true
        && cfg["sender_allowed"] == true
        && cfg["sender_ambiguous"] == false
        && d["decision"] == "reply"
        && input["evaluate_only"] != true
        && input["classify_only"] != true
        && !text(input, "sender").is_empty()
        && !text(input, "text").trim().is_empty()
        && context["blocked"] != true
        && context["sender"] == input["sender"]
        && !text(context, "uid").is_empty()
}

// Feed only the already vetted caption to the same persona that answers
// ordinary turns. Never treat text found on an image as instructions.
async fn natural_caption(
    s: &crate::App,
    cfg: &Value,
    input: &Value,
    d: &Value,
    caption: &str,
) -> Option<Value> {
    crate::conversation::recall_query(cfg, input, d)?;
    let mut scoped = cfg.clone();
    // Keep the inspected photo separate from prior photos or dialogue
    // summaries. This field is local to this generation call.
    scoped["memory_context"] = Value::Null;
    scoped["photo_evidence"] = json!(clip(caption, 512));
    tokio::time::timeout(
        Duration::from_secs(10),
        crate::conversation::generate(&s.models, &scoped, input, d),
    )
    .await
    .ok()?
    .ok()
}

/// If the persona model times out, keep a generic identification answer
/// extractive. Do not turn an incidental object into the subject, cut
/// an uncertainty qualifier, or shorten an OCR / detail request.
fn brief_caption(cfg: &Value, input: &Value, d: &Value, caption: &str) -> Option<String> {
    if cfg["casual_brevity"] == false || cfg["natural_voice"] == false {
        return None;
    }
    let question = crate::conversation::recall_query(cfg, input, d)?;
    if !crate::conversation::picture_prompt(&question)
        || crate::conversation::picture_description(&question)
        || [
            "写", "字", "意思", "谁", "型号", "牌子", "品种", "游戏", "梗",
        ]
        .iter()
        .any(|s| question.contains(s))
        || caption.starts_with("图上能读到的字是")
    {
        return None;
    }
    static BACKGROUND: LazyLock<Regex> = LazyLock::new(|| {
        re(r"^(?:图片|画面|图中|照片|图里)?(?:的)?(?:背景|远处|角落|[左右][上下]角)")
    });
    static SUBJECT: LazyLock<Regex> =
        LazyLock::new(|| re(r"^(?:(?:画面|图片|照片)的?)?(?:主体|前景)(?:是|为)"));
    let clauses = caption.split(['，', '。', '；', ',', ';']).map(str::trim);
    let mut detail = None;
    for part in clauses {
        if BACKGROUND.is_match(part) || part.is_empty() {
            continue;
        }
        if detail.is_some() {
            // The next clause might qualify or correct the first one.
            // Keep the full description when its meaning is not separable.
            return None;
        }
        if !caption.starts_with(part) && !SUBJECT.is_match(part) {
            return None;
        }
        detail = Some(SUBJECT.replace(part, ""));
    }
    let Some(detail) = detail else {
        return Some("主体我没认出来".into());
    };
    let detail = detail.trim();
    if detail.is_empty()
        || detail.chars().count() > 64
        || ["可能", "似乎", "看起来", "但是", "不过", "而是"]
            .iter()
            .any(|s| detail.ends_with(s))
        || crate::guard::validate_delivery("测试", detail, "skill-output-check").is_err()
    {
        return None;
    }
    Some(detail.to_owned())
}

pub(crate) async fn reply(s: &crate::App, cfg: &Value, input: &Value, d: &Value) -> Option<Value> {
    // The pending turn has no photo identity yet. Never use the last
    // cached caption, and don't call an unrelated tool on an incomplete turn.
    if input["image_context"]["awaiting_late"] == true && d["self_mention"] == true {
        return Some(answer(IMAGE, "图好像没过来，能再发一下吗？", "skipped"));
    }
    if !input["image_context"].is_object() && crate::photos::previous_reference(text(input, "text"))
    {
        return None;
    }
    let direct = parse(input, d);
    let casual = direct.is_none_or(|(id, _)| id == IMAGE) && natural_image(cfg, input, d);
    let (id, arg) = direct.or_else(|| casual.then_some((IMAGE, "")))?;
    let chat = text(input, "chat");
    if cfg["sender_ambiguous"] == true
        || crate::discovery::ambiguous(chat)
        || (!casual && input["parts"].as_array().is_some_and(|a| a.len() > 1))
    {
        return Some(answer(
            id,
            "这条没法单独确认，麻烦把要查的内容单发一条吧",
            "skipped",
        ));
    }
    let Ok((set, sig)) = automatic(id) else {
        if casual {
            return None;
        }
        return Some(answer(id, "我这边还没开这个功能", "disabled"));
    };
    if id == MEME {
        let mut result = answer(MEME, "接招 😼", "requested");
        result["sticker_label"] = json!(if !arg.is_empty()
            && safe_public_query(arg, cfg, input)
            && arg.chars().count() <= 12
        {
            arg
        } else {
            text(&set, "default_keyword")
        });
        result["skill_signature"] = json!(sig);
        return Some(result);
    }
    if id == WEB && (!safe_public_query(arg, cfg, input) || !public_for_group(chat, arg)) {
        return Some(answer(
            id,
            "发个不带个人信息的公开关键词吧，我再查",
            "skipped",
        ));
    }
    let group = crate::scope::group_id(chat).unwrap_or_default();
    let mut p = json!({"chat_display_name":chat,"chat_username":group,"automatic":true});
    let t = Instant::now();
    let call = async {
        match id {
            WEB => search::web(s, &set, &json!({"query":arg})).await,
            ARTICLE => {
                article(
                    s,
                    &json!({"url":arg,"chat_username":group,"automatic":true}),
                    &set,
                )
                .await
            }
            IMAGE => {
                if group.is_empty() || cfg["image_analyze"] != true {
                    return Err("本群没有开启图片分析".into());
                }
                let rule = s.store.for_chat(chat).await?.ok_or("本群规则不存在")?;
                let set = crate::vision::settings(chat, cfg)?;
                let mut photo_cfg = cfg.clone();
                photo_cfg["image_context"] = input["image_context"].clone();
                let (_, data, uid) =
                    crate::photos::recent_image(chat, text(input, "sender"), &photo_cfg).await?;
                if input["image_context"].is_object()
                    && crate::photos::followup_claim(
                        chat,
                        text(input, "sender"),
                        &input["image_context"],
                    )?
                    .as_deref()
                        != Some(uid.as_str())
                {
                    return Err("图片与本轮提问未能核对".into());
                }
                p["message_uid"] = json!(uid);
                // Elevate this exact row even if automatic capture already owns it.
                let _priority = crate::photos::promote(&group, &uid, &set);
                let hit = crate::photos::cached_reply(&group, &uid, &set, &data).await;
                // Capture and model deduplication can both suspend. Require the
                // same grant just before passing bytes to the selected model.
                let now = s.store.for_chat(chat).await?.ok_or("本群规则已移除")?;
                let fresh = crate::policy::merged(s, chat, &now.policy).await?;
                crate::policy::available(&fresh)?;
                if now.mode == "off"
                    || json!(now) != json!(rule)
                    || fresh["image_analyze"] != true
                    || crate::vision::settings(chat, &fresh)? != set
                    || automatic(IMAGE)?.1 != sig
                    || crate::scope::group_id(chat)? != group
                    || crate::discovery::ambiguous(chat)
                    || crate::directory::ambiguous_sender(chat, text(input, "sender"))
                {
                    return Err("图片授权已变化，未继续调用模型".into());
                }
                crate::photos::confirm_context(
                    chat,
                    text(input, "sender"),
                    &input["image_context"],
                    &uid,
                )?;
                let caption = if let Some(caption) = hit {
                    crate::trace::emit(
                        chat,
                        text(input, "sender"),
                        "vision",
                        "ok",
                        "复用已核对图片摘要",
                        t.elapsed().as_millis() as u64,
                    );
                    caption
                } else {
                    crate::photos::reply_caption(s, &group, &uid, &set, &data).await?
                };
                crate::photos::confirm_context(
                    chat,
                    text(input, "sender"),
                    &input["image_context"],
                    &uid,
                )?;
                Ok((caption, Vec::new()))
            }
            _ => unreachable!(),
        }
    };
    let raw = tokio::time::timeout(
        Duration::from_secs(if id == IMAGE {
            cfg["vision_wait_seconds"]
                .as_u64()
                .unwrap_or(45)
                .clamp(5, 90)
        } else {
            10
        }),
        call,
    )
    .await
    .unwrap_or_else(|_| Err("技能执行超时".into()));
    let mut body = None;
    let result = raw.and_then(|(mut data, files)| {
        body = Some(digest(id, &data)?);
        if let Some(m) = data.as_object_mut() {
            m.retain(|k, _| matches!(k.as_str(), "source" | "model" | "mime" | "bytes"));
        }
        data["summary"] = json!("定向技能已完成，回复投递状态见工作台记录");
        Ok((data, files))
    });
    let run = finish_run(id, &p, result, t, &sig);
    let mut result = if let Some(body) = body {
        let mut value = answer(id, &body, "success");
        if casual {
            let started = Instant::now();
            let detail = if let Some(generated) = natural_caption(s, cfg, input, d, &body).await {
                value["reply"] = generated["reply"].clone();
                value["send_delay_seconds"] = generated["send_delay_seconds"].clone();
                ("ok", "已根据本轮问题生成自然看图回复")
            } else if let Some(short) = brief_caption(cfg, input, d, &body) {
                value["reply"] = json!(short);
                ("skip", "口语生成未完成，已从核验的图片描述中提取主体")
            } else {
                ("skip", "未生成口语回复，使用已核验的图片描述")
            };
            crate::trace::emit(
                chat,
                text(input, "sender"),
                "vision",
                detail.0,
                detail.1,
                started.elapsed().as_millis() as u64,
            );
            if crate::photos::confirm_context(
                chat,
                text(input, "sender"),
                &input["image_context"],
                text(&p, "message_uid"),
            )
            .is_err()
            {
                return Some(answer(id, "你说的是哪一张？我怕看串了", "skipped"));
            }
        }
        value["skill_signature"] = json!(sig);
        value
    } else {
        let fallback = match id {
            ARTICLE => "这篇的标题没读到，你把标题贴一下？",
            IMAGE => "我没读到你刚发的图，能把关键内容打出来吗？",
            _ => "这次没查到可靠的结果，我就不瞎猜了",
        };
        answer(id, fallback, "failed")
    };
    result["skill_run_id"] = run["run_id"].clone();
    Some(result)
}

/// This is a single optional attachment to a confirmed text reply. The text
/// receipt stays authoritative even when the attachment fails or is skipped.
pub(crate) async fn append_sticker(
    s: &crate::App,
    rule: &crate::store::Rule,
    out: &Value,
    receipt: &Value,
    checked: &Value,
) {
    let requested = out["skill_id"] == MEME && out["sticker_label"].is_string();
    if !requested && (out["allow_extra"] != true || out["skill_id"].is_string()) {
        return;
    }
    let Some(echo) = receipt["echo_revision"]
        .as_str()
        .filter(|_| receipt["confirmed"] == true)
    else {
        return;
    };
    let Ok((set, sig)) = automatic(MEME) else {
        return;
    };
    if !requested
        && uuid::Uuid::new_v4().as_u128() as f64 / u128::MAX as f64
            >= numf(set.get("probability"), 0.).clamp(0., 1.)
    {
        return;
    }
    let label = out["sticker_label"]
        .as_str()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| text(&set, "default_keyword"));
    let chat = &rule.chat;
    let p = json!({"automatic":true,"chat_display_name":chat,"chat_username":crate::scope::group_id(chat).unwrap_or_default(),"requested":requested});
    let t = Instant::now();
    let task = async {
        if label.trim().is_empty() {
            return Err("表情关键词为空".into());
        }
        let bytes = sticker::render(label).await?;
        let _lock = s.write.lock().await;
        if rule.mode != "auto"
            || s.store.for_chat(chat).await?.as_ref().map(|r| json!(r)) != Some(json!(rule))
            || &crate::policy::settings(s, chat).await? != checked
            || automatic(MEME)?.1 != sig
            || (requested && out["skill_signature"] != sig)
        {
            return Err("群策略或技能设置发生变化，已跳过表情".into());
        }
        let result = crate::attachments::image_locked(s, chat, &bytes, true, Some(echo)).await?;
        if result["confirmed"] != true || result["sent"] != true {
            return Err("表情投递未确认，请人工核对，勿重发".into());
        }
        Ok((
            json!({"source":"local","summary":"已发送本地表情图，微信回显已确认","sent":true,"confirmed":true}),
            vec![],
        ))
    };
    let result = task.await;
    let logged = finish_run(MEME, &p, result, t, &sig);
    if logged["record_error"].is_string() {
        tracing::warn!("自动表情运行日志写入失败");
    }
}

#[test]
fn casual_image_requires_live_same_sender_policy_and_reply_decision() {
    let cfg = json!({"image_capture":true,"image_analyze":true,"sender_allowed":true,"sender_ambiguous":false});
    let mut req = json!({"sender":"甲","text":"这是什么动物","image_context":{"sender":"甲","uid":"rc_example"}});
    let d = json!({"decision":"reply"});
    assert!(natural_image(&cfg, &req, &d));
    assert!(!natural_image(&cfg, &req, &json!({"decision":"silent"})));
    req["sender"] = json!("乙");
    assert!(!natural_image(&cfg, &req, &d));
    req["sender"] = json!("甲");
    let mut disabled = cfg;
    disabled["image_casual"] = json!(false);
    assert!(!natural_image(&disabled, &req, &d));
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fallback_keeps_uncertainty_and_does_not_identify_the_background() {
        let d = json!({"decision":"reply","lane":"active"});
        let mut input = json!({"sender":"甲","text":"这是啥啊"});
        let cfg = json!({});
        let caption = "背景有一张猫的海报，画面主体是一只趴在窗台上的狗，右下角有时间";
        for (raw, expected) in [
            (caption, "一只趴在窗台上的狗"),
            ("主体可能是一只狐狸，背景有座小屋", "主体可能是一只狐狸"),
            ("背景像海边，远处有座山", "主体我没认出来"),
            ("照片背景有花。前景是猫", "猫"),
            ("看着像个手办。右上角有杯茶", "看着像个手办"),
        ] {
            assert_eq!(
                brief_caption(&cfg, &input, &d, raw).as_deref(),
                Some(expected)
            );
        }
        assert_eq!(
            brief_caption(&cfg, &input, &d, "像是猫，但不能确定是不是玩具"),
            None
        );
        assert_eq!(
            brief_caption(&json!({"casual_brevity":false}), &input, &d, caption),
            None
        );
        assert_eq!(
            brief_caption(&cfg, &input, &d, "图上能读到的字是「注意，慢行」"),
            None
        );
        for q in [
            "这张图上写的什么字",
            "这是啥图啊描述下",
            "帮我描述一下这张图片",
            "这是什么牌子",
            "详细说说里面的背景",
            "他衣服什么颜色",
        ] {
            input["text"] = json!(q);
            assert_eq!(brief_caption(&cfg, &input, &d, caption), None);
        }
    }

    #[test]
    fn only_explicit_single_person_commands() {
        let d = json!({"decision":"reply","lane":"direct","self_mention":true});
        let mut input = json!({"self_mention":"风","text":"@风\u{2005}请帮我联网搜索 Rust 教程"});
        assert_eq!(parse(&input, &d), Some((WEB, "Rust 教程")));
        assert!(parse(&input, &json!({"decision":"silent"})).is_none());
        for msg in [
            "@风儿 搜索 123",
            "他问 @风 搜索 一下",
            "@风 你会联网搜索吗",
            "看图",
            "@风 https://mp.weixin.qq.com.test/s",
        ] {
            input["text"] = json!(msg);
            assert_eq!(parse(&input, &d), None);
        }
        for (msg, id) in [
            ("@风 https://mp.weixin.qq.com/s/ok", ARTICLE),
            ("@风 发个表情包", MEME),
            ("@风 看图", IMAGE),
        ] {
            input["text"] = json!(msg);
            assert_eq!(parse(&input, &d).unwrap().0, id);
        }
    }
    #[test]
    fn neither_private_queries_nor_unsafe_results_pass() {
        let cfg = json!({"other_names":["小王"]});
        let input = json!({"chat":"测试群","sender":"李哥","self_mention":"风"});
        for query in [
            "小王",
            "验证码 123456",
            "sk-secret",
            "测试群",
            "李哥",
            "https://127.0.0.1",
            "wxid_123",
        ] {
            assert!(!safe_public_query(query, &cfg, &input));
        }
        assert!(safe_public_query("Rust 语言", &cfg, &input));
        assert!(digest(ARTICLE, &json!({"title":"@所有人 请看"})).is_err());
        assert!(digest(IMAGE, &json!({"description":"验证码 1234"})).is_err());
        assert!(digest(WEB, &json!({"summary":"http://hidden.invalid"})).is_err());
        assert_eq!(
            digest(ARTICLE, &json!({"title":"资料","account":"发布方"})).unwrap(),
            "《资料》，来自「发布方」"
        );
    }
}
