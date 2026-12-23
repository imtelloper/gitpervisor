# Wordvisor — 출처 기록

Wordvisor 는 오픈소스 WordCraft 의 **웹 판(`apps/wordcraft-web`)** 을 고쳐 WASM 으로 빌드한 것이다. 우리 창의 페이지(`src-tauri/office-page/`)가
호스트이고, 계약과 규칙은 `../README.md` 에 있다. 빌드는 `../build.mjs` 가 재현한다.

- 라이선스 선택: WordCraft 는 `MIT OR Apache-2.0` 이고 우리는 **MIT** 를 고른다.
- 화면에 보이는 이름과 저장한 .docx 의 `docProps/app.xml` 은 Wordvisor 다. 호스트 메시지(`wordcraft:*`) · 저장소 키 · HTML/RTF/ODF 파일의 generator 이름은 호환을 위해 그대로 둔다.
  소스의 문자열은 번역 카탈로그의 열쇠라 원래 이름을 유지하고, 꺼낼 때 `i18n::named` 가 이름을 바꾼다.

## 업스트림 저장소와 고정 커밋

| 저장소 | 커밋 | 쓰는 방식 |
|---|---|---|
| https://github.com/storytold/wordcraft | `261c6192c03d90fe6de6ca2ccd4beae37f865159` (v0.21.0) | 소스를 받아 `patches/` 를 차례로 건 뒤 `-p wordcraft-web` 만 빌드한다 |
| https://github.com/storytold/craft-libs | `21804e1e7e523b7d17d6ad6b80d401eee3e14320` | 문서 읽기 · 쓰기가 여기 있다. build.mjs 가 작업 폴더의 `craft-libs-wordvisor` 로 받아 `patches-craft-libs/` 를 걸고, `patches/0008` 이 그래프의 craft-libs 크레이트 96개를 모두 그 사본으로 돌린다(`Cargo.toml [patch]`). 파일 둘은 WordCraft 쪽으로 옮겨 왔다: 우산 크레이트 `crates/craft`(쓰는 피처만)와 `crates/latex/src/export.rs`(머리 주석 한 줄을 뺐다) |
| https://github.com/storytold/egui | `c4550042e06a4bb43b2c453464b21e247e295dff` | cargo git 의존성(egui 포크, `[patch]`). 고치지 않는다. `epaint_default_fonts` 만 우리 것(`crates/epaint-default-fonts`)으로 바꾼다 |
| https://github.com/storytold/craft-i18n | `02f5956811881daad9ea25c87501671b1e140a97` | 한국어 카탈로그(`locales/ko/{common,wordcraft}.tsv`)와 `config.mjs` 의 `languageData` 여섯 파일만 넣는다. 우리가 더한 번역은 `i18n/ko.tsv` |
| https://github.com/storytold/craft-fonts | — | **쓰지 않는다**(`CRAFT_FONTS_DIR` 을 없는 경로로 덮는다) |

## 패치

번호순으로 `git apply` 한다. 다 걸면 WordCraft 트리는 `343aca4a891bfef83880feafcfa32205aefe14f3`, craft-libs 트리는 `ea30b4d324860e23cb4e972b86883cbaf36f1d35` 가 된다(build.mjs 가 대조한다).
0002~0004 는 함께, 0008 이후와 `patches-craft-libs/` 도 함께 걸어야 컴파일된다. 머리 주석에 영어로 무엇 · 왜를 적었다.

