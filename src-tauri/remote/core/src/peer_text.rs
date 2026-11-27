//! 상대가 준 문구를 보이기 전에 정리한다(설계서 §8.3 `HostNotice.detail`, §8.5 `label`).
//!
//! 정리한 결과도 텍스트로만 렌더한다 — 이 함수는 HTML 을 막아 주지 않는다.

/// `HostNotice.detail` 에 쓰는 길이.
pub const PEER_TEXT_MAX_CHARS: usize = 200;

/// 화면에서 글자 순서를 뒤집거나 줄을 가르는 문자 — U+202E 하나로 "exe.txt" 가 "txt.exe" 로 보인다.
fn is_bidi_or_line_control(c: char) -> bool {
    matches!(c, '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{2028}' | '\u{2029}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

/// 제어 문자·양방향 제어 문자를 지우고 `max_chars` 글자로 자른다.
pub fn sanitize_peer_text(text: &str, max_chars: usize) -> String {
    text.chars().filter(|c| !c.is_control() && !is_bidi_or_line_control(*c)).take(max_chars).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn control_and_bidi_characters_are_removed() {
        assert_eq!(sanitize_peer_text("h264_nvenc\r\n\t→ libx264\u{0}\u{1b}[31m\u{7f}\u{85}", 100), "h264_nvenc→ libx264[31m");
        assert_eq!(sanitize_peer_text("invoice\u{202E}txt.exe", 100), "invoicetxt.exe");
        assert_eq!(sanitize_peer_text("a\u{202A}b\u{202B}c\u{202C}d\u{202D}e\u{2066}f\u{2067}g\u{2068}h\u{2069}i\u{200E}j\u{200F}k\u{061C}l\u{2028}m\u{2029}n", 100), "abcdefghijklmn");
        // 평범한 글자는 건드리지 않는다
        assert_eq!(sanitize_peer_text("거실 PC (2층) – 한글 ✓", 100), "거실 PC (2층) – 한글 ✓");
    }

    #[test]
    fn text_is_cut_to_the_character_limit() {
        assert_eq!(sanitize_peer_text(&"가".repeat(500), PEER_TEXT_MAX_CHARS).chars().count(), PEER_TEXT_MAX_CHARS);
        // 지운 문자는 길이에 치지 않는다
        assert_eq!(sanitize_peer_text("\u{202E}\n\nabcdef", 3), "abc");
        assert_eq!(sanitize_peer_text("abc", 0), "");
    }
}
