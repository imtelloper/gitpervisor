//! 원격 받기의 소프트웨어 H.264 인코더 — Cisco 가 배포한 OpenH264 바이너리를 Cisco 서버에서 받아 둔다.
//!
//! 소스로 빌드해 싣지 않는 이유는 H.264 특허다: Cisco 가 특허 사용료를 대신 내는 것은 **Cisco 가 배포한 바이너리**뿐이다(CLAUDE.md
//! 「라이선스」). 그 조건 셋 — ① Cisco 서버에서 직접 받는다(우리 릴리스 · 서버에 다시 올리지 않는다) ② 사용자가 끌 수 있다
//! (`Settings.remote_cisco_openh264` — 끄면 받지 않고 받아 둔 파일도 지운다) ③ "OpenH264 Video Codec provided by Cisco Systems, Inc."
//! 를 보인다(설정 › 원격).
//!
//! 받은 파일은 `app_local_data_dir/openh264/<Cisco 파일 이름>` 에 두고, 호스트 net 에 `GPV_OPENH264_LIB` 로 그 경로를 넘긴다
//! (remote_host_link.rs — 파일이 없어도 넘긴다: 도우미가 후보 목록을 만들 때마다 파일을 보므로 세션 도중에 받아도 다음 캡쳐부터 쓰인다).
//! 도우미는 크레이트의 해시 허용 목록과 다시 맞춰 본 뒤에만 로드한다(remote/agent/src/h264_openh264.rs).

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use gpv_remote_core::cisco_openh264::{cisco_openh264_binary_for_this_build, cisco_openh264_download_url, CiscoOpenh264Binary, CISCO_OPENH264_VERSION};
use serde::Serialize;
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Manager};

use crate::error::{ErrorCode, IpcError};
use crate::i18n::text_remote;
use crate::state::AppState;

/// Cisco 의 .bz2 는 0.6~1MB, 풀린 라이브러리는 1~2MB 다(2.7.0). 넉넉히 잡되 서버가 엉뚱한 것을 주면 끝없이 받지 않는다.
const CISCO_OPENH264_MAX_COMPRESSED_BYTES: usize = 8 * 1024 * 1024;
const CISCO_OPENH264_MAX_UNPACKED_BYTES: u64 = 16 * 1024 * 1024;
/// 파일이 작아 전체 시한을 둔다 — 느린 회선에서도 몇 MB 는 2분이면 끝난다.
const CISCO_OPENH264_DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(120);

/// 한 번에 한 번만 받는다 — 앱 시작 · 수신 켜기 · 설정 켜기 · [다시 시도]가 겹쳐도.
static CISCO_OPENH264_FETCH_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
/// "설정이 켜져 있는가 확인 → 최종 경로에 놓기"와 "끄면 지우기"를 줄 세운다 — 받는 도중에 끈 것이 지운 뒤에 다시 생기지 않게.
static CISCO_OPENH264_FILE_LOCK: Mutex<()> = Mutex::new(());
/// 마지막 받기의 실패 사유(성공하면 비운다) — 상태 조회가 보여 준다.
static CISCO_OPENH264_LAST_FAILURE: Mutex<Option<String>> = Mutex::new(None);

/// missing · failed 의 `url` — 인터넷이 안 되는 PC 의 사용자가 다른 PC 에서 이 주소를 받아 [파일에서 가져오기]로 넣는다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum RemoteOpenh264Status {
    Missing { url: String },
    Downloading,
    Ready { version: String },
    Failed { reason: String, url: String },
}

/// 도우미가 로드할 경로 — 받았든 아니든 같은 자리다.
pub(crate) fn cisco_openh264_library_path(app: &AppHandle) -> Result<PathBuf, IpcError> {
    Ok(cisco_openh264_dir(app)?.join(cisco_openh264_binary_or_unsupported()?.file_name))
}

