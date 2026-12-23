; Tauri NSIS 템플릿에 끼우는 훅(tauri.conf.json bundle.windows.nsis.installerHooks).

; 로그온 화면 원격 접속 서비스 "GitpervisorRemoteLogon"(DOCS/remote-logon-screen-design.md §5.2) — 사용자가 켤 때만 앱의 승격 단계가
; 등록한다. 서비스 · 콘솔 도우미 · 캡쳐 손자가 설치 폴더의 gitpervisor-remote-agent.exe 를 잡고 있으면 파일을 못 바꾼다.
; 이 시점의 $INSTDIR\gitpervisor.exe 는 옛 판이라 부르지 않는다(검토 I7 — 모르는 깃발을 받으면 GUI 가 떠 섞인 설치가 재발한다).
; 존재는 레지스트리로 보고, 서비스는 $SYSDIR\sc.exe 절대 경로로만 다룬다 — 관리자 권한 설치 프로그램이 PATH 로 exe 를 찾지 않게.
; 멈추기 전에 시작 유형을 DISABLED · 실패 동작을 비운다(검토 I8) — 강제 종료가 크래시로 잡히면 실패 동작이 설치 도중 옛 exe 를
; 다시 띄운다. 되돌리는 것은 POSTINSTALL(새 exe 가 깔린 뒤)이고, 설치가 거기까지 못 가면 DISABLED 로 남아 다음 앱 시작 때 GUI 가 알린다.
Var GpvRemoteLogonServiceExisted
!macro GPV_STOP_REMOTE_LOGON_SERVICE
  StrCpy $GpvRemoteLogonServiceExisted 0
  ClearErrors
  ReadRegStr $R6 HKLM "SYSTEM\CurrentControlSet\Services\GitpervisorRemoteLogon" "ImagePath"
  ${IfNot} ${Errors}
    StrCpy $GpvRemoteLogonServiceExisted 1
    nsExec::Exec '"$SYSDIR\sc.exe" config GitpervisorRemoteLogon start= disabled'
    Pop $0
    nsExec::Exec '"$SYSDIR\sc.exe" failure GitpervisorRemoteLogon reset= 0 actions= ""'
    Pop $0
    ; sc stop 은 멈춰 있으면 1062(ERROR_SERVICE_NOT_ACTIVE), 없으면 1060 으로 끝난다 — 출력을 읽지 않고 그 코드로 STOPPED 를 판정한다.
    ; 멈추는 중(STOP_PENDING)에는 1061 이다. 30초(500ms × 60) 뒤에도 안 멈추면 서비스 프로세스를 끝낸다.
    StrCpy $R9 0
    gpv_remote_logon_wait_stopped:
      nsExec::Exec '"$SYSDIR\sc.exe" stop GitpervisorRemoteLogon'
      Pop $0
      ${If} $0 = 1062
      ${OrIf} $0 = 1060
        Goto gpv_remote_logon_stopped
      ${EndIf}
      IntOp $R9 $R9 + 1
      ${If} $R9 < 60
        Sleep 500
        Goto gpv_remote_logon_wait_stopped
      ${EndIf}
      nsExec::Exec '"$SYSDIR\taskkill.exe" /F /FI "SERVICES eq GitpervisorRemoteLogon"'
      Pop $0
    gpv_remote_logon_stopped:
    ; 서비스의 정지 처리는 도우미 · 캡쳐 손자를 거두고 끝나지만, 남은 것이 있으면 이미지가 풀릴 때까지 10초(500ms × 20)만 기다린다 —
    ; 그래도 잡혀 있으면 템플릿의 파일 교체가 다시 시도를 묻는다.
    StrCpy $R9 0
    gpv_remote_logon_wait_agent:
      ClearErrors
      FileOpen $R8 "$INSTDIR\gitpervisor-remote-agent.exe" a
      ${IfNot} ${Errors}
        FileClose $R8
        Goto gpv_remote_logon_agent_released
      ${EndIf}
      ${IfNot} ${FileExists} "$INSTDIR\gitpervisor-remote-agent.exe"
        Goto gpv_remote_logon_agent_released
      ${EndIf}
      IntOp $R9 $R9 + 1
      ${If} $R9 < 20
        Sleep 500
        Goto gpv_remote_logon_wait_agent
      ${EndIf}
    gpv_remote_logon_agent_released:
  ${EndIf}
!macroend

