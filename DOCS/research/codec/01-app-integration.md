# 01 — 앱 통합 조사: 자체 화면 코덱이 들어갈 자리와 제약

> **설계 전 조사(2026-12-16)다.** 실제로 구현한 모양은 브랜치 `screen-codec` 의 `DOCS/remote-screen-codec-design.md` 가 기준이다 — 이 문서의 계획 · 가설 가운데 구현하면서 바뀐 것이 있다.

조사일 2026-12-16 · 대상 `F:\gitpervisor` main(18d6589) · 코드만 읽었다(웹 조사 없음). 저장소 파일은 고치지 않았다.
표기: `file:line` = 이번에 직접 읽은 곳. **[미확인]** = 코드 · 문서로 확인하지 못한 것. **[추론]** = 읽은 사실에서 끌어낸 판단.
수치는 전부 코드 상수이거나 설계서에 적힌 실측이다(설계서 인용은 "설계서 §x"로 밝힌다). 새로 잰 것은 없다.

---

## 0. 결론 먼저(설계자가 바로 쓸 것)

1. **FLV 는 호스트 안에서만 쓰는 파이프 틀이다 — 와이어에 나가지 않는다.** 와이어는 이미 자체 틀(머리 JSON + `[u32 길이][u8 flags][u32 ts][본문]`)이다.
   새 코덱은 FLV 를 버릴 필요가 없다: 캡쳐 자식 → 도우미 → net 구간은 FLV 의 "11바이트 태그 = 길이 + 시각" 틀만 빌리고 코덱 id 만
   새로 두면 감독 루프 · 실행 가르기 · 커서 태그가 그대로 산다. 바꿔야 하는 것은 **AVC 전용 검사 다섯 곳**(§4)이다.
2. **새 코덱은 옛 상대와 "Hello 의 선택 필드 + 스트림 머리의 코덱 필드"로 얹는다.** 지금까지 기능 추가는 전부 `REMOTE_WIRE_MINOR`(=0)를
   올리지 않고 `#[serde(default)]` 필드로 했다(`wantFiles` · `hideVideoCursor` · `canLock`). 옛 뷰어에게 `avcc` 없는 머리를 보내면 **연결이
   끊긴다**(`avcc` 필드에 기본값이 없다 — `wire.rs:486`, 뷰어가 InvalidData → protocolViolation `viewer.rs:409`). 그래서 호스트는 뷰어가
   Hello 로 새 코덱을 알렸을 때만 그 코덱을 보내야 하고, **옛 호스트에 붙는 새 뷰어는 H.264 경로를 계속 가져야 한다**(옛 호스트는 새 필드를
   버리고 H.264 를 보낸다). "H.264 를 쳐다볼 필요 없음"은 **양쪽이 새 판일 때만** 성립한다.
3. **OS 가 주는 변경 · 이동 사각형은 지금 하나도 쓰지 않는다**(DXGI dirty/move · XDamage · PipeWire damage · SCK dirtyRects 전부 0건).
   Windows 는 `AcquireNextFrame` 바로 뒤에 붙일 자리가 있고(`capture_dxgi_windows.rs:649-735`), X11 은 `x11rb` 에 `damage` 피처만 켜면 되며(새
   크레이트 없음), **macOS 는 ScreenCaptureKit 이 아니라 `CGDisplayCreateImage` 라 사각형이 없고, Wayland 는 `gst-launch` 자식의 원시
   stdout 이라 damage 가 지워진다.** 두 OS 는 해시 비교(지금도 전체 memcmp 를 한다)가 바닥이다.
4. **"수백 MB 장기 사전 · 뷰어 상태 동기화"는 지금 구조의 수명 단위와 정면으로 충돌한다.** 인코더는 **캡쳐 자식 프로세스** 안에 있고, 이
   프로세스는 품질 단 변경 · Resume · 모니터 전환 · 커서 토글 · 보안 화면마다 죽고 다시 뜬다(실행 1회 = QUIC 스트림 1개 = 뷰어 디코더 1개).
   자식의 stdin 은 `Stdio::null()`(`capture_supervisor.rs:673`)이고 SYSTEM 중계 자식은 stdin 핸들 자체가 없다(`input_relay_windows.rs:700-702`)
   — **뷰어의 ack 가 인코더에 닿는 길이 없다.** 사전 · 상태 동기화를 하려면 (a) 사전을 세션 수명 프로세스(도우미 또는 호스트 net)에 두거나
   (b) 자식에 제어 입력을 새로 뚫고 단 변경을 재시작 없이 하게 바꿔야 한다. 뷰어 쪽도 `startVideoRun` 이 디코더를 버린다(`remote-video-decoder.ts:811-845`).
5. **뷰어 디코드 자리는 "뷰어 net 이 구조 검사 + WebView Worker(WASM)가 엔트로피 디코드 + 메인 스레드 WebGL 이 붙이기"가 현실적이다.**
   Rust 프로세스(뷰어 net · GUI)에서 픽셀까지 풀면 GUI → WebView 구간이 **초당 32MiB 천장**(250ms × 8MiB, 설계서 §6.5)과 메시지 4MiB 상한에
   걸려 1080p 전체 변경(BGRA 약 8.3MB/장)도 초당 몇 장밖에 못 넘긴다[추론 — 산수]. CSP 는 **같은 출처 파일로 만든 전용 Worker** 안의 WASM 만
   통과한다(문서 CSP 에 `'wasm-unsafe-eval'` 없음 — `tauri.conf.json:15`; Tauri 는 CSP 를 `.html` 응답에만 붙인다 — `vendor/tauri/src/manager/mod.rs:436`).
   이것은 **WebView2 에서만 확인**됐고 WKWebView · WebKitGTK 는 [미확인]이다.
6. **보안 화면 · 로그온 화면에서는 새 코덱이 오히려 이득이다.** 지금 SYSTEM 프로세스는 OS 인코더(MF HW/SW · VideoToolbox)만 쓸 수 있어 Windows N/KN
   판(mfplat.dll 없음)에서는 잠금 · UAC · 로그온 화면이 아예 안 보인다(native 설계서 §3.1). 외부 DLL 없는 Rust 인코더는 SYSTEM 에서도 돈다 —
   다만 그 자식은 **정규형 인자만** 받는 보안 경계(`relay_capture_args_refusal`, `input_relay_windows.rs:432`)를 지나므로 새 `--encoder` 값을 거기 더해야 한다.
