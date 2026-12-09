# 원격 데스크톱 — RustDesk 비교에서 고른 것의 도입 설계

> 2026-12-09. 상태: **1차 구현 완료 · 미커밋**(워크트리 `remote-adopt`) — 자동 검사만 통과, 앱 화면 · PC 두 대 실기는 아직(§5). 근거 · 후보별 상세는 `DOCS/remote-rustdesk-benchmark.md`(이하 "비교 문서")에 있다. 이 문서는 **무엇을 지금 넣고 무엇을 미루는지**, 묶음 사이의 **계약**, **파일 소유**만 정한다. 후보 ID(video-4 등)는 비교 문서의 것이다.

## 0. 원칙

1. **어제 커밋한 화면 최적화는 건드리지 않는다**(6394a99 · 6ec7fc4 — 인코더 손잡이, 정지 직후 보정, 사다리 단 값, 직결 16Mbps, Lanczos). 사용자가 RustDesk와 나란히 써 보고 "우리 것이 더 낫다"고 판단했다(2026-12-09). 화면 경로에서 이번에 고치는 것은 **결함**(video-4 기준선, video-2 Ack 기준)과 우리 최적화를 **소프트웨어 경로로 넓히는 것**(video-13)뿐이다. 품질 제어 구조를 바꾸는 video-1 · video-3 · video-11은 측정 뒤로 미룬다.
2. **와이어는 더하기만 한다.** 양쪽 메시지 enum은 모르는 `type`을 `Unknown`으로 받는다(`core/wire.rs`). 새 메시지는 옛 피어가 무시해도 동작이 깨지지 않게 설계한다(옛 피어 = 지금 동작 그대로). 필드 추가는 `#[serde(default)]`.
3. **RustDesk 코드는 옮기지 않는다**(AGPL). 아이디어 · 파라미터만.
4. **내리는 변경은 언제나 허용, 올리는 변경은 기존 승인 경로로만.** 끊기 · 잠그기 · 보기 전용으로 낮추기는 확인 없이 되고, 권한을 넓히는 것은 이번 범위에 없다.
5. 계산 · 판정은 순수 함수로 떼고 단위 테스트를 같이 남긴다(Rust는 같은 파일 `#[cfg(test)]`, 프런트 판정은 `tests/remote/check-remote-frontend.mjs`).

## 1. 범위 결정

### 1.1 1차 — 지금 구현(다른 세션이 쥔 파일과 겹치지 않는 것)

| 묶음 | 후보 | 모델 |
|---|---|---|
| A 사다리 | video-4 | sonnet |
| B 연결 상태 | conn-1 · conn-2 · session-15, 이어서 video-2 | opus |
| C 호스트 안전 | session-3 · session-4 · session-5 | opus |
| D 파일 전송 | session-1(1단계) · session-9 · session-8 | opus |
| E 뷰어 UX | session-12 · session-13 · session-18 · input-9 | opus |

### 1.2 2차 — 다른 세션 커밋 뒤(같은 파일을 쥐고 있다)

| 후보 | 기다리는 것 |
|---|---|
| video-13 소프트웨어 정지 보정 | gitpervisor-7c의 `native_capture.rs` 변경(Wayland 수신) |
| input-7 · session-6 `lock_desktop` + [잠그기] + "끝나면 잠그기" | gitpervisor-1c의 `desktop_backend.rs`(권한 입력 중계 2단계) |
| input-4 Caps/Num Lock 동기화 | 1c의 `inject_windows.rs` |
| input-1 커서 모양 채널(0 · 1단계) | 1c의 `capture_dxgi_windows.rs` |
| session-2 autoApprove 자동 재접속 | 묶음 B(같은 `net/viewer.rs` · 스토어) |
| session-7 세션 도중 보기 전용으로 낮추기 | 묶음 C(같은 `net/host_session.rs`) |
| 원격 PC 모니터 해상도 바꾸기(2026-12-09 사용자 요청 — 비교 문서는 "도입 안 함"으로 뒀던 것) | 권한 입력 중계 세션의 `desktop_backend.rs` · 디스플레이 쪽 파일 |