; 함께 실은 별도 창 편집기(EDITOR = figvisor · filmvisor · pdfvisor)는 앱이 떼어 띄우고 끄지 않는다 — 저장 안 한 작업이 있을 수 있어 설치 프로그램도
; 죽이지 않는다. 실행 중인 exe 는 덮어쓰거나 지울 수 없지만 이름은 바꿀 수 있다. 그래서 <편집기>.old<N>.exe 로 비켜 두고 새 판을 제자리에
; 깐다 — 떠 있던 편집기는 비켜 둔 파일로 계속 돌고, 그 파일은 다음 설치나 재부팅 때 지워진다(재부팅을 요구하지는 않는다).
; 비킨 뒤 바로 사본을 제자리에 둔다 — PREINSTALL 은 템플릿의 "앱을 끌까요" 확인보다 먼저 돌아서, 거기서 취소하면 설치가 멈춘 채
; <편집기>.exe 가 없는 설치가 남는다. 사본을 못 만들면(디스크 부족 등) 이름을 되돌려 템플릿의 파일 교체 오류 창에 맡긴다.
!macro GPV_MOVE_RUNNING_EDITOR_ASIDE EDITOR
  ; 지난번에 비켜 둔 것 — 아직 실행 중이면 조용히 실패한다
  Delete "$INSTDIR\${EDITOR}.old*.exe"
  ${If} ${FileExists} "$INSTDIR\${EDITOR}.exe"
    ClearErrors
    ; 실행 중인 exe 는 이미지로 매핑돼 있어 쓰기로 열리지 않는다
    FileOpen $R8 "$INSTDIR\${EDITOR}.exe" a
    ${IfNot} ${Errors}
      FileClose $R8
    ${Else}
      StrCpy $R9 0
      gpv_${EDITOR}_aside_name:
        IntOp $R9 $R9 + 1
        StrCpy $R7 "$INSTDIR\${EDITOR}.old$R9.exe"
        IfFileExists $R7 gpv_${EDITOR}_aside_name
      ClearErrors
      Rename "$INSTDIR\${EDITOR}.exe" $R7
      ${IfNot} ${Errors}
        ; CopyFiles(SHFileOperation)는 셸 복사 엔진 · 변경 알림을 거친다 — 설치 폴더를 셸이 다시 훑게 할 이유가 없어 복사만 하는 CopyFileW 를 쓴다.
        System::Call 'kernel32::CopyFileW(w "$R7", w "$INSTDIR\${EDITOR}.exe", i 1) i .R6'
        ${If} $R6 = 0
          Delete "$INSTDIR\${EDITOR}.exe"
          Rename $R7 "$INSTDIR\${EDITOR}.exe"
        ${Else}
          Delete /REBOOTOK $R7
          SetRebootFlag false
        ${EndIf}
      ${EndIf}
    ${EndIf}
  ${EndIf}
!macroend

; 업데이트 설치는 앱이 스스로 끝나는 것과 경주한다 — 업데이터는 설치 프로그램을 띄운 직후 앱을 끝내고, 템플릿의
; CheckIfAppIsRunning 은 KillProcess 뒤 0.5초만 기다린 다음 곧바로 gitpervisor.exe 를 덮어쓴다. 메모리가 빠듯해 앱이 늦게
; 내려가면 "다음 파일을 열 수 없습니다"가 뜨고, "무시"를 누르면 exe 만 옛 판으로 남은 섞인 설치가 된다(2026-12-04 v0.18→v0.21:
; 디스크 96% · 커밋 92% 상태에서 두 번 연달아 실패, 재부팅 뒤 성공). 업데이트일 때만 exe 를 쓸 수 있게 될 때까지 기다린다 —
; 직접 띄운 설치는 사용자가 앱을 켜 둔 채일 수 있어, 기다리지 않고 템플릿의 "앱을 끌까요" 확인으로 바로 간다.
!macro NSIS_HOOK_PREINSTALL
  !insertmacro GPV_STOP_REMOTE_LOGON_SERVICE
  ; 메인 exe 풀림 대기보다 먼저 한다 — 대기가 끝난 뒤에 130MB 복사가 끼면 "쓸 수 있음"을 본 때와 템플릿이 덮어쓰는 때 사이가
  ; 벌어져, 그 틈에 gitpervisor.exe 가 다시 잡혀 "열 수 없습니다" 창이 뜬 적이 있다(2026-12-19 VM 실기 1회, 잡은 쪽은 못 밝혔다).
  !insertmacro GPV_MOVE_RUNNING_EDITOR_ASIDE figvisor
  !insertmacro GPV_MOVE_RUNNING_EDITOR_ASIDE filmvisor
  !insertmacro GPV_MOVE_RUNNING_EDITOR_ASIDE pdfvisor
  ${If} $UpdateMode = 1
  ${AndIf} ${FileExists} "$INSTDIR\${MAINBINARYNAME}.exe"
    StrCpy $R9 0
    gpv_wait_for_exe_release:
      ClearErrors
      ; 실행 중인 exe 는 이미지로 매핑돼 있어 쓰기로 열리지 않는다
      FileOpen $R8 "$INSTDIR\${MAINBINARYNAME}.exe" a
      ${IfNot} ${Errors}
        FileClose $R8
        Goto gpv_exe_released
      ${EndIf}
      IntOp $R9 $R9 + 1
      ; 30초(500ms × 60) 뒤에는 템플릿의 종료 처리에 넘긴다
      ${If} $R9 < 60
        Sleep 500
        Goto gpv_wait_for_exe_release
      ${EndIf}
    gpv_exe_released:
  ${EndIf}
