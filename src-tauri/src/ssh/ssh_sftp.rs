//! SFTP 세션(설계 DOCS/ssh-manager-design.md §7 S2) — `ssh_connect` 로 붙어(호스트 키 판정 · known_hosts · 인증 순서가
//! 터미널과 한 벌이다) `sftp` 서브시스템 채널 위에 russh-sftp 클라이언트를 올린다. 묻는 일은 파일 창의 대화상자로 —
//! `SshDialogPrompter` 가 `FmPromptRequest` 를 창에 보내고 `fm_prompt_answer` 를 기다린다.
//!
//! 비밀번호 · 패스프레이즈는 로그에 남기지 않는다 — 질문의 답은 이 모듈의 oneshot 을 지나 인증 코드로만 간다.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

use russh::client;
use russh::ChannelMsg;
use russh_sftp::client::SftpSession;
use serde::Serialize;
use tokio::sync::oneshot;

use super::ssh_connect::{ssh_connect, SshClientEnv, SshClientHandler, SshConnectError, SshPrompter, SshTarget, SSH_CONNECT_TIMEOUT};
use crate::error::{ErrorCode, IpcError};
use crate::i18n::text_file_manager;

/// TS `FmPromptRequest`(src/lib/ipc.ts). hostKey 의 답은 "yes" | "no", secret 은 가려서 받는다.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FmPromptRequest {
    pub prompt_id: String,
    pub kind: FmPromptKind,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum FmPromptKind {
    HostKey,
    Secret,
    Text,
}

struct SshFmPendingPrompt {
    /// 질문을 띄운 창 — 그 창만 답할 수 있고, 그 창이 닫히면 질문도 사라진다.
    owner: String,
    reply: oneshot::Sender<Option<String>>,
}

static SSH_FM_PROMPTS: LazyLock<Mutex<HashMap<String, SshFmPendingPrompt>>> = LazyLock::new(Default::default);

fn ssh_fm_prompts() -> std::sync::MutexGuard<'static, HashMap<String, SshFmPendingPrompt>> {
    SSH_FM_PROMPTS.lock().unwrap_or_else(|e| e.into_inner())
}

/// `fm_prompt_answer`. 이미 사라진 질문(접속을 접었다 · 다른 답이 먼저 왔다)이면 할 일이 없다.
pub(crate) fn ssh_fm_prompt_answer(owner: &str, prompt_id: &str, answer: Option<String>) -> Result<(), IpcError> {
    let mut prompts = ssh_fm_prompts();
    match prompts.get(prompt_id) {
        None => return Ok(()),
        Some(p) if p.owner != owner => {
            return Err(IpcError::new(ErrorCode::PermissionDenied, text_file_manager::fm_prompt_not_yours()))
        }
        Some(_) => {}
    }
    if let Some(p) = prompts.remove(prompt_id) {
        // 묻던 접속이 그새 끝났다 — 받을 곳이 없다.
        let _ = p.reply.send(answer);
    }
    Ok(())
}

/// 그 창의 질문을 전부 취소한다(창이 닫혔다 · 다시 열기를 눌렀다) — 기다리던 접속은 Cancelled 로 끝난다.
pub(crate) fn ssh_fm_prompts_cancel(owner: &str) {
    // 보낸 쪽을 떨어뜨리면 기다리던 쪽이 Err 를 받는다 = 취소.
    ssh_fm_prompts().retain(|_, p| p.owner != owner);
}

/// 접속 future 가 중간에 버려져도 질문이 장부에 남지 않게 한다.
struct SshFmPromptGuard(String);

impl Drop for SshFmPromptGuard {
    fn drop(&mut self) {
        ssh_fm_prompts().remove(&self.0);
    }
}

/// 파일 창 대화상자로 묻는 프롬프터. 안내문(`ssh_say` — 배너 · "비밀번호가 틀렸습니다")은 모아 두었다가 다음 질문 앞에 붙인다.
pub(crate) struct SshDialogPrompter<F> {
    owner: String,
    send: F,
    notes: String,
}

