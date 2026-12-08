# 만들어 둔 시험 VM 하나에서 실기 전체를 차례로 돌린다(VM 만들기 · 준비물은 vm-create.ps1 머리 주석).
#
#   powershell -ExecutionPolicy Bypass -File F:\gitpervisor\scripts\update-test\vm-run-all.ps1 -Os win11
#
# 깨끗한 OS 체크포인트 'clean' 에서 시작한다 — 없으면 지금 상태를 그 이름으로 남기고, 있으면 그리로 되돌린다(다시 돌려도 같은 출발점).
# 흐름: 시험 판 넣기(vm-push) → N 설치 → Env · TaskInfo · ProbeUnelevated · Forged → 체크포인트 'installed-n'
#       → SilentUpdate(앱 흉내) · TaskInfo · ProbeUnelevated → 'installed-n' 으로 되돌림
#       → LaunchApp · RealButton(앱 설정 화면의 실제 버튼) · TaskInfo · ProbeUnelevated · Imports → 'installed-n' 으로 되돌림
#       → 작업 지우기 · LaunchApp · UacDecline(권한 창 거절) · UacAccept(승인) · TaskInfo · ProbeUnelevated
# N 설치는 PowerShell Direct 의 승격된 세션에서 /S 로 한다 — 첫 설치의 UAC 클릭 자체는 재지 않는다(설치 훅이 받는 것은 같은
# 사용자의 관리자 토큰이라 작업 등록은 같다).
# 결과: 화면 + <Www 의 부모>\results\<os>-<시각>.log, 끝에 PASS/FAIL 요약.
param(
    [Parameter(Mandatory = $true)]
    [ValidateSet('win11', 'win10', 'srv2022', 'srv2025')]
    [string]$Os,
    [string]$Www = 'F:\gpv-update-test\www'
)

$ErrorActionPreference = 'Stop'

$vm = "gpv-$Os"
$cred = New-Object PSCredential("GPV-$($Os.ToUpperInvariant())\gpv", (ConvertTo-SecureString 'gpv-test-1' -AsPlainText -Force))
$log = Join-Path (Split-Path -Parent $Www) "results\$Os-$(Get-Date -Format yyyyMMdd-HHmmss).log"
New-Item -ItemType Directory -Force -Path (Split-Path -Parent $log) | Out-Null

function Write-Run([string]$Text) {
    Write-Host $Text
    Add-Content -LiteralPath $log -Value $Text -Encoding UTF8
}

function Wait-VmLogon {
    $deadline = (Get-Date).AddMinutes(10)
    while ($true) {
        try {
            $user = Invoke-Command -VMName $vm -Credential $cred -ErrorAction Stop -ScriptBlock { (Get-CimInstance Win32_ComputerSystem).UserName }
            if ($user -like '*\gpv') { return }
        } catch {
            # 되돌린 직후 · 부팅 중에는 PowerShell Direct 가 아직 안 된다 — 한도까지 다시 본다.
        }
        if ((Get-Date) -gt $deadline) { throw "VM ${vm}: no gpv logon within 10 minutes" }
        Start-Sleep -Seconds 5
    }
}

function Restore-VmTo([string]$Name) {
    Restore-VMSnapshot -VMName $vm -Name $Name -Confirm:$false
    if ((Get-VM -Name $vm).State -ne 'Running') { Start-VM -Name $vm }
    Wait-VmLogon
    Write-Run "===== restored checkpoint '$Name'"
}

function Invoke-Check([string]$Step, [switch]$ViaTask) {
    Write-Run "----- $Step$(if ($ViaTask) { ' -ViaTask' })"
    # vm-checks.ps1 은 Write-Host 로 찍는다 — 정보 스트림(6)을 돌려받아야 로그에 남는다.
    $lines = Invoke-Command -VMName $vm -Credential $cred -ArgumentList $Step, ([bool]$ViaTask) -ScriptBlock {
        param($step, $viaTask)
        if ($viaTask) { C:\gpv-test\vm-checks.ps1 -Step $step -ViaTask 6>&1 } else { C:\gpv-test\vm-checks.ps1 -Step $step 6>&1 }
    }
    foreach ($l in $lines) { Write-Run "$l" }
}

