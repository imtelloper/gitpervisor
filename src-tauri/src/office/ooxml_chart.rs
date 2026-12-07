//! 차트 부품(`c:chartSpace`) → `OfficeChart`. 설계 DOCS/office-viewer-design.md 「⑤ 보기 보완 › 차트 — 세 형식 공용」. 값은 캐시(numCache · strCache)에서 읽는다.
//! 쓰는 법: `parse_office_chart(차트 xml, &|색 요소| …, 테마 accent1~6)` — 색 함수는 `a:srgbClr` · `a:schemeClr` … 색 요소 하나를 받아 "#rrggbb" 를 돌려준다.
//! 테마 색은 형식마다 다르므로 호출자가 푼다. DrawingML 테마라면 `pptx_theme::parse_pptx_theme` + `ClrMap::default()` + `resolve_color`, 팔레트는 `PptxTheme::accent_palette()`.

use serde::Serialize;

use super::ooxml_package::{parse_ooxml_tree, OoxmlNode, PartResult};
use crate::i18n::text_office;

#[derive(Debug, Clone, Copy, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum OfficeChartKind {
    Bar,
    Line,
    Area,
    Pie,
    Doughnut,
    Scatter,
    Radar,
    Unsupported,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum OfficeChartGrouping {
    Clustered,
    Stacked,
    PercentStacked,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum OfficeChartLegend {
    Right,
    Left,
    Top,
    Bottom,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct OfficeChart {
    pub kind: OfficeChartKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub horizontal: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub grouping: Option<OfficeChartGrouping>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub categories: Vec<String>,
    pub series: Vec<OfficeChartSeries>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub point_colors: Option<Vec<Option<String>>>,
    pub palette: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub legend: Option<OfficeChartLegend>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub x_title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub y_title: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct OfficeChartSeries {
    pub name: String,
    pub values: Vec<Option<f64>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub x_values: Option<Vec<Option<f64>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// 혼합 차트에서 판 종류와 다를 때만(bar · line · area · scatter).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<OfficeChartKind>,
}

/// 판 요소 이름 → 종류. 3D 는 같은 2D 로, ofPie → pie, bubble → scatter(크기 무시).
fn chart_kind_of(name: &str) -> Option<OfficeChartKind> {
    Some(match name {
        "barChart" | "bar3DChart" => OfficeChartKind::Bar,
        "lineChart" | "line3DChart" => OfficeChartKind::Line,
        "areaChart" | "area3DChart" => OfficeChartKind::Area,
        "pieChart" | "pie3DChart" | "ofPieChart" => OfficeChartKind::Pie,
        "doughnutChart" => OfficeChartKind::Doughnut,
        "scatterChart" | "bubbleChart" => OfficeChartKind::Scatter,
        "radarChart" => OfficeChartKind::Radar,
        "stockChart" | "surfaceChart" | "surface3DChart" => OfficeChartKind::Unsupported,
        _ => return None,
    })
}

fn val_of<'a>(node: &'a OoxmlNode, child: &str) -> Option<&'a str> {
    node.child(child).and_then(|c| c.attr("val"))
}

/// `c:title` · 축 제목의 글 — rich text 는 run 을 잇고 문단은 " " 로.
fn title_text(title: &OoxmlNode) -> Option<String> {
    let tx = title.child("tx")?;
    let text = match tx.child("rich") {
        Some(rich) => rich
            .children_named("p")
            .map(|p| p.children.iter().filter(|c| c.name == "r" || c.name == "fld").filter_map(|r| r.child("t")).map(|t| t.text.as_str()).collect::<String>())
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" "),
        None => str_points(tx).into_iter().flatten().collect::<Vec<_>>().join(" "),
    };
    (!text.trim().is_empty()).then_some(text)
}

/// strRef/strCache · strLit · numRef/numCache · numLit 의 (ptCount 길이, idx → 값) — 빈 idx 는 None.
fn cache_of(node: &OoxmlNode) -> Option<&OoxmlNode> {
    for name in ["strRef", "numRef"] {
        if let Some(r) = node.child(name) {
            return r.child("strCache").or_else(|| r.child("numCache"));
        }
    }
    node.child("strLit").or_else(|| node.child("numLit")).or_else(|| node.child("strCache")).or_else(|| node.child("numCache"))
}

