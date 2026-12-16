// 프로젝트 창(`project-<id>`) — 어디서 열었느냐가 화면을 정한다(2026-12-16 사용자 지시, lib/project-window.ts).
//
//   ① 사이드바 우클릭 › "프로젝트 새 창으로 띄우기" → 파일 트리 + 툴바 + 뷰어/터미널 탭(작업 화면). 모아보기가 아니다
//   ② 그 창은 자기 프로젝트를 보고, 파일을 열어도 메인 창의 뷰어 탭·선택 프로젝트를 건드리지 않는다
//   ③ 터미널: 메인에서 찍은 출력이 그 창에 보이고, 분할·칸 닫기·새 탭·탭 닫기가 메인 스토어(저장하는 창)에 반영된다
//   ④ 메인에서 탭을 바꿔도 그 창이 보는 탭은 그대로다
//   ⑤ 모아보기 칸 우클릭 › 같은 메뉴 → 모아보기(그 프로젝트 셀만). 이어서 사이드바로 열면 **같은 창**이 작업 화면으로 바뀐다
//
// 메뉴는 실제 DOM 메뉴를 눌러 연다 — 여는 자리가 화면을 고르는 배선이 이 스위트가 재는 것이다.
import { renameSync, writeFileSync } from "node:fs";
import { basename, dirname, join } from "node:path";

import { connectLabel } from "../lib/cdp.mjs";
import { createMinimalRepo } from "../lib/git-fixture.mjs";

export const name = "프로젝트 창 (사이드바 = 파일 트리·뷰어·터미널 작업 화면 / 모아보기 = 모아보기 · 터미널 변경 위임)";

const J = JSON.stringify;
const WIN_API = "/node_modules/@tauri-apps/api/webviewWindow.js";
const MENU = "프로젝트 새 창으로 띄우기"; // e2e 는 한국어 UI 로 돈다
const FILE = "gpv-81-note.txt";
const MARK = "GPV_MARK_81";

const poll = async (fn, ok = Boolean, tries = 40, ms = 250) => {
  let v;
  for (let i = 0; i < tries; i++) {
    v = await fn().catch(() => null);
    if (ok(v)) return v;
    await new Promise((r) => setTimeout(r, ms));
  }
  return v;
};

