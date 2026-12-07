//! docx 목록 번호(numbering.xml) — num → abstractNum → lvl 을 풀고, 문서 순서대로 세어 "1.1." · "가." · "•" 같은 글자를 만든다.
//! 번호는 abstractNum 단위로 센다(같은 abstractNum 을 쓰는 num 끼리 이어진다). num 에 startOverride 가 있으면 그 num 을 처음
//! 만날 때 다시 시작한다. 얕은 수준이 올라가면 더 깊은 수준은 처음으로 돌아간다.

use std::collections::{HashMap, HashSet};

use quick_xml::events::Event;

use super::docx_styles::{read_ppr, read_rpr, FontRef, ParaProps};
use super::ooxml_package::{attr, attrs, local, xml_reader, PartResult};

const LEVELS: usize = 9;
const GANADA: [char; 14] = ['가', '나', '다', '라', '마', '바', '사', '아', '자', '차', '카', '타', '파', '하']; // i18n-ok: numFmt ganada 의 고정 출력
const CHOSUNG: [char; 14] = ['ㄱ', 'ㄴ', 'ㄷ', 'ㄹ', 'ㅁ', 'ㅂ', 'ㅅ', 'ㅇ', 'ㅈ', 'ㅊ', 'ㅋ', 'ㅌ', 'ㅍ', 'ㅎ'];

#[derive(Debug, Clone, Default)]
pub(super) struct ListLevel {
    pub start: i64,
    pub fmt: String,
    pub text: String,
    /// 수준의 들여쓰기 — 문단 서식 사슬에서 문단 스타일 뒤 · 문단 pPr 앞에 끼운다.
    pub ppr: ParaProps,
    /// 글머리 기호의 글꼴(Symbol · Wingdings 의 사설 영역 문자를 유니코드로 바꿀 때 본다)
    pub font: Option<String>,
}

#[derive(Debug, Default)]
struct NumDef {
    abstract_id: String,
    start_overrides: HashMap<usize, i64>,
}

#[derive(Debug, Default)]
pub(super) struct DocxNumbering {
    abstracts: HashMap<String, Vec<Option<ListLevel>>>,
    nums: HashMap<String, NumDef>,
    /// abstractNum 별 수준마다 마지막으로 찍은 번호(None = 아직 시작 안 함)
    counters: HashMap<String, [Option<i64>; LEVELS]>,
    restarted: HashSet<String>,
}

pub(super) fn parse_numbering(xml: &[u8]) -> PartResult<DocxNumbering> {
    let mut out = DocxNumbering::default();
    let mut reader = xml_reader(xml);
    let mut abstract_id: Option<String> = None;
    let mut level: Option<(usize, ListLevel)> = None;
    let mut num: Option<(String, NumDef)> = None;
    let mut override_level: Option<usize> = None;
    loop {
        let (e, empty) = match reader.read_event().map_err(|e| e.to_string())? {
            Event::Start(e) => (e, false),
            Event::Empty(e) => (e, true),
            Event::End(e) => {
                match e.local_name().as_ref() {
                    b"abstractNum" => abstract_id = None,
                    b"lvl" => {
                        if let (Some((ilvl, lvl)), Some(id)) = (level.take(), abstract_id.as_ref()) {
                            let levels = out.abstracts.entry(id.clone()).or_insert_with(|| vec![None; LEVELS]);
                            if ilvl < LEVELS {
                                levels[ilvl] = Some(lvl);
                            }
                        }
                    }
                    b"num" => {
                        if let Some((id, def)) = num.take() {
                            out.nums.insert(id, def);
                        }
                    }
                    b"lvlOverride" => override_level = None,
                    _ => {}
                }
                continue;
            }
            Event::Eof => return Ok(out),
            _ => continue,
        };
        let name = local(&e);
        let a = attrs(&e)?;
        let val = || attr(&a, "val").unwrap_or("").to_string();
        match name.as_slice() {
            b"abstractNum" => abstract_id = attr(&a, "abstractNumId").map(String::from),
            // num 안의 lvlOverride 가 통째로 lvl 을 다시 적는 경우는 지원하지 않는다(startOverride 만).
            b"lvl" if num.is_some() => {
                if !empty {
                    reader.read_to_end(e.name()).map_err(|e| e.to_string())?;
                }
            }
            b"lvl" => {
                let ilvl = attr(&a, "ilvl").and_then(|v| v.trim().parse().ok()).unwrap_or(0);
                level = Some((ilvl, ListLevel { fmt: "decimal".into(), ..ListLevel::default() }));
            }
            b"start" => {
                if let Some((_, lvl)) = level.as_mut() {
                    lvl.start = val().trim().parse().unwrap_or(0);
                }
            }
            b"numFmt" => {
                if let Some((_, lvl)) = level.as_mut() {
                    lvl.fmt = val();
                }
            }
            b"lvlText" => {
                if let Some((_, lvl)) = level.as_mut() {
                    lvl.text = val();
                }
            }
            b"pPr" if !empty => {
                let (ppr, _) = read_ppr(&mut reader)?;
                if let Some((_, lvl)) = level.as_mut() {
                    lvl.ppr = ppr;
                }
            }
            b"rPr" if !empty => {
                let rpr = read_rpr(&mut reader)?;
                if let (Some((_, lvl)), Some(FontRef::Name(font))) = (level.as_mut(), rpr.font_ascii) {
                    lvl.font = Some(font);
                }
            }
            b"num" => num = attr(&a, "numId").map(|id| (id.to_string(), NumDef::default())),
            b"abstractNumId" => {
                if let Some((_, def)) = num.as_mut() {
                    def.abstract_id = val();
                }
            }
            b"lvlOverride" => override_level = attr(&a, "ilvl").and_then(|v| v.trim().parse().ok()),
            b"startOverride" => {
                if let (Some((_, def)), Some(ilvl)) = (num.as_mut(), override_level) {
                    def.start_overrides.insert(ilvl, val().trim().parse().unwrap_or(0));
                }
            }
            _ => {}
        }
    }
}

