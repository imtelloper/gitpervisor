//! SSH 세션을 터미널 칸에 끼우는 다리(설계 S-K2·§6) — `SshPty` 가 portable-pty 의 `MasterPty`·`Child` 를 구현하고
//! 블로킹 `Read`/`Write` 를 내준다. 그래서 `term_open` 은 "셸을 띄운다" 한 곳만 갈리고, 그 위의 리더 · 펌프 · 꼬리 ·
//! attach · resize · close · `term://exit` 는 한 줄도 바뀌지 않는다.
//!
//! 흐름: 접속 태스크(`tauri::async_runtime::spawn`) 하나가 세션의 수명을 가진다.
//! - 서버 출력 → 유한 `mpsc`(SSH_PTY_OUT_QUEUE) → 리더 스레드의 `Read` 가 `blocking_recv`. 큐가 차면 태스크가 채널을
//!   읽지 않는다 = SSH 창 흐름 제어로 서버까지 역압이 간다(PTY 의 파이프 역압과 같은 자리).
//! - 키 입력 · 크기 변경 → 명령 큐 → 태스크. 종료(`Child::kill`)는 `Notify` 로 태스크를 통째로 접는다 — 접속 · 묻는
//!   단계 어디에 있든 바로 끝난다.
//! - 접속 전(묻는 단계)에는 같은 두 큐를 터미널 프롬프터가 쓴다(안내문 출력 · 한 줄 입력, 비밀번호는 되비추지 않는다).
//! - 태스크가 끝나면 종료 코드를 남기고 출력 큐를 닫는다 → 리더가 EOF → 기존 코드가 `Child::wait()` 로 받는다.

use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{Arc, Condvar, Mutex};

use portable_pty::{Child, ChildKiller, ExitStatus, MasterPty, PtySize};
use russh::ChannelMsg;
use tauri::AppHandle;
use tokio::sync::{mpsc, Notify};

use super::ssh_connect::{ssh_connect, SshClientEnv, SshConnectError, SshPrompter, SshTarget};
use crate::error::{ErrorCode, IpcError};
use crate::i18n::text_ssh;

/// 서버 출력 큐 깊이 — 한 덩어리는 SSH 패킷(최대 32KB)이라 최악 2MB. PTY 쪽 PUMP_QUEUE 와 같은 계산이다.
const SSH_PTY_OUT_QUEUE: usize = 64;
/// 프롬프트 한 줄 상한 — 붙여넣기 폭탄이 메모리를 먹지 않게.
const SSH_LINE_MAX: usize = 4096;
/// 연결 오류로 끝났을 때의 종료 코드(OpenSSH `ssh` 와 같다).
const SSH_EXIT_ERROR: u32 = 255;

/// 프로세스가 없으므로 세션마다 **서로 다른 음수**를 pid 로 준다. 리더가 끝날 때 "내 pid 와 같은 엔트리만 지운다"는
/// 대조(terminal.rs)가 재접속 직후의 새 세션을 지우지 않게 하고, 음수라 프로세스 트리 종료(`pid > 0`)를 타지 않는다.
static SSH_PTY_NEXT_PID: AtomicI32 = AtomicI32::new(-1);

enum SshTermCmd {
    Input(Vec<u8>),
    Resize,
}

/// 마스터 · 자식 · 킬러가 함께 쥐는 것.
struct SshPtyShared {
    cmds: mpsc::UnboundedSender<SshTermCmd>,
    killed: Notify,
    size: Mutex<PtySize>,
    exit: Mutex<Option<u32>>,
    exit_cv: Condvar,
}

impl SshPtyShared {
    fn ssh_set_exit(&self, code: u32) {
        let mut exit = self.exit.lock().unwrap_or_else(|e| e.into_inner());
        if exit.is_none() {
            *exit = Some(code);
        }
        self.exit_cv.notify_all();
    }
}

