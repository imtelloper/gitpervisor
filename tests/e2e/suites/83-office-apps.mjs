// 오피스 도구 창(Sheetvisor · Wordvisor · Deckvisor) — scripts/office-apps/README.md 의 계약을 실제 창 · 키 입력 · 디스크로 잰다.
//
//   1. 기능 모음에 세 칸이 있다.
//   2. 도구마다: 프로젝트 문서를 열면 창이 뜨고 WASM 이 돈다(CSP 위반 0) → 키보드로 고치고 Ctrl+S → **대화상자 없이** 그 파일이 바뀌고, 원래
//      있던 한글이 남고, 백업(office-backups)이 원본과 바이트 동일하다.
//   3. 저장 전에는 `office_app_unsaved` 에 그 문서가 있고 저장하면 빠진다 — 메인 창 닫기 확인 · 업데이트 막기가 이것을 본다.
//   4. 바깥에서 바뀐 파일은 덮어쓰지 않는다(알림이 뜨고 파일은 바깥 내용 그대로, 창은 저장 안 됨으로 남는다).
//   5. 도구가 다루지 못해 사라질 것이 있으면 덮어쓰기 전에 묻는다 — 답하지 않는 동안, 그리고 취소하면 원본은 바이트 그대로다(Windows 만: OS 대화상자를
//      창 제목으로 찾아 닫는다).
//   6. 도구 창은 자기 커맨드만 부른다 · 같은 문서를 또 열면 새 창이 생기지 않는다.
//
// 화면은 캔버스 하나라 DOM 으로 내용을 못 본다 — 그래서 입력은 키보드, 판정은 디스크로 한다. 훅을 쓰지 않아 prod 모드에서도 같은 단언이 돈다.
// WASM 은 커밋하지 않는다: `node scripts/office-apps/build.mjs all` 을 돌린 적 없는 기계에서는 건너뛴다.
import { execFileSync } from "node:child_process";
import { randomBytes } from "node:crypto";
import { existsSync, mkdirSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { homedir, tmpdir } from "node:os";
import { join } from "node:path";

import { connectLabel } from "../lib/cdp.mjs";
import { ooxmlZipRead, ooxmlZipWrite } from "../lib/ooxml-zip.mjs";
import { buildDocx, buildPptx, buildXlsx } from "./78-office.mjs";

export const name = "오피스 도구 창 (기능 모음 · 열기 · 고쳐 저장 · 백업 · 충돌 · 커맨드 가드 — prod 모드도)";

const sleep = (ms) => new Promise((res) => setTimeout(res, ms));
const J = JSON.stringify;
const MOD = process.platform === "darwin" ? 4 : 2;

async function poll(fn, ok, tries = 60, ms = 250) {
  let v;
  for (let i = 0; i < tries; i++) {
    v = await fn().catch(() => null);
    if (ok(v)) return v;
    await sleep(ms);
  }
  return v;
}

const TYPED = `gpv${randomBytes(3).toString("hex")}`;
/** 문서의 XML 부품을 전부 이은 글 — 어느 부품에 쓰는지는 도구 마음이라 통째로 찾는다. */
const xmlOf = (file) => ooxmlZipRead(readFileSync(file)).filter((e) => /\.xml$/.test(e.name)).map((e) => e.data.toString("utf8")).join("\n");

const CASES = [
  { tool: "sheetvisor", ext: "xlsx", build: buildXlsx, keeps: ["수량", "사과"], /* A1("이름")에 덮어쓴다 */ edit: async (k) => { await k.text(TYPED); await k.press("Enter", 13); }, edited: (xml) => xml.includes(TYPED) },
  { tool: "wordvisor", ext: "docx", build: () => buildDocx(), keeps: ["첫 문단입니다", "항목"], edit: (k) => k.text(TYPED), edited: (xml) => xml.includes(TYPED) },
  // 발표 자료는 글 상자를 고르지 않으면 타자가 갈 곳이 없다 — 새 슬라이드(아무것도 고르지 않은 채 Enter)로 잰다.
  { tool: "deckvisor", ext: "pptx", build: buildPptx, keeps: ["분기 보고", "둘째 항목"], edit: (k) => k.press("Enter", 13), edited: (_xml, names) => names.filter((n) => /^ppt\/slides\/slide\d+\.xml$/.test(n)).length === 2 },
];

export async function run({ cdp, report: r, port }) {
  const available = await cdp.invoke("office_apps_available").catch(() => []);
  if (available.length === 0) {
    r.skip("오피스 도구 창", "WASM 이 없다(node scripts/office-apps/build.mjs all) — 스킵");
    return;
  }
  const cdpPort = port ?? cdp.cdpPort ?? 29222;
  const dir = join(tmpdir(), `gpv-office-apps-${randomBytes(4).toString("hex")}`);
  mkdirSync(dir, { recursive: true });
  let projectId = null;
  const labels = [];
  const backups = [];

  try {
    const tiles = await cdp.eval(`${J(available)}.map(t => !!document.querySelector('[data-gpv="office-app-' + t + '"]'))`);
    r.check("기능 모음에 함께 실린 오피스 도구 칸이 있다", tiles.every(Boolean) && available.length === 3, J({ available, tiles }));

    projectId = (await cdp.invoke("add_project", { path: dir }, { timeoutMs: 30000 })).id;
    const backupDir = officeBackupDir();

    for (const c of CASES.filter((x) => available.includes(x.tool))) {
      const file = `한글-${c.tool}-${randomBytes(3).toString("hex")}.${c.ext}`;
      const path = join(dir, file);
      const original = c.build();
      writeFileSync(path, original);
      const open = () => cdp.invoke("office_app_open_project_file", { tool: c.tool, dark: true, projectId, relPath: file }, { timeoutMs: 30000 });
      await open();
      const w = await connectLabel(`office-app-${c.tool}-`, { port: cdpPort, prefix: true }).catch(() => null);
      if (!r.check(`${c.tool}: 창이 떴다`, !!w)) continue;
      labels.push(w.label);
      try {
        await w.eval(`window.__csp = []; document.addEventListener("securitypolicyviolation", (e) => window.__csp.push(e.violatedDirective + " " + e.blockedURI)); true`);
        const state = () => w.eval(`({ loading: document.getElementById("gpv-loading")?.textContent ?? null, notice: document.getElementById("gpv-notice").hidden ? null : document.getElementById("gpv-notice-text").textContent, canvas: !!document.querySelector("canvas") })`);
        const ready = await poll(state, (s) => s && s.loading === null && s.canvas, 160);
        if (!r.check(`${c.tool}: WASM 이 시작했다`, ready?.loading === null, J(ready))) continue;
        // 문서는 ready 뒤에 넘어간다 — 다음 프레임들에서 그려진다.
        await sleep(2500);

        const k = keyboard(w);
        await w.eval(`document.querySelector("canvas").focus(); true`);
        await c.edit(k);
        const unsaved = await poll(() => cdp.invoke("office_app_unsaved"), (u) => u?.includes(file), 40);
        r.check(`${c.tool}: 고치면 저장 안 한 문서로 잡힌다`, !!unsaved?.includes(file), J(unsaved));

        await k.press("s", 83, MOD);
        const changed = await poll(async () => !readFileSync(path).equals(original), Boolean, 60);
        r.check(`${c.tool}: Ctrl+S 가 대화상자 없이 그 파일을 바꾼다`, !!changed, J(await state()));
        if (!changed) continue;
        const xml = xmlOf(path);
        const names = ooxmlZipRead(readFileSync(path)).map((e) => e.name);
        r.check(`${c.tool}: 고친 내용이 파일에 있다`, c.edited(xml, names));
        r.check(`${c.tool}: 원래 있던 한글이 남아 있다`, c.keeps.every((t) => xml.includes(t)), J(c.keeps.filter((t) => !xml.includes(t))));
        const stem = file.slice(0, file.lastIndexOf("."));
        const kept = existsSync(backupDir) ? readdirSync(backupDir).filter((n) => n.startsWith(`${stem}.`)).map((n) => join(backupDir, n)) : [];
        backups.push(...kept);
        r.check(`${c.tool}: 덮어쓰기 전 원본이 백업에 바이트 그대로 있다`, kept.length === 1 && readFileSync(kept[0]).equals(original), J(kept));
        const clean = await poll(() => cdp.invoke("office_app_unsaved"), (u) => u && !u.includes(file), 40);
        r.check(`${c.tool}: 저장하면 저장 안 한 문서에서 빠진다`, !!clean && !clean.includes(file), J(clean));

        // 바깥에서 바뀐 파일
        const outside = Buffer.concat([c.build(), Buffer.from("outside")]);
        writeFileSync(path, outside);
        await c.edit(k);
        await sleep(600);
        await k.press("s", 83, MOD);
        const warned = await poll(state, (s) => s?.notice, 40);
        r.check(`${c.tool}: 바깥에서 바뀐 파일은 덮어쓰지 않고 알린다`, !!warned?.notice && readFileSync(path).equals(outside), J(warned));
        r.check(`${c.tool}: …그 문서는 여전히 저장 안 됨이다`, !!(await cdp.invoke("office_app_unsaved")).includes(file));

        const guarded = await w.eval(`Promise.all(["list_projects", "office_app_launch", "plugin:dialog|open"].map((c) => window.__TAURI_INTERNALS__.invoke(c, {}).then(() => c, () => null))).then((x) => x.filter(Boolean))`);
        r.check(`${c.tool}: 도구 창은 다른 커맨드를 부르지 못한다`, Array.isArray(guarded) && guarded.length === 0, J(guarded));
        await open();
        const again = await connectLabel(`office-app-${c.tool}-`, { port: cdpPort, prefix: true, exclude: [w.label], tries: 3 }).catch(() => null);
        r.check(`${c.tool}: 같은 문서를 또 열어도 창은 하나다`, again === null, again?.label);
        again?.close();
        r.check(`${c.tool}: CSP 위반이 없다`, (await w.eval(`window.__csp.length`)) === 0, J(await w.eval(`window.__csp`)));
      } finally {
        w.close();
      }
    }
    if (process.platform === "win32" && available.includes("sheetvisor")) {
      // 슬라이서는 이 도구가 다루지 못해 다시 쓰면 사라진다(sheetvisor/PROVENANCE.md). 다루게 되면 아래 첫 단언이 빨개진다 — 다른 기능으로 바꾼다.
      const file = `손실-${randomBytes(3).toString("hex")}.xlsx`;
      const path = join(dir, file);
      const slicer = '<slicerCacheDefinition xmlns="http://schemas.microsoft.com/office/spreadsheetml/2009/9/main" name="슬라이서_지역" sourceName="지역"/>';
      const original = ooxmlZipWrite([...ooxmlZipRead(buildXlsx()).map((e) => [e.name, e.data]), ["xl/slicerCaches/slicerCache1.xml", slicer]]);
      writeFileSync(path, original);
      const opened = new Set(labels);
      await cdp.invoke("office_app_open_project_file", { tool: "sheetvisor", dark: false, projectId, relPath: file }, { timeoutMs: 30000 });
      const w = await connectLabel("office-app-sheetvisor-", { port: cdpPort, prefix: true, exclude: [...opened] }).catch(() => null);
      if (r.check("손실: 창이 떴다", !!w)) {
        labels.push(w.label);
        try {
          await poll(() => w.eval(`document.getElementById("gpv-loading") === null`), Boolean, 160);
          await sleep(2500);
          const k = keyboard(w);
          await w.eval(`document.querySelector("canvas").focus(); true`);
          await k.text(TYPED);
          await k.press("Enter", 13);
          await k.press("s", 83, MOD);
          const title = await poll(async () => lossDialog("find"), Boolean, 24, 500);
          r.check("손실: 덮어쓰기 전에 사라질 것을 묻는다", !!title, J(title));
          r.check("손실: 답하기 전에는 원본이 그대로다", readFileSync(path).equals(original));
          if (title) lossDialog("close");
          await sleep(1200);
          r.check("손실: 취소하면 원본이 그대로고 저장 안 됨으로 남는다", readFileSync(path).equals(original) && (await cdp.invoke("office_app_unsaved")).includes(file));
        } finally {
          w.close();
        }
      }
    }
  } finally {
    for (const label of labels) await cdp.eval(`window.__TAURI_INTERNALS__.invoke("plugin:window|destroy", { label: ${J(label)} }).then(() => true)`).catch(() => {});
    if (projectId) await cdp.try("remove_project", { id: projectId });
    for (const b of backups) rmSync(b, { force: true });
    rmSync(dir, { recursive: true, force: true });
  }
}

/** 백업 폴더 — 앱의 `app_local_data_dir`(dev 식별자, 샤드끼리 공유). */
function officeBackupDir() {
  const base =
    process.platform === "win32"
      ? process.env.LOCALAPPDATA
      : process.platform === "darwin"
        ? join(homedir(), "Library", "Application Support")
        : process.env.XDG_DATA_HOME || join(homedir(), ".local", "share");
  const id = JSON.parse(readFileSync(new URL("../../../src-tauri/tauri.dev.conf.json", import.meta.url), "utf8")).identifier;
  return join(base, id, "office-backups");
}

/** 손실 대화상자(OS 창)를 제목으로 찾거나(find → 제목) 닫는다(close = WM_CLOSE → 취소). 제목은 두 언어 모두 본다. */
function lossDialog(action) {
  const script = `$ProgressPreference = 'SilentlyContinue'
Add-Type -Namespace W -Name U -MemberDefinition '[DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr FindWindow(string c, string t); [DllImport("user32.dll")] public static extern IntPtr PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);'
foreach ($t in @("덮어쓰면 원본에서 사라지는 것이 있습니다", "Overwriting would lose part of the original")) { $h = [W.U]::FindWindow([NullString]::Value, $t); if ($h -ne [IntPtr]::Zero) { if ("${action}" -eq "close") { [void][W.U]::PostMessage($h, 0x10, [IntPtr]::Zero, [IntPtr]::Zero) }; "found"; break } }`;
  return execFileSync("powershell.exe", ["-NoProfile", "-NonInteractive", "-EncodedCommand", Buffer.from(script, "utf16le").toString("base64")], { encoding: "utf8" }).trim();
}

function keyboard(w) {
  return {
    // 한 글자씩 실제 키로 — 표의 셀처럼 글자 입력칸이 아직 없는 자리는 붙여 넣기 꼴(insertText)을 받지 않는다.
    text: async (t) => {
      for (const c of t) {
        await w._send("Input.dispatchKeyEvent", { type: "keyDown", key: c, text: c, unmodifiedText: c });
        await w._send("Input.dispatchKeyEvent", { type: "keyUp", key: c });
        await sleep(30);
      }
    },
    press: async (key, code, modifiers = 0) => {
      const base = { key, code: /^[a-z]$/.test(key) ? `Key${key.toUpperCase()}` : key, windowsVirtualKeyCode: code, modifiers };
      await w._send("Input.dispatchKeyEvent", { ...base, type: "rawKeyDown" });
      await w._send("Input.dispatchKeyEvent", { ...base, type: "keyUp" });
      await sleep(150);
    },
  };
}
