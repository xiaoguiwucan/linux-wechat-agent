use super::*;
use blake2::{digest::consts::U8, Blake2b, Digest};
use regex::Regex;
use std::sync::LazyLock;

static WORDS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[A-Za-z0-9_@.\-]+|[一-鿿]+").unwrap());
static TAGS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<[^>]+>").unwrap());
static ENTITY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"&(lt|gt|quot|apos|nbsp|amp|#[xX][a-fA-F0-9]+|#[0-9]+);").unwrap()
});

fn unescape(input: &str) -> std::borrow::Cow<'_, str> {
    ENTITY.replace_all(input, |caps: &regex::Captures| {
        let c = match &caps[1] {
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "nbsp" => Some(' '),
            "amp" => Some('&'),
            "apos" => Some('\''),
            n => if n.starts_with("#x") || n.starts_with("#X") {
                u32::from_str_radix(&n[2..], 16).ok()
            } else {
                n[1..].parse().ok()
            }
            .and_then(char::from_u32),
        };
        c.map(|c| c.to_string())
            .unwrap_or_else(|| caps[0].to_string())
    })
}
fn clean(s: &str) -> String {
    unescape(s)
        .split(|c: char| c.is_whitespace() || c == '\0')
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}
fn child<'a, 'b>(node: roxmltree::Node<'a, 'b>, tag: &str) -> Option<roxmltree::Node<'a, 'b>> {
    node.children().find(|n| n.has_tag_name(tag))
}
fn tag_text(n: roxmltree::Node, tag: &str) -> String {
    clean(child(n, tag).and_then(|c| c.text()).unwrap_or(""))
}
fn rich(s: &str, details: bool) -> String {
    if !s.contains('<') || !s.contains('>') {
        return clean(s);
    }
    if let Ok(doc) = roxmltree::Document::parse(s.trim()) {
        if let Some(n) = doc.descendants().find(|n| n.has_tag_name("appmsg")) {
            let title = tag_text(n, "title");
            let des = tag_text(n, "des");
            let src = tag_text(n, "sourcedisplayname");
            let mut fields = vec![];
            if details {
                if !title.is_empty() {
                    fields.push(title);
                } else if !des.is_empty() {
                    fields.push(des.clone());
                }
                if !src.is_empty() {
                    fields.push(format!("来源 {src}"));
                }
                if !des.is_empty() && !fields.contains(&des) {
                    fields.push(des);
                }
                if let Some(refer) = child(n, "refermsg") {
                    let sender = [tag_text(refer, "displayname"), tag_text(refer, "chatusr")]
                        .into_iter()
                        .find(|s| !s.is_empty())
                        .unwrap_or_else(|| "对方".into());
                    let quote = rich(&tag_text(refer, "content"), false);
                    if !quote.is_empty() {
                        fields.push(format!("引用 {sender}: {quote}"));
                    }
                }
            } else {
                let ext = child(n, "appattach")
                    .map(|node| tag_text(node, "fileext"))
                    .unwrap_or_default();
                for part in [title, des, src, ext, tag_text(n, "appname")] {
                    if !part.is_empty() && !fields.contains(&part) {
                        fields.push(part);
                    }
                }
            }
            if !fields.is_empty() {
                return fields.join(if details { "；" } else { " " });
            }
        }
    }
    clean(&TAGS.replace_all(&unescape(s), " "))
        .chars()
        .take(500)
        .collect()
}
pub(super) fn parse(content: &str, kind: &str, source: &str) -> (String, String) {
    let (sender, body) = content
        .split_once(':')
        .filter(|(sender, _)| {
            !sender.is_empty()
                && sender
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_-@.".contains(&b))
        })
        .and_then(|(sender, body)| {
            let body = body.strip_prefix('\n').or_else(|| {
                ["<?xml", "<msg", "<sysmsg", "<voipmsg"]
                    .iter()
                    .any(|tag| body.starts_with(tag))
                    .then_some(body)
            })?;
            Some((sender, if body.is_empty() { content } else { body }))
        })
        .unwrap_or(("", content));
    let text = match kind {
        "text" => clean(body),
        "image" => "[图片]".into(),
        "video" => "[视频]".into(),
        "sticker" => "[表情]".into(),
        "voice" => "[语音]".into(),
        "system" => {
            let t = clean(body);
            if t.is_empty() {
                "[系统消息]".into()
            } else {
                t
            }
        }
        "link_or_file" => {
            let t = rich(body, true);
            if t.is_empty() {
                "[链接/文件]".into()
            } else {
                t
            }
        }
        other => {
            let t = rich(body, false);
            if t.is_empty() {
                format!("[{other}]")
            } else {
                t
            }
        }
    };
    let text = if text.is_empty() {
        rich(source, false)
    } else {
        text
    };
    (sender.into(), clean(&text).chars().take(3000).collect())
}
pub(super) fn terms(s: &str) -> Vec<String> {
    let mut out = vec![];
    let lower = s.to_lowercase();
    for token in WORDS.find_iter(&lower).map(|m| m.as_str()) {
        if token.is_ascii() {
            if token.len() > 1 {
                out.push(token.into());
            }
        } else {
            let chars = token.chars().collect::<Vec<_>>();
            for n in 1..=3 {
                out.extend(chars.windows(n).map(|a| a.iter().collect::<String>()));
            }
        }
    }
    out
}

// Keep the historical feature hashing byte-for-byte compatible: an 8-byte
// BLAKE2b output is distinct from truncating a 64-byte BLAKE2b digest.
pub(super) fn vector(terms: &[String], dim: usize) -> (Vec<f64>, f64) {
    let mut counts = HashMap::new();
    let mut order = vec![];
    for t in terms {
        let count = counts.entry(t).or_insert(0u32);
        *count += 1;
        if *count == 1 {
            order.push(t);
        }
    }
    let mut vec = vec![0.; dim];
    for term in order {
        let hash = u64::from_le_bytes(Blake2b::<U8>::digest(term.as_bytes()).into());
        let sign = if hash & 256 != 0 { -1. } else { 1. };
        let weight = (1. + f64::from(counts[term]).ln_1p())
            * (1. + term.chars().count().min(8) as f64 * 0.03);
        vec[(hash % dim as u64) as usize] += sign * weight;
    }
    let norm = vec.iter().map(|x| x * x).sum::<f64>().sqrt();
    if norm > 0. {
        for x in &mut vec {
            *x /= norm;
        }
    }
    (vec, norm)
}
pub(super) fn pack(vec: &[f64]) -> Vec<u8> {
    vec.iter().flat_map(|n| (*n as f32).to_le_bytes()).collect()
}
pub(super) fn chunk_hash(previous: &str, content: &str) -> String {
    let mut hash = sha2::Sha256::new();
    for part in [previous, content] {
        hash.update(part.as_bytes());
        hash.update([31u8]);
    }
    format!("{:x}", hash.finalize())
}
