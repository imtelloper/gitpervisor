// 터미널 탭 우클릭 › "오른쪽으로 분할"·"아래로 분할" — 보던 화면은 두고 그 터미널을 옆·아래에 나란히 둔다(2026-12-16 사용자 요청).
//
//   ① 코드를 보다가 터미널 2를 오른쪽에 → 에디터와 터미널이 좌우로 함께 보이고, 키 입력은 그 터미널로 간다
//   ② 왼쪽을 누르면 쓰는 쪽(activeTab)이 왼쪽으로 온다 · 다른 터미널 탭을 누르면 왼쪽만 바뀐다
//   ③ 경계를 끌면 비율이 바뀌고, 배치는 저장된다(재시작 복원의 재료)
//   ④ 오른쪽 터미널을 닫으면 왼쪽에 보이던 화면이 그대로 남는다(이웃 터미널 탭으로 튀지 않는다)
//   ⑥ 나란히 둔 터미널을 "아래로 분할" → 자리만 아래로 옮겨 가고, 세로 경계를 끌면 높이가 바뀐다
//   ⑤ 끝내기 → 터미널은 살아 있고 왼쪽만 남는다
//
// 자기 전용 최소 레포와 터미널만 쓴다. 마우스·키는 CDP Input 으로 보낸다 — 포커스가 정말 옮겨 가는지가 재는 것이다.
import { createMinimalRepo } from "../lib/git-fixture.mjs";

export const name = "터미널 나란히 보기 (탭 메뉴 → 오른쪽/아래 · 키 입력 · 왼쪽 전환 · 비율 · 닫기/끝내기)";

const J = JSON.stringify;
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const poll = async (fn, ok = Boolean, tries = 40, ms = 250) => {
  let v;
  for (let i = 0; i < tries; i++) {
    v = await fn().catch(() => null);
    if (ok(v)) return v;
    await sleep(ms);
  }
  return v;
};