/// 태스크가 패닉으로 끝나도 `Child::wait()` 가 영원히 막히지 않게 한다.
struct SshExitGuard(Arc<SshPtyShared>);

impl Drop for SshExitGuard {
    fn drop(&mut self) {
        self.0.ssh_set_exit(SSH_EXIT_ERROR);
    }
}

pub(crate) struct SshPtyOpened {
    pub master: Box<dyn MasterPty + Send>,
    pub child: Box<dyn Child + Send + Sync>,
    pub pid: i32,
    /// `TermOpened.shell` — 프런트는 이 이름이 pwsh·cmd 가 아니면 POSIX 셸 문법으로 명령을 만든다(원격 셸).
    pub program: String,
}

/// 저장된 호스트 id 로 SSH 세션을 띄운다 — 주소 · 키 경로는 저장 파일에서 읽는다(설계 S-K7, 프런트는 id 만 넘긴다).
pub(crate) fn ssh_pty_open_saved(app: &AppHandle, host_id: &str, size: PtySize) -> Result<SshPtyOpened, IpcError> {
    let host = super::ssh_hosts::ssh_host_get(app, host_id)
        .ok_or_else(|| IpcError::new(ErrorCode::NotFound, text_ssh::ssh_host_not_found(host_id)))?;
    let home = crate::claude_usage::home_dir()
        .ok_or_else(|| IpcError::new(ErrorCode::NotFound, text_ssh::ssh_home_not_found()))?;
    let target = SshTarget {
        label: host.label,
        host: host.host,
        port: host.port.unwrap_or(22),
        user: host.user,
        identity_file: host.identity_file.map(PathBuf::from),
    };
    let app = app.clone();
    let id = host_id.to_string();
    let on_connected = Box::new(move || {
        let now = chrono::Utc::now().timestamp_millis();
        if let Err(e) = super::ssh_hosts::ssh_host_mark_connected(&app, &id, now) {
            log::warn!("ssh last-connected not saved {id}: {}", e.message);
        }
    });
    Ok(ssh_pty_spawn(target, SshClientEnv::ssh_user_default(&home, host_id), size, on_connected))
}

/// 접속 태스크를 띄우고 곧바로 돌아온다 — 접속 중 · 묻는 것 · 실패 사유는 전부 터미널 출력으로 나온다.
pub(crate) fn ssh_pty_spawn(
    target: SshTarget,
    env: SshClientEnv,
    size: PtySize,
    on_connected: Box<dyn FnOnce() + Send>,
) -> SshPtyOpened {
    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
    let (out_tx, out_rx) = mpsc::channel(SSH_PTY_OUT_QUEUE);
    let shared = Arc::new(SshPtyShared {
        cmds: cmd_tx,
        killed: Notify::new(),
        size: Mutex::new(size),
        exit: Mutex::new(None),
        exit_cv: Condvar::new(),
    });
    let pid = SSH_PTY_NEXT_PID.fetch_sub(1, Ordering::Relaxed);
    {
        let shared = Arc::clone(&shared);
        tauri::async_runtime::spawn(async move {
            let guard = SshExitGuard(Arc::clone(&shared));
            let code = tokio::select! {
                code = ssh_pty_run(target, env, &shared, out_tx, cmd_rx, on_connected) => code,
                // 진행 중인 접속 · 프롬프트 · 채널 루프를 그 자리에서 버린다 — 핸들이 떨어지며 연결이 닫힌다.
                _ = shared.killed.notified() => SSH_EXIT_ERROR,
            };
            shared.ssh_set_exit(code);
            drop(guard);
        });
    }
    SshPtyOpened {
        master: Box::new(SshPtyMaster {
            shared: Arc::clone(&shared),
            reader: Mutex::new(Some(out_rx)),
        }),
        child: Box::new(SshPtyChild { shared, pid }),
        pid,
        program: "ssh".into(),
    }
}

