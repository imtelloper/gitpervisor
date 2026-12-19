//! Figvisor — 기능 모음의 인터페이스 디자인 도구. FigCraft(MIT OR Apache-2.0)를 고쳐 빌드한 네이티브 실행 파일
//! `figvisor` 를 설치본에 함께 싣고(Tauri externalBin — 메인 exe 옆) 여기서 띄우기만 한다. 열기 · 저장 · 최근 파일 ·
//! 미저장 확인은 Figvisor 가 자기 창에서 스스로 한다.

use std::path::{Path, PathBuf};
use std::process::Command;

use tauri::{AppHandle, State};

use super::open::spawn_launcher;
use super::projects::project_path;
use super::tree::resolve_in_repo;
use crate::error::{ErrorCode, IpcError};
use crate::i18n::text_figvisor;
use crate::state::AppState;

const FIGVISOR_BIN: &str = "figvisor";
const FIGVISOR_DOC_EXT: &str = "figcraft";

fn figvisor_exe_name() -> String {
    format!("{FIGVISOR_BIN}{}", std::env::consts::EXE_SUFFIX)
}

/// 로컬에서 빌드해 스테이징해 둔 사본 — 릴리스 CI 가 externalBin 으로 싣는 바로 그 자리(`binaries/<이름>-<트리플>`)다.
#[cfg_attr(not(debug_assertions), allow(dead_code))]
fn figvisor_staged_exe(manifest_dir: &Path, target_triple: &str) -> PathBuf {
    manifest_dir.join("binaries").join(format!("{FIGVISOR_BIN}-{target_triple}{}", std::env::consts::EXE_SUFFIX))
}

/// 찾아볼 자리, 앞에서부터. 설치본은 메인 exe 옆 하나뿐이다. 디버그 빌드는 거기에 없으므로(externalBin 은 릴리스 설정에만)
/// `GPV_FIGVISOR_EXE`(절대 경로)를 먼저, 마지막으로 스테이징 사본을 본다 — 릴리스 빌드는 이 둘을 읽지 않는다.
fn figvisor_exe_candidates() -> Vec<PathBuf> {
    let mut out = Vec::new();
    #[cfg(debug_assertions)]
    if let Some(p) = std::env::var_os("GPV_FIGVISOR_EXE").filter(|p| !p.is_empty()) {
        out.push(PathBuf::from(p));
    }
    if let Some(dir) = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)) {
        out.push(dir.join(figvisor_exe_name()));
    }
    #[cfg(debug_assertions)]
    out.push(figvisor_staged_exe(Path::new(env!("CARGO_MANIFEST_DIR")), env!("TAURI_ENV_TARGET_TRIPLE")));
    out
}

fn figvisor_exe_path() -> Result<PathBuf, IpcError> {
    let candidates = figvisor_exe_candidates();
    candidates.iter().find(|p| p.is_file()).cloned().ok_or_else(|| {
        let tried = candidates.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join(", ");
        IpcError::new(ErrorCode::ToolNotFound, text_figvisor::exe_missing(&tried))
    })
}

/// `--` 뒤는 FigCraft 가 전부 파일로 읽는다(apps/figcraft/src/args.rs) — `-` 로 시작하는 파일 이름이 플래그로 읽혀
/// 앱이 시작을 거절하지 않게 한다. 파일을 열 때는 `--fresh` 도 준다: FigCraft 에는 단일 인스턴스가 없어 이미 떠 있어도
/// 새 프로세스가 뜨는데, 그 프로세스가 지난 세션까지 복원하면 같은 문서가 두 창에 열려 나중 저장이 앞 편집을 덮는다.
fn figvisor_command(exe: &Path, config_dir: &Path, file: Option<&Path>) -> Command {
    let mut cmd = Command::new(exe);
    // 설정 · 최근 파일 · 복구 사본을 Gitpervisor 데이터 아래에 둔다 — 따로 설치한 FigCraft 의 폴더와 섞이지 않고,
    // dev(.dev identifier)와 설치본도 저절로 갈린다. 이름은 craft-settings 규칙(`<APP>_CONFIG_DIR`, 앱 id FigCraft)이다.
    cmd.env("FIGCRAFT_CONFIG_DIR", config_dir);
    if let Some(file) = file {
        cmd.arg("--fresh").arg("--").arg(file);
    }
    cmd
}