export async function run({ cdp, report: r, port }) {
  if (!(await cdp.eval(`!!(window.__gpv && window.__gpv.terminals && window.__gpv.queryClient)`))) {
    r.skip("프로젝트 창", "window.__gpv 미노출(dev 빌드 아님) — 스킵");
    return;
  }
  const cdpPort = port ?? cdp.cdpPort ?? 29222;
  const mini = createMinimalRepo();
  // 공유 픽스처의 프로젝트 이름도 "repo" 다 — 사이드바에서 이름으로 행을 고르므로 겹치지 않는 폴더 이름을 쓴다.
  const repo = join(dirname(mini.repo), `gpv81-${Date.now().toString(36)}`);
  renameSync(mini.repo, repo);
  writeFileSync(join(repo, FILE), "gpv 81 body\n");
  const origSelected = await cdp.eval(`window.__gpv.ui.getState().selectedProjectId`);
  let pid = null;
  let w = null;

  const labelOf = () => `project-${pid}`;
  const windowOpen = () =>
    cdp.eval(`(async()=>{ const m=await import(${J(WIN_API)}); return (await m.getAllWebviewWindows()).some(x=>x.label===${J(labelOf())}); })()`);
  const closeWindow = async () => {
    w?.close();
    w = null;
    await cdp.eval(`(async()=>{ const m=await import(${J(WIN_API)}); for(const x of await m.getAllWebviewWindows()) if(x.label===${J(labelOf())}) await x.close(); })()`);
    return (await poll(windowOpen, (v) => v === false)) === false;
  };
  /** `target` 을 우클릭해 뜬 메뉴에서 "프로젝트 새 창으로 띄우기"를 누른다. */
  const openFromMenu = async (target) => {
    const opened = await poll(() =>
      cdp.eval(`(()=>{ const el=${target}; if(!el) return false;
        const b=el.getBoundingClientRect();
        el.dispatchEvent(new MouseEvent("contextmenu",{bubbles:true,cancelable:true,clientX:b.left+4,clientY:b.top+4})); return true; })()`),
    );
    if (!opened) return false;
    return poll(
      () => cdp.eval(`(()=>{ const b=[...document.querySelectorAll("button")].find(x=>x.textContent.trim()===${J(MENU)}); if(!b) return false; b.click(); return true; })()`),
      Boolean,
      12,
    );
  };
  const openFromSidebar = () =>
    openFromMenu(`[...document.querySelectorAll("aside span, aside div, span")].find(x=>!x.children.length&&x.textContent.trim()===${J(basename(repo))})`);
  /** 창이 지금 그리는 화면 — 화면마다 하나뿐인 것으로 판정한다. */
  const screen = () =>
    w.eval(`(()=>{ const t=document.body.innerText; return {
      tree: t.includes(${J(FILE)}), toolbar: [...document.querySelectorAll("header button")].some(b=>b.textContent.trim()==="Fetch"),
      viewer: [...document.querySelectorAll("section span")].some(s=>s.textContent==="Viewer"),
      cells: document.querySelectorAll("[data-agg-cell]").length }; })()`);
  const isWorkspace = (s) => !!s && s.tree && s.toolbar && s.viewer && s.cells === 0;
  const tabsIn = (c) =>
    c.eval(`window.__gpv.terminals.getState().terminals.filter(t=>t.projectId===${J(pid)}).map(t=>({id:t.id,panes:[...JSON.stringify(t.layout).matchAll(/"paneId":"([^"]+)"/g)].map(m=>m[1])}))`);
  const activeIn = (c) => c.eval(`window.__gpv.terminals.getState().activeTab[${J(pid)}] ?? null`);
  const textOf = (c, paneId) =>
    c.eval(`(()=>{ const i=window.__gpv.term.get(${J(paneId)}); if(!i) return null; const b=i.term.buffer.active; let o="";
      for(let y=0;y<b.length;y++) o+=(b.getLine(y)?.translateToString(true)||"")+"\\n"; return o; })()`);

  try {
    pid = (await cdp.invoke("add_project", { path: repo }, { timeoutMs: 30000 })).id;
    await cdp.eval(`window.__gpv.queryClient.invalidateQueries({ queryKey: ["projects"] })`);

    // 메인에서 터미널 하나를 열어 표식을 찍어 둔다 — 창이 이 PTY 를 이어받는지 본다.
    await cdp.eval(`window.__gpv.ui.getState().setAggregateOpen(false)`);
    await cdp.eval(`window.__gpv.ui.getState().selectProject(${J(pid)})`);
    const first = await cdp.eval(`window.__gpv.terminals.getState().openTerminal(${J(pid)})`);
    await poll(() => textOf(cdp, first.paneId), (t) => /\S/.test(t || ""), 80);
    await cdp.invoke("term_write", { termId: first.paneId, data: `echo ${MARK}\r` });
    const marked = await poll(() => textOf(cdp, first.paneId), (t) => (t || "").includes(MARK), 60);
    if (!r.check("전제: 메인 터미널이 표식을 찍었다", (marked || "").includes(MARK))) return;
    // 메인은 다른 프로젝트를 보는 상태로 둔다 — 창이 메인의 선택을 따라가면 ②가 빨개진다.
    if (origSelected) await cdp.eval(`window.__gpv.ui.getState().selectProject(${J(origSelected)})`);

    // ── ① 사이드바 → 작업 화면 ──────────────────────────────────────────
    if (!r.check("사이드바 우클릭 메뉴에서 새 창을 눌렀다", await openFromSidebar())) return;
    w = await connectLabel(labelOf(), { port: cdpPort }).catch(() => null);
    if (!r.check("프로젝트 창이 떴다", !!w, labelOf())) return;
    const s1 = await poll(screen, isWorkspace, 60);
    r.check("사이드바에서 열면 파일 트리 + 툴바 + 뷰어 탭이 있고 모아보기 칸은 없다", isWorkspace(s1), J(s1));

    // ── ② 이 창은 자기 프로젝트, 메인은 그대로 ─────────────────────────────
    r.check("창의 선택 프로젝트 = 이 프로젝트", (await w.eval(`window.__gpv.ui.getState().selectedProjectId`)) === pid);
    const before = await cdp.eval(`({sel:localStorage.getItem("gp:selected-project"),tabs:localStorage.getItem("gp:viewer-tabs")})`);
    await w.eval(`(()=>{ const el=[...document.querySelectorAll("span,div")].find(x=>!x.children.length&&x.textContent.trim()===${J(FILE)}); el.click(); })()`);
    const body = await poll(() => w.eval(`document.querySelector(".monaco-editor .view-lines")?.innerText ?? ""`), (t) => /gpv.81.body/.test(t || ""), 60);
    r.check("트리에서 누른 파일이 그 창의 뷰어에 열린다", /gpv.81.body/.test(body || ""), J(body));
    const after = await cdp.eval(`({sel:localStorage.getItem("gp:selected-project"),tabs:localStorage.getItem("gp:viewer-tabs")})`);
    r.check("메인 창의 선택 프로젝트·뷰어 탭 저장분은 그대로다", J(before) === J(after));

    // ── ③ 터미널 ────────────────────────────────────────────────────────
    await w.eval(`window.__gpv.terminals.getState().setActiveTab(${J(pid)}, ${J(first.tabId)})`);
    const shown = await poll(() => textOf(w, first.paneId), (t) => (t || "").includes(MARK), 60);
    r.check("메인에서 찍은 출력이 창의 터미널에 보인다", (shown || "").includes(MARK));

    const splitId = await w.eval(`window.__gpv.terminals.getState().splitPane(${J(first.tabId)}, ${J(first.paneId)}, "row", false)`);
    const hasSplit = (tabs) => Array.isArray(tabs) && tabs.some((t) => t.id === first.tabId && t.panes.length === 2 && t.panes.includes(splitId));
    r.check("창에서 나눈 칸이 메인 스토어에 생긴다", hasSplit(await poll(() => tabsIn(cdp), hasSplit)), splitId);
    r.check("…그리고 창에도 보인다", hasSplit(await poll(() => tabsIn(w), hasSplit)));
    await poll(() => textOf(w, splitId), (t) => /\S/.test(t || ""), 80);
    await cdp.invoke("term_write", { termId: splitId, data: `echo ${MARK}_SPLIT\r` });
    const splitText = await poll(() => textOf(w, splitId), (t) => (t || "").includes(`${MARK}_SPLIT`), 60);
    r.check("나눈 칸의 셸이 창에서 살아 있다", (splitText || "").includes(`${MARK}_SPLIT`));

    await w.eval(`window.__gpv.terminals.getState().closePane(${J(first.tabId)}, ${J(splitId)})`);
    const oneLeft = (tabs) => Array.isArray(tabs) && tabs.length === 1 && tabs[0].panes.length === 1;
    r.check("창에서 닫은 칸이 양쪽에서 사라진다", oneLeft(await poll(() => tabsIn(cdp), oneLeft)) && oneLeft(await poll(() => tabsIn(w), oneLeft)));
    r.check("닫은 칸의 PTY 도 끝났다", (await poll(() => cdp.invoke("term_project", { termId: splitId }).then((v) => v ?? "none"), (v) => v === "none")) === "none");

    const second = await w.eval(`window.__gpv.terminals.getState().openTerminal(${J(pid)})`);
    const hasSecond = (tabs) => Array.isArray(tabs) && tabs.some((t) => t.id === second.tabId);
    r.check("창에서 연 새 탭이 양쪽에 생긴다", hasSecond(await poll(() => tabsIn(cdp), hasSecond)) && hasSecond(await poll(() => tabsIn(w), hasSecond)));
    r.check("새 탭이 창의 활성 탭이다", (await activeIn(w)) === second.tabId);

    // ── ④ 메인이 탭을 바꿔도 창은 그대로 ───────────────────────────────────
    await cdp.eval(`window.__gpv.terminals.getState().setActiveTab(${J(pid)}, "viewer")`);
    await new Promise((res) => setTimeout(res, 800)); // storage 반영이 왔다면 왔을 시간
    r.check("메인에서 탭을 바꿔도 창이 보는 탭은 그대로다", (await activeIn(w)) === second.tabId);

    await w.eval(`window.__gpv.terminals.getState().closeTab(${J(second.tabId)})`);
    r.check("창에서 닫은 탭이 양쪽에서 사라진다", oneLeft(await poll(() => tabsIn(cdp), oneLeft)) && oneLeft(await poll(() => tabsIn(w), oneLeft)));
    r.check("탭을 닫으면 창은 왼쪽 터미널 탭으로 간다", (await activeIn(w)) === first.tabId);

    // ── ⑤ 모아보기 → 모아보기, 이어서 사이드바 → 같은 창이 작업 화면 ─────────
    if (!r.check("창을 닫았다", await closeWindow())) return;
    await poll(() => cdp.eval(`window.__gpv.terminals.getState().terminals.some(t=>t.id===${J(first.tabId)})`));
    await cdp.eval(`window.__gpv.ui.getState().setAggregateOpen(true)`);
    const fromCell = await openFromMenu(`document.querySelector('[data-agg-cell=${J(first.paneId)}]')`);
    if (!r.check("모아보기 칸 우클릭 메뉴에서 새 창을 눌렀다", fromCell)) return;
    w = await connectLabel(labelOf(), { port: cdpPort }).catch(() => null);
    if (!r.check("모아보기에서도 프로젝트 창이 떴다", !!w)) return;
    const s2 = await poll(screen, (s) => s?.cells === 1, 60);
    r.check("모아보기에서 열면 그 프로젝트 칸만 있는 모아보기다", s2?.cells === 1 && !s2.toolbar && !s2.viewer, J(s2));
    r.check("떠 있는 창을 사이드바에서 다시 열었다", await openFromSidebar());
    const s3 = await poll(screen, isWorkspace, 60);
    r.check("같은 창이 작업 화면으로 바뀐다", isWorkspace(s3), J(s3));
  } finally {
    if (pid) {
      await closeWindow().catch(() => {});
      await cdp.eval(`window.__gpv.ui.getState().setAggregateOpen(false)`).catch(() => {});
      await cdp.eval(`window.__gpv.terminals.getState().closeProjectTerminals(${J(pid)})`).catch(() => {});
      await cdp.eval(`window.__gpv.ui.getState().closeProjectViewerTabs(${J(pid)})`).catch(() => {});
      await cdp.eval(`window.__gpv.ui.getState().selectProject(${J(origSelected)})`).catch(() => {});
      await cdp.try("remove_project", { id: pid });
      await cdp
        .eval(`["gp:project-window-view:${pid}","gp:project-window-geom:${pid}","gp:viewer-tabs:project-${pid}"].forEach(k=>localStorage.removeItem(k))`)
        .catch(() => {});
      await cdp.eval(`window.__gpv.queryClient.invalidateQueries({ queryKey: ["projects"] })`).catch(() => {});
    }
    mini.cleanup();
  }
}
