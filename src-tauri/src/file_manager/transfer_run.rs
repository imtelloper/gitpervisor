//! 전송 실행 — 걷기 → `Planned` → 파일마다 `FileStarted` → (충돌이면 묻고 기다림) → `.gpv-part` 에 쓰고 rename →
//! 수정 시각(· 양쪽이 유닉스면 권한) 복원 → `FileEnded`(DOCS/file-manager-design.md §5). 한 창에 전송 하나, 파일 하나씩(F9).
//! 실패는 그 파일만 실패로 적고 다음으로 간다. 취소하면 지금 파일의 `.gpv-part` 를 지우고, 이미 끝난 파일은 둔다.
//!
//! // ponytail: 파일은 하나씩 순차로 읽고 쓴다(파일 사이 파이프라인 없음) — 한 파일 안의 요청 겹치기는 russh-sftp 기본값
//! (동시 16)에 맡긴다. 작은 파일이 많아 느리면 파일 2~3개를 겹쳐 나른다.
//!
//! **받기의 로컬 경로는 언제나 `dest_dir.join(검사한 이름)…` 으로만 만든다**(transfer_plan.rs 의 `FmPlan` 이 원격이 준 이름을
//! `local_child_name_is_safe` 로 걸렀다). 원격이 준 경로 문자열을 로컬 경로로 쓰는 곳은 없다.
//!
//! 걷기 · 충돌 질문 · 이름 검사 · 대기 · 취소 · 요약은 원격 종류와 무관하다. **파일 하나를 실제로 나르는 것만** 갈린다(설계 §5-4):
//! SSH 는 이 프로세스가 SFTP 핸들과 로컬 `.gpv-part` 사이를 복사하고, 원격 데스크톱은 그 탭의 뷰어 net 에 "이 경로를 저 경로로"를
//! 맡긴다 — `.gpv-part` · rename · 수정 시각 복원은 뷰어 net(받기) · 호스트(보내기)가 하므로 여기서 또 하지 않는다.

use std::collections::hash_map::Entry;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use gpv_remote_core::local_frame::{FileDownloadResume, GuiToViewerNetMessage};

use super::remote_desktop::{FmRdRemote, FmRdTransferEnd};
use super::remote_ssh::{fm_sftp_code, FmSshRemote};
use super::transfer_plan::{
    fm_keep_both_name, fm_remote_join, fm_remote_name, fm_remote_parent, fm_same_file, FmDestDir, FmDestLookup, FmDestStat, FmPlan, FmPlanFile, FmWalkKind, FM_PART_SUFFIX, FM_WALK_MAX_ENTRIES,
};
use super::{FmPathStyle, FmRemoteConn};
use crate::error::{ErrorCode, IpcError};
use crate::i18n::text_file_manager;
use crate::remote_viewer_link::ViewerFileTransferNews;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FmTransferDirection {
    Upload,
    Download,
}

/// 원본 쪽 절대 경로.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FmTransferItem {
    pub path: String,
    /// 화면이 본 종류 — 걷기는 원본을 다시 재서 정한다(화면이 본 뒤 바뀌었을 수 있다).
    #[allow(dead_code)]
    pub is_dir: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum FmFileOutcome {
    Done,
    Skipped,
    Failed,
}

/// TS `FmTransferEvent`(src/lib/ipc.ts). 끝은 이벤트가 아니라 `fm_transfer_run` 의 반환값(`FmTransferSummary`)이다.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum FmTransferEvent {
    Planned { files: u64, bytes: u64 },
    FileStarted { index: u64, path: String, bytes: u64 },
    Progress { bytes_done: u64, bytes_per_sec: u64 },
    Conflict { path: String },
    FileEnded { index: u64, outcome: FmFileOutcome, message: Option<String> },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FmConflictAnswer {
    Overwrite,
    Skip,
    KeepBoth,
}

#[derive(Debug, Clone, Copy)]
pub struct FmConflictReply {
    pub answer: FmConflictAnswer,
    pub apply_to_rest: bool,
    /// "같은 파일은 건너뛰기"(`fm_same_file`) — 이 파일과 이 전송의 남은 항목에 걸린다. 기본은 꺼짐이다(고를 때만).
    pub skip_identical: bool,
}

#[cfg(test)]
impl FmConflictReply {
    pub fn skip_once() -> Self {
        Self { answer: FmConflictAnswer::Skip, apply_to_rest: false, skip_identical: false }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FmTransferSummary {
    pub done: u64,
    pub skipped: u64,
    pub failed: u64,
    pub cancelled: bool,
    /// 원격 데스크톱 접속이 끝나 거기서 멈췄다(remote-file-transfer-design §12 ③) — 그 파일은 실패로 세지 않았다. 파일 창이 다시 붙기를
    /// 기다렸다가 이어서 전송한다.
    pub disconnected: bool,
}

// ── 진행 표시 ───────────────────────────────────────────────────────────────

/// `Progress` 는 초당 10번 이하.
const FM_PROGRESS_INTERVAL: Duration = Duration::from_millis(100);
const FM_COPY_CHUNK: usize = 256 * 1024;

pub(super) struct FmProgressMeter {
    started: Instant,
    last: Option<(Instant, u64)>,
}

impl FmProgressMeter {
    pub(super) fn new() -> Self {
        Self { started: Instant::now(), last: None }
    }

    /// 보낼 때가 됐으면 `(누적 바이트, 초당 바이트)`. 속도는 직전 보낸 때부터 잰다.
    pub(super) fn fm_progress_tick(&mut self, now: Instant, done: u64) -> Option<(u64, u64)> {
        let (since, base) = match self.last {
            Some((t, _)) if now.duration_since(t) < FM_PROGRESS_INTERVAL => return None,
            Some(last) => last,
            None => (self.started, 0),
        };
        let secs = now.duration_since(since).as_secs_f64();
        let rate = if secs > 0.0 { (done.saturating_sub(base) as f64 / secs) as u64 } else { 0 };
        self.last = Some((now, done));
        Some((done, rate))
    }
}

// ── 실행 ────────────────────────────────────────────────────────────────────

enum FmFileResult {
    Done,
    Skipped,
    Failed(String),
    Cancelled,
    /// 원격 데스크톱 접속이 끝났다 — 남은 파일도 다 같은 까닭으로 실패할 것이라 거기서 멈춘다.
    Disconnected,
}

enum FmConflictDecision {
    NoConflict,
    Overwrite,
    Skip,
    KeepBoth,
    Cancelled,
}

struct FmTransferJob<'a, E> {
    remote: &'a FmRemoteConn,
    emit: E,
    cancel: &'a CancellationToken,
    answers: &'a mut mpsc::UnboundedReceiver<FmConflictReply>,
    /// "남은 항목에 모두 적용"으로 고른 답.
    sticky: Option<FmConflictAnswer>,
    /// 충돌 창에서 "같은 파일은 건너뛰기"를 골랐다.
    skip_identical: bool,
    /// 올리기의 받는 폴더 목록(폴더마다 한 번 — `fm_dest_dir`). `Err` = 못 받았다(그 폴더는 파일마다 원격에 묻는다).
    dest_dirs: HashMap<String, Result<FmDestDir, String>>,
    meter: FmProgressMeter,
    bytes_done: u64,
}

/// 전송 하나를 끝까지 돈다. `Err` = 시작하지 못했다(대상 폴더가 잘못됐다 · 항목이 상한을 넘었다).
/// `skip_identical` = 처음부터 "같은 파일은 건너뛰기"(`fm_same_file`)를 건 채로 돈다 — 끊긴 전송의 [이어서 전송]이 쓴다: 앞서 다 옮긴
/// 파일은 묻지 않고 건너뛰고, 덜 옮긴 파일은 받는 쪽에 제 이름으로 없어(`.gpv-part` 뿐이었다) 다시 간다 — 원격 데스크톱이고 양쪽이 새
/// 판이면 그 조각 뒤부터(remote-file-transfer-design §12 ②), 아니면 처음부터.
pub(crate) async fn fm_transfer_execute<E: FnMut(FmTransferEvent) + Send>(
    remote: &FmRemoteConn,
    direction: FmTransferDirection,
    items: &[FmTransferItem],
    dest_dir: &str,
    skip_identical: bool,
    emit: E,
    cancel: &CancellationToken,
    answers: &mut mpsc::UnboundedReceiver<FmConflictReply>,
) -> Result<FmTransferSummary, IpcError> {
    let mut job = FmTransferJob {
        remote,
        emit,
        cancel,
        answers,
        sticky: None,
        skip_identical,
        dest_dirs: HashMap::new(),
        meter: FmProgressMeter { started: Instant::now(), last: None },
        bytes_done: 0,
    };
    let plan = match direction {
        FmTransferDirection::Download => {
            if !Path::new(dest_dir).is_absolute() {
                return Err(IpcError::new(ErrorCode::Io, text_file_manager::fm_path_not_absolute(dest_dir)));
            }
            job.fm_walk_remote(items).await?
        }
        FmTransferDirection::Upload => job.fm_walk_local(items).await?,
    };
    let mut summary = FmTransferSummary::default();
    if cancel.is_cancelled() {
        summary.cancelled = true;
        return Ok(summary);
    }
    (job.emit)(FmTransferEvent::Planned {
        files: plan.files.len() as u64,
        bytes: plan.fm_plan_bytes(),
    });
    job.fm_make_dirs(direction, dest_dir, &plan.dirs).await;
    for (i, file) in plan.files.iter().enumerate() {
        if cancel.is_cancelled() {
            summary.cancelled = true;
            break;
        }
        let index = i as u64;
        (job.emit)(FmTransferEvent::FileStarted {
            index,
            path: file.src.clone(),
            bytes: file.bytes,
        });
        let result = match &file.blocked {
            Some(reason) => FmFileResult::Failed(reason.clone()),
            None => match direction {
                FmTransferDirection::Download => job.fm_download_file(file, dest_dir).await,
                FmTransferDirection::Upload => job.fm_upload_file(file, dest_dir).await,
            },
        };
        // 파일 사이의 확인 단계(받는 폴더 목록 · 있는지 묻기)에서 접속이 끝나면 그 파일은 "확인 실패"로 돌아온다 — 그대로 세면 남은
        // 파일이 전부 같은 까닭으로 하나씩 실패하고 재접속 뒤 자동 이어 가기도 걸리지 않는다(작은 파일이 많은 폴더에서 흔한 자리다).
        let result = match result {
            FmFileResult::Failed(_) if file.blocked.is_none() && remote.fm_link_is_gone() => FmFileResult::Disconnected,
            other => other,
        };
        let (outcome, message) = match result {
            FmFileResult::Done => (FmFileOutcome::Done, None),
            FmFileResult::Skipped => (FmFileOutcome::Skipped, None),
            FmFileResult::Failed(m) => (FmFileOutcome::Failed, Some(m)),
            // 끝나지 않은 파일은 FileEnded 를 보내지 않는다 — 화면은 반환값의 cancelled · disconnected 로 나머지를 접는다.
            FmFileResult::Cancelled => {
                summary.cancelled = true;
                break;
            }
            FmFileResult::Disconnected => {
                summary.disconnected = true;
                break;
            }
        };
        match outcome {
            FmFileOutcome::Done => summary.done += 1,
            FmFileOutcome::Skipped => summary.skipped += 1,
            FmFileOutcome::Failed => summary.failed += 1,
        }
        (job.emit)(FmTransferEvent::FileEnded { index, outcome, message });
    }
    log::info!(
        "[file-manager] transfer {direction:?} files={} bytes={} done={} skipped={} failed={} cancelled={} disconnected={}",
        plan.files.len(),
        job.bytes_done,
        summary.done,
        summary.skipped,
        summary.failed,
        summary.cancelled,
        summary.disconnected
    );
    Ok(summary)
}

// ── 원격 종류별 갈림(걷기 · 충돌 확인이 쓰는 것) ─────────────────────────────
// 오류는 문구에 넣을 사유만 쓰인다 — 종류마다 오류 타입이 달라 글자로 맞춘다.

impl FmRemoteConn {
    async fn fm_walk_kind(&self, path: &str) -> Result<FmWalkKind, String> {
        match self {
            Self::Ssh(ssh) => ssh.fm_ssh_walk_kind(path).await.map_err(|e| e.to_string()),
            Self::RemoteDesktop(rd) => rd.fm_rd_walk_kind(path).await.map_err(|e| e.to_string()),
        }
    }

