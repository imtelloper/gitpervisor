//! 업데이트 권한 도우미 — `gitpervisor.exe --gpv-apply-update`(DOCS/windows-silent-update-design.md §6 · U2).
//!
//! 예약 작업(update_task.rs)이 관리자 권한으로 띄운다. 요청 폴더(`<앱 로컬 데이터>\update`)는 같은 계정의 아무 프로세스나
//! 쓸 수 있으므로 거기서 읽은 것은 하나도 믿지 않는다(K3): 서명 · 버전을 스스로 검사하고, 검사한 바이트를 관리자 전용
//! 폴더에 옮겨 적어 그 사본만 실행하며(K4), 인자 · 환경은 여기서 정한다(K5). 작업이 띄운 프로세스의 환경은 사용자의
//! `HKCU\Environment` 로 바뀔 수 있으므로 이 파일은 환경변수를 한 번도 읽지 않는다 — 경로는 전부 API 로 얻는다.
//! 도우미에는 로그가 없다(창 · 로그 플러그인을 올리기 전에 끝난다) — 결과 파일의 사유 코드와 종료 코드가 보고의 전부다.

use std::ffi::{OsStr, OsString};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf, Prefix};

use serde::{Deserialize, Serialize};
use windows_sys::core::GUID;
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
use windows_sys::Win32::UI::Shell::{
    FOLDERID_LocalAppData, FOLDERID_ProgramData, FOLDERID_ProgramFiles, FOLDERID_ProgramFilesCommon,
    FOLDERID_ProgramFilesCommonX64, FOLDERID_ProgramFilesCommonX86, FOLDERID_ProgramFilesX64, FOLDERID_ProgramFilesX86,
    FOLDERID_Profile, FOLDERID_Public, FOLDERID_RoamingAppData,
};

/// 예약 작업(update_task.rs)의 동작 인자도 이 깃발 하나로 고정이다.
pub(crate) const APPLY_UPDATE_FLAG: &str = "--gpv-apply-update";
const REQUEST_MAX_BYTES: u64 = 64 * 1024;
const INSTALLER_MAX_BYTES: u64 = 300 * 1024 * 1024;
const NONCE_MAX_CHARS: usize = 64;
/// winbase.h `SECURITY_IDENTIFICATION`(SECURITY_SQOS_PRESENT 는 std 가 붙인다).
const SECURITY_IDENTIFICATION: u32 = 0x0001_0000;
const UPDATE_REQUEST_DIR: &str = "update";
/// 앱(단계 B)이 요청을 쓸 때도 같은 이름을 쓴다.
pub(crate) const UPDATE_REQUEST_FILE: &str = "request.json";
pub(crate) const PENDING_INSTALLER_FILE: &str = "pending-setup.exe";
const STAGING_DIR: &str = "update-staging";
const STAGED_INSTALLER_FILE: &str = "Gitpervisor-update-setup.exe";
const STAGING_TEMP_DIR: &str = "tmp";
const RESULT_FILE: &str = "result.json";
/// U1(update_apply.rs)과 같은 고정 인자 — 요청에서 받지 않는다(K5).
const INSTALLER_ARGS: &str = "/P /R /UPDATE";
const PATHEXT_VALUE: &str = ".COM;.EXE;.BAT;.CMD;.VBS;.VBE;.JS;.JSE;.WSF;.WSH;.MSC";
/// 거절 사유가 아닌 실패: 설치 프로그램은 떴는데 결과 파일을 못 썼다.
const EXIT_RESULT_WRITE_FAILED: i32 = 30;

/// 결과 파일의 `reason`(camelCase 코드 문자열). 사람에게 보일 문구는 앱 쪽이 이 코드로 고른다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum UpdateHelperRejection {
    NotElevated,
    OutsideProgramFiles,
    RequestUnreadable,
    RequestMalformed,
    InstallerUnreadable,
    InstallerTooLarge,
    SignatureMismatch,
    VersionUnreadable,
    VersionNotNewer,
    StagingWriteFailed,
    LaunchFailed,
}

impl UpdateHelperRejection {
    fn exit_code(self) -> i32 {
        match self {
            Self::NotElevated => 10,
            Self::OutsideProgramFiles => 11,
            Self::RequestUnreadable => 12,
            Self::RequestMalformed => 13,
            Self::InstallerUnreadable => 14,
            Self::InstallerTooLarge => 15,
            Self::SignatureMismatch => 16,
            Self::VersionUnreadable => 17,
            Self::VersionNotNewer => 18,
            Self::StagingWriteFailed => 19,
            Self::LaunchFailed => 20,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "camelCase")]
pub(crate) enum UpdateHelperOutcome {
    Started,
    Rejected { reason: UpdateHelperRejection },
}

/// `<설치 폴더>\update-staging\result.json`. 앱은 자기 nonce 가 든 결과만 받아들인다(K12) — 요청을 못 읽은 거절에는 nonce 가 없다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct UpdateHelperResult {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nonce: Option<String>,
    #[serde(flatten)]
    pub outcome: UpdateHelperOutcome,
}

/// `<앱 로컬 데이터>\update\request.json`. 경로 · 인자 필드가 없다(K3) — 모르는 필드는 serde 기본대로 무시한다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct UpdateRequest {
    pub nonce: String,
    /// 플러그인이 받은 `latest.json` 의 서명 문자열 그대로(base64 로 감싼 minisign 서명).
    pub signature: String,
}

