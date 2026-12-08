// xlsx 보기 — 시트 하나를 "종이"(흰 바탕·검은 글자)로 그린다. 계산은 lib/xlsx-grid-layout.ts, 계약·규칙은
// DOCS/office-viewer-design.md. 표(table) 대신 절대 위치 div 로 보이는 범위만 그린다 — 행 5,000 × 열 256 을 통째로
// DOM 에 올리면 스크롤이 멈춘다.

import { keepPreviousData, useInfiniteQuery, useQueryClient } from "@tanstack/react-query";
import { RefreshCw } from "lucide-react";
import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
  type CSSProperties,
  type KeyboardEvent as ReactKeyboardEvent,
  type PointerEvent as ReactPointerEvent,
  type ReactNode,
} from "react";
import { flushSync } from "react-dom";

import { useMessages } from "../../i18n/ui-language";
import { copyFailMessage, copyText } from "../../lib/clipboard";
import {
  errorMessage,
  ipc,
  isIpcError,
  type XlsxBorder,
  type XlsxCell,
  type XlsxCellStyle,
  type XlsxSheetView,
} from "../../lib/ipc";
import { officeFindClamp, officeFindStep, officeZoomStep } from "../../lib/office-find";
import { isMod, modLabel } from "../../lib/platform";
import {
  xlsxCellOriginalText,
  xlsxEditorInitialText,
  xlsxPendingCellKey,
  xlsxPendingClear,
  xlsxPendingCount,
  xlsxPendingDocKey,
  xlsxPendingGet,
  xlsxPendingSet,
  xlsxPendingSubscribe,
  xlsxPendingToEdits,
} from "../../lib/xlsx-pending-edits";
import {
  xlsxCellAddress,
  xlsxCellLowerBound,
  xlsxColumnEdgeAt,
  xlsxColumnName,
  xlsxFindCell,
  xlsxFindCells,
  xlsxHAlign,
  xlsxIndexAt,
  xlsxLoadedRowEnd,
  xlsxMergeAt,
  xlsxMergeChunks,
  xlsxMergesInRange,
  xlsxOffsets,
  xlsxOverflowEnd,
  xlsxOverflows,
  xlsxRect,
  xlsxRevealScroll,
  xlsxRowSizes,
  xlsxStepSelection,
  xlsxVisibleRange,
} from "../../lib/xlsx-grid-layout";
import { useUi } from "../../stores/ui";
import { EmptyState } from "../common/EmptyState";
import {
  OFFICE_TOOLBAR_CLS,
  OfficeMediaBox,
  officeMediaDrawable,
  OfficeOpenButton,
  officePlaceholderBox,
  officeRevArgs,
  OfficeRevToggle,
  OfficeStatus,
  useOfficeMedia,
  type OfficeMediaBag,
} from "./office-common";
import OfficeChartView from "./OfficeChartView";
import OfficeFindBar, { useOfficeFind } from "./OfficeFindBar";
import { OfficeZoomControls, useOfficeCtrlWheelZoom } from "./OfficeZoomControls";

const HEADER_W = 44;
const HEADER_H = 20;
const OVERSCAN_ROWS = 6;
const OVERSCAN_COLS = 2;
const DEFAULT_FONT_PT = 11;
const GRID_LINE = "#e2e2e2";
/** 보이는 끝이 불러온 끝에서 이만큼 안으로 들어오면 다음 조각을 부른다. */
const NEAR_END_ROWS = 200;
/** 열 머리 경계를 잡는 폭(±px)과 끌어서 줄일 수 있는 최소 열 너비. */
const COL_EDGE_TOL = 3;
const MIN_COL_W = 20;

interface CellPos {
  r: number;
  c: number;
}

interface VisibleRange {
  r0: number;
  r1: number;
  c0: number;
  c1: number;
}

function borderCss(b: XlsxBorder | undefined): string | undefined {
  // double 은 3px 이 안 되면 두 줄로 안 보인다.
  return b && `${b.line === "double" ? 3 : b.width}px ${b.line} ${b.color}`;
}

const SHEET_FONT_FAMILY = "Calibri, Arial, sans-serif";
const CELL_PAD_X = 3;

let measureCtx: CanvasRenderingContext2D | null = null;
const textWidthCache = new Map<string, number>();
/** 글자 폭(px) — 숫자 셀이 칸에 들어가는지 볼 때만 쓴다. 보이는 칸만 재므로 캐시는 넘치면 통째로 비운다. */
function sheetTextWidth(text: string, font: string): number {
  const key = `${font}|${text}`;
  const hit = textWidthCache.get(key);
  if (hit !== undefined) return hit;
  measureCtx ??= document.createElement("canvas").getContext("2d");
  if (!measureCtx) return 0; // 캔버스를 못 쓰면 잴 수 없다 — "들어간다"로 보고 값을 그대로 보여 준다
  measureCtx.font = font;
  const w = measureCtx.measureText(text).width;
  if (textWidthCache.size > 5000) textWidthCache.clear();
  textWidthCache.set(key, w);
  return w;
}

function sheetFontOf(style: XlsxCellStyle | undefined): { px: number; family: string; css: string } {
  const px = ((style?.fontSize ?? DEFAULT_FONT_PT) * 96) / 72;
  const family = style?.fontName ? `"${style.fontName.replace(/"/g, "")}", ${SHEET_FONT_FAMILY}` : SHEET_FONT_FAMILY;
  return { px, family, css: `${style?.italic ? "italic " : ""}${style?.bold ? 700 : 400} ${px}px ${family}` };
}

const JUSTIFY = { left: "flex-start", center: "center", right: "flex-end" } as const;
const ALIGN_ITEMS = { top: "flex-start", middle: "center", bottom: "flex-end" } as const;
const ARROW_STEP: Readonly<Record<string, readonly [-1 | 0 | 1, -1 | 0 | 1]>> = {
  ArrowUp: [-1, 0],
  ArrowDown: [1, 0],
  ArrowLeft: [0, -1],
  ArrowRight: [0, 1],
};

/**
 * 저장 안 한 편집 칸 — 친 글자를 그대로(숫자처럼 보여도 왼쪽 정렬 — 아직 해석 전이다), 왼쪽 위 모서리에 삼각형.
 * z-[1] 로 원래 칸의 글자(z-[1], DOM 앞쪽) 위를 덮는다. 오른쪽 · 아래 1px 은 눈금선 자리라 남긴다.
 */
