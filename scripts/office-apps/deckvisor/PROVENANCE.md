# Deckvisor — 출처 기록

Deckvisor 는 오픈소스 DeckCraft 의 **웹 판(`apps/deckcraft-web`)** 을 고쳐 WASM 으로 빌드한 것이다. 우리 창의 페이지(`src-tauri/office-page/`)가
호스트이고, 계약과 규칙은 `../README.md` 에 있다. 빌드는 `../build.mjs` 가 재현한다.

- 라이선스 선택: DeckCraft 는 `MIT OR Apache-2.0` 이고 우리는 **MIT** 를 고른다.
- 화면에 보이는 이름은 Deckvisor 다. 호스트 메시지(`deckcraft:*`) · 저장소 키 · `.deckcraft` 형식 · 네임스페이스는 호환을 위해 그대로 둔다.

## 업스트림 저장소와 고정 커밋

| 저장소 | 커밋 | 쓰는 방식 |
|---|---|---|
| https://github.com/storytold/deckcraft | `54bbcbda07f9a925abf4132643c55130adb1a9aa` (main, v0.20.0 뒤) | 소스를 받아 `patches/` 를 차례로 건 뒤 `-p deckcraft-web` 만 빌드한다. v0.20.0 태그에는 번역 기능이 없다 |
| https://github.com/storytold/craft-libs | `c7f3ca30aba60683533097983e3a3a18eace6348` | cargo git 의존성. 셋만 바꾼다: `craft-pptx` · `craft-drawingml`(.pptx 읽기 · 쓰기)은 `patches-craft-libs/` 를 건 사본(`<작업 폴더>/craft-libs-deckvisor`)에서, `craft-i18n` 은 `crates/i18n` 사본에서 온다 |
| https://github.com/storytold/egui | `07c20531f89717e461c0f387dd1f9649553f9321` | cargo git 의존성(egui 포크, `[patch]`). 고치지 않는다 |
| https://github.com/storytold/craft-i18n | `e388c15f1b3a5f0c4b6a8f7a9f1a2024f7aca832` | 한국어 카탈로그(`locales/ko`)만. 우리가 옮긴 줄은 `i18n/ko.tsv` |
| https://github.com/storytold/winit | `0dfcec0eb62fda5904137a63a6dd0c3d83295f45` | Cargo.lock 에 고정돼 있을 뿐 웹 판에는 컴파일되지 않는다 |
| https://github.com/storytold/craft-fonts | — | **쓰지 않는다**(`CRAFT_FONTS_DIR` 을 없는 경로로 덮는다) |

## 패치

번호순으로 `git apply` 한다. 0001→0013 을 다 걸면 트리가 `6c684ff46cea659138175db06ebfccb52197515a` 가 된다(build.mjs 가 대조한다). 열세 개를 다 건 상태만 컴파일을 확인했다 —
주제별로 나눈 것이라 중간 단계는 컴파일되지 않을 수 있다. 머리 주석에 영어로 무엇 · 왜를 적었다.

