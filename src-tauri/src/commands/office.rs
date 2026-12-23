//! Office 문서 보기 커맨드 — 파일을 안전하게 읽어 `crate::office` 의 순수 파서에 넘긴다(DOCS/office-viewer-design.md).

use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{BufReader, Cursor, Read, Seek, SeekFrom, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

use serde::Serialize;
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Manager, State};

use super::diff::stamp_of;
use super::projects::project_path;
use super::tree::resolve_in_repo;
use crate::error::{ErrorCode, IpcError};
use crate::git::runner;
use crate::i18n::{text_files, text_office, text_office_app};
use crate::office::docx::{read_docx, DocxView};
use crate::office::ooxml_package::OoxmlReadError;
use crate::office::ooxml_text_edit::{
    apply_office_text_edits, read_office_paragraph_text, verify_office_text_outcome, OfficeTextEdit, OfficeTextEditError, OfficeTextInputError,
    OoxmlTextDialect, OoxmlTextError, OFFICE_TEXT_EDITS_MAX,
};
use crate::office::pptx::{read_office_media, read_pptx, OfficeMediaError, PptxView};
use crate::office::xlsx::{read_xlsx_sheet, XlsxSheetView};
use crate::office::xlsx_edit_input::XlsxEditInputError;
use crate::office::xlsx_write::{apply_xlsx_cell_edits, verify_xlsx_edit_outcome, XlsxCellEdit, XlsxWriteError, XLSX_EDITS_MAX};
use crate::state::AppState;

pub(crate) const OFFICE_FILE_MAX: u64 = 100 * 1024 * 1024;
const PPTX_FILE_MAX: u64 = 500 * 1024 * 1024;

/// 프로젝트 안 문서 파일을 연다 — 레포 밖 · 심볼릭 링크 · `max` 초과는 거절.
fn open_office_file(
    state: &State<'_, AppState>,
    project_id: &str,
    rel_path: &str,
    max: u64,
    too_large: fn() -> &'static str,
) -> Result<File, IpcError> {
    let repo = project_path(state, project_id)?;
    let target = resolve_in_repo(&repo, rel_path)?;
    let meta = std::fs::symlink_metadata(&target)
        .map_err(|_| IpcError::new(ErrorCode::NotFound, text_files::file_not_found()))?;
    // 최종 경로가 심볼릭/정션이면 레포 밖을 가리킬 수 있다(run_executable 과 같은 가드).
    if meta.file_type().is_symlink() {
        return Err(IpcError::new(ErrorCode::Io, text_office::office_symlink_rejected()));
    }
    if !meta.is_file() {
        return Err(IpcError::new(ErrorCode::Io, text_files::not_a_file()));
    }
    if meta.len() > max {
        return Err(IpcError::new(ErrorCode::Io, too_large()));
    }
    File::open(&target).map_err(|e| IpcError::new(ErrorCode::Io, text_files::file_read_failed(e)))
}

/// 커밋 쪽 파일은 메모리로 읽는다.
const OFFICE_COMMIT_FILE_MAX: u64 = 100 * 1024 * 1024;

/// 보안 경계: `rev` 는 git 인자로 들어간다 — 16진수 7~64자만(`-` 로 시작하는 옵션 · `HEAD~1` 같은 식을 막는다).
pub(crate) fn office_rev_ok(rev: &str) -> bool {
    (7..=64).contains(&rev.len()) && rev.bytes().all(|b| b.is_ascii_hexdigit())
}

/// `<rev>[^]:<rel_path>` 의 바이트 — 그 버전에 파일이 없으면(부모가 없는 첫 커밋 포함) NotFound.
/// `git show` 대신 `cat-file` 을 쓴다 — show 는 textconv 같은 변환이 끼어들 수 있고, 크기를 먼저 물어 100MB 를 넘으면 읽지 않는다.
async fn office_commit_bytes(repo: &Path, rev: &str, parent: bool, rel_path: &str) -> Result<Vec<u8>, IpcError> {
    if !office_rev_ok(rev) {
        return Err(IpcError::new(ErrorCode::Io, text_office::office_rev_rejected(rev)));
    }
    // `./` = 프로젝트 폴더 기준(프로젝트가 저장소의 하위 폴더여도 맞는 경로가 된다).
    let spec = format!("{rev}{}:./{}", if parent { "^" } else { "" }, rel_path.replace('\\', "/"));
    let size = runner::run_git(Some(repo), &["cat-file", "-s", &spec], runner::READ_TIMEOUT_SECS).await?;
    if size.code != 0 {
        return Err(IpcError { code: ErrorCode::NotFound, message: text_office::office_not_in_commit(rel_path), stderr: Some(size.stderr) });
    }
    let len: u64 = size.stdout_str().trim().parse().map_err(|_| IpcError {
        code: ErrorCode::GitError,
        message: text_office::office_commit_read_failed(rel_path),
        stderr: Some(format!("cat-file -s {spec}: {}", size.stdout_str().trim())),
    })?;
    if len > OFFICE_COMMIT_FILE_MAX {
        return Err(IpcError::new(ErrorCode::Io, text_office::office_file_too_large_100mb()));
    }
    let out = runner::run_git(Some(repo), &["cat-file", "blob", &spec], runner::READ_TIMEOUT_SECS).await?;
    if out.code != 0 {
        return Err(IpcError { code: ErrorCode::GitError, message: text_office::office_commit_read_failed(rel_path), stderr: Some(out.stderr) });
    }
    Ok(out.stdout)
}

/// 작업 폴더의 파일(열린 채) 또는 커밋에서 읽은 바이트.
enum OfficeSource {
    Disk(File),
    Commit(Vec<u8>),
}

enum OfficeReader {
    Disk(BufReader<File>),
    Commit(Cursor<Vec<u8>>),
}

impl Read for OfficeReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self {
            OfficeReader::Disk(r) => r.read(buf),
            OfficeReader::Commit(r) => r.read(buf),
        }
    }
}

impl Seek for OfficeReader {
    fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
        match self {
            OfficeReader::Disk(r) => r.seek(pos),
            OfficeReader::Commit(r) => r.seek(pos),
        }
    }
}

impl OfficeSource {
    /// pptx 와 그림은 통째로 올리지 않고 zip 을 연다(설계).
    fn into_reader(self) -> OfficeReader {
        match self {
            OfficeSource::Disk(f) => OfficeReader::Disk(BufReader::new(f)),
            OfficeSource::Commit(b) => OfficeReader::Commit(Cursor::new(b)),
        }
    }

    /// xlsx · docx 는 통째로 읽는다(최대 100MB).
    fn into_bytes(self) -> Result<Vec<u8>, IpcError> {
        let file = match self {
            OfficeSource::Commit(b) => return Ok(b),
            OfficeSource::Disk(f) => f,
        };
        let mut bytes = Vec::new();
        file.take(OFFICE_FILE_MAX + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| IpcError::new(ErrorCode::Io, text_files::file_read_failed(e)))?;
        if bytes.len() as u64 > OFFICE_FILE_MAX {
            return Err(IpcError::new(ErrorCode::Io, text_office::office_file_too_large_100mb())); // 메타 이후 커진 경우
        }
        Ok(bytes)
    }
}

async fn office_source(
    state: &State<'_, AppState>,
    project_id: &str,
    rel_path: &str,
    rev: Option<String>,
    rev_parent: Option<bool>,
    disk_max: u64,
    too_large: fn() -> &'static str,
) -> Result<OfficeSource, IpcError> {
    match rev {
        Some(rev) => {
            let repo = project_path(state, project_id)?;
            Ok(OfficeSource::Commit(office_commit_bytes(&repo, &rev, rev_parent.unwrap_or(false), rel_path).await?))
        }
        None => open_office_file(state, project_id, rel_path, disk_max, too_large).map(OfficeSource::Disk),
    }
}