/// 세션 하나. 돌려주는 값이 종료 코드다. 출력 큐(`out`)는 이 함수가 끝날 때 닫힌다 → 리더 EOF.
async fn ssh_pty_run(
    target: SshTarget,
    env: SshClientEnv,
    shared: &SshPtyShared,
    out: mpsc::Sender<Vec<u8>>,
    cmds: mpsc::UnboundedReceiver<SshTermCmd>,
    on_connected: Box<dyn FnOnce() + Send>,
) -> u32 {
    let mut prompter = SshTermPrompter {
        out,
        cmds,
        pending: Vec::new(),
        skip_lf: false,
    };
    prompter
        .ssh_say(&text_ssh::ssh_term_connecting(&target.label, &target.ssh_target_text(None)))
        .await;
    let connected = match ssh_connect(&target, &env, &mut prompter).await {
        Ok(c) => c,
        Err(SshConnectError::Cancelled) => {
            prompter.ssh_say(text_ssh::ssh_term_cancelled()).await;
            return SSH_EXIT_ERROR;
        }
        Err(SshConnectError::Failed(msg)) => {
            log::warn!("ssh connect failed {}: {}", target.ssh_target_text(None), msg.trim_end());
            prompter.ssh_say(&msg).await;
            return SSH_EXIT_ERROR;
        }
    };
    let where_ = target.ssh_target_text(Some(&connected.user));
    log::info!("ssh connected {where_}");
    on_connected();

    let SshTermPrompter { out, mut cmds, pending, .. } = prompter;
    let handle = connected.handle;
    // 크기는 지금 값을 쓴다 — 묻는 동안 온 resize 는 프롬프터가 흘렸다.
    let size = *shared.size.lock().unwrap_or_else(|e| e.into_inner());
    let opened = async {
        let ch = handle.channel_open_session().await?;
        ch.request_pty(false, "xterm-256color", u32::from(size.cols), u32::from(size.rows), 0, 0, &[])
            .await?;
        ch.request_shell(false).await?;
        Ok::<_, russh::Error>(ch)
    };
    let mut channel = match opened.await {
        Ok(ch) => ch,
        Err(e) => {
            log::warn!("ssh session open failed {where_}: {e}");
            ssh_term_write(&out, &text_ssh::ssh_term_session_failed(&e)).await;
            return SSH_EXIT_ERROR;
        }
    };
    // 프롬프트 뒤에 미리 친 것(타이핑이 접속보다 빨랐다)은 셸에게 넘긴다.
    if !pending.is_empty() {
        if let Err(e) = channel.data_bytes(pending).await {
            log::info!("ssh type-ahead not sent {where_}: {e}");
        }
    }

    // 종료 상태 없이 닫히면 OpenSSH 처럼 오류 코드.
    let mut code = SSH_EXIT_ERROR;
    loop {
        tokio::select! {
            msg = channel.wait() => match msg {
                Some(ChannelMsg::Data { data }) | Some(ChannelMsg::ExtendedData { data, .. }) => {
                    // 리더가 사라졌다 = 세션이 레지스트리에서 빠졌다. 더 읽을 이유가 없다.
                    if out.send(data.to_vec()).await.is_err() {
                        break;
                    }
                }
                Some(ChannelMsg::ExitStatus { exit_status }) => code = exit_status,
                Some(ChannelMsg::Close) | None => break,
                Some(_) => {}
            },
            cmd = cmds.recv() => match cmd {
                Some(SshTermCmd::Input(bytes)) => {
                    if let Err(e) = channel.data_bytes(bytes).await {
                        log::warn!("ssh write failed {where_}: {e}");
                        ssh_term_write(&out, &text_ssh::ssh_term_connection_lost(&e)).await;
                        break;
                    }
                }
                Some(SshTermCmd::Resize) => {
                    let s = *shared.size.lock().unwrap_or_else(|e| e.into_inner());
                    if let Err(e) = channel.window_change(u32::from(s.cols), u32::from(s.rows), 0, 0).await {
                        log::info!("ssh window_change failed {where_}: {e}");
                    }
                }
                // 마스터 · 자식이 모두 사라졌다 — 칸이 없다.
                None => break,
            },
        }
    }
    // 이미 끊긴 연결이면 실패한다 — 닫으려던 것이 이미 닫혔다.
    let _ = handle.disconnect(russh::Disconnect::ByApplication, "", "en").await;
    log::info!("ssh session ended {where_} code={code}");
    code
}

