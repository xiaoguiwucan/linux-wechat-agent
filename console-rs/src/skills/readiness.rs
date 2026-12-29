//! This inspection is deliberately offline. GET /api/skills must never trigger
//! third-party requests or report a successful connection based on a toggle.
use super::*;

pub(super) fn fingerprint(sk: &Map<String, Value>, cfg: &Value) -> String {
    let id = st(sk.get("skill_id"));
    let settings = &sk["config"];
    let profile = match id.as_str() {
        "image-understanding" => profile_from(cfg, settings, true).ok(),
        "web-search" => profile_from(cfg, &json!({"use_active_profile":true}), true).ok(),
        _ => None,
    };
    let env_key = (id == "web-search").then(|| search::key(settings));
    crate::store::hash(&json!([id, settings, sk.get("permissions"), profile, env_key]).to_string())
}

fn image_preflight(cfg: &Value, set: &Value) -> Result<(), String> {
    let (base, ..) = profile_from(cfg, set, true)?;
    let url = url::Url::parse(&base).map_err(|_| "图片模型地址无效")?;
    let trusted = std::env::var("MODEL_ALLOWED_ORIGINS")
        .unwrap_or_default()
        .split(',')
        .any(|allowed| allowed.trim().trim_end_matches('/') == url.origin().ascii_serialization());
    let local = match url.host() {
        Some(url::Host::Ipv4(ip)) => !crate::models::public_ip(ip.into()),
        Some(url::Host::Ipv6(ip)) => !crate::models::public_ip(ip.into()),
        Some(url::Host::Domain(host)) => {
            matches!(host, "localhost" | "host.docker.internal") || host.ends_with(".local")
        }
        _ => true,
    };
    if !trusted && (local || url.scheme() != "https") {
        return Err("当前图片服务未获准访问。请选择支持看图的 HTTPS 模型，或由管理员核实服务后配置 MODEL_ALLOWED_ORIGINS".into());
    }
    Ok(())
}

fn preflight(id: &str, sk: &Map<String, Value>, cfg: &Value) -> Result<(), String> {
    let set = &sk["config"];
    if builtin(id) && sk.get("source").and_then(Value::as_str) != Some("builtin") {
        return Err("内置技能来源冲突".into());
    }
    permission(&Value::Null, id, sk, false)?;
    match id {
        "image-understanding" if crate::photos::use_local_ocr(set) => {
            if Path::new("/usr/bin/tesseract").is_file() {
                Ok(())
            } else {
                Err(
                    "当前服务未安装本地 OCR，请使用带中英文 Tesseract 的工作台镜像或配置视觉模型"
                        .into(),
                )
            }
        }
        "image-understanding" => image_preflight(cfg, set),
        "web-search" => {
            search::provider(set)?;
            profile_from(cfg, &json!({"use_active_profile":true}), true)
                .map_err(|_| "请在模型管理中配置用于总结搜索结果的当前模型".to_owned())?;
            Ok(())
        }
        "official-account-reader" if set["fetch_title_enabled"] == false => {
            Err("联网补全标题已关闭，仅能校验链接".into())
        }
        _ => Ok(()),
    }
}

pub(super) fn inspect(
    id: &str,
    sk: &Map<String, Value>,
    cfg: &Value,
    last: Option<&(String, String, Value)>,
) -> Value {
    let set = &sk["config"];
    let mut automatic = set["auto_enabled"] == true && builtin(id);
    let usage = match id {
        "web-search" => match search::provider(set) {
            Ok("bing") => "必应 RSS · 试运行输入公开关键词，自动触发用「@本人 联网搜索 关键词」",
            _ => "Tavily · 试运行输入公开关键词，自动触发用「@本人 联网搜索 关键词」",
        },
        "official-account-reader" => {
            "可粘贴标题、来源或正文作本地摘录。@本人 加公众号链接仅尝试联网读取标题与来源"
        }
        "meme-sender" => "试运行可预览表情图。自动接话只使用本地生成图片，支持「@本人 发个表情包」",
        "image-understanding" => {
            automatic &= set["auto_analyze_image_messages"] == true
                && set["auto_analyze_chats"]
                    .as_array()
                    .is_some_and(|a| !a.is_empty());
            if crate::photos::use_local_ocr(set) {
                "本地 OCR 仅提取图片文字。「@本人 看图」需要授权本群并取得同群同发言人两分钟内唯一可读的原图，手动上传不关联发言者"
            } else {
                "视觉模型 · 「@本人 看图」需要授权本群并取得同群同发言人两分钟内唯一可读的原图，手动上传不关联发言者"
            }
        }
        _ => "仅支持手动文本试运行，不执行脚本和第三方接口",
    };
    automatic &= id == "meme-sender"
        || sk
            .get("permissions")
            .and_then(Value::as_array)
            .is_some_and(|a| {
                a.iter().any(|v| v == "send_text")
                    && (id != "image-understanding" || a.iter().any(|v| v == "read_messages"))
            });
    let current = last.filter(|(.., out)| out["_settings"] == fingerprint(sk, cfg));
    let (state, reason) = if cfg["skills"]["enabled"] == false {
        ("disabled", "技能总开关已关闭".to_owned())
    } else if sk.get("enabled") != Some(&Value::Bool(true)) || set["enabled"] == false {
        ("disabled", "技能或内部配置已关闭".to_owned())
    } else if let Err(e) = preflight(id, sk, cfg) {
        ("blocked", e)
    } else if let Some((_, status, out)) = current {
        if status == "success" {
            (
                "verified",
                match out["source"].as_str() {
                    Some("local") if out["fallback"] == true => {
                        "在线接口不可用，已验证本地表情生成"
                    }
                    Some("local") => "本地表情生成已验证",
                    Some("pasted") => "仅已验证粘贴内容解析，微信联网读取未验证",
                    Some("wechat") => "已联网取得公众号文章标题",
                    Some("ocr") => "本地 OCR 已提取图片文字，未测试视觉模型",
                    Some("vision") => "视觉模型已返回图片分析",
                    Some("remote") => "在线表情获取已验证",
                    Some("bing") => "必应 RSS 搜索与模型总结已验证",
                    Some("tavily") => "Tavily 搜索与模型总结已验证",
                    _ => "当前配置最近一次运行成功",
                }
                .to_owned(),
            )
        } else {
            (
                "failed",
                clip(
                    out["error"]
                        .as_str()
                        .unwrap_or("最近一次运行失败，请查看运行日志"),
                    120,
                ),
            )
        }
    } else {
        (
            "unverified",
            "当前配置还没有成功运行记录，请先试运行".to_owned(),
        )
    };
    json!({"state":state,"reason":reason,"automatic":automatic && !matches!(state,"disabled"|"blocked"),
        "usage":usage, "last_run_at":last.map(|t| &t.0), "last_status":last.map(|t| &t.1)})
}