fn points_in(cache: &OoxmlNode) -> Vec<Option<String>> {
    let count = val_of(cache, "ptCount").and_then(|v| v.parse::<usize>().ok()).unwrap_or(0);
    let pts: Vec<(usize, String)> = cache
        .children_named("pt")
        .filter_map(|p| Some((p.attr("idx")?.parse::<usize>().ok()?, p.child("v").map(|v| v.text.clone()).unwrap_or_default())))
        .collect();
    let len = pts.iter().map(|(i, _)| i + 1).max().unwrap_or(0).max(count).min(100_000);
    let mut out = vec![None; len];
    for (i, v) in pts {
        if i < len {
            out[i] = Some(v);
        }
    }
    out
}

fn str_points(node: &OoxmlNode) -> Vec<Option<String>> {
    // `c:tx` 는 strRef 없이 `c:v` 하나로 오기도 한다.
    if let Some(v) = node.child("v") {
        return vec![Some(v.text.clone())];
    }
    cache_of(node).map(points_in).unwrap_or_default()
}

fn num_points(node: Option<&OoxmlNode>) -> Vec<Option<f64>> {
    // 캐시에 남은 "#N/A" 같은 오류 값은 빈 칸으로 그린다(엑셀 차트도 비운다).
    node.and_then(cache_of).map(|c| points_in(c).into_iter().map(|v| v.and_then(|v| v.trim().parse::<f64>().ok())).collect()).unwrap_or_default()
}

