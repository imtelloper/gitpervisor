//! OOXML 패키지(zip + rels + XML) 공용 부품 — xlsx · docx(다음은 pptx)가 같이 쓴다.
//! zip 은 믿을 수 없는 입력이라 항목 이름을 경로로 쓰지 않고(메모리에서만 읽는다) 풀린 크기를 항목마다 끊는다.

use std::io::{Cursor, Read, Seek};

use quick_xml::events::{BytesStart, Event};
use quick_xml::Reader;
use zip::result::ZipError;
use zip::ZipArchive;

/// zip 항목 하나의 풀린 크기 상한 — 압축 폭탄(작은 파일이 수 GB 로 풀림) 방어.
const OOXML_ENTRY_MAX: u64 = 256 * 1024 * 1024;

/// 실패 사유. 사용자 문구는 커맨드가 경로를 붙여 만든다 — 여기 문자열은 어느 부분이 왜 깨졌는지의 기술 상세다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OoxmlReadError {
    /// zip 이 아니다 — 암호가 걸린 문서(OLE 컨테이너)나 확장자만 OOXML 인 파일.
    NotZip(String),
    Broken(String),
    /// OLE 복합 문서 — 암호로 보호된 OOXML 이거나 구형 이진 형식(.xls · .doc · .ppt). 일반 "zip 아님" 대신 따로 알린다.
    OleCompound,
}

const OLE_MAGIC: [u8; 8] = [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];

pub(super) type PartResult<T> = Result<T, String>;

pub(super) type OoxmlPackage<'a> = ZipArchive<Cursor<&'a [u8]>>;

pub(super) fn open_package(bytes: &[u8]) -> Result<OoxmlPackage<'_>, OoxmlReadError> {
    open_package_reader(Cursor::new(bytes))
}

/// 파일을 통째로 올리지 않고 연다 — pptx 는 그림 때문에 수백 MB 라 `File` 을 그대로 넘긴다.
pub(super) fn open_package_reader<R: Read + Seek>(mut reader: R) -> Result<ZipArchive<R>, OoxmlReadError> {
    let mut head = Vec::with_capacity(8);
    let io = |e: std::io::Error| OoxmlReadError::NotZip(e.to_string());
    (&mut reader).take(8).read_to_end(&mut head).map_err(io)?;
    if head == OLE_MAGIC {
        return Err(OoxmlReadError::OleCompound);
    }
    reader.rewind().map_err(io)?;
    ZipArchive::new(reader).map_err(|e| OoxmlReadError::NotZip(e.to_string()))
}

// ───────────────────────── zip ─────────────────────────

/// (내용, 256MB 에서 끊겼는가). 없는 항목은 None.
pub(super) fn read_part<R: Read + Seek>(zip: &mut ZipArchive<R>, name: &str) -> Result<Option<(Vec<u8>, bool)>, OoxmlReadError> {
    read_part_capped(zip, name, OOXML_ENTRY_MAX)
}

/// (내용, `max` 에서 끊겼는가). 없는 항목은 None.
pub(super) fn read_part_capped<R: Read + Seek>(
    zip: &mut ZipArchive<R>,
    name: &str,
    max: u64,
) -> Result<Option<(Vec<u8>, bool)>, OoxmlReadError> {
    let entry = match zip.by_name(name) {
        Ok(entry) => entry,
        Err(ZipError::FileNotFound) => return Ok(None),
        Err(e) => return Err(OoxmlReadError::Broken(format!("{name}: {e}"))),
    };
    let mut buf = Vec::new();
    entry.take(max + 1).read_to_end(&mut buf).map_err(|e| OoxmlReadError::Broken(format!("{name}: {e}")))?;
    let cut = buf.len() as u64 > max;
    buf.truncate(max as usize);
    Ok(Some((buf, cut)))
}

/// 끊기면 읽을 수 없는 부분(목록·공유 문자열·본문이 반쪽이면 엉뚱한 글자를 가리킨다)은 상한을 넘으면 실패다.
pub(super) fn read_required_part<R: Read + Seek>(zip: &mut ZipArchive<R>, name: &str) -> Result<Vec<u8>, OoxmlReadError> {
    match read_part(zip, name)? {
        Some((_, true)) => Err(OoxmlReadError::Broken(format!("{name}: uncompressed size exceeds 256MB"))),
        Some((xml, false)) => Ok(xml),
        None => Err(OoxmlReadError::Broken(format!("{name}: missing"))),
    }
}