function pendingCellBox(
  key: string,
  rect: { x: number; y: number; w: number; h: number },
  text: string,
  style: XlsxCellStyle | undefined,
): ReactNode {
  const font = sheetFontOf(style);
  return (
    <div
      key={key}
      className="absolute z-[1] flex overflow-hidden px-[3px] leading-[1.2]"
      style={{
        left: rect.x,
        top: rect.y,
        width: Math.max(0, rect.w - 1),
        height: Math.max(0, rect.h - 1),
        background: style?.bg ?? "#fff",
        alignItems: ALIGN_ITEMS[style?.vAlign ?? "bottom"],
        whiteSpace: style?.wrap ? "pre-wrap" : "pre",
        overflowWrap: style?.wrap ? "anywhere" : undefined,
        fontSize: font.px,
        fontFamily: style?.fontName ? font.family : undefined,
        fontWeight: style?.bold ? 700 : undefined,
        fontStyle: style?.italic ? "italic" : undefined,
        color: style?.color,
      }}
    >
      {text}
      <span
        className="absolute top-0 left-0"
        style={{ borderTop: "6px solid var(--color-accent)", borderRight: "6px solid transparent" }}
      />
    </div>
  );
}

/** 셀 하나 — 바깥 div 는 칸(배경·테두리), 안쪽은 글자. 글자는 넘칠 때 칸보다 넓어지고 z-index 로 옆 칸 배경 위에 그린다. */
function cellBox(
  key: string,
  rect: { x: number; y: number; w: number; h: number },
  cell: XlsxCell | undefined,
  style: XlsxCellStyle | undefined,
  textW: number,
  fillWhite: boolean,
): ReactNode {
  const box: CSSProperties = {
    left: rect.x,
    top: rect.y,
    width: rect.w,
    height: rect.h,
    background: style?.bg ?? (fillWhite ? "#fff" : undefined),
    borderTop: borderCss(style?.borderTop),
    borderRight: borderCss(style?.borderRight),
    borderBottom: borderCss(style?.borderBottom),
    borderLeft: borderCss(style?.borderLeft),
  };
  // 조건부 서식 데이터 막대 — 칸 배경 위 · 글자(z-[1]) 아래에 왼쪽부터 옅게.
  const bar = cell?.bar && (
    <div
      className="absolute left-0"
      style={{ top: 2, bottom: 2, width: `${Math.max(0, Math.min(100, cell.bar.pct))}%`, background: cell.bar.color, opacity: 0.4 }}
    />
  );
  // 이 앱에서 넣은 수식은 Excel 이 열어 계산하기 전까지 결과가 없다 — 빈칸으로 두면 지워진 것처럼 보여 수식 글자를 흐리게 보인다.
  const uncalculated = cell?.v === "" && cell.f !== undefined;
  const shown = uncalculated ? `=${cell.f}` : (cell?.v ?? "");
  if (!cell || shown === "") {
    return (
      <div key={key} className="absolute" style={box}>
        {bar}
      </div>
    );
  }
  const align = xlsxHAlign(cell, style);
  const font = sheetFontOf(style);
  const fontPx = font.px;
  const fontFamily = font.family;
  // 칸에 안 들어가는 숫자·날짜는 엑셀처럼 ### 로 — 잘린 채 두면 "026-01-01" 처럼 **다른 값으로 읽힌다**(2026-12-07 실측).
  // 실제 값은 툴팁과 위쪽 내용 줄에서 본다.
  const tooWide = cell.k === "n" && !style?.wrap && sheetTextWidth(cell.v, font.css) > rect.w - CELL_PAD_X * 2;
  const deco = [style?.underline && "underline", style?.strike && "line-through"].filter(Boolean).join(" ");
  const text: CSSProperties = {
    width: textW,
    height: "100%",
    justifyContent: JUSTIFY[align],
    alignItems: ALIGN_ITEMS[style?.vAlign ?? "bottom"],
    textAlign: align,
    whiteSpace: style?.wrap ? "pre-wrap" : "pre",
    overflowWrap: style?.wrap ? "anywhere" : undefined,
    fontSize: fontPx,
    fontFamily: style?.fontName ? fontFamily : undefined,
    fontWeight: style?.bold ? 700 : undefined,
    fontStyle: style?.italic ? "italic" : undefined,
    textDecoration: deco || undefined,
    color: uncalculated ? "#888" : style?.color,
  };
  return (
    <div key={key} className="absolute" style={box}>
      {bar}
      <div
        className="absolute top-0 left-0 z-[1] flex overflow-hidden px-[3px] leading-[1.2]"
        style={text}
        title={tooWide ? cell.v : undefined}
      >
        <span className={style?.wrap ? "max-w-full" : undefined}>{tooWide ? "#".repeat(32) : shown}</span>
      </div>
    </div>
  );
}

