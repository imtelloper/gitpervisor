//! 캡쳐 자식(도우미 자신의 `--capture` — `native_capture`)의 감독 루프(설계서 §6.1, §6.9, §11.4).
//!
//! 자식은 **수명이 프로세스와 같은 전용 스레드 하나**에서만 스폰한다. Linux 의 `PR_SET_PDEATHSIG` 는 부모 프로세스가
//! 아니라 자식을 만든 **스레드**가 끝날 때 발화한다 — 잠깐 사는 스레드에서 띄우면 그 스레드가 사라지는 순간 캡쳐가
//! 죽고, 감독 루프가 다시 띄우므로 "가끔 0.6초 멈춤"으로만 보여 원인을 찾기 어렵다.
//!
//! net 과의 약속: 캡쳐 자식 실행 1회의 Video 프레임이 전부 나간 **뒤에** `CaptureExited` 가 정확히 한 번 간다
//! (스스로 끝났든 여기서 죽였든). 실행마다 FLV 가 머리부터 다시 시작하므로 net 은 그것을 스트림의 끝으로 본다.

use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use gpv_remote_core::encoder_fallback::{EncoderFallback, EncoderFallbackStep, ENCODER_FIRST_FRAME_TIMEOUT_MS};
use gpv_remote_core::flv::{FlvError, FlvVideoItem, FlvVideoParser};
use gpv_remote_core::local_frame::AgentToNetMessage;
use gpv_remote_core::wire::{RemoteHostNotice, RemoteHostNoticeKind};

use crate::native_capture::{
    CAPTURE_EXIT_BAD_ARGS, CAPTURE_EXIT_ENCODER_OPEN_FAILED, CAPTURE_EXIT_NOT_IN_THIS_BUILD, CAPTURE_EXIT_SOURCE_ACCESS_DENIED, CAPTURE_EXIT_SOURCE_CHANGED,
};
use crate::NetFrameWriter;

/// 캡쳐 자식 stdout 을 읽는 조각 크기(M0 스파이크와 같다).
const CAPTURE_OUTPUT_CHUNK_BYTES: usize = 64 * 1024;
/// stdout 을 닫은 자식이 종료 코드를 남기고 끝나기를 기다리는 시간. 넘으면 죽인다.
const CAPTURE_EXIT_GRACE_MS: u64 = 500;
/// 입력 데스크톱이 사용자 것이 아니라서 캡쳐가 끝났을 때 같은 후보로 다시 띄우기까지(§13-Q46). 그때 데스크톱이 아직 딴 데 있으면
/// 띄우지 않고 이 간격으로 다시 잰다 — 재는 것은 거의 공짜고, 띄우는 것은 프로세스 하나다.
const CAPTURE_DESKTOP_RETRY_MS: u64 = 1_000;
/// 잴 수 없는 이유(자식의 종료 코드로만 아는 접근 거부)로 계속 끝나면 간격을 이만큼까지 늘린다. 2026-12-04 설치본에서는 잠금 화면
/// 48분 동안 1초마다 다시 띄워 캡쳐 자식이 약 2,400번 떴다.
const CAPTURE_DESKTOP_RETRY_MAX_MS: u64 = 8_000;
/// 다음 실행을 권한 입력 중계가 SYSTEM 으로 지금의 입력 데스크톱에 띄울 수 있을 때의 첫 간격(부록 D-7) — 데스크톱 전환(UAC 확인 창이
/// 뜨고 닫힘 · 잠금)에서 1초 안에 화면을 되찾으려는 것이다. 그래도 계속 끝나면(SYSTEM 이면 된다는 가정이 틀린 PC) 위 상한까지 늘어난다.
const CAPTURE_RELAY_RETRY_MS: u64 = 100;
/// `--logon-child` 가 캡쳐를 띄우지 않고 있을 때(주인 확인 전의 사용자 데스크톱 · 부팅 직후 LogonUI 가 아직 없음) 다시 볼 때까지. 주인 확인
/// 뒤 화면이 돌아오는 지연의 상한이다 — 재는 것은 입력 데스크톱 이름과 이벤트 하나라 거의 공짜다.
#[cfg(windows)]
const LOGON_CAPTURE_RECHECK_MS: u64 = 250;
/// 꺼진 화면을 깨운 뒤 같은 후보를 다시 띄우기까지 — 모니터가 켜지는 동안(수백 ms ~ 수 초) 띄운 실행은 다시 첫 프레임 기한(2초)을 받는다.
const CAPTURE_DISPLAY_WAKE_RETRY_MS: u64 = 1_000;

fn next_desktop_retry_ms(previous: Option<u64>, next_run_through_relay: bool) -> u64 {
    let first = if next_run_through_relay { CAPTURE_RELAY_RETRY_MS } else { CAPTURE_DESKTOP_RETRY_MS };
    previous.map_or(first, |ms| ms.saturating_mul(2).min(CAPTURE_DESKTOP_RETRY_MAX_MS))
}

/// 다음 실행을 권한 입력 중계(판 2)가 띄울 수 있다 — 그러면 입력 데스크톱이 어디든(UAC · 잠금 화면) 기다리지 않고 띄운다. `--logon-child` 는
/// 자기가 SYSTEM 이라 언제나 그렇다(remote-logon-screen §4.2).
fn relay_capture_is_available() -> bool {
    #[cfg(windows)]
    {
        crate::input_relay_windows::elevated_relay_can_start_capture() || logon_child_captures_directly()
    }
    #[cfg(not(windows))]
    {
        false
    }
}
/// 첫 프레임 없이 끝난 실행을 세기 전의 화면 깨우기 — `--logon-child` 에서만. 사용자 도우미는 세션 시작의 깨우기로 충분했고(2026-12-08 VM),
/// `cargo test` 의 감독 루프가 지금 쓰고 있는 PC 에 입력을 넣지 않게 한다.
fn display_wake_before_counting_failure() -> Option<fn()> {
    #[cfg(windows)]
    {
        logon_child_captures_directly().then_some(crate::screen_saver_windows::wake_sleeping_display as fn())
    }
    #[cfg(not(windows))]
    {
        None
    }
}
/// 화면이 꺼져서는 날 수 없는 끝. `ENCODER_OPEN_FAILED` 는 원본을 연 뒤에만 나온다(`open_bgra_h264_encoder` · 하드웨어 경로의 MFT 열기).
/// 원본 열기 실패(`SOURCE_OPEN_FAILED`)는 넣지 않는다 — 잠든 모니터가 출력에서 빠지면 출력 열거부터 실패하고, 깨우면 돌아온다.
fn capture_exit_is_not_about_the_screen(code: Option<i32>) -> bool {
    matches!(code, Some(CAPTURE_EXIT_ENCODER_OPEN_FAILED | CAPTURE_EXIT_NOT_IN_THIS_BUILD | CAPTURE_EXIT_BAD_ARGS))
}

#[derive(Debug, PartialEq, Eq)]
enum FailedCaptureRunVerdict {
    WaitForTheScreen,
    StartAsThisUserOnce,
    CountAgainstTheEncoder,
    /// 보안 화면 대역(`security_screen_stand_in`)이 끝났다 — 지금 후보(openh264)의 실행이 아니므로 세지 않고 지금 후보로 다시 띄운다.
    /// `stand_in_unusable` = 대역의 인코더가 못 열렸다: 이 요청에서는 대역을 더 쓰지 않는다.
    StandInEnded { stand_in_unusable: bool },
}

/// 첫 프레임 전후로 실패한 실행을 어떻게 볼지. 입력 데스크톱이 딴 데 있어도 자식이 "인코더 탓"을 종료 코드로 말하면 센다 — 화면 탓으로 보고
/// 같은 인코더를 기다리면 GPU 없는 PC 의 잠금 화면에서 h264_mf 가 24 로 끝나기를 끝없이 되풀이했다(2026-12-11 gpv-win11 VM, 2/2).
/// 그때 "이 사용자로 한 번"도 보내지 않는다: 잠긴 동안 사용자 실행은 22 로 끝나 같은 고리로 돌아온다.
/// 대역이 인코더 탓으로 끝난 것을 openh264 의 실패로 세면 Windows N 판(Media Foundation 없음)에서 잠긴 동안 openh264 를 버리고 마지막
/// 후보까지 태워 세션이 끝난다.
fn judge_failed_capture_run(code: Option<i32>, desktop_is_elsewhere: bool, relayed_without_a_frame: bool, stand_in: bool) -> FailedCaptureRunVerdict {
    let source_was_the_cause = matches!(code, Some(CAPTURE_EXIT_SOURCE_ACCESS_DENIED | CAPTURE_EXIT_SOURCE_CHANGED));
    if source_was_the_cause || (desktop_is_elsewhere && !capture_exit_is_not_about_the_screen(code)) {
        return FailedCaptureRunVerdict::WaitForTheScreen;
    }
    if stand_in {
        return FailedCaptureRunVerdict::StandInEnded { stand_in_unusable: capture_exit_is_not_about_the_screen(code) };
    }
    if desktop_is_elsewhere {
        return FailedCaptureRunVerdict::CountAgainstTheEncoder;
    }
    if relayed_without_a_frame {
        return FailedCaptureRunVerdict::StartAsThisUserOnce;
    }
    FailedCaptureRunVerdict::CountAgainstTheEncoder
}

/// 지금 후보가 openh264 인데 입력 데스크톱이 보안 화면(UAC · 잠금)이고 중계가 SYSTEM 캡쳐를 띄울 수 있으면, 이번 실행만 뒤 후보 중 openh264 가
/// 아닌 첫 후보(Windows 의 `h264_mf_sw`)를 중계로 띄운다 — 그 번호. openh264 는 SYSTEM 에 로드하지 않으므로(권한 상승 통로) 이 사용자로
/// 띄우면 보안 화면을 못 보고 22 로만 끝난다. 후보는 openh264 그대로다: 데스크톱이 돌아오면 대역이 화면 탓으로 끝나고 다음 실행은 openh264 다.
fn security_screen_stand_in(candidate_names: &[&str], current: usize, relay_available: bool, desktop_is_elsewhere: bool, stand_in_unusable: bool) -> Option<usize> {
    let openh264 = crate::native_capture::NativeCaptureEncoder::OpenH264.name();
    if candidate_names.get(current) != Some(&openh264) || !relay_available || !desktop_is_elsewhere || stand_in_unusable {
        return None;
    }
    (current + 1..candidate_names.len()).find(|&index| candidate_names[index] != openh264)
}
/// 이 프로세스가 `--logon-child` 다 — 캡쳐 자식을 직접 SYSTEM 으로 띄운다(remote-logon-screen §4.2 · 검토 I5).
fn logon_child_captures_directly() -> bool {
    #[cfg(windows)]
    {
        crate::logon_child_windows::logon_child_captures_directly()
    }
    #[cfg(not(windows))]
    {
        false
    }
}
/// `stop_and_wait` 의 기한 — 감독 스레드가 막혀도 세션 종료 정리(화면 유지 해제 · 잠금)는 이어져야 한다. net 이 그 정리를 기다리는
/// 3초(`AGENT_SESSION_END_TIMEOUT_MS`)보다 짧아야 한다: 길면 정리의 남은 단계가 돌기 전에 net 이 도우미를 끝낸다.
/// 정상 정지는 kill + wait + 합류로 수십 ms 다(M0: p50 24~42ms).
const CAPTURE_STOP_TIMEOUT_MS: u64 = 2_000;
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// 인코더 후보 하나의 실행 인자. 조립은 OS 백엔드가 한다 — 여기는 띄우고 지켜볼 뿐이다.
pub(crate) struct CaptureChildSpec {
    /// `HostNotice { encoderFallback }.detail` 과 로그에 싣는다.
    pub(crate) encoder_name: &'static str,
    pub(crate) args: Vec<String>,
    /// 자식에 물려줄 원본 연결을 여는 것(Wayland 포털의 PipeWire 연결). 띄울 때마다 새로 열어 `--source-fd <번호>` 로 넘긴다 —
    /// PipeWire 소켓은 클라이언트 하나의 연결이라 끝난 실행의 것을 다시 쓸 수 없고, 감독 루프의 재시작(재시도 · 화면 복귀)도 살아야 한다.
    #[cfg(target_os = "linux")]
    pub(crate) source_fd: Option<CaptureSourceFdOpener>,
}

#[cfg(target_os = "linux")]
pub(crate) type CaptureSourceFdOpener = std::sync::Arc<dyn Fn() -> Result<std::os::fd::OwnedFd, String> + Send + Sync>;

pub(crate) struct CaptureRequest {
    /// 띄울 실행 파일 — 도우미 자신(`current_exe()`, 시작할 때 한 번 읽는다). None 이면 못 읽었다: 띄우지 못한 것과 같이 캡쳐를 포기한다.
    pub(crate) program: Option<PathBuf>,
    /// 시도 순서대로(§6.2).
    pub(crate) candidates: Vec<CaptureChildSpec>,
}

enum CaptureSupervisorEvent {
    Start { request_id: u64, request: CaptureRequest },
    Stop { stopped: mpsc::Sender<()> },
    FirstFrame { run: u64 },
    OutputEnded { run: u64 },
    /// 이 감독은 권한 입력 중계로 띄우지 않는다(`spawn_view_thread`) — 첫 이벤트로 한 번.
    NoRelay,
}

/// 지금 도는 gsc 캡쳐 자식의 stdin(계약 §1 의 13바이트 메시지). H.264 자식 · 자식이 없을 때는 None.
type ScreenRequestPipe = Arc<Mutex<Option<Box<dyn Write + Send>>>>;

pub(crate) struct CaptureSupervisor {
    events: mpsc::Sender<CaptureSupervisorEvent>,
    next_request_id: u64,
    screen_requests: ScreenRequestPipe,
}

impl CaptureSupervisor {
    /// 감독 스레드를 띄운다. 그 스레드는 끝나지 않는다 — 프로세스와 같이 사라진다.
    /// `on_gave_up(request_id)`: 마지막 후보까지 연속 실패해 그 요청의 캡쳐를 포기했다(§6.9).
    /// `desktop_is_elsewhere()`: 지금 입력 데스크톱이 사용자 것이 아니다(화면 보호기 · UAC · 잠금) — 그때 끝난 실행은 인코더 탓이 아니다.
    pub(crate) fn spawn_thread(net: NetFrameWriter, desktop_is_elsewhere: fn() -> bool, on_gave_up: impl Fn(u64) + Send + 'static) -> io::Result<Self> {
        let first_frame_timeout = Duration::from_millis(ENCODER_FIRST_FRAME_TIMEOUT_MS);
        Self::spawn_thread_with(net, desktop_is_elsewhere, display_wake_before_counting_failure(), first_frame_timeout, on_gave_up)
    }

