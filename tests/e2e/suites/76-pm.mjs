// 프로젝트(작업 관리, pm) — 모달 · 다섯 뷰 · 기한 배지 · MCP pm 도구 · 별도 창 (DOCS/project-tasks-design.md).
//
// A. IPC 왕복: 프로젝트 · 작업 · 댓글 · 이력 · 뷰의 만들기/고치기/지우기, 거절해야 하는 입력(자기 의존 · 순환 · 날짜 형식 ·
//    없는 상태 · 마지막 뷰)은 거절 뒤 다시 읽어 **아무것도 안 바뀌었는지**까지 잰다. rev 는 실제 변경마다 +1.
// B. 메인 창 DOM(훅 없이): 실제 마우스 · 키 이벤트로 빠른 추가 · Esc 층 · 보드 끌기 · 캘린더 만들기/끌기 · 간트 끌기 ·
//    표 키보드/일괄 변경 · 모든 작업 → 프로젝트 이동 · 기한 지남 배지. 결과는 전부 IPC 로 다시 읽어 확인한다.
// C. MCP pm 도구(진짜 HTTP): 쓰기 꺼짐/켜짐, actor=agent, 없는 상태 이름의 안내, 인증 없는 요청 거절, 화면 반영(pm://changed).
// D. 모달의 [새 창으로] → pm 창이 같은 프로젝트를 보인다.
import { createServer } from "node:net";
import { readFileSync } from "node:fs";

import { connectLabel, docWindowsBefore, forgetDocTarget, newDocWindow } from "../lib/cdp.mjs";

export const name = "프로젝트(작업 관리) — IPC 왕복 · 모달 다섯 뷰 · 기한 배지 · MCP pm 도구 · 별도 창";

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const J = JSON.stringify;

const PREFIX = "gpv-e2e-pm-";
const LS_KEYS = ["gp:pm-last", "gp:pm-views", "gp:pm-size"];
const WIN_API = "/node_modules/@tauri-apps/api/webviewWindow.js";
// e2e 는 한국어로 돈다 — 영어 쪽은 UI 언어가 바뀌어 있어도 같은 메뉴를 찾게 같이 둔다(text-pm.ts 의 값 그대로).
const KIND_NAMES = { board: ["보드", "Board"], calendar: ["캘린더", "Calendar"], gantt: ["간트", "Gantt"], table: ["표", "Table"] };
const BULK_STATUS = ["상태", "Status"];
const OPEN_IN_WINDOW = ["새 창으로", "Open in window"];

const MODAL = `document.querySelector('[data-gpv="pm-modal"]')`;
const inModal = (sel) => `${MODAL}?.querySelector(${J(sel)})`;

async function poll(fn, ok, tries = 30, ms = 200) {
  let v;
  for (let i = 0; i < tries; i++) {
    v = await fn().catch(() => null);
    if (ok(v)) return v;
    await sleep(ms);
  }
  return v;
}

// 날짜 산술은 UTC 로 — 로컬 자정 · 서머타임에 하루가 23/25시간이 되는 것을 피한다(pm-dates.ts pmAddDays 와 같은 규칙).
const addDays = (ymd, n) => {
  const [y, m, d] = ymd.split("-").map(Number);
  return new Date(Date.UTC(y, m - 1, d + n)).toISOString().slice(0, 10);
};
const diffDays = (a, b) => Math.round((Date.parse(`${b}T00:00:00Z`) - Date.parse(`${a}T00:00:00Z`)) / 86400000);

export async function run({ cdp, report: r, port }) {
  await purgeLeftovers({ cdp, r });
  await ipcBlock({ cdp, r });
  await waitFloatPoolWarm(cdp);
  await domBlock({ cdp, r });
  await mcpBlock({ cdp, r });
  await windowBlock({ cdp, r, port });
}

/**
 * 앱은 부팅 직후 유휴 시점에 숨김 풀 창(float-pool-N)을 하나 만든다 — 그 순간 메인 창 웹뷰가 잠깐 포커스를 잃는다
 * (document.hasFocus() false). pm 의 빈 입력(빠른 추가 · 새 프로젝트 이름)은 blur 에 닫히므로, 이 스위트만 혼자 돌려
 * 부팅 직후에 B 가 시작되면 입력이 닫힌 채 누른 Esc 가 모달을 닫아 뒤가 전부 빨개졌다(단독 실행 27회 중 4회 실측).
 * 풀 창이 생길 때까지 기다린 뒤 시작한다. 안 생기는 앱(메모리 경보 · 훅 없는 빌드)이면 기다리다 그냥 간다.
 */
async function waitFloatPoolWarm(cdp) {
  const warmed = await poll(async () => (await docWindowsBefore(cdp)).all, (all) => all.some((l) => l.startsWith("float-pool-")), 40, 300);
  if (!warmed?.some((l) => l.startsWith("float-pool-"))) console.log("  (76) 풀 창이 12초 안에 안 생김 — 그대로 진행");
  await sleep(800); // 창이 생긴 뒤 포커스가 메인 웹뷰로 돌아오는 시간
}

/** 지난 회차가 죽으며 남긴 우리 프로젝트(이름 접두어)를 지운다 — 지우기는 휴지통 이동이라 흔적은 pm/trash 에 남는다. */
async function purgeLeftovers({ cdp, r }) {
  const list = await cdp.try("pm_list_projects", {});
  if (!r.check("시작 정리: pm_list_projects 호출", list.ok, list.message || "")) return;
  const stale = list.r.filter((p) => p.name.startsWith(PREFIX));
  for (const p of stale) await cdp.try("pm_delete_project", { projectId: p.id });
  const after = await cdp.invoke("pm_list_projects");
  r.check(
    "시작 정리: 지난 회차의 gpv-e2e-pm-* 프로젝트가 없다",
    !after.some((p) => p.name.startsWith(PREFIX)),
    `지움 ${stale.length}개`,
  );
}

// ─────────────────────────────── 공용 입력 ───────────────────────────────

function input(cdp) {
  const mouse = (type, x, y, extra = {}) =>
    cdp._send("Input.dispatchMouseEvent", { type, x, y, button: "left", clickCount: 1, ...extra });
  const click = async ({ x, y }) => {
    await mouse("mouseMoved", x, y, { button: "none" });
    await mouse("mousePressed", x, y, { buttons: 1 });
    await mouse("mouseReleased", x, y);
  };
  // 임계(4px)를 넘는 이동을 여러 번 — 한 번에 뛰면 pointermove 하나로 시작과 끝이 겹쳐 미리보기 상태를 건너뛴다.
  const drag = async (from, to, steps = 8) => {
    await mouse("mouseMoved", from.x, from.y, { button: "none" });
    await mouse("mousePressed", from.x, from.y, { buttons: 1 });
    for (let i = 1; i <= steps; i++) {
      const x = from.x + ((to.x - from.x) * i) / steps;
      const y = from.y + ((to.y - from.y) * i) / steps;
      await mouse("mouseMoved", x, y, { buttons: 1 });
      await sleep(30);
    }
    await sleep(120);
    await mouse("mouseReleased", to.x, to.y);
    await sleep(350);
  };
  const KEYS = { Enter: 13, Escape: 27, ArrowDown: 40, ArrowRight: 39 };
  const press = async (key) => {
    for (const type of ["keyDown", "keyUp"])
      await cdp._send("Input.dispatchKeyEvent", { type, key, code: key, windowsVirtualKeyCode: KEYS[key] });
  };
  // insertText 는 포커스 요소에 들어간다 — 창이 OS 전경이 아니면 autoFocus 가 안 먹을 수 있어 한 번 더 건다.
  const typeInto = async (expr, text) => {
    const ok = await cdp.eval(
      `(()=>{ const el=(${expr}); if(!el) return false; if(document.activeElement!==el) el.focus(); return document.activeElement===el; })()`,
    );
    if (!ok) return false;
    await cdp._send("Input.insertText", { text });
    return await cdp.eval(`(()=>{ const el=(${expr}); return !!el && el.value===${J(text)}; })()`);
  };
  /** 요소를 보이게 굴린 뒤 중심 · 경계. */
  const rectOf = (expr, inline = "center") =>
    cdp.eval(
      `(()=>{ const el=(${expr}); if(!el) return null; el.scrollIntoView({block:"center",inline:${J(inline)}});
         const b=el.getBoundingClientRect(); if(!b.width||!b.height) return null;
         return {x:b.left+b.width/2,y:b.top+b.height/2,l:b.left,t:b.top,w:b.width,h:b.height}; })()`,
    );
  return { click, drag, press, typeInto, rectOf };
}

