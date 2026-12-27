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
| https://github.com/storytold/craft-libs | `9888a585552d872ec94734daf064f96a0a25c41e` | cargo git 의존성. 고치지 않는다. 넷만 `vendor/` 에 사본을 둔다 — `crates/image-codecs`(0007 이 모듈을 뺀다) · `crates/theme`(0014 가 테마 둘을 뺀다) · `crates/pages`(0018 이 사본을 두고 0019 · 0022 가 고친다) · `crates/review`(0032 가 사본을 두고 0033 이 고친다) |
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
| 0011 | 텍스트 인식(OCR)의 "내장" 엔진 자리에 운영체제의 글자 인식을 쓴다 — Windows 는 Windows.Media.Ocr, macOS 13 이상은 Vision(`crates/ocr/src/system.rs`). 모델은 계속 싣지 않는다. 엔진 이름 "ocrs" 는 그대로라 저장된 설정 · 자동화 도구가 통한다. Linux 는 전과 같이 Tesseract(이제 언어를 골라 넘긴다). 새 의존성은 `objc2-vision` 하나(macOS) |
| 0012 | 한국어 글꼴이 깔린 PC 에서 깨지던 날짜 이름 시험 3건을 고친다. 시험 파일 하나뿐이고 제품 코드는 그대로다 |
| 0013 | HEIC · AVIF · 카메라 RAW 사진을 운영체제의 디코더로 열어 PDF 에 넣는다(그림→PDF · 합치기 · 쪽 삽입 · 도장 · 워터마크 · 그림 칸 · 서명). 새 크레이트는 `vendor/os-still` 하나이고 디코더를 싣지 않는다. 새 화면 문구 9개 |
| 0014 | 내장 색 테마 `adwaita` · `breeze` 를 뺀다(`vendor/craft-theme`). 화면에서 고를 수 없던 데이터라 보이는 것은 달라지지 않는다 |
| 0015 | 쪽 크기가 섞인 PDF 에서 한 쪽 보기 · 두 쪽 보기로 쪽을 넘기면 화면이 비거나 쪽이 잘려 보이던 것을 고친다. 원인은 craft-pages(쪽을 넘길 때 앞 쪽의 가로 위치를 그대로 쓴다)이고, 처음에는 `crates/ui-egui` 가 그리기 직전에 쪽의 가로 자리를 잡았다. 0019 가 사본에서 뿌리를 고치며 그 코드를 걷어 냈고 시험만 남았다 |
| 0016 | 자동화 통로의 `ui.screenshot` 이 창이 가만히 있으면 60초를 기다리다 실패하던 것을 고친다. 사용자 화면은 달라지지 않는다 |
| 0017 | 0015 를 잇는다. 쪽 크기가 섞인 PDF 의 한 쪽 보기에서 옆 패널을 열거나 창 너비를 바꿀 때, 전체 화면에 들어가고 나올 때 쪽이 가운데에서 벗어나거나 잘리던 것을 고치고, 되돌리기 · 저장 뒤에 쪽이 옆으로 튀지 않게 한다. 제품 코드는 0019 가 걷어 냈고 시험만 남았다 |
| 0018 | `craft-pages`(쪽 보기)를 `vendor/craft-pages` 사본으로 둔다. 동작은 달라지지 않는다 |
| 0019 | 쪽 크기가 섞인 PDF 의 한 쪽 보기 · 두 쪽 보기에서 스크롤 폭을 문서의 가장 넓은 쪽이 아니라 보이는 쪽으로 잡는다. 빈 화면, 필요 없는 스크롤 막대, 막대 끌기가 멈추는 것, 전체 화면 첫 프레임의 어긋난 쪽을 고치고, 나란히 비교의 두 반쪽이 같은 쪽의 같은 자리에 서게 한다 |
| 0020 | 자동화 통로의 `ui.screenshot` 이 `path`(절대 경로, `.png`)를 받아 파일로 쓴다. 응답 상한 8 MiB 를 넘는 그림은 `path` 나 `region` 을 쓰라는 오류로 답한다 |
| 0021 | 온전하지 않게 열린 사진을 까닭별로 알린다. 새 `vendor/os-still` 사본으로 Windows 에서도 투명한 HEIC · AVIF 가 투명하게 들어가고, 시스템이 투명을 주지 않았거나 RAW 파일의 뒤가 잘렸으면 카메라 미리보기와 같은 알림을 띄운다(자동화 `doc_create` 는 `transparency_lost` · `files_cut_short`). 서명 그림의 파일 목록에 RAW 를 더하고(시스템이 여는 사진만 128 MiB 까지), 이름만 `.jpg` 인 HEIC 도 창을 멈추지 않고 연다. 새 화면 문구 2개 |
| 0022 | 0019 를 잇는다. 쪽이 아주 많은 PDF 를 두 쪽 보기 · 맞춤 배율로 볼 때 프레임이 쪽 수의 제곱으로 느려지던 것을 고친다(20,000쪽에서 390ms → 15ms) |
| 0023 | 0021 을 잇는다. 서명 그림으로 고른 카메라 사진이 저장 상한 4 MiB 에 걸려 거절되던 것을, 들 때까지 줄여서 쓰게 한다. 시스템이 여는 사진의 화소 상한을 약 6700만 화소(2^26) · 한 변 16384 로 따로 둔다 |
| 0024 | 가림 검색이 숨긴 레이어의 글도 찾아 표시하고, 숨긴 레이어에 몇 건이 있는지 알린다. 적용하면 내용 스트림에서 함께 지워진다 |
| 0025 | 한글에 굵게 · 기울임이 먹고, 자모로 풀린 한글(macOS 파일 이름 등)을 음절로 합쳐 쓴다 |
| 0026 | 가리기 위 글자 · 스탬프 By 줄 · 선 설명 · 측정값 · 타자로 만드는 필기체 서명 · 인쇄 표시의 파일 이름 · XFA 양식 · 글에서 만드는 새 PDF 에 한글을 쓴다. CP949 텍스트 파일도 읽는다 |
| 0027 | 페이지에 원래 있던 글을 한글로 고칠 수 있고, OCR "편집 가능한 텍스트" 출력에 한글이 나온다 |
| 0028 | 스캔 양식의 칸 이름을 운영체제 글자 인식으로 뒤에서 읽어 붙인다. 일본어 · 중국어 글자를 낱말로 합치고, 좌우로 나뉜 쪽의 줄을 잇는다 |
| 0029 | 저장이 끝나면 중단된 저장이 같은 폴더에 남긴 `.craft_tmp` 를 지운다(같은 파일 것, 24시간이 지났고 쓴 프로세스가 죽은 것만) |
| 0030 | 0028 의 시험 하나가 고친 것을 잡지 못하던 것을 바로잡고 clippy 지적을 정리한다. 동작은 그대로다 |
| 0031 | 0021 을 잇는다. 새 `vendor/os-still` 사본 — 시스템이 못 여는 HEIC · AVIF(확장 없음 · 일부 격자 AVIF · Linux)를 사용자가 받은 FFmpeg(8.0 이상)에 파일째 넘긴다. 경로는 Gitpervisor 가 환경변수 `PDFVISOR_FFMPEG` 로 주고, 다른 데서 찾지 않으며 싣지도 않는다. 겉이 보통 TIFF 인 RAW(EOS-1D · 1Ds, Phase One · Leaf, Kodak, 옛 Sony)와 Sigma X3F 를 알아보고, 잘린 RAW 를 더 많이 알린다 |
| 0032 | `craft-review`(댓글 · 서명 창)를 `vendor/craft-review` 사본으로 둔다. 동작은 달라지지 않는다 |
| 0033 | 서명 창의 이미지 탭이 HEIC · AVIF · 카메라 RAW 를 받는다. PNG 로 4 MiB 를 넘는 서명 사진이 다음 실행에서 사라지던 것과, 타자 서명 미리보기에서 한글 아래쪽이 잘리던 것을 고친다. 새 화면 문구 1개 |
| 0034 | 창 스레드에서 사진을 풀어 멈추던 세 자리(한 번에 256 MiB 넘게 고른 사진, 다시 켠 뒤 처음 쓰는 사진 도장, 확장자가 사진이 아니고 그림 목록이 앞 64 KiB 밖인 RAW)를 뒤 스레드로 옮긴다. 다시 고른 사진도 매번 알린다 |
| 0035 | 탐색기에서 복사한 그림 파일을 쪽에 붙이고(HEIC · AVIF · RAW 포함), PDF 만들기 › 클립보드는 파일마다 문서로 연다. XFA 그림 칸도 이 사진들을 받아 JPEG/PNG 로 담는다 |
| 0036 | 자동화의 모든 명령이 온전하지 않은 사진을 알려 준다(`camera_previews` · `files_cut_short` · `transparency_lost`) |
| 0037 | 두 쪽 보기를 크게 확대하고 쪽 번호로 가면 그 쪽이 창을 채운다 |
| 0038 | 0026 을 잇는다. `«` · `°` 옆에 줄 안 띄어쓰기(NBSP)가 붙은 서양 글(코드 페이지 1252 텍스트 파일)이 CP949 한글로 읽히던 것을 고친다 |
| 0039 | 공용 대화 상자와 드물게 쓰는 화면의 한국어 문구 660개를 더하고, 코드에서 번역을 거치지 않던 자리(글꼴 속성 · 양식 스크립트 알림 · 서명된 버전 탭 등)를 잇는다. 첫 화면을 그리기 전에 나오는 알림(그래픽 카드 없음, 지난 파일이 사라짐)이 늘 영어이던 것을 고친다. macOS 에서 이름이 `.tif` 인 RAW 가 보통 TIFF 로 열리던 것을 막는다(사진 다리 새 사본) |

