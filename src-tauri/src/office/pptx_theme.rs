//! pptx 테마 · 색 · 채우기 · 선. 설계 DOCS/office-viewer-design.md 「③ PowerPoint 보기」 파싱 규칙의 색 · 도형 채우기 · 그러데이션.
//! docx 와 달리 pptx 는 테마 색을 미리 계산해 두지 않는다 — 여기서 풀지 않으면 색이 통째로 빠진다.

use std::collections::HashMap;

use serde::Serialize;

use super::docx_styles::{parse_theme_fonts, ThemeFonts};
use super::ooxml_color::{hex_rgb, hsl_to_rgb, rgb_to_hsl, unit_to_byte};
use super::ooxml_package::{parse_f64, parse_ooxml_tree, resolve_part, OoxmlNode, PartResult, Rel};

const THEME_COLOR_SLOTS: [&str; 12] =
    ["dk1", "lt1", "dk2", "lt2", "accent1", "accent2", "accent3", "accent4", "accent5", "accent6", "hlink", "folHlink"];

pub(super) const EMU_PER_PX: f64 = 9525.0;

/// EMU → px, 소수 둘째 자리 반올림(계약).
pub(super) fn emu_px(emu: f64) -> f64 {
    round2(emu / EMU_PER_PX)
}

pub(super) fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

pub(super) fn num_attr(node: &OoxmlNode, key: &str) -> PartResult<Option<f64>> {
    node.attr(key).map(|v| parse_f64(v, key)).transpose()
}

/// ST_Percentage — 보통 1/1000 % 정수("90000")지만 Strict 파일은 "90%" 로 쓴다. 비율(0.9)로 돌려준다.
pub(super) fn pct_value(v: &str, what: &str) -> PartResult<f64> {
    match v.trim().strip_suffix('%') {
        Some(p) => Ok(parse_f64(p, what)? / 100.0),
        None => Ok(parse_f64(v, what)? / 100_000.0),
    }
}

pub(super) fn pct_attr(node: &OoxmlNode, key: &str) -> PartResult<Option<f64>> {
    node.attr(key).map(|v| pct_value(v, key)).transpose()
}

pub(super) fn flag_attr(node: &OoxmlNode, key: &str) -> Option<bool> {
    node.attr(key).map(|v| v == "1" || v == "true" || v == "on")
}

// ───────────────────────── 테마 ─────────────────────────

#[derive(Debug, Default)]
pub(super) struct PptxTheme {
    colors: HashMap<String, (u8, u8, u8)>,
    pub fonts: ThemeFonts,
    fill_styles: Vec<OoxmlNode>,
    line_styles: Vec<OoxmlNode>,
    bg_fill_styles: Vec<OoxmlNode>,
}

impl PptxTheme {
    /// 차트 팔레트 — accent1~6 (테마에 없는 칸은 건너뛴다).
    pub(super) fn accent_palette(&self) -> Vec<String> {
        THEME_COLOR_SLOTS[4..10]
            .iter()
            .filter_map(|slot| self.colors.get(*slot))
            .map(|(r, g, b)| format!("#{r:02x}{g:02x}{b:02x}"))
            .collect()
    }
}

pub(super) fn parse_pptx_theme(xml: &[u8]) -> PartResult<PptxTheme> {
    let root = parse_ooxml_tree(xml)?;
    let mut theme = PptxTheme { fonts: parse_theme_fonts(xml)?, ..Default::default() };
    if let Some(scheme) = root.path(&["themeElements", "clrScheme"]) {
        for slot in scheme.children.iter().filter(|c| THEME_COLOR_SLOTS.contains(&c.name.as_str())) {
            let hex = slot.child("srgbClr").and_then(|c| c.attr("val")).or_else(|| slot.child("sysClr").and_then(|c| c.attr("lastClr")));
            if let Some(rgb) = hex.and_then(hex_rgb) {
                theme.colors.insert(slot.name.clone(), rgb);
            }
        }
    }
    if let Some(fmt) = root.path(&["themeElements", "fmtScheme"]) {
        let list = |name: &str| fmt.child(name).map(|l| l.children.clone()).unwrap_or_default();
        theme.fill_styles = list("fillStyleLst");
        theme.line_styles = list("lnStyleLst");
        theme.bg_fill_styles = list("bgFillStyleLst");
    }
    Ok(theme)
}

