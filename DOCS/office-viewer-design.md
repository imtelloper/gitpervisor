# Office 문서 보기 — 설계

Word · Excel · PowerPoint 를 **외부 라이브러리 없이** 앱 안에서 본다(사용자 결정 2026-12-07).
docx · xlsx · pptx 는 공개 표준(ECMA-376)이고 실체는 zip 안의 XML 이다 — `zip` + XML 파서만 쓴다.
LibreOffice 변환 · ONLYOFFICE 내장은 검토 끝에 버렸다(설치 필요 · AGPL · 용량).

단계: ① Excel 보기(이 문서) → ② Word 보기 → ③ PowerPoint 보기 → ④ 셀 · 글자 수정(고친 XML 노드만 바꿔 끼우고
나머지 바이트는 그대로 둔다 — 모르는 요소를 잃지 않으려고).

## 범위 밖

- 구형 `.doc` `.xls` `.ppt`(이진 형식) — 지금처럼 "외부 앱으로 열기" 카드.
- 차트 · 피벗 · 조건부 서식 · 수식 재계산(파일에 저장된 계산 결과만 보여 준다) · 그림 · 메모.
- 폴더 창(즐겨찾기 폴더, 절대경로) — 우선 프로젝트 파일만.
- 커밋 보기(mode `commit`) — 과거 판을 꺼내지 않는다. 기존 카드를 그대로 쓴다.

## ① Excel 보기

### IPC 계약

```
xlsx_read_sheet(project_id, rel_path, sheet_index) -> XlsxSheetView      // 조회 = ipc.ts 에서 call
```

TS 래퍼 `ipc.xlsxReadSheet(projectId, relPath, sheetIndex)`. 시트를 바꿀 때마다 다시 부른다(매번 zip 을 다시 연다 —
수십 MB 통합 문서에서 느려지면 그때 캐시한다).

```
XlsxSheetView {                       // serde camelCase
  sheetNames: string[]                // 숨김 시트(state=hidden·veryHidden) 제외, 통합 문서 순서
  sheetIndex: number                  // 범위를 넘으면 0
  colWidths: number[]                 // px. 길이 = 보여 줄 열 수. 0 = 숨긴 열
  defaultRowHeight: number            // px
  rowHeights: { r: number, h: number }[]   // 기본과 다른 행만. h=0 = 숨긴 행
  rowCount: number                    // 보여 줄 행 수(마지막 내용 행 + 1, 상한 적용 뒤)
  rows: { r: number, cells: XlsxCell[] }[] // 오름차순, 빈 행 생략. cells 는 c 오름차순
  merges: { r1, c1, r2, c2 }[]        // 0 기반, 양끝 포함
  styles: XlsxCellStyle[]             // 이 응답의 셀이 쓰는 것만, 다시 번호 매김
  truncated: boolean                  // 상한에 걸려 잘랐다
  totalRows: number                   // 자르기 전 행 수(안내 문구용)
}
XlsxCell {
  c: number                           // 0 기반 열
  v: string                           // **표시 문자열**(숫자 서식 적용 끝)
  k: "n" | "s" | "b" | "e"            // 숫자·날짜 / 글자 / 참거짓 / 오류 — 기본 정렬을 가른다
  s?: number                          // styles 인덱스
  f?: string                          // 수식 원문("=" 없이) — 위쪽 내용 줄에 보여 준다
}
XlsxCellStyle {
  bold, italic, underline, strike: boolean
  color?: "#rrggbb"   bg?: "#rrggbb"
  fontSize?: number                   // pt
  fontName?: string
  hAlign?: "left" | "center" | "right"
  vAlign?: "top" | "middle" | "bottom"
  wrap: boolean
  borderTop?, borderRight?, borderBottom?, borderLeft?: { color: "#rrggbb", width: 1|2|3, line: "solid"|"dashed"|"dotted"|"double" }
}
```

상한: 파일 100MB · zip 항목 하나의 풀린 크기 256MB · 행 5,000 · 열 256 · 셀 200,000. 넘으면 잘라 `truncated`.
값이 비어도 배경색이나 테두리가 있는 셀은 `v: ""` 로 넣는다(표 모양이 그것으로 보인다). 둘 다 없으면 뺀다.

### 파싱 규칙(틀리기 쉬운 것)

- 시트 경로: `xl/workbook.xml` 의 `<sheet r:id>` → `xl/_rels/workbook.xml.rels` 의 Target. 경로를 지어내지 않는다.
- 공유 문자열 `<si>`: `<t>` · `<r><t>` 를 이어 붙이되 **`<rPh>`(후리가나) · `<phoneticPr>` 안의 `<t>` 는 버린다**.
  `_x000D_` 꼴(`_xHHHH_`)은 그 문자로 푼다.
- 셀 종류 `t`: 없음/`n` 숫자 · `s` 공유 문자열 · `inlineStr` · `str`(수식 결과 글자) · `b` · `e` · `d`(ISO 날짜).
  수식 셀은 `<v>` 의 저장된 결과를 쓴다.
- 날짜: 1900 체계는 일련번호 60 이 없는 날(1900-02-29)이다 — 61 = 1900-03-01, 59 = 1900-02-28.
  `workbookPr date1904="1"` 이면 0 = 1904-01-01.
- 색: `rgb`(ARGB) · `theme` + `tint` · `indexed`(옛 64색 표). theme 인덱스는 **0=lt1 1=dk1 2=lt2 3=dk2** 4~9=accent1~6
  (lt/dk 가 clrScheme 순서와 엇갈린다). tint 는 HLS 밝기에 건다: `tint<0 → L*(1+tint)`, `tint>0 → L*(1-tint)+tint`.
- 열 너비: `<col width>`(글자 수) → px = `trunc(width*7 + 5)`. 기본 = `sheetFormatPr defaultColWidth`, 없으면 64px.
  행 높이: pt → px = `pt*96/72`. 기본 = `defaultRowHeight`, 없으면 20px.
- 숫자 서식: 내장 id(0 General · 1~4 · 9 · 10 · 11 · 14~22 · 37~40 · 45~49) + `numFmts` 의 사용자 서식.
  id 14 는 지역마다 달라 `yyyy-mm-dd` 로 고정한다. 못 읽는 서식(분수 `# ?/?` 등)은 General 로 내려간다.

### 화면

- 시트는 **흰 바탕 · 검은 글자**로 그린다(PDF 처럼 "종이"). 파일의 색이 흰 바탕을 전제로 하고, 앱 테마를 입히면 배경색 있는 표가 깨진다.
  열 · 행 머리와 도구 줄은 앱 테마.
- 셀은 절대 위치 div. 보이는 행 · 열 범위만 그린다(행 높이 누적합에서 이분 탐색) — 병합이 폭 · 높이 합으로 끝나 표(table)보다 단순하다.
- 줄바꿈 없는 왼쪽 정렬 글자는 **오른쪽 빈 칸으로 넘친다**(같은 행의 다음 셀 앞까지). 숫자는 넘치지 않고 오른쪽 정렬.
- 위: 선택한 셀 주소 + 내용(수식이 있으면 `=수식`). 아래: 시트 탭. 잘렸으면 안내 한 줄.
- 기존 [외부 앱으로 열기] 는 도구 줄에 남긴다.

## ② Word 보기

docx 를 **페이지 나눔 없이 이어지는 한 장**으로 그린다. Word 와 같은 쪽 나눔은 글꼴 폭 · 줄바꿈 엔진까지 같아야 해서 하지 않는다.
스타일 상속 · 목록 번호 계산은 전부 Rust 가 끝내고, 화면은 받은 값을 그대로 DOM 으로 옮긴다.

범위 밖(②): 머리글 · 바닥글 · 각주 본문(본문의 각주 번호만 위 첨자로 찍는다) · 떠 있는 도형 · 차트 · SmartArt · 수식 · 변경 내용 추적 표시 · 단 나눔.
글상자는 위치를 맞추지 않고 **그 문단 바로 뒤에 상자로** 흘려 보여 준다(글을 잃지 않는 게 먼저다).

### IPC 계약

```
docx_read(project_id, rel_path) -> DocxView          // 조회 = ipc.ts 에서 call
```

```
DocxView {                              // serde camelCase
  page: { width, marginTop, marginRight, marginBottom, marginLeft }   // px. 마지막 sectPr, 없으면 A4(794) · 여백 96
  blocks: DocxBlock[]
  images: { mime: string, data: string }[]   // base64. 그릴 수 없는 형식(emf · wmf · tiff)과 상한 초과분은 data: ""
  truncated: boolean                    // 블록 상한에 걸렸다
}
DocxBlock =                             // serde tag = "type"
  | { type: "p", ...DocxParagraph }
  | { type: "table", ...DocxTable }
  | { type: "textbox", blocks: DocxBlock[] }
  | { type: "pageBreak" }
DocxParagraph {
  runs: DocxRun[]
  align?: "left" | "center" | "right" | "justify"
  indentLeft?, indentRight?, indentFirstLine?: number   // px. 내어쓰기는 indentFirstLine 음수
  spaceBefore?, spaceAfter?: number     // px
  lineHeight?: number                   // 배수(1.15). lineRule auto
  lineHeightPx?: number                 // exact · atLeast
  heading?: number                      // 1~9 (outlineLvl + 1)
  list?: { marker: string, level: number }   // marker 는 계산 끝난 글자("1.", "가.", "•")
  bg?: "#rrggbb"
  borderTop?, borderBottom?: DocxBorder
}
DocxRun =                               // serde tag = "t"
  | { t: "text", text: string, bold, italic, underline, strike, caps: boolean,
      color?: "#rrggbb", highlight?: "#rrggbb", fontSize?: number /* pt */,
      fontName?: string, fontNameEa?: string, vertAlign?: "super" | "sub", link?: string }
  | { t: "image", image: number /* images 인덱스 */, width: number, height: number /* px */ }
  | { t: "break" }                      // 줄바꿈. 탭은 text 안의 "\t"
DocxTable {
  colWidths: number[]                   // px (tblGrid)
  align?: "left" | "center" | "right"
  rows: { height?: number, cells: DocxCell[] }[]
}
DocxCell {
  blocks: DocxBlock[]
  colSpan?: number, rowSpan?: number    // vMerge 로 이어진 아래 칸은 응답에서 뺀다
  bg?: "#rrggbb"
  vAlign?: "top" | "middle" | "bottom"
  borderTop?, borderRight?, borderBottom?, borderLeft?: DocxBorder
}
DocxBorder { color: "#rrggbb", width: number /* px, 최소 1 */, line: "solid" | "dashed" | "dotted" | "double" }
```

