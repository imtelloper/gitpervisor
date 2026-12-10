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

**원격 해상도 바꾸기 — 설계 때 지킬 것**(아직 설계 전): 쓰임새는 원본이 작게 고정된 VM · 모니터 없는 PC(예: 1024x768 → 1600x900). 뷰어 툴바에서 그 모니터가 지원하는 모드 목록 중 고른다(제어 세션만). 세션 중에만 바꾸고 **세션이 끝나면 원래대로** — 도우미가 죽거나 PC 가 꺼져도 남지 않게 원래 모드를 디스크에 적어 두고 호스트 앱이 다음 시작 때 복원을 확인한다. 세 OS 모두(Windows `ChangeDisplaySettingsEx` · X11 RandR · macOS `CGDisplaySetDisplayMode`, Wayland 는 포털에 길이 없으면 "지원하지 않음"으로 답한다), Windows 10 · 11 · Server. 해상도가 바뀌면 캡쳐 실행을 새로 시작하고 `Displays` 를 다시 보낸다. 현장 사용자의 창 배치가 흐트러지는 것은 피할 수 없으니 호스트 패널 · 감사 기록에 바뀐 사실을 보인다(호스트 배너는 2026-12-01 에 없앴다). 설계는 §8-N.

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

## 8. 3차 설계(2026-12-09) — 권한 입력 중계 세션이 커밋한 뒤 구현

기준은 공유 트리 작업본의 도우미 파일(그 세션이 2026-12-09 "손을 뗐고 모양을 더 바꾸지 않는다"고 답했다). 구현은 그 커밋 위로 이 브랜치를 올린 뒤에 한다 — 미커밋 사본을 이 브랜치에 떠 오지 않는다.

공통: net ↔ 도우미 메시지(`NetToAgentMessage` · `AgentToNetMessage`)에는 `Unknown` 이 없지만 둘은 늘 같은 판이라(첫 프레임이 앱 버전 일치를 본다) 변형을 더해도 된다 — 더할 때 도우미 `lib.rs` 의 `net_message_yields_to_session_end` 와 `session_guard.rs` 의 `on_net_message`(둘 다 빠짐없는 match)를 같이 고친다. 뷰어 ↔ 호스트 메시지는 지금까지처럼 더하기만 하고, 옛 상대는 `Unknown` 으로 버린다. 뷰어 창으로 가는 새 JSON type 은 `remote-video-decoder.ts` 의 `REMOTE_LINK_JSON_TYPES` 에 넣는다(안 넣으면 `Displays` 처럼 조용히 버려진다 — §7).

### K. 원격 PC 잠그기(input-7 · session-6)

- **무엇**: 뷰어 툴바 [잠그기](지금 잠근다) + "끝나면 잠그기"(세션 한 번짜리 토글, 기본 끔, 저장하지 않는다). 제어 세션만 — 보기 전용 뷰어가 남의 PC 를 잠그는 것은 막는다. 잠그기는 내리는 변경이라 호스트 설정 없이 허용한다(§0-4).
- **와이어**: `HelloAck.canLock: bool`(serde default — 옛 호스트 · 잠글 길이 없는 백엔드는 false → 버튼을 그리지 않는다). `ViewerToHostMessage::LockHost`, `ViewerToHostMessage::LockOnEnd { on }`. net → 도우미: `NetToAgentMessage::LockDesktop`, `SessionEnd { reason, lock }`(lock 은 serde default).
- **net**: `LockOnEnd` 는 세션 상태 하나로 기억한다. 세션이 어떤 사유로 끝나든(`connectionLost` 포함 — 망이 끊겨 자리를 비운 PC 가 바로 그 경우다) 그 값이 `SessionEnd.lock` 으로 간다. `end_agent_session` 이 돌려주는 `locked`(지금 `_locked` 로 버린다)를 감사 한 줄로 남긴다. `LockHost` 는 3초에 한 번(그 밖은 버린다). 보기 전용으로 낮춘 세션(G)은 둘 다 버린다.
- **도우미**: `session_teardown_steps(unattended)` 를 `(unattended || lock)` 으로 — `LockDesktop` · `ConfirmDesktopLocked` 단계는 이미 있다. `lock_desktop` · `desktop_is_locked` 의 "아직 잠그지 않는다" 자리만 채운다:

| OS | 잠그기 | 잠겼는지 |
|---|---|---|
| Windows(10 · 11 · Server) | 도우미에서 `LockWorkStation()` — 도우미는 사용자 세션의 사용자 토큰이다 | 이미 있는 `windows_session_is_locked()`(`WTSSessionInfoEx`), 잠금은 비동기라 2초까지 본다 |
| Linux X11 · Wayland | `loginctl lock-session`(`XDG_SESSION_ID`), 없으면 `xdg-screensaver lock` | `loginctl show-session -p LockedHint` |
| macOS | `login.framework` 의 `SACLockScreenImmediate`(비공개 — dlopen 실패면 `canLock = false`) | `CGSessionCopyCurrentDictionary` 의 `CGSSessionScreenIsLocked` |

- **뷰어**: 커맨드 `remote_viewer_lock_host` · `remote_viewer_lock_on_end`(허용 목록 17 → 19와 그 구조 테스트), 툴바 버튼과 토글, 문구는 카탈로그.
- **잠근 뒤**: Windows 에서 권한 입력 중계가 설치돼 있으면 잠금 화면이 보이고 암호를 칠 수 있다. 없으면 화면이 멈춘다(지금 동작 그대로 — 여기서 고치지 않는다).
- **테스트**: 와이어 왕복 · 옛 형식, `route_viewer_message`(보기 전용 · 낮춘 세션은 버림), 단계 순수 함수(lock → 잠금 단계 포함), `relay_session`(가짜 도우미의 `lockRequested` 표지): 지금 잠그기 · 끝나면 잠그기 · **망이 끊겨 끝난 세션도 잠근다** · 토글을 끄면 안 잠근다.
- **실기 필수**: Windows 11 · 10 · Server(RDP 세션에서 `LockWorkStation` 이 세션을 끊지 않는지), Ubuntu Xorg · Wayland, macOS(비공개 API).