impl<F: FnMut(FmPromptRequest) -> bool + Send> SshDialogPrompter<F> {
    /// `send` = 질문을 창으로 보낸다(Channel). false = 창이 받지 못했다 → 취소로 본다.
    pub fn new(owner: &str, send: F) -> Self {
        Self {
            owner: owner.to_string(),
            send,
            notes: String::new(),
        }
    }

    async fn ssh_dialog_ask(&mut self, prompt: &str, kind: FmPromptKind) -> Option<String> {
        let prompt_id = uuid::Uuid::new_v4().to_string();
        let (tx, rx) = oneshot::channel();
        ssh_fm_prompts().insert(
            prompt_id.clone(),
            SshFmPendingPrompt {
                owner: self.owner.clone(),
                reply: tx,
            },
        );
        let _guard = SshFmPromptGuard(prompt_id.clone());
        let message = format!("{}{}", std::mem::take(&mut self.notes), prompt).trim().to_string();
        if !(self.send)(FmPromptRequest { prompt_id, kind, message }) {
            return None;
        }
        // Err = 창이 닫혀 질문이 취소됐다.
        rx.await.ok().flatten()
    }
}

impl<F: FnMut(FmPromptRequest) -> bool + Send> SshPrompter for SshDialogPrompter<F> {
    async fn ssh_say(&mut self, text: &str) {
        self.notes.push_str(text);
    }

    async fn ssh_ask(&mut self, prompt: &str, echo: bool) -> Option<String> {
        let kind = if echo { FmPromptKind::Text } else { FmPromptKind::Secret };
        self.ssh_dialog_ask(prompt, kind).await
    }

    async fn ssh_confirm_host_key(&mut self, prompt: &str) -> Option<String> {
        self.ssh_dialog_ask(prompt, FmPromptKind::HostKey).await
    }
}

pub(crate) struct SshSftpConnected {
    pub handle: client::Handle<SshClientHandler>,
    pub sftp: SftpSession,
    pub user: String,
}

/// 접속 → 인증 → `sftp` 서브시스템 → SFTP 초기화. keepalive · 접속 시한은 터미널(ssh_connect)과 같다.
pub(crate) async fn ssh_sftp_open<P: SshPrompter>(
    target: &SshTarget,
    env: &SshClientEnv,
    prompter: &mut P,
) -> Result<SshSftpConnected, SshConnectError> {
    let connected = ssh_connect(target, env, prompter).await?;
    let unavailable = |e: &dyn std::fmt::Display| SshConnectError::Failed(text_file_manager::fm_sftp_unavailable(e));
    let opened = async {
        let mut ch = connected.handle.channel_open_session().await.map_err(|e| unavailable(&e))?;
        ch.request_subsystem(true, "sftp").await.map_err(|e| unavailable(&e))?;
        // 요청은 답을 기다리지 않고 돌아온다 — 서버가 거절하면(sftp 서브시스템이 꺼진 서버) 여기서 안다.
        loop {
            match ch.wait().await {
                Some(ChannelMsg::Success) => break,
                Some(ChannelMsg::Failure) => return Err(unavailable(&"subsystem request refused")),
                Some(ChannelMsg::Close) | Some(ChannelMsg::Eof) | None => return Err(unavailable(&"channel closed")),
                Some(_) => {}
            }
        }
        Ok(ch)
    };
    let ch = match tokio::time::timeout(SSH_CONNECT_TIMEOUT, opened).await {
        Ok(r) => r?,
        Err(_) => return Err(unavailable(&format!("timeout {}s", SSH_CONNECT_TIMEOUT.as_secs()))),
    };
    let sftp = SftpSession::new(ch.into_stream()).await.map_err(|e| unavailable(&e))?;
    Ok(SshSftpConnected {
        handle: connected.handle,
        sftp,
        user: connected.user,
    })
}

/// 테스트 안 SFTP 서버의 파일시스템 — 임시 폴더 `root` 를 `/` 로 보인다. `fakes`(`(폴더, 이름)`)는 그 폴더를 나열할 때
/// 덧붙이는 가짜 항목이다(`../escape.txt` 처럼 실제로 만들 수 없는 이름을 주는 서버를 꾸민다). 내용은 `b"evil"`.
#[cfg(test)]
pub(crate) mod ssh_sftp_test_fs {
    use std::collections::HashMap;
    use std::io::{Read, Seek, SeekFrom, Write};
    use std::path::PathBuf;

