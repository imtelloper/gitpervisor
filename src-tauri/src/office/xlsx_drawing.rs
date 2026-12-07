//! xlsx 시트의 그림 · 차트(`drawings`) — 설계 DOCS/office-viewer-design.md 「⑤ 보기 보완 › Excel」.
//! 시트 rels 의 drawing 부품 → 앵커(twoCell · oneCell · absolute) → 시트 왼쪽 위 기준 px. 부품 하나가 깨져도 그것만 빼고 시트는 보여 준다.

use std::io::{Read, Seek};

use serde::Serialize;
use zip::ZipArchive;

use super::ooxml_chart::{parse_office_chart, OfficeChart};
use super::ooxml_package::{
    parse_ooxml_tree, parse_rels, read_part, read_required_part, resolve_part, OoxmlNode, OoxmlReadError, PartResult, Rel,
};
use super::pptx_theme::{emu_px, parse_pptx_theme, resolve_color, round2, ClrMap, ColorCtx, PartRels, PptxTheme};

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct XlsxDrawing {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    #[serde(flatten)]
    pub body: XlsxDrawingBody,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum XlsxDrawingBody {
    Pic { part: String, mime: String },
    Chart { chart: OfficeChart },
}

/// 앵커를 px 로 바꿀 시트 격자. 숨긴 행 · 열은 0.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct XlsxGrid {
    /// 0번 열부터의 너비(px). 그 뒤 열은 `default_col`.
    pub col_widths: Vec<f64>,
    pub default_col: f64,
    /// 기본과 다른 행만 (행, px).
    pub row_heights: Vec<(u32, f64)>,
    pub default_row: f64,
}

impl XlsxGrid {
    pub(super) fn col_width(&self, c: u32) -> f64 {
        self.col_widths.get(c as usize).copied().unwrap_or(self.default_col)
    }

    fn col_left(&self, c: u32) -> f64 {
        let known = (c as usize).min(self.col_widths.len());
        self.col_widths[..known].iter().sum::<f64>() + (c as usize - known) as f64 * self.default_col
    }

    fn row_height(&self, r: u32) -> f64 {
        self.row_heights.iter().find(|(rr, _)| *rr == r).map_or(self.default_row, |(_, h)| *h)
    }

    /// 기본 높이 × r 에 기본과 다른 행의 차이를 더한다 — 백만 행 시트에서도 행마다 더하지 않는다.
    fn row_top(&self, r: u32) -> f64 {
        r as f64 * self.default_row + self.row_heights.iter().filter(|(rr, _)| *rr < r).map(|(_, h)| h - self.default_row).sum::<f64>()
    }

    /// 칸 안 오프셋은 칸 크기를 넘지 않는다 — 숨긴 열(0) 안의 오프셋이 그림을 밀지 않게.
    fn point_px(&self, p: &XlsxCellPoint) -> (f64, f64) {
        let x = self.col_left(p.col) + emu_px(p.col_off).clamp(0.0, self.col_width(p.col));
        let y = self.row_top(p.row) + emu_px(p.row_off).clamp(0.0, self.row_height(p.row));
        (x, y)
    }
}

/// 그림 · 차트가 마지막 내용 칸 너머에 놓이면(표 옆의 차트 — 흔하다) 거기까지 빈 칸을 보여 줘야 화면에서 잘리지 않는다.
/// 돌려주는 값 = 덧붙일 (열 수, 행 수). 내용 밖의 행은 기본 높이로 본다.
pub(super) fn xlsx_grid_growth_for_drawings(grid: &XlsxGrid, drawings: &[XlsxDrawing], col_count: u32, row_count: u32, max_cols: u32) -> (u32, u32) {
    let right = drawings.iter().map(|d| d.x + d.w).fold(0.0, f64::max);
    let bottom = drawings.iter().map(|d| d.y + d.h).fold(0.0, f64::max);
    let mut cols = 0;
    while col_count + cols < max_cols && grid.col_left(col_count + cols) < right {
        cols += 1;
    }
    let below = bottom - grid.row_top(row_count);
    let rows = if grid.default_row > 0.0 && below > 0.0 { (below / grid.default_row).ceil() as u32 } else { 0 };
    (cols, rows)
}

