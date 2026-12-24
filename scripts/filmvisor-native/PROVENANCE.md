# Filmvisor — 출처 기록

Filmvisor 는 오픈소스 FilmCraft 의 **데스크톱 앱(`apps/filmcraft`)** 을 고쳐 빌드한 것이다. 실행 파일 `filmvisor[.exe]` 로 Gitpervisor
설치 파일에 함께 실린다(Tauri externalBin, `src-tauri/binaries/filmvisor-<타깃 트리플>[.exe]`). Gitpervisor 는 그것을
`FILMCRAFT_DATA_DIR=<Gitpervisor 데이터>/filmvisor` 와 함께, 인자 없이 또는 `-- <파일>` 로 띄운다(`src-tauri/src/commands/filmvisor.rs`).
사용자가 받은 FFmpeg 를 찾았으면 그 절대 경로도 `FILMVISOR_FFMPEG` 로 넘긴다(0009 — FFmpeg 는 싣지도 받아 주지도 않는다).

빌드는 `build.mjs` 가 재현하고(공용 부분은 `../native-editor-build.mjs`), 라이선스 검토는 `LICENSES.md`, 설치본에 싣는 고지 전문은
`FILMVISOR-NOTICES.txt`(build.mjs 가 만든다)에 있다.

- 라이선스 선택: FilmCraft 는 `MIT OR Apache-2.0` 이고 우리는 **MIT** 를 고른다. 업스트림 `LICENSE-MIT` · `LICENSE-APACHE` · `NOTICE` ·
  `ATTRIBUTION.md` 는 원문 그대로 고지 파일에 싣는다.
- 이름 · 로고는 오픈소스가 아니다(업스트림 `docs/brand/LICENSE-brand.txt`). 정보 창에 "Based on FilmCraft" 라고 글로만 적는다.

## 업스트림 저장소와 고정 커밋

| 저장소 | 커밋 | 쓰는 방식 |
|---|---|---|
| https://github.com/storytold/filmcraft | `c4e987c11c3b06e9f2d337421b6697ce7bb081d0` (v0.21.1) | 소스를 받아 `patches/` 를 차례로 건 뒤 `-p filmcraft` 만 빌드한다 |
| https://github.com/storytold/craft-libs | `52b9746cbc2f5e2952f63bedda247643cd0614fa` | cargo git 의존성. 고치지 않는다. 0006 이 `crates/aaf` 를 `vendor/craft-aaf` 로, `crates/video` 의 머리 파서를 `crates/stream-headers` 로, 0013 이 `crates/audio` 의 AC-3 디코더를 `vendor/ac3` 로 옮겨 온다. 0015 는 `crates/theme` 의 사본을 `vendor/craft-theme` 에 두고 `[patch]` 로 바꿔 끼운다 |
| https://github.com/storytold/egui | `327a96f97134fe6b677b902a02534d4583043c4c` | cargo git 의존성(egui 포크). 고치지 않는다 |
| https://github.com/storytold/winit | `60d49bec0ab21a0f085dd0f89587771d42fdeda4` | 〃 |
| https://github.com/storytold/cpal | `46a1628163deed5c3304e042897cf061df6e6ab1` | 〃 (소리 출력) |
| https://github.com/storytold/craft-ai-integrations | `d94a3593adcff504eaaad9e5aee4c84fd2f07a72` | 〃 (`craft-ai-agents` 하나. 0004 가 부르는 길을 끊었다) |
| https://github.com/storytold/craft-fonts | — | **쓰지 않는다**(`CRAFT_FONTS_DIR` 을 지운다). 한글 · 한자 · 가나는 시스템 글꼴로 그린다 |

## 패치

`patches/*.patch` 를 번호순으로 `git apply` 한다. 무엇을 왜 고쳤는지는 각 패치 머리에 영어로 적었고, 고친 파일 목록은 고지 파일 앞쪽에 있다.
여러 까닭으로 고친 파일은 대개 가장 앞 번호의 패치에 통째로 들어 있다.