### L. Caps Lock · Num Lock 동기화(input-4)

- **왜**: Lock 키는 지금 그냥 키로 간다. 접속할 때 두 PC 의 상태가 다르면 끝까지 어긋난다(뷰어는 소문자, 원격은 대문자).
- **와이어**: `RemoteInputEvent::LockState { caps: Option<bool>, num: Option<bool> }`(새 변형 — 옛 호스트는 `Unknown` 으로 버린다). Scroll Lock 은 넣지 않는다.
- **뷰어**(`remote-input-capture.ts`): **Lock 키가 아닌** 키의 keydown 에서 `getModifierState("CapsLock" · "NumLock")` 을 읽어 마지막에 보낸 값과 다르면 그 키 **앞에** `LockState` 를 넣는다. Lock 키 자신의 이벤트에서는 읽지 않는다 — 그 키는 그대로 건너가 원격을 뒤집으므로 같이 보내면 두 번 뒤집힌다. 입력 수집이 다시 시작되면(포커스 · 재접속) "보낸 값 없음"으로 되돌린다. 판정은 순수 함수.
- **한쪽만 macOS 일 때**: Caps Lock 이 한/영 전환으로 바뀌는 보정(`MacCapsLockHangulToggle`)과 같은 조건에서 뷰어 net 이 `caps` 를 `None` 으로 지운다. macOS 뷰어는 `num` 을 보내지 않는다.
- **도우미**: 원격의 지금 상태와 다를 때만 그 Lock 키를 한 번 눌렀다 뗀다. 판정 `lock_keys_to_toggle(host, wanted)` 는 순수 함수.

| OS | 읽기 | 맞추기 |
|---|---|---|
| Windows | `GetKeyState(VK_CAPITAL · VK_NUMLOCK) & 1` | 기존 스캔코드 주입(권한 중계가 붙어 있으면 그 길로) |
| X11 | `XkbGetState` 의 locked_mods | XTEST |
| macOS | `CGEventSourceFlagsState` 의 AlphaShift | `IOHIDSetModifierLockState`(키 이벤트로는 안 뒤집힌다), Num 없음 |
| Wayland | 포털에 읽는 길이 없다 | 하지 않는다(무시) |

- **세션이 끝날 때 되돌리지 않는다** — 원격 사용자가 친 결과다.
- **테스트**: TS 판정(Lock 키 이벤트에서는 안 보냄 · 값이 같으면 안 보냄 · 수집 재시작 뒤 다시 보냄), Rust 판정 · 와이어 · 보정(`caps` 지우기), Windows 주입 기록(`recording_inputs`).
- **실기 필수**(입력 동작은 VM 가상 키보드로 잰다): 창 없는 도우미 프로세스에서 `GetKeyState` 의 토글 비트가 최신인지 — 묵은 값이면 읽는 자리를 주입하는 프로세스(권한 중계)로 옮긴다.

### M. 커서 모양 전송(input-1 1단계)

- **지금**: Windows · X11 은 커서를 영상에 그려 넣는다(지연이 붙는다). 그 위에 뷰어 자신의 포인터(화살표 · 작은 점)가 겹쳐 보인다. macOS 호스트는 영상에 커서가 없다.
- **1단계가 하는 것**: 원격 커서의 **모양**을 뷰어로 보내 뷰어 포인터(CSS cursor)가 그 모양(I빔 · 크기 조절 · 손)이 되게 한다. 포인터는 뷰어 PC 가 그리므로 지연이 없다. 위치는 보내지 않는다. 영상에 그려 넣는 것은 그대로 둔다(보기 전용 세션 · 옛 뷰어가 쓴다) — 겹쳐 보이는 것은 지금과 같고, 그것을 없애는 것(제어 세션은 그려 넣지 않기)은 2단계다.
- **통로**: 모양은 캡처 자식이 안다(DXGI `GetFramePointerShape` · XFixes). 캡처 자식의 stdout 은 FLV 뿐이라는 계약을 지키려고 **FLV script 태그(type 18)**에 싣는다 — 도우미는 FLV 를 조각째 넘기기만 하므로 고칠 것이 없고, 권한 중계의 SYSTEM 캡처 자식도 같은 길이다. net 의 `FlvVideoParser` 는 지금 script 태그를 읽고 버린다 → 우리 표식(`gpvC`)으로 시작하는 것만 꺼낸다.
- **태그 본문**(AMF 아님): `gpvC` · 폭 · 높이 · 핫스팟 x · y(u16 LE) · RGBA. 128×128 을 넘는 모양은 보내지 않는다(브라우저가 그보다 큰 CSS 커서를 무시한다). 모양이 바뀔 때만 쓴다(DXGI 는 바뀔 때만 준다 · X11 은 cursor serial). 새 실행의 첫 프레임 앞에 지금 모양을 한 번 쓴다.
- **net → 뷰어**: `HostToViewerMessage::CursorShape { id, image: Option<{ w, h, hotX, hotY, rgba(base64) }> }` — `id` 는 내용 해시, `image` 는 그 세션에서 처음 보내는 id 에만 싣는다(보낸 id 64개 기억, 넘치면 전부 잊고 다시). 초당 10건, 최신 것만(밀린 것은 버린다). 제어 세션에만 보낸다. 커서가 숨겨진 것은 보내지 않는다 — 뷰어 포인터가 사라지면 조작할 수 없다.
- **뷰어**: 뷰어 net 의 호스트발 JSON 상한(10초 50건)과 따로 센다(10초 150건). 창은 id → CSS 문자열을 캐시한다(RGBA → canvas → blob URL · `url(...) hx hy, auto` — CSP `img-src` 에 `blob:` · `data:` 가 이미 있다). 커서 선택(H)에 "원격 모양"을 더해 기본으로 하고, 모양이 한 번도 안 오면(macOS · Wayland · 옛 호스트) 화살표.
- **XOR 커서**(단색 · masked color — I빔): 뒤집는 픽셀은 CSS 로 표현할 수 없다 → 검은 불투명 + 흰 테두리 1px 로 바꾼다.
- **테스트**: script 태그 인코딩 ↔ 파서 왕복 · 크기 상한 · 표식이 다른 script 태그는 계속 버림, net 의 id 캐시 · 초당 상한(순수 함수), TS 의 CSS 만들기, `relay_session`(가짜 도우미가 모양 태그를 섞어 보낸다 → 제어 세션은 받고 보기 전용은 못 받는다).
- **실기 필수**: Windows(I빔 · 크기 조절 · 큰 커서 · HiDPI 배율), X11, 맞춤 배율에서 커서 크기가 어색하지 않은지.

