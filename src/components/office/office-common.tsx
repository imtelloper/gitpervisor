// 세 Office 보기(XlsxView · DocxView · PptxView)가 같이 쓰는 조각 — 그림 캐시, 자리 표시 상자, 로딩·오류 화면, 커밋 보기 전환,
// [외부 앱으로 열기]. 계약은 DOCS/office-viewer-design.md「⑤ 보기 보완」.

import { ExternalLink, FileQuestion, FileWarning, ImageOff } from "lucide-react";
import { useCallback, useEffect, useMemo, useState, type CSSProperties, type ReactNode } from "react";

import { useMessages } from "../../i18n/ui-language";
import { docxImageDrawable } from "../../lib/docx-render-style";
import { errorMessage, ipc, isIpcError, type OfficeRev } from "../../lib/ipc";
import { pptxCropStyle } from "../../lib/pptx-render-style";
import { useUi } from "../../stores/ui";
import { EmptyState } from "../common/EmptyState";

export const OFFICE_TOOLBAR_CLS = "flex h-8 shrink-0 items-center gap-2 border-b border-edge bg-panel px-2 text-xs";
const PLACEHOLDER_GREY = "#9a9a9a";

/** 뷰어 props 의 rev 와 [이 커밋 | 이전] 상태 → IPC 인자. 커밋 보기가 아니면 빈 객체(작업 폴더 파일). */
export function officeRevArgs(rev: string | undefined, parent: boolean): OfficeRev {
  return rev ? { rev, revParent: parent || undefined } : {};
}

type MediaState = { status: "loading" } | { status: "ready"; url: string } | { status: "failed"; error: string };

/** 문서 하나의 그림 캐시 — 마스터 로고처럼 여러 번 나오는 부품을 한 번만 가져온다. 문서가 바뀌면 통째로 버린다. */
export interface OfficeMediaBag {
  parts: Map<string, MediaState>;
  made: string[];
  alive: boolean;
}

/** mime 만 보고 그릴 수 있는 그림인지 — docx 판정을 그대로 쓴다(그쪽은 data 가 비었는지도 보므로 부품 경로를 넘긴다). */
export function officeMediaDrawable(part: string, mime: string): boolean {
  return docxImageDrawable({ mime, data: part });
}

export function useOfficeMedia(projectId: string, path: string, rev: OfficeRev, docKey: unknown) {
  const [, setTick] = useState(0);
  // docKey 는 값으로 쓰지 않는다 — 다시 읽어 내용이 바뀌었으면(react-query 가 같은 내용은 같은 참조로 둔다) 캐시를 새로 만드는 열쇠다.
  const bag = useMemo<OfficeMediaBag>(
    () => ({ parts: new Map(), made: [], alive: true }),
    [projectId, path, rev.rev, rev.revParent, docKey],
  );
  useEffect(() => {
    bag.alive = true;
    return () => {
      bag.alive = false;
      for (const u of bag.made) URL.revokeObjectURL(u);
      bag.made.length = 0;
      bag.parts.clear();
    };
  }, [bag]);
  const { rev: revSha, revParent } = rev;
  const need = useCallback(
    (part: string, mime: string) => {
      if (bag.parts.has(part)) return;
      bag.parts.set(part, { status: "loading" });
      ipc.officeReadMedia(projectId, path, part, { rev: revSha, revParent }).then(
        (buf) => {
          if (!bag.alive) return;
          const url = URL.createObjectURL(new Blob([buf], { type: mime }));
          bag.made.push(url);
          bag.parts.set(part, { status: "ready", url });
          setTick((n) => n + 1);
        },
        (e) => {
          if (!bag.alive) return;
          bag.parts.set(part, { status: "failed", error: errorMessage(e) });
          setTick((n) => n + 1);
        },
      );
    },
    [bag, projectId, path, revSha, revParent],
  );
  return { bag, need };
}

export function officePlaceholderBox(label: ReactNode, title?: string): ReactNode {
  return (
    <div
      title={title}
      data-office-find-skip
      className="absolute inset-0 flex items-center justify-center overflow-hidden text-center"
      style={{ border: `1px dashed ${PLACEHOLDER_GREY}`, color: "#777", fontSize: 14, background: "rgba(0,0,0,0.03)" }}
    >
      {label}
    </div>
  );
}