const saveLs = (cdp) => cdp.eval(`(${J(LS_KEYS)}).map((k)=>localStorage.getItem(k))`);
const restoreLs = (cdp, saved) =>
  cdp.eval(
    `(${J(LS_KEYS)}).forEach((k,i)=>{ const v=(${J(saved)})[i]; if(v===null) localStorage.removeItem(k); else localStorage.setItem(k,v); })`,
  );

/** 모달 열기 — 타이틀바 [프로젝트] 버튼을 실제로 누른다. 1280×800 으로 열어 캘린더 칸에 막대 줄이 남게 한다. */
async function openModal(cdp, io) {
  await cdp.eval(`localStorage.setItem("gp:pm-size", ${J(J({ w: 1280, h: 800 }))})`);
  if (await cdp.eval(`!!${MODAL}`)) await closeModal(cdp, io);
  const btn = await io.rectOf(`document.querySelector('[data-gpv="pm-button"]')`);
  if (!btn) return false;
  await io.click(btn);
  return !!(await poll(() => cdp.eval(`!!${inModal('[data-gpv="pm-workspace"]')}`), (v) => v === true, 25));
}

/** Esc 층을 차례로 닫는다(상세 → 모달). 그래도 남으면 dev 훅으로 — 정리 경로라 훅이 없으면 남는다. */
async function closeModal(cdp, io) {
  for (let i = 0; i < 4 && (await cdp.eval(`!!${MODAL}`)); i++) {
    await io.press("Escape");
    await sleep(150);
  }
  if (await cdp.eval(`!!${MODAL}`))
    await cdp.eval(`window.__gpv?.ui?.getState?.().setPmOpen?.(false)`).catch(() => {});
  return !(await cdp.eval(`!!${MODAL}`));
}

/** 프로젝트 헤더(휴지통 버튼과 같은 줄)에 보이는 이름 — 사이드바 이름과 가르려고 헤더만 본다. */
const headerTextExpr = (root = MODAL) =>
  `(()=>{ const t=${root}?.querySelector('[data-gpv="pm-trash-button"]'); return t ? t.parentElement.textContent : null; })()`;

/** 뷰 추가 메뉴 › 종류 — 새 뷰가 만들어지고 바로 골라진다(PmWorkspace addView). */
async function addView(cdp, io, kind) {
  const add = await io.rectOf(inModal('[data-gpv="pm-view-add"]'));
  if (!add) return false;
  await io.click(add);
  const item = `[...document.querySelectorAll('[role="menu"] [role="menuitem"]')].find((b)=>${J(KIND_NAMES[kind])}.includes(b.textContent.trim()))`;
  const at = await poll(() => io.rectOf(item), (v) => !!v, 15);
  if (!at) return false;
  await io.click(at);
  return true;
}

/** 배지 = pm_list_projects 의 overdueCount 합(PmButton) — 99 를 넘으면 "99+", 0 이면 배지가 없다. */
async function badgeVsSum(cdp) {
  const list = await cdp.invoke("pm_list_projects");
  const sum = list.reduce((a, p) => a + p.overdueCount, 0);
  const text = await cdp.eval(`document.querySelector('[data-gpv="pm-overdue-badge"]')?.textContent ?? null`);
  const want = sum === 0 ? null : sum > 99 ? "99+" : String(sum);
  return { sum, text, want, match: text === want, list };
}

// ─────────────────────────────── A. IPC ───────────────────────────────