`bold` 등 불리언은 false 면 생략해도 된다(TS 는 `?: boolean`). 글자 run 의 `fontSize` · `fontName` 은 **항상 풀린 값**을 넣는다
(문서 기본값까지 상속을 끝낸 값 — 화면은 기본값을 모른다).

상한: 파일 100MB · zip 항목 256MB · 블록 20,000(표 안 포함) · 그림 한 장 16MB · 그림 합계 32MB. 그림을 응답에 base64 로 싣는 것은
단순해서다 — 그림 많은 문서에서 느리면 그림만 따로 읽는 커맨드로 가른다.

### 파싱 규칙(틀리기 쉬운 것)

- 단위: twips → px = `/15`. 글자 크기 `w:sz` 는 반(half) pt. 그림 EMU → px = `/9525`. 테두리 `w:sz` 는 1/8 pt.
- 글자 서식 상속 순서: docDefaults rPr → (표 안이면 표 스타일 rPr) → 문단 스타일 사슬(basedOn)의 rPr → 글자 스타일(rStyle) 사슬 → run 의 rPr.
  문단 서식: docDefaults pPr → 표 스타일 pPr → 문단 스타일 사슬 pPr → 목록 수준(lvl)의 pPr → 문단의 pPr.
  pStyle 이 없으면 `w:default="1"` 인 문단 스타일. `<w:b w:val="0"/>` 는 **끄는** 것이다.
- 색: `w:color w:val` 의 hex 를 쓴다(Word 가 테마 색도 계산해 val 에 적어 둔다). `auto` 는 없음.
  형광펜 `w:highlight` 는 이름(yellow · green · cyan …)이라 표로 바꾼다. `w:shd w:fill` 은 배경.
- 글꼴: `w:rFonts` 의 ascii → `fontName`, eastAsia → `fontNameEa`. `asciiTheme` · `eastAsiaTheme` 이면 `theme1.xml` 의
  major/minorFont 에서 찾는다(eastAsia 는 `<a:font script="Hang">` 우선, 없으면 `<a:ea>`).
- run 안: `w:t` · `w:tab`("\t") · `w:br`(type=page → pageBreak 블록, 아니면 break) · `w:cr` · `w:noBreakHyphen` · `w:sym`
  (Symbol · Wingdings 의 사설 영역 글머리 기호는 •, ▪, ➢, ✓ 등 흔한 것만 유니코드로) · `w:drawing`/`w:pict` 의 그림.
- 필드: `fldChar begin … separate` 사이의 `instrText` 는 버리고 `separate … end` 사이의 결과 글자만 쓴다. `fldSimple` 은 안으로 들어간다.
- `w:del`(지운 글) · `w:vanish`(숨김 글)는 버린다. `w:ins` · `w:sdt`(sdtContent) · `w:smartTag` · `w:hyperlink` 는 안으로 들어간다.
  `mc:AlternateContent` 는 **Choice 만** 읽는다(Fallback 까지 읽으면 글상자 글이 두 번 나온다).
- 링크: `w:hyperlink r:id` → `word/_rels/document.xml.rels` 의 Target(TargetMode=External 만). `w:anchor`(문서 안 이동)는 링크로 만들지 않는다.
- 목록: `numPr`(문단 또는 문단 스타일) → `numbering.xml` 의 num → abstractNum → lvl. 번호는 **abstractNum 단위**로 센다
  (num 에 `startOverride` 가 있으면 그 num 을 처음 만날 때 다시 시작). 얕은 수준이 올라가면 더 깊은 수준은 start 로 되돌린다.
  `lvlText` 의 `%1`…`%9` 를 각 수준의 numFmt 로 찍는다: decimal · decimalZero · lowerLetter · upperLetter · lowerRoman · upperRoman ·
  ganada(가나다) · chosung(ㄱㄴㄷ) · decimalEnclosedCircle(①) · bullet(lvlText 그대로) · none. 모르는 numFmt 는 decimal.
- 표: `gridSpan` → colSpan. `vMerge restart` 부터 이어지는 `vMerge`(val 없음) 칸 수 → rowSpan.
  테두리는 칸의 `tcBorders` → 표의 `tblBorders`(insideH · insideV 포함) → 표 스타일의 `tblBorders` 순으로 찾는다.
  표 스타일의 조건부 서식은 `firstRow` · `band1Horz` · `band2Horz` 만(tblLook 이 켰을 때) — 머리 행 배경 · 줄무늬가 이것이다.

### 화면

- 회색 바탕 위 흰 "종이"(폭 `page.width`, 안쪽 여백 = margin). 창이 종이보다 좁으면 폭에 맞춰 줄인다.
- 글자는 **React 텍스트 노드로만** 넣는다(HTML 문자열 주입 금지 — 문서는 신뢰할 수 없는 입력이다).
  링크는 `ipc.openExternalUrl`(Rust 가 http · https · mailto 만 통과시킨다)로만 연다.
- 그림은 png · jpeg · gif · bmp · webp · svg 만 `<img>`(blob URL). 나머지와 `data: ""` 는 같은 크기의 자리 표시 상자.
- 글자는 그냥 드래그해 복사한다(브라우저 선택 그대로).

## ③ PowerPoint 보기

pptx 를 **슬라이드를 위에서 아래로 늘어놓은 목록**으로 그린다(슬라이드마다 창 폭에 맞춰 줄인 한 장 + 있으면 발표자 노트).
자리(placeholder) 상속 · 테마 색 · 글머리 번호 계산은 전부 Rust 가 끝내고, 화면은 받은 값을 좌표 그대로 놓는다.
우리는 **PowerPoint 2007 수준의 소비자**처럼 군다 — 못 그리는 것은 같은 자리의 표시 상자로 남긴다(사라지게 두지 않는다).

범위 밖(③): 애니메이션 · 전환 · 차트 · SmartArt · 수식 · OLE · 동영상 · 소리(전부 자리 표시 상자),
그림자 · 반사 · 3D · 패턴 채우기, 그룹 회전, WordArt 변형, 구형 `.ppt`, 커밋 보기.

### IPC 계약

```
pptx_read(project_id, rel_path) -> PptxView                    // 조회 = ipc.ts 에서 call
pptx_read_media(project_id, rel_path, part) -> 바이트(raw)       // 조회. read_file_raw 와 같은 tauri::ipc::Response
```

그림은 응답에 싣지 않는다 — 발표 자료는 그림이 수십 MB 라 docx 처럼 base64 로 실으면 못 쓴다. `PptxView` 는 zip 부품 경로만 주고,
화면이 보이는 슬라이드의 그림만 `pptx_read_media` 로 가져온다. `part` 는 **`ppt/media/` 로 시작하고 `..` · `\` 가 없어야** 한다(아니면 거절).
두 커맨드 모두 파일을 통째로 메모리에 올리지 않고 `File` 로 zip 을 연다(그림 한 장마다 100MB 를 다시 읽지 않게).

```
PptxView {                                   // serde camelCase. 길이는 전부 px(EMU / 9525, 소수 둘째 자리 반올림), 글자 크기는 pt
  width, height: number                      // presentation.xml sldSz. 없으면 960 × 720
  slides: PptxSlide[]
  truncated: boolean                         // 슬라이드 · 도형 상한에 걸렸다
}
PptxSlide {
  bg?: PptxFill                              // 슬라이드 → 레이아웃 → 마스터 순으로 찾은 배경
  shapes: PptxShape[]                        // 그리는 순서(뒤가 위). 마스터 · 레이아웃의 장식 도형이 앞에 온다
  hidden?: boolean                           // show="0"
  notes?: string                             // 발표자 노트(문단은 "\n")
}
PptxShape =                                  // serde tag = "type". 모두 x, y, w, h + rot?(도, 시계 방향) + flipH? + flipV?
  | { type: "shape", geom: string, path?: string /* geom "custom" 일 때 SVG path d, 도형 상자(0,0)~(w,h) px 좌표 */,
      fill?: PptxFill, line?: PptxLine, text?: PptxTextBody }
  | { type: "pic", part: string, mime: string /* "" = 못 그리는 형식 */, crop?: { l, t, r, b: number /* 0~1 */ } }
  | { type: "table", colWidths: number[], rows: { height: number, cells: PptxCell[] }[] }
  | { type: "placeholder", kind: "chart" | "diagram" | "ole" | "media" | "other" }
PptxFill =                                   // serde tag = "kind"
  | { kind: "solid", color: string }
  | { kind: "gradient", angle: number /* CSS linear-gradient 각도 */, stops: { pos: number /* 0~100 */, color: string }[] }
  | { kind: "image", part: string, mime: string }
