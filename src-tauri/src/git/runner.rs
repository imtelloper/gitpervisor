use std::path::{Path, PathBuf};
use std::sync::{OnceLock, RwLock};
use std::time::Duration;

use tokio::process::Command;

use crate::error::{ErrorCode, IpcError};
use crate::i18n::text_git_net;

pub const READ_TIMEOUT_SECS: u64 = 10;
/// git status 전용 — 거대한 레포에서 AI CLI 등이 격렬히 파일을 바꾸면 status가
/// 디스크 I/O 경합으로 10초를 넘길 수 있어 더 넉넉히 잡는다.
pub const STATUS_TIMEOUT_SECS: u64 = 45;
/// 훅 실행 여유를 포함한 로컬 변경 작업(add/commit 등) 타임아웃
pub const ACTION_TIMEOUT_SECS: u64 = 60;
/// push/pull/fetch 등 네트워크 작업 타임아웃 (설계 §8)
pub const NETWORK_TIMEOUT_SECS: u64 = 120;

pub struct GitOutput {
    pub code: i32,
    pub stdout: Vec<u8>,
    pub stderr: String,
}

impl GitOutput {
    pub fn stdout_str(&self) -> String {
        String::from_utf8_lossy(&self.stdout).into_owned()
    }
}

static GIT_PATH: OnceLock<Option<PathBuf>> = OnceLock::new();
/// 설정에서 지정한 git 경로 오버라이드 (None이면 PATH 자동 탐색으로 폴백).
static GIT_OVERRIDE: RwLock<Option<PathBuf>> = RwLock::new(None);

/// 설정의 git 경로를 적용한다. 빈 값은 무시(자동 탐색).
pub fn set_git_override(path: Option<PathBuf>) {
    *GIT_OVERRIDE.write().unwrap_or_else(|e| e.into_inner()) = path.filter(|p| !p.as_os_str().is_empty());
}

pub fn git_path() -> Option<PathBuf> {
    if let Some(p) = GIT_OVERRIDE.read().unwrap_or_else(|e| e.into_inner()).clone() {
        return Some(p);
    }
    // 시스템 git 이 없을 때만 앱이 받아 둔 MinGit(git/portable.rs). 매 호출 stat 두 번이지만 git 이 없는 PC 에서만 닿는다.
    GIT_PATH.get_or_init(find_git).clone().or_else(super::portable::portable_git_exe)
}

/// 커밋 해시 인자 검증 — hex만 허용해 `-`로 시작하는 플래그 인젝션·잘못된 rev를 차단한다.
pub fn is_valid_sha(s: &str) -> bool {
    !s.is_empty() && s.len() <= 64 && s.chars().all(|c| c.is_ascii_hexdigit())
}

#[cfg(windows)]
fn find_git() -> Option<PathBuf> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    if let Ok(out) = std::process::Command::new("where.exe")
        .arg("git")
        .creation_flags(CREATE_NO_WINDOW)
        .output()
    {
        if out.status.success() {
            if let Some(line) = String::from_utf8_lossy(&out.stdout).lines().next() {
                let p = PathBuf::from(line.trim());
                if p.is_file() {
                    return Some(p);
                }
            }
        }
    }
    [
        r"C:\Program Files\Git\cmd\git.exe",
        r"C:\Program Files (x86)\Git\cmd\git.exe",
    ]
    .iter()
    .map(PathBuf::from)
    .find(|p| p.is_file())
}

/// unstage·discard가 `git restore`를 쓴다 — 그보다 낮은 git은 "알 수 없는 명령"으로 실패한다.
#[cfg(not(windows))]
const MIN_GIT_VERSION: (u32, u32) = (2, 23);

