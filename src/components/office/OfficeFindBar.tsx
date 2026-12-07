// Office 찾기 줄 — 표시와 입력만 한다. 열림 · 검색어 · 결과는 각 뷰어가 가진다(DOCS/office-viewer-design.md「⑤ › 찾기 · 확대」).
// 모양과 키는 PdfFindBar 와 같게 둔다(한 앱 안에서 찾기 줄이 둘로 갈리지 않게).

import { ChevronDown, ChevronUp, X } from "lucide-react";
import { useRef, useState, type KeyboardEvent, type RefObject } from "react";
import { flushSync } from "react-dom";

import { useMessages } from "../../i18n/ui-language";
import { isMod } from "../../lib/platform";
import { TBtn } from "../diff/ImageView";

/**
 * 찾기 줄의 열림 · 검색어 · 현재 번호와 Ctrl+F(⌘F). `onRootKeyDown` 은 뷰어 루트(tabIndex={-1})에 단다 — 창 전체가 아니라
 * 그 뷰어에 포커스가 있을 때만 열려야 다른 패널의 단축키를 가로채지 않는다. `active` 는 닫혀 있으면 "" — 표시가 지워진다.
 */
export function useOfficeFind(rootRef: RefObject<HTMLElement | null>) {
  const [open, setOpen] = useState(false);
  const [query, setQueryState] = useState("");
  const [current, setCurrent] = useState(0);
  const inputRef = useRef<HTMLInputElement>(null);
  const openFind = () => {
    // 닫혀 있으면 먼저 그려야 input 이 생긴다 — 없는 요소의 focus() 는 조용히 실패한다.
    if (!open) flushSync(() => setOpen(true));
    inputRef.current?.focus();
    inputRef.current?.select();
  };
  return {
    open,
    query,
    active: open ? query : "",
    current,
    setCurrent,
    inputRef,
    setQuery: (q: string) => {
      setQueryState(q);
      setCurrent(0);
    },
    close: () => {
      setOpen(false);
      rootRef.current?.focus({ preventScroll: true });
    },
    onRootKeyDown: (e: KeyboardEvent) => {
      if (isMod(e) && !e.shiftKey && !e.altKey && e.key.toLowerCase() === "f") {
        e.preventDefault();
        e.stopPropagation();
        openFind();
      }
    },
  };
}

export interface OfficeFindBarProps {
  inputRef: RefObject<HTMLInputElement | null>;
  query: string;
  /** 0 부터, 결과가 없으면 -1 */
  current: number;
  total: number;
  /** 결과 줄 아래 한 줄 안내(xlsx 의 "불러온 행에서만 찾습니다") */
  note?: string;
  onQueryChange(query: string): void;
  onStep(dir: 1 | -1): void;
  onClose(): void;
}

export default function OfficeFindBar({ inputRef, query, current, total, note, onQueryChange, onStep, onClose }: OfficeFindBarProps) {
  const msg = useMessages();
  const t = msg.office.find;
  const count = !query.trim() ? "" : total === 0 ? t.noResults : `${current + 1} / ${total}`;
  return (
    <div
      data-office-find
      role="search"
      aria-label={t.label}
      // 좁은 칸에서는 입력칸이 줄어든다(max-w) — 고정 폭이면 왼쪽이 칸 밖으로 잘린다.
      className="absolute right-3 top-2 z-20 flex max-w-[calc(100%-1.5rem)] flex-col gap-1 rounded border border-edge bg-panel px-2 py-1 text-xs text-fg-dim shadow-lg"
    >
      <div className="flex items-center gap-1">
        <input
          ref={inputRef}
          data-office-find-input
          value={query}
          placeholder={t.placeholder}
          aria-label={t.label}
          spellCheck={false}
          onChange={(e) => onQueryChange(e.target.value)}
          onKeyDown={(e) => {
            // 한글 조합 중 Enter 는 조합 확정이다 — 여기서 넘기면 한 번 누름에 두 칸 이동한다.
            if (e.nativeEvent.isComposing) return;
            if (e.key === "Enter") {
              e.preventDefault();
              onStep(e.shiftKey ? -1 : 1);
            } else if (e.key === "Escape") {
              // 전파를 끊는다 — 모달 · 패널이 window 버블 Esc 로 닫히므로 찾기만 닫혀야 한다.
              e.preventDefault();
              e.stopPropagation();
              onClose();
            }
          }}
          className="w-44 min-w-0 rounded border border-edge bg-base px-2 py-0.5 text-fg outline-none focus:border-accent"
        />
        <span data-office-find-count aria-live="polite" className="min-w-14 text-center tabular-nums">
          {count}
        </span>
        <TBtn data-office-find-prev label={t.prev} onClick={() => onStep(-1)}>
          <ChevronUp size={13} />
        </TBtn>
        <TBtn data-office-find-next label={t.next} onClick={() => onStep(1)}>
          <ChevronDown size={13} />
        </TBtn>
        <TBtn data-office-find-close label={t.close} onClick={onClose}>
          <X size={13} />
        </TBtn>
      </div>
      {note && <div data-office-find-note className="px-0.5 text-[11px]">{note}</div>}
    </div>
  );
}