| 패치 | 고친 곳 | 내용 |
|---|---|---|
| `0001-brand.patch` | `crates/ui-egui/src/{i18n,credits,backstage,chrome/title_bar,options,…}.rs`, `crates/ui-egui/build.rs`, `crates/formats/src/latex_export.rs`(새), `crates/engine/src/sample.rs`, `crates/pdf` | ArtCraft 이름 · 링크 · Discord · 기여자/모델 목록 제거, About 에 "Based on WordCraft, MIT OR Apache-2.0" + 저장소 주소 |
| `0002-small-web-build.patch` | `Cargo.toml`, `apps/wordcraft-web/Cargo.toml`, `crates/craft`(새), `crates/epaint-default-fonts`(새), `crates/geom/src/picture.rs`, `Cargo.lock` | wgpu → glow, egui 글꼴 제거, 그림 형식을 PNG · JPEG · GIF · BMP · TIFF · WebP 로 한정(OpenEXR · JPEG XL 제외) |
| `0003-system-fonts.patch` | `apps/wordcraft-web/src/{page(새),web}.rs`, `crates/fonts/src/fontdb/host.rs`(새) 외, `crates/ui-egui/src/{app/fonts,theme,widgets/font_box}.rs` | `gpvOffice`(언어 · 테마 · uiFonts)와 `queryLocalFonts()`. 문서가 쓰는 글꼴만 그때 읽고 다시 배치한다. 내장 문서 글꼴 제거. 새 문서는 이 컴퓨터에 있는 글꼴로 |
| `0004-host-keeps-the-files.patch` | `crates/ui-egui/src/host_page.rs`(새), `crates/ui-egui/src/{app/{commands,files},file_dialogs}.rs`, `crates/engine/src/session*`, `apps/wordcraft-web/src/host.rs` | 창 하나에 문서 하나, `saveAs` · `export`, `gpv:pick`, `gpv:unsaved`, 인쇄 대신 PDF, .txt 의 줄 끝 · BOM 보존 |
| `0005-no-dead-menus.patch` | `crates/ui-egui/src/{ribbon/*,options,keytips,chrome/*,backstage/pages}.rs` | 페이지에서 못 쓰는 것(네트워크 · 여러 창 · 경로가 드는 것 · 소리 내어 읽기)의 단추 · 옵션 · 명령 검색을 뺀다 |
| `0006-korean-text.patch` | `crates/layout/src/para/proof.rs` | 한글이 섞인 낱말("API로")에 맞춤법 밑줄을 긋지 않는다 |
| `0007-search-opens-on-click.patch` | `crates/ui-egui/src/chrome/search.rs` | 업스트림 결함: 명령 검색 칸의 글자 쪽을 누르면 결과 목록이 안 열렸다(돋보기를 눌러야 열렸다) |
| `0008-document-crates-from-our-copy.patch` | `Cargo.toml`, `Cargo.lock` | craft-libs 크레이트를 고친 사본에서 가져온다. 하나라도 git 쪽에 남으면 같은 형이 두 벌이 된다 |
| `0009-confirmed-saves-and-file-messages.patch` | `crates/ui-egui/src/{host_page,app/{commands,files}}.rs`, `crates/formats/src/txt/style.rs`(새), `apps/wordcraft-web/src/{host,web}.rs` | `gpv:saved` 를 기다린 뒤에 문서를 버린다, `gpv:replaced`, 못 연 파일을 페이지 알림 줄에 쉬운 말로, .md · .rtf · .odt · .html · .tex 의 첫 저장은 묻기, CP949 · UTF-16 글은 그 인코딩으로 되쓰기, 한글 조합 중 Ctrl+S, 시작 화면의 Ctrl+N |
| `0010-document-model-of-the-patched-readers.patch` | `crates/doc`, `crates/{render,pdf}`, `crates/engine/src/cmd/design.rs` | 앱의 문서 모델(craft-wordmodel 과 따로다 — 물체마다 JSON 으로 옮긴다)에 아래 패치들이 지키는 것을 실을 자리 |
| `0011-diagonal-cell-lines.patch` | `crates/layout/src/table.rs`, `crates/doc/src/props/table_props.rs` | 칸의 대각선을 화면과 PDF 에 그린다 |
| `0012-edits-drop-what-the-file-said.patch` | `crates/engine/src/cmd/{objects/{picture,specs,shape},shape_fill,table/layout}.rs` | 그림 · 도형 · 표의 한 면을 고치면 그 면의 원본 XML 을 버린다(아래 「방식」). 그림의 색 · 테두리 · 스타일 · 원래대로, 도형의 채우기 · 선 · 효과, 표의 "테두리 없음"(대각선) |
| `0013-areas-without-an-outline.patch` | `crates/doc/src/freeform.rs`, `crates/layout/src/display/objects.rs` | 채우기만 있는 길(`stroke="0"`)에 선을 긋지 않는다 — 대괄호 · 중괄호의 트인 쪽에 선이 생겼다 |
| `0014-the-page-takes-the-keyboard-back.patch` | `crates/ui-egui/src/app/{frame,input}.rs`, `app/input/tests.rs`(새), `canvas/balloons.rs`, `apps/wordcraft-web/src/host.rs` | 키보드의 주인은 본문이다(아래 「키보드」). 업스트림의 `refocus_after_chrome_click` 을 대신한다. 캔버스 → 숨은 입력 칸의 초점 이동을 창이 초점을 잃은 것으로 치지 않는다 |
| `0015-questions-about-the-pages-document.patch` | `crates/ui-egui/src/{host_page,dialogs/{host,prompts}}.rs` | 틀린 암호 뒤의 맞는 암호로 문서가 열린다(다시 띄운 물음의 뒤처리가 지워졌다 — 업스트림 결함). 암호 · 저장 물음을 취소하면 `gpv:replaced`. .doc 에서 빠진 것을 대화상자로 알린다 |
| `0016-pasting-in-the-browser.patch` | `apps/wordcraft-web/src/{clipboard,frame_order}.rs`(새), `apps/wordcraft-web/src/web.rs`, `crates/ui-egui/src/{system_clipboard,paste_picture}.rs`, `app/pictures.rs`, `keys/canvas.rs` | 업스트림 결함: 문서에 붙여넣기가 하나도 안 됐다(아래 「클립보드」) |
| `0017-keys-of-fields-notes-and-lists.patch` | `crates/ui-egui/src/app/command_board.rs`, `apps/wordcraft-web/src/host.rs`, `crates/{doc,engine}` | 글자 칸에서 누른 단축키가 본문에 듣지 않는다, F3 · Shift+F3 · Ctrl+G 가 다시 다음 찾기 · 대소문자 바꾸기다, 조합 중에 다른 곳을 누르면 글자가 친 자리에 남는다, 각주 · 미주에서 Esc 는 참조 자리로 돌아간다, 글자 칸의 오른쪽 단추 메뉴가 한국어다 |
| `0018-zoom-steps-and-search-as-you-type.patch` | `apps/wordcraft-web/src/{wheel_zoom(새),web}.rs`, `crates/ui-egui/src/panes/nav.rs` | Ctrl+휠 한 칸이 10%(10~500%)다 — 브라우저의 한 칸 100px 을 지수로 받아 2.7배씩 뛰었다. 터치패드의 벌리기는 그대로 매끄럽다. 탐색 창의 찾기는 칠 때마다 다음 자리로 밀려가지 않고, Enter · Shift+Enter 가 다음 · 이전으로 간다 |
| `0019-korean-lists-titles-and-dates.patch` | `crates/doc/src/numbering.rs`, `crates/engine/src/cmd/{insert/items,text/autoformat,citations/cross_refs}.rs`, `crates/ui-egui/src/{ribbon,dialogs}` | 가. · 가) · ① 번호 매기기와 1. 가. 1) 가) 다단계 목록("가. " 을 치면 목록이 된다), 한국어로 들어가는 차례 제목 · 캡션 이름(그림 · 표 · 수식) · "1/3페이지", 날짜 대화상자의 한국어 |
| `0020-typing-into-a-selected-shape.patch` | `crates/engine/src/cmd/{objects/shape,text/autoformat}.rs` | 도형을 넣고 바로 치면 도형이 지워졌다. 이제 도형 안에 들어간다(가운데, 어두운 채우기에는 흰 글자). 선은 글을 담지 못하므로 선 뒤에 들어간다 |

