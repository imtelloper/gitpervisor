//! 오피스 도구 창(Sheetvisor · Wordvisor · Deckvisor) 문구 — 창 열기 · 저장 대화상자 · 닫기 확인, 그리고 그 창의 페이지
//! (`office-page/host.js`)가 보여 줄 문구. 문구 하나 = 함수 하나(DOCS/i18n-design.md §4.4).

use super::{lang, Lang};
use crate::office::rewrite_loss::{OfficeFeature, OfficeFeatureLoss};
use serde::Serialize;
use std::fmt::Display;

/// 페이지가 시작할 때 한 번에 받는 문구(페이지에는 카탈로그가 없다).
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OfficeAppPageText {
    loading: String,
    retry: &'static str,
    save_as: &'static str,
    close: &'static str,
    save_cancelled: &'static str,
    save_failed: &'static str,
    open_failed: &'static str,
    start_failed: String,
}

pub fn office_app_page_text(tool: &str) -> OfficeAppPageText {
    match lang() {
        Lang::Ko => OfficeAppPageText {
            loading: format!("{tool} 여는 중…"),
            retry: "다시 시도",
            save_as: "다른 이름으로 저장",
            close: "닫기",
            save_cancelled: "저장하지 않았습니다. 바뀐 내용은 이 창에만 있습니다.",
            save_failed: "저장하지 못했습니다:",
            open_failed: "문서를 열지 못했습니다:",
            start_failed: format!("{tool} 를 시작하지 못했습니다."),
        },
        Lang::En => OfficeAppPageText {
            loading: format!("Opening {tool}…"),
            retry: "Try again",
            save_as: "Save as",
            close: "Close",
            save_cancelled: "Not saved. Your changes are only in this window.",
            save_failed: "Couldn't save:",
            open_failed: "Couldn't open the document:",
            start_failed: format!("{tool} couldn't start."),
        },
    }
}

pub fn office_app_window_only() -> &'static str {
    match lang() {
        Lang::Ko => "오피스 도구 창에서만 할 수 있는 일입니다",
        Lang::En => "Only an office tool window can do this",
    }
}

pub fn office_app_missing(tool: &str) -> String {
    match lang() {
        Lang::Ko => format!("설치 폴더에 {tool} 구성 요소가 없습니다 — 앱을 다시 설치하세요"),
        Lang::En => format!("The {tool} component is missing from the install folder — reinstall the app"),
    }
}

pub fn office_app_window_failed(tool: &str, err: &dyn Display) -> String {
    match lang() {
        Lang::Ko => format!("{tool} 창을 열지 못했습니다: {err}"),
        Lang::En => format!("Failed to open the {tool} window: {err}"),
    }
}

pub fn office_app_not_a_document(tool: &str, path: &dyn Display) -> String {
    match lang() {
        Lang::Ko => format!("{tool} 로 열 수 있는 형식이 아닙니다: {path}"),
        Lang::En => format!("{tool} can't open this kind of file: {path}"),
    }
}

pub fn office_app_extension_rejected(name: &str) -> String {
    match lang() {
        Lang::Ko => format!("이 형식으로는 저장할 수 없습니다: {name}"),
        Lang::En => format!("Can't save in this format: {name}"),
    }
}

pub fn office_app_extension_mismatch(expected: &str) -> String {
    match lang() {
        Lang::Ko => format!("파일 확장자는 .{expected} 여야 합니다. 다른 형식은 도구의 [다른 이름으로 저장]에서 고르세요."),
        Lang::En => format!("The file extension must be .{expected}. Choose another format in the tool's Save As."),
    }
}

pub fn office_app_already_exists(path: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("같은 이름의 파일이 이미 있습니다: {path}"),
        Lang::En => format!("A file with this name already exists: {path}"),
    }
}

pub fn office_app_open_elsewhere(path: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("다른 창에서 열려 있는 문서입니다: {path}"),
        Lang::En => format!("This document is open in another window: {path}"),
    }
}

