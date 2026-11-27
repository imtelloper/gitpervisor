//! GUI ↔ 호스트 net 제어 링크(설계서 §8.5 표의 첫 줄). 자식 모드에서는 stdio 다 — 이름 있는 소켓이 없어 남의 net 에
//! 붙을 수 없고, GUI 가 죽으면 stdin EOF 로 net 이 끝난다(§9.7). 서비스 모드의 pipe·UDS 는 M2 몫이다.

use gpv_remote_core::host_control_messages::{GuiToHostNetMessage, HostNetToGuiMessage};
use gpv_remote_core::local_frame::LocalFrameKind;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use crate::remote_frame_io::{decode_local_json_message, local_json_frame, open_local_link, read_local_frame, write_frame_bytes, LocalLinkOpenError};

const GUI_REQUEST_QUEUE: usize = 32;

/// GUI 로 가는 응답·이벤트. GUI 가 이미 떠났으면 보낼 곳이 없다 — 그때는 net 도 stdin EOF 로 곧 끝난다.
#[derive(Clone)]
pub struct HostGuiSender(mpsc::UnboundedSender<HostNetToGuiMessage>);

impl HostGuiSender {
    pub fn send(&self, message: HostNetToGuiMessage) {
        // 받는 쪽(쓰기 태스크)이 끝났다 = GUI 가 떠났다. 버릴 수밖에 없다
        let _gui_gone = self.0.send(message);
    }
}

pub struct HostGuiLink {
    /// 채널이 닫히면 GUI 가 떠난 것이다(stdin EOF · 링크 오류).
    pub requests: mpsc::Receiver<GuiToHostNetMessage>,
    pub sender: HostGuiSender,
    /// 마지막 `HostGuiSender` 가 사라지고 쌓인 것을 다 쓰면 끝난다.
    pub writer_done: JoinHandle<()>,
}

/// 버전을 맞춰 본 뒤 읽기·쓰기 태스크를 띄운다.
pub async fn open_host_gui_link<R, W>(mut reader: R, mut writer: W, app_version: &str) -> Result<HostGuiLink, LocalLinkOpenError>
where
    R: AsyncRead + Send + Unpin + 'static,
    W: AsyncWrite + Send + Unpin + 'static,
{
    open_local_link(&mut reader, &mut writer, app_version).await?;

    let (requests_tx, requests) = mpsc::channel(GUI_REQUEST_QUEUE);
    tokio::spawn(async move {
        loop {
            let message = match read_local_frame(&mut reader).await {
                Ok(Some((LocalFrameKind::Json, body))) => match decode_local_json_message::<GuiToHostNetMessage>(&body) {
                    Ok(message) => message,
                    Err(e) => {
                        eprintln!("remote-net: GUI sent a frame that is not a control request: {e}");
                        break;
                    }
                },
                Ok(Some((LocalFrameKind::Video, _))) => {
                    eprintln!("remote-net: GUI sent a video frame on the control link");
                    break;
                }
                Ok(None) => break,
                Err(e) => {
                    eprintln!("remote-net: GUI control link read failed: {e}");
                    break;
                }
            };
            if requests_tx.send(message).await.is_err() {
                break;
            }
        }
    });

    let (events_tx, mut events) = mpsc::unbounded_channel::<HostNetToGuiMessage>();
    let writer_done = tokio::spawn(async move {
        while let Some(message) = events.recv().await {
            let frame = match local_json_frame(&message) {
                Ok(frame) => frame,
                Err(e) => {
                    eprintln!("remote-net: a message for the GUI could not be framed: {e}");
                    continue;
                }
            };
            if let Err(e) = write_frame_bytes(&mut writer, &frame).await {
                eprintln!("remote-net: GUI control link write failed: {e}");
                break;
            }
        }
    });
    Ok(HostGuiLink { requests, sender: HostGuiSender(events_tx), writer_done })
}