/// 안내문을 터미널 줄바꿈으로 바꿔 출력 큐에 넣는다. 큐가 닫혔으면(칸이 없다) 버린다.
async fn ssh_term_write(out: &mpsc::Sender<Vec<u8>>, text: &str) {
    let _ = out.send(text.replace('\n', "\r\n").into_bytes()).await;
}

// ── 터미널 안에서 묻는 프롬프터 ─────────────────────────────────────────────

struct SshTermPrompter {
    out: mpsc::Sender<Vec<u8>>,
    cmds: mpsc::UnboundedReceiver<SshTermCmd>,
    /// 한 줄을 끝낸 뒤 같은 입력 덩어리에 남은 것 — 다음 질문이나 셸이 받는다.
    pending: Vec<u8>,
    /// 직전 줄이 `\r` 로 끝났다 — 이어 오는 `\n` 하나는 같은 Enter 다(`\r\n` 붙여넣기).
    skip_lf: bool,
}

impl SshPrompter for SshTermPrompter {
    async fn ssh_say(&mut self, text: &str) {
        ssh_term_write(&self.out, text).await;
    }

    async fn ssh_ask(&mut self, prompt: &str, echo: bool) -> Option<String> {
        ssh_term_write(&self.out, prompt).await;
        let mut editor = SshLineEditor::new(echo, self.skip_lf);
        loop {
            let input = if self.pending.is_empty() {
                match self.cmds.recv().await? {
                    SshTermCmd::Input(bytes) => bytes,
                    // 크기는 shared 에 이미 있다 — 셸을 열 때 그 값을 쓴다.
                    SshTermCmd::Resize => continue,
                }
            } else {
                std::mem::take(&mut self.pending)
            };
            let step = editor.ssh_feed(&input);
            if !step.echo.is_empty() {
                let _ = self.out.send(step.echo).await;
            }
            match step.outcome {
                None => continue,
                Some(SshLineOutcome::Cancel) => return None,
                Some(SshLineOutcome::Done { line, ended_with_cr }) => {
                    self.pending = input[step.consumed..].to_vec();
                    self.skip_lf = ended_with_cr;
                    return Some(line);
                }
            }
        }
    }
}

#[derive(Debug, PartialEq)]
enum SshLineOutcome {
    Done { line: String, ended_with_cr: bool },
    Cancel,
}

struct SshLineStep {
    /// 화면에 되비출 것(비밀번호 칸이면 줄바꿈 · ^C 뿐).
    echo: Vec<u8>,
    outcome: Option<SshLineOutcome>,
    /// 이번 입력에서 쓴 바이트 수 — 줄이 끝났으면 나머지는 다음 몫이다.
    consumed: usize,
}

#[derive(Clone, Copy, PartialEq)]
enum SshEsc {
    None,
    Esc,
    /// CSI(`ESC [`) — 최종 바이트(0x40..=0x7e)까지 버린다.
    Csi,
    /// SS3(`ESC O`) — 다음 한 바이트를 버린다.
    Ss3,
}

/// 터미널 한 줄 읽기(순수) — Enter 로 끝, Backspace · Ctrl+U 로 지우기, Ctrl+C 로 취소, 화살표 등 이스케이프 시퀀스는 버린다.
/// `echo=false`(비밀번호)면 글자를 되비추지 않는다 — 그래서 MCP `read_terminal` 의 출력 꼬리에도 비밀이 남지 않는다.
struct SshLineEditor {
    echo: bool,
    buf: Vec<u8>,
    esc: SshEsc,
    skip_lf: bool,
}

