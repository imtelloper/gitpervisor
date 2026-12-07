//! docx 서식 속성(`w:pPr` · `w:rPr` · 표 속성)을 읽고 styles.xml 의 상속 사슬을 담는다. 설계 DOCS/office-viewer-design.md 「② Word 보기」.
//! 속성은 전부 Option 이다 — "이 단계가 정하지 않았다"와 "끄라고 했다"(`<w:b w:val="0"/>`)를 갈라야 상속이 맞는다.

use std::collections::HashMap;

use quick_xml::events::Event;
use quick_xml::Reader;

use super::docx::{DocxAlign, DocxBorder, DocxBorderLine, DocxPage, DocxVAlign, DOCX_DEFAULT_PAGE};
use super::ooxml_package::{attr, attrs, local, parse_f64, xml_reader, PartResult};

pub(super) fn twips_px(twips: f64) -> f64 {
    (twips / 15.0).round()
}

/// `<w:b/>` 는 켬, `w:val` 이 0 · false · off 면 끔.
fn on_off(a: &[(String, String)]) -> bool {
    !matches!(attr(a, "val"), Some("0" | "false" | "off"))
}

/// "FF0000" → "#ff0000". `auto` · 잘못된 값은 None.
pub(super) fn hex_color(v: &str) -> Option<String> {
    (v.len() == 6 && v.bytes().all(|b| b.is_ascii_hexdigit())).then(|| format!("#{}", v.to_ascii_lowercase()))
}

/// 형광펜은 색 이름으로 저장된다(ST_HighlightColor).
fn highlight_color(name: &str) -> Option<String> {
    let hex = match name {
        "yellow" => "ffff00",
        "green" => "00ff00",
        "cyan" => "00ffff",
        "magenta" => "ff00ff",
        "blue" => "0000ff",
        "red" => "ff0000",
        "darkBlue" => "000080",
        "darkCyan" => "008080",
        "darkGreen" => "008000",
        "darkMagenta" => "800080",
        "darkRed" => "800000",
        "darkYellow" => "808000",
        "darkGray" => "808080",
        "lightGray" => "c0c0c0",
        "black" => "000000",
        "white" => "ffffff",
        _ => return None, // none
    };
    Some(format!("#{hex}"))
}

fn set<T: Clone>(dst: &mut Option<T>, src: &Option<T>) {
    if src.is_some() {
        dst.clone_from(src);
    }
}

fn skip(reader: &mut Reader<&[u8]>, e: &quick_xml::events::BytesStart) -> PartResult<()> {
    reader.read_to_end(e.name()).map(|_| ()).map_err(|e| e.to_string())
}

// ───────────────────────── 글자 속성 ─────────────────────────

#[derive(Debug, Clone, PartialEq)]
pub(super) enum FontRef {
    Name(String),
    /// `asciiTheme="minorHAnsi"` 같은 테마 글꼴 이름
    Theme(String),
}

#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct RunProps {
    pub bold: Option<bool>,
    pub italic: Option<bool>,
    pub underline: Option<bool>,
    pub strike: Option<bool>,
    pub caps: Option<bool>,
    pub vanish: Option<bool>,
    /// 빈 문자열 = auto(색 없음)로 되돌림
    pub color: Option<String>,
    pub highlight: Option<String>,
    pub shade: Option<String>,
    pub size_pt: Option<f64>,
    pub font_ascii: Option<FontRef>,
    pub font_ea: Option<FontRef>,
    /// "super" · "sub" · ""(기준선)
    pub vert_align: Option<String>,
    /// 글자 스타일(rStyle) — run 의 rPr 에만 온다
    pub style: Option<String>,
}

