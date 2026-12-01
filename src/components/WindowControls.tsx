// 커스텀 타이틀바의 창 버튼(최소화 · 최대화/복원 · 닫기) — 메인 타이틀바와 원격 뷰어 창이 같이 쓴다.
import { getCurrentWindow } from "@tauri-apps/api/window";
import { useEffect, useState } from "react";

import { useMessages } from "../i18n/ui-language";

const appWindow = getCurrentWindow();

/** `onClose` 가 없으면 창을 그냥 닫는다 — 뷰어 창은 접속 정리를 거치는 자기 닫기 커맨드를 넘긴다. */
export function WindowControls({ onClose }: { onClose?: () => void }) {
  const msg = useMessages();
  return (
    <div className="flex h-full shrink-0">
      <CtlButton onClick={() => void appWindow.minimize()} title={msg.app.windowControls.minimize}>
        <Glyph>
          <line x1="1" y1="5.5" x2="10" y2="5.5" />
        </Glyph>
      </CtlButton>
      <MaxRestoreButton />
      <CtlButton onClick={onClose ?? (() => void appWindow.close())} title={msg.app.windowControls.close} danger>
        <Glyph>
          <path d="M1.5 1.5 L9.5 9.5 M9.5 1.5 L1.5 9.5" />
        </Glyph>
      </CtlButton>
    </div>
  );
}

function MaxRestoreButton() {
  const msg = useMessages();
  const [maximized, setMaximized] = useState(false);

  // 창 이벤트(onResized) 대신 DOM resize 를 듣는다 — 뷰어 창은 이벤트 권한을 받지 않는다(capabilities/remote-viewer.json).
  useEffect(() => {
    const refresh = () => void appWindow.isMaximized().then(setMaximized);
    refresh();
    window.addEventListener("resize", refresh);
    return () => window.removeEventListener("resize", refresh);
  }, []);

  return (
    <CtlButton
      onClick={() => void appWindow.toggleMaximize()}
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
    <svg width="11" height="11" viewBox="0 0 11 11" fill="none" stroke="currentColor" strokeWidth="1.1" aria-hidden>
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
      className={`flex h-full w-[44px] items-center justify-center text-fg-muted transition-colors ${
        danger ? "hover:bg-[#e81123] hover:text-white" : "hover:bg-raised hover:text-fg"
      }`}
    >
      {children}
    </button>
  );
}
