// 프로젝트(작업 관리, pm) — 모달 · 다섯 뷰 · 기한 배지 · MCP pm 도구 · 별도 창 (DOCS/project-tasks-design.md).
//
// A. IPC 왕복: 프로젝트 · 작업 · 댓글 · 이력 · 뷰의 만들기/고치기/지우기 · 뷰 순서 · 날짜를 가진 작업 만들기 · 작업이 걸린 상태
//    지우기, 거절해야 하는 입력(자기 의존 · 순환 · 날짜 형식 · 없는 상태 · 마지막 뷰 · 순열 아닌 뷰 순서 · remap 없는 상태 삭제)은
//    거절 뒤 다시 읽어 **아무것도 안 바뀌었는지**까지 잰다. rev 는 실제 변경마다 +1.
// B. 메인 창 DOM(훅 없이): 실제 마우스 · 키 이벤트로 빠른 추가 · Esc 층 · 보드 끌기 · 캘린더 만들기(저장 한 번)/끌기 · 간트 끌기 ·
//    표 키보드/일괄 변경 · 모든 작업 → 프로젝트 이동 · 기한 지남 배지. 결과는 전부 IPC 로 다시 읽어 확인한다.
// B2. 같은 방식으로 툴바(그룹 · 정렬 · 필터) · 캘린더 끝 끌기 · 옆 패널 끌기 · 간트 끝 끌기 · 선행 화살표(위반 표시) · 날짜 없는
//    줄 클릭 · 놓친 pointerup(버튼 없는 이동 → 취소) · 상태 추가/이름/삭제 · 뷰 탭(이름 · 이동 · 삭제 · 종류) · 표 열(숨김 · 폭 ·
//    활성 셀) · 이름표 색.
// C. MCP pm 도구(진짜 HTTP): 쓰기 꺼짐/켜짐, actor=agent, 없는 상태 이름의 안내, 인증 없는 요청 거절, 화면 반영(pm://changed).
// D. 모달의 [새 창으로] → pm 창이 같은 프로젝트를 보이고, 그 창에서 뷰 탭을 누르면 그 뷰가 그려진다.
//
// prod 모드(`node tests/e2e/shard.mjs prod` — 프로덕션 번들 + CSP, dev 훅 · /node_modules import 없음)에서도 같은 단언이 돈다.
// 다른 것은 셋뿐이다: 별도 창은 `connectDocWindowProd` 로 찾고, 정리의 dev 훅 호출(캐시 무효화 · 모달 강제 닫기)은 없는 채로 둔다
// (모든 블록이 자기 프로젝트를 화면이 처음 읽기 전에 만들거나 UI 로 목록을 다시 읽히므로 앞 블록의 낡은 캐시에 기대지 않는다).
import { createServer } from "node:net";
import { readFileSync } from "node:fs";

import { connectDocWindowProd, connectLabel, docWindowsBefore, forgetDocTarget, newDocWindow } from "../lib/cdp.mjs";

export const name = "프로젝트(작업 관리) — IPC 왕복 · 모달 다섯 뷰 · 기한 배지 · MCP pm 도구 · 별도 창";

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const J = JSON.stringify;

const PREFIX = "gpv-e2e-pm-";
const LS_KEYS = ["gp:pm-last", "gp:pm-views", "gp:pm-size", "gp:pm-expanded-tasks", "gp:pm-collapsed-groups"];
// e2e 는 한국어로 돈다 — 영어 쪽은 UI 언어가 바뀌어 있어도 같은 메뉴를 찾게 같이 둔다(text-pm.ts 의 값 그대로).
const KIND_NAMES = { board: ["보드", "Board"], calendar: ["캘린더", "Calendar"], gantt: ["간트", "Gantt"], table: ["표", "Table"] };
const BULK_STATUS = ["상태", "Status"];
const GROUP_PRIORITY = ["우선순위", "Priority"];
const SORT_TITLE = ["제목", "Title"];
const RENAME = ["이름 바꾸기", "Rename"];
const STATUS_DELETE = ["삭제", "Delete"];
const VIEW_DELETE = ["뷰 삭제", "Delete view"];
const TO_TABLE = ["표 뷰로 바꾸기", "Change to Table view"];
const CONFIRM_DELETE = ["삭제", "Delete"];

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
  const prod = !(await cdp.eval("!!window.__gpv?.ui").catch(() => false));
  if (prod) {
    const origin = await cdp.eval("location.origin").catch(() => null);
    // dev 훅도 없고 앱 프로토콜도 아니면 엉뚱한 앱 · 빌드에 붙은 것이다 — skip 이 아니라 실패(72 와 같은 판정).
    if (!r.check("(prod) 훅 없는 창의 origin 이 http://tauri.localhost 다", origin === "http://tauri.localhost", `origin=${origin}`)) return;
  }
  await purgeLeftovers({ cdp, r });
  await ipcBlock({ cdp, r });
  await waitFloatPoolWarm(cdp);
  await domBlock({ cdp, r });
  await featureBlock({ cdp, r });
  await expandAllBlock({ cdp, r });
  await mcpBlock({ cdp, r });
  await windowBlock({ cdp, r, port, prod });
}

/**
 * 앱은 부팅 직후 유휴 시점에 숨김 풀 창(float-pool-N)을 하나 만든다 — 그 순간 메인 창 웹뷰가 잠깐 포커스를 잃는다
 * (document.hasFocus() false). pm 의 빈 입력(빠른 추가 · 새 프로젝트 이름)은 blur 에 닫히고 진행 중인 끌기도 window blur 에
 * 취소되므로, 이 스위트만 혼자 돌려 부팅 직후에 B 가 시작되면 입력이 닫힌 채 누른 Esc 가 모달을 닫아 뒤가 전부 빨개졌다
 * (단독 실행 27회 중 4회 실측). 풀 창이 생길 때까지 기다린 뒤 시작한다. 안 생기는 앱(메모리 경보)이면 기다리다 그냥 간다.
 * 창 목록은 창 플러그인 커맨드로 묻는다 — /node_modules 의 Tauri API 모듈은 prod 번들에 없다.
 */