7. **H.264 스트림에 기대는 다른 기능은 없다.** 스냅샷은 canvas → PNG(`RemoteViewerSession.tsx:429-466`)라 코덱 무관이고, 세션 녹화는 없다(원격 코드에서
   `record`/`MediaRecorder` 0건). 커서 모양은 FLV script 태그 `gpvC`(`flv.rs:21`)로 실려 제어 스트림 `CursorShape` 가 되므로 새 틀도 그것을 실어야 한다.

---

## 1. 프레임 하나의 길 — 캡쳐에서 캔버스까지

### 1.1 단계표

| # | 어디(프로세스) | 무엇 | 복사 · 경계 | 큐 · 역압 · 상한 |
|---|---|---|---|---|
| 1 | 캡쳐 자식(`agent --capture`, 사용자 또는 SYSTEM) | 원본 한 장: DXGI `AcquireNextFrame` → `CopyResource` → 스테이징 → CPU(`capture_dxgi_windows.rs:714-729, 1100-1125`) / XShm 두 칸 + memcmp(native 설계서 N3) / macOS `CGDisplayCreateImage`(`capture_macos.rs:1-7`) / Wayland `gst-launch pipewiresrc` 자식의 BGRx stdout(`capture_pipewire.rs:1-8`, 파이프 1MiB `GST_PIPE_BYTES`) | GPU→CPU 전체 화면 복사(소프트웨어 경로). 하드웨어 MFT 경로는 GPU 에 머문다 | 루프 간격 1/fps(`native_capture.rs:420-436`), 안 바뀌면 `None` — 인코더에 안 넣음 |
| 2 | 같은 프로세스 | BGRA → H.264(Annex B) → AVCC + avcC(`native_capture.rs:333-378`) → FLV 태그 | 버퍼 복사 1~2회 | 프레임 상한 `VIDEO_FRAME_MAX_BYTES` 4MiB(`wire.rs:25`) — 넘으면 자식이 25 로 끝남(`native_capture.rs:358-361`). 태그마다 `flush`(`:377`) |
| 3 | **프로세스 경계 A**: 자식 stdout 파이프(SYSTEM 중계면 이름 있는 파이프 `\\.\pipe\gitpervisor-remote-capture-…-out`, `input_relay_windows.rs:143-150`) | | 커널 파이프 복사 | OS 파이프 버퍼만 |
| 4 | 도우미(`agent --session`) | `pump_capture_output`: 64KiB 조각 읽기 → 첫 프레임만 FLV 로 들여다봄(채택 판정) → 그대로 net 에 `LocalFrameKind::Video` 로 씀(`capture_supervisor.rs:802-838`, `CAPTURE_OUTPUT_CHUNK_BYTES` 64KiB `:28`) | 조각 복사 + 로컬 프레임 머리 붙이기(`local_frame.rs:56-64`) | `NetFrameWriter` 는 뮤텍스 + 동기 `write_all` + `flush`(`agent/src/lib.rs:376-402`) — net 이 안 읽으면 여기서 막힌다(= 자식 stdout 이 막힌다) |
| 5 | **프로세스 경계 B**: 도우미 → 호스트 net(stdio 또는 pipe/UDS) | 로컬 프레임 `[u32 길이][u8 종류][본문]`, 본문 상한 `LOCAL_FRAME_BODY_MAX_BYTES` = 4MiB + 16(`local_frame.rs:22`) | 커널 파이프 복사 | net 쪽 도우미 이벤트 큐 `AGENT_EVENT_QUEUE` 64(`host_agent_link.rs:30`) |
| 6 | 호스트 net(`net --host`, 사용자 · 서비스 모드는 LocalService) | `CaptureRunSplitter`: 조각이 FLV 파일 머리로 시작하면 새 실행(`host_agent_link.rs:246-284`) → `FlvVideoParser` 가 태그를 `Vec` 로 꺼냄(`flv.rs:132-184`) → `avc_stream_shape`(avcC 자체 검사) → 머리 JSON · 와이어 프레임 `Vec` 조립(`host_session.rs:509-581`) | 태그 본문 `to_vec`, 와이어 프레임 새 `Vec`(2회) | 송신 큐 `VIDEO_SEND_QUEUE_FRAMES` 120 프레임(`host_session.rs:45`); **차면 캡쳐 재시작**(`:931-934`). 재시작 관문 `HOST_CAPTURE_RESTART_MIN_INTERVAL_MS` 1초(`host.rs:38`) |
| 7 | 호스트 net 영상 쓰기 태스크 | 실행 1회 = 단방향 QUIC 스트림 1개, 우선순위 −1(`host_session.rs:302-342`). 죽은 실행은 `reset`(재전송 없음) | QUIC 암호화 · 송신 버퍼 | QUIC 흐름 제어(뷰어 수신 창이 차면 `write` 가 막힘) |
| 8 | **네트워크 경계**: iroh(QUIC) 직결 또는 릴레이 | 뷰어가 받는 단방향 스트림 한도 `VIEWER_ACCEPTS_VIDEO_STREAMS_MAX` 2(`net_endpoint.rs:33`) | | RTT |
| 9 | 뷰어 net(`net --viewer`, 사용자 권한, 탭마다 1개) | 머리 JSON 읽기 → `avc_stream_shape` 로 SPS 해상도 계산 · Hello 상자와 대조 → 프레임마다 4바이트 길이 사슬 · 파라미터 셋 검사 → GUI 로(`viewer.rs:393-456`) | 프레임 `vec![0; …]` 읽기, 로컬 프레임 머리 붙이기(2회) | GUI 큐 `VIEWER_GUI_QUEUE_FRAMES` **8**(`viewer.rs:49`). 실행 머리 10초에 30개 넘으면 끊음(`:60`) |
| 10 | **프로세스 경계 C**: 뷰어 net stdout → GUI(메인 앱) | | 커널 파이프 | |
| 11 | GUI(메인 앱, 터미널 · 비밀을 다 쥔 프로세스) | `forward_viewer_net_output`: 로컬 프레임 읽기 → `[0x02][flags][ts][AVCC]` 로 다시 담아 `Channel<Response>.send`(`remote_viewer_link.rs:866-876, 917-925, 946-…`) | 1회 복사 | **역압**: 창이 안 돌려준 바이트 또는 Tauri 큐에 남은 바이트가 `VIEWER_VIDEO_UNFINISHED_MAX_BYTES` 8MiB 를 넘으면 뷰어 net stdout 읽기를 멈춤(`:94, 253-274`, 50ms 폴링 `:120`). 보고 없이 10초 = 세션 끝(`VIEWER_FRAMES_DONE_STALL_TIMEOUT` `:97`). 창으로 가는 메시지 초당 300건(`:117`), JSON 초당 256건 넘으면 protocolViolation(`:110`) |
| 12 | **프로세스 경계 D**: Tauri Channel → WebView | 1KiB 이상은 전 창 공용 큐에 두고 WebView 가 `http://ipc.localhost` fetch 로 가져감(설계서 §6.5 · §9.6, 큐 주인 대조는 vendor 패치) | WebView 프로세스로 복사 | 설계서 §6.5: 250ms × 8MiB = 초당 32MiB 천장 |
| 13 | WebView 메인 스레드 | `parseRemoteViewerLinkMessage`(`subarray`, 복사 없음 `remote-video-decoder.ts:55-68`) → `EncodedVideoChunk` → WebCodecs `VideoDecoder`(`:849-871`) | 청크 생성 시 복사(브라우저 내부) | 250ms 마다 `remote_viewer_frames_done`(`:25`, `:947-952`) |
| 14 | 디코더 출력 | `VideoFrame` → 화가: Windows · macOS = WebGL2 Lanczos 2패스(`:509-…`, `texImage2D(frame)` `:608`), Linux = 2D(`:789`). `preserveDrawingBuffer: true`(`:515`) → 즉시 `close()`(`:916`) | GPU 업로드 | 멎음 3초 · 뒤처짐 300ms × 2초면 새 run 요청(`:28-35`) |

