//! 데스크톱 도우미 `gitpervisor-remote-agent`(설계서 §3.1) — 캡쳐 자식 감독 · 입력 주입 · 세션 종료 정리.
//!
//! 이 크레이트에는 네트워크 코드가 없다(`Cargo.toml` 에 네트워크 크레이트가 없다). 관리자·SYSTEM 권한으로 돌 수 있는
//! 프로세스가 인터넷 바이트를 파싱하지 않게 하려는 것이라, 상대는 같은 PC 의 호스트 net 하나뿐이다.
//!
//! 스레드: **주 스레드가 세션 상태를 혼자 갖고** 이벤트를 하나씩 처리한다(net 메시지 · 링크 끊김 · 종료 신호 · 패닉 ·
//! 캡쳐 포기). 그래서 세션 종료 정리는 계기가 무엇이든 한 곳에서 한 번만 돈다(§11.1). 비동기 런타임은
//! 쓰지 않는다 — 블로킹 읽기 스레드(net stdin · 캡쳐 자식 stdout)와 감독 스레드 하나로 충분하다.
//! Wayland 의 포털 호출(zbus)도 블로킹 API 로만 부른다 — zbus 가 안에서 실행기 스레드 하나를 돌릴 뿐이다.

use std::io::{self, Read, Write};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Instant;

use gpv_remote_core::display_restore_file::{parse_display_restore_file, AGENT_RESTORE_DISPLAYS_ARG, DISPLAY_RESTORE_FILE_MAX_BYTES};
use gpv_remote_core::local_frame::{
    check_local_version, decode_local_json_body, encode_local_json_frame, encode_local_version_frame, encode_local_video_frame, encode_local_view_video_frame, parse_local_frame_prefix,
    AgentToNetMessage, LocalFrameError, LocalFrameKind, NetToAgentMessage, AGENT_ELEVATED_TOKEN_CHECK_ARG, AGENT_EXIT_ELEVATED_TOKEN, LOCAL_FRAME_PREFIX_BYTES,
};

/// `eprintln!` 은 stderr 가 끊기면 패닉한다. net 이 죽은 뒤(도우미의 stderr 가 net 이 쥔 파이프일 때)가 바로 세션 종료
/// 정리가 도는 때라, 로그 한 줄 때문에 정리가 중간에 끊기면 안 된다 — 쓰기 실패를 버리는 것은 그래서다.
macro_rules! agent_log {
    ($($arg:tt)*) => {
        crate::write_agent_log(format_args!($($arg)*))
    };
}

// 인자를 조립할 후보가 있는 빌드에만: 가짜(시험 무늬) · Windows(`--capture` 의 DXGI 원본) · Linux X11 · macOS(`--capture` 의 그 OS 원본).
#[cfg(any(windows, target_os = "linux", target_os = "macos", feature = "fake-agent"))]
mod capture_args;
#[cfg(windows)]
mod capture_dxgi_change_map;
#[cfg(windows)]
mod capture_dxgi_windows;
// 화면이 내보낼 크기보다 클 때의 CPU 축소 — X11 · macOS 원본이 쓰고, Windows 는 GPU 가 없는 PC 에서만 쓴다.
#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
mod capture_frame_scale;
#[cfg(target_os = "macos")]
mod capture_macos;
#[cfg(target_os = "macos")]
mod capture_macos_stream;
#[cfg(target_os = "linux")]
mod capture_pipewire;
mod capture_snapshot;
mod capture_supervisor;
#[cfg(feature = "fake-agent")]
mod capture_corpus;
#[cfg(feature = "remote-fault-injection")]
mod capture_fault_injection;
#[cfg(feature = "fake-agent")]
mod capture_test_pattern;
#[cfg(target_os = "linux")]
mod capture_x11;
mod control_reach;
#[cfg(windows)]
mod control_reach_windows;
mod desktop_backend;
mod desktop_lock;
#[cfg(target_os = "macos")]
mod desktop_macos;
#[cfg(target_os = "linux")]
mod desktop_wayland;
#[cfg(target_os = "linux")]
mod desktop_x11;
#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
mod display_layout;
#[cfg(target_os = "macos")]
mod displays_macos;
#[cfg(windows)]
mod displays_windows;
#[cfg(target_os = "linux")]
mod displays_x11;
#[cfg(windows)]
mod h264_mf_software_windows;
// 세션 · FFI 는 macOS 에만 있다 — 순수 함수(Annex B 변환 등)의 테스트는 어느 OS 에서나 돈다.
#[cfg(any(target_os = "macos", test))]
mod h264_videotoolbox_macos;
mod host_clipboard;
mod host_cpus;
#[cfg(target_os = "linux")]
mod inject_wayland;
#[cfg(windows)]
mod inject_windows;
#[cfg(windows)]
mod input_relay_windows;
#[cfg(target_os = "macos")]
mod inject_macos;
#[cfg(target_os = "linux")]
mod inject_x11;
mod logon_child;
#[cfg(windows)]
mod logon_child_windows;
mod logon_macos_console;
mod logon_revoke_reconcile;
mod logon_service_decision;
mod logon_service_plan;
#[cfg(windows)]
mod logon_service_win32;
#[cfg(windows)]
mod logon_service_windows;
#[cfg(target_os = "macos")]
mod macos_sys;
pub mod native_capture;
#[cfg(target_os = "linux")]
mod portal_linux;
mod screen_codec_capture;
#[cfg(test)]
mod screen_codec_vector_export;
mod screen_rate_control;
#[cfg(windows)]
mod screen_saver_windows;
mod session_guard;

use capture_supervisor::CaptureSupervisor;
use desktop_backend::DesktopBackend;
use session_guard::{SessionEndTrigger, SessionGuard};

/// net 과의 링크가 닫혔다(stdin EOF) — 세션을 정리하고 끝난 정상 종료.
pub const AGENT_EXIT_OK: i32 = 0;
pub const AGENT_EXIT_BAD_ARGS: i32 = 2;
/// net 의 첫 프레임이 `Version` 이 아니거나 앱 버전이 다르다(§8.5).
pub const AGENT_EXIT_VERSION_MISMATCH: i32 = 3;
/// net 이 보낸 프레임을 읽지 못했다(깨진 프레임 · 모르는 메시지 · 처리보다 빨리 쌓인 메시지) — 세션은 링크 끊김으로 정리했다.
pub const AGENT_EXIT_LINK_BROKEN: i32 = 4;
/// 종료 신호(SIGTERM · SIGINT · SIGHUP)를 받아 세션을 정리하고 끝났다.
pub const AGENT_EXIT_TERMINATED: i32 = 5;
/// 가짜 입력 기록 파일을 못 열었거나 스레드를 못 띄웠다.
pub const AGENT_EXIT_STARTUP_FAILED: i32 = 6;
// 7 = `gpv_remote_core::local_frame::AGENT_EXIT_ELEVATED_TOKEN`(승격된 토큰이라 시작을 거부했다) — net 도 읽는 값이라 core 에 있다.
/// 어느 스레드든 패닉했다 — 세션을 정리하고 끝났다(Rust 의 패닉 종료 코드와 같은 값).
pub const AGENT_EXIT_PANICKED: i32 = 101;

/// 가짜 도우미에 이 환경 변수를 주면 제어 세션이 시작된 뒤 호스트에서 그 값을 복사한 것처럼 보인다(호스트 → 뷰어 클립보드 시험 —
/// `host_clipboard::FakeHostClipboard`). 환경 변수라 net 을 거쳐 띄운 도우미에도 닿는다.
#[cfg(feature = "fake-agent")]
pub const FAKE_AGENT_HOST_CLIPBOARD_ENV: &str = "GPV_FAKE_AGENT_HOST_CLIPBOARD";

/// 주 루프가 아직 꺼내지 않은 net 메시지의 상한. 읽기 스레드는 세션의 끝을 바로 보려고 주 루프를 기다리지 않고 읽으므로,
/// 상한이 없으면 뷰어가 일으킨 캡쳐 재시작이 처리 속도(자식 kill + spawn)보다 빨리 와서 끝없이 쌓인다. 넘기면 링크가
/// 깨진 것으로 보고 세션을 정리한다. 정상 사용이 닿지 않는 크기여야 한다: 주 스레드가 가장 오래 멎는 것이 캡쳐 정지
/// 대기(`capture_supervisor::CAPTURE_STOP_TIMEOUT_MS` 2초)이고 그동안 올 수 있는 입력 메시지는 net 의 초당 이벤트
/// 상한(1,000)만큼이라 2,000개다.
const AGENT_NET_BACKLOG_MAX_MESSAGES: usize = 8_192;

fn write_agent_log(message: std::fmt::Arguments) {
    // 이유는 `agent_log!` 위 주석 — stderr 가 끊겼으면 적을 곳이 없다.
    let _ = write_agent_log_line(&mut io::stderr(), message);
}

/// 줄을 다 만든 뒤 한 번에 쓴다. 캡쳐 자식들은 도우미의 stderr 를 물려받아 같은 파이프에 쓰는데, stderr 에는 버퍼가 없어 `writeln!` 은 조각마다
/// 따로 쓴다 — 화면 둘이 같은 순간에 다시 뜨면 두 자식의 줄이 글자째 섞였다(2026-12-28, e2e 74 의 로그 단언이 그래서 빨갰다).
fn write_agent_log_line(out: &mut impl Write, message: std::fmt::Arguments) -> io::Result<()> {
    out.write_all(format!("gpv-remote-agent: {message}\n").as_bytes())
}