`vendor/os-still` 은 `scripts/native-editor-shared/os-still` 의 사본이다 — 원본을 고치면 다시 복사해 패치를 다시 뽑는다.

## 알려진 한계

- **한글 쓰기(0010 · 0025 ~ 0027)가 되는 자리**: 글 추가 · 텍스트 상자 · 양식 칸 · 단추 글자 · 머리글과 바닥글 · 워터마크 · Fill & Sign 의 글과 날짜 · 전자 서명 표시 · 가리기 위 글자 · 선 설명 · 측정값 ·
  스탬프의 By 줄 · 타자로 만드는 필기체 서명 · 인쇄 표시의 파일 이름 · XFA 양식 · 글에서 만드는 새 PDF · 페이지에 원래 있던 글 고치기.
  - 넣어도 되는 한국어 글꼴이 컴퓨터에 있어야 한다. Windows 는 맑은 고딕을 쓰고, 없으면 나눔고딕 · Noto Sans KR 등을 찾는다. 없으면 설치하라고 안내하며,
    설치한 뒤 앱을 다시 켜야 한다. 가변 글꼴은 쓰지 않는다.
  - 옛한글 · 이모지는 거절한다.
- **텍스트 인식(OCR, 0011)**: 모델은 싣지 않는다(CC BY-SA-4.0). Windows · macOS 13 이상은 운영체제의 글자 인식을 쓰고, Linux 는 Tesseract 를 따로 깔아야 쓴다.
  문서 언어는 12개 중에서 고르며 기본값은 시스템 언어다. 언어 꾸러미가 없으면 어디서 까는지 안내한다(Windows 설정 › 시간 및 언어 › 언어 및 지역 › 그 언어의
  언어 옵션 › 광학 문자 인식). 큰 쪽은 엔진 상한에 맞춰 조각(겹침은 상한의 1/8)으로 나눠 읽고, 작은 글자는 두 배로 다시 읽는다.
  - 스캔 쪽의 양식 칸 이름은 OS 엔진으로 뒤에서 읽어 붙인다(0028). Windows 엔진은 짧은 한글 이름표("주소" · "소속" 등)를 자주 놓치거나 잘못 읽는다 — 못 읽은 칸은 Text1 같은 기본 이름이 된다.
  - Windows 한국어 엔진은 영어 I 와 l 을 자주 헷갈리고 € 를 £ 로 읽는다. 기울인 그림은 읽지만 일부를 잘못 읽는다.
  - 일본어 · 중국어는 붙어 있는 글자를 한 낱말로 합친다(0028. 합성 입력으로만 시험했고 실제 엔진으로는 확인하지 못했다).
  - 너비까지 나뉘는 쪽은 좌우 조각의 줄을 이어 붙인다(0028. 조각을 억지로 작게 해서 시험했고 옛 Windows 10 에서는 보지 못했다).
