//! Cisco 가 배포한 OpenH264 바이너리(H.264 특허 사용료를 Cisco 가 내는 유일한 길 — 그 바이너리를 최종 사용자의 기기가 Cisco 서버에서
//! 직접 받을 때뿐이다). 받는 일은 메인 앱이, 로드는 도우미의 캡쳐 자식이 한다 — 여기는 둘이 같이 보는 표와 판정만 둔다.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// 메인 앱이 net 자식에 넘기고(net → 도우미 → 캡쳐 자식이 물려받는다) 도우미가 읽는 환경 변수 — 라이브러리 파일의 절대 경로.
/// 파일이 아직 없어도 늘 넘긴다: 파일 유무가 곧 켬 · 끔이다.
pub const GPV_OPENH264_LIB: &str = "GPV_OPENH264_LIB";

/// 받는 판. openh264-sys2 의 `from_blob_path` 가 아는 해시(그 크레이트의 `src/blobs/hashes-2.7.0.txt`)와 같은 판이어야 로드된다.
pub const CISCO_OPENH264_VERSION: &str = "2.7.0";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CiscoOpenh264Binary {
    pub file_name: &'static str,
    /// 풀린 라이브러리의 SHA-256(소문자 16진).
    pub sha256: &'static str,
}

/// `(std::env::consts::OS, std::env::consts::ARCH)` 의 Cisco 바이너리. 표에 없는 조합(32비트 등)은 None — 그 PC 는 소프트웨어 인코더가 없다.
pub fn cisco_openh264_binary(os: &str, arch: &str) -> Option<CiscoOpenh264Binary> {
    let (file_name, sha256) = match (os, arch) {
        ("windows", "x86_64") => ("openh264-2.7.0-win64.dll", "0ef5e7f3b38753b15c13afa0418d4d7805fa228e6adfd3e425bbf758cff1c288"),
        ("windows", "aarch64") => ("openh264-2.7.0-win-arm64.dll", "2f8f11a40d1450fd5c7afc1c5e38b9f6ba6c95c47582845b16c0bfe154ed75a4"),
        ("linux", "x86_64") => ("libopenh264-2.7.0-linux64.8.so", "1522f873a482923c5ec018a4415e1866898197528828c50f90fd300c94620df3"),
        ("linux", "aarch64") => ("libopenh264-2.7.0-linux-arm64.8.so", "9ac664b0154fd0868491c2a904397b8a05779874c0603b8b1f16ad15de1ffd82"),
        ("macos", "aarch64") => ("libopenh264-2.7.0-mac-arm64.dylib", "2e1ae3cd10c08328ca03a1f304fd2a1a2a7e5658c6d5a8582101a963f7995ef0"),
        ("macos", "x86_64") => ("libopenh264-2.7.0-mac-x64.dylib", "31d38bcbe9348e9b44ca38dd08fa1e2af79ffce6521276449ef05e3cd39136f4"),
        _ => return None,
    };
    Some(CiscoOpenh264Binary { file_name, sha256 })
}

/// 이 빌드가 도는 OS · 아키텍처의 Cisco 바이너리.
pub fn cisco_openh264_binary_for_this_build() -> Option<CiscoOpenh264Binary> {
    cisco_openh264_binary(std::env::consts::OS, std::env::consts::ARCH)
}

/// 받는 주소 — Cisco 서버에서 직접(조건 ①). 우리 설치본 · 서버에 다시 싣지 않는다.
pub fn cisco_openh264_download_url(binary: CiscoOpenh264Binary) -> String {
    format!("https://ciscobinary.openh264.org/{}.bz2", binary.file_name)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CiscoOpenh264Unusable {
    /// SYSTEM · 관리자 · root 프로세스. 사용자가 쓸 수 있는 폴더의 라이브러리를 이 권한으로 로드하면 권한 상승 통로다 — 해시를 본 뒤
    /// 로드하기 전에 파일 · 정션을 바꿔칠 수 있다.
    PrivilegedProcess,
    /// `GPV_OPENH264_LIB` 가 없거나 비었다(메인 앱 밖에서 띄운 도우미).
    NotConfigured,
    /// 상대 경로다 — Windows 의 LoadLibrary 는 상대 경로를 검색 경로로 풀어, 해시를 맞춘 파일과 로드하는 파일이 달라질 수 있다.
    NotAbsolute(PathBuf),
    /// 경로는 받았지만 파일이 없다 — 아직 받지 않았거나 사용자가 껐다.
    Missing(PathBuf),
}

impl std::fmt::Display for CiscoOpenh264Unusable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::PrivilegedProcess => f.write_str("this process is privileged (SYSTEM, administrator or root), so it never loads the OpenH264 library"),
            Self::NotConfigured => write!(f, "{GPV_OPENH264_LIB} is not set, so there is no OpenH264 library to load"),
            Self::NotAbsolute(path) => write!(f, "{GPV_OPENH264_LIB} is not an absolute path, so it is not loaded: {}", path.display()),
            Self::Missing(path) => write!(f, "the Cisco OpenH264 library {} is not there (not downloaded yet, or turned off in Settings > Remote)", path.display()),
        }
    }
}

