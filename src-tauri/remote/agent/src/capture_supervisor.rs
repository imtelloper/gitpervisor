//! 캡쳐 자식(ffmpeg 등)의 감독 루프(설계서 §6.1, §6.9, §11.4).
//!
//! 자식은 **수명이 프로세스와 같은 전용 스레드 하나**에서만 스폰한다. Linux 의 `PR_SET_PDEATHSIG` 는 부모 프로세스가
//! 아니라 자식을 만든 **스레드**가 끝날 때 발화한다 — 잠깐 사는 스레드에서 띄우면 그 스레드가 사라지는 순간 캡쳐가
//! 죽고, 감독 루프가 다시 띄우므로 "가끔 0.6초 멈춤"으로만 보여 원인을 찾기 어렵다.
//!
//! net 과의 약속: 캡쳐 자식 실행 1회의 Video 프레임이 전부 나간 **뒤에** `CaptureExited` 가 정확히 한 번 간다
//! (스스로 끝났든 여기서 죽였든). 실행마다 FLV 가 머리부터 다시 시작하므로 net 은 그것을 스트림의 끝으로 본다.

use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use gpv_remote_core::encoder_fallback::{EncoderFallback, EncoderFallbackStep, ENCODER_FIRST_FRAME_TIMEOUT_MS};
use gpv_remote_core::flv::{FlvError, FlvVideoItem, FlvVideoParser};
use gpv_remote_core::local_frame::AgentToNetMessage;
use gpv_remote_core::wire::{RemoteHostNotice, RemoteHostNoticeKind};

use crate::NetFrameWriter;

/// 캡쳐 자식 stdout 을 읽는 조각 크기(M0 스파이크와 같다).
const CAPTURE_OUTPUT_CHUNK_BYTES: usize = 64 * 1024;
/// stdout 을 닫은 자식이 종료 코드를 남기고 끝나기를 기다리는 시간. 넘으면 죽인다.
const CAPTURE_EXIT_GRACE_MS: u64 = 500;
/// 입력 데스크톱이 사용자 것이 아니라서 캡쳐가 끝났을 때 같은 후보로 다시 띄우기까지(§13-Q46).
const CAPTURE_DESKTOP_RETRY_MS: u64 = 1_000;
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
}

/// 캡쳐 자식으로 띄우는 실행 파일. 백엔드가 고른다(`DesktopBackend::capture_child_program`) — 한 백엔드의 후보는 전부 같은 것을
/// 띄우므로 후보마다 싣지 않는다(DOCS/remote-native-capture-design.md §6 D2: OS 마다 ffmpeg 후보를 네이티브와 섞지 않고 통째로 바꾼다).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CaptureChildProgram {
    /// GUI 가 `--capture-tool` 로 넘긴 ffmpeg — Windows · X11 의 후보(N2 · N3 에서 없어진다).
    CaptureTool,
    /// 도우미 자신의 `--capture` 모드(`native_capture`). 지금은 가짜 모드만 — N2 부터 Windows 가 쓴다.
    #[cfg_attr(not(feature = "fake-agent"), allow(dead_code))]
    ThisAgent,
}

/// `CaptureChildProgram` 이 가리키는 경로들. None 인 것을 띄워야 하면 세션 가드가 `CaptureToolMissing` 을 알린다.
pub(crate) struct CaptureChildPrograms {
    pub(crate) capture_tool: Option<PathBuf>,
    /// `current_exe()` — 시작할 때 한 번 읽는다.
    pub(crate) this_agent: Option<PathBuf>,
}

impl CaptureChildPrograms {
    /// 아무것도 띄우지 않는다 — 캡쳐 자식 없이 세션을 재는 테스트.
    #[cfg(test)]
    pub(crate) fn none() -> Self {
        Self { capture_tool: None, this_agent: None }
    }

    pub(crate) fn path_of(&self, program: CaptureChildProgram) -> Option<PathBuf> {
        match program {
            CaptureChildProgram::CaptureTool => self.capture_tool.clone(),
            CaptureChildProgram::ThisAgent => self.this_agent.clone(),
        }
    }
}