- **사진 열기(0013)**: Windows 는 Microsoft Store 의 이미지 확장(HEIF · HEVC · AV1 · Raw)이 있어야 하고, 열지 못하면 무엇을 설치할지 알린다. Linux 는 HEIC · AVIF 에 FFmpeg 8.0 이상이
  필요하고(Gitpervisor 에서 받는다), RAW 는 카메라가 파일에 넣어 둔 미리보기만 연다. 시스템이 못 여는 RAW 도 미리보기로 열고 알린다.
  - 투명한 HEIC · AVIF 는 투명하게 들어간다(0021). 운영체제가 투명을 주지 않으면 불투명하게 들어가고 그렇다고 알린다. 색만 180도 돌려 저장한 옛 인코더의
    파일은 투명이 어긋날 수 있고, 색에 투명을 미리 곱해 저장한 파일은 가장자리가 어둡게 나올 수 있다(견본으로 재지 않았다). 일부 격자 AVIF 는 Windows 가 열지 못해 FFmpeg 가 있어야 열린다.
  - 서명 그림에 쓰는 HEIC · AVIF · RAW 는 파일 128 MiB · 약 6700만 화소 · 한 변 16384 화소까지다(0023. PNG · JPEG 는 4 MiB · 약 3300만 화소 · 한 변 8192 그대로).
     macOS 에서는 서명에 쓰는 RAW 가 카메라 미리보기로 열릴 수 있다(코드로만
    판단, 알림은 뜬다).
  - 뒤가 잘린 것을 알아보지 못하는 RAW 가 남는다. 옛 Hasselblad 3FR 과 Kodak EasyShare 의 KDC 는 알림 없이 열리고, Canon EOS-1D · 1Ds 의 TIF 와 라즈베리파이 카메라의 `.raw` 는 미리보기로 열렸다는
    알림만 뜬다(실물을 90% 로 잘라 확인. 3FR 은 앞 단계의 확인). 천 바이트쯤만 잘린 파일도 놓칠 수 있다. 잘린 RAW 가 카메라 미리보기로 열리거나 사진 뒤의 정보만 잘렸으면, 그림이 멀쩡해 보여도 알림이 뜬다.
  - 열리지 않는 RAW 가 남는다: Minolta RD-175 의 MDC, 머리 정보가 없는 액션캠 RAW, 미리보기가 없는 GoPro HERO10 의 GPR, Windows 가 풀지 못하는 옛 Sigma X3F(SD9 · SD10).
  - 앱 안 자동화 호출은 창 스레드에서 사진을 풀어 잠깐 멈출 수 있다.