### N. 원격 모니터 해상도 바꾸기

- **무엇**: 제어 세션의 뷰어가 지금 보는 모니터의 해상도를 그 모니터가 지원하는 것 중에서 고른다. 쓰임새는 작게 고정된 VM · 모니터 없는 PC. **세션이 끝나면 원래대로.**
- **정정**: 호스트 배너는 2026-12-01 에 없앴다(§1.2 에 "배너에 보인다"고 적었던 것) → 호스트 패널의 접속 중 줄과 감사 기록에 보인다.
- **와이어**: `RemoteDisplay.modes: Vec<{ width, height }>`(serde default 빈 목록 — 큰 것부터, 32개까지, 지금 주사율 · 색 깊이에서 가능한 것만). `ViewerToHostMessage::SetDisplayMode { displayId, width, height }`. net → 도우미 `SetDisplayMode`, 도우미 → net `DisplayModeChanged { displayId, device, from, to }`. 실패는 알림 `RemoteHostNoticeKind::DisplayModeFailed`.
- **net**: 제어 세션만 · 3초에 한 번. `DisplayModeChanged` 를 받으면 ① `display-restore.json`(net 데이터 폴더 — 모니터별 **처음** 값만 적는다) ② GUI 세션 정보 ③ 감사 한 줄.
- **도우미**: 요청을 방금 다시 센 모드 목록과 대조한다(목록에 없으면 거절 — 순수 함수). 바꾸고 나면 1초 주기 `display_change()` 가 크기 변화를 알아채 `Displays` 재전송과 캡처 재시작을 한다(이미 있는 길). 세션 정리의 `FinishDesktopSession` 단계에서 되돌린다 — 모든 끝(끊김 · 패닉 · 긴급 중지)이 이 단계를 지난다.

| OS | 모드 목록 | 바꾸기 | 되돌리기 |
|---|---|---|---|
| Windows | `EnumDisplaySettingsW` | `ChangeDisplaySettingsExW` — `CDS_UPDATEREGISTRY` 없이(레지스트리에 안 남는 임시 변경) | `ChangeDisplaySettingsExW(device, NULL, …)` = 레지스트리 값으로 |
| X11 | RandR `GetScreenResources` · `GetOutputInfo` | `SetCrtcConfig` | 적어 둔 값으로 |
| macOS | `CGDisplayCopyAllDisplayModes` | `CGDisplaySetDisplayMode`(세션 한정 설정) | `CGRestorePermanentDisplayConfiguration` |
| Wayland | 길이 없다 | — | `modes` 가 비어 뷰어에 메뉴가 없다 |

- **도우미가 죽었을 때**: 세션이 끝났는데 도우미가 되돌렸다고 답하지 않았으면 net 이 도우미 exe 를 `--restore-displays <파일>` 로 한 번 돌린다. net 까지 죽었으면 다음에 호스트 net 이 뜰 때 파일이 남아 있는지 보고 같은 일을 한다. 되돌린 뒤 파일을 지운다.
- **뷰어**: 툴바 모니터 메뉴 아래 해상도 선택(`modes` 가 둘 이상인 제어 세션만), "세션이 끝나면 원래 해상도로 돌아갑니다" 한 줄.
- **한계**: RDP 세션 · 일부 가상 어댑터는 모드가 하나뿐이거나 바꾸기가 실패한다 → 메뉴가 없거나 실패 알림. 그 PC 앞 사용자의 창 배치는 흐트러진다(피할 수 없다 — 그래서 되돌린다).
- **테스트**: 모드 대조 순수 함수, 복구 파일 왕복(처음 값만 남는다), 와이어, 정리 단계에 되돌리기가 있는지, `relay_session`(가짜 도우미 표지: 바꿈 · 세션 끝에 되돌림 · 도우미가 답 없이 죽으면 복구 실행).
- **실기 필수**: gpv-win11 · gpv-win10 · Server(Hyper-V 기본 세션: 1024×768 → 1600×900 → 세션 끝에 복귀, 도우미를 강제로 죽였을 때 복귀), gpv-ubuntu Xorg, macOS.

### 구현 순서와 분배

커밋 뒤 리베이스 → K · L 을 나란히(opus 둘 — 도우미 쪽 파일이 다르다: `desktop_backend.rs` 대 `inject_*.rs`) → M(opus) → N(opus). 넷 다 `wire.rs` · `host.rs` · `host_session.rs` · `remote_viewer_link.rs` · 툴바를 같이 고치므로 M · N 은 앞 것이 끝난 뒤에 시작한다. 각 묶음은 자동 검사까지, 실기 항목은 사용자 확인을 받아 VM 에서(시험 VM 은 다른 세션과 같이 쓴다 — 쓰기 전에 묻는다).

