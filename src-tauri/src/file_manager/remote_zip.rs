//! 원격 창의 항목을 원격 PC 가 자기 디스크에서 zip 으로 묶는다(`fm_remote_zip_run`, DOCS/remote-file-transfer-design.md). 원격 데스크톱만 —
//! 호스트가 같은 폴더의 `.gpv-part` 에 쓰고 다 되면 rename 한다. 이쪽은 맡기고 소식을 전송 이벤트(`FmTransferEvent`)로 옮길 뿐이라, 화면은
//! zip 을 파일 하나짜리 전송처럼 그린다(같은 창 자리 · 같은 취소). 경로 · 이름의 진짜 검사는 호스트가 한다 — 신뢰 경계가 거기다.

use std::time::Instant;

use tokio_util::sync::CancellationToken;

use super::remote_desktop::FmRdTransferEnd;
use super::transfer_plan::fm_remote_join;
use super::transfer_run::{FmFileOutcome, FmProgressMeter, FmTransferEvent, FmTransferSummary};
use super::FmRemoteConn;
use crate::error::{ErrorCode, IpcError};
use crate::i18n::{text_file_manager, text_remote};
use crate::remote_viewer_link::ViewerFileTransferNews;

/// zip 의 끝 → 요약과 마지막 이벤트. 취소는 `FileEnded` 를 보내지 않는다 — 받기 · 보내기의 엔진과 같다(화면은 `cancelled` 로 접는다).
fn fm_zip_finish(end: FmRdTransferEnd, zip_path: &str) -> (FmTransferSummary, Option<FmTransferEvent>) {
    let ended = |outcome, message| Some(FmTransferEvent::FileEnded { index: 0, outcome, message });
    match end {
        FmRdTransferEnd::Done => (FmTransferSummary { done: 1, ..Default::default() }, ended(FmFileOutcome::Done, None)),
        FmRdTransferEnd::Failed(reason) => (
            FmTransferSummary { failed: 1, ..Default::default() },
            ended(FmFileOutcome::Failed, Some(text_file_manager::fm_rd_zip_failed(zip_path, &reason))),
        ),
        FmRdTransferEnd::Cancelled => (FmTransferSummary { cancelled: true, ..Default::default() }, None),
        // zip 은 호스트가 자기 디스크에서 만든다 — 이어서 할 조각이 없어 자동 이어 가기에 걸지 않고 실패로 적는다
        FmRdTransferEnd::Disconnected => (
            FmTransferSummary { failed: 1, ..Default::default() },
            ended(FmFileOutcome::Failed, Some(text_file_manager::fm_rd_zip_failed(zip_path, &text_remote::remote_viewer_files_session_ended()))),
        ),
    }
}

/// zip 하나를 끝까지 돈다. `Err` = 시작하지 못했다(SSH 원격 · 고른 항목 없음).
pub(crate) async fn fm_remote_zip_execute(
    conn: &FmRemoteConn,
    dir: &str,
    names: &[String],
    zip_name: &str,
    mut emit: impl FnMut(FmTransferEvent),
    cancel: &CancellationToken,
) -> Result<FmTransferSummary, IpcError> {
    let rd = match conn {
        FmRemoteConn::RemoteDesktop(rd) => rd,
        FmRemoteConn::Ssh(_) => return Err(IpcError::new(ErrorCode::Unsupported, text_file_manager::fm_zip_ssh_unsupported())),
    };
    if names.is_empty() {
        return Err(IpcError::new(ErrorCode::Io, text_file_manager::fm_zip_nothing_selected()));
    }
    let zip_path = fm_remote_join(dir, zip_name, rd.style);
    emit(FmTransferEvent::FileStarted { index: 0, path: zip_path.clone(), bytes: 0 });
    let mut total = 0u64;
    let mut meter = FmProgressMeter::new();
    let end = rd
        .fm_rd_zip(dir, names, zip_name, cancel, |news| match news {
            ViewerFileTransferNews::ZipStarted(total_bytes) => {
                total = total_bytes;
                // 속도는 묶기 시작한 때부터 — 원본을 걷는 동안은 0 바이트다
                meter = FmProgressMeter::new();
                emit(FmTransferEvent::Planned { files: 1, bytes: total_bytes });
            }
            ViewerFileTransferNews::Progress(done) => {
                if let Some((bytes_done, bytes_per_sec)) = meter.fm_progress_tick(Instant::now(), done) {
                    emit(FmTransferEvent::Progress { bytes_done, bytes_per_sec });
                }
            }
            // 끝은 fm_rd_zip 의 반환값으로 온다
            ViewerFileTransferNews::Ended(_) => {}
        })
        .await;
    if end == FmRdTransferEnd::Done && total > 0 {
        // 마지막 진행 통지는 초당 10건 상한에 걸려 빠졌을 수 있다 — 막대가 끝에 닿게
        emit(FmTransferEvent::Progress { bytes_done: total, bytes_per_sec: 0 });
    }
    let (summary, last) = fm_zip_finish(end, &zip_path);
    if let Some(event) = last {
        emit(event);
    }
    log::info!("[file-manager] remote zip of {} items bytes={total} done={} failed={} cancelled={}", names.len(), summary.done, summary.failed, summary.cancelled);
    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fm_zip_finish_maps_the_end_to_one_file_summary() {
        let (s, e) = fm_zip_finish(FmRdTransferEnd::Done, r"C:\d\a.zip");
        assert_eq!(s, FmTransferSummary { done: 1, ..Default::default() });
        assert_eq!(e, Some(FmTransferEvent::FileEnded { index: 0, outcome: FmFileOutcome::Done, message: None }));

        let (s, e) = fm_zip_finish(FmRdTransferEnd::Failed("exists".into()), r"C:\d\a.zip");
        assert_eq!(s, FmTransferSummary { failed: 1, ..Default::default() });
        // 사유는 호스트 문구 그대로, 대상 경로와 함께
        match e {
            Some(FmTransferEvent::FileEnded { index: 0, outcome: FmFileOutcome::Failed, message: Some(m) }) => {
                assert!(m.contains(r"C:\d\a.zip") && m.contains("exists"), "{m}");
            }
            other => panic!("{other:?}"),
        }

        let (s, e) = fm_zip_finish(FmRdTransferEnd::Cancelled, r"C:\d\a.zip");
        assert_eq!(s, FmTransferSummary { cancelled: true, ..Default::default() });
        assert_eq!(e, None, "취소는 FileEnded 를 보내지 않는다");

        // 끊김: zip 은 이을 조각이 없어 자동 이어 가기(disconnected)에 걸지 않고 실패로 적는다
        let (s, e) = fm_zip_finish(FmRdTransferEnd::Disconnected, r"C:\d\a.zip");
        assert_eq!(s, FmTransferSummary { failed: 1, ..Default::default() });
        assert!(matches!(e, Some(FmTransferEvent::FileEnded { outcome: FmFileOutcome::Failed, .. })));
    }
}