/// `args` 는 실행 파일 이름을 뺀 인자(argv[1..])다. 돌려주는 값이 프로세스 종료 코드다(`AGENT_EXIT_*`).
///
/// `--child`: stdin 으로 `NetToAgentMessage` 프레임을 받고 stdout 으로 `AgentToNetMessage`
/// 프레임과 Video 프레임(캡쳐 자식 stdout 의 FLV 조각 그대로)을 낸다. stdin EOF 면 세션을 정리하고 끝난다.
/// 피처 `fake-agent` 가 켜진 빌드만 `--fake --fake-input-log <file>` 을 안다.
///
/// `--elevated-token-check`(이 인자 하나만): 자식 모드로 떠도 되는 토큰인지만 답하고 끝난다 — 호스트 net 이 시작할 때 묻는다.
///
/// `--capture …`: 캡쳐 자식 모드(`native_capture`) — 자식 모드의 도우미가 자기 자신을 이 모드로 띄운다. 돌려주는 값은 `CAPTURE_EXIT_*`.
///
/// `--snapshot …`: 모니터 고르기 카드의 축소 화면 한 장(`capture_snapshot`) — `--capture` 와 같은 인자를 받는다.
///
/// Windows 의 `--input-relay-launcher` · `--input-relay <핸들>` · `--input-relay-sas`(정확히 그 모양만): 권한 입력 중계(`input_relay_windows`). 승격 토큰
/// 거부의 예외이고, 거꾸로 SYSTEM 이 아니면 바로 끝난다. 다른 OS 에서는 모르는 인자다.
///
/// Windows 의 `--logon-child …`: 로그온 화면 서비스가 콘솔 세션에 SYSTEM 으로 띄운 도우미(`logon_child_windows`) — 세션 루프는 `--child` 와 같다.
pub fn run_remote_agent(app_version: &str, args: Vec<String>) -> i32 {
    if args.first().map(String::as_str) == Some(native_capture::NATIVE_CAPTURE_ARG) {
        return native_capture::run_native_capture(&args[1..]);
    }
    if args.first().map(String::as_str) == Some(capture_snapshot::CAPTURE_SNAPSHOT_ARG) {
        return capture_snapshot::run_capture_snapshot(&args[1..]);
    }
    #[cfg(windows)]
    if let Some(mode) = input_relay_windows::input_relay_mode_of_args(&args) {
        return input_relay_windows::run_input_relay_mode(mode);
    }
    if args.first().map(String::as_str) == Some(gpv_remote_core::local_frame::AGENT_LOGON_SERVICE_ARG) {
        return run_logon_service_args(app_version, &args);
    }
    // 승격 토큰 거부(`agent_child_mode_refusal`)의 예외 — 거꾸로 SYSTEM 이 아니면 시작하지 않는다(logon_child)
    if args.first().map(String::as_str) == Some(gpv_remote_core::local_frame::AGENT_LOGON_CHILD_ARG) {
        return logon_child::run_logon_child_args(app_version, &args);
    }
    if args.first().map(String::as_str) == Some(AGENT_RESTORE_DISPLAYS_ARG) {
        return run_display_restore_mode(&args[1..]);
    }
    // 토큰 검사는 그 인자 하나일 때만의 모드다 — 자식 모드의 인자와 섞이면 모르는 인자로 끝난다.
    let token_check_only = args.len() == 1 && args[0] == AGENT_ELEVATED_TOKEN_CHECK_ARG;
    let options = if token_check_only {
        None
    } else {
        match parse_agent_args(&args) {
            Ok(options) => Some(options),
            Err(problem) => {
                agent_log!("{problem}");
                return AGENT_EXIT_BAD_ARGS;
            }
        }
    };
    // 가짜 도우미도 같이 거부한다 — 가르면 dev 와 e2e 가 출하 경로와 다른 시작을 잰다.
    if let Some(refusal) = agent_child_mode_refusal() {
        agent_log!("the agent does not run in child mode: {refusal}. An elevated agent would let the remote side control elevated windows — start Gitpervisor without administrator (root) rights");
        return AGENT_EXIT_ELEVATED_TOKEN;
    }
    // 출하 빌드의 자식 모드에는 고를 것이 없다 — 옵션은 가짜 모드의 기록 파일뿐이다.
    #[cfg_attr(not(feature = "fake-agent"), allow(unused_variables))]
    let Some(options) = options else { return AGENT_EXIT_OK };
    let (events, incoming) = mpsc::channel();
    let backlog = Arc::new(NetInputBacklog::default());
    let session_end_queued = {
        let backlog = Arc::clone(&backlog);
        move || backlog.session_end_is_queued()
    };
    #[cfg(feature = "fake-agent")]
    let backend = match &options.fake_input_log {
        None => DesktopBackend::for_this_os(session_end_queued),
        Some(input_log) => match desktop_backend::FakeDesktop::open(input_log) {
            Ok(fake) => DesktopBackend::Fake(fake),
            Err(error) => {
                agent_log!("fake input log {} could not be opened: {error}", input_log.display());
                return AGENT_EXIT_STARTUP_FAILED;
            }
        },
    };
    #[cfg(not(feature = "fake-agent"))]
    let backend = DesktopBackend::for_this_os(session_end_queued);
    if matches!(backend, DesktopBackend::Unavailable) {
        agent_log!("no desktop backend is available here: sessions get no video and input is dropped");
    }

    // 다른 스레드를 띄우기 전에 부른다 — 이후의 스레드가 막힌 신호 마스크를 물려받아야 한다.
    #[cfg(unix)]
    watch_termination_signals(events.clone());
    post_panics_to_agent_loop(events.clone());
    let capture_program = std::env::current_exe()
        .inspect_err(|error| agent_log!("this agent's own path could not be read, so `--capture` children cannot start: {error}"))
        .ok();
    serve_net_link(app_version, io::stdin(), NetFrameWriter::new(Box::new(io::stdout())), backend, capture_program, events, incoming, backlog, None)
}

/// `--logon-service`(이 인자 하나만): Windows 로그온 화면 서비스 본체(`logon_service_windows`). 다른 OS 에는 이 모드가 없다 — 맥 감독은
/// L2 단계에서 따로 만든다(DOCS/remote-logon-screen-design.md §8.2).
fn run_logon_service_args(app_version: &str, args: &[String]) -> i32 {
    if args.len() != 1 {
        agent_log!("{} takes no other arguments", args[0]);
        return AGENT_EXIT_BAD_ARGS;
    }
    #[cfg(windows)]
    return logon_service_windows::run_logon_service_mode(app_version);
    #[cfg(not(windows))]
    {
        let _ = app_version;
        agent_log!("{} is a Windows service mode; this OS has no logon-screen service yet", args[0]);
        AGENT_EXIT_BAD_ARGS
    }
}

/// `--restore-displays <파일>`(가짜 빌드는 뒤에 `--fake --fake-input-log <기록>` 을 더 받는다): 세션이 바꾼 해상도를 복구 파일대로 되돌리고
/// 끝난다(원격 도입 설계서 §8-N) — 도우미가 세션 끝 정리 없이 죽었거나 net 까지 죽었을 때 호스트 net 이 부른다. 파일은 믿지 않는다:
/// 크기 · 형식을 보고(`parse_display_restore_file`), 되돌릴 해상도도 지금 그 모니터의 목록에 있을 때만 건다. 승격 토큰 거부를 하지 않는
/// 것은 이 모드가 입력을 넣지도 화면을 잡지도 않아서다.
fn run_display_restore_mode(args: &[String]) -> i32 {
    let (path, fake_input_log) = match args {
        [path] => (PathBuf::from(path), None),
        #[cfg(feature = "fake-agent")]
        [path, fake, flag, log] if fake == "--fake" && flag == "--fake-input-log" => (PathBuf::from(path), Some(PathBuf::from(log))),
        _ => {
            agent_log!("{AGENT_RESTORE_DISPLAYS_ARG} takes exactly one file path");
            return AGENT_EXIT_BAD_ARGS;
        }
    };
    let mut bytes = Vec::new();
    let read = std::fs::File::open(&path).and_then(|file| file.take(DISPLAY_RESTORE_FILE_MAX_BYTES as u64 + 1).read_to_end(&mut bytes));
    if let Err(error) = read {
        agent_log!("display restore file {} could not be read: {error}", path.display());
        return AGENT_EXIT_STARTUP_FAILED;
    }
    let entries = match parse_display_restore_file(&bytes) {
        Ok(entries) => entries,
        Err(problem) => {
            agent_log!("display restore file {} was not used: {problem}", path.display());
            return AGENT_EXIT_STARTUP_FAILED;
        }
    };
    #[cfg(feature = "fake-agent")]
    if let Some(input_log) = fake_input_log {
        return match desktop_backend::FakeDesktop::open(&input_log) {
            Ok(mut fake) => {
                fake.restore_display_modes(&entries);
                AGENT_EXIT_OK
            }
            Err(error) => {
                agent_log!("fake input log {} could not be opened: {error}", input_log.display());
                AGENT_EXIT_STARTUP_FAILED
            }
        };
    }
    #[cfg(not(feature = "fake-agent"))]
    let _: Option<PathBuf> = fake_input_log;
    desktop_backend::restore_display_modes_on_this_os(&entries);
    AGENT_EXIT_OK
}

#[derive(Debug)]
struct AgentChildOptions {
    /// Some = 가짜 모드.
    #[cfg(feature = "fake-agent")]
    fake_input_log: Option<PathBuf>,
}