pub(crate) struct CaptureRequest {
    pub(crate) tool: PathBuf,
    /// 시도 순서대로(§6.2).
    pub(crate) candidates: Vec<CaptureChildSpec>,
}

enum CaptureSupervisorEvent {
    Start { request_id: u64, request: CaptureRequest },
    Stop { stopped: mpsc::Sender<()> },
    FirstFrame { run: u64 },
    OutputEnded { run: u64 },
}

pub(crate) struct CaptureSupervisor {
    events: mpsc::Sender<CaptureSupervisorEvent>,
    next_request_id: u64,
}

impl CaptureSupervisor {
    /// 감독 스레드를 띄운다. 그 스레드는 끝나지 않는다 — 프로세스와 같이 사라진다.
    /// `on_gave_up(request_id)`: 마지막 후보까지 연속 실패해 그 요청의 캡쳐를 포기했다(§6.9).
    /// `desktop_is_elsewhere()`: 지금 입력 데스크톱이 사용자 것이 아니다(화면 보호기 · UAC · 잠금) — 그때 끝난 실행은 인코더 탓이 아니다.
    pub(crate) fn spawn_thread(net: NetFrameWriter, desktop_is_elsewhere: fn() -> bool, on_gave_up: impl Fn(u64) + Send + 'static) -> io::Result<Self> {
        #[cfg(windows)]
        bind_child_processes_to_agent_lifetime();
        let (events, incoming) = mpsc::channel();
        let supervision = CaptureSupervision {
            events: events.clone(),
            net,
            desktop_is_elsewhere,
            on_gave_up: Box::new(on_gave_up),
            next_run: 0,
            wanted: None,
            phase: CapturePhase::Idle,
        };
        std::thread::Builder::new().name("gpv-capture-supervisor".into()).spawn(move || supervision.run(&incoming))?;
        Ok(Self { events, next_request_id: 0 })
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
    /// 입력 데스크톱이 돌아오기를 기다리는 중 — 로그를 한 번만 남긴다.
    waiting_for_desktop: bool,
}

enum CapturePhase {
    Idle,
    /// `first_frame_deadline` 은 첫 프레임이 나오면 None 이 된다.
    Running { child: RunningCaptureChild, first_frame_deadline: Option<Instant> },
    WaitingToRetry { until: Instant },
}

/// 감독 스레드가 혼자 갖는 상태.
struct CaptureSupervision {
    /// 캡쳐 출력 읽기 스레드에 넘길 사본.
    events: mpsc::Sender<CaptureSupervisorEvent>,
    net: NetFrameWriter,
    desktop_is_elsewhere: fn() -> bool,
    on_gave_up: Box<dyn Fn(u64) + Send>,
    next_run: u64,
    wanted: Option<WantedCapture>,
    phase: CapturePhase,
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
                    self.wanted = Some(WantedCapture { request_id, request, fallback, waiting_for_desktop: false });
                    self.launch_current_candidate();
                }
                Some(CaptureSupervisorEvent::Stop { stopped }) => {
                    self.stop_running_child();
                    self.wanted = None;
                    // 기한을 넘긴 쪽은 이미 떠났다 — 받을 곳이 없어도 정지는 끝났다.
                    let _ = stopped.send(());
                }
                Some(CaptureSupervisorEvent::FirstFrame { run }) => {
                    if let (CapturePhase::Running { child, first_frame_deadline }, Some(wanted)) = (&mut self.phase, &mut self.wanted) {
                        if child.run == run {
                            *first_frame_deadline = None;
                            wanted.fallback.on_first_frame();
                        }
                    }
                }
                Some(CaptureSupervisorEvent::OutputEnded { run }) => {
                    // 이미 거둔 실행이 남긴 이벤트는 흘려보낸다.
                    if matches!(&self.phase, CapturePhase::Running { child, .. } if child.run == run) {
                        self.finish_failed_run(Duration::from_millis(CAPTURE_EXIT_GRACE_MS), EncoderFallback::on_capture_exited);
                    }
                }
                None => match &self.phase {
                    // 종료 코드를 기다리지 않고 기한에 죽인다 — 인코더를 못 열고도 끝나지 않는 ffmpeg 가 있다(M0 V2: amf).
                    CapturePhase::Running { .. } => self.finish_failed_run(Duration::ZERO, EncoderFallback::on_first_frame_timeout),
                    CapturePhase::WaitingToRetry { .. } => self.launch_current_candidate(),
                    CapturePhase::Idle => {}
                },
            }
        }
    }

    /// 돌던 자식을 거두고 `CaptureExited` 를 보낸다. 재시도 대기 중이었으면 그 대기도 버린다.
    fn stop_running_child(&mut self) {
        if let CapturePhase::Running { child, .. } = std::mem::replace(&mut self.phase, CapturePhase::Idle) {
            let code = child.reap(Duration::ZERO);
            self.net.send_message(&AgentToNetMessage::CaptureExited { code });
        }
    }

    fn finish_failed_run(&mut self, exit_grace: Duration, failure: fn(&mut EncoderFallback) -> EncoderFallbackStep) {
        let CapturePhase::Running { child, .. } = std::mem::replace(&mut self.phase, CapturePhase::Idle) else { return };
        let code = child.reap(exit_grace);
        self.net.send_message(&AgentToNetMessage::CaptureExited { code });
        let Some(wanted) = &mut self.wanted else { return };
        // 화면 보호기 · UAC 동안 ddagrab 은 인코더와 상관없이 바로 끝난다. 이것을 실패로 세면 nvenc → x264 로 내려가고 끝내 세션을
        // 끊는다(2026-11-30 실측) — 후보를 그대로 두고 데스크톱이 돌아오기를 기다린다.
        if (self.desktop_is_elsewhere)() {
            if !wanted.waiting_for_desktop {
                agent_log!("capture stopped while the input desktop is not the user's (screen saver, UAC or lock); retrying the same encoder until it returns");
                wanted.waiting_for_desktop = true;
            }
            self.phase = CapturePhase::WaitingToRetry { until: Instant::now() + Duration::from_millis(CAPTURE_DESKTOP_RETRY_MS) };
            return;
        }
        wanted.waiting_for_desktop = false;
        match failure(&mut wanted.fallback) {
            EncoderFallbackStep::Retry { delay_ms } => self.phase = CapturePhase::WaitingToRetry { until: Instant::now() + Duration::from_millis(delay_ms) },
            EncoderFallbackStep::NextCandidate { candidate } => {
                let detail = wanted.request.candidates.get(candidate).map(|spec| spec.encoder_name.to_string());
                self.net.send_message(&AgentToNetMessage::Notice(RemoteHostNotice { kind: RemoteHostNoticeKind::EncoderFallback, detail }));
                self.launch_current_candidate();
            }
            EncoderFallbackStep::EndSession => self.give_up(),
        }
    }

    fn give_up(&mut self) {
        if let Some(wanted) = self.wanted.take() {
            agent_log!("capture gave up: the last encoder candidate kept failing");
            (self.on_gave_up)(wanted.request_id);
        }
    }

    fn launch_current_candidate(&mut self) {
        let Some(wanted) = &self.wanted else { return };
        let Some(spec) = wanted.request.candidates.get(wanted.fallback.candidate()) else {
            return self.give_up();
        };
        let run = self.next_run;
        self.next_run += 1;
        match RunningCaptureChild::spawn(&wanted.request.tool, spec, run, self.net.clone(), self.events.clone()) {
            Ok(child) => {
                let first_frame_deadline = Some(Instant::now() + Duration::from_millis(ENCODER_FIRST_FRAME_TIMEOUT_MS));
                self.phase = CapturePhase::Running { child, first_frame_deadline };
            }
            Err(error) => {
                agent_log!("capture tool {} did not start: {error}", wanted.request.tool.display());
                // 실행 파일이 없거나 못 띄우는 것은 다시 해도 같고 인코더 탓도 아니다 — 재시도·다음 후보 없이 알리고 멈춘다.
                self.net.send_message(&AgentToNetMessage::Notice(RemoteHostNotice { kind: RemoteHostNoticeKind::CaptureToolMissing, detail: None }));
                self.net.send_message(&AgentToNetMessage::CaptureExited { code: None });
                self.wanted = None;
                self.phase = CapturePhase::Idle;
            }
        }
    }
}

