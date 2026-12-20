//! 원격 데스크톱의 실제 프로세스 시험(DOCS/remote-desktop-design.md §12.3). 진짜 `gitpervisor-remote-net --host` ·
//! 그것이 띄우는 진짜 도우미(가짜 모드) · 진짜 `--viewer` 를 stdio 로 띄우고, 이 테스트가 양쪽 GUI 자리에서 제품과 같은
//! 프레임으로 말한다. 크레이트 쪽 통합 테스트(remote/net/tests)는 같은 함수를 메모리 파이프로 불렀을 뿐이라 인자 파서 ·
//! 도우미 스폰 · host.pid · stdin EOF 종료 · 강제 종료 뒤의 정리는 여기서만 잰다.
//!
//! 화면을 잡지 않고 입력을 주입하지 않는다: 도우미는 `--fake`(자기 자신의 `--capture --source test-pattern` 캡쳐 · 입력은 기록
//! 파일에만)이고 릴레이는 호스트 net 이 자기 안에 띄운 127.0.0.1 테스트 릴레이다. ffmpeg 는 필요 없다.
//!
//! 프로세스가 사라졌는지는 **살아 있을 때 받아 둔 PID** 로 잰다 — 부모가 죽은 뒤에 "이 부모의 자식"을 세면 정의상 0 이다.

use std::collections::VecDeque;
use std::ffi::OsString;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{mpsc, Mutex};
use std::time::{Duration, Instant};

use gpv_remote_core::avc::avc_stream_shape;
use gpv_remote_core::display_restore_file::DISPLAY_RESTORE_FILE_NAME;
use gpv_remote_core::host_address::{decode_host_address, decode_viewer_id};
use gpv_remote_core::host_control_messages::{
    GuiToHostNetMessage, HostControlFailure, HostControlReply, HostControlRequest, HostNetToGuiMessage, RemoteApprovalDecision, RemoteAuditEvent, RemoteHostConfigPatch,
    RemoteHostListenFailure, RemoteHostSession, RemoteHostStatus, RemoteRelayState,
};
use gpv_remote_core::local_frame::{
    check_local_version, decode_local_json_body, encode_local_json_frame, encode_local_version_frame, parse_local_frame_prefix, GuiToViewerNetMessage, LocalFrameKind,
    RemoteViewerDisconnectReason, RemoteViewerLinkState, ViewerNetToGuiMessage, LOCAL_FRAME_PREFIX_BYTES,
};
use gpv_remote_core::redacted::Redacted;
use gpv_remote_core::wire::{
    decode_video_frame_meta, RemoteDisplay, RemoteDisplayMode, RemoteInputEvent, RemotePermission, RemoteScreenProfile, RemoteSessionEndReason, RemoteVideoStreamHeader, SCREEN_FRAMES_IN_FLIGHT_MAX,
    VIDEO_FRAME_META_BYTES, VIEWER_MAX_HEIGHT_DEFAULT, VIEWER_MAX_WIDTH_DEFAULT,
};
use serde_json::json;

const REMOTE_NET_EXE: &str = env!("CARGO_BIN_EXE_gitpervisor-remote-net");
const REMOTE_AGENT_EXE: &str = env!("CARGO_BIN_EXE_gitpervisor-remote-agent");
/// 두 bin 이 `Version` 프레임에 싣는 값 — 이 패키지의 build.rs 가 메인 패키지(src-tauri/Cargo.toml)에서 읽어 넘긴 앱 버전.
const APP_VERSION: &str = env!("GPV_APP_VERSION");
const STEP_TIMEOUT: Duration = Duration::from_secs(30);
/// 세션이 끝나거나 호스트 net 이 죽은 뒤 도우미·캡쳐 자식이 사라져야 하는 기한(net 의 도우미 정리 기한 3초 + 여유).
const LEFTOVER_PROCESS_TIMEOUT: Duration = Duration::from_secs(5);
const PEER_NAME: &str = "process-test";
/// 도우미가 캡쳐 자식을 띄울 때마다 stderr 에 남기는 줄의 머리 — 그 stderr 는 호스트 net 의 것을 물려받는다.
const CAPTURE_CHILD_PID_LOG: &str = "capture child spawned pid=";
/// GUI 가 싣는 값(`VIEWER_MAX_WIDTH_DEFAULT` × `VIEWER_MAX_HEIGHT_DEFAULT`).
const VIEWER_BOX_DEFAULT: (u32, u32) = (VIEWER_MAX_WIDTH_DEFAULT, VIEWER_MAX_HEIGHT_DEFAULT);
/// 가짜 도우미는 그 OS 의 실제 호스트를 본뜬다 — H.264 후보(소프트웨어 MFT)는 Windows 에만 있고, 그 밖에서는 뷰어가 화면 코덱(gsc)으로 청한다.
const FAKE_HOST_HAS_H264: bool = cfg!(windows);

/// 시나리오마다 릴레이 · net 둘 · 도우미 · 캡쳐 자식이 뜬다. 겹쳐 돌리면 느린 회차에서 기한 단언이 서로를 깨뜨린다.
static ONE_SCENARIO_AT_A_TIME: Mutex<()> = Mutex::new(());

/// 시나리오마다 따로 쓰는 폴더. 끝나면(실패해도) 지운다 — 이 테스트가 만든 경로만.
struct ScratchDir(PathBuf);

impl ScratchDir {
    fn new(scenario: &str) -> Self {
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("remote-processes-{}-{scenario}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn file(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        if let Err(e) = std::fs::remove_dir_all(&self.0) {
            eprintln!("scratch dir {} was not removed: {e}", self.0.display());
        }
    }
}

/// 살아 있을 때 잡아 둔 프로세스. Windows 는 핸들을 쥐고 있어 그 PID 가 다른 프로세스로 재사용되지 않는다.
/// 놓을 때까지 살아 있으면 끝낸다 — 단언이 실패한 회차가 도우미·캡쳐 자식을 남기지 않게.
struct WatchedProcess {
    pid: u32,
    #[cfg(windows)]
    handle: windows_sys::Win32::Foundation::HANDLE,
}

