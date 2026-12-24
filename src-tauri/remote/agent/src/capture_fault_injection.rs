//! 화면 코덱(gsc) 캡쳐 자식의 결함 주입 — 개발 빌드 전용(피처 `remote-fault-injection`, 메인 크레이트의
//! `remote_fault_injection_never_reaches_a_release_build` 가 릴리스 빌드 설정에 이 피처가 없음을 지킨다).
//!
//! 진짜 실패는 드물어 복구 사다리(감독의 다시 띄우기 · 다음 후보, 뷰어의 초기화 장 · 스칼라 Worker)를 실기에서 잴 수 없었다. 환경 변수
//! 하나로 캡쳐 자식이 정해진 장에서 실패하게 한다 — 자식은 도우미의 환경을 물려받으므로 앱(또는 net · 도우미)을 띄울 때 주면 된다.
//!
//! | 값 | 하는 일 |
//! |---|---|
//! | `gsc-corrupt@N` · `gsc-corrupt@every:K` | N번째(또는 K번째마다) 장의 본문 바이트 하나를 뒤집어 낸다 — 뷰어의 진짜 WASM 디코더까지 간다 |
//! | `gsc-exit@N:code` | N번째 장을 낸 뒤 그 코드로 끝난다 |
//! | `gsc-open-fail` | 인코더를 열지 못한 것처럼 첫 장 전에 끝난다 |
//! | `gsc-spawn-fail` | 감독이 gsc 자식을 없는 경로로 띄운다(띄우기 실패) |
//! | `gsc-hang@N` | N번째 장을 낸 뒤 잠든다(교착 — 지금 감독은 첫 장 뒤의 멎음을 못 잡는다) |
//!
//! 값을 `file:<경로>` 로 주면 자식이 뜰 때마다 그 파일의 내용을 위 값으로 읽는다(없거나 비었으면 주입 없음) — e2e 74 가 앱을 다시 띄우지
//! 않고 캡쳐 실행마다 주입을 걸고 푼다. 환경은 앱을 띄울 때 정해져 세션 중에 못 바꾼다.
//!
//! 인코더 참조를 어긋나게 하는 주입(올바른 비트열인데 복원이 어긋남)은 코덱 크레이트 안을 고쳐야 해서 아직 없다.
//!
//! 같은 까닭(출하 판에 없어야 하는 실기용 스위치)으로 Windows GPU 변화 지도의 개발 스위치 둘도 여기 둔다 — 아래 `CHANGE_MAP_*_ENV`.

use std::path::{Path, PathBuf};

/// 이 이름이 이 파일 밖에 나오면 메인 크레이트의 구조 시험이 빨개진다 — 피처 없는 빌드에 스위치가 새지 않게.
pub(crate) const CAPTURE_FAULT_ENV: &str = "GPV_REMOTE_FAULT";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CaptureFault {
    /// `every` 가 있으면 `at` 은 무시하고 그 배수 번째 장마다.
    Corrupt { at: u64, every: Option<u64> },
    Exit { after: u64, code: i32 },
    OpenFail,
    SpawnFail,
    Hang { after: u64 },
}

pub(crate) fn parse_capture_fault(text: &str) -> Result<CaptureFault, String> {
    let positive = |number: &str| number.parse::<u64>().ok().filter(|&n| n > 0).ok_or_else(|| format!("{text:?}: {number:?} is not a frame number (1, 2, ...)"));
    match text.trim().split_once('@') {
        None if text.trim() == "gsc-open-fail" => Ok(CaptureFault::OpenFail),
        None if text.trim() == "gsc-spawn-fail" => Ok(CaptureFault::SpawnFail),
        Some(("gsc-corrupt", rest)) => match rest.strip_prefix("every:") {
            Some(every) => Ok(CaptureFault::Corrupt { at: 0, every: Some(positive(every)?) }),
            None => Ok(CaptureFault::Corrupt { at: positive(rest)?, every: None }),
        },
        Some(("gsc-exit", rest)) => {
            let (after, code) = rest.split_once(':').ok_or_else(|| format!("{text:?}: gsc-exit needs @<frame>:<exit code>"))?;
            Ok(CaptureFault::Exit { after: positive(after)?, code: code.parse().map_err(|_| format!("{text:?}: {code:?} is not an exit code"))? })
        }
        Some(("gsc-hang", rest)) => Ok(CaptureFault::Hang { after: positive(rest)? }),
        _ => Err(format!("{text:?} is not a capture fault (gsc-corrupt@N · gsc-corrupt@every:K · gsc-exit@N:code · gsc-open-fail · gsc-spawn-fail · gsc-hang@N)")),
    }
}