    async fn fm_walk_dir(&self, dir: &str) -> Result<Vec<(String, String, bool, FmWalkKind)>, String> {
        match self {
            Self::Ssh(ssh) => ssh.fm_ssh_walk_dir(dir).await.map_err(|e| e.to_string()),
            Self::RemoteDesktop(rd) => rd.fm_rd_walk_dir(dir).await.map_err(|e| e.to_string()),
        }
    }

    async fn fm_exists(&self, path: &str) -> Result<bool, String> {
        match self {
            Self::Ssh(ssh) => ssh.fm_ssh_exists(path).await.map_err(|e| e.to_string()),
            Self::RemoteDesktop(rd) => rd.fm_rd_exists(path).await.map_err(|e| e.to_string()),
        }
    }

    async fn fm_dest_listing(&self, dir: &str) -> Result<Vec<(String, FmDestStat)>, String> {
        match self {
            Self::Ssh(ssh) => ssh.fm_ssh_dest_listing(dir).await.map_err(|e| e.to_string()),
            Self::RemoteDesktop(rd) => rd.fm_rd_dest_listing(dir).await.map_err(|e| e.to_string()),
        }
    }

    async fn fm_mkdir_merge(&self, path: &str) -> Result<(), String> {
        match self {
            Self::Ssh(ssh) => ssh.fm_ssh_mkdir_merge(path).await.map_err(|e| e.to_string()),
            Self::RemoteDesktop(rd) => rd.fm_rd_mkdir_merge(path).await.map_err(|e| e.to_string()),
        }
    }
}

fn fm_walk_too_many() -> IpcError {
    IpcError::new(ErrorCode::Io, text_file_manager::fm_walk_too_many(FM_WALK_MAX_ENTRIES))
}

fn fm_local_file_kind(meta: &std::fs::Metadata) -> FmWalkKind {
    #[cfg(unix)]
    let mode = {
        use std::os::unix::fs::PermissionsExt;
        Some(meta.permissions().mode() & 0o777)
    };
    #[cfg(not(unix))]
    let mode = None;
    FmWalkKind::File {
        bytes: meta.len(),
        mtime_secs: super::local_files::fm_mtime_ms(meta).map(|ms| ms / 1000),
        mode,
    }
}

/// 받기의 받는 쪽(이 PC) 항목 — `symlink_metadata` 라 링크는 파일이 아니다(같은 파일로 보지 않는다).
fn fm_local_dest_stat(meta: &std::fs::Metadata) -> FmDestStat {
    FmDestStat { is_file: meta.is_file(), bytes: meta.len(), mtime_secs: super::local_files::fm_mtime_ms(meta).map(|ms| ms / 1000) }
}

/// 링크된 파일은 내용을 나르고, 링크된 폴더는 따라가지 않는다(순환).
async fn fm_local_walk_kind(path: &Path) -> std::io::Result<FmWalkKind> {
    let meta = tokio::fs::symlink_metadata(path).await?;
    if meta.file_type().is_symlink() {
        return Ok(match tokio::fs::metadata(path).await {
            Ok(m) if m.is_file() => fm_local_file_kind(&m),
            // 폴더 링크 · 깨진 링크
            _ => FmWalkKind::Skip,
        });
    }
    Ok(if meta.is_dir() {
        FmWalkKind::Dir
    } else if meta.is_file() {
        fm_local_file_kind(&meta)
    } else {
        FmWalkKind::Skip
    })
}

/// `(이름, UTF-8 인가)` — 이름 없는 경로(루트)는 빈 이름이라 계획이 막는다.
fn fm_local_name(path: &Path) -> (String, bool) {
    match path.file_name() {
        Some(n) => match n.to_str() {
            Some(s) => (s.to_string(), true),
            None => (n.to_string_lossy().into_owned(), false),
        },
        None => (String::new(), true),
    }
}

/// 실패한 파일의 `.gpv-part` 를 지운다. 못 지워도 그 파일은 이미 실패다 — 로그만 남긴다(경로는 남기지 않는다).
async fn fm_local_remove_part(part: &Path) {
    if let Err(e) = tokio::fs::remove_file(part).await {
        if e.kind() != std::io::ErrorKind::NotFound {
            log::warn!("[file-manager] local partial file not removed: {e}");
        }
    }
}

impl<E: FnMut(FmTransferEvent) + Send> FmTransferJob<'_, E> {
    fn fm_add_bytes(&mut self, n: u64) {
        self.bytes_done += n;
        if let Some((bytes_done, bytes_per_sec)) = self.meter.fm_progress_tick(Instant::now(), self.bytes_done) {
            (self.emit)(FmTransferEvent::Progress { bytes_done, bytes_per_sec });
        }
    }

