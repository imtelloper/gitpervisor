//! Word · PowerPoint 문단 글자 고치기의 순수 부분 — 설계 DOCS/office-viewer-design.md 「④ 수정 · 저장 — Word · PowerPoint 글자(2차)」.
//! 문단 모형(글자 원자 + 불투명), 옛 글자 → 새 글자를 닿은 `w:t` / `a:r` 의 바이트 범위 치환으로 바꾸기, 부품 허용 검사, 자체 검증.
//! 파일 IO · 백업 · 원자적 쓰기는 commands/office.rs.
//!
//! 원칙: 부품 XML 을 흘려 읽으며 위치만 적어 두고, 닿은 요소의 바이트만 갈아 끼운다 — 닿지 않은 바이트(모르는 요소 · 속성 ·
//! 공백 · 엔티티 표기)는 그대로다. zip 의 다른 항목은 압축된 바이트를 그대로 옮긴다.

use std::collections::{BTreeMap, HashMap};
use std::io::{Cursor, Read};

use quick_xml::escape::partial_escape;
use quick_xml::events::{BytesStart, Event};
use serde::Deserialize;

use super::docx::read_docx;
use super::ooxml_package::{attr, attrs, open_package, parse_rels, read_part, resolve_part, xml_reader, OoxmlPackage, OoxmlReadError};
use super::ooxml_zip_rewrite::rebuild_ooxml_zip;
use super::pptx::read_pptx;
use super::xlsx_write::qname_prefix;

/// `w:`(WordprocessingML) 와 `a:`(DrawingML — PowerPoint 슬라이드) 의 글자 모형 차이(설계의 표).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OoxmlTextDialect {
    Word,
    Drawing,
}

impl OoxmlTextDialect {
    /// `.docx` · `.docm` = Word, `.pptx` · `.pptm` = Drawing(대소문자 무관). 그 밖은 None.
    pub fn from_extension(ext: &str) -> Option<Self> {
        match ext.to_ascii_lowercase().as_str() {
            "docx" | "docm" => Some(Self::Word),
            "pptx" | "pptm" => Some(Self::Drawing),
            _ => None,
        }
    }
}

/// 부품 하나 안의 실패 — 부품 이름은 부르는 쪽이 붙인다.
#[derive(Debug, Clone, PartialEq)]
pub enum OoxmlTextError {
    /// XML 이 깨졌다.
    Xml(String),
    /// 그 위치에 문단이 없거나, `was` 가 XML 에서 다시 뽑은 글자와 다르다 — 편집을 시작한 판과 어긋났다.
    Stale { at: u64, detail: String },
    /// 모형으로 안전하게 고칠 수 없는 꼴(글자 요소 안의 요소, `a:t` 가 둘인 run 등).
    Unsupported { at: u64, detail: String },
    /// 치환 범위가 겹쳤다 — 생기면 안 되는 일이라 저장을 멈춘다.
    Overlap(String),
    /// 고칠 수 있는 Word 필드(FORMTEXT · HYPERLINK)의 결과가 하나도 남지 않는다.
    FieldResultEmptied { at: u64 },
    /// 계산되는 Word 필드(DATE · PAGE …)의 결과 글자를 지우거나 그 안에 넣으려 했다 — Word 가 열거나 갱신할 때 결과를 다시 만든다.
    /// `head` 는 그 문단 옛 글자의 앞부분(어느 문단인지 알리려고).
    FieldLocked { at: u64, head: String },
}

// ───────────────────────── 문단 훑기 ─────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AtomKind {
    Text,
    Tab,
    Break,
}

/// 글자 원자 하나 — 글자 요소(`w:t` · `a:t`) 또는 `\t` · `\n` 요소.
struct Atom {
    kind: AtomKind,
    /// Text 는 이스케이프를 푼 글자, Tab 은 "\t", Break 는 "\n".
    text: String,
    /// 요소 전체의 바이트 범위
    start: usize,
    end: usize,
    /// 글자 원자가 든 run(`para.runs` 번호). Drawing 의 `a:br` 은 문단 자식이라 None.
    run: Option<usize>,
    /// Drawing `a:br` 안의 `a:rPr`
    rpr: Option<(usize, usize)>,
    /// Word: 이 원자가 결과 글자인 가장 안쪽 필드(`para.fields` 번호)
    field: Option<usize>,
}

/// Word 필드 하나(문단 안에서만 따진다).
struct FieldScan {
    /// 지시문 — 복합 필드는 `w:instrText` 를 이은 것, `w:fldSimple` 은 `w:instr`
    instr: String,
    simple: bool,
    /// 결과 구간에 들어섰다(separate 뒤, fldSimple 은 처음부터)
    result: bool,
    parent: Option<usize>,
    /// begin 이 든 run 의 시작(fldSimple 은 요소 시작)
    start: usize,
    /// end 가 든 run — 그 run 이 닫힐 때 `end` 를 채운다
    end_run: Option<usize>,
    /// end 가 든 run 의 끝(fldSimple 은 요소 끝). None = 문단 안에서 닫히지 않음 → 따지지 않는다.
    end: Option<usize>,
}

impl FieldScan {
    /// FORMTEXT(양식 입력 칸) · HYPERLINK 의 결과만 고칠 수 있다 — 나머지는 Word 가 결과를 다시 계산한다.
    fn editable(&self) -> bool {
        self.instr.split_whitespace().next().is_some_and(|w| w.eq_ignore_ascii_case("FORMTEXT") || w.eq_ignore_ascii_case("HYPERLINK"))
    }
}

struct RunScan {
    start: usize,
    end: usize,
    rpr: Option<(usize, usize)>,
    /// 이 run 안의 글자 요소 수 — Drawing 은 하나일 때만 고친다.
    texts: usize,
}

struct ParaScan {
    at: u64,
    /// 시작 태그(빈 요소면 그 태그 전체)의 바이트 범위
    tag: (usize, usize),
    empty: bool,
    qname: Vec<u8>,
    /// 닫는 태그 `</w:p>` 의 시작
    close_start: usize,
    /// Word: 문단 바로 아래 `w:pPr` 의 끝
    ppr_end: Option<usize>,
    /// Word: `w:pPr/w:rPr`(문단 기호 서식)
    mark_rpr: Option<(usize, usize)>,
    /// 그 안에 변경 추적 요소가 있다 — 새 run 에 복사하면 추적 표시가 퍼진다.
    mark_rpr_tracked: bool,
    /// Drawing: 문단 바로 아래 `a:endParaRPr`
    end_para_rpr: Option<(usize, usize)>,
    atoms: Vec<Atom>,
    runs: Vec<RunScan>,
    unsupported: Option<String>,
    fields: Vec<FieldScan>,
    /// 열린 필드 번호 — 안쪽이 끝
    open_fields: Vec<usize>,
}

impl ParaScan {
    fn text(&self) -> String {
        self.atoms.iter().map(|a| a.text.as_str()).collect()
    }

    /// 원자를 잠근 필드 가운데 가장 바깥 것 — 둘러싼 필드 어느 하나라도 계산되는 필드면 잠긴다.
    fn atom_lock(&self, atom: &Atom) -> Option<usize> {
        let mut lock = None;
        let mut cur = atom.field;
        while let Some(f) = cur {
            if self.fields[f].end.is_some() && !self.fields[f].editable() {
                lock = Some(f);
            }
            cur = self.fields[f].parent;
        }
        lock
    }
}

/// 열린 요소가 문단 모형에서 맡은 몫. 문단 번호 · run 번호 · 원자 번호를 들고 있다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    Para(usize),
    /// Word 의 내려가는 그릇(`w:hyperlink` · `w:ins` …)
    Container(usize),
    /// Word `w:fldSimple` — 그릇이면서 안의 글자가 그 필드(번호)의 결과다.
    FieldSimple(usize, usize),
    /// Word `w:instrText` — 글자는 가장 안쪽 복합 필드의 지시문
    InstrText(usize),
    Run(usize, usize),
    RunRPr(usize, usize),
    Text(usize, usize),
    /// 자식이 있는 `\t` · `\n` 요소(`<a:br><a:rPr/></a:br>`)
    AtomElem(usize, usize),
    BrRPr(usize, usize),
    PPr(usize),
    MarkRPr(usize),
    MarkRPrInner(usize),
    EndParaRPr(usize),
    /// 문단 밖이거나 불투명 하위 트리 — 안쪽 문단(글상자)은 여기서도 따로 찾는다.
    Opaque,
}

const WORD_CONTAINERS: [&[u8]; 10] =
    [b"hyperlink", b"ins", b"moveTo", b"sdt", b"sdtContent", b"smartTag", b"customXml", b"fldSimple", b"bdo", b"dir"];
const WORD_TRACKED_MARKS: [&[u8]; 5] = [b"ins", b"del", b"moveFrom", b"moveTo", b"rPrChange"];

/// (BOM, 본문). quick-xml 의 슬라이스 리더는 UTF-8 BOM 을 잘라 낸 뒤부터 `buffer_position()` 을 센다 — `at` 과 치환 범위는
/// 모두 본문 기준이고, 다시 쓸 때 BOM 을 앞에 그대로 붙인다.
fn split_utf8_bom(xml: &[u8]) -> (&[u8], &[u8]) {
    xml.split_at(if xml.starts_with(b"\xEF\xBB\xBF") { 3 } else { 0 })
}

/// 부품 전체를 건너뛰는 하위 트리 없이 걸어 모든 문단(안쪽 글상자 문단 포함)을 문서 순서(시작 태그 순)로 모은다.
/// 끝까지 well-formed 인지도 여기서 본다 — 자체 검증이 이 함수를 쓴다.
fn scan_paragraphs(xml: &[u8], dialect: OoxmlTextDialect) -> Result<Vec<ParaScan>, String> {
    let mut reader = xml_reader(xml);
    let mut paras: Vec<ParaScan> = Vec::new();
    let mut stack: Vec<(Role, usize)> = Vec::new();
    let mut seen_root = false;
    loop {
        let before = reader.buffer_position() as usize;
        let event = reader.read_event().map_err(|e| format!("byte {before}: {e}"))?;
        let after = reader.buffer_position() as usize;
        let (e, empty) = match event {
            Event::Start(e) => (e, false),
            Event::Empty(e) => (e, true),
            Event::End(_) => {
                let (role, start) = stack.pop().ok_or_else(|| format!("byte {before}: unbalanced end tag"))?;
                close_role(&mut paras, role, start, before, after);
                continue;
            }
            Event::Text(t) => {
                match stack.last() {
                    Some(&(Role::Text(p, a), _)) => {
                        let s = t.unescape().map_err(|e| format!("byte {before}: {e}"))?;
                        paras[p].atoms[a].text.push_str(&s);
                    }
                    Some(&(Role::InstrText(p), _)) => {
                        let s = t.unescape().map_err(|e| format!("byte {before}: {e}"))?;
                        let para = &mut paras[p];
                        if let Some(&f) = para.open_fields.iter().rev().find(|&&f| !para.fields[f].simple) {
                            if !para.fields[f].result {
                                para.fields[f].instr.push_str(&s);
                            }
                        }
                    }
                    _ => {}
                }
                continue;
            }
            Event::CData(t) => {
                if let Some(&(Role::Text(p, a), _)) = stack.last() {
                    let s = String::from_utf8(t.into_inner().into_owned()).map_err(|e| format!("byte {before}: {e}"))?;
                    paras[p].atoms[a].text.push_str(&s);
                }
                continue;
            }
            Event::Eof => {
                if !seen_root || !stack.is_empty() {
                    return Err("unexpected end of XML".into());
                }
                return Ok(paras);
            }
            _ => continue,
        };
        if stack.is_empty() {
            if seen_root {
                return Err(format!("byte {before}: second root element"));
            }
            seen_root = true;
        }
        // 치환 범위를 이벤트 경계로 잡는다 — 태그가 `<` 에서 시작하지 않으면 위치 계산을 믿을 수 없다.
        if xml.get(before) != Some(&b'<') {
            return Err(format!("byte {before}: tag does not start at the reader position"));
        }
        let parent = stack.last().map_or(Role::Opaque, |f| f.0);
        let role = open_role(&mut paras, dialect, parent, &e, before, after, empty)?;
        if empty {
            close_role(&mut paras, role, before, after, after);
        } else {
            stack.push((role, before));
        }
    }
}

fn push_atom(paras: &mut [ParaScan], p: usize, kind: AtomKind, run: Option<usize>, start: usize, end: usize) -> usize {
    let text = match kind {
        AtomKind::Text => String::new(),
        AtomKind::Tab => "\t".into(),
        AtomKind::Break => "\n".into(),
    };
    let field = paras[p].open_fields.last().copied().filter(|&f| paras[p].fields[f].result);
    paras[p].atoms.push(Atom { kind, text, start, end, run, rpr: None, field });
    paras[p].atoms.len() - 1
}

/// 복합 필드(`w:fldChar`) 상태 — begin 은 새 필드, separate 는 가장 안쪽 복합 필드의 결과 시작, end 는 닫힘.
/// begin 없이 온 separate · end 는 앞 문단에서 시작한 필드라 따지지 않는다.
fn track_field_char(para: &mut ParaScan, run: usize, kind: Option<&str>) {
    let innermost = para.open_fields.iter().rposition(|&f| !para.fields[f].simple);
    match (kind, innermost) {
        (Some("begin"), _) => {
            let parent = para.open_fields.last().copied();
            para.fields.push(FieldScan { instr: String::new(), simple: false, result: false, parent, start: para.runs[run].start, end_run: None, end: None });
            para.open_fields.push(para.fields.len() - 1);
        }
        (Some("separate"), Some(i)) => {
            let f = para.open_fields[i];
            para.fields[f].result = true;
        }
        (Some("end"), Some(i)) => {
            let f = para.open_fields.remove(i);
            para.fields[f].end_run = Some(run);
        }
        _ => {}
    }
}

