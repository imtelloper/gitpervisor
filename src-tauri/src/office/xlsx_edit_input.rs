//! 셀 편집의 글자 ↔ 값 — 설계 DOCS/office-viewer-design.md 「④ 수정 · 저장 › 입력 해석」.
//! 친 글자를 셀 값으로(`interpret_xlsx_input`), 저장된 값을 편집 상자의 첫 글자로(`xlsx_cell_edit_text`) 바꾼다.
//! 두 방향이 서로 왕복해야 한다 — 손대지 않고 확정한 칸이 다른 값으로 저장되면 안 된다.

use chrono::NaiveDate;

use super::xlsx_numfmt::{format_kind, format_number, iso_to_serial, XlsxFormatKind, SERIAL_MAX};

/// 엑셀 셀 글자 상한(UTF-16 단위).
pub const XLSX_CELL_TEXT_MAX: usize = 32_767;

#[derive(Debug, Clone, PartialEq)]
pub enum XlsxEditValue {
    /// 값 · 수식을 없앤다.
    Clear,
    Text(String),
    /// "=" 를 뺀 수식 원문.
    Formula(String),
    Bool(bool),
    Number(f64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum XlsxEditInputError {
    /// XML 에 쓸 수 없는 제어 문자.
    ControlChar,
    TooLong,
}

/// XML 1.0 에 못 쓰는 문자 — U+FFFE · U+FFFF 도 XML 문자가 아니라 같이 막는다(설계 표는 C0 제어 문자만 적었다).
fn xml_forbidden_char(ch: char) -> bool {
    matches!(ch, '\u{0}'..='\u{8}' | '\u{B}' | '\u{C}' | '\u{E}'..='\u{1F}' | '\u{FFFE}' | '\u{FFFF}')
}

/// 위에서부터 먼저 맞는 규칙 하나 — 설계의 표 순서 그대로다.
pub fn interpret_xlsx_input(text: &str, fmt: &str, date1904: bool) -> Result<XlsxEditValue, XlsxEditInputError> {
    if text.encode_utf16().count() > XLSX_CELL_TEXT_MAX {
        return Err(XlsxEditInputError::TooLong);
    }
    if text.chars().any(xml_forbidden_char) {
        return Err(XlsxEditInputError::ControlChar);
    }
    if text.is_empty() {
        return Ok(XlsxEditValue::Clear);
    }
    let kind = format_kind(fmt);
    if kind == XlsxFormatKind::Text {
        return Ok(XlsxEditValue::Text(text.to_string()));
    }
    // `'` 하나만 친 것은 빈 글자 칸이다(비움과 다르다 — 엑셀도 빈 글자로 남긴다). 리더에서는 둘 다 빈 칸으로 보인다.
    if let Some(rest) = text.strip_prefix('\'') {
        return Ok(XlsxEditValue::Text(rest.to_string()));
    }
    if let Some(formula) = text.strip_prefix('=').filter(|f| !f.is_empty()) {
        return Ok(XlsxEditValue::Formula(formula.to_string()));
    }
    if text.eq_ignore_ascii_case("true") {
        return Ok(XlsxEditValue::Bool(true));
    }
    if text.eq_ignore_ascii_case("false") {
        return Ok(XlsxEditValue::Bool(false));
    }
    let trimmed = text.trim();
    if let Some(n) = parse_plain_number(trimmed) {
        return Ok(XlsxEditValue::Number(n));
    }
    if kind == XlsxFormatKind::Percent {
        if let Some(n) = trimmed.strip_suffix('%').and_then(|t| parse_plain_number(t.trim_end())) {
            return Ok(XlsxEditValue::Number(n / 100.0));
        }
    }
    if matches!(kind, XlsxFormatKind::Date | XlsxFormatKind::Time | XlsxFormatKind::DateTime) {
        if let Some(serial) = parse_date_time(trimmed, date1904) {
            return Ok(XlsxEditValue::Number(serial));
        }
    }
    Ok(XlsxEditValue::Text(text.to_string()))
}

/// `-12` · `3.5` · `1e5` · `1,234.5`(쉼표는 정수부의 세 자리마다일 때만). NaN · 무한대는 숫자가 아니다.
fn parse_plain_number(s: &str) -> Option<f64> {
    let body = s.strip_prefix(['-', '+']).unwrap_or(s);
    let (mantissa, exp) = match body.find(['e', 'E']) {
        Some(at) => (&body[..at], Some(&body[at + 1..])),
        None => (body, None),
    };
    if let Some(exp) = exp {
        let digits = exp.strip_prefix(['-', '+']).unwrap_or(exp);
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
    }
    let (int, frac) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    if int.is_empty() && frac.is_empty() {
        return None;
    }
    if !frac.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if int.contains(',') {
        let mut groups = int.split(',');
        let head = groups.next().unwrap_or("");
        let head_ok = (1..=3).contains(&head.len()) && head.bytes().all(|b| b.is_ascii_digit());
        if !head_ok || !groups.all(|g| g.len() == 3 && g.bytes().all(|b| b.is_ascii_digit())) {
            return None;
        }
    } else if !int.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let n: f64 = s.replace(',', "").parse().ok()?;
    n.is_finite().then_some(n)
}

/// `YYYY-MM-DD` · `YYYY-MM-DD HH:MM[:SS]` · `HH:MM[:SS]` → 일련번호. 없는 날 · 범위 밖은 None.
fn parse_date_time(s: &str, date1904: bool) -> Option<f64> {
    let (date, time) = match s.split_once(' ') {
        Some((d, t)) => (Some(d), Some(t.trim_start())),
        None if s.contains(':') => (None, Some(s)),
        None => (Some(s), None),
    };
    let secs = match time {
        Some(t) => parse_clock(t)?,
        None => 0,
    };
    let Some(date) = date else { return Some(f64::from(secs) / 86_400.0) };
    let mut parts = date.split('-');
    let (y, m, d) = (parts.next()?, parts.next()?, parts.next()?);
    let digits = |p: &str, lens: std::ops::RangeInclusive<usize>| lens.contains(&p.len()) && p.bytes().all(|b| b.is_ascii_digit());
    if parts.next().is_some() || !digits(y, 4..=4) || !digits(m, 1..=2) || !digits(d, 1..=2) {
        return None;
    }
    let (y, m, d): (i32, u32, u32) = (y.parse().ok()?, m.parse().ok()?, d.parse().ok()?);
    NaiveDate::from_ymd_opt(y, m, d)?;
    let first = if date1904 { 1904 } else { 1900 };
    if y < first {
        return None;
    }
    let serial = iso_to_serial(&format!("{y:04}-{m:02}-{d:02}"), date1904)? + f64::from(secs) / 86_400.0;
    (0.0..=SERIAL_MAX).contains(&serial).then_some(serial)
}

/// `HH:MM[:SS]` → 하루 안의 초.
fn parse_clock(t: &str) -> Option<u32> {
    let parts: Vec<&str> = t.split(':').collect();
    if !(2..=3).contains(&parts.len()) {
        return None;
    }
    let field = |p: &str, lens: std::ops::RangeInclusive<usize>| -> Option<u32> {
        (lens.contains(&p.len()) && p.bytes().all(|b| b.is_ascii_digit())).then(|| p.parse().ok()).flatten()
    };
    let h = field(parts[0], 1..=2)?;
    let m = field(parts[1], 2..=2)?;
    let s = match parts.get(2) {
        Some(p) => field(p, 2..=2)?,
        None => 0,
    };
    (h < 24 && m < 60 && s < 60).then_some(h * 3600 + m * 60 + s)
}

/// 숫자를 편집 상자에 보일 글자로 — 15 유효숫자(엑셀이 수식 입력줄에 보이는 정밀도)로 이진수 잡음을 걷는다.
pub fn xlsx_number_edit_text(v: f64) -> String {
    let rounded: f64 = format!("{v:.14e}").parse().unwrap_or(v);
    if rounded == 0.0 {
        return "0".into();
    }
    format!("{rounded}")
}

/// 숫자 칸의 편집 원문. 날짜 · 시간 서식이면 입력 해석이 다시 받는 꼴(`2026-12-07` · `2026-12-07 13:30:00` · `13:30:00`).
pub fn xlsx_cell_edit_text(v: f64, fmt: &str, date1904: bool) -> String {
    let kind = format_kind(fmt);
    if matches!(kind, XlsxFormatKind::Date | XlsxFormatKind::Time | XlsxFormatKind::DateTime) && (0.0..=SERIAL_MAX).contains(&v) {
        let total = (v * 86_400.0).round() as i64;
        let (days, secs) = (total / 86_400, total % 86_400);
        if kind == XlsxFormatKind::Time && days == 0 {
            return format_number(v, "hh:mm:ss", date1904);
        }
        // 1900 체계의 0(1900-01-00) · 60(없는 날 1900-02-29)은 날짜 글자로 다시 칠 수 없다 — 숫자로 보인다.
        let unwritable = !date1904 && (days == 0 || days == 60);
        if !unwritable {
            let pattern = if kind == XlsxFormatKind::Date && secs == 0 { "yyyy-mm-dd" } else { "yyyy-mm-dd hh:mm:ss" };
            return format_number(v, pattern, date1904);
        }
    }
    xlsx_number_edit_text(v)
}

#[cfg(test)]
mod tests {
    use super::*;
    use XlsxEditValue::*;

    fn read(text: &str, fmt: &str) -> XlsxEditValue {
        interpret_xlsx_input(text, fmt, false).unwrap()
    }

    #[test]
    fn xlsx_edit_input_basic_rules() {
        assert_eq!(read("", "General"), Clear);
        assert_eq!(read("abc", "General"), Text("abc".into()));
        assert_eq!(read("'123", "General"), Text("123".into()));
        assert_eq!(read("'", "General"), Text(String::new()), "빈 글자 칸 — 비움과 구별된다");
        assert_ne!(read("'", "General"), Clear);
        assert_eq!(read("=SUM(A1:A3)", "General"), Formula("SUM(A1:A3)".into()));
        assert_eq!(read("=", "General"), Text("=".into()));
        assert_eq!(read("true", "General"), Bool(true));
        assert_eq!(read("FALSE", "General"), Bool(false));
        assert_eq!(read("-12", "General"), Number(-12.0));
        assert_eq!(read("3.5", "General"), Number(3.5));
        assert_eq!(read("1e5", "General"), Number(100_000.0));
        assert_eq!(read(" 42 ", "General"), Number(42.0));
        assert_eq!(read("1,234.5", "General"), Number(1234.5));
        assert_eq!(read("1,234,567", "General"), Number(1_234_567.0));
        for text in ["1,23", "1,2345", ",123", "NaN", "inf", "infinity", "-inf", "1e400", "1.2.3", "e5", "-", ".", "12abc"] {
            assert_eq!(read(text, "General"), Text(text.into()), "{text}");
        }
        assert_eq!(read(".5", "General"), Number(0.5));
    }

    #[test]
    fn xlsx_edit_input_format_dependent() {
        assert_eq!(read("12.5%", "0.0%"), Number(0.125));
        assert_eq!(read("12.5%", "General"), Text("12.5%".into()));
        assert_eq!(read("2026-12-07", "yyyy-mm-dd"), Number(46_363.0));
        assert_eq!(read("2026-12-07", "General"), Text("2026-12-07".into()));
        assert_eq!(read("2026-02-30", "yyyy-mm-dd"), Text("2026-02-30".into()));
        assert_eq!(read("2026-12-07 13:30", "yyyy-mm-dd h:mm"), Number(46_363.5625));
        assert_eq!(read("13:30:00", "h:mm:ss"), Number(0.5625));
        assert_eq!(read("13:30", "h:mm"), Number(0.5625));
        assert_eq!(read("24:00", "h:mm"), Text("24:00".into()));
        assert_eq!(interpret_xlsx_input("2026-12-07", "yyyy-mm-dd", true).unwrap(), Number(46_363.0 - 1462.0), "date1904 는 1462일 당겨진다");
        assert_eq!(read("001", "@"), Text("001".into()));
        assert_eq!(read("=A1", "@"), Text("=A1".into()));
        assert_eq!(read("TRUE", "@"), Text("TRUE".into()));
    }

    #[test]
    fn xlsx_edit_input_rejects() {
        assert_eq!(interpret_xlsx_input("a\u{1}b", "General", false), Err(XlsxEditInputError::ControlChar));
        assert_eq!(interpret_xlsx_input("a\u{FFFF}", "General", false), Err(XlsxEditInputError::ControlChar));
        assert_eq!(read("a\tb\nc\r", "General"), Text("a\tb\nc\r".into()), "탭 · 줄바꿈은 쓸 수 있다");
        assert_eq!(interpret_xlsx_input(&"x".repeat(32_768), "General", false), Err(XlsxEditInputError::TooLong));
        assert!(interpret_xlsx_input(&"x".repeat(32_767), "General", false).is_ok());
    }

    #[test]
    fn xlsx_edit_text_round_trips_through_input() {
        // 리더의 일련번호 → 글자 변환(format_number)과 입력 해석이 서로 되돌린다.
        assert_eq!(format_number(46_363.0, "yyyy-mm-dd", false), "2026-12-07");
        let cases: [(f64, &str); 9] = [
            (46_363.0, "yyyy-mm-dd"),
            (46_363.5625, "yyyy-mm-dd"),
            (46_363.5625, "yyyy-mm-dd h:mm"),
            (0.5625, "h:mm:ss"),
            (1.5, "[h]:mm:ss"),
            (61.0, "yyyy-mm-dd"),
            (1234.5, "#,##0.00"),
            (0.125, "0.0%"),
            (0.1 + 0.2, "General"),
        ];
        for (v, fmt) in cases {
            let text = xlsx_cell_edit_text(v, fmt, false);
            let back = interpret_xlsx_input(&text, fmt, false).unwrap();
            let Number(n) = back else { panic!("{v} {fmt} → {text} → {back:?}") };
            assert!((n - v).abs() < 1e-9, "{v} {fmt} → {text} → {n}");
        }
        assert_eq!(xlsx_cell_edit_text(46_363.0, "yyyy-mm-dd", false), "2026-12-07");
        assert_eq!(xlsx_cell_edit_text(46_363.5625, "yyyy-mm-dd", false), "2026-12-07 13:30:00");
        assert_eq!(xlsx_cell_edit_text(0.5625, "h:mm", false), "13:30:00");
        assert_eq!(xlsx_cell_edit_text(1234.5, "#,##0.00", false), "1234.5");
        assert_eq!(xlsx_cell_edit_text(0.1 + 0.2, "General", false), "0.3");
        assert_eq!(xlsx_cell_edit_text(60.0, "yyyy-mm-dd", false), "60", "없는 날은 숫자로");
        let in1904 = xlsx_cell_edit_text(0.0, "yyyy-mm-dd", true);
        assert_eq!(in1904, "1904-01-01");
        assert_eq!(interpret_xlsx_input(&in1904, "yyyy-mm-dd", true).unwrap(), Number(0.0));
    }
}