    async fn fm_walk_local(&mut self, items: &[FmTransferItem]) -> Result<FmPlan, IpcError> {
        let mut plan = FmPlan::new(self.remote.style() == FmPathStyle::Windows, text_file_manager::fm_name_not_creatable_remote());
        for item in items {
            let p = Path::new(&item.path);
            if !p.is_absolute() {
                return Err(IpcError::new(ErrorCode::Io, text_file_manager::fm_path_not_absolute(&item.path)));
            }
            let (name, decoded) = fm_local_name(p);
            match fm_local_walk_kind(p).await {
                Ok(kind) => plan.fm_plan_push(item.path.clone(), &[], &name, decoded, kind),
                Err(e) => plan.fm_plan_fail(item.path.clone(), &[], &name, text_file_manager::fm_read_failed(&item.path, &e)),
            }
            .map_err(|_| fm_walk_too_many())?;
        }
        while let Some((dir, rel)) = plan.fm_plan_next_dir() {
            if self.cancel.is_cancelled() {
                break;
            }
            let mut rd = match tokio::fs::read_dir(&dir).await {
                Ok(rd) => rd,
                Err(e) => {
                    plan.fm_plan_fail_dir(dir.clone(), &rel, text_file_manager::fm_list_failed(&dir, &e))
                        .map_err(|_| fm_walk_too_many())?;
                    continue;
                }
            };
            loop {
                let entry = match rd.next_entry().await {
                    Ok(Some(entry)) => entry,
                    Ok(None) => break,
                    Err(e) => {
                        plan.fm_plan_fail_dir(dir.clone(), &rel, text_file_manager::fm_list_failed(&dir, &e))
                            .map_err(|_| fm_walk_too_many())?;
                        break;
                    }
                };
                let path = entry.path();
                let src = path.to_string_lossy().into_owned();
                let (name, decoded) = fm_local_name(&path);
                match fm_local_walk_kind(&path).await {
                    Ok(kind) => plan.fm_plan_push(src, &rel, &name, decoded, kind),
                    Err(e) => {
                        let msg = text_file_manager::fm_read_failed(&src, &e);
                        plan.fm_plan_fail(src, &rel, &name, msg)
                    }
                }
                .map_err(|_| fm_walk_too_many())?;
            }
        }
        Ok(plan)
    }

    async fn fm_walk_remote(&mut self, items: &[FmTransferItem]) -> Result<FmPlan, IpcError> {
        let style = self.remote.style();
        let mut plan = FmPlan::new(cfg!(windows), text_file_manager::fm_name_not_creatable_here());
        for item in items {
            let name = fm_remote_name(&item.path, style).unwrap_or("").to_string();
            match self.remote.fm_walk_kind(&item.path).await {
                Ok(kind) => plan.fm_plan_push(item.path.clone(), &[], &name, true, kind),
                Err(e) => plan.fm_plan_fail(item.path.clone(), &[], &name, text_file_manager::fm_read_failed(&item.path, &e)),
            }
            .map_err(|_| fm_walk_too_many())?;
        }
        while let Some((dir, rel)) = plan.fm_plan_next_dir() {
            if self.cancel.is_cancelled() {
                break;
            }
            match self.remote.fm_walk_dir(&dir).await {
                Ok(children) => {
                    for (path, name, decoded, kind) in children {
                        plan.fm_plan_push(path, &rel, &name, decoded, kind).map_err(|_| fm_walk_too_many())?;
                    }
                }
                Err(e) => {
                    plan.fm_plan_fail_dir(dir.clone(), &rel, text_file_manager::fm_list_failed(&dir, &e))
                        .map_err(|_| fm_walk_too_many())?;
                }
            }
        }
        Ok(plan)
    }

    /// 빈 폴더도 옮겨지게 먼저 만든다. 이미 있는 폴더는 합친다. 못 만든 폴더 아래 파일은 각자 쓰기에서 실패로 적힌다.
    async fn fm_make_dirs(&mut self, direction: FmTransferDirection, dest_dir: &str, dirs: &[Vec<String>]) {
        for rel in dirs {
            if self.cancel.is_cancelled() {
                return;
            }
            match direction {
                FmTransferDirection::Download => {
                    let path = fm_local_dest(dest_dir, rel);
                    if let Err(e) = tokio::fs::create_dir(&path).await {
                        if !(e.kind() == std::io::ErrorKind::AlreadyExists && path.is_dir()) {
                            log::warn!("[file-manager] local folder not created: {e}");
                        }
                    }
                }
                FmTransferDirection::Upload => {
                    let path = fm_remote_dest(dest_dir, rel, self.remote.style());
                    if let Err(e) = self.remote.fm_mkdir_merge(&path).await {
                        log::warn!("[file-manager] remote folder not created: {e}");
                    }
                }
            }
        }
    }

    /// 받는 쪽에 같은 이름이 있으면 묻는다(남은 항목에 모두 적용을 골랐으면 그 답). `identical` = `fm_same_file` — "같은 파일은
    /// 건너뛰기"를 고른 뒤에만 쓰인다(고르기 전에는 지금처럼 묻는다).
    async fn fm_conflict_decide(&mut self, exists: bool, identical: bool, dest_display: &str) -> FmConflictDecision {
        if !exists {
            return FmConflictDecision::NoConflict;
        }
        if self.skip_identical && identical {
            return FmConflictDecision::Skip;
        }
        let answer = match self.sticky {
            Some(a) => a,
            None => {
                // 앞선 질문에 늦게 온 답(두 번 누름)을 이번 질문의 답으로 쓰지 않는다.
                while self.answers.try_recv().is_ok() {}
                (self.emit)(FmTransferEvent::Conflict { path: dest_display.to_string() });
                let reply = tokio::select! {
                    _ = self.cancel.cancelled() => None,
                    r = self.answers.recv() => r,
                };
                let Some(reply) = reply else { return FmConflictDecision::Cancelled };
                if reply.apply_to_rest {
                    self.sticky = Some(reply.answer);
                }
                if reply.skip_identical {
                    self.skip_identical = true;
                    // 창의 문구대로 이 파일에도 걸린다
                    if identical {
                        return FmConflictDecision::Skip;
                    }
                }
                reply.answer
            }
        };
        match answer {
            FmConflictAnswer::Overwrite => FmConflictDecision::Overwrite,
            FmConflictAnswer::Skip => FmConflictDecision::Skip,
            FmConflictAnswer::KeepBoth => FmConflictDecision::KeepBoth,
        }
    }

