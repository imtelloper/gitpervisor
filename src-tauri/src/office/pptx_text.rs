//! pptx 글상자 — 글자 서식 상속 · 문단 간격 · 글머리 번호. 설계 「③ PowerPoint 보기」 파싱 규칙의 글자 서식 상속 · 단위 · 글머리 기호.

use serde::Serialize;

use super::docx_numbering::{format_list_number, map_symbol_char, map_symbol_text};
use super::ooxml_package::{OoxmlNode, PartResult};
use super::pptx_theme::{css_in, emu_px, flag_attr, num_attr, pct_attr, round2, ColorCtx, PartRels, PptxTheme};

/// 아무 데도 크기가 없을 때 PowerPoint 의 기본 글자 크기.
const DEFAULT_FONT_PT: f64 = 18.0;
const PT_PX: f64 = 96.0 / 72.0;
const LEVELS: usize = 9;

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PptxTextBody {
    pub anchor: PptxAnchor,
    pub insets: [f64; 4],
    pub wrap: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vert: Option<PptxVert>,
    pub paragraphs: Vec<PptxParagraph>,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum PptxAnchor {
    Top,
    Middle,
    Bottom,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum PptxVert {
    Vert,
    Vert270,
    EaVert,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum PptxAlign {
    Left,
    Center,
    Right,
    Justify,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PptxParagraph {
    pub runs: Vec<PptxRun>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub align: Option<PptxAlign>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub margin_left: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub indent: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub space_before: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub space_after: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line_height: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line_height_px: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bullet: Option<PptxBullet>,
    pub empty_size: f64,
    /// 슬라이드 부품 XML 에서 `<a:p …>` 를 읽은 직후의 바이트 위치(설계 「문단 주소 `at`」).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at: Option<u64>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PptxBullet {
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub font: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size_pct: Option<f64>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(tag = "t", rename_all = "camelCase")]
pub enum PptxRun {
    Text(PptxTextRun),
    #[serde(rename_all = "camelCase")]
    Break { font_size: f64 },
}

#[derive(Debug, Clone, Serialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct PptxTextRun {
    pub text: String,
    pub font_size: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bold: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub italic: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub underline: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub strike: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub font_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub font_name_ea: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vert_align: Option<PptxVertAlign>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum PptxVertAlign {
    Super,
    Sub,
}

// ───────────────────────── 서식(상속 단위) ─────────────────────────

fn set<T: Clone>(dst: &mut Option<T>, src: &Option<T>) {
    if src.is_some() {
        dst.clone_from(src);
    }
}

/// `a:rPr` · `a:defRPr` · `a:endParaRPr` — 색은 읽을 때 그 슬라이드의 clrMap 으로 푼다.
#[derive(Debug, Clone, Default)]
pub(super) struct RunStyle {
    pub size: Option<f64>,
    pub bold: Option<bool>,
    pub italic: Option<bool>,
    pub underline: Option<bool>,
    pub strike: Option<bool>,
    pub color: Option<String>,
    pub latin: Option<String>,
    pub ea: Option<String>,
    /// `a:sym` — PowerPoint 가 자동 고친 기호(`->` → Wingdings →)의 글꼴.
    pub sym: Option<String>,
    pub baseline: Option<f64>,
}

impl RunStyle {
    fn overlay(&mut self, o: &RunStyle) {
        set(&mut self.size, &o.size);
        set(&mut self.bold, &o.bold);
        set(&mut self.italic, &o.italic);
        set(&mut self.underline, &o.underline);
        set(&mut self.strike, &o.strike);
        set(&mut self.color, &o.color);
        set(&mut self.latin, &o.latin);
        set(&mut self.ea, &o.ea);
        set(&mut self.sym, &o.sym);
        set(&mut self.baseline, &o.baseline);
    }

    fn read(node: &OoxmlNode, ctx: &ColorCtx) -> PartResult<RunStyle> {
        let typeface = |name: &str| node.child(name).and_then(|f| f.attr("typeface")).filter(|t| !t.is_empty()).map(str::to_string);
        Ok(RunStyle {
            size: num_attr(node, "sz")?.map(|v| v / 100.0),
            bold: flag_attr(node, "b"),
            italic: flag_attr(node, "i"),
            underline: node.attr("u").map(|u| u != "none"),
            strike: node.attr("strike").map(|s| s != "noStrike"),
            color: match node.child("solidFill") {
                Some(fill) => css_in(fill, ctx)?,
                None => None,
            },
            latin: typeface("latin"),
            ea: typeface("ea"),
            sym: typeface("sym"),
            baseline: num_attr(node, "baseline")?,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Spacing {
    /// 비율(0.9 = 90%)
    Pct(f64),
    Pts(f64),
}

fn spacing(node: Option<&OoxmlNode>) -> PartResult<Option<Spacing>> {
    let Some(node) = node else { return Ok(None) };
    if let Some(p) = node.child("spcPct") {
        return Ok(pct_attr(p, "val")?.map(Spacing::Pct));
    }
    if let Some(p) = node.child("spcPts") {
        return Ok(num_attr(p, "val")?.map(|v| Spacing::Pts(v / 100.0)));
    }
    Ok(None)
}

#[derive(Debug, Clone, PartialEq)]
enum Bullet {
    None,
    Char(String),
    AutoNum { scheme: String, start: i64 },
}

/// `a:lvlNpPr` · `a:pPr`. 글머리의 Some(None) 은 "글자를 따른다"(buFontTx · buClrTx · buSzTx).
#[derive(Debug, Clone, Default)]
struct ParaStyle {
    align: Option<PptxAlign>,
    mar_l: Option<f64>,
    indent: Option<f64>,
    ln_spc: Option<Spacing>,
    spc_bef: Option<Spacing>,
    spc_aft: Option<Spacing>,
    bullet: Option<Bullet>,
    bu_font: Option<Option<String>>,
    bu_clr: Option<Option<String>>,
    bu_sz_pct: Option<Option<f64>>,
    run: RunStyle,
}

impl ParaStyle {
    fn overlay(&mut self, o: &ParaStyle) {
        set(&mut self.align, &o.align);
        set(&mut self.mar_l, &o.mar_l);
        set(&mut self.indent, &o.indent);
        set(&mut self.ln_spc, &o.ln_spc);
        set(&mut self.spc_bef, &o.spc_bef);
        set(&mut self.spc_aft, &o.spc_aft);
        set(&mut self.bullet, &o.bullet);
        set(&mut self.bu_font, &o.bu_font);
        set(&mut self.bu_clr, &o.bu_clr);
        set(&mut self.bu_sz_pct, &o.bu_sz_pct);
        self.run.overlay(&o.run);
    }

    fn read(node: &OoxmlNode, ctx: &ColorCtx) -> PartResult<ParaStyle> {
        let mut s = ParaStyle {
            align: match node.attr("algn") {
                Some("l") => Some(PptxAlign::Left),
                Some("ctr") => Some(PptxAlign::Center),
                Some("r") => Some(PptxAlign::Right),
                Some("just") | Some("justLow") | Some("dist") | Some("thaiDist") => Some(PptxAlign::Justify),
                _ => None,
            },
            mar_l: num_attr(node, "marL")?.map(emu_px),
            indent: num_attr(node, "indent")?.map(emu_px),
            ln_spc: spacing(node.child("lnSpc"))?,
            spc_bef: spacing(node.child("spcBef"))?,
            spc_aft: spacing(node.child("spcAft"))?,
            ..Default::default()
        };
        for c in &node.children {
            match c.name.as_str() {
                "buNone" => s.bullet = Some(Bullet::None),
                "buChar" => s.bullet = Some(Bullet::Char(c.attr("char").unwrap_or("").to_string())),
                // 그림 글머리는 그리지 않고 기본 점으로 대신한다.
                "buBlip" => s.bullet = Some(Bullet::Char("\u{2022}".into())),
                "buAutoNum" => {
                    let start = num_attr(c, "startAt")?.map(|v| v as i64).unwrap_or(1);
                    s.bullet = Some(Bullet::AutoNum { scheme: c.attr("type").unwrap_or("arabicPeriod").to_string(), start });
                }
                "buFontTx" => s.bu_font = Some(None),
                "buFont" => s.bu_font = Some(c.attr("typeface").filter(|t| !t.is_empty()).map(str::to_string)),
                "buClrTx" => s.bu_clr = Some(None),
                "buClr" => s.bu_clr = Some(css_in(c, ctx)?),
                "buSzTx" | "buSzPts" => s.bu_sz_pct = Some(None),
                "buSzPct" => s.bu_sz_pct = Some(pct_attr(c, "val")?.map(|v| round2(v * 100.0))),
                "defRPr" => s.run = RunStyle::read(c, ctx)?,
                _ => {}
            }
        }
        Ok(s)
    }
}

/// `buAutoNum type`(arabicPeriod · alphaLcParenR · romanUcPeriod · circleNumDbPlain …) + 순번 → "1." · "a)" · "I." · "①".
fn auto_number_text(scheme: &str, n: i64) -> String {
    let fmt = [
        ("arabic", "decimal"),
        ("alphaLc", "lowerLetter"),
        ("alphaUc", "upperLetter"),
        ("romanLc", "lowerRoman"),
        ("romanUc", "upperRoman"),
        ("circleNum", "decimalEnclosedCircle"),
    ]
    .iter()
    .find(|(prefix, _)| scheme.starts_with(prefix))
    .map_or("decimal", |(_, fmt)| fmt);
    let body = format_list_number(n, fmt);
    if scheme.ends_with("ParenBoth") {
        format!("({body})")
    } else if scheme.ends_with("ParenR") {
        format!("{body})")
    } else if scheme.ends_with("Plain") {
        body
    } else {
        format!("{body}.")
    }
}

fn is_symbol_font(font: &str) -> bool {
    let f = font.to_ascii_lowercase();
    f.starts_with("wingdings") || f == "symbol" || f == "webdings"
}

/// `+mj-lt` · `+mn-ea` … → 테마 글꼴. 그 밖은 그대로.
fn resolve_typeface(theme: &PptxTheme, face: &str) -> Option<String> {
    let resolved = match face {
        "+mj-lt" | "+mj-cs" => theme.fonts.resolve("major", false),
        "+mn-lt" | "+mn-cs" => theme.fonts.resolve("minor", false),
        "+mj-ea" => theme.fonts.resolve("major", true),
        "+mn-ea" => theme.fonts.resolve("minor", true),
        other => Some(other),
    };
    resolved.filter(|f| !f.is_empty()).map(str::to_string)
}

// ───────────────────────── 글상자 ─────────────────────────

/// 글상자 하나를 풀 때 필요한 바깥 사정.
pub(super) struct TextEnv<'a> {
    pub ctx: &'a ColorCtx<'a>,
    /// 하이퍼링크를 푸는 rels — 도형이 적힌 부품의 것.
    pub rels: PartRels<'a>,
    pub slide_num: usize,
    /// 글상자가 슬라이드 부품에 적혀 있다 — 이때만 문단에 `at` 을 싣는다(레이아웃 · 마스터 · SmartArt 글자는 고칠 수 없다).
    pub addressable: bool,
}

/// `inherited_lst` 는 앞에서부터 겹친다(defaultTextStyle → txStyles → 마스터 자리 lstStyle → 레이아웃 자리 lstStyle). 이 글상자의 lstStyle 은 여기서 붙인다.
/// `inherited_body_pr` 는 앞이 이긴다(레이아웃 자리 → 마스터 자리). `shape_run` 은 lstStyle 다음 · 문단 앞에 끼는 것(fontRef 색 · 표 스타일 글자).
pub(super) fn build_text_body(
    tx_body: &OoxmlNode,
    inherited_lst: &[&OoxmlNode],
    inherited_body_pr: &[&OoxmlNode],
    shape_run: &RunStyle,
    env: &TextEnv,
) -> PartResult<PptxTextBody> {
    let mut body_prs: Vec<&OoxmlNode> = tx_body.child("bodyPr").into_iter().collect();
    body_prs.extend_from_slice(inherited_body_pr);
    let first_attr = |key: &str| body_prs.iter().find_map(|b| b.attr(key));
    let inset = |key: &str, default: f64| -> PartResult<f64> {
        Ok(match body_prs.iter().find(|b| b.attr(key).is_some()) {
            Some(b) => emu_px(num_attr(b, key)?.unwrap_or(default)),
            None => emu_px(default),
        })
    };
    let anchor = match first_attr("anchor") {
        Some("ctr") => PptxAnchor::Middle,
        Some("b") => PptxAnchor::Bottom,
        _ => PptxAnchor::Top,
    };
    let vert = match first_attr("vert") {
        Some("vert") => Some(PptxVert::Vert),
        Some("vert270") => Some(PptxVert::Vert270),
        Some("eaVert") | Some("mongolianVert") => Some(PptxVert::EaVert),
        _ => None,
    };
    let autofit = body_prs.iter().find_map(|b| b.children.iter().find(|c| matches!(c.name.as_str(), "normAutofit" | "noAutofit" | "spAutoFit")));
    let (font_scale, ln_reduction) = match autofit.filter(|a| a.name == "normAutofit") {
        Some(a) => (pct_attr(a, "fontScale")?.unwrap_or(1.0), pct_attr(a, "lnSpcReduction")?.unwrap_or(0.0)),
        None => (1.0, 0.0),
    };

    let mut lst: Vec<&OoxmlNode> = inherited_lst.to_vec();
    lst.extend(tx_body.child("lstStyle"));
    let mut counters: [Option<(String, i64)>; LEVELS] = Default::default();
    let mut paragraphs = Vec::new();
    for p in tx_body.children_named("p") {
        paragraphs.push(build_paragraph(p, &lst, shape_run, font_scale, ln_reduction, &mut counters, env)?);
    }
    Ok(PptxTextBody {
        anchor,
        insets: [inset("lIns", 91440.0)?, inset("tIns", 45720.0)?, inset("rIns", 91440.0)?, inset("bIns", 45720.0)?],
        wrap: first_attr("wrap") != Some("none"),
        vert,
        paragraphs,
    })
}

fn build_paragraph(
    p: &OoxmlNode,
    lst: &[&OoxmlNode],
    shape_run: &RunStyle,
    font_scale: f64,
    ln_reduction: f64,
    counters: &mut [Option<(String, i64)>; LEVELS],
    env: &TextEnv,
) -> PartResult<PptxParagraph> {
    let ppr = p.child("pPr");
    let level = match ppr {
        Some(ppr) => (num_attr(ppr, "lvl")?.unwrap_or(0.0) as usize).min(LEVELS - 1),
        None => 0,
    };
    let level_name = format!("lvl{}pPr", level + 1);
    let mut style = ParaStyle::default();
    for list in lst {
        if let Some(lv) = list.child(&level_name) {
            style.overlay(&ParaStyle::read(lv, env.ctx)?);
        }
    }
    style.run.overlay(shape_run);
    if let Some(ppr) = ppr {
        style.overlay(&ParaStyle::read(ppr, env.ctx)?);
    }
    let size_of = |run: &RunStyle| round2(run.size.unwrap_or(DEFAULT_FONT_PT) * font_scale);

    let mut runs = Vec::new();
    for c in &p.children {
        let mut rs = style.run.clone();
        if let Some(rpr) = c.child("rPr") {
            rs.overlay(&RunStyle::read(rpr, env.ctx)?);
        }
        match c.name.as_str() {
            "br" => runs.push(PptxRun::Break { font_size: size_of(&rs) }),
            "r" | "fld" => {
                let raw = c.child("t").map_or("", |t| t.text.as_str());
                let mut text = map_symbol_text(raw, rs.sym.as_deref().or(rs.latin.as_deref()));
                if c.name == "fld" && c.attr("type") == Some("slidenum") {
                    text = env.slide_num.to_string();
                }
                let link = c.child("rPr").and_then(|r| r.child("hlinkClick")).and_then(|h| h.rel_attr("id")).and_then(|id| env.rels.external_link(id));
                runs.push(PptxRun::Text(PptxTextRun {
                    text,
                    font_size: size_of(&rs),
                    bold: rs.bold.filter(|v| *v),
                    italic: rs.italic.filter(|v| *v),
                    underline: rs.underline.filter(|v| *v),
                    strike: rs.strike.filter(|v| *v),
                    color: rs.color.clone(),
                    font_name: rs.latin.as_deref().and_then(|f| resolve_typeface(env.ctx.theme, f)),
                    font_name_ea: rs.ea.as_deref().and_then(|f| resolve_typeface(env.ctx.theme, f)),
                    vert_align: match rs.baseline {
                        Some(b) if b > 0.0 => Some(PptxVertAlign::Super),
                        Some(b) if b < 0.0 => Some(PptxVertAlign::Sub),
                        _ => None,
                    },
                    link,
                }));
            }
            _ => {}
        }
    }
    let mut end = style.run.clone();
    if let Some(e) = p.child("endParaRPr") {
        end.overlay(&RunStyle::read(e, env.ctx)?);
    }
    let empty_size = size_of(&end);
    let biggest = runs
        .iter()
        .map(|r| match r {
            PptxRun::Text(t) => t.font_size,
            PptxRun::Break { font_size } => *font_size,
        })
        .fold(None, |m: Option<f64>, s| Some(m.map_or(s, |m| m.max(s))))
        .unwrap_or(empty_size);
    // spcPct 간격 = 그 문단에서 가장 큰 글자 × 1.2 × 비율(설계).
    let gap = |s: &Option<Spacing>| match s {
        Some(Spacing::Pct(f)) => Some(round2(biggest * PT_PX * 1.2 * f)),
        Some(Spacing::Pts(pt)) => Some(round2(pt * PT_PX)),
        None => None,
    };
    let (line_height, line_height_px) = match &style.ln_spc {
        Some(Spacing::Pct(f)) => (Some(round2((f - ln_reduction).max(0.1))), None),
        Some(Spacing::Pts(pt)) => (None, Some(round2(pt * PT_PX))),
        None if ln_reduction > 0.0 => (Some(round2((1.0 - ln_reduction).max(0.1))), None),
        None => (None, None),
    };

    // 빈 문단에는 글머리를 붙이지 않고 번호도 건드리지 않는다(PowerPoint 도 빈 줄에 기호를 그리지 않는다).
    let has_text = runs.iter().any(|r| matches!(r, PptxRun::Text(t) if !t.text.is_empty()));
    let bullet = if has_text { next_bullet(&style, level, counters, env.ctx.theme) } else { None };
    Ok(PptxParagraph {
        runs,
        align: style.align,
        margin_left: style.mar_l,
        indent: style.indent,
        space_before: gap(&style.spc_bef),
        space_after: gap(&style.spc_aft),
        line_height,
        line_height_px,
        bullet,
        empty_size,
        at: env.addressable.then_some(p.pos),
    })
}

/// 번호는 같은 수준에 같은 종류가 이어지는 동안 센다 — 더 얕은 수준이 오면 깊은 수준은 다시 시작, 같은 수준에 번호 아닌 문단이 오면 끊긴다.
fn next_bullet(style: &ParaStyle, level: usize, counters: &mut [Option<(String, i64)>; LEVELS], theme: &PptxTheme) -> Option<PptxBullet> {
    for deeper in counters.iter_mut().skip(level + 1) {
        *deeper = None;
    }
    let font = style.bu_font.clone().flatten().and_then(|f| resolve_typeface(theme, &f));
    let text = match &style.bullet {
        Some(Bullet::AutoNum { scheme, start }) => {
            let n = match &counters[level] {
                Some((s, n)) if s == scheme => n + 1,
                _ => *start,
            };
            counters[level] = Some((scheme.clone(), n));
            auto_number_text(scheme, n)
        }
        Some(Bullet::Char(ch)) => {
            counters[level] = None;
            ch.chars().map(|c| map_symbol_char(c, font.as_deref())).collect()
        }
        Some(Bullet::None) | None => {
            counters[level] = None;
            return None;
        }
    };
    Some(PptxBullet {
        text,
        color: style.bu_clr.clone().flatten(),
        // 기호 글꼴은 이미 유니코드로 바꿨다 — 그 글꼴로 그리면 다른 글자가 된다.
        font: font.filter(|f| !is_symbol_font(f)),
        size_pct: style.bu_sz_pct.flatten(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::office::ooxml_package::parse_ooxml_tree;
    use crate::office::ooxml_package::Rel;
    use crate::office::pptx_theme::{parse_pptx_theme, ClrMap};

    const THEME: &str = r#"<a:theme><a:themeElements><a:clrScheme name="x">
      <a:dk1><a:srgbClr val="000000"/></a:dk1><a:lt1><a:srgbClr val="FFFFFF"/></a:lt1><a:accent1><a:srgbClr val="4472C4"/></a:accent1>
      </a:clrScheme><a:fontScheme name="x"><a:majorFont><a:latin typeface="Major L"/></a:majorFont><a:minorFont><a:latin typeface="Minor L"/></a:minorFont></a:fontScheme>
      </a:themeElements></a:theme>"#;

    fn node(xml: &str) -> OoxmlNode {
        parse_ooxml_tree(xml.as_bytes()).unwrap()
    }

    fn body(tx: &str, lst: &[&OoxmlNode], body_pr: &[&OoxmlNode], shape_run: &RunStyle) -> PptxTextBody {
        let theme = parse_pptx_theme(THEME.as_bytes()).unwrap();
        let map = ClrMap::default();
        let ctx = ColorCtx { theme: &theme, clr_map: &map, ph_clr: None };
        let rels = [Rel { id: "rId9".into(), target: "https://example.com/".into(), rel_type: "x/hyperlink".into(), external: true },
            Rel { id: "rId8".into(), target: "slide3.xml".into(), rel_type: "x/slide".into(), external: false }];
        let env = TextEnv { ctx: &ctx, rels: PartRels { dir: "ppt/slides/", rels: &rels }, slide_num: 7, addressable: false };
        build_text_body(&node(tx), lst, body_pr, shape_run, &env).unwrap()
    }

    fn text_run(p: &PptxParagraph, i: usize) -> &PptxTextRun {
        match &p.runs[i] {
            PptxRun::Text(t) => t,
            other => panic!("not text: {other:?}"),
        }
    }

    fn bullets(b: &PptxTextBody) -> Vec<Option<String>> {
        b.paragraphs.iter().map(|p| p.bullet.as_ref().map(|b| b.text.clone())).collect()
    }

    #[test]
    fn pptx_text_units_and_inheritance() {
        let title_style = node(r#"<p:titleStyle><a:lvl1pPr><a:buNone/><a:defRPr sz="4400"><a:latin typeface="+mj-lt"/></a:defRPr></a:lvl1pPr></p:titleStyle>"#);
        let b = body(r#"<p:txBody><a:bodyPr/><a:p><a:r><a:t>Title</a:t></a:r></a:p></p:txBody>"#, &[&title_style], &[], &RunStyle::default());
        let r = text_run(&b.paragraphs[0], 0);
        assert_eq!((r.font_size, r.font_name.as_deref()), (44.0, Some("Major L")));
        assert_eq!(b.paragraphs[0].bullet, None);
        assert_eq!((b.anchor, b.insets, b.wrap), (PptxAnchor::Top, [9.6, 4.8, 9.6, 4.8], true));

        let body_style = node(r#"<p:bodyStyle><a:lvl1pPr marL="228600" indent="-228600"><a:buChar char="•"/><a:defRPr sz="2800"/></a:lvl1pPr><a:lvl2pPr><a:buChar char="•"/><a:defRPr sz="2400"/></a:lvl2pPr></p:bodyStyle>"#);
        let layout_lst = node(r#"<a:lstStyle><a:lvl1pPr><a:defRPr sz="2000"/></a:lvl1pPr></a:lstStyle>"#);
        let b = body(
            r#"<p:txBody><a:bodyPr/><a:p><a:r><a:t>a</a:t></a:r></a:p><a:p><a:pPr lvl="1"/><a:r><a:t>b</a:t></a:r></a:p>
              <a:p><a:r><a:rPr sz="1100"/><a:t>c</a:t></a:r></a:p><a:p><a:pPr><a:buNone/></a:pPr><a:r><a:t>d</a:t></a:r></a:p></p:txBody>"#,
            &[&body_style, &layout_lst],
            &[],
            &RunStyle::default(),
        );
        // 레이아웃 lstStyle(20pt)이 마스터 bodyStyle(28pt)을 이긴다 · lvl=1 → lvl2pPr 24pt · rPr sz 가 모두를 이긴다
        let sizes: Vec<f64> = b.paragraphs.iter().map(|p| text_run(p, 0).font_size).collect();
        assert_eq!(sizes, vec![20.0, 24.0, 11.0, 20.0]);
        // 상속된 buChar 는 내려오고, 문단 buNone 은 끊는다
        assert_eq!(bullets(&b), vec![Some("•".into()), Some("•".into()), Some("•".into()), None]);
        assert_eq!((b.paragraphs[0].margin_left, b.paragraphs[0].indent), (Some(24.0), Some(-24.0)));

        // 단위: lnSpc 90% · spcBef 6pt → 8px · spcPct 20% × 20pt → 6.4px
        let b = body(
            r#"<p:txBody><a:bodyPr anchor="ctr" lIns="0" wrap="none" vert="eaVert"/>
              <a:p><a:pPr algn="ctr"><a:lnSpc><a:spcPct val="90000"/></a:lnSpc><a:spcBef><a:spcPts val="600"/></a:spcBef></a:pPr><a:r><a:t>x</a:t></a:r></a:p>
              <a:p><a:pPr><a:spcBef><a:spcPct val="20000"/></a:spcBef><a:lnSpc><a:spcPts val="1800"/></a:lnSpc></a:pPr><a:r><a:rPr sz="2000"/><a:t>y</a:t></a:r></a:p>
              <a:p><a:endParaRPr sz="3200"/></a:p></p:txBody>"#,
            &[],
            &[],
            &RunStyle::default(),
        );
        let [p0, p1, p2] = &b.paragraphs[..] else { panic!() };
        assert_eq!((p0.line_height, p0.space_before, p0.align), (Some(0.9), Some(8.0), Some(PptxAlign::Center)));
        assert_eq!((p1.space_before, p1.line_height_px), (Some(6.4), Some(24.0)));
        assert_eq!((p2.runs.len(), p2.empty_size, p0.empty_size), (0, 32.0, 18.0));
        assert_eq!((b.anchor, b.insets[0], b.wrap, b.vert), (PptxAnchor::Middle, 0.0, false, Some(PptxVert::EaVert)));

        // bodyPr 는 이 글상자 → 레이아웃 → 마스터 순으로 첫 값 · normAutofit 은 글자 크기에 곱하고 줄 간격에서 뺀다
        let layout_bp = node(r#"<a:bodyPr anchor="b"><a:normAutofit fontScale="62500" lnSpcReduction="20000"/></a:bodyPr>"#);
        let b = body(r#"<p:txBody><a:bodyPr/><a:p><a:r><a:rPr sz="4400"/><a:t>t</a:t></a:r></a:p></p:txBody>"#, &[], &[&layout_bp], &RunStyle::default());
        assert_eq!((b.anchor, text_run(&b.paragraphs[0], 0).font_size, b.paragraphs[0].line_height), (PptxAnchor::Bottom, 27.5, Some(0.8)));

        // fontRef 색은 lstStyle 위, run rPr 의 solidFill 아래
        let shape_run = RunStyle { color: Some("#ffffff".into()), ..Default::default() };
        let b = body(
            r#"<p:txBody><a:bodyPr/><a:p><a:r><a:t>w</a:t></a:r><a:r><a:rPr b="1" u="sng" baseline="30000"><a:solidFill><a:srgbClr val="FF0000"/></a:solidFill><a:hlinkClick r:id="rId9"/></a:rPr><a:t>r</a:t></a:r>
              <a:br/><a:r><a:rPr><a:hlinkClick r:id="rId8"/></a:rPr><a:t>s</a:t></a:r><a:fld id="{1}" type="slidenum"><a:t>‹#›</a:t></a:fld></a:p></p:txBody>"#,
            &[],
            &[],
            &shape_run,
        );
        let p = &b.paragraphs[0];
        assert_eq!(text_run(p, 0).color.as_deref(), Some("#ffffff"));
        let r = text_run(p, 1);
        assert_eq!((r.color.as_deref(), r.bold, r.underline, r.vert_align, r.link.as_deref()), (Some("#ff0000"), Some(true), Some(true), Some(PptxVertAlign::Super), Some("https://example.com/")));
        assert_eq!(p.runs[2], PptxRun::Break { font_size: 18.0 });
        assert_eq!(text_run(p, 3).link, None);
        assert_eq!(text_run(p, 4).text, "7");

        // 기호 글꼴 글자: a:sym Wingdings · 글꼴 정보 없는 U+F0E0 → "→", 표에 없는 U+F021 본문은 그대로
        let b = body(
            "<p:txBody><a:p><a:r><a:rPr><a:sym typeface=\"Wingdings\"/></a:rPr><a:t>\u{f0e0}</a:t></a:r><a:r><a:t>\u{f0e0}\u{f021}</a:t></a:r></a:p></p:txBody>",
            &[],
            &[],
            &RunStyle::default(),
        );
        assert_eq!((text_run(&b.paragraphs[0], 0).text.as_str(), text_run(&b.paragraphs[0], 1).text.as_str()), ("→", "→\u{f021}"));
    }

    #[test]
    fn pptx_text_bullet_numbering() {
        let num = |ty: &str, extra: &str| format!(r#"<a:p><a:pPr><a:buAutoNum type="{ty}"{extra}/></a:pPr><a:r><a:t>x</a:t></a:r></a:p>"#);
        let plain = r#"<a:p><a:pPr><a:buNone/></a:pPr><a:r><a:t>-</a:t></a:r></a:p>"#;
        let tx = format!("<p:txBody>{}{}{}</p:txBody>", num("arabicPeriod", ""), num("arabicPeriod", ""), num("arabicPeriod", ""));
        assert_eq!(bullets(&body(&tx, &[], &[], &RunStyle::default())), vec![Some("1.".into()), Some("2.".into()), Some("3.".into())]);
        let tx = format!("<p:txBody>{}{}</p:txBody>", num("arabicPeriod", r#" startAt="5""#), num("arabicPeriod", r#" startAt="5""#));
        assert_eq!(bullets(&body(&tx, &[], &[], &RunStyle::default())), vec![Some("5.".into()), Some("6.".into())]);
        // 같은 수준에 번호 아닌 문단이 끼면 1 부터 · 빈 문단은 번호를 건드리지 않는다
        let tx = format!("<p:txBody>{}{}<a:p/>{}{}</p:txBody>", num("arabicPeriod", ""), plain, num("arabicPeriod", ""), num("arabicPeriod", ""));
        assert_eq!(bullets(&body(&tx, &[], &[], &RunStyle::default())), vec![Some("1.".into()), None, None, Some("1.".into()), Some("2.".into())]);
        // 더 얕은 수준이 오면 깊은 수준은 다시 시작한다
        let deep = r#"<a:p><a:pPr lvl="1"><a:buAutoNum type="alphaLcParenR"/></a:pPr><a:r><a:t>x</a:t></a:r></a:p>"#;
        let tx = format!("<p:txBody>{}{deep}{deep}{}{deep}</p:txBody>", num("arabicPeriod", ""), num("arabicPeriod", ""));
        assert_eq!(
            bullets(&body(&tx, &[], &[], &RunStyle::default())),
            vec![Some("1.".into()), Some("a)".into()), Some("b)".into()), Some("2.".into()), Some("a)".into())]
        );
        assert_eq!(auto_number_text("romanUcPeriod", 1), "I.");
        assert_eq!(auto_number_text("alphaUcParenBoth", 2), "(B)");
        assert_eq!(auto_number_text("circleNumDbPlain", 3), "③");

        // Wingdings § → ▪ (글꼴은 내보내지 않는다) · buClr · buSzPct
        let tx = r#"<p:txBody><a:p><a:pPr><a:buClr><a:schemeClr val="accent1"/></a:buClr><a:buSzPct val="75000"/><a:buFont typeface="Wingdings"/><a:buChar char="§"/></a:pPr><a:r><a:t>x</a:t></a:r></a:p>
          <a:p><a:pPr><a:buFont typeface="Arial"/><a:buChar char="–"/></a:pPr><a:r><a:t>y</a:t></a:r></a:p></p:txBody>"#;
        let b = body(tx, &[], &[], &RunStyle::default());
        assert_eq!(
            b.paragraphs[0].bullet,
            Some(PptxBullet { text: "▪".into(), color: Some("#4472c4".into()), font: None, size_pct: Some(75.0) })
        );
        assert_eq!(b.paragraphs[1].bullet.as_ref().map(|b| (b.text.as_str(), b.font.as_deref())), Some(("–", Some("Arial"))));
    }
}