/// rels 의 Target(`worksheets/sheet1.xml` · `/xl/worksheets/sheet1.xml` · `../x.xml`) → zip 항목 이름.
pub(super) fn resolve_part(base_dir: &str, target: &str) -> String {
    let joined = match target.strip_prefix('/') {
        Some(absolute) => absolute.to_string(),
        None => format!("{base_dir}{target}"),
    };
    let mut parts: Vec<&str> = Vec::new();
    for seg in joined.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            _ => parts.push(seg),
        }
    }
    parts.join("/")
}

// ───────────────────────── XML 도우미 ─────────────────────────

pub(super) fn xml_reader(xml: &[u8]) -> Reader<&[u8]> {
    Reader::from_reader(xml)
}

/// 요소의 속성을 (로컬 이름, 값)으로 — `r:id` 는 "id", `xml:space` 는 "space".
pub(super) fn attrs(e: &BytesStart) -> PartResult<Vec<(String, String)>> {
    let mut out = Vec::new();
    for attr in e.attributes() {
        let attr = attr.map_err(|e| e.to_string())?;
        let key = String::from_utf8_lossy(attr.key.local_name().as_ref()).into_owned();
        let value = attr.unescape_value().map_err(|e| e.to_string())?.into_owned();
        out.push((key, value));
    }
    Ok(out)
}

pub(super) fn attr<'a>(attrs: &'a [(String, String)], key: &str) -> Option<&'a str> {
    attrs.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
}

pub(super) fn local(e: &BytesStart) -> Vec<u8> {
    e.local_name().as_ref().to_vec()
}

/// 여는 태그 바로 뒤에서 불러 같은 요소가 닫힐 때까지의 글자를 모은다.
pub(super) fn read_text(reader: &mut Reader<&[u8]>) -> PartResult<String> {
    let mut out = String::new();
    let mut depth = 1;
    loop {
        match reader.read_event().map_err(|e| e.to_string())? {
            Event::Start(_) => depth += 1,
            Event::End(_) => {
                depth -= 1;
                if depth == 0 {
                    return Ok(out);
                }
            }
            Event::Text(t) => out.push_str(&t.unescape().map_err(|e| e.to_string())?),
            Event::CData(t) => out.push_str(&String::from_utf8_lossy(&t.into_inner())),
            Event::Eof => return Err("unexpected end of XML".into()),
            _ => {}
        }
    }
}

pub(super) fn parse_f64(s: &str, what: &str) -> PartResult<f64> {
    s.trim().parse().map_err(|_| format!("invalid {what} '{s}'"))
}

pub(super) fn parse_u32(s: &str, what: &str) -> PartResult<u32> {
    s.trim().parse().map_err(|_| format!("invalid {what} '{s}'"))
}

pub(super) struct Rel {
    pub id: String,
    pub target: String,
    pub rel_type: String,
    /// TargetMode="External"(하이퍼링크 주소 등) — 패키지 안 부분이 아니다.
    pub external: bool,
}

pub(super) fn parse_rels(xml: &[u8]) -> PartResult<Vec<Rel>> {
    let mut reader = xml_reader(xml);
    let mut out = Vec::new();
    loop {
        match reader.read_event().map_err(|e| e.to_string())? {
            Event::Start(e) | Event::Empty(e) if e.local_name().as_ref() == b"Relationship" => {
                let a = attrs(&e)?;
                out.push(Rel {
                    id: attr(&a, "Id").unwrap_or("").to_string(),
                    target: attr(&a, "Target").unwrap_or("").to_string(),
                    rel_type: attr(&a, "Type").unwrap_or("").to_string(),
                    external: attr(&a, "TargetMode") == Some("External"),
                });
            }
            Event::Eof => return Ok(out),
            _ => {}
        }
    }
}

// ───────────────────────── 작은 XML 트리 ─────────────────────────

/// 깊이 상한 — 트리를 재귀로 훑는 쪽(그룹 도형 등)이 악성 파일에서 스택을 다 쓰지 않게 여기서 끊는다.
const OOXML_TREE_DEPTH_MAX: usize = 256;