# VM 의 가상 마우스 · 키보드로 입력을 보낸다(Hyper-V 장치 — VM 안에서는 실제 입력으로 보인다). $ClickCenter 는 화면 한가운데를
# 누르고, $Key 는 가상 키 코드를 친다($Hold 는 그동안 누른 채 둘 키 — Alt = 0x12).
function Send-VmInput([switch]$ClickCenter, [int[]]$Hold = @(), [int]$Key = 0) {
    $cs = Get-CimInstance -Namespace 'root\virtualization\v2' -ClassName Msvm_ComputerSystem -Filter "ElementName='$vm'"
    if ($ClickCenter) {
        $mouse = Get-CimAssociatedInstance -InputObject $cs -ResultClassName Msvm_SyntheticMouse
        $head = Get-CimAssociatedInstance -InputObject $cs -ResultClassName Msvm_VideoHead | Select-Object -First 1
        $null = Invoke-CimMethod -InputObject $mouse -MethodName SetAbsolutePosition -Arguments @{ HorizontalPosition = [int32]($head.CurrentHorizontalResolution / 2); VerticalPosition = [int32]($head.CurrentVerticalResolution / 2) }
        $null = Invoke-CimMethod -InputObject $mouse -MethodName ClickButton -Arguments @{ ButtonIndex = [uint32]1 }
        Start-Sleep -Seconds 1
    }
    if ($Key) {
        $kb = Get-CimAssociatedInstance -InputObject $cs -ResultClassName Msvm_Keyboard
        foreach ($h in $Hold) { $null = Invoke-CimMethod -InputObject $kb -MethodName PressKey -Arguments @{ keyCode = [uint32]$h } }
        $null = Invoke-CimMethod -InputObject $kb -MethodName TypeKey -Arguments @{ keyCode = [uint32]$Key }
        foreach ($h in $Hold) { $null = Invoke-CimMethod -InputObject $kb -MethodName ReleaseKey -Arguments @{ keyCode = [uint32]$h } }
        Start-Sleep -Seconds 1
    }
}

# 단계를 백그라운드로 띄워 두고, VM 에 UAC 창(consent.exe)이 뜨면 호스트에서 VM 키보드로 답한다 — 보안 데스크톱의 창은
# VM 안의 프로그램이 누를 수 없다. $Hold · $Key 는 Send-VmInput 과 같다.
function Invoke-CheckAnsweringUac([string]$Step, [int[]]$Hold, [int]$Key) {
    Write-Run "----- $Step (UAC prompt answered from the host through the VM keyboard)"
    # 먼저 앱을 전경 창으로 만든다. 단계는 버튼을 CDP 로 누르는데(실제 입력이 아니다) 전경이 아닌 프로그램이 승격을 요청하면
    # Windows 11 은 권한 창을 띄우지 않고 작업 표시줄에서 깜빡이게만 한다(2026-12-08: 첫 로그온의 시작 메뉴가 열린 채였다).
    # Esc 로 시작 메뉴를 닫고 앱 창 한가운데(빈 자리)를 실제 마우스로 누른다.
    Send-VmInput -Key 0x1B
    Send-VmInput -ClickCenter
    $job = Invoke-Command -VMName $vm -Credential $cred -AsJob -ArgumentList $Step -ScriptBlock { param($step) C:\gpv-test\vm-checks.ps1 -Step $step 6>&1 }
    $deadline = (Get-Date).AddMinutes(6)
    $answered = $false
    while (-not $answered -and $job.State -eq 'Running' -and (Get-Date) -lt $deadline) {
        $up = Invoke-Command -VMName $vm -Credential $cred -ScriptBlock { [bool](Get-Process -Name consent -ErrorAction SilentlyContinue) }
        if (-not $up) { Start-Sleep -Seconds 1; continue }
        # 창이 떠 있는 동안의 앱 · 원격 수신 상태를 VM 안 단계가 잴 시간을 준다.
        Start-Sleep -Seconds 8
        # 권한 창이 화면에 떠도 활성 창이 아니면 키를 받지 않는다(2026-12-08 Server 2022: Esc · Enter 가 무시되고 2분 뒤 저절로
        # 닫혔다). 화면 한가운데(창의 본문 — 버튼이 없는 자리)를 한 번 눌러 활성화한 뒤 답한다.
        Send-VmInput -ClickCenter -Hold $Hold -Key $Key
        $answered = $true
    }
    Write-Run "host: UAC prompt $(if ($answered) { 'answered with the VM keyboard' } else { 'was never seen' })"
    foreach ($l in @(Receive-Job -Job $job -Wait -AutoRemoveJob)) { Write-Run "$l" }
}