fn cisco_openh264_binary_or_unsupported() -> Result<CiscoOpenh264Binary, IpcError> {
    cisco_openh264_binary_for_this_build().ok_or_else(|| IpcError::new(ErrorCode::Unsupported, text_remote::remote_openh264_no_binary_for_this_pc()))
}

fn cisco_openh264_dir(app: &AppHandle) -> Result<PathBuf, IpcError> {
    let base = app.path().app_local_data_dir().map_err(|e| IpcError::new(ErrorCode::Io, text_remote::remote_openh264_folder_unusable(e)))?;
    Ok(base.join("openh264"))
}

fn cisco_openh264_wanted(app: &AppHandle) -> bool {
    app.state::<AppState>().settings.read().unwrap_or_else(|e| e.into_inner()).remote_cisco_openh264
}

pub(crate) fn cisco_openh264_status(app: &AppHandle) -> Result<RemoteOpenh264Status, IpcError> {
    if CISCO_OPENH264_FETCH_LOCK.try_lock().is_err() {
        return Ok(RemoteOpenh264Status::Downloading);
    }
    if cisco_openh264_library_path(app)?.is_file() {
        return Ok(RemoteOpenh264Status::Ready { version: CISCO_OPENH264_VERSION.to_string() });
    }
    let url = cisco_openh264_download_url(cisco_openh264_binary_or_unsupported()?);
    Ok(match CISCO_OPENH264_LAST_FAILURE.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        Some(reason) => RemoteOpenh264Status::Failed { reason, url },
        None => RemoteOpenh264Status::Missing { url },
    })
}

/// 앱 시작 · 수신 켜기 · 설정 변경 때 부른다. 켜져 있으면 — 수신이 켜져 있고 파일이 없을 때만 — 뒤에서 받고, 꺼져 있으면 남은 파일을 지운다.
/// 기다리지 않는다(수신 시작이 다운로드를 기다리지 않게).
pub(crate) fn sync_cisco_openh264_in_background(app: &AppHandle) {
    remove_cisco_openh264_leftovers(app);
    if !cisco_openh264_wanted(app) {
        remove_cisco_openh264(app);
        return;
    }
    // 가짜 도우미(e2e)는 드라이버가 준 시험용 사본을 쓴다 — 회차마다 Cisco 서버에 가지 않는다
    if matches!(crate::remote_host_link::remote_dev_tools(), Ok(crate::remote_host_link::RemoteDevTools::LocalTestRelayAndFakeAgent)) {
        return;
    }
    let reception_on = match crate::remote_host_link::read_host_config_file(app) {
        Ok(config) => config.enabled,
        Err(e) => {
            log::warn!("[remote-openh264] could not read the reception setting, not downloading: {e}");
            false
        }
    };
    if !reception_on || CISCO_OPENH264_FETCH_LOCK.try_lock().is_err() {
        return;
    }
    match cisco_openh264_library_path(app) {
        Ok(path) if path.is_file() => return,
        Ok(_) => {}
        Err(e) => {
            log::warn!("[remote-openh264] {}", e.message);
            return;
        }
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        if let Err(e) = fetch_cisco_openh264(&app).await {
            log::warn!("[remote-openh264] background download failed: {}", e.message);
        }
    });
}