**원격 해상도 바꾸기 — 설계 때 지킬 것**(아직 설계 전): 쓰임새는 원본이 작게 고정된 VM · 모니터 없는 PC(예: 1024x768 → 1600x900). 뷰어 툴바에서 그 모니터가 지원하는 모드 목록 중 고른다(제어 세션만). 세션 중에만 바꾸고 **세션이 끝나면 원래대로** — 도우미가 죽거나 PC 가 꺼져도 남지 않게 원래 모드를 디스크에 적어 두고 호스트 앱이 다음 시작 때 복원을 확인한다. 세 OS 모두(Windows `ChangeDisplaySettingsEx` · X11 RandR · macOS `CGDisplaySetDisplayMode`, Wayland 는 포털에 길이 없으면 "지원하지 않음"으로 답한다), Windows 10 · 11 · Server. 해상도가 바뀌면 캡쳐 실행을 새로 시작하고 `Displays` 를 다시 보낸다. 현장 사용자의 창 배치가 흐트러지는 것은 피할 수 없으니 호스트 배너에 바뀐 사실을 보인다.

### 1.3 이번에 하지 않는다

- **다른 세션이 이미 하는 것**: video-5(Wayland 호스트 — 7c), input-2 · input-3 · input-15(보안 데스크톱 · SendSAS · 주입 표식 — 1c의 2단계), input-6(Win 키 가로채기 수정 중 — 1c).
- **측정이 먼저인 것**(비교 문서 §0.2): video-1 · video-3 · video-11 · conn-3 · conn-4 · conn-5 · input-8 · video-7 · video-8. conn-2 로그가 들어간 판을 실제로 써서 수치를 모은 뒤 다시 정한다.
- **실기가 없는 것**: video-6 · input-14(macOS 호스트), video-12(VAAPI), video-10(AV1/H.265).
- **사용자 결정을 바꾸는 것**(비교 문서 §6): conn-6 · conn-7 · conn-8 · conn-9 · conn-10 · input-5 · input-10 · input-12 · input-13 · session-1 2단계 · session-10 · session-11 · session-14 · session-16 · session-17 · session-19. 요구가 확인되면 따로 연다.

## 2. 묶음별 설계

### A. 사다리 기준선(video-4) — `core/src/quality_ladder.rs`만

- `on_ack_sample`: 기준선(`min_delay_ms`) 학습은 `delay_ms > 0`인 표본만. 0 표본(정지 화면 — 새 프레임이 없어 지연을 잴 수 없다)은 기준선을 내리지 않되 calm 판정에는 지금처럼 쓴다. 기준선이 아직 없을 때의 0 표본은 excess 0으로 본다.
- `set_peak_boost_allowed`가 값을 **바꿀 때**(경로 전환) `min_delay_ms = None`.
- 테스트 벡터: (a) 정지 5초 → 지연 250ms 고른 영상 → 혼잡으로 StepDown → 해소 뒤 단 0 복귀, (b) 직결 30ms → 중계 250ms 전환 뒤 기준선 재학습, (c) 기존 9개 통과. 프레임이 드물 때 delay가 프레임 간격만큼 뛰는 한계는 주석으로.
- 고친 것을 되돌리면 (a)가 빨개지는지 한 번 확인한다(조용히 실패하던 결함).

### B. 연결 상태 — 뷰어가 링크를 잰다

**B-1 conn-1 · 뷰어 Ping.** 호스트는 이미 `Ping{t}`에 `Pong{t}`로 답한다(없으면 답하게만 고친다 — 옛 호스트는 무시). 뷰어 net이 주기적으로 `Ping`을 보내고 `Pong` 왕복으로 **앱 RTT**를 잰다.

- 순수 판정 `ViewerLinkHealth`(새 파일 `core/src/link_health.rs`): 입력 = (지금, 마지막 Pong 시각, 마지막 영상/제어 수신 시각, 보낸 Ping 수), 출력 = `Ok { rtt_ms }` | `Unstable { silent_ms }`. 문턱: Ping 1초 주기, **어떤 수신도 2.5초 없으면 Unstable** `[가정]`, 수신이 돌아오면 바로 Ok. 정지 화면(영상 없음)이어도 Pong이 오면 Ok다 — 이것이 정지와 끊김을 가른다.
- 옛 호스트(Pong을 안 보냄): Pong을 한 번도 못 받았으면 판정을 하지 않는다(지금 동작 그대로).
- net → GUI: `ViewerNetToGuiMessage`에 `LinkHealth { rtt_ms: Option<u32>, unstable: bool }`(바뀔 때 + 2초마다 RTT 갱신). GUI는 창에 이벤트로 넘기고, 툴바가 "연결 불안정"(주황)과 RTT를 보인다. QUIC idle(30초) 끊김 처리는 그대로 둔다 — 이건 표시일 뿐 세션을 끊지 않는다.