fn is_figvisor_doc(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case(FIGVISOR_DOC_EXT))
}

fn launch_figvisor(app: &AppHandle, file: Option<&Path>) -> Result<(), IpcError> {
    let exe = figvisor_exe_path()?;
    let config_dir = crate::state::data_root(app)
        .ok_or_else(|| IpcError::new(ErrorCode::Io, crate::i18n::text_git_net::data_folder_not_found()))?
        .join("figvisor");
    std::fs::create_dir_all(&config_dir)
        .map_err(|e| IpcError::new(ErrorCode::Io, text_figvisor::config_dir_create_failed(&config_dir.display(), &e)))?;
    // 자식을 떼어 띄울 뿐 Gitpervisor 가 꺼질 때 죽이지 않는다 — Figvisor 창의 저장 안 한 디자인을 잃는다.
    spawn_launcher(figvisor_command(&exe, &config_dir, file), "Figvisor")
        .map_err(|e| IpcError::new(ErrorCode::Io, text_figvisor::launch_failed(&exe.display(), &e)))
}

/// 함께 실린 실행 파일이 있는가. 네트워크 · 실행 없음.
#[tauri::command(async)]
pub fn figvisor_available() -> Result<bool, IpcError> {
    Ok(figvisor_exe_path().is_ok())
}

/// 인자 없이 띄운다 — 지난 세션의 창 · 탭은 Figvisor 가 스스로 복원한다.
#[tauri::command(async)]
pub fn figvisor_launch(app: AppHandle) -> Result<(), IpcError> {
    launch_figvisor(&app, None)
}

/// 열 수 있는 Figvisor 문서인가. 최종 요소가 링크 · 정션이면 거절한다 — `resolve_in_repo` 는 상위 폴더만 정규화하므로
/// 링크가 레포 밖 파일을 가리킬 수 있고, Figvisor 는 편집기라 저장하면 그 파일을 덮는다(run_executable 과 같은 가드).
fn check_figvisor_doc(target: &Path) -> Result<(), IpcError> {
    if !is_figvisor_doc(target) {
        return Err(IpcError::new(ErrorCode::Io, text_figvisor::not_a_figvisor_doc(&target.display())));
    }
    if std::fs::symlink_metadata(target).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(IpcError::new(ErrorCode::Io, text_figvisor::doc_is_symlink(&target.display())));
    }
    if !target.is_file() {
        return Err(IpcError::new(ErrorCode::NotFound, text_figvisor::doc_not_a_file(&target.display())));
    }
    Ok(())
}

