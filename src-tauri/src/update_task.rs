//! 업데이트 권한 도우미를 띄우는 예약 작업 "Gitpervisor Update"(DOCS/windows-silent-update-design.md §5 · K1 · K8 · K10 · K11).
//!
//! 등록은 설치 프로그램(이미 관리자 동의를 받은 순간)이 `gitpervisor.exe --gpv-register-update-task` 로 한다. 앱(일반 권한)은
//! 작업이 있는지 보고 실행을 요청할 뿐이다 — 작업의 보안 설명자가 그 사용자에게 읽기 · 실행만 준다(K11).

use std::ffi::OsStr;
use std::path::Path;

use windows::core::{Interface, BSTR};
use windows::Win32::System::TaskScheduler::{
    IExecAction, IRegisteredTask, ITaskDefinition, ITaskFolder, TASK_ACTION_EXEC, TASK_ACTION_TYPE, TASK_CREATE_OR_UPDATE,
    TASK_LOGON_INTERACTIVE_TOKEN, TASK_LOGON_TYPE, TASK_RUNLEVEL_HIGHEST, TASK_RUNLEVEL_TYPE,
};
use windows::Win32::System::Variant::{VariantClear, VARIANT, VARIANT_0, VARIANT_0_0, VARIANT_0_0_0, VT_BSTR};

use crate::pc_care::scheduled_tasks::imp::{connect, ComGuard};
use crate::update_elevated_helper::{
    current_exe_if_under_program_files, os_string_from_wide_ptr, process_is_elevated, same_path_ignoring_case,
    with_process_token, APPLY_UPDATE_FLAG,
};

pub(crate) const UPDATE_TASK_NAME: &str = "Gitpervisor Update";
const REGISTER_UPDATE_TASK_FLAG: &str = "--gpv-register-update-task";

const EXIT_NOT_ELEVATED: i32 = 10;
const EXIT_TASK_SERVICE_FAILED: i32 = 40;
const EXIT_USER_SID_UNREADABLE: i32 = 41;
const EXIT_REGISTER_FAILED: i32 = 42;
const EXIT_DELETE_FAILED: i32 = 43;

fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(c),
        }
    }
    out
}

/// 작업 동작으로 쓸 수 있는 exe 경로인가. 작업 스케줄러는 Command 의 `%변수%` 를 실행하는 사용자의 환경으로 펼친다 —
/// 사용자가 그 변수를 바꿔 엉뚱한 exe 를 관리자 권한으로 띄우게 하는 알려진 구멍이라 `%` 가 든 경로는 등록하지 않는다(§5).
fn exe_path_is_task_safe(exe: &str) -> bool {
    !exe.is_empty() && !exe.contains(['%', '"']) && !exe.chars().any(char::is_control)
}

/// §5 의 작업 정의. 트리거 없음(요청할 때만), 동작은 절대 경로 + 고정 인자. 호출자는 `exe_path_is_task_safe` 를 먼저 본다.
pub(crate) fn update_task_xml(user_sid: &str, exe_path: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Author>Gitpervisor</Author>
  </RegistrationInfo>
  <Principals>
    <Principal id="Author">
      <UserId>{sid}</UserId>
      <LogonType>InteractiveToken</LogonType>
      <RunLevel>HighestAvailable</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>4</Priority>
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
        sid = xml_escape(user_sid),
        exe = xml_escape(exe_path),
        args = APPLY_UPDATE_FLAG,
    )
}

/// K11: 관리자 · SYSTEM = 전부, 등록한 사용자 = 읽기 · 실행만(`P` = 상속 차단). 소유자를 Administrators 로 못 박는다 —
/// 소유자가 그 사용자면 일반 권한 프로세스도 소유자 자격(WRITE_DAC)으로 이 ACL 을 고쳐 쓸 수 있다.
pub(crate) fn update_task_sddl(user_sid: &str) -> String {
    format!("O:BAG:SYD:P(A;;FA;;;BA)(A;;FA;;;SY)(A;;FRFX;;;{user_sid})")
}

