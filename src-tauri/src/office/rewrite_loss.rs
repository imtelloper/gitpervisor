//! 문서를 통째로 다시 쓰는 도구(commands/office_app.rs)가 원본에서 무엇을 잃었는지 센다 — 덮어쓰기 전에 사용자에게 묻기 위한 것이다.
//!
//! 2026-12-22 검증에서 실제 Excel 파일을 열어 저장하니 그룹 도형 · SmartArt · 슬라이서 · 셀 안의 부분 서식이 말없이 사라졌다. 도구마다 모르는 기능이
//! 다르고 판이 바뀌면 또 달라지므로, 도구의 말을 믿지 않고 **결과 파일을 원본과 견준다**.
//!
//! 세는 것은 이런 도구가 잘 잃는 것들뿐이다. 줄어든 것이 사용자가 지운 것일 수도 있어 막지 않고 묻기만 한다. OOXML(zip)이 아니면 빈 목록이다.

use std::collections::BTreeMap;
use std::io::{BufReader, Cursor, Read};

use quick_xml::events::{BytesStart, Event};
use quick_xml::name::ResolveResult;
use quick_xml::{NsReader, Reader};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum OfficeFeature {
    RichTextCells,
    GradientFills,
    PatternFills,
    ShapeKinds,
    GroupedShapes,
    Connectors,
    TextBoxes,
    RotatedObjects,
    CroppedPictures,
    Pictures,
    VectorPictures,
    PictureEffects,
    Models3d,
    SmartArt,
    Charts,
    ChartDetails,
    Slicers,
    PivotTables,
    Scenarios,
    Sparklines,
    SparklineSettings,
    FormControls,
    EmbeddedObjects,
    Macros,
    ExternalLinks,
    DataConnections,
    Equations,
    TrackedChanges,
    Comments,
    Notes,
    Bookmarks,
    DiagonalBorders,
    TextFitting,
    CellSpacing,
    Fields,
    ContentControls,
    Animations,
    AnimationEffects,
    Transitions,
    Media,
    Ink,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OfficeFeatureLoss {
    pub feature: OfficeFeature,
    pub before: usize,
    pub after: usize,
}

/// 부품 하나를 풀어 읽는 상한 — 압축 폭탄이 메모리를 다 먹지 않게. 넘는 부품은 상한까지만 센다.
const PART_MAX_BYTES: u64 = 512 * 1024 * 1024;

/// 기능 → 종류 → 개수. 종류를 가리지 않는 기능은 빈 이름 하나다. 도형 · 애니메이션은 개수가 그대로여도 종류가 바뀐다 — 순서도 상자가 전부 네모가 되고
/// 효과가 전부 "서서히"가 된 실제 결과가 그랬다(2026-12-22).
type Counts = BTreeMap<OfficeFeature, BTreeMap<String, usize>>;

fn add(counts: &mut Counts, feature: OfficeFeature, kind: &str) {
    let n = counts.entry(feature).or_default().entry(kind.to_string()).or_default();
    // 균등 분할은 같은 w:id 를 쓰는 조각들이 한 덩어리다 — 조각이 합쳐져도 잃은 것이 아니다
    *n = if feature == OfficeFeature::TextFitting { 1 } else { *n + 1 };
}

/// `after` 에서 `before` 보다 줄어든 것들. 어느 한쪽이라도 읽지 못하면 None — 부르는 쪽은 "모른다"로 다룬다.
pub fn office_rewrite_losses(before: &[u8], after: &[u8]) -> Option<Vec<OfficeFeatureLoss>> {
    let (before, after) = (count_features(before)?, count_features(after)?);
    Some(
        before
            .into_iter()
            .filter_map(|(feature, kinds)| {
                let now = after.get(&feature);
                let kept: usize = kinds.iter().map(|(kind, n)| now.and_then(|k| k.get(kind)).copied().unwrap_or(0).min(*n)).sum();
                let before = kinds.values().sum();
                (kept < before).then_some(OfficeFeatureLoss { feature, before, after: kept })
            })
            .collect(),
    )
}

/// XML 부품이 전부 이름공간까지 맞게 짜여 있는가 — 아니면 그 부품 이름. 도구가 `p188:` 같은 접두사의 선언을 빠뜨려 아무 데서도 안 열리는 파일을 쓴 적이
/// 있다(2026-12-22). 그런 결과로 원본을 덮지 않는다.
pub fn office_malformed_part(bytes: &[u8]) -> Option<String> {
    let mut zip = match zip::ZipArchive::new(Cursor::new(bytes)) {
        Ok(zip) => zip,
        Err(e) => return Some(e.to_string()),
    };
    for i in 0..zip.len() {
        let file = match zip.by_index(i) {
            Ok(file) => file,
            Err(e) => return Some(e.to_string()),
        };
        let name = file.name().to_string();
        let lower = name.to_ascii_lowercase();
        if (lower.ends_with(".xml") || lower.ends_with(".rels")) && !xml_is_well_formed(BufReader::new(file.take(PART_MAX_BYTES))) {
            return Some(name);
        }
    }
    None
}

fn xml_is_well_formed(input: impl std::io::BufRead) -> bool {
    let mut reader = NsReader::from_reader(input);
    let mut buf = Vec::new();
    let (mut depth, mut roots) = (0usize, 0usize);
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) | Ok(Event::Empty(e)) if unknown_prefix(&reader, &e) => return false,
            Ok(Event::Start(_)) => {
                roots += usize::from(depth == 0);
                depth += 1;
            }
            Ok(Event::Empty(_)) => roots += usize::from(depth == 0),
            Ok(Event::End(_)) => depth -= 1,
            Ok(Event::Eof) => return depth == 0 && roots == 1,
            Ok(_) => {}
            Err(_) => return false,
        }
        buf.clear();
    }
}

