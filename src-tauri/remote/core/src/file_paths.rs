//! 남이 준 파일 이름을 이 PC 의 경로 조각으로 써도 되는가(DOCS/file-manager-design.md §5-2).
//!
//! 받기(원격 → 이 PC)에서 원격이 준 이름은 **경로 조각 하나**여야 한다 — `..`·구분자·예약 장치 이름이 섞이면
//! `dest_dir.join(이름)` 이 대상 폴더 밖이나 장치를 가리킨다. 고쳐 쓰지 않는다: 조용히 다른 이름으로 떨어지는 것이
//! 실패보다 나쁘다. SFTP 받기(GUI)와 원격 데스크톱 net 이 같은 규칙을 쓴다.

/// ext4·NTFS·APFS 의 이름 한 조각 상한. NTFS 는 UTF-16 255 단위지만 바이트로 재면 그보다 엄격해질 뿐이다.
pub const FILE_NAME_MAX_BYTES: usize = 255;
/// 원격 데스크톱 호스트가 받는 경로 하나의 상한(DOCS/remote-file-transfer-design.md §6).
pub const HOST_FILE_PATH_MAX_BYTES: usize = 4096;

/// 원격 데스크톱 뷰어가 준 경로를 호스트가 열어도 되는가(파일 전송 설계서 §6). 절대 경로 · 제어 문자 없음 · 상한 안 · `..` 조각 없음.
/// 정규화하지 않는다 — `..` 를 접어 주면 "검사한 경로"와 "연 경로"가 갈린다. `windows_rules` = 이 호스트가 Windows 다:
/// `X:\`(또는 `X:/`)로 시작하는 드라이브 경로만 받는다. UNC(`\\서버\공유`)를 열게 하면 호스트가 그 서버에 NTLM 인증을 보내고(FT4),
/// `\\?\` · `\\.\` 는 위 검사를 건너뛰는 경로·장치 이름이다. 드라이브 문자 뒤의 `:` 도 거절한다 — 대체 데이터 스트림(`a.txt:s`)이다.
pub fn host_file_path_is_acceptable(path: &str, windows_rules: bool) -> bool {
    if path.is_empty() || path.len() > HOST_FILE_PATH_MAX_BYTES || path.chars().any(char::is_control) {
        return false;
    }
    if windows_rules {
        let b = path.as_bytes();
        let drive_rooted = b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/');
        if !drive_rooted || path[2..].contains(':') {
            return false;
        }
    } else if !path.starts_with('/') {
        return false;
    }
    if windows_rules {
        // Win32 는 조각 끝의 점·공백을 떼어 읽는다 — `.. ` · `...` 도 위로 올라갈 수 있다. 점·공백뿐인 이름은 Windows 에 만들 수도 없다
        return !path[3..].split(['\\', '/']).any(|piece| !piece.is_empty() && piece.trim_end_matches(['.', ' ']).is_empty());
    }
    !path.split('/').any(|piece| piece == "..")
}

/// `windows_rules` = 이 PC 가 Windows 다(드라이브 문자 구분자 · 와일드카드 문자 · 끝의 점/공백 · 예약 장치 이름까지 거절).
pub fn local_child_name_is_safe(name: &str, windows_rules: bool) -> bool {
    if name.is_empty() || name == "." || name == ".." || name.len() > FILE_NAME_MAX_BYTES {
        return false;
    }
    if name.chars().any(|c| c == '/' || c == '\\' || c.is_control()) {
        return false;
    }
    if !windows_rules {
        return true;
    }
    if name.chars().any(|c| matches!(c, ':' | '*' | '?' | '"' | '<' | '>' | '|')) {
        return false;
    }
    // Win32 는 끝의 점·공백을 말없이 떼어 다른 파일(`a.` → `a`)을 가리킨다.
    if name.ends_with('.') || name.ends_with(' ') {
        return false;
    }
    !windows_reserved_device_name(name)
}