/// PATH 첫 git이 아니라 **충분히 새 git**을 고른다. macOS에 옛 git-osx-installer(2018, 2.18)가
/// `/usr/local/bin`에 남아 있으면 터미널에서 띄운 앱(dev·테스트)이 그걸 집어 스테이지 해제·변경 취소가
/// 깨졌다(2026-11-05). Dock에서 띄우면 PATH가 짧아 `/usr/bin/git`(Apple 2.50)이 잡혀 멀쩡하다.
/// 첫 후보가 충분히 새면 다른 후보는 건드리지 않는다 — CLT가 없는 Mac에서 `/usr/bin/git` shim을 돌리면
/// 설치 대화상자가 뜬다.
#[cfg(not(windows))]
fn find_git() -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(out) = std::process::Command::new("sh")
        .args(["-c", "command -v git"])
        .output()
    {
        if out.status.success() {
            let line = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !line.is_empty() {
                candidates.push(PathBuf::from(line));
            }
        }
    }
    // GUI에서 launchd로 실행될 때 PATH가 빈약해 `command -v`가 실패하는 케이스 대비
    for p in [
        "/opt/homebrew/bin/git",
        "/usr/local/bin/git",
        "/usr/bin/git",
        "/usr/local/git/current/bin/git",
    ] {
        candidates.push(PathBuf::from(p));
    }
    candidates.retain(|p| p.is_file());
    candidates.dedup();
    pick_git(&candidates, git_version_of)
}

#[cfg(not(windows))]
fn git_version_of(path: &Path) -> Option<(u32, u32)> {
    let out = std::process::Command::new(path).arg("--version").output().ok()?;
    if !out.status.success() {
        return None;
    }
    parse_git_version(&String::from_utf8_lossy(&out.stdout))
}

/// 후보 순서대로 버전을 물어 첫 번째로 `MIN_GIT_VERSION` 이상인 것을 쓴다. 모두 낮거나 버전을 못 읽으면
/// 종전처럼 첫 후보 — 없는 것보다는 낫고, 설정의 git 경로로 덮을 수 있다.
#[cfg(not(windows))]
fn pick_git(candidates: &[PathBuf], version_of: impl Fn(&Path) -> Option<(u32, u32)>) -> Option<PathBuf> {
    candidates
        .iter()
        .find(|p| version_of(p).is_some_and(|v| v >= MIN_GIT_VERSION))
        .or_else(|| candidates.first())
        .cloned()
}

/// `git version 2.50.1 (Apple Git-155)` → (2, 50)
#[cfg(not(windows))]
fn parse_git_version(text: &str) -> Option<(u32, u32)> {
    let ver = text.trim().strip_prefix("git version ")?;
    let mut parts = ver.split(|c: char| !c.is_ascii_digit());
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    Some((major, minor))
}

/// 모든 git 실행의 단일 관문. 인자는 배열로만 받는다 — 셸 문자열 조합 금지.
pub async fn run_git(
    cwd: Option<&Path>,
    args: &[&str],
    timeout_secs: u64,
) -> Result<GitOutput, IpcError> {
    run_git_env(cwd, args, &[], timeout_secs).await
}

/// 추가 환경변수를 주입하는 변형 (배경 fetch의 자격증명 프롬프트 억제 등, 태스크 04 §3.2).
/// 기존 run_git과 같은 단일 관문 — run_git이 빈 env로 이 함수에 위임한다.
pub async fn run_git_env(
    cwd: Option<&Path>,
    args: &[&str],
    extra_env: &[(&str, &str)],
    timeout_secs: u64,
) -> Result<GitOutput, IpcError> {
    let git = git_path().ok_or_else(|| {
        IpcError::new(
            ErrorCode::GitNotFound,
            text_git_net::git_executable_not_found(),
        )
    })?;

    let mut cmd = Command::new(git);
    cmd.args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("LC_ALL", "C")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    for (k, v) in extra_env {
        cmd.env(k, v);
    }
    if let Some(cwd) = cwd {
        cmd.current_dir(cwd);
    }
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW: 콘솔 창 깜빡임 방지
    #[cfg(unix)]
    cmd.process_group(0); // 새 프로세스 그룹 리더 — 타임아웃 시 손자까지 killpg로 정리

    // 스폰부터 수집까지 잰다 — 이 앱에서 git 비용은 **프로세스 생성**이 지배한다(이 머신 실측 바닥 ≈60ms,
    // `DOCS/file-tree-performance-design.md`). 여기 한 곳이 모든 git 호출의 관문이라 로그도 여기 하나면 된다.
    // `GPV_GIT_TIMING=1` 일 때만 찍는다 — 상시 켜면 status 배치 한 번에 수십 줄이 쌓인다.
    let timing = std::env::var_os("GPV_GIT_TIMING").is_some();
    let started = timing.then(std::time::Instant::now);

    let child = cmd
        .spawn()
        .map_err(|e| IpcError::new(ErrorCode::Io, text_git_net::git_spawn_failed(e)))?;
    let pid = child.id();

    // 타임아웃 시 future drop → kill_on_drop이 **직계** 프로세스를 정리하고,
    // kill_group이 살아남은 손자(git-remote-https 등)까지 마저 거둔다.
    let out = tokio::time::timeout(Duration::from_secs(timeout_secs), child.wait_with_output())
        .await
        .map_err(|_| {
            kill_group(pid);
            IpcError::new(
                ErrorCode::Timeout,
                text_git_net::git_timed_out(args.first().unwrap_or(&""), timeout_secs),
            )
        })?
        .map_err(|e| IpcError::new(ErrorCode::Io, text_git_net::git_output_collect_failed(e)))?;

    if let Some(t0) = started {
        // 인자 전문을 찍는다 — 어떤 하위 명령이 느린지가 핵심이고, 인자는 배열이라 비밀이 섞이지 않는다.
        log::info!(
            "[git] {}ms {:?} cwd={} out={}B",
            t0.elapsed().as_millis(),
            args,
            cwd.map(|p| p.display().to_string()).unwrap_or_default(),
            out.stdout.len()
        );
    }

    Ok(GitOutput {
        code: out.status.code().unwrap_or(-1),
        stdout: out.stdout,
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    })
}

