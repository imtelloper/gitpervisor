// 코드 지도(DOCS/code-map-design.md §11) — 창의 DOM 훅(data-gpv)으로 잰다.
//
//   ① 작업트리: 파일 셋을 고치고 하나를 지운 뒤 창을 연다 → 바뀐 칸의 단계(data-level) · 지운 파일의 빗금(data-missing) · 목록 개수
//   ② 배치: 같은 깊이의 칸이 서로 안 겹치고, 자식 칸 넓이 합이 부모(루트는 지도) 넓이를 넘지 않는다 — 옮긴 squarify 의 첫 자동 검사
//   ③ 파일 칸을 누르면 diff 가 열린다 · 폴더 칸을 누르면 들어가고 경로 줄로 돌아온다
//   ④ 작업트리에서 파일을 더 고치면(새 파일 포함) 창이 따라 바뀐다(repo://changed)
//   ⑤ 이미 열린 창에 병합 커밋 원천으로 다시 열면 그 창이 원천을 바꾸고(storage 이벤트), 지도가 비지 않는다 · 병합 안내가 보인다
//   ⑥ Atlas 탭(§9.1): .atlas/atlas.html 이 없으면 탭이 없고, 생기면 탭 → 루프백 프리뷰 iframe(그 주소가 실제로 그 페이지를 준다)
//      → 원천 탭으로 트리맵 복귀
//
// 픽스처는 이 스위트 전용 최소 레포다 — 파일을 지우고 병합 커밋을 만들므로 공유 픽스처를 쓰면 다른 스위트의 status 단언과 엉킨다.
// 단계 기대값은 설계 §4.5 의 절대 기준이다(줄 수: 1–9 → 1 · 10–49 → 2 · 50–199 → 3 · 200+ → 4).

import { writeFileSync, mkdirSync, rmSync } from "node:fs";
import { join } from "node:path";

import { connectLabel, docWindowsBefore, forgetDocTarget, newDocWindow } from "../lib/cdp.mjs";
import { createMinimalRepo, git } from "../lib/git-fixture.mjs";

export const name = "코드 지도 (작업트리 단계 · 빗금 · 목록 · 배치 겹침 없음 · diff 열기 · 폴더 들어가기 · 따라 바뀜 · 병합 커밋)";

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const J = JSON.stringify;
const WIN_API = "/node_modules/@tauri-apps/api/webviewWindow.js";
const VIEW_KEY = "gp:code-map-view";

const lines = (n, tag) => Array.from({ length: n }, (_, i) => `// ${tag} ${i}`).join("\n") + "\n";