/// `NUL.txt`·`com1.tar.gz` 처럼 확장자가 붙어도 장치를 연다 — 첫 점 앞(끝 공백 무시)으로 가른다.
fn windows_reserved_device_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name).trim_end_matches(' ').to_ascii_uppercase();
    match stem.as_str() {
        "CON" | "PRN" | "AUX" | "NUL" => true,
        _ => {
            let b = stem.as_bytes();
            b.len() == 4 && (stem.starts_with("COM") || stem.starts_with("LPT")) && (b'1'..=b'9').contains(&b[3])
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{host_file_path_is_acceptable, local_child_name_is_safe, HOST_FILE_PATH_MAX_BYTES};

    #[test]
    fn host_file_path_rejects_unc_device_relative_parent_and_control_paths() {
        let too_long = format!("C:\\{}", "a".repeat(HOST_FILE_PATH_MAX_BYTES));
        for bad in [
            "", r"\\server\share\x", r"\\?\C:\Windows", r"\\.\PhysicalDrive0", r"\\.\pipe\x", "//server/share/x", r"\??\C:\x", r"C:x", "C:", "x", r"a\b", r"\Windows",
            r"C:\a\..\b", r"C:\a\..", "C:/a/../b", r"C:\a\.. \b", r"C:\a\...\b", r"C:\a\b. .\c\.. ", "C:\\a\0b", "C:\\a\nb", r"C:\a.txt:stream", r"C:\a\b:c", too_long.as_str(), "/etc/passwd",
        ] {
            assert!(!host_file_path_is_acceptable(bad, true), "windows should reject {bad:?}");
        }
        for good in [r"C:\", "C:/", r"d:\Users\me\a.txt", r"C:\a\..b\c..", r"C:\a\\b", r"C:\a\b\", r"C:\a\.hidden", "C:/a/b c/d"] {
            assert!(host_file_path_is_acceptable(good, true), "windows should accept {good:?}");
        }
        for bad in ["", "relative/x", "./x", "/a/../b", "/..", "/a/b/..", "/a\0b", "/a\u{1b}b", r"C:\x", r"\\server\share"] {
            assert!(!host_file_path_is_acceptable(bad, false), "unix should reject {bad:?}");
        }
        for good in ["/", "/home/me/a.txt", "/a/..b/c..", "/a/.../b", "/a//b/", "/a:b"] {
            assert!(host_file_path_is_acceptable(good, false), "unix should accept {good:?}");
        }
        let at_limit = format!("/{}", "a".repeat(HOST_FILE_PATH_MAX_BYTES - 1));
        assert!(host_file_path_is_acceptable(&at_limit, false));
        assert!(!host_file_path_is_acceptable(&format!("{at_limit}a"), false));
    }

    #[test]
    fn local_child_name_rejects_every_listed_case() {
        let long = "a".repeat(256);
        for bad in ["", ".", "..", "a/b", "a\\b", "../x", "..\\x", "a\0b", "a\nb", "a\u{1b}b", long.as_str()] {
            assert!(!local_child_name_is_safe(bad, false), "unix should reject {bad:?}");
            assert!(!local_child_name_is_safe(bad, true), "windows should reject {bad:?}");
        }
        for bad in [
            "a:b", "a*b", "a?b", "a\"b", "a<b", "a>b", "a|b", "C:", "name.", "name ", "CON", "prn", "Aux", "NUL",
            "NUL.txt", "nul.tar.gz", "CON .txt", "COM1", "com9", "LPT1", "lpt9.log",
        ] {
            assert!(!local_child_name_is_safe(bad, true), "windows should reject {bad:?}");
        }
    }

    #[test]
    fn local_child_name_accepts_normal_names() {
        let max = "a".repeat(255);
        for good in ["a.txt", ".bashrc", "a (1).txt", "COM10", "COM0", "LPT", "CONSOLE", "nul_x", "x.NUL", "..a", "a..b", max.as_str()] {
            assert!(local_child_name_is_safe(good, true), "windows should accept {good:?}");
            assert!(local_child_name_is_safe(good, false), "unix should accept {good:?}");
        }
        // 유닉스 규칙에서는 Windows 전용 거절이 적용되지 않는다.
        for good in ["a:b", "a*b", "name.", "name ", "CON", "NUL.txt"] {
            assert!(local_child_name_is_safe(good, false), "unix should accept {good:?}");
        }
    }

    #[test]
    fn local_child_name_counts_bytes_not_chars() {
        // 3바이트 문자 85개 = 255바이트(통과), 86개 = 258바이트(거절).
        let ok: String = std::iter::repeat('\u{AC00}').take(85).collect();
        let too_long: String = std::iter::repeat('\u{AC00}').take(86).collect();
        assert!(local_child_name_is_safe(&ok, true));
        assert!(!local_child_name_is_safe(&too_long, true));
    }
}
