//! xlsx 셀 편집 저장의 순수 부분 — 원본 바이트 + 편집 목록 → 새 바이트, 그리고 새 바이트를 리더로 다시 읽는 자체 검증.
//! 설계 DOCS/office-viewer-design.md 「④ 수정 · 저장 › 파일을 고치는 규칙」. 파일 IO · 백업 · 원자적 쓰기는 commands/office.rs.
//!
//! 원칙: 고친 칸의 XML 만 바꾸고 나머지는 **바이트 그대로**. 시트 XML 은 흘려 읽으며 위치만 적어 두고, 바꿀 구간만
//! 갈아 끼운다(모르는 요소 · 속성 · 공백을 잃지 않는다). zip 의 다른 항목은 압축된 바이트를 그대로 옮긴다.

use std::collections::{BTreeMap, HashMap};

use quick_xml::events::{BytesStart, Event};
use serde::Deserialize;

use super::ooxml_package::{attr, attrs, open_package, parse_rels, read_part, read_required_part, resolve_part, xml_reader, OoxmlReadError};
use super::ooxml_zip_rewrite::rebuild_ooxml_zip;
use super::xlsx::{
    col_letters, parse_cell_ref, parse_range, parse_styles, parse_workbook, read_xlsx_sheet, sheet_protection_on, StyleSheet,
    XlsxCell, XlsxCellKind, XlsxMerge, XLSX_LIMITS,
};
use super::xlsx_edit_input::{interpret_xlsx_input, XlsxEditInputError, XlsxEditValue};
use super::xlsx_numfmt::{format_number, format_text};

/// 화면이 보내는 편집 하나 — `text` 는 친 그대로(해석은 `interpret_xlsx_input`).
#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct XlsxCellEdit {
    /// 읽기의 sheet_index 와 같은 번호(숨김 시트 제외).
    pub sheet: usize,
    pub r: u32,
    pub c: u32,
    pub text: String,
}

pub const XLSX_EDITS_MAX: usize = 10_000;
const XLSX_SHEET_ROWS: u32 = 1_048_576;

#[derive(Debug, Clone, PartialEq)]
pub enum XlsxWriteError {
    /// 원본을 읽지 못했다(zip 아님 · 암호 · 구형 형식 · 필수 부품이 깨짐).
    Read(OoxmlReadError),
    NoEdits,
    TooManyEdits(usize),
    SheetMissing(usize),
    /// r · c 가 시트 한도 밖이거나, 이 앱의 리더가 읽는 열(1,024) 밖 — 저장 뒤 확인할 수 없는 칸은 고치지 않는다.
    CellOutOfRange { r: u32, c: u32 },
    Input { sheet: String, cell: String, error: XlsxEditInputError },
    Protected { sheet: String },
    /// 시트 부품이 읽기 상한(256MB)에서 끊긴다.
    SheetCut { sheet: String },
    SharedFormulaOwner { sheet: String, cell: String },
    ArrayFormula { sheet: String, cell: String },
    DataTable { sheet: String, cell: String },
    MergedCell { sheet: String, cell: String, top_left: String },
    /// `r` 없는 행 · 칸, 순서가 어긋난 행 · 칸 — 위치를 확신할 수 없어 고치지 않는다.
    LayoutUnsupported { sheet: String, detail: String },
    /// `<workbook/>` 처럼 calcPr 를 넣을 자리가 없는 꼴.
    WorkbookUnsupported(String),
    /// 고쳐야 하는 부품의 XML 이 깨졌다.
    Broken(String),
    Zip(String),
}

/// 저장 뒤 확인할 기대값 — 칸마다 해석된 값과 그 칸의 숫자 서식.
#[derive(Debug, Clone, PartialEq)]
pub struct XlsxAppliedEdit {
    pub sheet: usize,
    pub sheet_name: String,
    pub r: u32,
    pub c: u32,
    pub value: XlsxEditValue,
    pub fmt: String,
}

#[derive(Debug, Clone)]
pub struct XlsxEditOutcome {
    pub bytes: Vec<u8>,
    pub applied: Vec<XlsxAppliedEdit>,
    /// 빼 버린 zip 항목(calcChain).
    pub dropped_parts: Vec<String>,
    pub date1904: bool,
}

fn cell_ref(r: u32, c: u32) -> String {
    format!("{}{}", col_letters(c), r + 1)
}

/// 원본 바이트 + 편집 → 새 바이트. 같은 칸이 두 번 오면 뒤의 것.
pub fn apply_xlsx_cell_edits(original: &[u8], edits: &[XlsxCellEdit]) -> Result<XlsxEditOutcome, XlsxWriteError> {
    if edits.is_empty() {
        return Err(XlsxWriteError::NoEdits);
    }
    if edits.len() > XLSX_EDITS_MAX {
        return Err(XlsxWriteError::TooManyEdits(edits.len()));
    }
    if let Some(e) = edits.iter().find(|e| e.r >= XLSX_SHEET_ROWS || e.c >= XLSX_LIMITS.cols) {
        return Err(XlsxWriteError::CellOutOfRange { r: e.r, c: e.c });
    }
    let mut zip = open_package(original).map_err(XlsxWriteError::Read)?;
    let broken = |part: &str, e: String| XlsxWriteError::Broken(format!("{part}: {e}"));

    const WORKBOOK: &str = "xl/workbook.xml";
    const WORKBOOK_RELS: &str = "xl/_rels/workbook.xml.rels";
    const CONTENT_TYPES: &str = "[Content_Types].xml";
    let workbook_xml = read_required_part(&mut zip, WORKBOOK).map_err(XlsxWriteError::Read)?;
    let workbook = parse_workbook(&workbook_xml).map_err(|e| broken(WORKBOOK, e))?;
    let rels_xml = read_required_part(&mut zip, WORKBOOK_RELS).map_err(XlsxWriteError::Read)?;
    let mut rels = parse_rels(&rels_xml).map_err(|e| broken(WORKBOOK_RELS, e))?;
    rels.retain(|r| !r.external);
    let visible: Vec<_> = workbook.sheets.iter().filter(|s| !s.hidden).collect();

    let styles = match rels.iter().find(|r| r.rel_type.ends_with("/styles")).map(|r| resolve_part("xl/", &r.target)) {
        Some(path) => match read_part(&mut zip, &path).map_err(XlsxWriteError::Read)? {
            Some((xml, false)) => parse_styles(&xml).map_err(|e| broken(&path, e))?,
            Some((_, true)) => return Err(broken(&path, "uncompressed size exceeds 256MB".into())),
            None => StyleSheet::default(),
        },
        None => StyleSheet::default(),
    };

    let mut by_sheet: BTreeMap<usize, BTreeMap<u32, BTreeMap<u32, &str>>> = BTreeMap::new();
    for e in edits {
        if e.sheet >= visible.len() {
            return Err(XlsxWriteError::SheetMissing(e.sheet));
        }
        by_sheet.entry(e.sheet).or_default().entry(e.r).or_default().insert(e.c, e.text.as_str());
    }

    let mut replaced: HashMap<String, Vec<u8>> = HashMap::new();
    let mut applied = Vec::new();
    for (&index, targets) in &by_sheet {
        let sheet = visible[index];
        let part = rels
            .iter()
            .find(|r| r.id == sheet.rel_id)
            .map(|r| resolve_part("xl/", &r.target))
            .ok_or_else(|| broken(WORKBOOK_RELS, format!("relationship {} for sheet '{}' not found", sheet.rel_id, sheet.name)))?;
        let (xml, cut) = read_part(&mut zip, &part)
            .map_err(XlsxWriteError::Read)?
            .ok_or_else(|| broken(&part, "part listed in workbook rels is missing".into()))?;
        if cut {
            return Err(XlsxWriteError::SheetCut { sheet: sheet.name.clone() });
        }
        let ctx = SheetEditContext { index, name: &sheet.name, styles: &styles, date1904: workbook.date1904 };
        let new_xml = rewrite_sheet_xml(&xml, targets, &ctx, &mut applied).map_err(|e| match e {
            SheetEditError::Xml(detail) => broken(&part, detail),
            SheetEditError::Refused(e) => e,
        })?;
        replaced.insert(part, new_xml);
    }

    let new_workbook = workbook_with_full_calc(&workbook_xml).map_err(|e| match e {
        WorkbookCalcError::Unsupported(d) => XlsxWriteError::WorkbookUnsupported(d),
        WorkbookCalcError::Xml(d) => broken(WORKBOOK, d),
    })?;
    replaced.insert(WORKBOOK.to_string(), new_workbook);

    // calcChain: 낡은 계산 순서가 남으면 Excel 이 복구 창을 띄운다 — 빼면 Excel 이 다시 만든다.
    let calc_rel = rels.iter().find(|r| r.rel_type.ends_with("/calcChain")).map(|r| resolve_part("xl/", &r.target));
    let calc_part = calc_rel.unwrap_or_else(|| "xl/calcChain.xml".to_string());
    let mut dropped_parts = Vec::new();
    if zip.index_for_name(&calc_part).is_some() {
        dropped_parts.push(calc_part.clone());
        let is_calc_rel = |e: &BytesStart| -> Result<bool, String> {
            Ok(e.local_name().as_ref() == b"Relationship" && attr(&attrs(e)?, "Type").is_some_and(|t| t.ends_with("/calcChain")))
        };
        if let Some(new_rels) = remove_top_level_elements(&rels_xml, is_calc_rel).map_err(|e| broken(WORKBOOK_RELS, e))? {
            replaced.insert(WORKBOOK_RELS.to_string(), new_rels);
        }
        if let Some((types_xml, false)) = read_part(&mut zip, CONTENT_TYPES).map_err(XlsxWriteError::Read)? {
            let override_name = format!("/{calc_part}");
            let is_calc_override = |e: &BytesStart| -> Result<bool, String> {
                Ok(e.local_name().as_ref() == b"Override"
                    && attr(&attrs(e)?, "PartName").is_some_and(|p| p.eq_ignore_ascii_case(&override_name)))
            };
            if let Some(new_types) = remove_top_level_elements(&types_xml, is_calc_override).map_err(|e| broken(CONTENT_TYPES, e))? {
                replaced.insert(CONTENT_TYPES.to_string(), new_types);
            }
        }
    }
    drop(zip);

    let bytes = rebuild_ooxml_zip(original, &replaced, &dropped_parts).map_err(XlsxWriteError::Zip)?;
    Ok(XlsxEditOutcome { bytes, applied, dropped_parts, date1904: workbook.date1904 })
}

