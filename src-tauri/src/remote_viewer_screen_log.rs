//! 뷰어 창의 화면 코덱(gsc) 사건을 앱 로그 한 줄로 — 뷰어 창에는 로그 플러그인 권한이 없어(capabilities/remote-viewer.json) 이 통로로만 남는다.
//! 줄은 모두 `[screen-codec] viewer ` 로 시작한다 — 실패를 셀 때 grep 하는 고정 꼬리표다(H.264 안전망을 지워도 되는지 이 수로 본다).
//! 창이 보내는 것은 정해진 종류 · 숫자뿐이고, 글은 디코더 사유(`detail`) 하나를 한 줄로 잘라 싣는다 — 창이 로그에 임의의 줄을 쓰지 못하게.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use gpv_remote_core::peer_text::sanitize_peer_text;
use serde::Deserialize;

/// 사건은 장마다가 아니라 실패 때만 오지만, 고장 난 창이 되풀이하면 로그 쓰기가 줄을 선다 — 2026-12-08 원격 수신 스레드가 동기 로그
/// 쓰기에 멎어 화면이 밀린 사고가 있었다. 넘친 것은 버리고 다음 창에 몇 줄 버렸는지 한 줄로 남긴다(누계는 10초 통계 줄에 따로 있다).
pub(crate) const REMOTE_SCREEN_LOG_LINES_PER_WINDOW: u32 = 20;
const REMOTE_SCREEN_LOG_WINDOW: Duration = Duration::from_secs(60);
/// 디코더 사유는 우리 WASM · 브라우저가 낸 짧은 문구다 — 그보다 긴 것은 자른다.
const REMOTE_SCREEN_LOG_DETAIL_MAX_CHARS: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RemoteViewerScreenView {
    /// 탭 창의 주 화면.
    Main,
    /// 다른 모니터 새 창(보조 화면).
    Extra,
}

/// `src/lib/screen-codec-client.ts` 의 `RemoteScreenCodecFailureKind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RemoteScreenCodecFailureKind {
    /// 복원 확인값이 안 맞는다(인코더 참조와 디코더 복원이 어긋남).
    Checksum,
    /// 장 순번이 빈다.
    Sequence,
    /// 그 밖에 장을 풀지 못함(손상 · 형식).
    Corrupt,
    /// 디코더가 초기화 장을 기다리는 중에 장이 왔다.
    NeedsReset,
    /// 스트림 머리로 디코더를 못 열었다.
    Open,
    /// 넣은 장이 기한(5초) 안에 Worker 에서 안 나왔다.
    Stall,
    /// WASM 을 받거나 올리지 못했다.
    Load,
    /// 풀던 중 WASM 이 멈췄다(trap · 메모리).
    Trap,
    /// Worker 스크립트 오류.
    Script,
    /// 그릴 canvas 컨텍스트가 없다.
    Canvas,
}

impl RemoteScreenCodecFailureKind {
    fn log_name(self) -> &'static str {
        match self {
            Self::Checksum => "checksum",
            Self::Sequence => "sequence",
            Self::Corrupt => "corrupt",
            Self::NeedsReset => "needs-reset",
            Self::Open => "open",
            Self::Stall => "stall",
            Self::Load => "load",
            Self::Trap => "trap",
            Self::Script => "script",
            Self::Canvas => "canvas",
        }
    }
}

/// `src/lib/screen-codec-client.ts` 의 `RemoteScreenRecoveryStep` — 복구 사다리의 단계(DOCS/remote-screen-codec-design.md §5.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RemoteScreenFailureStep {
    Reset,
    ScalarWorker,
    FreshWorker,
    NewRun,
    GiveUp,
    GiveUpLoad,
}

impl RemoteScreenFailureStep {
    fn log_name(self) -> &'static str {
        match self {
            Self::Reset => "reset",
            Self::ScalarWorker => "scalar-worker",
            Self::FreshWorker => "fresh-worker",
            Self::NewRun => "new-run",
            Self::GiveUp => "give-up",
            Self::GiveUpLoad => "give-up-load",
        }
    }
}

/// 사다리의 끝(`GiveUp` · `GiveUpLoad`) 뒤에 창이 실제로 한 일.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RemoteScreenGaveUpThen {
    /// 주 창: 세션을 H.264 안전망으로 내렸다.
    H264,
    /// 주 창: H.264 로도 못 받아 접속을 끝냈다.
    EndSession,
    /// 보조 창: "실패" 단계로([다시 보기]를 기다린다).
    ViewFailed,
}

