//! 설치본에 함께 실은 별도 창 편집기(Figvisor — figvisor.rs, Filmvisor — filmvisor.rs, Pdfvisor — pdfvisor.rs)를 찾아 띄우는 공용 부분. 모두 오픈소스 앱을
//! 고쳐 빌드한 네이티브 실행 파일이고 Tauri externalBin 으로 메인 exe 옆에 실린다. 여기서는 띄우기만 한다 — 열기 · 저장 ·
//! 최근 파일 · 미저장 확인은 각 편집기가 자기 창에서 스스로 한다.

use std::path::{Path, PathBuf};
use std::process::Command;

use tauri::{AppHandle, Manager, State};

use super::open::spawn_launcher;
use super::projects::project_path;
use super::tree::resolve_in_repo;
use super::video::{ffmpeg_to_come, find_ffmpeg};
use crate::error::{ErrorCode, IpcError};
use crate::i18n::text_bundled_editor;
use crate::state::AppState;

/// 지금 쓸 FFmpeg 의 경로를 적어 두는 파일(데이터 폴더 아래)과, 그 자리를 편집기에 알리는 환경변수(세 편집기가 같이 쓰는 os-still 의
/// `CHOSEN_IN`). 켜 둔 편집기가 이 파일을 다시 읽어, 그 뒤에 받거나 설정에서 바꾼 FFmpeg 로 옮겨 간다.
const FFMPEG_FILE: &str = "ffmpeg-path.txt";
const FFMPEG_FILE_ENV: &str = "GITPERVISOR_FFMPEG_FILE";

/// 편집기가 쓸 FFmpeg. 없으면 받을 때 놓일 자리 — 거기에 생기면 편집기가 알아챈다.
fn ffmpeg_for_editors(app: &AppHandle, state: &AppState) -> Option<PathBuf> {
    match find_ffmpeg(app, state) {
        Ok(found) => Some(found.ffmpeg),
        Err(_) => ffmpeg_to_come(app, state),
    }
}

/// 켜 둔 편집기에 지금 쓸 FFmpeg 를 알린다 — 설정을 바꿨거나 새로 받았거나 상태를 다시 봤을 때 부른다. 적은 파일을 돌려준다.
/// 못 적으면 로그만 남긴다 — 편집기는 띄울 때 받은 것을 계속 쓴다.
pub(crate) fn tell_editors_ffmpeg(app: &AppHandle, state: &AppState) -> Option<PathBuf> {
    let file = crate::state::data_root(app)?.join(FFMPEG_FILE);
    match write_ffmpeg_file(&file, ffmpeg_for_editors(app, state).as_deref()) {
        Ok(()) => Some(file),
        Err(e) => {
            log::warn!("편집기가 쓸 FFmpeg 를 적지 못했다 {}: {e}", file.display());
            None
        }
    }
}

fn write_ffmpeg_file(file: &Path, ffmpeg: Option<&Path>) -> std::io::Result<()> {
    // 편집기는 UTF-8 로 읽는다.
    let path = ffmpeg.map_or(Some(""), Path::to_str).ok_or(std::io::ErrorKind::InvalidFilename)?;
    if std::fs::read_to_string(file).is_ok_and(|now| now == path) {
        return Ok(());
    }
    crate::state::save_bytes_at(file, path.as_bytes())
}

pub(super) struct BundledEditor {
    /// externalBin 이름(확장자 없이). Gitpervisor 데이터 아래 그 편집기의 설정 폴더 이름이기도 하다.
    pub bin: &'static str,
    /// 화면에 보이는 이름.
    pub name: &'static str,
    /// 문서 확장자(점 없이).
    pub doc_ext: &'static str,
    /// 디버그 빌드에서만 읽는, 실행 파일 절대 경로를 담은 환경변수.
    pub debug_exe_env: &'static str,
    /// 설정 · 최근 파일 · 복구 사본을 둘 폴더를 편집기에 알리는 환경변수(업스트림이 읽는 이름 그대로).
    pub data_dir_env: &'static str,
    /// 띄울 때의 FFmpeg 실행 파일 경로를 편집기에 알리는 환경변수(그 편집기의 패치가 읽는 이름 그대로). [`FFMPEG_FILE`] 을 읽지 못할 때 쓴다.
    pub ffmpeg_env: &'static str,
    /// 파일을 열 때 `--` 앞에 붙이는 인자.
    pub open_file_args: &'static [&'static str],
}