## 9. 3차 결과(2026-12-09) — K · L

main c237756(권한 입력 중계 1 · 2단계) 위로 리베이스한 뒤 구현했다. 앱 화면 · 실기 · e2e 는 하지 않았다. **이 PC 를 실제로 잠그거나 Lock 키를 누르는 코드는 한 번도 실행하지 않았다.**

| 묶음 | 결과 | 설계와 달라진 것 |
|---|---|---|
| K 잠그기 | 뷰어 툴바 [잠그기] · "끝나면 잠그기"(제어 세션 · `HelloAck.canLock`). 도우미 `desktop_lock.rs`(Windows `LockWorkStation` · Linux `loginctl` → `xdg-screensaver` · macOS `SACLockScreenImmediate`), 확인은 2초까지. 감사 기록 `SessionEnded.locked`. 허용 커맨드 17 → 19 | **`SessionEnd { lock }` 대신 `NetToAgentMessage::LockOnEnd { on }`** — 도우미가 스스로 끝내는 세션(캡처 실패 · 종료 신호 · 패닉 · net 이 죽음)에는 `SessionEnd` 가 오지 않아 끝 신호에 실으면 그 길들에서 안 잠긴다. 토글이 바뀔 때마다 도우미로 넘기고, 모든 끝이 지나는 `end_session` 하나가 잠근다. 잠글 수 있는지는 `AgentToNetMessage::LockSupport`. 낮춘(G) 뒤에도 이미 켠 "끝나면 잠그기"는 남는다 |
| L Lock 키 | `RemoteInputEvent::LockState { caps, num }`. 뷰어는 Lock 키가 아닌 keydown 앞에만 넣고, 호스트는 다를 때만 누른다(`lock_keys_to_toggle`). Wayland 는 무시 | **같은 묶음 안의 이중 뒤집기 보정**(`note_injected_key` — [CapsLock 누름, LockState] 가 한 묶음으로 오면 두 번 뒤집힌다). X11 읽기는 `XkbGetState` 대신 `QueryPointer.mask` + `GetModifierMapping`(x11rb 의 xkb 기능을 새로 켜지 않는다). macOS 뷰어의 `num` 은 뷰어 net 이 지운다 |

**검증**(전용 빌드 폴더): gpv-remote-core 92 · net 86 · agent 102(15 ignored), 통합 `relay_session` 39(1 ignored) · `remote_processes` 10, 메인 크레이트 대상 118, tsc 오류 0, `check-remote-frontend.mjs` 210.

**변이 확인(K)**: 망이 끊긴 세션만 잠그지 않게 하면 `a_lock_on_end_session_is_locked_even_when_the_link_drops` 가 빨개진다(가짜 도우미 기록에 마지막 `lockRequested` 가 없다).

**컴파일 미확인**: `#[cfg]` 뒤의 Linux · macOS 코드 전부(K 의 `desktop_lock.rs` linux_* · `desktop_x11/wayland/macos.rs` 잠금 함수 · `macos_sys.rs` 선언, L 의 `inject_x11.rs` · `inject_macos.rs`). Linux 교차 `cargo check` 는 openh264-sys2 의 C 빌드에서 막혔다 → Ubuntu VM 에서 빌드해야 한다.

**실기로만 확인되는 것**: OS 잠금 경로 전부(Windows 11 · 10 · Server/RDP · Ubuntu Xorg · Wayland · macOS)와 2초 안 확인, 창 없는 도우미의 `GetKeyState` 토글 비트가 최신인지(묵으면 읽는 자리를 권한 중계 프로세스로), 권한 중계가 보안 데스크톱에 넣는 동안의 Lock 상태, WebView 별 `getModifierState` 값, 툴바 버튼 · 토글 모습.

**Wayland 세션과 겹치는 자리**(그쪽 미커밋 — 먼저 올라가는 쪽 위로 다른 쪽이 올린다): `desktop_wayland.rs` 는 impl 끝에만 붙였다. `session_guard.rs` 의 `start_session` 에 `LockSupport` 송신 한 줄이 `displays()` 바로 **앞**에 있다(그쪽은 바로 뒤 4줄). agent `lib.rs` 에 `mod desktop_lock;` 과 match 갈래.

### M 결과(2026-12-09) — 커서 모양 전송 1단계

캡처 자식이 모양이 바뀔 때만 FLV script 태그(`gpvC`)로 싣고, net 이 꺼내 `HostToViewerMessage::CursorShape { id, image? }` 로 보낸다(제어 세션만 · 100ms 에 한 번 · 최신 것만 · 픽셀은 id 마다 처음 한 번 · id 64개). 뷰어 창은 RGBA 를 canvas 로 그려 blob URL 커서를 만든다(캐시 64개, 빠질 때 · 닫을 때 revoke). 커서 선택은 "원격 모양(기본) · 화살표 · 작은 점". 영상에 커서를 그려 넣는 합성은 바꾸지 않았다.