| 패치 | 고친 곳 | 내용 |
|---|---|---|
| `0001-brand.patch` | `crates/ui-egui/src/{dialogs/about,backstage,…}.rs`, 엔진 · 형식 · PDF 의 문구, 앱 표시 SVG | ArtCraft 이름 · 링크 · Discord · 기여자 목록 제거, About 에 "Based on DeckCraft, MIT OR Apache-2.0" + 저장소 주소. 실행 중인 앱을 부르는 문구와 파일에 적는 프로그램 이름은 Deckvisor |
| `0002-small-web-build.patch` | `Cargo.{toml,lock}`, `crates/{i18n,encoding-rs}`(새), `crates/media`, 목록 · 갤러리를 쓰는 화면 코드 | wgpu → glow, 영상 · 소리 코덱은 네이티브 전용, 정렬 · 정규화 · 옛 문자셋 해독은 브라우저 것, 날짜 자료는 한 · 영만, 목록의 키 형식 통일 |
| `0003-system-fonts.patch` | `crates/fonts/src/{page(새),fontdb}.rs`, `apps/deckcraft-web/src/fonts.rs`, `crates/ui-egui/{fonts/,src/app.rs,…}` | `gpvOffice`(언어 · 테마 · uiFonts)와 `queryLocalFonts()`. 내장 글꼴 0개 — 화면은 uiFonts 로 그리고, 문서 글꼴은 글자가 처음 찾을 때 그 가족만 읽는다 |
| `0004-host-keeps-the-files.patch` | `crates/ui-egui/src/{page(새),app/files,menus,dialogs,ribbon/…}.rs`, `apps/deckcraft-web/src/{web,host,files(새)}.rs` | 창 하나에 문서 하나, `saveAs` · `export`, `gpv:pick`, `gpv:unsaved`, 페이지에서 못 쓰는 메뉴(최근 파일 · 복구 · 발표자 창 · 녹화 · 스크린샷 · 번역 · 맞춤법) 숨김 |
| `0005-korean-typing.patch` | `crates/ui-egui/src/{app/keys,canvas/text_host}.rs`, `apps/deckcraft-web/src/ime_keys.rs`(새) | 업스트림 결함 셋: 마우스로 고른 도형에 글자가 안 들어감 · 첫 음절이 갈라짐("ㅎ한글") · 음절 바로 뒤의 Enter 가 먹힘 |
| `0006-korean-interface.patch` | `crates/ui-egui/{build.rs,i18n/ko.tsv(새),src/i18n.rs}` 외 리본 · 대화상자 · 창 | 카탈로그를 심고, 영어로 박혀 있던 글자를 번역 함수로 보낸다 |
| `0007-confirmed-saves-and-file-messages.patch` | `crates/ui-egui/src/{app/files/page_saves(새),app/files,page,toast,dialogs/closing}.rs`, `apps/deckcraft-web/src/{host,files,ime_keys}.rs`, `crates/engine/src/cmd/file.rs`, `crates/ui-egui/i18n/ko.tsv` | `gpv:saved` 를 기다렸다가 문서를 버리고 `gpv:replaced` 를 보낸다. 한글 조합 중의 Ctrl+S, 파일 알림 · 새 파일 이름의 한국어, CP949 `.txt`, 새 프레젠테이션의 글꼴 |
| `0008-keep-what-the-model-lacks.patch` | `Cargo.{toml,lock}`, `crates/{model,pptx,render,format}`, `crates/engine/src/{media_refs,cmd/{slide,edit,reuse,artistic,shape/picture}}.rs` | 아래 craft-libs 패치와 짝이다: 모델에 자리를 만들고 SVG 그림을 그린다. 저장할 때마다 같은 클립의 `p:audio` · `p:video` 가 하나씩 늘던 것, 그림 원래대로가 PowerPoint 그림을 X 표 상자로 바꾸던 것도 여기서 막는다. 시험은 `crates/pptx/tests/it/{kept_as_written,comments}.rs` |
| `0009-keyboard-belongs-to-the-document.patch` | `crates/ui-egui/src/{app/document_keyboard(새),app/keys,canvas/{text_host,tool},panels/thumbs,show/ui,ribbon/home}.rs`, `apps/deckcraft-web/src/{ime_keys,web}.rs`, `crates/ui-egui/i18n/ko.tsv` | 아래 "키보드는 문서의 것" |
| `0010-whole-syllables-and-paste.patch` | `crates/ui-egui/src/app/{composition(새),after_click(새),document_keyboard,clipboard,commands}.rs`, `apps/deckcraft-web/src/{clipboard,paste_order}.rs`(새), `crates/engine/src/{lib,cmd/edit}.rs`, `Cargo.{toml,lock}` | 아래 "음절은 잘리지 않는다" · "붙여넣기" |
| `0011-everyday-use.patch` | `crates/engine/src/{keys,tools/{pointer,click,hit},cmd/{text/{formatting,editing,ime},format,format/font}}.rs`, `crates/model/src/words.rs`, `crates/ui-egui/src/{canvas/cell_drag(새),canvas/{text_host,tool},app/{keys,catalog,commands},ribbon/{home,insert,table,chart},dialogs/{font,hyperlink},panels/thumbs}.rs`, `apps/deckcraft-web/src/{wheel(새),ime_keys}.rs` | 아래 "하루 써 보면 걸리던 것" |
| `0012-charts-keep-their-part.patch` | `crates/pptx/src/{chart_edit(새),chart_workbook(새),convert}.rs`, `crates/engine/src/{cmd/insert/chart,tools/{hit,pointer}}.rs`, `crates/fonts/src/{page,fontdb}.rs`, `crates/ui-egui/src/app/{picked_font(새),document_keyboard,after_click,commands}.rs`, `apps/deckcraft-web/src/web.rs` | 아래 "다른 프로그램이 만든 차트" 와 0011 이 남긴 셋(한글 없는 글꼴 · 표를 옮기는 테두리 · 노트에서 넣은 새 슬라이드) |
| `0013-typed-text-is-saved.patch` | `crates/ui-egui/src/{app/{typed_text(새),commands,files/page_saves},backstage/info,dialogs/chart_data,ribbon/title_bar,status}.rs`, `apps/deckcraft-web/src/host.rs` | 아래 "글자칸에 친 것도 저장된다". craft-libs 0003 과 짝이다 |

### 키보드는 문서의 것 (0009)

브라우저는 egui 가 청한 입력칸 안에서만 한글을 조합한다. 화면 틀(craft-ui)은 누른 자리나 닫힌 층이 남긴 곳에 초점을 두므로, 굵게를 누르거나 메뉴를 Esc 로
닫거나 슬라이드 쇼를 끝낸 뒤에 친 한글이 사라졌다. 규칙은 한 곳에 하나다 — **글자칸 · 대화상자 · 열린 메뉴가 키보드를 갖고 있지 않으면 편집 중인 글(없으면
슬라이드)의 것이다.** craft-ui 의 끝 훅 뒤에 도는 egui 플러그인이 패스마다 초점이 머문 곳을 보고, 아니면 돌려주고 같은 프레임에서 한 패스를 더 돌린다. 새
단추를 넣을 때 따로 할 일은 없다.

- 화살표만은 F6 · Tab · Alt 로 걸어간 단추와 슬라이드 옆 목록(슬라이드 · 선택 창)에 남는다. 거기서 친 글자는 문서로 간다.
- 리본 글자칸의 Esc 는 친 것을 되돌리고 칸을 나오고, Enter 도 칸을 나온다. 멈춘 포인터 밑에서 다시 열리는 하위 메뉴는 두 번째 Esc 가 닫는다.
- 화면에 없는 슬라이드에는 글이 들어가지 않는다. 슬라이드 쇼나 여러 슬라이드 보기에서 누른 글자가 뒤에 가려진 글상자에 들어가던 업스트림 결함도 함께 막는다. 전환 · 애니메이션 미리 보기는 글을 치면 끝나고 글이 이어진다.
- 조합 중에 메뉴가 열리면 그 음절을 그대로 확정한다. 레이아웃을 바꿔도 두 레이아웃에 다 있는 글상자의 커서는 남는다(`cmd/slide.rs`, 파일 단위로 나눠서 0008 에 있다).
- `office-page/host.js` 는 눌린 캔버스의 초점을 입력칸으로 바로 넘긴다. eframe 은 그것을 "창이 초점을 잃었다 되찾았다"로 알리고 craft-ui 는 누르던 것을
  취소한다 — 글을 눌러도 커서가 안 들어갔다. 한 프레임 안에 되찾은 초점은 앱에 알리지 않는다(`drop_passing_focus_loss`).