export default function XlsxView({ projectId, path, rev }: { projectId: string; path: string; rev?: string }) {
  const msg = useMessages();
  const t = msg.office.xlsx;
  const tc = msg.office.common;
  const pushToast = useUi((s) => s.pushToast);
  const [sheetIndex, setSheetIndex] = useState(0);
  const [revParent, setRevParent] = useState(false);
  const [sel, setSel] = useState<CellPos | null>(null);
  const revArgs = officeRevArgs(rev, revParent);
  // 행은 조각(최대 5,000행)으로 나눠 읽어 이어 붙인다 — 시트 · 파일 · 버전이 바뀌면 키가 바뀌어 처음 조각부터.
  // 파일은 밖(엑셀 저장·git checkout)에서 바뀐다 — 창이 다시 포커스되면 다시 읽는다. 커밋은 안 변하니 커밋 보기는 빼고.
  const q = useInfiniteQuery({
    queryKey: ["xlsx-sheet", projectId, path, sheetIndex, rev ?? null, revParent],
    queryFn: ({ pageParam }) => ipc.xlsxReadSheet(projectId, path, sheetIndex, pageParam, revArgs),
    initialPageParam: 0,
    getNextPageParam: (last) => last.nextRowStart,
    refetchOnWindowFocus: !rev,
    placeholderData: keepPreviousData,
  });
  const firstPage = q.data?.pages[0];
  const view = useMemo(() => (q.data ? xlsxMergeChunks(q.data.pages) : undefined), [q.data]);
  // 행 높이 · 행 수는 첫 조각에만 있고 시트 전체 몫이다 — 조각이 붙어도 다시 셀 필요가 없다.
  const rowY = useMemo(() => (firstPage ? xlsxOffsets(xlsxRowSizes(firstPage)) : null), [firstPage]);
  const rowCells = useMemo(() => new Map((view?.rows ?? []).map((row) => [row.r, row.cells])), [view]);
  // 그림 · 차트도 첫 조각에만 있으니 캐시 열쇠도 첫 조각이다.
  const { bag, need } = useOfficeMedia(projectId, path, revArgs, firstPage);

  // 저장 안 한 편집 — 커밋 보기는 같은 경로라도 작업 트리 편집을 보여 주지 않는다.
  const qc = useQueryClient();
  const docKey = xlsxPendingDocKey(projectId, path);
  const pendingDoc = useSyncExternalStore(xlsxPendingSubscribe, () => xlsxPendingGet(docKey));
  const pendingTotal = rev ? 0 : xlsxPendingCount(pendingDoc);
  const [saving, setSaving] = useState(false);
  // Ctrl+S 연타 · 단추 연타가 같은 렌더 안에서 두 번 들어와도 한 번만 보낸다(state 는 다음 렌더에야 보인다).
  const savingRef = useRef(false);

  const { hasNextPage, isFetchingNextPage, isFetchNextPageError, fetchNextPage } = q;
  // 실패한 조각은 자동으로 다시 부르지 않는다(같은 실패를 스크롤마다 되풀이한다) — [새로 고침]이 다시 읽는다.
  const fetchMore = useCallback(() => {
    if (hasNextPage && !isFetchingNextPage && !isFetchNextPageError) void fetchNextPage();
  }, [hasNextPage, isFetchingNextPage, isFetchNextPageError, fetchNextPage]);

  const rootRef = useRef<HTMLDivElement>(null);
  const find = useOfficeFind(rootRef);
  // 확대는 100% 기준. 그리드가 배율을 알고 보이는 범위 · 끌기 · 클릭 좌표를 나눠 계산한다.
  const [zoom, setZoom] = useState(100);
  const zoomStep = (d: 1 | -1) => setZoom((z) => officeZoomStep(z, d));
  useOfficeCtrlWheelZoom(rootRef, !!view && !!rowY, zoomStep);
  // 찾기는 불러온 셀에서만 — 시트 · 버전이 바뀌거나 조각이 붙으면 view 가 바뀌어 다시 찾는다.
  const findHits = useMemo(() => (view ? xlsxFindCells(view.rows, find.active) : []), [view, find.active]);
  const findCur = officeFindClamp(find.current, findHits.length);
  const findHit = findCur >= 0 ? findHits[findCur] : undefined;
  const [reveal, setReveal] = useState<CellPos | null>(null);
  // 좌표로 건다 — 다음 조각이 붙어 결과 배열만 새로 만들어졌을 때 보던 자리에서 현재 결과로 끌려가지 않게.
  useEffect(() => {
    if (!findHit) return;
    setSel(findHit);
    setReveal(findHit);
  }, [findHit?.r, findHit?.c]);

  const openButton = <OfficeOpenButton projectId={projectId} path={path} rev={rev} />;
  const revToggle = rev ? (
    <OfficeRevToggle
      parent={revParent}
      onChange={(p) => {
        setSel(null);
        setReveal(null);
        setRevParent(p);
      }}
    />
  ) : undefined;

  if (!view || !rowY) {
    return (
      <OfficeStatus
        isError={q.isError}
        error={q.error}
        loadingTitle={t.loading}
        failedTitle={t.loadFailed}
        openButton={openButton}
        revToggle={revToggle}
      />
    );
  }

  const sheetPending = rev ? undefined : pendingDoc.get(view.sheetIndex);
  const selCell = sel ? xlsxFindCell(rowCells.get(sel.r), sel.c) : undefined;
  const selPending = sel ? sheetPending?.get(xlsxPendingCellKey(sel.r, sel.c)) : undefined;
  const selText = selPending ?? (selCell ? (selCell.f ? `=${selCell.f}` : selCell.v) : "");
  const activeSheet = q.isPlaceholderData ? sheetIndex : view.sheetIndex;
  const empty = view.rowCount === 0 || view.colWidths.length === 0;
  const loadedEnd = xlsxLoadedRowEnd(view);
  const fileStamp = firstPage?.fileStamp;
  const readOnly = rev ? undefined : firstPage?.readOnly;
  // 다른 시트를 읽는 동안(placeholder)은 앞 시트가 보이는 중이라 막는다 — 저장 중에도(끝나면 편집을 비운다).
  const editable =
    !rev && /\.xls[xm]$/i.test(path) && !!fileStamp && !readOnly && !saving && !q.isPlaceholderData;

  // 다른 시트의 캐시도 낡았으니 경로 단위로 무효화한다.
  const reloadWorkbook = () => qc.invalidateQueries({ queryKey: ["xlsx-sheet", projectId, path] });
  const save = () => {
    // 저장소에서 바로 읽는다 — 편집 상자의 Ctrl+S 는 같은 이벤트에서 방금 확정한 편집까지 보내야 한다.
    const edits = xlsxPendingToEdits(xlsxPendingGet(docKey));
    if (savingRef.current || rev || !fileStamp || edits.length === 0) return;
    savingRef.current = true;
    setSaving(true);
    ipc
      .xlsxSaveCells(projectId, path, edits, fileStamp)
      .then(async (res) => {
        // 다시 읽은 뒤에 비운다 — 먼저 비우면 새 값이 올 때까지 옛 값이 잠깐 보인다.
        await reloadWorkbook();
        xlsxPendingClear(docKey);
        pushToast("success", res.backupPath ? tc.savedWithBackup(res.backupPath) : tc.saved);
      })
      .catch((e: unknown) => {
        // 충돌이면 편집은 남긴다 — 다시 읽으면 새 fileStamp 로 그 위에 다시 저장할 수 있다.
        if (isIpcError(e) && e.code === "CONFLICT")
          pushToast("error", tc.saveConflict, { label: t.refresh, run: () => void reloadWorkbook() });
        else pushToast("error", errorMessage(e));
      })
      .finally(() => {
        savingRef.current = false;
        setSaving(false);
      });
  };
  const revert = () =>
    useUi.getState().askConfirm({
      title: tc.revertConfirmTitle,
      message: tc.revertConfirmMessage(xlsxPendingCount(xlsxPendingGet(docKey))),
      confirmLabel: tc.revert,
      danger: true,
      onConfirm: () => xlsxPendingClear(docKey),
    });
  const onRootKeyDown = (e: ReactKeyboardEvent<HTMLDivElement>) => {
    if (isMod(e) && !e.shiftKey && !e.altKey && e.key.toLowerCase() === "s") {
      e.preventDefault();
      if (!rev && xlsxPendingCount(xlsxPendingGet(docKey)) > 0) {
        e.stopPropagation();
        save();
      }
      return;
    }
    find.onRootKeyDown(e);
  };
  const readOnlyBadge =
    readOnly === "protected"
      ? { label: t.readOnlyProtected, title: t.readOnlyProtectedTitle }
      : readOnly === "cut"
        ? { label: t.readOnlyCut, title: t.readOnlyCutTitle }
        : null;

  return (
    <div
      ref={rootRef}
      tabIndex={-1}
      onKeyDown={onRootKeyDown}
      data-gpv="office-xlsx"
      className="flex h-full min-w-0 flex-col bg-base outline-none"
    >
      <div className={OFFICE_TOOLBAR_CLS}>
        {revToggle}
        <span className="w-16 shrink-0 truncate rounded border border-edge bg-base px-1.5 py-0.5 font-mono text-fg-muted">
          {sel ? xlsxCellAddress(sel.r, sel.c) : ""}
        </span>
        <span className="min-w-0 flex-1 truncate font-mono text-fg select-text" title={selText}>
          {selText}
        </span>
        {isFetchNextPageError ? (
          <span className="max-w-60 shrink-0 truncate text-danger" title={errorMessage(q.error)}>
            {t.rowsLoadFailed(errorMessage(q.error))}
          </span>
        ) : (
          view.nextRowStart !== undefined && (
            <span className="shrink-0 text-fg-dim tabular-nums">{t.rowsLoaded(loadedEnd, view.rowCount)}</span>
          )
        )}
        {readOnlyBadge && (
          <span className="shrink-0 rounded border border-edge px-1.5 py-0.5 text-fg-dim" title={readOnlyBadge.title}>
            {readOnlyBadge.label}
          </span>
        )}
        {firstPage?.formulasStale && pendingTotal === 0 && (
          <span className="shrink-0 rounded border border-edge px-1.5 py-0.5 text-warn" title={t.formulasStaleTitle}>
            {t.formulasStale}
          </span>
        )}
        {pendingTotal > 0 && (
          <>
            <span className="max-w-72 min-w-0 shrink truncate text-fg-dim" title={t.recalcNote}>
              {t.recalcNote}
            </span>
            <button
              data-gpv="office-revert"
              onClick={revert}
              disabled={saving}
              title={tc.revertTitle}
              className="shrink-0 rounded px-1.5 py-0.5 text-fg-dim hover:bg-raised hover:text-fg disabled:opacity-50"
            >
              {tc.revert}
            </button>
            <button
              data-gpv="office-save"
              onClick={save}
              disabled={saving || !fileStamp}
              title={tc.saveTitle(modLabel)}
              className="shrink-0 rounded bg-accent px-2 py-0.5 font-medium text-on-accent hover:bg-accent-hover disabled:opacity-50"
            >
              {tc.save(pendingTotal)}
            </button>
          </>
        )}
        <OfficeZoomControls pct={zoom} onZoom={zoomStep} onFit={() => setZoom(100)} fitTitle={msg.office.zoom.fitTitleSheet} />
        <button
          onClick={() => void q.refetch()}
          title={t.refreshTitle}
          className="flex shrink-0 items-center gap-1 rounded px-1.5 py-0.5 text-fg-dim hover:bg-raised hover:text-fg"
        >
          <RefreshCw size={12} className={q.isFetching ? "animate-spin" : undefined} /> {t.refresh}
        </button>
        {openButton}
      </div>

      <div className="relative flex min-h-0 flex-1 flex-col">
        {find.open && (
          <OfficeFindBar
            inputRef={find.inputRef}
            query={find.query}
            current={findCur}
            total={findHits.length}
            note={view.nextRowStart !== undefined ? msg.office.find.loadedRowsOnly : undefined}
            onQueryChange={find.setQuery}
            onStep={(d) => find.setCurrent(officeFindStep(findCur, findHits.length, d))}
            onClose={find.close}
          />
        )}
        {empty ? (
          <div className="min-h-0 flex-1">
            <EmptyState title={t.emptySheet} />
          </div>
        ) : (
          <XlsxSheetGrid
            key={view.sheetIndex}
            view={view}
            rowY={rowY}
            rowCells={rowCells}
            sel={sel}
            onSelect={setSel}
            onCopy={(text) =>
              void copyText(text).then((ok) => {
                if (!ok) pushToast("error", copyFailMessage());
              })
            }
            selText={selPending ?? selCell?.v ?? ""}
            editable={editable}
            pending={sheetPending}
            onCommit={(r, c, text) =>
              xlsxPendingSet(docKey, view.sheetIndex, r, c, text, xlsxCellOriginalText(xlsxFindCell(rowCells.get(r), c)))
            }
            loadedEnd={loadedEnd}
            onNearEnd={fetchMore}
            bag={bag}
            need={need}
            zoom={zoom / 100}
            reveal={reveal}
          />
        )}
      </div>

      {view.truncated && (
        <div className="shrink-0 border-t border-edge bg-panel px-3 py-1 text-[11px] text-fg-dim">
          {t.truncatedCols(view.colWidths.length)}
        </div>
      )}
      <div
        role="tablist"
        aria-label={t.sheetTabs}
        className="flex h-7 shrink-0 items-stretch overflow-x-auto border-t border-edge bg-panel text-[11px]"
      >
        {view.sheetNames.map((name, i) => (
          <button
            key={`${i}:${name}`}
            role="tab"
            aria-selected={i === activeSheet}
            onClick={() => {
              if (i === activeSheet) return;
              setSel(null);
              setReveal(null);
              setSheetIndex(i);
            }}
            className={`shrink-0 border-r border-edge px-3 whitespace-nowrap ${
              i === activeSheet ? "bg-base font-medium text-accent" : "text-fg-muted hover:bg-raised hover:text-fg"
            }`}
          >
            {name}
            {!rev && xlsxPendingCount(pendingDoc, i) > 0 && (
              <span
                className="ml-1.5 inline-block size-1.5 rounded-full bg-accent align-middle"
                role="img"
                title={t.pendingSheetTitle}
                aria-label={t.pendingSheetTitle}
              />
            )}
          </button>
        ))}
      </div>
    </div>
  );
}

