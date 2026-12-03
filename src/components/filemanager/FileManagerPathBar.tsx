import { ChevronRight } from "lucide-react";
import { useEffect, useRef, useState } from "react";

import { useMessages } from "../../i18n/ui-language";
import { type FmPathStyle, fmCrumbs, fmNormalize } from "../../lib/fm-paths";

/** 경로 표시줄 — 조각 클릭 = 그 폴더로, 빈 곳 클릭 = 글자 입력(붙여넣기 · Enter 이동 · Esc 취소). */
export function FileManagerPathBar({
  style,
  path,
  onGo,
}: {
  style: FmPathStyle;
  path: string;
  onGo: (path: string) => void;
}) {
  const t = useMessages().fileManager.pane;
  const [editing, setEditing] = useState(false);
  const [text, setText] = useState(path);
  const inputRef = useRef<HTMLInputElement | null>(null);

  useEffect(() => {
    if (!editing) setText(path);
  }, [path, editing]);
  useEffect(() => {
    if (editing) inputRef.current?.select();
  }, [editing]);

  if (editing) {
    const submit = () => {
      setEditing(false);
      const target = fmNormalize(style, text.trim());
      if (target !== "" && target !== path) onGo(target);
    };
    return (
      <input
        ref={inputRef}
        autoFocus
        aria-label={t.pathInput}
        title={t.pathInput}
        value={text}
        spellCheck={false}
        onChange={(e) => setText(e.target.value)}
        onBlur={() => setEditing(false)}
        onKeyDown={(e) => {
          e.stopPropagation();
          if (e.key === "Enter") submit();
          else if (e.key === "Escape") setEditing(false);
        }}
        className="h-6 min-w-0 flex-1 rounded border border-accent bg-base px-2 font-mono text-[12px] outline-none"
      />
    );
  }

  const crumbs = fmCrumbs(style, path);
  return (
    <div
      data-gpv="fm-pathbar"
      title={t.pathEdit}
      onClick={() => setEditing(true)}
      className="flex h-6 min-w-0 flex-1 cursor-text items-center overflow-hidden rounded border border-edge bg-base px-1 text-[12px]"
    >
      {/* 긴 경로는 뒤쪽(현재 폴더)이 보여야 한다 — row-reverse 라 넘치면 왼쪽이 잘린다. mr-auto: 넘치지 않을 때는
          왼쪽에 붙인다(없으면 짧은 경로 "/" 가 칸 오른쪽 끝에 혼자 떠 빈 칸처럼 보였다). */}
      <div className="flex min-w-0 flex-1 flex-row-reverse items-center overflow-hidden">
        <div className="mr-auto flex shrink-0 items-center">
          {crumbs.map((c, i) => (
            <span key={c.path} className="flex items-center">
              {i > 0 && <ChevronRight size={11} className="shrink-0 text-fg-dim" aria-hidden />}
              <button
                onClick={(e) => {
                  e.stopPropagation();
                  onGo(c.path);
                }}
                className="whitespace-nowrap rounded px-1 hover:bg-raised"
              >
                {c.label}
              </button>
            </span>
          ))}
        </div>
      </div>
    </div>
  );
}