/// 자식 모드의 도우미가 이 토큰으로 떠도 되는가(§7.5). None = 된다.
fn agent_child_mode_refusal() -> Option<String> {
    #[cfg(windows)]
    {
        control_reach_windows::child_mode_token_refusal(&control_reach_windows::this_process_integrity_rid())
    }
    // macOS 도 같은 규칙이다 — root 로 뜬 도우미가 CGEventPost 로 넣는 입력은 root 프로세스의 것이다.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        linux_child_mode_refusal(unsafe { libc::geteuid() })
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    {
        None
    }
}

/// Linux(· macOS) 판의 승격 검사: root 로 뜬 도우미는 X 서버의 모든 창에 입력을 넣고 화면을 잡는 일을 root 로 한다 — GUI 를 sudo 로 띄운
/// 김에 원격 조작자가 root 프로세스를 얻는 길을 닫는다. 보는 것은 실효 UID 다(setuid 로 뜬 경우도 막는다).
#[cfg(any(target_os = "linux", target_os = "macos", test))]
fn linux_child_mode_refusal(effective_uid: u32) -> Option<String> {
    (effective_uid == 0).then(|| "this process runs as root (effective uid 0)".to_string())
}

/// 모르는 인자는 조용히 넘기지 않는다 — 피처가 꺼진 빌드가 `--fake` 를 받으면 여기서 끝난다.
fn parse_agent_args(args: &[String]) -> Result<AgentChildOptions, String> {
    let mut child = false;
    #[cfg(feature = "fake-agent")]
    let (mut fake, mut fake_input_log) = (false, None);
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--child" => child = true,
            #[cfg(feature = "fake-agent")]
            "--fake" => fake = true,
            #[cfg(feature = "fake-agent")]
            "--fake-input-log" => fake_input_log = Some(PathBuf::from(rest.next().ok_or("--fake-input-log needs a file path")?)),
            unknown => return Err(format!("unknown argument: {unknown}")),
        }
    }
    if !child {
        return Err("expected --child".to_string());
    }
    #[cfg(feature = "fake-agent")]
    if fake != fake_input_log.is_some() {
        return Err("--fake and --fake-input-log go together".to_string());
    }
    Ok(AgentChildOptions {
        #[cfg(feature = "fake-agent")]
        fake_input_log,
    })
}

/// net 으로 나가는 프레임의 직렬화. 주 스레드(JSON)와 캡쳐 출력 스레드(Video)가 같이 쓴다 — 프레임이 섞이면 안 된다.
#[derive(Clone)]
pub(crate) struct NetFrameWriter {
    output: Arc<Mutex<Box<dyn Write + Send>>>,
    /// 0 = 주 화면. 1 이상이면 보조 화면의 캡쳐 감독이 쓰는 사본이다 — 영상은 `ViewVideo`, 실행 끝은 `ViewCaptureExited` 로 바꿔 쓴다.
    view: u8,
}

impl NetFrameWriter {
    pub(crate) fn new(output: Box<dyn Write + Send>) -> Self {
        Self { output: Arc::new(Mutex::new(output)), view: 0 }
    }

    /// 같은 출력에 쓰되 보조 화면 `view` 의 것으로 다는 사본.
    pub(crate) fn for_view(&self, view: u8) -> Self {
        Self { output: Arc::clone(&self.output), view }
    }

    /// 주 화면의 것이다 — 보조 화면의 캡쳐 포기는 그 창만 닫으므로(`ViewEnded`) 세션 끝을 알리는 알림을 보내지 않는다.
    pub(crate) fn is_main_view(&self) -> bool {
        self.view == 0
    }

    fn write_frame(&self, frame: Result<Vec<u8>, LocalFrameError>) -> io::Result<()> {
        let frame = frame.map_err(io::Error::other)?;
        let mut output = self.output.lock().unwrap_or_else(|e| e.into_inner());
        output.write_all(&frame)?;
        // Rust 의 stdout 은 파이프여도 줄 단위로 모은다 — 프레임마다 밀어내지 않으면 net 이 받지 못한다.
        output.flush()
    }

    /// 실패는 로그로만 남긴다 — net 이 사라진 것이면 stdin EOF 가 곧 세션을 끝낸다.
    pub(crate) fn send_message(&self, message: &AgentToNetMessage) {
        let view_exit;
        let message = match message {
            AgentToNetMessage::CaptureExited { code } if self.view != 0 => {
                view_exit = AgentToNetMessage::ViewCaptureExited { view: self.view, code: *code };
                &view_exit
            }
            message => message,
        };
        if let Err(error) = self.write_frame(encode_local_json_frame(message)) {
            agent_log!("a message to net was not written: {error}");
        }
    }

    pub(crate) fn send_video(&self, flv_chunk: &[u8]) -> io::Result<()> {
        if self.view == 0 {
            self.write_frame(encode_local_video_frame(flv_chunk))
        } else {
            self.write_frame(encode_local_view_video_frame(self.view, flv_chunk))
        }
    }

    fn send_version(&self, app_version: &str) -> io::Result<()> {
        self.write_frame(encode_local_version_frame(app_version))
    }
}