**합계 [추론]**: 호스트에서 사용자 공간 복사 약 6회 + 커널 파이프 2회, 뷰어에서 사용자 공간 복사 약 4회 + 커널 파이프 1회 + WebView IPC fetch 1회.
H.264 비트레이트(최대 16Mbps = 2MB/s)에서는 무시할 양이지만, **무손실 · 준무손실로 비트레이트가 수십 MB/s 로 오르면 12번(32MiB/s 천장)이
먼저 막힌다.**

### 1.2 시간 상수(코드)

| 상수 | 값 | 곳 | 뜻 |
|---|---|---|---|
| `ENCODER_FIRST_FRAME_TIMEOUT_MS` | 2,000 | `core/encoder_fallback.rs:8` | 첫 FLV 영상 태그가 이 안에 와야 그 인코더 채택 |
| `CAPTURE_STOP_TIMEOUT_MS` | 2,000 | `capture_supervisor.rs:138` | 자식 정지 대기 |
| `CAPTURE_DESKTOP_RETRY_MS` / `_MAX_MS` | 1,000 / 8,000 | `capture_supervisor.rs:33,36` | 보안 화면 등 재시도 간격 |
| `HOST_CAPTURE_RESTART_MIN_INTERVAL_MS` | 1,000 | `net/host.rs:38` | 캡쳐 재시작 관문 |
| `CAPTURE_STEP_UP_STILL_MS` / `_WAIT_MAX_MS` | 1,000 / 10,000 | `host_session.rs:395,397` | 올리는 재시작은 화면이 1초 멈췄을 때(최대 10초 대기) |
| `VIDEO_ACK_INTERVAL_MS` | 500 | `wire.rs:39` | 뷰어 `VideoAck` 주기 |
| `VIEWER_VIDEO_DRAWN_MIN_GAP` | 100ms | `remote_viewer_link.rs:174` | GUI → 뷰어 net `VideoDrawn` 최소 간격 |
| `VIEWER_PING_INTERVAL_MS` | 1,000 | `core/link_health.rs:10` | Ping/Pong(RTT 표시용) |
| `MESSAGE_WRITE_TIMEOUT_MS` | 5,000 | `remote_frame_io.rs:20` | 제어 메시지 쓰기 기한 |

---

## 2. OS 변경 · 이동 사각형 — 지금 쓰는가, 어디서 얻나

`GetFrameDirtyRects|GetFrameMoveRects|TotalMetadataBufferSize|Damage|dirtyRects|SPA_META…` 를 `src-tauri/remote` 전체에서 찾은 결과: **주석 한 줄**
(`capture_x11.rs:386` "XDamage 는 재서 넣는다")뿐이다. 즉 하나도 쓰지 않는다.

| OS | 지금 | 사각형을 얻을 자리 | 막는 것 |
|---|---|---|---|
| Windows(DXGI) | `AcquireNextFrame` → `LastPresentTime != 0` 이면 **화면 전체 `CopyResource`**(`capture_dxgi_windows.rs:714-729`), 소프트웨어 경로는 전체를 스테이징으로 읽음(`:1100-1125`) | `take_frame`(`:685`) 안, `ReleaseFrame` 전에 `info.TotalMetadataBufferSize` 만큼 버퍼를 잡고 `GetFrameMoveRects` → `GetFrameDirtyRects`. 그다음 `CopySubresourceRegion` 으로 바뀐 곳만 스테이징 | `windows 0.61` 의 `Win32_Graphics_Dxgi` 피처는 이미 켜져 있다(`agent/Cargo.toml`). 회전 출력 좌표 변환은 이미 있다(`dxgi_surface_to_desktop` `:104`). 소프트웨어 렌더러 장치(VM)에서 메타데이터가 나오는지 [미확인] |
| Linux X11 | 고정 간격 XShm 긁기 + 두 칸 memcmp(native 설계서 N3) | XDamage 확장 | `x11rb` 피처가 `randr shm xfixes xtest` 뿐(`agent/Cargo.toml`) — `damage` 피처를 더하면 된다(같은 크레이트, 새 크레이트 없음) |
| Linux Wayland | `gst-launch-1.0 pipewiresrc` 자식의 원시 BGRx 를 stdout 으로 받음 — damage 메타는 그 틀에 안 실린다(`capture_pipewire.rs:1-8`) | PipeWire 의 `SPA_META_VideoDamage` 는 libpipewire 를 직접 써야 받는다 | 파일 머리의 `ponytail:` 주석이 "libpipewire 를 도우미에 들이지 않는다"를 일부러 고른 것이라고 적는다. 들이려면 그 결정을 뒤집어야 한다. 그때까지는 해시 비교 |
| macOS | `CGDisplayCreateImage` 로 한 장씩(긁기 약 26ms + 행 복사 약 6ms, 3024×1964 실측 — `capture_macos.rs:1-7`), 같으면 안 냄, 1초마다 재전송(`MACOS_UNCHANGED_RESEND_INTERVAL` `:9-10`) | ScreenCaptureKit 의 프레임 정보(dirty rects)로 바꿔야 한다. **native 설계서 §3.3 은 SCK 를 계획했지만 코드는 CGDisplayCreateImage 다** | SCK 전환 자체가 큰 일. 실제 Mac 실기 거의 없음(native 설계서 §3.1 "[미실측] 실제 Mac") |

