//! 세션이 바꾼 모니터 해상도의 복구 파일 `display-restore.json`(원격 도입 설계서 §8-N).
//!
//! 해상도를 되돌리는 정본은 도우미의 세션 끝 정리다. 이 파일은 그 정리가 돌지 못한 경우(도우미가 답 없이 죽음 · net 까지 죽음)를
//! 위한 것이다: 호스트 net 이 모니터마다 **처음** 해상도만 적어 두고, 도우미가 되돌렸다고 답하지 않은 채 세션이 끝나거나 다음에
//! net 이 떴을 때 파일이 남아 있으면 도우미를 `--restore-displays <파일>` 로 한 번 돌린다. 쓰는 쪽(net)과 읽는 쪽(도우미)이 같은
//! 검사를 쓴다 — 읽는 쪽은 파일을 믿지 않는다(누가 고쳐 놓았을 수 있다).

use serde::{Deserialize, Serialize};

use crate::wire::RemoteDisplayMode;

pub const DISPLAY_RESTORE_FILE_NAME: &str = "display-restore.json";
/// 도우미가 이 인자 하나와 파일 경로로 뜨면 그 파일의 해상도로 되돌리고 끝난다.
pub const AGENT_RESTORE_DISPLAYS_ARG: &str = "--restore-displays";
/// 이보다 큰 파일은 읽지 않는다 — 모니터 16개를 적어도 2KiB 남짓이다.
pub const DISPLAY_RESTORE_FILE_MAX_BYTES: usize = 16 * 1024;
pub const DISPLAY_RESTORE_ENTRIES_MAX: usize = 16;
/// 모니터 이름의 글자 수 상한 — Windows `\\.\DISPLAY12` · X11 `HDMI-1` · macOS 디스플레이 번호 어느 것도 이만큼 길지 않다.
pub const DISPLAY_DEVICE_NAME_MAX_CHARS: usize = 64;

/// 모니터 하나의 원래 해상도.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DisplayRestoreEntry {
    pub device: String,
    pub width: u32,
    pub height: u32,
}

impl DisplayRestoreEntry {
    pub fn mode(&self) -> RemoteDisplayMode {
        RemoteDisplayMode { width: self.width, height: self.height }
    }