    use russh::server::Msg;
    use russh::Channel;
    use russh_sftp::protocol::{
        Attrs, Data, File, FileAttributes, Handle, Name, OpenFlags, SftpHandle, SftpString, Status, StatusCode, Version,
    };

    pub const SSH_SFTP_TEST_FAKE_BYTES: &[u8] = b"evil";

    enum SshSftpTestHandle {
        File(std::fs::File),
        Fake,
        Dir(Option<Vec<File>>),
    }

    struct SshSftpTestFs {
        root: PathBuf,
        fakes: Vec<(String, String)>,
        handles: HashMap<Vec<u8>, SshSftpTestHandle>,
        next: u64,
    }

    pub async fn ssh_sftp_test_serve(channel: Channel<Msg>, root: PathBuf, fakes: Vec<(String, String)>) {
        let fs = SshSftpTestFs {
            root,
            fakes,
            handles: HashMap::new(),
            next: 0,
        };
        russh_sftp::server::run(channel.into_stream(), fs).await;
    }

    fn ok(id: u32) -> Status {
        Status {
            id,
            status_code: StatusCode::Ok,
            error_message: "Ok".into(),
            language_tag: "en-US".into(),
        }
    }

    fn io_status(e: std::io::Error) -> StatusCode {
        match e.kind() {
            std::io::ErrorKind::NotFound => StatusCode::NoSuchFile,
            std::io::ErrorKind::PermissionDenied => StatusCode::PermissionDenied,
            _ => StatusCode::Failure,
        }
    }

    fn fake_attrs() -> FileAttributes {
        let mut a = FileAttributes {
            size: Some(SSH_SFTP_TEST_FAKE_BYTES.len() as u64),
            permissions: Some(0o644),
            mtime: Some(1),
            atime: Some(1),
            ..Default::default()
        };
        a.set_regular(true);
        a
    }

    impl SshSftpTestFs {
        fn resolve(&self, wire: &SftpString) -> Result<PathBuf, StatusCode> {
            let s = wire.to_str().map_err(|_| StatusCode::NoSuchFile)?;
            let mut p = self.root.clone();
            for c in s.split('/') {
                match c {
                    "" | "." => {}
                    ".." => return Err(StatusCode::PermissionDenied),
                    c => p.push(c),
                }
            }
            Ok(p)
        }

        fn is_fake(&self, wire: &SftpString) -> bool {
            let s = wire.to_string_lossy();
            self.fakes.iter().any(|(d, n)| format!("{}/{n}", d.trim_end_matches('/')) == s)
        }

        fn new_handle(&mut self, h: SshSftpTestHandle) -> String {
            self.next += 1;
            let id = self.next.to_string();
            self.handles.insert(id.clone().into_bytes(), h);
            id
        }

        fn stat_any(&self, path: SftpString, follow: bool) -> Result<FileAttributes, StatusCode> {
            if self.is_fake(&path) {
                return Ok(fake_attrs());
            }
            let p = self.resolve(&path)?;
            let meta = if follow { std::fs::metadata(&p) } else { std::fs::symlink_metadata(&p) };
            meta.map(|m| FileAttributes::from(&m)).map_err(io_status)
        }
    }

    impl russh_sftp::server::Handler for SshSftpTestFs {
        type Error = StatusCode;

        fn unimplemented(&self) -> Self::Error {
            StatusCode::OpUnsupported
        }

        async fn init(&mut self, _version: u32, _ext: HashMap<String, String>) -> Result<Version, Self::Error> {
            Ok(Version::new())
        }

        async fn realpath(&mut self, id: u32, path: SftpString) -> Result<Name, Self::Error> {
            let s = path.to_string_lossy();
            let out = if s.is_empty() || s == "." { "/".to_string() } else { s.into_owned() };
            Ok(Name {
                id,
                files: vec![File::dummy(out)],
            })
        }