fn unknown_prefix<R>(reader: &NsReader<R>, e: &BytesStart<'_>) -> bool {
    matches!(reader.resolve_element(e.name()).0, ResolveResult::Unknown(_))
        || e.attributes().any(|a| a.is_err() || a.is_ok_and(|a| matches!(reader.resolve_attribute(a.key).0, ResolveResult::Unknown(_))))
}

pub fn is_ooxml_zip(bytes: &[u8]) -> bool {
    bytes.starts_with(b"PK\x03\x04")
}

fn count_features(bytes: &[u8]) -> Option<Counts> {
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).ok()?;
    let mut counts = Counts::new();
    for i in 0..zip.len() {
        let mut file = zip.by_index(i).ok()?;
        let name = file.name().to_ascii_lowercase();
        if let Some(feature) = part_feature(&name) {
            add(&mut counts, feature, "");
        }
        if name.ends_with(".xml") && !name.contains("/theme/") && !name.contains("slidelayout") && !name.contains("slidemaster") {
            count_xml(&name, BufReader::new((&mut file).take(PART_MAX_BYTES)), &mut counts)?;
        }
    }
    Some(counts)
}

/// XML 이 아닌 부품만 이름으로 센다. XML 부품은 이름이 아니라 내용(`element_feature`)으로 센다 — 이름은 규격상 뜻이 없고, 도구가 차트를 그대로 들고
/// 가면서 `chart1.xml` 을 `kept3.xml` 로 바꾼 것을 "차트가 사라졌다"고 읽은 적이 있다.
fn part_feature(name: &str) -> Option<OfficeFeature> {
    name.ends_with("vbaproject.bin").then_some(OfficeFeature::Macros)
}

fn attr(e: &BytesStart<'_>, name: &[u8]) -> Option<String> {
    e.attributes().flatten().find(|a| a.key.local_name().as_ref() == name).map(|a| String::from_utf8_lossy(&a.value).into_owned())
}

fn nonzero(v: Option<String>) -> bool {
    v.is_some_and(|v| v.trim_end_matches('%').parse::<f64>().is_ok_and(|n| n != 0.0))
}

