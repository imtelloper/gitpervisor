# 원격 데스크톱 — 로그아웃 상태 · 재부팅 직후의 로그온 화면에서도 접속 · 로그온(설계서)

작성 2026-12-09 · 개정 1(같은 날 — 독립 검토 두 건 반영, §11) · 상태: **P1~P9 구현 · Windows VM 실기(부록 D-9 — 2026-12-10)** · 상위 문서 `DOCS/remote-desktop-design.md`(이하 "본 설계서")

이 문서는 본 설계서 §3.2 · §5.6이 M2a/M3로 미뤄 둔 "Windows 서비스 모드" 가운데 **로그온한 사용자가 없을 때(와 주인 세션이
앱 없이 잠겨 있을 때)만** 필요한 몫을 떼어 먼저 만드는 설계다. 본 설계서의 서비스 모드 전체(무인 PIN · 관리자 재인증 파이프 ·
net 상시 서비스)를 이번에 만들지 않는 이유는 §2에서 비교한다.

표기: `[실측]` 이 저장소에서 잰 것 · `[미확인]` 재지 않은 추론(P0 또는 실기 항목으로 남긴다) · `[가정]` 정한 값(실기 뒤 다시 정한다) ·
코드 경로는 `파일:함수`.

---

## 0. 결정 요약

| 무엇 | 결정 |
|---|---|
| 구조 | **안 A — "로그온 화면 전용 서비스"**. SCM 서비스 하나(`GitpervisorRemoteLogon`, LocalSystem, 네트워크 없음)가 **받아야 할 때만** net을 **특권을 지운 LocalService 토큰**의 자식으로 띄우고, 콘솔 세션에 SYSTEM 도우미를 붙인다. 사용자 앱이 키를 임대해 가면 손을 뗀다(§2, §4) |
| net 권한 | `LogonUserW(LocalService)` → `CreateRestrictedToken(DISABLE_MAX_PRIVILEGE)` — **특권은 `SeChangeNotifyPrivilege` 하나** · 무결성은 `SetTokenInformation(TokenIntegrityLevel)`로 High까지 내린다(그대로면 System — P0 1). 프로세스 · 스레드 보안 설명자는 **소유자도 SYSTEM**(`O:SYD:P(A;;GA;;;SY)`) — 소유자가 LocalService로 남으면 남의 LocalService 프로세스가 소유자 권한(WRITE_DAC)으로 DACL을 고쳐 메모리를 연다(P0 2 실측). 두 번째 서비스(가상 계정 · 제한 SID)는 대안으로만 남긴다(§4.1) |
| 비밀은 디스크에 두지 않는다 | 호스트 키 · 허용 기기는 **net의 stdin 첫 프레임**으로 넘기고, net의 감사 줄은 stdout으로 받아 서비스가 쓴다. net은 디스크에 아무것도 쓰지 않는다(§4.1) |
| 신원 | 사용자 프로필의 **호스트 키를 그대로 복사**한다 — 뷰어의 호스트 주소가 바뀌지 않는다. 복사는 사용자가 켤 때 **UAC 승격 단계**가 하고, 서비스는 보안 설명자를 검사한 `%ProgramData%` 사본만 읽는다(§3) |
| 누가 들어오나 | 기기별로 **"로그아웃 상태에서도 접속"을 명시로 켠 기기만**(그 기기는 "승인 없이 바로 접속" · 제어 허용이 켜져 있어야 한다). 기본 꺼짐(§3.3) |
| 도우미가 닿는 곳 | **Winlogon 데스크톱(로그온 · 암호 · Ctrl+Alt+Del 화면)만**. 기본 데스크톱은 서비스가 "콘솔 사용자 = 주인"을 확인해 준 뒤에만 — 그 전에는 영상 보류 · 입력 버림(§4.2) |
| 키 하나에 수신 하나 | 사용자 GUI는 net을 띄우기 전에 서비스의 **임대 파이프**에서 키를 받아 가고, 그때마다 허용 기기 스냅숏을 보내 사본을 **줄이기만** 한다(§4.3) |
| 로그온 뒤 | 서비스가 `Bye { hostHandover }`로 끊고 뷰어가 **같은 주소로 자동 재접속**, 사용자 net이 자동 승인한다. 인계가 실패하거나 끊기면 **콘솔을 잠근다**(§4.4) |
| 범위 | Windows 10 · 11(콘솔 세션) + **macOS 로그인 창**(2026-12-09 사용자 결정 Q8 — LaunchDaemon + LoginWindow LaunchAgent, §7.1). Server는 설계만(실기 VM 없음), macOS는 실기 장비가 없어 단계마다 "실기 필수(맥)". Linux GNOME은 "불가 + 대안"(§7.2) |

---

## 1. 목표 · 범위 · 범위 밖

### 1.1 문제

호스트 net(`gitpervisor-remote-net --host`)은 GUI의 자식이고(`remote_host_link.rs:start_if_enabled` · `ensure_host_net_child`),
도우미는 net의 자식이다(`host_agent_link.rs:child_agent_launcher`). 상태(`host.json` · `host.key` · `audit.log`)는 GUI 데이터 폴더
`%APPDATA%\com.greathoon.gitpervisor\remote-host\`에 있다(`remote_host_link.rs:host_net_state_dir` → `state.rs:data_root`).
그래서 로그오프하면 셋이 같이 사라지고, 재부팅 뒤 아무도 로그온하지 않은 PC에는 받는 프로세스가 없다. Windows 업데이트 뒤의
자동 로그온 + 잠금(ARSO)으로 주인 세션이 잠긴 채 떠 있어도 앱은 자동 시작하지 않으므로(이 앱에는 자동 시작 등록이 없다) 역시 받는
프로세스가 없다.

D-6 · D-7의 SYSTEM 예약 작업("Gitpervisor Remote Input")은 **사용자 세션의 도우미가 요청할 때만** 도는 런처라(`input_relay_windows.rs:run_input_relay_launcher`가
세션마다 도우미 파이프를 찾는다) 사용자 앱이 없으면 아무 일도 하지 않는다.

### 1.2 목표

1. 등록된 뷰어가 **같은 호스트 주소로** 접속해, 로그오프 상태 · 재부팅 직후의 로그온 화면 · 앱 없이 잠긴 주인 세션(ARSO)을 보고
   키보드 · 마우스로 로그온 · 잠금 해제할 수 있다(필요하면 Ctrl+Alt+Del).
2. 주인이 로그온하면 사용자 세션의 앱이 이어받아, 뷰어는 약 10초 안에`[가정 — 목표치]` 그 사용자의 데스크톱에서 평소의 세션
   (파일 · 클립보드 포함)을 이어 간다.
3. 사용자 앱이 키를 쥐고 있는 동안 서비스는 **네트워크를 열지 않는다** — 지금의 자식 모드 동작은 그대로다.

### 1.3 범위 밖(이번에 만들지 않는다 — 이유)

| 항목 | 이유 |
|---|---|
| 처음 설치하고 아무도 설정하지 않은 PC | 기기 등록 · 자동 승인 · 켜기가 전부 로그온한 사용자의 GUI에서 일어난다. 그 전에는 믿을 기기가 없다 |
| 절전 · 최대 절전 중 깨우기, BitLocker PIN · 부팅 전 암호 | 본 설계서 §5.6 (d)(e) — OS가 막는다 |
| RDP 세션 · 빠른 사용자 전환으로 갈라진 비콘솔 세션의 화면 | 본 설계서 §5.6 5. 서비스는 **콘솔 세션**만 다룬다. 주인 앱이 비콘솔 세션에 있을 때 임대를 놓을지는 §9-Q12 |
| Server Core | GUI가 없어 켤 수 없다 |
| 다른 계정의 데스크톱 | 콘솔 사용자가 주인이 아니면 받지 않는다(§4.2) |
| 무인 PIN · 관리자 재인증 파이프 · 선점 | 본 설계서 M2의 나머지. 이 기능은 "자동 승인 기기"라는 이미 있는 신뢰에 기기별 명시 켜기를 더한 것만 쓴다 |
| 로그온 화면의 파일 전송 · 클립보드 | 사용자가 없는 화면에서 쓸 곳이 없고, net이 LocalService라 사용자 파일을 읽지도 못한다. **net에서 끈다**(§4.5) |
| 방화벽 인바운드 규칙 추가 | 만들지 않는다 — 홀펀칭이 막히면 릴레이로 간다(§6) |
| macOS FileVault 부팅 전 잠금 해제 화면 · 맥의 "앱 없이 잠긴 주인 세션" | FileVault 화면은 OS가 뜨기 전이다(본 설계서 §5.6 (e)). 맥의 잠금 화면은 로그인 창 세션이 아니라 사용자 세션 안이라 LoginWindow 에이전트가 닿지 않는다`[미확인]` — Windows의 Q5 "받음"은 맥에 없다(§7.1) |

---

## 2. 구조 안 비교

### 2.1 세 안

- **안 A — 로그온 화면 전용 서비스(채택).** SCM 서비스 `GitpervisorRemoteLogon`(LocalSystem, 자동 시작)의 본체는 도우미 exe의 새 모드
  `gitpervisor-remote-agent.exe --logon-service`다. 하는 일: 세션 변경 감시 · 받을지 판정 · net 기동/정지와 그 stdio 중계 · 콘솔 세션에 SYSTEM
  도우미 기동 · 사용자 앱과의 임대 파이프 · 감사. **인터넷 바이트는 파싱하지 않는다.** net은 지금 자식 모드의 stdio 계약에 "시작 프레임"
  하나를 더해 쓰고, 서비스가 GUI 자리에 선다.
- **안 B — 기존 예약 작업 확장.** "Gitpervisor Remote Input"과 같은 SYSTEM 작업에 부팅 트리거 + 로그오프 이벤트 트리거를 붙여 같은 일을
  하는 상주 프로세스를 띄운다.
- **안 C — net을 늘 서비스가 돌리고 앱은 UI만.** 본 설계서 §3.2의 원안(M2a).

### 2.2 비교

| | A 로그온 전용 서비스 | B 예약 작업 확장 | C net 상시 서비스 |
|---|---|---|---|
| **보안** | SYSTEM 쪽은 네트워크 없음(도우미 크레이트에 네트워크 크레이트가 없다 — 본 설계서 §12.3 구조 테스트 그대로). net은 특권 없는 LocalService · 받아야 할 때만 소켓을 연다 | A와 같은 프로세스 구성이지만 **세션 변경 알림을 받을 정식 통로가 없다** — 판정이 늦을수록 다른 사용자 데스크톱이 보이는 틈이 길어진다 | 원칙상 가장 단단하다. 그러나 **net이 늘 LocalService라 사용자 파일을 못 읽는다** → 지금 net이 하는 파일 전송(`host_files.rs`)을 도우미로 옮겨야 한다 |
| **복잡도** | 서비스 본체 · 판정 상태 기계 · 임대 파이프 · 승격 단계 · net 시작 프레임 · 런처 비동기화 · 콘솔 도우미 모드 · 뷰어 자동 재접속(§8) | 정지 신호 · 장애 복구 · 업데이트 중 정지를 직접 만들어야 한다(작업 스케줄러의 `/End`는 강제 종료다) | 가장 크다 — GUI ↔ net 전송 교체, 파일 전송 이전, 재페어링 또는 키 이전, 관리자 재인증 파이프 |
| **업데이트** | NSIS 훅에서 서비스 정지 → 교체 → 시작. 업데이트는 사용자가 로그온해 있을 때 일어나 서비스가 대개 쉬고 있다 | `/End`로 죽이면 로그온 화면 세션의 눌린 키 정리가 돌지 않는다 | 업데이트 중 원격 세션 자체가 끊긴다(본 설계서 §5.6의 실패 모드 넷) |
| **장애 복구** | SCM 실패 동작 | 작업의 RestartOnFailure | SCM |
| **재사용** | D-6/D-7의 세션 기동(`input_relay_windows.rs:spawn_this_exe_as_system_in_session`) · 입력 데스크톱 따라가기(`RelayInputDesktopFollower`) · 세션 0 SAS(`raise_secure_attention_in_session_zero`) · SYSTEM 캡쳐 자식 기동(`create_suspended_relay_capture_child` · `relay_capture_desktop_path`) · 서버 검증(`pipe_server_is_this_agent`) · `session_guard.rs` 정리 · net 전체 | A와 같다 | net은 재사용, 나머지는 원안대로 새로 |
| **사용자가 하는 것** | 기기별로 켜기 + UAC 1번 | 같다 | 서비스 설치 + 재페어링(원안 §3.2) |

### 2.3 고른 이유

1. 이번 요구는 "앱이 없는 구간"뿐이다. 그 구간에만 서비스가 net을 돌리면 사용자 앱이 떠 있는 대부분의 시간에는 **지금 검증된 자식
   모드가 그대로** 돈다 — C처럼 전송 · 파일 전송 · 승인 경로를 다 바꿀 이유가 없다.
2. 세션 변경 알림 · 정지 신호 · SCM 복구는 서비스가 정식으로 받는 것이고, B는 그것을 흉내 내야 한다.
3. 필요한 Windows 조각은 D-6/D-7에서 만들어 Windows 10 · 11 VM에서 돌려 봤다 — 새로 만드는 것은 "누가 언제 띄우는가"와 그 경계다.
   (검토가 지적한 대로 그대로 가져다 쓸 수 없는 조각이 있다 — 직접 SYSTEM 캡쳐 경로 · 런처 비동기화 · 잠금 예외. §8에 단계로 넣었다.)

C는 버리지 않는다 — 무인 PIN(M2)을 만들 때 이 서비스가 그 런처 자리로 자란다(§8 끝).

---

## 3. 신원 · 신뢰

### 3.1 지금 저장 위치(확인한 것)

| 파일 | 위치 | 쓰는 쪽 |
|---|---|---|
| `host.json`(켜짐 · 릴레이 URL · 기기 목록) | `<data_root>\remote-host\` = `%APPDATA%\<identifier>\remote-host\` | net(`host_peers.rs:HostStateDir::save_config`), net이 못 답할 때 GUI가 `enabled`만(`remote_host_link.rs:write_reception_off_to_host_config`) |
| `host.key`(호스트 Ed25519 비밀키) | 같은 폴더 | net(`host_runtime.rs` → `load_or_create_secret_key_file`) |
| `audit.log` · `file-audit.log` · `host.pid` | 같은 폴더 | net |

호스트 주소 = 호스트 공개키 + 릴레이 URL 목록(본 설계서 §5.1). **키와 릴레이가 같으면 주소가 같다.** `%ProgramData%\Gitpervisor`는 지금 어떤
기능도 쓰지 않는다(저장소 grep 0건) — 이 기능이 처음 만든다.

### 3.2 서비스는 어디서 읽나 — 사본(채택)

| 안 | 판정 |
|---|---|
| 서비스(SYSTEM)가 사용자 프로필의 `remote-host\`를 직접 읽는다 | **탈락** — 본 설계서 T10 "SYSTEM은 사용자가 쓸 수 있는 경로를 읽지 않는다"(AnyDesk CVE-2024-12754 부류). 같은 사용자 권한의 프로그램이 `host.json`에 자기 뷰어를 심으면 다음 로그오프에 로그온 화면이 열린다 |
| 새 호스트 키(재페어링, 본 설계서 §3.2 원안) | **탈락** — 요구가 "같은 주소" |
| **사용자가 켤 때 승격 단계가 키 · 대상 기기 · 릴레이를 `%ProgramData%`로 복사** | **채택** — 아래 |

**사본 저장소** `%ProgramData%\Gitpervisor\remote-logon\`

| 경로 | 내용 | 보안 설명자 |
|---|---|---|
| `%ProgramData%\Gitpervisor\` | (부모) | **명시**: 소유자 SYSTEM, `D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;FRFX;;;BU)` + `(A;OICI;RC;;;OW)`(소유자 암시 권한 제거) |
| `remote-logon\` | (저장소) | 소유자 SYSTEM, `D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;RC;;;OW)` — 일반 사용자 · 비승격 관리자는 목록도 못 본다 |
| `remote-logon\logon.json` | `ownerSid` · `relayUrls` · `peers[]`(`viewerId` · `name` · `allowControl`) · `endpointId`(공개키 — 대조용) · `enabledAtUtc` · `appVersion` | 상속 |
| `remote-logon\host.key` | 사용자 `host.key`의 바이트 사본 | 상속 |
| `remote-logon\audit.log` | 로그온 화면 세션의 접속 기록(JSON Lines, `host_audit.rs`와 같은 형식 · 회전) — **서비스만 쓴다** | **명시**: `D:P(A;;FA;;;SY)(A;;FA;;;BA)(A;;FR;;;<ownerSid>)` |
| `remote-logon\handover.json` | 인계 대기 상태(§4.4) — 크래시 뒤 복구용 | 상속 |
| `remote-logon\revoke-queue\` | 사용자 GUI가 서비스에 닿지 못할 때 남기는 **회수 요청**(§3.3) | **명시**: `D:P(A;;FA;;;SY)(A;;FA;;;BA)(A;;0x2;;;<ownerSid>)`(주인은 파일 추가만) |

`audit.log` · `revoke-queue\`는 처음에 "상속 + 주인 줄"이었다 — `CreateDirectoryW` · `CreateFileW`에 DACL을 직접 주면 보호하지 않은 DACL이어도
부모의 상속 ACE가 붙지 않아 보호된 DACL에 주인 줄만 남았고, 서비스(SYSTEM)가 대기열을 못 열어 `storeRejected`, `audit.log`는 첫 줄 뒤 덧붙이기가
거부됐다`[실측 — VM 첫 실기]`. 그래서 SY · BA를 적는다. 이미 켠 PC는 검사(`check_logon_store_directory` · `check_logon_audit_log_access`)가
"SY에게 서비스가 하는 일의 권한이 없음"을 거절로 보고 [다시 맞추기](승격 `refresh`)가 아래 1처럼 옆으로 옮겨 새로 만든다. 그 객체는 소유자가 SY이고
BA 줄이 없어 승격 단계가 관찰 · 이름 바꾸기에 `SeBackupPrivilege`를 켠다(이름 바꾸기는 그 객체의 `SYNCHRONIZE` · 속성 읽기를 요구한다 — 부모의
하위 삭제로는 `DELETE`만 생긴다`[실측 — 개발기 임시 폴더]`). 회귀 테스트는 SDDL 문자열이 아니라 임시 폴더에 만든 실제 DACL을 읽는다.

**저장소 바꿔치기 대비(검토 C2)** — 표준 사용자는 `%ProgramData%` 아래에 폴더를 먼저 만들 수 있다(기본 ACL이 사용자에게 폴더 생성을 준다).
그래서 "이미 있으면 그대로 쓴다"가 아니다.

1. 승격 단계는 부모 · `remote-logon` 각각에 대해: 없으면 위 보안 설명자로 **만들면서** 붙이고(`CreateDirectoryW`의 `SECURITY_ATTRIBUTES`),
   있으면 `FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS`로 열어 **리파스 지점이 아니고 · 소유자가 SYSTEM 또는 BA이고 · DACL에
   SY · BA · (부모의) BU 읽기 밖의 쓰기 권한이 없는지** 본다. 어긋나면 그 폴더를 다른 이름으로 옮겨 두고(감사 + 이벤트 로그 한 줄) 새로
   만든다. 지우지 않는다 — 남이 심은 정션을 따라 엉뚱한 것을 지우지 않게.
2. 파일은 전부 `FILE_FLAG_OPEN_REPARSE_POINT`로 열어 일반 파일인지(`FILE_ATTRIBUTE_REPARSE_POINT` 아님 · 하드 링크 수 1) · 크기 상한
   (`logon.json` 64 KiB · `host.key` 1 KiB · 회수 요청 4 KiB)을 보고 한 번에 읽는다. 쓰기는 같은 폴더 임시 파일 → `MoveFileExW(REPLACE_EXISTING)`.
3. **서비스는 시작할 때와 다시 읽을 때마다** 1 · 2를 검사하고(바꾸지는 않는다), 어긋나면 **받지 않는다**(감사 + 이벤트 로그).

- **복사하는 주체**: 메인 exe의 승격 모드 `gitpervisor.exe --gpv-remote-logon-access enable <GUI PID>`. `pc_care/elevate.rs:ElevatedProgram`에
  고정 프로그램 하나를 더하고, 실행 전 `update_elevated_helper.rs:current_exe_if_under_program_files`로 설치 위치를 확인한다(dev 빌드 · 설치
  폴더를 바꾼 설치는 거부). 이 깃발은 `lib.rs:run`에서 Tauri builder 앞, 지금의 `run_remote_input_task_registrar` 옆에서 잡는다.
- **주인은 승격 토큰이 아니다(검토 13/M1)**: 표준 사용자가 다른 관리자의 암호로 승격하면(over-the-shoulder) 승격 프로세스는 **그 관리자
  계정**이다. 그래서 주인 = 인자로 받은 GUI PID의 프로세스 토큰 — 그 프로세스의 이미지 경로가 설치 폴더의 `gitpervisor.exe`이고 세션이 승격
  프로세스와 같은지 확인한 뒤 `TokenUser`를 읽는다. 사용자 프로필 경로는 그 토큰으로 `SHGetKnownFolderPath(FOLDERID_RoamingAppData, token)` —
  **환경 변수(`%APPDATA%`)를 쓰지 않는다**. 승격 관리자가 그 토큰을 여는지`[실측 P0 12]`: 같은 계정의 승격이면 그냥 열린다(`TOKEN_QUERY`).
  **다른 관리자 계정**(OTS 승격과 같은 처지)은 `SeDebugPrivilege`를 켜지 않으면 `OpenProcess`부터 거부(5), 켜면 열린다 → 승격 모드는 GUI PID를 열기 전에
  `SeDebugPrivilege`를 켠다(승격 관리자 토큰에는 꺼진 채로 있다). `SHGetKnownFolderPath`가 더 요구하는 `TOKEN_IMPERSONATE`는 재지 않았다`[미확인]`.
- **읽기 → 확인 → 쓰기는 같은 바이트로(TOCTOU)**: `host.json` · `host.key`를 위 2의 규칙으로 **한 번만** 읽고(사용자 프로필 쪽은
  `SECURITY_IDENTIFICATION` 가장 수준 플래그를 붙여 열어 파이프 · 장치로 바꿔치기된 경로가 승격 프로세스를 가장하지 못하게), 그 메모리로
  확인 창을 그리고 그대로 쓴다.
- **확인 창**: 복사 **전에** 승격 모드가 자기 창(Win32 대화상자)에 대상 기기 목록(이름 · ID 끝 12자)과 고정 문구 "이 기기들은 이 PC에
  아무도 로그인하지 않았을 때 로그인 화면을 보고 조작할 수 있습니다"를 보이고 확인받는다. 승격 창이라 중간 무결성 스크립트가 누르지
  못한다 — **다만 D-7 이후 같은 사용자 권한의 프로그램이 도우미를 조종해 UAC와 승격 창을 누를 수 있다**(D-7 "사실상 UAC 우회"). 이 확인
  창은 그 한계 위에 있다.
- **서비스에 알림**: 저장소를 쓴 뒤 서비스가 없으면 등록하고(§5.1), 있으면 사용자 정의 제어 코드(128)로 "저장소 다시 읽기"를 보낸다.
  CreateService의 기본 보안 설명자는 대화형 사용자(IU) · 서비스 로그온(SU)에도 사용자 정의 제어(`CR`)를 주므로(검토 15/M2 — 개정 전 문서의
  "관리자에게만"은 틀렸다) 등록 직후 `SetServiceObjectSecurity`로 IU · SU에서 `CR`을 뺀다. 남은 IU 권한은 조회뿐이다. `sc sdshow`로 확인(P0 12).

### 3.3 누가 들어오나

- **대상 = 기기별로 명시해 켠 기기**(검토 M5 — 개정 전 기본값 "자동 승인 기기 전부"를 바꿨다): 사용자 `host.json`의 페어 항목에 새 필드
  `logonAccess`(기본 거짓)를 두고, 설정의 기기 줄에 "로그아웃 상태에서도 접속" 스위치를 둔다. `auto_approve && allow_control`인 기기에서만
  켤 수 있고, 둘 중 하나를 끄면 같이 꺼진다(`auto_approve`가 `allow_control`에 묶인 지금 규칙 — `host.rs` `PeerUpdate`와 같은 모양). 켜는 것은
  올리는 변경이라 사용자 net의 세션 잠금(①, 제어 세션 뒤 10분) 중에는 막히고, 실제 효력은 승격 단계가 사본에 넣은 뒤다.
- 이유: 로그온 화면에는 승인할 사람이 없고, 로그온 뒤 사용자 net이 그 기기를 **승인 창 없이** 받아야 이어진다(§4.4) — 자동 승인이 전제다.
  그 위에서 "로그온 화면까지"는 더 넓은 권한이라 기기마다 따로 묻는다.
- **내리는 변경은 승격 없이 전파한다** — 기기 삭제 · `logonAccess` · 자동 승인 · 제어 끄기 · 받기 끄기. 세 길로 보낸다(검토 H3):
  1. **임대를 쥔 동안**: GUI가 net에 보낸 뒤 임대 파이프로 `RevokePeer { viewerId }` / `Disable`. 서비스가 사본에서 지우고 진행 중인 로그온
     화면 세션이면 끊는다.
  2. **매 `Acquire`에 스냅숏**: `{ endpointId, logonPeers(지금 logonAccess가 켜진 viewerId 집합), relayUrlsHash }`. 서비스는 사본의 기기를 **그
     집합과의 교집합으로 줄이기만** 한다(늘리는 것은 승격 단계뿐). `endpointId`가 사본과 다르면(사용자 키가 바뀜) **즉시 로그온 접속을 끄고
     사본을 지운다**(감사). 릴레이 해시가 다르면 받지 않고 어긋남으로 보고한다.
  3. **서비스에 닿지 못할 때**(서비스 정지 · 업데이트 중): GUI가 `revoke-queue\`에 회수 요청 파일을 하나 남긴다(내용은 회수 · 끄기뿐 — 늘리는
     요청은 형식에 없다. 심어도 할 수 있는 것은 회수뿐이다). 서비스는 시작 · 다시 읽기 · **받기 시작 직전**마다 그 폴더를 2의 규칙으로 읽어
     적용하고 지운다.
- **어긋남 표시**: `Status`로 서비스가 `endpointId` · 릴레이 해시 · 기기 ID 목록 · 판을 주고, GUI가 비교해 "로그아웃 접속 설정이 지금 설정과
  다릅니다 — [다시 적용]"(승격)을 보인다. **올리는 쪽 차이는 자동으로 맞추지 않는다.**
- **다중 사용자**: 저장소의 주인은 켠 사용자 하나(`ownerSid`)다. 다른 사용자 B가 켜면 주인이 B로 바뀌고 A의 사본은 지워진다(확인 창이 알린다).

### 3.4 감사 기록(검토 M6)

- **net이 아는 것**(세션 시작 · 종료 · 미등록 키 건수 · 시도 제한)은 net이 지금처럼 만들되 로그온 모드에서는 파일 대신 **stdout 메시지**로
  내보내고, 서비스가 받아 `audit.log`에 쓴다. 세션 시작에 `logonScreen: true`.
- **서비스가 직접 본 것**은 서비스가 스스로 쓴다 — net이 뚫려도 지워지거나 꾸며지지 않게: 받기 시작 · 멈춤(사유) · 콘솔 사용자 판정 ·
  주인 확인 · 인계 시작 · 성공 · 실패 · 잠금 실행 · 도우미 기동 · 종료 · 저장소 검사 실패 · 회수 적용 · 로그온 접속 켬 · 끔.
  인계 대기보다 먼저 온 임대(§4.3)로 끝난 인계는 인계 대기를 거치지 않아 `handoverStarted` 없이 `handoverSucceeded`만 남는다.
  인계 성패는 net 의 세션 끝 알림(`SessionChanged`)으로 가른다 — net 은 끝을 판정한 즉시(도우미 잠금 확인 · 연결 끝맺음 전에) 알린다
  (0.95.13 실기 2b: 정리 뒤에 알려 뷰어가 0.46초 먼저 떠난 인계가 성공으로 남았다). **한계**: 뷰어 프로세스가 강제 종료되면(QUIC 종료 신호
  없음) net 은 유휴 시간 초과 전까지 끝을 모른다 — 그 사이 임대가 오면 `handoverSucceeded` 로 남는다(0.95.13 실기 2a). 보안은 임대의 잠금
  깃발(GUI 의 30초 잠금)이 받친다.
- 같은 사건을 Windows 이벤트 로그(Application)에도 한 줄 — 관리자가 앱 없이도 본다.
- GUI의 접속 기록 화면은 사용자 `audit.log`와 서비스 `audit.log`를 시각순으로 합쳐 보인다(서비스 몫은 "로그인 화면" 표시). 다음 GUI 실행 때의
  부재 중 요약(본 설계서 §5.4)에 서비스 몫이 들어간다. 사용자는 서비스 기록을 못 지운다(읽기만).

---

## 4. 세션 흐름

### 4.1 프로세스 구성

```
 세션 0                                                          콘솔 세션
 ┌───────────────────────────────────────────────┐               ┌───────────────────────────────────────────────┐
 │ GitpervisorRemoteLogon (LocalSystem)           │ ③ 콘솔 세션에  │ gitpervisor-remote-agent --logon-child         │
 │  = gitpervisor-remote-agent --logon-service    │   SYSTEM 기동  │  (SYSTEM · stdin/stdout = ② 서버 쪽 핸들 ·     │
 │  · 세션 변경 · 받기 판정 · 임대 파이프 · 감사  │──────────────▶│   주인 확인 이벤트 핸들)                       │
 │  · 잡: net 하나 · 도우미마다 따로(한 잡=한 세션)│               │  · Winlogon 에서만 캡쳐 · 주입. 기본 데스크톱은 │
 │      │ ① stdio(시작 프레임 + GUI ↔ net 계약)    │               │    주인 확인 이벤트가 켜진 뒤에만               │
 │      ▼                                         │               │  · SYSTEM 캡쳐 자식(lpDesktop = 지금 입력 데스크톱)│
 │ gitpervisor-remote-net --host --logon-mode     │──② 클라이언트─▶│  · SAS → 청함 이벤트 → 서비스가 SendSAS        │
 │  (LocalService, 특권 = SeChangeNotify 하나)    │               └───────────────────────────────────────────────┘
 │  iroh 엔드포인트 = 사용자와 같은 호스트 키     │
 └───────────────────────────────────────────────┘