impl SshLineEditor {
    fn new(echo: bool, skip_lf: bool) -> Self {
        Self {
            echo,
            buf: Vec::new(),
            esc: SshEsc::None,
            skip_lf,
        }
    }

    fn ssh_feed(&mut self, input: &[u8]) -> SshLineStep {
        let mut echo = Vec::new();
        for (i, &b) in input.iter().enumerate() {
            let skip_lf = std::mem::replace(&mut self.skip_lf, false);
            match self.esc {
                SshEsc::Esc => {
                    self.esc = match b {
                        b'[' => SshEsc::Csi,
                        b'O' => SshEsc::Ss3,
                        _ => SshEsc::None,
                    };
                    continue;
                }
                SshEsc::Csi => {
                    if (0x40..=0x7e).contains(&b) {
                        self.esc = SshEsc::None;
                    }
                    continue;
                }
                SshEsc::Ss3 => {
                    self.esc = SshEsc::None;
                    continue;
                }
                SshEsc::None => {}
            }
            match b {
                b'\n' if skip_lf => {}
                b'\r' | b'\n' => {
                    echo.extend_from_slice(b"\r\n");
                    return SshLineStep {
                        echo,
                        outcome: Some(SshLineOutcome::Done {
                            line: String::from_utf8_lossy(&self.buf).into_owned(),
                            ended_with_cr: b == b'\r',
                        }),
                        consumed: i + 1,
                    };
                }
                0x03 => {
                    echo.extend_from_slice(b"^C\r\n");
                    return SshLineStep {
                        echo,
                        outcome: Some(SshLineOutcome::Cancel),
                        consumed: i + 1,
                    };
                }
                0x7f | 0x08 => {
                    if self.ssh_pop_char() && self.echo {
                        echo.extend_from_slice(b"\x08 \x08");
                    }
                }
                0x15 => {
                    while self.ssh_pop_char() {
                        if self.echo {
                            echo.extend_from_slice(b"\x08 \x08");
                        }
                    }
                }
                0x1b => self.esc = SshEsc::Esc,
                b if b < 0x20 => {}
                b => {
                    if self.buf.len() < SSH_LINE_MAX {
                        self.buf.push(b);
                        if self.echo {
                            echo.push(b);
                        }
                    }
                }
            }
        }
        SshLineStep {
            echo,
            outcome: None,
            consumed: input.len(),
        }
    }

    /// 마지막 글자(UTF-8 한 글자)를 지운다. 지운 게 있으면 true.
    // ponytail: 화면에서는 한 칸만 지운다 — 한글처럼 두 칸짜리 글자는 반쯤 남아 보인다. 사용자 이름 · yes/no 칸이라 둔다.
    fn ssh_pop_char(&mut self) -> bool {
        let Some(mut last) = self.buf.pop() else {
            return false;
        };
        while last & 0xC0 == 0x80 {
            match self.buf.pop() {
                Some(b) => last = b,
                None => break,
            }
        }
        true
    }
}

// ── portable-pty 트레이트 구현 ───────────────────────────────────────────────

struct SshPtyMaster {
    shared: Arc<SshPtyShared>,
    reader: Mutex<Option<mpsc::Receiver<Vec<u8>>>>,
}

impl MasterPty for SshPtyMaster {
    fn resize(&self, size: PtySize) -> Result<(), anyhow::Error> {
        *self.shared.size.lock().unwrap_or_else(|e| e.into_inner()) = size;
        self.shared
            .cmds
            .send(SshTermCmd::Resize)
            .map_err(|_| anyhow::anyhow!(text_ssh::ssh_session_ended()))
    }

    fn get_size(&self) -> Result<PtySize, anyhow::Error> {
        Ok(*self.shared.size.lock().unwrap_or_else(|e| e.into_inner()))
    }

