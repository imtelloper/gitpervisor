//! macOS 로그인 창 원격 접속의 고정 경로 · launchd plist · 서명 요구 조건 · 앱 위치 판정(DOCS/remote-logon-screen-design.md §7.1 · §8.2 L1).
//!
//! OS 호출이 없다 — 어느 OS 에서나 컴파일 · 테스트된다(맥 장비 없이 이 판정을 지키려고 `#[cfg(target_os)]` 밖에 둔다).
//! 맥 경로는 호스트 OS 와 무관한 POSIX 문자열이라 `Path::join` 을 쓰지 않는다(Windows 에서 돌리면 `\` 가 섞인다).
//! 맥 감독(L2) · 승격 모드(L3) · `refresh`(L5)가 이것을 부른다.

// L2~L5 가 쓴다.
#![cfg_attr(not(test), allow(dead_code))]

use crate::local_frame::AGENT_LOGON_SERVICE_ARG;

/// 앱 번들. 승격 모드는 GUI 의 실행 파일이 이 아래일 때만 주인으로 받는다([`check_macos_gui_executable_path`]).
pub const MACOS_APP_BUNDLE_DIR: &str = "/Applications/Gitpervisor.app";
pub const MACOS_APP_EXECUTABLE_DIR: &str = "/Applications/Gitpervisor.app/Contents/MacOS/";
/// 번들 안의 두 도우미(`src-tauri/tauri.remote-bins.conf.json` externalBin 이름) — 승격 모드가 `O_NOFOLLOW` 로 열어 복사하는 원본.
pub const MACOS_BUNDLED_AGENT_PATH: &str = "/Applications/Gitpervisor.app/Contents/MacOS/gitpervisor-remote-agent";
pub const MACOS_BUNDLED_NET_PATH: &str = "/Applications/Gitpervisor.app/Contents/MacOS/gitpervisor-remote-net";

/// root:wheel 0755 사본 — launchd 는 서명을 검사하지 않으므로 이 사본의 서명 대조가 유일한 문이다(§7.1 2).
pub const MACOS_LOGON_AGENT_COPY_PATH: &str = "/Library/PrivilegedHelperTools/com.greathoon.gitpervisor.remote-agent";
// [가정] net 사본 이름은 설계서에 없다 — 에이전트와 같은 꼴로 지었다. L0 실기에서 확인
pub const MACOS_LOGON_NET_COPY_PATH: &str = "/Library/PrivilegedHelperTools/com.greathoon.gitpervisor.remote-net";
pub const MACOS_LOGON_HELPER_COPY_MODE: u32 = 0o755;

pub const MACOS_LOGON_DAEMON_LABEL: &str = "com.greathoon.gitpervisor.remote-logon";
pub const MACOS_LOGON_DAEMON_PLIST_PATH: &str = "/Library/LaunchDaemons/com.greathoon.gitpervisor.remote-logon.plist";
pub const MACOS_LOGON_WINDOW_AGENT_LABEL: &str = "com.greathoon.gitpervisor.remote-logon-agent";
pub const MACOS_LOGON_WINDOW_AGENT_PLIST_PATH: &str = "/Library/LaunchAgents/com.greathoon.gitpervisor.remote-logon-agent.plist";
pub const MACOS_LOGON_PLIST_MODE: u32 = 0o644;
/// 로그인 창 에이전트 모드 인자 — 감독 쪽 `--logon-service` 는 Windows 와 같은 [`AGENT_LOGON_SERVICE_ARG`] 다.
pub const AGENT_LOGON_WINDOW_AGENT_ARG: &str = "--logon-window-agent";
// [미확인] launchd 가 이 값의 에이전트를 로그인 창 세션에 root 로 띄우고 로그인 때 내린다 — L0 실기에서 확인(ⓐ)
pub const MACOS_LOGIN_WINDOW_SESSION_TYPE: &str = "LoginWindow";