enum AgentLoopEvent {
    FromNet(NetToAgentMessage),
    /// net 입력 읽기 스레드의 마지막 이벤트.
    NetLinkClosed(NetLinkClose),
    CaptureGaveUp { request_id: u64 },
    ViewCaptureGaveUp { view: u8, request_id: u64 },
    // Windows 에는 이 이벤트를 보내는 곳이 없다 — 자식 모드에 잡을 수 있는 종료 신호가 없어서다(`watch_termination_signals`).
    #[cfg_attr(not(unix), allow(dead_code))]
    TerminationSignal,
    /// 주 스레드가 아닌 스레드의 패닉(패닉 훅이 보낸다).
    Panicked,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NetLinkClose {
    Eof,
    VersionRejected,
    Unreadable,
}

/// 세션의 끝이 대기열의 밀린 일을 앞지르게 하는 표시들. 읽기 스레드가 주 루프보다 얼마나 앞서 있는가: 세션의 끝이 밀린 일 뒤에
/// 줄 서면, net 이 정리를 기다리는 기한(`AGENT_SESSION_END_TIMEOUT_MS` 3초) 안에 눌린 키 해제가 돌지 못한 채 도우미가 강제
/// 종료된다(T17).
#[derive(Default)]
struct NetInputBacklog {
    /// 읽기 스레드가 본 마지막 `SessionEnd` 가 net 메시지 몇 번째인가(1부터). 본 적 없으면 0, 링크가 닫혔으면 usize::MAX.
    last_session_end_at: AtomicUsize,
    /// 주 루프가 꺼낸 net 메시지 수.
    messages_taken: AtomicUsize,
}

impl NetInputBacklog {
    /// 주 루프가 지금 처리 중인 메시지 뒤에 세션의 끝(`SessionEnd` · 링크 닫힘)이 와 있는가 — 주 스레드를 오래 막는 일(Wayland 의
    /// 동의 창 대기)이 그 끝을 기다리지 않고 비키게 한다. 지금 처리 중인 것보다 앞의 `SessionEnd` 는 이미 지난 세션의 것이다.
    fn session_end_is_queued(&self) -> bool {
        self.last_session_end_at.load(Ordering::SeqCst) > self.messages_taken.load(Ordering::SeqCst)
    }
}

/// 세션의 끝이 대기열 뒤에 와 있으면 하지 않고 넘기는 일인가. 끝나는 세션의 화면을 다시 잡거나 입력을 더 넣을 이유가 없고,
/// 눌린 키와 돌던 캡쳐는 종료 정리가 거둔다. `SessionStart` 는 넘기지 않는다 — 끝 뒤에 올 다음 세션의 것이다. 잠그기 둘도 넘기지
/// 않는다 — 뷰어가 청한 잠금이 바로 뒤의 끝(망 끊김 · net 죽음 포함)에 밀려 사라지면 자리를 비운 PC 가 열린 채 남는다.
fn net_message_yields_to_session_end(message: &NetToAgentMessage) -> bool {
    match message {
        NetToAgentMessage::CaptureStart { .. }
        | NetToAgentMessage::CaptureStop
        | NetToAgentMessage::ScreenRequest { .. }
        | NetToAgentMessage::ScreenReset { .. }
        | NetToAgentMessage::Inject { .. }
        | NetToAgentMessage::ReleaseAll
        | NetToAgentMessage::Unlock
        | NetToAgentMessage::ClipboardText { .. }
        // 끝 정리가 어차피 되돌린다
        | NetToAgentMessage::SetDisplayMode { .. }
        | NetToAgentMessage::DisplayThumbnails
        | NetToAgentMessage::ViewCaptureStart { .. }
        | NetToAgentMessage::ViewCaptureStop { .. }
        | NetToAgentMessage::InputView { .. } => true,
        NetToAgentMessage::SessionStart { .. } | NetToAgentMessage::SessionEnd { .. } | NetToAgentMessage::LockDesktop | NetToAgentMessage::LockOnEnd { .. } => false,
    }
}

/// 양쪽이 먼저 `Version` 을 보내고, 그 뒤로는 net 의 메시지를 하나씩 처리한다. 돌려주는 값은 종료 코드다. `logon_child` = `--logon-child` 의 규칙.
#[allow(clippy::too_many_arguments)]
fn serve_net_link(
    app_version: &str,
    net_input: impl Read + Send + 'static,
    net: NetFrameWriter,
    backend: DesktopBackend,
    capture_program: Option<PathBuf>,
    events: mpsc::Sender<AgentLoopEvent>,
    incoming: mpsc::Receiver<AgentLoopEvent>,
    backlog: Arc<NetInputBacklog>,
    logon_child: Option<logon_child::LogonChildGate>,
) -> i32 {
    if let Err(error) = net.send_version(app_version) {
        agent_log!("the version frame was not written to net: {error}");
        return AGENT_EXIT_LINK_BROKEN;
    }
    let capture_gave_up = events.clone();
    let events_for_views = events.clone();
    let capture = CaptureSupervisor::spawn_thread(net.clone(), backend.capture_desktop_probe(), move |request_id| {
        // 주 루프가 이미 끝났으면 프로세스가 내려가는 중이다 — 알릴 곳이 없다.
        let _ = capture_gave_up.send(AgentLoopEvent::CaptureGaveUp { request_id });
    });
    let capture = match capture {
        Ok(capture) => capture,
        Err(error) => {
            agent_log!("the capture supervisor thread did not start: {error}");
            return AGENT_EXIT_STARTUP_FAILED;
        }
    };
    let our_version = app_version.to_string();
    let reader_backlog = Arc::clone(&backlog);
    let net_reader = std::thread::Builder::new().name("gpv-agent-net-input".into()).spawn(move || {
        let close = read_net_frames(&our_version, net_input, &events, &reader_backlog);
        // 위와 같다 — 주 루프가 먼저 끝났으면 받을 곳이 없다.
        let _ = events.send(AgentLoopEvent::NetLinkClosed(close));
    });
    if let Err(error) = net_reader {
        agent_log!("the net input thread did not start: {error}");
        return AGENT_EXIT_STARTUP_FAILED;
    }

    let desktop_probe = backend.capture_desktop_probe();
    let view_net = net.clone();
    let view_gave_up = events_for_views;
    let spawn_view_capture = move |view: u8| {
        let gave_up = view_gave_up.clone();
        CaptureSupervisor::spawn_view_thread(view_net.for_view(view), desktop_probe, move |request_id| {
            // 위와 같다 — 주 루프가 이미 끝났으면 알릴 곳이 없다.
            let _ = gave_up.send(AgentLoopEvent::ViewCaptureGaveUp { view, request_id });
        })
    };
    let mut guard = SessionGuard::new(backend, capture, capture_program, net).with_logon_child(logon_child).with_view_captures(Box::new(spawn_view_capture));
    match catch_unwind(AssertUnwindSafe(|| run_agent_event_loop(&mut guard, &incoming, &backlog))) {
        Ok(exit_code) => exit_code,
        Err(_) => {
            // 주 스레드 자신의 패닉 — 훅이 보낸 이벤트를 받을 루프가 없으므로 여기서 정리한다.
            guard.end_session(SessionEndTrigger::Panic);
            AGENT_EXIT_PANICKED
        }
    }
}

fn run_agent_event_loop(guard: &mut SessionGuard, incoming: &mpsc::Receiver<AgentLoopEvent>, backlog: &NetInputBacklog) -> i32 {
    loop {
        // 세션 동안에는 이벤트가 없어도 깨어난다 — 화면 보호기를 걷고, 모니터 구성 변화(§11.3)와 입력이 닿지 않는 상태(승격 창 ·
        // 보안 화면, §7.5)를 재서 뷰어에 알린다.
        let event = match guard.desktop_probe_due_at() {
            None => incoming.recv().map_err(|mpsc::RecvError| mpsc::RecvTimeoutError::Disconnected),
            Some(due_at) => incoming.recv_timeout(due_at.saturating_duration_since(Instant::now())),
        };
        match event {
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Ok(AgentLoopEvent::FromNet(message)) => {
                let position = backlog.messages_taken.fetch_add(1, Ordering::SeqCst) + 1;
                if position < backlog.last_session_end_at.load(Ordering::SeqCst) && net_message_yields_to_session_end(&message) {
                    continue;
                }
                guard.on_net_message(message);
            }
            Ok(AgentLoopEvent::CaptureGaveUp { request_id }) => guard.on_capture_gave_up(request_id),
            Ok(AgentLoopEvent::ViewCaptureGaveUp { view, request_id }) => guard.on_view_capture_gave_up(view, request_id),
            Ok(AgentLoopEvent::NetLinkClosed(close)) => {
                guard.end_session(SessionEndTrigger::NetLinkLost);
                return match close {
                    NetLinkClose::Eof => AGENT_EXIT_OK,
                    NetLinkClose::VersionRejected => AGENT_EXIT_VERSION_MISMATCH,
                    NetLinkClose::Unreadable => AGENT_EXIT_LINK_BROKEN,
                };
            }
            Ok(AgentLoopEvent::TerminationSignal) => {
                guard.end_session(SessionEndTrigger::TerminationSignal);
                return AGENT_EXIT_TERMINATED;
            }
            Ok(AgentLoopEvent::Panicked) => {
                guard.end_session(SessionEndTrigger::Panic);
                return AGENT_EXIT_PANICKED;
            }
            // 보내는 쪽이 전부 사라졌다 — 읽기 스레드도 없다는 뜻이라 링크가 끊긴 것과 같다.
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                guard.end_session(SessionEndTrigger::NetLinkLost);
                return AGENT_EXIT_LINK_BROKEN;
            }
        }
        // 입력이 끊이지 않고 오면 위의 기한이 차지 않는다 — 이벤트를 처리한 뒤에도 때가 됐는지 본다.
        guard.probe_desktop_if_due(Instant::now());
    }
}

fn read_net_frames(our_version: &str, mut net_input: impl Read, events: &mpsc::Sender<AgentLoopEvent>, backlog: &NetInputBacklog) -> NetLinkClose {
    let mut version_checked = false;
    let mut messages_queued = 0usize;
    let close = loop {
        let body = match read_net_json_frame(&mut net_input) {
            Ok(body) => body,
            Err(close) => break close,
        };
        if !version_checked {
            // 버전이 다른 net 의 메시지는 하나도 처리하지 않는다 — 모르는 요청이 조용히 사라지는 것을 막는 검사다(§8.5).
            if let Err(error) = check_local_version(&body, our_version) {
                agent_log!("net was rejected: {error}");
                break NetLinkClose::VersionRejected;
            }
            version_checked = true;
            continue;
        }
        match decode_local_json_body::<NetToAgentMessage>(&body) {
            Ok(message) => {
                if messages_queued.saturating_sub(backlog.messages_taken.load(Ordering::SeqCst)) >= AGENT_NET_BACKLOG_MAX_MESSAGES {
                    agent_log!("net is {AGENT_NET_BACKLOG_MAX_MESSAGES} messages ahead of the agent; the link is treated as broken");
                    break NetLinkClose::Unreadable;
                }
                messages_queued += 1;
                if matches!(message, NetToAgentMessage::SessionEnd { .. }) {
                    // 대기열에 넣기 전에 적는다 — 주 루프가 이 `SessionEnd` 를 꺼내기 전에 그 앞의 일을 비켜야 한다.
                    backlog.last_session_end_at.store(messages_queued, Ordering::SeqCst);
                }
                // 주 루프가 끝났다 — 더 읽을 이유가 없다.
                if events.send(AgentLoopEvent::FromNet(message)).is_err() {
                    break NetLinkClose::Eof;
                }
            }
            Err(error) => {
                agent_log!("a message from net was not understood: {error}");
                break NetLinkClose::Unreadable;
            }
        }
    };
    // 링크가 닫혔다 — 대기열에 남은 일은 전부 세션 정리 앞에서 비킨다.
    backlog.last_session_end_at.store(usize::MAX, Ordering::SeqCst);
    close
}

fn read_net_json_frame(net_input: &mut impl Read) -> Result<Vec<u8>, NetLinkClose> {
    let mut prefix = [0u8; LOCAL_FRAME_PREFIX_BYTES];
    read_exact_from_net(net_input, &mut prefix)?;
    // 길이는 본문을 읽기 전에 검사된다 — 적힌 길이만큼 버퍼를 잡아 주지 않는다.
    let body_len = match parse_local_frame_prefix(prefix) {
        Ok((LocalFrameKind::Json, body_len)) => body_len,
        Ok((LocalFrameKind::Video | LocalFrameKind::ViewVideo, _)) => {
            agent_log!("net sent a video frame, which only the agent sends");
            return Err(NetLinkClose::Unreadable);
        }
        Err(error) => {
            agent_log!("a frame from net was not readable: {error}");
            return Err(NetLinkClose::Unreadable);
        }
    };
    let mut body = vec![0u8; body_len];
    read_exact_from_net(net_input, &mut body)?;
    Ok(body)
}

/// EOF 는 프레임 경계에서든 중간에서든 "링크가 닫혔다"다 — 어느 쪽이든 할 일은 세션 정리다.
fn read_exact_from_net(net_input: &mut impl Read, buffer: &mut [u8]) -> Result<(), NetLinkClose> {
    net_input.read_exact(buffer).map_err(|error| match error.kind() {
        io::ErrorKind::UnexpectedEof | io::ErrorKind::BrokenPipe => NetLinkClose::Eof,
        _ => {
            agent_log!("reading from net failed: {error}");
            NetLinkClose::Unreadable
        }
    })
}

/// 어느 스레드가 패닉해도 주 루프가 세션을 정리하고 끝나게 한다(§11.1 의 계기 "패닉").
fn post_panics_to_agent_loop(events: mpsc::Sender<AgentLoopEvent>) {
    let print_panic = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        print_panic(info);
        // 주 루프가 이미 끝났으면 프로세스가 내려가는 중이다.
        let _ = events.send(AgentLoopEvent::Panicked);
    }));
}