/// zip 풀기 · XML 파싱은 수백 ms 가 걸릴 수 있어 비동기 스레드를 막지 않게 따로 돌린다.
async fn office_blocking<T: Send + 'static>(job: impl FnOnce() -> Result<T, IpcError> + Send + 'static) -> Result<T, IpcError> {
    tauri::async_runtime::spawn_blocking(job)
        .await
        .map_err(|e| IpcError::new(ErrorCode::Io, text_office::office_read_task_failed(e)))?
}

/// 사용자 문구에는 경로를, stderr 에는 어느 부분이 왜 깨졌는지를 담는다.
fn office_read_error(
    rel_path: &str,
    e: OoxmlReadError,
    not_zip: fn(&str) -> String,
    broken: fn(&str) -> String,
) -> IpcError {
    let (message, detail) = match e {
        OoxmlReadError::NotZip(detail) => (not_zip(rel_path), detail),
        OoxmlReadError::Broken(detail) => (broken(rel_path), detail),
        OoxmlReadError::OleCompound => (text_office::office_ole_or_encrypted(rel_path), "OLE compound document".to_string()),
    };
    log::warn!("[office] 문서 읽기 실패 {rel_path}: {detail}");
    IpcError { code: ErrorCode::Io, message, stderr: Some(detail) }
}

/// 시트를 바꿀 때마다 다시 불린다(매번 zip 을 새로 연다 — 느려지면 그때 캐시한다, 설계 문서).
#[tauri::command]
pub async fn xlsx_read_sheet(
    state: State<'_, AppState>,
    project_id: String,
    rel_path: String,
    sheet_index: usize,
    row_start: Option<u32>,
    rev: Option<String>,
    rev_parent: Option<bool>,
) -> Result<XlsxSheetView, IpcError> {
    let source = office_source(&state, &project_id, &rel_path, rev, rev_parent, OFFICE_FILE_MAX, text_office::office_file_too_large_100mb).await?;
    office_blocking(move || xlsx_read_source(source, &rel_path, sheet_index, row_start.unwrap_or(0))).await
}

/// 작업 트리 파일의 첫 조각에만 `fileStamp` 를 붙인다 — 저장의 expected_stamp 가 된다(커밋 보기는 고칠 수 없다).
/// stamp 는 읽기 **전** 메타에서 잡는다: 사이에 파일이 바뀌면 stamp 가 내용보다 낡아 저장이 충돌로 멈춘다(반대로 새 stamp 가 옛 내용에 붙지 않는다).
fn xlsx_read_source(source: OfficeSource, rel_path: &str, sheet_index: usize, row_start: u32) -> Result<XlsxSheetView, IpcError> {
    let stamp = if row_start == 0 { office_source_stamp(&source) } else { None };
    let bytes = source.into_bytes()?;
    let mut view = read_xlsx_sheet(&bytes, sheet_index, row_start)
        .map_err(|e| office_read_error(rel_path, e, |p| text_office::xlsx_not_zip(p), |p| text_office::xlsx_broken(p)))?;
    view.file_stamp = stamp;
    Ok(view)
}

#[tauri::command]
pub async fn docx_read(
    state: State<'_, AppState>,
    project_id: String,
    rel_path: String,
    rev: Option<String>,
    rev_parent: Option<bool>,
) -> Result<DocxView, IpcError> {
    let source = office_source(&state, &project_id, &rel_path, rev, rev_parent, OFFICE_FILE_MAX, text_office::office_file_too_large_100mb).await?;
    office_blocking(move || docx_read_source(source, &rel_path)).await
}

/// 작업 트리 파일이면 stamp — 저장의 expected_stamp 가 된다(xlsx_read_source 와 같은 방식, 커밋 보기는 None).
/// 읽기 **전** 메타에서 잡는다: 사이에 파일이 바뀌면 stamp 가 내용보다 낡아 저장이 충돌로 멈춘다(반대로 새 stamp 가 옛 내용에 붙지 않는다).
fn office_source_stamp(source: &OfficeSource) -> Option<String> {
    match source {
        // 메타를 못 읽으면 stamp 없이 보여 준다 — 보기는 되고 고치기만 막힌다.
        OfficeSource::Disk(file) => file.metadata().ok().as_ref().and_then(stamp_of),
        OfficeSource::Commit(_) => None,
    }
}

fn docx_read_source(source: OfficeSource, rel_path: &str) -> Result<DocxView, IpcError> {
    let stamp = office_source_stamp(&source);
    let bytes = source.into_bytes()?;
    let mut view =
        read_docx(&bytes).map_err(|e| office_read_error(rel_path, e, |p| text_office::docx_not_zip(p), |p| text_office::docx_broken(p)))?;
    view.file_stamp = stamp;
    Ok(view)
}

fn pptx_read_source(source: OfficeSource, rel_path: &str) -> Result<PptxView, IpcError> {
    let stamp = office_source_stamp(&source);
    let mut view = read_pptx(source.into_reader())
        .map_err(|e| office_read_error(rel_path, e, |p| text_office::pptx_not_zip(p), |p| text_office::pptx_broken(p)))?;
    view.file_stamp = stamp;
    Ok(view)
}

#[tauri::command]
pub async fn pptx_read(
    state: State<'_, AppState>,
    project_id: String,
    rel_path: String,
    rev: Option<String>,
    rev_parent: Option<bool>,
) -> Result<PptxView, IpcError> {
    let source = office_source(&state, &project_id, &rel_path, rev, rev_parent, PPTX_FILE_MAX, text_office::office_file_too_large_500mb).await?;
    office_blocking(move || pptx_read_source(source, &rel_path)).await
}

/// 그림 한 장 — read_file_raw 와 같은 raw 응답. `part` 는 화면이 준 값이라 `ppt/media/` · `xl/media/` · `word/media/` 아래만 허락한다.
#[tauri::command]
pub async fn office_read_media(
    state: State<'_, AppState>,
    project_id: String,
    rel_path: String,
    part: String,
    rev: Option<String>,
    rev_parent: Option<bool>,
) -> Result<tauri::ipc::Response, IpcError> {
    let source = office_source(&state, &project_id, &rel_path, rev, rev_parent, PPTX_FILE_MAX, text_office::office_file_too_large_500mb).await?;
    office_blocking(move || {
        read_office_media(source.into_reader(), &part).map(tauri::ipc::Response::new).map_err(|e| match e {
            OfficeMediaError::BadPart => {
                log::warn!("[office] 그림 경로 거절 {rel_path}: {part}");
                IpcError::new(ErrorCode::Io, text_office::office_media_part_rejected(&part))
            }
            OfficeMediaError::TooLarge => IpcError::new(ErrorCode::Io, text_office::office_media_too_large_64mb(&part)),
            OfficeMediaError::Read(e) => {
                let (not_zip, broken): (fn(&str) -> String, fn(&str) -> String) = if part.starts_with("xl/") {
                    (|p| text_office::xlsx_not_zip(p), |p| text_office::xlsx_broken(p))
                } else if part.starts_with("word/") {
                    (|p| text_office::docx_not_zip(p), |p| text_office::docx_broken(p))
                } else {
                    (|p| text_office::pptx_not_zip(p), |p| text_office::pptx_broken(p))
                };
                office_read_error(&rel_path, e, not_zip, broken)
            }
        })
    })
    .await
}

// ───────────────────────── 수정 · 저장(설계 「④ 수정 · 저장」 — Excel 셀 · Word/PowerPoint 글자) ─────────────────────────

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct OfficeSaveResult {
    pub stamp: String,
    /// 이번 저장에서 백업을 만들었을 때만.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backup_path: Option<String>,
}

/// 경로 → 이 앱이 이번 실행에서 마지막으로 쓴 뒤의 stamp. 디스크가 이것과 같으면 이미 백업한 원본 위에 이어 쓰는 것이라 다시 백업하지 않는다.
static OFFICE_LAST_WRITTEN: LazyLock<Mutex<HashMap<PathBuf, String>>> = LazyLock::new(Default::default);

const OFFICE_BACKUP_KEEP: usize = 5;