/// 마스터 `p:clrMap`(또는 `a:overrideClrMapping`) — bg1 · tx1 · bg2 · tx2 … → 테마 색 칸 이름.
#[derive(Debug, Clone)]
pub(super) struct ClrMap(HashMap<String, String>);

impl Default for ClrMap {
    fn default() -> Self {
        let pairs = [("bg1", "lt1"), ("tx1", "dk1"), ("bg2", "lt2"), ("tx2", "dk2")];
        ClrMap(pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect())
    }
}

impl ClrMap {
    pub(super) fn from_node(node: &OoxmlNode) -> ClrMap {
        let mut map = ClrMap::default();
        for (k, v) in &node.attrs {
            map.0.insert(k.clone(), v.clone());
        }
        map
    }

    fn slot<'a>(&'a self, name: &'a str) -> &'a str {
        self.0.get(name).map(String::as_str).unwrap_or(name)
    }
}

// ───────────────────────── 색 ─────────────────────────

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Rgba {
    r: f64,
    g: f64,
    b: f64,
    a: f64,
}

impl Rgba {
    fn from_rgb((r, g, b): (u8, u8, u8)) -> Rgba {
        Rgba { r: r as f64 / 255.0, g: g as f64 / 255.0, b: b as f64 / 255.0, a: 1.0 }
    }

    /// `"#rrggbb"`, 투명도가 있으면 `"#rrggbbaa"`.
    pub(super) fn css(&self) -> String {
        let rgb = format!("#{:02x}{:02x}{:02x}", unit_to_byte(self.r), unit_to_byte(self.g), unit_to_byte(self.b));
        match unit_to_byte(self.a) {
            255 => rgb,
            a => format!("{rgb}{a:02x}"),
        }
    }
}

pub(super) struct ColorCtx<'a> {
    pub theme: &'a PptxTheme,
    pub clr_map: &'a ClrMap,
    /// `phClr` — 스타일 참조(fillRef · lnRef · bgRef)가 준 색.
    pub ph_clr: Option<Rgba>,
}

impl<'a> ColorCtx<'a> {
    pub(super) fn with_ph(&self, ph_clr: Option<Rgba>) -> ColorCtx<'a> {
        ColorCtx { theme: self.theme, clr_map: self.clr_map, ph_clr }
    }
}

const COLOR_ELEMENTS: [&str; 6] = ["srgbClr", "schemeClr", "sysClr", "prstClr", "scrgbClr", "hslClr"];

pub(super) fn color_child(parent: &OoxmlNode) -> Option<&OoxmlNode> {
    parent.children.iter().find(|c| COLOR_ELEMENTS.contains(&c.name.as_str()))
}

fn preset_color(name: &str) -> Option<(u8, u8, u8)> {
    let hex = match name {
        "black" => "000000",
        "white" => "FFFFFF",
        "red" => "FF0000",
        "green" => "008000",
        "lime" => "00FF00",
        "blue" => "0000FF",
        "yellow" => "FFFF00",
        "cyan" | "aqua" => "00FFFF",
        "magenta" | "fuchsia" => "FF00FF",
        "gray" | "grey" => "808080",
        "darkGray" | "dkGray" => "A9A9A9",
        "lightGray" | "ltGray" => "D3D3D3",
        "silver" => "C0C0C0",
        "orange" => "FFA500",
        "purple" => "800080",
        "navy" => "000080",
        "maroon" => "800000",
        "olive" => "808000",
        "teal" => "008080",
        _ => return None,
    };
    hex_rgb(hex)
}

/// scRGB(선형) → sRGB 감마.
fn linear_to_srgb(v: f64) -> f64 {
    let v = v.clamp(0.0, 1.0);
    if v <= 0.003_130_8 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    }
}