- 확인: `cargo test -p deckcraft-ui-egui --lib document_keyboard`(리본 전체를 누르는 시험이 들어 있다)와 완성된 빌드를 브라우저에서 도는 스윕(작업 폴더의
  `scratch-deckvisor/sweep.mjs`) — 2026-12-23 에 단추 · 메뉴 · 창 454개를 눌러 봤다. 430개는 바로 친 음절이 저장한 파일에
  들어 있었고, 24개는 누르고 나면 글을 넣을 곳이 없는 것이다(다른 슬라이드 · 다른 보기 · 차트나 SmartArt · 잠근 도형 · 따로 뜬 창). 목록은 `sweep-replay.txt`.

### 음절은 잘리지 않는다 (0010)

브라우저는 숨은 입력칸에서 조합하고, eframe 은 프레임의 출력에 글 넣을 자리(`ime`)가 없으면 그 칸을 떠나고 egui 가 끊으라 하면 칸을 비운다. 고른 도형에 친 첫
글자(편집기가 그때 열린다) · 애니메이션 미리 보기 뒤 · 슬라이드 목록 밑의 빈 곳을 누른 뒤에 그런 프레임이 나와 "한글"이 "ㅏㄴ글"로 저장됐다. 그래서 **모든 프레임의 출력을 마지막에 보는
플러그인 하나**(`app/composition.rs`)가 `ime` 을 비워 두지 않고, 브라우저가 조합하는 동안은 끊기도 비우기도 내보내지 않는다. 그동안 craft-ui 가 청한 "새 입력칸"은 받았다고
답한다 — 브라우저의 다음 이벤트가 음절을 처음부터 다시 적어 주므로 새 자리에 통째로 들어간다.

- 누르고 바로 친 키는 세 프레임 기다린다(`app/after_click.rs`). 누른 지 25ms 안의 End 가 슬라이드로 가서 다음에 누를 때까지 키보드가 죽었다.
- 마지막으로 친 곳이 슬라이드 노트면 노트가 문서다. 저장 · 굵게 · 탭 · 확대를 누른 뒤에도 노트에 이어 친다.
- 화살표로 연 목록(글꼴 · 크기 · 전환 소리)은 키를 갖는다. 마우스로 고르면 글로 돌아온다.
- 재는 법: 저장한 파일로는 모른다(CDP 가 음절을 통째로 다시 보낸다). `compositionend` 없이 온 `compositionstart` 와 조합 중에 바뀐 `value` 를 센다.
- 확인(2026-12-23, 완성된 빌드): 0009 의 스윕을 다시 돌려 454개 중 430개는 친 음절이 파일에 있었고 24개는 글을 넣을 곳이 없었다. 누르면 목록이 열리는 여덟 개는 이제 Esc 한 번 뒤에 재야 한다.
  커서 대신 도형을 고른 채로도 430개를 눌렀다. 조합 898번 가운데 끊긴 것은 없었다. 실제 OS 입력기와 실제 앱 창에서는 재지 않았다.

### 붙여넣기 (0010)

eframe 은 붙여넣기 이벤트에서 글자만 넘기고, 리본 · 메뉴 · 선택하여 붙여넣기는 시스템 클립보드를 읽지 못했다. `apps/deckcraft-web/src/clipboard.rs` 가 이벤트의 HTML · 그림을 함께
받고, 이벤트가 없는 단추와 메뉴는 `navigator.clipboard` 로 묻는다. 무엇을 붙일지는 `app/clipboard.rs` 한 곳이 정한다.

- 여기서 복사한 것은 HTML 에 표식(`data-copy`)을 달아 내보낸다. 글자 없는 도형 · 제목 없는 슬라이드를 잘라내면 클립보드가 그대로여서, 붙이면 전에 다른 앱에서 복사한 글이 나오고
  잘라낸 것은 사라졌다. 아무것도 고르지 않은 잘라내기 · 복사는 앞의 것을 지우지 않는다.
- 브라우저가 읽기를 거절하거나 복사가 시스템에 닿지 못했으면 여기서 복사한 것을 붙인다.
- 붙이기 전에 친 것이 먼저 들어간다(`paste_order.rs`). 노트 · 글자칸 · 대화상자에 키보드가 있으면 거기에 글자만 들어간다.
- 확인: 글 · 서식 있는 글 · 글자 없는 도형 · 슬라이드 · 그림을 Ctrl+V · 리본 · 그 메뉴 · 선택하여 붙여넣기 · 우클릭 메뉴로 붙여 봤다(가짜 클립보드와 만들어 낸 이벤트로 — 실제 시스템 클립보드는 아니다).
- 못 하는 것: 다른 Deckvisor 창에는 글과 서식만 간다. 글자 없는 도형은 붙일 수 없다고 알린다. 복사한 도형을 다른 앱에 그림으로 주지 않는다.

### 하루 써 보면 걸리던 것 (0011)

