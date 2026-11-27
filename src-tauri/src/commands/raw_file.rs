//! 큰 바이너리 파일의 raw IPC 읽기·원자적 쓰기 — PDF 뷰어/편집기(DOCS/pdf-viewer-editor-design.md §9).
//!
//! `read_file_base64`(25MB)·`write_file_bytes`(64MB)는 base64 문자열을 오가므로 사본이 두 벌 생기고
//! 상한이 낮다. 여기는 `ipc::Response`(응답)와 `InvokeBody::Raw`(요청 본문)로 바이트를 그대로 넘긴다.
//!
//! 쓰기는 **같은 폴더의 임시 파일에 다 쓰고 fsync 한 뒤 rename** 한다. `tokio::fs::write` 직행은
//! 쓰는 도중 죽거나 디스크가 차면 원본이 반쯤 잘린 채 남는다 — 사용자 문서(PDF)에서는 그게 곧 손실이다.
//!
//! `append` 모드는 PDF 증분 업데이트 전용이다. 증분의 xref 오프셋과 `/Prev` 는 **호출자가 읽은
//! 바이트 길이 기준의 절대값**이라, 다른 내용 뒤에 붙으면 파일이 조용히 깨진다. 그래서 stamp 와
//! 길이 둘 다 필수이고, 복사 직후에 한 번 더 대조한다(검사와 복사 사이에 파일이 바뀌는 창을 닫는다).

