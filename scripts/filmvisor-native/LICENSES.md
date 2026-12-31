# Filmvisor — 라이선스 검토

Filmvisor 실행 파일(FilmCraft v0.21.1 `apps/filmcraft` + `patches/`)에 실제로 컴파일되는 코드와 에셋의 검토 결과다. 기준은 `CLAUDE.md`
「라이선스」의 허용 목록(MIT · Apache-2.0 · BSD · ISC · Zlib · Unicode · CC0 · BSL-1.0 · 고치지 않은 MPL-2.0)이다. OR 는 허용 라이선스가
하나라도 있으면 통과, AND 는 모든 항이 허용돼야 통과다. 법률 검토가 아니다.

크레이트마다의 라이선스 표현식과 전문은 `FILMVISOR-NOTICES.txt` 에 있다(다섯 릴리스 타깃의 합집합, `cargo tree -e normal` 기준).

## 허용 목록 밖 크레이트

| 크레이트 | 라이선스 | 판정 |
|---|---|---|
| `epaint_default_fonts` | (MIT OR Apache-2.0) AND OFL-1.1 AND Ubuntu-font-1.0 | **통과** — Figvisor 와 같은 글꼴(Ubuntu Light · Noto Emoji · Hack · emoji-icon-font). 사용자가 Figvisor 에서 싣기로 했다(2026-12-19). 전문을 고지에 싣는다 |
| `jpeg-encoder` | (MIT OR Apache-2.0) AND IJG | **통과(조건 이행)** — "based in part on the work of the Independent JPEG Group" 을 고지 머리에 적는다 |
| `webpki-roots` | CDLA-Permissive-2.0 | **통과(조건 이행)** — 루트 인증서 목록(데이터). 전문을 고지에 싣는다. Figvisor 와 같다 |

GPL · LGPL · AGPL 만 허용하는 크레이트는 없다. `symphonia*` 는 MPL-2.0 이고 고치지 않는다. `crates/stream-headers` 와 `vendor/craft-aaf` 는
craft-libs(MIT OR Apache-2.0)에서 옮긴 것이다. 0013 의 `vendor/ac3`(`filmvisor-ac3`)도 craft-libs 의 AC-3 디코더를 옮겨 고친 사본이고
(MIT OR Apache-2.0, 원본의 `LICENSE-MIT` · `LICENSE-APACHE` 를 그대로 둔다), 0014 의 `vendor/os-still`(`os-still`, MIT)은 이 저장소의 자체
크레이트(`scripts/native-editor-shared/os-still`) 사본이다. 두 전문은 고지 파일에 실린다.

0015 의 `vendor/craft-theme` 는 craft-libs `crates/theme` 의 사본(MIT OR Apache-2.0)이다. 0018 · 0084 · 0085 의 `vendor/exr`(`filmvisor-exr`)는 exr 1.74.3 에서
읽기만 남겨 고친 사본이고 BSD-3-Clause 다(원본의 `LICENSE.md` 를 그대로 둔다 — 저작권 표기는 "Contributors to the OpenEXR Project" 와
"Contributors to the exrs Project"). 0016 의 `crates/intermediate`(`filmcraft-intermediate`)는 우리가 새로 쓴 크레이트이고 새 의존성이 없다. 다른 코덱
구현의 코드 · 표를 옮기지 않았고 구조는 공개 표준 ITU-T T.81 을 따랐다.

## 비코드 에셋

| 에셋 | 라이선스 | 판정 |
|---|---|---|
| Inter 다섯 굵기(FilmCraft `assets/fonts`) · Inter 두 굵기(craft-ui-contract) | OFL-1.1 | 통과 — Figvisor 선례(사용자 확인 2026-12-19) |
| **JetBrains Mono · Noto Serif** | OFL-1.1 | **싣지 않는다**(0008) — 사용자 확인을 받은 글꼴이 아니다. 시험에서만 쓴다(`crates/text` 의 `test-faces` 피처, build.mjs 가 실행 파일을 검사). 고정폭 글은 OS 글꼴(Consolas · Menlo · DejaVu Sans Mono)로 그린다 |
| 화면 아이콘 Lucide · Phosphor · Tabler · Carbon | ISC · MIT · MIT · Apache-2.0 | 통과. 전문을 고지에 싣는다 |
| 앱 아이콘 | — | 0003 이 새로 그린 도형으로 바꿨다 |
| ICC 프로파일 둘 · FOGRA51/52 측정 데이터(craft-cms) | CC0-1.0 · 고치지 않고 출처를 밝히면 자유 배포 | 통과(조건 이행) — craft-libs `NOTICE` 를 고지에 싣는다 |
| 글꼴 목록 색인(craft-font-store) | Apache-2.0 | 통과. 글꼴 자체는 들어 있지 않고, 사용자가 고르면 배포처에서 받는다 |
| 드라이버 인터페이스 선언(NVENC · NVDEC · AMF · VA-API) | MIT | 통과. 헤더의 저작권 고지를 고지 파일에 싣는다(`driverHeaderNotices`). 드라이버 · SDK 코드는 들어 있지 않다 |
| 번역 카탈로그 | MIT OR Apache-2.0 | 통과. 우리가 넣은 문구의 한국어는 새로 썼다 |
| **craft-fonts(BIZ UDPGothic 등) · 음성 인식 · 음성 합성 모델** | — | **싣지 않는다** |
| 내장 색 테마 Solarized Light · Solarized Dark · Tokyo Night · Nord · One Dark · Gruvbox(`vendor/craft-theme`, craft-libs 사본, 0015) | MIT | 통과(조건 이행) — craft-libs `NOTICE` 와 `licenses/` 의 전문을 고지에 싣는다(전문은 사본의 `licenses/` 에도 있다)(`NOTICE` 는 `solarized-light` 만 적었지만 두 테마의 색값은 같은 Solarized 것이다) |
| 내장 색 테마 `adwaita` · `breeze`(craft-theme) | 업스트림에 출처 표기 없음 | **싣지 않는다**(0015) — 색값의 출처 · 라이선스 표기가 없다. build.mjs 가 두 id 를 검사한다 |

