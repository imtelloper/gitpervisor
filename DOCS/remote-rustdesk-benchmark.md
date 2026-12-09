# 원격 데스크톱 — RustDesk 비교 분석

> 2026-12-09. **상태: 분석만 — 구현 없음.** 비교 대상은 RustDesk(`F:\rustdesk`, 2026-12-07 커밋 `634e41c45`)와 이 저장소 작업 트리(2026-12-09)다.
>
> **방법**: 영역 4개(화면 파이프라인 · 연결/보안 · 입력/디스플레이 · 세션 부가기능/UX)마다 RustDesk 코드 분석 → 격차 분석(도입 후보 원안) → 반증 검증(근거를 다시 읽어 원안의 RustDesk 서술 · 우리 서술 · 우선순위를 고침) 순서로 했다. 이 문서는 **반증 검증 결과를 최종으로** 삼는다 — 고친 후보는 고친 제안과 고친 우선순위로 싣고, 틀린 원안 서술은 고쳐서 싣는다. 검증자가 찾은 누락 후보는 "검증 단계 추가"로 표시했다.
>
> **정적 코드 비교다. 실측 벤치는 하지 않았다.** 수치는 코드 상수와 우리 기존 실측(설계서 · 캡처 설계서의 표)에서 왔다. 재지 않은 값은 `[가정]` 또는 "추정"으로 남겼다.
>
> **AGPL 주의**: RustDesk는 AGPL-3.0이다. 코드를 옮기지 않고 아이디어 · 파라미터만 참고한다(설계서 부록 B와 같은 원칙).
>
> 표기
> - 설계서 = `DOCS/remote-desktop-design.md`, 캡처 설계서 = `DOCS/remote-native-capture-design.md`, 파일 설계서 = `DOCS/remote-file-transfer-design.md`. "설계서 1318" 은 설계서의 줄 번호다.
> - 우리 경로 줄임: `agent/` = `src-tauri/remote/agent/src/`, `net/` = `src-tauri/remote/net/src/`, `core/` = `src-tauri/remote/core/src/`. 그 밖은 저장소 상대 경로.
> - RustDesk 경로는 "RustDesk `src/...:줄`" 로 적는다.
> - 우선순위: P1 = 다음 작업으로 권장, P2 = 할 가치가 있음, P3 = 요구가 생기거나 선행 조건이 풀리면. 노력: S(하루 안) · M(며칠) · L(1~2주) · XL(그 이상). 종류: performance · reliability · security · ux · feature.

---

## 0. 한눈에

### 0.1 상위 추천

P1 전부와, 노력 대비 효과가 큰 P2 몇 개다. 순서는 권장 착수 순서에 가깝다.

| ID | 제목 | 종류 | 노력 | 대상 OS | 한 줄 효과 |
|---|---|---|---|---|---|
| video-4 | 사다리 기준선이 정지 화면 0 표본으로 굳는 결함 수정 | reliability | S | 세 OS | 중계 · 원거리 링크에서 한 번 내려간 화질 단이 다시 올라온다 |
| conn-2 | 접속 단계별 시간 · 경로 전환 · QUIC 통계 로그 | reliability | S | 세 OS | "느리다 · 직결 안 된다"를 로그 한 묶음으로 가른다. conn-3 · 4 · 5 측정의 바탕 |
| conn-1 | 뷰어가 Ping을 보내 연결 정지 감지 · "연결 불안정" 표시 | ux | S | 세 OS | 끊김을 0~30초 대신 약 2.5초 `[가정]` 안에 알린다. 호스트 변경 없음 |
| session-3 | 호스트 전역 긴급 중지 단축키(설계 §5.4, 미구현) | security | S | Win · macOS · X11 | 배너를 없앤 뒤 호스트 앞 사람이 원격 조작을 끊는 확실한 수단 |
| video-2 | VideoAck에 "실제로 그린 프레임" 싣기 + 느린 디코더 따라잡기 | performance | M | 세 OS | 뷰어 디코드 병목을 호스트 사다리가 수 초 안에 본다(§14-A70 해소) |
| video-13 | 소프트웨어(OpenH264) 경로의 정지 직후 화질 보정 — 검증 단계 추가 | ux | S~M(추정) | X11 · macOS · GPU 없는 Windows | 스크롤이 멈춘 뒤 흐린 마지막 장이 그대로 남는 문제 해소 |
| input-1 | 커서 모양 채널(0단계 CSS 커서 → 1단계 모양 전송) | ux | L | Win · X11 호스트 / 세 OS 뷰어 | 이중 커서 제거, 원격 커서 모양이 지연 없이 보인다 |
| session-2 | autoApprove 호스트에 뷰어 자동 재접속 | reliability | M | 세 OS | Wi-Fi 끊김 · 절전 복귀 뒤 버튼 없이 화면이 돌아온다 |
| video-1 | 송신 혼잡을 캡처 자식이 알게 하기(QUIC 창 축소 → 필요하면 크레딧) | performance | L | 세 OS | 혼잡 때 종단 지연 상한을 "120프레임 + QUIC 버퍼"에서 "K장 + 작은 버퍼"로 `[가정]` |
| video-5 | Linux Wayland 호스트(포털 + PipeWire) | feature | XL | Linux | Ubuntu 기본 세션에서 원격 받기가 된다 |
| session-15 | 뷰어 통계에 품질 단 · 인코더 · boost 표시(새 메시지 없이) | ux | S | 세 OS | 흐림 원인을 뷰어 화면만으로 가른다 |
| session-1 (1단계) | 올리기의 파일별 stat RPC 없애기 | performance | S | 세 OS | 작은 파일 올리기의 RPC 50/s 상한이 파일 수가 아니라 폴더 수에 걸린다(SSH 경로도 이득) |
| input-7 · session-6 | `lock_desktop` 구현 + [잠그기] 버튼 + "끝나면 잠그기" 탭 토글 | security | S + M | 세 OS(Windows 먼저) | 원격 작업 뒤 호스트가 풀린 채 남지 않는다. M2 무인 접속의 필수 단계가 채워진다 |
| session-4 | 유휴 자동 끊김(T14 · Q12 미구현분) | security | S | 세 OS | 방치된 제어 세션의 노출 시간을 묶는다 |
| input-4 | Caps Lock / Num Lock 상태 동기화 | reliability | M | 세 OS | 접속 직후 대소문자 · 숫자패드 오입력과 비밀번호 실패를 막는다 |
| video-3 | 재시작 없는 키프레임 요청 · 비트레이트 · fps 변경 | performance | M | Windows(MFT) · OpenH264 세 OS | 단 변경 · 디코더 복구 때 0.3~0.6초 끊김과 큰 IDR 제거 |

### 0.2 먼저 잴 것

검증자가 "구현 전에 계측부터"라고 한 항목이다. 대부분 conn-2 로그와 기존 계측으로 잴 수 있다.

| 후보 | 잴 것 | 판단 |
|---|---|---|
| video-1 | 큐 가득으로 인한 재시작 빈도, 혼잡 중 `latest_ts − acked_ts` 분포, 프레임 한 장의 `write().await` 소요 | QUIC 창 축소만으로 사다리가 빨리 반응하면 크레딧은 넣지 않는다 |
| video-3 | NVIDIA CBR + QvS 33 조합의 정지 누적 · 첫 IDR · 스크롤 PSNR(캡처 설계서 표 7 형식) | 표 6은 QvS 0에서만 잰 값이다 |
| video-13 | 기존 `openh264_refines_a_still_picture`(`agent/h264_openh264.rs:199-232`, `#[ignore]`)로 같은 그림 반복 시 PSNR 상승 · 수렴 장 수 | 오르지 않으면 저QP IDR · 강제 intra 안을 잰다 |
| video-5 | GNOME에서 SPA damage 메타가 실제로 오는지 | 오기 전까지 memcmp 유지 |
| video-7 | update-test VM(Server · 10)에 RDP로 로그인한 세션에서 지금 빌드의 DXGI 캡처 종료 코드(§14-A48) | DXGI가 실제로 거부되고 사용자가 RDP를 범위에 넣을 때만 GDI 후보 |
| video-8 | Windows HDR을 켠 모니터에서 지금 빌드 화면이 바래는지 | 바래지 않으면 할 일 없음 |
| video-11 | 단 상한을 화소 수 비례로 줄일 표(표 5 · 7의 스크롤 kbps) | — |
| conn-3 | clumsy · `tc netem`(RTT 50ms, 손실 1%/3%, 10Mbps)에서 Cubic vs BBRv3: 전송 Mbps, 도착 지연 p95, StepDown 횟수, 파일 처리량 | 이기는 쪽만 기본값 |
| conn-4 | 세션 중 호스트 UDP를 막았을 때 마지막 영상 도착 → 릴레이로 재도착까지 | 3초를 넘으면 경로 keepalive · idle을 낮춘다 |
| conn-5 | 절전 복귀 뒤 `home_relay_status`가 connected로 돌아오기까지 | 랜선 · Wi-Fi 전환은 iroh netmon이 이미 처리한다 |
| input-8 | 입력 묶음 invoke 왕복 p95, 500ms 유실 대기 횟수(6ec7fc4 계측에 덧붙임) | 왕복이 수 ms를 넘거나 유실이 관측될 때만 seq 재정렬 |
| input-1 | WebView2 · WebKitGTK의 CSS 커서 크기 상한(약 128px, 추정)과 DPI 처리 | prod 모드 e2e로 computed cursor 단언 |
| input-3 | 작업 스케줄러가 띄운 SYSTEM 프로세스에서 `SendSAS` 성공 여부(격리 VM) | — |
| input-10 | `WDA_EXCLUDEFROMCAPTURE` 최상위 창이 시작 메뉴 · 알림 · 항상 위 · 승격 창에 덮이는지(격리 VM) | 덮이면 범위 축소 또는 포기 |
| conn-6 · session-2 | 승인 대기 중 60초 시간 초과가 거절로 세어지는지(Q32) — `net/host.rs` 거절 계수 경로 | 자동 재시도 설계의 전제 |
| session-1 (2단계) | 1단계 적용 뒤 작은 파일 처리량 | 부족할 때만 동시 전송 |

### 0.3 추천 도입 순서(의존 관계)

1. **바로 할 수 있는 결함 수정 · 진단**: video-4, conn-2, conn-1(앱 RTT가 conn-2 로그에 들어간다), session-15 (1)(이미 오는 `rung` 표시).
2. **측정**: 0.2 표. conn-2가 conn-3 · conn-4 · conn-5의 계측 도구다.
3. **화면 파이프라인**: video-2 → video-1(측정 → QUIC 창 축소 → 필요하면 stdin 크레딧 줄) → video-3(video-1의 stdin 제어 줄 위에 `K` · `B` · `F` 명령). video-13은 독립.
4. **커서**: input-1 0단계 → 1단계. 2단계(합성 끄기 · 위치 오버레이)는 input-15(주입 `dwExtraInfo` 표식) 뒤에만, 사용자 결정 후.
5. **잠금**: `lock_desktop` · `desktop_is_locked` 구현(input-7 · session-6 공통) → [잠그기] 버튼(input-7) · "끝나면 잠그기"(session-6) → M2 무인 잠금.
6. **재접속 · 끊김**: session-4(Bye 사유 `idle` — 자동 재접속 제외 사유) → session-2(autoApprove 한정) → conn-6(일반 호스트로 넓히기, 사용자 결정).
7. **파일 전송**: session-1 1단계 → session-9(폴더 목록 캐시에 크기 · mtime 포함) → session-1 2단계.
8. **M2 무인 접속에 묶인 것**: input-2(보안 데스크톱 추적) → input-3(SendSAS), input-5의 로그온 화면 효과, conn-12(호스트 Ping으로 무인 링크 사망 판정).
9. **macOS 호스트**: video-6(SCK + VideoToolbox), input-14(TIS 메인 스레드) → input-4의 macOS Caps(플래그 방식).

---

## 1. 구조 비교 요약

| 항목 | RustDesk | Gitpervisor |
|---|---|---|
| 프로세스 구조 | 서버 프로세스 안에서 디스플레이마다 스레드로 캡처 · 인코딩(hwcodec 검사만 자식). 설치판은 SYSTEM 서비스, 미설치판은 portable_service가 프레임을 공유 메모리로 복사 · 입력 IPC. 호스트 UI는 CM 창 | GUI ↔ net(인터넷 바이트를 파싱하는 프로세스) ↔ 도우미(agent) ↔ 캡처 자식(도우미 자신의 `--capture` 모드). 자식은 잡 오브젝트 · `PDEATHSIG`로 고아 없이 거둔다. 승격 창 입력만 D-6 SYSTEM 중계로 넘긴다 |
| 전송 | 랑데부 서버(hbbs) + 릴레이(hbbr). TCP 펀칭 · UDP+KCP · IPv6 · WebRTC · 릴레이를 경주, `relay-fallback-delay` 2500ms. KCP 기본 turbo(혼잡 제어 끔) | iroh 1.5.0(QUIC/noq) 하나. 릴레이로 먼저 붙고 같은 연결 안에서 multipath로 직결 전환(로컬 26~44ms). 직결 불가 시 릴레이 TCP 443. 혼잡 제어는 noq 기본 Cubic. 0-RTT 금지 |
| 코덱 | VP8 · VP9 · AV1(소프트웨어), H.264 · H.265(hwcodec — ffmpeg 기반 NVENC · QSV · VAAPI · VideoToolbox). `SupportedDecoding` 교집합 협상, 4:4:4 선택(소프트웨어 VP9/AV1만) | H.264만. Windows는 캡처 어댑터 LUID로 고른 비동기 MFT(GPU 제로카피), 소프트웨어는 OpenH264(ScreenContentRealTime). 후보 `[h264_mf, openh264]`, 실제 첫 프레임 2초 기한으로 세션마다 채택 |
| 캡처 | Windows DXGI(HDR이면 `DuplicateOutput1` FP16 + 톤매핑) + GDI 강등, X11, Wayland(포털 + GStreamer pipewiresrc), macOS `CGDisplayStream`. 변화 판정은 프레임 memcmp | Windows DXGI 레거시 `DuplicateOutput`(변화 판정은 LastPresentTime · 포인터 갱신 메타데이터), X11 XShm + memcmp, macOS `CGDisplayCreateImage` 폴링(약 26ms, 커서 없음). Wayland · GDI 없음 |
| 품질 제어 | VideoQoS가 fps 1~120 연속 조정, 실행 중 `set_quality`로 비트레이트 변경, TestDelay 핑에 RttCalculator 기준선, 클라이언트 디코드 fps 기반 `custom_fps`, 캡처 스레드가 연결 태스크의 dequeue를 기다림 | 3단 사다리(60/30/15fps · 8/4/1.5Mbps, 직결이면 단 0 상한 2배). 판단 신호는 500ms VideoAck의 초과 지연. 단 변경 = 캡처 자식 재시작(0.3~0.6초 끊김). 올리는 재시작은 화면이 1초 멈췄을 때로 미룸 |
| 인증 | ID + 비밀번호(`h1 = SHA256(password‖salt)` 저장 · 재사용), 랑데부 서버 키가 피어 공개키에 서명, 서명 검증 실패 시 확인 창 뒤 비보안 계속 가능. 2FA(TOTP) · 신뢰 기기 토큰 | 사전 페어링 필수. 기기 Ed25519 키 = TLS 1.3 원시 공개키 상호 인증, 서버는 신뢰점이 아님. 페어 목록에 없는 키는 핸드셰이크 전에 refuse. 승인 창(무장 지연) · 기기별 autoApprove. 무인 PIN(PBKDF2)은 M2 미구현 |
| 입력 | 키보드 Map/Translate/Legacy 모드, enigo, rdev grab(LL 훅), Lock 키 키마다 맞춤, 주입 `dwExtraInfo`=100 표식, SYSTEM 서비스가 주입 직전 `try_change_desktop`. 커서 모양 · 위치를 33ms 별도 채널로 | 물리 키 단일 모드(스캔코드 + E0, 배열이 바꾸는 키만 VK 특례). 이동 병합, 키 · 버튼 즉시 전송. 눌린 키 장부는 도우미가 갖고 끊김 · 종료에서 즉시 해제. D-6 중계는 `winsta0\default` 고정. 커서는 영상에 굽는다. 뷰어 Win 키만 LL 훅 |
| 부가기능 | 클립보드 다중 형식(텍스트 · HTML · RTF · 이미지) · 파일 클립보드, 파일 전송(이어받기 · 같은 파일 감지 · 블록 압축), 오디오, 녹화, 채팅, 포트 포워딩, 프라이버시 모드, 가상 디스플레이(IDD), 원격 인쇄, 전체 모니터 보기 | 텍스트 클립보드(128KiB, 포커스된 제어 탭만), 파일 전송 별도 창(받는 쪽이 경로 결정, 휴지통 삭제, `.gpv-part` rename, 호스트 zip), 화면 꺼짐 방지 · 꺼진 화면 깨우기, 숨은 탭이면 호스트 캡처 일시정지, 뷰어 창 격리(허용 커맨드 15개) |

---

## 2. 화면 파이프라인(캡처 · 인코딩 · 코덱 · 품질/지연 제어)

### 2.1 우리 현재 상태

계약은 "캡처 자식의 stdout = FLV에 담긴 H.264" 하나다(설계서 872-, 캡처 설계서 21-51).

- **캡처**: Windows는 DXGI Desktop Duplication(레거시 `DuplicateOutput`, FP16/HDR 없음 — `agent/capture_dxgi_windows.rs:344-421`). 변화는 LastPresentTime과 커서 갱신으로 판정한다(:427-506). `ACCESS_LOST`면 100ms 간격 5회 다시 복제, 잠금 · UAC는 `SOURCE_ACCESS_DENIED`로 끝내고 감독 루프가 같은 후보로 다시 띄운다(:43-44, 508-532, 271-293). GPU 없는 PC는 VIDEO_SUPPORT 없는 장치로 열고 CPU로 축소(:373-386). 커서는 영상에 굽는다(:535-560). GDI 폴백 없음. Linux는 X11(XShm 두 칸 + memcmp + XFixes 커서)만, Wayland 미구현(설계서 1227). macOS는 `CGDisplayCreateImage` 폴링 약 26ms, 커서 없음, 같은 그림이면 1초마다 재전송(`agent/capture_macos.rs:1-16`).
- **인코딩**: Windows 하드웨어는 NV12 텍스처를 그대로 비동기 MFT에 넣는다(GPU 제로카피, `agent/capture_dxgi_windows.rs:717-799`, `agent/h264_mf_windows.rs:187-206`). PeakConstrainedVBR(평균 = 상한×3/4, 버퍼 250ms), GOP 무한, B프레임 0, QualityVsSpeed는 NVIDIA 1440p 이하만 33(`agent/h264_mf_windows.rs:52-60, 96-137`). 정지 직후 보정 장 60장(DxgiStillRefine, `agent/capture_dxgi_windows.rs:49-58, 677-708`). 소프트웨어는 OpenH264(RC Bitrate + 건너뛰기, 무한 GOP — `agent/h264_openh264.rs:22-55`), 2560×1440 상자(`agent/capture_args.rs:107-120`).
- **품질 제어**: 3단 사다리(`agent/capture_args.rs:65-71`), 직결이면 단 0 peak boost(`core/quality_ladder.rs:97-157`). 단 변경은 언제나 자식 재시작(`net/host_session.rs:323-337, 368-390`), 자식 stdin은 `Stdio::null`(`agent/capture_supervisor.rs:347`)이라 실행 중 제어가 없다. 판단 신호는 500ms VideoAck의 "호스트 최신 ts − 뷰어가 받은 ts − 세션 최솟값"(`net/host_session.rs:487-499`). 이 Ack는 뷰어 net이 "GUI에 넘긴 마지막 프레임"으로 만들고 decodeQueue는 늘 0이다(`net/viewer.rs:609-612`, §14-A70). 호스트 송신 대기는 120프레임이고 차면 캡처를 다시 시작한다(`net/host_session.rs:40, 684-688`).
- **뷰어**: WebCodecs + WebGL Lanczos(Windows · macOS, `src/lib/remote-video-decoder.ts:386-423`), 메모리 역압 8MiB(설계서 1092-1124). 복구는 "3초 출력 없음"일 때만 Pause → Resume(:114-119).

### 2.2 우리가 나은 점

- **인코더 채택을 캐시가 아닌 실제 첫 프레임 2초 기한으로 세션마다 정한다.** RustDesk는 GPU 시그니처별 hwcodec 검사 결과를 캐시하고 런타임 실패 때만 지운다. 우리는 로컬 LLM이 VRAM을 채운 뒤 NVENC가 실패해도 곧바로 다음 후보로 내려간다(설계서 886-904 / RustDesk `libs/scrap/src/common/hwcodec.rs:64-110`).
- **Windows 하드웨어 경로가 GPU 제로카피다.** RustDesk의 VRAM 경로는 `enable-hwcodec`과 `enable-directx-capture`를 모두 요구하고(RustDesk `libs/scrap/src/common/codec.rs:863-885`), 아니면 프레임마다 STAGING을 만들어 CPU로 복사한다(RustDesk `libs/scrap/src/dxgi/mod.rs:506-516`). 다만 두 옵션의 기본값은 비어 있는 `hbb_common` 서브모듈에 있어 확인하지 못했다. `vram` 피처로 빌드한 배포판에서는 기본으로 켜져 있을 수 있으므로, "기본값부터 제로카피는 우리만"이라고 말할 수는 없다.
- **정지 직후 화질 보정을 PSNR로 실측해 정했다**(벤더 둘 × 스크롤 폭 × fps). 무거운 실제 장 뒤에만 60장을 넣어 깜빡이는 커서가 보정을 끝없이 부르지 않는다. RustDesk는 코덱 · 백엔드별 고정 횟수다(캡처 설계서 321-493 / RustDesk `src/server/video_service/static_refresh.rs:15-63`). 단 이 장점은 하드웨어 경로에만 있다(video-13).
- **인코더 손잡이를 벤더 · 크기별로 실측해 고정했다.** PeakConstrainedVBR + 250ms 버퍼로 4K 첫 IDR을 160KB 안팎으로 묶었다(`agent/h264_mf_windows.rs:48-60, 93-103`, 캡처 설계서 297-318, 444-453).
- **캡처 · 인코딩을 자식 프로세스로 격리했다.** 드라이버나 MFT가 죽어도 자식만 죽고 다음 후보로 내려간다. RustDesk는 같은 프로세스의 스레드다(캡처 설계서 40-48 / RustDesk `src/server/video_service.rs:298-300`).
- **악성 호스트에 대비한 디코드 방어**: avcC · SPS 끝까지 파싱, 프로파일 · 크로마 · 참조 수 허용 목록, 프레임 안 SPS/PPS 거절, 해상도 상한 이중 검사, 역압 8MiB(`core/avc.rs`, 설계서 1153-1186). RustDesk 클라이언트에 같은 규약 검사가 없는 것으로 보인다(추정 — RustDesk 쪽은 확인하지 않았다).
- **올리는 재시작을 화면이 1초 멈췄을 때로 미루고(최대 10초), 뷰어가 멈춘 동안은 혼잡으로 세지 않는다**(`net/host_session.rs:323-337`, `core/quality_ladder.rs:107-116`).
- **뷰어가 장치 화소에 맞춘 WebGL Lanczos(a=2)로 재표본한다**(`src/lib/remote-video-decoder.ts:386-423, 463-466`).
- **Windows 변화 판정을 DXGI 메타데이터로 한다.** RustDesk의 GDI · X11 · macOS · PipeWire 경로는 프레임마다 전체 memcmp(`would_block_if_equal`, 1080p 약 8MB)를 한다(RustDesk `libs/scrap/src/common/mod.rs:121-130`, `dxgi/mod.rs:554`, `x11/capturer.rs:99`, `common/quartz.rs:55`, `wayland/pipewire.rs:636, 703`).

### 2.3 도입 후보