async function ipcBlock({ cdp, r }) {
  const ts = Date.now();
  const P = `${PREFIX}ipc-${ts}`;
  const get = () => cdp.invoke("pm_get_project", { projectId: P });
  const find = (p, id) => p.tasks.find((t) => t.id === id);
  /** 거절돼야 하는 호출 — 거절 코드 · rev 그대로 · 작업 목록 바이트 그대로까지 본다. */
  const mustReject = async (label, cmd, args, code = "IO") => {
    const before = await get();
    const res = await cdp.try(cmd, { projectId: P, ...args });
    const after = await get();
    r.check(
      `${label}: 거절됨${code ? `(${code})` : ""}`,
      !res.ok && (code === null || res.code === code),
      res.ok ? "통과해 버림" : `${res.code}: ${res.message}`,
    );
    r.check(
      `${label}: 다시 읽어도 그대로(rev · 작업 · 뷰)`,
      after.rev === before.rev && J(after.tasks) === J(before.tasks) && J(after.views) === J(before.views),
      `rev ${before.rev}→${after.rev}`,
    );
  };

  try {
    // ── 프로젝트 ──
    const created = await cdp.invoke("pm_create_project", { projectId: P, name: P, copyFrom: null });
    const ids = created.statuses.map((s) => s.id);
    r.check(
      "pm_create_project: rev 1 · 기본 상태 todo/active/done · 기본 뷰 1개",
      created.rev === 1 && ["todo", "active", "done"].every((x) => ids.includes(x)) && created.views.length === 1,
      J({ rev: created.rev, ids, views: created.views.length }),
    );
    const todoName = created.statuses.find((s) => s.id === "todo")?.name;
    const doneName = created.statuses.find((s) => s.id === "done")?.name;

    const renamed = await cdp.invoke("pm_update_project", { projectId: P, changes: [{ field: "name", value: `${P}-renamed` }] });
    r.check("pm_update_project(name): 이름 바뀜 · rev 2", renamed.name === `${P}-renamed` && renamed.rev === 2, `${renamed.name} rev=${renamed.rev}`);

    // ── 작업 ──
    let p = await cdp.invoke("pm_create_task", { projectId: P, draft: { id: "t1", title: "작업 1", parentId: null, statusId: null } });
    r.check("pm_create_task(t1): 첫 todo 상태 · seq 1 · rev 3", find(p, "t1")?.statusId === "todo" && find(p, "t1")?.seq === 1 && p.rev === 3, J(find(p, "t1")));
    p = await cdp.invoke("pm_create_task", { projectId: P, draft: { id: "t2", title: "작업 2", parentId: null, statusId: "active" } });
    p = await cdp.invoke("pm_create_task", { projectId: P, draft: { id: "c1", title: "하위 1", parentId: "t1", statusId: null } });
    r.check(
      "pm_create_task: 상태 지정(t2=active) · 하위 작업은 부모(t1) 상태를 물려받음",
      find(p, "t2")?.statusId === "active" && find(p, "c1")?.parentId === "t1" && find(p, "c1")?.statusId === "todo" && p.rev === 5,
      J({ t2: find(p, "t2")?.statusId, c1: find(p, "c1"), rev: p.rev }),
    );
    const dup = await cdp.try("pm_create_task", { projectId: P, draft: { id: "t1", title: "중복", parentId: null, statusId: null } });
    r.check("pm_create_task: 같은 id 는 거절(ALREADY_EXISTS)", !dup.ok && dup.code === "ALREADY_EXISTS", dup.code || "통과해 버림");

    p = await cdp.invoke("pm_change_tasks", { projectId: P, taskIds: ["t1"], changes: [{ field: "status", value: "done" }] });
    r.check("상태 → done: closedAt 찍힘 · rev+1", !!find(p, "t1")?.closedAt && p.rev === 6, J({ closedAt: find(p, "t1")?.closedAt, rev: p.rev }));
    p = await cdp.invoke("pm_change_tasks", { projectId: P, taskIds: ["t1"], changes: [{ field: "status", value: "todo" }] });
    r.check("상태 → todo: closedAt 지워짐 · rev+1", find(p, "t1")?.closedAt === null && p.rev === 7, J({ closedAt: find(p, "t1")?.closedAt, rev: p.rev }));
    p = await cdp.invoke("pm_change_tasks", { projectId: P, taskIds: ["t1"], changes: [{ field: "title", value: "작업 1" }] });
    r.check("같은 값으로 바꾸기: 저장 안 함(rev 그대로)", p.rev === 7, `rev=${p.rev}`);

    p = await cdp.invoke("pm_move_tasks", { projectId: P, taskIds: ["t2"], beforeId: "t1", changes: [] });
    const order = p.tasks.map((t) => t.id);
    r.check("pm_move_tasks: t2 가 t1 앞으로 · rev+1", order.indexOf("t2") < order.indexOf("t1") && p.rev === 8, `${order.join(",")} rev=${p.rev}`);
    await mustReject("pm_move_tasks: 옮기는 작업 자신 앞으로", "pm_move_tasks", { taskIds: ["t2"], beforeId: "t2", changes: [] });

    // ── 거절 ──
    await mustReject("자기 자신에 의존", "pm_change_tasks", { taskIds: ["t1"], changes: [{ field: "dependsOn", value: ["t1"] }] });
    p = await cdp.invoke("pm_change_tasks", { projectId: P, taskIds: ["t2"], changes: [{ field: "dependsOn", value: ["t1"] }] });
    r.check("의존 추가(t2 → t1): 저장됨", J(find(p, "t2")?.dependsOn) === J(["t1"]), J(find(p, "t2")?.dependsOn));
    await mustReject("순환 의존(t1 → t2 → t1)", "pm_change_tasks", { taskIds: ["t1"], changes: [{ field: "dependsOn", value: ["t2"] }] });
    await mustReject("날짜 형식 오류(2026-1-5)", "pm_change_tasks", { taskIds: ["t1"], changes: [{ field: "dueDate", value: "2026-1-5" }] });
    await mustReject("시작일 > 마감일", "pm_change_tasks", {
      taskIds: ["t1"],
      changes: [{ field: "startDate", value: "2026-03-10" }, { field: "dueDate", value: "2026-03-01" }],
    });
    await mustReject("없는 상태 id", "pm_change_tasks", { taskIds: ["t1"], changes: [{ field: "status", value: "no-such-status" }] });
    await mustReject("없는 작업 id", "pm_change_tasks", { taskIds: ["nope"], changes: [{ field: "title", value: "x" }] }, "NOT_FOUND");

    // ── 휴지통 ──
    const revBeforeDel = (await get()).rev;
    p = await cdp.invoke("pm_delete_tasks", { projectId: P, taskIds: ["t1"] });
    r.check(
      "pm_delete_tasks(t1): 하위(c1)도 같은 deletedAt · t2 는 그대로 · rev+1",
      !!find(p, "t1")?.deletedAt && find(p, "c1")?.deletedAt === find(p, "t1")?.deletedAt && find(p, "t2")?.deletedAt === null && p.rev === revBeforeDel + 1,
      J({ t1: find(p, "t1")?.deletedAt, c1: find(p, "c1")?.deletedAt }),
    );
    await mustReject("휴지통 작업 고치기", "pm_change_tasks", { taskIds: ["t1"], changes: [{ field: "title", value: "x" }] });
    await mustReject("부모가 휴지통인데 하위만 복원", "pm_restore_tasks", { taskIds: ["c1"] });
    p = await cdp.invoke("pm_restore_tasks", { projectId: P, taskIds: ["t1"] });
    r.check("pm_restore_tasks(t1): t1 · c1 모두 복원", find(p, "t1")?.deletedAt === null && find(p, "c1")?.deletedAt === null, J({ t1: find(p, "t1")?.deletedAt, c1: find(p, "c1")?.deletedAt }));

    // ── 댓글 ──
    p = await cdp.invoke("pm_add_comment", { projectId: P, taskId: "t1", commentId: "e2e-c1", body: "첫 댓글" });
    const c0 = find(p, "t1")?.comments.find((c) => c.id === "e2e-c1");
    r.check("pm_add_comment: 본문 · actor=user · editedAt null", c0?.body === "첫 댓글" && c0?.actor === "user" && c0?.editedAt === null, J(c0));
    p = await cdp.invoke("pm_edit_comment", { projectId: P, taskId: "t1", commentId: "e2e-c1", body: "고친 댓글" });
    const c1 = find(p, "t1")?.comments.find((c) => c.id === "e2e-c1");
    r.check("pm_edit_comment: 본문 바뀜 · editedAt 찍힘", c1?.body === "고친 댓글" && !!c1?.editedAt, J(c1));
    p = await cdp.invoke("pm_delete_comment", { projectId: P, taskId: "t1", commentId: "e2e-c1" });
    r.check("pm_delete_comment: 댓글 사라짐", !find(p, "t1")?.comments.some((c) => c.id === "e2e-c1"), J(find(p, "t1")?.comments));

    // ── 이력 ──
    const acts = await cdp.invoke("pm_get_task_activity", { projectId: P, taskId: "t1" });
    const has = (pred) => acts.some(pred);
    r.check(
      "pm_get_task_activity(t1): created · 상태 변경(이름으로 from/to) · deleted · restored · commented, actor=user",
      has((a) => a.kind === "created") &&
        has((a) => a.kind === "changed" && a.field === "status" && a.from === todoName && a.to === doneName) &&
        has((a) => a.kind === "deleted") &&
        has((a) => a.kind === "restored") &&
        has((a) => a.kind === "commented") &&
        acts.every((a) => a.actor === "user" && a.taskId === "t1"),
      J(acts.map((a) => [a.kind, a.field, a.from, a.to, a.actor])),
    );

    // ── 뷰 ──
    const base = (await get()).views[0];
    p = await cdp.invoke("pm_save_view", { projectId: P, view: { ...base, id: "e2e-v2", name: "e2e 보드", kind: "board" } });
    r.check("pm_save_view: 새 뷰 추가(2개)", p.views.length === 2 && p.views.some((v) => v.id === "e2e-v2" && v.kind === "board"), J(p.views.map((v) => v.id)));
    await mustReject("깨진 뷰(이름 빈칸)", "pm_save_view", { view: { ...base, id: "e2e-v3", name: "   " } });
    await mustReject("깨진 뷰(없는 종류)", "pm_save_view", { view: { ...base, id: "e2e-v3", kind: "nope" } }, null);
    p = await cdp.invoke("pm_delete_view", { projectId: P, viewId: "e2e-v2" });
    r.check("pm_delete_view: 1개로", p.views.length === 1 && p.views[0].id === base.id, J(p.views.map((v) => v.id)));
    await mustReject("마지막 뷰 지우기", "pm_delete_view", { viewId: base.id });
    await mustReject("없는 뷰 지우기", "pm_delete_view", { viewId: "e2e-none" }, "NOT_FOUND");

    // ── 프로젝트 지우기 ──
    await cdp.invoke("pm_delete_project", { projectId: P });
    const list = await cdp.invoke("pm_list_projects");
    const gone = await cdp.try("pm_get_project", { projectId: P });
    r.check("pm_delete_project: 목록에서 사라지고 읽기 실패(휴지통으로 이동)", !list.some((x) => x.id === P) && !gone.ok, gone.code || "읽힘");
  } catch (e) {
    r.check("A. IPC 왕복 (예외)", false, e.message);
  } finally {
    await cdp.try("pm_delete_project", { projectId: P });
  }
}

