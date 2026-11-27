// 원격 데스크톱의 데스크톱 도우미(DOCS/remote-desktop-design.md §3.1). 몸통은 remote/agent 크레이트에 있다.
// 이 패키지는 네트워크 크레이트에도 의존하지만 이 파일은 그 이름을 부르지 않는다 — 그래야 도우미 exe 에 링크되지 않는다
// (메인 lib.rs 의 구조 테스트가 지킨다). GPV_APP_VERSION = 메인 패키지의 버전(build.rs).
fn main() {
    std::process::exit(gpv_remote_agent::run_remote_agent(env!("GPV_APP_VERSION"), std::env::args().skip(1).collect()))
}