fn strip_quotes(s: &str) -> &str {
    s.strip_prefix('"').and_then(|t| t.strip_suffix('"')).unwrap_or(s)
}

/// 작업 정의의 첫 실행 동작 (경로, 인자). 동작이 정확히 하나의 Exec 가 아니면 None.
fn single_exec_action(def: &ITaskDefinition) -> windows::core::Result<Option<(String, String)>> {
    // SAFETY: 유효한 COM 인터페이스에 대한 조회 호출. BSTR 은 Drop 이 해제한다.
    unsafe {
        let actions = def.Actions()?;
        let mut count = 0;
        actions.Count(&mut count)?;
        if count != 1 {
            return Ok(None);
        }
        let first = actions.get_Item(1)?;
        let mut ty = TASK_ACTION_TYPE::default();
        first.Type(&mut ty)?;
        if ty != TASK_ACTION_EXEC {
            return Ok(None);
        }
        let exec: IExecAction = first.cast()?;
        let (mut path, mut args) = (BSTR::new(), BSTR::new());
        exec.Path(&mut path)?;
        exec.Arguments(&mut args)?;
        Ok(Some((path.to_string(), args.to_string())))
    }
}

/// 이미 등록된 작업의 동작 · 주체가 지금 등록하려는 것과 같은가. 같으면 손대지 않는다 — 조용한 업데이트 중에는 이 작업이
/// 실행 중인 채로 설치 프로그램이 등록 훅을 부른다(§5).
fn registered_task_matches(task: &IRegisteredTask, user_sid: &str, exe: &str) -> windows::core::Result<bool> {
    // SAFETY: 유효한 COM 인터페이스에 대한 조회 호출.
    unsafe {
        let def = task.Definition()?;
        let principal = def.Principal()?;
        let mut user = BSTR::new();
        principal.UserId(&mut user)?;
        let mut logon = TASK_LOGON_TYPE::default();
        principal.LogonType(&mut logon)?;
        let mut level = TASK_RUNLEVEL_TYPE::default();
        principal.RunLevel(&mut level)?;
        let Some((path, args)) = single_exec_action(&def)? else { return Ok(false) };
        Ok(user.to_string().eq_ignore_ascii_case(user_sid)
            && logon == TASK_LOGON_INTERACTIVE_TOKEN
            && level == TASK_RUNLEVEL_HIGHEST
            && same_path_ignoring_case(Path::new(strip_quotes(&path)), Path::new(exe))
            && args == APPLY_UPDATE_FLAG)
    }
}

fn is_not_found(e: &windows::core::Error) -> bool {
    // ERROR_FILE_NOT_FOUND · ERROR_PATH_NOT_FOUND 의 HRESULT — 작업이 없을 때 GetTask · DeleteTask 가 돌려준다.
    matches!(e.code().0 as u32, 0x8007_0002 | 0x8007_0003)
}

fn root_folder() -> windows::core::Result<ITaskFolder> {
    let svc = connect()?;
    // SAFETY: 연결된 서비스에 대한 조회 호출.
    unsafe { svc.GetFolder(&BSTR::from("\\")) }
}

/// 작업이 없으면 Ok(None).
fn get_update_task(root: &ITaskFolder) -> windows::core::Result<Option<IRegisteredTask>> {
    // SAFETY: 유효한 폴더 인터페이스, BSTR 은 호출 동안 산다.
    match unsafe { root.GetTask(&BSTR::from(UPDATE_TASK_NAME)) } {
        Ok(task) => Ok(Some(task)),
        Err(e) if is_not_found(&e) => Ok(None),
        Err(e) => Err(e),
    }
}

fn delete_update_task(root: &ITaskFolder) -> windows::core::Result<()> {
    // SAFETY: 유효한 폴더 인터페이스, BSTR 은 호출 동안 산다.
    match unsafe { root.DeleteTask(&BSTR::from(UPDATE_TASK_NAME), 0) } {
        Err(e) if !is_not_found(&e) => Err(e),
        _ => Ok(()),
    }
}

