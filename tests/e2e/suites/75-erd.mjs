// ERD (DOCS/erd-design.md) — ① 저장 IPC 왕복(프로젝트·테이블·컬럼·관계 · 삭제 연쇄 · 새 버전 · 비교 · 경로 탈출 거절)
// ② SQLite 스키마 읽기(테이블·PK·FK) → "ERD 보기" 동선(스키마 → 자동 배치 → 저장 → 편집기) · 같은 DB 는 재사용
// ③ 편집기 DOM: 테이블 노드·관계선이 그려지고, 상단 "+ 테이블" 두 번이 같은 자리에 겹치지 않는다(2026-11-27 실측 결함)
// ④ 썸네일 "화면 캡처"(html-to-image) — 캔버스를 data URL 로 굽는다. PNG 내보내기와 같은 캡처 함수다.
//
// 두 모드로 돈다:
//   dev 모드 — 화면 구동은 앱이 쓰는 그 스토어(`window.__gpv.erd`)를 부른다. 기능 모음 [ERD] 버튼·DB 사이드바 우클릭은 그
//     스토어 함수를 부르는 한 줄짜리 배선이다. `import("/src/stores/erd.ts")` 로 끌어오면 안 된다 — 공유 vite 가 HMR 을
//     내보낸 뒤면 앱은 `erd.ts?t=…` 를 써서 맨 URL 은 다른 사본이 된다(host "none" → 편집기 대신 ERD 창이 열려 4개가 빨갰다).
//   prod 모드(`node tests/e2e/shard.mjs prod`) — 훅도 vite 모듈도 없다. 단축키·클릭만으로 모아보기 → 기능 모음 [ERD] → 새 ERD →
//     편집기까지 간다. 재는 것은 "릴리스 번들 + CSP 아래에서 React Flow 가 그려지고 html-to-image 캡처가 되는가"다
//     (dev 창은 CSP 가 없어 원리상 못 본다 — tests/e2e/shard.mjs 머리 주석).

import { join } from "node:path";

export const name = "ERD (저장 IPC · SQLite 스키마 → ERD 보기 · 편집기 DOM · 썸네일 캡처 — prod 모드 포함)";

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const J = (v) => JSON.stringify(v)?.slice(0, 200);
const CONN_ID = "gpv-e2e-erd-sqlite";
const PROD_NAME = "e2e-prod-erd";

