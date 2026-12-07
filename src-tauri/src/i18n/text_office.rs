//! Office 문서 보기(commands/office.rs) 문구 — 문구 하나 = 함수 하나, 모든 `Lang`을 `match`로 적는다(DOCS/i18n-design.md §4.4).

use std::fmt::Display;

use super::{lang, Lang};

pub fn office_symlink_rejected() -> &'static str {
    match lang() {
        Lang::Ko => "심볼릭 링크로 된 문서는 열 수 없습니다",
        Lang::En => "Cannot open a document that is a symbolic link",
    }
}

pub fn office_file_too_large_100mb() -> &'static str {
    match lang() {
        Lang::Ko => "문서가 너무 큽니다(최대 100MB)",
        Lang::En => "Document is too large (max 100 MB)",
    }
}

pub fn xlsx_not_zip(path: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("xlsx 형식이 아닙니다(암호가 걸린 통합 문서일 수 있습니다): {path}"),
        Lang::En => format!("Not an xlsx file (the workbook may be password-protected): {path}"),
    }
}

pub fn xlsx_broken(path: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("통합 문서를 읽지 못했습니다: {path}"),
        Lang::En => format!("Failed to read workbook: {path}"),
    }
}

pub fn docx_not_zip(path: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("docx 형식이 아닙니다(암호가 걸린 문서이거나 옛 .doc 형식일 수 있습니다): {path}"),
        Lang::En => format!("Not a docx file (the document may be password-protected or an old .doc file): {path}"),
    }
}

pub fn docx_broken(path: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("문서를 읽지 못했습니다: {path}"),
        Lang::En => format!("Failed to read document: {path}"),
    }
}

pub fn office_file_too_large_500mb() -> &'static str {
    match lang() {
        Lang::Ko => "문서가 너무 큽니다(최대 500MB)",
        Lang::En => "Document is too large (max 500 MB)",
    }
}

pub fn pptx_not_zip(path: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("pptx 형식이 아닙니다(암호가 걸린 프레젠테이션이거나 옛 .ppt 형식일 수 있습니다): {path}"),
        Lang::En => format!("Not a pptx file (the presentation may be password-protected or an old .ppt file): {path}"),
    }
}

pub fn pptx_broken(path: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("프레젠테이션을 읽지 못했습니다: {path}"),
        Lang::En => format!("Failed to read presentation: {path}"),
    }
}

pub fn office_media_part_rejected(part: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("문서의 그림 경로가 아닙니다: {part}"),
        Lang::En => format!("Not a picture path inside the document: {part}"),
    }
}

pub fn office_ole_or_encrypted(path: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("암호로 보호된 파일이거나 구형 형식(.xls · .doc · .ppt)이라 열 수 없습니다: {path}"),
        Lang::En => format!("This file is password-protected or in an old binary format (.xls · .doc · .ppt): {path}"),
    }
}

pub fn office_rev_rejected(rev: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("커밋 해시가 아닙니다: {rev}"),
        Lang::En => format!("Not a commit hash: {rev}"),
    }
}

pub fn office_not_in_commit(path: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("이 커밋에는 파일이 없습니다: {path}"),
        Lang::En => format!("The file does not exist in this commit: {path}"),
    }
}

pub fn office_commit_read_failed(path: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("커밋의 파일을 읽지 못했습니다: {path}"),
        Lang::En => format!("Failed to read the file from the commit: {path}"),
    }
}

pub fn office_read_task_failed(e: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("문서 읽기 작업이 중단됐습니다: {e}"),
        Lang::En => format!("The document read task was interrupted: {e}"),
    }
}

pub fn office_media_too_large_64mb(part: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("64MB 가 넘는 그림은 표시하지 않습니다: {part}"),
        Lang::En => format!("Pictures larger than 64MB are not shown: {part}"),
    }
}

/// 차트 계열에 이름이 없을 때(엑셀의 "계열1").
pub fn office_chart_series_name(n: usize) -> String {
    match lang() {
        Lang::Ko => format!("계열 {n}"),
        Lang::En => format!("Series {n}"),
    }
}

// ───────────────────────── 수정 · 저장(xlsx_save_cells · office_save_text) — office_save_* 는 세 형식 공용 ─────────────────────────

pub fn xlsx_save_extension_rejected(path: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("xlsx · xlsm 통합 문서만 저장할 수 있습니다: {path}"),
        Lang::En => format!("Only xlsx · xlsm workbooks can be saved: {path}"),
    }
}

pub fn xlsx_save_excel_lock(path: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("Excel 에서 열려 있습니다 — 닫고 다시 저장하세요: {path}"),
        Lang::En => format!("The workbook is open in Excel — close it and save again: {path}"),
    }
}