#### video-4 · 사다리 기준선 학습에서 정지 화면(0) 표본 빼기 — P1(원안 P2) · reliability · S · 세 OS
- **RustDesk**: RttCalculator가 20샘플 창의 앞뒤 최솟값을 비교해, 낮은 값은 바로 따르고 오를 때는 상승분의 절반을 1~50ms로만 반영한다(RustDesk `src/server/video_qos.rs:843-883`). 단 이 값은 영상 ts가 아니라 TestDelay 핑으로 잰 것이라(`video_qos.rs:490`) 우리 신호와 성격이 다르다.
- **우리**: `min_delay`가 모든 표본의 최솟값이다(`core/quality_ladder.rs:110-112`). 정지 화면이면 `delay = latest_ts − last_ts = 0`이다(`net/host_session.rs:494`, 설계서 1291). 그래서 세션 초반 정지 한 번으로 기준선이 0으로 굳고, excess가 원시 지연(≈RTT)이 된다. 중계 RTT 200ms 이상에서 영상을 계속 틀면 "증가분 100ms 미만 20초" 올라가기 조건을 영영 못 채운다(설계서 1272-1276이 막으려던 현상). 경로가 바뀌어도 기준선을 다시 잡지 않는다. 테스트 `stable_200ms_rtt_link_returns_to_rung_zero`(:236-252)는 0 표본을 섞지 않아 이 결함을 못 잡는다(두 시나리오를 합치면 실패할 것으로 추정, 실행하지 않음).
- **제안**: `on_ack_sample`에서 `min_delay` 학습을 `delay_ms > 0`(프레임이 흐르는 중) 표본으로 제한한다. 0 표본은 calm 판정에는 계속 쓴다. 경로 변경(`set_peak_boost_allowed`) 때 `min_delay_ms = None`으로 초기화한다. RustDesk식 "오를 때 절반 · 최대 50ms"는 실측에서 필요할 때만. QUIC RTT를 빼는 원안보다 작고 직접적이다. 벡터 추가: (a) 정지 5초 → RTT 250ms 영상 연속 → 혼잡 → 해소 후 단 0 복귀, (b) 직결→중계 전환 뒤 기준선 재학습. 프레임이 드문 경우(커서 깜빡임 530ms, macOS 1초 재전송) delay가 프레임 간격만큼 뛰는 한계는 주석으로 남긴다.
- **효과**: 중계 · 원거리 링크에서 내려간 단이 다시 올라온다.
- **위험**: 작다. 순수 함수 단위 테스트로 막는다.
- **충돌**: 없음. 설계서 §6.7의 의도를 실제로 지키게 한다.

#### video-2 · VideoAck에 "그린 프레임" 싣기 + 느린 디코더 따라잡기 — P1 · performance · M · 세 OS
- **RustDesk**: 클라이언트가 디스플레이별 디코딩 fps와 큐 길이로 매초 `custom_fps`를 계산해 보내고(RustDesk `src/client/io_loop.rs:1577-1658`), 큐가 `min(min_decode_fps, capacity/2)`를 넘으면 `refresh_video`로 큐를 비우고 키프레임부터 받는다(20회 상한, 10초 간격 — :1660-1676).
- **우리**: Ack는 "GUI에 넘긴 것" 기준이고 decodeQueue는 0(`net/viewer.rs:609-611`). 창이 보내는 `last_drawn` · decodeQueue는 로그에만 쓴다(`src-tauri/src/remote_viewer_link.rs:189-197, 763-764`). GUI가 8MiB까지 받아 두므로 1.5Mbps면 약 40초, 8Mbps면 약 8초분의 밀림을 사다리가 못 본다(§14-A70). 페이지는 멎은 디코더만 판정한다(`src/lib/remote-video-decoder.ts:114-119`).
- **제안**: (1) `core/local_frame.rs`의 `GuiToViewerNetMessage`에 `VideoDrawn { run_id, ts_ms, decode_queue }`를 더하고, `note_finished`가 `last_drawn`이 나아갈 때만 250ms 묶음으로 보낸다. (2) `ViewerVideoProgress`에 "넘긴 것"과 "그린 것"을 따로 두고 `VideoAck.lastTsMs`에 "그린 것"을 싣는다(와이어 필드 그대로). 그리면서 밀리는 뷰어는 `viewer_progressed`(`core/quality_ladder.rs:113`)가 참이라 혼잡으로 잡히고, 멈춘 뷰어는 지금처럼 무시된다. (3) `newestSubmitted − lastDrawn > 300ms [가정]`가 2초 넘게 이어지는 "느린 진행"이면 기존 `onNeedsNewRun`(Pause → Resume)으로 대기열을 버린다(`planRemoteVideoRecovery` 한도 사용). (4) 디코드 fps를 Q28(a) 크기 상자 판단 근거로 쓴다.
- **효과**: 소프트웨어 디코드 · 저사양 GPU · WebKitGTK 뷰어에서 호스트가 수 초 안에 단을 내린다.
- **위험**: 창 최소화 때 Ack가 멈추지만 이미 Pause를 보낸다(설계서 1152). 따라잡기 문턱이 낮으면 재시작이 잦다 — 판정은 순수 함수 + 단위 테스트.
- **충돌**: 없음(설계서 §8.3 1681, §14-A70이 결손으로 적어 두었다).

#### video-13 · 소프트웨어(OpenH264) 경로의 정지 직후 화질 보정 — P1 · ux · S~M(추정) · X11 · macOS · GPU 없는 Windows — 검증 단계 추가
- **RustDesk**: 화면이 멈춘 뒤 같은 그림을 다시 인코딩한다. 하드웨어뿐 아니라 소프트웨어 VP8 `(20,20,20,30)` · VP9 `(40,20,20,20)`에도 횟수 표가 있고, 간격은 100ms에서 시작해 최대 30fps다(RustDesk `src/server/video_service/static_refresh.rs:15-63`, 37-38행).
- **우리**: DxgiStillRefine은 Windows 하드웨어 MFT 루프에만 있다(`agent/capture_dxgi_windows.rs:677-708, 740`). 공용 소프트웨어 루프 `run_bgra_capture_with_openh264`는 원본이 None(안 바뀜)이면 그냥 continue한다(`agent/native_capture.rs:306-311`). X11과 GPU 없는 Windows(`DxgiBgraSource`, `agent/capture_dxgi_windows.rs:853`)가 이 루프를 쓴다. 그래서 상한에 눌려 흐려진 스크롤 마지막 장이 다음 변화까지 남는다. macOS는 1초 재전송(`agent/capture_macos.rs:16, 176-180`)으로 우연히 1fps로만 보정된다. 측정 도구 `openh264_refines_a_still_picture`(`agent/h264_openh264.rs:199-232`, 2026-12-08, `#[ignore]`)는 있으나 결과와 제품 규칙이 설계서에 없다.
- **제안**: (1) 기존 측정을 돌려 OpenH264(ScreenContentRealTime + RC Bitrate + skip)가 같은 그림 반복으로 PSNR을 올리는지, 몇 장에서 수렴하는지 캡처 설계서 §8 표 1 형식으로 남긴다. (2) 오르면 DxgiStillRefine과 같은 규칙(무거운 실제 장 뒤에만, 정해진 장 수, 간격은 루프 눈금 30/15fps)을 공용 루프에 넣는다 — 마지막 BGRA를 보관했다가 원본이 None일 때 `encode_bgra`. macOS 1초 재전송을 이 규칙으로 대체할 수 있는지 함께 본다. (3) 오르지 않으면 정지 1장을 낮은 QP IDR이나 강제 intra로 바꾸는 안을 잰다.
- **효과**: Windows 하드웨어 외 경로에서도 스크롤이 멈춘 뒤 글자가 선명해진다.
- **위험**: OpenH264 건너뛰기 모드가 반복 장을 버리면 효과가 없다(그래서 측정 먼저).
- **충돌**: 없음.

#### video-1 · 송신 혼잡을 캡처 자식이 알게 하기 — P1(원안 P0) · performance · L · 세 OS
- **RustDesk**: VideoFrameController — 캡처 스레드가 이번 프레임을 보낸 모든 연결이 큐에서 꺼냈다는 신호를 300ms 단위로 최대 3000ms 기다린 뒤 다음 프레임을 찍는다(RustDesk `src/server/video_service.rs:1009-1021`). 이 "소비 확인"은 네트워크 전송 완료가 아니라 **연결 태스크의 dequeue**다 — notify가 `stream.send(...).await`보다 먼저 불린다(RustDesk `src/server/connection.rs:1150-1153`). 종단 ack(VideoReceived, :4105-4109)는 웹 클라이언트만 켠다(`video_service.rs:129-131`, `connection.rs:3003`). 결국 상한은 "send await 중 1장 + 채널 1장 + TCP 송신 버퍼"다.
- **우리**: 캡처 프레임을 mpsc(120프레임)에 `try_send`하고 차면 캡처를 통째로 다시 띄운다(새 IDR — `net/host_session.rs:40, 472-474, 684-688`). 60fps면 최대 2초가 쌓인 뒤 반응한다. 사다리는 "증가분 600ms 2초 유지"에야 내려간다(`core/quality_ladder.rs:15-19`). 자식 stdin은 null(`agent/capture_supervisor.rs:347`)이라 자식은 혼잡을 모르고 정해진 fps로 찍는다. `net/net_endpoint.rs:162`의 `QuicTransportConfig`는 스트림 수만 정하고 수신 창 · `send_window`는 기본값(quinn 계열 기본은 MB 단위로 추정, 8Mbps면 1초 이상)이다.
- **제안**(같은 단계로 묶는다):
  1. **계측부터**: 재시작(큐 가득) 빈도, 혼잡 중 `latest_ts − acked_ts` 분포, 프레임 한 장 `write().await` 소요를 로그로 1회 잰다.
  2. **QUIC 창 축소**: 영상 uni 스트림의 뷰어 수신 창과 호스트 `send_window`를 `net/net_endpoint.rs:162`에서 명시적으로 줄인다(예: 단 0 상한 기준 200~300ms분, 16Mbps면 약 0.5MB `[가정]`). 창을 줄이지 않으면 크레딧을 넣어도 지연 상한은 "K장 + 수 MB"다 — 창 조정이 본체다. 창 축소만으로 큐가 빨리 차서 사다리가 빨리 반응하는지 먼저 본다.
  3. **부족하면 크레딧**: 자식 stdin을 piped로 바꾸고 제어 줄(`C<n>\n` = 크레딧 n장)을 둔다. 자식 루프 두 곳(`agent/capture_dxgi_windows.rs:752-773`, `run_bgra_capture_with_openh264`)이 "보낸 장 − 크레딧 ≥ K"(K = 2~3 `[가정]`)이면 최대 3초 기다린다. 그동안 Desktop Duplication이 갱신을 모아 두므로 풀리면 최신 1장만 인코딩한다 — 참조 사슬이 끊기지 않아 키프레임이 필요 없다. 보정 장도 크레딧 안에서만. net은 프레임 write 완료마다 `NetToAgentMessage::CaptureCredit{run, frames}`를 묶어 보내고 run이 다르면 버린다. 120프레임 큐는 안전망으로 남긴다.
- **효과**: 혼잡 때 종단 지연 상한이 "최대 120프레임(2초) + QUIC 버퍼"에서 "K장 + 작은 버퍼"로 `[가정]`. 큐 가득 재시작과 그에 따른 IDR 폭주 · 0.3~0.6초 끊김이 사라진다. 뷰어가 멈췄다 풀릴 때 밀린 화면을 몰아 보지 않는다.
- **위험**: K가 작으면 fps가 불필요하게 낮아질 수 있다. OpenH264 시각 기반 레이트 컨트롤이 불규칙한 간격에서 어떻게 구는지 실측해야 한다. 와이어는 그대로이고 로컬 메시지만 는다(같은 버전끼리만 짝 — 캡처 설계서 223).
- **충돌**: 캡처 설계서 §2(50-51) "stdin 제어 채널은 이번 범위가 아니다 — 재서 필요하면 넣는다"(보류, 거절 아님 — 1번 측정이 재개 조건). 설계서 §6.7(1243-) "품질은 재시작으로만" 전제를 일부 바꾼다.

#### video-5 · Linux Wayland 호스트: 포털 + PipeWire를 같은 `--capture` 틀에 — P1 · feature · XL · Linux
- **RustDesk**: 포털 ScreenCast/RemoteDesktop을 `persist_mode=2` + `restore_token`(RustDesk `libs/scrap/src/wayland/pipewire.rs:1052`), `multiple=true`, `cursor_mode=2`(metadata)로 연다. GStreamer `pipewiresrc` + appsink(`drop=true`, `max-buffers=1` — :316-317, 414-415), 시스템 메모리 협상 실패 시 linear DMA-BUF 재시도(:358, 403), 파이프라인 동시 시작 크래시를 피하려 150ms 간격(:382). PipeWire 프레임에도 memcmp(`would_block_if_equal`, :636, 703)를 건다.
- **우리**: 미구현(`agent/`에 pipewire 파일 없음). Ubuntu 기본 세션에서 승인 창까지 뜬 뒤 "켜진 디스플레이가 없습니다"로 끝난다(설계서 1227). 캡처 설계서 113-114가 "포털 PipeWire 프레임을 같은 변환 · 인코더에 물린다"로 계획만 했다.
- **제안**: `agent/capture_pipewire.rs`로 `CaptureBgraSource`(`agent/native_capture.rs:218`)를 구현한다. 포털 RemoteDesktop+ScreenCast 한 세션(입력과 공유, 설계서 §6.2 Wayland 행), `persist_mode=2` · `restore_token`은 도우미 상태 폴더에 저장, 커서는 `cursor_mode` EMBEDDED 우선(영상에 굽는 원칙) · 미지원이면 metadata를 받아 CPU로 섞기, SHM 먼저 · DMA-BUF는 후속(실패 시 안내), 장시간 무프레임은 장애로 세지 않는다(다시 열면 동의 창). 원안과 다른 점 둘: (1) 변화 판정은 X11처럼 memcmp를 유지하고, SPA damage 메타가 실제로 오는지 GNOME 실기로 본 뒤 바꿀지 정한다("PipeWire는 변화 때만 버퍼를 준다"는 근거가 없다). (2) RustDesk는 GStreamer 경로이고 우리는 GStreamer 의존을 없애려 PipeWire를 직접 문다. 그래서 appsink · 클럭 · 150ms 간격 같은 파이프라인 파라미터는 그대로 옮겨지지 않는다 — "최신 1장만 유지", "다중 스트림 동시 시작 크래시(추정)"를 참고 함정 목록으로만 적는다. 옮겨지는 것은 포털 수준(`persist_mode` · `restore_token` · `cursor_mode` · `multiple`)과 DMA-BUF 폴백 순서다. 의존 선택(libpipewire 바인딩 vs pw 프로토콜 직접)을 부록 A-4의 bindgen 반대 근거와 함께 먼저 결정한다.
- **효과**: Ubuntu 24.04 기본 세션(Wayland)에서 원격 받기가 된다. 지금은 Xorg로 로그인해야 한다.
- **위험**: 포털 동의 창이 무인 접속을 막을 수 있다(설계서 §6.8 1336-1341). 모니터 구성이 바뀌면 복원 실패, 컴포지터마다 `cursor_mode` · DMA-BUF 지원 차이, libpipewire 빌드 의존(bindgen · 헤더).
- **충돌**: 설계서 §6.2 Wayland 행(gst-launch 자식)과 부록 A-4(`pipewire` 크레이트 + ffmpeg stdin)는 옛 계획이다. 캡처 설계서 §3.3의 방향과는 맞는다. 의존 선택이 부록 A-4와 부딪칠 수 있다.

#### video-3 · 재시작 없는 키프레임 요청 · 비트레이트 · fps 변경 — P2(원안 P1) · performance · M · Windows(MFT), OpenH264 부분은 세 OS
- **RustDesk**: `support_changing_quality`면 실행 중 `set_quality`, 아니면 VAAPI만 SWITCH(재생성)한다(RustDesk `src/server/video_service.rs:1476-1486`). 단 RustDesk hwcodec은 MFT가 아니라 ffmpeg 인코더 경로이고, `set_quality`가 `set_bitrate(...).ok()`로 오류를 버린다(`libs/scrap/src/common/hwcodec.rs:176-190`). 그쪽 NVENC가 실제로 따르는지는 우리 MFT 실측과 무관하다.
- **우리**: 단 변경 · Resume · 디코더 오류 복구가 전부 자식 재시작이다(`net/host_session.rs:368-390`, 0.3~0.6초 끊김 + 새 IDR, 설계서 1303-1306). 캡처 설계서 실측: `AVEncVideoForceKeyFrame`이 스트리밍 중에 먹는다(318). NVIDIA MFT는 CBR, Intel은 PeakConstrainedVBR일 때 실행 중 비트레이트 변경을 따른다(표 6, 455-472). NVIDIA 8000k에서 CBR 20.7dB > PCVBR 18.6dB(471). 제품 코드는 이것을 쓰지 않는다. 설계서 1294-1296의 "실행 중 비트레이트 변경은 NVIDIA가 무시해 안 쓴다"는 표 2 기준이라 표 6의 우회로를 반영하지 않았다.
- **제안**(video-1의 stdin 제어 줄 뒤): (1) `K`(다음 장 IDR)는 **디코더 오류 복구 전용**이다. 새 뷰어 메시지 `RequestKeyframe{run_id}`를 두고, 같은 run이 살아 있으면 `MftForceKeyFrame` 또는 OpenH264 `force_intra_frame`. 모르는 피어 · 다른 run이면 지금처럼 Pause → Resume. **Resume을 `K`로 대체할 수는 없다** — Pause가 캡처 자식을 멈추므로(`net/host_session.rs:359-363` `pause_capture → stop_capture`) Resume 시점에 IDR을 요청할 실행이 없다. 탭 숨김 뒤 자식을 멈추는 지금 동작(자원 해제)은 유지한다. 디코더 복구는 지금 뷰어 Pause→Resume이므로(:670-671) 새 메시지는 와이어 변경 · 버전 협상 대상이다. (2) `B<kbps>`는 벤더별 레이트 컨트롤(NVIDIA CBR · Intel PCVBR, `agent/h264_mf_windows.rs:52-60` 분기)을 표 6대로, 벤더를 모르면 재시작. 바꾸기 전에 NVIDIA CBR + QvS 33 조합을 표 7 형식으로 다시 잰다. (3) `F<fps>`는 눈금(`next_capture_due`)만 바꾼다. 해상도 단만 재시작으로 남긴다. 설계서 1294-1296 문장을 표 6 결과로 갱신한다.
- **효과**: 단 변경 · 복구 때 끊김과 큰 IDR(4K 137~172KB)이 사라진다. NVIDIA CBR이면 QvS 0 기준 8000k 스크롤 화질 약 +2dB(QvS 33은 재측정 필요).
- **위험**: CBR은 정지 60장 누적이 1080p 296→408KB(+38%, 캡처 설계서 469-472). AMD MFT 미실측. Intel · AMD 실기 필요.
- **충돌**: 캡처 설계서 §2(50-51) stdin 보류, 설계서 §6.7 "재시작으로 바꾸는 사다리". 캡처 설계서 468이 "쓰려면 MFT마다 모드를 가르거나 NVIDIA만 다시 띄우기"를 선택지로 적어 두었다.

#### video-6 · macOS 호스트: 이벤트 구동 캡처 + VideoToolbox + 커서 — P2(원안 P1) · performance · L · macOS
- **RustDesk**: `CGDisplayStreamCreateWithDispatchQueue`(queue_length 3, throttle 0 — RustDesk `libs/scrap/src/quartz/capturer.rs:56`, `quartz/config.rs:66-73`)와 VideoToolbox H.264/H.265. VT는 `latency_free`에서 빠져 있어(`hwcodec.rs:200-204`) 새 프레임이 없으면 직전 YUV를 최대 10회 다시 넣어 파이프라인에 남은 프레임을 밀어내고, 첫 패킷 전에는 refresh를 미룬다(`hwcodec.rs:683-766`, `src/server/video_service.rs:759-770, 1271-1274`).
- **우리**: `CGDisplayCreateImage` 폴링 26ms + 행 복사 6ms, 커서 없음(`agent/capture_macos.rs:1-7`), OpenH264만, 2560×1440 상자(`agent/capture_args.rs:167-176`). Retina 3024×1964는 30fps 상한 근처(추정).
- **제안**: 원본은 ScreenCaptureKit(SCStream — 캡처 설계서 111-112가 고른 것, RustDesk 근거 아님)으로 IOSurface를 이벤트로 받고 `showsCursor`로 커서를 굽는다. 인코더는 VTCompressionSession(H.264 High, RealTime, B 0, 키프레임 무한, DataRateLimits), 후보 `[vt-hw, openh264]`. RustDesk에서 가져올 것은 **VT 플러시 함정** 하나다 — 정지 직후 같은 그림을 몇 장 다시 넣어 밀어내기(DxgiStillRefine 자리). avcC와 프레임 안 SPS/PPS를 `core/avc.rs`로 검증하고 벡터를 더한다(설계서 1184-1186).
- **효과**: macOS 호스트의 fps · CPU 개선, 4K Retina 하드웨어 인코딩, 원격 커서 표시.
- **위험**: TCC 화면 기록 권한의 자식 프로세스 귀속 미실측(§6.2 macOS 행), VT avcC 모양 미실측(§14-A63), SCK는 macOS 12.3+.
- **충돌**: 없음(캡처 설계서 §3.3 방향). CGDisplayStream 대안을 쓰면 그 절과 다르다. macOS는 지금도 동작하고 사용 비중이 낮을 것으로 추정해 P2로 내렸다.

#### video-7 · Windows: Desktop Duplication을 못 여는 환경용 GDI 원본 — P2 · reliability · M · Windows
- **RustDesk**: DXGI 오류가 10초 창 안에서 3회를 넘으면 GDI로 강등, 복구 직후 2초 유예(RustDesk `src/server/video_service.rs:68-120`). GDI는 `BitBlt(SRCCOPY|CAPTUREBLT)` + 버퍼 memcmp(`libs/scrap/src/dxgi/gdi.rs:90-101`, `dxgi/mod.rs:550-556`).
- **우리**: 원본은 DXGI 하나다. 실패는 SOURCE_OPEN_FAILED/ACCESS_DENIED로 끝나고 재시도하다 captureFailed(`agent/capture_dxgi_windows.rs:261-269, 344-421`). GDI 원본은 없다(remote 밖 `src-tauri/src/commands/capture.rs`에만 BitBlt). 설계서에 GDI 언급이 없다는 원안은 틀렸다 — 설계서 2233은 "gdigrab 폴백은 실시간에 못 쓴다 — 1440p 23fps", 734는 "콘솔 세션만, RDP 세션 · 빠른 사용자 전환은 1차 범위 밖(실기 후 판단)", 2230은 무인 모드에서 RDP를 범위 밖으로 둔다. RDP 세션에서 DXGI가 실제로 실패하는지는 미측정이다(설계서 1360, §14-A48).
- **제안**: **측정부터** — update-test VM(Server · 10)에 RDP로 로그인한 세션에서 지금 빌드의 DXGI 종료 코드를 잰다(§14-A48 해소). DXGI가 실제로 거부되고, 사용자가 설계서 734의 "RDP 1차 범위 밖"을 범위 안으로 옮기기로 하면, `openh264(gdi)`를 마지막 후보로 넣는다(`GetDC(NULL)` + `BitBlt(SRCCOPY)` — `CAPTUREBLT`는 커서 깜빡임 때문에 뺀다 — + `GetDIBits`, 커서는 `DrawIconEx`로 굽기, 두 버퍼 memcmp). 2233의 1440p 23fps 실측을 근거로 1080p 상자 · 15~30fps로 제한한다. 잠금 · UAC는 지금처럼 실패로 세지 않는다.
- **효과**: RDP 세션 · DXGI가 거부되는 구성에서도 최소한 느린 화면이 나온다(대상은 추정).
- **위험**: CPU 복사 + 전체 memcmp로 느림. 하드웨어 가속 창이 검게 나올 수 있다.
- **충돌**: 설계서 734 · 2230 · 2233.

#### video-8 · HDR 호스트: 실측 뒤 `DuplicateOutput1`(FP16) + 비디오 프로세서 색 변환 — P2 · ux · M · Windows
- **RustDesk**: 레거시 `DuplicateOutput`은 FP16을 잘라 HDR 호스트에서 바래 보인다고 주석에 적고, `IDXGIOutput6`로 HDR과 WCG를 구분, `DuplicateOutput1([R16G16B16A16_FLOAT, B8G8R8A8_UNORM])` → 셰이더가 SDR white level로 나누고 sRGB 적용, 영구 실패면 프로세스 전역 UNAVAILABLE(RustDesk `libs/scrap/src/dxgi/hdr.rs:1-27, 62-91`, `dxgi/mod.rs:194-286, 500-503`). 별도 옵션 게이트는 없다.
- **우리**: 레거시만(`agent/capture_dxgi_windows.rs:396`, `DuplicateOutput1` grep 0건). HDR 출력은 "재지 못한 캡처 조건"(§14-A73).
- **제안**: (1) HDR을 켠 모니터에서 지금 빌드 화면이 바래는지 먼저 본다(색 막대 창, 화면 내용을 로그에 쓰지 않는 규칙 안에서). (2) 문제가 있으면 `IDXGIOutput5::DuplicateOutput1`(FP16, BGRA8)로 열고 FP16이면 D3D11 VideoProcessor에 `VideoProcessorSetStreamColorSpace1`(G10_NONE_P709) → NV12 G22_LEFT_P709 변환을 맡긴다(셰이더 없이 되는지 미확인). SDR white level은 `DisplayConfigGetDeviceInfo`로 읽는다. 비디오 프로세서가 FP16을 거절하면 셰이더 한 패스나 BGRA8로 돌아간다.
- **효과**: HDR 호스트의 원격 색이 정상이 된다.
- **위험**: 비디오 프로세서 FP16 입력 지원이 드라이버마다 다를 수 있다(추정). 셰이더로 가면 HLSL 컴파일 의존.
- **충돌**: 캡처 설계서 §3.1(77) "셰이더를 쓰지 않는다" — 비디오 프로세서로 해결되면 충돌 없음.