`patches-craft-libs/`(craft-libs 사본에 건다):

| 패치 | 고친 곳 | 내용 |
|---|---|---|
| `0001-drawings-keep-what-the-file-said.patch` | `crates/wordmodel/src/as_read.rs`(새), `crates/docx/src/{as_read(새),read/story/drawing,write/story/drawing}.rs` 외 | 도형의 `a:prstGeom` · 채우기 · 선 · 효과 · `wps:style` · `wps:bodyPr`, 그림의 색 바꾸기 · 테두리 · 부드러운 가장자리 · SVG 원본, 테마의 `a:fmtScheme` 을 지킨다 |
| `0002-tables-page-borders-and-fitted-text.patch` | `crates/docx/src/{read,write}/props.rs` 외 | 칸의 대각선, 칸 간격, 균등 분할(`w:fitText` · `w:tcFitText`), 쪽 테두리의 기준 · 그림자, 행 예외(`w:tblPrEx`)의 위아래 여백만 있을 때 좌우가 0 이 되던 것 |
| `0003-watermark-in-its-own-headers.patch` | `crates/docx/src/{read,write}` | 워터마크를 원래 있던 머리글에만 되쓴다 |
| `0004-fields-inside-field-codes.patch` | `crates/docx/src/field_code.rs`(새), `read/story/fields.rs` | 필드 코드 안의 필드(편지 병합의 IF)를 지킨다 |
| `0005-preset-shapes-drawn-as-they-are.patch` | `crates/docx/src/read/{freeform,shape_style}.rs` | 앱에 없는 도형(순서도 · 말풍선 · 갈매기 …)을 가장 비슷한 네모 대신 제 모양으로 그린다 |
| `0006-edits-drop-what-the-file-said.patch` | `crates/wordmodel/src/as_read.rs`, `crates/docx/src/{read,write}/story/drawing.rs` | `AsRead::forget`. 그림의 색 입히기 · 모양 · 윤곽선 · 효과를 따로 들고 있어 하나를 고쳐도 나머지는 남는다 |
| `0007-areas-without-an-outline.patch` | `crates/wordmodel/src/freeform.rs`, `crates/docx/src/{read/freeform,write/story/drawing}.rs` | 길마다 윤곽선이 있는지(`a:path stroke`)를 읽고 쓴다 |
| `0008-focus-comes-back-to-the-editor.patch` | `crates/ui-contract/src/runtime/focus.rs` | 업스트림 결함: 화면에 없는 동안 초점을 청한 편집기는 초점이 부품이 아니라 제 id 에 머물러, 단축키는 되는데 글자 입력이 영영 안 됐다(파일 화면 · 인쇄에서 Esc 로 나온 뒤) |
| `0009-the-document-takes-the-keyboard-back.patch` | `crates/ui-contract/src/runtime/focus/home.rs`(새), `runtime/{focus,focus/nav,keys,keys/route,overlay}.rs`, `crates/automation/src/control.rs` | 「키보드」의 규칙 자체(`focus::keyboard_belongs_to`). `ui.accessTree` 답에 위치 · 흐림 여부를 더했다(확인 스크립트가 쓴다) |
| `0010-clipboard-of-a-browser-and-keys-of-fields.patch` | `crates/platform/src/clipboard`, `crates/ui-contract/src/{runtime/{commands,focus/home},primitives/text_adapter}.rs`, `crates/ui-widgets/src/pickers/combo_box.rs`, `crates/font-manager/src/picker.rs` | 붙여넣기 이벤트의 내용을 앱의 클립보드에 놓는 길(`ClipboardHandle::offer_paste`), 본문에 듣는 명령의 목록(`AppCatalog::document_commands`), 화살표로 연 목록이 키보드도 받는 것(`ListKeys`) |
| `0011-hangul-and-clicks-in-text-fields.patch` | `crates/ui-contract/src/{primitives/text_adapter,contract/text,runtime/{ime,frame,env/root}}.rs`, `crates/ui-widgets/src/pickers/combo_box.rs`, `crates/text/src/ui/hyperlink.rs` | 글자 칸: 한글도 선택한 글을 바꿔 쓴다(Deckvisor 의 0002 와 같은 고침), 음절 바로 뒤의 Enter 를 버리지 않는다(`RootEnv::ime_keeps_its_keys`), 크기 칸을 누르면 옛 숫자가 선택된다. 링크 주소의 `https://` 뒤에 주소를 통째로 붙이면 앞의 것을 뗀다 |