/// VT_BSTR VARIANT — windows 0.61 의 VARIANT 에는 문자열 변환도 Drop 도 없어 VariantClear 로 짝을 맞춘다.
struct BstrVariant(VARIANT);

impl BstrVariant {
    fn new(s: &str) -> Self {
        Self(VARIANT {
            Anonymous: VARIANT_0 {
                Anonymous: std::mem::ManuallyDrop::new(VARIANT_0_0 {
                    vt: VT_BSTR,
                    wReserved1: 0,
                    wReserved2: 0,
                    wReserved3: 0,
                    Anonymous: VARIANT_0_0_0 { bstrVal: std::mem::ManuallyDrop::new(BSTR::from(s)) },
                }),
            },
        })
    }
}

impl Drop for BstrVariant {
    fn drop(&mut self) {
        // SAFETY: new 가 VT_BSTR 로 채운 VARIANT 다 — VariantClear 가 BSTR 을 해제한다.
        // 실패는 VT 가 잘못됐을 때뿐이고 여기선 생기지 않는다 — 생겨도 문자열 하나가 새는 것이라 버린다.
        let _ = unsafe { VariantClear(&mut self.0) };
    }
}

fn register_update_task(root: &ITaskFolder, user_sid: &str, exe: &str) -> windows::core::Result<()> {
    let sddl = BstrVariant::new(&update_task_sddl(user_sid));
    let empty = VARIANT::default();
    // SAFETY: 유효한 폴더 인터페이스, 인자 BSTR · VARIANT 는 호출 동안 산다. 사용자 · 암호는 비워 XML 의 주체를 쓴다.
    unsafe {
        root.RegisterTask(
            &BSTR::from(UPDATE_TASK_NAME),
            &BSTR::from(update_task_xml(user_sid, exe)),
            TASK_CREATE_OR_UPDATE.0,
            &empty,
            &empty,
            TASK_LOGON_INTERACTIVE_TOKEN,
            &sddl.0,
        )
    }
    .map(|_| ())
}

fn current_user_sid() -> Option<String> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
    use windows_sys::Win32::Security::{GetTokenInformation, TokenUser, TOKEN_USER};
    with_process_token(|token| {
        let mut len = 0u32;
        // SAFETY: 크기만 묻는 호출(버퍼 null · 길이 0) — 실패하고 필요한 길이를 len 에 쓴다.
        unsafe { GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &mut len) };
        if (len as usize) < std::mem::size_of::<TOKEN_USER>() {
            return None;
        }
        let mut buf = vec![0u64; (len as usize).div_ceil(8)];
        // SAFETY: buf 는 len 바이트 이상이고 8바이트 정렬이다.
        if unsafe { GetTokenInformation(token, TokenUser, buf.as_mut_ptr().cast(), len, &mut len) } == 0 {
            return None;
        }
        // SAFETY: 성공한 TokenUser 질의는 버퍼 앞에 TOKEN_USER 를 둔다(SID 는 같은 버퍼 안을 가리킨다).
        let sid = unsafe { (*buf.as_ptr().cast::<TOKEN_USER>()).User.Sid };
        let mut raw: windows_sys::core::PWSTR = std::ptr::null_mut();
        // SAFETY: sid 는 buf 가 사는 동안 유효하다.
        if unsafe { ConvertSidToStringSidW(sid, &mut raw) } == 0 || raw.is_null() {
            return None;
        }
        // SAFETY: 성공한 ConvertSidToStringSidW 는 NUL 로 끝나는 문자열을 LocalAlloc 으로 준다 — 읽은 뒤 한 번 LocalFree.
        let text = unsafe {
            let text = os_string_from_wide_ptr(raw);
            LocalFree(raw.cast());
            text
        };
        text.into_string().ok()
    })
}