- **두 쪽 보기를 크게 확대했을 때**: 표지나 홀수 마지막 쪽처럼 혼자 서는 쪽에서는 가로 스크롤 폭이 그 한 쪽으로 줄어든다(0019).
- 저장 중에 강제로 끄면 같은 폴더에 `.craft_tmp` 파일이 남을 수 있다. 24시간이 지난 뒤 같은 파일을 다시 저장하면 지운다(0029).
- 페이지에 원래 있던 글을 고칠 때 넣는 한글은 글꼴이 아니라 글자 윤곽(Type 3)으로 들어가고, 필기체 서명의 한글은 그림이라 글자로 뽑히지 않는다.
- 찾아 바꾸기는 문단의 글꼴이 그리지 못하는 글자가 든 바꾸기를 여전히 건너뛴다.
- 한글이 든 XFA 양식은 쪽마다 글꼴 조각을 따로 넣어 파일이 조금 커진다.
- OCR "편집 가능한 텍스트"는 낱말 상자 높이로 글자 크기를 정해 짧은 낱말이 납작해 보일 수 있다(업스트림 동작).
- 표의 이름표 칸에 빈 자리가 넓으면(약 40pt 이상) 그 자리에도 양식 칸이 하나 더 생긴다(업스트림 규칙).
- 파일로 복사한 그림의 Ctrl+V(Windows)는 화면을 그리는 순간에 키가 눌려 있어야 알아본다. 화면이 밀린 동안 아주 짧게 누르면 놓칠 수 있고, 그때는 메뉴의 붙여넣기를 쓴다. 클립보드에 그림 픽셀이 함께 있으면 파일 대신 그 픽셀을 붙인다.
- HDR HEIC · AVIF 는 FFmpeg 길로 열지 않는다. FFmpeg 는 RAW 를 여는 데 쓰지 않는다.

## 확인한 것과 못 본 것(0011)

- 확인: 한국어 인식 꾸러미가 있는 Windows 에서 한글 · 영어 그림을 PDF 로 만들어 인식하고 pdf.js 로 뽑아 글자가 제자리인 것을 봤다. 기울인 그림(5° · −8°)과
  9900×6400 도 된다. 인식 시험은 인식 언어가 없는 PC 에서는 건너뛴다.