방식은 하나다: 모델에 자리가 없는 부분은 **읽은 XML 을 그대로 들고 있다가, 모델이 그 부분에 대해 읽었을 때와 같은 것을 쓰려 하면 원본을 되쓴다**
(`craft_wordmodel::as_read`). 고친 부분만 모델에서 새로 쓴다. 모델이 달라지지 않는
편집(그림의 색 · 테두리는 그림 바이트에 구워 넣는다)은 명령이 그 면의 원본을 직접 버린다(`AsRead::forget`) — 안 버리면 옛 회색 · 윤곽선이 고친 그림을 덮는다. 다른 부품을 가리키는 것(관계 id)과 모르는 이름 공간은 들지 않는다.

업스트림 단위 테스트 가운데 없앤 단추나 원래 이름을 찾는 것은 고치지 않았다(예: `ribbon_view_tab_and_context_menu_rerun_without_closing`).
호스트 쪽 규칙은 `host_page` · `a_page_that_keeps_the_files_is_told_when_to_ask` 테스트가 본다.

## 키보드

규칙은 하나고 한 곳(craft-libs `runtime/focus/home.rs`)에 있다: **글자 칸 · 대화상자 · 열린 메뉴가 키보드를 쥐고 있지 않으면 본문(또는 고치는 중인
글상자)의 것이다.** 웹에서는 숨은 입력 칸에 초점이 있을 때만 글자와 한글 조합이 오므로, 아무도 쥐고 있지 않으면 친 글자가 말없이 사라진다.

- 앱은 패스마다 본문이 무엇인지만 말하고(`WordApp::page_owns_the_keyboard`), 프레임워크가 그 패스의 다른 초점 이동을 다 끝낸 뒤에 정한다. 넘겨줄 때 같은
  프레임에서 한 번 더 그려 입력기 출력(`PlatformOutput.ime`)까지 그 프레임에 나간다. 이미 두 번째 패스면 다음 프레임이다.
- 글자 칸은 Esc 를 누를 때까지 쥔다. 목록이 열린 칸(글꼴 이름)은 Esc 한 번에 목록이 닫히고 친 글자도 되돌린 뒤 본문으로 간다.
- Tab · F6 · Alt 로 걸어간 단추는 Esc 까지 쥔다 — 안 그러면 리본을 키보드로 쓸 수 없다. **마우스로 누른 것은 쥐지 않는다**: 서식 창의 그라데이션 표시를
  누른 뒤의 Enter · Delete 는 본문으로 간다.
- 파일 화면에는 본문이 없다. Esc 는 칸을 떠나고, 다음 Esc 가 파일 화면을 닫는다. 명령 검색은 업스트림대로 첫 Esc 가 친 글자를 지우고 다음 Esc 가 닫는다.
- 읽기 모드 · 몰입형 리더는 칠 수 없는 보기라 예외다.
- **글자 칸에서 누른 단축키는 그 칸의 것이다.** 본문을 고치거나 커서를 옮기는 명령(`acts_on_the_page`)의 단축키는 글자 칸이 키보드를 쥔 동안 아무 일도 하지 않는다 —
  메모의 Ctrl+Enter 는 메모만 올린다. 되돌릴 것이 없는 칸의 Ctrl+Z 도 본문으로 넘어가지 않는다. 저장 · 인쇄 · 보기 · 찾기는 어디서나 듣고(찾기 칸의 저장만 빼고 — 「알려진 한계」), 단추와 메뉴는 그대로 본문에 듣는다.