- **글꼴**: 글꼴 칸과 글꼴 창에서 고른 글꼴은 동아시아 글꼴(`a:ea`)에도 적는다. 한글은 그 글꼴로 그려지는데 `a:latin` 만 바꿔서, 다른 프로그램이 만든 파일에서는 화면도 PowerPoint 도 그대로였다.
  글에 한글이 없어도 함께 적는다 — 이어서 한글을 칠 수 있다. 글꼴 창에서 글꼴을 건드리지 않으면 `a:ea` 도 그대로다. **한글이 없는 글꼴**(Arial · Calibri)은 PowerPoint 처럼 `a:latin` 만
  바꾸고 한글은 쓰던 글꼴에 남긴다(0012, `app/picked_font.rs`). 글꼴 파일은 처음 찾을 때 읽으므로 고른 것은 파일이 올 때까지(길어야 2초) 기다리고, 그 사이에 친 키도 뒤에서 기다린다.
  설치돼 있지 않아 알 수 없는 이름은 둘 다 적는다.
- **표**: 칸을 누르면 바로 커서가 들어가고, 칸을 넘어 끌면 칸이 골라진다(서식 · 병합 · 지우기가 고른 칸에만 간다). 표는 위 · 왼쪽 테두리나 바깥을 끌 때만 움직인다(테두리의 폭은 칸의 글까지 절반을 넘지 않고, 표의 크기 손잡이도 칸 안쪽은 글에 내준다 — 0012). 고른 표의 왼쪽 테두리는 크기를 바꾼다. 고치는 칸의 글은
  제 글자칸이어서 누른 포인터를 놓지 않는다 — 칸을 벗어난 끌기는 `canvas/cell_drag.rs` 가 엔진에 넘긴다. Shift+클릭도 칸을 고른다. 칸 하나로는 병합 단추가 꺼진다.
- **커서에서 고른 서식**(굵게 · 색 · 크기 · 글꼴)은 다음에 칠 글의 것이다. 업스트림은 문단 끝 표시에 적었는데 그것은 빈 문단에서만 쓰인다. 커서가 옮겨 가면 버린다. 한글은 음절마다 낱말로
  쳐서 "낱말 안의 커서"가 없었다 — 이제 띄어쓰기로 나눈다(`words.rs`). Ctrl+화살표와 도형 글의 더블 클릭도 함께 달라진다.
- **텍스트 상자**는 누르거나 끈 자리에 생긴다. 단추를 누르고 바로 치면 가운데에 생긴 상자에 들어간다. Esc 로 그만둔다.
- **새 슬라이드**: Ctrl+M, 슬라이드 목록의 Enter(전에는 쇼가 시작됐다). 아무것도 고르지 않고 치면 비어 있는 제목에 들어간다. Ctrl+Enter 는 다음 개체 틀로, 마지막에서는 새 슬라이드로 간다. 커서가 슬라이드 노트에 있을 때 넣어도 다음 글은 새 슬라이드의 제목에 들어간다(0012).
- **차트 제목**: 차트 디자인 탭의 칸에서 고치고, 비우면 없어진다. 새 차트의 제목은 화면 언어를 따른다("차트 제목").
- **확대**: Ctrl + 휠 한 칸은 1.1 배다. eframe 이 휠의 100픽셀을 두 손가락 벌리기로 읽어 2.7 배가 됐다(`wheel.rs`). 작은 걸음은 그대로 둔다.
- **링크**: 주소에 머리글(`http://` 등)을 하나만 남기고, `www.naver.com` 에는 `http://` 를 붙인다. 메일 주소는 `mailto:` 가 된다. Enter 로 창을 닫는다.
- **리본 글자칸**: 메뉴에서 마우스로 한 줄을 고른 뒤 처음 누른 글자칸이 초점을 못 받았고, 음절 바로 앞의 띄어쓰기가 가끔 사라졌다("월별매출"). 앞의 것은 `document_keyboard.rs`, 뒤의 것은
  `ime_keys.rs` 에서 고쳤다 — 조합은 앞서 친 글자의 다음 프레임에 넘긴다.
- 확인(2026-12-23, 완성된 빌드를 브라우저에서): 위의 것을 하나씩 되풀이해 저장한 파일로 보고, 글꼴은 PowerPoint 16 이 읽은 이름(`Font.Name` · `NameFarEast`)으로도 봤다. 0009 의 스윕을
  다시 돌려 454개 중 430개는 친 음절이 파일에 있었고 24개는 글을 넣을 곳이 없었다. 커서 대신 도형을 고른 채로도 눌러 봤다(이때는 조합만 셌다). 조합 896번 가운데 끊긴 것은 없었다(실제 OS 입력기와 앱 창에서는 재지 않았다). 붙여넣기 시험과 네 파일을 세 번씩 저장하는 시험도 전과 같다. 시험은
  `cargo test -p deckcraft-ui-egui --lib everyday_tests` 와 엔진의 `tests.rs`.

### 다른 프로그램이 만든 차트 (0012)

차트의 제목이나 숫자를 하나만 고쳐도 차트를 모델에서 새로 써서, 딸린 엑셀 통합 문서 · 데이터 레이블의 표시 형식 · 제목의 크기와 색 · 글자 크기가 사라졌다. 이제 원본 파트와 달라진 것이 **제목 ·
계열 이름 · 항목 · 값**뿐이면 원본 파트에서 그 자리만 고쳐 쓴다(`chart_edit.rs`). 비교는 저장할 때 원본을 다시 읽어서 하므로, 바꿨다가 되돌린 차트는 원본 그대로 나간다.