/// stdin으로 데이터를 전달하는 변형 — 커밋 메시지 등 사용자 입력을 인자 대신 stdin으로 보낸다.
pub async fn run_git_with_stdin(
    cwd: Option<&Path>,
    args: &[&str],
    stdin_data: &[u8],
    timeout_secs: u64,
) -> Result<GitOutput, IpcError> {
    let git = git_path().ok_or_else(|| {
        IpcError::new(
            ErrorCode::GitNotFound,
            text_git_net::git_executable_not_found(),
        )
    })?;

    let mut cmd = Command::new(git);
    cmd.args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("LC_ALL", "C")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    if let Some(cwd) = cwd {
        cmd.current_dir(cwd);
    }
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000);
    #[cfg(unix)]
    cmd.process_group(0); // 새 프로세스 그룹 리더 — 타임아웃 시 손자까지 killpg로 정리

    let mut child = cmd
        .spawn()
        .map_err(|e| IpcError::new(ErrorCode::Io, text_git_net::git_spawn_failed(e)))?;

    let pid = child.id();
    let mut stdin = child.stdin.take().expect("stdin piped");
    let data = stdin_data.to_vec();
    let write_stdin = async move {
        use tokio::io::AsyncWriteExt;
        let _ = stdin.write_all(&data).await; // drop이 stdin을 닫아 EOF 전달
    };

    let out = tokio::time::timeout(Duration::from_secs(timeout_secs), async {
        let (_, out) = tokio::join!(write_stdin, child.wait_with_output());
        out
    })
    .await
    .map_err(|_| {
        kill_group(pid);
        IpcError::new(
            ErrorCode::Timeout,
            text_git_net::git_timed_out(args.first().unwrap_or(&""), timeout_secs),
        )
    })?
    .map_err(|e| IpcError::new(ErrorCode::Io, text_git_net::git_output_collect_failed(e)))?;

    Ok(GitOutput {
        code: out.status.code().unwrap_or(-1),
        stdout: out.stdout,
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    })
}