- 글꼴 이름 · 크기의 화살표를 누르면 목록과 함께 키보드도 그 칸으로 간다(글자는 선택된 채로). 고르거나 닫으면 본문으로 돌아온다.
- 조합 중에 마우스를 누르면 웹 셸이 먼저 입력 칸을 잠깐 비켜 조합을 끝낸다(`end_composition_before_a_press`, `compositionend` 가 온다). 브라우저에 맡기면 누름이 먼저 나가
  마지막 글자가 누른 자리에 들어간다. 앱은 한 프레임의 글자와 누름을 순서대로 보지 않으므로 둘이 섞이면 프레임을 나눈다(`frame_order.rs`).
- 캔버스와 숨은 입력 칸은 한 자리다(`apps/wordcraft-web/src/host.rs` 의 `keep_focus_inside`). 우리 페이지(`office-page/host.js`)는 캔버스가 초점을 받는 순간
  입력 칸으로 넘기는데, eframe 은 그 사이의 `blur` 에서 "창이 초점을 잃었다"고 앱에 알리고 앱은 누르고 있던 것을 버린다. 그러면 **메뉴는 열리는데
  굵게 · 저장 같은 보통 단추가 눌러도 아무 일도 하지 않는다**(2026-12-22 에 실제로 그랬다). eframe 을 쓰는 도구가 다 겪을 수 있다.

확인(2026-12-23, 최종 빌드, 헤드리스 Edge, 우리 페이지 그대로): 접근성 트리에서 보이는 단추 · 나눈 단추 · 콤보 · 메뉴를 다 찾아, 글에 커서를 두고 → 마우스로
누르고 → 열린 것을 Esc 로 닫고 → 두벌식처럼(키 229 + 조합 + 확정) "한"과 `q` 를 쳐서 본문에 들어왔는지 봤다. 리본 탭 전부(메뉴 항목까지) · 제목 줄 · 상태 표시줄 ·
눈금자 · 패널 11개 · 오른쪽 단추 메뉴 · 파일 화면 11쪽 · 보기 · 표/도형/그림/차트/SmartArt/수식 탭 · 좁은 창: **1,417번 모두 들어왔고 실패 0**(건너뛴 79개는 흐린 단추, 읽기 보기, "닫기"다).
글꼴 이름 · 글꼴 크기 · 찾기 · 명령 검색 · 메모 · 바꾸기 · 이동 · 책갈피 칸에서 본문 단축키를 눌러 본문이 그대로인지도 봤다. 안 본 것: 옵션 화면의 첫 쪽 말고
나머지 쪽, 긴 목록의 41번째 줄부터, 갤러리의 넷째 칸부터, 실제 OS 입력기와 Tauri 창, macOS · Linux 웹뷰. 네이티브 시험 `app::input` 도 모든 리본 단추를 누른다.
남은 것: 같은 자리에 빈 메모를 셋 이상 만들면 셋째부터는 메모 칸이 키보드를 못 받는다(친 글자는 본문으로 간다).

## 클립보드

업스트림의 웹 판은 붙여넣기 이벤트에서 그림만 듣고 그 내용을 앱의 클립보드에 놓지 않아, 문서에서는 언제나 "클립보드가 비어 있음"이었다(시험만 놓았다). 지금은:

- `apps/wordcraft-web/src/clipboard.rs` 가 `copy` · `cut` · `paste` 를 eframe 보다 먼저 듣는다. 붙여넣기의 글 · HTML · RTF 는 그 글이 들어가는 프레임에 함께 놓고, 그림은
  읽은 뒤에 놓는다. 복사 · 잘라내기는 **이벤트 안에서** 글 · HTML · RTF 를 넣어 보내므로 Ctrl+X 다음의 Ctrl+V 가 옛 내용을 읽을 틈이 없다. 그림은 PNG 로도 보낸다.
- 이벤트가 없는 것(리본 · 오른쪽 단추 메뉴 · 텍스트만 유지 · 선택하여 붙여넣기)은 명령이 기다리고(`WordApp::waits_for_clipboard`) 셸이 `navigator.clipboard.read()`, 안 되면
  `readText()` 로 읽어 온 뒤에 돈다. 브라우저가 거절하면 이 창에서 마지막으로 복사한 것을 붙인다 — 잘라낸 글이 사라지지 않는다.
- 이 창에서 복사한 것인지는 글이 같은지로(그림은 크기와 화소로) 안다. 브라우저는 HTML 과 PNG 를 고쳐 써서 돌려주기 때문이다. 같으면 원래 조각을 그대로 붙인다
  (서식 · 표 · 자른 그림). 다른 프로그램에서 **글자까지 똑같은** 것을 복사했다면 이 창의 서식으로 붙는다.