    /// 보조 화면(모니터를 새 창으로)의 감독 — `net` 은 그 화면 번호를 단 것(`NetFrameWriter::for_view`). 권한 입력 중계로 띄우지 않는다:
    /// 중계는 실행 번호로 파이프를 짝짓는데 감독마다 번호가 0 부터라 주 화면의 실행과 겹친다. 보안 화면 동안 보조 화면은 데스크톱이
    /// 돌아오기를 기다린다.
    pub(crate) fn spawn_view_thread(net: NetFrameWriter, desktop_is_elsewhere: fn() -> bool, on_gave_up: impl Fn(u64) + Send + 'static) -> io::Result<Self> {
        let supervisor = Self::spawn_thread(net, desktop_is_elsewhere, on_gave_up)?;
        if supervisor.events.send(CaptureSupervisorEvent::NoRelay).is_err() {
            return Err(io::Error::other("the capture supervisor thread ended at once"));
        }
        Ok(supervisor)
    }

    /// `wake_display` = 첫 프레임 없이 끝난 실행을 인코더 탓으로 세기 전에 한 번(후보마다) 부를 화면 깨우기. 테스트는 실제 입력 대신 셈을 넘긴다.
    /// `first_frame_timeout` 도 테스트만 바꾼다 — 부하 중에는 스스로 끝나는 시험용 자식이 뜨고 끝나는 데만 2초를 넘겨(실측 1.8~3.0초) 기한에
    /// 죽고 다른 갈래를 탔다.
    fn spawn_thread_with(
        net: NetFrameWriter,
        desktop_is_elsewhere: fn() -> bool,
        wake_display: Option<fn()>,
        first_frame_timeout: Duration,
        on_gave_up: impl Fn(u64) + Send + 'static,
    ) -> io::Result<Self> {
        #[cfg(windows)]
        bind_child_processes_to_agent_lifetime();
        let (events, incoming) = mpsc::channel();
        let screen_requests = ScreenRequestPipe::default();
        let supervision = CaptureSupervision {
            events: events.clone(),
            screen_requests: Arc::clone(&screen_requests),
            net,
            desktop_is_elsewhere,
            wake_display,
            first_frame_timeout,
            on_gave_up: Box::new(on_gave_up),
            next_run: 0,
            wanted: None,
            phase: CapturePhase::Idle,
            relay_choice: RelayCaptureChoice::default(),
        };
        std::thread::Builder::new().name("gpv-capture-supervisor".into()).spawn(move || supervision.run(&incoming))?;
        Ok(Self { events, next_request_id: 0, screen_requests })
    }

    /// 돌던 캡쳐가 있으면 거두고 첫 후보부터 다시 띄운다. 돌려주는 번호는 `on_gave_up` 이 가리킬 요청이다.
    pub(crate) fn start(&mut self, request: CaptureRequest) -> u64 {
        let request_id = self.next_request_id;
        self.next_request_id += 1;
        if self.events.send(CaptureSupervisorEvent::Start { request_id, request }).is_err() {
            agent_log!("capture was not started: the capture supervisor thread is gone");
        }
        request_id
    }

    /// 뷰어의 누계 요청(`NetToAgentMessage::ScreenRequest`)을 지금 gsc 자식에 넘긴다. 감독 스레드를 거치지 않는다 — 그 스레드는 자식을
    /// 거두는 동안(최대 수 초) 막히고, 그 사이의 요청이 줄 서면 장이 그만큼 늦는다.
    pub(crate) fn request_screen_frames(&self, drawn: u32, up_to: u32, viewer_ms: u32) {
        self.write_screen_request(&crate::screen_codec_capture::screen_pull_request_message(drawn, up_to, viewer_ms));
    }

    pub(crate) fn reset_screen(&self) {
        self.write_screen_request(&crate::screen_codec_capture::screen_pull_reset_message());
    }