/// 받아 두었으면 곧바로 돌아온다. 받는 중이면 그것이 끝나기를 기다린다.
pub(crate) async fn fetch_cisco_openh264(app: &AppHandle) -> Result<(), IpcError> {
    let _fetching = CISCO_OPENH264_FETCH_LOCK.lock().await;
    if !cisco_openh264_wanted(app) {
        return Err(IpcError::new(ErrorCode::Unsupported, text_remote::remote_openh264_turned_off()));
    }
    let binary = cisco_openh264_binary_or_unsupported()?;
    let path = cisco_openh264_library_path(app)?;
    if path.is_file() {
        return Ok(());
    }
    log::info!("[remote-openh264] downloading the Cisco OpenH264 {CISCO_OPENH264_VERSION} binary to {}", path.display());
    let result = download_cisco_openh264(binary).await.and_then(|compressed| {
        let _file = CISCO_OPENH264_FILE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        // 받는 동안 꺼졌다 — 놓지 않는다(끄기는 이미 지웠다)
        if !cisco_openh264_wanted(app) {
            return Err(text_remote::remote_openh264_turned_off().to_string());
        }
        install_cisco_openh264_from_bz2(&compressed, binary, &cisco_openh264_download_url(binary), &path, CISCO_OPENH264_MAX_UNPACKED_BYTES)
    });
    *CISCO_OPENH264_LAST_FAILURE.lock().unwrap_or_else(|e| e.into_inner()) = result.as_ref().err().cloned();
    match result {
        Ok(()) => {
            log::info!("[remote-openh264] ready: {}", path.display());
            Ok(())
        }
        Err(reason) => Err(IpcError::new(ErrorCode::Network, reason)),
    }
}

/// [파일에서 가져오기] — 인터넷이 안 되는 PC 에서 사용자가 다른 PC 로 Cisco 서버의 `.bz2`(또는 푼 라이브러리)를 받아 옮겨 왔다.
/// 받는 것과 같은 잠금 · 같은 검증(상한 · SHA-256)을 거친다 — 해시가 이 PC 용 Cisco 바이너리와 같아야만 놓으므로 우리가 재배포하는
/// 경로가 아니고, 아무 DLL 이나 도우미 자리에 들어가지도 않는다.
pub(crate) async fn import_cisco_openh264(app: &AppHandle, source_path: &Path) -> Result<(), IpcError> {
    let _fetching = CISCO_OPENH264_FETCH_LOCK.lock().await;
    if !cisco_openh264_wanted(app) {
        return Err(IpcError::new(ErrorCode::Unsupported, text_remote::remote_openh264_turned_off()));
    }
    let binary = cisco_openh264_binary_or_unsupported()?;
    let path = cisco_openh264_library_path(app)?;
    if path.is_file() {
        return Ok(());
    }
    log::info!("[remote-openh264] importing the Cisco OpenH264 {CISCO_OPENH264_VERSION} binary from {} to {}", source_path.display(), path.display());
    let result = {
        let _file = CISCO_OPENH264_FILE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        install_cisco_openh264_from_file(source_path, binary, &path, CISCO_OPENH264_MAX_COMPRESSED_BYTES as u64, CISCO_OPENH264_MAX_UNPACKED_BYTES)
    };
    // 가져오기 실패는 그 버튼의 오류 줄이 보인다 — 받기 실패 사유(상태 줄)는 덮지 않고, 성공하면 비운다
    if result.is_ok() {
        *CISCO_OPENH264_LAST_FAILURE.lock().unwrap_or_else(|e| e.into_inner()) = None;
        log::info!("[remote-openh264] ready: {}", path.display());
    }
    result.map_err(|reason| IpcError::new(ErrorCode::Io, reason))
}

/// 확장자가 아니라 내용으로 가른다 — bzip2 는 `BZh` 로 시작하고, 라이브러리(PE · ELF · Mach-O)는 그렇게 시작하지 않는다.
/// 읽기는 상한에서 멈춘다(엉뚱한 큰 파일을 통째로 메모리에 올리지 않는다).
fn install_cisco_openh264_from_file(source_path: &Path, binary: CiscoOpenh264Binary, path: &Path, max_compressed: u64, max_unpacked: u64) -> Result<(), String> {
    let source = CiscoOpenh264Source::Imported(source_path);
    let read_failed = |e: std::io::Error| text_remote::remote_openh264_import_read_failed(source_path.display(), e);
    if !std::fs::metadata(source_path).map_err(read_failed)?.is_file() {
        return Err(text_remote::remote_openh264_import_not_a_file(source_path.display()));
    }
    let mut file = std::fs::File::open(source_path).map_err(read_failed)?;
    let mut bytes = Vec::new();
    file.by_ref().take(3).read_to_end(&mut bytes).map_err(read_failed)?;
    let compressed = bytes.starts_with(b"BZh");
    let limit = if compressed { max_compressed } else { max_unpacked };
    file.take((limit + 1).saturating_sub(bytes.len() as u64)).read_to_end(&mut bytes).map_err(read_failed)?;
    if bytes.len() as u64 > limit {
        return Err(source.too_large(limit));
    }
    let library = if compressed { unpack_cisco_openh264_bz2(&bytes, source, max_unpacked)? } else { bytes };
    install_cisco_openh264_library(&library, binary, source, path)
}

