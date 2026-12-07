import { useEffect, useRef, useState } from "react";

import { useMessages } from "../../i18n/ui-language";
import { GLOBAL_NOTES_ID } from "../../lib/ipc";
import { useDragSize } from "../../lib/use-panel-width";
import { useOccludesWebview } from "../../stores/occlusion";
import { MemoPanel } from "./MemoPanel";
import { TodoPanel } from "./TodoPanel";

type MemoPopoverTab = "memo" | "todo";
const MEMO_TAB_KEY = "gp:memo-tab";

/**
 * 전역 메모장의 알맹이("메모 | 할 일" 탭 + 그 패널) — 타이틀바 팝오버와 별도 창(DocWindow 의 MemoWindow)이 같이 쓴다.
 * 크기 · 테두리 · 닫는 방식은 껍데기 몫이다. 닫기 전에는 껍데기가 `flushRef` 를 불러야 한다(MemoPanel 의 flush 계약).
 */
export function GlobalMemoTabbedPanels({
  onClose,
  flushRef,
}: {
  onClose: () => void;
  flushRef: React.RefObject<(() => void) | null>;
}) {
  const msg = useMessages();
  const [tab, setTab] = useState<MemoPopoverTab>(() =>
    localStorage.getItem(MEMO_TAB_KEY) === "todo" ? "todo" : "memo",
  );
  function switchTab(next: MemoPopoverTab) {
    if (next === tab) return;
    // 탭 전환은 MemoPanel 을 언마운트한다 — 닫기처럼 먼저 flush 하지 않으면 마지막 500ms 입력이 버려지고 빈 메모가 남는다.
    if (tab === "memo") flushRef.current?.();
    localStorage.setItem(MEMO_TAB_KEY, next);
    setTab(next);
  }
  const tabs = (
    <div className="flex shrink-0 items-center gap-0.5">
      {(["memo", "todo"] as const).map((id) => (
        <button
          key={id}
          data-memo-tab={id}
          onClick={() => switchTab(id)}
          className={`rounded px-2 py-0.5 text-[12px] ${
            tab === id
              ? "bg-selection font-semibold text-accent"
              : "text-fg-dim hover:bg-raised hover:text-fg"
          }`}
        >
          {id === "memo" ? msg.notes.todoPanel.tabMemo : msg.notes.todoPanel.tabTodo}
        </button>
      ))}
    </div>
  );

  return tab === "memo" ? (
    <MemoPanel
      scopeId={GLOBAL_NOTES_ID}
      scopeLabel={msg.notes.globalMemo.scopeLabel}
      onClose={onClose}
      flushRef={flushRef}
      headerLead={tabs}
    />
  ) : (
    <TodoPanel headerLead={tabs} onClose={onClose} />
  );
}

/**
 * 타이틀바 "메모장" 팝오버 — 프로젝트와 무관한 전역 메모(예약 키 하나에 몰아 저장).
 *
 * fixed + 투명 백드롭 패턴(AggregateTerminals의 NewCellButton과 같다): 타이틀바는 h-8이라 그 안에 두면
 * 잘린다. 세로는 버튼 아래, 가로는 창 가운데 — 버튼 우측 정렬이면 넓힐수록 왼쪽으로만 자라 화면 한쪽에 몰렸다.
 */