impl RunProps {
    pub(super) fn overlay(&mut self, o: &RunProps) {
        set(&mut self.bold, &o.bold);
        set(&mut self.italic, &o.italic);
        set(&mut self.underline, &o.underline);
        set(&mut self.strike, &o.strike);
        set(&mut self.caps, &o.caps);
        set(&mut self.vanish, &o.vanish);
        set(&mut self.color, &o.color);
        set(&mut self.highlight, &o.highlight);
        set(&mut self.shade, &o.shade);
        set(&mut self.size_pt, &o.size_pt);
        set(&mut self.font_ascii, &o.font_ascii);
        set(&mut self.font_ea, &o.font_ea);
        set(&mut self.vert_align, &o.vert_align);
        set(&mut self.style, &o.style);
    }
}

/// `<w:rPr>` 여는 태그 뒤 ~ 닫는 태그. 바뀌기 전 서식(`w:rPrChange`)은 버린다.
pub(super) fn read_rpr(reader: &mut Reader<&[u8]>) -> PartResult<RunProps> {
    let mut p = RunProps::default();
    let mut depth = 1;
    loop {
        let (e, empty) = match reader.read_event().map_err(|e| e.to_string())? {
            Event::Start(e) => (e, false),
            Event::Empty(e) => (e, true),
            Event::End(_) => {
                depth -= 1;
                if depth == 0 {
                    return Ok(p);
                }
                continue;
            }
            Event::Eof => return Err("unexpected end of XML inside <w:rPr>".into()),
            _ => continue,
        };
        let name = local(&e);
        if name == b"rPrChange" {
            if !empty {
                skip(reader, &e)?;
            }
            continue;
        }
        if !empty {
            depth += 1;
        }
        let a = attrs(&e)?;
        match name.as_slice() {
            b"b" => p.bold = Some(on_off(&a)),
            b"i" => p.italic = Some(on_off(&a)),
            b"strike" | b"dstrike" => p.strike = Some(on_off(&a)),
            b"caps" => p.caps = Some(on_off(&a)),
            b"vanish" => p.vanish = Some(on_off(&a)),
            b"u" => p.underline = Some(!matches!(attr(&a, "val"), Some("none" | "0" | "false" | "off"))),
            b"color" => p.color = attr(&a, "val").map(|v| hex_color(v).unwrap_or_default()),
            b"highlight" => p.highlight = attr(&a, "val").map(|v| highlight_color(v).unwrap_or_default()),
            b"shd" => p.shade = attr(&a, "fill").map(|v| hex_color(v).unwrap_or_default()),
            b"sz" => p.size_pt = attr(&a, "val").map(|v| parse_f64(v, "w:sz")).transpose()?.map(|half| half / 2.0),
            b"rFonts" => {
                // 같은 단계에 테마 글꼴과 이름이 같이 있으면 테마가 이긴다(Word 동작).
                if let Some(t) = attr(&a, "asciiTheme") {
                    p.font_ascii = Some(FontRef::Theme(t.to_string()));
                } else if let Some(n) = attr(&a, "ascii") {
                    p.font_ascii = Some(FontRef::Name(n.to_string()));
                }
                if let Some(t) = attr(&a, "eastAsiaTheme") {
                    p.font_ea = Some(FontRef::Theme(t.to_string()));
                } else if let Some(n) = attr(&a, "eastAsia") {
                    p.font_ea = Some(FontRef::Name(n.to_string()));
                }
            }
            b"vertAlign" => {
                p.vert_align = attr(&a, "val").map(|v| {
                    match v {
                        "superscript" => "super",
                        "subscript" => "sub",
                        _ => "",
                    }
                    .to_string()
                })
            }
            b"rStyle" => p.style = attr(&a, "val").map(String::from),
            _ => {}
        }
    }
}

// ───────────────────────── 문단 속성 ─────────────────────────

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum LineSpacing {
    /// lineRule auto — 240 = 1배
    Multiple(f64),
    /// exact · atLeast — px
    Px(f64),
}

