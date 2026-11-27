//! 도우미가 OS 에 하는 일(디스플레이 열거 · 입력 주입 · 세션 배너 · 잠금)의 호출 지점.
//!
//! 백엔드는 trait 가 아니라 enum 이다 — OS 마다 하나이고 한 빌드에 사는 것은 많아야 둘(실제 + 가짜)이다. M1b 가
//! `Windows(..)` 변형을 더하고 아래 match 마다 분기를 넣는다(주입 · 배너 · 잠금의 실제 코드는 설계서 §9.1 의
//! `inject_windows.rs` · `banner_windows.rs` · `session_lock.rs`). 지금은 실제 백엔드가 없어서 가짜가 아닌 실행은
//! `Unavailable` 이다 — 되는 척하지 않고 빈 디스플레이 목록 · 빈 후보 목록 · "잠기지 않음"을 돌려준다.

use gpv_remote_core::wire::{RemoteDisplay, RemoteInputEvent, RemotePermission, RemoteSessionEndReason};

use crate::capture_supervisor::CaptureChildSpec;

pub(crate) enum DesktopBackend {
    /// 이 OS·빌드에 실제 백엔드가 아직 없다 — 화면은 잡히지 않고 입력은 버려진다.
    Unavailable,
    #[cfg(feature = "fake-agent")]
    Fake(FakeDesktop),
}

// 가짜가 없는 빌드에서는 남는 분기(Unavailable)가 인자를 하나도 쓰지 않는다 — 실제 백엔드가 생기는 M1b 에서 지운다.
#[cfg_attr(not(feature = "fake-agent"), allow(unused_variables))]
impl DesktopBackend {
    /// 비어 있으면 잡을 화면이 없다 — 세션 가드가 `HostNotice { noDisplay }` 를 보낸다.
    pub(crate) fn displays(&mut self) -> Vec<RemoteDisplay> {
        match self {
            Self::Unavailable => Vec::new(),
            #[cfg(feature = "fake-agent")]
            Self::Fake(_) => {
                vec![RemoteDisplay { id: 0, width: crate::capture_args::FAKE_CAPTURE_WIDTH, height: crate::capture_args::FAKE_CAPTURE_HEIGHT, primary: true }]
            }
        }
    }

    /// 캡쳐 자식의 인코더 후보를 시도 순서대로(§6.2). 비어 있으면 띄울 캡쳐가 없다.
    pub(crate) fn capture_child_specs(&self) -> Vec<CaptureChildSpec> {
        match self {
            Self::Unavailable => Vec::new(),
            #[cfg(feature = "fake-agent")]
            Self::Fake(_) => {
                use crate::capture_args::{capture_child_args, CaptureEncoderCandidate};
                [CaptureEncoderCandidate::FakeTestPattern]
                    .into_iter()
                    .map(|candidate| CaptureChildSpec { encoder_name: candidate.encoder_name(), args: capture_child_args(candidate) })
                    .collect()
            }
        }
    }

    /// 세션 표시를 올린다. 내리는 것은 `lower_session_banner` 뿐이고 그것은 세션 종료 정리에서만 불린다 —
    /// net 이 세션 도중 표시를 끌 길이 없다(§5.4).
    pub(crate) fn raise_session_banner(&mut self, label: &str, permission: RemotePermission, unattended: bool) {
        match self {
            Self::Unavailable => {}
            #[cfg(feature = "fake-agent")]
            Self::Fake(fake) => {
                fake.lock_requested = false;
                fake.append_line(serde_json::json!({ "marker": "sessionStart", "label": label, "permission": permission, "unattended": unattended }).to_string());
            }
        }
    }

    pub(crate) fn inject(&mut self, events: &[RemoteInputEvent]) {
        match self {
            Self::Unavailable => {}
            #[cfg(feature = "fake-agent")]
            Self::Fake(fake) => {
                for event in events {
                    match serde_json::to_string(event) {
                        Ok(line) => fake.append_line(line),
                        Err(error) => agent_log!("an input event was not recorded in the fake input log: {error}"),
                    }
                }
            }
        }
    }

    /// 눌린 키 장부가 낸 up 이벤트를 주입한다(`ReleaseAll` · 세션 종료 정리의 첫 단계).
    pub(crate) fn release_inputs(&mut self, up_events: &[RemoteInputEvent]) {
        match self {
            Self::Unavailable => {}
            #[cfg(feature = "fake-agent")]
            Self::Fake(fake) => fake.append_line(serde_json::json!({ "marker": "releaseAll", "released": up_events }).to_string()),
        }
    }

    pub(crate) fn lower_session_banner(&mut self, reason: RemoteSessionEndReason) {
        match self {
            Self::Unavailable => {}
            #[cfg(feature = "fake-agent")]
            Self::Fake(fake) => fake.append_line(serde_json::json!({ "marker": "sessionEnd", "reason": reason }).to_string()),
        }
    }

    pub(crate) fn lock_desktop(&mut self) {
        match self {
            Self::Unavailable => agent_log!("the desktop was not locked: this build has no way to lock it"),
            #[cfg(feature = "fake-agent")]
            Self::Fake(fake) => {
                fake.lock_requested = true;
                fake.append_line(serde_json::json!({ "marker": "lockRequested" }).to_string());
            }
        }
    }

    /// 잠근 뒤 실제로 잠겼는지(§5.5) — `SessionEnded { locked }` 에 실린다.
    pub(crate) fn desktop_is_locked(&mut self) -> bool {
        match self {
            Self::Unavailable => false,
            #[cfg(feature = "fake-agent")]
            Self::Fake(fake) => fake.lock_requested,
        }
    }
}

/// 가짜 모드(e2e 용): 입력을 주입하지 않고 파일에 JSON Lines 로 적는다. 받은 입력 이벤트는 와이어 모양 그대로 한 줄씩,
/// 도우미가 한 일은 `{"marker": …}` 줄로 남는다.
#[cfg(feature = "fake-agent")]
pub(crate) struct FakeDesktop {
    input_log_path: std::path::PathBuf,
    input_log: std::fs::File,
    lock_requested: bool,
}

#[cfg(feature = "fake-agent")]
impl FakeDesktop {
    pub(crate) fn open(input_log_path: &std::path::Path) -> std::io::Result<Self> {
        // 이어 쓴다 — 도우미는 세션마다 새로 뜨고 e2e 는 한 파일에서 여러 세션을 읽는다.
        let input_log = std::fs::OpenOptions::new().create(true).append(true).open(input_log_path)?;
        Ok(Self { input_log_path: input_log_path.to_path_buf(), input_log, lock_requested: false })
    }

    /// 한 줄 = write 한 번. `File` 에는 사용자 공간 버퍼가 없어 이것이 곧 flush 다 — e2e 가 줄이 적히는 즉시 읽는다.
    fn append_line(&mut self, mut line: String) {
        use std::io::Write;
        line.push('\n');
        if let Err(error) = self.input_log.write_all(line.as_bytes()) {
            agent_log!("fake input log {} was not written: {error}", self.input_log_path.display());
        }
    }
}
