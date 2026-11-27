// 원격 데스크톱의 네트워크 프로세스(DOCS/remote-desktop-design.md §3.1). 몸통은 remote/net 크레이트에 있다 — 메인 exe 는 그것을 링크하지 않는다.
// GPV_APP_VERSION = 메인 패키지의 버전(build.rs).
fn main() {
    std::process::exit(gpv_remote_net::run_remote_net(env!("GPV_APP_VERSION"), std::env::args().skip(1).collect()))
}