pub(crate) fn is_valid_nonce(nonce: &str) -> bool {
    (1..=NONCE_MAX_CHARS).contains(&nonce.len()) && nonce.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

pub(crate) fn parse_update_request(bytes: &[u8]) -> Result<UpdateRequest, UpdateHelperRejection> {
    if bytes.len() as u64 > REQUEST_MAX_BYTES {
        return Err(UpdateHelperRejection::RequestMalformed);
    }
    // 파싱 오류의 세부는 버린다 — 도우미가 돌려줄 수 있는 것은 사유 코드뿐이다(머리 주석).
    let request: UpdateRequest = serde_json::from_slice(bytes).map_err(|_| UpdateHelperRejection::RequestMalformed)?;
    if !is_valid_nonce(&request.nonce) {
        return Err(UpdateHelperRejection::RequestMalformed);
    }
    Ok(request)
}

/// 파일을 한 번 열어 `limit` 바이트까지 읽는다. 넘으면 Ok(None) — 크기를 먼저 보고 넘으면 읽지 않으며, 읽는 사이에
/// 파일이 커져도 limit+1 에서 멈춘다.
fn read_bounded(path: &Path, limit: u64) -> std::io::Result<Option<Vec<u8>>> {
    use std::os::windows::fs::OpenOptionsExt;
    // 이 경로는 사용자가 쓸 수 있는 폴더에 있어 정션으로 이름 붙은 파이프에 이어 놓을 수 있다 — 파이프 서버가 관리자 권한인
    // 이 프로세스를 가장하지 못하게 가장 수준을 '식별'로 낮춰 연다.
    let file = std::fs::OpenOptions::new().read(true).security_qos_flags(SECURITY_IDENTIFICATION).open(path)?;
    if file.metadata()?.len() > limit {
        return Ok(None);
    }
    let mut buf = Vec::new();
    file.take(limit + 1).read_to_end(&mut buf)?;
    Ok((buf.len() as u64 <= limit).then_some(buf))
}

fn read_update_request(path: &Path) -> Result<UpdateRequest, UpdateHelperRejection> {
    match read_bounded(path, REQUEST_MAX_BYTES) {
        Ok(Some(bytes)) => parse_update_request(&bytes),
        Ok(None) => Err(UpdateHelperRejection::RequestMalformed),
        Err(_) => Err(UpdateHelperRejection::RequestUnreadable),
    }
}

/// 플러그인의 `verify_signature`(tauri-plugin-updater 2.10.1 updater.rs)와 같은 절차: base64 → 문자열 → minisign 디코드 →
/// `verify(data, sig, allow_legacy = true)`. 공개키를 인자로 받는다 — 도우미 본문만 빌드에 박힌 키를 넘긴다.
pub(crate) fn verify_update_signature(data: &[u8], signature_b64: &str, pubkey_b64: &str) -> bool {
    use base64::Engine;
    let decode = |b64: &str| {
        base64::engine::general_purpose::STANDARD
            .decode(b64)
            .ok()
            .and_then(|raw| String::from_utf8(raw).ok())
    };
    let (Some(key), Some(signature)) = (decode(pubkey_b64), decode(signature_b64)) else {
        return false;
    };
    let (Ok(key), Ok(signature)) =
        (minisign_verify::PublicKey::decode(&key), minisign_verify::Signature::decode(&signature))
    else {
        return false;
    };
    key.verify(data, &signature, true).is_ok()
}

/// 고정 버전 정보(VS_FIXEDFILEINFO)의 제품 버전 4개 수.
pub(crate) type ProductVersion = [u16; 4];

const VS_FIXEDFILEINFO_SIGNATURE: u32 = 0xFEEF_04BD;

fn product_version_from_fixed_info(signature: u32, product_ms: u32, product_ls: u32) -> Option<ProductVersion> {
    (signature == VS_FIXEDFILEINFO_SIGNATURE).then_some([
        (product_ms >> 16) as u16,
        (product_ms & 0xFFFF) as u16,
        (product_ls >> 16) as u16,
        (product_ls & 0xFFFF) as u16,
    ])
}

/// 같거나 낮으면 거짓 — 서명은 바이트만 보증하고 버전은 말해 주지 않는다. 옛 정식 설치 파일로 되돌리기(SU3)를 여기서 막는다.
pub(crate) fn version_is_newer(candidate: ProductVersion, current: ProductVersion) -> bool {
    candidate > current
}

/// 대소문자를 접은 경로 성분. 드라이브 문자 + 루트로 시작하지 않거나(상대 · UNC · 장치 경로) `.` / `..` 가 끼면 None —
/// 판정에서 거절한다. `C:\a\..\b` 를 접어 주지 않는 것은 일부러다: 접는 순간 판정이 파일 시스템 해석과 갈릴 수 있다.
fn folded_components(path: &Path) -> Option<Vec<String>> {
    let mut out = Vec::new();
    let mut components = path.components();
    match components.next()? {
        Component::Prefix(p) => match p.kind() {
            Prefix::Disk(d) | Prefix::VerbatimDisk(d) => out.push(format!("{}:", (d as char).to_ascii_lowercase())),
            _ => return None,
        },
        _ => return None,
    }
    if components.next()? != Component::RootDir {
        return None;
    }
    for c in components {
        match c {
            Component::Normal(name) => out.push(name.to_str()?.to_lowercase()),
            _ => return None,
        }
    }
    Some(out)
}

/// `exe` 가 Program Files 류 폴더 **안**에 있는가(K10). `C:\Program Files Evil\…` 같은 접두사 속임은 성분 단위 비교로 막는다.
/// 드라이브 루트만인 항목(성분이 하나뿐)은 무시한다 — 그게 끼면 드라이브 전체가 "Program Files" 가 된다.
pub(crate) fn is_under_program_files(exe: &Path, program_files_roots: &[PathBuf]) -> bool {
    let Some(exe) = folded_components(exe) else { return false };
    program_files_roots.iter().any(|root| {
        folded_components(root).is_some_and(|root| root.len() >= 2 && exe.len() > root.len() && exe.starts_with(&root))
    })
}

pub(crate) fn same_path_ignoring_case(a: &Path, b: &Path) -> bool {
    matches!((folded_components(a), folded_components(b)), (Some(a), Some(b)) if a == b)
}

fn installer_command_line(installer: &Path) -> OsString {
    let mut line = OsString::from("\"");
    line.push(installer.as_os_str());
    line.push("\" ");
    line.push(INSTALLER_ARGS);
    line
}

/// 설치 프로그램에 줄 환경의 재료 — 전부 API 로 얻은 경로다. 이 구조체 말고는 환경을 만들 길이 없게 해,
/// 프로세스 환경(사용자가 바꿀 수 있다)이 섞여 들 자리를 시그니처에서 없앤다(§6-8 · SU4).
pub(crate) struct InstallerEnvironmentPaths {
    pub windows_dir: PathBuf,
    pub system32: PathBuf,
    /// `<설치 폴더>\update-staging\tmp` — NSIS 가 플러그인 DLL 을 푸는 곳이라 관리자 전용이어야 한다(K5).
    pub temp: PathBuf,
    /// (변수 이름, 알려진 폴더). 이름은 고정 목록(KNOWN_FOLDER_VARIABLES)의 것뿐이고, 얻지 못한 폴더는 빠진다.
    pub folders: Vec<(&'static str, PathBuf)>,
}

fn drive_of(path: &Path) -> Option<OsString> {
    match path.components().next()? {
        Component::Prefix(p) => match p.kind() {
            Prefix::Disk(d) | Prefix::VerbatimDisk(d) => Some(OsString::from(format!("{}:", d as char))),
            _ => None,
        },
        _ => None,
    }
}

fn installer_environment(paths: &InstallerEnvironmentPaths) -> Vec<(String, OsString)> {
    let mut search_path = OsString::new();
    for (i, dir) in [
        paths.system32.clone(),
        paths.system32.join("Wbem"),
        paths.system32.join("WindowsPowerShell").join("v1.0"),
    ]
    .iter()
    .enumerate()
    {
        if i > 0 {
            search_path.push(";");
        }
        search_path.push(dir.as_os_str());
    }
    let mut vars: Vec<(String, OsString)> = vec![
        ("SystemRoot".into(), paths.windows_dir.clone().into_os_string()),
        ("windir".into(), paths.windows_dir.clone().into_os_string()),
        ("ComSpec".into(), paths.system32.join("cmd.exe").into_os_string()),
        ("PATH".into(), search_path),
        ("PATHEXT".into(), OsString::from(PATHEXT_VALUE)),
        ("TEMP".into(), paths.temp.clone().into_os_string()),
        ("TMP".into(), paths.temp.clone().into_os_string()),
    ];
    if let Some(drive) = drive_of(&paths.windows_dir) {
        vars.push(("SystemDrive".into(), drive));
    }
    vars.extend(paths.folders.iter().map(|(name, dir)| ((*name).to_string(), dir.clone().into_os_string())));
    vars
}

/// CreateProcessW(CREATE_UNICODE_ENVIRONMENT) 의 환경 블록: `이름=값\0` 들을 이름의 대소문자 무시 순으로, 끝에 `\0` 하나 더.
fn environment_block(vars: &[(String, OsString)]) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    let mut sorted: Vec<&(String, OsString)> = vars.iter().collect();
    sorted.sort_by_key(|(name, _)| name.to_ascii_uppercase());
    let mut block = Vec::new();
    for (name, value) in sorted {
        block.extend(name.encode_utf16());
        block.push(u16::from(b'='));
        block.extend(value.encode_wide());
        block.push(0);
    }
    block.push(0);
    block
}

pub(crate) fn installer_environment_block(paths: &InstallerEnvironmentPaths) -> Vec<u16> {
    environment_block(&installer_environment(paths))
}

fn remove_if_exists(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// 관리자 전용 폴더에 새로 쓴다 — 이전 것은 지우고 `create_new`, 미리 놓인 파일 · 링크를 따라 쓰지 않게(SU7).
fn write_new_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    remove_if_exists(path)?;
    let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(path)?;
    file.write_all(bytes)
}

fn write_staged_installer(staging: &Path, bytes: &[u8]) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(staging)?;
    let path = staging.join(STAGED_INSTALLER_FILE);
    write_new_file(&path, bytes)?;
    Ok(path)
}

