# 원격 데스크톱 — 네이티브 캡쳐 · 인코딩 설계

> 2026-12-01 초안. 본 설계서(`remote-desktop-design.md`) §6 "화면 파이프라인"의 **캡쳐 자식을 ffmpeg 에서 우리 코드로 바꾸는** 설계다.
> 표기: `[확인]` = 이 저장소 코드나 이번 조사에서 직접 본 것, `[가정]` = 재지 않은 것(N0 스파이크가 잰다), `[결정 필요]` = 사용자 몫.

## 1. 왜

v0.18.0 첫 실사용(2026-12-01)에서 Gitpervisor 만 깔린 Windows 호스트에 접속하자 "원격 PC에 화면 캡쳐 도구(ffmpeg · GStreamer)가
없습니다"로 화면이 나오지 않았다. 호스트는 ffmpeg 를 PATH · 관례 경로 · 앱이 받은 사본에서 **찾기만** 한다(`remote_host_link.rs`
`remote_capture_tool`). 사용자 판단: "Gitpervisor 만 받아서 설치하면 원격이 깔끔하게 작동해야 한다 — ffmpeg 에 의존하지 말고 필요한
것을 직접 만들어 넣어라."

ffmpeg 를 떼면 따라오는 것:

- **설치 하나로 끝난다.** 110MB 다운로드도, PATH 탐색도, "도구 없음" 상태도 없다.
- **남의 실행 파일을 띄우지 않는다.** 지금은 PATH 에서 찾은 `ffmpeg` 를 도우미의 권한으로 실행한다 — 무인 접속(M2, 도우미가
  SYSTEM/root)에서는 그대로 권한 상승 경로다.
- **GPL 이 빠진다.** 지금의 소프트웨어 후보 libx264 는 GPL 이다(사용자가 받은 ffmpeg 안에 있을 뿐이지만).
- 캡쳐 → 인코더 사이의 필터 그래프 · 파이프 한 단계가 없어지고, 정지 화면에서 프레임을 안 내는 것 · 키프레임 요청 같은 제어가 우리 손에 온다.

## 2. 핵심 결정 — 계약은 그대로, 자식만 바꾼다

§6.1 의 계약은 **"캡쳐 자식의 stdout = FLV 에 담긴 H.264"**다. 이 계약 뒤의 것은 전부 그대로 둔다 `[확인]`:

- `capture_supervisor.rs` — 자식 스폰 · 첫 프레임 기한 2초 · 인코더 후보 사다리(`EncoderFallback`) · 입력 데스크톱이 다른 곳일 때
  같은 후보로 재시도 · kill + wait · Windows 잡 오브젝트 / Linux `PR_SET_PDEATHSIG`.
- net 의 FLV 가르기(`core/flv.rs`) · 스트림 머리 · 품질 사다리 · 뷰어의 avcC 검사(`core/avc.rs`) · WebCodecs 디코드.

바꾸는 것은 하나다: **캡쳐 자식이 ffmpeg 가 아니라 도우미 실행 파일 자신의 `--capture` 모드**다.

```
지금:  도우미(--child) ──spawn──▶ ffmpeg -f … ddagrab … -c:v h264_nvenc … -f flv pipe:1
바뀜:  도우미(--child) ──spawn──▶ gitpervisor-remote-agent --capture --display 0 --encoder mf-hw --size 2560x1080 --fps 60 --max-kbps 8000
                                   └ stdout: 같은 FLV(머리 9B → avcC 태그 → 영상 태그 …)
```

`CaptureChildSpec { encoder_name, args }` 와 `CaptureRequest { tool, candidates }` 의 모양도 그대로다 — `tool` 이 `current_exe()` 가
되고 `args` 가 우리 인자가 된다. GUI 는 `--capture-tool` 을 넘기지 않고, 상태의 `captureToolFound` 는 늘 참이 된다.

**스레드가 아니라 자식 프로세스로 두는 이유**(같은 프로세스 안에서 돌리는 안을 버린다):

| | 자식 프로세스(채택) | 도우미 안의 스레드 |
|---|---|---|
| 감독 루프 | 한 줄도 안 바뀐다 | 다시 쓴다(스폰 · 거두기 · 첫 프레임 · 종료 코드) |
| GPU 드라이버 · 인코더가 죽거나 멈춤 | 자식만 죽고 다음 후보로 내려간다 | 도우미가 죽어 세션이 끝난다 — 입력 주입 · 세션 정리도 같이 |
| 정지(일시정지 · 단 변경 · 끊기) | kill = 복제 핸들 · 인코더 세션이 OS 손에 확실히 풀린다 | COM 해제 순서 · 멈춘 호출을 직접 풀어야 한다 |
| 보안 데스크톱(UAC · 잠금) | 지금처럼 "자식이 끝남 → 데스크톱이 돌아오면 다시" | 같은 판정을 새로 만든다 |
| 비용 | 실행마다 프로세스 시작(수십 ms `[가정]`) — ffmpeg 보다 가볍다 | 없음 |

단 변경 · 재개마다 새 실행인 것도 지금과 같다. 자식을 죽이지 않고 비트레이트 · 키프레임만 바꾸는 제어 채널(stdin)은 **이번 범위가
아니다** — 재서 필요하면 그때 넣는다.

## 3. 자식 안의 구조

```
[캡쳐 원본] ──▶ [커서 합성] ──▶ [크기 · 색 변환] ──▶ [H.264 인코더] ──▶ [Annex B → AVCC] ──▶ [FLV 쓰기] ──▶ stdout
 OS 마다          OS 마다         GPU 또는 CPU          후보마다            공용(core)            공용(core)
```

공용 조각(순수 함수 — 단위 테스트로 지킨다):

- **FLV 쓰기** — `core/flv.rs` 에 파서의 짝. 파일 머리 → avcC 태그 → 프레임 태그(`ts_ms` = 캡쳐 시각). 왕복 테스트: 쓴 것을
  `FlvVideoParser` 가 같은 항목으로 읽는다.
- **Annex B → AVCC** — `core/avc.rs` 에. 시작 코드로 NAL 을 가르고, SPS(7) · PPS(8)로 avcC 를 만들고, 프레임에서는 7 · 8 · AUD(9)를
  뗀다(뷰어는 프레임 안의 파라미터 셋을 규약 위반으로 끊는다 — §6.5). 결과는 기존 `avc_stream_shape` ·
  `check_avcc_frame_carries_no_parameter_sets` 를 그대로 통과해야 한다(테스트가 그 둘에 물린다).
- **BGRA → I420(+ 축소)** — CPU 경로(OpenH264)의 입력. BT.709 제한 범위. 직접 쓴다(스칼라, 행 단위 — 필요하면 스레드 2~4개로 띠를
  나눈다). 크레이트(`yuv` · `fast_image_resize`)는 N0 가 1080p 변환을 4ms 안에 못 넣을 때만 들인다 `[가정]`.
- **시험 무늬 원본** — 가짜 모드(e2e 74)용. 지금은 `ffmpeg lavfi testsrc2 → libx264` 라 e2e 도 ffmpeg 가 있어야 돈다. 움직이는 여러 색
  무늬를 코드로 그려 OpenH264 로 낸다 — e2e 의 "1280×720 · 색이 여러 가지 · 프레임이 계속 바뀐다" 단언을 그대로 통과한다.

### 3.1 Windows

| 단계 | 무엇으로 | 비고 |
|---|---|---|
| 캡쳐 | DXGI Desktop Duplication(`IDXGIOutputDuplication`) — ffmpeg `ddagrab` 이 쓰던 그 API | 디스플레이 열거(`displays_windows.rs`)가 이미 어댑터 · 출력 번호를 안다. 변화가 있을 때만 프레임이 온다 |
| 커서 | `GetFramePointerShape`(단색 · 컬러 · 마스크 컬러) + 위치 → **커서 사각형만** CPU 로 읽어 섞고 다시 올린다 | 셰이더를 쓰지 않는다(HLSL 컴파일 의존이 없다). 프레임당 64×64 안팎 |
| 변환(GPU 경로) | D3D11 비디오 프로세서(`ID3D11VideoProcessor`) — BGRA → NV12, 축소도 여기서 | 프레임이 GPU 를 떠나지 않는다 |
| 변환(CPU 경로) | 스테이징 텍스처로 읽어 공용 BGRA → I420 | |
| 인코더 ① | **Media Foundation 하드웨어 H.264 MFT** — 캡쳐 어댑터와 같은 어댑터의 것(NVIDIA NVENC · Intel QSV · AMD AMF 가 전부 MFT 로 나온다) | OS 내장. 벤더별 SDK 셋 대신 인터페이스 하나 |
| 인코더 ② | **OpenH264**(Cisco 바이너리를 실행 중에 로드 — §5 빌드) | 받아 두었을 때만 |
| 인코더 ③ | **Microsoft H.264 소프트웨어 MFT**(`h264_mf_software_windows.rs`) | OS 내장 · 받을 것 없음. Windows N/KN · Media Foundation 없는 Server 에는 없다 |

**인코더 후보(2026-12-16 — OS 마다 시도 순서, `capture_args.rs`)**

| OS | 후보(`encoder_name`) | `--encoder` |
|---|---|---|
| Windows | `h264_mf` → `openh264` → `h264_mf_sw` | `mf-hw` · `openh264` · `mf-sw` |
| macOS | `h264_videotoolbox` → `openh264` | `vt` · `openh264` |
| Linux(X11 · Wayland) | `openh264` | `openh264` |

- `openh264` 는 Cisco 바이너리를 받아 둔 비권한 프로세스에서만 후보에 남는다(`session_guard.rs` 의 `encoder_candidates_for_this_host` —
  SYSTEM · 승격 · root 는 로드하지 않는다). 두 MFT · VideoToolbox 는 OS 것이라 권한 있는 프로세스(Windows 로그온 화면 · 권한 입력 중계,
  맥 로그인 창)에서도 남는다.
- 어댑터 벤더로 거르는 표는 없다(하드웨어 MFT 열거가 어댑터 LUID 로 거른다). 소프트웨어 후보(`h264_mf_sw` · `openh264` · macOS 둘 다)는
  2560×1440 상자 · 소프트웨어 fps 다.
- **Windows 에서 `openh264` 가 `h264_mf_sw` 보다 앞이다(2026-12-16 사용자 결정)** — GPU 없는 PC 의 평소 데스크톱을 0.26 까지 쓰던 인코더로
  돌린다. 실측(이 개발기, 릴리스 빌드, 같은 입력, 30fps): 한 장 인코딩 1코어 1440p `mf-sw` 30.0ms(p95 37.9) 대 `openh264` 11.5ms, 2코어
  1440p 14.0 대 10.8ms, 전체 코어는 같다. 1500k · 15fps 단에서 1080p 54px 스크롤이 멈춘 뒤 2초 동안 `mf-sw` 는 18.9dB 에 머물고 `openh264` 는
  38.1dB 로 회복한다. 움직이는 동안 화질은 `mf-sw` 가 낫다(1080p 54px 8000k 42.1 대 38.6dB).
- **보안 화면 대역**(`capture_supervisor.rs` 의 `security_screen_stand_in`): 지금 후보가 `openh264` 이고 입력 데스크톱이 보안 화면(UAC ·
  잠금)이고 권한 입력 중계가 SYSTEM 캡쳐를 띄울 수 있으면, 그 실행만 뒤 후보 중 `openh264` 가 아닌 첫 후보(`h264_mf_sw`)를 중계로 띄운다.
  후보는 `openh264` 그대로다(뷰어에 encoderFallback 을 보내지 않는다) — 데스크톱이 돌아오면 대역이 화면 탓 코드로 끝나고 다음 실행은
  `openh264` 가 이 사용자로 뜬다. 대역은 세지 않는다: 인코더 탓(24 · 빌드에 없음 · 인자)으로 끝나면 그 요청에서 대역을 접고 `openh264` 를
  이 사용자로 띄운다(22 → 데스크톱 대기). 중계가 대역을 띄우지 못하면 `openh264` 로 간다. 대역의 프레임은 `openh264` 를 채택하지 않는다.
  이 규칙이 없으면 GPU 없는 PC 의 UAC · 잠금 화면이 보이지 않는다(0.27.0 은 `h264_mf_sw` 가 앞이라 중계로 떠서 보였다).