**B-2 conn-2 · 접속 단계 로그.** 뷰어 net과 호스트 net이 단계마다 한 줄을 남긴다: 릴레이 연결, QUIC 핸드셰이크, Hello 왕복, 승인 대기, 첫 영상 머리, 첫 키프레임, 경로 전환(직결↔중계, 시각 포함), 그리고 30초마다 경로 통계(rtt · cwnd · 손실 · 보낸/받은 바이트 — iroh/noq가 주는 것만). 형식은 `[remote-conn] stage=<이름> ms=<세션 시작부터>` 한 줄 — grep 한 번에 한 세션이 묶이게 세션 id를 넣는다. 주소 · 키는 `redacted` 규칙을 따른다. qlog 피처는 넣지 않는다.

**B-3 session-15 · 품질 표시.** 호스트가 이미 보내는 값(HelloAck · VideoHeader · HostNotice의 rung · encoder · boost 등 **지금 와이어에 있는 것만**)을 툴바 통계 줄에 보인다. 와이어에 없으면 `RemoteVideoStreamHeader`에 `#[serde(default)]` 필드로 `rung: u8` · `encoder: String(짧은 이름)` · `boost: bool`을 더한다(옛 뷰어는 무시).

**B-4 video-2 · 그린 프레임 Ack**(B-1~3이 끝난 뒤 같은 에이전트).

- `GuiToViewerNetMessage::VideoDrawn { run_id, ts_ms, decode_queue }` 추가. `remote_viewer_link.rs`의 `note_finished`가 `last_drawn`이 나아갈 때만, 250ms에 한 번 보낸다.
- 뷰어 net: `ViewerVideoProgress`에 "넘긴 것"과 "그린 것"을 따로 두고, `VideoAck.last_ts_ms`에 **그린 것**(아직 VideoDrawn을 한 번도 못 받았으면 넘긴 것 — 옛 GUI 없음, 같은 버전끼리지만 시작 직후를 위해), `decode_queue`에 실제 값을 싣는다. 와이어 필드는 그대로다.
- 페이지: "느린 진행" 판정 순수 함수 — `newestSubmittedTs − lastDrawnTs > 300ms`가 2초 이어지고 그동안 출력은 나오고 있으면(멎은 디코더는 기존 3초 규칙) 기존 `onNeedsNewRun`(Pause → Resume)으로 대기열을 버린다. `planRemoteVideoRecovery`의 횟수 · 간격 한도를 그대로 쓴다. 문턱은 `[가정]`이라 상수 하나로 둔다.
- 사다리 쪽 변경 없음(`viewer_progressed`가 이미 맞게 동작한다).

### C. 호스트 안전

**C-1 session-4 · 유휴 끊김.** 호스트 net(`net/host_session.rs`)이 **제어 세션**에서 마지막 `Input` 수신 뒤 N분이 지나면 세션을 끝낸다. `RemoteSessionEndReason`에 `Idle` 추가(옛 뷰어는 `Unknown`으로 받는다 → 기존 "끊김" 문구). 보기 전용 세션은 대상이 아니다(입력이 없는 것이 정상). 설정: 호스트 설정에 `idleDisconnectMinutes`(0 = 끔, **기본 0**). 설계서 Q12는 기본 15분을 권했지만, 긴 빌드를 지켜보는 제어 세션이 끊기는 쪽이 지금 사용 방식에 더 해롭다 — 기본값은 사용자가 정한다(§3). 판정은 순수 함수(`idle_deadline_passed(last_input_ms, now_ms, limit_min)`) + 테스트. 뷰어 문구: "입력이 없어 호스트가 연결을 끊었습니다".

**C-2 session-3 · 전역 긴급 중지.** `tauri-plugin-global-shortcut`으로 **릴리스 빌드에만** `Ctrl+Alt+Shift+F12`를 등록하고, 눌리면 진행 중인 원격 호스트 세션을 전부 끊는다(패널 [끊기]와 같은 경로). 본체는 새 파일 `src-tauri/src/remote_host_panic_stop.rs`, `lib.rs`에는 등록 한 줄 + 핸들러 분기만. 기존 핸들러가 ALT 여부로만 캡처/녹화를 가르므로 **Code로 분기**하도록 고친다(순수 함수 `hotkey_action(code, mods)` + 테스트 — F12 조합이 녹화로 새지 않는지). 등록 실패는 기존 `capture://hotkey-error` 패턴의 토스트. 원격 패널 "접속 중" 줄과 설정 › 원격에 단축키를 적는다. Wayland는 플러그인 한계로 해당 없음(문구에서 뺀다).