#### video-9 · 커서 모양 · 위치 별도 메시지 — input-1로 합친다
같은 기능(커서 모양 채널)을 입력 영역의 input-1이 더 구체적으로(단계 · 전제 · 검증된 FLV 호환성 포함)다룬다. 영상 쪽에서 덧붙일 것만 적는다: RustDesk는 별도 서비스가 33ms 주기로 CursorData · CursorPosition을 보내 커서만 움직이면 인코딩이 일어나지 않는다(RustDesk `src/server/input_service.rs:329-339`). 우리 자식은 이미 `decode_dxgi_pointer_shape`(`agent/capture_dxgi_windows.rs:169-206`)로 모양을 디코딩한다. DXGI MONOCHROME/MASKED_COLOR(XOR 반전, I-beam)는 CSS ARGB 커서로 정확히 표현되지 않아 근사가 필요하다. CSP `img-src blob:`은 설계서 1050에서 허용돼 있다.

#### video-10 · 뷰어 디코드 능력 협상 위에 하드웨어 AV1/H.265 후보(H.264 바닥 유지) — P3 · performance · XL · Windows 우선, macOS(VT HEVC)
- **RustDesk**: `SupportedDecoding`(ability_vp8/vp9/av1/h264/h265, prefer) 교집합, Auto 순서 H265 > H264 > AV1(시작 때 1080p 10프레임 자기 측정 통과 시) > VP9, 램 4GB 이하면 VP8, 디코딩 3회 실패면 `mark_unsupported` 후 재협상(RustDesk `libs/scrap/src/common/codec.rs:171-401, 1040-1155`, `src/client.rs:4106-4126`).
- **우리**: H.264만(설계서 §6.1 906). D6 권장은 "(b) H.264 바닥 + 뷰어가 풀 수 있다고 알리고 호스트에 하드웨어 인코더가 있으면 H.265/AV1, 단 N0가 잰 뒤"(캡처 설계서 174). N0 실측: WebView2에서 AV1은 하드웨어 · 소프트웨어, H.265는 하드웨어만(285-295).
- **제안**: Hello에 `codecs: ["avc1","av01","hvc1"]`(페이지가 `isConfigSupported`로 실제 크기 기준 판정, AV1은 소프트웨어 4K 디코드 시간도 잼). 호스트는 MFTEnum2로 캡처 어댑터의 AV1/HEVC MFT를 찾아(`agent/h264_mf_windows.rs:187` 방식) 교집합 중 AV1 > H.264로 후보 앞에 둔다(`--encoder mf-hw-av1`, 스트림 머리에 codec 필드). `core/avc.rs` 수준의 AV1 sequence header 검사기와 머리 밖 sequence header 거절. 연속 디코드 실패면 뷰어가 Hello 목록에서 뺀다.
- **효과**: 중계 · 느린 링크에서 같은 화질에 비트레이트를 크게 줄인다(AV1 화면 내용 H.264 대비 30~50%, 추정). 직결은 상한 8~16Mbps라 이득이 작다.
- **위험**: AV1 하드웨어 인코더는 최신 GPU에만(추정). AV1 파서 보안 검증 범위가 새로 생긴다. WebKitGTK · WKWebView 미실측. 와이어 머리 변경은 버전 협상(설계서 §8.4).
- **충돌**: 부록 A-4 "HEVC · AV1 · 4:4:4 — WebView마다 디코드가 갈린다"로 고르지 않음, 캡처 설계서 D6 미결.

#### video-11 · 중계 경로에서 단 상한을 해상도에 비례시키기 — P3 · performance · S · 세 OS
- **RustDesk**: 해상도별 기본 비트레이트 표(640x480=400 … 1920x1080=2073 … 3840x2160=5000kbps)를 화소 수로 보간하고 품질 ratio를 곱한다(RustDesk `libs/scrap/src/common/codec.rs:929-971`). H.264 하드웨어는 2000k 미만에서 ×2 보정(`hwcodec.rs:256-283`).
- **우리**: 단 상한이 해상도와 무관하게 8000/4000/1500k(`agent/capture_args.rs:65-71`). peak boost는 직결에서만(설계서 1265-1271). 중계에서도 1366×768 호스트의 단 0은 8Mbps까지 쓸 수 있다.
- **제안**: `quality_rung_capture`에서 중계일 때만 단 상한 = `min(단 상한, k × 출력 화소 수)`(예: 1080p 6000k, 720p 3000k). k와 표는 표 5 · 7의 스크롤 kbps로 정한다. `CaptureStart.boost` 자리에 `relay: bool`. 직결은 그대로.
- **효과**: 공유 중계 서버의 대역 소비 감소. 단 원안의 기대 효과는 과장이다 — MFT는 PCVBR(평균 = 상한×3/4)이고 OpenH264는 건너뛰기를 켜서(`agent/h264_openh264.rs:31-37`) 정지 · 저움직임 화면은 상한보다 훨씬 적게 쓴다. 절감은 빠른 스크롤 · 영상처럼 상한에 붙는 구간에서만 생긴다.
- **위험**: 표를 잘못 잡으면 중계 스크롤 화질이 떨어진다.
- **충돌**: 없음(설계서 §6.7 상한은 `[가정]`).

#### video-12 · Linux X11 하드웨어 인코더(VAAPI) — ffmpeg 없이 — P3 · performance · XL · Linux
- **RustDesk**: Linux에서 ffmpeg 경유 VAAPI · NVENC. VAAPI는 실행 중 품질 변경이 안 돼 SWITCH로 재생성하고(RustDesk `libs/scrap/src/common/hwcodec.rs:196-198`, `src/server/video_service.rs:1483-1485`), Linux에서는 첫 응답 때 ratio 조정을 건너뛴다(VAAPI 이중 생성 — `src/server/video_qos.rs:299, 314`).
- **우리**: X11은 OpenH264 하나, 2560×1440 상자(설계서 §13-Q43, `agent/capture_args.rs:157-169`). OpenH264 1080p 움직이는 화면 CPU 86%(캡처 설계서 217). D2 결정으로 ffmpeg는 쓰지 않는다(캡처 설계서 171).
- **제안**: libva를 dlopen해 VAAPI H.264 EncSlice를 연다(XShm BGRA → vaPutImage 또는 VPP로 NV12 → 인코딩), 후보 `[vaapi, openh264]`, 장치가 없으면 첫 프레임 2초 규칙으로 내려간다. NVENC는 SDK 헤더 라이선스 검토 후 별도. avcC는 `core/avc.rs` 벡터로 검증.
- **효과**: Linux 호스트에서 4K · 60fps와 CPU 절감.
- **위험**: 원안이 과소평가했다 — libva로 H.264를 직접 인코딩하면 SPS/PPS/slice header 패킹과 참조 관리를 앱이 맡는다. "얇은 바인딩"이 아니라 작은 인코더 프런트엔드다. 드라이버별(Intel iHD · Mesa radeonsi) 품질과 avcC 차이, 실기 서버 필요.
- **충돌**: D2와 맞는다. §13-Q43 미결.

### 2.4 도입하지 않을 것

- **여러 뷰어 공통 QoS**(뷰어별 fps 최솟값, 코덱 교집합, 새 구독자마다 인코더 재생성): 설계서 §1.2 비목표 "여러 뷰어 동시 접속"(설계서 76).
- **세션 녹화**(WebM/MP4 먹싱, 녹화 중 키프레임 240 간격): §1.2 비목표(설계서 76).
- **libvpx VP8/VP9 · libaom AV1 소프트웨어 인코더**: 소프트웨어 자리는 OpenH264(D1 사용자 결정, 캡처 설계서 170). H.264는 세 WebView가 조건 없이 푼다. AV1 소프트웨어 인코딩은 RustDesk도 느린 CPU에서 뺀다(RustDesk `codec.rs:1040-1155`).
- **YUV 4:4:4**: RustDesk도 소프트웨어 VP9/AV1에서만 된다(RustDesk `codec.rs:403-420`). OpenH264는 Constrained Baseline(캡처 설계서 278), MFT는 추정상 불가. 뷰어 `core/avc.rs`는 보안상 `chroma_format_idc=1`만 받는다(설계서 1169-1175). 프레임 비용 약 2배.
- **코덱 스레드 수 자동 결정**: OpenH264는 스레드 1 · 2 · 4 · 자동 사이에 차이가 없었다(캡처 설계서 274).
- **가상 디스플레이(IDD) 자체 드라이버**: 서명된 드라이버가 필요한데 Windows 빌드가 무서명이다(§13-Q23, 부록 A-4 — "있으면 쓰기"안은 input-13).
- **Magnifier 기반 프라이버시 모드 · 호스트 화면 가리기**: §1.2 비목표(설계서 75, §13-Q20 — 무인 한정안은 input-10).
- **하드웨어 인코더 검사 결과 캐시**: 설계서 §6.1이 일부러 버렸다(886-904).
- **DXGI 복구 3회/10초 + GDI 강등 유예 로직 그대로**: 우리는 ACCESS_LOST 5회 다시 복제(`agent/capture_dxgi_windows.rs:508-532`) 뒤 감독 루프의 연속 실패 계수 · 데스크톱 복귀 대기로 같은 역할을 한다(`agent/capture_supervisor.rs:31-36`, 설계서 1343-1351). GDI 원본은 video-7.
- **root DRM/KMS 캡처**: 부록 A-4 "root KMS + uinput"으로 고르지 않았다. RustDesk도 프리뷰 단계다.
- **프레임 전체 memcmp 공통 헬퍼**: Windows는 메타데이터 판정이 더 싸고, X11은 이미 같은 방식이다(캡처 설계서 216). RustDesk 주석도 `// does this really help?`다(RustDesk `common/mod.rs:123`).
- **여러 디스플레이 동시 스트림**: §6.8 "모니터는 한 번에 하나 + 툴바 전환"(설계서 1320). RustDesk도 전역 fps를 공유해 한 디스플레이의 혼잡이 다른 쪽까지 끌어내린다(RustDesk `flutter.rs:1233-1236`). 단일 스트림 합성안은 input-12.
- **Android MediaProjection · 포터블 공유메모리 캡처**: 지원 OS 밖이고, 우리는 자식 stdout 파이프로 받는다.
- **클라이언트 D3D11 텍스처 직결 렌더**: 뷰어는 WebCodecs VideoFrame → WebGL로 이미 GPU 경로다. 네이티브 렌더는 부록 A-4 · §6.5에서 탈락.

---

## 3. 연결 · 전송 · NAT 통과 · 암호화 · 인증/보안

### 3.1 우리 현재 상태

연결 계층은 iroh 1.5.0(QUIC/noq)에 맡기고, 직접 만든 것은 앱 프로토콜과 보안 필터다.

- **엔드포인트**: 양쪽 `presets::Minimal` + `RelayMode::Custom`, 주소 조회 · portmapper 없음. `max_tls_tickets(0)`로 0-RTT 금지, 역할별 스트림 한도(호스트 양방향 1 · 단방향 0, 뷰어 단방향 2), 릴레이 이름이 사설 · 루프백으로 풀리면 DNS 가드가 버린다(`net/net_endpoint.rs:26-32, 87-95, 159-179`). 혼잡 제어는 noq 기본 Cubic, keepalive 5s · 경로 idle 15s · 연결 idle 30s도 iroh 기본값(설계서 §4.4, 362).
- **NAT 통과**: QAD 반사 주소 → 연결 안 후보 교환 → UDP 동시 프로브. 처음엔 릴레이로 붙고 직결이 서면 같은 연결에서 경로만 바꾼다(multipath, 로컬 26~44ms, 설계서 §4.3 · §4.4). 직결 불가면 호스트 릴레이가 TCP 443으로 중계하고 TURN · 포트 예측 · TCP 펀칭은 없다. 경로와 RTT를 1초마다 GUI로 보낸다(`net/viewer.rs:609-627`).
- **신원**: 기기 Ed25519 키 = TLS 1.3 원시 공개키, 상호 인증, 서버는 신뢰점이 아님(§4.2).
- **인증 · 보안**: 사전 페어링 필수(§5.1). 핸드셰이크 전 필터 — 릴레이가 붙인 ID가 페어 목록에 없으면 refuse, 직접 IP로 온 것은 ignore(`net/host_runtime.rs:313-353`), 뒤에 `remote_id()`로 다시 대조(`net/host_session.rs:111-121`). 연결 한도 전체 8 · 기기당 2, 핸드셰이크 · Hello 기한 5s. 승인 60s, 거절 · 철회 뒤 30s, 3연속이면 10분. 세션 중 · 제어 세션 종료 후 10분은 권한을 올리는 변경을 잠근다(`net/host.rs:26-29`). 기기별 autoApprove(만료 없음, `net/host.rs:204`). 감사 로그 JSONL 1MB 회전(`net/host_audit.rs`). 무인 PIN · 키 재생성은 M2 미구현.
- **진단 · 끊김**: Ping/Pong이 와이어에 있지만(`core/wire.rs:249-252, 301-304`) 먼저 보내는 쪽이 없다. 앱 수준 무응답 감지가 없어 링크가 죽으면 iroh idle 30s까지 화면이 멈춰 있다. 자동 재접속 없음([다시 접속]만, §11.1). 접속 실패는 뷰어 기한 20s + 원인 분류(`net/viewer.rs:34, 430-468`). GUI 로그에는 connected · disconnected · 도착 지연 통계만 남는다(`src-tauri/src/remote_viewer_link.rs:1007, 1017, 1036`). 실제 NAT · 공인 릴레이 측정(N1 · N2 · N4 · N7)은 하지 않았다(§14 A1 · A7 · A33 · A52).

### 3.2 우리가 나은 점

- **신원 신뢰를 서버에 맡기지 않는다.** RustDesk는 랑데부 서버 키가 피어 공개키에 서명한 것을 믿고, 검증에 실패해도 확인 창을 거쳐 비보안으로 계속할 수 있다(RustDesk `src/client.rs:1655-1787`, `src/client/io_loop.rs:240-250` — 직접 IP 접속은 그 확인마저 건너뛴다). 우리는 기기 키가 곧 TLS 원시 공개키이고 비보안 폴백이 없다(설계서 §4.2, `net/net_endpoint.rs:159-179`).
- **낯선 상대는 핸드셰이크 전에 끊는다.** RustDesk는 ID만 알면 펀칭 · WebRTC answerer · 비인증 연결을 일으킬 수 있어 비인증 연결 64 · 주소당 16, 인증 전 메시지 상한 128KiB 같은 DoS 한도로 버틴다(RustDesk `src/server/connection.rs:94, 99, 107`). 우리는 페어 목록에 없는 키를 핸드셰이크 전에 refuse한다(`net/host_runtime.rs:313-353`).
- **비밀번호가 없다.** RustDesk는 SHA256 한 번 거친 `h1(password‖salt)`를 저장 · 재사용하고 salt가 고정이라 h1 유출이 비밀번호 유출과 같다(RustDesk `src/server/connection.rs:2666-2716`). 우리는 외우는 비밀이 단독 인증 수단인 곳이 없다(페어링 키 + 승인, M2 PIN은 PBKDF2 60만 회 계획 — 설계서 §2.2 T4, §5.5).
- **직결 여부를 경주 없이 같은 연결 안에서 판가름한다.** RustDesk는 여러 경로를 경주시키고 `relay-fallback-delay` 2500ms와 punch_time×3~6 대기를 둔다(RustDesk `src/client.rs:1399-1545, 612-660`). 우리는 릴레이로 즉시 붙은 뒤 multipath로 넘어가고, 직결이 죽어도 연결은 이어진다(설계서 §4.4 363).
- **릴레이 주소를 남의 말로 바꾸지 않는다.** RustDesk는 펀칭 응답에 넣었던 릴레이 32개(TTL 600s)로 사후 제한한다(RustDesk `src/rendezvous_mediator.rs:55-84`). 우리는 사람이 옮긴 주소 문자열에만 두고 모양 검사 + DNS 사설 주소 가드를 둘 다 건다(`net/net_endpoint.rs:87-157`, `core/host_address.rs`, 설계서 §4.5).
- **0-RTT · 세션 재개를 구조적으로 막는다**(`net/net_endpoint.rs:4-5, 167`, `net/viewer.rs:433`, 설계서 §5.2).
- **수신 정지(앱 멈춤)를 혼잡에서 뺀다.** RustDesk는 답이 없는 TestDelay의 경과 시간을 그대로 QoS 지연으로 넣는다(RustDesk `src/server/connection.rs:1289-1291`). 우리는 뷰어가 아무것도 받지 못하는 정지를 혼잡으로 세지 않는다(`core/quality_ladder.rs:1-10, 26-37`). 단 기준선 쪽에는 결함이 있다(video-4).
- **감사 로그와 시도 제한을 기기 키 단위로 건다.** 자기 신고 ID나 IP 버킷이 필요 없고 승인 창 폭주는 철회까지 거절로 센다(`net/host.rs:26-29, 264`, `net/host_audit.rs:71-106` / RustDesk `src/server/connection.rs:4550-4762`).
- **QUIC 스트림 수 · 창을 역할별로 묶었다.** 페어링된 상대라도 읽지 않는 스트림으로 메모리를 붙잡지 못한다(`net/net_endpoint.rs:24-32, 161-162`, 설계서 §8.1).

### 3.3 도입 후보

#### conn-2 · 접속 단계별 시간 · 경로 전환 · QUIC 통계 로그 — P1 · reliability · S · 세 OS
- **RustDesk**: 시작 로그에 펀칭 시도 · 소요 ms · 연결 종류를 남기고 UI에 연결 종류를 보낸다(RustDesk `src/client.rs:1311-1322, 1574-1579, 1640-1647`, `src/client/io_loop.rs:213-255`). 1초마다 kB/s · fps · 지연 · 목표 비트레이트를 갱신한다(`io_loop.rs:390-425`).
- **우리**: GUI 로그는 connected · disconnected · arrival stats뿐(`src-tauri/src/remote_viewer_link.rs:1007, 1017, 1036`). 경로 변화는 GUI 메시지로만 간다(`net/viewer.rs:614-628`). 손실률 · cwnd · 경로별 RTT 기록이 없다. 프런트는 fps · kbps를 10초마다 로그에 남긴다(`src/components/remote/RemoteViewerSession.tsx:155-160`) — 영상 처리량 로그는 이미 있다.
- **제안**: 뷰어 net stderr(`src-tauri/src/remote_viewer_link.rs:1076`이 앱 로그로 옮긴다)에 한 줄씩: ① bind ms ② 홈 릴레이 connected까지 ms(`net/viewer.rs:442`가 250ms마다 본다) ③ `connect()` 완료 ms ④ Hello→Granted/HelloAck ms ⑤ 첫 Direct 경로까지 ms와 RTT ⑥ 이후 경로가 바뀔 때마다 `{direct|relayed} rtt N`. 세션 중 10초마다 `conn.stats()`(iroh `endpoint/connection.rs:1062`)의 lost/sent packets, 선택 경로 RTT(:1056), `congestion_state(path).window()`(:1068). 호스트 net도 시작 · 종료 · 10초 주기로 같은 줄. `key=value` 형식으로 쓴다. 선택: dev에서 qlog — 단 `qlog_from_env`는 `#[cfg(feature = "qlog")]`(iroh `quic.rs:573`)이고 우리 의존은 `features=["tls-ring"]`뿐이라(`src-tauri/remote/net/Cargo.toml:16`) 피처 추가(§9.8)가 필요하다.
- **효과**: "흐리다 · 느리다 · 직결이 안 된다"를 로그 한 묶음으로 가른다. N1 · N2 · N4 실망 측정을 별도 계측 없이 시작한다.
- **위험**: stats는 연결 뮤텍스를 잡으므로 10초 주기로만. 공인 주소 · EndpointId 전체는 찍지 않는다.
- **충돌**: 없음(qlog 선택만 §9.8).

#### conn-1 · 연결 정지 감지와 "연결 불안정" 표시 — 뷰어가 Ping을 보낸다 — P1 · ux · S · 세 OS
- **RustDesk**: 피제어 측이 1초 타이머로 TestDelay를 보내고 30s 무수신이면 닫는다(RustDesk `src/server/connection.rs:1273-1294`). 제어 측은 WebRTC 3s(`WEBRTC_SUSPECT_GRACE`) 또는 KCP 침묵 8s(`KCP_PEER_SILENCE_LIMIT`)면 표시에 그치지 않고 루프를 break해 **세션을 다시 연결한다**(RustDesk `src/client/io_loop.rs:16-27, 354-386`).
- **우리**: Ping을 먼저 보내는 코드가 없다 — 처리는 응답 경로뿐(`net/host.rs:514` ReplyPong, `net/host_session.rs:183, 673`, `net/viewer.rs:189, 535`). 뷰어는 Pong을 Ignore한다(`net/viewer.rs:194`). `Stalled`(`src-tauri/src/remote_viewer_link.rs:166, 223-240`)는 GUI 창이 frames_done을 안 보낼 때의 판정이지 망 판정이 아니다. 정지 화면에서는 캡처 프레임도 안 와서 영상 도착만으로는 끊김과 정적 화면을 가를 수 없다.
- **제안**: ① 뷰어 net의 path_poll 틱(`net/viewer.rs:614`, `VIEWER_PATH_POLL_MS=1000` :36)에서 `ViewerToHostMessage::Ping{nonce}`을 기존 `write_control_message`로 쓴다. 배포된 호스트도 어느 단계에서든 Pong으로 답하므로(`net/host.rs:514`, stage 조건 없음) 와이어 · 호스트 변경이 없다. 원안(호스트가 보냄)은 호스트까지 업그레이드돼야 효과가 있어 바꿨다. ② `route_host_message`에서 Pong을 처리해 앱 수준 RTT를 얻고 conn-2 로그에 쓴다. ③ "마지막으로 호스트에서 무엇이든 받은 시각"이 2.5s `[가정]`를 넘으면 로컬 메시지 `LinkSilence{silentMs}`를 GUI로 보낸다(Rust 구조체 · TS 타입 같은 커밋). ④ 뷰어 창에 "연결이 불안정합니다 — N초째 응답 없음"(`src/i18n/text-remote.ts`). 끊는 시점은 iroh 30s 그대로 — multipath · migration이 같은 연결을 살릴 수 있어 RustDesk처럼 다시 연결하지 않는다. ⑤ 무인 세션용 호스트 Ping은 conn-12.
- **효과**: 끊김 · 정지를 0~30s 대신 약 2.5s 안에 알아챈다. 앱 RTT가 진단 · 사다리 보조 신호가 된다. 추가 대역 초당 약 30B×2.
- **위험**: 문턱이 짧으면 Wi-Fi 순간 끊김에도 깜빡인다. Ping 쓰기가 송신 창이 찼을 때 세션 루프를 세우지 않는지 확인.
- **충돌**: 없음.