**이동(move/scroll) 사각형을 OS 가 주는 것은 DXGI 하나뿐이다**[추론 — 위 네 API 중]. 나머지 셋은 호스트가 해시로 스크롤을 찾아야 한다(가설 ①의
"해시로 임의 영역 스크롤 복사"는 OS 에 관계없이 필요한 바닥).

---

## 3. 버전 협상과 새 코덱을 얹는 정확한 방법

### 3.1 지금 모양

- **메이저 = ALPN `gpv-rd/1`**(`wire.rs:14`). 설계서 §8.4: 올릴 때 옛 메이저도 같이 받는다.
- **마이너 = `Hello.minor` / `HelloAck.minor`**, `REMOTE_WIRE_MINOR = 0`(`wire.rs:16`). 호스트는 `min(뷰어, 자기)`로 답하고(`host_session.rs:800`)
  뷰어는 로그에 적을 뿐 **어디서도 분기하지 않는다**(`viewer.rs:233-234, 720-725`). 하한 거부 없음.
- **실제 기능 협상은 선택 필드로 한다**: `Hello.want_files` · `hide_video_cursor`(`wire.rs:290-297`), `HelloAck.files` · `auto_approved` · `can_lock`
  (`:373-384`), 머리 `boost`(`:483-484`), `Displays.capture_display_id`. 전부 `#[serde(default)]`(+ false 면 안 실음) — 옛 상대와 JSON 이 같다.
  주석마다 "그래서 minor 를 올리지 않았다"가 붙어 있다.
- **모르는 type** → `#[serde(other)] Unknown`(`wire.rs:350-351, 425-426`) → 무시(`viewer.rs:257`). **모르는 필드** → 무시(`deny_unknown_fields` 는 원격
  와이어에 0건, `display_restore_file.rs` 에만 있음).
- **영상 프레임 flags**: bit0 만 쓰고 나머지 비트는 무시(`decode_video_frame_meta`, `wire.rs:599-602`) — 새 비트를 둘 자리가 있다.
- **로컬 프레임(GUI↔net↔도우미)은 호환을 따지지 않는다**: 첫 프레임 `Version { app }` 이 다르면 거절(`local_frame.rs:102-118`) — 같은 판끼리만 짝.
  그러니 새 메시지를 로컬 enum 에 자유롭게 더해도 된다.

### 3.2 걸리는 곳

- `RemoteVideoStreamHeader.avcc: String` 에 기본값이 없다(`wire.rs:486`). 옛 뷰어는 avcc 없는 머리를 `InvalidData` 로 읽고 **연결을 끊는다**
  (`viewer.rs:406-416`). avcc 가 있어도 `avc_stream_shape` 를 못 지나면 끊는다(`:413-416`).
- 호스트 net 도 자기 캡쳐의 avcC 를 `avc_stream_shape` 로 읽고 못 읽으면 그 실행을 버린다(`host_session.rs:519-526`).
- FLV 파서는 코덱 id ≠ 7 이면 에러(`flv.rs:250-253` `UnsupportedVideoCodec`) → 실행 깨짐(`host_agent_link.rs:274-278`).

### 3.3 권장 얹기(호환 규칙)

1. `Hello` 에 `#[serde(default)] codecs: Vec<String>`(또는 bool 하나). 옛 호스트는 모르는 필드로 버리고 H.264 를 보낸다 — 새 뷰어는 H.264 경로를 유지해야 한다.
2. 호스트는 뷰어가 알린 경우에만 새 코덱을 띄운다. 알렸는지는 `HostViewerHello`(`host_session.rs:80-87`)에 실어 `CaptureStart` 에 넘긴다
   (`CaptureStart` 는 로컬 메시지라 자유롭게 필드 추가 가능 — `local_frame.rs:159-196`).
3. `RemoteVideoStreamHeader` 에 `#[serde(default = "avc")] codec` 과 코덱별 설정 필드를 더하고 `avcc` 에 `#[serde(default)]` 를 준다. **옛 뷰어에게는
   이 머리가 절대 가지 않으므로**(1에서 막힘) 안전하다.
4. `HelloAck` 에 선택한 코덱을 굳이 싣지 않아도 머리가 말해 준다 — 다만 툴바 · 통계 표시용으로 실어도 무해하다.
5. 사전 · 상태 동기화용 역방향 메시지(예: `VideoState { epoch, … }`)는 새 type 으로 더한다. 옛 호스트는 `Unknown` 으로 버린다.
6. **`REMOTE_WIRE_MINOR` 는 올리지 않아도 된다**(지금 관행). 올려도 분기하는 코드가 없다.
7. 무인 호스트를 원격으로만 업데이트하는 사용자가 있으므로(설계서 §8.4) H.264 경로 제거는 "내 호스트들이 새 판" 확인 뒤로 미뤄야 한다.

---

## 4. FLV · avcC 를 전제로 한 코드 — 바꿔야 할 곳 목록

