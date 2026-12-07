//! xlsx 조건부 서식(`conditionalFormatting` → `cfRule`) — 설계 DOCS/office-viewer-design.md 「⑤ 보기 보완 › Excel」.
//! 규칙 평가는 순수 함수다(셀 값 · 규칙 · dxf → 셀별 덮어쓸 서식 · 막대). 결과는 xlsx.rs 가 셀 스타일에 합친다 — 화면은 규칙을 모른다.
//! 수식이 필요한 `expression` · `timePeriod` 와 `iconSet` 은 건너뛴다(문서를 실패시키지 않는다).

use std::cmp::Ordering;
use std::collections::HashMap;
use std::ops::Range;

use super::ooxml_color::hex_rgb;
use super::ooxml_package::{OoxmlNode, PartResult};
use super::xlsx::{parse_cell_ref, parse_range, XlsxBorder, XlsxCellStyle, XlsxDataBar, XlsxMerge};

/// dxf(차등 서식) 하나를 색까지 푼 것. None = 이 규칙은 그 속성을 건드리지 않는다.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct CfFormat {
    pub color: Option<String>,
    pub bold: Option<bool>,
    pub italic: Option<bool>,
    pub underline: Option<bool>,
    pub strike: Option<bool>,
    pub bg: Option<String>,
    pub border_top: Option<XlsxBorder>,
    pub border_right: Option<XlsxBorder>,
    pub border_bottom: Option<XlsxBorder>,
    pub border_left: Option<XlsxBorder>,
}

impl CfFormat {
    /// 우선순위가 높은 규칙부터 겹치므로, 아직 비어 있는 속성만 채운다.
    fn fill_missing(&mut self, other: &CfFormat) {
        fn take<T: Clone>(slot: &mut Option<T>, from: &Option<T>) {
            if slot.is_none() {
                slot.clone_from(from);
            }
        }
        take(&mut self.color, &other.color);
        take(&mut self.bold, &other.bold);
        take(&mut self.italic, &other.italic);
        take(&mut self.underline, &other.underline);
        take(&mut self.strike, &other.strike);
        take(&mut self.bg, &other.bg);
        take(&mut self.border_top, &other.border_top);
        take(&mut self.border_right, &other.border_right);
        take(&mut self.border_bottom, &other.border_bottom);
        take(&mut self.border_left, &other.border_left);
    }

    pub(super) fn apply_to(&self, style: &mut XlsxCellStyle) {
        if let Some(c) = &self.color {
            style.color = Some(c.clone());
        }
        if let Some(v) = self.bold {
            style.bold = v;
        }
        if let Some(v) = self.italic {
            style.italic = v;
        }
        if let Some(v) = self.underline {
            style.underline = v;
        }
        if let Some(v) = self.strike {
            style.strike = v;
        }
        if let Some(c) = &self.bg {
            style.bg = Some(c.clone());
        }
        for (slot, from) in [
            (&mut style.border_top, &self.border_top),
            (&mut style.border_right, &self.border_right),
            (&mut style.border_bottom, &self.border_bottom),
            (&mut style.border_left, &self.border_left),
        ] {
            if from.is_some() {
                slot.clone_from(from);
            }
        }
    }

    /// 빈 셀에 줬을 때 눈에 보이는가(배경 · 테두리) — 그래야 `v: ""` 셀로 넣는다.
    pub(super) fn shows_on_blank(&self) -> bool {
        self.bg.is_some()
            || self.border_top.is_some()
            || self.border_right.is_some()
            || self.border_bottom.is_some()
            || self.border_left.is_some()
    }
}