| 패치 | 내용 |
|---|---|
| 0001 | 업스트림 표장 · Discord · 웹사이트 링크 제거 |
| 0002 | 화면에 보이는 이름을 Filmvisor 로. 소스 문장과 번역 카탈로그의 열쇠를 같이 바꿨다(한쪽만 바뀌면 그 문장만 영어로 나온다) |
| 0003 | 올빼미 아이콘 대신 새로 그린 재생 단추 도형 |
| 0004 | 업데이터 · 에이전트 서버 끄기, 앱 id · 테마 폴더 분리 |
| 0005 | 데이터 폴더 하나당 프로세스 하나. 두 번째 실행은 파일을 떠 있는 창에 넘기고, 넘기지 못하면 알리고 끝난다(같은 프로젝트가 두 창에 열려 저장이 덮이는 것을 막는다) |
| 0006 | H.264 · HEVC · VP8/9 · AV1 · AAC 를 OS 와 그래픽 드라이버 것으로만. ProRes · DNx · APV · MPEG-1/2 비디오(디코드는 0011 이 되살렸다) · MPEG-TS/PS · AC-3(디코드는 0013 이 되살렸다) · E-AC-3 · Opus 구현 제거. 중간 파일과 기본 출력은 Motion JPEG + PCM(중간 파일은 0016 · 0017 뒤로 8비트 불투명일 때만) |
| 0007 | 카메라 RAW · OpenEXR · AVIF · HEIF · JPEG XL 제거(HEIC · AVIF · RAW 는 0014 가 운영체제 디코더로 연다. OpenEXR 의 무손실 압축 읽기는 0018 이 되살렸다) |
| 0008 | 다른 제품 이름을 단 기능 · 패널 · 단축키 세트의 이름, 새 문구의 한국어, JetBrains Mono · Noto Serif 글꼴 제거 |
| 0009 | 이 빌드가 못 읽는 파일을 사용자의 FFmpeg 로 미디어 캐시에 바꿔 놓고 읽는다(`crates/engine/src/ffmpeg_bridge.rs`). 인자는 배열로만, `file` 프로토콜과 허용한 형식만, 결과는 열어 본 뒤 이름을 바꾼다 |
| 0010 | "무압축 10비트 4:2:2(v210)" 내보내기를 이름대로 10비트로. 업스트림의 실수 화소 렌더 길을 v210 에 이었다(업스트림도 8비트 렌더를 10비트 칸에 담았다) |
| 0011 | MPEG-1/2 영상의 디코드만 되살린다(craft-video `mpeg2-decode`). `.m2v` · `.m1v` · `.mpv` 기본 스트림(`crates/codecs/src/mpeg2_es.rs`, 새로 씀)과 MOV · MP4 · MKV 속 MPEG-1/2(XDCAM · IMX · HDV 포함)가 FFmpeg 없이 열린다. 인코더 · MPEG-TS/PS 분리는 계속 뺀다. 가운데서 잘린 녹화의 맨 앞은 처음으로 풀 수 있는 그림으로 채운다(`crates/codecs/src/gop.rs`, 모든 코덱 공통) |
| 0012 | MXF 속 MPEG-2(XDCAM · IMX)와 H.264 8비트 4:2:0 의 그림을 되살린다. MPEG-2 는 0011 의 디코더, H.264 는 OS 디코더로 푼다. MPEG-2 열린 GOP 의 I 그림에서도 건너뛰기를 시작한다(업스트림은 맨 앞부터). ProRes · DNx · CinemaDNG 와 OS 가 받지 않는 H.264 는 이름을 대며 거절하고 0009 의 다리로 보낸다. 예전 변환 사본이 직접 풀리는 그림을 가리지 않게 한다 |
| 0013 | AC-3 소리의 디코드만 되살린다. craft-libs 디코더의 사본 `vendor/ac3`(`filmvisor-ac3`, E-AC-3 갈래 · 프로그램 조립기 · 인코더는 뺐다)가 `.ac3` 파일과 MKV · MP4 · MOV 속 트랙을 푼다. bsid 8 을 넘는 것(반 · 1/4 표본율 AC-3, E-AC-3)은 이름을 대며 거절하고 0009 의 다리로 보낸다. craft-audio 의 `ac3-decode` 는 계속 끈다 |
| 0014 | HEIC · AVIF · 카메라 RAW 사진과 CinemaDNG 폴더를 운영체제의 디코더로 연다(`vendor/os-still` 사본, 디코더는 싣지 않는다). 사진은 FFmpeg 다리로 보내지 않는다. 창에서 가져오는 사진은 취소할 수 있는 작업이 먼저 푼다 |
| 0015 | 내장 색 테마 Adwaita · Breeze 를 뺀다(`vendor/craft-theme` 사본과 `[patch]`). 둘을 골라 둔 설정은 앱 기본 테마로 열린다 |
| 0016 | 10비트 또는 투명 소스의 렌더 미리보기 · 프록시 · 변환본을 자체 형식(`crates/intermediate`, 새로 씀, MOV 의 `fvi1`)으로 만든다. 내보내기 목록에는 없다 |
| 0017 | 자체 중간 형식에 투명을 잇고, 8비트를 넘거나 투명이 있는 원본은 FFmpeg 가 파이프로 보낸 원시 그림을 자체 형식 MOV 사본으로 만든다(`crates/export/src/raw_movie.rs`, `crates/engine/src/ffmpeg_bridge.rs`) |
| 0018 | 무압축 · RLE · ZIPS · ZIP 으로 저장한 OpenEXR 그림 · 시퀀스를 읽는다(`vendor/exr` 사본 `filmvisor-exr`, 읽기만). 다른 압축은 이름을 대며 거절하고, EXR 내보내기는 없다 |