| 층 | 파일 | 전제 | 새 코덱에 필요한 일 |
|---|---|---|---|
| core | `flv.rs` | 코덱 id 7 고정(`:16, 250-253`), `AvcConfig`/`Frame` 항목, 커서 script 태그 `gpvC`(`:21, 212-234`), 태그 상한 = 4MiB + 5(`:25`) | 새 코덱 id 받기(또는 FLV 머리의 다른 표식). 커서 태그는 그대로 쓸 수 있다 |
| core | `avc.rs` | `avc_stream_shape`(SPS 파싱 · 해상도 · 프로파일 66/77/100 · 4:2:0 · 참조 ≤4 `:56-60, 130-205`), `check_avcc_frame_carries_no_parameter_sets`(`:206`), Annex B → AVCC(`:283`), `AVCC_MAX_BYTES` 1024(`:43`) | 새 코덱의 **구조 검사기**(해상도 · 타일 좌표 · 사전 참조 범위 · 예산)를 같은 성격으로 새로 — 호스트 net 과 뷰어 net 이 같이 쓴다 |
| core | `wire.rs` | 머리 `avcc` 필수(`:486`), `fits_viewer_limit`(`:501`), 프레임 4MiB(`:25`), flags bit0 = 키프레임 | §3.3. 4MiB 는 무손실 첫 장에 작을 수 있다[추론] — 쪼개 보내기 규칙 필요 |
| core | `local_frame.rs` | `LocalFrameKind::Video` 의 뜻이 "도우미→net: FLV 조각 / net→GUI: `[flags][ts][AVCC]`"(`:24-30`), 본문 상한 4MiB+16(`:22`) | 뜻 확장 · 상한 재검토 |
| core | `encoder_fallback.rs` | 첫 프레임 2초 = 채택(`:8`) | 그대로 쓸 수 있다 |
| core | `quality_ladder.rs` | 단 = 재시작으로 바꾸는 3단(`:12-19`) | §5 |
| agent | `native_capture.rs` | `NativeCaptureEncoder` 4종(`:42-62`) · 인자 파서(`:144-194`) · `BgraH264Encoder` 트레이트(`:383-390`) · `FlvStreamWriter`(Annex B 가정 `:317-379`) · `run_bgra_capture` · `OpenH264StillRefine`(`:489-528`) | **새 `--encoder` 값 + 새 트레이트**(BGRA + 바뀐 사각형을 받는) — 진입점으로 가장 깨끗하다 |
| agent | `capture_supervisor.rs` | 첫 프레임 판정이 FLV 파서(`:802-849`), 보안 화면 대역 규칙이 `openh264` 이름을 안다(`:117-123`) | FLV 틀을 유지하면 판정 코드 그대로 |
| agent | `capture_args.rs` | 후보 표 · 단별 크기/fps/kbps(`:70-77`), boost × 2(`:80-98`), 가짜 후보 = openh264(`:39-50`) | 새 후보 추가, 단 표의 뜻 재정의 |
| agent | `session_guard.rs` | `encoder_candidates_for_this_host` — openh264 권한 거르기(`:312`) | 새 인코더는 권한 무관 |
| agent | `input_relay_windows.rs` | SYSTEM 캡쳐 인자 정규형 검사(`:432-443`) — 파서 · `to_child_args` 왕복 | 새 인코더 이름이 파서에 들어가면 자동으로 따라온다(테스트 `:1971-1975` 갱신) |
| agent | `h264_*.rs`, `capture_dxgi_windows.rs` 의 하드웨어 경로 | MFT 이벤트 스레드가 FLV 를 직접 쓴다(native 설계서 N2) | 새 코덱은 소프트웨어 경로(`DxgiBgraSource` `:1067-1131`)에 붙는다 |
| net | `host_agent_link.rs` | 실행 경계 = 조각이 FLV 파일 머리로 시작(`:246-284`) | FLV 틀 유지면 그대로 |
| net | `host_session.rs` | `relay_capture_chunk` 의 `avc_stream_shape` · 머리 조립(`:509-581`), 사다리 표본(`:589-600`) | 코덱별 분기 |
| net | `viewer.rs` | `forward_one_video_run` 의 avcC · NAL 검사(`:393-456`), `VideoAck` 조립(`:319-331`) | 새 구조 검사기, 새 역방향 메시지 |
| GUI | `remote_viewer_link.rs` | 영상 메시지는 불투명 바이트(`:866-876`) — 코덱 무관. 도착 지연 계산은 ts 만 씀(`:880-915`) | 거의 그대로 |
| TS | `remote-video-decoder.ts` | `avc1.` 코덱 문자열(`:88-93`), 접속 전 탐침 `avc1.640028`(`:41-42, 377-387`), `RemoteVideoCanvasDecoder` = WebCodecs(`:750-992`) | 새 디코더 클래스. **WebGL 화가(`:509-…`)와 통계 · 멎음 판정은 재사용** |
| TS | `RemoteViewerSession.tsx` | 탐침 실패 → `decoderUnsupported`(`:377`), 메시지 분기(`:345-362`) | 코덱별 디코더 선택 |
| TS | `ipc.ts` | `RemoteVideoStreamHeader.avcc: string`(`:4476-4487`) | Rust 와 같은 커밋에서 |
| TS | `remote-viewer-session.ts`, `i18n/text-remote.ts` | "H.264 를 풀 수 없음" · "OpenH264 코덱 받기" 문구(`text-remote.ts:428, 459, 499-550, 727-734`) | 문구 정리 |
| 시험 | `core/tests/fixtures/testsrc2_x264_8frames.flv`, `relay_session.rs:55-57`, `host_agent_link.rs:289`, e2e 74 | x264 FLV 고정 파일 | 새 코덱 고정 파일 추가 |

---

## 5. 품질 사다리 · 부스트 · RTT/대역 측정 — 무엇을 재고 무엇을 정하나

- **재는 것**: `VideoAck` 를 받은 순간의 표본(`quality_ladder.rs:27-38`) — ① 지연 = 호스트 최신 캡쳐 ts − 뷰어가 **그린** 프레임 ts(`host_session.rs:595`,
  그린 것은 GUI 의 `VideoDrawn` → 뷰어 net 이 넘긴 것보다 앞서지 못하게 자른 값 `viewer.rs:319-331`) ② 송신 큐 프레임 수(120 중) ③ 뷰어 decodeQueue
  ④ 뷰어 진행 여부(ack ts 가 바뀌었나).