- 제목: `c:title` 의 글과 `c:autoTitleDeleted` 만 바뀐다. 글자의 크기 · 색은 바뀐 글자 둘레의 것을 따르고(여러 서식이면 첫 글자의 것), 셀에 이어진 제목은 PowerPoint 처럼 글이 된다. 지웠다가 같은 창에서
  다시 붙이면 원래 모양으로 돌아온다 — 지운 채 저장하고 다시 열면 원래 모양은 없다. 새 형식의 차트(`cx:` 폭포 · 깔때기 …)도 제목은 이렇게 고친다.
- 숫자 · 이름 · 항목: 캐시(`c:pt`)와 통합 문서의 그 셀을 함께 고친다(`chart_workbook.rs`). 끝에 더한 행은 범위(`c:f`)와 엑셀 표의 크기도 늘린다. 수식이 있던 셀은 값이 되고, 다른 수식은 엑셀이 열 때 다시 계산한다.
- **통합 문서가 빠지는 때**(모양은 남고, PowerPoint 의 "데이터 편집"만 안 된다. 콘솔에 남긴다): .xlsb · .xls, 여러 칸짜리 배열 · 공유 수식의 셀, 숨긴 행이 있거나 여러 구역을 가리키는 범위, 더한 행의 자리에
  다른 내용이 있을 때, 표의 머리글이 비거나 겹치는 이름이 될 때. 남겨 두면 PowerPoint 가 옛 숫자를 도로 가져온다.
- **여전히 모델에서 새로 쓰는 것**(통합 문서 · 표시 형식 · 제목과 글자의 크기 · 색이 사라진다): 계열을 더함, 차트 종류 · 범례 · 데이터 레이블 · 눈금선 · 색 · 글자색을 바꿈, 분산형 · 거품형의 첫 열, 여러 단계
  항목의 이름, 새 형식 차트(`cx:`)의 숫자.
- 확인(2026-12-23): PowerPoint 16 이 만든 묶은 세로 막대 · 원형 · 폭포 차트와 점검에 쓴 파일로 제목을 바꾸고 · 지우고 · 다시 붙이고 숫자를 고쳐 봤다. 파트를 줄 단위로 대조했고, 막대 차트는 PowerPoint 가 읽은
  제목 · 크기 · 색 · 표시 형식 · 값이 같으며 "데이터 편집"을 열어도 고친 숫자가 그대로다. 시험은 `cargo test -p deckcraft-pptx chart_edit`. 완성된 빌드에서 0009 의 스윕을 다시 돌려 454개 중 430개는 친 음절이
  파일에 있었고 24개는 글을 넣을 곳이 없었다. 도형을 고른 채로도 눌렀다. 조합 896번 가운데 끊긴 것은 없었다(실제 OS 입력기와 앱 창에서는 재지 않았다). 네 파일을 세 번씩 저장하는 시험은 0011 때와 같다.

### 글자칸에 친 것도 저장된다 (0013)

리본과 창의 글자칸은 칸을 떠나거나 Enter 를 누를 때 글을 문서에 넘긴다. 차트 제목을 치고 바로 Ctrl+S 나 [저장] 단추를 누르면 제목이 파일에 없었고, 창은 저장하지 않은 것이 없다고 했다. 이제:

- 문서를 쓰는 명령, 문서를 창에서 치우거나 덮는 명령(`file.*` · `show.*` · 다른 이름으로 저장 · 내보내기 · 인쇄 · 파일 화면)은 한 프레임 기다린다. 그 프레임에 초점이 있는 칸이 칸을 떠날 때처럼 글을 넘긴다. 초점은 칸에 남아서
  Ctrl+S 뒤에 이어 친 글도 그 칸에 들어간다. Escape 는 전처럼 친 글을 버린다.
- 칸에 문서와 다른 글이 있는 동안(조합 중인 첫 글자 포함. 파일 › 정보의 속성 칸만은 음절이 끝나야 센다)은 "저장 안 됨"이다 — 페이지에 보내는 `deckcraft:dirty`, 제목 줄의 "편집됨", 새로 만들기 · 열기의 물음이 모두 이것을 본다(`has_unsaved_changes`).
- 칸마다 고치지 않고 한 곳(`app/typed_text.rs`)에서 한다. 어느 칸에 앱이 아직 모르는 글이 있는지는 craft-ui 가 안다(craft-libs 0003 의 `focus::typed`). 확대/축소 칸은 문서의 것이 아니라서 뺐고, 파일 › 정보의 속성 칸은
  초안을 따로 들고 있어 `backstage/info.rs` 에서 맞춘다. 대화상자(찾기 포함) 안의 칸은 확인을 눌러야 문서에 들어가므로 세지 않는다 — 차트 데이터 창을 고치다가 앱 창을 닫으면 묻지 않는다.
