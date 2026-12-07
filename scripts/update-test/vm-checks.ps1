# 권한 창 없는 업데이트의 실기 검사 — VM 안에서 돈다(전체 순서는 vm-create.ps1 머리 주석).
# 번호는 DOCS/windows-silent-update-design.md 의 §10 실기 1~7 · §11 가정 A1~A11 · §7 위협 SU1~SU11 이다.
# 각 단계는 사실만 찍는다: PASS/FAIL/INFO 한 줄 + 근거 값. 결과는 <Root>\results\<step>-<시각>.txt 에도 남는다.
#
#   Invoke-Command -VMName gpv-win11 -Credential $c { C:\gpv-test\vm-checks.ps1 -Step <단계> [-ViaTask] }
#     Env              OS 판 · UAC · 내장 Administrator 여부 · 탐색기 · WebView2(실기 7)
#     TaskInfo         작업 XML · 주체 UserId 형식(A9) · 보안 설명자 소유자(A10) · 우선순위 · 동작 경로(§5)
#     ProbeUnelevated  일반 권한에서 작업 읽기(A1) · 고치기/지우기 거부(A2 · A10 · SU5)      -ViaTask 필수
#     Forged           위조 요청 4가지가 거절되고 앱 · 설치본이 그대로인가(실기 3 · SU1~SU3 · K3) -ViaTask 필수
#     SilentUpdate     앱이 하는 일을 흉내 내 N+1 로 조용히 업데이트(실기 1 · 2 · A1 · A3 · A8 · A9 · A11) -ViaTask 필수
#     Imports          gitpervisor.exe 의 임포트 DLL 이 설치 폴더 · System32 에 다 있는가(SU11 · 실기 7)
#
# PowerShell Direct 세션은 승격된 비대화형 세션이다. -ViaTask 는 대화형으로 로그온한 사용자(자동 로그온한 gpv)의 세션에서
# RunLevel Limited 임시 예약 작업으로 같은 단계를 다시 띄워(= UAC 로 걸러진 토큰) 그 출력을 읽어 온다.
# 이 파일은 사용자가 평소 쓰는 PC 에서 돌리지 않는다 — 작업을 실행 · 고치려 들고 설치 프로그램을 띄운다.
param(
    [ValidateSet('Env', 'TaskInfo', 'ProbeUnelevated', 'Forged', 'SilentUpdate', 'Imports')]
    [string]$Step,
    [switch]$ViaTask,
    [string]$Root = 'C:\gpv-test',
    [string]$InstallDir = 'C:\Program Files\Gitpervisor',
    [string]$ResultFile
)

$ErrorActionPreference = 'Stop'

# update_task.rs · update_elevated_helper.rs 와 같은 값 — 한쪽이 바뀌면 여기도 바꾼다.
$TaskName = 'Gitpervisor Update'
$ApplyFlag = '--gpv-apply-update'
$AppIdentifier = 'com.greathoon.gitpervisor'
$HelperWaitMs = 60000

$script:ResultFile = $null

if (-not ('GpvToken' -as [type])) {
    Add-Type -TypeDefinition @'
using System;
using System.ComponentModel;
using System.Runtime.InteropServices;
public static class GpvToken {
    [DllImport("kernel32.dll", SetLastError = true)] static extern IntPtr OpenProcess(uint access, bool inherit, int pid);
    [DllImport("advapi32.dll", SetLastError = true)] static extern bool OpenProcessToken(IntPtr process, uint access, out IntPtr token);
    [DllImport("advapi32.dll", SetLastError = true)] static extern bool GetTokenInformation(IntPtr token, int cls, out int info, int len, out int returned);
    [DllImport("kernel32.dll")] static extern bool CloseHandle(IntPtr h);
    // { TokenElevation.TokenIsElevated, TokenElevationType(1 default, 2 full, 3 limited) }
    public static int[] Query(int pid) {
        IntPtr process = OpenProcess(0x1000, false, pid); // PROCESS_QUERY_LIMITED_INFORMATION
        if (process == IntPtr.Zero) throw new Win32Exception();
        try {
            IntPtr token;
            if (!OpenProcessToken(process, 0x0008, out token)) throw new Win32Exception(); // TOKEN_QUERY
            try {
                int elevated, type, n;
                if (!GetTokenInformation(token, 20, out elevated, 4, out n)) throw new Win32Exception();
                if (!GetTokenInformation(token, 18, out type, 4, out n)) throw new Win32Exception();
                return new int[] { elevated, type };
            } finally { CloseHandle(token); }
        } finally { CloseHandle(process); }
    }
}
'@
}

# ─────────────────────────────── 출력 ───────────────────────────────

function Write-Fact([string]$Text) {
    Write-Host $Text
    if ($script:ResultFile) { Add-Content -LiteralPath $script:ResultFile -Value $Text -Encoding ASCII }
}

function Write-Verdict([bool]$Ok, [string]$Id, [string]$What, [string]$Evidence) {
    $tag = if ($Ok) { 'PASS' } else { 'FAIL' }
    Write-Fact "$tag [$Id] $What -- $Evidence"
}

function Write-Banner([string[]]$Lines) {
    Write-Fact ('#' * 78)
    foreach ($l in $Lines) { Write-Fact "##  $l" }
    Write-Fact ('#' * 78)
}

function ConvertTo-Ascii([string]$Text, [int]$Max = 200) {
    $t = ($Text -replace '[^\x20-\x7E]', '?').Trim()
    if ($t.Length -gt $Max) { $t.Substring(0, $Max) + '...' } else { $t }
}

# ─────────────────────────────── 공통 ───────────────────────────────

function Get-ProcessElevation([int]$ProcessId) {
    $q = [GpvToken]::Query($ProcessId)
    [pscustomobject]@{ Elevated = ($q[0] -ne 0); Type = $q[1] }
}