/// 환경 변수가 없으면 None. 잘못 쓴 값은 한 줄 남기고 무시한다 — 주입이 걸렸다고 믿고 잰 숫자가 헛것이 되지 않게 걸린 값도 한 줄 남긴다.
pub(crate) fn capture_fault_from_env() -> Option<CaptureFault> {
    let value = std::env::var(CAPTURE_FAULT_ENV).ok()?;
    let text = match capture_fault_text(&value) {
        Ok(text) => text?,
        Err(problem) => {
            agent_log!("capture: {CAPTURE_FAULT_ENV} ignored: {problem}");
            return None;
        }
    };
    match parse_capture_fault(&text) {
        Ok(fault) => {
            agent_log!("capture: fault injection armed: {fault:?}");
            Some(fault)
        }
        Err(problem) => {
            agent_log!("capture: {CAPTURE_FAULT_ENV} ignored: {problem}");
            None
        }
    }
}

/// 환경 변수 값 → 주입 값. `file:<경로>` 는 그 파일을 읽는다 — 파일이 없거나 비었으면 None(시험이 주입을 푼 상태)이다.
fn capture_fault_text(value: &str) -> Result<Option<String>, String> {
    let Some(path) = value.strip_prefix("file:") else {
        return Ok(Some(value.to_string()));
    };
    match std::fs::read_to_string(path) {
        Ok(text) if text.trim().is_empty() => Ok(None),
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("{path}: {error}")),
    }
}

/// 장을 낸 뒤 할 일.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AfterScreenFrame {
    Exit(i32),
    Hang,
}

/// 캡쳐 자식 하나의 주입 상태 — 장 번호는 이 자식이 낸 gsc 장(1부터)이다. 감독이 다시 띄운 자식은 다시 1부터 센다.
pub(crate) struct ScreenCaptureFaults {
    fault: Option<CaptureFault>,
    frames: u64,
}

impl ScreenCaptureFaults {
    pub(crate) fn new(fault: Option<CaptureFault>) -> Self {
        Self { fault, frames: 0 }
    }

    pub(crate) fn open_fails(&self) -> bool {
        self.fault == Some(CaptureFault::OpenFail)
    }

    /// 내기 직전의 장 하나 — 뒤집을 차례면 `frame` 을 고치고, 낸 뒤 할 일을 돌려준다.
    pub(crate) fn on_frame(&mut self, frame: &mut [u8]) -> Option<AfterScreenFrame> {
        self.frames += 1;
        let n = self.frames;
        match self.fault? {
            CaptureFault::Corrupt { at, every } => {
                if every.map_or(n == at, |every| n % every == 0) {
                    corrupt_screen_frame(frame);
                    agent_log!("capture: fault injection corrupted gsc frame {n}");
                }
                None
            }
            CaptureFault::Exit { after, code } if n == after => Some(AfterScreenFrame::Exit(code)),
            CaptureFault::Hang { after } if n == after => Some(AfterScreenFrame::Hang),
            _ => None,
        }
    }
}

/// 본문 가운데 바이트 하나를 뒤집는다 — 머리(장 종류 · 기둥 구간)가 아니라 부호화된 내용을 건드려야 확인값 · 문법 검사를 탄다.
pub(crate) fn corrupt_screen_frame(frame: &mut [u8]) {
    if let Some(byte) = frame.get_mut(frame.len() / 2) {
        *byte ^= 0x5a;
    }
}