PptxLine { color: string, width: number, dash?: "dash" | "dot", headArrow?: boolean, tailArrow?: boolean }
PptxTextBody {
  anchor: "top" | "middle" | "bottom"
  insets: [number, number, number, number]   // 왼 · 위 · 오른 · 아래. 기본 9.6 · 4.8 · 9.6 · 4.8
  wrap: boolean                              // false = 줄을 바꾸지 않는다(wrap="none")
  vert?: "vert" | "vert270" | "eaVert"
  paragraphs: PptxParagraph[]
}
PptxParagraph {
  runs: PptxRun[]
  align?: "left" | "center" | "right" | "justify"
  marginLeft?, indent?: number               // indent 음수 = 내어쓰기(글머리 기호가 그 자리에 선다)
  spaceBefore?, spaceAfter?: number
  lineHeight?: number                        // 배수(0.9). lnSpc spcPct
  lineHeightPx?: number                      // lnSpc spcPts
  bullet?: { text: string, color?: string, font?: string, sizePct?: number }   // text 는 계산 끝난 글자("•", "1.", "가)")
  emptySize: number                          // pt. run 이 없을 때 이 문단의 높이를 정하는 글자 크기(endParaRPr → 수준 기본값)
}
PptxRun =                                    // serde tag = "t"
  | { t: "text", text: string, fontSize: number, bold?, italic?, underline?, strike?: boolean,
      color?: string, fontName?: string, fontNameEa?: string, vertAlign?: "super" | "sub", link?: string }
  | { t: "break", fontSize: number }
PptxCell {
  text: PptxTextBody
  colSpan?, rowSpan?: number                 // hMerge · vMerge 로 이어진 칸은 응답에서 뺀다
  fill?: string
  borderTop?, borderRight?, borderBottom?, borderLeft?: { color: string, width: number }
}
```

색은 `"#rrggbb"`, 투명도가 있으면 `"#rrggbbaa"`. `geom` 은 `prstGeom` 의 이름 그대로(`rect` · `roundRect` · `ellipse` · `line` · `rightArrow` …),
자유형은 `"custom"`. 연결선(`p:cxnSp`)도 꼴 이름 그대로 준다(⑤ 에서 바꿨다 — 처음엔 전부 `"line"` 이었다).

상한: 파일 500MB · zip 항목(XML) 256MB · 슬라이드 1,000 · 도형 합계 50,000 · `pptx_read_media` 한 장 64MB.

### 파싱 규칙(틀리기 쉬운 것)

- **부품 찾기**: `ppt/presentation.xml` 의 `sldIdLst` 순서 → rels → 슬라이드. 슬라이드 rels → 레이아웃 → rels → 마스터 → rels → 테마. 노트는 슬라이드 rels 의 notesSlide.
  경로를 `slide1.xml` 처럼 짐작하지 않는다(순서와 파일 이름은 무관하다).
- **`mc:AlternateContent` 는 Fallback 을 읽는다**(없으면 Choice). docx 와 반대다 — 여기서는 Choice 가 우리가 못 그리는 새 기능이고 Fallback 이 그 그림이다.
- **그리는 도형**: `showMasterSp="0"`(슬라이드 또는 레이아웃)이 아니면 마스터 → 레이아웃의 **자리가 아닌** 도형을 먼저 깐다. 마스터 · 레이아웃의 자리(`p:ph`)는 그리지 않는다.
  슬라이드의 자리 중 글자가 한 자도 없고 채우기 · 선도 없는 것은 뺀다(편집 화면의 "제목을 입력하십시오" 자리다).
- **자리 상속**: 슬라이드 `p:ph`(type · idx) → 레이아웃에서 idx 가 같은 것, 없으면 type 이 같은 것 → 마스터에서 type 이 같은 것
  (`ctrTitle` → `title`, `subTitle` · `obj` · type 없음 → `body`). 물려받는 것: `a:xfrm`(위치 · 크기), `a:bodyPr`(anchor · 여백 · wrap · vert), `a:lstStyle`.
- **글자 서식 상속**(수준 L = `a:pPr lvl`, 0 부터 → `lvl{L+1}pPr` 과 그 안의 `defRPr`), 뒤가 이긴다:
  1. `presentation.xml` 의 `defaultTextStyle`
  2. 마스터 `p:txStyles` — 제목 자리 `titleStyle`, 본문 계열 자리 `bodyStyle`, 그 밖(날짜 · 바닥글 · 번호 자리, 자리가 아닌 도형, 표) `otherStyle`
  3. 마스터 자리의 `lstStyle` → 레이아웃 자리의 `lstStyle` → 이 도형의 `lstStyle`
  4. 도형 `p:style` 의 `fontRef` 색(파란 도형 안 글자가 흰색인 이유다)
  5. 문단 `a:pPr` → run `a:rPr`. 빈 문단은 `a:endParaRPr`.
- **단위**: 글자 `sz` 는 1/100 pt. `rot` 은 1/60000 도. `lnSpc` · `spcBef` · `spcAft` 의 `spcPct` 는 1/1000 %, `spcPts` 는 1/100 pt.
  문단 간격이 `spcPct` 면 그 문단에서 가장 큰 글자 크기 × 1.2 × 비율로 px 를 낸다. `normAutofit` 의 `fontScale` 은 그 글상자의 모든 글자 크기에 곱해서 주고,
  `lnSpcReduction` 은 줄 간격 배수에서 뺀다.
- **색**: `srgbClr` · `sysClr`(lastClr) · `prstClr`(흔한 이름만) · `scrgbClr` · `schemeClr`. `schemeClr` 의 `bg1` · `tx1` · `bg2` · `tx2` 는 마스터 `p:clrMap`
  (슬라이드 · 레이아웃에 `overrideClrMapping` 이 있으면 그것)으로 `lt1` · `dk1` … 로 바꾼 뒤 테마 `clrScheme` 에서 찾는다. `phClr` 은 스타일 참조(`fillRef` 등)가 준 색이다.
  색 안의 변형을 적힌 순서로 적용한다: `lumMod` · `lumOff`(HSL 의 L), `tint`(흰색 쪽으로), `shade`(검정 쪽으로), `alpha`. 나머지 변형은 무시한다.
  docx 와 달리 pptx 는 테마 색을 미리 계산해 두지 않는다 — 풀지 않으면 색이 통째로 빠진다.
- **글꼴**: `a:latin` · `a:ea` 의 typeface. `+mj-lt` · `+mn-lt` · `+mj-ea` · `+mn-ea` 는 테마 major/minorFont(ea 는 `script="Hang"` 우선). 테마 찾기는 `docx_styles` 의 것을 같이 쓴다.
- **도형 채우기 · 선**: `a:spPr` 에 채우기가 적혀 있으면 그것(`a:noFill` 은 없음). 없으면 `p:style` 의 `fillRef idx`(1 이상) → 테마 `fmtScheme` 의 `fillStyleLst[idx-1]` 를
  `phClr` = fillRef 색으로 푼다. 선도 같다: 색 · 너비는 `a:ln` 이 먼저, 없으면 `lnRef idx` → `lnStyleLst[idx-1]` 의 너비 + lnRef 색. `a:ln` 안의 `a:noFill` 은 선 없음.
  PowerPoint 에서 그냥 그린 도형은 `spPr` 에 색이 없고 전부 `p:style` 로 온다 — 이걸 빼면 도형이 전부 투명해진다.
  배경의 `p:bgRef idx` 도 같은 방식이다(1001 이상은 `bgFillStyleLst[idx-1001]`).
- **그러데이션**: `a:gradFill` 의 `gsLst`(pos 1/1000 %) + `a:lin ang`(1/60000 도, 0 = 왼→오른, 시계 방향) → CSS 각도 = ang + 90. `a:path`(방사형)는 첫 색 → 끝 색의 180도 선형으로 근사한다.
- **그룹**(`p:grpSp`)은 풀어서 자식을 슬라이드 좌표로 준다: 비율 = `ext / chExt`, 자식 x = `off.x + (x − chOff.x) × 비율`. 겹친 그룹은 곱한다. 글자 크기는 곱하지 않는다.
- **글머리 기호**: `buNone` → 없음, `buChar char` → 그 글자, `buAutoNum type`(arabicPeriod `1.` · arabicParenR `1)` · alphaLcPeriod `a.` · alphaUcPeriod · romanLcPeriod · romanUcPeriod ·
  circleNumDbPlain `①` …, `startAt`) → 번호. 번호는 글상자 안에서 **같은 수준에 같은 종류가 이어지는 동안** 센다 — 더 얕은 수준의 문단이 오거나 같은 수준에 번호 아닌 문단이 오면 다시 시작한다.
  `buFont` 가 Wingdings · Symbol 이면 `docx_numbering` 의 기호 표로 유니코드로 바꾼다(`§` → ▪, `ü` → ✓, `Ø` → ➢ …). `buClr` · `buSzPct` 는 `bullet.color` · `sizePct`.
  상속으로 내려온 글머리 기호는 `marL` 이 0 이고 `indent` 도 0 인 문단에도 그대로 붙는다(제목 자리는 `titleStyle` 이 `buNone` 이다).
- **자유형**(`a:custGeom`): `a:pathLst` 의 `a:path`(w · h 좌표계)들을 도형 상자 크기로 늘려 SVG path 하나로 준다 — moveTo · lnTo · cubicBezTo · quadBezTo ·
  arcTo(wR · hR · stAng · swAng, 현재 점이 타원의 stAng 자리) · close. 회사 서식의 표지 장식이 대개 이것이라 빼면 그 위의 흰 로고가 안 보인다(2026-12-07 실측).
- **기호 글꼴 글자**: run 의 `a:sym`(또는 latin) typeface 가 Wingdings · Symbol 이면 글자(U+F020~F0FF 또는 그 아래 바이트)를 기호 표로 유니코드로 바꾼다 —
  PowerPoint 가 `->` 를 Wingdings U+F0E0(→)으로 자동 고침해서 실제 문서에 흔하다.
- **필드**: `a:fld` 는 안의 `a:t` 를 쓰되, `type="slidenum"` 이면 그 슬라이드의 순번으로 바꾼다. 링크는 `a:hlinkClick r:id` → 슬라이드 rels 의 External Target 만(슬라이드 이동은 링크로 만들지 않는다).
- **그림**: `a:blip r:embed` → 슬라이드(또는 그 도형이 사는 레이아웃 · 마스터)의 rels → 부품 경로. mime 은 확장자로(png · jpeg · gif · bmp · webp · svg, 나머지는 `""`). `a:srcRect` 의 l · t · r · b(1/1000 %) → crop.
  rels 는 **그 도형이 적힌 부품의 것**을 써야 한다 — 마스터의 로고를 슬라이드 rels 로 풀면 엉뚱한 그림이 나온다.
- **표**(`p:graphicFrame` → `a:tbl`): `gridSpan` → colSpan, `rowSpan` → rowSpan, `hMerge` · `vMerge` 칸은 뺀다. 칸 채우기 · 테두리는 `a:tcPr`(lnL · lnR · lnT · lnB, solidFill) 이 먼저,
  없으면 `tableStyleId` 를 `ppt/tableStyles.xml` 에서 찾아 wholeTbl → band1H(bandRow=1 일 때 짝수째 행) → firstRow(firstRow=1 일 때) 순으로 겹친다(칸 채우기 · 테두리 · 글자 색 · 굵게).
  표 스타일이 파일에 없으면(PowerPoint 는 내장 스타일을 파일에 안 적는다) **"보통 스타일 2 - 강조 1"** 로 그린다: 머리 행 accent1 + 흰 굵은 글자, 줄무늬 행 accent1 tint 40%,
  나머지 accent1 tint 20%, 테두리 lt1 1pt. 그래픽 프레임의 나머지(`c:chart` → chart, `dgm:` → diagram, `p:oleObj` → ole)와 동영상 · 소리(`a:videoFile` · `a:audioFile`)는 placeholder 도형.

### 화면

- 회색 바탕에 슬라이드를 세로로 늘어놓는다. 슬라이드는 `width × height` 좌표계를 창 폭에 맞춰 통째로 줄이고(최대 원래 크기), 왼쪽 위에 순번, 숨긴 슬라이드는 흐리게 + 표시.
  노트가 있으면 슬라이드 아래에 작은 글씨로.
- **보이는 슬라이드만 내용을 그린다**(IntersectionObserver, 위아래로 한 화면쯤 여유). 안 보이는 것은 같은 크기의 빈 상자 — 그림도 그때 가져온다.
- 도형: 채우기 · 선이 있는 꼴 층(SVG) 위에 글자 층(HTML). `rect` · `roundRect` · `ellipse` · `line` + 다각형으로 되는 흔한 꼴(삼각형 · 마름모 · 평행사변형 · 사다리꼴 · 오각형 · 육각형 ·
  화살표 넷 · 갈매기 · 별)은 제 모양으로, 모르는 이름은 사각형으로, `custom` 은 `path` 를 그대로(없으면 꼴 없이 글자만). 글자는 상자 밖으로 넘쳐도 자르지 않는다(PowerPoint 와 같다).
  뒤집기(flipH · flipV)는 꼴 층에만 건다 — 글자까지 뒤집으면 거울 글씨가 된다.
- 그림은 `pptx_read_media` → Blob URL(`mime` 이 `""` 면 자리 표시 상자). 문서가 바뀌거나 화면을 떠나면 거둔다.
- 글자는 React 텍스트 노드로만, 링크는 `ipc.openExternalUrl` 로만(docx 와 같다).

## ⑤ 보기 보완

①~③ 에서 뺀 것 중 보기만으로 되는 것을 채운다. **수정 · 저장(④), 구형 이진 형식(`.xls` · `.doc` · `.ppt`), 수식 재계산, 애니메이션, 동영상 재생**은 여기서도 범위 밖이다
(동영상은 CSP `media-src` 가 blob 을 막아 포스터 그림만 그린다).

### 공통 IPC 변경

```
xlsx_read_sheet(project_id, rel_path, sheet_index, row_start?, rev?, rev_parent?) -> XlsxSheetView
docx_read(project_id, rel_path, rev?, rev_parent?) -> DocxView
pptx_read(project_id, rel_path, rev?, rev_parent?) -> PptxView
office_read_media(project_id, rel_path, part, rev?, rev_parent?) -> 바이트(raw)     // pptx_read_media 를 이 이름으로 바꾼다(커밋 전이라 옛 이름은 남기지 않는다)
```

- **커밋 보기**: `rev` 가 있으면 작업 폴더 파일 대신 그 커밋의 파일(`git show <rev>:<rel_path>`, `rev_parent` 면 `<rev>^:`)을 읽는다. `rev` 는 **16진수 7~64자만**(아니면 거절 —
  git 인자로 들어가는 보안 경계다). 커밋 쪽 파일은 메모리로 읽으므로 상한 100MB. 그 버전에 파일이 없으면 `ErrorCode::NotFound`.
- `office_read_media` 의 `part` 는 `ppt/media/` · `xl/media/` · `word/media/` 중 하나로 시작하고 `..` · `\` 가 없어야 한다.
- 파일이 OLE 복합 문서(`D0 CF 11 E0 A1 B1 1A E1` 로 시작)면 "암호로 보호된 파일이거나 구형 형식"이라고 따로 알린다(zip 이 아니라는 일반 오류 대신).

### 차트 — 세 형식 공용

차트 부품(`c:chartSpace`)에는 값이 캐시(`c:numCache` · `c:strCache`)로 들어 있어 통합 문서를 읽지 않고 그릴 수 있다.

```
OfficeChart {                                  // serde camelCase
  kind: "bar" | "line" | "area" | "pie" | "doughnut" | "scatter" | "radar" | "unsupported"
  horizontal?: boolean                         // c:barDir val="bar"
  grouping?: "clustered" | "stacked" | "percentStacked"
  title?: string                               // c:title 의 글(없고 계열이 하나면 그 이름 — autoTitleDeleted 가 아니면)
  categories: string[]                         // 첫 계열의 c:cat(여러 수준이면 " " 로 잇는다). 없으면 "1", "2" …
  series: { name: string, values: (number | null)[], xValues?: (number | null)[] /* scatter */,
            color?: string, kind?: "bar" | "line" | "area" | "scatter" /* 혼합 차트에서 판 종류와 다를 때 */ }[]
  pointColors?: (string | null)[]              // pie · doughnut 의 c:dPt 색
  palette: string[]                            // 테마 accent1~6 — 계열 색이 없을 때 순서대로
  legend?: "right" | "left" | "top" | "bottom"
  xTitle?: string, yTitle?: string              // xTitle = 범주 축(c:catAx · c:dateAx, 분산형은 가로 c:valAx) 제목, yTitle = 값 축 제목.
}                                              // 가로 막대(horizontal)에서는 화면이 자리를 바꿔 그린다(범주 축이 세로다)
```

- 3D 는 같은 2D 로(`bar3DChart` → bar …), `ofPieChart` → pie, `bubbleChart` → scatter(크기 무시). `stockChart` · `surfaceChart` 와 `cx:`(새 차트 종류)는 `"unsupported"`.
- 판(`c:plotArea`)에 종류가 여럿이면(막대 + 꺾은선) `kind` 는 첫 종류, 다른 종류의 계열에 `series.kind`.
- 계열 색은 `c:ser/c:spPr` 의 solidFill(꺾은선은 `a:ln` 의 색). 테마 색은 그 문서의 테마로 푼다.
- 화면: 직접 그리는 SVG(`OfficeChartView`). 제목 · 범례 · 눈금 축 · 값 축 눈금선. 정확한 모양이 아니라 **값을 읽을 수 있는 것**이 목표다.

들어가는 자리: pptx 는 도형 `{ type: "chart", chart }`(`kind: "unsupported"` 면 지금처럼 placeholder), docx 는 run `{ t: "chart", chart: 인덱스, width, height }` + `DocxView.charts`,
xlsx 는 아래 `drawings`.

### Excel

```
XlsxSheetView 추가:
  nextRowStart?: number                         // 있으면 행이 더 있다 — 이 값을 row_start 로 다시 부른다
  drawings: XlsxDrawing[]                       // row_start = 0 응답에만
