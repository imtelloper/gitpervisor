# 시험 판(www) · vm-checks.ps1 을 VM 의 C:\gpv-test\ 로 옮기고, VM 안에서 업데이트 엔드포인트를 내준다(전체 순서는 vm-create.ps1 머리 주석).
#
# 시험 판의 업데이트 주소는 http://gpv-update.test:8765/latest.json 으로 박혀 있다(build-test-update.mjs). 호스트의 네트워크 ·
# 방화벽을 건드리지 않으려고 그 이름을 VM 안의 127.0.0.1 로 돌리고 VM 안에서 서빙한다. 다시 돌려도 된다(www 를 새로 덮어쓴다).
#
#   관리자 PowerShell:  powershell -ExecutionPolicy Bypass -File F:\gitpervisor\scripts\update-test\vm-push.ps1 -Os win11
param(
    [Parameter(Mandatory = $true)]
    [ValidateSet('win11', 'win10', 'srv2022', 'srv2025')]
    [string]$Os,
    [string]$Www = 'F:\gpv-update-test\www',
    [string]$VmRoot = 'C:\gpv-vm'
)

$ErrorActionPreference = 'Stop'

$vmName = "gpv-$Os"
$computer = "GPV-$($Os.ToUpperInvariant())"
$cred = New-Object PSCredential("$computer\gpv", (ConvertTo-SecureString 'gpv-test-1' -AsPlainText -Force))
$checks = Join-Path $PSScriptRoot 'vm-checks.ps1'
if (-not (Test-Path -LiteralPath (Join-Path $Www 'latest.json'))) { throw "no latest.json in $Www" }