/// 형식마다 다른 안전장치 재료 — 나머지 순서 · 백업 · 쓰기는 `office_save_at` 한 벌.
struct OfficeSaveFormat {
    /// 비어 있으면 부르는 쪽이 이미 검사했다
    extensions: &'static [&'static str],
    extension_rejected: fn(&str) -> String,
    /// 같은 폴더에서 찾을 잠금 파일 이름 후보(대상 파일 이름 → 후보들)
    lock_names: fn(&str) -> Vec<String>,
    locked: fn(&str) -> String,
}

/// Excel · PowerPoint 잠금 파일은 `~$<파일 이름>`.
fn tilde_lock_name(name: &str) -> Vec<String> {
    vec![format!("~${name}")]
}

/// Word 는 이름(확장자 앞) 길이에 따라 앞 글자 0 · 1 · 2 개를 `~$` 로 바꾼다 — 판마다 규칙이 달라 셋 다 본다(글자 단위 — 한글 이름).
fn word_lock_names(name: &str) -> Vec<String> {
    let (stem, ext) = name.rfind('.').map_or((name, ""), |i| name.split_at(i));
    let chars: Vec<char> = stem.chars().collect();
    let mut out = vec![format!("~${name}")];
    for skip in [1, 2] {
        if chars.len() > skip {
            out.push(format!("~${}{ext}", chars[skip..].iter().collect::<String>()));
        }
    }
    out
}

const XLSX_SAVE_FORMAT: OfficeSaveFormat = OfficeSaveFormat {
    extensions: &["xlsx", "xlsm"],
    extension_rejected: |p| text_office::xlsx_save_extension_rejected(p),
    lock_names: tilde_lock_name,
    locked: |p| text_office::xlsx_save_excel_lock(p),
};

const DOCX_SAVE_FORMAT: OfficeSaveFormat = OfficeSaveFormat {
    extensions: &["docx", "docm"],
    extension_rejected: |p| text_office::office_text_extension_rejected(p),
    lock_names: word_lock_names,
    locked: |p| text_office::docx_save_word_lock(p),
};

const PPTX_SAVE_FORMAT: OfficeSaveFormat = OfficeSaveFormat {
    extensions: &["pptx", "pptm"],
    extension_rejected: |p| text_office::office_text_extension_rejected(p),
    lock_names: tilde_lock_name,
    locked: |p| text_office::pptx_save_powerpoint_lock(p),
};

/// 오피스 도구 창(office_app.rs)이 다시 쓴 문서 — 형식 검사는 그쪽이 한다. 잠금 파일은 세 형식의 규칙을 다 본다.
const OFFICE_APP_SAVE_FORMAT: OfficeSaveFormat = OfficeSaveFormat {
    extensions: &[],
    extension_rejected: |p| text_office_app::office_app_extension_rejected(p),
    lock_names: word_lock_names,
    locked: |p| text_office_app::office_app_locked(p),
};

/// 오피스 도구 창이 만든 문서 전체로 `target` 을 바꿔 끼운다 — 셀 · 문단 저장과 같은 안전장치. 새 stamp 를 돌려준다.
pub(crate) fn office_app_replace_file(target: &Path, backup_dir: &Path, expected_stamp: &str, bytes: Vec<u8>) -> Result<String, IpcError> {
    office_save_at(target, backup_dir, expected_stamp, &OFFICE_APP_SAVE_FORMAT, |_| Ok(bytes)).map(|saved| saved.stamp)
}

pub(crate) fn office_backup_dir(app: &AppHandle) -> Result<PathBuf, IpcError> {
    Ok(app
        .path()
        .app_local_data_dir()
        .map_err(|e| IpcError::new(ErrorCode::Io, text_office::office_save_backup_failed(e)))?
        .join("office-backups"))
}

/// 여러 시트의 편집을 한 번에 받아 파일을 한 번만 쓴다. 상태를 바꾸는 커맨드 — 화면은 callMutating 으로 부른다.
#[tauri::command(async)]
pub async fn xlsx_save_cells(
    app: AppHandle,
    state: State<'_, AppState>,
    project_id: String,
    rel_path: String,
    edits: Vec<XlsxCellEdit>,
    expected_stamp: String,
) -> Result<OfficeSaveResult, IpcError> {
    let repo = project_path(&state, &project_id)?;
    let target = resolve_in_repo(&repo, &rel_path)?;
    let backup_dir = office_backup_dir(&app)?;
    tauri::async_runtime::spawn_blocking(move || xlsx_save_cells_at(&target, &backup_dir, &edits, &expected_stamp))
        .await
        .map_err(|e| IpcError::new(ErrorCode::Io, text_office::office_save_task_failed(e)))?
}

pub(crate) fn xlsx_save_cells_at(
    target: &Path,
    backup_dir: &Path,
    edits: &[XlsxCellEdit],
    expected_stamp: &str,
) -> Result<OfficeSaveResult, IpcError> {
    let shown = target.display().to_string();
    office_save_at(target, backup_dir, expected_stamp, &XLSX_SAVE_FORMAT, |original| {
        // 4. 새 바이트(순수 함수)
        let outcome = apply_xlsx_cell_edits(original, edits).map_err(|e| xlsx_write_ipc_error(&shown, e))?;
        // 5. 자체 검증
        verify_xlsx_edit_outcome(original, &outcome.bytes, &outcome).map_err(|detail| {
            log::warn!("[office] xlsx 저장 전 확인 실패 {shown}: {detail}");
            IpcError { code: ErrorCode::Io, message: text_office::office_save_verify_failed(&shown), stderr: Some(detail) }
        })?;
        Ok(outcome.bytes)
    })
}