impl BundledEditor {
    /// 로컬에서 빌드해 스테이징해 둔 사본 — 릴리스 CI 가 externalBin 으로 싣는 바로 그 자리(`binaries/<이름>-<트리플>`)다.
    #[cfg_attr(not(debug_assertions), allow(dead_code))]
    fn staged_exe(&self, manifest_dir: &Path, target_triple: &str) -> PathBuf {
        manifest_dir.join("binaries").join(format!("{}-{target_triple}{}", self.bin, std::env::consts::EXE_SUFFIX))
    }

    /// 찾아볼 자리, 앞에서부터. 설치본은 메인 exe 옆 하나뿐이다. 디버그 빌드는 거기에 없으므로(externalBin 은 릴리스 설정에만)
    /// `debug_exe_env` 를 먼저, 마지막으로 스테이징 사본을 본다 — 릴리스 빌드는 이 둘을 읽지 않는다.
    fn exe_candidates(&self) -> Vec<PathBuf> {
        let mut out = Vec::new();
        #[cfg(debug_assertions)]
        if let Some(p) = std::env::var_os(self.debug_exe_env).filter(|p| !p.is_empty()) {
            out.push(PathBuf::from(p));
        }
        if let Some(dir) = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)) {
            out.push(dir.join(format!("{}{}", self.bin, std::env::consts::EXE_SUFFIX)));
        }
        #[cfg(debug_assertions)]
        out.push(self.staged_exe(Path::new(env!("CARGO_MANIFEST_DIR")), env!("TAURI_ENV_TARGET_TRIPLE")));
        out
    }

    fn exe_path(&self) -> Result<PathBuf, IpcError> {
        let candidates = self.exe_candidates();
        candidates.iter().find(|p| p.is_file()).cloned().ok_or_else(|| {
            let tried = candidates.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join(", ");
            IpcError::new(ErrorCode::ToolNotFound, text_bundled_editor::exe_missing(self.name, &tried))
        })
    }

    /// 함께 실린 실행 파일이 있는가. 네트워크 · 실행 없음.
    pub fn is_available(&self) -> bool {
        self.exe_path().is_ok()
    }

    /// `--` 뒤는 어느 편집기나 전부 파일로 읽는다 — `-` 로 시작하는 파일 이름이 플래그로 읽혀 시작을 거절하지 않게 한다.
    fn command(&self, exe: &Path, data_dir: &Path, ffmpeg: Option<&Path>, ffmpeg_file: Option<&Path>, file: Option<&Path>) -> Command {
        let mut cmd = Command::new(exe);
        // 편집기의 데이터를 Gitpervisor 데이터 아래에 둔다 — 따로 설치한 원본 앱의 폴더와 섞이지 않고, dev(.dev identifier)와
        // 설치본도 저절로 갈린다.
        cmd.env(self.data_dir_env, data_dir);
        if let Some(ffmpeg) = ffmpeg {
            cmd.env(self.ffmpeg_env, ffmpeg);
        }
        if let Some(ffmpeg_file) = ffmpeg_file {
            cmd.env(FFMPEG_FILE_ENV, ffmpeg_file);
        }
        // 편집기는 그래픽 시작에 실패하면 자신을 다시 띄우는데, APPIMAGE 가 있으면 그 파일을 띄운다. AppImage 로 도는 Gitpervisor 의
        // 값을 물려받으면 편집기 대신 Gitpervisor 가 한 번 더 뜬다.
        #[cfg(target_os = "linux")]
        if std::env::var_os("APPIMAGE").is_some() {
            cmd.env("APPIMAGE", exe);
        }
        if let Some(file) = file {
            cmd.args(self.open_file_args).arg("--").arg(file);
        }
        cmd
    }

    /// `file` 이 없으면 인자 없이 띄운다 — 지난 세션 복원 · 시작 화면은 편집기가 스스로 정한다.
    pub fn launch(&self, app: &AppHandle, file: Option<&Path>) -> Result<(), IpcError> {
        let exe = self.exe_path()?;
        let data_dir = crate::state::data_root(app)
            .ok_or_else(|| IpcError::new(ErrorCode::Io, crate::i18n::text_git_net::data_folder_not_found()))?
            .join(self.bin);
        std::fs::create_dir_all(&data_dir)
            .map_err(|e| IpcError::new(ErrorCode::Io, text_bundled_editor::data_dir_create_failed(self.name, &data_dir.display(), &e)))?;
        // FFmpeg 가 없어도 편집기는 뜬다 — 그것이 필요한 파일을 만났을 때 편집기가 스스로 안내한다.
        let state = app.state::<AppState>();
        let ffmpeg = ffmpeg_for_editors(app, state.inner());
        let ffmpeg_file = tell_editors_ffmpeg(app, state.inner());
        // 자식을 떼어 띄울 뿐 Gitpervisor 가 꺼질 때 죽이지 않는다 — 편집기 창의 저장 안 한 작업을 잃는다.
        spawn_launcher(self.command(&exe, &data_dir, ffmpeg.as_deref(), ffmpeg_file.as_deref(), file), self.name)
            .map_err(|e| IpcError::new(ErrorCode::Io, text_bundled_editor::launch_failed(self.name, &exe.display(), &e)))
    }

    fn is_doc(&self, path: &Path) -> bool {
        path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case(self.doc_ext))
    }

    /// 열 수 있는 문서인가. 최종 요소가 링크 · 정션이면 거절한다 — `resolve_in_repo` 는 상위 폴더만 정규화하므로 링크가 레포 밖
    /// 파일을 가리킬 수 있고, 편집기라 저장하면 그 파일을 덮는다(run_executable 과 같은 가드).
    fn check_doc(&self, target: &Path) -> Result<(), IpcError> {
        if !self.is_doc(target) {
            return Err(IpcError::new(ErrorCode::Io, text_bundled_editor::not_its_document(self.name, self.doc_ext, &target.display())));
        }
        if std::fs::symlink_metadata(target).is_ok_and(|m| m.file_type().is_symlink()) {
            return Err(IpcError::new(ErrorCode::Io, text_bundled_editor::doc_is_symlink(self.name, &target.display())));
        }
        if !target.is_file() {
            return Err(IpcError::new(ErrorCode::NotFound, text_bundled_editor::doc_not_a_file(&target.display())));
        }
        Ok(())
    }

    /// 프로젝트 안의 문서를 편집기로 연다. 경로 검사는 `resolve_in_repo` + `check_doc`.
    pub fn open_project_file(&self, app: &AppHandle, state: &State<'_, AppState>, project_id: &str, rel_path: &str) -> Result<(), IpcError> {
        let repo = project_path(state, project_id)?;
        let target = resolve_in_repo(&repo, rel_path)?;
        self.check_doc(&target)?;
        self.launch(app, Some(&target))
    }
}

