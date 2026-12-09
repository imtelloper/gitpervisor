//! 원격 데스크톱의 권한 입력 중계를 띄우는 예약 작업 "Gitpervisor Remote Input"(DOCS/remote-desktop-design.md 부록 D-6).
//!
//! 중간 무결성 도우미가 넣는 입력은 UIPI 때문에 승격 창에 닿지 않는다. 이 작업은 SYSTEM 으로 도우미의 런처 모드를 띄우고,
//! 런처가 그 세션에 입력만 대신 넣는 SYSTEM 중계를 붙인다. 등록은 설치 프로그램(이미 관리자 동의를 받은 순간)이
//! `gitpervisor.exe --gpv-register-remote-input-task` 로 한다 — 일반 사용자에게는 보안 설명자가 읽기 · 실행만 준다.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use gpv_remote_core::local_frame::{AGENT_INPUT_RELAY_LAUNCHER_ARG, REMOTE_INPUT_TASK_NAME};
use windows::Win32::System::TaskScheduler::TASK_LOGON_SERVICE_ACCOUNT;

use crate::pc_care::scheduled_tasks::imp::ComGuard;
use crate::update_elevated_helper::{current_exe_if_under_program_files, process_is_elevated};
use crate::update_task::{delete_scheduled_task, exe_path_is_task_safe, register_scheduled_task, root_folder, xml_escape};

const REGISTER_REMOTE_INPUT_TASK_FLAG: &str = "--gpv-register-remote-input-task";
/// 설치 폴더에서 `gitpervisor.exe` 옆에 놓이는 도우미(번들 externalBin).
const REMOTE_AGENT_EXE_NAME: &str = "gitpervisor-remote-agent.exe";
const LOCAL_SYSTEM_SID: &str = "S-1-5-18";

const EXIT_NOT_ELEVATED: i32 = 10;
const EXIT_AGENT_MISSING: i32 = 11;
const EXIT_TASK_SERVICE_FAILED: i32 = 40;
const EXIT_REGISTER_FAILED: i32 = 42;
const EXIT_DELETE_FAILED: i32 = 43;

/// 트리거 없음(요청할 때만), SYSTEM 주체, 동작은 절대 경로 + 고정 인자. 대기열(Queue): 두 세션이 거의 같이 요청해도 런처가 차례로
/// 돌아 둘 다 찾는다. 런처는 세션을 한 번 훑고 끝나므로 1분이면 넉넉하다. 호출자는 `exe_path_is_task_safe` 를 먼저 본다.
fn remote_input_task_xml(agent_exe: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Author>Gitpervisor</Author>
  </RegistrationInfo>
  <Principals>
    <Principal id="Author">
      <UserId>{sid}</UserId>
      <RunLevel>HighestAvailable</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>Queue</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <ExecutionTimeLimit>PT1M</ExecutionTimeLimit>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <Enabled>true</Enabled>
  </Settings>
  <Actions Context="Author">
    <Exec>
      <Command>{exe}</Command>
      <Arguments>{args}</Arguments>
    </Exec>
  </Actions>
</Task>
"#,
        sid = LOCAL_SYSTEM_SID,
        exe = xml_escape(agent_exe),
        args = AGENT_INPUT_RELAY_LAUNCHER_ARG,
    )
}

/// 관리자 · SYSTEM = 전부, 대화형 사용자(IU) = 읽기 · 실행만(`schtasks /Run` 에 필요하다). 소유자를 Administrators 로 못 박는다 —
/// 소유자가 사용자면 일반 권한 프로세스가 소유자 자격(WRITE_DAC)으로 ACL 을 고쳐 동작을 바꿀 수 있다.
const REMOTE_INPUT_TASK_SDDL: &str = "O:BAG:SYD:P(A;;FA;;;BA)(A;;FA;;;SY)(A;;FRFX;;;IU)";

pub(crate) fn remote_agent_next_to(exe: &Path) -> Option<PathBuf> {
    let agent = exe.parent()?.join(REMOTE_AGENT_EXE_NAME);
    agent.is_file().then_some(agent)
}

/// 앱 진입점(lib.rs run)이 업데이트 작업 등록기 옆에서 부른다. `--gpv-register-remote-input-task` 로 띄워진 경우에만 Some(종료 코드).
pub(crate) fn run_remote_input_task_registrar() -> Option<i32> {
    // args_os: 업데이트 작업 등록기와 같은 이유(UTF-16 이 깨진 인자에서 args() 가 패닉한다).
    if std::env::args_os().nth(1).as_deref() != Some(OsStr::new(REGISTER_REMOTE_INPUT_TASK_FLAG)) {
        return None;
    }
    Some(register_remote_input_task_as_admin())
}

