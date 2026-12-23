# Sheetvisor · Wordvisor · Deckvisor — 함께 싣는 오피스 도구

오픈소스 GridCraft · WordCraft · DeckCraft(모두 `MIT OR Apache-2.0`, 우리는 **MIT** 를 고른다)의 **웹(WASM) 판**을 고쳐 빌드한 것이다.
기능 모음의 타일이 별도 창(`office-app-<도구>-<n>`)을 열고, 그 창은 전용 스킴 `gpvoffice` 로 페이지와 WASM 을 받는다
(`src-tauri/src/commands/office_app.rs`).

| 도구 | 업스트림 | 하는 일 |
|---|---|---|
| Sheetvisor | GridCraft | 스프레드시트(.xlsx · .csv …) |
| Wordvisor | WordCraft | 문서(.docx · .odt · .rtf · .md …) |
| Deckvisor | DeckCraft | 발표 자료(.pptx …) |

## 왜 Figvisor 처럼 네이티브가 아닌가

용량이다(2026-12-22 사용자 지시: 설치 파일에 싣되 용량을 신경 쓴다, 네이티브가 아니어도 된다). Figvisor 실행 파일 하나가 Windows
설치 파일을 28.3 → 61.4MB 로, macOS dmg 를 66 → 160MB 로 키웠다(macOS 는 아키텍처마다 한 벌이라 두 배). WASM 은 OS · 아키텍처와
상관없이 한 벌이고, 글꼴을 싣지 않고 OS 글꼴을 읽어 쓴다.

이름: "Gridvisor" 는 쓰지 않는다 — GRIDVISOR 가 소프트웨어(9류) 미국 등록상표다(2026-12-22 검색).

## 빌드

```
node scripts/office-apps/build.mjs <sheetvisor|wordvisor|deckvisor|all> [--work <폴더>] [--src-only]
node scripts/office-apps/build.mjs --notices [--work <폴더>]     # 셋을 다 받은 뒤 고지 파일을 다시 만든다
```

- 업스트림 사본 · target 은 저장소 밖 작업 폴더에 둔다(`--work`, `OFFICE_APPS_BUILD_DIR`, 없으면 저장소 옆 `office-native-build`).
- 결과는 `src-tauri/office-apps/<도구>/`(gitignore) 의 `app.js` · `snippet-<n>.js`(크레이트의 inline_js) · `app.wasm.br` · `manifest.json`.
- 홈 폴더 · 작업 폴더 경로는 build.mjs 가 떼어 낸다(`--remap-path-prefix`) — config 에 따로 적지 않는다. 남으면 빌드가 멈춘다.
- 도구마다 `<도구>/config.mjs`(고정 커밋 · 빌드 설정 · 검사) · `patches/*.patch` · `PROVENANCE.md` 를 둔다.
- `--src-only` 는 소스에 패치만 건다.

## 페이지 ↔ WASM 계약

업스트림의 "호스트 모드"(`data-host="page"`, craft-libs `crates/web-host`)를 그대로 쓴다. 우리 페이지(`src-tauri/office-page/`)가 호스트다.
메시지는 캔버스 `<앱>_canvas` 위의 `CustomEvent` 이고 `<앱>` 은 업스트림 id(`gridcraft` · `wordcraft` · `deckcraft`)다.

| 이벤트 | 방향 | detail | 규칙 |
|---|---|---|---|
| `<앱>:ready` | 앱 → 페이지 | 업스트림 그대로 | 그 뒤에 문서를 보낸다 |
| `<앱>:open` | 페이지 → 앱 | `{ name, bytes }` | 창 하나에 호스트가 여는 문서는 하나다 |
| `<앱>:save` | 앱 → 페이지 | `{ name, bytes, saveAs, export }` | `export: true` = PDF · 그림 같은 사본. `saveAs: true` = 다른 이름으로 저장 · 이름 없는 새 문서. 셋 모두 `export` 를 보내게 패치한다 |
| 〃 | | | **제자리 저장(`saveAs: false`)은 다시 써도 내용이 그대로인 형식만.** .md · .rtf · .odt · .html · .tex 처럼 구조를 잃는 형식과 CP949 같은 옛 인코딩의 글은 첫 저장에서 `saveAs: true` 로 묻는다 |
| `<앱>:dirty` · `<앱>:failed` | 앱 → 페이지 | 업스트림 그대로 | |
| `gpv:saved` | 페이지 → 앱 | `{ name }` | 그 이름의 저장이 디스크에 닿았다. "저장하고 새로 만들기 · 열기 · 닫기"는 이것을 기다린 뒤에 문서를 버린다 — 저장을 보낸 것만으로 버리면 대화상자를 취소한 순간 내용이 사라진다 |
| `gpv:replaced` | 앱 → 페이지 | 없음 | 창의 문서를 새 문서 · 견본으로 갈아 끼웠거나, 페이지가 준 파일을 열지 못했다(깨짐 · 너무 큼 · 암호 취소). 창이 옛 파일과의 끈을 끊는다 |
| `gpv:unsaved` | 페이지 → 앱 | `{ name }` | 저장이 취소되거나 실패했다. 앱은 `save` 를 보낸 순간 저장된 것으로 치므로, 받으면 그 문서를 다시 "저장 안 됨"으로 돌린다 |
| `gpv:pick` | 앱 → 페이지 | 없음 | File › Open(Ctrl+O · 시작 화면의 "열기" 포함)이 브라우저 파일 고르기 대신 이것을 보낸다. 페이지가 OS 대화상자를 띄운다 — 브라우저 고르기는 경로를 모르므로 같은 이름의 다른 문서를 덮어쓸 수 있다. 그림 넣기 등 문서가 아닌 고르기는 브라우저 것을 그대로 쓴다 |

