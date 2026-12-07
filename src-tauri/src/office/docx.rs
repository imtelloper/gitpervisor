//! docx(zip 안의 WordprocessingML) → 화면용 문서 모델 `DocxView`. 설계 DOCS/office-viewer-design.md 「② Word 보기」.
//! 스타일 상속 · 목록 번호까지 여기서 다 풀어 화면은 받은 값을 그대로 DOM 으로 옮긴다. 바이트만 받는 순수 함수다 —
//! 파일을 여는 일은 commands/office.rs 몫. 서식 읽기 · 상속 사슬은 docx_styles.rs, 목록 번호는 docx_numbering.rs.

use std::collections::HashMap;

use base64::Engine;
use quick_xml::events::{BytesStart, Event};
use quick_xml::Reader;
use serde::Serialize;

use super::docx_math::{omml_math, MathNode};
use super::docx_numbering::{format_list_number, map_symbol_char, map_symbol_text, parse_numbering, DocxNumbering};
use super::docx_styles::{
    parse_docx_styles, parse_theme_fonts, read_ppr, read_rpr, read_sect_pr, read_tbl_pr, read_tc_pr, twips_px, BorderSet, CondFormat, DocxSection,
    DocxStyles, FontRef, LineSpacing, ParaProps, RunProps, StyleKind, TableStyleResolved, TblPr, TcPr, ThemeFonts,
};
use super::ooxml_chart::{parse_office_chart, OfficeChart};
use super::ooxml_package::{
    attr, attrs, local, open_package, parse_f64, parse_rels, read_ooxml_subtree, read_part, read_required_part, read_text, resolve_part,
    xml_reader, OoxmlNode, OoxmlPackage, OoxmlReadError, PartResult, Rel,
};
use super::pptx_theme::{parse_pptx_theme, resolve_color, ClrMap, ColorCtx, PptxTheme};

const DOCX_IMAGE_MAX: usize = 16 * 1024 * 1024;
const DOCX_IMAGES_TOTAL_MAX: usize = 32 * 1024 * 1024;
/// docDefaults 도 sz 를 안 정한 문서의 글자 크기(스펙 기본 sz=20)
const DOCX_DEFAULT_FONT_PT: f64 = 10.0;
const DOCX_DEFAULT_FONT: &str = "Times New Roman";
/// sectPr 이 없을 때 — A4 폭, 여백 1인치
pub(super) const DOCX_DEFAULT_PAGE: DocxPage =
    DocxPage { width: 794.0, margin_top: 96.0, margin_right: 96.0, margin_bottom: 96.0, margin_left: 96.0 };

#[derive(Debug, Clone, Copy)]
pub struct DocxLimits {
    pub blocks: usize,
}

pub const DOCX_LIMITS: DocxLimits = DocxLimits { blocks: 20_000 };

