// 큰 HTML(1.5MB 초과) — 파일 뷰어가 "너무 큽니다" 대신 바로보기로 그린다.
//
// 2026-12-28 사용자 보고: 이미지를 본문에 품은 4MB index.html 이 안 열렸다. 바로보기는 프리뷰 서버가 파일을 직접 내주므로 크기와 무관한데,
// 원본 편집기용 상한이 먼저 걸려 토글을 눌러도 가려졌다. iframe 은 출처가 달라 안을 들여다볼 수 없다 — **페이지의 스크립트가 보낸 메시지**로
// 끝까지 읽히고 그려졌는지 잰다(<iframe> 이 있다는 것만으로는 빈 화면도 통과한다).
import { mkdirSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";

export const name = "큰 HTML 바로보기 (1.5MB 초과도 렌더 · 다시 만들어지면 따라간다)";

const J = JSON.stringify;
const sleep = (ms) => new Promise((res) => setTimeout(res, ms));
const ROOT = "large-html";
const page = (mark, fillerBytes) =>
  `<!doctype html><meta charset="utf-8"><h1>${mark}</h1><!--${"x".repeat(fillerBytes)}-->` +
  `<script>parent.postMessage({ gpvLargeHtml: document.querySelector("h1").textContent }, "*")</script>`;

const HEADER_BUTTONS = `Array.from(document.querySelectorAll('button')).map((b) => b.textContent.trim()).filter((t) => t === '바로보기' || t === '원본')`;

export async function run({ cdp, report: r, fix }) {
  if (!(await cdp.eval(`!!(window.__gpv && window.__gpv.queryClient)`))) {
    r.skip("큰 HTML 바로보기", "window.__gpv 미노출(dev 빌드 아님)");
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
  const write = (name, body) => writeFileSync(join(fix.repo, ROOT, name), body);
  const open = (name) => cdp.eval(`window.__gpv.ui.getState().selectDiff({ mode: "file", path: ${J(`${ROOT}/${name}`)} })`);
  const origSel = await cdp.eval(`window.__gpv.ui.getState().selectedProjectId`);
  try {
    mkdirSync(join(fix.repo, ROOT), { recursive: true });
    write("index.html", page("첫판", 2_000_000));
    write("small.html", page("작은판", 10));
    await cdp.eval(`(() => {
      window.__gpvLargeHtml = [];
      window.__gpvLargeHtmlOn = (e) => { if (e.data && e.data.gpvLargeHtml) window.__gpvLargeHtml.push(e.data.gpvLargeHtml); };
      window.addEventListener('message', window.__gpvLargeHtmlOn);
    })()`);

    await cdp.eval(`window.__gpv.queryClient.invalidateQueries({ queryKey: ["projects"] })`);
    let selected = null;
    for (let i = 0; i < 12 && selected !== fix.projectId; i++) {
      await cdp.eval(`window.__gpv.ui.getState().selectProject(${J(fix.projectId)})`);
      await sleep(250);
      selected = await cdp.eval(`window.__gpv.ui.getState().selectedProjectId`);
    }
    if (!r.check("픽스처 프로젝트 선택", selected === fix.projectId, String(selected))) return;
    await cdp.eval(`window.__gpv.terminals.getState().setActiveTab(${J(fix.projectId)}, "viewer")`);

    await open("index.html");
    const first = await poll(`window.__gpvLargeHtml`, (v) => v?.includes("첫판"));
    r.check("2MB HTML 이 끝까지 읽혀 스크립트까지 돈다", !!first?.includes("첫판"), J(first));
    const large = await cdp.eval(`({ text: document.body.innerText.includes('파일이 너무 큽니다'), buttons: ${HEADER_BUTTONS} })`);
    r.check("'파일이 너무 큽니다'가 안 보인다", large.text === false);
    r.check("볼 원본이 없으므로 [바로보기 · 원본] 토글도 없다", large.buttons.length === 0, J(large.buttons));

    // 옆 파일이 바뀔 때마다 페이지를 다시 읽으면 스크롤 · 검색어가 날아간다.
    write("other.txt", "x");
    await sleep(1500);
    const still = await cdp.eval(`window.__gpvLargeHtml.length`);
    r.check("다른 파일이 바뀌어도 페이지를 다시 읽지 않는다", still === 1, `읽은 횟수 ${still}`);
    write("index.html", page("둘째판", 2_000_100));
    const second = await poll(`window.__gpvLargeHtml`, (v) => v?.includes("둘째판"));
    r.check("파일이 다시 만들어지면 새 판을 그린다", !!second?.includes("둘째판"), J(second));

    await open("small.html");
    const small = await poll(
      `({ editor: !!document.querySelector('.monaco-editor'), buttons: ${HEADER_BUTTONS} })`,
      (v) => v?.editor && v.buttons.length === 1,
    );
    r.check("작은 HTML 은 그대로 원본 편집기 + [바로보기] 버튼", small?.editor === true && J(small.buttons) === J(["바로보기"]), J(small));
  } finally {
    await cdp.eval(`window.removeEventListener('message', window.__gpvLargeHtmlOn); delete window.__gpvLargeHtml; delete window.__gpvLargeHtmlOn;`);
    await cdp.eval(`window.__gpv.ui.getState().closeProjectViewerTabs(${J(fix.projectId)})`);
    await cdp.eval(`window.__gpv.ui.getState().selectProject(${J(origSel)})`);
    rmSync(join(fix.repo, ROOT), { recursive: true, force: true, maxRetries: 5 });
  }
}