/// 색 요소(`a:srgbClr` …) 하나 → 변형까지 적용한 색. 못 푸는 색(테마에 없는 칸 등)은 None.
pub(super) fn resolve_color(el: &OoxmlNode, ctx: &ColorCtx) -> PartResult<Option<Rgba>> {
    let base = match el.name.as_str() {
        "srgbClr" => el.attr("val").and_then(hex_rgb).map(Rgba::from_rgb),
        "sysClr" => el.attr("lastClr").and_then(hex_rgb).map(Rgba::from_rgb),
        "prstClr" => el.attr("val").and_then(preset_color).map(Rgba::from_rgb),
        "schemeClr" => match el.attr("val") {
            Some("phClr") => ctx.ph_clr,
            Some(name) => ctx.theme.colors.get(ctx.clr_map.slot(name)).copied().map(Rgba::from_rgb),
            None => None,
        },
        "scrgbClr" => {
            let ch = |k: &str| -> PartResult<f64> { Ok(linear_to_srgb(pct_attr(el, k)?.unwrap_or(0.0))) };
            Some(Rgba { r: ch("r")?, g: ch("g")?, b: ch("b")?, a: 1.0 })
        }
        "hslClr" => {
            let hue = num_attr(el, "hue")?.unwrap_or(0.0) / 60_000.0 / 360.0;
            let (r, g, b) = hsl_to_rgb(hue, pct_attr(el, "sat")?.unwrap_or(0.0), pct_attr(el, "lum")?.unwrap_or(0.0));
            Some(Rgba { r, g, b, a: 1.0 })
        }
        _ => None,
    };
    let Some(mut c) = base else { return Ok(None) };
    // 변형은 적힌 순서대로. 나머지(satMod · hueOff …)는 무시한다(설계).
    for t in &el.children {
        let Some(v) = t.attr("val") else { continue };
        let lum = |c: &mut Rgba, f: &dyn Fn(f64) -> f64| {
            let (h, s, l) = rgb_to_hsl(c.r, c.g, c.b);
            let (r, g, b) = hsl_to_rgb(h, s, f(l));
            (c.r, c.g, c.b) = (r, g, b);
        };
        match t.name.as_str() {
            "lumMod" => {
                let m = pct_value(v, "lumMod")?;
                lum(&mut c, &|l| l * m);
            }
            "lumOff" => {
                let o = pct_value(v, "lumOff")?;
                lum(&mut c, &|l| l + o);
            }
            "tint" => {
                let k = pct_value(v, "tint")?.clamp(0.0, 1.0);
                (c.r, c.g, c.b) = (c.r * k + 1.0 - k, c.g * k + 1.0 - k, c.b * k + 1.0 - k);
            }
            "shade" => {
                let k = pct_value(v, "shade")?.clamp(0.0, 1.0);
                (c.r, c.g, c.b) = (c.r * k, c.g * k, c.b * k);
            }
            "alpha" => c.a = pct_value(v, "alpha")?.clamp(0.0, 1.0),
            _ => {}
        }
    }
    Ok(Some(c))
}

/// 부모(`a:solidFill` · `a:fontRef` …) 안의 첫 색 요소를 푼다.
pub(super) fn color_in(parent: &OoxmlNode, ctx: &ColorCtx) -> PartResult<Option<Rgba>> {
    match color_child(parent) {
        Some(el) => resolve_color(el, ctx),
        None => Ok(None),
    }
}

pub(super) fn css_in(parent: &OoxmlNode, ctx: &ColorCtx) -> PartResult<Option<String>> {
    Ok(color_in(parent, ctx)?.map(|c| c.css()))
}

// ───────────────────────── 부품 rels ─────────────────────────

/// 그 도형이 적힌 부품(슬라이드 · 레이아웃 · 마스터)의 rels — 마스터 로고를 슬라이드 rels 로 풀면 엉뚱한 그림이 나온다.
#[derive(Clone, Copy)]
pub(super) struct PartRels<'a> {
    pub dir: &'a str,
    pub rels: &'a [Rel],
}

impl PartRels<'_> {
    /// r:embed → (zip 부품 경로, mime). 외부 링크 그림은 None.
    pub(super) fn media(&self, rid: &str) -> Option<(String, String)> {
        let rel = self.rels.iter().find(|r| r.id == rid && !r.external)?;
        let part = resolve_part(self.dir, &rel.target);
        let mime = drawable_mime(&part).to_string();
        Some((part, mime))
    }

    /// 하이퍼링크 — External Target 만. 슬라이드 이동(내부 rels)은 링크로 만들지 않는다.
    pub(super) fn external_link(&self, rid: &str) -> Option<String> {
        self.rels.iter().find(|r| r.id == rid && r.external).map(|r| r.target.clone())
    }
}