/// 프로젝트 안의 `.figcraft` 파일을 Figvisor 로 연다. 경로 검사는 `resolve_in_repo` + `check_figvisor_doc`.
#[tauri::command(async)]
pub fn figvisor_open_project_file(
    app: AppHandle,
    state: State<'_, AppState>,
    project_id: String,
    rel_path: String,
) -> Result<(), IpcError> {
    let repo = project_path(&state, &project_id)?;
    let target = resolve_in_repo(&repo, &rel_path)?;
    check_figvisor_doc(&target)?;
    launch_figvisor(&app, Some(&target))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;

    #[test]
    fn command_sets_config_dir_and_opens_file_fresh_after_double_dash() {
        let cmd = figvisor_command(Path::new("/opt/figvisor"), Path::new("/data/figvisor"), Some(Path::new("-odd name.figcraft")));
        assert_eq!(cmd.get_program(), OsStr::new("/opt/figvisor"));
        let envs: Vec<_> = cmd.get_envs().collect();
        assert_eq!(envs, vec![(OsStr::new("FIGCRAFT_CONFIG_DIR"), Some(OsStr::new("/data/figvisor")))]);
        let args: Vec<_> = cmd.get_args().collect();
        assert_eq!(args, vec![OsStr::new("--fresh"), OsStr::new("--"), OsStr::new("-odd name.figcraft")]);
    }

    #[test]
    fn command_without_file_has_no_args() {
        let cmd = figvisor_command(Path::new("figvisor"), Path::new("cfg"), None);
        assert_eq!(cmd.get_args().count(), 0);
        assert_eq!(cmd.get_envs().count(), 1);
    }

    /// 앱은 Figvisor 를 끄지 않는다(저장 안 한 디자인) — 설치 · 제거가 실행 중인 figvisor.exe 를 만나면 비켜 두고 진행해야 한다.
    /// 한쪽 훅에서 빠지면 업데이트가 파일 교체 오류 창에 걸리고, taskkill 로 바꾸면 사용자의 작업이 날아간다.
    #[test]
    fn figvisor_installer_hooks_move_running_exe_aside_without_killing() {
        let hooks = include_str!("../../windows/installer-hooks.nsh");
        let body = |name: &str| {
            let start = hooks.find(&format!("!macro {name}")).unwrap_or_else(|| panic!("{name} 가 없다"));
            let rest = &hooks[start..];
            &rest[..rest.find("!macroend").unwrap()]
        };
        for hook in ["NSIS_HOOK_PREINSTALL", "NSIS_HOOK_PREUNINSTALL"] {
            assert!(body(hook).contains("!insertmacro GPV_MOVE_RUNNING_FIGVISOR_ASIDE"), "{hook} 에 Figvisor 비켜 두기가 없다");
        }
        assert!(body("GPV_MOVE_RUNNING_FIGVISOR_ASIDE").contains(r#"Rename "$INSTDIR\figvisor.exe""#));
        let lower = hooks.to_ascii_lowercase();
        for line in lower.lines().filter(|l| l.contains("taskkill") || l.contains("killprocess")) {
            assert!(!line.contains("figvisor"), "훅이 Figvisor 를 죽인다: {line}");
        }
    }

    #[test]
    fn doc_extension_is_case_insensitive_and_exact() {
        assert!(is_figvisor_doc(Path::new("a/b.figcraft")));
        assert!(is_figvisor_doc(Path::new("B.FigCraft")));
        assert!(!is_figvisor_doc(Path::new("b.figcraft.bak")));
        assert!(!is_figvisor_doc(Path::new("b.fig")));
        assert!(!is_figvisor_doc(Path::new("figcraft")));
        assert!(!is_figvisor_doc(Path::new(".figcraft")), "확장자 없는 dotfile");
    }

    #[test]
    fn staged_exe_follows_externalbin_naming() {
        let p = figvisor_staged_exe(Path::new("/repo/src-tauri"), "x86_64-unknown-linux-gnu");
        let want = format!("figvisor-x86_64-unknown-linux-gnu{}", std::env::consts::EXE_SUFFIX);
        assert_eq!(p, Path::new("/repo/src-tauri/binaries").join(want));
    }

    #[test]
    #[cfg(debug_assertions)]
    fn debug_candidates_end_with_the_staged_copy() {
        let last = figvisor_exe_candidates().pop().unwrap();
        assert_eq!(last, figvisor_staged_exe(Path::new(env!("CARGO_MANIFEST_DIR")), env!("TAURI_ENV_TARGET_TRIPLE")));
    }

    #[test]
    fn doc_check_rejects_symlink_missing_and_wrong_extension() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("real.figcraft");
        std::fs::write(&real, b"x").unwrap();
        assert!(check_figvisor_doc(&real).is_ok());
        assert_eq!(check_figvisor_doc(&dir.path().join("none.figcraft")).unwrap_err().code, ErrorCode::NotFound);
        std::fs::write(dir.path().join("a.txt"), b"x").unwrap();
        assert!(check_figvisor_doc(&dir.path().join("a.txt")).is_err());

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
        let err = check_figvisor_doc(&link).unwrap_err();
        assert_eq!(err.code, ErrorCode::Io);
    }
}