/// 상속을 여러 부품(슬라이드 · 레이아웃 · 마스터)에 걸쳐 오가며 찾아야 하는 pptx 용. 이름은 로컬 이름(`p:sp` → "sp").
#[derive(Debug, Clone, Default)]
pub(super) struct OoxmlNode {
    pub name: String,
    /// 속성 이름은 접두사까지(`r:id`) — `p:sldId` 처럼 `id` 와 `r:id` 를 둘 다 가진 요소가 있다.
    pub attrs: Vec<(String, String)>,
    pub children: Vec<OoxmlNode>,
    /// 바로 안의 글자(자식 요소 사이의 공백 포함) — `a:t` 처럼 글자만 담는 요소에서만 뜻이 있다.
    pub text: String,
    /// 부품 XML 에서 이 요소의 시작 태그를 읽은 직후의 `buffer_position()` — 글자 고치기가 문단을 찾는 주소(`at`)다.
    pub pos: u64,
}

impl OoxmlNode {
    /// 로컬 이름으로 찾되 접두사 없는 것을 먼저.
    pub(super) fn attr(&self, key: &str) -> Option<&str> {
        attr(&self.attrs, key).or_else(|| self.rel_attr(key))
    }

    /// 접두사가 붙은 속성만(`r:embed` · `r:id`) — 관계 id 는 이것으로 찾는다.
    pub(super) fn rel_attr(&self, key: &str) -> Option<&str> {
        self.attrs.iter().find(|(k, _)| k.split_once(':').is_some_and(|(_, l)| l == key)).map(|(_, v)| v.as_str())
    }

    pub(super) fn child(&self, name: &str) -> Option<&OoxmlNode> {
        self.children.iter().find(|c| c.name == name)
    }

    pub(super) fn children_named<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a OoxmlNode> + 'a {
        self.children.iter().filter(move |c| c.name == name)
    }

    /// `node.path(&["cSld", "spTree"])` — 이름을 따라 첫 자식으로 내려간다.
    pub(super) fn path(&self, names: &[&str]) -> Option<&OoxmlNode> {
        names.iter().try_fold(self, |node, name| node.child(name))
    }
}

/// 문서 요소(루트)를 돌려준다.
pub(super) fn parse_ooxml_tree(xml: &[u8]) -> PartResult<OoxmlNode> {
    build_ooxml_tree(&mut xml_reader(xml), Vec::new())
}

/// 방금 읽은 여는 태그 `start` 의 하위 트리 — 스트리밍으로 읽는 docx 본문 한가운데서 한 요소(수식)만 트리로 받는다.
pub(super) fn read_ooxml_subtree(reader: &mut Reader<&[u8]>, start: &BytesStart) -> PartResult<OoxmlNode> {
    let pos = reader.buffer_position();
    build_ooxml_tree(reader, vec![ooxml_node_open(start, pos)?])
}

fn ooxml_node_open(e: &BytesStart, pos: u64) -> PartResult<OoxmlNode> {
    let mut qualified = Vec::new();
    for a in e.attributes() {
        let a = a.map_err(|e| e.to_string())?;
        let key = String::from_utf8_lossy(a.key.as_ref()).into_owned();
        qualified.push((key, a.unescape_value().map_err(|e| e.to_string())?.into_owned()));
    }
    Ok(OoxmlNode { name: String::from_utf8_lossy(&local(e)).into_owned(), attrs: qualified, pos, ..Default::default() })
}

fn build_ooxml_tree(reader: &mut Reader<&[u8]>, mut stack: Vec<OoxmlNode>) -> PartResult<OoxmlNode> {
    loop {
        match reader.read_event().map_err(|e| e.to_string())? {
            Event::Start(e) => {
                if stack.len() >= OOXML_TREE_DEPTH_MAX {
                    return Err("XML nested too deeply".into());
                }
                stack.push(ooxml_node_open(&e, reader.buffer_position())?);
            }
            Event::Empty(e) => {
                let node = ooxml_node_open(&e, reader.buffer_position())?;
                match stack.last_mut() {
                    Some(parent) => parent.children.push(node),
                    None => return Ok(node),
                }
            }
            Event::End(_) => {
                let node = stack.pop().ok_or("unbalanced XML end tag")?;
                match stack.last_mut() {
                    Some(parent) => parent.children.push(node),
                    None => return Ok(node),
                }
            }
            Event::Text(t) => {
                if let Some(node) = stack.last_mut() {
                    node.text.push_str(&t.unescape().map_err(|e| e.to_string())?);
                }
            }
            Event::CData(t) => {
                if let Some(node) = stack.last_mut() {
                    node.text.push_str(&String::from_utf8_lossy(&t.into_inner()));
                }
            }
            Event::Eof => return Err("unexpected end of XML".into()),
            _ => {}
        }
    }
}