fn write_result(staging: &Path, result: &UpdateHelperResult) -> std::io::Result<()> {
    let body = serde_json::to_vec(result)?;
    std::fs::create_dir_all(staging)?;
    write_new_file(&staging.join(RESULT_FILE), &body)
}

fn finish(staging: &Path, nonce: Option<&str>, outcome: UpdateHelperOutcome, exit_code: i32) -> i32 {
    let result = UpdateHelperResult { nonce: nonce.map(str::to_string), outcome };
    match write_result(staging, &result) {
        Ok(()) => exit_code,
        // 거절은 사유 코드가 더 많은 것을 말한다 — 결과 파일을 못 쓴 것은 시작된 경우에만 따로 알린다.
        Err(_) if exit_code == 0 => EXIT_RESULT_WRITE_FAILED,
        Err(_) => exit_code,
    }
}

/// 앱 진입점(lib.rs run)이 가장 먼저 부른다. `--gpv-apply-update` 로 띄워진 경우에만 Some(종료 코드) — 창 · 플러그인 없이 끝난다.
pub(crate) fn run_update_elevated_helper() -> Option<i32> {
    // args() 는 UTF-16 이 깨진 인자에서 패닉한다 — 평범한 앱 실행이 여기서 죽으면 안 되니 args_os 로 깃발만 본다.
    // 뒤따르는 인자는 읽지 않는다: 작업 동작의 인자는 이 깃발 하나로 고정이다(§5).
    if std::env::args_os().nth(1).as_deref() != Some(OsStr::new(APPLY_UPDATE_FLAG)) {
        return None;
    }
    Some(apply_update_as_admin())
}