- 못 본 것: macOS 에서 한글 그림의 인식(2026-12-27 CI 의 macOS 26 에서 한국어를 읽을 수 있다고 답하는 것과, 영어 단어가 제자리로 돌아오는 것까지 봤다), Windows 10 · Server, 다른 언어 꾸러미가 깔린 PC, 한국어 화면의
  대화상자, Windows 설정 안내 문구의 메뉴 이름을 실제 설정 화면과 대조하는 것, 릴리스 실행 파일로 인식하는 것.

## 확인한 것과 못 본 것(0013 · 0014)

- 확인(0013): Windows 실제 디코더로 HEIC · AVIF · DNG 견본을 PDF 로 만들어 MuPDF 와 pdf.js 로 쪽 크기 · 방향 · 색을 봤다. 자르거나 바이트를 바꾼 입력
  300개에서 패닉 · 멈춤이 없었다. `pdfcraft-create` 는 Linux · macOS 대상으로 컴파일만 확인했다. 2026-12-24 에 릴리스 실행 파일의 창에서 Canon CR3 ·
  iPhone 세로 HEIC · 10비트 AVIF · Nikon Z 9 NEF 로 PDF 를 만들어 네 쪽의 방향 · 색을 눈으로 봤다(Z 9 는 카메라 미리보기로 열린다).
- 못 본 것(0013): macOS · Linux 실제 동작, 그 두 대상의 engine · ui-egui 컴파일, 이미지 확장이 없는 Windows 의 안내 문구.
- 확인(0014): 남은 테마 8개의 값이 업스트림 시험 기록과 같다. 디버그 실행 파일에 두 테마의 이름 · id · 색값이 없고, 설정에 두 이름이 남아 있어도 기본
  테마로 열린다.
- 못 본 것(0014): macOS · Linux 빌드, 환경설정 화면의 눈 확인.

## 확인한 것과 못 본 것(0015 ~ 0017)

- 확인(0015): Windows 디버그 실행 파일로 크기가 다른 사진 4쪽 · 합성 5쪽 · 크기가 같은 4쪽 PDF 를 배치 네 가지 × 맞춤 · 100% · 200% 로 넘기며 고치기 전과 쪽
  위치를 견줬다. 크기가 같은 PDF 와 연속 보기는 전과 똑같다. 명령 · 키 · 휠 · 스크롤 막대 · 쪽 번호 · 전체 화면으로 넘기는 길과 포인터 확대도 봤다.
- 확인(0017): Windows 디버그 실행 파일의 한 페이지 맞춤에서 옆 패널 둘을 여닫거나 전체 화면에 들어갔다 나와도, 100% 에서 오른쪽 패널을 여닫아도 쪽이 가운데에
  있다. 크기가 같은 PDF 와 연속 보기의 쪽 위치는 0015 를 넣기 전과 같다. 되돌리기 · 저장 뒤의 자리는 통합 시험으로만 봤다.
- 확인(0016): 다른 연결 없이 가만히 둔 창에서 0.6초쯤에 끝난다(고치기 전에는 60초 뒤 실패).
- 못 본 것: macOS · Linux.

## 확인한 것과 못 본 것(0018 ~ 0023)

- 쪽 보기: Windows 디버그 실행 파일로 PDF 3개 × 배치 네 가지 × 배율 네 가지, 368곳의 쪽 위치를 0019 앞 코드와 견줬다. 빈 화면이던 14곳만 달라졌고(나머지는
  1px 이내), 크기가 같은 PDF 와 연속 보기는 똑같다. 스크롤 막대 끌기 · 포인터 확대 · 옆 패널 · 전체 화면 · 나란히 비교도 앱에서 봤다. 되돌리기 · 저장 뒤의
  자리는 통합 시험으로만 봤다.
- 사진: 공개 RAW 59개와 HEIC · AVIF 18개를 Windows 11 의 디코더로 열었다. 온전하게 열린 63장에서 알림이 한 번도 뜨지 않았고, 열린 RAW 48장은 모두 서명
  그림이 됐다. RAW 를 60% 와 97% 에서 끊은 96개 중 66개에 잘렸다는 알림이 붙었다. 앱 화면으로는 투명 AVIF · 투명을 못 받은 합성 AVIF · 끊은 Sony ARW 의
  알림, 이름만 `.jpg` 인 HEIC 합치기, 스캔 탭에 넣은 ARW 를 봤다.