## 코덱을 누가 맡는가

| 형식 | Windows | macOS | Linux |
|---|---|---|---|
| H.264 · HEVC · VP9 · AV1 읽기 | Media Foundation(GPU → Microsoft 소프트웨어 변환). HEVC · VP9 · AV1 은 Microsoft Store 확장이 있어야 한다 | VideoToolbox(그 Mac 이 지원하는 것) | VA-API · NVDEC |
| H.264 · HEVC · AV1 쓰기 | NVENC · AMF · Quick Sync → H.264 만 Microsoft 소프트웨어 인코더 | VideoToolbox(H.264 · HEVC) | NVENC |
| AAC | Media Foundation(LC 5.1 까지) | AudioToolbox | 없음 — FLAC · MP3 · PCM |
| Motion JPEG · 무압축 · PCM · MP3 · FLAC · Vorbis · ALAC | 내장(순수 Rust) | 〃 | 〃 |
| MPEG-1/2 영상 · AC-3 소리(읽기만) | 내장(순수 Rust) | 〃 | 〃 |
| 자체 중간 형식(`fvi1`, 읽기 · 쓰기) | 내장(순수 Rust) | 〃 | 〃 |
| OpenEXR 무압축 · RLE · ZIPS · ZIP(읽기만) | 내장(순수 Rust) | 〃 | 〃 |
| HEIC · AVIF · 카메라 RAW 사진(읽기만) | Windows Imaging Component(Microsoft Store 이미지 확장이 있어야 한다) | Image I/O | HEIC · AVIF 는 못 연다. RAW 는 카메라 미리보기만 |

맡을 코덱이 없으면 까닭과 함께 거절한다. 소리만 못 읽는 파일(E-AC-3 · Opus 등)은 그림만으로 열리고, 가져올 때와 내보낼 때 어느 클립의 소리가
빠지는지 알린다. 자체 화면 코덱(gsc1 · gsc2)은 여기에 쓰지 않는다 — 화면 전송용이라 편집 중간 파일에 필요한 화질 단계 · 다른 도구와의 호환이 없다.

## 알려진 한계

