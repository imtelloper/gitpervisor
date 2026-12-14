//! 세션 검색의 토큰화 — 색인과 질의가 같은 함수를 쓴다(DOCS/session-search-design.md §4.1).
//!
//! FTS5 의 trigram 은 세 글자 미만을 못 찾는데 한국어 낱말은 두 음절이 많다("서식", "훅") — 그래서 한글은 글자 바이그램으로,
//! 식별자는 통째 + 조각(`try_clone` → try · clone, `scheduleSizeResync` → schedule · size · resync)으로 직접 자른다.

fn is_hangul_syllable(c: char) -> bool {
    ('\u{AC00}'..='\u{D7A3}').contains(&c)
}

fn is_ident_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// ASCII 식별자 구간 하나 → 소문자 통째 토큰 + (`_`·camelCase 경계가 있으면) 조각 토큰.
fn push_ident_tokens(run: &str, out: &mut Vec<String>) {
    out.push(run.to_ascii_lowercase());
    let mut parts = Vec::new();
    for piece in run.split('_') {
        let mut start = 0;
        let bytes = piece.as_bytes();
        for i in 1..bytes.len() {
            if bytes[i - 1].is_ascii_lowercase() && bytes[i].is_ascii_uppercase() {
                parts.push(&piece[start..i]);
                start = i;
            }
        }
        parts.push(&piece[start..]);
    }
    parts.retain(|p| !p.is_empty());
    if parts.len() > 1 {
        out.extend(parts.iter().map(|p| p.to_ascii_lowercase()));
    }
}

fn push_hangul_tokens(run: &[char], out: &mut Vec<String>) {
    if run.len() == 1 {
        out.push(run[0].to_string());
    } else {
        out.extend(run.windows(2).map(|w| w.iter().collect::<String>()));
    }
}

pub(crate) fn search_tokens(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut ident_start: Option<usize> = None;
    let mut hangul: Vec<char> = Vec::new();
    for (i, c) in text.char_indices() {
        if is_ident_char(c) {
            ident_start.get_or_insert(i);
        } else if let Some(s) = ident_start.take() {
            push_ident_tokens(&text[s..i], &mut out);
        }
        if is_hangul_syllable(c) {
            hangul.push(c);
        } else if !hangul.is_empty() {
            push_hangul_tokens(&hangul, &mut out);
            hangul.clear();
        }
    }
    if let Some(s) = ident_start {
        push_ident_tokens(&text[s..], &mut out);
    }
    if !hangul.is_empty() {
        push_hangul_tokens(&hangul, &mut out);
    }
    out
}

/// 식별자 질의(§5) = 공백으로 가른 낱말 중 하나라도 한글 음절이 없고 `_` · 소문자 뒤 대문자 · ASCII 숫자 중 하나를 가진 질의.
/// 식별자는 넓은 본문(`keyword_tokens`)에만 있고, 자연어는 좁은 본문(`answer_tokens`)에서 찾아야 순위가 묽어지지 않는다.
// ponytail: 홀로 선 숫자("12 월")도 식별자 쪽으로 간다 — 자연어 질의가 눈에 띄게 틀리면 숫자 조건을 좁힌다
pub(crate) fn is_identifier_query(query: &str) -> bool {
    query.split_whitespace().any(|word| {
        let b = word.as_bytes();
        !word.chars().any(is_hangul_syllable)
            && (word.contains('_') || b.iter().any(u8::is_ascii_digit) || b.windows(2).any(|w| w[0].is_ascii_lowercase() && w[1].is_ascii_uppercase()))
    })
}

/// 식별자 길의 AND 단계에 쓰는 토큰 — 질의의 ASCII 낱말(한글 음절이 없는 낱말)마다 `[A-Za-z0-9_]+` 구간의 소문자 통째
/// 토큰만(조각 토큰 제외). `os error 112` 의 1위가 `#112` 만 여러 번 든 턴이던 것을 막는다.
pub(crate) fn identifier_whole_tokens(query: &str) -> Vec<String> {
    query
        .split_whitespace()
        .filter(|w| !w.chars().any(is_hangul_syllable))
        .flat_map(|w| w.split(|c: char| !is_ident_char(c)).filter(|s| !s.is_empty()).map(str::to_ascii_lowercase))
        .collect()
}

const SNIPPET_CONTEXT_CHARS: usize = 100;

/// 식별자 결과가 왜 걸렸는지 — 질의 전체(앞뒤 공백 제거)가 `text` 에 대소문자 무시로 처음 나오는 곳, 없으면 `tokens`(통째 토큰)
/// 중 가장 긴 것부터의 앞뒤 100자. 다 없으면 None. 줄바꿈은 공백으로, 잘린 쪽에는 `…`.
pub(crate) fn match_snippet(text: &str, query: &str, tokens: &[String]) -> Option<String> {
    let mut by_len: Vec<&str> = tokens.iter().map(String::as_str).filter(|t| !t.is_empty()).collect();
    by_len.sort_by_key(|t| std::cmp::Reverse(t.len()));
    let query = query.trim();
    let needles = (!query.is_empty()).then_some(query).into_iter().chain(by_len);
    let bytes = text.as_bytes();
    // 바늘은 온전한 UTF-8 이라 첫 바이트가 연속 바이트(0x80~0xBF)일 수 없다 — 바이트로 찾아도 일치 앞뒤가 글자 경계다.
    let (at, len) = needles.into_iter().find_map(|t| {
        let t = t.as_bytes();
        bytes.windows(t.len()).position(|w| w.eq_ignore_ascii_case(t)).map(|at| (at, t.len()))
    })?;
    let start = text[..at].char_indices().rev().nth(SNIPPET_CONTEXT_CHARS - 1).map_or(0, |(i, _)| i);
    let tail = at + len;
    let end = text[tail..].char_indices().nth(SNIPPET_CONTEXT_CHARS).map_or(text.len(), |(i, _)| tail + i);
    let body: String = text[start..end].chars().map(|c| if c == '\n' || c == '\r' || c == '\t' { ' ' } else { c }).collect();
    Some(format!("{}{}{}", if start > 0 { "…" } else { "" }, body, if end < text.len() { "…" } else { "" }))
}

