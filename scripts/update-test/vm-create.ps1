# 권한 창 없는 Windows 업데이트(DOCS/windows-silent-update-design.md §10 실기)를 격리된 Hyper-V VM 에서 재기 위한 VM 을 만든다.
# 사용자가 평소 쓰는 PC 의 설치본에서는 재지 않는다(설계서 §10) — 이 스크립트는 VM 만 만들고 지운다.
#
# 전체 순서(호스트는 전부 Windows PowerShell 5.1 — 관리자 권한이거나 Hyper-V Administrators 그룹 계정.
# 그룹은 관리자 PowerShell 에서 한 번: Add-LocalGroupMember -SID S-1-5-32-578 -Member $env:USERNAME → 로그아웃 뒤 다시 로그인):
#   0) Hyper-V 켜기(한 번):  Enable-WindowsOptionalFeature -Online -FeatureName Microsoft-Hyper-V -All   → 재부팅
#   1) VM 만들기(무인 설치, 30~60분):
#        powershell -ExecutionPolicy Bypass -File F:\gitpervisor\scripts\update-test\vm-create.ps1 -Os win11
#   2) 시험 판 · 검사 스크립트 · VM 안 파일 서버:
#        powershell -ExecutionPolicy Bypass -File F:\gitpervisor\scripts\update-test\vm-push.ps1 -Os win11
#   3) 첫 설치(UAC 한 번 — 예약 작업이 이때 등록된다): vmconnect localhost gpv-win11 로 VM 창을 열고, VM 안에서
#        C:\gpv-test\www 의 N 판(latest.json 이 가리키는 판보다 한 단계 낮은 것) 설치 파일을 직접 실행한다.
#        설치가 끝나 앱이 뜨면 업데이트 알림은 누르지 않는다.
#   4) 검사(호스트에서 — vm-push.ps1 이 끝에 같은 명령을 찍어 준다):
#        $c = New-Object PSCredential('GPV-WIN11\gpv', (ConvertTo-SecureString 'gpv-test-1' -AsPlainText -Force))
#        Invoke-Command -VMName gpv-win11 -Credential $c { C:\gpv-test\vm-checks.ps1 -Step Env }
#        ... -Step TaskInfo
#        ... -Step ProbeUnelevated -ViaTask     (A1 · A2 — 가장 중요. FAIL 이면 거기서 멈춘다)
#        ... -Step Forged -ViaTask              (실기 3 · SU1~SU3)
#        ... -Step SilentUpdate -ViaTask        (실기 1 · 2 · A8 · A9 · A11)
#        ... -Step Imports                      (SU11 · 실기 7)
#      결과는 VM 의 C:\gpv-test\results\ 에도 남는다.
#   5) 스크립트가 대신 못 하는 것: 다음 판을 하나 더 내건 뒤(호스트에서 build-test-update.mjs --publish → vm-push 다시)
#      VM 창의 앱 설정 화면에서 실제 [설치] 버튼으로 한 번 더 — 권한 창이 뜨지 않고 끝나 앱이 다시 켜지는가.
#   다른 판: -Os win10 | srv2022 | srv2025 (VM 은 한 번에 하나 — 메모리 6GB 고정). 지우기: vm-create.ps1 -Os win11 -Remove
#
# VM 계정 gpv / gpv-test-1 은 이 격리 VM 전용 시험 값이다(네트워크는 Default Switch NAT 뒤, 호스트 밖으로 열리지 않는다).
param(
    [ValidateSet('win11', 'win10', 'srv2022', 'srv2025')]
    [string]$Os,
    [switch]$Remove,
    [string]$IsoDir = 'F:\gpv-update-test\iso',
    [string]$VmRoot = 'C:\gpv-vm'
)

$ErrorActionPreference = 'Stop'

$VmUser = 'gpv'
$VmPassword = 'gpv-test-1'

# Lang 은 ISO 의 언어와 같아야 한다 — 다르면 Setup 이 windowsPE 단계에서 멈춘다.
$OsTable = @{
    win11   = @{ Iso = 'Win11_Enterprise_Eval_24H2_x64_en-us.iso'; Lang = 'en-US'; InputLocale = '0409:00000409' }
    win10   = @{ Iso = 'Win10_Enterprise_Eval_22H2_x64_ko-kr.iso'; Lang = 'ko-KR'; InputLocale = '0412:00000412' }
    srv2022 = @{ Iso = 'WinServer2022_Eval_x64_en-us.iso'; Lang = 'en-US'; InputLocale = '0409:00000409' }
    srv2025 = @{ Iso = 'WinServer2025_Eval_x64_en-us.iso'; Lang = 'en-US'; InputLocale = '0409:00000409' }
}