/// 낸 뒤 할 일을 한다 — `Exit` 은 그 코드를 돌려주고(부른 쪽이 끝낸다), `Hang` 은 돌아오지 않는다.
pub(crate) fn finish_after_screen_frame(after: AfterScreenFrame) -> i32 {
    match after {
        AfterScreenFrame::Exit(code) => {
            agent_log!("capture: fault injection ends the capture with exit code {code}");
            code
        }
        AfterScreenFrame::Hang => {
            agent_log!("capture: fault injection hangs the capture");
            loop {
                std::thread::park();
            }
        }
    }
}

/// `gsc-spawn-fail` 이면 gsc 자식만 없는 경로로 띄운다 — 띄우기 실패 갈래가 진짜 `spawn` 오류로 돈다.
pub(crate) fn capture_program_for_fault(program: &Path, encoder_name: &str, fault: Option<CaptureFault>) -> PathBuf {
    if fault == Some(CaptureFault::SpawnFail) && encoder_name == "gsc" {
        agent_log!("capture: fault injection starts the gsc capture child from a path that does not exist");
        return program.with_file_name("gpv-fault-injection-no-such-capture-child");
    }
    program.to_path_buf()
}

/// DXGI 캡쳐의 GPU 변화 지도를 소프트웨어 어댑터(WARP — GPU 없는 VM)에서도 켠다(값 1). VM 실기에서 실제 화면 복제 · 커서 · 크기 조정 길을
/// 지나는 지도를 보려는 것이다 — 출하 판은 소프트웨어 어댑터에서 늘 끈다(capture_dxgi_change_map.rs).
#[cfg(windows)]
pub(crate) const CHANGE_MAP_FORCE_ENV: &str = "GPV_REMOTE_CHANGE_MAP_FORCE";
/// GPU 변화 지도로 읽은 장을 장마다 감사한다(값 1) — 통째 되읽기와 거울이 어긋나면 로그 한 줄이 남고 그 프로세스의 GPU 길이 꺼진다.
/// 실기에서 실제 화면 복제 길의 어긋남을 센다.
#[cfg(windows)]
pub(crate) const CHANGE_MAP_AUDIT_EVERY_FRAME_ENV: &str = "GPV_REMOTE_CHANGE_MAP_AUDIT_EVERY_FRAME";