impl DocxNumbering {
    pub(super) fn level(&self, num_id: &str, ilvl: usize) -> Option<&ListLevel> {
        let def = self.nums.get(num_id)?;
        self.abstracts.get(&def.abstract_id)?.get(ilvl)?.as_ref()
    }

    /// 이 문단의 번호 글자. 문서 순서대로 문단마다 **한 번만** 불러야 한다(부를 때마다 센다).
    pub(super) fn next_marker(&mut self, num_id: &str, ilvl: usize) -> Option<String> {
        let DocxNumbering { abstracts, nums, counters, restarted } = self;
        let def = nums.get(num_id)?;
        let levels = abstracts.get(&def.abstract_id)?;
        let lvl = levels.get(ilvl)?.as_ref()?;
        let start_of = |i: usize| -> i64 {
            def.start_overrides.get(&i).copied().unwrap_or_else(|| levels.get(i).and_then(|l| l.as_ref()).map_or(1, |l| l.start))
        };
        let counters = counters.entry(def.abstract_id.clone()).or_insert([None; LEVELS]);
        if !def.start_overrides.is_empty() && restarted.insert(num_id.to_string()) {
            *counters = [None; LEVELS];
        }
        counters[ilvl] = Some(counters[ilvl].map_or_else(|| start_of(ilvl), |n| n + 1));
        for deeper in counters.iter_mut().skip(ilvl + 1) {
            *deeper = None;
        }
        if lvl.fmt == "bullet" {
            return Some(lvl.text.chars().map(|c| map_symbol_char(c, lvl.font.as_deref())).collect());
        }
        let mut text = lvl.text.clone();
        for i in (0..LEVELS).rev() {
            let token = format!("%{}", i + 1);
            if !text.contains(&token) {
                continue;
            }
            let fmt = levels.get(i).and_then(|l| l.as_ref()).map_or("decimal", |l| l.fmt.as_str());
            let n = counters[i].unwrap_or_else(|| start_of(i));
            text = text.replace(&token, &format_list_number(n, fmt));
        }
        Some(text)
    }
}

fn roman(mut n: i64) -> String {
    const TABLE: [(i64, &str); 13] = [
        (1000, "m"), (900, "cm"), (500, "d"), (400, "cd"), (100, "c"), (90, "xc"), (50, "l"), (40, "xl"), (10, "x"), (9, "ix"),
        (5, "v"), (4, "iv"), (1, "i"),
    ];
    let mut out = String::new();
    for (value, s) in TABLE {
        while n >= value {
            out.push_str(s);
            n -= value;
        }
    }
    out
}