/// 저장소(root:wheel 0700)와 그 부모 — 이름은 Windows 저장소와 같다(core `logon_store_config` 의 `Gitpervisor` · `remote-logon`).
pub const MACOS_LOGON_STORE_PARENT_DIR: &str = "/Library/Application Support/Gitpervisor";
pub const MACOS_LOGON_STORE_DIR: &str = "/Library/Application Support/Gitpervisor/remote-logon";
pub const MACOS_LOGON_STORE_DIR_MODE: u32 = 0o700;
/// 임대 소켓 — 디렉터리 root:wheel 0755, 소켓 0666 + 연결마다 `getpeereid` uid = 주인 uid(§7.1 임대).
pub const MACOS_LOGON_LEASE_DIR: &str = "/var/run/gitpervisor-remote-logon";
pub const MACOS_LOGON_LEASE_SOCKET_PATH: &str = "/var/run/gitpervisor-remote-logon/lease.sock";
pub const MACOS_LOGON_LEASE_DIR_MODE: u32 = 0o755;
pub const MACOS_LOGON_LEASE_SOCKET_MODE: u32 = 0o666;

/// 자체 서명 인증서 SHA-1(DOCS/macos-code-signing.md · release.yml `EXPECTED_SHA1`). 인증서를 바꾸면 모든 TCC 허용이 풀린다 — 셋을 같이 고친다.
pub const MACOS_SIGNING_CERT_SHA1: &str = "B2BE003E2A21D26B51935ED8B661E93DB34DFE6C";
// [미확인] Tauri 가 externalBin 을 이 식별자로 서명하지 않으면 CI 에서 다시 서명해야 한다(L2) — L0 실기에서 확인(ⓗ `codesign -dr-`)
pub const MACOS_LOGON_AGENT_SIGNING_IDENTIFIER: &str = "com.greathoon.gitpervisor.remote-agent";
// [미확인] 위와 같다 — L0 실기에서 확인(ⓗ)
pub const MACOS_LOGON_NET_SIGNING_IDENTIFIER: &str = "com.greathoon.gitpervisor.remote-net";

/// `codesign --verify -R=<이것>` 에 넘기는 지정 요구 조건. 자체 서명은 leaf 가 곧 root 라 codesign 이 `certificate root` 로 적는다(release.yml 주석).
pub fn macos_designated_requirement(signing_identifier: &str) -> String {
    format!("identifier \"{signing_identifier}\" and certificate root = H\"{}\"", MACOS_SIGNING_CERT_SHA1.to_ascii_lowercase())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MacosPlistValue {
    String(String),
    Bool(bool),
    Array(Vec<MacosPlistValue>),
    /// 키 순서를 지킨다 — 생성 결과를 문자열로 단언한다.
    Dict(Vec<(String, MacosPlistValue)>),
}

fn plist_xml_escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn write_plist_value(value: &MacosPlistValue, depth: usize, out: &mut String) {
    let indent = "\t".repeat(depth);
    match value {
        MacosPlistValue::String(text) => out.push_str(&format!("{indent}<string>{}</string>\n", plist_xml_escape(text))),
        MacosPlistValue::Bool(flag) => out.push_str(&format!("{indent}<{}/>\n", if *flag { "true" } else { "false" })),
        MacosPlistValue::Array(items) => {
            out.push_str(&format!("{indent}<array>\n"));
            for item in items {
                write_plist_value(item, depth + 1, out);
            }
            out.push_str(&format!("{indent}</array>\n"));
        }
        MacosPlistValue::Dict(entries) => {
            out.push_str(&format!("{indent}<dict>\n"));
            for (key, item) in entries {
                out.push_str(&format!("{indent}\t<key>{}</key>\n", plist_xml_escape(key)));
                write_plist_value(item, depth + 1, out);
            }
            out.push_str(&format!("{indent}</dict>\n"));
        }
    }
}

/// XML plist 1.0 문서. `plist` 크레이트는 core 의존성이 아니어서(serde · serde_json · base64 뿐) 쓰는 꼴만 작게 만든다.
pub fn macos_plist_document(root: &MacosPlistValue) -> String {
    let mut out = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n",
    );
    write_plist_value(root, 0, &mut out);
    out.push_str("</plist>\n");
    out
}