    /// 시험: 자식 stdin 자리에 메모리 버퍼를 끼운다 — 돌려준 버퍼에 이 감독으로 온 당김 메시지가 쌓인다.
    #[cfg(test)]
    pub(crate) fn record_screen_requests_for_test(&self) -> Arc<Mutex<Vec<u8>>> {
        struct Recorded(Arc<Mutex<Vec<u8>>>);
        impl Write for Recorded {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                self.0.lock().unwrap_or_else(|e| e.into_inner()).extend_from_slice(bytes);
                Ok(bytes.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let recorded = Arc::<Mutex<Vec<u8>>>::default();
        *self.screen_requests.lock().unwrap_or_else(|e| e.into_inner()) = Some(Box::new(Recorded(Arc::clone(&recorded))));
        recorded
    }

    fn write_screen_request(&self, message: &[u8]) {
        let mut pipe = self.screen_requests.lock().unwrap_or_else(|e| e.into_inner());
        let Some(writer) = pipe.as_mut() else { return };
        // 쓰기 실패 = 자식이 끝나는 중이다 — 감독 스레드가 출력 끝으로 그것을 보고 거둔다. 다음 메시지부터는 쓰지 않는다.
        if let Err(error) = writer.write_all(message).and_then(|()| writer.flush()) {
            agent_log!("a screen request was not written to the capture child: {error}");
            *pipe = None;
        }
    }

    /// 캡쳐 자식이 죽고(kill + wait) 그 출력이 net 으로 다 나갈 때까지 기다린다. 돌던 것이 없으면 곧바로 돌아온다.
    pub(crate) fn stop_and_wait(&self) {
        let (stopped, wait_stopped) = mpsc::channel();
        if self.events.send(CaptureSupervisorEvent::Stop { stopped }).is_err() {
            agent_log!("capture stop was not delivered: the capture supervisor thread is gone");
            return;
        }
        if wait_stopped.recv_timeout(Duration::from_millis(CAPTURE_STOP_TIMEOUT_MS)).is_err() {
            agent_log!("the capture supervisor did not confirm the stop within {CAPTURE_STOP_TIMEOUT_MS} ms");
        }
    }
}

struct WantedCapture {
    request_id: u64,
    request: CaptureRequest,
    fallback: EncoderFallback,
    /// 입력 데스크톱이 돌아오기를 기다리는 중이면 지금의 재시도 간격. 기다리기 시작할 때 로그를 한 번만 남기고, 첫 프레임에서 비운다.
    desktop_retry_ms: Option<u64>,
    /// 화면 깨우기 재시도를 이미 쓴 후보. 요청마다 한 번이면 GPU 없는 PC 에서 첫 후보(h264_mf)가 그것을 써 버려, 세션 시작의 깨우기가
    /// 듣지 않았을 때 OpenH264 에는 남지 않는다(0.95.8 VM — 설계서 D-9 의 알려진 한계).
    display_woken_for_candidate: Option<usize>,
    /// 보안 화면 대역이 인코더 탓으로 끝났다 — 이 요청에서는 대역을 더 쓰지 않고 openh264 를 이 사용자로 띄운다(22 → 데스크톱 대기 규칙).
    stand_in_unusable: bool,
}

enum CapturePhase {
    Idle,
    /// `first_frame_deadline` 은 첫 프레임이 나오면 None 이 된다. `stand_in` = 보안 화면 대역의 실행이다(`security_screen_stand_in`).
    Running { child: RunningCaptureChild, first_frame_deadline: Option<Instant>, stand_in: bool },
    WaitingToRetry { until: Instant },
}

/// 감독 스레드가 혼자 갖는 상태.
struct CaptureSupervision {
    /// 캡쳐 출력 읽기 스레드에 넘길 사본.
    events: mpsc::Sender<CaptureSupervisorEvent>,
    /// 자식을 띄울 때 채우고 거두기 전에 비운다 — 비우면(stdin 이 닫히면) gsc 자식은 스스로 정상 끝으로 간다.
    screen_requests: ScreenRequestPipe,
    net: NetFrameWriter,
    desktop_is_elsewhere: fn() -> bool,
    wake_display: Option<fn()>,
    first_frame_timeout: Duration,
    on_gave_up: Box<dyn Fn(u64) + Send>,
    next_run: u64,
    wanted: Option<WantedCapture>,
    phase: CapturePhase,
    relay_choice: RelayCaptureChoice,
}

/// 실행마다 캡쳐 자식을 어디서 띄울지 — 판 2 권한 입력 중계가 붙어 있으면 중계가 SYSTEM 으로, 아니면 이 도우미가(부록 D-7).
/// "중계가 붙으면 돌던 캡쳐를 갈아 끼우기"는 하지 않는다: 보안 데스크톱으로 넘어가 이 사용자의 캡쳐가 끊기는 순간 다음 실행이 중계로 간다.
#[derive(Default)]
struct RelayCaptureChoice {
    /// 바로 앞 실행도 중계로 띄우지 못했다 — 연속 실패는 처음 한 번만 적는다.
    #[cfg_attr(not(windows), allow(dead_code))]
    failing: bool,
    /// 다음 한 번은 중계를 건너뛰고 이 사용자로 띄운다.
    skip_once: bool,
    /// 이 감독은 중계를 쓰지 않는다(보조 화면 — `spawn_view_thread`).
    disabled: bool,
}

impl RelayCaptureChoice {
    /// None = 이 도우미가 직접 띄운다(중계가 없거나 · 건너뛰거나 · 중계가 띄우지 못했다).
    #[cfg_attr(not(windows), allow(unused_variables))]
    fn start(&mut self, spec: &CaptureChildSpec, run: u64, net: &NetFrameWriter, events: &mpsc::Sender<CaptureSupervisorEvent>) -> Option<RunningCaptureChild> {
        if std::mem::take(&mut self.skip_once) || self.disabled || !relay_capture_is_available() {
            return None;
        }
        // 중계가 띄우는 SYSTEM 캡쳐는 Cisco OpenH264 를 로드하지 않는다(h264_openh264.rs — 권한 상승 통로) — 보내 봐야 인코더 실패로
        // 끝나 후보를 깎는다. 그래서 openh264 가 지금 후보인 동안 보안 화면이면 감독 루프가 그 실행만 뒤의 `h264_mf_sw` 를 대역으로 여기에
        // 넘긴다(`security_screen_stand_in`). 두 MFT(하드웨어 · Windows 에 든 소프트웨어)는 받은 파일을 로드하지 않으므로 중계로 보낸다.
        if spec.encoder_name == crate::native_capture::NativeCaptureEncoder::OpenH264.name() {
            return None;
        }
        #[cfg(windows)]
        {
            // 실행 번호는 파이프 이름과 답을 짝짓는 데만 쓴다 — 40억 번째에 돌아도 같은 번호가 동시에 살아 있지 않다.
            match crate::input_relay_windows::start_capture_child_through_relay(run as u32, &spec.args) {
                Ok(relayed) => {
                    self.failing = false;
                    agent_log!("capture child spawned pid={} encoder={} (SYSTEM on the input desktop, through the elevated input relay)", relayed.process.id(), spec.encoder_name);
                    let crate::input_relay_windows::RelayedCaptureChild { process, stdout, stderr, stdin } = relayed;
                    log_system_capture_child_stderr(stderr);
                    let screen_requests = stdin.map(|stdin| Box::new(stdin) as Box<dyn Write + Send>);
                    match RunningCaptureChild::watch(CaptureChildProcess::Relayed(process), Some(stdout), screen_requests, run, net.clone(), events.clone()) {
                        Ok(running) => return Some(running),
                        Err(error) => agent_log!("the SYSTEM capture child's output is not read ({error}); starting the capture child as this user this time"),
                    }
                }
                Err(problem) => {
                    if !self.failing {
                        agent_log!("the capture child was not started through the elevated input relay ({problem}); starting it as this user this time");
                    }
                    self.failing = true;
                }
            }
        }
        None
    }
}

impl CaptureSupervision {
    fn run(mut self, incoming: &mpsc::Receiver<CaptureSupervisorEvent>) {
        loop {
            let deadline = match &self.phase {
                CapturePhase::Idle => None,
                CapturePhase::Running { first_frame_deadline, .. } => *first_frame_deadline,
                CapturePhase::WaitingToRetry { until } => Some(*until),
            };
            let event = match deadline {
                None => match incoming.recv() {
                    Ok(event) => Some(event),
                    Err(mpsc::RecvError) => return,
                },
                Some(deadline) => match incoming.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                    Ok(event) => Some(event),
                    Err(mpsc::RecvTimeoutError::Timeout) => None,
                    Err(mpsc::RecvTimeoutError::Disconnected) => return,
                },
            };
            match event {
                Some(CaptureSupervisorEvent::Start { request_id, request }) => {
                    self.stop_running_child();
                    let fallback = EncoderFallback::new(request.candidates.len());
                    self.wanted = Some(WantedCapture { request_id, request, fallback, desktop_retry_ms: None, display_woken_for_candidate: None, stand_in_unusable: false });
                    self.launch_current_candidate();
                }
                Some(CaptureSupervisorEvent::NoRelay) => self.relay_choice.disabled = true,
                Some(CaptureSupervisorEvent::Stop { stopped }) => {
                    self.stop_running_child();
                    self.wanted = None;
                    // 기한을 넘긴 쪽은 이미 떠났다 — 받을 곳이 없어도 정지는 끝났다.
                    let _ = stopped.send(());
                }
                Some(CaptureSupervisorEvent::FirstFrame { run }) => {
                    if let (CapturePhase::Running { child, first_frame_deadline, stand_in }, Some(wanted)) = (&mut self.phase, &mut self.wanted) {
                        if child.run == run {
                            *first_frame_deadline = None;
                            // 대역의 프레임은 openh264 를 채택하지 않는다 — 데스크톱이 돌아온 뒤 openh264 의 첫 실패가 채택 단계로 세지게 둔다
                            if !*stand_in {
                                wanted.fallback.on_first_frame();
                            }
                            wanted.desktop_retry_ms = None;
                        }
                    }
                }
                Some(CaptureSupervisorEvent::OutputEnded { run }) => {
                    // 이미 거둔 실행이 남긴 이벤트는 흘려보낸다.
                    if matches!(&self.phase, CapturePhase::Running { child, .. } if child.run == run) {
                        self.finish_failed_run(Duration::from_millis(CAPTURE_EXIT_GRACE_MS), EncoderFallback::on_capture_exited, CaptureRunEnd::Exited);
                    }
                }
                None => match &self.phase {
                    // 종료 코드를 기다리지 않고 기한에 죽인다 — 인코더를 못 열고도 끝나지 않는 ffmpeg 가 있다(M0 V2: amf).
                    CapturePhase::Running { .. } => self.finish_failed_run(Duration::ZERO, EncoderFallback::on_first_frame_timeout, CaptureRunEnd::FirstFrameTimeout),
                    CapturePhase::WaitingToRetry { .. } => self.retry_once_the_desktop_is_back(),
                    CapturePhase::Idle => {}
                },
            }
        }
    }

    /// 돌던 자식을 거두고 `CaptureExited` 를 보낸다. 재시도 대기 중이었으면 그 대기도 버린다.
    fn stop_running_child(&mut self) {
        if let CapturePhase::Running { child, .. } = std::mem::replace(&mut self.phase, CapturePhase::Idle) {
            self.drop_screen_requests();
            let code = child.reap(Duration::ZERO);
            self.net.send_message(&AgentToNetMessage::CaptureExited { code });
        }
    }

    fn finish_failed_run(&mut self, exit_grace: Duration, failure: fn(&mut EncoderFallback) -> EncoderFallbackStep, ended: CaptureRunEnd) {
        let CapturePhase::Running { child, first_frame_deadline, stand_in } = std::mem::replace(&mut self.phase, CapturePhase::Idle) else { return };
        self.drop_screen_requests();
        // `--logon-child` 에는 "이 사용자로 띄우기"가 없다(그 사용자가 SYSTEM 이다) — 인코더 탓 규칙을 그대로 탄다
        let ended_without_a_frame = first_frame_deadline.is_some();
        let relayed_without_a_frame = child.is_relayed() && ended_without_a_frame && !logon_child_captures_directly();
        let code = child.reap(exit_grace);
        self.net.send_message(&AgentToNetMessage::CaptureExited { code });
        let Some(wanted) = &mut self.wanted else { return };
        // 화면 보호기 · UAC 동안 캡쳐는 인코더와 상관없이 바로 끝난다. 이것을 실패로 세면 하드웨어 → 소프트웨어로 내려가고 끝내 세션을
        // 끊는다(2026-11-30 ffmpeg 실측) — 후보를 그대로 두고 데스크톱이 돌아오기를 기다린다. `--capture` 자식은 원본 탓인 끝을 종료
        // 코드로 직접 말한다(접근 거부 · 모드 변경) — 입력 데스크톱을 다시 재기 전에 끝나도 같은 취급이다.
        let desktop_is_elsewhere = (self.desktop_is_elsewhere)();
        let verdict = judge_failed_capture_run(code, desktop_is_elsewhere, relayed_without_a_frame, stand_in);
        if verdict == FailedCaptureRunVerdict::WaitForTheScreen {
            if wanted.desktop_retry_ms.is_none() {
                agent_log!(
                    "capture stopped (exit code {code:?}) because the screen is not available (screen saver, UAC, lock or a mode change); retrying the same encoder until it returns"
                );
            }
            let delay_ms = next_desktop_retry_ms(wanted.desktop_retry_ms, relay_capture_is_available());
            wanted.desktop_retry_ms = Some(delay_ms);
            self.phase = CapturePhase::WaitingToRetry { until: Instant::now() + Duration::from_millis(delay_ms) };
            return;
        }
        wanted.desktop_retry_ms = None;
        if let FailedCaptureRunVerdict::StandInEnded { stand_in_unusable } = verdict {
            // 곧바로 다시 띄워도 대역이 되풀이되지 않는다: 데스크톱이 딴 데 있으면 여기 온 것은 인코더 탓뿐이라 대역을 접었고, 돌아왔으면 대역을 고르지 않는다
            wanted.stand_in_unusable |= stand_in_unusable;
            agent_log!(
                "the security-screen stand-in ended (exit code {code:?}); not counted against the current encoder{}",
                if stand_in_unusable { ", and this capture uses no stand-in again (its encoder failed)" } else { "" }
            );
            return self.launch_current_candidate();
        }
        if desktop_is_elsewhere {
            agent_log!("capture ended (exit code {code:?}) while the input desktop is not the user's, but the exit code says the encoder failed; counting it against the encoder");
        }
        if verdict == FailedCaptureRunVerdict::StartAsThisUserOnce {
            // 화면 탓이 아닌데 SYSTEM 캡쳐가 한 장도 못 냈다 — 이 PC 에서는 SYSTEM 이 복제 · 인코딩을 못 하는 것일 수 있다(부록 D-7 의 가정).
            // 인코더 탓으로 세면 하드웨어 인코더를 버리거나 세션을 끊는다 — 세지 않고 다음 한 번은 이 사용자로 띄운다.
            agent_log!("the SYSTEM capture child ended (exit code {code:?}) without a frame for a reason other than the screen; the next try starts the capture child as this user");
            self.relay_choice.skip_once = true;
            return self.launch_current_candidate();
        }
        // 유휴로 화면이 꺼진 로그온 화면에서는 복제가 한 장도 못 내고(종료 코드도 원본 탓을 말하지 않는다) 후보를 다 태워 약 14초 뒤 세션이
        // captureFailed 로 끝났다(0.95.7 VM 실기, 세 번 모두). 세기 전에 한 번 더 깨우고 같은 후보로 다시 띄운다.
        // 원본을 연 뒤에 인코더를 못 연 끝 · 인자나 빌드가 받지 않는 후보는 깨워도 같다 — 깨우기를 쓰지 않고 바로 센다.
        let candidate = wanted.fallback.candidate();
        let wake_may_help = ended_without_a_frame && !capture_exit_is_not_about_the_screen(code) && wanted.display_woken_for_candidate != Some(candidate);
        if let Some(wake) = self.wake_display.filter(|_| wake_may_help) {
            wanted.display_woken_for_candidate = Some(candidate);
            agent_log!("capture ended (exit code {code:?}) without a frame; waking the display once and retrying the same encoder before counting it as a failure");
            wake();
            self.phase = CapturePhase::WaitingToRetry { until: Instant::now() + Duration::from_millis(CAPTURE_DISPLAY_WAKE_RETRY_MS) };
            return;
        }
        let step = failure(&mut wanted.fallback);
        let encoder_name = |index: usize| wanted.request.candidates.get(index).map_or("-", |spec| spec.encoder_name);
        let next_encoder = match step {
            EncoderFallbackStep::NextCandidate { candidate } => Some(encoder_name(candidate)),
            _ => None,
        };
        agent_log!("{}", capture_run_failure_line(encoder_name(candidate), code, ended, step, wanted.fallback.consecutive_failures(), next_encoder));
        match step {
            EncoderFallbackStep::Retry { delay_ms } => self.phase = CapturePhase::WaitingToRetry { until: Instant::now() + Duration::from_millis(delay_ms) },
            EncoderFallbackStep::NextCandidate { candidate } => {
                let detail = wanted.request.candidates.get(candidate).map(|spec| spec.encoder_name.to_string());
                self.net.send_message(&AgentToNetMessage::Notice(RemoteHostNotice { kind: RemoteHostNoticeKind::EncoderFallback, detail }));
                self.launch_current_candidate();
            }
            EncoderFallbackStep::EndSession => self.give_up("the last encoder candidate kept failing"),
        }
    }

    /// 데스크톱을 기다리던 중이면 먼저 잰다 — 아직 딴 데 있으면 띄워 봐야 곧바로 끝난다. 판 2 중계가 붙어 있으면 재지 않고 띄운다:
    /// 중계는 SYSTEM 캡쳐를 지금의 입력 데스크톱(UAC · 잠금 화면)에 띄운다(부록 D-7).
    fn retry_once_the_desktop_is_back(&mut self) {
        let waiting_for_desktop = self.wanted.as_ref().is_some_and(|wanted| wanted.desktop_retry_ms.is_some());
        if waiting_for_desktop && !relay_capture_is_available() && (self.desktop_is_elsewhere)() {
            self.phase = CapturePhase::WaitingToRetry { until: Instant::now() + Duration::from_millis(CAPTURE_DESKTOP_RETRY_MS) };
            return;
        }
        self.launch_current_candidate();
    }

    fn drop_screen_requests(&self) {
        *self.screen_requests.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    fn give_up(&mut self, why: &str) {
        if let Some(wanted) = self.wanted.take() {
            agent_log!("capture gave up: {why}");
            (self.on_gave_up)(wanted.request_id);
        }
    }

    fn launch_current_candidate(&mut self) {
        let Some(wanted) = &self.wanted else { return };
        let Some(spec) = wanted.request.candidates.get(wanted.fallback.candidate()) else {
            return self.give_up("no encoder candidate is left");
        };
        let run = self.next_run;
        self.next_run += 1;
        let mut stand_in = false;
        let spawned = match &wanted.request.program {
            // `--logon-child`: 이 SYSTEM 프로세스가 판정한 입력 데스크톱에 직접 띄운다. 띄우지 않으면(Winlogon 한정 규칙의 보류 · 실패) 이 사용자로
            // 띄우는 길로 가지 않는다 — 그것은 사용자 데스크톱(winsta0\default)을 잡는다. 잠시 뒤 다시 본다
            #[cfg(windows)]
            Some(_) if logon_child_captures_directly() => match crate::logon_child_windows::start_logon_capture_child(&spec.args) {
                Ok(crate::input_relay_windows::RelayedCaptureChild { process, stdout, stderr, stdin }) => {
                    self.relay_choice.failing = false;
                    agent_log!("capture child spawned pid={} encoder={} (SYSTEM on the input desktop, logon child)", process.id(), spec.encoder_name);
                    log_system_capture_child_stderr(stderr);
                    let screen_requests = stdin.map(|stdin| Box::new(stdin) as Box<dyn Write + Send>);
                    RunningCaptureChild::watch(CaptureChildProcess::Relayed(process), Some(stdout), screen_requests, run, self.net.clone(), self.events.clone())
                        .map_err(|error| format!("the SYSTEM capture child's output is not read: {error}"))
                }
                Err(problem) => {
                    if !self.relay_choice.failing {
                        agent_log!("capture is not started for now: {problem}; checking again every {LOGON_CAPTURE_RECHECK_MS} ms");
                    }
                    self.relay_choice.failing = true;
                    self.phase = CapturePhase::WaitingToRetry { until: Instant::now() + Duration::from_millis(LOGON_CAPTURE_RECHECK_MS) };
                    return;
                }
            },
            Some(program) => {
                let names: Vec<&str> = wanted.request.candidates.iter().map(|spec| spec.encoder_name).collect();
                let relay_available = !self.relay_choice.disabled && relay_capture_is_available();
                let stand_in_index = security_screen_stand_in(&names, wanted.fallback.candidate(), relay_available, (self.desktop_is_elsewhere)(), wanted.stand_in_unusable);
                // 대역을 중계가 띄우지 못하면 대역을 이 사용자로 띄우지 않는다 — 지금 후보(openh264)로 간다
                let relayed = match stand_in_index.map(|index| &wanted.request.candidates[index]) {
                    Some(stand_in_spec) => {
                        agent_log!("the input desktop is a security screen and {} does not run as SYSTEM; trying {} through the elevated input relay for this run", spec.encoder_name, stand_in_spec.encoder_name);
                        let relayed = self.relay_choice.start(stand_in_spec, run, &self.net, &self.events);
                        stand_in = relayed.is_some();
                        relayed
                    }
                    None => self.relay_choice.start(spec, run, &self.net, &self.events),
                };
                match relayed {
                    Some(relayed) => Ok(relayed),
                    None => {
                        #[cfg(feature = "remote-fault-injection")]
                        let program = &crate::capture_fault_injection::capture_program_for_fault(program, spec.encoder_name, (spec.encoder_name == "gsc").then(crate::capture_fault_injection::capture_fault_from_env).flatten());
                        RunningCaptureChild::spawn(program, spec, run, self.net.clone(), self.events.clone()).map_err(|error| format!("the capture child {} did not start: {error}", program.display()))
                    }
                }
            }
            None => Err("this agent's own path could not be read at startup, so it cannot start its capture child".to_string()),
        };
        match spawned {
            Ok(mut child) => {
                *self.screen_requests.lock().unwrap_or_else(|e| e.into_inner()) = child.screen_requests.take();
                let first_frame_deadline = Some(Instant::now() + self.first_frame_timeout);
                self.phase = CapturePhase::Running { child, first_frame_deadline, stand_in };
            }
            Err(problem) => {
                // 도우미 자신을 못 띄우는 것은 다시 해도 같고 인코더 탓도 아니다 — 재시도 · 다음 후보 없이 포기한다(세션은 captureFailed).
                self.net.send_message(&AgentToNetMessage::CaptureExited { code: None });
                self.phase = CapturePhase::Idle;
                self.give_up(&problem);
            }
        }
    }
}

/// 실행이 어떻게 끝났나 — 감독의 판정 줄에 적는다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CaptureRunEnd {
    Exited,
    /// 첫 장이 `ENCODER_FIRST_FRAME_TIMEOUT_MS` 안에 안 와 감독이 죽였다.
    FirstFrameTimeout,
}

/// 인코더 탓으로 센 끝 하나와 감독의 다음 걸음 — 로그 한 줄. 화면 코덱 자식이면 `[screen-codec] host` 꼬리표를 붙인다: 뷰어의 사건 줄과
/// 같이 grep 해 "gsc 가 몇 번 죽었고 H.264 로 몇 번 내려갔나"를 센다(`then=next-candidate encoder=…` 가 내려간 것이다).
fn capture_run_failure_line(encoder: &str, code: Option<i32>, ended: CaptureRunEnd, step: EncoderFallbackStep, failures_in_a_row: u32, next_encoder: Option<&str>) -> String {
    let tag = if encoder == crate::native_capture::NativeCaptureEncoder::ScreenCodec.name() { "[screen-codec] host " } else { "" };
    let ended = match ended {
        CaptureRunEnd::Exited => "exited",
        CaptureRunEnd::FirstFrameTimeout => "first-frame-timeout",
    };
    let code = code.map_or_else(|| "none".to_owned(), |code| code.to_string());
    let then = match step {
        EncoderFallbackStep::Retry { delay_ms } => format!("retry-same delay-ms={delay_ms} failures-in-a-row={failures_in_a_row}"),
        EncoderFallbackStep::NextCandidate { .. } => format!("next-candidate encoder={}", next_encoder.unwrap_or("-")),
        EncoderFallbackStep::EndSession => "end-session".to_owned(),
    };
    format!("{tag}capture-failed encoder={encoder} ended={ended} exit={code} then={then}")
}

/// 캡쳐 자식 하나 — 이 도우미가 띄운 것이거나, 권한 입력 중계가 지금의 입력 데스크톱에 SYSTEM 으로 띄운 것(부록 D-7).
enum CaptureChildProcess {
    Local(Child),
    #[cfg(windows)]
    Relayed(crate::input_relay_windows::RelayedCaptureProcess),
}

impl CaptureChildProcess {
    fn id(&self) -> u32 {
        match self {
            Self::Local(child) => child.id(),
            #[cfg(windows)]
            Self::Relayed(process) => process.id(),
        }
    }

    /// Ok(Some(code)) = 끝났다. code 가 None 이면 신호로 끝났다(Unix).
    fn try_wait(&mut self) -> io::Result<Option<Option<i32>>> {
        match self {
            Self::Local(child) => child.try_wait().map(|status| status.map(|status| status.code())),
            #[cfg(windows)]
            Self::Relayed(process) => process.try_exit_code().map(|code| code.map(Some)),
        }
    }