- 조합 중에 [저장] 단추를 누르면 슬라이드 노트의 마지막 음절이 사라지던 것도 고쳤다(craft-libs 0003).
- **차트 데이터 창**: Escape 가 취소처럼 창을 닫는다(셀에 치는 중이면 첫 Escape 는 친 것만 되돌린다). Delete 가 Backspace 처럼 고른 칸을 비운다.
- F12 에는 묶인 명령이 없다(업스트림도 같다). 다른 이름으로 저장은 Ctrl+Shift+S 다.
- 확인(2026-12-23, 완성된 빌드를 브라우저에서): 차트 제목 · 대체 텍스트 · 도형 높이 · 글꼴 이름 · 글자 크기 · 전환 시간 · 노트 · 작성자(파일 › 정보)에 치고 Enter 없이 Ctrl+S 와 [저장] 단추로 저장해 파일을 읽었다(한글은 마지막 음절을 조합 중인 채로. 차트 제목은
  Ctrl+Shift+S 와 파일 › 저장으로도). 0009 의 스윕은 454개 중 430개가 파일에 있었고 24개는 글을 넣을 곳이 없었다. 도형을 고른 채로도 돌렸다. 조합 896번 가운데 끊긴 것은 없었다. 붙여넣기 시험과 네 파일을 세 번씩 저장하는 시험은 0012 때와 같다.
  실제 OS 입력기와 앱 창(창 닫기의 물음)에서는 재지 않았다 — 닫기는 페이지가 받은 `dirty` 까지만 봤다. 시험은 `cargo test -p deckcraft-ui-egui --lib typed_text`(리본과 창의 칸마다 Ctrl+S 와 칸을 떠난 것을 비교한다)와 `chart_data`.

`patches-craft-libs/0001-pptx-keep-what-the-model-lacks.patch`(트리 `f2cf268615d28bac5f610fac601d17946969c47f`) — 모델이 다 담지 못하는 것을 .pptx 에 있던 그대로 다시 쓴다:

- **애니메이션**: 슬라이드의 원래 `p:timing` 을 들고 있다가, 그 슬라이드의 애니메이션 · 클립 설정이 읽었을 때와 같으면 그대로 쓴다. 복제하거나 잘라 붙인 슬라이드, 다른
  파일에서 가져온 슬라이드도 따라간다. 문단별 애니메이션이 걸린 글상자에서 문단이 늘면 PowerPoint 처럼 마지막 문단의 효과를 새 클릭으로 되풀이하고, 줄면 남는 효과만 뺀다 — 원본이 문단을
  번호로 가리키므로, 효과가 문단마다 다른 글상자의 가운데에 문단을 넣으면 효과는 글이 아니라 순서를 따라간다. 애니메이션을 고치거나 대상 도형을 지운 슬라이드, 마지막 문단이 앞 문단과
  클릭을 함께 쓰는데 문단을 늘린 슬라이드, SmartArt 조각을 움직이는 애니메이션은 예전처럼 모델에서 새로 만든다 — 효과 번호는 남고 세부 동작은 단순해지며 애니메이션 소리는
  빠진다. 원본을 쓰는 동안은 효과에 붙은 소리도 파트째 함께 다닌다(`KeptTiming::parts`). `.deckcraft` 로 저장하면 원본은 빠진다.
- **그림 효과 뒤의 원본**(`a14:imgLayer`: 꾸밈 효과 · 수정): 원본 그림 · 설정값 · 관계 형식(`…/2007/relationships/hdphoto`)을 그대로 쓴다. 관계 형식이 `image` 면 PowerPoint 가 원본을
  버린다(PowerPoint 16 에서 다시 저장해 확인). Deckvisor 에서 건 효과도 같은 형식으로 쓴다. 원본은 JPEG XR 이라 그리지
  못하므로, 그림 원래대로 · 예술 효과 없음은 그 그림의 모습과 효과를 남기고 알린다.
- **파트 이름**: 넣은 통합 문서(`ppt/embeddings`) · 잉크(`ppt/ink`) · 그림 등은 원래 이름으로 돌아간다. 새로 넣은 것은 그 이름을 피한다. 차트에 딸린 파트는 제 폴더 안에서 `keptN` 이 된다.
- **모델에 없는 새 형식의 도형**(`mc:AlternateContent`: 3D 모델 · 잉크 · 새 차트 종류): 딸린 파일과 함께 통째로 남긴다. 화면에는 대체 그림을 보여 준다. 딸린 파일에 또
  관계가 있거나 다른 슬라이드를 가리키면(지도 차트의 원본 통합 문서, 슬라이드 확대/축소) 남기지 못하고 대체 그림이 된다.
- **SVG 만 있는 그림**: 읽고, 그리고(글자는 빼고), 같은 꼴로 다시 쓴다.
- **메모**: 새 형식이나 옛 형식 하나로만 쓴다. 두 벌을 쓰면 PowerPoint 가 둘 다 읽어 저장할 때마다 늘었다. 원본이 새 형식이거나 답글 · 해결됨이 있으면 새 형식이다. 메모가
  붙은 자리(도형)는 남지 않고 슬라이드에 붙는다.
- **확장 요소**: `p:extLst` 에만 선언된 네임스페이스를 함께 옮긴다. 빠지면 XML 이 깨져 PowerPoint 가 파일을 열지 않았다.

`patches-craft-libs/0002-text-fields-and-lists.patch` — craft-ui-contract: 글자칸에서 고른 글을 한글 조합도 바꿔 쓴다(고른 글꼴 이름 위에 친
"굴림"이 "굴림Calibri" 가 됐다). 화살표로 목록을 열면 그 칸이 초점을 받는다.

`patches-craft-libs/0003-typed-text-and-escape.patch`(셋을 다 건 트리 `84d94b98796373b795a23cd39d68b2abb8c52b62`) — craft-ui-contract: 앱이 아직 모르는 글이 있는 칸을 알려 주고(`focus::typed`) 넘기게
한다(`focus::commit_typed`). 셀 표가 Escape 를 늘 가져가서 둘레의 대화상자가 닫히지 않던 것, 초점을 잃은 편집기가 조합 중이던 음절을 버리던 것을 고쳤다.