- **macOS VideoToolbox — GitHub 러너(macOS arm64) 실측 통과(2026-12-15, `platform-probe`)**: 넣은 장마다 그 장이 곧바로 나오고 첫 장만
  SPS · PPS · IDR 이다(`videotoolbox_returns_each_picture_at_once_with_one_idr_at_the_head`). Cisco `.dylib`(arm64) · Linux `.so` 도 같은
  회차에서 해시 확인을 지나 로드 · 인코딩했고, Linux 는 도우미 캡쳐 자식이 Xvfb 화면을 잡는 것까지 통과했다(`x11_capture_process`).
  `[미실측]` 실제 Mac 의 화면 · 로그인 창(LaunchDaemon/Agent) 컨텍스트 · Intel Mac · 상한(`DataRateLimits`)이 실제 화면에서 지켜지는가.
  크기 · fps 는 잰 뒤에 하드웨어 값으로 올린다.
- **Windows N · KN 판(Media Feature Pack 없음 — mfplat.dll 이 없다)**: 도우미는 `mfplat.dll` 을 지연 로드하고(`remote/bins/build.rs`) 두 MFT 는
  열기 전에 DLL 유무를 본다(`media_foundation_available`) — 없으면 종료 코드 24 로 끝나 `openh264` 로 내려간다. **권한 있는 프로세스에는
  남는 후보가 없다**: 잠금 화면 · UAC 창 · 로그온 화면은 보이지 않는다(뷰어는 "화면을 기다리는 중…", 입력은 닿는다 — 2026-12-16 VM 에서
  mfplat.dll 이름을 바꿔 실측). 해결은 그 PC 에 Media Feature Pack 을 까는 것이다(`DOCS/TROUBLESHOOTING.md` §22). Cisco 라이브러리를
  SYSTEM 에 로드시키는 식으로 메우지 마라(§5 빌드 — 권한 상승 통로).

**GPU 가 없는 PC**(가상 머신 · 기본 디스플레이 어댑터로 도는 서버): `D3D11_CREATE_DEVICE_VIDEO_SUPPORT` 를 단 11.x 장치를 만들지 못한다
(`DXGI_ERROR_UNSUPPORTED`) — 접속하자마자 `captureFailed` 로 끝났다(2026-12-08 Hyper-V VM 실기). 그 플래그 없이 다시 만들면 소프트웨어
렌더러 장치가 나오고 Desktop Duplication 은 그대로 된다. 그 장치에는 비디오 프로세서가 없으므로 인코더 ①은 바로 실패해 ②로 내려가고,
축소는 CPU(`capture_frame_scale.rs` — X11 · macOS 가 쓰는 것)가 한다. 회전한 화면은 이 경로에서 열지 않는다(CPU 회전이 없다 — 그런
PC 가 나오면 붙인다). 실측: Windows 11 VM 1024×768, OpenH264 로 세션이 붙고 화면이 나온다(뷰어에는 "인코더가 바뀌었습니다" 안내가 한 번 뜬다).
2026-12-16 다시 잰 것(시험 판 0.96.0, Windows 11 VM 호스트 ↔ Windows 10 VM 뷰어): 평소 데스크톱 · UAC 창 · 잠금 화면(접속한 채 잠그기 ·
잠긴 상태에서 새 접속) · 로그온 화면(로그오프 · 재부팅 직후 · 원격 로그온 뒤 인계) 모두 `h264_mf` 실패(24) → `h264_mf_sw` 로 화면이 왔다 —
SYSTEM 프로세스에서도 Microsoft 소프트웨어 MFT 가 열린다. 로그온 화면 첫 키프레임 684~722ms. SYSTEM 캡쳐 자식에 `--encoder openh264` 를
주면 스스로 거절한다(24). 증거: `F:\gpv-update-test\results\remote-session\mfsw-20261216\`.

`openh264` 를 앞으로 옮긴 뒤 같은 VM 두 대로 다시 잰 것(시험 판 0.96.1, 2026-12-16): 평소 데스크톱은 `h264_mf` 24 → `openh264`. UAC 4회 · 잠금
(접속한 채 · 잠긴 채 새 접속) 모두 대역 `h264_mf_sw` 로 보였고 끝나면 약 1초 안에 `openh264` 로 돌아왔다. 같은 움직임 · 1024×768 에서 호스트가
보낸 fps 는 `openh264` 24.7~25.9 · `h264_mf_sw` 21.8~23.3 이다. N 판 흉내에서 잠그면 대역이 24 로 한 번 끝난 뒤 접히고 세션은 유지된다.
알려진 한계: 그때 재시도 간격이 8초까지 늘어 잠금을 푼 뒤 화면이 최대 8초 늦게 돌아올 수 있고, 잠긴 동안 뷰어는 마지막 화면에 멈춘 채 안내가
없다("화면을 기다리는 중…"은 첫 영상 전에만 뜬다). 증거: `F:\gpv-update-test\results\remote-session\standin-20261216\`.

Windows.Graphics.Capture(WGC)를 쓰지 않는 이유: 커서 합성을 OS 가 해 주지만 Windows 10 에서는 캡쳐 중 노란 테두리를 끌 수 없고,
지금 잰 수치 · 보안 데스크톱 동작이 전부 Desktop Duplication 기준이다.

Microsoft 소프트웨어 H.264 MFT 는 처음엔 넣지 않았다(OpenH264 가 같은 자리를 메웠다). §6 D1 이 (b)로 바뀌어 OpenH264 가 "받아 두었을
때만"이 되면서 Windows 의 받을 것 없는 소프트웨어 후보로 넣었다(2026-12-15).

### 3.2 Linux X11

| 단계 | 무엇으로 | 비고 |
|---|---|---|
| 캡쳐 | XShm(`x11rb` 의 `shm` 피처 — 이미 쓰는 크레이트, 순수 Rust) — 모니터 사각형을 공유 메모리로 | ffmpeg `x11grab` 이 하던 일 |
| 커서 | XFixes `GetCursorImage` → CPU 로 섞는다 | |
| 변환 | 공용 BGRA → I420 | |
| 인코더 | OpenH264 | VAAPI 는 실기에서 잰 뒤(§13-Q43 그대로) |

고정 fps 로 긁는 것은 지금과 같다. XDamage 로 "바뀐 때만"은 재서 넣는다(정지 화면의 CPU).

### 3.3 아직 호스트가 없는 곳 — 같은 틀에 들어온다

- **macOS**: 캡쳐 ScreenCaptureKit · 인코더 VideoToolbox(둘 다 시스템 프레임워크, 추가 설치 없음). 호스트를 만들 때 처음부터
  `--capture` 모드로 만든다 — ffmpeg `avfoundation` 후보는 만들지 않는다.
- **GNOME Wayland**: 포털(ScreenCast)이 주는 PipeWire 프레임을 같은 변환 · 인코더에 물린다. 본 설계서의 `gst-launch` 자식 계획을
  이것으로 바꾼다 — GStreamer 플러그인 패키지 의존(`recommends`)도 같이 없어진다.

## 4. 인자와 동작 규칙

```
gitpervisor-remote-agent --capture
    --source   dxgi:<어댑터>:<출력> | x11:<x>,<y>,<w>x<h> | test-pattern
    --encoder  mf-hw | mf-sw | vt | openh264
    --size     <W>x<H>        # 내보낼 크기(짝수) — capture_frame_size 가 정한 값 그대로
    --fps      <n>            # 상한. 화면이 안 바뀌면 프레임을 내지 않는다
    --max-kbps <n>            # 단의 상한(8000 · 4000 · 1500). mf-hw 는 PeakConstrainedVBR/CBR + 버퍼 — 품질 모드는 상한을 안 지킨다(§8)
