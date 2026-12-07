//! 엑셀 숫자 서식 코드(ECMA-376 §18.8.31) → 화면에 보일 문자열. 설계 DOCS/office-viewer-design.md 「파싱 규칙」.
//! 셀에는 숫자만 저장되고 "1,234" · "2023-03-15" · "26%" 같은 겉모습은 서식이 만든다 — 엑셀이 보여 주는 글자와 같아야 한다.
//! 못 읽는 서식(분수 `# ?/?` 등)은 General 로 내려간다. 조건(`[>100]`)은 벗기고 무시한다(구역은 양수;음수;0 순서로만 고른다).

/// 9999-12-31 의 일련번호 — 넘으면 엑셀도 날짜로 못 그린다(#### 대신 General).
pub(super) const SERIAL_MAX: f64 = 2_958_465.0;

const MONTH_ABBR: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
const MONTH_FULL: [&str; 12] = [
    "January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December",
];
const WEEKDAY_ABBR: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const WEEKDAY_FULL: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
const WEEKDAY_KO: [&str; 7] = ["일", "월", "화", "수", "목", "금", "토"]; // i18n-ok: 서식 코드 aaa 의 고정 출력(UI 언어와 무관)
const WEEKDAY_KO_SUFFIX: &str = "요일"; // i18n-ok: 서식 코드 aaaa 의 고정 출력(UI 언어와 무관)

/// 내장 서식 id → 서식 코드. 14·22 는 지역 설정마다 달라서 `yyyy-mm-dd` 로 고정한다(설계 문서).
pub fn builtin_format(id: u32) -> Option<&'static str> {
    Some(match id {
        0 => "General",
        1 => "0",
        2 => "0.00",
        3 => "#,##0",
        4 => "#,##0.00",
        9 => "0%",
        10 => "0.00%",
        11 => "0.00E+00",
        14 => "yyyy-mm-dd",
        15 => "d-mmm-yy",
        16 => "d-mmm",
        17 => "mmm-yy",
        18 => "h:mm AM/PM",
        19 => "h:mm:ss AM/PM",
        20 => "h:mm",
        21 => "h:mm:ss",
        22 => "yyyy-mm-dd h:mm",
        37 => "#,##0 ;(#,##0)",
        38 => "#,##0 ;[Red](#,##0)",
        39 => "#,##0.00;(#,##0.00)",
        40 => "#,##0.00;[Red](#,##0.00)",
        45 => "mm:ss",
        46 => "[h]:mm:ss",
        47 => "mmss.0",
        48 => "##0.0E+0",
        49 => "@",
        _ => return None,
    })
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum TimeUnit {
    Hour,
    Minute,
    Second,
}

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Lit(String),
    /// `0` `#` `?`
    Digit(char),
    Point,
    Comma,
    Percent,
    /// 따옴표 밖의 `/` — 숫자 구역에서 자릿수와 같이 나오면 분수(미지원)다.
    Slash,
    Exp { plus: bool },
    /// `@`
    Text,
    General,
    Year(usize),
    /// `m` 줄 — 앞뒤를 보고 분(Minute)으로 바뀔 수 있다.
    Month(usize),
    Minute(usize),
    Day(usize),
    Hour(usize),
    Second(usize),
    /// `ss.0` 의 소수 초 자릿수
    SubSec(usize),
    AmPm { am: String, pm: String },
    /// `aaa`(한 글자) · `aaaa`(요일)
    DayKo(usize),
    Elapsed(TimeUnit, usize),
}