/// SIGTERM · SIGINT · SIGHUP 을 전용 스레드가 `sigwait` 로 받아 주 루프에 알린다.
///
/// Windows 에는 대응이 없다: 자식 모드의 도우미를 끝내는 것은 stdin EOF 이고 `TerminateProcess` 는 잡을 수 없다
/// (그때의 캡쳐 자식은 잡 오브젝트가 거둔다). 서비스 stop 은 런처 모드(M2)의 몫이다.
#[cfg(unix)]
fn watch_termination_signals(events: mpsc::Sender<AgentLoopEvent>) {
    // sigwait 는 그 신호가 **모든** 스레드에서 막혀 있어야 한다 — 그래서 다른 스레드가 생기기 전에 여기서 막는다.
    let signals = unsafe {
        let mut signals: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut signals);
        for signal in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
            libc::sigaddset(&mut signals, signal);
        }
        let blocked = libc::pthread_sigmask(libc::SIG_BLOCK, &signals, std::ptr::null_mut());
        if blocked != 0 {
            agent_log!("termination signals are not watched: pthread_sigmask failed with {blocked}");
            return;
        }
        signals
    };
    let watcher = std::thread::Builder::new().name("gpv-agent-signals".into()).spawn(move || {
        let mut received: libc::c_int = 0;
        let waited = unsafe { libc::sigwait(&signals, &mut received) };
        if waited != 0 {
            agent_log!("termination signals are not watched: sigwait failed with {waited}");
            return;
        }
        // 주 루프가 이미 끝났으면 프로세스가 내려가는 중이다.
        let _ = events.send(AgentLoopEvent::TerminationSignal);
    });
    if let Err(error) = watcher {
        agent_log!("termination signals are not watched: the watcher thread did not start: {error}");
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;

    struct MemoryNetOutput(Arc<Mutex<Vec<u8>>>);

    impl Write for MemoryNetOutput {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap_or_else(|e| e.into_inner()).extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    pub(crate) fn memory_net_writer() -> (NetFrameWriter, Arc<Mutex<Vec<u8>>>) {
        let written = Arc::new(Mutex::new(Vec::new()));
        (NetFrameWriter::new(Box::new(MemoryNetOutput(Arc::clone(&written)))), written)
    }

    #[derive(Debug, PartialEq)]
    pub(crate) enum WrittenNetFrame {
        Version(String),
        Message(AgentToNetMessage),
        Video(usize),
    }

    pub(crate) fn written_net_frames(written: &Mutex<Vec<u8>>) -> Vec<WrittenNetFrame> {
        let written = written.lock().unwrap_or_else(|e| e.into_inner());
        let mut rest = written.as_slice();
        let mut frames = Vec::new();
        while !rest.is_empty() {
            let (kind, body_len) = parse_local_frame_prefix(rest[..LOCAL_FRAME_PREFIX_BYTES].try_into().unwrap()).unwrap();
            let body = &rest[LOCAL_FRAME_PREFIX_BYTES..LOCAL_FRAME_PREFIX_BYTES + body_len];
            frames.push(match kind {
                LocalFrameKind::Video | LocalFrameKind::ViewVideo => WrittenNetFrame::Video(body_len),
                LocalFrameKind::Json => match decode_local_json_body::<gpv_remote_core::local_frame::LocalHandshake>(body) {
                    Ok(gpv_remote_core::local_frame::LocalHandshake::Version { app }) => WrittenNetFrame::Version(app),
                    Err(_) => WrittenNetFrame::Message(decode_local_json_body(body).unwrap()),
                },
            });
            rest = &rest[LOCAL_FRAME_PREFIX_BYTES + body_len..];
        }
        frames
    }

    /// net 이 보내는 바이트열: `Version` 프레임 뒤에 메시지들.
    pub(crate) fn net_input_frames(net_version: &str, messages: &[NetToAgentMessage]) -> Vec<u8> {
        let mut bytes = encode_local_version_frame(net_version).unwrap();
        for message in messages {
            bytes.extend(encode_local_json_frame(message).unwrap());
        }
        bytes
    }

    /// 가짜 입력 기록 파일 — 테스트가 끝나면(실패해도) 지운다.
    #[cfg(feature = "fake-agent")]
    pub(crate) struct TempFakeInputLog(pub(crate) PathBuf);

    #[cfg(feature = "fake-agent")]
    impl TempFakeInputLog {
        pub(crate) fn new(test_name: &str) -> Self {
            Self(std::env::temp_dir().join(format!("gpv-remote-agent-test-{}-{test_name}.jsonl", std::process::id())))
        }

        pub(crate) fn lines(&self) -> Vec<serde_json::Value> {
            let text = std::fs::read_to_string(&self.0).unwrap();
            text.lines().map(|line| serde_json::from_str(line).unwrap()).collect()
        }
    }

    #[cfg(feature = "fake-agent")]
    impl Drop for TempFakeInputLog {
        fn drop(&mut self) {
            // 한 줄도 적히지 않아 파일이 없을 수 있다 — 지울 것이 없으면 된 것이다.
            let _ = std::fs::remove_file(&self.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::*;
    use super::*;
    use gpv_remote_core::redacted::Redacted;
    use gpv_remote_core::wire::{RemoteHostNotice, RemoteHostNoticeKind, RemoteInputEvent, RemotePermission, RemoteScreenProfile, RemoteSessionEndReason};

    #[test]
    fn an_agent_log_line_is_one_write() {
        struct Writes(Vec<String>);
        impl Write for Writes {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                self.0.push(String::from_utf8_lossy(bytes).into_owned());
                Ok(bytes.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let mut writes = Writes(Vec::new());
        write_agent_log_line(&mut writes, format_args!("capture: screen codec {}x{}, at most {} fps", 1280, 720, 60)).unwrap();
        assert_eq!(writes.0, ["gpv-remote-agent: capture: screen codec 1280x720, at most 60 fps\n"]);
    }

    /// 보조 화면 감독의 사본은 영상을 `ViewVideo`(앞에 번호)로, 실행 끝을 `ViewCaptureExited` 로 쓴다 — 주 화면의 것과 섞이면 net 이 다른
    /// 창의 영상을 주 화면 실행에 이어 붙인다.
    #[test]
    fn a_view_writer_tags_its_video_and_its_run_ends() {
        let (net, written) = memory_net_writer();
        let view = net.for_view(2);
        view.send_video(&[7, 8]).unwrap();
        view.send_message(&AgentToNetMessage::CaptureExited { code: Some(0) });
        net.send_message(&AgentToNetMessage::CaptureExited { code: None });
        net.send_video(&[9]).unwrap();
        let bytes = written.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let mut rest = bytes.as_slice();
        let mut frames = Vec::new();
        while !rest.is_empty() {
            let (kind, body_len) = parse_local_frame_prefix(rest[..LOCAL_FRAME_PREFIX_BYTES].try_into().unwrap()).unwrap();
            frames.push((kind, rest[LOCAL_FRAME_PREFIX_BYTES..LOCAL_FRAME_PREFIX_BYTES + body_len].to_vec()));
            rest = &rest[LOCAL_FRAME_PREFIX_BYTES + body_len..];
        }
        assert_eq!(frames[0], (LocalFrameKind::ViewVideo, vec![2, 7, 8]));
        assert_eq!(decode_local_json_body::<AgentToNetMessage>(&frames[1].1).unwrap(), AgentToNetMessage::ViewCaptureExited { view: 2, code: Some(0) });
        assert_eq!(decode_local_json_body::<AgentToNetMessage>(&frames[2].1).unwrap(), AgentToNetMessage::CaptureExited { code: None });
        assert_eq!(frames[3], (LocalFrameKind::Video, vec![9]));
    }

    fn serve_net_bytes(our_version: &str, net_bytes: Vec<u8>, backend: DesktopBackend) -> (i32, Vec<WrittenNetFrame>) {
        let (net, written) = memory_net_writer();
        let (events, incoming) = mpsc::channel();
        let exit_code = serve_net_link(our_version, io::Cursor::new(net_bytes), net, backend, None, events, incoming, Arc::new(NetInputBacklog::default()), None);
        (exit_code, written_net_frames(&written))
    }

    /// 메시지를 주 루프에 직접 넣고 링크를 닫는다. 읽기 스레드를 거치지 않으므로 전부 온 순서대로 처리된다 — 거치면
    /// 읽기 스레드가 끝을 먼저 본 순간 그 앞의 일이 건너뛰어진다(`work_queued_ahead_of_a_session_end_gives_way_to_it`).
    fn run_net_messages_in_order(messages: Vec<NetToAgentMessage>, backend: DesktopBackend) -> (i32, Vec<WrittenNetFrame>) {
        let (net, written) = memory_net_writer();
        let capture = CaptureSupervisor::spawn_thread(net.clone(), || false, |_| {}).unwrap();
        let mut guard = SessionGuard::new(backend, capture, None, net);
        let (events, incoming) = mpsc::channel();
        for message in messages {
            events.send(AgentLoopEvent::FromNet(message)).unwrap();
        }
        events.send(AgentLoopEvent::NetLinkClosed(NetLinkClose::Eof)).unwrap();
        let exit_code = run_agent_event_loop(&mut guard, &incoming, &NetInputBacklog::default());
        (exit_code, written_net_frames(&written))
    }

    fn key(code: &str, down: bool) -> RemoteInputEvent {
        RemoteInputEvent::Key { code: code.to_string(), down, repeat: false }
    }

    fn notice(kind: RemoteHostNoticeKind) -> WrittenNetFrame {
        WrittenNetFrame::Message(AgentToNetMessage::Notice(RemoteHostNotice { kind, detail: None }))
    }

    #[test]
    fn arguments_are_parsed_strictly() {
        let parse = |args: &[&str]| parse_agent_args(&args.iter().map(|arg| arg.to_string()).collect::<Vec<_>>());
        assert!(parse(&["--child"]).is_ok());
        assert_eq!(parse(&[]).unwrap_err(), "expected --child");
        assert_eq!(parse(&["--child", "--launcher"]).unwrap_err(), "unknown argument: --launcher");
        // 옛 GUI 가 넘기던 ffmpeg 경로(N4 에서 없어졌다)도 모르는 인자다 — 앱과 도우미는 같은 버전으로만 짝을 이룬다
        assert_eq!(parse(&["--child", "--capture-tool", "C:/ffmpeg/bin/ffmpeg.exe"]).unwrap_err(), "unknown argument: --capture-tool");
        // 토큰 검사는 그 인자 하나일 때만의 모드다 — 자식 모드의 인자와 섞이면 모르는 인자다
        assert_eq!(parse(&["--child", AGENT_ELEVATED_TOKEN_CHECK_ARG]).unwrap_err(), "unknown argument: --elevated-token-check");
        assert_eq!(run_remote_agent("0.0.0", vec![AGENT_ELEVATED_TOKEN_CHECK_ARG.to_string(), "--child".to_string()]), AGENT_EXIT_BAD_ARGS);
        assert_eq!(
            run_remote_agent("0.0.0", vec![AGENT_ELEVATED_TOKEN_CHECK_ARG.to_string()]),
            AGENT_EXIT_OK,
            "the agent refuses an elevated token — run these tests without administrator rights"
        );
        #[cfg(not(feature = "fake-agent"))]
        {
            // 피처가 꺼진 빌드는 dev 플래그를 모른다 — 조용히 무시하지 않고 끝난다
            assert_eq!(parse(&["--child", "--fake", "--fake-input-log", "log.jsonl"]).unwrap_err(), "unknown argument: --fake");
            assert_eq!(parse(&["--child", "--fake-input-log", "log.jsonl"]).unwrap_err(), "unknown argument: --fake-input-log");
            assert_eq!(run_remote_agent("0.0.0", vec!["--child".to_string(), "--fake".to_string()]), AGENT_EXIT_BAD_ARGS);
        }
        #[cfg(feature = "fake-agent")]
        {
            assert_eq!(parse(&["--child", "--fake", "--fake-input-log", "log.jsonl"]).unwrap().fake_input_log, Some(PathBuf::from("log.jsonl")));
            assert_eq!(parse(&["--child", "--fake"]).unwrap_err(), "--fake and --fake-input-log go together");
            assert_eq!(parse(&["--child", "--fake-input-log", "log.jsonl"]).unwrap_err(), "--fake and --fake-input-log go together");
        }
    }

    #[test]
    fn the_input_relay_modes_take_only_their_exact_shape_and_refuse_a_token_that_is_not_system() {
        use gpv_remote_core::local_frame::{AGENT_INPUT_RELAY_ARG, AGENT_INPUT_RELAY_LAUNCHER_ARG, AGENT_INPUT_RELAY_SAS_ARG};
        let run = |args: &[&str]| run_remote_agent("0.0.0", args.iter().map(|arg| arg.to_string()).collect());
        // 모양이 어긋나면 모드가 아니다 — 일반 인자 파싱이 모르는 인자로 끝낸다(다른 OS 에서는 언제나 그렇다)
        assert_eq!(run(&[AGENT_INPUT_RELAY_LAUNCHER_ARG, "--child"]), AGENT_EXIT_BAD_ARGS);
        assert_eq!(run(&[AGENT_INPUT_RELAY_SAS_ARG, "--child"]), AGENT_EXIT_BAD_ARGS);
        assert_eq!(run(&[AGENT_INPUT_RELAY_ARG]), AGENT_EXIT_BAD_ARGS);
        assert_eq!(run(&[AGENT_INPUT_RELAY_ARG, "not-a-handle"]), AGENT_EXIT_BAD_ARGS);
        assert_eq!(run(&["--child", AGENT_INPUT_RELAY_ARG, "12"]), AGENT_EXIT_BAD_ARGS);
        // 이 테스트 프로세스는 SYSTEM 이 아니다 — 파이프 · 작업 · 세션에 손대기 전에 끝난다
        #[cfg(windows)]
        {
            assert_eq!(run(&[AGENT_INPUT_RELAY_LAUNCHER_ARG]), input_relay_windows::INPUT_RELAY_EXIT_NOT_SYSTEM);
            assert_eq!(run(&[AGENT_INPUT_RELAY_ARG, "12"]), input_relay_windows::INPUT_RELAY_EXIT_NOT_SYSTEM);
            assert_eq!(run(&[AGENT_INPUT_RELAY_SAS_ARG]), input_relay_windows::INPUT_RELAY_EXIT_NOT_SYSTEM);
        }
        #[cfg(not(windows))]
        {
            assert_eq!(run(&[AGENT_INPUT_RELAY_LAUNCHER_ARG]), AGENT_EXIT_BAD_ARGS);
            assert_eq!(run(&[AGENT_INPUT_RELAY_ARG, "12"]), AGENT_EXIT_BAD_ARGS);
            assert_eq!(run(&[AGENT_INPUT_RELAY_SAS_ARG]), AGENT_EXIT_BAD_ARGS);
        }
    }

    /// 개발기(SYSTEM 아님)에서는 서비스 본체가 SCM 에 붙기 전에 끝난다 — 이 테스트가 서비스를 띄우지 않는다.
    #[test]
    fn logon_service_mode_takes_only_its_own_argument_and_needs_system() {
        use gpv_remote_core::local_frame::AGENT_LOGON_SERVICE_ARG;
        let run = |args: &[&str]| run_remote_agent("0.0.0", args.iter().map(|arg| arg.to_string()).collect());
        assert_eq!(run(&[AGENT_LOGON_SERVICE_ARG, "--child"]), AGENT_EXIT_BAD_ARGS);
        #[cfg(windows)]
        assert_eq!(run(&[AGENT_LOGON_SERVICE_ARG]), logon_service_windows::LOGON_SERVICE_EXIT_NOT_SYSTEM);
        #[cfg(not(windows))]
        assert_eq!(run(&[AGENT_LOGON_SERVICE_ARG]), AGENT_EXIT_BAD_ARGS);
    }

    #[test]
    fn a_root_agent_refuses_child_mode_on_linux() {
        assert_eq!(linux_child_mode_refusal(0).as_deref(), Some("this process runs as root (effective uid 0)"));
        assert_eq!(linux_child_mode_refusal(1000), None);
    }

    #[test]
    fn a_net_with_another_version_is_rejected_before_any_message() {
        let session_start = NetToAgentMessage::SessionStart { label: "desk".into(), permission: RemotePermission::Control, unattended: false };
        let (exit_code, written) = serve_net_bytes("0.18.0", net_input_frames("0.17.0", std::slice::from_ref(&session_start)), DesktopBackend::Unavailable);
        assert_eq!(exit_code, AGENT_EXIT_VERSION_MISMATCH);
        // 세션이 시작되지 않았다 — Displays 도 SessionEnded 도 없다
        assert_eq!(written, [WrittenNetFrame::Version("0.18.0".into())]);

        // 첫 프레임이 Version 이 아니어도 같다
        let (exit_code, written) = serve_net_bytes("0.18.0", encode_local_json_frame(&session_start).unwrap(), DesktopBackend::Unavailable);
        assert_eq!(exit_code, AGENT_EXIT_VERSION_MISMATCH);
        assert_eq!(written, [WrittenNetFrame::Version("0.18.0".into())]);
    }

    #[test]
    fn a_build_without_a_desktop_backend_says_so_instead_of_pretending() {
        let messages = vec![
            NetToAgentMessage::SessionStart { label: "desk".into(), permission: RemotePermission::Control, unattended: true },
            NetToAgentMessage::CaptureStart { display_id: 0, rung: 0, max_width: 3840, max_height: 2160, boost: false, cursor: true, screen_codec: false, screen_codec_last: false, screen_profile: RemoteScreenProfile::TextFirst, screen_codec_video: false, screen_codec_large_block: false },
            NetToAgentMessage::Inject { events: Redacted::new(vec![key("KeyA", true)]) },
            NetToAgentMessage::SessionEnd { reason: RemoteSessionEndReason::ViewerLeft },
        ];
        let (exit_code, written) = run_net_messages_in_order(messages, DesktopBackend::Unavailable);
        assert_eq!(exit_code, AGENT_EXIT_OK);
        assert_eq!(
            written,
            [
                // 잠글 길이 없는 백엔드 — 뷰어는 [잠그기]를 그리지 않는다
                WrittenNetFrame::Message(AgentToNetMessage::LockSupport { can_lock: false }),
                WrittenNetFrame::Message(AgentToNetMessage::Displays { displays: Vec::new(), capture_display_id: None }),
                notice(RemoteHostNoticeKind::NoDisplay),
                notice(RemoteHostNoticeKind::NoDisplay),
                WrittenNetFrame::Message(AgentToNetMessage::CaptureExited { code: None }),
                // 무인 세션인데 잠글 수단이 없다 — 잠겼다고 하지 않는다
                WrittenNetFrame::Message(AgentToNetMessage::SessionEnded { locked: false, reason: RemoteSessionEndReason::ViewerLeft }),
            ]
        );
    }

    #[test]
    fn frames_the_agent_cannot_read_end_the_link() {
        let mut video_from_net = encode_local_version_frame("0.18.0").unwrap();
        video_from_net.extend(encode_local_video_frame(&[1, 2, 3]).unwrap());
        assert_eq!(serve_net_bytes("0.18.0", video_from_net, DesktopBackend::Unavailable).0, AGENT_EXIT_LINK_BROKEN);

        let mut unknown_message = encode_local_version_frame("0.18.0").unwrap();
        unknown_message.extend(encode_local_json_frame(&serde_json::json!({ "type": "Banner", "text": null })).unwrap());
        assert_eq!(serve_net_bytes("0.18.0", unknown_message, DesktopBackend::Unavailable).0, AGENT_EXIT_LINK_BROKEN);

        // 프레임 중간에서 끊겨도 링크가 닫힌 것이다
        let mut cut_mid_frame = net_input_frames("0.18.0", &[NetToAgentMessage::CaptureStop]);
        cut_mid_frame.truncate(cut_mid_frame.len() - 3);
        assert_eq!(serve_net_bytes("0.18.0", cut_mid_frame, DesktopBackend::Unavailable).0, AGENT_EXIT_OK);
    }

    #[cfg(feature = "fake-agent")]
    fn fake_backend(input_log: &TempFakeInputLog) -> DesktopBackend {
        DesktopBackend::Fake(desktop_backend::FakeDesktop::open(&input_log.0).unwrap())
    }

    #[cfg(feature = "fake-agent")]
    #[test]
    fn a_session_is_recorded_line_by_line_by_the_fake_backend() {
        use serde_json::json;
        let input_log = TempFakeInputLog::new("session-flow");
        let events = vec![
            key("ShiftLeft", true),
            RemoteInputEvent::Move { x: 32768, y: 100 },
            RemoteInputEvent::Button { n: 0, down: true },
            RemoteInputEvent::Button { n: 0, down: false },
            RemoteInputEvent::Wheel { dx: 0, dy: -120 },
            // 표에 없는 키는 도우미가 한 번 더 걸러 낸다
            key("NotAKey", true),
        ];
        let messages = vec![
            NetToAgentMessage::SessionStart { label: "desk\u{202e}\r\n".into(), permission: RemotePermission::Control, unattended: false },
            // 가짜 호스트의 H.264 후보는 Windows 에만 있다 — 그 밖에서 stc 를 청하지 않으면 띄울 후보가 없어 NoDisplay 가 끼어든다
            NetToAgentMessage::CaptureStart { display_id: 0, rung: 0, max_width: 3840, max_height: 2160, boost: false, cursor: true, screen_codec: !cfg!(windows), screen_codec_last: false, screen_profile: RemoteScreenProfile::TextFirst, screen_codec_video: false, screen_codec_large_block: false },
            NetToAgentMessage::Inject { events: Redacted::new(events) },
            NetToAgentMessage::SessionEnd { reason: RemoteSessionEndReason::ViewerLeft },
        ];
        let (exit_code, written) = run_net_messages_in_order(messages, fake_backend(&input_log));
        assert_eq!(exit_code, AGENT_EXIT_OK);
        assert_eq!(
            written,
            [
                WrittenNetFrame::Message(AgentToNetMessage::LockSupport { can_lock: true }),
                WrittenNetFrame::Message(AgentToNetMessage::Displays {
                    displays: vec![gpv_remote_core::wire::RemoteDisplay { id: 0, width: 1280, height: 720, primary: true, modes: desktop_backend::FAKE_DISPLAY_MODES.to_vec() }],
                    capture_display_id: None,
                }),
                // 띄울 실행 파일(도우미 자신)을 주지 않았다 — 캡쳐 감독이 원인을 알리고 포기한다(이 시험의 포기 통보는 버린다)
                WrittenNetFrame::Message(AgentToNetMessage::CaptureExited { code: None }),
                WrittenNetFrame::Message(AgentToNetMessage::Notice(RemoteHostNotice {
                    kind: RemoteHostNoticeKind::CaptureGaveUp,
                    detail: Some(format!("{} did not start", if cfg!(windows) { "h264_mf_sw" } else { "stc" })),
                })),
                WrittenNetFrame::Message(AgentToNetMessage::SessionEnded { locked: false, reason: RemoteSessionEndReason::ViewerLeft }),
            ]
        );
        assert_eq!(
            input_log.lines(),
            [
                json!({ "marker": "sessionStart", "label": "desk", "permission": "control", "unattended": false }),
                json!({ "t": "key", "code": "ShiftLeft", "down": true, "repeat": false }),
                json!({ "t": "move", "x": 32768, "y": 100 }),
                json!({ "t": "button", "n": 0, "down": true }),
                json!({ "t": "button", "n": 0, "down": false }),
                json!({ "t": "wheel", "dx": 0, "dy": -120 }),
                // 뗀 적 없는 Shift 를 세션이 끝나며 뗀다. 유인 세션이라 lockRequested 는 없다
                json!({ "marker": "releaseAll", "released": [{ "t": "key", "code": "ShiftLeft", "down": false, "repeat": false }] }),
                json!({ "marker": "sessionEnd", "reason": "viewerLeft" }),
            ]
        );
    }

    #[cfg(feature = "fake-agent")]
    #[test]
    fn link_loss_termination_signal_and_panic_all_end_the_session() {
        use serde_json::json;
        let endings = [
            (AgentLoopEvent::NetLinkClosed(NetLinkClose::Eof), AGENT_EXIT_OK, "connectionLost"),
            (AgentLoopEvent::TerminationSignal, AGENT_EXIT_TERMINATED, "hostShutdown"),
            (AgentLoopEvent::Panicked, AGENT_EXIT_PANICKED, "unknown"),
        ];
        for (index, (ending, expected_exit, expected_reason)) in endings.into_iter().enumerate() {
            let input_log = TempFakeInputLog::new(&format!("loop-ending-{index}"));
            let (net, written) = memory_net_writer();
            let capture = CaptureSupervisor::spawn_thread(net.clone(), || false, |_| {}).unwrap();
            let mut guard = SessionGuard::new(fake_backend(&input_log), capture, None, net);
            let (events, incoming) = mpsc::channel();
            let session_start = NetToAgentMessage::SessionStart { label: "desk".into(), permission: RemotePermission::Control, unattended: true };
            for event in [
                AgentLoopEvent::FromNet(session_start),
                AgentLoopEvent::FromNet(NetToAgentMessage::Inject { events: Redacted::new(vec![key("ControlLeft", true)]) }),
                // 이 세션이 건 적 없는 캡쳐 요청의 포기 통보 — 세션을 끝내지 않는다
                AgentLoopEvent::CaptureGaveUp { request_id: 7 },
                ending,
            ] {
                events.send(event).unwrap();
            }
            assert_eq!(run_agent_event_loop(&mut guard, &incoming, &NetInputBacklog::default()), expected_exit);
            assert_eq!(
                input_log.lines()[2..],
                [
                    json!({ "marker": "releaseAll", "released": [{ "t": "key", "code": "ControlLeft", "down": false, "repeat": false }] }),
                    json!({ "marker": "sessionEnd", "reason": expected_reason }),
                    json!({ "marker": "lockRequested" }),
                ]
            );
            assert_eq!(written_net_frames(&written).last(), Some(&WrittenNetFrame::Message(AgentToNetMessage::SessionEnded { locked: true, reason: serde_json::from_value(json!(expected_reason)).unwrap() })));
        }
    }

    #[cfg(feature = "fake-agent")]
    #[test]
    fn work_queued_ahead_of_a_session_end_gives_way_to_it() {
        use serde_json::json;
        let input_log = TempFakeInputLog::new("end-overtakes-backlog");
        let (net, written) = memory_net_writer();
        let capture = CaptureSupervisor::spawn_thread(net.clone(), || false, |_| {}).unwrap();
        let mut guard = SessionGuard::new(fake_backend(&input_log), capture, None, net);
        let inject = |code: &str| NetToAgentMessage::Inject { events: Redacted::new(vec![key(code, true)]) };
        // 끝이 오기 전에 처리된 것: 세션이 열렸고 Ctrl 이 눌려 있다
        guard.on_net_message(NetToAgentMessage::SessionStart { label: "desk".into(), permission: RemotePermission::Control, unattended: false });
        guard.on_net_message(inject("ControlLeft"));

        let (events, incoming) = mpsc::channel();
        let queued = [
            // 읽기 스레드가 `SessionEnd` 를 봤을 때 아직 줄 서 있던 일 — 하나씩 하면 그만큼 눌린 키 해제가 늦는다
            NetToAgentMessage::CaptureStart { display_id: 0, rung: 0, max_width: 3840, max_height: 2160, boost: false, cursor: true, screen_codec: false, screen_codec_last: false, screen_profile: RemoteScreenProfile::TextFirst, screen_codec_video: false, screen_codec_large_block: false },
            inject("KeyA"),
            NetToAgentMessage::ReleaseAll,
            NetToAgentMessage::CaptureStop,
            NetToAgentMessage::Unlock,
            NetToAgentMessage::SessionEnd { reason: RemoteSessionEndReason::ViewerLeft },
            // 끝 뒤에 온 다음 세션의 것은 그대로 한다
            NetToAgentMessage::SessionStart { label: "next".into(), permission: RemotePermission::Control, unattended: false },
            inject("KeyB"),
        ];
        for message in queued {
            events.send(AgentLoopEvent::FromNet(message)).unwrap();
        }
        events.send(AgentLoopEvent::NetLinkClosed(NetLinkClose::Eof)).unwrap();
        let backlog = NetInputBacklog::default();
        backlog.last_session_end_at.store(6, Ordering::SeqCst);
        assert_eq!(run_agent_event_loop(&mut guard, &incoming, &backlog), AGENT_EXIT_OK);

        let released = |code: &str| json!({ "marker": "releaseAll", "released": [{ "t": "key", "code": code, "down": false, "repeat": false }] });
        assert_eq!(
            input_log.lines(),
            [
                json!({ "marker": "sessionStart", "label": "desk", "permission": "control", "unattended": false }),
                json!({ "t": "key", "code": "ControlLeft", "down": true, "repeat": false }),
                // KeyA 는 눌리지 않았고 ReleaseAll 도 따로 돌지 않았다 — 정리가 Ctrl 을 뗀다
                released("ControlLeft"),
                json!({ "marker": "sessionEnd", "reason": "viewerLeft" }),
                json!({ "marker": "sessionStart", "label": "next", "permission": "control", "unattended": false }),
                json!({ "t": "key", "code": "KeyB", "down": true, "repeat": false }),
                released("KeyB"),
                json!({ "marker": "sessionEnd", "reason": "connectionLost" }),
            ]
        );
        let displays = || WrittenNetFrame::Message(AgentToNetMessage::Displays { displays: vec![gpv_remote_core::wire::RemoteDisplay { id: 0, width: 1280, height: 720, primary: true, modes: desktop_backend::FAKE_DISPLAY_MODES.to_vec() }], capture_display_id: None });
        let ended = |reason| WrittenNetFrame::Message(AgentToNetMessage::SessionEnded { locked: false, reason });
        let lock_support = || WrittenNetFrame::Message(AgentToNetMessage::LockSupport { can_lock: true });
        // CaptureStart 가 돌았으면 CaptureExited 가 끼어 있다
        assert_eq!(
            written_net_frames(&written),
            [lock_support(), displays(), ended(RemoteSessionEndReason::ViewerLeft), lock_support(), displays(), ended(RemoteSessionEndReason::ConnectionLost)]
        );
    }

    /// "끝나면 잠그기"와 [잠그기]는 대기열 뒤의 끝에 밀려 사라지지 않는다 — 망이 끊겨 net 이 닫은 링크(대기열 전체가 비키는 경우)여도 잠근다.
    #[cfg(feature = "fake-agent")]
    #[test]
    fn lock_requests_queued_ahead_of_a_session_end_are_not_skipped() {
        use serde_json::json;
        let input_log = TempFakeInputLog::new("lock-overtakes-nothing");
        let (net, written) = memory_net_writer();
        let capture = CaptureSupervisor::spawn_thread(net.clone(), || false, |_| {}).unwrap();
        let mut guard = SessionGuard::new(fake_backend(&input_log), capture, None, net);
        guard.on_net_message(NetToAgentMessage::SessionStart { label: "desk".into(), permission: RemotePermission::Control, unattended: false });
        let (events, incoming) = mpsc::channel();
        for message in [NetToAgentMessage::LockDesktop, NetToAgentMessage::LockOnEnd { on: true }, NetToAgentMessage::Inject { events: Redacted::new(vec![key("KeyA", true)]) }] {
            events.send(AgentLoopEvent::FromNet(message)).unwrap();
        }
        events.send(AgentLoopEvent::NetLinkClosed(NetLinkClose::Eof)).unwrap();
        // 읽기 스레드가 링크 닫힘을 봤다 — 대기열의 일은 전부 세션 정리 앞에서 비킨다(잠그기 둘만 빼고)
        let backlog = NetInputBacklog::default();
        backlog.last_session_end_at.store(usize::MAX, Ordering::SeqCst);
        assert_eq!(run_agent_event_loop(&mut guard, &incoming, &backlog), AGENT_EXIT_OK);
        assert_eq!(
            input_log.lines()[1..],
            [
                json!({ "marker": "lockRequested" }),
                json!({ "marker": "releaseAll", "released": [] }),
                json!({ "marker": "sessionEnd", "reason": "connectionLost" }),
                json!({ "marker": "lockRequested" }),
            ]
        );
        assert_eq!(written_net_frames(&written).last(), Some(&WrittenNetFrame::Message(AgentToNetMessage::SessionEnded { locked: true, reason: RemoteSessionEndReason::ConnectionLost })));
    }

    /// 주 루프가 세션 동안 스스로 깨어나 입력이 닿는지 잰다 — 이벤트가 없을 때도, 입력이 끊이지 않고 올 때도.
    #[cfg(feature = "fake-agent")]
    #[test]
    fn control_reach_is_probed_while_a_session_idles_and_while_input_keeps_coming() {
        use std::time::Duration;
        let elevated_window_notices = |written: &Mutex<Vec<u8>>| written_net_frames(written).iter().filter(|frame| **frame == notice(RemoteHostNoticeKind::ElevatedWindow)).count();
        for input_keeps_coming in [false, true] {
            let input_log = TempFakeInputLog::new(&format!("control-reach-probe-{input_keeps_coming}"));
            let mut fake = desktop_backend::FakeDesktop::open(&input_log.0).unwrap();
            fake.control_reach = control_reach::DesktopControlReach::ElevatedWindowInFront;
            let (net, written) = memory_net_writer();
            let capture = CaptureSupervisor::spawn_thread(net.clone(), || false, |_| {}).unwrap();
            let mut guard = SessionGuard::new(DesktopBackend::Fake(fake), capture, None, net);
            let (events, incoming) = mpsc::channel();
            events.send(AgentLoopEvent::FromNet(NetToAgentMessage::SessionStart { label: "desk".into(), permission: RemotePermission::Control, unattended: false })).unwrap();
            let feeder_written = Arc::clone(&written);
            let feeder = std::thread::spawn(move || {
                // 알림이 나갈 때까지만 링크를 열어 둔다. 안 나가면 기한에 닫는다 — 아래 단언이 0 을 본다
                let give_up_at = Instant::now() + Duration::from_secs(10);
                while elevated_window_notices(&feeder_written) == 0 && Instant::now() < give_up_at {
                    if input_keeps_coming {
                        events.send(AgentLoopEvent::FromNet(NetToAgentMessage::Inject { events: Redacted::new(vec![RemoteInputEvent::Move { x: 1, y: 1 }]) })).unwrap();
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
                events.send(AgentLoopEvent::NetLinkClosed(NetLinkClose::Eof)).unwrap();
            });
            let started = Instant::now();
            assert_eq!(run_agent_event_loop(&mut guard, &incoming, &NetInputBacklog::default()), AGENT_EXIT_OK);
            feeder.join().unwrap();
            // 같은 상태를 잴 때마다 다시 보내지 않는다
            assert_eq!(elevated_window_notices(&written), 1, "input_keeps_coming={input_keeps_coming}");
            // 첫 측정은 세션 시작에서 한 간격 뒤다
            assert!(started.elapsed() >= Duration::from_millis(control_reach::CONTROL_REACH_PROBE_INTERVAL_MS - 100), "{:?}", started.elapsed());
        }
    }

    #[test]
    fn the_net_input_thread_marks_session_ends_and_refuses_a_flood() {
        let read = |messages: &[NetToAgentMessage], backlog: &NetInputBacklog| {
            let (events, incoming) = mpsc::channel();
            let close = read_net_frames("0.18.0", io::Cursor::new(net_input_frames("0.18.0", messages)), &events, backlog);
            drop(events);
            (close, incoming.iter().count())
        };
        // 닫힌 링크는 남은 일 전부를 정리 앞에서 비키게 한다(열린 링크의 `SessionEnd` 는 fake_agent_process 의 밀린 재시작 시나리오가 잰다)
        let closed = NetInputBacklog::default();
        assert_eq!(read(&[NetToAgentMessage::CaptureStop, NetToAgentMessage::CaptureStop], &closed), (NetLinkClose::Eof, 2));
        assert_eq!(closed.last_session_end_at.load(Ordering::SeqCst), usize::MAX);
        assert!(closed.session_end_is_queued(), "a closed link ends whatever the main loop is waiting in");

        // 주 루프가 1번(SessionStart)을 처리하는 중(동의 창 대기) — 그 뒤에 온 SessionEnd 를 알아챈다
        let waiting = NetInputBacklog::default();
        waiting.messages_taken.store(1, Ordering::SeqCst);
        assert!(!waiting.session_end_is_queued());
        // 읽기 스레드가 그 뒤의 SessionEnd(2번)를 적었다
        waiting.last_session_end_at.store(2, Ordering::SeqCst);
        assert!(waiting.session_end_is_queued());
        // 이미 처리한 메시지보다 앞의 SessionEnd 는 지난 세션의 것이다
        let later = NetInputBacklog::default();
        later.messages_taken.store(3, Ordering::SeqCst);
        later.last_session_end_at.store(2, Ordering::SeqCst);
        assert!(!later.session_end_is_queued());

        // 주 루프가 꺼내지 않은 메시지가 상한에 닿으면 더 쌓지 않고 링크를 끝낸다
        let flood = vec![NetToAgentMessage::CaptureStop; AGENT_NET_BACKLOG_MAX_MESSAGES + 5];
        let stuck = NetInputBacklog::default();
        assert_eq!(read(&flood, &stuck), (NetLinkClose::Unreadable, AGENT_NET_BACKLOG_MAX_MESSAGES));
        assert_eq!(stuck.last_session_end_at.load(Ordering::SeqCst), usize::MAX);
        // 세는 것은 온 수가 아니라 밀린 수다 — 주 루프가 따라오고 있으면 같은 양을 다 받는다
        let draining = NetInputBacklog::default();
        draining.messages_taken.store(5, Ordering::SeqCst);
        assert_eq!(read(&flood, &draining), (NetLinkClose::Eof, AGENT_NET_BACKLOG_MAX_MESSAGES + 5));
    }
}
