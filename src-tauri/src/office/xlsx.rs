//! xlsx(zip 안의 SpreadsheetML) → 화면용 시트 모델 `XlsxSheetView`. 설계 DOCS/office-viewer-design.md 「① Excel 보기」.
//! 바이트만 받는 순수 함수다 — 파일을 여는 일은 commands/office.rs 가 한다. zip · rels · XML 공용 부품은 ooxml_package.rs.

use std::collections::{BTreeMap, HashMap};

use quick_xml::events::Event;
use quick_xml::Reader;
use serde::Serialize;

use super::ooxml_package::{
    attr, attrs, local, open_package, parse_f64, parse_ooxml_tree, parse_rels, parse_u32, read_part, read_required_part,
    read_text, resolve_part, xml_reader, OoxmlNode, OoxmlReadError, PartResult,
};
use super::ooxml_color::{apply_tint, hex_rgb};
use super::xlsx_condfmt::{evaluate_cond_formats, parse_sheet_cond_formats, CfCellValue, CfFormat, SheetCondFormats};
use super::xlsx_drawing::{read_xlsx_drawings, xlsx_grid_growth_for_drawings, XlsxChartTheme, XlsxDrawing, XlsxGrid};
use super::xlsx_edit_input::xlsx_cell_edit_text;
use super::xlsx_numfmt::{builtin_format, format_number, format_text, iso_to_serial};

const DEFAULT_COL_PX: u32 = 64;
const DEFAULT_ROW_PX: f64 = 20.0;
/// 엑셀 시트의 마지막 열(XFD) — 그림 앵커용 열 너비 표를 이 이상 만들지 않는다.
const XLSX_MAX_COLS: u32 = 16_384;

/// `rows` · `cells` 는 한 조각(응답)의 상한, `cols` 는 시트 전체의 열 상한(넘으면 `truncated`).
#[derive(Debug, Clone, Copy)]
pub struct XlsxLimits {
    pub rows: u32,
    pub cols: u32,
    pub cells: usize,
}

pub const XLSX_LIMITS: XlsxLimits = XlsxLimits { rows: 5_000, cols: 1_024, cells: 200_000 };

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct XlsxSheetView {
    pub sheet_names: Vec<String>,
    pub sheet_index: usize,
    pub col_widths: Vec<u32>,
    pub default_row_height: f64,
    pub row_heights: Vec<XlsxRowHeight>,
    pub row_count: u32,
    pub rows: Vec<XlsxRow>,
    pub merges: Vec<XlsxMerge>,
    pub styles: Vec<XlsxCellStyle>,
    pub truncated: bool,
    pub total_rows: u32,
    /// 있으면 행이 더 있다 — 이 값을 row_start 로 다시 부른다.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_row_start: Option<u32>,
    pub drawings: Vec<XlsxDrawing>,
    /// 작업 트리 파일 · row_start 0 일 때만 커맨드가 채운다(`<mtime_ms>:<len>`) — 저장의 expected_stamp.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file_stamp: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub read_only: Option<XlsxReadOnly>,
    /// `calcPr fullCalcOnLoad="1"` — 이 앱의 저장이 남긴 표시다. 수식 칸의 저장된 결과가 고친 값을 아직 반영하지 않았을 수 있다.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub formulas_stale: bool,
}