pub fn office_app_changed_outside(path: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("파일이 바깥에서 바뀌어 덮어쓰지 않았습니다. 지금 내용은 다른 이름으로 저장하세요: {path}"),
        Lang::En => format!("The file changed outside this window, so it wasn't overwritten. Save your version under another name: {path}"),
    }
}

pub fn office_app_loss_title() -> &'static str {
    match lang() {
        Lang::Ko => "덮어쓰면 원본에서 사라지는 것이 있습니다",
        Lang::En => "Overwriting would lose part of the original",
    }
}

pub fn office_app_loss_message(name: &str, losses: &[OfficeFeatureLoss]) -> String {
    let list = losses.iter().map(|l| format!("  · {} {} → {}", office_feature_name(l.feature), l.before, l.after)).collect::<Vec<_>>().join("\n");
    match lang() {
        Lang::Ko => format!("{name} 의 원본에 있던 것 중 새로 저장할 내용에 없는 것:\n\n{list}\n\n이 도구가 다루지 못하는 기능일 수 있습니다. 직접 지운 것이면 그대로 덮어써도 됩니다."),
        Lang::En => format!("In the original {name}, but not in the version about to be saved:\n\n{list}\n\nThis tool may not support these features. If you removed them yourself, it is fine to overwrite."),
    }
}

pub fn office_app_loss_save_as() -> &'static str {
    match lang() {
        Lang::Ko => "다른 이름으로 저장",
        Lang::En => "Save under another name",
    }
}

pub fn office_app_loss_overwrite() -> &'static str {
    match lang() {
        Lang::Ko => "원본에 덮어쓰기",
        Lang::En => "Overwrite the original",
    }
}

fn office_feature_name(feature: OfficeFeature) -> &'static str {
    use OfficeFeature as F;
    let (ko, en) = match feature {
        F::RichTextCells => ("셀 안의 부분 서식", "Cells with mixed formatting"),
        F::GradientFills => ("그라데이션 채우기", "Gradient fills"),
        F::PatternFills => ("무늬 채우기", "Pattern fills"),
        F::ShapeKinds => ("도형의 모양", "Shape kinds"),
        F::GroupedShapes => ("그룹으로 묶은 도형", "Grouped shapes"),
        F::Connectors => ("연결선", "Connectors"),
        F::TextBoxes => ("글 상자", "Text boxes"),
        F::RotatedObjects => ("회전한 개체", "Rotated objects"),
        F::CroppedPictures => ("자른 그림", "Cropped pictures"),
        F::Pictures => ("그림", "Pictures"),
        F::VectorPictures => ("벡터(SVG) 그림 원본", "Vector (SVG) originals"),
        F::PictureEffects => ("그림 · 도형 효과", "Picture and shape effects"),
        F::Models3d => ("3D 모델", "3D models"),
        F::SmartArt => ("다이어그램", "Diagrams"),
        F::Charts => ("차트", "Charts"),
        F::ChartDetails => ("차트의 계열 · 서식", "Chart series and formatting"),
        F::Slicers => ("슬라이서 · 시간 표시 막대", "Slicers and timelines"),
        F::PivotTables => ("피벗 테이블", "Pivot tables"),
        F::Scenarios => ("시나리오", "Scenarios"),
        F::Sparklines => ("스파크라인", "Sparklines"),
        F::SparklineSettings => ("스파크라인 설정", "Sparkline settings"),
        F::FormControls => ("양식 컨트롤", "Form controls"),
        F::EmbeddedObjects => ("포함된 개체", "Embedded objects"),
        F::Macros => ("매크로", "Macros"),
        F::ExternalLinks => ("다른 통합 문서 연결", "Links to other workbooks"),
        F::DataConnections => ("데이터 연결", "Data connections"),
        F::Equations => ("수식(문서)", "Equations"),
        F::TrackedChanges => ("변경 내용 추적", "Tracked changes"),
        F::Comments => ("메모 · 댓글", "Comments"),
        F::Notes => ("각주 · 미주 · 발표자 노트", "Footnotes, endnotes and speaker notes"),
        F::Bookmarks => ("책갈피", "Bookmarks"),
        F::DiagonalBorders => ("대각선 테두리", "Diagonal borders"),
        F::TextFitting => ("균등 분할", "Fit text"),
        F::CellSpacing => ("표 셀 사이 간격", "Table cell spacing"),
        F::Fields => ("필드", "Fields"),
        F::ContentControls => ("콘텐츠 컨트롤", "Content controls"),
        F::Animations => ("애니메이션이 있는 슬라이드", "Slides with animations"),
        F::AnimationEffects => ("애니메이션 효과의 종류", "Kinds of animation effects"),
        F::Transitions => ("화면 전환", "Transitions"),
        F::Media => ("동영상 · 소리", "Video and audio"),
        F::Ink => ("잉크", "Ink"),
    };
    match lang() {
        Lang::Ko => ko,
        Lang::En => en,
    }
}

