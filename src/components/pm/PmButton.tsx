import { useQueryClient } from "@tanstack/react-query";
import { KanbanSquare } from "lucide-react";
import { lazy, Suspense, useEffect } from "react";

import { useMessages } from "../../i18n/ui-language";
import { openPmWindow } from "../../lib/floating";
import { pmMsUntilNextLocalMidnight } from "../../lib/pm-dates";
import { pmKeys, usePmProjects } from "../../queries";
import { useUi } from "../../stores/ui";

/** lazy — 이 화면은 버튼을 누르기 전엔 필요 없다. 메인 창 첫 로드에 목록 · 상세 · 편집기 배선을 싣지 않는다. */
const PmModal = lazy(() => import("./PmModal"));

/**
 * 타이틀바 [프로젝트](작업 관리, DOCS/project-tasks-design.md §4.1) — SSH 버튼 오른쪽. 모양은 SSH 버튼과 같다.
 * 클릭 = 모달 열기/닫기, 우클릭 = 별도 창(리포트 버튼과 같은 관용구). 모달이 떠 있을 때의 재클릭은 모달 백드롭이 받아 닫는다.
 */
export function PmButton({ className }: { className?: string }) {
  const msg = useMessages();
  const pmOpen = useUi((s) => s.pmOpen);
  const setPmOpen = useUi((s) => s.setPmOpen);
  // 기한 지난 작업 배지 — pm://changed 가 이 쿼리를 무효화하므로 폴링하지 않는다.
  const { data: projects } = usePmProjects();
  const overdue = projects?.reduce((n, p) => n + p.overdueCount, 0) ?? 0;
  const qc = useQueryClient();
  // 날짜만 바뀌면 파일 변경 · 포커스 이벤트가 없다 — 포커스를 쥔 채 자정을 넘기면 어제 기준 수가 남는다. 그래서 자정마다 다시 센다.
  // 몇 초 늦게 거는 이유: 타이머가 자정보다 살짝 일찍 깨면 아직 어제라 같은 수를 센다.
  useEffect(() => {
    let timer = 0;
    const arm = () => {
      timer = window.setTimeout(() => {
        void qc.invalidateQueries({ queryKey: pmKeys.projects });
        arm();
      }, pmMsUntilNextLocalMidnight(new Date()) + 5_000);
    };
    arm();
    return () => window.clearTimeout(timer);
  }, [qc]);
  return (
    <>
      <button
        onClick={() => setPmOpen(!pmOpen)}
        onContextMenu={(e) => {
          e.preventDefault();
          openPmWindow();
        }}
        data-gpv="pm-button"
        title={msg.pm.buttonTitle}
        className={`flex items-center gap-1 rounded ${
          pmOpen ? "bg-raised text-accent" : "text-fg-muted hover:bg-raised hover:text-fg"
        } ${className ?? "mr-2.5 px-1.5 py-0.5 text-[10px]"}`}
      >
        <KanbanSquare size={11} /> {msg.pm.button}
        {overdue > 0 && (
          <span
            data-gpv="pm-overdue-badge"
            title={msg.pm.overdueBadgeTitle(overdue)}
            className="rounded-full bg-danger px-1 text-[9px] font-semibold text-white"
          >
            {overdue > 99 ? "99+" : overdue}
          </span>
        )}
      </button>
      {pmOpen && (
        <Suspense fallback={null}>
          <PmModal />
        </Suspense>
      )}
    </>
  );
}
