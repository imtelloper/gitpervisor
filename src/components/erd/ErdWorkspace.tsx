import { lazy, Suspense, useCallback, useEffect, useMemo, useState } from "react";

import { useMessages } from "../../i18n/ui-language";
import type { ErdProjectSummary } from "../../lib/erd-types";
import { errorMessage, ipc } from "../../lib/ipc";
import { useErd } from "../../stores/erd";
import { useUi } from "../../stores/ui";
import { ErdImportModal } from "./ErdImportModal";
import { ErdProductLineManagerModal } from "./ErdProductLineManagerModal";
import { ErdProjectFormModal } from "./ErdProjectFormModal";
import { ErdProjectList } from "./ErdProjectList";
import { ErdToolbar } from "./ErdToolbar";

/** 편집기는 @xyflow/react 를 끌고 와서 목록만 볼 때는 불러오지 않는다. */
const ErdEditor = lazy(() => import("./editor/ErdEditor"));

/** ERD 화면 — 모아보기 ERD 탭과 ERD 창이 같이 쓴다(DOCS/erd-design.md §2.1). 스토어 route 로 목록 ↔ 편집기. */
export function ErdWorkspace() {
  const route = useErd((s) => s.route);
  if (route.kind === "list") return <ErdListScreen />;
  return <ErdEditorScreen projectId={route.projectId} />;
}

function ErdEditorScreen({ projectId }: { projectId: string }) {
  const openRoute = useErd((s) => s.openRoute);
  const resyncFromDb = useErd((s) => s.resyncFromDb);
  const [resyncing, setResyncing] = useState(false);
  // 병합이 끝나면 key 를 바꿔 편집기를 다시 마운트한다 — 편집기는 마운트 때 한 번만 읽는다.
  const [generation, setGeneration] = useState(0);
  return (
    <Suspense fallback={null}>
      <ErdEditor
        key={`${projectId}:${generation}`}
        projectId={projectId}
        onBack={() => openRoute({ kind: "list" })}
        onResyncSchema={() => {
          if (resyncing) return;
          setResyncing(true);
          void resyncFromDb(projectId).then((merged) => {
            setResyncing(false);
            if (merged) setGeneration((g) => g + 1);
          });
        }}
        resyncing={resyncing}
      />
    </Suspense>
  );
}

/** nexus app/erd/page.tsx — 툴바 + 카드 목록 + 모달. */
function ErdListScreen() {
  const msg = useMessages();
  const [projects, setProjects] = useState<ErdProjectSummary[]>([]);
  const [loading, setLoading] = useState(true);
  const [search, setSearch] = useState("");
  // undefined = 닫힘, null = 새로 만들기, 값 = 그 ERD 설정
  const [formTarget, setFormTarget] = useState<ErdProjectSummary | null | undefined>(undefined);
  const [importOpen, setImportOpen] = useState(false);
  const [manageOpen, setManageOpen] = useState(false);

  const fetchProjects = useCallback(async () => {
    try {
      setProjects(await ipc.erdProjectsList());
    } catch (e) {
      useUi.getState().pushToast("error", msg.erd.list.loadFailed(errorMessage(e)));
    } finally {
      setLoading(false);
    }
  }, [msg]);

  // 다른 창(ERD 창 편집기)이 바꾼 것을 따라간다 — 실시간 동기화는 없고 포커스가 돌아올 때 다시 읽는다.
  useEffect(() => {
    void fetchProjects();
    const onFocus = () => void fetchProjects();
    window.addEventListener("focus", onFocus);
    return () => window.removeEventListener("focus", onFocus);
  }, [fetchProjects]);

  const filtered = useMemo(() => {
    const q = search.trim().toLowerCase();
    if (!q) return projects;
    return projects.filter(
      (p) => p.name.toLowerCase().includes(q) || (p.productLineName ?? "").toLowerCase().includes(q),
    );
  }, [projects, search]);

  return (
    <div className="h-full overflow-auto">
      <div className="mx-auto w-full max-w-[1400px] px-6 py-6">
        <ErdToolbar
          search={search}
          onSearchChange={setSearch}
          onCreate={() => setFormTarget(null)}
          onImport={() => setImportOpen(true)}
          onManageProductLines={() => setManageOpen(true)}
        />
        <ErdProjectList
          projects={filtered}
          loading={loading}
          totalCount={projects.length}
          onEdit={setFormTarget}
          onChanged={() => void fetchProjects()}
          onCreate={() => setFormTarget(null)}
        />
      </div>

      {formTarget !== undefined && (
        <ErdProjectFormModal
          project={formTarget}
          onClose={() => setFormTarget(undefined)}
          onSaved={() => void fetchProjects()}
        />
      )}
      {importOpen && <ErdImportModal onClose={() => setImportOpen(false)} />}
      {manageOpen && (
        <ErdProductLineManagerModal onClose={() => setManageOpen(false)} onChanged={() => void fetchProjects()} />
      )}
    </div>
  );
}
