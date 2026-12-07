//! pptx(zip 안의 PresentationML) → 화면용 슬라이드 모델 `PptxView`. 설계 DOCS/office-viewer-design.md 「③ PowerPoint 보기」.
//! 그림은 응답에 싣지 않고 zip 부품 경로만 준다 — 화면이 보이는 슬라이드의 그림만 `read_office_media` 로 따로 가져간다.
//! 테마 · 색 · 채우기는 pptx_theme.rs, 글상자는 pptx_text.rs, 표는 pptx_table.rs.

use std::collections::{BTreeMap, HashMap};
use std::io::{Read, Seek};
use std::rc::Rc;

use serde::Serialize;
use zip::ZipArchive;

use super::ooxml_chart::{parse_office_chart, OfficeChart, OfficeChartKind};
use super::ooxml_package::{
    open_package_reader, parse_ooxml_tree, parse_rels, read_part, read_part_capped, read_required_part, resolve_part, OoxmlNode,
    OoxmlReadError, PartResult, Rel,
};
use super::pptx_geom::{custom_geom_path, place_in_groups, GroupLevel, PlacedBox};
use super::pptx_table::{build_table, PptxTableRow};
use super::pptx_text::{build_text_body, PptxRun, PptxTextBody, RunStyle, TextEnv};
use super::pptx_theme::{
    color_in, emu_px, fill_in, flag_attr, num_attr, parse_pptx_theme, pct_attr, resolve_color, round2, style_fill, ClrMap, ColorCtx,
    LineSpec, PartRels, PptxFill, PptxLine, PptxTheme,
};

#[derive(Debug, Clone, Copy)]
pub struct PptxLimits {
    pub slides: usize,
    /// 모든 슬라이드의 도형 합계.
    pub shapes: usize,
}

pub const PPTX_LIMITS: PptxLimits = PptxLimits { slides: 1_000, shapes: 50_000 };

/// `office_read_media` 한 장의 상한.
pub const OFFICE_MEDIA_MAX: u64 = 64 * 1024 * 1024;