impl WatchedProcess {
    /// 이미 끝난 PID 면 None.
    #[cfg(windows)]
    fn open_if_running(pid: u32) -> Option<Self> {
        use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE};
        let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_TERMINATE, 0, pid) };
        (!handle.is_null()).then_some(Self { pid, handle })
    }

    #[cfg(unix)]
    fn open_if_running(pid: u32) -> Option<Self> {
        (unsafe { libc::kill(pid as libc::pid_t, 0) } == 0).then_some(Self { pid })
    }

    fn open(pid: u32) -> Self {
        Self::open_if_running(pid).unwrap_or_else(|| panic!("process {pid} is not running: {}", std::io::Error::last_os_error()))
    }

    #[cfg(windows)]
    fn exits_within(&self, timeout: Duration) -> bool {
        use windows_sys::Win32::Foundation::WAIT_OBJECT_0;
        use windows_sys::Win32::System::Threading::WaitForSingleObject;
        unsafe { WaitForSingleObject(self.handle, timeout.as_millis() as u32) == WAIT_OBJECT_0 }
    }

    #[cfg(unix)]
    fn exits_within(&self, timeout: Duration) -> bool {
        let give_up_at = Instant::now() + timeout;
        loop {
            if unsafe { libc::kill(self.pid as libc::pid_t, 0) } != 0 {
                return true;
            }
            if Instant::now() >= give_up_at {
                return false;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// 정리할 틈 없이 끝낸다(강제 종료).
    fn kill(&self) {
        #[cfg(windows)]
        unsafe {
            windows_sys::Win32::System::Threading::TerminateProcess(self.handle, 1);
        }
        #[cfg(unix)]
        unsafe {
            libc::kill(self.pid as libc::pid_t, libc::SIGKILL);
        }
    }
}

impl Drop for WatchedProcess {
    fn drop(&mut self) {
        if !self.exits_within(Duration::ZERO) {
            eprintln!("process {} outlived its scenario — terminating it", self.pid);
            self.kill();
        }
        #[cfg(windows)]
        unsafe {
            windows_sys::Win32::Foundation::CloseHandle(self.handle);
        }
    }
}

/// 테스트가 GUI 자리에서 띄운 `gitpervisor-remote-net`. 실패로 풀려도 남기지 않는다.
struct RemoteNetUnderTest {
    role: &'static str,
    process: Child,
    to_net: Option<ChildStdin>,
    /// net stdout 의 프레임 — net 이 stdout 을 닫으면 채널도 닫힌다.
    from_net: mpsc::Receiver<(LocalFrameKind, Vec<u8>)>,
    /// net 의 stderr(도우미의 stderr 도 여기로 물려 온다).
    log_lines: mpsc::Receiver<String>,
}

impl Drop for RemoteNetUnderTest {
    fn drop(&mut self) {
        // 이미 끝난 net 에는 아무 일도 하지 않는다.
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

fn read_net_frame(net_stdout: &mut impl Read) -> Option<(LocalFrameKind, Vec<u8>)> {
    let mut prefix = [0u8; LOCAL_FRAME_PREFIX_BYTES];
    net_stdout.read_exact(&mut prefix).ok()?;
    let (kind, body_len) = parse_local_frame_prefix(prefix).expect("net wrote a broken frame");
    let mut body = vec![0u8; body_len];
    net_stdout.read_exact(&mut body).ok()?;
    Some((kind, body))
}

impl RemoteNetUnderTest {
    /// 띄우고 `Version` 을 맞춰 본다(양쪽 다 먼저 쓴다).
    fn start(role: &'static str, args: Vec<OsString>) -> Self {
        let spawned_at = Instant::now();
        let mut process = Command::new(REMOTE_NET_EXE).args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        let (frames, from_net) = mpsc::channel();
        let mut net_stdout = process.stdout.take().unwrap();
        std::thread::spawn(move || {
            while let Some(frame) = read_net_frame(&mut net_stdout) {
                if frames.send(frame).is_err() {
                    break;
                }
            }
        });
        let (lines, log_lines) = mpsc::channel();
        let net_stderr = BufReader::new(process.stderr.take().unwrap());
        std::thread::spawn(move || {
            for line in net_stderr.lines().map_while(Result::ok) {
                eprintln!("    [{role}] {line}");
                if lines.send(line).is_err() {
                    break;
                }
            }
        });
        let mut net = Self { role, to_net: process.stdin.take(), process, from_net, log_lines };
        net.write_frame(&encode_local_version_frame(APP_VERSION).unwrap());
        let (kind, body) = net.next_frame("its version frame");
        assert_eq!((kind, check_local_version(&body, APP_VERSION)), (LocalFrameKind::Json, Ok(())), "{role} net must open the link with its version");
        // GUI 는 이 교환을 5초 기다린다(remote_host_link.rs) — 로컬 테스트 릴레이는 그 전에 뜬다
        println!("  {role} net sent its version {:?} after it was spawned", spawned_at.elapsed());
        net
    }

    fn write_frame(&mut self, frame: &[u8]) {
        let to_net = self.to_net.as_mut().expect("the link to net was already closed");
        to_net.write_all(frame).and_then(|()| to_net.flush()).unwrap_or_else(|e| panic!("{} net stopped reading its stdin: {e}", self.role));
    }

    fn next_frame(&self, what: &str) -> (LocalFrameKind, Vec<u8>) {
        self.from_net.recv_timeout(STEP_TIMEOUT).unwrap_or_else(|e| panic!("{} net did not send {what}: {e}", self.role))
    }

    /// 끝날 때까지 기다리고, `asked_at`(끝내라고 한 때)부터 걸린 시간을 남긴다 — GUI 가 kill 전에 기다려 줄 유예의 근거다.
    fn exit_code_after(&mut self, asked_at: Instant) -> i32 {
        let give_up_at = Instant::now() + STEP_TIMEOUT;
        loop {
            if let Some(status) = self.process.try_wait().unwrap() {
                println!("  {} net exited {:?} after it was asked to", self.role, asked_at.elapsed());
                return status.code().unwrap_or_else(|| panic!("{} net was ended by a signal", self.role));
            }
            assert!(Instant::now() < give_up_at, "{} net did not exit within {STEP_TIMEOUT:?}", self.role);
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// stderr 에서 `needle` 뒤의 숫자가 나올 때까지 기다린다.
    fn logged_number_after(&self, needle: &str) -> u32 {
        loop {
            let line = self.log_lines.recv_timeout(STEP_TIMEOUT).unwrap_or_else(|e| panic!("{} net never logged {needle:?}: {e}", self.role));
            if let Some(number) = number_after(&line, needle) {
                return number;
            }
        }
    }

    /// 이미 stderr 에 나온 줄에서만 찾는다 — 기다리지 않는다.
    fn numbers_logged_so_far_after(&self, needle: &str) -> Vec<u32> {
        self.log_lines.try_iter().filter_map(|line| number_after(&line, needle)).collect()
    }
}

fn number_after(line: &str, needle: &str) -> Option<u32> {
    line.split(needle).nth(1)?.split(' ').next()?.parse().ok()
}

fn os_args(args: &[&dyn AsRef<std::ffi::OsStr>]) -> Vec<OsString> {
    args.iter().map(|arg| arg.as_ref().to_os_string()).collect()
}

/// GUI 자리(호스트 쪽) — remote_host_link.rs 가 넘기는 것과 같은 인자로 띄운다.
struct HostNetUnderTest {
    net: RemoteNetUnderTest,
    last_request_id: u32,
    events: VecDeque<HostNetToGuiMessage>,
}

/// 캡쳐 도구 경로는 없다 — 도우미는(가짜든 진짜든) 자기 자신을 캡쳐 자식으로 띄운다.
struct HostNetLaunch<'a> {
    state_dir: &'a Path,
    /// Some = `--dev-local-relay --dev-fake-agent-log <파일>`.
    fake_agent_log: Option<&'a Path>,
}

impl HostNetUnderTest {
    fn start(launch: &HostNetLaunch) -> Self {
        let mut args = os_args(&[&"--host", &"--state-dir", &launch.state_dir, &"--agent-exe", &REMOTE_AGENT_EXE]);
        if let Some(log) = launch.fake_agent_log {
            args.extend(os_args(&[&"--dev-local-relay", &"--dev-fake-agent-log", &log]));
        }
        Self { net: RemoteNetUnderTest::start("host", args), last_request_id: 0, events: VecDeque::new() }
    }

    fn read(&mut self) -> HostNetToGuiMessage {
        let (kind, body) = self.net.next_frame("a control message");
        assert_eq!(kind, LocalFrameKind::Json, "host net sent a video frame on the control link");
        decode_local_json_body(&body).unwrap()
    }

    fn request(&mut self, request: HostControlRequest) -> Result<HostControlReply, HostControlFailure> {
        self.last_request_id += 1;
        self.net.write_frame(&encode_local_json_frame(&GuiToHostNetMessage { id: self.last_request_id, request }).unwrap());
        loop {
            match self.read() {
                HostNetToGuiMessage::Response { id, result } if id == self.last_request_id => return result,
                event => self.events.push_back(event),
            }
        }
    }

    /// 이미 받아 둔 것부터 훑어 처음 맞는 이벤트를 꺼낸다. 앞선 것들은 버린다.
    fn event<T>(&mut self, what: &str, mut pick: impl FnMut(&HostNetToGuiMessage) -> Option<T>) -> T {
        loop {
            let message = match self.events.pop_front() {
                Some(message) => message,
                None => self.read(),
            };
            assert!(!matches!(message, HostNetToGuiMessage::Response { .. }), "a response came without a request while waiting for {what}");
            if let Some(picked) = pick(&message) {
                return picked;
            }
        }
    }

    fn status(&mut self) -> RemoteHostStatus {
        match self.request(HostControlRequest::Status) {
            Ok(HostControlReply::Status { status }) => status,
            other => panic!("Status was answered with {other:?}"),
        }
    }

    fn audit(&mut self) -> Vec<RemoteAuditEvent> {
        match self.request(HostControlRequest::AuditTail { limit: 100 }) {
            Ok(HostControlReply::Audit { entries }) => entries.into_iter().map(|entry| entry.event).collect(),
            other => panic!("AuditTail was answered with {other:?}"),
        }
    }

    /// 수신을 켜고 릴레이에 붙을 때까지 기다린 뒤 호스트 주소 문자열을 받는다.
    fn enable_and_get_address(&mut self) -> String {
        let enable = HostControlRequest::ConfigSet { patch: RemoteHostConfigPatch { idle_disconnect_minutes: None, enabled: Some(true), relay_urls: None, port_mapping: None } };
        assert_eq!(self.request(enable), Ok(HostControlReply::Done));
        let give_up_at = Instant::now() + STEP_TIMEOUT;
        while !self.status().listening {
            assert!(Instant::now() < give_up_at, "host net did not reach its local test relay");
            std::thread::sleep(Duration::from_millis(50));
        }
        match self.request(HostControlRequest::Address) {
            Ok(HostControlReply::Address { address }) => address.address.expect("a listening host answers with its address"),
            other => panic!("Address was answered with {other:?}"),
        }
    }

    fn add_peer(&mut self, viewer_id: &str) {
        let added = self.request(HostControlRequest::PeerAdd { viewer_id: viewer_id.to_string(), name: PEER_NAME.into(), allow_control: true });
        assert!(matches!(&added, Ok(HostControlReply::Peer { peer }) if peer.viewer_id == viewer_id && peer.allow_control), "{added:?}");
    }

    /// 승인 요청을 기다렸다가 답하고, 시작된 세션을 돌려준다.
    fn approve(&mut self, viewer_id: &str, decision: RemoteApprovalDecision) -> RemoteHostSession {
        let request = self.event("the approval request", |message| match message {
            HostNetToGuiMessage::ApprovalChanged { request: Some(request) } => Some(request.clone()),
            _ => None,
        });
        assert_eq!((request.viewer_id.as_str(), request.name.as_str(), request.want), (viewer_id, PEER_NAME, RemotePermission::Control));
        assert_eq!(self.request(HostControlRequest::SessionDecide { request_id: request.request_id, decision, remember: false }), Ok(HostControlReply::Done));
        self.event("the session to start", |message| match message {
            HostNetToGuiMessage::SessionChanged { session: Some(session) } => Some(session.clone()),
            _ => None,
        })
    }

    /// GUI 가 끝난다(stdin EOF) → net 이 세션을 정리하고 스스로 끝난다.
    fn close_link_and_exit_code(&mut self) -> i32 {
        let closed_at = Instant::now();
        self.net.to_net = None;
        self.net.exit_code_after(closed_at)
    }
}

enum ViewerOutput {
    Message(ViewerNetToGuiMessage),
    Video { keyframe: bool, avcc_frame_len: usize },
}

/// GUI 자리(뷰어 쪽).
struct ViewerNetUnderTest {
    net: RemoteNetUnderTest,
}

impl ViewerNetUnderTest {
    /// `--dev-insecure-relay`: 호스트의 로컬 테스트 릴레이는 자체 서명 인증서다.
    fn connect(key_file: &Path, host_address: &str, want: RemotePermission) -> Self {
        Self::connect_declaring(key_file, host_address, want, VIEWER_BOX_DEFAULT)
    }

    /// `max_size` = `Start` 의 `maxWidth`/`maxHeight` — 뷰어 net 이 `Hello` 에 싣고, 그것을 넘는 스트림에서 끊는다.
    fn connect_declaring(key_file: &Path, host_address: &str, want: RemotePermission, (max_width, max_height): (u32, u32)) -> Self {
        let mut viewer = Self { net: RemoteNetUnderTest::start("viewer", os_args(&[&"--viewer", &"--key-file", &key_file, &"--dev-insecure-relay"])) };
        viewer.send(&GuiToViewerNetMessage::Start { host: host_address.into(), want, max_width, max_height, viewer_key: None, handover: false, hide_video_cursor: false, screen_codec: !FAKE_HOST_HAS_H264, h264_fallback: false, screen_profile: RemoteScreenProfile::TextFirst });
        viewer
    }

    fn send(&mut self, message: &GuiToViewerNetMessage) {
        self.net.write_frame(&encode_local_json_frame(message).unwrap());
    }

    fn send_input(&mut self, events: Vec<RemoteInputEvent>) {
        self.send(&GuiToViewerNetMessage::Input { events: Redacted::new(events) });
    }

    fn next(&self, what: &str) -> ViewerOutput {
        match self.net.next_frame(what) {
            (LocalFrameKind::Json, body) => ViewerOutput::Message(decode_local_json_body(&body).unwrap()),
            (LocalFrameKind::Video, body) => {
                assert!(body.len() > VIDEO_FRAME_META_BYTES, "viewer net sent a video frame without a picture");
                let (keyframe, _ts_ms) = decode_video_frame_meta([body[0], body[1], body[2], body[3], body[4]]);
                ViewerOutput::Video { keyframe, avcc_frame_len: body.len() - VIDEO_FRAME_META_BYTES }
            }
            (LocalFrameKind::ViewVideo, _) => panic!("the viewer net sent an extra view's video, but no test here opens one"),
        }
    }

    fn next_state(&self, what: &str) -> RemoteViewerLinkState {
        loop {
            if let ViewerOutput::Message(ViewerNetToGuiMessage::State { state }) = self.next(what) {
                return state;
            }
        }
    }

    /// 마지막 상태(끊김 사유)까지 읽는다.
    fn disconnect_reason(&self) -> RemoteViewerDisconnectReason {
        loop {
            if let RemoteViewerLinkState::Disconnected { reason } = self.next_state("its disconnect reason") {
                return reason;
            }
        }
    }

    /// `after_run` 보다 뒤의 실행이 시작될 때까지 읽고, 그 머리와 이어지는 프레임 `frames` 장을 확인한다. 화면 코덱 실행은 청한 만큼만 오므로
    /// 장을 받을 때마다 GUI 처럼 다음 장을 청한다.
    fn video_run_after(&mut self, after_run: u32, frames: usize) -> RemoteVideoStreamHeader {
        let header = loop {
            match self.next("a video stream header") {
                ViewerOutput::Message(ViewerNetToGuiMessage::VideoHeader(header)) if header.run_id > after_run => break header,
                _ => {}
            }
        };
        for index in 0..frames {
            match self.next("a video frame") {
                ViewerOutput::Video { keyframe, avcc_frame_len } => {
                    // 새 실행의 첫 프레임이 키프레임이 아니면 디코더가 풀 수 없다
                    assert!(keyframe || index > 0, "run {} did not start with a keyframe", header.run_id);
                    assert!(avcc_frame_len > 0);
                    if header.screen.is_some() {
                        let drawn = index as u32 + 1;
                        self.send(&GuiToViewerNetMessage::ScreenRequest { view: 0, run_id: header.run_id, drawn, up_to: drawn + SCREEN_FRAMES_IN_FLIGHT_MAX, viewer_ms: 0 });
                    }
                }
                ViewerOutput::Message(ViewerNetToGuiMessage::VideoHeader(next)) => panic!("run {} ended after {index} frames (run {} began)", header.run_id, next.run_id),
                ViewerOutput::Message(_) => {}
            }
        }
        header
    }
}

fn viewer_id_of_key_file(key_file: &Path) -> String {
    let output = Command::new(REMOTE_NET_EXE).args(os_args(&[&"--viewer-id", &"--key-file", &key_file])).stdin(Stdio::null()).output().unwrap();
    assert!(output.status.success(), "--viewer-id failed: {}", String::from_utf8_lossy(&output.stderr));
    let viewer_id = String::from_utf8(output.stdout).unwrap().trim().to_string();
    decode_viewer_id(&viewer_id).unwrap_or_else(|e| panic!("--viewer-id printed {viewer_id:?}: {e}"));
    viewer_id
}

/// 가짜 도우미의 기록 파일(JSON Lines). 아직 없으면 빈 목록, 쓰는 중인 마지막 줄은 뺀다.
fn fake_agent_log_lines(fake_agent_log: &Path) -> Vec<serde_json::Value> {
    let text = std::fs::read_to_string(fake_agent_log).unwrap_or_default();
    text.lines().map_while(|line| serde_json::from_str(line).ok()).collect()
}

fn wait_for_fake_agent_log(fake_agent_log: &Path, what: &str, complete: impl Fn(&[serde_json::Value]) -> bool) -> Vec<serde_json::Value> {
    let give_up_at = Instant::now() + STEP_TIMEOUT;
    loop {
        let lines = fake_agent_log_lines(fake_agent_log);
        if complete(&lines) {
            return lines;
        }
        assert!(Instant::now() < give_up_at, "the fake agent never recorded {what}: {lines:?}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn has_marker(lines: &[serde_json::Value], marker: &str) -> bool {
    lines.iter().any(|line| line["marker"] == marker)
}

/// 세션 동안 host.pid 에는 호스트 net 과 도우미가 적혀 있다 — 그 가운데 도우미의 PID.
fn agent_pid_in_host_pid_file(state_dir: &Path, host_net_pid: u32) -> u32 {
    let give_up_at = Instant::now() + STEP_TIMEOUT;
    loop {
        let recorded: serde_json::Value = std::fs::read(state_dir.join("host.pid")).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default();
        let pids: Vec<u64> = recorded["processes"].as_array().into_iter().flatten().filter_map(|process| process["pid"].as_u64()).collect();
        if let [net_pid, agent_pid] = pids[..] {
            assert_eq!(net_pid, u64::from(host_net_pid), "host.pid must list the host net first");
            return agent_pid as u32;
        }
        assert!(Instant::now() < give_up_at, "host.pid never listed the agent: {recorded}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn control_left_down() -> RemoteInputEvent {
    RemoteInputEvent::Key { code: "ControlLeft".into(), down: true, repeat: false }
}

fn control_left_released_marker() -> serde_json::Value {
    json!({ "marker": "releaseAll", "released": [{ "t": "key", "code": "ControlLeft", "down": false, "repeat": false }] })
}

/// 승인까지 끝난 세션. 필드 순서가 놓는 순서다: net 둘을 먼저 끝내고, 남은 도우미·캡쳐 자식을 거둔 뒤에 폴더를 지운다.
struct LiveRemoteSession {
    viewer: ViewerNetUnderTest,
    host: HostNetUnderTest,
    agent: WatchedProcess,
    /// 지금까지 뜬 캡쳐 자식 전부(실행마다 새로 뜬다).
    capture_children: Vec<WatchedProcess>,
    first_run: RemoteVideoStreamHeader,
    fake_agent_log: PathBuf,
    scratch: ScratchDir,
}

impl LiveRemoteSession {
    /// 호스트를 켜고 · 뷰어를 등록하고 · 뷰어가 제어를 청하고 · 호스트가 `decision` 으로 승인한다.
    fn start(scenario: &str, decision: RemoteApprovalDecision) -> Self {
        Self::start_declaring(scenario, decision, VIEWER_BOX_DEFAULT, (1280, 720))
    }

    /// 뷰어가 `viewer_box` 를 선언하고, 첫 실행의 그림이 `expected_picture` 여야 한다(가짜 도우미의 원본은 1280×720).
    fn start_declaring(scenario: &str, decision: RemoteApprovalDecision, viewer_box: (u32, u32), expected_picture: (u32, u32)) -> Self {
        let scratch = ScratchDir::new(scenario);
        let (state_dir, viewer_key, fake_agent_log) = (scratch.file("remote-host"), scratch.file("remote-viewer.key"), scratch.file("fake-agent-input.jsonl"));
        let viewer_id = viewer_id_of_key_file(&viewer_key);

        let mut host = HostNetUnderTest::start(&HostNetLaunch { state_dir: &state_dir, fake_agent_log: Some(&fake_agent_log) });
        let status = host.status();
        assert!(!status.enabled && !status.listening && status.session.is_none() && status.pending_approval.is_none(), "{status:?}");
        let host_address = host.enable_and_get_address();
        host.add_peer(&viewer_id);

        let connecting_since = Instant::now();
        let mut viewer = ViewerNetUnderTest::connect_declaring(&viewer_key, &host_address, RemotePermission::Control, viewer_box);
        assert_eq!(viewer.next_state("its first state"), RemoteViewerLinkState::Connecting);
        assert_eq!(viewer.next_state("the approval wait"), RemoteViewerLinkState::AwaitingApproval);
        let session = host.approve(&viewer_id, decision);
        let granted = if decision == RemoteApprovalDecision::Control { RemotePermission::Control } else { RemotePermission::View };
        assert_eq!((session.viewer_id.as_str(), session.name.as_str(), session.permission), (viewer_id.as_str(), PEER_NAME, granted));

        let connected = viewer.next_state("the connected state");
        let RemoteViewerLinkState::Connected { permission, displays, .. } = &connected else { panic!("viewer went to {connected:?} after the approval") };
        // 가짜 도우미의 디스플레이 하나가 HelloAck 에 실려 온다
        // 해상도 메뉴(§8-N)는 제어 세션이든 아니든 실려 온다 — 메뉴를 그릴지는 창이 권한으로 정한다
        let fake_modes = vec![RemoteDisplayMode { width: 1280, height: 720 }, RemoteDisplayMode { width: 640, height: 360 }];
        assert_eq!((*permission, displays.as_slice()), (granted, &[RemoteDisplay { id: 0, width: 1280, height: 720, primary: true, modes: fake_modes }][..]));
        println!("  {scenario}: viewer connected {:?} after Start", connecting_since.elapsed());

        let agent = WatchedProcess::open(agent_pid_in_host_pid_file(&state_dir, host.net.process.id()));
        let capture_children = vec![WatchedProcess::open(host.net.logged_number_after(CAPTURE_CHILD_PID_LOG))];
        let first_run = viewer.video_run_after(0, 5);
        assert_eq!(first_run.screen.is_none(), FAKE_HOST_HAS_H264, "{first_run:?}");
        if first_run.screen.is_none() {
            // 뷰어 net 은 머리의 크기를 avcC 의 SPS 에서 읽은 값으로 바꿔 넘긴다 — 같은 avcC 를 core 파서로 다시 읽어 맞춰 본다
            let picture = avc_stream_shape(&first_run.avcc_bytes().unwrap()).unwrap().picture;
            assert_eq!((picture.width, picture.height), expected_picture);
        }
        assert_eq!((first_run.width, first_run.height, first_run.display_id), (expected_picture.0, expected_picture.1, 0));
        Self { viewer, host, agent, capture_children, first_run, fake_agent_log, scratch }
    }

    fn state_dir(&self) -> PathBuf {
        self.scratch.file("remote-host")
    }

    /// 뷰어가 Ctrl 을 누른 채로 둔다 — 세션이 어떻게 끝나든 도우미가 떼야 하는 키.
    fn hold_control_left(&mut self) {
        self.viewer.send_input(vec![control_left_down()]);
        wait_for_fake_agent_log(&self.fake_agent_log, "the held key", |lines| lines.len() >= 2);
    }

    /// 세션을 끝내기 직전에 부른다. 품질 단 변경처럼 테스트가 청하지 않은 재시작이 띄운 캡쳐 자식도 PID 를 받아 둔다 —
    /// 끝난 뒤에는 "지금 도는 것"을 물을 곳이 없다.
    fn watch_capture_children_spawned_so_far(&mut self) {
        let spawned = self.host.net.numbers_logged_so_far_after(CAPTURE_CHILD_PID_LOG);
        self.capture_children.extend(spawned.into_iter().filter_map(WatchedProcess::open_if_running));
    }

    /// 도우미와 캡쳐 자식이 기한 안에 사라졌는가. 돌려주는 값은 걸린 시간.
    fn assert_agent_and_capture_children_are_gone(&self, since: Instant) -> Duration {
        assert!(self.agent.exits_within(LEFTOVER_PROCESS_TIMEOUT), "agent {} was still running {LEFTOVER_PROCESS_TIMEOUT:?} after the session ended", self.agent.pid);
        for capture_child in &self.capture_children {
            assert!(capture_child.exits_within(Duration::ZERO), "capture child {} outlived its agent", capture_child.pid);
        }
        since.elapsed()
    }
}

/// GUI(메인 패키지)는 자기 `CARGO_PKG_VERSION` 으로 두 exe 의 `Version` 을 맞춰 본다 — build.rs 가 다른 값을 넘기면
/// 아래 시나리오는 전부 통과하면서(양쪽이 같은 틀린 값을 쓴다) 앱에서만 "버전 불일치"로 거절된다.
#[test]
fn the_bins_carry_the_main_package_version() {
    let app_manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../Cargo.toml");
    let text = std::fs::read_to_string(&app_manifest).unwrap_or_else(|e| panic!("{}: {e}", app_manifest.display()));
    let version_line = format!("version = \"{APP_VERSION}\"");
    assert!(text.lines().any(|line| line == version_line), "{} has no `{version_line}` line", app_manifest.display());
}

#[test]
fn a_whole_session_runs_over_real_processes() {
    let _one_at_a_time = ONE_SCENARIO_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let mut session = LiveRemoteSession::start("whole-session", RemoteApprovalDecision::Control);

    session.viewer.send_input(vec![
        control_left_down(),
        RemoteInputEvent::Move { x: 32768, y: 100 },
        RemoteInputEvent::Button { n: 0, down: true },
        RemoteInputEvent::Button { n: 0, down: false },
        RemoteInputEvent::Wheel { dx: 0, dy: -120 },
    ]);
    let recorded = wait_for_fake_agent_log(&session.fake_agent_log, "the five input events", |lines| lines.len() >= 6);
    assert_eq!(
        recorded,
        [
            json!({ "marker": "sessionStart", "label": PEER_NAME, "permission": "control", "unattended": false }),
            json!({ "t": "key", "code": "ControlLeft", "down": true, "repeat": false }),
            json!({ "t": "move", "x": 32768, "y": 100 }),
            json!({ "t": "button", "n": 0, "down": true }),
            json!({ "t": "button", "n": 0, "down": false }),
            json!({ "t": "wheel", "dx": 0, "dy": -120 }),
        ]
    );

    // 디코더 오류에서 되살아나는 길: Pause → Resume 이면 새 실행의 머리와 키프레임이 온다
    session.viewer.send(&GuiToViewerNetMessage::Pause);
    session.viewer.send(&GuiToViewerNetMessage::Resume);
    let resumed = session.viewer.video_run_after(session.first_run.run_id, 3);
    assert_eq!((resumed.width, resumed.height), (1280, 720));
    // 캡쳐 자식이 새로 떴다 — 멈춘 실행의 것은 그 전에 거둬졌어야 한다
    let resumed_capture_child = WatchedProcess::open(session.host.net.logged_number_after(CAPTURE_CHILD_PID_LOG));
    assert!(session.capture_children.iter().all(|paused| paused.exits_within(Duration::ZERO)), "a paused capture child kept running after the resumed run began");
    session.capture_children.push(resumed_capture_child);

    session.watch_capture_children_spawned_so_far();
    let stopped_at = Instant::now();
    session.viewer.send(&GuiToViewerNetMessage::Stop);
    session.host.event("the session to end", |message| matches!(message, HostNetToGuiMessage::SessionChanged { session: None }).then_some(()));
    let recorded = wait_for_fake_agent_log(&session.fake_agent_log, "the session end", |lines| has_marker(lines, "sessionEnd"));
    assert_eq!(recorded[6..], [control_left_released_marker(), json!({ "marker": "sessionEnd", "reason": "viewerLeft" })]);
    println!("  whole-session: agent and capture child gone {:?} after Stop", session.assert_agent_and_capture_children_are_gone(stopped_at));
    assert_eq!(session.viewer.disconnect_reason(), RemoteViewerDisconnectReason::Stopped);
    assert_eq!(session.viewer.net.exit_code_after(stopped_at), 0);

    let audit = session.host.audit();
    assert!(matches!(&audit[0], RemoteAuditEvent::SessionEnded { reason: RemoteSessionEndReason::ViewerLeft, permission: RemotePermission::Control, .. }), "{audit:?}");
    let status = session.host.status();
    assert!(status.enabled && status.session.is_none(), "{status:?}");

    assert_eq!(session.host.close_link_and_exit_code(), 0);
    assert!(!session.state_dir().join("host.pid").exists(), "a host net that exited normally leaves no host.pid");
}

/// 기본값보다 작게 선언한 뷰어(§13-Q28 (a)): 호스트가 그 상자 안으로 줄여 보내야 한다 — 그러지 않으면 뷰어 net 이 첫 실행의
/// 머리에서 `protocolViolation` 으로 끊는다(§6.5). 품질 단이 바뀐 실행 · Resume 으로 다시 뜬 실행도 같은 상자다.
#[test]
fn a_viewer_that_declares_a_smaller_picture_gets_one_and_stays_connected() {
    let _one_at_a_time = ONE_SCENARIO_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    // 1280×720 원본이 폭에 묶여 800×450 이 된다
    let mut session = LiveRemoteSession::start_declaring("smaller-viewer-box", RemoteApprovalDecision::Control, (800, 600), (800, 450));
    session.viewer.send(&GuiToViewerNetMessage::Pause);
    session.viewer.send(&GuiToViewerNetMessage::Resume);
    let resumed = session.viewer.video_run_after(session.first_run.run_id, 10);
    assert_eq!((resumed.width, resumed.height), (800, 450));

    session.watch_capture_children_spawned_so_far();
    let stopped_at = Instant::now();
    session.viewer.send(&GuiToViewerNetMessage::Stop);
    // 그 사이에 끊겼다면 여기서 Stopped 가 아니라 protocolViolation 이 나온다
    assert_eq!(session.viewer.disconnect_reason(), RemoteViewerDisconnectReason::Stopped);
    assert_eq!(session.viewer.net.exit_code_after(stopped_at), 0);
    session.host.event("the session to end", |message| matches!(message, HostNetToGuiMessage::SessionChanged { session: None }).then_some(()));
    let audit = session.host.audit();
    assert!(matches!(&audit[0], RemoteAuditEvent::SessionEnded { reason: RemoteSessionEndReason::ViewerLeft, .. }), "{audit:?}");
    session.assert_agent_and_capture_children_are_gone(stopped_at);
    assert_eq!(session.host.close_link_and_exit_code(), 0);
}

#[test]
fn a_view_only_approval_keeps_input_away_from_the_agent() {
    let _one_at_a_time = ONE_SCENARIO_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    // 뷰어는 제어를 청했고 호스트가 "보기만"으로 승인했다
    let mut session = LiveRemoteSession::start("view-only", RemoteApprovalDecision::View);

    // 제어 스트림은 순서대로 처리된다 — 세션 종료가 기록됐을 때는 그 앞의 입력도 이미 처리(폐기)된 뒤다
    session.viewer.send_input(vec![control_left_down(), RemoteInputEvent::Move { x: 1, y: 2 }]);
    let stopped_at = Instant::now();
    session.viewer.send(&GuiToViewerNetMessage::Stop);
    assert_eq!(session.viewer.disconnect_reason(), RemoteViewerDisconnectReason::Stopped);
    assert_eq!(session.viewer.net.exit_code_after(stopped_at), 0);
    let recorded = wait_for_fake_agent_log(&session.fake_agent_log, "the session end", |lines| has_marker(lines, "sessionEnd"));
    assert_eq!(
        recorded,
        [
            json!({ "marker": "sessionStart", "label": PEER_NAME, "permission": "view", "unattended": false }),
            json!({ "marker": "releaseAll", "released": [] }),
            json!({ "marker": "sessionEnd", "reason": "viewerLeft" }),
        ]
    );
    assert_eq!(session.host.close_link_and_exit_code(), 0);
}

#[test]
fn a_killed_host_net_still_gets_keys_released_and_leaves_no_process() {
    let _one_at_a_time = ONE_SCENARIO_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let mut session = LiveRemoteSession::start("host-net-killed", RemoteApprovalDecision::Control);
    session.hold_control_left();
    session.watch_capture_children_spawned_so_far();

    let killed_at = Instant::now();
    session.host.net.process.kill().unwrap();
    session.host.net.process.wait().unwrap();
    // 도우미는 링크 끊김으로 같은 정리를 스스로 한다(§11.1)
    let recorded = wait_for_fake_agent_log(&session.fake_agent_log, "the session end", |lines| has_marker(lines, "sessionEnd"));
    assert_eq!(recorded[2..], [control_left_released_marker(), json!({ "marker": "sessionEnd", "reason": "connectionLost" })]);
    println!("  host-net-killed: agent and capture child gone {:?} after the host net was killed", session.assert_agent_and_capture_children_are_gone(killed_at));

    // 뷰어는 호스트가 사라진 것을 스스로 알아챘든 아니든 GUI 가 떠나면(stdin EOF = Stop) 끝난다
    let viewer_link_closed_at = Instant::now();
    session.viewer.net.to_net = None;
    assert_eq!(session.viewer.net.exit_code_after(viewer_link_closed_at), 0);

    // 죽은 인스턴스가 남긴 host.pid 를 다음 실행이 넘겨받고 평소대로 답한다
    assert!(session.state_dir().join("host.pid").exists());
    let restarted_at = Instant::now();
    let mut restarted = HostNetUnderTest::start(&HostNetLaunch { state_dir: &session.state_dir(), fake_agent_log: Some(&session.fake_agent_log) });
    let status = restarted.status();
    println!("  host-net-killed: the next host net answered {:?} after it was started", restarted_at.elapsed());
    assert!(status.enabled && status.session.is_none(), "{status:?}");
    assert_eq!(restarted.close_link_and_exit_code(), 0);
}

/// [잠그기] · "끝나면 잠그기"(원격 도입 설계서 §8-K): 뷰어의 잠그기가 도우미까지 가고, 켜 둔 세션은 망이 끊겨 끝나도(여기서는 호스트 net 이
/// 죽어 도우미가 스스로 끝낸다 — 끝을 알려 줄 net 이 없는 가장 나쁜 경우) 도우미가 잠근다. 가짜 도우미는 OS 를 잠그지 않고 표지만 남긴다.
#[test]
fn a_lock_on_end_session_is_locked_even_when_the_link_drops() {
    let _one_at_a_time = ONE_SCENARIO_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let mut session = LiveRemoteSession::start("lock-on-end", RemoteApprovalDecision::Control);
    session.viewer.send(&GuiToViewerNetMessage::LockHost);
    wait_for_fake_agent_log(&session.fake_agent_log, "the lock now", |lines| has_marker(lines, "lockRequested"));
    session.viewer.send(&GuiToViewerNetMessage::LockOnEnd { on: true });
    // 같은 제어 스트림 · 같은 도우미 링크로 뒤따른 키가 기록됐으면 그 앞의 "끝나면 잠그기"도 도우미에 닿았다
    session.viewer.send_input(vec![control_left_down()]);
    wait_for_fake_agent_log(&session.fake_agent_log, "the held key", |lines| lines.len() >= 3);
    session.watch_capture_children_spawned_so_far();

    let killed_at = Instant::now();
    session.host.net.process.kill().unwrap();
    session.host.net.process.wait().unwrap();
    let recorded = wait_for_fake_agent_log(&session.fake_agent_log, "the lock at the end", |lines| lines.iter().filter(|line| line["marker"] == "lockRequested").count() >= 2);
    assert_eq!(
        recorded,
        [
            json!({ "marker": "sessionStart", "label": PEER_NAME, "permission": "control", "unattended": false }),
            json!({ "marker": "lockRequested" }),
            json!({ "t": "key", "code": "ControlLeft", "down": true, "repeat": false }),
            control_left_released_marker(),
            json!({ "marker": "sessionEnd", "reason": "connectionLost" }),
            json!({ "marker": "lockRequested" }),
        ]
    );
    session.assert_agent_and_capture_children_are_gone(killed_at);
    session.viewer.net.to_net = None;
}

/// 원격 모니터 해상도 바꾸기(원격 도입 설계서 §8-N): 뷰어가 640×360 을 고르면 도우미가 바꾸고, 바뀐 목록이 뷰어에 가고, 캡쳐가 새 실행으로
/// 다시 뜬다(가짜의 시험 무늬는 크기가 그대로라 새 실행이 뜬 것까지만 잰다). 호스트 패널의 세션 줄에는 바뀐 값이 선다.
fn change_the_fake_display_to_640x360(session: &mut LiveRemoteSession) {
    session.viewer.send(&GuiToViewerNetMessage::SetDisplayMode { display_id: 0, width: 640, height: 360 });
    wait_for_fake_agent_log(&session.fake_agent_log, "the display mode change", |lines| has_marker(lines, "displayModeSet"));
    loop {
        if let ViewerOutput::Message(ViewerNetToGuiMessage::Displays { displays, capture_display_id }) = session.viewer.next("the changed display list") {
            assert_eq!((displays[0].width, displays[0].height, capture_display_id), (640, 360, Some(0)));
            break;
        }
    }
    session.viewer.video_run_after(session.first_run.run_id, 3);
    let shown = session.host.event("the session line to show the new mode", |message| match message {
        HostNetToGuiMessage::SessionChanged { session: Some(session) } => session.display_mode,
        _ => None,
    });
    assert_eq!((shown.from, shown.to), (RemoteDisplayMode { width: 1280, height: 720 }, RemoteDisplayMode { width: 640, height: 360 }));
    assert!(session.state_dir().join(DISPLAY_RESTORE_FILE_NAME).exists(), "the host net records the first mode before the session can end");
}

fn fake_display_restored_marker() -> serde_json::Value {
    json!({ "marker": "displaysRestored", "displays": [{ "device": "FAKE-DISPLAY-0", "width": 1280, "height": 720 }] })
}

/// 망이 끊겨 끝난 세션도 되돌린다 — 끝을 알려 줄 호스트 net 이 죽은 가장 나쁜 경우에도 도우미가 끝 정리에서 처음 해상도로 돌린다.
#[test]
fn a_changed_display_mode_is_restored_even_when_the_link_drops() {
    let _one_at_a_time = ONE_SCENARIO_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let mut session = LiveRemoteSession::start("display-mode-link-drop", RemoteApprovalDecision::Control);
    change_the_fake_display_to_640x360(&mut session);
    session.watch_capture_children_spawned_so_far();

    let killed_at = Instant::now();
    session.host.net.process.kill().unwrap();
    session.host.net.process.wait().unwrap();
    let recorded = wait_for_fake_agent_log(&session.fake_agent_log, "the session end", |lines| has_marker(lines, "sessionEnd"));
    assert_eq!(
        recorded,
        [
            json!({ "marker": "sessionStart", "label": PEER_NAME, "permission": "control", "unattended": false }),
            json!({ "marker": "displayModeSet", "width": 640, "height": 360 }),
            json!({ "marker": "releaseAll", "released": [] }),
            fake_display_restored_marker(),
            json!({ "marker": "sessionEnd", "reason": "connectionLost" }),
        ]
    );
    session.assert_agent_and_capture_children_are_gone(killed_at);
    session.viewer.net.to_net = None;
}

/// 도우미가 답 없이 죽으면 복구를 돌린다 — 끝 정리가 돌지 않았으니 호스트 net 이 복구 파일을 들고 도우미 exe 를 `--restore-displays` 로 한 번 띄운다.
#[test]
fn the_host_net_runs_the_display_restore_when_the_agent_dies_without_answering() {
    let _one_at_a_time = ONE_SCENARIO_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let mut session = LiveRemoteSession::start("display-mode-agent-killed", RemoteApprovalDecision::Control);
    change_the_fake_display_to_640x360(&mut session);
    session.watch_capture_children_spawned_so_far();

    let killed_at = Instant::now();
    session.agent.kill();
    session.host.event("the session to end", |message| matches!(message, HostNetToGuiMessage::SessionChanged { session: None }).then_some(()));
    let recorded = wait_for_fake_agent_log(&session.fake_agent_log, "the display restore by the host net", |lines| has_marker(lines, "displaysRestored"));
    assert_eq!(
        recorded,
        [
            json!({ "marker": "sessionStart", "label": PEER_NAME, "permission": "control", "unattended": false }),
            json!({ "marker": "displayModeSet", "width": 640, "height": 360 }),
            fake_display_restored_marker(),
        ]
    );
    assert!(!session.state_dir().join(DISPLAY_RESTORE_FILE_NAME).exists(), "the restore file is removed once it was used");
    session.assert_agent_and_capture_children_are_gone(killed_at);
    assert_eq!(session.viewer.disconnect_reason(), RemoteViewerDisconnectReason::Bye { reason: RemoteSessionEndReason::CaptureFailed });
    assert_eq!(session.host.close_link_and_exit_code(), 0);
}

#[test]
fn closing_the_gui_link_ends_the_session_and_the_host_net_exits_cleanly() {
    let _one_at_a_time = ONE_SCENARIO_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let mut session = LiveRemoteSession::start("gui-link-closed", RemoteApprovalDecision::Control);
    session.hold_control_left();
    session.watch_capture_children_spawned_so_far();

    let closed_at = Instant::now();
    assert_eq!(session.host.close_link_and_exit_code(), 0);
    // net 이 끝났을 때는 도우미의 정리 보고를 이미 받은 뒤다 — 기다릴 것이 없다
    let recorded = fake_agent_log_lines(&session.fake_agent_log);
    assert_eq!(recorded[2..], [control_left_released_marker(), json!({ "marker": "sessionEnd", "reason": "hostShutdown" })]);
    println!("  gui-link-closed: agent and capture child gone {:?} after the stdin was closed", session.assert_agent_and_capture_children_are_gone(closed_at));
    assert!(!session.state_dir().join("host.pid").exists(), "a host net that exited normally leaves no host.pid");

    // 뷰어에는 한마디(Bye)가 닿는다 — QUIC close 만으로는 사유를 모른다
    assert_eq!(session.viewer.disconnect_reason(), RemoteViewerDisconnectReason::Bye { reason: RemoteSessionEndReason::HostShutdown });
    let told_after = closed_at.elapsed();
    println!("  gui-link-closed: viewer was told the reason {told_after:?} after the host's stdin was closed");
    // 사유는 뷰어 net 이 자기 엔드포인트를 닫기(기한 1초를 거의 다 쓴다) 전에 와야 한다 — 닫은 뒤에 오면 "호스트가 끝냈다"는 안내가 1초 늦게 뜬다
    assert!(told_after < Duration::from_millis(800), "the disconnect reason came {told_after:?} after the host ended the session");
    assert_eq!(session.viewer.net.exit_code_after(closed_at), 0);
}

#[test]
fn an_unpaired_viewer_key_is_turned_away_without_an_approval_request() {
    let _one_at_a_time = ONE_SCENARIO_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let scratch = ScratchDir::new("unpaired-viewer");
    let (state_dir, fake_agent_log) = (scratch.file("remote-host"), scratch.file("fake-agent-input.jsonl"));
    let mut host = HostNetUnderTest::start(&HostNetLaunch { state_dir: &state_dir, fake_agent_log: Some(&fake_agent_log) });
    let host_address = host.enable_and_get_address();
    // 다른 기기는 등록돼 있다 — "목록이 비어서"가 아니라 "이 키가 없어서" 거절되는지 본다
    host.add_peer(&viewer_id_of_key_file(&scratch.file("paired-viewer.key")));

    let unpaired_key = scratch.file("unpaired-viewer.key");
    viewer_id_of_key_file(&unpaired_key);
    let mut viewer = ViewerNetUnderTest::connect(&unpaired_key, &host_address, RemotePermission::Control);
    assert_eq!(viewer.disconnect_reason(), RemoteViewerDisconnectReason::UnknownToHost);
    assert_eq!(viewer.net.exit_code_after(Instant::now()), 0);

    let status = host.status();
    assert!(status.pending_approval.is_none() && status.session.is_none(), "{status:?}");
    assert!(host.audit().iter().any(|event| matches!(event, RemoteAuditEvent::UnknownKeyRefused { count } if *count >= 1)), "the refusal was not counted");
    // 승인 창을 띄우라는 이벤트가 한 번도 오지 않았다
    assert!(!host.events.iter().any(|event| matches!(event, HostNetToGuiMessage::ApprovalChanged { .. } | HostNetToGuiMessage::SessionChanged { .. })), "{:?}", host.events);
    assert!(fake_agent_log_lines(&fake_agent_log).is_empty(), "the agent was started for an unpaired viewer");
    assert_eq!(host.close_link_and_exit_code(), 0);
}

/// 꺼진 상태의 첫 변경도 host.json 에 남아야 한다 — GUI 는 host.json 이 있을 때만 다음 앱 시작에 호스트 net 을 띄우고
/// (remote_host_link.rs `start_if_enabled`), 없으면 조회를 기본값으로 답해 방금 추가한 기기가 목록에서 사라져 보인다.
#[test]
fn the_first_change_while_reception_is_off_is_kept_for_the_next_start() {
    let _one_at_a_time = ONE_SCENARIO_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let scratch = ScratchDir::new("first-change-while-off");
    let state_dir = scratch.file("remote-host");
    let viewer_id = viewer_id_of_key_file(&scratch.file("remote-viewer.key"));
    // dev 플래그 없이 — 출하 모양의 인자 그대로
    let launch = HostNetLaunch { state_dir: &state_dir, fake_agent_log: None };

    let mut host = HostNetUnderTest::start(&launch);
    assert!(!host.status().enabled);
    assert!(!state_dir.join("host.json").exists(), "a host net that was only asked for its status wrote host.json");
    host.add_peer(&viewer_id);
    let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(state_dir.join("host.json")).unwrap()).unwrap();
    assert_eq!((&saved["enabled"], &saved["peers"][0]["viewerId"]), (&json!(false), &json!(viewer_id)));
    // 켠 적이 없으면 호스트 키도 없다
    assert!(!state_dir.join("host.key").exists());
    assert_eq!(host.close_link_and_exit_code(), 0);

    let mut restarted = HostNetUnderTest::start(&launch);
    let peers = restarted.request(HostControlRequest::Peers);
    assert!(matches!(&peers, Ok(HostControlReply::Peers { peers }) if peers.len() == 1 && peers[0].viewer_id == viewer_id && peers[0].name == PEER_NAME), "{peers:?}");
    assert!(!restarted.status().enabled);
    assert_eq!(restarted.close_link_and_exit_code(), 0);
}

/// dev 플래그(`--dev-local-relay` · `--dev-insecure-relay`)가 없으면 dev 피처로 빌드한 net 도 릴레이 인증서를 검증한다.
///
/// 이 경로는 크레이트 단독 빌드와 달라지는 자리이기도 하다: 메인 패키지 안에서 빌드한 net 은 TLS 라이브러리의 암호 백엔드가
/// 둘 다 켜진 채 링크된다(메인 lib 의 의존성과 피처가 합쳐진다) — 백엔드를 "하나뿐이니 그것"으로 고르는 코드가 있으면 여기서 죽는다.
#[test]
fn without_the_dev_flag_a_self_signed_relay_is_not_trusted() {
    let _one_at_a_time = ONE_SCENARIO_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let scratch = ScratchDir::new("relay-certificate");
    // 자체 서명 릴레이를 빌려 줄 호스트 — 로컬 테스트 릴레이를 자기 안에 띄운다
    let mut relay_owner = HostNetUnderTest::start(&HostNetLaunch { state_dir: &scratch.file("relay-owner"), fake_agent_log: Some(&scratch.file("unused-fake-agent-input.jsonl")) });
    let self_signed_relay_urls = decode_host_address(&relay_owner.enable_and_get_address()).unwrap().relay_urls;

    // dev 플래그 없이 띄운 호스트에 그 릴레이를 설정한다
    let mut host = HostNetUnderTest::start(&HostNetLaunch { state_dir: &scratch.file("remote-host"), fake_agent_log: None });
    let configure = HostControlRequest::ConfigSet { patch: RemoteHostConfigPatch { idle_disconnect_minutes: None, enabled: Some(true), relay_urls: Some(self_signed_relay_urls), port_mapping: None } };
    assert_eq!(host.request(configure), Ok(HostControlReply::Done));
    let configured_at = Instant::now();
    let status = loop {
        let status = host.status();
        assert!(!status.listening && status.relay != RemoteRelayState::Connected, "a host without the dev flag trusted a self-signed relay: {status:?}");
        if status.relay == RemoteRelayState::Failed {
            break status;
        }
        // 닿지 못한 릴레이는 "연결 중"에 머물지 않는다 — 화면이 사유를 보일 수 있게 기한(10초) 뒤에는 실패로 오른다
        assert!(configured_at.elapsed() < STEP_TIMEOUT, "the relay state never left {:?}", status.relay);
        std::thread::sleep(Duration::from_millis(100));
    };
    println!("  relay-certificate: relay state failed ({:?}) {:?} after the self-signed relay was configured", status.error, configured_at.elapsed());
    assert!(status.enabled, "{status:?}");
    assert_eq!(status.error, Some(RemoteHostListenFailure::RelayUnreachable));
    let panics: Vec<String> = host.net.log_lines.try_iter().filter(|line| line.contains("panicked")).collect();
    assert!(panics.is_empty(), "{panics:?}");
    assert_eq!(host.close_link_and_exit_code(), 0);
    assert_eq!(relay_owner.close_link_and_exit_code(), 0);
}
