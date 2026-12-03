// git 워크트리 만들기 · 부모 아래 묶어 보기 · 지우기 (DOCS/agent-worktree-orchestration-design.md §3, §7).
//
// 지키는 계약 셋 — 훅이 아니라 디스크와 DOM 으로 잰다:
//   ① 부모 우클릭 › "새 워크트리…" → `<레포>.worktrees/<이름>` 폴더와 `.git` **파일**이 생기고, 사이드바에서
//      부모 바로 아래(다음 형제 행)에 워크트리 행으로 보인다.
//   ② 파일을 고친 채 "워크트리 지우기" → git 이 거절하고 폴더가 남는다 → "변경을 버리고 지우기" →
//      폴더가 없어지고 **브랜치는 남는다**.
//   ③ 부모 레포 메뉴에는 "워크트리 지우기"가 없고, 커맨드로 불러도 거절된다(폴더 그대로).
//
// 픽스처는 이 스위트 전용 최소 레포다 — 워크트리 묶음 폴더가 레포 **옆**에 생기므로 공유 픽스처를 쓰면
// 다른 스위트의 루트 목록·정리와 엉킨다. 묶음 폴더는 mkdtemp 루트 안이라 cleanup 이 같이 지운다.
import { existsSync, statSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";

import { createMinimalRepo, git } from "../lib/git-fixture.mjs";

export const name = "git 워크트리 (만들기 · 부모 아래 묶음 · 변경 거절 → 버리고 지우기 · 부모 보호)";

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const J = JSON.stringify;

const WT = "e2e-wt";
const MENU = "div.fixed.z-50.min-w-44";

export async function run({ cdp, report: r }) {
  const hooks = await cdp.eval(`!!(window.__gpv && window.__gpv.ui && window.__gpv.queryClient)`);
  if (!hooks) {
    r.skip("git 워크트리", "window.__gpv 미노출(dev 빌드 아님) — 스킵");
    return;
  }

  const poll = async (fn, ok, tries = 20, ms = 250) => {
    let v;
    for (let i = 0; i < tries; i++) {
      v = await fn().catch(() => null);
      if (ok(v)) return v;
      await sleep(ms);
    }
    return v;
  };

  const refreshProjects = () =>
    cdp.eval(`window.__gpv.queryClient.invalidateQueries({ queryKey: ["projects"] })`).catch(() => {});

  /** 사이드바 행 우클릭 → 메뉴 버튼 라벨 목록(행·메뉴가 없으면 null). */
  const openRowMenu = async (projectId) => {
    const ok = await cdp.eval(`(()=>{
      const el = document.querySelector('[data-project-id=${J(projectId)}]');
      if (!el) return false;
      const b = el.getBoundingClientRect();
      el.dispatchEvent(new MouseEvent('contextmenu', {
        bubbles: true, cancelable: true,
        clientX: Math.round(b.left + b.width / 2), clientY: Math.round(b.top + b.height / 2),
      }));
      return true;
    })()`);
    if (ok !== true) return null;
    return poll(
      () =>
        cdp.eval(`(()=>{
          const m = document.querySelector(${J(MENU)});
          return m ? Array.from(m.querySelectorAll('button')).map(b => b.textContent.trim()) : null;
        })()`),
      (v) => Array.isArray(v) && v.length > 0,
      12,
      150,
    );
  };

  const clickIn = (containerSel, label) =>
    cdp.eval(`(()=>{
      const roots = Array.from(document.querySelectorAll(${J(containerSel)}));
      for (const m of roots) {
        const b = Array.from(m.querySelectorAll('button')).find(x => x.textContent.trim() === ${J(label)});
        if (b && !b.disabled) { b.click(); return true; }
      }
      return false;
    })()`);

  const closeMenu = () =>
    cdp.eval(`window.dispatchEvent(new KeyboardEvent('keydown',{key:'Escape',bubbles:true}))`).catch(() => {});

  /** 확인 창(ConfirmHost)의 제목 — 없으면 null. */
  const confirmTitle = () =>
    cdp.eval(`(()=>{
      const t = document.querySelector('div.fixed.inset-0 > div > .font-semibold');
      return t ? t.textContent.trim() : null;
    })()`);

  /** React 제어 입력에 값 넣기 — value setter 를 거쳐야 onChange 가 뜬다. */
  const setField = (sel, value, event = "input") =>
    cdp.eval(`(()=>{
      const el = document.querySelector(${J(sel)});
      if (!el) return false;
      const proto = el instanceof HTMLSelectElement ? HTMLSelectElement.prototype : HTMLInputElement.prototype;
      Object.getOwnPropertyDescriptor(proto, 'value').set.call(el, ${J(value)});
      el.dispatchEvent(new Event(${J(event)}, { bubbles: true }));
      return true;
    })()`);

  const mini = createMinimalRepo();
  const wtDir = join(dirname(mini.repo), "repo.worktrees", WT);
  const origSel = await cdp.eval(`window.__gpv.ui.getState().selectedProjectId`);
  let parentId = null;
  let childId = null;

  try {
    const parent = await cdp.invoke("add_project", { path: mini.repo }, { timeoutMs: 30000 });
    parentId = parent.id;
    await refreshProjects();
    await cdp.eval(`window.__gpv.ui.getState().setAggregateOpen(false)`).catch(() => {});
    const parentRow = await poll(
      () => cdp.eval(`!!document.querySelector('[data-project-id=${J(parentId)}]')`),
      (v) => v === true,
      20,
      250,
    );
    if (!r.check("부모 레포가 사이드바에 보인다", parentRow === true)) return;

    // ── ③(메뉴) 부모 메뉴: "새 워크트리…" 있음 · "워크트리 지우기" 없음 ────────────
    const parentLabels = await openRowMenu(parentId);
    r.check(
      "부모 메뉴에 '새 워크트리…'",
      Array.isArray(parentLabels) && parentLabels.includes("새 워크트리…"),
      `labels=${J(parentLabels)}`,
    );
    r.check(
      "부모 메뉴에 '워크트리 지우기' 없음",
      Array.isArray(parentLabels) && !parentLabels.includes("워크트리 지우기"),
      `labels=${J(parentLabels)}`,
    );

    // ── ① 대화상자로 만들기 ─────────────────────────────────────────────────
    let viaDialog = false;
    if ((await clickIn(MENU, "새 워크트리…")) === true) {
      const dlg = await poll(
        () => cdp.eval(`!!document.querySelector('[data-worktree-create-dialog]')`),
        (v) => v === true,
        12,
        150,
      );
      if (dlg === true) {
        await setField('[data-worktree-create-dialog] input[name="worktree-name"]', WT);
        // 셸만 — 에이전트 CLI 가 없는 머신에서도 같은 동선이 돈다.
        await setField('[data-worktree-create-dialog] select[name="worktree-agent"]', "", "change");
        await sleep(100);
        viaDialog = (await clickIn("[data-worktree-create-dialog]", "만들기")) === true;
      }
    } else {
      await closeMenu();
    }
    r.check("대화상자의 '만들기'로 만든다(실제 동선)", viaDialog);
    if (!viaDialog) {
      const made = await cdp.try("worktree_create", { projectId: parentId, name: WT, base: null }, { timeoutMs: 60000 });
      if (!r.check("worktree_create(커맨드 대체)", made.ok, made.message || "")) return;
    }

    const made = await poll(async () => existsSync(join(wtDir, ".git")), (v) => v === true, 40, 250);
    r.check("워크트리 폴더와 .git 이 생긴다", made === true, wtDir);
    r.check("워크트리의 .git 은 파일(gitdir:)", made === true && statSync(join(wtDir, ".git")).isFile());

    const list = await poll(
      () => cdp.invoke("list_projects"),
      (v) => Array.isArray(v) && v.some((p) => p.path.toLowerCase() === wtDir.toLowerCase() || p.name === WT),
      20,
      250,
    );
    childId = (list || []).find((p) => p.name === WT)?.id ?? null;
    if (!r.check("워크트리가 프로젝트로 등록된다", !!childId, `n=${list?.length}`)) return;

    const parents = await cdp.invoke("worktree_parents");
    r.check("worktree_parents: 자식 → 부모", parents?.[childId] === parentId, J(parents));

    await refreshProjects();
    const nested = await poll(
      () =>
        cdp.eval(`(()=>{
          const p = document.querySelector('[data-project-id=${J(parentId)}]');
          const c = document.querySelector('[data-project-id=${J(childId)}]');
          if (!p || !c) return null;
          return { next: p.nextElementSibling === c, child: c.dataset.worktreeChild === '1' };
        })()`),
      (v) => v && v.next && v.child,
      20,
      250,
    );
    r.check("사이드바: 워크트리 행이 부모 바로 아래(다음 형제)", nested?.next === true, J(nested));
    r.check("사이드바: 워크트리 행으로 표시(data-worktree-child)", nested?.child === true, J(nested));

    // ── ③(커맨드) 부모에 지우기 → 거절 · 폴더 그대로 ─────────────────────────
    const rmParent = await cdp.try("worktree_remove", { projectId: parentId, force: true });
    r.check("부모 레포에 worktree_remove → 거절", !rmParent.ok, rmParent.code || "(ok?)");
    r.check("거절 뒤 부모 폴더 그대로", existsSync(join(mini.repo, ".git")));

    // ── ② 고친 채 지우기 → 거절 → 버리고 지우기 ──────────────────────────────
    // 거절된 지우기는 워크트리의 터미널(에이전트 세션)을 죽이면 안 된다 — 확인 창에서 취소할 수 있어야 한다.
    const childTabs = () =>
      cdp.eval(`window.__gpv.terminals.getState().terminals.filter(t => t.projectId === ${J(childId)}).length`);
    if (!((await childTabs()) > 0)) {
      // 대화상자 동선이면 만들 때 열린 셸이 있다. 커맨드 대체로 만들었으면 여기서 하나 연다.
      await cdp.eval(`window.__gpv.terminals.getState().openTerminal(${J(childId)})`).catch(() => {});
    }
    const tabsBefore = await poll(childTabs, (v) => v > 0, 20, 250);
    r.check("지우기 전 워크트리 터미널 탭이 있다", tabsBefore > 0, `tabs=${tabsBefore}`);
    writeFileSync(join(wtDir, "a.txt"), "changed by e2e\n");
    const childLabels = await openRowMenu(childId);
    r.check(
      "워크트리 메뉴에 '워크트리 지우기'",
      Array.isArray(childLabels) && childLabels.includes("워크트리 지우기"),
      `labels=${J(childLabels)}`,
    );
    let viaUi = false;
    if ((await clickIn(MENU, "워크트리 지우기")) === true) {
      const t1 = await poll(confirmTitle, (v) => v === "워크트리 지우기", 12, 150);
      if (t1 === "워크트리 지우기" && (await clickIn("div.fixed.inset-0", "지우기")) === true) {
        const t2 = await poll(confirmTitle, (v) => v === "변경이 남아 있습니다", 40, 250);
        r.check("변경이 있으면 '변경이 남아 있습니다' 확인이 뜬다", t2 === "변경이 남아 있습니다", `title=${J(t2)}`);
        r.check("거절이면 폴더가 남는다", existsSync(wtDir));
        const tabsAfterRefuse = await childTabs();
        r.check("거절 뒤에도 워크트리 터미널 탭이 남아 있다", tabsAfterRefuse === tabsBefore, `before=${tabsBefore} after=${tabsAfterRefuse}`);
        viaUi = t2 === "변경이 남아 있습니다" && (await clickIn("div.fixed.inset-0", "변경을 버리고 지우기")) === true;
      }
    } else {
      await closeMenu();
    }
    r.check("UI 로 '변경을 버리고 지우기'까지 간다", viaUi);
    if (!viaUi) {
      const dirty = await cdp.try("worktree_remove", { projectId: childId, force: false }, { timeoutMs: 60000 });
      r.check("worktree_remove(force=false) → WORKTREE_DIRTY", !dirty.ok && dirty.code === "WORKTREE_DIRTY", dirty.code || "(ok?)");
      r.check("거절이면 폴더가 남는다(커맨드)", existsSync(wtDir));
      r.check("거절 뒤에도 워크트리 터미널 탭이 남아 있다(커맨드)", (await childTabs()) === tabsBefore);
      await cdp.try("worktree_remove", { projectId: childId, force: true }, { timeoutMs: 60000 });
    }

    const gone = await poll(async () => !existsSync(wtDir), (v) => v === true, 40, 250);
    r.check("버리고 지우면 폴더가 없어진다", gone === true, wtDir);
    const after = await poll(
      () => cdp.invoke("list_projects"),
      (v) => Array.isArray(v) && !v.some((p) => p.id === childId),
      20,
      250,
    );
    r.check("목록에서도 빠진다", Array.isArray(after) && !after.some((p) => p.id === childId));
    if (viaUi) {
      const tabsAfterRemove = await poll(childTabs, (v) => v === 0, 20, 250);
      r.check("지운 뒤엔 워크트리 터미널 탭이 정리된다", tabsAfterRemove === 0, `tabs=${tabsAfterRemove}`);
    }
    if (Array.isArray(after) && !after.some((p) => p.id === childId)) childId = null;
    const branch = git(mini.repo, ["branch", "--list", WT]);
    r.check("브랜치는 남는다", branch.includes(WT), J(branch));
  } finally {
    await closeMenu();
    await cdp.eval(`window.__gpv.ui.getState().closeConfirm()`).catch(() => {});
    if (childId) await cdp.try("remove_project", { id: childId });
    if (existsSync(wtDir)) {
      try {
        git(mini.repo, ["worktree", "remove", "--force", wtDir]);
      } catch {
        /* 아래 cleanup 이 루트째 지운다 — 워크트리 등록은 레포와 함께 사라진다 */
      }
    }
    if (parentId) await cdp.try("remove_project", { id: parentId });
    await refreshProjects();
    if (origSel) await cdp.eval(`window.__gpv.ui.getState().selectProject(${J(origSel)})`).catch(() => {});
    mini.cleanup();
    await sleep(300);
  }
}