- MPEG-TS(`.ts` · `.mts` · `.m2ts`) · MPEG-PS · ProRes · DNxHD/HR · E-AC-3 · DTS · TrueHD · Opus 와 AVI 속 AC-3 는 스스로 열지 않는다. Gitpervisor 가 FFmpeg 를 넘겨 주면(0009)
  미디어 캐시의 사본으로 읽는다 — 이 앱이 풀 수 있는 그림은 그대로 옮기고, 못 푸는 그림은 8비트 불투명이면 Motion JPEG, 8비트를 넘거나 투명이 있으면 자체 형식(10 · 12비트, 투명 유지) 사본이 된다. 8192x8192 화소를
  넘는 그림과 libvpx 가 없는 FFmpeg 로 연 투명 WebM 은 8비트 Motion JPEG 로 줄고 화면에 그렇게 적힌다.
  FFmpeg 가 없으면 형식 이름과 받는 곳을 알리며 거절한다. 사본은 50GB 까지 두고 오래 안 쓴 것부터 지운다.
  TS/PS 에 든 MPEG-1/2 그림은 다시 압축하지 않고 원본 그대로 옮긴다(0011).
- 자체 중간 형식 파일은 Filmvisor 에서만 열린다. 4:2:2 사본은 색 해상도가 가로 절반이라, 투명 PNG 등이 얹힌 8비트 구간의 미리보기도 4:4:4 8비트
  Motion JPEG 에서 4:2:2 10비트가 된다. 8192x8192 화소를 넘으면 Motion JPEG 이다.
- 4K 사본은 초당 70~130MB 라, 긴 영상 하나가 50GB 상한을 넘어 디스크가 찰 때까지 쓸 수 있다. 다 차면 오류로 끝나고 쓰던 사본은 지운다.
- HDR 원본의 미리보기 · 프록시 · 변환본은 SDR(BT.709)이 되고, HDR 마스터링 메타데이터는 남지 않는다. 소리가 늦게 시작하는 원본은 변환하는 동안
  FFmpeg 가 메모리를 많이 쓸 수 있다.
- 세로로 돌려 찍은 4:2:2 원본(회전 표시)은 색 해상도가 가로 · 세로 모두 절반이 될 것으로 본다(코드를 읽은 추정, 재지 않았다).
- AVI 속 10비트(v210 포함)는 8비트로 다룬다. 옛 프로젝트에 저장된 MKV · AV1 은 파일을 다시 읽기 전까지 10비트 구간도 8비트 미리보기다. 다시
  읽으면 8비트 구간의 기존 미리보기도 한 번 무효가 된다.
- OpenEXR 은 PIZ · PXR24 · B44 · B44A · DWAA · DWAB · HTJ2K 압축과 깊은(deep) 데이터를 거절하고 FFmpeg 다리로도 보내지 않는다. 표시 창이 큰
  파일(6,710만 화소까지)은 한 장에 최대 1GiB 를 잡는다.
- MXF 속 비월 · 10비트 · 4:2:2 H.264 는 직접 풀지 못해 다리로 보낸다(Windows 에서 확인).
- 2.1 · 3.0 · 4.0 · 5.0 AC-3 는 빈 채널이 있는 5.1 로 보인다(앱이 1 · 2 · 6 채널만 안다).
- 사진은 모두 8비트 sRGB 로 들어오고 RAW 의 보정 설정(노출 등)은 적용하지 않는다. 업스트림 프로젝트의 RAW 설정은 보존만 한다.
- Windows 에서는 투명이 있는 AVIF 가 알림 없이 불투명하게 들어온다(Windows 디코더가 알파를 버린다).
- Linux 는 HEIC · AVIF 를 열지 못하고 RAW 는 카메라가 넣어 둔 미리보기만 연다. 미리보기로 열었다는 표시는 가져올 때 프로젝트에 저장되므로, 원본으로
  열었던 프로젝트를 다른 PC 에서 열어 미리보기로 바뀌어도 표시가 나오지 않는다.