/// 설계서 §6 의 순서 그대로. 순서는 cargo 테스트(update_helper_checks_run_in_order)가 소스로 지킨다.
fn apply_update_as_admin() -> i32 {
    use UpdateHelperRejection as R;
    // ① · ② 의 거절은 결과 파일을 쓰지 않는다 — 승격이 아니면 쓸 수 없고, Program Files 밖이면 그 폴더를 사용자가 쓸 수 있다(K12).
    if !process_is_elevated() {
        return R::NotElevated.exit_code();
    }
    let Some(exe) = current_exe_if_under_program_files() else {
        return R::OutsideProgramFiles.exit_code();
    };
    let Some(install_dir) = exe.parent() else {
        return R::OutsideProgramFiles.exit_code();
    };
    let staging = install_dir.join(STAGING_DIR);
    let reject = |nonce: Option<&str>, reason: R| finish(&staging, nonce, UpdateHelperOutcome::Rejected { reason }, reason.exit_code());

    let Some(request_dir) = update_request_dir() else {
        return reject(None, R::RequestUnreadable);
    };
    let request = match read_update_request(&request_dir.join(UPDATE_REQUEST_FILE)) {
        Ok(request) => request,
        Err(reason) => return reject(None, reason),
    };
    let nonce = Some(request.nonce.as_str());
    let bytes = match read_bounded(&request_dir.join(PENDING_INSTALLER_FILE), INSTALLER_MAX_BYTES) {
        Ok(Some(bytes)) => bytes,
        Ok(None) => return reject(nonce, R::InstallerTooLarge),
        Err(_) => return reject(nonce, R::InstallerUnreadable),
    };
    if !verify_update_signature(&bytes, &request.signature, env!("GPV_UPDATER_PUBKEY")) {
        return reject(nonce, R::SignatureMismatch);
    }
    let staged = match write_staged_installer(&staging, &bytes) {
        Ok(path) => path,
        Err(_) => return reject(nonce, R::StagingWriteFailed),
    };
    let (Some(candidate), Some(current)) = (read_product_version(&staged), read_product_version(&exe)) else {
        return reject(nonce, R::VersionUnreadable);
    };
    if !version_is_newer(candidate, current) {
        return reject(nonce, R::VersionNotNewer);
    }
    let temp = staging.join(STAGING_TEMP_DIR);
    if std::fs::create_dir_all(&temp).is_err() {
        return reject(nonce, R::StagingWriteFailed);
    }
    let Some(paths) = installer_environment_paths(temp) else {
        return reject(nonce, R::LaunchFailed);
    };
    if launch_installer(&staged, &paths.system32, &installer_environment_block(&paths)).is_err() {
        return reject(nonce, R::LaunchFailed);
    }
    finish(&staging, nonce, UpdateHelperOutcome::Started, 0)
}

// ─────────────────────────────── Win32 ───────────────────────────────

/// 설치 프로그램 환경에 넣는 알려진 폴더(§6-8 의 "Program Files 류 · 사용자 프로필 류").
const KNOWN_FOLDER_VARIABLES: [(&str, GUID); 12] = [
    ("ProgramFiles", FOLDERID_ProgramFiles),
    ("ProgramW6432", FOLDERID_ProgramFilesX64),
    ("ProgramFiles(x86)", FOLDERID_ProgramFilesX86),
    ("CommonProgramFiles", FOLDERID_ProgramFilesCommon),
    ("CommonProgramW6432", FOLDERID_ProgramFilesCommonX64),
    ("CommonProgramFiles(x86)", FOLDERID_ProgramFilesCommonX86),
    ("ProgramData", FOLDERID_ProgramData),
    ("ALLUSERSPROFILE", FOLDERID_ProgramData),
    ("PUBLIC", FOLDERID_Public),
    ("USERPROFILE", FOLDERID_Profile),
    ("APPDATA", FOLDERID_RoamingAppData),
    ("LOCALAPPDATA", FOLDERID_LocalAppData),
];

fn wide(s: &OsStr) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    s.encode_wide().chain(std::iter::once(0)).collect()
}

/// NUL 로 끝나는 UTF-16 문자열 포인터 → OsString.
///
/// # Safety
/// `p` 는 null 이 아니고 NUL 로 끝나는 유효한 UTF-16 버퍼를 가리켜야 한다.
pub(crate) unsafe fn os_string_from_wide_ptr(p: *const u16) -> OsString {
    use std::os::windows::ffi::OsStringExt;
    let mut len = 0;
    // SAFETY: 호출자가 NUL 종료를 보장한다.
    while unsafe { *p.add(len) } != 0 {
        len += 1;
    }
    // SAFETY: 위에서 센 길이만큼은 유효하다.
    OsString::from_wide(unsafe { std::slice::from_raw_parts(p, len) })
}

fn known_folder(id: &GUID) -> Option<PathBuf> {
    use windows_sys::Win32::System::Com::CoTaskMemFree;
    use windows_sys::Win32::UI::Shell::SHGetKnownFolderPath;
    let mut raw: windows_sys::core::PWSTR = std::ptr::null_mut();
    // SAFETY: id 는 유효한 GUID, 토큰 null = 이 프로세스의 사용자, 플래그 0 = 기본.
    let hr = unsafe { SHGetKnownFolderPath(id, 0, std::ptr::null_mut(), &mut raw) };
    let path = (hr >= 0 && !raw.is_null()).then(|| {
        // SAFETY: 성공한 SHGetKnownFolderPath 는 NUL 로 끝나는 문자열을 돌려준다.
        PathBuf::from(unsafe { os_string_from_wide_ptr(raw) })
    });
    // SAFETY: 실패해도 CoTaskMemFree 로 풀어야 한다(문서) — null 은 무시된다.
    unsafe { CoTaskMemFree(raw.cast()) };
    path
}

fn path_from_system_call(call: impl FnOnce(*mut u16, u32) -> u32) -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    let mut buf = vec![0u16; 32_768];
    let n = call(buf.as_mut_ptr(), buf.len() as u32) as usize;
    (n > 0 && n < buf.len()).then(|| PathBuf::from(OsString::from_wide(&buf[..n])))
}

fn system32_dir() -> Option<PathBuf> {
    use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
    // SAFETY: 버퍼와 그 길이를 그대로 넘긴다.
    path_from_system_call(|buf, len| unsafe { GetSystemDirectoryW(buf, len) })
}

fn windows_dir() -> Option<PathBuf> {
    use windows_sys::Win32::System::SystemInformation::GetSystemWindowsDirectoryW;
    // GetWindowsDirectoryW 는 터미널 서비스에서 TS 를 모르는 앱에 사용자별 폴더를 줄 수 있다 — 공유 Windows 폴더를 묻는다.
    // SAFETY: 버퍼와 그 길이를 그대로 넘긴다.
    path_from_system_call(|buf, len| unsafe { GetSystemWindowsDirectoryW(buf, len) })
}