```

**net 기동(검토 C1 · C2 · I1 · 11 · 17)**

1. 서비스가 `LogonUserW("LocalService", "NT AUTHORITY", LOGON32_LOGON_SERVICE)` → `CreateRestrictedToken(DISABLE_MAX_PRIVILEGE)` —
   `DISABLE_MAX_PRIVILEGE`는 `SeChangeNotifyPrivilege` 말고 전부 지운다. LocalService 로그온 토큰에는 `SeImpersonatePrivilege` ·
   `SeAssignPrimaryTokenPrivilege` 등이 붙는데, 그대로 두면 net이 뚫렸을 때 Potato 부류로 SYSTEM이 된다. **이어서 `SetTokenInformation(TokenIntegrityLevel,
   S-1-16-12288)`로 무결성을 High로 내린다** — LocalService 서비스 로그온 토큰은 특권을 지워도 무결성이 System이다`[실측 P0 1]`. High로 내린 토큰으로도
   net 역할(user32 초기화 · 릴레이 HTTPS)은 그대로 됐다.
2. `CreateProcessAsUserW`: 창 없음 · cwd System32 · `lpDesktop = ""`(빈 문자열 — 창 스테이션 `Service-0x0-3e5$`. NULL도 이 시험(.NET 자식)에서는
   0xC0000142 없이 같은 곳으로 떴지만`[실측 P0 2]` 문서화된 쪽인 `""`를 쓴다) · `lpProcessAttributes` · `lpThreadAttributes` = **`O:SYD:P(A;;GA;;;SY)`** —
   같은 LocalService로 도는 남의 서비스가 이 프로세스를 열어 메모리(키)를 읽거나 코드를 넣지 못하게. **소유자 `O:SY`가 빠지면 소용없다**`[실측 P0 2]`:
   소유자가 생성 토큰의 LocalService로 잡히고, 소유자에게 암묵으로 주는 `READ_CONTROL` · `WRITE_DAC`로 남의 LocalService 프로세스가 DACL을 고쳐 쓴 뒤
   `PROCESS_VM_READ`까지 열었다. (`(A;;RC;;;OW)` OWNER RIGHTS 항목을 더해도 막히지만 `O:SY`가 더 단순하다.) · `CREATE_SUSPENDED` → 서비스의
   잡(`KILL_ON_JOB_CLOSE`)에 넣고 재개.
3. **stdin 첫 프레임 = 시작 프레임** `LogonBootstrap { hostSecretKey, relayUrls, peers }` — `peers`는 사본의 대상 기기를 **`auto_approve: true` ·
   `allow_control: true`로** 담은 `HostPeerRecord` 목록(검토 16: 이 타입을 `core`로 옮겨 서비스 쪽 도우미 크레이트가 만들 수 있게 한다). net은
   이것을 메모리 상태로 두고 **디스크에 아무것도 쓰지 않는다**(`host.json` · `host.key` · `host.pid` · `audit.log` 없음 — 상태 변경은 버리고, 감사 줄은
   stdout으로). 그래서 개정 전의 `run\` 작업 폴더 · 로그온 SID 관문이 사라졌다.
4. 승인 경로는 바꾸지 않는다(검토 17): 서비스가 `gui_attached = true`인 GUI로 서고, 허용 기기만 든 구성에 `auto_approve`가 켜져 있으므로 지금의
   `host.rs:HostPolicy::on_hello`가 그대로 `AutoGranted`를 낸다(목록 밖은 `NotPaired`로 핸드셰이크 전에 버려진다 — 본 설계서 §4.3 ⑤′). 정책 분기는
   필요 없다. **대신 서비스는 net → GUI 메시지를 계속 읽어야 한다** — 안 읽으면 net의 stdout이 막혀 net 전체가 선다. 승인 요청이 오면(오면 안 된다)
   즉시 거절로 답한다.
5. **승격 토큰 검사는 이 모드에서 건너뛴다 — 경로가 없어서다(검토 I1).** 지금 net은 시작 때 `lib.rs:host_start_refusal(ask_agent_whether_token_is_elevated(agent_exe))`로
   **도우미를 직접 띄워** 묻고, 그 도우미는 System 무결성이면 종료 코드 7 → net 4로 끝난다. 로그온 모드의 net에는 `--agent-exe`가 없고
   도우미를 직접 띄우는 런처도 없다(②만 있다) — "검사를 지운다"가 아니라 "net이 도우미를 띄우는 경로 자체가 없다"가 근거다. 인자 해석이
   `--logon-mode`와 `--agent-exe`를 같이 받으면 거절한다(테스트).

**P0 관문과 대안**: 위 1 · 2가 서비스에서 되는가 — 통과 기준 **"net 프로세스의 특권 = SeChangeNotify 하나 · 무결성 System 아님 · 다른 LocalService
프로세스가 OpenProcess 실패"**(P0 1 · 2). **결과(Win10 · 11 같음)**: 특권은 통과, 무결성은 그대로면 System이라 위 1의 High 낮추기를 더했고,
OpenProcess는 SD에 `O:SY`를 더해야 통과했다 — 둘 다 같은 경로 안에서 고쳐져 두 번째 서비스로 갈 이유가 없다. 안 되면 원안(본 설계서 §5.6)의 두 번째 SCM 서비스 `GitpervisorRemoteLogonNet`(가상 계정
`NT SERVICE\GitpervisorRemoteLogonNet` · 서비스 SID 유형 RESTRICTED · RequiredPrivileges = SeChangeNotify)로 간다. 그때 ①은 서비스가 서버인
이름 있는 파이프(net은 tokio 클라이언트 — `host_runtime.rs:run_host_net`이 `AsyncRead`/`AsyncWrite` 제네릭이라 진입점만 바뀐다)이고, net exe에
SCM 디스패처가 필요하다(net 크레이트는 `#![forbid(unsafe_code)]`라 디스패처는 `remote/bins` 쪽이나 안전한 래퍼 크레이트에 둔다). **제한 토큰 자식을
기본으로 고른 이유**: stdio 계약 · 잡 수명(서비스가 죽으면 net도 죽어 키를 쥔 고아가 없다) · 서비스 등록 하나를 그대로 지킨다. 검토는 두 길을
대등하게 제시했다.

**도우미 연결 ②(검토 I2 · I3 · I4)**

- net 크레이트는 `#![forbid(unsafe_code)]`(`remote/net/src/lib.rs:8`)라 DACL을 붙인 파이프 서버를 만들 수 없다. 그래서 **서비스가 서버**다:
  ⓐ net이 ①로 "도우미 띄워라 { 번호 }"를 보낸다 ⓑ 서비스가 `\\.\pipe\gitpervisor-remote-logon-agent-<서비스 PID>-<번호>`에 `-to-agent` ·
  `-from-agent`를 붙인 파이프 **두 개**(방향마다 하나 — 동기 핸들 하나를 stdin · stdout으로 같이 쓰면 파일 객체 잠금이 읽기 대기 중의 쓰기를
  멈춘다, 부록 D-6과 같은 함정)를 만든다 — 각각 `FILE_FLAG_FIRST_PIPE_INSTANCE` · 인스턴스 1 · `PIPE_REJECT_REMOTE_CLIENTS` · DACL `D:P(A;;GA;;;SY)(A;;GRGW;;;LS)` ⓒ 바탕 이름을 ①로 답한다 ⓓ net이
  두 이름(core `logon_agent_pipe_names`)을 tokio `ClientOptions`로 연다 ⓔ 서비스가 두 파이프 모두 `GetNamedPipeClientProcessId` = 자기 net 자식 PID인지 확인 — 다르면 끊고 실패(LS에 연결을 열어 준 대가를
  이 확인이 막는다) ⓕ **서버 쪽 핸들**을 도우미의 stdin(`-to-agent`) · stdout(`-from-agent`)으로 물려(`STARTF_USESTDHANDLES` + `PROC_THREAD_ATTRIBUTE_HANDLE_LIST`) 콘솔 세션에
  SYSTEM으로 띄우고 자기 사본을 닫는다. 도우미 쪽의 기존 `pipe_server_is_this_agent(pipe, own_exe, Some(0))`를 stdin · stdout 둘 다에 걸면 그대로 맞는다 — 서버 프로세스가
  같은 exe(`--logon-service`)이고 세션 0이다.
- `HostAgentLauncher`는 지금 동기 `Arc<dyn Fn() -> io::Result<HostAgentLink>>`(`host_agent_link.rs:46`, 호출 `host_session.rs` 세션 시작부)다. 로그온
  모드는 서비스 왕복을 기다려야 하므로 **future를 돌려주는 모양으로 바꾼다**(자식 모드 런처는 즉시 끝나는 future로 감싼다) — P3 범위에 넣었다.
  로그온 모드의 링크는 `child: None`이고, 그러면 net의 세션 끝 처리가 도우미 종료를 기다리지 않는다 → **도우미 종료를 기다리고 판단하는 것은
  서비스다**(아래).
- **도우미는 도우미마다 따로 만든 `KILL_ON_JOB_CLOSE` 잡에 넣고 서비스가 그 핸들을 쥔다** — net이 든 서비스 잡에는 못 넣는다. 세션 0 SYSTEM이
  콘솔 세션(1)에 `CREATE_SUSPENDED`로 띄운 프로세스는 **빈 잡**(서비스가 새로 만든 세션 0 잡)에는 들어가고 잡 핸들을 닫자 끝났지만`[실측 P0 3 — Win10 · 11]`,
  세션 0 프로세스(net)가 이미 든 잡에 넣으면 `AssignProcessToJobObject`가 오류 5로 실패했다 — 콘솔 하나만 든 잡은 된다`[실측 — VM 첫 실기, SYSTEM]`.
  한 잡에는 한 세션의 프로세스만 든다(검토 I4의 주장이 이 모양으로 맞았다). P0 3은 빈 잡으로만 재서 이것을 놓쳤고, 첫 실기에서 도우미 기동이
  `agentLaunchFailed` → 뷰어 `captureFailed`로 끝났다. 서비스가 죽으면 핸들이 닫혀 도우미도 같이 죽는다. 새 도우미가 섰는데 옛 도우미가 아직
  정리 중이면 그 잡은 옛 도우미가 끝날 때까지 쥔다(바로 놓으면 눌린 키 해제 · 잠금 전에 죽는다). 정상 끝은 그대로: 서비스가 도우미 핸들을 쥐고, 세션 끝 · 정지 때 링크를 닫아(도우미는 stdin EOF로
  `session_guard` 정리 — 눌린 키 해제 · 캡쳐 정지 · 잠금 규칙) 최대 5초`[가정]` 기다린 뒤 남으면 끝낸다(잡 강제 종료는 정리를 건너뛰므로 마지막
  수단이다). 캡쳐 손자는 도우미가 쥔 kill-on-close 잡에 든다(같은 세션 — D-7 3의 방식, 중첩 잡). 시작할 때 남은 `--logon-child`를 이미지 경로 +
  세션으로 찾아 내리는 정리(검토 21)는 잡이 거두므로 방어용으로만 남긴다.
- **`--logon-child`의 시작 조건**(정확한 모양만 · 다른 OS에서는 모르는 인자): 자기 토큰이 SYSTEM(무결성 RID ≥ 0x4000) · 자기 세션 ≠ 0 · stdin이
  파이프이고 `pipe_server_is_this_agent(pipe, own_exe, Some(0))` · 주인 확인 이벤트 핸들이 인자로 왔다. `agent_child_mode_refusal`(승격 토큰 거부)의
  예외는 이 모드와 D-6 모드뿐이다.

### 4.2 도우미가 닿는 곳 — Winlogon만, 기본 데스크톱은 주인 확인 뒤(검토 H1 · 14)

**규칙**: `--logon-child`는 입력 데스크톱이 **Winlogon**일 때만 영상을 보내고 입력을 넣는다. 입력 데스크톱이 **Default**이면(로그온이 끝나
사용자 데스크톱이 떴거나, 잠긴 세션의 LockApp — D-7 실측: LockApp은 입력 데스크톱을 바꾸지 않는다) **영상을 보류하고 입력을 버린다** — 서비스가
"콘솔 사용자 = 주인"을 확인해 **주인 확인 이벤트**(서비스가 만든 수동 리셋 이벤트, 도우미에 상속)를 켤 때까지. 뷰어에는 `HostNotice { handingOver }`
("넘겨받는 중").

이 규칙 하나가 닫는 것:
- **타인 로그온 경주**: 원격이 다른 계정으로 로그온하거나 그 순간 다른 사람이 로그온해도, 서비스가 세션 변경 알림을 받기 전의 틈에 그 데스크톱의
  첫 화면이 나가지 않는다(개정 전 §6의 "남는 위험"이 없어졌다).
- **배너 없는 SYSTEM 조작 · UIPI 우회**: 주인 확인 전에는 사용자 데스크톱에 SYSTEM 입력이 들어가지 않는다.

주인 확인 이벤트를 켜는 때: ⓐ 콘솔 세션의 사용자 SID = `ownerSid`(`WTSQueryUserToken` → `TokenUser`) — 앱 없이 잠긴 주인 세션(ARSO)이면 처음부터,
로그오프 상태에서 주인이 로그온하면 `WTS_SESSION_LOGON` 뒤. 끄는 때: 콘솔 세션 번호가 바뀜 · 콘솔 사용자가 주인이 아님. 이벤트는 서비스 → 도우미
한 방향이고 net을 거치지 않는다(net이 뚫려도 위조 못 한다).

**캡쳐 경로(검토 I5)**: 데스크톱을 따라 다시 띄우는 캡쳐는 지금 중계의 `RelayCaptureLauncher`에만 있다(D-7 3 · 5). `--logon-child`는 자기가 SYSTEM이라
중계가 없으므로 감독 루프(`capture_supervisor.rs`)에 **"SYSTEM 직접" 기동 경로**를 더한다 — `create_suspended_relay_capture_child`(자기 exe의 `--capture` ·
정규형 인자 · 핸들 목록 · 잡)를 재사용하고 `lpDesktop = relay_capture_desktop_path(지금 입력 데스크톱)`. SYSTEM이면 `desktop_is_elsewhere`는 거짓 —
데스크톱 전환으로 끝난 실행(22 · 23)은 원본 탓으로 다시 띄운다(D-7 5의 백오프 그대로).

**주입**: 자기가 SYSTEM이므로 중계 없이 — 주입 스레드가 `RelayInputDesktopFollower`와 같은 규칙으로 입력 데스크톱을 따라간다(이 스레드는 창 · 훅을
만들지 않는다). **SAS**: 도우미는 서비스가 물려준 세 번째 이벤트(`--sas-request-event`, 도우미 → 서비스 한 방향 · net을 거치지 않는다)만 켜고,
**서비스(LocalSystem · 세션 0)가 `SendSAS`를 직접 부른다**(`raise_logon_secure_attention_in_service` → `raise_secure_attention_sequence`). 콘솔 세션
SYSTEM이 부른 `SendSAS`는 무시되고`[실측 D-7 8]`, 도우미는 서비스의 kill-on-close 잡 안이라 세션 0 자식(`--input-relay-sas`)을 띄우지 못한다 —
잡 안의 프로세스는 다른 세션에 자식을 만들 수 없다(한 잡 = 한 세션, 3674a3a와 같은 제약). 처음 구현(`raise_secure_attention_in_session_zero`를
도우미가 부름)은 VM 시험 판 0.95.14 Server 2022에서 `--input-relay-sas could not be started in session 0: Access is denied. (os error 5)`로
2/2 실패했다(Server는 로그온 전 Ctrl+Alt+Del 요구가 기본이라 로그온 화면을 지나가지 못했다. Win11 VM은 그 요구가 꺼져 있어 드러나지 않았다 —
Win10 · 11에서도 그 정책을 켠 PC는 같다). 잡에 `BREAKAWAY_OK`를 주는 길은 잡 안의 다른 SYSTEM 자식(캡쳐)도 빠져나갈 수 있게 해 kill-on-close
보장을 깨므로 고르지 않았다. 서비스는 도우미가 떠 있고 뷰어 세션이 선 동안 · 1초에 한 번만 부른다(`logon_secure_attention_refusal`), 결과는
`service.log`의 `Ctrl+Alt+Del: SendSAS was called by the logon service (…)` 줄이다. **VM 재확인 전.** 서비스가 정책 값을 되돌리기 전에 죽으면
`SoftwareSASGeneration`이 1로 남는다 → **서비스가 시작할 때 점검해 되돌린다**(검토 L1 — 원래 값은 SAS 직전에 서비스가 `handover.json` 옆
`sas-policy.json`에 적어 둔다). 사용자 세션의 권한 입력 중계(D-7)는 잡 밖이라 세션 0 자식 경로를 그대로 쓴다. **안 하는 것**: 클립보드(`host_clipboard.rs`), D-6 중계 요청. 도우미 기동은 서비스가 net 실행당
분당 6회`[가정]`로 제한한다(검토 L2).

### 4.3 받을지 판정(서비스의 상태 기계 — 순수 함수)

입력: 저장소 구성 · 검사 통과 · 콘솔 세션 ID(`WTSGetActiveConsoleSessionId`, 전환 중 `0xFFFFFFFF`) · 콘솔 세션 사용자 SID · 그 세션의 잠김 여부 · 임대
보유 · 진행 중인 뷰어 세션 · 인계 기한.

| 상태 | 조건 | net |
|---|---|---|
| **쉼** | 저장소 없음 · 검사 실패 / 임대가 잡혀 있음 / 콘솔에 **주인 아닌** 사용자 / 콘솔 사용자가 주인이고 **잠기지 않음**(인계 대기 · 끝나는 콘솔 제외) / 콘솔 ID 모름(아래 "콘솔 모름" 제외) | 없음(소켓 0) |
| **받음** | 저장소 OK + 임대 없음 + (콘솔 세션에 사용자 없음 **또는** 콘솔 사용자 = 주인이고 잠김 **또는** 주인 GUI 가 끝난다고 알린 콘솔의 주인 · 풀림 — 아래 "주인 · 풀림인 끝나는 콘솔") | 떠 있음 |
| **인계 대기** | "받음"에서 뷰어 세션이 진행 중일 때 주인 데스크톱이 풀림(로그온 · 잠금 해제) | 그 세션만 이어 간다 — 새 Hello는 `Denied(Busy)`. 임대 요청 · 기한 120초`[가정]` · 뷰어 끊김에서 끝. 도우미가 옛 세션에 있으면(끊긴 주인 세션 복귀) 뷰어를 먼저 `hostHandover`로 넘기고 net 없이 임대 · 기한만 기다린다(§4.5 (5)) |
| **콘솔 모름** | "받음"(뷰어 세션 진행 중) · "인계 대기"에서 콘솔 ID가 `0xFFFFFFFF`(전환 중)가 됨 | 그대로 둔다. 번호가 정해지면 원래 상태로 돌아가 다시 판정한다. 10초(`LOGON_CONSOLE_UNKNOWN_GRACE_MS`)를 넘기면 세션을 `consoleUserChanged`로 끝내고 net을 내린 채 번호를 기다렸다가 풀린 사용자가 있으면 잠근다. 끝나는 콘솔은 세션이 없어도 받음 그대로 번호를 기다린다(net 을 내리지 않는다 — 아래) |

- 둘째 줄의 "주인 세션이 잠김"은 검토 9(ARSO)로 개정 전 기본값 "받지 않음"을 바꾼 것이다 — Windows 업데이트 재부팅이 가장 흔한 재부팅이고, 그때
  주인 세션은 자동 로그온 + 잠금이라 "사용자 없음"이 아니다. 앱이 떠 있으면 임대가 잡혀 있어 쉼이다.
- **계기(검토 22)**: 서비스는 `SERVICE_ACCEPT_SESSIONCHANGE | SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_PRESHUTDOWN`. 세션 알림은 `WTS_CONSOLE_CONNECT` ·
  `_DISCONNECT` · `WTS_REMOTE_CONNECT` · `_DISCONNECT` · `WTS_SESSION_LOGON` · `_LOGOFF` · `_LOCK` · `_UNLOCK` · `WTS_SESSION_TERMINATE`를 전부 계기로
  삼고, 알림이 판정의 입력이 아니라 "다시 판정하라"는 신호다(알림 순서에 기대지 않는다 — 순서는 P0 4에서 잰다). 그 밖의 계기: 임대 연결/끊김 ·
  저장소 다시 읽기 · net/도우미 종료. **시작 직후에는 알림을 기다리지 않고 직접 판정한다.** 부팅 직후 LogonUI가 아직 없으면 도우미 · 캡쳐가 실패하는데,
  캡쳐 백오프가 다시 띄우고 도우미 기동 실패는 2초 간격으로 다시 시도한다.
- **콘솔 사용자가 주인이 아닌 사람으로 바뀌면** 그 자리에서 `Bye { consoleUserChanged }` → net 정지. 도우미는 §4.2 규칙 때문에 그 데스크톱을 이미 보내지
  않고 있다.
- **콘솔 세션 번호가 바뀌면**(로그오프 → 새 로그온 화면 세션 · 빠른 사용자 전환) 진행 중인 세션을 끝낸다 — 도우미가 옛 세션에 있다. 사유는 새 콘솔이
  **사용자 없는 로그온 화면이고 인계 대기가 아니면 `hostHandover`**(뷰어가 스스로 다시 걸어 새 세션의 도우미에 닿는다), 다른 사용자 · 인계 대기 중이면
  `consoleUserChanged`(뷰어는 자동 재접속하지 않는다, §4.4 — [다시 접속]을 누르면 새 콘솔 세션의 도우미로 시작한다). 0.96.4 실기에서 로그오프 Bye 를 받은
  뷰어가 1초 안에 다시 걸어 서비스가 잠깐 받는 **끝나는 옛 세션**에 붙었다가 번호가 바뀌며 `consoleUserChanged`로 끝나 자동 재접속이 멈췄다(3회 중 1회).
  사유만 다르다 — 잠금 · net · 다음 상태는 같고, 다시 건 접속은 받기 판정을 처음부터 거친다. **예외 — 새 콘솔이 주인의 풀린 세션이면**(끊긴 주인 세션으로
  다시 로그온, §4.5 (5)) 세션을 끝내지 않고 새 번호에서 같은 번호의 로그온처럼 판정한다 → 인계 대기. 인계 대기 중의 번호 바뀜은 예외 없이 끝내고 잠근다.