- 다른 프로그램의 HTML 은 앱의 읽기(`craft-html`)가 아는 만큼 들어온다: 제목 · 굵게 · 색 · 글꼴 · 크기 · 링크 · 목록 · 표. 인터넷 주소뿐인 그림은 그 설명 글(`alt`)로 들어온다. 그림 하나를
  복사한 것(브라우저의 "이미지 복사")은 함께 온 화소로 들어온다.

확인은 사용자의 클립보드를 건드리지 않게 했다: `DataTransfer` 를 실은 합성 이벤트와 메모리 속 `navigator.clipboard`. **실제 OS 클립보드로는 보지 않았다.**
네이티브 시험은 `system_clipboard::browser_tests`.

## 저장 계약에서 이 앱이 하는 일

- `saveAs: false, export: false` 는 **페이지가 준 파일이거나 이 창에서 한 번 저장된 이름이고, 바로 그 문서일 때만** 보낸다(`HostPage::save_target`).
- 새 문서의 첫 저장(이름은 문서의 첫 낱말들 — "새 문서 본문.docx") · 다른 이름으로 저장 · .doc(→ .docx) · **.md · .rtf · .odt · .html · .tex 의 첫
  저장**은 `saveAs: true` 다. 뒤의 것들은 문서를 다시 쓰면 원본의 일부(머리말 · 주석 · 도형 · 스크립트)가 사라진다.
- 이 창이 이미 다른 문서에 쓴 이름은 `이름 (2).docx` 로 바뀐다.
- 저장은 `gpv:saved { name }` 이 와야 끝난 것이다. 그 전에는 "저장 안 됨"으로 치므로, 새로 만들기 · 열기 · 닫기 물음에서 "저장"을 고르면 문서를 연 채로
  기다렸다가 이어 간다. `gpv:unsaved { name }` 이 오면 문서는 바뀐 상태로 돌아가고 물음이 다시 뜬다. 페이지의 "다시 시도"가 나중에 성공해도 알아본다.
- 창의 문서가 페이지의 파일이 아니게 되면(새 문서 · 끌어다 놓은 파일 · 닫기 · 못 연 파일 · 암호나 저장 물음을 취소한 파일) `gpv:replaced` 를 보낸다.
- 못 연 파일은 시작 화면에 상태 표시줄이 없으므로 `wordcraft:failed` 로 페이지의 알림 줄에 올린다.
- .txt 는 인코딩(UTF-8 · CP949 등 옛 인코딩 · BOM 있는 UTF-16) · 줄 끝(LF/CRLF) · BOM · 마지막 줄 끝을 지킨다. 그 인코딩에 없는 글자가 들어오면 UTF-8 로
  바꾸고 `saveAs: true` 로 묻는다. .md 는 고치지 않은 문서는 글자 그대로, 고친 문서는 다시 쓴다.
- 조합 중인 한글에서 Ctrl+S 를 누르면 그 음절까지 문서에 넣고 저장한다(eframe 은 조합 중의 키를 앱에 주지 않는다 — 문서 단계에서 먼저 듣는다).

## 알려진 한계

.docx 를 다시 쓸 때 잃는 것은 아래 절에 있다. 그 밖에 2026-12-23 의 일상 사용 점검에서 알고 두는 것:

- 선택한 글을 끌어서 옮기거나 복사할 수 없다(끌면 새로 선택된다). 잘라내기 · 붙여넣기를 쓴다.
- 도형에 글을 넣는 메뉴가 없다 — 도형을 선택하고 치면 들어간다. 첫 음절이 조합되는 동안은 글자가 도형 옆에 보인다.
- 차트 제목의 글은 고칠 수 없고, 차트를 선택하고 치면 차트가 글자로 바뀐다(되돌리기로 돌아온다). 차트 데이터 표는 Tab · Enter 가 칸 사이를 옮기지 않고, 여러 칸을 붙여넣으면 한 칸에
  들어간다.
- 인쇄는 PDF 로 저장하는 것뿐이다.
- 글꼴 색 · 음영 메뉴에는 테마 색 12개만 있다. 표준 색은 "색 더 보기"로 고른다.
- Ctrl+G 는 이동이 아니라 다음 찾기다(이동은 F5).
- Word 가 만든 차례를 처음 업데이트하면 차례 아래의 빈 줄이 차례 맨 앞으로 간다.
- 빈 문서에서 시작한 파일에는 동아시아 글꼴이 적히지 않아 Word 가 한글 글꼴을 Times New Roman 으로 알려 준다(보이는 것은 맑은 고딕). 새 문서의 언어 표시도 영어(미국)다.
- 표의 75,000 을 두 번 누르면 000 만 선택된다. Ctrl+Home 은 첫 줄에서 멈춰 머리글이 안 보일 수 있다. 메모 카드의 이름과 "Just now" 는 영어다.
- 탐색 창의 찾기에는 이전 · 다음 단추가 없다(Enter · Shift+Enter · F3).
- 링크 대화상자의 주소 칸에는 `https://https://…` 가 보일 수 있다. [확인]을 누르면 바르게 저장된다.
- 이미 링크가 걸린 낱말에서 Ctrl+K 를 누르면 지금 주소가 아니라 빈 대화상자가 뜬다(걸린 링크는 그대로 있다).
- 찾기 칸에 커서가 있는 동안은 Ctrl+S 와 저장 단추가 듣지 않는다 — 본문을 한 번 누르면 된다. 바꾸기 대화상자는 [다음 찾기]가 찾은 뒤 Esc 로 닫히지 않는다(닫기 단추를 쓴다).
- 리본 · 미니 도구 모음의 글자 크기 칸에서 Enter 를 누른 뒤 커서가 그 칸에 남을 때가 있다(Esc 로 나온다). 찾기 대화상자의 결과 줄은 영어다.