$latest = Get-Content -LiteralPath (Join-Path $Www 'latest.json') -Raw | ConvertFrom-Json
$latestVersion = [Version]$latest.version
$n = Get-ChildItem -LiteralPath $Www -Filter 'Gitpervisor_*_x64-setup.exe' |
    Where-Object { $_.Name -match '^Gitpervisor_(\d+\.\d+\.\d+)_x64-setup\.exe$' -and [Version]$Matches[1] -lt $latestVersion } |
    Sort-Object { [Version]($_.Name -replace '^Gitpervisor_|_x64-setup\.exe$', '') } | Select-Object -Last 1
if (-not $n) { throw "no installer older than latest.json ($latestVersion) in $Www" }
Write-Run "===== ${vm}: N=$($n.Name) -> N+1=$latestVersion   log=$log"

if ((Get-VM -Name $vm).State -ne 'Running') { Start-VM -Name $vm }
Wait-VmLogon
if (Get-VMSnapshot -VMName $vm -Name 'clean' -ErrorAction SilentlyContinue) {
    Restore-VmTo 'clean'
    # 지난 회차의 가지 — 'clean' 으로 되돌린 뒤라 지금 디스크 사슬에 없어 병합 없이 지워진다.
    Get-VMSnapshot -VMName $vm | Where-Object { $_.Name -ne 'clean' } | Remove-VMSnapshot
} else {
    Checkpoint-VM -Name $vm -SnapshotName 'clean'
    Write-Run "===== saved checkpoint 'clean'"
}

& (Join-Path $PSScriptRoot 'vm-push.ps1') -Os $Os -Www $Www

Write-Run "----- install $($n.Name) (/S, elevated PowerShell Direct session)"
$installed = Invoke-Command -VMName $vm -Credential $cred -ArgumentList $n.Name -ScriptBlock {
    param($name)
    $sw = [Diagnostics.Stopwatch]::StartNew()
    $p = Start-Process -FilePath "C:\gpv-test\www\$name" -ArgumentList '/S' -Wait -PassThru
    $exe = 'C:\Program Files\Gitpervisor\gitpervisor.exe'
    "installer exit=$($p.ExitCode) after $([int]$sw.Elapsed.TotalSeconds)s, installed=$(if (Test-Path $exe) { (Get-Item $exe).VersionInfo.ProductVersion } else { 'NOT INSTALLED' })"
}
Write-Run "$installed"
if ($installed -match 'NOT INSTALLED') { throw 'N did not install' }

Invoke-Check Env
Invoke-Check TaskInfo
Invoke-Check ProbeUnelevated -ViaTask
Invoke-Check Forged -ViaTask
Checkpoint-VM -Name $vm -SnapshotName 'installed-n'
Write-Run "===== saved checkpoint 'installed-n'"

Invoke-Check SilentUpdate -ViaTask
Invoke-Check TaskInfo
Invoke-Check ProbeUnelevated -ViaTask

Restore-VmTo 'installed-n'
Invoke-Check LaunchApp -ViaTask
Invoke-Check RealButton
Invoke-Check TaskInfo
Invoke-Check ProbeUnelevated -ViaTask
Invoke-Check Imports

# 권한 창 경로(설계 §4.2 · 실기 4): 작업이 없는 PC 에서 거절(Esc) → 앱 · 원격 수신이 그대로인가 → 승인(Alt+Y) → 업데이트가 끝나고
# 설치 훅이 작업을 다시 등록하는가.
Restore-VmTo 'installed-n'
Write-Run "delete the update task: $(Invoke-Command -VMName $vm -Credential $cred -ScriptBlock { (schtasks.exe /Delete /TN 'Gitpervisor Update' /F 2>&1 | Out-String).Trim() -replace '[^\x20-\x7E]', '?' })"
Invoke-Check LaunchApp -ViaTask
Invoke-CheckAnsweringUac UacDecline @() 0x1B
Invoke-CheckAnsweringUac UacAccept @(0x12) 0x59
Invoke-Check TaskInfo
Invoke-Check ProbeUnelevated -ViaTask

$verdicts = @(Get-Content -LiteralPath $log -Encoding UTF8 | Where-Object { $_ -match '^(PASS|FAIL|INVALID|ERROR)\b' })
$bad = @($verdicts | Where-Object { $_ -notmatch '^PASS' })
Write-Run ''
Write-Run "===== $vm summary: $(@($verdicts | Where-Object { $_ -match '^PASS' }).Count) PASS, $($bad.Count) not PASS"
foreach ($b in $bad) { Write-Run $b }
