//! 원격 = SSH 서버(SFTP) — 접속은 ssh/ssh_sftp.rs, 여기는 파일 창이 쓰는 모양으로 잇는다: 나열 · 새 폴더 · 이름 바꾸기 ·
//! 영구 삭제(설계 F7 — SFTP 에는 휴지통이 없다) · 전송이 쓰는 몇 가지(transfer_run.rs).
//!
//! 경로는 원격 표기(`FmPathStyle`)로 받고 SFTP 선 위로는 `fm_native_to_wire` 로 바꿔 보낸다(transfer_plan.rs 머리 주석).

use std::path::PathBuf;
use std::sync::Arc;

use russh::client;
use russh_sftp::client::error::Error as SftpError;
use russh_sftp::client::SftpSession;
use russh_sftp::protocol::{FileAttributes, FileType, SftpString, StatusCode};
use tauri::ipc::Channel;
use tauri::AppHandle;
use tokio_util::sync::CancellationToken;

use super::transfer_plan::{fm_native_to_wire, fm_path_style_from_wire_home, fm_remote_join, fm_remote_name, fm_remote_parent, fm_wire_to_native, FmDestStat, FmWalkKind, FM_WALK_MAX_ENTRIES};
use super::{FileManagerRemote, FmEntry, FmEntryKind, FmPathStyle, FmRemoteInfo};
use crate::commands::validate_new_name;
use crate::error::{ErrorCode, IpcError};
use crate::i18n::{text_file_manager, text_files, text_ssh};
use crate::ssh::ssh_connect::{SshClientEnv, SshClientHandler, SshConnectError, SshTarget};
use crate::ssh::ssh_sftp::{ssh_sftp_open, FmPromptRequest, SshDialogPrompter};

pub(crate) struct FmSshRemote {
    /// 쥐고 있어야 세션이 산다 — 떨어지면 연결이 닫힌다.
    handle: client::Handle<SshClientHandler>,
    pub(crate) sftp: SftpSession,
    pub(crate) style: FmPathStyle,
    pub(crate) info: FmRemoteInfo,
}

/// `fm_remote_open(Ssh)` — 저장된 호스트로 붙는다(주소 · 키 경로는 저장 파일에서 읽는다, ssh 설계 S-K7).
pub(crate) async fn fm_ssh_open(
    app: &AppHandle,
    owner: &str,
    remote: &FileManagerRemote,
    host_id: &str,
    on_prompt: Channel<FmPromptRequest>,
) -> Result<FmRemoteInfo, IpcError> {
    let host = crate::ssh::ssh_hosts::ssh_host_get(app, host_id)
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
    let seq = super::fm_open_begin(owner);
    // 창이 받지 못하면(닫히는 중) 질문은 취소로 끝난다.
    let mut prompter = SshDialogPrompter::new(owner, move |req| on_prompt.send(req).is_ok());
    let connected = match ssh_sftp_open(&target, &SshClientEnv::ssh_user_default(&home, host_id), &mut prompter).await {
        Ok(c) => c,
        Err(SshConnectError::Cancelled) => {
            return Err(IpcError::new(ErrorCode::Cancelled, text_file_manager::fm_connect_cancelled()))
        }
        Err(SshConnectError::Failed(msg)) => {
            log::warn!("[file-manager] sftp connect failed {}: {}", target.ssh_target_text(None), msg.trim_end());
            return Err(IpcError::new(ErrorCode::Network, msg.trim_end()));
        }
    };
    let where_ = target.ssh_target_text(Some(&connected.user));
    let conn = Arc::new(FmSshRemote::fm_ssh_attach(&target.label, connected.handle, connected.sftp).await?);
    log::info!("[file-manager] sftp connected {where_} style={:?}", conn.style);
    let now = chrono::Utc::now().timestamp_millis();
    if let Err(e) = crate::ssh::ssh_hosts::ssh_host_mark_connected(app, host_id, now) {
        log::warn!("ssh last-connected not saved {host_id}: {}", e.message);
    }
    let info = conn.info.clone();
    if let Err(conn) = super::fm_open_finish(owner, seq, remote.clone(), super::FmRemoteConn::Ssh(conn)) {
        // 그사이 창이 닫혔거나 같은 창이 다시 열기를 눌렀다 — 볼 곳이 없는 연결을 남기지 않는다.
        super::fm_close_in_background(conn);
        return Err(IpcError::new(ErrorCode::Cancelled, text_file_manager::fm_connect_cancelled()));
    }
    Ok(info)
}