/// 앱 진입점(lib.rs run)이 가장 먼저 부른다. `--gpv-register-update-task` 로 띄워진 경우에만 Some(종료 코드).
pub(crate) fn run_update_task_registrar() -> Option<i32> {
    // args_os: run_update_elevated_helper 와 같은 이유(UTF-16 이 깨진 인자에서 args() 가 패닉한다).
    if std::env::args_os().nth(1).as_deref() != Some(OsStr::new(REGISTER_UPDATE_TASK_FLAG)) {
        return None;
    }
    Some(register_update_task_as_admin())
}

fn register_update_task_as_admin() -> i32 {
    if !process_is_elevated() {
        return EXIT_NOT_ELEVATED;
    }
    let Ok(_com) = ComGuard::init() else { return EXIT_TASK_SERVICE_FAILED };
    let Ok(root) = root_folder() else { return EXIT_TASK_SERVICE_FAILED };
    let exe = current_exe_if_under_program_files()
        .and_then(|p| p.to_str().map(str::to_string))
        .filter(|p| exe_path_is_task_safe(p));
    let Some(exe) = exe else {
        // K10: 사용자가 쓸 수 있는 곳의 exe 를 관리자 권한으로 띄우는 작업은 두지 않는다 — 옛 등록이 남아 있으면 지운다.
        return match delete_update_task(&root) {
            Ok(()) => 0,
            Err(_) => EXIT_DELETE_FAILED,
        };
    };
    let Some(sid) = current_user_sid() else { return EXIT_USER_SID_UNREADABLE };
    // 기존 작업을 읽지 못하면(손상 · 권한) 다시 등록해 덮는다 — 비교는 건너뛰기 위한 최적화일 뿐이다.
    if let Ok(Some(task)) = get_update_task(&root) {
        if registered_task_matches(&task, &sid, &exe).unwrap_or(false) {
            return 0;
        }
    }
    match register_update_task(&root, &sid, &exe) {
        Ok(()) => 0,
        Err(_) => EXIT_REGISTER_FAILED,
    }
}

/// 조용한 경로가 있는가(일반 권한에서 부른다): 작업이 등록돼 있고, 그 동작의 실행 파일이 지금 도는 exe 와 같은 경로이며,
/// 그 exe 가 Program Files 아래다(K10).
pub(crate) fn update_task_is_available() -> bool {
    let Some(exe) = current_exe_if_under_program_files() else { return false };
    let registered = (|| -> windows::core::Result<Option<String>> {
        let _com = ComGuard::init()?;
        let Some(task) = get_update_task(&root_folder()?)? else { return Ok(None) };
        // SAFETY: 유효한 COM 인터페이스에 대한 조회 호출.
        let def = unsafe { task.Definition() }?;
        Ok(single_exec_action(&def)?.map(|(path, _)| path))
    })();
    match registered {
        Ok(Some(path)) => same_path_ignoring_case(Path::new(strip_quotes(&path)), &exe),
        Ok(None) => false,
        Err(e) => {
            // 작업을 읽지 못하면 권한 창 경로로 간다 — 그쪽은 늘 열려 있으니 false 가 안전한 답이다.
            log::warn!("[update] cannot read scheduled task {UPDATE_TASK_NAME:?}: {e}");
            false
        }
    }
}

