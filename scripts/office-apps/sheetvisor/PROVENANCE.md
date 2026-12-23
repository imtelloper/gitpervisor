# Sheetvisor — 출처 기록

Sheetvisor 는 오픈소스 GridCraft 의 **웹 판(`apps/gridcraft-web`)** 을 고쳐 WASM 으로 빌드한 것이다. 우리 창의 페이지(`src-tauri/office-page/`)가
호스트이고, 계약과 규칙은 `../README.md` 에 있다. 빌드는 `../build.mjs` 가 재현한다.

- 라이선스 선택: GridCraft 는 `MIT OR Apache-2.0` 이고 우리는 **MIT** 를 고른다.
- 화면에 보이는 이름은 Sheetvisor 다. 호스트 메시지(`gridcraft:*`) · 저장소 키 · 통합 문서 안의 숨은 이름("GridCraft data") · 네임스페이스는 호환을 위해
  그대로 둔다.

## 업스트림 저장소와 고정 커밋

| 저장소 | 커밋 | 쓰는 방식 |
|---|---|---|
| https://github.com/storytold/gridcraft | `fc9fd456b70041e7beced6d295085b83349c3ea3` (v0.20.0) | 소스를 받아 `patches/` 를 차례로 건 뒤 `-p gridcraft-web` 만 빌드한다 |
| https://github.com/storytold/craft-libs | `8fa4db64a9bb943520259ea95331a303ba788f21` | cargo git 의존성. 고치지 않는다. 웹 판에 남는 것은 18개(파일 형식 쪽과 craft-web-api, 그 안의 hayro-jbig2)다 |
| https://github.com/storytold/egui | `b9770908e0f304896f9658d239a7b29cf8af1564` | cargo git 의존성(egui 포크, `[patch]`). 고치지 않는다 |
| https://github.com/storytold/winit | `a517b3846ee8457d84ee4975110bfda6797c44dc` | Cargo.lock 에 고정돼 있을 뿐 웹 판에는 컴파일되지 않는다 |
| https://github.com/storytold/winprint.rs · https://github.com/storytold/vectorcraft | `64e7afd…` · `8ae097e…` / `6b3a6b8…` | 위와 같다(네이티브 판 전용) |
| https://github.com/storytold/craft-fonts · craft-i18n | — | **쓰지 않는다**(`CRAFT_FONTS_DIR` 을 없는 경로로 덮는다. 이 판의 번역은 Rust 표다) |

## 패치

번호순으로 `git apply` 한다. 0001→0019 를 다 걸면 트리가 `a848802a3af2c76999b774067ed9e6992ef4f49c` 가 된다(build.mjs 가 대조한다). 각 단계마다
`cargo check -p gridcraft-web --target wasm32-unknown-unknown` 이 통과한다. 머리 주석에 영어로 무엇 · 왜를 적었다.