/// 범주. 여러 수준(multiLvlStrRef)이면 바깥 수준 → 안 수준을 " " 로 잇는다. 바깥 수준 글은 다음 글이 나올 때까지 이어 쓴다.
fn categories_of(cat: &OoxmlNode) -> Vec<String> {
    let multi = cat.child("multiLvlStrRef").and_then(|r| r.child("multiLvlStrCache")).or_else(|| cat.child("multiLvlStrLit"));
    let Some(multi) = multi else {
        return str_points(cat).into_iter().map(Option::unwrap_or_default).collect();
    };
    let count = val_of(multi, "ptCount").and_then(|v| v.parse::<usize>().ok()).unwrap_or(0).min(100_000);
    // lvl 의 첫째가 축에 가장 가까운(안쪽) 수준이다.
    let levels: Vec<Vec<Option<String>>> = multi.children_named("lvl").map(points_in).collect();
    (0..count)
        .map(|i| {
            levels
                .iter()
                .rev()
                .filter_map(|lvl| lvl.iter().take(i + 1).rev().find_map(|v| v.clone()))
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect()
}

fn solid_color(sp_pr: Option<&OoxmlNode>, colors: &dyn Fn(&OoxmlNode) -> Option<String>) -> Option<String> {
    let fill = sp_pr?.child("solidFill")?;
    fill.children.first().and_then(colors)
}

fn line_color(sp_pr: Option<&OoxmlNode>, colors: &dyn Fn(&OoxmlNode) -> Option<String>) -> Option<String> {
    solid_color(sp_pr.and_then(|p| p.child("ln")), colors)
}

pub(super) fn parse_office_chart(xml: &[u8], colors: &dyn Fn(&OoxmlNode) -> Option<String>, palette: Vec<String>) -> PartResult<OfficeChart> {
    let root = parse_ooxml_tree(xml)?;
    let mut chart = OfficeChart {
        kind: OfficeChartKind::Unsupported,
        horizontal: None,
        grouping: None,
        title: None,
        categories: Vec::new(),
        series: Vec::new(),
        point_colors: None,
        palette,
        legend: None,
        x_title: None,
        y_title: None,
    };
    // `cx:chartSpace`(새 차트 종류)는 판에 아는 종류가 없어 unsupported 로 남는다.
    let Some(c) = root.child("chart") else { return Ok(chart) };
    let Some(plot) = c.child("plotArea") else { return Ok(chart) };
    let groups: Vec<(&OoxmlNode, OfficeChartKind)> = plot.children.iter().filter_map(|g| Some((g, chart_kind_of(&g.name)?))).collect();
    // 주가 · 표면 차트는 한 판에 섞여 있어도 값만으로는 읽을 수 없는 모양이다 — 통째로 unsupported.
    let Some(&(_, first_kind)) = groups.first() else { return Ok(chart) };
    if groups.iter().any(|(_, k)| *k == OfficeChartKind::Unsupported) {
        return Ok(chart);
    }
    chart.kind = first_kind;
    let first_group = groups[0].0;
    chart.horizontal = (val_of(first_group, "barDir") == Some("bar")).then_some(true);
    chart.grouping = match (val_of(first_group, "grouping"), first_kind) {
        (Some("stacked"), _) => Some(OfficeChartGrouping::Stacked),
        (Some("percentStacked"), _) => Some(OfficeChartGrouping::PercentStacked),
        (Some("clustered"), _) | (Some("standard"), OfficeChartKind::Bar) => Some(OfficeChartGrouping::Clustered),
        _ => None,
    };

    for (group, kind) in &groups {
        for ser in group.children_named("ser") {
            let n = chart.series.len();
            let sp_pr = ser.child("spPr");
            let is_line = matches!(kind, OfficeChartKind::Line | OfficeChartKind::Scatter | OfficeChartKind::Radar);
            let color = if is_line {
                line_color(sp_pr, colors).or_else(|| solid_color(sp_pr, colors))
            } else {
                solid_color(sp_pr, colors)
            };
            let (values, x_values) = if *kind == OfficeChartKind::Scatter {
                (num_points(ser.child("yVal")), Some(num_points(ser.child("xVal"))))
            } else {
                (num_points(ser.child("val")), None)
            };
            if n == 0 {
                if let Some(cat) = ser.child("cat") {
                    chart.categories = categories_of(cat);
                }
                if matches!(kind, OfficeChartKind::Pie | OfficeChartKind::Doughnut) {
                    let mut point_colors: Vec<Option<String>> = vec![None; values.len()];
                    for dpt in ser.children_named("dPt") {
                        let Some(i) = val_of(dpt, "idx").and_then(|v| v.parse::<usize>().ok()) else { continue };
                        if i < point_colors.len() {
                            point_colors[i] = solid_color(dpt.child("spPr"), colors);
                        }
                    }
                    chart.point_colors = point_colors.iter().any(Option::is_some).then_some(point_colors);
                }
            }
            let name = ser
                .child("tx")
                .map(|tx| str_points(tx).into_iter().flatten().collect::<Vec<_>>().join(" "))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| text_office::office_chart_series_name(n + 1));
            let series_kind = (*kind != first_kind
                && matches!(kind, OfficeChartKind::Bar | OfficeChartKind::Line | OfficeChartKind::Area | OfficeChartKind::Scatter))
            .then_some(*kind);
            chart.series.push(OfficeChartSeries { name, values, x_values, color, kind: series_kind });
        }
    }
    if chart.categories.is_empty() {
        let len = chart.series.iter().map(|s| s.values.len()).max().unwrap_or(0);
        chart.categories = (1..=len).map(|i| i.to_string()).collect();
    }

    let auto_deleted = val_of(c, "autoTitleDeleted").is_some_and(|v| v == "1" || v == "true");
    chart.title = match c.child("title").and_then(title_text) {
        Some(t) => Some(t),
        None if !auto_deleted && chart.series.len() == 1 => Some(chart.series[0].name.clone()),
        None => None,
    };
    chart.legend = c.child("legend").map(|l| match val_of(l, "legendPos") {
        Some("l") => OfficeChartLegend::Left,
        Some("t") => OfficeChartLegend::Top,
        Some("b") => OfficeChartLegend::Bottom,
        _ => OfficeChartLegend::Right,
    });
    // 축 제목은 축이 놓인 자리로 가른다(가로 막대 · 분산형도 같은 규칙).
    for ax in plot.children.iter().filter(|a| matches!(a.name.as_str(), "catAx" | "valAx" | "dateAx")) {
        let Some(t) = ax.child("title").and_then(title_text) else { continue };
        match val_of(ax, "axPos") {
            Some("b") | Some("t") => chart.x_title = chart.x_title.take().or(Some(t)),
            _ => chart.y_title = chart.y_title.take().or(Some(t)),
        }
    }
    Ok(chart)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::office::pptx_theme::{parse_pptx_theme, resolve_color, ClrMap, ColorCtx};

    const THEME: &str = r#"<a:theme><a:themeElements><a:clrScheme name="x">
      <a:accent1><a:srgbClr val="4472C4"/></a:accent1><a:accent2><a:srgbClr val="ED7D31"/></a:accent2></a:clrScheme></a:themeElements></a:theme>"#;

    fn parse(plot: &str, extra: &str) -> OfficeChart {
        let theme = parse_pptx_theme(THEME.as_bytes()).unwrap();
        let map = ClrMap::default();
        let ctx = ColorCtx { theme: &theme, clr_map: &map, ph_clr: None };
        let colors = |el: &OoxmlNode| resolve_color(el, &ctx).ok().flatten().map(|c| c.css());
        let xml = format!(r#"<c:chartSpace><c:chart>{extra}<c:plotArea><c:layout/>{plot}</c:plotArea></c:chart></c:chartSpace>"#);
        parse_office_chart(xml.as_bytes(), &colors, vec!["#4472c4".into(), "#ed7d31".into()]).unwrap()
    }

    fn ser(name: &str, vals: &str, cat: &str, sp_pr: &str) -> String {
        format!(
            r#"<c:ser><c:idx val="0"/><c:tx><c:strRef><c:f>S!$B$1</c:f><c:strCache><c:ptCount val="1"/><c:pt idx="0"><c:v>{name}</c:v></c:pt></c:strCache></c:strRef></c:tx>{sp_pr}{cat}<c:val><c:numRef><c:f>S!$B$2:$B$4</c:f><c:numCache><c:formatCode>General</c:formatCode><c:ptCount val="3"/>{vals}</c:numCache></c:numRef></c:val></c:ser>"#
        )
    }

    const CAT: &str = r#"<c:cat><c:strRef><c:strCache><c:ptCount val="3"/><c:pt idx="0"><c:v>A</c:v></c:pt><c:pt idx="1"><c:v>B</c:v></c:pt><c:pt idx="2"><c:v>C</c:v></c:pt></c:strCache></c:strRef></c:cat>"#;
    const VALS: &str = r#"<c:pt idx="0"><c:v>1</c:v></c:pt><c:pt idx="2"><c:v>3.5</c:v></c:pt>"#;

    #[test]
    fn office_chart_bar_line_pie_scatter() {
        let red = r#"<c:spPr><a:solidFill><a:srgbClr val="FF0000"/></a:solidFill></c:spPr>"#;
        let accent2 = r#"<c:spPr><a:solidFill><a:schemeClr val="accent2"/></a:solidFill></c:spPr>"#;
        let bar = format!(
            r#"<c:barChart><c:barDir val="col"/><c:grouping val="clustered"/>{}{}</c:barChart><c:catAx><c:axPos val="b"/><c:title><c:tx><c:rich><a:p><a:r><a:t>Month</a:t></a:r></a:p></c:rich></c:tx></c:title></c:catAx><c:valAx><c:axPos val="l"/></c:valAx>"#,
            ser("S1", VALS, CAT, red),
            ser("S2", VALS, CAT, accent2)
        );
        let title = r#"<c:title><c:tx><c:rich><a:p><a:r><a:t>Sales </a:t></a:r><a:r><a:t>2026</a:t></a:r></a:p></c:rich></c:tx></c:title><c:autoTitleDeleted val="0"/>"#;
        let ch = parse(&bar, &format!(r#"{title}<c:legend><c:legendPos val="r"/></c:legend>"#));
        assert_eq!((ch.kind, ch.horizontal, ch.grouping), (OfficeChartKind::Bar, None, Some(OfficeChartGrouping::Clustered)));
        assert_eq!(ch.categories, vec!["A", "B", "C"]);
        assert_eq!(ch.series.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), vec!["S1", "S2"]);
        assert_eq!(ch.series[0].values, vec![Some(1.0), None, Some(3.5)]);
        assert_eq!(ch.series.iter().map(|s| s.color.as_deref()).collect::<Vec<_>>(), vec![Some("#ff0000"), Some("#ed7d31")]);
        assert_eq!((ch.title.as_deref(), ch.legend, ch.x_title.as_deref(), ch.y_title.as_deref()), (Some("Sales 2026"), Some(OfficeChartLegend::Right), Some("Month"), None));
        assert_eq!(ch.palette, vec!["#4472c4", "#ed7d31"]);

        let ch = parse(&format!(r#"<c:bar3DChart><c:barDir val="bar"/><c:grouping val="stacked"/>{}</c:bar3DChart>"#, ser("Only", VALS, "", "")), "");
        assert_eq!((ch.kind, ch.horizontal, ch.grouping), (OfficeChartKind::Bar, Some(true), Some(OfficeChartGrouping::Stacked)));
        // 제목 없고 계열 하나 → 계열 이름 · 범주가 없으면 1, 2, 3
        assert_eq!((ch.title.as_deref(), ch.categories.clone()), (Some("Only"), vec!["1".to_string(), "2".into(), "3".into()]));
        let ch = parse(&format!(r#"<c:barChart><c:barDir val="col"/>{}</c:barChart>"#, ser("Only", VALS, "", "")), r#"<c:autoTitleDeleted val="1"/>"#);
        assert_eq!(ch.title, None);

        // 막대 + 꺾은선 한 판 → 둘째 계열 kind line, 꺾은선 색은 a:ln
        let line_sp = r#"<c:spPr><a:ln w="28575"><a:solidFill><a:srgbClr val="00FF00"/></a:solidFill></a:ln></c:spPr>"#;
        let combo = format!(
            r#"<c:barChart><c:barDir val="col"/><c:grouping val="clustered"/>{}</c:barChart><c:lineChart><c:grouping val="standard"/>{}</c:lineChart>"#,
            ser("B", VALS, CAT, ""),
            ser("L", VALS, CAT, line_sp)
        );
        let ch = parse(&combo, "");
        assert_eq!(ch.series.iter().map(|s| s.kind).collect::<Vec<_>>(), vec![None, Some(OfficeChartKind::Line)]);
        assert_eq!(ch.series[1].color.as_deref(), Some("#00ff00"));
        let ch = parse(&format!(r#"<c:lineChart><c:grouping val="standard"/>{}</c:lineChart>"#, ser("L", VALS, CAT, line_sp)), "");
        assert_eq!((ch.kind, ch.grouping), (OfficeChartKind::Line, None));

        // 원형 + dPt 색
        let pie = format!(
            r#"<c:pieChart><c:varyColors val="1"/>{}</c:pieChart>"#,
            ser("P", VALS, CAT, "").replace("<c:cat>", r#"<c:dPt><c:idx val="1"/><c:spPr><a:solidFill><a:schemeClr val="accent1"/></a:solidFill></c:spPr></c:dPt><c:cat>"#)
        );
        let ch = parse(&pie, "");
        assert_eq!((ch.kind, ch.point_colors.clone()), (OfficeChartKind::Pie, Some(vec![None, Some("#4472c4".to_string()), None])));

        // 분산형 xVal · yVal
        let scatter = r#"<c:scatterChart><c:scatterStyle val="lineMarker"/><c:ser><c:idx val="0"/>
          <c:xVal><c:numLit><c:ptCount val="2"/><c:pt idx="0"><c:v>1</c:v></c:pt><c:pt idx="1"><c:v>2</c:v></c:pt></c:numLit></c:xVal>
          <c:yVal><c:numRef><c:numCache><c:ptCount val="2"/><c:pt idx="0"><c:v>10</c:v></c:pt><c:pt idx="1"><c:v>20</c:v></c:pt></c:numCache></c:numRef></c:yVal></c:ser></c:scatterChart>"#;
        let ch = parse(scatter, "");
        assert_eq!((ch.kind, ch.series[0].values.clone(), ch.series[0].x_values.clone()), (OfficeChartKind::Scatter, vec![Some(10.0), Some(20.0)], Some(vec![Some(1.0), Some(2.0)])));

        // 주가 차트 · 새 차트 종류(cx)는 unsupported
        assert_eq!(parse(&format!("<c:stockChart>{}</c:stockChart>", ser("S", VALS, CAT, "")), "").kind, OfficeChartKind::Unsupported);
        assert_eq!(parse("", "").kind, OfficeChartKind::Unsupported);

        // 여러 수준 범주 → 바깥 + 안
        let multi = r#"<c:cat><c:multiLvlStrRef><c:multiLvlStrCache><c:ptCount val="3"/>
            <c:lvl><c:pt idx="0"><c:v>Q1</c:v></c:pt><c:pt idx="1"><c:v>Q2</c:v></c:pt><c:pt idx="2"><c:v>Q1</c:v></c:pt></c:lvl>
            <c:lvl><c:pt idx="0"><c:v>2025</c:v></c:pt><c:pt idx="2"><c:v>2026</c:v></c:pt></c:lvl></c:multiLvlStrCache></c:multiLvlStrRef></c:cat>"#;
        let ch = parse(&format!(r#"<c:barChart><c:barDir val="col"/>{}</c:barChart>"#, ser("S", VALS, multi, "")), "");
        assert_eq!(ch.categories, vec!["2025 Q1", "2025 Q2", "2026 Q1"]);
    }
}
