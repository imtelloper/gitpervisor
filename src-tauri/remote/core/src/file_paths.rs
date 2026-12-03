//! 남이 준 파일 이름을 이 PC 의 경로 조각으로 써도 되는가(DOCS/file-manager-design.md §5-2).
//!
//! 받기(원격 → 이 PC)에서 원격이 준 이름은 **경로 조각 하나**여야 한다 — `..`·구분자·예약 장치 이름이 섞이면
//! `dest_dir.join(이름)` 이 대상 폴더 밖이나 장치를 가리킨다. 고쳐 쓰지 않는다: 조용히 다른 이름으로 떨어지는 것이
//! 실패보다 나쁘다. SFTP 받기(GUI)와 원격 데스크톱 net 이 같은 규칙을 쓴다.

/// ext4·NTFS·APFS 의 이름 한 조각 상한. NTFS 는 UTF-16 255 단위지만 바이트로 재면 그보다 엄격해질 뿐이다.
const FILE_NAME_MAX_BYTES: usize = 255;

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
    use super::local_child_name_is_safe;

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