fn register_remote_input_task_as_admin() -> i32 {
    if !process_is_elevated() {
        return EXIT_NOT_ELEVATED;
    }
    let Ok(_com) = ComGuard::init() else { return EXIT_TASK_SERVICE_FAILED };
    let Ok(root) = root_folder() else { return EXIT_TASK_SERVICE_FAILED };
    let Some(exe) = current_exe_if_under_program_files() else {
        // 사용자가 쓸 수 있는 곳의 exe 를 SYSTEM 으로 띄우는 작업은 두지 않는다 — 옛 등록이 남아 있으면 지운다(업데이트 작업의 K10 과 같다).
        return match delete_scheduled_task(&root, REMOTE_INPUT_TASK_NAME) {
            Ok(()) => 0,
            Err(_) => EXIT_DELETE_FAILED,
        };
    };
    let agent = remote_agent_next_to(&exe).and_then(|p| p.to_str().map(str::to_string)).filter(|p| exe_path_is_task_safe(p));
    let Some(agent) = agent else { return EXIT_AGENT_MISSING };
    // 설치할 때마다 덮어쓴다 — "같으면 건너뛰기"는 업데이트 작업에서 비교가 늘 어긋났던 전례가 있어 두지 않는다.
    match register_scheduled_task(&root, REMOTE_INPUT_TASK_NAME, &remote_input_task_xml(&agent), TASK_LOGON_SERVICE_ACCOUNT, REMOTE_INPUT_TASK_SDDL) {
        Ok(()) => 0,
        Err(_) => EXIT_REGISTER_FAILED,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_input_task_xml_runs_the_agent_launcher_as_system_on_request_only() {
        let agent = r"C:\Program Files\Gitpervisor\gitpervisor-remote-agent.exe";
        let xml = remote_input_task_xml(agent);
        assert!(!xml.contains('%'), "작업 정의에 환경변수가 들어가면 안 된다");
        assert_eq!(xml.matches(agent).count(), 1);
        assert!(xml.contains(&format!("<Command>{agent}</Command>")));
        assert!(xml.contains("<Arguments>--input-relay-launcher</Arguments>"));
        assert!(xml.contains("<UserId>S-1-5-18</UserId>"));
        assert!(xml.contains("<RunLevel>HighestAvailable</RunLevel>"));
        assert!(xml.contains("<MultipleInstancesPolicy>Queue</MultipleInstancesPolicy>"));
        assert!(xml.contains("<ExecutionTimeLimit>PT1M</ExecutionTimeLimit>"));
        assert!(xml.contains("<DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>"));
        assert!(xml.contains("<StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>"));
        assert!(!xml.contains("<Triggers"), "트리거 없음 — 요청할 때만 돈다");
        assert!(!xml.contains("InteractiveToken"), "SYSTEM 주체는 대화형 토큰으로 돌지 않는다");
    }

    #[test]
    fn remote_input_task_xml_escapes_paths() {
        let xml = remote_input_task_xml(r"C:\Program Files\A&B <x>\gitpervisor-remote-agent.exe");
        assert!(xml.contains(r"<Command>C:\Program Files\A&amp;B &lt;x&gt;\gitpervisor-remote-agent.exe</Command>"));
    }

    #[test]
    fn remote_input_task_sddl_lets_interactive_users_only_read_and_run() {
        assert_eq!(REMOTE_INPUT_TASK_SDDL, "O:BAG:SYD:P(A;;FA;;;BA)(A;;FA;;;SY)(A;;FRFX;;;IU)");
    }

    /// 설치 훅이 등록 깃발로 이 exe 를 부르고 제거 때 같은 작업 이름을 지운다 — 한쪽만 바뀌면 등록이 안 되거나 제거 뒤에 SYSTEM 작업이 남는다.
    #[test]
    fn remote_input_task_installer_hooks_use_same_name_and_flag() {
        let hooks = include_str!("../windows/installer-hooks.nsh");
        assert!(hooks.contains(REGISTER_REMOTE_INPUT_TASK_FLAG), "installer-hooks.nsh 에 {REGISTER_REMOTE_INPUT_TASK_FLAG} 가 없다");
        assert!(
            hooks.contains(&format!(r#"/Delete /TN "{REMOTE_INPUT_TASK_NAME}" /F"#)),
            "installer-hooks.nsh 의 schtasks /Delete 작업 이름이 {REMOTE_INPUT_TASK_NAME:?} 와 다르다"
        );
    }
}
