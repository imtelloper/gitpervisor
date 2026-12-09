; Tauri NSIS 템플릿에 끼우는 훅(tauri.conf.json bundle.windows.nsis.installerHooks).
;
; 업데이트 설치는 앱이 스스로 끝나는 것과 경주한다 — 업데이터는 설치 프로그램을 띄운 직후 앱을 끝내고, 템플릿의
; CheckIfAppIsRunning 은 KillProcess 뒤 0.5초만 기다린 다음 곧바로 gitpervisor.exe 를 덮어쓴다. 메모리가 빠듯해 앱이 늦게
; 내려가면 "다음 파일을 열 수 없습니다"가 뜨고, "무시"를 누르면 exe 만 옛 판으로 남은 섞인 설치가 된다(2026-12-04 v0.18→v0.21:
; 디스크 96% · 커밋 92% 상태에서 두 번 연달아 실패, 재부팅 뒤 성공). 업데이트일 때만 exe 를 쓸 수 있게 될 때까지 기다린다 —
; 직접 띄운 설치는 사용자가 앱을 켜 둔 채일 수 있어, 기다리지 않고 템플릿의 "앱을 끌까요" 확인으로 바로 간다.
!macro NSIS_HOOK_PREINSTALL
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
!macroend

; 설치 폴더를 지우기 전(템플릿의 Section Uninstall 맨 앞)에 예약 작업과 그 사본 폴더를 거둔다 — 제거 프로그램의 RMDir "$INSTDIR" 는
; 비어 있을 때만 지우므로 update-staging 이 남으면 폴더째 남는다. 업데이트 모드의 제거 단계에서는 둘 다 다음 판이 쓴다.
; schtasks 는 $SYSDIR 절대 경로로 부른다 — 관리자 권한 제거 프로그램이 PATH 로 exe 를 찾지 않게.
!macro NSIS_HOOK_PREUNINSTALL
  ${If} $UpdateMode <> 1
    nsExec::Exec '"$SYSDIR\schtasks.exe" /Delete /TN "Gitpervisor Update" /F'
    Pop $0
    nsExec::Exec '"$SYSDIR\schtasks.exe" /Delete /TN "Gitpervisor Remote Input" /F'
    Pop $0
    RMDir /r "$INSTDIR\update-staging"
  ${EndIf}
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  nsExec::Exec `powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -Command "$$k=[Microsoft.Win32.Registry]::LocalMachine.OpenSubKey('SYSTEM\CurrentControlSet\Control\Session Manager\Environment',$$true); $$p=[string]$$k.GetValue('Path','',[Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames); $$d='$INSTDIR'.TrimEnd('\'); $$n=($$p -split ';' | ? { $$_.TrimEnd('\') -ine $$d }) -join ';'; if($$n -ne $$p){ $$k.SetValue('Path',$$n,[Microsoft.Win32.RegistryValueKind]::ExpandString) }"`
  Pop $0
  SendMessage 0xFFFF 0x1A 0 "STR:Environment" /TIMEOUT=5000
!macroend