- **정하는 것**: 단 0/1/2 와 boost 하나뿐. 기준선 = 세션 최소 지연, 초과분 > 600ms 또는 백로그 증가가 2초 → 내림, 초과분 < 100ms 이고 송신 큐 0 이 20초 → 올림
  (`quality_ladder.rs:16-19, 113-171`). boost 는 직결에서만(`set_peak_boost_allowed`, `host_session.rs:806, 1005-1011`), 실패마다 대기 두 배(최대 320초), 3번이면 포기.
- **단의 내용**(`capture_args.rs:70-77`): 단 0 = 원본 · HW 60/SW 30fps · 8,000kbps(boost 16,000), 단 1 = 2/3(짧은 변 ≥1080) · 30fps · 4,000kbps,
  단 2 = 1/2(짧은 변 ≥720) · 15fps · 1,500kbps. **바꾸는 방법은 캡쳐 자식 재시작**(새 키프레임, 설계서 §6.7 실측 정지 p50 278~339ms).
- **재지 않는 것**: 대역(처리량) 추정은 없다. QUIC 의 RTT · cwnd · 손실은 로그에만 찍힌다(`conn_log.rs:75-88`, 30초마다 `CONN_STATS_LOG_INTERVAL_MS`). RTT
  는 Ping/Pong 으로 재지만 **표시용**이다(`ViewerNetToGuiMessage::LinkHealth`). 경로(직결/중계)는 boost 허용에만 쓴다.
- **가설 ⑥(대역에 맞춘 손실 → 무손실 점진 보강)에 주는 뜻 [추론]**: 지금 사다리는 "밀리면 해상도 · fps · 상한을 내리고 재시작"이라 상태 동기화 코덱과
  맞지 않는다(재시작 = 상태 버림). 새 코덱에는 인코더 안의 레이트 제어가 필요하고, 그 재료로 송신 큐 깊이(이미 있음)와 cwnd(`path.stats().cwnd`, 이미
  읽을 수 있음)가 쓸 수 있다. 점진 보강의 선례는 이미 있다 — H.264 정지 직후 보정 장(`OpenH264StillRefine` 40장, `native_capture.rs:489-528`; DXGI
  `DxgiStillRefine`, `capture_dxgi_windows.rs:922-943`).
- 단 번호 · 의미는 와이어 머리 `rung`(u8)과 툴바 통계에 보인다(`ipc.ts:4482-4485`).

---

## 6. 뷰어 → 호스트 역방향 신호(지금 모양)

| 메시지 | 주기 · 계기 | 내용 | 호스트가 하는 일 |
|---|---|---|---|
| `VideoAck { runId, lastTsMs, decodeQueue }` | 500ms(`wire.rs:39`) | 그린 마지막 프레임(뷰어 net 이 GUI 의 `VideoDrawn` 으로 만듦) | 사다리 표본. 다른 run 의 ack 는 버림(`host_session.rs:589-600`) |
| `Pause` / `Resume` | 창 숨김 · 탭 전환 · **디코더 오류 복구 · 따라잡기** | 없음 | 정지 / 새 실행(= 새 스트림 · 새 키프레임). 전용 "키프레임 요청"은 없다(설계서 §8.3) — 뷰어가 `Pause` → `Resume` 을 잇달아 보낸다(`RemoteViewerSession.tsx:293-307`) |
| `SelectDisplay` · `VideoCursor` · `SetDisplayMode` | 사용자 조작 | | 재시작(1초 관문) |
| `Ping`/`Pong` | 1초 | nonce | RTT 표시 |
| GUI → 뷰어 net(로컬): `VideoDrawn { runId, tsMs, decodeQueue }` | ≥100ms | | ack 재료 |
| GUI 내부: `remote_viewer_frames_done(bytes, lastDrawn, decodeQueue)` | 250ms | 창이 끝낸 바이트 | 8MiB 역압 장부 |

**없는 것**: 프레임 단위 ack, 뷰어가 가진 상태(캐시 · 사전) 보고, 특정 영역 다시 보내기 요청. 가설 ⑤(상태 동기화)는 이 셋 중 적어도 "가진 상태 보고"를 새 메시지로
더해야 한다. 경로: 창(TS) → GUI(Rust) → 뷰어 net → 제어 스트림 → 호스트 net → **(없음)** → 인코더. 마지막 구간은 §0-4.

---

## 7. 뷰어 쪽 디코드 자리 후보 셋