## .docx 를 다시 쓸 때 남는 것과 잃는 것 (2026-12-22)

최종 빌드를 헤드리스 Edge 에서 열고 한 글자 넣고 Ctrl+S 한 결과를 원본과 견줬다. 견주는 규칙은 앱의 덮어쓰기 물음과 같은 것
(`src-tauri/src/office/rewrite_loss.rs` 를 그대로 불러 쓴 시험 도구)이다.

- 미리 정의된 도형 189개를 다 담은 문서: 189개 모두 같은 `prst`(고치기 전에는 188종 중 20종). 도형 안의 글을 고치고 크기를 바꿔도 종류와 스타일이 남는다.
- Word 로 만든 문서(순서도 도형 · 대각선 칸 · 칸 간격 · 균등 분할 · 쪽 테두리 · 회색 그림 · SVG, 머리글이 셋인 7쪽 문서)와 python 으로 만든 문서까지 여섯 개:
  규칙이 세는 손실은 없다. 하나만 "균등 분할 3 → 2"로 나오는데 id 와 서식이 같은 두 런이 하나로 합쳐진 것이라 잃은 것은 아니다.
- Word 16 이 저장본을 열었다(도형 189개의 종류 번호가 다 나온다). 순서도 문서는 Word 가 그린 PDF 가 1쪽은 원본과 화소까지 같고, 2쪽은 넣은 글자만큼만 다르다.

아직 잃거나 바뀌는 것:

- 그림에 테두리나 스타일을 주면 원본의 모양 자르기(타원 …)와 부드러운 가장자리는 없어진다 — 앱은 그림을 네모로 보여 주고, 두면 새 테두리가 잘리거나 흐려진다.
- 색 입히기(회색 · 두 톤)와 부드러운 가장자리는 파일에는 남지만 앱 화면에는 그려지지 않는다.
- 워터마크는 있던 머리글에만 남지만 모양은 Word 의 표준 자리(가운데)와 색으로 다시 쓴다. 표준이 아닌 자리 · 윤곽선은 바뀐다. 글이 다른 두 번째 워터마크는 글상자가 된다.
- 그림으로 채운 도형은 그림이 된다(업스트림 그대로). 그림의 "꾸밈 효과" 원본(`a14:imgProps`)과 묶음 도형의 채우기 정의도 다시 쓰지 않는다 — 결과 모양은 남는다.
- 코드 안에 필드가 있는 필드 가운데, 결과에 그림 · 변경 추적이 든 것은 안쪽 필드를 잃는다.
- 테마 색 · 테마 글꼴 참조는 그때의 색 · 글꼴 이름으로 굳는다(글 · 스타일 · 표). 줄 단위 간격(`w:beforeLines`)은 포인트로, `w:altChunk` 는 본문으로, 스마트 태그는 글로 바뀐다.
- .doc 은 읽기만 한다. 메모 · 책갈피 · 일부 필드 · 일부 그림이 빠지며, 열 때 대화상자로 알린다. 여러 문단에 걸친 필드(Word 가 만든 차례)는 한 문단에 뭉치고 `PAGEREF` 코드가 글로 보인다. 저장은 .docx 로 새 파일에 한다.
- .rtf · .odt · .md 는 다시 쓰면 구조를 잃는다. 고치지 않았고, 첫 저장에서 묻는다.

## 빌드 도구와 설정

2026-12-22 Windows 11 개발기에서 확인한 판:

| 도구 | 판 |
|---|---|
| Rust | 1.97.1, 타깃 `wasm32-unknown-unknown` |
| wasm-bindgen-cli | 0.2.129 |
| binaryen(wasm-opt) | version_134.a |
| Node.js | 22.20.0 |

`opt-level=z` · fat LTO · codegen-units 1 · panic=abort(build.mjs 기본값) 그대로다. 패닉 문자열의 폴더 경로는 build.mjs 가 지운다.

## 크기 (2026-12-22)