/// `xdr:from` · `xdr:to` — 칸 번호(0 기반) + 칸 안 오프셋(EMU).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct XlsxCellPoint {
    pub col: u32,
    pub col_off: f64,
    pub row: u32,
    pub row_off: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum XlsxAnchor {
    TwoCell { from: XlsxCellPoint, to: XlsxCellPoint },
    /// ext 는 EMU.
    OneCell { from: XlsxCellPoint, cx: f64, cy: f64 },
    Absolute { x: f64, y: f64, cx: f64, cy: f64 },
}

fn read_error_detail(e: OoxmlReadError) -> String {
    match e {
        OoxmlReadError::NotZip(d) | OoxmlReadError::Broken(d) => d,
        OoxmlReadError::OleCompound => "OLE compound document".into(),
    }
}

/// 앵커 → (x, y, w, h) px, 시트 왼쪽 위(A1 모서리) 기준.
pub(super) fn xlsx_anchor_rect(grid: &XlsxGrid, anchor: &XlsxAnchor) -> (f64, f64, f64, f64) {
    let (x, y, w, h) = match anchor {
        XlsxAnchor::TwoCell { from, to } => {
            let (x1, y1) = grid.point_px(from);
            let (x2, y2) = grid.point_px(to);
            (x1, y1, (x2 - x1).max(0.0), (y2 - y1).max(0.0))
        }
        XlsxAnchor::OneCell { from, cx, cy } => {
            let (x, y) = grid.point_px(from);
            (x, y, emu_px(*cx), emu_px(*cy))
        }
        XlsxAnchor::Absolute { x, y, cx, cy } => (emu_px(*x), emu_px(*y), emu_px(*cx), emu_px(*cy)),
    };
    (round2(x), round2(y), round2(w), round2(h))
}

fn emu_child(node: &OoxmlNode, name: &str) -> PartResult<f64> {
    let child = node.child(name).ok_or_else(|| format!("<{}> without <{name}>", node.name))?;
    child.text.trim().parse::<f64>().map_err(|_| format!("invalid <{name}> '{}'", child.text.trim()))
}

fn emu_attr(node: &OoxmlNode, key: &str) -> PartResult<f64> {
    let v = node.attr(key).ok_or_else(|| format!("<{}> without {key}", node.name))?;
    v.trim().parse::<f64>().map_err(|_| format!("invalid {key} '{v}'"))
}

fn cell_point(node: &OoxmlNode) -> PartResult<XlsxCellPoint> {
    Ok(XlsxCellPoint {
        col: emu_child(node, "col")?.max(0.0) as u32,
        col_off: emu_child(node, "colOff")?,
        row: emu_child(node, "row")?.max(0.0) as u32,
        row_off: emu_child(node, "rowOff")?,
    })
}

/// 앵커 요소가 아니면 Ok(None).
pub(super) fn parse_xlsx_anchor(node: &OoxmlNode) -> PartResult<Option<XlsxAnchor>> {
    let need = |name: &str| node.child(name).ok_or_else(|| format!("<{}> without <{name}>", node.name));
    Ok(Some(match node.name.as_str() {
        "twoCellAnchor" => XlsxAnchor::TwoCell { from: cell_point(need("from")?)?, to: cell_point(need("to")?)? },
        "oneCellAnchor" => {
            let ext = need("ext")?;
            XlsxAnchor::OneCell { from: cell_point(need("from")?)?, cx: emu_attr(ext, "cx")?, cy: emu_attr(ext, "cy")? }
        }
        "absoluteAnchor" => {
            let (pos, ext) = (need("pos")?, need("ext")?);
            XlsxAnchor::Absolute { x: emu_attr(pos, "x")?, y: emu_attr(pos, "y")?, cx: emu_attr(ext, "cx")?, cy: emu_attr(ext, "cy")? }
        }
        _ => return Ok(None),
    }))
}

/// 앵커 안의 그림 · 그래픽 프레임. `mc:AlternateContent` 는 Choice 를 먼저, 못 알아보면 Fallback.
/// 도형(sp) · 그룹(grpSp) · 연결선은 계약 밖이라 None.
fn anchor_object(anchor: &OoxmlNode) -> Option<&OoxmlNode> {
    for child in &anchor.children {
        match child.name.as_str() {
            "pic" | "graphicFrame" => return Some(child),
            "AlternateContent" => {
                let found = ["Choice", "Fallback"]
                    .iter()
                    .flat_map(|branch| child.children_named(branch))
                    .flat_map(|b| b.children.iter())
                    .find(|o| o.name == "pic" || o.name == "graphicFrame");
                if found.is_some() {
                    return found;
                }
            }
            _ => {}
        }
    }
    None
}

