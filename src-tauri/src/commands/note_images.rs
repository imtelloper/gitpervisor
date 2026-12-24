//! 메모 이미지 — `data_root/note-images/<uuid>.{png,jpg}` 파일 + 본문 토큰 `memo-img/<uuid>.png`
//! (DOCS/memo-todo-category-image-design.md §2.3·§3·§7.4). 2026-12-23 전에 붙인 것은 파일도 토큰도 `.avif` 고, 그대로 읽고 정리한다.
//!
//! **파일의 확장자는 토큰이 아니라 바이트가 정한다.** 토큰은 인코딩이 끝나기 전에 `.png` 로 본문에 들어가고 파일은 `.jpg` 로 끝날 수
//! 있다 — 그래서 어디서든 id 로 파일을 찾고(`note_image_file_name`), 토큰의 확장자를 경로로 믿지 않는다.
//!
//! **id 가 곧 경로다.** 소문자 하이픈 정규형 UUID 만 받는다 — 대소문자를 섞어 받으면 NTFS·APFS 에서는 같은 파일인데
//! 정리(§7.4)의 참조 대조는 다른 문자열로 봐서, 쓰이는 이미지를 보관함으로 옮긴다.
//!
//! 정리는 지우는 판단이 휴리스틱(원문 바이트의 UUID 스캔)이라 두 단계다: 안 쓰이는 파일은 `orphan/` 으로 옮기고,
//! 거기서 30일이 지난 것만 지운다. `note_image_get` 은 보관함에서 찾으면 본 폴더로 되돌린다.

use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Write as _};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use tauri::ipc::{Request, Response};
use tauri::{AppHandle, State};

use super::still_image::{still_to_jpeg, StillLane};
use crate::error::{ErrorCode, IpcError};
use crate::i18n::{text_files, text_git_net};
use crate::state::{self, AppState};

pub(super) const NOTE_IMAGES_DIR: &str = "note-images";
const ORPHAN_DIR: &str = "orphan";
/// 프런트가 받는 원본의 상한(memo-image-pipeline.ts)과 같다 — 투명이 있는 큰 그림은 PNG 로만 남아 원본만큼 클 수 있다.
const MAX_NOTE_IMAGE_BYTES: usize = 16 * 1024 * 1024;
/// 우리가 쓰는 확장자 전부. 여기 없는 이름은 찾지도 옮기지도 지우지도 않는다.
pub(super) const NOTE_IMAGE_EXTS: [&str; 3] = ["png", "jpg", "avif"];
const ORPHAN_TTL: Duration = Duration::from_secs(30 * 24 * 60 * 60);
const ID_HEADER: &str = "x-gpv-note-image-id";

/// `uuid` 는 중괄호·urn·하이픈 없는 꼴·대문자도 파싱한다 — 정규형으로 되돌린 문자열과 같을 때만 받는다.
fn is_canonical_note_image_id(id: &str) -> bool {
    uuid::Uuid::parse_str(id).is_ok_and(|u| u.hyphenated().to_string() == id)
}

fn checked_id(id: &str) -> Result<(), IpcError> {
    if is_canonical_note_image_id(id) {
        Ok(())
    } else {
        Err(IpcError::new(ErrorCode::Io, text_git_net::note_image_id_invalid(id)))
    }
}

/// `<정규형 uuid>.<아는 확장자>` 면 그 id. 정리가 옮기고 지우는 것은 이 이름뿐이다 — 다른 이름은 우리가 만든 파일이 아니다.
fn note_image_id_of(file_name: &str) -> Option<&str> {
    let (id, ext) = file_name.rsplit_once('.')?;
    (NOTE_IMAGE_EXTS.contains(&ext) && is_canonical_note_image_id(id)).then_some(id)
}

/// 이 id 의 파일 이름 — 본 폴더, 없으면 보관함.
pub(super) fn note_image_file_name(dir: &Path, id: &str) -> Option<String> {
    let names = NOTE_IMAGE_EXTS.map(|ext| format!("{id}.{ext}"));
    [dir.to_path_buf(), dir.join(ORPHAN_DIR)]
        .iter()
        .find_map(|d| names.iter().find(|n| d.join(n).is_file()))
        .cloned()
}