export async function run({ cdp, report: r, port }) {
  const hooks = await cdp.eval(`!!(window.__gpv && window.__gpv.openCodeMapWindow && window.__gpv.queryClient)`);
  if (!hooks) {
    r.skip("코드 지도", "window.__gpv.openCodeMapWindow 미노출(dev 빌드 아님) — 스킵");
    return;
  }
  const cdpPort = port ?? cdp.cdpPort ?? 29222;

  const poll = async (fn, ok, tries = 30, ms = 300) => {
    let v;
    for (let i = 0; i < tries; i++) {
      v = await fn().catch(() => null);
      if (ok(v)) return v;
      await sleep(ms);
    }
    return v;
  };

  // ── 픽스처 ──────────────────────────────────────────────────────────────
  const mini = createMinimalRepo();
  const repo = mini.repo;
  const put = (rel, body) => {
    const abs = join(repo, ...rel.split("/"));
    mkdirSync(join(abs, ".."), { recursive: true });
    writeFileSync(abs, body);
  };
  put("src/core/engine.ts", lines(300, "engine"));
  put("src/core/util.ts", lines(60, "util"));
  put("src/ui/view.tsx", lines(100, "view"));
  put("src/ui/style.css", lines(20, "style"));
  put("docs/guide.md", lines(40, "guide"));
  put("gone.txt", lines(10, "gone"));
  git(repo, ["add", "-A"]);
  git(repo, ["commit", "-m", "base"]);
  // 병합 커밋 — 첫 부모와의 차이가 docs/guide.md 하나가 되게 한다(diff-tree 로는 0줄, show --first-parent 로는 나온다).
  git(repo, ["checkout", "-b", "feature"]);
  put("docs/guide.md", lines(40, "guide") + lines(15, "guide-feature"));
  git(repo, ["commit", "-am", "feature: guide"]);
  git(repo, ["checkout", "main"]);
  put("src/ui/style.css", lines(20, "style") + lines(5, "style-main"));
  git(repo, ["commit", "-am", "main: style"]);
  git(repo, ["merge", "--no-ff", "feature", "-m", "merge feature"]);
  const mergeSha = git(repo, ["rev-parse", "HEAD"]);

  // 작업트리 변경: 셋을 고치고 하나를 지운다.
  put("src/core/engine.ts", lines(300, "engine") + lines(250, "engine-more")); // +250 → 단계 4
  put("src/core/util.ts", lines(60, "util") + lines(20, "util-more")); // +20 → 단계 2
  put("src/ui/view.tsx", lines(100, "view") + lines(3, "view-more")); // +3 → 단계 1
  rmSync(join(repo, "gone.txt")); // −10 → 단계 2, 빗금
  const EXPECT = {
    "src/core/engine.ts": "4",
    "src/core/util.ts": "2",
    "src/ui/view.tsx": "1",
    "gone.txt": "2",
  };

  const origView = await cdp.eval(`localStorage.getItem(${J(VIEW_KEY)})`).catch(() => null);
  let projectId = null;
  let winLabel = null;
  let docId = null;
  let w = null;
  const closeWindow = (label) =>
    cdp
      .eval(
        `(async()=>{ try{ const m=await import(${J(WIN_API)}); for(const x of await m.getAllWebviewWindows()){ if(x.label===${J(label)}) await x.close(); } return true; }catch(e){ return false; } })()`,
      )
      .catch(() => {});

  try {
    const added = await cdp.invoke("add_project", { path: repo }, { timeoutMs: 30000 });
    projectId = added.id;
    await cdp.eval(`window.__gpv.queryClient.invalidateQueries({ queryKey: ["projects"] })`).catch(() => {});

    const before = await docWindowsBefore(cdp);
    await cdp.eval(`window.__gpv.openCodeMapWindow(${J(projectId)}, "e2e-codemap")`);
    const opened = await newDocWindow(cdp, before);
    winLabel = opened?.label ?? null;
    docId = opened?.docId ?? null;
    if (!r.check("코드 지도 창이 새로 보인다", !!winLabel, J(opened))) return;
    w = await connectLabel(winLabel, { port: cdpPort }).catch(() => null);
    if (!r.check("코드 지도 창에 CDP 로 붙는다", !!w, winLabel)) return;

    const evalW = (expr) => w.eval(expr);
    const click = (sel) =>
      evalW(`(()=>{ const el = document.querySelector(${J(sel)}); if (!el) return false; el.click(); return true; })()`);
    const cellSel = (path) => `[data-gpv="codemap-cell"][data-path=${J(path)}]`;
    const cellInfo = (path) =>
      evalW(`(()=>{ const el = document.querySelector(${J(cellSel(path))});
        return el ? { level: el.dataset.level, missing: el.dataset.missing, dir: el.dataset.dir, depth: el.dataset.depth } : null; })()`);
    const listPaths = () =>
      evalW(`[...document.querySelectorAll('[data-gpv="codemap-file"]')].map(b => b.dataset.path)`);

    // 보기는 localStorage 에 남는다 — 앞 회차가 "바뀐 곳만"을 남겼을 수 있어 전체 지도로 맞춘다.
    await poll(() => click(`[data-gpv="codemap-view"][data-view="all"]`), (v) => v === true, 20, 250);

    // ── ① 작업트리 ──────────────────────────────────────────────────────────
    const srcTab = await poll(
      () => evalW(`document.querySelector('[data-gpv="codemap-source"][aria-selected="true"]')?.dataset.kind ?? null`),
      (v) => !!v,
    );
    r.check("기본 원천은 작업트리", srcTab === "worktree", `kind=${srcTab}`);

    const levels = await poll(
      async () => {
        const out = {};
        for (const p of Object.keys(EXPECT)) out[p] = await cellInfo(p);
        return out;
      },
      (v) => v && Object.keys(EXPECT).every((p) => v[p]?.level === EXPECT[p]),
      60,
      500,
    );
    for (const [p, want] of Object.entries(EXPECT))
      r.check(`단계: ${p} → ${want}`, levels?.[p]?.level === want, J(levels?.[p]));
    r.check("지운 파일은 빗금 칸(data-missing=1)", levels?.["gone.txt"]?.missing === "1", J(levels?.["gone.txt"]));
    r.check(
      "고친 파일은 빗금이 아니다",
      ["src/core/engine.ts", "src/core/util.ts", "src/ui/view.tsx"].every((p) => levels?.[p]?.missing === "0"),
      J(levels),
    );
    const untouched = await cellInfo("a.txt");
    r.check("안 바뀐 파일은 단계 0(그려졌다면)", untouched === null || untouched.level === "0", J(untouched));

    const list1 = await poll(listPaths, (v) => Array.isArray(v) && v.length === 4, 20, 300);
    r.check(
      "바뀐 파일 목록 = 4개(고친 셋 + 지운 하나)",
      Array.isArray(list1) && list1.length === 4 && Object.keys(EXPECT).every((p) => list1.includes(p)),
      J(list1),
    );
    r.check("목록은 많이 바뀐 순 — 첫 줄이 engine.ts", list1?.[0] === "src/core/engine.ts", J(list1));

    // ── ② 배치: 겹침 없음 · 넓이 합 ≤ 부모 ─────────────────────────────────────
    const geo = await evalW(`(()=>{
      const map = document.querySelector('[data-gpv="codemap-map"]');
      if (!map) return null;
      const m = map.getBoundingClientRect();
      const cells = [...document.querySelectorAll('[data-gpv="codemap-cell"]')].map(el => {
        const b = el.getBoundingClientRect();
        const par = el.parentElement && el.parentElement.closest('[data-gpv="codemap-cell"]');
        return { p: el.dataset.path, d: Number(el.dataset.depth), parent: par ? par.dataset.path : null,
                 x: b.left, y: b.top, w: b.width, h: b.height };
      });
      return { map: { x: m.left, y: m.top, w: m.width, h: m.height }, cells };
    })()`);
    if (r.check("배치 측정 — 칸이 있다", geo && geo.cells.length > 0, `n=${geo?.cells?.length}`)) {
      const TOL = 0.5;
      const overlaps = [];
      const byDepth = new Map();
      for (const c of geo.cells) byDepth.set(c.d, [...(byDepth.get(c.d) ?? []), c]);
      for (const group of byDepth.values())
        for (let i = 0; i < group.length; i++)
          for (let j = i + 1; j < group.length; j++) {
            const a = group[i];
            const b = group[j];
            const ix = Math.min(a.x + a.w, b.x + b.w) - Math.max(a.x, b.x);
            const iy = Math.min(a.y + a.h, b.y + b.h) - Math.max(a.y, b.y);
            if (ix > TOL && iy > TOL) overlaps.push(`${a.p}×${b.p}`);
          }
      r.check("같은 깊이의 칸이 서로 겹치지 않는다", overlaps.length === 0, overlaps.slice(0, 5).join(", "));

      const rectOf = new Map(geo.cells.map((c) => [c.p, c]));
      const sums = new Map();
      for (const c of geo.cells) sums.set(c.parent ?? "", (sums.get(c.parent ?? "") ?? 0) + c.w * c.h);
      const over = [];
      for (const [parent, sum] of sums) {
        const box = parent === "" ? geo.map : rectOf.get(parent);
        if (box && sum > box.w * box.h + 1) over.push(`${parent || "(지도)"} ${Math.round(sum)}>${Math.round(box.w * box.h)}`);
      }
      r.check("자식 칸 넓이 합이 부모 넓이를 넘지 않는다", over.length === 0, over.join(", "));
      const rootSum = sums.get("") ?? 0;
      const mapArea = geo.map.w * geo.map.h;
      r.check(
        "맨 윗단 칸들이 지도를 거의 다 채운다(≥95%)",
        mapArea > 0 && rootSum / mapArea >= 0.95,
        `${Math.round((rootSum / mapArea) * 1000) / 10}%`,
      );
      const outside = geo.cells.filter(
        (c) => c.x < geo.map.x - 1 || c.y < geo.map.y - 1 || c.x + c.w > geo.map.x + geo.map.w + 1 || c.y + c.h > geo.map.y + geo.map.h + 1,
      );
      r.check("칸이 지도 밖으로 나가지 않는다", outside.length === 0, outside.slice(0, 3).map((c) => c.p).join(", "));
    }

    // ── ③ 칸 → diff · 폴더 들어가기 → 경로 줄로 복귀 ─────────────────────────
    const hasDiff = () => evalW(`!!document.querySelector('.monaco-editor, .monaco-diff-editor')`);
    r.check("파일을 누르기 전에는 diff 가 없다", (await hasDiff()) === false);
    const clicked = await click(cellSel("src/core/engine.ts"));
    r.check("engine.ts 칸을 누른다", clicked === true);
    const diffOpen = await poll(hasDiff, (v) => v === true, 60, 500);
    r.check("칸을 누르면 diff 가 열린다", diffOpen === true);
    const rowSelected = await evalW(
      `document.querySelector('[data-gpv="codemap-file"][data-path="src/core/engine.ts"]')?.className.includes('bg-selection') ?? false`,
    );
    r.check("목록에서도 그 파일이 선택된다", rowSelected === true);

    const srcCell = await cellInfo("src");
    r.check("src 는 폴더 칸(data-dir=1)", srcCell?.dir === "1", J(srcCell));
    await click(cellSel("src"));
    const inside = await poll(
      () =>
        evalW(`(()=>{
          const crumbs = [...document.querySelectorAll('[data-gpv="codemap-crumb"]')].map(b => b.dataset.path);
          const top = [...document.querySelectorAll('[data-gpv="codemap-cell"][data-depth="1"]')].map(c => c.dataset.path);
          return { crumbs, top };
        })()`),
      (v) => v && v.crumbs.includes("src") && v.top.length > 0 && v.top.every((p) => p.startsWith("src/")),
      20,
      250,
    );
    r.check(
      "폴더 칸을 누르면 들어간다(경로 줄에 src · 맨 윗단 칸이 전부 src/ 아래)",
      !!inside && inside.crumbs.includes("src") && inside.top.every((p) => p.startsWith("src/")),
      J(inside),
    );
    const listInside = await listPaths();
    r.check(
      "들어간 폴더의 목록은 그 아래 바뀐 파일만(3개)",
      Array.isArray(listInside) && listInside.length === 3 && listInside.every((p) => p.startsWith("src/")),
      J(listInside),
    );
    await click(`[data-gpv="codemap-crumb"][data-path=""]`);
    const back = await poll(
      () => evalW(`[...document.querySelectorAll('[data-gpv="codemap-cell"][data-depth="1"]')].map(c => c.dataset.path)`),
      (v) => Array.isArray(v) && v.includes("src") && v.includes("docs"),
      20,
      250,
    );
    r.check("경로 줄 맨 앞을 누르면 루트로 돌아온다", Array.isArray(back) && back.includes("src") && back.includes("docs"), J(back));

    // "바뀐 곳만" — 남은 칸은 전부 단계 1 이상이다(폴더는 안에서 가장 진한 파일의 단계).
    await click(`[data-gpv="codemap-view"][data-view="changed"]`);
    const changedView = await poll(
      () => evalW(`[...document.querySelectorAll('[data-gpv="codemap-cell"]')].map(c => c.dataset.level)`),
      (v) => Array.isArray(v) && v.length > 0 && v.every((l) => l !== "0"),
      20,
      250,
    );
    r.check(
      "'바뀐 곳만' 보기에는 단계 0 칸이 없다",
      Array.isArray(changedView) && changedView.length > 0 && changedView.every((l) => l !== "0"),
      J(changedView),
    );
    await click(`[data-gpv="codemap-view"][data-view="all"]`);

    // ── ④ 작업트리를 더 고치면 따라 바뀐다 ────────────────────────────────────
    put("src/ui/view.tsx", lines(100, "view") + lines(260, "view-more")); // +260 → 단계 4
    put("src/ui/fresh.ts", lines(12, "fresh")); // 추적 안 하는 새 파일
    const follow = await poll(
      async () => ({ view: (await cellInfo("src/ui/view.tsx"))?.level ?? null, list: await listPaths() }),
      (v) => v && v.view === "4" && Array.isArray(v.list) && v.list.includes("src/ui/fresh.ts"),
      60,
      500,
    );
    r.check("파일을 더 고치면 그 칸의 단계가 따라 바뀐다(1 → 4)", follow?.view === "4", J(follow));
    r.check(
      "새 파일이 목록에 들어온다(5개)",
      Array.isArray(follow?.list) && follow.list.includes("src/ui/fresh.ts") && follow.list.length === 5,
      J(follow?.list),
    );

    // ── ⑤ 열린 창에 병합 커밋 원천으로 다시 연다 ──────────────────────────────
    await cdp.eval(
      `window.__gpv.openCodeMapWindow(${J(projectId)}, "e2e-codemap", { kind: "commit", sha: ${J(mergeSha)} })`,
    );
    const merged = await poll(
      () =>
        evalW(`(()=>{
          const kind = document.querySelector('[data-gpv="codemap-source"][aria-selected="true"]')?.dataset.kind ?? null;
          const changed = [...document.querySelectorAll('[data-gpv="codemap-cell"]')].filter(c => c.dataset.level !== '0' && c.dataset.dir === '0').map(c => c.dataset.path);
          const list = [...document.querySelectorAll('[data-gpv="codemap-file"]')].map(b => b.dataset.path);
          const note = document.querySelector('[data-gpv="codemap-limits"]')?.textContent ?? '';
          return { kind, changed, list, note };
        })()`),
      (v) => v && v.kind === "commit" && v.list.length > 0 && v.note.includes("병합"),
      60,
      500,
    );
    r.check("열린 창이 새 원천(커밋)으로 바뀐다 — 창이 늘지 않고 storage 이벤트로", merged?.kind === "commit", J(merged));
    r.check(
      "병합 커밋 원천에서도 지도가 비지 않는다(첫 부모와의 차이 = docs/guide.md)",
      Array.isArray(merged?.list) && merged.list.length === 1 && merged.list[0] === "docs/guide.md" && merged.changed.includes("docs/guide.md"),
      J(merged),
    );
    r.check("병합 커밋 안내가 보인다", (merged?.note ?? "").includes("병합"), J(merged?.note));
    const visibleAfter = await docWindowsBefore(cdp);
    const extra = visibleAfter.visible.filter((l) => !before.visible.includes(l));
    r.check("다시 열어도 코드 지도 창은 하나", extra.length === 1 && extra[0] === winLabel, J(extra));

    // ── ⑥ Atlas 탭 ───────────────────────────────────────────────────────────
    // 맨 끝에 둔다 — .atlas/ 는 추적 안 하는 새 파일이라 앞 단언들의 작업트리 파일 수를 바꾼다.
    const atlasState = () =>
      evalW(`(()=>({
        tab: !!document.querySelector('[data-gpv="codemap-atlas"]'),
        atlasSel: document.querySelector('[data-gpv="codemap-atlas"]')?.getAttribute('aria-selected') ?? null,
        srcSel: document.querySelector('[data-gpv="codemap-source"][aria-selected="true"]')?.dataset.kind ?? null,
        src: document.querySelector('iframe')?.getAttribute('src') ?? null,
        map: !!document.querySelector('[data-gpv="codemap-map"]'),
      }))()`);
    const noAtlas = await atlasState();
    r.check("Atlas 페이지가 없으면 Atlas 탭이 없다", noAtlas?.tab === false, J(noAtlas));

    const ATLAS_MARK = `gpv-e2e-atlas-${Date.now()}`;
    put(".atlas/atlas.html", `<!DOCTYPE html><html><head><title>atlas</title></head><body><h1>${ATLAS_MARK}</h1></body></html>`);
    // 존재 확인은 창이 뜰 때 한다 — 창을 닫았다 다시 연다(처음 열 때와 같은 길).
    w.close();
    w = null;
    const closedLabel = winLabel;
    await closeWindow(closedLabel);
    await forgetDocTarget(cdp, docId);
    await poll(
      () => docWindowsBefore(cdp),
      (v) => v && !v.visible.includes(closedLabel),
      40,
      250,
    );
    const before2 = await docWindowsBefore(cdp);
    await cdp.eval(`window.__gpv.openCodeMapWindow(${J(projectId)}, "e2e-codemap")`);
    const reopened = await newDocWindow(cdp, before2);
    winLabel = reopened?.label ?? null;
    docId = reopened?.docId ?? docId;
    if (!r.check("코드 지도 창을 다시 연다", !!winLabel, J(reopened))) return;
    w = await connectLabel(winLabel, { port: cdpPort }).catch(() => null);
    if (!r.check("다시 연 창에 CDP 로 붙는다", !!w, winLabel)) return;

    const withTab = await poll(atlasState, (v) => v && v.tab && v.map, 60, 500);
    r.check("Atlas 페이지가 생기면 Atlas 탭이 생긴다", withTab?.tab === true, J(withTab));
    r.check("탭을 누르기 전에는 트리맵이 보이고 Atlas 는 선택 안 됨", withTab?.map === true && withTab?.atlasSel === "false", J(withTab));

    await click(`[data-gpv="codemap-atlas"]`);
    const shown = await poll(atlasState, (v) => v && typeof v.src === "string" && !v.map, 40, 300);
    r.check("Atlas 탭을 누르면 루프백 프리뷰 iframe 이 뜬다", (shown?.src ?? "").startsWith("http://127.0.0.1:"), J(shown));
    r.check("Atlas 화면에서는 트리맵이 사라진다", shown?.map === false, J(shown));
    r.check(
      "Atlas 탭만 선택 상태(원천 탭은 선택 해제)",
      shown?.atlasSel === "true" && shown?.srcSel === null,
      J(shown),
    );
    const page = shown?.src
      ? await fetch(shown.src)
          .then(async (res) => ({ status: res.status, body: await res.text() }))
          .catch((e) => ({ status: 0, body: String(e) }))
      : null;
    r.check(
      "iframe 주소가 실제로 그 Atlas 페이지를 준다(200 · 표식)",
      page?.status === 200 && page.body.includes(ATLAS_MARK),
      J({ status: page?.status, head: page?.body?.slice(0, 160) }),
    );

    await click(`[data-gpv="codemap-source"][data-kind="worktree"]`);
    const backToMap = await poll(atlasState, (v) => v && v.src === null && v.map, 40, 300);
    r.check(
      "원천 탭(작업트리)을 누르면 iframe 이 사라지고 트리맵이 돌아온다",
      backToMap?.src === null && backToMap?.map === true,
      J(backToMap),
    );
    r.check(
      "작업트리 탭이 다시 선택 상태 · Atlas 는 해제",
      backToMap?.srcSel === "worktree" && backToMap?.atlasSel === "false",
      J(backToMap),
    );
  } finally {
    w?.close();
    if (winLabel) await closeWindow(winLabel);
    if (docId) await forgetDocTarget(cdp, docId);
    await cdp
      .eval(
        origView === null
          ? `localStorage.removeItem(${J(VIEW_KEY)})`
          : `localStorage.setItem(${J(VIEW_KEY)}, ${J(origView)})`,
      )
      .catch(() => {});
    if (projectId) await cdp.try("remove_project", { id: projectId });
    await cdp.eval(`window.__gpv.queryClient.invalidateQueries({ queryKey: ["projects"] })`).catch(() => {});
    mini.cleanup();
    await sleep(300);
  }
}