// ───────────────────────── XML 조각 ─────────────────────────

type RawAttrs = Vec<(Vec<u8>, Vec<u8>)>;

/// 속성을 원문(이스케이프된 값) 그대로 — 다시 쓸 때 값의 바이트를 바꾸지 않는다.
fn raw_attrs(e: &BytesStart) -> Result<RawAttrs, String> {
    e.attributes().map(|a| a.map(|a| (a.key.as_ref().to_vec(), a.value.to_vec())).map_err(|e| e.to_string())).collect()
}

fn raw_attr<'a>(attrs: &'a RawAttrs, key: &[u8]) -> Option<&'a [u8]> {
    attrs.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_slice())
}

fn raw_attr_str(attrs: &RawAttrs, key: &[u8]) -> Option<String> {
    raw_attr(attrs, key).map(|v| String::from_utf8_lossy(v).into_owned())
}

fn push_attr(out: &mut Vec<u8>, key: &[u8], raw_value: &[u8]) {
    // 원문이 작은따옴표였다면 값에 `"` 가 날것으로 들어 있을 수 있다.
    let quote = if raw_value.contains(&b'"') { b'\'' } else { b'"' };
    out.push(b' ');
    out.extend_from_slice(key);
    out.push(b'=');
    out.push(quote);
    out.extend_from_slice(raw_value);
    out.push(quote);
}

fn start_tag(qname: &[u8], attrs: &[(Vec<u8>, Vec<u8>)], empty: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(qname.len() + 32);
    out.push(b'<');
    out.extend_from_slice(qname);
    for (k, v) in attrs {
        push_attr(&mut out, k, v);
    }
    out.extend_from_slice(if empty { b"/>" } else { b">" });
    out
}

fn end_tag(qname: &[u8]) -> Vec<u8> {
    [b"</", qname, b">"].concat()
}

pub(super) fn qname_prefix(qname: &[u8]) -> Vec<u8> {
    match qname.iter().position(|&b| b == b':') {
        Some(at) => qname[..=at].to_vec(),
        None => Vec::new(),
    }
}

/// (시작, 끝, 새 바이트) 들을 끼운다. 같은 시작이면 넣은 순서대로(정렬이 안정적이다).
fn apply_splices(src: &[u8], mut splices: Vec<(usize, usize, Vec<u8>)>) -> Vec<u8> {
    splices.sort_by_key(|s| s.0);
    let mut out = Vec::with_capacity(src.len() + splices.iter().map(|s| s.2.len()).sum::<usize>());
    let mut at = 0;
    for (start, end, bytes) in splices {
        out.extend_from_slice(&src[at..start]);
        out.extend_from_slice(&bytes);
        at = end.max(at);
    }
    out.extend_from_slice(&src[at..]);
    out
}

fn xml_escape_text(s: &str) -> String {
    quick_xml::escape::escape(s).into_owned()
}

/// 리더(`decode_ooxml_escapes`)가 `_xHHHH_` 를 문자로 풀므로 그런 꼴의 밑줄은 `_x005F_` 로 적고, XML 이 줄끝을 접는 `\r` 은 `_x000D_` 로.
fn encode_ooxml_text(s: &str) -> String {
    let b = s.as_bytes();
    let looks_escaped = |i: usize| {
        b.len() >= i + 7 && b[i + 1] == b'x' && b[i + 2..i + 6].iter().all(u8::is_ascii_hexdigit) && b[i + 6] == b'_'
    };
    let mut out = String::with_capacity(s.len());
    for (i, ch) in s.char_indices() {
        match ch {
            '_' if looks_escaped(i) => out.push_str("_x005F_"),
            '\r' => out.push_str("_x000D_"),
            _ => out.push(ch),
        }
    }
    out
}

fn xlsx_number_xml(n: f64) -> String {
    if n == 0.0 {
        return "0".into();
    }
    let a = n.abs();
    if !(1e-5..1e16).contains(&a) {
        return format!("{n:e}");
    }
    format!("{n}")
}

// ───────────────────────── 시트 ─────────────────────────

struct SheetEditContext<'a> {
    index: usize,
    name: &'a str,
    styles: &'a StyleSheet,
    date1904: bool,
}

enum SheetEditError {
    Xml(String),
    Refused(XlsxWriteError),
}