    fn try_clone_reader(&self) -> Result<Box<dyn Read + Send>, anyhow::Error> {
        let rx = self
            .reader
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
            .ok_or_else(|| anyhow::anyhow!(text_ssh::ssh_pty_reader_taken()))?;
        Ok(Box::new(SshPtyReader {
            rx,
            buf: Vec::new(),
            pos: 0,
        }))
    }

    fn take_writer(&self) -> Result<Box<dyn Write + Send>, anyhow::Error> {
        Ok(Box::new(SshPtyWriter {
            cmds: self.shared.cmds.clone(),
        }))
    }

    #[cfg(unix)]
    fn process_group_leader(&self) -> Option<libc::pid_t> {
        None
    }

    #[cfg(unix)]
    fn as_raw_fd(&self) -> Option<portable_pty::unix::RawFd> {
        None
    }
}

/// 리더 스레드(std) 전용 — `blocking_recv` 는 tokio 실행기 안에서 부르면 패닉한다. terminal.rs 의 리더는 전용 스레드다.
struct SshPtyReader {
    rx: mpsc::Receiver<Vec<u8>>,
    buf: Vec<u8>,
    pos: usize,
}

impl Read for SshPtyReader {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        while self.pos >= self.buf.len() {
            match self.rx.blocking_recv() {
                Some(chunk) => {
                    self.buf = chunk;
                    self.pos = 0;
                }
                None => return Ok(0),
            }
        }
        let n = out.len().min(self.buf.len() - self.pos);
        out[..n].copy_from_slice(&self.buf[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

/// 보내기만 하고 기다리지 않는다(무한 큐) — `term_write` 가 tokio 작업자 스레드에서 돌 수 있어 막히는 send 를 쓸 수 없다.
struct SshPtyWriter {
    cmds: mpsc::UnboundedSender<SshTermCmd>,
}

impl Write for SshPtyWriter {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        self.cmds
            .send(SshTermCmd::Input(data.to_vec()))
            .map_err(|_| std::io::Error::new(std::io::ErrorKind::BrokenPipe, text_ssh::ssh_session_ended()))?;
        Ok(data.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

struct SshPtyChild {
    shared: Arc<SshPtyShared>,
    pid: i32,
}

impl std::fmt::Debug for SshPtyChild {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "SshPtyChild({})", self.pid)
    }
}

impl Child for SshPtyChild {
    fn try_wait(&mut self) -> std::io::Result<Option<ExitStatus>> {
        Ok(self.shared.exit.lock().unwrap_or_else(|e| e.into_inner()).map(ExitStatus::with_exit_code))
    }

    fn wait(&mut self) -> std::io::Result<ExitStatus> {
        let mut exit = self.shared.exit.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if let Some(code) = *exit {
                return Ok(ExitStatus::with_exit_code(code));
            }
            exit = self.shared.exit_cv.wait(exit).unwrap_or_else(|e| e.into_inner());
        }
    }

    fn process_id(&self) -> Option<u32> {
        None
    }

    #[cfg(windows)]
    fn as_raw_handle(&self) -> Option<std::os::windows::io::RawHandle> {
        None
    }
}

impl ChildKiller for SshPtyChild {
    fn kill(&mut self) -> std::io::Result<()> {
        // notify_one 은 기다리는 쪽이 아직 없어도 허가를 남긴다 — 태스크가 select 에 닿기 전이어도 놓치지 않는다.
        self.shared.killed.notify_one();
        Ok(())
    }

    fn clone_killer(&self) -> Box<dyn ChildKiller + Send + Sync> {
        Box::new(SshPtyChild {
            shared: Arc::clone(&self.shared),
            pid: self.pid,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::ssh_connect::ssh_test_server::ssh_test_server_start;
    use super::*;
    use std::time::{Duration, Instant};

    fn ssh_feed_all(echo: bool, input: &[u8]) -> (SshLineStep, SshLineEditor) {
        let mut ed = SshLineEditor::new(echo, false);
        let step = ed.ssh_feed(input);
        (step, ed)
    }

    #[test]
    fn ssh_line_editor_echo_and_backspace() {
        let (step, _) = ssh_feed_all(true, b"yez\x7fs\r");
        assert_eq!(
            step.outcome,
            Some(SshLineOutcome::Done { line: "yes".into(), ended_with_cr: true })
        );
        assert_eq!(step.echo, b"yez\x08 \x08s\r\n");
    }

    #[test]
    fn ssh_line_editor_password_is_not_echoed() {
        let (step, _) = ssh_feed_all(false, b"s3cret\x08t\r");
        assert_eq!(
            step.outcome,
            Some(SshLineOutcome::Done { line: "s3cret".into(), ended_with_cr: true })
        );
        assert_eq!(step.echo, b"\r\n", "only the line break, never the secret");
    }

    #[test]
    fn ssh_line_editor_ctrl_c_cancels_and_escape_sequences_are_dropped() {
        let (step, _) = ssh_feed_all(true, b"ab\x1b[D\x1bOAc\x03rest");
        assert_eq!(step.outcome, Some(SshLineOutcome::Cancel));
        assert_eq!(step.echo, b"abc^C\r\n");
        assert_eq!(step.consumed, 10);
    }

    #[test]
    fn ssh_line_editor_partial_input_ctrl_u_utf8_and_crlf() {
        let mut ed = SshLineEditor::new(true, false);
        let s1 = ed.ssh_feed("가나".as_bytes());
        assert_eq!(s1.outcome, None);
        let s2 = ed.ssh_feed(b"\x7f");
        assert_eq!(s2.echo, b"\x08 \x08");
        let s3 = ed.ssh_feed(b"\x15x\r\nnext");
        assert_eq!(s3.outcome, Some(SshLineOutcome::Done { line: "x".into(), ended_with_cr: true }));
        assert_eq!(s3.consumed, 3);
        // \r\n 의 \n 은 다음 줄의 Enter 가 아니다.
        let mut next = SshLineEditor::new(true, true);
        let s4 = next.ssh_feed(b"\nnext\r");
        assert_eq!(s4.outcome, Some(SshLineOutcome::Done { line: "next".into(), ended_with_cr: true }));
    }

    /// 리더 스레드처럼 출력을 모은다.
    fn ssh_collect(mut reader: Box<dyn Read + Send>) -> (Arc<Mutex<Vec<u8>>>, std::thread::JoinHandle<()>) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&seen);
        let t = std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => sink.lock().unwrap_or_else(|e| e.into_inner()).extend_from_slice(&buf[..n]),
                }
            }
        });
        (seen, t)
    }

    fn ssh_wait_for(seen: &Mutex<Vec<u8>>, needle: &str) {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            let text = String::from_utf8_lossy(&seen.lock().unwrap_or_else(|e| e.into_inner())).into_owned();
            if text.contains(needle) {
                return;
            }
            assert!(Instant::now() < deadline, "timed out waiting for {needle:?}; got:\n{text}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn ssh_spawn_to(port: u16, kh: &std::path::Path, connected: Arc<std::sync::atomic::AtomicBool>) -> SshPtyOpened {
        let target = SshTarget {
            label: "t".into(),
            host: "127.0.0.1".into(),
            port,
            user: None,
            identity_file: None,
        };
        let env = SshClientEnv {
            known_hosts: kh.to_path_buf(),
            default_identities: Vec::new(),
            use_agent: false,
            secrets: None,
        };
        let size = PtySize { rows: 24, cols: 80, pixel_width: 0, pixel_height: 0 };
        ssh_pty_spawn(target, env, size, Box::new(move || connected.store(true, Ordering::SeqCst)))
    }

    /// 실제 접속 전체: 호스트 키 질문 → 사용자 이름 → 비밀번호 → PTY → 에코 왕복 → 크기 변경 → 종료 코드.
    #[test]
    fn ssh_pty_full_session_against_test_server() {
        let srv = ssh_test_server_start();
        let dir = tempfile::tempdir().expect("tempdir");
        let kh = dir.path().join("known_hosts");
        let connected = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let mut o = ssh_spawn_to(srv.port, &kh, Arc::clone(&connected));
        assert!(o.pid < 0, "ssh sessions get negative pids");
        let (seen, collector) = ssh_collect(o.master.try_clone_reader().expect("reader"));
        let mut w = o.master.take_writer().expect("writer");

        ssh_wait_for(&seen, "(yes/no)");
        w.write_all(b"yes\r").expect("write");
        ssh_wait_for(&seen, &text_ssh::ssh_term_ask_user("127.0.0.1"));
        w.write_all(b"tester\r").expect("write");
        ssh_wait_for(&seen, &text_ssh::ssh_term_password_prompt("tester", "127.0.0.1"));
        w.write_all(b"secret\r").expect("write");
        ssh_wait_for(&seen, "WELCOME");
        assert!(connected.load(Ordering::SeqCst));
        assert_eq!(
            *srv.state.pty.lock().unwrap_or_else(|e| e.into_inner()),
            Some(("xterm-256color".to_string(), 80, 24))
        );

        w.write_all(b"ping-123").expect("write");
        ssh_wait_for(&seen, "ping-123");

        o.master
            .resize(PtySize { rows: 40, cols: 100, pixel_width: 0, pixel_height: 0 })
            .expect("resize");
        let deadline = Instant::now() + Duration::from_secs(10);
        while *srv.state.window.lock().unwrap_or_else(|e| e.into_inner()) != Some((100, 40)) {
            assert!(Instant::now() < deadline, "window_change did not reach the server");
            std::thread::sleep(Duration::from_millis(20));
        }

        w.write_all(b"exit\r").expect("write");
        collector.join().expect("collector");
        assert_eq!(o.child.wait().expect("wait").exit_code(), 7);

        let out = String::from_utf8_lossy(&seen.lock().unwrap_or_else(|e| e.into_inner())).into_owned();
        assert!(!out.contains("secret"), "the password must never reach the output:\n{out}");
        let learned = std::fs::read_to_string(&kh).expect("known_hosts learned");
        // russh 는 파일이 줄바꿈으로 끝나지 않으면(빈 파일 포함) 빈 줄을 먼저 쓴다 — 줄 단위로 본다.
        let prefix = format!("[127.0.0.1]:{} ssh-ed25519 ", srv.port);
        assert!(learned.lines().any(|l| l.starts_with(&prefix)), "{learned}");
    }

    /// terminal.rs 의 `terminate()` 는 음수 pid 면 `child.kill()` 만 부른다 — 그것만으로 세션이 닫히고 리더가 EOF 를 받아야 한다.
    #[test]
    fn ssh_pty_kill_closes_session_while_prompting() {
        let srv = ssh_test_server_start();
        let dir = tempfile::tempdir().expect("tempdir");
        let kh = dir.path().join("known_hosts");
        let mut o = ssh_spawn_to(srv.port, &kh, Arc::new(std::sync::atomic::AtomicBool::new(false)));
        let (seen, collector) = ssh_collect(o.master.try_clone_reader().expect("reader"));
        ssh_wait_for(&seen, "(yes/no)");

        o.child.kill().expect("kill");
        collector.join().expect("reader reached EOF after kill");
        assert_eq!(o.child.wait().expect("wait").exit_code(), SSH_EXIT_ERROR);
        assert!(o.child.try_wait().expect("try_wait").is_some());
        // 죽은 세션에 쓰기 · 크기 변경은 오류로 알린다(삼키지 않는다).
        let mut w = o.master.take_writer().expect("writer");
        let deadline = Instant::now() + Duration::from_secs(5);
        while w.write_all(b"x").is_ok() {
            assert!(Instant::now() < deadline, "writes keep succeeding after the session ended");
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(srv.state.auth_attempts.load(std::sync::atomic::Ordering::SeqCst), 0);
    }
}