async fn download_cisco_openh264(binary: CiscoOpenh264Binary) -> Result<Vec<u8>, String> {
    let url = cisco_openh264_download_url(binary);
    let failed = |e: &dyn std::fmt::Display| text_remote::remote_openh264_download_failed(&url, e);
    let client = reqwest::Client::builder()
        .user_agent("gitpervisor")
        .connect_timeout(Duration::from_secs(30))
        .timeout(CISCO_OPENH264_DOWNLOAD_TIMEOUT)
        .build()
        .map_err(|e| failed(&e))?;
    let mut response = client.get(&url).send().await.and_then(reqwest::Response::error_for_status).map_err(|e| failed(&e))?;
    let too_large = || text_remote::remote_openh264_too_large(&url, CISCO_OPENH264_MAX_COMPRESSED_BYTES as u64);
    if response.content_length().is_some_and(|length| length > CISCO_OPENH264_MAX_COMPRESSED_BYTES as u64) {
        return Err(too_large());
    }
    let mut compressed = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|e| failed(&e))? {
        compressed.extend_from_slice(&chunk);
        if compressed.len() > CISCO_OPENH264_MAX_COMPRESSED_BYTES {
            return Err(too_large());
        }
    }
    Ok(compressed)
}

/// 받은 것과 가져온 것은 검증이 같고 실패 문구만 다르다(가져오기는 경로와 기대하는 파일 이름을 보인다 — 다른 OS · CPU 용을 고른 경우).
#[derive(Clone, Copy)]
enum CiscoOpenh264Source<'a> {
    Downloaded { url: &'a str },
    Imported(&'a Path),
}

impl CiscoOpenh264Source<'_> {
    fn too_large(self, limit_bytes: u64) -> String {
        match self {
            Self::Downloaded { url } => text_remote::remote_openh264_too_large(url, limit_bytes),
            Self::Imported(path) => text_remote::remote_openh264_too_large(path.display(), limit_bytes),
        }
    }

    fn unpack_failed(self, e: std::io::Error) -> String {
        match self {
            Self::Downloaded { url } => text_remote::remote_openh264_unpack_failed(url, e),
            Self::Imported(path) => text_remote::remote_openh264_import_unpack_failed(path.display(), e),
        }
    }

    fn hash_mismatch(self, binary: CiscoOpenh264Binary, got: &str) -> String {
        match self {
            Self::Downloaded { url } => text_remote::remote_openh264_hash_mismatch(url, got, binary.sha256),
            Self::Imported(path) => {
                text_remote::remote_openh264_import_hash_mismatch(path.display(), cisco_openh264_download_url(binary), got, binary.sha256)
            }
        }
    }
}

fn install_cisco_openh264_from_bz2(compressed: &[u8], binary: CiscoOpenh264Binary, url: &str, path: &Path, max_unpacked: u64) -> Result<(), String> {
    let source = CiscoOpenh264Source::Downloaded { url };
    let library = unpack_cisco_openh264_bz2(compressed, source, max_unpacked)?;
    install_cisco_openh264_library(&library, binary, source, path)
}

fn unpack_cisco_openh264_bz2(compressed: &[u8], source: CiscoOpenh264Source, max_unpacked: u64) -> Result<Vec<u8>, String> {
    let mut library = Vec::new();
    bzip2_rs::DecoderReader::new(compressed).take(max_unpacked + 1).read_to_end(&mut library).map_err(|e| source.unpack_failed(e))?;
    if library.len() as u64 > max_unpacked {
        return Err(source.too_large(max_unpacked));
    }
    Ok(library)
}