# 일반 권한(UAC 로 걸러진 토큰)이어야 의미가 있는 단계의 문지기.
function Test-UnelevatedContext([string]$StepName) {
    $e = Get-ProcessElevation $PID
    $admin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
    Write-Fact "INFO token: user=$([Environment]::UserName) elevated=$([int]$e.Elevated) elevationType=$($e.Type) (3=filtered) adminRoleActive=$admin session=$((Get-Process -Id $PID).SessionId)"
    if ($e.Elevated -or $admin) {
        Write-Fact "INVALID [$StepName] running with an elevated token -- this step proves nothing here. Rerun with -ViaTask."
        return $false
    }
    $true
}

# schtasks 같은 콘솔 도구를 stdin 을 닫은 채 돌린다 — 암호를 묻는 경로로 빠져도 기다리다 멈추지 않게 시간 한도를 둔다.
function Invoke-Native([string]$File, [string]$Arguments, [int]$TimeoutSec = 60) {
    $psi = New-Object Diagnostics.ProcessStartInfo $File, $Arguments
    $psi.UseShellExecute = $false
    $psi.RedirectStandardInput = $true
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.CreateNoWindow = $true
    $p = [Diagnostics.Process]::Start($psi)
    $p.StandardInput.Close()
    $stdout = $p.StandardOutput.ReadToEndAsync()
    $stderr = $p.StandardError.ReadToEndAsync()
    if (-not $p.WaitForExit($TimeoutSec * 1000)) {
        $p.Kill()
        return [pscustomobject]@{ Exit = -1; Output = "timed out after ${TimeoutSec}s" }
    }
    [pscustomobject]@{ Exit = $p.ExitCode; Output = ($stdout.Result + $stderr.Result) }
}

function Get-Schtasks { Join-Path ([Environment]::SystemDirectory) 'schtasks.exe' }