/// 번호 하나를 numFmt 로. 모르는 형식은 decimal.
pub(super) fn format_list_number(n: i64, fmt: &str) -> String {
    let positive = n >= 1;
    match fmt {
        "none" | "bullet" => String::new(),
        "decimalZero" if (0..10).contains(&n) => format!("0{n}"),
        "lowerLetter" | "upperLetter" if positive => {
            let letter = char::from(b'a' + ((n - 1) % 26) as u8);
            let s = letter.to_string().repeat(((n - 1) / 26 + 1) as usize);
            if fmt == "upperLetter" { s.to_uppercase() } else { s }
        }
        "lowerRoman" if positive => roman(n),
        "upperRoman" if positive => roman(n).to_uppercase(),
        "ganada" if positive => GANADA[((n - 1) % 14) as usize].to_string(),
        "chosung" if positive => CHOSUNG[((n - 1) % 14) as usize].to_string(),
        "decimalEnclosedCircle" if (1..=20).contains(&n) => char::from_u32(0x2460 + n as u32 - 1).map_or(n.to_string(), String::from),
        _ => n.to_string(),
    }
}

/// Wingdings 8비트 코드 → 흔한 유니코드 기호.
fn wingdings_char(byte: u32) -> Option<char> {
    Some(match byte {
        0x46 => '☞',
        0x6C => '●',
        0x6E => '■',
        0x6F => '□',
        0x71 => '❑',
        0x76 => '❖',
        0xA7 => '▪',
        0xA8 => '◻',
        0xD8 => '➢',
        0xDF => '←',
        0xE0 => '→',
        0xE1 => '↑',
        0xE2 => '↓',
        0xE8 => '➔',
        0xF0 => '⇨',
        0xFB => '✗',
        0xFC => '✓',
        0xFD => '☒',
        0xFE => '☑',
        _ => return None,
    })
}

fn symbol_font_char(byte: u32) -> Option<char> {
    match byte {
        0xB7 => Some('•'),
        0xA8 => Some('♦'),
        _ => None,
    }
}

/// 사설 영역 U+F0xx 는 기호 글꼴의 8비트 코드를 옮겨 둔 자리다.
fn symbol_byte(ch: char) -> u32 {
    let code = ch as u32;
    if (0xF000..=0xF0FF).contains(&code) { code - 0xF000 } else { code }
}

/// Symbol · Wingdings 글꼴의 글머리 기호(사설 영역 U+F0xx 또는 그 글꼴의 8비트 코드)를 흔한 유니코드 기호로.
/// 모르는 사설 영역 문자는 •(빈 네모 글자보다 낫다) — 글머리 기호에서만. 본문은 `map_symbol_text`.
pub(super) fn map_symbol_char(ch: char, font: Option<&str>) -> char {
    let private = (0xF000..=0xF0FF).contains(&(ch as u32));
    let byte = symbol_byte(ch);
    let font = font.unwrap_or("").to_ascii_lowercase();
    let mapped = if font.starts_with("wingdings") {
        wingdings_char(byte)
    } else if font == "symbol" || private {
        symbol_font_char(byte)
    } else {
        None
    };
    match mapped {
        Some(c) => c,
        None if private => '•',
        None => ch,
    }
}

