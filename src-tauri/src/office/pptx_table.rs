//! pptx 표(`p:graphicFrame` → `a:tbl`) — 칸 합치기 · 칸 서식 · 표 스타일. 설계 「③ PowerPoint 보기」 파싱 규칙의 표.

use serde::Serialize;

use super::ooxml_package::{OoxmlNode, PartResult};
use super::pptx_text::{build_text_body, PptxAnchor, PptxTextBody, PptxVert, RunStyle, TextEnv};
use super::pptx_theme::{color_in, emu_px, fill_in, flag_attr, num_attr, resolve_color, ColorCtx, LineSpec, PptxFill, PptxLine};

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PptxTableRow {
    pub height: f64,
    pub cells: Vec<PptxCell>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PptxCell {
    pub text: PptxTextBody,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub col_span: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub row_span: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fill: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub border_top: Option<PptxCellBorder>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub border_right: Option<PptxCellBorder>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub border_bottom: Option<PptxCellBorder>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub border_left: Option<PptxCellBorder>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct PptxCellBorder {
    pub color: String,
    pub width: f64,
}

/// 위 · 오른 · 아래 · 왼. Some(None) = 명시적으로 없음.
type Borders = [Option<Option<PptxLine>>; 4];

/// 표 스타일의 한 부분(wholeTbl · band1H · firstRow) — 그 부분이 덮는 칸 영역의 바깥 변과 안쪽 선.
#[derive(Debug, Clone, Default)]
struct TableStylePart {
    fill: Option<Option<String>>,
    top: Option<Option<PptxLine>>,
    right: Option<Option<PptxLine>>,
    bottom: Option<Option<PptxLine>>,
    left: Option<Option<PptxLine>>,
    inside_h: Option<Option<PptxLine>>,
    inside_v: Option<Option<PptxLine>>,
    text_color: Option<String>,
    bold: Option<bool>,
}

impl TableStylePart {
    fn read(part: &OoxmlNode, ctx: &ColorCtx) -> PartResult<TableStylePart> {
        let mut s = TableStylePart::default();
        if let Some(tx) = part.child("tcTxStyle") {
            s.bold = flag_attr(tx, "b");
            s.text_color = match color_in(tx, ctx)? {
                Some(c) => Some(c.css()),
                None => match tx.child("fontRef") {
                    Some(f) => color_in(f, ctx)?.map(|c| c.css()),
                    None => None,
                },
            };
        }
        let Some(tc) = part.child("tcStyle") else { return Ok(s) };
        if let Some(fill) = tc.child("fill") {
            s.fill = match fill_in(fill, ctx, no_rels())? {
                Some(f) => Some(fill_color(f)),
                // fillRef 는 테마 채우기 대신 참조 색만 쓴다(표 칸은 단색뿐이다).
                None => match fill.child("fillRef") {
                    Some(r) => Some(color_in(r, ctx)?.map(|c| c.css())),
                    None => None,
                },
            };
        }
        if let Some(bdr) = tc.child("tcBdr") {
            let side = |name: &str| -> PartResult<Option<Option<PptxLine>>> {
                let Some(edge) = bdr.child(name) else { return Ok(None) };
                match (edge.child("ln"), edge.child("lnRef")) {
                    (Some(ln), _) => Ok(LineSpec::read(ln, ctx)?.explicit()),
                    (None, Some(r)) => Ok(LineSpec::from_style_ref(r, ctx)?.explicit()),
                    (None, None) => Ok(None),
                }
            };
            (s.top, s.right, s.bottom, s.left) = (side("top")?, side("right")?, side("bottom")?, side("left")?);
            (s.inside_h, s.inside_v) = (side("insideH")?, side("insideV")?);
        }
        Ok(s)
    }

    /// 이 부분이 덮는 영역에서 칸이 어느 변에 닿는가 → 칸의 네 변.
    fn borders(&self, at_top: bool, at_right: bool, at_bottom: bool, at_left: bool) -> Borders {
        let pick = |edge: bool, outer: &Option<Option<PptxLine>>, inner: &Option<Option<PptxLine>>| {
            if edge { outer.clone() } else { inner.clone() }
        };
        [
            pick(at_top, &self.top, &self.inside_h),
            pick(at_right, &self.right, &self.inside_v),
            pick(at_bottom, &self.bottom, &self.inside_h),
            pick(at_left, &self.left, &self.inside_v),
        ]
    }
}

fn no_rels() -> super::pptx_theme::PartRels<'static> {
    super::pptx_theme::PartRels { dir: "", rels: &[] }
}

fn fill_color(fill: Option<PptxFill>) -> Option<String> {
    match fill? {
        PptxFill::Solid { color } => Some(color),
        PptxFill::Gradient { stops, .. } => stops.into_iter().next().map(|s| s.color),
        PptxFill::Image { .. } => None,
    }
}

struct TableStyle {
    whole: TableStylePart,
    band1_h: TableStylePart,
    first_row: TableStylePart,
}

fn scheme(val: &str, tint: Option<u32>) -> OoxmlNode {
    let children = tint
        .map(|t| OoxmlNode { name: "tint".into(), attrs: vec![("val".into(), t.to_string())], ..Default::default() })
        .into_iter()
        .collect();
    OoxmlNode { name: "schemeClr".into(), attrs: vec![("val".into(), val.into())], children, ..Default::default() }
}

/// 파일에 없는 스타일(PowerPoint 는 내장 스타일을 안 적는다)은 "보통 스타일 2 - 강조 1" 로 그린다(설계).
fn medium_style_2_accent_1(ctx: &ColorCtx) -> PartResult<TableStyle> {
    let css = |val: &str, tint: Option<u32>| -> PartResult<Option<String>> { Ok(resolve_color(&scheme(val, tint), ctx)?.map(|c| c.css())) };
    let line = css("lt1", None)?.map(|color| PptxLine { color, width: emu_px(12700.0), dash: None, head_arrow: None, tail_arrow: None });
    let all = Some(line);
    Ok(TableStyle {
        whole: TableStylePart {
            fill: Some(css("accent1", Some(20000))?),
            top: all.clone(),
            right: all.clone(),
            bottom: all.clone(),
            left: all.clone(),
            inside_h: all.clone(),
            inside_v: all,
            ..Default::default()
        },
        band1_h: TableStylePart { fill: Some(css("accent1", Some(40000))?), ..Default::default() },
        first_row: TableStylePart { fill: Some(css("accent1", None)?), text_color: css("lt1", None)?, bold: Some(true), ..Default::default() },
    })
}

fn find_table_style(styles: Option<&OoxmlNode>, id: &str, ctx: &ColorCtx) -> PartResult<TableStyle> {
    let Some(found) = styles.and_then(|s| s.children_named("tblStyle").find(|t| t.attr("styleId") == Some(id))) else {
        return medium_style_2_accent_1(ctx);
    };
    let part = |name: &str| -> PartResult<TableStylePart> {
        found.child(name).map(|p| TableStylePart::read(p, ctx)).transpose().map(Option::unwrap_or_default)
    };
    Ok(TableStyle { whole: part("wholeTbl")?, band1_h: part("band1H")?, first_row: part("firstRow")? })
}

fn set<T: Clone>(dst: &mut Option<T>, src: &Option<T>) {
    if src.is_some() {
        dst.clone_from(src);
    }
}

fn border_out(line: Option<Option<PptxLine>>) -> Option<PptxCellBorder> {
    line.flatten().map(|l| PptxCellBorder { color: l.color, width: l.width })
}

/// (열 너비들, 행들). `table_styles` 는 `ppt/tableStyles.xml` 의 루트, `text_lst` 는 표 글자의 상속(defaultTextStyle → otherStyle).
pub(super) fn build_table(
    tbl: &OoxmlNode,
    table_styles: Option<&OoxmlNode>,
    text_lst: &[&OoxmlNode],
    env: &TextEnv,
) -> PartResult<(Vec<f64>, Vec<PptxTableRow>)> {
    let ctx = env.ctx;
    let mut col_widths = Vec::new();
    if let Some(grid) = tbl.child("tblGrid") {
        for col in grid.children_named("gridCol") {
            col_widths.push(emu_px(num_attr(col, "w")?.unwrap_or(0.0)));
        }
    }
    let tbl_pr = tbl.child("tblPr");
    let on = |key: &str| tbl_pr.and_then(|p| flag_attr(p, key)).unwrap_or(false);
    let (first_row, band_row) = (on("firstRow"), on("bandRow"));
    let style = match tbl_pr.and_then(|p| p.child("tableStyleId")).map(|n| n.text.trim()).filter(|t| !t.is_empty()) {
        Some(id) => Some(find_table_style(table_styles, id, ctx)?),
        None => None,
    };

    let rows: Vec<&OoxmlNode> = tbl.children_named("tr").collect();
    let (row_count, col_count) = (rows.len(), col_widths.len().max(1));
    let mut out = Vec::with_capacity(row_count);
    for (r, tr) in rows.iter().enumerate() {
        let mut cells = Vec::new();
        for (c, tc) in tr.children_named("tc").enumerate() {
            if flag_attr(tc, "hMerge") == Some(true) || flag_attr(tc, "vMerge") == Some(true) {
                continue;
            }
            let col_span = num_attr(tc, "gridSpan")?.map(|v| v as u32).filter(|v| *v > 1);
            let row_span = num_attr(tc, "rowSpan")?.map(|v| v as u32).filter(|v| *v > 1);
            let last_col = c + col_span.unwrap_or(1) as usize >= col_count;
            let last_row = r + row_span.unwrap_or(1) as usize >= row_count;

            // wholeTbl → band1H(짝수째 행) → firstRow 순으로 겹친다(설계).
            let mut fill: Option<Option<String>> = None;
            let mut borders: Borders = Default::default();
            let mut run = RunStyle::default();
            if let Some(style) = &style {
                let mut layer = |part: &TableStylePart, b: Borders| {
                    set(&mut fill, &part.fill);
                    for (dst, src) in borders.iter_mut().zip(b.iter()) {
                        set(dst, src);
                    }
                    set(&mut run.color, &part.text_color);
                    set(&mut run.bold, &part.bold);
                };
                layer(&style.whole, style.whole.borders(r == 0, last_col, last_row, c == 0));
                if band_row && (r + 1) % 2 == 0 {
                    layer(&style.band1_h, style.band1_h.borders(true, last_col, true, c == 0));
                }
                if first_row && r == 0 {
                    layer(&style.first_row, style.first_row.borders(true, last_col, true, c == 0));
                }
            }

            let tc_pr = tc.child("tcPr");
            if let Some(pr) = tc_pr {
                if let Some(f) = fill_in(pr, ctx, env.rels)? {
                    fill = Some(fill_color(f));
                }
                for (dst, name) in borders.iter_mut().zip(["lnT", "lnR", "lnB", "lnL"]) {
                    if let Some(ln) = pr.child(name) {
                        set(dst, &LineSpec::read(ln, ctx)?.explicit());
                    }
                }
            }

            let mut text = match tc.child("txBody") {
                Some(tx) => build_text_body(tx, text_lst, &[], &run, env)?,
                None => build_text_body(&OoxmlNode::default(), text_lst, &[], &run, env)?,
            };
            let mar = |key: &str, default: f64| -> PartResult<f64> {
                Ok(emu_px(match tc_pr {
                    Some(pr) => num_attr(pr, key)?.unwrap_or(default),
                    None => default,
                }))
            };
            text.insets = [mar("marL", 91440.0)?, mar("marT", 45720.0)?, mar("marR", 91440.0)?, mar("marB", 45720.0)?];
            text.anchor = match tc_pr.and_then(|p| p.attr("anchor")) {
                Some("ctr") => PptxAnchor::Middle,
                Some("b") => PptxAnchor::Bottom,
                _ => PptxAnchor::Top,
            };
            text.vert = match tc_pr.and_then(|p| p.attr("vert")) {
                Some("vert") => Some(PptxVert::Vert),
                Some("vert270") => Some(PptxVert::Vert270),
                Some("eaVert") => Some(PptxVert::EaVert),
                _ => None,
            };
            let [top, right, bottom, left] = borders;
            cells.push(PptxCell {
                text,
                col_span,
                row_span,
                fill: fill.flatten(),
                border_top: border_out(top),
                border_right: border_out(right),
                border_bottom: border_out(bottom),
                border_left: border_out(left),
            });
        }
        out.push(PptxTableRow { height: emu_px(num_attr(tr, "h")?.unwrap_or(0.0)), cells });
    }
    Ok((col_widths, out))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::office::ooxml_package::parse_ooxml_tree;
    use crate::office::pptx_text::PptxRun;
    use crate::office::pptx_theme::{parse_pptx_theme, ClrMap, PartRels};

    const THEME: &str = r#"<a:theme><a:themeElements><a:clrScheme name="x">
      <a:dk1><a:srgbClr val="000000"/></a:dk1><a:lt1><a:srgbClr val="FFFFFF"/></a:lt1><a:accent1><a:srgbClr val="4472C4"/></a:accent1><a:accent2><a:srgbClr val="ED7D31"/></a:accent2>
      </a:clrScheme></a:themeElements></a:theme>"#;

    fn table(tbl: &str, styles: Option<&str>) -> (Vec<f64>, Vec<PptxTableRow>) {
        let theme = parse_pptx_theme(THEME.as_bytes()).unwrap();
        let map = ClrMap::default();
        let ctx = ColorCtx { theme: &theme, clr_map: &map, ph_clr: None };
        let env = TextEnv { ctx: &ctx, rels: PartRels { dir: "ppt/slides/", rels: &[] }, slide_num: 1, addressable: false };
        let styles = styles.map(|s| parse_ooxml_tree(s.as_bytes()).unwrap());
        build_table(&parse_ooxml_tree(tbl.as_bytes()).unwrap(), styles.as_ref(), &[], &env).unwrap()
    }

    fn cell(text: &str, attrs: &str, pr: &str) -> String {
        format!(r#"<a:tc{attrs}><a:txBody><a:bodyPr/><a:p><a:r><a:t>{text}</a:t></a:r></a:p></a:txBody><a:tcPr{pr}</a:tc>"#)
    }

    fn run_of(c: &PptxCell) -> &crate::office::pptx_text::PptxTextRun {
        match &c.text.paragraphs[0].runs[0] {
            PptxRun::Text(t) => t,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn pptx_table_merges_and_cell_props() {
        let tbl = format!(
            r#"<a:tbl><a:tblPr/><a:tblGrid><a:gridCol w="952500"/><a:gridCol w="1905000"/></a:tblGrid>
              <a:tr h="381000">{}{}</a:tr>
              <a:tr h="381000">{}{}</a:tr>
              <a:tr h="381000">{}{}</a:tr></a:tbl>"#,
            cell("wide", r#" gridSpan="2""#, "/>"),
            cell("", r#" hMerge="1""#, "/>"),
            cell("tall", r#" rowSpan="2""#, r#" marL="0" anchor="ctr"><a:lnB w="25400"><a:solidFill><a:srgbClr val="FF0000"/></a:solidFill></a:lnB><a:solidFill><a:srgbClr val="00FF00"/></a:solidFill></a:tcPr>"#),
            cell("b", "", "/>"),
            cell("", r#" vMerge="1""#, "/>"),
            cell("c", "", "/>"),
        );
        let (cols, rows) = table(&tbl, None);
        assert_eq!(cols, vec![100.0, 200.0]);
        assert_eq!(rows.iter().map(|r| r.cells.len()).collect::<Vec<_>>(), vec![1, 2, 1]);
        assert_eq!((rows[0].height, rows[0].cells[0].col_span), (40.0, Some(2)));
        let tall = &rows[1].cells[0];
        assert_eq!((tall.row_span, tall.fill.as_deref()), (Some(2), Some("#00ff00")));
        assert_eq!(tall.border_bottom, Some(PptxCellBorder { color: "#ff0000".into(), width: 2.67 }));
        assert_eq!((tall.text.insets, tall.text.anchor), ([0.0, 4.8, 9.6, 4.8], PptxAnchor::Middle));
        assert_eq!(run_of(&rows[2].cells[0]).text, "c");
        assert_eq!(rows[2].cells[0].fill, None);
    }

    #[test]
    fn pptx_table_styles_builtin_and_file() {
        let rows3 = format!(
            r#"<a:tblGrid><a:gridCol w="952500"/></a:tblGrid><a:tr h="1">{}</a:tr><a:tr h="1">{}</a:tr><a:tr h="1">{}</a:tr></a:tbl>"#,
            cell("h", "", "/>"),
            cell("1", "", "/>"),
            cell("2", "", "/>")
        );
        // 파일에 없는 스타일 id → 보통 스타일 2 - 강조 1
        let tbl = format!(r#"<a:tbl><a:tblPr firstRow="1" bandRow="1"><a:tableStyleId>{{5C22544A-7EE6-4342-B048-85BDC9FD1C3A}}</a:tableStyleId></a:tblPr>{rows3}"#);
        let (_, rows) = table(&tbl, None);
        let head = &rows[0].cells[0];
        assert_eq!(head.fill.as_deref(), Some("#4472c4"));
        assert_eq!((run_of(head).color.as_deref(), run_of(head).bold), (Some("#ffffff"), Some(true)));
        // 둘째 행(짝수째) = 줄무늬 tint 40% · 셋째 행 = 바탕 tint 20%
        assert_eq!(rows[1].cells[0].fill.as_deref(), Some("#b4c7e7"));
        assert_eq!(rows[2].cells[0].fill.as_deref(), Some("#dae3f3"));
        assert_eq!(run_of(&rows[1].cells[0]).bold, None);
        assert_eq!(rows[2].cells[0].border_left, Some(PptxCellBorder { color: "#ffffff".into(), width: 1.33 }));

        let styles = r#"<a:tblStyleLst def="{X}"><a:tblStyle styleId="{X}" styleName="mine">
          <a:wholeTbl><a:tcTxStyle><a:schemeClr val="dk1"/></a:tcTxStyle><a:tcStyle><a:tcBdr><a:bottom><a:ln w="12700"><a:solidFill><a:srgbClr val="111111"/></a:solidFill></a:ln></a:bottom>
            <a:insideH><a:ln><a:noFill/></a:ln></a:insideH></a:tcBdr><a:fill><a:solidFill><a:srgbClr val="EEEEEE"/></a:solidFill></a:fill></a:tcStyle></a:wholeTbl>
          <a:firstRow><a:tcTxStyle b="on"><a:schemeClr val="lt1"/></a:tcTxStyle><a:tcStyle><a:fill><a:solidFill><a:schemeClr val="accent2"/></a:solidFill></a:fill></a:tcStyle></a:firstRow>
          </a:tblStyle></a:tblStyleLst>"#;
        let tbl = format!(r#"<a:tbl><a:tblPr firstRow="1"><a:tableStyleId>{{X}}</a:tableStyleId></a:tblPr>{rows3}"#);
        let (_, rows) = table(&tbl, Some(styles));
        assert_eq!((rows[0].cells[0].fill.as_deref(), run_of(&rows[0].cells[0]).bold), (Some("#ed7d31"), Some(true)));
        assert_eq!((rows[1].cells[0].fill.as_deref(), run_of(&rows[1].cells[0]).color.as_deref()), (Some("#eeeeee"), Some("#000000")));
        // 바깥 아래 변은 마지막 행에만, 안쪽 가로선은 noFill
        assert_eq!(rows[1].cells[0].border_bottom, None);
        assert_eq!(rows[2].cells[0].border_bottom.as_ref().map(|b| b.color.as_str()), Some("#111111"));
        // tableStyleId 가 없으면 스타일 없음
        let (_, rows) = table(&format!("<a:tbl><a:tblPr firstRow=\"1\"/>{rows3}"), None);
        assert_eq!(rows[0].cells[0].fill, None);
    }
}