/// SFTP 오류 → IPC 코드. 사유 문장은 호출부가 대상 경로를 넣어 만든다.
pub(crate) fn fm_sftp_code(e: &SftpError) -> ErrorCode {
    match e {
        SftpError::Status(s) if s.status_code == StatusCode::NoSuchFile => ErrorCode::NotFound,
        SftpError::Status(s) if s.status_code == StatusCode::PermissionDenied => ErrorCode::PermissionDenied,
        SftpError::Timeout => ErrorCode::Timeout,
        _ => ErrorCode::Io,
    }
}

fn fm_sftp_kind(attrs: &FileAttributes) -> FmEntryKind {
    match attrs.file_type() {
        FileType::Dir => FmEntryKind::Dir,
        FileType::File => FmEntryKind::File,
        FileType::Symlink => FmEntryKind::Symlink,
        FileType::Other => FmEntryKind::Other,
    }
}

fn fm_sftp_file_kind(attrs: &FileAttributes) -> FmWalkKind {
    FmWalkKind::File {
        bytes: attrs.len(),
        mtime_secs: attrs.mtime.map(i64::from),
        mode: attrs.permissions.map(|m| m & 0o777),
    }
}

impl FmSshRemote {
    /// 서버 홈(`realpath(".")`)의 모양으로 원격 OS 를 가른다. 실패하면 세션을 닫고 사유를 돌려준다.
    pub(crate) async fn fm_ssh_attach(
        label: &str,
        handle: client::Handle<SshClientHandler>,
        sftp: SftpSession,
    ) -> Result<Self, IpcError> {
        let wire_home = match sftp.canonicalize(".").await {
            Ok(h) => h.to_string_lossy().into_owned(),
            Err(e) => {
                // 이미 끊긴 연결이면 닫기도 실패한다 — 닫으려던 것이 이미 닫혔다.
                let _ = sftp.close().await;
                let _ = handle.disconnect(russh::Disconnect::ByApplication, "", "en").await;
                return Err(IpcError::new(ErrorCode::Network, text_file_manager::fm_sftp_home_failed(&e)));
            }
        };
        let style = fm_path_style_from_wire_home(&wire_home);
        let info = FmRemoteInfo {
            label: label.to_string(),
            path_style: style,
            home: fm_wire_to_native(&wire_home, style),
            delete_is_permanent: true,
        };
        Ok(Self { handle, sftp, style, info })
    }

    pub(crate) fn wire(&self, native: &str) -> String {
        fm_native_to_wire(native, self.style)
    }

    pub(crate) async fn fm_ssh_close(&self) {
        // 이미 끊긴 연결이면 실패한다 — 닫으려던 것이 이미 닫혔다.
        let _ = self.sftp.close().await;
        let _ = self.handle.disconnect(russh::Disconnect::ByApplication, "", "en").await;
    }

    /// unix = `/`. windows = OpenSSH for Windows 가 `/` 를 나열하면 주는 드라이브들 `[미확인 — 실기 필요]`, 못 주면 홈의 드라이브.
    pub(crate) async fn fm_ssh_roots(&self) -> Vec<String> {
        match self.style {
            FmPathStyle::Unix => vec!["/".to_string()],
            FmPathStyle::Windows => {
                let mut roots: Vec<String> = match self.sftp.read_dir("/").await {
                    Ok(rd) => rd
                        .filter_map(|e| {
                            let name = e.file_name().to_string_lossy().into_owned();
                            let b = name.as_bytes();
                            (b.len() == 2 && b[0].is_ascii_alphabetic() && b[1] == b':').then(|| format!("{name}\\"))
                        })
                        .collect(),
                    Err(e) => {
                        log::info!("[file-manager] remote drive list unavailable: {e}");
                        Vec::new()
                    }
                };
                if roots.is_empty() {
                    roots.extend(self.info.home.get(..3).map(str::to_string));
                }
                roots
            }
        }
    }