function XlsxSheetGrid({
  view,
  rowY,
  rowCells,
  sel,
  onSelect,
  onCopy,
  selText,
  editable,
  pending,
  onCommit,
  loadedEnd,
  onNearEnd,
  bag,
  need,
  zoom,
  reveal,
}: {
  view: XlsxSheetView;
  rowY: Float64Array;
  rowCells: Map<number, XlsxCell[]>;
  sel: CellPos | null;
  onSelect: (p: CellPos) => void;
  onCopy: (text: string) => void;
  selText: string;
  /** 이 시트를 고칠 수 있는가 — 불러온 행 안인지는 그리드가 따로 본다 */
  editable: boolean;
  /** 이 시트의 저장 안 한 편집("r:c" → 친 글자) */
  pending: ReadonlyMap<string, string> | undefined;
  onCommit: (r: number, c: number, text: string) => void;
  loadedEnd: number;
  onNearEnd: () => void;
  bag: OfficeMediaBag;
  need: (part: string, mime: string) => void;
  /** 배율(1 = 100%). 내용 층에 CSS zoom 을 걸고, 스크롤 · 포인터 좌표는 이 값으로 나눠 시트 px 로 바꾼다 */
  zoom: number;
  /** 찾기의 현재 결과 — 바뀌면 그 칸이 보이게 스크롤한다 */
  reveal: CellPos | null;
}) {
  const tc = useMessages().office.common;
  const scrollRef = useRef<HTMLDivElement>(null);
  const [range, setRange] = useState<VisibleRange>({ r0: 0, r1: -1, c0: 0, c1: -1 });
  const rangeRef = useRef(range);
  // 끌어서 바꾼 열 너비 — 이 시트를 보는 동안만(시트가 바뀌면 key 로 새 그리드가 된다). 저장하지 않는다.
  const [colW, setColW] = useState<ReadonlyMap<number, number>>(new Map());
  const colX = useMemo(
    () => xlsxOffsets(colW.size === 0 ? view.colWidths : view.colWidths.map((w, c) => colW.get(c) ?? w)),
    [view.colWidths, colW],
  );
  const colCount = view.colWidths.length;
  const totalW = colX[colCount];
  const totalH = rowY[view.rowCount];

  // 스크롤마다 setState 하면 매 프레임 다시 그린다 — 보이는 행·열 범위가 바뀔 때만 갱신한다.
  const updateRange = useCallback(() => {
    const el = scrollRef.current;
    if (!el) return;
    const [r0, r1] = xlsxVisibleRange(rowY, el.scrollTop / zoom, el.clientHeight / zoom - HEADER_H, OVERSCAN_ROWS);
    const [c0, c1] = xlsxVisibleRange(colX, el.scrollLeft / zoom, el.clientWidth / zoom - HEADER_W, OVERSCAN_COLS);
    const p = rangeRef.current;
    if (p.r0 === r0 && p.r1 === r1 && p.c0 === c0 && p.c1 === c1) return;
    rangeRef.current = { r0, r1, c0, c1 };
    setRange(rangeRef.current);
  }, [rowY, colX, zoom]);

  useLayoutEffect(() => {
    updateRange();
    const el = scrollRef.current;
    if (!el) return;
    const ro = new ResizeObserver(updateRange);
    ro.observe(el);
    return () => ro.disconnect();
  }, [updateRange]);

  // 행 높이는 처음부터 시트 전체라 스크롤 막대는 끝까지 있다 — 불러온 끝에 다가가면 다음 조각을 부른다.
  useEffect(() => {
    if (loadedEnd < view.rowCount && range.r1 >= loadedEnd - NEAR_END_ROWS) onNearEnd();
  }, [range.r1, loadedEnd, view.rowCount, onNearEnd]);

  // 다시 읽어 행·열이 줄었으면 effect 가 범위를 고치기 전 한 번의 렌더에서 배열 밖을 읽지 않게 자른다.
  const r0 = range.r0;
  const r1 = Math.min(range.r1, view.rowCount - 1);
  const c0 = range.c0;
  const c1 = Math.min(range.c1, colCount - 1);

  const body = useMemo(() => {
    const out: ReactNode[] = [];
    if (r1 < r0 || c1 < c0) return out;
    const left = colX[c0];
    const width = colX[c1 + 1] - left;
    const top = rowY[r0];
    const height = rowY[r1 + 1] - top;

    for (let r = r0; r <= r1; r++) {
      if (rowY[r + 1] === rowY[r]) continue;
      out.push(
        <div key={`h${r}`} className="absolute" style={{ left, width, top: rowY[r + 1] - 1, height: 1, background: GRID_LINE }} />,
      );
    }
    for (let c = c0; c <= c1; c++) {
      if (colX[c + 1] === colX[c]) continue;
      out.push(
        <div key={`v${c}`} className="absolute" style={{ top, height, left: colX[c + 1] - 1, width: 1, background: GRID_LINE }} />,
      );
    }

    const merges = xlsxMergesInRange(view.merges, r0, r1, c0, c1);
    const covered = new Set<number>();
    for (const m of merges) {
      for (let r = Math.max(m.r1, r0); r <= Math.min(m.r2, r1); r++)
        for (let c = Math.max(m.c1, c0); c <= Math.min(m.c2, c1); c++) covered.add(r * colCount + c);
    }
    const styleOf = (cell: XlsxCell) => (cell.s === undefined ? undefined : view.styles[cell.s]);
    const pushCell = (cells: XlsxCell[], i: number, r: number) => {
      const cell = cells[i];
      const x = colX[cell.c];
      const w = colX[cell.c + 1] - x;
      if (w === 0) return;
      const st = styleOf(cell);
      const textW = xlsxOverflows(cell, st) ? colX[xlsxOverflowEnd(cells, i, r, colCount, merges)] - x : w;
      out.push(cellBox(`c${r}:${cell.c}`, { x, y: rowY[r], w, h: rowY[r + 1] - rowY[r] }, cell, st, textW, false));
    };

    for (let r = r0; r <= r1; r++) {
      const cells = rowCells.get(r);
      if (!cells || rowY[r + 1] === rowY[r]) continue;
      let i = xlsxCellLowerBound(cells, c0);
      // 화면 왼쪽 밖의 글자가 화면 안으로 넘쳐 들어오는 경우 — 가장 가까운 값 있는 셀 하나만 보면 된다.
      for (let j = i - 1; j >= 0; j--) {
        if (cells[j].v === "") continue;
        const st = styleOf(cells[j]);
        if (
          xlsxOverflows(cells[j], st) &&
          !xlsxMergeAt(view.merges, r, cells[j].c) &&
          xlsxOverflowEnd(cells, j, r, colCount, merges) > c0
        )
          pushCell(cells, j, r);
        break;
      }
      for (; i < cells.length && cells[i].c <= c1; i++) {
        if (!covered.has(r * colCount + cells[i].c)) pushCell(cells, i, r);
      }
    }

    // 병합은 안쪽 눈금선을 가려야 하므로 배경이 없어도 흰색으로 채운다.
    for (const m of merges) {
      const rect = xlsxRect(colX, rowY, m);
      if (rect.w === 0 || rect.h === 0) continue;
      const cell = xlsxFindCell(rowCells.get(m.r1), m.c1);
      out.push(cellBox(`m${m.r1}:${m.c1}`, rect, cell, cell && styleOf(cell), rect.w, true));
    }

    // 미저장 편집은 마지막에 — 병합 칸까지 덮어야 한다. 왼쪽 위 칸이 화면 밖인 병합은 화면 안 병합 목록으로 찾는다.
    if (pending && pending.size > 0) {
      const mergeTops = new Map(merges.map((m) => [xlsxPendingCellKey(m.r1, m.c1), m]));
      for (const [key, text] of pending) {
        const [r, c] = key.split(":").map(Number);
        const m = mergeTops.get(key);
        if (!m && (r < r0 || r > r1 || c < c0 || c > c1)) continue;
        const rect = xlsxRect(colX, rowY, m ?? { r1: r, c1: c, r2: r, c2: c });
        if (rect.w === 0 || rect.h === 0) continue;
        const cell = xlsxFindCell(rowCells.get(r), c);
        out.push(pendingCellBox(`p${key}`, rect, text, cell && styleOf(cell)));
      }
    }
    return out;
  }, [view, colX, rowY, rowCells, colCount, r0, r1, c0, c1, pending]);

  // 그림 · 차트 — 보이는 범위에 걸친 것만. 좌표는 Rust 가 원래 열 너비로 계산했으니, 열 너비를 끌어 바꿨으면
  // 그림이 걸린 열이 밀린 만큼 같이 민다(크기는 그대로 — Excel 처럼 늘이지는 않는다).
  const placedDrawings = useMemo(() => {
    if (colW.size === 0) return view.drawings;
    const origX = xlsxOffsets(view.colWidths);
    return view.drawings.map((d) => {
      let c = origX.findIndex((x) => x > d.x) - 1;
      if (c < 0) c = view.colWidths.length;
      return { ...d, x: d.x + (colX[c] - origX[c]) };
    });
  }, [view.drawings, view.colWidths, colW, colX]);
  const visibleDrawings = useMemo(() => {
    if (r1 < r0 || c1 < c0) return [];
    const x0 = colX[c0];
    const x1 = colX[c1 + 1];
    const y0 = rowY[r0];
    const y1 = rowY[r1 + 1];
    return placedDrawings.filter((d) => d.w > 0 && d.h > 0 && d.x + d.w >= x0 && d.x <= x1 && d.y + d.h >= y0 && d.y <= y1);
  }, [placedDrawings, colX, rowY, r0, r1, c0, c1]);
  useEffect(() => {
    for (const d of visibleDrawings) if (d.type === "pic" && officeMediaDrawable(d.part, d.mime)) need(d.part, d.mime);
  }, [visibleDrawings, need]);
  const drawingLayer = visibleDrawings.map((d, i) => (
    <div
      key={`d${i}:${d.x}:${d.y}`}
      className="absolute z-[3] overflow-hidden"
      style={{ left: d.x, top: d.y, width: d.w, height: d.h }}
    >
      {d.type === "pic" ? (
        <OfficeMediaBox part={d.part} mime={d.mime} bag={bag} />
      ) : d.chart.kind === "unsupported" ? (
        officePlaceholderBox(tc.chartUnsupported)
      ) : (
        <div className="absolute inset-0" style={{ background: "#fff" }}>
          <OfficeChartView chart={d.chart} width={d.w} height={d.h} />
        </div>
      )}
    </div>
  ));

  const selRect = sel
    ? xlsxRect(colX, rowY, xlsxMergeAt(view.merges, sel.r, sel.c) ?? { r1: sel.r, c1: sel.c, r2: sel.r, c2: sel.c })
    : null;

  // 화면 좌표 → 시트 px. zoom 을 건 층 안 요소의 getBoundingClientRect 는 웹뷰마다(새 · 옛 CSS zoom 구현) 값이 달라
  // 배율이 없는 스크롤 칸의 rect + 스크롤 위치에서 계산한다.
  const sheetPoint = (clientX: number, clientY: number) => {
    const el = scrollRef.current;
    if (!el) return { x: 0, y: 0 };
    const b = el.getBoundingClientRect();
    return {
      x: (clientX - b.left - el.clientLeft + el.scrollLeft) / zoom - HEADER_W,
      y: (clientY - b.top - el.clientTop + el.scrollTop) / zoom - HEADER_H,
    };
  };

  const scrollToCell = (p: CellPos) => {
    const el = scrollRef.current;
    if (!el) return;
    const m = xlsxMergeAt(view.merges, p.r, p.c) ?? { r1: p.r, c1: p.c, r2: p.r, c2: p.c };
    const rect = xlsxRect(colX, rowY, m);
    el.scrollTo({
      top: xlsxRevealScroll((HEADER_H + rect.y) * zoom, rect.h * zoom, el.scrollTop, el.clientHeight, HEADER_H * zoom),
      left: xlsxRevealScroll((HEADER_W + rect.x) * zoom, rect.w * zoom, el.scrollLeft, el.clientWidth, HEADER_W * zoom),
    });
  };
  useEffect(() => {
    if (reveal) scrollToCell(reveal);
    // reveal 만 — 열 너비 끌기 · 확대마다 현재 결과로 다시 끌려가지 않게.
  }, [reveal]);

  const cellAt = (clientX: number, clientY: number): CellPos => {
    const pt = sheetPoint(clientX, clientY);
    const r = xlsxIndexAt(rowY, pt.y);
    const c = xlsxIndexAt(colX, pt.x);
    const m = xlsxMergeAt(view.merges, r, c);
    return m ? { r: m.r1, c: m.c1 } : { r, c };
  };
  // 포커스는 격자가 아니라 선택 칸 위의 입력 상자에 둔다(쉬는 동안은 안 보인다) — 입력할 수 없는 요소에 포커스가 있으면
  // 한글 입력기가 꺼져 있어, 칸을 고르기만 한 채 바로 친 첫 글자가 영문으로 들어갔다(2026-12-08 "ㅎ" → "g").
  const focusGrid = () => (inputRef.current ?? scrollRef.current)?.focus({ preventScroll: true });

  // 편집 상자 — 선택 칸(병합이면 왼쪽 위 칸) 위에 뜬다. ref 는 blur · Enter · 저장이 같은 이벤트 안에서 겹쳐도
  // 한 번만 확정하게 하는 몫이다(state 는 다음 렌더에야 비워진다).
  const [editing, setEditing] = useState<{ r: number; c: number; text: string } | null>(null);
  const editingRef = useRef(editing);
  const inputRef = useRef<HTMLInputElement>(null);
  const canEditAt = (r: number) => editable && r < loadedEnd;
  const initialTextAt = (p: CellPos) =>
    xlsxEditorInitialText(pending?.get(xlsxPendingCellKey(p.r, p.c)), xlsxFindCell(rowCells.get(p.r), p.c));
  const startEdit = (p: CellPos, text: string): boolean => {
    if (!canEditAt(p.r)) return false;
    const next = { r: p.r, c: p.c, text };
    editingRef.current = next;
    scrollToCell(p);
    // 같은 keydown 안에서 상자로 포커스를 옮겨야 그 키의 글자 · 한글 조합이 상자로 들어간다 — 그러려면 먼저 그려야 한다.
    flushSync(() => setEditing(next));
    const el = inputRef.current;
    if (el) {
      el.focus({ preventScroll: true });
      el.setSelectionRange(text.length, text.length);
    }
    return true;
  };
  const finishEdit = (commit: boolean) => {
    const ed = editingRef.current;
    if (!ed) return;
    editingRef.current = null;
    if (commit) onCommit(ed.r, ed.c, ed.text);
    setEditing(null);
  };
  // 첫 선택처럼 입력 상자가 아직 없을 때 격자가 받은 포커스를, 상자가 그려지는 대로 넘긴다.
  useLayoutEffect(() => {
    if (document.activeElement === scrollRef.current) inputRef.current?.focus({ preventScroll: true });
  });
  const moveSel = (from: CellPos, dr: -1 | 0 | 1, dc: -1 | 0 | 1) => {
    const to = xlsxStepSelection(from, dr, dc, view.merges, rowY, colX);
    onSelect(to);
    scrollToCell(to);
  };

  const onMouseDown = (e: React.MouseEvent<HTMLDivElement>) => {
    if (e.button !== 0) return;
    // 편집 중 다른 칸을 누르면 확정한다 — 포커스가 같은 입력 상자에 남아 blur 가 오지 않는다.
    finishEdit(true);
    onSelect(cellAt(e.clientX, e.clientY));
    // 글자 드래그 선택이 생기지 않게 막고, Ctrl+C 를 받도록 포커스는 직접 옮긴다(편집 중이면 blur 가 확정한다).
    e.preventDefault();
    focusGrid();
  };
  const onDoubleClick = (e: React.MouseEvent<HTMLDivElement>) => {
    const p = cellAt(e.clientX, e.clientY);
    startEdit(p, initialTextAt(p));
  };

  const onKeyDown = (e: React.KeyboardEvent<HTMLDivElement>) => {
    if (!sel) return;
    if (isMod(e) && !e.shiftKey && !e.altKey && e.key.toLowerCase() === "c") {
      e.preventDefault();
      onCopy(selText);
      return;
    }
    if (e.ctrlKey || e.altKey || e.metaKey) return;
    const step = ARROW_STEP[e.key];
    if (step) {
      e.preventDefault();
      moveSel(sel, step[0], step[1]);
      return;
    }
    if (e.key === "Tab") {
      e.preventDefault();
      moveSel(sel, 0, e.shiftKey ? -1 : 1);
      return;
    }
    if (e.nativeEvent.isComposing) return;
    if (e.key === "F2" || e.key === "Enter") {
      if (startEdit(sel, initialTextAt(sel))) e.preventDefault();
    } else if (e.key === "Delete" || e.key === "Backspace") {
      if (!canEditAt(sel.r)) return;
      e.preventDefault();
      onCommit(sel.r, sel.c, "");
    } else if (e.key.length === 1 || e.key === "Process") {
      // 기본 동작은 막지 않는다 — 포커스가 옮겨 간 빈 상자에 그 글자(한글이면 조합 시작)가 들어간다.
      startEdit(sel, "");
    }
  };

  const onEditorKeyDown = (e: React.KeyboardEvent<HTMLInputElement>) => {
    // 조합 중(IME)의 Enter · 방향키는 조합을 확정하는 키다 — 편집 확정으로 치지 않는다.
    // keyCode 229 는 WebKit 이 조합을 끝내는 Enter 에 isComposing 을 false 로 주는 경우를 잡는다.
    if (e.nativeEvent.isComposing || e.keyCode === 229) {
      e.stopPropagation();
      return;
    }
    if (isMod(e) && !e.shiftKey && !e.altKey && e.key.toLowerCase() === "s") {
      // 확정만 하고 뷰어 루트로 올려 보낸다 — 루트가 방금 확정한 편집까지 저장한다.
      finishEdit(true);
      focusGrid();
      return;
    }
    // 그 밖의 키는 상자 몫이다(Ctrl+C · Ctrl+F · 방향키) — 그리드 · 뷰어 루트가 가로채지 않게.
    e.stopPropagation();
    if (e.key === "Enter" || e.key === "Tab") {
      e.preventDefault();
      const ed = editingRef.current;
      finishEdit(true);
      focusGrid();
      if (!ed) return;
      const back = e.shiftKey ? -1 : 1;
      moveSel(ed, e.key === "Enter" ? back : 0, e.key === "Tab" ? back : 0);
    } else if (e.key === "Escape") {
      e.preventDefault();
      finishEdit(false);
      focusGrid();
    }
  };

  // 입력 상자는 고칠 수 있는 칸을 고른 동안 늘 있다 — 쉬는 동안은 투명한 채 포커스만 쥐고, 타자가 시작되면 **같은 요소**가
  // 편집 상자가 된다(요소를 갈아 끼우면 진행 중인 한글 조합이 끊긴다).
  const idleBox = sel && canEditAt(sel.r) ? { r: sel.r, c: sel.c, text: "" } : null;
  const box = editing ?? idleBox;
  let editorBox: ReactNode = null;
  if (box) {
    const m = xlsxMergeAt(view.merges, box.r, box.c) ?? { r1: box.r, c1: box.c, r2: box.r, c2: box.c };
    const rect = xlsxRect(colX, rowY, m);
    const cell = xlsxFindCell(rowCells.get(box.r), box.c);
    const st = cell?.s === undefined ? undefined : view.styles[cell.s];
    const font = sheetFontOf(st);
    // 긴 글자는 오른쪽으로 넓어진다(Excel 처럼). 시트 층이 overflow-hidden 이라 시트 끝에서 잘린다.
    const w = Math.max(rect.w, sheetTextWidth(box.text, font.css) + CELL_PAD_X * 2 + 8);
    editorBox = (
      <input
        ref={inputRef}
        value={box.text}
        aria-label={xlsxCellAddress(box.r, box.c)}
        data-gpv="office-cell-editor"
        data-editing={editing ? "true" : undefined}
        tabIndex={-1}
        spellCheck={false}
        autoComplete="off"
        onChange={(e) => {
          // 쉬는 중에 들어온 글자(붙여넣기처럼 keydown 이 편집을 열지 않은 입력)도 편집의 시작이다.
          const cur = editingRef.current ?? idleBox;
          if (!cur) return;
          const next = { ...cur, text: e.target.value };
          editingRef.current = next;
          setEditing(next);
        }}
        // 쉬는 동안의 키는 격자(onKeyDown)로 올라가 이동 · 복사 · 편집 시작을 한다.
        onKeyDown={editing ? onEditorKeyDown : undefined}
        onBlur={() => finishEdit(true)}
        // 상자 안 클릭(커서 옮기기)이 시트 층의 mousedown(선택 · 포커스 빼앗기)으로 올라가지 않게.
        onMouseDown={(e) => e.stopPropagation()}
        onDoubleClick={(e) => e.stopPropagation()}
        className={`absolute z-[3] border-2 px-[1px] outline-none ${
          editing ? "border-accent" : "pointer-events-none border-transparent opacity-0"
        }`}
        style={{
          left: rect.x - 1,
          top: rect.y - 1,
          width: w + 1,
          height: rect.h + 1,
          background: st?.bg ?? "#fff",
          color: st?.color ?? "#000",
          fontSize: font.px,
          fontFamily: font.family,
          fontWeight: st?.bold ? 700 : undefined,
          fontStyle: st?.italic ? "italic" : undefined,
        }}
      />
    );
  }

  // 열 머리 경계 끌기 — 포인터를 붙잡아 머리 밖으로 나가도 따라간다.
  const colDrag = useRef<{ col: number; startX: number; startW: number } | null>(null);
  const colEdgeAt = (e: ReactPointerEvent<HTMLDivElement>): number | null => {
    const el = scrollRef.current;
    // 모서리(행 머리 위) 아래에 가려진 열 경계는 잡지 않는다.
    if (!el || e.clientX - el.getBoundingClientRect().left < HEADER_W * zoom) return null;
    // 잡는 폭은 화면 px 로 일정하게 — 축소하면 시트 px 로는 넓어진다.
    return xlsxColumnEdgeAt(colX, sheetPoint(e.clientX, e.clientY).x, COL_EDGE_TOL / zoom);
  };
  const onHeadPointerDown = (e: ReactPointerEvent<HTMLDivElement>) => {
    if (e.button !== 0) return;
    const col = colEdgeAt(e);
    if (col === null) return;
    colDrag.current = { col, startX: e.clientX, startW: colX[col + 1] - colX[col] };
    e.currentTarget.setPointerCapture(e.pointerId);
    e.preventDefault();
  };
  const onHeadPointerMove = (e: ReactPointerEvent<HTMLDivElement>) => {
    const d = colDrag.current;
    if (!d) {
      e.currentTarget.style.cursor = colEdgeAt(e) === null ? "" : "col-resize";
      return;
    }
    const w = Math.max(MIN_COL_W, Math.round(d.startW + (e.clientX - d.startX) / zoom));
    setColW((prev) => (prev.get(d.col) === w ? prev : new Map(prev).set(d.col, w)));
  };
  const onHeadPointerUp = (e: ReactPointerEvent<HTMLDivElement>) => {
    if (!colDrag.current) return;
    colDrag.current = null;
    e.currentTarget.releasePointerCapture(e.pointerId);
  };

  const headCls = "absolute flex items-center justify-center overflow-hidden border-edge text-[11px]";
  const colHeads: ReactNode[] = [];
  for (let c = c0; c <= c1; c++) {
    const w = colX[c + 1] - colX[c];
    if (w === 0) continue;
    colHeads.push(
      <div
        key={c}
        className={`${headCls} top-0 border-r border-b ${sel?.c === c ? "bg-raised text-fg" : "text-fg-muted"}`}
        style={{ left: HEADER_W + colX[c], width: w, height: HEADER_H }}
      >
        {xlsxColumnName(c)}
      </div>,
    );
  }
  const rowHeads: ReactNode[] = [];
  for (let r = r0; r <= r1; r++) {
    const h = rowY[r + 1] - rowY[r];
    if (h === 0) continue;
    rowHeads.push(
      <div
        key={r}
        className={`${headCls} left-0 border-r border-b ${sel?.r === r ? "bg-raised text-fg" : "text-fg-muted"}`}
        style={{ top: rowY[r], width: HEADER_W, height: h }}
      >
        {r + 1}
      </div>,
    );
  }

  return (
    <div
      ref={scrollRef}
      tabIndex={0}
      onScroll={updateRange}
      onKeyDown={onKeyDown}
      // 머리 줄 클릭 · Tab 으로 격자 자신이 포커스를 받으면 입력 상자로 넘긴다(focusGrid 주석).
      onFocus={(e) => {
        if (e.target === e.currentTarget) inputRef.current?.focus({ preventScroll: true });
      }}
      className="relative isolate min-h-0 flex-1 overflow-auto outline-none"
    >
      {/* zoom 은 배치까지 키워 스크롤 막대 · sticky 머리가 그대로 맞는다(docx · pptx 와 같은 방식). */}
      <div className="relative" style={{ width: HEADER_W + totalW, height: HEADER_H + totalH, zoom }}>
        <div
          className="absolute overflow-hidden"
          style={{
            left: HEADER_W,
            top: HEADER_H,
            width: totalW,
            height: totalH,
            background: "#fff",
            color: "#000",
            fontFamily: SHEET_FONT_FAMILY,
            fontSize: (DEFAULT_FONT_PT * 96) / 72,
          }}
          onMouseDown={onMouseDown}
          onDoubleClick={onDoubleClick}
        >
          {body}
          {selRect && (
            <div
              className="pointer-events-none absolute z-[2] border-2 border-accent"
              style={{ left: selRect.x - 1, top: selRect.y - 1, width: selRect.w + 1, height: selRect.h + 1 }}
            />
          )}
          {drawingLayer}
          {/* 그림 위 · 머리(sticky, 뒤쪽 DOM) 아래 — 같은 z 라 DOM 순서가 가른다. */}
          {editorBox}
        </div>
        {/* 머리는 sticky — 열 머리는 위에, 행 머리는 왼쪽에 붙는다. 모서리는 열 머리 안에서 왼쪽에 붙는다. */}
        <div
          className="sticky top-0 z-[4] bg-panel"
          style={{ width: HEADER_W + totalW, height: HEADER_H }}
          onPointerDown={onHeadPointerDown}
          onPointerMove={onHeadPointerMove}
          onPointerUp={onHeadPointerUp}
          onPointerCancel={onHeadPointerUp}
        >
          <div
            className="sticky left-0 z-[1] border-r border-b border-edge bg-panel"
            style={{ width: HEADER_W, height: HEADER_H }}
          />
          {colHeads}
        </div>
        <div className="sticky left-0 z-[3] bg-panel" style={{ width: HEADER_W, height: totalH }}>
          {rowHeads}
        </div>
      </div>
    </div>
  );
}