/** 부품 그림 하나 — 감싼 상자를 채운다. 가져오는 동안·실패·못 그리는 형식은 점선 자리 표시 상자. */
export function OfficeMediaBox({
  part,
  mime,
  crop,
  bag,
  quiet,
  style,
}: {
  part: string;
  mime: string;
  crop?: { l: number; t: number; r: number; b: number };
  bag: OfficeMediaBag;
  /** 배경 — 가져오는 동안·실패해도 자리 표시 상자를 그리지 않는다(슬라이드 전체가 점선이 된다) */
  quiet?: boolean;
  style?: CSSProperties;
}) {
  const t = useMessages().office.common;
  const st = officeMediaDrawable(part, mime) ? bag.parts.get(part) : undefined;
  if (st?.status === "ready") {
    return (
      <div className="absolute inset-0 overflow-hidden" style={style}>
        <img src={st.url} alt="" draggable={false} className="absolute max-w-none" style={pptxCropStyle(crop)} />
      </div>
    );
  }
  if (quiet) return null;
  const title = st?.status === "failed" ? t.imageLoadFailed(st.error) : st?.status === "loading" ? undefined : t.imageUnavailable;
  return officePlaceholderBox(<ImageOff size={20} />, title);
}

/** 커밋 보기의 [이 커밋 | 이전] — 이전 = 부모 커밋의 파일. */
export function OfficeRevToggle({ parent, onChange }: { parent: boolean; onChange: (parent: boolean) => void }) {
  const t = useMessages().office.common;
  const cls = (on: boolean) => `px-2 leading-5 ${on ? "bg-raised text-fg" : "text-fg-dim hover:text-fg"}`;
  return (
    <div role="group" aria-label={t.revGroup} className="flex shrink-0 overflow-hidden rounded border border-edge">
      <button aria-pressed={!parent} title={t.revThisTitle} onClick={() => onChange(false)} className={cls(!parent)}>
        {t.revThis}
      </button>
      <button
        aria-pressed={parent}
        title={t.revParentTitle}
        onClick={() => onChange(true)}
        className={`border-l border-edge ${cls(parent)}`}
      >
        {t.revParent}
      </button>
    </div>
  );
}

/** [외부 앱으로 열기] — 커밋 보기에서도 여는 건 작업 트리의 현재 파일이라 그렇다고 툴팁으로 알린다. */
export function OfficeOpenButton({ projectId, path, rev }: { projectId: string; path: string; rev?: string }) {
  const msg = useMessages();
  const pushToast = useUi((s) => s.pushToast);
  return (
    <button
      onClick={() => void ipc.runExecutable(projectId, path).catch((e) => pushToast("error", errorMessage(e)))}
      title={rev ? msg.office.common.openExternallyCommitTitle : undefined}
      className="flex shrink-0 items-center gap-1 rounded border border-edge px-2 py-0.5 text-fg-muted hover:bg-raised hover:text-fg"
    >
      <ExternalLink size={12} /> {msg.git.diff.openExternally}
    </button>
  );
}

/**
 * 데이터가 아직 없을 때의 화면 — 읽는 중 / 오류(+ 외부 앱으로 열기) / 그 버전에 파일이 없음.
 * 커밋 보기면 도구 줄의 [이 커밋 | 이전] 을 남긴다 — 한쪽에 파일이 없을 때 다른 쪽으로 넘어갈 길이 있어야 한다.
 */
export function OfficeStatus({
  isError,
  error,
  loadingTitle,
  failedTitle,
  openButton,
  revToggle,
}: {
  isError: boolean;
  error: unknown;
  loadingTitle: string;
  failedTitle: string;
  openButton: ReactNode;
  revToggle?: ReactNode;
}) {
  const t = useMessages().office.common;
  const body = !isError ? (
    <EmptyState title={loadingTitle} />
  ) : isIpcError(error) && error.code === "NOT_FOUND" && revToggle ? (
    <EmptyState icon={FileQuestion} title={t.notInRev} />
  ) : (
    <EmptyState icon={FileWarning} title={failedTitle} desc={errorMessage(error)} action={openButton} />
  );
  if (!revToggle) return body;
  return (
    <div className="flex h-full min-w-0 flex-col bg-base">
      <div className={OFFICE_TOOLBAR_CLS}>{revToggle}</div>
      <div className="min-h-0 flex-1">{body}</div>
    </div>
  );
}
