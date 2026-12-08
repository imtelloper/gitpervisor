//! Hyper-V(타이틀바 기능 모음) — 이 PC의 VM 목록 · 전원 조작 · 콘솔(vmconnect) 열기.
//! Windows 이고 Hyper-V 가 켜져 있을 때만 버튼이 보인다(`hyperv_available`). 다른 OS 에선 늘 "없음"이다.
//!
//! PowerShell Hyper-V 모듈을 쓴다 — WMI(root\virtualization\v2)를 직접 부르는 것보다 짧고, 권한 오류 문장도
//! Windows 가 현지화해 준다. 관리자 권한 없이 돌린다: 사용자가 "Hyper-V Administrators" 그룹이면 그대로 되고,
//! 아니면 Get-VM 이 낸 권한 오류를 그대로 보여 준다.

use serde::{Deserialize, Serialize};

use crate::error::{ErrorCode, IpcError};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum HyperVVmState {
    Running,
    Off,
    Saved,
    Paused,
    Starting,
    Stopping,
    Saving,
    Pausing,
    Resuming,
    /// Reset · *Critical · FastSaved 등 — 드물고 버튼 분기가 따로 필요 없다.
    #[serde(other)]
    Other,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct HyperVVm {
    pub id: String,
    pub name: String,
    pub state: HyperVVmState,
    pub cpu_usage: u32,
    pub memory_assigned_mb: u64,
    pub uptime_secs: u64,
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum HyperVAction {
    Start,
    /// 게스트 OS 종료(통합 서비스 필요). -Force 는 "저장 안 된 데이터" 확인 프롬프트만 건너뛴다 — -NonInteractive 라 묻지 못한다.
    Shutdown,
    /// 전원 끊기 — 게스트의 저장 안 된 데이터가 사라진다. 프런트가 먼저 확인을 받는다.
    TurnOff,
    Save,
    Pause,
    Resume,
}

fn action_cmdlet(action: HyperVAction) -> &'static str {
    match action {
        HyperVAction::Start => "Start-VM -VM $vm",
        HyperVAction::Shutdown => "Stop-VM -VM $vm -Force",
        HyperVAction::TurnOff => "Stop-VM -VM $vm -TurnOff -Force",
        HyperVAction::Save => "Save-VM -VM $vm",
        HyperVAction::Pause => "Suspend-VM -VM $vm",
        HyperVAction::Resume => "Resume-VM -VM $vm",
    }
}

/// 스크립트에 그대로 박히는 값이라 GUID 형식만 통과시킨다 — 이게 곧 명령 주입 방어다.
fn parse_vm_id(raw: &str) -> Result<String, IpcError> {
    uuid::Uuid::parse_str(raw.trim())
        .map(|u| u.hyphenated().to_string())
        .map_err(|_| IpcError::new(ErrorCode::NotFound, crate::i18n::text_tools::hyperv_bad_vm_id(raw)))
}

// stdout 은 UTF-8 로 — 기본(OEM 코드페이지)이면 한글 VM 이름 · 현지화된 오류 문장이 깨진다.
// -InputObject @(...) 는 VM 이 하나 · 없음이어도 배열로 낸다(PowerShell 5.1 에는 -AsArray 가 없다).
const LIST_TAIL: &str = r#"
  ConvertTo-Json -Compress -InputObject @(Get-VM | ForEach-Object {
    [pscustomobject]@{
      id = [string]$_.Id; name = $_.Name; state = [string]$_.State
      cpuUsage = [int]$_.CPUUsage; memoryAssignedMb = [int64]($_.MemoryAssigned / 1MB)
      uptimeSecs = [int64]$_.Uptime.TotalSeconds
    }
  })
} catch {
  ConvertTo-Json -Compress -InputObject @{ error = $_.Exception.Message }
}
"#;

fn build_script(action: Option<(&str, HyperVAction)>) -> String {
    let mut s = String::from("[Console]::OutputEncoding = [Text.Encoding]::UTF8\n$ErrorActionPreference = 'Stop'\ntry {\n");
    if let Some((id, action)) = action {
        s.push_str(&format!("  $vm = Get-VM -Id '{id}'\n  {}\n", action_cmdlet(action)));
    }
    s.push_str(LIST_TAIL);
    s
}

#[derive(Deserialize)]
#[serde(untagged)]
enum ScriptOut {
    Vms(Vec<HyperVVm>),
    Failed { error: String },
}

fn parse_script_out(raw: &str) -> Result<Vec<HyperVVm>, IpcError> {
    match serde_json::from_str::<ScriptOut>(raw.trim()) {
        Ok(ScriptOut::Vms(vms)) => Ok(vms),
        Ok(ScriptOut::Failed { error }) => Err(IpcError::new(ErrorCode::Io, error)),
        Err(e) => Err(IpcError::new(ErrorCode::Io, crate::i18n::text_tools::hyperv_bad_output(&e, raw))),
    }
}

#[cfg(windows)]
fn system32() -> std::path::PathBuf {
    std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into())).join("System32")
}