/// `;` 로 구역을 가른다 — 따옴표 · 대괄호 · `\x` · `_x` · `*x` 안의 `;` 는 글자다.
fn split_sections(fmt: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let (mut start, mut in_quote, mut in_bracket, mut escape) = (0, false, false, false);
    for (i, ch) in fmt.char_indices() {
        if escape {
            escape = false;
            continue;
        }
        match ch {
            '"' if !in_bracket => in_quote = !in_quote,
            _ if in_quote => {}
            '\\' | '_' | '*' if !in_bracket => escape = true,
            '[' => in_bracket = true,
            ']' => in_bracket = false,
            ';' if !in_bracket => {
                out.push(&fmt[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(&fmt[start..]);
    out
}

fn bracket_token(content: &str) -> Option<Tok> {
    if let Some(currency) = content.strip_prefix('$') {
        // `[$₩-412]` → "₩", `[$-409]` → 없음(로캘 표시만)
        let symbol = currency.split('-').next().unwrap_or("");
        return (!symbol.is_empty()).then(|| Tok::Lit(symbol.to_string()));
    }
    let lower = content.to_ascii_lowercase();
    let first = lower.chars().next()?;
    if !lower.chars().all(|c| c == first) {
        return None; // [Red] · [>100] · [DBNum1] · [Color10] … 전부 벗긴다
    }
    let unit = match first {
        'h' => TimeUnit::Hour,
        'm' => TimeUnit::Minute,
        's' => TimeUnit::Second,
        _ => return None,
    };
    Some(Tok::Elapsed(unit, lower.len()))
}

fn starts_with_ci(chars: &[char], at: usize, word: &str) -> bool {
    let w: Vec<char> = word.chars().collect();
    chars.len() >= at + w.len() && chars[at..at + w.len()].iter().zip(&w).all(|(a, b)| a.eq_ignore_ascii_case(b))
}

fn run_len(chars: &[char], at: usize, lower: char) -> usize {
    chars[at..].iter().take_while(|c| c.to_ascii_lowercase() == lower).count()
}

fn tokenize(section: &str) -> Vec<Tok> {
    let chars: Vec<char> = section.chars().collect();
    let mut toks = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let mut step = 1;
        match c {
            '"' => {
                let end = chars[i + 1..].iter().position(|&x| x == '"').map_or(chars.len(), |p| i + 1 + p);
                toks.push(Tok::Lit(chars[i + 1..end].iter().collect()));
                step = end + 1 - i;
            }
            '\\' => {
                if let Some(&next) = chars.get(i + 1) {
                    toks.push(Tok::Lit(next.to_string()));
                }
                step = 2;
            }
            // `_x` = x 너비만큼의 공백, `*x` = 칸 채우기(고정 폭이 없는 화면에선 의미가 없다)
            '_' => {
                toks.push(Tok::Lit(" ".into()));
                step = 2;
            }
            '*' => step = 2,
            '[' => {
                let end = chars[i + 1..].iter().position(|&x| x == ']').map_or(chars.len(), |p| i + 1 + p);
                let content: String = chars[i + 1..end.min(chars.len())].iter().collect();
                toks.extend(bracket_token(&content));
                step = end + 1 - i;
            }
            '0' | '#' | '?' => toks.push(Tok::Digit(c)),
            '.' => toks.push(Tok::Point),
            ',' => toks.push(Tok::Comma),
            '%' => toks.push(Tok::Percent),
            '/' => toks.push(Tok::Slash),
            '@' => toks.push(Tok::Text),
            'E' | 'e' if matches!(chars.get(i + 1), Some('+') | Some('-')) => {
                toks.push(Tok::Exp { plus: chars[i + 1] == '+' });
                step = 2;
            }
            'G' | 'g' if starts_with_ci(&chars, i, "general") => {
                toks.push(Tok::General);
                step = 7;
            }
            'A' | 'a' if starts_with_ci(&chars, i, "am/pm") => {
                toks.push(Tok::AmPm { am: "AM".into(), pm: "PM".into() });
                step = 5;
            }
            'A' | 'a' if starts_with_ci(&chars, i, "a/p") => {
                toks.push(Tok::AmPm { am: c.to_string(), pm: chars[i + 2].to_string() });
                step = 3;
            }
            'A' | 'a' if run_len(&chars, i, 'a') >= 3 => {
                step = run_len(&chars, i, 'a');
                toks.push(Tok::DayKo(step));
            }
            'Y' | 'y' | 'M' | 'm' | 'D' | 'd' | 'H' | 'h' | 'S' | 's' => {
                let lower = c.to_ascii_lowercase();
                step = run_len(&chars, i, lower);
                toks.push(match lower {
                    'y' => Tok::Year(step),
                    'm' => Tok::Month(step),
                    'd' => Tok::Day(step),
                    'h' => Tok::Hour(step),
                    _ => Tok::Second(step),
                });
            }
            _ => toks.push(Tok::Lit(c.to_string())),
        }
        i += step;
    }
    toks
}

fn is_date_tok(t: &Tok) -> bool {
    matches!(
        t,
        Tok::Year(_)
            | Tok::Month(_)
            | Tok::Minute(_)
            | Tok::Day(_)
            | Tok::Hour(_)
            | Tok::Second(_)
            | Tok::AmPm { .. }
            | Tok::DayKo(_)
            | Tok::Elapsed(..)
    )
}

/// 날짜 구역 다듬기: `m`/`mm` 은 시 바로 뒤나 초 바로 앞이면 분, `.0` 은 소수 초.
fn resolve_date_tokens(toks: Vec<Tok>) -> Vec<Tok> {
    let date_positions: Vec<usize> = (0..toks.len()).filter(|&i| is_date_tok(&toks[i])).collect();
    let mut out = toks.clone();
    for (k, &i) in date_positions.iter().enumerate() {
        let Tok::Month(n) = toks[i] else { continue };
        if n > 2 {
            continue;
        }
        let after_hour = k > 0 && matches!(toks[date_positions[k - 1]], Tok::Hour(_) | Tok::Elapsed(TimeUnit::Hour, _));
        let before_second =
            date_positions.get(k + 1).is_some_and(|&j| matches!(toks[j], Tok::Second(_) | Tok::Elapsed(TimeUnit::Second, _)));
        if after_hour || before_second {
            out[i] = Tok::Minute(n);
        }
    }
    let mut merged = Vec::with_capacity(out.len());
    let mut i = 0;
    while i < out.len() {
        if out[i] == Tok::Point {
            let zeros = out[i + 1..].iter().take_while(|t| **t == Tok::Digit('0')).count();
            if zeros > 0 {
                merged.push(Tok::SubSec(zeros));
                i += 1 + zeros;
                continue;
            }
        }
        merged.push(out[i].clone());
        i += 1;
    }
    merged
}

fn parse_section(section: &str) -> (Vec<Tok>, bool) {
    let toks = tokenize(section);
    if toks.iter().any(is_date_tok) {
        (resolve_date_tokens(toks), true)
    } else {
        (toks, false)
    }
}

pub fn format_number(value: f64, fmt: &str, date1904: bool) -> String {
    if !value.is_finite() {
        return value.to_string();
    }
    if fmt.trim().is_empty() {
        return format_general(value);
    }
    let parsed: Vec<(Vec<Tok>, bool)> = split_sections(fmt).into_iter().map(parse_section).collect();
    let numeric: Vec<&(Vec<Tok>, bool)> = parsed.iter().filter(|(t, _)| !t.contains(&Tok::Text)).take(3).collect();
    // 음수 구역이 따로 있으면 절댓값을 찍는다 — 부호는 구역의 글자("-" · 괄호)가 정한다.
    let (section, auto_minus) = match (numeric.len(), value) {
        (0, _) => return format_general(value),
        (1, v) => (numeric[0], v < 0.0),
        (2, v) => (if v < 0.0 { numeric[1] } else { numeric[0] }, false),
        (_, v) if v > 0.0 => (numeric[0], false),
        (_, v) if v < 0.0 => (numeric[1], false),
        _ => (numeric[2], false),
    };
    let (toks, is_date) = section;
    if *is_date {
        return format_datetime(value, toks, date1904).unwrap_or_else(|| format_general(value));
    }
    if toks.contains(&Tok::General) {
        let general = format_general(if auto_minus { value } else { value.abs() });
        return toks.iter().map(|t| if *t == Tok::General { general.clone() } else { literal_text(t) }).collect();
    }
    match format_numeric(value.abs(), toks) {
        // 0 으로 반올림된 음수에는 부호를 붙이지 않는다(-0.00 이 아니라 0.00)
        Some(s) if auto_minus && s.chars().any(|c| c.is_ascii_digit() && c != '0') => format!("-{s}"),
        Some(s) => s,
        None => format_general(value),
    }
}

/// 글자 셀에 서식의 글자 구역(4번째, 또는 `@` 가 든 구역)을 입힌다. 글자 구역이 없으면 그대로.
pub fn format_text(text: &str, fmt: &str) -> String {
    let sections = split_sections(fmt);
    let parsed: Vec<Vec<Tok>> = sections.iter().map(|s| tokenize(s)).collect();
    let text_section = if parsed.len() >= 4 { parsed.get(3) } else { parsed.iter().find(|t| t.contains(&Tok::Text)) };
    let Some(toks) = text_section else { return text.to_string() };
    toks.iter().map(|t| if *t == Tok::Text { text.to_string() } else { literal_text(t) }).collect()
}

/// 칸 서식의 종류 — 셀 편집이 친 글자를 숫자 · 날짜 · 글자 중 무엇으로 받을지 가른다(설계 「④ 입력 해석」).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum XlsxFormatKind {
    General,
    Number,
    Percent,
    /// `@` 한 구역뿐인 서식 — 친 글자를 그대로 글자로 받는다.
    Text,
    Date,
    Time,
    DateTime,
}

/// 양수 구역(첫 구역)으로 가른다 — 엑셀도 입력을 해석할 때 첫 구역의 모양을 본다.
pub fn format_kind(fmt: &str) -> XlsxFormatKind {
    let sections = split_sections(fmt);
    let (toks, is_date) = parse_section(sections[0]);
    if sections.len() == 1 && toks.contains(&Tok::Text) {
        return XlsxFormatKind::Text;
    }
    if is_date {
        let has_date = toks.iter().any(|t| matches!(t, Tok::Year(_) | Tok::Month(_) | Tok::Day(_) | Tok::DayKo(_)));
        let has_time = toks.iter().any(|t| {
            matches!(t, Tok::Hour(_) | Tok::Minute(_) | Tok::Second(_) | Tok::SubSec(_) | Tok::AmPm { .. } | Tok::Elapsed(..))
        });
        return match (has_date, has_time) {
            (true, true) => XlsxFormatKind::DateTime,
            (false, true) => XlsxFormatKind::Time,
            _ => XlsxFormatKind::Date,
        };
    }
    if toks.contains(&Tok::Percent) {
        return XlsxFormatKind::Percent;
    }
    if toks.is_empty() || toks.contains(&Tok::General) {
        return XlsxFormatKind::General;
    }
    XlsxFormatKind::Number
}

/// 숫자·날짜가 아닌 자리에서 토큰이 그대로 보일 글자.
fn literal_text(t: &Tok) -> String {
    match t {
        Tok::Lit(s) => s.clone(),
        Tok::Slash => "/".into(),
        Tok::Point => ".".into(),
        Tok::Comma => ",".into(),
        Tok::Percent => "%".into(),
        Tok::Digit(c) => c.to_string(),
        _ => String::new(),
    }
}

/// v ≥ 0 의 15 유효숫자(엑셀이 저장값을 읽는 정밀도) — (숫자들, 10의 지수). 값 = d0.d1d2… × 10^exp.
/// 이진수 잡음(0.1+0.2 = 0.30000000000000004)을 여기서 걷어낸다.
fn sig15(v: f64) -> (Vec<u8>, i32) {
    let s = format!("{v:.14e}");
    let (mantissa, exp) = s.split_once('e').unwrap_or((&s, "0"));
    let digits = mantissa.bytes().filter(u8::is_ascii_digit).map(|b| b - b'0').collect();
    (digits, exp.parse().unwrap_or(0))
}

/// v ≥ 0 을 소수 `frac` 자리에서 반올림(0.5 는 올림 — 엑셀 방식, Rust 의 짝수 반올림과 다르다).
/// 돌려주는 정수부는 앞자리 0 이 없고, 값이 0 이면 "0".
fn round_decimal(v: f64, frac: usize) -> (String, String) {
    let (digits, exp) = sig15(v);
    let point = exp + 1;
    let lead = (-point).max(0) as usize;
    let mut d: Vec<u8> = std::iter::repeat_n(0, lead).chain(digits).collect();
    let mut point = (point + lead as i32) as usize;
    let keep = point + frac;
    if d.len() <= keep {
        d.resize(keep + 1, 0);
    }
    let round_up = d[keep] >= 5;
    d.truncate(keep);
    if round_up {
        let mut i = keep;
        loop {
            if i == 0 {
                d.insert(0, 1);
                point += 1;
                break;
            }
            i -= 1;
            if d[i] == 9 {
                d[i] = 0;
            } else {
                d[i] += 1;
                break;
            }
        }
    }
    let to_str = |xs: &[u8]| xs.iter().map(|x| char::from(b'0' + x)).collect::<String>();
    let int = to_str(&d[..point]);
    let int = int.trim_start_matches('0');
    (if int.is_empty() { "0".into() } else { int.to_string() }, to_str(&d[point..]))
}

fn join_decimal(int: &str, frac: &str) -> String {
    let frac = frac.trim_end_matches('0');
    if frac.is_empty() { int.to_string() } else { format!("{int}.{frac}") }
}

/// General: 기본 열 너비(11글자)에 맞춰 유효숫자를 줄이고, 너무 크거나 작으면 지수 표기(유효숫자 6).
fn format_general(v: f64) -> String {
    if v == 0.0 {
        return "0".into();
    }
    let sign = if v < 0.0 { "-" } else { "" };
    let a = v.abs();
    let (digits, e) = sig15(a);
    let sig = digits.iter().rposition(|&d| d != 0).map_or(1, |p| p + 1);
    let decimal_fits = e >= -9 && (e > -5 || sig as i32 + (-e - 1) <= 9);
    if e >= 11 || !decimal_fits {
        let (mut int, mut frac) = round_decimal(a / 10f64.powi(e), 5);
        let mut e = e;
        if int.len() > 1 {
            e += 1;
            (int, frac) = round_decimal(a / 10f64.powi(e), 5);
        }
        let exp_sign = if e < 0 { '-' } else { '+' };
        return format!("{sign}{}E{exp_sign}{:02}", join_decimal(&int, &frac), e.abs());
    }
    let (int, frac) = round_decimal(a, (9 - e.max(0)).max(0) as usize);
    format!("{sign}{}", join_decimal(&int, &frac))
}

/// 숫자 구역(날짜 아님) — v ≥ 0. None 이면 이 서식을 못 읽는다(→ General).
fn format_numeric(v: f64, toks: &[Tok]) -> Option<String> {
    let exp_at = toks.iter().position(|t| matches!(t, Tok::Exp { .. }));
    let mantissa_end = exp_at.unwrap_or(toks.len());
    let point_at = toks[..mantissa_end].iter().position(|t| *t == Tok::Point);
    let int_end = point_at.unwrap_or(mantissa_end);
    let is_digit = |i: usize| matches!(toks.get(i), Some(Tok::Digit(_)));
    let has_digits = toks.iter().any(|t| matches!(t, Tok::Digit(_)));
    if has_digits && toks.contains(&Tok::Slash) {
        return None; // 분수
    }

    let int_slots: Vec<usize> = (0..int_end).filter(|&i| is_digit(i)).collect();
    let frac_slots: Vec<usize> = point_at.map_or(vec![], |p| (p + 1..mantissa_end).filter(|&i| is_digit(i)).collect());
    let exp_slots: Vec<usize> = exp_at.map_or(vec![], |e| (e + 1..toks.len()).filter(|&i| is_digit(i)).collect());

    // 쉼표: 정수 자릿수 사이면 천 단위 구분, 자릿수 바로 뒤에서 자릿수 없이 끝나면 1000 으로 나누기.
    let (mut grouping, mut scale) = (false, 0i32);
    for i in (0..mantissa_end).filter(|&i| toks[i] == Tok::Comma) {
        let prev = (0..i).rev().find(|&j| toks[j] != Tok::Comma);
        let next = (i + 1..mantissa_end).find(|&j| toks[j] != Tok::Comma);
        if !prev.is_some_and(is_digit) {
            continue;
        }
        if next.is_some_and(is_digit) && i < int_end {
            grouping = true;
        } else if !next.is_some_and(is_digit) {
            scale += 1;
        }
    }
    let percents = toks.iter().filter(|t| **t == Tok::Percent).count() as i32;
    let value = v * 100f64.powi(percents) / 1000f64.powi(scale);

    let frac_n = frac_slots.len();
    let (int_str, frac_str, exp_str) = if let Some(e_at) = exp_at {
        let Tok::Exp { plus } = toks[e_at] else { unreachable!() };
        let n = int_slots.len().max(1) as i32;
        let engineering = n > 1 && int_slots.iter().any(|&i| toks[i] == Tok::Digit('#'));
        let pick = |e: i32| if engineering { e.div_euclid(n) * n } else { e - (n - 1) };
        let mut exp = if value == 0.0 { 0 } else { pick(sig15(value).1) };
        let (mut int, mut frac) = round_decimal(value / 10f64.powi(exp), frac_n);
        if value != 0.0 && int.len() as i32 > n {
            exp = pick(exp + n);
            (int, frac) = round_decimal(value / 10f64.powi(exp), frac_n);
        }
        let sign = if exp < 0 { "-" } else if plus { "+" } else { "" };
        let digits = format!("{:0width$}", exp.abs(), width = exp_slots.len());
        (int, frac, Some(format!("E{sign}{digits}")))
    } else {
        let (int, frac) = round_decimal(value, frac_n);
        (int, frac, None)
    };

    // 정수 자릿수: 오른쪽부터 채우고, 남은 숫자는 맨 왼쪽 자릿수가 다 받는다.
    let mut int_digits: Vec<char> = if int_str == "0" { vec![] } else { int_str.chars().collect() };
    let mut slot_text: Vec<String> = vec![String::new(); toks.len()];
    let mut emitted = 0usize;
    let emit = |buf: &mut Vec<char>, d: char, emitted: &mut usize| {
        if grouping && *emitted > 0 && *emitted % 3 == 0 {
            buf.push(',');
        }
        buf.push(d);
        *emitted += 1;
    };
    for (k, &ti) in int_slots.iter().enumerate().rev() {
        let mut buf = Vec::new();
        let take = if k == 0 { int_digits.len() } else { int_digits.len().min(1) };
        if take == 0 {
            match toks[ti] {
                Tok::Digit('0') => emit(&mut buf, '0', &mut emitted),
                Tok::Digit('?') => buf.push(' '),
                _ => {}
            }
        }
        for _ in 0..take {
            let d = int_digits.pop().unwrap_or('0');
            emit(&mut buf, d, &mut emitted);
        }
        slot_text[ti] = buf.iter().rev().collect();
    }
    // 소수 자릿수: 끝의 0 은 `#` 이면 지우고 `?` 이면 공백
    let mut frac_chars: Vec<String> = frac_str.chars().map(String::from).collect();
    for (k, &ti) in frac_slots.iter().enumerate().rev() {
        if frac_chars[k] != "0" {
            break;
        }
        match toks[ti] {
            Tok::Digit('#') => frac_chars[k].clear(),
            Tok::Digit('?') => frac_chars[k] = " ".into(),
            _ => break,
        }
    }
    for (k, &ti) in frac_slots.iter().enumerate() {
        slot_text[ti] = std::mem::take(&mut frac_chars[k]);
    }
    if let (Some(&first), Some(digits)) = (exp_slots.first(), exp_str.as_ref()) {
        slot_text[first] = digits.trim_start_matches(['E', '+', '-']).to_string();
    }

    let mut out = String::new();
    for (i, t) in toks.iter().enumerate() {
        match t {
            Tok::Digit(_) => out.push_str(&slot_text[i]),
            Tok::Point if Some(i) == point_at => {
                if int_slots.is_empty() && int_str != "0" {
                    out.push_str(&int_str); // `.00` 처럼 정수 자릿수가 없어도 정수부는 보여 준다
                }
                out.push('.');
            }
            Tok::Exp { .. } => {
                let e = exp_str.as_deref().unwrap_or("E");
                out.push_str(&e[..e.len() - e.trim_start_matches(['E', '+', '-']).len()]);
            }
            Tok::Comma => {}
            other => out.push_str(&literal_text(other)),
        }
    }
    Some(out)
}

// ───────────────────────── 날짜 ─────────────────────────

/// 그레고리력 → 1970-01-01 기준 일수(Howard Hinnant 의 days_from_civil).
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = m as i64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

/// 일련번호의 날짜 부분 → (년, 월, 일, 요일 0=일요일).
/// 1900 체계는 로터스 1-2-3 호환으로 없는 날 1900-02-29(60)가 있다 — 60 앞은 하루씩 당겨지고, 0 은 1900-01-00.
fn serial_date(days: i64, date1904: bool) -> (i64, u32, u32, usize) {
    if date1904 {
        let (y, m, d) = civil_from_days(days_from_civil(1904, 1, 1) + days);
        return (y, m, d, (days + 5).rem_euclid(7) as usize);
    }
    let weekday = (days + 6).rem_euclid(7) as usize;
    let (y, m, d) = match days {
        0 => (1900, 1, 0),
        60 => (1900, 2, 29),
        1..=59 => civil_from_days(days_from_civil(1899, 12, 31) + days),
        _ => civil_from_days(days_from_civil(1899, 12, 30) + days),
    };
    (y, m, d, weekday)
}

/// `t="d"` 셀의 ISO 8601 날짜(`2023-03-15T12:00:00Z`) → 일련번호.
pub fn iso_to_serial(iso: &str, date1904: bool) -> Option<f64> {
    let iso = iso.trim().trim_end_matches('Z');
    let (date, time) = iso.split_once('T').unwrap_or((iso, ""));
    let mut parts = date.split('-');
    let y: i64 = parts.next()?.parse().ok()?;
    let m: u32 = parts.next()?.parse().ok()?;
    let d: u32 = parts.next()?.parse().ok()?;
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    let mut days = days_from_civil(y, m, d);
    if date1904 {
        days -= days_from_civil(1904, 1, 1);
    } else {
        days -= days_from_civil(1899, 12, 30);
        if days <= 60 {
            days -= 1; // 없는 날 1900-02-29 앞은 하루 당긴다(serial_date 와 대칭)
        }
    }
    let mut secs = 0.0;
    if !time.is_empty() {
        let mut t = time.split(':');
        let h: f64 = t.next()?.parse().ok()?;
        let mi: f64 = t.next().unwrap_or("0").parse().ok()?;
        let s: f64 = t.next().unwrap_or("0").parse().ok()?;
        secs = h * 3600.0 + mi * 60.0 + s;
    }
    Some(days as f64 + secs / 86_400.0)
}

fn format_datetime(value: f64, toks: &[Tok], date1904: bool) -> Option<String> {
    if !(0.0..=SERIAL_MAX).contains(&value) {
        return None;
    }
    let sub_digits = toks.iter().filter_map(|t| if let Tok::SubSec(n) = t { Some(*n) } else { None }).max().unwrap_or(0).min(3);
    let unit = 10i64.pow(sub_digits as u32);
    // 보이는 정밀도(초 또는 소수 초)로 반올림해야 0.99999999 가 23:59:60 이 아니라 다음 날 0:00 이 된다.
    let total = (value * 86_400.0 * unit as f64).round() as i64;
    let per_day = 86_400 * unit;
    let (days, rem) = (total / per_day, total % per_day);
    let (secs_of_day, sub) = (rem / unit, rem % unit);
    let (hour, minute, second) = (secs_of_day / 3600, secs_of_day % 3600 / 60, secs_of_day % 60);
    let total_secs = total / unit;
    let (y, mo, d, weekday) = serial_date(days, date1904);
    let twelve = toks.iter().any(|t| matches!(t, Tok::AmPm { .. }));
    let shown_hour = if twelve { (hour + 11) % 12 + 1 } else { hour };
    let pad = |n: i64, width: usize| format!("{n:0width$}");

    let mut out = String::new();
    for t in toks {
        let piece = match t {
            Tok::Year(n) if *n <= 2 => pad(y.rem_euclid(100), 2),
            Tok::Year(_) => pad(y, 4),
            Tok::Month(1) => mo.to_string(),
            Tok::Month(2) => pad(mo as i64, 2),
            Tok::Month(3) => MONTH_ABBR[mo as usize - 1].into(),
            Tok::Month(4) => MONTH_FULL[mo as usize - 1].into(),
            Tok::Month(_) => MONTH_FULL[mo as usize - 1][..1].into(),
            Tok::Minute(1) => minute.to_string(),
            Tok::Minute(_) => pad(minute, 2),
            Tok::Day(1) => d.to_string(),
            Tok::Day(2) => pad(d as i64, 2),
            Tok::Day(3) => WEEKDAY_ABBR[weekday].into(),
            Tok::Day(_) => WEEKDAY_FULL[weekday].into(),
            Tok::Hour(1) => shown_hour.to_string(),
            Tok::Hour(_) => pad(shown_hour, 2),
            Tok::Second(1) => second.to_string(),
            Tok::Second(_) => pad(second, 2),
            Tok::SubSec(n) => format!(".{}", &pad(sub, sub_digits)[..(*n).min(sub_digits)]),
            Tok::AmPm { am, pm } => if hour < 12 { am.clone() } else { pm.clone() },
            Tok::DayKo(3) => WEEKDAY_KO[weekday].into(),
            Tok::DayKo(_) => format!("{}{WEEKDAY_KO_SUFFIX}", WEEKDAY_KO[weekday]),
            Tok::Elapsed(TimeUnit::Hour, n) => pad(total_secs / 3600, *n),
            Tok::Elapsed(TimeUnit::Minute, n) => pad(total_secs / 60, *n),
            Tok::Elapsed(TimeUnit::Second, n) => pad(total_secs, *n),
            other => literal_text(other),
        };
        out.push_str(&piece);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(v: f64, fmt: &str) -> String {
        format_number(v, fmt, false)
    }

    #[test]
    fn xlsx_numfmt_general() {
        assert_eq!(f(3.0, "General"), "3");
        assert_eq!(f(1234.5, "General"), "1234.5");
        assert_eq!(f(0.1 + 0.2, "General"), "0.3");
        assert_eq!(f(3.14159265358979, "General"), "3.141592654");
        assert_eq!(f(123456789012.0, "General"), "1.23457E+11");
        assert_eq!(f(-0.5, "General"), "-0.5");
        assert_eq!(f(0.0, "General"), "0");
        assert_eq!(f(0.00001, "General"), "0.00001");
        assert_eq!(f(0.0000123456, "General"), "1.23456E-05");
        assert_eq!(f(12345678901.0, "General"), "12345678901");
    }

    #[test]
    fn xlsx_numfmt_numbers() {
        assert_eq!(f(1234.567, "0.00"), "1234.57");
        assert_eq!(f(1234567.0, "#,##0"), "1,234,567");
        assert_eq!(f(-1234.5, "#,##0.00"), "-1,234.50");
        assert_eq!(f(0.256, "0%"), "26%");
        assert_eq!(f(0.256, "0.0%"), "25.6%");
        assert_eq!(f(-5.0, "#,##0;[Red]-#,##0"), "-5");
        assert_eq!(f(-1234.0, "#,##0_);(#,##0)"), "(1,234)");
        assert_eq!(f(1234.0, "#,##0_);(#,##0)"), "1,234 ");
        assert_eq!(f(12345.0, "0.00E+00"), "1.23E+04");
        assert_eq!(f(1234567.0, "#,##0,"), "1,235");
        assert_eq!(f(1234.0, "\"₩\"#,##0"), "₩1,234");
        assert_eq!(f(1234.0, "[$₩-412]#,##0"), "₩1,234");
        assert_eq!(f(0.125, "0.00"), "0.13", "엑셀은 0.5 를 올린다");
        assert_eq!(f(0.0, "#,##0"), "0");
        assert_eq!(f(0.5, "#.00"), ".50");
        assert_eq!(f(-0.001, "0.00"), "0.00");
        assert_eq!(f(12345.0, "##0.0E+0"), "12.3E+3");
        assert_eq!(f(5.0, "0;-0;\"zero\""), "5");
        assert_eq!(f(0.0, "0;-0;\"zero\""), "zero");
        assert_eq!(f(1.5, "0.0 \\k\\g"), "1.5 kg");
        assert_eq!(f(12.0, "*-0"), "12");
        assert_eq!(f(150.0, "[>100]0.0;0"), "150.0");
        // 분수는 미지원 → General
        assert_eq!(f(1.5, "# ?/?"), "1.5");
    }

    #[test]
    fn xlsx_numfmt_text_section() {
        assert_eq!(f(12.0, "@"), "12", "숫자에 @ 만 있으면 General");
        assert_eq!(format_text("abc", "@"), "abc");
        assert_eq!(format_text("abc", "0;-0;0;\"pre \"@"), "pre abc");
        assert_eq!(format_text("abc", "0.00"), "abc");
    }

    #[test]
    fn xlsx_numfmt_dates() {
        assert_eq!(f(45000.0, "yyyy-mm-dd"), "2023-03-15");
        assert_eq!(f(61.0, "yyyy-mm-dd"), "1900-03-01");
        assert_eq!(f(59.0, "yyyy-mm-dd"), "1900-02-28");
        assert_eq!(f(45000.0, builtin_format(14).unwrap()), "2023-03-15");
        assert_eq!(f(45000.0, "[$-409]mmm d, yyyy"), "Mar 15, 2023");
        assert_eq!(f(45000.0, "yyyy\"년\" m\"월\" d\"일\""), "2023년 3월 15일");
        assert_eq!(f(45000.0, "aaaa"), "수요일");
        assert_eq!(f(45000.0, "aaa"), "수");
        assert_eq!(f(45000.0, "dddd"), "Wednesday");
        assert_eq!(f(45000.0, "ddd mmmm"), "Wed March");
        assert_eq!(format_number(0.0, "yyyy-mm-dd", true), "1904-01-01");
        assert_eq!(f(-1.0, "yyyy-mm-dd"), "-1", "음수 날짜는 General");
    }

    #[test]
    fn xlsx_numfmt_times() {
        assert_eq!(f(0.5, "h:mm"), "12:00");
        assert_eq!(f(0.75, "h:mm AM/PM"), "6:00 PM");
        assert_eq!(f(0.25, "h:mm A/P"), "6:00 A");
        assert_eq!(f(45000.5, "yyyy-mm-dd hh:mm:ss"), "2023-03-15 12:00:00");
        assert_eq!(f(1.5, "[h]:mm"), "36:00");
        assert_eq!(f(90.0 / 86400.0, "mm:ss"), "01:30");
        assert_eq!(f(90.3 / 86400.0, "mm:ss.0"), "01:30.3");
        assert_eq!(f(90.3 / 86400.0, builtin_format(47).unwrap()), "0130.3");
        assert_eq!(f(0.99999999, "h:mm:ss"), "0:00:00", "반올림이 다음 날로 넘어간다");
    }

    #[test]
    fn xlsx_numfmt_format_kind() {
        use XlsxFormatKind::*;
        let cases = [
            ("General", General),
            ("", General),
            ("0.00", Number),
            ("#,##0;[Red]-#,##0", Number),
            ("0%", Percent),
            ("0.00%", Percent),
            ("@", Text),
            ("0;-0;0;@", Number),
            ("yyyy-mm-dd", Date),
            ("d-mmm-yy", Date),
            ("h:mm", Time),
            ("[h]:mm:ss", Time),
            ("mm:ss", Time),
            ("yyyy-mm-dd h:mm", DateTime),
            ("[$-409]mmm d, yyyy", Date),
        ];
        for (fmt, want) in cases {
            assert_eq!(format_kind(fmt), want, "{fmt}");
        }
    }

    #[test]
    fn xlsx_numfmt_iso_dates() {
        assert_eq!(iso_to_serial("2023-03-15T12:00:00Z", false), Some(45000.5));
        assert_eq!(iso_to_serial("1900-02-28", false), Some(59.0));
        assert_eq!(iso_to_serial("1904-01-02", true), Some(1.0));
        assert_eq!(iso_to_serial("garbage", false), None);
    }
}