XlsxDrawing = { x, y, w, h: number /* px, 시트 왼쪽 위(A1 모서리) 기준. 숨긴 행 · 열은 0 */ }
  & ( { type: "pic", part: string, mime: string } | { type: "chart", chart: OfficeChart } )
XlsxCell 추가:
  bar?: { pct: number /* 0~100 */, color: string }     // 조건부 서식 데이터 막대
```

- **행 나눠 읽기**: 한 응답은 `row_start` 이상인 행부터 최대 5,000행 · 200,000셀. `rowCount` · `totalRows` 는 **시트 전체**(자르지 않는다), `truncated` 는 열 상한(1,024 로 올린다)에 걸렸을 때만.
  `colWidths` · `rowHeights`(전체) · `merges`(전체) · `drawings` · `sheetNames` 는 `row_start = 0` 응답에만 채우고 뒤 조각에서는 비운다. `styles` 는 조각마다 다시 번호를 매긴다(화면이 합칠 때 밀어서 붙인다).
- **그림 · 차트**: 시트 rels 의 drawing → `xdr:twoCellAnchor`(from · to 의 col · colOff · row · rowOff) · `oneCellAnchor`(from + ext) · `absoluteAnchor`(pos + ext) → px.
  `xdr:pic` 의 `a:blip r:embed` 는 **drawing 부품의 rels** 로 푼다. `xdr:graphicFrame` 의 `c:chart r:id` → 차트 부품.
- **조건부 서식**(`conditionalFormatting sqref` → `cfRule`): 결과를 Rust 가 셀 스타일에 합쳐 준다(화면은 모른다). `priority` 가 작은 규칙이 이기고 `stopIfTrue` 를 지킨다. dxf(`styles.xml` 의 `dxfs`)의 글자색 · 굵게 · 기울임 · 밑줄 · 취소선 · 채우기 · 테두리를 겹친다.
  지원: `cellIs`(연산자 8종 — 피연산자는 숫자 · 따옴표 글자 · 셀 하나 참조), `containsText` · `notContainsText` · `beginsWith` · `endsWith`, `containsBlanks` · `notContainsBlanks` · `containsErrors` · `notContainsErrors`,
  `duplicateValues` · `uniqueValues`, `top10`(rank · percent · bottom), `aboveAverage`(aboveAverage="0" · equalAverage), `colorScale`(2색 · 3색, cfvo min · max · num · percent · percentile — RGB 선형 보간 → 배경색),
  `dataBar`(→ `bar`). 수식이 필요한 `expression` · `timePeriod` 와 `iconSet` 은 건너뛴다. 범위 전체의 값이 필요하므로 규칙이 있으면 조각과 상관없이 시트를 끝까지 읽어 계산한다.
  빈 셀이 규칙으로 배경색을 얻으면 `v: ""` 셀로 넣는다.
- 화면: 스크롤이 불러온 끝에 가까워지면 다음 조각을 가져와 붙인다(불러온 행 수 표시). 그림 · 차트는 셀 위 층에 절대 위치. 데이터 막대는 셀 배경에 가로 막대.
  열 머리 경계를 끌어 너비를 바꾼다(그 시트를 보는 동안만 — 저장하지 않는다).

### Word

```
DocxView 추가:
  header?: DocxBlock[], footer?: DocxBlock[]     // 본문 끝 sectPr 의 default 머리글 · 바닥글(없으면 앞 구역의 것)
  footnotes: DocxNote[], endnotes: DocxNote[]    // DocxNote { mark: string /* "1", "i" */, blocks: DocxBlock[] }
  charts: OfficeChart[]