struct RunningCaptureChild {
    run: u64,
    child: Child,
    output_pump: Option<JoinHandle<()>>,
}

impl RunningCaptureChild {
    fn spawn(tool: &Path, spec: &CaptureChildSpec, run: u64, net: NetFrameWriter, events: mpsc::Sender<CaptureSupervisorEvent>) -> io::Result<Self> {
        let child = capture_child_command(tool, &spec.args).spawn()?;
        agent_log!("capture child spawned pid={} encoder={}", child.id(), spec.encoder_name);
        #[cfg(test)]
        LAST_SPAWNED_CAPTURE_CHILD_PID.store(child.id(), std::sync::atomic::Ordering::SeqCst);
        // 여기부터는 실패해도 drop 이 자식을 거둔다.
        let mut running = Self { run, child, output_pump: None };
        let stdout = running.child.stdout.take().ok_or_else(|| io::Error::other("the capture child has no stdout pipe"))?;
        let pump = std::thread::Builder::new().name("gpv-capture-output".into()).spawn(move || pump_capture_output(stdout, run, &net, &events))?;
        running.output_pump = Some(pump);
        Ok(running)
    }

    /// 자식을 거두고 출력 읽기 스레드를 합류시킨다 — 돌아온 뒤에는 이 실행의 Video 프레임이 더 나가지 않는다.
    /// `exit_grace` 동안은 스스로 끝나기를 기다린다(종료 코드를 받으려고). 돌려주는 값은 스스로 끝났을 때의 코드다.
    fn reap(mut self, exit_grace: Duration) -> Option<i32> {
        let give_up_at = Instant::now() + exit_grace;
        let exited_by_itself = loop {
            match self.child.try_wait() {
                Ok(Some(status)) => break Some(status),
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
        exited_by_itself.and_then(|status| status.code())
    }

    /// 이미 끝난 자식에는 둘 다 아무 일도 하지 않는다.
    fn kill_and_wait(&mut self) {
        if let Err(error) = self.child.kill() {
            agent_log!("capture child {} was not killed: {error}", self.child.id());
        }
        if let Err(error) = self.child.wait() {
            agent_log!("capture child {} was not reaped: {error}", self.child.id());
        }
    }
}

impl Drop for RunningCaptureChild {
    // std 의 Child 는 drop 에서 죽이지 않는다 — 감독 스레드가 패닉으로 풀려도 자식을 남기지 않는다.
    fn drop(&mut self) {
        self.kill_and_wait();
    }
}

fn capture_child_command(tool: &Path, args: &[String]) -> Command {
    let mut command = Command::new(tool);
    // stderr 는 물려준다 — 인코더가 왜 안 열렸는지(드라이버 DLL 없음 등)가 도우미 로그에 남는다. 화면 내용은 stdout 으로만 간다.
    command.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::inherit());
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
fn kill_child_when_spawning_thread_dies(command: &mut Command) {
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
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    unsafe {
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if job.is_null() {
            return Err(io::Error::last_os_error());
        }
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let limits_len = std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32;
        let joined = SetInformationJobObject(job, JobObjectExtendedLimitInformation, std::ptr::addr_of!(limits).cast(), limits_len) != 0
            && AssignProcessToJobObject(job, GetCurrentProcess()) != 0;
        if !joined {
            let error = io::Error::last_os_error();
            // 이 프로세스가 잡에 들어가지 못했으므로 닫아도 아무도 죽지 않는다.
            CloseHandle(job);
            return Err(error);
        }
        Ok(job)
    }
}

fn pump_capture_output(mut stdout: ChildStdout, run: u64, net: &NetFrameWriter, events: &mpsc::Sender<CaptureSupervisorEvent>) {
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

    #[test]
    fn a_capture_tool_that_keeps_exiting_falls_back_then_gives_up() {
        let (net, written) = memory_net_writer();
        let (gave_up, wait_gave_up) = mpsc::channel();
        let mut supervisor = CaptureSupervisor::spawn_thread(net, || false, move |request_id| gave_up.send(request_id).expect("the test is still waiting")).unwrap();
        // 이 테스트 바이너리 자신을 캡쳐 도구로 쓴다: 모르는 옵션이라 프레임을 한 장도 못 내고 곧바로 끝난다.
        let dying_tool = std::env::current_exe().unwrap();
        let dying_spec = |encoder_name| CaptureChildSpec { encoder_name, args: vec!["--gpv-not-a-libtest-option".to_string()] };
        let started = Instant::now();
        let request_id = supervisor.start(CaptureRequest { tool: dying_tool, candidates: vec![dying_spec("first"), dying_spec("second")] });

        assert_eq!(wait_gave_up.recv_timeout(Duration::from_secs(60)), Ok(request_id));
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
    fn a_capture_that_ends_while_the_desktop_is_elsewhere_keeps_its_encoder_and_waits() {
        let (net, written) = memory_net_writer();
        let mut supervisor = CaptureSupervisor::spawn_thread(net, || true, |_| panic!("a screen saver is not an encoder failure")).unwrap();
        let dying_tool = std::env::current_exe().unwrap();
        let dying_spec = |encoder_name| CaptureChildSpec { encoder_name, args: vec!["--gpv-not-a-libtest-option".to_string()] };
        supervisor.start(CaptureRequest { tool: dying_tool, candidates: vec![dying_spec("first"), dying_spec("second")] });
        // 실패로 셌다면 이 사이에 후보를 넘기고(알림) 백오프 끝에 포기했다(3.7초)
        std::thread::sleep(Duration::from_millis(4_500));
        supervisor.stop_and_wait();

        let written = written_net_frames(&written);
        let messages = exited_frames(&written);
        assert!(messages.iter().all(|message| matches!(message, AgentToNetMessage::CaptureExited { .. })), "{messages:?}");
        // 1초마다 같은 후보로 다시 띄웠다
        assert!(messages.len() >= 3, "{messages:?}");
    }

    #[test]
    fn a_missing_capture_tool_is_reported_once_and_not_retried() {
        let (net, written) = memory_net_writer();
        let mut supervisor = CaptureSupervisor::spawn_thread(net, || false, |_| panic!("a tool that never started is not an encoder failure")).unwrap();
        let missing_tool = std::env::temp_dir().join("gpv-remote-agent-test-no-such-capture-tool");
        supervisor.start(CaptureRequest { tool: missing_tool, candidates: vec![CaptureChildSpec { encoder_name: "any", args: Vec::new() }] });
        // 정지 확인이 돌아왔으면 감독 스레드는 앞선 Start 를 이미 처리했다
        supervisor.stop_and_wait();
        std::thread::sleep(Duration::from_millis(300));
        supervisor.stop_and_wait();
        assert_eq!(
            written_net_frames(&written),
            [
                WrittenNetFrame::Message(AgentToNetMessage::Notice(RemoteHostNotice { kind: RemoteHostNoticeKind::CaptureToolMissing, detail: None })),
                WrittenNetFrame::Message(AgentToNetMessage::CaptureExited { code: None }),
            ]
        );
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
    fn capture_the_real_screen(tool: &Path, candidates: Vec<CaptureChildSpec>, capture_for: Duration) -> RealCaptureStatistics {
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
        supervisor.start(CaptureRequest { tool: tool.to_path_buf(), candidates });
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
            let FlvVideoItem::Frame { keyframe, ts_ms, data } = item else { panic!("{adopted_encoder}: a second avcC in one run") };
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

    /// 주 모니터를 품질 단마다, 후보 목록 그대로 한 번 · 마지막 후보(x264)만으로 한 번 잡는다(여섯 번 × 2.5초).
    /// 화면이 실제로 이 프로세스의 메모리를 지나가므로 평소에는 돌지 않는다: `cargo test -p gpv-remote-agent -- --ignored --nocapture the_real_primary_display`
    #[cfg(windows)]
    #[test]
    #[ignore = "captures the real screen"]
    fn the_real_primary_display_is_captured_as_flv_the_viewer_accepts() {
        use crate::desktop_backend::DesktopBackend;
        use gpv_remote_core::wire::{VIEWER_MAX_HEIGHT_DEFAULT, VIEWER_MAX_WIDTH_DEFAULT};
        const CAPTURE_FOR: Duration = Duration::from_millis(2_500);
        const HARDWARE_FPS_BY_RUNG: [usize; 3] = [60, 30, 15];
        let ffmpeg = std::env::var_os("GPV_REMOTE_TEST_FFMPEG").map_or_else(|| PathBuf::from(r"C:\ffmpeg\bin\ffmpeg.exe"), PathBuf::from);
        assert!(ffmpeg.is_file(), "no ffmpeg at {} (set GPV_REMOTE_TEST_FFMPEG to its path)", ffmpeg.display());
        // 세션을 열지 않는다(디스플레이 열거와 캡쳐 인자만 쓴다)
        let mut backend = DesktopBackend::for_this_os();
        let displays = backend.displays();
        let primary = displays.iter().find(|display| display.primary).unwrap_or_else(|| panic!("no primary display among {displays:?}"));
        println!("  capturing display {} of {}: {}x{}", primary.id, displays.len(), primary.width, primary.height);
        let viewer_box = crate::desktop_backend::ViewerCaptureBox { max_width: VIEWER_MAX_WIDTH_DEFAULT, max_height: VIEWER_MAX_HEIGHT_DEFAULT };
        for rung in 0..=2u8 {
            let software_only: Vec<_> = backend.capture_child_specs(primary.id, rung, viewer_box).into_iter().filter(|spec| spec.encoder_name == "libx264").collect();
            for candidates in [backend.capture_child_specs(primary.id, rung, viewer_box), software_only] {
                let candidate_names: Vec<&str> = candidates.iter().map(|spec| spec.encoder_name).collect();
                let run = capture_the_real_screen(&ffmpeg, candidates, CAPTURE_FOR);
                println!(
                    "  rung {rung} {candidate_names:?} -> {}: first frame after {:?}, {} frames, {} bytes of FLV, {}x{} {}",
                    run.adopted_encoder, run.first_frame_after, run.frames, run.flv_bytes, run.picture.0, run.picture.1, run.codec
                );
                // 열거한 크기가 물리 픽셀이 아니면(DPI 인식 선언이 빠지면) 여기서 어긋난다 — ddagrab 은 언제나 물리 픽셀을 낸다
                assert_eq!(run.picture, crate::capture_args::capture_frame_size(primary.width, primary.height, rung, viewer_box), "rung {rung} {}", run.adopted_encoder);
                // 고정 fps 후보는 화면이 멈춰 있어도 프레임을 낸다 — 첫 프레임 뒤 남은 시간의 절반은 채워야 한다. x264 는 화면이 변할 때만 낸다.
                let least_frames = if run.adopted_encoder == "libx264" {
                    1
                } else {
                    HARDWARE_FPS_BY_RUNG[usize::from(rung)] * CAPTURE_FOR.saturating_sub(run.first_frame_after).as_millis() as usize / 1_000 / 2
                };
                assert!(run.frames >= least_frames.max(1), "rung {rung} {}: {} frames, expected at least {least_frames}", run.adopted_encoder, run.frames);
            }
        }
    }
}
