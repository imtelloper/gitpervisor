// DB 탐색기 — db_list/save/delete_connection + connect 오류분류(죽은 포트). 서버 불필요 경로 우선.
// SQLite(파일 기반)는 서버 없이 실통합 검증한다. 로컬 MongoDB(27017)/MSSQL(1433) 가 떠 있으면
// connect→databases 까지 추가 검증(없으면 SKIP).
import { writeFileSync } from "node:fs";
import net from "node:net";
import { join } from "node:path";

export const name = "DB 탐색기 (db_list / save / connect / delete + SQLite 실통합)";
const CONN_ID = "gpv-e2e-conn";

function portOpen(port, host = "127.0.0.1", timeout = 600) {
  return new Promise((resolve) => {
    const s = new net.Socket();
    const done = (v) => { try { s.destroy(); } catch (_) {} resolve(v); };
    s.setTimeout(timeout);
    s.once("connect", () => done(true));
    s.once("timeout", () => done(false));
    s.once("error", () => done(false));
    s.connect(port, host);
  });
}

export async function run({ cdp, report: r, fix }) {
  // ── list(기존 연결 보존 확인용 베이스라인) ──
  const before = await cdp.invoke("db_list_connections");
  r.check("db_list_connections: 배열 반환", Array.isArray(before), `${before?.length}개`);

  // ── save(메타 영속) ──
  const connection = { id: CONN_ID, name: "e2e-temp", engine: "mongodb", host: "127.0.0.1", port: 65000, database: null, username: "", options: "serverSelectionTimeoutMS=1500&connectTimeoutMS=1500", readOnly: true, color: null };
  const saved = await cdp.invoke("db_save_connection", { payload: { connection, password: null } });
  r.check("db_save_connection: 저장된 연결 반환", saved?.id === CONN_ID, saved?.id);
  const mid = await cdp.invoke("db_list_connections");
  r.check("db_list_connections: 새 연결 포함", (mid || []).some((c) => c.id === CONN_ID));
  r.check("db_list_connections: 기존 연결 보존", before.every((c) => (mid || []).some((m) => m.id === c.id)), "(사용자 연결 유지)");

  // ── connect: 죽은 포트 → 오류 분류(서버 불필요) ──
  const conn = await cdp.try("db_connect", { id: CONN_ID }, { timeoutMs: 9000 });
  // 타임아웃이 아닌 "실제 연결 실패"여야 한다 — E2E_TIMEOUT 은 db_connect 가 멈춘 것일 뿐 검증이 아님.
  r.check("db_connect: 죽은 포트 → 실패 분류", !conn.ok && conn.code !== "E2E_TIMEOUT", conn.code || conn.message?.slice(0, 60) || "(ok?)");

  // ── 비연결 상태에서 조회/CRUD 커맨드 — 모두 "등록됨 + 클라이언트 가드"로 오류 반환해야 함
  //    (서버 없이도 명령 등록·도달 가능성을 검증; 'command not found' 면 미등록 버그) ──
  const guarded = [
    ["db_tables", { id: CONN_ID, database: "x" }],
    ["db_query", { id: CONN_ID, database: "x", query: "select 1", limit: 10 }],
    ["db_table_meta", { id: CONN_ID, database: "x", table: "t" }],
    ["db_index_fragmentation", { id: CONN_ID, database: "x", table: "t", index: "i" }],
    ["db_explain", { id: CONN_ID, database: "x", query: "select 1" }],
    ["db_procedures", { id: CONN_ID, database: "x" }],
    ["db_proc_params", { id: CONN_ID, database: "x", proc: "p" }],
    ["db_update_row", { id: CONN_ID, database: "x", table: "t", pk: [{ col: "id", value: 1 }], values: [{ col: "c", value: 1 }] }],
    ["db_delete_row", { id: CONN_ID, database: "x", table: "t", pk: [{ col: "id", value: 1 }] }],
    ["db_insert_row", { id: CONN_ID, database: "x", table: "t", values: [{ col: "id", value: 1 }] }],
  ];
  for (const [cmd, args] of guarded) {
    const res = await cdp.try(cmd, args, { timeoutMs: 9000 });
    const notFound = /not found|등록/i.test(res.message || "") && !res.code; // 'command X not found'
    // 미등록(notFound)도, 타임아웃(E2E_TIMEOUT — 등록을 증명 못 함)도 통과시키지 않는다.
    r.check(`${cmd}: 등록됨 + 비연결 시 오류`, !res.ok && !notFound && res.code !== "E2E_TIMEOUT", res.code || res.message?.slice(0, 40) || "(ok?)");
  }
  // 편집 가능 여부 조회는 오류가 아니라 **거절 사유**로 답한다(그리드 메뉴가 비활성 이유로 보여 준다) — 이 연결은 읽기 전용이다.
  const et = await cdp.try("db_edit_target", { id: CONN_ID, database: "x", query: "select * from t", columns: ["id"] }, { timeoutMs: 9000 });
  r.check(
    "db_edit_target: 읽기 전용 연결 → 키 없이 거절 사유",
    et.ok && typeof et.r?.refusal === "string" && et.r.refusal.length > 0 && et.r.key?.length === 0,
    JSON.stringify(et.r ?? et.code ?? et.message?.slice(0, 40)),
  );

  // ── SQLite 실통합 (서버 불필요 — 파일 기반). 연결/CREATE/INSERT/SELECT/UPDATE/메타/EXPLAIN/DELETE ──
  const SQLITE_ID = "gpv-e2e-sqlite";
  const dbFile = join(fix.repo, "e2e-sqlite.db"); // 픽스처 정리 시 함께 삭제됨
  const sconn = {
    id: SQLITE_ID, name: "e2e-sqlite", engine: "sqlite",
    host: "", port: 0, database: dbFile, username: "", options: null,
    readOnly: false, color: null,
  };
  await cdp.invoke("db_save_connection", { payload: { connection: sconn, password: null } });
  const sc = await cdp.try("db_connect", { id: SQLITE_ID }, { timeoutMs: 12000 });
  r.check("sqlite: db_connect(파일 생성)", sc.ok, sc.code || sc.message?.slice(0, 60) || "");
  if (sc.ok) {
    const Q = (query) => ({ id: SQLITE_ID, database: "main", query, limit: 100 });
    const ddl = await cdp.try("db_query", Q("CREATE TABLE t(id INTEGER PRIMARY KEY, name TEXT)"), { timeoutMs: 12000 });
    r.check("sqlite: CREATE TABLE", ddl.ok, ddl.code || ddl.message?.slice(0, 60) || "");

    const ins = await cdp.try("db_insert_row", { id: SQLITE_ID, database: "main", table: "t", values: [{ col: "id", value: 1 }, { col: "name", value: "alice" }] }, { timeoutMs: 12000 });
    r.check("sqlite: db_insert_row(파라미터 DML)", ins.ok, ins.code || ins.message?.slice(0, 60) || "");

    const sel = await cdp.try("db_query", Q("SELECT id, name FROM t"), { timeoutMs: 12000 });
    r.check(
      "sqlite: SELECT 결과 정합",
      sel.ok && sel.r?.rowCount === 1 && sel.r.rows?.[0]?.[1] === "alice",
      JSON.stringify(sel.r?.rows),
    );

    // limit 0 = 전체 — 예전 1000행 상한이 되살아나면 1000 에서 잘린다.
    const many = await cdp.try(
      "db_query",
      { ...Q("WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 5000) SELECT i FROM n"), limit: 0 },
      { timeoutMs: 12000 },
    );
    r.check("sqlite: limit 0(전체) — 5000행 그대로", many.ok && many.r?.rowCount === 5000, String(many.r?.rowCount ?? many.code));

    const upd = await cdp.try("db_update_row", { id: SQLITE_ID, database: "main", table: "t", pk: [{ col: "id", value: 1 }], values: [{ col: "name", value: "bob" }] }, { timeoutMs: 12000 });
    const after = upd.ok ? await cdp.try("db_query", Q("SELECT name FROM t WHERE id=1"), { timeoutMs: 12000 }) : null;
    r.check(
      "sqlite: db_update_row(값이 실제로 바뀐다)",
      upd.ok && after?.r?.rows?.[0]?.[0] === "bob",
      upd.code || upd.message?.slice(0, 60) || JSON.stringify(after?.r?.rows),
    );

    const meta = await cdp.try("db_table_meta", { id: SQLITE_ID, database: "main", table: "t" }, { timeoutMs: 12000 });
    r.check(
      "sqlite: db_table_meta(컬럼/PK)",
      meta.ok && meta.r?.columns?.some((c) => c.name === "id" && c.pk),
      JSON.stringify(meta.r?.columns?.map((c) => [c.name, c.pk])),
    );

    // 아래 "SQLite로 열기" 블록이 이 인덱스를 사이드바 → 속성 창으로 연다.
    await cdp.try("db_query", Q("CREATE UNIQUE INDEX ix_e2e ON t(name DESC, id) WHERE id > 0"), { timeoutMs: 12000 });
    const im = await cdp.try("db_table_meta", { id: SQLITE_ID, database: "main", table: "t" }, { timeoutMs: 12000 });
    const ix = im.r?.indexes?.find((i) => i.name === "ix_e2e");
    r.check(
      "sqlite: 인덱스 메타(정렬 방향·고유·필터·생성 문)",
      ix?.unique === true && ix.filter === "id > 0" && ix.script === "CREATE UNIQUE INDEX ix_e2e ON t(name DESC, id) WHERE id > 0;" && JSON.stringify(ix.columns) === '[{"name":"name","descending":true},{"name":"id","descending":false}]',
      JSON.stringify(ix ?? im.code),
    );

    const exp = await cdp.try("db_explain", { id: SQLITE_ID, database: "main", query: "SELECT * FROM t WHERE id=1" }, { timeoutMs: 12000 });
    r.check("sqlite: db_explain(QUERY PLAN)", exp.ok && typeof exp.r === "string" && exp.r.length > 0, exp.ok ? "(계획 반환)" : exp.code);

    const tbls = await cdp.try("db_tables", { id: SQLITE_ID, database: "main" }, { timeoutMs: 12000 });
    r.check("sqlite: db_tables", tbls.ok && (tbls.r || []).includes("t"), JSON.stringify(tbls.r));

    const del2 = await cdp.try("db_delete_row", { id: SQLITE_ID, database: "main", table: "t", pk: [{ col: "id", value: 1 }] }, { timeoutMs: 12000 });
    r.check("sqlite: db_delete_row", del2.ok, del2.code || "");

    await cdp.try("db_disconnect", { id: SQLITE_ID });
  }
  await cdp.invoke("db_delete_connection", { id: SQLITE_ID });

  // ── 파일 트리 우클릭 "SQLite로 열기"(src/lib/sqlite-file.ts) — 메뉴가 부르는 함수를 페이지에서 import 해 부른다.
  //    같은 파일은 몇 번 눌러도(구분자·대소문자가 달라도) 접속 하나 · 읽기 전용 · 테이블이 조회된다 ·
  //    SQLite 가 아닌 .db 는 방금 만든 접속이 남지 않는다. prod 창엔 vite 모듈이 없어 건너뛴다.
  if (await cdp.eval("!!window.__gpv?.ui").catch(() => false)) {
    const J = JSON.stringify;
    const norm = (p) => p.replace(/\\/g, "/").toLowerCase();
    const forFile = async (abs) =>
      ((await cdp.invoke("db_list_connections")) || []).filter((c) => c.engine === "sqlite" && norm(c.database || "") === norm(abs));
    const openFile = (abs) =>
      cdp.eval(
        `(async()=>{ try { const m = await import("/src/lib/sqlite-file.ts"); await m.openSqliteFile(window.__gpv.queryClient, ${J(fix.projectId)}, ${J(abs)}); return "ok"; } catch (e) { return "ERR " + (e?.message || e); } })()`,
        { timeoutMs: 60000 },
      );
    const notDb = join(fix.repo, "e2e-not-sqlite.db");
    writeFileSync(notDb, "this is not a sqlite database\n".repeat(40));
    try {
      const o1 = await openFile(dbFile);
      // 두 번째는 구분자(와 Windows 면 대소문자)를 바꿔 부른다 — 같은 파일로 알아봐야 한다.
      const alt = dbFile.replace(/\\/g, "/");
      const o2 = await openFile(process.platform === "win32" ? alt.toUpperCase() : alt);
      const conns = await forFile(dbFile);
      r.check("SQLite로 열기: 두 번 눌러도 접속 하나", o1 === "ok" && o2 === "ok" && conns.length === 1, J({ o1, o2, n: conns.length }));
      const c = conns[0];
      r.check("SQLite로 열기: 새 접속은 읽기 전용 · 이름 = 파일 이름", !!c && c.readOnly === true && c.name.startsWith("e2e-sqlite.db"), J(c));
      if (c) {
        const tb = await cdp.try("db_tables", { id: c.id, database: "main" }, { timeoutMs: 12000 });
        r.check("SQLite로 열기: 테이블 조회", tb.ok && (tb.r || []).includes("t"), J(tb.r ?? tb.code));
        const st = await cdp.eval(
          `(async()=>{ const useDb = window.__gpv.db; const s = useDb.getState(); return { connected: s.connectedIds.includes(${J(c.id)}), expanded: s.expandedConns.includes(${J(c.id)}), db: s.expandedDbs.some((k) => k.startsWith(${J(c.id)}) && k.endsWith("main")) }; })()`,
        );
        r.check("SQLite로 열기: 사이드바에 접속·main 이 펼쳐진다", st?.connected && st?.expanded && st?.db, J(st));
        // 인덱스는 이름과 종류로 보이고, 누르면 속성 창이 열리고, Esc 로 닫힌다(2026-12-28 — 컬럼 이름만 있어 무슨 인덱스인지 몰랐다).
        const ui = await cdp.eval(
          `(async()=>{
            const until = async (f) => { for (let i = 0; i < 40; i++) { const v = f(); if (v) return v; await new Promise((r) => setTimeout(r, 100)); } return null; };
            const btn = (re) => [...document.querySelectorAll("aside button")].find((b) => re.test(b.innerText));
            (await until(() => document.querySelector('aside button[title="컬럼/키/인덱스"]')))?.click();
            (await until(() => [...document.querySelectorAll("aside div.cursor-pointer")].find((d) => /^Indexes \\(1\\)$/.test(d.innerText.trim()))))?.click();
            const row = await until(() => btn(/ix_e2e/));
            row?.click();
            const dlg = await until(() => document.querySelector('[data-testid="index-properties"]'));
            const text = dlg?.innerText ?? "";
            const script = dlg?.querySelector('[data-testid="index-script"]')?.innerText ?? null;
            const measures = !!dlg?.querySelector('[data-testid="index-fragmentation"]');
            document.activeElement?.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
            const closed = await until(() => !document.querySelector('[data-testid="index-properties"]'));
            return { row: row?.innerText.replace(/\\s+/g, " ") ?? null, text, script, measures, closed: !!closed };
          })()`,
          { timeoutMs: 20000 },
        );
        r.check("인덱스 트리: 이름(고유 여부, 종류, 필터링됨)", ui.row === "ix_e2e (고유, BTREE, 필터링됨)", J(ui.row));
        r.check(
          "인덱스 속성 창: 키 컬럼의 정렬·형식과 필터가 보이고 Esc 로 닫힌다",
          ["키 컬럼 (2)", "내림차순", "오름차순", "TEXT", "id > 0"].every((x) => ui.text.includes(x)) && ui.closed,
          J(ui.text.slice(0, 200)),
        );
        r.check(
          "인덱스 속성 창: 생성 스크립트가 보이고, 조각화는 MSSQL 에서만 나온다",
          ui.script?.startsWith("CREATE UNIQUE INDEX ix_e2e ON t") && !ui.measures,
          J({ script: ui.script, measures: ui.measures }),
        );
        await cdp.try("db_disconnect", { id: c.id });
        await cdp.invoke("db_delete_connection", { id: c.id });
        await cdp.eval(`(async()=>{ const useDb = window.__gpv.db; useDb.getState().onConnectionRemoved(${J(c.id)}); })()`).catch(() => {});
      }
      const o3 = await openFile(notDb);
      const left = await forFile(notDb);
      r.check("SQLite로 열기: SQLite 가 아닌 .db → 접속이 남지 않는다", o3 === "ok" && left.length === 0, J({ o3, left: left.map((x) => x.id) }));
      for (const x of left) await cdp.try("db_delete_connection", { id: x.id });
    } finally {
      await cdp.eval(`window.__gpv.terminals.getState().closeDbTab(${J(fix.projectId)})`).catch(() => {});
      await cdp.eval(`window.__gpv.queryClient.invalidateQueries({ queryKey: ["db-connections"] })`).catch(() => {});
    }
  }

  // ── Redis 실통합 (로컬 6379 가용 시 — 키는 gpv:e2e:* 네임스페이스 후 정리) ──
  if (await portOpen(6379)) {
    const RID = "gpv-e2e-redis";
    const rconn = {
      id: RID, name: "e2e-redis", engine: "redis",
      host: "127.0.0.1", port: 6379, database: "0", username: "", options: null,
      readOnly: false, color: null,
    };
    await cdp.invoke("db_save_connection", { payload: { connection: rconn, password: null } });
    const rc = await cdp.try("db_connect", { id: RID }, { timeoutMs: 9000 });
    r.check("redis: db_connect(PING)", rc.ok, rc.code || rc.message?.slice(0, 60) || "");
    if (rc.ok) {
      const RQ = (query) => ({ id: RID, database: "0", query, limit: 100 });
      const set = await cdp.try("db_query", RQ('SET gpv:e2e:k "hello"'), { timeoutMs: 9000 });
      r.check("redis: SET(쓰기)", set.ok, set.code || "");
      const get = await cdp.try("db_query", RQ("GET gpv:e2e:k"), { timeoutMs: 9000 });
      r.check("redis: GET 결과", get.ok && get.r?.rows?.[0]?.[0] === "hello", JSON.stringify(get.r?.rows));
      const prev = await cdp.try("db_query", RQ("gpv:e2e:k"), { timeoutMs: 9000 });
      r.check("redis: 키 미리보기(타입 자동)", prev.ok && prev.r?.rows?.[0]?.[0] === "hello", JSON.stringify(prev.r?.rows));
      await cdp.try("db_query", RQ("HSET gpv:e2e:h f1 v1 f2 v2"), { timeoutMs: 9000 });
      const hprev = await cdp.try("db_query", RQ("gpv:e2e:h"), { timeoutMs: 9000 });
      r.check(
        "redis: 해시 미리보기(field/value)",
        hprev.ok && (hprev.r?.columns || []).some((c) => c.name === "field") && hprev.r.rows.length === 2,
        JSON.stringify(hprev.r?.rows),
      );
      const keys = await cdp.try("db_tables", { id: RID, database: "0" }, { timeoutMs: 9000 });
      r.check("redis: db_tables(SCAN) 키 포함", keys.ok && (keys.r || []).includes("gpv:e2e:k"), JSON.stringify((keys.r || []).slice(0, 5)));
      const dbs = await cdp.try("db_databases", { id: RID }, { timeoutMs: 9000 });
      r.check("redis: db_databases(0..N)", dbs.ok && (dbs.r || []).includes("0"), JSON.stringify((dbs.r || []).slice(0, 3)));
      const meta = await cdp.try("db_table_meta", { id: RID, database: "0", table: "x" }, { timeoutMs: 9000 });
      r.check("redis: db_table_meta → 미지원 오류", !meta.ok, meta.code || meta.message?.slice(0, 40) || "");
      // 정리
      await cdp.try("db_query", RQ("DEL gpv:e2e:k gpv:e2e:h"), { timeoutMs: 9000 });
      await cdp.try("db_disconnect", { id: RID });
    }
    await cdp.invoke("db_delete_connection", { id: RID });

    // 읽기 전용 → 쓰기 차단
    const ROID = "gpv-e2e-redis-ro";
    await cdp.invoke("db_save_connection", { payload: { connection: { ...rconn, id: ROID, name: "e2e-redis-ro", readOnly: true }, password: null } });
    const roc = await cdp.try("db_connect", { id: ROID }, { timeoutMs: 9000 });
    if (roc.ok) {
      const w = await cdp.try("db_query", { id: ROID, database: "0", query: "SET gpv:e2e:ro x", limit: 10 }, { timeoutMs: 9000 });
      r.check("redis: 읽기전용 쓰기 차단(SET)", !w.ok, w.code || w.message?.slice(0, 40) || "(ok?)");
      await cdp.try("db_disconnect", { id: ROID });
    }
    await cdp.invoke("db_delete_connection", { id: ROID });
  } else {
    r.skip("redis 실통합", "127.0.0.1:6379 미응답 — 서버 없음");
  }

  // ── 선택: 로컬 DB 서버가 있으면 connect→databases 추가 검증 ──
  const mongoUp = await portOpen(27017);
  if (mongoUp) {
    const live = { id: "gpv-e2e-mongo", name: "e2e-mongo-live", engine: "mongodb", host: "127.0.0.1", port: 27017, database: null, username: "", options: "serverSelectionTimeoutMS=2500", readOnly: true, color: null };
    await cdp.invoke("db_save_connection", { payload: { connection: live, password: null } });
    const lc = await cdp.try("db_connect", { id: live.id }, { timeoutMs: 12000 });
    if (lc.ok) {
      const dbs = await cdp.try("db_databases", { id: live.id }, { timeoutMs: 12000 });
      r.check("db_connect/db_databases(로컬 mongo): DB 목록", dbs.ok && Array.isArray(dbs.r), JSON.stringify(dbs.r?.slice?.(0, 4)));
      const firstDb = dbs.ok && dbs.r.find((d) => !["admin", "local", "config"].includes(d));
      if (firstDb) {
        const tbls = await cdp.try("db_tables", { id: live.id, database: firstDb }, { timeoutMs: 12000 });
        r.check(`db_tables(로컬 mongo/${firstDb}): 컬렉션 목록`, tbls.ok && Array.isArray(tbls.r), JSON.stringify(tbls.r?.slice?.(0, 4)));
      }
      await cdp.try("db_disconnect", { id: live.id });
    } else {
      r.skip("로컬 mongo connect", `포트는 열림이나 인증/핸드셰이크 실패 — ${lc.code || lc.message}`);
    }
    await cdp.try("db_delete_connection", { id: live.id });
  } else {
    r.skip("로컬 DB CRUD(connect/databases/tables/query)", "127.0.0.1:27017 / 1433 미응답 — 서버 없음");
  }

  // ── delete(정리 + 영속 검증) ──
  await cdp.invoke("db_delete_connection", { id: CONN_ID });
  const after = await cdp.invoke("db_list_connections");
  r.check("db_delete_connection: 연결 제거됨", !(after || []).some((c) => c.id === CONN_ID));
  r.check("db_delete_connection: 기존 연결 그대로", before.every((c) => (after || []).some((a) => a.id === c.id)), "(사용자 연결 보존)");
}