async function waitFloatPoolWarm(cdp) {
  const labels = async () => {
    const res = await cdp.try("plugin:window|get_all_windows", {});
    return res.ok && Array.isArray(res.r) ? res.r.map((w) => (typeof w === "string" ? w : w?.label ?? "")) : [];
  };
  const warmed = await poll(labels, (all) => all.some((l) => l.startsWith("float-pool-")), 40, 300);
  if (!warmed?.some((l) => l.startsWith("float-pool-"))) console.log(`  (76) 풀 창이 12초 안에 안 생김 — 그대로 진행 (창: ${J(warmed)})`);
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
  const rightClick = async ({ x, y }) => {
    await mouse("mouseMoved", x, y, { button: "none" });
    await mouse("mousePressed", x, y, { button: "right", buttons: 2 });
    await mouse("mouseReleased", x, y, { button: "right" });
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
  /** 굴리지 않고 지금 자리 — 앞에서 굴려 둔 다른 요소의 위치를 흐트러뜨리지 않는다. */
  const rectNow = (expr) =>
    cdp.eval(
      `(()=>{ const el=(${expr}); if(!el) return null; const b=el.getBoundingClientRect(); if(!b.width||!b.height) return null;
         return {x:b.left+b.width/2,y:b.top+b.height/2,l:b.left,t:b.top,w:b.width,h:b.height}; })()`,
    );
  return { mouse, click, rightClick, drag, press, typeInto, rectOf, rectNow };
}

/** 열린 메뉴(role=menu)에서 글자가 맞는 항목 — 이름이 여러 언어 후보면 그중 하나. */
const menuItem = (names) =>
  `[...document.querySelectorAll('[role="menu"] button')].find((b)=>${J(names)}.includes(b.textContent.trim()))`;
/** 전역 확인 · 입력 대화상자(ConfirmHost · PromptHost — z-[60] 바탕) 안의 요소. */
const DIALOG = `document.querySelector('.fixed.inset-0.z-\\\\[60\\\\]')`;
const dialogButton = (names) => `[...(${DIALOG})?.querySelectorAll("button") ?? []].find((b)=>${J(names)}.includes(b.textContent.trim()))`;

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

    // ── 날짜를 가진 초안(캘린더 빈 칸 만들기가 쓰는 길) — 저장 한 번 · 이력 created 한 줄 ──
    const revD = (await get()).rev;
    p = await cdp.invoke("pm_create_task", {
      projectId: P,
      draft: { id: "d1", title: "날짜 작업", parentId: null, statusId: null, startDate: "2026-03-02", dueDate: "2026-03-06" },
    });
    r.check(
      "pm_create_task(날짜 초안): 시작 · 마감이 든 채 생김 · rev+1",
      find(p, "d1")?.startDate === "2026-03-02" && find(p, "d1")?.dueDate === "2026-03-06" && p.rev === revD + 1,
      J({ d1: find(p, "d1") && [find(p, "d1").startDate, find(p, "d1").dueDate], rev: [revD, p.rev] }),
    );
    const dActs = await cdp.invoke("pm_get_task_activity", { projectId: P, taskId: "d1" });
    r.check("pm_create_task(날짜 초안): 이력은 created 한 줄뿐", J(dActs.map((a) => a.kind)) === J(["created"]), J(dActs.map((a) => [a.kind, a.field])));
    const dDraft = (extra) => ({ draft: { id: "d2", title: "날짜 거절", parentId: null, statusId: null, ...extra } });
    await mustReject("초안 날짜 형식 오류(2026-3-6) — 작업이 안 생긴다", "pm_create_task", dDraft({ dueDate: "2026-3-6" }));
    await mustReject("초안 시작일 > 마감일 — 작업이 안 생긴다", "pm_create_task", dDraft({ startDate: "2026-03-10", dueDate: "2026-03-01" }));

    // ── 작업이 걸린 상태 지우기(pm_apply_statuses): remap 없으면 거절, 있으면 작업이 옮겨 가고 이력이 남는다 ──
    const st0 = (await get()).statuses;
    const activeName = st0.find((s) => s.id === "active")?.name;
    await cdp.invoke("pm_update_project", {
      projectId: P,
      changes: [{ field: "statuses", value: { statuses: [...st0, { id: "e2e-s", name: "e2e 상태", color: "#3574f0", kind: "active" }], remap: {} } }],
    });
    p = await cdp.invoke("pm_change_tasks", { projectId: P, taskIds: ["t2"], changes: [{ field: "status", value: "e2e-s" }] });
    r.check("상태 추가 · 작업(t2)을 그 상태로", find(p, "t2")?.statusId === "e2e-s", find(p, "t2")?.statusId);
    await mustReject("작업이 걸린 상태를 remap 없이 지우기", "pm_update_project", {
      changes: [{ field: "statuses", value: { statuses: st0, remap: {} } }],
    });
    p = await cdp.invoke("pm_update_project", { projectId: P, changes: [{ field: "statuses", value: { statuses: st0, remap: { "e2e-s": "active" } } }] });
    const t2Acts = await cdp.invoke("pm_get_task_activity", { projectId: P, taskId: "t2" });
    const lastT2 = t2Acts[t2Acts.length - 1];
    r.check(
      "remap 으로 지우기: 상태가 빠지고 t2 는 active 로 · 이력 changed(status) e2e 상태 → 진행 중",
      J(p.statuses.map((s) => s.id)) === J(st0.map((s) => s.id)) &&
        find(p, "t2")?.statusId === "active" &&
        lastT2?.kind === "changed" && lastT2.field === "status" && lastT2.from === "e2e 상태" && lastT2.to === activeName,
      J({ statuses: p.statuses.map((s) => s.id), t2: find(p, "t2")?.statusId, last: lastT2 && [lastT2.kind, lastT2.field, lastT2.from, lastT2.to] }),
    );

    // ── 뷰 ──
    const base = (await get()).views[0];
    p = await cdp.invoke("pm_save_view", { projectId: P, view: { ...base, id: "e2e-v2", name: "e2e 보드", kind: "board" } });
    r.check("pm_save_view: 새 뷰 추가(2개)", p.views.length === 2 && p.views.some((v) => v.id === "e2e-v2" && v.kind === "board"), J(p.views.map((v) => v.id)));
    await mustReject("깨진 뷰(이름 빈칸)", "pm_save_view", { view: { ...base, id: "e2e-v3", name: "   " } });
    await mustReject("깨진 뷰(없는 종류)", "pm_save_view", { view: { ...base, id: "e2e-v3", kind: "nope" } }, null);

    // ── 뷰 순서(pm_reorder_views): 순열만 받는다, 이력은 없다 ──
    p = await cdp.invoke("pm_save_view", { projectId: P, view: { ...base, id: "e2e-v3", name: "e2e 표", kind: "table" } });
    const revV = p.rev;
    p = await cdp.invoke("pm_reorder_views", { projectId: P, viewIds: ["e2e-v3", base.id, "e2e-v2"] });
    r.check(
      "pm_reorder_views: 순서가 [v3, 기본, v2] 로 · rev+1",
      J(p.views.map((v) => v.id)) === J(["e2e-v3", base.id, "e2e-v2"]) && p.rev === revV + 1,
      J({ order: p.views.map((v) => v.id), rev: [revV, p.rev] }),
    );
    r.check("pm_reorder_views: 다시 읽어도 그 순서", J((await get()).views.map((v) => v.id)) === J(["e2e-v3", base.id, "e2e-v2"]));
    await mustReject("뷰 순서: 개수가 다름", "pm_reorder_views", { viewIds: ["e2e-v3", base.id] });
    await mustReject("뷰 순서: 없는 id", "pm_reorder_views", { viewIds: ["e2e-v3", base.id, "e2e-nope"] });
    await mustReject("뷰 순서: 중복 id", "pm_reorder_views", { viewIds: ["e2e-v3", "e2e-v3", "e2e-v2"] });
    p = await cdp.invoke("pm_delete_view", { projectId: P, viewId: "e2e-v3" });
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
      const ex = await io.rectOf(inModal('[data-gpv="pm-sidebar-expand"]'));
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
      const revCal = (await get(A)).rev;
      await io.press("Enter");
      const calTask = await poll(async () => (await get(A)).tasks.find((t) => t.title === CAL), (t) => t?.dueDate === pair[0], 25);
      r.check("캘린더 Enter → 그 날 마감인 작업", calTask?.dueDate === pair[0], J(calTask && { dueDate: calTask.dueDate }));
      if (calTask) {
        // 예전 길(만들기 → 마감 바꾸기)은 저장이 두 번이고 두 번째가 조금 늦게 온다 — 그 시간을 기다린 뒤 잰다.
        await sleep(700);
        const revAfter = (await get(A)).rev;
        const calActs = await cdp.invoke("pm_get_task_activity", { projectId: A, taskId: calTask.id });
        r.check(
          "캘린더 빈 칸 만들기는 저장 한 번(rev+1 · 이력 created 한 줄)",
          revAfter === revCal + 1 && J(calActs.map((a) => a.kind)) === J(["created"]),
          J({ rev: [revCal, revAfter], acts: calActs.map((a) => [a.kind, a.field]) }),
        );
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
      // 완료 작업의 지난 마감일은 빨갛지 않아야 한다(2026-12-07 사용자 보고) — 완료 전엔 빨간 칸이 있어야 단언이 의미가 있다.
      const overRowDanger = `!!document.querySelector('[data-gpv="pm-table-row"][data-pm-task-id="${T.over}"] .text-danger')`;
      r.check("표: 완료 전 기한 지난 작업의 마감일 칸은 빨갛다", (await cdp.eval(overRowDanger)) === true);
      // 9b 기준은 9a(b0)가 아니라 완료 직전 값이다 — 캘린더 단계의 작업(마감 = 이번 달 10~25일)이 그새 오늘을 지나
      // 기한 지남에 더해진다(2026-12-19: 12-17 로 끌린 작업 때문에 before=after=1).
      const bPre = await poll(() => badgeVsSum(cdp), (v) => v?.match, 25);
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
        const dangerGone = await poll(() => cdp.eval(overRowDanger), (v) => v === false, 15);
        r.check("표: 완료한 작업은 마감일이 지났어도 빨갛지 않다", dangerGone === false);

        // ── 9b. 기한 지난 작업을 끝냈으니 배지가 하나 준다 ──
        const aOver = (b) => b?.list.find((p) => p.id === A)?.overdueCount ?? NaN;
        const b1 = await poll(() => badgeVsSum(cdp), (v) => v?.match && v.sum === (bPre?.sum ?? NaN) - 1, 25);
        r.check(
          "기한 지남 배지: 완료 처리 뒤 합이 1 줄고 배지도 같다(0 이면 없다)",
          !!bPre?.match && !!b1?.match && b1.sum === bPre.sum - 1 && aOver(b1) === aOver(bPre) - 1,
          J({ before: bPre?.sum, after: b1?.sum, text: b1?.text, aOver: [aOver(bPre), aOver(b1)] }),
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

// ─────────────────────────────── B2. 툴바 · 끝 끌기 · 취소 · 상태 · 뷰 탭 · 표 열 · 이름표 색 ───────────────────────────────

const weekdayOf = (ymd) => {
  const [y, m, d] = ymd.split("-").map(Number);
  return new Date(Date.UTC(y, m - 1, d)).getUTCDay();
};

async function featureBlock({ cdp, r }) {
  const io = input(cdp);
  const now = await cdp.eval(
    `(()=>{ const d=new Date(); const p=(n)=>String(n).padStart(2,"0"); return {today:d.getFullYear()+"-"+p(d.getMonth()+1)+"-"+p(d.getDate()), min:d.getHours()*60+d.getMinutes()}; })()`,
  );
  if (now.min >= 23 * 60 + 55) {
    r.skip("B2. 툴바 · 끝 끌기 · 상태 · 뷰 탭 · 표 열", `자정 직전(${now.today}) — 날짜 단언이 흔들려 이번 회차는 건너뛴다`);
    return;
  }
  const today = now.today;
  const ts = Date.now();
  const C = `${PREFIX}c-${ts}`;
  const UI2 = `${PREFIX}ui2-${ts}`;
  const K = {
    resize: "c-resize",
    pre: "c-pre",
    ok: "c-ok",
    bad: "c-bad",
    calbar: "c-calbar",
    side: "c-side",
    nodate: "c-nodate",
    tag: "c-tag",
  };
  // 만드는 순서 = 수동 순서. 제목 첫 글자를 섞어 두어 제목 정렬이 줄 순서를 실제로 바꾸게 한다.
  const TITLES = { resize: "m resize", pre: "d pre", ok: "w ok", bad: "b bad", calbar: "t calbar", side: "k side", nodate: "p nodate", tag: "f tag" };
  const TAG_A = "e2e-tag-a";
  const TAG_B = "e2e-tag-b";
  const NEW_COLOR = "#db5c5c";
  const PRIO_KEYS = ["urgent", "high", "normal", "low", "none"];
  // 캘린더: 오늘+1~+7 에는 다른 막대가 있다. 그와 겹치지 않고 한 주 줄 안에서 4일(일~수 시작)이 남는 날 D, 옆 패널을 떨굴 날 S.
  const month = today.slice(0, 7);
  const busy = new Set([1, 2, 3, 4, 5, 6, 7].map((n) => addDays(today, n)));
  const monthDays = Array.from({ length: 28 }, (_, i) => `${month}-${String(i + 1).padStart(2, "0")}`);
  const D = monthDays.find((d) => weekdayOf(d) <= 3 && [0, 1, 2, 3].every((k) => !busy.has(addDays(d, k))));
  const S = monthDays.find((d) => !busy.has(d) && (!D || diffDays(D, d) < 0 || diffDays(D, d) > 3));
  const savedLs = await saveLs(cdp);
  const get = () => cdp.invoke("pm_get_project", { projectId: C });
  const task = async (id) => (await get()).tasks.find((t) => t.id === id);
  const viewOf = async (id) => (await get()).views.find((v) => v.id === id);
  const viewOrder = async () => (await get()).views.map((v) => v.id);
  const menuOpen = () => cdp.eval(`!!document.querySelector('[role="menu"]')`);
  const clickWhenReady = async (expr, label, tries = 15) => {
    const at = await poll(() => io.rectOf(expr), (v) => !!v, tries);
    if (!r.check(label, !!at)) return false;
    await io.click(at);
    return true;
  };

  try {
    if (!r.check("B2 준비: 이번 달의 캘린더 날짜(D · S)", !!D && !!S, J({ today, D, S }))) return;
    // ── 준비: 전부 IPC 로, 화면이 C 를 처음 읽기 전에(메인 창 origin 의 변경은 이 창 캐시가 무시한다) ──
    await cdp.invoke("pm_create_project", { projectId: C, name: C, copyFrom: null });
    await cdp.invoke("pm_update_project", {
      projectId: C,
      changes: [{ field: "tags", value: [{ id: TAG_A, name: "e2e 태그 A", color: "#3574f0" }, { id: TAG_B, name: "e2e 태그 B", color: "#57965c" }] }],
    });
    for (const [k, id] of Object.entries(K))
      await cdp.invoke("pm_create_task", { projectId: C, draft: { id, title: TITLES[k], parentId: null, statusId: k === "tag" ? "active" : null } });
    const dates = (id, s, d, extra = []) =>
      cdp.invoke("pm_change_tasks", { projectId: C, taskIds: [id], changes: [{ field: "startDate", value: s }, { field: "dueDate", value: d }, ...extra] });
    await dates(K.resize, addDays(today, 1), addDays(today, 2));
    await dates(K.pre, addDays(today, 3), addDays(today, 4));
    await dates(K.ok, addDays(today, 6), addDays(today, 7), [{ field: "dependsOn", value: [K.pre] }]);
    // 선행(c-pre)이 끝나는 날에 시작한다 — 순서가 어긋난 관계(위반)
    await dates(K.bad, addDays(today, 4), addDays(today, 5), [{ field: "dependsOn", value: [K.pre] }]);
    await dates(K.calbar, D, addDays(D, 1));
    await cdp.invoke("pm_change_tasks", { projectId: C, taskIds: [K.tag], changes: [{ field: "tags", value: [TAG_A] }] });
    const c0 = await get();
    const LIST = c0.views[0].id;
    const todoName = c0.statuses.find((s) => s.id === "todo")?.name;
    const activeName = c0.statuses.find((s) => s.id === "active")?.name;

    // ── 열기 · 목록을 다시 읽히려고 UI 로 빈 프로젝트를 하나 만든다(그 무효화에 C 가 같이 실린다 — B 와 같은 길) ──
    if (!r.check("B2: 모달 열림", await openModal(cdp, io))) return;
    if (!(await cdp.eval(`!!${inModal('[data-gpv="pm-sidebar"]')}`))) {
      const ex = await io.rectOf(inModal('[data-gpv="pm-sidebar-expand"]'));
      if (ex) await io.click(ex);
    }
    const npInput = inModal('[data-gpv="pm-sidebar"] input');
    let typed = false;
    for (let n = 0; n < 3 && !typed; n++) {
      if (!(await cdp.eval(`!!(${npInput})`))) {
        const np = await poll(() => io.rectOf(inModal('[data-gpv="pm-new-project"]')), (v) => !!v, 15);
        if (np) await io.click(np);
        await poll(() => cdp.eval(`!!(${npInput})`), (v) => v === true, 15);
      }
      typed = await io.typeInto(npInput, UI2);
    }
    if (!r.check("B2: 새 프로젝트 이름 입력", typed)) return;
    await io.press("Enter");
    const cAt = await poll(() => io.rectOf(inModal(`[data-gpv="pm-project-item"][data-pm-project-id="${C}"]`)), (v) => !!v, 25);
    if (!r.check("B2: 사이드바에 C 보임(UI 로 만든 프로젝트의 목록 무효화)", !!cAt)) return;
    await io.click(cAt);
    const ROWS = inModal('[data-gpv="pm-rows"]');
    const rowIds = () => cdp.eval(`[...(${ROWS})?.querySelectorAll('[data-gpv="pm-task-row"]') ?? []].map((e)=>e.dataset.pmTaskId)`);
    const headKeys = () => cdp.eval(`[...(${ROWS})?.querySelectorAll('[data-gpv="pm-group-header"]') ?? []].map((e)=>e.dataset.pmGroupKey)`);
    const r0 = await poll(rowIds, (v) => v?.length === 8, 25);
    if (!r.check("B2: C 고르기 → 목록 뷰에 작업 8줄", r0?.length === 8, J(r0))) return;

    // ── 4. 툴바: 그룹 · 정렬 · 필터 ──
    const h0 = await headKeys();
    r.check("툴바: 처음 그룹 머리는 상태 id", h0.length > 0 && h0.every((k) => c0.statuses.some((s) => s.id === k)), J(h0));
    if (!(await clickWhenReady(inModal('[data-gpv="pm-group-button"]'), "툴바 [그룹] 버튼"))) return;
    if (!(await clickWhenReady(menuItem(GROUP_PRIORITY), "그룹 메뉴 › 우선순위"))) return;
    const h1 = await poll(headKeys, (v) => v?.length > 0 && v.every((k) => PRIO_KEYS.includes(k)), 20);
    r.check("그룹 → 우선순위: 그룹 머리가 우선순위 키로(없음 포함)", h1?.length > 0 && h1.every((k) => PRIO_KEYS.includes(k)) && h1.includes("none"), J(h1));
    const g1 = await poll(() => viewOf(LIST), (v) => v?.config.groupBy === "priority", 20);
    r.check("그룹 → 우선순위: view.config.groupBy 저장(디스크)", g1?.config.groupBy === "priority", J(g1?.config.groupBy));

    const manual = Object.values(K);
    const byTitle = Object.keys(K).sort((a, b) => (TITLES[a] < TITLES[b] ? -1 : 1)).map((k) => K[k]);
    const before = await rowIds();
    r.check("정렬 전: 줄 순서 = 만든 순서(제목 순과 다르다)", J(before) === J(manual) && J(manual) !== J(byTitle), J(before));
    if (!(await clickWhenReady(inModal('[data-gpv="pm-sort-button"]'), "툴바 [정렬] 버튼"))) return;
    if (!(await clickWhenReady(menuItem(SORT_TITLE), "정렬 메뉴 › 제목"))) return;
    const sorted = await poll(rowIds, (v) => J(v) === J(byTitle), 20);
    r.check("정렬 → 제목: 줄 순서가 제목 오름차순으로", J(sorted) === J(byTitle), J(sorted));
    const s1 = await poll(() => viewOf(LIST), (v) => J(v?.config.sort) === J([{ field: "title", dir: "asc" }]), 20);
    r.check("정렬 → 제목: view.config.sort 저장(디스크)", J(s1?.config.sort) === J([{ field: "title", dir: "asc" }]), J(s1?.config.sort));

    if (!(await clickWhenReady(inModal('[data-gpv="pm-filter-button"]'), "툴바 [필터] 버튼"))) return;
    if (!(await clickWhenReady(menuItem([todoName]), `필터 메뉴 › 상태 "${todoName}"`))) return;
    const f1 = await poll(rowIds, (v) => v?.length === 7, 20);
    r.check("필터(상태=할 일): 줄이 하나 준다(진행 중인 c-tag 가 빠짐)", f1?.length === 7 && !f1.includes(K.tag), J(f1));
    const fr1 = await poll(() => viewOf(LIST), (v) => v?.config.filter.rules.length === 1, 20);
    r.check("필터: 규칙 1개 저장(디스크)", fr1?.config.filter.rules.length === 1, J(fr1?.config.filter));
    // 체크 항목은 메뉴를 닫지 않는다 — 같은 항목을 다시 눌러 푼다.
    if (!(await clickWhenReady(menuItem([todoName]), "필터 메뉴가 열린 채 · 같은 항목 다시"))) return;
    const f2 = await poll(rowIds, (v) => v?.length === 8, 20);
    r.check("필터 풀기: 줄 수가 돌아온다", f2?.length === 8, J(f2));
    const fr2 = await poll(() => viewOf(LIST), (v) => v?.config.filter.rules.length === 0, 20);
    r.check("필터 풀기: 규칙 0개(디스크)", fr2?.config.filter.rules.length === 0, J(fr2?.config.filter));
    await io.press("Escape");
    if (!r.check("필터 메뉴 Esc: 메뉴만 닫힘", !!(await poll(() => cdp.eval(`!document.querySelector('[role="menu"]') && !!${MODAL}`), (v) => v === true, 15)))) return;

    // ── 2. 캘린더: 막대 끝 끌기 · 옆 패널(일정 없음) → 날짜 칸 ──
    if (!r.check("B2: 뷰 추가 › 캘린더", await addView(cdp, io, "calendar"))) return;
    const dayCell = (d) => inModal(`[data-gpv="pm-calendar-day"][data-pm-date="${d}"]`);
    const calBar = inModal(`[data-gpv="pm-calendar-bar"][data-pm-task-id="${K.calbar}"]`);
    const cb = await poll(() => io.rectOf(calBar, "nearest"), (v) => !!v, 25);
    const d3 = await io.rectNow(dayCell(addDays(D, 3)));
    if (r.check("캘린더: D~D+1 막대 · D+3 칸 보임", !!cb && !!d3, J({ D, cb: !!cb, d3: !!d3 }))) {
      const grab = { x: cb.l + cb.w - 2, y: cb.y };
      const hit = await cdp.eval(`document.elementFromPoint(${grab.x},${grab.y})?.closest('[data-gpv="pm-calendar-bar"]')?.dataset.pmTaskId ?? null`);
      if (r.check("캘린더: 막대 오른쪽 끝(손잡이 6px 안)이 그 막대", hit === K.calbar, String(hit))) {
        await io.drag(grab, { x: d3.x, y: cb.y });
        const t = await poll(() => task(K.calbar), (x) => x?.dueDate === addDays(D, 3), 20);
        r.check(
          "캘린더 막대 끝 끌기(+2칸) → 마감만 +2일(시작은 그대로)",
          t?.startDate === D && t?.dueDate === addDays(D, 3),
          J(t && { s: t.startDate, d: t.dueDate, want: [D, addDays(D, 3)] }),
        );
      }
    }
    const sideItem = inModal(`[data-gpv="pm-calendar-side-item"][data-pm-task-id="${K.side}"]`);
    const si = await poll(() => io.rectOf(sideItem, "nearest"), (v) => !!v, 20);
    const sCell = await io.rectNow(dayCell(S));
    if (r.check("캘린더: 옆 패널 '일정 없음'에 c-side · 놓을 칸(S) 보임", !!si && !!sCell, J({ S }))) {
      await io.drag({ x: si.x, y: si.y }, { x: sCell.x, y: sCell.y });
      const t = await poll(() => task(K.side), (x) => x?.dueDate === S, 20);
      r.check("옆 패널 항목 → 날짜 칸으로 끌기 → 마감일이 그 날(시작일 없음)", t?.dueDate === S && t?.startDate === null, J(t && { s: t.startDate, d: t.dueDate }));
      r.check("옆 패널 끌기: 놓은 자리의 click 이 상세를 열지 않는다", !(await cdp.eval(`!!${inModal('[data-gpv="pm-task-detail"]')}`)));
    }

    // ── 3 · 9. 간트: 끝 끌기 · 선행 화살표 · 놓친 pointerup · 날짜 없는 줄 클릭 ──
    if (!r.check("B2: 뷰 추가 › 간트", await addView(cdp, io, "gantt"))) return;
    const src = readFileSync(new URL("../../../src/lib/pm-gantt-layout.ts", import.meta.url), "utf8");
    const dayPx = Number(/PM_GANTT_DAY_PX[^=]*=\s*\{[^}]*\bday:\s*(\d+)/.exec(src)?.[1]);
    const scaleBtn = inModal('[data-gpv="pm-gantt-scale"][data-pm-gantt-scale="day"]');
    if (!(await clickWhenReady(scaleBtn, "간트: 일 단위 버튼", 20))) return;
    await poll(() => cdp.eval(`(${scaleBtn})?.getAttribute("aria-pressed")`), (v) => v === "true", 20);
    const links = await poll(
      () => cdp.eval(`[...(${inModal('[data-gpv="pm-gantt"]')})?.querySelectorAll('[data-gpv="pm-gantt-link"]') ?? []].map((p)=>[p.dataset.pmFrom,p.dataset.pmTo,p.dataset.pmViolated==="1"])`),
      (v) => v?.length === 2,
      20,
    );
    const linkOf = (to) => links?.find((l) => l[0] === K.pre && l[1] === to);
    r.check(
      "간트 선행 화살표: c-pre→c-ok(정상) · c-pre→c-bad(위반 표시) 둘",
      links?.length === 2 && linkOf(K.ok)?.[2] === false && linkOf(K.bad)?.[2] === true,
      J(links),
    );

    const resizeBar = inModal(`[data-gpv="pm-gantt-bar"][data-pm-task-id="${K.resize}"]:not([data-pm-summary])`);
    const gb = await poll(() => io.rectOf(resizeBar), (v) => !!v && Math.abs(v.w - 2 * dayPx) <= 2, 20);
    if (r.check("간트: c-resize 막대(2일 폭)", !!gb && Number.isFinite(dayPx), J({ w: gb?.w, dayPx }))) {
      const grab = { x: gb.l + gb.w - 2, y: gb.y };
      const hit = await cdp.eval(`document.elementFromPoint(${grab.x},${grab.y})?.closest('[data-gpv="pm-gantt-bar"]')?.dataset.pmTaskId ?? null`);
      if (r.check("간트: 막대 오른쪽 끝이 그 막대(가리지 않음)", hit === K.resize, String(hit))) {
        await io.drag(grab, { x: grab.x + 2 * dayPx, y: grab.y });
        const t = await poll(() => task(K.resize), (x) => x?.dueDate === addDays(today, 4), 20);
        r.check(
          "간트 막대 끝 끌기(+2일 px) → 마감만 +2일",
          t?.startDate === addDays(today, 1) && t?.dueDate === addDays(today, 4),
          J(t && { s: t.startDate, d: t.dueDate }),
        );
      }
    }

    // 9. 끄는 중 pointerup 을 놓친 경우 — 버튼이 떼진 이동(buttons 0)이 오면 저장 없이 취소돼야 한다.
    const gb2 = await poll(() => io.rectOf(resizeBar), (v) => !!v && Math.abs(v.w - 4 * dayPx) <= 2, 20);
    if (r.check("간트(취소): c-resize 막대(4일 폭)", !!gb2, J({ w: gb2?.w }))) {
      const rev0 = (await get()).rev;
      const t0 = await task(K.resize);
      const { mouse } = io;
      await mouse("mouseMoved", gb2.x, gb2.y, { button: "none" });
      await mouse("mousePressed", gb2.x, gb2.y, { buttons: 1 });
      for (const dx of [8, 16, 24]) {
        await mouse("mouseMoved", gb2.x + dx, gb2.y, { buttons: 1 });
        await sleep(40);
      }
      // 임계를 넘겨 끌기가 실제로 시작됐는지(미리보기 테두리) — 아니면 아래 "안 바뀜"은 아무것도 재지 않는다.
      const dragging = await poll(() => cdp.eval(`(${resizeBar})?.classList.contains("ring-2") ?? false`), (v) => v === true, 10, 50);
      const far = { x: gb2.x + 3 * dayPx, y: gb2.y };
      await mouse("mouseMoved", far.x, far.y, { button: "none", buttons: 0 });
      await sleep(80);
      const after = await cdp.eval(`(${resizeBar})?.classList.contains("ring-2") ?? null`);
      await mouse("mouseReleased", far.x, far.y);
      await sleep(700);
      const t1 = await task(K.resize);
      const rev1 = (await get()).rev;
      r.check("간트(취소): 버튼 누른 이동으로 끌기가 시작됐다(미리보기 테두리)", dragging === true, String(dragging));
      r.check("간트(취소): 버튼이 떼진 이동(buttons 0) → 미리보기가 사라진다", after === false, String(after));
      r.check(
        "간트(취소): 이어서 mouseReleased 가 와도 날짜 · rev 그대로",
        rev1 === rev0 && t1?.startDate === t0?.startDate && t1?.dueDate === t0?.dueDate,
        J({ rev: [rev0, rev1], s: [t0?.startDate, t1?.startDate], d: [t0?.dueDate, t1?.dueDate] }),
      );
      if (await cdp.eval(`!!${inModal('[data-gpv="pm-task-detail"]')}`)) await io.press("Escape");
    }

    const treeRow = inModal(`[data-gpv="pm-gantt-row"][data-pm-task-id="${K.nodate}"]`);
    const tr = await poll(() => io.rectOf(treeRow, "nearest"), (v) => !!v, 20);
    const todayLine = await io.rectOf(inModal('[data-gpv="pm-gantt-today"]'));
    const tr2 = await io.rectNow(treeRow);
    if (r.check("간트: 날짜 없는 줄(c-nodate) · 오늘 선 보임", !!tr && !!todayLine && !!tr2)) {
      const at = { x: todayLine.l + 0.5, y: tr2.y };
      const hit = await cdp.eval(
        `(()=>{ const e=document.elementFromPoint(${at.x},${at.y}); return e ? { bar: !!e.closest('[data-gpv="pm-gantt-bar"]'), tree: !!e.closest('[data-gpv="pm-gantt-row"]') } : null; })()`,
      );
      if (r.check("간트: 누를 자리가 막대 · 트리가 아닌 타임라인 줄", !!hit && !hit.bar && !hit.tree, J(hit))) {
        await io.click(at);
        const t = await poll(() => task(K.nodate), (x) => x?.startDate === today && x?.dueDate === today, 20);
        r.check("간트: 날짜 없는 줄의 타임라인 클릭 → 그 날 하루짜리 일정", t?.startDate === today && t?.dueDate === today, J(t && { s: t.startDate, d: t.dueDate }));
      }
    }

    // ── 5. 상태 관리(보드): 추가 → 이름 바꾸기 → 작업을 옮겨 둔 채 삭제 ──
    if (!r.check("B2: 뷰 추가 › 보드", await addView(cdp, io, "board"))) return;
    const S_NAME = `e2e 새 상태 ${ts}`;
    const S_RENAMED = `e2e 고친 상태 ${ts}`;
    if (!(await clickWhenReady(inModal('[data-gpv="pm-status-add"] button'), "보드: [+ 상태 추가]", 20))) return;
    const addInput = inModal('[data-gpv="pm-status-add"] input');
    await poll(() => cdp.eval(`!!(${addInput})`), (v) => v === true, 15);
    if (!r.check("상태 추가: 이름 입력", await io.typeInto(addInput, S_NAME))) return;
    await io.press("Enter");
    const added = await poll(async () => (await get()).statuses.find((s) => s.name === S_NAME), (v) => !!v, 20);
    if (!r.check("상태 추가 → statuses 에 생김(종류 active)", added?.kind === "active", J(added))) return;
    const col = inModal(`[data-gpv="pm-board-column"][data-pm-group-key="${added.id}"]`);
    const colHead = `${col}?.firstElementChild`;
    const openStatusMenu = async () => {
      const h = await poll(() => io.rectOf(colHead, "nearest"), (v) => !!v, 20);
      if (!h) return false;
      await io.rightClick({ x: h.l + 40, y: h.y });
      return !!(await poll(menuOpen, (v) => v === true, 15));
    };
    if (!r.check("새 상태 열 머리 우클릭 → 상태 메뉴", await openStatusMenu())) return;
    if (!(await clickWhenReady(menuItem(RENAME), "상태 메뉴 › 이름 바꾸기"))) return;
    const promptInput = `${DIALOG}?.querySelector("input")`;
    // 입력 대화상자는 setTimeout 뒤에 포커스하고 기본값을 전부 고른다 — 그 뒤에 넣어야 덮어쓴다.
    const focused = await poll(() => cdp.eval(`document.activeElement === (${promptInput}) && (${promptInput}).selectionEnd > 0`), (v) => v === true, 20);
    if (!r.check("이름 바꾸기 대화상자: 입력에 포커스 · 기본값 선택", focused === true)) return;
    r.check("이름 바꾸기: 새 이름 입력", await io.typeInto(promptInput, S_RENAMED));
    await io.press("Enter");
    const renamed = await poll(async () => (await get()).statuses.find((s) => s.id === added.id), (v) => v?.name === S_RENAMED, 20);
    r.check("상태 이름 바꾸기 → statuses 이름(디스크)", renamed?.name === S_RENAMED, J(renamed));

    // 작업을 걸어 둔다 — 지울 때 Rust 가 remap 을 요구하는 경우(pm_apply_statuses)를 화면 경로로 잰다.
    const tagCard = inModal(`[data-gpv="pm-board-card"][data-pm-task-id="${K.tag}"]`);
    const colBody = await poll(() => io.rectOf(`${col}?.children[1]`, "nearest"), (v) => !!v, 20);
    const card = await io.rectNow(tagCard);
    if (r.check("보드: c-tag 카드 · 새 상태 열 동시에 보임", !!colBody && !!card)) {
      await io.drag(card, colBody);
      const moved = await poll(() => task(K.tag), (t) => t?.statusId === added.id, 20);
      r.check("보드 끌기 → c-tag 가 새 상태로(디스크)", moved?.statusId === added.id, moved?.statusId);
    }
    if (!r.check("새 상태 메뉴 다시 열기", await openStatusMenu())) return;
    if (!(await clickWhenReady(menuItem(STATUS_DELETE), "상태 메뉴 › 삭제"))) return;
    if (!(await clickWhenReady(dialogButton(CONFIRM_DELETE), "상태 삭제 확인 대화상자 [삭제]"))) return;
    const gone = await poll(get, (p) => !p.statuses.some((s) => s.id === added.id), 20);
    const tagT = gone?.tasks.find((t) => t.id === K.tag);
    const tagActs = await cdp.invoke("pm_get_task_activity", { projectId: C, taskId: K.tag });
    const lastTag = tagActs[tagActs.length - 1];
    r.check(
      "작업이 걸린 상태 삭제 → statuses 에서 빠지고 c-tag 는 같은 종류 첫 상태(active)로 · 이력 changed(status)",
      !!gone && !gone.statuses.some((s) => s.id === added.id) && tagT?.statusId === "active" &&
        lastTag?.kind === "changed" && lastTag.field === "status" && lastTag.from === S_RENAMED && lastTag.to === activeName,
      J({ status: tagT?.statusId, last: lastTag && [lastTag.kind, lastTag.field, lastTag.from, lastTag.to] }),
    );

    // ── 6. 뷰 탭: 이름 바꾸기 · 좌우 이동 · 삭제 · 목록 → 표 ──
    const [, CAL, GANTT, BOARD] = await viewOrder();
    const tab = (id) => inModal(`[data-gpv="pm-view-tab"][data-pm-view-id="${id}"]`);
    const selectedTabs = () =>
      cdp.eval(`[...(${MODAL})?.querySelectorAll('[data-gpv="pm-view-tab"]') ?? []].filter((b)=>b.className.includes("bg-selection")).map((b)=>b.dataset.pmViewId)`);
    const storedView = () => cdp.eval(`(()=>{ try { return JSON.parse(localStorage.getItem("gp:pm-views")||"{}")[${J(C)}] ?? null; } catch { return null; } })()`);
    const tabMenu = async (id) => {
      const at = await poll(() => io.rectOf(tab(id)), (v) => !!v, 15);
      if (!at) return false;
      await io.rightClick(at);
      return !!(await poll(menuOpen, (v) => v === true, 15));
    };
    if (!r.check("뷰 탭: 4개(목록 · 캘린더 · 간트 · 보드) · 고른 뷰 = 보드", !!BOARD && J(await selectedTabs()) === J([BOARD]), J(await viewOrder()))) return;

    if (!r.check("뷰 탭(간트) 우클릭 → 메뉴", await tabMenu(GANTT))) return;
    if (!(await clickWhenReady(menuItem(RENAME), "탭 메뉴 › 이름 바꾸기"))) return;
    const renameInput = inModal('[data-gpv="pm-view-rename-input"] input');
    await poll(() => cdp.eval(`!!(${renameInput})`), (v) => v === true, 15);
    const V_NAME = `e2e 고친 뷰 ${ts}`;
    r.check("탭 이름 입력(기존 이름을 덮음)", await io.typeInto(renameInput, V_NAME));
    await io.press("Enter");
    const vr = await poll(() => viewOf(GANTT), (v) => v?.name === V_NAME, 20);
    r.check("탭 이름 바꾸기 → view.name(디스크)", vr?.name === V_NAME, vr?.name);

    if (!r.check("뷰 탭(캘린더) 우클릭 → 메뉴", await tabMenu(CAL))) return;
    if (!(await clickWhenReady(`document.querySelector('[role="menu"] [data-gpv="pm-view-move-left"] button')`, "탭 메뉴 › 왼쪽으로 이동"))) return;
    const o1 = await poll(viewOrder, (v) => J(v) === J([CAL, LIST, GANTT, BOARD]), 20);
    r.check("왼쪽으로 이동 → views 순서 [캘린더, 목록, 간트, 보드](디스크)", J(o1) === J([CAL, LIST, GANTT, BOARD]), J(o1));
    r.check("이동해도 고른 뷰(보드)는 그대로", J(await selectedTabs()) === J([BOARD]) && (await storedView()) === BOARD, J({ tabs: await selectedTabs(), ls: await storedView() }));
    if (!r.check("맨 앞 탭(캘린더) 우클릭 → 메뉴", await tabMenu(CAL))) return;
    const leftDisabled = await cdp.eval(`document.querySelector('[role="menu"] [data-gpv="pm-view-move-left"] button')?.disabled ?? null`);
    r.check("맨 앞 탭: [왼쪽으로 이동] 비활성", leftDisabled === true, String(leftDisabled));
    await io.press("Escape");
    await poll(menuOpen, (v) => v === false, 15);
    if (!r.check("맨 끝 탭(보드) 우클릭 → 메뉴", await tabMenu(BOARD))) return;
    const rightDisabled = await cdp.eval(`document.querySelector('[role="menu"] [data-gpv="pm-view-move-right"] button')?.disabled ?? null`);
    r.check("맨 끝 탭: [오른쪽으로 이동] 비활성", rightDisabled === true, String(rightDisabled));
    if (!(await clickWhenReady(`document.querySelector('[role="menu"] [data-gpv="pm-view-move-left"] button')`, "맨 끝 탭 › 왼쪽으로 이동"))) return;
    const o2 = await poll(viewOrder, (v) => J(v) === J([CAL, LIST, BOARD, GANTT]), 20);
    r.check("보드를 왼쪽으로 → [캘린더, 목록, 보드, 간트](디스크) · 고른 뷰 그대로", J(o2) === J([CAL, LIST, BOARD, GANTT]) && J(await selectedTabs()) === J([BOARD]), J(o2));

    if (!r.check("뷰 탭(캘린더) 우클릭 → 메뉴(삭제)", await tabMenu(CAL))) return;
    if (!(await clickWhenReady(menuItem(VIEW_DELETE), "탭 메뉴 › 뷰 삭제"))) return;
    if (!(await clickWhenReady(dialogButton(CONFIRM_DELETE), "뷰 삭제 확인 대화상자 [삭제]"))) return;
    const o3 = await poll(viewOrder, (v) => J(v) === J([LIST, BOARD, GANTT]), 20);
    r.check("뷰 삭제 → views 에서 빠짐(디스크) · 고른 뷰 그대로", J(o3) === J([LIST, BOARD, GANTT]) && J(await selectedTabs()) === J([BOARD]), J(o3));

    const l0 = await viewOf(LIST);
    r.check("목록 뷰: Rust 기본 config.columns 3개(마감 · 우선순위 · 상태)", l0?.config.columns.length === 3, J(l0?.config.columns));
    if (!r.check("뷰 탭(목록) 우클릭 → 메뉴(종류)", await tabMenu(LIST))) return;
    if (!(await clickWhenReady(menuItem(TO_TABLE), "탭 메뉴 › 표 뷰로 바꾸기"))) return;
    const l1 = await poll(() => viewOf(LIST), (v) => v?.kind === "table", 20);
    r.check("목록 → 표: kind=table · config.columns 비움(= 전부 보임)", l1?.kind === "table" && l1.config.columns.length === 0, J(l1 && { kind: l1.kind, columns: l1.config.columns }));
    const lt = await io.rectOf(tab(LIST));
    if (lt) await io.click(lt);
    const GRID = inModal('[data-gpv="pm-table"]');
    const ths = () => cdp.eval(`[...(${GRID})?.querySelectorAll("thead th") ?? []].map((th)=>th.dataset.pmField)`);
    const h12 = await poll(ths, (v) => v?.length === 12, 20);
    r.check("표로 바꾼 뷰: 열 머리 12개가 다 보인다", h12?.length === 12, J(h12));
    if (h12?.length !== 12) return;

    // ── 8. 표 열: 숨김/다시 켜기 · 폭 끌기(놓을 때 한 번 저장) · 폭 초기화 ──
    const colMenu = async () => {
      if (!(await clickWhenReady(inModal('[data-gpv="pm-table-columns"]'), "툴바 [열] 버튼"))) return false;
      return !!(await poll(menuOpen, (v) => v === true, 15));
    };
    const colItem = (f) => `document.querySelector('[role="menu"] [data-pm-field="${f}"] button')`;
    if (!r.check("[열] 메뉴 열림", await colMenu())) return;
    if (!(await clickWhenReady(colItem("tags"), "[열] 메뉴 › 태그"))) return;
    const hNoTags = await poll(ths, (v) => v?.length === 11 && !v.includes("tags"), 20);
    const cNoTags = await poll(() => viewOf(LIST), (v) => v?.config.columns.length === 7, 20);
    r.check(
      "열 끄기(태그) → th 사라짐 · config.columns 7개에 태그 없음(디스크)",
      hNoTags?.length === 11 && !hNoTags.includes("tags") && cNoTags?.config.columns.length === 7 && !cNoTags.config.columns.some((c) => c.field === "tags"),
      J({ th: hNoTags, cols: cNoTags?.config.columns.map((c) => c.field) }),
    );
    if (!(await clickWhenReady(colItem("tags"), "[열] 메뉴가 열린 채 › 태그 다시"))) return;
    const hTags = await poll(ths, (v) => v?.includes("tags"), 20);
    const cTags = await poll(() => viewOf(LIST), (v) => v?.config.columns.some((c) => c.field === "tags"), 20);
    r.check("열 다시 켜기 → th 돌아옴 · config.columns 에 태그(디스크)", !!hTags?.includes("tags") && !!cTags, J(hTags));
    await io.press("Escape");
    if (!r.check("[열] 메뉴 Esc: 메뉴만 닫힘", !!(await poll(() => cdp.eval(`!document.querySelector('[role="menu"]') && !!${MODAL}`), (v) => v === true, 15)))) return;

    const tableSrc = readFileSync(new URL("../../../src/components/pm/PmTableView.tsx", import.meta.url), "utf8");
    const dueDefault = Number(/PM_TABLE_WIDTH[^=]*=\s*\{[^}]*\bdueDate:\s*(\d+)/.exec(tableSrc)?.[1]);
    const handle = inModal('[data-gpv="pm-table-col-resize"][data-pm-field="dueDate"]');
    const hd = await poll(() => io.rectOf(handle, "nearest"), (v) => !!v, 15);
    if (r.check("표: 마감일 열 폭 손잡이 · 기본 폭(PmTableView.tsx)", !!hd && Number.isFinite(dueDefault), J({ dueDefault }))) {
      const revW = (await get()).rev;
      await io.drag({ x: hd.x, y: hd.y }, { x: hd.x + 60, y: hd.y });
      const w1 = await poll(() => viewOf(LIST), (v) => v?.config.columns.find((c) => c.field === "dueDate")?.width === dueDefault + 60, 20);
      await sleep(500);
      const revW2 = (await get()).rev;
      const thW = await cdp.eval(`(${GRID})?.querySelector('th[data-pm-field="dueDate"]')?.getBoundingClientRect().width ?? null`);
      r.check(
        `열 폭 끌기(+60px) → dueDate width ${dueDefault + 60} 저장 · 저장은 놓을 때 한 번(rev+1) · 화면 폭도 그만큼`,
        w1?.config.columns.find((c) => c.field === "dueDate")?.width === dueDefault + 60 && revW2 === revW + 1 && Math.abs(thW - (dueDefault + 60)) <= 2,
        J({ width: w1?.config.columns.find((c) => c.field === "dueDate")?.width, rev: [revW, revW2], thW }),
      );
      if (!r.check("[열] 메뉴 열림(폭 초기화)", await colMenu())) return;
      if (!(await clickWhenReady(`document.querySelector('[role="menu"] [data-gpv="pm-table-columns-reset"] button')`, "[열] 메뉴 › 폭 초기화"))) return;
      const w2 = await poll(() => viewOf(LIST), (v) => v?.config.columns.every((c) => c.width === null), 20);
      r.check("폭 초기화 → 모든 열 width null(디스크)", !!w2, J(w2?.config.columns));
      await poll(menuOpen, (v) => v === false, 10);
    }

    // 활성 셀은 열 이름으로 기억한다 — 왼쪽 열(상태)을 꺼도 태그 칸에 남고, Enter 가 이름표 메뉴를 연다.
    const activeDesc = `(()=>{ const g=${GRID}; const id=g?.getAttribute("aria-activedescendant"); const c=id && document.getElementById(id);
        return c ? {field:c.dataset.pmField, task:c.closest("tr")?.dataset.pmTaskId} : null; })()`;
    const tagCell = inModal(`[data-gpv="pm-table-row"][data-pm-task-id="${K.tag}"] [data-gpv="pm-table-cell"][data-pm-field="tags"]`);
    const tc = await poll(() => io.rectOf(tagCell, "nearest"), (v) => !!v, 15);
    if (!r.check("표: c-tag 줄의 태그 칸 보임", !!tc)) return;
    // 칸 안 버튼(이름표 메뉴)이 아니라 칸 여백(px-1.5)을 누른다 — 활성만 옮긴다.
    const pad = { x: tc.l + 2, y: tc.y };
    const padHit = await cdp.eval(`document.elementFromPoint(${pad.x},${pad.y})?.closest("button") ? "button" : document.elementFromPoint(${pad.x},${pad.y})?.dataset.pmField ?? null`);
    if (!r.check("표: 태그 칸 여백이 버튼이 아닌 칸", padHit === "tags", String(padHit))) return;
    await io.click(pad);
    const a1 = await poll(() => cdp.eval(activeDesc), (v) => v?.task === K.tag && v?.field === "tags", 15);
    r.check("표: 태그 칸 클릭 → 활성 셀 = 태그", a1?.task === K.tag && a1?.field === "tags", J(a1));
    if (!r.check("[열] 메뉴 열림(상태 끄기)", await colMenu())) return;
    if (!(await clickWhenReady(colItem("status"), "[열] 메뉴 › 상태"))) return;
    await poll(ths, (v) => v && !v.includes("status"), 20);
    await io.press("Escape");
    if (!r.check("[열] 메뉴 Esc 닫힘", !!(await poll(() => cdp.eval(`!document.querySelector('[role="menu"]') && !!${MODAL}`), (v) => v === true, 15)))) return;
    const a2 = await cdp.eval(activeDesc);
    r.check("상태 열을 꺼도 활성 셀은 태그에 남는다(번호로 밀리지 않음)", a2?.task === K.tag && a2?.field === "tags", J(a2));
    // 표에 포커스만 준다 — "#" 머리는 버튼이 없어 활성 셀을 바꾸지 않는다.
    const idxTh = await io.rectNow(`(${GRID})?.querySelector('th[data-pm-field="index"]')`);
    if (idxTh) await io.click(idxTh);
    const gridFocused = await poll(() => cdp.eval(`document.activeElement === (${GRID})`), (v) => v === true, 10);
    if (!r.check("표에 포커스(# 머리 클릭)", gridFocused === true, J(await cdp.eval(`document.activeElement?.tagName`)))) return;
    await io.press("Enter");
    const labelRow = `document.querySelector('[role="menu"] [data-pm-label-id="${TAG_A}"]')`;
    const lm = await poll(() => cdp.eval(`!!(${labelRow})`), (v) => v === true, 15);
    if (!r.check("Enter → 활성 칸(태그)의 이름표 메뉴가 열린다", lm === true)) return;

    // ── 7. 이름표 색 바꾸기 · Esc 층 ──
    if (!(await clickWhenReady(`(${labelRow})?.querySelector("button[aria-expanded]")`, "이름표 줄의 [색] 버튼"))) return;
    const swatch = `document.querySelector('[data-gpv="pm-label-color"][data-pm-color="${NEW_COLOR}"]')`;
    if (!(await clickWhenReady(swatch, `색 줄 › ${NEW_COLOR}`))) return;
    const pressed = await poll(() => cdp.eval(`(${swatch})?.getAttribute("aria-pressed")`), (v) => v === "true", 20);
    const tagsNow = (await get()).tags;
    r.check(
      "이름표 색 → tags 의 color 가 바뀜(디스크) · 다른 이름표는 그대로 · 고른 색이 눌림 표시",
      pressed === "true" && tagsNow.find((t) => t.id === TAG_A)?.color === NEW_COLOR && tagsNow.find((t) => t.id === TAG_B)?.color === "#57965c",
      J({ pressed, tags: tagsNow.map((t) => [t.id, t.color]) }),
    );
    await io.press("Escape");
    r.check(
      "이름표 메뉴 Esc 1회: 색 줄만 접힌다(메뉴는 남음)",
      !!(await poll(() => cdp.eval(`!document.querySelector('[data-gpv="pm-label-color"]') && !!(${labelRow})`), (v) => v === true, 15)),
    );
    await io.press("Escape");
    r.check(
      "이름표 메뉴 Esc 2회: 메뉴가 닫히고 모달은 남는다",
      !!(await poll(() => cdp.eval(`!document.querySelector('[role="menu"]') && !!${MODAL}`), (v) => v === true, 15)),
    );

    r.check("B2 끝: Esc 로 모달 닫힘", await closeModal(cdp, io));
  } catch (e) {
    r.check("B2. 툴바 · 끝 끌기 · 상태 · 뷰 탭 · 표 열 (예외)", false, e.message);
  } finally {
    await closeModal(cdp, io).catch(() => {});
    const ui = (await cdp.try("pm_list_projects", {})).r?.find((p) => p.name === UI2);
    for (const id of [C, ui?.id]) if (id) await cdp.try("pm_delete_project", { projectId: id });
    await restoreLs(cdp, savedLs).catch(() => {});
    // dev 에서만 있는 훅 — prod 는 다음 블록이 자기 프로젝트를 처음 읽기 전에 만들므로 낡은 목록에 기대지 않는다.
    await cdp.eval(`window.__gpv?.queryClient?.invalidateQueries({ queryKey: ["pm"] })`).catch(() => {});
  }
}

// ─────────────────────────────── B3. 툴바 [전체 펼치기 · 접기] · 펼침 기억 ───────────────────────────────

async function expandAllBlock({ cdp, r }) {
  const io = input(cdp);
  const ts = Date.now();
  const E = `${PREFIX}x-${ts}`;
  const UI3 = `${PREFIX}ui3-${ts}`;
  const savedLs = await saveLs(cdp);
  const BTN = inModal('[data-gpv="pm-expand-all"]');
  const ROWS = inModal('[data-gpv="pm-rows"]');
  const rowIds = () => cdp.eval(`[...(${ROWS})?.querySelectorAll('[data-gpv="pm-task-row"]') ?? []].map((e)=>e.dataset.pmTaskId)`);
  const stored = () => cdp.eval(`JSON.parse(localStorage.getItem("gp:pm-expanded-tasks") || "[]")`);
  const clickBtn = async () => {
    const at = await poll(() => io.rectOf(BTN), (v) => !!v, 15);
    if (at) await io.click(at);
    return !!at;
  };
  try {
    // 화면이 E 를 처음 읽기 전에 IPC 로 — 부모 둘 · 각자 하위 작업 하나.
    await cdp.invoke("pm_create_project", { projectId: E, name: E, copyFrom: null });
    for (const [id, parentId] of [["x-p1", null], ["x-c1", "x-p1"], ["x-p2", null], ["x-c2", "x-p2"]])
      await cdp.invoke("pm_create_task", { projectId: E, draft: { id, title: id, parentId, statusId: null } });
    if (!r.check("B3: 모달 열림", await openModal(cdp, io))) return;
    if (!(await cdp.eval(`!!${inModal('[data-gpv="pm-sidebar"]')}`))) {
      const ex = await io.rectOf(inModal('[data-gpv="pm-sidebar-expand"]'));
      if (ex) await io.click(ex);
    }
    // 목록을 다시 읽히려고 UI 로 빈 프로젝트를 하나 만든다(B2 와 같은 길).
    const npInput = inModal('[data-gpv="pm-sidebar"] input');
    let typed = false;
    for (let n = 0; n < 3 && !typed; n++) {
      if (!(await cdp.eval(`!!(${npInput})`))) {
        const np = await poll(() => io.rectOf(inModal('[data-gpv="pm-new-project"]')), (v) => !!v, 15);
        if (np) await io.click(np);
        await poll(() => cdp.eval(`!!(${npInput})`), (v) => v === true, 15);
      }
      typed = await io.typeInto(npInput, UI3);
    }
    if (!r.check("B3: 새 프로젝트 이름 입력", typed)) return;
    await io.press("Enter");
    const eAt = await poll(() => io.rectOf(inModal(`[data-gpv="pm-project-item"][data-pm-project-id="${E}"]`)), (v) => !!v, 25);
    if (!r.check("B3: 사이드바에 E 보임", !!eAt)) return;
    await io.click(eAt);

    const r0 = await poll(rowIds, (v) => J(v) === J(["x-p1", "x-p2"]), 25);
    r.check("B3: 처음엔 하위 작업이 접혀 부모 두 줄만", J(r0) === J(["x-p1", "x-p2"]), J(r0));
    const label0 = await cdp.eval(`${BTN}?.textContent.trim() ?? null`);
    r.check("B3: 툴바 버튼이 [전체 펼치기]", ["전체 펼치기", "Expand all"].includes(label0), J(label0));

    if (!r.check("B3: [전체 펼치기] 누름", await clickBtn())) return;
    const r1 = await poll(rowIds, (v) => v?.length === 4, 20);
    r.check("B3: 전체 펼치기 → 하위 작업까지 네 줄", J(r1) === J(["x-p1", "x-c1", "x-p2", "x-c2"]), J(r1));
    const label1 = await poll(() => cdp.eval(`${BTN}?.textContent.trim() ?? null`), (v) => ["전체 접기", "Collapse all"].includes(v), 15);
    r.check("B3: 다 펼치면 버튼이 [전체 접기]", ["전체 접기", "Collapse all"].includes(label1), J(label1));
    const s1 = await stored();
    r.check("B3: 펼침이 localStorage(gp:pm-expanded-tasks)에 남는다", s1.includes("x-p1") && s1.includes("x-p2"), J(s1));

    // 하나만 접으면 "다 펼쳐짐"이 아니다 — 버튼이 다시 [전체 펼치기]
    const tog = await io.rectOf(`${ROWS}?.querySelector('[data-pm-task-id="x-p1"] [aria-expanded]')`);
    if (r.check("B3: 부모 행의 펼침 단추", !!tog)) {
      await io.click(tog);
      const r2 = await poll(rowIds, (v) => v?.length === 3, 20);
      r.check("B3: 하나 접기 → 세 줄", J(r2) === J(["x-p1", "x-p2", "x-c2"]), J(r2));
      const label2 = await poll(() => cdp.eval(`${BTN}?.textContent.trim() ?? null`), (v) => ["전체 펼치기", "Expand all"].includes(v), 15);
      r.check("B3: 하나라도 접혀 있으면 버튼이 [전체 펼치기]", ["전체 펼치기", "Expand all"].includes(label2), J(label2));
      await clickBtn();
      await poll(rowIds, (v) => v?.length === 4, 20);
    }

    if (!r.check("B3: [전체 접기] 누름", await clickBtn())) return;
    const r3 = await poll(rowIds, (v) => v?.length === 2, 20);
    r.check("B3: 전체 접기 → 부모 두 줄", J(r3) === J(["x-p1", "x-p2"]), J(r3));
    const s3 = await stored();
    r.check("B3: 접힘도 localStorage 에 반영(두 부모가 빠짐)", !s3.includes("x-p1") && !s3.includes("x-p2"), J(s3));

    // 목록 행의 시작일 칸 — 마감일 칸 옆. 달력에서 고른 것처럼 값을 넣으면 그 자리에서 저장된다(PmDateField onChange → blur).
    const START = ["시작일", "Start date"];
    const startBtn = `[...(${ROWS})?.querySelectorAll('[data-pm-task-id="x-p1"] button') ?? []].find((b)=>${J(START)}.includes(b.getAttribute("aria-label")))`;
    const sAt = await io.rectOf(startBtn);
    if (r.check("B3: 목록 행에 시작일 칸이 있다", !!sAt)) {
      await io.click(sAt);
      const startInput = `(${ROWS})?.querySelector('[data-pm-task-id="x-p1"] input[type="date"]')`;
      const set = await poll(
        () =>
          cdp.eval(`(()=>{ const el=${startInput}; if(!el) return false;
            Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,'value').set.call(el,"2026-12-01");
            el.dispatchEvent(new Event('input',{bubbles:true})); return true; })()`),
        (v) => v === true,
        15,
      );
      const saved = await poll(
        async () => (await cdp.invoke("pm_get_project", { projectId: E })).tasks.find((t) => t.id === "x-p1")?.startDate ?? null,
        (v) => v === "2026-12-01",
        20,
      );
      r.check("B3: 시작일 칸에서 고른 날짜가 저장된다", set === true && saved === "2026-12-01", J({ set, saved }));
    }
  } catch (e) {
    r.check("B3. 전체 펼치기 · 접기 (예외)", false, e.message);
  } finally {
    await closeModal(cdp, io).catch(() => {});
    const ui = (await cdp.try("pm_list_projects", {})).r?.find((p) => p.name === UI3);
    for (const id of [E, ui?.id]) if (id) await cdp.try("pm_delete_project", { projectId: id });
    await restoreLs(cdp, savedLs).catch(() => {});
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

async function windowBlock({ cdp, r, port, prod }) {
  const io = input(cdp);
  const ts = Date.now();
  const W = `${PREFIX}win-${ts}`;
  const BOARD = "e2e-win-board";
  const savedLs = await saveLs(cdp);
  let label = null;
  let docId = null;
  let wcdp = null;
  try {
    const wp = await cdp.invoke("pm_create_project", { projectId: W, name: W, copyFrom: null });
    // 창이 처음 읽기 전에 뷰를 하나 더 둔다 — 그 창에서 탭을 눌러 고르는 데 쓴다.
    await cdp.invoke("pm_save_view", { projectId: W, view: { ...wp.views[0], id: BOARD, name: "e2e 창 보드", kind: "board" } });
    // 새 창의 pm 스토어는 gp:pm-last 로 시작한다 — 같은 출처라 localStorage 를 메인 창과 나눈다.
    await cdp.eval(`localStorage.setItem("gp:pm-last", ${J(W)})`);
    if (!r.check("별도 창: 모달 열림", await openModal(cdp, io))) return;
    // prod 번들에는 docWindowsBefore 가 쓰는 Tauri API 모듈 경로가 없다 — 그 경우 keys(localStorage)만 쓸모 있다.
    const before = await docWindowsBefore(cdp);
    const at = await io.rectOf(inModal('[data-gpv="pm-open-window"]'));
    if (!r.check("모달 [새 창으로] 버튼(data-gpv=pm-open-window)", !!at)) return;
    await io.click(at);
    r.check("[새 창으로] → 모달은 닫힌다", !!(await poll(() => cdp.eval(`!${MODAL}`), (v) => v === true, 15)));
    if (prod) {
      const found = await connectDocWindowProd({ port });
      label = found?.label ?? null;
      wcdp = found?.cdp ?? null;
      const keys = (await docWindowsBefore(cdp)).keys.filter((k) => !before.keys.includes(k));
      docId = keys.length === 1 ? keys[0] : null;
      if (!r.check("(prod) pm 창이 떴고 CDP 로 붙는다(doc-pm 또는 풀 창)", !!wcdp, label || "미발견")) return;
    } else {
      const opened = await newDocWindow(cdp, before);
      label = opened?.label ?? null;
      docId = opened?.docId ?? null;
      if (!r.check("pm 창이 떴다(doc-pm 또는 풀 창)", !!label, label || "미발견")) return;
      wcdp = await connectLabel(label, { port }).catch((e) => {
        r.check("pm 창 CDP 연결", false, e.message);
        return null;
      });
      if (!wcdp) return;
    }
    const WS = `document.querySelector('[data-gpv="pm-workspace"]')`;
    const head = await poll(() => wcdp.eval(headerTextExpr(WS)), (v) => typeof v === "string" && v.includes(W), 30, 300);
    r.check("pm 창이 같은 프로젝트(gp:pm-last)를 보인다", typeof head === "string" && head.includes(W), head?.slice(0, 120));

    // 그 창에서 뷰 탭을 누르면 그 뷰가 그려진다 — 창마다 따로 도는 pm 스토어 · 쿼리가 메인 창 없이도 움직이는지.
    const wio = input(wcdp);
    const tab = await poll(() => wio.rectOf(`${WS}?.querySelector('[data-gpv="pm-view-tab"][data-pm-view-id="${BOARD}"]')`), (v) => !!v, 20);
    if (r.check("pm 창: 두 번째 뷰(보드) 탭 보임", !!tab)) {
      await wio.click(tab);
      const drawn = await poll(() => wcdp.eval(`!!${WS}?.querySelector('[data-gpv="pm-board"]') && !${WS}?.querySelector('[data-gpv="pm-rows"]')`), (v) => v === true, 25);
      r.check("pm 창: 보드 탭 클릭 → 보드 뷰가 그려진다(목록은 사라짐)", drawn === true);
    }
  } catch (e) {
    r.check("D. 별도 창 (예외)", false, e.message);
  } finally {
    if (wcdp) wcdp.close();
    if (label) {
      // 창 플러그인 커맨드로 닫는다 — prod 번들에는 /node_modules 의 Tauri API 모듈이 없다(61 과 같은 길).
      const closed = await cdp.try("plugin:window|close", { label }, { timeoutMs: 5000 });
      if (!closed.ok) console.log(`  (76) pm 창(${label}) 닫기 실패: ${closed.code} ${closed.message}`);
      await forgetDocTarget(cdp, docId);
    }
    await closeModal(cdp, io).catch(() => {});
    await cdp.try("pm_delete_project", { projectId: W });
    await restoreLs(cdp, savedLs).catch(() => {});
  }
}