    fn kill(&mut self) -> io::Result<()> {
        match self {
            Self::Local(child) => child.kill(),
            #[cfg(windows)]
            Self::Relayed(process) => process.kill(),
        }
    }

    fn wait(&mut self) -> io::Result<()> {
        match self {
            Self::Local(child) => child.wait().map(drop),
            #[cfg(windows)]
            Self::Relayed(process) => process.wait(),
        }
    }
}

struct RunningCaptureChild {
    run: u64,
    child: CaptureChildProcess,
    output_pump: Option<JoinHandle<()>>,
    /// gsc 자식의 stdin — 감독 루프가 띄운 직후 꺼내 `CaptureSupervisor` 와 나눠 쥔다.
    screen_requests: Option<Box<dyn Write + Send>>,
}

impl RunningCaptureChild {
    fn spawn(program: &Path, spec: &CaptureChildSpec, run: u64, net: NetFrameWriter, events: mpsc::Sender<CaptureSupervisorEvent>) -> io::Result<Self> {
        #[cfg(not(target_os = "linux"))]
        let mut child = capture_child_command(program, &spec.args).spawn()?;
        #[cfg(target_os = "linux")]
        let mut child = match &spec.source_fd {
            None => capture_child_command(program, &spec.args).spawn()?,
            Some(open_source) => {
                use std::os::fd::AsRawFd;
                let source = open_source().map_err(|problem| io::Error::other(format!("the capture source connection could not be opened: {problem}")))?;
                let raw_source = source.as_raw_fd();
                let mut command = capture_child_command(program, &spec.args);
                command.args(["--source-fd".to_string(), raw_source.to_string()]);
                inherit_fd_in_child(&mut command, raw_source);
                // 부모 쪽 사본은 띄운 직후 놓는다(이 블록 끝) — 자식이 끝나면 연결이 닫혀야 한다.
                command.spawn()?
            }
        };
        agent_log!("capture child spawned pid={} encoder={}", child.id(), spec.encoder_name);
        #[cfg(test)]
        LAST_SPAWNED_CAPTURE_CHILD_PID.store(child.id(), std::sync::atomic::Ordering::SeqCst);
        let stdout = child.stdout.take();
        let screen_requests = child.stdin.take().map(|stdin| Box::new(stdin) as Box<dyn Write + Send>);
        Self::watch(CaptureChildProcess::Local(child), stdout, screen_requests, run, net, events)
    }

    /// 자식의 출력을 net 으로 옮기기 시작한다. 실패해도 drop 이 자식을 거둔다.
    fn watch(
        child: CaptureChildProcess,
        stdout: Option<impl Read + Send + 'static>,
        screen_requests: Option<Box<dyn Write + Send>>,
        run: u64,
        net: NetFrameWriter,
        events: mpsc::Sender<CaptureSupervisorEvent>,
    ) -> io::Result<Self> {
        let mut running = Self { run, child, output_pump: None, screen_requests };
        let stdout = stdout.ok_or_else(|| io::Error::other("the capture child has no stdout pipe"))?;
        let pump = std::thread::Builder::new().name("gpv-capture-output".into()).spawn(move || pump_capture_output(stdout, run, &net, &events))?;
        running.output_pump = Some(pump);
        Ok(running)
    }

    fn is_relayed(&self) -> bool {
        match self.child {
            CaptureChildProcess::Local(_) => false,
            #[cfg(windows)]
            CaptureChildProcess::Relayed(_) => true,
        }
    }

    /// 자식을 거두고 출력 읽기 스레드를 합류시킨다 — 돌아온 뒤에는 이 실행의 Video 프레임이 더 나가지 않는다.
    /// `exit_grace` 동안은 스스로 끝나기를 기다린다(종료 코드를 받으려고). 돌려주는 값은 스스로 끝났을 때의 코드다.
    fn reap(mut self, exit_grace: Duration) -> Option<i32> {
        let give_up_at = Instant::now() + exit_grace;
        let exited_by_itself = loop {
            match self.child.try_wait() {
                Ok(Some(code)) => break Some(code),
                Ok(None) if Instant::now() < give_up_at => std::thread::sleep(Duration::from_millis(10)),
                Ok(None) => break None,
                Err(error) => {
                    agent_log!("capture child {} could not be polled: {error}", self.child.id());
                    break None;
                }
            }
        };
        self.kill_and_wait();
        if let Some(pump) = self.output_pump.take() {
            if pump.join().is_err() {
                agent_log!("the capture output thread panicked");
            }
        }
        exited_by_itself.flatten()
    }

    /// 이미 끝난 자식에는 둘 다 아무 일도 하지 않는다.
    fn kill_and_wait(&mut self) {
        #[cfg(target_os = "macos")]
        {
            let CaptureChildProcess::Local(child) = &mut self.child;
            ask_capture_child_to_finish(child, MACOS_CAPTURE_STOP_GRACE);
        }
        if let Err(error) = self.child.kill() {
            agent_log!("capture child {} was not killed: {error}", self.child.id());
        }
        if let Err(error) = self.child.wait() {
            agent_log!("capture child {} was not reaped: {error}", self.child.id());
        }
    }
}

/// 긁던 한 장(약 30ms, 바쁘면 100ms 안팎)과 프레임 사이의 쉼(15fps 에서 67ms)을 넉넉히 덮는다. 넘기면 그냥 죽인다.
#[cfg(target_os = "macos")]
const MACOS_CAPTURE_STOP_GRACE: Duration = Duration::from_millis(700);

/// 캡쳐 자식에 SIGTERM 을 보내고 스스로 끝나기를 기다린다 — 긁는 도중에 죽이면 macOS 가 화면 기록 허용 창을 또 띄운다
/// (`capture_macos::finish_the_grab_before_stopping`).
#[cfg(target_os = "macos")]
fn ask_capture_child_to_finish(child: &mut Child, grace: Duration) {
    // 이미 거둔 자식의 번호는 남의 것일 수 있다 — 아직 우리 자식일 때만 보낸다.
    if !matches!(child.try_wait(), Ok(None)) {
        return;
    }
    // SAFETY: 아직 거두지 않은 우리 자식의 번호다.
    unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGTERM) };
    let give_up_at = Instant::now() + grace;
    while matches!(child.try_wait(), Ok(None)) && Instant::now() < give_up_at {
        std::thread::sleep(Duration::from_millis(5));
    }
}

impl Drop for RunningCaptureChild {
    // std 의 Child 는 drop 에서 죽이지 않는다 — 감독 스레드가 패닉으로 풀려도 자식을 남기지 않는다.
    fn drop(&mut self) {
        self.kill_and_wait();
    }
}

pub(crate) fn capture_child_command(program: &Path, args: &[String]) -> Command {
    let mut command = Command::new(program);
    // stderr 는 물려준다 — 인코더가 왜 안 열렸는지(드라이버 DLL 없음 등)가 도우미 로그에 남는다. 화면 내용은 stdout 으로만 간다.
    // stdin 은 gsc 자식만 받는다(뷰어의 장 요청) — H.264 자식에는 예전대로 아무것도 물려주지 않는다.
    let stdin = if crate::native_capture::capture_args_take_screen_requests(args) { Stdio::piped() } else { Stdio::null() };
    command.args(args).stdin(stdin).stdout(Stdio::piped()).stderr(Stdio::inherit());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(target_os = "linux")]
    kill_child_when_spawning_thread_dies(&mut command);
    // macOS 에는 부모와 같이 죽게 하는 수단이 없다. 도우미가 강제로 죽으면 캡쳐 자식은 다음 프레임을 쓰다 깨진
    // 파이프로 끝난다 — 화면이 멈춰 있으면 그때까지 남는다(§11.4).
    command
}

/// 도우미가 강제로 죽어도 캡쳐 자식이 남지 않게 한다(§11.4). 신호는 자식을 만든 **스레드**가 끝날 때 온다 —
/// 그래서 감독 스레드에서만 스폰한다.
#[cfg(target_os = "linux")]
pub(crate) fn kill_child_when_spawning_thread_dies(command: &mut Command) {
    use std::os::unix::process::CommandExt;
    let agent_pid = std::process::id() as libc::pid_t;
    // fork 와 exec 사이에서 도는 코드다 — async-signal-safe 한 호출만 쓰고 할당하지 않는다.
    unsafe {
        command.pre_exec(move || {
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL as libc::c_ulong) != 0 {
                return Err(io::Error::last_os_error());
            }
            // prctl 을 걸기 전에 도우미가 이미 죽었으면 신호는 오지 않는다 — 부모가 바뀌었는지 다시 본다.
            if libc::getppid() != agent_pid {
                return Err(io::Error::from_raw_os_error(libc::ESRCH));
            }
            Ok(())
        });
    }
}

