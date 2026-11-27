import { create } from "zustand";

import { currentMessages } from "../i18n/ui-language";
import type { ErdRoute } from "../lib/erd-types";
import { openErdWindow } from "../lib/floating";
import { errorMessage, ipc } from "../lib/ipc";
import { useUi } from "./ui";

// ERD 화면 전환·진입점(DOCS/erd-design.md §2.4). 저장하지 않는다 — ERD 데이터는 Rust 의 <data_root>/erd/ 에 있다.
// 이 스토어는 모아보기·DB 사이드바가 정적으로 끌어와 메인 청크에 들어간다 — 1000줄짜리 파서·자동 배치는 쓸 때 불러온다.
const loadImportInfer = () => import("../lib/erd/importInfer");

interface ErdState {
  /** 모아보기에 ERD 칩이 있는가 / 그리드 위를 덮고 있는가. ERD 창에서는 쓰지 않는다. */
  tabOpen: boolean;
  front: boolean;
  route: ErdRoute;
  /**
   * 이 창에서 ERD 를 직접 그리는 곳. 모아보기(AggregateTerminals)가 마운트된 동안 "tab", ERD 창은 "window",
   * 그 밖(DB 창·모아보기를 닫은 메인 창의 DB 탭)은 "none" 이라 새 ERD 창을 연다.
   */
  host: "tab" | "window" | "none";
  openRoute: (route: ErdRoute) => void;
  setFront: (front: boolean) => void;
  closeTab: () => void;
  openFromDb: (conn: { id: string; name: string }, database: string, mode: "view" | "add") => Promise<void>;
  /** 편집기 "스키마 다시 읽기" — 결과 요약·실패를 토스트로. 병합까지 끝났으면 true(호출부가 편집기를 다시 마운트한다). */
  resyncFromDb: (projectId: string) => Promise<boolean>;
}

export const useErd = create<ErdState>()((set, get) => ({
  tabOpen: false,
  front: false,
  route: { kind: "list" },
  host: "none",

  openRoute: (route) => {
    const { host } = get();
    if (host === "tab") set({ route, tabOpen: true, front: true });
    else if (host === "window") set({ route });
    else openErdWindow(route);
  },
  setFront: (front) => set({ front }),
  closeTab: () => set({ tabOpen: false, front: false, route: { kind: "list" } }),

  openFromDb: async (conn, database, mode) => {
    const ui = useUi.getState();
    const t = currentMessages().erd.entry;
    const build = async (name: string) => {
      const toast = ui.pushToast("info", t.readingSchema(database), undefined, { durationMs: null });
      try {
        const schema = await ipc.erdDbSchemaRead(conn.id, database);
        if (schema.tables.length === 0) {
          ui.pushToast("info", t.noTables(database));
          return;
        }
        const { erdImportFromDbSchema } = await loadImportInfer();
        const req = erdImportFromDbSchema(schema, name, { connectionId: conn.id, database });
        req.project.description = t.sourceDescription(conn.name, database);
        const project = await ipc.erdProjectImport(req);
        get().openRoute({ kind: "editor", projectId: project.id });
      } catch (e) {
        ui.pushToast("error", t.createFailed(database, errorMessage(e)));
      } finally {
        ui.dismissToast(toast);
      }
    };

    if (mode === "add") {
      ui.askPrompt({
        title: t.addPromptTitle,
        label: t.addPromptLabel,
        defaultValue: database,
        onConfirm: (name) => void build(name),
      });
      return;
    }
    // 보기: 같은 출처로 만든 ERD 가 있으면 그것(여럿이면 최근 수정), 없으면 DB 이름으로 새로 만든다.
    try {
      const existing = (await ipc.erdProjectsList())
        .filter((p) => p.source?.connectionId === conn.id && p.source.database === database)
        .sort((a, b) => b.updatedAt.localeCompare(a.updatedAt))[0];
      if (existing) {
        get().openRoute({ kind: "editor", projectId: existing.id });
        return;
      }
    } catch (e) {
      ui.pushToast("error", t.createFailed(database, errorMessage(e)));
      return;
    }
    await build(database);
  },

  resyncFromDb: async (projectId) => {
    const ui = useUi.getState();
    const t = currentMessages().erd.entry;
    try {
      const project = await ipc.erdProjectGet(projectId);
      if (!project.source) {
        ui.pushToast("error", t.resyncNoSource);
        return false;
      }
      const { connectionId, database } = project.source;
      const schema = await ipc.erdDbSchemaRead(connectionId, database);
      // 빈 스키마로 병합하면 테이블이 전부 지워진다 — 연결 대상이 바뀐 경우가 대부분이라 손대지 않는다.
      if (schema.tables.length === 0) {
        ui.pushToast("info", t.noTables(database));
        return false;
      }
      const { erdImportFromDbSchema } = await loadImportInfer();
      const s = await ipc.erdProjectSyncSchema(
        projectId,
        erdImportFromDbSchema(schema, project.name, project.source),
      );
      ui.pushToast(
        "success",
        t.resyncDone(s.tablesAdded, s.tablesRemoved, s.tablesUpdated, s.relationsAdded, s.relationsRemoved),
      );
      return true;
    } catch (e) {
      ui.pushToast("error", t.resyncFailed(errorMessage(e)));
      return false;
    }
  },
}));