/// 작업에 실행을 요청만 한다(일반 권한). 결과(도우미의 result.json)를 기다리는 것은 호출자의 몫이다.
pub(crate) fn update_task_run() -> Result<(), String> {
    let fail = |step: &str, e: windows::core::Error| format!("scheduled task {UPDATE_TASK_NAME:?}: {step} failed: {e}");
    let _com = ComGuard::init().map_err(|e| fail("COM init", e))?;
    let root = root_folder().map_err(|e| fail("connect", e))?;
    let task = get_update_task(&root)
        .map_err(|e| fail("open", e))?
        .ok_or_else(|| format!("scheduled task {UPDATE_TASK_NAME:?} is not registered"))?;
    // SAFETY: 유효한 작업 인터페이스, 빈 VARIANT = 실행 인자 없음.
    unsafe { task.Run(&VARIANT::default()) }.map_err(|e| fail("run", e))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SID: &str = "S-1-5-21-1111111111-2222222222-3333333333-1001";

    #[test]
    fn update_task_xml_has_fixed_principal_and_action() {
        let exe = r"C:\Program Files\Gitpervisor\gitpervisor.exe";
        let xml = update_task_xml(SID, exe);
        assert!(!xml.contains('%'), "작업 정의에 환경변수가 들어가면 안 된다");
        assert_eq!(xml.matches(exe).count(), 1);
        assert!(xml.contains(&format!("<Command>{exe}</Command>")));
        assert!(xml.contains("<Arguments>--gpv-apply-update</Arguments>"));
        assert!(xml.contains(&format!("<UserId>{SID}</UserId>")));
        assert!(xml.contains("<LogonType>InteractiveToken</LogonType>"));
        assert!(xml.contains("<RunLevel>HighestAvailable</RunLevel>"));
        assert!(xml.contains("<MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>"));
        // 기본값 7 은 '보통 미만' 우선순위다 — 설치 프로그램과 그것이 다시 켜는 앱이 물려받는다.
        assert!(xml.contains("<Priority>4</Priority>"));
        assert!(xml.contains("<DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>"));
        assert!(xml.contains("<StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>"));
        assert!(xml.contains("<ExecutionTimeLimit>PT0S</ExecutionTimeLimit>"));
        assert!(!xml.contains("<Triggers"), "트리거 없음 — 요청할 때만 돈다");
    }

    #[test]
    fn update_task_xml_escapes_paths() {
        let xml = update_task_xml(SID, r"C:\Program Files\A&B <x>\gitpervisor.exe");
        assert!(xml.contains(r"<Command>C:\Program Files\A&amp;B &lt;x&gt;\gitpervisor.exe</Command>"));
        assert!(!xml.contains("A&B"));
    }

    #[test]
    fn update_task_exe_path_safety() {
        assert!(exe_path_is_task_safe(r"C:\Program Files\Gitpervisor\gitpervisor.exe"));
        assert!(!exe_path_is_task_safe(r"C:\Program Files\%TEMP%\gitpervisor.exe"));
        assert!(!exe_path_is_task_safe(r#"C:\Program Files\"x"\gitpervisor.exe"#));
        assert!(!exe_path_is_task_safe("C:\\Program Files\\a\nb\\gitpervisor.exe"));
        assert!(!exe_path_is_task_safe(""));
    }

    #[test]
    fn update_task_sddl_grants_user_read_execute_only() {
        assert_eq!(update_task_sddl(SID), format!("O:BAG:SYD:P(A;;FA;;;BA)(A;;FA;;;SY)(A;;FRFX;;;{SID})"));
    }

    /// 설치 훅(installer-hooks.nsh)이 등록 깃발로 이 exe 를 부르고, 제거 때 같은 작업 이름을 schtasks 로 지운다 — 한쪽만
    /// 바뀌면 등록이 안 되거나 제거 뒤에 관리자 권한 작업이 남는다.
    #[test]
    fn update_task_installer_hooks_use_same_name_and_flag() {
        let hooks = include_str!("../windows/installer-hooks.nsh");
        assert!(hooks.contains(REGISTER_UPDATE_TASK_FLAG), "installer-hooks.nsh 에 {REGISTER_UPDATE_TASK_FLAG} 가 없다");
        assert!(
            hooks.contains(&format!(r#"/Delete /TN "{UPDATE_TASK_NAME}" /F"#)),
            "installer-hooks.nsh 의 schtasks /Delete 작업 이름이 {UPDATE_TASK_NAME:?} 와 다르다"
        );
    }

    #[test]
    fn update_task_strip_quotes() {
        assert_eq!(strip_quotes(r#""C:\a b\g.exe""#), r"C:\a b\g.exe");
        assert_eq!(strip_quotes(r"C:\a b\g.exe"), r"C:\a b\g.exe");
        assert_eq!(strip_quotes("\""), "\"");
    }
}