DocxRun 추가:
  | { t: "chart", chart: number, width: number, height: number }
  | { t: "math", math: MathNode, block?: boolean /* m:oMathPara — 한 줄을 차지한다 */ }
  글자 run 에 note?: { kind: "foot" | "end", index: number }     // 각주 번호 run — 누르면 그 각주로 간다
MathNode =                                       // serde tag = "m"
  | { m: "row", items: MathNode[] }
  | { m: "text", text: string, plain?: boolean /* m:nor — 기울이지 않는다 */ }
  | { m: "frac", num: MathNode, den: MathNode }
  | { m: "sup", base, sup } | { m: "sub", base, sub } | { m: "subsup", base, sub, sup }
  | { m: "rad", deg?: MathNode, body: MathNode }
  | { m: "nary", op: string, sub?: MathNode, sup?: MathNode, body: MathNode }      // ∑ ∫ ∏ — 기본 ∫
  | { m: "delim", open: string, close: string, sep: string, items: MathNode[] }    // 기본 ( ) |
  | { m: "func", name: MathNode, arg: MathNode }
  | { m: "matrix", rows: MathNode[][] }
  | { m: "over", body: MathNode, mark: string } | { m: "under", body: MathNode, mark: string }   // acc · bar · groupChr · limUpp / limLow
```

- 머리글 · 바닥글의 그림 · 링크는 **그 부품의 rels** 로 푼다. `PAGE` · `NUMPAGES` 필드는 저장된 글자 그대로.
- 각주: `footnotes.xml` · `endnotes.xml` 에서 본문이 참조한 것만(`w:type="separator"` 류 제외), 참조 순서대로. `mark` 는 1부터(미주는 로마 숫자 소문자) — 사용자 지정 기호(`w:customMarkFollows`)는 그 글자.
- 수식(OMML `m:oMath`): 모르는 요소는 안의 글자를 이은 `text` 로 내려간다(수식을 통째로 잃지 않는다).
- 화면: 머리글은 종이 위쪽 여백에, 바닥글은 아래쪽 여백에 옅게(한 번씩). 각주 · 미주는 본문 끝에 가는 줄을 긋고 목록으로. 수식은 MathML(`<math>` — React 요소로, 문자열 주입 금지).

### PowerPoint

```
PptxShape 추가:
  | { type: "chart", chart: OfficeChart }
  shape 에 adj?: { [이름: string]: number }       // a:avLst 의 gd(name → "val N" 의 N 그대로)
  shape · pic 에 shadow?: { dx: number, dy: number, blur: number, color: string }   // a:outerShdw(dist · dir · blurRad → px)
  pic 에 media?: "video" | "audio"                // 포스터 그림 + 재생 표시(재생은 못 한다)
```

- 연결선(`p:cxnSp`)은 이제 **꼴 이름을 그대로** 준다(`straightConnector1` · `bentConnector3` · `curvedConnector3` …) — 꺾인 연결선을 대각선으로 그리면 순서도가 엉킨다.
- **그룹 회전 · 뒤집기**: 자식의 중심을 그룹 중심 기준으로 돌리고(뒤집고) 자식 `rot` 에 그룹 각도를 더한다.
- **SmartArt**: 그래픽 프레임의 `dgm:relIds` → 데이터 부품의 `dsp:dataModelExt relId` → 슬라이드 rels 의 그리기 부품(`diagrams/drawingN.xml`, `dsp:drawing`). 그 안의 `dsp:sp` 를 보통 도형처럼
  풀어(좌표는 그래픽 프레임 왼쪽 위 기준) 도형 목록에 넣는다. 그리기 부품이 없으면 지금처럼 placeholder.
- 동영상 · 소리는 placeholder 대신 포스터 그림(`a:blip`)을 `pic` + `media` 로.
- 화면: 미리 정의된 꼴을 넓힌다(`adj` 반영) — 둥근 사각형 계열, 말풍선(wedge · border), 순서도, 화살표, 별, 십자, 도넛, 액자, 원통, 접힌 모서리, 수학 기호, 대괄호 · 중괄호, 원호 · 부채꼴, 꺾인 · 굽은 연결선.
  그림자는 CSS `drop-shadow`.

### 찾기 · 확대(화면만)

- **찾기**: 뷰어에 포커스가 있을 때 Ctrl+F(macOS ⌘F) → 찾기 줄. Enter · Shift+Enter 로 다음 · 이전, Esc 로 닫기, "3 / 17" 표시. 대소문자 무시.
  docx 는 DOM 글자에 CSS Custom Highlight API(없는 웹뷰에서는 현재 결과만 선택 영역으로), pptx 는 모델에서 찾아 그 슬라이드로 가서 표시(안 그린 슬라이드에는 DOM 이 없다),
  xlsx 는 불러온 셀의 값 · 수식에서 찾아 그 셀을 선택하고 스크롤.
- **확대**: 도구 줄 − · % · + · [맞춤], Ctrl+휠. 25%~400%. docx · pptx 는 "폭에 맞춤" 배율에 곱하고, xlsx 는 100% 기준.

### 커밋 보기(화면)

커밋 보기에서도 세 뷰어를 쓴다 — 도구 줄에 [이 커밋 | 이전] 전환(`rev` + `rev_parent`). 그 쪽에 파일이 없으면("추가됨" · "삭제됨") 그렇다고 알린다. 셀 · 글자 단위 비교 표시는 하지 않는다.

### ⑤ 실측에서 보탠 것(2026-12-07)

- **각주 번호는 본문이 찍는다.** `DocxNote.blocks` 맨 앞에 `w:footnoteRef` 가 번호 글자로 들어 있으므로 화면은 `mark` 를 또 쓰지 않는다(쓰면 "1 1"). 목록 앞에는 본문으로 돌아가는 화살표만 둔다.
- **그림 · 차트가 내용 밖에 있으면 격자를 늘린다.** 표 옆의 차트처럼 마지막 내용 열 · 행 너머에 놓인 것이 잘리지 않게 Rust 가 `colWidths` · `rowCount` 를 그 끝까지 늘려 준다(첫 조각에서만, 열 상한 안에서).
- **열 너비를 끌면 그림 · 차트도 밀린다.** 그림이 걸린 열이 밀린 만큼 x 를 옮긴다(크기는 그대로).
- 행렬 칸(`mtd`)은 Tailwind preflight 가 padding 을 지워 붙어 보인다 — 화면이 직접 준다.
- 미확인: prod 모드(CSP) · macOS · Linux(CSS `zoom` · MathML · CSS Custom Highlight), Excel 이 만든 실제 차트(값 캐시 있는 것)의 화면, SmartArt · 그림자 · 동영상 포스터의 화면(Rust 단위 테스트만).

## ④ 수정 · 저장 — Excel 셀(1차)

범위: xlsx · xlsm 의 **셀 값 · 수식 고치기와 저장**. 서식 · 행/열 넣고 빼기 · 병합 · 시트 추가는 범위 밖. Word · PowerPoint 글자 수정은 다음 차례.
원칙: 고친 칸의 XML 만 바꾸고 나머지는 바이트 그대로. 저장 전에 결과물을 스스로 다시 읽어 확인하고, 원본을 백업한 뒤, 임시 파일 → rename 으로 바꿔 끼운다. 어느 단계든 실패하면 원본은 그대로다.

### 읽기 쪽에 보태는 것(`xlsx_read_sheet`)

```
XlsxCell.e?: string          // 편집 원문 — 표시 문자열 v 와 다를 때만. 숫자는 서식 없는 값("1234.5"), 날짜 · 시간 서식 셀은
                             // "2026-12-07" · "2026-12-07 13:30:00" · "13:30:00", 참거짓은 "TRUE" · "FALSE". 수식 셀은 화면이 "=" + f 를 쓴다