- **끝나는 콘솔**(로그오프 · 시스템 종료 중인 세션 — 2026-12-28): 그 세션은 끝까지 "주인 · 잠김"으로 보여 서비스가 잠긴 주인 세션(ARSO · 잠근 채
  앱 종료)과 가르지 못한다. 그래서 인계 `Bye` 를 받고 다시 건 뷰어가 끝나는 세션의 도우미에 붙었다가, 그 도우미가 세션과 함께 걷힌 뒤 새 로그온 화면이
  서면 한 번 더 걸어야 했다(0.96.5 ~ 0.96.7 실기 — 옛 세션에 약 3초 머물고 다시 걸어 약 3초, 로그온 화면 시간당 상한도 한 칸 더 쓴다). 가르는 사실은
  세션 안의 프로세스만 안다(`GetSystemMetrics(SM_SHUTTINGDOWN)`) — 주인 GUI 가 종료 통지에서 임대를 놓기 **전에**, 그리고 net 에 인계를 청하기 전에
  임대 파이프로 `SessionEnding` 을 보낸다(§4.4). 서비스는 파이프 클라이언트의 세션 번호(`GetNamedPipeClientSessionId` — 요청에 실린 값이 아니다)를 끝나는
  콘솔로 적는다. 받기는 그대로 한다(net 을 띄우고 뷰어를 받는다) — **도우미만 띄우지 않고 쥔다**: net 의 `LogonLaunchAgent` 에 답을 미루고, 판정마다 다시
  본다. 콘솔 번호가 새 로그온 화면으로 넘어가면 판정은 그 세션을 **끝내지 않고** 새 번호에서 이어 가고(`agent_launch_held` — 옛 콘솔에 보여 준 것도 걷을
  도우미도 없다), 실행부가 새 번호에 도우미를 띄워 답한다. 뷰어는 붙은 채 기다리다 새 로그온 화면의 첫 영상을 받는다 — net 을 다시 띄우지도, 다이얼을 한 번
  더 돌지도 않는다. 새 콘솔이 다른 사용자면 쥔 세션도 위 규칙대로 `consoleUserChanged` 로 끝낸다. 콘솔 번호를 모르는 동안(전환 중)에 온 도우미 요청도 같은
  길로 쥔다(전에는 곧바로 `captureFailed` 였다). 쥐는 상한은 `SessionEnding` 을 받은 때부터 60초(`local_frame.rs:LOGON_AGENT_HOLD_MAX_MS`) — 지나면 그
  콘솔에 그대로 띄운다: 로그오프가 취소됐으면 세션이 살아 있고, 정말 끝나는 중이면 아래의 옛 길(도우미가 걷힌 뒤 `hostHandover`)로 떨어진다. 표시는 콘솔이
  다른 번호가 되면 지운다(세션 번호는 다시 쓰인다). net 은 그 답을 70초까지 기다리고(`host_logon_mode.rs:LOGON_AGENT_PIPE_REPLY_TIMEOUT_MS`), 기다리는
  동안에도 서비스의 끝내기(`LogonStopReceiving` — 시스템 종료면 `hostShutdown`) · 뷰어의 떠남으로 곧바로 끝난다(`host_session.rs:agent_link_or_session_end`).
  뷰어 화면은 그동안 "승인을 기다리는 중"이 아니라 따라가는 중 카드를 그린다(뷰어 net 의 상태는 `Granted` 뒤 `HelloAck` 전까지 승인 대기에 머문다 —
  `remoteViewerApprovalWaitIsReconnect`). GUI 가 알리지 못한 경우(임대가 없다 · 연결이 다른 요청에 묶였다 · 답 1초 초과 · GUI 가 먼저 죽었다)는 옛 길
  그대로다. 쥔 요청의 두 규칙(검토 2026-12-28): ① **인계 대기에서는 띄우지 않는다**(`logon_held_agent_may_start`) — 쥔 세션이 주인의 풀린 데스크톱을
  만나면(로그오프가 취소됐다 · 콘솔이 바뀌는 틈에 호스트 앞에서 로그온했다) 판정은 지금처럼 인계 대기로 가지만, 암호를 친 적 없는 뷰어에게 SYSTEM 도우미로
  그 데스크톱을 보내지 않는다. 그 세션은 주인 앱의 임대(인계 → 사용자 앱으로 다시 건다)나 인계 기한이 끝낸다 ② **쥔 동안에는 net 에 "사용자 데스크톱에
  닿았다"를 알리지 않는다**(`logon_owner_confirmed_reaches_net`) — 끝나는 주인 콘솔에서 켜진 표시를 들고 새 로그온 화면으로 넘어가면 그 세션은 15분
  시계(§4.6) 없이 로그온 화면에 머문다. 남은 한계: 따라가는 묶음이 아닌 접속(따라가기를 [취소]한 뒤의 [다시 접속] · 새 탭)이 쥔 상태에 걸리면 뷰어는 그동안
  "승인을 기다리는 중" 안내를 그린다 — 뷰어 net 이 `Granted` 를 따로 알리지 않아 창이 둘을 가르지 못한다. 실기(0.96.9 — 부록 D-9)에서 드러난 둘: ⓐ 임대에 세션 끝 잠금이 없으면(`lockOnSessionEnd:false` — 주인이 직접 로그온한 세션) 끝나는 콘솔이 "주인 · 풀림"으로 남아 서비스가 그 사용자가 사라진 뒤에야 받기를 시작했고, 0.15초 뒤 콘솔이 넘어가며 net 을 다시 띄우는 사이 뷰어의 다이얼이 빗나갔다(새 콘솔 뒤 2.8초 — 옛 길) → 아래 "주인 · 풀림인 끝나는 콘솔"로 고쳤다 ⓑ 다시 시작은 새 콘솔이 서지 않아 쥔 요청이 상한 60초나 서비스 정지까지 기다린다 — 그동안 뷰어는 종료 화면 대신 따라가는 중 카드를 본다. 판정 표: `a_session_whose_agent_is_held_follows_the_console_to_the_new_logon_screen` · `an_agent_launch_waits_for_an_ending_or_unknown_console_only` ·
  `a_held_agent_starts_only_while_receiving_and_does_not_stop_the_logon_screen_clock`, net: `a_logon_mode_session_waits_for_an_agent_the_service_holds_back` 외 둘 ·
  `an_abandoned_agent_request_leaves_no_waiter_behind`.
- **주인 · 풀림인 끝나는 콘솔**(직접 로그온한 주인 세션의 로그오프 — 2026-12-28): 그 세션의 임대에는 세션 끝 잠금이 없어 로그오프 내내
  "주인 · 풀림"이다. 위 표대로면 쉼이라 서비스는 사용자가 사라진 뒤에야 받기를 시작하는데, 뷰어는 인계 `Bye` 뒤 약 3.4초에 닿고(0.96.9 실기 4/4)
  콘솔은 그 전에 넘어갈 수 있다(같은 실기 1.7초). 그래서 주인 GUI 의 `SessionEnding` 표시가 **그 콘솔의 것이고 기한(60초) 안**이면 셋을 다르게 한다.
  1. **받기를 시작한다**(쉼 → 받음 · 받음 유지). 도우미는 위와 같이 실행부가 쥔다. 그 데스크톱은 누구에게도 보내지 않는다 — 주인 확인 이벤트를 켜지
     않고(받는 중의 "주인 · 풀림"은 이 경우뿐이다), 인계 대기로 가지 않고(주인 앱을 띄우지 않는다), 원격 로그온 표시를 밀지 않는다(쥔 세션은 암호를 칠
     화면을 본 적이 없다). 조건: 임대 없음 + 그 뷰어 세션에 띄운 도우미가 없음 + 원격 로그온 표시가 살아 있지 않음. 도우미가 이미 뜬 세션(원격이 잠금
     화면에서 풀었다)은 표시가 있어도 인계 대기로 가고, 원격 로그온 표시가 살아 있는 풀림은 지금처럼 먼저 잠근다.
  2. **콘솔 번호를 모르는 동안 net 을 내리지 않는다**(세션이 없어도). 전에는 내렸다가 새 번호에서 다시 띄웠고 그 1초 남짓에 뷰어의 다이얼이 빗나갔다.
     이 틈에 붙은 뷰어의 도우미 요청은 실행부가 쥔다 — 표시가 살아 있는 동안 `logon_agent_launch_waits` 가 옛 번호에 띄우지 않는다. 세션이 있으면
     지금처럼 "콘솔 모름"으로 간다.
  3. **기한이 지나도 "주인 · 풀림"이면**(로그오프가 취소됐다 · 1분을 넘긴다) 붙어 있던 뷰어를 `hostHandover` 로 끝내고 **잠근 뒤** 쉰다 — 서비스가
     암호를 친 적 없는 뷰어에게 주인 앱을 띄워 주지 않는다(표시 없는 콘솔의 같은 관찰은 인계 대기다). 다시 건 뷰어는 로그온 화면에 닿아 암호를 친다.
     잠금은 도우미가 없어 `WTSDisconnectSession` 이다 — 로그오프가 "앱이 로그아웃을 막고 있습니다"에 서 있던 세션이면 끊긴 채 남고, 원격이 암호를 쳐
     그 세션으로 돌아가 마저 정한다. 붙은 뷰어가 없었으면 net 만 내린다(주인이 직접 푼 데스크톱이라 잠그지 않는다).
  4. **그사이 주인 앱이 임대를 청하면**(로그오프가 취소돼 주인이 앱을 다시 켰다) 쥔 채 기다리던 세션은 인계가 아니다 — "인계됨" 없이 `hostHandover` 로
     끝내고 **잠금 깃발 없는** 임대를 준다(표시 없는 콘솔의 같은 관찰은 인계 성공 + 잠금 깃발이다). 깃발을 달면 PC 앞의 주인이 쓰던 세션이 그 뷰어가
     떠날 때 잠긴다. 다시 건 뷰어를 받을지는 사용자 앱의 정책이 정한다(로그온 화면 접근 기기는 사용자 앱이 자동 승인하는 기기다). 원격 로그온 표시가
     살아 있으면 깃발은 그대로 단다.

  표시는 콘솔이 다른 번호가 되거나 주인 앱이 임대를 다시 쥐면(로그오프가 취소된 뒤 앱을 다시 켰다) 지운다 — 기한이 지나도 남겨 3 · 4 를 가른다. 쉼인데 떠
  있는 net 은 이어받지 않고 내린 뒤 새로 띄우고, 판정의 고정점 루프는 방금 띄운 net 에 뷰어 세션이 없다고 본다(실행부 `start_logon_net` 과 같다 — 남은
  표시를 세션으로 읽으면 쉼에서 받기를 시작한 그 판정이 인계까지 간다. 전수 검사가 잡았다). **도우미는 로그온 화면 · 잠긴 주인 화면에만 띄운다**
  (`logon_held_agent_may_start` — 마지막 판정이 본 콘솔 사용자로 가른다. 쥔 요청과 방금 온 요청 둘 다): 쥐는 기한이 넘어가는 순간 판정과 띄우기가 시계를
  따로 읽으면 도우미가 풀린 데스크톱에 먼저 뜨고 다음 판정이 그 세션을 인계 대기(주인 확인 켬)로 보냈다(검토 2026-12-28 — 수 ms 의 틈). 콘솔 번호를
  10초 넘게 모를 때 끝내는 세션도 도우미를 쥔 세션이면 `hostHandover` 로 끝낸다(다시 걸게 — 시스템 종료처럼 모름이 길어지는 틈에 붙은 뷰어가 따라가기를
  잃지 않는다. 도우미가 뜬 세션은 지금처럼 `consoleUserChanged`). `SessionEnding` 은 임대 파이프에 붙을 수 있는 주인 계정만
  보낸다(§4.4 DACL) — 주인 계정의 다른 프로세스가 거짓으로 되풀이해 보내도 얻는 것은 받기뿐이다(도우미가 뜨지 않아 보이는 화면도 넣을 입력도 없다).
  판정 표: `an_ending_owner_console_is_received_while_its_owner_is_still_unlocked` · `an_ending_console_keeps_the_net_until_the_new_logon_screen` ·
  `an_ending_console_past_its_hold_ends_the_waiting_viewer_and_locks` · `a_long_unknown_console_lets_a_held_viewer_redial` ·
  `a_held_agent_starts_only_while_receiving_and_does_not_stop_the_logon_screen_clock`, 전수: `exhaustive_an_ending_mark_changes_only_the_decisions_it_is_meant_to`(표시가
  판정을 바꾸는 곳은 위 넷뿐이고, 바뀐 판정은 주인 확인 · 임대 · 잠금 깃발을 새로 켜거나 주지 않으며 주인 앱 · "인계됨" 동작이 없다) ·
  `exhaustive_decisions_keep_the_state_machine_invariants`(풀린 콘솔을 받는 것은 이 경우뿐 · 원격이 풀었을 수 있으면 먼저 잠근다).
  실기(0.96.9a — 부록 D-9): 보통 로그오프 2회가 로그오프 → 첫 영상 4.15 · 3.74초(고치기 전 7.22초), 쥐기가 선 2회가 새 콘솔 → 첫 영상 0.23 · 0.28초,
  로그오프 취소 1회가 위 3 그대로(60초 뒤 끊어 잠금 · 주인 앱을 띄우지 않음 · 뷰어는 로그온 화면에 도착).
- **콘솔 ID 모름**(전환 중): 뷰어 세션 · 인계 대기가 있으면 위 표의 "콘솔 모름"으로 기다린다. 끝낼 때 잠글 대상을 몰라 원격이 푼 데스크톱이 잠기지
  않고 남기 때문이다(0.95.9 실기 — 아래 §4.5 (5)). 이어 갈 세션도 잠글 책임도 없으면 지금처럼 쉼으로 간다.
- **임대 요청이 인계 대기보다 먼저 오면**: "받음" + 뷰어 세션 + 콘솔 = 주인 · 풀림인 판정에 GUI의 `Acquire`가 이미 와 있으면 인계 대기를 거치지 않아도
  인계로 본다 — `Granted { lockOnSessionEnd: true, lockIfNoSessionWithinMs: 30000 }`. 잠금 깃발 없는 임대로 원격이 푼 데스크톱을 넘기지 않는다.
- **PRESHUTDOWN**(로그온 화면에서 원격이 [다시 시작]을 누른 경우 포함): 진행 중 세션에 `Bye { hostShutdown }` → 정리. 정지 처리 중에는 `SERVICE_STOP_PENDING`과
  대기 힌트를 보고한다. 뷰어는 로그온 화면 세션의 이 Bye 를 받으면 다시 켜지기를 기다려 따라간다(§4.5 (2)).
- net이 하나뿐인 것은 잡과 상태 기계가 보장한다. 재시작은 `remote_host_link.rs:host_net_restart_allowed`와 같은 빠른 실패 제한을 둔다. **시작할 때 이전
  잔재를 정리한다**(검토 21): 남은 `--logon-child` · 남은 임시 파이프 · `handover.json`(§4.4) · `sas-policy.json`(§4.2).

### 4.4 키 하나에 수신 하나 — 임대 파이프

같은 호스트 키의 두 프로세스가 한 릴레이에 동시에 붙으면 어떻게 되는지는 **호스트 키로는 재지 않았다**(검토 18 — 개정 전 문서가 틀렸다). 잰 것은 **뷰어
키** 둘이고, 그때 릴레이는 나중에 붙은 쪽에만 패킷을 줬다`[실측 — 본 설계서 §4.2 A3]`. 같은 메커니즘이면 호스트 키도 그럴 것이라 추정하고 P0 9에서 잰다.
어느 쪽이든 두 net이 동시에 받으면 안 되므로 임대로 막는다.

- 서비스가 파이프 `\\.\pipe\gitpervisor-remote-logon`의 서버다(검토 M3): `FILE_FLAG_FIRST_PIPE_INSTANCE`(이름을 남이 먼저 만들었으면 생성 실패) ·
  `PIPE_REJECT_REMOTE_CLIENTS` · DACL `D:P(A;;GA;;;SY)(A;;GRGW;;;<ownerSid>)`. **생성에 실패하면 받지 않는다**(쉼 + 감사) — 임대 통로 없이 받으면 키 충돌이 난다.
- **GUI**(net이 아니다)가 클라이언트다(검토 12):
  - `ensure_host_net_child`는 `HOST_NET_LINK` 락 안에서 불린다(`host_net_request_over_link` · `start_if_enabled`). 거기서 임대를 기다리면 설정 화면의 2초
    상태 조회가 같이 막힌다 → **락 밖에서** 임대를 받고, 링크에 "시작 중" 상태를 두어 그동안의 조회는 "시작 중"으로 답한다. 받은 임대 핸들은
    `HostNetLink`가 net 자식과 같이 쥔다(연결 = 임대). GUI가 죽으면 연결이 닫히고 net은 stdin EOF로 끝난다.
  - 기한: 서비스의 양보(Bye → net 끄기 → 종료 확인)는 8초 안 · GUI의 대기 상한 15초(net 정리의 보고 3초 + 링크 닫힌 뒤 3초 — 본 설계서 §11.1 — 를 넘게).
    넘으면 GUI는 띄우고 경고 로그.
  - 파이프 없음(오류 2) = 서비스 없음 → 그냥 띄운다. 거절(5) = 주인이 아님 → 그냥 띄운다(다른 사용자의 키라 충돌이 없다).
  - 서버 검증: `GetNamedPipeServerProcessId` = SCM이 말하는 `GitpervisorRemoteLogon`의 PID(본 설계서 §5.7 "로컬 IPC 접근"과 같은 규칙). 다르면 임대 없이
    띄우고 로그(남이 선점해도 할 수 있는 것은 지연뿐 — 서비스는 위 규칙으로 그때 받지 않는다).
  - 메인 앱의 `windows-sys`에 `Win32_System_Pipes`를 더한다(지금 없다 — `src-tauri/Cargo.toml`).
- 요청: `Acquire { endpointId, logonPeers, relayUrlsHash }`(§3.3 2의 스냅숏) → `Granted { lockOnSessionEnd, lockIfNoSessionWithinMs }`(인계일 때만 참 —
  §4.5) · `Status` · `RevokePeer { viewerId }` · `Disable` · `SessionEnding`(이 GUI 의 세션이 끝난다 — §4.3 끝나는 콘솔. 답 `Applied` 를 1초까지
  기다리고, 연결이 다른 요청에 묶여 있으면 보내지 않는다 — 종료 통지의 몇 초 안에 인계 요청과 `Bye` 가 나가야 한다). 올리는 변경은 이 파이프로 받지
  않는다. `SessionEnding` 도 받기를 줄이는 쪽이다 — 주인 GUI 는 임대를 쥐어 이미 서비스를 쉬게 할 수 있다.

### 4.5 시나리오

**(1) 로그오프 → 원격 로그온 → 이어받기**