- 0023 까지 넣은 Windows 릴리스 실행 파일(2026-12-25)에서 섞인 크기의 쪽 이동, 두 쪽 보기 100%, 투명 AVIF 와 투명을 못 읽은 AVIF 의 한국어 알림을 봤다.
- 못 본 것: macOS · Linux 실제 동작(`pdfcraft-create` 만 0021 까지 타입 검사했다), Windows 10 · Server, 투명 HEIC 를 앱에서 연 화면, 서명 스캔 탭의 알림
  화면(시험으로만 확인), Sign as › Choose image… 로 RAW 를 고르는 화면(함수로만 확인).

## 확인한 것과 못 본 것(0024 ~ 0030)

- 확인: Windows 디버그 실행 파일(한국어 화면)에서 숨긴 레이어 가림 검색 · 적용, 스탬프 · 서명 · 측정값 · 굵고 기운 텍스트 상자 · 가리기 글자 · 글에서 PDF · 고친 문단 · OCR 편집 가능 출력, 글자 뽑기는 pdf.js · MuPDF.
- 못 본 것: macOS · Linux 실제 동작, 옛 Windows 10, 일본어 · 중국어 실제 엔진, 릴리스 실행 파일, 사람이 창에서 문단을 눌러 한글로 고치는 것(UI 시험만).

## 확인한 것과 못 본 것(0031 ~ 0039)

- 0039 까지 넣은 Windows 릴리스 실행 파일(2026-12-26)에서 투명한 PNG · AVIF, 투명을 못 읽은 AVIF 의 한국어 알림, 섞인 크기의 쪽 이동, 두 쪽 보기 100% 를 봤다. 그래픽 카드가 없는 Windows 10(22H2 가상 컴퓨터)에서는 사진 하나로 PDF 를 만드는 것과 느릴 수 있다는 한국어 알림을 봤다. 아래 나머지는 디버그 실행 파일과 시험으로 본 것이다.
- 확인: 서명 창 이미지 탭(RAW · 투명 AVIF)과 한글 타자 서명, 시스템 디코더를 끄고 FFmpeg 로만 연 HEIC · P3 AVIF, 두 쪽 보기 200% 번호 이동, 공개 RAW 37개에서 온전한 파일을 잘렸다고 한 것 0, CP949 한국어 · 코드 페이지 1252 프랑스어 텍스트 파일 열기. platform · fonts · ocr · os-still · create · edit · annot · redact · xfa 는 Linux(x86_64) · macOS(ARM64) 타입 검사 통과.
- 못 본 것: 실제 클립보드 파일 붙여넣기(메뉴 · Ctrl+V), XFA 그림 칸 화면, 사진 도장을 다시 켠 뒤 쓰는 화면, macOS · Linux 에서 사람이 쓰는 것(CI 는 사진으로 PDF 를 만들어 여는 데까지 보고, macOS 에서는 HEIC · 투명 AVIF · DNG 시험도 돌린다).

## 시험이 실패하는 자리(0010 이후)

- `crates/engine/tests/form_date_language.rs` 의 3건은 한국어 글꼴이 깔린 PC 에서 실패했다. 0012 로 고쳤다.
- ui-egui 통합 시험 `stamps::first_custom_stamp_uses_the_current_language_then_keeps_the_saved_category` 1건은 루마니아어 카탈로그가 없는 환경에서 실패한다
  (글꼴과 무관. 업스트림 시험에 카탈로그가 없을 때 건너뛰기가 빠져 있다).
- ui-egui `redact::delivered_redactions_save_in_place` 는 전체를 함께 돌릴 때 가끔 실패한다. 혼자 돌리면 통과한다.
- ui-egui 단위 시험(`--lib`) `launch_layout_failed_or_cancelled_opens_do_not_target_existing_documents` 는 한국어 Windows 에서 늘 실패한다(운영체제의 한국어
  오류 문구를 그릴 글꼴이 시험에 없다. 0014 까지의 코드에서도 같다). `non_active_comparison_document_completes_native_script` 는 PC 가 바쁠 때 가끔 실패한다.