// ─────────────────────────────── B. 메인 창 DOM ───────────────────────────────

async function domBlock({ cdp, r }) {
  const io = input(cdp);
  const now = await cdp.eval(
    `(()=>{ const d=new Date(); const p=(n)=>String(n).padStart(2,"0"); return {today:d.getFullYear()+"-"+p(d.getMonth()+1)+"-"+p(d.getDate()), min:d.getHours()*60+d.getMinutes()}; })()`,
  );
  // 자정을 넘기면 오늘 기준 날짜(배지 · 캘린더 칸)가 단언 도중 바뀐다.
  if (now.min >= 23 * 60 + 57) {
    r.skip("B. 모달 DOM", `자정 직전(${now.today}) — 날짜 단언이 흔들려 이번 회차는 건너뛴다`);
    return;
  }
  const today = now.today;
  const ts = Date.now();
  const A = `${PREFIX}a-${ts}`;
  const B = `${PREFIX}b-${ts}`;
  const UI_NAME = `${PREFIX}ui-${ts}`;
  const T = { board: "e2e-board", gantt: "e2e-gantt", table: "e2e-table", over: "e2e-over" };
  const savedLs = await saveLs(cdp);
  const get = (id) => cdp.invoke("pm_get_project", { projectId: id });
  const task = async (pid, id) => (await get(pid)).tasks.find((t) => t.id === id);

  try {
    // ── 준비: IPC 로 만든다. 메인 창이 부른 변경은 origin=main 이라 이 창 캐시가 **무시한다**(events.ts attachPmEvents) —
    //    그래서 A 의 내용은 화면이 A 를 처음 읽기 전에 다 만들어 두고, 그 뒤 변경은 전부 UI 로만 한다.
    await cdp.invoke("pm_create_project", { projectId: A, name: A, copyFrom: null });
    await cdp.invoke("pm_create_project", { projectId: B, name: B, copyFrom: null });
    for (const [k, id] of Object.entries(T))
      await cdp.invoke("pm_create_task", { projectId: A, draft: { id, title: `e2e ${k}`, parentId: null, statusId: null } });
    await cdp.invoke("pm_change_tasks", {
      projectId: A,
      taskIds: [T.gantt],
      changes: [{ field: "startDate", value: addDays(today, 1) }, { field: "dueDate", value: addDays(today, 2) }],
    });
    await cdp.invoke("pm_change_tasks", { projectId: A, taskIds: [T.over], changes: [{ field: "dueDate", value: addDays(today, -10) }] });
    await cdp.invoke("pm_create_task", { projectId: B, draft: { id: "e2e-b", title: "e2e b", parentId: null, statusId: null } });
    const a0 = await get(A);
    const statusName = (id) => a0.statuses.find((s) => s.id === id)?.name;

    // ── 열기 · UI 로 새 프로젝트 ──
    if (!r.check("모달 열림([data-gpv=pm-button] 클릭)", await openModal(cdp, io))) return;
    if (!(await cdp.eval(`!!${inModal('[data-gpv="pm-sidebar"]')}`))) {
      const ex = await io.rectOf(inModal('button[aria-label="사이드바 펼치기"]'));
      if (ex) await io.click(ex);
    }
    const np = await poll(() => io.rectOf(inModal('[data-gpv="pm-new-project"]')), (v) => !!v, 15);
    if (!r.check("사이드바 [새 프로젝트] 보임", !!np)) return;
    await io.click(np);
    const npInput = inModal('[data-gpv="pm-sidebar"] input');
    await poll(() => cdp.eval(`!!(${npInput})`), (v) => v === true, 15);
    r.check("새 프로젝트 이름 입력", await io.typeInto(npInput, UI_NAME));
    await io.press("Enter");
    const uiProj = await poll(
      async () => (await cdp.invoke("pm_list_projects")).find((p) => p.name === UI_NAME),
      (v) => !!v,
      25,
    );
    r.check("UI 로 만든 프로젝트가 디스크에 생김", !!uiProj, UI_NAME);
    r.check(
      "새 프로젝트가 곧바로 골라짐(헤더에 이름)",
      !!(await poll(() => cdp.eval(headerTextExpr()), (v) => typeof v === "string" && v.includes(UI_NAME), 25)),
    );
    // 목록 재조회(프로젝트 만들기가 무효화한다)에 IPC 로 만든 A · B 가 같이 실린다.
    const aItem = inModal(`[data-gpv="pm-project-item"][data-pm-project-id="${A}"]`);
    const aAt = await poll(() => io.rectOf(aItem), (v) => !!v, 25);
    if (!r.check("사이드바에 A 보임", !!aAt)) return;

    // ── 9a. 기한 지남 배지 기준값 ──
    const b0 = await poll(() => badgeVsSum(cdp), (v) => v?.match, 25);
    r.check(
      "기한 지남 배지 = pm_list_projects overdueCount 합 · A 의 기한 지남 1",
      !!b0?.match && b0.list.find((p) => p.id === A)?.overdueCount === 1,
      J({ text: b0?.text, want: b0?.want }),
    );

    await io.click(aAt);
    r.check(
      "A 고르기 → 헤더 · 목록 뷰",
      !!(await poll(
        () => cdp.eval(`(${headerTextExpr()} || "").includes(${J(A)}) && !!${inModal('[data-gpv="pm-rows"]')}`),
        (v) => v === true,
        25,
      )),
    );
    r.check("localStorage gp:pm-last = A", (await cdp.eval(`localStorage.getItem("gp:pm-last")`)) === A);

    // ── 1. 빠른 추가 ──
    // 빈 빠른 추가 입력은 blur 에 닫힌다(제품 동작). 회차 중 앱 창이 OS 포커스를 잃으면(다른 창이 앞에 뜸 — 단독 실행에서
    // 6회 중 2회 실측) 입력이 닫혀 그 뒤의 Esc 가 모달을 닫는다 — 그래서 입력이 사라졌으면 다시 열고, Esc 는 글자가 든 채로 잰다.
    const qaBtn = inModal('[data-gpv="pm-quick-add"] button');
    const qaInput = inModal('[data-gpv="pm-quick-add"] input');
    const typeQuickAdd = async (text) => {
      for (let n = 0; n < 3; n++) {
        if (!(await cdp.eval(`!!(${qaInput})`))) {
          const at = await io.rectOf(qaBtn);
          if (at) await io.click(at);
          await poll(() => cdp.eval(`!!(${qaInput})`), (v) => v === true, 15);
        }
        if (await io.typeInto(qaInput, text)) return true;
      }
      return false;
    };
    if (!r.check("목록 빠른 추가 버튼", !!(await io.rectOf(qaBtn)))) return;
    const Q = `e2e quick ${ts}`;
    r.check("빠른 추가 입력", await typeQuickAdd(Q));
    await io.press("Enter");
    const qTask = await poll(async () => (await get(A)).tasks.find((t) => t.title === Q), (v) => !!v, 25);
    r.check("빠른 추가 → 작업 생김(첫 그룹 = todo)", qTask?.statusId === "todo", J(qTask && { statusId: qTask.statusId }));
    r.check("빠른 추가 Esc 준비: 입력에 글자", await typeQuickAdd("esc"));
    await io.press("Escape");
    r.check(
      "빠른 추가 Esc: 입력만 닫히고 모달은 남는다",
      !!(await poll(() => cdp.eval(`!(${qaInput}) && !!${MODAL}`), (v) => v === true, 15)),
      J(await cdp.eval(`({ input: !!(${qaInput}), modal: !!${MODAL}, active: document.activeElement?.tagName })`)),
    );
    r.check("빠른 추가 Esc: 취소한 글자로 작업이 생기지 않았다", !(await get(A)).tasks.some((t) => t.title === "esc"));
    if (!qTask) return;
    const qKey = `${a0.key}-${qTask.seq}`;

    // ── 2. 상세 Esc ──
    const titleBtn = `[...(${inModal(`[data-gpv="pm-task-row"][data-pm-task-id="${qTask.id}"]`)}?.querySelectorAll("button") ?? [])].find((b)=>b.textContent===${J(Q)})`;
    const detail = inModal('[data-gpv="pm-task-detail"]');
    const detailOpen = () => cdp.eval(`(${detail})?.textContent.includes(${J(qKey)}) ?? false`);
    let opened = false;
    // 누름과 뗌 사이에 창이 포커스를 잃으면 click 이 안 생긴다(위와 같은 이유) — 안 열렸으면 다시 누른다.
    for (let n = 0; n < 3 && !opened; n++) {
      const tb = await poll(() => io.rectOf(titleBtn), (v) => !!v, 15);
      if (tb) await io.click(tb);
      opened = !!(await poll(detailOpen, (v) => v === true, 10));
      if (!opened) console.log(`  (76) 제목 클릭 ${n + 1}번째에 상세가 안 열림 — 다시 누른다`);
    }
    if (!r.check("제목 클릭 → 상세 열림(키 표시)", opened, qKey)) return; // 안 열린 채 Esc 를 누르면 모달이 닫혀 뒤가 전부 빨개진다
    await io.press("Escape");
    r.check("상세 Esc: 상세만 닫히고 모달은 남는다", !!(await poll(() => cdp.eval(`!(${detail}) && !!${MODAL}`), (v) => v === true, 15)));

    // ── 3. 필터 팝오버 Esc ──
    const fb = await io.rectOf(inModal('[data-gpv="pm-filter-button"]'));
    if (fb) await io.click(fb);
    const menuOpen = `!!document.querySelector('[role="menu"]')`;
    // 안 열린 채 Esc 를 누르면 모달이 닫힌다 — 그 한 건의 실패가 뒤 단언 전부로 번지지 않게 여기서 멈춘다.
    if (!r.check("필터 팝오버 열림", !!(await poll(() => cdp.eval(menuOpen), (v) => v === true, 15)))) return;
    await io.press("Escape");
    r.check("필터 팝오버 Esc: 팝오버만 닫히고 모달은 남는다", !!(await poll(() => cdp.eval(`!${menuOpen} && !!${MODAL}`), (v) => v === true, 15)));

    // ── 4. 보드 끌기 ──
    r.check("뷰 추가 › 보드", await addView(cdp, io, "board"));
    const card = inModal(`[data-gpv="pm-board-card"][data-pm-task-id="${T.board}"]`);
    const cardAt = await poll(() => io.rectOf(card), (v) => !!v, 20);
    // 열 몸통 가운데 — 진행 중 열은 비어 있어 카드 위가 아니라 열 자체에 떨어진다(overId null).
    const colAt = await io.rectOf(`${inModal('[data-gpv="pm-board-column"][data-pm-group-key="active"]')}?.children[1]`);
    if (r.check("보드: 카드 · 진행 중 열 보임", !!cardAt && !!colAt)) {
      await io.drag(cardAt, colAt);
      const moved = await poll(() => task(A, T.board), (t) => t?.statusId === "active", 20);
      r.check("보드 끌기 → statusId=active(디스크)", moved?.statusId === "active", moved?.statusId);
      r.check("보드 끌기: 놓은 자리의 click 이 상세를 열지 않는다", !(await cdp.eval(`!!(${detail})`)));
      r.check("보드 끌기: 글자 선택이 남지 않는다", (await cdp.eval(`window.getSelection().toString()`)) === "");
    }

    // ── 5. 캘린더 ──
    r.check("뷰 추가 › 캘린더", await addView(cdp, io, "calendar"));
    // 이번 달 안에서 다른 막대(오늘-10, 오늘+1~+2)와 겹치지 않는 같은 요일의 두 칸 — 일주일 차이라 주 줄이 다르다.
    const month = today.slice(0, 7);
    const busy = new Set([addDays(today, -10), addDays(today, 1), addDays(today, 2)]);
    const pair = [10, 11, 12, 13, 14, 15, 16, 17, 18]
      .map((d) => [`${month}-${String(d).padStart(2, "0")}`, `${month}-${String(d + 7).padStart(2, "0")}`])
      .find(([a, b]) => !busy.has(a) && !busy.has(b));
    const dayCell = (d) => inModal(`[data-gpv="pm-calendar-day"][data-pm-date="${d}"]`);
    const d1 = await poll(() => io.rectOf(dayCell(pair[0]), "nearest"), (v) => !!v, 20);
    if (r.check("캘린더: 이번 달 칸 보임", !!d1, pair[0])) {
      // 날짜 숫자 줄(위 24px)에는 막대가 없다 — 그 줄을 눌러야 빈 칸 클릭이다.
      await io.click({ x: d1.x, y: d1.t + 10 });
      const calInput = `${dayCell(pair[0])}?.querySelector("input")`;
      await poll(() => cdp.eval(`!!(${calInput})`), (v) => v === true, 15);
      const CAL = `e2e cal ${ts}`;
      r.check("캘린더 빈 칸 클릭 → 입력", await io.typeInto(calInput, CAL));
      await io.press("Enter");
      const calTask = await poll(async () => (await get(A)).tasks.find((t) => t.title === CAL), (t) => t?.dueDate === pair[0], 25);
      r.check("캘린더 Enter → 그 날 마감인 작업", calTask?.dueDate === pair[0], J(calTask && { dueDate: calTask.dueDate }));
      if (calTask) {
        const bar = await poll(() => io.rectOf(inModal(`[data-gpv="pm-calendar-bar"][data-pm-task-id="${calTask.id}"]`), "nearest"), (v) => !!v, 20);
        const d2 = await io.rectOf(dayCell(pair[1]), "nearest");
        if (r.check("캘린더: 막대 · 놓을 칸 보임", !!bar && !!d2)) {
          await io.drag({ x: bar.x, y: bar.y }, { x: d2.x, y: d2.y });
          const t2 = await poll(() => task(A, calTask.id), (t) => t?.dueDate === pair[1], 20);
          r.check("캘린더 막대 끌기 → 마감일이 놓은 날로(시작일은 그대로 없음)", t2?.dueDate === pair[1] && t2?.startDate === null, J(t2 && { s: t2.startDate, d: t2.dueDate }));
        }
      }
    }

    // ── 6. 간트 ──
    r.check("뷰 추가 › 간트", await addView(cdp, io, "gantt"));
    const src = readFileSync(new URL("../../../src/lib/pm-gantt-layout.ts", import.meta.url), "utf8");
    const dayPx = Number(/PM_GANTT_DAY_PX[^=]*=\s*\{[^}]*\bday:\s*(\d+)/.exec(src)?.[1]);
    if (r.check("간트: pm-gantt-layout.ts 에서 PM_GANTT_DAY_PX.day 읽기", Number.isFinite(dayPx) && dayPx > 0, String(dayPx))) {
      const scaleBtn = inModal('[data-gpv="pm-gantt-scale"][data-pm-gantt-scale="day"]');
      const sb = await poll(() => io.rectOf(scaleBtn), (v) => !!v, 20);
      if (sb) await io.click(sb);
      r.check("간트: 일 단위로", !!(await poll(() => cdp.eval(`(${scaleBtn})?.getAttribute("aria-pressed")`), (v) => v === "true", 20)));
      const barSel = inModal(`[data-gpv="pm-gantt-bar"][data-pm-task-id="${T.gantt}"]:not([data-pm-summary])`);
      const gb = await poll(() => io.rectOf(barSel), (v) => !!v && Math.abs(v.w - 2 * dayPx) <= 2, 20);
      r.check("간트: 날짜 있는 작업에 막대(2일 = 2×dayPx 폭)", !!gb && Math.abs(gb.w - 2 * dayPx) <= 2, J(gb && { w: gb.w, want: 2 * dayPx }));
      const hit = gb && (await cdp.eval(`(()=>{ const e=document.elementFromPoint(${gb.x},${gb.y}); return !!e && e.closest('[data-gpv="pm-gantt-bar"]')?.dataset.pmTaskId===${J(T.gantt)}; })()`));
      if (r.check("간트: 막대 가운데가 다른 요소에 가리지 않음", !!hit)) {
        await io.drag({ x: gb.x, y: gb.y }, { x: gb.x + 3 * dayPx, y: gb.y });
        const g = await poll(() => task(A, T.gantt), (t) => t?.startDate === addDays(today, 4), 20);
        r.check(
          "간트 막대 가로 끌기(+3일 px) → 시작 · 마감이 같이 +3일",
          g?.startDate === addDays(today, 4) && g?.dueDate === addDays(today, 5) && diffDays(g.startDate, g.dueDate) === 1,
          J(g && { s: g.startDate, d: g.dueDate }),
        );
      }
    }

    // ── 7. 표 ──
    r.check("뷰 추가 › 표", await addView(cdp, io, "table"));
    const grid = inModal('[data-gpv="pm-table"]');
    const row = (id) => inModal(`[data-gpv="pm-table-row"][data-pm-task-id="${id}"]`);
    const titleCell = (id) => `${row(id)}?.querySelector('[data-gpv="pm-table-cell"][data-pm-field="title"]')`;
    const activeDesc = `(()=>{ const g=${grid}; const id=g?.getAttribute("aria-activedescendant"); const c=id && document.getElementById(id);
        return c ? {id, field:c.dataset.pmField, task:c.closest("tr")?.dataset.pmTaskId} : null; })()`;
    const tc = await poll(() => io.rectOf(titleCell(T.table)), (v) => !!v, 20);
    if (r.check("표: 줄 보임", !!tc)) {
      await io.click(tc);
      const a1 = await poll(() => cdp.eval(activeDesc), (v) => v?.task === T.table && v?.field === "title", 15);
      r.check("표: 셀 클릭 → 활성 셀(aria-activedescendant)", a1?.task === T.table && a1?.field === "title", J(a1));
      await io.press("Enter");
      const cellInput = `${titleCell(T.table)}?.querySelector("input")`;
      r.check("표: 제목 셀 Enter → 편집 입력", !!(await poll(() => cdp.eval(`!!(${cellInput})`), (v) => v === true, 15)));
      const NEW = `e2e table ${ts}`;
      // 입력은 포커스 때 전체 선택한다(PmInlineTitle) — insertText 가 기존 제목을 갈아 끼운다.
      r.check("표: 새 제목 입력(기존 제목을 덮음)", await io.typeInto(cellInput, NEW));
      await io.press("Enter");
      const renamed = await poll(() => task(A, T.table), (t) => t?.title === NEW, 20);
      r.check("표: 편집 Enter → 제목 저장(디스크)", renamed?.title === NEW, renamed?.title);

      const order = await cdp.eval(`[...(${grid})?.querySelectorAll('[data-gpv="pm-table-row"]') ?? []].map((x)=>x.dataset.pmTaskId)`);
      const next = order[order.indexOf(T.table) + 1];
      const tc2 = await io.rectOf(titleCell(T.table));
      if (tc2 && next) {
        await io.click(tc2);
        await poll(() => cdp.eval(activeDesc), (v) => v?.task === T.table, 15);
        await io.press("ArrowDown");
        const a2 = await poll(() => cdp.eval(activeDesc), (v) => v?.task === next, 15);
        r.check("표: ↓ → 다음 줄 같은 열", a2?.task === next && a2?.field === "title", J(a2));
        await io.press("ArrowRight");
        const a3 = await poll(() => cdp.eval(activeDesc), (v) => v?.field === "status", 15);
        r.check("표: → → 오른쪽 열(상태)", a3?.task === next && a3?.field === "status", J(a3));
      } else r.check("표: 방향키용 다음 줄", false, J({ order, next }));

      // 고르기 — 첫 체크 뒤 일괄 막대(36px)가 위에 생겨 줄이 밀린다: 누를 때마다 다시 잰다.
      const check = (id) => `${row(id)}?.querySelector('[role="checkbox"]')`;
      for (const id of [T.table, T.over]) {
        const cb = await io.rectOf(check(id));
        if (cb) await io.click(cb);
        await poll(() => cdp.eval(`(${check(id)})?.getAttribute("aria-checked")`), (v) => v === "true", 15);
      }
      const bothChecked = await cdp.eval(`[${J(T.table)},${J(T.over)}].every((id)=>document.querySelector('[data-gpv="pm-table-row"][data-pm-task-id="'+id+'"]')?.getAttribute("aria-selected")==="true")`);
      r.check("표: 두 줄 체크(aria-selected)", bothChecked === true);
      const bulkBtn = `[...(${inModal('[data-gpv="pm-table-bulk"]')})?.querySelectorAll("button") ?? []].find((b)=>${J(BULK_STATUS)}.includes(b.textContent.trim()))`;
      const bb = await poll(() => io.rectOf(bulkBtn), (v) => !!v, 15);
      if (r.check("표: 일괄 막대 [상태]", !!bb)) {
        await io.click(bb);
        const doneItem = `[...document.querySelectorAll('[role="menu"] [role="menuitem"]')].find((b)=>b.textContent.trim()===${J(statusName("done"))})`;
        const di = await poll(() => io.rectOf(doneItem), (v) => !!v, 15);
        if (di) await io.click(di);
        const both = await poll(
          async () => {
            const p = await get(A);
            return [T.table, T.over].map((id) => p.tasks.find((t) => t.id === id));
          },
          (ts2) => ts2?.every((t) => t?.statusId === "done" && !!t.closedAt),
          20,
        );
        r.check("표 일괄 상태 → 두 작업 모두 done · closedAt", !!both?.every((t) => t?.statusId === "done" && !!t.closedAt), J(both?.map((t) => t?.statusId)));

        // ── 9b. 기한 지난 작업을 끝냈으니 배지가 하나 준다 ──
        const b1 = await poll(() => badgeVsSum(cdp), (v) => v?.match && v.sum === (b0?.sum ?? NaN) - 1, 25);
        r.check(
          "기한 지남 배지: 완료 처리 뒤 합이 1 줄고 배지도 같다(0 이면 없다)",
          !!b1?.match && b1.sum === (b0?.sum ?? NaN) - 1 && b1.list.find((p) => p.id === A)?.overdueCount === 0,
          J({ before: b0?.sum, after: b1?.sum, text: b1?.text }),
        );
      }
    }

    // ── 8. 모든 작업 → 그 프로젝트로 ──
    const bAt = await io.rectOf(inModal(`[data-gpv="pm-project-item"][data-pm-project-id="${B}"]`));
    if (bAt) await io.click(bAt);
    r.check("B 고르기", !!(await poll(() => cdp.eval(`(${headerTextExpr()} || "").includes(${J(B)})`), (v) => v === true, 20)));
    const all = await io.rectOf(inModal('[data-gpv="pm-all-tasks-item"]'));
    if (all) await io.click(all);
    const allRow = inModal(`[data-gpv="pm-all-task-row"][data-pm-task-id="${qTask.id}"]`);
    const ar = await poll(() => io.rectOf(allRow), (v) => !!v, 20);
    if (r.check("모든 작업: A 의 빠른 추가 작업 줄 보임", !!ar)) {
      await io.click(ar);
      const ok = await poll(
        () =>
          cdp.eval(
            `!${inModal('[data-gpv="pm-all-tasks"]')} && (${headerTextExpr()} || "").includes(${J(A)}) && ((${detail})?.textContent.includes(${J(qKey)}) ?? false) && localStorage.getItem("gp:pm-last")===${J(A)}`,
          ),
        (v) => v === true,
        20,
      );
      r.check("모든 작업 줄 클릭 → A 가 골라지고(gp:pm-last) 그 작업 상세가 열림", ok === true);
    }

    r.check("끝: Esc 로 상세 → 모달 닫힘", await closeModal(cdp, io));
  } catch (e) {
    r.check("B. 모달 DOM (예외)", false, e.message);
  } finally {
    await closeModal(cdp, io).catch(() => {});
    const ui = (await cdp.try("pm_list_projects", {})).r?.find((p) => p.name === UI_NAME);
    for (const id of [A, B, ui?.id]) if (id) await cdp.try("pm_delete_project", { projectId: id });
    await restoreLs(cdp, savedLs).catch(() => {});
    // 메인 창이 부른 지우기는 이 창 캐시가 무시한다 — dev 훅이 있으면 비워 사이드바 · 배지가 지운 프로젝트를 들고 있지 않게.
    await cdp.eval(`window.__gpv?.queryClient?.invalidateQueries({ queryKey: ["pm"] })`).catch(() => {});
  }
}

