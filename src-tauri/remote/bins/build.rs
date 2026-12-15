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
}