/// 위 두 스위치 하나가 켜졌는지(값이 정확히 1). 켜졌으면 한 줄 남긴다 — 걸린 줄 모르고 잰 숫자가 헛것이 되지 않게.
#[cfg(windows)]
pub(crate) fn change_map_switch_is_on(name: &str) -> bool {
    let on = std::env::var(name).is_ok_and(|value| value == "1");
    if on {
        agent_log!("capture: {name}=1 (development switch)");
    }
    on
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpv_screen_codec::{ScreenDecoder, ScreenEncoder};

    #[test]
    fn capture_faults_parse_and_bad_values_are_refused() {
        assert_eq!(parse_capture_fault("gsc-corrupt@3"), Ok(CaptureFault::Corrupt { at: 3, every: None }));
        assert_eq!(parse_capture_fault("gsc-corrupt@every:4"), Ok(CaptureFault::Corrupt { at: 0, every: Some(4) }));
        assert_eq!(parse_capture_fault("gsc-exit@2:101"), Ok(CaptureFault::Exit { after: 2, code: 101 }));
        assert_eq!(parse_capture_fault(" gsc-open-fail "), Ok(CaptureFault::OpenFail));
        assert_eq!(parse_capture_fault("gsc-spawn-fail"), Ok(CaptureFault::SpawnFail));
        assert_eq!(parse_capture_fault("gsc-hang@5"), Ok(CaptureFault::Hang { after: 5 }));
        for bad in ["", "gsc-corrupt@0", "gsc-corrupt@every:0", "gsc-exit@2", "gsc-exit@2:x", "gsc-hang", "corrupt@1", "gsc-open-fail@1"] {
            assert!(parse_capture_fault(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_file_value_is_read_each_time_and_an_empty_or_missing_file_means_no_fault() {
        let path = std::env::temp_dir().join(format!("gpv-remote-fault-test-{}.txt", std::process::id()));
        let value = format!("file:{}", path.display());
        let _ = std::fs::remove_file(&path);
        assert_eq!(capture_fault_text(&value), Ok(None), "missing file");
        std::fs::write(&path, "gsc-corrupt@30\n").unwrap();
        assert_eq!(capture_fault_text(&value).unwrap().as_deref().map(parse_capture_fault), Some(Ok(CaptureFault::Corrupt { at: 30, every: None })));
        std::fs::write(&path, " \n").unwrap();
        assert_eq!(capture_fault_text(&value), Ok(None), "emptied file");
        std::fs::remove_file(&path).unwrap();
        assert_eq!(capture_fault_text("gsc-open-fail"), Ok(Some("gsc-open-fail".to_string())));
    }

    #[test]
    fn frame_faults_fire_on_their_frame_only() {
        let mut frame = vec![0u8; 8];
        let mut every = ScreenCaptureFaults::new(Some(CaptureFault::Corrupt { at: 0, every: Some(2) }));
        let corrupted: Vec<bool> = (0..5)
            .map(|_| {
                frame.fill(0);
                every.on_frame(&mut frame);
                frame.iter().any(|&b| b != 0)
            })
            .collect();
        assert_eq!(corrupted, [false, true, false, true, false]);

        let mut exit = ScreenCaptureFaults::new(Some(CaptureFault::Exit { after: 2, code: 101 }));
        assert_eq!((exit.on_frame(&mut frame), exit.on_frame(&mut frame), exit.on_frame(&mut frame)), (None, Some(AfterScreenFrame::Exit(101)), None));
        let mut hang = ScreenCaptureFaults::new(Some(CaptureFault::Hang { after: 1 }));
        assert_eq!(hang.on_frame(&mut frame), Some(AfterScreenFrame::Hang));
        assert!(ScreenCaptureFaults::new(Some(CaptureFault::OpenFail)).open_fails());
        assert!(!ScreenCaptureFaults::new(None).open_fails());

        let program = Path::new("bin").join("agent.exe");
        assert_ne!(capture_program_for_fault(&program, "gsc", Some(CaptureFault::SpawnFail)), program);
        assert_eq!(capture_program_for_fault(&program, "h264_mf_sw", Some(CaptureFault::SpawnFail)), program, "only the gsc child");
        assert_eq!(capture_program_for_fault(&program, "gsc", None), program);
    }

    /// 뒤집은 장은 진짜 디코더가 거절해야 주입이 뷰어의 실패 갈래(`decode-failed`)를 탄다 — 그 사유 문구가 뷰어의 실패 종류를 가른다.
    #[test]
    fn a_corrupted_gsc_frame_is_refused_by_the_real_decoder() {
        let (width, height) = (96u32, 64u32);
        let picture = |shift: u32| -> Vec<u8> { (0..width * height).flat_map(|i| [(i * 7 + shift) as u8, (i / 3) as u8, (i * 13 / 5 + shift) as u8, 0xff]).collect() };
        let mut encoder = ScreenEncoder::new(width, height, 1).unwrap();
        let mut decoder = ScreenDecoder::new(&encoder.stream_header()).unwrap();
        let mut frame = Vec::new();
        encoder.encode_bgra(&picture(0), &mut frame).unwrap();
        decoder.decode(&frame).unwrap();
        encoder.encode_bgra(&picture(40), &mut frame).unwrap();
        let mut faults = ScreenCaptureFaults::new(Some(CaptureFault::Corrupt { at: 2, every: None }));
        faults.on_frame(&mut vec![0u8; 4]);
        faults.on_frame(&mut frame);
        let refused = decoder.decode(&frame).expect_err("a corrupted frame must not decode");
        println!("decoder reason for a corrupted frame: {refused}");
    }
}