    pub(crate) async fn fm_ssh_list(&self, path: &str) -> Result<Vec<FmEntry>, IpcError> {
        let rd = self
            .sftp
            .read_dir(self.wire(path))
            .await
            .map_err(|e| IpcError::new(fm_sftp_code(&e), text_file_manager::fm_list_failed(path, &e)))?;
        Ok(rd
            .map(|e| {
                let meta = e.metadata();
                let kind = fm_sftp_kind(&meta);
                FmEntry {
                    name: e.file_name().to_string_lossy().into_owned(),
                    kind,
                    size: if kind == FmEntryKind::File { meta.len() } else { 0 },
                    mtime_ms: meta.mtime.map(|s| i64::from(s) * 1000),
                }
            })
            .collect())
    }

    pub(crate) async fn fm_ssh_exists(&self, path: &str) -> Result<bool, SftpError> {
        match self.sftp.symlink_metadata(self.wire(path)).await {
            Ok(_) => Ok(true),
            Err(SftpError::Status(s)) if s.status_code == StatusCode::NoSuchFile => Ok(false),
            Err(e) => Err(e),
        }
    }

    pub(crate) async fn fm_ssh_mkdir(&self, path: &str) -> Result<(), IpcError> {
        if let Err(e) = self.sftp.create_dir(self.wire(path)).await {
            // SFTP v3 는 "이미 있음"을 따로 알리지 않는다(Failure) — 있는지 봐서 가른다.
            if matches!(self.fm_ssh_exists(path).await, Ok(true)) {
                return Err(IpcError::new(ErrorCode::AlreadyExists, text_file_manager::fm_name_exists(path)));
            }
            return Err(IpcError::new(fm_sftp_code(&e), text_file_manager::fm_mkdir_failed(path, &e)));
        }
        Ok(())
    }

    /// 같은 폴더 안에서 이름만 바꾸고 새 경로(원격 표기)를 돌려준다. 새 이름 검사는 이 PC 쪽과 같다.
    pub(crate) async fn fm_ssh_rename(&self, path: &str, new_name: &str) -> Result<String, IpcError> {
        let new_name = validate_new_name(new_name)?;
        let (Some(parent), Some(old_name)) = (fm_remote_parent(path, self.style), fm_remote_name(path, self.style)) else {
            return Err(IpcError::new(ErrorCode::Io, text_files::invalid_path()));
        };
        let to = fm_remote_join(&parent, new_name, self.style);
        if old_name == new_name {
            return Ok(to);
        }
        // Windows 서버는 대소문자만 바꾸는 이름이 자기 자신에 걸린다 — 그건 충돌이 아니다.
        let case_only = self.style == FmPathStyle::Windows && old_name.to_lowercase() == new_name.to_lowercase();
        let exists = self
            .fm_ssh_exists(&to)
            .await
            .map_err(|e| IpcError::new(fm_sftp_code(&e), text_file_manager::fm_rename_failed(path, &e)))?;
        if exists && !case_only {
            return Err(IpcError::new(ErrorCode::AlreadyExists, text_file_manager::fm_name_exists(&to)));
        }
        self.sftp
            .rename(self.wire(path), self.wire(&to))
            .await
            .map_err(|e| IpcError::new(fm_sftp_code(&e), text_file_manager::fm_rename_failed(path, &e)))?;
        Ok(to)
    }

    /// 영구 삭제. 폴더는 안을 비운 뒤 지운다 — 심볼릭 링크는 따라가지 않고 링크만 지운다.
    pub(crate) async fn fm_ssh_delete(&self, paths: &[String]) -> Result<(), IpcError> {
        for path in paths {
            self.fm_ssh_delete_one(path).await.map_err(|(wire, e)| {
                IpcError::new(fm_sftp_code(&e), text_file_manager::fm_delete_failed(&fm_wire_to_native(&wire, self.style), &e))
            })?;
        }
        Ok(())
    }