**C-3 session-5 · 창 닫기 확인.** `src/App.tsx`의 닫기 확인이 PTY 수와 함께 **호스트로 받고 있는 원격 세션 수**를 센다(스토어 `src/stores/remote.ts`). 문구: "원격으로 접속 중인 기기가 N대 있습니다. 닫으면 연결이 끊깁니다."

### D. 파일 전송

- **session-1 1단계**: 올리기에서 파일마다 부르는 stat/exists RPC를 없앤다 — 대상 폴더 목록을 한 번 받아(이미 있는 `names_in` 류) 로컬에서 충돌을 판정한다. RPC 50/s 상한이 파일 수가 아니라 폴더 수에 걸리게. 계약 변경 없음. 같은 코드를 쓰는 SSH 경로도 같이 좋아지는지 확인한다.
- **session-9 같은 파일 건너뛰기**: 충돌 확인 창에 "같은 파일은 건너뛰기"(크기 + 수정 시각 2초 이내 일치). 폴더 목록 응답에 크기 · mtime이 이미 있으면 그것을 쓰고, 없으면 목록 항목에 `#[serde(default)]`로 더한다. 판정은 순수 함수 + 테스트. 기본은 꺼짐(지금 동작 유지).
- **session-8 호스트 파일 기록 보기**: 호스트 GUI의 원격 패널에 `file-audit.log` 최근 N줄(누가 · 언제 · 올림/내림/삭제 · 경로)을 읽기 전용으로 보인다. 조회 커맨드 하나(`call`), 파싱은 순수 함수 + 테스트.

### E. 뷰어 UX

- **session-12 화면 맞춤**: 창에 맞춤(지금) / 원본 1:1 / 배율(50~200%). 1:1 · 배율에서 창보다 크면 스크롤(휠은 원격으로 가므로 스크롤은 가장자리 자동 이동 대신 **스크롤바 + 가운데 버튼 끌기 없음 — 단순 overflow 스크롤바**). 좌표 변환은 순수 함수로 떼어 테스트한다(맞춤 모드마다 캔버스 좌표 → 원격 좌표). Lanczos 재표본 경로는 "창에 맞춤"에서 지금 그대로, 1:1에서는 재표본이 필요 없다. 호스트 쪽 상자 재협상이 필요한지 먼저 확인하고, 필요하면 이번엔 "뷰어가 받은 크기 기준 1:1"로만 한다.
- **session-13 전체 화면 토글**: 툴바 버튼 + 단축키 없음(키는 원격으로 간다). 전체 화면에서 툴바는 위쪽 가장자리에 닿으면 나타난다.
- **session-18 스냅샷**: 지금 그려진 프레임을 PNG로 저장 / 클립보드 복사(뷰어 쪽 canvas에서). 화면 내용을 로그에 남기지 않는다.
- **input-9 수식키 보정**: 핀치(ctrlKey가 붙은 wheel)를 Ctrl+휠로 정확히 보내고, 포커스 이전에 눌린 수식키 상태를 포인터 이벤트의 수식키 플래그로 맞춘다(비교 문서 input-9 절).

## 3. 사용자에게 물을 것(구현을 막지 않는다)

| 항목 | 지금 넣은 값 | 물을 것 |
|---|---|---|
| 유휴 끊김 기본값 | 0(끔) | **결정(2026-12-09): 끔 유지** — 입력 없이 몇 시간 보기만 하는 세션(영화 · 빌드 지켜보기)이 정상 사용이다 |
| 긴급 중지 조합 | Ctrl+Alt+Shift+F12 | **결정(2026-12-09): 그대로** |
| session-2 자동 재접속 | autoApprove 기기 한정 | **결정(2026-12-09): 그대로** — 설계서 §11.1 "자동 재접속 없음"은 승인이 필요한 기기에만 남는다 |
| §1.3의 결정 필요 목록 | 안 함 | 그중 원하는 것 |

## 4. 작업 규칙(구현 에이전트 공통)