- **검사는 세 곳**: 호스트 net(보내기 전) · 뷰어 net(받은 뒤) · 창(그리기 전) — 128×128 이하 · 길이 = w×h×4 · 핫스팟 < w,h.
- **설계와 달라진 것**: 전부 투명한 모양은 보내지 않는다(숨은 커서 표현은 2단계). 바로 앞과 같은 id 는 다시 보내지 않는다. 핫스팟이 그림 밖이면 버리지 않고 안으로 당긴다. 시험 무늬 캡처가 첫 프레임에 4×4 시험 모양을 하나 낸다(e2e 74 는 canvas 픽셀만 봐서 영향 없다 — 돌려 보지는 않았다).
- **검증**: core 98 · net 93 · agent 106(15 ignored), `relay_session` 41 · `remote_processes` 10, 메인 크레이트 대상 118, tsc 오류 0, 프런트 판정 231.
- **변이 확인**: 호스트의 "제어 세션만" 조건을 빼면 `a_view_only_session_gets_no_cursor_shape_on_the_wire` 가 빨개진다(제품 뷰어 net 도 거르므로 날 전선을 직접 보는 테스트로 잰다).
- **컴파일 미확인**: `capture_x11.rs` 의 XFixes → RGBA 변환과 그 테스트.
- **실기로만**: Windows 의 I빔 · 크기 조절 · 큰 커서 · HiDPI 에서 크기와 핫스팟, X11 실제 모양, **릴리스 빌드의 CSP 아래에서 blob URL 커서가 먹는지**(막히면 화살표로 떨어진다 — prod 모드 e2e 대상), 100ms 한도의 체감.

### N 결과(2026-12-09) — 원격 모니터 해상도 바꾸기

제어 세션의 뷰어가 툴바(모니터 선택 옆)에서 해상도를 고른다(`RemoteDisplay.modes` · `ViewerToHostMessage::SetDisplayMode` · 허용 커맨드 19 → 20). 도우미가 방금 다시 센 목록과 대조해 바꾸고, 곧바로 `display_change()` 길로 `Displays` 재전송과 캡처 재시작을 한다. 세션이 끝나면 처음 값으로 되돌린다. 호스트 패널의 접속 중 줄에 "해상도 바뀜: A → B", 감사 한 줄.

- **되돌리기 세 겹**: ① 도우미의 끝 정리 단계 `RestoreDisplayModes`(캡처 중지 뒤 · `FinishDesktopSession` 앞 — 모든 끝이 지난다) ② 도우미가 답 없이 죽으면 net 이 `display-restore.json`(모니터별 처음 값만, 임시 파일 + rename)을 보고 도우미 exe 를 `--restore-displays` 로 한 번 돌린다 ③ net 까지 죽었으면 다음 호스트 net 시작 때(접속을 받기 전) 남은 파일로 되돌린다. Windows 는 레지스트리에 안 남는 임시 변경이라 재부팅만으로도 돌아온다.
- **Windows 만 넣었다.** X11(RandR) · macOS 는 이 PC 에서 컴파일조차 확인할 수 없는 화면 설정 API 라 넣지 않았다 — `modes` 가 비어 뷰어에 메뉴가 없다. Wayland 는 설계대로 없다. **세 OS 지원은 남은 일이다**(Ubuntu VM · Mac 에서 빌드하며 넣는다).
- **설계와 달라진 것**: 되돌리기는 별도 단계(`RestoreDisplayModes`)로. 메뉴는 지금 색 깊이만 · 주사율은 OS 에 맡김 · 회전된 모니터는 빈 메뉴. 모르는 id · 3초 안의 거듭된 요청은 net 이 바로 `DisplayModeFailed` 를 돌려준다(뷰어 메뉴가 지금 값으로 돌아오게). 남은 복구 파일은 한 번 시도한 뒤 실패해도 지운다. `desktop_wayland.rs` 의 `RemoteDisplay` 리터럴 3곳에 `modes: Vec::new()` 를 넣었다(필드가 늘어 피할 수 없었다 — Wayland 세션의 미커밋 변경과 겹칠 수 있다).
- **알려진 틈**: OS 호출은 성공했는데 그 결과를 net 에 보내기 전에 도우미가 죽으면 그 변경은 복구 파일에 남지 않는다(재부팅으로는 돌아온다).
- **검증**: core 104 · net 96 · agent 111(15 ignored), `relay_session` 45 · `remote_processes` 12, 메인 크레이트 대상 118, tsc 오류 0, 프런트 판정 238.
- **변이 확인**: 도우미의 되돌리기 단계를 비우면 3개(망 끊김 · 세션 가드 · 도우미 강제 종료), net 의 답 없는 끝 복구를 막으면 2개가 빨개진다.
- **이 PC 의 실제 해상도는 한 번도 바꾸지 않았다**(모드 열거만 불렀다). 실기 필수: gpv-win11 · gpv-win10 · Server 의 Hyper-V 기본 세션에서 1024×768 → 1600×900 → 세션 끝 복귀, 도우미 · net 을 강제로 죽였을 때 복귀, RDP 세션에서 메뉴가 숨는지, 바꾼 뒤 캡처가 새 크기로 뜨는지.

## 10. 4차 설계(2026-12-10) — 커서 2단계(P) · 해상도 바꾸기의 X11 · macOS(Q)

격리 워크트리 `remote-followup` 에서 한다(로그온 화면 세션이 main 에서 같은 크레이트를 고치는 중이다). 순서는 P → Q — 둘 다 도우미 크레이트를 고치고 Q 가 우분투 VM 에서 Linux 빌드를 돌리며 P 의 Linux 코드(`capture_x11.rs`)도 같이 확인한다.

### P. 커서 2단계 — 영상에 커서를 그리지 않기 · 숨은 커서