#### conn-3 · 호스트 송신 혼잡 제어 A/B — Cubic vs BBRv3 — P2 · performance · M · 세 OS
- **RustDesk**: KCP를 기본 turbo(nc=1, 혼잡 제어 끔)로 두고 내장 cwnd는 옵트인이다. 주석이 "무작위 손실을 혼잡으로 읽어 cwnd를 1로 떨어뜨린다", "송신 측 설정이라 협상 불필요"를 이유로 든다(RustDesk `src/kcp_stream.rs:28-45`).
- **우리**: noq Cubic 기본값(`noq-proto-1.5.0/src/config/transport.rs:604`), iroh `QuicTransportConfigBuilder::new()`(quic.rs:150-160)는 혼잡 제어를 바꾸지 않는다. Wi-Fi 같은 무작위 손실 링크에서 cwnd가 깎여 영상 큐가 부풀고 사다리가 화질을 내릴 수 있다(추정, §14 A7).
- **제안**: 호스트 엔드포인트에서만 `congestion_controller_factory`(iroh `quic.rs:424`)로 `noq_proto::congestion::Bbr3Config`를 끼우는 분기. iroh는 `Controller` · `ControllerFactory` · `ControllerMetrics`만 재노출하므로(quic.rs:68-72) `noq-proto`(lock에 있는 `=1.5.0`)를 직접 의존으로 올린다. 먼저 0.2 표의 조건으로 A/B를 재고 이기는 쪽만 기본값.
- **효과**: 손실 링크에서 화질 유지 시간 · 파일 처리량 개선(정량은 측정 뒤). 손실 없는 링크에서는 차이가 없어야 한다.
- **위험**: noq BBRv3 성숙도 미확인. 다른 흐름에 불공정하거나 릴레이(TCP 위 WebSocket) 경로에서 이득이 없을 수 있다. (iroh `quic.rs:110-118`의 "바꾸면 홀펀칭 · multipath에 영향" 경고 목록은 keepalive · 경로 idle · 경로 수 · NAT 주소 수이고 혼잡 제어는 없다 — 원안의 그 인용은 과했다.)
- **충돌**: §9.8 — 크레이트는 늘지 않지만 `noq-proto`가 직접 의존이 되어 iroh를 올릴 때 같이 고정해야 한다.

#### conn-4 · 직결 경로가 죽었을 때 릴레이로 돌아오는 시간 측정 · 조정 — P2 · reliability · M · 세 OS
- **RustDesk**: UDP · WebRTC가 3~8s 침묵하면 30s를 기다리지 않는다(RustDesk `src/client/io_loop.rs:16-27, 336-389`). 단 경로를 바꾸는 게 아니라 세션 전체를 다시 연결한다.
- **우리**: 직결이 선 뒤 릴레이가 죽는 반대 방향만 쟀다(설계서 §4.4 363). 직결 UDP가 죽는 경우(Wi-Fi 로밍, UDP 차단 전환)는 재지 않았다. iroh는 경로 keepalive 5s · 경로 idle 15s(`quic.rs:153-160`). noq가 15s 전에 릴레이로 트래픽을 옮기는지는 소스로 확인하지 못했다(추정).
- **제안**: ① 두 대 실기에서 세션 중 호스트 UDP를 방화벽으로 막고 마지막 영상 도착 → 릴레이 재도착 시간을 잰다(conn-2 로그). ② 3s를 넘으면 `default_path_keep_alive_interval`(1~2s; 5s 초과는 무시 — :518-527), `default_path_max_idle_timeout`(15s 초과는 15s로 깎임 — :496-511)을 낮춰 다시 잰다. ③ 값은 `net/net_endpoint.rs` 상수로, 근거 실측은 주석에.
- **효과**: Wi-Fi 끊김 · 로밍에서 화면 정지가 최대 약 15s에서 수 초로(추정).
- **위험**: keepalive를 줄이면 유휴 패킷이 는다. idle이 짧으면 직결 ↔ 릴레이 진동. iroh 문서가 이 값들은 바꾸지 말라고 권한다(quic.rs:110-118).
- **충돌**: 없음.

#### conn-6 · 끊김 뒤 자동 재접속(백오프) — 일반 호스트로 넓히기 — P2 · ux · M · 세 OS
- **RustDesk**: 재시도 가능한 오류에 1, 2, 4, 8…초 백오프, "Remote desktop is offline"은 처음 30s 동안 재시도, 원격 재시작 중에는 5s 기다렸다 재연결(RustDesk `flutter/lib/models/model.dart:1005-1032, 1096-1104, 1160-1182`).
- **우리**: 설계는 1→2→4→8s 백오프 · 2분 뒤 포기를 적었지만 M1a에는 [다시 접속]만 있다 — 재접속마다 승인 창이 되풀이될까 봐 뺐다(설계서 §11.1 2303-2306, 버튼 `src/components/remote/RemoteViewerSession.tsx:396-401`).
- **제안**: session-2(autoApprove 한정)를 먼저 넣고, 이 항목은 유인 호스트로 넓히는 단계다. `Disconnected{connectionLost}`일 때만 앞 프로세스를 거둔 뒤 1→2→4→8s로 새 뷰어 net을 띄운다. rejected · unknownToHost · relayRefused · protocolViolation · stopped에서는 재시도하지 않는다. 재시도가 AwaitingApproval에 들어가면 더 반복하지 않고 그 한 번에 머문다 — 승인 창은 끊김당 최대 1번. 2분이 지나면 버튼으로 돌아간다. 창에 "N초 뒤 다시 연결… [취소]". 재개 토큰(승인 · PIN 생략)은 넣지 않는다.
- **효과**: 30s 넘는 끊김 뒤에 버튼 없이 다시 붙는다.
- **위험**: 호스트 사용자가 자리에 없으면 60s 승인 시간 초과가 거절로 세어져 30s/10분 대기를 부를 수 있다(Q32). 구현 전에 `net/host.rs` 거절 계수 경로로 확인한다.
- **충돌**: 설계서 §11.1(2303-2306) M1a 결정 "자동 재접속 없음 — 승인 창 반복 우려". 사용자 판단.

#### conn-7 · autoApprove에 미사용 만료 — P2 · security · S · 세 OS
- **RustDesk**: 신뢰 기기 토큰 만료를 1/7/30/90(기본)/0일에서 고르고, 최대 128개, 비밀번호 · 2FA가 바뀌면 전부 폐기한다(RustDesk `src/trusted_devices/policy.rs:5-128`, `mod.rs:24-171`). 단 그 토큰은 2FA를 건너뛸 뿐 비밀번호는 여전히 필요하다.
- **우리**: autoApprove는 기기 키 하나로 승인 전체를 건너뛰고 만료가 없다(`net/host.rs:204` `if record.peer.auto_approve && record.peer.allow_control`). 승인 때 remember로 켜지고(:238-239), `last_connected_at_ms`는 세션이 섰을 때만 갱신(:247), 새 기기는 None(:363). 설계서가 "뷰어 기기 도난에 약하다"고 적는다(§5.5 647-653). 무인 PIN에는 90일 미사용 해제가 계획돼 있지만 autoApprove에는 대응물이 없다. RustDesk 토큰보다 의미가 무거우니 만료 필요성은 더 크다.
- **제안**: `HostPolicy::on_hello`에서 autoApprove라도 `last_connected_at_ms`(None이면 `added_at_ms`)가 N일(기본 30일, 사용자 결정)보다 오래됐으면 승인 창으로 보낸다. 감사 `PeerUpdated`와 승인 창 문구("오래 쓰지 않아 다시 묻습니다")로 남긴다. 키 재생성(M2) 때 모든 autoApprove를 함께 끈다. 순수 함수 하나 + `net/host.rs` 단위 테스트.
- **효과**: 잊힌 기기 · 잃어버린 노트북 키가 승인 없는 제어 권한을 쥐는 기간을 N일로 묶는다.
- **위험**: 한 달 넘게 안 쓰던 정상 사용자가 다시 승인을 받아야 한다. 무인 용도로 autoApprove를 쓰던 경우 원격 잠김(무인은 M2 PIN 경로가 맞지만 그 전까지 불편).
- **충돌**: §5.5(647-653) 2026-12-01 사용자 결정(만료 없음)의 의미를 바꾼다. 사용자 판단.

#### conn-5 · 절전 복귀 뒤 호스트가 릴레이에 다시 붙기까지의 시간 단축 — P3(원안 P2) · reliability · S · 세 OS
- **RustDesk**: 랑데부 재연결 대기 18s를 연결 리셋 · 호스트 없음 오류면 3s(FAST_RETRY)로 줄이고(RustDesk `src/rendezvous_mediator.rs:42, 360-375`), 수동 재시작은 Notify로 즉시 깬다(:243). UDP 등록 4회 실패면 60s 간격으로 다시 바인드 · DNS 재조회(:496-527).
- **우리**: 릴레이 재연결은 iroh에 맡긴다 — 다이얼 실패 10ms→16s 지수 백오프(jitter, `relay/actor.rs:429-435`), 연결이 섰다 끊긴 경우는 백오프를 리셋하고 곧바로 재접속(:353-357), 15s 핑으로 끊김 감지(:74). 호스트 net은 상태만 1초마다 본다(`net/host_runtime.rs:426-458`), `network_change()`는 부르지 않는다. 원안의 "끊김이 5s 넘으면 `network_change()`로 백오프를 깬다"는 **효과가 없다** — 끊김 상태 백오프 중 `CheckConnection`은 버려진다(`actor.rs:417`). `network_change`가 실제로 하는 일은 "연결된 것처럼 보이는 좀비 릴레이 연결"에 핑을 보내 빨리 확인하는 것이다(:663-666, 953-955). iroh는 netmon으로 인터페이스 변화를 감시해 스스로 network change를 일으키므로(socket.rs:38, 1033) 랜선 · Wi-Fi 전환은 이미 처리된다. 남는 경우는 절전 복귀처럼 인터페이스는 그대로인데 TCP가 좀비가 된 경우다(15s 핑 + 타임아웃, 추정).
- **제안**: ① 절전 복귀 뒤 `home_relay_status`가 connected로 돌아오기까지를 conn-2 로그로 잰다. ② 길 때만, 상태 폴 루프(1s)에서 단조 시계(Instant)와 벽시계(SystemTime) 차이가 수 초 이상 벌어지면 "복귀"로 보고 `endpoint.network_change()`를 한 번 부른다(좀비 확인용, 백오프 깨기용이 아님). ③ 그래도 길면 세션 · 승인 대기가 없을 때만 `close_endpoint` / `open_endpoint`.
- **효과**: 무인 · 원격 호스트가 절전 복귀 뒤 온라인으로 돌아오는 시간 단축(추정).
- **위험**: 엔드포인트를 다시 열면 승인 대기가 끊긴다(그래서 세션 · 대기가 없을 때만). iroh 내부 동작에 기대므로 마이너를 올릴 때 다시 확인.
- **충돌**: 없음.

#### conn-8 · 릴레이 없는 LAN 직접 주소 접속 — P3(원안 P2, 보류) · feature · L · 세 OS
- **RustDesk**: direct-server 옵션을 켜면 고정 포트(21118, 추정)에서 TCP를 받고, IP 문자열로 랑데부 없이 접속한다(RustDesk `src/rendezvous_mediator.rs:1401-1478`, `src/client.rs:440-466`). 이 경로는 키 교환이 없고(secure=false) 비보안 확인도 건너뛴다(`io_loop.rs:240-242`) — 보안상 이점의 근거가 되지 못한다.
- **우리**: 릴레이가 비어 있으면 엔드포인트를 열지 않는다(`net/host_runtime.rs:217-219`). 직접 IP로 온 것은 ignore(:348). 인터넷이 되는 같은 LAN은 릴레이로 만난 뒤 LAN 직결로 넘어간다(설계서 §4.4 360). 실제 공백은 "릴레이를 운영하지 않는 사용자"와 "인터넷이 끊긴 LAN"뿐이다.
- **제안**: **지금은 넣지 않는다.** §13-Q2 결정대로 요구가 확인되면 (c)를 별도 설계로 연다. 그때 조건: 기본 꺼짐(권한을 올리는 변경), 고정 UDP 포트, 주소 문자열 v2(`gpv-rh2`)에 선택적 `ip:port` 힌트(§4.5 원칙의 예외로 명시), 호스트는 `IncomingAddr::Ip`의 송신 주소가 사설 · 링크로컬일 때만 핸드셰이크하고 `remote_id()` 대조 유지. 종단간 TLS · 고정 키 상호 인증은 그대로.
- **효과**: 서버 없는 사용자도 LAN에서 호스트를 쓴다.
- **위험**: 같은 LAN의 미등록 키에게 후보 주소가 나간다(§4.3 N6 실측 20/20). 고정 포트의 방화벽 허용 창, IP가 바뀌면 힌트가 낡는다.
- **충돌**: §4.3 ⑤′(313-335), §13-Q2 권장 (a)(2884), §1.2 mDNS 비목표(81), §4.5 주소 문자열에 IP 미포함(425).

#### conn-9 · 회사망(TLS 가로채기 · 프록시) — §13-Q30에 맡긴다 — P3 · feature · M · 세 OS
- **RustDesk**: 원안이 든 근거는 맞지 않는다. `src/common.rs:715-722`는 SOCKS · WS 프록시를 쓰면 NAT 타입을 SYMMETRIC으로 두고 직결 시도를 멈추는 코드이고, `src/hbbs_http/http_client.rs`는 관리 API용 HTTP 클라이언트다. RustDesk 릴레이(hbbr) 구간은 웹 TLS가 아니라 자체 핸드셰이크라 TLS 가로채기 문제가 애초에 없다. 참고할 것은 SOCKS5 프록시 설정 지원과 "프록시를 쓰면 직결을 포기하고 중계로 간다"는 동작뿐이다.
- **우리**: 릴레이 TLS는 WebPki 루트만(`net/net_endpoint.rs:176-180`), 프록시 미지원. iroh에 `proxy_from_env`(endpoint.rs:710)와 `platform-verifier` 피처(Cargo.toml:79)가 있다. 이 제안은 설계서 §13-Q30(2912)의 선택지 (b) · (c)와 같다 — Q30은 "(a)로 시작, 실기에서 요구가 확인되면 (b), 요구 없이 의존성을 늘리지 않는다"로 이미 결정했다.
- **제안**: 새로 제안하지 않는다. (b)를 넣을 때 `proxy_from_env`는 릴레이 구간에만 걸리고 UDP 직결 시도는 그대로라는 점을 Q30 행에 적어 둔다.
- **충돌**: §13-Q30, 의존성은 §9.8.

#### conn-10 · 세션 연결 위의 포트 포워딩 — P3 · feature · L · 세 OS
- **RustDesk**: 한 연결에 채널을 다중화하는 `port_forward_mux`(INITIAL_WINDOW 64KiB · CHANNEL_WINDOW 256KiB · MAX_CHANNELS 256 · 프레임당 최소 과금 64B, 대상 연결 타임아웃 3000ms — RustDesk `src/port_forward_mux.rs:14-80`, `src/server/port_forward_mux.rs:18`, `src/port_forward.rs:19-160`).
- **우리**: 없다. 연결 하나에 제어 1 + 영상 단방향 + (파일 허용 시) 양방향 2(`net/net_endpoint.rs:24-32`, 파일 설계서 §5).
- **제안**: Hello에 `wantPortForward`, 제어 세션에서 호스트 사용자가 허용한 포트 목록(127.0.0.1 대상만)에 한해 HelloAck에서 연다. 채널 하나 = QUIC 양방향 스트림 하나 — QUIC 흐름 제어가 mux 창 계산을 대신한다. 스트림 한도는 허용된 연결에만 올린다(예: +8). 뷰어는 127.0.0.1:<로컬포트>에서 listen.
- **효과**: 원격 PC의 개발 서버 · DB 포트를 화면 없이 쓴다.
- **위험**: net이 로컬 TCP에 접속하는 능력을 새로 얻는다. 서비스 모드 권한 경계, 감사 종류 · 승인 UI 증가.
- **충돌**: 비목표는 없지만 §2.3 원칙 2(net 능력 최소화, 136-153)와 §8.1 스트림 배치표(1627-1653)를 바꾼다 — 별도 설계 필요.

#### conn-11 · 뷰어에 연결 품질 상시 표시 — 대부분 이미 있음 — P3 · ux · S · 세 OS — 검증 단계 추가
- **RustDesk**: 1초마다 kB/s · 디스플레이별 fps · 크로마 · 코덱을 계산해 UI에 보낸다(RustDesk `src/client/io_loop.rs:388-424`).
- **우리**: 검증 단계 서술("툴바는 경로 · RTT 한 줄만, fps · kbps는 로그에만")은 틀렸다. 툴바는 경로 · RTT(`src/components/remote/RemoteViewerToolbar.tsx:199`)와 함께 영상 통계 줄(`t.videoStatsLine`, :201-207 — fps · kbps · 크기 · 디코드 · 밀림)과 입력→화면 지연(:210-216)을 이미 보인다. 경로 RTT는 iroh 경로 값이다.
- **제안**: 남는 것은 conn-1이 만드는 앱 수준 RTT(Pong)를 경로 RTT 옆 툴팁에 더하는 것뿐이다. conn-1과 같이 한다.

#### conn-12 · 무인 세션(M2)의 링크 사망 판정을 30s보다 앞당기기 — 호스트 Ping — P3 · security · S · 세 OS — 검증 단계 추가
- **RustDesk**: 피제어 측이 1초마다 TestDelay를 보내고 30s 무수신이면 닫는다(RustDesk `src/server/connection.rs:1273-1277`). 바닥은 RustDesk도 30s라 기법만 참고한다.
- **우리**: Bye 없이 끊기면 호스트는 iroh idle 30s 뒤에야 세션을 끝낸다. 설계서는 그 시간을 무인 세션에서 "풀린 채 남는 시간"으로 적는다(2298-2301, 583-586). 지금은 unattended가 늘 false다(`net/host_session.rs:532`).
- **제안**: M2 무인 세션을 넣을 때 호스트 net이 1초마다 `HostToViewerMessage::Ping`을 보낸다(옛 뷰어도 Pong으로 답한다 — `net/viewer.rs:189`). 무인 세션에서만 N초(예: 10s `[가정]`) 동안 Pong도 다른 수신도 없으면 SessionEnd를 보내고 잠근다. 유인 세션의 migration 유예는 그대로. conn-1 ⑤의 구체안이다.
- **충돌**: 없음 — 설계서 "무인 세션은 끊기는 즉시 잠긴다"(2300)와 맞는다.

### 3.4 도입하지 않을 것

- **랑데부 서버 · 짧은 공개 ID · 온라인 상태 조회**: 서버가 "ID → 공개키 · 온라인 여부"를 답하는 순간 신뢰점이 된다. §1.2 비목표(설계서 72), 부록 A-6(3114-3127). iroh 릴레이는 존재 여부를 답하지 않는다(§4.5 372).
- **TCP 홀펀칭 · 포트 예측 · TURN**: §1.2 비목표(81), 부록 A-1 "보안 장비에 포트 스캔으로 찍힌다". UDP가 막힌 망은 릴레이 TCP 443으로 이미 된다.
- **WebRTC 전송과 2500ms 경주**: 부록 A-1(3034-3044) "DTLS 지문이 시그널링을 탄다 = 서버 탈취 시 MITM". 경주가 필요한 이유 자체가 없다(§4.4 363).
- **KCP 자체 신뢰 전송 · UDP 확인 프로브**: QUIC이 신뢰 전송 · 손실 복구 · 경로 검증을 이미 한다. 혼잡 제어 선택은 conn-3.
- **NAT 타입 판별 · 직결 대기 시간 산정 · 직결 실패 이력**: iroh QAD · net_report가 반사 주소를 확인하고, multipath라 직결 판정을 기다릴 시간이 없다(`net/host_runtime.rs:446`, §13-Q26).
- **LAN 발견(UDP 브로드캐스트) · Wake-on-LAN**: §1.2 비목표(81, 83). RustDesk는 pong에 hostname · username을 평문 · 무인증으로 LAN에 뿌린다(RustDesk `src/lan.rs:27-75`).
- **salt+challenge 비밀번호 · 임시 비밀번호 회전**: 재사용 가능한 비밀이 단독 인증 수단인 구조가 기존 제품 사고의 공통 원인이다(T4, 부록 A-3).
- **TOTP 2FA · 텔레그램 코드 전송**: §1.2 비목표(82), §13-Q4 "PIN만". 외부 메신저로 접속 IP와 코드를 보내는 것은 메타데이터 유출이다.
- **IP CIDR · ID 화이트리스트 · IPv6 접두사별 실패 버킷**: 우리 허용 목록은 TLS가 인증한 기기 키 자체다. 네트워크 수준 차단은 릴레이 allowlist(§5.7 846-850).
- **30초 안 재연결 시 재인증 생략**: §1.2 "재접속 유예" 비목표(77), §5.2(519-524) — 키만 도난당하면 PIN을 건너뛴다. 30초 안쪽 끊김은 QUIC migration이 버틴다.
- **관리 서버 정책 동기화**: §1.2 "계정 · 로그인 · 중앙 ACL" 비목표(71), D-U2.
- **비보안 폴백 · 키 교환 없는 직접 IP 접속**: 비암호 경로가 아예 없는 구조를 유지한다.
- **비인증 단계 슬롯 한도 · 100ms 중복 메시지 무시**: 미인증 표면이 첫 패킷의 refuse · ignore뿐이고, 등록 기기에도 전체 8 · 기기당 2 · 핸드셰이크 5s · 스트림 한도가 걸려 있다.
- **직결 리셋 시 "Connect via relay" 창**: iroh가 같은 연결의 릴레이 경로로 자동으로 돌아간다(속도 개선은 conn-4).

---

## 4. 입력 · 커서 · 디스플레이 제어

### 4.1 우리 현재 상태

- **키**: 뷰어 canvas가 `code` · `repeat`만 읽어 물리 키로 보낸다(`src/lib/remote-input-capture.ts:232-241`, 설계서 §7.2 "유일 모드"). 한/영 · 한글 조합은 호스트 IME 몫. Windows 호스트는 `KEYEVENTF_SCANCODE` + E0, Pause · 오른쪽 Ctrl · 한/영만 VK 특례(`agent/inject_windows.rs:113-118`). Lock 키(Caps/Num) 동기화 · 문자 주입 · Ctrl+Alt+Del 없음.
- **마우스**: 연속 이동은 프레임마다 마지막 하나(`remote-input-capture.ts:110-116`), 키 · 버튼은 rAF를 기다리지 않고 바로(:221). 단 앞 묶음 invoke 응답을 받아야 다음 묶음을 보내고, 응답이 사라지면 최대 500ms 기다린다(:20, 171). 휠은 120=한 칸 단위로 쌓되 칸보다 작은 값도 싣고(:80-102) Windows는 그대로 `MOUSEEVENTF_WHEEL/HWHEEL`에 넣는다(`agent/inject_windows.rs:136-139`). SM_SWAPBUTTON 보정(:64, 299), 좌표는 DXGI 출력을 합친 사각형에 VIRTUALDESK(:33-39, 125-126). 주입 `dwExtraInfo`는 0(:182-190). 핀치 · 상대 이동 없음.
- **끼임 방지**: 눌린 키 장부는 도우미(`core/pressed_keys.rs`)가 갖고 blur · 일시정지 · 세션 종료 · net 끊김에서 전부 뗀다(`agent/session_guard.rs:235-237, 309`). 보내기에 실패하면 250ms 간격으로 성공할 때까지 ReleaseAll(`remote-input-capture.ts:183-195`).
- **승격 창**: D-6 권한 입력 중계(SYSTEM 예약 작업 → 런처 → 사용자 세션의 SYSTEM 중계, 파이프로 INPUT 배열). `winsta0\default`에 고정돼 UAC 확인 창 · 자격 증명 화면을 따라가지 않는다(`agent/input_relay_windows.rs:382-387`). 도달 여부는 1초마다 토큰 무결성 RID와 `OpenInputDesktop`으로 판정(`agent/control_reach_windows.rs:123`, §7.5).
- **뷰어 OS 단축키**: Windows 뷰어의 Win 키만 전용 스레드 `WH_KEYBOARD_LL`이 가로챈다(`src-tauri/src/remote_viewer_system_keys_windows.rs:215-226`). 나머지는 툴바(§7.1).
- **커서**: 캡처 자식이 영상에 굽는다(`agent/capture_dxgi_windows.rs:151-204, 462-482`, `agent/capture_x11.rs:52-65`). 모양 채널이 없고 canvas에 cursor 스타일도 없어 로컬 화살표가 영상 속 원격 커서 위에 그대로 보인다(`src/components/remote/RemoteViewerSession.tsx:352-357`). macOS 호스트는 커서를 아예 그리지 않는다(설계서 2629).
- **디스플레이**: 한 번에 하나. SelectDisplay로 자식 재시작(`net/host_session.rs:406`, 1초 관문). 구성이 바뀌면 1초 감시가 DeviceName으로 같은 출력을 찾는다(`agent/display_layout.rs:45-69`, §11.3). 헤드리스는 더미 플러그 안내(§13-Q23). 화면 가리기 · 입력 차단은 비목표(§1.2, §13-Q20). `lock_desktop`은 로그만 남기는 빈 자리(`agent/desktop_backend.rs:385-412`). 화면 보호기 걷기 · DisplayRequired는 구현돼 있다.

### 4.2 우리가 나은 점

