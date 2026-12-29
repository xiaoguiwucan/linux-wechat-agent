fn spoof(c: char) -> bool {
    matches!(c,'\u{200b}'..='\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2060}'..='\u{2069}'|'\u{feff}'|'\u{fffc}')
}
pub fn validate_delivery(chat: &str, text: &str, request_id: &str) -> Result<(), String> {
    if !(16..=80).contains(&request_id.len())
        || !request_id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
    {
        return Err("发送请求标识无效".into());
    }
    if chat.trim() != chat
        || chat.is_empty()
        || chat.chars().count() > 128
        || chat.chars().any(|c| c.is_control() || spoof(c))
    {
        return Err("请核对群名".into());
    }
    if text.trim() != text
        || text.is_empty()
        || text.chars().count() > 2000
        || text
            .chars()
            .any(|c| spoof(c) || (c.is_control() && c != '\n'))
    {
        return Err("请输入 1 到 2000 字的纯文本，去除首尾空格及不可见字符".into());
    }
    let compact = text
        .chars()
        .filter(|c| !c.is_whitespace() && !matches!(c, '\u{200c}' | '\u{200d}'))
        .collect::<String>()
        .to_ascii_lowercase()
        .replace('＠', "@");
    if ["@所有人", "@全体成员", "@all", "@everyone"]
        .iter()
        .any(|x| compact.contains(x))
    {
        return Err("工作台禁止全体提及".into());
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn guarded_text() {
        let id = "valid-123456789abc";
        assert!(validate_delivery("测试群", "正常\n测试", id).is_ok());
        for msg in [
            "@ ALL",
            "@ 所 有 人",
            "＠全体成员",
            "@everyone",
            " \n",
            "\u{fffc}",
            "\u{202e}",
        ] {
            assert!(validate_delivery("测试群", msg, id).is_err())
        }
        assert!(validate_delivery("测试群", "hello", "short").is_err());
    }
}
#[cfg(test)]
mod delivery_boundaries {
    use super::*;

    const VALID_CHAT: &str = "team-room";
    const VALID_TEXT: &str = "hello team";

    fn valid_id() -> String {
        "a".repeat(32)
    }

    #[test]
    fn accepts_plain_multiline_text_and_boundary_request_id_lengths() {
        let multiline = "line one\nline two\n第三行";
        let min_id = "m".repeat(16);
        let max_id = "x".repeat(80);

        assert!(
            validate_delivery(VALID_CHAT, multiline, &min_id).is_ok(),
            "plain multiline text with a 16-char request id should be accepted"
        );
        assert!(
            validate_delivery(VALID_CHAT, multiline, &max_id).is_ok(),
            "plain multiline text with an 80-char request id should be accepted"
        );
        assert!(
            validate_delivery(VALID_CHAT, VALID_TEXT, &valid_id()).is_ok(),
            "simple single-line text should be accepted"
        );
    }

    #[test]
    fn rejects_leading_or_trailing_whitespace_margins() {
        let id = valid_id();
        let bad_chats = [" team-room", "team-room ", "\tteam-room", "team-room\n"];
        let bad_texts = [
            " hello", "hello ", "\nhello", "hello\n", "\thello", "hello\t",
        ];

        for chat in bad_chats {
            assert!(
                validate_delivery(chat, VALID_TEXT, &id).is_err(),
                "chat with whitespace margin should be rejected: {:?}",
                chat
            );
        }
        for text in bad_texts {
            assert!(
                validate_delivery(VALID_CHAT, text, &id).is_err(),
                "text with whitespace margin should be rejected: {:?}",
                text
            );
        }
    }

    #[test]
    fn rejects_nul_bidi_zero_width_object_replacement_and_control_chars() {
        let id = valid_id();
        let bad_texts = [
            "hello\u{0000}world", // NUL
            "hello\u{202E}world", // RIGHT-TO-LEFT OVERRIDE
            "hello\u{202A}world", // LEFT-TO-RIGHT EMBEDDING
            "hello\u{2066}world", // LEFT-TO-RIGHT ISOLATE
            "hello\u{2069}world", // POP DIRECTIONAL ISOLATE
            "hello\u{200B}world", // ZERO WIDTH SPACE
            "hello\u{200D}world", // ZERO WIDTH JOINER
            "hello\u{FEFF}world", // ZERO WIDTH NO-BREAK SPACE / BOM
            "hello\u{FFFC}world", // OBJECT REPLACEMENT CHARACTER
            "hello\u{0007}world", // BEL control
            "hello\u{001B}world", // ESC control
            "hello\u{007F}world", // DEL control
        ];

        for text in bad_texts {
            assert!(
                validate_delivery(VALID_CHAT, text, &id).is_err(),
                "text containing forbidden character should be rejected: {:?}",
                text
            );
        }

        assert!(
            validate_delivery("team\u{0000}room", VALID_TEXT, &id).is_err(),
            "chat containing NUL should be rejected"
        );
        assert!(
            validate_delivery("team\u{202E}room", VALID_TEXT, &id).is_err(),
            "chat containing bidi override should be rejected"
        );
    }

    #[test]
    fn rejects_mass_mentions() {
        let id = valid_id();
        let bad_texts = [
            "@所有人",
            "请注意 @所有人 开会",
            "@everyone",
            "hi @everyone please read",
            "@All",
            "update for @All today",
        ];

        for text in bad_texts {
            assert!(
                validate_delivery(VALID_CHAT, text, &id).is_err(),
                "text containing a mass mention should be rejected: {:?}",
                text
            );
        }
    }

    #[test]
    fn rejects_request_id_lengths_outside_16_to_80() {
        let bad_ids = [
            String::new(),
            "a".to_string(),
            "a".repeat(15),
            "a".repeat(81),
            "a".repeat(200),
        ];

        for id in bad_ids.iter() {
            assert!(
                validate_delivery(VALID_CHAT, VALID_TEXT, id).is_err(),
                "request id of length {} should be rejected",
                id.len()
            );
        }

        assert!(validate_delivery(VALID_CHAT, VALID_TEXT, &"a".repeat(16)).is_ok());
        assert!(validate_delivery(VALID_CHAT, VALID_TEXT, &"a".repeat(80)).is_ok());
    }
}
