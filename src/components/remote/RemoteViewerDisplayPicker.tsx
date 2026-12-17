import { ChevronDown, Monitor, SquareArrowOutUpRight } from "lucide-react";
import { useEffect, useRef, useState } from "react";

import { useMessages } from "../../i18n/ui-language";
import type { RemoteDisplay } from "../../lib/ipc";
import type { DecodedRemoteDisplayThumbnail, RemoteDisplayThumbnailState } from "../../lib/remote-display-thumbnail";

function RemoteDisplayThumbnailCanvas({ image }: { image: DecodedRemoteDisplayThumbnail }) {
  const ref = useRef<HTMLCanvasElement>(null);
  useEffect(() => {
    const canvas = ref.current;
    const context = canvas?.getContext("2d");
    if (!canvas || !context) return;
    canvas.width = image.width;
    canvas.height = image.height;
    context.putImageData(new ImageData(image.rgba, image.width, image.height), 0, 0);
  }, [image]);
  return <canvas ref={ref} className="max-h-full max-w-full rounded-sm" />;
}

/**
 * 툴바의 모니터 고르기 — 누르면 원격 PC 의 모니터를 축소 화면 카드로 가로로 펼친다. 카드를 누르면 이 창이 그 모니터를 보고,
 * 카드의 [새 창]은 이 창은 그대로 둔 채 그 모니터를 새 창에서 같이 본다(같은 접속 — 승인을 다시 받지 않는다).
 * 그림은 열 때마다 새로 청한다(`onOpen`) — 지금 보는 모니터는 영상에서 줄이고, 나머지는 원격 PC 가 한 장씩 찍어 보낸다.
 */
export function RemoteViewerDisplayPicker({
  displays,
  currentDisplayId,
  thumbnails,
  onOpen,
  onSelect,
  onOpenWindow,
}: {
  displays: RemoteDisplay[];
  currentDisplayId: number;
  /** 모니터 번호 → 그림 상태. 없는 번호는 아직 청하지 않았다(모양만 그린다). */
  thumbnails: ReadonlyMap<number, RemoteDisplayThumbnailState>;
  onOpen: () => void;
  onSelect: (displayId: number) => void;
  onOpenWindow: (displayId: number, displayNumber: number) => void;
}) {
  const t = useMessages().remote.viewer;
  const [open, setOpen] = useState(false);
  const boxRef = useRef<HTMLDivElement>(null);
  const currentIndex = Math.max(0, displays.findIndex((display) => display.id === currentDisplayId));

  useEffect(() => {
    if (!open) return;
    const closeOutside = (e: MouseEvent) => {
      if (e.target instanceof Node && boxRef.current?.contains(e.target)) return;
      setOpen(false);
    };
    const closeOnEscape = (e: KeyboardEvent) => {
      if (e.key === "Escape") setOpen(false);
    };
    document.addEventListener("mousedown", closeOutside, true);
    document.addEventListener("keydown", closeOnEscape, true);
    return () => {
      document.removeEventListener("mousedown", closeOutside, true);
      document.removeEventListener("keydown", closeOnEscape, true);
    };
  }, [open]);

  return (
    <div ref={boxRef} className="relative mr-1 shrink-0">
      <button
        type="button"
        data-gpv="remote-viewer-display-picker"
        aria-haspopup="true"
        aria-expanded={open}
        title={t.displayPickerTitle}
        // 포커스를 canvas 에 둔다 — 원격으로 가는 키를 툴바가 가로채지 않게(다른 툴바 버튼과 같다)
        onMouseDown={(e) => e.preventDefault()}
        onClick={() => {
          if (!open) onOpen();
          setOpen(!open);
        }}
        className="flex h-6 items-center gap-1.5 rounded-md border border-edge bg-base pl-2 pr-1.5 text-[11px] text-fg transition-colors hover:border-fg-dim focus-visible:border-accent focus-visible:outline-none"
      >
        <Monitor size={12} className="shrink-0 text-fg-muted" aria-hidden />
        <span className="max-2xl:hidden">{t.displayOption(currentIndex + 1, displays[currentIndex])}</span>
        <ChevronDown size={12} className="shrink-0 text-fg-muted" aria-hidden />
      </button>
      {open && (
        <div
          data-gpv="remote-viewer-display-cards"
          role="listbox"
          aria-label={t.displayLabel}
          className="absolute left-0 top-full z-50 mt-1.5 flex max-w-[90vw] gap-2 overflow-x-auto rounded-lg border border-edge bg-panel p-2 shadow-lg"
        >
          {displays.map((display, index) => {
            const showing = display.id === currentDisplayId;
            const picture = thumbnails.get(display.id);
            return (
              <div key={display.id} className="relative shrink-0">
              <button
                type="button"
                role="option"
                aria-selected={showing}
                data-gpv="remote-viewer-display-card"
                data-display-id={display.id}
                data-picture={picture?.kind ?? "none"}
                onMouseDown={(e) => e.preventDefault()}
                onClick={() => {
                  setOpen(false);
                  if (!showing) onSelect(display.id);
                }}
                className={`flex w-44 shrink-0 flex-col gap-1.5 rounded-md border p-1.5 text-left transition-colors focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-accent ${
                  showing ? "border-accent bg-accent/10" : "border-edge hover:border-fg-dim hover:bg-raised"
                }`}
              >
                <span className="flex h-24 items-center justify-center overflow-hidden rounded-sm bg-base">
                  {picture?.kind === "image" ? (
                    <RemoteDisplayThumbnailCanvas image={picture.image} />
                  ) : (
                    <span className={`flex flex-col items-center gap-1 text-fg-dim ${picture?.kind === "loading" ? "animate-pulse" : ""}`}>
                      <Monitor size={28} strokeWidth={1.25} aria-hidden />
                      {picture?.kind !== "loading" && <span className="text-[10px]">{t.displayCardNoPicture}</span>}
                    </span>
                  )}
                </span>
                <span className="flex items-center gap-1.5 px-0.5 text-[11px] leading-tight text-fg">
                  <span className="min-w-0 flex-1 truncate">{t.displayOption(index + 1, display)}</span>
                  {showing && <span className="shrink-0 rounded-sm bg-accent px-1 text-[10px] text-on-accent">{t.displayCardShowing}</span>}
                </span>
              </button>
              {!showing && (
                <button
                  type="button"
                  data-gpv="remote-viewer-display-new-window"
                  data-display-id={display.id}
                  title={t.displayCardNewWindowTitle}
                  onMouseDown={(e) => e.preventDefault()}
                  onClick={() => {
                    setOpen(false);
                    onOpenWindow(display.id, index + 1);
                  }}
                  className="absolute right-2.5 top-2.5 flex items-center gap-1 rounded-sm bg-black/70 px-1.5 py-0.5 text-[10px] text-white hover:bg-black/85 focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-accent"
                >
                  <SquareArrowOutUpRight size={11} aria-hidden />
                  {t.displayCardNewWindow}
                </button>
              )}
              </div>
            );
          })}
        </div>
      )}
    </div>
  );
}
