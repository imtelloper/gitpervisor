import type { LucideIcon } from "lucide-react";
import { useRef, useState, type ReactNode } from "react";

import { useOccludesWebview } from "../../stores/occlusion";
import { titleBarToolAnchorRect } from "../../lib/titlebar-tool-anchor";

/**
 * 타이틀바 도구 버튼 + 그 아래 고정 팝오버(SSH 패널과 같은 모양) — URL 묶음 · 즐겨찾는 파일이 쓴다.
 * 팝오버는 버튼의 형제(fixed)다: 기능 모음 그리드에서 누른 뒤 그리드가 닫혀(버튼이 숨어)도 남는다(TitleBarTools 주석).
 */
export function ToolPopoverButton({
  icon: Icon,
  label,
  title,
  dataGpv,
  className,
  children,
}: {
  icon: LucideIcon;
  label: string;
  title: string;
  dataGpv: string;
  className?: string;
  children: (close: () => void) => ReactNode;
}) {
  const btnRef = useRef<HTMLButtonElement>(null);
  const [anchor, setAnchor] = useState<{ right: number; top: number } | null>(null);
  // 내장 브라우저(네이티브 webview)는 DOM 위에 그려진다 — 열려 있는 동안 숨긴다.
  useOccludesWebview(!!anchor);
  const close = () => setAnchor(null);

  const onClick = () => {
    if (anchor) return close();
    const r = titleBarToolAnchorRect(btnRef.current);
    // 버튼 아래 가운데(폭 380의 절반), 화면 오른쪽 끝에선 8px 안으로.
    if (r) setAnchor({ right: Math.max(8, window.innerWidth - (r.left + r.width / 2) - 190), top: r.bottom + 6 });
  };

  return (
    <>
      <button
        ref={btnRef}
        onClick={onClick}
        data-gpv={dataGpv}
        title={title}
        className={`flex items-center gap-1 rounded ${
          anchor ? "bg-raised text-accent" : "text-fg-muted hover:bg-raised hover:text-fg"
        } ${className ?? "mr-2.5 px-1.5 py-0.5 text-[10px]"}`}
      >
        <Icon size={11} /> {label}
      </button>
      {anchor && (
        <>
          <div className="fixed inset-0 z-40" onClick={close} />
          <div
            data-gpv={`${dataGpv}-panel`}
            // cursor-auto·select-text: 타이틀바(<header> select-none cursor-default) 안에 DOM 으로 들어가 상속을 받는다.
            className="fixed z-50 flex w-[380px] cursor-auto flex-col gap-2 overflow-y-auto rounded-lg border border-edge bg-panel p-3 text-[12px] font-normal text-fg shadow-xl select-text"
            style={{
              right: anchor.right,
              top: anchor.top,
              maxHeight: `calc(100vh - ${anchor.top}px - 12px)`,
            }}
          >
            {children(close)}
          </div>
        </>
      )}
    </>
  );
}