| | (A) 뷰어 net(Rust 네이티브) | (B) 메인 앱 프로세스(Rust) | (C) 웹뷰 Worker 의 WASM |
|---|---|---|---|
| 데이터 흐름 | QUIC → 디코드 → **픽셀**을 stdout → GUI → Channel → WebView → GL 업로드 | 뷰어 net → stdout → **GUI 가 디코드** → Channel(픽셀) → WebView | 뷰어 net(구조 검사) → GUI → Channel(압축 바이트) → 메인 스레드 → `postMessage`(transfer) → Worker WASM 디코드 → 픽셀을 메인 스레드로 transfer(또는 Worker 의 OffscreenCanvas) → WebGL |
| 넘는 바이트 | 디코드된 픽셀 — GUI 경계와 WebView 경계를 둘 다 넘는다. 1080p BGRA 8.3MB/장, 4K 33MB/장[산수] → 로컬 프레임 4MiB+16 상한(`local_frame.rs:22`)과 WebView 쪽 32MiB/s 천장(설계서 §6.5)에 바로 걸린다. 바뀐 타일만 보내면 줄지만 전체 변경(창 전환 · 스크롤)에서 무너진다[추론] | (A)와 같은 WebView 구간 문제 | 압축 바이트만 — 지금 H.264 와 같은 양 |
| 보안 경계 | 상대 바이트를 푸는 곳 = 사용자 권한 프로세스이지만 GUI 의 비밀(터미널 · DB 비밀번호 · MCP 토큰)과 떨어져 있다(설계서 §3.1 이 뷰어 net 을 따로 둔 이유). Rust 안전 코드면 메모리 결함 범위가 작다 | **피해야 한다** — 설계서 §3.1 이 "QUIC 스택 결함이 GUI 메모리에 닿지 않게"를 분리 이유로 적었다. 디코더 CPU · 메모리 폭주도 터미널 13개를 쥔 프로세스를 멎게 한다 | 렌더러 프로세스 안(WebView2 · WKWebView 는 샌드박스, **WebKitGTK 는 기본 샌드박스 꺼짐** — 설계서 §6.5/§10). WASM 은 선형 메모리 경계 검사가 있다. 뷰어 창은 커맨드 허용 목록 · Channel 큐 주인 대조로 묶여 있다(설계서 §9.3, `remote_viewer_link.rs:59, 124-160`) |
| CSP | 영향 없음 | 영향 없음 | **같은 출처 파일 Worker 만**(`new Worker(new URL("./x.worker.ts", import.meta.url), { type: "module" })`) — `avif-worker-client.ts:37-41`, `avif-encode.worker.ts:4-6`. 문서 CSP 에 `'wasm-unsafe-eval'` 없음(`tauri.conf.json:15`) → 메인 스레드 · blob: · inline Worker 의 WASM 컴파일은 **거절**(prod 모드 실측, memo 설계서 §7.5). Tauri 는 CSP 를 `.html` 응답에만 붙인다(`vendor/tauri/src/manager/mod.rs:436-456`; Linux 는 HTML 에 넣고 Windows · macOS 는 헤더 — `:51-52`). **WKWebView · WebKitGTK 에서 Worker 가 문서 CSP 를 안 물려받는지 [미확인]** — 막히면 `'wasm-unsafe-eval'` 을 더하는 것이 그 설계서의 대비책이다(WebKit 이 그 값을 받는지도 [미확인]) |
| 그 밖 | 그리는 곳이 WebView 밖이면(네이티브 창) 설계서 §6.5 가 "가장 많이 만든다"로 뺐다 | — | Worker 에는 `__TAURI__` 가 없어 Channel 은 메인 스레드에서 받아 넘긴다(설계서 §9.6). `OffscreenCanvas` · `Worker` 는 WebView2 prod 창에서 존재 확인(설계서 §6.5 표). OffscreenCanvas 로 canvas 를 넘기면 지금 스냅샷(`canvas.toBlob`)과 e2e 74 의 픽셀 읽기(다른 canvas 로 `drawImage`)가 그대로 될지 [미확인] — **Worker 는 픽셀만 만들고 메인 스레드의 기존 WebGL 화가가 `texSubImage2D` 로 붙이는 편이 기존 자산을 가장 많이 살린다**[추론] |

**권고 [추론]**: (C) + 뷰어 net 의 구조 검사. 지금 H.264 의 분업(뷰어 net 이 SPS · NAL 을 검사해 상한을 지키고 WebView 가 푼다)과 같은 모양이다.
"수백 MB 장기 사전"을 렌더러 메모리에 둘지가 남는다: 하나의 변형은 **사전(압축 타일 저장소)을 뷰어 net 에 두고**, 사전 참조를 뷰어 net 이 압축 타일
바이트로 풀어 WebView 로 보내는 것이다 — 렌더러는 현재 화면(+ 작은 GPU 캐시)만 쥔다. 대가는 로컬 IPC 바이트 증가(32MiB/s 천장 안에서)와 재디코드
CPU다. 어느 쪽이든 사전 크기 상한은 **뷰어가 Hello 로 선언**하고 뷰어 net 이 강제해야 한다(지금 해상도 상한을 Hello 로 선언하는 것과 같은 꼴 — §6.5).

Linux 뷰어는 지금 WebGL 화가를 쓰지 않는다(`isMac || isWindows`, `remote-video-decoder.ts:789` → 2D 화가). 타일 붙이기를 WebGL 에 기대면 Linux 는 2D
`putImageData` 경로를 따로 재야 한다.

---

## 8. 보안 화면 · 로그온 화면 · 다른 기능

- **보안 화면(UAC · 잠금)**: 권한 입력 중계(SYSTEM)가 캡쳐 자식을 입력 데스크톱에 SYSTEM 으로 띄운다(`input_relay_windows.rs:598, 684-712`). 자식 인자는
  **정규형 검사**를 지나야 하고(`:432-443`), stdout/stderr 는 이름 있는 파이프, stdin 은 없다. OpenH264 는 SYSTEM 에 로드 금지라 대역(`h264_mf_sw`)을
  쓴다(`capture_supervisor.rs:117-123`, native 설계서 §3.1). 새 Rust 인코더는 이 제약이 없다 — **N/KN 판 · Media Foundation 없는 Server 에서도 잠금 · UAC ·
  로그온 화면이 보이게 되는 이득**이 있다[추론].
- **로그온 화면**: 로그온 서비스(SYSTEM) → 로그온 자식이 직접 캡쳐(`logon_child_captures_directly`, `capture_supervisor.rs:125-128`). 같은 `--capture` 경로다.
  macOS 로그인 창은 VideoToolbox(native 설계서 §3.1, 실제 Mac [미실측]).
- **세션 녹화**: 없다(원격 코드에 `record`·`MediaRecorder`·`captureStream` 0건).
- **스냅샷**: canvas → PNG → `remote_viewer_save_snapshot`(PNG 서명 · 64MiB 상한 검사, `remote_viewer_snapshot.rs:16-35`). 코덱 무관 — canvas 가 그림을
  쥐고 있으면 된다(`preserveDrawingBuffer: true`).
- **커서 모양**: FLV script 태그 `gpvC` → net 이 `CursorShape` 제어 메시지로(`host_session.rs:512-516`, `HOST_CURSOR_SHAPE_MIN_INTERVAL_MS` 100ms). 새 틀이
  FLV 면 그대로, 아니면 같은 일을 하는 항목이 필요하다.
- **통계 줄 · 접속 로그**: 머리의 `rung` · `boost` · `fps`, `[remote-conn] first-video-header / first-keyframe`(`host_session.rs:547-564`, `viewer.rs:427-454`).
  "keyframe" 개념이 없는 코덱이면 이 단계 이름의 뜻을 정해야 한다.

---

## 9. 기존 시험 자산을 다시 쓰는 법