/// 이 프로세스가 Cisco 라이브러리를 써도 되는가. 권한을 가장 먼저 본다 — 권한 있는 프로세스는 경로 · 파일을 볼 필요도 없다.
/// `is_file` 은 받은 경로가 있을 때만 부른다.
pub fn judge_cisco_openh264_library(configured: Option<&OsStr>, privileged: bool, is_file: impl FnOnce(&Path) -> bool) -> Result<PathBuf, CiscoOpenh264Unusable> {
    if privileged {
        return Err(CiscoOpenh264Unusable::PrivilegedProcess);
    }
    let path = configured.filter(|value| !value.is_empty()).map(PathBuf::from).ok_or(CiscoOpenh264Unusable::NotConfigured)?;
    if !path.is_absolute() {
        return Err(CiscoOpenh264Unusable::NotAbsolute(path));
    }
    if !is_file(&path) {
        return Err(CiscoOpenh264Unusable::Missing(path));
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_table_covers_the_six_shipped_targets_and_nothing_else() {
        for (os, arch) in [("windows", "x86_64"), ("windows", "aarch64"), ("linux", "x86_64"), ("linux", "aarch64"), ("macos", "aarch64"), ("macos", "x86_64")] {
            let binary = cisco_openh264_binary(os, arch).unwrap_or_else(|| panic!("{os} {arch}"));
            assert!(binary.file_name.contains(CISCO_OPENH264_VERSION), "{binary:?}");
            assert!(binary.sha256.len() == 64 && binary.sha256.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)), "{binary:?}");
        }
        assert_eq!(cisco_openh264_binary("windows", "x86"), None);
        assert_eq!(cisco_openh264_binary("freebsd", "x86_64"), None);
        assert_eq!(
            cisco_openh264_download_url(cisco_openh264_binary("windows", "x86_64").unwrap()),
            "https://ciscobinary.openh264.org/openh264-2.7.0-win64.dll.bz2"
        );
    }

    #[test]
    fn a_privileged_process_is_refused_before_anything_else_is_looked_at() {
        let never = |_: &Path| -> bool { panic!("a privileged process must not even look at the file") };
        assert_eq!(judge_cisco_openh264_library(Some(OsStr::new("C:/codec.dll")), true, never), Err(CiscoOpenh264Unusable::PrivilegedProcess));
        assert_eq!(judge_cisco_openh264_library(None, true, never), Err(CiscoOpenh264Unusable::PrivilegedProcess));
    }

    #[test]
    fn the_library_is_used_only_when_configured_and_present() {
        let never = |_: &Path| -> bool { panic!("nothing to look at") };
        assert_eq!(judge_cisco_openh264_library(None, false, never), Err(CiscoOpenh264Unusable::NotConfigured));
        assert_eq!(judge_cisco_openh264_library(Some(OsStr::new("")), false, never), Err(CiscoOpenh264Unusable::NotConfigured));
        assert_eq!(judge_cisco_openh264_library(Some(OsStr::new("codec.so")), false, never), Err(CiscoOpenh264Unusable::NotAbsolute(PathBuf::from("codec.so"))));
        let absolute = std::env::temp_dir().join("codec.so");
        assert_eq!(judge_cisco_openh264_library(Some(absolute.as_os_str()), false, |_| false), Err(CiscoOpenh264Unusable::Missing(absolute.clone())));
        assert_eq!(judge_cisco_openh264_library(Some(absolute.as_os_str()), false, |path| path == absolute), Ok(absolute.clone()));
    }
}