| # | 무엇 |
|---|---|
| 1 | 원격으로 [로그아웃]. 통지를 받는 것은 **GUI**다 — tao가 `WM_ENDSESSION`을 `RunEvent::Exit`로 주고, 앱 종료 정리(`shutdown_children`)가 `GetSystemMetrics(SM_SHUTTINGDOWN)`으로 로그오프 · 시스템 종료임을 알면 터미널 정리보다 먼저 호스트 net을 내린다(검토 19). 임대를 쥐고 있으면(`Held`) 먼저 임대 파이프로 서비스에 `SessionEnding` 을 알리고(§4.3 끝나는 콘솔) stdin에 "인계로 끝내라"(`ExitForLogonHandover`)를 쓰고 곧바로 EOF — net이 `Bye { hostHandover }`를 보낸 뒤 끝난다. 임대가 없으면 EOF만 → `Bye { hostShutdown }`(뷰어는 곧바로 끝을 알고 [다시 접속]). net 자신은 통지를 받지 못한다: shell32 · ole32 가 user32 를 실어 Windows 응용으로 취급돼 `CTRL_LOGOFF_EVENT`가 오지 않고(SetConsoleCtrlHandler 문서), 차례가 오면 말없이 끝난다(2026-12-24 실기: 종료 코드 0x40010004, Bye 없음 → 뷰어가 33초 뒤 끊김). 그래서 GUI가 종료 차례를 net보다 앞에 둔다(`SetProcessShutdownParameters(0x300)`, 기본 0x280). 한계: GUI가 차례를 받기 전에 net이 먼저 끝나거나 GUI 정리가 시스템 기한(약 5초)을 넘기면 Bye가 없다 → 뷰어는 연결 시간 초과(실기 약 33초) 뒤 끊김만 보고 자동 재접속하지 않는다. 실기(0.96.4 · 0.96.5 — 로그오프 10회 · 다시 시작 2회): 12회 모두 Bye 가 나갔고 net 종료 코드 0, 앱 정리 0.3 ~ 1.2초(부록 D-9) |
| 2 | 서비스: 임대 끊김 → GUI 가 끝난다고 알린 콘솔이면 곧바로 **받음**(§4.3 끝나는 콘솔 — 잠긴 주인 · 풀린 주인 둘 다), 알림이 없었으면 `WTS_SESSION_LOGOFF` 뒤 사용자 없는 콘솔에서 받음. `revoke-queue\` 적용 → net 기동(같은 키 · 같은 릴레이). 알린 콘솔에 붙은 뷰어의 도우미는 쥐었다가 새 로그온 화면에 띄운다. 알림이 없던 경우 끝나는 옛 세션도 잠깐(0.96.4 실기 1.4 ~ 4.4초) 받는다 — 뷰어가 거기 붙으면 콘솔 번호가 새 로그온 화면 세션으로 바뀔 때 `Bye { hostHandover }`로 끝내 다시 걸게 한다(§4.3) |
| 3 | 뷰어: 직전 세션이 **같은 호스트 주소**이고 사유가 **`hostHandover`**일 때만 자동 재접속(백오프 1→2→4→8초, 2분 뒤 포기). `Denied(Busy)` · 연결 끊김 · **말없이 닫힘(`unknownToHost`)**도 그 2분 안에서는 다시 시도한다 — 원격 PC 를 다시 시작하면 멈추는 서비스 net 이 막 붙은 연결을 말없이 닫는데, 뷰어 net 은 그것을 "이 기기를 모름"과 가르지 못한다(닫는 코드가 같다. 0.96.4 실기: 거기서 멈췄다). **로그온 화면 세션이 `hostShutdown` 으로 끝나도 같은 묶음으로 다시 건다**(원격 PC 가 꺼지거나 다시 시작한다 — (2)). 그 밖의 사유는 지금처럼 [다시 접속] 버튼(검토 H3) |
| 4 | 서비스 net이 `HelloAck.notices`에 `logonScreen` → 뷰어는 "이 PC에 로그인한 사용자가 없습니다 — 로그인하면 잠시 끊겼다가 다시 이어집니다"를 보이고 파일 · 클립보드 UI를 숨긴다 |
| 5 | 원격이 암호를 친다(필요하면 툴바 Ctrl+Alt+Del). 입력 데스크톱이 Default로 넘어가면 도우미는 영상 보류 · 입력 버림(§4.2) → `WTS_SESSION_LOGON` · 콘솔 사용자 = 주인 → 서비스가 주인 확인 이벤트를 켜고 **인계 대기**(`handover.json`에 콘솔 세션 · 기한을 적는다) → 뷰어가 바탕화면을 본다 |
| 6 | 서비스가 **이 경우에만**(인계 대기에 들어갈 때 뷰어 세션이 있었음) 주인 세션에 앱을 띄운다: `WTSQueryUserToken` → `CreateEnvironmentBlock` → `CreateProcessAsUserW("<설치 폴더>\gitpervisor.exe")`, 잡 밖 · 사용자 환경. 이미 떠 있으면 single-instance가 창만 앞으로 온다(§9-Q3) |
| 7 | GUI `start_if_enabled` → 임대 요청 → 서비스가 `Bye { hostHandover }` · net 정지 · 도우미 정리(**잠그지 않는다** — 아래 잠금 규칙) · `Granted { lockOnSessionEnd: true, lockIfNoSessionWithinMs: 30000 }` → `handover.json` 지움 → 사용자 net 기동 |
| 8 | 뷰어 자동 재접속 → 사용자 net: 그 기기는 `auto_approve` → `AutoGranted`(`host.rs:HostPolicy::on_hello`). GUI는 이 첫 세션에 "끝나면 잠금"을 켠다(기존 `NetToAgentMessage::LockOnEnd` — 지금은 뷰어가 켜는 것을 GUI 요청으로도 켜게 하는 제어 요청 하나를 더한다). 사용자 net 이 뜬 뒤 30초 안에 세션이 안 서면 GUI가 `LockWorkStation`(사용자 프로세스라 된다) |
| 9 | 인계가 실패하면(120초 안에 임대 없음 · 앱이 안 뜸 · 사용자 받기 꺼짐 · 승격 토큰이라 사용자 net이 거부 — §6 Server) 서비스가 `Bye { hostHandover }`로 끝내고 **콘솔을 잠근 뒤** 쉼 |

**잠금 규칙(검토 H2 · I6)** — 지금 `session_guard.rs:end_session`은 `unattended || lock_on_end`면 끝나는 이유와 상관없이 잠근다(394행 `session_teardown_steps`).
`--logon-child`에서는:

| 끝나는 사유 | 잠금 |
|---|---|
| `hostHandover`이고 서비스가 `Granted`를 낸 뒤(인계 성공) | **안 잠근다** — 사용자 net이 이어받고, 그쪽이 "다음 세션 끝나면 잠금" + "net 이 뜬 뒤 30초 안 세션 없으면 잠금"을 맡는다 |
| 그 밖 전부(뷰어 끊김 · 인계 실패 · 서비스 정지 · net 죽음 · `consoleUserChanged`) | 콘솔에 **풀린 사용자 세션이 있으면** 잠근다. 사용자 없는 로그온 화면이면 할 일이 없다 |

- `consoleUserChanged`도 잠근다 — **검토(I6)와 다르다.** 검토는 `HostHandover`와 함께 잠금에서 빼자고 했다. 그러나 다른 계정의 로그온은 원격이 그
  계정 암호로 한 것일 수 있고, 그러면 풀린 데스크톱이 아무도 없는 자리에 남는다. 앞에 사람이 있었다면 그 사람이 한 번 더 암호를 치는 것이 대가다(§9-Q14).
- 도우미의 `lock_on_end`는 이 모드에서 **처음부터 참이고 net의 `LockOnEnd { on: false }`는 무시한다**(net은 덜 믿는다). "인계 성공"은 net이 아니라
  **서비스가** 도우미에게 알린다(주인 확인 이벤트와 같은 통로의 두 번째 이벤트 — "인계됨"). 이 예외들은 `session_guard` 단위 테스트로 단언한다.
- 잠그는 방법`[실측 P0 8 — Win10 · 11 같음]`: **도우미는 `LockWorkStation`** — 콘솔 세션의 SYSTEM(기본 데스크톱에 붙은 스레드)이 불러도 성공하고
  1.5초 안에 그 세션이 LOCKED · LogonUI가 뜬다. 콘솔 세션 번호가 그대로라 상태 기계가 흔들리지 않는다. **도우미가 죽었으면 서비스가
  `WTSDisconnectSession(콘솔 세션)`** — 세션 0에서 불러도 성공하지만 주인 세션은 "끊김 + LOCKED"가 되고 콘솔은 **새 세션 번호의 로그온 화면**으로
  바뀐다(알림 `CONSOLE_DISCONNECT(옛) → SESSION_LOCK(옛) → CONSOLE_CONNECT(새)`). 서비스는 그 번호 변화를 자기가 일으킨 것으로 알고 진행 중 세션을
  이미 끝낸 뒤에 부른다.
- **크래시 뒤 복구**: 서비스가 다시 뜰 때 `handover.json`이 있고 콘솔 사용자가 주인 · 임대 없음이면 잠그고 지운다.

**(2) 재부팅 직후 · 빠른 시작**: 서비스 자동 시작(지연 자동 시작은 쓰지 않는다 — 약 2분 늦다`[미확인]`) → 시작 직후 직접 판정 → 받음. 이후 (1)의 3~9. 부팅
뒤 릴레이에 붙기까지`[실측 P0 10]`: 자동 시작 서비스가 부팅(커널 틱 0) 뒤 5.0초(Win10) · 7.1초(Win11) 다시 시작에서 떴고 그때 이미 콘솔 세션 1에
LogonUI가 있었다. 릴레이 HTTPS는 그 뒤 0.6~2.0초. 전원을 껐다 켠 부팅(Win11, 밀린 업데이트 처리 포함)은 31초 · 34초. "빠른 시작"(완전 종료가 아니라
커널 최대 절전 — 서비스가 새로 시작하지 않을 수 있다)은 VM 펌웨어가 최대 절전을 지원하지 않아 잴 수 없었다 — 실기 PC에서 다시 잰다`[미확인]`.

**원격으로 다시 시작**(2026-12-28): 서비스는 PRESHUTDOWN 에서 진행 중 세션을 `Bye { hostShutdown }` 으로 끝낸다(§4.3). 뷰어는 **로그온 화면 세션**이 이
사유로 끝나면 (1) 3 의 묶음(간격 · 2분 기한 · 짧은 다이얼)으로 다시 건다 — 그 세션에 `hostShutdown` 을 보내는 것은 멈추는 서비스뿐이고(시스템 종료 ·
다시 시작 · 업데이트), 다시 켜지면 같은 키로 받기 때문이다. 다시 거는 동안에는 "원격 PC가 꺼지거나 다시 시작하는 중입니다"를, 2분 안에 켜지지 않으면
그 문구와 [다시 접속] 버튼을 보인다. 사용자 앱 세션의 `hostShutdown`(앱을 껐다 · 서비스 없는 PC 의 로그오프)은 전과 같이 따라가지 않는다 — 받을 쪽이
다시 서지 않는다. 판정은 `remote-viewer-handover-reconnect.ts` 의 `remoteViewerHandoverFollowOf`. 고치기 전에는 사용자 세션에서 다시 시작할 때 뷰어가 인계로
다시 걸어 **끝나는 서비스 세션에 붙은 뒤** 이 Bye 를 받으면 [다시 접속]에서 멈췄다(0.96.7 — 2회 중 1회. 연결이 Bye 보다 먼저 끊기면 따라갔다).
실기는 부록 D-9 의 0.96.8 줄. 기한은 인계와 같은 2분이다 — VM 의 다시 시작은 11 ~ 57초였고, 업데이트 설치가 낀 실제 PC 의 다시 시작은 재지 않았다`[미확인]`.

**(3) ARSO — 업데이트 재부팅 뒤 자동 로그온 + 잠금**: 콘솔 사용자 = 주인 · 잠김 · 임대 없음 → 받음 · 주인 확인 이벤트 처음부터 켬. 원격이 잠금 화면에서 암호를
치면 잠금 해제 → 인계 대기 → (1)의 6~9. `[실측 P0 11]` `shutdown /g`(다시 시작 + ARSO) 뒤 Win10 · 11 모두 부팅 5~9초에 `SESSION_LOGON` →
0.05~1.1초 뒤 `SESSION_LOCK`, 콘솔 = 주인 · LOCKED · explorer 떠 있음 · 입력 데스크톱은 Default(LockApp)였다 — 이 시나리오의 전제가 맞다. 단 LOGON과
LOCK 사이 최대 1초는 "주인 · 풀림"으로 보이므로 상태 기계가 그 틈에 쉼으로 갔다가 LOCK에서 다시 받음으로 오는 것을 허용한다(부팅 직후라 진행 중
뷰어 세션은 없다). `/sg`는 다시 시작이 아니라 **전원 끄기**다. 자동 로그온(`AutoAdminLogon`)이 켜진 PC에서는 ARSO 대신 자동 로그온이 이겨 **풀린
세션**으로 뜬다(시험 VM이 그랬다 — 그때는 앱이 떠서 임대를 쥐면 쉼, 앱 자동 시작이 없으면 "주인 · 풀림"이라 쉼).

**(4) 사람이 호스트 앞에서 로그온**: 뷰어 세션이 없으므로 인계 대기 없이 바로 쉼. 앱은 띄우지 않는다.
**예외 — 원격이 막 떠난 뒤**(2026-12-10 독립 검토): 원격이 암호를 치고 Enter 직후 뷰어를 닫으면 인증 · 프로필 적재(수 초) 뒤에야 콘솔이 주인
세션이 되고, 그때 도우미의 세션 끝 잠금은 로그온 화면이라 잠글 것이 없다 — 세션 없는 "주인 · 풀림"이 이 줄과 똑같이 보여 풀린 데스크톱이 남았다.
그래서 받는 중 뷰어 세션이 로그온 화면 · 잠긴 주인 화면을 보는 동안 원격 로그온 표시(`Receiving.remote_logon_until_ms`)를 마지막 판정 + 30초
(`LOGON_REMOTE_LOGON_GRACE_MS` — 보통 수 초인 로그온에 느린 PC · VM 여유)로 밀고, 그 안에 세션 없이 풀린 데스크톱(주인 · 다른 계정)이 오면 잠그고
쉰다. 콘솔 모름 · 번호 바뀜을 거쳐도 표시가 이어진다. **대가**: 원격이 떠난 뒤 30초 안에 호스트 앞에서 로그온한 사람은 암호를 한 번 더 친다(§9-Q14와
같은 종류). 새 프로필을 만드는 첫 로그온처럼 30초를 넘기면 잠기지 않는다(알려진 한계). 판정 표:
`a_viewer_leaving_the_logon_screen_before_the_logon_still_locks` · `the_remote_logon_mark_survives_a_console_unknown`.

**(5) 빠른 사용자 전환 · RDP**: 주인 앱이 다른 세션에 떠 있으면 임대가 잡혀 있어 쉼(그 net이 잡는 화면이 끊긴 세션이면 비어 있다 — 지금 동작과 같다).
주인이 RDP로 들어와 콘솔이 로그온 화면이 되면, 그 RDP 세션의 앱이 임대를 쥐는 동안은 쉬고 앱을 끄면 서비스가 콘솔 로그온 화면을 받기 시작한다 —
"RDP로 들어왔는데 뷰어는 콘솔 로그온 화면에 붙는다"는 혼란이 있다(검토 L6). 비콘솔 세션의 GUI가 임대를 놓을지는 §9-Q12.

**2026-12-10 결정: §9-Q12 추천안**(사용자 확인 전 기본값 — 실기 뒤 다시 본다). **주인 GUI가 끊긴(비활성) 세션에 있으면 임대를 놓고, 활성 RDP 세션 ·
콘솔 세션이면 쥔다.** 끊긴 세션의 net은 빈 화면만 보내므로 그동안은 콘솔 로그온 화면을 서비스가 받는 편이 낫다. 구현(P9):

- GUI에는 WTS 세션 알림이 없다(창 메시지 루프가 tao 몫) — 임대를 처음 쥔 순간 감시 스레드 하나가 3초마다 자기 세션을 본다
  (`remote_logon_lease.rs:watch_logon_lease_session_once`). 자리 판정은 순수 함수 `logon_lease_session_place`(`ProcessIdToSessionId` =
  `WTSGetActiveConsoleSessionId`면 콘솔, 아니면 `WTSConnectState`가 활성 · 섀도 → 활성 원격, 끊김 → 끊김, 그 밖 · 조회 실패 → 모름 = 쥔다).
- **놓기**(`remote_host_link.rs:follow_logon_lease_session`): 쥔 임대가 `Held`일 때만(서비스가 없거나 주인이 아니면 넘겨받을 쪽이 없어 net을 그대로
  둔다) — 링크에 "넘김" 표시를 세우고 net에 stdin EOF(진행 중 세션은 끝난다) → 끝나기를 2초 기다린 뒤 임대를 놓는다(같은 키의 net 둘이 겹치지
  않게 순서를 지킨다). 넘긴 동안은 어떤 요청도 net을 띄우지 않는다 — 상태 조회는 host.json으로 답하고("이 세션의 연결이 끊겨 … 넘겼습니다"),
  받기 끄기는 지금처럼 host.json에 직접 쓴다. 놓기까지의 공백은 감시 주기 3초 + net 정리 최대 2초.
- **되찾기**: 세션이 다시 활성(콘솔 · RDP)이 되면 표시를 내리고 앱 시작과 같은 길(`start_host_net_with_logon_lease` — 락 밖 임대 → net)로 띄운다.
  서비스가 그때 로그온 화면 세션을 받고 있었으면 `Bye { hostHandover }`로 넘기고(인계 대기가 아니라 잠금 깃발 없이), 뷰어는 자동 재접속한다.
- **서비스 쪽**: 임대가 풀려도 콘솔에 **다른 사용자**(빠른 사용자 전환으로 B가 로그인)가 있으면 어느 상태에서든 net을 띄우지 않고 떠 있던 net도
  내린다 — §4.3 표 그대로이고 `logon_service_decision.rs:a_released_lease_never_shows_another_users_console`가 못 박는다.
- **끊긴 주인 세션으로 다시 로그온**(2026-12-10 결정 · 0.95.9 VM 실기에서 나온 보안 결함의 수정): 주인 세션(3)을 `tsdiscon`으로 끊어 콘솔이 로그온
  화면 세션 4가 되고, 서비스가 받는 중에 원격이 주인 암호를 치면 Windows가 끊긴 세션 3을 콘솔에 다시 붙인다 — **콘솔 번호 4 → None → 3**(실측).
  0.95.9는 None에서 `consoleUserChanged`로 끝냈는데 잠글 대상을 몰라 잠그지 않았고, 다음 판정은 쉼에서 "주인 · 풀림"을 보고 아무것도 안 했다. 뒤이어
  GUI가 되찾은 임대도 `lockOnSessionEnd: false`라 **원격 PC가 잠기지 않은 주인 데스크톱으로 남았다**(인계도 120초 잠금도 세션 끝 잠금도 없음).
  이제는: None은 "콘솔 모름"으로 기다리고(§4.3) → 새 콘솔이 주인 세션이면(**잠김 포함** — 다시 붙은 세션은 풀리기 전 0.07~0.14초 "주인 · 잠김"으로
  보인다, 0.95.10 실기 3/3. 그 판은 풀림만 받아 옛 분기로 떨어져 세션을 끝냈고, 이어진 인계가 그 끝을 만나 실패로 처리돼 세션을 다시 끊었다) 이어 가다가 풀리면 같은 번호의 로그온과 같은 인계 대기로 간다(`handover.json` · 앱
  띄우기 — GUI가 이미 그 세션에 떠 있으면 single-instance가 창만 앞으로 올린다) → GUI가 3초 감시로 세션이 다시 활성이 된 것을 보고 임대를 되찾으면
  (`remote_host_link.rs:follow_logon_lease_session`) 서비스가 인계 성공으로 `Granted { lockOnSessionEnd: true, lockIfNoSessionWithinMs: 30000 }` →
  뷰어는 `hostHandover`로 자동 재접속한다. GUI의 요청이 인계 대기보다 먼저 와도 같다(§4.3). 새 콘솔이 **다른 사용자**면 지금대로 `consoleUserChanged`
  + 잠금 — 원격이 남의 자격 증명으로 로그온했을 수 있다. 판정 표: `logon_service_decision.rs:reconnecting_the_owners_disconnected_session_hands_over` ·
  `console_unknown_past_the_grace_ends_the_session_and_locks_once_known` · `console_unknown_then_another_users_session_ends_and_locks`.
  **0.95.11 실기**: 위 잠김 순간 수정은 확인됐다(3/3 인계 대기 진입). 그러나 이 경로의 도우미는 사라지는 옛 로그온 화면 세션(9)에 있다 — 인계 대기
  0.3~0.4초 뒤 그 세션과 함께 끝나 net 이 `captureFailed`로 세션을 끝냈고(뷰어는 이 사유로 다시 붙지 않는다) 서비스는 인계 실패로 잠갔다(3/3).
  이제는: 인계 대기에 드는 판정에서 도우미의 세션(관찰 `logon_agent_session` — 도우미가 끝나도 그 뷰어 세션 동안 남는다)이 인계 대기의 콘솔과 다르면
  곧바로 `Bye { hostHandover }`로 뷰어를 넘기고 net을 내린 채 **뷰어를 넘긴 인계 대기**(`HandoverPending.viewer_released`)로 남는다. 거기서 임대
  요청 → 인계 성공 `Granted { lockOnSessionEnd: true, lockIfNoSessionWithinMs: 30000 }`(넘길 세션 · "인계됨"을 받을 도우미가 없어도 잠금 깃발), 기한
  넘김 → 잠금, 다른 사용자 → 끊고 잠금, 로그온 화면 → 다시 받기, 주인이 다시 잠가도 기다림(세션이 있는 인계 대기와 같다), 콘솔 모름에서 돌아오면
  넘기지 않은 것으로 보고 잠근다. 도우미가 끝나기를 기다리지 않는 것은 그사이 뷰어가 스스로 끊기면 그것과 도우미 소멸을 가를 수 없어서다 — 세션이
  살아 있는 인계 대기에서 뷰어가 끊기면 도우미가 어디 있든 지금처럼 곧바로 인계 실패 잠금. net 은 로그온 모드에서 도우미 링크를 잃으면 서비스의
  끝내기를 30초(`host_session.rs:LOGON_AGENT_LOSS_GRACE_MS`) 기다린 뒤에야 `captureFailed`로 끝낸다(서비스 판정이 도우미 소멸보다 늦을 때의 안전판).
  세션 중뿐 아니라 디스플레이 목록 전 · 첫 캡쳐 시작 쓰기 실패에서도 같다. 느린 로그오프에서는 도우미가 끝나는 옛 콘솔 세션과 함께 걷힌 뒤 Windows 가
  콘솔을 새 로그온 화면 세션으로 넘기기까지 5.6초가 걸려(0.96.6 실기) 옛 기한 2초가 먼저 끝났다. 10초로 잰 0.96.7 실기에서는 한 번이 8.9초를 기다려 여유가 1.1초였다 —
  그래서 30초(관측 최악의 약 3.4배)로 둔다. 대가는 보고 없이 사라진 도우미를 그만큼 뒤에 실패로 알리는 것이다. 기다리는 동안에도
  서비스의 `End` 는 곧바로 닿고, 뷰어가 떠나면(`Bye` · 연결 끝) 곧바로 끝낸다. 도우미가 보고한 캡쳐 실패 · 기동 실패는 이 기한을 타지 않는다
  (예외: 그 보고가 대기열에 남은 채 도우미 쓰기가 먼저 실패하면 기한 뒤 같은 사유).
  판정 표: `a_helper_on_the_vanishing_logon_session_hands_the_viewer_over_and_keeps_the_handover` ·
  `a_released_handover_locks_past_the_deadline_and_follows_console_changes` · `a_viewer_leaving_during_the_handover_still_locks_at_once`, net:
  `relay_session.rs:a_logon_mode_session_whose_agent_vanished_waits_for_the_services_handover` ·
  `a_logon_mode_session_whose_agent_vanished_takes_a_late_handover_from_a_slow_logoff` ·
  `a_logon_mode_session_whose_agent_vanished_before_its_display_list_waits_for_the_handover` ·
  `a_logon_mode_session_waiting_for_the_handover_ends_at_once_when_the_viewer_leaves` ·
  `a_logon_mode_session_whose_agent_vanished_ends_as_capture_failed_when_no_handover_comes`(첫 캡쳐 시작 쓰기 실패 자리는 시험이 없다).
  원격 로그온 표시(`Receiving.remote_logon_until_ms`)는 아래 (4)의 규칙 그대로 이 경로도 덮는다 — 풀리기 전 잠김 순간에 뷰어 세션이 끝나도
  이어지는 "주인 · 풀림"을 잠근 뒤 쉬고, 콘솔 모름(관찰 실패 포함)을 거쳐도 표시가 이어진다(`a_remote_logon_that_loses_its_session_before_the_unlock_still_locks`).
  macOS는 콘솔 번호가 고정(0)이라 번호 바뀜 예외는 해당 없고, "콘솔 모름"(이름은 있는데 uid 없음)만 같은 규칙을 탄다.

**(6) 다른 사용자가 로그온**: §4.3 — 끊고 잠그고 쉼. 그 데스크톱은 §4.2 규칙으로 한 장도 나가지 않는다.

### 4.6 net `--logon-mode`가 다르게 하는 것(전부)

- 시작 프레임으로 상태를 받는다 · 디스크에 쓰지 않는다 · 감사 줄을 stdout으로 · 도우미 런처는 서비스 왕복(§4.1) · 승격 토큰 검사 경로 없음(§4.1 5).
- `host_session_allows_files`(`host.rs`)가 언제나 거짓 · 클립보드 메시지 무시 · `HelloAck.notices`에 `logonScreen`.
- **로그온 화면 상한**(검토 M4): 기기당 로그온 화면 세션 시간당 6회 · 사용자 데스크톱에 닿지 못한 채 15분이면 끝냄`[가정 둘 다 — §9-Q13]`.
- 그 밖(인증 · 시도 제한 · 품질 사다리 · 입력 검증 §7.6 · 승인 경로)은 그대로다.

### 4.7 와이어 · 로컬 프레임 변경

| 어디 | 추가 | 옛 판 호환 |
|---|---|---|
| `wire.rs:RemoteSessionEndReason` | `HostHandover` · `ConsoleUserChanged` | `#[serde(other)] Unknown` — 옛 뷰어는 "알 수 없는 사유"로 끝나고 자동 재접속을 안 할 뿐 |
| `wire.rs:RemoteHostNoticeKind` | `LogonScreen` · `HandingOver` | 같다 |
| `local_frame.rs`(GUI ↔ 서비스 임대 파이프) | `LogonLeaseRequest::SessionEnding`(2026-12-28) | 같은 설치본의 같은 판끼리만 — 첫 프레임 `Version` 이 다르면 임대 연결이 서지 않는다 |
| `local_frame.rs`(net ↔ 서비스) | 서비스 → net 시작 프레임 · "받기 끄고 끝내라" · "인계로 끝내라"(사용자 net용, GUI가 보냄), net → 서비스 "도우미 띄워라 { 번호 }" · 감사 줄 | 같은 exe 묶음의 같은 판끼리만 — 서비스가 net의 판(본 설계서 §8.5)을 확인하고 다르면 띄우지 않는다 |
| `core`로 이동 | `HostConfigFile` · `HostPeerRecord`(지금 `net/src/host_peers.rs`) — 서비스(도우미 크레이트)가 시작 프레임을 만들게. **로직 변경 없는 이동 커밋**으로 먼저(저장소 지침) | — |

---

## 5. 설치 · 제거 · 업데이트

### 5.1 등록(사용자가 켤 때만)

- NSIS가 서비스를 **미리 깔지 않는다** — 대부분의 사용자는 이 기능을 쓰지 않고, 상주 SYSTEM 프로세스는 백신 · 신뢰 비용이 있다(본 설계서 §13-Q3).
- 승격 단계가 저장소를 쓴 뒤 `CreateServiceW`로 등록한다(`sc.exe`가 아니다 — 경로 따옴표, 본 설계서 §5.6 T10 표): `GitpervisorRemoteLogon` ·
  `SERVICE_WIN32_OWN_PROCESS` · `SERVICE_AUTO_START` · LocalSystem · `"<설치 폴더>\gitpervisor-remote-agent.exe" --logon-service`(Program Files 아래일
  때만) · 실패 동작 재시작 5초 / 30초 / 60초, 하루 뒤 초기화, `FailureActionsOnNonCrashFailures` 켬 · 등록 직후 `SetServiceObjectSecurity`로 IU · SU의
  `CR` 제거(§3.2). 메인 앱 `windows-sys`에는 `Win32_System_Services`가 이미 있다. 도우미 크레이트에는 서비스 본체를 위해 같은 피처를 더한다(네트워크
  크레이트가 아니다).
- `disable`: 서비스 정지 · 삭제 · 저장소 삭제(키 사본이 남지 않게).

### 5.2 업데이트(Tauri 업데이터 → NSIS passive, 조용한 업데이트 작업 포함)

설치 폴더의 `gitpervisor-remote-agent.exe`는 서비스 · 도우미 · 캡쳐 손자가 돌고 있으면 잠겨 있다.

| 훅 | 할 일 |
|---|---|
| `NSIS_HOOK_PREINSTALL`(업데이트 · 재설치 모두, 지금 있는 exe 해제 대기 **앞**) | **옛 exe를 부르지 않는다**(검토 I7) — 이 시점의 `$INSTDIR\gitpervisor.exe`는 옛 판이라 모르는 깃발을 주면 GUI가 뜬다(섞인 설치 재발). 대신 ① 레지스트리 `HKLM\SYSTEM\CurrentControlSet\Services\GitpervisorRemoteLogon`로 존재 확인 ② `"$SYSDIR\sc.exe" config GitpervisorRemoteLogon start= disabled` + `"$SYSDIR\sc.exe" failure GitpervisorRemoteLogon reset= 0 actions= ""`(검토 I8 — 강제 종료가 크래시로 잡혀 실패 동작이 설치 도중 옛 exe를 다시 띄우지 않게) ③ `"$SYSDIR\sc.exe" stop` ④ `sc query` 폴링으로 `STOPPED`까지 최대 30초 ⑤ 넘으면 `sc queryex`의 PID를 끝낸다 ⑥ 설치 폴더 도우미 exe 이미지의 남은 프로세스(콘솔 세션의 `--logon-child` · 캡쳐 손자)가 없어질 때까지 최대 10초 기다린 뒤 파일 교체로 간다. 서비스의 정지 처리는 진행 중 세션에 `Bye { hostShutdown }` → 도우미 정리(눌린 키 해제 · 잠금 규칙) → 도우미 · 손자 종료 확인 → 보고 |
| `NSIS_HOOK_POSTINSTALL`(새 exe) | `"$INSTDIR\gitpervisor.exe" --gpv-remote-logon-service refresh`: **저장소와 서비스가 둘 다 있을 때만** 경로 · 시작 유형(자동) · 실패 동작 · 보안 설명자를 다시 맞추고 시작한다. 없으면 아무것도 하지 않는다 |
| `NSIS_HOOK_PREUNINSTALL`(업데이트가 아닐 때) | PREINSTALL의 ①~⑥ + `sc delete` + `RMDir /r "$COMMONAPPDATA\Gitpervisor\remote-logon"` — 지금 두 예약 작업을 지우는 자리 |

- POSTINSTALL이 돌지 않은 채 끝났으면(설치 실패) 서비스는 DISABLED로 남는다 → **다음 앱 시작 때** GUI가 임대 파이프가 없고 저장소가 있음을 보고(사용자는
  저장소를 못 읽으므로 레지스트리의 서비스 시작 유형으로 본다) "로그아웃 접속 서비스가 멈춰 있습니다 — [다시 켜기]"(승격 → refresh)를 보인다. 원격 잠김은
  아니다 — 업데이트는 사용자가 로그온해 있을 때 일어나고 그때 원격은 사용자 net이 받는다.
- 판 어긋남: 서비스는 net · 도우미를 **자기와 같은 폴더의 exe**로만 띄우므로 업데이트 뒤 셋이 같은 판이다. GUI는 `Status`의 판이 다르면 로그를 남긴다.
- **구현(P8)과 위 표의 차이**: POSTINSTALL은 새 exe의 `--gpv-remote-logon-service refresh`가 아니라 `$SYSDIR\sc.exe`로 시작 유형(auto) · 실패 동작
  (`reset= 86400 actions= restart/5000/restart/30000/restart/60000` — 승격 단계의 `REMOTE_LOGON_FAILURE_*` 상수와 같은 값, 훅 단언이 묶는다)을
  되돌리고 `sc start`한다. PREINSTALL이 서비스를 본 때(`$GpvRemoteLogonServiceExisted`)만 — 경로(설치 폴더) · 보안 설명자는 업데이트로 바뀌지 않고,
  사본(logon.json · 키)은 판과 상관없는 모양이라 다시 쓰지 않는다(사용자 프로필이 필요해 설치 프로그램은 못 쓴다 — 어긋나면 설정의 [다시 맞추기]).
  판 대조는 `Status`가 아니라 임대 파이프의 첫 프레임(`check_local_version`)에서 이미 한다 — 판이 다르면 임대가 `failed`로 끝나고 로그에 남는다.
  DISABLED로 남은 경우의 안내는 설정 › 원격의 서비스 줄(`startDisabled` → [다시 맞추기] = 승격 `refresh`, 시작 유형도 auto로 되돌린다)과
  **앱 시작 5초 뒤 알림 한 번**(`RemoteLogonAccess.tsx:useRemoteLogonStartupNotice` → [원격 설정]) 둘이다.

### 5.3 dev · e2e