/// 이 요소가 세는 기능과 그 종류.
fn element_feature(part: &str, e: &BytesStart<'_>) -> Option<(OfficeFeature, String)> {
    use OfficeFeature as F;
    let word = part.starts_with("word/");
    let slide = part.starts_with("ppt/slides/");
    let local = String::from_utf8_lossy(e.local_name().as_ref()).into_owned();
    match local.as_str() {
        // 네모와 선은 그림 · 글 상자의 기본 모양이기도 해서, 다시 쓰며 늘고 주는 것이 손실이 아니다
        "prstGeom" => return attr(e, b"prst").filter(|k| k != "rect" && k != "line").map(|k| (F::ShapeKinds, k)),
        "grayscl" | "biLevel" | "duotone" | "lum" | "softEdge" | "glow" | "outerShdw" | "innerShdw" | "reflection" => return Some((F::PictureEffects, local)),
        // 데이터 범위가 옮겨지면 차트를 제 모형으로 다시 쓰는 도구가 있다 — 차트 수는 그대로인데 계열 · 서식 · 데이터 통합 문서(externalData)가 빠진다
        "ser" | "series" | "spPr" | "txPr" | "dLbls" | "externalData" if part.contains("/chart") => return Some((F::ChartDetails, local)),
        "sparklineGroup" => {
            let set = |k: &&str| attr(e, k.as_bytes()).is_some_and(|v| v != "0" && v != "false");
            let kind = ["type", "high", "low", "first", "last", "negative", "markers", "lineWeight"].iter().filter(|k| set(k)).copied().collect::<Vec<_>>().join(" ");
            return Some((F::SparklineSettings, kind));
        }
        "fitText" if word => return Some((F::TextFitting, attr(e, b"id").unwrap_or_default())),
        "anim" | "animClr" | "animEffect" | "animMotion" | "animRot" | "animScale" if slide => {
            let detail = [b"filter".as_slice(), b"transition", b"path"].iter().filter_map(|k| attr(e, k)).collect::<Vec<_>>().join(" ");
            return Some((F::AnimationEffects, format!("{local} {detail}")));
        }
        _ => {}
    }
    let feature = match e.local_name().as_ref() {
        // 부품의 뿌리 요소 — 부품 하나에 하나다
        b"chartSpace" => F::Charts,
        b"slicerCacheDefinition" | b"timelineCacheDefinition" => F::Slicers,
        b"pivotTableDefinition" => F::PivotTables,
        b"formControlPr" | b"ocx" => F::FormControls,
        // 개체의 파일은 도구마다 다른 폴더에 둔다(embeddings · media) — 문서에 놓인 자리로 센다
        b"oleObj" | b"oleObject" | b"OLEObject" => F::EmbeddedObjects,
        b"externalLink" => F::ExternalLinks,
        b"connection" | b"queryTable" => F::DataConnections,
        b"notes" if part.starts_with("ppt/") => F::Notes,
        // 다이어그램은 그것을 놓은 자리(dgm:relIds)로 센다
        b"relIds" => F::SmartArt,
        b"gradientFill" => F::GradientFills,
        b"patternFill" if !matches!(attr(e, b"patternType").as_deref(), None | Some("none" | "solid" | "gray125")) => F::PatternFills,
        b"grpSp" | b"wgp" => F::GroupedShapes,
        b"cxnSp" => F::Connectors,
        // 워크시트 도형의 글 상자는 속성으로, 문서의 것은 내용 요소로 적힌다
        b"cNvSpPr" if attr(e, b"txBox").as_deref() == Some("1") => F::TextBoxes,
        b"txbxContent" => F::TextBoxes,
        b"xfrm" if nonzero(attr(e, b"rot")) => F::RotatedObjects,
        b"srcRect" if [b"l", b"t", b"r", b"b"].iter().any(|k| nonzero(attr(e, *k))) => F::CroppedPictures,
        b"blip" if attr(e, b"embed").is_some() || attr(e, b"link").is_some() => F::Pictures,
        b"svgBlip" => F::VectorPictures,
        b"scenario" => F::Scenarios,
        b"sparkline" => F::Sparklines,
        b"oMath" => F::Equations,
        b"ins" | b"del" | b"moveFrom" | b"moveTo" if word => F::TrackedChanges,
        b"commentReference" => F::Comments,
        b"comment" if !word => F::Comments,
        b"footnoteReference" | b"endnoteReference" => F::Notes,
        // _GoBack 은 Word 가 마지막 편집 자리를 적어 두는 숨은 책갈피다
        b"bookmarkStart" if word && !attr(e, b"name").is_some_and(|n| n.starts_with("_GoBack")) => F::Bookmarks,
        // 필드 명령(instrText)은 여러 조각으로 쪼개져 있다 합쳐지기도 한다 — 시작 표시로 센다
        b"fldSimple" if word => F::Fields,
        b"fldChar" if word && attr(e, b"fldCharType").as_deref() == Some("begin") => F::Fields,
        b"tl2br" | b"tr2bl" if word && !matches!(attr(e, b"val").as_deref(), None | Some("nil" | "none")) => F::DiagonalBorders,
        b"diagonal" if attr(e, b"style").is_some() => F::DiagonalBorders,
        b"tblCellSpacing" if word => F::CellSpacing,
        b"model3d" => F::Models3d,
        b"contentPart" => F::Ink,
        b"sdt" if word => F::ContentControls,
        b"timing" => F::Animations,
        b"transition" => F::Transitions,
        b"videoFile" | b"audioFile" => F::Media,
        _ => return None,
    };
    Some((feature, String::new()))
}

