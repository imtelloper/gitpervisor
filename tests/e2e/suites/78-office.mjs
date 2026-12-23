// Office 문서 — Excel · Word · PowerPoint 보기와 셀 · 문단 글자 수정 · 저장(DOCS/office-viewer-design.md「④ 수정 · 저장」 1차 · 2차).
//
// 지키는 계약 — 전부 **실제 마우스 · 키 입력(CDP Input.*)과 DOM · 디스크**로 잰다. 스토어 훅으로 상태를 넣지 않는다:
//   1. 보기: 트리에서 세 파일을 열면 셀 값 · 수식 결과 · 문단 · 표 · 그림 · 슬라이드 제목이 그려진다.
//   2. xlsx: 셀 더블클릭 → 타자 → Enter → Ctrl+S. 시트 XML 에 새 값, 손대지 않는 zip 항목은 **압축 바이트 그대로 · 순서 그대로**,
//      백업(`app_local_data_dir/office-backups/<stem>.<시각>.<해시>.<확장자>`)이 원본과 바이트 동일.
//   3. docx: 한 문단의 떨어진 두 곳을 고치면 사이의 기울임 run XML 이 바이트 그대로 남고, 하이퍼링크 글자를 바꾸면 새 글자가
//      `w:hyperlink` 안에 있다. 안 고친 부품(styles 등)은 바이트 그대로.
//   4. 필드 잠금: DATE 필드 결과를 지우는 저장은 거절(파일 불변 · [저장 (N)] 남음), 필드 앞뒤만 고치면 통과하고 필드 run 은 바이트 그대로.
//   5. 충돌: 미저장 편집이 있는 채로 바깥에서 파일을 다시 쓰고 Ctrl+S → 거절, 파일은 바깥에서 쓴 바이트, 편집 남음.
//   6. 잠금 파일 `~$<이름>` 이 옆에 있으면 거절(파일 불변) — 지우면 같은 편집이 저장된다(양성 대조).
//   7. pptx: 제목을 고쳐 저장하면 그 슬라이드 부품에 새 글자.
//   8. [되돌리기] → 미저장 표시가 사라지고 파일 불변.
//
// 창의 DEV 여부로 두 모드를 가른다(72-avif-convert.mjs 와 같은 구분). 훅을 쓰지 않으므로 **같은 단언이 두 모드에서 돈다**:
//   prod 모드(`node tests/e2e/shard.mjs prod` — 프로덕션 번들 + security.csp)에서는 덧붙여 회차 동안 CSP 위반 0, 그리고 이 창에 CSP 가
//   실제로 걸려 있다는 양성 대조(메인 스레드 WASM 컴파일 거절)를 본다. docx 그림은 blob: URL 로 그려지므로 CSP 가 blob: 그림을 막으면
//   "그림 naturalWidth > 0" 이 빨개진다.
//
// 픽스처는 실제 Office 파일이 아니라 스위트 안에서 만든 최소 OOXML(STORE zip)이다 — 리더가 받아들이는 모양은 Rust 의
// `#[cfg(test)]` 픽스처(ooxml_text_edit.rs · xlsx_write.rs · docx.rs)에서 베꼈다. 회차마다 다른 폴더 · 파일 이름을 써서
// 백업 폴더(dev 앱 · 샤드끼리 공유)에서 자기 백업만 찾아 지운다.
import { randomBytes } from "node:crypto";
import { existsSync, mkdirSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

import { ooxmlZipRead, ooxmlZipWrite } from "../lib/ooxml-zip.mjs";

export const name = "Office 문서 (보기 · Excel 셀 / Word · PowerPoint 문단 저장 · 필드 잠금 · 충돌 · 잠금 파일 · 되돌리기 — prod 모드도)";

const sleep = (ms) => new Promise((res) => setTimeout(res, ms));
const J = JSON.stringify;
/** Windows · Linux 는 Ctrl(2), macOS 는 ⌘(4) — 뷰어의 isMod 와 같은 규칙. */
const MOD = process.platform === "darwin" ? 4 : 2;
const DEV_IDENTIFIER = JSON.parse(
  readFileSync(fileURLToPath(new URL("../../../src-tauri/tauri.dev.conf.json", import.meta.url)), "utf8"),
).identifier;

async function poll(fn, ok, tries = 40, ms = 250) {
  let v;
  for (let i = 0; i < tries; i++) {
    v = await fn().catch(() => null);
    if (ok(v)) return v;
    await sleep(ms);
  }
  return v;
}

// ── 픽스처(최소 OOXML) ───────────────────────────────────────────────────────────────────────────
const NS_REL = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const NS_PKG_REL = "http://schemas.openxmlformats.org/package/2006/relationships";
const rel = (id, type, target, extra = "") => `<Relationship Id="${id}" Type="${NS_REL}/${type}" Target="${target}"${extra}/>`;
const rels = (...items) => `<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="${NS_PKG_REL}">${items.join("")}</Relationships>`;
const types = (...overrides) =>
  `<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">` +
  `<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/>` +
  `<Default Extension="png" ContentType="image/png"/>${overrides.map(([p, t]) => `<Override PartName="${p}" ContentType="${t}"/>`).join("")}</Types>`;

const XLSX_SHEET_PART = "xl/worksheets/sheet1.xml";
export function buildXlsx() {
  const S = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
  return ooxmlZipWrite([
    ["[Content_Types].xml", types(
      ["/xl/workbook.xml", "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"],
      ["/xl/worksheets/sheet1.xml", "application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"],
      ["/xl/styles.xml", "application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml"],
      ["/xl/sharedStrings.xml", "application/vnd.openxmlformats-officedocument.spreadsheetml.sharedStrings+xml"],
    )],
    ["_rels/.rels", rels(rel("rId1", "officeDocument", "xl/workbook.xml"))],
    ["docProps/app.xml", "<Properties><Application>gpv-e2e</Application></Properties>"],
    ["xl/workbook.xml", `<?xml version="1.0" encoding="UTF-8" standalone="yes"?><workbook xmlns="${S}" xmlns:r="${NS_REL}"><workbookPr/><sheets><sheet name="Data" sheetId="1" r:id="rId1"/></sheets><calcPr calcId="191029"/></workbook>`],
    ["xl/_rels/workbook.xml.rels", rels(rel("rId1", "worksheet", "worksheets/sheet1.xml"), rel("rId2", "styles", "styles.xml"), rel("rId3", "sharedStrings", "sharedStrings.xml"))],
    ["xl/styles.xml", `<?xml version="1.0" encoding="UTF-8" standalone="yes"?><styleSheet xmlns="${S}"><fonts count="1"><font><sz val="11"/><name val="Calibri"/></font></fonts><fills count="2"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill></fills><borders count="1"><border/></borders><cellXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/></cellXfs></styleSheet>`],
    ["xl/sharedStrings.xml", `<sst xmlns="${S}" count="3" uniqueCount="3"><si><t>이름</t></si><si><t>수량</t></si><si><t>사과</t></si></sst>`],
    // 문자열 셀(A2 사과) · 숫자 셀(B2 42) · 수식 셀(C2 = B2*2, 저장된 결과 84)
    [XLSX_SHEET_PART, `<?xml version="1.0" encoding="UTF-8" standalone="yes"?><worksheet xmlns="${S}"><dimension ref="A1:C2"/><sheetData><row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1" t="s"><v>1</v></c></row><row r="2"><c r="A2" t="s"><v>2</v></c><c r="B2"><v>42</v></c><c r="C2"><f>B2*2</f><v>84</v></c></row></sheetData></worksheet>`],
  ]);
}

const DOCX_BODY_PART = "word/document.xml";
/** 저장 뒤 바이트 그대로 남아야 하는 조각 — 문서 XML 에서 그대로 찾는다. */
const DOCX_ITALIC_RUN = `<w:r><w:rPr><w:i/></w:rPr><w:t xml:space="preserve">기울임꼴 </w:t></w:r>`;
const DOCX_FIELD_RUNS = String.raw`<w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> DATE \@ "yyyy-MM-dd" </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>2026-12-07</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r>`;
/** 1×1 RGBA PNG(docx.rs 시험의 PNG_1X1 과 같은 바이트). */
const PNG_1X1 = Buffer.from(
  "89504E470D0A1A0A0000000D49484452000000010000000108060000001F15C4890000000D49444154789C6300010000050001" +
    "0D0A2DB40000000049454E44AE426082",
  "hex",
);
export function buildDocx(firstParagraph = "첫 문단입니다") {
  const body = [
    `<w:p><w:r><w:t>${firstParagraph}</w:t></w:r></w:p>`,
    `<w:p><w:r><w:rPr><w:b/></w:rPr><w:t xml:space="preserve">굵은 글씨와 </w:t></w:r>${DOCX_ITALIC_RUN}<w:r><w:t>그리고 보통 글자</w:t></w:r></w:p>`,
    `<w:p><w:r><w:t xml:space="preserve">자세한 내용은 </w:t></w:r><w:hyperlink r:id="rId20"><w:r><w:rPr><w:color w:val="0563C1"/><w:u w:val="single"/></w:rPr><w:t>여기</w:t></w:r></w:hyperlink><w:r><w:t xml:space="preserve"> 를 보세요</w:t></w:r></w:p>`,
    `<w:p><w:r><w:t xml:space="preserve">어제는 </w:t></w:r>${DOCX_FIELD_RUNS}<w:r><w:t xml:space="preserve"> 이었습니다</w:t></w:r></w:p>`,
    // 빈 칸이 있는 표
    `<w:tbl><w:tblPr><w:tblW w:w="0" w:type="auto"/></w:tblPr><w:tblGrid><w:gridCol w:w="2400"/><w:gridCol w:w="2400"/></w:tblGrid>` +
      `<w:tr><w:tc><w:p><w:r><w:t>항목</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>값</w:t></w:r></w:p></w:tc></w:tr>` +
      `<w:tr><w:tc><w:p><w:r><w:t>가</w:t></w:r></w:p></w:tc><w:tc><w:p/></w:tc></w:tr></w:tbl>`,
    // 그림 1장(100×50px)
    `<w:p><w:r><w:drawing><wp:inline><wp:extent cx="952500" cy="476250"/><wp:docPr id="1" name="Picture 1"/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:blipFill><a:blip r:embed="rId10"/></pic:blipFill><pic:spPr><a:xfrm><a:ext cx="952500" cy="476250"/></a:xfrm></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>`,
    `<w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>`,
  ].join("");
  const W = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
  return ooxmlZipWrite([
    ["[Content_Types].xml", types(
      ["/word/document.xml", "application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"],
      ["/word/styles.xml", "application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"],
    )],
    ["_rels/.rels", rels(rel("rId1", "officeDocument", "word/document.xml"))],
    [DOCX_BODY_PART, `<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="${W}" xmlns:r="${NS_REL}" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture"><w:body>${body}</w:body></w:document>`],
    ["word/_rels/document.xml.rels", rels(
      rel("rId1", "styles", "styles.xml"),
      rel("rId10", "image", "media/image1.png"),
      rel("rId20", "hyperlink", "https://example.com/", ` TargetMode="External"`),
    )],
    ["word/styles.xml", `<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:styles xmlns:w="${W}"><w:docDefaults><w:rPrDefault><w:rPr><w:sz w:val="22"/></w:rPr></w:rPrDefault></w:docDefaults></w:styles>`],
    ["word/media/image1.png", PNG_1X1],
  ]);
}

const PPTX_SLIDE_PART = "ppt/slides/slide1.xml";
export function buildPptx() {
  const A = "http://schemas.openxmlformats.org/drawingml/2006/main";
  const P = "http://schemas.openxmlformats.org/presentationml/2006/main";
  const shape = (id, nm, [x, y, cx, cy], paras) =>
    `<p:sp><p:nvSpPr><p:cNvPr id="${id}" name="${nm}"/><p:cNvSpPr txBox="1"/><p:nvPr/></p:nvSpPr><p:spPr><a:xfrm><a:off x="${x}" y="${y}"/><a:ext cx="${cx}" cy="${cy}"/></a:xfrm></p:spPr><p:txBody><a:bodyPr/>${paras}</p:txBody></p:sp>`;
  const bullet = (text) =>
    `<a:p><a:pPr marL="342900" indent="-342900"><a:buFont typeface="Arial"/><a:buChar char="•"/></a:pPr><a:r><a:rPr lang="ko-KR" sz="2400"/><a:t>${text}</a:t></a:r></a:p>`;
  const tree = (root) =>
    `<p:${root} xmlns:a="${A}" xmlns:p="${P}"><p:cSld><p:spTree><p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/></p:spTree></p:cSld></p:${root}>`;
  const slide =
    `<?xml version="1.0" encoding="UTF-8" standalone="yes"?><p:sld xmlns:a="${A}" xmlns:r="${NS_REL}" xmlns:p="${P}"><p:cSld><p:spTree><p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/>` +
    shape(2, "Title", [457200, 274638, 8229600, 1143000], `<a:p><a:r><a:rPr lang="ko-KR" sz="4000" b="1"/><a:t>분기 보고</a:t></a:r></a:p>`) +
    shape(3, "Body", [457200, 1600200, 8229600, 4525963], bullet("첫째 항목") + bullet("둘째 항목")) +
    `</p:spTree></p:cSld></p:sld>`;
  return ooxmlZipWrite([
    ["[Content_Types].xml", types(
      ["/ppt/presentation.xml", "application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml"],
      ["/ppt/slides/slide1.xml", "application/vnd.openxmlformats-officedocument.presentationml.slide+xml"],
      ["/ppt/slideLayouts/slideLayout1.xml", "application/vnd.openxmlformats-officedocument.presentationml.slideLayout+xml"],
      ["/ppt/slideMasters/slideMaster1.xml", "application/vnd.openxmlformats-officedocument.presentationml.slideMaster+xml"],
    )],
    ["_rels/.rels", rels(rel("rId1", "officeDocument", "ppt/presentation.xml"))],
    ["ppt/presentation.xml", `<p:presentation xmlns:p="${P}" xmlns:r="${NS_REL}"><p:sldIdLst><p:sldId id="256" r:id="rId2"/></p:sldIdLst><p:sldSz cx="9144000" cy="6858000"/></p:presentation>`],
    ["ppt/_rels/presentation.xml.rels", rels(rel("rId1", "slideMaster", "slideMasters/slideMaster1.xml"), rel("rId2", "slide", "slides/slide1.xml"))],
    [PPTX_SLIDE_PART, slide],
    ["ppt/slides/_rels/slide1.xml.rels", rels(rel("rId1", "slideLayout", "../slideLayouts/slideLayout1.xml"))],
    ["ppt/slideLayouts/slideLayout1.xml", tree("sldLayout")],
    ["ppt/slideLayouts/_rels/slideLayout1.xml.rels", rels(rel("rId1", "slideMaster", "../slideMasters/slideMaster1.xml"))],
    ["ppt/slideMasters/slideMaster1.xml", tree("sldMaster")],
  ]);
}

/**
 * 저장 전후 zip 비교 — `changed` 밖의 항목은 이름 · 순서 · 압축 방식 · **압축 바이트** 가 같아야 한다.
 * 돌려주는 값: { ok, detail, part(name) → 새 내용 문자열 }.
 */
function zipDiff(before, after, changed) {
  const a = ooxmlZipRead(before);
  const b = ooxmlZipRead(after);
  const namesA = a.map((e) => e.name);
  const namesB = b.map((e) => e.name);
  const bad = [];
  if (J(namesA) !== J(namesB)) bad.push(`항목 목록 ${J(namesA)} → ${J(namesB)}`);
  for (const ea of a) {
    if (changed.includes(ea.name)) continue;
    const eb = b.find((e) => e.name === ea.name);
    if (!eb) continue;
    if (eb.method !== ea.method || !eb.raw.equals(ea.raw)) bad.push(`${ea.name}: 방식 ${ea.method}→${eb.method} · ${ea.raw.length}B→${eb.raw.length}B`);
  }
  const part = (n) => b.find((e) => e.name === n)?.data.toString("utf8") ?? "";
  const untouched = namesA.filter((n) => !changed.includes(n));
  return { ok: bad.length === 0 && untouched.length > 0, detail: bad.length ? bad.join(" | ") : `그대로=${J(untouched)}`, part };
}

// ── CDP 실제 입력 ────────────────────────────────────────────────────────────────────────────────
const KEYS = {
  Enter: { key: "Enter", code: "Enter", windowsVirtualKeyCode: 13 },
  Escape: { key: "Escape", code: "Escape", windowsVirtualKeyCode: 27 },
  a: { key: "a", code: "KeyA", windowsVirtualKeyCode: 65 },
  s: { key: "s", code: "KeyS", windowsVirtualKeyCode: 83 },
};

export async function run({ cdp, report: r, fix }) {
  const prod = !(await cdp.eval("!!window.__gpv?.ui").catch(() => false));
  if (prod) {
    const origin = await cdp.eval("location.origin").catch(() => null);
    // dev 훅도 없고 앱 프로토콜도 아니면 엉뚱한 앱 · 빌드에 붙은 것이다 — skip 이 아니라 실패.
    if (!r.check("(prod) 훅 없는 창의 origin 이 http://tauri.localhost 다", origin === "http://tauri.localhost", `origin=${origin}`)) return;
  }

  const send = async (method, params) => {
    const res = await cdp._send(method, params);
    if (res.error) throw new Error(`${method}: ${res.error.message}`);
    return res.result;
  };
  const press = async (name, modifiers = 0, commands) => {
    const k = KEYS[name];
    const base = { ...k, nativeVirtualKeyCode: k.windowsVirtualKeyCode, modifiers };
    await send("Input.dispatchKeyEvent", { ...base, type: "rawKeyDown", ...(commands ? { commands } : null) });
    await send("Input.dispatchKeyEvent", { ...base, type: "keyUp" });
  };
  const mouse = async (x, y, clicks) => {
    await send("Input.dispatchMouseEvent", { type: "mouseMoved", x, y, button: "none", buttons: 0 });
    for (let n = 1; n <= clicks; n++) {
      await send("Input.dispatchMouseEvent", { type: "mousePressed", x, y, button: "left", buttons: 1, clickCount: n });
      await send("Input.dispatchMouseEvent", { type: "mouseReleased", x, y, button: "left", buttons: 0, clickCount: n });
    }
  };
  /** 상자의 글자를 통째로 바꾼다 — 전체 선택(Ctrl+A) 뒤 입력. insertText 는 IME 확정과 같은 입력 경로다. */
  const replaceText = async (text) => {
    await press("a", MOD, ["selectAll"]);
    await send("Input.insertText", { text });
  };
  const saveKey = () => press("s", MOD);

  /** 보이는 Office 보기 루트(그 종류) 안의 식. `$root` 로 루트, `$bar` 로 도구 줄을 쓴다. */
  const inRoot = (kind, body) =>
    cdp.eval(`(() => {
      const $root = [...document.querySelectorAll('[data-gpv="office-${kind}"]')].find((e) => e.offsetWidth > 0);
      if (!$root) return null;
      const $bar = $root.firstElementChild;
      ${body}
    })()`);
  /**
   * 루트 안(도구 줄 · 편집 상자 밖)에서 **자기 글자 노드**가 맞는 요소를 찾아 화면 가운데로 굴린 뒤 중심 좌표(없으면 null).
   * 자식 요소 수로 거르지 않는다 — 미저장 칸은 글자 옆에 모서리 표시 span 을 품는다. xlsx 는 그리드(tabindex=0) 안에서만 —
   * 도구 줄의 선택 칸 글자와 섞이지 않게.
   */
  const textAt = (kind, text, exact, scroll) =>
    inRoot(
      kind,
      `const scope = ${J(kind)} === "xlsx" ? $root.querySelector('[tabindex="0"]') : $root;
      if (!scope) return null;
      const own = (e) => [...e.childNodes].filter((n) => n.nodeType === 3).map((n) => n.data).join("");
      const el = [...scope.querySelectorAll("*")].find((e) => e.offsetWidth > 0 && !$bar.contains(e) &&
        e.tagName !== "TEXTAREA" && e.tagName !== "INPUT" && (${exact} ? own(e) === ${J(text)} : own(e).includes(${J(text)})));
      if (!el) return null;
      if (${scroll}) el.scrollIntoView({ block: "center", inline: "center" });
      const b = el.getBoundingClientRect();
      return { x: Math.round(b.left + b.width / 2), y: Math.round(b.top + b.height / 2) };`,
    );
  const leafAt = (kind, text, exact = false) => textAt(kind, text, exact, true);
  const hasLeaf = async (kind, text, exact = false) => !!(await textAt(kind, text, exact, false));
  /** [저장 (N)] 의 N — 버튼이 없으면 0. */
  const pendingCount = (kind) =>
    inRoot(kind, `const b = $root.querySelector('[data-gpv="office-save"]'); if (!b) return 0; const m = /\\((\\d+)\\)/.exec(b.textContent || ""); return m ? Number(m[1]) : -1;`);
  /** 편집 상자(docx · pptx = textarea, xlsx = 셀 주소 aria-label 의 input)의 값 — 상자가 없으면 null. 포커스까지 본다. */
  const editorValue = (kind, sel) =>
    inRoot(kind, `const el = $root.querySelector(${J(sel)}); return el ? { value: el.value, focused: document.activeElement === el } : null;`);
  const toastTexts = () =>
    cdp.eval(`[...document.querySelectorAll("span.select-text.break-all")].map((e) => e.textContent || "")`).then((v) => (Array.isArray(v) ? v : []));
  /** 이 동작 뒤에 새로 뜬 토스트(정규식) — 앞에 같은 글의 토스트가 있었으면 그 수보다 많아질 때까지. */
  const waitToast = async (re, before) => {
    const n0 = before.filter((t) => re.test(t)).length;
    const list = await poll(toastTexts, (v) => v.filter((t) => re.test(t)).length > n0, 60, 200);
    return (list || []).filter((t) => re.test(t)).at(-1) ?? null;
  };
  const clickEl = async (expr) => {
    const pt = await cdp.eval(`(() => { const el = ${expr}; if (!el) return null; el.scrollIntoView({ block: "center" });
      const b = el.getBoundingClientRect(); return { x: Math.round(b.left + b.width / 2), y: Math.round(b.top + b.height / 2) }; })()`);
    if (pt) await mouse(pt.x, pt.y, 1);
    return !!pt;
  };

  // ── 픽스처 ──
  const tag = randomBytes(3).toString("hex");
  const DIR = `gpv-office-${tag}`;
  const NAMES = { xlsx: `x-${tag}.xlsx`, docx: `w-${tag}.docx`, pptx: `p-${tag}.pptx` };
  const abs = (kind) => join(fix.repo, DIR, NAMES[kind]);
  const relPath = (kind) => `${DIR}/${NAMES[kind]}`;
  const read = (kind) => readFileSync(abs(kind));
  const LOCK = join(fix.repo, DIR, `~$${NAMES.docx}`);
  mkdirSync(join(fix.repo, DIR), { recursive: true });
  const ORIG = { xlsx: buildXlsx(), docx: buildDocx(), pptx: buildPptx() };
  for (const k of Object.keys(ORIG)) writeFileSync(abs(k), ORIG[k]);
  const backupDirs = new Set();
  if (process.env.LOCALAPPDATA) backupDirs.add(join(process.env.LOCALAPPDATA, DEV_IDENTIFIER, "office-backups"));
  const origSel = prod ? null : await cdp.eval("window.__gpv.ui.getState().selectedProjectId").catch(() => null);

  try {
    // ── 트리에서 픽스처 폴더를 연다(72 와 같은 동선 · 실제 클릭) ──
    if (prod) {
      // 러너의 add_project 는 원시 invoke 라 화면의 프로젝트 목록 캐시가 모른다 — 훅이 없으니 창을 다시 불러 처음부터 읽힌다.
      await send("Page.reload", {});
      await sleep(1500);
    }
    const ITEM = `[data-project-id=${J(fix.projectId)}]`;
    const DIR_ROW = `[data-tree-row][data-tree-path=${J(DIR)}][data-tree-isdir="1"]`;
    const visibleEl = (sel) => `[...document.querySelectorAll(${J(sel)})].find((e) => e.offsetWidth > 0)`;
    const item = await poll(() => cdp.eval(`!!${visibleEl(ITEM)}`), (v) => v === true, 80);
    if (!r.check("사이드바에 픽스처 프로젝트", item === true)) return;
    await clickEl(visibleEl(ITEM));
    const dirRow = await poll(() => cdp.eval(`!!${visibleEl(DIR_ROW)}`), (v) => v === true, 60);
    if (!r.check("트리에 픽스처 폴더 행", dirRow === true, DIR)) return;
    // 화살표는 한 번 눌러도 펼친다(FileTreePanel 폴더 행).
    await clickEl(`${visibleEl(DIR_ROW)}?.querySelector("svg")`);

    // CSP 위반 기록 — 회차 끝에 prod 에서만 판정한다(dev 창엔 CSP 가 없어 '0' 이 항상 참이다).
    await cdp.eval(`(() => {
      window.__gpvOfficeCsp = [];
      window.__gpvOfficeCspOn = (e) => window.__gpvOfficeCsp.push(e.effectiveDirective + " " + (e.blockedURI || e.sample || ""));
      document.addEventListener("securitypolicyviolation", window.__gpvOfficeCspOn);
      return true;
    })()`);

    const openFile = async (kind, probe) => {
      const row = `[data-tree-row][data-tree-path=${J(relPath(kind))}]`;
      const seen = await poll(() => cdp.eval(`!!${visibleEl(row)}`), (v) => v === true, 40);
      if (!r.check(`${kind}: 트리에 파일 행`, seen === true, relPath(kind))) return false;
      await clickEl(visibleEl(row));
      const shown = await poll(() => hasLeaf(kind, probe), (v) => v === true, 80);
      return r.check(`(보기) ${kind}: 열면 "${probe}" 가 그려진다`, shown === true, shown === null ? "보기 루트 없음" : "");
    };

    // ════════ xlsx ════════
    await (async () => {
      if (!(await openFile("xlsx", "사과"))) return;
      const shown = { num: await hasLeaf("xlsx", "42", true), formula: await hasLeaf("xlsx", "84", true), head: await hasLeaf("xlsx", "수량", true) };
      r.check("(보기) xlsx: 숫자 셀 42 · 수식 셀의 저장된 결과 84 · 머리 글자 '수량'", shown.num && shown.formula && shown.head, J(shown));

      const pt = await leafAt("xlsx", "42", true);
      if (!r.check("xlsx: B2(42) 칸 위치", !!pt)) return;
      // 칸을 고르기만 한 상태의 포커스 — 입력할 수 없는 요소(격자)에 있으면 한글 입력기가 꺼져, 바로 친 첫 글자가 영문으로
      // 들어간다(2026-12-08 사용자 보고: "ㅎ" 이 "g" 로). 실제 입력기는 모의할 수 없으니 그 원인을 잰다: 포커스가 입력 상자에
      // 있고, keydown 없이 시작한 조합(CDP imeSetComposition 은 입력 가능한 요소에서만 먹는다)이 편집으로 이어진다.
      await mouse(pt.x, pt.y, 1);
      const cellEditor = () =>
        cdp.eval(`(() => { const a = document.activeElement; return { input: a instanceof HTMLInputElement, gpv: a?.getAttribute("data-gpv") ?? null, label: a?.getAttribute("aria-label") ?? null, editing: a?.getAttribute("data-editing") ?? null, value: a?.value ?? null }; })()`);
      const idle = await poll(cellEditor, (v) => v?.input === true && v.label === "B2", 20, 150);
      r.check(
        "xlsx: 칸을 고르기만 해도 포커스가 입력 상자에 있다(편집은 아직 아님) — 한글 입력기가 켜져 있을 조건",
        idle?.input === true && idle.gpv === "office-cell-editor" && idle.label === "B2" && idle.editing === null && idle.value === "",
        J(idle),
      );
      await send("Input.imeSetComposition", { text: "ㅎ", selectionStart: 1, selectionEnd: 1 });
      await send("Input.imeSetComposition", { text: "한", selectionStart: 1, selectionEnd: 1 });
      const composing = await poll(cellEditor, (v) => v?.editing === "true", 20, 150);
      r.check("xlsx: 고른 칸에서 바로 시작한 한글 조합이 그 칸의 편집으로 이어진다(첫 글자부터 한글)", composing?.editing === "true" && composing.value === "한" && composing.label === "B2", J(composing));
      await send("Input.insertText", { text: "한" });
      await press("Escape");
      const cancelled = await poll(cellEditor, (v) => v?.editing === null, 20, 150);
      r.check("xlsx: Esc 로 그 편집을 버리면 미저장 표시가 없고 칸은 그대로 42", cancelled?.editing === null && (await pendingCount("xlsx")) === 0 && (await hasLeaf("xlsx", "42", true)), J(cancelled));

      await mouse(pt.x, pt.y, 2);
      const ed = await poll(() => editorValue("xlsx", 'input[aria-label="B2"]'), (v) => v?.focused === true && v.value === "42", 20, 150);
      if (!r.check("xlsx: 더블클릭하면 B2 편집 상자가 원래 값으로 열리고 포커스를 받는다", ed?.value === "42" && ed.focused, J(ed))) return;
      await replaceText("123");
      await press("Enter");
      const pend = await poll(() => pendingCount("xlsx"), (v) => v === 1, 20, 150);
      const shows = await hasLeaf("xlsx", "123", true);
      r.check("xlsx: Enter 뒤 [저장 (1)] 이 뜨고 칸에 친 글자가 보인다(아직 디스크는 그대로)", pend === 1 && shows && read("xlsx").equals(ORIG.xlsx), `N=${pend} · 칸=${shows}`);

      const before = await toastTexts();
      await saveKey();
      const disk = await poll(async () => read("xlsx"), (b) => !b.equals(ORIG.xlsx), 60, 200);
      const toast = await waitToast(/원본 백업: /, before);
      if (!r.check("xlsx: Ctrl+S 로 파일이 바뀐다", !disk.equals(ORIG.xlsx), toast ?? "토스트 없음")) return;
      const d = zipDiff(ORIG.xlsx, disk, [XLSX_SHEET_PART, "xl/workbook.xml"]);
      const sheet = d.part(XLSX_SHEET_PART);
      r.check(
        "xlsx: 시트 XML 의 B2 가 <v>123</v> 이 되고 옛 값 42 는 없다 · A2 · C2 수식은 그대로",
        /<c r="B2"><v>123<\/v><\/c>/.test(sheet) && !sheet.includes("<v>42</v>") && sheet.includes(`<c r="C2"><f>B2*2</f><v>84</v></c>`) && sheet.includes(`<c r="A2" t="s"><v>2</v></c>`),
        sheet.slice(sheet.indexOf("<sheetData>"), sheet.indexOf("</sheetData>") + 12),
      );
      r.check("xlsx: 시트 · workbook 밖의 zip 항목은 압축 바이트 그대로 · 순서 그대로", d.ok, d.detail);
      r.check("xlsx: workbook.xml 의 calcPr 에 fullCalcOnLoad=\"1\"(다시 계산 요청)", /<calcPr[^>]*fullCalcOnLoad="1"/.test(d.part("xl/workbook.xml")), d.part("xl/workbook.xml").slice(-120));

      const backupPath = toast ? toast.replace(/^.*원본 백업: /, "").trim() : null;
      if (backupPath) backupDirs.add(dirname(backupPath));
      const stem = NAMES.xlsx.replace(/\.xlsx$/, "");
      const expectedDir = process.env.LOCALAPPDATA ? join(process.env.LOCALAPPDATA, DEV_IDENTIFIER, "office-backups") : null;
      const mine = expectedDir && existsSync(expectedDir) ? readdirSync(expectedDir).filter((n) => n.startsWith(`${stem}.`)) : [];
      r.check(
        "xlsx: 백업 하나가 app_local_data_dir/office-backups 에 <stem>.<시각>.<해시>.xlsx 로 생기고 원본과 바이트 동일",
        !!backupPath &&
          existsSync(backupPath) &&
          readFileSync(backupPath).equals(ORIG.xlsx) &&
          (expectedDir === null || dirname(backupPath).toLowerCase() === expectedDir.toLowerCase()) &&
          (expectedDir === null || mine.length === 1) &&
          /^x-[0-9a-f]{6}\.\d{8}-\d{6}\.[0-9a-f]{8}\.xlsx$/i.test(backupPath.split(/[\\/]/).pop() || ""),
        `토스트 경로=${backupPath} · 기대 폴더=${expectedDir} · 내 백업=${J(mine)}`,
      );
      const after = await poll(() => pendingCount("xlsx"), (v) => v === 0, 20, 150);
      const fresh = await poll(() => hasLeaf("xlsx", "123", true), (v) => v === true, 20, 150);
      r.check("xlsx: 저장 뒤 [저장 (N)] 이 사라지고 다시 읽은 칸이 123", after === 0 && fresh === true, `N=${after} · 칸=${fresh}`);
    })();

    // ════════ docx ════════
    await (async () => {
      if (!(await openFile("docx", "첫 문단입니다"))) return;
      const view = {
        italic: await hasLeaf("docx", "기울임꼴"),
        link: await hasLeaf("docx", "여기", true),
        field: await hasLeaf("docx", "2026-12-07"),
        cell: await hasLeaf("docx", "항목", true),
        tds: await inRoot("docx", `return $root.querySelectorAll("td").length;`),
      };
      r.check("(보기) docx: 서식 run · 하이퍼링크 · DATE 필드 결과 · 표(칸 4개) 가 그려진다", view.italic && view.link && view.field && view.cell && view.tds === 4, J(view));
      // 그림은 blob: URL — 릴리스 CSP 의 img-src 가 blob: 을 막으면 여기서 빨개진다(prod 모드에서 의미가 있다).
      const img = await poll(
        () => inRoot("docx", `const i = [...$root.querySelectorAll("img")]; return i.map((e) => ({ w: e.naturalWidth, src: e.src.slice(0, 5), done: e.complete }));`),
        (v) => Array.isArray(v) && v.length > 0 && v.every((e) => e.done && e.w > 0),
        40,
        200,
      );
      r.check(`${prod ? "(prod) " : ""}docx: 그림(1×1 PNG)이 blob: URL 로 실제로 디코딩된다(img naturalWidth > 0)`, Array.isArray(img) && img.length === 1 && img[0].w > 0 && img[0].src === "blob:", J(img));

      /** 문단을 더블클릭해 편집 상자를 열고(받은 글자 = want) 새 글자로 바꿔 Enter. 반환: 상자를 받은 값. */
      const editParagraph = async (kind, probe, want, next) => {
        const pt = await leafAt(kind, probe);
        if (!pt) return { err: `"${probe}" 문단 없음` };
        await mouse(pt.x, pt.y, 2);
        const ed = await poll(() => editorValue(kind, "textarea"), (v) => v?.focused === true, 30, 150);
        if (ed?.value !== want) return { err: `상자 값 ${J(ed)} ≠ ${J(want)}` };
        await replaceText(next);
        await press("Enter");
        const closed = await poll(() => editorValue(kind, "textarea"), (v) => v === null, 20, 150);
        return closed === null ? { ok: true } : { err: `Enter 뒤에도 상자가 남음 ${J(closed)}` };
      };

      // ── 3. 떨어진 두 곳 + 하이퍼링크 → 한 번에 저장 ──
      const e1 = await editParagraph("docx", "굵은 글씨와", "굵은 글씨와 기울임꼴 그리고 보통 글자", "두꺼운 글씨와 기울임꼴 그리고 보통 문자");
      if (!r.check("docx: run 셋 문단을 더블클릭 → 상자에 문단 글자 전체 → 두 곳을 고쳐 Enter", e1.ok, e1.err)) return;
      const e2 = await editParagraph("docx", "자세한 내용은", "자세한 내용은 여기 를 보세요", "자세한 내용은 이곳 를 보세요");
      if (!r.check("docx: 하이퍼링크 문단(링크 밖 글자를 더블클릭) → 링크 글자를 바꿔 Enter", e2.ok, e2.err)) return;
      const n2 = await pendingCount("docx");
      r.check("docx: 미저장 편집 2개 — [저장 (2)] · 디스크는 그대로", n2 === 2 && read("docx").equals(ORIG.docx), `N=${n2}`);
      let before = await toastTexts();
      await saveKey();
      const disk1 = await poll(async () => read("docx"), (b) => !b.equals(ORIG.docx), 60, 200);
      const ok1 = await waitToast(/^저장했습니다/, before);
      if (!r.check("docx: Ctrl+S 로 파일이 바뀌고 저장 알림", !disk1.equals(ORIG.docx) && !!ok1, ok1 ?? "토스트 없음")) return;
      const d1 = zipDiff(ORIG.docx, disk1, [DOCX_BODY_PART]);
      const doc1 = d1.part(DOCX_BODY_PART);
      r.check(
        "docx: 떨어진 두 곳(굵은→두꺼운 · 글자→문자)이 바뀌고 가운데 기울임 run XML 은 바이트 그대로",
        doc1.includes(DOCX_ITALIC_RUN) && doc1.includes("두꺼운") && doc1.includes("보통 문자") && !doc1.includes("굵은") && !doc1.includes("보통 글자"),
        doc1.slice(doc1.indexOf("두꺼운") - 80, doc1.indexOf("보통 문자") + 30),
      );
      const link = /<w:hyperlink\b[^>]*>(.*?)<\/w:hyperlink>/s.exec(doc1)?.[1] ?? "";
      r.check("docx: 새 링크 글자 '이곳' 이 w:hyperlink 안에 있고 옛 글자 '여기' 는 없다", link.includes("이곳") && !doc1.includes("여기"), `hyperlink=${J(link)}`);
      r.check("docx: document.xml 밖의 부품(styles · rels · 그림 · Content_Types)은 압축 바이트 그대로", d1.ok && d1.detail.includes("word/styles.xml"), d1.detail);
      const n1 = await poll(() => pendingCount("docx"), (v) => v === 0, 20, 150);
      r.check("docx: 저장 뒤 [저장 (N)] 이 사라진다", n1 === 0, `N=${n1}`);

      // ── 4. 필드 잠금 ──
      const e3 = await editParagraph("docx", "어제는", "어제는 2026-12-07 이었습니다", "어제는  이었습니다");
      if (!r.check("docx: DATE 필드 문단 — 상자에 필드 결과까지 보인다 → 날짜를 지워 Enter", e3.ok, e3.err)) return;
      before = await toastTexts();
      await saveKey();
      const refused = await waitToast(/필드가 만든 글자는 고칠 수 없습니다/, before);
      await sleep(400);
      const n3 = await pendingCount("docx");
      r.check(
        "docx: 필드 결과를 지우는 저장은 거절된다 — 알림 · 파일 바이트 불변 · [저장 (1)] 남음",
        !!refused && read("docx").equals(disk1) && n3 === 1,
        `알림=${J(refused)} · N=${n3}`,
      );
      const e4 = await editParagraph("docx", "이었습니다", "어제는  이었습니다", "그제는 2026-12-07 이었습니다!");
      if (!r.check("docx: 같은 문단을 다시 열면 미저장 글자가 상자에 → 필드 앞뒤만 고쳐 Enter", e4.ok, e4.err)) return;
      before = await toastTexts();
      await saveKey();
      const disk2 = await poll(async () => read("docx"), (b) => !b.equals(disk1), 60, 200);
      const ok2 = await waitToast(/^저장했습니다/, before);
      const doc2 = ooxmlZipRead(disk2).find((e) => e.name === DOCX_BODY_PART)?.data.toString("utf8") ?? "";
      r.check(
        "docx: 필드 앞뒤만 고친 저장은 통과하고 필드 run 들(begin~end)은 바이트 그대로",
        !disk2.equals(disk1) && !!ok2 && doc2.includes(DOCX_FIELD_RUNS) && doc2.includes("그제는") && doc2.includes(" 이었습니다!") && !doc2.includes("어제는"),
        `알림=${J(ok2)} · ${doc2.slice(doc2.indexOf("제는") - 40, doc2.indexOf("이었습니다") + 30)}`,
      );

      // ── 5. 충돌 ──
      const e5 = await editParagraph("docx", "첫 문단입니다", "첫 문단입니다", "첫 문단을 고쳤습니다");
      if (!r.check("docx: 첫 문단을 고쳐 Enter(미저장)", e5.ok, e5.err)) return;
      const outside = buildDocx("바깥에서 고친 첫 문단");
      writeFileSync(abs("docx"), outside);
      before = await toastTexts();
      await saveKey();
      const conflict = await waitToast(/바깥에서 바뀌었습니다/, before);
      await sleep(400);
      const n5 = await pendingCount("docx");
      r.check(
        "docx: 바깥에서 다시 쓴 뒤 Ctrl+S → 충돌 알림 · 파일은 바깥에서 쓴 바이트 그대로 · 편집 남음",
        !!conflict && read("docx").equals(outside) && n5 === 1,
        `알림=${J(conflict)} · N=${n5}`,
      );

      // ── 8. 되돌리기 ──
      const revertBtn = await clickEl(`[...document.querySelectorAll('[data-gpv="office-docx"]')].find((e) => e.offsetWidth > 0)?.querySelector('[data-gpv="office-revert"]')`);
      const confirmed = revertBtn && (await poll(() => clickEl(`document.querySelector("div.fixed.inset-0 button.bg-danger")`), (v) => v === true, 20, 150));
      const n8 = await poll(() => pendingCount("docx"), (v) => v === 0, 20, 150);
      r.check(
        "docx: [되돌리기] → 확인 → 미저장 표시가 사라지고 파일은 그대로(바깥에서 쓴 바이트)",
        revertBtn && confirmed === true && n8 === 0 && read("docx").equals(outside),
        `버튼=${revertBtn} · 확인=${confirmed} · N=${n8}`,
      );

      // ── 6. 잠금 파일 ──
      const refreshed = await clickEl(
        `[...[...document.querySelectorAll('[data-gpv="office-docx"]')].find((e) => e.offsetWidth > 0)?.firstElementChild.querySelectorAll("button") ?? []].find((b) => /새로 고침|Refresh/.test(b.textContent || ""))`,
      );
      const reread = await poll(() => hasLeaf("docx", "바깥에서 고친 첫 문단"), (v) => v === true, 40, 200);
      if (!r.check("docx: [새로 고침] 으로 바깥에서 쓴 내용을 다시 읽는다", refreshed && reread === true, `버튼=${refreshed}`)) return;
      const e6 = await editParagraph("docx", "바깥에서 고친 첫 문단", "바깥에서 고친 첫 문단", "잠금 시험 문단");
      if (!r.check("docx: 첫 문단을 고쳐 Enter(미저장)", e6.ok, e6.err)) return;
      writeFileSync(LOCK, "lock");
      before = await toastTexts();
      await saveKey();
      const locked = await waitToast(/Word 에서 열려 있습니다/, before);
      await sleep(400);
      const n6 = await pendingCount("docx");
      r.check(
        `docx: 옆에 ~$${NAMES.docx} 가 있으면 저장 거절 — 알림 · 파일 불변 · [저장 (1)] 남음`,
        !!locked && read("docx").equals(outside) && n6 === 1,
        `알림=${J(locked)} · N=${n6}`,
      );
      rmSync(LOCK, { force: true });
      before = await toastTexts();
      await saveKey();
      const disk6 = await poll(async () => read("docx"), (b) => !b.equals(outside), 60, 200);
      const ok6 = await waitToast(/^저장했습니다/, before);
      const doc6 = ooxmlZipRead(disk6).find((e) => e.name === DOCX_BODY_PART)?.data.toString("utf8") ?? "";
      r.check(
        "docx: (양성 대조) 잠금 파일을 치우면 같은 편집이 저장된다 — 거절 사유가 잠금 파일이었다",
        !disk6.equals(outside) && !!ok6 && doc6.includes("잠금 시험 문단") && !doc6.includes("바깥에서 고친 첫 문단"),
        `알림=${J(ok6)}`,
      );
    })();

    // ════════ pptx ════════
    await (async () => {
      if (!(await openFile("pptx", "분기 보고"))) return;
      const view = { a: await hasLeaf("pptx", "첫째 항목"), b: await hasLeaf("pptx", "둘째 항목") };
      r.check("(보기) pptx: 글머리 기호 본문 두 항목이 그려진다", view.a && view.b, J(view));
      const pt = await leafAt("pptx", "분기 보고");
      if (!r.check("pptx: 제목 위치", !!pt)) return;
      await mouse(pt.x, pt.y, 2);
      const ed = await poll(() => editorValue("pptx", "textarea"), (v) => v?.focused === true, 30, 150);
      if (!r.check("pptx: 제목을 더블클릭하면 편집 상자에 제목 글자", ed?.value === "분기 보고", J(ed))) return;
      await replaceText("분기 실적 보고");
      await press("Enter");
      const n = await poll(() => pendingCount("pptx"), (v) => v === 1, 20, 150);
      r.check("pptx: Enter 뒤 [저장 (1)] · 디스크는 그대로", n === 1 && read("pptx").equals(ORIG.pptx), `N=${n}`);
      const before = await toastTexts();
      await saveKey();
      const disk = await poll(async () => read("pptx"), (b) => !b.equals(ORIG.pptx), 60, 200);
      const ok = await waitToast(/^저장했습니다/, before);
      if (!r.check("pptx: Ctrl+S 로 파일이 바뀌고 저장 알림", !disk.equals(ORIG.pptx) && !!ok, ok ?? "토스트 없음")) return;
      const d = zipDiff(ORIG.pptx, disk, [PPTX_SLIDE_PART]);
      const slide = d.part(PPTX_SLIDE_PART);
      r.check(
        "pptx: 슬라이드 부품에 새 제목 '분기 실적 보고' · 옛 제목 없음 · 본문 항목 그대로",
        />분기 실적 보고<\/a:t>/.test(slide) && !slide.includes(">분기 보고<") && slide.includes("<a:t>첫째 항목</a:t>") && slide.includes("<a:t>둘째 항목</a:t>"),
        slide.slice(slide.indexOf("<p:txBody>"), slide.indexOf("<p:txBody>") + 200),
      );
      r.check("pptx: 슬라이드 밖의 zip 항목은 압축 바이트 그대로 · 순서 그대로", d.ok, d.detail);
      const fresh = await poll(() => hasLeaf("pptx", "분기 실적 보고"), (v) => v === true, 20, 150);
      r.check("pptx: 저장 뒤 다시 읽은 슬라이드에 새 제목", fresh === true);
    })();

    // ════════ prod: CSP ════════
    const violations = await cdp.eval(`(() => {
      document.removeEventListener("securitypolicyviolation", window.__gpvOfficeCspOn);
      return window.__gpvOfficeCsp;
    })()`);
    const wasm = await cdp.eval(
      `WebAssembly.compile(new Uint8Array([0, 97, 115, 109, 1, 0, 0, 0])).then(() => "compiled", (e) => "refused: " + e.message)`,
    );
    if (prod) {
      r.check("(prod) 세 문서를 열고 고쳐 저장하는 동안 페이지 CSP 위반 0", Array.isArray(violations) && violations.length === 0, J(violations));
      r.check(
        "(prod 양성 대조) 이 창에는 CSP 가 실제로 걸려 있다 — 메인 스레드 WASM 컴파일이 거절된다",
        typeof wasm === "string" && wasm.startsWith("refused"),
        String(wasm).slice(0, 200),
      );
    } else {
      r.skip(
        "(prod) CSP 위반 0 · 양성 대조",
        `dev 창은 devUrl 을 직접 로드해 CSP 가 없다(여기선 WASM ${String(wasm).slice(0, 20)}) — node tests/e2e/shard.mjs prod 에서만 판정한다`,
      );
    }
  } finally {
    await press("Escape").catch(() => {});
    rmSync(LOCK, { force: true });
    rmSync(join(fix.repo, DIR), { recursive: true, force: true, maxRetries: 20, retryDelay: 100 });
    // 백업 폴더는 dev 앱 · 다른 샤드와 같이 쓴다 — 이 회차의 파일 이름(태그가 든 stem)으로 시작하는 것만 지운다.
    const stems = Object.values(NAMES).map((n) => `${n.slice(0, n.lastIndexOf("."))}.`);
    for (const dir of backupDirs) {
      if (!existsSync(dir)) continue;
      for (const n of readdirSync(dir)) if (stems.some((s) => n.startsWith(s))) rmSync(join(dir, n), { force: true });
    }
    if (origSel) await cdp.eval(`window.__gpv.ui.getState().selectProject(${J(origSel)})`).catch(() => {});
  }
}