```

- **인자 조립은 지금처럼 순수 함수**(`capture_args.rs`)이고 테스트가 문자열을 본다. 파싱도 순수 함수로 두고 왕복을 잰다.
- **첫 프레임은 즉시.** 복제를 열면 화면이 멈춰 있어도 첫 장이 온다 — avcC + IDR 을 바로 낸다(감독 루프의 2초 기한).
- **정지 화면에서는 프레임을 내지 않는다.** net · 뷰어에 "프레임이 끊기면 끊는다"는 기한은 없다 `[확인 — grep]`. 하드웨어 MFT 가
  뒤따르는 입력 없이도 마지막 프레임을 내놓는지는 재야 한다 — M0 에서 ffmpeg + nvenc 의 `dup_frames=0` 이 혼자 나온 프레임을 p50 75ms,
  나쁘면 1.2초 늦게 냈다(§6.2). 안 되면 하드웨어 경로만 "마지막 프레임 되풀이"로 간다 `[가정 — N0]`.
- **종료 코드**가 감독 루프의 말이다: 인코더를 못 엶 / 원본을 못 엶(접근 거부 = 보안 데스크톱) / 원본이 바뀜(해상도 · 회전 · 모드
  변경 — 다시 띄우면 된다) / stdout 이 닫힘. `DXGI_ERROR_ACCESS_LOST` 는 몇 번 다시 열어 보고 안 되면 끝낸다 — "입력 데스크톱이 다른
  곳이면 실패로 세지 않는다"(§13-Q46)가 그대로 받는다.
- **stderr 는 사유 한 줄**(지금처럼 도우미 로그로 간다). 화면 내용 · 픽셀은 로그에 쓰지 않는다(§11.6).
- **색**: BT.709 제한 범위로 바꾸고, 인코더가 받아 주면 SPS 의 VUI 에 적는다. 지금(ffmpeg 기본 변환 + VUI 없음)은 디코더의 추측에
  맡겨져 있다.
- **B 프레임 0 · 무한 GOP**(실행 머리의 IDR 하나) · 프로파일은 Baseline/Main/High 안 · 참조 ≤ 4 — 뷰어의 허용 목록(`avc.rs`) 그대로.

## 5. 코드 배치

새 크레이트를 만들지 않는다 — 도우미 크레이트(`remote/agent`)에 파일을 더한다. 네트워크 크레이트가 없다는 구조 테스트는 그대로 통과한다
(`openh264` 의 `source` 피처는 빌드 때도 실행 때도 아무것도 받지 않는다 `[확인 — 0.9.10, BSD-2-Clause]`).

| 파일 | 내용 |
|---|---|
| `core/src/flv.rs` | + FLV 쓰기 |
| `core/src/avc.rs` | + Annex B → AVCC · avcC 만들기 |
| `agent/src/native_capture.rs` | `--capture` 진입 · 인자 파싱 · 원본 → 인코더 → FLV 루프 · 종료 코드 |
| `agent/src/capture_frame_convert.rs` | BGRA → I420(+ 축소) · 커서 섞기 — 순수 함수 |
| `agent/src/capture_test_pattern.rs` | 시험 무늬 원본(`fake-agent` 피처) |
| `agent/src/h264_openh264.rs` | OpenH264 인코더 |
| `agent/src/capture_dxgi_windows.rs` | Desktop Duplication · 커서 · 비디오 프로세서 |
| `agent/src/h264_mf_windows.rs` | 하드웨어 MFT |
| `agent/src/capture_x11.rs` | XShm · XFixes 커서 |
| `agent/src/capture_args.rs` | ffmpeg 인자 → `--capture` 인자(후보 표가 줄어든다) |
| `bins/…/gitpervisor-remote-agent.rs` | `--capture` 분기 |

의존성: `openh264 0.9`(새 크레이트 — C 소스 빌드라 `cc` 는 이미 있다), `windows 0.61` 에 피처 추가(`Win32_Graphics_Direct3D11` ·
`Win32_Media_MediaFoundation` 등 — 새 크레이트 없음), `x11rb` 에 `shm` · `xfixes` 피처.

빌드: **2026-12-15 부터 OpenH264 를 소스에서 빌드하지 않는다**(D1 이 (b)로 바뀌었다). 도우미는 `openh264` 를 `default-features = false` +
`libloading` 으로 쓰고, 메인 앱이 Cisco 바이너리(2.7.0)를 Cisco 서버에서 받아 `app_local_data_dir/openh264/` 에 두고 net 에
`GPV_OPENH264_LIB` 로 경로를 넘긴다(`src-tauri/src/remote_openh264_codec.rs`). 캡쳐 자식은 크레이트의 해시 허용 목록과 맞을 때만
로드하고(`from_blob_path`), 권한 있는 프로세스(SYSTEM · 승격 · root)는 로드하지 않는다. 그래서 NASM · C 컴파일러가 빌드에 필요 없고,
CI 의 NASM 설치 · 어셈블리 판 확인 단계와 `remote/bins/build.rs` 의 NASM 검사를 지웠다. 아래 기록의 NASM · C 판 이야기는 그 전의 것이다.

## 6. 정해야 할 것

| # | 무엇 | 선택지 | 권장 |
|---|---|---|---|
| D1 | **소프트웨어 인코더의 H.264 특허** — OpenH264 는 소스가 BSD 지만, Cisco 가 특허 사용료를 대신 내는 것은 **Cisco 가 배포한 바이너리**뿐이다. 소스로 빌드해 넣으면 그 몫이 우리에게 온다. (하드웨어 MFT · VideoToolbox 는 OS · 장치 쪽에 이미 포함) | (a) 소스 정적 링크 — 설치 하나로 끝. 특허 사용료 의무는 직접 확인 / (b) Cisco 바이너리를 처음 쓸 때 받는다(약 1MB · Cisco 가 사용료 부담) — "받는 것 없음"이 깨진다 / (c) Windows 는 Microsoft 소프트웨어 MFT(OS 포함), Linux 만 (a) 또는 (b) | ~~(a) — 2026-12-01 사용자 결정~~ → **(b) — 2026-12-15 사용자 결정**: 특허 위험은 무조건 피한다(CLAUDE.md 「라이선스」). 메인 앱이 Cisco 바이너리를 받고(설정 › 원격에서 끌 수 있다 · "OpenH264 Video Codec provided by Cisco Systems, Inc." 표시), 없으면 소프트웨어 후보가 빠진다. (c)(Windows MF 소프트웨어 · macOS VideoToolbox)는 다음 단계 |
| D2 | **ffmpeg 경로를 언제 지우나** | (a) 네이티브가 실기 검증될 때까지 뒤 후보로 남긴다(있으면 쓴다) / (b) 한 번에 바꾼다 | **(b) — 2026-12-01 사용자 결정: "이제 ffmpeg 안 쓰고 자체적으로".** OS 마다 네이티브가 들어가는 단계(N2 · N3)에서 그 OS 의 ffmpeg 후보를 같이 지운다 — 뒤 후보로 남기지 않는다. N4 는 남은 공용 조각(`--capture-tool` 계약 · 문구) 정리다 |
| D3 | **오늘 만든 "ffmpeg 자동 받기"**(미커밋) | (a) 버린다 / (b) v0.18.1 로 내보내 네이티브가 나올 때까지의 다리로 쓴다 | **(a) — 2026-12-01 사용자 결정, 변경을 버렸다.** 네이티브 Windows(N2)가 나올 때까지 v0.18.0 호스트는 ffmpeg 가 있어야 화면이 나온다 |
| D4 | **4K 를 소프트웨어로** — OpenH264 는 x264 veryfast 보다 느리다. 4K 30fps 는 못 따라갈 수 있다 | 소프트웨어 후보의 내보내는 크기에 상한(예: 2560×1440)을 둔다 / 그대로 두고 품질 사다리에 맡긴다 | **상한 2560×1440**(N0 실측 — §8) |
| D6 | **코덱 — 왜 H.264 인가, H.265 · AV1 은**(2026-12-01 사용자 질문) | (a) H.264 만 / (b) H.264 를 바닥으로 두고, 뷰어가 풀 수 있다고 알리고 호스트에 하드웨어 인코더가 있으면 H.265 또는 AV1 / (c) H.265 로 바꾼다 | **(b), 단 N0 가 잰 뒤** — 뷰어는 웹뷰의 WebCodecs 로 푼다: H.264 는 세 OS 에서 조건 없이 풀리지만 H.265 는 WebView2 에서 하드웨어 디코더가 있을 때만(소프트웨어 디코드 없음 · HEVC 확장 필요 여부 `[가정]`), WebKitGTK 는 설치된 GStreamer 플러그인에 달렸다. 그래서 (c)는 못 한다 — H.264 폴백이 어차피 남는다. 소프트웨어 H.265 인코더는 x265 가 GPL 이고 특허 풀이 여럿이라 하드웨어 전용 후보로만 둔다. 화면 내용에서 H.265 의 큰 이득은 SCC 확장인데 하드웨어 인코더가 지원하지 않고, 직결에서는 대역이 병목이 아니다(상한 8Mbps) — 이득은 느린 중계 구간이다. AV1 은 로열티가 없고 Chromium 이 소프트웨어로도 풀지만 인코더가 최신 GPU 뿐이다. **N0 에 더한다**: 세 OS 뷰어 웹뷰의 `VideoDecoder.isConfigSupported`(hvc1 · av01) 실측. 넣게 되면 와이어의 스트림 머리에 코덱 필드, `Hello` 에 뷰어가 푸는 코덱 목록, `avc.rs` 에 견줄 H.265/AV1 머리 검사가 필요하다 |
| D5 | **세로로 돌린 모니터** — Desktop Duplication 은 돌리기 전 그림을 준다 | 비디오 프로세서 · CPU 변환에서 돌린다 / 1차에서는 "지원 안 함" 알림 | 돌린다(N2 범위) — 지금 ffmpeg 가 어떻게 내는지부터 잰다 |

## 7. 단계

각 단계는 그 자체로 커밋 · 검증 가능하고, N2 부터 사용자에게 보이는 것이 바뀐다.

**릴리스 목표(2026-12-01 사용자)**: 다음 릴리스에서 "다른 PC 에 Gitpervisor 만 깔면 추가 설치 없이 바로 원격 접속"이 되어야 한다 —
**N1 · N2 · N3 을 한 릴리스에** 넣는다(Windows 와 Linux X11 둘 다 ffmpeg 없이). N2 와 N3 은 N1 뒤에 나란히 진행한다.

| 단계 | 내용 | 끝났다는 기준 |
|---|---|---|
| **N0 스파이크**(반나절~하루) | 재기만 한다 — 버릴 코드. ① OpenH264 를 세 OS 에서 빌드(NASM 유무) · 1080p/1440p/4K 화면 내용 인코딩 fps · avcC 가 `avc_stream_shape` 를 통과하는가 ② 이 PC(NVIDIA)의 하드웨어 MFT: 열기까지의 시간 · 저지연 모드 · 품질 + 상한 비트레이트가 먹는가 · **입력이 끊겨도 마지막 프레임이 나오는가** · avcC ③ Desktop Duplication → 비디오 프로세서 → MFT 한 줄의 종단 지연을 M0 의 ffmpeg 수치(4K p50 21ms)와 견준다 | §4 · §6 의 `[가정]` 이 `[실측]` 이 되고 D4 가 정해진다. 못 넘는 것이 있으면 설계를 고친다 |
| **N1 공용** | FLV 쓰기 · Annex B → AVCC · BGRA → I420 · OpenH264 인코더 · 시험 무늬 · `--capture` 진입. 가짜 모드를 `ffmpeg testsrc2` 에서 `--capture --source test-pattern` 으로 | `cargo test`(core · agent) + `remote_processes` 9개 + e2e 74 가 **ffmpeg 없는 PATH 에서** 초록 |
| **N2 Windows** | Desktop Duplication · 커서 · 비디오 프로세서 · 하드웨어 MFT. 후보 `[mf-hw, openh264]` — Windows 의 ffmpeg 후보를 지운다(D2). GUI 에서 `--capture-tool` · "도구 없음" 상태 제거 | ffmpeg 없는 Windows 두 대(NVIDIA · 다른 벤더 하나)에서 접속 → 화면 · 커서 · 모니터 전환 · 단 변경 · UAC/화면 보호기 뒤 복귀 · 끊은 뒤 자식 0개. 지연이 ffmpeg 판보다 나쁘지 않다 |
| **N3 Linux X11** | XShm · XFixes 커서 · OpenH264. x11grab 후보를 지운다 | ffmpeg 를 PATH 에서 뺀 Ubuntu 22.04 Xorg 실기 서버에서 같은 항목 |
| **N4 정리** | `--capture-tool` 계약 · 남은 ffmpeg 문구 제거. 본 설계서 §6.1~§6.3 · §9.8 을 이 문서 기준으로 고친다 | 메인 소스에 원격용 ffmpeg 참조 0(영상 편집 기능의 ffmpeg 는 그대로) |

**N1 구현 기록(2026-12-01)** — 표 밖에 둔다(표 줄 사이에 넣으면 표가 깨진다).
- 파일: core `flv.rs`(쓰기) · `avc.rs`(Annex B → AVCC · avcC), agent `native_capture.rs`(진입 · 인자 · 루프 · `CAPTURE_EXIT_*`) · `h264_openh264.rs` · `capture_test_pattern.rs`, 가짜 후보는 `capture_args.rs` 의 `fake_capture_child_spec`. `capture_frame_convert.rs` 는 아직 없다 — 색 변환은 크레이트의 `read_bgra8`(§8), 축소 · 커서는 N2 · N3.
- 레이트 컨트롤 `Bitrate` + 건너뛰기: 1280×720 시험 무늬에 잡음을 얹고 상한 1500k · 5초 → 1511k(150장 중 72장 건너뜀). 건너뛰기를 끄면 `Quality` · `Bitrate` 둘 다 2858k, `Bufferbased` 17445k, `Timestamp` + 건너뛰기 1637k. 시험 무늬만으로는 어느 모드든 266~302k 라 가리지 못한다.
- 띄울 실행 파일은 후보가 아니라 백엔드가 고른다(`DesktopBackend::capture_child_program` → `CaptureTool`(ffmpeg) | `ThisAgent`(`current_exe()`), 경로는 세션 가드의 `CaptureChildPrograms`) — D2 로 한 요청에 둘이 섞이지 않는다. 감독 루프는 그대로다.
- 색: `read_bgra8` 는 BT.601 제한 범위 행렬이다(§8 의 "BT.709" 와 다르다) — VUI 의 행렬을 BT.601(SMPTE 170M)로, 원색 · 전달 특성은 BT.709 로 적는다.
- 빌드: `openh264-sys2` 는 aarch64(리눅스 · macOS)에서 NASM 을 쓰지 않고 NEON `.S` 를 C 컴파일러로 넣는다(Windows ARM64 는 C 로만). x86 계열은 `remote/bins/build.rs` 가 release 에서 NASM 이 없으면 멈추고, 릴리스 CI 세 OS 가 NASM 을 깐다. 디버그(dev 앱 · e2e)는 `profile.dev.package` 로 OpenH264 계열만 최적화한다(720p 한 장 110 → 17ms).

**N2 구현 기록(2026-12-02)** — Windows.
- 파일: agent `capture_dxgi_windows.rs`(Desktop Duplication · 커서 세 종류 섞기 — 순수 함수 · D3D11 비디오 프로세서 · 하드웨어 경로 루프 · 소프트웨어 경로의 `DxgiBgraSource`), `h264_mf_windows.rs`(MFTEnum2 + 캡쳐 어댑터 LUID, 비동기 MFT, 이벤트 스레드가 바로 FLV 를 쓴다), `capture_args.rs` 의 `windows_capture_child_specs_for_source`(후보 `[h264_mf, openh264]` — 소프트웨어는 `software_encoder_frame_size`), `desktop_backend.rs` 의 Windows → `ThisAgent`, 감독 루프는 `CAPTURE_EXIT_SOURCE_ACCESS_DENIED` · `SOURCE_CHANGED` 를 "입력 데스크톱이 다른 곳"과 같이 받는다(같은 후보로 1초 뒤). ddagrab 후보 · 어댑터 제조사 표 · ffmpeg 실행 시험 · `DxgiDisplayOutput.adapter_vendor_id` 를 지웠다(D2).
- 레이트 컨트롤: **PeakConstrainedVBR — 평균 = 상한 × 3/4, 최대 = 상한, `AVEncCommonBufferSize` = 상한 × 250ms**(스파이크 `vbv` 의 비율). 레이트 컨트롤 · 평균 · 최대가 거부되면 연 것으로 치지 않는다(`ENCODER_OPEN_FAILED`). NVIDIA 는 `AVEncMPVDefaultBPictureCount` 만 거부한다(B 프레임은 그래도 없다).
- 잠금 화면(LockApp)은 입력 데스크톱을 바꾸지 않는다 — 잠긴 동안 `OpenInputDesktop` 은 "Default" 인데 복제는 열리고 프레임은 한 장도 오지 않았다. 세션의 잠김 표시(`WTSSessionInfoEx`)도 같이 보고 `SOURCE_ACCESS_DENIED` 로 끝낸다(열 때 · 화면이 멈춘 동안의 시간 초과 때).
- 실측(RTX 5070 Ti Laptop · 주 모니터 3840×2160 · 16×9 칸이 15ms 마다 바뀌는 640×360 창, 디버그 빌드, 각 3초):

  | 단 | h264_mf | openh264 |
  |---|---|---|
  | 0 (상한 8000k) | 3840×2160 High(avc1.640034) · 첫 프레임 0.46초(새 exe 첫 실행 1.1초) · 57.5fps · 4824~6016k | 2560×1440 CB(42c032) · 0.39초 · 5.7fps · 1568k |
  | 1 (4000k) | 2560×1440 High · 0.52초 · 29.5fps · 2196k | 2560×1440 · 0.44초 · 5.5fps · 1355k |
  | 2 (1500k) | 1920×1080 High · 0.48초 · 15.1fps · 969k | 1920×1080 · 0.38초 · 6.5fps · 1112k |

  avcC 는 `avc_stream_shape` 를, 모든 프레임이 `check_avcc_frame_carries_no_parameter_sets` 를 통과했다. PATH 에서 ffmpeg 을 뺀 실제 백엔드(`--child`, `--capture-tool` 없음)가 0.93초에 30장을 보냈다. openh264 의 fps 가 낮은 것은 이 개발기의 디버그 빌드가 NASM 을 PATH 에 두고도 "Failed to compile NASM files" 로 C 판으로 굽힌 탓이다(§8 의 C 판 수치와 맞는다) — 출하 빌드는 `bins/build.rs` 가 막는다.
- 못 잰 것: Intel · AMD MFT, 하이브리드 GPU(출력이 전부 NVIDIA), 돌린 모니터(비디오 프로세서 회전 방향은 Microsoft 예제의 사각형 변환에서 읽었다 — 회전을 못 하는 어댑터면 `SOURCE_OPEN_FAILED`), `ACCESS_LOST` 뒤 다시 복제 · 보안 데스크톱 뒤 복귀(잠금 중 `22` 로 끝나는 것만 봤다), 진짜 커서 모양 세 종류(입력을 만들지 않았다 — 섞기는 단위 테스트만), 종단 지연(이 시험은 재지 않는다 — §8 의 스파이크 수치), NASM 판 OpenH264 의 Windows fps.

**N3 구현 기록(2026-12-01)** — Linux X11.
- 파일: agent `capture_x11.rs`(MIT-SHM 긁기 · XFixes 커서 · 안 바뀌면 `None` · 화소 형식 검사 · 종료 코드), `capture_frame_scale.rs`(박스 축소), `capture_args.rs` 의 `x11_capture_child_spec` · `software_encoder_frame_size`(D4 의 2560×1440 상자 — Windows 소프트웨어 후보도 쓸 수 있게 두 OS 공용), `desktop_backend.rs` 의 X11 → `ThisAgent`, 실제 프로세스 시험 `tests/x11_capture_process.rs`(하네스 없음 — 자기 자신을 `--capture` 로 띄운다). x11grab 후보(`x11_capture_child_args` · `X11_CAPTURE_ENCODER_NAME`)와 그것을 전제한 ffmpeg 실기 시험을 지웠다(D2). ffmpeg 공용 조각(`CAPTURE_TOOL_QUIET_ARGS` · `CAPTURE_FLV_TO_STDOUT_ARGS` · `x264_encoder_args` · `encoded_flv_output_args` · `max_rate`)은 N2 가 Windows 후보를 지우면서 같이 없어졌다.
- 공유 메모리는 한 세그먼트에 두 칸(GetImage 의 offset)을 번갈아 받고 비교는 memcmp 한 번이다. 서버가 붙은 직후 `IPC_RMID` — 실행 중 perms 1600(지울 표시), 30초 돌린 뒤 SIGKILL 하자 그 pid 가 만든 세그먼트 0. 커서는 축소 전 모니터 해상도에서 섞고, 밑의 화소를 아껴 다음 비교 전에 되돌린다(비교는 커서 없는 그림끼리).
- 실측(Ubuntu 22.04 GNOME Xorg 1920×1080, 디버그 빌드, **OpenH264 C 판 — 그 서버에 NASM 이 없다**): 긁기 + 비교 + 커서 질의 p50 5.8ms(2/3 출력 3.9ms), 커서 섞기(24×24) 0.18ms, 첫 프레임까지 64ms(2/3 109 · 1/2 93ms), 정지 화면 CPU 5.8%(28초에 1.62초). Xvfb 1920×1080: 정지 1초 동안 추가 프레임 0, 칠하면 다음 장이 온다, 움직이는 화면 27fps · CPU 86%. 27 은 캡쳐 루프(N1 공용)가 `next_frame` 이 돌아온 때부터 1/fps 를 세 긁기 시간만큼 늦는 것이다 — 그대로 뒀다.
- 축소 한 장: 디버그 1920×1080 → 1280×720 21ms · 3840×2160 → 2560×1440 84ms, 릴리스 4.5 · 18.3ms. 디버그의 첫 판은 50 · 202ms 였다 — 최적화 0 에서는 `Vec` 의 인덱스가 함수 호출이라 슬라이스로 받고 두 탭을 한 루프에서 섞었다. 디버그의 4K 원본은 30fps 가 안 된다.
- 못 잰 것: 다중 모니터의 오프셋(그 서버는 한 대 — Xvfb 에서 루트 창 밖 사각형이 `SOURCE_CHANGED` 로 끝나는 것만), HiDPI · 분수 배율, 깊이 30(거절은 단위 테스트만), 합성 관리자가 없는 실제 화면(실제 화면은 mutter 합성 중, 합성 없는 것은 Xvfb 만), 실제로 움직이는 실제 화면의 fps(입력을 만들지 않아 정지 화면만 쟀다).


**N4 구현 기록(2026-12-02)** — 정리.
- `--capture-tool` 계약을 걷어 냈다: GUI 의 `remote_capture_tool`(원격 쪽 `find_ffmpeg` 호출) · net 의 `--capture-tool` · `HostAgentCommandLine` · `HostNetOptions` 의 그 필드 · 도우미의 `--capture-tool` · `CaptureChildProgram(s)` · `DesktopBackend::capture_child_program`, 상태의 `captureToolFound`(core · 메인 · `ipc.ts`)와 설정의 "캡쳐 도구 없음" 줄. 캡쳐 자식은 언제나 도우미 자신(`current_exe()`, 세션 가드가 들고 있다)이다. 옛 플래그는 이제 "모르는 인자"로 끝난다(앱 · net · 도우미는 같은 버전끼리만 짝을 이룬다).
- **와이어의 `captureToolMissing` 은 남겼다**(옛 호스트가 보낼 수 있다 — `bannerLost` 와 같은 이유). 뷰어 문구는 "원격 PC의 앱이 오래된 버전입니다 — 업데이트하세요"로 바꿨다. 도우미가 자기 자신을 띄우지 못하면(경로를 못 읽음 · spawn 실패) 그 알림 대신 로그에 사유를 남기고 감독 루프가 곧바로 포기한다 — 세션은 `captureFailed`.
- **디버그 빌드의 OpenH264 가 C 판이던 원인**: 이 PC 의 NASM 3.02 는 `-g` 를 주면 어셈블리 23개 중 11개에서 segfault 한다(`nasm -f win64 -g … deblock.asm` → 139). nasm-rs 는 빌드 스크립트가 받는 `DEBUG` 로 `-g` 를 붙이므로 dev 프로필은 NASM 이 전부 실패하고, `openh264-sys2` 가 조용히 C 판으로 내려갔다(N2 의 5.7fps 는 이것). 릴리스는 `-g` 가 없어 멀쩡했다. `[profile.dev.package.openh264-sys2] debug = false` 로 그 패키지의 빌드 스크립트가 `DEBUG=false` 를 받는다 — 고친 뒤 dev 빌드 출력에 실패 문구 0, 오브젝트 105개(릴리스와 같다). 같은 사고를 잡는 수단 둘: 릴리스 CI 의 "Verify remote desktop executables" 단계가 x86 타깃(Windows · Ubuntu x86_64 · macOS 의 x86_64 쪽)의 `openh264-sys2-*/output` 에 그 문구가 있으면 실패하고, 로컬은 `#[ignore]` 시험 `openh264_is_the_assembly_build`(1080p 전체 스크롤 30장 p50 < 30ms — 어셈블리 판 12~18ms, NASM 을 뺀 C 판 67.8ms 로 빨개지는 것을 확인).
- 캡쳐 루프 간격: 1/fps 를 `next_frame` 이 돌아온 뒤가 아니라 **한 장을 청하기 시작한 시각**부터 센다(늦으면 지금부터 다시 — 몰아 내지 않는다). 시험 무늬 30프레임 간격 989~994ms(이전 X11 은 27fps).
- 소프트웨어 크기 상자를 방향과 무관하게: 긴 변 ≤ 2560 · 짧은 변 ≤ 1440. 세로 4K 는 808×1440 → **1214×2160** — 2560 이 아닌 것은 뷰어 net 의 상한(`fits_viewer_limit`, 3840×2160)이 돌려 대지 않아 높이가 2160 까지라서다(`capture_frame_size` 가 먼저 묶는다).
- dev 프로필에서 도우미 크레이트를 `opt-level = 2` 로(BGRA 축소가 dev 앱 · e2e 에서 제 속도) — 디버그 단언은 그대로 켜져 있다.
- 실측(이 개발기, 디버그 빌드 · NASM 판 OpenH264, 주 모니터 3840×2160 · 15ms 마다 바뀌는 640×360 창, 각 3초): openh264 단 0 2560×1440 **24.4fps**(C 판 5.7) · 단 1 2560×1440 25.9fps · 단 2 1920×1080 12.5fps(상한 15), h264_mf 56.7 · 29.6 · 15.2fps. PATH 에 ffmpeg 없는 실제 백엔드가 30장을 1.18초에.

