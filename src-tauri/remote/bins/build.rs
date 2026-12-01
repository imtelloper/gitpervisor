// 두 원격 실행 파일은 로컬 링크의 첫 프레임(Version)으로 앱 버전을 GUI 와 맞춰 본다(DOCS/remote-desktop-design.md §8.5).
// 이 패키지의 CARGO_PKG_VERSION 은 0.0.0 이라 메인 패키지(src-tauri/Cargo.toml)의 버전 줄을 읽어 넘긴다 —
// 릴리스가 버전을 올리는 곳을 하나 더 만들지 않는다. 못 찾으면 빌드를 멈춘다: 기본값으로 넘어가면 GUI 가 두 exe 를
// "버전 불일치"로 거절하는 것을 실행해 봐야 안다.
const APP_MANIFEST: &str = "../../Cargo.toml";

fn main() {
    println!("cargo:rerun-if-changed={APP_MANIFEST}");
    let manifest = std::fs::read_to_string(APP_MANIFEST).unwrap_or_else(|e| panic!("{APP_MANIFEST}: {e}"));
    let app_version = manifest
        .lines()
        .map(str::trim)
        .skip_while(|line| *line != "[package]")
        .skip(1)
        .take_while(|line| !line.starts_with('['))
        .find_map(|line| line.strip_prefix("version")?.trim_start().strip_prefix('=')?.trim_start().strip_prefix('"')?.split('"').next())
        .filter(|version| !version.is_empty())
        .unwrap_or_else(|| panic!("{APP_MANIFEST}: its [package] section has no `version = \"…\"` line"));
    println!("cargo:rustc-env=GPV_APP_VERSION={app_version}");
    check_nasm_for_openh264();
}

/// 도우미의 OpenH264(`openh264-sys2` 의 build.rs)는 x86 · x86_64 에서 NASM 을 못 찾으면 경고 하나 없이 C 로만 빌드한다 — 1080p
/// 화면 스크롤이 초당 14장으로 떨어진 판이 그대로 나간다(DOCS/remote-native-capture-design.md §8: 어셈블리 판의 약 1/5). 그 빌드
/// 스크립트처럼 `NASM` 환경 변수, 없으면 PATH 의 `nasm` 을 찾는다. release 는 멈추고 debug 는 경고만 한다. ARM 은 NASM 을 쓰지 않는다.
/// 주의: 그 크레이트의 빌드 결과는 캐시된다 — NASM 없이 한 번 빌드된 target 폴더는 NASM 을 깐 뒤에도 C 판을 쓴다(`cargo clean -p openh264-sys2`).
fn check_nasm_for_openh264() {
    println!("cargo:rerun-if-env-changed=NASM");
    println!("cargo:rerun-if-env-changed=PATH");
    let target_arch = std::env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    if target_arch != "x86" && target_arch != "x86_64" {
        return;
    }
    let nasm = std::env::var_os("NASM").unwrap_or_else(|| "nasm".into());
    let found = match std::process::Command::new(&nasm).arg("-v").output() {
        Ok(output) if output.status.success() => return,
        Ok(output) => format!("`{} -v` exited with {}", nasm.to_string_lossy(), output.status),
        Err(error) => format!("`{}` did not run: {error}", nasm.to_string_lossy()),
    };
    let problem = format!("NASM is not available ({found}) — OpenH264 in the remote agent builds without assembly and encodes about 5x slower. Install NASM and put it on PATH (Windows: `choco install nasm`, Ubuntu: `apt install nasm`, macOS: `brew install nasm`)");
    if std::env::var("PROFILE").as_deref() == Ok("release") {
        panic!("{problem}");
    }
    println!("cargo:warning={problem}");
}