디버그 빌드는 서비스를 등록하지 않고 임대 파이프도 열지 않는다(본 설계서 §9.7). `--logon-service`는 자기 exe가 Program Files 아래가 아니면 바로 끝난다.
**이 PC(개발기)에서는 서비스 등록 · 실행을 하지 않는다** — 실기는 격리 VM에서만(§8).

---

## 6. 보안 검토

| 공격면 | 완화 | 남는 위험 |
|---|---|---|
| **로그오프 중 PC가 인터넷 입력을 받는다** | 기본 꺼짐 · 기기별 명시 켜기 · 켤 때 UAC + 목록 확인 · 대상은 자동 승인 기기 중 고른 것 · 미등록 키는 핸드셰이크 전에 버림 · 고정 키 QUIC/TLS · 로그온 화면 상한(§4.6) | 그 기기 키를 훔친 사람은 로그온 화면까지 온다 — 아래 "로그온 화면 자체" |
| **로그온 화면 자체**(검토 M4 — 개정 전 "암호를 모르면 못 간다"는 과장이었다) | 기기당 세션 · 시간 상한 · 감사 · 이벤트 로그 · 설정 화면 안내: 로컬 계정 **보안 질문 재설정 끄기**(`NoLocalPasswordResetQuestions`) · **계정 잠금 정책**(기본은 무제한 추측) | 로그온 화면이 하는 것은 다 할 수 있다: 다른 사용자 목록 보기 · 그 계정 암호 추측 · 보안 질문으로 로컬 계정 암호 재설정(정책을 안 켰다면) · 접근성 도구(돋보기 · 화상 키보드 · 내레이터) · 전원 메뉴로 재시작 · 종료. 원격 권한 = "그 PC 앞에 앉은 사람"이고, 그 범위를 이 앱이 줄이지 못한다 |
| net(인터넷 바이트 파싱)이 뚫림 | net은 특권 없는 LocalService(SeChangeNotify 하나 — P0 기준) · 디스크에 쓰지 않음 · 프로세스 SD SYSTEM만 · 네트워크 없는 SYSTEM 쪽은 net에게서 **고정 목록 메시지**만 받는다 · 도우미는 캡쳐 도구 경로를 net에게서 받지 않는다 · 주인 확인 · 인계 신호는 net을 거치지 않는다 | 뚫린 net은 Winlogon에 정상 입력을 보낼 수 있다 = 로그온 화면 조작. 이것은 기능의 정의와 같다. 메모리의 호스트 키는 net이 쥐고 있다(그 키로 할 수 있는 것은 이 호스트 흉내 — 본 설계서 T6) |
| 같은 LocalService를 쓰는 남의 서비스 | 프로세스 · 스레드 SD SYSTEM만 · 키는 파일이 아니라 stdin · 도우미 파이프는 클라이언트 PID 확인 | P0에서 확인 못 하면 두 번째 서비스(가상 계정)로 |
| SYSTEM 도우미 · 서비스 | Program Files 고정 경로 · 따옴표 경로 · cwd System32 · 사용자 경로를 읽지 않음 · 저장소 SD 검사(§3.2) · 리파스 열기 · 크기 상한 · 기동 횟수 제한 | 도우미 · 서비스 exe 자체의 결함 |
| **저장소 바꿔치기 · 경로 돌리기**(검토 C2) | 부모 · 저장소 명시 SD · 미리 있으면 소유자 · DACL · 리파스 검사 후 옮기고 재생성 · 서비스가 매번 검사하고 어긋나면 받지 않음 · 파일은 `OPEN_REPARSE_POINT` · 일반 파일 · 크기 상한 | — |
| 사용자 권한 악성 프로그램이 `host.json`에 자기 뷰어를 심음 | 서비스는 `host.json`을 읽지 않는다. 사본은 승격 단계에서만 늘어나고 그 창이 목록을 보인다 | D-7의 "사실상 UAC 우회" 때문에 같은 사용자 권한 프로그램이 승격 단계와 확인 창을 스스로 누를 수 있다. 이 기능이 연 길은 아니다 |
| 승격 단계의 주인 혼동 · TOCTOU(검토 13/M1) | 주인 = GUI PID 토큰(이미지 · 세션 확인) · `SHGetKnownFolderPath(토큰)` · 한 번 읽은 바이트로 확인 · 쓰기 | 승격 관리자가 그 토큰을 못 열면 기능 자체가 안 된다(P0 12) |
| 임대 파이프 | 첫 인스턴스 · 원격 거부 · DACL 주인만 · 생성 실패면 받지 않음 · 요청은 `Acquire`(줄이기만) · `Status` · 내리는 변경뿐 · 클라이언트는 서버 PID 확인 | 주인 권한 프로그램이 임대를 쥐고 놓지 않으면 서비스가 받지 않는다(서비스 거부만) |
| 회수 대기열 | 파일 추가만 · 형식이 회수 · 끄기뿐 | 심어서 할 수 있는 것은 회수뿐 |
| 서비스 제어(검토 15/M2) | IU · SU의 `CR` 제거 · 제어 코드 128은 "다시 읽기"만 | — |
| 다른 사용자가 로그온 | 주인 확인 전 Default 데스크톱은 영상 보류 · 입력 버림(§4.2) · 콘솔 사용자 ≠ 주인이면 끊고 잠금 | — (개정 전의 "첫 화면 몇 장" 틈이 없어졌다) |
| 인계 실패 · 끊김 · 크래시 | 잠금 규칙 · `handover.json` 복구 · 사용자 쪽 "끝나면 잠금" + 30초 잠금 | 잠금 수단(`WTSDisconnectSession`/`LockWorkStation`)이 SYSTEM에서 실제로 잠그는지 미확인 |
| SAS 정책 | 서비스가 직접 `SendSAS`(도우미는 청함 이벤트만) · 원래 값 기록 · 서비스 시작 때 되돌림 | — |
| 백신 · SmartScreen | 서비스는 켤 때만 등록 · **무서명 그대로 진행(2026-12-09 사용자 결정 Q9)** · VM에서 Defender 반응을 본다(등록 · 시작 · 콘솔 도우미 · 캡쳐) · 막히면 설정 줄과 오류에 안내 문구("백신이 로그아웃 접속 서비스를 막았습니다 — 예외에 추가하거나 끄세요") | **Windows 빌드가 무서명이다**(CLAUDE.md) — 백신이 서비스나 도우미를 격리하면 그 PC에서는 기능이 안 된다 |
| 표준 사용자 세션의 계정 간 경로(본 설계서 D-7 보안 검토 1(b) — 다른 관리자가 어깨너머 승격으로 띄운 창 · 자격 증명 창에도 입력이 닿음) | — | **2026-12-09 사용자 결정: 그대로 둔다.** 이 기능도 그 경로를 닫지 않는다. 로그온 화면 세션은 주인 확인 전에는 사용자 데스크톱에 입력하지 않으므로(§4.2) 그 경로를 넓히지도 않는다 |
| 네트워크 환경(검토 24 · L5) | 인바운드 방화벽 규칙을 **추가하지 않는다** | LocalService에는 사용자의 프록시 설정이 없다(사용자 프록시로만 나가는 망에서는 릴레이에 못 붙는다) · 옛 "이 앱 차단" 방화벽 규칙이 있으면 서비스 net에도 걸린다 · 들어오는 UDP가 막히면 릴레이 경유로 떨어질 것이다`[미확인]` |

**Windows Server 차이(실기 없음 — 설계만)**: (a) **UAC 없는 내장 Administrator**로 로그온하면 GUI가 승격 토큰이라 사용자 net이 시작을 거부한다
(`net/src/lib.rs:host_start_refusal` → 종료 코드 4) — 로그온 화면까지는 되고 인계받을 사람이 없어 120초 뒤 끊고 잠근다(§9-Q7). (b) RDP 시나리오 §4.5 (5).
(c) Server Core는 GUI가 없어 켤 수 없다. (d) "Ctrl+Alt+Del 요구"가 기본인 정책(도메인)이면 SAS 경로가 필요하다.

---

## 7. macOS · Linux

**2026-12-09 사용자 결정(Q8): macOS 로그인 창도 이번 범위다** — Windows 전용 1차안은 내지 않는다. Linux는 그대로(§7.2).
**맥 실기 장비가 지금 없다** — 아래의 macOS 사실은 출처가 이 저장소 실측(M1c 때 있던 맥 — `macos_sys.rs`의 2026-12-02 기록)인지, 공개 보고인지,
`[미확인]`인지 구분해 적고, 단계마다 "실기 필수(맥)"를 붙인다(§8.2 L 단계).

### 7.1 macOS — 로그인 창 설계

**구성** — Windows와 같은 세 조각(감독 = root · 네트워크 없음 / net = 권한 없음 / 화면 · 입력 = 로그인 창 컨텍스트)이고, "띄우는 주체"만 launchd다.

| 조각 | macOS에서 | Windows 대응 |
|---|---|---|
| 감독(서비스 본체) | **LaunchDaemon** `/Library/LaunchDaemons/com.greathoon.gitpervisor.remote-logon.plist` — root · `RunAtLoad` · `KeepAlive` · `ProgramArguments = [/Library/PrivilegedHelperTools/com.greathoon.gitpervisor.remote-agent, --logon-service]`. 콘솔 사용자 감시(`SCDynamicStore`의 `State:/Users/ConsoleUser` 알림 — 로그인 창이면 사용자 없음 · `loginwindow`) · §4.3 상태 기계 · 임대 소켓 · net 기동 · 감사 | `GitpervisorRemoteLogon`(SCM) |
| net | 감독이 `posix_spawn`으로 자식으로 띄우되 **`nobody`(uid −2) · 보조 그룹 없음**으로 권한을 내린 뒤 exec(`setgroups` · `setgid` · `setuid` — 되돌릴 수 없는 순서). 디스크에 아무것도 쓰지 않는 것 · 시작 프레임 · 감사 stdout은 Windows와 같다. 감독이 죽으면 net도 끝나게 stdin EOF로 끝난다(지금 계약) | 특권 지운 LocalService 자식 |
| 화면 · 입력(콘솔 도우미) | **LoginWindow LaunchAgent** `/Library/LaunchAgents/com.greathoon.gitpervisor.remote-logon-agent.plist` — `LimitLoadToSessionType = LoginWindow` · `RunAtLoad` · `KeepAlive` · `ProgramArguments = [/Library/PrivilegedHelperTools/com.greathoon.gitpervisor.remote-agent, --logon-window-agent]`. launchd가 로그인 창 세션에 root로 띄운다`[공개 자료 — launchd.plist(5) `LimitLoadToSessionType` · Apple TN2083]`. 감독은 이 프로세스를 띄우지 못하므로(맥에는 `CreateProcessAsUser`에 해당하는 길이 없다) **에이전트가 감독에 붙는다**: 감독의 소켓에 클라이언트로 붙고 세션 시작을 기다린다 | `--logon-child`(서비스가 콘솔 세션에 띄움) |
| 도우미 연결 | 감독이 소켓 둘(net 쪽 · 에이전트 쪽)을 받아 **바이트를 그대로 잇는다**(해석하지 않는다). 상대 확인: `getpeereid`(net = 감독 자식의 uid −2 · PID = 자식 PID, 에이전트 = uid 0) + `proc_pidpath`(에이전트 이미지 = 위 고정 경로). net 크레이트는 `unsafe` 금지라 fd 넘기기(SCM_RIGHTS)를 못 하므로 잇기가 가장 단순하다 | 서비스가 파이프 서버 · 서버 쪽 핸들을 도우미 stdio로 |
| 임대 | UNIX 도메인 소켓 `/var/run/gitpervisor-remote-logon/lease.sock` — 디렉터리 root:wheel 0755, 소켓 0666이되 **연결마다 `getpeereid` uid = 주인 uid인지 확인**(아니면 끊음) | 이름 있는 파이프 + DACL |
| 저장소 | `/Library/Application Support/Gitpervisor/remote-logon/` — root:wheel 0700. 부모가 미리 있으면 소유자 root · 쓰기 권한 · 심볼릭 링크를 검사하고 어긋나면 옮겨 재생성(§3.2의 규칙을 `lstat` · `O_NOFOLLOW` · `O_CLOEXEC` · 크기 상한으로). `audit.log`만 주인이 읽게 ACL(`chmod +a "<주인> allow read"`) | `%ProgramData%` |

**설치 · 켜기 — 관리자 암호 1회.** 이 앱의 맥 권한 상승은 이미 있다: `pc_care/elevate.rs`의 macOS `imp::run`이 고정 프로그램 enum(`ElevatedProgram`)과
`validate_arg`로 걸러진 인자를 `osascript -e 'do shell script "…" with administrator privileges'`로 root 실행한다(지금 쓰는 곳: `Launchctl`). 여기에 "이 앱 자신
`--gpv-remote-logon-access <enable|disable|refresh> <GUI PID>`" 하나를 더한다(임의 경로를 받지 않는 원칙 유지). `SMAppService`(macOS 13+)는 쓰지 않는다 —
plist를 앱 번들 안에 두고 **번들 서명 신원에 묶어** 관리하는 방식이라 자체 서명에서 승인 · 유지가 되는지 근거가 없고`[미확인]`, 번들이 업데이트로 통째 바뀌는
이 앱의 업데이트 경로와도 묶인다. root가 된 승격 모드가 하는 일:

1. 주인 = GUI PID의 uid(`proc_pidinfo`) — 그 프로세스의 실행 파일(`proc_pidpath`)이 `/Applications/Gitpervisor.app/Contents/MacOS/` 아래이고 App Translocation
   경로가 아닌지 확인(본 설계서 §5.6 macOS 1단계와 같은 거부 규칙). 사용자 데이터 폴더는 `getpwuid(uid)`의 홈 아래 — 환경 변수를 쓰지 않는다. `host.json` ·
   `host.key`를 `O_NOFOLLOW` · 일반 파일 · 크기 상한으로 **한 번** 읽는다. 확인 창은 Windows와 달리 **승격 전에 GUI가** 대상 기기 목록으로 보이고(root 프로세스가
   사용자 화면에 창을 그리는 길은 쓰지 않는다), GUI가 그 목록의 해시를 인자로 넘긴다. 승격 모드는 자기가 읽은 바이트에서 만든 목록의 해시가 같을 때만 쓴다 —
   확인한 것과 쓰는 것이 같다. 관문은 SecurityAgent가 그리는 관리자 암호 창이다(같은 사용자 권한 프로그램이 손쉬운 사용 허용을 가졌다면 그 창도 조작할 수 있다 —
   Windows의 D-7 한계와 같은 부류).
2. 번들의 `Contents/MacOS/gitpervisor-remote-agent` · `gitpervisor-remote-net`을 `O_NOFOLLOW`로 열어 `/Library/PrivilegedHelperTools/`의 임시 이름으로 복사(root:wheel
   0755)한 뒤 **복사본의 서명 신원을 고정값과 대조**한다 — `codesign`의 지정 요구 조건 `certificate root = H"b2be003e…"`(`DOCS/macos-code-signing.md`의 자체 서명
   인증서 SHA-1)와 기대 식별자. 맞을 때만 제자리로 rename(본 설계서 §5.6 T10 "검사하고 나서 복사하면 바뀐다" — 복사본을 잰다). `launchd`는 서명을 검사하지 않으므로
   이 대조가 유일한 문이다.
3. plist 둘을 생성해(root:wheel 0644) 쓰고 `launchctl bootstrap system /Library/LaunchDaemons/…` — LoginWindow 에이전트는 다음 로그인 창 세션에서 launchd가 싣는다
   (지금 로그인 창 세션이 없으므로). 저장소 쓰기 · 감독에 "다시 읽기"(임대 소켓의 root 전용 명령 — 승격 모드는 uid 0).
4. `disable`: `launchctl bootout` 둘 · plist · 도우미 사본 · 저장소 삭제.

macOS 13+는 `/Library/LaunchDaemons`에 항목이 생기면 "백그라운드 항목이 추가됨" 알림을 띄우고, 사용자가 시스템 설정 › 로그인 항목에서 끌 수 있다`[공개 자료]`.
끄면 데몬이 안 뜬다 → 임대 소켓이 없으니 GUI가 "로그아웃 접속 서비스가 꺼져 있습니다(시스템 설정 › 로그인 항목)"를 보인다. 표시 이름은 서명 신원에서 온다`[미확인]`.

**서명 · 공증 전제.** 이 저장소의 맥 앱은 CI가 자체 서명 인증서로 서명하고 공증은 없다(`DOCS/macos-code-signing.md` — hardened runtime 끔). 필요한 것: ① 두 도우미가
**고정 식별자**로 서명돼야 한다(`com.greathoon.gitpervisor.remote-agent` 등). TCC 허용은 지정 요구 조건(식별자 + 인증서)에 묶이는데, Tauri가 `externalBin`을 어떤
식별자로 서명하는지 확인하지 못했다`[미확인 — 링커 ad-hoc 서명이면 식별자가 빌드마다 무작위라 업데이트마다 허용이 풀린다]` → 필요하면 CI에서 두 도우미만
`codesign --force --identifier … -s <SHA-1>`로 다시 서명한다(L2). ② 인증서를 바꾸지 않는다(CLAUDE.md — 신원이 바뀌면 모든 허용이 풀린다). ③ 복사해 둔 사본은
격리 속성(quarantine)이 없다(root `cp`) — Gatekeeper 첫 실행 검사를 타지 않는다. Apple Silicon은 서명 없는 Mach-O를 실행하지 않지만 자체 서명이면 된다.

**로그인 창에서의 화면 캡쳐.**
- 지금 맥 캡쳐는 `capture_macos.rs`의 `CGDisplayCreateImage`(+ OpenH264)이고, macOS 27.2에서도 돈다`[실측 2026-12-02 — macos_sys.rs]`. 로그인 창 에이전트도 같은
  `--capture --source macos:<n>` 자식을 쓴다 — 새 캡쳐 백엔드를 만들지 않는다.
- ScreenCaptureKit은 쓰지 않는다 — 사용자 세션의 WindowServer 연결 · 공유 선택기를 전제로 하는 API라 로그인 창 컨텍스트에서 되는지 근거가 없다`[미확인]`.
  사용자 세션의 캡쳐는 2027-01-01부터 ScreenCaptureKit 스트림으로 갈아타지만, root로 도는 도우미는 `capture_macos.rs`가 긁기에 묶어 둔다.
  `CGDisplayStream`도 같은 이유로 대안 후보로만 둔다.
- **TCC 화면 기록**: 화면 기록 허용(`kTCCServiceScreenCapture`)은 기기 전역 TCC 데이터베이스에 들고 실행 파일의 서명 신원에 묶인다`[공개 자료 — 확인 필요]`.
  지금 앱은 "자식은 앱의 권한으로 묻는다"(책임 프로세스)는 성질로 앱 본체가 청한다(`remote_host_permissions_macos.rs`). **launchd가 띄운 도우미는 책임 프로세스가
  자기 자신**이라 앱의 허용을 빌리지 못하고, 로그인 창에는 허용 창에 답할 사람이 없다. 그래서 켜기 흐름에 "시스템 설정 › 개인정보 보호 및 보안 › 화면 기록에서
  'Gitpervisor 로그인 창 도우미'를 켜세요" 단계를 둔다. 맨 실행 파일을 그 목록에 [+]로 넣을 수 있는지`[미확인]` — 안 되면 도우미를 작은 `.app` 껍데기
  (`/Library/PrivilegedHelperTools/Gitpervisor Remote Logon.app`)로 싸서 넣는다. 로그인 창 컨텍스트의 root 프로세스에 이 허용이 실제로 적용되는지,
  macOS 15의 주기적 재확인 창이 로그인 창에서 캡쳐를 막는지`[미확인 — 본 설계서 §5.6 (c) "14.4+ 동작 보고와 15 실패 보고 공존"(무인 U19 · U24)]`. 허용이 없으면
  `CGDisplayCreateImage`는 바탕 · 메뉴 막대만 담은 그림을 돌려준다`[실측 — macos_sys.rs 201행 주석, 사용자 세션 기준]` → 도우미가 `HostNotice { permissionNeeded }`를
  보내고 감사에 남긴다.
- 허용 확인: 감독이 로그인 창 에이전트의 `CGPreflightScreenCaptureAccess()` 결과를 받아 `Status`로 GUI에 준다 — 다만 그 값은 로그인 창 세션이 생겨야 읽힌다
  (켜기 직후에는 "다음 로그아웃 때 확인됨"으로 보인다).

**입력.** 지금 맥 주입은 `inject_macos.rs`의 `CGEventPost`이고 손쉬운 사용 허용(`AXIsProcessTrusted`)이 필요하다(사용자 세션 실측 — M1c). root · 로그인 창
컨텍스트의 `CGEventPost`에도 손쉬운 사용 허용이 필요한지, 로그인 창 암호란의 보안 입력(Secure Event Input)이 합성 이벤트를 받는지`[미확인 둘 다]` — 화면 기록과
같은 설정 단계에 "손쉬운 사용"을 같이 둔다. SAS 같은 것은 맥에 없다.

**로그인 뒤 인계 — Windows 것을 그대로 쓴다(임대 · `hostHandover` · 자동 재접속 · 잠금 규칙).** 차이 둘:
- 로그인하면 로그인 창 세션이 끝나 **LoginWindow 에이전트가 내려간다**`[미확인 — launchd가 세션 종료 때 그 에이전트를 끝낸다는 것이 통념]`. 그래서 맥에는 "인계
  대기 동안 사용자 데스크톱을 보여 주기"가 없다 — 콘솔 사용자가 주인으로 바뀌는 순간(`State:/Users/ConsoleUser`) 감독이 `Bye { hostHandover }`를 보내고 뷰어는
  "넘겨받는 중"으로 자동 재접속을 시작한다. 이것은 §4.2(기본 데스크톱은 주인 확인 뒤에만)보다 더 좁다 — 맥은 사용자 데스크톱을 서비스 쪽에서 아예 보내지 않는다.
- 사용자 앱 기동: `launchctl asuser <주인 uid> /usr/bin/open -b com.greathoon.gitpervisor`(인계 대기에 들어갈 때 뷰어 세션이 있었을 때만 — Q3과 같은 규칙). 앱 GUI가
  임대를 받아 가면 평소의 세션. 120초 안에 임대가 안 오면 화면을 잠근다 — root에서 사용자 세션을 잠그는 수단(`launchctl asuser <uid>`로 잠금 명령 · 화면 끄기 +
  "즉시 암호 요구")은 `[미확인 — 본 설계서 §5.5의 macOS 잠금 수단과 같은 미결]`.
- 콘솔 사용자가 주인이 아닌 사람이면 Windows와 같이 끊는다(`consoleUserChanged`).

**업데이트.** Tauri 업데이터는 사용자 권한으로 `/Applications/Gitpervisor.app`을 통째로 바꾼다. **root 사본(`/Library/PrivilegedHelperTools`)은 바뀌지 않는다** —
그래서 사용자 권한 업데이트가 root로 도는 코드를 바꾸지 못한다(본 설계서 §5.6 T10 표의 macOS 열). 판이 어긋나면:
- 임대 소켓의 `Status`에 감독 판이 실린다 → GUI가 자기 판과 다르면 "로그아웃 접속 도우미 갱신 — 관리자 암호 필요"를 보이고, 누르면 승격 모드 `refresh`가
  `launchctl bootout` → 위 2(복사 · 서명 대조 · rename) → `bootstrap`. 서명 신원이 같으므로 TCC 허용은 이어진다`[미확인 — 식별자 고정이 전제, 위 ①]`.
- 갱신 전까지는 옛 도우미가 돈다. 와이어는 판 협상이 있고(본 설계서 §8.4), 임대 프로토콜은 `Acquire` · `Status` · 회수만이라 판이 달라도 뜻이 같다(임대 메시지에
  판 번호를 싣고 모르는 요청은 무시). net과 에이전트는 감독과 같은 폴더의 사본이라 셋은 늘 같은 판이다.
- 데몬 정지 · 재시작은 업데이트 때 필요 없다(번들의 exe를 잡고 있지 않다). `refresh` 때만 bootout → bootstrap.

**제거.** 맥에는 제거 프로그램이 없다(앱을 휴지통으로). 그래서 ① 설정의 "로그아웃 접속 끄기"가 `disable`을 한다 ② 앱 없이 남은 데몬은 시작할 때마다 저장소에 적힌
번들 경로(`/Applications/Gitpervisor.app`)의 존재와 서명 신원을 보고, 없으면 **받지 않고** 감사 · 시스템 로그(`os_log`)에 한 줄 남긴다(지우지는 않는다 — root가
남의 지시 없이 파일을 지우지 않게). ③ `DOCS/TROUBLESHOOTING.md`에 수동 제거 명령(`launchctl bootout` · 파일 넷 삭제)을 적는다.

**맥의 받기 판정**은 §4.3 표에서 "콘솔 사용자 = 주인이고 잠김 → 받음" 줄이 빠진다(맥의 잠금 화면은 사용자 세션 안이라 LoginWindow 에이전트가 없다 —
§1.3). 상태 기계 함수는 하나이고, OS 어댑터가 "잠긴 주인 세션을 받을 수 있는가"를 거짓으로 준다.

**Windows와 공유하는 것 · OS별인 것**

| 공유(한 번 만든다 · OS와 무관한 코드) | Windows 전용 | macOS 전용 |
|---|---|---|
| net `--logon-mode` 전부(시작 프레임 · 메모리 상태 · 감사 stdout · 파일 · 클립보드 끔 · 상한 · 서비스 왕복 런처 · 승격 검사 경로 없음) | SCM 서비스 · 제한 토큰 · 프로세스 SD | LaunchDaemon · `nobody`로 내린 net |
| 와이어(`hostHandover` · `consoleUserChanged` · `logonScreen` · `handingOver`) · 뷰어 자동 재접속 | 콘솔 세션 SYSTEM 도우미 · Winlogon 따라가기 · SAS | LoginWindow LaunchAgent · 감독의 소켓 잇기 |
| §4.3 상태 기계(순수 함수 + OS 어댑터) · 임대 프로토콜 메시지(`Acquire` 스냅숏 · `Granted` · `Status` · 회수) · 회수 규칙(교집합 · `endpointId` 다르면 삭제) | 임대 = 이름 있는 파이프 · DACL | 임대 = UDS · `getpeereid` |
| 감사 형식 · 감사 출처 규칙(§3.4) | 이벤트 로그 | `os_log` |
| 저장소 형식(`logon.json`) · 검사 규칙(소유자 · 링크 · 크기) | `%ProgramData%` SD · 리파스 | `/Library/Application Support` 모드 · `O_NOFOLLOW` |
| 승격 단계의 순서(주인 = GUI PID · 한 번 읽기 · 같은 바이트로 쓰기) | UAC · `CreateServiceW` · NSIS 훅 | `osascript` 관리자 암호 · 사본 서명 대조 · `launchctl` · `refresh` |
| GUI 설정 줄 · 기기별 스위치 · 어긋남 표시 · i18n | — | 화면 기록 · 손쉬운 사용 설정 안내 · 백그라운드 항목 안내 · 도우미 갱신 안내 |