고친 크레이트 셋(craft-pptx · craft-drawingml · craft-ui-contract)의 `Cargo.toml` 은 나머지 craft-libs 크레이트를 폴더가 아니라 git 으로 가리킨다 — 앱이 이 폴더에서 셋만 가져오고
나머지 그래프는 한 판으로 남는다.

한국어 문구는 업스트림 카탈로그(공용 + 앱) 위에 `i18n/ko.tsv` 1,734줄과 패치 안의 `crates/ui-egui/i18n/ko.tsv` 322줄을 더한 것이다. 파일을 열고 저장할 때의
알림은 한국어이고, 테마 · 서식 파일의 이름(Harbor …)과 엔진의 드문 오류 문구는 영어다.

## 알려진 한계

하루 써 본 점검(2026-12-23)에서 나왔고 고치지 않은 것이다.

- 선택 창에서 개체 이름을 고치는 칸은 Enter 를 눌러야 저장된다(다른 입력칸은 친 그대로 저장된다). 차트 제목을 치다 띄어쓰기 바로 뒤에서 저장하면 그 띄어쓰기가 빠진다.
- 입력칸에서 조합 중인 글자를 남긴 채 슬라이드의 빈 곳을 누르면 그 마지막 글자가 빠질 때가 있다.
- 엑셀에서 복사한 칸은 표가 아니라 탭으로 나뉜 글로 붙고, 표 안에서는 한 칸에 다 들어간다. 차트 데이터 창은 붙여넣기를 받지 않는다. 워드에서 붙인 글은 서식과 번호 매기기를 잃는다.
- 다른 프로그램이 만든 차트에서 제목 · 이름 · 항목 · 값 말고 다른 것을 바꾸면 모델에서 새로 쓴다(위 "다른 프로그램이 만든 차트"). 여기서 만든 차트에는 통합 문서가 없다. 범례 · 데이터 레이블은 고칠 화면이 없다.
- 그룹 안 도형은 천천히 두 번 눌러서는 글을 고칠 수 없다(더블 클릭은 된다). 커서에서 Shift+화살표로는 칸이 골라지지 않고, 화살표로 옆 칸에 가지 않는다(Tab 은 된다). 표를 넣은 뒤 첫 칸을
  눌러야 칠 수 있다.
- Shift+Enter 는 줄 바꿈이 아니라 새 문단이다. 새 도형의 글은 왼쪽에 붙는다. 텍스트 상자를 만들고 아무것도 치지 않으면 빈 상자가 남는다.
- 글이 많아 화면에서 줄여 그린 개체 틀은 파일에 배율(`fontScale`)을 적지 않아 PowerPoint 에서 넘친다.
- 슬라이드 쇼에서 마우스로 누른 뒤에는 Space 가 듣지 않는다(Enter · → · PageDown 은 된다). 슬라이드 목록의 PageDown 은 마지막 슬라이드로 간다.
- Ctrl+끌기 복사(Alt+끌기로 된다) · Ctrl+G(Ctrl+Alt+G) · 슬라이드 목록의 Ctrl+D 가 없다.
- 레이아웃 · 도형 · 기호 · 다이어그램 묶음의 이름, 찾기 결과 문구, 차트의 "Series 1" · "Q1", 머리글 및 바닥글의 날짜 형식은 영어다. 인쇄 용지는 Letter 로 시작한다.

## 저장 계약에서 이 앱이 하는 일

- `saveAs: false, export: false` 는 **페이지가 준 파일이거나 이 창에서 한 번 저장된 이름**이고, 앱이 그 형식을 쓸 수 있을 때만 보낸다
  (.pptx · .potx · .ppsx · .deckcraft).
- 새 프레젠테이션의 첫 저장 · 다른 이름으로 저장 · 가져온 형식(.ppt · .pps · .pot · .pptm · .txt · .md · .rtf) · 손상돼 복구한 사본은 `saveAs: true`.
- `gpv:saved { name }` 을 받아야 저장된 것이다. 그때까지 문서는 "저장 안 됨"이고, "저장"으로 답한 새로 만들기 · 닫기 · 다른 파일 열기도 그때 넘어간다. 저장이 나가 있는
  동안의 새로 만들기는 묻지 않고 기다린다. 알림 줄의 "다시 시도"로 늦게 성공한 저장도 그 저장이 담은 상태만큼 인정한다.
- 창에는 문서가 하나다. 새로 만들기 · 서식 파일 · 견본 · 끌어다 놓은 파일 · 페이지가 보낸 파일은 열린 것을 대신하고, 저장 안 된 변경이 있으면 먼저 묻는다.
  페이지가 주지 않은 문서는 이 창에서 이미 쓴 이름을 갖지 않는다(`이름 (2).pptx`).
- `gpv:unsaved { name }`: 기다리던 새로 만들기 · 닫기를 그만두고 문서를 그대로 둔다. 파일 이름은 저장된 뒤에야 바뀌므로 취소한 다른 이름으로 저장 뒤의 Ctrl+S 는 원래 파일로 간다.
- `gpv:replaced`: 창의 문서가 새 문서 · 서식 파일 · 견본 · 끌어다 놓은 파일로 바뀌었거나 닫혔을 때, 그리고 페이지가 보낸 파일을 읽지 못했거나 사용자가 취소해 창에 없을 때 보낸다.
- 모든 슬라이드를 그림으로 내보내면 .zip 하나로 보낸다 — 페이지가 파일마다 위치를 묻기 때문이다.
- 소리 · 영상은 재생하지 못한다. 바이트는 그대로 지나간다.

