# Filmvisor — 출처 기록

Filmvisor 는 오픈소스 FilmCraft 의 **데스크톱 앱(`apps/filmcraft`)** 을 고쳐 빌드한 것이다. 실행 파일 `filmvisor[.exe]` 로 Gitpervisor
설치 파일에 함께 실린다(Tauri externalBin, `src-tauri/binaries/filmvisor-<타깃 트리플>[.exe]`). Gitpervisor 는 그것을
`FILMCRAFT_DATA_DIR=<Gitpervisor 데이터>/filmvisor` 와 함께, 인자 없이 또는 `-- <파일>` 로 띄운다(`src-tauri/src/commands/filmvisor.rs`).

빌드는 `build.mjs` 가 재현하고(공용 부분은 `../native-editor-build.mjs`), 라이선스 검토는 `LICENSES.md`, 설치본에 싣는 고지 전문은
`FILMVISOR-NOTICES.txt`(build.mjs 가 만든다)에 있다.

- 라이선스 선택: FilmCraft 는 `MIT OR Apache-2.0` 이고 우리는 **MIT** 를 고른다. 업스트림 `LICENSE-MIT` · `LICENSE-APACHE` · `NOTICE` ·
  `ATTRIBUTION.md` 는 원문 그대로 고지 파일에 싣는다.
- 이름 · 로고는 오픈소스가 아니다(업스트림 `docs/brand/LICENSE-brand.txt`). 정보 창에 "Based on FilmCraft" 라고 글로만 적는다.

## 업스트림 저장소와 고정 커밋

| 저장소 | 커밋 | 쓰는 방식 |
|---|---|---|
| https://github.com/storytold/filmcraft | `c4e987c11c3b06e9f2d337421b6697ce7bb081d0` (v0.21.1) | 소스를 받아 `patches/` 를 차례로 건 뒤 `-p filmcraft` 만 빌드한다 |
| https://github.com/storytold/craft-libs | `52b9746cbc2f5e2952f63bedda247643cd0614fa` | cargo git 의존성. 고치지 않는다. 0006 이 `crates/aaf` 를 `vendor/craft-aaf` 로, `crates/video` 의 머리 파서를 `crates/stream-headers` 로 옮겨 온다 |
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
| 0006 | H.264 · HEVC · VP8/9 · AV1 · AAC 를 OS 와 그래픽 드라이버 것으로만. ProRes · DNx · APV · MPEG-1/2 비디오 · MPEG-TS/PS · AC-3 · Opus 구현 제거. 중간 파일과 기본 출력은 Motion JPEG + PCM |
| 0007 | 카메라 RAW · OpenEXR · AVIF · HEIF · JPEG XL 제거 |
| 0008 | 다른 제품 이름을 단 기능 · 패널 · 단축키 세트의 이름, 새 문구의 한국어, JetBrains Mono · Noto Serif 글꼴 제거 |

## 코덱을 누가 맡는가

| 형식 | Windows | macOS | Linux |
|---|---|---|---|
| H.264 · HEVC · VP9 · AV1 읽기 | Media Foundation(GPU → Microsoft 소프트웨어 변환). HEVC · VP9 · AV1 은 Microsoft Store 확장이 있어야 한다 | VideoToolbox(그 Mac 이 지원하는 것) | VA-API · NVDEC |
| H.264 · HEVC · AV1 쓰기 | NVENC · AMF · Quick Sync → H.264 만 Microsoft 소프트웨어 인코더 | VideoToolbox(H.264 · HEVC) | NVENC |
| AAC | Media Foundation(LC 5.1 까지) | AudioToolbox | 없음 — FLAC · MP3 · PCM |
| Motion JPEG · 무압축 · PCM · MP3 · FLAC · Vorbis · ALAC | 내장(순수 Rust) | 〃 | 〃 |

맡을 코덱이 없으면 까닭과 함께 거절한다. 소리만 못 읽는 파일(AC-3 · Opus 등)은 그림만으로 열리고, 가져올 때와 내보낼 때 어느 클립의 소리가
빠지는지 알린다. 자체 화면 코덱(gsc1 · gsc2)은 여기에 쓰지 않는다 — 화면 전송용이라 편집 중간 파일에 필요한 화질 단계 · 다른 도구와의 호환이 없다.

## 알려진 한계

- MPEG-TS(`.ts` · `.mts` · `.m2ts`) · MPEG-PS · MPEG-2 · ProRes · DNxHD/HR 파일은 열지 않는다. MXF 는 PCM 소리만, Ogg 는 Vorbis 만 읽는다.
- 내보내기에 2패스 · CRF · 10비트 H.264 · MXF 가 없다.
- 카메라 RAW 클립이 든 업스트림 프로젝트는 설정을 잃지 않고 열리지만 그 클립은 그려지지 않는다.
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
3. `cargo test` — `filmcraft-stream-headers` · `craft-aaf` · `filmcraft-codecs` · `filmcraft-platform` · `filmcraft-export` · `filmcraft-media` ·
   `filmcraft-engine` · `filmcraft-ui-egui` · `filmcraft`. 업스트림이 새로 넣은 문구는
   `cargo test -p filmcraft-ui-egui --lib -- --exact i18n::tests::missing_translations_report --nocapture` 가 알려 준다.
4. 커밋마다 `patches/000N-*.patch` 를 다시 뽑고(머리글 + `git diff --binary --full-index`), `build.mjs` 의 `sha` · `version` 을 고친 뒤 빌드한다.
   `patches/.gitattributes` 의 `*.patch -text` 는 지우지 않는다(업스트림 바이트를 그대로 담는다).
5. 표장 검사가 모르는 "artcraft" 를 내놓으면 출처를 확인하고 `knownMarks` 와 `LICENSES.md` 「남은 원본 이름」을 함께 고친다.