    fn is_valid(&self) -> bool {
        display_device_name_is_valid(&self.device) && self.mode().is_sane()
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct DisplayRestoreFile {
    displays: Vec<DisplayRestoreEntry>,
}

/// 비어 있지 않고, 상한 안이고, 제어 문자가 없는 이름.
pub fn display_device_name_is_valid(device: &str) -> bool {
    !device.is_empty() && device.chars().count() <= DISPLAY_DEVICE_NAME_MAX_CHARS && !device.chars().any(char::is_control)
}

/// 파일 바이트 → 항목. 크기 · JSON · 항목 수 · 항목마다의 이름과 해상도 · 이름 중복 중 하나라도 어긋나면 통째로 버린다(Err 에
/// 내용은 싣지 않는다 — 파일 글자를 로그로 옮기지 않는다).
pub fn parse_display_restore_file(bytes: &[u8]) -> Result<Vec<DisplayRestoreEntry>, String> {
    if bytes.len() > DISPLAY_RESTORE_FILE_MAX_BYTES {
        return Err(format!("{} bytes is over the {DISPLAY_RESTORE_FILE_MAX_BYTES} byte limit", bytes.len()));
    }
    let file: DisplayRestoreFile = serde_json::from_slice(bytes).map_err(|e| format!("not a display restore file (line {}, column {})", e.line(), e.column()))?;
    if file.displays.len() > DISPLAY_RESTORE_ENTRIES_MAX {
        return Err(format!("{} displays is over the {DISPLAY_RESTORE_ENTRIES_MAX} display limit", file.displays.len()));
    }
    if let Some(index) = file.displays.iter().position(|entry| !entry.is_valid()) {
        return Err(format!("display {index} has an unusable name or size"));
    }
    if file.displays.iter().enumerate().any(|(index, entry)| file.displays[..index].iter().any(|earlier| earlier.device == entry.device)) {
        return Err("a display is listed twice".to_string());
    }
    Ok(file.displays)
}

pub fn encode_display_restore_file(entries: &[DisplayRestoreEntry]) -> Vec<u8> {
    // 문자열 · 숫자뿐인 구조라 직렬화가 실패할 길이 없다
    serde_json::to_vec(&DisplayRestoreFile { displays: entries.to_vec() }).unwrap_or_default()
}

/// 그 모니터의 원래 해상도를 더한다 — **이미 적힌 모니터면 그대로 둔다**(두 번 바꿔도 처음 값이 남아야 되돌릴 곳이 맞다).
/// 이름 · 해상도가 쓸 수 없는 값이거나 상한에 찼으면 더하지 않고 false.
pub fn with_first_display_mode(entries: &mut Vec<DisplayRestoreEntry>, device: &str, original: RemoteDisplayMode) -> bool {
    if entries.iter().any(|entry| entry.device == device) {
        return true;
    }
    let entry = DisplayRestoreEntry { device: device.to_string(), width: original.width, height: original.height };
    if !entry.is_valid() || entries.len() >= DISPLAY_RESTORE_ENTRIES_MAX {
        return false;
    }
    entries.push(entry);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mode(width: u32, height: u32) -> RemoteDisplayMode {
        RemoteDisplayMode { width, height }
    }

    #[test]
    fn only_the_first_mode_of_each_display_is_kept_and_the_file_round_trips() {
        let mut entries = Vec::new();
        assert!(with_first_display_mode(&mut entries, r"\\.\DISPLAY1", mode(1024, 768)));
        // 같은 모니터를 다시 바꿨다 — 처음 값(1024×768)이 남는다
        assert!(with_first_display_mode(&mut entries, r"\\.\DISPLAY1", mode(1600, 900)));
        assert!(with_first_display_mode(&mut entries, r"\\.\DISPLAY2", mode(1920, 1080)));
        assert_eq!(entries.iter().map(|entry| (entry.device.as_str(), entry.mode())).collect::<Vec<_>>(), [(r"\\.\DISPLAY1", mode(1024, 768)), (r"\\.\DISPLAY2", mode(1920, 1080))]);
        let bytes = encode_display_restore_file(&entries);
        assert_eq!(bytes, br#"{"displays":[{"device":"\\\\.\\DISPLAY1","width":1024,"height":768},{"device":"\\\\.\\DISPLAY2","width":1920,"height":1080}]}"#);
        assert_eq!(parse_display_restore_file(&bytes), Ok(entries));
    }

    #[test]
    fn unusable_names_and_sizes_are_not_recorded() {
        let mut entries = Vec::new();
        assert!(!with_first_display_mode(&mut entries, "", mode(1024, 768)));
        assert!(!with_first_display_mode(&mut entries, "bad\nname", mode(1024, 768)));
        assert!(!with_first_display_mode(&mut entries, &"x".repeat(DISPLAY_DEVICE_NAME_MAX_CHARS + 1), mode(1024, 768)));
        assert!(!with_first_display_mode(&mut entries, "HDMI-1", mode(0, 768)));
        assert!(entries.is_empty());
        for n in 0..DISPLAY_RESTORE_ENTRIES_MAX {
            assert!(with_first_display_mode(&mut entries, &format!("D{n}"), mode(800, 600)));
        }
        assert!(!with_first_display_mode(&mut entries, "one too many", mode(800, 600)));
    }

    #[test]
    fn a_file_that_is_not_exactly_what_net_writes_is_refused_whole() {
        let refused: [&[u8]; 8] = [
            b"",
            b"{not json",
            br#"{"displays":[{"device":"A","width":800}]}"#,
            br#"{"displays":[{"device":"A","width":800,"height":600,"extra":1}]}"#,
            br#"{"displays":[{"device":"","width":800,"height":600}]}"#,
            br#"{"displays":[{"device":"A","width":800,"height":99999}]}"#,
            br#"{"displays":[{"device":"A","width":800,"height":600},{"device":"A","width":640,"height":480}]}"#,
            br#"{"displays":[],"other":true}"#,
        ];
        for bytes in refused {
            assert!(parse_display_restore_file(bytes).is_err(), "{}", String::from_utf8_lossy(bytes));
        }
        let too_big = format!(r#"{{"displays":[],"pad":"{}"}}"#, " ".repeat(DISPLAY_RESTORE_FILE_MAX_BYTES));
        assert!(parse_display_restore_file(too_big.as_bytes()).unwrap_err().contains("limit"));
        let too_many: Vec<DisplayRestoreEntry> = (0..=DISPLAY_RESTORE_ENTRIES_MAX).map(|n| DisplayRestoreEntry { device: format!("D{n}"), width: 800, height: 600 }).collect();
        assert!(parse_display_restore_file(&encode_display_restore_file(&too_many)).is_err());
        assert_eq!(parse_display_restore_file(br#"{"displays":[]}"#), Ok(Vec::new()));
    }
}