export async function run({ cdp, report: r }) {
  if (!(await cdp.eval(`!!(window.__gpv && window.__gpv.terminals && window.__gpv.term && window.__gpv.queryClient)`))) {
    r.skip("터미널 나란히 보기", "window.__gpv 미노출(dev 빌드 아님) — 스킵");
    return;
  }
  const mini = createMinimalRepo();
  const origSelected = await cdp.eval(`window.__gpv.ui.getState().selectedProjectId`);
  let pid = null;

  const ts = (expr) => cdp.eval(`(()=>{ const s = window.__gpv.terminals.getState(); return ${expr}; })()`);
  const active = () => ts(`s.activeTab[${J(pid)}] ?? null`);
  const side = () => ts(`s.sideTerminal[${J(pid)}] ?? null`);
  const textOf = (paneId) =>
    cdp.eval(`(()=>{ const i=window.__gpv.term.get(${J(paneId)}); if(!i) return null; const b=i.term.buffer.active; let o="";
      for(let y=0;y<b.length;y++) o+=(b.getLine(y)?.translateToString(true)||"")+"\\n"; return o; })()`);
  const rect = (expr) =>
    cdp.eval(`(()=>{ const el=${expr}; if(!el) return null; const b=el.getBoundingClientRect(); return b.width&&b.height?{x:b.left,y:b.top,w:b.width,h:b.height}:null; })()`);
  const mouse = (type, x, y, extra = {}) =>
    cdp._send("Input.dispatchMouseEvent", { type, x, y, button: "left", clickCount: 1, ...extra });
  const click = async (b, button = "left") => {
    const [x, y] = [b.x + b.w / 2, b.y + b.h / 2];
    await mouse("mouseMoved", x, y, { button: "none" });
    await mouse("mousePressed", x, y, { button, buttons: button === "right" ? 2 : 1 });
    await mouse("mouseReleased", x, y, { button });
  };
  const chip = (title) => `[...document.querySelectorAll('section div[title]')].find(e=>e.getAttribute('title')===${J(title)}&&e.className.includes('group flex h-7'))`;
  const button = (text) => `[...document.querySelectorAll('button')].find(b=>b.textContent.trim()===${J(text)})`;
  const MAIN = `document.querySelector('[data-gpv="workspace-main"]')`;
  const SIDE = `document.querySelector('[data-gpv="workspace-side"]')`;
  const editorIn = `${MAIN}?.querySelector('.monaco-editor')`;
  const termIn = (root, paneId) =>
    cdp.eval(`(()=>{ const i=window.__gpv.term.get(${J(paneId)}); const r=${root}; return !!i && !!r && r.contains(i.host) && i.host.getBoundingClientRect().width>50; })()`);
  const menuOn = async (title, label) => {
    const b = await poll(() => rect(chip(title)));
    if (!b) return false;
    await click(b, "right");
    const m = await poll(() => rect(button(label)), Boolean, 12);
    if (!m) return false;
    await click(m);
    return true;
  };

  try {
    pid = (await cdp.invoke("add_project", { path: mini.repo }, { timeoutMs: 30000 })).id;
    await cdp.eval(`window.__gpv.queryClient.invalidateQueries({ queryKey: ["projects"] })`);
    await cdp.eval(`(()=>{ const u=window.__gpv.ui.getState(); u.setAggregateOpen(false); u.selectProject(${J(pid)}); })()`);
    const t1 = await ts(`s.openTerminal(${J(pid)})`);
    const t2 = await ts(`s.openTerminal(${J(pid)})`);
    const title = (id) => ts(`s.terminals.find(t=>t.id===${J(id)}).title`);
    const [n1, n2] = [await title(t1.tabId), await title(t2.tabId)];
    await poll(() => textOf(t2.paneId), (t) => /\S/.test(t || ""), 80);
    await cdp.eval(`window.__gpv.ui.getState().selectDiff({ mode: "file", path: "a.txt" })`);
    if (!r.check("전제: 코드가 열려 있다", !!(await poll(() => rect(editorIn), Boolean, 80)))) return;

    // ── ① ────────────────────────────────────────────────────────────
    if (!r.check("터미널 2 탭 메뉴에서 '오른쪽으로 분할'을 눌렀다", await menuOn(n2, "오른쪽으로 분할"))) return;
    await poll(() => termIn(SIDE, t2.paneId));
    // Monaco 는 ResizeObserver 로 따라 줄어든다 — 나눈 직후 한 번만 재면 옛 폭이 잡힌다.
    const { ed, sd } = (await poll(
      async () => ({ ed: await rect(editorIn), sd: await rect(SIDE) }),
      (v) => !!v?.ed && !!v.sd && v.ed.x + v.ed.w <= v.sd.x,
      20,
      150,
    )) ?? {};
    r.check("왼쪽엔 보던 코드, 오른쪽엔 터미널 2가 함께 보인다", !!ed && !!sd && ed.x + ed.w <= sd.x && (await termIn(SIDE, t2.paneId)), J({ ed, sd }));
    const focused = await poll(() => cdp.eval(`!!${SIDE}?.contains(document.activeElement)`));
    const MARK = "GPV_SIDE_82";
    await cdp._send("Input.insertText", { text: `echo ${MARK}` });
    await cdp._send("Input.dispatchKeyEvent", { type: "keyDown", key: "Enter", code: "Enter", windowsVirtualKeyCode: 13, text: "\r" });
    await cdp._send("Input.dispatchKeyEvent", { type: "keyUp", key: "Enter", code: "Enter", windowsVirtualKeyCode: 13 });
    const out = await poll(() => textOf(t2.paneId), (t) => (t || "").split(MARK).length > 2, 60);
    r.check("나란히 두면 바로 그 터미널에 입력된다", focused && (out || "").split(MARK).length > 2, `focus=${focused}`);

    // ── ② ────────────────────────────────────────────────────────────
    await click(await rect(editorIn));
    r.check("왼쪽 코드를 누르면 쓰는 쪽이 뷰어가 된다", (await poll(active, (v) => v === "viewer")) === "viewer");
    r.check("…포커스도 오른쪽을 떠났다", (await cdp.eval(`${SIDE}.contains(document.activeElement)`)) === false);
    // 누를 자리를 다른 것(알림 · 카드)이 덮으면 누름은 그쪽으로 간다 — 무엇이 덮었는지 실패 줄에 남긴다.
    const xterm = await rect(`${SIDE}.querySelector('.xterm')`);
    const under = await cdp.eval(`(()=>{ const el=document.elementFromPoint(${xterm.x + xterm.w / 2}, ${xterm.y + xterm.h / 2});
      return ${SIDE}.contains(el) ? '오른쪽 터미널' : (el?.textContent || el?.tagName || '없음').slice(0, 80); })()`);
    await click(xterm);
    const using = await poll(active, (v) => v === t2.tabId);
    r.check("오른쪽 터미널을 누르면 쓰는 쪽이 터미널 2다", using === t2.tabId, `쓰는 쪽=${using} · 누른 자리=${under}`);
    await click(await rect(chip(n1)));
    const both = await poll(async () => (await termIn(MAIN, t1.paneId)) && (await termIn(SIDE, t2.paneId)));
    r.check("터미널 1 탭을 누르면 왼쪽만 터미널 1로 바뀐다", both === true);
    await click(await rect(chip("Viewer")));
    await poll(() => rect(editorIn));

    // ── ③ ────────────────────────────────────────────────────────────
    const [m0, s0] = [await rect(MAIN), await rect(SIDE)];
    const [dx, dy] = [(m0.x + m0.w + s0.x) / 2, m0.y + m0.h / 2];
    await mouse("mouseMoved", dx, dy, { button: "none" });
    await mouse("mousePressed", dx, dy, { buttons: 1 });
    const toX = m0.x + (m0.w + s0.w) * 0.7;
    await mouse("mouseMoved", toX, dy, { buttons: 1 });
    await sleep(100);
    await mouse("mouseReleased", toX, dy);
    const ratio = (await poll(side, (v) => Math.abs((v?.ratio ?? 0) - 0.7) < 0.03))?.ratio;
    r.check("경계를 끌면 비율이 바뀐다", Math.abs((ratio ?? 0) - 0.7) < 0.03, `ratio=${ratio}`);
    const saved = await cdp.eval(`JSON.parse(localStorage.getItem("gp:terminals")).sideTerminal?.[${J(pid)}] ?? null`);
    r.check("배치가 저장된다", saved?.tabId === t2.tabId && saved?.main === "viewer" && saved?.ratio === ratio, J(saved));

    // ── ⑥ 오른쪽 → 아래 ───────────────────────────────────────────────
    r.check("나란히 둔 터미널의 탭 메뉴에서 '아래로 분할'을 눌렀다", await menuOn(n2, "아래로 분할"));
    const below = await poll(
      async () => ({ ed: await rect(editorIn), sd: await rect(SIDE), main: await rect(MAIN), term: await termIn(SIDE, t2.paneId) }),
      (v) => !!v?.ed && !!v.sd && v.ed.y + v.ed.h <= v.sd.y && Math.abs(v.main.w - v.sd.w) < 1 && v.term,
      20,
      150,
    );
    r.check(
      "위엔 코드, 아래엔 터미널 2가 같은 폭으로 보인다",
      !!below?.ed && !!below.sd && below.ed.y + below.ed.h <= below.sd.y && Math.abs(below.main.w - below.sd.w) < 1 && below.term,
      J(below),
    );
    const cx = below.main.x + below.main.w / 2;
    const cy = (below.main.y + below.main.h + below.sd.y) / 2;
    const toY = below.main.y + (below.main.h + below.sd.h) * 0.3;
    await mouse("mouseMoved", cx, cy, { button: "none" });
    await mouse("mousePressed", cx, cy, { buttons: 1 });
    await mouse("mouseMoved", cx, toY, { buttons: 1 });
    await sleep(100);
    await mouse("mouseReleased", cx, toY);
    const ratioY = await poll(side, (v) => Math.abs((v?.ratio ?? 0) - 0.3) < 0.03);
    r.check("세로 경계를 끌면 높이가 바뀐다", ratioY?.dir === "col" && Math.abs(ratioY.ratio - 0.3) < 0.03, J(ratioY));

    // ── ⑤ 끝내기(닫기보다 먼저 — 터미널이 살아 있어야 다시 나란히 둘 수 있다) ───────────
    r.check("탭 메뉴에서 '나란히 보기 끝내기'를 눌렀다", await menuOn(n2, "나란히 보기 끝내기"));
    r.check(
      "끝내면 코드만 남고 터미널 2는 닫히지 않는다",
      (await poll(side, (v) => v === null)) === null &&
        (await rect(SIDE)) === null &&
        !!(await rect(editorIn)) &&
        (await ts(`s.terminals.some(t=>t.id===${J(t2.tabId)})`)),
    );

    // ── ④ ────────────────────────────────────────────────────────────
    await menuOn(n2, "오른쪽으로 분할");
    await poll(() => termIn(SIDE, t2.paneId));
    r.check("전제: 다시 나란히 두었고 쓰는 쪽은 터미널 2", (await active()) === t2.tabId);
    await ts(`s.closePane(${J(t2.tabId)}, ${J(t2.paneId)})`);
    const after = await poll(active, (v) => v !== t2.tabId);
    r.check("오른쪽 터미널을 닫으면 왼쪽에 보이던 코드가 그대로다(터미널 1로 튀지 않는다)", after === "viewer" && (await side()) === null && !!(await rect(editorIn)), `active=${after}`);
  } finally {
    if (pid) {
      await ts(`s.closeProjectTerminals(${J(pid)})`).catch(() => {});
      await cdp.eval(`window.__gpv.ui.getState().closeProjectViewerTabs(${J(pid)})`).catch(() => {});
      await cdp.eval(`window.__gpv.ui.getState().selectProject(${J(origSelected)})`).catch(() => {});
      await cdp.try("remove_project", { id: pid });
      await cdp.eval(`window.__gpv.queryClient.invalidateQueries({ queryKey: ["projects"] })`).catch(() => {});
    }
    mini.cleanup();
  }
}