/// 고칠 수 없는 시트 — 시트 보호(`sheetProtection sheet="1"`) · 읽기 상한(256MB)에서 끊긴 시트.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum XlsxReadOnly {
    Protected,
    Cut,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct XlsxRowHeight {
    pub r: u32,
    pub h: f64,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct XlsxRow {
    pub r: u32,
    pub cells: Vec<XlsxCell>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct XlsxCell {
    pub c: u32,
    pub v: String,
    pub k: XlsxCellKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub s: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub f: Option<String>,
    /// 조건부 서식 데이터 막대.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bar: Option<XlsxDataBar>,
    /// 편집 원문 — 표시 문자열 `v` 와 다를 때만(서식 없는 숫자 · 날짜 글자). 수식 칸은 화면이 "=" + f 를 쓴다.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub e: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct XlsxDataBar {
    /// 0~100
    pub pct: f64,
    pub color: String,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
pub enum XlsxCellKind {
    #[serde(rename = "n")]
    Number,
    #[serde(rename = "s")]
    Text,
    #[serde(rename = "b")]
    Bool,
    #[serde(rename = "e")]
    Error,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
pub struct XlsxMerge {
    pub r1: u32,
    pub c1: u32,
    pub r2: u32,
    pub c2: u32,
}

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct XlsxCellStyle {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bg: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub font_size: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub font_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub h_align: Option<XlsxHAlign>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub v_align: Option<XlsxVAlign>,
    pub wrap: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub border_top: Option<XlsxBorder>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub border_right: Option<XlsxBorder>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub border_bottom: Option<XlsxBorder>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub border_left: Option<XlsxBorder>,
}

impl XlsxCellStyle {
    /// 값이 비어도 셀을 넣을 이유(표 모양)가 있는가 — 설계 「값이 비어도 배경색이나 테두리가 있는 셀」.
    fn shows_when_empty(&self) -> bool {
        self.bg.is_some()
            || self.border_top.is_some()
            || self.border_right.is_some()
            || self.border_bottom.is_some()
            || self.border_left.is_some()
    }
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum XlsxHAlign {
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum XlsxVAlign {
    Top,
    Middle,
    Bottom,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct XlsxBorder {
    pub color: String,
    pub width: u8,
    pub line: XlsxBorderLine,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum XlsxBorderLine {
    Solid,
    Dashed,
    Dotted,
    Double,
}


/// `row_start` 이상인 행부터 한 조각 — 설계 「⑤ 보기 보완 › Excel › 행 나눠 읽기」.
pub fn read_xlsx_sheet(bytes: &[u8], sheet_index: usize, row_start: u32) -> Result<XlsxSheetView, OoxmlReadError> {
    read_xlsx_sheet_limited(bytes, sheet_index, row_start, XLSX_LIMITS)
}

fn read_xlsx_sheet_limited(
    bytes: &[u8],
    sheet_index: usize,
    row_start: u32,
    limits: XlsxLimits,
) -> Result<XlsxSheetView, OoxmlReadError> {
    let mut zip = open_package(bytes)?;
    let broken = |part: &str, e: String| OoxmlReadError::Broken(format!("{part}: {e}"));

    const WORKBOOK: &str = "xl/workbook.xml";
    const WORKBOOK_RELS: &str = "xl/_rels/workbook.xml.rels";
    let workbook_xml = read_required_part(&mut zip, WORKBOOK)?;
    let workbook = parse_workbook(&workbook_xml).map_err(|e| broken(WORKBOOK, e))?;
    let rels_xml = read_required_part(&mut zip, WORKBOOK_RELS)?;
    let mut rels = parse_rels(&rels_xml).map_err(|e| broken(WORKBOOK_RELS, e))?;
    rels.retain(|r| !r.external);

    let visible: Vec<&WorkbookSheet> = workbook.sheets.iter().filter(|s| !s.hidden).collect();
    if visible.is_empty() {
        return Err(broken(WORKBOOK, "no visible sheet".into()));
    }
    let sheet_index = if sheet_index < visible.len() { sheet_index } else { 0 };
    let sheet = visible[sheet_index];
    let sheet_target = rels
        .iter()
        .find(|r| r.id == sheet.rel_id)
        .map(|r| resolve_part("xl/", &r.target))
        .ok_or_else(|| broken(WORKBOOK_RELS, format!("relationship {} for sheet '{}' not found", sheet.rel_id, sheet.name)))?;

    let part_by_type = |suffix: &str| rels.iter().find(|r| r.rel_type.ends_with(suffix)).map(|r| resolve_part("xl/", &r.target));
    // 테마 원문은 차트 색(DrawingML 색 요소)을 풀 때 다시 쓴다.
    let mut theme_xml: Option<Vec<u8>> = None;
    let theme = match part_by_type("/theme") {
        Some(path) => match read_part(&mut zip, &path)? {
            Some((xml, _)) => {
                let theme = parse_theme(&xml).map_err(|e| broken(&path, e))?;
                theme_xml = Some(xml);
                theme
            }
            None => default_theme(),
        },
        None => default_theme(),
    };
    let mut styles_xml: Option<Vec<u8>> = None;
    let mut styles = match part_by_type("/styles") {
        Some(path) => match read_part(&mut zip, &path)? {
            Some((xml, _)) => {
                let styles = parse_styles(&xml).map_err(|e| broken(&path, e))?;
                styles_xml = Some(xml);
                styles
            }
            None => StyleSheet::default(),
        },
        None => StyleSheet::default(),
    };
    let shared = match part_by_type("/sharedStrings") {
        Some(path) => match read_part(&mut zip, &path)? {
            Some((xml, _)) => parse_shared_strings(&xml).map_err(|e| broken(&path, e))?,
            None => Vec::new(),
        },
        None => Vec::new(),
    };

    let (sheet_xml, cut) = read_part(&mut zip, &sheet_target)?
        .ok_or_else(|| broken(&sheet_target, "part listed in workbook rels is missing".into()))?;
    let tail = match scan_sheet_tail(&sheet_xml) {
        Ok(tail) => tail,
        Err(e) if !cut => return Err(broken(&sheet_target, e)),
        // 끊긴 시트는 sheetData 안에서 끝난다 — 그 뒤에 오는 조건부 서식 · 그림은 없는 셈 친다.
        Err(_) => SheetTail::default(),
    };
    let cond = {
        let palette = Palette { theme: &theme, indexed: &styles.indexed };
        parse_sheet_cond_formats(&tail.cond_blocks, &|node: &OoxmlNode| Ok(color_ref(&node.attrs)?.and_then(|c| palette.resolve(&c))))
    };
    if !cond.is_empty() {
        if let Some(xml) = &styles_xml {
            // dxf 는 조건부 서식에서만 쓴다 — 깨졌으면 서식 없이 규칙만 평가한다(색조 · 막대는 그대로 나온다).
            match parse_dxfs(xml) {
                Ok(dxfs) => styles.dxfs = dxfs,
                Err(e) => log::warn!("[office] xlsx dxfs 를 읽지 못함: {e}"),
            }
        }
    }
    let ctx = SheetContext {
        shared: &shared,
        styles: &styles,
        theme: &theme,
        date1904: workbook.date1904,
        limits,
        row_start,
        cond: &cond,
    };
    let mut acc = SheetAcc::default();
    if let Err(e) = parse_sheet(&sheet_xml, &ctx, &mut acc) {
        // 256MB 에서 끊긴 시트는 끝이 깨진 XML 이다 — 거기까지 읽은 것을 보여 준다.
        if !cut {
            return Err(broken(&sheet_target, e));
        }
    }
    let grid = acc.grid();
    let drawings = match (&tail.drawing_rid, row_start) {
        (Some(rid), 0) => {
            let palette = Palette { theme: &theme, indexed: &[] };
            let accents = (4..10).filter_map(|i| palette.resolve(&ColorRef::Theme(i, 0.0))).collect();
            let chart_theme = XlsxChartTheme { theme_xml: theme_xml.as_deref(), palette: accents };
            read_xlsx_drawings(&mut zip, &sheet_target, rid, &grid, &chart_theme)
        }
        _ => Vec::new(),
    };
    let mut view = acc.finish(&ctx);
    // ponytail: 첫 조각에서만 늘린다 — 5,000행 넘는 시트의 맨 끝 아래에 놓인 그림은 뒤 조각의 rowCount 와 어긋난다(드물다).
    let known_cols = view.col_widths.len() as u32;
    let (more_cols, more_rows) = xlsx_grid_growth_for_drawings(&grid, &drawings, known_cols, view.row_count, ctx.limits.cols);
    view.col_widths.extend((known_cols..known_cols + more_cols).map(|c| grid.col_width(c).round() as u32));
    view.row_count += more_rows;
    view.total_rows = view.total_rows.max(view.row_count);
    view.drawings = drawings;
    view.truncated |= cut;
    view.formulas_stale = workbook.full_calc_on_load;
    view.read_only = if cut {
        Some(XlsxReadOnly::Cut)
    } else {
        tail.protected.then_some(XlsxReadOnly::Protected)
    };
    if row_start == 0 {
        view.sheet_names = visible.iter().map(|s| s.name.clone()).collect();
    }
    view.sheet_index = sheet_index;
    Ok(view)
}

/// sheetData 뒤에 오는 것. 조건부 서식은 셀을 읽는 동안 범위를 알아야 해서(값을 모아 둘 칸) 셀보다 먼저 훑는다.
#[derive(Default)]
struct SheetTail {
    cond_blocks: Vec<OoxmlNode>,
    drawing_rid: Option<String>,
    protected: bool,
}

/// `<sheetProtection sheet="1">` — 보호 요소만 있고 sheet 가 없거나 0 이면 셀은 잠기지 않는다.
pub(super) fn sheet_protection_on(attrs: &[(String, String)]) -> bool {
    matches!(attr(attrs, "sheet"), Some("1" | "true"))
}

fn scan_sheet_tail(xml: &[u8]) -> PartResult<SheetTail> {
    let mut reader = xml_reader(xml);
    let mut tail = SheetTail::default();
    loop {
        let before = reader.buffer_position() as usize;
        let (e, empty) = match reader.read_event().map_err(|e| e.to_string())? {
            Event::Start(e) => (e, false),
            Event::Empty(e) => (e, true),
            Event::Eof => return Ok(tail),
            _ => continue,
        };
        match e.local_name().as_ref() {
            b"drawing" => tail.drawing_rid = attr(&attrs(&e)?, "id").map(String::from),
            b"sheetProtection" => tail.protected = sheet_protection_on(&attrs(&e)?),
            // x14 확장의 조건부 서식은 범위가 자식 요소(`xm:sqref`)에 있다 — 본 규칙과 겹쳐 적히므로 읽지 않는다.
            b"sheetData" | b"extLst" if !empty => {
                reader.read_to_end(e.name()).map_err(|e| e.to_string())?;
            }
            b"conditionalFormatting" if !empty => {
                reader.read_to_end(e.name()).map_err(|e| e.to_string())?;
                let end = reader.buffer_position() as usize;
                tail.cond_blocks.push(parse_ooxml_tree(&xml[before..end])?);
            }
            _ => {}
        }
    }
}

/// `<b/>` 는 참, `<b val="0"/>` 은 거짓.
fn flag_on(attrs: &[(String, String)]) -> bool {
    !matches!(attr(attrs, "val"), Some("0" | "false" | "none"))
}

/// `<si>` · `<is>` 안의 글자: `<t>` 와 `<r><t>` 를 잇고, 후리가나(`<rPh>` · `<phoneticPr>`)는 버린다.
fn read_rich_text(reader: &mut Reader<&[u8]>) -> PartResult<String> {
    let mut out = String::new();
    let mut depth = 1;
    loop {
        match reader.read_event().map_err(|e| e.to_string())? {
            Event::Start(e) => match e.local_name().as_ref() {
                b"t" => out.push_str(&read_text(reader)?),
                b"rPh" | b"phoneticPr" => {
                    reader.read_to_end(e.name()).map_err(|e| e.to_string())?;
                }
                _ => depth += 1,
            },
            Event::End(_) => {
                depth -= 1;
                if depth == 0 {
                    return Ok(decode_ooxml_escapes(&out));
                }
            }
            Event::Eof => return Err("unexpected end of XML".into()),
            _ => {}
        }
    }
}

/// `_xHHHH_` → 그 문자(XML 에 못 넣는 제어 문자를 엑셀이 이렇게 적는다). `_x005F_` 는 밑줄 자체.
fn decode_ooxml_escapes(s: &str) -> String {
    if !s.contains("_x") {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(at) = rest.find("_x") {
        out.push_str(&rest[..at]);
        let tail = &rest[at..];
        let decoded = tail
            .get(2..6)
            .filter(|hex| hex.bytes().all(|b| b.is_ascii_hexdigit()) && tail.as_bytes().get(6) == Some(&b'_'))
            .and_then(|hex| u32::from_str_radix(hex, 16).ok())
            .and_then(char::from_u32);
        match decoded {
            Some(ch) => {
                out.push(ch);
                rest = &tail[7..];
            }
            None => {
                out.push_str("_x");
                rest = &tail[2..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// "AB12" → (열 27, 행 11), 0 기반. `$A$1` 도 받는다.
pub(super) fn parse_cell_ref(r: &str) -> Option<(u32, u32)> {
    let r = r.replace('$', "");
    let split = r.find(|c: char| c.is_ascii_digit())?;
    let (letters, digits) = r.split_at(split);
    if letters.is_empty() || !letters.bytes().all(|b| b.is_ascii_alphabetic()) {
        return None;
    }
    let mut col: u32 = 0;
    for b in letters.bytes() {
        col = col.checked_mul(26)?.checked_add(u32::from(b.to_ascii_uppercase() - b'A') + 1)?;
    }
    let row: u32 = digits.parse().ok()?;
    (row >= 1).then(|| (col - 1, row - 1))
}

/// "A1:C3" → 병합. 한 칸짜리 "A1" 도 받는다.
pub(super) fn parse_range(r: &str) -> Option<XlsxMerge> {
    let (a, b) = r.split_once(':').unwrap_or((r, r));
    let (c1, r1) = parse_cell_ref(a)?;
    let (c2, r2) = parse_cell_ref(b)?;
    Some(XlsxMerge { r1: r1.min(r2), c1: c1.min(c2), r2: r1.max(r2), c2: c1.max(c2) })
}

// ───────────────────────── 통합 문서 · rels ─────────────────────────

pub(super) struct WorkbookSheet {
    pub name: String,
    pub rel_id: String,
    pub hidden: bool,
}

pub(super) struct Workbook {
    pub sheets: Vec<WorkbookSheet>,
    pub date1904: bool,
    pub full_calc_on_load: bool,
}

pub(super) fn parse_workbook(xml: &[u8]) -> PartResult<Workbook> {
    let mut reader = xml_reader(xml);
    let mut wb = Workbook { sheets: Vec::new(), date1904: false, full_calc_on_load: false };
    loop {
        match reader.read_event().map_err(|e| e.to_string())? {
            Event::Start(e) | Event::Empty(e) => match e.local_name().as_ref() {
                b"sheet" => {
                    let a = attrs(&e)?;
                    wb.sheets.push(WorkbookSheet {
                        name: attr(&a, "name").unwrap_or("").to_string(),
                        rel_id: attr(&a, "id").ok_or("sheet without r:id")?.to_string(),
                        hidden: matches!(attr(&a, "state"), Some("hidden" | "veryHidden")),
                    });
                }
                b"workbookPr" => {
                    let a = attrs(&e)?;
                    wb.date1904 = matches!(attr(&a, "date1904"), Some("1" | "true"));
                }
                b"calcPr" => {
                    let a = attrs(&e)?;
                    wb.full_calc_on_load = matches!(attr(&a, "fullCalcOnLoad"), Some("1" | "true"));
                }
                _ => {}
            },
            Event::Eof => return Ok(wb),
            _ => {}
        }
    }
}

fn parse_shared_strings(xml: &[u8]) -> PartResult<Vec<String>> {
    let mut reader = xml_reader(xml);
    let mut out = Vec::new();
    loop {
        match reader.read_event().map_err(|e| e.to_string())? {
            Event::Start(e) if e.local_name().as_ref() == b"si" => out.push(read_rich_text(&mut reader)?),
            Event::Empty(e) if e.local_name().as_ref() == b"si" => out.push(String::new()),
            Event::Eof => return Ok(out),
            _ => {}
        }
    }
}

// ───────────────────────── 색 ─────────────────────────

/// 파일 순서(dk1 lt1 dk2 lt2 accent1~6 hlink folHlink)의 테마 색, "RRGGBB".
type ThemeColors = [String; 12];
const THEME_SLOTS: [&str; 12] =
    ["dk1", "lt1", "dk2", "lt2", "accent1", "accent2", "accent3", "accent4", "accent5", "accent6", "hlink", "folHlink"];

/// 테마 파일이 없을 때 — Office 2013~ 기본 테마.
fn default_theme() -> ThemeColors {
    ["000000", "FFFFFF", "44546A", "E7E6E6", "4472C4", "ED7D31", "A5A5A5", "FFC000", "5B9BD5", "70AD47", "0563C1", "954F72"]
        .map(String::from)
}

fn parse_theme(xml: &[u8]) -> PartResult<ThemeColors> {
    let mut colors = default_theme();
    let mut reader = xml_reader(xml);
    let mut in_scheme = false;
    let mut slot: Option<usize> = None;
    loop {
        match reader.read_event().map_err(|e| e.to_string())? {
            Event::Start(e) | Event::Empty(e) => {
                let name = local(&e);
                match name.as_slice() {
                    b"clrScheme" => in_scheme = true,
                    b"srgbClr" | b"sysClr" if in_scheme => {
                        if let Some(i) = slot {
                            let a = attrs(&e)?;
                            let key = if name == b"srgbClr" { "val" } else { "lastClr" };
                            if let Some(v) = attr(&a, key).filter(|v| v.len() == 6) {
                                colors[i] = v.to_string();
                            }
                        }
                    }
                    other if in_scheme => {
                        if let Some(i) = THEME_SLOTS.iter().position(|s| s.as_bytes() == other) {
                            slot = Some(i);
                        }
                    }
                    _ => {}
                }
            }
            Event::End(e) => match e.local_name().as_ref() {
                b"clrScheme" => in_scheme = false,
                other if THEME_SLOTS.iter().any(|s| s.as_bytes() == other) => slot = None,
                _ => {}
            },
            Event::Eof => return Ok(colors),
            _ => {}
        }
    }
}

/// 엑셀 옛 64색 표(indexedColors). 64 = 시스템 글자색, 65 = 시스템 배경색.
const INDEXED_COLORS: [&str; 64] = [
    "000000", "FFFFFF", "FF0000", "00FF00", "0000FF", "FFFF00", "FF00FF", "00FFFF", "000000", "FFFFFF", "FF0000", "00FF00",
    "0000FF", "FFFF00", "FF00FF", "00FFFF", "800000", "008000", "000080", "808000", "800080", "008080", "C0C0C0", "808080",
    "9999FF", "993366", "FFFFCC", "CCFFFF", "660066", "FF8080", "0066CC", "CCCCFF", "000080", "FF00FF", "FFFF00", "00FFFF",
    "800080", "800000", "008080", "0000FF", "00CCFF", "CCFFFF", "CCFFCC", "FFFF99", "99CCFF", "FF99CC", "CC99FF", "FFCC99",
    "3366FF", "33CCCC", "99CC00", "FFCC00", "FF9900", "FF6600", "666699", "969696", "003366", "339966", "003300", "333300",
    "993300", "993366", "333399", "333333",
];

#[derive(Debug, Clone, PartialEq)]
enum ColorRef {
    Rgb(String),
    Theme(usize, f64),
    Indexed(usize),
}

fn color_ref(attrs: &[(String, String)]) -> PartResult<Option<ColorRef>> {
    if attr(attrs, "auto").is_some_and(|v| v == "1" || v == "true") {
        return Ok(None);
    }
    let tint = attr(attrs, "tint").map(|t| parse_f64(t, "tint")).transpose()?.unwrap_or(0.0);
    if let Some(rgb) = attr(attrs, "rgb") {
        return Ok(Some(ColorRef::Rgb(rgb.to_string())));
    }
    if let Some(theme) = attr(attrs, "theme") {
        return Ok(Some(ColorRef::Theme(parse_u32(theme, "theme")? as usize, tint)));
    }
    if let Some(indexed) = attr(attrs, "indexed") {
        return Ok(Some(ColorRef::Indexed(parse_u32(indexed, "indexed")? as usize)));
    }
    Ok(None)
}

struct Palette<'a> {
    theme: &'a ThemeColors,
    indexed: &'a [String],
}

impl Palette<'_> {
    fn resolve(&self, c: &ColorRef) -> Option<String> {
        let rgb = match c {
            ColorRef::Rgb(hex) => hex_rgb(hex)?,
            // theme 인덱스는 0=lt1 1=dk1 2=lt2 3=dk2 — 파일의 clrScheme 순서(dk1 lt1 …)와 엇갈린다.
            ColorRef::Theme(i, tint) => {
                let slot = match i {
                    0 => 1,
                    1 => 0,
                    2 => 3,
                    3 => 2,
                    n => *n,
                };
                apply_tint(hex_rgb(self.theme.get(slot)?)?, *tint)
            }
            ColorRef::Indexed(i) => match i {
                64 => (0, 0, 0),
                65 => (255, 255, 255),
                i if !self.indexed.is_empty() => hex_rgb(self.indexed.get(*i)?)?,
                i => hex_rgb(INDEXED_COLORS.get(*i)?)?,
            },
        };
        Some(format!("#{:02x}{:02x}{:02x}", rgb.0, rgb.1, rgb.2))
    }
}

// ───────────────────────── 스타일 ─────────────────────────

#[derive(Debug, Clone, Default)]
struct FontDef {
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
    size: Option<f64>,
    name: Option<String>,
    color: Option<ColorRef>,
}

#[derive(Debug, Clone, Default)]
struct BorderSide {
    style: Option<(u8, XlsxBorderLine)>,
    color: Option<ColorRef>,
}

#[derive(Debug, Clone, Default)]
struct BorderDef {
    top: BorderSide,
    right: BorderSide,
    bottom: BorderSide,
    left: BorderSide,
}

#[derive(Debug, Clone, Default)]
struct XfDef {
    num_fmt_id: u32,
    font: usize,
    fill: usize,
    border: usize,
    h_align: Option<XlsxHAlign>,
    v_align: Option<XlsxVAlign>,
    wrap: bool,
}

#[derive(Debug, Default)]
pub(super) struct StyleSheet {
    num_fmts: HashMap<u32, String>,
    fonts: Vec<FontDef>,
    /// 단색 채우기의 전경색(엑셀은 solid 채우기를 fgColor 로 칠한다). 무늬 채우기는 칠하지 않는다.
    fills: Vec<Option<ColorRef>>,
    borders: Vec<BorderDef>,
    xfs: Vec<XfDef>,
    indexed: Vec<String>,
    /// 조건부 서식이 있는 시트에서만 채운다(`parse_dxfs`).
    dxfs: Vec<DxfDef>,
}

/// 조건부 서식의 차등 서식. None = 그 속성을 건드리지 않는다.
#[derive(Debug, Clone, Default)]
struct DxfDef {
    bold: Option<bool>,
    italic: Option<bool>,
    underline: Option<bool>,
    strike: Option<bool>,
    color: Option<ColorRef>,
    fill: Option<ColorRef>,
    border: BorderDef,
}

impl DxfDef {
    fn format(&self, palette: &Palette) -> CfFormat {
        CfFormat {
            color: self.color.as_ref().and_then(|c| palette.resolve(c)),
            bold: self.bold,
            italic: self.italic,
            underline: self.underline,
            strike: self.strike,
            bg: self.fill.as_ref().and_then(|c| palette.resolve(c)),
            border_top: border_of(&self.border.top, palette),
            border_right: border_of(&self.border.right, palette),
            border_bottom: border_of(&self.border.bottom, palette),
            border_left: border_of(&self.border.left, palette),
        }
    }
}

fn border_of(s: &BorderSide, palette: &Palette) -> Option<XlsxBorder> {
    s.style.map(|(width, line)| XlsxBorder {
        color: s.color.as_ref().and_then(|c| palette.resolve(c)).unwrap_or_else(|| "#000000".into()),
        width,
        line,
    })
}

/// `styles.xml` 의 `<dxfs>`. 셀 서식(cellXfs)과 달리 dxf 의 단색 채우기는 bgColor 에 적힌다.
fn parse_dxfs(xml: &[u8]) -> PartResult<Vec<DxfDef>> {
    let root = parse_ooxml_tree(xml)?;
    let Some(dxfs) = root.child("dxfs") else { return Ok(Vec::new()) };
    let color_of = |node: Option<&OoxmlNode>| -> PartResult<Option<ColorRef>> {
        Ok(match node {
            Some(n) => color_ref(&n.attrs)?,
            None => None,
        })
    };
    let side_of = |border: &OoxmlNode, names: &[&str]| -> PartResult<BorderSide> {
        let Some(side) = names.iter().find_map(|n| border.child(n)) else { return Ok(BorderSide::default()) };
        Ok(BorderSide { style: side.attr("style").and_then(border_style), color: color_of(side.child("color"))? })
    };
    let mut out = Vec::new();
    for dxf in dxfs.children_named("dxf") {
        let mut d = DxfDef::default();
        if let Some(font) = dxf.child("font") {
            let flag = |name: &str| font.child(name).map(|n| flag_on(&n.attrs));
            d.bold = flag("b");
            d.italic = flag("i");
            d.underline = flag("u");
            d.strike = flag("strike");
            d.color = color_of(font.child("color"))?;
        }
        if let Some(pattern) = dxf.path(&["fill", "patternFill"]) {
            d.fill = color_of(pattern.child("bgColor").or_else(|| pattern.child("fgColor")))?;
        }
        if let Some(border) = dxf.child("border") {
            d.border = BorderDef {
                top: side_of(border, &["top"])?,
                right: side_of(border, &["right", "end"])?,
                bottom: side_of(border, &["bottom"])?,
                left: side_of(border, &["left", "start"])?,
            };
        }
        out.push(d);
    }
    Ok(out)
}

fn border_style(style: &str) -> Option<(u8, XlsxBorderLine)> {
    use XlsxBorderLine::*;
    Some(match style {
        "thin" => (1, Solid),
        "medium" => (2, Solid),
        "thick" => (3, Solid),
        "double" => (3, Double),
        "dashed" | "dashDot" | "dashDotDot" => (1, Dashed),
        "mediumDashed" | "mediumDashDot" | "mediumDashDotDot" | "slantDashDot" => (2, Dashed),
        "dotted" | "hair" => (1, Dotted),
        _ => return None, // "none"
    })
}

fn h_align(v: &str) -> Option<XlsxHAlign> {
    match v {
        "left" | "fill" | "justify" => Some(XlsxHAlign::Left),
        "center" | "centerContinuous" | "distributed" => Some(XlsxHAlign::Center),
        "right" => Some(XlsxHAlign::Right),
        _ => None, // general: 값 종류에 따라 화면이 정한다
    }
}

fn v_align(v: &str) -> Option<XlsxVAlign> {
    match v {
        "top" | "justify" => Some(XlsxVAlign::Top),
        "center" | "distributed" => Some(XlsxVAlign::Middle),
        "bottom" => Some(XlsxVAlign::Bottom),
        _ => None,
    }
}

pub(super) fn parse_styles(xml: &[u8]) -> PartResult<StyleSheet> {
    #[derive(Clone, Copy, PartialEq)]
    enum Section {
        None,
        NumFmts,
        Fonts,
        Fills,
        Borders,
        CellXfs,
        IndexedColors,
        /// cellStyleXfs · dxfs · tableStyles … — 안의 font/fill/xf 를 셀 스타일로 오인하지 않게 막는다.
        Other,
    }
    let container = |name: &[u8]| match name {
        b"numFmts" => Some(Section::NumFmts),
        b"fonts" => Some(Section::Fonts),
        b"fills" => Some(Section::Fills),
        b"borders" => Some(Section::Borders),
        b"cellXfs" => Some(Section::CellXfs),
        b"indexedColors" => Some(Section::IndexedColors),
        b"cellStyleXfs" | b"dxfs" | b"tableStyles" | b"extLst" => Some(Section::Other),
        _ => None,
    };
    let mut sheet = StyleSheet::default();
    let mut reader = xml_reader(xml);
    let mut section = Section::None;
    let mut font = FontDef::default();
    let mut fill: (bool, Option<ColorRef>) = (false, None);
    let mut border = BorderDef::default();
    let mut side: Option<&'static str> = None;
    loop {
        let (e, empty) = match reader.read_event().map_err(|e| e.to_string())? {
            Event::Start(e) => (e, false),
            Event::Empty(e) => (e, true),
            Event::End(e) => {
                let name = e.local_name();
                match (section, name.as_ref()) {
                    (_, n) if container(n).is_some() => section = Section::None,
                    (Section::Fonts, b"font") => sheet.fonts.push(std::mem::take(&mut font)),
                    (Section::Fills, b"fill") => sheet.fills.push(std::mem::take(&mut fill).1),
                    (Section::Borders, b"border") => sheet.borders.push(std::mem::take(&mut border)),
                    (Section::Borders, b"left" | b"right" | b"top" | b"bottom" | b"start" | b"end") => side = None,
                    _ => {}
                }
                continue;
            }
            Event::Eof => return Ok(sheet),
            _ => continue,
        };
        let name = local(&e);
        if let Some(s) = container(&name) {
            if !empty {
                section = s;
            }
            continue;
        }
        let a = attrs(&e)?;
        match (section, name.as_slice()) {
            (Section::NumFmts, b"numFmt") => {
                let id = parse_u32(attr(&a, "numFmtId").unwrap_or(""), "numFmtId")?;
                sheet.num_fmts.insert(id, attr(&a, "formatCode").unwrap_or("").to_string());
            }
            (Section::Fonts, b"font") if empty => sheet.fonts.push(FontDef::default()),
            (Section::Fonts, b"b") => font.bold = flag_on(&a),
            (Section::Fonts, b"i") => font.italic = flag_on(&a),
            (Section::Fonts, b"u") => font.underline = flag_on(&a),
            (Section::Fonts, b"strike") => font.strike = flag_on(&a),
            (Section::Fonts, b"sz") => font.size = attr(&a, "val").map(|v| parse_f64(v, "font size")).transpose()?,
            (Section::Fonts, b"name") => font.name = attr(&a, "val").map(String::from),
            (Section::Fonts, b"color") => font.color = color_ref(&a)?,
            (Section::Fills, b"fill") if empty => sheet.fills.push(None),
            (Section::Fills, b"patternFill") => fill.0 = attr(&a, "patternType") == Some("solid"),
            (Section::Fills, b"fgColor") if fill.0 => fill.1 = color_ref(&a)?,
            (Section::Borders, b"border") if empty => sheet.borders.push(BorderDef::default()),
            (Section::Borders, b"left" | b"right" | b"top" | b"bottom" | b"start" | b"end") => {
                let key: &'static str = match name.as_slice() {
                    b"left" | b"start" => "left",
                    b"right" | b"end" => "right",
                    b"top" => "top",
                    _ => "bottom",
                };
                let target = match key {
                    "left" => &mut border.left,
                    "right" => &mut border.right,
                    "top" => &mut border.top,
                    _ => &mut border.bottom,
                };
                target.style = attr(&a, "style").and_then(border_style);
                side = (!empty).then_some(key);
            }
            (Section::Borders, b"color") => {
                let target = match side {
                    Some("left") => &mut border.left,
                    Some("right") => &mut border.right,
                    Some("top") => &mut border.top,
                    Some(_) => &mut border.bottom,
                    None => continue, // diagonal 등
                };
                target.color = color_ref(&a)?;
            }
            (Section::CellXfs, b"xf") => {
                let index = |key: &str| -> PartResult<usize> {
                    Ok(attr(&a, key).map(|v| parse_u32(v, key)).transpose()?.unwrap_or(0) as usize)
                };
                sheet.xfs.push(XfDef {
                    num_fmt_id: index("numFmtId")? as u32,
                    font: index("fontId")?,
                    fill: index("fillId")?,
                    border: index("borderId")?,
                    ..XfDef::default()
                });
            }
            (Section::CellXfs, b"alignment") => {
                if let Some(xf) = sheet.xfs.last_mut() {
                    xf.h_align = attr(&a, "horizontal").and_then(h_align);
                    xf.v_align = attr(&a, "vertical").and_then(v_align);
                    xf.wrap = matches!(attr(&a, "wrapText"), Some("1" | "true"));
                }
            }
            (Section::IndexedColors, b"rgbColor") => {
                sheet.indexed.push(attr(&a, "rgb").unwrap_or("000000").to_string());
            }
            _ => {}
        }
    }
}

impl StyleSheet {
    pub(super) fn num_fmt(&self, xf_index: Option<usize>) -> &str {
        let id = xf_index.and_then(|i| self.xfs.get(i)).map_or(0, |xf| xf.num_fmt_id);
        self.num_fmts.get(&id).map(String::as_str).or_else(|| builtin_format(id)).unwrap_or("General")
    }

    /// 화면용 스타일. 기본 글꼴(fonts[0])과 같은 크기·이름, 검은 글자색은 빼서 기본 셀이 기본 스타일과 같아지게 한다.
    fn cell_style(&self, xf_index: usize, palette: &Palette) -> XlsxCellStyle {
        let Some(xf) = self.xfs.get(xf_index) else { return XlsxCellStyle::default() };
        let default_font = FontDef::default();
        let base = self.fonts.first().unwrap_or(&default_font);
        let font = self.fonts.get(xf.font).unwrap_or(base);
        let side = |s: &BorderSide| border_of(s, palette);
        let border = self.borders.get(xf.border);
        XlsxCellStyle {
            bold: font.bold,
            italic: font.italic,
            underline: font.underline,
            strike: font.strike,
            color: font.color.as_ref().and_then(|c| palette.resolve(c)).filter(|c| c != "#000000"),
            bg: self.fills.get(xf.fill).and_then(|f| f.as_ref()).and_then(|c| palette.resolve(c)),
            font_size: font.size.filter(|s| Some(*s) != base.size),
            font_name: font.name.clone().filter(|n| Some(n) != base.name.as_ref()),
            h_align: xf.h_align,
            v_align: xf.v_align,
            wrap: xf.wrap,
            border_top: border.and_then(|b| side(&b.top)),
            border_right: border.and_then(|b| side(&b.right)),
            border_bottom: border.and_then(|b| side(&b.bottom)),
            border_left: border.and_then(|b| side(&b.left)),
        }
    }
}

// ───────────────────────── 시트 ─────────────────────────

struct SheetContext<'a> {
    shared: &'a [String],
    styles: &'a StyleSheet,
    theme: &'a ThemeColors,
    date1904: bool,
    limits: XlsxLimits,
    row_start: u32,
    cond: &'a SheetCondFormats,
}

impl SheetContext<'_> {
    fn palette(&self) -> Palette<'_> {
        Palette { theme: self.theme, indexed: &self.styles.indexed }
    }
}

struct ColDef {
    min: u32,
    max: u32,
    width: Option<f64>,
    hidden: bool,
}

/// 조각에 넣기 전의 셀 — 스타일은 아직 cellXfs 번호다(응답 styles 번호는 조건부 서식을 합친 뒤에 매긴다).
struct SheetCell {
    c: u32,
    v: String,
    k: XlsxCellKind,
    f: Option<String>,
    xf: Option<usize>,
    e: Option<String>,
}

#[derive(Default)]
struct SheetAcc {
    default_col_width: Option<f64>,
    default_row_pt: Option<f64>,
    cols: Vec<ColDef>,
    /// 시트 전체의 기본과 다른 행 높이(0 = 숨김)
    row_heights: Vec<XlsxRowHeight>,
    merges: Vec<XlsxMerge>,
    /// 이 조각의 내용 행, 행 번호 오름차순
    chunk: Vec<(u32, Vec<SheetCell>)>,
    chunk_cells: usize,
    next_row_start: Option<u32>,
    /// 시트 전체의 마지막 내용 행 + 1 · 가장 오른쪽 내용 열 + 1
    content_rows: u32,
    content_cols: u32,
    /// cellXfs 번호 → 화면 스타일(같은 xf 를 셀마다 다시 풀지 않는다)
    base_styles: HashMap<usize, XlsxCellStyle>,
    /// 조건부 서식 범위 안(과 cellIs 가 참조하는) 값 있는 셀 — 조각 밖 행도 담는다(범위 통계)
    cf_values: HashMap<(u32, u32), CfCellValue>,
    truncated: bool,
    dimension_rows: Option<u32>,
    /// 본 마지막 행 + 1
    seen_rows: u32,
}

fn col_px(width_chars: f64) -> u32 {
    (width_chars * 7.0 + 5.0).trunc().max(0.0) as u32
}

fn pt_to_px(pt: f64) -> f64 {
    pt * 96.0 / 72.0
}

impl SheetAcc {
    fn default_row_px(&self) -> f64 {
        self.default_row_pt.map_or(DEFAULT_ROW_PX, pt_to_px)
    }

    fn base_style(&mut self, xf: usize, ctx: &SheetContext) -> &XlsxCellStyle {
        self.base_styles.entry(xf).or_insert_with(|| ctx.styles.cell_style(xf, &ctx.palette()))
    }

    fn col_width_px(&self, i: u32) -> u32 {
        match self.cols.iter().rev().find(|c| c.min <= i + 1 && i + 1 <= c.max) {
            Some(c) if c.hidden => 0,
            Some(ColDef { width: Some(w), .. }) => col_px(*w),
            _ => self.default_col_width.map_or(DEFAULT_COL_PX, col_px),
        }
    }

    /// 그림 앵커용 격자 — 내용이 없는 열 · 행까지(그림은 빈 칸 위에도 놓인다).
    fn grid(&self) -> XlsxGrid {
        let known = self.cols.iter().map(|c| c.max).max().unwrap_or(0).min(XLSX_MAX_COLS);
        XlsxGrid {
            col_widths: (0..known).map(|i| f64::from(self.col_width_px(i))).collect(),
            default_col: f64::from(self.default_col_width.map_or(DEFAULT_COL_PX, col_px)),
            row_heights: self.row_heights.iter().map(|h| (h.r, h.h)).collect(),
            default_row: self.default_row_px(),
        }
    }

    /// 내용 행 하나를 조각에 넣거나(조각 안) 셈만 한다(조각 앞 · 뒤). 셀 상한은 행 단위로 건다 — 행 중간에서 자르면
    /// 다음 조각과 이을 수 없다. 빈 조각에는 상한을 넘는 행도 넣는다(안 그러면 같은 row_start 를 영원히 다시 부른다).
    fn take_row(&mut self, r: u32, cells: Vec<SheetCell>, ctx: &SheetContext) {
        let Some(last) = cells.last() else { return };
        self.content_rows = self.content_rows.max(r + 1);
        self.content_cols = self.content_cols.max(last.c + 1);
        if r < ctx.row_start || self.next_row_start.is_some() {
            return;
        }
        let full = self.chunk.len() >= ctx.limits.rows as usize
            || (!self.chunk.is_empty() && self.chunk_cells + cells.len() > ctx.limits.cells);
        if full {
            self.next_row_start = Some(r);
            return;
        }
        self.chunk_cells += cells.len();
        self.chunk.push((r, cells));
    }

    fn finish(mut self, ctx: &SheetContext) -> XlsxSheetView {
        let limits = ctx.limits;
        self.merges.retain(|m| m.c1 < limits.cols);
        for m in &mut self.merges {
            m.c2 = m.c2.min(limits.cols - 1);
        }
        // 병합이 마지막 내용 행·열 너머로 뻗으면 그 칸까지 보여 줘야 병합이 잘리지 않는다.
        let row_count = self.merges.iter().map(|m| m.r2 + 1).fold(self.content_rows, u32::max);
        let col_count = self.merges.iter().map(|m| m.c2 + 1).fold(self.content_cols, u32::max);
        let first = ctx.row_start == 0;
        let palette = ctx.palette();

        // 조각이 맡는 행 = row_start ~ 다음 조각 앞(마지막 조각은 시트 끝). 조건부 서식으로 생긴 빈 칸도 이 안에서만 넣는다.
        let span = ctx.row_start..self.next_row_start.unwrap_or(row_count);
        let cf = if ctx.cond.is_empty() {
            HashMap::new()
        } else {
            let dxfs: Vec<CfFormat> = ctx.styles.dxfs.iter().map(|d| d.format(&palette)).collect();
            evaluate_cond_formats(ctx.cond, &self.cf_values, &dxfs, span, col_count)
        };

        let mut rows: BTreeMap<u32, Vec<SheetCell>> = std::mem::take(&mut self.chunk).into_iter().collect();
        let mut cell_total = self.chunk_cells;
        let mut blanks: Vec<(u32, u32)> = cf.iter().filter(|(_, res)| res.format.shows_on_blank()).map(|(k, _)| *k).collect();
        blanks.sort_unstable();
        for (r, c) in blanks {
            // ponytail: 빈 칸은 셀 상한까지만 넣는다 — 빈 행이 아주 긴 조각에서 아래쪽 빈 칸 배경이 빠질 수 있다.
            if cell_total >= limits.cells {
                break;
            }
            let row = rows.entry(r).or_default();
            if row.iter().all(|cell| cell.c != c) {
                row.push(SheetCell { c, v: String::new(), k: XlsxCellKind::Number, f: None, xf: None, e: None });
                cell_total += 1;
            }
        }

        let mut styles: Vec<XlsxCellStyle> = Vec::new();
        let mut style_keys: HashMap<String, u32> = HashMap::new();
        let mut out_rows = Vec::with_capacity(rows.len());
        for (r, mut cells) in rows {
            cells.sort_by_key(|cell| cell.c);
            let mut out = Vec::with_capacity(cells.len());
            for cell in cells {
                let mut style = match cell.xf {
                    Some(xf) => self.base_style(xf, ctx).clone(),
                    None => XlsxCellStyle::default(),
                };
                let res = cf.get(&(r, cell.c));
                if let Some(res) = res {
                    res.format.apply_to(&mut style);
                }
                let s = register_response_style(&mut styles, &mut style_keys, style);
                let bar = res.and_then(|res| res.bar.clone());
                out.push(XlsxCell { c: cell.c, v: cell.v, k: cell.k, s, f: cell.f, bar, e: cell.e });
            }
            out_rows.push(XlsxRow { r, cells: out });
        }

        let col_widths = if first { (0..col_count).map(|i| self.col_width_px(i)).collect() } else { Vec::new() };
        let total_rows = self.dimension_rows.unwrap_or(self.seen_rows).max(row_count);
        let default_row_height = self.default_row_px();
        let (row_heights, merges) = if first {
            self.row_heights.retain(|h| h.r < row_count);
            (self.row_heights, self.merges)
        } else {
            (Vec::new(), Vec::new())
        };
        XlsxSheetView {
            sheet_names: Vec::new(),
            sheet_index: 0,
            col_widths,
            default_row_height,
            row_heights,
            row_count,
            rows: out_rows,
            merges,
            styles,
            truncated: self.truncated,
            total_rows,
            next_row_start: self.next_row_start,
            drawings: Vec::new(),
            file_stamp: None,
            read_only: None,
            formulas_stale: false,
        }
    }
}

/// 응답 styles 에 넣고 번호를 돌려준다(기본 스타일이면 None). 같은 모양은 한 번만 — 조건부 서식 색조는 칸마다 색이 달라
/// cellXfs 번호로는 묶을 수 없어 모양 자체로 묶는다.
fn register_response_style(styles: &mut Vec<XlsxCellStyle>, keys: &mut HashMap<String, u32>, style: XlsxCellStyle) -> Option<u32> {
    if style == XlsxCellStyle::default() {
        return None;
    }
    let key = format!("{style:?}");
    Some(*keys.entry(key).or_insert_with(|| {
        styles.push(style);
        (styles.len() - 1) as u32
    }))
}

/// 조각 상한은 읽는 **도중** 건다 — 다 읽고 자르면 큰 시트에서 메모리가 먼저 터진다. 조각 밖의 행도 끝까지 훑지만
/// (시트 전체의 `rowCount` · 뒤쪽 `<mergeCells>` · 조건부 서식 값) 셀은 버린다.
fn parse_sheet(xml: &[u8], ctx: &SheetContext, acc: &mut SheetAcc) -> PartResult<()> {
    let mut reader = xml_reader(xml);
    let mut next_row = 0u32;
    loop {
        let (e, empty) = match reader.read_event().map_err(|e| e.to_string())? {
            Event::Start(e) => (e, false),
            Event::Empty(e) => (e, true),
            Event::Eof => return Ok(()),
            _ => continue,
        };
        match e.local_name().as_ref() {
            b"dimension" => {
                let a = attrs(&e)?;
                acc.dimension_rows = attr(&a, "ref").and_then(parse_range).map(|m| m.r2 + 1);
            }
            b"sheetFormatPr" => {
                let a = attrs(&e)?;
                acc.default_col_width = attr(&a, "defaultColWidth").map(|v| parse_f64(v, "defaultColWidth")).transpose()?;
                acc.default_row_pt = attr(&a, "defaultRowHeight").map(|v| parse_f64(v, "defaultRowHeight")).transpose()?;
            }
            b"col" => {
                let a = attrs(&e)?;
                acc.cols.push(ColDef {
                    min: parse_u32(attr(&a, "min").unwrap_or("1"), "col min")?,
                    max: parse_u32(attr(&a, "max").unwrap_or("1"), "col max")?,
                    width: attr(&a, "width").map(|v| parse_f64(v, "col width")).transpose()?,
                    hidden: matches!(attr(&a, "hidden"), Some("1" | "true")),
                });
            }
            b"mergeCell" => {
                let a = attrs(&e)?;
                if let Some(m) = attr(&a, "ref").and_then(parse_range) {
                    acc.merges.push(m);
                }
            }
            b"row" => {
                let a = attrs(&e)?;
                let r = match attr(&a, "r") {
                    Some(v) => parse_u32(v, "row number")?.saturating_sub(1),
                    None => next_row,
                };
                next_row = r + 1;
                acc.seen_rows = acc.seen_rows.max(r + 1);
                let hidden = matches!(attr(&a, "hidden"), Some("1" | "true"));
                let ht = attr(&a, "ht").map(|v| parse_f64(v, "row height")).transpose()?.map(pt_to_px);
                match (hidden, ht) {
                    (true, _) => acc.row_heights.push(XlsxRowHeight { r, h: 0.0 }),
                    (false, Some(px)) if (px - acc.default_row_px()).abs() > 0.01 => {
                        acc.row_heights.push(XlsxRowHeight { r, h: px })
                    }
                    _ => {}
                }
                if !empty {
                    let cells = parse_row_cells(&mut reader, r, ctx, acc)?;
                    acc.take_row(r, cells, ctx);
                }
            }
            _ => {}
        }
    }
}

/// `<row>` 여는 태그 뒤 ~ `</row>`.
fn parse_row_cells(reader: &mut Reader<&[u8]>, row: u32, ctx: &SheetContext, acc: &mut SheetAcc) -> PartResult<Vec<SheetCell>> {
    let limits = ctx.limits;
    let mut cells = Vec::new();
    let mut next_col = 0u32;
    loop {
        let (e, empty) = match reader.read_event().map_err(|e| e.to_string())? {
            Event::Start(e) => (e, false),
            Event::Empty(e) => (e, true),
            Event::End(e) if e.local_name().as_ref() == b"row" => return Ok(cells),
            Event::Eof => return Err("unexpected end of XML inside <row>".into()),
            _ => continue,
        };
        if e.local_name().as_ref() != b"c" {
            if !empty {
                reader.read_to_end(e.name()).map_err(|e| e.to_string())?;
            }
            continue;
        }
        let a = attrs(&e)?;
        let col = match attr(&a, "r") {
            Some(r) => parse_cell_ref(r).ok_or_else(|| format!("invalid cell reference '{r}'"))?.0,
            None => next_col,
        };
        next_col = col + 1;
        if col >= limits.cols {
            acc.truncated = true;
            if !empty {
                reader.read_to_end(e.name()).map_err(|e| e.to_string())?;
            }
            continue;
        }
        let (mut formula, mut value, mut inline) = (None, None, None);
        if !empty {
            loop {
                match reader.read_event().map_err(|e| e.to_string())? {
                    Event::Start(child) => match child.local_name().as_ref() {
                        b"f" => formula = Some(read_text(reader)?),
                        b"v" => value = Some(read_text(reader)?),
                        b"is" => inline = Some(read_rich_text(reader)?),
                        _ => {
                            reader.read_to_end(child.name()).map_err(|e| e.to_string())?;
                        }
                    },
                    Event::End(end) if end.local_name().as_ref() == b"c" => break,
                    Event::Eof => return Err("unexpected end of XML inside <c>".into()),
                    _ => {}
                }
            }
        }
        let xf = attr(&a, "s").map(|v| parse_u32(v, "style index")).transpose()?.map(|v| v as usize);
        let fmt = ctx.styles.num_fmt(xf);
        let value = value.unwrap_or_default();
        let at = || format!("{}{}", col_letters(col), row + 1);
        // num = 조건부 서식이 숫자로 비교할 값(날짜는 일련번호). edit = 편집 원문(아래에서 v 와 같으면 버린다).
        let (v, k, num, edit) = match attr(&a, "t").unwrap_or("n") {
            "s" => {
                let i = parse_u32(&value, "shared string index")? as usize;
                let text = ctx.shared.get(i).ok_or_else(|| format!("shared string {i} out of range at {}", at()))?;
                (format_text(text, fmt), XlsxCellKind::Text, None, Some(text.clone()))
            }
            "inlineStr" => {
                let text = inline.unwrap_or_default();
                (format_text(&text, fmt), XlsxCellKind::Text, None, Some(text))
            }
            "str" => (format_text(&value, fmt), XlsxCellKind::Text, None, Some(value)),
            "b" => ((if value.trim() == "1" { "TRUE" } else { "FALSE" }).to_string(), XlsxCellKind::Bool, None, None),
            "e" => (value, XlsxCellKind::Error, None, None),
            "d" => match iso_to_serial(&value, ctx.date1904) {
                Some(serial) => {
                    let edit = xlsx_cell_edit_text(serial, fmt, ctx.date1904);
                    (format_number(serial, fmt, ctx.date1904), XlsxCellKind::Number, Some(serial), Some(edit))
                }
                None => (value, XlsxCellKind::Number, None, None),
            },
            _ if value.trim().is_empty() => (String::new(), XlsxCellKind::Number, None, None),
            _ => {
                let n = parse_f64(&value, "number").map_err(|e| format!("{e} at {}", at()))?;
                let edit = xlsx_cell_edit_text(n, fmt, ctx.date1904);
                (format_number(n, fmt, ctx.date1904), XlsxCellKind::Number, Some(n), Some(edit))
            }
        };
        if !v.is_empty() && ctx.cond.wants(row, col) {
            let error = k == XlsxCellKind::Error;
            acc.cf_values.insert((row, col), CfCellValue { num, text: v.clone(), error });
        }
        // 공유 수식을 따라 쓰는 셀은 `<f t="shared" si="0"/>` 처럼 본문이 비어 있다 — 원문이 없으니 보여 주지 않는다.
        let f = formula.filter(|f| !f.is_empty());
        if v.is_empty() && f.is_none() && !xf.is_some_and(|xf| acc.base_style(xf, ctx).shows_when_empty()) {
            continue;
        }
        let e = edit.filter(|e| f.is_none() && *e != v);
        cells.push(SheetCell { c: col, v, k, f, xf, e });
    }
}

pub(super) fn col_letters(col: u32) -> String {
    let mut n = col + 1;
    let mut out = Vec::new();
    while n > 0 {
        let rem = (n - 1) % 26;
        out.push(b'A' + rem as u8);
        n = (n - 1) / 26;
    }
    out.reverse();
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Cursor, Write};

    #[test]
    fn xlsx_cell_ref_and_range() {
        assert_eq!(parse_cell_ref("AB12"), Some((27, 11)));
        assert_eq!(parse_cell_ref("A1"), Some((0, 0)));
        assert_eq!(parse_cell_ref("$C$3"), Some((2, 2)));
        assert_eq!(parse_cell_ref("A0"), None);
        assert_eq!(parse_cell_ref("12"), None);
        assert_eq!(parse_range("B2:A1"), Some(XlsxMerge { r1: 0, c1: 0, r2: 1, c2: 1 }));
        assert_eq!(col_letters(27), "AB");
        assert_eq!(col_letters(0), "A");
    }

    #[test]
    fn xlsx_shared_strings_rules() {
        let xml = r#"<sst xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
            <si><r><t>東京</t></r><rPh sb="0" eb="2"><t>トウキョウ</t></rPh><phoneticPr fontId="1"/></si>
            <si><t>a_x000D_b</t></si>
            <si><t xml:space="preserve">  pad  </t></si>
            <si><t>R&amp;D</t></si>
            <si><r><rPr><b/></rPr><t>bold</t></r><r><t xml:space="preserve"> plain</t></r></si>
            <si/>
            <si><t>_x005F_x000D_</t></si>
        </sst>"#;
        let got = parse_shared_strings(xml.as_bytes()).unwrap();
        assert_eq!(got, ["東京", "a\rb", "  pad  ", "R&D", "bold plain", "", "_x000D_"]);
    }

    #[test]
    fn xlsx_theme_tint_colors() {
        let theme = default_theme();
        let palette = Palette { theme: &theme, indexed: &[] };
        let close = |got: Option<String>, want: (u8, u8, u8)| {
            let (r, g, b) = hex_rgb(&got.clone().unwrap()[1..]).unwrap();
            let near = |a: u8, b: u8| (a as i32 - b as i32).abs() <= 1;
            assert!(near(r, want.0) && near(g, want.1) && near(b, want.2), "{got:?} vs {want:?}");
        };
        close(palette.resolve(&ColorRef::Theme(0, -0.249977111117893)), (0xbf, 0xbf, 0xbf));
        close(palette.resolve(&ColorRef::Theme(1, 0.499984740745262)), (0x7f, 0x7f, 0x7f));
        assert_eq!(palette.resolve(&ColorRef::Rgb("FFFF0000".into())).as_deref(), Some("#ff0000"));
        assert_eq!(palette.resolve(&ColorRef::Indexed(10)).as_deref(), Some("#ff0000"));
        assert_eq!(palette.resolve(&ColorRef::Theme(4, 0.0)).as_deref(), Some("#4472c4"));
    }

    #[test]
    fn xlsx_resolve_part_paths() {
        assert_eq!(resolve_part("xl/", "worksheets/sheet1.xml"), "xl/worksheets/sheet1.xml");
        assert_eq!(resolve_part("xl/", "/xl/worksheets/sheet2.xml"), "xl/worksheets/sheet2.xml");
        assert_eq!(resolve_part("xl/", "../customXml/item1.xml"), "customXml/item1.xml");
    }

    const WORKBOOK_XML: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
<workbookPr/>
<sheets>
<sheet name="첫 시트" sheetId="1" r:id="rId1"/>
<sheet name="Hidden" sheetId="2" state="hidden" r:id="rId2"/>
<sheet name="Second" sheetId="3" r:id="rId3"/>
</sheets></workbook>"#;

    const RELS_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>
<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet2.xml"/>
<Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="/xl/worksheets/sheet3.xml"/>
<Relationship Id="rId4" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>
<Relationship Id="rId5" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/sharedStrings" Target="sharedStrings.xml"/>
<Relationship Id="rId6" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink" Target="https://example.com" TargetMode="External"/>
</Relationships>"#;

    // xf 0 기본 · 1 날짜(id 14) · 2 굵게+노란 배경 · 3 테두리만 · 4 사용자 서식 "#,##0.00"
    const STYLES_XML: &str = r##"<?xml version="1.0" encoding="UTF-8"?>
<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
<numFmts count="1"><numFmt numFmtId="164" formatCode="#,##0.00"/></numFmts>
<fonts count="2">
<font><sz val="11"/><color theme="1"/><name val="Calibri"/></font>
<font><b/><sz val="14"/><color rgb="FFFF0000"/><name val="Calibri"/></font>
</fonts>
<fills count="3">
<fill><patternFill patternType="none"/></fill>
<fill><patternFill patternType="gray125"/></fill>
<fill><patternFill patternType="solid"><fgColor rgb="FFFFFF00"/><bgColor indexed="64"/></patternFill></fill>
</fills>
<borders count="2">
<border><left/><right/><top/><bottom/><diagonal/></border>
<border><left style="thin"><color indexed="64"/></left><right style="medium"><color rgb="FF0000FF"/></right><top style="dashed"/><bottom style="double"><color theme="4"/></bottom><diagonal/></border>
</borders>
<cellStyleXfs count="1"><xf numFmtId="0" fontId="1" fillId="2" borderId="1"/></cellStyleXfs>
<cellXfs count="5">
<xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0"/>
<xf numFmtId="14" fontId="0" fillId="0" borderId="0" xfId="0" applyNumberFormat="1"/>
<xf numFmtId="0" fontId="1" fillId="2" borderId="0" xfId="0"><alignment horizontal="center" vertical="center" wrapText="1"/></xf>
<xf numFmtId="0" fontId="0" fillId="0" borderId="1" xfId="0"/>
<xf numFmtId="164" fontId="0" fillId="0" borderId="0" xfId="0"/>
</cellXfs>
<dxfs count="1"><dxf><font><b/></font><fill><patternFill><bgColor rgb="FF00FF00"/></patternFill></fill></dxf></dxfs>
</styleSheet>"##;

    const SHARED_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<sst xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" count="2" uniqueCount="2">
<si><t>Name</t></si><si><r><t>東京</t></r><rPh sb="0" eb="2"><t>トウキョウ</t></rPh></si>
</sst>"#;

    const SHEET1_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
<dimension ref="A1:D6"/>
<sheetFormatPr defaultRowHeight="15"/>
<cols><col min="1" max="1" width="20" customWidth="1"/><col min="3" max="3" width="9" hidden="1"/></cols>
<sheetData>
<row r="1" ht="30" customHeight="1"><c r="A1" t="s" s="2"><v>0</v></c><c r="B1" t="s"><v>1</v></c></row>
<row r="2"><c r="A2" s="1"><v>45000</v></c><c r="B2" s="4"><v>1234.5</v></c><c r="C2"><f>A2+1</f><v>45001</v></c><c r="D2" t="b"><v>1</v></c></row>
<row r="3" hidden="1"><c r="A3" t="str"><f>"x"&amp;"y"</f><v>xy</v></c><c r="B3" t="e"><v>#DIV/0!</v></c></row>
<row r="4"><c r="B4" s="3"/><c r="C4" s="0"/><c r="D4" t="inlineStr"><is><t>inline</t></is></c></row>
<row r="6"><c r="A6"><v>6</v></c></row>
</sheetData>
<mergeCells count="1"><mergeCell ref="A1:A2"/></mergeCells>
</worksheet>"#;

    const SHEET3_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
<sheetData><row r="1"><c r="A1"><v>3</v></c></row><row r="2"><c r="A2"><v>4</v></c></row></sheetData>
</worksheet>"#;

    fn build_xlsx() -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        for (name, body) in [
            ("[Content_Types].xml", "<Types/>"),
            ("xl/workbook.xml", WORKBOOK_XML),
            ("xl/_rels/workbook.xml.rels", RELS_XML),
            ("xl/styles.xml", STYLES_XML),
            ("xl/sharedStrings.xml", SHARED_XML),
            ("xl/worksheets/sheet1.xml", SHEET1_XML),
            ("xl/worksheets/sheet2.xml", SHEET3_XML),
            ("xl/worksheets/sheet3.xml", SHEET3_XML),
        ] {
            zip.start_file(name, opts).unwrap();
            zip.write_all(body.as_bytes()).unwrap();
        }
        zip.finish().unwrap().into_inner()
    }

    fn cell<'a>(view: &'a XlsxSheetView, r: u32, c: u32) -> Option<&'a XlsxCell> {
        view.rows.iter().find(|row| row.r == r)?.cells.iter().find(|cell| cell.c == c)
    }

    #[test]
    fn xlsx_read_sheet_end_to_end() {
        let bytes = build_xlsx();
        let view = read_xlsx_sheet(&bytes, 0, 0).unwrap();
        assert_eq!(view.sheet_names, ["첫 시트", "Second"], "숨김 시트는 빠진다");
        assert_eq!(view.sheet_index, 0);
        assert!(!view.truncated);
        assert_eq!(view.total_rows, 6);
        assert_eq!(view.row_count, 6);
        assert_eq!(view.col_widths, [145, 64, 0, 64]);
        assert_eq!(view.default_row_height, 20.0);
        assert_eq!(view.row_heights, [XlsxRowHeight { r: 0, h: 40.0 }, XlsxRowHeight { r: 2, h: 0.0 }]);
        assert_eq!(view.merges, [XlsxMerge { r1: 0, c1: 0, r2: 1, c2: 0 }]);

        let a1 = cell(&view, 0, 0).unwrap();
        assert_eq!((a1.v.as_str(), a1.k), ("Name", XlsxCellKind::Text));
        let bold = &view.styles[a1.s.unwrap() as usize];
        assert!(bold.bold && bold.wrap);
        assert_eq!(bold.bg.as_deref(), Some("#ffff00"));
        assert_eq!(bold.color.as_deref(), Some("#ff0000"));
        assert_eq!(bold.font_size, Some(14.0));
        assert_eq!(bold.font_name, None, "기본 글꼴과 같은 이름은 뺀다");
        assert_eq!((bold.h_align, bold.v_align), (Some(XlsxHAlign::Center), Some(XlsxVAlign::Middle)));
        assert_eq!(cell(&view, 0, 1).unwrap().v, "東京");
        assert_eq!(cell(&view, 0, 1).unwrap().s, None);

        let a2 = cell(&view, 1, 0).unwrap();
        assert_eq!((a2.v.as_str(), a2.k, a2.s), ("2023-03-15", XlsxCellKind::Number, None), "날짜 서식만 있는 스타일은 기본 스타일");
        assert_eq!(cell(&view, 1, 1).unwrap().v, "1,234.50");
        let c2 = cell(&view, 1, 2).unwrap();
        assert_eq!((c2.v.as_str(), c2.f.as_deref()), ("45001", Some("A2+1")));
        assert_eq!((cell(&view, 1, 3).unwrap().v.as_str(), cell(&view, 1, 3).unwrap().k), ("TRUE", XlsxCellKind::Bool));

        let a3 = cell(&view, 2, 0).unwrap();
        assert_eq!((a3.v.as_str(), a3.k, a3.f.as_deref()), ("xy", XlsxCellKind::Text, Some("\"x\"&\"y\"")));
        assert_eq!((cell(&view, 2, 1).unwrap().v.as_str(), cell(&view, 2, 1).unwrap().k), ("#DIV/0!", XlsxCellKind::Error));

        let b4 = cell(&view, 3, 1).expect("테두리만 있는 빈 셀도 넣는다");
        assert_eq!(b4.v, "");
        let border = &view.styles[b4.s.unwrap() as usize];
        assert_eq!(border.border_left, Some(XlsxBorder { color: "#000000".into(), width: 1, line: XlsxBorderLine::Solid }));
        assert_eq!(border.border_right, Some(XlsxBorder { color: "#0000ff".into(), width: 2, line: XlsxBorderLine::Solid }));
        assert_eq!(border.border_top.as_ref().map(|b| b.line), Some(XlsxBorderLine::Dashed));
        assert_eq!(border.border_bottom, Some(XlsxBorder { color: "#4472c4".into(), width: 3, line: XlsxBorderLine::Double }));
        assert!(cell(&view, 3, 2).is_none(), "값도 모양도 없는 셀은 뺀다");
        assert_eq!(cell(&view, 3, 3).unwrap().v, "inline");
        assert!(view.rows.iter().all(|r| r.r != 4), "빈 행은 생략");
        assert_eq!(view.styles.len(), 2, "응답이 쓰는 스타일만");

        let json = serde_json::to_value(&view).unwrap();
        assert!(json.get("sheetNames").is_some() && json.get("rowHeights").is_some() && json.get("totalRows").is_some());
        assert_eq!(json["rows"][0]["cells"][0]["k"], "s");
        assert!(json["rows"][0]["cells"][1].get("s").is_none());
        assert_eq!(json["styles"][0]["hAlign"], "center");

        let second = read_xlsx_sheet(&bytes, 1, 0).unwrap();
        assert_eq!(second.sheet_index, 1);
        assert_eq!(cell(&second, 1, 0).unwrap().v, "4");
        assert_eq!(second.total_rows, 2, "dimension 이 없으면 본 마지막 행");
        assert_eq!(read_xlsx_sheet(&bytes, 9, 0).unwrap().sheet_index, 0, "범위 밖은 0");
    }

    #[test]
    fn xlsx_read_sheet_limits_truncate() {
        // 열 상한만 truncated, 행 · 셀 상한은 조각을 끊고 nextRowStart 를 준다(행 중간에서 자르지 않는다).
        let bytes = build_xlsx();
        let limits = XlsxLimits { rows: 2, cols: 2, cells: 3 };
        let view = read_xlsx_sheet_limited(&bytes, 0, 0, limits).unwrap();
        assert!(view.truncated);
        assert_eq!(view.total_rows, 6);
        assert_eq!(view.row_count, 6, "rowCount 는 시트 전체");
        assert_eq!(view.col_widths.len(), 2);
        assert_eq!(view.rows.iter().map(|r| (r.r, r.cells.len())).collect::<Vec<_>>(), [(0, 2)], "2행째를 넣으면 셀 4개");
        assert_eq!(view.next_row_start, Some(1));
        assert!(view.row_heights.iter().all(|h| h.r < 6));
        let chunks: Vec<(Vec<u32>, Option<u32>)> = [1, 2, 5]
            .iter()
            .map(|&start| {
                let v = read_xlsx_sheet_limited(&bytes, 0, start, limits).unwrap();
                (v.rows.iter().map(|r| r.r).collect(), v.next_row_start)
            })
            .collect();
        assert_eq!(chunks, [(vec![1], Some(2)), (vec![2, 3], Some(5)), (vec![5], None)]);
    }

    fn zip_parts(parts: &[(&str, String)]) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        for (name, body) in parts {
            zip.start_file(*name, opts).unwrap();
            zip.write_all(body.as_bytes()).unwrap();
        }
        zip.finish().unwrap().into_inner()
    }

    const ONE_SHEET_WORKBOOK: &str = r#"<workbook xmlns:r="r"><sheets><sheet name="S" sheetId="1" r:id="rId1"/></sheets></workbook>"#;

    /// 시트 하나 + (있으면) styles.xml · theme/theme1.xml
    fn workbook_rels(with_styles: bool) -> String {
        let styles = if with_styles {
            r#"<Relationship Id="rId2" Type="x/styles" Target="styles.xml"/><Relationship Id="rId3" Type="x/theme" Target="theme/theme1.xml"/>"#
        } else {
            ""
        };
        format!(r#"<Relationships><Relationship Id="rId1" Type="x/worksheet" Target="worksheets/sheet1.xml"/>{styles}</Relationships>"#)
    }

    const TEST_THEME_XML: &str = r#"<a:theme xmlns:a="a"><a:themeElements><a:clrScheme name="t">
<a:dk1><a:sysClr val="windowText" lastClr="000000"/></a:dk1><a:lt1><a:sysClr val="window" lastClr="FFFFFF"/></a:lt1>
<a:dk2><a:srgbClr val="44546A"/></a:dk2><a:lt2><a:srgbClr val="E7E6E6"/></a:lt2>
<a:accent1><a:srgbClr val="4472C4"/></a:accent1><a:accent2><a:srgbClr val="ED7D31"/></a:accent2><a:accent3><a:srgbClr val="A5A5A5"/></a:accent3>
<a:accent4><a:srgbClr val="FFC000"/></a:accent4><a:accent5><a:srgbClr val="5B9BD5"/></a:accent5><a:accent6><a:srgbClr val="70AD47"/></a:accent6>
<a:hlink><a:srgbClr val="0563C1"/></a:hlink><a:folHlink><a:srgbClr val="954F72"/></a:folHlink></a:clrScheme></a:themeElements></a:theme>"#;

    const DRAWING_SHEET_RELS: &str =
        r#"<Relationships><Relationship Id="rId1" Type="x/drawing" Target="../drawings/drawing1.xml"/></Relationships>"#;

    fn pic_anchor(col: u32, row: u32, rid: &str) -> String {
        format!(
            r#"<xdr:oneCellAnchor><xdr:from><xdr:col>{col}</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>{row}</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from><xdr:ext cx="952500" cy="476250"/><xdr:pic><xdr:blipFill><a:blip r:embed="{rid}"/></xdr:blipFill></xdr:pic><xdr:clientData/></xdr:oneCellAnchor>"#
        )
    }

    /// A열에 값 하나씩인 행들(`rows` 는 0 기반 행 번호) + 병합 · 열 너비 · 그림 하나.
    fn numbered_rows_xlsx(rows: &[u32], cells_per_row: u32) -> Vec<u8> {
        let body: String = rows
            .iter()
            .map(|r| {
                let cells: String = (0..cells_per_row).map(|c| format!(r#"<c r="{}{}"><v>{}</v></c>"#, col_letters(c), r + 1, r + 1)).collect();
                format!(r#"<row r="{}">{cells}</row>"#, r + 1)
            })
            .collect();
        let sheet = format!(
            r#"<worksheet xmlns:r="r"><cols><col min="1" max="1" width="20"/></cols><sheetData>{body}</sheetData><mergeCells><mergeCell ref="C1:D2"/></mergeCells><drawing r:id="rId1"/></worksheet>"#
        );
        let drawing = format!(r#"<xdr:wsDr xmlns:xdr="x" xmlns:a="a" xmlns:r="r">{}</xdr:wsDr>"#, pic_anchor(0, 0, "rId1"));
        zip_parts(&[
            ("xl/workbook.xml", ONE_SHEET_WORKBOOK.into()),
            ("xl/_rels/workbook.xml.rels", workbook_rels(false)),
            ("xl/worksheets/sheet1.xml", sheet),
            ("xl/worksheets/_rels/sheet1.xml.rels", DRAWING_SHEET_RELS.into()),
            ("xl/drawings/drawing1.xml", drawing),
            (
                "xl/drawings/_rels/drawing1.xml.rels",
                r#"<Relationships><Relationship Id="rId1" Type="x/image" Target="../media/image1.png"/></Relationships>"#.into(),
            ),
            ("xl/media/image1.png", "png".into()),
        ])
    }

    fn chunk_rows(view: &XlsxSheetView) -> Vec<u32> {
        view.rows.iter().map(|r| r.r).collect()
    }

    #[test]
    fn xlsx_read_sheet_row_chunks() {
        let limits = XlsxLimits { rows: 5, cols: 1_024, cells: 200_000 };
        let bytes = numbered_rows_xlsx(&(0..12).collect::<Vec<_>>(), 1);
        let read = |start: u32| read_xlsx_sheet_limited(&bytes, 0, start, limits).unwrap();

        let first = read(0);
        assert_eq!((chunk_rows(&first), first.next_row_start), ((0..5).collect(), Some(5)));
        assert_eq!(first.merges.len(), 1);
        assert_eq!(first.col_widths, [145, 64, 64, 64]);
        assert_eq!(first.drawings.len(), 1);
        assert_eq!(first.sheet_names, ["S"]);
        let second = read(5);
        assert_eq!((chunk_rows(&second), second.next_row_start), ((5..10).collect(), Some(10)));
        let third = read(10);
        assert_eq!((chunk_rows(&third), third.next_row_start), (vec![10, 11], None));
        for v in [&first, &second, &third] {
            assert_eq!((v.row_count, v.total_rows), (12, 12), "rowCount · totalRows 는 시트 전체");
            assert!(!v.truncated);
        }
        for v in [&second, &third] {
            assert!(v.merges.is_empty() && v.col_widths.is_empty() && v.drawings.is_empty() && v.sheet_names.is_empty());
            assert!(v.row_heights.is_empty());
            assert!(!v.rows.is_empty());
        }
        let json = serde_json::to_value(&second).unwrap();
        assert_eq!(json["nextRowStart"], 10);
        assert!(serde_json::to_value(&third).unwrap().get("nextRowStart").is_none(), "마지막 조각은 키가 없다");

        let beyond = read(40);
        assert!(beyond.rows.is_empty() && beyond.next_row_start.is_none());
        assert_eq!(beyond.row_count, 12);
    }

    #[test]
    fn xlsx_read_sheet_row_chunks_skip_nothing() {
        // 빈 행(값 없는 <row> · 아예 없는 행)이 섞여도 조각을 이으면 내용 행이 빠짐없이 한 번씩.
        let limits = XlsxLimits { rows: 3, cols: 1_024, cells: 200_000 };
        let content = [0u32, 1, 3, 4, 6, 7, 8, 20];
        let bytes = numbered_rows_xlsx(&content, 1);
        let mut seen = Vec::new();
        let mut start = Some(0);
        let mut calls = 0;
        while let Some(s) = start {
            let v = read_xlsx_sheet_limited(&bytes, 0, s, limits).unwrap();
            assert!(v.rows.len() <= 3);
            seen.extend(chunk_rows(&v));
            start = v.next_row_start;
            calls += 1;
            assert!(calls < 10);
        }
        assert_eq!(seen, content);

        // 셀 상한: 행마다 셀 2개, 상한 3 → 한 조각에 한 행(행을 반으로 자르지 않는다).
        let bytes = numbered_rows_xlsx(&[0, 1, 2], 2);
        let tight = XlsxLimits { rows: 5, cols: 1_024, cells: 3 };
        let v = read_xlsx_sheet_limited(&bytes, 0, 0, tight).unwrap();
        assert_eq!(v.rows.iter().map(|r| (r.r, r.cells.len())).collect::<Vec<_>>(), [(0, 2)]);
        assert_eq!(v.next_row_start, Some(1));
    }

    #[test]
    fn xlsx_read_sheet_condfmt_stats_span_all_chunks() {
        // A1:A10 top10 rank 2 · B1:B10 2색 색조 — 둘 다 범위 전체 값이 기준이다.
        let rows: Vec<u32> = (0..10).collect();
        let tail = r#"<conditionalFormatting sqref="B1:B10"><cfRule type="colorScale" priority="1"><colorScale><cfvo type="min"/><cfvo type="max"/><color rgb="FFFFFFFF"/><color rgb="FFFF0000"/></colorScale></cfRule></conditionalFormatting><conditionalFormatting sqref="A1:A10"><cfRule type="top10" priority="2" rank="2" dxfId="0"/></conditionalFormatting>"#;
        let bytes = {
            let mut parts: Vec<(&str, String)> = Vec::new();
            let body: String =
                rows.iter().map(|r| format!(r#"<row r="{0}"><c r="A{0}"><v>{0}</v></c><c r="B{0}"><v>{0}</v></c></row>"#, r + 1)).collect();
            parts.push(("xl/workbook.xml", ONE_SHEET_WORKBOOK.into()));
            parts.push(("xl/_rels/workbook.xml.rels", workbook_rels(true)));
            parts.push(("xl/worksheets/sheet1.xml", format!("<worksheet><sheetData>{body}</sheetData>{tail}</worksheet>")));
            parts.push(("xl/styles.xml", CF_STYLES_XML.into()));
            parts.push(("xl/theme/theme1.xml", TEST_THEME_XML.into()));
            zip_parts(&parts)
        };
        let limits = XlsxLimits { rows: 5, cols: 1_024, cells: 200_000 };
        let first = read_xlsx_sheet_limited(&bytes, 0, 0, limits).unwrap();
        let b5 = cell(&first, 4, 1).unwrap();
        // 값 5 의 위치는 1~10 기준 (5-1)/9 — 조각(1~5)만 봤다면 끝 색 #ff0000 이 된다.
        assert_eq!(first.styles[b5.s.unwrap() as usize].bg.as_deref(), Some("#ff8e8e"));
        assert!((0..5).all(|r| cell(&first, r, 0).unwrap().s.is_none()), "top 2 는 9 · 10 — 첫 조각엔 없다");
        let second = read_xlsx_sheet_limited(&bytes, 0, 5, limits).unwrap();
        let top: Vec<u32> = (5..10).filter(|&r| cell(&second, r, 0).unwrap().s.is_some()).collect();
        assert_eq!(top, [8, 9]);
        assert_eq!(second.styles[cell(&second, 9, 1).unwrap().s.unwrap() as usize].bg.as_deref(), Some("#ff0000"));
    }

    // dxf 0 = 빨간 글자 + 분홍 채우기(엑셀 "연한 빨강 채우기" 프리셋), dxf 1 = 노란 채우기
    const CF_STYLES_XML: &str = r#"<styleSheet>
<fonts count="1"><font><sz val="11"/><name val="Calibri"/></font></fonts>
<fills count="2"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill></fills>
<borders count="1"><border/></borders>
<cellXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/></cellXfs>
<dxfs count="2">
<dxf><font><color rgb="FFFF0000"/></font><fill><patternFill><bgColor rgb="FFFFC7CE"/></patternFill></fill></dxf>
<dxf><fill><patternFill patternType="solid"><fgColor rgb="FFFFFF00"/></patternFill></fill><border><bottom style="thin"><color rgb="FF000000"/></bottom></border></dxf>
</dxfs>
</styleSheet>"#;

    #[test]
    fn xlsx_read_sheet_condfmt_drawing_end_to_end() {
        // 시트 rels 의 rId1 = drawing, drawing rels 의 rId1 = 그림 — 같은 rId 가 다른 대상을 가리킨다.
        let sheet = r#"<worksheet xmlns:r="r"><sheetData>
<row r="1"><c r="A1"><v>150</v></c><c r="B1"><v>50</v></c></row>
<row r="2"><c r="A2"><v>99</v></c><c r="B2"><v>7</v></c></row>
<row r="4"><c r="A4"><v>1</v></c></row>
</sheetData>
<conditionalFormatting sqref="A1:A2"><cfRule type="cellIs" dxfId="0" priority="1" operator="greaterThan"><formula>100</formula></cfRule></conditionalFormatting>
<conditionalFormatting sqref="B1:B4"><cfRule type="containsBlanks" dxfId="1" priority="2"><formula>LEN(TRIM(B1))=0</formula></cfRule></conditionalFormatting>
<conditionalFormatting sqref="A1:A4"><cfRule type="dataBar" priority="3"><dataBar><cfvo type="min"/><cfvo type="max"/><color rgb="FF638EC6"/></dataBar></cfRule></conditionalFormatting>
<drawing r:id="rId1"/></worksheet>"#;
        let drawing = format!(
            r#"<xdr:wsDr xmlns:xdr="x" xmlns:a="a" xmlns:r="r" xmlns:c="c">{}{}
<xdr:twoCellAnchor><xdr:from><xdr:col>1</xdr:col><xdr:colOff>95250</xdr:colOff><xdr:row>2</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from><xdr:to><xdr:col>2</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>5</xdr:row><xdr:rowOff>190500</xdr:rowOff></xdr:to>
<xdr:graphicFrame><xdr:xfrm/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/chart"><c:chart r:id="rId3"/></a:graphicData></a:graphic></xdr:graphicFrame><xdr:clientData/></xdr:twoCellAnchor>
<xdr:twoCellAnchor><xdr:from><xdr:col>0</xdr:col></xdr:from></xdr:twoCellAnchor></xdr:wsDr>"#,
            pic_anchor(1, 1, "rId1"),
            pic_anchor(0, 0, "rId2"),
        );
        let chart = r#"<c:chartSpace xmlns:c="c" xmlns:a="a"><c:chart><c:plotArea><c:barChart><c:barDir val="col"/><c:grouping val="clustered"/>
<c:ser><c:tx><c:v>매출</c:v></c:tx><c:spPr><a:solidFill><a:schemeClr val="accent2"/></a:solidFill></c:spPr>
<c:cat><c:strRef><c:strCache><c:ptCount val="2"/><c:pt idx="0"><c:v>1월</c:v></c:pt><c:pt idx="1"><c:v>2월</c:v></c:pt></c:strCache></c:strRef></c:cat>
<c:val><c:numRef><c:numCache><c:ptCount val="2"/><c:pt idx="0"><c:v>3</c:v></c:pt><c:pt idx="1"><c:v>4</c:v></c:pt></c:numCache></c:numRef></c:val></c:ser>
</c:barChart></c:plotArea></c:chart></c:chartSpace>"#;
        let bytes = zip_parts(&[
            ("xl/workbook.xml", ONE_SHEET_WORKBOOK.into()),
            ("xl/_rels/workbook.xml.rels", workbook_rels(true)),
            ("xl/styles.xml", CF_STYLES_XML.into()),
            ("xl/theme/theme1.xml", TEST_THEME_XML.into()),
            ("xl/worksheets/sheet1.xml", sheet.into()),
            ("xl/worksheets/_rels/sheet1.xml.rels", DRAWING_SHEET_RELS.into()),
            ("xl/drawings/drawing1.xml", drawing),
            (
                "xl/drawings/_rels/drawing1.xml.rels",
                r#"<Relationships><Relationship Id="rId1" Type="x/image" Target="../media/image1.png"/><Relationship Id="rId2" Type="x/image" Target="../media/image2.emf"/><Relationship Id="rId3" Type="x/chart" Target="../charts/chart1.xml"/></Relationships>"#.into(),
            ),
            ("xl/charts/chart1.xml", chart.into()),
            ("xl/media/image1.png", "png".into()),
            ("xl/media/image2.emf", "emf".into()),
        ]);
        let view = read_xlsx_sheet(&bytes, 0, 0).unwrap();
        let json = serde_json::to_value(&view).unwrap();
        let style_of = |r: u32, c: u32| cell(&view, r, c).and_then(|cell| cell.s).map(|s| json["styles"][s as usize].clone());

        // cellIs > 100 → 150 인 칸만 빨간 글자 · 분홍 채우기
        let a1 = style_of(0, 0).unwrap();
        assert_eq!((a1["color"].as_str(), a1["bg"].as_str()), (Some("#ff0000"), Some("#ffc7ce")));
        assert!(style_of(1, 0).is_none());
        // containsBlanks: B3 · B4 는 파일에 없는 칸인데 노란 배경 + 아래 테두리로 v "" 셀이 된다
        for r in [2, 3] {
            let b = cell(&view, r, 1).expect("규칙으로 배경을 얻은 빈 칸");
            assert_eq!((b.v.as_str(), b.k), ("", XlsxCellKind::Number));
            let s = style_of(r, 1).unwrap();
            assert_eq!(s["bg"], "#ffff00");
            assert_eq!(s["borderBottom"]["width"], 1);
        }
        assert!(style_of(0, 1).is_none());
        assert_eq!(view.rows.iter().map(|r| r.r).collect::<Vec<_>>(), [0, 1, 2, 3], "빈 칸만 생긴 3행도 행으로 나온다");
        // dataBar: 150 이 꽉 차고 1 은 바닥, 빈 칸 A3 은 막대 없음
        assert_eq!(json["rows"][0]["cells"][0]["bar"], serde_json::json!({ "pct": 100.0, "color": "#638ec6" }));
        assert_eq!(cell(&view, 3, 0).unwrap().bar.as_ref().map(|b| b.pct), Some(0.0));
        assert!(cell(&view, 2, 0).is_none());
        assert!(json["rows"][1]["cells"][1].get("bar").is_none());

        assert_eq!(view.drawings.len(), 3, "깨진 앵커 하나만 빠진다");
        assert_eq!(
            json["drawings"][0],
            serde_json::json!({ "x": 64.0, "y": 20.0, "w": 100.0, "h": 50.0, "type": "pic", "part": "xl/media/image1.png", "mime": "image/png" })
        );
        assert_eq!(json["drawings"][1]["mime"], "", "emf 는 그릴 수 없다");
        assert_eq!(json["drawings"][1]["part"], "xl/media/image2.emf");
        let chart = &json["drawings"][2];
        assert_eq!((chart["type"].as_str(), chart["x"].as_f64(), chart["y"].as_f64()), (Some("chart"), Some(74.0), Some(40.0)));
        assert_eq!((chart["w"].as_f64(), chart["h"].as_f64()), (Some(54.0), Some(80.0)));
        assert_eq!(chart["chart"]["kind"], "bar");
        assert_eq!(chart["chart"]["series"][0]["values"], serde_json::json!([3.0, 4.0]));
        assert_eq!(chart["chart"]["series"][0]["color"], "#ed7d31", "schemeClr 은 문서 테마로 푼다");
        assert_eq!(chart["chart"]["palette"][0], "#4472c4");
    }

    #[test]
    fn xlsx_read_sheet_edit_text_and_read_only() {
        let bytes = build_xlsx();
        let view = read_xlsx_sheet(&bytes, 0, 0).unwrap();
        assert_eq!(cell(&view, 1, 1).unwrap().v, "1,234.50");
        assert_eq!(cell(&view, 1, 1).unwrap().e.as_deref(), Some("1234.5"), "숫자 서식 칸은 서식 없는 값");
        assert_eq!(cell(&view, 1, 0).unwrap().e, None, "yyyy-mm-dd 날짜는 표시가 곧 편집 원문");
        assert_eq!(cell(&view, 5, 0).unwrap().e, None, "일반 숫자는 표시와 같아 없다");
        assert_eq!(cell(&view, 1, 2).unwrap().e, None, "수식 칸은 화면이 = + f 를 쓴다");
        let b = cell(&view, 1, 3).unwrap();
        assert_eq!((b.v.as_str(), b.e.as_deref()), ("TRUE", None), "참거짓은 표시(TRUE)가 곧 편집 원문이라 e 가 없다");
        assert_eq!(view.read_only, None);
        let json = serde_json::to_value(&view).unwrap();
        assert_eq!(json["rows"][1]["cells"][1]["e"], "1234.5");
        assert!(json.get("readOnly").is_none() && json.get("fileStamp").is_none(), "없으면 키를 뺀다");

        // 다른 겉모습의 날짜 · 시간 칸은 입력 해석이 다시 받는 꼴로
        let dated = zip_parts(&[
            ("xl/workbook.xml", ONE_SHEET_WORKBOOK.into()),
            ("xl/_rels/workbook.xml.rels", workbook_rels(true)),
            ("xl/theme/theme1.xml", TEST_THEME_XML.into()),
            (
                "xl/styles.xml",
                r#"<styleSheet><fonts count="1"><font/></fonts><fills count="1"><fill/></fills><borders count="1"><border/></borders><cellXfs count="3"><xf numFmtId="0"/><xf numFmtId="15"/><xf numFmtId="18"/></cellXfs></styleSheet>"#.into(),
            ),
            (
                "xl/worksheets/sheet1.xml",
                r#"<worksheet><sheetData><row r="1"><c r="A1" s="1"><v>46363</v></c><c r="B1" s="2"><v>0.5625</v></c><c r="C1" s="1"><v>46363.5625</v></c></row></sheetData></worksheet>"#.into(),
            ),
        ]);
        let view = read_xlsx_sheet(&dated, 0, 0).unwrap();
        assert_eq!(cell(&view, 0, 0).unwrap().v, "7-Dec-26");
        assert_eq!(cell(&view, 0, 0).unwrap().e.as_deref(), Some("2026-12-07"));
        assert_eq!(cell(&view, 0, 1).unwrap().e.as_deref(), Some("13:30:00"));
        assert_eq!(cell(&view, 0, 2).unwrap().e.as_deref(), Some("2026-12-07 13:30:00"));

        let protected = zip_parts(&[
            ("xl/workbook.xml", ONE_SHEET_WORKBOOK.into()),
            ("xl/_rels/workbook.xml.rels", workbook_rels(false)),
            (
                "xl/worksheets/sheet1.xml",
                r#"<worksheet><sheetData><row r="1"><c r="A1"><v>1</v></c></row></sheetData><sheetProtection sheet="1" objects="1"/></worksheet>"#.into(),
            ),
        ]);
        let view = read_xlsx_sheet(&protected, 0, 0).unwrap();
        assert_eq!(view.read_only, Some(XlsxReadOnly::Protected));
        assert_eq!(serde_json::to_value(&view).unwrap()["readOnly"], "protected");
        let unlocked = zip_parts(&[
            ("xl/workbook.xml", ONE_SHEET_WORKBOOK.into()),
            ("xl/_rels/workbook.xml.rels", workbook_rels(false)),
            ("xl/worksheets/sheet1.xml", r#"<worksheet><sheetData/><sheetProtection objects="1"/></worksheet>"#.into()),
        ]);
        assert_eq!(read_xlsx_sheet(&unlocked, 0, 0).unwrap().read_only, None, "sheet 속성이 없으면 셀은 잠기지 않는다");
    }

    #[test]
    fn xlsx_read_sheet_rejects_non_zip_and_broken() {
        assert!(matches!(read_xlsx_sheet(b"\xD0\xCF\x11\xE0 not a zip", 0, 0), Err(OoxmlReadError::NotZip(_))));
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        zip.start_file("xl/workbook.xml", zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(b"<workbook><sheets><sheet name='a' r:id='rId1'></sheets>").unwrap();
        let bytes = zip.finish().unwrap().into_inner();
        match read_xlsx_sheet(&bytes, 0, 0) {
            Err(OoxmlReadError::Broken(detail)) => assert!(detail.starts_with("xl/workbook.xml"), "{detail}"),
            other => panic!("{other:?}"),
        }
    }
}