/// 화면(WebView)이 그릴 수 있는 형식만 — emf · wmf · tiff 는 "" 로 줘 자리 표시 상자가 되게 한다.
fn drawable_mime(part: &str) -> &'static str {
    match part.rsplit('.').next().unwrap_or("").to_ascii_lowercase().as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" | "jpe" => "image/jpeg",
        "gif" => "image/gif",
        "bmp" => "image/bmp",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        _ => "",
    }
}

// ───────────────────────── 채우기 ─────────────────────────

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum PptxFill {
    Solid { color: String },
    Gradient { angle: f64, stops: Vec<PptxGradientStop> },
    Image { part: String, mime: String },
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct PptxGradientStop {
    pub pos: f64,
    pub color: String,
}

const FILL_ELEMENTS: [&str; 6] = ["noFill", "solidFill", "gradFill", "blipFill", "pattFill", "grpFill"];

/// 부모(`a:spPr` · `p:bgPr` · `a:tcPr`) 안의 채우기. 바깥 None = 적혀 있지 않음(상속 · 스타일로 넘어간다), Some(None) = 채우기 없음.
pub(super) fn fill_in(parent: &OoxmlNode, ctx: &ColorCtx, rels: PartRels) -> PartResult<Option<Option<PptxFill>>> {
    match parent.children.iter().find(|c| FILL_ELEMENTS.contains(&c.name.as_str())) {
        Some(el) => fill_element(el, ctx, rels).map(Some),
        None => Ok(None),
    }
}

fn fill_element(el: &OoxmlNode, ctx: &ColorCtx, rels: PartRels) -> PartResult<Option<PptxFill>> {
    Ok(match el.name.as_str() {
        "solidFill" => css_in(el, ctx)?.map(|color| PptxFill::Solid { color }),
        "gradFill" => gradient(el, ctx)?,
        "blipFill" => el
            .child("blip")
            .and_then(|b| b.rel_attr("embed"))
            .and_then(|rid| rels.media(rid))
            .map(|(part, mime)| PptxFill::Image { part, mime }),
        // 무늬는 범위 밖 — 앞색 단색으로 근사한다(투명하게 두면 도형이 사라진다).
        "pattFill" => match el.child("fgClr") {
            Some(fg) => css_in(fg, ctx)?.map(|color| PptxFill::Solid { color }),
            None => None,
        },
        // noFill, 그리고 그룹 채우기(grpFill — 그룹의 채우기를 물려받는 것)는 그리지 않는다.
        _ => None,
    })
}

fn gradient(el: &OoxmlNode, ctx: &ColorCtx) -> PartResult<Option<PptxFill>> {
    let mut stops = Vec::new();
    if let Some(list) = el.child("gsLst") {
        for gs in list.children_named("gs") {
            let pos = pct_attr(gs, "pos")?.unwrap_or(0.0) * 100.0;
            if let Some(color) = css_in(gs, ctx)? {
                stops.push(PptxGradientStop { pos: round2(pos), color });
            }
        }
    }
    if stops.is_empty() {
        return Ok(None);
    }
    stops.sort_by(|a, b| a.pos.total_cmp(&b.pos));
    // 0 = 왼→오른(CSS 90deg), 시계 방향. 방사형(a:path)은 180도 선형으로 근사한다(설계).
    let angle = match (el.child("lin"), el.child("path")) {
        (Some(lin), _) => (num_attr(lin, "ang")?.unwrap_or(0.0) / 60_000.0 + 90.0).rem_euclid(360.0),
        (None, Some(_)) => 180.0,
        (None, None) => 90.0,
    };
    Ok(Some(PptxFill::Gradient { angle: round2(angle), stops }))
}

/// `fillRef` · `bgRef` idx → 테마 fmtScheme 의 채우기(phClr = 참조의 색). 0 = 채우기 없음, 1001 이상은 bgFillStyleLst.
pub(super) fn style_fill(style_ref: &OoxmlNode, ctx: &ColorCtx, rels: PartRels) -> PartResult<Option<Option<PptxFill>>> {
    let idx = num_attr(style_ref, "idx")?.unwrap_or(0.0) as usize;
    if idx == 0 {
        return Ok(Some(None));
    }
    let list = if idx >= 1001 { (&ctx.theme.bg_fill_styles, idx - 1001) } else { (&ctx.theme.fill_styles, idx - 1) };
    let Some(el) = list.0.get(list.1) else { return Ok(None) };
    let ctx = ctx.with_ph(color_in(style_ref, ctx)?);
    fill_element(el, &ctx, rels).map(Some)
}

// ───────────────────────── 선 ─────────────────────────

#[derive(Debug, Clone, Copy, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum PptxDash {
    Dash,
    Dot,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PptxLine {
    pub color: String,
    pub width: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dash: Option<PptxDash>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub head_arrow: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tail_arrow: Option<bool>,
}

/// `a:ln` 하나에서 읽은 것 — 스타일(lnRef)의 선 위에 도형의 `a:ln` 을 겹친다.
#[derive(Debug, Clone, Default)]
pub(super) struct LineSpec {
    off: bool,
    color: Option<String>,
    width: Option<f64>,
    dash: Option<Option<PptxDash>>,
    head: Option<bool>,
    tail: Option<bool>,
}

impl LineSpec {
    pub(super) fn read(ln: &OoxmlNode, ctx: &ColorCtx) -> PartResult<LineSpec> {
        let mut spec = LineSpec { width: num_attr(ln, "w")?.map(emu_px), ..Default::default() };
        for c in &ln.children {
            match c.name.as_str() {
                "noFill" => spec.off = true,
                "solidFill" => spec.color = css_in(c, ctx)?,
                "gradFill" => {
                    if let Some(PptxFill::Gradient { stops, .. }) = gradient(c, ctx)? {
                        spec.color = stops.into_iter().next().map(|s| s.color);
                    }
                }
                "prstDash" => {
                    spec.dash = Some(match c.attr("val") {
                        Some("solid") | None => None,
                        Some("dot") | Some("sysDot") => Some(PptxDash::Dot),
                        Some(_) => Some(PptxDash::Dash),
                    })
                }
                "headEnd" => spec.head = Some(c.attr("type").is_some_and(|t| t != "none")),
                "tailEnd" => spec.tail = Some(c.attr("type").is_some_and(|t| t != "none")),
                _ => {}
            }
        }
        Ok(spec)
    }

    /// `lnRef idx` → 테마 lnStyleLst[idx-1] (phClr = lnRef 색).
    pub(super) fn from_style_ref(style_ref: &OoxmlNode, ctx: &ColorCtx) -> PartResult<LineSpec> {
        let idx = num_attr(style_ref, "idx")?.unwrap_or(0.0) as usize;
        let Some(ln) = idx.checked_sub(1).and_then(|i| ctx.theme.line_styles.get(i)) else { return Ok(LineSpec::default()) };
        LineSpec::read(ln, &ctx.with_ph(color_in(style_ref, ctx)?))
    }

    pub(super) fn over(self, top: LineSpec) -> LineSpec {
        let color = top.color.or(self.color);
        LineSpec {
            off: top.off || (self.off && color.is_none()),
            color,
            width: top.width.or(self.width),
            dash: top.dash.or(self.dash),
            head: top.head.or(self.head),
            tail: top.tail.or(self.tail),
        }
    }

    /// 너비가 없으면 1px(0.75pt).
    pub(super) fn finish(self) -> Option<PptxLine> {
        if self.off {
            return None;
        }
        Some(PptxLine {
            color: self.color?,
            width: self.width.unwrap_or(1.0),
            dash: self.dash.flatten(),
            head_arrow: self.head.filter(|v| *v),
            tail_arrow: self.tail.filter(|v| *v),
        })
    }

    /// 표 칸 테두리(`a:lnB` …): Some(None) = 명시적으로 없음.
    pub(super) fn explicit(self) -> Option<Option<PptxLine>> {
        if self.off {
            return Some(None);
        }
        self.color.is_some().then(|| self.finish())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const THEME: &str = r#"<a:theme xmlns:a="a"><a:themeElements>
      <a:clrScheme name="Office">
        <a:dk1><a:sysClr val="windowText" lastClr="000000"/></a:dk1><a:lt1><a:sysClr val="window" lastClr="FFFFFF"/></a:lt1>
        <a:dk2><a:srgbClr val="44546A"/></a:dk2><a:lt2><a:srgbClr val="E7E6E6"/></a:lt2>
        <a:accent1><a:srgbClr val="4472C4"/></a:accent1><a:accent2><a:srgbClr val="ED7D31"/></a:accent2>
      </a:clrScheme>
      <a:fontScheme name="x"><a:majorFont><a:latin typeface="Calibri Light"/><a:ea typeface=""/><a:font script="Hang" typeface="맑은 고딕"/></a:majorFont>
        <a:minorFont><a:latin typeface="Calibri"/><a:ea typeface=""/></a:minorFont></a:fontScheme>
      <a:fmtScheme name="x">
        <a:fillStyleLst><a:solidFill><a:schemeClr val="phClr"/></a:solidFill><a:solidFill><a:schemeClr val="phClr"><a:tint val="50000"/></a:schemeClr></a:solidFill></a:fillStyleLst>
        <a:lnStyleLst><a:ln w="6350"><a:solidFill><a:schemeClr val="phClr"/></a:solidFill></a:ln><a:ln w="12700"><a:solidFill><a:schemeClr val="phClr"/></a:solidFill><a:prstDash val="solid"/></a:ln></a:lnStyleLst>
        <a:bgFillStyleLst><a:solidFill><a:schemeClr val="phClr"/></a:solidFill></a:bgFillStyleLst>
      </a:fmtScheme></a:themeElements></a:theme>"#;

    fn node(xml: &str) -> OoxmlNode {
        parse_ooxml_tree(xml.as_bytes()).unwrap()
    }

    fn color(xml: &str, theme: &PptxTheme, map: &ClrMap) -> Option<String> {
        let ctx = ColorCtx { theme, clr_map: map, ph_clr: None };
        resolve_color(&node(xml), &ctx).unwrap().map(|c| c.css())
    }

    #[test]
    fn pptx_theme_colors_and_transforms() {
        let theme = parse_pptx_theme(THEME.as_bytes()).unwrap();
        let map = ClrMap::default();
        assert_eq!(color(r#"<a:schemeClr val="accent1"/>"#, &theme, &map).as_deref(), Some("#4472c4"));
        // tx1 → dk1(sysClr lastClr)
        assert_eq!(color(r#"<a:schemeClr val="tx1"/>"#, &theme, &map).as_deref(), Some("#000000"));
        assert_eq!(color(r#"<a:schemeClr val="bg1"/>"#, &theme, &map).as_deref(), Some("#ffffff"));
        let swapped = ClrMap::from_node(&node(r#"<p:clrMap bg1="dk1" tx1="lt1"/>"#));
        assert_eq!(color(r#"<a:schemeClr val="tx1"/>"#, &theme, &swapped).as_deref(), Some("#ffffff"));
        // 4472C4 = (68,114,196) → HSL L 0.5176 × 0.75 = 0.3882, S 0.5203, H 218.4° → (47.48, 84.51, 150.51) → 2f 55 97
        assert_eq!(color(r#"<a:schemeClr val="accent1"><a:lumMod val="75000"/></a:schemeClr>"#, &theme, &map).as_deref(), Some("#2f5597"));
        // lumMod 20% + lumOff 80% → L = 0.5176×0.2+0.8 = 0.9035 (아주 밝은 파랑)
        assert_eq!(
            color(r#"<a:schemeClr val="accent1"><a:lumMod val="20000"/><a:lumOff val="80000"/></a:schemeClr>"#, &theme, &map).as_deref(),
            Some("#dae3f3")
        );
        assert_eq!(color(r#"<a:srgbClr val="FF0000"><a:alpha val="50000"/></a:srgbClr>"#, &theme, &map).as_deref(), Some("#ff000080"));
        assert_eq!(color(r#"<a:srgbClr val="12AB9F"/>"#, &theme, &map).as_deref(), Some("#12ab9f"));
        assert_eq!(color(r#"<a:srgbClr val="808080"><a:tint val="50000"/></a:srgbClr>"#, &theme, &map).as_deref(), Some("#c0c0c0"));
        assert_eq!(color(r#"<a:srgbClr val="FFFFFF"><a:shade val="50000"/></a:srgbClr>"#, &theme, &map).as_deref(), Some("#808080"));
        assert_eq!(color(r#"<a:prstClr val="black"/>"#, &theme, &map).as_deref(), Some("#000000"));
        assert_eq!(color(r#"<a:scrgbClr r="100000" g="0" b="0"/>"#, &theme, &map).as_deref(), Some("#ff0000"));
        assert_eq!(color(r#"<a:schemeClr val="accent6"/>"#, &theme, &map), None);
        assert_eq!(theme.fonts.resolve("major", true), Some("맑은 고딕"));
        assert_eq!(theme.fonts.resolve("minor", false), Some("Calibri"));
        assert_eq!(pct_value("90%", "x").unwrap(), 0.9);
    }

    #[test]
    fn pptx_theme_style_refs_fill_and_line() {
        let theme = parse_pptx_theme(THEME.as_bytes()).unwrap();
        let map = ClrMap::default();
        let ctx = ColorCtx { theme: &theme, clr_map: &map, ph_clr: None };
        let rels = PartRels { dir: "ppt/slides/", rels: &[] };
        let fill_ref = node(r#"<a:fillRef idx="1"><a:schemeClr val="accent1"/></a:fillRef>"#);
        assert_eq!(style_fill(&fill_ref, &ctx, rels).unwrap(), Some(Some(PptxFill::Solid { color: "#4472c4".into() })));
        assert_eq!(style_fill(&node(r#"<a:fillRef idx="0"/>"#), &ctx, rels).unwrap(), Some(None));
        let bg_ref = node(r#"<p:bgRef idx="1001"><a:srgbClr val="00FF00"/></p:bgRef>"#);
        assert_eq!(style_fill(&bg_ref, &ctx, rels).unwrap(), Some(Some(PptxFill::Solid { color: "#00ff00".into() })));

        let ln_ref = node(r#"<a:lnRef idx="2"><a:schemeClr val="accent2"/></a:lnRef>"#);
        let line = LineSpec::from_style_ref(&ln_ref, &ctx).unwrap().finish().unwrap();
        assert_eq!((line.color.as_str(), line.width), ("#ed7d31", 1.33));
        // 도형 a:ln 의 noFill 이 스타일 선을 지운다 · 너비만 적으면 색은 스타일 것
        let off = LineSpec::read(&node(r#"<a:ln><a:noFill/></a:ln>"#), &ctx).unwrap();
        assert_eq!(LineSpec::from_style_ref(&ln_ref, &ctx).unwrap().over(off).finish(), None);
        let wide = LineSpec::read(&node(r#"<a:ln w="38100"><a:prstDash val="sysDot"/><a:tailEnd type="triangle"/></a:ln>"#), &ctx).unwrap();
        let line = LineSpec::from_style_ref(&ln_ref, &ctx).unwrap().over(wide).finish().unwrap();
        assert_eq!((line.color.as_str(), line.width, line.dash, line.tail_arrow), ("#ed7d31", 4.0, Some(PptxDash::Dot), Some(true)));

        let grad = node(
            r#"<a:spPr><a:gradFill><a:gsLst><a:gs pos="100000"><a:srgbClr val="0000FF"/></a:gs><a:gs pos="0"><a:srgbClr val="FF0000"/></a:gs></a:gsLst><a:lin ang="5400000"/></a:gradFill></a:spPr>"#,
        );
        let Some(Some(PptxFill::Gradient { angle, stops })) = fill_in(&grad, &ctx, rels).unwrap() else { panic!("gradient") };
        assert_eq!(angle, 180.0);
        assert_eq!(stops.iter().map(|s| (s.pos, s.color.as_str())).collect::<Vec<_>>(), vec![(0.0, "#ff0000"), (100.0, "#0000ff")]);
        assert_eq!(fill_in(&node(r#"<a:spPr><a:noFill/></a:spPr>"#), &ctx, rels).unwrap(), Some(None));
        assert_eq!(fill_in(&node(r#"<a:spPr><a:prstGeom prst="rect"/></a:spPr>"#), &ctx, rels).unwrap(), None);
    }
}