- **지금(1단계)**: 뷰어 포인터가 원격 모양이 됐지만 호스트는 여전히 커서를 영상에 그려 넣는다 → 제어 세션에서 커서가 둘로 보인다(내 포인터 + 늦게 따라오는 영상 속 커서).
- **규칙**: 영상 속 커서가 필요한지는 **뷰어의 커서 선택**이 정한다. "원격 모양" = 내 포인터가 곧 원격 커서다 → 영상에 그리지 않는다. "화살표" · "작은 점" = 영상 속 커서가 원격 모양을 알려 주는 유일한 길이다 → 지금처럼 그린다. 보기 전용 세션은 언제나 그린다(뷰어 포인터를 쓰지 않는다).
- **알고 넘어가는 한계**: "원격 모양"에서는 그 PC 앞 사람이 움직이는 커서가 보이지 않는다(위치를 보내지 않는다). 그것을 봐야 하면 "작은 점"을 고른다 — 툴바 선택의 설명(title)에 적는다. 위치 전송 · 뷰어가 그리는 원격 커서는 하지 않는다.
- **와이어**(더하기만):
  - `ViewerToHostMessage::Hello.hideVideoCursor: bool`(serde default false) — 첫 캡처부터 맞게 띄우려고 Hello 에 싣는다(따로 보내면 첫 `CaptureStart` 뒤에 닿아 재시작 관문 1초만큼 첫 화면이 늦는다).
  - `ViewerToHostMessage::VideoCursor { on }` — 세션 도중 선택을 바꿨을 때. 옛 호스트는 `Unknown` 으로 버린다(지금처럼 그린다).
  - `HostToViewerMessage::CursorShape.hidden: bool`(serde default false, false 면 싣지 않는다) — 원격 커서가 숨었다. 이때 `image` 는 없다.
  - net → 도우미 `CaptureStart.cursor: bool`(영상에 그리는가). 캡처 자식 인자 `--no-cursor`(없으면 그린다 — 기존 인자 문자열 테스트가 그대로 남는다).
  - FLV script 태그 `gpvC` 의 폭 · 높이 0 = 숨음(RGBA 없음).
- **호스트 net**: 세션 상태 `video_cursor`(기본 true). 제어 권한이 난 세션이고 `hideVideoCursor` 였으면 false 로 시작한다. `VideoCursor { on }` 은 제어 세션만 듣고(`may_control`), 값이 바뀌면 캡처 중일 때 `restart_capture`(관문을 지난다). **보기 전용으로 낮추면(G) true 로 되돌리고 다시 띄운다** — 낮춘 뷰어는 포인터를 잃는다. 숨음은 모양과 같은 문(`HostCursorShapeGate` — 100ms · 최신 것만 · 제어 세션만)을 지난다. 숨음 뒤에 오는 모양은 바로 앞과 같은 id 여도 다시 보낸다.
- **도우미**: `CaptureStart` 의 `cursor` 가 false 면 후보 인자 끝에 `--no-cursor` 를 붙인다(`capture_spec_with_peak_boost` 와 같은 자리 · 같은 꼴의 순수 함수). 캡처 자식:

| 원본 | `--no-cursor` | 숨음 판정 |
|---|---|---|
| DXGI | 섞기를 건너뛴다. 포인터가 움직인 것만으로는 새 프레임을 만들지 않는다(그릴 것이 없다 — 비트레이트를 아낀다). 모양 수집은 그대로 | `PointerPosition.Visible` 이 false 가 됨(다른 모니터로 나간 것도 포함) → 숨음 태그, 다시 보이면 지금 모양을 다시 싣는다 |
| X11 | XFixes 로 모양은 계속 읽되 프레임에 섞지 않고 밑그림 저장도 하지 않는다. 커서 이동은 프레임 변화로 치지 않는다 | 전부 투명한 그림 → 숨음 태그 |
| PipeWire · macOS · 시험 무늬 | 인자를 받고 무시한다(커서를 직접 그리지 않는다) | 없다 |

- **SYSTEM 캡처(권한 입력 중계 · 로그온 자식)**: 인자 모양 검사는 `input_relay_windows.rs` 의 `relay_capture_args_refusal` 한 곳이다 — `parse_native_capture_args` 로 풀어 `to_child_args()` 가 받은 인자와 같을 때(정규형)만 받는다. 그래서 `--no-cursor` 는 `NativeCaptureArgs` 의 필드 · 파서 · `to_child_args` **세 곳에 같이** 넣는다(한 곳이라도 빠지면 UAC · 잠금 화면 · 로그온 화면의 캡처가 "not in their canonical form" 으로 말없이 거절된다). 그 검사를 느슨하게 하지 않는다. `--no-cursor` 가 붙은 정규형이 통과한다는 단언을 그 파일의 테스트에 하나 더한다.
- **뷰어**: 창이 접속할 때 지금 커서 선택을 넘긴다(`remote_viewer_connect` 의 선택 인자 `video_cursor` — 자동 재접속 · 인계 재접속도 같은 길) → 뷰어 net 이 제어를 청하는 접속에만 `hideVideoCursor` 로 싣는다. 선택을 바꾸면 `remote_viewer_video_cursor(session_id, on)`(허용 목록 20 → 21) → `VideoCursor`. 판정 `remoteViewerWantsVideoCursor(shape) = shape !== "remote"` 는 순수 함수. `hidden` 이 오면 "원격 모양"의 포인터를 작은 점으로 바꾼다(포인터가 사라지면 조작할 수 없다) — 다음 모양이 오면 그 모양으로.
- **테스트**: 와이어 왕복 · 옛 형식(필드 없는 Hello = 그린다), `route_viewer_message`(보기 전용 · 낮춘 세션은 `VideoCursor` 를 버린다), 인자 순수 함수 · 정규형, FLV 숨음 태그 왕복, 문(gate)의 숨음 → 같은 id 재전송, TS 판정 · 숨음 CSS, `relay_session`(가짜 도우미가 `CaptureStart` 의 `cursor` 를 기록에 남긴다): 제어 + 숨김 청함 → **첫 캡처부터 false 이고 캡처 시작이 한 번뿐** · 보기 전용이 청해도 true · 도중에 바꾸면 새 값으로 다시 띄움 · 낮추면 true 로 돌아옴.
- **변이 확인**(조용히 깨지는 길): "보기 전용은 언제나 그린다"를 빼면 빨개지는 테스트가 있어야 한다 — 깨져도 보기 전용 뷰어의 화면에서 커서만 말없이 사라진다.
- **실기 필수**: Windows(커서가 하나로 보이는지 · 입력 중 숨는 포인터가 점이 되는지 · 다른 모니터로 나갔을 때 · UAC/잠금 화면의 SYSTEM 캡처), X11, 선택을 바꿀 때 화면이 끊기는 길이.