- 미디어 다시 연결 · 푸티지 바꾸기 · 바뀐 파일 다시 읽기, 명령줄로 파일을 주고 시작할 때는 창 스레드가 사진을 풀어 큰 RAW 면 잠깐 멈출 수 있다.
- 가져온 사진은 푼 채 메모리에 남는다(2,400만 화소면 장당 약 96MB). 64MB 가 넘는 RAW · HEIC 는 미디어 브라우저에 썸네일 · 정보가 나오지 않는다.
- v210 으로 내보낸 파일을 이 앱에서 다시 열면 화면 · 편집은 아직 8비트다. v210 내보내기는 렌더 한 장당 메모리를 3배(화소당 4 → 12바이트) 쓴다.
  DPX 시퀀스("10-bit RGB")는 여전히 8비트 렌더를 10비트 칸에 담는다(업스트림과 같다).
- 큰 `.m2v` 를 가져오면 색인이 없어 파일을 끝까지 한 번 읽느라 창이 잠깐 멈출 수 있다(2GB 에 2.4~2.7초). 3:2 풀다운과 일반 프레임이 섞인
  `.m2v` 는 평균 프레임률 하나로 재생한다.
- 확인하지 못한 것: 실제 카메라 · 방송 MPEG-2 · MXF · AC-3 파일, 필드 그림 · 듀얼 프라임 파일, 실제 카메라 RAW · 휴대전화 HEIC, 이미지 확장이 없는
  Windows, macOS · Linux 빌드와 실행, 0009~0018 을 넣은 릴리스 빌드, 앱 화면에서의 영상 재생과 AC-3 소리,
  앱 창에서의 자체 형식 재생과 EXR 끌어 놓기 · 파일 고르기, 실제 PIZ · DWA 파일과 다른 프로그램이 쓴 EXR, FFmpeg 8 이 아닌 판.
- 소리 트랙을 알리기만 하고 데이터가 없는 TS 는 변환이 실패한다. 읽다가 끊긴 원본은 짧은 사본으로 남을 수 있다.
- 내보내기에 2패스 · CRF · 10비트 H.264 · MXF 가 없다.
- Linux 는 VA-API · NVIDIA 드라이버가 없으면 H.264 를 읽지도 쓰지도 못한다.
- 한국어 · 일본어 · 중국어 · 힌디어 화면은 컴퓨터에 깔린 글꼴로 그린다(글꼴을 싣지 않는다). 그 글꼴이 없으면 영어로 남고 아래 줄에 까닭이 나온다.
- 한국어 화면에서도 일부 문구(효과 · 형식의 고유 이름, 드물게 쓰는 공용 대화 상자)는 영어로 나온다. v0.21.1 의 한국어 카탈로그에 없던 문구는
  0008 이 채웠고, 공용 부품(craft-ui)의 문구도 화면 언어를 따르게 했다(업스트림은 모든 언어에서 영어).

## 빌드 도구(빌드에만 쓰고 싣지 않는다)

Rust 1.95 이상(업스트림 `rust-version`), C 컴파일러(`ring` 하나), Windows SDK 의 rc.exe(아이콘 · VERSIONINFO), Node.js, git.
Linux 는 `.github/actions/native-editor-bin/action.yml` 의 apt 목록. 환경변수는 `build.mjs` 의 `env` 가 정한다.

Windows x64 실행 파일은 191.7MB(2026-12-23, Rust 1.95), 의존성이 이미 빌드된 상태에서 업스트림 크레이트를 다시 빌드하는 데 52분(작업 수 2) 걸렸다.

## 업스트림 판 올리기