fn open_role(
    paras: &mut Vec<ParaScan>,
    dialect: OoxmlTextDialect,
    parent: Role,
    e: &BytesStart,
    before: usize,
    after: usize,
    empty: bool,
) -> Result<Role, String> {
    use OoxmlTextDialect::{Drawing, Word};
    let name = e.local_name();
    let name = name.as_ref();
    if let Role::Text(p, _) = parent {
        paras[p].unsupported.get_or_insert_with(|| format!("element inside a text element at byte {before}"));
        return Ok(Role::Opaque);
    }
    if name == b"p" {
        paras.push(ParaScan {
            at: after as u64,
            tag: (before, after),
            empty,
            qname: e.name().as_ref().to_vec(),
            close_start: after,
            ppr_end: None,
            mark_rpr: None,
            mark_rpr_tracked: false,
            end_para_rpr: None,
            atoms: Vec::new(),
            runs: Vec::new(),
            unsupported: None,
            fields: Vec::new(),
            open_fields: Vec::new(),
        });
        return Ok(Role::Para(paras.len() - 1));
    }
    let role = match parent {
        Role::Para(p) | Role::Container(p) | Role::FieldSimple(p, _) => {
            let direct = matches!(parent, Role::Para(_));
            match (dialect, name) {
                (_, b"r") => {
                    paras[p].runs.push(RunScan { start: before, end: after, rpr: None, texts: 0 });
                    Role::Run(p, paras[p].runs.len() - 1)
                }
                (Word, b"pPr") if direct => Role::PPr(p),
                (Word, b"fldSimple") => {
                    let instr = attr(&attrs(e)?, "instr").unwrap_or_default().to_owned();
                    let parent = paras[p].open_fields.last().copied();
                    paras[p].fields.push(FieldScan { instr, simple: true, result: true, parent, start: before, end_run: None, end: None });
                    let id = paras[p].fields.len() - 1;
                    paras[p].open_fields.push(id);
                    Role::FieldSimple(p, id)
                }
                (Word, n) if WORD_CONTAINERS.contains(&n) => Role::Container(p),
                (Drawing, b"br") if direct => Role::AtomElem(p, push_atom(paras, p, AtomKind::Break, None, before, after)),
                (Drawing, b"endParaRPr") if direct => Role::EndParaRPr(p),
                _ => Role::Opaque,
            }
        }
        Role::Run(p, r) => match (dialect, name) {
            (_, b"t") => {
                paras[p].runs[r].texts += 1;
                Role::Text(p, push_atom(paras, p, AtomKind::Text, Some(r), before, after))
            }
            (_, b"rPr") => Role::RunRPr(p, r),
            (Word, b"tab") => Role::AtomElem(p, push_atom(paras, p, AtomKind::Tab, Some(r), before, after)),
            (Word, b"cr") => Role::AtomElem(p, push_atom(paras, p, AtomKind::Break, Some(r), before, after)),
            (Word, b"fldChar") => {
                track_field_char(&mut paras[p], r, attr(&attrs(e)?, "fldCharType"));
                Role::Opaque
            }
            (Word, b"instrText") => Role::InstrText(p),
            (Word, b"br") => match attr(&attrs(e)?, "type") {
                // 쪽 · 단 나눔은 줄바꿈이 아니다 — 불투명으로 남긴다.
                None | Some("textWrapping") => Role::AtomElem(p, push_atom(paras, p, AtomKind::Break, Some(r), before, after)),
                Some(_) => Role::Opaque,
            },
            _ => Role::Opaque,
        },
        Role::AtomElem(p, a) if dialect == Drawing && name == b"rPr" => Role::BrRPr(p, a),
        Role::PPr(p) if name == b"rPr" => Role::MarkRPr(p),
        Role::MarkRPr(p) | Role::MarkRPrInner(p) => {
            if WORD_TRACKED_MARKS.contains(&name) {
                paras[p].mark_rpr_tracked = true;
            }
            Role::MarkRPrInner(p)
        }
        _ => Role::Opaque,
    };
    Ok(role)
}

/// `start` = 요소 시작, `close_start` = 닫는 태그 시작(빈 요소면 끝), `end` = 요소 끝.
fn close_role(paras: &mut [ParaScan], role: Role, start: usize, close_start: usize, end: usize) {
    match role {
        Role::Para(p) => paras[p].close_start = close_start,
        Role::PPr(p) => {
            paras[p].ppr_end.get_or_insert(end);
        }
        Role::MarkRPr(p) => {
            paras[p].mark_rpr.get_or_insert((start, end));
        }
        Role::Run(p, r) => {
            paras[p].runs[r].end = end;
            for f in paras[p].fields.iter_mut().filter(|f| f.end_run == Some(r)) {
                f.end = Some(end);
            }
        }
        Role::RunRPr(p, r) => {
            paras[p].runs[r].rpr.get_or_insert((start, end));
        }
        Role::Text(p, a) | Role::AtomElem(p, a) => paras[p].atoms[a].end = end,
        Role::BrRPr(p, a) => {
            paras[p].atoms[a].rpr.get_or_insert((start, end));
        }
        Role::EndParaRPr(p) => {
            paras[p].end_para_rpr.get_or_insert((start, end));
        }
        Role::FieldSimple(p, id) => {
            paras[p].open_fields.retain(|&f| f != id);
            paras[p].fields[id].end = Some(end);
        }
        Role::Container(_) | Role::MarkRPrInner(_) | Role::InstrText(_) | Role::Opaque => {}
    }
}

// ───────────────────────── 읽기 ─────────────────────────

/// 부품의 모든 문단 `(at, 모형 글자)` — 자체 검증이 앞뒤를 견준다.
pub fn ooxml_paragraph_texts(xml: &[u8], dialect: OoxmlTextDialect) -> Result<Vec<(u64, String)>, OoxmlTextError> {
    let paras = scan_paragraphs(split_utf8_bom(xml).1, dialect).map_err(OoxmlTextError::Xml)?;
    Ok(paras.iter().map(|p| (p.at, p.text())).collect())
}

/// `at` 에서 시작하는 문단의 모형 글자 — 편집을 시작할 때 화면이 받는 글자(= 저장의 `was`).
pub fn ooxml_paragraph_text(xml: &[u8], dialect: OoxmlTextDialect, at: u64) -> Result<String, OoxmlTextError> {
    let paras = scan_paragraphs(split_utf8_bom(xml).1, dialect).map_err(OoxmlTextError::Xml)?;
    paras.iter().find(|p| p.at == at).map(ParaScan::text).ok_or_else(|| no_paragraph(at))
}

fn no_paragraph(at: u64) -> OoxmlTextError {
    OoxmlTextError::Stale { at, detail: "no paragraph starts at this position".into() }
}

// ───────────────────────── 고치기 ─────────────────────────

type Replacement = (usize, usize, Vec<u8>);

#[derive(Debug, Clone, PartialEq)]
enum Piece {
    Text(String),
    Tab,
    Break,
}

fn push_piece_text(pieces: &mut Vec<Piece>, s: &str) {
    if s.is_empty() {
        return;
    }
    match pieces.last_mut() {
        Some(Piece::Text(last)) => last.push_str(s),
        _ => pieces.push(Piece::Text(s.to_string())),
    }
}

fn push_pieces(pieces: &mut Vec<Piece>, more: &[Piece]) {
    for piece in more {
        match piece {
            Piece::Text(s) => push_piece_text(pieces, s),
            other => pieces.push(other.clone()),
        }
    }
}

/// 넣을 글자를 가른다 — Word 는 `\t` · `\n` 둘 다 요소로, Drawing 은 `\n` 만(`\t` 는 `a:t` 안에 글자 그대로).
fn inserted_pieces(ins: &str, dialect: OoxmlTextDialect) -> Vec<Piece> {
    let mut out = Vec::new();
    let mut buf = [0u8; 4];
    for ch in ins.chars() {
        match (ch, dialect) {
            ('\n', _) => out.push(Piece::Break),
            ('\t', OoxmlTextDialect::Word) => out.push(Piece::Tab),
            _ => push_piece_text(&mut out, ch.encode_utf8(&mut buf)),
        }
    }
    out
}

fn cat(parts: &[&[u8]]) -> Vec<u8> {
    parts.concat()
}

/// Word run 안에 들어갈 요소들 — 새 `w:t` 는 늘 `xml:space="preserve"`(앞뒤 공백을 지킨다).
fn word_pieces_xml(prefix: &[u8], pieces: &[Piece]) -> Vec<u8> {
    let mut out = Vec::new();
    for piece in pieces {
        match piece {
            Piece::Text(s) if s.is_empty() => {}
            Piece::Text(s) => {
                out.extend(cat(&[b"<", prefix, b"t xml:space=\"preserve\">", partial_escape(s.as_str()).as_bytes(), b"</", prefix, b"t>"]))
            }
            Piece::Tab => out.extend(cat(&[b"<", prefix, b"tab/>"])),
            Piece::Break => out.extend(cat(&[b"<", prefix, b"br/>"])),
        }
    }
    out
}

/// Drawing 은 `\n` 에서 run 을 가른다 — 조각마다 한 run.
fn drawing_segments(pieces: &[Piece]) -> Vec<String> {
    let mut segments = vec![String::new()];
    for piece in pieces {
        match piece {
            Piece::Break => segments.push(String::new()),
            Piece::Text(s) => segments.last_mut().into_iter().for_each(|last| last.push_str(s)),
            Piece::Tab => segments.last_mut().into_iter().for_each(|last| last.push('\t')),
        }
    }
    segments
}

fn drawing_br_xml(prefix: &[u8], rpr: Option<&[u8]>) -> Vec<u8> {
    match rpr {
        Some(rpr) => cat(&[b"<", prefix, b"br>", rpr, b"</", prefix, b"br>"]),
        None => cat(&[b"<", prefix, b"br/>"]),
    }
}

/// 조각마다 `head <a:t>조각</a:t> tail`, 사이에 `br`. 빈 조각은 run 을 만들지 않는다.
fn drawing_runs_xml(prefix: &[u8], segments: &[String], head: &[u8], tail: &[u8], br: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for (i, seg) in segments.iter().enumerate() {
        if i > 0 {
            out.extend_from_slice(br);
        }
        if !seg.is_empty() {
            out.extend(cat(&[head, b"<", prefix, b"t>", partial_escape(seg.as_str()).as_bytes(), b"</", prefix, b"t>", tail]));
        }
    }
    out
}

fn drawing_new_runs_xml(prefix: &[u8], rpr: Option<&[u8]>, pieces: &[Piece]) -> Vec<u8> {
    let head = cat(&[b"<", prefix, b"r>", rpr.unwrap_or(b"")]);
    let tail = cat(&[b"</", prefix, b"r>"]);
    drawing_runs_xml(prefix, &drawing_segments(pieces), &head, &tail, &drawing_br_xml(prefix, rpr))
}

/// `<a:endParaRPr …>…</a:endParaRPr>` → `<a:rPr …>…</a:rPr>` — 이름만 바꾸고 속성 · 자식은 원문 그대로.
fn renamed_element(el: &[u8], new_local: &[u8]) -> Option<Vec<u8>> {
    let name_end = 1 + el.get(1..)?.iter().position(|b| b.is_ascii_whitespace() || *b == b'/' || *b == b'>')?;
    let qname = &el[1..name_end];
    let new_qname = cat(&[&qname_prefix(qname), new_local]);
    if el.ends_with(b"/>") {
        return Some(cat(&[b"<", &new_qname, &el[name_end..]]));
    }
    let close = cat(&[b"</", qname, b">"]);
    let inner = el.strip_suffix(close.as_slice())?;
    Some(cat(&[b"<", &new_qname, &inner[name_end..], b"</", &new_qname, b">"]))
}

/// 고칠 구간 하나 — 옛 글자 `[del.0, del.1)` 를 지우고 그 자리(= `del.0`)에 `ins` 를 넣는다.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Hunk {
    del: (usize, usize),
    ins: String,
}

/// 한 번의 비교에서 길이 곱(옛 × 새)이 이것을 넘으면 나누지 않는다 — 가장 긴 공통 부분 찾기가 O(옛 × 새)다.
const HUNK_SPLIT_CELLS_MAX: usize = 4_000_000;
/// 한 문단 편집의 누적 길이 곱 — 한 글자씩만 맞는 긴 글에서 재귀가 깊어져 비교가 쌓이는 것을 막는다.
const HUNK_SPLIT_CELLS_TOTAL_MAX: usize = 20_000_000;

fn common_prefix(a: &[char], b: &[char]) -> usize {
    a.iter().zip(b).take_while(|(x, y)| x == y).count()
}

fn common_suffix(a: &[char], b: &[char]) -> usize {
    a.iter().rev().zip(b.iter().rev()).take_while(|(x, y)| x == y).count()
}