XlsxSheetView.fileStamp?: string     // row_start = 0, 작업 트리 파일일 때만(`<mtime_ms>:<len>` — diff.rs stamp_of). rev 읽기에는 없다
XlsxSheetView.readOnly?: "protected" | "cut"   // 시트 보호(sheetProtection sheet="1") · 읽기 상한에서 끊긴 시트 — 고칠 수 없다
```

### 저장 IPC

```
xlsx_save_cells(project_id, rel_path, edits: XlsxCellEdit[], expected_stamp: string) -> XlsxSaveResult     // callMutating
XlsxCellEdit   { sheet: number /* 읽기의 sheet_index 와 같은 번호(숨김 제외) */, r: number, c: number, text: string /* 친 그대로 */ }
XlsxSaveResult { stamp: string, backupPath?: string /* 이번 저장에서 백업을 만들었을 때 */ }
```

여러 시트의 편집을 한 번에 받아 파일을 한 번만 쓴다(원자적). 같은 칸이 두 번 오면 뒤의 것. 상한: 편집 10,000개, r < 1,048,576, c < 16,384, 글자 32,767자.

### 입력 해석(순수 함수 — 위에서부터 먼저 맞는 것)

| 친 글자 | 결과 |
|---|---|
| 빈 문자열 | 비움 — 값 · 수식을 없앤다. `<c>` 는 `s` 가 있으면 빈 채로 남기고 없으면 지운다 |
| 그 칸 서식이 텍스트(`@`) | 글자 그대로 |
| `'` 로 시작 | 뒤의 글자를 글자로(Excel 관례 — 작은따옴표는 저장하지 않는다) |
| `=` 로 시작하고 2자 이상 | 수식 — `<f>` 만 쓰고 `<v>` 는 쓰지 않는다(값은 Excel 이 열 때 계산) |
| `TRUE` · `FALSE`(대소문자 무시) | 참거짓 `t="b"` |
| 숫자: `-12`, `3.5`, `1e5`, `1,234.5`(쉼표는 세 자리마다일 때만) | 숫자. NaN · 무한대는 글자 |
| `12.5%` | 그 칸 서식이 백분율일 때만 숫자(÷100), 아니면 글자 |
| 날짜 `YYYY-MM-DD` · `YYYY-MM-DD HH:MM[:SS]` · 시간 `HH:MM[:SS]` | 그 칸 서식이 날짜 · 시간일 때만 일련번호(date1904 반영), 아니면 글자 |
| 그 밖 | 글자 — `t="inlineStr"` + `<is><t>`(앞뒤 공백 · 줄바꿈이 있으면 `xml:space="preserve"`). sharedStrings 는 건드리지 않는다 |

XML 에 못 쓰는 제어 문자(U+0000~0008 · 000B · 000C · 000E~001F)가 든 입력은 거절한다.

### 파일을 고치는 규칙

- 바꾸는 부품: 편집이 있는 시트 XML, `xl/workbook.xml`, 그리고 `xl/calcChain.xml` 이 있으면 `xl/_rels/workbook.xml.rels` · `[Content_Types].xml`. **그 밖의 zip 항목은 압축된 바이트 그대로 옮기고 순서도 유지한다.**
- 시트 XML 은 흘려 읽으며 다시 쓴다 — 손대지 않은 요소는 바이트 그대로.
  - 있는 `<c>`: `r` · `s` 만 남기고(`t` 는 새 값에 맞게, `cm` · `vm` 은 뺀다) 자식을 바꾼다.
  - 없는 `<c>`: 그 행 안에 열 순서대로 넣는다. `<row>` 가 없으면 행 순서대로 `<row r="N">` 을 넣는다(`<sheetData/>` 한 줄짜리도). 새 칸의 `s` = 그 행의 `s`(`customFormat="1"` 일 때) → `<cols>` 의 그 열 `style` → 없음.
  - 고친 `<row>` 의 `spans` 는 뺀다(선택 속성 — 틀린 값으로 남기지 않는다). `<dimension>` 은 편집이 범위를 넘으면 넓힌다.
- 계산 결과: 값이 바뀌면 다른 수식의 저장된 결과가 낡는다. 그래서 저장할 때마다
  - `xl/workbook.xml` 의 `<calcPr>` 에 `fullCalcOnLoad="1"` 을 넣는다(없으면 `<calcPr fullCalcOnLoad="1"/>` 를 스키마 순서에 맞는 자리 — `oleSize` · `customWorkbookViews` · `pivotCaches` · `smartTagPr` · `smartTagTypes` · `webPublishing` · `fileRecoveryPr` · `webPublishObjects` · `extLst` 중 처음 나오는 것 앞, 없으면 `</workbook>` 앞).
  - `xl/calcChain.xml` 을 뺀다(부품 + workbook rels 의 그 Relationship + Content_Types 의 그 Override). 수식 칸이 값으로 바뀐 채 낡은 계산 순서가 남으면 Excel 이 복구 창을 띄운다 — Excel 이 다시 만든다.
  - 이 앱의 보기는 다시 계산하지 못하므로 다른 수식 칸에는 **옛 결과가 그대로 보인다**(화면이 안내한다).
- 저장 전체를 거절하는 경우(메시지에 시트 이름 · 칸 주소): 공유 수식의 주인(`<f t="shared" ref="…">`) · 배열 수식(`t="array"`) · 데이터 표(`t="dataTable"`) 칸을 고치려 할 때, 병합 범위에서 왼쪽 위가 아닌 칸, 보호된 시트, 읽기 상한(256MB)에서 끊긴 시트 · 부품, 없는 시트 번호, 암호 · 구형 형식(OLE).

### 안전장치 — 이 순서로

1. 경로 가드: 읽기와 같은 검사(프로젝트 밖 · 심볼릭 링크 거절, 100MB) + 확장자 `.xlsx` · `.xlsm` 만.
2. 같은 폴더에 Excel 잠금 파일 `~$<파일 이름>` 이 있으면 거절("Excel 에서 열려 있습니다 — 닫고 다시 저장하세요").
3. 충돌: 디스크의 stamp 가 `expected_stamp` 와 다르면 `ErrorCode::Conflict`(읽은 뒤 바깥에서 바뀌었다).
4. 새 파일 바이트를 만든다(순수 함수: 원본 바이트 + 편집 → 새 바이트).
5. **자체 검증**: 새 바이트를 이 앱의 리더로 다시 열어 ① 모든 시트가 읽히고 ② 고친 칸마다 기대한 값 · 수식으로 읽히고 ③ zip 항목 목록이 (calcChain 을 뺀) 원본과 같다. 하나라도 어긋나면 저장하지 않는다.
6. 백업: 디스크의 지금 파일이 "이 앱이 이번 실행에서 마지막으로 쓴 것"(경로 → stamp 를 메모리에 기억)이 아니면 `app_local_data_dir/office-backups/` 에 복사한다 — 이름 `<stem>.<yyyyMMdd-HHmmss>.<경로 해시 8자>.<확장자>`. 같은 경로 해시의 백업은 최근 5개만 남긴다. 백업에 실패하면 저장하지 않는다.
7. 같은 폴더의 임시 파일에 쓰고 fsync 뒤 rename. 실패하면 임시 파일을 지우고 원본은 그대로. 다른 프로그램이 잡고 있어 실패하면(Windows os error 32 · 5) 전용 문구.
8. 새 stamp 를 기억하고 돌려준다.

### 화면(`XlsxView`)

- 고칠 수 있는 조건: 작업 트리 파일(커밋 보기 아님) · 확장자 xlsx/xlsm · `fileStamp` 있음 · `readOnly` 없음 · 불러온 행 안.
- 편집 시작: 더블클릭 · F2 · Enter · 글자 키(그 글자로 시작). 병합 칸은 왼쪽 위 칸을 고친다. 편집 상자 첫 값 = 미저장 편집 → `"=" + f` → `e` → `v`.
- Enter 확정 + 아래, Tab 확정 + 오른쪽(Shift 는 반대), Esc 취소, 바깥을 누르면 확정. Delete = 선택 칸 비우기. 원래 값과 같으면 편집으로 치지 않는다.
- 미저장 편집은 칸에 친 글자 그대로 보이고 모서리에 표시가 붙는다. 모듈 수준 저장소(프로젝트 + 경로 → 시트 → 칸)에 둬서 탭 · 시트를 오가도 남는다. 편집이 있는 시트 탭에는 점.
- 도구 줄: [저장 (N)] · [되돌리기](미저장 편집 전부 버림 — 확인 한 번), Ctrl+S / ⌘S. 미저장 편집이 있는 동안 "수식 결과는 Excel 에서 열 때 다시 계산됩니다" 한 줄.
- 저장 성공: 편집을 비우고 다시 읽는다. 백업을 만들었으면 토스트에 백업 경로. 충돌(`CONFLICT`)이면 "파일이 바깥에서 바뀌었습니다" + [새로 고침](편집은 남는다 — 새 내용 위에 다시 저장할 수 있다).
- 찾기는 저장된 값에서만 찾는다(미저장 편집은 보지 않는다).

### ④ 실측에서 보탠 것(2026-12-07)

- **다시 계산 전 표시**: 저장한 파일은 `calcPr fullCalcOnLoad="1"` 이라 수식 칸에 고치기 전 결과가 남는다. 읽기가 이를
  `XlsxSheetView.formulasStale` 로 알리고 화면은 도구 줄에 "수식 값: 다시 계산 전" 배지를 띄운다(미저장 편집이 없을 때).
  Excel 이 한 번 열어 저장하면 표시가 사라진다.
- **결과 없는 수식 칸**: 이 앱에서 넣은 수식은 `<v>` 가 없다. 빈칸으로 두면 지워진 것처럼 보여 `=수식` 을 흐리게 보인다.
- **계약보다 좁힌 것**: 열 상한은 리더가 읽는 1,024열(저장 뒤 확인할 수 없는 칸은 쓰지 않는다), 배열 수식 · 데이터 표는
  범위 안 모든 칸 거절, 편집 0개 거절, `r` 없는 행 · 칸이 있는 시트 거절.
- **Excel 실물 확인**: Excel 이 만든 통합 문서(공유 문자열 · 공유 수식 · calcChain · 병합 · 차트)를 고쳐 저장한 결과를
  Excel(COM)로 열어 복구 없이 열리고 수식이 다시 계산되는 것을 봤다. calcChain 을 남긴 채 수식을 값으로 바꾼 대조
  표본은 Excel 이 열기를 거절했다 — calcChain 제거는 빼면 안 된다.