#[cfg(test)]
mod tests {
    use super::super::figvisor::FIGVISOR;
    use super::super::filmvisor::FILMVISOR;
    use super::super::pdfvisor::PDFVISOR;
    use super::*;
    use std::ffi::OsStr;

    #[test]
    fn command_sets_data_dir_and_opens_file_after_double_dash() {
        let cases: [(&BundledEditor, &str, &[&str]); 3] = [
            (&FIGVISOR, "FIGCRAFT_CONFIG_DIR", &["--fresh", "--", "-odd name"]),
            (&FILMVISOR, "FILMCRAFT_DATA_DIR", &["--", "-odd name"]),
            (&PDFVISOR, "PDFCRAFT_CONFIG_DIR", &["--", "-odd name"]),
        ];
        for (editor, env, args) in cases {
            let cmd = editor.command(Path::new("/opt/editor"), Path::new("/data/editor"), None, None, Some(Path::new("-odd name")));
            assert_eq!(cmd.get_program(), OsStr::new("/opt/editor"));
            assert_eq!(cmd.get_envs().collect::<Vec<_>>(), vec![(OsStr::new(env), Some(OsStr::new("/data/editor")))]);
            assert_eq!(cmd.get_args().collect::<Vec<_>>(), args.iter().map(OsStr::new).collect::<Vec<_>>());

            let bare = editor.command(Path::new("editor"), Path::new("cfg"), None, None, None);
            assert_eq!((bare.get_args().count(), bare.get_envs().count()), (0, 1), "{}", editor.name);
        }
    }