/// 새로 받는 형식은 둘뿐 — 앞머리 바이트로 가른다. 옛 AVIF 는 읽기만 하고 새로 쓰지 않는다.
fn new_note_image_ext(body: &[u8]) -> Option<&'static str> {
    match image::guess_format(body) {
        Ok(image::ImageFormat::Png) => Some("png"),
        Ok(image::ImageFormat::Jpeg) => Some("jpg"),
        _ => None,
    }
}

fn images_dir(app: &AppHandle) -> Result<PathBuf, IpcError> {
    state::data_root(app)
        .map(|d| d.join(NOTE_IMAGES_DIR))
        .ok_or_else(|| IpcError::new(ErrorCode::Io, text_git_net::data_folder_not_found()))
}

fn save_err(e: impl std::fmt::Display) -> IpcError {
    IpcError::new(ErrorCode::Io, text_git_net::data_save_failed(text_git_net::data_label_note_image(), e))
}

/// 본문은 PNG · JPEG 바이트(`request_body_bytes`), id 는 헤더 — `write_file_raw` 와 같은 방식.
#[tauri::command]
pub async fn note_image_put(app: AppHandle, state: State<'_, AppState>, request: Request<'_>) -> Result<(), IpcError> {
    let id = request
        .headers()
        .get(ID_HEADER)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    checked_id(&id)?;
    let Some(body) = super::raw_file::request_body_bytes(request.body()) else {
        return Err(IpcError::new(ErrorCode::Io, text_git_net::note_image_body_required()));
    };
    let dir = images_dir(&app)?;
    let image_id = id.clone();
    tokio::task::spawn_blocking(move || put_note_image_at(&dir, &id, &body))
        .await
        .map_err(|e| IpcError::new(ErrorCode::Io, text_files::raw_write_task_failed(e)))??;
    super::notes::refresh_memo_links_with_image(&app, state.inner(), &image_id);
    Ok(())
}

fn put_note_image_at(dir: &Path, id: &str, body: &[u8]) -> Result<(), IpcError> {
    checked_id(id)?;
    if body.len() > MAX_NOTE_IMAGE_BYTES {
        return Err(IpcError::new(ErrorCode::Io, text_git_net::note_image_too_large_16mb()));
    }
    let Some(ext) = new_note_image_ext(body) else {
        return Err(IpcError::new(ErrorCode::Io, text_git_net::note_image_not_png_or_jpeg()));
    };
    let exists = || IpcError::new(ErrorCode::AlreadyExists, text_git_net::note_image_exists(id));
    // 확장자가 다르거나 보관함에 있어도 같은 id 는 재사용이다 — 두 벌이 되면 어느 쪽이 보일지 알 수 없다.
    if note_image_file_name(dir, id).is_some() {
        return Err(exists());
    }
    fs::create_dir_all(dir).map_err(save_err)?;
    let target = dir.join(format!("{id}.{ext}"));
    // tmp+rename 이 아니라 create_new 로 최종 경로에 직접 — rename 은 대상을 덮어 "같은 id 재사용 금지"를 못 지킨다.
    // 쓰다 죽어 잘린 파일은 "이미지 없음"으로 보일 뿐이다.
    let mut f = match OpenOptions::new().write(true).create_new(true).open(&target) {
        Ok(f) => f,
        Err(e) if e.kind() == ErrorKind::AlreadyExists => return Err(exists()),
        Err(e) => return Err(save_err(e)),
    };
    let written = f.write_all(body).and_then(|()| f.sync_all());
    drop(f);
    if let Err(e) = written {
        // 여기까지 왔으면 이 파일은 방금 우리가 만든 것이다(create_new) — 지워도 남의 것을 지우지 않는다.
        if let Err(re) = fs::remove_file(&target) {
            log::warn!("[note-images] failed to remove partial file {}: {re}", target.display());
        }
        return Err(save_err(e));
    }
    Ok(())
}