!macroend

; 터미널에서 `gitpervisor` 로 앱을 열 수 있게 설치 폴더를 시스템 PATH 에 넣는다(이미 떠 있으면 single-instance 가 그 창을 앞으로 가져온다).
; PATH 는 레지스트리를 직접 다룬다 — [Environment]::Get/SetEnvironmentVariable 은 %SystemRoot% 같은 항목을 펼친 채 REG_SZ 로
; 되써서 시스템 PATH 를 망가뜨린다. 그래서 펼치지 않고 읽고(DoNotExpandEnvironmentNames) REG_EXPAND_SZ 로 쓴다.
; 업데이트 재설치에도 돌지만 이미 있으면 손대지 않는다. 실패해도 설치는 계속한다 — 명령 하나 없다고 앱 설치를 막을 일은 아니다.
!macro NSIS_HOOK_POSTINSTALL
  nsExec::Exec `powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -Command "$$k=[Microsoft.Win32.Registry]::LocalMachine.OpenSubKey('SYSTEM\CurrentControlSet\Control\Session Manager\Environment',$$true); $$p=[string]$$k.GetValue('Path','',[Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames); $$d='$INSTDIR'.TrimEnd('\'); if(-not ($$p -split ';' | ? { $$_.TrimEnd('\') -ieq $$d })){ $$k.SetValue('Path',((@($$p.TrimEnd(';'),$$d) | ? { $$_ }) -join ';'),[Microsoft.Win32.RegistryValueKind]::ExpandString) }"`
  Pop $0
  ; 이미 떠 있는 탐색기 · 터미널이 새 PATH 를 받게 알린다(WM_SETTINGCHANGE). 이미 열려 있던 셸 창은 새로 열어야 한다.
  SendMessage 0xFFFF 0x1A 0 "STR:Environment" /TIMEOUT=5000
  ; 권한 창 없는 업데이트의 예약 작업 "Gitpervisor Update" 를 등록한다(DOCS/windows-silent-update-design.md §5 — 설치 = 이미 관리자
  ; 동의를 받은 순간). 업데이트 모드에서도 돈다 — 등록기는 같은 내용이면 손대지 않는다(조용한 업데이트 중에는 그 작업이 실행 중이다).
  ; 실패해도 설치는 계속한다 — 등록이 안 되면 업데이트가 권한 창 경로로 갈 뿐이다.
  nsExec::Exec '"$INSTDIR\${MAINBINARYNAME}.exe" --gpv-register-update-task'
  Pop $0
  ; 원격 데스크톱의 권한 입력 중계(SYSTEM 예약 작업 "Gitpervisor Remote Input", DOCS/remote-desktop-design.md 부록 D-6)를 등록한다.
  ; 매번 덮어쓴다. 실패해도 설치는 계속한다 — 등록이 안 되면 원격 조작이 승격 창에 닿지 않을 뿐이다.
  nsExec::Exec '"$INSTDIR\${MAINBINARYNAME}.exe" --gpv-register-remote-input-task'
  Pop $0
  ; PREINSTALL 이 멈춘 로그온 화면 서비스를 되살린다 — 경로(설치 폴더) · 보안 설명자는 그대로라 시작 유형과 실패 동작만 되돌린다.
  ; 사본(logon.json · 키)은 판과 상관없는 모양이라 다시 쓰지 않는다 — 기기 목록과 어긋나면 설정 › 원격이 [다시 맞추기](승격 refresh)를
  ; 보인다(사용자 프로필이 필요해 설치 프로그램은 못 쓴다). 서비스 · net · 도우미는 같은 폴더 exe 라 판이 함께 바뀐다.
  ${If} $GpvRemoteLogonServiceExisted = 1
    nsExec::Exec '"$SYSDIR\sc.exe" config GitpervisorRemoteLogon start= auto'
    Pop $0
    nsExec::Exec '"$SYSDIR\sc.exe" failure GitpervisorRemoteLogon reset= 86400 actions= restart/5000/restart/30000/restart/60000'
    Pop $0
    nsExec::Exec '"$SYSDIR\sc.exe" start GitpervisorRemoteLogon'
    Pop $0
  ${EndIf}