fn installer_environment_paths(temp: PathBuf) -> Option<InstallerEnvironmentPaths> {
    Some(InstallerEnvironmentPaths {
        windows_dir: windows_dir()?,
        system32: system32_dir()?,
        temp,
        folders: KNOWN_FOLDER_VARIABLES
            .iter()
            .filter_map(|(name, id)| known_folder(id).map(|dir| (*name, dir)))
            .collect(),
    })
}

/// `<앱 로컬 데이터>\update` — 앱(일반 권한, 단계 B)이 요청을 쓰는 곳도 이 함수로 얻는다. Tauri 의 `app_local_data_dir` 과
/// 같은 경로다: `dirs::data_local_dir()`(= FOLDERID_LocalAppData) + 식별자(tauri-2.11.2 path/desktop.rs). 식별자는 build.rs 가
/// 실제로 쓰인 Tauri 설정에서 넣는다.
pub(crate) fn update_request_dir() -> Option<PathBuf> {
    known_folder(&FOLDERID_LocalAppData).map(|dir| dir.join(env!("GPV_APP_IDENTIFIER")).join(UPDATE_REQUEST_DIR))
}

/// 앱이 결과를 기다리는 파일 — `<설치 폴더>\update-staging\result.json`. Program Files 밖이면 조용한 경로가 없다(K10).
pub(crate) fn update_result_path() -> Option<PathBuf> {
    Some(current_exe_if_under_program_files()?.parent()?.join(STAGING_DIR).join(RESULT_FILE))
}

fn program_files_roots() -> Vec<PathBuf> {
    [FOLDERID_ProgramFiles, FOLDERID_ProgramFilesX64, FOLDERID_ProgramFilesX86]
        .iter()
        .filter_map(known_folder)
        .collect()
}

/// 지금 도는 exe 의 경로 — Program Files 아래일 때만(K10).
pub(crate) fn current_exe_if_under_program_files() -> Option<PathBuf> {
    // current_exe 는 GetModuleFileNameW 다 — 환경과 무관하다.
    let exe = std::env::current_exe().ok()?;
    is_under_program_files(&exe, &program_files_roots()).then_some(exe)
}

/// 이 프로세스의 토큰으로 `f` 를 부르고 토큰을 닫는다. 토큰을 못 열면 None.
pub(crate) fn with_process_token<T>(f: impl FnOnce(HANDLE) -> Option<T>) -> Option<T> {
    use windows_sys::Win32::Security::TOKEN_QUERY;
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    let mut token: HANDLE = std::ptr::null_mut();
    // SAFETY: GetCurrentProcess 는 닫지 않는 의사 핸들, token 은 성공 시에만 채워진다.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return None;
    }
    let out = f(token);
    // SAFETY: 위에서 연 핸들을 한 번만 닫는다.
    unsafe { CloseHandle(token) };
    out
}

pub(crate) fn process_is_elevated() -> bool {
    use windows_sys::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION};
    with_process_token(|token| {
        let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
        let mut len = 0u32;
        // SAFETY: 출력 버퍼는 TOKEN_ELEVATION 크기 그대로다.
        let ok = unsafe {
            GetTokenInformation(
                token,
                TokenElevation,
                (&mut elevation as *mut TOKEN_ELEVATION).cast(),
                std::mem::size_of::<TOKEN_ELEVATION>() as u32,
                &mut len,
            )
        } != 0;
        Some(ok && elevation.TokenIsElevated != 0)
    })
    .unwrap_or(false)
}

fn read_product_version(path: &Path) -> Option<ProductVersion> {
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW, VS_FIXEDFILEINFO,
    };
    let w = wide(path.as_os_str());
    let mut handle = 0u32;
    // SAFETY: w 는 NUL 로 끝나는 경로.
    let size = unsafe { GetFileVersionInfoSizeW(w.as_ptr(), &mut handle) };
    if size == 0 {
        return None;
    }
    let mut data = vec![0u64; (size as usize).div_ceil(8)];
    // SAFETY: data 는 size 바이트 이상이다.
    if unsafe { GetFileVersionInfoW(w.as_ptr(), 0, size, data.as_mut_ptr().cast()) } == 0 {
        return None;
    }
    let root = wide(OsStr::new("\\"));
    let mut p: *mut core::ffi::c_void = std::ptr::null_mut();
    let mut len = 0u32;
    // SAFETY: data 는 GetFileVersionInfoW 가 채운 블록, 결과 포인터는 그 안을 가리킨다.
    let ok = unsafe { VerQueryValueW(data.as_ptr().cast(), root.as_ptr(), &mut p, &mut len) } != 0;
    if !ok || p.is_null() || (len as usize) < std::mem::size_of::<VS_FIXEDFILEINFO>() {
        return None;
    }
    // SAFETY: 루트 질의는 VS_FIXEDFILEINFO 를 가리키고 길이를 위에서 확인했다. 정렬은 read_unaligned 로 피한다.
    let info = unsafe { std::ptr::read_unaligned(p.cast::<VS_FIXEDFILEINFO>()) };
    product_version_from_fixed_info(info.dwSignature, info.dwProductVersionMS, info.dwProductVersionLS)
}