// ─────────────────────────────── C. MCP pm 도구 ───────────────────────────────

const freePort = () =>
  new Promise((res, rej) => {
    const s = createServer();
    s.once("error", rej);
    s.listen(0, "127.0.0.1", () => {
      const { port } = s.address();
      s.close(() => res(port));
    });
  });

async function mcpBlock({ cdp, r }) {
  const io = input(cdp);
  const ts = Date.now();
  const M = `${PREFIX}mcp-${ts}`;
  const TOKEN = `${PREFIX}token-${ts}`;
  const savedLs = await saveLs(cdp);
  const s0 = await cdp.invoke("get_settings");
  const MCP_KEYS = ["mcpEnabled", "mcpPort", "mcpToken", "mcpAllowWrites"];
  let port = 0;
  let seq = 0;
  const rpc = async (method, params, auth = `Bearer ${TOKEN}`) => {
    const headers = { "content-type": "application/json" };
    if (auth) headers.authorization = auth;
    const res = await fetch(`http://127.0.0.1:${port}/mcp`, {
      method: "POST",
      headers,
      body: J({ jsonrpc: "2.0", id: ++seq, method, params }),
    });
    const text = await res.text();
    let body = null;
    try {
      body = JSON.parse(text);
    } catch {
      body = null; // 401 등은 본문이 JSON 이 아니다 — 상태 코드로 판정한다
    }
    return { status: res.status, body };
  };
  const tool = async (name, args) => {
    const { body } = await rpc("tools/call", { name, arguments: args });
    return { isError: body?.result?.isError === true, text: body?.result?.content?.[0]?.text ?? J(body) };
  };
  const setMcp = async (allowWrites) => {
    const cur = await cdp.invoke("get_settings");
    await cdp.invoke("set_settings", { settings: { ...cur, mcpEnabled: true, mcpPort: port, mcpToken: TOKEN, mcpAllowWrites: allowWrites } });
  };
  const pmTools = async () => ((await rpc("tools/list", {})).body?.result?.tools ?? []).map((t) => t.name).filter((n) => n.startsWith("pm_")).sort();
  const get = () => cdp.invoke("pm_get_project", { projectId: M });

  try {
    port = await freePort();
    await cdp.invoke("pm_create_project", { projectId: M, name: M, copyFrom: null });
    await setMcp(false);
    const st = await cdp.invoke("mcp_status");
    if (!r.check("MCP 서버 켜짐(mcp_status)", st.running && st.port === port, J(st))) return;

    const noAuth = await rpc("tools/list", {}, null);
    r.check("Bearer 없는 요청 → 401", noAuth.status === 401, String(noAuth.status));
    const badAuth = await rpc("tools/list", {}, "Bearer wrong-token");
    r.check("틀린 토큰 → 401", badAuth.status === 401, String(badAuth.status));

    // ── 쓰기 꺼짐 ──
    const off = await pmTools();
    r.check("쓰기 꺼짐: pm 도구는 읽기 3개뿐", J(off) === J(["pm_get_task", "pm_list_projects", "pm_list_tasks"]), J(off));
    const rev0 = (await get()).rev;
    const denied = await tool("pm_create_task", { project: M, title: "꺼짐에서 시도" });
    const afterDenied = await get();
    r.check("쓰기 꺼짐: pm_create_task → isError · 작업 안 생김", denied.isError && afterDenied.tasks.length === 0 && afterDenied.rev === rev0, denied.text.slice(0, 120));

    // ── 쓰기 켜짐 ──
    await setMcp(true);
    const on = await pmTools();
    r.check(
      "쓰기 켜짐: pm 쓰기 도구 3개가 더해짐",
      ["pm_create_task", "pm_update_task", "pm_add_comment"].every((n) => on.includes(n)) && on.length === 6,
      J(on),
    );
    const T1 = `mcp 작업 ${ts}`;
    const made = await tool("pm_create_task", { project: M, title: T1 });
    const mt = (await get()).tasks.find((t) => t.title === T1);
    const madeKey = made.isError ? null : JSON.parse(made.text).key;
    r.check("pm_create_task: 작업 생김 · 키(KEY-seq)를 돌려줌", !!mt && madeKey === `${(await get()).key}-${mt.seq}`, made.text);
    if (!mt) return;

    const T2 = `mcp 바뀐 제목 ${ts}`;
    const upd = await tool("pm_update_task", { task: mt.id, project: M, title: T2 });
    r.check("pm_update_task: 제목 바뀜(디스크)", !upd.isError && (await get()).tasks.find((t) => t.id === mt.id)?.title === T2, upd.text);

    const p0 = await get();
    const bad = await tool("pm_update_task", { task: mt.id, project: M, status: `없는상태-${ts}` });
    const names = p0.statuses.map((s) => s.name);
    r.check(
      "없는 상태 이름 → isError · 메시지에 쓸 수 있는 이름이 다 나온다 · 변경 없음",
      bad.isError && names.every((n) => bad.text.includes(n)) && (await get()).rev === p0.rev,
      bad.text.slice(0, 200),
    );

    const com = await tool("pm_add_comment", { task: mt.id, project: M, body: "에이전트 댓글" });
    const c = (await get()).tasks.find((t) => t.id === mt.id)?.comments.find((x) => x.body === "에이전트 댓글");
    r.check("pm_add_comment: 댓글 actor=agent", !com.isError && c?.actor === "agent", J(c));
    const acts = await cdp.invoke("pm_get_task_activity", { projectId: M, taskId: mt.id });
    r.check(
      "이력: MCP 가 한 created · changed(title) · commented 모두 actor=agent",
      ["created", "commented"].every((k) => acts.some((a) => a.kind === k && a.actor === "agent")) &&
        acts.some((a) => a.kind === "changed" && a.field === "title" && a.actor === "agent") &&
        acts.every((a) => a.actor === "agent"),
      J(acts.map((a) => [a.kind, a.field, a.actor])),
    );

    // ── 화면 반영: 모달이 열린 채 MCP 가 제목을 바꾸면 pm://changed(origin "mcp")로 다시 읽는다 ──
    if (r.check("MCP 화면 반영: 모달 열림", await openModal(cdp, io))) {
      const mAt = await poll(() => io.rectOf(inModal(`[data-gpv="pm-project-item"][data-pm-project-id="${M}"]`)), (v) => !!v, 25);
      if (r.check("MCP 로 만든 프로젝트가 사이드바에(MCP 변경이 목록을 무효화)", !!mAt)) {
        await io.click(mAt);
        const ws = inModal('[data-gpv="pm-workspace"]');
        await poll(() => cdp.eval(`(${ws})?.textContent.includes(${J(T2)}) ?? false`), (v) => v === true, 20);
        const T3 = `mcp 화면 반영 ${ts}`;
        await tool("pm_update_task", { task: mt.id, project: M, title: T3 });
        r.check(
          "MCP 로 바꾼 제목이 열린 모달에 보인다",
          !!(await poll(() => cdp.eval(`(${ws})?.textContent.includes(${J(T3)}) ?? false`), (v) => v === true, 25)),
        );
      }
      await closeModal(cdp, io);
    }
  } catch (e) {
    r.check("C. MCP pm 도구 (예외)", false, e.message);
  } finally {
    // 설정 원복 — 원래 MCP 네 값만 되돌린다(그 사이 다른 설정은 건드리지 않는다). 원래 꺼져 있었으면 서버도 내려간다.
    const cur = await cdp.invoke("get_settings").catch(() => null);
    const back = cur && (await cdp.try("set_settings", { settings: { ...cur, ...Object.fromEntries(MCP_KEYS.map((k) => [k, s0[k]])) } }));
    const s1 = await cdp.invoke("get_settings").catch(() => null);
    r.check("설정 원복: MCP 네 값이 처음과 같다", !!back?.ok && !!s1 && MCP_KEYS.every((k) => s1[k] === s0[k]), J(s1 && Object.fromEntries(MCP_KEYS.map((k) => [k, s1[k]]))));
    const st = await cdp.invoke("mcp_status").catch(() => null);
    const wantRunning = s0.mcpEnabled && s0.mcpToken !== "";
    r.check("설정 원복: 서버 상태가 처음 설정대로", !!st && st.running === wantRunning && (!wantRunning || st.port === s0.mcpPort), J(st));
    if (port) {
      const closed = await fetch(`http://127.0.0.1:${port}/mcp`, { method: "POST", body: "{}" }).then(() => false, () => true);
      r.check("설정 원복: 시험 포트가 닫혔다", closed, String(port));
    }
    await cdp.try("pm_delete_project", { projectId: M });
    await restoreLs(cdp, savedLs).catch(() => {});
    await cdp.eval(`window.__gpv?.queryClient?.invalidateQueries({ queryKey: ["pm"] })`).catch(() => {});
  }
}