/// stderr를 라인 단위로 콜백에 흘려보내며 실행한다 (push/pull/fetch `--progress`).
/// git 진행 출력은 CR 갱신이라 라인 단위(=단계 단위) 정도의 granularity를 가진다.
pub async fn run_git_streaming(
    cwd: &Path,
    args: &[&str],
    timeout_secs: u64,
    mut on_stderr_line: impl FnMut(String),
) -> Result<GitOutput, IpcError> {
    let git = git_path().ok_or_else(|| {
        IpcError::new(
            ErrorCode::GitNotFound,
            text_git_net::git_executable_not_found(),
        )
    })?;

    let mut cmd = Command::new(git);
    cmd.args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("LC_ALL", "C")
        .current_dir(cwd)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000);
    #[cfg(unix)]
    cmd.process_group(0); // 새 프로세스 그룹 리더 — 타임아웃 시 손자까지 killpg로 정리

    let mut child = cmd
        .spawn()
        .map_err(|e| IpcError::new(ErrorCode::Io, text_git_net::git_spawn_failed(e)))?;

    let pid = child.id();
    let stderr = child.stderr.take().expect("stderr piped");
    let mut stdout = child.stdout.take().expect("stdout piped");

    let (status, stdout_buf, err_lines) =
        tokio::time::timeout(Duration::from_secs(timeout_secs), async {
            let stdout_task = async {
                use tokio::io::AsyncReadExt;
                let mut buf = Vec::new();
                let _ = stdout.read_to_end(&mut buf).await;
                buf
            };
            let stderr_task = async {
                use tokio::io::AsyncBufReadExt;
                let mut lines = tokio::io::BufReader::new(stderr).lines();
                let mut collected = Vec::new();
                while let Ok(Some(line)) = lines.next_line().await {
                    on_stderr_line(line.clone());
                    collected.push(line);
                }
                collected
            };
            let (stdout_buf, err_lines) = tokio::join!(stdout_task, stderr_task);
            let status = child.wait().await;
            (status, stdout_buf, err_lines)
        })
        .await
        .map_err(|_| {
            kill_group(pid);
            IpcError::new(
                ErrorCode::Timeout,
                text_git_net::git_timed_out(args.first().unwrap_or(&""), timeout_secs),
            )
        })?;

    let status =
        status.map_err(|e| IpcError::new(ErrorCode::Io, text_git_net::git_wait_failed(e)))?;

    Ok(GitOutput {
        code: status.code().unwrap_or(-1),
        stdout: stdout_buf,
        stderr: err_lines.join("\n"),
    })
}

/// 타임아웃/취소 시 git 자식의 **프로세스 그룹 전체**를 정리한다.
///
/// tokio의 `kill_on_drop`은 직계 PID 하나만 SIGKILL한다(`Kill for Child` →
/// `std::process::Child::kill()`). 그런데 https 원격의 fetch/push는
/// `git remote-https` → `git-remote-https` 손자·증손자를 fork하므로, 직계만 죽이면
/// 그들이 살아남아 앱 cgroup에 영구 잔류한다 — 2026-08 systemd-oomd 강제 종료의
/// 기여 경로 중 하나였다(6일간 fetch 2만 회 × 타임아웃분).
/// spawn 시 `process_group(0)`으로 새 그룹을 만들어 두었기에 그룹째 거둘 수 있다.
#[allow(unused_variables)]
fn kill_group(pid: Option<u32>) {
    #[cfg(unix)]
    if let Some(pid) = pid {
        if pid > 1 {
            // 그룹 id == 리더 pid. 리더가 이미 죽었어도 그룹에 멤버가 남아 있으면 유효하다.
            unsafe {
                libc::killpg(pid as i32, libc::SIGKILL);
            }
        }
    }
}

#[cfg(all(test, not(windows)))]
mod tests {
    use super::*;

    #[test]
    fn parse_git_version_reads_major_minor() {
        assert_eq!(parse_git_version("git version 2.50.1 (Apple Git-155)\n"), Some((2, 50)));
        assert_eq!(parse_git_version("git version 2.18.0"), Some((2, 18)));
        assert_eq!(parse_git_version("git version 2.45.2.windows.1"), Some((2, 45)));
        assert_eq!(parse_git_version("xcrun: error: invalid active developer path"), None);
    }

    #[test]
    fn pick_git_skips_too_old_and_falls_back_to_first() {
        let old = PathBuf::from("/usr/local/bin/git");
        let new = PathBuf::from("/usr/bin/git");
        let version = |p: &Path| if p == old.as_path() { Some((2, 18)) } else { Some((2, 50)) };
        assert_eq!(pick_git(&[old.clone(), new.clone()], version), Some(new.clone()));
        // 버전을 묻는 것은 첫 충분한 후보에서 멈춘다 — 뒤 후보(CLT 없는 /usr/bin/git shim)를 깨우지 않는다.
        let asked = std::cell::RefCell::new(Vec::new());
        let counting = |p: &Path| {
            asked.borrow_mut().push(p.to_path_buf());
            Some((2, 50))
        };
        assert_eq!(pick_git(&[new.clone(), old.clone()], counting), Some(new.clone()));
        assert_eq!(asked.borrow().len(), 1);
        // 모두 낮거나 버전을 못 읽으면 종전처럼 첫 후보.
        assert_eq!(pick_git(&[old.clone(), new.clone()], |_| None), Some(old.clone()));
        assert_eq!(pick_git(&[], |_| Some((2, 50))), None);
    }
}