검증은 지금의 틀을 그대로 쓴다: 순수 함수는 같은 파일의 `#[cfg(test)]`, 실제 화면을 잡는 것은 `#[ignore]` 실기 시험(사용자 허락 뒤),
두 PC 세션은 이번에 쓴 스크립트 방식. 릴리스 전 prod 모드 e2e.

**두 PC 실기(2026-12-02, 커밋 0057dc3 — 이 개발기를 뷰어로)**: ffmpeg 가 없는 두 호스트에 실제로 접속했다.

| | nts-ai(Windows · NVIDIA · 2560×1080 · `where ffmpeg` 없음 · 같은 LAN) | Ubuntu 22.04 GNOME Xorg(1920×1080 · 다른 망 · OpenH264 C 판) |
|---|---|---|
| 인코더 | `h264_mf`('NVIDIA H.264 Encoder MFT' 60fps · 상한 8000k — openh264 로 내려가지 않았다) | `openh264`(MIT-SHM · 커서 그림) |
| 허용 → 첫 화면 | 588ms(화면 보호기 위에서 415ms) | 약 280ms |
| 경로 | 직접 연결 0ms | 직접 연결 24~25ms(기본 릴레이 use1) |
| 포인터 이동 → 화면 | 6/6 반영, 약 32~33fps(입력을 30Hz 로 보냈다) | 6/6 반영, 약 28fps(상한 30) |
| 세션 중 프로세스 | net → 도우미 → `--capture --source dxgi:0:0 --encoder mf-hw …`, ffmpeg 없음 | net → 도우미 → `--capture --source x11:… --encoder openh264 …`, ffmpeg 없음 |
| 끊은 뒤 | 캡쳐 자식 0 | 캡쳐 자식 0, SysV 세그먼트 19 → 20 → 19 |
| 그 밖 | 화면 보호기가 떠 있는 호스트: 닫고 같은 인코더로 화면이 나왔다. 뷰어 화면에 진짜 커서(크기 조절 ↔)가 그려졌다 | — |