#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct ParaProps {
    pub align: Option<DocxAlign>,
    pub ind_left: Option<f64>,
    pub ind_right: Option<f64>,
    /// 내어쓰기(hanging)는 음수
    pub ind_first: Option<f64>,
    pub space_before: Option<f64>,
    pub space_after: Option<f64>,
    pub line: Option<LineSpacing>,
    /// 0~8 = 제목 수준, 9 = 본문
    pub outline: Option<u8>,
    pub num_id: Option<String>,
    pub ilvl: Option<usize>,
    pub shade: Option<String>,
    pub border_top: Option<Option<DocxBorder>>,
    pub border_bottom: Option<Option<DocxBorder>>,
    pub page_break_before: Option<bool>,
    /// pStyle — 문단의 pPr 에만 온다
    pub style: Option<String>,
}

impl ParaProps {
    pub(super) fn overlay(&mut self, o: &ParaProps) {
        set(&mut self.align, &o.align);
        set(&mut self.ind_left, &o.ind_left);
        set(&mut self.ind_right, &o.ind_right);
        set(&mut self.ind_first, &o.ind_first);
        set(&mut self.space_before, &o.space_before);
        set(&mut self.space_after, &o.space_after);
        set(&mut self.line, &o.line);
        set(&mut self.outline, &o.outline);
        set(&mut self.num_id, &o.num_id);
        set(&mut self.ilvl, &o.ilvl);
        set(&mut self.shade, &o.shade);
        set(&mut self.border_top, &o.border_top);
        set(&mut self.border_bottom, &o.border_bottom);
        set(&mut self.page_break_before, &o.page_break_before);
        set(&mut self.style, &o.style);
    }
}

fn twips_attr(a: &[(String, String)], keys: &[&str], what: &str) -> PartResult<Option<f64>> {
    keys.iter().find_map(|k| attr(a, k)).map(|v| parse_f64(v, what).map(twips_px)).transpose()
}

/// `w:top` 같은 테두리 요소 → None 이면 "선 없음"(nil · none).
pub(super) fn border_of(a: &[(String, String)]) -> PartResult<Option<DocxBorder>> {
    let line = match attr(a, "val").unwrap_or("single") {
        "nil" | "none" => return Ok(None),
        "double" | "triple" | "thinThickSmallGap" | "thickThinSmallGap" | "thinThickMediumGap" | "thickThinMediumGap" => {
            DocxBorderLine::Double
        }
        "dotted" => DocxBorderLine::Dotted,
        "dashed" | "dashSmallGap" | "dotDash" | "dotDotDash" | "dashDotStroked" => DocxBorderLine::Dashed,
        _ => DocxBorderLine::Solid,
    };
    // w:sz 는 1/8 pt → px = sz/8 × 96/72 = sz/6
    let eighths = attr(a, "sz").map(|v| parse_f64(v, "border w:sz")).transpose()?.unwrap_or(4.0);
    Ok(Some(DocxBorder {
        color: attr(a, "color").and_then(hex_color).unwrap_or_else(|| "#000000".into()),
        width: (eighths / 6.0).round().max(1.0),
        line,
    }))
}