- ui-egui 통합 시험 `open_action::a_file_named_with_open_parameters_opens_at_their_destination` 은 한국어 Windows 에서 통과와 실패를 오간다(081968a2a 에서도 12번 중 6번). 시험 환경에 한글 글꼴이 없는데 운영체제의 한국어 오류 문구를 그리다 멈춘다 — `launch_layout_…` 과 같은 까닭이다.
- ui-egui 의 `print::` 시험 3건은 한국어 Windows 에서 실패한다(같은 까닭 — 운영체제가 준 한글을 그릴 글꼴이 시험에 없다). `viewer::a_snapshot_area_prints_alone_or_saves_as_an_image` 도
  인쇄 창에 프린터의 한국어 상태가 나오면 실패한다.
- 스레드 수를 줄여(`RUST_TEST_THREADS=8`) 돌린다. 기본값으로 함께 돌리면 PC 가 바쁠 때 `viewer::the_picture_menu_opens_link_properties_and_recognize_text_for_the_picture` ·
  `viewer::optimizer_audits_space_usage` · `commands::a_tool_chosen_with_an_already_open_file_focuses_its_tab_and_still_runs` ·
  `editing::quitting_with_unsaved_changes_still_remembers_every_file` · `redact::reverting_after_apply_redactions_saves_in_place_again` ·
  `text_select::a_markup_drag_right_after_a_double_click_marks_what_it_drags_over` 가 가끔 실패했고, 8스레드에서는 나타나지 않았다.

## 업스트림 판 올리기

1. 작업 사본(`<작업 폴더>/pdfcraft`)에서 새 태그를 받아 브랜치를 만들고 패치를 번호순으로 `git apply --3way` 한다. 한 패치에 커밋 하나.
   0001 은 새 판에 이미 들어간 것이 대부분이라 먼저 줄인다.
2. 0007 의 `vendor/craft-image-codecs` 는 새 craft-libs rev 의 `crates/image-codecs` 에서 다시 만든다 — 뺄 모듈은 패치 머리에 있다.
   0014 의 `vendor/craft-theme` 도 새 rev 의 `crates/theme` 에서 다시 만든다 — 테마 JSON 둘(adwaita · breeze), `builtins.rs` 의 그 두 줄과 개수, 시험 ·
   README · bin 을 뺀다. 새 rev 에 `licenses/solarized` 가 있으면 그것을 쓴다.
   0018 의 `vendor/craft-pages` 도 새 rev 의 `crates/pages` 에서 다시 만들고(Cargo.toml 의 작업공간 값을 풀어 적는다) 0019 · 0022 를 다시 건다. 업스트림이
   스크롤 폭을 보이는 쪽으로 잡게 되면 0018 · 0019 · 0022 의 제품 코드를 빼고 시험은 남긴다. 사본의 시험은 이 작업공간에서 컴파일되지 않으므로, 같은
   `[patch]` 표와 Cargo.lock 을 가진 별도 작업공간에 사본을 두고 `cargo test -p craft-pages --features suite` 로 돌린다(221건).
   0032 의 `vendor/craft-review` 도 새 rev 의 `crates/review` 에서 다시 만들고(Cargo.toml 의 작업공간 값을 풀어 적는다) 0033 을 다시 건다.
3. 0009 의 `i18n/locales/ko` 는 새 `craft-i18n.rev` 의 두 파일에서 다시 만들고, 우리가 채운 번역(업스트림에 없는 열쇠)을 옮긴다.
4. `cargo test -p pdfcraft -p pdfcraft-ui-egui -p pdfcraft-engine -p pdfcraft-redact -p pdfcraft-fonts -p pdfcraft-sign` 이 초록인지 본다.
   운영체제 디코더가 필요한 시험(0013)은 기본으로 무시되므로 `cargo test -p pdfcraft-create -p pdfcraft-automation -- --ignored` 로 따로 돌린다.
5. 커밋마다 `patches/000N-*.patch` 를 다시 뽑고(커밋 본문에서 끝의 Co-Authored-By 줄을 뺀 것 + 빈 줄 + `git diff --binary <커밋>^ <커밋>`), `build.mjs` 의 `sha` · `version` 을 고친 뒤 빌드한다.
   `patches/.gitattributes` 의 `*.patch -text` 는 지우지 않는다(업스트림 바이트를 그대로 담는다).
6. 표장 검사가 모르는 "artcraft" 를 내놓으면 출처를 확인하고 `knownMarks` 와 `LICENSES.md` 「남은 원본 이름」을 함께 고친다.