| 패치 | 고친 곳 | 내용 |
|---|---|---|
| `0001-brand.patch` | `crates/ui-egui/src/{channel,framework,dialogs,dialogs/about,app/*,grid/*,backstage,…}.rs`, `crates/{engine,xlsx,model,pdf,functions}` 의 문구 | ArtCraft 이름 · 링크 · Discord · 기여자/모델 목록 제거, About 에 "Based on GridCraft, MIT OR Apache-2.0" + 저장소 주소. 실행 중인 앱을 부르는 문구와 파일에 적는 프로그램 이름은 Sheetvisor |
| `0002-small-web-build.patch` | `apps/gridcraft-web/{Cargo.toml,src/web.rs}`, `crates/ui-egui/{Cargo.toml,src/lib.rs,src/framework_web.rs(새),src/printing_web.rs(새),src/i18n.rs,…}`, `crates/engine/src/sample.rs`, `Cargo.lock`(eframe 에 glow 한 줄) | wgpu → glow, wasm32 에서 craft-ui 계열 제거, 내장 글꼴 0개, 한국어 · 영어만, 견본 문서 하나(0012 에서 마저 뺐다), 페이지에서 못 쓰는 메뉴(업데이트 · 에이전트 · 맞춤법 · 자동 저장) 숨김 |
| `0003-csv-in-place.patch` | `crates/model/src/spelling.rs`(새), `crates/xlsx/src/{csv,lib}.rs`, `crates/engine/src/io.rs`, `apps/gridcraft-web/src/text_file.rs`(새) | CSV 를 제자리에 저장할 때 앞자리 0 · BOM · 줄 끝 · CP949 를 보존한다. 값의 표기를 적어 두던 표(`spelling.rs`)는 0007 이 대신한다 |
| `0004-system-fonts.patch` | `apps/gridcraft-web/src/page.rs`(새), `crates/ui-egui/src/{fonts,fonts_host(새),theme/font_setup,app/fonts}.rs`, `crates/pdf/src/arabic.rs` | `gpvOffice`(언어 · 테마 · uiFonts)와 `queryLocalFonts()`. 문서 글꼴은 쓰인 굵기 · 기울임만 그때 읽는다. PDF 의 한글은 uiFonts 의 윤곽으로 심는다(업스트림은 한글이 없는 Adobe-GB1 비내장 글꼴이라 빈칸이 된다) |
| `0005-host-keeps-the-files.patch` | `crates/ui-egui/src/app/hosted.rs`(새), `crates/engine/src/{lib,cmd/file}.rs`, `apps/gridcraft-web/src/host.rs`, `crates/ui-egui/src/{services,backstage,ribbon/title_bar,app/{files,quit,print,commands}}.rs`, `Cargo.lock`(craft-web-host 빠짐) | 창 하나에 문서 하나, `saveAs` · `export`, `gpv:pick`, `gpv:unsaved`, 인쇄 대신 PDF. 업스트림 main 의 `saveAs` 전달(`host_save.rs`)은 이 안에 다른 꼴로 들어 있다 |
| `0006-korean-interface.patch` | `crates/ui-egui/src/i18n/ko_more.rs`(새) 외 리본 · 대화상자 · 창 | 한국어 1,268개를 더하고(기존 `ko.rs` 644개), 영어로 박혀 있던 글자를 번역 함수로 보낸다 |
| `0007-text-files-byte-for-byte.patch` | `crates/model/src/text_source.rs`(새), `crates/xlsx/src/{csv,csv_in_place(새)}.rs`, `crates/engine/src/{io,cmd/file}.rs`, `apps/gridcraft-web/src/text_file.rs` | CSV · TSV · TXT 는 고친 칸 말고는 **바이트까지 그대로** 저장한다(아래 「CSV」). 시트 한도를 넘는 파일은 원본에 저장하지 않는다 |
| `0008-keep-drawing-objects.patch` | `crates/xlsx/src/{kept_objects(새),drawing,passthrough/*}.rs`, `crates/model/src/preserved.rs` | 그림 · 도형 · 그룹 · SmartArt · 연결선을 원본 XML 과 딸린 부품째 들고 있다가 그대로 쓴다. 바뀐 것(위치 · 글 · 채우기 · 윤곽선 · 회전)만 갈아 끼운다 |
| `0009-keep-rich-text-and-fills.patch` | `crates/model/src/rich_text.rs`(새), `crates/xlsx/src/{styles,xml,write,sheet_write}.rs` | 셀 안의 부분 서식, 그라데이션 채우기 보존. 배경이 자동인 무늬가 Excel 에서 검게 되던 것 |
| `0010-page-setup-as-stated.patch` | `crates/model/src/{paper,features/print}.rs`, `crates/xlsx/src/{sheet_read,sheet_write}.rs` | 원본에 `pageSetup` 이 없으면 쓰지 않는다. 웹 판의 기본 용지는 A4 |
| `0011-keep-scenarios-charts-theme-and-names.patch` | `crates/xlsx/src/{sheet_write,styles,tables,write}.rs`, `crates/xlsx/src/passthrough/*` | 시나리오, 피벗 차트 · 2016 차트의 원본 부품, 테마 부품, 데이터 막대의 2010 설정, 만든 날짜, 기본 제공 셀 스타일(`builtinId`) |
| `0012-confirmed-saves-and-file-messages.patch` | `crates/ui-egui/src/{app/{hosted,files,quit},grid/{keyboard,cell_paint},i18n/ko_messages(새)}.rs`, `apps/gridcraft-web/src/host.rs` | `gpv:saved` · `gpv:replaced`, 셀 편집 중(한글 조합 중 포함)의 Ctrl+S · F12, 파일 알림의 한국어, 느린 프레임에 겹친 키가 사라지던 것, 영어 견본 문서 제거 |
| `0013-keys-in-the-order-typed.patch` | `crates/ui-egui/src/app/{keystrokes(새),keystrokes/tests(새),composition(새),fonts,clipboard,input,hosted}.rs`, `crates/ui-egui/src/{app,formula_bar,dialogs/show,services,grid/{keyboard,quadrant},i18n/ko_messages}.rs`, `apps/gridcraft-web/src/{host,text_file}.rs` | 한 프레임에 입력 한 걸음만 넘기고 나머지는 다음 프레임으로 미룬다(아래 「입력 순서」). 저장을 묻는 창의 Enter 는 "저장"이다. UTF-8 로 바뀌어 저장될 때의 알림, 수식 오류의 한국어, 줄바꿈 셀 첫 줄 위쪽이 잘리던 것 |
| `0014-originals-follow-their-cells.patch` | `crates/xlsx/src/passthrough/{kept_refs(새),read,rebase,write}.rs`, `crates/xlsx/src/{controls,sheet_read,sheet_write,styles}.rs`, `crates/model/src/{preserved,workbook,features,sheet,style}.rs` | 행 · 열을 넣고 빼거나 시트 이름을 바꿔도 차트 · 차트 시트의 원본 XML 에서 **참조만** 고친다. 확인란 같은 원본 컨트롤 · 포함된 개체의 위치와 연결된 셀, 스파크라인 설정 · 색 · 묶음, `quotePrefix`, 스핀 단추의 `page` |
| `0015-print-text-past-the-last-column.patch` | `crates/engine/src/cmd/print/{text,layout,draw}.rs` | 마지막 열을 지나 이어지는 글을 PDF 에서 자르지 않는다(인쇄 영역을 정하지 않은 시트). 쪽을 넘는 글은 다음 쪽에 이어진다 |
| `0016-paste-what-the-clipboard-holds.patch` | `apps/gridcraft-web/src/clipboard.rs`(새), `crates/engine/src/{clip_html,cmd/edit/{paste_text(새),clipboard,paste_special},cmd/sheet}.rs`, `crates/ui-egui/src/{services,app/{clipboard,keystrokes},dialogs/show,ribbon/controls,i18n/ko_messages}.rs`, `crates/pdf/src/arabic.rs` | 리본 [붙여넣기] · 그 메뉴 · 우클릭 메뉴 · 선택하여 붙여넣기가 시스템 클립보드의 글 · HTML 표 · 그림을 붙여넣는다(아래 「붙여넣기」). PDF 에 심는 글꼴 이름을 중립으로 |
| `0017-everyday-work-loses-nothing.patch` | `crates/engine/src/{fill,cmd/{sheet,format,data/sort,insert/table,edit/{fill,cell,paste_special,paste_text}}}.rs`, `crates/{formula/src/adjust,calc/src/recalc,core/src/{date,parse,region},numfmt/src/{calendar,parse,render},chart/src/render}.rs`, `crates/ui-egui/src/{macro_ui,ribbon,panes,fonts,keymap,app/{commands,keystrokes,input},grid/{editor,interact,keyboard},dialogs/{find,sort_dialog,format_cells},ribbon/{controls,home},i18n/*}.rs`, `*/tests/everyday.rs`(새) | 하루치 사무 작업에서 말없이 사라지던 것과 한국어 날짜 · 금액(아래 「일상 작업」) |
| `0018-print-as-wide-as-shown.patch` | `crates/engine/src/cmd/print/cell_fonts.rs`(새), `crates/engine/src/{cmd/print/{text,draw,layout,objects},cmd/print,paper,fill}.rs`, `crates/pdf/src/lib.rs`, `crates/ui-egui/src/{app/editing,widgets,paper_view}.rs` | 화면에 다 보이는 날짜 · 금액이 PDF 에서 `########` 가 되던 것(아래 「인쇄의 글자 폭」), 다른 시트를 가리키던 수식을 취소하면 시작한 시트로 돌아오기, 빠른 채우기가 빈 머리글 칸에 쓰던 것, 바뀐 것이 없는 실행 취소 단계 |
| `0019-columns-as-wide-as-excel.patch` | `crates/model/src/digit_width.rs`(새), `crates/engine/src/number_room.rs`(새), `crates/xlsx/src/{tables,sheet_read,sheet_write,styles,read,xls}.rs`, `crates/engine/src/{cmd/print/{text,cell_fonts},cmd/format/sizes,display}.rs`, `crates/ui-egui/src/grid/{quadrant,cell_paint}.rs`, `crates/numfmt/src/render.rs` | Excel 이 다 보여 주는 날짜 · 금액이 `####` 가 되던 것(아래 「열 너비와 ####」), 저장해도 열 너비가 그대로, 한국어 화면의 기본 날짜 서식 |

한국어: v0.20.0 은 리본 문자열(버튼 · 툴팁 · 메뉴 항목) 582개 가운데 279개(48%)가 영어였다. 지금 리본에서 영어로 남는 것은 웹 판이 숨기는 항목뿐이다.
가져오기 알림 · 열기 오류 · 암호 문구는 0012 의 표(`ko_messages.rs`)로 옮긴다. 함수 설명과 그 밖의 엔진 오류 문구는 아직 영어다.

## 저장 계약에서 이 앱이 하는 일

- `saveAs: false, export: false` 는 **페이지가 준 파일이거나 이 창에서 한 번 저장된 이름**이고, 내용 형식이 이름과 맞을 때만 보낸다.
- 새 통합 문서의 첫 저장 · 다른 이름으로 저장 · 가져온 형식(.xls · .xlsb · .ods · .slk) · 암호를 푼 문서 · 읽기 전용으로 연 문서는 `saveAs: true`.
- 페이지가 주지 않은 문서는 이 창에서 이미 쓴 이름을 갖지 않는다(`Book2`, `이름 (2).xlsx`).
- 시트 한도(1,048,576행 · 16,384열 · 셀당 32,767자)를 넘어 잘린 텍스트 파일과, 확장자만 .csv 인 웹 페이지는 저장할 파일이 없다 — 무엇이 빠졌는지
  알리고 `saveAs: true` 로 새 파일을 묻는다.
- `gpv:saved { name }` · `gpv:unsaved { name }`: 저장마다 페이지가 하나를 보낸다. 저장이 디스크에 닿기 전에는 그 문서를 버리는 명령(새로 만들기 · 열기 ·
  닫기)이 기다리고, `gpv:unsaved` 면 질문하기 전으로 돌아간다. 페이지가 실패한 저장을 나중에 다시 성공시킨 것도 알아본다.
- `gpv:replaced`: 새 통합 문서 · 끌어다 놓은 파일 · 닫기 뒤의 빈 문서, 그리고 **페이지가 준 파일을 열지 못했을 때**(손상 · 암호 취소) 보낸다.
- 셀 · 수식 입력줄 · 텍스트 상자에 입력 중이거나 한글을 조합하는 중이면 `dirty` 다.

## 입력 순서

3만 행 문서를 저장하거나 여는 동안은 한 프레임이 1초 가까이 걸리고, 그동안 누른 키가 다음 프레임에 한꺼번에 온다. 격자 · 셀 편집기 · 리본은 저마다 그
프레임의 이벤트에서 자기 키를 **찾아** 쓰므로 Enter 가 앞의 숫자보다 먼저 듣거나 숫자마다 셀이 바뀌어 아래 셀을 덮어썼다. `keystrokes.rs` 가 `raw_input_hook`
에서 한 프레임에 **한 걸음**만 넘긴다 — 규칙은 하나다: 통합 문서에 남는 것은 이벤트의 순서에만 달리고, 이벤트가 프레임에 어떻게 나뉘는지에는 달리지 않는다.

- 한 걸음은 키 하나(그 키가 친 글자 · 복사 · 붙여넣기까지), 입력기가 조합하는 글자 하나, 마우스 단추를 누르거나 떼는 것 하나다. 격자에서 누르고 있는 화살표만
  묶는다(손을 뗀 뒤에도 달리지 않게).
- Shift · Ctrl · 창의 포커스가 바뀌면 거기서 새 걸음이 시작된다. 기다리던 Enter 가 다음 낱말의 Shift 를 만나 Shift+Enter 가 되고 앞 셀을 덮어쓰던 것이 이것이었다.
- 방금 열린 것(셀 편집기 · 대화상자 · 목록)은 한 번 그려져 키보드를 받은 뒤에 키를 받는다. 저장 키 뒤에 친 것은 저장이 끝난 뒤에 들어간다.
- **한글 조합을 앱이 끊지 않는다**(`../README.md` 의 규칙). 프레임의 출력을 마지막에 보는 egui 플러그인 하나(`composition.rs`)가 맡는다: `ime` 이 비면 마지막 것, 없으면 고른 셀의
  자리로 채우고, 브라우저가 조합하는 동안에는 `should_interrupt_composition` 을 지운다. 전에는 글꼴이 들어와 그리지 않은 프레임이나 리본 단추가 초점을 가진 프레임마다 eframe 이
  입력칸의 초점을 빼서 서울이 ㅜㄹ · 울이 됐다. 일부러 끝내는 곳은 하나다: 조합 중의 Ctrl+S · F12 는 글자를 통째로 넘기고 나서 저장한다(`host.rs`).
- 조합 중에 다른 셀을 누르면 브라우저가 누름을 먼저, 끝난 글자를 그다음에 알린다. 글자를 누름 앞으로 옮겨 치던 셀에 남긴다. 글자가 두 프레임 안에 안 오면(터치) 기다리지 않는다.
- Ctrl+C · Ctrl+X 가 아직 기다리는데 누른 Ctrl+V 는 브라우저가 그때 읽은 옛 클립보드를 들고 온다. 복사가 처리되면 기다리던 붙여넣기를 복사한 글로 바꾼다.
- 글꼴이 들어온 프레임은 그리지 않는데, 그 한 프레임에 egui 가 셀 편집기의 초점을 거둬 화살표가 셀을 떠나지 않게 되고(첫 굵게 직후), 조합하던 글자가 두 번 들어가고, 누르고 있던
  단추의 클릭이 사라졌다. 새 글꼴은 누른 것 · 조합 · 알림 상자가 없는 프레임까지 기다리고(`app/fonts.rs`), 초점은 그대로 둔다.
- `keystrokes/tests.rs` 가 같은 입력(영문 대문자 · 한글 조합 · Enter/Tab/화살표/Ctrl+B/Delete/F2/Esc · 클릭 · 끌기 · 창 전환)을 이벤트마다 한 프레임으로 한 번, 한 프레임에
  몰아서 한 번 쳐 보고 통합 문서 · 선택이 같은지 본다. 고정 씨앗의 무작위 300줄을 포함하고, 넷 중 하나는 글꼴이 아무 프레임에나 들어오게 하고 한 번 더 친다. 프레임마다 `ime` 이 있는지, 조합이 끊기지 않는지도 본다. 예외 하나: 셀 편집기 안의 Ctrl+Z 는 egui 가 시계로 묶으므로(1초) 순서만으로 정해지지 않는다.
- 확인(2026-12-23, 최종 빌드, 헤드리스 Edge, CPU 1배 · 1/4): 입력기를 흉내 낸 스크립트를 빈 문서 · 3만 행 문서의 저장 도중에 돌려 끊긴 조합 0, 잘못 들어간 셀 0. 실제 Windows 입력기와
  macOS · Linux 웹뷰로는 재지 않았다.

## 붙여넣기

업스트림 웹 판의 리본 · 메뉴 · 대화상자는 이 창에서 복사한 셀만 붙여넣었고(다른 프로그램의 것은 "Nothing to paste."), Ctrl+V 는 eframe 이 글자만 알려 주어 HTML 표 · 그림이 빠졌다.

- **리본 · 메뉴 · 대화상자 · 키 팁**: `navigator.clipboard.read()` 로 읽는다. 답이 나중에 오므로 그때까지 붙여넣기와 **뒤에 친 입력을 함께 붙들어 둔다**(`app/clipboard.rs`, 「입력 순서」의 규칙).
  거절하거나 8초 안에 답이 없으면 Ctrl+V 를 쓰라고 알린다. HTML 은 `unsanitized` 로 청한다 — 브라우저가 다듬으면 Excel 이 적어 둔 숫자 · 서식이 사라진다. 글로만 읽는다.
- **Ctrl+V**: 브라우저의 `paste` 이벤트를 캡처 단계에서 먼저 받아 HTML 과 그림을 챙기고, 글이 없는 붙여넣기도 큐에 넣는다.
- 이 앱이 복사한 것인지는 글로 가린다(줄 끝 CRLF/LF 는 무시). 맞으면 셀로(수식 · 서식 · 행/열 바꿈), 아니면 글로 붙여넣는다. 방금 한 복사가 아직 클립보드로 가는 중이면 기다린다.
- 다른 프로그램의 글도 값 · 수식 · 행/열 바꿈 · 연산 · 내용 있는 셀만으로 붙여넣는다. 셀 서식은 그대로 두고, 날짜 · 통화는 표시 형식만 붙는다. **서식 붙여넣기**는 HTML 표의 굵게 · 기울임 · 밑줄 ·
  취소선 · 글자색 · 배경 · 맞춤 · 표시 형식만 옮긴다(글꼴 이름 · 크기 · 테두리는 아니다). 글만 있으면 붙여넣을 서식이 없다고 알린다.
- 그림은 PNG · JPEG 만, [붙여넣기]와 "모두"로만. 셀을 편집하는 중에는 글이 커서 자리에 들어간다.
- **잘라내기**: 붙여넣을 때까지 셀은 제자리에 있고, 값 · 서식 · 행/열 바꿈은 거절한다. 그 사이에 잘라낸 칸에 단 메모 · 링크 · 병합도 친 값과 함께 옮긴다(전에는 메모 · 링크 · 병합이 사라졌다). 앞에 시트를 넣어도 찾고, 실행 취소 · 다시
  실행 뒤에는 자리가 바뀌었을 수 있어 복사로 붙여넣는다. 시트를 벗어나는 붙여넣기는 거절한다(전에는 넘친 글이 버려졌다).
- 확인(2026-12-23, 최종 빌드, 헤드리스 Edge, 메모리 안의 대역 클립보드): 붙여넣는 길 9개 × 클립보드 내용 4가지, 그림, 잘라내기 길 6쌍. **실제 시스템 클립보드 · WebView2 창 · macOS/Linux 웹뷰로는 재지 않았다.**

## 일상 작업

데이터를 바꾸는 명령은 **보이지 않는 것을 지우거나 덮지 않는다.** 잃을 것이 있으면 엔진이 `EngineError::Confirm` 을 돌려주고 화면이 묻는다(`app/commands.rs` 의 `run`).

- **필터로 숨은 행**은 행 삭제 · 채우기 핸들 · 계열 채우기 · 빠른 채우기가 건드리지 않고, 정렬은 보이는 행끼리만 한다. 숨은 행의 일부 셀만 밀어 지우는 것은 거절한다(손으로 숨긴 행은 Excel 처럼 지운다).
- **목록의 일부 열만 골라 정렬**하면 선택을 넓힐지 묻는다. Enter 는 넓히기다. **값이 여럿인 셀 병합**도 먼저 묻고, 값이 하나면 왼쪽 위로 옮겨 남긴다.
- **표의 요약 행**은 바로 아래 행을 밀어 내린다. 병합된 셀이나 다른 표가 찢어지면 거절한다.
- **병합된 셀에 붙여넣기**: 셀 하나는 왼쪽 위에만 들어간다. 셀 묶음은 병합을 풀고 들어가고, 값만 붙여넣어 가려질 값이 있으면 거절한다.
- **다른 시트를 가리키는 수식**: 편집기를 그 시트에서도 그리지 않은 채 두어 키보드를 잃지 않는다. **차트 제목**을 두 번 누르면 창의 제목 칸이 키보드를 받고, 차트를 고른 동안 친 글자는 셀에
  들어가지 않는다.
- **시계**는 PC 의 현지 시각이다(TODAY · NOW · Ctrl+; · Ctrl+Shift+; · 머리글). 문서에 적는 만든 날짜는 UTC 그대로다.
- **한국어 서식**: `aaa` · `aaaa`, `[$-412]` 의 요일 · 월 · 오전/오후. `[$-F800]` · `[$-F400]`(시스템의 긴 날짜 · 시각)은 화면 언어를 따른다. 웹에서는 시스템 지역을 알 수 없어
  화면 언어가 대신한다(`core::region::korean_interface`): 26/12/24 를 연 · 월 · 일로 읽고, 통화는 소수점 없는 ₩, 날짜는 yyyy-mm-dd 가 기본이다. `2026년 1월 5일` · `12월 30일` · `오전 9:30` · `₩24,000` 은
  화면 언어와 상관없이 값이 된다.
- 열 너비를 손으로 정하지 않았으면 친 숫자 · 날짜에 맞춰 넓어진다. Ctrl+휠은 한 칸에 10%, 리본은 두 번 눌러야 접힌다.
- 확인(2026-12-23, 최종 빌드, 헤드리스 Edge): 위 항목을 화면에서 하나씩 되풀이했다. 시계는 서울 · 뉴욕 · 콜카타 시간대로, 필터 아래 삭제는 3만 행 목록으로도 쟀다. 입력 스크립트 34개에서 끊긴 조합은
  1,466번 가운데 0번, CSV 27개는 바이트까지 같고, Excel 문서에서 사라진 것은 슬라이서뿐이다. 실제 입력기 · WebView2 창 · macOS/Linux 웹뷰로는 재지 않았다.

- 다른 시트를 가리키던 수식을 Esc 나 입력줄의 X 로 취소하면 시작한 시트와 셀로 돌아온다(전에는 가리키던 시트의 A1 에 남아 다음 글이 A1 을 덮었다). 빠른 채우기는 목록 첫 행의
  빈 칸(머리글 자리)에 쓰지 않는다. 값이 그대로인 입력칸은 실행 취소 단계를 남기지 않는다(차트 제목을 바꾼 뒤 첫 Ctrl+Z 가 듣지 않는 것처럼 보였다).

### 인쇄의 글자 폭

PDF 는 영문 · 숫자를 표준 글꼴(Helvetica · Times · Courier)로 적는데, 열 너비는 셀의 글꼴에 맞춰져 있다. Helvetica 가 새 문서의 Calibri 보다 넓어 화면에 다 보이는 날짜 · 시각 · 금액이 `########`, 123456789 가
`1.23E+08` 로 찍혔다. 이제 화면이 그 셀을 그리는 글꼴로 폭을 재고(`cmd/print/cell_fonts.rs` → `Session::text_width`), 표준 글꼴이 더 넓으면 그 폭으로 **좁혀서** 적는다.

- 같은 폭을 쓰는 곳: `####` 과 일반 서식의 반올림, 줄 바꿈, 맞춤, 밑줄, 옆 칸으로 이어지는 글과 그래서 정해지는 인쇄 범위, 텍스트 상자, 페이지 레이아웃 보기. 머리글 · 바닥글 · 행/열 머리글 · 차트의 글자는 처음부터
  표준 글꼴로 재고 그리므로 그대로다.
- 글자 모양은 여전히 표준 글꼴이다(한글만 OS 글꼴의 윤곽). 셀의 글꼴이 표준 글꼴보다 넓으면 늘리지 않는다. 정말 좁은 열은 화면처럼 `####` 이다.
- 확인(2026-12-23, 최종 빌드, 헤드리스 Edge): 날짜 · 거래처 · 금액 목록을 붙여넣고 또 쳐서, 낱개 값 8가지, 글꼴 5가지(보통 · 굵게)의 PDF 에서 글을 뽑아 대조했다. 줄 바꿈은 Calibri · 맑은 고딕 · Arial 의 한영 섞인 글로
  화면과 견주었다. 3만 행 × 10열(1,306쪽)은 9초로 전과 같다. 입력 스크립트 34개를 다시 돌려 끊긴 조합은 1,466번 가운데 0번, Excel 문서에서 사라진 것은 슬라이서뿐이다. PDF 는 MuPDF 로만 읽었다(실제 프린터 · 다른 뷰어로는 재지 않았다).

### 열 너비와 ####

Excel 의 열 너비는 **표준 스타일 글꼴의 숫자 몇 개**인가로 적혀 있다(ECMA-376 18.3.1.13). 업스트림은 어느 글꼴이든 7px(Calibri 11)로 세어, 한국어 Excel 이 만든 문서(맑은 고딕 11 은 8px)의 모든 열이
8분의 1 좁았고 날짜 · 금액이 거의 다 `####`, 긴 번호가 `2.03E+09` 였다.

- `digit_width.rs` 의 표가 흔한 기본 글꼴의 숫자 폭을 **수치로만** 갖고 있다(글꼴 데이터는 없다). Windows 의 GDI 로 96 dpi 에서 쟀고, 같은 방법으로 잰 144 dpi 값이 설치된 Excel 16 과 글꼴 17종 × 크기 7가지에서 모두
  같다. 표에 없는 글꼴은 크기에 비례한 7px 이다. .xlsx · .xls · .slk 읽기, 쓰기, 새 시트, 열 너비 대화상자, CELL("width") 가 함께 쓴다.
- **파일에 적힌 너비 숫자는 그대로 되돌려 쓴다**(`LineInfo::stated_width`, `defaultColWidth`, `baseColWidth`). 화면에서 너비를 바꾼 열만 새로 센다. 전에는 px 로 반올림한 값을 써서 다른 배율의 Excel 에서 열이 조금씩 달라졌다.
- `number_room.rs` 가 `####` 을 정한다. 화면(모든 확대 비율)과 PDF 가 100% 크기에서 같은 규칙을 쓴다. Excel 은 글자를 화면 픽셀에 맞춰 놓아 숫자가 윤곽선보다 좁다(Calibri 11: 7px, 윤곽은 7.43px). 그래서 조금 넘치는 수는
  셀의 여백을 쓰고, 그래도 넘치면 글자 사이를 좁혀 그린다(최대 13%, 작은 크기에 비트맵이 든 굴림 · 돋움 · 바탕 · 궁서는 그만큼 더). 그보다 좁으면 `####` 이다.
- 일반 서식은 Excel 처럼 글자마다 숫자 폭으로 세어 반올림하고, 정수의 모든 자리가 들어가면 `E+` 로 바꾸지 않는다. 숫자는 "텍스트 줄 바꿈"이 켜져 있어도 줄이 나뉘지 않고, 45° 이상 돌린 숫자는 행 높이로 잰다.
- **기본 제공 서식**(파일에 번호만 적힌다)은 한국어 화면에서 한국어 Excel 처럼 보인다: 14 → `2026-12-24`, 22 → `2026-12-24 10:30`, 18 → `10:30 오전`, 37~41 · 43 은 괄호 대신 빼기. 저장되는 번호는 그대로다. TEXT 함수는 적힌 대로 한다.
  27~36 · 50~58(동아시아 날짜)은 일반 서식으로 읽어 숫자로 보이고 저장하면 사라지던 것이다.
- 확인(2026-12-23, 최종 빌드, 헤드리스 Edge): Excel 16 으로 만든 장부 10개(맑은 고딕 · 돋움 · 굴림 · Arial 의 10 · 11pt, Calibri · 바탕 11pt. 맞춘 열 한 장과 너비를 건드리지 않은 열 한 장, 날짜 · 시각 · ₩ 금액 · 음수 · 백분율 · 긴 번호)를
  Excel 의 `Range.Text` 와 칸마다 대조했다. Excel 이 보여 주는 칸이 `####` 인 것은 화면(100 · 80 · 90 · 125%)에도 PDF 에도 없고, 맞춘 열은 한 칸(긴 소수의 끝자리) 말고 글자까지 같다. 한 칸을 고쳐 저장한 문서를 Excel 로 열면 열 20개의 ColumnWidth ·
  표시 글자 · 서식 · 쪽수가 저장 전과 같다. 화면 대조는 같은 코드의 네이티브 시험으로, 브라우저에서는 PDF 의 글과 화면 읽기(OCR)로 했다. 이 PC 의 Excel 은 144 dpi 라 96 dpi 의 Excel 로는 재지 않았다.
- 같은 날 다시 돌린 것: Aptos Narrow · Times New Roman · Segoe UI 장부 4개의 PDF, 입력 스크립트 34개(끊긴 조합 1,466번 가운데 0번), CSV 27개(바이트까지 같다), Excel 문서 8개(사라진 개체 없음), 3만 행 × 10열의 PDF(1,306쪽, 전과 같은 시간).
- 남은 차이: 너비를 건드리지 않은 열에서는 Excel 이 `####` 이나 `E+` 로 보이는 수를 여기서는 좁혀서 보여 주기도 한다. Excel 이 사용자 지정 날짜 서식에 적는 `/` 는 "시스템의 날짜 구분 기호"라는 뜻인데(한국어 Excel 에서 친 `yyyy-mm-dd hh:mm` 은
  `yyyy/mm/dd hh:mm` 으로 저장된다) 여기서는 `/` 그대로 보인다. 번호로만 적힌 통화 서식(5~8 · 42 · 44)은 $ 로 보인다. .xlsb 는 서식을 읽지 않으므로 날짜도 숫자로 보인다.

### 알려진 한계

2026-12-23 일상 사용 점검에서 나온 것 가운데 고치지 않은 것:

- 쉼표 · 통화 · 회계 서식(`* ` 채움이 든 코드)은 열이 몇 픽셀 모자랄 때 화면에는 좁혀 보이는데 PDF 에는 `####` 로 찍힌다(Excel 은 둘 다 `####`). .xls 의 가로 방향은 읽지 않는다.
- Ctrl 을 누른 채 테두리를 끌어도 복사가 아니라 이동이다. Ctrl+Shift+V 는 값이 아니라 수식을 붙여넣고, F4 는 마지막 작업을 되풀이하지 않는다.
- 셀 안에 붙여넣은 글의 줄 바꿈은 공백이 된다. Excel · 웹 페이지의 표를 Ctrl+V 하면 값과 표시 형식만 온다.
- 표는 아래나 옆에 친 행 · 열로 늘어나지 않고, 표의 열에 친 수식이 아래로 채워지지 않는다. 합계 바로 위에 넣은 행은 합계 범위에 들어가지 않는다.
- 인쇄 제목(반복할 행)을 정하는 칸이 없다. 한 페이지에 맞추기는 저장되지 않는다. 문서에 있던 것은 남는다.
- 테두리 이름 · 셀 스타일 이름 · 일부 알림이 영어이고, 차트 제목 · 부분합 · 피벗의 이름도 영어로 적힌다. 글꼴 크기 칸 두 곳이 "용지 크기"로 옮겨져 있다.
- 채우기 핸들은 월요일 · 월 · 갑을 이어 쓰지 않고 복사한다. 중복된 항목 제거는 첫 행을 머리글로 보고 결과를 알리지 않는다.
- 넣은 텍스트 상자는 두 번 눌러야 글이 들어간다. 차트 · 그림은 복사되지 않는다(뒤의 셀이 복사된다). 리본의 "텍스트 줄 바꿈"은 아이콘만 눌린다.
- 이미 있는 시트 이름으로 바꾸면 말없이 그대로 둔다. 셀을 두 번 눌러도 커서는 글 끝에 놓인다. 친 웹 주소는 링크가 되지 않는다. 한글 상태의 Alt+H 는 키 팁을 열지 않는다.

## CSV 를 그대로 저장하는 법

시트가 파일의 글 전체를 들고 있다가 저장할 때 다시 읽는다(`csv_in_place.rs`). 셀 값이 줄과 같으면 그 줄을, 고친 줄이면 안 고친 칸을 **원문에서** 옮긴다 —
17자리 실수, 앞 작은따옴표, `1.50` 과 `1.5`, 따옴표, 칸 수가 다른 줄, `sep=` 줄, 줄 끝, 끝의 빈 줄이 모두 남는다. 줄은 내용으로 짝을 지어 행 삽입 · 삭제 ·
정렬 뒤에도 찾는다. 인코딩은 UTF-8 · CP949 · UTF-16 · Windows-1252 를 되돌리고, 글자가 아닌 바이트(잘린 로그)는 사용자 영역 문자로 보였다가 원래 바이트로 쓴다.

## Excel 문서를 저장할 때 남는 것과 사라지는 것

설치된 Excel 16 으로 만든 문서 5개를 이 판으로 열어 저장한 뒤, 저장 전 비교(`src-tauri/src/office/rewrite_loss.rs`)와 같은 항목을 세어 확인했다(2026-12-22).
부분 서식 · 그라데이션 · 무늬 · 그림의 회전과 자르기 · SVG 원본 · 연결선 · 텍스트 상자 · 그룹 · SmartArt · 양식 컨트롤 · 차트 · 피벗 테이블 · 시나리오 · 스파크라인이
개수대로 남고, 저장한 문서 6개를 Excel 이 복구 없이 연다. 데이터 시트에 행을 넣거나 이름을 바꾼 뒤 저장해도 차트 XML 은 참조 말고는 원본과 같다(트리맵 계열 6개 포함).

- **사라지는 것: 슬라이서 · 시간 표시 막대.** 슬라이서 캐시가 피벗 캐시의 항목 번호를 가리키는데 피벗 캐시를 새로 쓰기 때문이다. 열 때 알리고, 원본에 처음 덮어쓸 때
  Rust 쪽이 목록으로 다시 묻는다.
- 화면은 원본보다 단순하다: 부분 서식은 셀 글꼴 하나로, 그라데이션은 첫 색으로, 회전 · 자르기한 그림은 바로 세워 전체를, 그룹 · SmartArt · 숨긴 개체는 안 보인다. 저장하면
  원본대로 남는다.
- 이 앱에서 차트 자체를 고치면(제목 · 종류 · 데이터 범위 등) 그 차트는 모델에서 새로 쓰므로 세부 서식이 사라진다. 시트를 복사한 사본의 차트도 그렇다.
- 메모의 부분 서식, 셀이 어느 이름 있는 스타일을 쓰는지(`xfId`), `docProps/app.xml` 의 시트 목록은 남지 않는다.
- `.xls` · `.xlsb` · `.ods` 는 가져오기만 한다(새 파일로 저장).

## 빌드 도구와 설정

2026-12-22 Windows 11 개발기에서 확인한 판:

| 도구 | 판 |
|---|---|
| Rust | 1.97.1 (`rustc 1.97.1 (8bab26f4f 2026-07-14)`) (업스트림 `rust-version = "1.95"`), 타깃 `wasm32-unknown-unknown` |
| wasm-bindgen-cli | 0.2.129 |
| binaryen(wasm-opt) | version_134.a |
| Node.js | 22.20.0 |

`opt-level=z` · fat LTO · codegen-units 1 · panic=abort(build.mjs 기본값) 그대로다. 3만 행 × 10열 문서를 스크롤할 때 앱 프레임이 3~4ms 라 크레이트별로
되돌린 것은 없다. 패닉 문자열에 들어가는 홈 · 작업 폴더 경로는 `../build.mjs` 가 지운다.

## 크기 (2026-12-22)

| 단계 | 크기 |
|---|---|
| 업스트림 v0.20.0 릴리스 웹 판(wgpu) | wasm 37MB |
| glow 로만 바꾼 것 | wasm-opt 19.28MB · brotli 5.79MB |
| 패치 0001~0006 | wasm-bindgen 13.32MB · wasm-opt 12.49MB · brotli 3.35MB |
| 패치 0001~0012 | wasm-opt 12.58MB · brotli 3.38MB |
| 패치 0001~0016 | wasm-opt 12.61MB · brotli 3.36MB |
| 패치 0001~0018 | wasm-opt 12.64MB · brotli 3.37MB |
| **지금**(패치 0001~0019) | wasm-bindgen 17.62MB · wasm-opt 12.65MB · brotli **3.38MB** |

줄인 것은 대략 craft-ui 런타임(코드 약 3MB + 로캘 데이터 · 아이콘 약 0.8MB), egui 내장 글꼴(1.4MB), 번역 표 19개(약 1MB) 순이다. 남은 것 중 큰 것은 엔진 명령
(1.7MB), epaint 의 글리프 래스터라이저 vello_cpu(1.3MB — egui 포크 안이라 두었다), 화면 코드(1.5MB)다.

## 라이선스 검토 (2026-12-22)

- `license-inventory.mjs` 의 `nativePackages`(워크스페이스 피처를 합친 상한) 213개 중 허용 목록 밖은 하나다: `epaint_default_fonts` 0.37.0
  (`(MIT OR Apache-2.0) AND OFL-1.1 AND Ubuntu-font-1.0`). **컴파일되지 않는다** — wasm32 에서 `default_fonts` 피처를 켜는 크레이트가 없다
  (`cargo tree -i epaint_default_fonts --target wasm32-unknown-unknown` 가 비어 있다). 실제로 빌드되는 것은 177개이고 전부 허용 목록 안이다.
- MPL-2.0 크레이트는 없다. `self_cell` 은 `Apache-2.0 OR GPL-2.0-only` 이고 Apache-2.0 을 고른다. `hayro-jbig2` · `hayro-ccitt`(PDF 스트림 디코더)는 그래프에
  있지만 PDF 를 쓰기만 하므로 디코더 본체는 LTO 에서 빠진다(이름표가 있는 판에 남은 `hayro_jbig2` 심볼은 하나다).
- 코드가 아닌 것으로 WASM 에 들어가는 것:

| 무엇 | 출처 | 라이선스 |
|---|---|---|
| 수식 글리프 치수 · 기호 표 | `ratex-font`(KaTeX `fontMetricsData.js` · `symbols.ts` 에서 생성) | MIT(RaTeX · KaTeX). 글꼴 파일은 없다 |
| mhchem 상태표 JSON | `ratex-parser`(KaTeX mhchem.js 3.3.0) | MIT + Apache-2.0(Martin Hensel) |
| 테마 색 7벌 · 셀 스타일 · 아이콘(전부 코드로 그린다) | GridCraft | MIT OR Apache-2.0. 기본 테마 "Craft" 의 값은 .xlsx 기본 테마와 같다(파일을 같은 색으로 보이려면 필요한 값) |
| 함수 설명(영어) | GridCraft | MIT OR Apache-2.0 |
| 한국어 문구 | `ko.rs` 는 GridCraft, `ko_more.rs` · `ko_messages.rs` 는 우리 것 | MIT OR Apache-2.0 / MIT |

- 화면 확인은 `../harness.mjs` + 헤드리스 Edge(운영 CSP)로 했다: 시작 약 0.25초, 문서를 연 뒤 WASM 메모리 38MB(3만 행 × 10열은 127MB, 110만 줄 CSV 를 고쳐 저장하면 670MB).
- 글꼴 · 사전 · 앱 아이콘은 싣지 않는다. RaTeX 크레이트에는 라이선스 파일이 없어 `licences/` 에 두고 `noticeSections` 로 고지에 싣는다
  (2026-12-22 https://github.com/erweixin/RaTeX · https://github.com/KaTeX/KaTeX 의 LICENSE).