/// 토큰들 → 따옴표로 감싸 `op`(" OR " · " AND ")로 이은 FTS5 식. 토큰은 `[a-z0-9_]`·한글뿐이라 따옴표가 섞이지 않는다.
pub(crate) fn fts_join(tokens: &[String], op: &str) -> Option<String> {
    (!tokens.is_empty()).then(|| tokens.iter().map(|t| format!("\"{t}\"")).collect::<Vec<_>>().join(op))
}

/// 질의 → FTS5 MATCH 식. 토큰은 `[a-z0-9_]`·한글뿐이라 따옴표가 섞이지 않는다. 토큰이 없으면 None(검색하지 않는다).
pub(crate) fn search_fts_query(query: &str) -> Option<String> {
    fts_join(&search_tokens(query), " OR ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_search_tokens_vectors() {
        let cases: &[(&str, &[&str])] = &[
            ("소켓이 try_clone 에서 RST", &["소켓", "켓이", "try_clone", "try", "clone", "에서", "rst"]),
            ("scheduleSizeResync", &["schedulesizeresync", "schedule", "size", "resync"]),
            ("os error 112", &["os", "error", "112"]),
            ("훅", &["훅"]),
            ("GPV_DATA_DIR=1", &["gpv_data_dir", "gpv", "data", "dir", "1"]),
            ("", &[]),
            ("…!?", &[]),
        ];
        for (input, want) in cases {
            assert_eq!(search_tokens(input), *want, "{input:?}");
        }
    }

    #[test]
    fn session_search_identifier_query_vectors() {
        for q in ["try_clone", "os error 112", "try_clone 원인", "TaskStop", "scheduleSizeResync", "v0.18.0"] {
            assert!(is_identifier_query(q), "식별자 질의여야 한다: {q:?}");
        }
        for q in ["앱 첫 화면이 2분 동안 비어 있던 원인", "CI 권한 오류", "MCP", "서식", "2분", ""] {
            assert!(!is_identifier_query(q), "자연어 질의여야 한다: {q:?}");
        }
    }

    #[test]
    fn session_search_identifier_whole_tokens_vectors() {
        let cases: &[(&str, &[&str])] = &[
            ("os error 112", &["os", "error", "112"]),
            ("try_clone 원인", &["try_clone"]),
            ("v0.18.0", &["v0", "18", "0"]),
            ("scheduleSizeResync", &["schedulesizeresync"]),
            ("서식", &[]),
        ];
        for (q, want) in cases {
            assert_eq!(identifier_whole_tokens(q), *want, "{q:?}");
        }
    }

    #[test]
    fn session_search_match_snippet_vectors() {
        let toks = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let snip = |text: &str, t: &[&str]| match_snippet(text, "", &toks(t));
        assert_eq!(snip("앞 줄\nsocket.Try_Clone 로\t고침", &["try_clone"]).as_deref(), Some("앞 줄 socket.Try_Clone 로 고침"));
        // 한글 사이에서 앞뒤 100자 — 글자 경계에서 자르고 잘린 쪽에 말줄임.
        let text = format!("{}try_clone{}", "가".repeat(150), "나".repeat(150));
        assert_eq!(snip(&text, &["try_clone"]).unwrap(), format!("…{}try_clone{}…", "가".repeat(100), "나".repeat(100)));
        // 가장 긴 토큰이 먼저, 없으면 다음 토큰.
        let text = "os 하나 error 둘 schedulesizeresync 셋";
        assert!(snip(text, &["os", "schedulesizeresync"]).unwrap().contains("schedulesizeresync"));
        assert_eq!(snip("only error here", &["missing_long", "error"]).as_deref(), Some("only error here"));
        assert_eq!(snip("nothing", &["try_clone"]), None);
        assert_eq!(snip("anything", &[]), None);
        // 질의 전체가 있으면 그 위치가 먼저 — 가장 긴 토큰("error")이 앞에 따로 있어도.
        let text = format!("error 하나 {} 끝에 OS Error 112 발생", "나".repeat(150));
        let s = match_snippet(&text, " os error 112 ", &toks(&["os", "error", "112"])).unwrap();
        assert!(s.starts_with('…') && s.contains("OS Error 112 발생"), "{s}");
        // 질의 전체가 없으면 가장 긴 토큰.
        let s = match_snippet(&text, "error 999", &toks(&["error", "999"])).unwrap();
        assert!(s.starts_with("error 하나"), "{s}");
    }

    #[test]
    fn session_search_fts_query_quotes_and_ors_tokens() {
        assert_eq!(search_fts_query("try_clone 훅").as_deref(), Some(r#""try_clone" OR "try" OR "clone" OR "훅""#));
        assert_eq!(search_fts_query("  !? "), None);
    }
}