- 작업 위치는 워크트리 `F:\gitpervisor\.claude\worktrees\remote-adopt`. 공유 트리(`F:\gitpervisor`)의 소스는 고치지 않는다.
- **피할 파일**(다른 세션이 미커밋으로 쥐고 있다): `agent/src/{input_relay_windows,inject_windows,control_reach_windows,desktop_backend,session_guard,lib,capture_supervisor,capture_dxgi_windows,native_capture,capture_args}.rs`, `src-tauri/src/{remote_viewer_system_keys,remote_viewer_system_keys_windows,remote_viewer_clipboard,remote_input_task,update_task}.rs`, `src-tauri/src/commands/remote.rs`. 꼭 고쳐야 하면 고치지 말고 보고한다.
- 작은 hunk만 허용: `core/src/local_frame.rs`(변형 추가), `src-tauri/src/lib.rs`(등록 · 분기), `src/i18n/text-remote.ts`(키 추가 — 관련 키 옆에, 한 · 영 나란히).
- 여러 묶음이 같은 워크트리에서 동시에 돈다. 자기 묶음의 파일만 고치고, 남의 파일에서 난 빌드 오류는 고치지 말고 잠시 뒤 다시 돌린다. 공용 파일(`text-remote.ts` · 툴바)은 Edit 직전에 다시 읽는다.
- 빌드: `PATH="$HOME/.cargo/bin:$PATH" CARGO_TARGET_DIR=F:/gitpervisor/src-tauri/target/remote-adopt cargo test --manifest-path F:/gitpervisor/.claude/worktrees/remote-adopt/src-tauri/Cargo.toml -p <gpv-remote-core|gpv-remote-net|gpv-remote-agent> <이름>`(공유 트리의 `target` 을 그대로 주면 두 체크아웃이 같은 산출물을 서로 덮어쓴다 — 2026-12-09 실측, 전용 하위 폴더 하나만 쓴다). 메인 크레이트는 `cargo check`까지만(디스크 여유 11GB — `df -h /f`가 6GB 아래면 멈추고 보고). 타입체크: `node F:/gitpervisor/node_modules/typescript/bin/tsc --noEmit -p F:/gitpervisor/.claude/worktrees/remote-adopt`. 프런트 판정 테스트: `tests/remote/check-remote-frontend.mjs`.
- `cargo fmt` 금지, e2e 금지, 커밋 금지, dev 앱 띄우지 않는다. UI 문구는 i18n 카탈로그로.

## 5. 1차 결과(2026-12-09)

자동 검사: `gpv-remote-core` 86 · `gpv-remote-net` 81 · `gpv-remote-agent` 76 통과, 통합 테스트 `relay_session` 35 · `remote_processes` 9 통과, 메인 크레이트 `remote` · `file_manager` · 구조 가드 113 통과, `tsc --noEmit` 오류 0, `tests/remote/check-remote-frontend.mjs` 149 통과. e2e 와 앱 화면 확인은 하지 않았다.

설계와 다르게 된 것:

- **B-3 인코더 이름**은 헤더에 싣지 않았다 — 호스트 net 은 인코더 이름을 모르고, 아는 쪽(도우미)은 다른 세션이 쥔 파일이다. 지금 와이어에 있는 `encoderFallback` 알림의 내용을 보인다. 헤더에는 `boost` 만 더했다.
- **B-4 VideoDrawn 간격**은 창의 보고 주기(250ms)에 맡기고 Rust 는 100ms 최소 간격만 둔다 — Rust 에서 250ms 로 거르면 타이머가 몇 ms 일찍 올 때 마지막 프레임 보고가 빠진다.
- **C-1 유휴 값을 늘리거나 끄는 것**은 세션 중 거절한다(§0-4, 줄이기만 된다). 상한 1440분. 설정 변경은 감사 로그에 남기지 않는다(새 이벤트 종류가 필요하다).
- **C-3 닫기 판정**은 프런트 스토어가 아니라 백엔드가 센다 — 프런트만 세면 PTY 0개일 때 닫기가 막히지 않는다.
- **D session-8 파일 기록**은 원격 패널에 두고 로그 파일을 직접 읽는다(net 이 꺼져 있어도 보인다). M2 가 상태 폴더를 옮기면 이 경로도 따라가야 한다.
- **D session-1**: 목록을 받은 뒤 호스트에 같은 이름이 생기면 충돌 창 대신 그 파일이 "이미 있음" 실패로 끝난다(덮어쓰지 않는다). 항목이 20만 개를 넘는 폴더는 파일마다 확인으로 돌아간다.
- **E session-18 스냅샷**은 클립보드 복사만 — 파일 저장은 뷰어 창 허용 커맨드 추가가 필요해 미뤘다. 배율은 탭이 사는 동안만 유지한다(저장 안 함).
- **E 권한**: 뷰어 창 capability 에 `core:window:allow-set-fullscreen` · `allow-is-fullscreen` 을 더했다.