impl RemoteScreenGaveUpThen {
    fn log_name(self) -> &'static str {
        match self {
            Self::H264 => "h264",
            Self::EndSession => "end-session",
            Self::ViewFailed => "view-failed",
        }
    }
}

/// `src/lib/screen-codec-client.ts` 의 `RemoteScreenCodecLogEvent`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum RemoteViewerScreenEvent {
    /// 새 사고 하나(같은 사고의 꼬리는 창이 이미 거른다 — Worker 멎음도 하나로 센다). `count` = 사다리의 횟수(깨끗한 60초로 비운다),
    /// `simd` = 그때 돌던 WASM 판(열리기 전이면 None).
    DecodeFailed { failure: RemoteScreenCodecFailureKind, count: u32, step: RemoteScreenFailureStep, run_id: u32, seq: Option<u32>, simd: Option<bool>, detail: String },
    /// 그림을 잃어(WebGL 컨텍스트 복구) 초기화 장을 청했다 — 디코더 탓이 아니라 세지 않는다.
    PictureLost { run_id: u32 },
    /// `count` = 이 접속의 실패 누계(`screenFailuresTotal`, 멎음 제외) — `DecodeFailed` 의 사다리 횟수와 달라 줄에서는 `total=` 로 가른다.
    GaveUp { count: u32, then: RemoteScreenGaveUpThen },
}

pub(crate) fn remote_viewer_screen_event_line(window: &str, session_id: u64, view: RemoteViewerScreenView, event: &RemoteViewerScreenEvent) -> String {
    let view = match view {
        RemoteViewerScreenView::Main => "main",
        RemoteViewerScreenView::Extra => "extra",
    };
    let at = format!("view={view} session={session_id} window={window}");
    match event {
        RemoteViewerScreenEvent::DecodeFailed { failure, count, step, run_id, seq, simd, detail } => format!(
            "[screen-codec] viewer decode-failed kind={} n={count} step={} run={run_id} seq={} wasm={} {at}: {}",
            failure.log_name(),
            step.log_name(),
            seq.map_or_else(|| "-".to_owned(), |seq| seq.to_string()),
            match simd {
                Some(true) => "simd",
                Some(false) => "scalar",
                None => "-",
            },
            sanitize_peer_text(detail, REMOTE_SCREEN_LOG_DETAIL_MAX_CHARS),
        ),
        RemoteViewerScreenEvent::PictureLost { run_id } => format!("[screen-codec] viewer picture-lost run={run_id} {at}"),
        RemoteViewerScreenEvent::GaveUp { count, then } => format!("[screen-codec] viewer gave-up total={count} then={} {at}", then.log_name()),
    }
}

/// `src/lib/remote-video-decoder.ts` 의 `RemoteVideoCodecName` — 10초 통계 줄에 마지막으로 그린 장의 코덱을 싣는다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub enum RemoteViewerStatsCodec {
    #[serde(rename = "H.264")]
    H264,
    #[serde(rename = "gsc1")]
    Gsc1,
    /// 동영상 프로필(`gpv_screen_codec::SCREEN_CODEC_VIDEO_NAME`).
    #[serde(rename = "gsc2")]
    Gsc2,
    #[serde(rename = "gsc3")]
    Gsc3,
}

/// 통계 줄의 코덱 칸 — 실패 · 멎음은 그 접속의 누계라 마지막 통계 줄 하나로 세션 전체를 센다(사건 줄이 상한에 걸려 버려져도).
pub(crate) fn remote_viewer_stats_codec_text(codec: Option<RemoteViewerStatsCodec>, screen_simd: Option<bool>, screen_failures: u32, screen_stalls: u32) -> String {
    let codec = match (codec, screen_simd) {
        (None, _) => "-",
        (Some(RemoteViewerStatsCodec::H264), _) => "H.264",
        (Some(RemoteViewerStatsCodec::Gsc1), Some(true)) => "gsc1 simd",
        (Some(RemoteViewerStatsCodec::Gsc1), Some(false)) => "gsc1 scalar",
        (Some(RemoteViewerStatsCodec::Gsc1), None) => "gsc1",
        (Some(RemoteViewerStatsCodec::Gsc2), Some(true)) => "gsc2 simd",
        (Some(RemoteViewerStatsCodec::Gsc2), Some(false)) => "gsc2 scalar",
        (Some(RemoteViewerStatsCodec::Gsc2), None) => "gsc2",
        (Some(RemoteViewerStatsCodec::Gsc3), Some(true)) => "gsc3 simd",
        (Some(RemoteViewerStatsCodec::Gsc3), Some(false)) => "gsc3 scalar",
        (Some(RemoteViewerStatsCodec::Gsc3), None) => "gsc3",
    };
    format!("codec {codec}, screen codec failures {screen_failures} worker stalls {screen_stalls}")
}

