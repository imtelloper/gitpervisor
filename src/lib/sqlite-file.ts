// 파일 트리 우클릭 "SQLite로 열기" — 그 파일로 SQLite 접속을 찾거나 만들어 DB 탭에 펼친다.

import type { QueryClient } from "@tanstack/react-query";

import { currentMessages } from "../i18n/ui-language";
import { dbTablesQuery } from "../queries";
import { dbKey, useDb } from "../stores/db";
import { useTerminals } from "../stores/terminals";
import { useUi } from "../stores/ui";
import { errorMessage, ipc } from "./ipc";
import type { DbConnection } from "./ipc";
import { isWindows } from "./platform";

const SQLITE_EXT = /\.(db|sqlite|sqlite3|db3)$/i;

export function isSqliteFileName(name: string): boolean {
  return SQLITE_EXT.test(name);
}

function normFsPath(p: string, ignoreCase: boolean): string {
  const s = p.trim().replace(/\\/g, "/").replace(/\/+$/, "");
  return ignoreCase ? s.toLowerCase() : s;
}

export function sameFsPath(a: string, b: string, ignoreCase: boolean = isWindows): boolean {
  return normFsPath(a, ignoreCase) === normFsPath(b, ignoreCase);
}

export function findSqliteConnection(
  conns: readonly DbConnection[],
  absPath: string,
  ignoreCase: boolean = isWindows,
): DbConnection | undefined {
  return conns.find((c) => c.engine === "sqlite" && !!c.database && sameFsPath(c.database, absPath, ignoreCase));
}

/** 파일 이름 — 같은 이름의 접속이 이미 있으면 부모 폴더 이름을 덧붙여 사이드바에서 구별되게. */
export function sqliteConnectionName(conns: readonly DbConnection[], absPath: string): string {
  const parts = absPath.split(/[\\/]/).filter(Boolean);
  const file = parts[parts.length - 1] ?? absPath;
  const parent = parts[parts.length - 2];
  return parent && conns.some((c) => c.name === file) ? `${file} (${parent})` : file;
}

// 읽기 전용이 기본인 이유: 다른 프로그램이 쓰는 중인 DB(-wal·-shm 이 옆에 있는)를 "열어 보기"만 해도
// 안전해야 한다. 편집은 접속 설정에서 끄게 하고 그 안내를 토스트로 한 번 보여 준다.
export function sqliteConnectionDraft(conns: readonly DbConnection[], absPath: string, id: string): DbConnection {
  return {
    id,
    name: sqliteConnectionName(conns, absPath),
    engine: "sqlite",
    host: "",
    port: 0,
    database: absPath,
    username: "",
    options: null,
    readOnly: true,
    color: null,
  };
}

export async function openSqliteFile(qc: QueryClient, projectId: string, absPath: string): Promise<void> {
  const t = currentMessages().tree.toast;
  const { pushToast } = useUi.getState();
  let conn: DbConnection;
  let created = false;
  try {
    const conns = await ipc.dbListConnections();
    const hit = findSqliteConnection(conns, absPath);
    if (hit) conn = hit;
    else {
      conn = await ipc.dbSaveConnection(sqliteConnectionDraft(conns, absPath, crypto.randomUUID()), null);
      created = true;
      void qc.invalidateQueries({ queryKey: ["db-connections"] });
    }
  } catch (e) {
    pushToast("error", t.sqliteOpenFailed(absPath, errorMessage(e)));
    return;
  }

  useTerminals.getState().openDbTab(projectId);
  // toggleConn 이 접속·오류 토스트·탭 복원까지 맡는다 — 이미 펼쳐져 있으면 부르지 않는다(부르면 접힌다).
  if (!useDb.getState().expandedConns.includes(conn.id)) await useDb.getState().toggleConn(conn.id, "sqlite");
  let ok = useDb.getState().connectedIds.includes(conn.id);
  if (ok) {
    // SQLite 는 파일을 실제로 읽기 전까지 "SQLite 가 아님"을 모를 수 있다 — 테이블 목록을 한 번 읽어 확인하고,
    // 그 결과는 사이드바가 같은 캐시로 그대로 쓴다.
    try {
      await qc.fetchQuery(dbTablesQuery(conn.id, "main"));
    } catch (e) {
      ok = false;
      pushToast("error", t.sqliteOpenFailed(absPath, errorMessage(e)));
      if (created) await useDb.getState().disconnect(conn.id);
    }
  }
  if (!ok) {
    if (!created) return;
    // 방금 만든 접속이 열리지 않으면(SQLite 파일이 아님 등) 지운다 — 깨진 접속이 목록에 남지 않게.
    try {
      await ipc.dbDeleteConnection(conn.id);
    } catch (e) {
      pushToast("error", currentMessages().lib.mutationToast.dbConnectionDeleteFailed(errorMessage(e)));
    }
    useDb.getState().onConnectionRemoved(conn.id);
    void qc.invalidateQueries({ queryKey: ["db-connections"] });
    return;
  }
  // SQLite 는 DB 가 "main" 하나뿐이다(db.rs list_databases) — 바로 펼쳐 테이블 목록을 보인다.
  const key = dbKey(conn.id, "main");
  useDb.setState((s) => ({
    expandedDbs: s.expandedDbs.includes(key) ? s.expandedDbs : [...s.expandedDbs, key],
    activeConnId: conn.id,
    activeDatabase: "main",
    activeEngine: "sqlite",
  }));
  if (created && conn.readOnly) pushToast("info", t.sqliteOpenedReadOnly(conn.name));
}