/// SHA-256 을 맞춘 뒤에만 쓴다 — 같은 폴더의 임시 파일에 쓰고 rename 하므로 검증 안 된 바이트가 최종 경로에 놓이는
/// 순간이 없다(도우미는 파일이 있으면 후보에 넣는다).
fn install_cisco_openh264_library(library: &[u8], binary: CiscoOpenh264Binary, source: CiscoOpenh264Source, path: &Path) -> Result<(), String> {
    let got: String = Sha256::digest(library).iter().map(|b| format!("{b:02x}")).collect();
    if got != binary.sha256 {
        return Err(source.hash_mismatch(binary, &got));
    }
    let install_failed = |e: std::io::Error| text_remote::remote_openh264_install_failed(path.display(), e);
    let dir = path.parent().ok_or_else(|| install_failed(std::io::Error::other("no parent folder")))?;
    std::fs::create_dir_all(dir).map_err(install_failed)?;
    let part = path.with_extension("part");
    let written = std::fs::write(&part, library).and_then(|()| std::fs::rename(&part, path));
    if let Err(e) = written {
        // 남은 임시 파일은 다음 받기가 덮어쓴다 — 지우기 실패는 원래 사유를 가리지 않게 버린다
        let _ = std::fs::remove_file(&part);
        return Err(install_failed(e));
    }
    Ok(())
}

/// 지우지 못해 옮겨 둔 라이브러리의 이름 표지(`<파일 이름>.removed-<밀리초>`).
const CISCO_OPENH264_LEFTOVER_MARK: &str = ".removed-";

/// 설정을 껐다 — 받아 둔 것을 지운다.
fn remove_cisco_openh264(app: &AppHandle) {
    let dir = match cisco_openh264_dir(app) {
        Ok(dir) => dir,
        Err(e) => {
            log::warn!("[remote-openh264] {}", e.message);
            return;
        }
    };
    let _file = CISCO_OPENH264_FILE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    match remove_cisco_openh264_dir(&dir) {
        Ok(()) => log::info!("[remote-openh264] turned off; removed {}", dir.display()),
        Err(e) => log::warn!("[remote-openh264] turned off but could not remove or move aside the files in {}: {e}", dir.display()),
    }
    *CISCO_OPENH264_LAST_FAILURE.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// 폴더째 지운다. 캡쳐 자식이 로드해 둔 라이브러리(Windows)는 지울 수 없지만 이름은 바꿀 수 있다 — 같은 폴더의 다른 이름으로 옮겨
/// 최종 경로를 비운다(도우미는 최종 경로의 파일만 보므로 다음 캡쳐부터 OpenH264 를 쓰지 않는다). 옮긴 것은 다음 동기화(앱 시작 ·
/// 설정 변경 · 수신 켜기)가 지운다(`remove_cisco_openh264_leftovers`).
fn remove_cisco_openh264_dir(dir: &Path) -> std::io::Result<()> {
    match std::fs::remove_dir_all(dir) {
        Ok(()) => return Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => log::info!("[remote-openh264] could not remove {} ({e}); moving the files that are still in use aside", dir.display()),
    }
    // 시계가 1970 이전이면 0 — 이름이 앞서 옮긴 것과 겹치지만 않으면 되고, 겹치면 rename 이 실패를 돌려준다
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |since| since.as_millis());
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else { continue };
        if name.contains(CISCO_OPENH264_LEFTOVER_MARK) {
            continue;
        }
        std::fs::rename(&path, dir.join(format!("{name}{CISCO_OPENH264_LEFTOVER_MARK}{stamp}")))?;
    }
    Ok(())
}