fn launchd_job(label: &str, program_arguments: &[&str], session_type: Option<&str>) -> MacosPlistValue {
    let s = |text: &str| MacosPlistValue::String(text.to_string());
    let mut entries = vec![
        ("Label".to_string(), s(label)),
        ("ProgramArguments".to_string(), MacosPlistValue::Array(program_arguments.iter().map(|arg| s(arg)).collect())),
    ];
    if let Some(session_type) = session_type {
        entries.push(("LimitLoadToSessionType".to_string(), s(session_type)));
    }
    entries.push(("RunAtLoad".to_string(), MacosPlistValue::Bool(true)));
    entries.push(("KeepAlive".to_string(), MacosPlistValue::Bool(true)));
    MacosPlistValue::Dict(entries)
}

/// 감독 LaunchDaemon(root · 네트워크 없음). 인자는 고정값뿐이다 — 사용자 입력이 plist 에 들어가지 않는다.
pub fn macos_logon_daemon_plist() -> String {
    macos_plist_document(&launchd_job(MACOS_LOGON_DAEMON_LABEL, &[MACOS_LOGON_AGENT_COPY_PATH, AGENT_LOGON_SERVICE_ARG], None))
}

/// 로그인 창 LaunchAgent — 감독이 띄우지 못하므로(맥에는 `CreateProcessAsUser` 같은 길이 없다) 이 에이전트가 감독 소켓에 붙는다.
pub fn macos_logon_window_agent_plist() -> String {
    macos_plist_document(&launchd_job(
        MACOS_LOGON_WINDOW_AGENT_LABEL,
        &[MACOS_LOGON_AGENT_COPY_PATH, AGENT_LOGON_WINDOW_AGENT_ARG],
        Some(MACOS_LOGIN_WINDOW_SESSION_TYPE),
    ))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MacosGuiPathRejection {
    /// Gatekeeper 가 격리된 앱을 임시 위치(`…/AppTranslocation/<UUID>/d/…`)에서 돌린다 — 번들이 사용자가 고를 수 있는 곳에 있다.
    AppTranslocation,
    NotUnderApplicationsBundle,
    /// `..` · `.` · 빈 성분 · 하위 폴더 — `proc_pidpath` 는 정규화된 경로를 주므로 이런 꼴은 받지 않는다.
    NotCanonical,
}

/// 승격 모드가 `proc_pidpath(GUI PID)` 로 얻은 경로를 판정한다(§7.1 1 · remote-desktop §5.6 macOS 1단계와 같은 거부 규칙).
/// 대소문자까지 고정값과 같아야 한다 — APFS 는 대소문자를 가리지 않지만 다른 꼴을 받아 줄 이유가 없다(거절이 안전한 쪽).
pub fn check_macos_gui_executable_path(path: &str) -> Result<(), MacosGuiPathRejection> {
    if path.contains("/AppTranslocation/") {
        return Err(MacosGuiPathRejection::AppTranslocation);
    }
    let Some(file_name) = path.strip_prefix(MACOS_APP_EXECUTABLE_DIR) else {
        return Err(MacosGuiPathRejection::NotUnderApplicationsBundle);
    };
    if path.split('/').skip(1).any(|part| part.is_empty() || part == "." || part == "..") || file_name.contains('/') || path.contains('\0') {
        return Err(MacosGuiPathRejection::NotCanonical);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::logon_store_config::{LOGON_STORE_DIR_NAME, LOGON_STORE_PARENT_DIR_NAME};

    #[test]
    fn daemon_plist_is_exactly_the_designed_job() {
        assert_eq!(
            macos_logon_daemon_plist(),
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>
<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">
<plist version=\"1.0\">
<dict>
\t<key>Label</key>
\t<string>com.greathoon.gitpervisor.remote-logon</string>
\t<key>ProgramArguments</key>
\t<array>
\t\t<string>/Library/PrivilegedHelperTools/com.greathoon.gitpervisor.remote-agent</string>
\t\t<string>--logon-service</string>
\t</array>
\t<key>RunAtLoad</key>
\t<true/>
\t<key>KeepAlive</key>
\t<true/>
</dict>
</plist>
"
        );
    }

    #[test]
    fn login_window_agent_plist_is_limited_to_the_login_window_session() {
        assert_eq!(
            macos_logon_window_agent_plist(),
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>
<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">
<plist version=\"1.0\">
<dict>
\t<key>Label</key>
\t<string>com.greathoon.gitpervisor.remote-logon-agent</string>
\t<key>ProgramArguments</key>
\t<array>
\t\t<string>/Library/PrivilegedHelperTools/com.greathoon.gitpervisor.remote-agent</string>
\t\t<string>--logon-window-agent</string>
\t</array>
\t<key>LimitLoadToSessionType</key>
\t<string>LoginWindow</string>
\t<key>RunAtLoad</key>
\t<true/>
\t<key>KeepAlive</key>
\t<true/>
</dict>
</plist>
"
        );
    }

    #[test]
    fn plist_writer_escapes_markup() {
        let doc = macos_plist_document(&MacosPlistValue::Dict(vec![
            ("a<b>&".to_string(), MacosPlistValue::String("</string><true/>&amp;".to_string())),
            ("Off".to_string(), MacosPlistValue::Bool(false)),
        ]));
        assert!(doc.contains("\t<key>a&lt;b&gt;&amp;</key>\n\t<string>&lt;/string&gt;&lt;true/&gt;&amp;amp;</string>\n"), "{doc}");
        assert!(doc.contains("\t<false/>\n"), "{doc}");
        assert!(!doc.contains("<true/>"), "값 안의 마크업이 요소로 새면 안 된다: {doc}");
    }

    #[test]
    fn fixed_paths_point_only_at_root_owned_locations() {
        // label · plist 파일 이름 · 사본 경로가 서로 어긋나면 bootout 이 엉뚱한 작업을 찾는다
        assert_eq!(MACOS_LOGON_DAEMON_PLIST_PATH, format!("/Library/LaunchDaemons/{MACOS_LOGON_DAEMON_LABEL}.plist"));
        assert_eq!(MACOS_LOGON_WINDOW_AGENT_PLIST_PATH, format!("/Library/LaunchAgents/{MACOS_LOGON_WINDOW_AGENT_LABEL}.plist"));
        assert_eq!(MACOS_LOGON_AGENT_COPY_PATH, format!("/Library/PrivilegedHelperTools/{MACOS_LOGON_AGENT_SIGNING_IDENTIFIER}"));
        assert_eq!(MACOS_LOGON_NET_COPY_PATH, format!("/Library/PrivilegedHelperTools/{MACOS_LOGON_NET_SIGNING_IDENTIFIER}"));
        assert_eq!(MACOS_LOGON_STORE_PARENT_DIR, format!("/Library/Application Support/{LOGON_STORE_PARENT_DIR_NAME}"));
        assert_eq!(MACOS_LOGON_STORE_DIR, format!("{MACOS_LOGON_STORE_PARENT_DIR}/{LOGON_STORE_DIR_NAME}"));
        assert_eq!(MACOS_LOGON_LEASE_SOCKET_PATH, format!("{MACOS_LOGON_LEASE_DIR}/lease.sock"));
        for bundled in [MACOS_BUNDLED_AGENT_PATH, MACOS_BUNDLED_NET_PATH] {
            assert!(bundled.starts_with(MACOS_APP_EXECUTABLE_DIR) && MACOS_APP_EXECUTABLE_DIR.starts_with(MACOS_APP_BUNDLE_DIR), "{bundled}");
        }
        assert_eq!(
            [MACOS_LOGON_HELPER_COPY_MODE, MACOS_LOGON_PLIST_MODE, MACOS_LOGON_STORE_DIR_MODE, MACOS_LOGON_LEASE_DIR_MODE, MACOS_LOGON_LEASE_SOCKET_MODE],
            [0o755, 0o644, 0o700, 0o755, 0o666]
        );
    }

    #[test]
    fn designated_requirement_pins_identifier_and_self_signed_root() {
        assert_eq!(
            macos_designated_requirement(MACOS_LOGON_AGENT_SIGNING_IDENTIFIER),
            "identifier \"com.greathoon.gitpervisor.remote-agent\" and certificate root = H\"b2be003e2a21d26b51935ed8b661e93db34dfe6c\""
        );
        assert_eq!(
            macos_designated_requirement(MACOS_LOGON_NET_SIGNING_IDENTIFIER),
            "identifier \"com.greathoon.gitpervisor.remote-net\" and certificate root = H\"b2be003e2a21d26b51935ed8b661e93db34dfe6c\""
        );
        assert_eq!(MACOS_SIGNING_CERT_SHA1.len(), 40);
    }

    #[test]
    fn gui_executable_path_table() {
        use MacosGuiPathRejection as R;
        let table: &[(&str, Result<(), R>)] = &[
            ("/Applications/Gitpervisor.app/Contents/MacOS/gitpervisor", Ok(())),
            ("/Applications/Gitpervisor.app/Contents/MacOS/Gitpervisor", Ok(())),
            (
                "/private/var/folders/7x/abc/T/AppTranslocation/0A1B2C3D-0000-0000-0000-000000000000/d/Gitpervisor.app/Contents/MacOS/gitpervisor",
                Err(R::AppTranslocation),
            ),
            ("/Applications/AppTranslocation/Gitpervisor.app/Contents/MacOS/gitpervisor", Err(R::AppTranslocation)),
            ("/Users/kim/Downloads/Gitpervisor.app/Contents/MacOS/gitpervisor", Err(R::NotUnderApplicationsBundle)),
            ("/Users/kim/Applications/Gitpervisor.app/Contents/MacOS/gitpervisor", Err(R::NotUnderApplicationsBundle)),
            ("/applications/gitpervisor.app/Contents/MacOS/gitpervisor", Err(R::NotUnderApplicationsBundle)),
            ("/Applications/Gitpervisor 2.app/Contents/MacOS/gitpervisor", Err(R::NotUnderApplicationsBundle)),
            ("/Volumes/Gitpervisor/Gitpervisor.app/Contents/MacOS/gitpervisor", Err(R::NotUnderApplicationsBundle)),
            ("Applications/Gitpervisor.app/Contents/MacOS/gitpervisor", Err(R::NotUnderApplicationsBundle)),
            ("/Applications/Gitpervisor.app/Contents/MacOS/../../../../tmp/evil", Err(R::NotCanonical)),
            ("/Applications/Gitpervisor.app/Contents/MacOS/./gitpervisor", Err(R::NotCanonical)),
            ("/Applications/Gitpervisor.app/Contents/MacOS//gitpervisor", Err(R::NotCanonical)),
            ("/Applications/Gitpervisor.app/Contents/MacOS/sub/gitpervisor", Err(R::NotCanonical)),
            ("/Applications/Gitpervisor.app/Contents/MacOS/", Err(R::NotCanonical)),
            ("/Applications/Gitpervisor.app/Contents/MacOS/git\0pervisor", Err(R::NotCanonical)),
        ];
        for (path, expected) in table {
            assert_eq!(check_macos_gui_executable_path(path), *expected, "{path:?}");
        }
    }
}