/// 그 번호의 fd 를 자식이 물려받게 한다. FD_CLOEXEC 는 자식 안에서만 내린다 — 부모에서 내리면 그사이 다른 스레드가 띄우는
/// 프로세스(클립보드 등)까지 PipeWire 연결을 물려받는다.
#[cfg(target_os = "linux")]
fn inherit_fd_in_child(command: &mut Command, fd: std::os::fd::RawFd) {
    use std::os::unix::process::CommandExt;
    // fork 와 exec 사이에서 도는 코드다 — async-signal-safe 한 호출만 쓴다.
    unsafe {
        command.pre_exec(move || {
            if libc::fcntl(fd, libc::F_SETFD, 0) != 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
}

/// 테스트가 "살아 있을 때 받아 둔 PID"로 캡쳐 자식을 잰다 — 감독 스레드 밖에서는 자식을 볼 길이 없다.
#[cfg(test)]
pub(crate) static LAST_SPAWNED_CAPTURE_CHILD_PID: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// 이 프로세스가 들어간 잡(null = 들어가지 못했다). 닫지 않는다 — 이 프로세스가 (강제로든) 끝나며 마지막 핸들이 닫히는 순간이
/// "잡이 닫힘"이다. 읽는 곳은 테스트뿐이다(캡쳐 자식이 정말 이 잡 안에 있는가).
#[cfg(windows)]
static AGENT_LIFETIME_JOB: std::sync::atomic::AtomicPtr<std::ffi::c_void> = std::sync::atomic::AtomicPtr::new(std::ptr::null_mut());

/// 도우미가 강제로 죽어도 캡쳐 자식이 남지 않게 한다(§11.4 — M0 V7: 잡이 없으면 정지 화면에서 13초 넘게 남았다).
/// 자식마다 넣지 않고 **도우미 자신을** 잡에 넣는다: 이후의 자식은 태어날 때부터 잡 안이라, 스폰과 배정 사이에
/// 도우미가 죽어 자식이 잡 밖에 남는 틈이 없다. 캡쳐 자식을 띄우는 길은 이 스레드 하나뿐이라 실제 화면 캡쳐도 같은 잡 안이다.
#[cfg(windows)]
fn bind_child_processes_to_agent_lifetime() {
    static BOUND: std::sync::Once = std::sync::Once::new();
    BOUND.call_once(|| match join_kill_on_close_job() {
        Ok(job) => AGENT_LIFETIME_JOB.store(job, std::sync::atomic::Ordering::SeqCst),
        Err(error) => agent_log!("capture children are not bound to this process's lifetime (job object): {error}"),
    });
}

#[cfg(windows)]
fn join_kill_on_close_job() -> io::Result<windows_sys::Win32::Foundation::HANDLE> {
    use std::os::windows::io::{AsRawHandle, IntoRawHandle};
    use windows_sys::Win32::System::JobObjects::AssignProcessToJobObject;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    let job = create_kill_on_close_job()?;
    if unsafe { AssignProcessToJobObject(job.as_raw_handle(), GetCurrentProcess()) } == 0 {
        // 이 프로세스가 잡에 들어가지 못했으므로 닫아도(job 이 내려가며) 아무도 죽지 않는다.
        return Err(io::Error::last_os_error());
    }
    Ok(job.into_raw_handle())
}

/// 마지막 핸들이 닫히면 안의 프로세스를 전부 죽이는 잡. 권한 입력 중계도 자기가 띄운 SYSTEM 캡쳐 자식을 여기에 넣는다(부록 D-7).
#[cfg(windows)]
pub(crate) fn create_kill_on_close_job() -> io::Result<std::os::windows::io::OwnedHandle> {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::System::JobObjects::{
        CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };

    let job = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
    if job.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: 방금 만든 핸들 — 이제 OwnedHandle 이 닫는다.
    let job = unsafe { OwnedHandle::from_raw_handle(job) };
    let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    let limits_len = std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32;
    if unsafe { SetInformationJobObject(job.as_raw_handle(), JobObjectExtendedLimitInformation, std::ptr::addr_of!(limits).cast(), limits_len) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(job)
}

/// SYSTEM 캡쳐 자식의 stderr(사유 줄)를 도우미 로그로 옮긴다 — 이 도우미가 띄운 자식은 stderr 를 물려받아 같은 곳에 쓴다. 보안 데스크톱에서
/// 왜 끝났는지가 로그에 남아야 실기에서 원인을 본다. 스레드는 자식이 끝나 파이프가 닫히면 끝난다.
#[cfg(windows)]
fn log_system_capture_child_stderr(stderr: std::fs::File) {
    let spawned = std::thread::Builder::new().name("gpv-capture-system-log".into()).spawn(move || {
        use std::io::BufRead;
        for line in io::BufReader::new(stderr).split(b'\n') {
            match line {
                Ok(line) => agent_log!("capture (SYSTEM): {}", String::from_utf8_lossy(&line).trim_end()),
                Err(error) => {
                    agent_log!("reading the SYSTEM capture child's log failed: {error}");
                    break;
                }
            }
        }
    });
    if let Err(error) = spawned {
        // 읽는 쪽이 없으면 파이프가 닫혀 자식의 로그 쓰기는 실패할 뿐이다(자식은 로그 쓰기 실패를 버린다).
        agent_log!("the SYSTEM capture child's log is not read: its thread did not start: {error}");
    }
}

fn pump_capture_output(mut stdout: impl Read, run: u64, net: &NetFrameWriter, events: &mpsc::Sender<CaptureSupervisorEvent>) {
    // 첫 프레임을 볼 때까지만 FLV 를 들여다본다 — 그 뒤로는 바이트를 옮기기만 한다(가르는 것은 net 이다).
    let mut awaiting_first_frame = Some(FlvVideoParser::new());
    let mut chunk = vec![0u8; CAPTURE_OUTPUT_CHUNK_BYTES];
    loop {
        let len = match stdout.read(&mut chunk) {
            Ok(0) => break,
            Ok(len) => len,
            Err(error) => {
                agent_log!("reading the capture child's output failed: {error}");
                break;
            }
        };
        if let Err(error) = net.send_video(&chunk[..len]) {
            agent_log!("capture output was not written to net: {error}");
            break;
        }
        if let Some(parser) = &mut awaiting_first_frame {
            match flv_first_frame_arrived(parser, &chunk[..len]) {
                Ok(false) => {}
                Ok(true) => {
                    awaiting_first_frame = None;
                    // 감독 스레드는 프로세스와 같이 산다 — 받는 쪽이 없을 수 없다.
                    let _ = events.send(CaptureSupervisorEvent::FirstFrame { run });
                }
                Err(error) => {
                    // 첫 프레임 기한이 이 실행을 거둔다.
                    agent_log!("capture output is not FLV video: {error}");
                    awaiting_first_frame = None;
                }
            }
        }
    }
    // 위와 같다 — 감독 스레드는 프로세스와 같이 산다.
    let _ = events.send(CaptureSupervisorEvent::OutputEnded { run });
}

/// avcC 만으로는 아니다 — 인코더가 실제로 한 장을 냈는가가 채택 기준이다(§6.1).
fn flv_first_frame_arrived(parser: &mut FlvVideoParser, chunk: &[u8]) -> Result<bool, FlvError> {
    parser.feed(chunk);
    while let Some(item) = parser.next_item()? {
        if matches!(item, FlvVideoItem::Frame { .. }) {
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{memory_net_writer, written_net_frames, WrittenNetFrame};

    fn exited_frames(written: &[WrittenNetFrame]) -> Vec<&AgentToNetMessage> {
        written.iter().filter_map(|frame| if let WrittenNetFrame::Message(message) = frame { Some(message) } else { None }).collect()
    }

    /// 시험용 자식(이 테스트 바이너리)은 프레임 없이 스스로 끝난다. 부하 중에는 그것이 뜨고 끝나는 데만 1.8~3.0초가 걸려(2026-12-10 실측 —
    /// 평소 0.16초) 첫 프레임 기한(2초)에 죽고 다른 갈래를 탔다. 기한은 이 시험들이 재는 것이 아니다.
    const STAND_IN_FIRST_FRAME_TIMEOUT: Duration = Duration::from_secs(60);
    /// 고정 시간 뒤에 세지 않고 이만큼까지 기다린다 — 같은 날 고정 sleep 뒤에 센 시험 다섯이 부하 중에 한꺼번에 빨갰다.
    const STAND_IN_WAIT_LIMIT: Duration = Duration::from_secs(60);

    fn supervisor_for_stand_ins(net: NetFrameWriter, desktop_is_elsewhere: fn() -> bool, wake_display: Option<fn()>, on_gave_up: impl Fn(u64) + Send + 'static) -> CaptureSupervisor {
        CaptureSupervisor::spawn_thread_with(net, desktop_is_elsewhere, wake_display, STAND_IN_FIRST_FRAME_TIMEOUT, on_gave_up).unwrap()
    }

    /// net 으로 나간 메시지가 `done` 을 채울 때까지 기다린다.
    fn wait_for_messages(written: &std::sync::Mutex<Vec<u8>>, what: &str, done: impl Fn(&[&AgentToNetMessage]) -> bool) {
        let give_up_at = Instant::now() + STAND_IN_WAIT_LIMIT;
        loop {
            let frames = written_net_frames(written);
            let messages = exited_frames(&frames);
            if done(&messages) {
                return;
            }
            assert!(Instant::now() < give_up_at, "{what} did not happen within {STAND_IN_WAIT_LIMIT:?}: {messages:?}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// 긁는 도중에 죽이지 않는다: 하던 일을 마친 자식은 스스로 끝나고, 듣지 않는 자식은 기한 뒤에 그냥 돌려준다(부르는 쪽이 죽인다).
    #[cfg(target_os = "macos")]
    #[test]
    fn a_macos_capture_child_is_asked_to_finish_before_it_is_killed() {
        let shell = |script: &str| {
            let mut child = Command::new("/bin/sh").args(["-c", script]).stdout(Stdio::piped()).spawn().unwrap();
            // 덫을 건 뒤에 신호를 보낸다
            let mut ready = [0u8; 1];
            child.stdout.as_mut().unwrap().read_exact(&mut ready).unwrap();
            child
        };
        let mut finishing = shell("trap 'sleep 0.1; exit 7' TERM; echo r; while :; do sleep 0.02; done");
        ask_capture_child_to_finish(&mut finishing, Duration::from_secs(5));
        assert_eq!(finishing.try_wait().unwrap().and_then(|status| status.code()), Some(7));

        let mut deaf = shell("trap '' TERM; echo r; while :; do sleep 0.02; done");
        let asked_at = Instant::now();
        ask_capture_child_to_finish(&mut deaf, Duration::from_millis(200));
        assert!(asked_at.elapsed() >= Duration::from_millis(200));
        assert!(deaf.try_wait().unwrap().is_none());
        deaf.kill().unwrap();
        deaf.wait().unwrap();
    }

    #[test]
    fn a_capture_child_that_keeps_exiting_falls_back_then_gives_up() {
        let (net, written) = memory_net_writer();
        let (gave_up, wait_gave_up) = mpsc::channel();
        let mut supervisor = supervisor_for_stand_ins(net, || false, None, move |request_id| gave_up.send(request_id).expect("the test is still waiting"));
        // 이 테스트 바이너리 자신을 캡쳐 자식으로 쓴다: 모르는 옵션이라 프레임을 한 장도 못 내고 곧바로 끝난다.
        let dying_child = std::env::current_exe().unwrap();
        let dying_spec = |encoder_name| CaptureChildSpec {
            encoder_name,
            args: vec!["--gpv-not-a-libtest-option".to_string()],
            #[cfg(target_os = "linux")]
            source_fd: None,
        };
        let started = Instant::now();
        let request_id = supervisor.start(CaptureRequest { program: Some(dying_child), candidates: vec![dying_spec("first"), dying_spec("second")] });

        assert_eq!(wait_gave_up.recv_timeout(STAND_IN_WAIT_LIMIT), Ok(request_id));
        // 둘째(마지막) 후보의 재시도 백오프 200 + 500 + 1000 + 2000ms 를 다 거쳤다
        assert!(started.elapsed() >= Duration::from_millis(3_700), "{:?}", started.elapsed());
        supervisor.stop_and_wait();

        let written = written_net_frames(&written);
        let messages = exited_frames(&written);
        // 첫 후보는 프레임을 낸 적이 없어 한 번에 넘어가고, 마지막 후보는 연속 5회에서 끝난다
        assert_eq!(messages.len(), 7, "{messages:?}");
        assert!(matches!(messages[0], AgentToNetMessage::CaptureExited { code: Some(code) } if *code != 0), "{messages:?}");
        assert_eq!(
            messages[1],
            &AgentToNetMessage::Notice(RemoteHostNotice { kind: RemoteHostNoticeKind::EncoderFallback, detail: Some("second".to_string()) })
        );
        assert!(messages[2..].iter().all(|message| matches!(message, AgentToNetMessage::CaptureExited { code: Some(_) })), "{messages:?}");
    }

    #[test]
    fn a_screen_codec_child_that_fails_falls_back_to_the_h264_candidates() {
        let (net, written) = memory_net_writer();
        let mut supervisor = supervisor_for_stand_ins(net, || false, None, |_| panic!("the H.264 candidate is still there"));
        let program = Some(std::env::current_exe().unwrap());
        let candidates = vec![stand_in_exiting_with("gsc", CAPTURE_EXIT_ENCODER_OPEN_FAILED), stand_in_exiting_with("openh264", 7)];
        supervisor.start(CaptureRequest { program, candidates });
        wait_for_messages(&written, "the fallback to openh264", |messages| messages.len() >= 2);
        supervisor.stop_and_wait();
        let written = written_net_frames(&written);
        let messages = exited_frames(&written);
        assert_eq!(messages[..2], [&exited_with(CAPTURE_EXIT_ENCODER_OPEN_FAILED), &fell_back_to("openh264")], "{messages:?}");
    }

    #[test]
    fn a_failed_capture_run_is_one_line_and_only_screen_codec_runs_carry_the_screen_codec_tag() {
        assert_eq!(
            capture_run_failure_line("gsc", Some(CAPTURE_EXIT_ENCODER_OPEN_FAILED), CaptureRunEnd::Exited, EncoderFallbackStep::NextCandidate { candidate: 1 }, 0, Some("mf-hw")),
            format!("[screen-codec] host capture-failed encoder=gsc ended=exited exit={CAPTURE_EXIT_ENCODER_OPEN_FAILED} then=next-candidate encoder=mf-hw")
        );
        assert_eq!(
            capture_run_failure_line("gsc", None, CaptureRunEnd::FirstFrameTimeout, EncoderFallbackStep::Retry { delay_ms: 500 }, 2, None),
            "[screen-codec] host capture-failed encoder=gsc ended=first-frame-timeout exit=none then=retry-same delay-ms=500 failures-in-a-row=2"
        );
        assert_eq!(
            capture_run_failure_line("mf-sw", Some(101), CaptureRunEnd::Exited, EncoderFallbackStep::EndSession, 5, None),
            "capture-failed encoder=mf-sw ended=exited exit=101 then=end-session"
        );
    }

    #[test]
    fn screen_requests_reach_the_gsc_childs_stdin_as_thirteen_byte_messages_until_a_write_fails() {
        struct Ended;
        impl Write for Ended {
            fn write(&mut self, _: &[u8]) -> io::Result<usize> {
                Err(io::ErrorKind::BrokenPipe.into())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let (net, _) = memory_net_writer();
        let supervisor = supervisor_for_stand_ins(net, || false, None, |_| {});
        // gsc 자식이 없으면(H.264 · 자식 없음) 버린다
        supervisor.request_screen_frames(1, 3, 0);
        let recorded = supervisor.record_screen_requests_for_test();
        supervisor.request_screen_frames(2, 0x0102_0304, 9);
        supervisor.reset_screen();
        assert_eq!(*recorded.lock().unwrap_or_else(|e| e.into_inner()), [1, 2, 0, 0, 0, 4, 3, 2, 1, 9, 0, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        // 끝나는 자식에 쓰지 못하면 더 쓰지 않는다
        *supervisor.screen_requests.lock().unwrap_or_else(|e| e.into_inner()) = Some(Box::new(Ended));
        supervisor.reset_screen();
        assert!(supervisor.screen_requests.lock().unwrap_or_else(|e| e.into_inner()).is_none());
        // H.264 자식은 stdin 을 받지 않는다 — gsc 인자만 파이프를 연다
        assert!(crate::native_capture::capture_args_take_screen_requests(&args_of("--capture --source dxgi:0:0 --encoder gsc --size 1366x767 --fps 60 --max-kbps 8000")));
        assert!(!crate::native_capture::capture_args_take_screen_requests(&args_of("--capture --source dxgi:0:0 --encoder mf-sw --size 1366x766 --fps 30 --max-kbps 8000")));
        assert!(!crate::native_capture::capture_args_take_screen_requests(&args_of("--encoder gsc")));
    }

    fn args_of(line: &str) -> Vec<String> {
        line.split(' ').map(str::to_string).collect()
    }

    fn fell_back_to(encoder_name: &str) -> AgentToNetMessage {
        AgentToNetMessage::Notice(RemoteHostNotice { kind: RemoteHostNoticeKind::EncoderFallback, detail: Some(encoder_name.to_string()) })
    }

    fn exited_with(code: i32) -> AgentToNetMessage {
        AgentToNetMessage::CaptureExited { code: Some(code) }
    }

    // 시험마다 제 셈을 둔다 — 깨우기는 붙잡을 것 없는 `fn()` 이다.
    static DISPLAY_WAKES_FOR_AMBIGUOUS_EXIT_TEST: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    static DISPLAY_WAKES_FOR_ENCODER_OPEN_FAILURE_TEST: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

    #[test]
    fn a_capture_without_a_frame_wakes_the_display_once_and_retries_before_falling_back() {
        use std::sync::atomic::Ordering;
        let (net, written) = memory_net_writer();
        let wake = || {
            DISPLAY_WAKES_FOR_AMBIGUOUS_EXIT_TEST.fetch_add(1, Ordering::SeqCst);
        };
        let mut supervisor = supervisor_for_stand_ins(net, || false, Some(wake), |_| {});
        let program = Some(std::env::current_exe().unwrap());
        supervisor.start(CaptureRequest { program, candidates: vec![stand_in_exiting_with("hardware", 7), stand_in_exiting_with("software", 7)] });
        // 후보마다: 깨우기 재시도(1초) 뒤 둘째 실행도 끝나면 그때 센다 — 하드웨어는 다음 후보로, 마지막 후보는 백오프 재시도로
        wait_for_messages(&written, "two runs of each candidate", |messages| messages.len() >= 5);
        supervisor.stop_and_wait();

        let written = written_net_frames(&written);
        let messages = exited_frames(&written);
        assert_eq!(messages[..5], [&exited_with(7), &exited_with(7), &fell_back_to("software"), &exited_with(7), &exited_with(7)], "{messages:?}");
        // 요청마다 한 번이던 때는 1 — 소프트웨어 후보에는 깨우기가 남지 않았다
        assert_eq!(DISPLAY_WAKES_FOR_AMBIGUOUS_EXIT_TEST.load(Ordering::SeqCst), 2, "{messages:?}");
    }

    /// GPU 없는 PC 의 순서 — 하드웨어 후보가 인코더를 못 열어 끝나면 깨우기를 쓰지 않고 다음 후보로 가고, 그 후보가 프레임 없이 끝날 때 쓴다.
    #[test]
    fn an_encoder_that_cannot_open_falls_back_without_waking_the_display() {
        use std::sync::atomic::Ordering;
        let (net, written) = memory_net_writer();
        let wake = || {
            DISPLAY_WAKES_FOR_ENCODER_OPEN_FAILURE_TEST.fetch_add(1, Ordering::SeqCst);
        };
        let mut supervisor = supervisor_for_stand_ins(net, || false, Some(wake), |_| {});
        let program = Some(std::env::current_exe().unwrap());
        let candidates = vec![stand_in_exiting_with("hardware", CAPTURE_EXIT_ENCODER_OPEN_FAILED), stand_in_exiting_with("software", 7)];
        supervisor.start(CaptureRequest { program, candidates });
        wait_for_messages(&written, "the software candidate's wake retry", |messages| messages.len() >= 4);
        supervisor.stop_and_wait();

        let written = written_net_frames(&written);
        let messages = exited_frames(&written);
        // 깨우기를 썼다면 하드웨어가 한 번 더 돌아 둘째가 24 였다
        assert_eq!(messages[..4], [&exited_with(CAPTURE_EXIT_ENCODER_OPEN_FAILED), &fell_back_to("software"), &exited_with(7), &exited_with(7)], "{messages:?}");
        assert_eq!(DISPLAY_WAKES_FOR_ENCODER_OPEN_FAILURE_TEST.load(Ordering::SeqCst), 1, "{messages:?}");
    }

    #[test]
    fn only_exits_that_a_dark_screen_cannot_cause_skip_the_wake() {
        for code in [CAPTURE_EXIT_ENCODER_OPEN_FAILED, CAPTURE_EXIT_NOT_IN_THIS_BUILD, CAPTURE_EXIT_BAD_ARGS] {
            assert!(capture_exit_is_not_about_the_screen(Some(code)), "{code}");
        }
        // 원본 열기 실패 · 인코딩 실패 · 기한에 죽음(None) · 모르는 코드는 화면 탓일 수 있다
        for code in [Some(crate::native_capture::CAPTURE_EXIT_SOURCE_OPEN_FAILED), Some(crate::native_capture::CAPTURE_EXIT_ENCODE_FAILED), None, Some(7)] {
            assert!(!capture_exit_is_not_about_the_screen(code), "{code:?}");
        }
    }

    #[test]
    fn a_capture_that_ends_while_the_desktop_is_elsewhere_keeps_its_encoder_and_waits() {
        let (net, written) = memory_net_writer();
        let mut supervisor = supervisor_for_stand_ins(net, || true, None, |_| panic!("a screen saver is not an encoder failure"));
        let dying_child = std::env::current_exe().unwrap();
        let dying_spec = |encoder_name| CaptureChildSpec {
            encoder_name,
            args: vec!["--gpv-not-a-libtest-option".to_string()],
            #[cfg(target_os = "linux")]
            source_fd: None,
        };
        supervisor.start(CaptureRequest { program: Some(dying_child), candidates: vec![dying_spec("first"), dying_spec("second")] });
        wait_for_messages(&written, "the first run's end", |messages| !messages.is_empty());
        // 실패로 셌다면 곧바로 둘째 후보를 띄웠고(알림), 옛 동작이면 1초 뒤 다시 띄웠다 — 돌던 자식은 정지가 거두며 메시지를 남긴다
        std::thread::sleep(Duration::from_millis(2_500));
        supervisor.stop_and_wait();

        let written = written_net_frames(&written);
        let messages = exited_frames(&written);
        // 첫 실행 하나뿐이다 — 데스크톱이 딴 데 있는 동안은 1초마다 재기만 하고 띄우지 않는다(옛 동작: 1초마다 띄워 4개 이상)
        assert_eq!(messages.len(), 1, "{messages:?}");
        assert!(matches!(messages[0], AgentToNetMessage::CaptureExited { code: Some(_) }), "{messages:?}");
    }

    /// 잠긴 GPU 없는 PC 의 순서(2026-12-11 VM) — 하드웨어 후보가 인코더를 못 열었다고 말하면 데스크톱이 딴 데 있어도 다음 후보로 간다.
    #[test]
    fn an_encoder_exit_while_the_desktop_is_elsewhere_falls_back_instead_of_waiting() {
        for code in [CAPTURE_EXIT_ENCODER_OPEN_FAILED, CAPTURE_EXIT_NOT_IN_THIS_BUILD, CAPTURE_EXIT_BAD_ARGS] {
            let (net, written) = memory_net_writer();
            let mut supervisor = supervisor_for_stand_ins(net, || true, None, |_| {});
            let program = Some(std::env::current_exe().unwrap());
            supervisor.start(CaptureRequest { program, candidates: vec![stand_in_exiting_with("hardware", code), stand_in_exiting_with("software", 7)] });
            // 옛 동작이면 하드웨어를 1초 뒤 다시 띄워 둘째도 같은 코드였다
            wait_for_messages(&written, "the end after the first run", |messages| messages.len() >= 2);
            supervisor.stop_and_wait();

            let written = written_net_frames(&written);
            let messages = exited_frames(&written);
            assert_eq!(messages[..2], [&exited_with(code), &fell_back_to("software")], "exit code {code}: {messages:?}");
        }
    }

    #[test]
    fn failed_capture_runs_are_judged_by_exit_code_and_desktop() {
        use FailedCaptureRunVerdict::*;
        let encoder_codes = [CAPTURE_EXIT_ENCODER_OPEN_FAILED, CAPTURE_EXIT_NOT_IN_THIS_BUILD, CAPTURE_EXIT_BAD_ARGS].map(Some);
        let screen_codes = [CAPTURE_EXIT_SOURCE_ACCESS_DENIED, CAPTURE_EXIT_SOURCE_CHANGED].map(Some);
        let ambiguous_codes = [Some(crate::native_capture::CAPTURE_EXIT_SOURCE_OPEN_FAILED), Some(7), None];
        for stand_in in [false, true] {
            for relayed in [false, true] {
                for elsewhere in [false, true] {
                    for code in screen_codes {
                        assert_eq!(judge_failed_capture_run(code, elsewhere, relayed, stand_in), WaitForTheScreen, "{code:?} elsewhere={elsewhere} relayed={relayed} stand_in={stand_in}");
                    }
                }
                for code in ambiguous_codes {
                    assert_eq!(judge_failed_capture_run(code, true, relayed, stand_in), WaitForTheScreen, "{code:?} relayed={relayed} stand_in={stand_in}");
                }
            }
        }
        for relayed in [false, true] {
            // 잠긴 동안의 SYSTEM 실행이 인코더 탓을 말하면 "이 사용자로 한 번"이 아니라 센다 — 사용자 실행은 잠금 화면을 못 본다
            for code in encoder_codes {
                assert_eq!(judge_failed_capture_run(code, true, relayed, false), CountAgainstTheEncoder, "{code:?} relayed={relayed}");
            }
        }
        // 입력 데스크톱이 사용자 것이면 예전 그대로: 중계 실행은 이 사용자로 한 번, 아니면 센다
        for code in encoder_codes.into_iter().chain(ambiguous_codes) {
            assert_eq!(judge_failed_capture_run(code, false, true, false), StartAsThisUserOnce, "{code:?}");
            assert_eq!(judge_failed_capture_run(code, false, false, false), CountAgainstTheEncoder, "{code:?}");
        }
        // 보안 화면 대역은 화면 탓이 아니면 어느 갈래로도 세지 않는다 — 인코더 탓이면 이 요청에서 대역을 접는다(Windows N 판: mf-sw 가 24)
        for relayed in [false, true] {
            for elsewhere in [false, true] {
                for code in encoder_codes {
                    assert_eq!(judge_failed_capture_run(code, elsewhere, relayed, true), StandInEnded { stand_in_unusable: true }, "{code:?} elsewhere={elsewhere} relayed={relayed}");
                }
            }
            for code in ambiguous_codes {
                assert_eq!(judge_failed_capture_run(code, false, relayed, true), StandInEnded { stand_in_unusable: false }, "{code:?} relayed={relayed}");
            }
        }
    }

    #[test]
    fn the_security_screen_stand_in_is_the_first_later_candidate_that_is_not_openh264_and_only_while_it_can_help() {
        let windows = ["h264_mf", "openh264", "h264_mf_sw"];
        let mut checked = 0;
        for current in 0..=windows.len() {
            for relay in [false, true] {
                for elsewhere in [false, true] {
                    for unusable in [false, true] {
                        let wanted = current == 1 && relay && elsewhere && !unusable;
                        let expected = wanted.then_some(2);
                        assert_eq!(security_screen_stand_in(&windows, current, relay, elsewhere, unusable), expected, "current={current} relay={relay} elsewhere={elsewhere} unusable={unusable}");
                        checked += 1;
                    }
                }
            }
        }
        assert_eq!(checked, 32);
        // 뒤에 openh264 가 아닌 후보가 없으면 대역도 없다 — Windows N 판에서 OpenH264 를 뺀 목록 · 다른 OS
        for names in [&["h264_mf", "openh264"][..], &["openh264"], &["h264_videotoolbox", "openh264"], &["openh264", "openh264"]] {
            assert_eq!(security_screen_stand_in(names, names.len() - 1, true, true, false), None, "{names:?}");
        }
        // 앞 후보는 대역이 아니다(이미 버린 것) — 뒤에서 처음 만나는 것
        assert_eq!(security_screen_stand_in(&["h264_mf_sw", "openh264", "x", "y"], 1, true, true, false), Some(2));
        assert_eq!(security_screen_stand_in(&["h264_mf_sw", "openh264"], 1, true, true, false), None);
    }

    /// 중계가 없으면(테스트 프로세스 · Linux · macOS) 대역을 고르지 않는다 — openh264 가 이 사용자로 떠서 22 로 끝나고 후보를 그대로 둔 채 기다린다.
    #[test]
    fn without_a_relay_openh264_waits_for_the_screen_instead_of_starting_a_stand_in() {
        let (net, written) = memory_net_writer();
        let mut supervisor = supervisor_for_stand_ins(net, || true, None, |_| panic!("a locked screen is not an encoder failure"));
        let program = Some(std::env::current_exe().unwrap());
        let candidates = vec![stand_in_exiting_with("openh264", CAPTURE_EXIT_SOURCE_ACCESS_DENIED), stand_in_exiting_with("h264_mf_sw", 7)];
        supervisor.start(CaptureRequest { program, candidates });
        wait_for_messages(&written, "the first run's end", |messages| !messages.is_empty());
        std::thread::sleep(Duration::from_millis(1_500));
        supervisor.stop_and_wait();

        let written = written_net_frames(&written);
        let messages = exited_frames(&written);
        assert_eq!(messages, [&exited_with(CAPTURE_EXIT_SOURCE_ACCESS_DENIED)], "{messages:?}");
    }

    static DESKTOP_IS_ELSEWHERE_FOR_RETURN_TEST: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

    #[test]
    fn a_capture_waiting_for_the_desktop_starts_again_once_it_returns() {
        use std::sync::atomic::Ordering;
        let (net, written) = memory_net_writer();
        let probe = || DESKTOP_IS_ELSEWHERE_FOR_RETURN_TEST.load(Ordering::SeqCst);
        let mut supervisor = supervisor_for_stand_ins(net, probe, None, |_| {});
        let program = Some(std::env::current_exe().unwrap());
        supervisor.start(CaptureRequest { program, candidates: vec![stand_in_exiting_with("only", 7)] });
        wait_for_messages(&written, "the first run's end", |messages| !messages.is_empty());
        // 재기(1초 간격)를 한 번은 거친다. 딴 데 있는 동안 띄우지 않는 것은 위 시험이 정지로 거둬 확실히 잰다 — 여기서는 끝난 실행만 보인다
        std::thread::sleep(Duration::from_millis(1_500));
        let while_away = exited_frames(&written_net_frames(&written)).len();
        DESKTOP_IS_ELSEWHERE_FOR_RETURN_TEST.store(false, Ordering::SeqCst);
        // 다음 재기에서 돌아온 것을 보고 다시 띄운다
        wait_for_messages(&written, "a run after the desktop returned", |messages| messages.len() >= 2);
        supervisor.stop_and_wait();
        assert_eq!(while_away, 1, "launched again while the desktop was away");
    }

    #[test]
    fn desktop_retry_interval_doubles_up_to_its_cap() {
        let delays = |through_relay, count| {
            let mut delays = Vec::new();
            let mut previous = None;
            for _ in 0..count {
                let next = next_desktop_retry_ms(previous, through_relay);
                delays.push(next);
                previous = Some(next);
            }
            delays
        };
        assert_eq!(delays(false, 6), [1_000, 2_000, 4_000, 8_000, 8_000, 8_000]);
        // SYSTEM 캡쳐는 새 데스크톱에서 곧바로 다시 띄운다 — 그래도 계속 끝나면 같은 상한까지 늘어난다(옛 사고: 1초마다 2,400번)
        assert_eq!(delays(true, 9), [100, 200, 400, 800, 1_600, 3_200, 6_400, 8_000, 8_000]);
        // 이 사용자로 기다리던 중에 중계가 붙어도 간격은 이어서 늘어난다
        assert_eq!(next_desktop_retry_ms(Some(1_000), true), 2_000);
    }

    #[test]
    fn without_an_elevated_relay_every_capture_child_is_started_by_this_agent() {
        // 테스트 프로세스에는 중계가 없다 — 감독 루프의 다른 시험이 이 사용자로 띄우는 길을 잰다는 전제
        assert!(!relay_capture_is_available());
        let mut choice = RelayCaptureChoice { failing: false, skip_once: true, disabled: false };
        let (net, _) = memory_net_writer();
        let (events, _) = mpsc::channel();
        let only = CaptureChildSpec {
            encoder_name: "only",
            args: Vec::new(),
            #[cfg(target_os = "linux")]
            source_fd: None,
        };
        assert!(choice.start(&only, 0, &net, &events).is_none());
        // 건너뛰기는 한 번만이다
        assert!(!choice.skip_once);
    }

    /// 이 테스트 바이너리를 캡쳐 자식으로 띄우면(`stand_in_exiting_with`) 이 시험 하나만 돌고, 인자에 실린 `STAND_IN_EXIT_PREFIX<N>` 의
    /// N 으로 끝난다 — libtest 는 이름 거르개를 여럿 받으므로 그 낱말은 아무 시험도 고르지 않는 둘째 거르개로 실린다. 보통 실행에서는
    /// 그런 인자가 없어 아무것도 하지 않는다.
    #[test]
    fn capture_child_stand_in_exits_with_the_code_it_was_given() {
        if let Some(code) = std::env::args().find_map(|arg| arg.strip_prefix(STAND_IN_EXIT_PREFIX)?.parse::<i32>().ok()) {
            std::process::exit(code);
        }
    }

    const STAND_IN_EXIT_PREFIX: &str = "gpv-capture-stand-in-exit-";

    fn stand_in_exiting_with(encoder_name: &'static str, code: i32) -> CaptureChildSpec {
        let args = ["--exact", "capture_supervisor::tests::capture_child_stand_in_exits_with_the_code_it_was_given", &format!("{STAND_IN_EXIT_PREFIX}{code}")];
        CaptureChildSpec {
            encoder_name,
            args: args.map(str::to_string).to_vec(),
            #[cfg(target_os = "linux")]
            source_fd: None,
        }
    }

    #[test]
    fn a_capture_that_ends_because_its_screen_is_unavailable_keeps_its_encoder_and_waits() {
        for code in [CAPTURE_EXIT_SOURCE_ACCESS_DENIED, CAPTURE_EXIT_SOURCE_CHANGED] {
            let (net, written) = memory_net_writer();
            // 입력 데스크톱은 사용자 것이다 — 원본이 거부된 것은 자식의 종료 코드로만 안다
            let mut supervisor = supervisor_for_stand_ins(net, || false, None, |_| panic!("an unavailable screen is not an encoder failure"));
            let program = Some(std::env::current_exe().unwrap());
            supervisor.start(CaptureRequest { program, candidates: vec![stand_in_exiting_with("hardware", code), stand_in_exiting_with("software", code)] });
            // 인코더 탓으로 셌다면 첫 실행 뒤 곧바로 둘째 후보로 넘어간다(알림) — 하드웨어에서 소프트웨어로 잘못 내려앉는다
            wait_for_messages(&written, "two ends or a fallback", |messages| messages.len() >= 2);
            supervisor.stop_and_wait();

            let written = written_net_frames(&written);
            let messages = exited_frames(&written);
            let by_itself = messages.iter().take_while(|message| matches!(message, AgentToNetMessage::CaptureExited { code: Some(exit) } if *exit == code)).count();
            // 정지가 돌던 자식을 거뒀으면 마지막 하나는 code: None 이다 — 그 밖의 것(후보를 넘긴 알림)이 끼면 안 된다
            let stop = &messages[by_itself..];
            assert!(by_itself >= 2 && stop.len() <= 1 && stop.iter().all(|message| **message == AgentToNetMessage::CaptureExited { code: None }), "exit code {code}: {messages:?}");
        }
    }

    #[test]
    fn a_capture_child_that_cannot_start_gives_up_at_once_without_retrying_or_falling_back() {
        // 없는 실행 파일 · 도우미 자신의 경로를 못 읽은 시작
        let missing_child = std::env::temp_dir().join("gpv-remote-agent-test-no-such-capture-child");
        for program in [Some(missing_child), None] {
            let (net, written) = memory_net_writer();
            let (gave_up, wait_gave_up) = mpsc::channel();
            let mut supervisor = CaptureSupervisor::spawn_thread(net, || false, move |request_id| gave_up.send(request_id).expect("the test is still waiting")).unwrap();
            let spec = |encoder_name| CaptureChildSpec {
                encoder_name,
                args: Vec::new(),
                #[cfg(target_os = "linux")]
                source_fd: None,
            };
            let candidates = vec![spec("first"), spec("second")];
            let request_id = supervisor.start(CaptureRequest { program: program.clone(), candidates });
            assert_eq!(wait_gave_up.recv_timeout(Duration::from_secs(5)), Ok(request_id), "{program:?}");
            std::thread::sleep(Duration::from_millis(300));
            supervisor.stop_and_wait();
            // 뷰어에 알릴 것(옛 captureToolMissing · encoderFallback)은 없다 — 세션이 captureFailed 로 끝나며 그것이 사유다
            assert_eq!(written_net_frames(&written), [WrittenNetFrame::Message(AgentToNetMessage::CaptureExited { code: None })], "{program:?}");
            assert!(wait_gave_up.try_recv().is_err(), "{program:?}: given up twice");
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_source_connection_is_opened_for_every_run_and_reaches_the_child() {
        use std::os::fd::OwnedFd;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;
        let (net, written) = memory_net_writer();
        let mut supervisor = CaptureSupervisor::spawn_thread(net, || false, |_| {}).unwrap();
        let opened = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&opened);
        // 자식은 sh 다: 붙은 마지막 두 인자가 `--source-fd <번호>` 이고 그 번호가 자식 안에서 열려 있으면 7, 아니면 9 로 끝난다
        let script = r#"[ "$1" = --source-fd ] && [ -e "/proc/self/fd/$2" ] && exit 7; exit 9"#;
        let spec = CaptureChildSpec {
            encoder_name: "only",
            args: vec!["-c".into(), script.into(), "sh".into()],
            source_fd: Some(Arc::new(move || {
                counter.fetch_add(1, Ordering::SeqCst);
                std::fs::File::open("/dev/null").map(OwnedFd::from).map_err(|error| error.to_string())
            })),
        };
        supervisor.start(CaptureRequest { program: Some(PathBuf::from("/bin/sh")), candidates: vec![spec] });
        // 마지막 후보의 재시도(200 · 500ms 뒤)까지 — 실행이 셋쯤 돈다
        std::thread::sleep(Duration::from_millis(1_500));
        supervisor.stop_and_wait();
        let written = written_net_frames(&written);
        let codes: Vec<_> = exited_frames(&written).into_iter().filter_map(|message| if let AgentToNetMessage::CaptureExited { code } = message { Some(*code) } else { None }).collect();
        let ran = codes.iter().take_while(|code| **code == Some(7)).count();
        assert!(ran >= 2, "the child did not get the connection on every run: {codes:?}");
        assert!(codes[ran..].iter().all(|code| code.is_none()), "{codes:?}");
        assert_eq!(opened.load(Ordering::SeqCst), ran, "one new connection per run");

        // 연결을 못 열면 띄우지 못한 것과 같다 — 곧바로 포기한다
        let (net, written) = memory_net_writer();
        let (gave_up, wait_gave_up) = mpsc::channel();
        let mut supervisor = CaptureSupervisor::spawn_thread(net, || false, move |request_id| gave_up.send(request_id).expect("the test is still waiting")).unwrap();
        let spec = CaptureChildSpec { encoder_name: "only", args: Vec::new(), source_fd: Some(Arc::new(|| Err("the portal session is closed".to_string()))) };
        let request_id = supervisor.start(CaptureRequest { program: Some(PathBuf::from("/bin/sh")), candidates: vec![spec] });
        assert_eq!(wait_gave_up.recv_timeout(Duration::from_secs(5)), Ok(request_id));
        supervisor.stop_and_wait();
        assert_eq!(written_net_frames(&written), [WrittenNetFrame::Message(AgentToNetMessage::CaptureExited { code: None })]);
    }

    /// 실제 캡쳐 한 번이 남기는 것 — 숫자뿐이다. 프레임은 이 프로세스의 메모리에 있다가 버려진다(디스크에 쓰지 않는다).
    #[cfg(windows)]
    struct RealCaptureStatistics {
        adopted_encoder: String,
        first_frame_after: Duration,
        frames: usize,
        flv_bytes: usize,
        picture: (u32, u32),
        codec: String,
    }

    /// net 으로 나간 바이트를 캡쳐 실행별 FLV(실행마다 파일 머리부터 다시 시작한다)와 메시지로 가른다.
    #[cfg(windows)]
    fn written_capture_runs(written: &std::sync::Mutex<Vec<u8>>) -> (Vec<Vec<u8>>, Vec<AgentToNetMessage>) {
        use gpv_remote_core::flv::flv_chunk_starts_new_file;
        use gpv_remote_core::local_frame::{decode_local_json_body, parse_local_frame_prefix, LocalFrameKind, LOCAL_FRAME_PREFIX_BYTES};
        let written = written.lock().unwrap_or_else(|e| e.into_inner());
        let mut rest = written.as_slice();
        let (mut runs, mut messages) = (Vec::<Vec<u8>>::new(), Vec::new());
        while !rest.is_empty() {
            let (kind, body_len) = parse_local_frame_prefix(rest[..LOCAL_FRAME_PREFIX_BYTES].try_into().unwrap()).unwrap();
            let body = &rest[LOCAL_FRAME_PREFIX_BYTES..LOCAL_FRAME_PREFIX_BYTES + body_len];
            match kind {
                LocalFrameKind::Json => messages.push(decode_local_json_body(body).unwrap()),
                LocalFrameKind::Video => {
                    if flv_chunk_starts_new_file(body) {
                        runs.push(Vec::new());
                    }
                    runs.last_mut().expect("capture output does not start with an FLV file header").extend_from_slice(body);
                }
                LocalFrameKind::ViewVideo => {
                    panic!("the main capture wrote a view video frame");
                }
            }
            rest = &rest[LOCAL_FRAME_PREFIX_BYTES + body_len..];
        }
        (runs, messages)
    }

    #[cfg(windows)]
    fn flv_video_items(flv: &[u8]) -> Vec<FlvVideoItem> {
        let mut parser = FlvVideoParser::new();
        parser.feed(flv);
        let mut items = Vec::new();
        while let Some(item) = parser.next_item().expect("capture output is FLV video") {
            items.push(item);
        }
        items
    }

    /// 감독 루프로 실제 화면을 `capture_for` 동안 잡고, 뷰어 net 이 스트림에 거는 검사와 자식 정리를 단언한 뒤 통계를 돌려준다.
    #[cfg(windows)]
    fn capture_the_real_screen(program: &Path, candidates: Vec<CaptureChildSpec>, capture_for: Duration) -> RealCaptureStatistics {
        use gpv_remote_core::avc::{avc_codec_string, avc_stream_shape, check_avcc_frame_carries_no_parameter_sets};
        use std::sync::atomic::Ordering;
        use windows_sys::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
        use windows_sys::Win32::System::JobObjects::IsProcessInJob;
        use windows_sys::Win32::System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE};

        let first_candidate = candidates[0].encoder_name.to_string();
        let (net, written) = memory_net_writer();
        let (gave_up, wait_gave_up) = mpsc::channel();
        let mut supervisor = CaptureSupervisor::spawn_thread(net, || false, move |request_id| gave_up.send(request_id).expect("the test is still waiting")).unwrap();
        let started = Instant::now();
        supervisor.start(CaptureRequest { program: Some(program.to_path_buf()), candidates });
        // 5ms 마다 본다 — 적히는 시간은 그만큼 늦을 수 있다.
        let first_frame_after = loop {
            let (runs, _) = written_capture_runs(&written);
            if runs.last().is_some_and(|flv| flv_video_items(flv).iter().any(|item| matches!(item, FlvVideoItem::Frame { .. }))) {
                break started.elapsed();
            }
            assert!(wait_gave_up.try_recv().is_err(), "every encoder candidate failed");
            assert!(started.elapsed() < Duration::from_secs(15), "no frame within 15 s");
            std::thread::sleep(Duration::from_millis(5));
        };

        // 살아 있을 때 핸들을 잡아 둔다 — 끝난 뒤에 PID 로 찾으면 "없다"와 "다른 프로세스가 그 번호를 받았다"를 가르지 못한다.
        let child_pid = LAST_SPAWNED_CAPTURE_CHILD_PID.load(Ordering::SeqCst);
        let child = unsafe { OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION, 0, child_pid) };
        assert!(!child.is_null(), "capture child {child_pid} could not be opened: {}", io::Error::last_os_error());
        let agent_job = AGENT_LIFETIME_JOB.load(Ordering::SeqCst);
        assert!(!agent_job.is_null(), "this process did not join its kill-on-close job");
        let mut in_agent_job = 0;
        let asked = unsafe { IsProcessInJob(child, agent_job, &mut in_agent_job) };
        assert!(asked != 0 && in_agent_job != 0, "capture child {child_pid} is outside the kill-on-close job: it would outlive a killed agent");

        std::thread::sleep(capture_for.saturating_sub(started.elapsed()));
        supervisor.stop_and_wait();
        let child_state = unsafe { WaitForSingleObject(child, 0) };
        unsafe { CloseHandle(child) };
        assert_eq!(child_state, WAIT_OBJECT_0, "capture child {child_pid} was still running after the stop was confirmed");

        let (runs, messages) = written_capture_runs(&written);
        assert_eq!(messages.last(), Some(&AgentToNetMessage::CaptureExited { code: None }), "{messages:?}");
        let adopted_encoder = messages
            .iter()
            .rev()
            .find_map(|message| match message {
                AgentToNetMessage::Notice(RemoteHostNotice { kind: RemoteHostNoticeKind::EncoderFallback, detail }) => detail.clone(),
                _ => None,
            })
            .unwrap_or(first_candidate);
        let flv = runs.last().expect("the capture wrote no FLV");
        let mut items = flv_video_items(flv).into_iter();
        let Some(FlvVideoItem::AvcConfig(avcc)) = items.next() else { panic!("{adopted_encoder}: the first video tag is not an avcC") };
        let shape = avc_stream_shape(&avcc).unwrap_or_else(|error| panic!("{adopted_encoder}: the viewer would refuse the avcC: {error}"));
        let (mut frames, mut last_ts_ms) = (0, None);
        for item in items {
            let (keyframe, ts_ms, data) = match item {
                FlvVideoItem::Frame { keyframe, ts_ms, data } => (keyframe, ts_ms, data),
                // 실제 화면은 커서 모양을 프레임 사이에 끼운다(input-1 1단계)
                FlvVideoItem::CursorShape(_) => continue,
                FlvVideoItem::AvcConfig(_) | FlvVideoItem::ScreenConfig(_) => panic!("{adopted_encoder}: a second stream head in one run"),
            };
            assert!(keyframe || frames > 0, "{adopted_encoder}: the run does not start with a keyframe");
            // 뷰어의 디코더는 프레임마다 다른 타임스탬프를 요구한다
            assert!(last_ts_ms.is_none_or(|last| ts_ms > last), "{adopted_encoder}: frame {frames} has timestamp {ts_ms} after {last_ts_ms:?}");
            check_avcc_frame_carries_no_parameter_sets(&data, shape.nal_length_bytes).unwrap_or_else(|error| panic!("{adopted_encoder}: the viewer would refuse frame {frames}: {error}"));
            last_ts_ms = Some(ts_ms);
            frames += 1;
        }
        RealCaptureStatistics {
            adopted_encoder,
            first_frame_after,
            frames,
            flv_bytes: flv.len(),
            picture: (shape.picture.width, shape.picture.height),
            codec: avc_codec_string(&avcc).unwrap(),
        }
    }

    /// 실기 시험이 캡쳐 자식으로 띄울 도우미 실행 파일(`cargo build -p gpv-remote-bins` 의 산출물) — 이 테스트 바이너리는 `--capture` 를
    /// 받지 못한다(libtest 가 인자를 먼저 읽는다). 소스보다 오래된 exe 를 재면 고치기 전의 코드를 재므로 멈춘다.
    #[cfg(windows)]
    fn real_capture_agent_exe() -> PathBuf {
        // 띄우는 도우미 · 캡쳐 자식이 이 프로세스의 `GPV_OPENH264_LIB` 를 물려받아 소프트웨어 후보를 쓴다
        crate::cisco_openh264_library_for_tests();
        let agent = std::env::var_os("GPV_REMOTE_TEST_AGENT").map_or_else(
            // target/<프로필>/deps/<이 테스트>.exe → target/<프로필>/gitpervisor-remote-agent.exe
            || std::env::current_exe().unwrap().parent().and_then(Path::parent).unwrap().join("gitpervisor-remote-agent.exe"),
            PathBuf::from,
        );
        let built = std::fs::metadata(&agent)
            .and_then(|metadata| metadata.modified())
            .unwrap_or_else(|error| panic!("no agent at {} ({error}): run `cargo build -p gpv-remote-bins` first or set GPV_REMOTE_TEST_AGENT", agent.display()));
        let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        for sources in ["agent/src", "core/src"] {
            for entry in std::fs::read_dir(crates.join(sources)).unwrap() {
                let path = entry.unwrap().path();
                let modified = std::fs::metadata(&path).and_then(|metadata| metadata.modified()).unwrap();
                assert!(modified <= built, "{} is newer than {}: run `cargo build -p gpv-remote-bins` again", path.display(), agent.display());
            }
        }
        agent
    }

    /// 화면이 바뀌어야 프레임이 나온다(`--capture` 는 안 바뀐 화면을 내지 않는다) — 이 시험이 띄운 작은 창이 15ms 마다 칸 색을 바꾼다.
    /// 입력은 만들지 않는다: 활성화하지 않는 맨 위 창이고, 놓으면 닫힌다.
    #[cfg(windows)]
    struct FlashingTestWindow {
        window: isize,
        message_loop: Option<std::thread::JoinHandle<()>>,
    }

    #[cfg(windows)]
    static FLASHING_TEST_WINDOW_TICKS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

    #[cfg(windows)]
    unsafe extern "system" fn flashing_test_window_proc(window: windows_sys::Win32::Foundation::HWND, message: u32, wparam: usize, lparam: isize) -> isize {
        use std::sync::atomic::Ordering;
        use windows_sys::Win32::Foundation::RECT;
        use windows_sys::Win32::Graphics::Gdi::{BeginPaint, CreateSolidBrush, DeleteObject, EndPaint, FillRect, InvalidateRect, PAINTSTRUCT};
        use windows_sys::Win32::UI::WindowsAndMessaging::{DefWindowProcW, PostQuitMessage, WM_DESTROY, WM_PAINT, WM_TIMER};
        match message {
            WM_TIMER => {
                FLASHING_TEST_WINDOW_TICKS.fetch_add(1, Ordering::Relaxed);
                InvalidateRect(window, std::ptr::null(), 0);
                0
            }
            WM_PAINT => {
                let mut paint: PAINTSTRUCT = std::mem::zeroed();
                let dc = BeginPaint(window, &mut paint);
                let tick = FLASHING_TEST_WINDOW_TICKS.load(Ordering::Relaxed);
                // 16×9 칸, 칸마다 다른 색 — 한 색으로 칠하면 인코더에 일이 거의 없다
                for row in 0..9u32 {
                    for column in 0..16u32 {
                        let mut color = tick.wrapping_mul(0x0B2F_53) ^ column.wrapping_mul(0x9E37_79B9) ^ row.wrapping_mul(0x85EB_CA6B);
                        color ^= color >> 13;
                        color = color.wrapping_mul(0xC2B2_AE35);
                        let brush = CreateSolidBrush(color & 0xFF_FFFF);
                        let cell = RECT { left: (column * 40) as i32, top: (row * 40) as i32, right: ((column + 1) * 40) as i32, bottom: ((row + 1) * 40) as i32 };
                        FillRect(dc, &cell, brush);
                        DeleteObject(brush);
                    }
                }
                EndPaint(window, &paint);
                0
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(window, message, wparam, lparam),
        }
    }

    #[cfg(windows)]
    impl FlashingTestWindow {
        /// 가상 데스크톱 좌표 (`left`, `top`)에 640×360.
        fn show_at(left: i32, top: i32) -> Self {
            use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
            use windows_sys::Win32::UI::WindowsAndMessaging::{
                CreateWindowExW, DispatchMessageW, GetMessageW, RegisterClassW, SetTimer, ShowWindow, TranslateMessage, SW_SHOWNOACTIVATE, WNDCLASSW, WS_EX_NOACTIVATE,
                WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
            };
            let (created, wait_created) = mpsc::channel();
            let message_loop = std::thread::spawn(move || unsafe {
                let instance = GetModuleHandleW(std::ptr::null());
                let class_name: Vec<u16> = "gpvCaptureTestFlashingWindow\0".encode_utf16().collect();
                let class = WNDCLASSW { lpfnWndProc: Some(flashing_test_window_proc), hInstance: instance, lpszClassName: class_name.as_ptr(), ..std::mem::zeroed() };
                RegisterClassW(&class);
                let window = CreateWindowExW(
                    WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                    class_name.as_ptr(),
                    class_name.as_ptr(),
                    WS_POPUP,
                    left,
                    top,
                    640,
                    360,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    instance,
                    std::ptr::null(),
                );
                assert!(!window.is_null(), "the flashing test window was not created: {}", io::Error::last_os_error());
                ShowWindow(window, SW_SHOWNOACTIVATE);
                SetTimer(window, 1, 15, None);
                created.send(window as isize).expect("the test is waiting for the window");
                let mut message = std::mem::zeroed();
                while GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) > 0 {
                    TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
            });
            let window = wait_created.recv().expect("the flashing test window thread ended before making its window");
            Self { window, message_loop: Some(message_loop) }
        }
    }

    #[cfg(windows)]
    impl Drop for FlashingTestWindow {
        fn drop(&mut self) {
            use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_CLOSE};
            unsafe { PostMessageW(self.window as _, WM_CLOSE, 0, 0) };
            if let Some(message_loop) = self.message_loop.take() {
                let _ = message_loop.join();
            }
        }
    }

    /// 주 모니터를 품질 단마다, 후보 목록 그대로 한 번 · 소프트웨어 후보(OpenH264)만으로 한 번 잡는다(여섯 번 × 3초) — 띄우는 것은
    /// 도우미 자신의 `--capture` 다(ffmpeg 없음). 화면이 실제로 이 프로세스의 메모리를 지나가므로 평소에는 돌지 않는다:
    /// `cargo build -p gpv-remote-bins` 뒤 `cargo test -p gpv-remote-agent -- --ignored --nocapture the_real_primary_display`
    #[cfg(windows)]
    #[test]
    #[ignore = "captures the real screen"]
    fn the_real_primary_display_is_captured_as_flv_the_viewer_accepts() {
        use crate::capture_args::{capture_frame_size, software_encoder_frame_size};
        use crate::desktop_backend::DesktopBackend;
        use gpv_remote_core::wire::{VIEWER_MAX_HEIGHT_DEFAULT, VIEWER_MAX_WIDTH_DEFAULT};
        const CAPTURE_FOR: Duration = Duration::from_millis(3_000);
        const MAX_KBPS_BY_RUNG: [u64; 3] = [8_000, 4_000, 1_500];
        let agent = real_capture_agent_exe();
        // 세션을 열지 않는다(디스플레이 열거와 캡쳐 인자만 쓴다)
        let mut backend = DesktopBackend::for_this_os(|| false);
        let displays = backend.displays();
        let primary = displays.iter().find(|display| display.primary).unwrap_or_else(|| panic!("no primary display among {displays:?}"));
        println!("  capturing display {} of {}: {}x{} with {}", primary.id, displays.len(), primary.width, primary.height, agent.display());
        // 주 모니터의 왼쪽 위는 가상 데스크톱의 원점이다
        let _flashing = FlashingTestWindow::show_at(40, 40);
        let viewer_box = crate::desktop_backend::ViewerCaptureBox { max_width: VIEWER_MAX_WIDTH_DEFAULT, max_height: VIEWER_MAX_HEIGHT_DEFAULT };
        for rung in 0..=2u8 {
            // 소프트웨어 후보 둘(Windows 의 MFT · OpenH264)도 하나씩 — 목록 그대로면 앞 후보가 채택돼 뒤 후보를 재지 않는다
            let mf_software_only: Vec<_> = backend.capture_child_specs(primary.id, rung, viewer_box, false).into_iter().filter(|spec| spec.encoder_name == "h264_mf_sw").collect();
            let openh264_only: Vec<_> = backend.capture_child_specs(primary.id, rung, viewer_box, false).into_iter().filter(|spec| spec.encoder_name == "openh264").collect();
            for candidates in [backend.capture_child_specs(primary.id, rung, viewer_box, false), mf_software_only, openh264_only] {
                let candidate_names: Vec<&str> = candidates.iter().map(|spec| spec.encoder_name).collect();
                let run = capture_the_real_screen(&agent, candidates, CAPTURE_FOR);
                let streamed_for = CAPTURE_FOR.saturating_sub(run.first_frame_after);
                let kbps = run.flv_bytes as u64 * 8 / streamed_for.as_millis().max(1) as u64;
                println!(
                    "  rung {rung} {candidate_names:?} -> {}: first frame after {:?}, {} frames ({:.1} fps), {kbps} kbps, {}x{} {}",
                    run.adopted_encoder,
                    run.first_frame_after,
                    run.frames,
                    run.frames as f64 / streamed_for.as_secs_f64(),
                    run.picture.0,
                    run.picture.1,
                    run.codec
                );
                // 열거한 크기가 물리 픽셀이 아니면(DPI 인식 선언이 빠지면) 여기서 어긋난다 — Desktop Duplication 은 언제나 물리 픽셀을 낸다
                let software = run.adopted_encoder != "h264_mf";
                let expected_size = if software { software_encoder_frame_size } else { capture_frame_size }(primary.width, primary.height, rung, viewer_box);
                assert_eq!(run.picture, expected_size, "rung {rung} {}", run.adopted_encoder);
                // 감독 루프의 첫 프레임 기한(2초) — 넘기면 실제 세션에서는 다음 후보로 내려간다
                assert!(run.first_frame_after < Duration::from_millis(ENCODER_FIRST_FRAME_TIMEOUT_MS), "rung {rung} {}: {:?}", run.adopted_encoder, run.first_frame_after);
                // 창이 계속 바뀌므로 상한 fps 의 1/4 은 넘게 나온다. 어셈블리 없는 OpenH264 면 1440p 가 초당 6장 남짓이라 여기서 빨개진다.
                let least_fps = f64::from(if software { [30, 30, 15] } else { [60, 30, 15] }[usize::from(rung)]) / 4.0;
                assert!(run.frames as f64 >= least_fps * streamed_for.as_secs_f64(), "rung {rung} {}: {} frames", run.adopted_encoder, run.frames);
                let max_kbps = MAX_KBPS_BY_RUNG[usize::from(rung)];
                assert!(kbps <= max_kbps * 13 / 10, "rung {rung} {}: {kbps} kbps over the {max_kbps} kbps cap", run.adopted_encoder);
            }
        }
    }

    /// 출하 경로 그대로: `--fake` 없이 띄운 도우미가 PATH 에 ffmpeg 이 없어도 화면을 보낸다(N2 의 목표).
    /// 보기 전용 · 유인 세션이다 — 입력을 넣지 않고 세션이 끝나도 PC 를 잠그지 않는다. `the_real_primary_display` 와 같이 돌린다.
    #[cfg(windows)]
    #[test]
    #[ignore = "captures the real screen"]
    fn the_real_backend_streams_the_screen_without_ffmpeg_on_its_path() {
        use gpv_remote_core::local_frame::{
            decode_local_json_body, encode_local_json_frame, encode_local_version_frame, parse_local_frame_prefix, LocalFrameKind, LocalHandshake, NetToAgentMessage,
            LOCAL_FRAME_PREFIX_BYTES,
        };
        use gpv_remote_core::wire::{RemotePermission, RemoteSessionEndReason};
        use std::io::Write;
        let agent = real_capture_agent_exe();
        let path_without_ffmpeg = std::env::join_paths(std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()).filter(|dir| !dir.join("ffmpeg.exe").is_file())).unwrap();
        let mut process = Command::new(&agent)
            .arg("--child")
            .env("PATH", &path_without_ffmpeg)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap_or_else(|error| panic!("{} did not start: {error}", agent.display()));
        // 실패로 풀려도 남기지 않는다
        struct KillOnDrop(Child);
        impl Drop for KillOnDrop {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
        let mut to_agent = process.stdin.take().unwrap();
        let mut from_agent = process.stdout.take().unwrap();
        let _process = KillOnDrop(process);
        let mut read_frame = || -> (LocalFrameKind, Vec<u8>) {
            let mut prefix = [0u8; LOCAL_FRAME_PREFIX_BYTES];
            from_agent.read_exact(&mut prefix).expect("the agent closed its stdout");
            let (kind, body_len) = parse_local_frame_prefix(prefix).unwrap();
            let mut body = vec![0u8; body_len];
            from_agent.read_exact(&mut body).unwrap();
            (kind, body)
        };
        let (_, version) = read_frame();
        let LocalHandshake::Version { app } = decode_local_json_body(&version).unwrap();
        let mut send = |frame: Vec<u8>| to_agent.write_all(&frame).and_then(|()| to_agent.flush()).unwrap();
        send(encode_local_version_frame(&app).unwrap());
        send(encode_local_json_frame(&NetToAgentMessage::SessionStart { label: "N2 real backend test".into(), permission: RemotePermission::View, unattended: false }).unwrap());
        let displays = loop {
            let (kind, body) = read_frame();
            if let (LocalFrameKind::Json, Ok(AgentToNetMessage::Displays { displays, .. })) = (kind, decode_local_json_body::<AgentToNetMessage>(&body)) {
                break displays;
            }
        };
        let primary = displays.iter().find(|display| display.primary).unwrap_or_else(|| panic!("no primary display among {displays:?}"));
        let _flashing = FlashingTestWindow::show_at(40, 40);
        let started = Instant::now();
        send(encode_local_json_frame(&NetToAgentMessage::CaptureStart { display_id: primary.id, rung: 0, max_width: 3840, max_height: 2160, boost: false, cursor: true, screen_codec: false, screen_codec_last: false }).unwrap());
        let mut parser = FlvVideoParser::new();
        let mut frames = 0;
        while frames < 30 {
            assert!(started.elapsed() < Duration::from_secs(15), "only {frames} frames within 15 s");
            match read_frame() {
                (LocalFrameKind::Video, flv) => {
                    parser.feed(&flv);
                    while let Some(item) = parser.next_item().unwrap() {
                        frames += usize::from(matches!(item, FlvVideoItem::Frame { .. }));
                    }
                }
                (LocalFrameKind::ViewVideo, _) => panic!("the main capture wrote a view video frame"),
                (LocalFrameKind::Json, body) => {
                    let message: AgentToNetMessage = decode_local_json_body(&body).unwrap();
                    // 보안 화면 · 입력 닿음 알림은 끼어도 된다 — 캡쳐 끝 · 세션 끝은 안 된다
                    assert!(!matches!(message, AgentToNetMessage::CaptureExited { .. } | AgentToNetMessage::SessionEnded { .. }), "{message:?}");
                }
            }
        }
        println!("  real backend without ffmpeg on PATH: {frames} frames in {:?}", started.elapsed());
        send(encode_local_json_frame(&NetToAgentMessage::SessionEnd { reason: RemoteSessionEndReason::ViewerLeft }).unwrap());
        let ended = loop {
            let (kind, body) = read_frame();
            if kind == LocalFrameKind::Json {
                if let Ok(message @ AgentToNetMessage::SessionEnded { .. }) = decode_local_json_body::<AgentToNetMessage>(&body) {
                    break message;
                }
            }
        };
        assert_eq!(ended, AgentToNetMessage::SessionEnded { locked: false, reason: RemoteSessionEndReason::ViewerLeft });
    }
}