pub fn office_app_malformed_save(part: &str) -> String {
    match lang() {
        Lang::Ko => format!("도구가 만든 파일의 내용이 깨져 있어 저장하지 않았습니다. 원본은 그대로입니다. ({part})"),
        Lang::En => format!("Not saved: the tool produced a damaged file. The original is unchanged. ({part})"),
    }
}

pub fn office_app_empty_save() -> &'static str {
    match lang() {
        Lang::Ko => "저장할 내용이 비어 있어 원본을 그대로 두었습니다",
        Lang::En => "There was nothing to write, so the original file was left as it is",
    }
}

pub fn office_app_dialog_busy() -> &'static str {
    match lang() {
        Lang::Ko => "이 창의 다른 대화상자를 먼저 닫으세요",
        Lang::En => "Close this window's other dialog first",
    }
}

pub fn office_app_locked(path: &str) -> String {
    match lang() {
        Lang::Ko => format!("다른 프로그램에서 열려 있는 문서라 저장하지 않았습니다 — 그 프로그램에서 닫고 다시 저장하세요: {path}"),
        Lang::En => format!("Not saved: another program has this document open. Close it there and save again: {path}"),
    }
}

pub fn office_app_open_title(tool: &str) -> String {
    match lang() {
        Lang::Ko => format!("{tool} 로 열기"),
        Lang::En => format!("Open in {tool}"),
    }
}

pub fn office_app_open_filter() -> &'static str {
    match lang() {
        Lang::Ko => "문서",
        Lang::En => "Documents",
    }
}

pub fn office_app_save_title(tool: &str) -> String {
    match lang() {
        Lang::Ko => format!("{tool} — 저장"),
        Lang::En => format!("{tool} — Save"),
    }
}

pub fn office_app_close_title() -> &'static str {
    match lang() {
        Lang::Ko => "저장하지 않은 변경",
        Lang::En => "Unsaved changes",
    }
}

pub fn office_app_close_unsaved(name: &str) -> String {
    match lang() {
        Lang::Ko => format!("{name} 에 저장하지 않은 변경이 있습니다. 저장하지 않고 닫을까요?"),
        Lang::En => format!("{name} has unsaved changes. Close without saving?"),
    }
}

pub fn office_app_close_discard() -> &'static str {
    match lang() {
        Lang::Ko => "저장하지 않고 닫기",
        Lang::En => "Close without saving",
    }
}

pub fn office_app_close_cancel() -> &'static str {
    match lang() {
        Lang::Ko => "취소",
        Lang::En => "Cancel",
    }
}

pub fn office_app_fullscreen_failed(err: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("전체 화면으로 바꾸지 못했습니다: {err}"),
        Lang::En => format!("Failed to switch to full screen: {err}"),
    }
}