    async fn fm_download_file(&mut self, file: &FmPlanFile, dest_dir: &str) -> FmFileResult {
        let mut dest = fm_local_dest(dest_dir, &file.rel);
        let Some(parent) = dest.parent().map(Path::to_path_buf) else {
            return FmFileResult::Failed(text_file_manager::fm_name_not_creatable_here().to_string());
        };
        let display = dest.to_string_lossy().into_owned();
        let (exists, identical) = match tokio::fs::symlink_metadata(&dest).await {
            Ok(meta) => (true, fm_same_file(file.bytes, file.mtime_secs, &fm_local_dest_stat(&meta))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (false, false),
            Err(e) => return FmFileResult::Failed(text_file_manager::fm_check_failed(&display, &e)),
        };
        let name = file.rel.last().map(String::as_str).unwrap_or_default();
        let mut overwrite = false;
        match self.fm_conflict_decide(exists, identical, &display).await {
            FmConflictDecision::Cancelled => return FmFileResult::Cancelled,
            FmConflictDecision::Skip => return FmFileResult::Skipped,
            FmConflictDecision::KeepBoth => match fm_keep_both_name(name, |c| parent.join(c).symlink_metadata().is_ok()) {
                Some(n) => dest = parent.join(n),
                None => return FmFileResult::Failed(text_file_manager::fm_name_exists(&display)),
            },
            FmConflictDecision::Overwrite => overwrite = true,
            FmConflictDecision::NoConflict => {}
        }
        let remote = self.remote;
        match remote {
            FmRemoteConn::Ssh(ssh) => self.fm_ssh_download_file(ssh, file, &parent, &dest, &display).await,
            FmRemoteConn::RemoteDesktop(rd) => {
                // 원격 데스크톱 받기는 늘 이어받기를 건다(§12) — 걷기가 본 크기 · 수정 시각이 조각의 표식을 견줄 기대값이다
                let start = |transfer_id| GuiToViewerNetMessage::FileDownload {
                    transfer_id,
                    remote_path: file.src.clone(),
                    local_path: dest.to_string_lossy().into_owned(),
                    overwrite,
                    resume: file.mtime_secs.map(|secs| FileDownloadResume { size: file.bytes, mtime_ms: secs.saturating_mul(1000) }),
                };
                self.fm_rd_transfer_file(rd, file, &display, start).await
            }
        }
    }

    /// SFTP 에서 읽어 로컬 `.gpv-part` 에 쓰고 rename · 수정 시각(· 권한) 복원.
    async fn fm_ssh_download_file(&mut self, ssh: &FmSshRemote, file: &FmPlanFile, parent: &Path, dest: &Path, display: &str) -> FmFileResult {
        let final_name = dest.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let part = parent.join(format!("{final_name}{FM_PART_SUFFIX}"));
        let part_display = part.to_string_lossy().into_owned();

        let copied = async {
            let mut src = ssh
                .sftp
                .open(ssh.wire(&file.src))
                .await
                .map_err(|e| FmFileResult::Failed(text_file_manager::fm_read_failed(&file.src, &e)))?;
            let mut out = tokio::fs::File::create(&part)
                .await
                .map_err(|e| FmFileResult::Failed(text_file_manager::fm_write_failed(&part_display, &e)))?;
            let mut buf = vec![0u8; FM_COPY_CHUNK];
            loop {
                let n = tokio::select! {
                    _ = self.cancel.cancelled() => return Err(FmFileResult::Cancelled),
                    r = src.read(&mut buf) => r.map_err(|e| FmFileResult::Failed(text_file_manager::fm_read_failed(&file.src, &e)))?,
                };
                if n == 0 {
                    break;
                }
                tokio::select! {
                    _ = self.cancel.cancelled() => return Err(FmFileResult::Cancelled),
                    r = out.write_all(&buf[..n]) => r.map_err(|e| FmFileResult::Failed(text_file_manager::fm_write_failed(&part_display, &e)))?,
                }
                self.fm_add_bytes(n as u64);
            }
            out.flush()
                .await
                .map_err(|e| FmFileResult::Failed(text_file_manager::fm_write_failed(&part_display, &e)))?;
            Ok(())
        }
        .await;
        if let Err(r) = copied {
            fm_local_remove_part(&part).await;
            return r;
        }
        if let Err(e) = tokio::fs::rename(&part, dest).await {
            fm_local_remove_part(&part).await;
            return FmFileResult::Failed(text_file_manager::fm_finish_failed(display, &e));
        }
        fm_local_restore_times(dest, file.mtime_secs);
        #[cfg(unix)]
        if ssh.style == FmPathStyle::Unix {
            if let Some(mode) = file.mode {
                use std::os::unix::fs::PermissionsExt;
                if let Err(e) = std::fs::set_permissions(dest, std::fs::Permissions::from_mode(mode & 0o777)) {
                    log::info!("[file-manager] local mode not restored: {e}");
                }
            }
        }
        FmFileResult::Done
    }

    async fn fm_upload_file(&mut self, file: &FmPlanFile, dest_dir: &str) -> FmFileResult {
        let style = self.remote.style();
        let mut dest = fm_remote_dest(dest_dir, &file.rel, style);
        let Some(parent) = fm_remote_parent(&dest, style) else {
            return FmFileResult::Failed(text_file_manager::fm_name_not_creatable_remote().to_string());
        };
        let display = dest.clone();
        let name = file.rel.last().map(String::as_str).unwrap_or_default();
        let remote = self.remote;
        let (exists, identical) = match self.fm_dest_dir(&parent).await.map(|dir| dir.lookup(name)) {
            Ok(FmDestLookup::Absent) => (false, false),
            Ok(FmDestLookup::Exact(stat)) => (true, fm_same_file(file.bytes, file.mtime_secs, &stat)),
            // 대소문자만 다른 이름 · 목록을 못 받은 폴더 — 이 파일만 원격에 묻는다(같은 파일인지는 모른다: 같다고 보지 않는다)
            Ok(FmDestLookup::CaseOnly) | Err(_) => match remote.fm_exists(&dest).await {
                Ok(x) => (x, false),
                Err(e) => return FmFileResult::Failed(text_file_manager::fm_check_failed(&display, &e)),
            },
        };
        let mut overwrite = false;
        match self.fm_conflict_decide(exists, identical, &display).await {
            FmConflictDecision::Cancelled => return FmFileResult::Cancelled,
            FmConflictDecision::Skip => return FmFileResult::Skipped,
            FmConflictDecision::Overwrite => overwrite = true,
            FmConflictDecision::KeepBoth => {
                let picked = match self.fm_dest_dir(&parent).await {
                    Ok(dir) => fm_keep_both_name(name, |c| dir.taken(c)),
                    Err(e) => return FmFileResult::Failed(text_file_manager::fm_check_failed(&parent, &e)),
                };
                match picked {
                    Some(n) => dest = fm_remote_join(&parent, &n, style),
                    None => return FmFileResult::Failed(text_file_manager::fm_name_exists(&display)),
                }
            }
            FmConflictDecision::NoConflict => {}
        }
        let final_name = fm_remote_name(&dest, style).unwrap_or_default().to_string();
        let result = match remote {
            FmRemoteConn::Ssh(ssh) => self.fm_ssh_upload_file(ssh, file, &parent, &final_name, &dest, &display, overwrite).await,
            FmRemoteConn::RemoteDesktop(rd) => {
                let start = |transfer_id| GuiToViewerNetMessage::FileUpload {
                    transfer_id,
                    local_path: file.src.clone(),
                    remote_dir: parent.clone(),
                    name: final_name.clone(),
                    overwrite,
                    resume: true,
                };
                self.fm_rd_transfer_file(rd, file, &display, start).await
            }
        };
        if matches!(result, FmFileResult::Done) {
            if let Ok(dir) = self.fm_dest_dir(&parent).await {
                dir.insert(&final_name, FmDestStat { is_file: true, bytes: file.bytes, mtime_secs: file.mtime_secs });
            }
        }
        result
    }

    /// 올리기의 받는 폴더 목록 — 그 폴더에 처음 올릴 때 한 번 받는다(session-1: 파일마다 묻던 확인 RPC 를 폴더마다 한 번으로).
    /// 목록을 받은 뒤 받는 쪽에 생긴 같은 이름은 쓰기 쪽이 막는다 — 덮어쓰기가 아니면 호스트(`host_file_upload_target` · `commit`)와
    /// SFTP rename 이 그 이름을 거절해 그 파일이 실패로 적힌다(덮지 않는다). 받은 뒤 지워진 이름은 덮어쓰기 · 둘 다 유지를 골라도 새로 쓸 뿐이다.
    // ponytail: 목록 전체를 받는다 — 항목이 수만 개인 폴더에 파일 하나를 올리면 확인 1번이 목록 쪽수(1000개당 1번)가 된다.
    // 그런 폴더가 흔하면 그 폴더로 가는 파일 수가 적을 때 파일마다 확인으로 돌린다.
    async fn fm_dest_dir(&mut self, parent: &str) -> Result<&mut FmDestDir, String> {
        let remote = self.remote;
        let slot = match self.dest_dirs.entry(parent.to_string()) {
            Entry::Occupied(slot) => slot.into_mut(),
            Entry::Vacant(slot) => {
                let listing = remote.fm_dest_listing(parent).await.map(FmDestDir::from_entries);
                if let Err(e) = &listing {
                    // 경로는 적지 않는다(원격 경로) — 파일마다 확인으로 돌아갈 뿐 전송은 계속된다
                    log::info!("[file-manager] destination listing failed, checking files one by one: {e}");
                }
                slot.insert(listing)
            }
        };
        slot.as_mut().map_err(|e| e.clone())
    }

    /// 로컬 파일을 SFTP `.gpv-part` 에 쓰고 제 이름으로 바꾼 뒤 수정 시각(· 권한) 복원.
    #[allow(clippy::too_many_arguments)]
    async fn fm_ssh_upload_file(&mut self, ssh: &FmSshRemote, file: &FmPlanFile, parent: &str, final_name: &str, dest: &str, display: &str, overwrite: bool) -> FmFileResult {
        let style = ssh.style;
        let part = fm_remote_join(parent, &format!("{final_name}{FM_PART_SUFFIX}"), style);

        let copied = async {
            let mut src = tokio::fs::File::open(&file.src)
                .await
                .map_err(|e| FmFileResult::Failed(text_file_manager::fm_read_failed(&file.src, &e)))?;
            let mut out = ssh
                .sftp
                .create(ssh.wire(&part))
                .await
                .map_err(|e| FmFileResult::Failed(text_file_manager::fm_write_failed(&part, &e)))?;
            let mut buf = vec![0u8; FM_COPY_CHUNK];
            loop {
                let n = tokio::select! {
                    _ = self.cancel.cancelled() => return Err(FmFileResult::Cancelled),
                    r = src.read(&mut buf) => r.map_err(|e| FmFileResult::Failed(text_file_manager::fm_read_failed(&file.src, &e)))?,
                };
                if n == 0 {
                    break;
                }
                tokio::select! {
                    _ = self.cancel.cancelled() => return Err(FmFileResult::Cancelled),
                    r = out.write_all(&buf[..n]) => r.map_err(|e| FmFileResult::Failed(text_file_manager::fm_write_failed(&part, &e)))?,
                }
                self.fm_add_bytes(n as u64);
            }
            // 닫기가 밀린 쓰기 응답을 전부 기다린다 — 서버가 거절한 쓰기가 여기서 드러난다.
            out.shutdown()
                .await
                .map_err(|e| FmFileResult::Failed(text_file_manager::fm_write_failed(&part, &e)))?;
            Ok(())
        }
        .await;
        if let Err(r) = copied {
            fm_ssh_remove_part(ssh, &part).await;
            return r;
        }
        if let Err(e) = ssh.fm_ssh_replace(&part, dest, overwrite).await {
            fm_ssh_remove_part(ssh, &part).await;
            return FmFileResult::Failed(text_file_manager::fm_finish_failed(display, &e));
        }
        let mode = if cfg!(unix) && style == FmPathStyle::Unix { file.mode } else { None };
        if let Err(e) = ssh.fm_ssh_set_times(dest, file.mtime_secs, mode).await {
            // 내용은 다 옮겨졌다 — 시각 · 권한을 못 맞춘 것으로 파일을 실패시키지 않는다.
            log::info!("[file-manager] remote times not restored ({:?}): {e}", fm_sftp_code(&e));
        }
        FmFileResult::Done
    }

    /// 뷰어 net 에 파일 하나를 맡기고 끝을 기다린다. 진행은 이 파일에서 오간 누적 바이트로 오므로 엔진의 전체 누적으로 옮긴다.
    async fn fm_rd_transfer_file(&mut self, rd: &FmRdRemote, file: &FmPlanFile, display: &str, start: impl FnOnce(u32) -> GuiToViewerNetMessage) -> FmFileResult {
        let cancel = self.cancel;
        let mut counted = 0u64;
        let end = rd
            .fm_rd_transfer(start, cancel, |news| {
                if let ViewerFileTransferNews::Progress(bytes_done) = news {
                    self.fm_add_bytes(bytes_done.saturating_sub(counted));
                    counted = counted.max(bytes_done);
                }
            })
            .await;
        match end {
            FmRdTransferEnd::Done => {
                // 마지막 진행 통지는 초당 10건 상한에 걸려 빠졌을 수 있다 — 화면의 누적이 파일 크기에 닿게
                self.fm_add_bytes(file.bytes.saturating_sub(counted));
                FmFileResult::Done
            }
            FmRdTransferEnd::Failed(reason) => FmFileResult::Failed(text_file_manager::fm_rd_transfer_failed(display, &reason)),
            FmRdTransferEnd::Cancelled => FmFileResult::Cancelled,
            FmRdTransferEnd::Disconnected => FmFileResult::Disconnected,
        }
    }
}

/// 실패한 파일의 원격 `.gpv-part` 를 지운다. 못 지워도(연결이 끊겼다) 그 파일은 이미 실패다 — 로그만.
async fn fm_ssh_remove_part(ssh: &FmSshRemote, part: &str) {
    match ssh.fm_ssh_exists(part).await {
        Ok(false) => {}
        _ => {
            if let Err(e) = ssh.sftp.remove_file(ssh.wire(part)).await {
                log::warn!("[file-manager] remote partial file not removed: {e}");
            }
        }
    }
}

/// 받는 쪽 로컬 경로 = `dest_dir` + 검사를 통과한 조각들. 원격이 준 경로 문자열은 쓰지 않는다.
fn fm_local_dest(dest_dir: &str, rel: &[String]) -> PathBuf {
    let mut p = PathBuf::from(dest_dir);
    for c in rel {
        p.push(c);
    }
    p
}

fn fm_remote_dest(dest_dir: &str, rel: &[String], style: FmPathStyle) -> String {
    rel.iter().fold(dest_dir.to_string(), |acc, c| fm_remote_join(&acc, c, style))
}

/// 수정 시각 복원. 못 맞춰도 내용은 다 받았다 — 파일을 실패시키지 않는다.
fn fm_local_restore_times(dest: &Path, mtime_secs: Option<i64>) {
    let Some(secs) = mtime_secs.and_then(|s| u64::try_from(s).ok()) else { return };
    let when = SystemTime::UNIX_EPOCH + Duration::from_secs(secs);
    let r = std::fs::OpenOptions::new().write(true).open(dest).and_then(|f| f.set_modified(when));
    if let Err(e) = r {
        log::info!("[file-manager] local mtime not restored: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ssh::ssh_connect::ssh_test_server::{ssh_test_server_start, SshTestServer};
    use crate::ssh::ssh_connect::{SshClientEnv, SshScriptedPrompter, SshTarget};
    use crate::ssh::ssh_sftp::ssh_sftp_open;
    use crate::ssh::ssh_sftp::ssh_sftp_test_fs::SSH_SFTP_TEST_FAKE_BYTES;

    #[test]
    fn fm_progress_is_at_most_ten_per_second() {
        let t0 = Instant::now();
        let mut m = FmProgressMeter { started: t0, last: None };
        assert_eq!(m.fm_progress_tick(t0 + Duration::from_millis(50), 500), Some((500, 10_000)));
        assert_eq!(m.fm_progress_tick(t0 + Duration::from_millis(100), 900), None);
        assert_eq!(m.fm_progress_tick(t0 + Duration::from_millis(149), 900), None);
        assert_eq!(m.fm_progress_tick(t0 + Duration::from_millis(150), 1500), Some((1500, 10_000)));
    }

    #[test]
    fn fm_transfer_event_json_matches_ts_union() {
        let e = FmTransferEvent::Progress { bytes_done: 3, bytes_per_sec: 4 };
        assert_eq!(serde_json::to_string(&e).unwrap(), r#"{"type":"progress","bytesDone":3,"bytesPerSec":4}"#);
        let e = FmTransferEvent::FileEnded { index: 1, outcome: FmFileOutcome::Failed, message: None };
        assert_eq!(serde_json::to_string(&e).unwrap(), r#"{"type":"fileEnded","index":1,"outcome":"failed","message":null}"#);
        let e = FmTransferEvent::FileStarted { index: 0, path: "p".into(), bytes: 2 };
        assert_eq!(serde_json::to_string(&e).unwrap(), r#"{"type":"fileStarted","index":0,"path":"p","bytes":2}"#);
        let a: FmConflictAnswer = serde_json::from_str(r#""keepBoth""#).unwrap();
        assert_eq!(a, FmConflictAnswer::KeepBoth);
        let d: FmTransferDirection = serde_json::from_str(r#""download""#).unwrap();
        assert_eq!(d, FmTransferDirection::Download);
        let it: FmTransferItem = serde_json::from_str(r#"{"path":"/a","isDir":true}"#).unwrap();
        assert_eq!(it.path, "/a");
        let s = FmTransferSummary { done: 1, skipped: 2, failed: 3, cancelled: true, disconnected: false };
        assert_eq!(serde_json::to_string(&s).unwrap(), r#"{"done":1,"skipped":2,"failed":3,"cancelled":true,"disconnected":false}"#);
        let s = FmTransferSummary { done: 1, disconnected: true, ..Default::default() };
        assert_eq!(serde_json::to_string(&s).unwrap(), r#"{"done":1,"skipped":0,"failed":0,"cancelled":false,"disconnected":true}"#);
    }

    // ── 테스트 안 SFTP 서버 왕복 ────────────────────────────────────────────

    struct FmTestRig {
        _srv: SshTestServer,
        _known: tempfile::TempDir,
        /// 서버가 `/` 로 보이는 폴더.
        remote_root: tempfile::TempDir,
        /// 이 PC 쪽 작업 폴더.
        local: tempfile::TempDir,
        remote: std::sync::Arc<FmSshRemote>,
    }

    fn fm_test_rig(fakes: &[(&str, &str)]) -> FmTestRig {
        let srv = ssh_test_server_start();
        let remote_root = tempfile::tempdir().expect("tempdir");
        *srv.state.sftp_root.lock().unwrap_or_else(|e| e.into_inner()) = Some(remote_root.path().to_path_buf());
        *srv.state.sftp_fakes.lock().unwrap_or_else(|e| e.into_inner()) =
            fakes.iter().map(|(d, n)| (d.to_string(), n.to_string())).collect();
        let known = tempfile::tempdir().expect("tempdir");
        let target = SshTarget {
            label: "fm-test".into(),
            host: "127.0.0.1".into(),
            port: srv.port,
            user: Some("tester".into()),
            identity_file: None,
        };
        let env = SshClientEnv {
            known_hosts: known.path().join("known_hosts"),
            default_identities: Vec::new(),
            use_agent: false,
            secrets: None,
        };
        let mut p = SshScriptedPrompter {
            answers: ["yes", "secret"].iter().map(|s| s.to_string()).collect(),
            asked: Vec::new(),
            said: String::new(),
        };
        let remote = tauri::async_runtime::block_on(async {
            let c = ssh_sftp_open(&target, &env, &mut p).await.expect("sftp open");
            FmSshRemote::fm_ssh_attach("fm-test", c.handle, c.sftp).await.expect("attach")
        });
        FmTestRig {
            _srv: srv,
            _known: known,
            remote_root,
            local: tempfile::tempdir().expect("tempdir"),
            remote: std::sync::Arc::new(remote),
        }
    }

    /// 압축되지 않는 바이트(같은 값 반복이면 전송 버그가 숨는다).
    fn fm_test_bytes(len: usize, seed: u32) -> Vec<u8> {
        let mut x = seed.wrapping_mul(2_654_435_761).wrapping_add(1);
        (0..len)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                (x & 0xff) as u8
            })
            .collect()
    }

    fn fm_run(
        rig: &FmTestRig,
        direction: FmTransferDirection,
        items: &[(&str, bool)],
        dest: &str,
        on_event: impl FnMut(&FmTransferEvent, &CancellationToken, &mpsc::UnboundedSender<FmConflictReply>) + Send,
    ) -> (FmTransferSummary, Vec<FmTransferEvent>) {
        fm_run_with(rig, direction, items, dest, false, on_event)
    }

    fn fm_run_with(
        rig: &FmTestRig,
        direction: FmTransferDirection,
        items: &[(&str, bool)],
        dest: &str,
        skip_identical: bool,
        mut on_event: impl FnMut(&FmTransferEvent, &CancellationToken, &mpsc::UnboundedSender<FmConflictReply>) + Send,
    ) -> (FmTransferSummary, Vec<FmTransferEvent>) {
        let cancel = CancellationToken::new();
        let (tx, mut rx) = mpsc::unbounded_channel();
        let items: Vec<FmTransferItem> = items.iter().map(|(p, d)| FmTransferItem { path: p.to_string(), is_dir: *d }).collect();
        let mut events = Vec::new();
        let conn = FmRemoteConn::Ssh(rig.remote.clone());
        let summary = tauri::async_runtime::block_on(fm_transfer_execute(
            &conn,
            direction,
            &items,
            dest,
            skip_identical,
            |e| {
                on_event(&e, &cancel, &tx);
                events.push(e);
            },
            &cancel,
            &mut rx,
        ))
        .expect("transfer");
        (summary, events)
    }

    fn fm_no_events(_: &FmTransferEvent, _: &CancellationToken, _: &mpsc::UnboundedSender<FmConflictReply>) {}

    fn fm_files_under(root: &Path) -> Vec<String> {
        let mut out = Vec::new();
        let mut stack = vec![root.to_path_buf()];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p.clone());
                }
                out.push(p.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/"));
            }
        }
        out.sort();
        out
    }

    #[test]
    fn fm_sftp_list_mkdir_rename_delete_roundtrip() {
        let rig = fm_test_rig(&[]);
        let root = rig.remote_root.path();
        std::fs::create_dir_all(root.join("tree/inner")).unwrap();
        std::fs::write(root.join("tree/a.txt"), b"hello").unwrap();
        std::fs::write(root.join("tree/inner/b.txt"), b"x").unwrap();
        assert_eq!(rig.remote.info.home, "/");
        assert_eq!(rig.remote.style, FmPathStyle::Unix);
        assert!(rig.remote.info.delete_is_permanent);
        tauri::async_runtime::block_on(async {
            assert_eq!(rig.remote.fm_ssh_roots().await, vec!["/".to_string()]);
            let mut list = rig.remote.fm_ssh_list("/tree").await.unwrap();
            list.sort_by(|a, b| a.name.cmp(&b.name));
            assert_eq!(list.iter().map(|e| (e.name.as_str(), e.kind)).collect::<Vec<_>>(), [("a.txt", super::super::FmEntryKind::File), ("inner", super::super::FmEntryKind::Dir)]);
            assert_eq!(list[0].size, 5);
            assert!(list[0].mtime_ms.is_some());

            rig.remote.fm_ssh_mkdir("/tree/new").await.unwrap();
            assert!(root.join("tree/new").is_dir());
            assert_eq!(rig.remote.fm_ssh_mkdir("/tree/new").await.unwrap_err().code, ErrorCode::AlreadyExists);

            let to = rig.remote.fm_ssh_rename("/tree/a.txt", "c.txt").await.unwrap();
            assert_eq!(to, "/tree/c.txt");
            assert!(root.join("tree/c.txt").is_file() && !root.join("tree/a.txt").exists());
            assert_eq!(rig.remote.fm_ssh_rename("/tree/c.txt", "new").await.unwrap_err().code, ErrorCode::AlreadyExists);
            assert!(rig.remote.fm_ssh_rename("/tree/c.txt", "../x").await.is_err());

            rig.remote.fm_ssh_delete(&["/tree".to_string()]).await.unwrap();
            assert!(!root.join("tree").exists(), "recursive delete removes the folder");
            assert_eq!(rig.remote.fm_ssh_list("/tree").await.unwrap_err().code, ErrorCode::NotFound);
        });
    }

    #[test]
    fn fm_download_and_upload_preserve_bytes_and_folders() {
        let rig = fm_test_rig(&[]);
        let root = rig.remote_root.path();
        let big = fm_test_bytes(3 * 1024 * 1024 + 17, 1);
        let small = fm_test_bytes(1000, 2);
        std::fs::create_dir_all(root.join("src/sub")).unwrap();
        std::fs::create_dir_all(root.join("src/empty")).unwrap();
        std::fs::write(root.join("src/big.bin"), &big).unwrap();
        std::fs::write(root.join("src/sub/small.txt"), &small).unwrap();
        std::fs::write(root.join("top.txt"), b"top").unwrap();
        let old = SystemTime::UNIX_EPOCH + Duration::from_secs(1_600_000_000);
        std::fs::File::options().write(true).open(root.join("top.txt")).unwrap().set_modified(old).unwrap();

        // 받기
        let down = rig.local.path().join("down");
        std::fs::create_dir(&down).unwrap();
        let dest = down.to_string_lossy().into_owned();
        let (s, events) = fm_run(&rig, FmTransferDirection::Download, &[("/src", true), ("/top.txt", false)], &dest, fm_no_events);
        assert_eq!(s, FmTransferSummary { done: 3, skipped: 0, failed: 0, cancelled: false, disconnected: false });
        assert_eq!(events[0], FmTransferEvent::Planned { files: 3, bytes: (big.len() + small.len() + 3) as u64 });
        assert_eq!(std::fs::read(down.join("src/big.bin")).unwrap(), big);
        assert_eq!(std::fs::read(down.join("src/sub/small.txt")).unwrap(), small);
        assert!(down.join("src/empty").is_dir(), "empty folders are transferred");
        assert_eq!(std::fs::metadata(down.join("top.txt")).unwrap().modified().unwrap(), old, "mtime restored");
        assert!(events.iter().any(|e| matches!(e, FmTransferEvent::Progress { .. })));
        assert!(!fm_files_under(&down).iter().any(|p| p.ends_with(FM_PART_SUFFIX)));

        // 보내기 — 받은 것을 원격의 다른 폴더로
        std::fs::create_dir(root.join("up")).unwrap();
        let src = down.join("src").to_string_lossy().into_owned();
        let top = down.join("top.txt").to_string_lossy().into_owned();
        let (s, _) = fm_run(&rig, FmTransferDirection::Upload, &[(&src, true), (&top, false)], "/up", fm_no_events);
        assert_eq!(s, FmTransferSummary { done: 3, skipped: 0, failed: 0, cancelled: false, disconnected: false });
        assert_eq!(std::fs::read(root.join("up/src/big.bin")).unwrap(), big);
        assert_eq!(std::fs::read(root.join("up/src/sub/small.txt")).unwrap(), small);
        assert!(root.join("up/src/empty").is_dir());
        assert_eq!(std::fs::metadata(root.join("up/top.txt")).unwrap().modified().unwrap(), old, "remote mtime restored");
        assert!(!fm_files_under(root).iter().any(|p| p.ends_with(FM_PART_SUFFIX)));
    }

    #[test]
    fn fm_conflict_answers_overwrite_skip_keep_both_and_apply_to_rest() {
        let rig = fm_test_rig(&[]);
        let root = rig.remote_root.path();
        std::fs::create_dir(root.join("dst")).unwrap();
        for n in ["o.txt", "s.txt", "k.txt"] {
            std::fs::write(root.join("dst").join(n), b"old").unwrap();
            std::fs::write(rig.local.path().join(n), b"new").unwrap();
        }
        let local = |n: &str| rig.local.path().join(n).to_string_lossy().into_owned();
        let (o, s, k) = (local("o.txt"), local("s.txt"), local("k.txt"));
        let mut answers = vec![FmConflictAnswer::Overwrite, FmConflictAnswer::Skip, FmConflictAnswer::KeepBoth].into_iter();
        let (summary, events) = fm_run(&rig, FmTransferDirection::Upload, &[(&o, false), (&s, false), (&k, false)], "/dst", |e, _, tx| {
            if let FmTransferEvent::Conflict { .. } = e {
                tx.send(FmConflictReply { answer: answers.next().unwrap(), apply_to_rest: false, skip_identical: false }).unwrap();
            }
        });
        assert_eq!(summary, FmTransferSummary { done: 2, skipped: 1, failed: 0, cancelled: false, disconnected: false });
        assert_eq!(events.iter().filter(|e| matches!(e, FmTransferEvent::Conflict { .. })).count(), 3);
        assert_eq!(std::fs::read(root.join("dst/o.txt")).unwrap(), b"new");
        assert_eq!(std::fs::read(root.join("dst/s.txt")).unwrap(), b"old");
        assert_eq!(std::fs::read(root.join("dst/k.txt")).unwrap(), b"old");
        assert_eq!(std::fs::read(root.join("dst/k (1).txt")).unwrap(), b"new");

        // 받기 쪽 + "남은 항목에 모두 적용": 두 충돌에 한 번만 묻는다.
        let down = rig.local.path().join("down");
        std::fs::create_dir(&down).unwrap();
        std::fs::write(down.join("o.txt"), b"mine").unwrap();
        std::fs::write(down.join("s.txt"), b"mine").unwrap();
        let (summary, events) = fm_run(
            &rig,
            FmTransferDirection::Download,
            &[("/dst/o.txt", false), ("/dst/s.txt", false)],
            &down.to_string_lossy(),
            |e, _, tx| {
                if let FmTransferEvent::Conflict { .. } = e {
                    tx.send(FmConflictReply { answer: FmConflictAnswer::KeepBoth, apply_to_rest: true, skip_identical: false }).unwrap();
                }
            },
        );
        assert_eq!(summary.done, 2);
        assert_eq!(events.iter().filter(|e| matches!(e, FmTransferEvent::Conflict { .. })).count(), 1);
        assert_eq!(std::fs::read(down.join("o (1).txt")).unwrap(), b"new");
        assert_eq!(std::fs::read(down.join("s (1).txt")).unwrap(), b"old");
        assert_eq!(std::fs::read(down.join("o.txt")).unwrap(), b"mine");
    }

    fn fm_test_write_at(path: &Path, bytes: &[u8], mtime_secs: u64) {
        std::fs::write(path, bytes).unwrap();
        let at = SystemTime::UNIX_EPOCH + Duration::from_secs(mtime_secs);
        std::fs::File::options().write(true).open(path).unwrap().set_modified(at).unwrap();
    }

    /// "같은 파일은 건너뛰기"는 고른 뒤에만, 크기 · 수정 시각(2초)이 맞는 파일만 묻지 않고 건너뛴다 — 고른 그 파일에도 걸린다.
    #[test]
    fn fm_skip_identical_skips_only_matching_files_once_chosen() {
        let rig = fm_test_rig(&[]);
        let root = rig.remote_root.path();
        std::fs::create_dir(root.join("dst")).unwrap();
        const T: u64 = 1_700_000_000;
        // (이름, 원격 내용, 원격 시각, 로컬 내용, 로컬 시각)
        let cases: [(&str, &[u8], u64, &[u8], u64); 4] = [
            ("1-same.txt", b"abc", T, b"abc", T),
            ("2-same-fat.txt", b"xyz", T, b"xyz", T + 2),
            ("3-newer.txt", b"old", T, b"new", T + 10),
            ("4-size.txt", b"old", T, b"longer", T),
        ];
        for (name, remote, remote_at, local, local_at) in cases {
            fm_test_write_at(&root.join("dst").join(name), remote, remote_at);
            fm_test_write_at(&rig.local.path().join(name), local, local_at);
        }
        let items: Vec<String> = cases.iter().map(|c| rig.local.path().join(c.0).to_string_lossy().into_owned()).collect();
        let items: Vec<(&str, bool)> = items.iter().map(|p| (p.as_str(), false)).collect();
        let mut asked = Vec::new();
        let (summary, _) = fm_run(&rig, FmTransferDirection::Upload, &items, "/dst", |e, _, tx| {
            if let FmTransferEvent::Conflict { path } = e {
                asked.push(path.clone());
                // 첫 질문에서 "같은 파일은 건너뛰기" + 덮어쓰기 — 첫 파일은 같은 파일이라 덮지 않고 건너뛴다
                let skip_identical = asked.len() == 1;
                tx.send(FmConflictReply { answer: FmConflictAnswer::Overwrite, apply_to_rest: false, skip_identical }).unwrap();
            }
        });
        assert_eq!(asked, ["/dst/1-same.txt", "/dst/3-newer.txt", "/dst/4-size.txt"], "같은 파일(2초 안)은 다시 묻지 않는다");
        assert_eq!(summary, FmTransferSummary { done: 2, skipped: 2, failed: 0, cancelled: false, disconnected: false });
        assert_eq!(std::fs::read(root.join("dst/1-same.txt")).unwrap(), b"abc");
        assert_eq!(std::fs::read(root.join("dst/2-same-fat.txt")).unwrap(), b"xyz");
        assert_eq!(std::fs::read(root.join("dst/3-newer.txt")).unwrap(), b"new");
        assert_eq!(std::fs::read(root.join("dst/4-size.txt")).unwrap(), b"longer");

        // 받기도 같다 — 이 PC 쪽 파일의 크기 · 수정 시각과 견준다. 고르지 않으면 같은 파일도 지금처럼 묻는다.
        let down = rig.local.path().join("down");
        std::fs::create_dir(&down).unwrap();
        fm_test_write_at(&down.join("1-same.txt"), b"abc", T);
        let mut asked = 0;
        let (summary, _) = fm_run(&rig, FmTransferDirection::Download, &[("/dst/1-same.txt", false)], &down.to_string_lossy(), |e, _, tx| {
            if let FmTransferEvent::Conflict { .. } = e {
                asked += 1;
                tx.send(FmConflictReply { answer: FmConflictAnswer::Skip, apply_to_rest: false, skip_identical: false }).unwrap();
            }
        });
        assert_eq!((asked, summary.skipped), (1, 1), "기본은 꺼짐 — 같은 파일이어도 묻는다");
        let (summary, _) = fm_run(&rig, FmTransferDirection::Download, &[("/dst/1-same.txt", false), ("/dst/3-newer.txt", false)], &down.to_string_lossy(), |e, _, tx| {
            if let FmTransferEvent::Conflict { .. } = e {
                tx.send(FmConflictReply { answer: FmConflictAnswer::KeepBoth, apply_to_rest: false, skip_identical: true }).unwrap();
            }
        });
        assert_eq!((summary.done, summary.skipped), (1, 1), "같은 파일은 건너뛰고, 없는 파일은 그냥 받는다: {summary:?}");
        assert!(!down.join("1-same (1).txt").exists());
        assert_eq!(std::fs::read(down.join("3-newer.txt")).unwrap(), b"new");
    }

    /// [이어서 전송] — 끊긴 폴더 전송을 같은 항목으로 다시 돌리면 앞서 다 옮긴 파일은 묻지 않고 건너뛰고, 없는 파일만 옮긴다.
    /// 이름만 같고 내용이 다른 파일은 지금처럼 묻는다(말없이 덮거나 빼지 않는다).
    #[test]
    fn fm_resume_skips_finished_files_without_asking_and_sends_the_rest() {
        let rig = fm_test_rig(&[]);
        let root = rig.remote_root.path();
        const T: u64 = 1_700_000_000;
        let src = rig.local.path().join("rec");
        std::fs::create_dir_all(src.join("sub")).unwrap();
        fm_test_write_at(&src.join("1-done.bin"), b"first", T);
        fm_test_write_at(&src.join("2-cut.bin"), b"second", T);
        fm_test_write_at(&src.join("sub").join("3-later.bin"), b"third", T);
        fm_test_write_at(&src.join("4-changed.bin"), b"newer", T + 60);
        // 끊기기 전까지: 1 은 다 갔고(시각 복원까지), 2 는 받는 중이라 `.gpv-part` 뿐이었고, 3 은 아직이다. 4 는 이름만 같은 다른 파일.
        std::fs::create_dir_all(root.join("dst/rec")).unwrap();
        fm_test_write_at(&root.join("dst/rec/1-done.bin"), b"first", T);
        fm_test_write_at(&root.join("dst/rec/4-changed.bin"), b"older", T);
        let item = src.to_string_lossy().into_owned();
        let mut asked = Vec::new();
        let (summary, _) = fm_run_with(&rig, FmTransferDirection::Upload, &[(item.as_str(), true)], "/dst", true, |e, _, tx| {
            if let FmTransferEvent::Conflict { path } = e {
                asked.push(path.clone());
                tx.send(FmConflictReply { answer: FmConflictAnswer::Overwrite, apply_to_rest: false, skip_identical: false }).unwrap();
            }
        });
        assert_eq!(asked, ["/dst/rec/4-changed.bin"], "다 옮긴 파일은 묻지 않고, 내용이 다른 파일만 묻는다");
        assert_eq!(summary, FmTransferSummary { done: 3, skipped: 1, failed: 0, cancelled: false, disconnected: false });
        assert_eq!(std::fs::read(root.join("dst/rec/2-cut.bin")).unwrap(), b"second");
        assert_eq!(std::fs::read(root.join("dst/rec/sub/3-later.bin")).unwrap(), b"third");
        assert_eq!(std::fs::read(root.join("dst/rec/4-changed.bin")).unwrap(), b"newer");

        // 한 번 더 이어도(전부 끝난 뒤) 아무것도 다시 옮기지 않는다 — 받기 방향도 같다
        let (again, _) = fm_run_with(&rig, FmTransferDirection::Upload, &[(item.as_str(), true)], "/dst", true, fm_no_events);
        assert_eq!(again, FmTransferSummary { done: 0, skipped: 4, failed: 0, cancelled: false, disconnected: false });
        let down = rig.local.path().join("down");
        std::fs::create_dir(&down).unwrap();
        std::fs::create_dir(down.join("rec")).unwrap();
        fm_test_write_at(&down.join("rec").join("1-done.bin"), b"first", T);
        let (back, _) = fm_run_with(&rig, FmTransferDirection::Download, &[("/dst/rec", true)], &down.to_string_lossy(), true, fm_no_events);
        assert_eq!(back, FmTransferSummary { done: 3, skipped: 1, failed: 0, cancelled: false, disconnected: false });
        assert_eq!(std::fs::read(down.join("rec/sub/3-later.bin")).unwrap(), b"third");
    }

    /// 올리기는 받는 폴더 목록을 한 번만 받는다(session-1). 목록을 받은 뒤 원격에 생긴 같은 이름은 덮지 않고 그 파일만 실패한다.
    #[test]
    fn fm_upload_never_overwrites_a_name_that_appeared_after_the_listing() {
        let rig = fm_test_rig(&[]);
        let root = rig.remote_root.path();
        std::fs::create_dir(root.join("r")).unwrap();
        for n in ["a.txt", "b.txt"] {
            std::fs::write(rig.local.path().join(n), b"mine").unwrap();
        }
        let local = |n: &str| rig.local.path().join(n).to_string_lossy().into_owned();
        let (a, b) = (local("a.txt"), local("b.txt"));
        let (summary, events) = fm_run(&rig, FmTransferDirection::Upload, &[(&a, false), (&b, false)], "/r", |e, _, _| {
            // 첫 파일을 올리며 목록을 받았다 — 둘째 파일을 시작할 때 원격에 같은 이름이 생긴다
            if let FmTransferEvent::FileStarted { index: 1, .. } = e {
                std::fs::write(root.join("r/b.txt"), b"theirs").unwrap();
            }
        });
        assert_eq!(summary, FmTransferSummary { done: 1, skipped: 0, failed: 1, cancelled: false, disconnected: false }, "{events:?}");
        assert_eq!(std::fs::read(root.join("r/b.txt")).unwrap(), b"theirs", "덮어쓰지 않는다");
        assert_eq!(fm_files_under(&root.join("r")), ["a.txt", "b.txt"], "남은 .gpv-part 없음");

        // 대소문자만 다른 이름은 원격에 직접 묻는다 — 대소문자를 가리지 않는 파일시스템이면 충돌로 묻는다
        std::fs::write(rig.local.path().join("A.TXT"), b"upper").unwrap();
        let mut asked = 0;
        let (summary, _) = fm_run(&rig, FmTransferDirection::Upload, &[(&local("A.TXT"), false)], "/r", |e, _, tx| {
            if let FmTransferEvent::Conflict { .. } = e {
                asked += 1;
                tx.send(FmConflictReply::skip_once()).unwrap();
            }
        });
        let case_blind = !std::fs::read_dir(root.join("r")).unwrap().flatten().any(|e| e.file_name() == "A.TXT") && root.join("r/A.TXT").exists();
        if case_blind {
            assert_eq!((asked, summary.skipped), (1, 1));
            assert_eq!(std::fs::read(root.join("r/a.txt")).unwrap(), b"mine");
        } else {
            assert_eq!((asked, summary.done), (0, 1));
        }
    }

    #[test]
    fn fm_cancel_leaves_no_part_files_and_keeps_finished_ones() {
        let rig = fm_test_rig(&[]);
        let root = rig.remote_root.path();
        std::fs::create_dir(root.join("c")).unwrap();
        std::fs::write(root.join("c/1-first.txt"), b"first").unwrap();
        std::fs::write(root.join("c/2-big.bin"), fm_test_bytes(16 * 1024 * 1024, 3)).unwrap();
        // 진행 이벤트는 0.1초에 한 번이다 — 첫 파일에서 한 번 나가고, 큰 파일(16MB)을 받는 도중에 다음 것이 나간다.
        let down = rig.local.path().join("down");
        std::fs::create_dir(&down).unwrap();
        let (s, _) = fm_run(
            &rig,
            FmTransferDirection::Download,
            &[("/c/1-first.txt", false), ("/c/2-big.bin", false)],
            &down.to_string_lossy(),
            |e, cancel, _| {
                // 큰 파일의 첫 조각을 쓴 뒤 취소한다 — `.gpv-part` 가 실제로 반쯤 차 있는 상태.
                if matches!(e, FmTransferEvent::Progress { bytes_done, .. } if *bytes_done > 5) {
                    cancel.cancel();
                }
            },
        );
        assert!(s.cancelled);
        assert_eq!(s.done, 1);
        assert_eq!(fm_files_under(&down), ["1-first.txt"], "finished file kept, partial removed");

        // 보내기 쪽도 같다.
        let big = rig.local.path().join("big.bin");
        std::fs::write(&big, fm_test_bytes(4 * 1024 * 1024, 4)).unwrap();
        std::fs::create_dir(root.join("u")).unwrap();
        let (s, _) = fm_run(&rig, FmTransferDirection::Upload, &[(&big.to_string_lossy(), false)], "/u", |e, cancel, _| {
            if matches!(e, FmTransferEvent::Progress { .. }) {
                cancel.cancel();
            }
        });
        assert!(s.cancelled);
        assert!(fm_files_under(&root.join("u")).is_empty(), "no remote .gpv-part after cancel");
    }

    /// 원격이 `../escape.txt` · `..\escape2.txt` · `a/b` 같은 이름을 주면 그 파일만 실패하고 받는 폴더 밖에는 아무것도 생기지 않는다.
    /// (`..` 자체는 russh-sftp 나열이 걸러 이 앱까지 오지 않는다.)
    #[test]
    fn fm_download_refuses_remote_names_that_escape_the_destination() {
        let rig = fm_test_rig(&[("/evil", "../escape.txt"), ("/evil", "..\\escape2.txt"), ("/evil", "a/b")]);
        let root = rig.remote_root.path();
        std::fs::create_dir(root.join("evil")).unwrap();
        std::fs::write(root.join("evil/good.txt"), b"good").unwrap();
        let base = rig.local.path();
        let dest = base.join("dest");
        std::fs::create_dir(&dest).unwrap();
        let (s, events) = fm_run(&rig, FmTransferDirection::Download, &[("/evil", true)], &dest.to_string_lossy(), fm_no_events);
        assert_eq!(s.done, 1);
        assert_eq!(s.failed, 3, "each unsafe name fails on its own: {events:?}");
        let here = text_file_manager::fm_name_not_creatable_here().to_string();
        let failed_msgs = events.iter().filter_map(|e| match e {
            FmTransferEvent::FileEnded { outcome: FmFileOutcome::Failed, message, .. } => message.clone(),
            _ => None,
        });
        assert!(failed_msgs.into_iter().all(|m| m == here));
        assert_eq!(fm_files_under(base), ["dest", "dest/evil", "dest/evil/good.txt"], "nothing outside dest");
        assert!(!fm_files_under(base).iter().any(|p| std::fs::read(base.join(p)).ok().as_deref() == Some(SSH_SFTP_TEST_FAKE_BYTES)));
    }
}