pub fn office_save_conflict(path: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("파일이 바깥에서 바뀌었습니다 — 새로 고친 뒤 다시 저장하세요: {path}"),
        Lang::En => format!("The file was changed outside the app — reload and save again: {path}"),
    }
}

pub fn office_save_no_edits() -> &'static str {
    match lang() {
        Lang::Ko => "저장할 편집이 없습니다",
        Lang::En => "There are no edits to save",
    }
}

pub fn office_save_too_many_edits(count: usize, max: usize) -> String {
    match lang() {
        Lang::Ko => format!("한 번에 저장할 수 있는 편집은 {max}개까지입니다({count}개)"),
        Lang::En => format!("At most {max} edits can be saved at once ({count} given)"),
    }
}

pub fn xlsx_save_sheet_missing(index: usize) -> String {
    match lang() {
        Lang::Ko => format!("시트를 찾지 못했습니다(번호 {index})"),
        Lang::En => format!("Sheet not found (index {index})"),
    }
}

pub fn xlsx_save_cell_out_of_range(cell: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("고칠 수 없는 위치의 칸입니다: {cell}"),
        Lang::En => format!("This cell is outside the editable range: {cell}"),
    }
}

pub fn xlsx_save_control_char(sheet: impl Display, cell: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("저장할 수 없는 제어 문자가 들어 있습니다: {sheet}!{cell}"),
        Lang::En => format!("The text contains a control character that cannot be saved: {sheet}!{cell}"),
    }
}

pub fn xlsx_save_text_too_long(sheet: impl Display, cell: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("칸 하나에 32,767자까지 쓸 수 있습니다: {sheet}!{cell}"),
        Lang::En => format!("A cell can hold at most 32,767 characters: {sheet}!{cell}"),
    }
}

pub fn xlsx_save_sheet_protected(sheet: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("보호된 시트라 고칠 수 없습니다: {sheet}"),
        Lang::En => format!("This sheet is protected and cannot be edited: {sheet}"),
    }
}

pub fn xlsx_save_sheet_cut(sheet: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("시트가 너무 커서(256MB 초과) 고칠 수 없습니다: {sheet}"),
        Lang::En => format!("This sheet is too large to edit (over 256 MB): {sheet}"),
    }
}

pub fn xlsx_save_shared_formula_owner(sheet: impl Display, cell: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("공유 수식이 시작되는 칸은 고칠 수 없습니다(Excel 에서 고치세요): {sheet}!{cell}"),
        Lang::En => format!("The cell that owns a shared formula cannot be edited here (edit it in Excel): {sheet}!{cell}"),
    }
}

pub fn xlsx_save_array_formula(sheet: impl Display, cell: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("배열 수식 범위의 칸은 고칠 수 없습니다(Excel 에서 고치세요): {sheet}!{cell}"),
        Lang::En => format!("Cells of an array formula cannot be edited here (edit them in Excel): {sheet}!{cell}"),
    }
}

pub fn xlsx_save_data_table(sheet: impl Display, cell: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("데이터 표의 칸은 고칠 수 없습니다(Excel 에서 고치세요): {sheet}!{cell}"),
        Lang::En => format!("Data table cells cannot be edited here (edit them in Excel): {sheet}!{cell}"),
    }
}

pub fn xlsx_save_merged_cell(sheet: impl Display, cell: impl Display, top_left: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("병합된 칸은 왼쪽 위 칸({top_left})만 고칠 수 있습니다: {sheet}!{cell}"),
        Lang::En => format!("Only the top-left cell ({top_left}) of a merged range can be edited: {sheet}!{cell}"),
    }
}

pub fn xlsx_save_layout_unsupported(sheet: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("칸 위치를 확실히 알 수 없는 시트라 고치지 않습니다: {sheet}"),
        Lang::En => format!("Cell positions in this sheet cannot be determined reliably, so it is not edited: {sheet}"),
    }
}

pub fn xlsx_save_workbook_unsupported(path: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("이 통합 문서의 구조는 저장할 수 없습니다: {path}"),
        Lang::En => format!("This workbook's structure cannot be saved: {path}"),
    }
}

pub fn xlsx_save_build_failed(path: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("저장할 통합 문서를 만들지 못했습니다: {path}"),
        Lang::En => format!("Failed to build the workbook to save: {path}"),
    }
}

pub fn office_save_verify_failed(path: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("저장 전 확인에서 어긋나 저장하지 않았습니다(원본은 그대로입니다): {path}"),
        Lang::En => format!("The pre-save check failed, so nothing was saved (the original is unchanged): {path}"),
    }
}

pub fn office_save_backup_failed(err: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("원본을 백업하지 못해 저장하지 않았습니다: {err}"),
        Lang::En => format!("Could not back up the original, so nothing was saved: {err}"),
    }
}