    /// 이름은 편집기 쪽 패치가 읽는 것과 같아야 한다 — 어긋나도 오류 없이 "FFmpeg 없음"으로만 보인다.
    #[test]
    fn every_editor_is_told_where_ffmpeg_is() {
        let (ffmpeg, file) = ("/opt/ff mpeg/ffmpeg", "/data/ffmpeg-path.txt");
        assert!(include_str!("../../../scripts/native-editor-shared/os-still/src/chosen.rs").contains(&format!("\"{FFMPEG_FILE_ENV}\"")));
        let cases: [(&BundledEditor, &[(&str, &str)]); 3] = [
            (&FIGVISOR, &[("FIGCRAFT_CONFIG_DIR", "cfg"), ("FIGVISOR_FFMPEG", ffmpeg), (FFMPEG_FILE_ENV, file)]),
            (&FILMVISOR, &[("FILMCRAFT_DATA_DIR", "cfg"), ("FILMVISOR_FFMPEG", ffmpeg), (FFMPEG_FILE_ENV, file)]),
            (&PDFVISOR, &[(FFMPEG_FILE_ENV, file), ("PDFCRAFT_CONFIG_DIR", "cfg"), ("PDFVISOR_FFMPEG", ffmpeg)]),
        ];
        for (editor, envs) in cases {
            let cmd = editor.command(Path::new("editor"), Path::new("cfg"), Some(Path::new(ffmpeg)), Some(Path::new(file)), None);
            let want: Vec<_> = envs.iter().map(|(k, v)| (OsStr::new(k), Some(OsStr::new(v)))).collect();
            assert_eq!(cmd.get_envs().collect::<Vec<_>>(), want, "{}", editor.name);
        }
    }