- **미실측**: 글자 키로 편집을 시작할 때 첫 한글 조합이 편집 상자로 넘어가는지(세 OS 웹뷰), `.xlsm`, 256MB 끊김,
  심볼릭 링크 거절(이 머신은 링크 생성 권한 없음), prod 모드, macOS · Linux.

## ④ 수정 · 저장 — Word · PowerPoint 글자(2차)

범위는 **이미 있는 문단의 글자 고치기**다(docx · docm · pptx · pptm). 문단 추가 · 삭제 · 나누기, 서식 바꾸기, 표 · 도형 · 슬라이드 구조
바꾸기는 하지 않는다. 고친 문단이 든 부품(XML)만 바꾸고 나머지 zip 항목은 압축 바이트 그대로 · 순서 그대로 둔다. 저장 안전장치는
Excel 과 같은 한 벌을 쓴다(경로 가드 → 잠금 파일 → 충돌 → 새 바이트 → 자체 검증 → 백업 → 임시 파일 · fsync · rename).

### 문단 주소 `at`

`at` = 그 부품의 XML 바이트 전체를 `quick_xml::Reader::from_reader(&[u8])` 로 읽을 때, 문단 시작 태그(`<w:p …>` · `<a:p …>`, 빈 요소
`<w:p/>` 포함) 이벤트를 **읽은 직후의 `buffer_position()`**. 읽기와 쓰기가 같은 수를 쓴다 — 읽기가 건너뛰는 하위 트리가 있어도
어긋나지 않는다. 주소는 그 파일 판(`fileStamp`)에서만 뜻이 있다.

읽기 추가(작업 트리 파일일 때만 · 커밋 보기는 없음):
- `DocxView.fileStamp?: string`, `DocxView.parts?: { body: string, header?: string, footer?: string, footnotes?: string, endnotes?: string }`
  (부품 경로 — 예 `word/document.xml`), `DocxParagraph.at?: number`. 한 `w:p` 가 쪽 나눔으로 여러 블록이 되면 모두 같은 `at`.
  머리글 · 바닥글 · 각주 · 미주 · 글상자 · 표 칸의 문단도 자기 부품 기준 `at` 을 가진다.
- `PptxView.fileStamp?: string`, `PptxSlide.part?: string`(예 `ppt/slides/slide3.xml`), `PptxParagraph.at?: number` — **슬라이드 부품에서
  온 문단만**(레이아웃 · 마스터 · 노트 · SmartArt · 차트에서 온 글자는 `at` 없음 = 고칠 수 없음). 표 칸 · 그룹 안 도형 포함.
- `OoxmlNode` 에 시작 태그 직후 위치를 싣는다(pptx 는 트리로 읽는다).

### IPC

- `office_paragraph_text(project_id, rel_path, part, at, expected_stamp) -> { text: string }` (조회 · `call`) — 편집을 시작할 때 부른다.
  stamp 가 다르면 `Conflict`. 그 위치에 문단이 없으면 오류.
- `office_save_text(project_id, rel_path, edits: OfficeTextEdit[], expected_stamp) -> OfficeSaveResult { stamp, backupPath? }` (`callMutating`).
  `OfficeTextEdit { part, at, was, text }` — `was` 는 편집을 시작할 때 받은 글자다. 쓰기가 XML 에서 다시 뽑은 글자가 `was` 와
  다르면 **그 저장 전체를 거절**한다(읽기 · 쓰기가 어긋나도 파일이 망가지지 않게 하는 마지막 문).
- 방언은 확장자로 고른다: `.docx` · `.docm` = Word(`w:`), `.pptx` · `.pptm` = Drawing(`a:`).
- 허용 부품: Word 는 본문 부품과 `word/header*.xml` · `word/footer*.xml` · `word/footnotes.xml` · `word/endnotes.xml`(본문 rels 가
  가리키는 것), PowerPoint 는 `ppt/slides/slide*.xml` 만. 그 밖의 경로 · `..` · 없는 부품은 거절.
- 상한: 편집 10,000개, 문단 글자 100,000자(UTF-16). XML 금지 제어 문자(탭 · 줄바꿈 제외) · U+FFFE · U+FFFF 거절. `\r\n` · `\r` 은 `\n` 으로.
  같은 (part, at) 중복은 뒤의 것. `text == was` 인 편집만 있으면 "저장할 편집이 없습니다".

### 문단 글자 모형(읽기 `office_paragraph_text` 와 쓰기가 같은 함수를 쓴다)

문단 하위 트리를 문서 순서로 걸어 **글자 원자**를 모은다. 그 밖의 것은 전부 **불투명**(폭 0 · 제자리에 그대로 남는다).

| | Word | Drawing |
|---|---|---|
| 글자 | `w:r` 안의 `w:t` | `a:r` 안의 `a:t` |
| `\t` | `w:r` 안의 `w:tab` | (글자 그대로 `a:t` 안에) |
| `\n` | `w:r` 안의 `w:br`(type 없음 · `textWrapping`) · `w:cr` | 문단 자식 `a:br` |
| 내려가는 그릇 | `w:hyperlink` `w:ins` `w:moveTo` `w:sdt`/`w:sdtContent` `w:smartTag` `w:customXml` `w:fldSimple` `w:bdo` `w:dir` | 없음 |
| 불투명(예) | `w:pPr` `w:rPr` `w:del` `w:moveFrom` `w:drawing` `w:pict` `w:object` `mc:AlternateContent` `m:oMath*` `w:instrText` `w:fldChar` `w:sym` 쪽 나눔 `w:br` 각주 참조 책갈피 … | `a:pPr` `a:endParaRPr` `a:fld` `mc:AlternateContent`(수식) |

글자는 XML 이스케이프만 푼다(`_xHHHH_` 는 풀지 않는다 — 그대로 왕복). 요소 이름은 local name 으로 가른다. 안쪽에 든 문단(글상자)은
바깥 문단의 불투명 하위 트리 안에 있고 자기 `at` 으로 따로 고친다.

### 고치기(옛 글자 → 새 글자)

1. 공통 접두 P · 공통 접미 S 를 뗀다(글자 단위, 겹치지 않게). 지울 범위 = 옛 `[P, len−S)`, 넣을 글자 N = 새 `[P, len−S)`.
   - **여러 구간으로 나누기**: 그 가운데(옛 · 새의 바뀐 구간) 안에 똑같은 부분이 **한 글자라도** 있으면, 가장 긴 것(같으면 옛 글자에서
     가장 앞, 그것도 같으면 새 글자에서 가장 앞)을 그대로 두고 그 왼쪽 · 오른쪽을 각각 다시 같은 방법으로 나눈다(difflib 과 같은 방식).
     이렇게 나온 구간(hunk)마다 2~7 을 따로 적용한다 — 한 문단의 떨어진 두 곳을 고쳐도 그 사이 글자의 서식 · 필드가 남는다.
     최소 길이를 두지 않는 까닭: 쪽 번호 필드의 결과는 한 글자다("쪽 1" → "- 쪽 1 -" 에서 "1" 을 지키려면 한 글자도 맞춰야 한다 —
     2026-12-07 실측). 비용 상한: 한 번의 비교는 길이 곱(옛 × 새) 4,000,000 까지, 한 문단 편집의 누적은 20,000,000 까지 —
     넘으면 남은 구간은 나누지 않고 한 구간으로 고친다.
2. 지울 범위의 글자는 자기 `w:t`/`a:t` 에서 빠지고, 범위 안의 `\t` · `\n` 요소는 지운다. 불투명 요소는 범위 안에 있어도 남는다.
3. N 이 들어갈 자리:
   - **지울 글자가 있고 그 첫 글자가 `w:t`/`a:t` 의 글자면 → 그 글자가 있던 자리(그 run)**. Word 에서 글자를 선택하고 치는 것과 같다 —
     하이퍼링크 글자를 통째로 바꿔도 링크 안에 남는다(2026-12-07 실측: 앞 run 에 붙였더니 빈 링크만 남았다).
   - 지울 글자가 없거나(순수 삽입) 첫 지울 것이 `\t`/`\n` 요소면 → **P−1 번째 글자가 든 run** 에 붙는다(앞 글자의 서식을 잇는다 —
     Word 의 타자와 같다). P = 0 이면 첫 원자의 run 맨 앞.
   P−1 이 `\t`/`\n` 요소면: Word 는 그 요소 바로 뒤(같은 run 안), Drawing 은 그 `a:br` 뒤에 새 run(`a:br` 의 `a:rPr` 를 물려받음).
4. 원자가 하나도 없는 문단: 새 run 을 만든다. Word 는 `w:pPr` 뒤(없으면 문단 시작 직후), run 서식은 `w:pPr/w:rPr`(문단 기호 서식)의
   원문 바이트를 복사(안에 `w:ins` `w:del` `w:moveFrom` `w:moveTo` `w:rPrChange` 가 있으면 복사하지 않는다). Drawing 은 `a:endParaRPr`
   앞(없으면 `</a:p>` 앞), 서식은 `a:endParaRPr` 를 `a:rPr` 로 이름만 바꿔 복사. 빈 요소 `<w:p/>` · `<a:p/>` 는 속성을 지킨 채 펼친다.
5. N 안의 `\t` · `\n`: Word 는 run 안에서 `<w:t>…</w:t><w:tab/><w:t>…</w:t><w:br/>` 로 가른다. Drawing 은 `\n` 에서 run 을 갈라
   `<a:r>rPr<a:t>앞</a:t></a:r><a:br>rPr</a:br><a:r>rPr<a:t>뒤</a:t></a:r>`(같은 rPr 원문), `\t` 는 `a:t` 안에 그대로.
6. 바꿔 쓰는 단위: Word 는 닿은 `w:t` 요소(항상 `xml:space="preserve"`), Drawing 은 닿은 `a:r` 요소. 글자가 다 빠진 `w:t` · `a:r` 은
   지운다. **닿지 않은 바이트는 그대로다.** 새 요소의 접두사는 문단 태그의 것(`w` · `a` · 없음)을 쓴다.