### Q. 해상도 바꾸기 — X11(RandR) · macOS

N 의 계약(`RemoteDisplay.modes` · `set_display_mode` → `DisplayModeSet { device, from, to }` · `restore_display_modes(entries)` · `--restore-displays`)은 그대로다. net · 뷰어 · 와이어는 고치지 않는다 — 백엔드 둘만 채운다. Wayland 는 그대로 길이 없다.

**X11** (`displays_x11.rs` · `desktop_x11.rs`)

- **대상**: RandR 모니터(1.5)가 **출력 하나**로 이뤄져 있고 그 출력의 CRTC 가 회전 · 반사 없이 켜져 있을 때만 메뉴를 싣는다(그 밖은 빈 메뉴). RandR 1.5 가 없으면 빈 메뉴.
- **모드 목록**: `GetScreenResourcesCurrent`(하드웨어를 다시 캐묻지 않는다 — 1초 틱에서도 싸다)의 모드 표 ∩ `GetOutputInfo.modes`, 인터레이스 · 더블스캔은 뺀다. 지금 값은 CRTC 의 모드. `display_mode_menu` 로 정리한다(Windows 와 같은 함수).
- **같은 크기의 모드가 여럿**(주사율): 지금 주사율에 가장 가까운 것, 같으면 `GetOutputInfo` 가 먼저 내놓은 것(선호 순서). 순수 함수.
- **바꾸기**: 서버를 잡고(`GrabServer`) ① 루트 크기를 옛 · 새 배치를 다 담는 크기로 키운다(`SetScreenSize`) ② `SetCrtcConfig`(자리 · 회전 · 출력은 그대로, 모드만) ③ 루트 크기를 새 배치의 테두리 상자로 맞춘다 ④ 놓는다. 이 순서면 CRTC 를 끄지 않고도 "화면보다 큰 CRTC"가 생기지 않는다. 루트의 mm 크기는 DPI 를 그대로 두게 계산한다(xrandr 와 같다 — 순수 함수). `GetScreenSizeRange` 를 넘으면 거절. `SetCrtcConfig` 의 답이 Success 가 아니면 ①을 되돌리고 Err. 다른 모니터의 자리는 옮기지 않는다(xrandr `--output X --mode M` 과 같다).
- **장치 이름**(`DisplayModeSet.device` · 복구 파일): 모니터 이름(아톰의 글자 — `Virtual-1` · `DP-1`).
- **되돌리기**: 적어 둔 처음 크기로 같은 길을 한 번 더 간다(`display_modes_to_restore` 가 고른 것만). X11 의 변경은 Windows 와 달리 저절로 돌아오지 않으므로 복구 파일이 유일한 안전망이다. `--restore-displays` 는 세션 백엔드 없이 환경 변수의 `DISPLAY` 로 붙는다(`x11_display_for_session` — Wayland 세션이면 할 일이 없다).
- **테스트**: 순수 함수(모드 고르기 · 루트 크기와 mm · 키우기/줄이기 순서), **Xvfb 통합**(테스트만의 가상 서버 — `RRCreateMode` + `RRAddOutputMode` 로 작은 모드를 하나 붙이고: 메뉴에 둘이 뜬다 → 바꾼다 → 모니터 · 루트 크기가 줄었다 → 되돌린다 → 처음 크기). 지금 쓰는 화면(`$DISPLAY`)의 모드는 읽기만 한다.

**macOS** (`displays_macos.rs` · `desktop_macos.rs` · `macos_sys.rs`)

- **모드 목록**: `CGDisplayCopyAllDisplayModes`(옵션 NULL) 중 `CGDisplayModeIsUsableForDesktopGUI` 인 것의 **픽셀** 크기(`RemoteDisplay` 의 크기가 픽셀이다). 지금 값은 `CGDisplayCopyDisplayMode`.
- **같은 픽셀 크기의 모드가 여럿**: 지금 모드와 배율(픽셀 ÷ 포인트)이 같은 것 → 주사율이 가까운 것. 순수 함수.
- **바꾸기**: `CGDisplaySetDisplayMode(id, mode, NULL)` — 부른 프로세스가 사는 동안만 가는 변경이다(프로세스가 끝나면 OS 가 영구 설정으로 되돌린다) → 도우미가 죽어도 저절로 돌아온다.
- **되돌리기**: 세션이 바꾼 것이 있으면 `CGRestorePermanentDisplayConfiguration()`. `--restore-displays` 도 같은 호출(이미 돌아와 있으면 아무 일도 없다).
- **장치 이름**: 디스플레이 번호의 십진 글자.
- **테스트**: 모드 고르기 순수 함수, 이 Mac 의 모드 읽기(읽기만). **이 PC 에서는 컴파일도 못 한다** — CI 의 macOS 빌드가 첫 확인이다.

**공통**: `display_layout.rs` 의 `#[cfg_attr(not(windows), allow(dead_code))]` 5줄을 지운다(이제 세 OS 가 쓴다). 테스트 백엔드(`recording_inputs`)는 Windows 처럼 바꾸기를 거절한다.

**실기 필수**: gpv-ubuntu Xorg 세션(GNOME — mutter 가 바깥의 RandR 변경을 받아들이는지 · 세션 끝 복귀 · 도우미 강제 종료 뒤 net 의 복구), macOS(Retina 내장 패널 · 외장 모니터 · 권한 창이 뜨는지).

## 11. 4차 결과(2026-12-10) — P · Q