/// 가장 긴 공통 부분 문자열 `(옛 시작, 새 시작, 길이)` — 길이가 같으면 옛 글자에서 가장 앞, 그것도 같으면 새 글자에서 가장 앞.
/// i(옛 끝) · j(새 끝) 오름차순으로 훑으며 더 길 때만 바꾸므로 처음 만난 것이 그 순서의 첫째다.
fn longest_common_run(old: &[char], new: &[char]) -> (usize, usize, usize) {
    let mut prev = vec![0usize; new.len() + 1];
    let mut cur = vec![0usize; new.len() + 1];
    let mut best = (0, 0, 0);
    for i in 1..=old.len() {
        for j in 1..=new.len() {
            cur[j] = if old[i - 1] == new[j - 1] { prev[j - 1] + 1 } else { 0 };
            if cur[j] > best.2 {
                best = (i - cur[j], j - cur[j], cur[j]);
            }
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    best
}

/// 옛 글자 → 새 글자의 구간들(왼쪽부터). 공통 접두 · 접미를 떼고, 가운데에 같은 부분이 한 글자라도 있으면 가장 긴 것을 남기고
/// 양옆을 다시 나눈다(difflib 방식). 쪽 번호 필드의 결과는 한 글자라 최소 길이를 두면 그 글자를 지키지 못한다.
fn diff_hunks(old: &[char], new: &[char]) -> Vec<Hunk> {
    let mut out = Vec::new();
    let mut budget = HUNK_SPLIT_CELLS_TOTAL_MAX;
    split_hunks(old, new, 0, &mut budget, &mut out);
    out
}

fn split_hunks(old: &[char], new: &[char], base: usize, budget: &mut usize, out: &mut Vec<Hunk>) {
    let p = common_prefix(old, new);
    let s = common_suffix(&old[p..], &new[p..]);
    let (o, n, base) = (&old[p..old.len() - s], &new[p..new.len() - s], base + p);
    if o.is_empty() && n.is_empty() {
        return;
    }
    let cells = o.len() * n.len();
    let anchor = if cells <= HUNK_SPLIT_CELLS_MAX && cells <= *budget {
        *budget -= cells;
        Some(longest_common_run(o, n)).filter(|a| a.2 > 0)
    } else {
        None
    };
    match anchor {
        Some((oi, ni, len)) => {
            split_hunks(&o[..oi], &n[..ni], base, budget, out);
            split_hunks(&o[oi + len..], &n[ni + len..], base + oi + len, budget, out);
        }
        None => out.push(Hunk { del: (base, base + o.len()), ins: n.iter().collect() }),
    }
}

/// 원자 하나에 닿은 구간들을 모은 것 — 한 원자(`w:t` · `a:r`)는 hunk 가 여럿 닿아도 한 번만 바꿔 쓴다.
/// 글자 원자는 글자마다 지움 표시와 "그 글자 앞에 넣을 것"(위치 0..=글자 수), `\t` · `\n` 원자는 위치 0 = 요소 앞, 1 = 요소 뒤.
struct AtomEdit {
    del: Vec<bool>,
    inserts: Vec<(usize, Vec<Piece>)>,
}

impl AtomEdit {
    fn inserted_at(&self, pos: usize) -> impl Iterator<Item = &Vec<Piece>> {
        self.inserts.iter().filter(move |(p, _)| *p == pos).map(|(_, pieces)| pieces)
    }
}

/// 문단 하나의 옛 글자 → `new_text`(설계 「고치기」 1~6, 구간마다 2~6).
fn paragraph_replacements(xml: &[u8], para: &ParaScan, dialect: OoxmlTextDialect, new_text: &str) -> Result<Vec<Replacement>, OoxmlTextError> {
    let unsupported = |detail: String| OoxmlTextError::Unsupported { at: para.at, detail };
    let old: Vec<char> = para.text().chars().collect();
    let new: Vec<char> = new_text.chars().collect();
    let hunks = diff_hunks(&old, &new);
    if hunks.is_empty() {
        return Ok(Vec::new());
    }
    if let Some(detail) = &para.unsupported {
        return Err(unsupported(detail.clone()));
    }
    let prefix = qname_prefix(&para.qname);
    if para.atoms.is_empty() {
        // 옛 글자가 비었으니 구간은 순수 삽입 하나뿐이다.
        let ins: String = hunks.iter().map(|h| h.ins.as_str()).collect();
        return empty_paragraph_insert(xml, para, dialect, &prefix, &ins).map(|r| vec![r]);
    }
    if dialect == OoxmlTextDialect::Drawing {
        if let Some(run) = para.runs.iter().find(|r| r.texts > 1) {
            return Err(unsupported(format!("run at byte {} has more than one text element", run.start)));
        }
    }
    let mut ranges = Vec::with_capacity(para.atoms.len());
    let mut off = 0;
    for atom in &para.atoms {
        let n = atom.text.chars().count();
        ranges.push((off, off + n));
        off += n;
    }
    let mut edits: Vec<Option<AtomEdit>> = para.atoms.iter().map(|_| None).collect();
    let atom_len = |i: usize| if para.atoms[i].kind == AtomKind::Text { ranges[i].1 - ranges[i].0 } else { 1 };
    let locked = || OoxmlTextError::FieldLocked { at: para.at, head: old.iter().take(20).collect() };
    // 계산되는 필드의 결과 바깥에 새로 만드는 run 들(설계 「고치기」 7)
    let mut field_runs: Vec<Replacement> = Vec::new();
    for hunk in &hunks {
        let (ds, de) = hunk.del;
        for (i, &(a0, a1)) in ranges.iter().enumerate() {
            let (from, to) = (ds.max(a0), de.min(a1));
            if from < to {
                if para.atom_lock(&para.atoms[i]).is_some() {
                    return Err(locked());
                }
                let e = edits[i].get_or_insert_with(|| AtomEdit { del: vec![false; atom_len(i)], inserts: Vec::new() });
                e.del[from - a0..to - a0].iter_mut().for_each(|d| *d = true);
            }
        }
        if hunk.ins.is_empty() {
            continue;
        }
        // 지울 첫 글자가 글자 원자에 있으면 그 자리(선택하고 치기 — 하이퍼링크 글자를 통째로 바꿔도 링크 안에 남는다).
        // 아니면 P−1 번째 글자가 든 원자에 붙는다(앞 글자의 서식을 잇는다). P = 0 이면 첫 원자 앞.
        // 앞 구간과의 사이는 늘 남는 글자(앵커 · 공통 접두)라 P−1 번째 글자는 지워지지 않는다.
        let first_deleted_text = if ds < de {
            ranges.iter().position(|&(a, b)| a <= ds && ds < b).filter(|&i| para.atoms[i].kind == AtomKind::Text)
        } else {
            None
        };
        let (i, pos) = if let Some(i) = first_deleted_text {
            (i, ds - ranges[i].0)
        } else if ds == 0 {
            (0, 0)
        } else {
            let i = ranges.iter().position(|&(a, b)| a < ds && ds <= b).ok_or_else(|| unsupported("insertion point not found".into()))?;
            (i, ds - ranges[i].0)
        };
        let pieces = inserted_pieces(&hunk.ins, dialect);
        if let Some(f) = para.atom_lock(&para.atoms[i]) {
            // 고른 자리가 잠긴 원자면 그 필드 밖에 새 run — P = 0 이면 begin 이 든 run 앞, 아니면 end 가 든 run 뒤.
            // (지울 첫 글자가 잠긴 원자인 경우는 위에서 이미 거절됐다.)
            let field = &para.fields[f];
            let at = if ds == 0 {
                field.start
            } else {
                let next = para.atoms.get(i + 1);
                if pos < atom_len(i) || next.is_some_and(|n| para.atom_lock(n) == Some(f)) {
                    return Err(locked());
                }
                let end = field.end.ok_or_else(|| unsupported("locked field without an end".into()))?;
                if next.is_some_and(|n| n.start < end) {
                    return Err(unsupported(format!("text inside the end run of the field ending at byte {end}")));
                }
                end
            };
            let rpr = para.atoms[i].run.and_then(|r| para.runs[r].rpr).map_or(&b""[..], |(s, e)| &xml[s..e]);
            field_runs.push((at, at, cat(&[b"<", &prefix, b"r>", rpr, &word_pieces_xml(&prefix, &pieces), b"</", &prefix, b"r>"])));
            continue;
        }
        let e = edits[i].get_or_insert_with(|| AtomEdit { del: vec![false; atom_len(i)], inserts: Vec::new() });
        e.inserts.push((pos, pieces));
    }
    check_field_results(para, &edits)?;
    let mut out = field_runs;
    for (i, atom) in para.atoms.iter().enumerate() {
        let Some(edit) = &edits[i] else { continue };
        match atom.kind {
            AtomKind::Text => {
                let chars: Vec<char> = atom.text.chars().collect();
                let mut pieces = Vec::new();
                let mut buf = [0u8; 4];
                for pos in 0..=chars.len() {
                    for more in edit.inserted_at(pos) {
                        push_pieces(&mut pieces, more);
                    }
                    if pos < chars.len() && !edit.del[pos] {
                        push_piece_text(&mut pieces, chars[pos].encode_utf8(&mut buf));
                    }
                }
                match dialect {
                    OoxmlTextDialect::Word => out.push((atom.start, atom.end, word_pieces_xml(&prefix, &pieces))),
                    OoxmlTextDialect::Drawing => {
                        let run = atom.run.and_then(|r| para.runs.get(r)).ok_or_else(|| unsupported("text element outside a run".into()))?;
                        let br = drawing_br_xml(&prefix, run.rpr.map(|(s, e)| &xml[s..e]));
                        let segments = drawing_segments(&pieces);
                        out.push((run.start, run.end, drawing_runs_xml(&prefix, &segments, &xml[run.start..atom.start], &xml[atom.end..run.end], &br)));
                    }
                }
            }
            AtomKind::Tab | AtomKind::Break => {
                let new_content = |pieces: &[Piece]| match dialect {
                    OoxmlTextDialect::Word => word_pieces_xml(&prefix, pieces),
                    OoxmlTextDialect::Drawing => drawing_new_runs_xml(&prefix, atom.rpr.map(|(s, e)| &xml[s..e]), pieces),
                };
                let mut bytes = Vec::new();
                for pieces in edit.inserted_at(0) {
                    bytes.extend(new_content(pieces));
                }
                if !edit.del[0] {
                    bytes.extend_from_slice(&xml[atom.start..atom.end]);
                }
                for pieces in edit.inserted_at(1) {
                    bytes.extend(new_content(pieces));
                }
                out.push((atom.start, atom.end, bytes));
            }
        }
    }
    Ok(out)
}

fn pieces_len(pieces: &[Piece]) -> usize {
    pieces.iter().map(|p| if let Piece::Text(t) = p { t.chars().count() } else { 1 }).sum()
}

/// 설계 「고치기」 7: 결과 글자가 있던(문단 안에서 닫힌) 고칠 수 있는 필드의 결과가 하나도 남지 않으면 거절한다.
fn check_field_results(para: &ParaScan, edits: &[Option<AtomEdit>]) -> Result<(), OoxmlTextError> {
    let mut before = vec![0usize; para.fields.len()];
    let mut after = vec![0usize; para.fields.len()];
    for (atom, edit) in para.atoms.iter().zip(edits) {
        let Some(f) = atom.field else { continue };
        let len = atom.text.chars().count();
        before[f] += len;
        after[f] += match edit {
            Some(e) => e.del.iter().filter(|d| !**d).count() + e.inserts.iter().map(|(_, pieces)| pieces_len(pieces)).sum::<usize>(),
            None => len,
        };
    }
    let emptied = (0..before.len()).any(|f| para.fields[f].end.is_some() && para.fields[f].editable() && before[f] > 0 && after[f] == 0);
    if emptied {
        return Err(OoxmlTextError::FieldResultEmptied { at: para.at });
    }
    Ok(())
}

/// 원자가 하나도 없는 문단에 새 run 을 만든다(설계 「고치기」 4).
fn empty_paragraph_insert(xml: &[u8], para: &ParaScan, dialect: OoxmlTextDialect, prefix: &[u8], ins: &str) -> Result<Replacement, OoxmlTextError> {
    let unsupported = |detail: &str| OoxmlTextError::Unsupported { at: para.at, detail: detail.into() };
    let pieces = inserted_pieces(ins, dialect);
    let body = match dialect {
        OoxmlTextDialect::Word => {
            let rpr = para.mark_rpr.filter(|_| !para.mark_rpr_tracked).map_or(&b""[..], |(s, e)| &xml[s..e]);
            cat(&[b"<", prefix, b"r>", rpr, &word_pieces_xml(prefix, &pieces), b"</", prefix, b"r>"])
        }
        OoxmlTextDialect::Drawing => {
            let rpr = match para.end_para_rpr {
                Some((s, e)) => Some(renamed_element(&xml[s..e], b"rPr").ok_or_else(|| unsupported("unreadable a:endParaRPr"))?),
                None => None,
            };
            drawing_new_runs_xml(prefix, rpr.as_deref(), &pieces)
        }
    };
    if para.empty {
        let open = xml[para.tag.0..para.tag.1].strip_suffix(b"/>").ok_or_else(|| unsupported("empty paragraph tag without '/>'"))?;
        return Ok((para.tag.0, para.tag.1, cat(&[open, b">", &body, b"</", &para.qname, b">"])));
    }
    let at = match dialect {
        OoxmlTextDialect::Word => para.ppr_end.unwrap_or(para.tag.1),
        OoxmlTextDialect::Drawing => para.end_para_rpr.map_or(para.close_start, |r| r.0),
    };
    Ok((at, at, body))
}

fn splice_replacements(xml: &[u8], mut reps: Vec<Replacement>) -> Result<Vec<u8>, String> {
    reps.sort_by_key(|r| (r.0, r.1));
    let mut out = Vec::with_capacity(xml.len() + reps.iter().map(|r| r.2.len()).sum::<usize>());
    let mut at = 0;
    for (start, end, bytes) in reps {
        if start < at || end < start || end > xml.len() {
            return Err(format!("byte ranges overlap at {start}..{end}"));
        }
        out.extend_from_slice(&xml[at..start]);
        out.extend_from_slice(&bytes);
        at = end;
    }
    out.extend_from_slice(&xml[at..]);
    Ok(out)
}

/// 부품 XML + 편집들 `(at, was, text)` → 새 부품 XML. 같은 `at` 이 두 번 오면 뒤의 것. `text` 는 이미 검사 · 정규화된 글자.
pub fn apply_ooxml_paragraph_edits(xml: &[u8], dialect: OoxmlTextDialect, edits: &[(u64, &str, &str)]) -> Result<Vec<u8>, OoxmlTextError> {
    let (bom, xml) = split_utf8_bom(xml);
    let paras = scan_paragraphs(xml, dialect).map_err(OoxmlTextError::Xml)?;
    let by_at: HashMap<u64, &ParaScan> = paras.iter().map(|p| (p.at, p)).collect();
    let mut latest: BTreeMap<u64, (&str, &str)> = BTreeMap::new();
    for &(at, was, text) in edits {
        latest.insert(at, (was, text));
    }
    let mut reps = Vec::new();
    for (at, (was, text)) in latest {
        let para = by_at.get(&at).ok_or_else(|| no_paragraph(at))?;
        let now = para.text();
        if now != was {
            let detail = format!("paragraph text differs from the text the edit started from ({} vs {} chars)", now.chars().count(), was.chars().count());
            return Err(OoxmlTextError::Stale { at, detail });
        }
        reps.extend(paragraph_replacements(xml, para, dialect, text)?);
    }
    let body = splice_replacements(xml, reps).map_err(OoxmlTextError::Overlap)?;
    Ok([bom, body.as_slice()].concat())
}

// ───────────────────────── 입력 ─────────────────────────

pub const OFFICE_TEXT_EDITS_MAX: usize = 10_000;
/// 문단 글자 상한(UTF-16 단위 — 화면의 글자 수와 같은 단위).
pub const OFFICE_PARAGRAPH_TEXT_MAX: usize = 100_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OfficeTextInputError {
    ControlChar,
    TooLong,
}

/// `\r\n` · `\r` → `\n`, XML 에 못 쓰는 제어 문자(탭 · 줄바꿈 제외) · U+FFFE · U+FFFF 와 상한 초과는 거절.
pub fn normalize_office_text_input(text: &str) -> Result<String, OfficeTextInputError> {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    if text.chars().any(|c| matches!(c, '\u{0}'..='\u{8}' | '\u{B}' | '\u{C}' | '\u{E}'..='\u{1F}' | '\u{FFFE}' | '\u{FFFF}')) {
        return Err(OfficeTextInputError::ControlChar);
    }
    if text.encode_utf16().count() > OFFICE_PARAGRAPH_TEXT_MAX {
        return Err(OfficeTextInputError::TooLong);
    }
    Ok(text)
}

// ───────────────────────── 문서(zip) ─────────────────────────

/// 화면이 보내는 편집 하나 — `was` 는 편집을 시작할 때 `office_paragraph_text` 로 받은 글자.
#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct OfficeTextEdit {
    pub part: String,
    pub at: u64,
    pub was: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum OfficeTextEditError {
    /// 원본을 읽지 못했다(zip 아님 · 암호 · 구형 형식 · rels 가 깨짐).
    Read(OoxmlReadError),
    NoEdits,
    TooManyEdits(usize),
    Input { part: String, at: u64, error: OfficeTextInputError },
    /// 고칠 수 없는 부품 — 허용 목록 밖 · `..` · 없는 부품.
    PartRejected(String),
    /// 부품이 읽기 상한(256MB)에서 끊긴다.
    PartCut(String),
    Text { part: String, error: OoxmlTextError },
    Zip(String),
}

/// 고친 부품 하나와 고친 문단들의 기대 글자(옛 `at` → 새 글자).
#[derive(Debug, Clone)]
pub struct OfficeTextPartOutcome {
    pub part: String,
    pub texts: BTreeMap<u64, String>,
}

#[derive(Debug, Clone)]
pub struct OfficeTextEditOutcome {
    pub bytes: Vec<u8>,
    pub parts: Vec<OfficeTextPartOutcome>,
}

const WORD_BODY: &str = "word/document.xml";
const WORD_BODY_RELS: &str = "word/_rels/document.xml.rels";

/// `word/header*.xml` · `word/footer*.xml` · `word/footnotes.xml` · `word/endnotes.xml` → 본문 rels 의 Type 끝.
fn word_aux_kind(part: &str) -> Option<&'static str> {
    let stem = part.strip_prefix("word/")?.strip_suffix(".xml")?;
    if stem.contains('/') {
        return None;
    }
    match stem {
        "footnotes" => Some("/footnotes"),
        "endnotes" => Some("/endnotes"),
        _ if stem.starts_with("header") => Some("/header"),
        _ if stem.starts_with("footer") => Some("/footer"),
        _ => None,
    }
}

/// 보안 경계: `part` 는 화면이 준 값이다(설계 「IPC」 허용 부품). Word 는 본문과 본문 rels 가 가리키는 머리글 · 바닥글 · 각주 · 미주,
/// PowerPoint 는 `ppt/slides/slide*.xml` 만. 이름 꼴과 실제 항목이 둘 다 맞아야 한다.
fn check_office_text_part(zip: &mut OoxmlPackage, dialect: OoxmlTextDialect, part: &str) -> Result<(), OfficeTextEditError> {
    let rejected = || OfficeTextEditError::PartRejected(part.to_string());
    if part.is_empty() || part.contains("..") || part.contains('\\') || part.starts_with('/') {
        return Err(rejected());
    }
    let allowed = match dialect {
        OoxmlTextDialect::Drawing => part.strip_prefix("ppt/slides/slide").and_then(|r| r.strip_suffix(".xml")).is_some_and(|mid| !mid.contains('/')),
        OoxmlTextDialect::Word if part == WORD_BODY => true,
        OoxmlTextDialect::Word => match word_aux_kind(part) {
            Some(kind) => {
                let rels = match read_part(zip, WORD_BODY_RELS).map_err(OfficeTextEditError::Read)? {
                    Some((xml, false)) => parse_rels(&xml)
                        .map_err(|e| OfficeTextEditError::Read(OoxmlReadError::Broken(format!("{WORD_BODY_RELS}: {e}"))))?,
                    Some((_, true)) => return Err(OfficeTextEditError::PartCut(WORD_BODY_RELS.into())),
                    None => Vec::new(),
                };
                rels.iter().any(|r| !r.external && r.rel_type.ends_with(kind) && resolve_part("word/", &r.target) == part)
            }
            None => false,
        },
    };
    if !allowed || zip.index_for_name(part).is_none() {
        return Err(rejected());
    }
    Ok(())
}

fn read_office_text_part(zip: &mut OoxmlPackage, part: &str) -> Result<Vec<u8>, OfficeTextEditError> {
    match read_part(zip, part).map_err(OfficeTextEditError::Read)? {
        Some((xml, false)) => Ok(xml),
        Some((_, true)) => Err(OfficeTextEditError::PartCut(part.to_string())),
        None => Err(OfficeTextEditError::PartRejected(part.to_string())),
    }
}

/// 읽기 `office_paragraph_text` — 쓰기와 같은 허용 검사 · 같은 모형.
pub fn read_office_paragraph_text(original: &[u8], dialect: OoxmlTextDialect, part: &str, at: u64) -> Result<String, OfficeTextEditError> {
    let mut zip = open_package(original).map_err(OfficeTextEditError::Read)?;
    check_office_text_part(&mut zip, dialect, part)?;
    let xml = read_office_text_part(&mut zip, part)?;
    ooxml_paragraph_text(&xml, dialect, at).map_err(|error| OfficeTextEditError::Text { part: part.to_string(), error })
}

/// 원본 zip 바이트 + 편집들 → 새 zip 바이트. 고친 문단이 든 부품만 바꾸고 나머지 항목은 압축 바이트 그대로 · 순서 그대로.
pub fn apply_office_text_edits(original: &[u8], dialect: OoxmlTextDialect, edits: &[OfficeTextEdit]) -> Result<OfficeTextEditOutcome, OfficeTextEditError> {
    if edits.is_empty() {
        return Err(OfficeTextEditError::NoEdits);
    }
    if edits.len() > OFFICE_TEXT_EDITS_MAX {
        return Err(OfficeTextEditError::TooManyEdits(edits.len()));
    }
    let mut by_part: BTreeMap<String, BTreeMap<u64, (String, String)>> = BTreeMap::new();
    for e in edits {
        let text = normalize_office_text_input(&e.text).map_err(|error| OfficeTextEditError::Input { part: e.part.clone(), at: e.at, error })?;
        by_part.entry(e.part.clone()).or_default().insert(e.at, (e.was.clone(), text));
    }
    for paras in by_part.values_mut() {
        paras.retain(|_, (was, text)| was != text);
    }
    by_part.retain(|_, paras| !paras.is_empty());
    if by_part.is_empty() {
        return Err(OfficeTextEditError::NoEdits);
    }
    let mut zip = open_package(original).map_err(OfficeTextEditError::Read)?;
    let mut replaced = HashMap::new();
    let mut parts = Vec::new();
    for (part, paras) in by_part {
        check_office_text_part(&mut zip, dialect, &part)?;
        let xml = read_office_text_part(&mut zip, &part)?;
        let list: Vec<(u64, &str, &str)> = paras.iter().map(|(at, (was, text))| (*at, was.as_str(), text.as_str())).collect();
        let new_xml = apply_ooxml_paragraph_edits(&xml, dialect, &list).map_err(|error| OfficeTextEditError::Text { part: part.clone(), error })?;
        replaced.insert(part.clone(), new_xml);
        parts.push(OfficeTextPartOutcome { part, texts: paras.into_iter().map(|(at, (_, text))| (at, text)).collect() });
    }
    drop(zip);
    let bytes = rebuild_ooxml_zip(original, &replaced, &[]).map_err(OfficeTextEditError::Zip)?;
    Ok(OfficeTextEditOutcome { bytes, parts })
}

// ───────────────────────── 자체 검증 ─────────────────────────

fn zip_entry_names(zip: &OoxmlPackage) -> Result<Vec<String>, String> {
    (0..zip.len()).map(|i| zip.name_for_index(i).map(String::from).ok_or_else(|| format!("zip entry {i} has no name"))).collect()
}

fn read_full(r: &mut impl Read, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        match r.read(&mut buf[n..])? {
            0 => break,
            k => n += k,
        }
    }
    Ok(n)
}

