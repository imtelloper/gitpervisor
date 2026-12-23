# Pdfvisor — 출처 기록

Pdfvisor 는 오픈소스 PdfCraft 의 **데스크톱 앱(`apps/pdfcraft`)** 을 고쳐 빌드한 것이다. 실행 파일 `pdfvisor[.exe]` 로 Gitpervisor
설치 파일에 함께 실린다(Tauri externalBin, `src-tauri/binaries/pdfvisor-<타깃 트리플>[.exe]`). Gitpervisor 는 그것을
`PDFCRAFT_CONFIG_DIR=<Gitpervisor 데이터>/pdfvisor` 와 함께, 인자 없이 또는 `-- <파일>` 로 띄운다(`src-tauri/src/commands/pdfvisor.rs`).

빌드는 `build.mjs` 가 재현하고(공용 부분은 `../native-editor-build.mjs`), 라이선스 검토는 `LICENSES.md`, 설치본에 싣는 고지 전문은
`PDFVISOR-NOTICES.txt`(build.mjs 가 만든다)에 있다.

- 라이선스 선택: PdfCraft 는 `MIT OR Apache-2.0` 이고 우리는 **MIT** 를 고른다. 업스트림 `LICENSE-MIT` · `LICENSE-APACHE` · `NOTICE` ·
  `ATTRIBUTION.md` 는 원문 그대로 고지 파일에 싣는다.
- 이름 · 로고는 오픈소스가 아니다(업스트림 `docs/brand/LICENSE-brand.txt`). 정보 창에 "Based on PdfCraft" 라고 글로만 적는다.

## 업스트림 저장소와 고정 커밋

| 저장소 | 커밋 | 쓰는 방식 |
|---|---|---|
| https://github.com/storytold/pdfcraft | `1955e5635f37405e001a086eb00f06762d3296a7` (태그 v0.23.2) | 소스를 받아 `patches/` 를 차례로 건 뒤 `-p pdfcraft` 만 빌드한다 |
| https://github.com/storytold/craft-libs | `9888a585552d872ec94734daf064f96a0a25c41e` | cargo git 의존성. 고치지 않는다. `crates/image-codecs` 하나만 0007 이 `vendor/` 에 사본을 두고 모듈을 뺀다 |
| https://github.com/storytold/craft-i18n | `866aff71dd63d8369eb100b9c432b5af1400c22a` (업스트림 `craft-i18n.rev`) | `locales/ko` 의 두 파일만 0009 가 `i18n/` 에 옮기고 빠진 번역을 채웠다. 빌드 때 받지 않는다 |
| https://github.com/storytold/craft-fonts | — | **쓰지 않는다**(`CRAFT_FONTS_DIR` 을 없는 경로로 덮는다). 한글 등은 시스템 글꼴로 그리고, PDF 에 쓸 때도 그 글꼴에서 쓴 글자만 넣는다(0010) |

## 패치

`patches/*.patch` 를 번호순으로 `git apply` 한다. 무엇을 왜 고쳤는지는 각 패치 머리에 영어로 적었고, 고친 파일 목록은 고지 파일 앞쪽에 있다.

