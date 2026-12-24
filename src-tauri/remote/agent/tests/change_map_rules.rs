// GPU 변화 지도(Windows)의 규칙을 소스에서 지킨다 — 규칙 검토(rules)가 남긴 시험.
// 소스를 읽기만 하므로 어느 OS 에서나 돈다(장치 · 창 · 화면 복제 없음).

use std::path::{Path, PathBuf};

fn agent_source(name: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("src").join(name);
    std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

/// 시험 모듈 앞까지(출하 코드).
fn shipped_part(source: &str) -> &str {
    let at = source.find("\nmod tests {").or_else(|| source.find("\npub(crate) mod tests {")).expect("the file has a tests module");
    &source[..at]
}

/// 길을 고르는 조건은 어댑터 정보와 바뀐 넓이뿐이다 — 잰 시간으로 켜고 끄거나 셰이더를 쉬지 않는다. 출하 코드에 시계가 나타나면
/// 누군가 시간으로 고르기 시작한 것이다(시간 탐침은 시험 모듈 안에 있다).
#[test]
fn the_change_map_path_never_looks_at_a_clock() {
    let source = agent_source("capture_dxgi_change_map.rs");
    let shipped = shipped_part(&source);
    for clock in ["Instant", "elapsed", "Duration", "SystemTime", "QueryPerformance", "GetTickCount"] {
        assert!(!shipped.contains(clock), "capture_dxgi_change_map.rs (shipped part) uses {clock}");
    }
}

/// 알파까지 받는 손님(mf-sw · 축소 화면)은 GPU 길을 열지 않는다 — 거울의 알파는 띠 밖에서 묵은 값이다. DxgiBgraSource 를 여는 곳은
/// 화면 코덱 실행일 때만 true 를 넘긴다.
#[test]
fn only_the_screen_codec_run_opens_the_dxgi_source_with_the_change_map() {
    let mut opens = 0;
    for entry in std::fs::read_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("src")).expect("src") {
        let path: PathBuf = entry.expect("src entry").path();
        if path.extension().is_none_or(|extension| extension != "rs") {
            continue;
        }
        let text = std::fs::read_to_string(&path).expect("source");
        for line in text.lines().filter(|line| line.contains("DxgiBgraSource::open(")) {
            opens += 1;
            let ok = line.contains("&request, false)") || line.contains("&request, request.encoder == NativeCaptureEncoder::ScreenCodec)");
            assert!(ok, "{}: {}", path.display(), line.trim());
        }
    }
    assert_eq!(opens, 2, "the DXGI source is opened in a new place - decide its change map flag and update this test");
}

/// 실린 바이트코드가 원본에서 나온 것인가 — Windows SDK 의 fxc 로 다시 만들어 바이트를 견준다. fxc 판마다 바이트가 다를 수 있어
/// 손으로 돌린다(.hlsl 머리의 명령과 같은 인자).
///   cargo test -p gpv-remote-agent --test change_map_rules --offline -- --ignored
#[test]
#[ignore = "needs the Windows SDK fxc; run by hand"]
fn the_shipped_bytecode_is_what_fxc_makes_of_the_source() {
    let kits = Path::new(r"C:\Program Files (x86)\Windows Kits\10\bin");
    let mut versions: Vec<PathBuf> = std::fs::read_dir(kits).expect("Windows Kits bin").map(|entry| entry.expect("kit").path()).filter(|path| path.join(r"x64\fxc.exe").is_file()).collect();
    versions.sort();
    let fxc = versions.last().expect("an SDK with fxc").join(r"x64\fxc.exe");
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let out = std::env::temp_dir().join(format!("gpv-change-map-rules-{}.dxbc", std::process::id()));
    let status = std::process::Command::new(&fxc)
        .args(["/nologo", "/T", "cs_5_0", "/E", "main", "/O3", "/Qstrip_debug", "/Qstrip_reflect", "/Fo"])
        .arg(&out)
        .arg(src.join("capture_dxgi_change_map.hlsl"))
        .status()
        .unwrap_or_else(|error| panic!("{}: {error}", fxc.display()));
    assert!(status.success(), "{} failed: {status}", fxc.display());
    let rebuilt = std::fs::read(&out).expect("fxc output");
    std::fs::remove_file(&out).unwrap_or_else(|error| panic!("{}: {error}", out.display()));
    let shipped = std::fs::read(src.join("capture_dxgi_change_map.dxbc")).expect("shipped bytecode");
    assert!(rebuilt == shipped, "capture_dxgi_change_map.dxbc is not what {} makes of the .hlsl ({} vs {} bytes)", fxc.display(), rebuilt.len(), shipped.len());
}