/// 저장 흐름 — 설계의 안전장치 1~8 순서 그대로(4 · 5 는 `build`). 어느 단계든 실패하면 원본 파일은 바이트 하나 바뀌지 않는다.
fn office_save_at(
    target: &Path,
    backup_dir: &Path,
    expected_stamp: &str,
    format: &OfficeSaveFormat,
    build: impl FnOnce(&[u8]) -> Result<Vec<u8>, IpcError>,
) -> Result<OfficeSaveResult, IpcError> {
    let shown = target.display().to_string();
    // 1. 경로 가드(프로젝트 밖은 커맨드의 resolve_in_repo 가 막았다)
    let ext = target.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase);
    if !format.extensions.is_empty() && !ext.as_deref().is_some_and(|e| format.extensions.contains(&e)) {
        return Err(IpcError::new(ErrorCode::Io, (format.extension_rejected)(&shown)));
    }
    let meta = fs::symlink_metadata(target).map_err(|_| IpcError::new(ErrorCode::NotFound, text_files::file_not_found()))?;
    if meta.file_type().is_symlink() {
        return Err(IpcError::new(ErrorCode::Io, text_office::office_symlink_rejected()));
    }
    if !meta.is_file() {
        return Err(IpcError::new(ErrorCode::Io, text_files::not_a_file()));
    }
    if meta.len() > OFFICE_FILE_MAX {
        return Err(IpcError::new(ErrorCode::Io, text_office::office_file_too_large_100mb()));
    }
    // 2. 잠금 파일 — Office 가 열어 둔 채 덮어쓰면 Office 쪽 저장이 우리 변경을 지운다.
    if let (Some(dir), Some(name)) = (target.parent(), target.file_name()) {
        if (format.lock_names)(&name.to_string_lossy()).iter().any(|lock| fs::symlink_metadata(dir.join(lock)).is_ok()) {
            return Err(IpcError::new(ErrorCode::Io, (format.locked)(&shown)));
        }
    }
    // 3. 충돌 — 읽기 전후로 stamp 를 본다(검사와 읽기 사이에 바뀌는 창을 닫는다).
    let conflict = || IpcError::new(ErrorCode::Conflict, text_office::office_save_conflict(&shown));
    let read_err = |e: std::io::Error| IpcError::new(ErrorCode::Io, text_files::file_read_failed(e));
    let disk_stamp = || -> Result<Option<String>, IpcError> { Ok(stamp_of(&fs::metadata(target).map_err(read_err)?)) };
    let mut file = File::open(target).map_err(read_err)?;
    let stamp = stamp_of(&file.metadata().map_err(read_err)?).filter(|s| s == expected_stamp).ok_or_else(conflict)?;
    let mut original = Vec::new();
    (&mut file).take(OFFICE_FILE_MAX + 1).read_to_end(&mut original).map_err(read_err)?;
    drop(file);
    if original.len() as u64 > OFFICE_FILE_MAX {
        return Err(IpcError::new(ErrorCode::Io, text_office::office_file_too_large_100mb()));
    }
    if disk_stamp()?.as_deref() != Some(stamp.as_str()) {
        return Err(conflict());
    }
    // 4 · 5. 새 바이트 + 자체 검증
    let new_bytes = build(&original)?;
    // 6. 백업 — 이 앱이 이번 실행에서 마지막으로 쓴 내용이 아니면 원본을 남긴다.
    let last = OFFICE_LAST_WRITTEN.lock().unwrap_or_else(|e| e.into_inner()).get(target).cloned();
    let backup_path = if last.as_deref() == Some(stamp.as_str()) {
        None
    } else {
        Some(backup_office_original(target, backup_dir, &original)?)
    };
    // 7. 같은 폴더의 임시 파일 → fsync → rename
    let tmp = {
        let name = target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        target.with_file_name(format!(".{name}.gpv-tmp-{}", uuid::Uuid::new_v4().simple()))
    };
    let write_err = |e: std::io::Error| match e.raw_os_error() {
        // Windows 32 = 공유 위반, 5 = 접근 거부(다른 프로그램이 잡고 있을 때 rename 이 여기서 막힌다)
        Some(32 | 5) if cfg!(windows) => IpcError::new(ErrorCode::Io, text_office::office_save_file_in_use(&shown)),
        _ => IpcError::new(ErrorCode::Io, text_office::office_save_write_failed(&shown, e)),
    };
    let run = || -> Result<(), IpcError> {
        let mut f = OpenOptions::new().write(true).create_new(true).open(&tmp).map_err(write_err)?;
        f.write_all(&new_bytes).map_err(write_err)?;
        f.sync_all().map_err(write_err)?;
        drop(f);
        // 검증 · 백업에 걸린 시간 동안 바깥에서 바뀌었을 수 있다 — 바꿔 끼우기 직전에 한 번 더.
        if disk_stamp()?.as_deref() != Some(stamp.as_str()) {
            return Err(conflict());
        }
        fs::rename(&tmp, target).map_err(write_err)
    };
    if let Err(e) = run() {
        if let Err(rm) = fs::remove_file(&tmp) {
            if rm.kind() != std::io::ErrorKind::NotFound {
                log::warn!("[office] 임시 파일을 지우지 못함 {}: {rm}", tmp.display());
            }
        }
        return Err(e);
    }
    // 8. 새 stamp 를 기억하고 돌려준다
    let new_stamp = disk_stamp()?.ok_or_else(|| IpcError::new(ErrorCode::Io, text_files::file_read_failed(&shown)))?;
    OFFICE_LAST_WRITTEN.lock().unwrap_or_else(|e| e.into_inner()).insert(target.to_path_buf(), new_stamp.clone());
    Ok(OfficeSaveResult { stamp: new_stamp, backup_path: backup_path.map(|p| p.display().to_string()) })
}

fn xlsx_write_ipc_error(shown: &str, e: XlsxWriteError) -> IpcError {
    use XlsxWriteError as W;
    let message = match e {
        W::Read(read) => {
            return office_read_error(shown, read, |p| text_office::xlsx_not_zip(p), |p| text_office::xlsx_broken(p));
        }
        W::NoEdits => text_office::office_save_no_edits().to_string(),
        W::TooManyEdits(n) => text_office::office_save_too_many_edits(n, XLSX_EDITS_MAX),
        W::SheetMissing(i) => text_office::xlsx_save_sheet_missing(i),
        W::CellOutOfRange { r, c } => text_office::xlsx_save_cell_out_of_range(format!("R{}C{}", r + 1, c + 1)),
        W::Input { sheet, cell, error: XlsxEditInputError::ControlChar } => text_office::xlsx_save_control_char(sheet, cell),
        W::Input { sheet, cell, error: XlsxEditInputError::TooLong } => text_office::xlsx_save_text_too_long(sheet, cell),
        W::Protected { sheet } => text_office::xlsx_save_sheet_protected(sheet),
        W::SheetCut { sheet } => text_office::xlsx_save_sheet_cut(sheet),
        W::SharedFormulaOwner { sheet, cell } => text_office::xlsx_save_shared_formula_owner(sheet, cell),
        W::ArrayFormula { sheet, cell } => text_office::xlsx_save_array_formula(sheet, cell),
        W::DataTable { sheet, cell } => text_office::xlsx_save_data_table(sheet, cell),
        W::MergedCell { sheet, cell, top_left } => text_office::xlsx_save_merged_cell(sheet, cell, top_left),
        W::LayoutUnsupported { sheet, detail } => {
            return IpcError { code: ErrorCode::Io, message: text_office::xlsx_save_layout_unsupported(sheet), stderr: Some(detail) };
        }
        W::WorkbookUnsupported(detail) => {
            return IpcError { code: ErrorCode::Io, message: text_office::xlsx_save_workbook_unsupported(shown), stderr: Some(detail) };
        }
        W::Broken(detail) => {
            return IpcError { code: ErrorCode::Io, message: text_office::xlsx_broken(shown), stderr: Some(detail) };
        }
        W::Zip(detail) => {
            return IpcError { code: ErrorCode::Io, message: text_office::xlsx_save_build_failed(shown), stderr: Some(detail) };
        }
    };
    IpcError::new(ErrorCode::Io, message)
}

// ───────────────────────── Word · PowerPoint 글자(설계 「④ 수정 · 저장 — Word · PowerPoint 글자」) ─────────────────────────

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct OfficeParagraphText {
    pub text: String,
}

fn office_text_dialect(path: &Path) -> Option<OoxmlTextDialect> {
    path.extension().and_then(|e| e.to_str()).and_then(OoxmlTextDialect::from_extension)
}

/// 편집을 시작할 때 문단 글자를 받는다 — 저장과 같은 모형 함수로 뽑으므로 이 글자가 저장의 `was` 가 된다. 조회만 한다.
#[tauri::command(async)]
pub async fn office_paragraph_text(
    state: State<'_, AppState>,
    project_id: String,
    rel_path: String,
    part: String,
    at: u64,
    expected_stamp: String,
) -> Result<OfficeParagraphText, IpcError> {
    let file = open_office_file(&state, &project_id, &rel_path, OFFICE_FILE_MAX, text_office::office_file_too_large_100mb)?;
    office_blocking(move || office_paragraph_text_from(file, &rel_path, &part, at, &expected_stamp)).await
}

fn office_paragraph_text_from(file: File, rel_path: &str, part: &str, at: u64, expected_stamp: &str) -> Result<OfficeParagraphText, IpcError> {
    let dialect = office_text_dialect(Path::new(rel_path))
        .ok_or_else(|| IpcError::new(ErrorCode::Io, text_office::office_text_extension_rejected(rel_path)))?;
    let meta = file.metadata().map_err(|e| IpcError::new(ErrorCode::Io, text_files::file_read_failed(e)))?;
    if stamp_of(&meta).as_deref() != Some(expected_stamp) {
        return Err(IpcError::new(ErrorCode::Conflict, text_office::office_save_conflict(rel_path)));
    }
    let bytes = OfficeSource::Disk(file).into_bytes()?;
    let text = read_office_paragraph_text(&bytes, dialect, part, at).map_err(|e| office_text_ipc_error(rel_path, dialect, e))?;
    Ok(OfficeParagraphText { text })
}