| 자산 | 지금 하는 것 | 새 코덱에 쓰는 법 |
|---|---|---|
| `net/tests/relay_session.rs`(2,765줄) | 한 프로세스 안에서 호스트 net + 뷰어 net 을 로컬 테스트 릴레이로 붙이고 **가짜 도우미가 x264 FLV 고정 파일을 4096B 조각으로 흘린다**(`:55-57, 152-155, 548-590`). Pause→Resume 새 run(`:889`) 등 | 새 코덱 고정 파일로 같은 단언(머리 1 + 프레임 N), 옛 뷰어 ↔ 새 호스트 · 새 뷰어 ↔ 옛 호스트 조합(Hello 필드 유무), 상태 보고 메시지 왕복, 상한 위반 시 protocolViolation |
| `bins/tests/remote_processes.rs`(949줄) | 실제 실행 파일(net + 가짜 도우미 + 시험 무늬 자식)로 세션 전체(`:596-…`), 작은 상자 선언(`:652`) | 가짜 후보를 새 인코더로 — **Cisco 라이브러리 없이** 돈다(지금 가짜 후보는 openh264, `capture_args.rs:39-50, 279-281`) |
| `agent/tests/x11_capture_process.rs` · `fake_agent_process.rs` | 자기 자신을 `--capture` 로 띄워 Xvfb 를 잡는다 | XDamage 넣을 때 같은 틀 |
| `capture_test_pattern.rs` | 색 막대 · 색상환(e2e 74 가 색 ≥12 · 채도 ≥200 으로 판정) | 글자 · 스크롤 · 창 전환 무늬를 더해야 화면 코덱의 효율을 잰다(지금 무늬는 화면 내용이 아니다 — native 설계서 N1 "시험 무늬만으로는 어느 모드든 266~302k 라 가리지 못한다") |
| `h264_openh264.rs` 의 `still_picture_measure`(`moving_screen_luma` 1920×1080 합성 · `psnr_y` · ffmpeg 로 H.264 디코드) + `h264_mf_software_windows.rs:485-640`·`h264_mf_windows.rs:588` 의 `#[ignore]` 측정 | 같은 입력으로 인코더별 바이트 · PSNR(Y) · 정지 뒤 보정 곡선 | **새 코덱과 H.264 세 인코더를 같은 입력 · 같은 PSNR 함수로 비교하는 하네스로 그대로 쓴다.** 새 코덱은 Rust 로 직접 풀 수 있어 ffmpeg 가 필요 없다 |
| `avc.rs` 의 `AVCC_VECTORS`(실제 인코더 벡터 8개) | 검사기가 실제 출력을 자르지 않는지 | 새 구조 검사기의 벡터 시험 모양 |
| `quality_ladder.rs` 의 순수 시험 | 표본 열 → 결정 | 새 레이트 제어도 순수 함수 + 벡터로 |
| e2e 74 prod 블록 | **CSP 가 걸린 실제 창**에서 WebCodecs → canvas 픽셀, 커맨드 허용 목록, 저장소 격리, WASM 컴파일 거절 대조 | Worker WASM 디코더를 넣으면 **반드시** 여기에 "훅 없이 canvas 픽셀" 단언(72-avif 가 본보기, CLAUDE.md 「검증」) |
| `.spike/native-capture`, `.spike/remote`(커밋 안 됨) | N0 · M0 스파이크 코드 | 참고용 — 저장소 규칙상 버릴 코드 |
| VM 실기 도구(`F:\gpv-update-test`, 메모리) | 로그온 · UAC · 잠금 화면 실기 | SYSTEM 경로 실기 |

---

## 10. 위험 · 미확인 목록

1. **WKWebView · WebKitGTK 의 Worker CSP 동작 [미확인]** — 막히면 `'wasm-unsafe-eval'` 추가가 필요하고 그 값의 WebKit 지원도 [미확인].
2. **WebKitGTK 렌더러는 샌드박스가 기본 꺼짐**(설계서 §6.5) — Linux 뷰어에서 WASM 디코더 결함 = 사용자 권한. (A) 뷰어 net 디코드가 Linux 에서는 오히려 나을 수 있다.
3. **4MiB 프레임 상한**(`wire.rs:25`)이 4K 무손실 첫 장에 맞는지 [미확인 — 재지 않음]. 맞지 않으면 쪼개 보내기 + 부분 갱신 규칙.
4. **창으로 가는 메시지 초당 300건 · JSON 256건**(`remote_viewer_link.rs:110-118`) — 타일을 메시지 하나씩 보내면 바로 걸린다. 프레임(갱신) 하나 = 메시지 하나로 묶어야 한다.
5. **8MiB 미반환 상한 · 10초 멎음 끊기** — 뷰어 쪽 디코드가 느리면 세션이 끊긴다. 상한 계산은 지금 "보낸 바이트"라 압축률이 높아질수록 같은 8MiB 에 더 많은 화면이 쌓인다[추론].
6. **사전의 수명**: 캡쳐 자식 재시작(단 변경 · Resume · 모니터 전환 · 보안 화면 · 크래시)마다 상태가 사라지는 구조. 상태를 살리려면 §0-4 의 구조 변경이 필요하고, net → SYSTEM 자식으로 가는 새 입력은 **권한 경계**다(지금 그 경계는 정규형 인자 하나뿐).
7. **macOS 는 사각형 없는 26ms 긁기**, Wayland 는 gst 자식 경유 — 이 두 OS 의 호스트 CPU 예산은 해시 비교 비용에 달렸다 [미측정].
8. **GPU 없는 1~2코어 VM**: 지금 소프트웨어 경로는 `CopyResource` 전체 + CPU 축소(`capture_frame_scale.rs`, 릴리스 1080p→720p 4.5ms · 4K→1440p 18.3ms — native 설계서 N3). 새 코덱의 1코어 처리량은 [미측정].
9. **화면 속 동영상(가설 ④)**: 변환 코덱 영역을 무엇으로 풀지 — WebCodecs(H.264)를 쓰면 "H.264 를 안 본다"가 깨지고, 브라우저 내장 이미지 디코더(`createImageBitmap`)를 쓸 수 있는지(Worker 에서 · CSP `img-src blob:` 와의 관계)는 [미확인]. 특허 판정은 이 조사 범위 밖이다.