/// 사본을 띄운다 — 인자 고정 · 작업 폴더 System32 · 새로 짠 환경 · 핸들 상속 끔(§6-8). 프로세스가 만들어지면 Ok.
/// 기다리지 않는다: 설치 프로그램은 앱이 끝나기를 기다린다(installer-hooks.nsh 의 업데이트 모드 대기).
fn launch_installer(installer: &Path, working_dir: &Path, env_block: &[u16]) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::System::Threading::{
        CreateProcessW, CREATE_UNICODE_ENVIRONMENT, PROCESS_INFORMATION, STARTUPINFOW,
    };
    let application = wide(installer.as_os_str());
    let mut command_line: Vec<u16> =
        installer_command_line(installer).encode_wide().chain(std::iter::once(0)).collect();
    let cwd = wide(working_dir.as_os_str());
    // SAFETY: 두 구조체는 0 으로 시작해 필요한 필드만 채운다(Win32 관례).
    let mut startup: STARTUPINFOW = unsafe { std::mem::zeroed() };
    startup.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
    let mut info: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: 문자열 · 환경 버퍼는 호출이 끝날 때까지 산다. command_line 은 CreateProcessW 가 고쳐 쓸 수 있는 가변 버퍼,
    // 환경 블록은 CREATE_UNICODE_ENVIRONMENT 형식(이중 NUL 종료)이다. 핸들 상속 끔(FALSE).
    let ok = unsafe {
        CreateProcessW(
            application.as_ptr(),
            command_line.as_mut_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            0,
            CREATE_UNICODE_ENVIRONMENT,
            env_block.as_ptr().cast(),
            cwd.as_ptr(),
            &startup,
            &mut info,
        )
    };
    if ok == 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: 성공한 CreateProcessW 가 준 두 핸들을 한 번씩 닫는다.
    unsafe {
        CloseHandle(info.hThread);
        CloseHandle(info.hProcess);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 시험용 키로 서명한 37바이트 파일 — 릴리스 키와 무관하다.
    const FIXTURE_DATA: &[u8] = b"gitpervisor update signature fixture\n";
    const FIXTURE_PUBKEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IDE1MDRFMDBBMUUzMzVFNTAKUldSUVhqTWVDdUFFRmU3WlRxdm1uZVo2ZGtreE9jQzNEYzY0Y09ZTHZNd2R1WXhRZnUzVmd4eGQK";
    const FIXTURE_SIGNATURE: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIHRhdXJpIHNlY3JldCBrZXkKUlVSUVhqTWVDdUFFRlhYS3BHMXBzM3U0cHQ2U1pDc3VydXI5WU96OEZJYS84emNONFE3L3lIYzdjYTlvOEtqOHNWTnJoUE5MNHdtOVFzaVZrR3owRnoyNW1GZSt4QkNzU0FJPQp0cnVzdGVkIGNvbW1lbnQ6IHRpbWVzdGFtcDoxNzk2NjI0Njg5CWZpbGU6Zml4dHVyZS5iaW4KYW1qbUZwT1M5bFpCTXpKYTRMMmhUa2tHeU9rWVQzL0lOT0lKaENIZXBPUHAzK2txZUZ6K05tUUswV0I4YSt3a1ZGbjFidzFMc3ZVbkt4ajBmOUwvQlE9PQo=";

    fn tauri_conf() -> serde_json::Value {
        serde_json::from_str(include_str!("../tauri.conf.json")).expect("tauri.conf.json 파싱")
    }

    fn release_pubkey() -> String {
        tauri_conf()["plugins"]["updater"]["pubkey"].as_str().expect("pubkey").to_string()
    }

    #[test]
    fn update_helper_signature_accepts_only_the_signed_bytes_and_key() {
        assert_eq!(FIXTURE_DATA.len(), 37);
        assert!(verify_update_signature(FIXTURE_DATA, FIXTURE_SIGNATURE, FIXTURE_PUBKEY));
        let mut tampered = FIXTURE_DATA.to_vec();
        tampered[0] ^= 1;
        assert!(!verify_update_signature(&tampered, FIXTURE_SIGNATURE, FIXTURE_PUBKEY));
        assert!(!verify_update_signature(FIXTURE_DATA, FIXTURE_SIGNATURE, &release_pubkey()));
        assert!(!verify_update_signature(FIXTURE_DATA, "not base64!", FIXTURE_PUBKEY));
        assert!(!verify_update_signature(FIXTURE_DATA, FIXTURE_SIGNATURE, "not base64!"));
        assert!(!verify_update_signature(FIXTURE_DATA, "", FIXTURE_PUBKEY));
    }

    /// build.rs 가 박은 값이 설정 파일과 같다(TAURI_CONFIG 없이 도는 cargo test 에서) — 플러그인과 도우미의 키가 갈리지 않게.
    #[test]
    fn update_helper_embedded_config_matches_tauri_conf() {
        assert_eq!(env!("GPV_UPDATER_PUBKEY"), release_pubkey());
        assert_eq!(env!("GPV_APP_IDENTIFIER"), tauri_conf()["identifier"].as_str().expect("identifier"));
    }

    /// 설계서 §11.1: minimumWebview2Version 을 켜면 승격된 설치 프로그램이 HKCU(사용자 쓰기 가능)의 경로를 관리자 권한으로
    /// 실행하는 분기가 열린다. 조용한 경로를 두는 한 이 설정을 쓰지 않는다.
    #[test]
    fn update_helper_tauri_conf_has_no_minimum_webview2_version() {
        assert!(!include_str!("../tauri.conf.json").contains("minimumWebview2Version"));
    }

    #[test]
    fn update_helper_request_parsing() {
        let ok = parse_update_request(br#"{"nonce":"abc-123","signature":"c2ln","extra":{"path":"C:\\evil.exe"}}"#);
        assert_eq!(ok, Ok(UpdateRequest { nonce: "abc-123".into(), signature: "c2ln".into() }));
        let malformed = Err(UpdateHelperRejection::RequestMalformed);
        for bad in [
            r#"{"nonce":"","signature":"s"}"#,
            r#"{"nonce":"../x","signature":"s"}"#,
            r#"{"nonce":"a b","signature":"s"}"#,
            r#"{"nonce":"ä","signature":"s"}"#,
            r#"{"nonce":"abc"}"#,
            r#"{"signature":"s"}"#,
            "not json",
        ] {
            assert_eq!(parse_update_request(bad.as_bytes()), malformed, "{bad}");
        }
        let long = format!(r#"{{"nonce":"{}","signature":"s"}}"#, "a".repeat(65));
        assert_eq!(parse_update_request(long.as_bytes()), malformed);
        let max = format!(r#"{{"nonce":"{}","signature":"s"}}"#, "a".repeat(64));
        assert!(parse_update_request(max.as_bytes()).is_ok());
        // 상한을 넘는 입력은 내용이 멀쩡해도 거절한다.
        let big = format!(r#"{{"nonce":"a","signature":"s","pad":"{}"}}"#, "x".repeat(REQUEST_MAX_BYTES as usize));
        assert_eq!(parse_update_request(big.as_bytes()), malformed);
    }

    #[test]
    fn update_helper_bounded_read_stops_at_limit() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("f.bin");
        std::fs::write(&path, [7u8; 10]).expect("write");
        assert_eq!(read_bounded(&path, 10).expect("read"), Some(vec![7u8; 10]));
        assert_eq!(read_bounded(&path, 9).expect("read"), None);
        assert!(read_bounded(&dir.path().join("missing"), 10).is_err());
    }

    #[test]
    fn update_helper_version_must_be_strictly_newer() {
        assert!(!version_is_newer([0, 23, 0, 0], [0, 23, 0, 0]));
        assert!(!version_is_newer([0, 22, 9, 0], [0, 23, 0, 0]));
        assert!(!version_is_newer([0, 23, 0, 0], [0, 23, 0, 1]));
        assert!(version_is_newer([0, 23, 1, 0], [0, 23, 0, 0]));
        assert!(version_is_newer([1, 0, 0, 0], [0, 99, 99, 99]));
        assert!(version_is_newer([0, 23, 0, 1], [0, 23, 0, 0]));
    }

    #[test]
    fn update_helper_fixed_info_decoding() {
        assert_eq!(product_version_from_fixed_info(0xFEEF_04BD, 0x0000_0017, 0x0002_0001), Some([0, 23, 2, 1]));
        assert_eq!(product_version_from_fixed_info(0, 0x0000_0017, 0), None);
    }

    #[test]
    fn update_helper_program_files_check() {
        let roots = vec![PathBuf::from(r"C:\Program Files"), PathBuf::from(r"C:\Program Files (x86)")];
        let yes = |p: &str| is_under_program_files(Path::new(p), &roots);
        assert!(yes(r"C:\Program Files\Gitpervisor\gitpervisor.exe"));
        assert!(yes(r"c:\PROGRAM FILES\gitpervisor\GITPERVISOR.EXE"));
        assert!(yes(r"C:\Program Files (x86)\Gitpervisor\gitpervisor.exe"));
        assert!(yes(r"\\?\C:\Program Files\Gitpervisor\gitpervisor.exe"));
        assert!(!yes(r"C:\Program Files Evil\Gitpervisor\gitpervisor.exe"));
        assert!(!yes(r"C:\Program Files\..\Users\me\gitpervisor.exe"));
        assert!(!yes(r"C:\Program Files\.\x\..\..\Users\gitpervisor.exe"));
        assert!(!yes(r"C:\Program Files"));
        assert!(!yes(r"D:\Program Files\Gitpervisor\gitpervisor.exe"));
        assert!(!yes(r"C:\Users\me\AppData\Local\Gitpervisor\gitpervisor.exe"));
        assert!(!yes(r"Program Files\Gitpervisor\gitpervisor.exe"));
        assert!(!yes(r"\\server\share\Program Files\gitpervisor.exe"));
        assert!(!yes(r"C:Program Files\Gitpervisor\gitpervisor.exe"));
        // 드라이브 루트만인 항목은 기준이 될 수 없다.
        assert!(!is_under_program_files(Path::new(r"C:\Users\me\g.exe"), &[PathBuf::from(r"C:\")]));
        assert!(!is_under_program_files(Path::new(r"C:\Program Files\G\g.exe"), &[]));
        assert!(same_path_ignoring_case(Path::new(r"C:\Program Files\G\g.exe"), Path::new(r"c:\program files\g\G.EXE")));
        assert!(!same_path_ignoring_case(Path::new(r"C:\Program Files\G\g.exe"), Path::new(r"C:\Program Files\G\h.exe")));
    }

    #[test]
    fn update_helper_environment_uses_only_given_paths() {
        let paths = InstallerEnvironmentPaths {
            windows_dir: PathBuf::from(r"Q:\Win"),
            system32: PathBuf::from(r"Q:\Win\Sys"),
            temp: PathBuf::from(r"R:\stage\tmp"),
            folders: vec![("ProgramFiles", PathBuf::from(r"S:\PF")), ("USERPROFILE", PathBuf::from(r"T:\me"))],
        };
        let vars = installer_environment(&paths);
        let mut names: Vec<&str> = vars.iter().map(|(n, _)| n.as_str()).collect();
        names.sort_unstable();
        assert_eq!(
            names,
            ["ComSpec", "PATH", "PATHEXT", "ProgramFiles", "SystemDrive", "SystemRoot", "TEMP", "TMP", "USERPROFILE", "windir"]
        );
        let get = |name: &str| vars.iter().find(|(n, _)| n == name).map(|(_, v)| v.to_string_lossy().into_owned());
        assert_eq!(get("PATH").as_deref(), Some(r"Q:\Win\Sys;Q:\Win\Sys\Wbem;Q:\Win\Sys\WindowsPowerShell\v1.0"));
        assert_eq!(get("TEMP").as_deref(), Some(r"R:\stage\tmp"));
        assert_eq!(get("TMP").as_deref(), Some(r"R:\stage\tmp"));
        assert_eq!(get("ComSpec").as_deref(), Some(r"Q:\Win\Sys\cmd.exe"));
        assert_eq!(get("SystemDrive").as_deref(), Some("Q:"));
        // 값은 넘겨받은 경로(또는 고정 상수)에서만 나온다 — 이 프로세스의 환경이 섞이지 않는다.
        for (name, value) in &vars {
            let value = value.to_string_lossy();
            let from_input = ["Q:", r"R:\stage\tmp", r"S:\PF", r"T:\me"].iter().any(|root| value.starts_with(root));
            assert!(from_input || value == PATHEXT_VALUE, "{name}={value}");
        }

        let block = environment_block(&vars);
        assert_eq!(&block[block.len() - 2..], &[0, 0]);
        let text = String::from_utf16(&block[..block.len() - 2]).expect("utf16");
        let entries: Vec<&str> = text.split('\0').collect();
        assert_eq!(entries.len(), vars.len());
        let keys: Vec<String> = entries.iter().map(|e| e.split('=').next().unwrap_or("").to_ascii_uppercase()).collect();
        let mut sorted = keys.clone();
        sorted.sort();
        assert_eq!(keys, sorted);
        assert!(entries.contains(&r"TEMP=R:\stage\tmp"));
    }

    #[test]
    fn update_helper_command_line_is_fixed() {
        assert_eq!(
            installer_command_line(Path::new(r"C:\Program Files\Gitpervisor\update-staging\Gitpervisor-update-setup.exe")),
            OsString::from(r#""C:\Program Files\Gitpervisor\update-staging\Gitpervisor-update-setup.exe" /P /R /UPDATE"#)
        );
    }

    #[test]
    fn update_helper_result_serialization() {
        let started = UpdateHelperResult { nonce: Some("n-1".into()), outcome: UpdateHelperOutcome::Started };
        assert_eq!(serde_json::to_string(&started).expect("json"), r#"{"nonce":"n-1","outcome":"started"}"#);
        let rejected = UpdateHelperResult {
            nonce: Some("n-1".into()),
            outcome: UpdateHelperOutcome::Rejected { reason: UpdateHelperRejection::SignatureMismatch },
        };
        let json = serde_json::to_string(&rejected).expect("json");
        assert_eq!(json, r#"{"nonce":"n-1","outcome":"rejected","reason":"signatureMismatch"}"#);
        assert_eq!(serde_json::from_str::<UpdateHelperResult>(&json).expect("parse"), rejected);
        let anonymous = UpdateHelperResult {
            nonce: None,
            outcome: UpdateHelperOutcome::Rejected { reason: UpdateHelperRejection::RequestMalformed },
        };
        let json = serde_json::to_string(&anonymous).expect("json");
        assert_eq!(json, r#"{"outcome":"rejected","reason":"requestMalformed"}"#);
        assert_eq!(serde_json::from_str::<UpdateHelperResult>(&json).expect("parse"), anonymous);

        // write_result 는 이전 결과를 지우고 새로 쓴다.
        let dir = tempfile::tempdir().expect("tempdir");
        let staging = dir.path().join(STAGING_DIR);
        write_result(&staging, &started).expect("first");
        write_result(&staging, &rejected).expect("second");
        let written = std::fs::read_to_string(staging.join(RESULT_FILE)).expect("read");
        assert_eq!(serde_json::from_str::<UpdateHelperResult>(&written).expect("parse"), rejected);
    }

    #[test]
    fn update_helper_exit_codes_are_distinct() {
        use UpdateHelperRejection as R;
        let all = [
            R::NotElevated,
            R::OutsideProgramFiles,
            R::RequestUnreadable,
            R::RequestMalformed,
            R::InstallerUnreadable,
            R::InstallerTooLarge,
            R::SignatureMismatch,
            R::VersionUnreadable,
            R::VersionNotNewer,
            R::StagingWriteFailed,
            R::LaunchFailed,
        ];
        let mut codes: Vec<i32> = all.iter().map(|r| r.exit_code()).collect();
        codes.push(EXIT_RESULT_WRITE_FAILED);
        codes.push(0);
        let unique: std::collections::BTreeSet<i32> = codes.iter().copied().collect();
        assert_eq!(unique.len(), codes.len());
    }

    fn source_body() -> &'static str {
        let src = include_str!("update_elevated_helper.rs");
        src.find("#[cfg(test)]").map_or(src, |at| &src[..at])
    }

    /// `fn <name>` 부터 그 함수를 닫는 첫 `\n}\n` 까지(최상위 함수만).
    fn function_body<'a>(src: &'a str, name: &str) -> &'a str {
        let start = src.find(&format!("fn {name}(")).unwrap_or_else(|| panic!("fn {name} 없음"));
        let rest = &src[start..];
        &rest[..rest.find("\n}\n").unwrap_or(rest.len())]
    }

    fn code_lines(src: &str) -> String {
        src.lines().filter(|l| !l.trim_start().starts_with("//")).collect::<Vec<_>>().join("\n")
    }

    /// §6 의 검사가 빠지거나 순서가 뒤바뀌면 빨개진다. 토큰이 사라져도 빨갛다(appears_in_order).
    #[test]
    fn update_helper_checks_run_in_order() {
        use crate::update_apply::appears_in_order;
        let body = code_lines(function_body(source_body(), "apply_update_as_admin"));
        for (first, then) in [
            ("process_is_elevated()", "current_exe_if_under_program_files()"),
            ("current_exe_if_under_program_files()", "read_update_request("),
            ("read_update_request(", "read_bounded("),
            ("verify_update_signature(", "write_staged_installer("),
            ("write_staged_installer(", "version_is_newer("),
            ("version_is_newer(", "launch_installer("),
        ] {
            assert!(appears_in_order(&body, first, then), "apply_update_as_admin: {first} 가 {then} 보다 앞이어야 한다");
        }
        // 실행 경로는 launch_installer 하나뿐이다 — 검사를 건너뛰는 두 번째 CreateProcessW 가 생기면 잡는다.
        assert_eq!(code_lines(source_body()).matches("CreateProcessW(").count(), 1);
        assert!(code_lines(function_body(source_body(), "launch_installer")).contains("CreateProcessW("));
    }

    /// 작업이 띄운 프로세스의 환경은 사용자가 바꿀 수 있다 — 이 파일은 환경변수를 읽지 않는다(§6).
    #[test]
    fn update_helper_never_reads_environment_variables() {
        let body = source_body();
        for needle in [concat!("std::env::", "var"), concat!("env::", "var_os"), concat!("temp_", "dir(")] {
            assert!(!body.contains(needle), "update_elevated_helper.rs 본문에 {needle} 가 있다");
        }
    }
}