/// 여러 문단 · 부품의 편집을 한 번에 받아 파일을 한 번만 쓴다. 상태를 바꾸는 커맨드 — 화면은 callMutating 으로 부른다.
#[tauri::command(async)]
pub async fn office_save_text(
    app: AppHandle,
    state: State<'_, AppState>,
    project_id: String,
    rel_path: String,
    edits: Vec<OfficeTextEdit>,
    expected_stamp: String,
) -> Result<OfficeSaveResult, IpcError> {
    let repo = project_path(&state, &project_id)?;
    let target = resolve_in_repo(&repo, &rel_path)?;
    let backup_dir = office_backup_dir(&app)?;
    tauri::async_runtime::spawn_blocking(move || office_save_text_at(&target, &backup_dir, &edits, &expected_stamp))
        .await
        .map_err(|e| IpcError::new(ErrorCode::Io, text_office::office_save_task_failed(e)))?
}

pub(crate) fn office_save_text_at(
    target: &Path,
    backup_dir: &Path,
    edits: &[OfficeTextEdit],
    expected_stamp: &str,
) -> Result<OfficeSaveResult, IpcError> {
    let shown = target.display().to_string();
    let dialect = office_text_dialect(target)
        .ok_or_else(|| IpcError::new(ErrorCode::Io, text_office::office_text_extension_rejected(&shown)))?;
    let format = match dialect {
        OoxmlTextDialect::Word => &DOCX_SAVE_FORMAT,
        OoxmlTextDialect::Drawing => &PPTX_SAVE_FORMAT,
    };
    office_save_at(target, backup_dir, expected_stamp, format, |original| {
        let outcome = apply_office_text_edits(original, dialect, edits).map_err(|e| office_text_ipc_error(&shown, dialect, e))?;
        verify_office_text_outcome(original, &outcome.bytes, dialect, &outcome).map_err(|detail| {
            log::warn!("[office] 글자 저장 전 확인 실패 {shown}: {detail}");
            IpcError { code: ErrorCode::Io, message: text_office::office_save_verify_failed(&shown), stderr: Some(detail) }
        })?;
        Ok(outcome.bytes)
    })
}

fn office_text_ipc_error(shown: &str, dialect: OoxmlTextDialect, e: OfficeTextEditError) -> IpcError {
    use OfficeTextEditError as E;
    let (not_zip, broken): (fn(&str) -> String, fn(&str) -> String) = match dialect {
        OoxmlTextDialect::Word => (|p| text_office::docx_not_zip(p), |p| text_office::docx_broken(p)),
        OoxmlTextDialect::Drawing => (|p| text_office::pptx_not_zip(p), |p| text_office::pptx_broken(p)),
    };
    let with_detail = |message: String, detail: String| IpcError { code: ErrorCode::Io, message, stderr: Some(detail) };
    match e {
        E::Read(read) => office_read_error(shown, read, not_zip, broken),
        E::NoEdits => IpcError::new(ErrorCode::Io, text_office::office_save_no_edits()),
        E::TooManyEdits(n) => IpcError::new(ErrorCode::Io, text_office::office_save_too_many_edits(n, OFFICE_TEXT_EDITS_MAX)),
        E::Input { part, error: OfficeTextInputError::ControlChar, .. } => IpcError::new(ErrorCode::Io, text_office::office_text_control_char(shown, part)),
        E::Input { part, error: OfficeTextInputError::TooLong, .. } => IpcError::new(ErrorCode::Io, text_office::office_text_too_long(shown, part)),
        E::PartRejected(part) => {
            log::warn!("[office] 고칠 수 없는 부품 거절 {shown}: {part}");
            IpcError::new(ErrorCode::Io, text_office::office_text_part_rejected(shown, part))
        }
        E::PartCut(part) => IpcError::new(ErrorCode::Io, text_office::office_text_part_too_large(shown, part)),
        E::Text { part, error: OoxmlTextError::Xml(detail) } => with_detail(broken(shown), format!("{part}: {detail}")),
        E::Text { part, error: OoxmlTextError::Stale { at, detail } } => with_detail(text_office::office_text_stale(shown, &part), format!("{part} @{at}: {detail}")),
        E::Text { part, error: OoxmlTextError::Unsupported { at, detail } } => {
            with_detail(text_office::office_text_unsupported(shown, &part), format!("{part} @{at}: {detail}"))
        }
        E::Text { part, error: OoxmlTextError::FieldResultEmptied { at } } => {
            with_detail(text_office::office_text_field_result_emptied(shown, &part), format!("{part} @{at}: field result emptied"))
        }
        E::Text { part, error: OoxmlTextError::FieldLocked { at, head } } => {
            with_detail(text_office::office_text_field_locked(shown, &part, &head), format!("{part} @{at}: field result locked"))
        }
        E::Text { part, error: OoxmlTextError::Overlap(detail) } => with_detail(text_office::office_save_verify_failed(shown), format!("{part}: {detail}")),
        E::Zip(detail) => with_detail(text_office::office_save_build_failed(shown), detail),
    }
}

// ───────────────────────── 백업(세 형식 공용) ─────────────────────────

/// 경로를 가르는 8자 — 다른 폴더의 같은 이름 파일 백업이 서로를 밀어내지 않게.
fn office_backup_path_hash(target: &Path) -> String {
    let digest = Sha256::digest(target.to_string_lossy().as_bytes());
    digest[..4].iter().map(|b| format!("{b:02x}")).collect()
}

/// `<stem>.<yyyyMMdd-HHmmss>.<경로 해시 8자>.<확장자>` 로 원본을 남기고 같은 해시의 것은 최근 5개만 둔다.
/// 같은 초에 또 백업하면 시각 뒤에 `-2` · `-3` … 을 붙인다(덮어쓰면 앞 백업을 잃는다).
fn backup_office_original(target: &Path, dir: &Path, bytes: &[u8]) -> Result<PathBuf, IpcError> {
    let fail = |e: std::io::Error| IpcError::new(ErrorCode::Io, text_office::office_save_backup_failed(e));
    fs::create_dir_all(dir).map_err(fail)?;
    let hash = office_backup_path_hash(target);
    let stem = target.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let ext = target.extension().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let ts = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
    let mut n = 1u32;
    let (path, mut file) = loop {
        let mark = if n == 1 { ts.clone() } else { format!("{ts}-{n}") };
        let path = dir.join(format!("{stem}.{mark}.{hash}.{ext}"));
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(f) => break (path, f),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && n < 1000 => n += 1,
            Err(e) => return Err(fail(e)),
        }
    };
    if let Err(e) = file.write_all(bytes).and_then(|()| file.sync_all()) {
        drop(file);
        if let Err(rm) = fs::remove_file(&path) {
            log::warn!("[office] 반쯤 쓴 백업을 지우지 못함 {}: {rm}", path.display());
        }
        return Err(fail(e));
    }
    // 오래된 백업 거두기는 실패해도 저장을 막지 않는다 — 백업 자체는 이미 남았다.
    if let Err(e) = prune_office_backups(dir, &hash, OFFICE_BACKUP_KEEP) {
        log::warn!("[office] 오래된 문서 백업을 거두지 못함 {}: {e}", dir.display());
    }
    Ok(path)
}