export function GlobalMemoPopover({
  anchor,
  onClose,
  closeRef,
}: {
  /** 버튼 rect 에서 구한 자리 — 이 높이 아래에 붙인다 */
  anchor: { top: number };
  onClose: () => void;
  /** 부모(타이틀바 버튼)가 토글로 닫을 때 쓸 close를 심어 준다 — flush를 거치게 하기 위함. */
  closeRef?: React.RefObject<(() => void) | null>;
}) {
  const flushRef = useRef<(() => void) | null>(null);
  // 최소폭 480 = 목록 240(MemoPanel의 w-[240px]) + 편집기 최소.
  const { size, startResize } = useDragSize(
    "gp:memo-size",
    { w: 720, h: 420 },
    { w: 480, h: 300 },
  );
  // 워크스페이스의 네이티브 자식 webview(브라우저 탭)는 React DOM과 z-합성되지 않고 항상 위에
  // 그려진다 — 등록하지 않으면 브라우저가 열려 있을 때 이 팝오버가 통째로 가린다(occlusion.ts).
  useOccludesWebview(true);

  // 닫기 전에 flush — 미저장분 저장 + 빈 메모 정리(패널 언마운트에 맡기면 StrictMode가 초안을 지운다).
  function close() {
    flushRef.current?.();
    onClose();
  }

  // Esc 닫기
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") close();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // 부모 버튼의 "다시 눌러 닫기"도 이 close를 타야 한다. 마우스 클릭은 백드롭이 먼저 먹지만
  // 키보드(버튼에 포커스 후 Enter)는 버튼에 직접 닿아, 부모가 자체적으로 닫으면 flush를
  // 건너뛰어 미저장분이 날아간다.
  useEffect(() => {
    if (!closeRef) return;
    closeRef.current = close;
    return () => {
      closeRef.current = null;
    };
  });

  return (
    <>
      <div className="fixed inset-0 z-40" onClick={close} />
      <div
        // cursor-auto·select-text: 이 팝오버는 타이틀바(<header> select-none cursor-default)
        // 안에 DOM으로 들어가 상속을 받는다 — 편집기에는 상속을 끊어 준다.
        className="fixed z-50 flex cursor-auto overflow-hidden rounded-lg border border-edge bg-panel shadow-xl select-text"
        // 가운데 정렬은 transform 이 아니라 좌우 0 + auto 여백으로 한다 — transform 이 걸리면 안쪽 fixed
        // 메뉴(메모 행 우클릭)가 화면이 아니라 이 상자 기준으로 놓여 커서에서 멀리 떨어져 뜬다.
        style={{
          left: 0,
          right: 0,
          marginInline: "auto",
          top: anchor.top,
          width: size.w,
          height: size.h,
          maxWidth: "calc(100vw - 24px)",
          maxHeight: `calc(100vh - ${anchor.top}px - 12px)`,
        }}
      >
        <GlobalMemoTabbedPanels onClose={close} flushRef={flushRef} />
        {/* 크기 조절 핸들 — 좌·우·하·양쪽 아래 모서리. 가운데 정렬이라 한쪽을 끌면 반대쪽도 같이 넓어진다(useDragSize).
            stopPropagation: 드래그 시작이 백드롭 클릭(닫기)으로 새지 않게. */}
        <div
          onMouseDown={(e) => {
            e.stopPropagation();
            startResize(e, "x");
          }}
          className="absolute bottom-0 left-0 top-0 z-10 w-1.5 cursor-col-resize hover:bg-accent/50"
        />
        <div
          onMouseDown={(e) => {
            e.stopPropagation();
            startResize(e, "y");
          }}
          className="absolute bottom-0 left-0 z-10 h-1.5 w-full cursor-row-resize hover:bg-accent/50"
        />
        <div
          onMouseDown={(e) => {
            e.stopPropagation();
            startResize(e, "both");
          }}
          className="absolute bottom-0 left-0 z-20 size-3 cursor-nesw-resize hover:bg-accent/40"
        />
        {/* 오른쪽 가장자리 · 우하단 — 사람들이 먼저 잡아 보는 자리다. 위쪽 헤더(닫기 버튼) 높이는 비워 둔다. */}
        <div
          onMouseDown={(e) => {
            e.stopPropagation();
            startResize(e, "x", "right");
          }}
          className="absolute bottom-0 right-0 top-12 z-10 w-1.5 cursor-col-resize hover:bg-accent/50"
        />
        <div
          onMouseDown={(e) => {
            e.stopPropagation();
            startResize(e, "both", "right");
          }}
          className="absolute bottom-0 right-0 z-20 size-3 cursor-nwse-resize hover:bg-accent/40"
        />
      </div>
    </>
  );
}
