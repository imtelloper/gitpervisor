//! 원격 데스크톱의 네트워크 프로세스 `gitpervisor-remote-net`(DOCS/remote-desktop-design.md §3.1, §9.1).
//!
//! 인터넷을 만지는 유일한 크레이트다. 화면도 입력도 만지지 않는다 — OS API 크레이트가 의존성에 없고, 그 일은 도우미가
//! 링크 너머에서 한다. GUI(터미널·DB 비밀번호·토큰 보유)는 이 크레이트를 링크하지 않는다 — 메인 패키지의 의존성이 아니다.
//! 실행 파일은 `remote/bins` 패키지의 `src/bin/gitpervisor-remote-net.rs` 한 파일이 `run_remote_net` 을 부르는 것뿐이다.

// unsafe 는 OS API 호출부(도우미)에만 둔다(설계서 §2.3 원칙 6).
#![forbid(unsafe_code)]

mod conn_log;
#[cfg(feature = "local-test-relay")]
mod dev_link_emulation;
mod file_transfer_io;
pub mod host;
pub mod host_agent_link;
pub mod host_audit;
pub mod host_control;
mod host_cursor_shape;
pub mod host_display_restore;
pub mod host_file_audit;
mod host_file_streams;
mod host_file_zip;
pub mod host_files;
pub mod host_instance_pid;
pub mod host_logon_mode;
mod host_logon_screen_limits;
pub mod host_peers;
pub mod host_runtime;
mod host_session;
pub mod net_endpoint;
pub mod remote_frame_io;
pub mod viewer;
mod viewer_files;

use std::path::PathBuf;

use gpv_remote_core::host_address::encode_viewer_id;
use gpv_remote_core::local_frame::REMOTE_NET_EXIT_ELEVATED_TOKEN;

use crate::host_agent_link::{ask_agent_whether_token_is_elevated, child_agent_launcher, HostAgentCommandLine, HostTokenCheck};
use crate::host_runtime::{run_host_net, run_logon_host_net, HostLogonNetOptions, HostNetOptions};
use crate::net_endpoint::{load_or_create_secret_key_file, RelayCertificateTrust};
use crate::viewer::{run_viewer_net, ViewerNetOptions};

pub const REMOTE_NET_EXIT_OK: i32 = 0;
/// 상태 폴더·키 파일·소켓 등 실행 중의 실패. 사유는 stderr 에 있다.
pub const REMOTE_NET_EXIT_FAILURE: i32 = 1;
/// 인자가 틀렸다 — 이 빌드에 없는 dev 플래그도 여기로 온다(조용히 무시하지 않는다).
pub const REMOTE_NET_EXIT_USAGE: i32 = 2;
/// 로컬 링크 상대(GUI)의 앱 버전이 다르다(§8.5).
pub const REMOTE_NET_EXIT_VERSION_MISMATCH: i32 = 3;
// 4 = `gpv_remote_core::local_frame::REMOTE_NET_EXIT_ELEVATED_TOKEN`(승격된 토큰이라 호스트 모드를 시작하지 않았다) — GUI 도 읽는 값이라 core 에 있다.