/// 요소를 센다. `mc:Fallback` 안은 건너뛴다 — 같은 도형을 옛 형식으로 한 번 더 적은 것이라, 다시 쓰며 빼도 잃은 것이 아니다.
fn count_xml(part: &str, input: impl std::io::BufRead, counts: &mut Counts) -> Option<()> {
    let mut reader = Reader::from_reader(input);
    let mut buf = Vec::new();
    let mut fallback_depth = 0usize;
    // 셀 글의 서식 조각(<r>) 수 — 둘 이상이면 셀 안에 서로 다른 서식이 있다
    let mut runs_in_cell_text: Option<usize> = None;
    loop {
        let event = reader.read_event_into(&mut buf).ok()?;
        let (start, empty) = match &event {
            Event::Start(e) => (Some(e), false),
            Event::Empty(e) => (Some(e), true),
            Event::End(e) => {
                match e.local_name().as_ref() {
                    b"Fallback" => fallback_depth = fallback_depth.saturating_sub(1),
                    b"si" | b"is" if runs_in_cell_text.take().is_some_and(|n| n > 1) => {
                        add(counts, OfficeFeature::RichTextCells, "");
                    }
                    _ => {}
                }
                (None, false)
            }
            Event::Eof => return Some(()),
            _ => (None, false),
        };
        if let Some(e) = start {
            match e.local_name().as_ref() {
                b"Fallback" if !empty => fallback_depth += 1,
                b"si" | b"is" if !empty && part.starts_with("xl/") => runs_in_cell_text = Some(0),
                b"r" => {
                    if let Some(n) = runs_in_cell_text.as_mut() {
                        *n += 1;
                    }
                }
                _ => {}
            }
            if fallback_depth == 0 {
                if let Some((feature, kind)) = element_feature(part, e) {
                    add(counts, feature, &kind);
                }
            }
        }
        buf.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::office::xlsx_write::xlsx_write_fixtures::zip_entries;
    use OfficeFeature as F;

    fn package(parts: &[(&str, &str)]) -> Vec<u8> {
        zip_entries(&parts.iter().map(|(n, x)| (*n, x.as_bytes(), true)).collect::<Vec<_>>())
    }

    fn losses(before: &[(&str, &str)], after: &[(&str, &str)]) -> Vec<(F, usize, usize)> {
        office_rewrite_losses(&package(before), &package(after)).unwrap().into_iter().map(|l| (l.feature, l.before, l.after)).collect()
    }

    #[test]
    fn unchanged_or_grown_documents_lose_nothing() {
        let doc = [("xl/drawings/drawing1.xml", "<w><grpSp/><blip embed='rId1'/></w>"), ("xl/charts/chart1.xml", "<chartSpace/>")];
        assert!(losses(&doc, &doc).is_empty());
        let more = [("xl/drawings/drawing1.xml", "<w><grpSp/><grpSp/><blip embed='a'/><blip embed='b'/></w>"), ("xl/charts/chart1.xml", "<chartSpace/>"), ("xl/charts/chart2.xml", "<chartSpace/>")];
        assert!(losses(&doc, &more).is_empty());
        // 부품 이름만 바뀐 것은 잃은 것이 아니다
        let renamed = [("xl/drawings/kept2.xml", "<w><grpSp/><blip embed='rId1'/></w>"), ("xl/charts/kept3.xml", "<chartSpace/>")];
        assert!(losses(&doc, &renamed).is_empty());
        assert_eq!(losses(&doc, &renamed[..1]), vec![(F::Charts, 1, 0)]);
    }

    #[test]
    fn dropped_parts_and_elements_are_counted() {
        let before = [
            ("xl/slicerCaches/slicerCache1.xml", "<slicerCacheDefinition/>"),
            ("xl/drawings/drawing1.xml", "<w><grpSp><sp/></grpSp><graphicFrame><relIds/></graphicFrame><pic><blip r:embed='rId1'/><srcRect l='1000'/><xfrm rot='900000'/></pic><xfrm rot='0'/><srcRect/></w>"),
            ("xl/worksheets/sheet1.xml", "<s><scenarios><scenario name='a'/></scenarios></s>"),
            ("xl/styles.xml", "<s><fill><gradientFill/></fill><fill><patternFill patternType='gray125'/></fill><fill><patternFill patternType='darkGray'/></fill></s>"),
        ];
        let after = [("xl/drawings/drawing1.xml", "<w><pic><blip r:embed='rId1'/><xfrm/></pic></w>"), ("xl/styles.xml", "<s><fill><patternFill patternType='none'/></fill></s>")];
        assert_eq!(
            losses(&before, &after),
            vec![(F::GradientFills, 1, 0), (F::PatternFills, 1, 0), (F::GroupedShapes, 1, 0), (F::RotatedObjects, 1, 0), (F::CroppedPictures, 1, 0), (F::SmartArt, 1, 0), (F::Slicers, 1, 0), (F::Scenarios, 1, 0)]
        );
    }

    /// 서식 조각이 하나뿐인 셀은 셀 서식으로 옮겨도 잃는 것이 없다.
    #[test]
    fn only_cells_with_mixed_formatting_count_as_rich_text() {
        let before = [("xl/sharedStrings.xml", "<sst><si><r><t>a</t></r><r><t>b</t></r></si><si><r><t>c</t></r></si><si><t>d</t></si></sst>")];
        let after = [("xl/sharedStrings.xml", "<sst><si><t>ab</t></si><si><t>c</t></si><si><t>d</t></si></sst>")];
        assert_eq!(losses(&before, &after), vec![(F::RichTextCells, 1, 0)]);
        // 문서 · 발표의 <a:r> 은 보통 글이다
        assert!(losses(&[("ppt/slides/slide1.xml", "<p><r/><r/></p>")], &[("ppt/slides/slide1.xml", "<p><r/></p>")]).is_empty());
    }

    #[test]
    fn compatibility_fallbacks_do_not_count() {
        let before = [("word/document.xml", "<d><AlternateContent><Choice><wgp/></Choice><Fallback><pict><grpSp/></pict></Fallback></AlternateContent></d>")];
        assert!(losses(&before, &[("word/document.xml", "<d><wgp/></d>")]).is_empty());
        assert_eq!(losses(&before, &[("word/document.xml", "<d/>")]), vec![(F::GroupedShapes, 1, 0)]);
    }

    #[test]
    fn word_and_slide_features() {
        let before = [
            ("word/document.xml", "<d><ins/><del/><sdt/><fldChar w:fldCharType='begin'/><instrText/><instrText/><fldChar w:fldCharType='end'/><bookmarkStart w:name='_GoBack'/><bookmarkStart w:name='절1'/><footnoteReference/><oMath/></d>"),
            ("ppt/slides/slide1.xml", "<s><transition/><timing/><videoFile/></s>"),
            ("ppt/notesSlides/notesSlide1.xml", "<notes/>"),
        ];
        assert_eq!(
            losses(&before, &[("word/document.xml", "<d/>")]),
            vec![(F::Equations, 1, 0), (F::TrackedChanges, 2, 0), (F::Notes, 2, 0), (F::Bookmarks, 1, 0), (F::Fields, 1, 0), (F::ContentControls, 1, 0), (F::Animations, 1, 0), (F::Transitions, 1, 0), (F::Media, 1, 0)]
        );
    }

    /// 개수가 같아도 종류가 바뀌면 잃은 것이다.
    #[test]
    fn changed_kinds_count_as_lost() {
        let before = [("word/document.xml", "<d><prstGeom prst='flowChartDecision'/><prstGeom prst='chevron'/><prstGeom prst='rect'/></d>")];
        let after = [("word/document.xml", "<d><prstGeom prst='rect'/><prstGeom prst='chevron'/><prstGeom prst='rect'/></d>")];
        assert_eq!(losses(&before, &after), vec![(F::ShapeKinds, 2, 1)]);
        let slide = |x: &'static str| [("ppt/slides/slide1.xml", x)];
        assert_eq!(
            losses(&slide("<s><timing/><animEffect filter='wipe(up)'/><animRot/></s>"), &slide("<s><timing/><animEffect filter='fade'/><animEffect filter='fade'/></s>")),
            vec![(F::AnimationEffects, 2, 0)]
        );
    }

    #[test]
    fn rewritten_charts_and_sparklines_are_noticed() {
        let chart = |x: &'static str| [("xl/charts/chart1.xml", x)];
        assert_eq!(
            losses(&chart("<chartSpace><ser><spPr/></ser><ser><spPr/></ser></chartSpace>"), &chart("<chartSpace><ser/></chartSpace>")),
            vec![(F::ChartDetails, 4, 1)]
        );
        // 제목만 고쳐도 차트의 데이터 통합 문서가 빠지는 도구가 있었다(2026-12-23)
        let slide_chart = |x: &'static str| [("ppt/charts/chart1.xml", x)];
        assert_eq!(losses(&slide_chart("<chartSpace><ser/><externalData r:id='rId1'/></chartSpace>"), &slide_chart("<chartSpace><ser/></chartSpace>")), vec![(F::ChartDetails, 2, 1)]);
        let sheet = |x: &'static str| [("xl/worksheets/sheet1.xml", x)];
        assert_eq!(
            losses(&sheet("<w><sparklineGroup high='1' low='1'><sparkline/></sparklineGroup></w>"), &sheet("<w><sparklineGroup high='0'><sparkline/></sparklineGroup></w>")),
            vec![(F::SparklineSettings, 1, 0)]
        );
    }

    /// 옮겨 두거나 합쳐 적은 것은 잃은 것이 아니다.
    #[test]
    fn moved_or_merged_content_is_not_a_loss() {
        let before = [
            ("word/document.xml", "<d><fitText w:id='1'/><fitText w:id='1'/><fitText w:id='2'/><OLEObject/></d>"),
            ("word/embeddings/book1.xlsx", "PK"),
            ("ppt/ink/ink1.xml", "<ink/>"),
        ];
        let after = [("word/document.xml", "<d><fitText w:id='1'/><fitText w:id='2'/><OLEObject/></d>"), ("word/media/media1.xlsx", "PK"), ("ppt/media/media1.xml", "<ink/>")];
        assert!(losses(&before, &after).is_empty());
        assert_eq!(losses(&before, &[("word/document.xml", "<d><fitText w:id='1'/></d>")]), vec![(F::EmbeddedObjects, 1, 0), (F::TextFitting, 2, 1)]);
    }

    #[test]
    fn malformed_parts_are_named() {
        let good = package(&[("[Content_Types].xml", "<Types xmlns='x'/>"), ("a/b.xml", "<?xml version='1.0'?><p:a xmlns:p='u'><p:b p:c='1'/></p:a>"), ("m.bin", "<")]);
        assert_eq!(office_malformed_part(&good), None);
        for bad in ["<a><b></a>", "<a>", "", "<p:a/>", "<a q:x='1'/>", "<a/><b/>", "<a x='1' x='2'/>"] {
            assert_eq!(office_malformed_part(&package(&[("ok.xml", "<a/>"), ("a/bad.xml", bad)])).as_deref(), Some("a/bad.xml"), "{bad:?}");
        }
        assert!(office_malformed_part(b"not a zip").is_some());
    }

    #[test]
    fn unreadable_input_is_unknown_not_lossless() {
        let ok = package(&[("a.xml", "<a/>")]);
        assert!(office_rewrite_losses(b"not a zip", &ok).is_none());
        assert!(office_rewrite_losses(&ok, b"").is_none());
        assert!(!is_ooxml_zip(b"a,b\n1,2\n"));
    }

    /// 실물 한 쌍을 눈으로 볼 때: GPV_LOSS_BEFORE · GPV_LOSS_AFTER 에 파일 경로.
    #[test]
    #[ignore = "GPV_LOSS_BEFORE · GPV_LOSS_AFTER 필요"]
    fn real_pair_losses() {
        let read = |k: &str| std::fs::read(std::env::var(k).unwrap()).unwrap();
        let t = std::time::Instant::now();
        let found = office_rewrite_losses(&read("GPV_LOSS_BEFORE"), &read("GPV_LOSS_AFTER"));
        println!("{:?} {found:#?}", t.elapsed());
        println!("malformed: {:?} / {:?}", office_malformed_part(&read("GPV_LOSS_BEFORE")), office_malformed_part(&read("GPV_LOSS_AFTER")));
    }
}