!macroend

; 설치 폴더를 지우기 전(템플릿의 Section Uninstall 맨 앞)에 예약 작업과 그 사본 폴더를 거둔다 — 제거 프로그램의 RMDir "$INSTDIR" 는
; 비어 있을 때만 지우므로 update-staging 이 남으면 폴더째 남는다. 업데이트 모드의 제거 단계에서는 둘 다 다음 판이 쓴다.
; schtasks 는 $SYSDIR 절대 경로로 부른다 — 관리자 권한 제거 프로그램이 PATH 로 exe 를 찾지 않게.
!macro NSIS_HOOK_PREUNINSTALL
  !insertmacro GPV_MOVE_RUNNING_EDITOR_ASIDE figvisor
  !insertmacro GPV_MOVE_RUNNING_EDITOR_ASIDE filmvisor
  !insertmacro GPV_MOVE_RUNNING_EDITOR_ASIDE pdfvisor
  ${If} $UpdateMode <> 1
    nsExec::Exec '"$SYSDIR\schtasks.exe" /Delete /TN "Gitpervisor Update" /F'
    Pop $0
    nsExec::Exec '"$SYSDIR\schtasks.exe" /Delete /TN "Gitpervisor Remote Input" /F'
    Pop $0
    RMDir /r "$INSTDIR\update-staging"
    ; 로그온 화면 서비스 · 그 사본 저장소(호스트 키 사본이 남지 않게) · 이벤트 원본. 저장소는 서비스가 있었을 때만 지운다 — 그때는
    ; 승격 단계가 SYSTEM · 관리자 전용으로 만든 폴더라 일반 사용자가 정션으로 바꿔치기할 수 없다. 서비스가 없는데 그 이름의 폴더가
    ; 있다면 남이 만든 것일 수 있어 RMDir /r 로 따라 들어가지 않는다. perMachine 이라 $APPDATA 는 %ProgramData% 다(템플릿 SetContext).
    !insertmacro GPV_STOP_REMOTE_LOGON_SERVICE
    ${If} $GpvRemoteLogonServiceExisted = 1
      nsExec::Exec '"$SYSDIR\sc.exe" delete GitpervisorRemoteLogon'
      Pop $0
      RMDir /r "$APPDATA\Gitpervisor\remote-logon"
      RMDir "$APPDATA\Gitpervisor"
    ${EndIf}
    DeleteRegKey HKLM "SYSTEM\CurrentControlSet\Services\EventLog\Application\GitpervisorRemoteLogon"
  ${EndIf}
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  nsExec::Exec `powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -Command "$$k=[Microsoft.Win32.Registry]::LocalMachine.OpenSubKey('SYSTEM\CurrentControlSet\Control\Session Manager\Environment',$$true); $$p=[string]$$k.GetValue('Path','',[Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames); $$d='$INSTDIR'.TrimEnd('\'); $$n=($$p -split ';' | ? { $$_.TrimEnd('\') -ine $$d }) -join ';'; if($$n -ne $$p){ $$k.SetValue('Path',$$n,[Microsoft.Win32.RegistryValueKind]::ExpandString) }"`
  Pop $0
  SendMessage 0xFFFF 0x1A 0 "STR:Environment" /TIMEOUT=5000
  ; 실행 중이라 비켜 둔 편집기가 남아 템플릿의 RMDir "$INSTDIR" 가 실패했다 — 재부팅 때 그 파일이 지워진 뒤 비어 있으면 폴더도 지운다.
  ${If} ${FileExists} "$INSTDIR\figvisor.old*.exe"
  ${OrIf} ${FileExists} "$INSTDIR\filmvisor.old*.exe"
  ${OrIf} ${FileExists} "$INSTDIR\pdfvisor.old*.exe"
    RMDir /REBOOTOK "$INSTDIR"
    SetRebootFlag false
  ${EndIf}
!macroend
