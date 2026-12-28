# Pdfvisor — 라이선스 검토

Pdfvisor 실행 파일(PdfCraft v0.23.2 `apps/pdfcraft` + `patches/`)에 실제로 컴파일되는 코드와 에셋의 검토 결과다. 기준은 `CLAUDE.md`
「라이선스」의 허용 목록(MIT · Apache-2.0 · BSD · ISC · Zlib · Unicode · CC0 · BSL-1.0 · 고치지 않은 MPL-2.0)이다. OR 는 허용 라이선스가
하나라도 있으면 통과, AND 는 모든 항이 허용돼야 통과다. 법률 검토가 아니다.

크레이트마다의 라이선스 표현식과 전문은 `PDFVISOR-NOTICES.txt` 에 있다(다섯 릴리스 타깃의 합집합, `cargo tree -e normal` 기준).

## 허용 목록 밖 크레이트

| 크레이트 | 라이선스 | 판정 |
|---|---|---|
| `epaint_default_fonts` | (MIT OR Apache-2.0) AND OFL-1.1 AND Ubuntu-font-1.0 | **통과** — Figvisor 와 같은 글꼴(Ubuntu Light · Noto Emoji · Hack · emoji-icon-font). 사용자가 Figvisor 에서 싣기로 했다(2026-12-19). 전문을 고지에 싣는다. 0042 부터 Noto Emoji 에서 쓴 글자만 사용자의 문서에도 넣는다(OFL 1.1 은 문서에 넣기를 허락한다) |
| `jpeg-encoder` 0.6.1 | (MIT OR Apache-2.0) AND IJG | **통과(조건 이행)** — "based in part on the work of the Independent JPEG Group" 을 고지 머리에 적는다 |
| `webpki-roots` | CDLA-Permissive-2.0 | **통과(조건 이행)** — 루트 인증서 목록(데이터). 전문을 고지에 싣는다. Figvisor 와 같다 |

GPL · LGPL · AGPL 만 허용하는 크레이트는 없다(`self_cell` 은 `Apache-2.0 OR GPL-2.0-only` → Apache-2.0). `vendor/` 의 사본(lopdf · winit ·
egui-wgpu · vello_* · edit-session · craft-image-codecs · os-still(MIT, 이 저장소의 자체 크레이트) · craft-theme · craft-pages · craft-review(MIT OR Apache-2.0, craft-libs 사본) · egui-winit(MIT OR Apache-2.0, egui 사본))은
모두 MIT 또는 Apache-2.0 이다.

0011 이 더한 의존성은 `objc2-vision` 0.3.2(Zlib OR Apache-2.0 OR MIT, macOS 전용) 하나이고 허용 목록 안이다. 0013 이 `Cargo.lock` 에 더한 꾸러미는 경로 크레이트 `os-still` 하나이고,
0014 는 `craft-theme` 의, 0018 은 `craft-pages` 의, 0032 는 `craft-review` 의, 0061 은 `egui-winit` 의 출처를 git 에서 `vendor/` 로 바꿀 뿐이다. 0019 ~ 0031 과 0033 ~ 0041 에 새 외부 의존성은 없다.

## 비코드 에셋