fn same_stream(a: &mut impl Read, b: &mut impl Read) -> std::io::Result<bool> {
    let (mut x, mut y) = (vec![0u8; 64 * 1024], vec![0u8; 64 * 1024]);
    loop {
        let (n, m) = (read_full(a, &mut x)?, read_full(b, &mut y)?);
        if n != m || x[..n] != y[..m] {
            return Ok(false);
        }
        if n == 0 {
            return Ok(true);
        }
    }
}

fn whole_part(zip: &mut OoxmlPackage, part: &str, which: &str) -> Result<Vec<u8>, String> {
    match read_part(zip, part) {
        Ok(Some((xml, false))) => Ok(xml),
        Ok(Some((_, true))) => Err(format!("{which} {part}: exceeds 256MB")),
        Ok(None) => Err(format!("{which} {part}: missing")),
        Err(e) => Err(format!("{which} {part}: {e:?}")),
    }
}

/// 저장 전 확인(설계 「자체 검증」): ① zip 항목 이름 · 순서가 같고 고치지 않은 항목은 압축 바이트까지 같다 ② 고친 부품이
/// 끝까지 well-formed 이고 문단 수가 같으며, 고친 문단(순서 번호로 짚는다)은 요청 글자, 그 밖의 모든 문단은 옛 글자 그대로
/// ③ 기존 리더(`read_docx` · `read_pptx`)가 새 파일을 읽는다.
pub fn verify_office_text_outcome(original: &[u8], new_bytes: &[u8], dialect: OoxmlTextDialect, outcome: &OfficeTextEditOutcome) -> Result<(), String> {
    let mut old_zip = open_package(original).map_err(|e| format!("original zip: {e:?}"))?;
    let mut new_zip = open_package(new_bytes).map_err(|e| format!("new zip: {e:?}"))?;
    let want = zip_entry_names(&old_zip)?;
    let got = zip_entry_names(&new_zip)?;
    if got != want {
        return Err(format!("zip entries differ: expected {want:?}, got {got:?}"));
    }
    let changed: HashMap<&str, &BTreeMap<u64, String>> = outcome.parts.iter().map(|p| (p.part.as_str(), &p.texts)).collect();
    for (i, name) in want.iter().enumerate() {
        if changed.contains_key(name.as_str()) {
            continue;
        }
        let mut a = old_zip.by_index_raw(i).map_err(|e| format!("original {name}: {e}"))?;
        let mut b = new_zip.by_index_raw(i).map_err(|e| format!("new {name}: {e}"))?;
        let same_header = a.compression() == b.compression() && a.crc32() == b.crc32() && a.size() == b.size();
        if !same_header || !same_stream(&mut a, &mut b).map_err(|e| format!("{name}: {e}"))? {
            return Err(format!("{name}: an entry that was not edited changed"));
        }
    }
    for p in &outcome.parts {
        let old_xml = whole_part(&mut old_zip, &p.part, "original")?;
        let new_xml = whole_part(&mut new_zip, &p.part, "new")?;
        let old = ooxml_paragraph_texts(&old_xml, dialect).map_err(|e| format!("original {}: {e:?}", p.part))?;
        let new = ooxml_paragraph_texts(&new_xml, dialect).map_err(|e| format!("new {}: {e:?}", p.part))?;
        if old.len() != new.len() {
            return Err(format!("{}: paragraph count changed {} -> {}", p.part, old.len(), new.len()));
        }
        let mut matched = 0;
        for (i, ((at, before), (_, after))) in old.iter().zip(&new).enumerate() {
            let want = match p.texts.get(at) {
                Some(text) => {
                    matched += 1;
                    text
                }
                None => before,
            };
            if after != want {
                return Err(format!(
                    "{}: paragraph #{i} (at {at}) reads back {} chars, expected {}",
                    p.part,
                    after.chars().count(),
                    want.chars().count()
                ));
            }
        }
        if matched != p.texts.len() {
            return Err(format!("{}: {} edited paragraphs, {} found in the original", p.part, p.texts.len(), matched));
        }
    }
    let read = match dialect {
        OoxmlTextDialect::Word => read_docx(new_bytes).map(drop),
        OoxmlTextDialect::Drawing => read_pptx(Cursor::new(new_bytes)).map(drop),
    };
    read.map_err(|e| format!("reader: {e:?}"))
}

/// 글자 저장 시험용 문서 — commands/office.rs 의 저장 흐름 시험도 같이 쓴다.
#[cfg(test)]
pub(crate) mod ooxml_text_edit_fixtures {
    use crate::office::xlsx_write::xlsx_write_fixtures::zip_entries;

    pub const W_NS: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships""#;
    const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

    pub fn word_document(body: &str) -> String {
        format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document {W_NS}><w:body>{body}<w:sectPr><w:headerReference w:type="default" r:id="rId2"/></w:sectPr></w:body></w:document>"#)
    }

    pub const HEADER_XML: &str = r#"<w:hdr xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:p><w:r><w:t>Header</w:t></w:r></w:p></w:hdr>"#;

    /// 본문 + 머리글 + 스타일 + 그림(저장 방식). 항목 순서가 시험에 쓰인다.
    pub fn build_docx(body: &str) -> Vec<u8> {
        let rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="{REL}/styles" Target="styles.xml"/><Relationship Id="rId2" Type="{REL}/header" Target="header1.xml"/><Relationship Id="rId3" Type="{REL}/image" Target="media/image1.png"/></Relationships>"#
        );
        let document = word_document(body);
        zip_entries(&[
            ("[Content_Types].xml", br#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/></Types>"#, false),
            ("word/document.xml", document.as_bytes(), false),
            ("word/_rels/document.xml.rels", rels.as_bytes(), false),
            ("word/styles.xml", br#"<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"/>"#, false),
            ("word/header1.xml", HEADER_XML.as_bytes(), false),
            ("word/media/image1.png", b"\x89PNG\r\n\x1a\nnot-really-a-png", true),
        ])
    }

    pub fn slide_xml(tree: &str) -> String {
        format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:sld xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="{REL}" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"><p:cSld><p:spTree><p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/>{tree}</p:spTree></p:cSld></p:sld>"#
        )
    }

    pub fn text_shape(paras: &str) -> String {
        format!(
            r#"<p:sp><p:nvSpPr><p:cNvPr id="2" name="Text"/><p:cNvSpPr txBox="1"/><p:nvPr/></p:nvSpPr><p:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="914400" cy="914400"/></a:xfrm></p:spPr><p:txBody><a:bodyPr/>{paras}</p:txBody></p:sp>"#
        )
    }