impl From<String> for SheetEditError {
    fn from(e: String) -> Self {
        SheetEditError::Xml(e)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum CellFormula {
    None,
    Plain,
    /// `<f t="shared" ref="…">` — 공유 수식의 주인. 따라 쓰는 칸(`<f t="shared" si="0"/>`)은 `Plain` 으로 본다.
    SharedOwner,
    Array,
    DataTable,
}

struct CellScan {
    col: u32,
    start: usize,
    end: usize,
    r_raw: Vec<u8>,
    s_raw: Option<Vec<u8>>,
    formula: CellFormula,
}

struct RowScan {
    start: usize,
    open_end: usize,
    /// `</row>` 의 시작 — 빈 태그 행(`<row …/>`)이면 None.
    close_start: Option<usize>,
    qname: Vec<u8>,
    attrs: RawAttrs,
    cells: Vec<CellScan>,
    /// 칸 배치를 믿을 수 없다(r 없는 칸 · 열 순서 어긋남 · 다른 행 주소).
    bad_cells: Option<String>,
}

enum SheetDataPos {
    Open { close_start: usize },
    /// `<sheetData/>` — 통째로 갈아 끼운다.
    Empty { start: usize, end: usize, attrs: RawAttrs },
}

#[derive(Default)]
struct SheetScan {
    sheet_data_qname: Vec<u8>,
    sheet_data: Option<SheetDataPos>,
    dimension: Option<(usize, usize, Vec<u8>, RawAttrs, bool)>,
    /// 고칠 행 — 행 번호(0 기반) → 위치
    rows: BTreeMap<u32, RowScan>,
    /// 없는 고칠 행을 넣을 자리(그 뒤에 오는 첫 행의 시작 또는 `</sheetData>` 앞)
    insert_at: BTreeMap<u32, usize>,
    col_styles: Vec<(u32, u32, Vec<u8>)>,
    merges: Vec<XlsxMerge>,
    /// 배열 수식 · 데이터 표가 차지하는 범위 — 그 안의 칸은 따로 고칠 수 없다.
    locked: Vec<(XlsxMerge, CellFormula)>,
    protected: bool,
    bad_rows: Option<String>,
}

/// 시트 XML 을 한 번 훑어 고칠 행의 위치와 판정에 필요한 것(병합 · 보호 · 열 스타일 · 배열 범위)을 모은다.
fn scan_sheet_xml(xml: &[u8], target_rows: &[u32]) -> Result<SheetScan, String> {
    let mut reader = xml_reader(xml);
    let mut scan = SheetScan::default();
    let mut depth = 0usize;
    let (mut in_cols, mut in_merges, mut in_sheet_data) = (false, false, false);
    // 지금 행: (행 번호, 고칠 행이면 Some)
    let mut row: Option<(u32, Option<RowScan>)> = None;
    let mut next_row = 0u32;
    let mut prev_row: Option<u32> = None;
    let mut pending = target_rows.iter().copied().peekable();
    let mut cell: Option<CellScan> = None;
    let mut in_cell = false;
    let mut next_col = 0u32;
    loop {
        let before = reader.buffer_position() as usize;
        let event = reader.read_event().map_err(|e| e.to_string())?;
        let after = reader.buffer_position() as usize;
        let (e, empty) = match event {
            Event::Start(e) => (e, false),
            Event::Empty(e) => (e, true),
            Event::End(e) => {
                depth = depth.checked_sub(1).ok_or("unbalanced XML end tag")?;
                let name = e.local_name();
                match (depth, name.as_ref()) {
                    (1, b"cols") => in_cols = false,
                    (1, b"mergeCells") => in_merges = false,
                    (1, b"sheetData") if in_sheet_data => {
                        in_sheet_data = false;
                        for t in pending.by_ref() {
                            scan.insert_at.insert(t, before);
                        }
                        scan.sheet_data = Some(SheetDataPos::Open { close_start: before });
                    }
                    (2, b"row") if in_sheet_data => {
                        if let Some((r, Some(mut rs))) = row.take() {
                            rs.close_start = Some(before);
                            scan.rows.insert(r, rs);
                        }
                    }
                    (3, b"c") if in_cell => {
                        in_cell = false;
                        if let (Some(mut c), Some((_, Some(rs)))) = (cell.take(), row.as_mut()) {
                            c.end = after;
                            rs.cells.push(c);
                        }
                    }
                    _ => {}
                }
                continue;
            }
            Event::Eof => break,
            _ => continue,
        };
        let d = depth;
        if !empty {
            depth += 1;
        }
        let name = e.local_name();
        match (d, name.as_ref()) {
            (1, b"dimension") => scan.dimension = Some((before, after, e.name().as_ref().to_vec(), raw_attrs(&e)?, empty)),
            (1, b"cols") => in_cols = !empty,
            (2, b"col") if in_cols => {
                let a = raw_attrs(&e)?;
                let num = |k: &[u8]| raw_attr_str(&a, k).and_then(|v| v.trim().parse::<u32>().ok());
                if let (Some(min), Some(max), Some(style)) = (num(b"min"), num(b"max"), raw_attr(&a, b"style")) {
                    scan.col_styles.push((min, max, style.to_vec()));
                }
            }
            (1, b"mergeCells") => in_merges = !empty,
            (2, b"mergeCell") if in_merges => {
                if let Some(m) = raw_attr_str(&raw_attrs(&e)?, b"ref").as_deref().and_then(parse_range) {
                    scan.merges.push(m);
                }
            }
            (1, b"sheetProtection") => scan.protected = sheet_protection_on(&attrs(&e)?),
            (1, b"sheetData") => {
                scan.sheet_data_qname = e.name().as_ref().to_vec();
                if empty {
                    scan.sheet_data = Some(SheetDataPos::Empty { start: before, end: after, attrs: raw_attrs(&e)? });
                } else {
                    in_sheet_data = true;
                }
            }
            (2, b"row") if in_sheet_data => {
                let a = raw_attrs(&e)?;
                let r = match raw_attr_str(&a, b"r") {
                    Some(v) => v.trim().parse::<u32>().ok().filter(|n| *n >= 1).ok_or_else(|| format!("invalid row number '{v}'"))? - 1,
                    None => {
                        scan.bad_rows.get_or_insert_with(|| format!("<row> without r near row {}", next_row + 1));
                        next_row
                    }
                };
                if prev_row.is_some_and(|p| r <= p) {
                    scan.bad_rows.get_or_insert_with(|| format!("row {} is out of order", r + 1));
                }
                prev_row = Some(r);
                next_row = r + 1;
                next_col = 0;
                while let Some(&t) = pending.peek() {
                    if t >= r {
                        break;
                    }
                    scan.insert_at.insert(t, before);
                    pending.next();
                }
                let target = pending.peek() == Some(&r);
                if target {
                    pending.next();
                }
                let rs = target.then(|| RowScan {
                    start: before,
                    open_end: after,
                    close_start: None,
                    qname: e.name().as_ref().to_vec(),
                    attrs: a,
                    cells: Vec::new(),
                    bad_cells: None,
                });
                match (empty, rs) {
                    (true, Some(rs)) => {
                        scan.rows.insert(r, rs);
                    }
                    (true, None) => {}
                    (false, rs) => row = Some((r, rs)),
                }
            }
            (3, b"c") if row.is_some() => {
                let Some((r, rs)) = row.as_mut() else { continue };
                in_cell = !empty;
                let Some(rs) = rs.as_mut() else { continue };
                let a = raw_attrs(&e)?;
                let r_raw = raw_attr(&a, b"r").map(<[u8]>::to_vec);
                let col = match r_raw.as_deref().map(String::from_utf8_lossy) {
                    Some(text) => match parse_cell_ref(&text) {
                        Some((c, cr)) => {
                            if cr != *r {
                                rs.bad_cells.get_or_insert_with(|| format!("cell {text} inside row {}", *r + 1));
                            }
                            c
                        }
                        None => return Err(format!("invalid cell reference '{text}'")),
                    },
                    None => {
                        rs.bad_cells.get_or_insert_with(|| format!("<c> without r in row {}", *r + 1));
                        next_col
                    }
                };
                if rs.cells.last().is_some_and(|last| col <= last.col) || cell.is_some() {
                    rs.bad_cells.get_or_insert_with(|| format!("cells out of order in row {}", *r + 1));
                }
                next_col = col + 1;
                let c = CellScan {
                    col,
                    start: before,
                    end: after,
                    r_raw: r_raw.unwrap_or_default(),
                    s_raw: raw_attr(&a, b"s").map(<[u8]>::to_vec),
                    formula: CellFormula::None,
                };
                if empty {
                    rs.cells.push(c);
                } else {
                    cell = Some(c);
                }
            }
            (4, b"f") if in_cell => {
                let a = raw_attrs(&e)?;
                let kind = match raw_attr(&a, b"t") {
                    Some(b"shared") if raw_attr(&a, b"ref").is_some() => CellFormula::SharedOwner,
                    Some(b"array") => CellFormula::Array,
                    Some(b"dataTable") => CellFormula::DataTable,
                    _ => CellFormula::Plain,
                };
                if matches!(kind, CellFormula::Array | CellFormula::DataTable) {
                    if let Some(m) = raw_attr_str(&a, b"ref").as_deref().and_then(parse_range) {
                        scan.locked.push((m, kind));
                    }
                }
                if let Some(c) = cell.as_mut() {
                    c.formula = kind;
                }
            }
            _ => {}
        }
    }
    if in_sheet_data || depth != 0 {
        return Err("unexpected end of XML".into());
    }
    Ok(scan)
}

/// 새 칸의 스타일 — 행 `s`(customFormat="1") → `<cols>` 의 그 열 style → 없음.
fn new_cell_style(row: Option<&RowScan>, scan: &SheetScan, col: u32) -> Option<Vec<u8>> {
    if let Some(rs) = row {
        if matches!(raw_attr(&rs.attrs, b"customFormat"), Some(b"1" | b"true")) {
            if let Some(s) = raw_attr(&rs.attrs, b"s") {
                return Some(s.to_vec());
            }
        }
    }
    scan.col_styles.iter().rev().find(|(min, max, _)| *min <= col + 1 && col < *max).map(|(_, _, s)| s.clone())
}

/// 셀 하나의 새 XML. 비움인데 스타일이 없으면 None(칸을 지운다).
fn cell_xml(prefix: &[u8], r_raw: &[u8], s_raw: Option<&[u8]>, value: &XlsxEditValue) -> Option<Vec<u8>> {
    let el = |local: &str| [prefix, local.as_bytes()].concat();
    let mut out = b"<".to_vec();
    out.extend(el("c"));
    push_attr(&mut out, b"r", r_raw);
    if let Some(s) = s_raw {
        push_attr(&mut out, b"s", s);
    }
    let wrap = |out: &mut Vec<u8>, local: &str, open_attrs: &str, body: &str| {
        out.push(b'<');
        out.extend(el(local));
        out.extend_from_slice(open_attrs.as_bytes());
        out.push(b'>');
        out.extend_from_slice(body.as_bytes());
        out.extend(end_tag(&el(local)));
    };
    match value {
        XlsxEditValue::Clear => {
            s_raw?;
            out.extend_from_slice(b"/>");
            return Some(out);
        }
        XlsxEditValue::Number(n) => {
            out.push(b'>');
            wrap(&mut out, "v", "", &xlsx_number_xml(*n));
        }
        XlsxEditValue::Bool(b) => {
            push_attr(&mut out, b"t", b"b");
            out.push(b'>');
            wrap(&mut out, "v", "", if *b { "1" } else { "0" });
        }
        XlsxEditValue::Formula(f) => {
            out.push(b'>');
            wrap(&mut out, "f", "", &xml_escape_text(f));
        }
        XlsxEditValue::Text(t) => {
            push_attr(&mut out, b"t", b"inlineStr");
            out.push(b'>');
            let ws = |c: char| matches!(c, ' ' | '\t' | '\n' | '\r');
            let preserve = t.starts_with(ws) || t.ends_with(ws) || t.contains(['\n', '\t', '\r']);
            let space = if preserve { r#" xml:space="preserve""# } else { "" };
            let mut inner = b"<".to_vec();
            inner.extend(el("t"));
            inner.extend_from_slice(space.as_bytes());
            inner.push(b'>');
            inner.extend_from_slice(xml_escape_text(&encode_ooxml_text(t)).as_bytes());
            inner.extend(end_tag(&el("t")));
            wrap(&mut out, "is", "", &String::from_utf8_lossy(&inner));
        }
    }
    out.extend(end_tag(&el("c")));
    Some(out)
}

fn rewrite_sheet_xml(
    xml: &[u8],
    targets: &BTreeMap<u32, BTreeMap<u32, &str>>,
    ctx: &SheetEditContext,
    applied: &mut Vec<XlsxAppliedEdit>,
) -> Result<Vec<u8>, SheetEditError> {
    let sheet = ctx.name.to_string();
    let refuse = |e: XlsxWriteError| SheetEditError::Refused(e);
    let target_rows: Vec<u32> = targets.keys().copied().collect();
    let scan = scan_sheet_xml(xml, &target_rows)?;
    if scan.protected {
        return Err(refuse(XlsxWriteError::Protected { sheet }));
    }
    if let Some(detail) = &scan.bad_rows {
        return Err(refuse(XlsxWriteError::LayoutUnsupported { sheet, detail: detail.clone() }));
    }
    let sheet_data = scan.sheet_data.as_ref().ok_or_else(|| "worksheet has no <sheetData>".to_string())?;
    let prefix = qname_prefix(&scan.sheet_data_qname);

    let mut splices: Vec<(usize, usize, Vec<u8>)> = Vec::new();
    // `<sheetData/>` 에 넣을 새 행들
    let mut appended_rows: Vec<u8> = Vec::new();
    // dimension 을 넓힐 범위(값이 남는 칸만)
    let mut bounds: Option<XlsxMerge> = None;
    for (&r, cols) in targets {
        let row = scan.rows.get(&r);
        if let Some(detail) = row.and_then(|rs| rs.bad_cells.clone()) {
            return Err(refuse(XlsxWriteError::LayoutUnsupported { sheet, detail }));
        }
        let mut row_splices: Vec<(usize, usize, Vec<u8>)> = Vec::new();
        let mut appended_cells: Vec<u8> = Vec::new();
        let mut changed = false;
        for (&c, &text) in cols {
            let cell_name = cell_ref(r, c);
            if let Some(m) = scan.merges.iter().find(|m| m.r1 <= r && r <= m.r2 && m.c1 <= c && c <= m.c2 && (m.r1, m.c1) != (r, c)) {
                let top_left = cell_ref(m.r1, m.c1);
                return Err(refuse(XlsxWriteError::MergedCell { sheet, cell: cell_name, top_left }));
            }
            let existing = row.and_then(|rs| rs.cells.binary_search_by_key(&c, |cell| cell.col).ok().map(|i| &rs.cells[i]));
            let locked = scan.locked.iter().find(|(m, _)| m.r1 <= r && r <= m.r2 && m.c1 <= c && c <= m.c2).map(|(_, k)| *k);
            match existing.map(|cell| cell.formula).filter(|f| *f != CellFormula::None && *f != CellFormula::Plain).or(locked) {
                Some(CellFormula::SharedOwner) => return Err(refuse(XlsxWriteError::SharedFormulaOwner { sheet, cell: cell_name })),
                Some(CellFormula::Array) => return Err(refuse(XlsxWriteError::ArrayFormula { sheet, cell: cell_name })),
                Some(CellFormula::DataTable) => return Err(refuse(XlsxWriteError::DataTable { sheet, cell: cell_name })),
                _ => {}
            }
            let s_raw = match existing {
                Some(cell) => cell.s_raw.clone(),
                None => new_cell_style(row, &scan, c),
            };
            let xf = match &s_raw {
                Some(s) => Some(
                    String::from_utf8_lossy(s).trim().parse::<usize>().map_err(|_| format!("invalid style index at {cell_name}"))?,
                ),
                None => None,
            };
            let fmt = ctx.styles.num_fmt(xf).to_string();
            let value = interpret_xlsx_input(text, &fmt, ctx.date1904)
                .map_err(|error| refuse(XlsxWriteError::Input { sheet: sheet.clone(), cell: cell_name.clone(), error }))?;
            if value != XlsxEditValue::Clear {
                let b = bounds.get_or_insert(XlsxMerge { r1: r, c1: c, r2: r, c2: c });
                *b = XlsxMerge { r1: b.r1.min(r), c1: b.c1.min(c), r2: b.r2.max(r), c2: b.c2.max(c) };
            }
            match existing {
                Some(cell) => {
                    let new = cell_xml(&prefix, &cell.r_raw, s_raw.as_deref(), &value).unwrap_or_default();
                    row_splices.push((cell.start, cell.end, new));
                    changed = true;
                }
                None => {
                    if let Some(new) = (value != XlsxEditValue::Clear)
                        .then(|| cell_xml(&prefix, cell_name.as_bytes(), s_raw.as_deref(), &value))
                        .flatten()
                    {
                        let next = row.and_then(|rs| rs.cells.iter().find(|cell| cell.col > c));
                        match (row, next) {
                            (_, Some(next)) => row_splices.push((next.start, next.start, new)),
                            (Some(RowScan { close_start: Some(end), .. }), None) => row_splices.push((*end, *end, new)),
                            _ => appended_cells.extend(new),
                        }
                        changed = true;
                    }
                }
            }
            applied.push(XlsxAppliedEdit { sheet: ctx.index, sheet_name: sheet.clone(), r, c, value, fmt });
        }
        if !changed {
            continue;
        }
        match row {
            Some(rs) => {
                // 고친 행의 spans 는 뺀다 — 선택 속성이고, 칸을 넣으면 틀린 값이 된다.
                let attrs: RawAttrs = rs.attrs.iter().filter(|(k, _)| k != b"spans").cloned().collect();
                let mut open = start_tag(&rs.qname, &attrs, false);
                if rs.close_start.is_none() {
                    open.extend(&appended_cells);
                    open.extend(end_tag(&rs.qname));
                }
                splices.push((rs.start, rs.open_end, open));
                splices.extend(row_splices);
            }
            None => {
                let row_qname = [prefix.as_slice(), b"row"].concat();
                let mut new_row = start_tag(&row_qname, &[(b"r".to_vec(), (r + 1).to_string().into_bytes())], false);
                new_row.extend(&appended_cells);
                new_row.extend(end_tag(&row_qname));
                match (sheet_data, scan.insert_at.get(&r)) {
                    (SheetDataPos::Open { .. }, Some(&at)) => splices.push((at, at, new_row)),
                    (SheetDataPos::Empty { .. }, _) => appended_rows.extend(new_row),
                    (SheetDataPos::Open { close_start }, None) => splices.push((*close_start, *close_start, new_row)),
                }
            }
        }
    }
    if let SheetDataPos::Empty { start, end, attrs } = sheet_data {
        if !appended_rows.is_empty() {
            let mut whole = start_tag(&scan.sheet_data_qname, attrs, false);
            whole.extend(appended_rows);
            whole.extend(end_tag(&scan.sheet_data_qname));
            splices.push((*start, *end, whole));
        }
    }
    if let (Some((start, end, qname, attrs, empty)), Some(b)) = (&scan.dimension, bounds) {
        let current = raw_attr_str(attrs, b"ref").as_deref().and_then(parse_range);
        if let Some(cur) = current {
            let wide = XlsxMerge { r1: cur.r1.min(b.r1), c1: cur.c1.min(b.c1), r2: cur.r2.max(b.r2), c2: cur.c2.max(b.c2) };
            if wide != cur {
                let new_ref = format!("{}:{}", cell_ref(wide.r1, wide.c1), cell_ref(wide.r2, wide.c2));
                let attrs: RawAttrs = attrs
                    .iter()
                    .map(|(k, v)| if k == b"ref" { (k.clone(), new_ref.clone().into_bytes()) } else { (k.clone(), v.clone()) })
                    .collect();
                splices.push((*start, *end, start_tag(qname, &attrs, *empty)));
            }
        }
    }
    Ok(apply_splices(xml, splices))
}

// ───────────────────────── workbook · rels · Content_Types ─────────────────────────

enum WorkbookCalcError {
    Unsupported(String),
    Xml(String),
}

/// calcPr 가 없을 때 그 앞에 넣는 형제들(스키마 순서상 calcPr 뒤에 오는 것).
const CALC_PR_FOLLOWERS: [&[u8]; 9] = [
    b"oleSize",
    b"customWorkbookViews",
    b"pivotCaches",
    b"smartTagPr",
    b"smartTagTypes",
    b"webPublishing",
    b"fileRecoveryPr",
    b"webPublishObjects",
    b"extLst",
];

/// `<calcPr>` 에 `fullCalcOnLoad="1"` — 값이 바뀌면 다른 수식의 저장된 결과가 낡는다. Excel 이 열 때 다시 계산하게 한다.
fn workbook_with_full_calc(xml: &[u8]) -> Result<Vec<u8>, WorkbookCalcError> {
    let xml_err = |e: String| WorkbookCalcError::Xml(e);
    let mut reader = xml_reader(xml);
    let mut depth = 0usize;
    let mut root_qname: Option<Vec<u8>> = None;
    let mut calc: Option<(usize, usize, Vec<u8>, RawAttrs, bool)> = None;
    let mut follower_at: Option<usize> = None;
    let mut root_close: Option<usize> = None;
    loop {
        let before = reader.buffer_position() as usize;
        let event = reader.read_event().map_err(|e| xml_err(e.to_string()))?;
        let after = reader.buffer_position() as usize;
        match event {
            Event::Start(e) | Event::Empty(e) if depth == 0 && root_qname.is_some() => {
                return Err(xml_err(format!("second root element <{}>", String::from_utf8_lossy(e.name().as_ref()))));
            }
            Event::Empty(e) if depth == 0 => {
                return Err(WorkbookCalcError::Unsupported(format!("empty root <{}/>", String::from_utf8_lossy(e.name().as_ref()))));
            }
            Event::Start(e) => {
                if depth == 0 {
                    root_qname = Some(e.name().as_ref().to_vec());
                } else if depth == 1 {
                    note_workbook_child(&e, before, after, false, &mut calc, &mut follower_at).map_err(xml_err)?;
                }
                depth += 1;
            }
            Event::Empty(e) => {
                if depth == 1 {
                    note_workbook_child(&e, before, after, true, &mut calc, &mut follower_at).map_err(xml_err)?;
                }
            }
            Event::End(_) => {
                depth = depth.checked_sub(1).ok_or_else(|| xml_err("unbalanced XML end tag".into()))?;
                if depth == 0 {
                    root_close = Some(before);
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    let (root_qname, root_close) = match (root_qname, root_close) {
        (Some(q), Some(at)) => (q, at),
        _ => return Err(WorkbookCalcError::Unsupported("no workbook root element".into())),
    };
    let splice = match calc {
        Some((start, end, qname, attrs, empty)) => {
            let mut attrs = attrs;
            match attrs.iter_mut().find(|(k, _)| k == b"fullCalcOnLoad") {
                Some((_, v)) => *v = b"1".to_vec(),
                None => attrs.push((b"fullCalcOnLoad".to_vec(), b"1".to_vec())),
            }
            (start, end, start_tag(&qname, &attrs, empty))
        }
        None => {
            let at = follower_at.unwrap_or(root_close);
            let qname = [qname_prefix(&root_qname), b"calcPr".to_vec()].concat();
            (at, at, start_tag(&qname, &[(b"fullCalcOnLoad".to_vec(), b"1".to_vec())], true))
        }
    };
    Ok(apply_splices(xml, vec![splice]))
}

fn note_workbook_child(
    e: &BytesStart,
    before: usize,
    after: usize,
    empty: bool,
    calc: &mut Option<(usize, usize, Vec<u8>, RawAttrs, bool)>,
    follower_at: &mut Option<usize>,
) -> Result<(), String> {
    let name = e.local_name();
    if name.as_ref() == b"calcPr" {
        if calc.is_none() {
            *calc = Some((before, after, e.name().as_ref().to_vec(), raw_attrs(e)?, empty));
        }
    } else if follower_at.is_none() && CALC_PR_FOLLOWERS.contains(&name.as_ref()) {
        *follower_at = Some(before);
    }
    Ok(())
}

/// 루트 바로 아래에서 `doomed` 가 고른 요소를 통째로 뺀다. 빼낸 것이 없으면 None(부품을 바꾸지 않는다).
fn remove_top_level_elements(xml: &[u8], doomed: impl Fn(&BytesStart) -> Result<bool, String>) -> Result<Option<Vec<u8>>, String> {
    let mut reader = xml_reader(xml);
    let mut depth = 0usize;
    let mut splices = Vec::new();
    loop {
        let before = reader.buffer_position() as usize;
        match reader.read_event().map_err(|e| e.to_string())? {
            Event::Start(e) => {
                if depth == 1 && doomed(&e)? {
                    reader.read_to_end(e.name()).map_err(|e| e.to_string())?;
                    splices.push((before, reader.buffer_position() as usize, Vec::new()));
                } else {
                    depth += 1;
                }
            }
            Event::Empty(e) if depth == 1 && doomed(&e)? => splices.push((before, reader.buffer_position() as usize, Vec::new())),
            Event::End(_) => depth = depth.checked_sub(1).ok_or("unbalanced XML end tag")?,
            Event::Eof => break,
            _ => {}
        }
    }
    Ok((!splices.is_empty()).then(|| apply_splices(xml, splices)))
}

// ───────────────────────── 자체 검증 ─────────────────────────

/// 저장 전 확인(설계 안전장치 5): ① 모든 시트가 읽히고 ② 고친 칸마다 기대한 값 · 수식으로 읽히고
/// ③ zip 항목 목록이 (calcChain 을 뺀) 원본과 같다. 이 앱의 리더 그대로 다시 읽는다 — 따로 만든 확인용 파서는 리더와 다르게 읽을 수 있다.
pub fn verify_xlsx_edit_outcome(original: &[u8], new_bytes: &[u8], outcome: &XlsxEditOutcome) -> Result<(), String> {
    let ordered = |bytes: &[u8]| -> Result<Vec<String>, String> {
        let zip = open_package(bytes).map_err(|e| format!("zip: {e:?}"))?;
        (0..zip.len()).map(|i| zip.name_for_index(i).map(String::from).ok_or_else(|| format!("zip entry {i} has no name"))).collect()
    };
    let mut want = ordered(original)?;
    want.retain(|n| !outcome.dropped_parts.contains(n));
    let got = ordered(new_bytes)?;
    if got != want {
        return Err(format!("zip entries differ: expected {want:?}, got {got:?}"));
    }

    let first = read_xlsx_sheet(new_bytes, 0, 0).map_err(|e| format!("sheet 0: {e:?}"))?;
    for i in 1..first.sheet_names.len() {
        read_xlsx_sheet(new_bytes, i, 0).map_err(|e| format!("sheet {i}: {e:?}"))?;
    }

    let mut by_sheet: BTreeMap<usize, BTreeMap<u32, Vec<&XlsxAppliedEdit>>> = BTreeMap::new();
    for a in &outcome.applied {
        by_sheet.entry(a.sheet).or_default().entry(a.r).or_default().push(a);
    }
    for (sheet, rows) in by_sheet {
        if sheet >= first.sheet_names.len() {
            return Err(format!("sheet {sheet} missing after save"));
        }
        let Some(mut start) = rows.keys().next().copied() else { continue };
        // ponytail: 조각마다 시트 XML 전체를 다시 훑는다 — 멀리 흩어진 편집이 아주 많으면 느리다. 느려지면 전용 한 번 읽기로.
        loop {
            let view = read_xlsx_sheet(new_bytes, sheet, start).map_err(|e| format!("sheet {sheet} from row {}: {e:?}", start + 1))?;
            if view.sheet_index != sheet {
                return Err(format!("sheet {sheet} read back as sheet {}", view.sheet_index));
            }
            let end = view.next_row_start.unwrap_or(u32::MAX);
            for (&r, edits) in rows.range(start..end) {
                let row = view.rows.iter().find(|row| row.r == r);
                for a in edits {
                    let cell = row.and_then(|row| row.cells.iter().find(|cell| cell.c == a.c));
                    check_saved_cell(cell, a, outcome.date1904).map_err(|e| format!("{}!{}: {e}", a.sheet_name, cell_ref(a.r, a.c)))?;
                }
            }
            match rows.range(end..).next() {
                Some((&r, _)) if end != u32::MAX => start = r,
                _ => break,
            }
        }
    }
    Ok(())
}

fn check_saved_cell(cell: Option<&XlsxCell>, a: &XlsxAppliedEdit, date1904: bool) -> Result<(), String> {
    let blank = |cell: Option<&XlsxCell>| cell.is_none_or(|c| c.v.is_empty() && c.f.is_none());
    let ok = match &a.value {
        XlsxEditValue::Clear => blank(cell),
        XlsxEditValue::Text(t) if t.is_empty() => blank(cell),
        XlsxEditValue::Text(t) => {
            cell.is_some_and(|c| c.k == XlsxCellKind::Text && c.f.is_none() && c.v == format_text(t, &a.fmt))
        }
        XlsxEditValue::Number(n) => {
            cell.is_some_and(|c| c.k == XlsxCellKind::Number && c.f.is_none() && c.v == format_number(*n, &a.fmt, date1904))
        }
        XlsxEditValue::Bool(b) => cell.is_some_and(|c| c.k == XlsxCellKind::Bool && c.v == if *b { "TRUE" } else { "FALSE" }),
        XlsxEditValue::Formula(f) => cell.is_some_and(|c| c.f.as_deref() == Some(f.as_str()) && c.v.is_empty()),
    };
    if ok {
        Ok(())
    } else {
        Err(format!("expected {:?}, read back {:?}", a.value, cell.map(|c| (&c.v, c.k, &c.f))))
    }
}

/// 셀 저장 시험용 통합 문서 — commands/office.rs 의 저장 흐름 시험도 같이 쓴다.
#[cfg(test)]
pub(crate) mod xlsx_write_fixtures {
    use std::io::{Cursor, Write};

    pub const STYLES_XML: &str = r##"<?xml version="1.0" encoding="UTF-8"?>
<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><numFmts count="1"><numFmt numFmtId="164" formatCode="#,##0.00"/></numFmts>
<fonts count="2"><font><sz val="11"/><name val="Calibri"/></font><font><b/><sz val="11"/><name val="Calibri"/></font></fonts>
<fills count="2"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill></fills>
<borders count="1"><border/></borders>
<cellXfs count="8"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/><xf numFmtId="14" fontId="0" fillId="0" borderId="0"/><xf numFmtId="0" fontId="1" fillId="0" borderId="0"/><xf numFmtId="10" fontId="0" fillId="0" borderId="0"/><xf numFmtId="164" fontId="0" fillId="0" borderId="0"/><xf numFmtId="49" fontId="0" fillId="0" borderId="0"/><xf numFmtId="21" fontId="0" fillId="0" borderId="0"/><xf numFmtId="22" fontId="0" fillId="0" borderId="0"/></cellXfs>
<dxfs count="1"><dxf><fill><patternFill><bgColor rgb="FFFF0000"/></patternFill></fill></dxf></dxfs>
</styleSheet>"##;

    pub const SHEET1_XML: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><dimension ref="A1:C3"/><sheetData>
<row r="1" spans="1:3"><c r="A1" s="2" t="s"><v>0</v></c><c r="B1" t="s"><v>1</v></c></row>
<row r="2" spans="1:3"><c r="A2"><v>10</v></c><c r="B2" s="4"><v>1234.5</v></c><c r="C2"><f>A2+1</f><v>11</v></c></row>
<row r="3" spans="1:3"><c r="A3" s="1"><v>45000</v></c><c r="C3" cm="1" vm="2"><v>7</v></c></row>
</sheetData></worksheet>"#;

    pub const SHEET2_XML: &str = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1"><c r="A1"><v>1</v></c></row></sheetData></worksheet>"#;

    /// (이름, 내용, 저장(stored) 방식인가)
    pub fn zip_entries(entries: &[(&str, &[u8], bool)]) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, body, stored) in entries {
            let method = if *stored { zip::CompressionMethod::Stored } else { zip::CompressionMethod::Deflated };
            zip.start_file(*name, zip::write::SimpleFileOptions::default().compression_method(method)).unwrap();
            zip.write_all(body).unwrap();
        }
        zip.finish().unwrap().into_inner()
    }

    pub fn workbook_entries(sheet1: &str, calc_chain: bool) -> Vec<(String, Vec<u8>, bool)> {
        let calc_override = if calc_chain {
            r#"<Override PartName="/xl/calcChain.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.calcChain+xml"/>"#
        } else {
            ""
        };
        let calc_rel = if calc_chain {
            r#"<Relationship Id="rId5" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/calcChain" Target="calcChain.xml"/>"#
        } else {
            ""
        };
        let types = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>{calc_override}</Types>"#
        );
        let rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet2.xml"/><Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/><Relationship Id="rId4" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/sharedStrings" Target="sharedStrings.xml"/>{calc_rel}</Relationships>"#
        );
        let workbook = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><workbookPr/><sheets><sheet name="Data" sheetId="1" r:id="rId1"/><sheet name="Other" sheetId="2" r:id="rId2"/></sheets><calcPr calcId="191029"/></workbook>"#;
        let shared = r#"<sst xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><si><t>Name</t></si><si><t>Old</t></si></sst>"#;
        let mut out: Vec<(String, Vec<u8>, bool)> = vec![
            ("[Content_Types].xml".into(), types.into_bytes(), false),
            ("docProps/app.xml".into(), b"<Properties><Application>Microsoft Excel</Application></Properties>".to_vec(), false),
            ("xl/workbook.xml".into(), workbook.as_bytes().to_vec(), false),
            ("xl/_rels/workbook.xml.rels".into(), rels.into_bytes(), false),
            ("xl/styles.xml".into(), STYLES_XML.as_bytes().to_vec(), false),
            ("xl/sharedStrings.xml".into(), shared.as_bytes().to_vec(), false),
            ("xl/worksheets/sheet1.xml".into(), sheet1.as_bytes().to_vec(), false),
            ("xl/worksheets/sheet2.xml".into(), SHEET2_XML.as_bytes().to_vec(), false),
            ("xl/media/image1.png".into(), b"\x89PNG\r\n\x1a\nnot-really-a-png".to_vec(), true),
        ];
        if calc_chain {
            out.push(("xl/calcChain.xml".into(), br#"<calcChain><c r="C2" i="1"/></calcChain>"#.to_vec(), false));
        }
        out
    }

    pub fn build_workbook(sheet1: &str, calc_chain: bool) -> Vec<u8> {
        let entries = workbook_entries(sheet1, calc_chain);
        let refs: Vec<(&str, &[u8], bool)> = entries.iter().map(|(n, b, s)| (n.as_str(), b.as_slice(), *s)).collect();
        zip_entries(&refs)
    }
}

#[cfg(test)]
mod tests {
    use super::xlsx_write_fixtures::*;
    use super::*;
    use std::io::Read;

    fn ed(sheet: usize, r: u32, c: u32, text: &str) -> XlsxCellEdit {
        XlsxCellEdit { sheet, r, c, text: text.into() }
    }

    fn part(bytes: &[u8], name: &str) -> Option<String> {
        let mut zip = open_package(bytes).unwrap();
        read_part(&mut zip, name).unwrap().map(|(b, _)| String::from_utf8(b).unwrap())
    }

    fn sheet_with(rows: &str) -> String {
        SHEET1_XML.replace(SHEET1_XML.split("<sheetData>").nth(1).unwrap().split("</sheetData>").next().unwrap(), rows)
    }

    /// sheet1 을 `sheet1` 로 둔 통합 문서에 편집을 적용하고 새 sheet1 XML 을 돌려준다.
    fn edited_sheet(sheet1: &str, edits: &[XlsxCellEdit]) -> String {
        let out = apply_xlsx_cell_edits(&build_workbook(sheet1, false), edits).unwrap();
        verify_xlsx_edit_outcome(&build_workbook(sheet1, false), &out.bytes, &out).unwrap();
        part(&out.bytes, "xl/worksheets/sheet1.xml").unwrap()
    }

    fn refused(sheet1: &str, edits: &[XlsxCellEdit]) -> XlsxWriteError {
        apply_xlsx_cell_edits(&build_workbook(sheet1, false), edits).unwrap_err()
    }

    #[test]
    fn xlsx_write_number_edit_touches_only_that_row() {
        let new = edited_sheet(SHEET1_XML, &[ed(0, 1, 1, "99")]);
        let start = SHEET1_XML.find(r#"<row r="2""#).unwrap();
        let end = start + SHEET1_XML[start..].find("</row>").unwrap() + "</row>".len();
        assert_eq!(new[..start], SHEET1_XML[..start], "앞 조각은 바이트 그대로");
        assert!(new.ends_with(&SHEET1_XML[end..]), "뒤 조각은 바이트 그대로");
        let row = &new[start..new.len() - (SHEET1_XML.len() - end)];
        assert_eq!(row, r#"<row r="2"><c r="A2"><v>10</v></c><c r="B2" s="4"><v>99</v></c><c r="C2"><f>A2+1</f><v>11</v></c></row>"#);
        assert!(new.contains(r#"<row r="1" spans="1:3">"#) && new.contains(r#"<row r="3" spans="1:3">"#), "손대지 않은 행의 spans 는 그대로");
    }

    #[test]
    fn xlsx_write_value_kinds() {
        // 공유 문자열 칸 → 숫자: t 가 사라지고 s 유지
        assert!(edited_sheet(SHEET1_XML, &[ed(0, 0, 0, "5")]).contains(r#"<c r="A1" s="2"><v>5</v></c>"#));
        // 숫자 칸 → 글자: inlineStr + 이스케이프
        let s = edited_sheet(SHEET1_XML, &[ed(0, 1, 0, r#"a<b&"c"#)]);
        assert!(s.contains(r#"<c r="A2" t="inlineStr"><is><t>a&lt;b&amp;&quot;c</t></is></c>"#), "{s}");
        let s = edited_sheet(SHEET1_XML, &[ed(0, 1, 0, " pad ")]);
        assert!(s.contains(r#"<c r="A2" t="inlineStr"><is><t xml:space="preserve"> pad </t></is></c>"#), "{s}");
        let s = edited_sheet(SHEET1_XML, &[ed(0, 1, 0, "line1\nline2")]);
        assert!(s.contains("<t xml:space=\"preserve\">line1\nline2</t>"), "{s}");
        // 리더가 푸는 꼴은 그대로 돌아와야 한다
        let s = edited_sheet(SHEET1_XML, &[ed(0, 1, 0, "_x0041_ cr\r")]);
        assert!(s.contains("<t xml:space=\"preserve\">_x005F_x0041_ cr_x000D_</t>"), "{s}");
        // 수식 칸 → 숫자: <f> 가 사라진다
        assert!(edited_sheet(SHEET1_XML, &[ed(0, 1, 2, "7")]).contains(r#"<c r="C2"><v>7</v></c>"#));
        // 숫자 칸 → 수식: <f> 만, <v> 없음 · 이스케이프
        assert!(edited_sheet(SHEET1_XML, &[ed(0, 1, 0, "=A1*2")]).contains(r#"<c r="A2"><f>A1*2</f></c>"#));
        assert!(edited_sheet(SHEET1_XML, &[ed(0, 1, 0, "=IF(A1<B1,\"x&y\",1)")]).contains(r#"<f>IF(A1&lt;B1,&quot;x&amp;y&quot;,1)</f>"#));
        assert!(edited_sheet(SHEET1_XML, &[ed(0, 1, 0, "true")]).contains(r#"<c r="A2" t="b"><v>1</v></c>"#));
        // 날짜 서식 칸(s=1)의 날짜 글자 → 일련번호
        assert!(edited_sheet(SHEET1_XML, &[ed(0, 2, 0, "2026-12-07")]).contains(r#"<c r="A3" s="1"><v>46363</v></c>"#));
        // cm · vm 은 빠진다
        assert!(edited_sheet(SHEET1_XML, &[ed(0, 2, 2, "8")]).contains(r#"<c r="C3"><v>8</v></c>"#));
    }

    #[test]
    fn xlsx_write_clear_rules() {
        let s = edited_sheet(SHEET1_XML, &[ed(0, 0, 0, "")]);
        assert!(s.contains(r#"<row r="1"><c r="A1" s="2"/><c r="B1""#), "스타일 있는 칸은 빈 채로 남는다: {s}");
        let s = edited_sheet(SHEET1_XML, &[ed(0, 1, 0, "")]);
        assert!(s.contains(r#"<row r="2"><c r="B2""#), "스타일 없는 칸은 사라진다: {s}");
        // 없는 칸을 비우는 편집은 시트를 바꾸지 않는다(spans 도 그대로)
        assert_eq!(edited_sheet(SHEET1_XML, &[ed(0, 2, 1, ""), ed(0, 7, 3, "")]), SHEET1_XML);
    }

    #[test]
    fn xlsx_write_inserts_cells_and_rows_in_order() {
        let s = edited_sheet(SHEET1_XML, &[ed(0, 2, 1, "x")]);
        assert!(s.contains(r#"<c r="A3" s="1"><v>45000</v></c><c r="B3" t="inlineStr"><is><t>x</t></is></c><c r="C3""#), "{s}");
        let s = edited_sheet(SHEET1_XML, &[ed(0, 1, 25, "1"), ed(0, 1, 26, "2")]);
        assert!(s.contains(r#"<v>11</v></c><c r="Z2"><v>1</v></c><c r="AA2"><v>2</v></c></row>"#), "{s}");
        let gap = sheet_with(r#"<row r="3"><c r="A3"><v>3</v></c></row><row r="7"><c r="A7"><v>7</v></c></row>"#);
        let s = edited_sheet(&gap, &[ed(0, 4, 0, "5"), ed(0, 0, 0, "1"), ed(0, 9, 0, "10")]);
        let order: Vec<usize> = ["<row r=\"1\">", "<row r=\"3\">", "<row r=\"5\">", "<row r=\"7\">", "<row r=\"10\">"]
            .iter()
            .map(|r| s.find(r).unwrap_or_else(|| panic!("{r} missing: {s}")))
            .collect();
        assert!(order.windows(2).all(|w| w[0] < w[1]), "{s}");
        assert!(s.contains(r#"<row r="5"><c r="A5"><v>5</v></c></row>"#));
        // <sheetData/> 한 줄짜리
        let empty = SHEET1_XML.replace(&SHEET1_XML[SHEET1_XML.find("<sheetData>").unwrap()..SHEET1_XML.find("</worksheet>").unwrap()], "<sheetData/>");
        let s = edited_sheet(&empty, &[ed(0, 1, 1, "q")]);
        assert!(s.contains(r#"<sheetData><row r="2"><c r="B2" t="inlineStr"><is><t>q</t></is></c></row></sheetData>"#), "{s}");
        // 빈 태그 행
        let s = edited_sheet(&sheet_with(r#"<row r="2" spans="1:1" ht="30" customHeight="1"/>"#), &[ed(0, 1, 0, "4")]);
        assert!(s.contains(r#"<row r="2" ht="30" customHeight="1"><c r="A2"><v>4</v></c></row>"#), "{s}");
    }

    #[test]
    fn xlsx_write_new_cell_style_sources() {
        let cols = SHEET1_XML.replace("<sheetData>", r#"<cols><col min="2" max="3" width="9" style="4" customWidth="1"/></cols><sheetData>"#);
        let rows = r#"<row r="1" s="3" customFormat="1"><c r="A1"><v>1</v></c></row><row r="2" s="3"><c r="A2"><v>2</v></c></row>"#;
        let sheet = cols.replace(cols.split("<sheetData>").nth(1).unwrap().split("</sheetData>").next().unwrap(), rows);
        let s = edited_sheet(&sheet, &[ed(0, 0, 1, "12.5%"), ed(0, 1, 1, "7"), ed(0, 1, 5, "8")]);
        assert!(s.contains(r#"<c r="B1" s="3"><v>0.125</v></c>"#), "행 s(customFormat) — 백분율 서식이라 숫자: {s}");
        assert!(s.contains(r#"<c r="B2" s="4"><v>7</v></c>"#), "customFormat 없으면 열 style: {s}");
        assert!(s.contains(r#"<c r="F2"><v>8</v></c>"#), "둘 다 없으면 s 없음: {s}");
    }

    #[test]
    fn xlsx_write_dimension_and_spans() {
        let s = edited_sheet(SHEET1_XML, &[ed(0, 9, 4, "1")]);
        assert!(s.contains(r#"<dimension ref="A1:E10"/>"#), "{s}");
        assert!(edited_sheet(SHEET1_XML, &[ed(0, 1, 1, "1")]).contains(r#"<dimension ref="A1:C3"/>"#));
        assert!(edited_sheet(SHEET1_XML, &[ed(0, 9, 4, "")]).contains(r#"<dimension ref="A1:C3"/>"#), "비움은 넓히지 않는다");
    }

    #[test]
    fn xlsx_write_refusals() {
        use XlsxWriteError as W;
        let shared = sheet_with(r#"<row r="1"><c r="A1"><f t="shared" ref="A1:A3" si="0">B1*2</f><v>2</v></c></row><row r="2"><c r="A2"><f t="shared" si="0"/><v>4</v></c></row>"#);
        assert!(matches!(refused(&shared, &[ed(0, 0, 0, "1")]), W::SharedFormulaOwner { ref cell, .. } if cell == "A1"));
        assert!(edited_sheet(&shared, &[ed(0, 1, 0, "9")]).contains(r#"<c r="A2"><v>9</v></c>"#), "공유 수식을 따라 쓰는 칸은 고칠 수 있다");
        let array = sheet_with(r#"<row r="1"><c r="A1"><f t="array" ref="A1:A2">B1:B2*2</f><v>2</v></c></row><row r="2"><c r="A2"><v>4</v></c></row>"#);
        assert!(matches!(refused(&array, &[ed(0, 0, 0, "1")]), W::ArrayFormula { .. }));
        assert!(matches!(refused(&array, &[ed(0, 1, 0, "1")]), W::ArrayFormula { ref cell, .. } if cell == "A2"), "배열 범위 안의 칸도");
        let table = sheet_with(r#"<row r="1"><c r="B1"><f t="dataTable" ref="B1:B2" dt2D="0" dtr="0" r1="A1"/><v>1</v></c></row>"#);
        assert!(matches!(refused(&table, &[ed(0, 0, 1, "1")]), W::DataTable { .. }));
        let merged = SHEET1_XML.replace("</sheetData>", r#"</sheetData><mergeCells count="1"><mergeCell ref="A2:B3"/></mergeCells>"#);
        assert!(matches!(refused(&merged, &[ed(0, 2, 1, "1")]), W::MergedCell { ref cell, ref top_left, .. } if cell == "B3" && top_left == "A2"));
        assert!(edited_sheet(&merged, &[ed(0, 1, 0, "1")]).contains(r#"<c r="A2"><v>1</v></c>"#), "왼쪽 위 칸은 고친다");
        let protected = SHEET1_XML.replace("</sheetData>", r#"</sheetData><sheetProtection sheet="1" objects="1"/>"#);
        assert!(matches!(refused(&protected, &[ed(0, 0, 0, "1")]), W::Protected { ref sheet } if sheet == "Data"));
        let unlocked = SHEET1_XML.replace("</sheetData>", r#"</sheetData><sheetProtection objects="1"/>"#);
        assert!(edited_sheet(&unlocked, &[ed(0, 0, 0, "1")]).contains(r#"<c r="A1" s="2"><v>1</v></c>"#));
        assert_eq!(refused(SHEET1_XML, &[ed(2, 0, 0, "1")]), W::SheetMissing(2));
        assert_eq!(refused(SHEET1_XML, &[ed(0, 1_048_576, 0, "1")]), W::CellOutOfRange { r: 1_048_576, c: 0 });
        assert_eq!(refused(SHEET1_XML, &[ed(0, 0, 16_384, "1")]), W::CellOutOfRange { r: 0, c: 16_384 });
        assert!(matches!(refused(SHEET1_XML, &[ed(0, 0, 1_024, "1")]), W::CellOutOfRange { .. }), "리더가 읽지 않는 열");
        let many: Vec<XlsxCellEdit> = (0..10_001).map(|i| ed(0, i, 0, "1")).collect();
        assert_eq!(refused(SHEET1_XML, &many), W::TooManyEdits(10_001));
        assert_eq!(refused(SHEET1_XML, &[]), W::NoEdits);
        assert!(matches!(
            refused(SHEET1_XML, &[ed(0, 0, 0, "a\u{1}")]),
            W::Input { ref sheet, ref cell, error: XlsxEditInputError::ControlChar } if sheet == "Data" && cell == "A1"
        ));
        // 위치를 믿을 수 없는 꼴: r 없는 칸 · r 없는 행
        let no_cell_ref = sheet_with(r#"<row r="1"><c><v>1</v></c><c><v>2</v></c></row>"#);
        assert!(matches!(refused(&no_cell_ref, &[ed(0, 0, 1, "1")]), W::LayoutUnsupported { .. }));
        let no_row_ref = sheet_with(r#"<row><c r="A1"><v>1</v></c></row><row r="2"><c r="A2"><v>2</v></c></row>"#);
        assert!(matches!(refused(&no_row_ref, &[ed(0, 1, 0, "1")]), W::LayoutUnsupported { .. }));
        let unordered = sheet_with(r#"<row r="3"><c r="A3"><v>1</v></c></row><row r="2"><c r="A2"><v>2</v></c></row>"#);
        assert!(matches!(refused(&unordered, &[ed(0, 1, 0, "1")]), W::LayoutUnsupported { .. }));
        assert!(matches!(apply_xlsx_cell_edits(b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1 ole", &[ed(0, 0, 0, "1")]), Err(W::Read(OoxmlReadError::OleCompound))));
    }

    #[test]
    fn xlsx_write_duplicate_and_multi_sheet_edits() {
        let s = edited_sheet(SHEET1_XML, &[ed(0, 1, 0, "1"), ed(0, 1, 0, "2")]);
        assert!(s.contains(r#"<c r="A2"><v>2</v></c>"#), "같은 칸은 뒤의 것");
        let orig = build_workbook(SHEET1_XML, false);
        let out = apply_xlsx_cell_edits(&orig, &[ed(0, 1, 0, "1"), ed(1, 0, 0, "2")]).unwrap();
        verify_xlsx_edit_outcome(&orig, &out.bytes, &out).unwrap();
        assert!(part(&out.bytes, "xl/worksheets/sheet2.xml").unwrap().contains(r#"<c r="A1"><v>2</v></c>"#));
        for name in ["xl/styles.xml", "xl/sharedStrings.xml", "docProps/app.xml", "xl/_rels/workbook.xml.rels", "[Content_Types].xml"] {
            assert_eq!(part(&out.bytes, name), part(&orig, name), "{name}");
        }
    }

    #[test]
    fn xlsx_write_calc_pr_variants() {
        let run = |xml: &str| workbook_with_full_calc(xml.as_bytes()).map(|b| String::from_utf8(b).unwrap());
        assert_eq!(run(r#"<workbook><calcPr calcId="191029"/></workbook>"#).ok().unwrap(), r#"<workbook><calcPr calcId="191029" fullCalcOnLoad="1"/></workbook>"#);
        assert_eq!(run(r#"<workbook><calcPr fullCalcOnLoad="0" calcId="1"/></workbook>"#).ok().unwrap(), r#"<workbook><calcPr fullCalcOnLoad="1" calcId="1"/></workbook>"#);
        assert_eq!(
            run(r#"<workbook><sheets/><extLst><ext/></extLst></workbook>"#).ok().unwrap(),
            r#"<workbook><sheets/><calcPr fullCalcOnLoad="1"/><extLst><ext/></extLst></workbook>"#
        );
        assert_eq!(run(r#"<x:workbook xmlns:x="m"><x:sheets/></x:workbook>"#).ok().unwrap(), r#"<x:workbook xmlns:x="m"><x:sheets/><x:calcPr fullCalcOnLoad="1"/></x:workbook>"#);
        assert!(matches!(run(r#"<workbook xmlns="m"/>"#), Err(WorkbookCalcError::Unsupported(_))));
        assert!(matches!(run(r#"<workbook><sheets>"#), Err(WorkbookCalcError::Xml(_) | WorkbookCalcError::Unsupported(_))));
    }

    #[test]
    fn xlsx_write_drops_calc_chain() {
        let orig = build_workbook(SHEET1_XML, true);
        let out = apply_xlsx_cell_edits(&orig, &[ed(0, 1, 0, "1")]).unwrap();
        verify_xlsx_edit_outcome(&orig, &out.bytes, &out).unwrap();
        assert_eq!(out.dropped_parts, ["xl/calcChain.xml"]);
        assert!(part(&out.bytes, "xl/calcChain.xml").is_none());
        let rels = part(&out.bytes, "xl/_rels/workbook.xml.rels").unwrap();
        let orig_rels = part(&orig, "xl/_rels/workbook.xml.rels").unwrap();
        let calc_rel = &orig_rels[orig_rels.find(r#"<Relationship Id="rId5""#).unwrap()..orig_rels.find("</Relationships>").unwrap()];
        assert_eq!(rels, orig_rels.replace(calc_rel, ""), "다른 Relationship 은 바이트 그대로");
        let types = part(&out.bytes, "[Content_Types].xml").unwrap();
        assert!(!types.contains("calcChain") && types.contains(r#"<Override PartName="/xl/workbook.xml""#));
        assert!(part(&out.bytes, "xl/workbook.xml").unwrap().contains(r#"<calcPr calcId="191029" fullCalcOnLoad="1"/>"#));
        assert!(!read_xlsx_sheet(&orig, 0, 0).unwrap().formulas_stale);
        assert!(read_xlsx_sheet(&out.bytes, 0, 0).unwrap().formulas_stale, "저장한 파일은 화면이 '다시 계산 전' 을 알릴 수 있어야 한다");

        let plain = build_workbook(SHEET1_XML, false);
        let out = apply_xlsx_cell_edits(&plain, &[ed(0, 1, 0, "1")]).unwrap();
        assert!(out.dropped_parts.is_empty());
        for name in ["xl/_rels/workbook.xml.rels", "[Content_Types].xml"] {
            assert_eq!(part(&out.bytes, name), part(&plain, name), "{name}");
        }
    }

    fn raw_entries(bytes: &[u8]) -> Vec<(String, u32, zip::CompressionMethod, Vec<u8>)> {
        let mut zip = open_package(bytes).unwrap();
        (0..zip.len())
            .map(|i| {
                let mut f = zip.by_index_raw(i).unwrap();
                let mut raw = Vec::new();
                f.read_to_end(&mut raw).unwrap();
                (f.name().to_string(), f.crc32(), f.compression(), raw)
            })
            .collect()
    }

    #[test]
    fn xlsx_write_untouched_entries_keep_compressed_bytes_and_order() {
        let orig = build_workbook(SHEET1_XML, true);
        let out = apply_xlsx_cell_edits(&orig, &[ed(0, 1, 0, "1")]).unwrap();
        let before = raw_entries(&orig);
        let after = raw_entries(&out.bytes);
        let names = |v: &[(String, u32, zip::CompressionMethod, Vec<u8>)]| v.iter().map(|e| e.0.clone()).collect::<Vec<_>>();
        let mut want = names(&before);
        want.retain(|n| n != "xl/calcChain.xml");
        assert_eq!(names(&after), want, "순서 유지, calcChain 만 빠진다");
        let changed = ["xl/worksheets/sheet1.xml", "xl/workbook.xml", "xl/_rels/workbook.xml.rels", "[Content_Types].xml"];
        for entry in &after {
            let orig_entry = before.iter().find(|e| e.0 == entry.0).unwrap();
            if changed.contains(&entry.0.as_str()) {
                assert_ne!(entry.3, orig_entry.3, "{}", entry.0);
                assert_eq!(entry.2, orig_entry.2, "다시 쓴 항목도 원래 압축 방식: {}", entry.0);
            } else {
                assert_eq!(entry, orig_entry, "압축된 바이트 · CRC · 방식 그대로: {}", entry.0);
            }
        }
        assert!(after.iter().any(|e| e.0 == "xl/media/image1.png" && e.2 == zip::CompressionMethod::Stored));
    }

    #[test]
    fn xlsx_write_end_to_end_keeps_condfmt_merges_drawings() {
        let sheet = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheetData>
<row r="1"><c r="A1"><v>1</v></c></row><row r="2"><c r="A2"><v>2</v></c></row><row r="3"><c r="A3"><v>3</v></c></row>
</sheetData><mergeCells count="1"><mergeCell ref="D1:E2"/></mergeCells>
<conditionalFormatting sqref="A1:A3"><cfRule type="cellIs" dxfId="0" priority="1" operator="greaterThan"><formula>5</formula></cfRule></conditionalFormatting>
<drawing r:id="rId1"/></worksheet>"#;
        let mut entries = workbook_entries(sheet, false);
        entries.push((
            "xl/worksheets/_rels/sheet1.xml.rels".into(),
            br#"<Relationships><Relationship Id="rId1" Type="x/drawing" Target="../drawings/drawing1.xml"/></Relationships>"#.to_vec(),
            false,
        ));
        entries.push((
            "xl/drawings/drawing1.xml".into(),
            br#"<xdr:wsDr xmlns:xdr="x" xmlns:a="a" xmlns:r="r"><xdr:oneCellAnchor><xdr:from><xdr:col>1</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>1</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from><xdr:ext cx="952500" cy="476250"/><xdr:pic><xdr:blipFill><a:blip r:embed="rId1"/></xdr:blipFill></xdr:pic><xdr:clientData/></xdr:oneCellAnchor></xdr:wsDr>"#.to_vec(),
            false,
        ));
        entries.push((
            "xl/drawings/_rels/drawing1.xml.rels".into(),
            br#"<Relationships><Relationship Id="rId1" Type="x/image" Target="../media/image1.png"/></Relationships>"#.to_vec(),
            false,
        ));
        let refs: Vec<(&str, &[u8], bool)> = entries.iter().map(|(n, b, s)| (n.as_str(), b.as_slice(), *s)).collect();
        let orig = zip_entries(&refs);
        let out = apply_xlsx_cell_edits(&orig, &[ed(0, 1, 0, "9"), ed(0, 5, 2, "새 칸")]).unwrap();
        verify_xlsx_edit_outcome(&orig, &out.bytes, &out).unwrap();
        let view = read_xlsx_sheet(&out.bytes, 0, 0).unwrap();
        let cell = |r: u32, c: u32| view.rows.iter().find(|row| row.r == r).and_then(|row| row.cells.iter().find(|x| x.c == c)).unwrap();
        assert_eq!(cell(1, 0).v, "9");
        assert_eq!(cell(5, 2).v, "새 칸");
        assert_eq!(view.styles[cell(1, 0).s.unwrap() as usize].bg.as_deref(), Some("#ff0000"), "조건부 서식이 새 값으로 다시 평가된다");
        assert!(cell(0, 0).s.is_none());
        assert_eq!(view.merges, [XlsxMerge { r1: 0, c1: 3, r2: 1, c2: 4 }]);
        assert_eq!(view.drawings.len(), 1);
    }

    #[test]
    fn xlsx_write_verify_catches_broken_results() {
        let orig = build_workbook(SHEET1_XML, false);
        let good = apply_xlsx_cell_edits(&orig, &[ed(0, 1, 0, "5")]).unwrap();
        verify_xlsx_edit_outcome(&orig, &good.bytes, &good).unwrap();
        // 고친 칸 값이 다른 결과물
        let other = apply_xlsx_cell_edits(&orig, &[ed(0, 1, 0, "6")]).unwrap();
        let err = verify_xlsx_edit_outcome(&orig, &other.bytes, &good).unwrap_err();
        assert!(err.contains("Data!A2"), "{err}");
        // 수식이 값으로 읽히는 결과물
        let formula = apply_xlsx_cell_edits(&orig, &[ed(0, 1, 0, "=A1")]).unwrap();
        assert!(verify_xlsx_edit_outcome(&orig, &good.bytes, &formula).is_err());
        // 항목 하나가 빠진 결과물
        let mut entries = workbook_entries(SHEET1_XML, false);
        entries.retain(|e| e.0 != "docProps/app.xml");
        let refs: Vec<(&str, &[u8], bool)> = entries.iter().map(|(n, b, s)| (n.as_str(), b.as_slice(), *s)).collect();
        let missing = apply_xlsx_cell_edits(&zip_entries(&refs), &[ed(0, 1, 0, "5")]).unwrap();
        let err = verify_xlsx_edit_outcome(&orig, &missing.bytes, &good).unwrap_err();
        assert!(err.contains("zip entries differ"), "{err}");
        // 깨진 zip
        let mut broken = good.bytes.clone();
        broken.truncate(broken.len() / 2);
        assert!(verify_xlsx_edit_outcome(&orig, &broken, &good).is_err());
        // 시트 XML 이 깨진 zip(목록은 같다)
        let mut entries = workbook_entries(SHEET1_XML, false);
        for e in &mut entries {
            if e.0 == "xl/worksheets/sheet2.xml" {
                e.1 = b"<worksheet><sheetData><row r=\"1\"><c r=\"A1\"><v>1</v></c>".to_vec();
            }
        }
        let refs: Vec<(&str, &[u8], bool)> = entries.iter().map(|(n, b, s)| (n.as_str(), b.as_slice(), *s)).collect();
        let err = verify_xlsx_edit_outcome(&orig, &zip_entries(&refs), &good).unwrap_err();
        assert!(err.starts_with("sheet 1") || err.contains("Data!A2"), "{err}");
    }
}