        async fn stat(&mut self, id: u32, path: SftpString) -> Result<Attrs, Self::Error> {
            Ok(Attrs { id, attrs: self.stat_any(path, true)? })
        }

        async fn lstat(&mut self, id: u32, path: SftpString) -> Result<Attrs, Self::Error> {
            Ok(Attrs { id, attrs: self.stat_any(path, false)? })
        }

        async fn opendir(&mut self, id: u32, path: SftpString) -> Result<Handle, Self::Error> {
            let dir = self.resolve(&path)?;
            let mut files = Vec::new();
            for e in std::fs::read_dir(&dir).map_err(io_status)? {
                let e = e.map_err(io_status)?;
                let meta = std::fs::symlink_metadata(e.path()).map_err(io_status)?;
                files.push(File::new(e.file_name().to_string_lossy().into_owned(), FileAttributes::from(&meta)));
            }
            let here = path.to_string_lossy().trim_end_matches('/').to_string();
            for (d, n) in &self.fakes {
                if d.trim_end_matches('/') == here {
                    files.push(File::new(n.clone(), fake_attrs()));
                }
            }
            let h = self.new_handle(SshSftpTestHandle::Dir(Some(files)));
            Ok(Handle { id, handle: h.into() })
        }

        async fn readdir(&mut self, id: u32, handle: SftpHandle) -> Result<Name, Self::Error> {
            match self.handles.get_mut(handle.as_bytes()) {
                Some(SshSftpTestHandle::Dir(files)) => match files.take() {
                    Some(files) => Ok(Name { id, files }),
                    None => Err(StatusCode::Eof),
                },
                _ => Err(StatusCode::Failure),
            }
        }

        async fn open(&mut self, id: u32, filename: SftpString, pflags: OpenFlags, _attrs: FileAttributes) -> Result<Handle, Self::Error> {
            if self.is_fake(&filename) {
                let h = self.new_handle(SshSftpTestHandle::Fake);
                return Ok(Handle { id, handle: h.into() });
            }
            let p = self.resolve(&filename)?;
            let f = if pflags.contains(OpenFlags::WRITE) {
                std::fs::OpenOptions::new()
                    .write(true)
                    .create(pflags.contains(OpenFlags::CREATE))
                    .truncate(pflags.contains(OpenFlags::TRUNCATE))
                    .open(&p)
            } else {
                std::fs::File::open(&p)
            }
            .map_err(io_status)?;
            let h = self.new_handle(SshSftpTestHandle::File(f));
            Ok(Handle { id, handle: h.into() })
        }

        async fn read(&mut self, id: u32, handle: SftpHandle, offset: u64, len: u32) -> Result<Data, Self::Error> {
            let data = match self.handles.get_mut(handle.as_bytes()) {
                Some(SshSftpTestHandle::Fake) => SSH_SFTP_TEST_FAKE_BYTES.iter().skip(offset as usize).copied().collect(),
                Some(SshSftpTestHandle::File(f)) => {
                    f.seek(SeekFrom::Start(offset)).map_err(io_status)?;
                    let mut buf = vec![0u8; len as usize];
                    let n = f.read(&mut buf).map_err(io_status)?;
                    buf.truncate(n);
                    buf
                }
                _ => return Err(StatusCode::Failure),
            };
            if data.is_empty() {
                return Err(StatusCode::Eof);
            }
            Ok(Data { id, data })
        }

        async fn write(&mut self, id: u32, handle: SftpHandle, offset: u64, data: Vec<u8>) -> Result<Status, Self::Error> {
            match self.handles.get_mut(handle.as_bytes()) {
                Some(SshSftpTestHandle::File(f)) => {
                    f.seek(SeekFrom::Start(offset)).map_err(io_status)?;
                    f.write_all(&data).map_err(io_status)?;
                    Ok(ok(id))
                }
                _ => Err(StatusCode::Failure),
            }
        }

        async fn close(&mut self, id: u32, handle: SftpHandle) -> Result<Status, Self::Error> {
            self.handles.remove(handle.as_bytes());
            Ok(ok(id))
        }

