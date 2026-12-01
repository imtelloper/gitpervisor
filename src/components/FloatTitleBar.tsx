import { getCurrentWindow } from "@tauri-apps/api/window";
import { useEffect, useState } from "react";

import { useMessages } from "../i18n/ui-language";

const win = getCurrentWindow();

/** 플로팅 창의 커스텀 타이틀바 — 드래그 영역 + 창 컨트롤(최소화/최대화/닫기).
 *  badge는 창 종류 표시(기본 "터미널" — 기존 사용처 무영향, 리소스 모니터는 "모니터").
 *  actions는 창 컨트롤 왼쪽에 붙는 창 전용 버튼 자리(되돌리기 등) — 생략하면 무영향.
 *  center는 창 정중앙 자리(메인 TitleBar의 가운데 도구 줄과 같은 위치) — 생략하면 빈 칸. */
export function FloatTitleBar({
  title,
  badge,
  actions,
  center,
}: {
  title: string;
  badge?: string;
  actions?: React.ReactNode;
  center?: React.ReactNode;
}) {
  const msg = useMessages();
  return (
    // center가 있으면 메인 TitleBar와 같은 3칸 그리드(1fr | auto | 1fr) — 양옆이 같은 폭이라 center가 창 정중앙에 온다(양옆에
    // min-w-0을 주면 가운데로 넘친다 — TitleBar 주석). 없으면 예전 그대로 한 줄 flex — 좁은 플로팅 창에서 긴 제목이 줄어야
    // 창 버튼이 밀려나지 않는다.
    <header
      data-tauri-drag-region
      className={`relative h-8 shrink-0 cursor-default items-center border-b border-edge bg-panel select-none ${
        center ? "grid grid-cols-[1fr_auto_1fr]" : "flex"
      }`}
    >
      <div data-tauri-drag-region className={`flex h-full items-center gap-1.5 pl-3 ${center ? "" : "min-w-0"}`}>
        <img
          src="/logo.png"
          alt=""
          draggable={false}
          className="h-[16px] w-[16px] rounded-[5px]"
        />
        <span className="truncate text-xs font-semibold tracking-wide text-fg">
          {title}
        </span>
        <span className="rounded bg-raised px-1.5 py-0.5 text-[10px] text-fg-dim">
          {badge ?? msg.app.floatTitleBar.terminalBadge}
        </span>
      </div>

      {center && (
        <div data-tauri-drag-region className="flex h-full items-center">
          {center}
        </div>
      )}

      <div data-tauri-drag-region className={`flex h-full items-center justify-end ${center ? "" : "flex-1"}`}>
        {actions}

        <div className="flex h-full shrink-0">
          <CtlButton onClick={() => void win.minimize()} title={msg.app.windowControls.minimize}>
            <Glyph>
              <line x1="1" y1="5.5" x2="10" y2="5.5" />
            </Glyph>
          </CtlButton>
          <MaxRestoreButton />
          <CtlButton onClick={() => void win.close()} title={msg.app.windowControls.close} danger>
            <Glyph>
              <path d="M1.5 1.5 L9.5 9.5 M9.5 1.5 L1.5 9.5" />
            </Glyph>
          </CtlButton>
        </div>
      </div>
    </header>
  );
}

function MaxRestoreButton() {
  const msg = useMessages();
  const [maximized, setMaximized] = useState(false);
  useEffect(() => {
    let unlisten: (() => void) | undefined;
    void win.isMaximized().then(setMaximized);
    void win
      .onResized(() => void win.isMaximized().then(setMaximized))
      .then((u) => {
        unlisten = u;
      });
    return () => unlisten?.();
  }, []);

  return (
    <CtlButton
      onClick={() => void win.toggleMaximize()}
      title={maximized ? msg.app.windowControls.restore : msg.app.windowControls.maximize}
    >
      {maximized ? (
        <Glyph>
          <rect x="1" y="3" width="7" height="7" rx="0.5" />
          <path d="M3.2 3 V1.5 A0.5 0.5 0 0 1 3.7 1 H9.5 A0.5 0.5 0 0 1 10 1.5 V7.3 A0.5 0.5 0 0 1 9.5 7.8 H8" />
        </Glyph>
      ) : (
        <Glyph>
          <rect x="1" y="1" width="9" height="9" rx="0.5" />
        </Glyph>
      )}
    </CtlButton>
  );
}

function Glyph({ children }: { children: React.ReactNode }) {
  return (
    <svg
      width="11"
      height="11"
      viewBox="0 0 11 11"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.1"
      aria-hidden
    >
      {children}
    </svg>
  );
}

function CtlButton({
  onClick,
  title,
  danger,
  children,
}: {
  onClick: () => void;
  title: string;
  danger?: boolean;
  children: React.ReactNode;
}) {
  return (
    <button
      onClick={onClick}
      title={title}
      className={`flex h-full w-[40px] items-center justify-center text-fg-muted transition-colors ${
        danger
          ? "hover:bg-[#e81123] hover:text-white"
          : "hover:bg-raised hover:text-fg"
      }`}
    >
      {children}
    </button>
  );
}