/// `<w:pPr>` 여는 태그 뒤 ~ 닫는 태그. 문단 안의 sectPr(앞 구역의 끝)도 돌려준다. 문단 기호 서식(rPr)·바뀌기 전 서식은 버린다.
pub(super) fn read_ppr(reader: &mut Reader<&[u8]>) -> PartResult<(ParaProps, Option<DocxSection>)> {
    let mut p = ParaProps::default();
    let mut page = None;
    let mut depth = 1;
    loop {
        let (e, empty) = match reader.read_event().map_err(|e| e.to_string())? {
            Event::Start(e) => (e, false),
            Event::Empty(e) => (e, true),
            Event::End(_) => {
                depth -= 1;
                if depth == 0 {
                    return Ok((p, page));
                }
                continue;
            }
            Event::Eof => return Err("unexpected end of XML inside <w:pPr>".into()),
            _ => continue,
        };
        let name = local(&e);
        match name.as_slice() {
            b"rPr" | b"pPrChange" if !empty => {
                skip(reader, &e)?;
                continue;
            }
            b"sectPr" if !empty => {
                page = Some(read_sect_pr(reader)?);
                continue;
            }
            _ => {}
        }
        if !empty {
            depth += 1;
        }
        let a = attrs(&e)?;
        // numPr 의 ilvl · numId, pBdr 의 top · bottom 은 pPr 안에서 다른 뜻으로 겹치지 않아 부모를 따로 보지 않는다.
        match name.as_slice() {
            b"pStyle" => p.style = attr(&a, "val").map(String::from),
            b"jc" => {
                p.align = attr(&a, "val").and_then(|v| match v {
                    "left" | "start" => Some(DocxAlign::Left),
                    "center" => Some(DocxAlign::Center),
                    "right" | "end" => Some(DocxAlign::Right),
                    "both" | "distribute" | "justify" => Some(DocxAlign::Justify),
                    _ => None,
                })
            }
            b"ind" => {
                set(&mut p.ind_left, &twips_attr(&a, &["left", "start"], "w:ind left")?);
                set(&mut p.ind_right, &twips_attr(&a, &["right", "end"], "w:ind right")?);
                if let Some(h) = twips_attr(&a, &["hanging"], "w:ind hanging")? {
                    p.ind_first = Some(-h);
                } else if let Some(f) = twips_attr(&a, &["firstLine"], "w:ind firstLine")? {
                    p.ind_first = Some(f);
                }
            }
            b"spacing" => {
                set(&mut p.space_before, &twips_attr(&a, &["before"], "w:spacing before")?);
                set(&mut p.space_after, &twips_attr(&a, &["after"], "w:spacing after")?);
                if let Some(line) = attr(&a, "line").map(|v| parse_f64(v, "w:spacing line")).transpose()? {
                    p.line = Some(match attr(&a, "lineRule") {
                        Some("exact" | "atLeast") => LineSpacing::Px(twips_px(line)),
                        _ => LineSpacing::Multiple(line / 240.0),
                    });
                }
            }
            b"outlineLvl" => {
                p.outline = attr(&a, "val").and_then(|v| v.trim().parse().ok());
            }
            b"ilvl" => p.ilvl = attr(&a, "val").and_then(|v| v.trim().parse().ok()),
            b"numId" => p.num_id = attr(&a, "val").map(String::from),
            b"shd" => p.shade = attr(&a, "fill").map(|v| hex_color(v).unwrap_or_default()),
            b"top" => p.border_top = Some(border_of(&a)?),
            b"bottom" => p.border_bottom = Some(border_of(&a)?),
            b"pageBreakBefore" => p.page_break_before = Some(on_off(&a)),
            _ => {}
        }
    }
}

/// 구역 하나 — 쪽 크기와 default 머리글 · 바닥글의 r:id.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct DocxSection {
    pub page: DocxPage,
    pub header: Option<String>,
    pub footer: Option<String>,
}

/// `<w:sectPr>` 여는 태그 뒤 ~ 닫는 태그 → 쪽 폭 · 여백 · 머리글/바닥글 참조.
pub(super) fn read_sect_pr(reader: &mut Reader<&[u8]>) -> PartResult<DocxSection> {
    let mut page = DOCX_DEFAULT_PAGE;
    let (mut header, mut footer) = (None, None);
    let mut depth = 1;
    loop {
        let (e, empty) = match reader.read_event().map_err(|e| e.to_string())? {
            Event::Start(e) => (e, false),
            Event::Empty(e) => (e, true),
            Event::End(_) => {
                depth -= 1;
                if depth == 0 {
                    return Ok(DocxSection { page, header, footer });
                }
                continue;
            }
            Event::Eof => return Err("unexpected end of XML inside <w:sectPr>".into()),
            _ => continue,
        };
        if !empty {
            depth += 1;
        }
        let a = attrs(&e)?;
        match e.local_name().as_ref() {
            // first · even 은 쪽마다 다른 머리글이라 한 번만 그리는 화면에서는 default 만 쓴다.
            b"headerReference" if attr(&a, "type").unwrap_or("default") == "default" => header = attr(&a, "id").map(String::from),
            b"footerReference" if attr(&a, "type").unwrap_or("default") == "default" => footer = attr(&a, "id").map(String::from),
            b"pgSz" => {
                if let Some(w) = twips_attr(&a, &["w"], "pgSz w")? {
                    page.width = w;
                }
            }
            b"pgMar" => {
                // 여백은 음수(본문이 머리글과 겹침)도 올 수 있다 — 폭으로만 쓴다.
                let side = |keys: &[&str], what: &str| twips_attr(&a, keys, what).map(|v| v.map(f64::abs));
                if let Some(v) = side(&["top"], "pgMar top")? {
                    page.margin_top = v;
                }
                if let Some(v) = side(&["right", "end"], "pgMar right")? {
                    page.margin_right = v;
                }
                if let Some(v) = side(&["bottom"], "pgMar bottom")? {
                    page.margin_bottom = v;
                }
                if let Some(v) = side(&["left", "start"], "pgMar left")? {
                    page.margin_left = v;
                }
            }
            _ => {}
        }
    }
}