/// 이 앱이 만든 이름 꼴(`….<시각>[-n].<hash>.<ext>`)만 센다 — 그 밖의 파일은 건드리지 않는다.
fn prune_office_backups(dir: &Path, hash: &str, keep: usize) -> std::io::Result<()> {
    let marker = format!(".{hash}.");
    let mut ours: Vec<((String, u32), PathBuf)> = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some((head, _ext)) = name.rsplit_once(marker.as_str()) else { continue };
        let Some((_stem, mark)) = head.rsplit_once('.') else { continue };
        let (time, seq) = match mark.split_at_checked(15) {
            Some((time, "")) => (time, 1),
            Some((time, rest)) => match rest.strip_prefix('-').and_then(|n| n.parse::<u32>().ok()) {
                Some(n) => (time, n),
                None => continue,
            },
            None => continue,
        };
        let time_ok = time.len() == 15 && time.bytes().enumerate().all(|(i, b)| if i == 8 { b == b'-' } else { b.is_ascii_digit() });
        if time_ok {
            ours.push(((time.to_string(), seq), entry.path()));
        }
    }
    ours.sort();
    let excess = ours.len().saturating_sub(keep);
    for (_, path) in ours.into_iter().take(excess) {
        fs::remove_file(path)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn office_rev_guard() {
        assert!(office_rev_ok("a1b2c3d"));
        assert!(office_rev_ok(&"f".repeat(64)));
        for bad in ["a1b2c3", "HEAD", "abc123;rm", "--output=x", "a1b2c3d^", ""] {
            assert!(!office_rev_ok(bad), "{bad}");
        }
        assert!(!office_rev_ok(&"a".repeat(65)));
    }

    async fn git_ok(repo: &Path, args: &[&str]) -> String {
        let out = runner::run_git(Some(repo), args, 30).await.unwrap();
        assert_eq!(out.code, 0, "git {args:?}: {}", out.stderr);
        out.stdout_str().trim().to_string()
    }

    #[tokio::test]
    async fn office_commit_bytes_roundtrip_and_missing() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path();
        git_ok(repo, &["init", "-b", "main"]).await;
        git_ok(repo, &["config", "user.email", "test@test"]).await;
        git_ok(repo, &["config", "user.name", "test"]).await;
        // CRLF · NUL · 0xFF 가 그대로 돌아와야 한다(변환이 끼면 zip 이 깨진다).
        let binary: Vec<u8> = vec![0x50, 0x4B, 0x03, 0x04, 0x00, 0xFF, b'\r', b'\n', 0x80, 0x00];
        std::fs::create_dir_all(repo.join("docs")).unwrap();
        std::fs::write(repo.join("docs/a.pptx"), &binary).unwrap();
        git_ok(repo, &["add", "."]).await;
        git_ok(repo, &["commit", "-m", "one"]).await;
        let rev = git_ok(repo, &["rev-parse", "HEAD"]).await;

        assert_eq!(office_commit_bytes(repo, &rev, false, "docs/a.pptx").await.unwrap(), binary);
        assert_eq!(office_commit_bytes(repo, &rev, false, "docs\\a.pptx").await.unwrap(), binary);
        let missing = office_commit_bytes(repo, &rev, false, "docs/none.pptx").await.unwrap_err();
        assert!(matches!(missing.code, ErrorCode::NotFound));
        // 첫 커밋의 부모 쪽에는 파일이 없다(추가됨)
        let no_parent = office_commit_bytes(repo, &rev, true, "docs/a.pptx").await.unwrap_err();
        assert!(matches!(no_parent.code, ErrorCode::NotFound));
        assert!(matches!(office_commit_bytes(repo, "HEAD", false, "docs/a.pptx").await.unwrap_err().code, ErrorCode::Io));
    }

    use crate::office::xlsx_write::xlsx_write_fixtures::{build_workbook, SHEET1_XML};

    fn xlsx_edit(r: u32, c: u32, text: &str) -> XlsxCellEdit {
        XlsxCellEdit { sheet: 0, r, c, text: text.into() }
    }

    fn disk_stamp_of(p: &Path) -> String {
        stamp_of(&fs::metadata(p).unwrap()).unwrap()
    }

    fn dir_names(dir: &Path) -> Vec<String> {
        match fs::read_dir(dir) {
            Ok(rd) => rd.map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect(),
            Err(_) => Vec::new(),
        }
    }

    fn xlsx_cell_value(bytes: &[u8], r: u32, c: u32) -> Option<String> {
        let view = read_xlsx_sheet(bytes, 0, 0).unwrap();
        view.rows.iter().find(|row| row.r == r)?.cells.iter().find(|cell| cell.c == c).map(|cell| cell.v.clone())
    }

    /// (작업 폴더, 대상 파일, 백업 폴더) — 대상은 픽스처 통합 문서.
    fn xlsx_save_setup() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let target = tmp.path().join("book.xlsx");
        fs::write(&target, build_workbook(SHEET1_XML, true)).unwrap();
        let backups = tmp.path().join("office-backups");
        (tmp, target, backups)
    }

    #[test]
    fn xlsx_save_cells_writes_backs_up_once_and_leaves_no_temp() {
        let (tmp, target, backups) = xlsx_save_setup();
        let original = fs::read(&target).unwrap();
        let saved = xlsx_save_cells_at(&target, &backups, &[xlsx_edit(1, 0, "5")], &disk_stamp_of(&target)).unwrap();
        let now = fs::read(&target).unwrap();
        assert_eq!(xlsx_cell_value(&now, 1, 0).as_deref(), Some("5"));
        assert_eq!(saved.stamp, disk_stamp_of(&target), "돌려준 stamp = 디스크 stamp");
        let backup_names = dir_names(&backups);
        assert_eq!(backup_names.len(), 1);
        assert_eq!(fs::read(backups.join(&backup_names[0])).unwrap(), original, "백업은 원본과 바이트가 같다");
        assert_eq!(saved.backup_path.as_deref(), Some(backups.join(&backup_names[0]).display().to_string().as_str()));
        assert!(dir_names(tmp.path()).iter().all(|n| !n.contains(".gpv-tmp-")), "임시 파일이 남지 않는다");

        // 이어서 저장 — 이 앱이 방금 쓴 것이라 다시 백업하지 않는다
        let again = xlsx_save_cells_at(&target, &backups, &[xlsx_edit(1, 1, "7")], &saved.stamp).unwrap();
        assert_eq!(again.backup_path, None);
        assert_eq!(dir_names(&backups).len(), 1);
        assert_eq!(xlsx_cell_value(&fs::read(&target).unwrap(), 1, 0).as_deref(), Some("5"), "앞 저장의 내용 위에 쓴다");

        // 바깥에서 바뀐 뒤(stamp 를 새로 읽어) 저장 — 바깥 내용을 백업한다
        let outside = build_workbook(&SHEET1_XML.replace("<v>10</v>", "<v>123456</v>"), false);
        fs::write(&target, &outside).unwrap();
        let third = xlsx_save_cells_at(&target, &backups, &[xlsx_edit(0, 1, "x")], &disk_stamp_of(&target)).unwrap();
        assert!(third.backup_path.is_some());
        assert_eq!(dir_names(&backups).len(), 2);
        assert_eq!(fs::read(third.backup_path.unwrap()).unwrap(), outside);
    }

    #[test]
    fn xlsx_save_cells_conflict_and_lock_leave_file_alone() {
        let (tmp, target, backups) = xlsx_save_setup();
        let original = fs::read(&target).unwrap();
        let e = xlsx_save_cells_at(&target, &backups, &[xlsx_edit(1, 0, "5")], "1:1").unwrap_err();
        assert_eq!(e.code, ErrorCode::Conflict);
        assert_eq!(fs::read(&target).unwrap(), original);
        assert!(!backups.exists(), "충돌이면 백업도 없다");

        fs::write(tmp.path().join("~$book.xlsx"), b"lock").unwrap();
        let e = xlsx_save_cells_at(&target, &backups, &[xlsx_edit(1, 0, "5")], &disk_stamp_of(&target)).unwrap_err();
        assert_eq!(e.code, ErrorCode::Io);
        assert!(e.message.contains("book.xlsx"), "{}", e.message);
        assert_eq!(fs::read(&target).unwrap(), original);
        assert!(!backups.exists());
    }

    #[test]
    fn xlsx_save_cells_refusals_leave_file_alone() {
        let (tmp, target, backups) = xlsx_save_setup();
        let original = fs::read(&target).unwrap();
        let stamp = disk_stamp_of(&target);
        for edits in [vec![xlsx_edit(0, 0, "a\u{1}")], vec![XlsxCellEdit { sheet: 5, r: 0, c: 0, text: "1".into() }], vec![]] {
            let e = xlsx_save_cells_at(&target, &backups, &edits, &stamp).unwrap_err();
            assert_eq!(e.code, ErrorCode::Io, "{edits:?}");
            assert_eq!(fs::read(&target).unwrap(), original);
        }
        let e = xlsx_save_cells_at(&target, &backups, &[xlsx_edit(0, 0, "a\u{1}")], &stamp).unwrap_err();
        assert!(e.message.contains("Data!A1"), "메시지에 시트 · 칸: {}", e.message);
        assert!(!backups.exists());
        assert!(dir_names(tmp.path()).iter().all(|n| !n.contains(".gpv-tmp-")));
    }

    #[test]
    fn xlsx_save_cells_needs_a_backup_folder() {
        let (tmp, target, _) = xlsx_save_setup();
        let original = fs::read(&target).unwrap();
        let blocked = tmp.path().join("office-backups");
        fs::write(&blocked, b"a file where the folder should be").unwrap();
        let e = xlsx_save_cells_at(&target, &blocked, &[xlsx_edit(1, 0, "5")], &disk_stamp_of(&target)).unwrap_err();
        assert_eq!(e.code, ErrorCode::Io);
        assert_eq!(fs::read(&target).unwrap(), original, "백업을 못 만들면 저장하지 않는다");
        assert!(dir_names(tmp.path()).iter().all(|n| !n.contains(".gpv-tmp-")));
    }

    #[test]
    fn xlsx_save_cells_path_guards() {
        let tmp = tempfile::tempdir().unwrap();
        let backups = tmp.path().join("b");
        for name in ["a.xltx", "a.xls", "a.csv"] {
            let p = tmp.path().join(name);
            fs::write(&p, build_workbook(SHEET1_XML, false)).unwrap();
            let e = xlsx_save_cells_at(&p, &backups, &[xlsx_edit(0, 0, "1")], &disk_stamp_of(&p)).unwrap_err();
            assert_eq!(e.code, ErrorCode::Io, "{name}");
        }
        let real = tmp.path().join("real.xlsx");
        fs::write(&real, build_workbook(SHEET1_XML, false)).unwrap();
        let link = tmp.path().join("link.xlsx");
        #[cfg(windows)]
        let linked = std::os::windows::fs::symlink_file(&real, &link).is_ok();
        #[cfg(unix)]
        let linked = std::os::unix::fs::symlink(&real, &link).is_ok();
        if linked {
            let e = xlsx_save_cells_at(&link, &backups, &[xlsx_edit(0, 0, "1")], &disk_stamp_of(&real)).unwrap_err();
            assert_eq!(e.message, text_office::office_symlink_rejected());
        } else {
            eprintln!("심볼릭 링크를 만들 수 없어(권한) 링크 단언은 건너뜀");
        }
        let xlsm = tmp.path().join("macro.XLSM");
        fs::write(&xlsm, build_workbook(SHEET1_XML, false)).unwrap();
        assert!(xlsx_save_cells_at(&xlsm, &backups, &[xlsx_edit(0, 0, "1")], &disk_stamp_of(&xlsm)).is_ok(), "xlsm 은 대소문자 무관하게 받는다");
    }

    #[test]
    fn xlsx_backups_keep_latest_five_per_path() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("office-backups");
        let a = tmp.path().join("a.xlsx");
        let b = tmp.path().join("sub").join("a.xlsx");
        let other = backup_office_original(&b, &dir, b"other").unwrap();
        fs::write(dir.join("unrelated.txt"), b"keep").unwrap();
        let made: Vec<PathBuf> = (0..6).map(|i| backup_office_original(&a, &dir, format!("v{i}").as_bytes()).unwrap()).collect();
        let hash = office_backup_path_hash(&a);
        assert_ne!(hash, office_backup_path_hash(&b));
        let ours: Vec<String> = dir_names(&dir).into_iter().filter(|n| n.contains(&format!(".{hash}."))).collect();
        assert_eq!(ours.len(), 5, "{ours:?}");
        assert!(!made[0].exists(), "가장 오래된 것이 지워진다");
        assert!(made[1..].iter().all(|p| p.exists()));
        assert_eq!(fs::read(&made[5]).unwrap(), b"v5");
        assert!(other.exists() && dir.join("unrelated.txt").exists(), "다른 파일의 백업 · 남의 파일은 건드리지 않는다");
    }

    #[test]
    fn xlsx_read_source_stamps_only_first_worktree_chunk() {
        let (_tmp, target, _) = xlsx_save_setup();
        let first = xlsx_read_source(OfficeSource::Disk(File::open(&target).unwrap()), "book.xlsx", 0, 0).unwrap();
        assert_eq!(first.file_stamp.as_deref(), Some(disk_stamp_of(&target).as_str()));
        assert_eq!(serde_json::to_value(&first).unwrap()["fileStamp"], disk_stamp_of(&target));
        let later = xlsx_read_source(OfficeSource::Disk(File::open(&target).unwrap()), "book.xlsx", 0, 1).unwrap();
        assert_eq!(later.file_stamp, None);
        let commit = xlsx_read_source(OfficeSource::Commit(fs::read(&target).unwrap()), "book.xlsx", 0, 0).unwrap();
        assert_eq!(commit.file_stamp, None, "커밋 보기에는 없다");
    }

    // ───── Word · PowerPoint 글자 저장 ─────

    use crate::office::ooxml_text_edit::ooxml_paragraph_texts;
    use crate::office::ooxml_text_edit::ooxml_text_edit_fixtures::{build_docx, build_pptx, slide_xml, text_shape};
    use OoxmlTextDialect::{Drawing, Word};

    const DOCX_BODY: &str = r#"<w:p><w:r><w:t>first</w:t></w:r></w:p><w:p><w:r><w:t>second</w:t></w:r></w:p>"#;

    fn part_bytes(bytes: &[u8], part: &str) -> Vec<u8> {
        let mut xml = Vec::new();
        zip::ZipArchive::new(Cursor::new(bytes)).unwrap().by_name(part).unwrap().read_to_end(&mut xml).unwrap();
        xml
    }

    fn text_edit(bytes: &[u8], part: &str, d: OoxmlTextDialect, i: usize, text: &str) -> OfficeTextEdit {
        let (at, was) = ooxml_paragraph_texts(&part_bytes(bytes, part), d).unwrap().swap_remove(i);
        OfficeTextEdit { part: part.into(), at, was, text: text.into() }
    }

    fn texts_on_disk(path: &Path, part: &str, d: OoxmlTextDialect) -> Vec<String> {
        ooxml_paragraph_texts(&part_bytes(&fs::read(path).unwrap(), part), d).unwrap().into_iter().map(|(_, t)| t).collect()
    }

    fn no_temp_files(dir: &Path) -> bool {
        dir_names(dir).iter().all(|n| !n.contains(".gpv-tmp-"))
    }

    #[test]
    fn office_save_text_writes_backs_up_once_and_leaves_no_temp() {
        let tmp = tempfile::tempdir().unwrap();
        let target = tmp.path().join("report.docx");
        fs::write(&target, build_docx(DOCX_BODY)).unwrap();
        let backups = tmp.path().join("office-backups");
        let original = fs::read(&target).unwrap();
        let saved = office_save_text_at(&target, &backups, &[text_edit(&original, "word/document.xml", Word, 0, "FIRST")], &disk_stamp_of(&target)).unwrap();
        assert_eq!(texts_on_disk(&target, "word/document.xml", Word), vec!["FIRST", "second"]);
        assert_eq!(saved.stamp, disk_stamp_of(&target));
        let names = dir_names(&backups);
        assert_eq!(names.len(), 1);
        assert_eq!(fs::read(backups.join(&names[0])).unwrap(), original, "백업은 원본과 바이트가 같다");
        assert!(serde_json::to_value(&saved).unwrap()["backupPath"].is_string());
        assert!(no_temp_files(tmp.path()));

        let now = fs::read(&target).unwrap();
        let again = office_save_text_at(&target, &backups, &[text_edit(&now, "word/header1.xml", Word, 0, "Head")], &saved.stamp).unwrap();
        assert_eq!(again.backup_path, None, "이 앱이 방금 쓴 것이라 다시 백업하지 않는다");
        assert_eq!(serde_json::to_value(&again).unwrap(), serde_json::json!({ "stamp": again.stamp }));
        assert_eq!(dir_names(&backups).len(), 1);
        assert_eq!(texts_on_disk(&target, "word/document.xml", Word), vec!["FIRST", "second"], "앞 저장의 내용 위에 쓴다");
        assert_eq!(texts_on_disk(&target, "word/header1.xml", Word), vec!["Head"]);
    }

    #[test]
    fn office_save_text_pptx_and_powerpoint_lock() {
        let tmp = tempfile::tempdir().unwrap();
        let target = tmp.path().join("deck.pptx");
        fs::write(&target, build_pptx(&slide_xml(&text_shape("<a:p><a:r><a:t>제목</a:t></a:r></a:p>")))).unwrap();
        let backups = tmp.path().join("b");
        let original = fs::read(&target).unwrap();
        let edit = text_edit(&original, "ppt/slides/slide1.xml", Drawing, 0, "새 제목");
        fs::write(tmp.path().join("~$deck.pptx"), b"lock").unwrap();
        let e = office_save_text_at(&target, &backups, std::slice::from_ref(&edit), &disk_stamp_of(&target)).unwrap_err();
        assert_eq!(e.message, text_office::pptx_save_powerpoint_lock(target.display()));
        assert_eq!(fs::read(&target).unwrap(), original);
        assert!(!backups.exists());
        fs::remove_file(tmp.path().join("~$deck.pptx")).unwrap();
        office_save_text_at(&target, &backups, &[edit], &disk_stamp_of(&target)).unwrap();
        assert_eq!(texts_on_disk(&target, "ppt/slides/slide1.xml", Drawing), vec!["새 제목"]);
    }

    #[test]
    fn office_save_text_word_lock_files_by_characters() {
        let tmp = tempfile::tempdir().unwrap();
        let target = tmp.path().join("보고서초안최종본.docx");
        fs::write(&target, build_docx(DOCX_BODY)).unwrap();
        let backups = tmp.path().join("b");
        let original = fs::read(&target).unwrap();
        let edit = text_edit(&original, "word/document.xml", Word, 0, "x");
        assert_eq!(word_lock_names("보고서초안최종본.docx"), vec!["~$보고서초안최종본.docx", "~$고서초안최종본.docx", "~$서초안최종본.docx"]);
        assert_eq!(word_lock_names("ab.docx"), vec!["~$ab.docx", "~$b.docx"]);
        for lock in word_lock_names("보고서초안최종본.docx") {
            let lock_path = tmp.path().join(&lock);
            fs::write(&lock_path, b"lock").unwrap();
            let e = office_save_text_at(&target, &backups, std::slice::from_ref(&edit), &disk_stamp_of(&target)).unwrap_err();
            assert_eq!(e.message, text_office::docx_save_word_lock(target.display()), "{lock}");
            assert_eq!(fs::read(&target).unwrap(), original);
            fs::remove_file(&lock_path).unwrap();
        }
        assert!(!backups.exists());
        assert!(no_temp_files(tmp.path()));
    }

    #[test]
    fn office_save_text_refusals_leave_file_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let target = tmp.path().join("a.docx");
        fs::write(&target, build_docx(DOCX_BODY)).unwrap();
        let backups = tmp.path().join("b");
        let original = fs::read(&target).unwrap();
        let edit = text_edit(&original, "word/document.xml", Word, 0, "x");
        let e = office_save_text_at(&target, &backups, std::slice::from_ref(&edit), "1:1").unwrap_err();
        assert_eq!(e.code, ErrorCode::Conflict);
        let stamp = disk_stamp_of(&target);
        let stale = OfficeTextEdit { was: "other".into(), ..edit.clone() };
        let e = office_save_text_at(&target, &backups, &[stale], &stamp).unwrap_err();
        assert_eq!(e.message, text_office::office_text_stale(target.display(), "word/document.xml"));
        let styles = OfficeTextEdit { part: "word/styles.xml".into(), ..edit.clone() };
        assert_eq!(office_save_text_at(&target, &backups, &[styles], &stamp).unwrap_err().code, ErrorCode::Io);
        let ctrl = OfficeTextEdit { text: "a\u{1}".into(), ..edit };
        assert_eq!(office_save_text_at(&target, &backups, &[ctrl], &stamp).unwrap_err().code, ErrorCode::Io);
        assert_eq!(fs::read(&target).unwrap(), original);
        assert!(!backups.exists());
        assert!(no_temp_files(tmp.path()));
    }

    #[test]
    fn office_save_text_extensions() {
        let tmp = tempfile::tempdir().unwrap();
        let backups = tmp.path().join("b");
        let docx = build_docx(DOCX_BODY);
        let edit = text_edit(&docx, "word/document.xml", Word, 0, "x");
        for name in ["a.doc", "a.txt", "a.xlsx", "a.dotx", "noext"] {
            let p = tmp.path().join(name);
            fs::write(&p, &docx).unwrap();
            let e = office_save_text_at(&p, &backups, std::slice::from_ref(&edit), &disk_stamp_of(&p)).unwrap_err();
            assert_eq!(e.message, text_office::office_text_extension_rejected(p.display()), "{name}");
            assert_eq!(fs::read(&p).unwrap(), docx);
        }
        let docm = tmp.path().join("macro.DOCM");
        fs::write(&docm, &docx).unwrap();
        assert!(office_save_text_at(&docm, &backups, &[edit], &disk_stamp_of(&docm)).is_ok(), "docm 은 대소문자 무관하게 받는다");
    }

    #[test]
    fn office_paragraph_text_checks_stamp_and_part() {
        let tmp = tempfile::tempdir().unwrap();
        let target = tmp.path().join("a.docx");
        fs::write(&target, build_docx(DOCX_BODY)).unwrap();
        let edit = text_edit(&fs::read(&target).unwrap(), "word/document.xml", Word, 1, "");
        let stamp = disk_stamp_of(&target);
        let open = || File::open(&target).unwrap();
        let got = office_paragraph_text_from(open(), "a.docx", "word/document.xml", edit.at, &stamp).unwrap();
        assert_eq!(serde_json::to_value(&got).unwrap(), serde_json::json!({ "text": "second" }));
        assert_eq!(office_paragraph_text_from(open(), "a.docx", "word/document.xml", edit.at, "1:1").unwrap_err().code, ErrorCode::Conflict);
        let e = office_paragraph_text_from(open(), "a.docx", "word/document.xml", edit.at + 1, &stamp).unwrap_err();
        assert_eq!(e.message, text_office::office_text_stale("a.docx", "word/document.xml"));
        let e = office_paragraph_text_from(open(), "a.docx", "word/styles.xml", 0, &stamp).unwrap_err();
        assert_eq!(e.message, text_office::office_text_part_rejected("a.docx", "word/styles.xml"));
        assert_eq!(office_paragraph_text_from(open(), "a.xlsx", "word/document.xml", edit.at, &stamp).unwrap_err().code, ErrorCode::Io);
    }

    #[test]
    fn docx_and_pptx_read_stamp_only_worktree_files() {
        let tmp = tempfile::tempdir().unwrap();
        let docx = tmp.path().join("a.docx");
        fs::write(&docx, build_docx(DOCX_BODY)).unwrap();
        let view = docx_read_source(OfficeSource::Disk(File::open(&docx).unwrap()), "a.docx").unwrap();
        assert_eq!(view.file_stamp.as_deref(), Some(disk_stamp_of(&docx).as_str()));
        assert_eq!(serde_json::to_value(&view).unwrap()["fileStamp"], disk_stamp_of(&docx));
        assert_eq!(docx_read_source(OfficeSource::Commit(fs::read(&docx).unwrap()), "a.docx").unwrap().file_stamp, None);
        let pptx = tmp.path().join("a.pptx");
        fs::write(&pptx, build_pptx(&slide_xml(""))).unwrap();
        let view = pptx_read_source(OfficeSource::Disk(File::open(&pptx).unwrap()), "a.pptx").unwrap();
        assert_eq!(view.file_stamp.as_deref(), Some(disk_stamp_of(&pptx).as_str()));
        assert_eq!(pptx_read_source(OfficeSource::Commit(fs::read(&pptx).unwrap()), "a.pptx").unwrap().file_stamp, None);
    }
}