// ─────────────────────────────── D. 별도 창 ───────────────────────────────

async function windowBlock({ cdp, r, port }) {
  const io = input(cdp);
  const ts = Date.now();
  const W = `${PREFIX}win-${ts}`;
  const savedLs = await saveLs(cdp);
  let label = null;
  let docId = null;
  let wcdp = null;
  try {
    await cdp.invoke("pm_create_project", { projectId: W, name: W, copyFrom: null });
    // 새 창의 pm 스토어는 gp:pm-last 로 시작한다 — 같은 출처라 localStorage 를 메인 창과 나눈다.
    await cdp.eval(`localStorage.setItem("gp:pm-last", ${J(W)})`);
    if (!r.check("별도 창: 모달 열림", await openModal(cdp, io))) return;
    const before = await docWindowsBefore(cdp);
    const btn = `[...(${MODAL})?.querySelectorAll("button") ?? []].find((b)=>${J(OPEN_IN_WINDOW)}.includes(b.textContent.trim()))`;
    const at = await io.rectOf(btn);
    if (!r.check("모달 [새 창으로] 버튼", !!at)) return;
    await io.click(at);
    r.check("[새 창으로] → 모달은 닫힌다", !!(await poll(() => cdp.eval(`!${MODAL}`), (v) => v === true, 15)));
    const opened = await newDocWindow(cdp, before);
    label = opened?.label ?? null;
    docId = opened?.docId ?? null;
    if (!r.check("pm 창이 떴다(doc-pm 또는 풀 창)", !!label, label || "미발견")) return;
    wcdp = await connectLabel(label, { port }).catch((e) => {
      r.check("pm 창 CDP 연결", false, e.message);
      return null;
    });
    if (!wcdp) return;
    const head = await poll(
      () => wcdp.eval(headerTextExpr(`document.querySelector('[data-gpv="pm-workspace"]')`)),
      (v) => typeof v === "string" && v.includes(W),
      30,
      300,
    );
    r.check("pm 창이 같은 프로젝트(gp:pm-last)를 보인다", typeof head === "string" && head.includes(W), head?.slice(0, 120));
  } catch (e) {
    r.check("D. 별도 창 (예외)", false, e.message);
  } finally {
    if (wcdp) wcdp.close();
    if (label) {
      await cdp
        .eval(
          `(async()=>{ try{ const m=await import(${J(WIN_API)}); for(const w of await m.getAllWebviewWindows()){ if(w.label===${J(label)}) await w.close(); } return true; }catch(e){ return false; } })()`,
        )
        .catch(() => false);
      await forgetDocTarget(cdp, docId);
    }
    await closeModal(cdp, io).catch(() => {});
    await cdp.try("pm_delete_project", { projectId: W });
    await restoreLs(cdp, savedLs).catch(() => {});
  }
}