못 본 것: Intel · AMD · 하이브리드 GPU, 60fps 상한, 종단 지연, 모니터 전환 · 해상도 변경 · UAC · 잠금 뒤 복귀, NASM 판의 Linux 속도.

## 8. N0 실측(2026-12-01)

이 개발기(Windows 11 · NVIDIA · WebView2 158). 스파이크 코드는 `.spike/native-capture/`(커밋하지 않는다).

**OpenH264 0.9.10 — NASM 없이 C 로만 빌드한 판**(합성 화면: 어두운 바탕의 글자 줄, 프레임 90장, 상한 8Mbps):

| 크기 | 화면 | 화면 내용 모드(`ScreenContentRealTime`) | 카메라 모드(`CameraVideoRealTime`) |
|---|---|---|---|
| 1920×1080 | 타자(한 줄만 바뀜) | 인코딩 p50 12.8ms · 499kbps | 8.8ms · 624kbps |
| 1920×1080 | 전체 스크롤 | **71.7ms(초당 14장)** · 2083kbps | 26.0ms(37장) · 6113kbps |
| 2560×1440 | 타자 | 29.6ms | 20.1ms |
| 2560×1440 | 전체 스크롤 | 105.7ms(9장) · 2280kbps | 35.4ms(27장) · 6913kbps |
| 3840×2160 | 타자 / 스크롤 | 83.7ms / 207.7ms(5장) | — |

**같은 측정, NASM 3.02 로 어셈블리가 들어간 판**(빌드 로그에 NASM 실패 0건 · 어셈블리 오브젝트 106개):

| 크기 | 화면 | 화면 내용 모드 | 카메라 모드 |
|---|---|---|---|
| 1920×1080 | 타자 / 전체 스크롤 | 5.5ms / **14.7ms(63장)** · 2083kbps | 2.9ms / 6.2ms(138장) · 6113kbps |
| 2560×1440 | 타자 / 전체 스크롤 | 12.2ms / **21.3ms(44장)** · 2280kbps | 5.8ms / 10.1ms(82장) · 6913kbps |
| 3840×2160 | 타자 / 전체 스크롤 | 27.9ms / **46.4ms(20장)** · 2817kbps | — |
| 1280×720(상한 1500k) | 전체 스크롤 | 8.1ms · 1691kbps | — |

- **어셈블리 판은 C 판의 약 5배다**(1080p 스크롤 71.7 → 14.7ms). NASM 없이 나가면 1080p 도 30fps 를 못 낸다 — CI 확인이 필수다.
- **화면 내용 모드로 간다**: 어셈블리 판이면 1440p 전체 스크롤도 30fps 안이고 비트레이트가 카메라 모드의 1/3 이다.
- **D4 → 소프트웨어 후보의 내보내는 크기 상한을 2560×1440 으로 둔다**: 4K 는 전체 스크롤에서 46ms(20장)라 30fps 를 못 지킨다.
- 화면 내용 모드는 스크롤을 알아봐 비트레이트가 1/3 이지만 C 판에서는 세 배 느리다. 스레드 수(1 · 2 · 4 · 자동)는 두 판 모두 차이가 없었다.
- 안 바뀐 화면도 인코딩에 13ms(1080p)가 든다 — "안 바뀌면 인코더에 넣지 않는다"가 CPU 를 지킨다(§4).
- BGRA → I420 은 크레이트 내장 변환(`YUVBuffer::read_bgra8`)이 1080p 1.0ms · 1440p 1.7ms · 4K 4.8ms — **직접 쓰지 않아도 된다**(§3 의
  가정이 풀렸다. 축소만 따로 필요하다).
- 프로파일 요청(Main · High)은 먹지 않고 Constrained Baseline 이 나온다(avcC `0142c028…`). `avc_stream_shape` 통과, SPS/PPS 는 첫
  프레임에만, 뗀 프레임은 `check_avcc_frame_carries_no_parameter_sets` 통과. VUI(BT.709)는 크레이트가 넣어 준다. 첫 프레임까지 60~90ms(1080p).
