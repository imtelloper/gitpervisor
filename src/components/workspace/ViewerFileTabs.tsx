import { useEffect, useRef, useState } from "react";
import { ExternalLink, ListX, SplitSquareHorizontal, SplitSquareVertical, X, XSquare } from "lucide-react";

import { useMessages } from "../../i18n/ui-language";
import { openDocWindow } from "../../lib/floating";
import type { DiffTarget } from "../../lib/ipc";
import { collectPanes, type SplitDir } from "../../lib/pane-tree";
import { useOccludesWebview } from "../../stores/occlusion";
import type { ViewerFileTab } from "../../stores/ui";
import { useUi, VIEWER_MAX_PANES, viewerTabKey } from "../../stores/ui";

/** 탭 표기 — 파일명 + 모드 힌트(diff/staged/커밋은 배지로 구분, 파일 보기는 이름만). */
function tabLabel(target: DiffTarget): { name: string; hint: string | null } {
  const name = target.path.split("/").pop() ?? target.path;
  switch (target.mode) {
    case "worktree":
      return { name, hint: "±" };
    case "index":
      return { name, hint: "±S" };
    case "commit":
      return { name, hint: target.sha.slice(0, 7) };
    case "file":
      return { name, hint: null };
  }
}

/**
 * 뷰어 파일 탭 바(PyCharm식) — selectDiff로 연 대상들이 탭으로 쌓이고,
 * go-to-definition(Ctrl+클릭)으로 점프해도 이전 파일이 탭으로 남는다.
 * 클릭=전환, X·휠클릭=닫기. 탭이 없으면 렌더하지 않는다.
 *
 * **패널마다 하나씩** 그 패널 위에 붙는다 — 분할하면 탭 바도 갈라지고, 분할 중에 마지막 탭을
 * 닫으면 패널도 닫힌다(`closeViewerTab`).
 */