    /// 오류에는 실패한 대상의 선 위 경로를 붙인다. 이름은 바이트 그대로 잇는다 — UTF-8 이 아닌 이름도 지워진다.
    async fn fm_ssh_delete_one(&self, path: &str) -> Result<(), (String, SftpError)> {
        let failed = |at: &SftpString, e| (at.to_string_lossy().into_owned(), e);
        let top = SftpString::from(self.wire(path));
        let meta = self.sftp.symlink_metadata(top.clone()).await.map_err(|e| failed(&top, e))?;
        if !meta.is_dir() {
            return self.sftp.remove_file(top.clone()).await.map_err(|e| failed(&top, e));
        }
        // 깊이 우선 — (폴더, 이미 비웠나). 비운 폴더를 다시 꺼내면 그때 지운다.
        let mut stack = vec![(top, false)];
        while let Some((dir, emptied)) = stack.pop() {
            if emptied {
                self.sftp.remove_dir(dir.clone()).await.map_err(|e| failed(&dir, e))?;
                continue;
            }
            let entries = self.sftp.read_dir(dir.clone()).await.map_err(|e| failed(&dir, e))?;
            stack.push((dir.clone(), true));
            for e in entries {
                let child = dir.join(e.file_name());
                // 나열 속성을 stat 으로 주는 서버도 있다 — 폴더로 보이면 lstat 으로 한 번 더 봐서, 폴더를 가리키는 링크를
                // 따라 들어가 남의 내용을 지우지 않게 한다.
                let real_dir = e.file_type().is_dir()
                    && self.sftp.symlink_metadata(child.clone()).await.map_err(|err| failed(&child, err))?.is_dir();
                if real_dir {
                    stack.push((child, false));
                } else {
                    self.sftp.remove_file(child.clone()).await.map_err(|err| failed(&child, err))?;
                }
            }
        }
        Ok(())
    }

    /// 폴더 안 파일 크기의 합 `(바이트, 다 셌나)` — 취소되면 None(`fm_dir_sizes`). 링크는 따라가지 않는다.
    pub(crate) async fn fm_ssh_dir_size(&self, path: &str, cancel: &CancellationToken) -> Option<(u64, bool)> {
        let (mut bytes, mut entries, mut complete) = (0u64, 0usize, true);
        let mut stack = vec![SftpString::from(self.wire(path))];
        while let Some(dir) = stack.pop() {
            if cancel.is_cancelled() {
                return None;
            }
            // 권한 없는 폴더 하나 때문에 전체 값을 버리지 않는다 — 건너뛰고 하한(complete=false)으로 보인다.
            let Ok(listing) = self.sftp.read_dir(dir.clone()).await else {
                complete = false;
                continue;
            };
            for e in listing {
                entries += 1;
                if entries > FM_WALK_MAX_ENTRIES {
                    return Some((bytes, false));
                }
                let meta = e.metadata();
                // ponytail: 나열 속성을 stat 으로 주는 서버에선 폴더 링크가 폴더로 보여 따라 들어간다 — 순환은 항목 상한이 끊는다.
                // 정확히 하려면 폴더마다 lstat(지우기의 `fm_ssh_delete_one` 처럼) — 폴더 수만큼 왕복이 는다.
                match meta.file_type() {
                    FileType::Dir => stack.push(dir.join(e.file_name())),
                    FileType::File => bytes = bytes.saturating_add(meta.len()),
                    FileType::Symlink | FileType::Other => {}
                }
            }
        }
        Some((bytes, complete))
    }

    // ── 전송이 쓰는 것(transfer_run.rs) ────────────────────────────────────────

    /// 고른 항목 하나의 종류. 링크된 파일은 내용을 나르고, 링크된 폴더는 따라가지 않는다(순환).
    pub(crate) async fn fm_ssh_walk_kind(&self, path: &str) -> Result<FmWalkKind, SftpError> {
        let wire = self.wire(path);
        let meta = self.sftp.symlink_metadata(&wire).await?;
        self.fm_ssh_kind_of(&wire, &meta).await
    }