7. Word 필드(문단 안에서만 따진다 — begin 이 앞 문단에 있는 필드는 보통 글자로 본다). 복합 필드(`w:fldChar` separate ~ end 사이) ·
   `w:fldSimple` 안의 결과 글자는 모형에 들어 편집 상자에 보인다. 필드 종류는 지시문(`w:instrText` 를 이은 것 · `w:instr` 속성)의 첫 낱말로 가른다.
   - **계산되는 필드**(첫 낱말이 `FORMTEXT` · `HYPERLINK` 가 아닌 것 — DATE · PAGE · NUMPAGES · REF · TOC …)의 결과 글자는 **잠긴 글자**다.
     Word 가 열거나 갱신할 때 결과를 다시 만들기 때문에, 그 안을 고치면 글자가 두 번 나오거나 사라진다(2026-12-07 DATE · PAGE 실측).
     - 잠긴 글자를 지우는 구간이 하나라도 있으면 그 저장을 거절한다("필드가 만든 글자는 그대로 두세요" + 그 문단의 옛 글자 앞부분).
     - 새 글자는 잠긴 원자 안에 넣지 않는다: 3번이 고른 자리가 잠긴 원자면, P−1 쪽에서 고른 경우 **그 필드의 end 가 든 run 바로 뒤**
       (`w:fldSimple` 이면 그 요소 바로 뒤)에, P = 0 에서 고른 경우 **그 필드의 begin 이 든 run 바로 앞**(`w:fldSimple` 바로 앞)에 새 run 을
       만든다. 새 run 의 서식은 그 잠긴 글자가 든 run 의 `w:rPr` 원문.
     - 잠긴 글자 **한가운데**에 끼워 넣는 편집도 거절한다(필드 밖으로 옮기면 글자 순서가 요청과 달라진다). end `w:fldChar` 와
       같은 `w:r` 안에서 end 뒤에 글자가 이어지는 드문 문서는 "지원하지 않는 구조"로 거절한다(그 run 뒤에 넣으면 순서가 어긋난다).
   - **고칠 수 있는 필드**(`FORMTEXT` 양식 입력 칸 · `HYPERLINK` 필드형 링크)의 결과 글자는 보통 글자처럼 고친다. 다만 결과 글자가 있던
     필드의 결과가 하나도 남지 않게 되면 그 저장을 거절한다.

### 자체 검증(쓰기 전)

- 새 부품이 끝까지 well-formed.
- 그 부품의 문단 수가 그대로이고, 고친 문단(순서 번호로 짚는다)의 모형 글자 = 요청 글자, **그 밖의 모든 문단의 모형 글자가 그대로**.
- zip 항목 이름 · 순서가 같고, 고치지 않은 항목은 내용이 같다.
- 기존 리더(`read_docx` · `read_pptx`)가 새 파일을 읽는다.

### 잠금 파일

- Excel · PowerPoint: `~$<파일 이름>`.
- Word: 이름(확장자 앞) 글자 수가 6 이하면 `~$<이름>`, 7 이면 첫 글자를, 8 이상이면 앞 두 글자를 `~$` 로 바꾼 것 — 셋 다 본다(글자 단위).

### 화면

- 고칠 수 있는 조건: 커밋 보기 아님 · `fileStamp` 있음 · 문단에 `at` 있음 · 저장 중 아님.
- 문단을 더블클릭하면 `office_paragraph_text` 로 글자를 받아 그 문단 자리에 편집 상자(textarea)를 연다 — 첫 값은 미저장 편집 → 받은 글자.
  Enter = 확정, Shift+Enter = 줄바꿈, Esc = 취소, 바깥 클릭 = 확정. 한글 조합 중 키는 건드리지 않는다.
- 미저장 편집은 모듈 수준 저장소(프로젝트 + 경로 → `part` + `at` → `{ was, text }`)에 둔다. 그 문단은 새 글자를 첫 글자 run 의 서식으로
  한 덩어리로 그리고 왼쪽에 표시 줄을 둔다(같은 `at` 의 둘째 블록부터는 그리지 않는다). 저장하면 다시 읽어 실제 서식으로 돌아온다.
- 도구 줄 [저장 (N)] · [되돌리기] · Ctrl+S, 저장 · 충돌 · 백업 알림은 Excel 과 같다. 충돌 뒤 새로 고치면 주소가 낡을 수 있다 —
  저장이 "문서가 바뀌어 적용할 수 없습니다" 로 거절하면 되돌린 뒤 다시 고친다.
- PowerPoint 는 가운데 큰 슬라이드에서만 고친다(축소 그림은 미저장 글자만 반영).

### 2차 실측에서 보탠 것(2026-12-07)

실제 Word · PowerPoint(Microsoft 365, Windows 11)로 저장본을 열어 확인했다. 깨뜨린 대조 표본은 두 프로그램 모두 열기를 거절했다.

- **확인된 것**: Word 본문 · 탭/줄바꿈 문단 · 빈 표 칸(문단 기호 서식 14pt · 빨강을 물려받음) · 머리글 · 바닥글 · 각주 · 글상자,
  PowerPoint 제목 · 글머리 기호(줄바꿈 추가) · 표 칸 · 빈 칸 · 글상자. 복구 창 없이 열리고, 고친 부품만 바뀐다(Word 한 번 저장에
  본문 · 머리글 · 각주 세 부품, PowerPoint 는 고친 슬라이드 부품뿐). 첫 저장 백업 = 원본과 바이트 동일, 이어 저장은 백업을 늘리지 않는다.
- **거절 경로**(모두 파일 바이트 불변 · 임시 파일 없음): 낡은 stamp, `was` 불일치, 없는 `at`, 허용 안 된 부품(`word/styles.xml` ·
  `../` · 테마), 제어 문자, 편집 0건, 프로젝트 밖 경로, 확장자 불일치, Word · PowerPoint 잠금 파일, 좋은 편집 + 나쁜 편집 섞기.
- **실측이 규칙을 바꾼 세 곳**:
  1. 한 구간 치환이던 첫 구현은 떨어진 두 곳을 고치면 사이 run 의 기울임을 지웠다 → 여러 구간 나누기(1번). 고친 뒤 Word 가
     `[굵은 글씨와 |굵게][기울임꼴 |기울임][그리고 보통 글자]`, PowerPoint 가 `[으뜸 항목|굵게][은][ 굵|기울임][게 시작합니요]` 로 읽는다.
  2. 하이퍼링크 글자를 바꾸면 새 글자가 앞 run 에 붙고 빈 링크만 남았다 → 지운 글자가 있던 자리에 넣기(3번). 고친 뒤 Word 의
     `Hyperlinks(1)` 이 "이곳 -> https://example.com/".
  3. DATE 필드 결과를 비우면 Word 가 열면서 결과를 다시 만들어 날짜가 두 번 나왔다("어제는 2026-12-07 이었습2026-12-07니다") →
     계산되는 필드의 글자 잠금(7번). 고친 뒤 "어제는 2026-12-07 이었습니다" 는 필드 run 이 바이트 그대로이고, 바닥글 "쪽 1" →
     "- 쪽 1 -" 은 " -" 가 end run 뒤 새 run 에 들어가며, 필드 글자를 지우는 편집은 알림과 함께 거절되고 편집은 화면에 남는다.
- **충돌 흐름**: 편집 중 파일이 바깥에서 바뀌면 저장이 거절되고 편집은 남는다. [새로 고침] 뒤 그 문단의 글자와 주소가 그대로면
  다시 저장이 통과하고, 달라졌으면 "문서가 바뀌어 적용할 수 없습니다" 로 거절된다.
- **알려진 화면 한계**(저장물에는 영향 없음): 빈 문단의 편집 상자 글꼴은 문단 기호 서식이 아니라 기본값이다. 미저장 문단은 저장 전까지
  각주 번호 · 그림이 보이지 않는다. PowerPoint 의 빈 자리 표시자는 리더가 도형으로 내보내지 않아 고칠 수 없고, 슬라이드 번호
  (`a:fld`)는 편집 상자에 글자가 보이지 않는다. `mc:AlternateContent` 는 Choice 쪽만 고쳐 Fallback 에는 옛 글자가 남는다.
- **뒤이어 확인한 것(2026-12-08)**: 매크로 사용 형식(`.xlsm` · `.docm` · `.pptm`)을 실제 Office 로 만들어 앱에서 저장한 뒤 다시 열었다 —
  복구 없이 열리고 `macroEnabled` 콘텐츠 형식이 남는다(이 PC 는 VBA 개체 모델 신뢰가 꺼져 있어 `vbaProject.bin` 이 든 파일은 못 만들었다).
  한글 조합은 CDP `Input.imeSetComposition` 모의로 문단 편집 상자 · 셀 편집 상자 모두 통과(조합 중 Enter 는 확정으로 치지 않는다).
  prod 모드(CSP · 번들)는 e2e 78 의 prod 블록이 잰다 — 그림 `naturalWidth > 0` · CSP 위반 0 · 저장 한 바퀴.
- **셀을 고른 채 바로 친 한글의 첫 글자가 영문으로 들어감(2026-12-08 사용자 실기: "ㅎ" → "g" 뒤부터 한글)**: 포커스가 입력할 수 없는
  격자에 있어 입력기가 꺼져 있었고, 첫 키를 받은 뒤에야 편집 상자로 포커스를 옮겼기 때문이다. 고침 — 고칠 수 있는 칸을 고른 동안
  입력 상자를 늘 두고(쉬는 동안 투명) 포커스를 거기 둔다. 타자가 시작되면 같은 요소가 편집 상자가 된다(`XlsxView` 의 `focusGrid`).
  회귀 단언은 e2e 78(고르기만 한 칸의 포커스가 입력 상자인지 · keydown 없이 시작한 조합이 편집으로 이어지는지).
- **미실측**: 실제 매크로가 든 파일, macOS · Linux 실기, LibreOffice 등 다른 프로그램의 잠금 파일 이름.