/// 화면이 그림을 가져갈 수 있는 zip 폴더 — pptx · xlsx · docx.
const MEDIA_PREFIXES: [&str; 3] = ["ppt/media/", "xl/media/", "word/media/"];

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PptxView {
    pub width: f64,
    pub height: f64,
    pub slides: Vec<PptxSlide>,
    pub truncated: bool,
    /// 리더는 늘 None — 작업 트리 파일이면 커맨드가 채운다.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file_stamp: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PptxSlide {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bg: Option<PptxFill>,
    pub shapes: Vec<PptxShape>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hidden: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    /// zip 부품 경로(`ppt/slides/slide3.xml`) — 문단 `at` 의 기준.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub part: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct PptxShape {
    #[serde(flatten)]
    pub frame: PptxFrame,
    #[serde(flatten)]
    pub body: PptxShapeBody,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PptxFrame {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rot: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub flip_h: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub flip_v: Option<bool>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum PptxShapeBody {
    Shape {
        geom: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        fill: Option<PptxFill>,
        #[serde(skip_serializing_if = "Option::is_none")]
        line: Option<PptxLine>,
        #[serde(skip_serializing_if = "Option::is_none")]
        text: Option<PptxTextBody>,
        /// `geom: "custom"` 일 때 도형 상자 (0,0)~(w,h) 좌표의 SVG path. 못 풀면(가이드 참조) 없다.
        #[serde(skip_serializing_if = "Option::is_none")]
        path: Option<String>,
        /// `a:avLst` 의 조정값(이름 → "val N" 의 N 그대로).
        #[serde(skip_serializing_if = "Option::is_none")]
        adj: Option<BTreeMap<String, f64>>,
        #[serde(skip_serializing_if = "Option::is_none")]
        shadow: Option<PptxShadow>,
    },
    Pic {
        part: String,
        mime: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        crop: Option<PptxCrop>,
        #[serde(skip_serializing_if = "Option::is_none")]
        shadow: Option<PptxShadow>,
        /// 동영상 · 소리 — 그림은 포스터, 재생은 못 한다.
        #[serde(skip_serializing_if = "Option::is_none")]
        media: Option<PptxMediaKind>,
    },
    #[serde(rename_all = "camelCase")]
    Table { col_widths: Vec<f64>, rows: Vec<PptxTableRow> },
    Chart { chart: OfficeChart },
    Placeholder { kind: PptxPlaceholderKind },
}

/// `a:outerShdw` → px.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct PptxShadow {
    pub dx: f64,
    pub dy: f64,
    pub blur: f64,
    pub color: String,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum PptxMediaKind {
    Video,
    Audio,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct PptxCrop {
    pub l: f64,
    pub t: f64,
    pub r: f64,
    pub b: f64,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum PptxPlaceholderKind {
    Chart,
    Diagram,
    Ole,
    Media,
    Other,
}

// ───────────────────────── 그림 부품 ─────────────────────────

#[derive(Debug, Clone, PartialEq)]
pub enum OfficeMediaError {
    /// 그림 폴더 밖이거나 `..` · `\` 가 든 경로 — 화면이 준 값이라 믿지 않는다.
    BadPart,
    TooLarge,
    Read(OoxmlReadError),
}

/// 보안 경계: 화면이 보낸 `part` 로는 `ppt/media/` · `xl/media/` · `word/media/` 아래만 읽는다.
pub fn office_media_part_ok(part: &str) -> bool {
    MEDIA_PREFIXES.iter().any(|p| part.len() > p.len() && part.starts_with(p)) && !part.contains("..") && !part.contains('\\')
}

pub fn read_office_media<R: Read + Seek>(reader: R, part: &str) -> Result<Vec<u8>, OfficeMediaError> {
    if !office_media_part_ok(part) {
        return Err(OfficeMediaError::BadPart);
    }
    let mut zip = open_package_reader(reader).map_err(OfficeMediaError::Read)?;
    match read_part_capped(&mut zip, part, OFFICE_MEDIA_MAX).map_err(OfficeMediaError::Read)? {
        Some((bytes, false)) => Ok(bytes),
        Some((_, true)) => Err(OfficeMediaError::TooLarge),
        None => Err(OfficeMediaError::Read(OoxmlReadError::Broken(format!("{part}: missing")))),
    }
}

// ───────────────────────── 부품 읽기 ─────────────────────────

fn broken(part: &str, e: String) -> OoxmlReadError {
    OoxmlReadError::Broken(format!("{part}: {e}"))
}

/// zip 부품 하나 + 그 rels.
struct Part {
    name: String,
    dir: String,
    tree: OoxmlNode,
    rels: Vec<Rel>,
}

impl Part {
    fn rels(&self) -> PartRels<'_> {
        PartRels { dir: &self.dir, rels: &self.rels }
    }

    /// rels 에서 Type 이 `…/slideLayout` 처럼 끝나는 첫 내부 부품.
    fn rel_target(&self, type_suffix: &str) -> Option<String> {
        self.rels.iter().find(|r| !r.external && r.rel_type.ends_with(type_suffix)).map(|r| resolve_part(&self.dir, &r.target))
    }

    fn sp_tree(&self) -> Option<&OoxmlNode> {
        self.tree.path(&["cSld", "spTree"])
    }
}

fn load_part<R: Read + Seek>(zip: &mut ZipArchive<R>, name: &str) -> Result<Part, OoxmlReadError> {
    let xml = read_required_part(zip, name)?;
    let tree = parse_ooxml_tree(&xml).map_err(|e| broken(name, e))?;
    let (dir, file) = match name.rfind('/') {
        Some(i) => (&name[..=i], &name[i + 1..]),
        None => ("", name),
    };
    let rels_name = format!("{dir}_rels/{file}.rels");
    let rels = match read_part(zip, &rels_name)? {
        None => Vec::new(),
        Some((_, true)) => return Err(broken(&rels_name, "uncompressed size exceeds 256MB".into())),
        Some((xml, false)) => parse_rels(&xml).map_err(|e| broken(&rels_name, e))?,
    };
    Ok(Part { name: name.to_string(), dir: dir.to_string(), tree, rels })
}

struct Master {
    part: Part,
    theme: PptxTheme,
    clr_map: ClrMap,
}

struct Layout {
    part: Part,
    master: Rc<Master>,
}

/// 레이아웃 · 마스터는 여러 슬라이드가 같이 쓰므로 한 번만 읽는다.
#[derive(Default)]
struct PartCache {
    layouts: HashMap<String, Rc<Layout>>,
    masters: HashMap<String, Rc<Master>>,
}

impl PartCache {
    fn master<R: Read + Seek>(&mut self, zip: &mut ZipArchive<R>, name: &str) -> Result<Rc<Master>, OoxmlReadError> {
        if let Some(m) = self.masters.get(name) {
            return Ok(m.clone());
        }
        let part = load_part(zip, name)?;
        let theme = match part.rel_target("/theme") {
            Some(theme_name) => {
                let xml = read_required_part(zip, &theme_name)?;
                parse_pptx_theme(&xml).map_err(|e| broken(&theme_name, e))?
            }
            None => PptxTheme::default(),
        };
        let clr_map = part.tree.child("clrMap").map(ClrMap::from_node).unwrap_or_default();
        let master = Rc::new(Master { part, theme, clr_map });
        self.masters.insert(name.to_string(), master.clone());
        Ok(master)
    }

    fn layout<R: Read + Seek>(&mut self, zip: &mut ZipArchive<R>, name: &str) -> Result<Rc<Layout>, OoxmlReadError> {
        if let Some(l) = self.layouts.get(name) {
            return Ok(l.clone());
        }
        let part = load_part(zip, name)?;
        let master_name = part.rel_target("/slideMaster").ok_or_else(|| broken(name, "no slideMaster relationship".into()))?;
        let master = self.master(zip, &master_name)?;
        let layout = Rc::new(Layout { part, master });
        self.layouts.insert(name.to_string(), layout.clone());
        Ok(layout)
    }
}

// ───────────────────────── 읽기 ─────────────────────────

pub fn read_pptx<R: Read + Seek>(reader: R) -> Result<PptxView, OoxmlReadError> {
    read_pptx_limited(reader, PPTX_LIMITS)
}

pub(crate) fn read_pptx_limited<R: Read + Seek>(reader: R, limits: PptxLimits) -> Result<PptxView, OoxmlReadError> {
    let mut zip = open_package_reader(reader)?;
    let pres = load_part(&mut zip, "ppt/presentation.xml")?;
    let (width, height) = match pres.tree.child("sldSz") {
        Some(sz) => {
            let dim = |k: &str| num_attr(sz, k).map_err(|e| broken(&pres.name, e));
            (emu_px(dim("cx")?.unwrap_or(9_144_000.0)), emu_px(dim("cy")?.unwrap_or(6_858_000.0)))
        }
        None => (960.0, 720.0),
    };
    let table_styles = match pres.rel_target("/tableStyles") {
        Some(name) => match read_part(&mut zip, &name)? {
            Some((xml, false)) => Some(parse_ooxml_tree(&xml).map_err(|e| broken(&name, e))?),
            Some((_, true)) => return Err(broken(&name, "uncompressed size exceeds 256MB".into())),
            None => None,
        },
        None => None,
    };
    let deck = Deck { default_text_style: pres.tree.child("defaultTextStyle"), table_styles: table_styles.as_ref() };

    let slide_ids: Vec<&OoxmlNode> = pres.tree.child("sldIdLst").map(|l| l.children_named("sldId").collect()).unwrap_or_default();
    let mut truncated = slide_ids.len() > limits.slides;
    let mut cache = PartCache::default();
    let mut sink = ShapeSink { left: limits.shapes, truncated: false };
    let mut slides = Vec::new();
    for (i, sld_id) in slide_ids.iter().take(limits.slides).enumerate() {
        let rid = sld_id.rel_attr("id").unwrap_or("");
        let rel = pres
            .rels
            .iter()
            .find(|r| r.id == rid && !r.external)
            .ok_or_else(|| broken(&pres.name, format!("slide relationship {rid} missing")))?;
        let slide_name = resolve_part(&pres.dir, &rel.target);
        slides.push(read_slide(&mut zip, &mut cache, &deck, &slide_name, i + 1, &mut sink)?);
        if sink.truncated {
            truncated = true;
            break;
        }
    }
    Ok(PptxView { width, height, slides, truncated, file_stamp: None })
}

struct Deck<'a> {
    default_text_style: Option<&'a OoxmlNode>,
    table_styles: Option<&'a OoxmlNode>,
}

struct ShapeSink {
    left: usize,
    truncated: bool,
}

impl ShapeSink {
    fn push(&mut self, shapes: &mut Vec<PptxShape>, shape: PptxShape) {
        if self.left == 0 {
            self.truncated = true;
            return;
        }
        self.left -= 1;
        shapes.push(shape);
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Origin {
    Master,
    Layout,
    Slide,
}

/// 한 슬라이드를 그리는 동안 변하지 않는 것.
struct Scene<'a> {
    deck: &'a Deck<'a>,
    slide: &'a Part,
    layout: &'a Part,
    master: &'a Master,
    ctx: ColorCtx<'a>,
    slide_num: usize,
    extras: &'a FrameExtras,
}

impl Scene<'_> {
    /// 도형이 슬라이드 부품 자체에 적혀 있는가 — 레이아웃 · 마스터 · SmartArt 그리기 부품은 다른 `Part` 다.
    fn is_slide(&self, part: &Part) -> bool {
        std::ptr::eq(part, self.slide)
    }
}

/// 그래픽 프레임이 가리키는 다른 부품 — walk_shapes 는 zip 을 못 보므로 슬라이드마다 미리 읽어 둔다.
enum FrameExtra {
    Chart(OfficeChart),
    /// SmartArt 의 그리기 부품(`dsp:drawing`).
    Diagram(Part),
}

/// (프레임이 든 부품 이름, rId) → 읽은 부품. 차트는 `c:chart r:id`, SmartArt 는 `dgm:relIds r:dm`.
type FrameExtras = HashMap<(String, String), FrameExtra>;

fn chart_rid(data: &OoxmlNode) -> Option<&str> {
    find_element(data, "chart").and_then(|c| c.rel_attr("id"))
}

fn diagram_rid(data: &OoxmlNode) -> Option<&str> {
    find_element(data, "relIds").and_then(|c| c.rel_attr("dm"))
}

fn internal_target(part: &Part, rid: &str) -> Option<String> {
    part.rels.iter().find(|r| r.id == rid && !r.external).map(|r| resolve_part(&part.dir, &r.target))
}

fn load_frame_extras<R: Read + Seek>(
    zip: &mut ZipArchive<R>,
    part: &Part,
    ctx: &ColorCtx,
    extras: &mut FrameExtras,
) -> Result<(), OoxmlReadError> {
    let mut frames = Vec::new();
    if let Some(tree) = part.sp_tree() {
        collect_graphic_data(tree, &mut frames);
    }
    for data in frames {
        if let Some(rid) = chart_rid(data) {
            let Some(name) = internal_target(part, rid) else { continue };
            let xml = match read_part(zip, &name)? {
                Some((xml, false)) => xml,
                Some((_, true)) => return Err(broken(&name, "uncompressed size exceeds 256MB".into())),
                None => continue, // 차트 부품이 없으면 지금처럼 자리 표시
            };
            // 색 하나가 깨져도 값은 읽을 수 있다 — 그 계열은 팔레트 색으로 그린다.
            let colors = |el: &OoxmlNode| resolve_color(el, ctx).ok().flatten().map(|c| c.css());
            let chart = parse_office_chart(&xml, &colors, ctx.theme.accent_palette()).map_err(|e| broken(&name, e))?;
            extras.insert((part.name.clone(), rid.to_string()), FrameExtra::Chart(chart));
        } else if let Some(rid) = diagram_rid(data) {
            let Some(data_name) = internal_target(part, rid) else { continue };
            let xml = match read_part(zip, &data_name)? {
                Some((xml, false)) => xml,
                Some((_, true)) => return Err(broken(&data_name, "uncompressed size exceeds 256MB".into())),
                None => continue,
            };
            let data_tree = parse_ooxml_tree(&xml).map_err(|e| broken(&data_name, e))?;
            // 그리기 부품은 데이터 부품이 아니라 슬라이드 rels 에 걸려 있다.
            let drawing = find_element(&data_tree, "dataModelExt").and_then(|e| e.attr("relId")).and_then(|id| internal_target(part, id));
            let Some(drawing) = drawing.filter(|n| zip.index_for_name(n).is_some()) else { continue };
            extras.insert((part.name.clone(), rid.to_string()), FrameExtra::Diagram(load_part(zip, &drawing)?));
        }
    }
    Ok(())
}

fn collect_graphic_data<'a>(node: &'a OoxmlNode, out: &mut Vec<&'a OoxmlNode>) {
    for c in &node.children {
        if c.name == "graphicData" {
            out.push(c);
        } else {
            collect_graphic_data(c, out);
        }
    }
}

fn read_slide<R: Read + Seek>(
    zip: &mut ZipArchive<R>,
    cache: &mut PartCache,
    deck: &Deck,
    slide_name: &str,
    slide_num: usize,
    sink: &mut ShapeSink,
) -> Result<PptxSlide, OoxmlReadError> {
    let slide = load_part(zip, slide_name)?;
    let layout_name = slide.rel_target("/slideLayout").ok_or_else(|| broken(slide_name, "no slideLayout relationship".into()))?;
    let layout = cache.layout(zip, &layout_name)?;
    let master = layout.master.clone();
    let override_map = |p: &Part| p.tree.path(&["clrMapOvr", "overrideClrMapping"]).map(ClrMap::from_node);
    let clr_map = override_map(&slide).or_else(|| override_map(&layout.part)).unwrap_or_else(|| master.clr_map.clone());
    let notes = match slide.rel_target("/notesSlide") {
        Some(name) => notes_text(&load_part(zip, &name)?),
        None => None,
    };

    let ctx = ColorCtx { theme: &master.theme, clr_map: &clr_map, ph_clr: None };
    let hides = |p: &Part| p.tree.attr("showMasterSp") == Some("0");
    let mut layers: Vec<(Origin, &Part)> = Vec::new();
    if !hides(&slide) {
        if !hides(&layout.part) {
            layers.push((Origin::Master, &master.part));
        }
        layers.push((Origin::Layout, &layout.part));
    }
    layers.push((Origin::Slide, &slide));
    let mut extras = FrameExtras::new();
    for (_, part) in &layers {
        load_frame_extras(zip, part, &ctx, &mut extras)?;
    }

    let scene = Scene { deck, slide: &slide, layout: &layout.part, master: &master, ctx, slide_num, extras: &extras };
    let bg = slide_background(&scene)?;
    let mut shapes = Vec::new();
    for (origin, part) in layers {
        if let Some(tree) = part.sp_tree() {
            walk_shapes(&scene, origin, part, tree, &[], &mut shapes, sink).map_err(|e| broken(&part.name, e))?;
        }
    }
    Ok(PptxSlide { bg, shapes, hidden: (slide.tree.attr("show") == Some("0")).then_some(true), notes, part: Some(slide.name.clone()) })
}

fn slide_background(scene: &Scene) -> Result<Option<PptxFill>, OoxmlReadError> {
    for part in [scene.slide, scene.layout, &scene.master.part] {
        let Some(bg) = part.tree.path(&["cSld", "bg"]) else { continue };
        let fill = match (bg.child("bgPr"), bg.child("bgRef")) {
            (Some(pr), _) => fill_in(pr, &scene.ctx, part.rels()),
            (None, Some(r)) => style_fill(r, &scene.ctx, part.rels()),
            (None, None) => continue,
        };
        return Ok(fill.map_err(|e| broken(&part.name, e))?.flatten());
    }
    Ok(None)
}

/// 노트 부품의 본문 자리(`type="body"`) 글자만 — 슬라이드 그림 · 번호 자리는 뺀다.
fn notes_text(notes: &Part) -> Option<String> {
    let mut lines: Vec<String> = Vec::new();
    for sp in notes.sp_tree()?.children_named("sp") {
        if placeholder_of(sp).and_then(|ph| ph.attr("type")) != Some("body") {
            continue;
        }
        let Some(tx) = sp.child("txBody") else { continue };
        for p in tx.children_named("p") {
            let mut line = String::new();
            for c in &p.children {
                match c.name.as_str() {
                    "r" | "fld" => line.push_str(c.child("t").map_or("", |t| t.text.as_str())),
                    "br" => line.push('\n'),
                    _ => {}
                }
            }
            lines.push(line);
        }
    }
    let joined = lines.join("\n");
    let trimmed = joined.trim_end();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

// ───────────────────────── 도형 ─────────────────────────

/// `a:xfrm` 의 EMU 값.
#[derive(Debug, Clone, Copy, Default)]
struct Xfrm {
    x: f64,
    y: f64,
    cx: f64,
    cy: f64,
    rot: f64,
    flip_h: bool,
    flip_v: bool,
}

fn read_xfrm(node: &OoxmlNode) -> PartResult<Xfrm> {
    let pair = |name: &str, a: &str, b: &str| -> PartResult<(f64, f64)> {
        Ok(match node.child(name) {
            Some(n) => (num_attr(n, a)?.unwrap_or(0.0), num_attr(n, b)?.unwrap_or(0.0)),
            None => (0.0, 0.0),
        })
    };
    let ((x, y), (cx, cy)) = (pair("off", "x", "y")?, pair("ext", "cx", "cy")?);
    Ok(Xfrm {
        x,
        y,
        cx,
        cy,
        rot: num_attr(node, "rot")?.unwrap_or(0.0) / 60_000.0,
        flip_h: flag_attr(node, "flipH").unwrap_or(false),
        flip_v: flag_attr(node, "flipV").unwrap_or(false),
    })
}

fn xfrm_node(el: &OoxmlNode) -> Option<&OoxmlNode> {
    match el.name.as_str() {
        "graphicFrame" => el.child("xfrm"),
        "grpSp" => el.path(&["grpSpPr", "xfrm"]),
        _ => el.path(&["spPr", "xfrm"]),
    }
}

/// 비율 = ext / chExt, 자식 x = off.x + (x − chOff.x) × 비율. 회전 · 뒤집기는 그룹 상자 중심 기준.
fn group_level(grp: &OoxmlNode) -> PartResult<Option<GroupLevel>> {
    let Some(node) = xfrm_node(grp) else { return Ok(None) };
    let x = read_xfrm(node)?;
    let (ch_x, ch_y) = match node.child("chOff") {
        Some(n) => (num_attr(n, "x")?.unwrap_or(0.0), num_attr(n, "y")?.unwrap_or(0.0)),
        None => (0.0, 0.0),
    };
    let (ch_cx, ch_cy) = match node.child("chExt") {
        Some(n) => (num_attr(n, "cx")?.unwrap_or(0.0), num_attr(n, "cy")?.unwrap_or(0.0)),
        None => (0.0, 0.0),
    };
    let rx = if ch_cx > 0.0 { x.cx / ch_cx } else { 1.0 };
    let ry = if ch_cy > 0.0 { x.cy / ch_cy } else { 1.0 };
    Ok(Some(GroupLevel {
        sx: rx,
        sy: ry,
        tx: x.x - ch_x * rx,
        ty: x.y - ch_y * ry,
        cx: x.x + x.cx / 2.0,
        cy: x.y + x.cy / 2.0,
        rot: x.rot,
        flip_h: x.flip_h,
        flip_v: x.flip_v,
    }))
}

fn frame_px(x: Xfrm, levels: &[GroupLevel]) -> PptxFrame {
    let b = place_in_groups(
        PlacedBox { x: x.x, y: x.y, w: x.cx, h: x.cy, rot: x.rot, flip_h: x.flip_h, flip_v: x.flip_v },
        levels,
    );
    PptxFrame {
        x: emu_px(b.x),
        y: emu_px(b.y),
        w: emu_px(b.w),
        h: emu_px(b.h),
        rot: (round2(b.rot) != 0.0).then_some(round2(b.rot)),
        flip_h: b.flip_h.then_some(true),
        flip_v: b.flip_v.then_some(true),
    }
}

fn walk_shapes(
    scene: &Scene,
    origin: Origin,
    part: &Part,
    container: &OoxmlNode,
    levels: &[GroupLevel],
    shapes: &mut Vec<PptxShape>,
    sink: &mut ShapeSink,
) -> PartResult<()> {
    for el in &container.children {
        if sink.truncated {
            return Ok(());
        }
        match el.name.as_str() {
            "sp" | "cxnSp" | "pic" | "graphicFrame" => {
                let ph = placeholder_of(el);
                // 마스터 · 레이아웃의 자리는 그리지 않는다 — 슬라이드 자리가 물려받을 틀일 뿐이다.
                if origin != Origin::Slide && ph.is_some() {
                    continue;
                }
                if let Some((drawing, offset)) = smartart_drawing(scene, part, el)? {
                    let mut inner = levels.to_vec();
                    inner.push(offset);
                    if let Some(tree) = drawing.tree.child("spTree") {
                        walk_shapes(scene, origin, drawing, tree, &inner, shapes, sink)?;
                    }
                    continue;
                }
                if let Some(shape) = build_shape(scene, part, el, ph.filter(|_| origin == Origin::Slide), levels)? {
                    sink.push(shapes, shape);
                }
            }
            "grpSp" => {
                let mut inner = levels.to_vec();
                inner.extend(group_level(el)?);
                walk_shapes(scene, origin, part, el, &inner, shapes, sink)?;
            }
            // docx 와 반대로 Fallback 을 읽는다 — Choice 는 우리가 못 그리는 새 기능이고 Fallback 이 그 그림이다(설계).
            "AlternateContent" => {
                if let Some(pick) = el.child("Fallback").or_else(|| el.child("Choice")) {
                    walk_shapes(scene, origin, part, pick, levels, shapes, sink)?;
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// SmartArt 프레임이면 그 그리기 부품과, 부품 좌표(프레임 왼쪽 위 기준)를 프레임 자리로 옮기는 한 겹.
fn smartart_drawing<'a>(scene: &Scene<'a>, part: &Part, el: &OoxmlNode) -> PartResult<Option<(&'a Part, GroupLevel)>> {
    if el.name != "graphicFrame" {
        return Ok(None);
    }
    let Some(rid) = el.path(&["graphic", "graphicData"]).and_then(diagram_rid) else { return Ok(None) };
    let Some(FrameExtra::Diagram(drawing)) = scene.extras.get(&(part.name.clone(), rid.to_string())) else { return Ok(None) };
    let Some(node) = xfrm_node(el) else { return Ok(None) };
    let x = read_xfrm(node)?;
    let offset = GroupLevel { sx: 1.0, sy: 1.0, tx: x.x, ty: x.y, cx: 0.0, cy: 0.0, rot: 0.0, flip_h: false, flip_v: false };
    Ok(Some((drawing, offset)))
}

fn placeholder_of(el: &OoxmlNode) -> Option<&OoxmlNode> {
    el.children.iter().find(|c| c.name.starts_with("nv"))?.child("nvPr")?.child("ph")
}

/// 마스터에서 찾을 자리 종류 — `ctrTitle` → title, 본문 계열(`subTitle` · `obj` · 내용 자리 · type 없음) → body.
fn master_ph_type(t: &str) -> &str {
    match t {
        "title" | "ctrTitle" => "title",
        "body" | "subTitle" | "obj" | "pic" | "chart" | "tbl" | "clipArt" | "dgm" | "media" => "body",
        other => other,
    }
}

fn find_ph<'a>(part: &'a Part, pred: impl Fn(&OoxmlNode) -> bool) -> Option<&'a OoxmlNode> {
    part.sp_tree()?.children.iter().find(|el| placeholder_of(el).is_some_and(&pred))
}

/// 슬라이드 자리가 물려받는 레이아웃 · 마스터 자리.
struct PhSources<'a> {
    layout: Option<&'a OoxmlNode>,
    master: Option<&'a OoxmlNode>,
    /// 슬라이드 → 레이아웃 자리에서 정해진 종류(없으면 obj).
    kind: String,
}

fn ph_sources<'a>(scene: &Scene<'a>, ph: &OoxmlNode) -> PhSources<'a> {
    let (ty, idx) = (ph.attr("type"), ph.attr("idx"));
    let type_or_obj = |t: Option<&str>| t.unwrap_or("obj").to_string();
    let layout = idx
        .and_then(|idx| find_ph(scene.layout, |p| p.attr("idx") == Some(idx)))
        .or_else(|| find_ph(scene.layout, |p| type_or_obj(p.attr("type")) == type_or_obj(ty)));
    let kind = ty.or_else(|| layout.and_then(placeholder_of).and_then(|p| p.attr("type"))).unwrap_or("obj").to_string();
    let wanted = master_ph_type(&kind).to_string();
    let master = find_ph(&scene.master.part, |p| master_ph_type(p.attr("type").unwrap_or("obj")) == wanted);
    PhSources { layout, master, kind }
}

fn build_shape(scene: &Scene, part: &Part, el: &OoxmlNode, ph: Option<&OoxmlNode>, levels: &[GroupLevel]) -> PartResult<Option<PptxShape>> {
    let nv = el.children.iter().find(|c| c.name.starts_with("nv"));
    if nv.and_then(|n| n.children.first()).and_then(|c| flag_attr(c, "hidden")) == Some(true) {
        return Ok(None);
    }
    let sources = ph.map(|ph| ph_sources(scene, ph));
    let inherited_xfrm = sources.as_ref().and_then(|s| s.layout.and_then(xfrm_node).or_else(|| s.master.and_then(xfrm_node)));
    let Some(xfrm) = xfrm_node(el).or(inherited_xfrm) else { return Ok(None) };
    let xfrm = read_xfrm(xfrm)?;
    let frame = frame_px(xfrm, levels);
    let body = match el.name.as_str() {
        "sp" | "cxnSp" => match shape_body(scene, part, el, sources.as_ref(), (xfrm.cx, xfrm.cy), (frame.w, frame.h))? {
            Some(body) => body,
            None => return Ok(None),
        },
        "pic" => pic_body(scene, part, el, nv)?,
        _ => frame_body(scene, part, el)?,
    };
    Ok(Some(PptxShape { frame, body }))
}

fn shape_body(
    scene: &Scene,
    part: &Part,
    el: &OoxmlNode,
    sources: Option<&PhSources>,
    shape_emu: (f64, f64),
    box_px: (f64, f64),
) -> PartResult<Option<PptxShapeBody>> {
    let ctx = &scene.ctx;
    let sp_pr = el.child("spPr");
    let style = el.child("style");
    // 연결선도 꼴 이름 그대로 — 꺾인 연결선을 대각선으로 그리면 순서도가 엉킨다(설계).
    let geom = if el.name == "cxnSp" {
        sp_pr.and_then(|p| p.child("prstGeom")).and_then(|g| g.attr("prst")).unwrap_or("line").to_string()
    } else if sp_pr.and_then(|p| p.child("custGeom")).is_some() {
        "custom".to_string()
    } else {
        sp_pr.and_then(|p| p.child("prstGeom")).and_then(|g| g.attr("prst")).unwrap_or("rect").to_string()
    };
    // spPr 에 적힌 채우기가 먼저, 없으면 p:style 의 fillRef — 그냥 그린 도형은 색이 전부 p:style 로 온다(설계).
    let fill = match sp_pr.map(|p| fill_in(p, ctx, part.rels())).transpose()?.flatten() {
        Some(f) => f,
        None => match style.and_then(|s| s.child("fillRef")) {
            Some(r) if el.name != "cxnSp" => style_fill(r, ctx, part.rels())?.flatten(),
            _ => None,
        },
    };
    let base_line = match style.and_then(|s| s.child("lnRef")) {
        Some(r) => LineSpec::from_style_ref(r, ctx)?,
        None => LineSpec::default(),
    };
    let own_line = match sp_pr.and_then(|p| p.child("ln")) {
        Some(ln) => LineSpec::read(ln, ctx)?,
        None => LineSpec::default(),
    };
    let line = base_line.over(own_line).finish();
    let shape_run = RunStyle {
        color: match style.and_then(|s| s.child("fontRef")) {
            Some(f) => color_in(f, ctx)?.map(|c| c.css()),
            None => None,
        },
        ..Default::default()
    };

    let text = match el.child("txBody") {
        Some(tx) => {
            let lst = text_lst_chain(scene, sources);
            let body_prs: Vec<&OoxmlNode> = sources
                .map(|s| [s.layout, s.master].into_iter().flatten().filter_map(|n| n.path(&["txBody", "bodyPr"])).collect())
                .unwrap_or_default();
            let env = TextEnv { ctx, rels: part.rels(), slide_num: scene.slide_num, addressable: scene.is_slide(part) };
            Some(build_text_body(tx, &lst, &body_prs, &shape_run, &env)?)
        }
        None => None,
    };
    let has_text = text.as_ref().is_some_and(|t| t.paragraphs.iter().any(|p| p.runs.iter().any(|r| matches!(r, PptxRun::Text(t) if !t.text.is_empty()))));
    // 글자도 채우기 · 선도 없는 슬라이드 자리 = 편집 화면의 "제목을 입력하십시오" 자리다.
    if sources.is_some() && !has_text && fill.is_none() && line.is_none() {
        return Ok(None);
    }
    let text = text.filter(|t| t.paragraphs.iter().any(|p| !p.runs.is_empty()));
    let path = match sp_pr.and_then(|p| p.child("custGeom")) {
        Some(cust) if el.name != "cxnSp" => custom_geom_path(cust, shape_emu, box_px),
        _ => None,
    };
    let adj = sp_pr.and_then(shape_adj);
    let shadow = shape_shadow(sp_pr, ctx)?;
    Ok(Some(PptxShapeBody::Shape { geom, fill, line, text, path, adj, shadow }))
}

/// 식이 `val N` 인 것만 — 다른 식(가이드 참조)은 화면이 프리셋 기본값을 쓰게 뺀다.
fn shape_adj(sp_pr: &OoxmlNode) -> Option<BTreeMap<String, f64>> {
    let av = sp_pr.path(&["prstGeom", "avLst"])?;
    let adj: BTreeMap<String, f64> = av
        .children_named("gd")
        .filter_map(|gd| {
            let value = gd.attr("fmla")?.strip_prefix("val ")?.trim().parse::<f64>().ok()?;
            Some((gd.attr("name")?.to_string(), value))
        })
        .collect();
    (!adj.is_empty()).then_some(adj)
}

/// `a:effectLst/a:outerShdw` 만 — 테마 효과 스타일(`effectRef`)은 읽지 않는다.
fn shape_shadow(sp_pr: Option<&OoxmlNode>, ctx: &ColorCtx) -> PartResult<Option<PptxShadow>> {
    let Some(sh) = sp_pr.and_then(|p| p.path(&["effectLst", "outerShdw"])) else { return Ok(None) };
    let Some(color) = color_in(sh, ctx)? else { return Ok(None) };
    let dist = num_attr(sh, "dist")?.unwrap_or(0.0);
    let (sin, cos) = (num_attr(sh, "dir")?.unwrap_or(0.0) / 60_000.0).to_radians().sin_cos();
    Ok(Some(PptxShadow {
        dx: emu_px(dist * cos),
        dy: emu_px(dist * sin),
        blur: emu_px(num_attr(sh, "blurRad")?.unwrap_or(0.0)),
        color: color.css(),
    }))
}

/// defaultTextStyle → 마스터 txStyles(제목 · 본문 · 그 밖) → 마스터 자리 lstStyle → 레이아웃 자리 lstStyle.
fn text_lst_chain<'a>(scene: &Scene<'a>, sources: Option<&PhSources<'a>>) -> Vec<&'a OoxmlNode> {
    let class = match sources.map(|s| master_ph_type(&s.kind)) {
        Some("title") => "titleStyle",
        Some("body") => "bodyStyle",
        _ => "otherStyle",
    };
    let mut lst: Vec<&OoxmlNode> = scene.deck.default_text_style.into_iter().collect();
    lst.extend(scene.master.part.tree.path(&["txStyles", class]));
    if let Some(s) = sources {
        lst.extend([s.master, s.layout].into_iter().flatten().filter_map(|n| n.path(&["txBody", "lstStyle"])));
    }
    lst
}

fn pic_body(scene: &Scene, part: &Part, el: &OoxmlNode, nv: Option<&OoxmlNode>) -> PartResult<PptxShapeBody> {
    let media = nv.and_then(|n| n.child("nvPr")).and_then(|p| {
        p.children.iter().find_map(|c| match c.name.as_str() {
            "videoFile" | "quickTimeFile" => Some(PptxMediaKind::Video),
            "audioFile" | "wavAudioFile" => Some(PptxMediaKind::Audio),
            _ => None,
        })
    });
    let blip_fill = el.child("blipFill");
    let Some((media_part, mime)) = blip_fill.and_then(|b| b.child("blip")).and_then(|b| b.rel_attr("embed")).and_then(|rid| part.rels().media(rid))
    else {
        let kind = if media.is_some() { PptxPlaceholderKind::Media } else { PptxPlaceholderKind::Other };
        return Ok(PptxShapeBody::Placeholder { kind });
    };
    let crop = match blip_fill.and_then(|b| b.child("srcRect")) {
        Some(r) => {
            let side = |k: &str| -> PartResult<f64> { Ok(pct_attr(r, k)?.unwrap_or(0.0)) };
            let c = PptxCrop { l: side("l")?, t: side("t")?, r: side("r")?, b: side("b")? };
            (c.l != 0.0 || c.t != 0.0 || c.r != 0.0 || c.b != 0.0).then_some(c)
        }
        None => None,
    };
    let shadow = shape_shadow(el.child("spPr"), &scene.ctx)?;
    Ok(PptxShapeBody::Pic { part: media_part, mime, crop, shadow, media })
}

fn frame_body(scene: &Scene, part: &Part, el: &OoxmlNode) -> PartResult<PptxShapeBody> {
    let Some(data) = el.path(&["graphic", "graphicData"]) else {
        return Ok(PptxShapeBody::Placeholder { kind: PptxPlaceholderKind::Other });
    };
    if let Some(tbl) = data.child("tbl") {
        let lst = text_lst_chain(scene, None);
        let env = TextEnv { ctx: &scene.ctx, rels: part.rels(), slide_num: scene.slide_num, addressable: scene.is_slide(part) };
        let (col_widths, rows) = build_table(tbl, scene.deck.table_styles, &lst, &env)?;
        return Ok(PptxShapeBody::Table { col_widths, rows });
    }
    if let Some(FrameExtra::Chart(chart)) = chart_rid(data).and_then(|rid| scene.extras.get(&(part.name.clone(), rid.to_string()))) {
        if chart.kind != OfficeChartKind::Unsupported {
            return Ok(PptxShapeBody::Chart { chart: chart.clone() });
        }
    }
    let uri = data.attr("uri").unwrap_or("");
    let has = |name: &str| data.child(name).is_some() || data.children.iter().any(|c| c.name == "AlternateContent" && find_element(c, name).is_some());
    let kind = if has("chart") || uri.ends_with("/chart") {
        PptxPlaceholderKind::Chart
    } else if has("relIds") || uri.ends_with("/diagram") {
        PptxPlaceholderKind::Diagram
    } else if has("oleObj") || uri.ends_with("/ole") {
        PptxPlaceholderKind::Ole
    } else {
        PptxPlaceholderKind::Other
    };
    Ok(PptxShapeBody::Placeholder { kind })
}

/// 자식들 중(자기 자신은 빼고) 깊이 우선으로 첫 `name` 요소.
fn find_element<'a>(node: &'a OoxmlNode, name: &str) -> Option<&'a OoxmlNode> {
    node.children.iter().find_map(|c| if c.name == name { Some(c) } else { find_element(c, name) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::office::pptx_text::PptxTextRun;
    use std::io::{Cursor, Write};

    const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/";
    const PNG: &[u8] = b"\x89PNG\r\n\x1a\nfake-png";

    fn px(v: f64) -> i64 {
        (v * 9525.0).round() as i64
    }

    fn xf(x: f64, y: f64, w: f64, h: f64) -> String {
        format!(r#"<a:xfrm><a:off x="{}" y="{}"/><a:ext cx="{}" cy="{}"/></a:xfrm>"#, px(x), px(y), px(w), px(h))
    }

    fn sp(nv_pr: &str, sp_pr: &str, rest: &str) -> String {
        format!(r#"<p:sp><p:nvSpPr><p:cNvPr id="9" name="s"/><p:cNvSpPr/><p:nvPr>{nv_pr}</p:nvPr></p:nvSpPr><p:spPr>{sp_pr}</p:spPr>{rest}</p:sp>"#)
    }

    fn txt(s: &str) -> String {
        format!(r#"<p:txBody><a:bodyPr/><a:lstStyle/><a:p><a:r><a:rPr lang="ko-KR"/><a:t>{s}</a:t></a:r></a:p></p:txBody>"#)
    }

    fn pic(nv_pr: &str, rid: &str, sp_pr: &str, extra: &str) -> String {
        format!(
            r#"<p:pic><p:nvPicPr><p:cNvPr id="4" name="p"/><p:cNvPicPr/><p:nvPr>{nv_pr}</p:nvPr></p:nvPicPr><p:blipFill><a:blip r:embed="{rid}"/>{extra}<a:stretch/></p:blipFill><p:spPr>{sp_pr}</p:spPr></p:pic>"#
        )
    }

    fn rels(entries: &[(&str, &str, &str)]) -> String {
        let mut s = String::from("<Relationships>");
        for (id, ty, target) in entries {
            let ext = if target.starts_with("http") { r#" TargetMode="External""# } else { "" };
            s.push_str(&format!(r#"<Relationship Id="{id}" Type="{R}{ty}" Target="{target}"{ext}/>"#));
        }
        s + "</Relationships>"
    }

    fn sld(attrs: &str, bg: &str, tree: &str) -> String {
        format!(r#"<p:sld{attrs}><p:cSld>{bg}<p:spTree><p:nvGrpSpPr/><p:grpSpPr/>{tree}</p:spTree></p:cSld></p:sld>"#)
    }

    fn layout(attrs: &str, bg: &str, tree: &str) -> String {
        format!(r#"<p:sldLayout{attrs}><p:cSld>{bg}<p:spTree><p:nvGrpSpPr/><p:grpSpPr/>{tree}</p:spTree></p:cSld></p:sldLayout>"#)
    }

    fn master(bg: &str, extra_tree: &str) -> String {
        format!(
            r#"<p:sldMaster><p:cSld>{bg}<p:spTree><p:nvGrpSpPr/><p:grpSpPr/>{}{}{extra_tree}</p:spTree></p:cSld>
            <p:clrMap bg1="lt1" tx1="dk1" bg2="lt2" tx2="dk2" accent1="accent1" accent2="accent2" hlink="hlink" folHlink="folHlink"/>
            <p:txStyles><p:titleStyle><a:lvl1pPr><a:buNone/><a:defRPr sz="4400"/></a:lvl1pPr></p:titleStyle>
            <p:bodyStyle><a:lvl1pPr marL="228600" indent="-228600"><a:buFont typeface="Arial"/><a:buChar char="•"/><a:defRPr sz="2800"/></a:lvl1pPr>
              <a:lvl2pPr><a:buChar char="•"/><a:defRPr sz="2400"/></a:lvl2pPr></p:bodyStyle>
            <p:otherStyle><a:lvl1pPr><a:defRPr sz="1400"/></a:lvl1pPr></p:otherStyle></p:txStyles></p:sldMaster>"#,
            sp(r#"<p:ph type="title"/>"#, &xf(10.0, 20.0, 500.0, 60.0), &txt("master title")),
            sp(r#"<p:ph type="body" idx="1"/>"#, &xf(10.0, 100.0, 500.0, 300.0), r#"<p:txBody><a:bodyPr anchor="ctr"/><a:lstStyle/><a:p/></p:txBody>"#),
        )
    }

    fn default_layout_tree() -> String {
        format!(
            "{}{}",
            sp(r#"<p:ph type="title"/>"#, &xf(30.0, 40.0, 400.0, 50.0), r#"<p:txBody><a:bodyPr anchor="b"/><a:lstStyle/><a:p/></p:txBody>"#),
            sp(r#"<p:ph idx="1"/>"#, "", r#"<p:txBody><a:bodyPr/><a:lstStyle><a:lvl1pPr><a:defRPr sz="2000"/></a:lvl1pPr></a:lstStyle><a:p/></p:txBody>"#),
        )
    }

    const THEME: &str = r#"<a:theme><a:themeElements><a:clrScheme name="x">
      <a:dk1><a:sysClr val="windowText" lastClr="000000"/></a:dk1><a:lt1><a:sysClr val="window" lastClr="FFFFFF"/></a:lt1>
      <a:dk2><a:srgbClr val="44546A"/></a:dk2><a:lt2><a:srgbClr val="E7E6E6"/></a:lt2>
      <a:accent1><a:srgbClr val="4472C4"/></a:accent1><a:accent2><a:srgbClr val="ED7D31"/></a:accent2></a:clrScheme>
      <a:fontScheme name="x"><a:majorFont><a:latin typeface="Major"/></a:majorFont><a:minorFont><a:latin typeface="Minor"/></a:minorFont></a:fontScheme>
      <a:fmtScheme name="x">
        <a:fillStyleLst><a:solidFill><a:schemeClr val="phClr"/></a:solidFill></a:fillStyleLst>
        <a:lnStyleLst><a:ln w="6350"><a:solidFill><a:schemeClr val="phClr"/></a:solidFill></a:ln><a:ln w="12700"><a:solidFill><a:schemeClr val="phClr"/></a:solidFill></a:ln></a:lnStyleLst>
        <a:bgFillStyleLst><a:solidFill><a:schemeClr val="phClr"/></a:solidFill></a:bgFillStyleLst>
      </a:fmtScheme></a:themeElements></a:theme>"#;

    /// 마스터 1 · 레이아웃 1 · 슬라이드 1 · 노트 1 짜리 기본 묶음 — 시험마다 부품을 갈아 끼운다.
    struct Fx(Vec<(String, Vec<u8>)>);

    impl Fx {
        fn new() -> Fx {
            let parts: Vec<(&str, String)> = vec![
                (
                    "ppt/presentation.xml",
                    r#"<p:presentation><p:sldIdLst><p:sldId id="256" r:id="rId2"/></p:sldIdLst><p:sldSz cx="12192000" cy="6858000"/>
                    <p:defaultTextStyle><a:lvl1pPr><a:defRPr sz="1800"/></a:lvl1pPr></p:defaultTextStyle></p:presentation>"#
                        .into(),
                ),
                (
                    "ppt/_rels/presentation.xml.rels",
                    rels(&[("rId1", "slideMaster", "slideMasters/slideMaster1.xml"), ("rId2", "slide", "slides/slide1.xml"), ("rId3", "slide", "slides/slide2.xml")]),
                ),
                ("ppt/slideMasters/slideMaster1.xml", master("", "")),
                (
                    "ppt/slideMasters/_rels/slideMaster1.xml.rels",
                    rels(&[("rId1", "slideLayout", "../slideLayouts/slideLayout1.xml"), ("rId2", "theme", "../theme/theme1.xml"), ("rId3", "image", "../media/image3.png")]),
                ),
                ("ppt/slideLayouts/slideLayout1.xml", layout("", "", &default_layout_tree())),
                ("ppt/slideLayouts/_rels/slideLayout1.xml.rels", rels(&[("rId1", "slideMaster", "../slideMasters/slideMaster1.xml")])),
                ("ppt/theme/theme1.xml", THEME.into()),
                ("ppt/slides/slide1.xml", sld("", "", "")),
                ("ppt/slides/_rels/slide1.xml.rels", Fx::slide_rels()),
                ("ppt/slides/slide2.xml", sld("", "", "")),
                ("ppt/slides/_rels/slide2.xml.rels", rels(&[("rId1", "slideLayout", "../slideLayouts/slideLayout1.xml")])),
                ("ppt/notesSlides/notesSlide1.xml", sld("", "", "")),
            ];
            let mut fx = Fx(parts.into_iter().map(|(n, s)| (n.to_string(), s.into_bytes())).collect());
            for media in ["ppt/media/image1.png", "ppt/media/image2.emf", "ppt/media/image3.png"] {
                fx.0.push((media.into(), PNG.to_vec()));
            }
            fx
        }

        fn slide_rels() -> String {
            rels(&[
                ("rId1", "slideLayout", "../slideLayouts/slideLayout1.xml"),
                ("rId2", "image", "../media/image1.png"),
                ("rId3", "image", "../media/image2.emf"),
                ("rId4", "hyperlink", "https://example.com/"),
                ("rId5", "notesSlide", "../notesSlides/notesSlide1.xml"),
            ])
        }

        fn set(mut self, name: &str, content: String) -> Fx {
            match self.0.iter_mut().find(|(n, _)| n == name) {
                Some(entry) => entry.1 = content.into_bytes(),
                None => self.0.push((name.into(), content.into_bytes())),
            }
            self
        }

        fn without(mut self, name: &str) -> Fx {
            self.0.retain(|(n, _)| n != name);
            self
        }

        fn slides(self, ids: &str) -> Fx {
            self.set(
                "ppt/presentation.xml",
                format!(
                    r#"<p:presentation><p:sldIdLst>{ids}</p:sldIdLst><p:sldSz cx="12192000" cy="6858000"/>
                    <p:defaultTextStyle><a:lvl1pPr><a:defRPr sz="1800"/></a:lvl1pPr></p:defaultTextStyle></p:presentation>"#
                ),
            )
        }

        fn zip(&self) -> Vec<u8> {
            let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
            let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
            for (name, bytes) in &self.0 {
                zip.start_file(name.as_str(), opts).unwrap();
                zip.write_all(bytes).unwrap();
            }
            zip.finish().unwrap().into_inner()
        }

        fn read(&self) -> PptxView {
            read_pptx(Cursor::new(self.zip())).unwrap()
        }
    }

    fn runs(s: &PptxShape) -> Vec<&PptxTextRun> {
        match &s.body {
            PptxShapeBody::Shape { text: Some(t), .. } => t
                .paragraphs
                .iter()
                .flat_map(|p| p.runs.iter())
                .filter_map(|r| match r {
                    PptxRun::Text(t) => Some(t),
                    PptxRun::Break { .. } => None,
                })
                .collect(),
            _ => Vec::new(),
        }
    }

    fn text_of(s: &PptxShape) -> String {
        runs(s).iter().map(|r| r.text.as_str()).collect()
    }

    fn text_body(s: &PptxShape) -> &PptxTextBody {
        match &s.body {
            PptxShapeBody::Shape { text: Some(t), .. } => t,
            other => panic!("no text: {other:?}"),
        }
    }

    fn frame(s: &PptxShape) -> (f64, f64, f64, f64) {
        (s.frame.x, s.frame.y, s.frame.w, s.frame.h)
    }

    #[test]
    fn pptx_read_order_size_and_units() {
        let one = sp("", &format!(r#"<a:xfrm rot="5400000" flipH="1"><a:off x="914400" y="0"/><a:ext cx="952500" cy="476250"/></a:xfrm>"#), &txt("one"));
        let view = Fx::new()
            .slides(r#"<p:sldId id="256" r:id="rId3"/><p:sldId id="257" r:id="rId2"/>"#)
            .set("ppt/slides/slide1.xml", sld("", "", &one))
            .set("ppt/slides/slide2.xml", sld("", "", &sp("", &xf(0.0, 0.0, 10.0, 10.0), &txt("two"))))
            .read();
        assert_eq!((view.width, view.height, view.truncated), (1280.0, 720.0, false));
        // sldIdLst 순서가 이긴다(파일 이름과 무관)
        assert_eq!(text_of(&view.slides[0].shapes[0]), "two");
        let s = &view.slides[1].shapes[0];
        assert_eq!((frame(s), s.frame.rot, s.frame.flip_h, s.frame.flip_v), ((96.0, 0.0, 100.0, 50.0), Some(90.0), Some(true), None));
        // 자리가 아닌 글상자 = defaultTextStyle(18) → otherStyle(14)
        assert_eq!(runs(s)[0].font_size, 14.0);
        assert_eq!(view.slides[1].notes, None);

        let view = Fx::new()
            .set(
                "ppt/presentation.xml",
                r#"<p:presentation><p:sldIdLst><p:sldId id="256" r:id="rId2"/></p:sldIdLst></p:presentation>"#.into(),
            )
            .read();
        assert_eq!((view.width, view.height, view.slides.len()), (960.0, 720.0, 1));
    }

    #[test]
    fn pptx_read_placeholder_inheritance() {
        let body = r#"<p:txBody><a:bodyPr/><a:lstStyle/><a:p><a:r><a:t>b1</a:t></a:r></a:p><a:p><a:pPr lvl="1"/><a:r><a:t>b2</a:t></a:r></a:p></p:txBody>"#;
        let tree = [
            sp(r#"<p:ph type="title"/>"#, "", &txt("T")),
            sp(r#"<p:ph idx="1"/>"#, "", body),
            sp(r#"<p:ph type="ctrTitle"/>"#, "", &txt("C")),
            sp(r#"<p:ph type="subTitle" idx="5"/>"#, "", &txt("S")),
            sp(r#"<p:ph type="body" idx="7"/>"#, "", r#"<p:txBody><a:bodyPr/><a:lstStyle/><a:p><a:endParaRPr/></a:p></p:txBody>"#),
        ]
        .concat();
        let view = Fx::new().set("ppt/slides/slide1.xml", sld("", "", &tree)).read();
        let shapes = &view.slides[0].shapes;
        // 빈 자리(idx 7)는 빠진다
        assert_eq!(shapes.iter().map(text_of).collect::<Vec<_>>(), vec!["T", "b1b2", "C", "S"]);
        // 제목: 레이아웃 자리의 xfrm · anchor, 마스터 titleStyle 44pt · buNone
        let t = &shapes[0];
        assert_eq!((frame(t), text_body(t).anchor, runs(t)[0].font_size), ((30.0, 40.0, 400.0, 50.0), super::super::pptx_text::PptxAnchor::Bottom, 44.0));
        assert_eq!(text_body(t).paragraphs[0].bullet, None);
        // 본문: 레이아웃 자리에 xfrm 이 없으면 마스터 것 · 레이아웃 lstStyle(20) 이 마스터 bodyStyle(28)을 이긴다 · lvl=1 → 24 · 글머리 상속
        let b = &shapes[1];
        assert_eq!(frame(b), (10.0, 100.0, 500.0, 300.0));
        assert_eq!(runs(b).iter().map(|r| r.font_size).collect::<Vec<_>>(), vec![20.0, 24.0]);
        assert_eq!(text_body(b).paragraphs.iter().map(|p| p.bullet.as_ref().map(|b| b.text.clone())).collect::<Vec<_>>(), vec![Some("•".to_string()), Some("•".to_string())]);
        assert_eq!(text_body(b).anchor, super::super::pptx_text::PptxAnchor::Middle);
        // ctrTitle → 마스터 title, subTitle → 마스터 body(28pt · 글머리)
        assert_eq!((frame(&shapes[2]), runs(&shapes[2])[0].font_size), ((10.0, 20.0, 500.0, 60.0), 44.0));
        assert_eq!((frame(&shapes[3]), runs(&shapes[3])[0].font_size), ((10.0, 100.0, 500.0, 300.0), 28.0));

        // idx 가 type 보다 먼저
        let lay = [
            sp(r#"<p:ph type="body" idx="1"/>"#, &xf(1.0, 1.0, 1.0, 1.0), ""),
            sp(r#"<p:ph type="body" idx="2"/>"#, &xf(2.0, 2.0, 2.0, 2.0), ""),
        ]
        .concat();
        let view = Fx::new()
            .set("ppt/slideLayouts/slideLayout1.xml", layout("", "", &lay))
            .set("ppt/slides/slide1.xml", sld("", "", &sp(r#"<p:ph type="body" idx="2"/>"#, "", &txt("x"))))
            .read();
        assert_eq!(frame(&view.slides[0].shapes[0]), (2.0, 2.0, 2.0, 2.0));
    }

    #[test]
    fn pptx_read_shape_styles_and_layers() {
        let style = r#"<p:style><a:lnRef idx="2"><a:schemeClr val="accent2"/></a:lnRef><a:fillRef idx="1"><a:schemeClr val="accent1"/></a:fillRef>
            <a:effectRef idx="0"><a:schemeClr val="accent1"/></a:effectRef><a:fontRef idx="minor"><a:schemeClr val="lt1"/></a:fontRef></p:style>"#;
        let styled_text = r#"<p:txBody><a:bodyPr/><a:lstStyle/><a:p><a:r><a:t>w</a:t></a:r><a:r><a:rPr><a:solidFill><a:srgbClr val="FF0000"/></a:solidFill></a:rPr><a:t>r</a:t></a:r></a:p></p:txBody>"#;
        let s1 = sp("", &format!(r#"{}<a:prstGeom prst="roundRect"><a:avLst/></a:prstGeom>"#, xf(0.0, 0.0, 10.0, 10.0)), &format!("{style}{styled_text}"));
        let s2 = sp("", &format!(r#"{}<a:prstGeom prst="ellipse"/><a:noFill/><a:ln><a:noFill/></a:ln>"#, xf(0.0, 0.0, 10.0, 10.0)), &format!("{style}{}", txt("n")));
        let deco = |label: &str| sp("", &format!(r#"{}<a:solidFill><a:srgbClr val="AAAAAA"/></a:solidFill>"#, xf(0.0, 0.0, 5.0, 5.0)), &txt(label));
        let base = || {
            Fx::new()
                .set("ppt/slideMasters/slideMaster1.xml", master("", &deco("M")))
                .set("ppt/slideLayouts/slideLayout1.xml", layout("", "", &format!("{}{}", default_layout_tree(), deco("L"))))
        };

        let view = base().set("ppt/slides/slide1.xml", sld("", "", &format!("{s1}{s2}"))).read();
        let shapes = &view.slides[0].shapes;
        // 마스터 장식 → 레이아웃 장식 → 슬라이드 (마스터 · 레이아웃의 자리는 그리지 않는다)
        assert_eq!(shapes.iter().map(text_of).collect::<Vec<_>>(), vec!["M", "L", "wr", "n"]);
        let PptxShapeBody::Shape { geom, fill, line, .. } = &shapes[2].body else { panic!() };
        assert_eq!((geom.as_str(), fill), ("roundRect", &Some(PptxFill::Solid { color: "#4472c4".into() })));
        let line = line.as_ref().unwrap();
        assert_eq!((line.color.as_str(), line.width), ("#ed7d31", 1.33));
        // fontRef lt1 이 글자 색, run 의 solidFill 이 이긴다
        assert_eq!(runs(&shapes[2]).iter().map(|r| r.color.as_deref()).collect::<Vec<_>>(), vec![Some("#ffffff"), Some("#ff0000")]);
        let PptxShapeBody::Shape { geom, fill, line, .. } = &shapes[3].body else { panic!() };
        assert_eq!((geom.as_str(), fill, line), ("ellipse", &None, &None));

        let view = base().set("ppt/slides/slide1.xml", sld(r#" showMasterSp="0""#, "", &format!("{s1}{s2}"))).read();
        assert_eq!(view.slides[0].shapes.iter().map(text_of).collect::<Vec<_>>(), vec!["wr", "n"]);
        let view = base()
            .set("ppt/slideLayouts/slideLayout1.xml", layout(r#" showMasterSp="0""#, "", &deco("L")))
            .set("ppt/slides/slide1.xml", sld("", "", &s1))
            .read();
        assert_eq!(view.slides[0].shapes.iter().map(text_of).collect::<Vec<_>>(), vec!["L", "wr"]);
    }

    #[test]
    fn pptx_read_groups_pictures_backgrounds() {
        let group = |inner: &str| {
            format!(
                r#"<p:grpSp><p:nvGrpSpPr><p:cNvPr id="3" name="g"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr><a:xfrm><a:off x="{}" y="{}"/><a:ext cx="{}" cy="{}"/><a:chOff x="0" y="0"/><a:chExt cx="{}" cy="{}"/></a:xfrm></p:grpSpPr>{inner}</p:grpSp>"#,
                px(100.0),
                px(100.0),
                px(200.0),
                px(100.0),
                px(400.0),
                px(200.0)
            )
        };
        let child = sp("", &xf(40.0, 20.0, 80.0, 40.0), &txt("c"));
        let nested_inner = format!(
            r#"<p:grpSp><p:nvGrpSpPr><p:cNvPr id="5" name="g2"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="{}" cy="{}"/><a:chOff x="0" y="0"/><a:chExt cx="{}" cy="{}"/></a:xfrm></p:grpSpPr>{child}</p:grpSp>"#,
            px(200.0),
            px(100.0),
            px(400.0),
            px(200.0)
        );
        let tree = [
            group(&format!("{child}{nested_inner}")),
            pic("", "rId2", &xf(0.0, 0.0, 10.0, 10.0), r#"<a:srcRect l="10000" r="20000"/>"#),
            pic("", "rId3", &xf(0.0, 0.0, 10.0, 10.0), ""),
        ]
        .concat();
        // 마스터 그림은 마스터 rels 로 — 슬라이드 rels 의 rId3 은 emf, 마스터의 rId3 은 image3.png
        let logo = pic("", "rId3", &xf(1.0, 1.0, 2.0, 2.0), "");
        let view = Fx::new()
            .set("ppt/slideMasters/slideMaster1.xml", master("", &logo))
            .set("ppt/slides/slide1.xml", sld("", r#"<p:bg><p:bgPr><a:solidFill><a:srgbClr val="112233"/></a:solidFill><a:effectLst/></p:bgPr></p:bg>"#, &tree))
            .read();
        let shapes = &view.slides[0].shapes;
        assert_eq!(shapes[0].body, PptxShapeBody::Pic { part: "ppt/media/image3.png".into(), mime: "image/png".into(), crop: None, shadow: None, media: None });
        assert_eq!(frame(&shapes[1]), (120.0, 110.0, 40.0, 20.0));
        assert_eq!(frame(&shapes[2]), (110.0, 105.0, 20.0, 10.0));
        assert_eq!(
            shapes[3].body,
            PptxShapeBody::Pic { part: "ppt/media/image1.png".into(), mime: "image/png".into(), crop: Some(PptxCrop { l: 0.1, t: 0.0, r: 0.2, b: 0.0 }), shadow: None, media: None }
        );
        assert_eq!(shapes[4].body, PptxShapeBody::Pic { part: "ppt/media/image2.emf".into(), mime: "".into(), crop: None, shadow: None, media: None });
        assert_eq!(view.slides[0].bg, Some(PptxFill::Solid { color: "#112233".into() }));

        // 슬라이드에 없으면 레이아웃, 그다음 마스터(bgRef 1001 → bgFillStyleLst[0], phClr = 참조 색)
        let layout_bg = r#"<p:bg><p:bgPr><a:solidFill><a:srgbClr val="445566"/></a:solidFill></p:bgPr></p:bg>"#;
        let view = Fx::new().set("ppt/slideLayouts/slideLayout1.xml", layout("", layout_bg, "")).read();
        assert_eq!(view.slides[0].bg, Some(PptxFill::Solid { color: "#445566".into() }));
        let master_bg = r#"<p:bg><p:bgRef idx="1001"><a:schemeClr val="accent2"/></p:bgRef></p:bg>"#;
        let view = Fx::new().set("ppt/slideMasters/slideMaster1.xml", master(master_bg, "")).read();
        assert_eq!(view.slides[0].bg, Some(PptxFill::Solid { color: "#ed7d31".into() }));
        let image_bg = r#"<p:bg><p:bgPr><a:blipFill><a:blip r:embed="rId2"/><a:stretch/></a:blipFill></p:bgPr></p:bg>"#;
        let view = Fx::new().set("ppt/slides/slide1.xml", sld("", image_bg, "")).read();
        assert_eq!(view.slides[0].bg, Some(PptxFill::Image { part: "ppt/media/image1.png".into(), mime: "image/png".into() }));
    }

    #[test]
    fn pptx_read_alternate_content_and_misc() {
        let frame_xml = |data: &str| {
            format!(
                r#"<p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id="6" name="f"/><p:cNvGraphicFramePr/><p:nvPr/></p:nvGraphicFramePr><p:xfrm><a:off x="0" y="0"/><a:ext cx="9525" cy="9525"/></p:xfrm><a:graphic>{data}</a:graphic></p:graphicFrame>"#
            )
        };
        let tree = [
            format!(r#"<mc:AlternateContent><mc:Choice Requires="p14">{}</mc:Choice><mc:Fallback>{}</mc:Fallback></mc:AlternateContent>"#, sp("", &xf(0.0, 0.0, 1.0, 1.0), &txt("A")), pic("", "rId2", &xf(0.0, 0.0, 1.0, 1.0), "")),
            format!(r#"<mc:AlternateContent><mc:Choice Requires="p14">{}</mc:Choice></mc:AlternateContent>"#, sp("", &xf(0.0, 0.0, 1.0, 1.0), &txt("C"))),
            frame_xml(r#"<a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/chart"><c:chart r:id="rId9"/></a:graphicData>"#),
            frame_xml(r#"<a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/table"><a:tbl><a:tblPr/><a:tblGrid><a:gridCol w="95250"/></a:tblGrid><a:tr h="9525"><a:tc><a:txBody><a:bodyPr/><a:p><a:r><a:t>cell</a:t></a:r></a:p></a:txBody><a:tcPr/></a:tc></a:tr></a:tbl></a:graphicData>"#),
            format!(
                r#"<p:cxnSp><p:nvCxnSpPr><p:cNvPr id="7" name="l"/><p:cNvCxnSpPr/><p:nvPr/></p:nvCxnSpPr><p:spPr>{}<a:prstGeom prst="straightConnector1"/><a:ln w="19050"><a:solidFill><a:srgbClr val="00FF00"/></a:solidFill><a:tailEnd type="triangle"/></a:ln></p:spPr></p:cxnSp>"#,
                xf(0.0, 0.0, 50.0, 0.0)
            ),
            sp("", &format!(r#"{}<a:custGeom><a:pathLst/></a:custGeom>"#, xf(0.0, 0.0, 1.0, 1.0)), &txt("free")),
            sp("", &xf(0.0, 0.0, 1.0, 1.0), r#"<p:txBody><a:bodyPr/><a:p><a:fld id="{B}" type="slidenum"><a:t>‹#›</a:t></a:fld></a:p></p:txBody>"#),
            r#"<p:sp><p:nvSpPr><p:cNvPr id="8" name="h" hidden="1"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="1" cy="1"/></a:xfrm></p:spPr></p:sp>"#.to_string(),
        ]
        .concat();
        let notes = [
            sp(r#"<p:ph type="sldImg"/>"#, "", &txt("image")),
            sp(r#"<p:ph type="body" idx="1"/>"#, "", r#"<p:txBody><a:bodyPr/><a:p><a:r><a:t>line1</a:t></a:r></a:p><a:p><a:r><a:t>line2</a:t></a:r></a:p></p:txBody>"#),
            sp(r#"<p:ph type="sldNum" idx="5"/>"#, "", &txt("9")),
        ]
        .concat();
        let view = Fx::new()
            .slides(r#"<p:sldId id="256" r:id="rId3"/><p:sldId id="257" r:id="rId2"/>"#)
            .set("ppt/slides/slide1.xml", sld(r#" show="0""#, "", &tree))
            .set("ppt/notesSlides/notesSlide1.xml", sld("", "", &notes))
            .read();
        let slide = &view.slides[1];
        assert_eq!((slide.hidden, slide.notes.as_deref()), (Some(true), Some("line1\nline2")));
        assert_eq!(view.slides[0].hidden, None);
        let s = &slide.shapes;
        assert_eq!(s.len(), 7);
        assert!(matches!(&s[0].body, PptxShapeBody::Pic { part, .. } if part == "ppt/media/image1.png"));
        assert_eq!(text_of(&s[1]), "C");
        assert_eq!(s[2].body, PptxShapeBody::Placeholder { kind: PptxPlaceholderKind::Chart });
        let PptxShapeBody::Table { col_widths, rows } = &s[3].body else { panic!("table") };
        assert_eq!((col_widths.as_slice(), rows.len(), rows[0].height), (&[10.0][..], 1, 1.0));
        let PptxShapeBody::Shape { geom, line, fill, .. } = &s[4].body else { panic!() };
        assert_eq!((geom.as_str(), fill), ("straightConnector1", &None));
        assert_eq!(line.as_ref().map(|l| (l.color.as_str(), l.width, l.tail_arrow)), Some(("#00ff00", 2.0, Some(true))));
        let PptxShapeBody::Shape { geom, .. } = &s[5].body else { panic!() };
        assert_eq!((geom.as_str(), text_of(&s[5]).as_str()), ("custom", "free"));
        // 슬라이드 번호 필드 = 그 슬라이드의 순번(두 번째)
        assert_eq!(text_of(&s[6]), "2");
    }

    #[test]
    fn pptx_read_custom_geometry_from_master_and_layout() {
        let free = |label: &str| {
            sp(
                "",
                &format!(
                    r#"{}<a:custGeom><a:pathLst><a:path w="100" h="50"><a:moveTo><a:pt x="0" y="0"/></a:moveTo><a:lnTo><a:pt x="100" y="50"/></a:lnTo><a:close/></a:path></a:pathLst></a:custGeom><a:solidFill><a:srgbClr val="1F3864"/></a:solidFill>"#,
                    xf(0.0, 0.0, 200.0, 100.0)
                ),
                &txt(label),
            )
        };
        let view = Fx::new()
            .set("ppt/slideMasters/slideMaster1.xml", master("", &free("M")))
            .set("ppt/slideLayouts/slideLayout1.xml", layout("", "", &format!("{}{}", default_layout_tree(), free("L"))))
            .read();
        let shapes = &view.slides[0].shapes;
        assert_eq!(shapes.len(), 2);
        for s in shapes {
            let PptxShapeBody::Shape { geom, path, fill, .. } = &s.body else { panic!() };
            assert_eq!((geom.as_str(), path.as_deref()), ("custom", Some("M0,0 L200,100 Z")));
            assert_eq!(fill, &Some(PptxFill::Solid { color: "#1f3864".into() }));
        }
    }

    #[test]
    fn office_media_part_guard_and_read() {
        for ok in ["ppt/media/image1.png", "xl/media/image1.png", "word/media/image1.png"] {
            assert!(office_media_part_ok(ok), "{ok}");
        }
        // OLE 복합 문서(암호 문서 · 구형 형식)는 세 형식 공용 입구에서 따로 알린다
        let ole = [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1, 0, 0, 0, 0];
        assert_eq!(read_pptx(Cursor::new(ole.to_vec())).unwrap_err(), OoxmlReadError::OleCompound);
        assert_eq!(crate::office::xlsx::read_xlsx_sheet(&ole, 0, 0).unwrap_err(), OoxmlReadError::OleCompound);
        assert_eq!(crate::office::docx::read_docx(&ole).unwrap_err(), OoxmlReadError::OleCompound);
        for bad in ["ppt/media/../slides/slide1.xml", "ppt\\media\\x.png", "ppt/media\\x.png", "ppt/slides/slide1.xml", "/ppt/media/x.png", "ppt/media/", ""] {
            assert!(!office_media_part_ok(bad), "{bad}");
        }
        let bytes = Fx::new().zip();
        assert_eq!(read_office_media(Cursor::new(&bytes), "ppt/media/image1.png").unwrap(), PNG);
        assert_eq!(read_office_media(Cursor::new(&bytes), "ppt/slides/slide1.xml"), Err(OfficeMediaError::BadPart));
        assert!(matches!(read_office_media(Cursor::new(&bytes), "ppt/media/none.png"), Err(OfficeMediaError::Read(OoxmlReadError::Broken(_)))));
        assert!(matches!(read_office_media(Cursor::new(b"nope".to_vec()), "ppt/media/a.png"), Err(OfficeMediaError::Read(OoxmlReadError::NotZip(_)))));
        // 한 장 상한은 항목을 읽다 끊는다 — 같은 경로를 작은 상한으로
        let mut zip = open_package_reader(Cursor::new(&bytes)).unwrap();
        assert_eq!(read_part_capped(&mut zip, "ppt/media/image1.png", 4).unwrap(), Some((PNG[..4].to_vec(), true)));
    }

    #[test]
    fn pptx_read_limits_truncate() {
        let two = format!("{}{}", sp("", &xf(0.0, 0.0, 1.0, 1.0), &txt("a")), sp("", &xf(0.0, 0.0, 1.0, 1.0), &txt("b")));
        let fx = Fx::new()
            .slides(r#"<p:sldId id="256" r:id="rId2"/><p:sldId id="257" r:id="rId3"/><p:sldId id="258" r:id="rId2"/>"#)
            .set("ppt/slides/slide1.xml", sld("", "", &two))
            .set("ppt/slides/slide2.xml", sld("", "", &two));
        let bytes = fx.zip();
        let view = read_pptx_limited(Cursor::new(&bytes), PptxLimits { slides: 2, shapes: 100 }).unwrap();
        assert_eq!((view.slides.len(), view.truncated), (2, true));
        let view = read_pptx_limited(Cursor::new(&bytes), PptxLimits { slides: 10, shapes: 3 }).unwrap();
        assert_eq!((view.slides.iter().map(|s| s.shapes.len()).collect::<Vec<_>>(), view.truncated), (vec![2, 1], true));
        let view = read_pptx_limited(Cursor::new(&bytes), PptxLimits { slides: 10, shapes: 6 }).unwrap();
        assert_eq!((view.slides.len(), view.truncated), (3, false));
    }

    const BAR_CHART: &str = r#"<c:chartSpace><c:chart><c:plotArea><c:barChart><c:barDir val="col"/><c:grouping val="clustered"/><c:ser><c:idx val="0"/><c:tx><c:strRef><c:strCache><c:ptCount val="1"/><c:pt idx="0"><c:v>S1</c:v></c:pt></c:strCache></c:strRef></c:tx><c:cat><c:strRef><c:strCache><c:ptCount val="2"/><c:pt idx="0"><c:v>A</c:v></c:pt><c:pt idx="1"><c:v>B</c:v></c:pt></c:strCache></c:strRef></c:cat><c:val><c:numRef><c:numCache><c:ptCount val="2"/><c:pt idx="0"><c:v>1</c:v></c:pt><c:pt idx="1"><c:v>2</c:v></c:pt></c:numCache></c:numRef></c:val></c:ser></c:barChart></c:plotArea></c:chart></c:chartSpace>"#;

    fn graphic_frame(x: f64, y: f64, data: &str) -> String {
        format!(
            r#"<p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id="6" name="f"/><p:cNvGraphicFramePr/><p:nvPr/></p:nvGraphicFramePr><p:xfrm><a:off x="{}" y="{}"/><a:ext cx="952500" cy="952500"/></p:xfrm><a:graphic>{data}</a:graphic></p:graphicFrame>"#,
            px(x),
            px(y)
        )
    }

    fn chart_frame(x: f64, y: f64, rid: &str) -> String {
        graphic_frame(x, y, &format!(r#"<a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/chart"><c:chart r:id="{rid}"/></a:graphicData>"#))
    }

    #[test]
    fn pptx_read_view_supplements() {
        let shadow = r#"<a:effectLst><a:outerShdw blurRad="50800" dist="38100" dir="2700000"><a:srgbClr val="000000"><a:alpha val="50000"/></a:srgbClr></a:outerShdw></a:effectLst>"#;
        let adj_shape = sp("", &format!(r#"{}<a:prstGeom prst="roundRect"><a:avLst><a:gd name="adj" fmla="val 25000"/><a:gd name="x" fmla="*/ w 1 2"/></a:avLst></a:prstGeom>{shadow}"#, xf(0.0, 0.0, 10.0, 10.0)), &txt("r"));
        let connector = format!(
            r#"<p:cxnSp><p:nvCxnSpPr><p:cNvPr id="7" name="l"/><p:cNvCxnSpPr/><p:nvPr/></p:nvCxnSpPr><p:spPr>{}<a:prstGeom prst="bentConnector3"/><a:ln><a:solidFill><a:srgbClr val="000000"/></a:solidFill></a:ln></p:spPr></p:cxnSp>"#,
            xf(0.0, 0.0, 50.0, 20.0)
        );
        // 그룹 (100,100)–(300,200), 중심 (200,150), 자식 좌표 = 부모 좌표 · 자식은 오른쪽 가운데
        let group = |attrs: &str| {
            format!(
                r#"<p:grpSp><p:nvGrpSpPr><p:cNvPr id="3" name="g"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr><a:xfrm{attrs}><a:off x="{a}" y="{a}"/><a:ext cx="{w}" cy="{h}"/><a:chOff x="{a}" y="{a}"/><a:chExt cx="{w}" cy="{h}"/></a:xfrm></p:grpSpPr>{}</p:grpSp>"#,
                sp("", &xf(260.0, 140.0, 80.0, 20.0), &txt("c")),
                a = px(100.0),
                w = px(200.0),
                h = px(100.0)
            )
        };
        let video = pic(r#"<a:videoFile r:link="rId7"/>"#, "rId2", &format!("{}{shadow}", xf(0.0, 0.0, 10.0, 10.0)), "");
        let smartart = |rid: &str| {
            graphic_frame(50.0, 60.0, &format!(r#"<a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/diagram"><dgm:relIds r:dm="{rid}" r:lo="rId99" r:qs="rId99" r:cs="rId99"/></a:graphicData>"#))
        };
        let tree = [adj_shape, connector, group(r#" rot="5400000""#), group(r#" flipH="1""#), chart_frame(0.0, 0.0, "rId6"), video, smartart("rId8"), smartart("rId10")].concat();
        let dsp_sp = |x: f64, label: &str| {
            format!(
                r#"<dsp:sp modelId="{{1}}"><dsp:nvSpPr><dsp:cNvPr id="0" name=""/><dsp:cNvSpPr/></dsp:nvSpPr><dsp:spPr>{}<a:prstGeom prst="rect"/><a:solidFill><a:srgbClr val="FF0000"/></a:solidFill></dsp:spPr><dsp:txBody><a:bodyPr/><a:p><a:r><a:t>{label}</a:t></a:r></a:p></dsp:txBody></dsp:sp>"#,
                xf(x, 0.0, 10.0, 10.0)
            )
        };
        let mut slide_rels = Fx::slide_rels().replace("</Relationships>", "");
        slide_rels.push_str(&rels(&[
            ("rId6", "chart", "../charts/chart1.xml"),
            ("rId7", "video", "../media/media1.mp4"),
            ("rId8", "diagramData", "../diagrams/data1.xml"),
            ("rId9", "diagramDrawing", "../diagrams/drawing1.xml"),
            ("rId10", "diagramData", "../diagrams/data2.xml"),
        ]).replace("<Relationships>", ""));
        let view = Fx::new()
            .set("ppt/slides/slide1.xml", sld("", "", &tree))
            .set("ppt/slides/_rels/slide1.xml.rels", slide_rels)
            .set("ppt/charts/chart1.xml", BAR_CHART.into())
            .set("ppt/diagrams/data1.xml", r#"<dgm:dataModel><dgm:ptLst/><dgm:extLst><a:ext uri="http://schemas.microsoft.com/office/drawing/2008/diagram"><dsp:dataModelExt relId="rId9" minVer="http://schemas.openxmlformats.org/drawingml/2006/diagram"/></a:ext></dgm:extLst></dgm:dataModel>"#.into())
            .set("ppt/diagrams/drawing1.xml", format!(r#"<dsp:drawing><dsp:spTree><dsp:nvGrpSpPr/><dsp:grpSpPr/>{}{}</dsp:spTree></dsp:drawing>"#, dsp_sp(0.0, "one"), dsp_sp(20.0, "two")))
            .set("ppt/diagrams/data2.xml", "<dgm:dataModel><dgm:ptLst/></dgm:dataModel>".into())
            .read();
        let s = &view.slides[0].shapes;
        assert_eq!(s.len(), 9);
        let want_shadow = Some(PptxShadow { dx: 2.83, dy: 2.83, blur: 5.33, color: "#00000080".into() });
        let PptxShapeBody::Shape { geom, adj, shadow, .. } = &s[0].body else { panic!() };
        assert_eq!((geom.as_str(), serde_json::to_value(adj).unwrap(), shadow), ("roundRect", serde_json::json!({ "adj": 25000.0 }), &want_shadow));
        let PptxShapeBody::Shape { geom, .. } = &s[1].body else { panic!() };
        assert_eq!(geom, "bentConnector3");
        // 90도 그룹: 자식 중심 (300,150) → 그룹 중심 바로 아래 (200,250), 자식 rot 90
        assert_eq!((frame(&s[2]), s[2].frame.rot), ((160.0, 240.0, 80.0, 20.0), Some(90.0)));
        // 좌우 뒤집힌 그룹: 자식 x 가 거울
        assert_eq!((frame(&s[3]), s[3].frame.flip_h), ((60.0, 140.0, 80.0, 20.0), Some(true)));
        let PptxShapeBody::Chart { chart } = &s[4].body else { panic!("chart: {:?}", s[4].body) };
        assert_eq!((chart.kind, chart.categories.clone(), chart.series[0].values.clone()), (OfficeChartKind::Bar, vec!["A".to_string(), "B".to_string()], vec![Some(1.0), Some(2.0)]));
        assert_eq!(chart.palette[..2], ["#4472c4".to_string(), "#ed7d31".to_string()]);
        assert_eq!(
            s[5].body,
            PptxShapeBody::Pic { part: "ppt/media/image1.png".into(), mime: "image/png".into(), crop: None, shadow: want_shadow, media: Some(PptxMediaKind::Video) }
        );
        // SmartArt: 그리기 부품의 도형 둘, 프레임 왼쪽 위 (50,60) 기준
        assert_eq!((frame(&s[6]), text_of(&s[6])), ((50.0, 60.0, 10.0, 10.0), "one".to_string()));
        assert_eq!((frame(&s[7]), text_of(&s[7])), ((70.0, 60.0, 10.0, 10.0), "two".to_string()));
        assert_eq!(s[8].body, PptxShapeBody::Placeholder { kind: PptxPlaceholderKind::Diagram });
        assert_eq!(text_body(&s[6]).paragraphs[0].at, None, "SmartArt 그리기 부품의 글자는 고칠 수 없다");
        assert!(text_body(&s[2]).paragraphs[0].at.is_some(), "그룹 안 도형");

        // 지원하지 않는 차트(주식형)는 자리 표시 그대로
        let stock = r#"<c:chartSpace><c:chart><c:plotArea><c:stockChart/></c:plotArea></c:chart></c:chartSpace>"#;
        let mut slide_rels = Fx::slide_rels().replace("</Relationships>", "");
        slide_rels.push_str(&rels(&[("rId6", "chart", "../charts/chart1.xml")]).replace("<Relationships>", ""));
        let view = Fx::new()
            .set("ppt/slides/slide1.xml", sld("", "", &chart_frame(0.0, 0.0, "rId6")))
            .set("ppt/slides/_rels/slide1.xml.rels", slide_rels)
            .set("ppt/charts/chart1.xml", stock.into())
            .read();
        assert_eq!(view.slides[0].shapes[0].body, PptxShapeBody::Placeholder { kind: PptxPlaceholderKind::Chart });
    }

    #[test]
    fn pptx_read_end_to_end() {
        let logo = pic("", "rId3", &xf(1.0, 2.0, 3.0, 4.0), "");
        let slide1 = format!(
            "{}{}",
            sp(r#"<p:ph type="title"/>"#, "", &txt("Hello")),
            pic("", "rId2", &xf(10.0, 20.0, 30.0, 40.0), "")
        );
        let bg = r#"<p:bg><p:bgPr><a:solidFill><a:srgbClr val="112233"/></a:solidFill></p:bgPr></p:bg>"#;
        let slide1 = sld("", "", &slide1);
        let hello_at = slide1.find("<a:p>").unwrap() + "<a:p>".len();
        let fx = Fx::new()
            .slides(r#"<p:sldId id="256" r:id="rId2"/><p:sldId id="257" r:id="rId3"/>"#)
            .set("ppt/slideMasters/slideMaster1.xml", master("", &logo))
            .set("ppt/slides/slide1.xml", slide1)
            .set("ppt/slides/slide2.xml", sld(r#" show="0""#, bg, &chart_frame(5.0, 6.0, "rId2")))
            .set("ppt/slides/_rels/slide2.xml.rels", rels(&[("rId1", "slideLayout", "../slideLayouts/slideLayout1.xml"), ("rId2", "chart", "../charts/chart1.xml")]))
            .set("ppt/charts/chart1.xml", BAR_CHART.into())
            .set("ppt/notesSlides/notesSlide1.xml", sld("", "", &sp(r#"<p:ph type="body" idx="1"/>"#, "", &txt("Speaker"))));
        let bytes = fx.zip();
        let view = read_pptx(Cursor::new(&bytes)).unwrap();
        let logo_json = serde_json::json!({ "x": 1.0, "y": 2.0, "w": 3.0, "h": 4.0, "type": "pic", "part": "ppt/media/image3.png", "mime": "image/png" });
        let expected = serde_json::json!({
            "width": 1280.0, "height": 720.0, "truncated": false,
            "slides": [
                {
                    "shapes": [
                        logo_json,
                        {
                            "x": 30.0, "y": 40.0, "w": 400.0, "h": 50.0, "type": "shape", "geom": "rect",
                            "text": {
                                "anchor": "bottom", "insets": [9.6, 4.8, 9.6, 4.8], "wrap": true,
                                "paragraphs": [{ "runs": [{ "t": "text", "text": "Hello", "fontSize": 44.0 }], "emptySize": 44.0, "at": hello_at }]
                            }
                        },
                        { "x": 10.0, "y": 20.0, "w": 30.0, "h": 40.0, "type": "pic", "part": "ppt/media/image1.png", "mime": "image/png" }
                    ],
                    "notes": "Speaker",
                    "part": "ppt/slides/slide1.xml"
                },
                {
                    "bg": { "kind": "solid", "color": "#112233" },
                    "shapes": [
                        logo_json,
                        {
                            "x": 5.0, "y": 6.0, "w": 100.0, "h": 100.0, "type": "chart",
                            "chart": {
                                "kind": "bar", "grouping": "clustered", "title": "S1", "categories": ["A", "B"],
                                "series": [{ "name": "S1", "values": [1.0, 2.0] }], "palette": ["#4472c4", "#ed7d31"]
                            }
                        }
                    ],
                    "hidden": true,
                    "part": "ppt/slides/slide2.xml"
                }
            ]
        });
        assert_eq!(serde_json::to_value(&view).unwrap(), expected);
        assert_eq!(read_office_media(Cursor::new(&bytes), "ppt/media/image1.png").unwrap(), PNG);

        assert!(matches!(read_pptx(Cursor::new(b"not a zip".to_vec())), Err(OoxmlReadError::NotZip(_))));
        let no_pres = Fx::new().without("ppt/presentation.xml").zip();
        assert_eq!(read_pptx(Cursor::new(no_pres)), Err(OoxmlReadError::Broken("ppt/presentation.xml: missing".into())));
        let broken_slide = Fx::new().set("ppt/slides/slide1.xml", "<p:sld><p:cSld>".into()).zip();
        assert!(matches!(read_pptx(Cursor::new(broken_slide)), Err(OoxmlReadError::Broken(d)) if d.starts_with("ppt/slides/slide1.xml:")));
    }

    /// 문단 주소 `at`: 슬라이드 부품의 txBody(그룹 · 표 칸 포함)만, 값은 `<a:p …>` 를 읽은 직후의 바이트 위치.
    #[test]
    fn pptx_paragraph_at_only_for_slide_part() {
        let group = format!(
            r#"<p:grpSp><p:nvGrpSpPr><p:cNvPr id="3" name="g"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/>{}</p:grpSp>"#,
            sp("", &xf(5.0, 5.0, 10.0, 10.0), &txt("grouped"))
        );
        let table = graphic_frame(0.0, 0.0, r#"<a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/table"><a:tbl><a:tblPr/><a:tblGrid><a:gridCol w="95250"/></a:tblGrid><a:tr h="9525"><a:tc><a:txBody><a:bodyPr/><a:p><a:r><a:t>cell</a:t></a:r></a:p></a:txBody><a:tcPr/></a:tc></a:tr></a:tbl></a:graphicData>"#);
        let multi = sp("", &xf(0.0, 0.0, 10.0, 10.0), r#"<p:txBody><a:bodyPr/><a:p><a:r><a:t>p1</a:t></a:r></a:p><a:p/><a:p algn="x"><a:r><a:t>p2</a:t></a:r></a:p></p:txBody>"#);
        let slide = sld("", "", &[sp(r#"<p:ph type="title"/>"#, "", &txt("title")), multi, group, table].concat());
        let deco = |s: &str| sp("", &xf(1.0, 1.0, 2.0, 2.0), &txt(s));
        let view = Fx::new()
            .set("ppt/slideMasters/slideMaster1.xml", master("", &deco("master deco")))
            .set("ppt/slideLayouts/slideLayout1.xml", layout("", "", &format!("{}{}", default_layout_tree(), deco("layout deco"))))
            .set("ppt/slides/slide1.xml", slide.clone())
            .read();
        let s0 = &view.slides[0];
        assert_eq!(s0.part.as_deref(), Some("ppt/slides/slide1.xml"));

        let mut seen = Vec::new();
        for shape in &s0.shapes {
            let bodies: Vec<&PptxTextBody> = match &shape.body {
                PptxShapeBody::Shape { text: Some(t), .. } => vec![t],
                PptxShapeBody::Table { rows, .. } => rows.iter().flat_map(|r| r.cells.iter().map(|c| &c.text)).collect(),
                _ => Vec::new(),
            };
            for p in bodies.iter().flat_map(|b| &b.paragraphs) {
                let text: String = p.runs.iter().filter_map(|r| if let PptxRun::Text(t) = r { Some(t.text.as_str()) } else { None }).collect();
                seen.push((text, p.at));
            }
        }
        let texts: Vec<&str> = seen.iter().map(|(t, _)| t.as_str()).collect();
        assert_eq!(texts, ["master deco", "layout deco", "title", "p1", "", "p2", "grouped", "cell"]);
        assert_eq!((seen[0].1, seen[1].1), (None, None), "마스터 · 레이아웃 도형의 글자는 at 이 없다");
        let ats: Vec<u64> = seen[2..].iter().map(|(t, at)| at.unwrap_or_else(|| panic!("{t}: at 없음"))).collect();
        for at in &ats {
            let head = &slide[..*at as usize];
            let tag = &head[head.rfind('<').unwrap()..];
            assert!(tag == "<a:p>" || tag == "<a:p/>" || tag.starts_with("<a:p "), "{at}: {tag}");
        }
        let mut uniq = ats.clone();
        uniq.dedup();
        assert_eq!(uniq.len(), ats.len(), "문단마다 다른 at");
        // 슬라이드의 문단 시작 태그 전부를 빠짐없이 가리킨다
        let all: Vec<u64> = slide.match_indices("<a:p").filter(|(i, _)| matches!(slide.as_bytes()[i + 4], b'>' | b' ' | b'/')).map(|(i, _)| (i + slide[i..].find('>').unwrap() + 1) as u64).collect();
        assert_eq!(ats, all);

        // 교차: 쓰기 쪽 모형이 리더가 준 모든 at 에서 문단을 찾는다
        use crate::office::ooxml_text_edit::{ooxml_paragraph_text, OoxmlTextDialect};
        for ((text, _), at) in seen[2..].iter().zip(&ats) {
            assert_eq!(&ooxml_paragraph_text(slide.as_bytes(), OoxmlTextDialect::Drawing, *at).unwrap(), text);
        }
    }
}