/// 본문 글자: 글꼴이 Wingdings(2 · 3 은 글자 모양이 달라 빼고) · Symbol 이면 그 표로, 글꼴 정보가 없어도 U+F020~F0FF 는
/// Wingdings 로 본다(그대로 두면 어차피 깨진 글자다 — PowerPoint 가 `->` 를 Wingdings → 로 자동 고친 것이 이렇게 남는다).
/// 표에 없는 글자는 그대로 둔다 — 본문을 • 로 바꾸면 내용이 바뀐다.
pub(super) fn map_symbol_text(text: &str, font: Option<&str>) -> String {
    let font = font.unwrap_or("").to_ascii_lowercase();
    text.chars()
        .map(|ch| {
            let mapped = match font.as_str() {
                "wingdings" => wingdings_char(symbol_byte(ch)),
                "symbol" => symbol_font_char(symbol_byte(ch)),
                _ if (0xF020..=0xF0FF).contains(&(ch as u32)) => wingdings_char(symbol_byte(ch)),
                _ => None,
            };
            mapped.unwrap_or(ch)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn docx_numbering_formats() {
        assert_eq!(format_list_number(27, "lowerLetter"), "aa");
        assert_eq!(format_list_number(2, "upperLetter"), "B");
        assert_eq!(format_list_number(4, "upperRoman"), "IV");
        assert_eq!(format_list_number(9, "upperRoman"), "IX");
        assert_eq!(format_list_number(14, "upperRoman"), "XIV");
        assert_eq!(format_list_number(3, "lowerRoman"), "iii");
        let ganada: Vec<String> = (1..=3).map(|n| format_list_number(n, "ganada")).collect();
        assert_eq!(ganada, ["가", "나", "다"]);
        assert_eq!(format_list_number(1, "chosung"), "ㄱ");
        assert_eq!(format_list_number(1, "decimalEnclosedCircle"), "①");
        assert_eq!(format_list_number(21, "decimalEnclosedCircle"), "21");
        assert_eq!(format_list_number(5, "decimalZero"), "05");
        assert_eq!(format_list_number(5, "mystery"), "5");
        assert_eq!(map_symbol_char('\u{F0B7}', Some("Symbol")), '•');
        assert_eq!(map_symbol_char('§', Some("Wingdings")), '▪');
        assert_eq!(map_symbol_char('o', Some("Courier New")), 'o');
        assert_eq!(map_symbol_char('\u{F021}', None), '•', "글머리는 모르는 사설 영역 글자를 • 로");
        assert_eq!(map_symbol_text("a\u{F0E0}b", Some("Wingdings")), "a→b");
        assert_eq!(map_symbol_text("\u{F0E0}", None), "→");
        assert_eq!(map_symbol_text("\u{F021}x", Some("Calibri")), "\u{F021}x", "본문은 표에 없으면 그대로");
        assert_eq!(map_symbol_text("\u{E0}", Some("Wingdings 2")), "\u{E0}");
        assert_eq!(map_symbol_text("\u{F0B7}", Some("Symbol")), "•");
    }

    const NUMBERING_XML: &str = r#"<w:numbering xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
<w:abstractNum w:abstractNumId="0">
  <w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/><w:pPr><w:ind w:left="720" w:hanging="360"/></w:pPr></w:lvl>
  <w:lvl w:ilvl="1"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1.%2."/></w:lvl>
</w:abstractNum>
<w:abstractNum w:abstractNumId="1">
  <w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="bullet"/><w:lvlText w:val="&#xF0B7;"/><w:rPr><w:rFonts w:ascii="Symbol" w:hAnsi="Symbol"/></w:rPr></w:lvl>
</w:abstractNum>
<w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num>
<w:num w:numId="2"><w:abstractNumId w:val="0"/></w:num>
<w:num w:numId="3"><w:abstractNumId w:val="0"/><w:lvlOverride w:ilvl="0"><w:startOverride w:val="1"/></w:lvlOverride></w:num>
<w:num w:numId="4"><w:abstractNumId w:val="1"/></w:num>
</w:numbering>"#;

    #[test]
    fn docx_numbering_counts_by_abstract() {
        let mut n = parse_numbering(NUMBERING_XML.as_bytes()).unwrap();
        let seq: Vec<String> =
            [(0, "1"), (1, "1"), (1, "1"), (0, "1"), (1, "1")].iter().map(|(lvl, id)| n.next_marker(id, *lvl).unwrap()).collect();
        assert_eq!(seq, ["1.", "1.1.", "1.2.", "2.", "2.1."]);
        assert_eq!(n.next_marker("2", 0).as_deref(), Some("3."), "같은 abstractNum 의 다른 num 은 이어 센다");
        assert_eq!(n.next_marker("3", 0).as_deref(), Some("1."), "startOverride 가 있는 num 은 처음 만날 때 다시 1");
        assert_eq!(n.next_marker("3", 0).as_deref(), Some("2."));
        assert_eq!(n.next_marker("4", 0).as_deref(), Some("•"));
        assert_eq!(n.level("1", 0).unwrap().ppr.ind_first, Some(-24.0));
        assert_eq!(n.next_marker("99", 0), None);
    }
}