export function ViewerFileTabs({ projectId, paneId }: { projectId: string; paneId: string }) {
  const msg = useMessages();
  const viewerTabs = useUi((s) => s.viewerTabs);
  const activeDiff = useUi((s) => s.viewerByPane[paneId] ?? null);
  const closeViewerTab = useUi((s) => s.closeViewerTab);
  const panesFull = useUi((s) => collectPanes(s.viewerLayout).length >= VIEWER_MAX_PANES);

  const tabs = viewerTabs.filter((t) => t.outerId === projectId && t.paneId === paneId);
  // 탭 클릭은 **이 패널에** 연다 — selectDiff는 활성 패널로 가므로 먼저 이 패널을 활성으로.
  const open = (t: ViewerFileTab) => {
    const ui = useUi.getState();
    ui.setViewerActivePane(paneId);
    ui.selectDiff(t.target, t.repoId);
  };
  /** 이 패널을 나누고 그 탭의 파일을 새 패널에 연다(원래 탭은 남는다). 본문 메뉴·단축키의 분할은 빈 패널이 생기는 것과
   *  다르다 — 탭을 짚어 나누는 것은 그 파일을 옆에 두려는 것이다. splitViewerPane이 새 패널을 활성으로 만든다. */
  const splitWith = (t: ViewerFileTab, dir: SplitDir, newFirst: boolean) => {
    const ui = useUi.getState();
    ui.splitViewerPane(paneId, dir, newFirst);
    ui.selectDiff(t.target, t.repoId);
  };
  /** 이 패널·이 프로젝트의 탭 전부 닫기. 분할 중이면 마지막 탭에서 패널도 닫힌다(closeViewerTab 계약). */
  const closeAll = () => {
    for (const t of tabs) closeViewerTab(t.key, paneId);
  };
  const activeKey =
    activeDiff && tabs.length > 0
      ? viewerTabKey(activeDiff.target, activeDiff.repoId, projectId)
      : null;

  // 탭이 많아 가로로 넘칠 때, 활성 탭이 밖에 있으면 보이는 데까지만 스크롤한다.
  const activeRef = useRef<HTMLDivElement | null>(null);
  useEffect(() => {
    activeRef.current?.scrollIntoView({ block: "nearest", inline: "nearest" });
  }, [activeKey]);

  // 우클릭 메뉴 — 네이티브 자식 webview(내장 브라우저)가 항상 DOM 위에 그려지므로,
  // 열려 있는 동안 점유를 등록해 webview를 숨긴다(FileTreePanel 메뉴와 같은 계약).
  const [menu, setMenu] = useState<{ x: number; y: number; tab: ViewerFileTab } | null>(null);
  useOccludesWebview(!!menu);
  useEffect(() => {
    if (!menu) return;
    const onKey = (e: KeyboardEvent) => e.key === "Escape" && setMenu(null);
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [menu]);

  if (tabs.length === 0) return null;

  const menuItemCls =
    "flex w-full items-center gap-2 px-3 py-1.5 text-left text-fg-muted hover:bg-raised hover:text-fg disabled:pointer-events-none disabled:opacity-40";
  const splitItems = [
    { label: msg.git.paneMenu.splitRight, Icon: SplitSquareHorizontal, dir: "row", newFirst: false },
    { label: msg.git.paneMenu.splitLeft, Icon: SplitSquareHorizontal, dir: "row", newFirst: true },
    { label: msg.git.paneMenu.splitDown, Icon: SplitSquareVertical, dir: "col", newFirst: false },
    { label: msg.git.paneMenu.splitUp, Icon: SplitSquareVertical, dir: "col", newFirst: true },
  ] as const;

  return (
    <>
      <div
        // 탭 바는 가로로만 넘친다 — 세로 휠을 가로 스크롤로 바꿔 마우스만으로 탐색(VS Code 관례)
        onWheel={(e) => {
          if (e.deltaY !== 0) e.currentTarget.scrollLeft += e.deltaY;
        }}
        className="flex h-8 shrink-0 items-stretch gap-0.5 overflow-x-auto border-b border-edge bg-panel px-1"
      >
        {tabs.map((t) => {
          const { name, hint } = tabLabel(t.target);
          const on = t.key === activeKey;
          return (
            <div
              key={t.key}
              ref={on ? activeRef : undefined}
              onClick={() => open(t)}
              onAuxClick={(e) => {
                if (e.button === 1) closeViewerTab(t.key, paneId); // 휠클릭 닫기
              }}
              onContextMenu={(e) => {
                e.preventDefault();
                e.stopPropagation();
                setMenu({ x: e.clientX, y: e.clientY, tab: t });
              }}
              title={`${t.target.path}${hint ? ` (${hint})` : ""}`}
              className={`group flex shrink-0 cursor-pointer items-center gap-1.5 border-b-2 px-2 text-xs ${
                on
                  ? "border-accent bg-raised text-fg"
                  : "border-transparent text-fg-muted hover:bg-raised/60 hover:text-fg"
              }`}
            >
              <span className="max-w-[160px] truncate whitespace-nowrap">{name}</span>
              {hint && (
                <span className="shrink-0 rounded bg-edge/60 px-1 font-mono text-[10px] text-fg-dim">
                  {hint}
                </span>
              )}
              <button
                onClick={(e) => {
                  e.stopPropagation();
                  closeViewerTab(t.key, paneId);
                }}
                title={msg.git.viewerTabs.closeTab}
                className="ml-0.5 shrink-0 rounded p-0.5 text-fg-dim opacity-0 hover:bg-edge hover:text-fg group-hover:opacity-100"
              >
                <X size={12} />
              </button>
            </div>
          );
        })}
        {tabs.length > 1 && (
          // 탭이 많을 때가 이 버튼이 필요한 때고, 그때는 바가 가로로 넘친다 — `sticky right-0`로
          // 스크롤과 무관하게 오른쪽 끝에 남는다(배경을 깔아 탭이 밑으로 지나가게).
          <button
            data-gpv="viewer-tabs-close-all"
            onClick={closeAll}
            title={msg.git.viewerTabs.closeAllTitle(tabs.length)}
            className="sticky right-0 ml-auto flex shrink-0 items-center gap-1 self-center rounded bg-panel px-1.5 py-1 text-[11px] text-fg-dim shadow-[-8px_0_8px_-6px_rgba(0,0,0,0.5)] hover:bg-raised hover:text-fg"
          >
            <ListX size={12} className="shrink-0" />
            {msg.git.viewerTabs.closeAll}
          </button>
        )}
      </div>

      {menu && (
        // 백드롭이 바깥 클릭·우클릭을 삼켜 메뉴를 닫는다(브라우저 기본 메뉴도 막는다).
        <div
          className="fixed inset-0 z-50"
          onClick={() => setMenu(null)}
          onContextMenu={(e) => {
            e.preventDefault();
            setMenu(null);
          }}
        >
          <div
            className="fixed min-w-44 rounded-md border border-edge bg-panel py-1 text-[13px] shadow-xl"
            style={{
              left: Math.min(menu.x, window.innerWidth - 200),
              // 항목 8개 × 31.5 + 구분선 2 × 9 + 패딩·테두리 ≈ 280 — 항목이 늘면 이 값도 같이 올린다(안 그러면 아래에서 잘린다).
              top: Math.max(0, Math.min(menu.y, window.innerHeight - 290)),
            }}
            onClick={(e) => e.stopPropagation()}
          >
            <button
              className={menuItemCls}
              onClick={() => {
                closeViewerTab(menu.tab.key, paneId);
                setMenu(null);
              }}
            >
              <X size={14} className="shrink-0" />
              {msg.git.viewerTabs.close}
            </button>
            <button
              className={menuItemCls}
              onClick={() => {
                // 이 패널·같은 프로젝트의 나머지만 — 다른 패널·프로젝트 탭은 이 바에 보이지도 않는다.
                for (const o of tabs) if (o.key !== menu.tab.key) closeViewerTab(o.key, paneId);
                setMenu(null);
              }}
            >
              <XSquare size={14} className="shrink-0" />
              {msg.git.viewerTabs.closeOthers}
            </button>
            <button
              className={menuItemCls}
              onClick={() => {
                closeAll();
                setMenu(null);
              }}
            >
              <ListX size={14} className="shrink-0" />
              {msg.git.viewerTabs.closeAll}
            </button>
            <div className="my-1 border-t border-edge" />
            {splitItems.map(({ label, Icon, dir, newFirst }) => (
              <button
                key={label}
                className={menuItemCls}
                disabled={panesFull}
                onClick={() => {
                  splitWith(menu.tab, dir, newFirst);
                  setMenu(null);
                }}
              >
                <Icon size={14} className="shrink-0" />
                {label}
              </button>
            ))}
            <div className="my-1 border-t border-edge" />
            <button
              className={menuItemCls}
              onClick={() => {
                // doc 창은 파일 보기 전용이다 — diff 모드 탭도 그 파일로 연다.
                // 라우팅은 **그 탭의 저장소** 기준이다 — 임베디드(중첩) 저장소 파일이면 합성 id
                // (`<outer>::<rel>`)여야 한다. outer id 로 열면 바깥 레포의 같은 경로 파일을
                // 조용히 보여 주거나(더 나쁨) 읽기 실패한다. 탭 클릭(:81)·뷰어(:152)와 같은 계약.
                openDocWindow(menu.tab.repoId ?? projectId, menu.tab.target.path);
                setMenu(null);
              }}
            >
              <ExternalLink size={14} className="shrink-0" />
              {msg.git.viewerTabs.openInNewWindow}
            </button>
          </div>
        </div>
      )}
    </>
  );
}