use std::fs::{self, File, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine as _;
use tauri::ipc::{InvokeBody, Request, Response};
use tauri::State;

use super::diff::stamp_of;
use super::projects::project_path;
use super::tree::resolve_in_repo;
use crate::error::{ErrorCode, IpcError};
use crate::i18n::text_files;
use crate::state::AppState;

/// raw IPC 상한. base64 경로와 달리 문자열 사본이 없지만, 프론트에서 pdf.js 워커 사본과
/// pdf-lib 파싱 그래프가 붙는다(설계 §14). ponytail: 추정치 — S0-3 실측 뒤 조정.
const MAX_RAW_BYTES: u64 = 256 * 1024 * 1024;

fn too_large() -> IpcError {
    IpcError::new(ErrorCode::Io, text_files::raw_file_too_large_256mb())
}

static IPC_JSON_BYTES_WARNED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// 요청 본문의 바이트 — **raw 본문을 받는 커맨드는 전부 이 길로 꺼낸다**(`raw_body_goes_through_request_body_bytes`).
///
/// Tauri 는 창에서 커스텀 프로토콜 IPC(fetch `ipc.localhost`)가 한 번이라도 실패하면 그 창이 살아 있는 내내
/// `postMessage` 로 굳고(`scripts/ipc-protocol.js` 의 `customProtocolIpcFailed`), 그 경로는 `Uint8Array` 를 JSON 숫자
/// 배열로 보낸다(`process-ipc-message-fn.js`) — `InvokeBody::Raw` 만 받으면 그 창의 바이트 업로드가 재시작 전까지
/// 전부 실패한다(2026-11-27 "note_image_put: 이미지 바이트(raw 본문)가 필요합니다", DOCS/TROUBLESHOOTING.md).
/// 0..=255 정수만으로 된 배열만 바이트로 받고, 그 밖의 JSON 은 None.
pub(crate) fn request_body_bytes(body: &InvokeBody) -> Option<Vec<u8>> {
    match body {
        InvokeBody::Raw(bytes) => Some(bytes.clone()),
        InvokeBody::Json(serde_json::Value::Array(items)) => {
            let bytes = items
                .iter()
                .map(|v| v.as_u64().and_then(|n| u8::try_from(n).ok()))
                .collect::<Option<Vec<u8>>>()?;
            if !IPC_JSON_BYTES_WARNED.swap(true, std::sync::atomic::Ordering::Relaxed) {
                log::warn!(
                    "[ipc] raw body arrived as a JSON number array ({} bytes) — this window fell back to postMessage IPC \
                     (custom protocol fetch failed once; see the [ipc-fallback] line from the webview)",
                    bytes.len()
                );
            }
            Some(bytes)
        }
        InvokeBody::Json(_) => None,
    }
}

/// 읽기 전 메타의 stamp. 파일이 아니거나 메타를 못 읽으면 None.
#[tauri::command]
pub async fn file_stamp(
    state: State<'_, AppState>,
    project_id: String,
    rel_path: String,
) -> Result<Option<String>, IpcError> {
    let repo = project_path(&state, &project_id)?;
    let target = resolve_in_repo(&repo, &rel_path)?;
    Ok(tokio::fs::metadata(&target)
        .await
        .ok()
        .filter(|m| m.is_file())
        .as_ref()
        .and_then(stamp_of))
}

/// 워크트리 파일을 raw 바이트로. 크기를 먼저 보고 읽는다(`read_file_base64` 와 같은 순서).
#[tauri::command]
pub async fn read_file_raw(
    state: State<'_, AppState>,
    project_id: String,
    rel_path: String,
) -> Result<Response, IpcError> {
    let repo = project_path(&state, &project_id)?;
    let target = resolve_in_repo(&repo, &rel_path)?;
    let meta = tokio::fs::metadata(&target)
        .await
        .map_err(|_| IpcError::new(ErrorCode::NotFound, text_files::file_not_found()))?;
    if !meta.is_file() {
        return Err(IpcError::new(ErrorCode::Io, text_files::not_a_file()));
    }
    if meta.len() > MAX_RAW_BYTES {
        return Err(too_large());
    }
    let bytes = tokio::fs::read(&target)
        .await
        .map_err(|e| IpcError::new(ErrorCode::Io, text_files::file_read_failed(e)))?;
    if bytes.len() as u64 > MAX_RAW_BYTES {
        return Err(too_large()); // 메타 이후 커진 경우의 백스톱
    }
    Ok(Response::new(bytes))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RawWriteMode {
    Append,
    Replace,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct RawWriteArgs {
    pub project_id: String,
    pub rel_path: String,
    pub mode: RawWriteMode,
    pub expected_stamp: Option<String>,
    pub base_len: Option<u64>,
    pub overwrite: bool,
}

/// 헤더 → 인자. 헤더 값은 ASCII 만 허용되므로 한글 경로는 `x-gpv-path-b64`(UTF-8 base64)로 받는다.
pub(crate) fn parse_write_headers(h: &tauri::http::HeaderMap) -> Result<RawWriteArgs, IpcError> {
    let bad = |m: &str| IpcError::new(ErrorCode::Io, format!("write_file_raw: {m}"));
    let get = |k: &str| h.get(k).and_then(|v| v.to_str().ok()).map(str::to_owned);
    let project_id = get("x-gpv-project").ok_or_else(|| bad(text_files::raw_header_project_missing()))?;
    let rel_path = get("x-gpv-path-b64")
        .ok_or_else(|| bad(text_files::raw_header_path_missing()))
        .and_then(|b| B64.decode(b).map_err(|_| bad(text_files::raw_header_path_base64_invalid())))
        .and_then(|v| String::from_utf8(v).map_err(|_| bad(text_files::raw_header_path_not_utf8())))?;
    let mode = match get("x-gpv-mode").as_deref() {
        Some("append") => RawWriteMode::Append,
        Some("replace") => RawWriteMode::Replace,
        _ => return Err(bad(text_files::raw_header_mode_invalid())),
    };
    let expected_stamp = get("x-gpv-expected-stamp").filter(|s| !s.is_empty());
    let base_len = match get("x-gpv-base-len") {
        Some(s) => Some(s.parse::<u64>().map_err(|_| bad(text_files::raw_header_base_len_not_number()))?),
        None => None,
    };
    let overwrite = get("x-gpv-overwrite").as_deref() == Some("1");
    if mode == RawWriteMode::Append && (expected_stamp.is_none() || base_len.is_none()) {
        return Err(bad(text_files::raw_header_append_needs_stamp_and_len()));
    }
    Ok(RawWriteArgs { project_id, rel_path, mode, expected_stamp, base_len, overwrite })
}

/// 원자적 raw 쓰기. 본문은 `InvokeBody::Raw` 여야 한다. 성공하면 쓴 직후의 새 stamp.
#[tauri::command]
pub async fn write_file_raw(
    state: State<'_, AppState>,
    request: Request<'_>,
) -> Result<Option<String>, IpcError> {
    let args = parse_write_headers(request.headers())?;
    let Some(body) = request_body_bytes(request.body()) else {
        return Err(IpcError::new(ErrorCode::Io, text_files::raw_body_required()));
    };
    if body.len() as u64 > MAX_RAW_BYTES {
        return Err(too_large());
    }
    let repo = project_path(&state, &args.project_id)?;
    let target = resolve_in_repo(&repo, &args.rel_path)?;
    tokio::task::spawn_blocking(move || write_raw_at(&target, &body, &args))
        .await
        .map_err(|e| IpcError::new(ErrorCode::Io, text_files::raw_write_task_failed(e)))?
}

fn conflict() -> IpcError {
    IpcError::new(ErrorCode::Conflict, text_files::file_changed_externally_since_edit())
}

fn io_err(e: std::io::Error) -> IpcError {
    // Windows: 32 = 공유 위반(다른 프로그램이 열고 있음). rename 이 여기서 가장 흔히 막힌다.
    if cfg!(windows) && e.raw_os_error() == Some(32) {
        return IpcError::new(ErrorCode::Io, text_files::file_locked_by_other_program());
    }
    IpcError::new(ErrorCode::Io, text_files::file_save_failed(e))
}

fn tmp_path(target: &Path) -> PathBuf {
    let name = target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    target.with_file_name(format!(".{name}.gpv-tmp-{}", uuid::Uuid::new_v4().simple()))
}

/// 동기 코어 — 단위 테스트가 `State` 없이 부른다.
pub(crate) fn write_raw_at(target: &Path, body: &[u8], a: &RawWriteArgs) -> Result<Option<String>, IpcError> {
    let meta = fs::symlink_metadata(target).ok();
    if let Some(m) = &meta {
        if m.file_type().is_symlink() {
            return Err(IpcError::new(ErrorCode::Io, text_files::cannot_write_symlink()));
        }
        if m.is_dir() {
            return Err(IpcError::new(ErrorCode::Io, text_files::cannot_write_directory()));
        }
    }
    // 대조 규칙: append 는 stamp(가능하면)·길이 **둘 다** 필수, replace 는 stamp 를 줬을 때만.
    let matches = |m: &fs::Metadata| -> bool {
        let stamp_ok = match (a.expected_stamp.as_deref(), stamp_of(m)) {
            (Some(want), Some(now)) => want == now,
            _ => true, // mtime 을 못 얻는 파일시스템 — 길이 대조에 맡긴다
        };
        stamp_ok && a.base_len.is_none_or(|len| m.len() == len)
    };
    match a.mode {
        RawWriteMode::Append => {
            let m = meta.as_ref().ok_or_else(|| IpcError::new(ErrorCode::NotFound, text_files::raw_target_file_missing()))?;
            if !matches(m) {
                return Err(conflict());
            }
        }
        RawWriteMode::Replace => match &meta {
            Some(_) if !a.overwrite => {
                return Err(IpcError::new(ErrorCode::AlreadyExists, text_files::file_same_name_exists()))
            }
            Some(m) if a.expected_stamp.is_some() && !matches(m) => return Err(conflict()),
            _ => {}
        },
    }

    let tmp = tmp_path(target);
    let run = || -> Result<(), IpcError> {
        let mut f = match a.mode {
            RawWriteMode::Append => {
                fs::copy(target, &tmp).map_err(io_err)?;
                // 검사와 복사 사이에 바뀌었는지 — 복사본 길이와 원본 메타를 한 번 더 본다.
                let copied = fs::metadata(&tmp).map_err(io_err)?.len();
                let now = fs::symlink_metadata(target).map_err(io_err)?;
                if Some(copied) != a.base_len || !matches(&now) {
                    return Err(conflict());
                }
                OpenOptions::new().append(true).open(&tmp).map_err(io_err)?
            }
            RawWriteMode::Replace => File::create(&tmp).map_err(io_err)?,
        };
        f.write_all(body).map_err(io_err)?;
        f.sync_all().map_err(io_err)?;
        drop(f);
        fs::rename(&tmp, target).map_err(io_err)
    };
    if let Err(e) = run() {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(fs::metadata(target).ok().as_ref().and_then(stamp_of))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tauri::http::{HeaderMap, HeaderValue};

    fn args(mode: RawWriteMode, stamp: Option<String>, base_len: Option<u64>, overwrite: bool) -> RawWriteArgs {
        RawWriteArgs { project_id: "p".into(), rel_path: "a.pdf".into(), mode, expected_stamp: stamp, base_len, overwrite }
    }
    fn tmp_leftovers(dir: &Path) -> usize {
        fs::read_dir(dir).unwrap().filter(|e| e.as_ref().unwrap().file_name().to_string_lossy().contains(".gpv-tmp-")).count()
    }

    #[test]
    fn append_writes_original_then_body() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("a.pdf");
        fs::write(&p, b"%PDF-orig").unwrap();
        let st = stamp_of(&fs::metadata(&p).unwrap());
        let new = write_raw_at(&p, b"+inc", &args(RawWriteMode::Append, st, Some(9), false)).unwrap();
        assert_eq!(fs::read(&p).unwrap(), b"%PDF-orig+inc");
        assert!(new.is_some());
        assert_eq!(tmp_leftovers(d.path()), 0);
    }

    #[test]
    fn append_rejects_length_mismatch_and_leaves_file_untouched() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("a.pdf");
        fs::write(&p, b"%PDF-orig").unwrap();
        let st = stamp_of(&fs::metadata(&p).unwrap());
        let e = write_raw_at(&p, b"+inc", &args(RawWriteMode::Append, st, Some(8), false)).unwrap_err();
        assert_eq!(e.code, ErrorCode::Conflict);
        assert_eq!(fs::read(&p).unwrap(), b"%PDF-orig");
        assert_eq!(tmp_leftovers(d.path()), 0);
    }

    #[test]
    fn append_rejects_stamp_mismatch() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("a.pdf");
        fs::write(&p, b"%PDF-orig").unwrap();
        let e = write_raw_at(&p, b"+inc", &args(RawWriteMode::Append, Some("1:9".into()), Some(9), false)).unwrap_err();
        assert_eq!(e.code, ErrorCode::Conflict);
        assert_eq!(fs::read(&p).unwrap(), b"%PDF-orig");
    }

    #[test]
    fn append_requires_existing_target() {
        let d = tempfile::tempdir().unwrap();
        let e = write_raw_at(&d.path().join("none.pdf"), b"x", &args(RawWriteMode::Append, Some("1:0".into()), Some(0), false)).unwrap_err();
        assert_eq!(e.code, ErrorCode::NotFound);
        assert_eq!(tmp_leftovers(d.path()), 0);
    }

    #[test]
    fn replace_creates_new_and_guards_existing() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("b.pdf");
        write_raw_at(&p, b"new", &args(RawWriteMode::Replace, None, None, false)).unwrap();
        assert_eq!(fs::read(&p).unwrap(), b"new");
        let e = write_raw_at(&p, b"again", &args(RawWriteMode::Replace, None, None, false)).unwrap_err();
        assert_eq!(e.code, ErrorCode::AlreadyExists);
        write_raw_at(&p, b"again", &args(RawWriteMode::Replace, None, None, true)).unwrap();
        assert_eq!(fs::read(&p).unwrap(), b"again");
        assert_eq!(tmp_leftovers(d.path()), 0);
    }

    #[test]
    fn headers_decode_korean_path_and_require_append_guards() {
        let mut h = HeaderMap::new();
        h.insert("x-gpv-project", HeaderValue::from_static("p1"));
        h.insert("x-gpv-path-b64", HeaderValue::from_str(&B64.encode("문서/보고서.pdf")).unwrap());
        h.insert("x-gpv-mode", HeaderValue::from_static("append"));
        let e = parse_write_headers(&h).unwrap_err();
        assert!(e.message.contains("append"), "{}", e.message);
        h.insert("x-gpv-expected-stamp", HeaderValue::from_static("123:45"));
        h.insert("x-gpv-base-len", HeaderValue::from_static("45"));
        let a = parse_write_headers(&h).unwrap();
        assert_eq!(a.rel_path, "문서/보고서.pdf");
        assert_eq!(a.mode, RawWriteMode::Append);
        assert_eq!(a.base_len, Some(45));
        h.insert("x-gpv-mode", HeaderValue::from_static("delete"));
        assert!(parse_write_headers(&h).is_err());
    }

    #[test]
    fn request_body_bytes_accepts_raw_and_postmessage_byte_arrays_only() {
        use serde_json::json;
        // `InvokeBody::from` 으로 만든다 — 변형 이름을 직접 쓰면 아래 구조 테스트가 이 줄을 잡는다.
        assert_eq!(request_body_bytes(&InvokeBody::from(vec![0u8, 7, 255])), Some(vec![0, 7, 255]));
        assert_eq!(request_body_bytes(&InvokeBody::from(json!([0, 7, 255]))), Some(vec![0, 7, 255]));
        assert_eq!(request_body_bytes(&InvokeBody::from(json!([]))), Some(vec![]));
        for bad in [json!([256]), json!([-1]), json!([1.5]), json!(["1"]), json!([null]), json!({ "0": 1 }), json!(null), json!("AAEC")] {
            assert_eq!(request_body_bytes(&InvokeBody::from(bad.clone())), None, "accepted {bad}");
        }
    }

    /// 재발 방지 — raw 본문을 `InvokeBody` 의 바이트 변형으로 직접 꺼내는 커맨드는 postMessage 폴백 창에서 늘 실패한다.
    /// 이 파일의 `request_body_bytes` 한 곳만 그 변형을 매칭해야 한다.
    #[test]
    fn raw_body_goes_through_request_body_bytes() {
        fn rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
            for e in fs::read_dir(dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display())) {
                let p = e.unwrap().path();
                if p.is_dir() {
                    rs_files(&p, out);
                } else if p.extension().is_some_and(|x| x == "rs") {
                    out.push(p);
                }
            }
        }
        let needle = format!("InvokeBody::{}(", "Raw");
        let mut files = Vec::new();
        rs_files(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut files);
        assert!(files.len() > 50, "source scan found too few files: {}", files.len());
        let mut hits = Vec::new();
        for path in files {
            let src = fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            // 주석 줄은 빼고 공백을 접는다 — `InvokeBody::Raw (` 처럼 쪼갠 꼴도 잡는다.
            let folded: String = src
                .lines()
                .filter(|l| !l.trim_start().starts_with("//"))
                .flat_map(str::chars)
                .filter(|c| !c.is_whitespace())
                .collect();
            let n = folded.matches(needle.as_str()).count();
            let allowed = usize::from(path.ends_with("commands/raw_file.rs"));
            if n != allowed {
                hits.push(format!("{} ({n})", path.display()));
            }
        }
        assert!(hits.is_empty(), "raw 본문은 raw_file::request_body_bytes 로만 꺼낸다:\n{}", hits.join("\n"));
    }
}