실기로 확인할 것: "연결 불안정"이 약 2.5초에 뜨고 지는지, `[remote-conn]` 로그 값, 느린 디코더 따라잡기, 릴리스 빌드의 긴급 중지 단축키, 유휴 끊김 문구, 배율 100% · 200% 선명도와 클릭 위치, 세 OS 웹뷰의 이미지 클립보드 복사, 작은 파일 올리기 처리량.

비교 중 본 것(고치지 않음): `src/lib/remote-video-decoder.ts` 의 받을 메시지 목록에 `Displays` 가 없어 보인다 — 세션 중 모니터 목록 변경이 창에 안 닿을 수 있다. 확인 필요.

## 6. 2차 설계(2026-12-09) — 다른 세션 파일과 겹치지 않는 것부터

다른 세션(권한 입력 중계 2단계 · Wayland 수신)이 아직 커밋하지 않았다. 그래서 `desktop_backend.rs` · `inject_windows.rs` · `capture_dxgi_windows.rs`가 필요한 input-7 · session-6 · input-4 · input-1 1단계는 계속 기다리고, 아래 넷만 한다. §4 작업 규칙은 그대로다(디스크 바닥은 5GB로 낮춘다 — 지금 7.1GB).

### F. autoApprove 기기 자동 재접속(session-2)

- 와이어: `HelloAck`에 `auto_approved: bool`(`#[serde(default)]`, false면 직렬화하지 않는다). 옛 호스트 = false = 지금 동작.
- 재접속 판정은 순수 함수(TS, `src/lib/remote-viewer-reconnect.ts`): 입력 = (끊긴 사유, 직전 세션의 autoApproved, 시도 횟수, 첫 끊김부터 지난 시간) → `{ retryInMs }` | `stop`.
  - 다시 붙는 사유: 망 단절(`connectionLost`)과 재시도 중의 `Busy` 거절(호스트가 옛 세션을 아직 쥐고 있다 — 설계서 2298-2300의 idle 30초)뿐.
  - 멈추는 사유: 의도한 종료 전부(`hostStopped` · `peerRemoved` · `hostDisabled` · `hostShutdown` · `idle` · `preempted` · `viewerLeft` · 거절 `Rejected`/`Timeout`/`NoUi`) · `captureFailed`.
  - 간격 1→2→4→8→16→30초(상한 30초), **첫 끊김부터 2분**이 지나면 멈춘다. 다시 붙은 세션의 HelloAck가 `autoApproved=false`면(호스트가 그 사이 껐다) 다음 끊김부터는 재접속하지 않는다.
- 화면: 마지막 프레임을 흐리게 남기고 "다시 접속하는 중 (n초 뒤 · k번째)"와 [취소]. 취소 · 탭 닫기는 즉시 멈춘다. 이전 뷰어 net 이 끝난 뒤에만 다시 띄운다(기기당 연결 한도).
- 설정은 두지 않는다. 설계서 §11.1 "M1a에는 자동 재접속 없음"을 autoApprove 기기에 한해 바꾼다(승인 창이 반복될 일이 없다는 것이 근거).

### G. 세션 도중 보기 전용으로 낮추기(session-7)

- GUI → net 제어 메시지 `SessionDowngrade { session_id }`(`core/host_control_messages.rs`). 내리는 변경이라 세션 중에도 언제나 허용(§0-4). 올리기는 없다.
- host net(`host_session.rs`): 세션 권한을 `View`로 바꾼다 → ① 도우미에 **ReleaseAll**(눌린 키 · 버튼을 먼저 뗀다) ② 이후 `Input` · `ClipboardText`는 기존 보기 전용 경로로 버린다(도우미 쪽 변경 없이 net 이 양방향 클립보드를 끊는다) ③ 열린 파일 스트림은 reset + `.gpv-part` 삭제(세션 끝 정리 재사용), 이후 파일 스트림 거절 ④ 뷰어에 `HostToViewerMessage::PermissionChanged { permission }` ⑤ GUI에 세션 정보 갱신 ⑥ 감사 로그 한 줄(기존 이벤트 종류로 표현되면 그것, 아니면 종류 하나 추가).
- 옛 뷰어는 `PermissionChanged`를 `Unknown`으로 버린다 — 호스트가 입력을 버리므로 안전하다(뷰어 쪽 표시만 옛 그대로).
- 뷰어: 받으면 탭 권한을 보기 전용으로 바꾼다(입력 수집 중단 · 파일 메뉴 꺼짐 · 툴바 표시 · 알림 한 줄).
- 커맨드 `remote_host_session_downgrade`는 `src-tauri/src/remote_host_link.rs`에(`commands/remote.rs`는 피할 파일), TS는 `callMutating`. 패널 "접속 중" 줄에 [보기만](제어 세션일 때만).
- 테스트: `relay_session`에 "낮춘 뒤 입력이 도우미에 안 닿고 · 클립보드가 양쪽 다 끊기고 · 올리던 파일의 part 가 지워진다" 하나.