#[cfg(windows)]
async fn run_hyperv_script(script: &str, timeout_secs: u64) -> Result<Vec<HyperVVm>, IpcError> {
    use base64::Engine as _;
    let utf16: Vec<u8> = script.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
    let encoded = base64::engine::general_purpose::STANDARD.encode(utf16);
    let raw = crate::sysinfo_static::run_capture(
        "powershell.exe",
        &["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-EncodedCommand", &encoded],
        timeout_secs,
    )
    .await
    .map_err(|e| IpcError::new(ErrorCode::Io, e))?;
    parse_script_out(&raw)
}

#[cfg(not(windows))]
async fn run_hyperv_script(_script: &str, _timeout_secs: u64) -> Result<Vec<HyperVVm>, IpcError> {
    Err(IpcError::new(ErrorCode::ToolNotFound, crate::i18n::text_tools::hyperv_windows_only()))
}

/// vmms.exe 는 Hyper-V 기능을 켜야 생긴다 — 서비스 조회 없이 파일 하나로 가른다.
#[tauri::command(async)]
pub fn hyperv_available() -> Result<bool, IpcError> {
    #[cfg(windows)]
    return Ok(system32().join("vmms.exe").is_file());
    #[cfg(not(windows))]
    Ok(false)
}

#[tauri::command(async)]
pub async fn hyperv_list_vms() -> Result<Vec<HyperVVm>, IpcError> {
    run_hyperv_script(&build_script(None), 30).await
}

/// 조작 뒤 목록을 같은 PowerShell 에서 다시 읽어 돌려준다 — 프로세스 하나로 끝나고 화면이 곧바로 새 상태를 그린다.
/// 게스트 종료는 1분 넘게 걸릴 수 있어 타임아웃을 넉넉히 둔다.
#[tauri::command(async)]
pub async fn hyperv_vm_action(vm_id: String, action: HyperVAction) -> Result<Vec<HyperVVm>, IpcError> {
    let id = parse_vm_id(&vm_id)?;
    run_hyperv_script(&build_script(Some((&id, action))), 170).await
}

/// 꺼진 VM 도 연다 — vmconnect 가 제 창에서 [시작]을 묻는다. vmconnect 는 asInvoker 라 승격 없이 뜬다.
#[tauri::command(async)]
pub fn hyperv_connect(vm_id: String) -> Result<(), IpcError> {
    let id = parse_vm_id(&vm_id)?;
    #[cfg(windows)]
    {
        let mut cmd = std::process::Command::new(system32().join("vmconnect.exe"));
        cmd.args(["localhost", "-G", &id]);
        super::open::spawn_launcher(cmd, "vmconnect")
            .map_err(|e| IpcError::new(ErrorCode::Io, crate::i18n::text_tools::hyperv_connect_failed(&e)))
    }
    #[cfg(not(windows))]
    {
        let _ = id;
        Err(IpcError::new(ErrorCode::ToolNotFound, crate::i18n::text_tools::hyperv_windows_only()))
    }
}

/// Hyper-V 관리자(virtmgmt.msc) — mmc 는 승격을 요구해 CreateProcess 로는 740 이 난다. ShellExecute(run_file)가 UAC 를 띄운다.
#[tauri::command(async)]
pub fn hyperv_open_manager() -> Result<(), IpcError> {
    #[cfg(windows)]
    return super::open::run_file(&system32().join("virtmgmt.msc"));
    #[cfg(not(windows))]
    Err(IpcError::new(ErrorCode::ToolNotFound, crate::i18n::text_tools::hyperv_windows_only()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hyperv_parses_vm_list_and_unknown_state() {
        let raw = r#"[{"id":"67af1d06-d1fc-4fec-9a39-4c436ab1a737","name":"가상 머신","state":"Saved","cpuUsage":0,"memoryAssignedMb":0,"uptimeSecs":0},
                     {"id":"cdf9397c-2c68-47fe-8082-803eeb5f6a7d","name":"b","state":"RunningCritical","cpuUsage":3,"memoryAssignedMb":4096,"uptimeSecs":61}]"#;
        let vms = parse_script_out(raw).unwrap();
        assert_eq!(vms[0].state, HyperVVmState::Saved);
        assert_eq!(vms[0].name, "가상 머신");
        assert_eq!(vms[1].state, HyperVVmState::Other);
        assert_eq!(parse_script_out("[]").unwrap(), vec![]);
    }

    #[test]
    fn hyperv_script_error_becomes_ipc_error() {
        let e = parse_script_out(r#"{"error":"권한이 없습니다"}"#).unwrap_err();
        assert_eq!(e.message, "권한이 없습니다");
        assert!(parse_script_out("garbage").is_err());
    }

    #[test]
    fn hyperv_vm_id_rejects_injection() {
        assert!(parse_vm_id("x'; Remove-Item C:\\ -Recurse; '").is_err());
        assert_eq!(
            parse_vm_id(" 67AF1D06-D1FC-4FEC-9A39-4C436AB1A737 ").unwrap(),
            "67af1d06-d1fc-4fec-9a39-4c436ab1a737"
        );
        let s = build_script(Some(("67af1d06-d1fc-4fec-9a39-4c436ab1a737", HyperVAction::TurnOff)));
        assert!(s.contains("Get-VM -Id '67af1d06-d1fc-4fec-9a39-4c436ab1a737'"));
        assert!(s.contains("Stop-VM -VM $vm -TurnOff -Force"));
    }
}