| 에셋 | 라이선스 | 판정 |
|---|---|---|
| Inter Regular · Medium · SemiBold | OFL-1.1 | 통과 — Figvisor 선례(사용자 확인 2026-12-19) |
| **JetBrains Mono · Dancing Script** | OFL-1.1 | **싣지 않는다**(0008) — 사용자 확인을 받은 글꼴이 아니다. 소스 파일은 업스트림 시험용으로 남지만 실행 파일에는 없다(build.mjs 가 검사) |
| Foxit 표준 14종 대체 글꼴 · Adobe CMap | BSD-3-Clause | 통과. PDF 를 화면에 그릴 때 쓴다 |
| ICU4X 데이터 | Unicode-3.0 | 통과 |
| ICC 프로파일(hayro) | CC0-1.0 | 통과 |
| ICC 프로파일 craft-coated-fogra39 · photocraft-coated-cmyk(craft-cms) | CC0-1.0 | 통과(조건 이행) — 앞의 것은 FOGRA39 측정 데이터에서 만들었다(데이터 자체는 싣지 않는다). 출처를 적은 craft-libs `NOTICE` 를 고지에 싣는다 |
| 내장 색 테마 `solarized-dark`(craft-theme) | MIT(Copyright (c) 2011 Ethan Schoonover) | 통과(조건 이행) — 이 craft-libs 판의 고지에 빠져 있어 build.mjs 가 전문을 따로 싣는다. 색값은 남아 있고 `vendor/craft-theme` 사본에도 전문이 있다 |
| 내장 색 테마 `adwaita` · `breeze`(craft-theme) | 업스트림에 출처 표기 없음 | **싣지 않는다**(0014) — build.mjs 가 두 id 를 검사한다 |
| SCOWL 영어 단어 목록(craft-text) | 고지 조건의 허용형 | 통과(조건 이행) — 업스트림 고지에 빠져 있어 우리가 따로 싣는다 |
| Lucide 아이콘 · freehand-highlighter | ISC AND MIT · CC0-1.0 | 통과 |
| 앱 아이콘 | — | 0004 가 새로 그린 도형으로 바꿨다 |
| craft-i18n 한국어 카탈로그 | MIT OR Apache-2.0 | 통과. 빠진 번역은 우리가 새로 썼다 |
| **ocrs 텍스트 인식 모델** | CC-BY-SA-4.0 | **싣지 않는다.** 내려받게 하지도 않는다 — Windows · macOS 에서는 운영체제의 글자 인식을 부르고(0011), Linux 에서는 따로 깔린 Tesseract 를 외부 프로그램으로 부른다 |
| craft-fonts(BIZ UDPGothic 등) | OFL-1.1 | **싣지 않는다** |
| 한국어 글꼴(0010) | 사용자 컴퓨터에 깔린 것 | **싣지 않는다** — 한글을 쓸 때 그 글꼴에서 쓴 글자만 사용자의 문서에 넣는다. 글꼴이 스스로 밝힌 허락(OS/2 `fsType`)이 편집 가능한 문서에 넣기 · 부분 글꼴을 막으면 쓰지 않고, 윤곽을 다른 형식(Type 3)으로 바꾸는 CFF 글꼴은 OFL 일 때만 쓴다 |

## 싣지 않는 형식

영상 · 소리 코덱, OpenEXR · JPEG XL · PRC 3D(0007), HEIF · AVIF · 카메라 RAW 는 컴파일되지 않는다. `build.mjs` 의 `leftOut` 이 빌드마다 검사한다.
HEIC · AVIF · 카메라 RAW 사진은 운영체제의 디코더가 연다(0013, `vendor/os-still`). Linux 는 RAW 안의 카메라 미리보기만 연다.
운영체제가 열지 못하는 HEIC · AVIF(0031) · JPEG XL 과 OpenEXR(0049)은 사용자가 따로 받은 FFmpeg 가 연다. FFmpeg 는 싣지 않는다.

## 남은 원본 이름 — 실행 파일 문자열 검사(Windows x64)

`build.mjs` 의 표장 검사가 UTF-8 · UTF-16LE 두 가지로 센다. 남는 "artcraft" 는 고치지 않는 craft-libs 와 그 `crates/theme` 의 사본(`vendor/craft-theme`, 0014) 안에 있다:

| 문자열 | 출처 | 화면에 나오는가 |
|---|---|---|
| 기본 테마의 `"name": "ArtCraft"` · `craft.artcraft` · 파일 키 · 그 id 를 비교하는 기계어 | `vendor/craft-theme` | 아니오 — 0003 이 테마 고르는 화면을 밝게 · 어둡게 · 시스템 셋으로 바꿨다 |
| `artcraft-launcher` · `getartcraft.com/launcher-catalog.toml` · `getartcraft.com/apps/` · `ARTCRAFT_LAUNCHER_PRETEND_VERSION` | `crates/update` | 아니오 — 업데이터를 끈 판에서는 불리지 않는다(0005) |
| 맨 상수 "ArtCraft"(폴더 · 개발사 이름) | craft-libs, `apps/pdfcraft/src/profile_root.rs` | 아니오 — 폴더 이름 비교에만 쓴다 |

정보 창의 "Based on PdfCraft" 와 기여자 목록은 일부러 남긴 출처 표기다.