    async fn fm_ssh_kind_of(&self, wire: &str, meta: &FileAttributes) -> Result<FmWalkKind, SftpError> {
        Ok(match meta.file_type() {
            FileType::Dir => FmWalkKind::Dir,
            FileType::File => fm_sftp_file_kind(meta),
            FileType::Symlink => match self.sftp.metadata(wire).await {
                Ok(target) if target.file_type() == FileType::File => fm_sftp_file_kind(&target),
                // 폴더 링크 · 깨진 링크
                _ => FmWalkKind::Skip,
            },
            FileType::Other => FmWalkKind::Skip,
        })
    }

    /// 폴더 안 항목들 `(원격 경로, 이름, 이름이 UTF-8 인가, 종류)`.
    pub(crate) async fn fm_ssh_walk_dir(&self, dir: &str) -> Result<Vec<(String, String, bool, FmWalkKind)>, SftpError> {
        let mut out = Vec::new();
        for e in self.sftp.read_dir(self.wire(dir)).await? {
            let (name, decoded) = match e.file_name().into_string() {
                Ok(n) => (n, true),
                Err(raw) => (raw.to_string_lossy().into_owned(), false),
            };
            let path = fm_remote_join(dir, &name, self.style);
            let kind = if decoded {
                self.fm_ssh_kind_of(&self.wire(&path), &e.metadata()).await?
            } else {
                // 이 이름으로는 다시 열 수 없다 — 계획이 막힌 항목으로 적는다.
                fm_sftp_file_kind(&e.metadata())
            };
            out.push((path, name, decoded, kind));
        }
        Ok(out)
    }

    /// 받는 폴더의 항목 `(이름, 종류 · 크기 · 수정 시각)` — 올리기의 충돌 확인(transfer_run.rs `fm_dest_dir`). 링크는 따라가지 않는다.
    pub(crate) async fn fm_ssh_dest_listing(&self, dir: &str) -> Result<Vec<(String, FmDestStat)>, SftpError> {
        Ok(self
            .sftp
            .read_dir(self.wire(dir))
            .await?
            .map(|e| {
                let meta = e.metadata();
                let stat = FmDestStat { is_file: fm_sftp_kind(&meta) == FmEntryKind::File, bytes: meta.len(), mtime_secs: meta.mtime.map(i64::from) };
                (e.file_name().to_string_lossy().into_owned(), stat)
            })
            .collect())
    }

    /// 폴더끼리는 합친다(설계 §5-3) — 이미 있는 폴더면 성공이다.
    pub(crate) async fn fm_ssh_mkdir_merge(&self, path: &str) -> Result<(), SftpError> {
        match self.sftp.create_dir(self.wire(path)).await {
            Ok(()) => Ok(()),
            Err(e) => match self.sftp.symlink_metadata(self.wire(path)).await {
                Ok(m) if m.is_dir() => Ok(()),
                _ => Err(e),
            },
        }
    }

    /// `.gpv-part` → 제 이름. SFTP v3 rename 은 대상이 있으면 실패한다 — 덮어쓰기면 posix-rename 확장을 쓰고,
    /// 없는 서버면 지우고 옮긴다(그 사이 짧게 대상이 없다).
    pub(crate) async fn fm_ssh_replace(&self, part: &str, dest: &str, overwrite: bool) -> Result<(), SftpError> {
        let (part, dest) = (self.wire(part), self.wire(dest));
        if overwrite {
            if self.sftp.posix_rename(&part, &dest).await? {
                return Ok(());
            }
            self.sftp.remove_file(&dest).await?;
        }
        self.sftp.rename(&part, &dest).await
    }

    /// 수정 시각(+ 양쪽이 유닉스면 권한 비트) 복원.
    pub(crate) async fn fm_ssh_set_times(&self, path: &str, mtime_secs: Option<i64>, mode: Option<u32>) -> Result<(), SftpError> {
        let mtime = mtime_secs.and_then(|s| u32::try_from(s).ok());
        if mtime.is_none() && mode.is_none() {
            return Ok(());
        }
        let attrs = FileAttributes {
            mtime,
            atime: mtime,
            permissions: mode,
            ..Default::default()
        };
        self.sftp.set_metadata(self.wire(path), attrs).await
    }
}
