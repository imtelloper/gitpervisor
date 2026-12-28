// 프리뷰 안의 외부 링크 — 바로보기와 [브라우저로 열기] 탭에서 누르면 OS 기본 브라우저로 넘긴다.
//
// 2026-12-28 사용자 요청: 자료실 index.html 의 유튜브 링크 615개가 눌러도 안 열렸다(샌드박스가 팝업을, 앱 CSP 가 외부 frame 을 막는다).
// 페이지는 같은 메시지를 스스로 보낼 수도 있으므로 **사용자가 누르지 않은 것은 안 열리는지**도 잰다. 그래서 클릭은 전부 CDP 의 진짜 마우스 ·
// 키보드다(스크립트의 el.click() 은 userActivation 을 켜지 않는다). ipc.openExternalUrl 은 대체한다 — 실제 브라우저를 띄우지 않는다.
import { mkdirSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";

export const name = "프리뷰 외부 링크 (바로보기 · 브라우저 탭 → 기본 브라우저, 누르지 않은 것은 안 연다)";

const J = JSON.stringify;
const sleep = (ms) => new Promise((res) => setTimeout(res, ms));
const ROOT = "preview-links";
const EXT = "https://gpv-e2e.invalid/ext?a=1";
const row = (i, attrs, text) => `<a style="position:fixed;left:0;top:${i * 40}px;width:200px;height:36px;background:#ddd" ${attrs}>${text}</a>`;
const PAGE =
  `<!doctype html><meta charset="utf-8"><title>링크</title>` +
  row(0, `id="ext" href="${EXT}"`, "<b>외부</b>") +
  row(1, `href="#here"`, "문서 안") +
  row(2, `id="own" href="https://gpv-e2e.invalid/handled"`, "페이지가 처리") +
  row(3, `href="https://gpv-e2e.invalid/blank" target="_blank"`, "새 창") +
  `<script>
    document.getElementById("own").onclick = (e) => e.preventDefault();
    addEventListener("hashchange", () => parent.postMessage({ gpvLinks: "hash " + location.hash }, "*"));
    // 누르지 않았는데 스스로 여는 페이지 — 열리면 안 된다. 활성화 상태를 실은 것과 뺀 것 둘 다.
    const auto = { type: "gpv-preview-external-link", url: "https://gpv-e2e.invalid/auto" };
    parent.postMessage(auto, "*");
    parent.postMessage(auto, { targetOrigin: "*", includeUserActivation: true });
    parent.postMessage({ gpvLinks: "loaded" }, "*");
  </script>`;

const SPY = `(async () => {
  const { ipc } = await import('/src/lib/ipc.ts');
  const s = { ipc, orig: ipc.openExternalUrl, opened: [], said: [] };
  ipc.openExternalUrl = (u) => { s.opened.push(u); return Promise.resolve(); };
  s.on = (e) => { if (e.data && e.data.gpvLinks) s.said.push(e.data.gpvLinks); };
  window.addEventListener('message', s.on);
  window.__gpvLinks = s;
})()`;
const UNSPY = `(() => { const s = window.__gpvLinks; if (!s) return; s.ipc.openExternalUrl = s.orig; window.removeEventListener('message', s.on); delete window.__gpvLinks; })()`;

export async function run({ cdp, report: r, fix }) {
  if (!(await cdp.eval(`!!(window.__gpv && window.__gpv.queryClient)`))) {
    r.skip("프리뷰 외부 링크", "window.__gpv 미노출(dev 빌드 아님)");
    return;
  }
  const poll = async (expr, ok, tries = 40) => {
    let v = null;
    for (let i = 0; i < tries; i++) {
      v = await cdp.eval(expr).catch(() => null);
      if (ok(v)) break;
      await sleep(250);
    }
    return v;
  };
  const state = `({ opened: window.__gpvLinks.opened, said: window.__gpvLinks.said })`;
  const reset = () => cdp.eval(`window.__gpvLinks.opened.length = 0; window.__gpvLinks.said.length = 0`);
  /** 보이는 프리뷰 iframe 의 i 번째 줄을 진짜 마우스로 누른다. */
  const clickRow = async (i, button = "left") => {
    const at = await cdp.eval(`(() => {
      const f = Array.from(document.querySelectorAll('iframe')).map((x) => x.getBoundingClientRect()).find((b) => b.width > 0 && b.height > 0);
      return f ? { x: f.left + 60, y: f.top + ${i * 40 + 18} } : null;
    })()`);
    if (!at) throw new Error("보이는 프리뷰 iframe 이 없다");
    const buttons = button === "middle" ? 4 : 1;
    await cdp._send("Input.dispatchMouseEvent", { type: "mouseMoved", ...at, button: "none", buttons: 0 });
    await cdp._send("Input.dispatchMouseEvent", { type: "mousePressed", ...at, button, buttons, clickCount: 1 });
    await cdp._send("Input.dispatchMouseEvent", { type: "mouseReleased", ...at, button, buttons: 0, clickCount: 1 });
  };
  /** 사용자가 앱의 다른 곳을 방금 누른 상태를 만들고 연다 — 파일 트리를 눌러 여는 실제 동선이고, 앱 창의 활성화가 켜져 있는 이때가
   *  페이지가 스스로 보낸 요청이 통과하기 가장 쉬운 때다. 켜져 있는지부터 재야 "안 열렸다"가 의미를 갖는다. */
  const openAfterAppInput = async (where, open) => {
    for (const type of ["keyDown", "keyUp"])
      await cdp._send("Input.dispatchKeyEvent", { type, key: "Shift", code: "ShiftLeft", windowsVirtualKeyCode: 16 });
    await open();
    const v = await poll(state, (s) => s?.said.includes("loaded"));
    const appActive = await cdp.eval(`navigator.userActivation.isActive`);
    await sleep(300); // 스스로 보낸 메시지가 처리될 틈
    const now = await cdp.eval(state);
    r.check(
      `${where}: 앱을 누른 직후라도 페이지가 스스로 보낸 요청은 열지 않는다`,
      !!v?.said.includes("loaded") && appActive === true && now.opened.length === 0,
      `앱 활성=${appActive} ${J(now)}`,
    );
  };
  const opensOnce = async (label, url, act) => {
    await sleep(600); // 연타 방지 간격(500ms)을 지나서
    await reset();
    await act();
    const v = await poll(state, (s) => s?.opened.length > 0, 12);
    r.check(label, J(v?.opened) === J([url]), J(v));
  };

  const origSel = await cdp.eval(`window.__gpv.ui.getState().selectedProjectId`);
  let tabId = null;
  try {
    mkdirSync(join(fix.repo, ROOT), { recursive: true });
    // 1.5MB 를 넘겨 바로보기로 바로 뜨게 한다 — 스크립트가 큰 본문 끝에서도 붙는지 함께 본다.
    writeFileSync(join(fix.repo, ROOT, "big.html"), `${PAGE}<!--${"x".repeat(1_700_000)}-->`);
    writeFileSync(join(fix.repo, ROOT, "tab.html"), PAGE);
    await cdp.eval(SPY);

    await cdp.eval(`window.__gpv.queryClient.invalidateQueries({ queryKey: ["projects"] })`);
    let selected = null;
    for (let i = 0; i < 12 && selected !== fix.projectId; i++) {
      await cdp.eval(`window.__gpv.ui.getState().selectProject(${J(fix.projectId)})`);
      await sleep(250);
      selected = await cdp.eval(`window.__gpv.ui.getState().selectedProjectId`);
    }
    if (!r.check("픽스처 프로젝트 선택", selected === fix.projectId, String(selected))) return;

    await cdp.eval(`window.__gpv.terminals.getState().setActiveTab(${J(fix.projectId)}, "viewer")`);
    await openAfterAppInput("바로보기", () =>
      cdp.eval(`window.__gpv.ui.getState().selectDiff({ mode: "file", path: ${J(`${ROOT}/big.html`)} })`),
    );
    await opensOnce("바로보기: 외부 링크를 누르면 그 주소를 한 번 연다", EXT, () => clickRow(0));
    await opensOnce("바로보기: 가운데 단추로 눌러도 연다", EXT, () => clickRow(0, "middle"));
    await opensOnce("바로보기: target=_blank 링크도 연다", "https://gpv-e2e.invalid/blank", () => clickRow(3));
    await opensOnce("바로보기: 두 번 빠르게 눌러도 한 번만 연다", EXT, async () => {
      await clickRow(0);
      await clickRow(0);
      await sleep(300);
    });
    await opensOnce("바로보기: 키보드(Enter)로도 연다", EXT, async () => {
      // 문서 안 링크를 눌러 초점을 옮긴 뒤 Shift+Tab 으로 첫 링크에 온다.
      await clickRow(1);
      for (const type of ["keyDown", "keyUp"])
        await cdp._send("Input.dispatchKeyEvent", { type, key: "Tab", code: "Tab", windowsVirtualKeyCode: 9, modifiers: 8 });
      await cdp._send("Input.dispatchKeyEvent", { type: "keyDown", key: "Enter", code: "Enter", windowsVirtualKeyCode: 13, text: "\r" });
      await cdp._send("Input.dispatchKeyEvent", { type: "keyUp", key: "Enter", code: "Enter", windowsVirtualKeyCode: 13 });
    });
    await sleep(600);
    await reset();
    await clickRow(2);
    await clickRow(1);
    await sleep(500);
    const quiet = await cdp.eval(state);
    r.check("바로보기: 페이지가 직접 처리한 링크 · 문서 안 링크는 넘기지 않는다", quiet.opened.length === 0, J(quiet));

    await reset();
    await openAfterAppInput("브라우저 탭", async () => {
      tabId = await cdp.eval(`(async () => {
        const { useBrowsers } = await import('/src/stores/browser.ts');
        const { ipc } = await import('/src/lib/ipc.ts');
        const relPath = ${J(`${ROOT}/tab.html`)};
        const url = await ipc.previewLocalUrl(${J(fix.projectId)}, relPath);
        return useBrowsers.getState().openBrowser(${J(fix.projectId)}, url, { projectId: ${J(fix.projectId)}, relPath }, { title: 'tab.html' });
      })()`);
    });
    await opensOnce("브라우저 탭: 외부 링크를 누르면 그 주소를 한 번 연다", EXT, () => clickRow(0));
  } finally {
    await cdp.eval(UNSPY);
    if (tabId) await cdp.eval(`import('/src/stores/browser.ts').then((m) => m.useBrowsers.getState().closeBrowser(${J(tabId)}))`);
    await cdp.eval(`window.__gpv.ui.getState().closeProjectViewerTabs(${J(fix.projectId)})`);
    await cdp.eval(`window.__gpv.ui.getState().selectProject(${J(origSel)})`);
    rmSync(join(fix.repo, ROOT), { recursive: true, force: true, maxRetries: 5 });
  }
}