export async function run({ cdp, report: r, fix }) {
  const prod = !(await cdp.eval("!!window.__gpv?.ui").catch(() => false));
  if (prod) {
    const origin = await cdp.eval("location.origin").catch(() => null);
    if (!r.check("(prod) 훅 없는 창의 origin 이 http://tauri.localhost 다", origin === "http://tauri.localhost", `origin=${origin}`)) return;
  }
  const created = [];
  const has = (expr) => cdp.eval(`!!(${expr})`).catch(() => false);
  const waitFor = async (expr, tries = 30, ms = 500) => {
    for (let i = 0; i < tries; i++) {
      if (await has(expr)) return true;
      await sleep(ms);
    }
    return false;
  };
  const clickEl = (expr) => cdp.eval(`(()=>{ const b = ${expr}; if (!b) return false; b.click(); return true; })()`).catch(() => false);
  const PLUS = `[...document.querySelectorAll("button")].find((b) => (b.title || "").startsWith("새 터미널 · 새 브라우저"))`;
  // 모아보기 토글 단축키(mod+Shift+A) — prod 엔 스토어 훅이 없다. CDP modifiers: Ctrl=2 · Shift=8
  const toggleAggregate = async () => {
    for (const type of ["rawKeyDown", "keyUp"]) {
      await cdp._send("Input.dispatchKeyEvent", { type, key: "A", code: "KeyA", windowsVirtualKeyCode: 65, modifiers: 10 });
    }
  };
  const drop = async () => {
    for (const p of await cdp.invoke("erd_projects_list", {}).catch(() => [])) {
      if (created.includes(p.id) || p.source?.connectionId === CONN_ID || p.name === PROD_NAME) await cdp.try("erd_project_delete", { projectId: p.id });
    }
    await cdp.try("db_disconnect", { id: CONN_ID });
    await cdp.try("db_delete_connection", { id: CONN_ID });
  };

  try {
    // ── ① 저장 IPC ──
    const proj = await cdp.invoke("erd_project_create", { input: { name: "e2e-erd" } });
    created.push(proj.id);
    const parent = await cdp.invoke("erd_table_create", { projectId: proj.id, input: { name: "parent", posX: 10, posY: 20 } });
    const child = await cdp.invoke("erd_table_create", { projectId: proj.id, input: { name: "child", posX: 300, posY: 20 } });
    const pk = await cdp.invoke("erd_column_create", { projectId: proj.id, tableId: parent.id, input: { name: "id", type: "INT", isPrimaryKey: true, isNullable: false } });
    const fk = await cdp.invoke("erd_column_create", { projectId: proj.id, tableId: child.id, input: { name: "parent_id", type: "INT" } });
    const second = await cdp.invoke("erd_column_create", { projectId: proj.id, tableId: child.id, input: { name: "memo", type: "TEXT" } });
    await cdp.invoke("erd_relation_create", { projectId: proj.id, input: { fromTableId: child.id, fromColumnId: fk.id, toTableId: parent.id, toColumnId: pk.id } });
    const full = await cdp.invoke("erd_project_get", { projectId: proj.id });
    r.check(
      "저장 왕복: 테이블 2 · 컬럼 3 · 관계 1 · 위치 유지",
      full.tables.length === 2 && full.tables.flatMap((t) => t.columns).length === 3 && full.relations.length === 1 && full.tables.find((t) => t.name === "child")?.posX === 300,
      J(full.tables.map((t) => [t.name, t.posX, t.columns.length])),
    );
    r.check("컬럼 sortOrder 기본값: 그 테이블 맨 끝", second.sortOrder > fk.sortOrder, `${fk.sortOrder} → ${second.sortOrder}`);

    const ver = await cdp.invoke("erd_project_new_version", { projectId: proj.id, input: { version: "2" } });
    created.push(ver.id);
    const verFull = await cdp.invoke("erd_project_get", { projectId: ver.id });
    r.check(
      "새 버전: 깊은 복사 + 원본 연결 + id 재발급",
      ver.baseProjectId === proj.id && verFull.tables.length === 2 && verFull.relations.length === 1 && !verFull.tables.some((t) => t.id === parent.id),
      J({ base: ver.baseProjectId, tables: verFull.tables.length }),
    );

    // 컬럼을 지우면 거기 물린 관계도 같이 — 그 뒤 비교에 그대로 드러난다.
    const verFk = verFull.tables.find((t) => t.name === "child").columns.find((c) => c.name === "parent_id");
    await cdp.invoke("erd_column_delete", { projectId: ver.id, columnId: verFk.id });
    const afterDel = await cdp.invoke("erd_project_get", { projectId: ver.id });
    r.check("컬럼 삭제: 물린 관계도 삭제", afterDel.relations.length === 0, `${afterDel.relations.length}`);
    const cmp = await cdp.invoke("erd_project_compare", { baseId: proj.id, targetId: ver.id });
    const childDiff = cmp.tables.find((t) => t.name === "child");
    r.check(
      "버전 비교: 바뀐 테이블과 지워진 컬럼이 나온다",
      childDiff?.status === "modified" && childDiff.columns.some((c) => c.name === "parent_id" && c.status === "removed"),
      J(cmp.tables.map((t) => [t.name, t.status])),
    );

    const escape = await cdp.try("erd_project_get", { projectId: "../../settings" });
    r.check("프로젝트 id 가 경로를 벗어나면 거절", !escape.ok, escape.ok ? "열렸다" : escape.code || escape.message?.slice(0, 60));

    // ── ② SQLite 스키마 읽기 ──
    const dbFile = join(fix.repo, "e2e-erd.db"); // 픽스처 정리 시 함께 삭제됨
    await cdp.invoke("db_save_connection", {
      payload: { connection: { id: CONN_ID, name: "e2e-erd", engine: "sqlite", host: "", port: 0, database: dbFile, username: "", options: null, readOnly: false, color: null }, password: null },
    });
    const sc = await cdp.try("db_connect", { id: CONN_ID }, { timeoutMs: 12000 });
    r.check("sqlite: db_connect", sc.ok, sc.code || sc.message?.slice(0, 60) || "");
    if (!sc.ok) return;
    const Q = (query) => cdp.invoke("db_query", { id: CONN_ID, database: "main", query, limit: 10 }, { timeoutMs: 12000 });
    await Q("CREATE TABLE customers(id INTEGER PRIMARY KEY, name TEXT NOT NULL)");
    await Q("CREATE TABLE orders(id INTEGER PRIMARY KEY, customer_id INTEGER NOT NULL REFERENCES customers(id), total REAL)");
    await Q("CREATE TABLE order_items(id INTEGER PRIMARY KEY, order_id INTEGER NOT NULL REFERENCES orders(id), qty INTEGER DEFAULT 1)");
    const schema = await cdp.invoke("erd_db_schema_read", { connectionId: CONN_ID, database: "main" }, { timeoutMs: 30000 });
    const orders = schema.tables.find((t) => t.name === "orders");
    r.check(
      "erd_db_schema_read: 테이블 3 · PK · FK",
      schema.tables.length === 3 && orders?.primaryKey?.[0] === "id" && orders.foreignKeys?.[0]?.refTable === "customers" && orders.foreignKeys[0].columns[0] === "customer_id",
      J(schema.tables.map((t) => [t.name, t.primaryKey, t.foreignKeys.map((f) => f.refTable)])),
    );

    // ── 편집기 열기 ──
    let editorId = null; // 지금 편집기에 열린 프로젝트
    if (prod) {
      // 클릭·단축키만으로: 모아보기 → 기능 모음 [전체 도구] → ERD → 새 ERD → 편집기(ERD 는 2026-12-15 에 "+" 메뉴에서 기능 모음으로 옮겼다)
      if (!(await has(PLUS))) await toggleAggregate();
      const aggregateShown = await waitFor(PLUS, 16);
      const shown = (gpv) => `[...document.querySelectorAll('[data-gpv="${gpv}"]')].find((b) => b.offsetParent !== null)`;
      if (!(await has(shown("erd-tool-button")))) await clickEl(shown("titlebar-launcher"));
      const erdTool = await waitFor(shown("erd-tool-button"), 12);
      await clickEl(shown("erd-tool-button"));
      const NEW_BTN = `[...document.querySelectorAll("button")].find((b) => b.innerText.trim() === "새 ERD")`;
      const listShown = await waitFor(NEW_BTN);
      r.check("(prod) 모아보기 단축키 → 기능 모음 [ERD] → ERD 목록 화면", aggregateShown && erdTool && listShown, J({ aggregateShown, erdTool, listShown }));
      if (!listShown) return;
      await clickEl(NEW_BTN);
      const INPUT = `document.querySelector('input[placeholder="예: 주문 관리 시스템 ERD"]')`;
      await waitFor(INPUT, 12);
      await cdp.eval(
        `(()=>{ const i = ${INPUT}; Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set.call(i, ${JSON.stringify(PROD_NAME)}); i.dispatchEvent(new Event("input", { bubbles: true })); })()`,
      );
      await sleep(200);
      await clickEl(`[...document.querySelectorAll("div.fixed button")].find((b) => b.innerText.trim() === "만들기")`);
      const editorShown = await waitFor(`document.querySelector(".erdEditor__topBack")`);
      editorId = (await cdp.invoke("erd_projects_list", {})).find((p) => p.name === PROD_NAME)?.id ?? null;
      r.check("(prod) 새 ERD 폼 → 저장 → 편집기", editorShown && !!editorId, J({ editorShown, editorId }));
      if (!editorId) return;
    } else {
      const hasStore = await cdp.eval(`typeof window.__gpv.erd?.getState`);
      if (!r.check("앱의 ERD 스토어가 dev 훅에 있다", hasStore === "function", String(hasStore))) return;
      const openFromDb = (mode) =>
        cdp.eval(
          `(async()=>{ try { await window.__gpv.erd.getState().openFromDb({ id: ${JSON.stringify(CONN_ID)}, name: "e2e-erd" }, "main", ${JSON.stringify(mode)}); return "ok"; } catch (e) { return "ERR " + (e?.message || e); } })()`,
          { timeoutMs: 60000 },
        );
      const fromDb = async () => (await cdp.invoke("erd_projects_list", {})).filter((p) => p.source?.connectionId === CONN_ID);

      await cdp.eval(`window.__gpv.ui.getState().setAggregateOpen(true)`);
      await sleep(800);
      const opened = await openFromDb("view");
      let made = [];
      for (let i = 0; i < 20 && made.length === 0; i++) {
        await sleep(500);
        made = await fromDb();
      }
      const madeFull = made[0] ? await cdp.invoke("erd_project_get", { projectId: made[0].id }) : null;
      const spots = new Set((madeFull?.tables || []).map((t) => `${Math.round(t.posX)},${Math.round(t.posY)}`));
      r.check(
        "ERD 보기: DB 스키마로 프로젝트가 만들어진다(테이블 3 · 관계 2 · 출처 기록 · 자동 배치로 서로 다른 자리)",
        opened === "ok" && madeFull?.tables.length === 3 && madeFull.relations.length === 2 && madeFull.source?.database === "main" && spots.size === 3,
        J({ opened, tables: madeFull?.tables.length, relations: madeFull?.relations.length, spots: [...spots] }),
      );
      // 관계 방향: FROM = 자식(FK 를 가진 쪽)
      const rel = madeFull?.relations.find((x) => madeFull.tables.find((t) => t.id === x.fromTableId)?.name === "orders");
      r.check("ERD 보기: 관계의 FROM 이 FK 를 가진 테이블", madeFull?.tables.find((t) => t.id === rel?.toTableId)?.name === "customers", J(rel));

      let dom = null;
      for (let i = 0; i < 24; i++) {
        await sleep(500);
        dom = await cdp.eval(`({ nodes: document.querySelectorAll(".react-flow__node").length, edges: document.querySelectorAll(".react-flow__edge").length, top: !!document.querySelector(".erdEditor__topBack") })`);
        if (dom.top && dom.edges >= 2) break;
      }
      r.check("편집기: 테이블 노드와 관계선이 그려진다", dom?.top && dom.nodes >= 3 && dom.edges === 2, J(dom));

      await openFromDb("view");
      await sleep(1500);
      r.check("ERD 보기 두 번째: 같은 DB 의 ERD 를 다시 쓴다(새로 만들지 않음)", (await fromDb()).length === 1, `${(await fromDb()).length}개`);
      editorId = made[0]?.id ?? null;
      if (!editorId) return;
    }

    // ── ③ "+ 테이블" 두 번 — 위치 없이 만들면 (0,0)에 정확히 겹쳐 두 번째부터 안 보였다 ──
    const beforeAdd = await cdp.invoke("erd_project_get", { projectId: editorId });
    for (let i = 0; i < 2; i++) {
      await clickEl(`[...document.querySelectorAll("button")].find((b) => b.innerText.trim() === "+ 테이블")`);
      await sleep(900);
    }
    const afterAdd = await cdp.invoke("erd_project_get", { projectId: editorId });
    const added = afterAdd.tables.filter((t) => !beforeAdd.tables.some((o) => o.id === t.id));
    r.check(
      '"+ 테이블" 두 번: 두 테이블이 같은 자리에 겹치지 않는다',
      added.length === 2 && (added[0].posX !== added[1].posX || added[0].posY !== added[1].posY),
      J(added.map((t) => [t.posX, t.posY])),
    );
    // React Flow 의 기본 CSS 가 실려야 노드가 캔버스 좌표에 놓인다(번들에서 빠지면 전부 왼쪽 위에 쌓인다).
    const node = await cdp.eval(`(()=>{ const n = document.querySelector(".react-flow__node"); return n ? { count: document.querySelectorAll(".react-flow__node").length, position: getComputedStyle(n).position } : null; })()`);
    r.check("편집기: 새 테이블 노드가 그려지고 React Flow CSS 가 실려 있다", node?.count >= 2 && node.position === "absolute", J(node));

    // ── ④ 썸네일 "화면 캡처" — html-to-image 가 캔버스를 data URL 로 굽는다(PNG 내보내기와 같은 함수) ──
    await clickEl(`[...document.querySelectorAll(".erdEditor__iconBtn")].find((b) => b.title === "ERD 설정")`);
    const CAPTURE = `[...document.querySelectorAll(".erdEditor__thumbBtn")].find((b) => b.innerText.includes("화면 캡처"))`;
    const modalShown = await waitFor(CAPTURE, 12);
    await clickEl(CAPTURE);
    let thumb = null;
    let thumbErr = "";
    for (let i = 0; i < 40 && !thumb && !thumbErr; i++) {
      await sleep(500);
      thumb = (await cdp.invoke("erd_project_get", { projectId: editorId })).thumbnail ?? null;
      thumbErr = (await cdp.eval(`document.querySelector(".erdEditor__thumbErr")?.innerText || ""`).catch(() => "")) || "";
    }
    r.check(
      `썸네일 화면 캡처: 캔버스가 PNG data URL 로 저장된다${prod ? " (릴리스 CSP 아래)" : ""}`,
      modalShown && typeof thumb === "string" && thumb.startsWith("data:image/png") && thumb.length > 2000,
      thumbErr ? `오류: ${thumbErr}` : `${String(thumb).slice(0, 30)}… ${thumb?.length ?? 0}자`,
    );
    await clickEl(`document.querySelector(".erdEditor__settingsFooter .erdEditor__btn")`);
  } finally {
    if (prod) {
      // 목록으로 돌아가 탭을 닫지는 못한다(훅 없음) — 모아보기만 접어 다음 스위트 화면을 가리지 않게 한다.
      if (await has(PLUS)) await toggleAggregate();
    } else {
      await cdp
        .eval(`(async()=>{ try { window.__gpv.erd.getState().closeTab(); } catch {} try { window.__gpv.ui.getState().setAggregateOpen(false); } catch {} })()`)
        .catch(() => {});
    }
    await drop();
  }
}