### H. 뷰어 잔일

- **input-1 0단계**: 제어 세션 canvas의 커서 모양 선택 — 화살표(지금) / 작은 점. 기본은 지금 그대로(화살표). 뷰어 쪽 저장(기존 뷰어 환경값 패턴), 툴바 메뉴에 둔다. 점은 CSS `cursor: url(data:…)` — 릴리스 CSP `img-src`에 `data:`가 있는지 확인한다.
- **session-18 파일 저장**: 뷰어 창 허용 커맨드에 `remote_viewer_save_snapshot` 하나 추가(`remote_viewer_link.rs`). Rust 쪽에서 저장 대화상자를 띄우고, 받은 바이트의 PNG 시그니처와 크기 상한(64MiB)을 검사한 뒤 쓴다. 경로는 로그에 남기되 화면 내용은 남기지 않는다.
- **`Displays` 메시지**: 뷰어 창이 받는 메시지 목록에 없어 보인다 — 세션 중 모니터 목록 변경이 창에 닿는지 확인하고, 안 닿으면 고치고 판정 테스트를 붙인다.

### J. 소프트웨어 경로 정지 직후 화질 보정(video-13)

비교 문서 video-13 절 그대로: 먼저 기존 측정(`agent/h264_openh264.rs`의 `openh264_refines_a_still_picture`, `#[ignore]`)을 돌려 같은 그림 반복으로 PSNR이 오르는지 · 몇 장에서 수렴하는지 캡처 설계서 §8 형식으로 남긴다. 오르면 하드웨어 경로의 정지 보정과 같은 규칙(무거운 실제 장 뒤에만 · 정해진 장 수 · 루프 눈금 간격)을 공용 소프트웨어 루프(`native_capture.rs`의 `run_bgra_capture_with_openh264`)에 넣는다 — 규칙 판정은 순수 함수 + 테스트. 오르지 않으면 구현하지 않고 측정 결과만 남긴다. `native_capture.rs`는 Wayland 워크트리도 작은 hunk(원본 종류 · 인자)를 갖고 있다 — 루프 본문만 고쳐 병합이 쉽게 한다. macOS 1초 재전송은 건드리지 않는다(실기 없음).

## 7. 2차 결과(2026-12-09)

F · G · H · J 를 구현했다. 전부 워크트리 `remote-adopt` 에 미커밋. 앱 화면 · PC 두 대 실기 · e2e 는 하지 않았다.

| 묶음 | 결과 | 설계와 달라진 것 |
|---|---|---|
| F 자동 재접속 | `HelloAck.autoApproved` → 뷰어가 `connectionLost`(재시도 중의 `busy` 포함)에만 1→2→4→8→16→30초로 다시 붙는다. 다음 시도 시각이 첫 끊김부터 2분을 넘으면 멈춘다. 판정은 `src/lib/remote-viewer-reconnect.ts` | `bannerLost` · `unknown` 은 멈춤으로 분류. 첫 끊김 때 한 프레임 동안 옛 "끊겼습니다" 카드가 보인다(판정이 렌더 뒤) |
| G 보기 전용으로 낮추기 | 패널 [보기만] → host net 이 권한 값 하나를 View 로 바꾸고 ReleaseAll · 파일 스트림 정리(`.gpv-part` 삭제) · `PermissionChanged` · 감사 한 줄. 권한 판정은 세션 루프의 `permission` 변수 하나(구조 테스트가 재읽기를 막는다) | 낮추면 뷰어의 자동 재접속도 끈다(다시 붙으면 제어로 되돌아가므로). 낮춘 세션도 끝난 뒤 10분 잠금은 남는다. 도우미는 고치지 않았다 |
| H 뷰어 잔일 | 커서 모양(화살표 · 작은 점), 스냅샷 파일 저장(`remote_viewer_save_snapshot` — PNG 시그니처 · 64MiB 검사, 허용 커맨드 17개), **`Displays` 가 실제로 버려지고 있었다**(창의 허용 type 목록에 없었다 — 세션 중 모니터 변경이 뷰어에 안 닿던 기존 결함) → 수정 | 커서 선택은 창의 localStorage 라 Windows · macOS 에서는 창을 닫으면 화살표로 돌아간다(뷰어 창이 시크릿 프로필). [복사] · [저장]은 메뉴가 아니라 나란한 두 버튼 |
| J 소프트웨어 정지 보정 | 측정이 결함을 찾았다: 상한에 눌리면 OpenH264 레이트 컨트롤이 **움직임 마지막 장을 건너뛰어**, 뷰어에 스크롤이 멈추기 전 위치의 그림이 다음 변화까지 남는다. 무거운 장 · 빈 출력 뒤 최대 40장 같은 그림을 다시 넣는다(`OpenH264StillRefine`). 수치는 `remote-native-capture-design.md` §8 표 8 | 마지막 BGRA 대신 인코더가 든 YUV 를 다시 넣는다. 눌리지 않은 조건은 오를 것이 없다(+0.00dB). 낮은 QP IDR 은 재지 않았다 |