| 패치 | 내용 |
|---|---|
| 0001 | v0.23.2 뒤 업스트림에 들어간 수정 22개 — 가림 처리(redact)에서 원본이 남던 것들과 RUSTSEC-2026-0650 |
| 0002 | 저장 안 한 작업이 사라지던 두 경우(업스트림 #3276 · #3918). 입력 중인 댓글이 있으면 닫기 › 저장이 파일만 저장하고 탭은 남긴다 |
| 0003 | 업스트림 표장 · Discord · 웹사이트 링크 제거 |
| 0004 | 이름 · 아이콘 · 데이터 폴더. 화면 문장의 "PdfCraft" 는 원문을 두고 그릴 때 바꾼다(원문이 번역 열쇠다) |
| 0005 | 업데이터 끄기 — 새 판은 Gitpervisor 설치 파일이 가져온다 |
| 0006 | Gitpervisor 데이터 폴더 하나당 창 하나. 두 번째 실행은 파일을 떠 있는 창에 넘긴다(macOS 는 업스트림도 넘기지 않는다) |
| 0007 | OpenEXR · JPEG XL · PRC 3D 제거 |
| 0008 | JetBrains Mono · Dancing Script 글꼴 제거. 입력한 서명은 기울인 Inter 로 그린다 |
| 0009 | 다른 제품 이름이 든 문구, OCR 모델이 없을 때의 안내, 한국어 카탈로그(공용 화면 부품 문구 389개를 새로 채웠다), 이름을 따로 주지 않은 명령 버튼도 번역된 이름을 보이게 |
| 0010 | 한글을 PDF 에 쓴다(업스트림 #8775) — 컴퓨터에 깔린 한국어 글꼴에서 쓴 글자만 문서에 넣는다. 글꼴을 싣지 않고 새 의존성도 없다 |

## 알려진 한계

- **한글 쓰기(0010)가 되는 자리**: 글 추가 · 텍스트 상자 · 양식 칸 · 단추 글자 · 머리글과 바닥글 · 워터마크 · Fill & Sign 의 글과 날짜 · 전자 서명 표시.
  - 안 되는 자리(거절하거나 `?` 로 표시하고 알린다): 타자로 만드는 필기체 서명, 가리기 위 글자, 선 설명 · 측정값, 스탬프의 By 줄, 글에서 새 PDF 만들기,
    XFA 양식, 페이지에 원래 있던 글 고치기.
  - 넣어도 되는 한국어 글꼴이 컴퓨터에 있어야 한다. Windows 는 맑은 고딕을 쓰고, 없으면 나눔고딕 · Noto Sans KR 등을 찾는다. 없으면 설치하라고 안내하며,
    설치한 뒤 앱을 다시 켜야 한다. 가변 글꼴은 쓰지 않는다.
  - 늘 보통 굵기로 쓴다(굵게 · 기울임이 먹지 않는다). 옛한글 · 자모로 풀린 한글(macOS 파일 이름을 붙여 넣은 글) · 이모지는 거절한다.
- 텍스트 인식(OCR)은 모델을 싣지 않아 Tesseract 를 따로 깔아야 쓴다(모델은 CC BY-SA-4.0).
- 숨긴 레이어의 글은 가림 검색이 찾지 못한다(업스트림 PR #3667, 아직 병합 전).
- 저장 중에 강제로 끄면 같은 폴더에 `.craft_tmp` 파일이 남을 수 있다.

## 업스트림 판 올리기

1. 작업 사본(`<작업 폴더>/pdfcraft`)에서 새 태그를 받아 브랜치를 만들고 패치를 번호순으로 `git apply --3way` 한다. 한 패치에 커밋 하나.
   0001 은 새 판에 이미 들어간 것이 대부분이라 먼저 줄인다.
2. 0007 의 `vendor/craft-image-codecs` 는 새 craft-libs rev 의 `crates/image-codecs` 에서 다시 만든다 — 뺄 모듈은 패치 머리에 있다.
3. 0009 의 `i18n/locales/ko` 는 새 `craft-i18n.rev` 의 두 파일에서 다시 만들고, 우리가 채운 번역(업스트림에 없는 열쇠)을 옮긴다.
4. `cargo test -p pdfcraft -p pdfcraft-ui-egui -p pdfcraft-engine -p pdfcraft-redact -p pdfcraft-fonts -p pdfcraft-sign` 이 초록인지 본다.
5. 커밋마다 `git show --binary --format=%B` 로 `patches/000N-*.patch` 를 다시 뽑고, `build.mjs` 의 `sha` · `version` 을 고친 뒤 빌드한다.
   `patches/.gitattributes` 의 `*.patch -text` 는 지우지 않는다(업스트림 바이트를 그대로 담는다).
6. 표장 검사가 모르는 "artcraft" 를 내놓으면 출처를 확인하고 `knownMarks` 와 `LICENSES.md` 「남은 원본 이름」을 함께 고친다.
