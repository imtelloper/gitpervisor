//! 사용자가 고른 FFmpeg — 편집기를 띄우는 Gitpervisor 가 알려 준 것만 쓴다. 스스로 찾지 않으므로 사용자가 고르지 않은 프로그램은 돌지 않는다.

use std::ffi::OsString;
use std::path::PathBuf;
use std::time::SystemTime;

/// Gitpervisor 가 지금 쓰는 FFmpeg 의 경로를 적어 두는 파일의 경로를 담은 환경변수. 새로 받거나 설정을 바꾸면 그 파일을 고쳐 쓴다 — 켜 둔
/// 편집기가 그것을 따라간다. 내용은 UTF-8 경로 하나이고, 쓸 것이 없으면 비어 있다.
pub const CHOSEN_IN: &str = "GITPERVISOR_FFMPEG_FILE";

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Ffmpeg {
    /// 실행 파일의 절대 경로.
    pub path: PathBuf,
    /// 그 파일이 바뀐 때 — 같은 자리에 다른 판을 덮어 깐 것을 알아본다.
    changed: Option<SystemTime>,
}

impl Ffmpeg {
    /// `path` 에 파일이 있으면 그것. 아직 받지 않은 것이면 없다.
    pub fn at(path: PathBuf) -> Option<Self> {
        let file = std::fs::metadata(&path).ok().filter(|file| path.is_absolute() && file.is_file())?;
        Some(Self { path, changed: file.modified().ok() })
    }
}

/// 지금 쓸 FFmpeg. [`CHOSEN_IN`] 의 파일이 없으면 편집기를 띄울 때 환경변수 `at_start` 로 알려 준 것이다. 부를 때마다 다시 본다.
pub fn chosen_ffmpeg(at_start: &str) -> Option<Ffmpeg> {
    chosen(std::env::var_os(CHOSEN_IN), std::env::var_os(at_start))
}

fn chosen(named_in: Option<OsString>, at_start: Option<OsString>) -> Option<Ffmpeg> {
    let now = named_in.and_then(|file| std::fs::read_to_string(file).ok()).map(PathBuf::from);
    Ffmpeg::at(now.or_else(|| at_start.map(PathBuf::from))?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_gitpervisor_names_now_goes_before_what_it_named_at_the_start() {
        let dir = std::env::temp_dir().join(format!("os-still-chosen-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let [named_in, first, second] = ["named-in", "first", "두 번째"].map(|name| dir.join(name));
        std::fs::write(&first, "1").unwrap();
        let now = || chosen(Some(named_in.clone().into()), Some(first.clone().into()));
        let path = || now().map(|ffmpeg| ffmpeg.path);
        assert_eq!(path().as_ref(), Some(&first), "파일이 없으면 띄울 때의 것");
        std::fs::write(&named_in, second.to_str().unwrap()).unwrap();
        assert_eq!(path(), None, "아직 받지 않은 것");
        std::fs::write(&second, "2").unwrap();
        assert_eq!(path().as_ref(), Some(&second));
        let before = now();
        std::fs::File::options().write(true).open(&second).unwrap().set_modified(SystemTime::UNIX_EPOCH).unwrap();
        assert_ne!(now(), before, "같은 자리의 다른 판");
        for none in ["", "ffmpeg"] {
            std::fs::write(&named_in, none).unwrap();
            assert_eq!(path(), None, "{none:?}");
        }
        assert_eq!(chosen(None, None), None);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