fn is_false(b: &bool) -> bool {
    !*b
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DocxView {
    pub page: DocxPage,
    pub blocks: Vec<DocxBlock>,
    /// 본문 끝 구역의 default 머리글 · 바닥글(없으면 앞 구역의 것).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub header: Option<Vec<DocxBlock>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub footer: Option<Vec<DocxBlock>>,
    pub footnotes: Vec<DocxNote>,
    pub endnotes: Vec<DocxNote>,
    pub charts: Vec<OfficeChart>,
    pub images: Vec<DocxImage>,
    pub truncated: bool,
    pub parts: DocxParts,
    /// 리더는 늘 None — 작업 트리 파일이면 커맨드가 채운다(문단 주소 `at` 은 이 판에서만 뜻이 있다).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file_stamp: Option<String>,
}

/// 문단 주소 `at` 이 가리키는 zip 부품 경로 — 화면에 보인 머리글 · 바닥글의 부품이다.
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DocxParts {
    pub body: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub header: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub footer: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub footnotes: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub endnotes: Option<String>,
}

/// 본문이 참조한 각주 · 미주 하나(참조 순서).
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct DocxNote {
    /// "1" · "i" · 사용자 지정 기호
    pub mark: String,
    pub blocks: Vec<DocxBlock>,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum DocxNoteKind {
    Foot,
    End,
}

/// 각주 번호 run → `footnotes` / `endnotes` 의 몇 번째인가.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
pub struct DocxNoteRef {
    pub kind: DocxNoteKind,
    pub index: usize,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DocxPage {
    pub width: f64,
    pub margin_top: f64,
    pub margin_right: f64,
    pub margin_bottom: f64,
    pub margin_left: f64,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct DocxImage {
    pub mime: String,
    /// base64. 그릴 수 없는 형식 · 상한 초과 · 빠진 그림은 ""
    pub data: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(tag = "type")]
pub enum DocxBlock {
    #[serde(rename = "p")]
    P(DocxParagraph),
    #[serde(rename = "table")]
    Table(DocxTable),
    #[serde(rename = "textbox")]
    Textbox { blocks: Vec<DocxBlock> },
    #[serde(rename = "pageBreak")]
    PageBreak,
}

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DocxParagraph {
    pub runs: Vec<DocxRun>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub align: Option<DocxAlign>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub indent_left: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub indent_right: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub indent_first_line: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub space_before: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub space_after: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line_height: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line_height_px: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub heading: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub list: Option<DocxListMarker>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bg: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub border_top: Option<DocxBorder>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub border_bottom: Option<DocxBorder>,
    /// 자기 부품 XML 에서 `<w:p …>` 를 읽은 직후의 바이트 위치(설계 「문단 주소 `at`」). 쪽 나눔으로 갈린 블록은 같은 값.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at: Option<u64>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct DocxListMarker {
    pub marker: String,
    /// ilvl(0 기반)
    pub level: usize,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(tag = "t", rename_all = "lowercase")]
pub enum DocxRun {
    Text(DocxTextRun),
    Image { image: usize, width: f64, height: f64 },
    /// `chart` = `DocxView.charts` 의 인덱스
    Chart { chart: usize, width: f64, height: f64 },
    Math {
        math: MathNode,
        /// `m:oMathPara` — 한 줄을 차지한다
        #[serde(skip_serializing_if = "is_false")]
        block: bool,
    },
    Break,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct DocxTextRun {
    pub text: String,
    #[serde(flatten)]
    pub format: DocxTextFormat,
}

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DocxTextFormat {
    #[serde(skip_serializing_if = "is_false")]
    pub bold: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub italic: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub underline: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub strike: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub caps: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub highlight: Option<String>,
    /// pt — 문서 기본값까지 상속을 끝낸 값(화면은 기본값을 모른다)
    pub font_size: f64,
    pub font_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub font_name_ea: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vert_align: Option<DocxVertAlign>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<DocxNoteRef>,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum DocxVertAlign {
    Super,
    Sub,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum DocxAlign {
    Left,
    Center,
    Right,
    Justify,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum DocxVAlign {
    Top,
    Middle,
    Bottom,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct DocxBorder {
    pub color: String,
    /// px, 최소 1
    pub width: f64,
    pub line: DocxBorderLine,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum DocxBorderLine {
    Solid,
    Dashed,
    Dotted,
    Double,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DocxTable {
    pub col_widths: Vec<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub align: Option<DocxAlign>,
    pub rows: Vec<DocxTableRow>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct DocxTableRow {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub height: Option<f64>,
    pub cells: Vec<DocxCell>,
}

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DocxCell {
    pub blocks: Vec<DocxBlock>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub col_span: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub row_span: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bg: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub v_align: Option<DocxVAlign>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub border_top: Option<DocxBorder>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub border_right: Option<DocxBorder>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub border_bottom: Option<DocxBorder>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub border_left: Option<DocxBorder>,
}

pub fn read_docx(bytes: &[u8]) -> Result<DocxView, OoxmlReadError> {
    read_docx_limited(bytes, DOCX_LIMITS)
}

fn read_docx_limited(bytes: &[u8], limits: DocxLimits) -> Result<DocxView, OoxmlReadError> {
    const DOCUMENT: &str = "word/document.xml";
    const DOCUMENT_RELS: &str = "word/_rels/document.xml.rels";
    let broken = |part: &str, e: String| OoxmlReadError::Broken(format!("{part}: {e}"));
    let mut zip = open_package(bytes)?;
    let document_xml = read_required_part(&mut zip, DOCUMENT)?;
    let rels = match read_part(&mut zip, DOCUMENT_RELS)? {
        Some((_, true)) => return Err(broken(DOCUMENT_RELS, "uncompressed size exceeds 256MB".into())),
        Some((xml, false)) => parse_rels(&xml).map_err(|e| broken(DOCUMENT_RELS, e))?,
        None => Vec::new(),
    };
    let styles = match optional_part(&mut zip, &rels, "/styles")? {
        Some((path, xml)) => parse_docx_styles(&xml).map_err(|e| broken(&path, e))?,
        None => DocxStyles::default(),
    };
    let numbering = match optional_part(&mut zip, &rels, "/numbering")? {
        Some((path, xml)) => parse_numbering(&xml).map_err(|e| broken(&path, e))?,
        None => DocxNumbering::default(),
    };
    let (theme_fonts, chart_theme) = match optional_part(&mut zip, &rels, "/theme")? {
        Some((path, xml)) => (parse_theme_fonts(&xml).map_err(|e| broken(&path, e))?, parse_pptx_theme(&xml).map_err(|e| broken(&path, e))?),
        None => (ThemeFonts::default(), PptxTheme::default()),
    };
    // 머리글 · 바닥글 · 각주 · 미주는 각자 rels 로 그림 · 링크를 푼다 — DocCtx 가 빌려 쓰도록 먼저 다 읽어 둔다.
    let mut aux = Vec::new();
    for rel in rels.iter().filter(|r| !r.external) {
        let kind = ["/header", "/footer", "/footnotes", "/endnotes"].into_iter().find(|k| rel.rel_type.ends_with(k));
        if let Some(kind) = kind {
            if let Some(part) = load_aux_part(&mut zip, rel, kind)? {
                aux.push(part);
            }
        }
    }
    let charts = load_docx_charts(&mut zip, std::iter::once(rels.as_slice()).chain(aux.iter().map(|a| a.rels.as_slice())), &chart_theme)?;
    let mut ctx = DocCtx {
        styles: &styles,
        theme_fonts: &theme_fonts,
        rels: &rels,
        numbering,
        limits,
        block_count: 0,
        truncated: false,
        image_parts: Vec::new(),
        image_by_part: HashMap::new(),
        fields: Vec::new(),
        page: None,
        section_header: None,
        section_footer: None,
        notes: [Vec::new(), Vec::new()],
        note_auto: [0, 0],
        note_mark: None,
        chart_pool: &charts,
        charts: Vec::new(),
        chart_by_part: HashMap::new(),
    };
    let blocks = parse_document(&document_xml, &mut ctx).map_err(|e| broken(DOCUMENT, e))?;
    let find_aux = |rid: Option<String>| rid.and_then(|rid| aux.iter().find(|a| a.rid == rid));
    let header = match find_aux(ctx.section_header.clone()) {
        Some(part) => Some(parse_aux_blocks(&mut ctx, part, b"hdr").map_err(|e| broken(&part.path, e))?),
        None => None,
    };
    let footer = match find_aux(ctx.section_footer.clone()) {
        Some(part) => Some(parse_aux_blocks(&mut ctx, part, b"ftr").map_err(|e| broken(&part.path, e))?),
        None => None,
    };
    let parts = DocxParts {
        body: DOCUMENT.into(),
        header: find_aux(ctx.section_header.clone()).map(|p| p.path.clone()),
        footer: find_aux(ctx.section_footer.clone()).map(|p| p.path.clone()),
        footnotes: aux.iter().find(|a| a.kind == "/footnotes").map(|p| p.path.clone()),
        endnotes: aux.iter().find(|a| a.kind == "/endnotes").map(|p| p.path.clone()),
    };
    let mut notes = Vec::new();
    for (kind, rel_kind, element) in [(DocxNoteKind::Foot, "/footnotes", &b"footnote"[..]), (DocxNoteKind::End, "/endnotes", &b"endnote"[..])] {
        let part = aux.iter().find(|a| a.kind == rel_kind);
        notes.push(parse_notes(&mut ctx, part, kind, element).map_err(|e| broken(part.map_or("", |p| p.path.as_str()), e))?);
    }
    let endnotes = notes.pop().unwrap_or_default();
    let footnotes = notes.pop().unwrap_or_default();
    let images = load_docx_images(&mut zip, &ctx.image_parts);
    Ok(DocxView {
        page: ctx.page.unwrap_or(DOCX_DEFAULT_PAGE),
        blocks,
        header,
        footer,
        footnotes,
        endnotes,
        charts: ctx.charts,
        images,
        truncated: ctx.truncated,
        parts,
        file_stamp: None,
    })
}

/// 머리글 · 바닥글 · 각주 · 미주 부품 하나와 그 rels.
struct AuxPart {
    rid: String,
    /// rels Type 의 끝(`/header` · `/footer` · `/footnotes` · `/endnotes`)
    kind: &'static str,
    path: String,
    xml: Vec<u8>,
    rels: Vec<Rel>,
}

fn load_aux_part(zip: &mut OoxmlPackage, rel: &Rel, kind: &'static str) -> Result<Option<AuxPart>, OoxmlReadError> {
    let path = resolve_part("word/", &rel.target);
    let xml = match read_part(zip, &path)? {
        None => return Ok(None),
        Some((_, true)) => return Err(OoxmlReadError::Broken(format!("{path}: uncompressed size exceeds 256MB"))),
        Some((xml, false)) => xml,
    };
    let (dir, file) = path.rsplit_once('/').unwrap_or(("", path.as_str()));
    let rels_path = format!("{dir}/_rels/{file}.rels");
    let rels = match read_part(zip, &rels_path)? {
        None => Vec::new(),
        Some((_, true)) => return Err(OoxmlReadError::Broken(format!("{rels_path}: uncompressed size exceeds 256MB"))),
        Some((xml, false)) => parse_rels(&xml).map_err(|e| OoxmlReadError::Broken(format!("{rels_path}: {e}")))?,
    };
    Ok(Some(AuxPart { rid: rel.id.clone(), kind, path, xml, rels }))
}

/// 본문 · 머리글 등의 rels 에 걸린 차트 부품을 미리 다 읽는다(부품 경로 → 차트). 참조된 것만 `DocxView.charts` 로 나간다.
fn load_docx_charts<'r>(
    zip: &mut OoxmlPackage,
    rel_sets: impl Iterator<Item = &'r [Rel]>,
    theme: &PptxTheme,
) -> Result<HashMap<String, OfficeChart>, OoxmlReadError> {
    let clr_map = ClrMap::default();
    let ctx = ColorCtx { theme, clr_map: &clr_map, ph_clr: None };
    // 색 하나가 깨져도 값은 읽을 수 있다 — 그 계열은 팔레트 색으로 그린다.
    let colors = |el: &OoxmlNode| resolve_color(el, &ctx).ok().flatten().map(|c| c.css());
    let mut out = HashMap::new();
    for rel in rel_sets.flatten().filter(|r| !r.external && r.rel_type.ends_with("/chart")) {
        let path = resolve_part("word/", &rel.target);
        if out.contains_key(&path) {
            continue;
        }
        let xml = match read_part(zip, &path)? {
            None => continue, // 빠진 차트는 그리지 않는다
            Some((_, true)) => return Err(OoxmlReadError::Broken(format!("{path}: uncompressed size exceeds 256MB"))),
            Some((xml, false)) => xml,
        };
        let chart = parse_office_chart(&xml, &colors, theme.accent_palette()).map_err(|e| OoxmlReadError::Broken(format!("{path}: {e}")))?;
        out.insert(path, chart);
    }
    Ok(out)
}

/// 머리글(`w:hdr`) · 바닥글(`w:ftr`) — 그 부품의 rels 로 그림 · 링크를 푼다.
fn parse_aux_blocks<'a>(ctx: &mut DocCtx<'a>, part: &'a AuxPart, root: &[u8]) -> PartResult<Vec<DocxBlock>> {
    let body_rels = std::mem::replace(&mut ctx.rels, part.rels.as_slice());
    let mut reader = xml_reader(&part.xml);
    let blocks = loop {
        match reader.read_event().map_err(|e| e.to_string()) {
            Ok(Event::Start(e)) if e.local_name().as_ref() == root => break parse_blocks(&mut reader, root, ctx, None, None),
            Ok(Event::Eof) => break Ok(Vec::new()),
            Ok(_) => {}
            Err(e) => break Err(e),
        }
    };
    ctx.rels = body_rels;
    blocks
}

/// 본문이 참조한 각주(미주)만, 참조 순서대로. 구분선(`w:type="separator"` 류)은 참조돼도 뺀다.
fn parse_notes<'a>(ctx: &mut DocCtx<'a>, part: Option<&'a AuxPart>, kind: DocxNoteKind, element: &[u8]) -> PartResult<Vec<DocxNote>> {
    let slot = kind as usize;
    let refs = std::mem::take(&mut ctx.notes[slot]);
    let mut bodies: HashMap<String, Vec<DocxBlock>> = HashMap::new();
    if let Some(part) = part.filter(|_| !refs.is_empty()) {
        let body_rels = std::mem::replace(&mut ctx.rels, part.rels.as_slice());
        let result = parse_note_bodies(ctx, part, element, &refs, &mut bodies);
        ctx.rels = body_rels;
        ctx.note_mark = None;
        result?;
    }
    Ok(refs.into_iter().map(|r| DocxNote { blocks: bodies.get(&r.id).cloned().unwrap_or_default(), mark: r.mark }).collect())
}

fn parse_note_bodies(
    ctx: &mut DocCtx,
    part: &AuxPart,
    element: &[u8],
    refs: &[NoteRef],
    bodies: &mut HashMap<String, Vec<DocxBlock>>,
) -> PartResult<()> {
    let mut reader = xml_reader(&part.xml);
    loop {
        match reader.read_event().map_err(|e| e.to_string())? {
            Event::Start(e) if e.local_name().as_ref() == element => {
                let a = attrs(&e)?;
                let id = attr(&a, "id").unwrap_or("").to_string();
                let separator = matches!(attr(&a, "type"), Some("separator" | "continuationSeparator" | "continuationNotice"));
                match refs.iter().find(|r| r.id == id).filter(|_| !separator) {
                    Some(r) => {
                        ctx.note_mark = Some(r.mark.clone());
                        let blocks = parse_blocks(&mut reader, element, ctx, None, None)?;
                        bodies.insert(id, blocks);
                    }
                    None => skip(&mut reader, &e)?,
                }
            }
            Event::Eof => return Ok(()),
            _ => {}
        }
    }
}

/// rels 의 Type 으로 찾는 선택 부분(styles · numbering · theme). 없으면 None, 상한을 넘으면 실패.
fn optional_part(zip: &mut OoxmlPackage, rels: &[Rel], type_suffix: &str) -> Result<Option<(String, Vec<u8>)>, OoxmlReadError> {
    let Some(rel) = rels.iter().find(|r| !r.external && r.rel_type.ends_with(type_suffix)) else { return Ok(None) };
    let path = resolve_part("word/", &rel.target);
    match read_part(zip, &path)? {
        None => Ok(None),
        Some((_, true)) => Err(OoxmlReadError::Broken(format!("{path}: uncompressed size exceeds 256MB"))),
        Some((xml, false)) => Ok(Some((path, xml))),
    }
}

// ───────────────────────── 본문 ─────────────────────────

struct DocCtx<'a> {
    styles: &'a DocxStyles,
    theme_fonts: &'a ThemeFonts,
    rels: &'a [Rel],
    numbering: DocxNumbering,
    limits: DocxLimits,
    block_count: usize,
    truncated: bool,
    /// images[i] 의 zip 항목 이름(rels 에 없는 r:embed 는 None → 자리 표시)
    image_parts: Vec<Option<String>>,
    /// 부품 경로로 묶는다 — 머리글의 rId1 과 본문의 rId1 은 다른 그림이다.
    image_by_part: HashMap<String, usize>,
    /// 열린 필드마다 "결과 부분(separate 뒤)에 들어왔는가"
    fields: Vec<bool>,
    page: Option<DocxPage>,
    /// 지금까지 읽은 구역 중 마지막으로 default 머리글 · 바닥글을 정한 것(뒤 구역에 없으면 앞 구역의 것을 쓴다).
    section_header: Option<String>,
    section_footer: Option<String>,
    /// [각주, 미주] 참조 순서
    notes: [Vec<NoteRef>; 2],
    /// 자동 번호를 매긴 수(사용자 지정 기호는 번호를 쓰지 않는다)
    note_auto: [u32; 2],
    /// 지금 읽는 각주 본문의 기호 — 그 안의 `w:footnoteRef` 가 찍는다.
    note_mark: Option<String>,
    chart_pool: &'a HashMap<String, OfficeChart>,
    charts: Vec<OfficeChart>,
    chart_by_part: HashMap<String, usize>,
}

struct NoteRef {
    id: String,
    mark: String,
}

impl DocCtx<'_> {
    fn take_block(&mut self) -> bool {
        if self.block_count >= self.limits.blocks {
            self.truncated = true;
            return false;
        }
        self.block_count += 1;
        true
    }

    fn image_index(&mut self, rel_id: &str) -> usize {
        let part = self.rels.iter().find(|r| r.id == rel_id && !r.external).map(|r| resolve_part("word/", &r.target));
        let key = part.clone().unwrap_or_else(|| format!("?{rel_id}"));
        if let Some(&i) = self.image_by_part.get(&key) {
            return i;
        }
        self.image_parts.push(part);
        let i = self.image_parts.len() - 1;
        self.image_by_part.insert(key, i);
        i
    }

    /// 차트 r:id → `charts` 인덱스. 부품이 없으면(못 읽은 차트) None.
    fn chart_index(&mut self, rel_id: &str) -> Option<usize> {
        let part = self.rels.iter().find(|r| r.id == rel_id && !r.external).map(|r| resolve_part("word/", &r.target))?;
        if let Some(&i) = self.chart_by_part.get(&part) {
            return Some(i);
        }
        let chart = self.chart_pool.get(&part)?.clone();
        self.charts.push(chart);
        self.chart_by_part.insert(part, self.charts.len() - 1);
        Some(self.charts.len() - 1)
    }

    fn section(&mut self, sec: DocxSection) {
        self.page = Some(sec.page);
        if sec.header.is_some() {
            self.section_header = sec.header;
        }
        if sec.footer.is_some() {
            self.section_footer = sec.footer;
        }
    }

    /// 각주(미주) 참조 하나를 등록하고 인덱스를 돌려준다. 사용자 지정 기호면 기호는 뒤따르는 글자로 나중에 채운다.
    fn note_ref(&mut self, kind: DocxNoteKind, id: &str, custom: bool) -> usize {
        let slot = kind as usize;
        let mark = if custom {
            String::new()
        } else {
            self.note_auto[slot] += 1;
            let n = i64::from(self.note_auto[slot]);
            format_list_number(n, if kind == DocxNoteKind::End { "lowerRoman" } else { "decimal" })
        };
        self.notes[slot].push(NoteRef { id: id.to_string(), mark });
        self.notes[slot].len() - 1
    }

    /// 하이퍼링크 r:id → 외부 주소. 문서 안 이동(w:anchor)과 내부 부분은 링크가 아니다.
    fn link_target(&self, rel_id: &str) -> Option<String> {
        self.rels.iter().find(|r| r.id == rel_id && r.external).map(|r| r.target.clone())
    }

    /// 필드 명령 부분(begin ~ separate)의 글자는 화면에 나오지 않는다.
    fn field_hidden(&self) -> bool {
        self.fields.iter().any(|in_result| !in_result)
    }
}

/// 표 칸 안 문단이 받는 표 스타일 서식(조건부 서식까지 겹친 것).
struct CellCtx {
    ppr: ParaProps,
    rpr: RunProps,
}

fn skip(reader: &mut Reader<&[u8]>, e: &BytesStart) -> PartResult<()> {
    reader.read_to_end(e.name()).map(|_| ()).map_err(|e| e.to_string())
}

fn next_element<'x>(reader: &mut Reader<&'x [u8]>, end: &[u8]) -> PartResult<Option<(BytesStart<'x>, bool)>> {
    loop {
        match reader.read_event().map_err(|e| e.to_string())? {
            Event::Start(e) => return Ok(Some((e, false))),
            Event::Empty(e) => return Ok(Some((e, true))),
            Event::End(e) if e.local_name().as_ref() == end => return Ok(None),
            Event::Eof => return Err(format!("unexpected end of XML inside <{}>", String::from_utf8_lossy(end))),
            _ => {}
        }
    }
}

fn parse_document(xml: &[u8], ctx: &mut DocCtx) -> PartResult<Vec<DocxBlock>> {
    let mut reader = xml_reader(xml);
    loop {
        match reader.read_event().map_err(|e| e.to_string())? {
            Event::Start(e) if e.local_name().as_ref() == b"body" => return parse_blocks(&mut reader, b"body", ctx, None, None),
            Event::Eof => return Ok(Vec::new()),
            _ => {}
        }
    }
}

/// 블록 묶음(body · 표 칸 · 글상자) 여는 태그 뒤 ~ `end` 닫는 태그. sdt · customXml · ins · mc:Choice 는 안으로 들어가고
/// mc:Fallback 은 읽지 않는다(Choice 와 같은 글이 한 번 더 들어 있다).
fn parse_blocks(
    reader: &mut Reader<&[u8]>,
    end: &[u8],
    ctx: &mut DocCtx,
    cell: Option<&CellCtx>,
    mut tc_pr: Option<&mut TcPr>,
) -> PartResult<Vec<DocxBlock>> {
    let mut out = Vec::new();
    while let Some((e, empty)) = next_element(reader, end)? {
        match (local(&e).as_slice(), empty) {
            (b"p", _) => {
                // 상한을 넘은 뒤에도 끝까지 훑는다 — 마지막 sectPr(쪽 크기)이 본문 맨 끝에 있다.
                if ctx.block_count >= ctx.limits.blocks {
                    ctx.truncated = true;
                    if !empty {
                        skip(reader, &e)?;
                    }
                    continue;
                }
                let at = Some(reader.buffer_position());
                let blocks = if empty { ParaAcc::new(cell, at).finish(ctx) } else { parse_paragraph(reader, ctx, cell, at)? };
                for block in blocks {
                    if ctx.take_block() {
                        out.push(block);
                    }
                }
            }
            (b"tbl", false) => {
                if ctx.take_block() {
                    out.push(DocxBlock::Table(parse_table(reader, ctx)?));
                } else {
                    skip(reader, &e)?;
                }
            }
            (b"sectPr", false) => {
                let sec = read_sect_pr(reader)?;
                ctx.section(sec);
            }
            (b"tcPr", false) => match tc_pr.as_deref_mut() {
                Some(slot) => *slot = read_tc_pr(reader)?,
                None => skip(reader, &e)?,
            },
            (b"Fallback" | b"del" | b"moveFrom" | b"sdtPr" | b"sdtEndPr", false) => skip(reader, &e)?,
            _ => {}
        }
    }
    Ok(out)
}

// ───────────────────────── 문단 ─────────────────────────

struct ParaState {
    /// runs 를 뺀 문단 틀
    para: DocxParagraph,
    /// 문서 기본값 → 표 스타일 → 문단 스타일 사슬까지 겹친 글자 서식
    base_rpr: RunProps,
}

struct ParaAcc<'c> {
    at: Option<u64>,
    direct: ParaProps,
    cell: Option<&'c CellCtx>,
    state: Option<ParaState>,
    runs: Vec<DocxRun>,
    blocks: Vec<DocxBlock>,
    boxes: Vec<DocxBlock>,
    marker_used: bool,
}

impl<'c> ParaAcc<'c> {
    fn new(cell: Option<&'c CellCtx>, at: Option<u64>) -> Self {
        ParaAcc {
            at,
            direct: ParaProps::default(),
            cell,
            state: None,
            runs: Vec::new(),
            blocks: Vec::new(),
            boxes: Vec::new(),
            marker_used: false,
        }
    }

    /// pPr 를 다 읽은 뒤(첫 run 이나 문단 끝) 한 번만 푼다 — 목록 번호가 여기서 세어진다.
    fn ensure(&mut self, ctx: &mut DocCtx) -> &ParaState {
        if self.state.is_none() {
            let (state, page_break_before) = resolve_paragraph(ctx, self.cell, &self.direct);
            if page_break_before {
                self.blocks.push(DocxBlock::PageBreak);
            }
            self.state = Some(state);
        }
        self.state.as_ref().unwrap_or_else(|| unreachable!("paragraph state was just resolved"))
    }

    fn take_segment(&mut self) -> DocxParagraph {
        let mut p = self.state.as_ref().map(|s| s.para.clone()).unwrap_or_default();
        if self.marker_used {
            p.list = None; // 쪽 나눔으로 갈린 뒷부분에는 번호를 다시 찍지 않는다
        }
        self.marker_used = true;
        p.at = self.at;
        p.runs = std::mem::take(&mut self.runs);
        p
    }

    fn page_break(&mut self, ctx: &mut DocCtx) {
        self.ensure(ctx);
        if !self.runs.is_empty() {
            let p = self.take_segment();
            self.blocks.push(DocxBlock::P(p));
        }
        self.blocks.push(DocxBlock::PageBreak);
    }

    fn push_text(&mut self, text: &str, format: &DocxTextFormat) {
        if text.is_empty() {
            return;
        }
        if let Some(DocxRun::Text(last)) = self.runs.last_mut() {
            if last.format == *format {
                last.text.push_str(text);
                return;
            }
        }
        self.runs.push(DocxRun::Text(DocxTextRun { text: text.to_string(), format: format.clone() }));
    }

    fn finish(mut self, ctx: &mut DocCtx) -> Vec<DocxBlock> {
        self.ensure(ctx);
        let p = self.take_segment();
        self.blocks.push(DocxBlock::P(p));
        self.blocks.append(&mut self.boxes); // 글상자는 위치를 맞추지 않고 문단 바로 뒤에 흘린다
        self.blocks
    }
}

/// 문단 서식: docDefaults → 표 스타일 → 문단 스타일 사슬 → 목록 수준 → 문단 pPr. 돌려주는 bool 은 pageBreakBefore.
fn resolve_paragraph(ctx: &mut DocCtx, cell: Option<&CellCtx>, direct: &ParaProps) -> (ParaState, bool) {
    let styles = ctx.styles;
    let pstyle = direct.style.as_deref().or_else(|| styles.default_of(StyleKind::Paragraph));
    let chain = styles.chain(pstyle);
    let mut ppr = styles.default_ppr.clone();
    let mut rpr = styles.default_rpr.clone();
    if let Some(c) = cell {
        ppr.overlay(&c.ppr);
        rpr.overlay(&c.rpr);
    }
    for s in &chain {
        ppr.overlay(&s.ppr);
        rpr.overlay(&s.rpr);
    }
    // numPr 는 문단 스타일에도 문단에도 올 수 있다 — 수준의 pPr(들여쓰기)은 문단 pPr 앞에 낀다.
    let num_id = direct.num_id.clone().or_else(|| ppr.num_id.clone()).filter(|n| n != "0");
    let ilvl = direct.ilvl.or(ppr.ilvl).unwrap_or(0);
    if let Some(level) = num_id.as_deref().and_then(|n| ctx.numbering.level(n, ilvl)) {
        ppr.overlay(&level.ppr);
    }
    ppr.overlay(direct);
    let list =
        num_id.and_then(|n| ctx.numbering.next_marker(&n, ilvl)).map(|marker| DocxListMarker { marker, level: ilvl });
    let para = DocxParagraph {
        runs: Vec::new(),
        align: ppr.align,
        indent_left: ppr.ind_left,
        indent_right: ppr.ind_right,
        indent_first_line: ppr.ind_first,
        space_before: ppr.space_before,
        space_after: ppr.space_after,
        line_height: match ppr.line {
            Some(LineSpacing::Multiple(m)) => Some(m),
            _ => None,
        },
        line_height_px: match ppr.line {
            Some(LineSpacing::Px(px)) => Some(px),
            _ => None,
        },
        heading: ppr.outline.filter(|o| *o < 9).map(|o| o + 1),
        list,
        bg: ppr.shade.clone().filter(|c| !c.is_empty()),
        border_top: ppr.border_top.clone().flatten(),
        border_bottom: ppr.border_bottom.clone().flatten(),
        at: None,
    };
    (ParaState { para, base_rpr: rpr }, ppr.page_break_before == Some(true))
}

fn parse_paragraph(reader: &mut Reader<&[u8]>, ctx: &mut DocCtx, cell: Option<&CellCtx>, at: Option<u64>) -> PartResult<Vec<DocxBlock>> {
    let mut acc = ParaAcc::new(cell, at);
    parse_inline(reader, b"p", ctx, &mut acc, None)?;
    Ok(acc.finish(ctx))
}

/// 문단 안(또는 hyperlink · sdt 같은 감싸개 안) ~ `end` 닫는 태그.
fn parse_inline(reader: &mut Reader<&[u8]>, end: &[u8], ctx: &mut DocCtx, acc: &mut ParaAcc, link: Option<&str>) -> PartResult<()> {
    while let Some((e, empty)) = next_element(reader, end)? {
        if empty {
            continue;
        }
        match local(&e).as_slice() {
            b"pPr" => {
                let (ppr, sec) = read_ppr(reader)?;
                if let Some(sec) = sec {
                    ctx.section(sec);
                }
                acc.direct = ppr;
            }
            b"r" => parse_run(reader, ctx, acc, link)?,
            b"hyperlink" => {
                let target = attr(&attrs(&e)?, "id").and_then(|id| ctx.link_target(id));
                parse_inline(reader, b"hyperlink", ctx, acc, target.as_deref().or(link))?;
            }
            b"oMath" => {
                let tree = read_ooxml_subtree(reader, &e)?;
                if !ctx.field_hidden() {
                    acc.runs.push(DocxRun::Math { math: omml_math(&tree), block: false });
                }
            }
            b"oMathPara" => {
                let tree = read_ooxml_subtree(reader, &e)?;
                if !ctx.field_hidden() {
                    acc.runs.extend(tree.children_named("oMath").map(|m| DocxRun::Math { math: omml_math(m), block: true }));
                }
            }
            // 지운 글 · 옮겨 간 원래 자리 · 내용 컨트롤 속성
            b"del" | b"moveFrom" | b"Fallback" | b"sdtPr" | b"sdtEndPr" => skip(reader, &e)?,
            _ => {} // ins · moveTo · fldSimple · smartTag · sdt · sdtContent · customXml · mc:AlternateContent · mc:Choice
        }
    }
    Ok(())
}

fn text_format(ctx: &DocCtx, base: &RunProps, direct: &RunProps, link: Option<&str>) -> (DocxTextFormat, bool) {
    let mut p = base.clone();
    for s in ctx.styles.chain(direct.style.as_deref()) {
        p.overlay(&s.rpr);
    }
    p.overlay(direct);
    let font = |f: &Option<FontRef>, east_asia: bool| match f {
        Some(FontRef::Name(n)) => Some(n.clone()),
        Some(FontRef::Theme(t)) => ctx.theme_fonts.resolve(t, east_asia).map(String::from),
        None => None,
    };
    let non_empty = |c: &Option<String>| c.clone().filter(|c| !c.is_empty());
    let format = DocxTextFormat {
        bold: p.bold.unwrap_or(false),
        italic: p.italic.unwrap_or(false),
        underline: p.underline.unwrap_or(false),
        strike: p.strike.unwrap_or(false),
        caps: p.caps.unwrap_or(false),
        color: non_empty(&p.color),
        // 글자 음영(shd)은 계약에 따로 없어 형광펜 자리로 보인다
        highlight: non_empty(&p.highlight).or_else(|| non_empty(&p.shade)),
        font_size: p.size_pt.unwrap_or(DOCX_DEFAULT_FONT_PT),
        font_name: font(&p.font_ascii, false).unwrap_or_else(|| DOCX_DEFAULT_FONT.into()),
        font_name_ea: font(&p.font_ea, true),
        vert_align: match p.vert_align.as_deref() {
            Some("super") => Some(DocxVertAlign::Super),
            Some("sub") => Some(DocxVertAlign::Sub),
            _ => None,
        },
        link: link.map(String::from),
        note: None,
    };
    (format, p.vanish == Some(true))
}

fn parse_run(reader: &mut Reader<&[u8]>, ctx: &mut DocCtx, acc: &mut ParaAcc, link: Option<&str>) -> PartResult<()> {
    let base = acc.ensure(ctx).base_rpr.clone();
    let mut direct = RunProps::default();
    let mut cached: Option<(DocxTextFormat, bool)> = None;
    // customMarkFollows 각주 — 이 run 의 다음 글자가 기호다.
    let mut pending_note: Option<DocxNoteRef> = None;
    while let Some((e, empty)) = next_element(reader, b"r")? {
        let name = local(&e);
        if name == b"rPr" {
            if !empty {
                direct = read_rpr(reader)?;
                cached = None;
            }
            continue;
        }
        let (format, vanish) = cached.get_or_insert_with(|| text_format(ctx, &base, &direct, link)).clone();
        let shown = !vanish && !ctx.field_hidden();
        match (name.as_slice(), empty) {
            (b"t", false) => {
                let text = map_symbol_text(&read_text(reader)?, Some(&format.font_name));
                if shown {
                    match pending_note.take() {
                        Some(note) => {
                            ctx.notes[note.kind as usize][note.index].mark = text.clone();
                            acc.push_text(&text, &DocxTextFormat { note: Some(note), ..format });
                        }
                        None => acc.push_text(&text, &format),
                    }
                }
            }
            (b"tab", _) if shown => acc.push_text("\t", &format),
            (b"noBreakHyphen", _) if shown => acc.push_text("\u{2011}", &format),
            (b"sym", _) if shown => {
                let a = attrs(&e)?;
                let ch = attr(&a, "char").and_then(|c| u32::from_str_radix(c, 16).ok()).and_then(char::from_u32);
                if let Some(ch) = ch {
                    acc.push_text(&map_symbol_char(ch, attr(&a, "font")).to_string(), &format);
                }
            }
            (b"br", _) if !vanish => match attr(&attrs(&e)?, "type") {
                Some("page") => acc.page_break(ctx),
                _ => acc.runs.push(DocxRun::Break),
            },
            (b"cr", _) if !vanish => acc.runs.push(DocxRun::Break),
            (b"fldChar", _) => match attr(&attrs(&e)?, "fldCharType") {
                Some("begin") => ctx.fields.push(false),
                Some("separate") => {
                    if let Some(in_result) = ctx.fields.last_mut() {
                        *in_result = true;
                    }
                }
                Some("end") => {
                    ctx.fields.pop();
                }
                _ => {}
            },
            (b"footnoteReference" | b"endnoteReference", _) if shown => {
                let a = attrs(&e)?;
                let kind = if name == b"footnoteReference" { DocxNoteKind::Foot } else { DocxNoteKind::End };
                let custom = attr(&a, "customMarkFollows").is_some_and(|v| matches!(v, "1" | "true" | "on"));
                let index = ctx.note_ref(kind, attr(&a, "id").unwrap_or(""), custom);
                let note = DocxNoteRef { kind, index };
                if custom {
                    pending_note = Some(note);
                } else {
                    let mark = ctx.notes[kind as usize][index].mark.clone();
                    acc.push_text(&mark, &DocxTextFormat { vert_align: Some(DocxVertAlign::Super), note: Some(note), ..format });
                }
            }
            // 각주 본문 맨 앞의 자기 번호
            (b"footnoteRef" | b"endnoteRef", _) if shown => {
                if let Some(mark) = ctx.note_mark.clone() {
                    acc.push_text(&mark, &DocxTextFormat { vert_align: Some(DocxVertAlign::Super), ..format });
                }
            }
            (b"drawing", false) => {
                let (image, boxes) = parse_drawing(reader, ctx, b"drawing")?;
                acc.runs.extend(image);
                acc.boxes.extend(boxes);
            }
            (b"pict" | b"object", false) => {
                let (image, boxes) = parse_drawing(reader, ctx, &name)?;
                acc.runs.extend(image);
                acc.boxes.extend(boxes);
            }
            // 윗주(w:rt)는 버리고 바탕 글(w:rubyBase 안의 w:r)은 남긴다
            (b"r", false) => parse_run(reader, ctx, acc, link)?,
            (b"delText" | b"instrText" | b"delInstrText" | b"Fallback" | b"rt", false) => skip(reader, &e)?,
            _ => {} // mc:AlternateContent · mc:Choice 는 안으로
        }
    }
    Ok(())
}

/// VML `style="width:100pt;height:50pt"` → px.
fn vml_size(style: &str) -> Option<(f64, f64)> {
    let get = |key: &str| -> Option<f64> {
        let value = style.split(';').find_map(|kv| kv.split_once(':').filter(|(k, _)| k.trim() == key).map(|(_, v)| v.trim()))?;
        let split = value.find(|c: char| c.is_ascii_alphabetic()).unwrap_or(value.len());
        let (num, unit) = value.split_at(split);
        let n: f64 = num.trim().parse().ok()?;
        Some(match unit {
            "pt" => n * 96.0 / 72.0,
            "in" => n * 96.0,
            "cm" => n * 96.0 / 2.54,
            "mm" => n * 96.0 / 25.4,
            _ => n,
        })
    };
    Some((get("width")?.round(), get("height")?.round()))
}

/// `w:drawing`(DrawingML) · `w:pict` · `w:object`(VML) 여는 태그 뒤 ~ 닫는 태그 → 그림 run, 글상자들.
fn parse_drawing(reader: &mut Reader<&[u8]>, ctx: &mut DocCtx, end: &[u8]) -> PartResult<(Option<DocxRun>, Vec<DocxBlock>)> {
    let (mut size, mut embed, mut chart, mut boxes) = (None, None, None, Vec::new());
    while let Some((e, empty)) = next_element(reader, end)? {
        match (local(&e).as_slice(), empty) {
            (b"extent", _) if size.is_none() => {
                let a = attrs(&e)?;
                let emu = |k: &str| -> PartResult<f64> { Ok(parse_f64(attr(&a, k).unwrap_or("0"), k)? / 9525.0) };
                size = Some((emu("cx")?.round(), emu("cy")?.round()));
            }
            (b"shape" | b"rect" | b"roundrect", _) if size.is_none() => {
                size = attr(&attrs(&e)?, "style").and_then(vml_size);
            }
            (b"blip", _) => embed = attr(&attrs(&e)?, "embed").map(String::from),
            (b"chart", _) => chart = attr(&attrs(&e)?, "id").map(String::from),
            (b"imagedata", _) => embed = attr(&attrs(&e)?, "id").map(String::from),
            (b"txbxContent", false) => {
                let blocks = parse_blocks(reader, b"txbxContent", ctx, None, None)?;
                boxes.push(DocxBlock::Textbox { blocks });
            }
            (b"Fallback", false) => skip(reader, &e)?,
            _ => {}
        }
    }
    let (width, height) = size.unwrap_or((0.0, 0.0));
    if let Some(chart) = chart.and_then(|rel_id| ctx.chart_index(&rel_id)) {
        return Ok((Some(DocxRun::Chart { chart, width, height }), boxes));
    }
    let run = embed.map(|rel_id| DocxRun::Image { image: ctx.image_index(&rel_id), width, height });
    Ok((run, boxes))
}

// ───────────────────────── 표 ─────────────────────────

struct RawCell {
    grid: usize,
    span: usize,
    row_span: u32,
    removed: bool,
    tc: TcPr,
    blocks: Vec<DocxBlock>,
}

struct RawRow {
    height: Option<f64>,
    cells: Vec<RawCell>,
    cond_bg: Option<String>,
}

fn parse_table(reader: &mut Reader<&[u8]>, ctx: &mut DocCtx) -> PartResult<DocxTable> {
    let mut tbl = TblPr::default();
    let mut col_widths = Vec::new();
    let mut rows: Vec<RawRow> = Vec::new();
    let mut style: Option<TableStyleResolved> = None;
    while let Some((e, empty)) = next_element(reader, b"tbl")? {
        match (local(&e).as_slice(), empty) {
            (b"tblPr", false) => tbl = read_tbl_pr(reader)?,
            (b"gridCol", _) => {
                let w = attr(&attrs(&e)?, "w").map(|v| parse_f64(v, "gridCol w")).transpose()?.unwrap_or(0.0);
                col_widths.push(twips_px(w));
            }
            (b"tr", false) => {
                let styles = ctx.styles;
                let st = style.get_or_insert_with(|| styles.table_style(tbl.style.as_deref()));
                let row = parse_row(reader, ctx, &tbl, st, rows.len())?;
                rows.push(row);
            }
            (b"tblPrEx" | b"tblGridChange" | b"Fallback" | b"del", false) => skip(reader, &e)?,
            _ => {}
        }
    }

    // vMerge: restart 칸이 아래로 이어진 칸 수만큼 rowSpan 을 늘리고, 이어진 칸은 뺀다.
    let mut open: HashMap<usize, (usize, usize)> = HashMap::new();
    for ri in 0..rows.len() {
        for ci in 0..rows[ri].cells.len() {
            let (grid, vmerge) = (rows[ri].cells[ci].grid, rows[ri].cells[ci].tc.vmerge);
            match vmerge {
                Some(true) => {
                    open.insert(grid, (ri, ci));
                }
                Some(false) => {
                    if let Some(&(r0, c0)) = open.get(&grid) {
                        rows[r0].cells[c0].row_span += 1;
                        rows[ri].cells[ci].removed = true;
                    }
                }
                None => {
                    open.remove(&grid);
                }
            }
        }
    }

    let style = style.unwrap_or_default();
    let n_rows = rows.len();
    let n_cols = rows.iter().flat_map(|r| &r.cells).map(|c| c.grid + c.span).fold(col_widths.len(), usize::max);
    // 칸 tcBorders → 표 tblBorders → 표 스타일 tblBorders. 가장자리면 top/bottom/left/right, 안쪽이면 insideH/insideV.
    let side = |direct: &Option<Option<DocxBorder>>, edge: bool, pick: &dyn Fn(&BorderSet) -> (&Option<Option<DocxBorder>>, &Option<Option<DocxBorder>>)| {
        let (tbl_outer, tbl_inner) = pick(&tbl.borders);
        let (style_outer, style_inner) = pick(&style.borders);
        [direct, if edge { tbl_outer } else { tbl_inner }, if edge { style_outer } else { style_inner }]
            .into_iter()
            .find_map(|c| c.clone())
            .flatten()
    };
    let out_rows = rows
        .into_iter()
        .enumerate()
        .map(|(ri, row)| DocxTableRow {
            height: row.height,
            cells: row
                .cells
                .into_iter()
                .filter(|c| !c.removed)
                .map(|c| {
                    let last_row = ri + c.row_span as usize >= n_rows;
                    let b = &c.tc.borders;
                    DocxCell {
                        blocks: c.blocks,
                        col_span: (c.span > 1).then_some(c.span as u32),
                        row_span: (c.row_span > 1).then_some(c.row_span),
                        bg: c.tc.bg.clone().or_else(|| row.cond_bg.clone()),
                        v_align: c.tc.v_align,
                        border_top: side(&b.top, ri == 0, &|s| (&s.top, &s.inside_h)),
                        border_bottom: side(&b.bottom, last_row, &|s| (&s.bottom, &s.inside_h)),
                        border_left: side(&b.left, c.grid == 0, &|s| (&s.left, &s.inside_v)),
                        border_right: side(&b.right, c.grid + c.span >= n_cols, &|s| (&s.right, &s.inside_v)),
                    }
                })
                .collect(),
        })
        .collect();
    Ok(DocxTable { col_widths, align: tbl.align, rows: out_rows })
}

/// `<w:tr>` 여는 태그 뒤 ~ 닫는 태그. 표 스타일 조건부 서식은 머리 행(firstRow)과 줄무늬(band1Horz · band2Horz)만.
fn parse_row(reader: &mut Reader<&[u8]>, ctx: &mut DocCtx, tbl: &TblPr, style: &TableStyleResolved, row_index: usize) -> PartResult<RawRow> {
    let header = tbl.look.first_row && row_index == 0;
    let cond_key = if header {
        Some("firstRow")
    } else if tbl.look.band_h {
        let data_index = row_index - usize::from(tbl.look.first_row);
        Some(if data_index % 2 == 0 { "band1Horz" } else { "band2Horz" })
    } else {
        None
    };
    let cond: Option<&CondFormat> = cond_key.and_then(|k| style.cond.get(k));
    let mut cell_ctx = CellCtx { ppr: style.ppr.clone(), rpr: style.rpr.clone() };
    if let Some(c) = cond {
        cell_ctx.ppr.overlay(&c.ppr);
        cell_ctx.rpr.overlay(&c.rpr);
    }
    let mut row = RawRow { height: None, cells: Vec::new(), cond_bg: cond.and_then(|c| c.bg.clone()) };
    let mut grid = 0usize;
    while let Some((e, empty)) = next_element(reader, b"tr")? {
        // trPr 는 안으로 들어가 trHeight · gridBefore 만 본다(둘 다 trPr 밖에는 오지 않는다).
        match (local(&e).as_slice(), empty) {
            (b"trHeight", _) => row.height = attr(&attrs(&e)?, "val").map(|v| parse_f64(v, "trHeight")).transpose()?.map(twips_px),
            (b"gridBefore", _) => grid += attr(&attrs(&e)?, "val").and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(0),
            (b"tc", false) => {
                let mut tc = TcPr { span: 1, ..TcPr::default() };
                let blocks = parse_blocks(reader, b"tc", ctx, Some(&cell_ctx), Some(&mut tc))?;
                let span = tc.span.max(1) as usize;
                row.cells.push(RawCell { grid, span, row_span: 1, removed: false, tc, blocks });
                grid += span;
            }
            (b"trPrChange" | b"tblPrEx" | b"Fallback" | b"del", false) => skip(reader, &e)?,
            _ => {}
        }
    }
    Ok(row)
}

// ───────────────────────── 그림 ─────────────────────────

fn sniff_image_mime(bytes: &[u8], path: &str) -> &'static str {
    let magic = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else if bytes.starts_with(b"II*\0") || bytes.starts_with(b"MM\0*") {
        Some("image/tiff")
    } else if bytes.starts_with(&[0xD7, 0xCD, 0xC6, 0x9A]) {
        Some("image/wmf")
    } else if bytes.len() >= 44 && &bytes[40..44] == b" EMF" {
        Some("image/emf")
    } else if bytes.starts_with(b"BM") {
        Some("image/bmp")
    } else {
        None
    };
    if let Some(m) = magic {
        return m;
    }
    let ext = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "bmp" => "image/bmp",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "tif" | "tiff" => "image/tiff",
        "emf" => "image/emf",
        "wmf" => "image/wmf",
        _ => "application/octet-stream",
    }
}

fn load_docx_images(zip: &mut OoxmlPackage, parts: &[Option<String>]) -> Vec<DocxImage> {
    let mut total = 0usize;
    parts
        .iter()
        .map(|part| {
            let Some(path) = part else {
                return DocxImage { mime: "application/octet-stream".into(), data: String::new() };
            };
            // 그림 하나가 빠지거나 깨졌다고 문서 전체를 못 보게 하지 않는다 — 같은 크기의 자리 표시 상자로 남긴다.
            let bytes = match read_part(zip, path) {
                Ok(Some((bytes, false))) => Some(bytes),
                Ok(Some((_, true))) => None,
                Ok(None) => {
                    log::warn!("[office] docx 그림 부분이 없다: {path}");
                    None
                }
                Err(e) => {
                    log::warn!("[office] docx 그림을 읽지 못했다 {path}: {e:?}");
                    None
                }
            };
            let mime = sniff_image_mime(bytes.as_deref().unwrap_or(&[]), path);
            let drawable = matches!(mime, "image/png" | "image/jpeg" | "image/gif" | "image/bmp" | "image/webp" | "image/svg+xml");
            let data = match bytes {
                Some(b) if drawable && b.len() <= DOCX_IMAGE_MAX && total + b.len() <= DOCX_IMAGES_TOTAL_MAX => {
                    total += b.len();
                    base64::engine::general_purpose::STANDARD.encode(&b)
                }
                _ => String::new(),
            };
            DocxImage { mime: mime.into(), data }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Cursor, Write};

    const PNG_1X1: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00,
        0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78,
        0x9C, 0x63, 0x00, 0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44,
        0xAE, 0x42, 0x60, 0x82,
    ];

    const TEST_STYLES: &str = r##"<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
<w:docDefaults>
<w:rPrDefault><w:rPr><w:rFonts w:asciiTheme="minorHAnsi" w:eastAsiaTheme="minorEastAsia" w:hAnsiTheme="minorHAnsi"/><w:sz w:val="22"/></w:rPr></w:rPrDefault>
<w:pPrDefault><w:pPr><w:spacing w:after="150" w:line="276" w:lineRule="auto"/></w:pPr></w:pPrDefault>
</w:docDefaults>
<w:latentStyles w:defLockedState="0"><w:lsdException w:name="Normal"/></w:latentStyles>
<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
<w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:basedOn w:val="Normal"/><w:pPr><w:outlineLvl w:val="0"/></w:pPr><w:rPr><w:b/><w:sz w:val="32"/></w:rPr></w:style>
<w:style w:type="character" w:styleId="Emphasis"><w:rPr><w:i/></w:rPr></w:style>
<w:style w:type="table" w:default="1" w:styleId="TableNormal"><w:tblPr><w:tblCellMar><w:top w:w="0" w:type="dxa"/><w:left w:w="108" w:type="dxa"/></w:tblCellMar></w:tblPr></w:style>
<w:style w:type="table" w:styleId="Banded"><w:basedOn w:val="TableNormal"/><w:tblStylePr w:type="firstRow"><w:rPr><w:b/></w:rPr><w:tcPr><w:shd w:val="clear" w:color="auto" w:fill="4472C4"/></w:tcPr></w:tblStylePr></w:style>
</w:styles>"##;

    const TEST_NUMBERING: &str = r##"<w:numbering xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
<w:abstractNum w:abstractNumId="0">
<w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/><w:pPr><w:ind w:left="720" w:hanging="360"/></w:pPr></w:lvl>
<w:lvl w:ilvl="1"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1.%2."/><w:pPr><w:ind w:left="1440" w:hanging="360"/></w:pPr></w:lvl>
</w:abstractNum>
<w:abstractNum w:abstractNumId="1"><w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="ganada"/><w:lvlText w:val="%1."/></w:lvl></w:abstractNum>
<w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num>
<w:num w:numId="2"><w:abstractNumId w:val="1"/></w:num>
</w:numbering>"##;

    const TEST_THEME: &str = r##"<a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><a:themeElements><a:fontScheme name="Office">
<a:majorFont><a:latin typeface="Calibri Light"/><a:ea typeface=""/><a:font script="Hang" typeface="맑은 고딕"/></a:majorFont>
<a:minorFont><a:latin typeface="Calibri"/><a:ea typeface=""/><a:font script="Jpan" typeface="游明朝"/><a:font script="Hang" typeface="맑은 고딕"/></a:minorFont>
</a:fontScheme></a:themeElements></a:theme>"##;

    const TEST_RELS: &str = r##"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>
<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/numbering" Target="numbering.xml"/>
<Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/theme" Target="theme/theme1.xml"/>
<Relationship Id="rId10" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media/image1.png"/>
<Relationship Id="rId11" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media/image2.emf"/>
<Relationship Id="rId20" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink" Target="https://example.com/a?b=1&amp;c=2" TargetMode="External"/>
</Relationships>"##;

    const DRAWING_PNG: &str = r##"<w:drawing><wp:inline><wp:extent cx="952500" cy="476250"/><wp:docPr id="1" name="Picture 1"/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:blipFill><a:blip r:embed="rId10"/></pic:blipFill><pic:spPr><a:xfrm><a:ext cx="1" cy="1"/></a:xfrm></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing>"##;

    fn docx_zip(body: &str) -> Vec<u8> {
        docx_zip_with(body, "", &[])
    }

    /// `extra_rels` 는 document.xml.rels 에 덧붙일 `<Relationship …/>` 들, `extra_parts` 는 (이름, 내용).
    fn docx_zip_with(body: &str, extra_rels: &str, extra_parts: &[(&str, &[u8])]) -> Vec<u8> {
        let document = format!(
            r##"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" xmlns:wps="http://schemas.microsoft.com/office/word/2010/wordprocessingShape" xmlns:v="urn:schemas-microsoft-com:vml"><w:body>{body}</w:body></w:document>"##
        );
        let mut emf = vec![0u8; 44];
        emf[40..44].copy_from_slice(b" EMF");
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        let rels = TEST_RELS.replace("</Relationships>", &format!("{extra_rels}</Relationships>"));
        let parts: [(&str, &[u8]); 7] = [
            ("word/document.xml", document.as_bytes()),
            ("word/_rels/document.xml.rels", rels.as_bytes()),
            ("word/styles.xml", TEST_STYLES.as_bytes()),
            ("word/numbering.xml", TEST_NUMBERING.as_bytes()),
            ("word/theme/theme1.xml", TEST_THEME.as_bytes()),
            ("word/media/image1.png", PNG_1X1),
            ("word/media/image2.emf", &emf),
        ];
        for (name, body) in parts.into_iter().chain(extra_parts.iter().copied()) {
            zip.start_file(name, opts).unwrap();
            zip.write_all(body).unwrap();
        }
        zip.finish().unwrap().into_inner()
    }

    fn read(body: &str) -> DocxView {
        read_docx(&docx_zip(body)).unwrap()
    }

    fn para(view: &DocxView, i: usize) -> &DocxParagraph {
        match &view.blocks[i] {
            DocxBlock::P(p) => p,
            other => panic!("block {i} is not a paragraph: {other:?}"),
        }
    }

    fn text_run(p: &DocxParagraph, i: usize) -> &DocxTextRun {
        match &p.runs[i] {
            DocxRun::Text(t) => t,
            other => panic!("run {i} is not text: {other:?}"),
        }
    }

    fn plain(p: &DocxParagraph) -> String {
        p.runs.iter().map(|r| if let DocxRun::Text(t) = r { t.text.as_str() } else { "|" }).collect()
    }

    #[test]
    fn docx_units_and_page() {
        assert_eq!(twips_px(1440.0), 96.0);
        let view = read(&format!(
            r##"<w:p><w:r><w:rPr><w:sz w:val="32"/></w:rPr><w:t>x</w:t></w:r><w:r>{DRAWING_PNG}</w:r></w:p>
<w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="720" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>"##
        ));
        let p = para(&view, 0);
        assert_eq!(text_run(p, 0).format.font_size, 16.0);
        assert_eq!(p.runs[1], DocxRun::Image { image: 0, width: 100.0, height: 50.0 });
        assert_eq!(view.page, DocxPage { width: 794.0, margin_top: 48.0, margin_right: 96.0, margin_bottom: 96.0, margin_left: 96.0 });
        assert_eq!(read("<w:p/>").page, DOCX_DEFAULT_PAGE, "sectPr 이 없으면 A4 · 96");
    }

    #[test]
    fn docx_style_inheritance() {
        let view = read(
            r##"<w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>H</w:t></w:r><w:r><w:rPr><w:b w:val="0"/></w:rPr><w:t>off</w:t></w:r></w:p>
<w:p><w:r><w:rPr><w:rStyle w:val="Emphasis"/></w:rPr><w:t>em</w:t></w:r></w:p>"##,
        );
        let h = para(&view, 0);
        assert_eq!(h.heading, Some(1));
        let (on, off) = (text_run(h, 0), text_run(h, 1));
        assert!(on.format.bold && on.format.font_size == 16.0);
        assert!(!off.format.bold, "<w:b w:val=\"0\"/> 은 끈다");
        let normal = para(&view, 1);
        assert_eq!(normal.heading, None, "pStyle 없는 문단은 Normal");
        assert_eq!((normal.space_after, normal.line_height), (Some(10.0), Some(1.15)));
        let em = text_run(normal, 0);
        assert!(em.format.italic && !em.format.bold);
        assert_eq!(em.format.font_size, 11.0, "docDefaults sz=22");
    }

    #[test]
    fn docx_fonts_and_colors() {
        let view = read(
            r##"<w:p><w:pPr><w:shd w:val="clear" w:fill="D9E2F3"/></w:pPr>
<w:r><w:rPr><w:rFonts w:ascii="Arial" w:eastAsia="맑은 고딕"/><w:color w:val="FF0000"/><w:highlight w:val="yellow"/></w:rPr><w:t>a</w:t></w:r>
<w:r><w:rPr><w:color w:val="auto"/><w:shd w:fill="00FF00"/></w:rPr><w:t>b</w:t></w:r></w:p>"##,
        );
        let p = para(&view, 0);
        assert_eq!(p.bg.as_deref(), Some("#d9e2f3"));
        let a = &text_run(p, 0).format;
        assert_eq!((a.font_name.as_str(), a.font_name_ea.as_deref()), ("Arial", Some("맑은 고딕")));
        assert_eq!((a.color.as_deref(), a.highlight.as_deref()), (Some("#ff0000"), Some("#ffff00")));
        let b = &text_run(p, 1).format;
        assert_eq!(b.font_name, "Calibri", "asciiTheme minorHAnsi → 테마 minorFont latin");
        assert_eq!(b.font_name_ea.as_deref(), Some("맑은 고딕"), "eastAsiaTheme → script=Hang");
        assert_eq!(b.color, None, "auto 는 색 없음");
        assert_eq!(b.highlight.as_deref(), Some("#00ff00"), "글자 음영은 형광펜 자리로");
    }

    #[test]
    fn docx_run_content_rules() {
        let view = read(
            r##"<w:p><w:r><w:t>a</w:t><w:tab/><w:t>b</w:t><w:br/><w:t>c</w:t></w:r><w:del><w:r><w:delText>gone</w:delText></w:r></w:del><w:ins><w:r><w:t>new</w:t></w:r></w:ins><w:r><w:rPr><w:vanish/></w:rPr><w:t>hidden</w:t></w:r></w:p>
<w:p><w:r><w:t>A</w:t><w:br w:type="page"/><w:t>B</w:t></w:r></w:p>
<w:p><w:r><w:t xml:space="preserve">Page </w:t></w:r><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> PAGE </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>3</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p>
<w:p><w:r><w:ruby><w:rubyPr/><w:rt><w:r><w:t>かん</w:t></w:r></w:rt><w:rubyBase><w:r><w:t>漢</w:t></w:r></w:rubyBase></w:ruby></w:r></w:p>"##,
        );
        let p = para(&view, 0);
        assert_eq!(plain(p), "a\tb|cnew");
        assert_eq!(p.runs[1], DocxRun::Break);
        assert_eq!(plain(para(&view, 1)), "A");
        assert_eq!(view.blocks[2], DocxBlock::PageBreak);
        assert_eq!(plain(para(&view, 3)), "B");
        assert_eq!(plain(para(&view, 4)), "Page 3", "필드는 결과 글자만");
        assert_eq!(plain(para(&view, 5)), "漢", "윗주는 버리고 바탕 글만");
        let view = read(&format!(
            r##"<w:p><w:r><w:rPr><w:rFonts w:ascii="Wingdings" w:hAnsi="Wingdings"/></w:rPr><w:t>{}</w:t></w:r><w:r><w:t>a{}{}</w:t></w:r></w:p>"##,
            '\u{e0}', '\u{f0e0}', '\u{f021}'
        ));
        assert_eq!(plain(para(&view, 0)), "→a→\u{f021}", "기호 글꼴 본문 · 글꼴 없는 U+F0E0 · 표에 없는 글자는 그대로");
    }

    #[test]
    fn docx_hyperlinks() {
        let view = read(
            r##"<w:p><w:hyperlink r:id="rId20"><w:r><w:t>site</w:t></w:r></w:hyperlink><w:hyperlink w:anchor="_Toc1"><w:r><w:t>toc</w:t></w:r></w:hyperlink></w:p>"##,
        );
        let p = para(&view, 0);
        assert_eq!(text_run(p, 0).format.link.as_deref(), Some("https://example.com/a?b=1&c=2"));
        assert_eq!(text_run(p, 1).format.link, None, "w:anchor 만 있으면 링크가 아니다");
    }

    #[test]
    fn docx_list_markers() {
        let item = |num: u32, lvl: u32| format!(r##"<w:p><w:pPr><w:numPr><w:ilvl w:val="{lvl}"/><w:numId w:val="{num}"/></w:numPr></w:pPr><w:r><w:t>x</w:t></w:r></w:p>"##);
        let body: String = [(1, 0), (1, 1), (1, 1), (1, 0), (1, 1), (2, 0), (2, 0)].iter().map(|(n, l)| item(*n, *l)).collect();
        let view = read(&body);
        let markers: Vec<String> = (0..7).map(|i| para(&view, i).list.as_ref().unwrap().marker.clone()).collect();
        assert_eq!(markers, ["1.", "1.1.", "1.2.", "2.", "2.1.", "가.", "나."]);
        let first = para(&view, 0);
        assert_eq!((first.indent_left, first.indent_first_line), (Some(48.0), Some(-24.0)), "수준의 들여쓰기");
        assert_eq!(para(&view, 1).list.as_ref().unwrap().level, 1);
    }

    #[test]
    fn docx_table_spans_borders_and_header() {
        let table = |look: &str| {
            format!(
                r##"<w:tbl><w:tblPr><w:tblStyle w:val="Banded"/><w:tblBorders><w:insideH w:val="single" w:sz="12" w:color="FF0000"/></w:tblBorders>{look}</w:tblPr>
<w:tblGrid><w:gridCol w:w="1500"/><w:gridCol w:w="3000"/></w:tblGrid>
<w:tr><w:tc><w:tcPr><w:gridSpan w:val="2"/></w:tcPr><w:p><w:r><w:t>head</w:t></w:r></w:p></w:tc></w:tr>
<w:tr><w:trPr><w:trHeight w:val="600"/></w:trPr><w:tc><w:tcPr><w:vMerge w:val="restart"/></w:tcPr><w:p><w:r><w:t>m</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>r1</w:t></w:r></w:p></w:tc></w:tr>
<w:tr><w:tc><w:tcPr><w:vMerge/></w:tcPr><w:p/></w:tc><w:tc><w:p><w:r><w:t>r2</w:t></w:r></w:p></w:tc></w:tr>
<w:tr><w:tc><w:tcPr><w:vMerge/></w:tcPr><w:p/></w:tc><w:tc><w:tcPr><w:shd w:val="clear" w:fill="FFFF00"/><w:vAlign w:val="center"/></w:tcPr><w:p><w:r><w:t>r3</w:t></w:r></w:p></w:tc></w:tr>
</w:tbl>"##
            )
        };
        let view = read(&(table(r##"<w:tblLook w:val="04A0" w:firstRow="1" w:noHBand="1"/>"##) + &table(r##"<w:tblLook w:firstRow="0"/>"##)));
        let DocxBlock::Table(t) = &view.blocks[0] else { panic!("{:?}", view.blocks[0]) };
        assert_eq!(t.col_widths, [100.0, 200.0]);
        let cell_text = |c: &DocxCell| match &c.blocks[0] {
            DocxBlock::P(p) => plain(p),
            other => panic!("{other:?}"),
        };
        let red = Some(DocxBorder { color: "#ff0000".into(), width: 2.0, line: DocxBorderLine::Solid });

        let head = &t.rows[0].cells[0];
        assert_eq!((head.col_span, head.bg.as_deref()), (Some(2), Some("#4472c4")));
        let DocxBlock::P(head_p) = &head.blocks[0] else { panic!() };
        assert!(text_run(head_p, 0).format.bold, "표 스타일 firstRow 의 rPr");
        assert_eq!((head.border_top.clone(), head.border_bottom.clone()), (None, red.clone()));

        assert_eq!(t.rows[1].height, Some(40.0));
        let merged = &t.rows[1].cells[0];
        assert_eq!((cell_text(merged), merged.row_span), ("m".to_string(), Some(3)));
        assert_eq!(merged.border_bottom, None, "마지막 행까지 내려간 칸은 표의 bottom(없음)");
        assert_eq!(t.rows[1].cells[1].bg, None, "noHBand=1 이면 줄무늬 없음");
        assert_eq!(t.rows[2].cells.len(), 1, "vMerge 로 이어진 칸은 응답에 없다");
        let inner = &t.rows[2].cells[0];
        assert_eq!(cell_text(inner), "r2");
        assert_eq!((inner.border_top.clone(), inner.border_bottom.clone()), (red.clone(), red.clone()), "insideH");
        let r3 = &t.rows[3].cells[0];
        assert_eq!((r3.bg.as_deref(), r3.v_align), (Some("#ffff00"), Some(DocxVAlign::Middle)));

        let DocxBlock::Table(t2) = &view.blocks[1] else { panic!() };
        assert_eq!(t2.rows[0].cells[0].bg, None, "tblLook firstRow=0 이면 머리 행 배경 없음");
    }

    #[test]
    fn docx_textbox_reads_choice_only() {
        let view = read(
            r##"<w:p><w:r><w:t>host</w:t></w:r><w:r><mc:AlternateContent><mc:Choice Requires="wps"><w:drawing><wp:anchor><wp:extent cx="1905000" cy="952500"/><a:graphic><a:graphicData><wps:wsp><wps:txbx><w:txbxContent><w:p><w:r><w:t>inside</w:t></w:r></w:p></w:txbxContent></wps:txbx></wps:wsp></a:graphicData></a:graphic></wp:anchor></w:drawing></mc:Choice><mc:Fallback><w:pict><v:shape style="width:150pt;height:75pt"><v:textbox><w:txbxContent><w:p><w:r><w:t>inside</w:t></w:r></w:p></w:txbxContent></v:textbox></v:shape></w:pict></mc:Fallback></mc:AlternateContent></w:r></w:p>"##,
        );
        assert_eq!(view.blocks.len(), 2);
        assert_eq!(plain(para(&view, 0)), "host");
        let DocxBlock::Textbox { blocks } = &view.blocks[1] else { panic!("{:?}", view.blocks[1]) };
        let DocxBlock::P(inside) = &blocks[0] else { panic!() };
        assert_eq!(plain(inside), "inside");
        assert_eq!(serde_json::to_string(&view).unwrap().matches("inside").count(), 1, "Fallback 은 읽지 않는다");
    }

    #[test]
    fn docx_images_png_and_emf() {
        let emf = DRAWING_PNG.replace("rId10", "rId11");
        let view = read(&format!("<w:p><w:r>{DRAWING_PNG}</w:r><w:r>{emf}</w:r><w:r>{DRAWING_PNG}</w:r></w:p>"));
        assert_eq!(view.images.len(), 2, "같은 그림은 한 번만 싣는다");
        assert_eq!(view.images[0].mime, "image/png");
        assert_eq!(view.images[0].data, base64::engine::general_purpose::STANDARD.encode(PNG_1X1));
        assert_eq!(view.images[1], DocxImage { mime: "image/emf".into(), data: String::new() });
        let p = para(&view, 0);
        assert!(matches!(p.runs[0], DocxRun::Image { image: 0, .. }));
        assert!(matches!(p.runs[1], DocxRun::Image { image: 1, .. }));
        assert!(matches!(p.runs[2], DocxRun::Image { image: 0, .. }));
        assert_eq!(vml_size("position:absolute;width:150pt;height:1in"), Some((200.0, 96.0)));
    }

    #[test]
    fn docx_block_limit_truncates() {
        let body = "<w:p><w:r><w:t>x</w:t></w:r></w:p>".repeat(5) + r##"<w:sectPr><w:pgSz w:w="12240"/></w:sectPr>"##;
        let view = read_docx_limited(&docx_zip(&body), DocxLimits { blocks: 2 }).unwrap();
        assert!(view.truncated);
        assert_eq!(view.blocks.len(), 2);
        assert_eq!(view.page.width, 816.0, "상한 뒤에도 끝의 sectPr 은 읽는다");
        assert!(!read(&body).truncated);
    }

    #[test]
    fn docx_read_end_to_end() {
        let view = read(&format!(
            r##"<w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Title</w:t></w:r></w:p>
<w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="2"/></w:numPr><w:jc w:val="center"/></w:pPr><w:r><w:rPr><w:rStyle w:val="Emphasis"/><w:color w:val="FF0000"/></w:rPr><w:t>item</w:t></w:r></w:p>
<w:tbl><w:tblGrid><w:gridCol w:w="1440"/></w:tblGrid><w:tr><w:tc><w:p><w:r><w:t>c</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
<w:p><w:r>{DRAWING_PNG}</w:r></w:p>
<w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>"##
        ));
        let text = |text: &str, extra: serde_json::Value| {
            let mut run = serde_json::json!({"t": "text", "text": text, "fontSize": 11.0, "fontName": "Calibri", "fontNameEa": "맑은 고딕"});
            run.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            run
        };
        let expected = serde_json::json!({
            "page": {"width": 794.0, "marginTop": 96.0, "marginRight": 96.0, "marginBottom": 96.0, "marginLeft": 96.0},
            "blocks": [
                {"type": "p", "runs": [text("Title", serde_json::json!({"bold": true, "fontSize": 16.0}))],
                 "spaceAfter": 10.0, "lineHeight": 1.15, "heading": 1},
                {"type": "p", "runs": [text("item", serde_json::json!({"italic": true, "color": "#ff0000"}))],
                 "align": "center", "spaceAfter": 10.0, "lineHeight": 1.15, "list": {"marker": "가.", "level": 0}},
                {"type": "table", "colWidths": [96.0], "rows": [{"cells": [{"blocks": [
                    {"type": "p", "runs": [text("c", serde_json::json!({}))], "spaceAfter": 10.0, "lineHeight": 1.15}
                ]}]}]},
                {"type": "p", "runs": [{"t": "image", "image": 0, "width": 100.0, "height": 50.0}], "spaceAfter": 10.0, "lineHeight": 1.15},
            ],
            "footnotes": [], "endnotes": [], "charts": [],
            "images": [{"mime": "image/png", "data": base64::engine::general_purpose::STANDARD.encode(PNG_1X1)}],
            "truncated": false,
            "parts": {"body": "word/document.xml"},
        });
        assert_eq!(without_at(serde_json::to_value(&view).unwrap()), expected);

        // 차트와 각주가 든 작은 문서
        let bytes = docx_zip_with(
            &format!(r##"<w:p><w:r><w:t>v</w:t></w:r><w:r><w:footnoteReference w:id="2"/></w:r></w:p><w:p><w:r>{}</w:r></w:p>"##, chart_drawing("rId35")),
            &format!("{}{}", rel("rId33", "footnotes", "footnotes.xml"), rel("rId35", "chart", "charts/chart1.xml")),
            &[("word/footnotes.xml", FOOTNOTES.as_bytes()), ("word/charts/chart1.xml", BAR_CHART.as_bytes())],
        );
        let view = read_docx(&bytes).unwrap();
        let common = serde_json::json!({"spaceAfter": 10.0, "lineHeight": 1.15});
        let with = |mut p: serde_json::Value| {
            p.as_object_mut().unwrap().extend(common.as_object().unwrap().clone());
            p
        };
        let expected = serde_json::json!({
            "page": {"width": 794.0, "marginTop": 96.0, "marginRight": 96.0, "marginBottom": 96.0, "marginLeft": 96.0},
            "blocks": [
                with(serde_json::json!({"type": "p", "runs": [text("v", serde_json::json!({})), text("1", serde_json::json!({"vertAlign": "super", "note": {"kind": "foot", "index": 0}}))]})),
                with(serde_json::json!({"type": "p", "runs": [{"t": "chart", "chart": 0, "width": 100.0, "height": 50.0}]})),
            ],
            "footnotes": [{"mark": "1", "blocks": [
                with(serde_json::json!({"type": "p", "runs": [text("1", serde_json::json!({"vertAlign": "super"})), text(" two", serde_json::json!({}))]})),
            ]}],
            "endnotes": [],
            "charts": [{"kind": "bar", "grouping": "clustered", "title": "S1", "categories": ["A", "B"],
                        "series": [{"name": "S1", "values": [1.0, 2.0]}], "palette": []}],
            "images": [],
            "truncated": false,
            "parts": {"body": "word/document.xml", "footnotes": "word/footnotes.xml"},
        });
        assert_eq!(without_at(serde_json::to_value(&view).unwrap()), expected);
    }

    /// 문단 `at` 은 바이트 위치라 기대값 JSON 에서는 빼고 따로 잰다(docx_paragraph_at_*).
    fn without_at(mut v: serde_json::Value) -> serde_json::Value {
        match &mut v {
            serde_json::Value::Object(m) => {
                m.remove("at");
                for x in m.values_mut() {
                    *x = without_at(x.take());
                }
            }
            serde_json::Value::Array(a) => {
                for x in a.iter_mut() {
                    *x = without_at(x.take());
                }
            }
            _ => {}
        }
        v
    }

    fn zip_part(zip_bytes: &[u8], name: &str) -> String {
        let mut zip = open_package(zip_bytes).unwrap();
        String::from_utf8(read_required_part(&mut zip, name).unwrap()).unwrap()
    }

    /// (글자, at) — 표 칸 · 글상자 안까지 문서 순서로.
    fn paragraph_ats(blocks: &[DocxBlock], out: &mut Vec<(String, Option<u64>)>) {
        for b in blocks {
            match b {
                DocxBlock::P(p) => out.push((plain(p), p.at)),
                DocxBlock::Table(t) => t.rows.iter().flat_map(|r| &r.cells).for_each(|c| paragraph_ats(&c.blocks, out)),
                DocxBlock::Textbox { blocks } => paragraph_ats(blocks, out),
                DocxBlock::PageBreak => {}
            }
        }
    }

    /// `xml` 의 `<w:p>` · `<w:p …>` · `<w:p/>` 마다 시작 태그 끝 위치 — `skip` 범위(읽지 않는 Fallback) 안의 것은 뺀다.
    fn w_p_ends(xml: &str, skip: Option<(usize, usize)>) -> Vec<u64> {
        xml.match_indices("<w:p")
            .filter(|(i, _)| matches!(xml.as_bytes()[i + 4], b'>' | b' ' | b'/'))
            .filter(|(i, _)| !skip.is_some_and(|(a, b)| (a..b).contains(i)))
            .map(|(i, _)| (i + xml[i..].find('>').unwrap() + 1) as u64)
            .collect()
    }

    fn assert_at_is_w_p(xml: &str, at: u64) {
        let head = &xml[..at as usize];
        let tag = &head[head.rfind('<').unwrap()..];
        assert!(tag == "<w:p>" || tag == "<w:p/>" || tag.starts_with("<w:p "), "{at}: {tag}");
    }

    #[test]
    fn docx_paragraph_at_points_at_w_p() {
        let header1 = r##"<w:hdr><w:p><w:r><w:t>Head</w:t></w:r></w:p><w:p w:rsidR="00AB"><w:r><w:t>Head2</w:t></w:r></w:p></w:hdr>"##;
        let txbx = |s: &str| format!("<w:txbxContent><w:p><w:r><w:t>{s}</w:t></w:r></w:p></w:txbxContent>");
        let body = format!(
            r##"<w:p w:rsidR="1"><w:r><w:t>one</w:t></w:r></w:p>
<w:p><w:r><w:t>before</w:t><w:br w:type="page"/><w:t>after</w:t></w:r></w:p>
<w:p/>
<w:tbl><w:tblGrid><w:gridCol w:w="1440"/></w:tblGrid><w:tr><w:tc><w:p><w:r><w:t>cell</w:t></w:r></w:p><w:p><w:r><w:t>cell2</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
<w:p><w:r><w:t>host</w:t></w:r><w:r><mc:AlternateContent><mc:Choice Requires="wps"><w:drawing><wp:anchor><wp:extent cx="1905000" cy="952500"/><a:graphic><a:graphicData><wps:wsp><wps:txbx>{}</wps:txbx></wps:wsp></a:graphicData></a:graphic></wp:anchor></w:drawing></mc:Choice><mc:Fallback><w:pict><v:shape style="width:150pt;height:75pt"><v:textbox>{}</v:textbox></v:shape></w:pict></mc:Fallback></mc:AlternateContent></w:r></w:p>
<w:p><w:r><w:t>See</w:t></w:r><w:r><w:footnoteReference w:id="2"/></w:r><w:r><w:footnoteReference w:id="3"/></w:r></w:p>
<w:sectPr><w:headerReference w:type="default" r:id="rId30"/></w:sectPr>"##,
            txbx("inside"),
            txbx("inside")
        );
        let rels = [rel("rId30", "header", "header1.xml"), rel("rId33", "footnotes", "footnotes.xml")].concat();
        let bytes = docx_zip_with(&body, &rels, &[("word/header1.xml", header1.as_bytes()), ("word/footnotes.xml", FOOTNOTES.as_bytes())]);
        let view = read_docx(&bytes).unwrap();
        assert_eq!(
            view.parts,
            DocxParts { body: "word/document.xml".into(), header: Some("word/header1.xml".into()), footnotes: Some("word/footnotes.xml".into()), ..Default::default() }
        );

        let document = zip_part(&bytes, "word/document.xml");
        let mut body_ats = Vec::new();
        paragraph_ats(&view.blocks, &mut body_ats);
        let texts: Vec<&str> = body_ats.iter().map(|(t, _)| t.as_str()).collect();
        assert_eq!(texts, ["one", "before", "after", "", "cell", "cell2", "host", "inside", "See12"]);
        let ats: Vec<u64> = body_ats.iter().map(|(t, at)| at.unwrap_or_else(|| panic!("{t}: at 없음"))).collect();
        assert_eq!(ats[1], ats[2], "쪽 나눔으로 갈린 블록은 같은 w:p");
        for at in &ats {
            assert_at_is_w_p(&document, *at);
        }
        let mut distinct = ats.clone();
        distinct.dedup();
        let fallback = (document.find("<mc:Fallback>").unwrap(), document.find("</mc:Fallback>").unwrap());
        // 글상자(Choice) 문단은 바깥 문단 뒤에 흘리지만 위치는 문서 순서가 아니다 — 정렬해 비교한다
        distinct.sort_unstable();
        assert_eq!(distinct, w_p_ends(&document, Some(fallback)), "읽은 w:p 마다 서로 다른 at, Fallback 안의 것은 없다");

        let header = zip_part(&bytes, "word/header1.xml");
        let mut head_ats = Vec::new();
        paragraph_ats(view.header.as_deref().unwrap(), &mut head_ats);
        assert_eq!(head_ats.iter().map(|(_, at)| at.unwrap()).collect::<Vec<_>>(), w_p_ends(header1, None));
        for (_, at) in &head_ats {
            assert_at_is_w_p(&header, at.unwrap());
        }

        let footnotes = zip_part(&bytes, "word/footnotes.xml");
        let note_ats: Vec<u64> = view.footnotes.iter().flat_map(|n| {
            let mut v = Vec::new();
            paragraph_ats(&n.blocks, &mut v);
            v.into_iter().map(|(_, at)| at.unwrap())
        }).collect();
        // 구분선(id 0 · 1)의 문단은 읽지 않는다 — 본문 각주 둘의 문단만
        assert_eq!(note_ats, w_p_ends(&footnotes, None)[2..]);

        // 교차: 쓰기 쪽 모형이 리더가 준 모든 at 에서 문단을 찾는다
        use crate::office::ooxml_text_edit::{ooxml_paragraph_text, OoxmlTextDialect};
        let found = |xml: &str, at: u64| ooxml_paragraph_text(xml.as_bytes(), OoxmlTextDialect::Word, at).unwrap_or_else(|e| panic!("{at}: {e:?}"));
        let model: Vec<String> = ats.iter().map(|at| found(&document, *at)).collect();
        assert_eq!((model[0].as_str(), model[1].as_str(), model[4].as_str(), model[7].as_str()), ("one", "beforeafter", "cell", "inside"));
        for (_, at) in &head_ats {
            found(&header, at.unwrap());
        }
        for at in &note_ats {
            found(&footnotes, *at);
        }
    }

    const BAR_CHART: &str = r#"<c:chartSpace><c:chart><c:plotArea><c:barChart><c:barDir val="col"/><c:grouping val="clustered"/><c:ser><c:idx val="0"/><c:tx><c:strRef><c:strCache><c:ptCount val="1"/><c:pt idx="0"><c:v>S1</c:v></c:pt></c:strCache></c:strRef></c:tx><c:cat><c:strRef><c:strCache><c:ptCount val="2"/><c:pt idx="0"><c:v>A</c:v></c:pt><c:pt idx="1"><c:v>B</c:v></c:pt></c:strCache></c:strRef></c:cat><c:val><c:numRef><c:numCache><c:ptCount val="2"/><c:pt idx="0"><c:v>1</c:v></c:pt><c:pt idx="1"><c:v>2</c:v></c:pt></c:numCache></c:numRef></c:val></c:ser></c:barChart></c:plotArea></c:chart></c:chartSpace>"#;

    /// id 0 · 1 은 구분선, 2 · 3 이 본문 각주.
    const FOOTNOTES: &str = r##"<w:footnotes><w:footnote w:type="separator" w:id="0"><w:p><w:r><w:separator/></w:r></w:p></w:footnote><w:footnote w:type="continuationSeparator" w:id="1"><w:p><w:r><w:continuationSeparator/></w:r></w:p></w:footnote><w:footnote w:id="2"><w:p><w:r><w:footnoteRef/></w:r><w:r><w:t xml:space="preserve"> two</w:t></w:r></w:p></w:footnote><w:footnote w:id="3"><w:p><w:r><w:t>three</w:t></w:r></w:p></w:footnote></w:footnotes>"##;

    fn rel(id: &str, ty: &str, target: &str) -> String {
        format!(r#"<Relationship Id="{id}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/{ty}" Target="{target}"/>"#)
    }

    fn chart_drawing(rid: &str) -> String {
        format!(
            r##"<w:drawing><wp:inline><wp:extent cx="952500" cy="476250"/><wp:docPr id="2" name="Chart 1"/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/chart"><c:chart r:id="{rid}"/></a:graphicData></a:graphic></wp:inline></w:drawing>"##
        )
    }

    #[test]
    fn docx_header_footer_notes_chart_math() {
        const GIF: &[u8] = b"GIF89a\x01\x00\x01\x00";
        let header_rels = rel("rId10", "image", "media/image3.gif");
        let header1 = format!(r##"<w:hdr><w:p><w:r><w:t>Head</w:t></w:r><w:r>{DRAWING_PNG}</w:r></w:p></w:hdr>"##);
        let parts: Vec<(&str, Vec<u8>)> = vec![
            ("word/header1.xml", header1.into_bytes()),
            ("word/_rels/header1.xml.rels", format!("<Relationships>{header_rels}</Relationships>").into_bytes()),
            ("word/media/image3.gif", GIF.to_vec()),
            ("word/footer1.xml", br##"<w:ftr><w:p><w:r><w:t>Foot</w:t></w:r></w:p></w:ftr>"##.to_vec()),
            ("word/header2.xml", br##"<w:hdr><w:p><w:r><w:t>Second</w:t></w:r></w:p></w:hdr>"##.to_vec()),
            ("word/footnotes.xml", FOOTNOTES.as_bytes().to_vec()),
            ("word/endnotes.xml", br##"<w:endnotes><w:endnote w:type="separator" w:id="0"><w:p/></w:endnote><w:endnote w:id="2"><w:p><w:r><w:endnoteRef/></w:r><w:r><w:t>End</w:t></w:r></w:p></w:endnote></w:endnotes>"##.to_vec()),
            ("word/charts/chart1.xml", BAR_CHART.as_bytes().to_vec()),
        ];
        let parts: Vec<(&str, &[u8])> = parts.iter().map(|(n, b)| (*n, b.as_slice())).collect();
        let rels = [
            rel("rId30", "header", "header1.xml"),
            rel("rId31", "footer", "footer1.xml"),
            rel("rId32", "header", "header2.xml"),
            rel("rId33", "footnotes", "footnotes.xml"),
            rel("rId34", "endnotes", "endnotes.xml"),
            rel("rId35", "chart", "charts/chart1.xml"),
        ]
        .concat();
        let body = format!(
            r##"<w:p><w:r><w:t>See</w:t></w:r><w:r><w:footnoteReference w:id="2"/></w:r><w:r><w:footnoteReference w:customMarkFollows="1" w:id="3"/><w:t>*</w:t></w:r><w:r><w:endnoteReference w:id="2"/></w:r><w:r>{DRAWING_PNG}</w:r></w:p>
<w:p><w:r>{}</w:r></w:p>
<w:p><m:oMathPara><m:oMathParaPr/><m:oMath><m:r><m:t>x</m:t></m:r></m:oMath></m:oMathPara></w:p>
<w:p><w:r><w:t>a</w:t></w:r><m:oMath><m:sSup><m:e><m:r><m:t>y</m:t></m:r></m:e><m:sup><m:r><m:t>2</m:t></m:r></m:sup></m:sSup></m:oMath></w:p>
<w:sectPr><w:headerReference w:type="default" r:id="rId30"/><w:headerReference w:type="first" r:id="rId32"/><w:footerReference w:type="default" r:id="rId31"/></w:sectPr>"##,
            chart_drawing("rId35")
        );
        let view = read_docx(&docx_zip_with(&body, &rels, &parts)).unwrap();

        // 각주 id 2 → "1"(위 첨자 · note foot 0), 사용자 지정 기호 "*" → foot 1, 미주 → "i"
        let p = para(&view, 0);
        let note = |i: usize| (text_run(p, i).text.as_str(), text_run(p, i).format.note, text_run(p, i).format.vert_align);
        assert_eq!(note(1), ("1", Some(DocxNoteRef { kind: DocxNoteKind::Foot, index: 0 }), Some(DocxVertAlign::Super)));
        assert_eq!(note(2), ("*", Some(DocxNoteRef { kind: DocxNoteKind::Foot, index: 1 }), None));
        assert_eq!(note(3), ("i", Some(DocxNoteRef { kind: DocxNoteKind::End, index: 0 }), Some(DocxVertAlign::Super)));
        let note_text = |n: &DocxNote| match &n.blocks[0] {
            DocxBlock::P(p) => plain(p),
            other => panic!("{other:?}"),
        };
        // 구분선(id 0 · 1)은 없고 참조 순서대로
        assert_eq!(view.footnotes.iter().map(|n| (n.mark.as_str(), note_text(n))).collect::<Vec<_>>(), [("1", "1 two".to_string()), ("*", "three".to_string())]);
        assert_eq!(view.endnotes.iter().map(|n| (n.mark.as_str(), note_text(n))).collect::<Vec<_>>(), [("i", "iEnd".to_string())]);

        // 머리글 그림: 본문과 같은 rId10 이지만 머리글 rels 로 다른 그림
        assert!(matches!(p.runs[4], DocxRun::Image { image: 0, .. }));
        let Some([DocxBlock::P(head)]) = view.header.as_deref() else { panic!("{:?}", view.header) };
        assert_eq!(plain(head), "Head|");
        assert!(matches!(head.runs[1], DocxRun::Image { image: 1, .. }));
        assert_eq!((view.images[0].mime.as_str(), view.images[1].mime.as_str()), ("image/png", "image/gif"));
        let Some([DocxBlock::P(foot)]) = view.footer.as_deref() else { panic!("{:?}", view.footer) };
        assert_eq!(plain(foot), "Foot");

        assert_eq!(para(&view, 1).runs, [DocxRun::Chart { chart: 0, width: 100.0, height: 50.0 }]);
        assert_eq!((view.charts.len(), view.charts[0].categories.clone()), (1, vec!["A".to_string(), "B".to_string()]));

        let x = MathNode::Text { text: "x".into(), plain: false };
        assert_eq!(para(&view, 2).runs, [DocxRun::Math { math: x, block: true }]);
        let p3 = para(&view, 3);
        assert_eq!(plain(p3), "a|");
        assert!(matches!(&p3.runs[1], DocxRun::Math { math: MathNode::Sup { .. }, block: false }));

        // 두 구역: 마지막 sectPr 에 머리글이 없으면 앞 구역의 것
        let body = r##"<w:p><w:pPr><w:sectPr><w:headerReference w:type="default" r:id="rId32"/></w:sectPr></w:pPr><w:r><w:t>s1</w:t></w:r></w:p><w:p><w:r><w:t>s2</w:t></w:r></w:p><w:sectPr><w:pgSz w:w="12240"/></w:sectPr>"##;
        let view = read_docx(&docx_zip_with(body, &rels, &parts)).unwrap();
        let Some([DocxBlock::P(head)]) = view.header.as_deref() else { panic!("{:?}", view.header) };
        assert_eq!((plain(head).as_str(), view.footer.is_none(), view.page.width), ("Second", true, 816.0));
        assert!(view.footnotes.is_empty() && view.endnotes.is_empty() && view.charts.is_empty(), "참조하지 않은 각주 · 차트는 싣지 않는다");
    }

    #[test]
    fn docx_rejects_non_zip_and_missing_document() {
        assert!(matches!(read_docx(b"\xD0\xCF\x11\xE0 old .doc"), Err(OoxmlReadError::NotZip(_))));
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        zip.start_file("word/styles.xml", zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(TEST_STYLES.as_bytes()).unwrap();
        let bytes = zip.finish().unwrap().into_inner();
        assert_eq!(read_docx(&bytes), Err(OoxmlReadError::Broken("word/document.xml: missing".into())));
    }
}