function Get-VmComputerName([string]$Os) { "GPV-$($Os.ToUpperInvariant())" }

# 평가판 Enterprise ISO 는 이미지가 하나, Server 평가판은 넷(Standard/Datacenter x Core/Desktop Experience)이다.
# 인덱스 순서를 믿지 않고 실제 이름에서 고른다.
function Select-InstallImageName([string]$Os, [string[]]$Names) {
    if ($Os -like 'srv*') {
        # WIM 의 NAME 은 "Windows Server 2022 SERVERSTANDARD"(데스크톱 포함) · "...SERVERSTANDARDCORE" 꼴이다 —
        # "(Desktop Experience)" 는 DISPLAYNAME 에만 있고, 무인 설치의 /IMAGE/NAME 은 NAME 과 맞춘다.
        $picked = @($Names | Where-Object { $_ -match 'SERVERSTANDARD$' })
    } elseif ($Names.Count -eq 1) {
        $picked = @($Names)
    } else {
        $picked = @($Names | Where-Object { $_ -match 'Enterprise' })
    }
    if ($picked.Count -ne 1) { throw "cannot pick exactly one install image for $Os from: $($Names -join ' | ')" }
    $picked[0]
}

function New-AutounattendXml([string]$Os, [string]$ImageName) {
    $c = $OsTable[$Os]
    $esc = { param($s) [System.Security.SecurityElement]::Escape($s) }
    $attrs = 'processorArchitecture="amd64" publicKeyToken="31bf3856ad364e35" language="neutral" versionScope="nonSxS"'
    $lang = $c.Lang
    $kbd = $c.InputLocale
    $pw = & $esc $VmPassword
    $isServer = $Os -like 'srv*'

    $commands = @()
    if ($Os -eq 'win11') {
        # 24H2 OOBE 의 네트워크(Microsoft) 계정 요구 우회 — HideOnlineAccountScreens 만으로 넘어가지 않는 빌드가 있어 둘 다 건다.
        $commands += 'reg.exe add HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\OOBE /v BypassNRO /t REG_DWORD /d 1 /f'
    }
    if ($isServer) {
        # Server 는 암호 복잡성 정책이 켜져 있고, 그 규칙은 "계정 이름(3자 이상)을 포함한 암호"를 거절한다 — gpv-test-1 은 gpv 를
        # 포함하므로 그대로면 oobeSystem 의 계정 만들기가 실패한다. 계정이 만들어지기 전(specialize)에 이 VM 에서만 끈다.
        $commands += 'powershell.exe -NoProfile -Command "cd C:\Windows\Temp; secedit /export /cfg s.inf; (gc s.inf) -replace ''Complexity\s*=\s*1'',''Complexity = 0'' | sc -Encoding Unicode s.inf; secedit /configure /db s.sdb /cfg s.inf /areas SECURITYPOLICY"'
    }
    # RunSynchronousCommand 의 Path 는 259자까지다 — 넘으면 Setup 이 "answer file is invalid (specialize)" 창에서 멈춘다(2026-12-08 Server 2022).
    $tooLong = @($commands | Where-Object { $_.Length -gt 259 })
    if ($tooLong.Count) { throw "unattend command longer than 259 characters: $($tooLong[0])" }
    $deployment = ''
    if ($commands.Count -gt 0) {
        $items = for ($i = 0; $i -lt $commands.Count; $i++) {
            "        <RunSynchronousCommand wcm:action=`"add`"><Order>$($i + 1)</Order><Path>$(& $esc $commands[$i])</Path></RunSynchronousCommand>"
        }
        $deployment = @"
    <component name="Microsoft-Windows-Deployment" $attrs>
      <RunSynchronous>
$($items -join "`n")
      </RunSynchronous>
    </component>
"@
    }
    $adminPassword = ''
    if ($isServer) {
        $adminPassword = "<AdministratorPassword><Value>$pw</Value><PlainText>true</PlainText></AdministratorPassword>"
    }

    @"
<?xml version="1.0" encoding="utf-8"?>
<unattend xmlns="urn:schemas-microsoft-com:unattend" xmlns:wcm="http://schemas.microsoft.com/WMIConfig/2002/State" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance">
  <settings pass="windowsPE">
    <component name="Microsoft-Windows-International-Core-WinPE" $attrs>
      <SetupUILanguage><UILanguage>$lang</UILanguage></SetupUILanguage>
      <InputLocale>$kbd</InputLocale>
      <SystemLocale>$lang</SystemLocale>
      <UILanguage>$lang</UILanguage>
      <UserLocale>$lang</UserLocale>
    </component>
    <component name="Microsoft-Windows-Setup" $attrs>
      <DiskConfiguration>
        <Disk wcm:action="add">
          <DiskID>0</DiskID>
          <WillWipeDisk>true</WillWipeDisk>
          <CreatePartitions>
            <CreatePartition wcm:action="add"><Order>1</Order><Type>EFI</Type><Size>100</Size></CreatePartition>
            <CreatePartition wcm:action="add"><Order>2</Order><Type>MSR</Type><Size>16</Size></CreatePartition>
            <CreatePartition wcm:action="add"><Order>3</Order><Type>Primary</Type><Extend>true</Extend></CreatePartition>
          </CreatePartitions>
          <ModifyPartitions>
            <ModifyPartition wcm:action="add"><Order>1</Order><PartitionID>1</PartitionID><Label>System</Label><Format>FAT32</Format></ModifyPartition>
            <ModifyPartition wcm:action="add"><Order>2</Order><PartitionID>2</PartitionID></ModifyPartition>
            <ModifyPartition wcm:action="add"><Order>3</Order><PartitionID>3</PartitionID><Label>Windows</Label><Letter>C</Letter><Format>NTFS</Format></ModifyPartition>
          </ModifyPartitions>
        </Disk>
        <WillShowUI>OnError</WillShowUI>
      </DiskConfiguration>
      <ImageInstall>
        <OSImage>
          <InstallFrom>
            <MetaData wcm:action="add"><Key>/IMAGE/NAME</Key><Value>$(& $esc $ImageName)</Value></MetaData>
          </InstallFrom>
          <InstallTo><DiskID>0</DiskID><PartitionID>3</PartitionID></InstallTo>
          <WillShowUI>OnError</WillShowUI>
        </OSImage>
      </ImageInstall>
      <UserData>
        <AcceptEula>true</AcceptEula>
        <FullName>$VmUser</FullName>
        <Organization>gpv-test</Organization>
      </UserData>
    </component>
  </settings>
  <settings pass="specialize">
    <component name="Microsoft-Windows-Shell-Setup" $attrs>
      <ComputerName>$(Get-VmComputerName $Os)</ComputerName>
    </component>
$deployment  </settings>
  <settings pass="oobeSystem">
    <component name="Microsoft-Windows-International-Core" $attrs>
      <InputLocale>$kbd</InputLocale>
      <SystemLocale>$lang</SystemLocale>
      <UILanguage>$lang</UILanguage>
      <UserLocale>$lang</UserLocale>
    </component>
    <component name="Microsoft-Windows-Shell-Setup" $attrs>
      <AutoLogon>
        <Password><Value>$pw</Value><PlainText>true</PlainText></Password>
        <Enabled>true</Enabled>
        <LogonCount>9999999</LogonCount>
        <Username>$VmUser</Username>
      </AutoLogon>
      <OOBE>
        <HideEULAPage>true</HideEULAPage>
        <HideLocalAccountScreen>true</HideLocalAccountScreen>
        <HideOEMRegistrationScreen>true</HideOEMRegistrationScreen>
        <HideOnlineAccountScreens>true</HideOnlineAccountScreens>
        <HideWirelessSetupInOOBE>true</HideWirelessSetupInOOBE>
        <ProtectYourPC>3</ProtectYourPC>
      </OOBE>
      <UserAccounts>
        $adminPassword
        <LocalAccounts>
          <LocalAccount wcm:action="add">
            <Password><Value>$pw</Value><PlainText>true</PlainText></Password>
            <DisplayName>$VmUser</DisplayName>
            <Group>Administrators</Group>
            <Name>$VmUser</Name>
          </LocalAccount>
        </LocalAccounts>
      </UserAccounts>
    </component>
  </settings>
</unattend>
"@
}

# oscdimg(ADK)가 없어 IMAPI2 COM 으로 굽는다. IStream 을 파일로 옮기는 부분만 C# 이다.
function New-IsoFile([string]$SourceDir, [string]$IsoPath, [string]$VolumeName) {
    if (-not ('GpvIsoWriter' -as [type])) {
        Add-Type -TypeDefinition @'
using System;
using System.IO;
using System.Runtime.InteropServices;
using System.Runtime.InteropServices.ComTypes;
public static class GpvIsoWriter {
    public static void Save(object stream, string path) {
        IStream s = (IStream)stream;
        byte[] buf = new byte[1 << 16];
        IntPtr read = Marshal.AllocHGlobal(4);
        try {
            using (FileStream fs = File.Create(path)) {
                while (true) {
                    s.Read(buf, buf.Length, read);
                    int n = Marshal.ReadInt32(read);
                    if (n <= 0) break;
                    fs.Write(buf, 0, n);
                }
            }
        } finally {
            Marshal.FreeHGlobal(read);
        }
    }
}
'@
    }
    $image = New-Object -ComObject IMAPI2FS.MsftFileSystemImage
    $image.FileSystemsToCreate = 3   # ISO9660 | Joliet — Setup 은 CD 루트의 autounattend.xml 을 이 둘로 읽는다
    $image.VolumeName = $VolumeName
    $image.Root.AddTree($SourceDir, $false)
    $result = $image.CreateResultImage()
    [GpvIsoWriter]::Save($result.ImageStream, $IsoPath)
}

# Get-WindowsImage(DISM)는 관리자 권한을 요구한다 — WIM 머리(오프셋 72: XML 크기 7바이트+플래그, 80: 위치)가 가리키는
# 압축 안 된 UTF-16 XML 을 직접 읽으면 Hyper-V Administrators 그룹 계정만으로 끝까지 돈다.
function Get-WimImageNames([string]$WimPath) {
    $fs = [IO.File]::OpenRead($WimPath)
    try {
        $h = New-Object byte[] 96
        if ($fs.Read($h, 0, 96) -ne 96 -or [Text.Encoding]::ASCII.GetString($h, 0, 5) -ne 'MSWIM') { throw "not a WIM file: $WimPath" }
        $size = [BitConverter]::ToInt64($h, 72) -band 0x00FFFFFFFFFFFFFF
        $buf = New-Object byte[] $size
        $null = $fs.Seek([BitConverter]::ToInt64($h, 80), 'Begin')
        $got = 0
        while ($got -lt $size) {
            $n = $fs.Read($buf, $got, $size - $got)
            if ($n -le 0) { throw "truncated WIM XML in $WimPath" }
            $got += $n
        }
    } finally { $fs.Dispose() }
    $xml = [xml]([Text.Encoding]::Unicode.GetString($buf).TrimStart([char]0xFEFF))
    @($xml.WIM.IMAGE | ForEach-Object { $_.NAME })
}

function Get-InstallImageNames([string]$IsoPath) {
    $mounted = Mount-DiskImage -ImagePath $IsoPath -PassThru
    try {
        $letter = ($mounted | Get-Volume).DriveLetter
        $wim = @("${letter}:\sources\install.wim", "${letter}:\sources\install.esd") | Where-Object { Test-Path -LiteralPath $_ } | Select-Object -First 1
        if (-not $wim) { throw "no sources\install.wim or install.esd in $IsoPath" }
        $names = @(Get-WimImageNames $wim)
        foreach ($n in $names) { Write-Host "  image: $n" }
        $names
    } finally {
        Dismount-DiskImage -ImagePath $IsoPath | Out-Null
    }
}

function Send-EnterKeys([string]$VmName, [int]$Count) {
    # 2세대 VM 의 DVD 부팅은 "Press any key to boot from CD or DVD" 를 몇 초만 띄운다 — 놓치면 빈 디스크로 넘어가 설치가 시작되지 않는다.
    $cs = Get-CimInstance -Namespace root\virtualization\v2 -ClassName Msvm_ComputerSystem -Filter "ElementName='$VmName'"
    for ($i = 0; $i -lt $Count; $i++) {
        Start-Sleep -Seconds 1
        try {
            $kb = Get-CimAssociatedInstance -InputObject $cs -ResultClassName Msvm_Keyboard
            $null = Invoke-CimMethod -InputObject $kb -MethodName TypeKey -Arguments @{ keyCode = [uint32]13 }
        } catch {
            # 시작 직후 몇 초는 키보드 장치가 아직 없다 — 다음 회차에 다시 보낸다.
            Write-Host "  key $($i + 1): keyboard not ready ($($_.Exception.Message))"
        }
    }
}

function Invoke-Main {
    if (-not $Os) { throw 'usage: vm-create.ps1 -Os win11|win10|srv2022|srv2025 [-Remove]' }
    if (-not (Get-Command New-VM -ErrorAction SilentlyContinue)) {
        throw 'Hyper-V PowerShell module not found. Enable-WindowsOptionalFeature -Online -FeatureName Microsoft-Hyper-V -All, then reboot.'
    }
    try { $null = Get-VMHost } catch {
        throw "no Hyper-V access ($($_.Exception.Message)). Run elevated, or add this account to the Hyper-V Administrators group and sign in again."
    }

    $vmName = "gpv-$Os"
    $vmDir = Join-Path $VmRoot $Os
    $existing = Get-VM -Name $vmName -ErrorAction SilentlyContinue

    if ($Remove) {
        if ($existing) {
            if ($existing.State -ne 'Off') { Stop-VM -Name $vmName -TurnOff -Force }
            Remove-VM -Name $vmName -Force
            Write-Host "removed VM $vmName"
        }
        if (Test-Path -LiteralPath $vmDir) {
            Remove-Item -LiteralPath $vmDir -Recurse -Force
            Write-Host "removed $vmDir"
        }
        return
    }
    if ($existing) { throw "VM $vmName already exists (state $($existing.State)). Not touching it. To recreate: vm-create.ps1 -Os $Os -Remove" }
    # 지역화된 호스트에서도 찾게 이름 말고 Default Switch 의 고정 Id 로도 본다.
    $vmSwitch = Get-VMSwitch | Where-Object { $_.Id -eq 'c08cb7b8-9b3c-408e-8e30-5e16a3aeb444' -or $_.Name -eq 'Default Switch' } | Select-Object -First 1
    if (-not $vmSwitch) { throw "Hyper-V 'Default Switch' not found" }
    $running = @(Get-VM -Name 'gpv-*' | Where-Object { $_.State -eq 'Running' })
    if ($running.Count -gt 0) { Write-Warning "other test VMs are running: $($running.Name -join ', ') -- host memory is tight, consider stopping them" }

    $c = $OsTable[$Os]
    $sourceIso = Join-Path $IsoDir $c.Iso
    if (-not (Test-Path -LiteralPath $sourceIso)) { throw "ISO not found: $sourceIso" }
    New-Item -ItemType Directory -Force -Path $vmDir | Out-Null

    # Hyper-V 는 붙인 ISO 에 VM 계정 읽기 권한(ACL)을 건다 — F: 는 exFAT 라 ACL 이 없어 붙이기가 실패할 수 있다. NTFS 사본을 쓴다.
    $iso = Join-Path $vmDir $c.Iso
    if (-not (Test-Path -LiteralPath $iso) -or (Get-Item -LiteralPath $iso).Length -ne (Get-Item -LiteralPath $sourceIso).Length) {
        Write-Host "copying $sourceIso -> $iso"
        Copy-Item -LiteralPath $sourceIso -Destination $iso -Force
    }

    Write-Host "reading install images from $iso"
    $imageName = Select-InstallImageName $Os (Get-InstallImageNames $iso)
    Write-Host "selected image: $imageName"

    $unattendDir = Join-Path $vmDir 'unattend'
    New-Item -ItemType Directory -Force -Path $unattendDir | Out-Null
    $xmlPath = Join-Path $unattendDir 'autounattend.xml'
    [IO.File]::WriteAllText($xmlPath, (New-AutounattendXml $Os $imageName), (New-Object Text.UTF8Encoding $false))
    $null = [xml](Get-Content -LiteralPath $xmlPath -Raw)
    $unattendIso = Join-Path $vmDir 'autounattend.iso'
    if (Test-Path -LiteralPath $unattendIso) { Remove-Item -LiteralPath $unattendIso -Force }
    New-IsoFile -SourceDir $unattendDir -IsoPath $unattendIso -VolumeName 'GPVUNATTEND'
    Write-Host "unattend ISO: $unattendIso"

    $vhd = Join-Path $vmDir 'disk.vhdx'
    New-VHD -Path $vhd -SizeBytes 80GB -Dynamic | Out-Null
    New-VM -Name $vmName -Generation 2 -MemoryStartupBytes 6GB -VHDPath $vhd -SwitchName $vmSwitch.Name -Path $vmDir | Out-Null
    Set-VMMemory -VMName $vmName -DynamicMemoryEnabled $false -StartupBytes 6GB
    Set-VMProcessor -VMName $vmName -Count 4
    # 기본값 Save 는 꺼진 VM 에도 메모리 크기(6GB)의 .VMRS 를 미리 잡아 둔다 — 4대면 C: 24GB(2026-12-08 디스크 보고서).
    Set-VM -Name $vmName -AutomaticCheckpointsEnabled $false -AutomaticStopAction ShutDown
    Set-VMFirmware -VMName $vmName -EnableSecureBoot On -SecureBootTemplate MicrosoftWindows
    if ($Os -eq 'win11') {
        Set-VMKeyProtector -VMName $vmName -NewLocalKeyProtector
        Enable-VMTPM -VMName $vmName
    }
    $installDvd = Add-VMDvdDrive -VMName $vmName -Path $iso -Passthru
    $unattendDvd = Add-VMDvdDrive -VMName $vmName -Path $unattendIso -Passthru
    $disk = Get-VMHardDiskDrive -VMName $vmName
    $nic = Get-VMNetworkAdapter -VMName $vmName
    # 디스크를 네트워크보다 앞에 둔다 — 설치 중 재부팅 때 DVD 프롬프트를 흘려보내면 PXE 대기 없이 디스크로 넘어간다.
    Set-VMFirmware -VMName $vmName -BootOrder $installDvd, $disk, $nic

    Start-VM -Name $vmName
    Write-Host "started $vmName -- sending Enter for the DVD boot prompt"
    Send-EnterKeys $vmName 15

    $cred = New-Object PSCredential("$(Get-VmComputerName $Os)\$VmUser", (ConvertTo-SecureString $VmPassword -AsPlainText -Force))
    $deadline = (Get-Date).AddMinutes(60)
    $started = Get-Date
    while ($true) {
        try {
            $null = Invoke-Command -VMName $vmName -Credential $cred -ScriptBlock { $env:COMPUTERNAME } -ErrorAction Stop
            break
        } catch {
            if ((Get-Date) -gt $deadline) { throw "PowerShell Direct did not come up within 60 minutes. Look at the VM: vmconnect localhost $vmName" }
            $vm = Get-VM -Name $vmName
            Write-Host ("[{0:mm\:ss}] state={1} heartbeat={2} -- waiting for PowerShell Direct" -f ((Get-Date) - $started), $vm.State, $vm.Heartbeat)
            Start-Sleep -Seconds 30
        }
    }
    Write-Host "PowerShell Direct is up"

    # 조용한 경로는 대화형 세션이 있어야 돈다(InteractiveToken) — 자동 로그온이 실제로 됐는지 본다.
    $logonDeadline = (Get-Date).AddMinutes(10)
    while ($true) {
        $user = Invoke-Command -VMName $vmName -Credential $cred -ScriptBlock { (Get-CimInstance Win32_ComputerSystem).UserName }
        # OOBE 가 도는 동안의 대화형 사용자는 defaultuser0 다(2026-12-08 Win11 실기) — 그걸 로그온으로 치면 OOBE 중간에 끝난다.
        if ($user -like "*\$VmUser") { Write-Host "interactive user: $user"; break }
        if ((Get-Date) -gt $logonDeadline) { Write-Warning "interactive user is '$user' after 10 minutes, not $VmUser -- OOBE or auto-logon is stuck; look at vmconnect localhost $vmName"; break }
        Write-Host "waiting for auto-logon (interactive user: '$user')"
        Start-Sleep -Seconds 20
    }

    Set-VMFirmware -VMName $vmName -FirstBootDevice $disk
    # 설치가 끝나면 두 DVD 모두 뗀다 — 붙은 채 체크포인트를 찍으면 되돌릴 때마다 ISO 가 있어야 해서 5GB 사본을 못 지운다.
    Remove-VMDvdDrive -VMName $vmName -ControllerNumber $unattendDvd.ControllerNumber -ControllerLocation $unattendDvd.ControllerLocation
    Remove-VMDvdDrive -VMName $vmName -ControllerNumber $installDvd.ControllerNumber -ControllerLocation $installDvd.ControllerLocation
    Remove-Item -LiteralPath $iso, $unattendIso -Force
    Write-Host "done. next: vm-push.ps1 -Os $Os"
}

# 점 소싱(`. .\vm-create.ps1`)하면 함수만 올리고 끝난다 — 무인 설치 XML · ISO 굽기를 Hyper-V 없이 시험할 때 쓴다.
if ($MyInvocation.InvocationName -eq '.') { return }
Invoke-Main