**자동 테스트로 덮는 맥 순수 로직**(맥 없이 이 개발기의 `cargo test`로 돈다 — `#[cfg(target_os)]` 밖의 순수 모듈로 둔다): launchd plist 생성(키 · 값 · `LimitLoadToSessionType` ·
경로가 고정값인지 — 생성 결과를 문자열로 단언) · 고정 경로 규칙(`/Applications/…` · Translocation 거부) · 서명 요구 조건 문자열 · 받기 상태 기계의 맥 어댑터 줄 ·
임대 메시지 · 저장소 검사 판정(모드 · 소유자 · 링크 여부를 입력으로 받는 순수 함수). 실제 `launchctl` · `codesign` · TCC · 캡쳐 · 주입은 **실기 필수(맥)**.

### 7.2 Linux — 그대로

| OS | 같은 기능의 길 | 근거 | 이번 범위 |
|---|---|---|---|
| **Linux GNOME Wayland(Ubuntu 기본)** | GDM 그리터는 `gdm` 사용자의 별도 Wayland 세션이라 사용자 권한 포털로 못 잡는다. 잡으려면 root KMS 캡쳐 같은 root 구성요소가 필요하다 | 본 설계서 §5.6 "끝내 안 되는 것" · §13-Q6(Linux에는 root 구성요소를 두지 않는다) | **안 된다** — 대안은 본 설계서 M3의 "자동 로그인 + 즉시 잠금"(로그오프 상태를 없앤다). D-8 Wayland 호스트 위에서 따로 |
| **Linux Xorg(LightDM 등)** | 그리터 X 디스플레이에 root로 `XAUTHORITY`를 얻어 x11grab · XTEST — 기술적으로 가능 | 같은 §13-Q6 | 범위 밖(root 데몬이 필요) |

### 7.3 UI 알림

설정 › 원격의 기기 줄 "로그아웃 상태에서도 접속" 스위치:
- **Windows · macOS**: 켤 수 있다. macOS는 켠 뒤 설정 줄에 "시스템 설정에서 화면 기록 · 손쉬운 사용을 'Gitpervisor 로그인 창 도우미'에 허용하세요 —
  허용 여부는 다음 로그아웃 때 확인됩니다"와 [시스템 설정 열기]를 둔다.
- **Linux**: 보이되 끈 채 비활성 + 설명 한 줄(개정 전 문구 유지) — "Linux에서는 로그인 화면에 접근할 수 없습니다 — 자동 로그인과 화면 잠금을 쓰면 잠금 화면에서
  원격으로 풀 수 있습니다(지원 예정)".

문구는 `src/i18n/text-remote.ts`에 두 언어로. 뷰어 쪽은 OS를 가리지 않는다.

---

## 8. 단계별 구현 계획

각 단계 = 커밋 하나 이상 · 단계마다 자동 검사(`cargo test` · `tsc --noEmit` · 관련 스위트)를 같이 남긴다. **실기는 격리 VM에서만**(`F:\gpv-update-test` ·
`scripts/update-test` — win11 · win10 VM. 이 PC에서 서비스 등록 · 예약 작업 · 설치 파일 실행 금지). **VM은 Hyper-V 확장 세션을 끄고 기본 콘솔로** 연다 — 확장
세션은 RDP라 "콘솔 세션"이 아니게 되어 잰 것이 무효다. 입력은 VM 가상 키보드로. **VM에는 GPU가 없다** — GPU 가 있는 PC의 캡쳐 경로(비디오 프로세서 · 변화 지도)는 잴 수 없다.
Server VM은 없다 → Server 항목은 전부 "미실측".

### 8.1 P0 확인 표(스파이크 — `.spike/`, 제품 코드 아님)

| # | 확인 | 통과 기준 | 실패하면 | 결과 `[실측 2026-12-09 — Win11 26100 · Win10 19045, 따로 적지 않으면 둘이 같다]` |
|---|---|---|---|---|
| 1 | 서비스에서 `LogonUserW(LocalService)` → `CreateRestrictedToken(DISABLE_MAX_PRIVILEGE)` 토큰의 무결성 · 특권 · 로그온 SID | 특권 = SeChangeNotify 하나 · 무결성 System 아님 | 두 번째 서비스(가상 계정 · RESTRICTED · RequiredPrivileges)로 | **특권 통과 · 무결성 실패 → 보완해 통과.** 로그온 토큰 특권 11개(SeImpersonate · SeAssignPrimaryToken · SeCreateGlobal …) → 제한 토큰은 `SeChangeNotifyPrivilege` 하나. 무결성은 제한 뒤에도 **System(S-1-16-16384)**. `SetTokenInformation(TokenIntegrityLevel, S-1-16-12288)`이 성공해 High로 내려가고, 그 토큰의 자식도 정상(user32 · 릴레이 HTTPS). 로그온 SID는 `LogonUserW` 호출마다 새 `S-1-5-5-0-x`(그룹 15개는 그대로). → §4.1 1에 High 낮추기 추가 |
| 2 | 그 토큰 + `lpDesktop = ""` + 프로세스 SD SYSTEM만으로 net 기동 · 다른 LocalService 프로세스의 `OpenProcess` | net이 릴레이에 붙음 · 남의 OpenProcess 실패 | 위와 같다 | **SD를 고쳐 통과.** `lpDesktop=""` → 창 스테이션 `Service-0x0-3e5$` · 데스크톱 `Default`, user32 정상, 릴레이(`use1-1.relay.n0.iroh.link`) HTTPS 200(0.8~1.0초). `NULL`도 같은 곳으로 떠서 0xC0000142가 없었다(.NET 자식 기준). net 바이너리 대신 같은 토큰 · 같은 SD의 탐침 자식으로 쟀다 — iroh 연결 자체는 P4 실기. 남의 LocalService 토큰(특권 그대로) 프로세스가 연 결과: `D:P(A;;GA;;;SY)`만 → QUERY_LIMITED · VM_READ · VM_WRITE는 5지만 **READ_CONTROL · WRITE_DAC가 열려**(대상 SD = `O:LSD:P(A;;0x1fffff;;;SY)`, 소유자 암묵 권한) DACL을 고쳐 쓴 뒤 VM_READ · ALL_ACCESS까지 열림. `O:SYD:P(A;;GA;;;SY)` → 8가지 접근 전부 5. `D:P(A;;GA;;;SY)(A;;RC;;;OW)` → READ_CONTROL만. 기본 SD(SY · LS GA) → 전부 열림. → §4.1 2를 `O:SY`로 |
| 3 | 세션 0 잡에 콘솔 세션 프로세스 넣기 | 실패(검토 주장)를 확인 — 도우미 수명 관리 설계(§4.1)의 근거 | 넣어지면 잡으로 단순화 | **넣어진다(검토 주장과 다름).** 세션 0 SYSTEM이 SYSTEM 토큰의 세션을 콘솔(1)로 바꿔 `CREATE_SUSPENDED`로 띄운 프로세스 → `AssignProcessToJobObject` 성공. `KILL_ON_JOB_CLOSE` 잡에 넣고 잡 핸들을 닫자 그 프로세스가 끝났다. **단 빈 잡으로만 쟀다** — VM 첫 실기(SYSTEM)에서 세션 0 프로세스(net)가 이미 든 잡에 콘솔 프로세스를 넣으면 오류 5, 콘솔 하나만 든 잡은 성공: **한 잡 = 한 세션**. → §4.1 "도우미는 도우미마다 따로 잡에" |
| 4 | 로그오프 뒤 콘솔 세션 번호 · 세션 알림 순서(LOGOFF · CONSOLE_CONNECT · LOGON · LOCK) | 표로 기록 — 판정은 순서에 기대지 않는다 | — | 로그오프: `SESSION_LOGOFF(1) → CONSOLE_DISCONNECT(1) → CONSOLE_CONNECT(3)` — **콘솔 번호가 1 → 3으로 바뀌고**, 그 사이 `WTSGetActiveConsoleSessionId` = 0xFFFFFFFF(0.1초 남짓). 로그온: `SESSION_LOGON(3)` 하나(새 번호 없음 · LOCK 없음). 잠금: `SESSION_LOCK`. 서비스의 `WTSDisconnectSession`: `CONSOLE_DISCONNECT(1) → SESSION_LOCK(1) → CONSOLE_CONNECT(2)`. 끊긴 세션으로 다시 로그온: **Win11** `CONSOLE_DISCONNECT(2) → SESSION_UNLOCK(1) → CONSOLE_CONNECT(1)`, **Win10** `CONSOLE_DISCONNECT(2) → CONSOLE_CONNECT(1) → SESSION_UNLOCK(1)` — OS마다 순서가 다르다(알림을 "다시 판정" 신호로만 쓰는 §4.3 그대로). ARSO 부팅: `SESSION_LOGON → SESSION_LOCK`(0.05~1.1초) |
| 5 | Winlogon(로그오프 상태 · 재부팅 직후)에서 SYSTEM DXGI 프레임 · Winlogon → Default 전환 때 캡쳐 재기동 시간 | 프레임이 나옴 · 재기동 1초 안 | 도우미 안 Desktop Duplication(본 설계서 부록 A-4) | **통과.** 설치된 `gitpervisor-remote-agent.exe --capture --source dxgi:0:0 --encoder openh264`를 콘솔 세션 SYSTEM · `lpDesktop = winsta0\Winlogon`으로 띄움: 로그오프 화면 · 재부팅 직후 로그온 화면 · 잠금 화면 · 끊김 뒤 새 콘솔 세션 모두 FLV가 나옴(4KB까지 0.09~1.8초). 입력 데스크톱이 바뀐 뒤(30ms 폴링 감지 포함) 새 데스크톱으로 다시 띄워 4KB까지 **0.08~0.94초**. 주의 둘: 새 콘솔 세션이 막 생긴 순간의 첫 실행이 22 · 21로 끝난 적이 있다(0.7초 뒤 재시도로 됨 — D-7 5의 백오프로 덮임). 끊긴 세션에 붙은 캡쳐는 계속 21(화면 없음) |
| 6 | SYSTEM `SendInput` → LogonUI(Windows 10 · 11 각각) | 암호 입력 · 로그온 성공 | 기능 성립 불가 — 사용자 보고 | **통과(둘 다).** 콘솔 세션 SYSTEM이 입력 데스크톱에 붙어 `KEYEVENTF_UNICODE`로 암호 + Enter: 로그오프 화면 · 재부팅 직후 화면 · 잠금 화면 · ARSO 잠금 · 끊김 뒤 로그온 화면 전부 로그온/해제 성공. 잠금 화면은 커튼(LockApp)이 Default에 있어 **첫 키 뒤 입력 데스크톱이 Winlogon으로 바뀐다** — 다시 붙어야 들어간다(§4.2 주입 스레드의 데스크톱 따라가기가 필요한 이유). Ctrl+Alt+Del 요구 정책이 꺼진 상태에서만 쟀다 |
| 7 | `WTS_SESSION_LOGON` 알림 시각 vs 입력 데스크톱이 Default가 되는 시각 | 차이 기록 — §4.2 규칙이 그 틈을 덮는지 | — | **LOGON이 언제나 먼저.** 로그오프 화면에서 로그온: LOGON → Default까지 Win11 2.84초 · Win10 2.47초(그동안 입력 데스크톱은 Winlogon의 "환영" 화면). 부팅 자동 로그온: Win11 9.3초 · Win10 4.3초. 반대 순서는 없었다 → 서비스가 주인 확인을 Default 등장 전에 끝낼 수 있고, §4.2 규칙은 그 반대 경우의 안전망이다. 잠금 해제는 Default 전환과 `SESSION_UNLOCK`이 거의 같이(Win10 15ms) |
| 8 | SYSTEM 도우미의 잠금 수단(`WTSDisconnectSession` · `LockWorkStation`) | 실제로 잠김(세션 상태 locked · 화면) | 다른 수단 조사 | **둘 다 잠근다.** `LockWorkStation`(콘솔 세션 SYSTEM, 기본 데스크톱): 성공 → 1.5초 안 `WTSSessionInfoEx` = LOCKED · LogonUI · 콘솔 번호 그대로. 입력 데스크톱은 Winlogon으로 갔다가 0.1~0.45초 뒤 Default(LockApp)로 돌아온다. `WTSDisconnectSession(콘솔)`(세션 0에서도 됨): 주인 세션 = 끊김 + LOCKED, 콘솔 = 새 번호의 로그온 화면. → §4.5 잠금 방법 |
| 9 | **같은 호스트 키** 두 프로세스가 한 릴레이에 붙을 때 | 나중 것이 받는가(A3과 같은가) | 임대 기한 · 순서 다시 설계 | **미측정** — 같은 키로 net 두 개를 띄우는 하네스가 필요하다(VM 성질이 아니라 릴레이 성질이라 VM이 아니어도 된다). P3 통합 테스트 · 실릴레이 실험으로 넘긴다. 그때까지 임대(§4.4)로 동시 수신을 막는 설계는 그대로 |
| 10 | 부팅 뒤 서비스가 릴레이에 붙기까지 · 빠른 시작에서 서비스가 새로 시작하는가 | 시간 기록 · 빠른 시작에서도 받음 | 빠른 시작이면 "켜기" 때 경고 | 다시 시작(`shutdown /g`): 서비스 시작 = 부팅 뒤 **5.0초**(Win10) · **7.1초**(Win11), 릴레이 HTTPS = 그 뒤 0.6~2.0초. 전원 끔 → 켬(Win11, 밀린 업데이트 처리 포함): 31.0초 · 33.9초. 서비스가 뜰 때 이미 LogonUI가 있었다. **빠른 시작은 미측정** — VM 펌웨어가 최대 절전을 지원하지 않아(`powercfg /a`) 빠른 시작 자체가 없다. 실기 PC에서 잰다 |
| 11 | 사용자 토큰 + 환경 블록으로 GUI 기동 · ARSO(`shutdown /sg`) 뒤 콘솔 상태 | GUI가 사용자 환경으로 뜸 · ARSO 뒤 주인 세션이 잠긴 채 콘솔 | Q3 · Q5 재검토 | **통과.** `WTSQueryUserToken(콘솔)` = 주인 · Medium(UAC 거른 토큰) → `CreateEnvironmentBlock` → `CreateProcessAsUserW(winsta0\default)`: 자식 `cmd`의 `USERPROFILE` · `APPDATA` · `LOCALAPPDATA` · `TEMP`가 주인 것, notepad가 주인 작업표시줄에 뜸. ARSO: **`/sg`는 전원 끄기**라 `/g`(다시 시작)로 쟀다 — 시험 VM의 `AutoAdminLogon`을 잠시 끄고 `/g` → 주인이 LOCKED로 콘솔 · explorer 떠 있음. 자동 로그온이 켜져 있으면 자동 로그온이 이겨 풀린 세션으로 뜬다. Q3 · Q5 기본값 유지 |
| 12 | `sc sdshow`(기본 SD에 IU · SU `CR` 있는가 → 제거 뒤) · 승격 관리자가 GUI PID 토큰을 여는가(OTS 승격 포함) | `CR` 제거 확인 · 토큰 열림 | 토큰을 못 열면 GUI가 자기 SID를 인자로 넘기고 승격 단계가 GUI 프로세스 이미지 · 세션만 확인 | **통과(조건 하나).** 기본 SD = `(A;;CCLCSWLOCRRC;;;IU)(A;;CCLCSWLOCRRC;;;SU)` — `CR` 있음. `sc sdset`으로 `CCLCSWLORC` 확인. 사용자 explorer 토큰(`TOKEN_QUERY`): 같은 계정 승격 → 열림. **다른 관리자 계정 승격(OTS 대역 — 임시 관리자 · 비밀번호 로그온 · RunLevel Highest)** → `SeDebugPrivilege`가 꺼진 채면 `OpenProcess` 5, 켜면 열림. → §3.2 승격 모드가 `SeDebugPrivilege`를 켠다 |

방법: VM 안에서 C# 탐침 하나(`csc` 컴파일)를 1~3은 SYSTEM 예약 작업(세션 0)으로, 4~8 · 10 · 11은 임시 자동 시작 서비스(`SERVICE_ACCEPT_SESSIONCHANGE`)와
그 서비스가 콘솔 세션에 띄운 SYSTEM 감시 프로세스(입력 데스크톱 30ms 폴링 · 캡쳐 기동 · `SendInput` · 잠금)로 돌렸다. 시각은 모두 같은 VM의
`GetTickCount64`. Hyper-V 기본 콘솔(확장 세션 아님) · GPU 없음. 끝난 뒤 서비스 · 파일 · 임시 계정을 지우고 `AutoAdminLogon`을 되돌렸다.

### 8.2 단계

| 단계 | 내용 | 자동 테스트 | VM 실기 |
|---|---|---|---|
| **P0** | §8.1 | — | 12항목 결과 표(본 문서 부록으로) |
| **P1 이동** | `HostConfigFile` · `HostPeerRecord`를 `core`로 — 로직 변경 없는 이동만 | 기존 테스트 그대로 초록 | — |
| **P2 와이어** | 종료 사유 둘 · 알림 둘 · 로컬 프레임 메시지(시작 프레임 · 도우미 요청 · 감사 줄 · 끝내기 두 종) · 페어 필드 `logonAccess` | serde 왕복 · 옛 판이 `Unknown`으로 읽는지 · `logonAccess`가 `auto_approve`에 묶이는지 | — |
| **P3 net** | `--logon-mode`: 시작 프레임 · 메모리 상태 · 감사 stdout · 파일 · 클립보드 끔 · 상한 · **`HostAgentLauncher` 비동기화**(자식 모드 포함) · 서비스 왕복 런처 · 승격 검사 경로 없음(인자 조합 거절) · 사용자 net의 "인계로 끝내라" · GUI 요청의 `LockOnEnd` | `HostPolicy` 단위 · 인자 거절 · 릴레이 경유 통합 테스트에 로그온 모드 시나리오(가짜 도우미 · 가짜 서비스 = 테스트가 stdio 쪽) · 디스크에 아무 파일도 안 생기는지 | — |
| **P4 서비스 본체** | `--logon-service`: SCM 디스패처(`ACCEPT_SESSIONCHANGE · STOP · PRESHUTDOWN`) · 정지 처리 · §4.3 상태 기계 · 저장소 검사(§3.2) · 회수 대기열 · net 기동(제한 토큰) · **net 메시지 계속 읽기** · 감사 · 이벤트 로그 · 시작 때 잔재 정리 | 상태 기계 표 전부(사용자 없음/주인 잠김/주인 풀림/타인 × 임대 × 세션 × 기한) · 저장소 SD · 리파스 · 크기 거절 · SDDL 문자열 · 회수 형식 | 서비스 수동 등록 → 로그오프 · 로그온 · 잠금에 따라 net 소켓이 열고 닫힘 · net 특권 확인 — **실기(부록 D-9)**: 로그오프 화면에서 받음 · 로그온 뒤 쉼 통과(0.95.7 · 0.95.8), 재부팅 뒤 서비스 5초 통과. 0.95.6에서 저장소 DACL에 SY 없음 → 3674a3a. net 특권 통과(0.95.6 · 저장소 ACL 우회 상태: LOCAL SERVICE · 무결성 High · 특권 SeChangeNotify 하나 · 세션 0) |
| **P5 콘솔 도우미 + 등록 · 정지 훅** | `--logon-child` 시작 조건 · 파이프 stdio · 주인 확인 · 인계됨 이벤트 · **Winlogon 한정 규칙** · **직접 SYSTEM 캡쳐 경로** · 주입 데스크톱 따라가기 · SAS · **잠금 규칙과 예외** · 서비스의 도우미 핸들 수명. 함께: 승격 단계 `--gpv-remote-logon-access`(주인 토큰 · 한 번 읽기 · 확인 창 · 저장소 SD · `CreateServiceW` · SD에서 `CR` 제거) · NSIS PREINSTALL · PREUNINSTALL(검토 계획 — 정지 · 제거 훅은 VM 서비스 등록과 같이) | 인자 거절 · 시작 조건 순수 함수 · `session_guard` 잠금 예외(인계 성공만 안 잠금 · `LockOnEnd{false}` 무시) · Winlogon 한정 판정 순수 함수 · 훅 소스 단언(옛 exe를 부르지 않음 · `$SYSDIR\sc.exe`) | 로그오프 화면 · 재부팅 직후 · ARSO에서 보이고 로그온 · Ctrl+Alt+Del · 세션 중 net kill → 눌린 Shift 해제 · 타인 로그온 → 한 장도 안 나감 · 끊김 → 잠김 · UAC 1회로 켜기 · 끄기 · 일반 사용자가 저장소를 못 읽음 · 업데이트 정지 훅 — **실기(부록 D-9)**: 로그오프 화면 · 재부팅 직후 · 원격 로그온 · 세션 끝 잠금(`LockWorkStation`) · 꺼진 모니터(0.95.8 3/3) · 업데이트 정지 · 복귀 훅 통과. 0.95.6 한 잡 두 세션 → 3674a3a, 0.95.7 꺼진 모니터 `captureFailed` → dce06c1. ARSO · Ctrl+Alt+Del · net kill 뒤 Shift 해제 · 타인 로그온 · 일반 사용자 저장소 읽기 거부는 기록 없음(미실측) |
| **P6 임대 · GUI** | `remote_host_link.rs`: 락 밖 임대 · "시작 중" 상태 · 스냅숏 · 내리는 변경 전파 · 회수 대기열 쓰기 · `Status` 어긋남 · 기기별 스위치 · i18n · `Win32_System_Pipes` | 임대 응답 해석 순수 함수 · `cargo test --lib` · `user_facing_korean_lives_in_i18n_modules` · e2e 66 | 앱 켜기/끄기에 따라 쉼/받음 · 기기 삭제가 즉시 사본에서 빠짐 · 서비스 정지 중 삭제 → 다음 받기 전에 반영 · 키를 바꾸면 사본 삭제 — **실기(부록 D-9)**: 앱 켜기 → 서비스 쉼 · 앱 끄기 → 받음, GUI 재시작 3회에 사본 유지(0.95.8) 통과. 0.95.7 빈 키로 사본 삭제 → dce06c1. 기기 삭제 즉시 반영 · 서비스 정지 중 삭제 · 키를 바꾸면 사본 삭제는 미실측 |
| **P7 인계 · 자동 재접속** | 인계 대기 · `handover.json` · GUI 기동 · 세션 종료 통지 처리 · 뷰어 자동 재접속 정책(TS 순수 함수 — `hostHandover` · 같은 주소 · Busy 재시도) · 로그온 화면 · 넘겨받는 중 알림 UI · 인계 뒤 세션 없음 잠금(30초) | `tests/remote/check-remote-frontend.mjs`에 재접속 정책 · e2e 74에 "`hostHandover` → 자동 재접속, 그 밖 사유 → 버튼만"(로컬 테스트 릴레이 · 가짜 도우미) | 시나리오 (1)~(6) · 인계 공백 시간 · 인계 실패 → 잠김 · 서비스 강제 종료 뒤 재시작 → 잠김 — **실기(부록 D-9)**: 시나리오 (1) 통과(첫 키프레임 712ms · 인계 뒤 재접속 약 30초 — 목표 10초보다 길다), 인계 실패 → 120초 잠금 통과, (2) 재부팅 직후 통과. 서비스 강제 종료 뒤 재시작 → 잠김 · (3) ARSO · (5) RDP/FUS · (6) 다른 사용자는 미실측 |
| **P8 업데이트 마무리** | POSTINSTALL refresh · 다음 앱 시작 때의 DISABLED 복구 안내 | 훅 소스 단언 | 서비스가 켜진 VM에서 조용한 업데이트 · passive 업데이트 · 제거 · 설치 강제 실패 뒤 다음 앱 시작의 안내 — **실기(부록 D-9)**: 서비스가 켜진 VM에서 업데이트 설치의 정지 · 복귀 통과(0.95.8). 시작 알림(P8 구현 2026-12-10) · 설치 강제 실패 뒤 안내 · 제거는 미실측 |
| **P9 RDP · FUS** | §4.5 (5) · §9-Q12 결정 반영 | 세션 자리 판정 순수 함수(`only_a_disconnected_non_console_session_parks_the_lease`) · 서비스 판정(`a_released_lease_never_shows_another_users_console`) | 빠른 사용자 전환 · RDP(가능한 VM에서) — 구현 2026-12-10(§4.5 (5)), 실기 미실측 |
| **P10 문서** | 본 설계서 부록 D-9 · `DOCS/TROUBLESHOOTING.md`(로그온 화면에 안 붙음 → 서비스 상태 · `audit.log` · 이벤트 로그 · 방화벽 · 프록시) | — | — |

**macOS 단계(L) — Windows 단계 사이에 끼운다.** 공유 코드(P1~P3 · 상태 기계 · 임대 메시지 · 재접속)는 Windows 단계에서 한 번 만들고, L 단계는 OS별 몫만 한다.
L 단계의 자동 테스트는 이 개발기(Windows)의 `cargo test`로 도는 순수 모듈 몫이고, 나머지는 전부 **실기 필수(맥)** — 맥 장비가 생길 때까지 L 단계의 "됨"은
"코드 · 단위 테스트 끝, 실기 대기"로 적는다.