/// 원시 바이트 응답(`read_file_raw` 방식). 본 폴더에 없으면 보관함에서 되돌린 뒤 돌려준다.
///
/// `avif_as_jpeg` = AVIF 를 못 그리는 웹뷰(배포판 WebKitGTK)가 다시 부를 때 — 옛 `.avif` 만 사용자의 FFmpeg 로 JPEG 로 바꿔 준다.
#[tauri::command]
pub async fn note_image_get(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    avif_as_jpeg: Option<bool>,
) -> Result<Response, IpcError> {
    let dir = images_dir(&app)?;
    let read_failed = |e: tokio::task::JoinError| IpcError::new(ErrorCode::Io, text_files::file_read_failed(e));
    let path = tokio::task::spawn_blocking(move || locate_note_image(&dir, &id)).await.map_err(read_failed)??;
    if avif_as_jpeg == Some(true) && path.extension().is_some_and(|e| e == "avif") {
        let find = || super::video::find_ffmpeg(&app, state.inner());
        return still_to_jpeg(find, &path, 4096, 2, StillLane::View).await.map(Response::new);
    }
    tokio::task::spawn_blocking(move || fs::read(&path).map_err(|e| (path, e)))
        .await
        .map_err(read_failed)?
        .map(Response::new)
        .map_err(|(path, e)| IpcError::new(ErrorCode::Io, text_files::file_read_failed(format!("{}: {e}", path.display()))))
}

/// 읽을 파일의 경로. 보관함에 있으면 본 폴더로 되돌린다.
fn locate_note_image(dir: &Path, id: &str) -> Result<PathBuf, IpcError> {
    checked_id(id)?;
    let name = note_image_file_name(dir, id)
        .ok_or_else(|| IpcError::new(ErrorCode::NotFound, text_git_net::note_image_not_found(id)))?;
    let main = dir.join(&name);
    if main.is_file() {
        return Ok(main);
    }
    let orphan = dir.join(ORPHAN_DIR).join(&name);
    match fs::rename(&orphan, &main) {
        Ok(()) => Ok(main),
        Err(e) => {
            // 되돌리지 못해도 보여 주는 건 된다 — 다음 정리 때까지는 보관함에 남는다.
            log::warn!("[note-images] failed to restore {} from orphan: {e}", orphan.display());
            Ok(orphan)
        }
    }
}

/// 원문 바이트에서 소문자 정규형 UUID 꼴 문자열 전부. 토큰 정규식이 아니라 UUID 로 본다 — 반쯤 지워진 토큰
/// (`memo-img/<uuid>.av`)도 참조로 쳐야 한다(넓게 잡는 쪽이 안전하다).
fn uuids_in(bytes: &[u8]) -> HashSet<String> {
    const LEN: usize = 36;
    let uuid_at = |w: &[u8]| {
        w.iter().enumerate().all(|(i, &b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_digit() || (b'a'..=b'f').contains(&b),
        })
    };
    bytes
        .windows(LEN)
        .filter(|w| uuid_at(w))
        .map(|w| String::from_utf8_lossy(w).into_owned())
        .collect()
}

/// 본 폴더에서 보관함으로 옮길 파일 이름. `note_image_id_of` 가 모르는 이름은 절대 내놓지 않는다.
fn orphan_note_images(file_names: &[String], referenced: &HashSet<String>) -> Vec<String> {
    file_names
        .iter()
        .filter(|n| note_image_id_of(n).is_some_and(|id| !referenced.contains(id)))
        .cloned()
        .collect()
}

/// 미래 시각(시계가 되돌아감)은 만료가 아니다.
fn orphan_expired(modified: SystemTime, now: SystemTime) -> bool {
    now.duration_since(modified).is_ok_and(|age| age > ORPHAN_TTL)
}

fn file_names_in(dir: &Path) -> Result<Vec<String>, std::io::Error> {
    let mut names = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_type()?.is_file() {
            // 비 UTF-8 이름은 우리가 만든 파일이 아니다 — 건드리지 않는다.
            if let Ok(n) = entry.file_name().into_string() {
                names.push(n);
            }
        }
    }
    Ok(names)
}

/// 앱 시작 뒤 별도 스레드에서 한 번. 실패는 로그로만 남긴다 — 정리가 안 되는 건 디스크를 조금 더 쓸 뿐이다.
pub fn sweep_note_images(app: &AppHandle) {
    let Some(root) = state::data_root(app) else {
        log::warn!("[note-images] sweep skipped: data folder not found");
        return;
    };
    sweep_note_images_at(&root, SystemTime::now());
}