- **고해상도 마우스 휠의 정밀도를 보존한다(Windows 호스트).** RustDesk Flutter 마우스 휠은 부호 × 가속(1~3) 단위다(RustDesk `flutter/lib/models/input_model.dart:1985-2020`). 우리는 1/120 칸 단위를 누적해 그대로 넣는다(`remote-input-capture.ts:80-102`, `agent/inject_windows.rs:136-139`). 트랙패드는 RustDesk도 별도 `trackpad` 타입으로 픽셀 델타와 관성을 보내므로(`input_model.dart:1736-1753`) 트랙패드 쪽 우위는 없다. macOS 호스트는 우리도 줄 단위로 끊어 넣으므로(`agent/inject_macos.rs:145-148`) 이 장점은 Windows 호스트에서만 성립한다.
- **마우스 이동을 병합한다.** RustDesk 호스트는 move를 하나씩 주입하고 클라이언트 쪽 절대 move 스로틀도 찾지 못했다(RustDesk `src/server/input_service.rs:1281-1472`).
- **키 끼임 방지가 결정적이다.** RustDesk는 갑자기 끊긴 클라이언트의 키를 6분 타임아웃이나 연결 reset에 기댄다(RustDesk `src/server/input_service.rs:934-956`, `src/keyboard.rs:851-854`). 우리는 도우미 장부가 즉시 떼고, 실패하면 성공할 때까지 다시 보낸다.
- **제어가 닿지 않는 상태를 싸게 감지한다.** RustDesk 미설치판은 1초 루프(미설치이고 root가 아닐 때만 — RustDesk `src/server/video_service.rs:1363-1376`)에서 `cmd /C tasklist|findstr consent.exe` 프로세스를 띄운다(`is_process_consent_running`, `src/platform/windows.rs:3290-3296`). 우리는 토큰 무결성 RID와 `OpenInputDesktop`으로 API 호출 몇 개에 끝낸다.
- **승격 창 입력 구조가 좁다.** RustDesk portable_service는 프레임 전체를 공유 메모리로 복사하고 입력도 IPC로 넘긴다(RustDesk `src/server/portable_service.rs:41-64, 997-1100`). 우리 D-6 중계는 INPUT 배열만 SYSTEM으로 넘기고, 파이프 DACL(SYSTEM만) · 서버 이미지 경로 검증 · 식별 수준 가장을 둔다.
- **승인 창 위장 클릭을 구조적으로 막는다.** RustDesk는 CM 버튼 클릭 120ms 안의 원격 클릭을 시간으로 추정한다(RustDesk `src/server/input_service.rs:897-932`). 우리 net은 동의 창이 미결인 동안 입력을 아예 버린다(`net/host.rs:109-128, 491, 1035`, §7.6 T14).
- **모든 키를 스캔코드 + E0로 넣는다.** RustDesk enigo VK 경로는 포그라운드 레이아웃을 프로세스당 한 번만 캐시하는 것으로 보인다(추정 — RustDesk `libs/enigo/src/win/win_impl.rs:53-99`).
- **호스트의 마우스 좌우 바꿈 설정을 되돌린다**(`agent/inject_windows.rs:64-88, 299`). RustDesk 분석에는 보이지 않는다(추정).
- **OS가 다른 조합에서 수식키를 맞춘다.** Alt↔Meta 자리 바꿈, macOS 뷰어 ⌘ keyup 합성, Caps Lock → 한/영(`core/key_fixups.rs:10-48`). RustDesk의 Ctrl↔Cmd 교환은 RControl/RWin 좌우 구분을 잃는다(RustDesk `src/ui_session_interface.rs:699-782`).
- **Win 키 가로채기가 안전하다.** 조건이 선 동안에만 훅, `LLKHF_INJECTED` 통과, 콜백에 락 · 할당 · 로그 없음을 소스 스캔 테스트가 지킨다(`src-tauri/src/remote_viewer_system_keys_windows.rs:92-128, 215-249`).
- **모니터를 뽑고 꽂아도 같은 출력을 이어 잡는다.** RustDesk는 `Display::all()`을 인덱스로 비교한다(RustDesk `src/server/display_service.rs:497-544`).

### 4.3 도입 후보

#### input-1 · 커서 모양 채널 — P1 · ux · L(0단계 S, 1단계 M) · Windows · X11 호스트 / 세 OS 뷰어
- **RustDesk**: `mouse_cursor` 서비스 33ms 폴링(RustDesk `src/server/input_service.rs:332`), xxh3 내용 해시 하위 53비트를 id로(`src/common.rs:170-177`), 구독자별 첫 전송만 전체 데이터 · 이후 id만(:133-155), 핸들 4096개(`CURSOR_HANDLES_MAX`, :575) 또는 32MiB를 넘으면 비운다. 반전 영역은 외곽선(+2px, `src/platform/windows.rs:206-330`). 클라이언트는 네이티브 커서 등록 · 최근 64개 보관(`flutter/lib/models/model.dart:3640-3720`). 커서만 움직이면 인코딩이 일어나지 않는다.
- **우리**: 4.1 커서 항목. I-beam · 크기 조절 같은 원격 모양이 영상 지연만큼 늦게만 보인다. 설계서 §6.8(1318-1319)이 "체감이 나쁘면 모양 · 핫스팟만 따로 보내는 것으로 올린다"고 미뤘고 M4 목록(2633)에 있다.
- **제안**:
  - **0단계(S, 바로)**: 제어 중인 canvas에 CSS cursor 선택지(기본 화살표, "작은 점" 또는 crosshair). 이중 화살표 겹침만 먼저 없앤다.
  - **1단계(M)**: 모양이 바뀔 때만 캡처 자식이 FLV script-data 태그(type 18, 이름 `gpvCursor`)로 `{id=내용 해시, w, h, hotX, hotY, RGBA}`를 같은 stdout에 끼운다 — "stdout = FLV" 계약 유지. 옛 net의 FLV 파서는 script 태그를 받아들인 뒤 버리므로(`core/flv.rs:13, 113, 127-134`) 옛 판이 깨지지 않는다. 새 net은 태그를 꺼내 제어 스트림 `CursorShape` / `CursorShapeId`(id마다 한 번)로 보내고 영상 스트림 검사(§8.2)로는 넘기지 않는다. 뷰어는 `cursor:url(data:image/png...) hotX hotY, default`. 크기 상한 128px(Chromium 한도, 추정), 단색 · XOR은 외곽선을 그려 RGBA로. X11은 `XFixesGetCursorImage`의 `cursor_serial`을 id로. macOS 호스트(커서 미표시)도 1단계에서 모양만이라도 받게 할지 같이 검토. 릴리스 CSP `img-src`에 `data:` · `blob:`이 있지만(`src-tauri/tauri.conf.json:15`) dev 창은 CSP가 없으므로 prod 모드 e2e에 훅 없이 canvas의 computed cursor를 재는 단언을 붙인다.
  - **2단계(합성 끄기 · 위치 오버레이)**: 제어 세션이고 뷰어가 지원하면 캡처 자식의 커서 합성을 끄고, 호스트 앱이나 현장 사용자가 움직인 위치만 뷰어 최근 입력이 없을 때 오버레이로 그린다(RustDesk 1000ms/12px 규칙 참고). 현장 이동과 주입 이동을 가려야 하므로 **input-15(주입 `dwExtraInfo` 표식) 뒤에만** 한다. 보기 전용은 지금처럼 굽는다.
- **효과**: 이중 커서 제거, 모양이 지연 없이 맞는다. 2단계까지 가면 커서만 움직이는 화면의 인코딩이 사라진다(설계서 기록: 수렴한 화면의 커서 장 120~670B × 최대 60fps ≈ 0.06~0.3Mbps).
- **위험**: CSS 커서 크기 상한 · DPI 처리가 WebView2 · WebKitGTK에서 달라 실기 필요. 합성을 끄면 커서를 숨기는 앱이나 원격 `SetCursorPos`가 위치 채널에 의존한다. FLV 태그를 뷰어로 넘기면 §8.2 검사와 충돌한다.
- **충돌**: §6.8 "커서는 영상에 굽는다 · 모양 채널 0줄", §7.1 "모양 채널은 미룬다" — 설계서가 조건부로 미뤄 둔 길이라 정면 충돌은 아니다. 2단계는 §6.8의 "로컬 커서가 조준 기준" 결정을 바꾸므로 사용자 결정.

#### input-2 · 보안 데스크톱(UAC 확인 창 · 자격 증명 화면) 따라가기 — P2(원안 P1) · feature · XL · Windows
- **RustDesk**: 주입 직전마다 `try_change_desktop`(RustDesk `src/platform/windows.rs:1038-1055`, 실패 로그 3초에 한 번) → `inputDesktopSelected()`(UOI_NAME 비교)가 거짓이면 `selectInputDesktop`(`src/platform/windows.cc:313-360`). 호출처 `src/server/input_service.rs:844, 1291, 1717, 2202, 2247`. (원안이 든 `src/server/video_service.rs:1360-1377`은 데스크톱 전환이 아니라 미설치판 UAC 감지 루프다.)
- **우리**: 중계가 `winsta0\default`에 고정(`agent/input_relay_windows.rs:382-387`), 범위는 "다음 단계"(부록 D-6, §13-Q5). 원안이 놓친 사실 셋: (1) 설계서 §5.6 표(716)가 무인 SYSTEM 모드에 "Default ↔ Winlogon 데스크톱 추적"을 이미 계획했다 — 새 기법이 아니라 M2 조각을 앞당기는 일이다. (2) 잠금 화면(LockApp)은 입력 데스크톱을 바꾸지 않는다 — 잠긴 동안에도 `OpenInputDesktop`은 Default다(우리 실측, `agent/capture_dxgi_windows.rs:269-270`). Winlogon으로 가는 것은 자격 증명 입력 UI와 UAC다. 지금 캡처는 잠김을 WTS 플래그로 따로 보고 멈춘다(:271-291). (3) 보안 효과: 지금 D-6 우회는 "이미 승격된 창 조작"에 그친다. 보안 데스크톱까지 따라가면 같은 사용자의 악성 프로그램이 중계로 UAC 동의 창을 스스로 눌러 아무 프로그램이나 승격할 수 있다 — 사실상 UAC 완전 우회다.
- **제안**: M2(PIN 통과 SYSTEM 세션)의 계획된 "Default ↔ Winlogon 추적"(§5.6 716)을 구현할 때 RustDesk 기법을 참고한다 — 주입 직전 스레드 데스크톱의 UOI_NAME을 입력 데스크톱과 비교, 다르면 `OpenInputDesktop` → `SetThreadDesktop`, 실패 로그는 3초에 한 번. 캡처도 같은 판정으로 SYSTEM 캡처 자식을 Winlogon에 붙인다(stdout FLV 계약 유지). 유인 세션까지 넓히는 것은 기본 끔이고, 넓힐 때 "UAC 완전 우회" 위험을 사용자 결정(Q5 재확인)으로 받는다. LockApp은 데스크톱 전환이 아니라 "잠김 상태에서의 캡처 허용"(지금은 `windows_session_is_locked`로 멈춤) 문제로 따로 다룬다.
- **효과**: UAC 동의까지 원격으로 끝낸다(D-6 "관리자 권한 창도 다 조작"의 완성), M2 잠금 화면 통과의 기반.
- **위험**: 위 (3). SYSTEM 캡처의 데스크톱 전환 복귀 시간 미실측(M0 W1).
- **충돌**: 부록 D-6 "UAC 확인 창 · 잠금 화면은 다음 단계", §13-Q5 "보안 데스크톱은 무인 세션 결정과 묶인다".