**검증**(전용 빌드 폴더 `src-tauri/target/remote-adopt`): gpv-remote-core 87 · gpv-remote-net 84 · gpv-remote-agent 77(15 ignored) 통과, 통합 `relay_session` 37(1 ignored) · `remote_processes` 9 통과, 메인 크레이트(remote · file_manager · 구조 가드) 114 통과, tsc 오류 0, `check-remote-frontend.mjs` 194 통과. J 의 규칙 측정(`openh264_loop_refine_rule_on_a_scrolled_page`, ignored): 깜빡이는 커서 장(39~97B)은 보정을 부르지 않고, 건너뛴 장은 40장 안에 37.15~39.69dB 로 나오며 1초 창 최대 1306k(상한 1500k 아래).

**변이 확인(G)**: 호스트의 권한 값을 바꾸지 않고 `PermissionChanged` 만 보내게 하면 `lowering_a_session_to_view_only_…` 가 "낮춘 뒤 Inject 가 도우미에 닿았다"로 빨개진다.

**검증 중 고친 테스트 둘**(제품 코드는 아니다):
- 낮추기 통합 테스트가 대기열에 남은 세션 시작 때의 `SessionChanged`(Control)를 집었다 → View 인 것만 고른다.
- `next_viewer_message` 가 1초 주기 `LinkHealth`(1차 B)를 건너뛰지 않아, 부하로 1초 넘게 기다린 회차에 파일 전송 테스트가 간헐로 빨개졌다 → 경로 갱신처럼 건너뛴다.

**빌드 폴더 사고**: 워크트리 빌드에 공유 트리의 `target` 을 그대로 줬더니 두 체크아웃이 같은 산출물을 서로 덮어썼다(cargo 는 워크스페이스 크레이트를 상대 경로로 식별한다). 메인 크레이트가 옛 `gpv-remote-core` 를 집어 E0599 로 깨졌다. §4 의 명령을 전용 하위 폴더로 고쳤다 — 작업이 끝나면 `src-tauri/target/remote-adopt` 를 지운다.

**실기로만 확인되는 것**: Wi-Fi 끊김 · 절전 복귀 뒤 자동 재접속, 낮추는 순간 눌린 키가 실제로 떼어지는지와 뷰어 창 표시, 점 커서 모양 · 저장 대화상자 위치 · 좁은 창에서 툴바 줄바꿈, 모니터를 꽂고 뺄 때 뷰어의 모니터 선택 갱신, GPU 없는 호스트에서 스크롤을 멈춘 뒤 마지막 위치가 보이는지와 보정 40장 동안의 CPU(측정의 인코딩 시간은 다른 빌드와 겹쳐 믿을 수 없다).

**남은 것**: 이 브랜치는 커밋한 뒤 main(ba19ba8 — Wayland 수신 포함) 위로 리베이스했다(충돌은 `remote-viewer-session.ts` 한 곳, 양쪽을 다 살렸다 · 리베이스 뒤 위 검증을 다시 돌려 같은 결과, 프런트 판정은 196). main 병합은 사용자 요청 때. 권한 입력 중계 세션이 커밋하면 대기 후보(잠그기 · Lock 키 동기화 · 커서 채널).