fn sweep_note_images_at(root: &Path, now: SystemTime) {
    let notes_path = root.join(state::NOTES_FILE);
    let notes = match fs::read(&notes_path) {
        Ok(b) => b,
        Err(e) if e.kind() == ErrorKind::NotFound => return, // 메모가 없다 = 참조를 모른다 — 아무것도 하지 않는다
        Err(e) => {
            log::warn!("[note-images] sweep skipped: cannot read {}: {e}", notes_path.display());
            return;
        }
    };
    // 파싱 결과가 아니라 원문을 본다: 손상된 notes.json 은 state::load_json_at 이 `with_extension("corrupt")` 로
    // 옮기고 빈 목록으로 부팅한다 — 그 뒤 메모 하나만 써도 새 notes.json 이 "정상"으로 보여, 격리본만 믿던 이미지를 지운다.
    let corrupt_path = notes_path.with_extension("corrupt");
    let corrupt = match fs::read(&corrupt_path) {
        Ok(b) => b,
        Err(e) if e.kind() == ErrorKind::NotFound => Vec::new(),
        Err(e) => {
            log::warn!("[note-images] sweep skipped: cannot read {}: {e}", corrupt_path.display());
            return;
        }
    };
    let mut referenced = uuids_in(&notes);
    referenced.extend(uuids_in(&corrupt));
    // 작업 설명(프로젝트 화면)도 같은 편집기로 이미지를 붙인다 — 여기를 안 보면 설명에만 쓰인 이미지가 고아로 옮겨져 30일 뒤 지워진다.
    // 휴지통으로 옮긴 프로젝트도 본다(손으로 되돌릴 수 있는 파일이다). 하나라도 못 읽으면 참조를 모르는 것이므로 정리를 건너뛴다.
    for pm_sub in ["projects", "trash"] {
        let pm_dir = root.join("pm").join(pm_sub);
        let pm_names = match file_names_in(&pm_dir) {
            Ok(n) => n,
            Err(e) if e.kind() == ErrorKind::NotFound => continue,
            Err(e) => {
                log::warn!("[note-images] sweep skipped: cannot list {}: {e}", pm_dir.display());
                return;
            }
        };
        for name in pm_names.iter().filter(|n| n.ends_with(".json")) {
            match fs::read(pm_dir.join(name)) {
                Ok(b) => referenced.extend(uuids_in(&b)),
                Err(e) => {
                    log::warn!("[note-images] sweep skipped: cannot read {}: {e}", pm_dir.join(name).display());
                    return;
                }
            }
        }
    }

    let dir = root.join(NOTE_IMAGES_DIR);
    let names = match file_names_in(&dir) {
        Ok(n) => n,
        Err(e) if e.kind() == ErrorKind::NotFound => return,
        Err(e) => {
            log::warn!("[note-images] sweep skipped: cannot list {}: {e}", dir.display());
            return;
        }
    };
    let orphan_dir = dir.join(ORPHAN_DIR);
    let moving = orphan_note_images(&names, &referenced);
    let mut moved = HashSet::new();
    if !moving.is_empty() {
        if let Err(e) = fs::create_dir_all(&orphan_dir) {
            log::warn!("[note-images] cannot create {}: {e}", orphan_dir.display());
            return;
        }
    }
    for name in moving {
        let to = orphan_dir.join(&name);
        if let Err(e) = fs::rename(dir.join(&name), &to) {
            log::warn!("[note-images] failed to move {name} to orphan: {e}");
            continue;
        }
        // 만료는 "보관함에 들어온 때"부터 센다 — 원본 생성 시각이면 오래된 이미지가 옮겨지자마자 지워진다.
        if let Err(e) = File::options().write(true).open(&to).and_then(|f| f.set_modified(now)) {
            log::warn!("[note-images] failed to touch {}: {e}", to.display());
        }
        moved.insert(name);
    }

    let orphans = match file_names_in(&orphan_dir) {
        Ok(n) => n,
        Err(e) if e.kind() == ErrorKind::NotFound => return,
        Err(e) => {
            log::warn!("[note-images] cannot list {}: {e}", orphan_dir.display());
            return;
        }
    };
    for name in orphans {
        // 방금 옮긴 것은 시각 갱신이 실패했어도 이번 회차에 지우지 않는다.
        if note_image_id_of(&name).is_none() || moved.contains(&name) {
            continue;
        }
        let path = orphan_dir.join(&name);
        match fs::metadata(&path).and_then(|m| m.modified()) {
            Ok(m) if orphan_expired(m, now) => {
                if let Err(e) = fs::remove_file(&path) {
                    log::warn!("[note-images] failed to delete expired {}: {e}", path.display());
                }
            }
            Ok(_) => {}
            Err(e) => log::warn!("[note-images] cannot read mtime of {}: {e}", path.display()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "0f8fad5b-d9cb-469f-a165-70867728950e";
    const B: &str = "7c9e6679-7425-40de-944b-e07fc1f90ae7";
    const C: &str = "16fd2706-8baf-433b-82eb-8c7fada847da";
    const D: &str = "886313e1-3b8a-5372-9b90-0c9aee199e5d";

    fn avif() -> Vec<u8> {
        let mut v = vec![0, 0, 0, 0x1c];
        v.extend_from_slice(b"ftypavif\0\0\0\0avifmif1miaf");
        v.extend_from_slice(b"rest-of-file");
        v
    }

    fn png() -> Vec<u8> {
        b"\x89PNG\r\n\x1a\nrest-of-file".to_vec()
    }

    fn jpg() -> Vec<u8> {
        b"\xff\xd8\xff\xe0rest-of-file".to_vec()
    }

    #[test]
    fn note_image_id_rejects_non_canonical_forms() {
        assert!(is_canonical_note_image_id(A));
        let bads: Vec<String> = vec![
            "".into(),
            "..".into(),
            "../x".into(),
            "a/b".into(),
            "a\\b".into(),
            A.to_uppercase(),
            format!("{{{A}}}"),
            format!("urn:uuid:{A}"),
            A.replace('-', ""),
            A[..35].into(),
            format!("{A}0"),
            format!(" {A}"),
            format!("{A}/../x"),
            format!("../{A}"),
        ];
        for bad in &bads {
            assert!(!is_canonical_note_image_id(bad), "accepted {bad:?}");
        }
    }

    #[test]
    fn note_image_uuids_in_scans_raw_bytes_and_half_deleted_tokens() {
        let text = format!(r#"{{"p":[{{"text":"![x](memo-img/{A}.avif#w=320) memo-img/{B}.av {}"}}]}}"#, C.to_uppercase());
        let got = uuids_in(text.as_bytes());
        assert!(got.contains(A) && got.contains(B));
        assert_eq!(got.len(), 2, "uppercase is not a reference form: {got:?}");
        assert!(uuids_in(b"\xff\xfe garbage").is_empty());
    }

    #[test]
    fn note_image_orphans_exclude_referenced_corrupt_only_and_foreign_names() {
        let notes = format!("memo-img/{A}.avif");
        let corrupt = format!("broken json ... {B}");
        let mut referenced = uuids_in(notes.as_bytes());
        referenced.extend(uuids_in(corrupt.as_bytes()));
        let files = vec![
            format!("{A}.avif"),
            format!("{B}.avif"),
            format!("{C}.avif"),
            format!("{A}.jpg"),
            format!("{B}.png"),
            format!("{C}.jpg"),
            format!("{D}.png"),
            format!("{}.avif", D.to_uppercase()),
            "notes.avif".to_string(),
            format!("{D}.avif.tmp"),
            format!("{D}.jpg.bak"),
            format!("../{D}.avif"),
            // 우리가 만들지 않는 확장자 · 대문자 확장자 · 확장자 없음
            format!("{D}.jpeg"),
            format!("{D}.gif"),
            format!("{D}.webp"),
            format!("{D}.PNG"),
            format!("{D}."),
            D.to_string(),
        ];
        assert_eq!(
            orphan_note_images(&files, &referenced),
            vec![format!("{C}.avif"), format!("{C}.jpg"), format!("{D}.png")],
            "참조된 id 는 확장자가 토큰과 달라도 남는다"
        );
    }

    #[test]
    fn note_image_orphan_expiry_is_30_days_from_now() {
        let now = SystemTime::now();
        let day = Duration::from_secs(86_400);
        assert!(!orphan_expired(now - day * 29, now));
        assert!(orphan_expired(now - day * 31, now));
        assert!(!orphan_expired(now + day, now), "future mtime is not expired");
    }

    #[test]
    fn note_image_put_names_the_file_by_its_bytes_and_never_reuses_an_id() {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path().join(NOTE_IMAGES_DIR);
        put_note_image_at(&dir, A, &png()).unwrap();
        put_note_image_at(&dir, B, &jpg()).unwrap();
        assert_eq!(fs::read(dir.join(format!("{A}.png"))).unwrap(), png());
        assert_eq!(fs::read(dir.join(format!("{B}.jpg"))).unwrap(), jpg());
        assert_eq!(put_note_image_at(&dir, A, b"other").unwrap_err().code, ErrorCode::Io);
        for again in [png(), jpg()] {
            assert_eq!(put_note_image_at(&dir, A, &again).unwrap_err().code, ErrorCode::AlreadyExists);
        }
        assert_eq!(fs::read(dir.join(format!("{A}.png"))).unwrap(), png(), "existing file untouched");
        assert!(!dir.join(format!("{A}.jpg")).exists(), "no second file for the same id");

        // 아는 형식이 아니면 쓰지 않는다 — 옛 형식(AVIF)도 새로는 받지 않는다.
        let fakes: [&[u8]; 6] = [b"", b"\x89PNG", b"GIF89a....", b"RIFF\0\0\0\0WEBPVP8 ", b"<svg xmlns=...", &avif()];
        for fake in fakes {
            assert!(put_note_image_at(&dir, C, fake).is_err(), "accepted {fake:?}");
        }
        let mut huge = png();
        huge.resize(MAX_NOTE_IMAGE_BYTES + 1, 0);
        assert!(put_note_image_at(&dir, C, &huge).is_err());
        assert!(put_note_image_at(&dir, "../escape", &png()).is_err());
        assert_eq!(note_image_file_name(&dir, C), None);

        // 옛 `.avif` · 보관함에 있는 id 도 재사용이다.
        fs::write(dir.join(format!("{C}.avif")), avif()).unwrap();
        fs::create_dir_all(dir.join(ORPHAN_DIR)).unwrap();
        fs::write(dir.join(ORPHAN_DIR).join(format!("{D}.avif")), avif()).unwrap();
        for id in [C, D] {
            assert_eq!(put_note_image_at(&dir, id, &png()).unwrap_err().code, ErrorCode::AlreadyExists);
        }
    }

    #[test]
    fn note_image_locate_finds_every_extension_and_restores_from_orphan() {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path().join(NOTE_IMAGES_DIR);
        fs::create_dir_all(dir.join(ORPHAN_DIR)).unwrap();
        for (id, ext, bytes) in [(A, "avif", avif()), (B, "jpg", jpg()), (C, "png", png())] {
            let name = format!("{id}.{ext}");
            fs::write(dir.join(ORPHAN_DIR).join(&name), &bytes).unwrap();
            for _ in 0..2 {
                assert_eq!(locate_note_image(&dir, id).unwrap(), dir.join(&name), "orphan → main, then main");
                assert_eq!(fs::read(dir.join(&name)).unwrap(), bytes);
            }
            assert!(!dir.join(ORPHAN_DIR).join(&name).exists());
        }

        // 아는 확장자가 아니면 그 id 의 이미지가 아니다.
        fs::write(dir.join(format!("{D}.gif")), b"GIF89a").unwrap();
        let e = locate_note_image(&dir, D).unwrap_err();
        assert_eq!(e.code, ErrorCode::NotFound);
        assert!(e.message.contains(D), "{}", e.message);
        assert!(locate_note_image(&dir, &A.to_uppercase()).is_err());
        assert!(locate_note_image(&dir, "../notes").is_err());
    }

    /// 옛 이름과 새 이름이 섞인 폴더 — 토큰의 확장자가 파일과 달라도(`.png` 토큰 + `.jpg` 파일) 쓰이는 그림은 남고,
    /// 안 쓰이는 것은 확장자와 상관없이 보관함으로 갔다가 30일 뒤에만 지워진다.
    #[test]
    fn note_image_sweep_treats_old_and_new_extensions_alike() {
        const E: &str = "9b2c1d3e-4f5a-4b6c-8d7e-0f1a2b3c4d5e";
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        let dir = root.join(NOTE_IMAGES_DIR);
        let orphan = dir.join(ORPHAN_DIR);
        fs::create_dir_all(&orphan).unwrap();
        let used = [format!("{A}.avif"), format!("{B}.jpg"), format!("{C}.png")];
        let unused = [format!("{D}.png"), format!("{E}.jpg")];
        for n in used.iter().chain(&unused) {
            fs::write(dir.join(n), b"x").unwrap();
        }
        let foreign = [format!("{D}.jpeg"), "photo.png".to_string(), format!("{E}.png.tmp")];
        for n in &foreign {
            fs::write(dir.join(n), b"x").unwrap();
            fs::write(orphan.join(n), b"x").unwrap();
        }
        fs::write(root.join(state::NOTES_FILE), format!("memo-img/{A}.avif#w=80 memo-img/{B}.png memo-img/{C}.png")).unwrap();

        let now = SystemTime::now();
        sweep_note_images_at(root, now);
        assert!(used.iter().all(|n| dir.join(n).exists()));
        assert!(unused.iter().all(|n| !dir.join(n).exists() && orphan.join(n).exists()), "moved, not deleted");

        sweep_note_images_at(root, now + Duration::from_secs(29 * 86_400));
        assert!(unused.iter().all(|n| orphan.join(n).exists()), "kept until the TTL");
        sweep_note_images_at(root, now + Duration::from_secs(31 * 86_400));
        assert!(unused.iter().all(|n| !orphan.join(n).exists()), "expired");
        assert!(used.iter().all(|n| dir.join(n).exists()));
        assert!(foreign.iter().all(|n| dir.join(n).exists() && orphan.join(n).exists()), "foreign names are never touched");
    }

    #[test]
    fn note_image_sweep_moves_unreferenced_and_deletes_only_expired_orphans() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        let dir = root.join(NOTE_IMAGES_DIR);
        let orphan = dir.join(ORPHAN_DIR);
        fs::create_dir_all(&orphan).unwrap();
        for id in [A, B, C] {
            fs::write(dir.join(format!("{id}.avif")), avif()).unwrap();
        }
        let upper = format!("{}.avif", D.to_uppercase());
        fs::write(dir.join(&upper), avif()).unwrap();
        let now = SystemTime::now();
        let old = now - Duration::from_secs(40 * 86_400);
        // C 는 오래전에 만들어졌다 — 옮겨진 회차에 바로 지워지면 안 된다.
        File::options().write(true).open(dir.join(format!("{C}.avif"))).unwrap().set_modified(old).unwrap();
        fs::write(orphan.join(format!("{D}.avif")), avif()).unwrap();
        File::options().write(true).open(orphan.join(format!("{D}.avif"))).unwrap().set_modified(old).unwrap();
        fs::write(orphan.join("keep.txt"), b"x").unwrap();
        File::options().write(true).open(orphan.join("keep.txt")).unwrap().set_modified(old).unwrap();

        // notes.json 이 없으면 아무것도 하지 않는다.
        sweep_note_images_at(root, now);
        assert!(dir.join(format!("{C}.avif")).exists());
        assert!(orphan.join(format!("{D}.avif")).exists());

        fs::write(root.join(state::NOTES_FILE), format!("memo-img/{A}.avif")).unwrap();
        fs::write(root.join("notes.corrupt"), format!("memo-img/{B}.avif")).unwrap();
        sweep_note_images_at(root, now);
        assert!(dir.join(format!("{A}.avif")).exists());
        assert!(dir.join(format!("{B}.avif")).exists(), "referenced only by the quarantined copy");
        assert!(dir.join(&upper).exists(), "non-canonical names are never touched");
        assert!(!dir.join(format!("{C}.avif")).exists());
        let moved = orphan.join(format!("{C}.avif"));
        assert!(moved.exists(), "moved, not deleted, even though it was old");
        assert!(!orphan_expired(fs::metadata(&moved).unwrap().modified().unwrap(), now));
        assert!(!orphan.join(format!("{D}.avif")).exists(), "expired orphan deleted");
        assert!(orphan.join("keep.txt").exists(), "foreign files in orphan are kept");
    }

    #[test]
    fn note_image_sweep_keeps_images_referenced_by_pm_task_descriptions() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        let dir = root.join(NOTE_IMAGES_DIR);
        fs::create_dir_all(&dir).unwrap();
        for id in [A, B, C] {
            fs::write(dir.join(format!("{id}.avif")), avif()).unwrap();
        }
        fs::write(root.join(state::NOTES_FILE), "{}").unwrap();
        fs::create_dir_all(root.join("pm/projects")).unwrap();
        fs::create_dir_all(root.join("pm/trash")).unwrap();
        fs::write(root.join("pm/projects/p1.json"), format!(r#"{{"tasks":[{{"description":"![](memo-img/{A}.avif)"}}]}}"#)).unwrap();
        fs::write(root.join("pm/trash/p2-20261203.json"), format!("memo-img/{B}.avif")).unwrap();

        sweep_note_images_at(root, SystemTime::now());
        assert!(dir.join(format!("{A}.avif")).exists(), "referenced by a task description");
        assert!(dir.join(format!("{B}.avif")).exists(), "referenced by a trashed project");
        assert!(!dir.join(format!("{C}.avif")).exists(), "unreferenced image still moves to orphan");
    }
}