WASM 을 시작하기 **전에** 페이지가 준비해 두는 것(앱은 만들 때 한 번 읽는다):

- `globalThis.gpvOffice = { lang: "ko" | "en", theme: "dark" | "light", uiFonts: [{ name, index, bytes: Uint8Array }] }`
  - `lang` · `theme` 은 사용자가 도구 안에서 고른 값이 저장돼 있지 않을 때의 기본값이다.
  - `uiFonts` 는 한글이 든 OS 글꼴이다. 화면 글꼴의 마지막 대체 글꼴로 넣고 문서 글꼴 목록에도 넣는다. 빈 배열일 수 있다.
- `globalThis.queryLocalFonts()` — 브라우저 API 와 같은 모양(`family` · `fullName` · `postscriptName` · `style` · `blob()`)으로 OS 글꼴을
  돌려준다. 허락 창이 없다. 문서가 쓰는 글꼴은 이걸로 **필요할 때만** 읽는다 — 다 읽으면 수백 MB 다.

**한글 조합을 끊지 않는다.** eframe 은 어느 프레임이든 `platform_output.ime` 이 비어 있으면 숨은 입력칸의 초점을 빼고 조합 상태를 지운다(eframe
`web/app_runner.rs` → `text_agent.blur()`) — 치던 글자가 잘리거나 사라진다. 그래서 앱(Sheet · Deck 은 `crates/ui-egui/src/app/composition.rs`, Word 는 craft-libs 의 `ui-contract/src/runtime/egui/ime.rs`)은 매 프레임 끝에 `ime` 이 없으면
마지막 것으로(없으면 문서의 커서 자리로) 채우고, 조합 중에는 `should_interrupt_composition` 을 내지 않는다. 캔버스가 초점을 받으면 페이지가 바로 입력칸으로
넘긴다(host.js). CDP 의 `insertText` 는 끊긴 글자를 통째로 다시 보내 이 결함을 가린다 — `compositionstart` 뒤 `compositionend` 없이 `blur` 가 오는지로 잰다.

**클립보드.** Ctrl+C · X · V 는 브라우저의 `copy` · `cut` · `paste` 이벤트로 오간다. 리본의 [붙여넣기] 단추 · 우클릭 메뉴는 그 이벤트가 없으므로
`navigator.clipboard.read()` · `readText()` 로 읽는다 — 앱 창은 허락 없이 되게 만들어 두었다(`enable_clipboard_access`).

페이지의 CSP 는 네트워크를 막는다(`connect-src 'self'` + IPC). 업데이트 확인 · 글꼴 내려받기 · 원격 그림은 동작하지 않으므로 그 메뉴는 숨긴다.

## 지키는 규칙

- **표장**: 업스트림 `docs/brand/LICENSE-brand.txt` — 수정판에는 ArtCraft 이름 · 로고 · 링크를 남기지 않는다. 화면에 보이는 앱 이름도 우리 것으로
  바꾼다. "Based on GridCraft (MIT OR Apache-2.0)" 같은 글자 출처 표기는 둔다.
- **코덱 · 이미지 형식**: CLAUDE.md 「라이선스」 — 영상 · 소리 코덱과 카메라 RAW · JPEG XL · OpenEXR · HEIF · AVIF 구현을 싣지 않는다. `build.mjs` 가 그래프를
  검사한다.
- **사전**: craft-i18n `language-data` 는 라이선스가 섞여 있다. `config.mjs` 의 `languageData` 에 적은 것만 넣는다.
- **언어**: 한국어 · 영어만 싣는다(이 앱의 UI 언어와 같다).
- `patches/.gitattributes` 의 `*.patch -text` 는 지우지 마라 — 업스트림 CR 이 빠지면 패치가 안 걸린다.