#### input-4 · Caps Lock / Num Lock 상태 동기화 — P2 · reliability · M · Windows · X11 · macOS 호스트 / 세 OS 뷰어
- **RustDesk**: `LockModesHandler`는 동기화가 아니라 키 하나마다 한다 — 상태가 다르면 Caps를 클릭하고, 그 키 처리가 끝나는 Drop에서 다시 클릭해 되돌린다. modifier · Tab · Return은 건너뛴다(RustDesk `src/server/input_service.rs:156-280, 2411-2520`, #3928). macOS는 가상 입력 상태 `capslock_down`을 따로 든다(:233-262).
- **우리**: lock 상태를 싣지 않는다(CapsLock은 물리 키일 뿐 — `core/keymap.rs:71`, `getModifierState` grep 0건). 뷰어 Caps가 켜진 채 접속하면 호스트에서 대소문자 · 숫자패드가 뒤집힌다.
- **제안**: canvas 포커스 뒤 첫 keydown/mousedown과 반복이 아닌 keydown에서 `getModifierState('CapsLock'|'NumLock')`을 읽어, 바뀌었을 때만 `{t:"locks", caps, num}`을 그 키 이벤트 앞에 둔다. **이벤트 자신이 CapsLock/NumLock 키이면 locks를 만들지 않는다** — 원안대로 하면 locks(caps=on)로 호스트가 켜고 이어 온 물리 CapsLock이 다시 꺼 이중 토글이 된다. wire `RemoteInputEvent` 변형(`#[serde(other)] Unknown`이라 옛 호스트는 버림). 호스트 판정은 core 순수 함수(원하는 상태, 현재 상태 → 클릭할 스캔코드) + cargo test. Windows는 `GetKeyState(VK_CAPITAL/VK_NUMLOCK) & 1`, 다르면 스캔코드 0x3A/0x45 클릭(중계 경로 포함). X11은 `XkbGetIndicatorState`. macOS 호스트는 플래그(AlphaShift) 방식으로 따로(input-14). macOS 뷰어 + 비macOS 호스트 조합은 Caps가 HangulToggle이므로 caps를 뺀다. RustDesk처럼 키마다 되돌리지는 않는다.
- **효과**: 접속 직후 · 창을 오간 뒤의 대문자 · 숫자패드 오입력과 비밀번호 실패(잠금 정책 카운트) 위험이 준다.
- **위험**: 호스트 현장 사용자의 LED 상태를 바꾼다. macOS는 키코드 주입으로 Caps가 토글되지 않는다는 보고가 있다(§7.4).
- **충돌**: §7.2 macOS 뷰어 Caps = 한/영(2026-12-02 사용자 결정) — 그 조합에서만 끈다.

#### input-6 · 뷰어 OS 단축키 가로채기 확대(Alt+Tab · Alt+Esc · Ctrl+Esc · PrintScreen) — P2 · ux · M · Windows 뷰어
- **RustDesk**: `rdev::grab`(WH_KEYBOARD_LL)이 마우스가 원격 화면 위에 있는 동안 key-press를 소비하고 release는 로컬로 흘려 끼임을 막는다. CapsLock/NumLock은 통과(RustDesk `src/keyboard.rs:86-118, 153-240`). 옛 경로는 Win · PrintScreen · Alt+Tab · Alt/Ctrl+Esc만 골라 PostMessage(`src/platform/windows.cc:750-816`).
- **우리**: VK_LWIN · VK_RWIN만(`src-tauri/src/remote_viewer_system_keys_windows.rs:20, 215-226`, `remote-input-capture.ts:230-232`). Alt+Tab은 뷰어 OS가 먹고 뷰어가 blur돼 `dropUnsentAndRelease`가 나간다(`remote-input-capture.ts:285-289`).
- **제안**: 기존 훅 스레드와 장부(`RemoteViewerWinKeyLedger`의 "삼킨 down의 up만 삼킨다")를 일반화해 Alt+Tab/Esc, Ctrl+Esc, PrintScreen(VK_SNAPSHOT)을 삼켜 같은 송신 큐로 보낸다. 수식키는 기존 canvas 경로 그대로, 순서는 훅 경로가 먼저인 기존 특성. 툴바에 "시스템 단축키를 원격으로" 토글(탭 수명 동안, 기본값은 실기 뒤 결정). 훅 설치 조건과 `LLKHF_INJECTED` 통과는 그대로. Ctrl+Alt+Del · Win+L은 대상이 아니라고 UI에 적는다.
- **효과**: Alt+Tab · 시작 메뉴 · 화면 캡처가 원격에서 바로 된다. blur로 인한 "모든 키 해제" 부작용이 없어진다.
- **위험**: 훅 오류는 뷰어 PC 전체 키 입력에 영향 — "콜백 무락 · 무할당" 테스트를 넓힌다.
- **충돌**: §7.1 "뷰어 OS가 먼저 먹는 것은 가로채지 않는다"의 예외 확대, 부록 A-5 "LL 키보드 훅 — 필요가 드러나면 Windows부터"(Win 키는 2026-12-03 사용자 요청으로 이미 예외).

#### input-7 · 원격 PC 잠그기 버튼 + Windows `lock_desktop` 구현 — P2 · security · S · Windows(X11은 logind, macOS는 M2 확정 수단)
- **RustDesk**: LockScreen — Windows `LockWorkStation`(RustDesk `src/platform/windows.rs:1330-1335`), Linux는 Meta+L 주입(서비스에서 loginctl/xdg-screensaver가 듣지 않아서 — `src/platform/linux.rs:1947-1949`), macOS Ctrl+Cmd+Q. 처리는 `src/server/input_service.rs:2132-2136`.
- **우리**: 무인 teardown만 잠금 단계를 탄다(`agent/session_guard.rs:62-72, 305-313`). `lock_desktop`은 로그만, `desktop_is_locked`는 false(`agent/desktop_backend.rs:385-412`). 유인 세션에는 원격에서 잠글 수단이 없다(주입된 Win+L은 셸이 처리하지 않는 것으로 추정).
- **제안**: `WindowsDesktop::lock_desktop`은 사용자 세션 도우미에서 `LockWorkStation()`. `desktop_is_locked`는 새로 짜지 말고 `agent/capture_dxgi_windows.rs:270-286`의 `windows_session_is_locked`(WTSSessionInfoEx SessionFlags)를 공유 모듈로 옮겨 재사용한다(로직 변경 없는 이동 커밋). Win7/2008R2 반전 주의는 지원 범위(10 · 11 · Server) 밖이다. 잠금 직후 몇 백 ms 폴링으로 확인. 툴바 [잠그기]는 제어 권한만, 호스트 net이 검증. 잠근 뒤 화면이 끊기는 것(잠기면 캡처가 멈춘다 — `dxgi_screen_is_unavailable`, :289-291)은 기존 secureDesktop 또는 잠김 알림으로 보여 주고, 끊김 사유를 새로 만들지는 실측 뒤 정한다("잠그는 순간 bannerLost로 끊긴다"는 원안 서술은 추정이었다). "세션이 끝나면 잠금"은 session-6.
- **효과**: 원격 작업 뒤 호스트를 풀린 채 두지 않는다. M2 Windows 정리 단계가 채워진다.
- **위험**: 잠금 확인 판정이 틀리면 감사 기록이 거짓이 된다.
- **충돌**: 없음.

#### input-3 · 툴바 [Ctrl+Alt+Del]: SYSTEM 중계에서 `SendSAS` — P3(원안 P2) · feature · M · Windows
- **RustDesk**: `send_sas` — 물리 콘솔이면 서비스 IPC, 그 밖에는 사용자 세션의 SYSTEM 프로세스가 직접 `SendSAS(FALSE)`. `SoftwareSASGeneration`이 1이나 3이 아니면 잠시 1로 두었다 되돌린다(RustDesk `src/platform/windows.rs:947-1031`, `src/server/input_service.rs:2550-2558`).
- **우리**: 1차에 넣지 않았다(§7.2, 부록 A-5 "요구가 나오면"). SAS를 보내면 Winlogon 데스크톱으로 넘어가는데 우리 캡처(중간 무결성 DXGI)와 중계(`winsta0\default` 고정)는 둘 다 거기에 닿지 않는다 — input-2 없이는 SAS 화면을 보지도 조작하지도 못한다.
- **제안**: input-2(M2 데스크톱 추적) 뒤에만. 중계 판을 2로 올려 "SAS 요청" 명령을 더하고 sas.dll을 동적 로드. `SoftwareSASGeneration=1`은 런타임에 바꿨다 되돌리지 말고 설치 훅(POSTINSTALL)이 한 번 걸고 설치 화면에 알린다(크래시로 정책이 반쯤 남지 않는다). 작업 스케줄러가 띄운 SYSTEM 프로세스에서 `SendSAS`가 성공하는지는 격리 VM으로 확인.
- **효과**: 도메인 · 보안 정책 PC의 잠금 화면, "보안 옵션" 화면에 닿는다.
- **위험**: `SendSAS`의 "서비스이거나 uiAccess" 조건. 정책 레지스트리 변경은 사용자에게 보여야 한다.
- **충돌**: 부록 A-5, §7.2 "1차에 넣지 않는다".

#### input-5 · 문자 주입: [클립보드를 키 입력으로] 버튼과 code 없는 문자 — P3(원안 P2) · feature · M · 세 OS 호스트 / 세 OS 뷰어(VK_PACKET 인식은 Windows 뷰어)
- **RustDesk**: `send_clipboard_keystrokes`(RustDesk `src/keyboard/shortcuts.rs:70`), 뷰어에 다른 앱이 주입한 VK_PACKET 인식 · 서로게이트 결합(`src/keyboard.rs:1741-1787`), 호스트 `KEYEVENTF_UNICODE`(`libs/enigo/src/win/win_impl.rs:251-273` — 서로게이트 쌍의 keyup을 빠뜨린 채 TODO).
- **우리**: code가 ''이거나 'Unidentified'면 버린다(`remote-input-capture.ts:105-107, 237`). KeePass 자동 입력 · 화상 키보드 문자가 원격에 가지 않는다. `KEYEVENTF_UNICODE` grep 0건. 원안의 기대 효과는 과장이었다 — 로그온 · 잠금 화면 암호란(LogonUI)은 input-2 없이는 닿지 않고, Hyper-V VMConnect · 중첩 RDP가 유니코드 주입을 게스트에 전달하는지는 미확인이다(스캔코드 기반이라 전달하지 않을 가능성이 큼, 추정).
- **제안**: 툴바 [클립보드를 키 입력으로]는 일회성 명시 동작으로만(클립보드는 Rust 메인이 읽어 T11 유지). wire `{t:"text"}`(상한 4KiB, 제어 문자 제거, Unknown 호환). 호스트(Windows)는 먼저 `VkKeyScanExW`(전경 스레드 배열)로 글자를 스캔코드 + Shift로 바꿔 넣는다 — 이 경로는 VM 콘솔 · 중첩 RDP · 게임에도 닿는다. 배열에 없는 글자만 `KEYEVENTF_UNICODE`, 서로게이트 쌍은 두 단위 모두 down · up. 넣기 전에 장부의 수식키를 뗀다. X11은 keysym→keycode로 있는 글자만, macOS는 `CGEventKeyboardSetUnicodeString`. code 없는 VK_PACKET 전달은 Windows 뷰어에서 key가 한 글자일 때만. 감사에는 내용 없이 길이만(§7.7-10). 로그온 · UAC 화면에 넣는 것은 input-2 이후 효과로 따로 적는다.
- **효과**: 붙여넣기를 받지 않는 대상에 긴 문자열 · 암호를 넣는다. 비밀번호 관리자 자동 입력이 원격에서 된다.
- **위험**: `KEYEVENTF_UNICODE`는 스캔코드 의존 앱에서 깨진다(그래서 모드가 아니라 일회성 동작으로 한정).
- **충돌**: §7.1 "문자 주입 모드 — 미루는 것", §7.2 "`KEYEVENTF_UNICODE` — 요구가 생기면", 부록 A-5. 모드가 아니라 명시적 동작이지만 문자 주입 경로가 새로 생긴다.

#### input-8 · 입력 묶음의 응답 대기 제거(순번 + 재정렬) — P3(원안 P2) · performance · M · 세 OS 뷰어
- **RustDesk**: 키를 훅 콜백 안에서 곧바로 인코딩 · 전송하고 응답을 기다리지 않는다(RustDesk `src/keyboard.rs:153-240`). 상대 마우스는 16ms 배치(`flutter/lib/models/relative_mouse_model.dart:577-630`).
- **우리**: 앞 묶음 invoke가 끝나야 다음 묶음, 응답을 잃으면 500ms 대기(`remote-input-capture.ts:20, 156-175` — Rust async 커맨드 실행 순서 보장이 없어 keyup이 keydown을 앞지를 수 있어서). 단 Rust 커맨드는 `viewer_net_send` → mpsc `try_send`로 끝나 기다리지 않으므로(`src-tauri/src/remote_viewer_link.rs:1213-1244`) 묶음당 비용은 순수 IPC 왕복(ms 단위, 추정)이다. 500ms 정지는 WebView2가 응답을 잃는 드문 경우에만 생기고, 그동안 쌓인 이동은 병합되며 키는 순서대로 다음 묶음에 실린다. 체감 이득이 작을 가능성이 크다.
- **제안**: 먼저 6ec7fc4 계측에 묶음 invoke 왕복 시간과 500ms 유실 대기 횟수를 남긴다. 왕복 p95가 수 ms를 넘거나 유실이 실제로 관측될 때만 묶음에 세션별 단조 seq + Rust 쪽 재정렬 버퍼(구멍이 50ms 넘게 비면 건너뛰고 ReleaseAll 삽입, 순수 함수 + cargo test — 순서 뒤집힘 · 구멍 · 중복)를 넣는다.
- **효과**: 묶음당 IPC 대기와 드문 500ms 정지 제거.
- **위험**: 구멍 처리가 틀리면 keyup 유실로 키가 끼인다 — 새 복잡도.
- **충돌**: 없음.

#### input-9 · 포인터 이벤트의 수식키 보정(핀치 → Ctrl+휠, 포커스 이전 수식키) — P3 · ux · S · 세 OS
- **RustDesk**: 터치 ScaleUpdate를 Windows에서 Ctrl+휠로 주입(RustDesk `src/server/input_service.rs:1235-1254, 1521-1530`), 마우스 down에서 `fix_modifiers`(:1040-1089, 1300-1323).
- **우리**: onWheel · onMouseDown이 ctrlKey/shiftKey/altKey를 보지 않는다(`remote-input-capture.ts:243-283`). 실제 Ctrl+휠은 Ctrl keydown이 이미 나가므로, 문제는 핀치(Ctrl keydown 없이 ctrlKey=true인 휠 — Chromium 동작, 추정)와 포커스 이전에 누른 수식키뿐이다.
- **제안**: onWheel에서 `e.ctrlKey`이고 JS가 보낸 Ctrl이 없으면 `[ControlLeft down, wheel, ControlLeft up]`으로 감싼다(같은 묶음에서 짝, 장부에도 기록). 호스트가 macOS여도 Ctrl 그대로(§7.2). mousedown 보정은 같은 함수로 Shift/Ctrl/Alt만. 판정은 순수 함수 + e2e.
- **효과**: 원격 브라우저 · 이미지 뷰어 · IDE에서 핀치 줌, 포커스 직후 Shift+클릭 범위 선택 정상화.
- **위험**: 실제 Ctrl 누름과 섞이면 Ctrl 끼임 — 감싼 down/up을 같은 묶음에서 짝짓는다.
- **충돌**: 없음.

#### input-10 · 무인 세션 한정 프라이버시 모드(화면 가리기 + 물리 입력 차단) — P3 · security · L · Windows 우선
- **RustDesk**: 캡처 제외 최상위 창(`WDA_EXCLUDEFROMCAPTURE`로 추정, Win10 19041+ — RustDesk `src/privacy_mode/win_topmost_window.rs:94-130, 190-300`), LL 훅으로 `dwExtraInfo≠100` 물리 입력 차단 · 로컬 Ctrl+P 해제(`src/privacy_mode/win_input.rs:186-265`), BlockInput 500ms 재적용(`src/server/connection.rs:1345-1418`), macOS 감마 0 + CGEventTap. `exclude_from_capture` 모드조차 RuntimeBroker 사본 + DLL 주입 구현을 그대로 쓴다(`win_exclude_from_capture.rs:3`, `win_topmost_window.rs:32-34, 293`, 주입 이유는 미확인). Linux · macOS `block_input`은 아무것도 안 하고 성공을 돌려준다(`src/platform/linux.rs:1955`, `macos.rs:955`).
- **우리**: 비목표(§1.2, T7, §13-Q20 "한계로 수용"). `WDA_EXCLUDEFROMCAPTURE` 창이 우리 캡처에서 빠지는 것은 실측했다(§10 W5). 주입 `dwExtraInfo`는 0.
- **제안**: Q20의 답이 "무인 한정 가리기"로 바뀔 때만. 먼저 격리 VM에서 도우미가 만든 `WDA_EXCLUDEFROMCAPTURE` 최상위 창이 시작 메뉴 · 알림 · 항상 위 창 · 승격 창에 덮이지 않는지 본다(보통의 최상위 창은 다른 topmost · uiAccess 창에 덮일 수 있다, 추정). "창 주인이 우리 프로세스면 충분하다"는 원안 서술은 근거가 약하다. 덮이면 범위를 줄이거나(모니터 끄기 안내) 포기한다. 입력 차단은 주입 INPUT 표식(input-15)을 먼저 하고, LL 훅이 `LLKHF_INJECTED`도 아니고 표식도 아닌 이벤트를 삼킨다. 로컬 해제는 Ctrl+Alt+Del → 세션 종료 + 잠금. macOS · X11은 "지원 안 됨"으로 알리고 빈 구현은 두지 않는다.
- **효과**: 무인 세션 중 지나가는 사람의 화면 열람 · 키보드 조작 노출(§10) 제거.
- **위험**: "호스트가 못 보는 조작"이라 보안 요구와 반대 방향 — 무인으로만 묶는다. DisplayLink 등 다른 어댑터 출력에서의 캡처 제외 미확인. LL 훅 지연은 PC 전체 입력 지연.
- **충돌**: §1.2 비목표 "호스트 화면 가리기 · 호스트 입력 차단", §2.2 T7, §13-Q20. 사용자 결정.

#### input-11 · 원격 커서 · 전경 창을 따라 모니터 자동 전환 + 다음/이전 모니터 단축키 — P3 · ux · M · Windows · X11 호스트
- **RustDesk**: `run_window_focus`가 전경 창 중심이 속한 디스플레이를 판정해 통지한다(디스플레이 1개 이하이면 안 함 — RustDesk `src/server/input_service.rs:476-497`; :342-346은 33ms 반복 서비스 등록). 단축키 `switch_display_next/prev/all`(`src/keyboard/shortcuts.rs:22-24`).
- **우리**: 툴바 select만(`src/components/remote/RemoteViewerToolbar.tsx:228-241`, `net/host_session.rs:406`, 1초 관문).
- **제안**: 도우미의 1초 도달 조사 자리(`agent/session_guard.rs:248-256` `probe_desktop_if_due`)에서 `GetCursorPos`가 속한 출력을 판정하고, 다른 출력에 연속 N회(예: 1.5초) 머물면 `PointerOnDisplay{displayId}`를 보낸다. 뷰어는 "따라가기" 토글이 켜졌을 때만 SelectDisplay. 판정은 `agent/display_layout.rs` 순수 함수 + 테스트. 단축키는 canvas 밖에서만 받거나 원격으로 가지 않는 조합(input-6 장부)으로.
- **효과**: 다중 모니터 호스트에서 보던 화면을 잃지 않는다.
- **위험**: 재시작 비용(nvenc p50 약 340ms 정지)이 잦으면 거슬린다 — 기본 끔 + 지연 판정.
- **충돌**: 없음.

#### input-12 · 전체 모니터 보기(한 스트림 안 합성) — P3 · feature · XL · Windows 우선, X11
- **RustDesk**: `CaptureDisplays`로 디스플레이마다 스트림을 따로 돌리고 클라이언트가 `kAllDisplayValue(-1)`로 합성, "모니터별 창"도 있다(RustDesk `src/server/connection.rs:4878-4947`, `flutter/lib/models/model.dart:4555-4600`).
- **우리**: 한 번에 하나(§6.8, §10). 뷰어 단방향 스트림 한도 2(§8.1).
- **제안**: 스트림을 늘리지 않고 캡처 자식 안에서 출력마다 Desktop Duplication을 열어 가상 데스크톱 배치대로 한 프레임에 합성(모두 같은 어댑터일 때만), 크기 상자(Q37) 안으로 축소. displayId에 "전체"(예: `u32::MAX`), 입력 기준은 `virtual_desktop_rect_of_outputs`(`agent/inject_windows.rs`). 와이어 계약 · 스트림 한도 · §8.2 검사는 그대로.
- **효과**: 여러 모니터에 걸친 작업을 한눈에.
- **위험**: 축소 흐림, 인코더 부하, Desktop Duplication 동시 4개 한도(§10), 어댑터 혼합.
- **충돌**: §10 "한 번에 모니터 하나", §6.8. 요구가 생길 때까지 미룬다.

#### input-13 · 헤드리스 호스트용 가상 디스플레이(서드파티 IDD "있으면 쓰기") — P3 · feature · L · Windows
- **RustDesk**: amyuni usbmmidd(서명된 서드파티 IDD, RustDesk `src/virtual_display_manager.rs:7-21`)를 연결 시에만 꽂는다. 디스플레이 0개이거나 모든 모드 ≤1024px(`src/server/display_service.rs:18, 971`)면 헤드리스로 보고 1920x1080@60을 꽂고 모니터 수 변화를 30ms 간격 최대 3초 기다린다.
- **우리**: noDisplay 알림 + 더미 HDMI 플러그 안내(§5.6 (f), §7.5, §13-Q23).
- **제안**: 자체 드라이버를 만들지 않는다. 사용자가 직접 설치한 서명된 서드파티 IDD만 감지해 쓰고, 헤드리스 판정은 RustDesk 기준을 참고, 세션 시작 때 켜고 끝날 때 끈다(장치 IOCTL이 드라이버마다 달라 첫 대상 하나로 한정). M0 S1 결과에 따른다.
- **효과**: 모니터를 뗀 미니 PC · 덮개 닫은 노트북 · 서버에 더미 플러그 없이 접속.
- **위험**: 서드파티 드라이버 라이선스 · 배포 조건, 24H2 프라이버시 모드 뒤 복원 실패(RustDesk `win_virtual_display.rs:395-397`), 세션 전환 중 "0개" 오판(`display_service.rs:1030-1046`).
- **충돌**: §13-Q23 "더미 플러그 안내", 부록 A-4 "서명된 드라이버 필요".

#### input-14 · macOS 호스트 다음 단계의 함정 미리 막기(TIS 메인 스레드, Caps 플래그) — P3 · reliability · S · macOS 호스트
- **RustDesk**: 마우스 · 키 주입을 메인 스레드 dispatch 큐에서 실행한다(10.15+에서 다른 스레드의 키 관련 호출은 크래시 — RustDesk `src/server/input_service.rs:640-659, 702-748`). Caps를 가상 입력 상태로 따로 든다(:233-262).
- **우리**: `CGEventPost(kCGHIDEventTap)`, 플래그는 Shift · Control · Alternate · Command 넷뿐이고 AlphaShift가 없다(`agent/inject_macos.rs:90-93`). HangulToggle(TIS)은 "다음 단계"라 버린다(:150-151).
- **제안**: `TISSelectInputSource`를 넣을 때 도우미 메인 스레드(CFRunLoop)로 dispatch하는 경로를 같이 만든다. Caps는 `MacInputState`에 상태를 두고 `kCGEventFlagMaskAlphaShift`를 모든 키 이벤트에 싣는다(input-4와 합침). 주입 자체는 지금처럼 전용 스레드. RustDesk의 키마다 12ms busy-sleep은 넣지 않는다(4.4).
- **효과**: 한/영 버튼을 넣을 때의 크래시 예방, Caps 오입력 방지.
- **위험**: 메인 스레드가 막히면 입력도 막힌다.
- **충돌**: 없음.

#### input-15 · 주입 INPUT 표식(`dwExtraInfo`)으로 현장 입력과 원격 입력 구분 — P3 · security · S · Windows — 검증 단계 추가
- **RustDesk**: 모든 주입에 `ENIGO_INPUT_EXTRA_VALUE`(100)를 싣고 LL 훅에서 자기 주입을 가려낸다(RustDesk `src/privacy_mode/win_input.rs:206, 260`). macOS도 같은 값(`src/platform/macos.mm:331-332, 673`).
- **우리**: 주입 `dwExtraInfo`는 늘 0이다(`agent/inject_windows.rs:182-190`). 호스트에서 "지금 움직인 것이 현장 사용자인가"를 구분할 수단이 없다.
- **제안**: 직접 주입과 D-6 중계 둘 다 `dwExtraInfo`에 고정 표식을 넣는다(한 줄 변경). 단독으로는 쓰이는 곳이 없으므로 input-1 2단계 또는 input-10을 할 때 전제 조건으로 같이 넣는다.
- **충돌**: 없음.

#### (합침) 원본 크기(1:1) · 배율 보기 — session-12로 합친다 — 검증 단계 추가
검증 단계가 입력 영역에서 따로 찾았지만 session-12와 같은 기능이다. 이 단계가 덧붙인 관찰 하나만 session-12에 옮겼다: 호스트는 Hello의 `maxWidth/maxHeight` 상자 안으로 줄이고 이 상자는 접속할 때 한 번만 정해지므로(설계서 514, 973-974), 영상 자체가 상자 크기로 줄어 있으면 1:1 모드는 의미가 없다 — 모드를 바꿀 때 상자를 다시 협상하는 메시지가 필요한지 먼저 확인한다.

### 4.4 도입하지 않을 것

- **키보드 Translate / Legacy 모드**: §7.2가 물리 키를 유일 모드로 골랐고 부록 A-5가 "가상 키 · 문자 주입 모드"를 거절했다. 한/영 · 한글 조합을 호스트 IME가 하는 것이 핵심 요구다. RustDesk도 Translate에서 IME 조합 경로가 없고 Unicode union은 "아직 처리하지 않음"이다(RustDesk `src/server/input_service.rs:2366-2368`). 필요한 문자 입력은 input-5의 명시적 동작으로 충분하다.
- **상대 마우스 모드(게임 · 3D)**: 목표 G5는 코드 편집 · 터미널. §7.3이 포인터 가속(최대 4배 오차) 때문에 거절했다. RustDesk 구현도 재중심 3회 재시도 · 1000Hz 폭주 TODO로 복잡하다(RustDesk `flutter/lib/models/relative_mouse_model.dart:76-86, 717-735`).
- **"로컬 사용자 우선" 자동 제어권 넘김**(1000ms/12px): 부록 A-5가 거절, RustDesk도 호스트 쪽 보호를 "버그가 있고 지연을 더해" 꺼 두었다(RustDesk `src/server/input_service.rs:1171-1233`). input-1 2단계에서 표시 규칙으로만 참고한다.
- **호스트의 눌린 키 6분 타임아웃 해제**: 도우미 장부가 즉시 뗀다. 설계서가 초안의 "10초 무갱신 해제"를 macOS 긴 Shift 드래그 문제로 뺐다(부록 A-5).
- **Linux 호스트의 down→press 변환 · Wayland uinput · 클립보드+Shift+Insert 비ASCII 주입**: X11은 repeat keydown을 이미 버린다(`core/keymap.rs:201-205`). uinput은 루트 서비스 + 머신 전체 주입이라 부록 A-5가 거절. 클립보드를 덮어쓰는 주입은 §7.7 되돌아오기 방지와 충돌.
- **portable_service**: D-6 중계가 입력만 SYSTEM으로 넘기는 더 좁은 구조로 같은 문제를 풀었다.
- **consent.exe 감지용 1초 tasklist 폴링**: control_reach가 프로세스 생성 없이 판정한다(§7.5).
- **show_my_cursor / whiteboard**: 여러 뷰어 동시 접속이 비목표(§1.2), 호스트 화면 오버레이는 T7 배너 감시와 겹친다.
- **Ctrl↔Cmd 교환 옵션**: §13-Q19가 Alt↔⌘ 자리 바꿈으로 정했다. Ctrl↔⌘은 터미널 Ctrl+C의 뜻을 바꾸고 RustDesk 구현은 좌우 구분도 잃는다(RustDesk `src/ui_session_interface.rs:705-710`).
- **원격 해상도를 뷰어 창에 맞춰 바꾸기**: 현장 사용자의 창 배치를 흐트러뜨리고 복원 실패 위험이 있다(RustDesk도 연결이 없어질 때만 복원 — `src/server/display_service.rs:576-608`). 크기 상자 축소(Q28/Q37)와 사다리가 같은 목적을 이룬다. **→ 2026-12-09 사용자 요청으로 대기 목록에 올렸다**(VM · 모니터 없는 PC 용, `remote-rustdesk-adoption-design.md` §1.2 — 세션이 끝나면 반드시 되돌리는 조건으로).
- **RuntimeBroker 사본 + DLL 주입 프라이버시 창 · 가상 디스플레이로 물리 모니터 분리**: 무서명 배포에서 백신 오탐 위험(§10), 24H2 복원 실패(RustDesk `win_virtual_display.rs:395-397`). 화면 가리기를 한다면 input-10의 방식(효과는 VM 실기로 확인)으로 한다.
- **성공만 돌려주는 `block_input`**(Linux · macOS): RustDesk는 `(true, "")`를 돌려줘 막혔다고 거짓 표시한다(RustDesk `src/platform/linux.rs:1955-1957`, `src/platform/macos.rs:955`). "실패를 삼키지 않는다" 규칙의 반면교사다.
- **macOS 키마다 12ms busy-sleep**: launchctl 환경 특유의 우회(RustDesk `src/server/input_service.rs:860-875`), 타이핑 상한 약 83키/초. 같은 증상이 실측되기 전에는 넣지 않는다.
- **디스플레이 변화 감지 1초 → 300ms**: DeviceName 추적으로 1초 감시가 충분하다(§11.3). A81에서 모자란 사례가 나오면 다시 본다.

---

## 5. 세션 부가기능 · 운영 · 뷰어 UX

### 5.1 우리 현재 상태

- **클립보드**: 텍스트만, 128KiB(설계서 §7.7, 1584-1623). 호스트는 도우미가 제어 세션 동안만 arboard로 400ms 폴링(`agent/host_clipboard.rs:21`), Windows는 `GetClipboardSequenceNumber`로 안 바뀐 내용은 읽지 않는다(:118). 뷰어는 Rust 메인이 400ms 폴링하되 창 포커스 + 보이는 제어 탭일 때만(`src-tauri/src/remote_viewer_clipboard.rs:31, 226`). 되돌아오기는 지문으로 막는다. 이미지 · 파일 클립보드는 비목표(설계서 73).
- **파일 전송**(2026-12-03 사용자 결정): 제어 세션 → 별도 문서 창 → 뷰어 net → QUIC 양방향 스트림(RPC 1 + 전송 1, `net/host_file_streams.rs:5, 75-76`). 원시 바이트 64KiB 조각, 압축 없음(`net/file_transfer_io.rs:12, 186-205`). `.gpv-part` → rename(:91-147), 세션이 끝나면 `.gpv-part` 삭제(FT9), 호스트 삭제는 휴지통(R-K8), UNC 거절(FT4). 호스트 zip은 이미 압축된 확장자 50여 개를 저장만(`net/host_file_zip.rs:29-36`). 충돌 답은 덮어쓰기 / 건너뛰기 / 둘 다 유지 + "나머지에도 적용"(`src-tauri/src/file_manager/transfer_run.rs:72-82`). `file-audit.log`는 쓰지만 GUI가 읽지 않는다. 한계: 파일 하나씩 순차(:196-229), 올리기는 파일마다 stat RPC(:587 → `src-tauri/src/file_manager/remote_desktop.rs:294`), 호스트 RPC 초당 50건(`core/file_wire.rs:20`), 세션당 전송 슬롯 1개(`net/host_file_streams.rs:123-130`). 이어받기 · 같은 파일 감지 없음.
- **세션 운영**: Bye가 종료의 정본, 도우미 session_guard가 눌린 키 해제 → 캡처 정지 → (무인이면) 잠금(`agent/session_guard.rs:64-71`). `lock_desktop`은 세 OS 미구현(`agent/desktop_backend.rs:385-400`)이고 net은 모든 세션을 `unattended:false`로 시작한다(`net/host_session.rs:532`). 유휴 시간 초과(T14 · Q12, 설계서 124, 2894)와 전역 긴급 중지 단축키(§5.4)는 코드가 없다. 화면 배너는 2026-12-01 사용자 결정으로 없앴다(설계서 592). 호스트에서 끊는 수단은 패널 [끊기]뿐(`src/components/remote/remote-panel-parts.tsx:108-115`). 앱 닫기 확인은 터미널 수만 센다(`src/App.tsx:148-160`). 세션 중 화면 꺼짐 방지 · 꺼진 화면 깨우기는 있다(§11.2).
- **뷰어 UX**: 접속 하나 = 탭 하나(우클릭으로 새 창), 숨은 탭은 호스트 캡처를 일시정지. 툴바는 권한, 경로 · RTT, fps/kbps/크기/디코드/밀림, 입력→화면 지연, 모니터 선택, 클립보드, 파일, 한/영, 일시정지, 끊기(`src/components/remote/RemoteViewerToolbar.tsx:160-312`). 화면 맞춤은 object-contain 하나(`src/components/remote/RemoteViewerSession.tsx:356`). 화질 선호 · 스크린샷 · 채팅 · 전체 화면 없음. macOS는 단축키 없는 메뉴로 ⌘Q 오작동을 막는다(`src-tauri/src/remote_viewer_menu.rs:1-6`).

### 5.2 우리가 나은 점

- **클립보드 유출 범위가 좁다.** 뷰어 창에 포커스가 있고 보이는 제어 탭일 때만 로컬 클립보드를 읽고 보낸다(`src-tauri/src/remote_viewer_clipboard.rs:226`, 설계서 1595-1604). RustDesk는 서비스를 구독하면 계속 동기화한다(RustDesk `src/server/clipboard_service.rs:80-105`). 단 변경 감지 방식은 RustDesk가 낫다 — RustDesk는 400ms 폴링이 아니라 OS 변경 이벤트(`ClipboardEvent::Changed`, `clipboard_service.rs:80-90`, `src/client.rs:1953-1960`)를 쓴다.
- **승인 창 오조작 방지가 더 강하다.** 타이핑하면 1.5초 무장 타이머가 다시 돌고 처음 제어 허용에는 10초가 걸리며, 동의 창이 떠 있는 동안 net이 원격 입력을 버린다(`src/lib/remote-approval-arming.ts`, 설계서 565-589). RustDesk CM은 클릭 120ms 지연 하나다(RustDesk `src/server/connection.rs:6726-6729`).
- **파일 전송의 보안 경계**: 받는 쪽이 경로를 정하고(FT3), UNC · 장치 경로 거절(FT4), 호스트 삭제는 휴지통(R-K8), `.gpv-part` 원자적 rename. RustDesk는 삭제가 영구이고 `.download` · `.digest`를 남긴다(RustDesk `libs/base/src/fs/download.rs:166-190`).
- **불필요한 압축 CPU를 아낀다(호스트 zip).** 호스트 zip이 mp4 · webp · docx · pdf 등 50여 개를 저장만 한다(`net/host_file_zip.rs:32-36`). RustDesk 제외 목록은 9개지만(RustDesk `libs/base/src/fs.rs:497-501`) 블록마다 결과가 작을 때만 압축본을 보내므로(:1106-1111) 다시 압축해 손해를 보지는 않고 CPU만 쓴다. 우리 목록은 호스트 zip에만 적용되고 파일 바이트 전송에는 압축 자체가 없다.
- **충돌 처리에 "둘 다 유지"가 있다.** RustDesk는 Overwrite/Skip만(RustDesk `flutter/lib/models/file_model.dart:164-200`).
- **품질 진단 지표가 일부 더 깊다.** 밀림(가장 빨랐던 프레임 대비 평균/최대), 입력→화면 지연(중앙값 · 최대), 그리는 경로(webgl/2d)를 보인다(`src/lib/remote-video-decoder.ts:176-204`, `RemoteViewerToolbar.tsx:192-210`). RustDesk 품질 모니터는 Speed · FPS · 지연 · 목표 비트레이트에 Codec · Chroma까지 보인다(RustDesk `flutter/lib/common/widgets/overlay.dart:560-614`). 우리는 품질 단(`rung`)을 받고 있지만 화면에 표시하지 않는다(session-15).
- **숨은 탭은 호스트 캡처 · 인코딩을 멈춘다**(설계서 1932-1934). RustDesk `fps_control`은 디코드 속도에 맞춰 FPS를 낮출 뿐 캡처를 멈추지 않는다(RustDesk `src/client/io_loop.rs:1556-1677`).
- **뷰어 창 격리**: 허용 커맨드 15개, capability 없음, incognito 저장소, 세션 주인 창 검사(설계서 1951-1985, `src-tauri/src/remote_viewer_link.rs`). 디코더 취약점으로 웹뷰를 얻어도 앱 전체로 번지지 않는다. RustDesk Flutter 뷰어에 해당 격리층은 없는 것으로 보인다(추정).
- **세션 종료 정리를 도우미가 직접 한다.** SessionEnd를 읽는 즉시 밀린 일을 건너뛰므로 net이 죽어도 눌린 키가 남지 않는다(`agent/session_guard.rs:64-71, 306-312`).
- **꺼진 화면을 깨운다.** 세션 시작 때 마우스를 한 점 움직여 Desktop Duplication이 프레임을 내게 한다(설계서 2338-2343). RustDesk는 wake lock만(RustDesk `src/server/connection.rs:2448-2468`).
- **상대가 고른 문자열을 로그 · UI에 내기 전에 제어 · 양방향 제어 문자를 지운다**(`core/peer_text.rs`, 설계서 2449-2452).

### 5.3 도입 후보

#### session-3 · 호스트 전역 긴급 중지 단축키 구현(설계 §5.4, 미구현) — P1 · security · S · Windows · macOS · Linux(X11만)
- **RustDesk**: 들어온 연결마다 CM 창(탭 · 경과 시간 · Disconnect)을 호스트 화면에 띄운다(RustDesk `flutter/lib/desktop/pages/server_page.dart:428-560, 868-1130`).
- **우리**: 배너를 없앴고(설계서 592) 호스트 쪽 표시는 타이틀바 원격 버튼의 점, 끊기는 패널 [끊기]다. 설계된 전역 긴급 중지 단축키(설계서 633-640 §5.4, 디버그 빌드는 등록하지 않음 — 2084)는 코드에 없다. 제어 세션이 마우스를 쥐고 있으면 호스트 앞 사람이 패널까지 가기 어렵다. 배너 삭제 뒤로는 이것이 설계상 남은 로컬 끊기 수단이다.
- **제안**: 기존 `tauri-plugin-global-shortcut`으로 릴리스 빌드에만 조합 하나(예: Ctrl+Alt+Shift+F12)를 등록하고, 눌리면 `remote_host_session_stop`과 같은 경로(내리는 변경이라 언제나 허용). 지금 핸들러는 ALT 여부로만 캡처(Ctrl+Shift+X)와 녹화(Ctrl+Shift+Alt+X)를 가르므로(`src-tauri/src/lib.rs:931-952, 1345-1355`) **Code로도 분기**해야 한다(아니면 Alt가 든 새 조합이 녹화로 간다). 등록 실패는 `capture://hotkey-error` 패턴으로 토스트. 원격 주입으로도 눌릴 수 있지만 끊는 방향이라 무해. 패널 · 설정의 "접속 중" 줄에 단축키를 적는다. Wayland는 플러그인이 X11 전용이라 해당 없음.
- **효과**: 호스트 앞 사람이 원격 조작을 끊는 확실한 수단(G1 "호스트가 언제나 끊을 수 있다").
- **위험**: 다른 앱과 조합이 겹칠 수 있다(등록 실패 알림).
- **충돌**: 없음.

#### session-2 · autoApprove 호스트에 뷰어 자동 재접속 — P1 · reliability · M · 세 OS
- **RustDesk**: 1초에서 시작해 2배씩 늘리는 백오프(`_reconnects`, RustDesk `flutter/lib/models/model.dart:123, 1098-1103`), 오프라인이면 약 30초 재시도, 재접속 중 마지막 프레임을 잠깐 유지(:56).
- **우리**: [다시 접속]만(설계서 2303-2305 — 뺀 이유는 승인 창 반복, `src/components/remote/RemoteViewerSession.tsx:397`). autoApprove 기기는 승인 창이 없다(`net/host.rs:204`). HelloAck에 자동 승인 여부가 없고(`core/wire.rs:280-290`) 호스트 감사 `SessionStarted`에만 있다(`core/host_control_messages.rs:184-186`).
- **제안**: HelloAck에 `autoApproved: bool`(serde default false, minor 유지). 뷰어 탭은 이 값이 true이고 끊긴 사유가 망 단절 · idle timeout일 때만(Bye `hostStopped` · `peerRemoved` · `idle`(session-4) 등 의도적 종료 제외) 1→2→4→8초, 최대 2분 백오프로 같은 탭에서 `remote_viewer_connect`를 다시 부른다. 망 단절 뒤 호스트는 idle 30초(설계서 2298-2300)가 지나야 옛 세션을 놓으므로 그 사이 재접속은 수신 세션 한도에 걸려 Busy로 거절된다 — **Busy는 백오프를 계속할 사유**로 다룬다. 호스트가 그 사이 autoApprove를 껐다면 승인 창이 한 번 뜨고, HelloAck `autoApproved=false`로 루프가 멈춘다. 접속 중에는 마지막 프레임을 흐리게 남기고 "다시 접속하는 중 (n초)". 끊김 판정은 `RemoteViewerEndReason` 분기(`src/lib/remote-viewer-session.ts:17-27`) 재사용.
- **효과**: Wi-Fi 끊김 · 절전 복귀 · 릴레이 재시작 뒤 아무것도 누르지 않아도 화면이 돌아온다.
- **위험**: 연결 한도(기기당 2)에 걸리지 않게 이전 뷰어 net이 끝난 뒤에만 다시 띄운다. 호스트가 꺼져 있으면 2분 동안 시도.
- **충돌**: §11.1 "M1a에는 자동 재접속 없음"을 autoApprove에 한해 바꾼다. §1.2 "재접속 유예"(승인 · PIN 생략)와는 다르다 — autoApprove는 원래 승인을 건너뛴다.

#### session-15 · 뷰어 통계에 품질 단 · 인코더 · boost 표시 — P2 · ux · S · 세 OS
- **RustDesk**: 품질 모니터가 Target Bitrate(TestDelay.target_bitrate) · Codec · Chroma를 보인다(RustDesk `flutter/lib/common/widgets/overlay.dart:560-614`, `libs/base/protos/message.proto:705-710`).
- **우리**: 원안의 "뷰어가 호스트 단을 모른다"는 틀렸다. `RemoteVideoStreamHeader`가 인코더 실행마다 `rung` · `fps`를 싣고(`core/wire.rs:318-329`) GUI까지 온다(`src-tauri/src/remote_viewer_link.rs:1786-1789`, `src/lib/ipc.ts:4206`). 단이나 boost가 바뀌면 새 CaptureStart → 새 실행 → 새 머리가 온다(`net/host_session.rs:378-396`). 화면에 보이지 않을 뿐이다. 머리에 없는 것은 boost와 인코더 이름이고, 인코더는 강등될 때만 `EncoderFallback` notice로 온다(`core/wire.rs:124-125`). 2026-12-08 흐림 진단 때 호스트 로그를 따로 봐야 했다(설계서 §6.7).
- **제안**: 새 메시지를 만들지 않는다. (1) 이미 오는 `VideoHeader.rung` · `fps`를 통계 줄 툴팁(`t.videoStatsTitle`)에 표시(와이어 변경 0). (2) 머리에 `#[serde(default)] boost: bool`과 `encoder: String`(`sanitize_peer_text` + 길이 상한)을 더한다 — 머리는 실행당 하나라 건수 상한 문제가 없고 옛 뷰어는 무시한다. 단이 바뀔 때 앱 로그에 한 줄.
- **효과**: "흐리다"를 뷰어 화면만으로 단 하강 / 인코더 강등 / 대역으로 가른다.
- **위험**: 상대가 준 문자열 표시 — 기존 peer_text 사용.
- **충돌**: 없음.

#### session-1 · 원격 파일 올리기의 작은 파일 처리량 — P2(원안 P1) · performance · S(1단계) / M(2단계) · 세 OS
- **RustDesk**: 받는 쪽에 목록 전체를 한 번에 보내지만(`FileTransferReceiveRequest.files`, RustDesk `libs/base/protos/message.proto:493-499`), overwrite detection이 켜져 있으면 **파일마다** `FileTransferDigest`를 보내고 `SendConfirmRequest`를 기다린다(RustDesk `libs/base/src/fs.rs:999-1011, 1035-1039, 1125-1146`). RustDesk도 파일마다 1 RTT를 쓴다 — 원안의 "보내는 쪽이 파일마다 묻지 않는다"는 틀렸다. 동시 전송 N개는 RustDesk 기법이 아니라 우리 아이디어다.
- **우리**: 올리기는 파일마다 stat RPC → upload 머리/응답 → 바이트 → 최종 응답으로 파일당 약 3 RTT(`transfer_run.rs:587` `fm_upload_file`의 `fm_exists` → `remote_desktop.rs:294` `fm_rd_exists`). 호스트 RPC 초당 50건(`core/file_wire.rs:20`, `net/host_file_streams.rs:32-46`)이라 LAN에서도 초당 50파일 상한. 순차 루프(`transfer_run.rs:196-229`), rpc · transfer 슬롯 각 1(`net/host_file_streams.rs:115-135`). 계산상 릴레이 RTT 100ms에서 1만 개를 올리면 RTT만 약 3000초(추정). `fm_rd_names_in`(`remote_desktop.rs:302`)은 이미 있다. `transfer_run`은 SSH와 같이 쓰는 경로다(:261-273).
- **제안**: **1단계(S)** — 올리기 계획에서 대상 폴더마다 `fm_names_in`(list) 결과를 한 번만 받아 캐시하고 파일별 `fm_exists` RPC를 없앤다. 계획 ↔ 실행 사이 충돌은 upload `overwrite=false`의 `{ err: exists }`로 잡는다. RPC 50/s 상한이 폴더 수에만 걸리고 파일당 비용이 RustDesk 수준(머리 응답 1 + 최종 응답 1)이 된다. SSH 경로도 같이 이득. session-9를 위해 캐시에 크기 · mtime도 담는다. **2단계(M, 1단계 실측 뒤에만)** — 작은 파일(예: 1MiB 미만)에 한해 `transfer_busy`를 세마포어(예: 4)로 바꿔 동시 전송, 스트림 한도를 RPC 1 + 전송 N으로. 옛 호스트는 슬롯 1개라 둘째 전송을 거절하므로 뷰어가 1개로 떨어진다. 진행률 집계(순차 FileStarted/FileEnded)도 고친다.
- **효과**: 1만 개 · RTT 100ms 기준 약 3000초에서 수백 초로(계산, 실측 필요). LAN에서 수백 파일/s(추정).
- **위험**: 2단계는 영상 대역 경쟁(파일 설계서 210 A4), 호스트 디스크 동시 쓰기.
- **충돌**: 2단계만 — 파일 설계서 FT5 · §6 "전송 스트림 1개" 상한 값(자원 상한이지 보안 결정은 아님).

#### session-6 · "끝나면 이 PC 잠그기"(뷰어 탭 토글) + `lock_desktop` 구현 — P2 · security · M · 세 OS
- **RustDesk**: `lock_after_session_end`는 호스트 설정이 아니라 **뷰어가 보내는 OptionMessage 값**이다(RustDesk `src/server/connection.rs:5123-5126`, 뷰어 툴바 `flutter/lib/common/widgets/toolbar.dart:1151`, `consts.dart:153`). 닫는 순간 같은 SessionKey의 더 새 연결이 이미 있으면 잠그지 않는 **즉시 검사**다(30초 유예가 아니다 — :5562-5569, 7171). keyboard 권한이 있는 세션에서만 건다(:5564).
- **우리**: 정리 단계의 LockDesktop은 unattended일 때만 돌고(`agent/session_guard.rs:64-71`) net은 늘 `unattended:false`(`net/host_session.rs:532`), `lock_desktop`은 세 OS 로그만 · `desktop_is_locked`는 false(`agent/desktop_backend.rs:385-400`). autoApprove는 사람의 승인 없이 서는 세션인데(§5.5) 끝나도 화면이 풀린 채 남는다.
- **제안**: (1) `lock_desktop` · `desktop_is_locked` 구현 — Windows는 input-7과 공통(`LockWorkStation`, `windows_session_is_locked` 공유), Linux는 `loginctl lock-session`(고정 절대 경로), macOS는 M2 결론. M2 무인에도 그대로 쓰인다. (2) RustDesk처럼 뷰어 탭별 토글 "끝나면 이 PC 잠그기" — Hello 또는 세션 중 ViewerToHost 메시지로 `lockOnEnd`, 호스트는 Control 세션에서만 받는다. Control 상대는 원래 Win+L을 누를 수 있으므로 새 권한이 아니고, 호스트별 설정도 필요 없다. (3) 유예 타이머 대신 정리 시점에 같은 기기의 새 세션이 이미 서 있으면 잠그지 않는다(수신 세션 한도 1 · idle 30초 때문에 실제로는 드물다, 추정). 자식 모드는 잠금 화면을 넘지 못하므로 토글 옆에 "잠그면 원격으로 다시 들어갈 수 없다"를 적는다.
- **효과**: 원격으로 붙었다 떠난 뒤 PC가 몇 시간씩 풀린 채 방치되는 노출을 없앤다.
- **위험**: 잠기면 현장에 가기 전까지 원격 접근을 잃는다(§11.2, D-6도 보안 데스크톱은 범위 밖) — 그래서 옵트인.
- **충돌**: 원안의 30초 유예는 §11.1 "무인 세션은 끊기는 즉시 잠긴다"와 부딪쳤지만 고친 제안은 유예 타이머를 뺐다. 남는 결정은 "autoApprove 세션은 무인(PIN) 세션이 아니다"를 명시하고 뷰어 쪽 토글을 둘지다(사용자 판단).

#### session-4 · 유휴 자동 끊김(T14 · Q12 미구현분) — P2 · security · S · 세 OS
- **RustDesk**: `allow-auto-disconnect` + `auto-disconnect-timeout`(분, 기본 10). 입력마다 타이머를 리셋하고(`update_auto_disconnect_timer`, RustDesk `src/server/connection.rs:3349` 등) 넘으면 재시도 금지 사유(`send_close_reason_no_retry('...inactivity')`)로 끊는다(:5974-5993, 1262-1264).
- **우리**: T14 "유휴 타임아웃(SHOULD)"과 Q12 권장 "유인 유휴 15분 / 30분마다 계속 확인"이 설계에만 있다(설계서 124, 2894). 유휴 관련 코드는 `FILE_TRANSFER_IDLE_TIMEOUT_MS`(`core/file_wire.rs:18`)뿐이다.
- **제안**: `net/host_session.rs` 세션 상태에 마지막 Input 수신 시각. `host.json`에 `idleDisconnectMinutes`(0=끔), 기본은 제어 세션 15분 · 보기 전용 끔. 넘으면 `Bye { reason: idle }` — 새 종료 사유이므로 enum Unknown 폴백 확인, 뷰어 문구 추가, 이 사유일 때 자동 재접속(session-2) 안 함. 감사 `SessionEnded`에 사유. 설정 › 원격에 숫자 칸(내리는 방향은 언제나, 늘리거나 끄는 것은 §5.7 ① Busy 규칙). 30분 계속 확인 창은 별도 UI라 뺐다.
- **효과**: autoApprove · 유인 제어 세션이 방치된 채 열려 있는 시간을 묶는다.
- **위험**: 원격으로 긴 빌드를 제어 권한으로 지켜보는 패턴이 끊긴다. 기본값(15분 vs 끔)은 사용자가 정한다.
- **충돌**: 없음(설계 미구현분).

#### session-5 · 메인 창 닫기 전에 원격 세션 확인 — P2 · ux · S · 세 OS
- **RustDesk**: 업데이터가 연결이 하나라도 있으면 설치를 30분 미루고 설치 직전에 한 번 더 확인한다(RustDesk `src/updater.rs:121, 172, 232`). 탭 닫기 확인 옵션(`flutter/lib/consts.dart:176`).
- **우리**: 닫기 확인은 PTY 수만 받는다(`src/App.tsx:148-160` `listen<number>`, `src-tauri/src/lib.rs:1997`). §11.5가 "원격 세션 진행 중 확인 — M1a에는 아직 없다"로 남겼다(설계서 2425-2429). 원안의 업데이트 부분은 틀렸다 — 2026-12-07~08 Windows 무창 업데이트(`DOCS/windows-silent-update-design.md:3, 11-12, 80`)로 원격에서 누른 업데이트가 원격에서 끝나고 새 앱이 `start_if_enabled`로 원격 수신을 되살리며, 권한 창 경로에는 원격 세션 확인(K9)이 이미 있다(`src/stores/updater.ts:62, 249`).
- **제안**: 범위를 메인 창 닫기로 줄인다. `app://close-requested` payload를 `{ terminals, remoteHosting, remoteViewing }`으로 바꾸고(TS 타입 같은 커밋), 수신 세션이 있으면 "닫으면 이 PC로 들어온 원격 접속이 끊기고 앱을 다시 켤 때까지 접속할 수 없습니다"를 문구에 넣는다. 끄기 전에 `Bye { hostShutdown }`(§11.5). 업데이트 경로는 손대지 않는다(송신 탭이 업데이트로 끊긴다는 안내만 선택).
- **효과**: 원격으로 조작하던 PC에서 실수로 창을 닫아 접근을 잃는 사고를 막는다.
- **위험**: IPC payload 변경 — Rust · TS 같은 커밋.
- **충돌**: 없음.

#### session-7 · 호스트가 세션 도중 "보기 전용으로 낮추기" — P2 · security · M · 세 OS
- **RustDesk**: CM 권한 보드에서 키보드 · 마우스 · 클립보드 · 파일을 세션 도중 토글하고 `SwitchPermission` → `PermissionInfo`를 뷰어에 보낸다(RustDesk `src/ui_cm_interface.rs:408-455`, `src/server/connection.rs:862`).
- **우리**: 진행 중 세션에는 [끊기]뿐(`remote_host_session_stop`, `src-tauri/src/commands/remote.rs:663`). 권한은 승인 때 정해진다(§5.3).
- **제안**: `remote_host_session_downgrade(sessionId)` — 내리는 변경이라 §5.7에서 언제나 허용. host net은 permission을 View로 바꿔 Input · ClipboardText를 버리고(기존 보기 전용 경로), 열린 파일 스트림은 reset + `.gpv-part` 삭제(세션 끝 정리 재사용), 도우미에 클립보드 스레드 정지, 뷰어에 `HostToViewerMessage::PermissionChanged { permission }`(옛 뷰어는 Unknown으로 버리지만 호스트가 입력을 버리므로 안전). 패널 "접속 중" 줄에 [보기만]. 올리기(View→Control)는 넣지 않는다(§5.7 상승 명령).
- **효과**: 끊지 않고 화면 공유만 남긴다. 의심스러울 때 즉시 입력 · 파일 차단.
- **위험**: 도우미 클립보드 · 입력 상태를 세션 가운데에서 바꾸는 테스트가 필요하다.
- **충돌**: 없음.

#### session-8 · 호스트 GUI에 파일 전송 기록(`file-audit.log`) 보이기 — P2 · ux · S · 세 OS
- **RustDesk**: CM에 파일 전송 로그 페이지(Send/Receive/Delete/Create Folder/Rename — RustDesk `flutter/lib/desktop/pages/server_page.dart:1250-1330`).
- **우리**: `net/host_file_audit.rs:13`이 쓰기만 하고 GUI가 읽지 않는다(src · src-tauri/src grep 0건). 접속 기록 화면은 audit.log만(`src/i18n/text-remote.ts:187, 597`).
- **제안**: 그대로 따를 선례가 있다 — `HostControlRequest::AuditTail { limit }`(`core/host_control_messages.rs:233, 258`) → `remote_host_audit_tail`(`src-tauri/src/commands/remote.rs:668`) → `src/lib/ipc.ts:3692` `call`. 같은 모양으로 `FileAuditTail`을 더하고, 설정 › 원격 "접속 기록" 옆에 "파일 기록" 탭(시각 UTC→로컬 · 기기 · 동작 · 경로 · 바이트). 진행 중 세션이면 "접속 중" 줄에 건수.
- **효과**: FT8의 "남긴다"가 "보인다"가 된다.
- **위험**: 경로가 화면에 보인다(감사 파일과 같은 정보). 같은 uid 구성에서 제어 세션이 기록을 지울 수 있다는 한계(§5.7)는 그대로.
- **충돌**: 없음.

#### session-9 · 파일 전송에 "같은 파일 건너뛰기"(크기 + 수정 시각) — P2 · ux · S · 세 OS
- **RustDesk**: `is_write_need_confirmation`이 `modified_time!=0 && 같은 mtime && 같은 size`로 판정해 `identical_file_tip`을 띄운다(RustDesk `libs/base/src/fs.rs:1604-1625`, `message.proto:438-447`).
- **우리**: 충돌 결정 `fm_conflict_decide`는 존재 여부만 본다(`transfer_run.rs:588-606`). 원본 `mtime_secs` · bytes는 계획에 있다(:297, `remote_desktop.rs:118`). `fm_names_in`은 이름 집합만 돌려준다(`transfer_run.rs:268-273`).
- **제안**: 충돌 대화상자에 "같은 파일이면 건너뛰기"(apply_to_rest와 함께 쓰는 체크) 또는 새 답 `SkipIdentical` — 대상 size가 같고 mtime 초가 같으면 묻지 않고 Skipped. "추가 RPC 없음"이 되려면 session-1 1단계의 list 캐시에 크기 · mtime까지 담아야 하므로 같이 한다. 이미 mtime을 복원하므로(:723) 두 번째 동기화부터 효과가 있다.
- **효과**: 같은 폴더 재전송 때 바뀐 것만 오간다.
- **위험**: 1초 안에 같은 크기로 바뀐 파일을 같다고 본다(RustDesk와 같은 한계 — 문구에 명시). FAT/exFAT 2초 해상도는 ±1초 허용(추정).
- **충돌**: 없음.

#### session-12 · 뷰어 화면 맞춤 모드: 창에 맞춤 / 원본 1:1 / 배율 — P2 · ux · M · 세 OS
- **RustDesk**: `view_style` original / adaptive / custom(5~1000%, 근처 스냅), 스크롤 scrollauto / scrollbar / scrolledge(RustDesk `flutter/lib/consts.dart:85-200, 412-419`, `flutter/lib/common/widgets/custom_scale_base.dart:31-62`).
- **우리**: canvas가 언제나 object-contain(`RemoteViewerSession.tsx:356`), WebGL 경로도 contain 자리를 직접 계산한다(`src/lib/remote-video-decoder.ts:572`). 4K 호스트를 1080p 뷰어로 보면 글자가 1/2로 준다. 툴바에 배율 선택이 없다.
- **제안**: 툴바에 맞춤 · 1:1 · 배율 %(탭 수명 동안 유지, 호스트별 `remote-hosts.json` 저장). 1:1은 canvas를 영상 크기(÷dpr)로 두고 바깥 div에 overflow:auto, 가장자리 자동 스크롤. 2d · WebGL 두 경로의 배치를 같이 바꾼다. `remote-input-capture.ts` 좌표 변환을 스크롤 오프셋 · 배율을 넣은 순수 함수 하나로 바꾸고 tsc · e2e로 확인. 1:1에서는 Lanczos를 건너뛴다. **먼저 확인할 것**(검증 단계 추가 관찰): 호스트는 Hello의 `maxWidth/maxHeight` 상자로 줄이고 상자는 접속 때 한 번만 정해지므로(설계서 514, 973-974) 영상 자체가 줄어 있으면 1:1은 의미가 없다 — 모드 전환 때 상자 재협상 메시지가 필요한지 본다.
- **효과**: 고해상도 호스트의 작은 글자를 원본 화소로 읽는다(G5). 작은 호스트를 흐리게 늘이지 않는다.
- **위험**: 좌표 변환이 틀리면 클릭이 엇나간다(기존 e2e 좌표 단언 수정). 1:1에서 휠을 원격 휠로 보낼지 로컬 스크롤로 쓸지 규칙(예: Shift+휠은 로컬).
- **충돌**: 없음(거절 기록 없음).

#### session-14 · 이미지 클립보드(PNG) 동기화 — P2 · feature · M · Windows · macOS · Linux(X11)
- **RustDesk**: arboard 다중 형식(Text · Html · Rtf · ImageRgba · ImagePng · ImageSvg), 이득일 때만 압축(PNG 제외), `valid_rgba_dimensions`로 오버플로 방지(RustDesk `src/clipboard.rs:29-50, 940-1002`).
- **우리**: 텍스트 128KiB만(설계서 1589-1593). 이미지는 §1.2 "클립보드에 실린 파일 · 이미지" 비목표(설계서 73).
- **제안**: 제어 세션 · 포커스 규칙(§7.7 3 · 4)은 그대로, 형식만 PNG 하나 추가. 제어 스트림(256KiB)을 막지 않게 `clipboardImage` 스트림 종류를 따로 두고 상한 예: 16MiB · 8192×8192. arboard RGBA를 PNG로 인코딩해 보내고, 받는 쪽은 디코드 전에 크기 · 차원 검사(악성 상대 기준). 지문은 PNG 바이트 해시. 128KiB 넘는 텍스트도 같은 스트림으로. 파일 목록(CF_HDROP)은 여전히 넣지 않는다.
- **효과**: 원격 스크린샷 · 이미지 복사를 로컬에 바로 붙여 넣는다. 텍스트 128KiB 제한도 풀린다.
- **위험**: 이미지 디코더(png 크레이트) 공격면, 영상 대역 경쟁. 호스트 macOS · Wayland는 Unavailable(§7.7-8).
- **충돌**: §1.2 비목표의 이미지 부분을 뒤집는다. 거절 근거 R18("붙여넣기로 임의 경로에 파일이 떨어짐")은 이미지 바이트에는 직접 해당하지 않는다. 사용자 결정(파일은 계속 비목표).

#### session-10 · 큰 파일 이어받기(`.gpv-part` 보존 + offset) — P3(원안 P2) · reliability · M · 세 OS
- **RustDesk**: `<file>.download` + `<file>.digest`(mtime · size)를 남기고, 다시 시작하면 digest가 맞고 `.download` 크기 > 0일 때 OffsetBlk로 seek(RustDesk `libs/base/src/fs.rs:1223-1325`, `FileTransferDigest.transferred_size` · `is_resume`, `SendConfirmRequest.offset_blk`). 작업 목록을 PeerConfig에 저장해 재로그인 뒤 Resume(`src/client/io_loop.rs:1066-1130`).
- **우리**: 실패 · 취소 · 세션 끝에서 `.gpv-part`를 지운다(`net/file_transfer_io.rs:147` Drop, FT9). 머리에 offset이 없다(파일 설계서 84-86).
- **제안**: download · upload 머리에 선택 필드 `offset`(옛 상대는 무시 — 뷰어는 응답의 offset 반영 여부로 판정). 보존은 "망 단절 · idle로 끝난 것"만, 사용자 취소 · 크기 불일치는 지금처럼 지운다. `.gpv-part.json { size, mtimeMs, src }`, 원본 size · mtime이 같고 part가 size보다 작으면 그 길이부터(끝 64KiB 정도는 버리고 잇는 편이 안전, 추정). 호스트 보존 part는 세션 끝 24시간 뒤 삭제. 뷰어 실패 줄에 [이어서 받기].
- **효과**: 1GB 전송을 90%에서 재시작하면 약 0.9GB를 아낀다. 이득은 릴레이에서 대용량이 끊길 때로 좁다.
- **위험**: 보존 part 누적(정리 규칙 필수).
- **충돌**: 파일 설계서 FT9("세션이 끝나면 `.gpv-part`를 지운다")를 "망 단절은 보존"으로 바꾼다.

#### session-11 · 파일 바이트 블록 압축(협상형, 릴레이에서만) — P3(원안 P2) · performance · M · 세 OS
- **RustDesk**: 128KiB 블록마다 제외 확장자가 아니면 압축하고 결과가 작을 때만 `compressed=true`(RustDesk `libs/base/src/fs.rs:1059, 1106-1111`, 제외 목록 9개 :497-501). 압축기는 `hbb_common::compress`인데 소스가 libs 안에 없어 zstd라는 것은 추정이다.
- **우리**: 원시 64KiB 조각(`net/file_transfer_io.rs:12, 186-205`). zstd는 Cargo.lock(11961)에 있지만 reqwest 피처로 메인 패키지에만 들어간다. `remote/net`은 이미 zip(`features=["deflate"]`, `src-tauri/remote/net/Cargo.toml:23`)으로 deflate(flate2)를 끌고 온다. v0.24.0 호스트 zip(`net/host_file_zip.rs`)이 "텍스트가 많은 폴더 받기"에 이미 수동 압축 경로가 된다 — 남는 이득은 올리기와 단일 큰 텍스트 파일 받기뿐이다.
- **제안**: 새 의존성 없이 net에 있는 deflate로 협상형 `encoding`(블록 `[u32 원본길이][u32 압축길이 | 0x8000_0000=비압축][본문]`)을 두고 릴레이 경로에서만 켠다. host zip의 STORED 확장자는 비압축. 받기는 "호스트에서 zip으로 묶은 뒤 받기" 안내로 먼저 대신하고, 블록 압축은 릴레이에서 텍스트를 올리는 수요가 확인될 때 넣는다. 압축 폭탄 상한(블록 원본 길이 · 누적 size)은 필수.
- **효과**: 텍스트가 많은 릴레이 올리기에서 대역 · 시간 감소(추정, 실측 필요).
- **위험**: 압축 폭탄, "size개 날 바이트 + FIN" 계약 변경이라 협상 필드 필수.
- **충돌**: 파일 설계서 §5 "날 바이트에는 조각 프레임이 없다"를 협상된 경우에 한해 바꾼다.

#### session-13 · 뷰어 전체 화면 토글 — P3(원안 P2) · ux · S · 세 OS
- **RustDesk**: 전체 화면 단축키(primary+alt+shift+Enter), 툴바 접기 · 숨기기 · 드래그 · 가장자리 도킹(RustDesk `flutter/lib/common/widgets/keyboard_shortcuts/shortcut_constants.dart:80-125`, `flutter/lib/desktop/widgets/remote_toolbar.dart:1898-1964`).
- **우리**: 32px 탭 줄과 최소화 · 최대화 · 닫기만(`RemoteViewerToolbar.tsx:1-4, 140-145`), 전체 화면 grep 0건. 최대화가 이미 있으므로 돌려받는 면적은 탭 줄 32px과 작업표시줄뿐이다(1080p에서 약 7%, 계산).
- **제안**: 뷰어 허용 목록에 `remote_viewer_set_fullscreen(on)`(자기 창에만, Rust가 부른 창 라벨로 `set_fullscreen`). 전체 화면에서는 탭 줄을 숨기고 위쪽 2px에 0.4초 머물면 내려온다. 해제는 같은 버튼 또는 원격으로 보내지 않는 로컬 조합 하나(예: Ctrl+Alt+Shift+Enter, `remote-input-capture.ts`에 그 조합만 예외).
- **위험**: 허용 목록 15→16(e2e 74 목록 단언 갱신). 빠져나갈 길을 잃지 않게 단축키 + 가장자리 표시 둘 다.
- **충돌**: 없음.

#### session-16 · 뷰어 화질 선호(선명 우선 · 균형 · 반응 우선) — P3 · ux · M · 세 OS
- **RustDesk**: 프리셋 Best(ratio 1.5) / Balanced(0.67) / Low("Optimize reaction time", 0.5)에 해상도별 base bitrate를 곱하고, 사용자 FPS 5~120(RustDesk `libs/scrap/src/common/codec.rs:893-945`, `src/server/video_qos.rs:51-67`).
- **우리**: 사다리가 자동으로만 정한다(설계서 1243-1290, `net/host_session.rs:378-396`).
- **제안**: Hello에 `qualityPreference: "sharp" | "balanced" | "responsive"`(기본 balanced), 사다리 규칙은 그대로 두고 상하한만 — sharp는 단 2로 내려가지 않고(fps 먼저) 직결 boost 즉시 허용, responsive는 단 1에서 시작. 세션 중 변경은 새 CaptureStart(1초 게이트 안). 툴바 드롭다운, 탭별.
- **위험**: sharp가 혼잡을 무시해 밀림이 커질 수 있다. 영상 파이프라인 후보(video-1 · video-3)와 겹친다 — 그쪽이 먼저 정해진 뒤 본다.
- **충돌**: 없음.

#### session-17 · 세션 중 호스트 배경화면 단색화(옵트인) — P3 · performance · M · Windows · Linux(X11)
- **RustDesk**: `allow-remove-wallpaper` — 첫 인증 때 단색으로 바꾸고 마지막 연결이 끝나면 되돌린다(RustDesk `src/server/connection.rs:7166-7230`, `src/platform/windows.rs:4276-4290`, `src/platform/linux.rs:3302-3335`).
- **우리**: 없다. 단 1 · 2에서는 상한 4M · 1.5M이 걸린다(설계서 1249-1252). 설계서에 거절 기록 없음.
- **제안**: 호스트 설정 "원격 세션 중 배경화면 숨기기"(기본 꺼짐). 도우미가 SessionStart에서 `SPI_GETDESKWALLPAPER` → `SPI_SETDESKWALLPAPER ""`, session_guard 정리에 "배경 복원". 도우미가 죽을 때를 대비해 원래 경로를 상태 폴더에 적고 다음 시작 때 복원. X11 GNOME은 gsettings.
- **효과**: 창 이동 · 최소화 때 인코딩 비트 감소(정량은 실측 필요).
- **위험**: 복원 실패 시 사용자 배경이 사라진다(체감 손해 큼), 호스트 앞 사람에게 바뀌는 게 보인다.
- **충돌**: 없음.

#### session-18 · 현재 원격 화면 저장 · 복사(뷰어 쪽 스냅샷) — P3 · feature · S · 세 OS
- **RustDesk**: `ScreenshotRequest` → 호스트가 인코딩 전 원본을 PNG로 돌려주고 뷰어가 저장 또는 복사(RustDesk `src/server/video_service.rs:822-862`, `src/client/screenshot.rs:11-45`).
- **우리**: 없다. 뷰어 창은 클립보드 · 파일 권한이 없다(T11, 설계서 1951-1960).
- **제안**: 1단계 — 뷰어가 지금 그린 VideoFrame을 OffscreenCanvas → PNG로 만들어 새 허용 커맨드 `remote_viewer_save_snapshot(sessionId, png)`로 넘기고, Rust가 저장 대화상자(경로는 사용자가 고름, 호스트 문자열 미사용) 또는 로컬 클립보드. 크기 상한 = 영상 최대 크기 × 4B, 해상도는 현재 단. 2단계(호스트 원본 PNG)는 캡처 자식 구조상 비용이 커서 미룬다.
- **위험**: Rust가 웹뷰에서 받은 바이트를 디스크에 쓴다 — PNG 시그니처 · 크기 검사, 사용자가 고른 경로에만(파일 쓰기 경로라 검증 강도는 크기와 무관하게 유지).
- **충돌**: 없음.

#### session-19 · 간단한 텍스트 채팅 — P3 · feature · M · 세 OS
- **RustDesk**: `Misc.chat_message(text)`, CM 탭마다 미읽음 카운터, 뷰어 플로팅 창, 답하지 않은 채팅이 있으면 끊긴 뒤에도 CM 창을 남긴다(RustDesk `src/server/connection.rs:850-861, 5572-5578`, `flutter/lib/models/chat_model.dart:177-245`).
- **우리**: 없다(채팅 grep은 승인 창 사기 경고 문구만 — 설계서 506, 559).
- **제안**: `ViewerToHostMessage::Chat { text }` · `HostToViewerMessage::Chat { text }`(Unknown 폴백이라 minor 유지 — `core/wire.rs:291-315`), 2KiB 상한, 초당 5건, `sanitize_peer_text`. 호스트는 원격 패널 "접속 중" 줄 아래 대화 칸 + OS 알림, 뷰어는 툴바 버튼 + 오버레이. 제어 · 보기 전용 둘 다 허용, 감사에는 남기지 않는다.
- **위험**: 사기 유도 문구 통로 — 승인 창의 사기 경고(설계서 561)를 채팅 칸에 고정한다.
- **충돌**: 없음.

### 5.4 도입하지 않을 것

- **클립보드 경유 파일 복사-붙여넣기**(Windows cliprdr · Linux FUSE · macOS placeholder): §1.2 비목표, 근거는 "붙여넣기로 임의 경로에 파일이 떨어진 사례"(R18, 설계서 73). 파일 전송은 받는 쪽이 경로를 정하는 별도 창으로 해결했다(파일 설계서 19-21).
- **오디오 캡처 · 재생 · 음성 통화**: §1.2 비목표(설계서 76). 용도는 코드 편집 · 터미널(G5)이고 3개 OS 캡처 + 뷰어 재생 경로가 새로 필요하다.
- **세션 녹화**: §1.2 비목표(설계서 76). 녹화 전환마다 인코더 재생성(GOP 240)도 사다리 · 재시작 게이트와 부딪친다. 필요하면 뷰어 쪽 화면 녹화(기존 record.rs).
- **원격 인쇄(가상 프린터 → XPS)**: 서명된 프린터 드라이버 필요(무서명 빌드와 충돌), Windows↔Windows만.
- **Show my cursor(호스트 화면 오버레이)**: 배너도 없앴다(설계서 592). 별도 최상위 창 · 글꼴 렌더러, Wayland 불가.
- **짧은 재연결 시 재인증 생략(30초)**: §1.2 "재접속 유예" 비목표(설계서 77, 부록 A-3). 체감 문제는 session-2로 푼다.
- **주소록 온라인 표시 · LAN 발견 · Wake-on-LAN**: 온라인 조회는 ID 디렉터리 서버(신뢰점)나 실제 연결 시도(연결 한도 · 감사)가 필요하다. mDNS · WOL은 §1.2 비목표(설계서 82-83).
- **클립보드 단방향 · 기기별 파일/클립보드 허용 토글**: 사용자 결정 R-K1 "제어 세션이면 파일도 된다, 기기별 토글 없음"(파일 설계서 4, 44). 뷰어 탭별 클립보드 토글은 이미 있다. 제어를 원치 않으면 보기 전용 승인이나 session-7.
- **클립보드 변경 이벤트 listener**: 폴링은 제어 세션 동안만, 뷰어는 포커스된 제어 탭일 때만 돈다. Windows는 시퀀스 번호로 읽기를 건너뛴다. 남는 이득은 호스트→뷰어 최대 400ms뿐이라 OS 세 벌의 listener 코드를 정당화하기 어렵다.
- **Windows 파일 I/O를 사용자 컨텍스트 프로세스(CM)에 위임**: 지금은 자식 모드뿐이라 net이 이미 사용자 권한이다. 서비스 모드 규칙은 이미 설계돼 있다(파일 설계서 152-161, FT7). RustDesk 주석이 인정한 중복 구현 문제(RustDesk `src/ui_cm_interface.rs:1343-1345`)를 미리 들일 이유가 없다.
- **원격 터미널(영속 PTY 서비스)**: 원격 화면 안에서 이 앱의 터미널을 그대로 쓰고, 파일 관리자에 SSH 경로도 있다(`src-tauri/src/file_manager/remote_ssh.rs`). 화면 없이 셸을 여는 새 공격면이고 Windows는 SYSTEM→사용자 토큰 셸까지 필요해 XL.
- **Switch Sides · 입력 차단 · 프라이버시 모드 · 원격 웹캠 · TCP 터널**: 가리기 · 차단은 §1.2 비목표(Q20, 설계서 75 — 무인 한정안은 input-10). 역할 전환은 반대 방향을 따로 페어링하면 된다. 웹캠 · 터널은 요구가 없다(포트 포워딩안은 conn-10).
- **키보드 단축키 재지정(56개 동작)**: 툴바 동작은 10개 안팎이고 원격으로 보낼 키를 가로채지 않는 것이 원칙이다(`src-tauri/src/remote_viewer_menu.rs:1-6`). 전체 화면 해제 조합 하나만 session-13에서 둔다.
- **업데이트 메타데이터 별도 서명층**: Tauri updater가 `latest.json` + `.sig`로 이미 검증한다(서명은 CI에서만).
- **원격 클릭 방지 120ms 가드(CM)**: 동의 창 미결 중 입력 차단(T14, 설계서 587-589)과 무장 지연 · 타자 감지 재무장이 더 강하다. 권한을 올리는 설정 변경은 세션 중과 끝난 뒤 10분 동안 Busy(§5.7 ①).

---

## 6. 설계서와 부딪치는 후보 — 사용자 판단 필요

설계서의 비목표 · 보류 · 사용자 결정과 충돌하는 후보만 모았다. "보류"는 설계서가 재개 조건을 적어 둔 것, "결정"은 사용자 결정을 바꾸는 것, "비목표"는 §1.2를 뒤집는 것이다.

| 후보 | 부딪치는 곳 | 종류 | 판단할 것 |
|---|---|---|---|
| video-1 | 캡처 설계서 §2(50-51) stdin 제어 채널, 설계서 §6.7 "품질은 재시작으로만" | 보류 | 측정(0.2) 결과로 재개 조건이 찼는지 |
| video-3 | 위와 같음 + 설계서 1294-1296(표 6 미반영) | 보류 | NVIDIA를 CBR로 바꿀지(정지 누적 +38%) |
| video-5 | 설계서 §6.2 Wayland 행 · 부록 A-4(옛 계획, bindgen 반대) | 계획 변경 | 의존 선택(libpipewire 바인딩 vs pw 프로토콜 직접) |
| video-7 | 설계서 734 · 2230(RDP 1차 범위 밖) · 2233(gdigrab 23fps) | 범위 | RDP 세션을 범위에 넣을지(측정 뒤) |
| video-8 | 캡처 설계서 §3.1(77) "셰이더 없음" | 원칙 | 비디오 프로세서로 안 되면 셰이더를 허용할지 |
| video-10 | 부록 A-4(HEVC · AV1 미선택), 캡처 설계서 D6 미결 | 결정 미결 | D6 (b)를 진행할지 |
| input-1 2단계 | 설계서 §6.8 "로컬 커서가 조준 기준", §7.1 | 결정 | 제어 세션에서 커서 합성을 끌지 |
| input-2 | 부록 D-6 "UAC 확인 창 · 잠금 화면은 다음 단계", §13-Q5 | 결정 | 유인 세션까지 넓힐지(= UAC 완전 우회 위험 수용) |
| input-3 | 부록 A-5 "SendSAS — 요구가 나오면", §7.2 | 보류 | input-2 이후 요구 여부 |
| input-5 | §7.1 · §7.2 문자 주입 "요구가 생기면", 부록 A-5 | 보류 | 일회성 문자 주입 동작을 허용할지 |
| input-6 | §7.1 "OS 단축키는 가로채지 않는다", 부록 A-5 | 원칙 예외 | 예외 확대와 토글 기본값 |
| input-10 | §1.2 비목표, §2.2 T7, §13-Q20 | 비목표 | Q20을 "무인 한정 가리기"로 바꿀지 |
| input-12 | §10 · §6.8 "한 번에 모니터 하나" | 결정 | 요구가 생기면 |
| input-13 | §13-Q23 "더미 플러그 안내", 부록 A-4 | 결정 | 서드파티 IDD "있으면 쓰기"를 허용할지(M0 S1 뒤) |
| conn-2(qlog 선택) | §9.8 새 의존성(피처) | 의존성 | dev qlog 피처 추가 여부 |
| conn-3 | §9.8(`noq-proto` 직접 의존) | 의존성 | A/B 결과가 이기면 직접 의존 허용 |
| conn-6 | §11.1(2303-2306) M1a "자동 재접속 없음" | 결정 | 유인 호스트에도 승인 대기 1회 제한 재접속을 넣을지 |
| conn-7 | §5.5(647-653) 2026-12-01 "승인 없이 바로 접속"(만료 없음) | 결정 | 미사용 N일 만료와 N 값 |
| conn-8 | §4.3 ⑤′, §13-Q2 (a), §1.2 mDNS, §4.5 주소 문자열에 IP 없음 | 결정 · 비목표 | 서버 없는 LAN 사용 요구가 생겼는지 |
| conn-9 | §13-Q30 (a) | 결정 | 회사망 요구가 확인되면 (b) |
| conn-10 | §2.3 원칙 2(net 능력 최소화), §8.1 스트림 배치 | 원칙 | 별도 설계를 열지 |
| session-1 2단계 | 파일 설계서 FT5 · §6 "전송 스트림 1개" | 자원 상한 | 동시 전송 N과 영상 대역 경쟁(A4) |
| session-2 | §11.1 M1a "자동 재접속 없음"(autoApprove 한정 변경) | 결정 | autoApprove 기기에 자동 재접속 |
| session-4 | (설계 미구현분 — 충돌 없음) | 기본값 | 기본 15분 vs 끔 |
| session-6 | §11.1 "무인 세션은 끊기는 즉시 잠긴다"(원안 유예와 충돌, 고친 제안은 유예 없음) | 결정 | autoApprove 세션 ≠ 무인 세션 명시, 뷰어 탭 토글 도입 |
| session-10 | 파일 설계서 FT9 | 결정 | 망 단절 시 `.gpv-part` 보존 |
| session-11 | 파일 설계서 §5 "날 바이트에 조각 프레임 없음" | 계약 | 협상형 블록 압축(수요 확인 뒤) |
| session-14 | §1.2 "클립보드 파일 · 이미지" 비목표(이미지 부분) | 비목표 | 이미지(PNG)만 허용할지 |

---

## 7. 발견된 기존 결함

비교 중에 드러난, 기능 격차가 아니라 지금 고칠 수 있는 문제다. 검증자가 코드로 확인한 것만 적었다.

1. **사다리 기준선이 정지 화면 0 표본으로 굳는다**(video-4). `core/quality_ladder.rs:110-112`가 모든 표본의 최솟값을 기준선으로 삼고, 정지 화면은 `delay = 0`(`net/host_session.rs:494`)이라 세션 초반 정지 한 번으로 기준선이 0이 된다. 그 뒤 excess = 원시 지연(≈RTT)이라 RTT 200ms 이상 중계에서 단 0으로 돌아오지 못한다. 경로가 바뀌어도 기준선을 다시 잡지 않는다. 테스트 `stable_200ms_rtt_link_returns_to_rung_zero`(:236-252)는 0 표본을 섞지 않아 못 잡는다. 덧붙여 프레임이 드물면(커서 깜빡임 530ms, macOS 1초 재전송) delay가 프레임 간격만큼 뛴다.
2. **VideoAck가 "그린 프레임"이 아니라 "GUI에 넘긴 프레임" 기준이다**(video-2, §14-A70). `net/viewer.rs:609-611`의 decodeQueue는 늘 0이고, 창이 보내는 `last_drawn`은 로그에만 쓰인다(`src-tauri/src/remote_viewer_link.rs:763-764`). 8MiB 역압 안에서 최대 수십 초의 밀림을 사다리가 못 본다. 설계서가 결손으로 적어 둔 항목이다.
3. **소프트웨어 인코더 경로에 정지 직후 화질 보정이 없다**(video-13). `agent/native_capture.rs:306-311`이 원본 None이면 continue하므로 X11 · GPU 없는 Windows에서 흐린 스크롤 마지막 장이 다음 변화까지 남는다. macOS는 1초 재전송으로 우연히 1fps로만 보정된다.
4. **링크가 죽어도 30초 동안 아무 표시 없이 화면이 멈춘다**(conn-1). Ping/Pong이 와이어에 있지만 먼저 보내는 쪽이 없고 뷰어는 Pong을 무시한다(`net/viewer.rs:194`). 정지 화면과 끊김을 구분할 수 없다.
5. **세션 끝 잠금이 어떤 경로로도 돌 수 없다**(input-7 · session-6). `lock_desktop`은 세 OS 모두 로그만 남기고 `desktop_is_locked`는 false다(`agent/desktop_backend.rs:385-412`). 게다가 net이 모든 세션을 `unattended:false`로 시작해(`net/host_session.rs:532`) 정리 단계의 LockDesktop 자체가 돌지 않는다. M2를 넣을 때 둘 다 채워야 한다.
6. **배너를 없앤 뒤 남은 로컬 끊기 수단(전역 긴급 중지 단축키)이 미구현이다**(session-3). 설계서 633-640(§5.4)에 있으나 코드에 없다. 구현할 때 `src-tauri/src/lib.rs:1345-1355` 핸들러가 ALT 여부로만 분기하는 점도 함께 고쳐야 한다.
7. **유휴 타임아웃(T14 · Q12)이 미구현이다**(session-4). 설계서 124 · 2894에만 있고 net에 유휴 타이머가 없다.
8. **메인 창 닫기 확인이 원격 세션을 세지 않는다**(session-5). `src/App.tsx:148-160`은 PTY 수만 본다(§11.5 "남긴 일"). 원격으로 조작하던 PC에서 창을 닫으면 앱을 다시 켤 때까지 접근을 잃는다.
9. **설계서 1294-1296이 실측과 어긋난다**(video-3). "실행 중 비트레이트 변경은 NVIDIA가 무시해 안 쓴다"는 캡처 설계서 표 2 기준이고, NVIDIA CBR · Intel PCVBR이면 따른다는 표 6(455-472)을 반영하지 않았다. 문서 결함이다.
10. **macOS 호스트는 커서를 그리지 않는다**(input-1). 설계서 2629 "남은 것: 커서 그리기". video-6(SCK `showsCursor`) 또는 input-1 1단계로 메운다.
