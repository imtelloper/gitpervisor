//! Office 문서(ECMA-376: zip 안의 XML)를 외부 라이브러리 없이 읽어 화면용 모델로 만든다 — DOCS/office-viewer-design.md.
//! 바이트·문자열만 받는 순수 함수들이다. 파일 IO 와 경로 검사는 commands/office.rs 몫.

pub mod docx;
pub mod docx_math;
pub mod docx_numbering;
pub mod docx_styles;
pub mod ooxml_chart;
pub mod ooxml_color;
pub mod ooxml_package;
pub mod ooxml_text_edit;
pub mod ooxml_zip_rewrite;
pub mod pptx;
pub mod pptx_geom;
pub mod pptx_table;
pub mod pptx_text;
pub mod pptx_theme;
pub mod rewrite_loss;
pub mod xlsx;
pub mod xlsx_condfmt;
pub mod xlsx_drawing;
pub mod xlsx_edit_input;
pub mod xlsx_numfmt;
pub mod xlsx_write;