워크트리 `remote-followup` 에서 구현하고 main 끝(뷰어 [끊기] 수정 8ea8407 포함) 위로 충돌 없이 리베이스했다. 앱 화면 · 실기 · e2e 는 하지 않았다. **이 PC 의 실제 화면은 캡처하지도 해상도를 바꾸지도 않았다.**

### P 결과 — 커서 2단계

뷰어의 커서 선택이 "원격 모양"인 제어 세션은 첫 캡처부터 `--no-cursor` 로 뜬다(`Hello.hideVideoCursor` → `host_session_draws_video_cursor` → `CaptureStart.cursor`). 도중에 선택을 바꾸면 `VideoCursor { on }` 으로 다시 띄운다. 원격 커서가 숨으면 `CursorShape.hidden` 이 가고 "원격 모양"의 포인터가 작은 점이 된다. 허용 커맨드 20 → 21(`remote_viewer_video_cursor`).

- **설계와 달라진 것**: 숨음은 새 종류를 만들지 않고 `FlvCursorShape` 의 0×0 표식으로 흐른다(도우미 링크 · 분리기를 고치지 않는다). 숨음 태그는 영상에 커서를 그리는 실행에서도 나간다 — 뷰어는 "원격 모양"일 때만 점으로 바꾸므로 해가 없다. DXGI 는 `--no-cursor` 여도 보임 · 모양이 바뀌면 프레임을 하나 만든다(태그가 프레임에 실려 간다) — 위치만 바뀐 것은 만들지 않는다. 화살표 ↔ 점 사이의 변경은 호스트로 보내지 않는다(영상 속 커서가 그대로다). `CaptureStart.cursor` 는 true 면 싣지 않아 옛 JSON 과 같다.
- **DXGI 의 숨음**: 포인터 위치를 한 번이라도 받은 뒤의 `Visible = false` 만 숨음으로 친다(받기 전은 모르는 것). 그래서 마우스가 없어 커서가 처음부터 숨은 PC 는 첫 프레임에서 숨음이 가고 뷰어 포인터가 점으로 시작할 수 있다 — 실기에서 본다.
- **검증**(Windows): core 133 · net 108 · agent 202(15 ignored) · `fake_agent_process` 9 · `relay_session` 53(1 ignored) · `remote_processes` 12 · 메인 크레이트 대상 117 · tsc 오류 0 · 프런트 판정 308. 구현 중 `relay_session` 의 파일 전송 취소 테스트가 한 번 실패했다(알려진 간헐 — 다시 돌려 통과, 합친 판 회차는 통과).
- **검증**(우분투 VM): 도우미 크레이트 `check` 두 기능 조합 통과 · lib 177(9 ignored) · `x11_capture_process` 통과. 경고 8건은 전부 `logon_service_plan.rs`(이번 변경 밖).
- **변이 확인**: `host_session_draws_video_cursor` 에서 "보기 전용은 언제나 그린다"를 빼면 셋이 빨개진다 — `only_a_control_session_can_hide_the_cursor_in_the_video` · `a_view_only_session_draws_the_video_cursor_even_when_the_viewer_asks_to_hide_it` · `a_control_viewer_that_hides_…_drawn_again_when_lowered`.
- **실기로만**: Windows 에서 커서가 하나로 보이는지 · 입력 중 숨는 포인터가 점이 되는지 · 다른 모니터로 나갔을 때 · 마우스 없는 PC · UAC/잠금 화면의 SYSTEM 캡처에 `--no-cursor` 가 통과하는지(단언은 있다), X11, 선택을 바꿀 때 화면이 끊기는 길이(재시작 관문 1초).

### Q 결과 — 해상도 바꾸기 X11 · macOS

- **X11**: 설계의 순서(루트 키우기 → `SetCrtcConfig` → 루트 맞추기, 서버를 잡은 채)가 그대로 통했다. Xvfb 는 `RRCreateMode` + `RRAddOutputMode` 로 붙인 모드로의 전환을 받아 준다 — 통합 테스트 `a_virtual_x_server_changes_a_monitor_mode_and_restores_it` 가 1280×720 → 800×600 → 복귀를 실제로 지나며 키우기 · 줄이기 양쪽을 다 밟는다. 서버 잡기는 가드(`X11ServerGrab`)가 Drop 에서 놓는다.
- **설계와 달라진 것**: 새 배치가 `GetScreenSizeRange` 의 최소보다 작으면 거절하지 않고 최소로 맞춘다(xrandr 와 같다 — 거절하면 그 모드는 메뉴에 떠도 늘 실패한다). 최대를 넘을 때만 거절. mm 는 연결할 때 받은 화면 값으로 DPI 를 유지하고, 서버가 0 을 알리면 96 DPI. `GetOutputInfo` · `GetCrtcInfo` 가 Success 가 아니거나 CRTC 의 모드가 자원 표에 없으면 빈 메뉴.
- **macOS**: `CGDisplaySetDisplayMode` · `CGRestorePermanentDisplayConfiguration`. 되돌릴 디스플레이가 하나라도 있을 때만 한 번 부른다. 회전된 디스플레이는 따로 거르지 않았다. **컴파일하지 못했다** — CI 의 macOS 빌드가 첫 확인이다(K · L 의 macOS 코드와 같은 처지).
- **변이 확인**: X11 되돌리기에서 실제 전환 호출을 빼면 통합 테스트가 빨개진다(되돌린 뒤 800×600 으로 남는다).
- **실기로만**: gpv-ubuntu 의 GNOME Xorg 세션(mutter 가 바깥의 RandR 변경을 받아들이는지 · 세션 끝 복귀 · 도우미를 강제로 죽인 뒤 net 의 `--restore-displays`), 모니터 여럿인 배치, macOS(Retina 내장 · 외장 · 권한 창).