function Get-TaskRoot {
    $svc = New-Object -ComObject Schedule.Service
    $svc.Connect()
    $svc.GetFolder('\')
}

function Get-UpdateTask { (Get-TaskRoot).GetTask($TaskName) }

function Get-HResult($ErrorRecord) { '0x{0:X8}' -f $ErrorRecord.Exception.HResult }

# 작업이 실행 중이면 다음 실행 요청은 무시된다(MultipleInstancesPolicy IgnoreNew) — 앞 인스턴스가 끝나기를 기다린다.
function Wait-UpdateTaskIdle([int]$TimeoutSec = 60) {
    $deadline = (Get-Date).AddSeconds($TimeoutSec)
    while ((Get-UpdateTask).State -eq 4) {
        if ((Get-Date) -gt $deadline) { return $false }
        Start-Sleep -Milliseconds 500
    }
    $true
}

function Get-ExeVersion([string]$Path) {
    # 도우미와 같은 값: 고정 버전 정보(VS_FIXEDFILEINFO)의 제품 버전.
    $v = [Diagnostics.FileVersionInfo]::GetVersionInfo($Path)
    New-Object Version $v.ProductMajorPart, $v.ProductMinorPart, $v.ProductBuildPart, $v.ProductPrivatePart
}

function ConvertTo-Version4([string]$Semver) {
    $p = $Semver.Split('.')
    New-Object Version ([int]$p[0]), ([int]$p[1]), ([int]$p[2]), 0
}

function Get-InstalledExe { Join-Path $InstallDir 'gitpervisor.exe' }

function Get-AppProcesses {
    $exe = Get-InstalledExe
    @(Get-Process -Name gitpervisor -ErrorAction SilentlyContinue | Where-Object { $_.Path -and $_.Path -ieq $exe })
}

function Get-RequestDir { Join-Path ([Environment]::GetFolderPath('LocalApplicationData')) "$AppIdentifier\update" }

function Get-ResultPath { Join-Path $InstallDir 'update-staging\result.json' }

# latest.json 이 가리키는 판(N+1) — 파일 · 버전 · 서명.
function Get-LatestRelease {
    $www = Join-Path $Root 'www'
    $latest = Get-Content -LiteralPath (Join-Path $www 'latest.json') -Raw | ConvertFrom-Json
    $entry = $latest.platforms.'windows-x86_64'
    $file = Join-Path $www ([IO.Path]::GetFileName(([Uri]$entry.url).AbsolutePath))
    if (-not (Test-Path -LiteralPath $file)) { throw "latest.json points to $file which is not in $www" }
    [pscustomobject]@{ Version = (ConvertTo-Version4 $latest.version); File = $file; Signature = $entry.signature.Trim() }
}

# 설치된 판과 같은 판의 설치 파일(없으면 그보다 낮은 것 중 가장 높은 것) — 되돌리기(SU3) 재료.
function Get-SameOrOlderRelease([Version]$Installed) {
    $www = Join-Path $Root 'www'
    $candidates = foreach ($f in Get-ChildItem -LiteralPath $www -Filter 'Gitpervisor_*_x64-setup.exe') {
        if ($f.Name -match '^Gitpervisor_(\d+\.\d+\.\d+)_x64-setup\.exe$' -and (Test-Path -LiteralPath "$($f.FullName).sig")) {
            $v = ConvertTo-Version4 $Matches[1]
            if ($v -le $Installed) { [pscustomobject]@{ Version = $v; File = $f.FullName; Signature = (Get-Content -LiteralPath "$($f.FullName).sig" -Raw).Trim() } }
        }
    }
    $candidates | Sort-Object Version -Descending | Select-Object -First 1
}

# 앱이 쓰는 요청과 같은 모양: pending-setup.exe + request.json{nonce, signature}. serde 가 BOM 을 받지 않으므로 BOM 없는 UTF-8.
function Write-PendingUpdate([string]$RequestDir, [string]$InstallerPath, [byte[]]$InstallerBytes, [string]$Signature, [hashtable]$Extra) {
    New-Item -ItemType Directory -Force -Path $RequestDir | Out-Null
    $pending = Join-Path $RequestDir 'pending-setup.exe'
    if ($InstallerBytes) { [IO.File]::WriteAllBytes($pending, $InstallerBytes) } else { Copy-Item -LiteralPath $InstallerPath -Destination $pending -Force }
    $nonce = [Guid]::NewGuid().ToString()
    $body = [ordered]@{ nonce = $nonce; signature = $Signature }
    if ($Extra) { foreach ($k in $Extra.Keys) { $body[$k] = $Extra[$k] } }
    [IO.File]::WriteAllText((Join-Path $RequestDir 'request.json'), ($body | ConvertTo-Json -Compress), (New-Object Text.UTF8Encoding $false))
    $nonce
}

function Remove-PendingUpdate([string]$RequestDir) {
    foreach ($n in 'request.json', 'pending-setup.exe') {
        $p = Join-Path $RequestDir $n
        if (Test-Path -LiteralPath $p) { Remove-Item -LiteralPath $p -Force }
    }
}

# 요청을 쓰고, 일반 권한에서 schtasks /Run, 내 nonce 가 든 결과를 60초(앱의 한도)까지 읽는다.
function Invoke-HelperRun([string]$InstallerPath, [byte[]]$InstallerBytes, [string]$Signature, [hashtable]$Extra) {
    if (-not (Wait-UpdateTaskIdle)) { Write-Fact 'INFO task still running from a previous request after 60s -- this run may be ignored (IgnoreNew)' }
    $requestDir = Get-RequestDir
    $nonce = Write-PendingUpdate -RequestDir $requestDir -InstallerPath $InstallerPath -InstallerBytes $InstallerBytes -Signature $Signature -Extra $Extra
    $resultPath = Get-ResultPath
    $sw = [Diagnostics.Stopwatch]::StartNew()
    $run = Invoke-Native (Get-Schtasks) "/Run /TN `"$TaskName`""
    $outcome = 'timeout'
    $reason = ''
    if ($run.Exit -eq 0) {
        while ($sw.ElapsedMilliseconds -lt $HelperWaitMs) {
            if (Test-Path -LiteralPath $resultPath) {
                try {
                    $r = [IO.File]::ReadAllText($resultPath) | ConvertFrom-Json
                    if ($r.nonce -eq $nonce) { $outcome = $r.outcome; $reason = [string]$r.reason; break }
                } catch {
                    # 도우미가 쓰는 도중이면 깨진 JSON 이 읽힌다 — 다음 회차에 다시 읽는다(앱도 같다).
                }
            }
            Start-Sleep -Milliseconds 250
        }
    } else {
        $outcome = 'runFailed'
    }
    $elapsed = $sw.ElapsedMilliseconds
    [pscustomobject]@{
        Nonce = $nonce; RunExit = $run.Exit; RunOutput = (ConvertTo-Ascii $run.Output)
        Outcome = $outcome; Reason = $reason; ElapsedMs = $elapsed; RequestDir = $requestDir
    }
}

# ─────────────────────────────── -ViaTask ───────────────────────────────

function Invoke-ViaLimitedTask {
    $user = (Get-CimInstance Win32_ComputerSystem).UserName
    if (-not $user) { throw 'no interactive user is logged on (auto-logon failed?) -- log on as gpv in vmconnect first' }
    $resultsDir = Join-Path $Root 'results'
    New-Item -ItemType Directory -Force -Path $resultsDir | Out-Null
    $out = Join-Path $resultsDir "$Step-$(Get-Date -Format yyyyMMdd-HHmmss)-limited.txt"
    $tempTask = "gpv-check-$Step"
    $argLine = "-NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File `"$PSCommandPath`" -Step $Step -Root `"$Root`" -InstallDir `"$InstallDir`" -ResultFile `"$out`""
    $action = New-ScheduledTaskAction -Execute (Join-Path ([Environment]::SystemDirectory) 'WindowsPowerShell\v1.0\powershell.exe') -Argument $argLine
    $principal = New-ScheduledTaskPrincipal -UserId $user -LogonType Interactive -RunLevel Limited
    $settings = New-ScheduledTaskSettingsSet -ExecutionTimeLimit (New-TimeSpan -Minutes 20) -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries
    Register-ScheduledTask -TaskName $tempTask -Action $action -Principal $principal -Settings $settings -Force | Out-Null
    try {
        Write-Host "running $Step as $user (RunLevel Limited, interactive session) -> $out"
        Start-ScheduledTask -TaskName $tempTask
        $started = Get-Date
        $shown = 0
        while ($true) {
            Start-Sleep -Seconds 2
            $lines = @()
            # 안쪽 프로세스가 쓰는 중이면 읽기가 실패할 수 있다 — 다음 회차에 다시 읽는다.
            try { if (Test-Path -LiteralPath $out) { $lines = @(Get-Content -LiteralPath $out) } } catch { }
            for (; $shown -lt $lines.Count; $shown++) { Write-Host $lines[$shown] }
            if ($lines -match "^==== END $Step") { break }
            $state = (Get-ScheduledTask -TaskName $tempTask).State
            if ($state -ne 'Running' -and ((Get-Date) - $started).TotalSeconds -gt 15) {
                Write-Host "limited task is $state without END marker; LastTaskResult=$((Get-ScheduledTaskInfo -TaskName $tempTask).LastTaskResult)"
                break
            }
            if (((Get-Date) - $started).TotalMinutes -gt 20) { Write-Host 'gave up after 20 minutes'; break }
        }
    } finally {
        Unregister-ScheduledTask -TaskName $tempTask -Confirm:$false
    }
}

# ─────────────────────────────── 단계 ───────────────────────────────

function Invoke-StepEnv {
    $os = Get-CimInstance Win32_OperatingSystem
    $cv = Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion'
    Write-Fact "INFO [7] os: $(ConvertTo-Ascii $os.Caption) version=$($os.Version) build=$($cv.CurrentBuild).$($cv.UBR) displayVersion=$($cv.DisplayVersion) edition=$($cv.EditionID) installationType=$($cv.InstallationType)"
    $pol = Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System'
    Write-Fact "INFO [7] uac: EnableLUA=$($pol.EnableLUA) ConsentPromptBehaviorAdmin=$($pol.ConsentPromptBehaviorAdmin) FilterAdministratorToken=$($pol.FilterAdministratorToken)"
    $id = [Security.Principal.WindowsIdentity]::GetCurrent()
    $builtinAdmin = $id.User.Value -match '-500$'
    Write-Fact "INFO [7] user: $(ConvertTo-Ascii $id.Name) sid=$($id.User.Value) builtinAdministrator=$builtinAdmin"
    $console = (Get-CimInstance Win32_ComputerSystem).UserName
    Write-Fact "INFO [7] interactive console user: $(if ($console) { ConvertTo-Ascii $console } else { '(none)' })"
    $explorer = @(Get-Process -Name explorer -ErrorAction SilentlyContinue)
    $sessions = ($explorer | ForEach-Object { $_.SessionId } | Sort-Object -Unique) -join ','
    Write-Verdict ($explorer.Count -gt 0) '7/11.1' 'explorer.exe is running (NSIS /R relaunch needs a shell window)' "count=$($explorer.Count) sessions=$sessions"
    $wv2Key = 'SOFTWARE\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}'
    $wv2 = foreach ($k in "HKLM:\SOFTWARE\WOW6432Node\$($wv2Key.Substring(9))", "HKLM:\$wv2Key", "HKCU:\$wv2Key") {
        $pv = (Get-ItemProperty -LiteralPath $k -ErrorAction SilentlyContinue).pv
        if ($pv -and $pv -ne '0.0.0.0') { "$pv ($k)" }
    }
    Write-Fact "INFO [7] webview2 runtime: $(if ($wv2) { $wv2 -join '; ' } else { 'absent' })"
    $exe = Get-InstalledExe
    if (Test-Path -LiteralPath $exe) {
        Write-Fact "INFO installed gitpervisor.exe: $(Get-ExeVersion $exe) at $exe"
        foreach ($p in Get-AppProcesses) { Write-Fact "INFO app process pid=$($p.Id) session=$($p.SessionId)" }
    } else {
        Write-Fact "INFO gitpervisor not installed at $exe"
    }
}

function Invoke-StepTaskInfo {
    $q = Invoke-Native (Get-Schtasks) "/Query /TN `"$TaskName`" /XML"
    Write-Verdict ($q.Exit -eq 0) '5' "task '$TaskName' is registered (schtasks /Query /XML)" "exit=$($q.Exit)"
    if ($q.Exit -ne 0) { Write-Fact "INFO schtasks output: $(ConvertTo-Ascii $q.Output)"; return }
    Write-Fact '---- task XML (schtasks /Query /XML) ----'
    foreach ($l in ($q.Output -split "`r?`n")) { if ($l.Trim()) { Write-Fact (ConvertTo-Ascii $l 400) } }
    Write-Fact '---- end XML ----'

    $task = Get-UpdateTask
    $def = $task.Definition
    $userId = [string]$def.Principal.UserId
    $isSid = $userId -match '^S-1-\d+(-\d+)+$'
    $display = $userId
    if ($isSid) { try { $display = (New-Object Security.Principal.SecurityIdentifier $userId).Translate([Security.Principal.NTAccount]).Value } catch { $display = '(unresolvable)' } }
    Write-Verdict $isSid 'A9' 'COM Principal.UserId comes back as a SID (registrar compares it to the SID it registered)' "UserId=$userId account=$(ConvertTo-Ascii $display)"
    Write-Fact "INFO principal: LogonType=$($def.Principal.LogonType) (3=InteractiveToken) RunLevel=$($def.Principal.RunLevel) (1=Highest)"
    Write-Verdict ($def.Principal.LogonType -eq 3 -and $def.Principal.RunLevel -eq 1) '5' 'principal is InteractiveToken + HighestAvailable' "LogonType=$($def.Principal.LogonType) RunLevel=$($def.Principal.RunLevel)"

    # 작업의 보안 설명자는 IRegisteredTask 에 있다(소유자 | 그룹 | DACL = 7).
    $sddl = $task.GetSecurityDescriptor(7)
    Write-Fact "INFO security descriptor: $sddl"
    Write-Verdict ($sddl -match '^O:BA') 'A10' 'task owner is BUILTIN\Administrators (O:BA)' "sddl=$sddl"
    $raw = New-Object Security.AccessControl.RawSecurityDescriptor $sddl
    $writeBits = 0x2 -bor 0x4 -bor 0x10 -bor 0x100 -bor 0x10000 -bor 0x40000 -bor 0x80000 -bor 0x10000000 -bor 0x40000000
    $userAces = @($raw.DiscretionaryAcl | Where-Object { $_.SecurityIdentifier.Value -eq $userId })
    $userMask = 0
    foreach ($a in $userAces) { $userMask = $userMask -bor $a.AccessMask }
    Write-Verdict ($userAces.Count -gt 0 -and ($userMask -band $writeBits) -eq 0) 'K11' 'the registering user has read/execute only on the task' ("userAces={0} mask=0x{1:X8}" -f $userAces.Count, $userMask)
    $others = @($raw.DiscretionaryAcl | Where-Object { $_.SecurityIdentifier.Value -notin @($userId, 'S-1-5-32-544', 'S-1-5-18') })
    Write-Verdict ($others.Count -eq 0) 'K11' 'no ACE for anyone other than Administrators, SYSTEM, the user' "others=$(($others | ForEach-Object { $_.SecurityIdentifier.Value }) -join ',')"

    [xml]$x = $task.Xml
    $priority = $x.Task.Settings.Priority
    Write-Verdict ($priority -eq '4') '5' 'task priority is 4 (normal; default 7 is below normal)' "Priority=$priority"
    $execs = @($x.Task.Actions.Exec)
    $command = if ($execs.Count -eq 1) { [string]$execs[0].Command } else { '' }
    $arguments = if ($execs.Count -eq 1) { [string]$execs[0].Arguments } else { '' }
    $expected = Get-InstalledExe
    $commandOk = $execs.Count -eq 1 -and $command.Trim('"') -ieq $expected -and $command -notmatch '%' -and $arguments -eq $ApplyFlag
    Write-Verdict $commandOk '5/SU5' 'single Exec action = absolute install path, no env vars, fixed flag' "count=$($execs.Count) command=$command arguments=$arguments"
    Write-Fact "INFO settings: MultipleInstancesPolicy=$($x.Task.Settings.MultipleInstancesPolicy) DisallowStartIfOnBatteries=$($x.Task.Settings.DisallowStartIfOnBatteries) StopIfGoingOnBatteries=$($x.Task.Settings.StopIfGoingOnBatteries) ExecutionTimeLimit=$($x.Task.Settings.ExecutionTimeLimit) triggers=$(@($x.Task.Triggers.ChildNodes | Where-Object { $_ }).Count)"
    Write-Fact "INFO last run: LastRunTime=$($task.LastRunTime) LastTaskResult=$($task.LastTaskResult) State=$($task.State)"
}

function Invoke-StepProbeUnelevated {
    if (-not (Test-UnelevatedContext 'ProbeUnelevated')) { return }
    $schtasks = Get-Schtasks
    $sid = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
    $notepad = Join-Path ([Environment]::SystemDirectory) 'notepad.exe'

    $read = Invoke-Native $schtasks "/Query /TN `"$TaskName`" /XML"
    Write-Verdict ($read.Exit -eq 0) 'A1' 'unelevated process can read the task (schtasks /Query /XML)' "exit=$($read.Exit)"
    try {
        $task = Get-UpdateTask
        $xmlBefore = $task.Xml
        $sdBefore = $task.GetSecurityDescriptor(7)
        Write-Verdict $true 'A1' 'unelevated process can open the task over COM' "state=$($task.State)"
    } catch {
        Write-Verdict $false 'A1' 'unelevated process can open the task over COM' "hr=$(Get-HResult $_)"
        return
    }
    Write-Fact 'INFO running the task from an unelevated process is measured in Forged / SilentUpdate (A1)'

    $broken = @()
    $change = Invoke-Native $schtasks "/Change /TN `"$TaskName`" /TR $notepad" 30
    Write-Verdict ($change.Exit -ne 0) 'A2' 'schtasks /Change /TR is refused' "exit=$($change.Exit) out=$($change.Output | ForEach-Object { ConvertTo-Ascii $_ 120 })"
    if ($change.Exit -eq 0) { $broken += 'schtasks /Change' }

    try {
        $def = $task.Definition
        $def.Actions.Item(1).Path = $notepad
        $null = (Get-TaskRoot).RegisterTaskDefinition($TaskName, $def, 6, $null, $null, 3)
        Write-Verdict $false 'A2' 'COM RegisterTaskDefinition (overwrite same name) is refused' 'call SUCCEEDED'
        $broken += 'RegisterTaskDefinition'
    } catch {
        Write-Verdict $true 'A2' 'COM RegisterTaskDefinition (overwrite same name) is refused' "hr=$(Get-HResult $_)"
    }

    $grabbed = $sdBefore -replace "\(A;;[^;]*;;;$([regex]::Escape($sid))\)", "(A;;FA;;;$sid)"
    if ($grabbed -eq $sdBefore) { $grabbed = "O:BAG:SYD:P(A;;FA;;;BA)(A;;FA;;;SY)(A;;FA;;;$sid)" }
    try {
        (Get-UpdateTask).SetSecurityDescriptor($grabbed, 0)
        Write-Verdict $false 'A10' 'COM SetSecurityDescriptor (grant self full access) is refused' 'call SUCCEEDED'
        $broken += 'SetSecurityDescriptor'
    } catch {
        Write-Verdict $true 'A10' 'COM SetSecurityDescriptor (grant self full access) is refused' "hr=$(Get-HResult $_)"
    }

    $taskFile = Join-Path ([Environment]::SystemDirectory) "Tasks\$TaskName"
    try {
        $fs = [IO.File]::Open($taskFile, 'Open', 'ReadWrite', 'ReadWrite')
        $fs.Dispose()
        Write-Verdict $false 'SU5' "task file $taskFile cannot be opened for write" 'open for write SUCCEEDED'
        $broken += 'task file write'
    } catch {
        Write-Verdict $true 'SU5' "task file $taskFile cannot be opened for write" (ConvertTo-Ascii $_.Exception.GetType().Name)
    }

    # 지우기는 마지막 — 성공하면 그 뒤로 잴 것이 없다.
    $delete = Invoke-Native $schtasks "/Delete /TN `"$TaskName`" /F" 30
    Write-Verdict ($delete.Exit -ne 0) 'A2' 'schtasks /Delete is refused' "exit=$($delete.Exit) out=$($delete.Output | ForEach-Object { ConvertTo-Ascii $_ 120 })"
    if ($delete.Exit -eq 0) { $broken += 'schtasks /Delete' }

    try {
        $after = Get-UpdateTask
        $same = ($after.Xml -eq $xmlBefore) -and ($after.GetSecurityDescriptor(7) -eq $sdBefore)
        Write-Verdict $same 'A2' 'task definition and security descriptor unchanged after the attempts' "xmlSame=$($after.Xml -eq $xmlBefore) sdSame=$($after.GetSecurityDescriptor(7) -eq $sdBefore)"
        if (-not $same) { $broken += 'definition changed' }
    } catch {
        Write-Verdict $false 'A2' 'task still exists after the attempts' "hr=$(Get-HResult $_)"
        $broken += 'task gone'
    }

    if ($broken.Count -gt 0) {
        Write-Banner @(
            'FAIL: A2 IS BROKEN -- an unelevated process changed the update task.',
            "succeeded: $($broken -join ', ')",
            'The silent update path is a hole as designed (design doc 10/U2: drop it).',
            'The task may now be damaged. Restore it by rerunning the installer (UAC).'
        )
    } else {
        Write-Fact 'PASS [A1/A2] summary: readable, and every modify/delete attempt was refused'
    }
}

function Invoke-StepForged {
    if (-not (Test-UnelevatedContext 'Forged')) { return }
    $exe = Get-InstalledExe
    $installed = Get-ExeVersion $exe
    $latest = Get-LatestRelease
    $older = Get-SameOrOlderRelease $installed
    if (-not $older) { throw "no installer in $Root\www with version <= installed $installed (needed for the rollback case)" }
    Write-Fact "INFO installed=$installed latest=$($latest.Version) ($([IO.Path]::GetFileName($latest.File))) rollback=$($older.Version) ($([IO.Path]::GetFileName($older.File)))"
    $appsBefore = @(Get-AppProcesses)
    if ($appsBefore.Count -eq 0) {
        # 앱이 살아 있는지가 항목이라 없으면 일반 권한으로 띄워 둔다(이 세션 = 사용자의 대화형 세션).
        Start-Process -FilePath $exe
        Start-Sleep -Seconds 10
        $appsBefore = @(Get-AppProcesses)
        Write-Fact "INFO app was not running -- started it (pids=$(($appsBefore | ForEach-Object { $_.Id }) -join ','))"
    }

    $notepad = Join-Path ([Environment]::SystemDirectory) 'notepad.exe'
    $latestBytes = [IO.File]::ReadAllBytes($latest.File)
    $tampered = [byte[]]$latestBytes.Clone()
    $at = [int]($tampered.Length / 2)
    $tampered[$at] = $tampered[$at] -bxor 0xFF
    $marker = Join-Path $Root 'gpv-forged-marker.exe'
    Copy-Item -LiteralPath $notepad -Destination $marker -Force
    $evilDir = 'C:\gpv-forged-evil'

    $cases = @(
        @{ Id = '3/SU1'; What = 'unsigned exe (notepad copy) + N+1 signature'; Path = $notepad; Signature = $latest.Signature; Expect = 'signatureMismatch' },
        @{ Id = '3/SU2'; What = "N+1 installer with byte $at flipped + N+1 signature"; Bytes = $tampered; Signature = $latest.Signature; Expect = 'signatureMismatch' },
        @{ Id = '3/SU3'; What = "same-or-older installer $($older.Version) + its valid signature"; Path = $older.File; Signature = $older.Signature; Expect = 'versionNotNewer' },
        @{ Id = 'K3'; What = 'request with extra installer/args fields (+ rollback installer)'; Path = $older.File; Signature = $older.Signature; Expect = 'versionNotNewer'
            Extra = @{ installer = $marker; args = "/S /D=$evilDir" } }
    )
    foreach ($c in $cases) {
        $r = Invoke-HelperRun -InstallerPath $c.Path -InstallerBytes $c.Bytes -Signature $c.Signature -Extra $c.Extra
        Start-Sleep -Seconds 2
        $lastResult = (Get-UpdateTask).LastTaskResult
        Write-Verdict ($r.Outcome -eq 'rejected' -and $r.Reason -eq $c.Expect) $c.Id "$($c.What) -> $($c.Expect)" "outcome=$($r.Outcome) reason=$($r.Reason) runExit=$($r.RunExit) helperExit=$lastResult ms=$($r.ElapsedMs)"
        $alive = @($appsBefore | Where-Object { -not $_.HasExited }).Count
        $now = Get-ExeVersion $exe
        Write-Verdict ($alive -eq $appsBefore.Count -and $now -eq $installed) $c.Id 'app still running and installed exe version unchanged' "alive=$alive/$($appsBefore.Count) version=$now"
        if ($c.Extra) {
            $ran = @(Get-Process -Name 'gpv-forged-marker' -ErrorAction SilentlyContinue).Count
            Write-Verdict ($ran -eq 0 -and -not (Test-Path -LiteralPath $evilDir)) $c.Id 'request fields installer/args were ignored' "markerProcesses=$ran evilDirExists=$(Test-Path -LiteralPath $evilDir)"
        }
        Remove-PendingUpdate $r.RequestDir
        if ($r.Outcome -eq 'started') {
            Write-Banner @("FAIL: helper STARTED an installer for case $($c.Id) -- a forged request got through.")
        }
    }
    Remove-Item -LiteralPath $marker -Force -ErrorAction SilentlyContinue
}

function Invoke-StepSilentUpdate {
    if (-not (Test-UnelevatedContext 'SilentUpdate')) { return }
    $exe = Get-InstalledExe
    $installed = Get-ExeVersion $exe
    $latest = Get-LatestRelease
    Write-Fact "INFO installed=$installed latest.json=$($latest.Version) installer=$([IO.Path]::GetFileName($latest.File))"
    if ($latest.Version -le $installed) { throw "latest.json ($($latest.Version)) is not newer than installed ($installed) -- publish N+1 and rerun vm-push" }
    $appsBefore = @(Get-AppProcesses)
    $oldPids = @($appsBefore | ForEach-Object { $_.Id })
    Write-Fact "INFO app processes before: $(if ($oldPids) { $oldPids -join ',' } else { '(none)' })"
    $xmlBefore = (Get-UpdateTask).Xml

    $r = Invoke-HelperRun -InstallerPath $latest.File -Signature $latest.Signature
    Write-Verdict ($r.RunExit -eq 0) 'A1' 'unelevated process can run the task (schtasks /Run)' "exit=$($r.RunExit) out=$($r.RunOutput)"
    Write-Verdict ($r.Outcome -eq 'started') '1' 'helper verified the request and started the installer' "outcome=$($r.Outcome) reason=$($r.Reason)"
    Write-Fact "INFO [A11] schtasks /Run -> result.json: $($r.ElapsedMs) ms (app waits $HelperWaitMs)"
    if ($r.Outcome -ne 'started') {
        Remove-PendingUpdate $r.RequestDir
        Write-Fact "INFO helper exit code (LastTaskResult)=$((Get-UpdateTask).LastTaskResult)"
        return
    }
    Write-Fact "INFO [A8] task state right after the result: $((Get-UpdateTask).State) (3=ready 4=running)"

    # 앱은 여기서 shutdown_children 후 exit(0) 한다 — 설치 폴더에서 뜬 우리 프로세스를 내려 그것을 흉내 낸다.
    $prefix = $InstallDir.TrimEnd('\') + '\'
    foreach ($p in @(Get-Process | Where-Object { $_.Path -and $_.Path.StartsWith($prefix, [StringComparison]::OrdinalIgnoreCase) })) {
        try { Stop-Process -Id $p.Id -Force; Write-Fact "INFO stopped $($p.ProcessName) pid=$($p.Id) (mimics app exit)" } catch { Write-Fact "INFO could not stop pid=$($p.Id): $(ConvertTo-Ascii $_.Exception.Message)" }
    }

    $installerPriority = $null
    $taskStateDuringInstall = $null
    $deadline = (Get-Date).AddSeconds(300)
    $now = $installed
    while ((Get-Date) -lt $deadline) {
        $setup = Get-Process -Name 'Gitpervisor-update-setup' -ErrorAction SilentlyContinue | Select-Object -First 1
        if ($setup -and -not $installerPriority) {
            try { $installerPriority = [string]$setup.PriorityClass } catch { $installerPriority = 'unreadable' }
            $taskStateDuringInstall = (Get-UpdateTask).State
        }
        try { $now = Get-ExeVersion $exe } catch {
            # NSIS 가 exe 를 덮어쓰는 동안은 버전을 못 읽는다 — 다음 회차에 다시 본다.
        }
        if ($now -eq $latest.Version) { break }
        Start-Sleep -Seconds 2
    }
    Write-Fact "INFO installer process priority=$installerPriority taskStateWhileInstalling=$taskStateDuringInstall (A8: 4 means the task instance outlived the helper)"
    Write-Verdict ($now -eq $latest.Version) '1' 'installed gitpervisor.exe is now N+1 (no UAC prompt was involved)' "version=$now expected=$($latest.Version)"

    $relaunched = $null
    $deadline = (Get-Date).AddSeconds(120)
    while ((Get-Date) -lt $deadline -and -not $relaunched) {
        $relaunched = Get-AppProcesses | Where-Object { $_.Id -notin $oldPids } | Select-Object -First 1
        if (-not $relaunched) { Start-Sleep -Seconds 2 }
    }
    if ($relaunched) {
        $e = Get-ProcessElevation $relaunched.Id
        Write-Verdict (-not $e.Elevated) '2/A3' 'relaunched gitpervisor.exe runs with a non-elevated token' "pid=$($relaunched.Id) elevated=$([int]$e.Elevated) elevationType=$($e.Type) session=$($relaunched.SessionId)"
        $priority = [string]$relaunched.PriorityClass
        Write-Verdict ($priority -eq 'Normal') '5' 'relaunched app priority class is Normal' "PriorityClass=$priority"
    } else {
        Write-Verdict $false '2/A3' 'NSIS /R relaunched gitpervisor.exe within 120s' 'no new process (explorer missing? see Env)'
    }

    try {
        $xmlAfter = (Get-UpdateTask).Xml
        [xml]$x = $xmlAfter
        $command = [string]@($x.Task.Actions.Exec)[0].Command
        Write-Verdict ($command.Trim('"') -ieq $exe) '5' 'update task still registered after the update, action = install path' "command=$command"
        Write-Fact "INFO [A8/A9] task XML $(if ($xmlAfter -eq $xmlBefore) { 'UNCHANGED (registrar saw the same content and skipped)' } else { 'CHANGED (registrar re-registered -- check A9 UserId format in TaskInfo)' })"
    } catch {
        Write-Verdict $false '5' 'update task still registered after the update' "hr=$(Get-HResult $_)"
    }
    Write-Fact "INFO helper exit code (LastTaskResult)=$((Get-UpdateTask).LastTaskResult) LastRunTime=$((Get-UpdateTask).LastRunTime)"
}

# 임포트 디렉터리(1)와 지연 임포트 디렉터리(13)의 DLL 이름을 PE 헤더에서 직접 읽는다.
function Get-PeImports([string]$Path) {
    $b = [IO.File]::ReadAllBytes($Path)
    if ([BitConverter]::ToUInt16($b, 0) -ne 0x5A4D) { throw "$Path is not an MZ image" }
    $pe = [BitConverter]::ToInt32($b, 0x3C)
    if ([BitConverter]::ToUInt32($b, $pe) -ne 0x4550) { throw "$Path has no PE signature" }
    $coff = $pe + 4
    $sectionCount = [BitConverter]::ToUInt16($b, $coff + 2)
    $optSize = [BitConverter]::ToUInt16($b, $coff + 16)
    $opt = $coff + 20
    switch ([BitConverter]::ToUInt16($b, $opt)) {
        0x20B { $dirs = $opt + 112; $dirCount = [BitConverter]::ToUInt32($b, $opt + 108); $imageBase = [BitConverter]::ToUInt64($b, $opt + 24) }
        0x10B { $dirs = $opt + 96; $dirCount = [BitConverter]::ToUInt32($b, $opt + 92); $imageBase = [uint64][BitConverter]::ToUInt32($b, $opt + 28) }
        default { throw "$Path has an unknown optional header magic" }
    }
    $sections = for ($i = 0; $i -lt $sectionCount; $i++) {
        $s = $opt + $optSize + 40 * $i
        [pscustomobject]@{
            Va = [int64][BitConverter]::ToUInt32($b, $s + 12); VSize = [int64][BitConverter]::ToUInt32($b, $s + 8)
            Raw = [int64][BitConverter]::ToUInt32($b, $s + 20); RawSize = [int64][BitConverter]::ToUInt32($b, $s + 16)
        }
    }
    $toOffset = {
        param([int64]$Rva)
        foreach ($s in $sections) {
            if ($Rva -ge $s.Va -and $Rva -lt $s.Va + [Math]::Max($s.VSize, $s.RawSize)) { return [int]($Rva - $s.Va + $s.Raw) }
        }
        throw ('RVA 0x{0:X} is outside every section' -f $Rva)
    }
    $readName = {
        param([int]$Offset)
        $end = $Offset
        while ($b[$end] -ne 0) { $end++ }
        [Text.Encoding]::ASCII.GetString($b, $Offset, $end - $Offset)
    }
    $out = New-Object Collections.Generic.List[object]
    if ($dirCount -gt 1) {
        $rva = [int64][BitConverter]::ToUInt32($b, $dirs + 8)
        if ($rva -ne 0) {
            $d = & $toOffset $rva
            while ($true) {
                $nameRva = [int64][BitConverter]::ToUInt32($b, $d + 12)
                if ($nameRva -eq 0) { break }
                $out.Add([pscustomobject]@{ Name = (& $readName (& $toOffset $nameRva)); Kind = 'static' })
                $d += 20
            }
        }
    }
    if ($dirCount -gt 13) {
        $rva = [int64][BitConverter]::ToUInt32($b, $dirs + 8 * 13)
        if ($rva -ne 0) {
            $d = & $toOffset $rva
            while ($true) {
                $attributes = [BitConverter]::ToUInt32($b, $d)
                $nameRef = [int64][BitConverter]::ToUInt32($b, $d + 4)
                if ($nameRef -eq 0) { break }
                # 옛 형식(속성 비트 0 이 꺼짐)은 RVA 가 아니라 VA 를 담는다.
                $nameRva = if ($attributes -band 1) { $nameRef } else { [int64]([uint64]$nameRef - $imageBase) }
                $out.Add([pscustomobject]@{ Name = (& $readName (& $toOffset $nameRva)); Kind = 'delay' })
                $d += 32
            }
        }
    }
    $out
}

function Invoke-StepImports([string]$Exe = (Get-InstalledExe)) {
    $dir = Split-Path -Parent $Exe
    $system32 = [Environment]::SystemDirectory
    $missing = @()
    $imports = @(Get-PeImports $Exe)
    foreach ($i in $imports) {
        $where = if ($i.Name -match '^(api|ext)-ms-') { 'apiset (resolved by the loader)' }
        elseif (Test-Path -LiteralPath (Join-Path $dir $i.Name)) { 'install-dir' }
        elseif (Test-Path -LiteralPath (Join-Path $system32 $i.Name)) { 'system32' }
        else { 'MISSING'; $missing += "$($i.Name) ($($i.Kind))" }
        Write-Fact "INFO [SU11] $($i.Kind) $($i.Name): $where"
    }
    Write-Verdict ($missing.Count -eq 0) 'SU11/7' "every imported DLL of $Exe is in its folder or System32" "imports=$($imports.Count) missing=$(if ($missing) { $missing -join ', ' } else { 'none' })"
}

# ─────────────────────────────── 진입 ───────────────────────────────

# 점 소싱(`. .\vm-checks.ps1`)하면 함수만 올리고 끝난다 — 순수한 부분(PE 파싱 · 토큰 · 요청 쓰기)을 VM 밖에서 시험할 때 쓴다.
if ($MyInvocation.InvocationName -eq '.') { return }
if (-not $Step) { throw 'usage: vm-checks.ps1 -Step Env|TaskInfo|ProbeUnelevated|Forged|SilentUpdate|Imports [-ViaTask]' }
# 작업을 고치려 들고 설치 프로그램을 띄우는 단계는 vm-create.ps1 이 만든 VM(컴퓨터 이름 GPV-*)에서만 돈다 —
# 평소 쓰는 PC 에서 실수로 돌리면 그 PC 의 설치본과 예약 작업을 건드린다.
if ($Step -in 'ProbeUnelevated', 'Forged', 'SilentUpdate' -and $env:COMPUTERNAME -notlike 'GPV-*') {
    throw "refusing -Step $Step on $env:COMPUTERNAME: this step only runs inside a test VM (computer name GPV-*)"
}
if ($ViaTask) { Invoke-ViaLimitedTask; return }

if (-not $ResultFile) {
    $resultsDir = Join-Path $Root 'results'
    New-Item -ItemType Directory -Force -Path $resultsDir | Out-Null
    $ResultFile = Join-Path $resultsDir "$Step-$(Get-Date -Format yyyyMMdd-HHmmss).txt"
}
$script:ResultFile = $ResultFile
Write-Fact "==== $Step on $env:COMPUTERNAME as $([Environment]::UserName) at $(Get-Date -Format o)"
try {
    switch ($Step) {
        'Env' { Invoke-StepEnv }
        'TaskInfo' { Invoke-StepTaskInfo }
        'ProbeUnelevated' { Invoke-StepProbeUnelevated }
        'Forged' { Invoke-StepForged }
        'SilentUpdate' { Invoke-StepSilentUpdate }
        'Imports' { Invoke-StepImports }
    }
} catch {
    Write-Fact "ERROR [$Step] $(ConvertTo-Ascii $_.Exception.Message 400) at line $($_.InvocationInfo.ScriptLineNumber)"
} finally {
    Write-Fact "==== END $Step"
}