    pub fn build_pptx(slide: &str) -> Vec<u8> {
        let pres = format!(
            r#"<p:presentation xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:r="{REL}"><p:sldIdLst><p:sldId id="256" r:id="rId2"/></p:sldIdLst><p:sldSz cx="9144000" cy="6858000"/></p:presentation>"#
        );
        let rel = |id: &str, ty: &str, target: &str| format!(r#"<Relationship Id="{id}" Type="{REL}/{ty}" Target="{target}"/>"#);
        let rels = |items: &[String]| format!("<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">{}</Relationships>", items.concat());
        let pres_rels = rels(&[rel("rId1", "slideMaster", "slideMasters/slideMaster1.xml"), rel("rId2", "slide", "slides/slide1.xml")]);
        let slide_rels = rels(&[rel("rId1", "slideLayout", "../slideLayouts/slideLayout1.xml")]);
        let layout_rels = rels(&[rel("rId1", "slideMaster", "../slideMasters/slideMaster1.xml")]);
        let tree = |root: &str| format!(r#"<p:{root} xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"><p:cSld><p:spTree><p:nvGrpSpPr/><p:grpSpPr/></p:spTree></p:cSld></p:{root}>"#);
        let (layout, master) = (tree("sldLayout"), tree("sldMaster"));
        zip_entries(&[
            ("[Content_Types].xml", br#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/></Types>"#, false),
            ("ppt/presentation.xml", pres.as_bytes(), false),
            ("ppt/_rels/presentation.xml.rels", pres_rels.as_bytes(), false),
            ("ppt/slides/slide1.xml", slide.as_bytes(), false),
            ("ppt/slides/_rels/slide1.xml.rels", slide_rels.as_bytes(), false),
            ("ppt/slideLayouts/slideLayout1.xml", layout.as_bytes(), false),
            ("ppt/slideLayouts/_rels/slideLayout1.xml.rels", layout_rels.as_bytes(), false),
            ("ppt/slideMasters/slideMaster1.xml", master.as_bytes(), false),
            ("ppt/media/image1.png", b"\x89PNG\r\n\x1a\nnot-really-a-png", true),
        ])
    }
}

#[cfg(test)]
mod tests {
    use super::ooxml_text_edit_fixtures::*;
    use super::*;
    use crate::office::xlsx_write::xlsx_write_fixtures::zip_entries;
    use OoxmlTextDialect::{Drawing, Word};

    fn texts(xml: &str, d: OoxmlTextDialect) -> Vec<String> {
        ooxml_paragraph_texts(xml.as_bytes(), d).unwrap().into_iter().map(|(_, t)| t).collect()
    }

    /// i 번째 문단을 `text` 로 고친 XML. 결과의 모형 글자가 요청과 같고 다른 문단은 그대로인지도 본다.
    fn edit_nth(xml: &str, d: OoxmlTextDialect, i: usize, text: &str) -> String {
        let before = ooxml_paragraph_texts(xml.as_bytes(), d).unwrap();
        let (at, was) = &before[i];
        let out = String::from_utf8(apply_ooxml_paragraph_edits(xml.as_bytes(), d, &[(*at, was, text)]).unwrap()).unwrap();
        let mut want: Vec<String> = before.iter().map(|(_, t)| t.clone()).collect();
        want[i] = text.to_string();
        assert_eq!(texts(&out, d), want, "모형 글자: {out}");
        out
    }

    fn wbody(body: &str) -> String {
        format!(r#"<w:document {W_NS}><w:body>{body}</w:body></w:document>"#)
    }

    fn apara(paras: &str) -> String {
        format!(r#"<p:txBody xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:p="p"><a:bodyPr/>{paras}</p:txBody>"#)
    }

    #[test]
    fn at_is_the_position_right_after_the_paragraph_tag() {
        let xml = "\u{feff}".to_string() + &wbody(r#"<w:p w:rsidR="00A1"><w:r><w:t>a</w:t></w:r></w:p><w:p/>"#);
        let list = ooxml_paragraph_texts(xml.as_bytes(), Word).unwrap();
        assert_eq!(list.len(), 2);
        // quick-xml 은 BOM 을 잘라 낸 뒤부터 센다 — at 은 그 위치(리더와 같은 정의)
        let first = xml.find(r#"<w:p w:rsidR="00A1">"#).unwrap() + r#"<w:p w:rsidR="00A1">"#.len() - 3;
        let second = xml.find("<w:p/>").unwrap() + "<w:p/>".len() - 3;
        assert_eq!(list.iter().map(|(at, _)| *at as usize).collect::<Vec<_>>(), vec![first, second]);
        assert_eq!(ooxml_paragraph_text(xml.as_bytes(), Word, first as u64).unwrap(), "a");
        let edited = edit_nth(&xml, Word, 0, "ab");
        assert!(edited.starts_with('\u{feff}'), "BOM 을 지킨다");
        assert!(edited.contains(r#"<w:p w:rsidR="00A1"><w:r><w:t xml:space="preserve">ab</w:t>"#), "{edited}");
        assert!(matches!(ooxml_paragraph_text(xml.as_bytes(), Word, 3), Err(OoxmlTextError::Stale { at: 3, .. })));
    }

    #[test]
    fn word_replace_inside_one_run() {
        let src = wbody(r#"<w:p><w:r><w:rPr><w:b/></w:rPr><w:t>Hello world</w:t></w:r></w:p>"#);
        assert_eq!(
            edit_nth(&src, Word, 0, "Hello there"),
            wbody(r#"<w:p><w:r><w:rPr><w:b/></w:rPr><w:t xml:space="preserve">Hello there</w:t></w:r></w:p>"#)
        );
    }

    const THREE_RUNS: &str = r#"<w:p><w:r><w:rPr><w:b/></w:rPr><w:t>AB</w:t></w:r><w:r><w:rPr><w:i/></w:rPr><w:t>CD</w:t></w:r><w:r><w:t>EF</w:t></w:r></w:p>"#;

    #[test]
    fn word_replace_across_three_runs() {
        assert_eq!(
            edit_nth(&wbody(THREE_RUNS), Word, 0, "AXF"),
            wbody(r#"<w:p><w:r><w:rPr><w:b/></w:rPr><w:t xml:space="preserve">AX</w:t></w:r><w:r><w:rPr><w:i/></w:rPr></w:r><w:r><w:t xml:space="preserve">F</w:t></w:r></w:p>"#)
        );
        // 가운데 run 의 글자만 다 지우면 그 w:t 만 빠지고 양옆 w:t 는 바이트 그대로
        assert_eq!(
            edit_nth(&wbody(THREE_RUNS), Word, 0, "ABEF"),
            wbody(r#"<w:p><w:r><w:rPr><w:b/></w:rPr><w:t>AB</w:t></w:r><w:r><w:rPr><w:i/></w:rPr></w:r><w:r><w:t>EF</w:t></w:r></w:p>"#)
        );
    }

    #[test]
    fn word_insert_joins_the_run_of_the_previous_character() {
        let src = wbody(r#"<w:p><w:r><w:rPr><w:b/></w:rPr><w:t>abc</w:t></w:r><w:r><w:t>def</w:t></w:r></w:p>"#);
        assert_eq!(
            edit_nth(&src, Word, 0, "Xabcdef"),
            wbody(r#"<w:p><w:r><w:rPr><w:b/></w:rPr><w:t xml:space="preserve">Xabc</w:t></w:r><w:r><w:t>def</w:t></w:r></w:p>"#)
        );
        assert_eq!(
            edit_nth(&src, Word, 0, "abcdefY"),
            wbody(r#"<w:p><w:r><w:rPr><w:b/></w:rPr><w:t>abc</w:t></w:r><w:r><w:t xml:space="preserve">defY</w:t></w:r></w:p>"#)
        );
        assert_eq!(
            edit_nth(&src, Word, 0, "abcZdef"),
            wbody(r#"<w:p><w:r><w:rPr><w:b/></w:rPr><w:t xml:space="preserve">abcZ</w:t></w:r><w:r><w:t>def</w:t></w:r></w:p>"#),
            "경계에 넣으면 앞 글자(굵게)의 run"
        );
    }

    #[test]
    fn word_delete_everything_then_type_again() {
        let src = wbody(r#"<w:p><w:pPr><w:jc w:val="center"/></w:pPr><w:r><w:rPr><w:b/></w:rPr><w:t>abc</w:t></w:r><w:r><w:t>def</w:t></w:r></w:p>"#);
        let cleared = edit_nth(&src, Word, 0, "");
        assert_eq!(cleared, wbody(r#"<w:p><w:pPr><w:jc w:val="center"/></w:pPr><w:r><w:rPr><w:b/></w:rPr></w:r><w:r></w:r></w:p>"#));
        assert_eq!(
            edit_nth(&cleared, Word, 0, "new"),
            wbody(r#"<w:p><w:pPr><w:jc w:val="center"/></w:pPr><w:r><w:t xml:space="preserve">new</w:t></w:r><w:r><w:rPr><w:b/></w:rPr></w:r><w:r></w:r></w:p>"#)
        );
    }

    #[test]
    fn word_empty_paragraphs_get_a_new_run() {
        assert_eq!(edit_nth(&wbody("<w:p/>"), Word, 0, "new"), wbody(r#"<w:p><w:r><w:t xml:space="preserve">new</w:t></w:r></w:p>"#));
        assert_eq!(
            edit_nth(&wbody(r#"<w:p w14:paraId="1A2B" />"#), Word, 0, "a"),
            wbody(r#"<w:p w14:paraId="1A2B" ><w:r><w:t xml:space="preserve">a</w:t></w:r></w:p>"#),
            "속성을 지킨 채 펼친다"
        );
        assert_eq!(
            edit_nth(&wbody(r#"<w:p><w:pPr><w:rPr><w:b/></w:rPr></w:pPr></w:p>"#), Word, 0, "new"),
            wbody(r#"<w:p><w:pPr><w:rPr><w:b/></w:rPr></w:pPr><w:r><w:rPr><w:b/></w:rPr><w:t xml:space="preserve">new</w:t></w:r></w:p>"#),
            "문단 기호 서식을 복사"
        );
        let tracked = r#"<w:pPr><w:rPr><w:b/><w:rPrChange w:id="1" w:author="a"><w:rPr/></w:rPrChange></w:rPr></w:pPr>"#;
        assert_eq!(
            edit_nth(&wbody(&format!("<w:p>{tracked}</w:p>")), Word, 0, "new"),
            wbody(&format!(r#"<w:p>{tracked}<w:r><w:t xml:space="preserve">new</w:t></w:r></w:p>"#)),
            "변경 추적이 든 서식은 복사하지 않는다"
        );
        let inserted_mark = r#"<w:pPr><w:rPr><w:ins w:id="2" w:author="a"/></w:rPr></w:pPr>"#;
        assert_eq!(
            edit_nth(&wbody(&format!("<w:p>{inserted_mark}</w:p>")), Word, 0, "x\ty"),
            wbody(&format!(r#"<w:p>{inserted_mark}<w:r><w:t xml:space="preserve">x</w:t><w:tab/><w:t xml:space="preserve">y</w:t></w:r></w:p>"#))
        );
    }

    const TAB_BR: &str = r#"<w:p><w:r><w:t>a</w:t><w:tab/><w:t>b</w:t><w:br/><w:t>c</w:t></w:r></w:p>"#;

    #[test]
    fn word_tab_and_break_atoms() {
        assert_eq!(texts(&wbody(TAB_BR), Word), vec!["a\tb\nc"]);
        assert_eq!(edit_nth(&wbody(TAB_BR), Word, 0, "ab\nc"), wbody(r#"<w:p><w:r><w:t>a</w:t><w:t>b</w:t><w:br/><w:t>c</w:t></w:r></w:p>"#));
        assert_eq!(edit_nth(&wbody(TAB_BR), Word, 0, "ac"), wbody(r#"<w:p><w:r><w:t>a</w:t><w:t>c</w:t></w:r></w:p>"#), "넘어 지우기");
        assert_eq!(
            edit_nth(&wbody(TAB_BR), Word, 0, "a\tb\nc\tX\nY"),
            wbody(r#"<w:p><w:r><w:t>a</w:t><w:tab/><w:t>b</w:t><w:br/><w:t xml:space="preserve">c</w:t><w:tab/><w:t xml:space="preserve">X</w:t><w:br/><w:t xml:space="preserve">Y</w:t></w:r></w:p>"#)
        );
        assert_eq!(
            edit_nth(&wbody(TAB_BR), Word, 0, "a\tZb\nc"),
            wbody(r#"<w:p><w:r><w:t>a</w:t><w:tab/><w:t xml:space="preserve">Z</w:t><w:t>b</w:t><w:br/><w:t>c</w:t></w:r></w:p>"#),
            "탭 뒤에 넣으면 그 요소 바로 뒤(같은 run)"
        );
        let cr = wbody(r#"<w:p><w:r><w:t>a</w:t><w:cr/><w:br w:type="textWrapping"/></w:r></w:p>"#);
        assert_eq!(texts(&cr, Word), vec!["a\n\n"]);
    }

    #[test]
    fn word_page_break_is_opaque_and_survives() {
        let src = wbody(r#"<w:p><w:r><w:t>ab</w:t><w:br w:type="page"/><w:t>cd</w:t></w:r></w:p>"#);
        assert_eq!(texts(&src, Word), vec!["abcd"]);
        assert_eq!(
            edit_nth(&src, Word, 0, "ad"),
            wbody(r#"<w:p><w:r><w:t xml:space="preserve">a</w:t><w:br w:type="page"/><w:t xml:space="preserve">d</w:t></w:r></w:p>"#)
        );
    }

    #[test]
    fn word_descends_into_hyperlink_ins_and_sdt() {
        let src = wbody(
            r#"<w:p><w:hyperlink r:id="rId1"><w:r><w:t>link</w:t></w:r></w:hyperlink><w:ins w:id="1" w:author="a"><w:r><w:t>new</w:t></w:r></w:ins><w:sdt><w:sdtPr><w:alias w:val="x"/></w:sdtPr><w:sdtContent><w:r><w:t>sdt</w:t></w:r></w:sdtContent></w:sdt></w:p>"#,
        );
        assert_eq!(texts(&src, Word), vec!["linknewsdt"]);
        assert!(edit_nth(&src, Word, 0, "lonknewsdt").contains(r#"<w:hyperlink r:id="rId1"><w:r><w:t xml:space="preserve">lonk</w:t></w:r></w:hyperlink>"#));
        assert!(edit_nth(&src, Word, 0, "linknowsdt").contains(r#"<w:ins w:id="1" w:author="a"><w:r><w:t xml:space="preserve">now</w:t></w:r></w:ins>"#));
        let sdt = edit_nth(&src, Word, 0, "linknewsDt");
        assert!(sdt.contains(r#"<w:sdtPr><w:alias w:val="x"/></w:sdtPr><w:sdtContent><w:r><w:t xml:space="preserve">sDt</w:t>"#), "{sdt}");
        // 그릇 맨 앞에 넣으면 앞 글자(ins 안의 w)의 run 에 붙는다 — Word 의 타자와 같다
        assert!(edit_nth(&src, Word, 0, "linknewXsdt").contains(r#"<w:t xml:space="preserve">newX</w:t></w:r></w:ins>"#));
    }

    const OPAQUE_MIX: &str = r#"<w:p><w:r><w:t>a</w:t></w:r><w:del w:id="2" w:author="a"><w:r><w:delText>old</w:delText></w:r></w:del><w:r><w:instrText xml:space="preserve"> PAGE </w:instrText></w:r><w:r><w:drawing><wp:inline xmlns:wp="wp"><w:txbxContent><w:p><w:r><w:t>box</w:t></w:r></w:p></w:txbxContent></wp:inline></w:drawing></w:r><w:r><w:footnoteReference w:id="1"/></w:r><w:r><w:t>z</w:t></w:r></w:p>"#;

    #[test]
    fn word_opaque_elements_inside_the_deleted_range_survive() {
        let src = wbody(OPAQUE_MIX);
        assert_eq!(texts(&src, Word), vec!["az", "box"], "바깥 문단이 먼저, 글상자 문단은 따로");
        let out = edit_nth(&src, Word, 0, "");
        for kept in [
            r#"<w:del w:id="2" w:author="a"><w:r><w:delText>old</w:delText></w:r></w:del>"#,
            r#"<w:instrText xml:space="preserve"> PAGE </w:instrText>"#,
            r#"<w:txbxContent><w:p><w:r><w:t>box</w:t></w:r></w:p></w:txbxContent>"#,
            r#"<w:footnoteReference w:id="1"/>"#,
        ] {
            assert!(out.contains(kept), "{kept} 가 남아야 한다: {out}");
        }
        assert!(!out.contains("<w:t>a</w:t>") && !out.contains("<w:t>z</w:t>"));
    }

    #[test]
    fn word_outer_and_textbox_paragraph_in_one_save() {
        let src = wbody(OPAQUE_MIX);
        let list = ooxml_paragraph_texts(src.as_bytes(), Word).unwrap();
        let out = apply_ooxml_paragraph_edits(src.as_bytes(), Word, &[(list[0].0, "az", "aQz"), (list[1].0, "box", "bin")]).unwrap();
        assert_eq!(texts(std::str::from_utf8(&out).unwrap(), Word), vec!["aQz", "bin"]);
    }

    #[test]
    fn word_table_cell_paragraph() {
        let src = wbody(r#"<w:tbl><w:tr><w:tc><w:tcPr/><w:p><w:r><w:t>cell</w:t></w:r></w:p></w:tc></w:tr></w:tbl><w:p><w:r><w:t>after</w:t></w:r></w:p>"#);
        assert!(edit_nth(&src, Word, 0, "CELL").contains(r#"<w:tc><w:tcPr/><w:p><w:r><w:t xml:space="preserve">CELL</w:t></w:r></w:p></w:tc>"#));
    }

    #[test]
    fn word_escapes_and_preserves_spaces() {
        let src = wbody(r#"<w:p><w:r><w:t>x</w:t></w:r></w:p>"#);
        assert_eq!(
            edit_nth(&src, Word, 0, " a & <b> \"q\" "),
            wbody(r#"<w:p><w:r><w:t xml:space="preserve"> a &amp; &lt;b&gt; "q" </w:t></w:r></w:p>"#)
        );
    }

    #[test]
    fn word_other_prefixes_and_default_namespace() {
        let x = r#"<x:document xmlns:x="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><x:body><x:p><x:r><x:t>hi</x:t></x:r></x:p><x:p/></x:body></x:document>"#;
        let out = edit_nth(x, Word, 0, "hi\tyo");
        assert!(out.contains(r#"<x:p><x:r><x:t xml:space="preserve">hi</x:t><x:tab/><x:t xml:space="preserve">yo</x:t></x:r></x:p>"#), "{out}");
        assert!(edit_nth(x, Word, 1, "n").contains(r#"<x:p><x:r><x:t xml:space="preserve">n</x:t></x:r></x:p>"#));
        let plain = r#"<document xmlns="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><body><p><r><t>hi</t></r></p><p/></body></document>"#;
        assert!(edit_nth(plain, Word, 0, "ho").contains(r#"<p><r><t xml:space="preserve">ho</t></r></p>"#));
        assert!(edit_nth(plain, Word, 1, "n").contains(r#"<p><r><t xml:space="preserve">n</t></r></p>"#));
    }

    #[test]
    fn word_untouched_entity_text_keeps_its_bytes() {
        let src = wbody(r#"<w:p><w:r><w:t>A&amp;B</w:t></w:r><w:r><w:t>tail</w:t></w:r></w:p>"#);
        assert_eq!(texts(&src, Word), vec!["A&Btail"]);
        assert_eq!(
            edit_nth(&src, Word, 0, "A&Btale"),
            wbody(r#"<w:p><w:r><w:t>A&amp;B</w:t></w:r><w:r><w:t xml:space="preserve">tale</w:t></w:r></w:p>"#)
        );
    }

    #[test]
    fn same_paragraph_twice_keeps_the_last_edit() {
        let src = wbody(r#"<w:p><w:r><w:t>one</w:t></w:r></w:p>"#);
        let at = ooxml_paragraph_texts(src.as_bytes(), Word).unwrap()[0].0;
        let out = apply_ooxml_paragraph_edits(src.as_bytes(), Word, &[(at, "one", "first"), (at, "one", "second")]).unwrap();
        assert_eq!(texts(std::str::from_utf8(&out).unwrap(), Word), vec!["second"]);
    }

    #[test]
    fn stale_edits_and_odd_shapes_are_refused() {
        let src = wbody(r#"<w:p><w:r><w:t>one</w:t></w:r></w:p>"#);
        let at = ooxml_paragraph_texts(src.as_bytes(), Word).unwrap()[0].0;
        assert!(matches!(apply_ooxml_paragraph_edits(src.as_bytes(), Word, &[(at, "onx", "two")]), Err(OoxmlTextError::Stale { .. })));
        assert!(matches!(apply_ooxml_paragraph_edits(src.as_bytes(), Word, &[(at + 1, "one", "two")]), Err(OoxmlTextError::Stale { .. })));
        assert!(matches!(apply_ooxml_paragraph_edits(b"<w:p><w:r>", Word, &[(at, "one", "two")]), Err(OoxmlTextError::Xml(_))));
        let two_texts = apara(r#"<a:p><a:r><a:t>a</a:t><a:t>b</a:t></a:r></a:p>"#);
        let at = ooxml_paragraph_texts(two_texts.as_bytes(), Drawing).unwrap()[0].0;
        assert!(matches!(apply_ooxml_paragraph_edits(two_texts.as_bytes(), Drawing, &[(at, "ab", "x")]), Err(OoxmlTextError::Unsupported { .. })));
    }

    #[test]
    fn input_checks() {
        assert_eq!(normalize_office_text_input("a\r\nb\rc\td").unwrap(), "a\nb\nc\td");
        for bad in ["a\u{1}", "\u{B}", "\u{1F}", "x\u{FFFE}", "\u{FFFF}", "\0"] {
            assert_eq!(normalize_office_text_input(bad), Err(OfficeTextInputError::ControlChar), "{bad:?}");
        }
        assert!(normalize_office_text_input(&"가".repeat(OFFICE_PARAGRAPH_TEXT_MAX)).is_ok());
        assert_eq!(normalize_office_text_input(&"가".repeat(OFFICE_PARAGRAPH_TEXT_MAX + 1)), Err(OfficeTextInputError::TooLong));
        assert_eq!(normalize_office_text_input(&"😀".repeat(OFFICE_PARAGRAPH_TEXT_MAX / 2 + 1)), Err(OfficeTextInputError::TooLong), "UTF-16 단위");
    }

    // ───── 여러 구간으로 나누기 ─────

    #[test]
    fn hunks_keep_the_formatting_between_two_edits() {
        let src = wbody(
            r#"<w:p><w:r><w:rPr><w:b/></w:rPr><w:t xml:space="preserve">굵은 글자와 </w:t></w:r><w:r><w:rPr><w:i/></w:rPr><w:t>기울임</w:t></w:r><w:r><w:t xml:space="preserve"> 그리고 보통 글자</w:t></w:r></w:p>"#,
        );
        assert_eq!(
            edit_nth(&src, Word, 0, "굵은 글씨와 기울임꼴 그리고 보통 글자"),
            wbody(
                r#"<w:p><w:r><w:rPr><w:b/></w:rPr><w:t xml:space="preserve">굵은 글씨와 </w:t></w:r><w:r><w:rPr><w:i/></w:rPr><w:t xml:space="preserve">기울임꼴</w:t></w:r><w:r><w:t xml:space="preserve"> 그리고 보통 글자</w:t></w:r></w:p>"#
            ),
            "가운데 기울임 run 이 지워졌다 굵게 다시 들어가지 않는다 · 셋째 run 은 바이트 그대로"
        );
    }

    #[test]
    fn hunks_in_one_text_element_are_written_once() {
        let src = wbody(r#"<w:p><w:r><w:t>alpha beta gamma</w:t></w:r></w:p>"#);
        let one = |text: &str| wbody(&format!(r#"<w:p><w:r><w:t xml:space="preserve">{text}</w:t></w:r></w:p>"#));
        assert_eq!(edit_nth(&src, Word, 0, "ALPHA beta GAMMA"), one("ALPHA beta GAMMA"));
        assert_eq!(edit_nth(&src, Word, 0, "alphaX beta gammaY"), one("alphaX beta gammaY"), "순수 삽입 둘이 같은 w:t");
        assert_eq!(edit_nth(&src, Word, 0, "alpa beta gammaZ"), one("alpa beta gammaZ"), "지우기 뒤 같은 원자에 순수 삽입");
        let hunks = diff_hunks(&"alpha beta gamma".chars().collect::<Vec<_>>(), &"alpa beta gammaZ".chars().collect::<Vec<_>>());
        assert_eq!(hunks, vec![Hunk { del: (3, 4), ins: String::new() }, Hunk { del: (16, 16), ins: "Z".into() }]);
    }

    #[test]
    fn hunks_around_tab_and_opaque_elements() {
        let tab = wbody(r#"<w:p><w:r><w:t>first part</w:t><w:tab/><w:t>second part</w:t></w:r></w:p>"#);
        assert_eq!(
            edit_nth(&tab, Word, 0, "FIRST part\tsecond PART"),
            wbody(r#"<w:p><w:r><w:t xml:space="preserve">FIRST part</w:t><w:tab/><w:t xml:space="preserve">second PART</w:t></w:r></w:p>"#)
        );
        assert_eq!(
            edit_nth(&tab, Word, 0, "first part\tX\tsecond part!"),
            wbody(r#"<w:p><w:r><w:t>first part</w:t><w:tab/><w:t xml:space="preserve">X</w:t><w:tab/><w:t xml:space="preserve">second part!</w:t></w:r></w:p>"#),
            "탭 뒤 삽입과 끝 삽입이 따로"
        );
        let fld = r#"<w:r><w:fldChar w:fldCharType="begin"/></w:r>"#;
        let opaque = wbody(&format!(r#"<w:p><w:r><w:t xml:space="preserve">first part </w:t></w:r>{fld}<w:r><w:t>second part</w:t></w:r></w:p>"#));
        assert_eq!(
            edit_nth(&opaque, Word, 0, "First part second Part"),
            wbody(&format!(r#"<w:p><w:r><w:t xml:space="preserve">First part </w:t></w:r>{fld}<w:r><w:t xml:space="preserve">second Part</w:t></w:r></w:p>"#))
        );
    }

    #[test]
    fn hunks_in_drawing_runs() {
        let two = apara(r#"<a:p><a:r><a:rPr b="1"/><a:t>Quarterly report</a:t></a:r><a:r><a:rPr i="1"/><a:t> for the team</a:t></a:r></a:p>"#);
        assert_eq!(
            edit_nth(&two, Drawing, 0, "Annual report for the whole team"),
            apara(r#"<a:p><a:r><a:rPr b="1"/><a:t>Annual report</a:t></a:r><a:r><a:rPr i="1"/><a:t> for the whole team</a:t></a:r></a:p>"#)
        );
        let one = apara(r#"<a:p><a:r><a:rPr sz="1800"/><a:t>alpha beta gamma</a:t></a:r></a:p>"#);
        assert_eq!(
            edit_nth(&one, Drawing, 0, "ALPHA beta gam\nma"),
            apara(r#"<a:p><a:r><a:rPr sz="1800"/><a:t>ALPHA beta gam</a:t></a:r><a:br><a:rPr sz="1800"/></a:br><a:r><a:rPr sz="1800"/><a:t>ma</a:t></a:r></a:p>"#),
            "한 a:r 에 닿은 두 구간은 그 run 을 한 번만 바꿔 쓴다"
        );
    }

    #[test]
    fn longest_common_run_tie_breaks() {
        let chars = |s: &str| s.chars().collect::<Vec<_>>();
        assert_eq!(longest_common_run(&chars("abcd--efgh"), &chars("efgh--abcd")), (0, 6, 4), "길이가 같으면 옛 글자에서 가장 앞");
        assert_eq!(longest_common_run(&chars("abcd"), &chars("abcd-abcd")), (0, 0, 4), "그것도 같으면 새 글자에서 가장 앞");
    }

    #[test]
    fn hunks_stop_splitting_past_the_total_budget() {
        // 한 글자씩만 맞는 글: 옛 "가각갂…", 새 "1가1각1갂…" — 나눌 때마다 한 글자만 줄어 재귀가 글자 수만큼 깊어진다.
        let old: String = (0..1400u32).map(|i| char::from_u32(0xAC00 + i).unwrap()).collect();
        let new: String = old.chars().flat_map(|c| ['1', c]).collect();
        let started = std::time::Instant::now();
        let hunks = diff_hunks(&old.chars().collect::<Vec<_>>(), &new.chars().collect::<Vec<_>>());
        assert!(hunks.len() > 1 && hunks.len() < 10, "누적 상한에서 남은 구간은 한 구간: {}", hunks.len());
        let src = wbody(&format!(r#"<w:p><w:r><w:t>{old}</w:t></w:r></w:p>"#));
        edit_nth(&src, Word, 0, &new);
        assert!(started.elapsed() < std::time::Duration::from_secs(30), "{:?}", started.elapsed());
    }

    #[test]
    fn hunks_are_not_split_past_the_cell_limit() {
        let text = |fill: char, n: usize, first: char, last: char| format!("{first}{}ANCHOR{}{last}", fill.to_string().repeat(n), fill.to_string().repeat(n));
        let chars = |s: &str| s.chars().collect::<Vec<_>>();
        // 2,008 × 2,008 = 4,032,064 칸 > 4,000,000 → 한 구간
        let (old, new) = (text('m', 1000, 'X', 'Y'), text('n', 1000, 'Z', 'W'));
        assert_eq!(diff_hunks(&chars(&old), &chars(&new)).len(), 1);
        // 1,988 × 1,988 = 3,952,144 칸 → ANCHOR 를 남기고 양옆 두 구간
        let (old, new) = (text('m', 990, 'X', 'Y'), text('n', 990, 'Z', 'W'));
        assert_eq!(diff_hunks(&chars(&old), &chars(&new)).len(), 2);
        let src = wbody(&format!(r#"<w:p><w:r><w:t>{old}</w:t></w:r></w:p>"#));
        assert!(edit_nth(&src, Word, 0, &new).contains(&new));
    }

    // ───── 넣을 자리: 지울 첫 글자의 자리 ─────

    #[test]
    fn replacement_stays_where_the_first_deleted_character_was() {
        let src = wbody(
            r#"<w:p><w:r><w:t xml:space="preserve">누리집은 </w:t></w:r><w:hyperlink r:id="rId1"><w:r><w:rPr><w:rStyle w:val="Hyperlink"/></w:rPr><w:t>여기</w:t></w:r></w:hyperlink><w:r><w:t xml:space="preserve"> 를 보세요</w:t></w:r></w:p>"#,
        );
        assert_eq!(
            edit_nth(&src, Word, 0, "누리집은 이곳 을 보세요"),
            wbody(
                r#"<w:p><w:r><w:t xml:space="preserve">누리집은 </w:t></w:r><w:hyperlink r:id="rId1"><w:r><w:rPr><w:rStyle w:val="Hyperlink"/></w:rPr><w:t xml:space="preserve">이곳</w:t></w:r></w:hyperlink><w:r><w:t xml:space="preserve"> 을 보세요</w:t></w:r></w:p>"#
            ),
            "링크 글자를 통째로 바꿔도 링크 안에 남는다(공백이 앵커라 \"여기→이곳\" · \"를→을\" 두 구간)"
        );
        let two = apara(r#"<a:p><a:r><a:rPr b="1"/><a:t>Hello </a:t></a:r><a:r><a:rPr i="1"/><a:t>world</a:t></a:r></a:p>"#);
        assert_eq!(
            edit_nth(&two, Drawing, 0, "Hello there"),
            apara(r#"<a:p><a:r><a:rPr b="1"/><a:t>Hello </a:t></a:r><a:r><a:rPr i="1"/><a:t>there</a:t></a:r></a:p>"#),
            "둘째 run 의 글자를 통째로 바꾸면 둘째 run 의 rPr 로 남는다"
        );
        // 지울 첫 것이 \t 이면 앞 글자의 run(지금 규칙 그대로)
        let tab = wbody(r#"<w:p><w:r><w:rPr><w:b/></w:rPr><w:t>a</w:t></w:r><w:r><w:tab/><w:t>b</w:t></w:r></w:p>"#);
        assert_eq!(
            edit_nth(&tab, Word, 0, "aXb"),
            wbody(r#"<w:p><w:r><w:rPr><w:b/></w:rPr><w:t xml:space="preserve">aX</w:t></w:r><w:r><w:t>b</w:t></w:r></w:p>"#)
        );
    }

    // ───── Word 필드 ─────

    fn complex_field(instr: &str, result_run: &str) -> String {
        format!(
            r#"<w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve">{instr}</w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r>{result_run}<w:r><w:fldChar w:fldCharType="end"/></w:r>"#
        )
    }

    const DATE_FIELD: &str = r#"<w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> DATE </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>2026-12-07</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r>"#;

    fn date_para(head: &str, tail: &str) -> String {
        format!(r#"<w:p><w:r><w:t xml:space="preserve">{head}</w:t></w:r>{DATE_FIELD}<w:r><w:t xml:space="preserve">{tail}</w:t></w:r></w:p>"#)
    }

    fn edit_result(xml: &str, i: usize, text: &str) -> Result<Vec<u8>, OoxmlTextError> {
        let (at, was) = ooxml_paragraph_texts(xml.as_bytes(), Word).unwrap().swap_remove(i);
        apply_ooxml_paragraph_edits(xml.as_bytes(), Word, &[(at, &was, text)])
    }

    fn assert_locked(xml: &str, text: &str, head: &str) {
        match edit_result(xml, 0, text) {
            Err(OoxmlTextError::FieldLocked { head: got, .. }) => assert_eq!(got, head, "{text}"),
            other => panic!("{text}: expected FieldLocked, got {other:?}"),
        }
    }

    #[test]
    fn page_field_result_is_locked_and_new_text_goes_outside() {
        let field = complex_field(" PAGE ", r#"<w:r><w:rPr><w:b/></w:rPr><w:t>1</w:t></w:r>"#);
        let src = wbody(&format!(r#"<w:p><w:r><w:t xml:space="preserve">쪽 </w:t></w:r>{field}</w:p>"#));
        // "- " 는 첫 run 맨 앞, " -" 는 end run 뒤의 새 run(결과 run 의 rPr) — 필드 run 다섯은 바이트 그대로
        assert_eq!(
            edit_nth(&src, Word, 0, "- 쪽 1 -"),
            wbody(&format!(r#"<w:p><w:r><w:t xml:space="preserve">- 쪽 </w:t></w:r>{field}<w:r><w:rPr><w:b/></w:rPr><w:t xml:space="preserve"> -</w:t></w:r></w:p>"#))
        );
        for text in ["- 쪽 -", "- 쪽 2 -", "완전히새문장", "- 쪽 "] {
            assert_locked(&src, text, "쪽 1");
        }
    }

    #[test]
    fn date_field_result_is_locked() {
        let src = wbody(&date_para("오늘은 ", " 입니다"));
        assert_eq!(texts(&src, Word), vec!["오늘은 2026-12-07 입니다"]);
        // 앞뒤만 고치면 필드 run 들은 바이트 그대로(여러 구간으로 나뉜다)
        assert_eq!(edit_nth(&src, Word, 0, "어제는 2026-12-07 이었습니다"), wbody(&date_para("어제는 ", " 이었습니다")));
        for text in ["완전히새문장", "오늘은  입니다", "오늘은 2026-12-08 입니다", "오늘은 2026-12-0X7 입니다"] {
            assert_locked(&src, text, "오늘은 2026-12-07 입니다");
        }
        // 문단이 필드로 시작하면 앞에 넣는 글자는 begin run 앞의 새 run
        let lead = wbody(&format!(r#"<w:p>{DATE_FIELD}<w:r><w:t xml:space="preserve"> 입니다</w:t></w:r></w:p>"#));
        assert_eq!(
            edit_nth(&lead, Word, 0, "오늘은 2026-12-07 입니다"),
            wbody(&format!(r#"<w:p><w:r><w:t xml:space="preserve">오늘은 </w:t></w:r>{DATE_FIELD}<w:r><w:t xml:space="preserve"> 입니다</w:t></w:r></w:p>"#))
        );
        // 지시문이 instrText 여러 개에 나뉘어도 첫 낱말로 가른다
        let split_date = DATE_FIELD.replace(
            r#"<w:r><w:instrText xml:space="preserve"> DATE </w:instrText></w:r>"#,
            r#"<w:r><w:instrText xml:space="preserve"> DA</w:instrText></w:r><w:r><w:instrText xml:space="preserve">TE \@ "yyyy-MM-dd" </w:instrText></w:r>"#,
        );
        let split = wbody(&format!("<w:p>{split_date}</w:p>"));
        assert_locked(&split, "2026-12-08", "2026-12-07");
    }

    #[test]
    fn fld_simple_page_is_locked() {
        let simple = wbody(r#"<w:p><w:r><w:t xml:space="preserve">쪽 </w:t></w:r><w:fldSimple w:instr=" PAGE "><w:r><w:t>3</w:t></w:r></w:fldSimple></w:p>"#);
        assert_eq!(
            edit_nth(&simple, Word, 0, "쪽 3 / 9"),
            wbody(r#"<w:p><w:r><w:t xml:space="preserve">쪽 </w:t></w:r><w:fldSimple w:instr=" PAGE "><w:r><w:t>3</w:t></w:r></w:fldSimple><w:r><w:t xml:space="preserve"> / 9</w:t></w:r></w:p>"#)
        );
        assert_locked(&simple, "쪽 4", "쪽 3");
        assert_locked(&simple, "쪽 ", "쪽 3");
    }

    #[test]
    fn hyperlink_and_formtext_results_stay_editable() {
        // 지시문이 두 instrText 에 나뉜 HYPERLINK
        let link = r#"<w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> HYPER</w:instrText></w:r><w:r><w:instrText xml:space="preserve">LINK "https://example.com" </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:rPr><w:rStyle w:val="Hyperlink"/></w:rPr><w:t>여기</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r>"#;
        let para = |link: &str| wbody(&format!(r#"<w:p><w:r><w:t xml:space="preserve">누리집은 </w:t></w:r>{link}<w:r><w:t xml:space="preserve"> 를 보세요</w:t></w:r></w:p>"#));
        assert_eq!(
            edit_nth(&para(link), Word, 0, "누리집은 이곳 를 보세요"),
            para(&link.replace("<w:t>여기</w:t>", r#"<w:t xml:space="preserve">이곳</w:t>"#))
        );
        assert!(matches!(edit_result(&para(link), 0, "누리집은  를 보세요"), Err(OoxmlTextError::FieldResultEmptied { .. })));
        let form = format!(
            r#"<w:p><w:r><w:t>이름:</w:t></w:r><w:r><w:fldChar w:fldCharType="begin"><w:ffData><w:name w:val="Text1"/></w:ffData></w:fldChar></w:r><w:r><w:instrText xml:space="preserve"> FORMTEXT </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r>{}<w:r><w:fldChar w:fldCharType="end"/></w:r></w:p>"#,
            r#"<w:r><w:t xml:space="preserve">     </w:t></w:r>"#
        );
        assert!(edit_nth(&wbody(&form), Word, 0, "이름:홍길동").contains(r#"<w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t xml:space="preserve">홍길동</w:t></w:r>"#));
    }

    #[test]
    fn nested_fields_lock_if_any_level_is_computed() {
        // 계산되는 REF 안의 HYPERLINK: 안쪽 글자도 잠기고, 뒤에 붙이는 글자는 가장 바깥 잠긴 필드의 end 뒤
        let inner = complex_field(r#" HYPERLINK "x" "#, r#"<w:r><w:rPr><w:i/></w:rPr><w:t>link</w:t></w:r>"#);
        let outer = complex_field(" REF bm ", &inner);
        let src = wbody(&format!(r#"<w:p><w:r><w:t xml:space="preserve">see </w:t></w:r>{outer}<w:r><w:t xml:space="preserve"> now</w:t></w:r></w:p>"#));
        assert_locked(&src, "see LINK now", "see link now");
        assert_eq!(
            edit_nth(&src, Word, 0, "see link! now"),
            wbody(&format!(r#"<w:p><w:r><w:t xml:space="preserve">see </w:t></w:r>{outer}<w:r><w:rPr><w:i/></w:rPr><w:t xml:space="preserve">!</w:t></w:r><w:r><w:t xml:space="preserve"> now</w:t></w:r></w:p>"#))
        );
        // HYPERLINK 안의 PAGE: 링크 글자는 고치고, PAGE 결과는 잠긴다
        let page = complex_field(" PAGE ", "<w:r><w:t>5</w:t></w:r>");
        let link = complex_field(r#" HYPERLINK "x" "#, &format!("<w:r><w:t>p.</w:t></w:r>{page}"));
        let src = wbody(&format!("<w:p>{link}</w:p>"));
        assert_eq!(edit_nth(&src, Word, 0, "P.5"), wbody(&format!("<w:p>{}</w:p>", link.replace("<w:t>p.</w:t>", r#"<w:t xml:space="preserve">P.</w:t>"#))));
        assert_locked(&src, "p.6", "p.5");
    }

    #[test]
    fn field_guard_skips_empty_and_open_fields() {
        let empty_result = wbody(
            r#"<w:p><w:r><w:t>a</w:t></w:r><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r><w:fldSimple w:instr="X"/></w:p>"#,
        );
        edit_nth(&empty_result, Word, 0, "b");
        edit_nth(&empty_result, Word, 0, "");
        // 문단 안에서 닫히지 않은 필드 · begin 없는 end 의 글자는 보통 글자다
        let open = wbody(r#"<w:p><w:r><w:t>a</w:t></w:r><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText> PAGE </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>res</w:t></w:r></w:p>"#);
        edit_nth(&open, Word, 0, "");
        let stray = wbody(r#"<w:p><w:r><w:t>res</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p>"#);
        edit_nth(&stray, Word, 0, "");
        // 지시문이 비어도 계산되는 필드로 본다
        let blank = wbody(r#"<w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>out</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p>"#);
        assert_locked(&blank, "ou", "out");
    }

    // ───── Drawing ─────

    #[test]
    fn drawing_replace_in_one_run_and_across_runs() {
        let one = apara(r#"<a:p><a:r><a:rPr lang="ko-KR" b="1"/><a:t>안녕하세요</a:t></a:r></a:p>"#);
        assert_eq!(edit_nth(&one, Drawing, 0, "안녕히 가세요"), apara(r#"<a:p><a:r><a:rPr lang="ko-KR" b="1"/><a:t>안녕히 가세요</a:t></a:r></a:p>"#));
        let three = apara(r#"<a:p><a:r><a:rPr b="1"/><a:t>AB</a:t></a:r><a:r><a:rPr i="1"/><a:t>CD</a:t></a:r><a:r><a:rPr/><a:t>EF</a:t></a:r></a:p>"#);
        assert_eq!(edit_nth(&three, Drawing, 0, "AXF"), apara(r#"<a:p><a:r><a:rPr b="1"/><a:t>AX</a:t></a:r><a:r><a:rPr/><a:t>F</a:t></a:r></a:p>"#));
    }

    const ONE_BR_TWO: &str = r#"<a:p><a:r><a:rPr sz="2000"/><a:t>one</a:t></a:r><a:br><a:rPr sz="2000"/></a:br><a:r><a:rPr sz="2000"/><a:t>two</a:t></a:r></a:p>"#;

    #[test]
    fn drawing_breaks() {
        assert_eq!(texts(&apara(ONE_BR_TWO), Drawing), vec!["one\ntwo"]);
        assert_eq!(
            edit_nth(&apara(ONE_BR_TWO), Drawing, 0, "onetwo"),
            apara(r#"<a:p><a:r><a:rPr sz="2000"/><a:t>one</a:t></a:r><a:r><a:rPr sz="2000"/><a:t>two</a:t></a:r></a:p>"#)
        );
        assert_eq!(
            edit_nth(&apara(ONE_BR_TWO), Drawing, 0, "one\nXtwo"),
            apara(r#"<a:p><a:r><a:rPr sz="2000"/><a:t>one</a:t></a:r><a:br><a:rPr sz="2000"/></a:br><a:r><a:rPr sz="2000"/><a:t>X</a:t></a:r><a:r><a:rPr sz="2000"/><a:t>two</a:t></a:r></a:p>"#),
            "a:br 뒤에 넣으면 br 의 rPr 를 물려받은 새 run"
        );
        let joined = apara(r#"<a:p><a:r><a:rPr b="1"/><a:t>onetwo</a:t></a:r></a:p>"#);
        assert_eq!(
            edit_nth(&joined, Drawing, 0, "one\ntwo"),
            apara(r#"<a:p><a:r><a:rPr b="1"/><a:t>one</a:t></a:r><a:br><a:rPr b="1"/></a:br><a:r><a:rPr b="1"/><a:t>two</a:t></a:r></a:p>"#),
            "\\n 에서 run 을 가르고 같은 rPr 원문"
        );
        let bare = apara(r#"<a:p><a:r><a:t>ab</a:t></a:r></a:p>"#);
        assert_eq!(edit_nth(&bare, Drawing, 0, "a\nb"), apara(r#"<a:p><a:r><a:t>a</a:t></a:r><a:br/><a:r><a:t>b</a:t></a:r></a:p>"#));
    }

    #[test]
    fn drawing_empty_paragraphs() {
        assert_eq!(
            edit_nth(&apara(r#"<a:p><a:endParaRPr lang="ko-KR" sz="2400"/></a:p>"#), Drawing, 0, "새 글"),
            apara(r#"<a:p><a:r><a:rPr lang="ko-KR" sz="2400"/><a:t>새 글</a:t></a:r><a:endParaRPr lang="ko-KR" sz="2400"/></a:p>"#)
        );
        assert_eq!(edit_nth(&apara("<a:p/>"), Drawing, 0, "x"), apara("<a:p><a:r><a:t>x</a:t></a:r></a:p>"));
        assert_eq!(
            edit_nth(&apara(r#"<a:p><a:pPr algn="ctr"/></a:p>"#), Drawing, 0, "x"),
            apara(r#"<a:p><a:pPr algn="ctr"/><a:r><a:t>x</a:t></a:r></a:p>"#)
        );
        let fill = r#"<a:solidFill><a:srgbClr val="FF0000"/></a:solidFill>"#;
        assert_eq!(
            edit_nth(&apara(&format!(r#"<a:p><a:endParaRPr lang="en-US">{fill}</a:endParaRPr></a:p>"#)), Drawing, 0, "a\nb"),
            apara(&format!(
                r#"<a:p><a:r><a:rPr lang="en-US">{fill}</a:rPr><a:t>a</a:t></a:r><a:br><a:rPr lang="en-US">{fill}</a:rPr></a:br><a:r><a:rPr lang="en-US">{fill}</a:rPr><a:t>b</a:t></a:r><a:endParaRPr lang="en-US">{fill}</a:endParaRPr></a:p>"#
            ))
        );
    }

    #[test]
    fn drawing_field_is_opaque() {
        let fld = r#"<a:fld id="{1}" type="slidenum"><a:rPr/><a:t>3</a:t></a:fld>"#;
        let src = apara(&format!(r#"<a:p><a:r><a:t>Slide </a:t></a:r>{fld}<a:r><a:t> end</a:t></a:r></a:p>"#));
        assert_eq!(texts(&src, Drawing), vec!["Slide  end"]);
        assert_eq!(edit_nth(&src, Drawing, 0, ""), apara(&format!("<a:p>{fld}</a:p>")));
    }

    #[test]
    fn drawing_table_cell_and_tab() {
        let src = apara(r#"<a:tbl><a:tr h="1"><a:tc><a:txBody><a:bodyPr/><a:p><a:r><a:t>cell</a:t></a:r></a:p></a:txBody></a:tc></a:tr></a:tbl>"#);
        assert!(edit_nth(&src, Drawing, 0, "CELL").contains("<a:tc><a:txBody><a:bodyPr/><a:p><a:r><a:t>CELL</a:t></a:r></a:p>"));
        let tab = apara(r#"<a:p><a:r><a:t>a</a:t></a:r></a:p>"#);
        assert_eq!(edit_nth(&tab, Drawing, 0, "a\tb"), apara("<a:p><a:r><a:t>a\tb</a:t></a:r></a:p>"));
    }

    // ───── zip ─────

    fn raw_entries(bytes: &[u8]) -> Vec<(String, Vec<u8>)> {
        let mut zip = open_package(bytes).unwrap();
        (0..zip.len())
            .map(|i| {
                let mut e = zip.by_index_raw(i).unwrap();
                let mut raw = Vec::new();
                e.read_to_end(&mut raw).unwrap();
                (e.name().to_string(), raw)
            })
            .collect()
    }

    fn part_of(bytes: &[u8], part: &str) -> Vec<u8> {
        whole_part(&mut open_package(bytes).unwrap(), part, "t").unwrap()
    }

    fn edit_of(bytes: &[u8], d: OoxmlTextDialect, part: &str, i: usize, text: &str) -> OfficeTextEdit {
        let (at, was) = ooxml_paragraph_texts(&part_of(bytes, part), d).unwrap().swap_remove(i);
        OfficeTextEdit { part: part.into(), at, was, text: text.into() }
    }

    const DOCX_BODY: &str = r#"<w:p><w:r><w:t>first</w:t></w:r></w:p><w:p><w:r><w:t>second</w:t></w:r></w:p>"#;

    #[test]
    fn docx_save_changes_only_the_edited_part() {
        let original = build_docx(DOCX_BODY);
        let edits = [edit_of(&original, Word, "word/document.xml", 1, "SECOND"), edit_of(&original, Word, "word/header1.xml", 0, "Head")];
        let outcome = apply_office_text_edits(&original, Word, &edits).unwrap();
        verify_office_text_outcome(&original, &outcome.bytes, Word, &outcome).unwrap();
        let (before, after) = (raw_entries(&original), raw_entries(&outcome.bytes));
        assert_eq!(before.iter().map(|e| &e.0).collect::<Vec<_>>(), after.iter().map(|e| &e.0).collect::<Vec<_>>(), "이름 · 순서");
        for (b, a) in before.iter().zip(&after) {
            let edited = b.0 == "word/document.xml" || b.0 == "word/header1.xml";
            assert_eq!(b.1 == a.1, !edited, "{}: 고친 부품만 압축 바이트가 달라진다", b.0);
        }
        assert_eq!(texts(std::str::from_utf8(&part_of(&outcome.bytes, "word/document.xml")).unwrap(), Word), vec!["first", "SECOND"]);
        assert_eq!(texts(std::str::from_utf8(&part_of(&outcome.bytes, "word/header1.xml")).unwrap(), Word), vec!["Head"]);
    }

    #[test]
    fn pptx_save_and_reader_reads_it() {
        let original = build_pptx(&slide_xml(&text_shape(r#"<a:p><a:r><a:rPr lang="ko-KR"/><a:t>제목</a:t></a:r></a:p><a:p><a:endParaRPr lang="ko-KR"/></a:p>"#)));
        let edits = [edit_of(&original, Drawing, "ppt/slides/slide1.xml", 1, "새\r\n줄")];
        let outcome = apply_office_text_edits(&original, Drawing, &edits).unwrap();
        verify_office_text_outcome(&original, &outcome.bytes, Drawing, &outcome).unwrap();
        assert_eq!(texts(std::str::from_utf8(&part_of(&outcome.bytes, "ppt/slides/slide1.xml")).unwrap(), Drawing), vec!["제목", "새\n줄"], "\\r\\n 은 \\n");
    }

    #[test]
    fn office_text_edit_refusals() {
        let docx = build_docx(DOCX_BODY);
        let ok = edit_of(&docx, Word, "word/document.xml", 0, "x");
        let with_part = |part: &str| OfficeTextEdit { part: part.into(), ..ok.clone() };
        for part in ["word/styles.xml", "../x", "word/../word/document.xml", "word/header2.xml", "word\\document.xml", "/word/document.xml", ""] {
            assert_eq!(apply_office_text_edits(&docx, Word, &[with_part(part)]).unwrap_err(), OfficeTextEditError::PartRejected(part.into()), "{part}");
        }
        assert!(matches!(read_office_paragraph_text(&docx, Word, "word/styles.xml", 0), Err(OfficeTextEditError::PartRejected(_))));
        let pptx = build_pptx(&slide_xml(&text_shape("<a:p><a:r><a:t>a</a:t></a:r></a:p>")));
        for part in ["ppt/slideLayouts/slideLayout1.xml", "ppt/slides/slide2.xml", "ppt/slides/_rels/slide1.xml.rels", "ppt/slides/sub/slide1.xml"] {
            let e = OfficeTextEdit { part: part.into(), at: 1, was: "a".into(), text: "b".into() };
            assert_eq!(apply_office_text_edits(&pptx, Drawing, &[e]).unwrap_err(), OfficeTextEditError::PartRejected(part.into()), "{part}");
        }
        assert_eq!(apply_office_text_edits(&docx, Word, &[]).unwrap_err(), OfficeTextEditError::NoEdits);
        let same = OfficeTextEdit { text: ok.was.clone(), ..ok.clone() };
        assert_eq!(apply_office_text_edits(&docx, Word, &[same]).unwrap_err(), OfficeTextEditError::NoEdits);
        assert_eq!(apply_office_text_edits(&docx, Word, &vec![ok.clone(); OFFICE_TEXT_EDITS_MAX + 1]).unwrap_err(), OfficeTextEditError::TooManyEdits(OFFICE_TEXT_EDITS_MAX + 1));
        let ctrl = OfficeTextEdit { text: "a\u{7}".into(), ..ok.clone() };
        assert!(matches!(apply_office_text_edits(&docx, Word, &[ctrl]), Err(OfficeTextEditError::Input { error: OfficeTextInputError::ControlChar, .. })));
        let long = OfficeTextEdit { text: "a".repeat(OFFICE_PARAGRAPH_TEXT_MAX + 1), ..ok.clone() };
        assert!(matches!(apply_office_text_edits(&docx, Word, &[long]), Err(OfficeTextEditError::Input { error: OfficeTextInputError::TooLong, .. })));
        let stale = OfficeTextEdit { was: "nope".into(), ..ok.clone() };
        assert!(matches!(apply_office_text_edits(&docx, Word, &[stale]), Err(OfficeTextEditError::Text { error: OoxmlTextError::Stale { .. }, .. })));
        let missing = OfficeTextEdit { at: ok.at + 2, ..ok };
        assert!(matches!(apply_office_text_edits(&docx, Word, &[missing]), Err(OfficeTextEditError::Text { error: OoxmlTextError::Stale { .. }, .. })));
    }

    #[test]
    fn verification_rejects_bad_results() {
        let original = build_docx(DOCX_BODY);
        let outcome = apply_office_text_edits(&original, Word, &[edit_of(&original, Word, "word/document.xml", 0, "FIRST")]).unwrap();
        let tampered = |document: String| rebuild_ooxml_zip(&original, &HashMap::from([("word/document.xml".to_string(), document.into_bytes())]), &[]).unwrap();
        // (a) 다른 문단이 바뀐 결과물
        let other = tampered(word_document(r#"<w:p><w:r><w:t>FIRST</w:t></w:r></w:p><w:p><w:r><w:t>changed</w:t></w:r></w:p>"#));
        assert!(verify_office_text_outcome(&original, &other, Word, &outcome).unwrap_err().contains("paragraph #1"));
        // (b) 문단 수가 달라진 결과물
        let more = tampered(word_document(r#"<w:p><w:r><w:t>FIRST</w:t></w:r></w:p><w:p><w:r><w:t>second</w:t></w:r></w:p><w:p/>"#));
        assert!(verify_office_text_outcome(&original, &more, Word, &outcome).unwrap_err().contains("paragraph count"));
        // (c) 깨진 XML
        let broken = tampered(word_document(DOCX_BODY).replace("</w:body>", ""));
        assert!(verify_office_text_outcome(&original, &broken, Word, &outcome).is_err());
        // (d) 항목이 빠진 zip
        let dropped = rebuild_ooxml_zip(&outcome.bytes, &HashMap::new(), &["word/styles.xml".to_string()]).unwrap();
        assert!(verify_office_text_outcome(&original, &dropped, Word, &outcome).unwrap_err().contains("zip entries differ"));
        // 고치지 않은 항목의 내용이 바뀐 결과물
        let restyled = rebuild_ooxml_zip(&outcome.bytes, &HashMap::from([("word/styles.xml".to_string(), b"<w:styles/>".to_vec())]), &[]).unwrap();
        assert!(verify_office_text_outcome(&original, &restyled, Word, &outcome).unwrap_err().contains("word/styles.xml"));
        // 리더가 못 읽는 결과물(본문이 없는 zip 은 항목 목록에서 걸리므로 리더 단계는 본문 루트를 바꿔 본다)
        assert!(verify_office_text_outcome(&original, &outcome.bytes, Word, &outcome).is_ok());
        let entries_only = zip_entries(&[("a.xml", b"<a/>", false)]);
        assert!(verify_office_text_outcome(&entries_only, &entries_only, Word, &OfficeTextEditOutcome { bytes: Vec::new(), parts: Vec::new() })
            .unwrap_err()
            .starts_with("reader:"));
    }

    fn collect_ats(v: &serde_json::Value, out: &mut Vec<u64>) {
        match v {
            serde_json::Value::Object(map) => {
                for (k, v) in map {
                    match (k.as_str(), v.as_u64()) {
                        ("at", Some(at)) => out.push(at),
                        _ => collect_ats(v, out),
                    }
                }
            }
            serde_json::Value::Array(items) => items.iter().for_each(|v| collect_ats(v, out)),
            _ => {}
        }
    }

    /// 리더가 싣는 `at` 이 모두 이 모듈이 찾는 문단 주소인가 — 같은 정의를 양쪽이 따로 구현하므로 어긋나면 편집이 거절된다.
    #[test]
    fn reader_paragraph_addresses_are_found_here() {
        let body = format!("{OPAQUE_MIX}<w:tbl><w:tr><w:tc><w:p><w:r><w:t>cell</w:t></w:r></w:p></w:tc></w:tr></w:tbl><w:p/><w:p><w:r><w:t>a</w:t><w:br w:type=\"page\"/><w:t>b</w:t></w:r></w:p>");
        let docx = build_docx(&body);
        let view = serde_json::to_value(read_docx(&docx).unwrap()).unwrap();
        let mut ats = Vec::new();
        collect_ats(&view["blocks"], &mut ats);
        assert!(!ats.is_empty(), "리더가 at 을 싣지 않는다: {view}");
        let found: Vec<u64> = ooxml_paragraph_texts(&part_of(&docx, "word/document.xml"), Word).unwrap().into_iter().map(|(at, _)| at).collect();
        assert!(ats.iter().all(|at| found.contains(at)), "docx 리더 {ats:?} ⊄ {found:?}");

        let paras = r#"<a:p><a:r><a:t>one</a:t></a:r><a:br/><a:r><a:t>two</a:t></a:r></a:p><a:p><a:endParaRPr/></a:p>"#;
        let table = r#"<p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id="3" name="T"/><p:cNvGraphicFramePr/><p:nvPr/></p:nvGraphicFramePr><p:xfrm><a:off x="0" y="0"/><a:ext cx="914400" cy="914400"/></p:xfrm><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/table"><a:tbl><a:tblGrid><a:gridCol w="914400"/></a:tblGrid><a:tr h="370840"><a:tc><a:txBody><a:bodyPr/><a:p><a:r><a:t>cell</a:t></a:r></a:p></a:txBody></a:tc></a:tr></a:tbl></a:graphicData></a:graphic></p:graphicFrame>"#;
        let pptx = build_pptx(&slide_xml(&format!("{}{table}", text_shape(paras))));
        let view = serde_json::to_value(read_pptx(Cursor::new(&pptx)).unwrap()).unwrap();
        let mut ats = Vec::new();
        collect_ats(&view["slides"], &mut ats);
        assert!(!ats.is_empty(), "리더가 at 을 싣지 않는다: {view}");
        let found: Vec<u64> = ooxml_paragraph_texts(&part_of(&pptx, "ppt/slides/slide1.xml"), Drawing).unwrap().into_iter().map(|(at, _)| at).collect();
        assert!(ats.iter().all(|at| found.contains(at)), "pptx 리더 {ats:?} ⊄ {found:?}");
    }
}