| 단계 | 크기 |
|---|---|
| 업스트림 v0.21.0 + 그림 형식만 줄인 것 | rustc 82.6MB(코드 46.4 · 데이터 11.8MB · 나머지는 이름표) |
| 패치 0001~0007 | rustc 66.1MB · wasm-opt 40.07MB · brotli 10.53MB · app.js 106KB |
| **지금**(0001~0020 + craft-libs 0001~0011) | rustc 65.4MB · wasm-opt 40.28MB · brotli **10.47MB** · app.js 108KB |

줄인 것은 내장 문서 글꼴(Source Sans 3 · Source Serif 4 · Inter · JetBrains Mono, 5.5MB)과 egui 글꼴, wgpu · naga, 이미지 코덱(OpenEXR · JPEG XL)이다. 화면
언어는 build.mjs 가 한국어 카탈로그만 넣어 준다(업스트림은 30개). Sheetvisor 처럼
craft-ui 런타임을 뺄 수는 없다 — WordCraft 의 리본 · 대화상자 전부가 그 위에 있다(코드의 약 30%). 남은 데이터에서 큰 것은 영어 사전 둘(SCOWL 0.5MB ·
craft-proof 의 Moby 0.3MB), CMYK 프로필(0.2MB), 정렬 · 날짜 자료(ICU, 0.3MB), 화면 글꼴 Inter 두 굵기(0.2MB)다.

열고 쓰는 속도(헤드리스 Edge, 4,000문단 한글 .docx): 첫 화면 0.6초, 문서가 다 열리기까지 1.4초, 저장 0.24초.

## 라이선스 검토 (2026-12-22)

- 실제로 컴파일되는 크레이트(`cargo tree -p wordcraft-web --target wasm32-unknown-unknown -e normal,no-proc-macro`)는 324개다. 허용 목록 밖은 하나:
  `jpeg-encoder` 0.7.1 — `(MIT OR Apache-2.0) AND IJG`. 허용형이고, 요구하는 문장("this software is based in part on the work of the Independent JPEG
  Group")을 `noticeSections` 로 고지에 싣는다.
- `license-inventory.mjs` 의 `nativePackages`(워크스페이스 피처를 합친 상한, 404개)에는 넷이 더 나온다: `epaint_default_fonts` 0.37.0(OFL · Ubuntu),
  `webpki-roots` · `webpki-root-certs`(CDLA-Permissive-2.0), `harfbuzz-subset-sys`(MIT-Modern-Variant). **컴파일되지 않는다**(위 `cargo tree` 에 없다).
- `self_cell` 은 `Apache-2.0 OR GPL-2.0-only` 이고 Apache-2.0 을 고른다. MPL-2.0 크레이트는 없다.
- 코드가 아닌 것으로 WASM 에 들어가는 것(바이트를 대조해 확인했다):

| 무엇 | 출처 | 라이선스 |
|---|---|---|
| 화면 글꼴 Inter Regular · SemiBold(라틴 · 그리스 · 키릴 부분집합) | craft-libs `ui-contract/fonts/inter` | OFL-1.1 — `licences/Inter-OFL.txt` |
| 아이콘 896개 | Phosphor(MIT) · Lucide(ISC) · Tabler(MIT) · IBM Carbon(Apache-2.0), 일부는 craft-libs 가 그린 것 | `licences/{Phosphor,Lucide,Tabler,Carbon}-LICENSE.txt` |
| 앱 아이콘 329개 · 테마 색 17벌 · 견본 문서와 서식 넷 | WordCraft · craft-libs | MIT OR Apache-2.0 |
| egui 특수 기호 글꼴(글리프 5개) | emoji-icon-font | MIT — `licences/emoji-icon-font-LICENSE.txt` |
| 영어(미국) 맞춤법 사전 `spelling.{dic,aff}` | SCOWL 2026.02.25 | 허용형(SCOWL 고유 · Ispell BSD) — `licences/SCOWL-LICENCE.txt` |
| 영어 낱말 목록 `en-words.dic` | Moby Hyphenator II(Project Gutenberg #3204) | 퍼블릭 도메인 |
| 하이픈 패턴 `hyphenation.pat` | DesignCraft 가 만든 것 | CC0-1.0 |
| `en-extra.txt` · `en-variants.txt` | WordCraft | MIT OR Apache-2.0 |
| CMYK 프로필 `photocraft-coated-cmyk.icc` | craft-cms 가 계산해 만든 것 | CC0-1.0 |
| 정렬 · 날짜 · 숫자 자료(`collation` · `dates` · `numbers`) | Unicode CLDR 48 / ICU 78(ICU4X) | Unicode-3.0(icu 크레이트의 LICENSE 로 고지에 실린다) |
| 한국어 문구 | craft-i18n · 우리(`i18n/ko.tsv`) | MIT OR Apache-2.0 / MIT |
| 글꼴 내려받기 안내 표 `font_downloads.json` | WordCraft | MIT OR Apache-2.0 — 내려받기 화면은 웹 판에서 숨겼다 |