| 단계 | 끼우는 자리 | 내용 | 자동 테스트(맥 없이) | 실기 필수(맥) |
|---|---|---|---|---|
| **L0 맥 P0** | P0와 같은 때(장비가 생기면 맨 먼저) | 스파이크: ⓐ LoginWindow 에이전트가 로그인 창 세션에 root로 뜨는가 · 로그인 때 내려가는가 ⓑ 그 에이전트의 `CGDisplayCreateImage`가 로그인 창을 담는가(화면 기록 허용 전 · 후, macOS 14 · 15 · 최신) ⓒ 맨 실행 파일을 화면 기록 · 손쉬운 사용 목록에 넣을 수 있는가(안 되면 `.app` 껍데기) ⓓ root `CGEventPost`가 로그인 창 암호란에 닿는가 · 손쉬운 사용이 필요한가 ⓔ `State:/Users/ConsoleUser` 알림 순서 ⓕ root에서 사용자 세션을 잠그는 수단 ⓖ 백그라운드 항목 알림 · 끄기 동작 ⓗ Tauri가 `externalBin`을 어떤 식별자로 서명하는가(`codesign -dr-`) ⓘ `nobody` 프로세스끼리 `task_for_pid`가 막히는가 | — | ⓐ~ⓘ 전부. ⓑ 또는 ⓓ가 안 되면 기능 성립 불가 → 사용자 보고 |
| **L1 맥 순수 모듈** | P3 뒤 | plist 생성 · 고정 경로 · Translocation 거부 · 서명 요구 조건 문자열 · 저장소 검사 판정(모드 · 소유자 · 링크) · 상태 기계 맥 어댑터 | 위 전부 문자열 · 표 단언 | **구현(2026-12-10)** — core `logon_macos_launchd.rs`(고정 경로 · plist 둘 · 지정 요구 조건 · GUI 경로/Translocation 판정, 테스트 6) · core `logon_macos_store_check.rs`(테스트 2) · agent `logon_macos_console.rs`(`State:/Users/ConsoleUser` → 상태 기계 입력, 테스트 2). 어댑터는 콘솔 세션 번호를 고정값 하나로 둔다 — 로그인 때 세션 번호가 바뀌면 상태 기계가 인계 없이 끊으므로 미실측 번호에 기대지 않는다. `[미확인]` 값은 상수 옆 "L0 실기에서 확인" 주석. L0 · L2~L5 는 Mac 장비 필요 |
| **L2 맥 감독** | P4 뒤 | `--logon-service`의 맥 본체: `SCDynamicStore` 콘솔 사용자 · 임대 UDS(`getpeereid`) · net을 `nobody`로 내려 기동 · 소켓 잇기 · 감사 `os_log` · 앱 번들 사라짐 감지. 필요하면 CI에서 두 도우미를 고정 식별자로 재서명(L0 ⓗ 결과에 따라) | 임대 메시지 · 잇기의 상대 확인 판정(순수) · 인자 거절 | 데몬 수동 bootstrap → 로그아웃 · 로그인에 따라 net이 뜨고 내려감 · net uid −2 |
| **L3 맥 로그인 창 에이전트 + 켜기 · 끄기** | P5 뒤 | `--logon-window-agent`(감독에 붙기 · 캡쳐 자식 · 주입 · 정리 · 권한 없음 알림) · 승격 모드 `--gpv-remote-logon-access`(osascript · 주인 = GUI PID · 한 번 읽기 · 해시 대조 · 사본 서명 대조 · plist · `launchctl`) · `ElevatedProgram` 맥 변형 | `validate_arg` 통과 인자 모양 · 해시 대조 · 승격 모드 인자 거절 | 로그아웃 화면이 보이고 암호로 로그인 · 화면 기록 · 손쉬운 사용 허용 흐름 · 허용 없을 때 `permissionNeeded` · 끄기 뒤 파일 넷 · 데몬 없음 |
| **L4 맥 인계** | P7 뒤 | 콘솔 사용자 = 주인 → `hostHandover` · `launchctl asuser … open -b` · 120초 잠금 · 다른 사용자 → `consoleUserChanged` | 상태 기계 표(맥 어댑터) | 시나리오 (1)(4)(6)의 맥판 · 인계 공백 · 인계 실패 → 잠김 |
| **L5 맥 업데이트 · 제거** | P8 뒤 | 판 어긋남 안내 · `refresh`(bootout → 복사 · 대조 → bootstrap) · 앱 삭제 뒤 데몬이 받지 않음 · TROUBLESHOOTING 수동 제거 | 판 비교 · 안내 조건(순수) | Tauri 업데이트 뒤 옛 도우미가 돌며 안내가 뜸 · `refresh` 뒤 TCC 허용 유지 · 앱 삭제 뒤 데몬 정지 상태 |

검증 등급: P3 · P6 · P7은 공유 경로(net 런처 · `remote_host_link.rs` · 뷰어)라 저장소 지침의 "큰 것" — 그 단계 끝에 관련 스위트, 릴리스 전 전체 e2e와 prod 모드.
서비스 · SYSTEM 경로는 e2e가 못 보므로(dev 빌드는 서비스를 쓰지 않는다) VM 실기가 유일한 통과 판정이다.

**나중에 합칠 수 있는 것**: D-6의 예약 작업 런처를 서비스 요청으로 바꾸기 · 무인 PIN(M2)에서 이 서비스를 원안의 SYSTEM 런처 자리로. 지금은 하지 않는다 — §9-Q10.

---

## 9. 열린 질문(사용자 결정 필요)

| # | 질문 | 선택지 | 이 문서의 기본값 |
|---|---|---|---|
| Q1 | 로그오프 상태의 신원 | 사용자 호스트 키를 복사해 **같은 주소** / 새 키로 따로(재페어링) | 복사(UAC + 목록 확인) |
| Q2 | 대상 기기 | 기기별 명시 켜기 / "승인 없이 바로 접속" 기기 전부 | **기기별 명시 켜기**(개정 — 검토 M5) |
| Q3 | 원격 로그온 직후 사용자 앱을 어떻게 띄우나 | 서비스가 **그때만** 사용자 세션에 앱을 띄움 / 켤 때 로그온 자동 시작을 등록 / 띄우지 않음(인계 실패 → 잠금) | 서비스가 그때만 띄움 |
| Q4 | 로그오프 중 절전 | 막지 않음 / 로그온 접속이 켜져 있으면 막음(`PowerSetRequest`) | 막지 않음 — 잠들면 못 붙는다고 설정 줄에 적는다 |
| Q5 | 주인이 로그온해 있지만 앱 없이 잠긴 세션(ARSO 포함) | 받음 / 받지 않음 | **받음**(개정 — 검토 9: 업데이트 재부팅이 가장 흔한 경우) |
| Q6 | 원격이 **다른 계정**으로 로그온하면 | 끊고 잠금 / 그 계정이 같은 기기를 등록해 두었으면 이어 줌 | 끊고 잠금 |
| Q7 | Server 내장 Administrator(UAC 없음)처럼 로그온 뒤 사용자 net이 못 뜨는 경우 | 120초 뒤 끊고 잠금 / 서비스가 계속 받음 | 끊고 잠금(사용자 net의 승격 거부 원칙을 서비스로 우회하지 않는다) |
| Q8 | macOS · Linux를 이번 범위에서 미루는 것 | 수용 / macOS를 같이(장비 필요) / Linux도 "자동 로그인 + 잠금"을 같이 | **결정됨(2026-12-09): macOS 로그인 창도 이번 범위**(§7.1 · L 단계, 실기 필수(맥)). Linux는 그대로(불가 + 대안) |
| Q9 | 무서명 빌드에서 SYSTEM 서비스를 내보내는 것(본 설계서 §13-Q3) | 수용 / 서명 확보 뒤에만 / 이 기능 보류 | **결정됨(2026-12-09): 무서명 그대로 진행** — 켤 때만 등록 · VM에서 Defender 반응 확인 · 막히면 안내 문구(§6) |
| (참고) | 본 설계서 D-7 보안 검토 1(b) — 표준 사용자 세션의 계정 간 경로 | 그대로 둠 / 막음 | **결정됨(2026-12-09): 그대로 둔다**(§6) |
| Q10 | D-6 예약 작업을 이 서비스로 합치기 | 이번에 / 나중에(M2) / 안 함 | 나중에 |
| Q11 | 인계 대기 기한 | 120초 / 다른 값 | 120초 — P0 11 · P7에서 재고 다시 정한다. **2026-12-11**: 인계 대기(서비스가 사용자 앱의 임대를 기다리는 기한)는 120초 그대로, 인계 성공 뒤 GUI 의 "세션 없으면 잠금"(`lockIfNoSessionWithinMs`)만 20초로 가른다(→ 30초, 아래) — 그 시계는 사용자 net 이 뜬 뒤에 시작해 남은 것은 뷰어 재시도뿐이고(실측 인계 공백 VM 3.5~5.5초 · 실물 PC 약 4초), 120초면 뷰어가 인계 중에 사라졌을 때 풀린 데스크톱이 2분 남는다(`LOGON_HANDOVER_RECONNECT_LOCK_MS`). VM 실기(2026-12-11)에서 net 이 뜬 뒤 세션이 서기까지 4.2 · 11.3 · 10.6초 — 20초는 재시도 한 번의 여유가 없어 30초로 |
| Q12 | 주인 GUI가 **콘솔이 아닌 세션**(빠른 사용자 전환으로 끊긴 세션 · RDP)에 있을 때 임대 | 끊긴 세션이면 놓음 · 활성 RDP면 쥠 / 콘솔이 아니면 늘 놓음 / 늘 쥠(지금 동작) | 끊긴 세션이면 놓음 · 활성 RDP면 쥠 — 끊긴 세션의 net은 빈 화면만 보내므로 콘솔 로그온 화면을 서비스가 받는 편이 낫다. **2026-12-10 결정: 추천안**(사용자 확인 전 기본값 — P9 구현, 동작은 §4.5 (5)) |
| Q13 | 로그온 화면 상한 | 기기당 시간당 6세션 · 사용자 데스크톱에 못 닿은 채 15분이면 끝 / 다른 값 / 없음 | 6 · 15분 |
| Q14 | `consoleUserChanged`(다른 계정 로그온 · 콘솔 세션 바뀜)로 끝날 때 잠글까 | 풀린 사용자 세션이 있으면 잠금 / 잠그지 않음(검토 I6 제안) | 잠금 — 원격이 그 계정 암호로 로그온했을 수 있다. 앞에 사람이 있었다면 암호를 한 번 더 치는 것이 대가 |

---

## 10. 미실측 목록(실기에서 채운다)

§8.1 가운데 남은 것(P0 9 같은 호스트 키 · P0 10 빠른 시작 · P0 12의 `TOKEN_IMPERSONATE`) + 인계 공백(목표 10초) · 로그온 화면 상한의 실제 사용감 · LocalService 프로세스의 방화벽 · 프록시 동작(홀펀칭 · 릴레이 폴백) · GPU 가 있는 PC의 캡쳐
경로(VM에 GPU 없음) · Windows 10 · 11 각각 · **Server 전부**(VM 없음) · 백신(V3 · Defender)이 무서명 서비스를 막는가 · Tauri/tao의 세션 종료 통지.

**macOS(장비 없음 — 전부 L0 · L2~L5 실기)**: LoginWindow 에이전트의 기동 · 로그인 때 종료 · 로그인 창에서 `CGDisplayCreateImage`가 실제 화면을 담는가(macOS 14 · 15 ·
최신 각각) · 화면 기록 허용이 launchd가 띄운 root 도우미 · 로그인 창 컨텍스트에 적용되는가 · 맨 실행 파일을 허용 목록에 넣을 수 있는가 · macOS 15 주기적 재확인이
로그인 창 캡쳐를 막는가 · root `CGEventPost`의 손쉬운 사용 필요 여부 · 로그인 창 암호란(보안 입력)이 합성 이벤트를 받는가 · `State:/Users/ConsoleUser` 알림 순서 ·
root에서 사용자 세션을 잠그는 수단 · 백그라운드 항목 알림의 표시 이름 · 끄기 · Tauri `externalBin`의 서명 식별자 · 갱신 뒤 TCC 허용 유지 · `nobody` 프로세스 간
`task_for_pid` · `SMAppService`가 자체 서명에서 되는가(쓰지 않지만 대안 판단용) · 맥의 잠금 화면이 LoginWindow 세션이 아님(§1.3).

---

## 11. 검토 반영 표(개정 1, 2026-12-09)

독립 검토 두 건(보안 · Windows 구현)의 지적. "확인"은 이 저장소 코드에서 다시 본 근거다.