/// `xl/drawings/drawing1.xml` → (`xl/drawings/`, `xl/drawings/_rels/drawing1.xml.rels`).
fn part_dir_and_rels(part: &str) -> (&str, String) {
    let (dir, file) = match part.rfind('/') {
        Some(i) => (&part[..=i], &part[i + 1..]),
        None => ("", part),
    };
    (dir, format!("{dir}_rels/{file}.rels"))
}

/// 없는 rels 는 빈 목록(그림 없는 부품), 깨진 rels 는 오류.
fn read_part_rels<R: Read + Seek>(zip: &mut ZipArchive<R>, part: &str) -> Result<Vec<Rel>, String> {
    let (_, rels_name) = part_dir_and_rels(part);
    match read_part(zip, &rels_name).map_err(read_error_detail)? {
        None => Ok(Vec::new()),
        Some((_, true)) => Err(format!("{rels_name}: uncompressed size exceeds 256MB")),
        Some((xml, false)) => parse_rels(&xml).map_err(|e| format!("{rels_name}: {e}")),
    }
}

/// 차트 계열 색 · 팔레트 — xlsx 의 테마 부품(DrawingML 테마)을 처음 차트를 만날 때 한 번만 푼다.
pub(super) struct XlsxChartTheme<'a> {
    pub theme_xml: Option<&'a [u8]>,
    /// 테마 accent1~6(xlsx 테마 풀기 결과, 테마 부품이 없으면 기본 테마).
    pub palette: Vec<String>,
}

/// 시트의 그림 · 차트. 부품 하나 · 앵커 하나가 깨지면 그것만 빼고 `log::warn!`.
pub(super) fn read_xlsx_drawings<R: Read + Seek>(
    zip: &mut ZipArchive<R>,
    sheet_part: &str,
    drawing_rid: &str,
    grid: &XlsxGrid,
    chart_theme: &XlsxChartTheme,
) -> Vec<XlsxDrawing> {
    match read_xlsx_drawings_inner(zip, sheet_part, drawing_rid, grid, chart_theme) {
        Ok(drawings) => drawings,
        Err(e) => {
            log::warn!("[office] xlsx 그림 부품 건너뜀 ({sheet_part}): {e}");
            Vec::new()
        }
    }
}

fn read_xlsx_drawings_inner<R: Read + Seek>(
    zip: &mut ZipArchive<R>,
    sheet_part: &str,
    drawing_rid: &str,
    grid: &XlsxGrid,
    chart_theme: &XlsxChartTheme,
) -> Result<Vec<XlsxDrawing>, String> {
    let (sheet_dir, _) = part_dir_and_rels(sheet_part);
    let sheet_rels = read_part_rels(zip, sheet_part)?;
    let rel = sheet_rels
        .iter()
        .find(|r| r.id == drawing_rid && !r.external)
        .ok_or_else(|| format!("drawing relationship {drawing_rid} not found"))?;
    let drawing_part = resolve_part(sheet_dir, &rel.target);
    let xml = read_required_part(zip, &drawing_part).map_err(read_error_detail)?;
    let root = parse_ooxml_tree(&xml).map_err(|e| format!("{drawing_part}: {e}"))?;
    // 그림 r:embed 는 시트 rels 가 아니라 drawing 부품의 rels 로 푼다 — 같은 rId 가 다른 대상을 가리킬 수 있다.
    let drawing_rels = read_part_rels(zip, &drawing_part)?;
    let (drawing_dir, _) = part_dir_and_rels(&drawing_part);
    let rels = PartRels { dir: drawing_dir, rels: &drawing_rels };
    let mut theme: Option<PptxTheme> = None;
    let mut out = Vec::new();
    for anchor_node in &root.children {
        let anchor = match parse_xlsx_anchor(anchor_node) {
            Ok(Some(a)) => a,
            Ok(None) => continue,
            Err(e) => {
                log::warn!("[office] xlsx 앵커 건너뜀 ({drawing_part}): {e}");
                continue;
            }
        };
        let Some(object) = anchor_object(anchor_node) else { continue };
        let body = match object.name.as_str() {
            "pic" => {
                let rid = object.path(&["blipFill", "blip"]).and_then(|b| b.rel_attr("embed"));
                match rid.and_then(|rid| rels.media(rid)) {
                    Some((part, mime)) => XlsxDrawingBody::Pic { part, mime },
                    None => {
                        log::warn!("[office] xlsx 그림 대상 없음 ({drawing_part}): r:embed {rid:?}");
                        continue;
                    }
                }
            }
            _ => match frame_chart(zip, object, &rels, &mut theme, chart_theme) {
                Ok(Some(chart)) => XlsxDrawingBody::Chart { chart },
                Ok(None) => continue,
                Err(e) => {
                    log::warn!("[office] xlsx 차트 건너뜀 ({drawing_part}): {e}");
                    continue;
                }
            },
        };
        let (x, y, w, h) = xlsx_anchor_rect(grid, &anchor);
        out.push(XlsxDrawing { x, y, w, h, body });
    }
    Ok(out)
}