# VM 안에서 SYSTEM 으로 도는 정적 파일 서버. Range 없이 통째로 준다(업데이터는 GET 한 번이다).
$serverScript = @'
$root = 'C:\gpv-test\www'
$listener = New-Object System.Net.HttpListener
$listener.Prefixes.Add('http://+:8765/')
$listener.Start()
while ($listener.IsListening) {
    $ctx = $listener.GetContext()
    try {
        $name = [Uri]::UnescapeDataString($ctx.Request.Url.AbsolutePath.TrimStart('/'))
        $path = [IO.Path]::GetFullPath((Join-Path $root $name))
        if (-not $path.StartsWith($root + '\', [StringComparison]::OrdinalIgnoreCase) -or -not [IO.File]::Exists($path)) {
            $ctx.Response.StatusCode = 404
        } else {
            $ctx.Response.ContentType = if ($path -like '*.json') { 'application/json' } else { 'application/octet-stream' }
            $fs = [IO.File]::OpenRead($path)
            try {
                $ctx.Response.ContentLength64 = $fs.Length
                $fs.CopyTo($ctx.Response.OutputStream)
            } finally {
                $fs.Dispose()
            }
        }
    } catch {
        # A client that disconnects mid-download must not stop the server.
        try { $ctx.Response.StatusCode = 500 } catch { }
    } finally {
        try { $ctx.Response.Close() } catch { }
    }
}
'@

# Copy-Item -ToSession 은 원본 파일의 대체 데이터 스트림을 훑는다 — 스트림이 없는 exFAT(F:)에서는 그 호출이
# "The parameter is incorrect"(Win32Exception)로 실패한다(2026-12-08 실기). NTFS 에 한 번 내려놓고 거기서 보낸다.
$stage = Join-Path $VmRoot "$Os\push"
if (Test-Path -LiteralPath $stage) { Remove-Item -LiteralPath $stage -Recurse -Force }
New-Item -ItemType Directory -Force -Path (Join-Path $stage 'www') | Out-Null
Copy-Item -Path (Join-Path $Www '*') -Destination (Join-Path $stage 'www') -Recurse -Force
Copy-Item -LiteralPath $checks -Destination $stage -Force

$session = New-PSSession -VMName $vmName -Credential $cred
try {
    # OOBE 가 덜 끝났으면 대화형 사용자가 defaultuser0 다 — 조용한 경로는 gpv 의 대화형 세션이 있어야 돈다.
    $interactive = Invoke-Command -Session $session -ScriptBlock { (Get-CimInstance Win32_ComputerSystem).UserName }
    Write-Host "interactive user: $interactive"
    if ($interactive -notlike '*\gpv') { Write-Warning "interactive user is not gpv -- look at the VM (vmconnect localhost $vmName) before running the checks" }

    Invoke-Command -Session $session -ScriptBlock {
        foreach ($d in 'C:\gpv-test', 'C:\gpv-test\www', 'C:\gpv-test\results') { New-Item -ItemType Directory -Force -Path $d | Out-Null }
        # -ViaTask 의 일반 권한 프로세스가 결과를 써야 한다.
        $null = icacls.exe 'C:\gpv-test\results' /grant '*S-1-5-11:(OI)(CI)M'
        # PowerShell Direct 로 옮긴 파일에는 인터넷 표식이 없다 — RemoteSigned 면 Invoke-Command 로 바로 부를 수 있다(클라이언트 기본값은 Restricted).
        Set-ExecutionPolicy -Scope LocalMachine -ExecutionPolicy RemoteSigned -Force
    }
    Write-Host "copying $Www -> ${vmName}:C:\gpv-test\www"
    Copy-Item -ToSession $session -Path (Join-Path $stage 'www\*') -Destination 'C:\gpv-test\www' -Recurse -Force
    Copy-Item -ToSession $session -LiteralPath (Join-Path $stage 'vm-checks.ps1') -Destination 'C:\gpv-test\vm-checks.ps1' -Force

    Invoke-Command -Session $session -ArgumentList $serverScript -ScriptBlock {
        param($serverScript)
        $hosts = Join-Path $env:SystemRoot 'System32\drivers\etc\hosts'
        if (-not (Select-String -LiteralPath $hosts -Pattern '^\s*127\.0\.0\.1\s+gpv-update\.test(\s|$)' -Quiet)) {
            Add-Content -LiteralPath $hosts -Value "`r`n127.0.0.1 gpv-update.test" -Encoding ASCII
            Write-Host 'hosts: added 127.0.0.1 gpv-update.test'
        } else {
            Write-Host 'hosts: entry already present'
        }
        $null = ipconfig.exe /flushdns

        Set-Content -LiteralPath 'C:\gpv-test\serve-www.ps1' -Value $serverScript -Encoding ASCII
        $action = New-ScheduledTaskAction -Execute "$env:SystemRoot\System32\WindowsPowerShell\v1.0\powershell.exe" `
            -Argument '-NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File C:\gpv-test\serve-www.ps1'
        $principal = New-ScheduledTaskPrincipal -UserId 'SYSTEM' -LogonType ServiceAccount -RunLevel Highest
        $settings = New-ScheduledTaskSettingsSet -ExecutionTimeLimit ([TimeSpan]::Zero) -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries
        Register-ScheduledTask -TaskName 'gpv-www' -Action $action -Principal $principal -Settings $settings `
            -Trigger (New-ScheduledTaskTrigger -AtStartup) -Force | Out-Null
        Stop-ScheduledTask -TaskName 'gpv-www'
        Start-ScheduledTask -TaskName 'gpv-www'

        $deadline = (Get-Date).AddSeconds(30)
        while ($true) {
            try {
                $r = Invoke-WebRequest -UseBasicParsing -Uri 'http://gpv-update.test:8765/latest.json' -TimeoutSec 5
                $latest = $r.Content | ConvertFrom-Json
                Write-Host "endpoint OK: latest.json version=$($latest.version) url=$($latest.platforms.'windows-x86_64'.url)"
                break
            } catch {
                if ((Get-Date) -gt $deadline) { throw "endpoint http://gpv-update.test:8765/latest.json not answering: $($_.Exception.Message)" }
                Start-Sleep -Seconds 2
            }
        }
        Get-ChildItem 'C:\gpv-test\www' | ForEach-Object { Write-Host ("  www: {0} ({1} bytes)" -f $_.Name, $_.Length) }
    }
} finally {
    Remove-PSSession $session
}

Write-Host ''
Write-Host "next: in the VM window (vmconnect localhost $vmName) run the N installer from C:\gpv-test\www (UAC once), then from this host:"
Write-Host "  `$c = New-Object PSCredential('$computer\gpv', (ConvertTo-SecureString 'gpv-test-1' -AsPlainText -Force))"
foreach ($step in 'Env', 'TaskInfo', 'ProbeUnelevated -ViaTask', 'Forged -ViaTask', 'SilentUpdate -ViaTask', 'Imports') {
    Write-Host "  Invoke-Command -VMName $vmName -Credential `$c { C:\gpv-test\vm-checks.ps1 -Step $step }"
}