        async fn mkdir(&mut self, id: u32, path: SftpString, _attrs: FileAttributes) -> Result<Status, Self::Error> {
            std::fs::create_dir(self.resolve(&path)?).map_err(io_status)?;
            Ok(ok(id))
        }

        async fn rmdir(&mut self, id: u32, path: SftpString) -> Result<Status, Self::Error> {
            std::fs::remove_dir(self.resolve(&path)?).map_err(io_status)?;
            Ok(ok(id))
        }

        async fn remove(&mut self, id: u32, filename: SftpString) -> Result<Status, Self::Error> {
            std::fs::remove_file(self.resolve(&filename)?).map_err(io_status)?;
            Ok(ok(id))
        }

        /// OpenSSH 처럼 대상이 있으면 거절한다(SFTP v3 rename) — 덮어쓰기 경로(지우고 옮기기)를 테스트가 지나게.
        async fn rename(&mut self, id: u32, oldpath: SftpString, newpath: SftpString) -> Result<Status, Self::Error> {
            let (from, to) = (self.resolve(&oldpath)?, self.resolve(&newpath)?);
            if std::fs::symlink_metadata(&to).is_ok() {
                return Err(StatusCode::Failure);
            }
            std::fs::rename(from, to).map_err(io_status)?;
            Ok(ok(id))
        }

        async fn setstat(&mut self, id: u32, path: SftpString, attrs: FileAttributes) -> Result<Status, Self::Error> {
            let p = self.resolve(&path)?;
            if let Some(m) = attrs.mtime {
                let f = std::fs::OpenOptions::new().write(true).open(&p).map_err(io_status)?;
                f.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(u64::from(m)))
                    .map_err(io_status)?;
            }
            Ok(ok(id))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ssh_dialog_prompter_routes_answers_to_the_owner_window_only() {
        let sent = std::sync::Arc::new(Mutex::new(Vec::<FmPromptRequest>::new()));
        let sink = std::sync::Arc::clone(&sent);
        let mut p = SshDialogPrompter::new("doc-fm-prompt-a", move |r| {
            sink.lock().unwrap_or_else(|e| e.into_inner()).push(r);
            true
        });
        let answered = tauri::async_runtime::block_on(async {
            p.ssh_say("banner\n").await;
            let ask = p.ssh_ask("Password: ", false);
            tokio::pin!(ask);
            // 질문이 나갈 때까지 돌린다.
            let id = loop {
                tokio::select! {
                    _ = &mut ask => panic!("answered before anyone replied"),
                    _ = tokio::time::sleep(std::time::Duration::from_millis(5)) => {}
                }
                if let Some(r) = sent.lock().unwrap_or_else(|e| e.into_inner()).first() {
                    break r.prompt_id.clone();
                }
            };
            let wrong = ssh_fm_prompt_answer("doc-fm-prompt-b", &id, Some("x".into())).unwrap_err();
            assert_eq!(wrong.code, ErrorCode::PermissionDenied);
            ssh_fm_prompt_answer("doc-fm-prompt-a", &id, Some("pw".into())).unwrap();
            ask.await
        });
        assert_eq!(answered.as_deref(), Some("pw"));
        let req = sent.lock().unwrap_or_else(|e| e.into_inner())[0].clone();
        assert_eq!(req.kind, FmPromptKind::Secret);
        assert_eq!(req.message, "banner\nPassword:");
        assert!(ssh_fm_prompts().get(&req.prompt_id).is_none());
    }

    #[test]
    fn ssh_dialog_prompter_is_cancelled_when_its_window_closes() {
        let mut p = SshDialogPrompter::new("doc-fm-prompt-c", |_| true);
        let answer = tauri::async_runtime::block_on(async {
            let ask = p.ssh_confirm_host_key("trust?");
            tokio::pin!(ask);
            tokio::select! {
                _ = &mut ask => panic!("answered before anyone replied"),
                _ = tokio::time::sleep(std::time::Duration::from_millis(20)) => {}
            }
            ssh_fm_prompts_cancel("doc-fm-prompt-c");
            ask.await
        });
        assert_eq!(answer, None);
    }
}