/// 평가에 쓰는 셀 값. 맵에 없는 셀은 빈 셀이다.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct CfCellValue {
    pub num: Option<f64>,
    /// 표시 문자열 — 글자 규칙(containsText …)과 중복 비교에 쓴다.
    pub text: String,
    pub error: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct CfCellResult {
    pub format: CfFormat,
    pub bar: Option<XlsxDataBar>,
    stopped: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum CfOperator {
    Between,
    NotBetween,
    Equal,
    NotEqual,
    GreaterThan,
    LessThan,
    GreaterThanOrEqual,
    LessThanOrEqual,
}

#[derive(Debug, Clone, PartialEq)]
enum CfOperand {
    Num(f64),
    /// 소문자로 접어 둔다(엑셀 비교는 대소문자를 가리지 않는다).
    Text(String),
    Cell(u32, u32),
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum CfTextMode {
    Contains,
    NotContains,
    BeginsWith,
    EndsWith,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum CfThreshold {
    Min,
    Max,
    Num(f64),
    Percent(f64),
    Percentile(f64),
}

#[derive(Debug, Clone, PartialEq)]
enum CfKind {
    CellIs { op: CfOperator, operands: Vec<CfOperand> },
    Text { mode: CfTextMode, needle: String },
    Blanks { want_blank: bool },
    Errors { want_error: bool },
    Duplicates { want_duplicate: bool },
    Top10 { rank: u32, percent: bool, bottom: bool },
    Average { above: bool, equal: bool },
    ColorScale { stops: Vec<(CfThreshold, (u8, u8, u8))> },
    DataBar { min: CfThreshold, max: CfThreshold, color: String },
}

#[derive(Debug, Clone, PartialEq)]
struct CfRule {
    areas: Vec<XlsxMerge>,
    priority: u32,
    stop_if_true: bool,
    dxf: Option<usize>,
    kind: CfKind,
}

/// 한 시트의 규칙들(우선순위 오름차순).
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct SheetCondFormats {
    rules: Vec<CfRule>,
}

impl SheetCondFormats {
    pub(super) fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }

    /// 이 셀의 값을 모아 둬야 하는가 — 규칙 범위 안이거나 `cellIs` 가 참조하는 셀.
    pub(super) fn wants(&self, r: u32, c: u32) -> bool {
        self.rules.iter().any(|rule| {
            rule.areas.iter().any(|a| in_area(a, r, c))
                || matches!(&rule.kind, CfKind::CellIs { operands, .. }
                    if operands.iter().any(|o| *o == CfOperand::Cell(c, r)))
        })
    }
}

fn in_area(a: &XlsxMerge, r: u32, c: u32) -> bool {
    a.r1 <= r && r <= a.r2 && a.c1 <= c && c <= a.c2
}

/// `<conditionalFormatting>` 요소들 → 규칙. 못 읽는 규칙은 그것만 건너뛴다(문서 전체를 실패시키지 않는다).
/// `color` 는 `<color rgb|theme|indexed tint>` 를 "#rrggbb" 로 푸는 xlsx 쪽 팔레트다.
pub(super) fn parse_sheet_cond_formats(
    blocks: &[OoxmlNode],
    color: &dyn Fn(&OoxmlNode) -> PartResult<Option<String>>,
) -> SheetCondFormats {
    let mut rules = Vec::new();
    for block in blocks {
        let sqref = block.attr("sqref").unwrap_or("");
        let areas: Vec<XlsxMerge> = sqref.split_whitespace().filter_map(parse_range).collect();
        if areas.is_empty() {
            continue;
        }
        for rule in block.children_named("cfRule") {
            match parse_cf_rule(rule, &areas, color) {
                Ok(Some(rule)) => rules.push(rule),
                Ok(None) => {}
                Err(e) => log::warn!("[office] xlsx 조건부 서식 규칙 건너뜀 ({sqref}): {e}"),
            }
        }
    }
    // 정렬은 안정적이라 같은 priority 면 파일 순서가 이긴다.
    rules.sort_by_key(|r: &CfRule| r.priority);
    SheetCondFormats { rules }
}

fn bool_attr(node: &OoxmlNode, key: &str, default: bool) -> bool {
    match node.attr(key) {
        Some("1" | "true") => true,
        Some("0" | "false") => false,
        _ => default,
    }
}

fn num_attr(node: &OoxmlNode, key: &str) -> PartResult<Option<f64>> {
    node.attr(key).map(|v| v.trim().parse::<f64>().map_err(|_| format!("invalid {key} '{v}'"))).transpose()
}

/// 지원하지 않는 규칙은 Ok(None).
fn parse_cf_rule(
    rule: &OoxmlNode,
    areas: &[XlsxMerge],
    color: &dyn Fn(&OoxmlNode) -> PartResult<Option<String>>,
) -> PartResult<Option<CfRule>> {
    let kind = match rule.attr("type").unwrap_or("") {
        "cellIs" => {
            let op = match rule.attr("operator").unwrap_or("") {
                "between" => CfOperator::Between,
                "notBetween" => CfOperator::NotBetween,
                "equal" => CfOperator::Equal,
                "notEqual" => CfOperator::NotEqual,
                "greaterThan" => CfOperator::GreaterThan,
                "lessThan" => CfOperator::LessThan,
                "greaterThanOrEqual" => CfOperator::GreaterThanOrEqual,
                "lessThanOrEqual" => CfOperator::LessThanOrEqual,
                _ => return Ok(None),
            };
            let mut operands = Vec::new();
            for f in rule.children_named("formula") {
                match parse_operand(&f.text) {
                    Some(o) => operands.push(o),
                    None => return Ok(None), // 수식 피연산자 — 재계산은 범위 밖
                }
            }
            let need = if matches!(op, CfOperator::Between | CfOperator::NotBetween) { 2 } else { 1 };
            if operands.len() < need {
                return Err(format!("cellIs {op:?} needs {need} operand(s)"));
            }
            CfKind::CellIs { op, operands }
        }
        t @ ("containsText" | "notContainsText" | "beginsWith" | "endsWith") => {
            let mode = match t {
                "containsText" => CfTextMode::Contains,
                "notContainsText" => CfTextMode::NotContains,
                "beginsWith" => CfTextMode::BeginsWith,
                _ => CfTextMode::EndsWith,
            };
            let Some(needle) = rule.attr("text") else { return Err(format!("{t} without text")) };
            CfKind::Text { mode, needle: needle.to_lowercase() }
        }
        "containsBlanks" => CfKind::Blanks { want_blank: true },
        "notContainsBlanks" => CfKind::Blanks { want_blank: false },
        "containsErrors" => CfKind::Errors { want_error: true },
        "notContainsErrors" => CfKind::Errors { want_error: false },
        "duplicateValues" => CfKind::Duplicates { want_duplicate: true },
        "uniqueValues" => CfKind::Duplicates { want_duplicate: false },
        "top10" => {
            let rank = num_attr(rule, "rank")?.unwrap_or(10.0).max(0.0) as u32;
            CfKind::Top10 { rank, percent: bool_attr(rule, "percent", false), bottom: bool_attr(rule, "bottom", false) }
        }
        "aboveAverage" => {
            if rule.attr("stdDev").is_some() {
                return Ok(None); // 표준편차 기준은 지원 목록 밖
            }
            CfKind::Average { above: bool_attr(rule, "aboveAverage", true), equal: bool_attr(rule, "equalAverage", false) }
        }
        "colorScale" => {
            let Some(scale) = rule.child("colorScale") else { return Err("colorScale without body".into()) };
            let thresholds: Vec<&OoxmlNode> = scale.children_named("cfvo").collect();
            let colors: Vec<&OoxmlNode> = scale.children_named("color").collect();
            if !(2..=3).contains(&thresholds.len()) || thresholds.len() != colors.len() {
                return Err(format!("colorScale with {} cfvo / {} color", thresholds.len(), colors.len()));
            }
            let mut stops = Vec::new();
            for (t, c) in thresholds.iter().zip(&colors) {
                let Some(threshold) = parse_threshold(t)? else { return Ok(None) };
                let rgb = color(c)?.as_deref().and_then(|hex| hex_rgb(hex.trim_start_matches('#')));
                let Some(rgb) = rgb else { return Err("colorScale color without value".into()) };
                stops.push((threshold, rgb));
            }
            CfKind::ColorScale { stops }
        }
        "dataBar" => {
            let Some(bar) = rule.child("dataBar") else { return Err("dataBar without body".into()) };
            let thresholds: Vec<&OoxmlNode> = bar.children_named("cfvo").collect();
            if thresholds.len() != 2 {
                return Err(format!("dataBar with {} cfvo", thresholds.len()));
            }
            let (Some(min), Some(max)) = (parse_threshold(thresholds[0])?, parse_threshold(thresholds[1])?) else {
                return Ok(None);
            };
            let Some(color) = bar.child("color").map(color).transpose()?.flatten() else {
                return Err("dataBar without color".into());
            };
            CfKind::DataBar { min, max, color }
        }
        _ => return Ok(None), // expression · timePeriod · iconSet …
    };
    let priority = num_attr(rule, "priority")?.map_or(u32::MAX, |p| p.max(0.0) as u32);
    let dxf = num_attr(rule, "dxfId")?.map(|d| d.max(0.0) as usize);
    Ok(Some(CfRule { areas: areas.to_vec(), priority, stop_if_true: bool_attr(rule, "stopIfTrue", false), dxf, kind }))
}

/// `100` · `"완료"` · `$D$1` 만. 그 밖(함수 · 다른 시트 참조)은 None.
fn parse_operand(formula: &str) -> Option<CfOperand> {
    let f = formula.trim();
    if f.len() >= 2 && f.starts_with('"') && f.ends_with('"') {
        return Some(CfOperand::Text(f[1..f.len() - 1].replace("\"\"", "\"").to_lowercase()));
    }
    if let Ok(n) = f.parse::<f64>() {
        return Some(CfOperand::Num(n));
    }
    parse_cell_ref(f).map(|(c, r)| CfOperand::Cell(c, r))
}

fn parse_threshold(cfvo: &OoxmlNode) -> PartResult<Option<CfThreshold>> {
    let val = || -> PartResult<f64> {
        num_attr(cfvo, "val")?.ok_or_else(|| format!("cfvo {} without val", cfvo.attr("type").unwrap_or("")))
    };
    Ok(Some(match cfvo.attr("type").unwrap_or("") {
        "min" | "autoMin" => CfThreshold::Min,
        "max" | "autoMax" => CfThreshold::Max,
        "num" => CfThreshold::Num(val()?),
        "percent" => CfThreshold::Percent(val()?),
        "percentile" => CfThreshold::Percentile(val()?),
        // 수식 cfvo 는 숫자 하나면 받는다(엑셀이 `formula val="10"` 으로 적기도 한다).
        "formula" => match cfvo.attr("val").and_then(|v| v.trim().parse::<f64>().ok()) {
            Some(n) => CfThreshold::Num(n),
            None => return Ok(None),
        },
        _ => return Ok(None),
    }))
}

// ───────────────────────── 평가 ─────────────────────────

/// 비교용 값. 빈 셀은 상대가 숫자면 0, 글자면 "" 로 본다(엑셀 cellIs 와 같다).
#[derive(Debug, Clone, PartialEq)]
enum CfScalar {
    Blank,
    Num(f64),
    Text(String),
}

fn cf_compare(a: &CfScalar, b: &CfScalar) -> Ordering {
    use CfScalar::*;
    match (a, b) {
        (Blank, Blank) => Ordering::Equal,
        (Blank, Num(y)) => 0.0f64.partial_cmp(y).unwrap_or(Ordering::Equal),
        (Num(x), Blank) => x.partial_cmp(&0.0).unwrap_or(Ordering::Equal),
        (Blank, Text(t)) => "".cmp(t.as_str()),
        (Text(t), Blank) => t.as_str().cmp(""),
        (Num(x), Num(y)) => x.partial_cmp(y).unwrap_or(Ordering::Equal),
        (Text(x), Text(y)) => x.cmp(y),
        // 엑셀 정렬 순서: 숫자 < 글자.
        (Num(_), Text(_)) => Ordering::Less,
        (Text(_), Num(_)) => Ordering::Greater,
    }
}

fn is_blank(v: Option<&CfCellValue>) -> bool {
    v.is_none_or(|v| !v.error && v.num.is_none() && v.text.trim().is_empty())
}

fn scalar_of(v: Option<&CfCellValue>) -> CfScalar {
    match v {
        _ if is_blank(v) => CfScalar::Blank,
        Some(CfCellValue { num: Some(n), .. }) => CfScalar::Num(*n),
        Some(v) => CfScalar::Text(v.text.to_lowercase()),
        None => CfScalar::Blank,
    }
}

fn duplicate_key(v: &CfCellValue) -> String {
    match v.num {
        Some(n) => format!("n{n}"),
        None => format!("s{}", v.text.to_lowercase()),
    }
}

/// PERCENTILE.INC — 정렬된 값에서 선형 보간.
fn percentile_inc(sorted: &[f64], p: f64) -> f64 {
    let rank = (p / 100.0).clamp(0.0, 1.0) * (sorted.len() - 1) as f64;
    let lo = rank.floor() as usize;
    let hi = (lo + 1).min(sorted.len() - 1);
    sorted[lo] + (sorted[hi] - sorted[lo]) * (rank - lo as f64)
}

fn threshold_value(t: CfThreshold, sorted: &[f64]) -> f64 {
    let (min, max) = (sorted[0], sorted[sorted.len() - 1]);
    match t {
        CfThreshold::Min => min,
        CfThreshold::Max => max,
        CfThreshold::Num(n) => n,
        CfThreshold::Percent(p) => min + (max - min) * p / 100.0,
        CfThreshold::Percentile(p) => percentile_inc(sorted, p),
    }
}

/// RGB 선형 보간, 채널마다 반올림(.5 는 올린다 — FFFFFF→FF0000 의 가운데는 #ff8080).
fn lerp_rgb(a: (u8, u8, u8), b: (u8, u8, u8), t: f64) -> String {
    let ch = |x: u8, y: u8| (x as f64 + (y as f64 - x as f64) * t.clamp(0.0, 1.0)).round() as u8;
    format!("#{:02x}{:02x}{:02x}", ch(a.0, b.0), ch(a.1, b.1), ch(a.2, b.2))
}

fn color_scale_at(stops: &[(f64, (u8, u8, u8))], x: f64) -> String {
    let first = stops[0];
    if x <= first.0 {
        return lerp_rgb(first.1, first.1, 0.0);
    }
    for pair in stops.windows(2) {
        let ((v0, c0), (v1, c1)) = (pair[0], pair[1]);
        if x <= v1 {
            let t = if v1 > v0 { (x - v0) / (v1 - v0) } else { 1.0 };
            return lerp_rgb(c0, c1, t);
        }
    }
    let last = stops[stops.len() - 1];
    lerp_rgb(last.1, last.1, 0.0)
}

/// 규칙 하나가 범위 전체에서 미리 알아야 하는 것(값 정렬 · 평균 · 중복 수).
struct CfRuleStats {
    sorted: Vec<f64>,
    counts: HashMap<String, usize>,
}

fn rule_stats(rule: &CfRule, values: &HashMap<(u32, u32), CfCellValue>) -> CfRuleStats {
    let mut sorted = Vec::new();
    let mut counts: HashMap<String, usize> = HashMap::new();
    let need_counts = matches!(rule.kind, CfKind::Duplicates { .. });
    // 값 맵을 한 번 훑는다 — 범위(A:A 같은 열 전체)를 칸마다 돌면 백만 번이다.
    for (&(r, c), v) in values {
        if !rule.areas.iter().any(|a| in_area(a, r, c)) || v.error || is_blank(Some(v)) {
            continue;
        }
        if let Some(n) = v.num {
            sorted.push(n);
        }
        if need_counts {
            *counts.entry(duplicate_key(v)).or_default() += 1;
        }
    }
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(Ordering::Equal));
    CfRuleStats { sorted, counts }
}

/// 규칙의 결과: None = 해당 없음, Some((서식, 막대)).
enum CfHit {
    Format,
    Bg(String),
    Bar(XlsxDataBar),
}

fn evaluate_rule_at(
    rule: &CfRule,
    stats: &CfRuleStats,
    values: &HashMap<(u32, u32), CfCellValue>,
    r: u32,
    c: u32,
) -> Option<CfHit> {
    let v = values.get(&(r, c));
    let error = v.is_some_and(|v| v.error);
    let num = v.filter(|v| !v.error).and_then(|v| v.num);
    let hit = match &rule.kind {
        CfKind::CellIs { op, operands } => {
            if error {
                return None;
            }
            let cell = scalar_of(v);
            let operand = |o: &CfOperand| match o {
                CfOperand::Num(n) => CfScalar::Num(*n),
                CfOperand::Text(t) => CfScalar::Text(t.clone()),
                CfOperand::Cell(oc, or) => scalar_of(values.get(&(*or, *oc))),
            };
            let a = operand(&operands[0]);
            let ord = cf_compare(&cell, &a);
            match op {
                CfOperator::Equal => ord == Ordering::Equal,
                CfOperator::NotEqual => ord != Ordering::Equal,
                CfOperator::GreaterThan => ord == Ordering::Greater,
                CfOperator::LessThan => ord == Ordering::Less,
                CfOperator::GreaterThanOrEqual => ord != Ordering::Less,
                CfOperator::LessThanOrEqual => ord != Ordering::Greater,
                CfOperator::Between | CfOperator::NotBetween => {
                    let b = operand(&operands[1]);
                    let (lo, hi) = if cf_compare(&a, &b) == Ordering::Greater { (b, a) } else { (a, b) };
                    let inside = cf_compare(&cell, &lo) != Ordering::Less && cf_compare(&cell, &hi) != Ordering::Greater;
                    inside == (*op == CfOperator::Between)
                }
            }
        }
        CfKind::Text { mode, needle } => {
            if error {
                return None;
            }
            let hay = match v {
                Some(v) if !is_blank(Some(v)) => v.text.to_lowercase(),
                _ => String::new(),
            };
            match mode {
                CfTextMode::Contains => hay.contains(needle.as_str()),
                CfTextMode::NotContains => !hay.contains(needle.as_str()),
                CfTextMode::BeginsWith => hay.starts_with(needle.as_str()),
                CfTextMode::EndsWith => hay.ends_with(needle.as_str()),
            }
        }
        CfKind::Blanks { want_blank } => is_blank(v) == *want_blank,
        CfKind::Errors { want_error } => error == *want_error,
        CfKind::Duplicates { want_duplicate } => match v {
            Some(v) if !v.error && !is_blank(Some(v)) => {
                (stats.counts.get(&duplicate_key(v)).copied().unwrap_or(0) > 1) == *want_duplicate
            }
            _ => false,
        },
        CfKind::Top10 { rank, percent, bottom } => {
            let (Some(x), n) = (num, stats.sorted.len()) else { return None };
            let k = if *percent { ((n as u64 * u64::from(*rank)) / 100).max(1) as usize } else { *rank as usize }.min(n);
            if k == 0 {
                return None;
            }
            if *bottom { x <= stats.sorted[k - 1] } else { x >= stats.sorted[n - k] }
        }
        CfKind::Average { above, equal } => {
            let Some(x) = num else { return None };
            if stats.sorted.is_empty() {
                return None;
            }
            let avg = stats.sorted.iter().sum::<f64>() / stats.sorted.len() as f64;
            match (above, equal) {
                (true, false) => x > avg,
                (true, true) => x >= avg,
                (false, false) => x < avg,
                (false, true) => x <= avg,
            }
        }
        CfKind::ColorScale { stops } => {
            let x = num?;
            if stats.sorted.is_empty() {
                return None;
            }
            let at: Vec<(f64, (u8, u8, u8))> = stops.iter().map(|(t, rgb)| (threshold_value(*t, &stats.sorted), *rgb)).collect();
            return Some(CfHit::Bg(color_scale_at(&at, x)));
        }
        CfKind::DataBar { min, max, color } => {
            let x = num?;
            if stats.sorted.is_empty() {
                return None;
            }
            let (lo, hi) = (threshold_value(*min, &stats.sorted), threshold_value(*max, &stats.sorted));
            // 바닥은 0 — 엑셀은 최솟값에도 짧은 막대(minLength 10%)를 그리지만, 화면은 칸 폭 대비 비율로 그리고
            // 0 기준이어야 값끼리의 비율이 그대로 읽힌다. 모두 같은 값이면 꽉 채운다.
            let pct = if hi > lo { ((x - lo) / (hi - lo) * 100.0).clamp(0.0, 100.0) } else { 100.0 };
            return Some(CfHit::Bar(XlsxDataBar { pct: (pct * 100.0).round() / 100.0, color: color.clone() }));
        }
    };
    hit.then_some(CfHit::Format)
}

/// `rows` × `0..cols` 안에서 규칙 범위에 든 칸마다 덮어쓸 서식 · 막대. 범위 통계(top10 · 평균 · 색조 · 막대)는
/// `values` 전체로 낸다 — 조각 밖 행의 값도 기준에 들어간다.
pub(super) fn evaluate_cond_formats(
    cf: &SheetCondFormats,
    values: &HashMap<(u32, u32), CfCellValue>,
    dxfs: &[CfFormat],
    rows: Range<u32>,
    cols: u32,
) -> HashMap<(u32, u32), CfCellResult> {
    let mut out: HashMap<(u32, u32), CfCellResult> = HashMap::new();
    if rows.is_empty() || cols == 0 {
        return out;
    }
    for rule in &cf.rules {
        let stats = rule_stats(rule, values);
        let dxf = rule.dxf.and_then(|i| dxfs.get(i));
        for area in &rule.areas {
            let (r1, r2) = (area.r1.max(rows.start), area.r2.min(rows.end - 1));
            let c2 = area.c2.min(cols - 1);
            if r1 > r2 || area.c1 > c2 {
                continue;
            }
            // ponytail: 범위 ∩ 조각을 칸마다 돈다(규칙 수 × 조각 칸 수). 빈 행이 아주 긴 조각에서 느려지면
            // 빈 칸이 맞을 수 없는 규칙(top10 · 색조 …)은 값 맵의 칸만 돌게 바꾼다.
            for r in r1..=r2 {
                for c in area.c1..=c2 {
                    if out.get(&(r, c)).is_some_and(|res| res.stopped) {
                        continue;
                    }
                    let Some(hit) = evaluate_rule_at(rule, &stats, values, r, c) else { continue };
                    let res = out.entry((r, c)).or_default();
                    match hit {
                        CfHit::Format => {
                            if let Some(d) = dxf {
                                res.format.fill_missing(d);
                            }
                        }
                        CfHit::Bg(bg) => res.format.fill_missing(&CfFormat { bg: Some(bg), ..CfFormat::default() }),
                        CfHit::Bar(bar) => {
                            if res.bar.is_none() {
                                res.bar = Some(bar);
                            }
                        }
                    }
                    res.stopped |= rule.stop_if_true;
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::office::ooxml_package::parse_ooxml_tree;

    fn hex_color(node: &OoxmlNode) -> PartResult<Option<String>> {
        Ok(node.attr("rgb").map(|v| format!("#{}", &v[v.len() - 6..]).to_lowercase()))
    }

    fn rules(xml: &str) -> SheetCondFormats {
        let root = parse_ooxml_tree(format!("<worksheet>{xml}</worksheet>").as_bytes()).unwrap();
        let blocks: Vec<OoxmlNode> = root.children_named("conditionalFormatting").cloned().collect();
        parse_sheet_cond_formats(&blocks, &hex_color)
    }

    fn num(n: f64) -> CfCellValue {
        CfCellValue { num: Some(n), text: n.to_string(), error: false }
    }

    fn text(s: &str) -> CfCellValue {
        CfCellValue { num: None, text: s.into(), error: false }
    }

    /// A열(0열)에 위에서부터 값을 놓는다.
    fn column(vals: Vec<CfCellValue>) -> HashMap<(u32, u32), CfCellValue> {
        vals.into_iter().enumerate().map(|(i, v)| ((i as u32, 0), v)).collect()
    }

    fn red() -> CfFormat {
        CfFormat { color: Some("#ff0000".into()), bg: Some("#ffc7ce".into()), ..CfFormat::default() }
    }

    fn bold() -> CfFormat {
        CfFormat { bold: Some(true), bg: Some("#00ff00".into()), ..CfFormat::default() }
    }

    fn eval(xml: &str, values: &HashMap<(u32, u32), CfCellValue>, rows: u32) -> HashMap<(u32, u32), CfCellResult> {
        evaluate_cond_formats(&rules(xml), values, &[red(), bold()], 0..rows, 4)
    }

    fn hit_rows(out: &HashMap<(u32, u32), CfCellResult>, c: u32) -> Vec<u32> {
        let mut rows: Vec<u32> = out.iter().filter(|(k, v)| k.1 == c && v.format != CfFormat::default()).map(|(k, _)| k.0).collect();
        rows.sort();
        rows
    }

    #[test]
    fn xlsx_condfmt_cell_is_operators() {
        let values = column(vec![num(50.0), num(150.0), num(100.0)]);
        let out = eval(
            r#"<conditionalFormatting sqref="A1:A3"><cfRule type="cellIs" dxfId="0" priority="1" operator="greaterThan"><formula>100</formula></cfRule></conditionalFormatting>"#,
            &values,
            3,
        );
        assert_eq!(hit_rows(&out, 0), [1]);
        assert_eq!(out[&(1, 0)].format, red());

        let values = column(vec![num(5.0), num(10.0), num(15.0), num(20.0), num(25.0)]);
        let out = eval(
            r#"<conditionalFormatting sqref="A1:A5"><cfRule type="cellIs" dxfId="0" priority="1" operator="between"><formula>20</formula><formula>10</formula></cfRule></conditionalFormatting>"#,
            &values,
            5,
        );
        assert_eq!(hit_rows(&out, 0), [1, 2, 3], "between 은 양끝 포함, 피연산자 순서 무관");

        let values = column(vec![text("완료"), text("진행"), text("완료")]);
        let out = eval(
            r#"<conditionalFormatting sqref="A1:A3"><cfRule type="cellIs" dxfId="0" priority="1" operator="equal"><formula>"완료"</formula></cfRule></conditionalFormatting>"#,
            &values,
            3,
        );
        assert_eq!(hit_rows(&out, 0), [0, 2]);

        // 피연산자가 셀 참조 — D1(=행 0, 열 3)은 규칙 범위 밖이지만 값을 모아 둔다.
        let cf = rules(
            r#"<conditionalFormatting sqref="A1:A3"><cfRule type="cellIs" dxfId="0" priority="1" operator="greaterThanOrEqual"><formula>$D$1</formula></cfRule></conditionalFormatting>"#,
        );
        assert!(cf.wants(0, 3) && !cf.wants(1, 3));
        let mut values = column(vec![num(1.0), num(7.0), num(9.0)]);
        values.insert((0, 3), num(7.0));
        let out = evaluate_cond_formats(&cf, &values, &[red()], 0..3, 4);
        assert_eq!(hit_rows(&out, 0), [1, 2]);
    }

    #[test]
    fn xlsx_condfmt_text_blank_error_rules() {
        let values = column(vec![text("입력 오류 있음"), text("정상"), CfCellValue { num: None, text: "#N/A".into(), error: true }]);
        let out = eval(
            r#"<conditionalFormatting sqref="A1:A3"><cfRule type="containsText" dxfId="0" priority="1" operator="containsText" text="오류"><formula>NOT(ISERROR(SEARCH("오류",A1)))</formula></cfRule></conditionalFormatting>"#,
            &values,
            3,
        );
        assert_eq!(hit_rows(&out, 0), [0], "수식은 무시하고 text 속성으로 찾는다, 오류 셀은 아니다");

        let values = column(vec![num(1.0), text("   "), num(3.0)]);
        let out = eval(
            r#"<conditionalFormatting sqref="A1:A4"><cfRule type="containsBlanks" dxfId="0" priority="1"><formula>LEN(TRIM(A1))=0</formula></cfRule></conditionalFormatting>"#,
            &values,
            4,
        );
        assert_eq!(hit_rows(&out, 0), [1, 3], "공백뿐인 글자 · 값이 없는 칸 모두 빈 칸");
        assert!(out[&(3, 0)].format.shows_on_blank());

        let values = column(vec![num(1.0), CfCellValue { num: None, text: "#DIV/0!".into(), error: true }]);
        let out = eval(r#"<conditionalFormatting sqref="A1:A2"><cfRule type="containsErrors" dxfId="0" priority="1"/></conditionalFormatting>"#, &values, 2);
        assert_eq!(hit_rows(&out, 0), [1]);
    }

    #[test]
    fn xlsx_condfmt_duplicates_top_average() {
        let values = column(vec![text("a"), text("B"), text("A"), num(3.0), num(3.0), num(4.0)]);
        let out = eval(r#"<conditionalFormatting sqref="A1:A6"><cfRule type="duplicateValues" dxfId="0" priority="1"/></conditionalFormatting>"#, &values, 6);
        assert_eq!(hit_rows(&out, 0), [0, 2, 3, 4], "글자는 대소문자 무시");
        let out = eval(r#"<conditionalFormatting sqref="A1:A6"><cfRule type="uniqueValues" dxfId="0" priority="1"/></conditionalFormatting>"#, &values, 6);
        assert_eq!(hit_rows(&out, 0), [1, 5]);

        let values = column(vec![num(10.0), num(50.0), num(30.0), num(40.0), text("x")]);
        let out = eval(r#"<conditionalFormatting sqref="A1:A5"><cfRule type="top10" dxfId="0" priority="1" rank="2"/></conditionalFormatting>"#, &values, 5);
        assert_eq!(hit_rows(&out, 0), [1, 3], "큰 값 2개");
        // 4개의 50% = 2개, 아래쪽
        let out = eval(r#"<conditionalFormatting sqref="A1:A5"><cfRule type="top10" dxfId="0" priority="1" rank="50" percent="1" bottom="1"/></conditionalFormatting>"#, &values, 5);
        assert_eq!(hit_rows(&out, 0), [0, 2]);

        // 평균 32.5
        let out = eval(r#"<conditionalFormatting sqref="A1:A5"><cfRule type="aboveAverage" dxfId="0" priority="1"/></conditionalFormatting>"#, &values, 5);
        assert_eq!(hit_rows(&out, 0), [1, 3]);
        let out = eval(r#"<conditionalFormatting sqref="A1:A5"><cfRule type="aboveAverage" dxfId="0" priority="1" aboveAverage="0"/></conditionalFormatting>"#, &values, 5);
        assert_eq!(hit_rows(&out, 0), [0, 2]);
    }

    #[test]
    fn xlsx_condfmt_color_scale_and_data_bar() {
        let values = column(vec![num(0.0), num(50.0), num(100.0)]);
        let out = eval(
            r#"<conditionalFormatting sqref="A1:A3"><cfRule type="colorScale" priority="1"><colorScale><cfvo type="min"/><cfvo type="max"/><color rgb="FFFFFFFF"/><color rgb="FFFF0000"/></colorScale></cfRule></conditionalFormatting>"#,
            &values,
            3,
        );
        assert_eq!(out[&(0, 0)].format.bg.as_deref(), Some("#ffffff"));
        assert_eq!(out[&(1, 0)].format.bg.as_deref(), Some("#ff8080"), "127.5 는 반올림해 0x80");
        assert_eq!(out[&(2, 0)].format.bg.as_deref(), Some("#ff0000"));

        let values = column(vec![num(1.0), num(2.0), num(3.0), num(4.0), num(5.0)]);
        let out = eval(
            r#"<conditionalFormatting sqref="A1:A5"><cfRule type="colorScale" priority="1"><colorScale><cfvo type="min"/><cfvo type="percentile" val="50"/><cfvo type="max"/><color rgb="FFF8696B"/><color rgb="FFFFEB84"/><color rgb="FF63BE7B"/></colorScale></cfRule></conditionalFormatting>"#,
            &values,
            5,
        );
        assert_eq!(out[&(0, 0)].format.bg.as_deref(), Some("#f8696b"));
        assert_eq!(out[&(2, 0)].format.bg.as_deref(), Some("#ffeb84"), "백분위 50 = 가운데 값 3");
        assert_eq!(out[&(4, 0)].format.bg.as_deref(), Some("#63be7b"));

        let values = column(vec![num(10.0), num(20.0), num(30.0)]);
        let out = eval(
            r#"<conditionalFormatting sqref="A1:A3"><cfRule type="dataBar" priority="1"><dataBar><cfvo type="min"/><cfvo type="max"/><color rgb="FF638EC6"/></dataBar></cfRule></conditionalFormatting>"#,
            &values,
            3,
        );
        assert_eq!(out[&(2, 0)].bar, Some(XlsxDataBar { pct: 100.0, color: "#638ec6".into() }));
        assert_eq!(out[&(1, 0)].bar.as_ref().map(|b| b.pct), Some(50.0));
        assert_eq!(out[&(0, 0)].bar.as_ref().map(|b| b.pct), Some(0.0), "바닥은 0");
    }

    #[test]
    fn xlsx_condfmt_priority_stop_and_skips() {
        let values = column(vec![num(150.0), num(5.0)]);
        // priority 2(빨강)가 파일에서 먼저 나와도 priority 1(초록 배경 · 굵게)이 배경을 이긴다. 글자색은 1 이 비워 둬서 2 가 채운다.
        let out = eval(
            r#"<conditionalFormatting sqref="A1:A2"><cfRule type="cellIs" dxfId="0" priority="2" operator="greaterThan"><formula>100</formula></cfRule><cfRule type="cellIs" dxfId="1" priority="1" operator="greaterThan"><formula>100</formula></cfRule></conditionalFormatting>"#,
            &values,
            2,
        );
        let f = &out[&(0, 0)].format;
        assert_eq!((f.bg.as_deref(), f.bold, f.color.as_deref()), (Some("#00ff00"), Some(true), Some("#ff0000")));

        // stopIfTrue 뒤 규칙은 무시
        let out = eval(
            r#"<conditionalFormatting sqref="A1:A2"><cfRule type="cellIs" dxfId="1" priority="1" stopIfTrue="1" operator="greaterThan"><formula>100</formula></cfRule><cfRule type="cellIs" dxfId="0" priority="2" operator="greaterThan"><formula>0</formula></cfRule></conditionalFormatting>"#,
            &values,
            2,
        );
        assert_eq!(out[&(0, 0)].format, bold());
        assert_eq!(out[&(1, 0)].format, red());

        // expression · iconSet 은 건너뛰고 나머지는 적용 · sqref 가 범위 둘
        let cf = rules(
            r#"<conditionalFormatting sqref="A1:A2 C1:C2"><cfRule type="expression" dxfId="1" priority="1"><formula>MOD(ROW(),2)=0</formula></cfRule><cfRule type="iconSet" priority="2"><iconSet><cfvo type="percent" val="0"/></iconSet></cfRule><cfRule type="cellIs" dxfId="0" priority="3" operator="greaterThan"><formula>100</formula></cfRule></conditionalFormatting>"#,
        );
        assert_eq!(cf.rules.len(), 1);
        let mut values = column(vec![num(150.0), num(5.0)]);
        values.insert((1, 2), num(200.0));
        let out = evaluate_cond_formats(&cf, &values, &[red(), bold()], 0..2, 4);
        assert_eq!(hit_rows(&out, 0), [0]);
        assert_eq!(hit_rows(&out, 2), [1]);
        assert!(hit_rows(&out, 1).is_empty(), "범위 사이 열은 건드리지 않는다");
    }

    #[test]
    fn xlsx_condfmt_stats_use_values_outside_rows() {
        // 평가 칸은 0..2 행뿐이지만 top10 기준은 범위 전체(행 4 의 99 포함)
        let values = column(vec![num(10.0), num(20.0), num(5.0), num(1.0), num(99.0)]);
        let out = eval(r#"<conditionalFormatting sqref="A1:A5"><cfRule type="top10" dxfId="0" priority="1" rank="2"/></conditionalFormatting>"#, &values, 2);
        assert_eq!(hit_rows(&out, 0), [1], "큰 값 2개 = 99 · 20");
    }
}