/// 호스트 모드를 시작하지 않는 이유(종료 코드 · stderr 에 적을 문구). None = 시작한다.
/// 승격된 토큰으로는 받지 않는다(설계서 §7.5): GUI 를 관리자 권한으로 띄운 김에 인터넷 바이트를 파싱하는 이 프로세스와 입력을 넣는
/// 도우미가 관리자 권한을 얻는 길을 막는다. 답을 못 들은 경우도 시작하지 않는다 — 그 도우미로는 어차피 세션을 열 수 없다.
fn host_start_refusal(token_check: HostTokenCheck) -> Option<(i32, String)> {
    match token_check {
        HostTokenCheck::NotElevated => None,
        HostTokenCheck::Elevated => Some((REMOTE_NET_EXIT_ELEVATED_TOKEN, "host mode does not start with an elevated token: start Gitpervisor without administrator rights".to_string())),
        HostTokenCheck::Unanswered(why) => Some((REMOTE_NET_EXIT_FAILURE, format!("host mode does not start: {why}"))),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoteNetCommand {
    Host {
        state_dir: PathBuf,
        agent_exe: PathBuf,
        #[cfg(feature = "local-test-relay")]
        dev_local_relay: bool,
        #[cfg(feature = "local-test-relay")]
        dev_fake_agent_log: Option<PathBuf>,
    },
    /// `--host --logon-mode`(remote-logon-screen §4.1) — 로그온 화면 서비스가 띄운다. 상태는 stdin 의 시작 프레임으로 받는다.
    LogonHost,
    Viewer {
        key_file: PathBuf,
        #[cfg(feature = "local-test-relay")]
        dev_insecure_relay: bool,
    },
    ViewerId {
        key_file: PathBuf,
    },
}

const HOST_VALUE_FLAGS: &[&str] = if cfg!(feature = "local-test-relay") { &["--state-dir", "--agent-exe", "--dev-fake-agent-log"] } else { &["--state-dir", "--agent-exe"] };
const HOST_LOGON_MODE_FLAG: &str = "--logon-mode";
const HOST_SWITCH_FLAGS: &[&str] = if cfg!(feature = "local-test-relay") { &[HOST_LOGON_MODE_FLAG, "--dev-local-relay"] } else { &[HOST_LOGON_MODE_FLAG] };
const VIEWER_SWITCH_FLAGS: &[&str] = if cfg!(feature = "local-test-relay") { &["--dev-insecure-relay"] } else { &[] };

struct RemoteNetFlags {
    values: Vec<(String, String)>,
    switches: Vec<String>,
}

impl RemoteNetFlags {
    fn parse(args: &[String], value_flags: &[&str], switch_flags: &[&str]) -> Result<Self, String> {
        let mut flags = Self { values: Vec::new(), switches: Vec::new() };
        let mut rest = args.iter();
        while let Some(arg) = rest.next() {
            if flags.values.iter().any(|(name, _)| name == arg) || flags.switches.contains(arg) {
                return Err(format!("duplicate argument: {arg}"));
            }
            if value_flags.contains(&arg.as_str()) {
                let value = rest.next().ok_or_else(|| format!("missing value for {arg}"))?;
                flags.values.push((arg.clone(), value.clone()));
            } else if switch_flags.contains(&arg.as_str()) {
                flags.switches.push(arg.clone());
            } else {
                return Err(format!("unknown argument: {arg}"));
            }
        }
        Ok(flags)
    }

    fn path(&self, name: &str) -> Option<PathBuf> {
        self.values.iter().find(|(flag, _)| flag == name).map(|(_, value)| PathBuf::from(value))
    }

    fn required_path(&self, name: &str) -> Result<PathBuf, String> {
        self.path(name).ok_or_else(|| format!("missing argument: {name}"))
    }

    /// 받은 인자 중 `except` 가 아닌 첫 것.
    fn first_other_than(&self, except: &str) -> Option<&str> {
        self.values.iter().map(|(name, _)| name.as_str()).chain(self.switches.iter().map(String::as_str)).find(|flag| *flag != except)
    }

    fn has(&self, name: &str) -> bool {
        self.switches.iter().any(|switch| switch == name)
    }
}

/// `args` 는 프로그램 이름을 뺀 인자다. 첫 인자가 모드(`--host` · `--viewer` · `--viewer-id`).
pub fn parse_remote_net_args(args: &[String]) -> Result<RemoteNetCommand, String> {
    let (mode, rest) = args.split_first().ok_or("missing mode: --host, --viewer or --viewer-id")?;
    match mode.as_str() {
        "--host" => {
            let flags = RemoteNetFlags::parse(rest, HOST_VALUE_FLAGS, HOST_SWITCH_FLAGS)?;
            if flags.has(HOST_LOGON_MODE_FLAG) {
                // 로그온 모드에는 상태 폴더도 도우미 실행 파일도 없다(remote-logon-screen §4.1 5). `--agent-exe` 를 받으면 net 이 도우미를
                // 직접 띄우는 경로와 그 앞의 승격 토큰 검사가 생긴다 — SYSTEM 도우미가 그 검사에 걸려 net 이 시작하지 못한다(검토 I1)
                return match flags.first_other_than(HOST_LOGON_MODE_FLAG) {
                    Some(other) => Err(format!("conflicting arguments: {HOST_LOGON_MODE_FLAG} does not take {other}")),
                    None => Ok(RemoteNetCommand::LogonHost),
                };
            }
            Ok(RemoteNetCommand::Host {
                state_dir: flags.required_path("--state-dir")?,
                agent_exe: flags.required_path("--agent-exe")?,
                #[cfg(feature = "local-test-relay")]
                dev_local_relay: flags.has("--dev-local-relay"),
                #[cfg(feature = "local-test-relay")]
                dev_fake_agent_log: flags.path("--dev-fake-agent-log"),
            })
        }
        "--viewer" => {
            let flags = RemoteNetFlags::parse(rest, &["--key-file"], VIEWER_SWITCH_FLAGS)?;
            Ok(RemoteNetCommand::Viewer {
                key_file: flags.required_path("--key-file")?,
                #[cfg(feature = "local-test-relay")]
                dev_insecure_relay: flags.has("--dev-insecure-relay"),
            })
        }
        "--viewer-id" => Ok(RemoteNetCommand::ViewerId { key_file: RemoteNetFlags::parse(rest, &["--key-file"], &[])?.required_path("--key-file")? }),
        other => Err(format!("unknown mode: {other}")),
    }
}

/// 실행 파일의 진입점. `app_version` 은 메인 패키지의 버전(`remote/bins/build.rs` 가 넘긴다), `args` 는 프로그램 이름을 뺀 인자.
/// 돌려주는 값은 종료 코드(`REMOTE_NET_EXIT_*`) — 부르는 쪽이 `std::process::exit` 로 넘긴다.
pub fn run_remote_net(app_version: &str, args: Vec<String>) -> i32 {
    let command = match parse_remote_net_args(&args) {
        Ok(command) => command,
        Err(usage) => {
            eprintln!("remote-net: {usage}");
            return REMOTE_NET_EXIT_USAGE;
        }
    };
    // 네트워크를 건드리지 않는 모드는 런타임도 띄우지 않는다
    if let RemoteNetCommand::ViewerId { key_file } = &command {
        return match load_or_create_secret_key_file(key_file) {
            Ok(secret_key) => {
                println!("{}", encode_viewer_id(secret_key.public().as_bytes()));
                REMOTE_NET_EXIT_OK
            }
            Err(e) => {
                eprintln!("remote-net: viewer key file {} is unusable: {e}", key_file.display());
                REMOTE_NET_EXIT_FAILURE
            }
        };
    }
    // 키 파일도 소켓도 건드리기 전에 본다
    if let RemoteNetCommand::Host { agent_exe, .. } = &command {
        if let Some((exit_code, refusal)) = host_start_refusal(ask_agent_whether_token_is_elevated(agent_exe)) {
            eprintln!("remote-net: {refusal}");
            return exit_code;
        }
    }
    let runtime = match tokio::runtime::Builder::new_multi_thread().enable_all().build() {
        Ok(runtime) => runtime,
        Err(e) => {
            eprintln!("remote-net: async runtime could not start: {e}");
            return REMOTE_NET_EXIT_FAILURE;
        }
    };
    let exit_code = runtime.block_on(run_remote_net_command(app_version.to_string(), command));
    // stdin 을 읽는 블로킹 스레드는 GUI 가 파이프를 닫을 때까지 깨어나지 않는다 — 기다리면 세션이 끝나도 프로세스가 남는다
    runtime.shutdown_background();
    exit_code
}

async fn run_remote_net_command(app_version: String, command: RemoteNetCommand) -> i32 {
    match command {
        RemoteNetCommand::Host {
            state_dir,
            agent_exe,
            #[cfg(feature = "local-test-relay")]
            dev_local_relay,
            #[cfg(feature = "local-test-relay")]
            dev_fake_agent_log,
        } => {
            // 서버 핸들은 프로세스가 끝날 때까지 살아 있어야 한다(놓으면 릴레이가 내려간다)
            #[cfg(feature = "local-test-relay")]
            let mut local_test_relay = None;
            #[cfg(feature = "local-test-relay")]
            let relay_override = if dev_local_relay {
                match iroh::test_utils::run_relay_server().await {
                    Ok((relay_map, relay_url, server)) => {
                        local_test_relay = Some(server);
                        Some(crate::host_runtime::HostRelayOverride { relay_map, relay_urls: vec![relay_url.to_string()] })
                    }
                    Err(e) => {
                        eprintln!("remote-net: local test relay could not start: {e}");
                        return REMOTE_NET_EXIT_FAILURE;
                    }
                }
            } else {
                None
            };
            let agent_command_line = HostAgentCommandLine {
                agent_exe,
                #[cfg(feature = "local-test-relay")]
                fake_input_log: dev_fake_agent_log,
            };
            let display_restorer = crate::host_display_restore::agent_display_restorer(agent_command_line.clone());
            let agent_launcher = child_agent_launcher(agent_command_line);
            let options = HostNetOptions {
                app_version,
                state_dir,
                agent_launcher,
                display_restorer,
                #[cfg(feature = "local-test-relay")]
                relay_override,
                #[cfg(feature = "local-test-relay")]
                file_trash_override: None,
                #[cfg(feature = "local-test-relay")]
                host_has_h264_override: None,
            };
            let exit_code = run_host_net(options, tokio::io::stdin(), tokio::io::stdout()).await;
            #[cfg(feature = "local-test-relay")]
            drop(local_test_relay);
            exit_code
        }
        RemoteNetCommand::LogonHost => {
            let options = HostLogonNetOptions {
                app_version,
                #[cfg(feature = "local-test-relay")]
                relay_override: None,
            };
            run_logon_host_net(options, tokio::io::stdin(), tokio::io::stdout()).await
        }
        RemoteNetCommand::Viewer {
            key_file,
            #[cfg(feature = "local-test-relay")]
            dev_insecure_relay,
        } => {
            #[cfg(feature = "local-test-relay")]
            let relay_trust = if dev_insecure_relay { RelayCertificateTrust::AnyCertificate } else { RelayCertificateTrust::WebPki };
            #[cfg(not(feature = "local-test-relay"))]
            let relay_trust = RelayCertificateTrust::WebPki;
            run_viewer_net(ViewerNetOptions { app_version, key_file, relay_trust }, tokio::io::stdin(), tokio::io::stdout()).await
        }
        RemoteNetCommand::ViewerId { .. } => unreachable!("--viewer-id is handled before the runtime starts"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<RemoteNetCommand, String> {
        parse_remote_net_args(&args.iter().map(|arg| arg.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn every_mode_parses_its_arguments_and_nothing_else() {
        assert_eq!(
            parse(&["--host", "--state-dir", "C:/state dir", "--agent-exe", "agent.exe"]),
            Ok(RemoteNetCommand::Host {
                state_dir: "C:/state dir".into(),
                agent_exe: "agent.exe".into(),
                #[cfg(feature = "local-test-relay")]
                dev_local_relay: false,
                #[cfg(feature = "local-test-relay")]
                dev_fake_agent_log: None,
            })
        );
        assert_eq!(parse(&["--viewer-id", "--key-file", "k"]), Ok(RemoteNetCommand::ViewerId { key_file: "k".into() }));
        assert_eq!(parse(&["--host", "--logon-mode"]), Ok(RemoteNetCommand::LogonHost));
        assert!(matches!(parse(&["--viewer", "--key-file", "k"]), Ok(RemoteNetCommand::Viewer { .. })));

        for (args, complaint) in [
            (&[][..], "missing mode"),
            (&["--serve"][..], "unknown mode: --serve"),
            (&["--host", "--state-dir", "s"][..], "missing argument: --agent-exe"),
            (&["--host", "--agent-exe", "a"][..], "missing argument: --state-dir"),
            (&["--host", "--state-dir"][..], "missing value for --state-dir"),
            (&["--host", "--state-dir", "s", "--state-dir", "t", "--agent-exe", "a"][..], "duplicate argument: --state-dir"),
            (&["--host", "--state-dir", "s", "--agent-exe", "a", "--unattended"][..], "unknown argument: --unattended"),
            // 옛 GUI 가 넘기던 ffmpeg 경로(N4 에서 없어졌다)
            (&["--host", "--state-dir", "s", "--agent-exe", "a", "--capture-tool", "ffmpeg.exe"][..], "unknown argument: --capture-tool"),
            (&["--viewer"][..], "missing argument: --key-file"),
            (&["--viewer", "--key-file", "k", "--state-dir", "s"][..], "unknown argument: --state-dir"),
            (&["--viewer-id", "--key-file", "k", "--dev-insecure-relay"][..], "unknown argument: --dev-insecure-relay"),
            // 모드는 첫 인자여야 한다
            (&["--key-file", "k", "--viewer"][..], "unknown mode: --key-file"),
            // 로그온 모드에는 도우미를 직접 띄우는 경로(--agent-exe → 승격 토큰 검사)도 상태 폴더도 없다
            (&["--host", "--logon-mode", "--agent-exe", "a"][..], "conflicting arguments: --logon-mode does not take --agent-exe"),
            (&["--host", "--state-dir", "s", "--logon-mode"][..], "conflicting arguments: --logon-mode does not take --state-dir"),
            (&["--host", "--state-dir", "s", "--agent-exe", "a", "--logon-mode"][..], "conflicting arguments: --logon-mode does not take"),
            (&["--host", "--logon-mode", "--logon-mode"][..], "duplicate argument: --logon-mode"),
            (&["--viewer", "--key-file", "k", "--logon-mode"][..], "unknown argument: --logon-mode"),
        ] {
            let error = parse(args).unwrap_err();
            assert!(error.starts_with(complaint), "{args:?} → {error}");
        }
        assert_eq!(run_remote_net("0.0.0", vec!["--host".into(), "--bogus".into()]), REMOTE_NET_EXIT_USAGE);
        // 거절은 승격 토큰 검사보다 먼저다 — 있지도 않은 도우미를 물으러 가지 않는다(가면 FAILURE 로 끝난다)
        let missing_agent = std::env::temp_dir().join("gpv-rnet-no-such-agent.exe").to_string_lossy().into_owned();
        assert_eq!(run_remote_net("0.0.0", ["--host", "--logon-mode", "--agent-exe", &missing_agent].map(str::to_string).to_vec()), REMOTE_NET_EXIT_USAGE);
    }

    #[cfg(feature = "local-test-relay")]
    #[test]
    fn dev_flags_parse_when_the_feature_is_compiled_in() {
        assert_eq!(
            parse(&["--host", "--state-dir", "s", "--agent-exe", "a", "--dev-local-relay", "--dev-fake-agent-log", "in.jsonl"]),
            Ok(RemoteNetCommand::Host { state_dir: "s".into(), agent_exe: "a".into(), dev_local_relay: true, dev_fake_agent_log: Some("in.jsonl".into()) })
        );
        assert_eq!(parse(&["--viewer", "--key-file", "k", "--dev-insecure-relay"]), Ok(RemoteNetCommand::Viewer { key_file: "k".into(), dev_insecure_relay: true }));
        // 모드에 맞지 않는 dev 플래그는 여전히 모르는 인자다
        assert!(parse(&["--viewer", "--key-file", "k", "--dev-local-relay"]).unwrap_err().starts_with("unknown argument"));
        // 로그온 모드는 dev 플래그도 받지 않는다 — 가짜 도우미 기록은 net 이 띄우는 도우미의 것이고, 릴레이는 시작 프레임이 준다
        for args in [&["--host", "--logon-mode", "--dev-local-relay"][..], &["--host", "--logon-mode", "--dev-fake-agent-log", "in.jsonl"][..]] {
            assert!(parse(args).unwrap_err().starts_with("conflicting arguments"), "{args:?}");
        }
    }

    /// 출하 빌드는 dev 플래그를 조용히 무시하지 않는다 — 모르는 인자로 끝난다.
    #[cfg(not(feature = "local-test-relay"))]
    #[test]
    fn dev_flags_are_unknown_arguments_without_the_feature() {
        for args in [
            &["--host", "--state-dir", "s", "--agent-exe", "a", "--dev-local-relay"][..],
            &["--host", "--state-dir", "s", "--agent-exe", "a", "--dev-fake-agent-log", "in.jsonl"][..],
            &["--viewer", "--key-file", "k", "--dev-insecure-relay"][..],
        ] {
            let error = parse(args).unwrap_err();
            assert!(error.starts_with("unknown argument: --dev-"), "{args:?} → {error}");
            assert_eq!(run_remote_net("0.0.0", args.iter().map(|arg| arg.to_string()).collect()), REMOTE_NET_EXIT_USAGE);
        }
    }

    #[test]
    fn host_mode_does_not_start_with_an_elevated_token_or_an_agent_that_cannot_say() {
        use crate::host_agent_link::host_token_check_from_agent_exit;
        use gpv_remote_core::local_frame::AGENT_EXIT_ELEVATED_TOKEN;
        assert_eq!(host_start_refusal(host_token_check_from_agent_exit(Some(0))), None);
        let (exit_code, refusal) = host_start_refusal(host_token_check_from_agent_exit(Some(AGENT_EXIT_ELEVATED_TOKEN))).unwrap();
        assert_eq!(exit_code, REMOTE_NET_EXIT_ELEVATED_TOKEN);
        assert!(refusal.contains("elevated token"), "{refusal}");
        // 모르는 종료 코드 · 죽은 도우미는 "승격되지 않았다"가 아니다
        for unanswered in [Some(1), Some(101), None] {
            assert_eq!(host_start_refusal(host_token_check_from_agent_exit(unanswered)).map(|(exit_code, _)| exit_code), Some(REMOTE_NET_EXIT_FAILURE), "{unanswered:?}");
        }

        // 실제 시작 경로: 물어볼 도우미가 없으면 상태 폴더도 만들지 않고 끝난다
        let dir = crate::host_peers::scratch_state_dir("host-token-check");
        let state_dir = dir.join("state");
        let args = ["--host", "--state-dir", &state_dir.to_string_lossy(), "--agent-exe", &dir.join("no-such-agent").to_string_lossy()].map(str::to_string).to_vec();
        assert_eq!(run_remote_net("0.0.0", args), REMOTE_NET_EXIT_FAILURE);
        assert!(!state_dir.exists(), "host mode touched its state before the token check");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn viewer_id_mode_creates_the_key_once_and_keeps_it() {
        let dir = crate::host_peers::scratch_state_dir("viewer-id");
        let key_file = dir.join("remote-viewer.key");
        let args = vec!["--viewer-id".to_string(), "--key-file".to_string(), key_file.to_string_lossy().into_owned()];
        assert_eq!(run_remote_net("0.0.0", args.clone()), REMOTE_NET_EXIT_OK);
        let first = std::fs::read_to_string(&key_file).unwrap();
        assert_eq!(run_remote_net("0.0.0", args), REMOTE_NET_EXIT_OK);
        assert_eq!(std::fs::read_to_string(&key_file).unwrap(), first);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
