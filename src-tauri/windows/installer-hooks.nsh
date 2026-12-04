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