1. 작업 사본(`<작업 폴더>/filmcraft`)에서 새 태그를 받아 브랜치를 만들고 패치를 번호순으로 `git apply --3way` 한다. 한 패치에 커밋 하나.
2. 0006 의 `crates/stream-headers` 와 `vendor/craft-aaf` 는 새 craft-libs rev 의 `crates/video` · `crates/aaf` 와 견줘 바뀐 곳을 옮긴다.
   머리 파서에 픽셀을 푸는 표 · 코드를 들이지 않는다.
   `vendor/ac3` 는 craft-libs `crates/audio/src/ac3` 의 사본이라 새 rev 에서 다시 만든다. 뺄 것(E-AC-3 갈래 · 프로그램 조립기 · 인코더)과 고친 것
   (bsid 9 · 10 거절, 결합 채널 델타 비트 배분)은 사본의 `Cargo.toml` 주석과 0013 머리글에 있다. `vendor/os-still` 은
   `scripts/native-editor-shared/os-still` 의 사본이다 — 원본을 고치면 다시 복사해 패치를 다시 뽑는다.
   `vendor/craft-theme` 는 새 rev 의 `crates/theme` 에서 다시 만든다. 뺄 것은 테마 JSON 둘(adwaita · breeze), `builtins.rs` 의 그 두 줄과 개수(배열
   길이 · 머리 주석), 시험 · README · bin, `lib.rs` 의 시험 모듈이다. 사본 `Cargo.toml` 의 rev 두 곳과 머리 주석, `appearance.rs` 시험의 개수 15 도
   맞춘다. `vendor/exr` 는 exr 1.74.3 에서 읽기만 남긴 것이라, exr 의 새 판과 견줘 바뀐 곳을 손으로 옮긴다(뺀 것 · 고친 것은 사본의 `Cargo.toml`
   주석). 뺀 압축의 코드와 쓰기는 들이지 않는다.
3. `cargo test` — `filmcraft-stream-headers` · `craft-aaf` · `filmvisor-ac3` · `os-still` · `filmcraft-codecs` · `filmcraft-platform` · `filmcraft-export` · `filmcraft-media` ·
   `filmcraft-engine` · `filmcraft-ui-egui` · `filmcraft` · `filmcraft-intermediate` · `craft-theme`(온전한 사본으로 먼저 돌린 뒤 시험을 뺀다).
   실제 FFmpeg 를 쓰는 시험은 `cargo test -p filmcraft-engine --lib ffmpeg_bridge_tests -- --ignored`. 업스트림이 새로 넣은 문구는
   `cargo test -p filmcraft-ui-egui --lib -- --exact i18n::tests::missing_translations_report --nocapture` 가 알려 준다.
   실제 OS 디코더가 필요한 시험(HEIC · AVIF 등)은 `--ignored` 로 따로 돌린다(`os-still` 의 `real_samples` 는 견본 폴더를 `OS_STILL_SAMPLES` 로 준다).
   개발 PC 에서 전부터 실패하는 시험은 `filmcraft-codecs` 의 `matroska_audio_is_sample_aligned_with_ffmpeg`(`ref_vorbis_48k.mkv: no CodecDelay`)와
   `filmcraft-platform` 의 `main10_encodes_hdr_signal_and_repeated_keyframes` 이고, `filmcraft-platform` 의 `media_foundation` · `nvenc_export` 몇 건은
   함께 돌릴 때만 실패한다(단독으로는 통과). `filmcraft-engine` 전체 시험은 CPU 가 바쁘면 기본 스레드 수에서 1~2건 흔들린다(스레드 6개로는 1483건 통과). `filmcraft-export` 의 결정성
   시험 둘도 가끔 실패한다(`-- --test-threads 1` 이면 통과).
4. 커밋마다 `patches/000N-*.patch` 를 다시 뽑고(머리글 + `git diff --binary --full-index`), `build.mjs` 의 `sha` · `version` 을 고친 뒤 빌드한다.
   `patches/.gitattributes` 의 `*.patch -text` 는 지우지 않는다(업스트림 바이트를 그대로 담는다).
5. 표장 검사가 모르는 "artcraft" 를 내놓으면 출처를 확인하고 `knownMarks` 와 `LICENSES.md` 「남은 원본 이름」을 함께 고친다.