| 항목 | 확인 | 반영 방식 | 남은 P0 확인 |
|---|---|---|---|
| C1 LocalService 토큰 특권 → Potato로 SYSTEM | 근거 동의(설계 단계 사항) | `CreateRestrictedToken(DISABLE_MAX_PRIVILEGE)` + 무결성 High로 낮춤 + 프로세스 · 스레드 SD `O:SYD:P(A;;GA;;;SY)`(소유자까지 SYSTEM — P0 2)를 기본, 두 번째 서비스(가상 계정 · RESTRICTED)를 대안으로 — 기본을 제한 토큰 자식으로 고른 이유는 §4.1 끝 | 1 · 2(특권 = SeChangeNotify 하나) |
| C2 ProgramData 선점 · 리파스 · 키 디스크 기록 | 표준 사용자가 ProgramData 아래 폴더를 만들 수 있음 동의 · `%ProgramData%\Gitpervisor` 미사용 확인(grep) | 부모 · 저장소 명시 SD + `OW` · 미리 있으면 검사 후 옮기고 재생성 · 서비스가 매번 검사 · `OPEN_REPARSE_POINT` · 크기 상한 · **키 · 기기는 stdin 시작 프레임, 감사는 stdout** · `run\` 폐기 | — (로그온 SID 관문 사라짐) |
| I1 net 시작 승격 검사가 SYSTEM 도우미에 걸림 | `net/src/lib.rs:run_remote_net` → `host_start_refusal(ask_agent_whether_token_is_elevated)` 확인 | 로그온 모드에는 `--agent-exe` · 직접 런처가 없음 → 검사 경로 자체가 없음, 인자 조합 거절 테스트 | — |
| I2 net `forbid(unsafe_code)` → 파이프 서버 불가 | `remote/net/src/lib.rs:8` 확인 | 서비스가 서버 · net은 tokio 클라이언트 · `GetNamedPipeClientProcessId` 확인 · 서버 쪽 핸들을 도우미 stdio로 → `pipe_server_is_this_agent(…, Some(0))` 그대로 | — |
| I3 런처가 동기 · `child: None`이면 종료 대기 없음 | `host_agent_link.rs:46` · `host_session.rs`의 `(ctx.agent_launcher)()` 확인 | 런처를 future로(P3) · 도우미 종료 판단은 서비스 | — |
| I4 콘솔 세션 도우미는 세션 0 잡에 못 넣음 | P0 3(빈 잡)에서는 넣어졌지만 **VM 첫 실기에서 맞았다** — net(세션 0)이 든 잡에는 오류 5. 한 잡 = 한 세션 | 도우미는 도우미마다 따로 만든 `KILL_ON_JOB_CLOSE` 잡에 넣고 서비스가 쥔다 · 정상 끝은 그대로 서비스가 핸들 보유 · EOF 정리 후 기다렸다 종료 · 잔재 정리는 방어용 · 업데이트 정지가 도우미 · 손자 종료를 기다림 | 3 |
| I5 데스크톱 따라 캡쳐 재기동은 중계에만 | `capture_supervisor.rs`가 `start_capture_child_through_relay`로만 데스크톱을 고름 확인 | "SYSTEM 직접" 경로 추가(`create_suspended_relay_capture_child` · `relay_capture_desktop_path` 재사용, `desktop_is_elsewhere` 거짓) | 5 |
| I6 세션 가드는 이유 무관 잠금 | `session_guard.rs:394` 확인 | 인계 성공(`hostHandover` + 서비스의 인계됨 신호)만 잠금 제외 + 테스트. **`consoleUserChanged`는 잠금 유지 — 동의하지 않음**, 이유 §4.5 · Q14 | 8 |
| I7 PREINSTALL에서 옛 exe에 새 인자 | `installer-hooks.nsh`의 PREINSTALL이 파일 교체 전임 확인 | 레지스트리 존재 확인 + `$SYSDIR\sc.exe` + 상태 폴링 | — |
| I8 강제 종료가 크래시로 잡혀 실패 동작이 옛 exe 재시작 | 동의 | 정지 전 시작 유형 DISABLED · 실패 동작 끔, POSTINSTALL refresh와 다음 앱 시작 때 되돌림 | — |
| H1 + 14 Winlogon 한정 | D-7 실측(LockApp은 Default) 확인 | 기본 데스크톱은 서비스의 주인 확인 이벤트 뒤에만 · 그 전 영상 보류 · 입력 버림 · "넘겨받는 중" 알림 | 7 |
| H2 인계 실패 · 끊김 · 크래시에 풀린 콘솔 | 기존 `NetToAgentMessage::LockOnEnd` 확인 | 잠금 규칙 표 · `Granted{lockOnSessionEnd, lockIfNoSessionWithinMs}` · GUI 30초 잠금 · `handover.json` 복구 | 8 |
| H3 회수 · 키 교체 전파 | 동의 | 매 `Acquire` 스냅숏 교집합 · `endpointId` 다르면 끄고 사본 삭제 · 회수 대기열(추가만 · 회수 형식만) · 자동 재접속은 `hostHandover` + 같은 주소만 | — |
| 9 ARSO | 앱 자동 시작 등록 없음 확인(grep) | Q5 기본 → 받음 · 상태 기계 둘째 줄 | 11 |
| 11 `lpDesktop` NULL → 0xC0000142 | 동의(추론) — P0 2에서는 NULL도 떴다(재현 안 됨) | `""`(문서화된 쪽) | 2 |
| 12 임대 대기가 `HOST_NET_LINK` 락 안 | `host_net_request_over_link`가 락 안에서 링크를 다룸 확인 · 메인 `windows-sys`에 `Win32_System_Pipes` 없음 확인 | 락 밖 · "시작 중" · 서비스 8초 < GUI 15초 · 핸들은 `HostNetLink` · 피처 추가 | — |
| 13/M1 OTS 승격 주인 혼동 · TOCTOU | `lib.rs:run`의 등록기 깃발이 builder 앞임 확인 | 주인 = GUI PID 토큰 · `SHGetKnownFolderPath(토큰)` · 환경 변수 금지 · 한 번 읽기 · 깃발은 builder 앞 | 12 |
| 15/M2 기본 서비스 SD의 IU · SU `CR` | 동의 | `SetServiceObjectSecurity`로 제거 · 개정 전 서술 정정 | 12 |
| M3 임대 파이프 | 동의 | 첫 인스턴스 · 원격 거부 · 생성 실패면 받지 않음 | — |
| M4 로그온 화면 공격면 | 동의 | 사실대로 §6 · 기기당 상한 · 정책 안내 | — |
| M5 Q2 | 동의 | 기기별 `logonAccess` | — |
| M6 감사 출처 | 동의 | 서비스 관찰은 서비스가 · net 감사는 stdio · 이벤트 로그 | — |
| 16 core 이동 | `HostConfigFile`이 `net/src/host_peers.rs`에 있음 확인 | P1 이동 커밋 | — |
| 17 정책 분기 불필요 | `host.rs:on_hello` — `gui_attached`면 `auto_approve && allow_control` → `AutoGranted` 확인 | 정책 분기 삭제 · 서비스가 net 메시지 계속 읽기 | — |
| 18 A3은 뷰어 키 | 본 설계서 §4.2 원문 확인("같은 호스트 키의 호스트 2개는 재지 않았다") | 서술 정정 | 9 |
| 19 로그오프 때 Bye 없음 · 인계 중 Busy | 동의 | 세션 종료 통지에서 정상 종료 · 뷰어 Busy 재시도 | (구현 확인: tao 통지) |
| 20 FUS · RDP 주인 | 동의 | Q12 | — |
| 21 잔재 정리 | 동의 | 서비스 시작 때 | — |
| 22 서비스 제어 · 알림 | 동의 | `ACCEPT_SESSIONCHANGE · STOP · PRESHUTDOWN` · 알림 전부 계기 · 시작 직후 판정 · `STOP_PENDING` 힌트 · LogonUI 준비 전 재시도 | 4 |
| 23 빠른 시작 | 동의 | P0 | 10 |
| 24 프록시 · 옛 방화벽 규칙 | 동의 | §6 남는 위험 | — |
| L1 SAS 정책 잔류 | `input_relay_windows.rs` SAS 경로 확인 | 원래 값 기록 · 서비스 시작 때 되돌림 | — |
| L2 도우미 기동 횟수 | 동의 | 분당 6회 | — |
| L3 OWNER RIGHTS | 동의 | 저장소 SD에 `OW` | — |
| L5 방화벽 규칙 | 동의 | 추가하지 않음 명시 | — |
| L6 RDP 혼란 | 동의 | §4.5 (5) · Q12 | — |
| 계획(P0 12항목 · VM 조건 · 단계 재배치) | — | §8.1 표 · 확장 세션 끄기 · GPU 없음 · 정지 · 제거 훅을 P5로 · RDP/FUS를 P9로 · 빠진 단계(이동 · 직접 캡쳐 · 잠금 예외 · 검사 경로 없음 · 런처 비동기 · net 메시지 읽기) 편입 | §8.1 전부 |

**동의하지 않은 것**: I6의 `consoleUserChanged` 잠금 제외 하나(이유 §4.5, 사용자 결정 Q14). C1은 검토가 두 길을 제시했고 이 문서는 제한 토큰 자식을 기본으로
골랐다(P0 1 · 2에서 실패하면 두 번째 서비스) — 반대가 아니라 선택이다.

---

## 부록 D-9 로그온 화면 원격 접속 — 구현에서 설계와 다르게 정한 것과 VM 실기(2026-12-10)

본 설계서 부록 D(D-1 ~ D-8)의 이어짐이다. 본 설계서 끝(D-8)에 다른 세션의 편집이 걸려 있어 이 문서에 둔다 — 그 편집이 커밋되면 본 설계서
부록 D 로 옮긴다. 커밋 `ac26c9f`(P4a) ~ `dce06c1`, P8 · P9 는 2026-12-10 작업분. VM 은 Hyper-V Windows(GPU 없음).

| 설계서 | 구현 | 이유 · 근거 |
|---|---|---|
| §3.2 `audit.log` · `revoke-queue\` = "상속 + 주인 줄" | SY · BA 를 명시한 DACL(§3.2 표). 이미 켠 PC 는 검사가 "SY 에 서비스가 하는 일의 권한 없음"을 거절로 보고 [다시 맞추기]가 옆으로 옮겨 새로 만든다 | `CreateDirectoryW` · `CreateFileW` 에 준 DACL 은 부모 상속 ACE 가 붙지 않아 주인 줄만 남았다 → 서비스가 대기열을 못 열어 `storeRejected`(0.95.6 실기, 3674a3a) |
| §4.1 도우미를 net 의 잡에 | 도우미마다 따로 만든 `KILL_ON_JOB_CLOSE` 잡(한 잡 = 한 세션) | 세션 0 의 net 이 든 잡에 콘솔 세션 도우미를 넣으면 오류 5(0.95.6 실기, 3674a3a — P0 3 은 빈 잡이라 통과했었다) |
| §3.3 2 `Acquire.endpointId` | 모르면 빈 값이 아니라 **없음**을 보낸다(`logon_acquire_endpoint_id` — 호스트 net 이 알려 준 값 → 사본의 값 → 없음) | 0.95.7 서비스가 빈 값을 "키가 바뀜"으로 읽어 사본을 지웠다(dce06c1) |
| §4.2 직접 SYSTEM 캡쳐 | 첫 프레임 없이 끝난 캡쳐를 인코더 실패로 세기 전에 화면을 한 번 깨우고 같은 후보로 다시 띄운다(`--logon-child` 만, 요청마다 한 번) | 꺼진 모니터에서 `captureFailed` 세 번(0.95.7, dce06c1) |
| §5.2 POSTINSTALL `--gpv-remote-logon-service refresh` | `$SYSDIR\sc.exe` 로 시작 유형 · 실패 동작 되돌림 + `sc start`, 사본은 다시 쓰지 않는다 · DISABLED 로 남으면 설정 줄 + 앱 시작 알림 | §5.2 끝 "구현(P8)과 위 표의 차이" |
| §5.2 "GUI 는 `Status` 의 판이 다르면 로그" | 임대 파이프 첫 프레임의 판 대조로 갈음 — 다르면 임대 `failed` + 로그 | 이미 같은 판끼리만 열린다(local_frame 규칙) |
| §9-Q12 열린 질문 | 끊긴 세션이면 놓음 · 활성 RDP 면 쥠(사용자 확인 전 기본값) — 3초 폴링 | §4.5 (5) "2026-12-10 결정" |

**VM 실기 결과**

| 판 | 결과 |
|---|---|
| 0.95.6 | 저장소 DACL 에 SY 없음(`storeRejected`) · 한 잡에 두 세션(오류 5) → 3674a3a |
| 0.95.7 | 핵심 흐름 통과 — 로그오프 화면 접속 · 첫 키프레임 712ms · 원격 로그온 → 인계 → 뷰어 자동 재접속(약 30초) · 인계 실패 → 120초 뒤 잠금 · 세션 끝 `LockWorkStation` · 재부팅 뒤 서비스 5초. 결함: 빈 키로 사본 삭제 · 꺼진 모니터 `captureFailed` → dce06c1 |
| 0.95.8 | 전부 통과 — GUI 재시작 3회 사본 유지 · 꺼진 모니터 3/3 화면 · `busy` 로그 · 업데이트 설치 훅의 정지 · 복귀 |
| 0.95.9 | 결함(보안): 끊긴 주인 세션으로 원격 로그온 → 콘솔 4 → None → 3 에서 잠기지 않은 주인 데스크톱이 남음 → "콘솔 모름" 상태 · 번호 바뀜의 주인 예외 · 먼저 온 임대 요청도 인계(§4.3 · §4.5 (5)) |
| 0.95.10 | 위 수정 FAIL 3/3 — 다시 붙은 세션이 잠깐 "주인 · 잠김"으로 보여 주인 예외(풀림만)를 지나쳤다. 잠기지 않은 채 남지는 않았지만(인계 실패 → 세션 끊기) 인계가 안 됐다 → 예외를 잠김까지 넓힘. 다른 계정 원격 로그온 → 끊고 잠금 PASS(데스크톱 0장), 로그오프 상태 원격 로그온 회귀 PASS |
| 0.95.11 | 잠김 순간 수정(A′) 확인 — 3/3 `{6, ownerLocked} → {6, ownerUnlocked}` → 인계 대기. 결함: 도우미가 사라지는 옛 로그온 화면 세션(9)과 함께 인계 대기 0.3~0.4초 뒤 끝나 net 이 `captureFailed`로 끝냄 → 뷰어 재접속 없음 · 서비스는 인계 실패로 `WTSDisconnectSession`(3/3). 같은 번호의 원격 로그온은 도우미가 같은 세션에 남아 통과 → 뷰어를 넘긴 인계 대기 · net 의 도우미 소멸 유예 2초(§4.5 (5) 끝) |
| 0.95.12 | 끊긴 주인 세션 복귀 3/3 PASS — 도우미가 옛 세션(7)에 있어 서비스가 곧바로 hostHandover 로 넘김 → GUI 임대 lockOnSessionEnd:true → handoverSucceeded, 넘김 → 데스크톱 약 5초. 세션 끝 잠금 · 넘김 직후 뷰어 종료 → 120초 GUI 잠금 PASS. 회귀: 로그오프 상태 원격 로그온 PASS, 인계 대기 1초 만에 뷰어 종료 → 0.38초 뒤 잠금 PASS(이 경로는 audit 에 handoverFailed 가 남지 않았다 — 세션 끝 잠금이 먼저 일어나 서비스가 Receiving 으로 간다 → 판정이 인계 대기를 떠날 때마다 결과를 낸다(`LogonServiceDecision.handover_outcome`), VM 재확인 전) |
| 0.95.13 | 인계 결과 감사 · 원격 로그온 표시 30초 · GPU 없는 어댑터의 h264_mf 건너뛰기. PASS: 원격이 Enter 54ms 뒤 뷰어를 닫아도 잠금(로그오프 화면 · 끊긴 세션 복귀 둘 다 — 로그오프 화면 쪽은 Windows 가 막 로그온한 세션을 끊긴 지 0.23초 만에 로그오프), 원격이 떠나고 67초 뒤 콘솔 로그온은 잠기지 않음, 첫 키프레임 795~889ms(0.95.12 1.7~1.8초 — 깨우기 재시도 없음), 회귀 셋. FAIL 둘: 인계 공백 3.5~13.2초(다이얼 하나 안의 PTO 백오프), 인계 대기 중 정상 끊기가 handoverSucceeded 로 남음(net 의 세션 끝 알림이 정리 뒤) → 0.95.14 |
| 0.95.14 | 인계 재접속 2초 재다이얼 · 세션 끝 이른 알림. 인계 공백 7회 3.5~5.5초(redial 1~2번 뒤 quic 2.4~4.5초, 0.95.13 12.2초), 회차마다 handoverSucceeded 한 번. 인계 대기 중 정상 끊기 3/3 잠김 + handoverFailed 한 번(succeeded 없음). 일반 접속 · [다시 접속] 은 redial 없이 첫 키프레임 약 1.5초. 재부팅 직후 첫 암호 10자 그대로(0.95.13 의 첫 입력 실패는 무재현 · 원인 미확인). 참고: 로그온 직후 캡처가 멈춘 순간(exit 22) 뷰어 툴바에 끊기 버튼이 없던 적 한 번(미확인), 인계 실패 뒤 서비스가 consoleLocked 를 한 번 더 남김(도우미가 이미 잠금 · 무해) |
| 0.95.14 (2) | 다른 사용자(표준 계정 gpv2) 3/3 PASS — 로그오프 상태 원격 로그온 · 주인 세션이 끊긴 채 원격 로그온 · 원격이 보는 중 콘솔에서 로그온: otherUserUnlocked 판정 0.06~0.15초 뒤 잠금 요청, 0.5~0.74초 뒤 net 끝(consoleUserChanged, locked=true), 뷰어의 마지막 영상은 Welcome · 암호 칸(데스크톱 0장), 자동 재접속 없음. 콘솔에서 로컬로 로그온한 다른 사용자도 곧바로 잠긴다(서비스는 입력 출처를 가리지 않는다 — §4.5 (6) 그대로). 다른 사용자 풀림 + 주인 임대 겹침은 미실측(코드상 다른 사용자 분기가 먼저). 빠른 시작은 미실측(VM 펌웨어가 최대 절전 미지원). Defender(실시간 · 동작 감시 · 변조 방지 · 클라우드 켜짐, 제외 없음): 무서명 서비스 등록 · 실행 · 접속 수십 회 동안 탐지 · 차단 이벤트 0건 — 다운로드 표시(MOTW) 없는 복사라 SmartScreen 은 재현 안 됨 |
| 0.95.14 (Server 2022) | 첫 Windows Server 실기(Desktop Experience, build 20348, 원격 PC gpv-srv2022 · 뷰어 Win10). **FAIL: 로그온 화면의 [Ctrl+Alt+Del]**(`--input-relay-sas could not be started in session 0: Access is denied` — 잡 안 도우미가 세션 0 자식을 못 띄움 → 3f61344 서비스가 SendSAS 직접, VM 재확인 전). Server 는 로그온 전 Ctrl+Alt+Del 요구가 기본이라 기본 설정에서는 원격이 로그온 화면을 못 지나갔다. 정책만 끄고(DisableCAD=1, 끝에 되돌림) 잰 나머지 PASS: 실제 경로 페어링 · 로그온 화면 접속 허용(UAC · 확인 창), 로그오프 상태 접속(첫 키프레임 731ms), 원격 로그온 → 인계(Bye → 첫 키프레임 6.39초, relayed rtt 731ms), 세션 끝 잠금 2회, 재부팅 직후(서비스 부팅 뒤 약 5초), 끊긴 주인 세션 복귀(5.77초), UAC 동의 창 · 관리자 PowerShell 조작(승격 확인), 인계 대기 중 끊기 → handoverFailed, 다른 계정(내장 Administrator) 로그온 → 끊고 잠금. 덤: 없던 SoftwareSASGeneration 되돌리기가 OS error 2 로 실패 기록(5b75729). Server 차이: WebView2 가 기본으로 없어 설치 파일이 받아 깖(인터넷 필요), 내장 Administrator 는 UAC 없음(이 계정이 앱 주인인 경우는 미실측), RDP 꺼짐, 로그온 직후 Server Manager 자동 실행, Defender 무반응 |
| 0.95.15 (Server 2022) | 정책 기본값(Ctrl+Alt+Del 요구) 그대로 PASS: 로그온 화면 [Ctrl+Alt+Del] 4/4(도우미 청함 → 서비스 SendSAS, 0.01초 안에 자격 증명 화면) → 원격 암호 → 인계 3회(Bye → 첫 키프레임 4.24 · 5.58 · 5.36초), 1초 안 두 번째 청함은 걸러짐, SoftwareSASGeneration 은 매번 없음으로 되돌아오고 옛 sas-policy.json 은 새 판 첫 시작에 지워짐. 잠금 화면 · 사용자 세션의 [Ctrl+Alt+Del] 은 GUI 가 임대를 쥔 사용자 세션 중계 경로로 PASS(회귀 없음). 뷰어: 인계 재접속을 기다리는 사이 툴바 [끊기]가 남고 누르면 재접속을 멈춘다(끝 카드 stopped, 새 connect 없음) → 원격 PC 는 GUI 120초 규칙으로 잠김(그 120초 동안은 풀린 채 — 설계 규칙). 업데이트 설치는 서비스를 멈추고 새 판으로 다시 띄웠다 |
| 0.96.4 | 로그오프 때 앱이 net 보다 먼저 종료 차례를 받아 Bye 를 보낸다(§4.5 (1) 1). 임대 없는 로그아웃 → 뷰어가 같은 초에 `hostShutdown`. 임대를 쥔 로그아웃 3회: 뷰어가 같은 초에 `hostHandover`, 로그온 화면 첫 영상 9.3초 · (멈춤) · 6.0초 — 한 회는 다시 건 접속이 끝나는 옛 세션에 붙었다가 `consoleUserChanged`로 멈췄다 → 번호 바뀜 사유 수정(§4.3). 앱만 끄기는 전과 같이 `hostShutdown`. 다시 시작 1회: 멈추는 서비스에 닿아 `unknownToHost`로 멈춤 → 뷰어의 따라가기 수정(§4.5 (1) 3) |
| 0.96.5 | 번호 바뀜 사유 수정 확인 — 로그오프 6회 모두 스스로 로그온 화면까지 왔다(`consoleUserChanged` 0건), 로그인 뒤 인계 6/6(Bye → 사용자 세션 3 ~ 5초). 보통 로그오프 4회: 로그오프 → 로그온 화면 첫 영상 4.6 · 5.3 · 5.3 · 6.3초. 종료에 5초 걸리는 앱을 띄운 2회: 옛 세션에 붙었다가 `hostHandover`로 넘어와 10.8 · 10.9초 — **목표 10초 미달**(새 로그온 화면 세션이 서기까지 7.8 · 7.9초, 옛 세션에 머문 3.3 · 3.0초, 다시 걸어 첫 영상까지 3.3초). 다시 시작(자동 로그온 끔) 1회: 23.5초 뒤 스스로 로그온 화면(서비스는 14초 뒤 다시 섰고 나머지는 뷰어의 한 시도가 20초 기한까지 버틴 시간). 뷰어의 `unknownToHost` 따라가기는 이 회차 뒤에 넣어 실기로는 재지 못했다 |
| 0.96.6 | 느린 로그오프(앱 다섯 · WM_ENDSESSION 5초) 2/2 FAIL: 뷰어가 끝나는 옛 세션(1)에 붙은 뒤 도우미가 로그오프 +6.0 · +7.1초에 그 세션과 함께 걷히고, 콘솔 번호 바뀜이 그 5.66 · 5.57초 뒤였다(0.96.5 는 1.18 · 0.76초). net 의 도우미 소멸 유예 2초가 먼저 끝나 `captureFailed`, 뷰어 멈춤. 회귀 아님(끝 사유 길 무변경) → 유예를 늘림 · 목록 전 소멸 · 첫 캡쳐 시작 실패에도 같은 유예 · 기다리는 중 뷰어가 떠나면 곧바로 끝 · 서비스 로그에 도우미 종료 코드 |
| 0.96.7 | 유예 10초로 다시(2026-12-25). 느린 로그오프 3/3 이 손대지 않고 도착 — 10.9 · 11.4 · 18.2초, 셋 다 옛 세션에 한 번 붙었다 `hostHandover` 로 넘어옴. net 이 기다린 시간은 1.1 · 1.1 · **8.9초**(10초 기한에 1.1초 남음) → 유예를 30초로 올렸다(올린 값은 실기로 다시 재지 않았다 — 기한만 다르다). 도우미 종료 코드: 로그오프로 걷힐 때 `0x40010004` · 강제 종료 `0xffffffff` · 인계로 끝날 때 `0`. 보통 로그오프 2/2(5.7 · 6.1초). 도우미 강제 종료 흉내는 10.0초 뒤 `captureFailed` · 다시 걸기 없음 · 감사 사유 같음. **다시 시작 2회 중 1회는 멈춤**: 뷰어가 끝나는 서비스 세션에 붙어 있다가 서비스가 멈출 때 `Bye hostShutdown` 을 받고 다시 걸지 않았다(다른 1회는 연결이 먼저 끊겨 `connectionLost` 로 따라가 15.7초에 도착 — 0.96.6 의 3/3 도 그 길이었다). 이번 수정과 무관한 원래 있던 경합이고 고치지 않았다 |
| 0.96.8 | 다시 시작 따라가기(2026-12-28, 뷰어 수정 — §4.5 (2)). **로그온 화면 세션에서 다시 시작 4/4** 가 손대지 않고 돌아왔다: 네 번 모두 뷰어가 `bye:hostShutdown` 을 받고 다시 걸어 다시 시작 명령 → 새 로그온 화면 첫 영상 27 · 17 · 31 · 11초(서비스 정지 → 재기동 22.6 · 11.7 · 25.5 · 6.6초, 재기동 뒤 2.6 ~ 3.3초에 붙음). **사용자 세션(임대 쥠)에서 다시 시작 3/3**: 25 · 57 · 11초 — 둘째 회차가 0.96.7 의 경합 그대로였다(`hostHandover` → 12초 뒤 끝나는 서비스 세션에 붙음 → 16초 뒤 `hostShutdown` → 다시 걸어 도착). 첫째는 다시 걸기가 옛 세션을 비껴가 `connectionLost` 로, 셋째는 곧바로 새 세션에 붙었다. 전원 끄기 1회: 6번 다시 걸고 약 2분 뒤 "2분 안에 다시 켜지지 않았습니다" · [다시 접속] 버튼, VM 을 켠 뒤 버튼으로 붙음. 회귀 1회: 사용자 세션에서 앱만 끄면 `bye:hostShutdown` 에 다시 걸지 않고 버튼만 나온다 |
| 0.96.9 | 끝나는 콘솔에서 도우미 쥐기(2026-12-28 — §4.3). 호스트 PC 의 메모리가 모자라 VM 을 수신 4GB · 뷰어 3GB 로 낮춰 쟀다(앞 회차들은 6GB). **느린 로그오프(앱 다섯 · WM_ENDSESSION 5초) 3/3**: 세 번 모두 서비스가 `session N is ending` 을 적고 뷰어의 도우미 요청을 쥐었다가(4.3 · 2.6 · 3.3초) 콘솔이 새 번호가 된 그 판정에서 띄웠다 — 새 콘솔 판정 → 첫 영상 0.42 · 0.29 · 0.37초(0.96.7 은 3.0 · 3.3초), 끝나는 세션에 뜬 도우미 0 · 서비스 net 의 `hostHandover` 0 · net 다시 띄우기 0, 로그오프 → 첫 영상 8.4 · 6.7 · 7.4초(0.96.7 10.9 · 11.4 · 18.2초). 뷰어 화면 표본에 승인 대기 안내 0 — 쥐는 동안 잡힌 표본은 따라가는 중 카드였다(한 회는 표본이 그 구간에 걸리지 않았다). **보통 로그오프 2회**: 6.18초(쥐기 1.5초, 새 콘솔 → 첫 영상 0.37초)와 **7.22초 — 기준 6.5초 미달**. 미달 회차는 로그온 화면 접근을 켠 뒤의 첫 임대(`lockOnSessionEnd:false`)여서 서비스가 끝나는 세션의 사용자가 사라진 뒤에야 받기를 시작했고, 0.15초 뒤 콘솔이 넘어가 net 을 다시 띄우는 사이 뷰어의 첫 다이얼이 빗나갔다(새 콘솔 → 첫 영상 2.78초 — 옛 길 그대로). 두 회차 모두 로그오프 → 새 콘솔이 4.4 · 5.8초로 0.96.7(2.4 · 3.1초)보다 길었다 — 낮춘 메모리 탓인지 가르지 못한다. 시간 기준은 `[미확인 — 6GB 에서 다시 잰다]`. 로그인 뒤 인계 6/6. **사용자 세션(임대 쥠)에서 다시 시작 1회**: 79초에 스스로 돌아왔다 — 쥔 요청이 상한 60초까지 기다린 뒤 끝나는 세션에 떠 5초 보이다 `hostShutdown`, 뷰어가 다시 걸어 서비스 재기동 3.4초 뒤 첫 영상(다시 시작 명령 → 서비스 정지 68초, 정지 → 재기동 8초). 앱만 끄기 1회: `bye:hostShutdown` · 버튼(회귀 없음). 감사에 `agentLaunchFailed` · `handoverFailed` 0. 재지 못한 것: 세션 끝 잠금이 없는 임대에서의 느린 로그오프, 6GB VM 에서의 시간 |
| 0.96.9a | 주인 · 풀림인 끝나는 콘솔(직접 로그온한 세션의 로그오프 — 2026-12-29, §4.3). 0.96.9 설치 파일에 수신 VM 의 도우미 exe(서비스)만 새 빌드로 바꿔 쟀다 — 0.96.9 를 구운 커밋 위에 서비스 파일 셋만 얹은 빌드이고 앱 · net · 뷰어는 0.96.9 그대로다. VM 은 0.96.9 와 같이 수신 4GB · 뷰어 3GB. "직접 로그온한 세션"은 세션 끝 잠금 없는 임대(`lockOnSessionEnd:false`)와 풀린 콘솔로 만들었다(설치 뒤 첫 임대, 또는 뷰어로 로그인한 뒤 주인 앱을 껐다 켜고 잠금을 푼 상태). **보통 로그오프 2회**: 서비스가 `SessionEnding` 0.76 · 0.45초 뒤 — 사용자가 사라지기 전, 콘솔이 "주인 · 풀림"인 동안 — 받기를 시작했고 콘솔이 넘어가는 동안 net 을 내리지 않았다(`receivingStarted` 1번 · `receivingStopped` 0). 뷰어는 로그오프 4.0 · 3.6초 뒤 그 net 에 닿아 0.11 · 0.15초 뒤 첫 영상을 받았다 — 로그오프 → 첫 영상 4.15 · 3.74초(0.96.9 의 같은 경우 7.22초 · 새 콘솔 뒤 2.78초). **쥐기가 선 2회**(느린 로그오프 — 앱 다섯 · WM_ENDSESSION 5초 — 1회, 로그오프가 4.9초 걸린 1회): 뷰어의 도우미 요청을 "주인 · 풀림"인 끝나는 콘솔에서 쥐었다가(2.9 · 1.3초) 새 콘솔 판정에서 띄웠다 — 새 콘솔 → 첫 영상 0.23 · 0.28초, 로그오프 → 첫 영상 6.89 · 5.19초. 네 회차 모두 끝나는 세션에 뜬 도우미 0 · 그 구간의 `ownerConfirmed` 0 · `handoverStarted` 0 · 서비스 net 의 `hostHandover` 0, 뷰어 화면 표본에 승인 대기 안내 0. **로그오프 취소 1회**(로그오프를 막는 창 + 호스트 화면의 [취소]): 뷰어는 쥔 채 따라가는 중 카드에 머물렀고 그 60초 동안 영상이 한 장도 가지 않았다. `SessionEnding` 60.1초 뒤 서비스가 그 세션을 끊어 잠그고(`consoleLocked … wtsDisconnectSession` — quser 의 Disc) 쥔 세션을 `hostHandover` 로 끝냈다 — 주인 앱을 띄우지 않았다(`handoverStarted` 0). 뷰어는 스스로 다시 걸어 3.5초 뒤 새 로그온 화면의 첫 영상을 받았고, 암호를 치자 끊긴 세션으로 돌아가 인계됐다. **회귀**: 인계 임대(true)의 보통 로그오프 1회 — `ownerLocked` 에서 받기 · 한 번에 도착(3.58초, net 다시 띄우기 0), 풀린 세션(false 임대)에서 다시 시작 1회 — 14.0초에 다시 켜진 로그온 화면의 첫 영상(서비스 정지는 `SessionEnding` 2.3초 뒤 · `consoleLocked` 0). 로그인 뒤 인계 6/6, `agentLaunchFailed` · `handoverFailed` · `CaptureFailed` 0. **무효 회차 넷**: 주인 앱을 껐다 켜는 단계에서 앞 세션(인계 임대)의 세션 끝 잠금이 콘솔을 잠가 둔 회차는 스크립트의 로그오프 · 다시 시작이 먹지 않았다(수정과 무관 — 그 뒤로는 잠금을 풀고 돌렸다). 그래서 보통 로그오프는 계획한 3회 중 2회, 느린 로그오프는 2회 중 1회만 쟀다. 그 앞의 한 벌은 바꿔 넣은 exe 의 기준 판이 설치본과 달라(판 프레임 불일치) 통째로 버렸다. 시간 기준은 낮춘 메모리라 이번에도 `[미확인 — 6GB 에서 다시 잰다]`(잰 값은 기준 안이다). 재지 못한 것: 6GB VM 에서의 시간, 콘솔 번호를 오래 모르는 시스템 종료, 로그오프가 취소된 뒤 주인이 앱을 다시 켜는 경우 |
| 0.96.9a (6GB) | 같은 물건을 6GB VM 둘에서 다시 쟀다(2026-12-30 — 시간 기준). **첫 회차**(보통 3 · 느린 2, 다섯 모두 `lockOnSessionEnd:false` · 풀린 콘솔): 구조는 5/5 가 0.96.9a 와 같다(받기 시작이 사용자가 사라지기 전 · `receivingStarted` 1번 · `receivingStopped` 0 · 끝나는 세션에 뜬 도우미 0 · 서비스 net 의 `hostHandover` 0 · 느린 회차는 4.8 · 2.9초 쥐었다가 새 콘솔에서 띄움, 로그인 뒤 인계 5/5). 느린 로그오프의 새 콘솔 → 첫 영상 1.99 · 0.34초(기준 2.0초 안). **보통 로그오프의 로그오프 → 첫 영상은 3.69 · 7.94 · 8.43초 — 기준 6.5초를 3회 중 2회 넘었다**(뷰어가 닿은 뒤 첫 영상은 0.10 · 0.75 · 0.12초로 기준 2.0초 안). 넘긴 두 회차는 로그오프 요청 → 앱이 종료 통지를 받은 때가 3.8 · 5.0초였고(나머지 셋 0.2 ~ 0.6초) 통지 → 첫 영상은 세 회차가 3.5 ~ 4.1초로 고르다. 그동안 호스트 PC 가 바빴다(CPU 평균 55% · 최대 100% — 측정과 같이 돌린 빌드 · 시험은 없다). **진단 회차**(같은 날, 보통 로그오프 5회 + 종료 순서가 앱 앞 · 뒤인 증인 창 둘이 Windows 의 물음 · 알림 시각을 적음): 요청 → 앱 통지 0.22 ~ 0.33초로 지연이 다시 나오지 않았고 로그오프 → 첫 영상 3.66 ~ 5.25초(5/5 가 기준 안), 증인 창은 순서대로 불렸고 물음과 알림 사이가 0 ~ 24ms 였다(호스트 PC CPU 평균 36%). 로그오프 → 새 콘솔은 첫 회차 1.5 ~ 8.7초 · 진단 회차 1.1 ~ 3.3초 — 메모리 6GB 로 고르게 짧아지지 않는다. 시간 기준의 판정은 첫 회차대로 **미달(1/3)** 로 둔다. 넘긴 구간(요청 → 앱 통지)이 Windows 쪽인지 앱 쪽인지는 `[미확인 — 다시 나오지 않았다]`. 앱은 Windows 의 알림(WM_ENDSESSION)에서만 서비스에 알리므로, 다른 창이 물음(WM_QUERYENDSESSION)에 늦게 답하는 PC 에서는 그만큼 늦는다 — 다시 나오면 물음에서 알리는 것을 본다 |

**알려진 한계**: GPU 없는 PC 는 0.95.8~0.95.12 에서 첫 하드웨어 인코더(`h264_mf`)가 exit 21 로 끝나 "깨우고 다시 한 번"을 써 버려 첫 키프레임이 1초쯤 늦었다
→ 영상 프로세서 없는 어댑터는 인코더 실패(24)로 바로 끝내고, 깨우기 재시도는 화면과 무관한 끝(24 · 20 · 2)에는 쓰지 않으며 후보마다 한 번이다(VM 재확인 전).
인계 뒤 재접속은 0.95.7 약 30초, 0.95.12 약 5초 — 공백은 뷰어 net 의 첫 시도 안(QUIC Initial 재전송 PTO 약 1 → 2 → 4초, 연결 기한 20초)에서 생긴다:
사용자 net 이 0.5~2.2초에 서도 그 뒤 첫 재전송(Bye 뒤 약 4.5초)에야 닿는다. 재시도 간격을 0.5 → 1 → 1 → 2 → 4 → 8초로 당겼지만(Busy 거절 경로만 빨라짐)
첫 시도 안의 재전송은 그대로였다 → 뷰어 엔드포인트의 initial_rtt 를 100ms 로 낮췄다(`net_endpoint.rs` 의 `VIEWER_INITIAL_RTT`).
0.95.13 VM(Bye → 새 세션 첫 키프레임): 3.47 · 13.21 · 5.76 · 13.09 · 5.86초. 뷰어는 Bye 0.5초 뒤 한 번만 다이얼했고(재시도 간격 표는 시도가 끝나야
쓰인다), 느린 두 회차는 똑같이 relay 3.28초 · quic 12.2초(뷰어 net 시작 기준)였다. `relay` 는 뷰어 net 자신의 릴레이 연결이다 — 로컬 테스트
릴레이에서도 3.27초로 같다(net 을 새로 띄우는 시도마다 든다). 같은 다이얼의 재전송은 로컬 릴레이 실측으로 시작 뒤 4.4 · 7.6 · 11.8초에만 닿아
(PTO 지수 백오프), 그 사이에 선 사용자 net 은 다음 재전송까지 3~4초를 기다렸다 — 12.2초와 맞는다.
→ 인계 재접속만 짧은 다이얼로 건다: 프런트가 인계 묶음의 시도에 `handover` 를 실어(`remote_viewer_connect` → `Start.handover`) 뷰어 net 이
같은 엔드포인트에서 앞 10초 동안 다이얼을 2초마다 버리고 새로 건다(PTO 가 처음부터 다시 시작 · 릴레이 연결은 그대로, `viewer.rs` 의
`viewer_handover_dial_attempt_ms`). 마지막 다이얼은 남은 10초를 다 쓴다 — 핸드셰이크가 2초 넘는 느린 중계도 붙게. 첫 접속 · [다시 접속] ·
바로 접속 재접속은 기한 20초 한 다이얼 그대로다. 버린 다이얼은 놓는 즉시 CONNECTION_CLOSE 를 보내고 Hello 전이라 호스트 세션(Busy)을
만들지 않는다 — 동시에 하나만 살려 기기당 연결 한도(2)도 채우지 않는다. 로컬 릴레이 테스트(`a_handover_reconnect_reaches_a_host_that_comes_up_late_within_seconds`):
8초에 선 호스트에 한 다이얼은 3.5초 뒤, 인계 다이얼은 0.05초 뒤 닿았다. VM 재확인 전 — 기대치는 relay 3.3초 뒤 2초 안(Bye 뒤 약 4~6초).

**남은 것(미실측)**: Windows Server · 빠른 시작 · Defender(무서명 서비스) 반응 · RDP / 빠른 사용자 전환(P9 — 2026-12-10 구현) · 다른 관리자 계정의 GUI ·
ARSO · 서비스 강제 종료 뒤 재시작의 잠금 · 기기 삭제 즉시 반영 · P8 의 앱 시작 알림 · 설치 강제 실패 뒤 안내 · 제거 · 방화벽 · 프록시 환경.