// ───────────────────────── 표 속성 ─────────────────────────

#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct BorderSet {
    pub top: Option<Option<DocxBorder>>,
    pub left: Option<Option<DocxBorder>>,
    pub bottom: Option<Option<DocxBorder>>,
    pub right: Option<Option<DocxBorder>>,
    pub inside_h: Option<Option<DocxBorder>>,
    pub inside_v: Option<Option<DocxBorder>>,
}

impl BorderSet {
    pub(super) fn overlay(&mut self, o: &BorderSet) {
        set(&mut self.top, &o.top);
        set(&mut self.left, &o.left);
        set(&mut self.bottom, &o.bottom);
        set(&mut self.right, &o.right);
        set(&mut self.inside_h, &o.inside_h);
        set(&mut self.inside_v, &o.inside_v);
    }
}

/// `tblBorders` · `tcBorders` 여는 태그 뒤 ~ 닫는 태그.
fn read_borders(reader: &mut Reader<&[u8]>) -> PartResult<BorderSet> {
    let mut b = BorderSet::default();
    let mut depth = 1;
    loop {
        let (e, empty) = match reader.read_event().map_err(|e| e.to_string())? {
            Event::Start(e) => (e, false),
            Event::Empty(e) => (e, true),
            Event::End(_) => {
                depth -= 1;
                if depth == 0 {
                    return Ok(b);
                }
                continue;
            }
            Event::Eof => return Err("unexpected end of XML inside borders".into()),
            _ => continue,
        };
        if !empty {
            depth += 1;
        }
        let a = attrs(&e)?;
        let slot = match e.local_name().as_ref() {
            b"top" => &mut b.top,
            b"left" | b"start" => &mut b.left,
            b"bottom" => &mut b.bottom,
            b"right" | b"end" => &mut b.right,
            b"insideH" => &mut b.inside_h,
            b"insideV" => &mut b.inside_v,
            _ => continue, // 대각선(tl2br · tr2bl)
        };
        *slot = Some(border_of(&a)?);
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct TblLook {
    pub first_row: bool,
    pub band_h: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct TblPr {
    pub style: Option<String>,
    pub align: Option<DocxAlign>,
    pub borders: BorderSet,
    pub look: TblLook,
}

/// `<w:tblPr>` 여는 태그 뒤 ~ 닫는 태그. 칸 여백(tblCellMar)의 top · left 를 테두리로 오인하지 않게 통째로 건너뛴다.
pub(super) fn read_tbl_pr(reader: &mut Reader<&[u8]>) -> PartResult<TblPr> {
    let mut p = TblPr::default();
    let mut depth = 1;
    loop {
        let (e, empty) = match reader.read_event().map_err(|e| e.to_string())? {
            Event::Start(e) => (e, false),
            Event::Empty(e) => (e, true),
            Event::End(_) => {
                depth -= 1;
                if depth == 0 {
                    return Ok(p);
                }
                continue;
            }
            Event::Eof => return Err("unexpected end of XML inside <w:tblPr>".into()),
            _ => continue,
        };
        match (e.local_name().as_ref(), empty) {
            (b"tblBorders", false) => {
                p.borders = read_borders(reader)?;
                continue;
            }
            (b"tblCellMar" | b"tblPrChange", false) => {
                skip(reader, &e)?;
                continue;
            }
            (_, false) => depth += 1,
            _ => {}
        }
        let a = attrs(&e)?;
        match e.local_name().as_ref() {
            b"tblStyle" => p.style = attr(&a, "val").map(String::from),
            b"jc" => {
                p.align = attr(&a, "val").and_then(|v| match v {
                    "center" => Some(DocxAlign::Center),
                    "right" | "end" => Some(DocxAlign::Right),
                    "left" | "start" => Some(DocxAlign::Left),
                    _ => None,
                })
            }
            b"tblLook" => {
                // 옛 형식은 비트 묶음 val(0x0020 firstRow · 0x0200 noHBand), 새 형식은 속성 하나씩.
                let bits = attr(&a, "val").and_then(|v| u32::from_str_radix(v, 16).ok()).unwrap_or(0);
                let flag = |key: &str, bit: u32| attr(&a, key).map_or(bits & bit != 0, |v| matches!(v, "1" | "true" | "on"));
                p.look = TblLook { first_row: flag("firstRow", 0x0020), band_h: !flag("noHBand", 0x0200) };
            }
            _ => {}
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct TcPr {
    pub span: u32,
    /// Some(true) = restart, Some(false) = 위 칸에 이어짐
    pub vmerge: Option<bool>,
    pub bg: Option<String>,
    pub v_align: Option<DocxVAlign>,
    pub borders: BorderSet,
}

/// `<w:tcPr>` 여는 태그 뒤 ~ 닫는 태그. 칸 여백(tcMar)은 건너뛴다.
pub(super) fn read_tc_pr(reader: &mut Reader<&[u8]>) -> PartResult<TcPr> {
    let mut p = TcPr { span: 1, ..TcPr::default() };
    let mut depth = 1;
    loop {
        let (e, empty) = match reader.read_event().map_err(|e| e.to_string())? {
            Event::Start(e) => (e, false),
            Event::Empty(e) => (e, true),
            Event::End(_) => {
                depth -= 1;
                if depth == 0 {
                    return Ok(p);
                }
                continue;
            }
            Event::Eof => return Err("unexpected end of XML inside <w:tcPr>".into()),
            _ => continue,
        };
        match (e.local_name().as_ref(), empty) {
            (b"tcBorders", false) => {
                p.borders = read_borders(reader)?;
                continue;
            }
            (b"tcMar" | b"tcPrChange", false) => {
                skip(reader, &e)?;
                continue;
            }
            (_, false) => depth += 1,
            _ => {}
        }
        let a = attrs(&e)?;
        match e.local_name().as_ref() {
            b"gridSpan" => p.span = attr(&a, "val").and_then(|v| v.trim().parse().ok()).unwrap_or(1).max(1),
            b"vMerge" => p.vmerge = Some(attr(&a, "val") == Some("restart")),
            b"shd" => p.bg = attr(&a, "fill").and_then(hex_color),
            b"vAlign" => {
                p.v_align = attr(&a, "val").and_then(|v| match v {
                    "top" => Some(DocxVAlign::Top),
                    "center" | "both" => Some(DocxVAlign::Middle),
                    "bottom" => Some(DocxVAlign::Bottom),
                    _ => None,
                })
            }
            _ => {}
        }
    }
}

// ───────────────────────── styles.xml ─────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum StyleKind {
    Paragraph,
    Character,
    Table,
    Other,
}

/// 표 스타일의 조건부 서식(firstRow · band1Horz · band2Horz).
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct CondFormat {
    pub ppr: ParaProps,
    pub rpr: RunProps,
    pub bg: Option<String>,
}

impl CondFormat {
    fn overlay(&mut self, o: &CondFormat) {
        self.ppr.overlay(&o.ppr);
        self.rpr.overlay(&o.rpr);
        set(&mut self.bg, &o.bg);
    }
}

#[derive(Debug, Clone)]
pub(super) struct DocxStyle {
    pub kind: StyleKind,
    pub based_on: Option<String>,
    pub is_default: bool,
    pub ppr: ParaProps,
    pub rpr: RunProps,
    pub borders: BorderSet,
    pub cond: HashMap<String, CondFormat>,
}

#[derive(Debug, Default)]
pub(super) struct DocxStyles {
    pub default_ppr: ParaProps,
    pub default_rpr: RunProps,
    pub styles: HashMap<String, DocxStyle>,
}

/// 표 스타일 사슬을 다 겹친 결과.
#[derive(Debug, Clone, Default)]
pub(super) struct TableStyleResolved {
    pub ppr: ParaProps,
    pub rpr: RunProps,
    pub borders: BorderSet,
    pub cond: HashMap<String, CondFormat>,
}

impl DocxStyles {
    /// basedOn 사슬, 뿌리부터. 순환(깨진 파일)은 16단계에서 끊는다.
    pub(super) fn chain(&self, id: Option<&str>) -> Vec<&DocxStyle> {
        let mut out = Vec::new();
        let mut next = id;
        while let Some(style) = next.and_then(|i| self.styles.get(i)) {
            if out.len() >= 16 {
                break;
            }
            out.push(style);
            next = style.based_on.as_deref();
        }
        out.reverse();
        out
    }

    pub(super) fn default_of(&self, kind: StyleKind) -> Option<&str> {
        self.styles.iter().find(|(_, s)| s.kind == kind && s.is_default).map(|(id, _)| id.as_str())
    }

    pub(super) fn table_style(&self, id: Option<&str>) -> TableStyleResolved {
        let id = id.or_else(|| self.default_of(StyleKind::Table));
        let mut out = TableStyleResolved::default();
        for s in self.chain(id) {
            out.ppr.overlay(&s.ppr);
            out.rpr.overlay(&s.rpr);
            out.borders.overlay(&s.borders);
            for (k, c) in &s.cond {
                out.cond.entry(k.clone()).or_default().overlay(c);
            }
        }
        out
    }
}

pub(super) fn parse_docx_styles(xml: &[u8]) -> PartResult<DocxStyles> {
    let mut out = DocxStyles::default();
    let mut reader = xml_reader(xml);
    let mut in_defaults = false;
    let mut current: Option<(String, DocxStyle)> = None;
    let mut cond: Option<(String, CondFormat)> = None;
    loop {
        let (e, empty) = match reader.read_event().map_err(|e| e.to_string())? {
            Event::Start(e) => (e, false),
            Event::Empty(e) => (e, true),
            Event::End(e) => {
                match e.local_name().as_ref() {
                    b"docDefaults" => in_defaults = false,
                    b"style" => {
                        if let Some((id, style)) = current.take() {
                            out.styles.insert(id, style);
                        }
                    }
                    b"tblStylePr" => {
                        if let (Some((kind, c)), Some((_, style))) = (cond.take(), current.as_mut()) {
                            style.cond.insert(kind, c);
                        }
                    }
                    _ => {}
                }
                continue;
            }
            Event::Eof => return Ok(out),
            _ => continue,
        };
        let name = local(&e);
        match (name.as_slice(), empty) {
            (b"docDefaults", false) => in_defaults = true,
            (b"style", _) => {
                let a = attrs(&e)?;
                let kind = match attr(&a, "type") {
                    Some("paragraph") => StyleKind::Paragraph,
                    Some("character") => StyleKind::Character,
                    Some("table") => StyleKind::Table,
                    _ => StyleKind::Other,
                };
                let style = DocxStyle {
                    kind,
                    based_on: None,
                    is_default: matches!(attr(&a, "default"), Some("1" | "true")),
                    ppr: ParaProps::default(),
                    rpr: RunProps::default(),
                    borders: BorderSet::default(),
                    cond: HashMap::new(),
                };
                let id = attr(&a, "styleId").unwrap_or("").to_string();
                if empty {
                    out.styles.insert(id, style);
                } else {
                    current = Some((id, style));
                }
            }
            (b"basedOn", _) => {
                if let Some((_, style)) = current.as_mut() {
                    style.based_on = attr(&attrs(&e)?, "val").map(String::from);
                }
            }
            (b"tblStylePr", false) => cond = attr(&attrs(&e)?, "type").map(|t| (t.to_string(), CondFormat::default())),
            (b"pPr", false) => {
                let (ppr, _) = read_ppr(&mut reader)?;
                match (cond.as_mut(), current.as_mut()) {
                    (Some((_, c)), _) => c.ppr = ppr,
                    (None, Some((_, s))) => s.ppr = ppr,
                    (None, None) if in_defaults => out.default_ppr = ppr,
                    _ => {}
                }
            }
            (b"rPr", false) => {
                let rpr = read_rpr(&mut reader)?;
                match (cond.as_mut(), current.as_mut()) {
                    (Some((_, c)), _) => c.rpr = rpr,
                    (None, Some((_, s))) => s.rpr = rpr,
                    (None, None) if in_defaults => out.default_rpr = rpr,
                    _ => {}
                }
            }
            (b"tblPr", false) => {
                let tbl = read_tbl_pr(&mut reader)?;
                if let (None, Some((_, s))) = (cond.as_ref(), current.as_mut()) {
                    s.borders = tbl.borders;
                }
            }
            (b"tcPr", false) => {
                let tc = read_tc_pr(&mut reader)?;
                if let Some((_, c)) = cond.as_mut() {
                    c.bg = tc.bg;
                }
            }
            (b"latentStyles", false) => skip(&mut reader, &e)?,
            _ => {}
        }
    }
}

// ───────────────────────── 테마 글꼴 ─────────────────────────

#[derive(Debug, Clone, Default)]
struct FontScheme {
    latin: Option<String>,
    ea: Option<String>,
    /// `<a:font script="Hang">` — 한글 문서의 동아시아 글꼴은 여기 있다(ea 는 대개 비어 있다).
    hang: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub(super) struct ThemeFonts {
    major: FontScheme,
    minor: FontScheme,
}

impl ThemeFonts {
    /// `minorHAnsi` · `majorEastAsia` … → 글꼴 이름.
    pub(super) fn resolve(&self, theme_name: &str, east_asia: bool) -> Option<&str> {
        let scheme = if theme_name.starts_with("major") { &self.major } else { &self.minor };
        if east_asia {
            scheme.hang.as_deref().or(scheme.ea.as_deref())
        } else {
            scheme.latin.as_deref()
        }
    }
}

pub(super) fn parse_theme_fonts(xml: &[u8]) -> PartResult<ThemeFonts> {
    let mut out = ThemeFonts::default();
    let mut reader = xml_reader(xml);
    let mut which: Option<bool> = None; // Some(true) = major
    loop {
        match reader.read_event().map_err(|e| e.to_string())? {
            Event::Start(e) | Event::Empty(e) => {
                let name = local(&e);
                match name.as_slice() {
                    b"majorFont" => which = Some(true),
                    b"minorFont" => which = Some(false),
                    b"latin" | b"ea" | b"font" => {
                        let Some(major) = which else { continue };
                        let a = attrs(&e)?;
                        let Some(face) = attr(&a, "typeface").filter(|f| !f.is_empty()) else { continue };
                        let scheme = if major { &mut out.major } else { &mut out.minor };
                        match name.as_slice() {
                            b"latin" => scheme.latin = Some(face.to_string()),
                            b"ea" => scheme.ea = Some(face.to_string()),
                            _ if attr(&a, "script") == Some("Hang") => scheme.hang = Some(face.to_string()),
                            _ => {}
                        }
                    }
                    _ => {}
                }
            }
            Event::End(e) if matches!(e.local_name().as_ref(), b"majorFont" | b"minorFont") => which = None,
            Event::Eof => return Ok(out),
            _ => {}
        }
    }
}