## 빌드 도구와 설정

2026-12-22 Windows 11 개발기에서 확인한 판:

| 도구 | 판 |
|---|---|
| Rust | 1.97.1 (업스트림 `rust-version = "1.95"`), 타깃 `wasm32-unknown-unknown` |
| wasm-bindgen-cli | 0.2.129 |
| binaryen(wasm-opt) | version_134.a |
| Node.js | 22.20.0 |

`opt-level=z` · fat LTO · codegen-units 1 · panic=abort(build.mjs 기본값) 그대로다. 빌드 PC 의 경로는 build.mjs 가 지운다.

`crates/i18n/data/dates.postcard` 는 `icu4x-datagen` 2.3.0(CLDR 48.2.1), `crates/ui-egui/fonts/line-face.ttf` 는 fontTools 로 만들었다. 만드는 스크립트가 옆에 있다.

## 크기 (2026-12-22)

| 단계 | 크기 |
|---|---|
| glow 로 바꾸고 코덱을 뺀 것 | wasm-opt 27.38MB · brotli 7.21MB |
| egui 글꼴(Ubuntu · Hack) 제거 | 26.79MB · 6.89MB |
| Inter 제거, 정렬 자료 · Brotli 해독기 제거, 날짜 한 · 영만 | 25.12MB · 6.19MB |
| 옛 문자셋 표 제거 | 24.86MB · 6.06MB |
| 패치 0001~0006 | wasm-opt 24.33MB · 5.99MB |
| 패치 0001~0010 + craft-libs 패치 둘, 함수를 이름순으로 놓는 build.mjs | wasm-opt 24.37MB · 5.90MB |
| **지금**(패치 0013 까지, 2026-12-23) | wasm-opt 24.45MB · brotli **5.93MB** · app.js 96KB |

남은 것 중 큰 것은 craft-ui 계약 런타임이다(rustc 결과 코드의 약 40%). 목록 · 표 · 타일을 쓰는 형식마다 통째로 다시 컴파일돼서, 화면 코드의 키 형식을 `usize` ·
`u64` 로 모은 것만으로 0.2MB 쯤 줄었다. Sheetvisor 와 달리 화면 전체가 craft-ui 위에 있어 걷어낼 수 없다.

## 라이선스 검토 (2026-12-22)

- `license-inventory.mjs` 의 `nativePackages`(워크스페이스 피처를 합친 상한) 363개 중 허용 목록 밖은 셋이고 **셋 다 WASM 에 들어가지 않는다**:
  `epaint_default_fonts` 0.37.0(`… AND OFL-1.1 AND Ubuntu-font-1.0`)은 craft-ui 빌드 스크립트의 의존성인데, 그 글꼴을 읽는 함수를 웹 판이 부르지 않아 LTO 가
  뺀다(완성된 WASM 에서 글꼴 바이트를 찾아 없음을 확인). `webpki-roots` 1.0.12 · `webpki-root-certs` 1.0.11(CDLA-Permissive-2.0)은 업데이트 확인용이라 웹 판에
  컴파일되지 않는다(`cargo tree -i … --target wasm32-unknown-unknown` 이 비어 있다). 실제로 빌드되는 것은 294개다.
- MPL-2.0 크레이트는 없다. `self_cell` 은 `Apache-2.0 OR GPL-2.0-only` 이고 Apache-2.0 을 고른다.
- 코드가 아닌 것으로 WASM 에 들어가는 것(의존성 폴더의 파일을 하나씩 WASM 에서 찾아 확인):

| 무엇 | 출처 | 라이선스 |
|---|---|---|
| 화면 아이콘 SVG 네 벌 | craft-ui `icons/`: Phosphor 2.0.8 · Tabler 3.50.0 · Lucide 1.63.0 · Carbon 11.91.0 | MIT · MIT · ISC(+Feather MIT) · Apache-2.0 — `licences/`, `noticeSections` 로 고지에 싣는다 |
| 삽입 › 아이콘의 경로 | DeckCraft `icon_data.rs`(Lucide 1.56.0) | ISC(+Feather MIT) — 위와 같은 파일 |
| 날짜 · 숫자 · 복수형 자료 | Unicode CLDR 48.2.1(ICU4X 가 만든 것) | Unicode-3.0(ICU 크레이트의 LICENSE 로 실린다) |
| 도형 글상자 식 | craft-libs(ECMA-376 `presetShapeDefinitions` 의 식) | MIT OR Apache-2.0 |
| 색 테마 12벌 · 크기표 | craft-libs `craft-theme` | MIT OR Apache-2.0. 하나의 이름이 "ArtCraft" 인데 고르는 화면이 없어 보이지 않는다(`knownMarks`) |
| 영어 유의어 사전 | DeckCraft `thesaurus.txt`(직접 쓴 것) | MIT OR Apache-2.0 |
| 프레젠테이션 테마 · 서식 파일 · 견본 | DeckCraft(코드로 만든다) | MIT OR Apache-2.0 |
| `line-face.ttf`(글자 없음, 줄 높이만) · 한국어 문구 | 우리 것 / craft-i18n | MIT / MIT OR Apache-2.0 |
| ICC 프로필 넷(sGrey · sRGB, 각 v2 · v4) | krilla(PDF 쓰기) | CC0-1.0 — `THIRD_PARTY_NOTICES.txt` 에 있다 |

- 글꼴 · 맞춤법 사전 · 하이픈 자료 · 앱 아이콘 PNG 는 들어가지 않는다.