## 싣지 않는 형식

- H.264 · HEVC · VP8 · VP9 · AV1 · AAC 를 푸는 코드 · 만드는 코드(0006). OS 와 드라이버에 넘기려고 머리 정보(해상도 · 화면 순서 · 참조 목록)만
  읽는다.
- ProRes · DNxHD/HR · APV · MPEG-1/2 비디오 인코더 · AC-3 인코더 · E-AC-3 · Opus · MPEG-TS/PS(0006, 0013).
- OpenEXR 의 B44 · B44A · DWAA · DWAB · HTJ2K · LJ2K 압축과 EXR 쓰기, 카메라 RAW · AVIF · HEIF · JPEG XL(0007). 운영체제가 열지 못하는 HEIC · AVIF(0046) · JPEG XL(0073)과 OpenEXR 의 다른 압축(0041 · 0087 ~ 0089)은 사용자가 따로 받은 FFmpeg 가 연다. FFmpeg 는 싣지 않는다.
  HEIC · AVIF · 카메라 RAW 사진은 운영체제의 디코더가 연다(0014, 디코더는
  싣지 않는다). `craft-develop-model` 은 이름과 달리 보정 설정의 자료형뿐이라(푸는
  코드 · CC BY 표 없음, MIT OR Apache-2.0) 남는다.

싣는 것은 MP3 · MP2 · FLAC · Vorbis · ALAC · PCM · Motion JPEG · MPEG-1/2 비디오(읽기만, 0011) · AC-3(읽기만, 0013) · 자체 중간 형식(읽기 · 쓰기, 0016) · OpenEXR(무압축 · RLE · ZIPS · ZIP · PIZ · PXR24 · ZSTD · 깊은 데이터, 읽기만, 0018 · 0084 · 0087 · 0088) 다. `build.mjs` 의 `leftOut` 이 빌드마다 검사한다. OS 코덱의 사용 허락은 개인 ·
비상업 용도로 제한될 수 있어 고지 머리에 그 문장을 적는다.

## 남은 원본 이름 — 실행 파일 문자열 검사(Windows x64)

`build.mjs` 의 표장 검사가 UTF-8 · UTF-16LE 두 가지로 센다. 남는 "artcraft" 는 고치지 않는 craft-libs 와 그 `crates/theme` 의 사본(`vendor/craft-theme`, 0015) 안에 있다:

| 문자열 | 출처 | 화면에 나오는가 |
|---|---|---|
| 기본 테마의 `"name": "ArtCraft"` · `craft.artcraft` · 파일 키 · 그 id 를 비교하는 기계어 | `vendor/craft-theme` | 예 — 설정 › 모양에 색 칩으로 나온다. 이름은 화면에 글자로 나오지 않고 접근성 이름으로만 쓰인다("ArtCraft" · "VectorCraft Modern") |
| "while ArtCraft Launcher › Settings › AI agents …" · "Off: turn on AI agents in ArtCraft Launcher …" | `crates/automation` | 아니오 — 에이전트 서버와 그 설정 화면을 뺐다(0004) |
| `artcraft-launcher` · `getartcraft.com/launcher-catalog.toml` · `ARTCRAFT_LAUNCHER_PRETEND_VERSION` | `crates/update` | 아니오 — 업데이터를 끈 판에서는 불리지 않는다(0004) |
| 맨 상수 "ArtCraft"(폴더 · 개발사 이름) | craft-libs, `apps/filmcraft` 의 Nightly 전용 경로 | 아니오 |

정보 창의 "Based on FilmCraft" 와 기여자 목록은 일부러 남긴 출처 표기다.