    #[test]
    fn the_ffmpeg_file_follows_what_is_in_use() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(FFMPEG_FILE);
        for path in ["C:/도구/ffmpeg.exe", "/opt/ffmpeg", ""] {
            write_ffmpeg_file(&file, Some(Path::new(path)).filter(|p| !p.as_os_str().is_empty())).unwrap();
            assert_eq!(std::fs::read_to_string(&file).unwrap(), path);
        }
        let written = std::fs::metadata(&file).unwrap().modified().unwrap();
        write_ffmpeg_file(&file, None).unwrap();
        assert_eq!(std::fs::metadata(&file).unwrap().modified().unwrap(), written, "같으면 다시 쓰지 않는다"); // i18n-ok: 테스트
    }

    /// 앱은 편집기를 끄지 않는다(저장 안 한 작업) — 설치 · 제거가 실행 중인 exe 를 만나면 비켜 두고 진행해야 한다.
    /// 한쪽 훅에서 빠지면 업데이트가 파일 교체 오류 창에 걸리고, taskkill 로 바꾸면 사용자의 작업이 날아간다.
    #[test]
    fn installer_hooks_move_running_editors_aside_without_killing() {
        let hooks = include_str!("../../windows/installer-hooks.nsh");
        let body = |name: &str| {
            let start = hooks.find(&format!("!macro {name}")).unwrap_or_else(|| panic!("{name} 가 없다"));
            let rest = &hooks[start..];
            &rest[..rest.find("!macroend").unwrap()]
        };
        let lower = hooks.to_ascii_lowercase();
        for editor in [&FIGVISOR, &FILMVISOR, &PDFVISOR] {
            for hook in ["NSIS_HOOK_PREINSTALL", "NSIS_HOOK_PREUNINSTALL"] {
                let insert = format!("!insertmacro GPV_MOVE_RUNNING_EDITOR_ASIDE {}", editor.bin);
                assert!(body(hook).lines().any(|l| l.trim() == insert), "{hook} 에 {} 비켜 두기가 없다", editor.name);
            }
            assert!(body("NSIS_HOOK_POSTUNINSTALL").contains(&format!(r#""$INSTDIR\{}.old*.exe""#, editor.bin)), "{}", editor.name);
            for line in lower.lines().filter(|l| l.contains("taskkill") || l.contains("killprocess")) {
                assert!(!line.contains(editor.bin), "훅이 {} 를 죽인다: {line}", editor.name);
            }
        }
        assert!(body("GPV_MOVE_RUNNING_EDITOR_ASIDE").contains(r#"Rename "$INSTDIR\${EDITOR}.exe""#));
    }

    /// 릴리스 설정에서 빠지면 오류 없이 버튼만 숨는다.
    #[test]
    fn release_config_bundles_every_editor() {
        let conf: serde_json::Value = serde_json::from_str(include_str!("../../tauri.remote-bins.conf.json")).unwrap();
        let bins = conf["bundle"]["externalBin"].as_array().unwrap();
        for editor in [&FIGVISOR, &FILMVISOR, &PDFVISOR] {
            assert!(bins.iter().any(|b| b == &format!("binaries/{}", editor.bin)), "{}", editor.name);
        }
    }

    // 고지 없이 나가도 빌드는 초록이다 — 라이선스 의무를 어기는 유형이라 여기서 잡는다.
    #[test]
    fn every_editor_has_its_notices_in_the_bundle() {
        let script = include_str!("../../../scripts/third-party-notices.mjs");
        for editor in [&FIGVISOR, &FILMVISOR, &PDFVISOR] {
            let file = format!("scripts/{}-native/{}-NOTICES.txt", editor.bin, editor.bin.to_uppercase());
            assert!(script.contains(&file), "BUNDLED_EDITORS 에 {} 가 없다", editor.name);
        }
    }

    #[test]
    fn doc_extension_is_case_insensitive_and_exact() {
        assert!(FIGVISOR.is_doc(Path::new("a/b.figcraft")));
        assert!(FIGVISOR.is_doc(Path::new("B.FigCraft")));
        assert!(FILMVISOR.is_doc(Path::new("CUT.FCPROJ")));
        assert!(!FILMVISOR.is_doc(Path::new("b.figcraft")), "다른 편집기의 문서");
        assert!(!FIGVISOR.is_doc(Path::new("b.figcraft.bak")));
        assert!(!FIGVISOR.is_doc(Path::new("b.fig")));
        assert!(!FIGVISOR.is_doc(Path::new("figcraft")));
        assert!(!FIGVISOR.is_doc(Path::new(".figcraft")), "확장자 없는 dotfile");
    }

    #[test]
    fn staged_exe_follows_externalbin_naming() {
        let p = FIGVISOR.staged_exe(Path::new("/repo/src-tauri"), "x86_64-unknown-linux-gnu");
        let want = format!("figvisor-x86_64-unknown-linux-gnu{}", std::env::consts::EXE_SUFFIX);
        assert_eq!(p, Path::new("/repo/src-tauri/binaries").join(want));
    }

    #[test]
    #[cfg(debug_assertions)]
    fn debug_candidates_end_with_the_staged_copy() {
        let last = FILMVISOR.exe_candidates().pop().unwrap();
        assert_eq!(last, FILMVISOR.staged_exe(Path::new(env!("CARGO_MANIFEST_DIR")), env!("TAURI_ENV_TARGET_TRIPLE")));
    }

    #[test]
    fn doc_check_rejects_symlink_missing_and_wrong_extension() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("real.figcraft");
        std::fs::write(&real, b"x").unwrap();
        assert!(FIGVISOR.check_doc(&real).is_ok());
        assert!(FILMVISOR.check_doc(&real).is_err());
        assert_eq!(FIGVISOR.check_doc(&dir.path().join("none.figcraft")).unwrap_err().code, ErrorCode::NotFound);
        std::fs::write(dir.path().join("a.txt"), b"x").unwrap();
        assert!(FIGVISOR.check_doc(&dir.path().join("a.txt")).is_err());

        let link = dir.path().join("link.figcraft");
        #[cfg(unix)]
        let made = std::os::unix::fs::symlink(&real, &link);
        #[cfg(windows)]
        let made = std::os::windows::fs::symlink_file(&real, &link);
        if made.is_err() {
            eprintln!("symlink 권한 없음 — 링크 거절 단언 건너뜀"); // i18n-ok: 테스트 로그
            return;
        }
        assert!(link.is_file(), "링크는 대상을 따라가면 파일이다 — 그래서 is_file 만으로는 못 막는다"); // i18n-ok: 테스트
        assert_eq!(FIGVISOR.check_doc(&link).unwrap_err().code, ErrorCode::Io);
    }
}
