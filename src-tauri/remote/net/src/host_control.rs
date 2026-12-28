//! GUI ↔ 호스트 net 제어 링크(설계서 §8.5 표의 첫 줄). 자식 모드에서는 stdio 다 — 이름 있는 소켓이 없어 남의 net 에
//! 붙을 수 없고, GUI 가 죽으면 stdin EOF 로 net 이 끝난다(§9.7). 서비스 모드의 pipe·UDS 는 M2 몫이다.
//!
//! 로그온 모드(remote-logon-screen §4.1 ①)는 같은 stdio 에 서비스 ↔ net 메시지(`Logon*`)가 섞여 흐른다 — 서비스가 GUI 로도 선다.

use gpv_remote_core::host_control_messages::{GuiToHostNetMessage, HostNetToGuiMessage};
use gpv_remote_core::local_frame::{LocalFrameKind, LogonNetToServiceMessage, LogonServiceToNetMessage};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use crate::remote_frame_io::{decode_local_json_message, local_json_frame, open_local_link, read_local_frame, write_frame_bytes, LocalLinkOpenError};

const GUI_REQUEST_QUEUE: usize = 32;

enum HostLinkOutbound {
    Gui(HostNetToGuiMessage),
    LogonService(LogonNetToServiceMessage),
}

/// GUI 로 가는 응답·이벤트. GUI 가 이미 떠났으면 보낼 곳이 없다 — 그때는 net 도 stdin EOF 로 곧 끝난다.
#[derive(Clone)]
pub struct HostGuiSender(mpsc::UnboundedSender<HostLinkOutbound>);

impl HostGuiSender {
    pub fn send(&self, message: HostNetToGuiMessage) {
        // 받는 쪽(쓰기 태스크)이 끝났다 = GUI 가 떠났다. 버릴 수밖에 없다
        let _gui_gone = self.0.send(HostLinkOutbound::Gui(message));
    }

    /// 로그온 모드에서만 부른다 — 받는 쪽은 net 을 띄운 서비스다.
    pub fn send_to_logon_service(&self, message: LogonNetToServiceMessage) {
        // 서비스가 떠났으면 net 도 stdin EOF 로 곧 끝난다
        let _service_gone = self.0.send(HostLinkOutbound::LogonService(message));
    }
}

#[cfg(test)]
impl HostGuiSender {
    /// 받는 곳이 없는 송신자 — 보낸 것은 버려진다.
    pub(crate) fn detached() -> Self {
        Self(mpsc::unbounded_channel().0)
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
pub async fn open_host_gui_link<R, W>(reader: R, writer: W, app_version: &str) -> Result<HostGuiLink, LocalLinkOpenError>
where
    R: AsyncRead + Send + Unpin + 'static,
    W: AsyncWrite + Send + Unpin + 'static,
{
    open_host_link(reader, writer, app_version, None).await
}

/// 로그온 모드의 링크 — GUI 계약에 더해 서비스가 보낸 `LogonServiceToNetMessage` 를 따로 돌려준다.
pub async fn open_logon_service_link<R, W>(reader: R, writer: W, app_version: &str) -> Result<(HostGuiLink, mpsc::UnboundedReceiver<LogonServiceToNetMessage>), LocalLinkOpenError>
where
    R: AsyncRead + Send + Unpin + 'static,
    W: AsyncWrite + Send + Unpin + 'static,
{
    let (service_tx, service_rx) = mpsc::unbounded_channel();
    Ok((open_host_link(reader, writer, app_version, Some(service_tx)).await?, service_rx))
}

async fn open_host_link<R, W>(mut reader: R, mut writer: W, app_version: &str, logon_service: Option<mpsc::UnboundedSender<LogonServiceToNetMessage>>) -> Result<HostGuiLink, LocalLinkOpenError>
where
    R: AsyncRead + Send + Unpin + 'static,
    W: AsyncWrite + Send + Unpin + 'static,
{
    open_local_link(&mut reader, &mut writer, app_version).await?;

    let (requests_tx, requests) = mpsc::channel(GUI_REQUEST_QUEUE);
    tokio::spawn(async move {
        loop {
            let message = match read_local_frame(&mut reader).await {
                Ok(Some((LocalFrameKind::Json, body))) => {
                    // 서비스 메시지는 맨 위에 type 이 있고 GUI 요청(`{id, request}`)에는 없다 — 둘로 잘못 읽힐 수 없다
                    let service_message = logon_service.as_ref().and_then(|service_tx| Some((service_tx, decode_local_json_message::<LogonServiceToNetMessage>(&body).ok()?)));
                    if let Some((service_tx, message)) = service_message {
                        if service_tx.send(message).is_err() {
                            break;
                        }
                        continue;
                    }
                    match decode_local_json_message::<GuiToHostNetMessage>(&body) {
                        Ok(message) => message,
                        Err(e) => {
                            eprintln!("remote-net: GUI sent a frame that is not a control request: {e}");
                            break;
                        }
                    }
                }
                Ok(Some((LocalFrameKind::Video | LocalFrameKind::ViewVideo, _))) => {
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

    let (events_tx, mut events) = mpsc::unbounded_channel::<HostLinkOutbound>();
    let writer_done = tokio::spawn(async move {
        while let Some(message) = events.recv().await {
            let framed = match &message {
                HostLinkOutbound::Gui(message) => local_json_frame(message),
                HostLinkOutbound::LogonService(message) => local_json_frame(message),
            };
            let frame = match framed {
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