fn remove_cisco_openh264_leftovers(app: &AppHandle) {
    let dir = match cisco_openh264_dir(app) {
        Ok(dir) => dir,
        Err(e) => {
            log::warn!("[remote-openh264] {}", e.message);
            return;
        }
    };
    let _file = CISCO_OPENH264_FILE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    remove_cisco_openh264_leftovers_in(&dir);
}

/// 아직 로드돼 있으면 지워지지 않는다 — 그대로 두고 다음 동기화가 다시 지운다.
fn remove_cisco_openh264_leftovers_in(dir: &Path) {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
        Err(e) => {
            log::warn!("[remote-openh264] could not list {}: {e}", dir.display());
            return;
        }
    };
    for path in entries.filter_map(|entry| entry.ok().map(|entry| entry.path())) {
        if !path.file_name().and_then(|name| name.to_str()).is_some_and(|name| name.contains(CISCO_OPENH264_LEFTOVER_MARK)) {
            continue;
        }
        match std::fs::remove_file(&path) {
            Ok(()) => log::info!("[remote-openh264] removed the leftover {}", path.display()),
            Err(e) => log::info!("[remote-openh264] the leftover {} is still in use, trying again later: {e}", path.display()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `bz2.compress(b"not really openh264")`(Python).
    const SAMPLE_BZ2: [u8; 57] = [
        66, 90, 104, 57, 49, 65, 89, 38, 83, 89, 183, 4, 83, 71, 0, 0, 6, 25, 128, 64, 0, 21, 0, 34, 69, 212, 32, 32, 0, 34, 16, 122, 141, 15, 106, 132, 0, 0, 10, 210,
        160, 126, 105, 180, 94, 203, 226, 238, 72, 167, 10, 18, 22, 224, 138, 104, 224,
    ];
    const SAMPLE_SHA256: &str = "756723750800802d5aadbfac84af208935299a06fa67893b1cf0c08398ad7511";

    fn scratch_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("gpv-openh264-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn only_a_verified_library_lands_at_the_final_path() {
        let dir = scratch_dir("verify");
        let path = dir.join("nested").join("libopenh264.so");
        let wrong = CiscoOpenh264Binary { file_name: "libopenh264.so", sha256: "00" };
        let error = install_cisco_openh264_from_bz2(&SAMPLE_BZ2, wrong, "https://example.invalid/x.bz2", &path, 1024).unwrap_err();
        assert!(error.contains(SAMPLE_SHA256), "{error}");
        assert!(!path.exists() && !path.with_extension("part").exists(), "a library that failed the hash check was written");
        // 깨진 압축
        assert!(install_cisco_openh264_from_bz2(&SAMPLE_BZ2[..30], wrong, "u", &path, 1024).is_err());
        assert!(!path.exists());

        let right = CiscoOpenh264Binary { file_name: "libopenh264.so", sha256: SAMPLE_SHA256 };
        install_cisco_openh264_from_bz2(&SAMPLE_BZ2, right, "u", &path, 1024).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"not really openh264");
        assert!(!path.with_extension("part").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_oversized_library_is_refused_before_it_is_written() {
        let dir = scratch_dir("size");
        let path = dir.join("openh264.dll");
        let right = CiscoOpenh264Binary { file_name: "openh264.dll", sha256: SAMPLE_SHA256 };
        // 풀린 것이 19바이트 — 상한 18 이면 해시가 맞아도 거절한다
        let error = install_cisco_openh264_from_bz2(&SAMPLE_BZ2, right, "u", &path, 18).unwrap_err();
        assert!(error.contains("18"), "{error}");
        assert!(!dir.exists(), "an oversized library created files");
        install_cisco_openh264_from_bz2(&SAMPLE_BZ2, right, "u", &path, 19).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn importing_accepts_the_bz2_and_the_unpacked_library_by_content() {
        let dir = scratch_dir("import");
        std::fs::create_dir_all(&dir).unwrap();
        let right = CiscoOpenh264Binary { file_name: "openh264.dll", sha256: SAMPLE_SHA256 };
        // 확장자가 아니라 내용으로 가른다 — 이름을 뒤바꿔 둔다
        let bz2 = dir.join("looks-unpacked.dll");
        std::fs::write(&bz2, SAMPLE_BZ2).unwrap();
        let unpacked = dir.join("looks-compressed.bz2");
        std::fs::write(&unpacked, b"not really openh264").unwrap();
        for source in [&bz2, &unpacked] {
            let path = dir.join("out").join("openh264.dll");
            install_cisco_openh264_from_file(source, right, &path, 1024, 1024).unwrap();
            assert_eq!(std::fs::read(&path).unwrap(), b"not really openh264", "{}", source.display());
            assert!(!path.with_extension("part").exists());
            std::fs::remove_dir_all(dir.join("out")).unwrap();
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn importing_the_wrong_file_writes_nothing_and_names_the_file_this_pc_needs() {
        let dir = scratch_dir("import-refused");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("out").join("openh264-2.7.0-win64.dll");
        let source = dir.join("libopenh264-2.7.0-linux64.8.so.bz2");
        std::fs::write(&source, SAMPLE_BZ2).unwrap();
        let wrong = CiscoOpenh264Binary { file_name: "openh264-2.7.0-win64.dll", sha256: "00" };
        let error = install_cisco_openh264_from_file(&source, wrong, &path, 1024, 1024).unwrap_err();
        assert!(error.contains("openh264-2.7.0-win64.dll.bz2") && error.contains(SAMPLE_SHA256), "{error}");
        assert!(error.contains(&source.display().to_string()), "{error}");

        let right = CiscoOpenh264Binary { file_name: "openh264-2.7.0-win64.dll", sha256: SAMPLE_SHA256 };
        // 압축본 57바이트 > 상한 56 · 푼 라이브러리 19바이트 > 상한 18 — 해시가 맞아도 거절한다
        let error = install_cisco_openh264_from_file(&source, right, &path, 56, 1024).unwrap_err();
        assert!(error.contains("56"), "{error}");
        let raw = dir.join("raw.dll");
        std::fs::write(&raw, b"not really openh264").unwrap();
        let error = install_cisco_openh264_from_file(&raw, right, &path, 1024, 18).unwrap_err();
        assert!(error.contains("18"), "{error}");
        // 압축은 상한 안이지만 풀면 넘는다
        assert!(install_cisco_openh264_from_file(&source, right, &path, 1024, 18).is_err());

        let missing = dir.join("missing.bz2");
        let error = install_cisco_openh264_from_file(&missing, right, &path, 1024, 1024).unwrap_err();
        assert!(error.contains(&missing.display().to_string()), "{error}");
        let error = install_cisco_openh264_from_file(&dir, right, &path, 1024, 1024).unwrap_err();
        assert!(error.contains(&dir.display().to_string()), "{error}");
        assert!(!dir.join("out").exists(), "a refused import created files");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 실제 Cisco 파일로: `cisco_openh264_fetch_for_development` 가 받아 둔 푼 라이브러리를 가져오면 해시가 맞아 놓인다.
    /// `cargo test --manifest-path src-tauri/Cargo.toml --lib importing_the_real_cisco_library -- --ignored`
    #[test]
    #[ignore = "needs src-tauri/target/gpv-openh264/<Cisco file> from cisco_openh264_fetch_for_development"]
    fn importing_the_real_cisco_library() {
        let binary = cisco_openh264_binary_for_this_build().expect("Cisco publishes no OpenH264 binary for this target");
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("target").join("gpv-openh264").join(binary.file_name);
        let dir = scratch_dir("import-real");
        let path = dir.join(binary.file_name);
        install_cisco_openh264_from_file(&source, binary, &path, CISCO_OPENH264_MAX_COMPRESSED_BYTES as u64, CISCO_OPENH264_MAX_UNPACKED_BYTES).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), std::fs::read(&source).unwrap());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 캡쳐 자식이 로드해 둔 채 끄면(Windows) 지우지 못한 라이브러리를 옮겨 최종 경로를 비우고, 다음 동기화가 그것을 지운다.
    /// 로드는 시스템 DLL 사본을 이미지로 매핑해 흉내 낸다(`LOAD_LIBRARY_AS_IMAGE_RESOURCE` — 코드는 돌지 않고, 매핑된 이미지 파일은 지울 수 없다).
    #[cfg(windows)]
    #[test]
    fn turning_off_moves_a_loaded_library_aside_and_the_next_sync_removes_it() {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Foundation::FreeLibrary;
        use windows_sys::Win32::System::LibraryLoader::{LoadLibraryExW, LOAD_LIBRARY_AS_IMAGE_RESOURCE};
        let dir = scratch_dir("loaded");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("openh264-2.7.0-win64.dll");
        let system_dll = Path::new(&std::env::var_os("SystemRoot").unwrap()).join("System32").join("version.dll");
        std::fs::copy(&system_dll, &path).unwrap();
        std::fs::write(dir.join("openh264-2.7.0-win64.part"), b"half").unwrap();
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        // SAFETY: wide 는 NUL 로 끝나는 경로다. 이미지 리소스로만 매핑해 DllMain 은 돌지 않는다.
        let module = unsafe { LoadLibraryExW(wide.as_ptr(), std::ptr::null_mut(), LOAD_LIBRARY_AS_IMAGE_RESOURCE) };
        assert!(!module.is_null(), "{}", std::io::Error::last_os_error());
        assert!(std::fs::remove_file(&path).is_err(), "the mapped library could be deleted — the test no longer exercises the in-use path");

        remove_cisco_openh264_dir(&dir).unwrap();
        assert!(!path.exists(), "the library is still at the final path");
        let names = || -> Vec<String> { std::fs::read_dir(&dir).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).collect() };
        assert!(names().iter().any(|name| name.starts_with("openh264-2.7.0-win64.dll.removed-")), "{:?}", names());
        assert!(names().iter().all(|name| name.contains(CISCO_OPENH264_LEFTOVER_MARK)), "{:?}", names());
        // 아직 로드돼 있으면 남는다 · 놓으면 다음 동기화가 지운다
        remove_cisco_openh264_leftovers_in(&dir);
        assert_eq!(names().len(), 1, "{:?}", names());
        // SAFETY: 위에서 받은 모듈을 한 번 놓는다.
        assert_ne!(unsafe { FreeLibrary(module) }, 0);
        remove_cisco_openh264_leftovers_in(&dir);
        assert!(names().is_empty(), "{:?}", names());
        // 두 번 꺼도 · 폴더가 없어도 조용하다
        remove_cisco_openh264_dir(&dir).unwrap();
        remove_cisco_openh264_leftovers_in(&dir.join("missing"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 개발 · 시험용: 실제로 Cisco 서버에서 받아 `src-tauri/target/gpv-openh264/` 에 놓는다. 도우미 시험
    /// (`gpv_remote_agent::cisco_openh264_library_for_tests`)과 e2e 드라이버(tests/e2e/shard.mjs)가 그 자리를 본다.
    /// `cargo test --manifest-path src-tauri/Cargo.toml --lib cisco_openh264_fetch_for_development -- --ignored`
    #[test]
    #[ignore = "network: downloads the Cisco OpenH264 binary from ciscobinary.openh264.org"]
    fn cisco_openh264_fetch_for_development() {
        let binary = cisco_openh264_binary_for_this_build().expect("Cisco publishes no OpenH264 binary for this target");
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("target").join("gpv-openh264").join(binary.file_name);
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let compressed = runtime.block_on(download_cisco_openh264(binary)).unwrap();
        install_cisco_openh264_from_bz2(&compressed, binary, &cisco_openh264_download_url(binary), &path, CISCO_OPENH264_MAX_UNPACKED_BYTES).unwrap();
        println!("{} ({} bytes)", path.display(), std::fs::metadata(&path).unwrap().len());
    }
}