/// `xdr:graphicFrame` 의 `c:chart r:id` → 차트 부품 → `OfficeChart`. 차트가 아닌 프레임(SmartArt 등)은 Ok(None).
fn frame_chart<R: Read + Seek>(
    zip: &mut ZipArchive<R>,
    frame: &OoxmlNode,
    rels: &PartRels,
    theme: &mut Option<PptxTheme>,
    chart_theme: &XlsxChartTheme,
) -> Result<Option<OfficeChart>, String> {
    let Some(data) = frame.path(&["graphic", "graphicData"]) else { return Ok(None) };
    let Some(chart_ref) = data.child("chart") else { return Ok(None) };
    let rid = chart_ref.rel_attr("id").ok_or("chart without r:id")?;
    let rel = rels.rels.iter().find(|r| r.id == rid && !r.external).ok_or_else(|| format!("chart relationship {rid} not found"))?;
    let chart_part = resolve_part(rels.dir, &rel.target);
    let xml = read_required_part(zip, &chart_part).map_err(read_error_detail)?;
    let theme = theme.get_or_insert_with(|| match chart_theme.theme_xml.map(parse_pptx_theme) {
        Some(Ok(t)) => t,
        Some(Err(e)) => {
            log::warn!("[office] xlsx 테마를 차트 색에 못 씀: {e}");
            PptxTheme::default()
        }
        None => PptxTheme::default(),
    });
    let clr_map = ClrMap::default();
    let ctx = ColorCtx { theme, clr_map: &clr_map, ph_clr: None };
    let colors = |el: &OoxmlNode| match resolve_color(el, &ctx) {
        Ok(c) => c.map(|c| c.css()),
        Err(e) => {
            log::warn!("[office] xlsx 차트 색 무시 ({chart_part}): {e}");
            None
        }
    };
    parse_office_chart(&xml, &colors, chart_theme.palette.clone()).map(Some).map_err(|e| format!("{chart_part}: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grid(cols: &[f64]) -> XlsxGrid {
        XlsxGrid { col_widths: cols.to_vec(), default_col: 64.0, row_heights: Vec::new(), default_row: 20.0 }
    }

    fn pt(col: u32, col_off: f64, row: u32, row_off: f64) -> XlsxCellPoint {
        XlsxCellPoint { col, col_off, row, row_off }
    }

    #[test]
    fn xlsx_drawing_anchor_rect_px() {
        let g = grid(&[64.0, 64.0, 100.0]);
        let two = XlsxAnchor::TwoCell { from: pt(1, 95250.0, 2, 0.0), to: pt(2, 0.0, 5, 190500.0) };
        assert_eq!(xlsx_anchor_rect(&g, &two), (74.0, 40.0, 54.0, 80.0));

        // 숨긴 열(0)을 지나면 그만큼 늘지 않고, 그 안의 오프셋도 밀지 않는다.
        let hidden = grid(&[64.0, 0.0, 100.0]);
        let across = XlsxAnchor::TwoCell { from: pt(0, 0.0, 0, 0.0), to: pt(2, 0.0, 1, 0.0) };
        assert_eq!(xlsx_anchor_rect(&hidden, &across), (0.0, 0.0, 64.0, 20.0));
        let inside = XlsxAnchor::TwoCell { from: pt(1, 95250.0, 0, 0.0), to: pt(2, 95250.0, 1, 0.0) };
        assert_eq!(xlsx_anchor_rect(&hidden, &inside), (64.0, 0.0, 10.0, 20.0));

        let one = XlsxAnchor::OneCell { from: pt(1, 0.0, 1, 0.0), cx: 952500.0, cy: 476250.0 };
        assert_eq!(xlsx_anchor_rect(&g, &one), (64.0, 20.0, 100.0, 50.0));

        let abs = XlsxAnchor::Absolute { x: 190500.0, y: 95250.0, cx: 952500.0, cy: 476250.0 };
        assert_eq!(xlsx_anchor_rect(&g, &abs), (20.0, 10.0, 100.0, 50.0));

        // 기본과 다른 행(숨긴 행 0 포함)이 위쪽에 있으면 y 가 그만큼 바뀐다. 열 목록 밖은 기본 너비.
        let rows = XlsxGrid { row_heights: vec![(0, 40.0), (1, 0.0)], ..grid(&[10.0]) };
        let below = XlsxAnchor::OneCell { from: pt(3, 0.0, 3, 0.0), cx: 0.0, cy: 0.0 };
        assert_eq!(xlsx_anchor_rect(&rows, &below), (10.0 + 64.0 * 2.0, 40.0 + 0.0 + 20.0, 0.0, 0.0));
    }

    #[test]
    fn xlsx_drawing_grows_grid_past_content() {
        let pic = |x: f64, y: f64, w: f64, h: f64| XlsxDrawing { x, y, w, h, body: XlsxDrawingBody::Pic { part: String::new(), mime: String::new() } };
        let g = grid(&[64.0, 64.0]);
        // 내용은 2열 × 3행(128 × 60px). 그림 오른쪽 끝 300 → 64px 열 3개(128 → 320), 아래 끝 95 → 20px 행 2개(60 → 100).
        assert_eq!(xlsx_grid_growth_for_drawings(&g, &[pic(200.0, 10.0, 100.0, 85.0)], 2, 3, 1_024), (3, 2));
        assert_eq!(xlsx_grid_growth_for_drawings(&g, &[pic(0.0, 0.0, 128.0, 60.0)], 2, 3, 1_024), (0, 0), "내용 안이면 그대로");
        assert_eq!(xlsx_grid_growth_for_drawings(&g, &[pic(200.0, 0.0, 100.0, 10.0)], 2, 3, 3), (1, 0), "열 상한을 넘지 않는다");
        assert_eq!(xlsx_grid_growth_for_drawings(&g, &[], 2, 3, 1_024), (0, 0));
    }

    #[test]
    fn xlsx_drawing_parse_anchor_and_object() {
        let xml = r#"<xdr:wsDr xmlns:xdr="x" xmlns:a="a" xmlns:r="r" xmlns:mc="mc">
<xdr:twoCellAnchor><xdr:from><xdr:col>1</xdr:col><xdr:colOff>95250</xdr:colOff><xdr:row>2</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from>
<xdr:to><xdr:col>2</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>5</xdr:row><xdr:rowOff>190500</xdr:rowOff></xdr:to>
<xdr:pic><xdr:blipFill><a:blip r:embed="rId1"/></xdr:blipFill></xdr:pic><xdr:clientData/></xdr:twoCellAnchor>
<xdr:oneCellAnchor><xdr:from><xdr:col>0</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>0</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from><xdr:ext cx="952500" cy="476250"/>
<mc:AlternateContent><mc:Choice Requires="a14"><xdr:sp/></mc:Choice><mc:Fallback><xdr:graphicFrame/></mc:Fallback></mc:AlternateContent></xdr:oneCellAnchor>
<xdr:absoluteAnchor><xdr:pos x="0" y="0"/><xdr:ext cx="1" cy="1"/><xdr:sp/></xdr:absoluteAnchor>
<xdr:twoCellAnchor><xdr:from><xdr:col>x</xdr:col></xdr:from></xdr:twoCellAnchor>
</xdr:wsDr>"#;
        let root = parse_ooxml_tree(xml.as_bytes()).unwrap();
        let anchors = &root.children;
        assert_eq!(
            parse_xlsx_anchor(&anchors[0]).unwrap(),
            Some(XlsxAnchor::TwoCell { from: pt(1, 95250.0, 2, 0.0), to: pt(2, 0.0, 5, 190500.0) })
        );
        assert_eq!(anchor_object(&anchors[0]).map(|o| o.name.as_str()), Some("pic"));
        assert_eq!(anchor_object(&anchors[1]).map(|o| o.name.as_str()), Some("graphicFrame"), "Choice 에 없으면 Fallback");
        assert!(anchor_object(&anchors[2]).is_none(), "도형은 계약 밖");
        assert!(parse_xlsx_anchor(&anchors[3]).is_err());
    }
}