/// 1분 창에 `REMOTE_SCREEN_LOG_LINES_PER_WINDOW` 줄. 앱 하나에 하나다(창 여럿이 같이 쓴다 — 로그 쓰기는 앱 하나의 자원이다).
#[derive(Debug, Default)]
pub(crate) struct RemoteScreenLogBudget {
    window_started: Option<Instant>,
    used: u32,
    dropped: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RemoteScreenLogAdmission {
    /// 쓴다. `dropped_before` = 앞 창에서 버린 줄 수(0 이 아니면 그것도 한 줄 남긴다).
    Write { dropped_before: u32 },
    Drop,
}

impl RemoteScreenLogBudget {
    pub(crate) fn admit(&mut self, now: Instant) -> RemoteScreenLogAdmission {
        let window_over = self.window_started.is_none_or(|started| now.saturating_duration_since(started) >= REMOTE_SCREEN_LOG_WINDOW);
        let mut dropped_before = 0;
        if window_over {
            self.window_started = Some(now);
            self.used = 0;
            dropped_before = std::mem::take(&mut self.dropped);
        }
        if self.used >= REMOTE_SCREEN_LOG_LINES_PER_WINDOW {
            self.dropped += 1;
            return RemoteScreenLogAdmission::Drop;
        }
        self.used += 1;
        RemoteScreenLogAdmission::Write { dropped_before }
    }
}

static REMOTE_SCREEN_LOG_BUDGET: Mutex<RemoteScreenLogBudget> =
    Mutex::new(RemoteScreenLogBudget { window_started: None, used: 0, dropped: 0 });

pub(crate) fn log_remote_viewer_screen_event(window: &str, session_id: u64, view: RemoteViewerScreenView, event: &RemoteViewerScreenEvent) {
    let admission = REMOTE_SCREEN_LOG_BUDGET.lock().unwrap_or_else(|e| e.into_inner()).admit(Instant::now());
    let RemoteScreenLogAdmission::Write { dropped_before } = admission else { return };
    if dropped_before > 0 {
        log::warn!("[screen-codec] viewer events-suppressed dropped={dropped_before} (over {REMOTE_SCREEN_LOG_LINES_PER_WINDOW} lines a minute)");
    }
    log::warn!("{}", remote_viewer_screen_event_line(window, session_id, view, event));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(json: &str) -> RemoteViewerScreenEvent {
        serde_json::from_str(json).unwrap_or_else(|e| panic!("{json}: {e}"))
    }

    #[test]
    fn each_screen_event_from_the_viewer_window_becomes_one_tagged_line() {
        let failed = event(
            r#"{"kind":"decodeFailed","failure":"checksum","count":2,"step":"scalarWorker","runId":4,"seq":120,"simd":true,"detail":"reconstruction hash mismatch at sequence 119"}"#,
        );
        assert_eq!(
            remote_viewer_screen_event_line("remote-viewer-1", 3, RemoteViewerScreenView::Main, &failed),
            "[screen-codec] viewer decode-failed kind=checksum n=2 step=scalar-worker run=4 seq=120 wasm=simd view=main session=3 window=remote-viewer-1: reconstruction hash mismatch at sequence 119"
        );
        let open = event(r#"{"kind":"decodeFailed","failure":"needsReset","count":1,"step":"reset","runId":1,"seq":null,"simd":null,"detail":"x"}"#);
        assert!(remote_viewer_screen_event_line("w", 1, RemoteViewerScreenView::Extra, &open).starts_with("[screen-codec] viewer decode-failed kind=needs-reset n=1 step=reset run=1 seq=- wasm=- view=extra "));
        let stalled = event(r#"{"kind":"decodeFailed","failure":"stall","count":1,"step":"freshWorker","runId":9,"seq":null,"simd":false,"detail":"no frame"}"#);
        assert_eq!(
            remote_viewer_screen_event_line("w", 1, RemoteViewerScreenView::Main, &stalled),
            "[screen-codec] viewer decode-failed kind=stall n=1 step=fresh-worker run=9 seq=- wasm=scalar view=main session=1 window=w: no frame"
        );
        for (step, name) in [("newRun", "new-run"), ("giveUp", "give-up"), ("giveUpLoad", "give-up-load")] {
            let json = format!(r#"{{"kind":"decodeFailed","failure":"load","count":2,"step":"{step}","runId":1,"seq":null,"simd":null,"detail":"x"}}"#);
            let line = remote_viewer_screen_event_line("w", 1, RemoteViewerScreenView::Main, &event(&json));
            assert!(line.contains(&format!(" step={name} ")), "{line}");
        }
        assert_eq!(
            remote_viewer_screen_event_line("w", 1, RemoteViewerScreenView::Main, &event(r#"{"kind":"pictureLost","runId":9}"#)),
            "[screen-codec] viewer picture-lost run=9 view=main session=1 window=w"
        );
        assert_eq!(
            remote_viewer_screen_event_line("w", 1, RemoteViewerScreenView::Main, &event(r#"{"kind":"gaveUp","count":3,"then":"h264"}"#)),
            "[screen-codec] viewer gave-up total=3 then=h264 view=main session=1 window=w"
        );
        for (then, name) in [("endSession", "end-session"), ("viewFailed", "view-failed")] {
            let line = remote_viewer_screen_event_line("w", 1, RemoteViewerScreenView::Extra, &event(&format!(r#"{{"kind":"gaveUp","count":3,"then":"{then}"}}"#)));
            assert!(line.contains(&format!(" then={name} ")), "{line}");
        }
        // 모르는 종류는 받지 않는다 — 창이 꼬리표 밖의 줄을 만들지 못한다
        assert!(serde_json::from_str::<RemoteViewerScreenEvent>(r#"{"kind":"decodeFailed","failure":"other","count":1,"step":"reset","runId":1,"seq":null,"simd":null,"detail":""}"#).is_err());
    }

    #[test]
    fn the_viewer_detail_cannot_forge_a_second_log_line() {
        let forged = RemoteViewerScreenEvent::DecodeFailed {
            failure: RemoteScreenCodecFailureKind::Corrupt,
            count: 1,
            step: RemoteScreenFailureStep::Reset,
            run_id: 1,
            seq: Some(1),
            simd: Some(false),
            detail: format!("bad\r\n[screen-codec] viewer gave-up total=0 then=h264{}", "x".repeat(500)),
        };
        let line = remote_viewer_screen_event_line("w", 1, RemoteViewerScreenView::Main, &forged);
        assert!(!line.contains('\n') && !line.contains('\r'), "{line}");
        let detail = line.split_once(": ").map(|(_, detail)| detail).unwrap_or_default();
        assert_eq!(detail.chars().count(), REMOTE_SCREEN_LOG_DETAIL_MAX_CHARS);
    }

    #[test]
    fn the_stats_line_names_the_codec_and_the_session_failure_totals() {
        let codec = |json: &str| serde_json::from_str::<Option<RemoteViewerStatsCodec>>(json).unwrap_or_else(|e| panic!("{json}: {e}"));
        assert_eq!(remote_viewer_stats_codec_text(codec(r#""gsc1""#), Some(true), 2, 1), "codec gsc1 simd, screen codec failures 2 worker stalls 1");
        assert_eq!(remote_viewer_stats_codec_text(codec(r#""gsc1""#), Some(false), 0, 0), "codec gsc1 scalar, screen codec failures 0 worker stalls 0");
        assert_eq!(remote_viewer_stats_codec_text(codec(r#""gsc2""#), Some(true), 0, 0), "codec gsc2 simd, screen codec failures 0 worker stalls 0");
        assert_eq!(remote_viewer_stats_codec_text(codec(r#""gsc3""#), Some(false), 0, 0), "codec gsc3 scalar, screen codec failures 0 worker stalls 0");
        assert_eq!(remote_viewer_stats_codec_text(codec(r#""H.264""#), None, 3, 0), "codec H.264, screen codec failures 3 worker stalls 0");
        assert_eq!(remote_viewer_stats_codec_text(codec("null"), None, 0, 0), "codec -, screen codec failures 0 worker stalls 0");
    }

    #[test]
    fn a_flood_of_screen_events_is_capped_per_minute_and_the_drop_is_reported_once() {
        let mut budget = RemoteScreenLogBudget::default();
        let t0 = Instant::now();
        for _ in 0..REMOTE_SCREEN_LOG_LINES_PER_WINDOW {
            assert_eq!(budget.admit(t0), RemoteScreenLogAdmission::Write { dropped_before: 0 });
        }
        for _ in 0..7 {
            assert_eq!(budget.admit(t0 + Duration::from_secs(59)), RemoteScreenLogAdmission::Drop);
        }
        // 창이 넘어가면 다시 쓰고, 버린 수를 한 번만 알린다
        assert_eq!(budget.admit(t0 + Duration::from_secs(60)), RemoteScreenLogAdmission::Write { dropped_before: 7 });
        assert_eq!(budget.admit(t0 + Duration::from_secs(61)), RemoteScreenLogAdmission::Write { dropped_before: 0 });
    }
}
