// 마크다운 본문의 상대경로 이미지 — 파일 뷰어(메인 창)와 문서 창이 **문서 폴더 기준**으로 읽어 그린다.
//
// 2026-12-28 사용자 보고: `![](./images/001/phases.png)` 가 깨진 그림으로 나왔다. 렌더러가 문서 경로를 몰라 웹뷰가 앱 주소 기준으로
// 풀었다. 그래서 "<img> 가 있다"가 아니라 **그림이 디코드됐는가**(naturalWidth)를 잰다 — 깨진 그림도 <img> 는 있다.
import { mkdirSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";

import { connectLabel, docWindowsBefore, forgetDocTarget, newDocWindow } from "../lib/cdp.mjs";

export const name = "마크다운 상대경로 이미지 (파일 뷰어 · 문서 창이 문서 폴더 기준으로 그린다)";

const J = JSON.stringify;
const sleep = (ms) => new Promise((res) => setTimeout(res, ms));
const ROOT = "md-image";
const DOC = `${ROOT}/그림 문서/노트.md`;
const svg = (w) => `<svg xmlns="http://www.w3.org/2000/svg" width="${w}" height="20"><rect width="${w}" height="20" fill="#e88"/></svg>`;
/** alt → 디코드됐을 때의 너비. 둘이 달라야 엉뚱한 파일을 그려도 초록이 되지 않는다. */
const WIDTHS = { 옆폴더: 37, 윗폴더: 53 };

const PROBE = `(() => {
  const body = document.querySelector('.md-body');
  if (!body) return null;
  const widths = {};
  for (const i of body.querySelectorAll('img')) widths[i.alt] = i.complete ? i.naturalWidth : -1;
  return { widths, text: body.textContent };
})()`;

async function checkWindow(r, where, target) {
  const done = (v) => !!v && Object.entries(WIDTHS).every(([alt, w]) => v.widths[alt] === w) && v.text.includes("없는그림.png");
  let got = null;
  for (let i = 0; i < 40 && !done(got); i++) {
    got = await target.eval(PROBE).catch(() => null);
    if (!done(got)) await sleep(250);
  }
  for (const [alt, w] of Object.entries(WIDTHS))
    r.check(`${where}: ${alt} 이미지가 실제로 그려진다(너비 ${w})`, got?.widths[alt] === w, `너비=${got?.widths[alt]}`);
  r.check(`${where}: 없는 파일은 깨진 그림 대신 경로를 말한다`, !!got?.text.includes(`${ROOT}/그림 문서/없는그림.png`), J(got?.text));
}

export async function run({ cdp, report: r, fix, port }) {
  if (!(await cdp.eval(`!!(window.__gpv && window.__gpv.openDocWindow && window.__gpv.queryClient)`))) {
    r.skip("마크다운 상대경로 이미지", "window.__gpv 미노출(dev 빌드 아님)");
    return;
  }
  const cdpPort = port ?? cdp.cdpPort ?? 29222;
  const origSel = await cdp.eval(`window.__gpv.ui.getState().selectedProjectId`);
  let docId = null;
  let label = null;
  let doc = null;
  try {
    mkdirSync(join(fix.repo, ROOT, "그림 문서", "images"), { recursive: true });
    mkdirSync(join(fix.repo, ROOT, "공용"), { recursive: true });
    writeFileSync(join(fix.repo, ROOT, "그림 문서", "images", "단계 1.svg"), svg(WIDTHS.옆폴더));
    writeFileSync(join(fix.repo, ROOT, "공용", "a.svg"), svg(WIDTHS.윗폴더));
    writeFileSync(
      join(fix.repo, ...DOC.split("/")),
      "# 그림\n\n![옆폴더](<./images/단계 1.svg>)\n\n![윗폴더](../공용/a.svg)\n\n![없음](./없는그림.png)\n",
    );

    await cdp.eval(`window.__gpv.queryClient.invalidateQueries({ queryKey: ["projects"] })`);
    let selected = null;
    for (let i = 0; i < 12 && selected !== fix.projectId; i++) {
      await cdp.eval(`window.__gpv.ui.getState().selectProject(${J(fix.projectId)})`);
      await sleep(250);
      selected = await cdp.eval(`window.__gpv.ui.getState().selectedProjectId`);
    }
    if (!r.check("픽스처 프로젝트 선택", selected === fix.projectId, String(selected))) return;
    await cdp.eval(`window.__gpv.terminals.getState().setActiveTab(${J(fix.projectId)}, "viewer")`);
    await cdp.eval(`window.__gpv.ui.getState().selectDiff({ mode: "file", path: ${J(DOC)} })`);
    await checkWindow(r, "파일 뷰어", cdp);

    const before = await docWindowsBefore(cdp);
    await cdp.eval(`window.__gpv.openDocWindow(${J(fix.projectId)}, ${J(DOC)})`);
    const opened = await newDocWindow(cdp, before);
    label = opened?.label ?? null;
    docId = opened?.docId ?? null;
    if (!r.check("문서 창 생성", !!label, label ?? "미발견")) return;
    doc = await connectLabel(label, { port: cdpPort });
    await checkWindow(r, "문서 창", doc);
  } finally {
    if (doc) doc.close();
    if (label)
      await cdp
        .eval(
          `(async()=>{ const m=await import("/node_modules/@tauri-apps/api/webviewWindow.js"); for(const w of await m.getAllWebviewWindows()) if(w.label===${J(label)}) await w.close(); })()`,
        )
        .catch((e) => console.log(`  문서 창 닫기 실패: ${e.message}`));
    if (docId) await forgetDocTarget(cdp, docId);
    await cdp.eval(`window.__gpv.ui.getState().closeProjectViewerTabs(${J(fix.projectId)})`);
    await cdp.eval(`window.__gpv.ui.getState().selectProject(${J(origSel)})`);
    rmSync(join(fix.repo, ROOT), { recursive: true, force: true, maxRetries: 5 });
  }
}