- 빌드 스크립트는 NASM 이 없으면 **조용히** C 판으로 내려간다(`openh264-sys2/build.rs` — "Failed to compile NASM files, not using any
  assembly") — CI 가 확인해야 한다는 §5 가 맞다. 확인 수단: 빌드 스크립트 출력에 그 문구가 없고 `out/` 에 어셈블리 오브젝트가 있다.
- `.spike/` 아래의 자기 target 폴더에서는 빌드 스크립트가 `os error 5` 로 막혔다(원인 미확인) — `src-tauri/target/` 아래로 굽자 됐다.
- **NASM 3.02 는 `-g`(디버그 정보)를 주면 OpenH264 어셈블리 일부에서 segfault 한다**(2026-12-02 — 23개 중 11개). 디버그 프로필이 조용히 C 판이 된 원인이다 — §7 N4.

**뷰어 디코드(WebView2 158, `VideoDecoder.isConfigSupported` 2560×1440)**:

| 코덱 | 하드웨어 | 소프트웨어 |
|---|---|---|
| H.264 (Baseline · High) | 됨 | 됨 |
| H.265 (hvc1 · hev1) | 됨 | **안 됨** |
| AV1 | 됨 | 됨 |
| VP9 | 됨 | 됨 |

이 PC 에는 `Microsoft.HEVCVideoExtension` 이 깔려 있어 확장 없는 PC 의 H.265 는 못 쟀다. WebKitGTK · WKWebView 는 아직.
D6 의 방향(H.264 가 바닥, H.265 는 하드웨어가 있을 때만)과 맞고, **AV1 은 소프트웨어로도 풀린다**는 것이 확인됐다.

**Windows: Desktop Duplication → D3D11 비디오 프로세서 → 하드웨어 MFT**(RTX 5070 Ti Laptop · 주 모니터 3840×2160 · 측정 중 다른 작업이
GPU 를 65~80% 쓰던 상태. 로그 `.spike/native-capture/win-mf/runs/`, 노트 `NOTES.md`). 막힌 곳 없이 끝까지 돌았다.

| 항목 | 결과 |
|---|---|
| 프로세스 시작 → 첫 인코딩 프레임 | **0.4~0.6초**(D3D11 장치 약 220ms + MFT 열기 약 190ms 가 대부분) — 2초 기한 안. 새로 빌드한 exe 의 첫 실행만 1.2~1.6초(백신 검사로 추정) |
| 프레임 지연(Acquire → 출력) | 4K 60fps p50 21ms · p95 34ms — M0 의 ffmpeg + nvenc(p50 21ms)와 같다. 2/3 축소(2560×1440) p50 11ms |
| **한 장만 넣고 멈추면** | **나온다(10/10)** — 4K p50 13~15ms. 드레인도 되풀이도 필요 없다. 정지 화면의 프로세스 CPU 0.0% |
| avcC · 프레임 | High, 참조 1, B 프레임 없음, VUI BT.709 제한 범위. `avc_stream_shape` 통과. **AUD(9)가 모든 프레임에**, SPS/PPS 는 IDR 에만 — 7·8·9 를 떼면 프레임 검사 0/429 실패 |
| 축소 · 색 | 비디오 프로세서 한 번으로 2/3 축소. 색 막대 8색이 BT.709 제한 범위 계산값과 일치 |
| 커서(가짜 32×32 로) | 사각형만 읽어 섞고 되올리기 p50 0.6ms · p95 3.4ms, 셰이더 없이 된다. 진짜 커서 모양 세 종류는 미실측(입력을 만들지 않았다) |
| CPU · GPU | 4K 약 54fps 에서 한 코어의 13~25%. `QualityVsSpeed` 0 이면 NVENC 점유가 절반(27%)이고 지연은 같다 |
| MFT 열거 | `MFTEnum2` + 어댑터 LUID 로 3개 중 NVIDIA 하나만 남는다 |

- **§4 의 가정이 풀렸다**: 하드웨어 MFT 는 뒤따르는 입력 없이도 프레임을 낸다 → 하드웨어 경로도 "안 바뀌면 안 낸다"로 간다.
- **설계를 고친다 — 레이트 컨트롤**: NVIDIA MFT 의 품질 모드는 상한(`MaxBitRate`)을 지키지 않고(상한 1000k 에 1614k), 첫 IDR 이 4K 에서
  0.7~1MB 다(8Mbps 링크에서 첫 화면이 0.7~1초 늦는다). **PeakConstrainedVBR 또는 CBR + 버퍼 크기**로 간다(CBR 4000 → 3051k, 첫 IDR 88~213KB).
- **MFT 는 한 번에 한 장만 받는다**(출력 직후에야 다음 입력을 청한다): 캡쳐 루프는 기다리는 동안 "가장 새 그림"으로 덮어쓰다 청하면 낸다.
  Desktop Duplication 은 고주사율 모니터에서 초당 113장까지 줬다 — `--fps` 상한이 꼭 필요하다.
- `AVEncMPVDefaultBPictureCount` 는 거부된다(그래도 B 프레임은 없다) · `IsModifiable` 은 전부 미구현 — 속성 판정은 `SetValue` 의 결과로 한다.
  이런 것이 벤더마다 다를 자리다.
- `AVEncVideoForceKeyFrame` 이 스트리밍 중에 먹는다 — 나중에 자식을 다시 띄우지 않고 키프레임을 청할 수 있다.
- **못 잰 것**: Intel · AMD, 하이브리드 GPU(이 PC 는 출력이 전부 NVIDIA 에 붙어 있다), `ACCESS_LOST` · 보안 데스크톱 뒤 복귀, 세로 모니터.

**2026-12-08 — 하드웨어 루프 간격 · 정지 직후 화질 보정 장**(이 개발기 RTX 5070 Ti Laptop, 디버그 빌드).
- **간격**: 하드웨어 루프가 한 장을 낸 뒤 "지금 + 1/fps" 로 다음 시각을 잡아 장마다 잡기 + 인코딩(1~2ms)만큼 밀렸다 — 60Hz 화면에서 수직
  동기를 건너뛰어 1080p 60fps 요청이 54~57fps 였다(실사용 로그). 눈금을 고정 간격으로 나아가게 하고 한 간격 넘게 늦었을 때만 잡은 시각부터
  다시 센다(`native_capture::next_capture_due` — 단위 테스트: 장마다 2ms 늦게 잡아도 60번째 눈금이 정확히 59 간격 뒤). 소프트웨어 루프는
  N4 에서 이미 청한 시각부터 센다.
- **화질 보정 장 — 하드웨어 루프에 넣었다.** 스크롤처럼 상한에 붙은 움직임이 멈추면 높은 QP 의 마지막 장이 다음 화면 변화까지 남는다
  (사용자 보고: 스크롤을 멈춘 뒤에도 글자가 한동안 흐리다). 같은 그림을 인코더에 더 넣으면 레이트 컨트롤이 남는 비트로 다시 보내는지 쟀다 —
  화면은 잡지 않고 합성 NV12 를 넣어 ffmpeg 로 풀어 원본과 PSNR(Y)을 본다(`h264_mf_windows` 의 `#[ignore]` 측정
  `hardware_encoder_refines_a_scrolled_page` · `hardware_encoder_follows_a_bitrate_change` · `hardware_loop_refine_rule_on_a_scrolled_page`).
  무늬는 실제 스크롤에 가깝게: 어두운 바탕(30)에 밝은(220) "글자 줄" 문서 — 줄 높이 18 · 글자 칸 9 마다 무작위 5×9 점 글자, 같은 문서를
  세로로만 정수 픽셀 민다(잡음 없음). 1920×1080, 디버그 빌드. 어댑터마다 돌렸다 — DXGI 열거는 NVIDIA(LUID 두 개로 두 번 나오고 결과는
  바이트까지 같다) · Intel · Basic Render(비디오 장치를 못 만든다, 0x887A0004). DisplayLink 는 DXGI 어댑터로 나오지 않는다.

  **표 1 — 움직임 2초 뒤 같은 그림을 프레임 간격으로 다시 넣기**(PSNR(Y) dB · 정지 구간 누적 바이트)

  | | NVIDIA 54px 60fps 8000k | NVIDIA 18px 60fps 8000k | NVIDIA 54px 30fps 4000k | NVIDIA 18px 30fps 4000k | Intel 54px 60fps 8000k | Intel 18px 60fps 8000k | Intel 54px 30fps 4000k | Intel 18px 30fps 4000k |
  |---|---|---|---|---|---|---|---|---|
  | 움직이는 동안(평균 · 출력) | 18.6 · 7012k | 37.7 · 3396k | 18.3 · 4290k | 29.1 · 1595k | 30.0 · 6095k | 42.2 · 5048k | 31.0 · 3002k | 42.1 · 2398k |
  | 움직임 마지막 장 | 22.73 (2811B) | 47.15 (2788B) | 18.06 (12167B) | 35.09 (1568B) | 28.08 (7322B) | 42.64 (10846B) | 28.19 (16940B) | 40.35 (5692B) |
  | +1 | 22.74 · 0.1K | 47.41 · 2.8K | 18.14 · 1.0K | 35.10 · 0.1K | 28.35 · 2.8K | 42.71 · 0.4K | 28.19 · 0.1K | 40.68 · 2.5K |
  | +2 | 22.74 · 0.2K | 47.90 · 10K | 18.14 · 1.2K | 35.10 · 0.2K | 29.97 · 22K | 43.40 · 14K | 29.28 · 17K | 41.13 · 8K |
  | +4 | 23.28 · 8K | 49.30 · 34K | 18.14 · 1.3K | 36.46 · 21K | 30.03 · 23K | 44.00 · 26K | 30.75 · 45K | 41.94 · 24K |
  | +8 | 24.81 · 30K | 51.94 · 81K | 18.38 · 5K | 37.25 · 35K | 32.31 · 62K | 45.61 · 62K | 31.69 · 65K | 42.94 · 45K |
  | +16 | 27.89 · 78K | 51.94 · 82K | 22.45 · 71K | 41.07 · 101K | 34.33 · 103K | 45.84 · 67K | 34.59 · 125K | 45.37 · 106K |
  | +30 | 31.45 · 135K | 51.94 · 83K | 26.03 · 134K | 47.46 · 224K | 39.65 · 206K | 46.77 · 90K | 37.12 · 183K | 46.36 · 133K |
  | +45 | 37.20 · 228K | 52.83 · 101K | 31.87 · 245K | 49.45 · 265K | 44.13 · 309K | 47.43 · 111K | 42.49 · 307K | 47.06 · 156K |
  | **+60** | **41.05 · 296K** | **52.83 · 102K** | 34.75 · 300K | 49.48 · 267K | 45.29 · 341K | 47.43 · 112K | 44.81 · 368K | 47.06 · 157K |
  | +90 | 49.29 · 467K | 53.66 · 121K | | | 46.96 · 392K | 47.43 · 115K | | |
  | +120 | 49.29 · 469K | 53.66 · 123K | | | 46.96 · 395K | 47.43 · 117K | | |

  - NVIDIA 는 장마다 54px(세 줄) 밀면 움직이는 동안 18dB 다 — 움직임 예측이 그 거리를 못 따라온다(Intel 은 같은 무늬에서 30dB). 그래서
    18px(한 줄)로도 쟀다. 어느 쪽이든 **정지 뒤 60장 안에 +3dB 를 넘고**(54px: +8장 +2.1 · +12장 +2.9 · +16장 +5.2 · +60장 +18.3,
    18px: +8장 +4.8 · +60장 +5.7) 그 누적은 296KB · 102KB 로 8000k 의 0.5초분(500KB) 아래다 — 구현 조건을 채웠다.
  - 앞 측정(가는 글자를 장마다 37 · 11 픽셀 대각선으로 밀고 아래 1/4 에 ±8 잡음, 움직이는 동안 23dB, 정지 12장)의 "+0.4dB" 는 정지 구간이
    짧았던 탓이다 — NVIDIA 는 66~70B 건너뛴 장 너덧 장과 10~18KB 다시 보내는 장 서너 장을 번갈아 내며 오른다. 같은 측정에서
    `AVEncVideoForceKeyFrame` 로 첫 정지 장을 IDR 로 하면 61KB 에 17.1dB 로 더 흐려졌고(버퍼 상한 안의 IDR), 스트리밍 중 `AVEncVideoMaxQP` 26 은
    `SetValue` 가 성공하는데 출력이 바이트까지 다시 넣기와 같았다(`hardware_encoder_refines_a_still_picture`).
  - 수렴한 뒤의 장은 NVIDIA 69B · Intel 83B 짜리 건너뛴 장이다.

  **표 2 — 스트리밍 중 비트레이트 변경**(스크롤을 계속하며 60fps, 8000k 2초 → 2000k 2초 → 16000k 2초. `ICodecAPI::SetValue` 로
  `AVEncCommonMeanBitRate` · `MaxBitRate` · `BufferSize` 를 `mf_hardware_rate_control` 값 그대로. 출력 kbps = 바이트 × 8 / 장 수 × 60)

  | | SetValue | 8000k 구간 | 2000k 구간 | 16000k 구간 | 따라오는 데 |
  |---|---|---|---|---|---|
  | NVIDIA 54px | 셋 다 Ok | 7012k · 18.6dB | **3267k** · 25.1dB | **3910k** · 28.6dB | 따라오지 않는다 |
  | NVIDIA 18px | 셋 다 Ok | 3396k · 37.7dB | **4616k** · 53.3dB | 4726k · 54.7dB | 따라오지 않는다 |
  | Intel 54px | 셋 다 Ok | 6095k · 30.0dB | 1865k · 19.3dB | 11374k · 40.0dB | 첫 0.25초(15장) 안 |
  | Intel 18px | 셋 다 Ok | 5048k · 42.2dB | 1644k · 21.6dB | 8774k · 47.3dB | 첫 0.25초(15장) 안 |

  - **NVIDIA MFT 는 스트리밍 중 비트레이트 변경을 Ok 로 받고 무시한다** — 2000k 상한 아래서 3.3~4.6Mbps 를 낸다(18px 는 8000k 구간보다
    많다). **Intel QSV MFT 는 실제로 바뀐다** — 내린 직후 15장 창이 2.4~2.6Mbps, 그 다음부터 1.2~2.1Mbps, 올리면 첫 15장 창이 13Mbps.
    "캡쳐 자식을 다시 띄우지 않고 품질 단을 바꾸기"는 벤더마다 갈린다: NVIDIA 는 다시 띄우거나 다른 수단(미실측)이 필요하다.

  **표 3 — 정지 장을 몰아 넣기**(프레임 간격 없이 인코더가 청하는 대로, 60fps 8000k 정지 120장): 출력 바이트 · PSNR 곡선이 표 1 과
  **바이트까지 같다**(두 어댑터 모두 — 레이트 컨트롤은 시각이 아니라 장 수로 움직인다). 120장에 NVIDIA 166~208ms(장당 약 1.5ms) ·
  Intel 644~659ms(약 5.4ms). 쓰지 않는다 — 뷰어가 초당 수백 장을 풀게 된다.

  **구현**(`capture_dxgi_windows` 의 `DxgiStillRefine` · `capture_dxgi_with_hardware_h264`):
  - MFT 이벤트 스레드가 쓴 액세스 유닛마다 바이트를 주 스레드에 넘긴다(`MfEncoderEvent::Output` → `take_output_bytes`). 두 MFT 모두 출력을 낸
    뒤에 다음 입력을 청해(표 4 의 244장 중 늦게 온 것 0) 다음 장을 정할 때 앞 장의 크기를 안다. 넣은 순서대로 짝을 짓는다(B 프레임 없음).
  - **실제 변화 장의 출력이 장당 평균 예산(평균 비트레이트 / fps)의 1/4 이상이면** 보정 횟수를 `DXGI_STILL_REFINE_FRAMES` = 60 으로 채운다.
    가벼운 실제 장은 채우지 않고 남은 수를 그대로 둔다 — 스크롤의 마지막 장은 가벼워도 흐리다(NVIDIA 54px: 2811B 에 22.7dB). 보정 장의 출력은
    아무리 커도 채우지 않는다. 문턱 3.1KB(8000k · 60fps, 4000k · 30fps 둘 다): 스크롤 장 중앙값 6.3~15.8KB, 수렴한 화면의 커서 장 120~670B.
  - 화면이 그대로이고 보정 장이 남았으면 눈금(`due`)에서 변화를 한 번 보고(Desktop Duplication 이 갱신을 모아 둔다), 없으면 **마지막으로
    인코딩한 링 슬롯의 텍스처**를 compose · convert 없이 다시 넣는다. 타임스탬프는 기존 규칙(단조 증가), 눈금은 `next_capture_due`. 링은
    비디오 프로세서가 MFT 가 읽는 텍스처에 쓰지 않게 돌리는 것이라, 아무것도 쓰지 않는 보정 장은 슬롯을 돌리지 않는다.
  - 통계 줄: 보정 장은 "sent fps" 에 섞지 않고 끝에 `, N refine` 으로 붙인다. 보정 장만 나간 주기는 알리지 않는다(화면이 멈춘 주기와 같이 —
    보정은 실제 변화 뒤 1초 남짓에만 나간다).
  - OpenH264 경로에는 넣지 않았다(움직이는 중에도 38~40dB · 다시 넣기 +0~0.7dB) — 2026-12-09 표 8 에서 눌린 단의 결함이 드러나 40장으로 넣었다. 60장은 60fps 에서 1초, 30fps 에서 2초다 — 레이트 컨트롤이
    장 수로 움직이므로 시간이 아니라 장 수로 둔다.

  **표 4 — 루프의 규칙을 인코더에 걸어 본 것**(`hardware_loop_refine_rule_on_a_scrolled_page`: 스크롤 2초 → 규칙이 정한 보정 장 → 커서 켬 →
  끔 → 켬, 사이마다 규칙대로. 루프 자체는 DXGI 화면 복제에 묶여 통째로 돌리지 못해 규칙만 떼어 같은 인코더에 걸었다. 60fps 8000k)

  | | 마지막 스크롤 장 | 보정 60장 뒤(누적) | 커서 켬 | 끔 | 다시 켬 |
  |---|---|---|---|---|---|
  | NVIDIA 54px | 2811B · 22.73dB | 41.05dB(296KB) | 673B → 보정 없음 | 13870B → 보정 60장 49.29dB(159KB) | 123B → 없음 |
  | NVIDIA 18px | 2788B · 47.15dB | 52.83dB(102KB) | 134B → 없음 | 16472B → 보정 60장 53.66dB(4.8KB) | 128B → 없음 |
  | Intel 54px | 7322B · 28.08dB | 45.29dB(341KB) | 19692B → 보정 60장 46.96dB(34KB) | 88B → 없음 | 129B → 없음 |
  | Intel 18px | 10846B · 42.64dB | 47.43dB(112KB) | 131B → 없음 | 128B → 없음 | 128B → 없음 |

  - 오래 멈춘 뒤의 첫 작은 변화는 인코더가 남은 비트를 몰아 써 14~20KB 로 나와 한 번 더 채운다(그때도 화질은 오른다). 그 뒤의 깜빡임은 다시
    가벼워 채우지 않는다 — 깜빡이는 커서가 보정을 끝없이 부르지 않는다. 헛도는 60장(70B 씩, 4.8KB)은 남는다.
  - **못 잰 것**: 실제 화면 · 실제 커서로 루프를 통째로 돌린 것, AMD, 출력보다 입력을 먼저 청하는 MFT(그러면 무거운 장의 크기가 정지 대기
    간격 250ms 뒤에야 와 보정이 그만큼 늦는다).

  **표 5 — 인코더 손잡이와 스크롤 화질**(`hardware_encoder_quality_vs_speed_on_a_scrolled_page` ·
  `hardware_encoder_other_knobs_on_a_scrolled_page`. 같은 글자 문서 · 같은 하네스, 움직임 2초. 칸 = 움직이는 동안 평균 PSNR(Y) dB · 출력
  kbps · 장당 인코딩 평균/최대 ms(ProcessInput 부터 MFT 가 다음 입력을 청할 때까지 — 두 MFT 모두 출력을 먼저 내 전 장이 재졌다, 첫 IDR 제외)
  · 같은 장을 간격 없이 몰아 넣었을 때 ms/장(처리량 한계). 4K 문서는 글자 줄이 왼쪽 1920px 안에만 있다. 측정 중 사용자가 PC 를 쓰고 있었다 —
  최대값은 한두 장의 튀는 값이라 흔들린다(같은 설정을 다시 돌리면 NVIDIA 54px 0 이 9.09 → 9.01ms))

  NVIDIA H.264 Encoder MFT(`AVEncCommonQualityVsSpeed`, 1080p 는 8000k · 60fps 가 기본, 30fps 는 4000k):

  | QvS | 1080p 18px | 1080p 54px | 1080p 108px | 1080p 30fps 54px | 4K 60fps 54px |
  |---|---|---|---|---|---|
  | **0(지금)** | 37.70 · 3396k · 2.7/5.7 · 3.7 | **18.64** · 7012k · 3.1/9.1 · 2.8 | 17.98 · 10228k · 3.1/7.8 · 2.6 | 18.26 · 4290k · 3.5/7.8 · 3.7 | 22.46 · 7001k · 8.1/13.7 · 8.6 |
  | 33 | 39.80 · 3799k · 4.2/10.7 · 3.5 | 25.07 · 4428k · 4.6/13.2 · 4.0 | 18.06 · 10483k · 4.6/11.4 · 4.0 | 21.52 · 2284k · 3.3/5.5 · 4.1 | 25.47 · 4710k · 10.4/16.2 · 11.7 |
  | 50 | 39.65 · 3758k · 3.4/8.0 · 3.3 | 26.61 · 4417k · 4.2/13.2 · 4.0 | 18.07 · 10465k · 4.2/9.3 · 4.1 | 22.57 · 2152k · 4.9/10.0 · 5.1 | 26.81 · 4471k · 11.2/18.5 · 10.2 |
  | 67 | 40.06 · 3794k · 4.9/7.4 · 6.7 | 26.44 · 4395k · 5.5/14.4 · 5.5 | 18.12 · 10675k · 6.3/12.3 · 6.9 | 22.60 · 2188k · 5.2/8.1 · 5.7 | 27.26 · 4396k · 16.0/24.6 · 16.4 |
  | 100 | 39.69 · 3485k · 5.4/12.0 · 6.3 | **28.42** · 4465k · 5.5/11.2 · 5.7 | 18.10 · 10757k · 6.5/15.4 · 5.8 | 26.03 · 2074k · 6.5/10.7 · 6.2 | 28.07 · 4308k · 14.8/20.5 · **17.4** |

  Intel Quick Sync Video H.264 Encoder MFT:

  | QvS | 1080p 18px | 1080p 54px | 1080p 108px | 1080p 30fps 54px | 4K 60fps 54px |
  |---|---|---|---|---|---|
  | **0(지금)** | 42.24 · 5048k · 6.2/13.2 · 6.8 | **29.99** · 6095k · 6.0/9.6 · 7.2 | 24.70 · 6138k · 6.2/8.6 · 6.6 | 31.03 · 3002k · 6.2/9.8 · 6.8 | 31.77 · 5791k · 14.3/29.1 · 16.1 |
  | 33 | 43.08 · 4776k · 7.4/9.4 · 7.9 | 28.80 · 6052k · 7.3/9.8 · 8.2 | 24.95 · 6163k · 7.0/10.2 · 7.9 | 30.22 · 3066k · 7.7/9.2 · 8.3 | 29.10 · 5726k · 17.6/29.3 · 19.9 |
  | 50 | 43.08 · 4776k · 7.3/9.1 · 7.8 | 28.80 · 6052k · 7.6/9.5 · 8.2 | 24.95 · 6163k · 7.3/9.4 · 7.8 | 30.22 · 3066k · 7.7/9.6 · 7.7 | 29.10 · 5726k · 16.4/30.0 · 17.1 |
  | 67 | 45.42 · 4393k · 9.0/10.8 · 9.4 | 29.55 · 6066k · 9.2/12.1 · 9.5 | 24.72 · 6059k · 9.1/11.6 · 9.5 | 30.66 · 3006k · 9.0/10.3 · 9.7 | 29.23 · 5844k · 17.1/35.3 · 29.8 |
  | 100 | 45.42 · 4393k · 9.2/11.8 · 9.6 | 29.55 · 6066k · 9.2/12.2 · 9.4 | 24.72 · 6059k · 9.1/11.4 · 9.7 | 30.66 · 3006k · 9.6/15.4 · 9.7 | 29.23 · 5844k · 17.4/32.6 · 18.9 |

  QualityVsSpeed 밖의 손잡이(QvS 0 위에 하나씩, 1080p 60fps 8000k. 칸 = PSNR · kbps · 평균/p95/최대 ms):

  | | NVIDIA 54px | NVIDIA 108px | Intel 54px | Intel 108px |
  |---|---|---|---|---|
  | 지금 그대로 | 18.64 · 7012k · 3.1/5.1/9.0 | 17.98 · 10228k · 3.3/5.5/6.4 | 29.99 · 6095k · 6.2/7.6/9.4 | 24.70 · 6138k · 6.0/7.3/7.7 |
  | `AVScenarioInfo` = DisplayRemoting | 18.64 · 7012k(바이트까지 같다) | 17.98 · 10228k(같다) | 28.83 · 6157k | 24.34 · 6242k |
  | `AVScenarioInfo` = DisplayRemotingWithFeatureMap | 같다 | 같다 | 같다 | 같다 |
  | `AVEncVideoMaxNumRefFrame` = 4 | 21.46 · 5046k · 3.1/5.4/9.2 | 17.98 · 9923k | 같다 | 같다 |
  | `AVEncAdaptiveMode` = None | 거부(같다) | 거부 | 거부 | 거부 |
  | DisplayRemoting + QvS 100 | 30.54 · 4762k · 5.2/8.5/9.9 | 23.63 · 5382k · 5.0/8.0/10.9 | 28.83 · 6157k | 24.34 · 6242k |

  - **적용: NVIDIA · 1440p 이하는 33, 그 밖(Intel · AMD · 벤더 모름 · NVIDIA 4K)은 0**(`h264_mf_windows` 의 `mf_hardware_quality_vs_speed` —
    벤더는 캡쳐 장치의 어댑터 VendorId 0x10DE). 한 값으로 두 어댑터를 다 넘는 것은 없었다: 33 · 50 은 Intel 54px 가 −1.19dB 이고 4K 최대가
    16.2 · 18.5ms, 67 · 100 은 NVIDIA 4K 가 평균 15~16ms · 몰아 넣기 16.4~17.4ms/장으로 60fps 를 못 낸다(0 은 8.6ms/장). 그래서 벤더로
    가르고(Intel 은 0 이 가장 좋다), 크기로 가른다(NVIDIA 4K 는 33 의 최대 16.2ms 가 60fps 간격 16.7ms 에 닿는다). NVIDIA 1080p 의 맞바꿈:
    54px 18.6 → 25.1dB · 18px +2.1dB, 출력 7.0 → 4.4Mbps, 장당 인코딩 평균 3.1 → 4.6ms — §8 앞의 "0 이면 NVENC 점유가 절반"을 화질에 쓴다.
    "1080p 최대 8ms 아래" 는 0 도 두 어댑터에서 못 맞춘다(NVIDIA 9.1 · Intel 9.6ms — 튀는 한 장, p95 로는 5.1 · 7.6ms).
  - 108px(휠 한 칸의 빠른 스크롤)는 NVIDIA 가 어느 값에서도 18dB 다 — QvS 로는 못 따라온다. 화면 원격용 `AVScenarioInfo` 는 NVIDIA 가 Ok 로
    받고 출력이 바이트까지 같다(무시). Intel 은 DisplayRemoting 에서 −1.2dB. 참조 장 4 는 NVIDIA 54px +2.8dB(시간 그대로, Intel 무시)로
    +5dB 에 못 미친다. 4K 의 Intel 은 QvS 0 에서도 몰아 넣기 16.1ms/장 · 최대 29ms 라 이미 60fps 끝자락이다.
  - 표 1~4 는 QvS 0(이 적용 전 설정)에서 잰 것이다. NVIDIA 의 새 설정에서 다시 잰 것은 표 7.

  **표 6 — NVIDIA 에서 실행 중 비트레이트를 바꿀 길**(`hardware_encoder_follows_a_bitrate_change` 를 넓혔다. 표 2 와 같은 8000k → 2000k →
  16000k, 60fps. 값 = `mf_hardware_rate_control` 의 평균 · 최대 · 버퍼 — 평균은 6000 · 1500 · 12000k)

  | 방법 | NVIDIA 54px | NVIDIA 18px | Intel 54px | Intel 18px |
  |---|---|---|---|---|
  | PeakConstrainedVBR, 값만(표 2) | 7012 → 3267 → 3910k | 3396 → 4616 → 4726k | 6095 → 1865 → 11374k | 5048 → 1644 → 8774k |
  | **(a) CBR 로 열고 값만** | **5772 → 1474 → 11507k** | **4601 → 1601 → 6222k** | 6197 → 5783 → 5893k | 5213 → 5652 → 5966k |
  | (b) PeakConstrainedVBR, 값 뒤 모드를 다시 | 표 2 와 바이트까지 같다 | 같다 | 같다 | 같다 |
  | (c) PeakConstrainedVBR, 값 뒤 `AVEncVideoForceKeyFrame` | 7012 → 3261 → 3924k | 3396 → 4368 → 4741k | 표 2 와 같다 | 같다 |

  - **NVIDIA 는 CBR 이면 실행 중 비트레이트가 따른다** — 54px 는 내린 직후 첫 15장 창이 1516k, 올린 첫 15장이 12264k. 18px 는 버퍼가 비는
    동안 30장쯤 걸린다(3637 → 2155 → 1239k). 18px 16000k 구간이 6.2Mbps 인 것은 그림이 그만큼만 필요해서다(55dB). 모드를 다시 걸기 · 키프레임은
    소용없다(c 는 IDR 이 하나 끼어 화질만 떨어진다). **Intel 은 거꾸로** CBR 에서 무시하고 PeakConstrainedVBR 에서 따른다 — 한 레이트 컨트롤로
    두 벤더를 다 바꿀 수 없다. 쓰려면 MFT 마다 모드를 가르거나 NVIDIA 만 다시 띄우기로 둬야 한다(제품 코드는 그대로다).
  - CBR 의 성질(움직임 2초 뒤 정지 60장): 채움 장으로 메우지 않는다 — 정지 장은 NVIDIA 67B · Intel 83B 짜리 건너뛴 장과 다시 보내는 장이
    섞인다(PeakConstrainedVBR 와 같은 모양). 정지 60장 누적 NVIDIA 1080p 408KB(PeakConstrainedVBR 296KB) · 4K 580KB(488KB). **첫 IDR** 은
    NVIDIA 1080p 154KB(174KB) · 4K 137KB(172KB) — §8 의 "4K 첫 IDR 160KB" 기준 안팎이다. Intel 은 두 모드 첫 IDR 이 같다(1080p 274KB ·
    4K 308KB — 버퍼 250KB 를 넘는다). 8000k 구간 NVIDIA 54px 는 CBR 이 5.8Mbps 에 20.7dB 로 PeakConstrainedVBR(7.0Mbps · 18.6dB)보다 낫다.

  **표 7 — 적용 뒤 제품 경로 재측정**(`open` 과 같은 속성, 덮어쓰기 없이. `hardware_encoder_refines_a_scrolled_page` ·
  `hardware_loop_refine_rule_on_a_scrolled_page`. NVIDIA 는 이제 1080p 에서 QvS 33, Intel 은 0 그대로)

  | | NVIDIA 54px 60fps 8000k | NVIDIA 18px 60fps 8000k | NVIDIA 54px 30fps 4000k | NVIDIA 18px 30fps 4000k |
  |---|---|---|---|---|
  | 움직이는 동안(평균 · 출력) | 25.07 · 4428k | 39.80 · 3799k | 21.52 · 2284k | 30.19 · 1618k |
  | 스크롤 장 바이트 중앙값(최소~최대) | 8391B(1496~37691) | 6352B(828~28365) | 8830B(3037~30297) | 5904B(447~17942) |
  | 움직임 마지막 장 | 30.57 (5474B) | 52.91 (1770B) | 25.64 (10697B) | 36.55 (2210B) |
  | +8 | 32.81 · 32K (+2.2) | 52.92 · 0.7K | 28.19 · 42K (+2.5) | 39.23 · 45K (+2.7) |
  | +16 | 35.62 · 75K (+5.1) | 52.92 · 1.3K | 30.95 · 91K (+5.3) | 41.85 · 93K (+5.3) |
  | **+60** | **49.82 · 321K (+19.3)** | **54.11 · 26K (+1.2)** | 46.21 · 382K (+20.6) | 49.52 · 247K (+13.0) |
  | +120 | 50.63 · 342K | 54.11 · 30K | | |

  - 움직이는 동안의 값이 표 5 의 33 행과 바이트까지 같다 — 제품 경로에 실제로 걸렸다. Intel 은 표 1 · 4 와 바이트까지 같다(0 그대로).
  - **보정 상수는 그대로 맞다.** 54px 는 정지 뒤 +16장에 +5dB, +60장에 +19.3dB 로 표 1(+18.3)과 같은 모양이고 누적 321KB 는 0.5초분(500KB)
    아래다. 18px 는 마지막 장이 이미 52.9dB(QvS 0 은 47.2)라 오를 자리가 적다(+1.2dB · 26KB, 대부분 70B 건너뛴 장).
  - 루프의 규칙(표 4 형식, 60fps 8000k, 문턱 `mean_frame_bytes / 4` = 3125B): 스크롤 장 중앙값 8391 · 6352B 는 문턱 위, 수렴한 뒤의 커서 장은
    116 · 73 · 115B(54px) · 135 · 128 · 128B(18px)로 문턱 아래 — 보정 60장은 마지막 스크롤 뒤에 한 번만 나간다. QvS 0 에서 보였던 "오래
    멈춘 뒤 첫 작은 변화가 14~20KB" 는 NVIDIA 33 에서는 나오지 않았다(Intel 은 그대로 19692B 로 한 번 더 채운다). 결정이 앞 장 크기보다
    먼저였던 경우 0/184.

**2026-12-09 — 소프트웨어(OpenH264) 경로의 정지 직후 보정**(video-13. 같은 개발기, 디버그 빌드 — 측정 중 다른 세션의 빌드가 돌아 장당
인코딩 시간은 참고 값이 아니다). 표 1 과 같은 글자 문서(줄 18 · 칸 9, 같은 해시)를 2초 스크롤한 뒤 같은 BGRA 를 3초 더 넣고 ffmpeg 로
풀어 원본 Y 와 견줬다(`h264_openh264` 의 `#[ignore]` 측정 `openh264_refines_a_scrolled_page`). 인코더는 제품 설정 그대로(ScreenContentRealTime
· RC Bitrate · 건너뛰기 · 무한 GOP), 값은 사다리의 소프트웨어 단(단 0 30fps 8000k · 직결 boost 16000k, 단 1 30fps 4000k, 단 2 15fps 1500k).
앞의 측정(가는 글자를 장마다 대각선으로 밀고 아래 1/4 잡음, 정지 12장)은 30fps 8000k 에서 +4장 +0.74dB 뒤 13B 장뿐, 4000k 는 +0.00dB 였다.

  **표 8 — OpenH264, 움직임 2초 뒤 같은 그림 반복**(칸 = 움직이는 동안 출력 kbps · 건너뛴 장 / 움직임 마지막 장 / 정지 뒤 · 누적 바이트.
  dB = PSNR(Y), "건너뜀" = 레이트 컨트롤이 그 장을 빈 출력으로 버렸다 — 뷰어에는 그보다 앞 그림이 남는다)

  | 크기 · 스크롤 | 30fps 8000k | 30fps 16000k | 30fps 4000k | 15fps 1500k |
  |---|---|---|---|---|
  | 1080p 54px | 4475k · 4/59 / 29746B 40.25 / 13B 장뿐 +0.00 | 4529k · 0/59 / 40.25 / 13B 장뿐 +0.00 | 3831k · **30/59** / **건너뜀** / +1 에 34532B 37.21 → +12 까지 37.33(+0.12) · 39KB | 1274k · **25/29** / **건너뜀** / +5 에 처음 나옴 31.92 → +24 까지 38.11(**+6.20**) · 144KB |
  | 1080p 18px | 2136k · 2/59 / 6440B 40.19 / 13B +0.00 | 2173k · 0/59 / 40.19 / 13B +0.00 | 2105k · 8/59 / 6489B 40.30 / 13B +0.00 | 821k · 17/29 / 14688B 38.84 / +5 에 2131B 38.94(+0.10) · 2.7KB |
  | 1440p 54px | 4739k · 8/59 / 23588B 41.35 / 13B +0.00 | 4774k · 0/59 / 41.35 / 13B +0.00 | 3490k · **31/59** / **건너뜀** / +1 에 22348B 33.78 → +18 까지 37.15(**+3.36**) · 126KB | 1141k · **26/29** / **건너뜀** / +4 에 처음 나옴 32.94 → +36 까지 39.69(**+6.75**) · 214KB |
  | 1440p 18px | 2107k · 4/59 / 10145B 41.61 / 13B +0.00 | 2035k · 0/59 / 41.64 / 13B +0.00 | 2038k · 14/59 / 10372B 41.55 / 13B +0.00 | 567k · 22/29 / **건너뜀** / +1 에 17457B 35.82 → +9 까지 37.42(+1.60) · 65KB |
  | 다른 후보: 정지 첫 장을 IDR(`force_intra_frame`, 30fps 8000k) | 1080p 54px 234KB 33.66(−6.59) · 18px 226KB 33.77(−6.42) · 1440p 54px 305KB 35.01 → +16 37.58(−3.77) · 18px 290KB 35.23 → 37.75(−3.86) | | | |

  - **눌리지 않은 조건에서는 오를 것이 없다.** OpenH264 는 8000k · 16000k 상한에서 2.0~4.8Mbps 만 쓰고 움직임 마지막 장이 이미
    40~42dB 다. 같은 그림은 13B 짜리 장(정적 매크로블록을 모두 P-skip — `svc_base_layer_md.cpp` 의 `pfSCDPSkipDecision`)으로만 나온다.
  - **눌린 조건(4000k · 1500k 의 54px, 1440p 18px 1500k)에서는 결함이 있다.** 레이트 컨트롤이 움직임 마지막 장을 건너뛰어 지금 루프로는
    뷰어에 **스크롤이 멈추기 전의 다른 위치 그림**이 다음 변화까지 남는다(흐림이 아니라 틀린 그림). 같은 그림을 다시 넣으면 그 그림이
    나오고(+1~+5장), 이어 레이트 컨트롤이 남는 비트로 다시 보내 +1.6~+6.8dB 오른다. 바이트가 실린 마지막 장은 늦게는 +36장(1440p
    15fps), 그 뒤는 13B 장뿐이다.
  - 다시 넣은 장들의 출력은 상한 아래다 — 1초 창 최대 1080p 1500k 약 990k · 1440p 1500k 약 1305k · 1440p 4000k 약 824k(장별 바이트로 셈).
    움직이는 동안의 1초 창이 상한을 넘은 것은 1080p 54px 1500k 의 1886k(정지 전 스크롤 구간 — 보정과 무관)뿐이다.
  - 정지 첫 장을 IDR 로 하면 상한 안의 IDR 이라 오히려 3.8~6.6dB 흐려지고 230~305KB 를 쓴다 — 쓰지 않는다. 낮은 QP IDR 은 재지 않았다
    (스트리밍 중 QP 범위를 바꾸는 길을 만들지 않았다).
  - **구현**(`native_capture` 의 `OpenH264StillRefine` · `run_bgra_capture_with_openh264`): 하드웨어 규칙과 같은 성격 — 실제 장의 출력이
    장당 예산(상한 / fps)의 1/4 이상이거나 **빈 출력(건너뜀)**이면 보정 장 수를 40(위 +36 에 여유)으로 채우고, 보정 장은 채우지 않으며
    가벼운 실제 장은 남은 수를 그대로 둔다. 보정 장이 남았으면 눈금에서 원본을 기다리지 않고 한 번만 보고(변화가 있으면 그 장을 낸다),
    없으면 인코더가 들고 있는 마지막 YUV 를 다시 인코딩한다(BGRA 를 따로 보관하지 않는다). 간격은 루프 눈금(1/fps) 그대로. 통계 줄의
    `N refine` 과 kbps 에 보정 장이 들어간다. macOS 1초 재전송은 그대로 둔다(실제 장으로 들어와 13B 라 채우지 않는다).
  - **못 잰 것**: 규칙을 이 인코더에 걸어 본 표 4 형식의 측정(`openh264_loop_refine_rule_on_a_scrolled_page` — 작성만 했고 디스크 부족으로
    돌리지 못했다: 커서 장의 크기가 문턱 아래인지 · 보정 장의 인코딩 시간), 실제 X11 · macOS · GPU 없는 Windows 화면.

## 9. 위험

- **하드웨어 MFT 는 벤더마다 다르게 군다**(받아 주는 `ICodecAPI` 속성 · 출력에 파라미터 셋을 끼우는 방식 · 비동기 이벤트 순서). 잴 수
  있는 것은 이 개발기의 NVIDIA 뿐이다 — Intel · AMD 는 지금의 ffmpeg 후보도 "실기 필수 · 미실측"이었다. 그래서 OpenH264 가 반드시 뒤에
  있고, 하드웨어가 첫 프레임 2초를 못 맞추면 감독 루프가 알아서 내려간다.
- **하이브리드 GPU 노트북**: 화면을 구동하는 어댑터와 인코더의 어댑터가 다르면 텍스처를 넘기지 못한다 — MFT 를 캡쳐 어댑터의 LUID 로
  골라야 한다(없으면 OpenH264).
- **OpenH264 의 화질 · 속도**는 x264 보다 못하다. 글자 선명도는 화면 내용 모드(`SCREEN_CONTENT_REAL_TIME`)와 품질 상한으로 맞춘다
  `[가정 — N0]`.
- **N2 가 끝날 때까지 v0.18.0 Windows 호스트는 ffmpeg 가 필요하다**(D3).