pub fn office_save_file_in_use(path: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("다른 프로그램이 파일을 잡고 있어 저장하지 못했습니다(원본은 그대로입니다): {path}"),
        Lang::En => format!("Another program is holding the file, so it was not saved (the original is unchanged): {path}"),
    }
}

pub fn office_save_write_failed(path: impl Display, err: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("저장하지 못했습니다(원본은 그대로입니다): {path}: {err}"),
        Lang::En => format!("Failed to save (the original is unchanged): {path}: {err}"),
    }
}

pub fn office_save_task_failed(e: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("저장 작업이 중단됐습니다: {e}"),
        Lang::En => format!("The save task was interrupted: {e}"),
    }
}

pub fn office_save_build_failed(path: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("저장할 문서를 만들지 못했습니다: {path}"),
        Lang::En => format!("Failed to build the document to save: {path}"),
    }
}

// ───────────────────────── 글자 수정 · 저장(office_paragraph_text · office_save_text) ─────────────────────────

pub fn office_text_extension_rejected(path: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("docx · docm · pptx · pptm 문서만 글자를 고칠 수 있습니다: {path}"),
        Lang::En => format!("Only docx · docm · pptx · pptm documents can have their text edited: {path}"),
    }
}

pub fn docx_save_word_lock(path: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("Word 에서 열려 있습니다 — 닫고 다시 저장하세요: {path}"),
        Lang::En => format!("The document is open in Word — close it and save again: {path}"),
    }
}

pub fn pptx_save_powerpoint_lock(path: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("PowerPoint 에서 열려 있습니다 — 닫고 다시 저장하세요: {path}"),
        Lang::En => format!("The presentation is open in PowerPoint — close it and save again: {path}"),
    }
}

/// 문단이 없거나 편집을 시작한 글자와 지금 글자가 다를 때 — 화면은 "되돌린 뒤 다시 고치기"로 안내한다.
pub fn office_text_stale(path: impl Display, part: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("문서가 바뀌어 편집을 적용할 수 없습니다 — 편집을 되돌린 뒤 다시 고치세요: {path} ({part})"),
        Lang::En => format!("The document has changed, so the edit cannot be applied — revert your edits and make them again: {path} ({part})"),
    }
}

pub fn office_text_part_rejected(path: impl Display, part: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("고칠 수 없는 문서 부분입니다: {path} ({part})"),
        Lang::En => format!("This part of the document cannot be edited: {path} ({part})"),
    }
}

pub fn office_text_part_too_large(path: impl Display, part: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("문서 부분이 너무 커서(256MB 초과) 고칠 수 없습니다: {path} ({part})"),
        Lang::En => format!("This part of the document is too large to edit (over 256 MB): {path} ({part})"),
    }
}

pub fn office_text_control_char(path: impl Display, part: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("저장할 수 없는 제어 문자가 들어 있습니다: {path} ({part})"),
        Lang::En => format!("The text contains a control character that cannot be saved: {path} ({part})"),
    }
}

pub fn office_text_too_long(path: impl Display, part: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("문단 하나에 100,000자까지 쓸 수 있습니다: {path} ({part})"),
        Lang::En => format!("A paragraph can hold at most 100,000 characters: {path} ({part})"),
    }
}

pub fn office_text_unsupported(path: impl Display, part: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("구조가 특수한 문단이라 여기서는 고칠 수 없습니다(Word · PowerPoint 에서 고치세요): {path} ({part})"),
        Lang::En => format!("This paragraph has an unusual structure and cannot be edited here (edit it in Word · PowerPoint): {path} ({part})"),
    }
}

/// 링크 · 입력 칸 필드(HYPERLINK · FORMTEXT)의 결과 글자를 통째로 지우면 빈 필드만 남는다(설계 「고치기」 7).
pub fn office_text_field_result_emptied(path: impl Display, part: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("링크 · 입력 칸 같은 필드의 글자를 통째로 지울 수 없습니다 — 한 글자 이상 남기세요: {path} ({part})"),
        Lang::En => format!("The text of a field such as a link or form input cannot be removed entirely — keep at least one character: {path} ({part})"),
    }
}

/// 계산되는 Word 필드(DATE · PAGE …)의 결과는 Word 가 열거나 갱신할 때 다시 만든다 — 고치면 글자가 두 번 나오거나 사라진다.
pub fn office_text_field_locked(path: impl Display, part: impl Display, head: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("날짜 · 쪽 번호처럼 필드가 만든 글자는 고칠 수 없습니다 — 그 글자는 그대로 두고 앞뒤만 고치세요: {path} ({part}) \"{head}…\""),
        Lang::En => format!("Text generated by a field such as a date or page number cannot be edited — leave it as is and edit only around it: {path} ({part}) \"{head}…\""),
    }
}
