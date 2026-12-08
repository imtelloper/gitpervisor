// docx 보기 — 쪽 나눔 없이 이어지는 흰 "종이" 한 장(DOCS/office-viewer-design.md「② Word 보기」). 상속·번호 계산은 Rust 가
// 끝냈고 여기서는 받은 값을 DOM 으로 옮기기만 한다. 서식 → CSS 는 lib/docx-render-style.ts.
// 문서는 신뢰할 수 없는 입력이다 — 글자는 React 텍스트 노드로만 넣고, 링크는 ipc.openExternalUrl(Rust 가 스킴 검사)로만 연다.

import { useQuery } from "@tanstack/react-query";
import { ImageOff, RefreshCw } from "lucide-react";
import { createElement, useEffect, useId, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react";

import { useMessages } from "../../i18n/ui-language";
import {
  DOCX_LINK_COLOR,
  docxBorderCss,
  docxFitScale,
  docxImageDrawable,
  docxLineHeightCss,
  docxMarkerWidth,
  docxMathTree,
  docxParagraphStyle,
  docxRunStyle,
  type DocxMathEl,
} from "../../lib/docx-render-style";
import {
  errorMessage,
  ipc,
  type DocxBlock,
  type DocxNote,
  type DocxParagraph,
  type DocxRun,
  type DocxTable,
  type DocxView as DocxViewData,
  type OfficeChart,
} from "../../lib/ipc";
import { blobFromBase64 } from "../../lib/memo-image-pipeline";
import { officeFindClamp, officeFindStep, officeZoomStep } from "../../lib/office-find";
import { officeDocxPendingRuns } from "../../lib/office-text-pending";
import { useUi } from "../../stores/ui";
import { EmptyState } from "../common/EmptyState";
import { OFFICE_TOOLBAR_CLS, OfficeOpenButton, officeRevArgs, OfficeRevToggle, OfficeStatus } from "./office-common";
import OfficeChartView from "./OfficeChartView";
import {
  OFFICE_EDITABLE_PARAGRAPH_CLS,
  OFFICE_PENDING_PARAGRAPH_STYLE,
  OfficeParagraphEditor,
  OfficeTextSaveButtons,
  useOfficeTextEdit,
  type OfficeTextEditSession,
} from "./office-text-edit";
import OfficeFindBar, { useOfficeFind } from "./OfficeFindBar";
import { OfficeZoomControls, useOfficeCtrlWheelZoom } from "./OfficeZoomControls";
import { useOfficeFindPaint, useOfficeFindRanges } from "./useOfficeFindHighlight";

/** 회색 바탕에서 종이 둘레 여백(px) — 배율 계산에서 뺀다. */
const PAPER_GUTTER = 16;
/** Word 기본 탭 간격 0.5인치. */
const TAB_SIZE = "48px";
/** Word 표 칸 기본 좌우 여백 0.08인치. */
const CELL_PAD_X = 7;

type NoteKind = "foot" | "end";

interface RenderCtx {
  urls: (string | undefined)[];
  openLink: (url: string) => void;
  imageUnavailable: string;
  charts: OfficeChart[];
  chartUnsupported: string;
  /** 종이 본문 폭(px) — 이보다 넓은 차트는 줄인다 */
  contentWidth: number;
  /** 각주 번호 ↔ 각주 항목 사이를 오가는 DOM id 접두사 */
  idBase: string;
  noteGoTitle: string;
  edit: OfficeTextEditSession;
  /** 지금 그리는 갈래(본문 · 머리글 · 바닥글 · 각주 · 미주)의 부품 경로 — 문단 at 의 기준. 없으면 고칠 수 없다 */
  part?: string;
}

/** 이 문단의 미저장 글자 · 편집 중 여부. */
function docxParagraphEditState(ctx: RenderCtx, at: number | undefined) {
  const { edit, part } = ctx;
  if (part === undefined || at === undefined) return { pendingText: undefined, editing: false };
  return {
    pendingText: edit.pending.get(part)?.get(at)?.text,
    editing: edit.editing !== null && edit.editing.part === part && edit.editing.at === at,
  };
}

const noteId = (ctx: Pick<RenderCtx, "idBase">, kind: NoteKind, index: number) => `${ctx.idBase}note-${kind}-${index}`;
const noteRefId = (ctx: Pick<RenderCtx, "idBase">, kind: NoteKind, index: number) => `${ctx.idBase}ref-${kind}-${index}`;

function scrollToId(id: string) {
  document.getElementById(id)?.scrollIntoView({ block: "center", behavior: "smooth" });
}

/** MathML 나무(docxMathTree) → React 요소. React 가 <math> 아래를 MathML 이름공간으로 만든다. */
function mathElement(el: DocxMathEl, key: number): ReactNode {
  return createElement(
    el.tag,
    // Tailwind preflight 가 padding 을 0 으로 밀어 행렬 칸이 붙는다("10" 처럼 읽힌다).
    el.tag === "mtd" ? { key, ...el.attrs, style: { padding: "0.2em 0.4em" } } : { key, ...el.attrs },
    el.children.map((c, i) => (typeof c === "string" ? c : mathElement(c, i))),
  );
}

function chartPlaceholder(key: number, w: number, h: number, label: string): ReactNode {
  return (
    <span
      key={key}
      className="inline-flex items-center justify-center"
      style={{ width: w, height: h, maxWidth: "100%", border: "1px dashed #9a9a9a", color: "#777", textIndent: 0, verticalAlign: "bottom" }}
    >
      {label}
    </span>
  );
}

/** 그림 base64 → blob URL. 문서가 바뀌거나 언마운트되면 거둔다. */
function useDocxImageUrls(images: DocxViewData["images"] | undefined): (string | undefined)[] {
  const [urls, setUrls] = useState<(string | undefined)[]>([]);
  useEffect(() => {
    if (!images) return;
    const made = images.map((img) => {
      if (!docxImageDrawable(img)) return undefined;
      try {
        return URL.createObjectURL(blobFromBase64(img.data, img.mime));
      } catch {
        return undefined; // base64 가 깨진 그림 하나 — 자리 표시 상자로 그리면 된다(문서 전체를 죽이지 않는다)
      }
    });
    setUrls(made);
    return () => {
      for (const u of made) if (u) URL.revokeObjectURL(u);
    };
  }, [images]);
  return urls;
}

function renderRun(run: DocxRun, key: number, ctx: RenderCtx): ReactNode {
  switch (run.t) {
    case "text": {
      const style = docxRunStyle(run);
      const note = run.note;
      if (note) {
        return (
          <span
            key={key}
            id={noteRefId(ctx, note.kind, note.index)}
            role="link"
            tabIndex={0}
            title={ctx.noteGoTitle}
            style={{ ...style, cursor: "pointer" }}
            onClick={() => scrollToId(noteId(ctx, note.kind, note.index))}
            onKeyDown={(e) => {
              if (e.key === "Enter") scrollToId(noteId(ctx, note.kind, note.index));
            }}
          >
            {run.text}
          </span>
        );
      }
      const link = run.link;
      if (!link) return <span key={key} style={style}>{run.text}</span>;
      return (
        <span
          key={key}
          role="link"
          tabIndex={0}
          title={link}
          style={{ ...style, cursor: "pointer" }}
          onClick={() => ctx.openLink(link)}
          onKeyDown={(e) => {
            if (e.key === "Enter") ctx.openLink(link);
          }}
        >
          {run.text}
        </span>
      );
    }
    case "image": {
      const url = ctx.urls[run.image];
      const box = {
        width: run.width,
        maxWidth: "100%",
        aspectRatio: run.width > 0 && run.height > 0 ? `${run.width} / ${run.height}` : undefined,
        verticalAlign: "bottom",
      } as const;
      if (url) return <img key={key} src={url} alt="" draggable={false} style={{ ...box, height: "auto" }} />;
      return (
        <span
          key={key}
          title={ctx.imageUnavailable}
          className="inline-flex items-center justify-center"
          style={{ ...box, height: run.height, border: "1px dashed #9a9a9a", color: "#9a9a9a", textIndent: 0 }}
        >
          <ImageOff size={16} />
        </span>
      );
    }
    case "break":
      return <br key={key} />;
    case "chart": {
      const chart = ctx.charts[run.chart];
      const scale = run.width > ctx.contentWidth && ctx.contentWidth > 0 ? ctx.contentWidth / run.width : 1;
      const w = run.width * scale;
      const h = run.height * scale;
      if (!chart || chart.kind === "unsupported") return chartPlaceholder(key, w, h, ctx.chartUnsupported);
      return (
        <span
          key={key}
          style={{ display: "inline-block", width: w, height: h, verticalAlign: "bottom", textIndent: 0, whiteSpace: "normal" }}
        >
          <OfficeChartView chart={chart} width={w} height={h} />
        </span>
      );
    }
    case "math":
      // 문단의 pre-wrap · 들여쓰기가 수식 안 간격을 흔들지 않게 끊는다.
      return createElement(
        "math",
        {
          key,
          display: run.block ? "block" : undefined,
          style: { whiteSpace: "normal", textIndent: 0, ...(run.block ? { margin: "4px 0" } : null) },
        },
        mathElement(docxMathTree(run.math), 0),
      );
    default: {
      const never: never = run;
      return never;
    }
  }
}

function DocxParagraphView({ p, ctx, top }: { p: DocxParagraph; ctx: RenderCtx; top: boolean }) {
  const { pendingText, editing } = docxParagraphEditState(ctx, p.at);
  const firstText = p.runs.find((r) => r.t === "text");
  if (editing) {
    // 목록 번호는 글자 모형 밖이라 상자에 넣지 않는다 — 들여쓰기 · 문단 간격만 지켜 그 자리에 연다.
    const font = firstText?.t === "text" ? docxRunStyle({ ...firstText, link: undefined }) : null;
    return (
      <div style={{ ...docxParagraphStyle(p), textIndent: undefined, borderTop: undefined, borderBottom: undefined }}>
        <OfficeParagraphEditor
          edit={ctx.edit}
          style={{
            fontSize: font?.fontSize,
            fontFamily: font?.fontFamily,
            fontWeight: font?.fontWeight,
            fontStyle: font?.fontStyle,
            color: font?.color,
            textAlign: p.align,
            lineHeight: docxLineHeightCss(p),
            tabSize: TAB_SIZE,
          }}
        />
      </div>
    );
  }
  const runs = pendingText === undefined ? p.runs : officeDocxPendingRuns(p.runs, pendingText);
  const hasContent = runs.some((r) => r.t !== "text" || r.text !== "");
  const markerW = docxMarkerWidth(p);
  const part = ctx.part;
  const at = p.at;
  const editable = ctx.edit.canEdit(part, at);
  return (
    <div
      role={p.heading ? "heading" : undefined}
      aria-level={p.heading}
      className={editable ? OFFICE_EDITABLE_PARAGRAPH_CLS : undefined}
      onDoubleClick={editable && part !== undefined && at !== undefined ? () => ctx.edit.start(part, at) : undefined}
      style={{
        ...docxParagraphStyle(p),
        whiteSpace: "pre-wrap",
        overflowWrap: "break-word",
        tabSize: TAB_SIZE,
        // 블록 2만 개를 한 번에 배치하면 첫 그리기가 멎는다 — 화면 밖 문단은 배치를 미룬다(가상 스크롤 대신).
        ...(top ? { contentVisibility: "auto", containIntrinsicSize: "auto 20px" } : null),
        ...(pendingText !== undefined ? OFFICE_PENDING_PARAGRAPH_STYLE : null),
      }}
    >
      {p.list && (
        <span
          style={{
            ...(firstText?.t === "text" ? docxRunStyle({ ...firstText, link: undefined, underline: false, strike: false }) : null),
            display: "inline-block",
            minWidth: markerW,
            paddingRight: markerW === undefined ? "0.5em" : undefined,
            textIndent: 0,
          }}
        >
          {p.list.marker}
        </span>
      )}
      {runs.map((r, i) => renderRun(r, i, ctx))}
      {/* 빈 문단도 한 줄을 차지해야 문서의 빈 줄이 살아난다. */}
      {!hasContent && !p.list && <br />}
    </div>
  );
}

function DocxTableView({ table, ctx }: { table: DocxTable; ctx: RenderCtx }) {
  const width = table.colWidths.reduce((a, b) => a + b, 0);
  const alignSelf = table.align === "center" ? "center" : table.align === "right" ? "flex-end" : "flex-start";
  return (
    // 종이보다 넓은 표는 종이를 밀어내지 않고 이 안에서 가로로 스크롤한다.
    // 오른쪽 4px 여유(음수 margin 으로 자리는 그대로): 본문 폭에 딱 맞는 표는 테두리만큼 넘쳐, 없으면 표마다 스크롤 막대가 생긴다(2026-12-07 실측).
    <div style={{ alignSelf, maxWidth: "calc(100% + 4px)", marginRight: -4, overflowX: "auto" }}>
      <table style={{ borderCollapse: "collapse", tableLayout: "fixed", width: width || undefined }}>
        <colgroup>
          {table.colWidths.map((w, i) => (
            <col key={i} style={{ width: w }} />
          ))}
        </colgroup>
        <tbody>
          {table.rows.map((row, ri) => (
            <tr key={ri} style={{ height: row.height }}>
              {row.cells.map((cell, ci) => (
                <td
                  key={ci}
                  colSpan={cell.colSpan}
                  rowSpan={cell.rowSpan}
                  style={{
                    background: cell.bg,
                    verticalAlign: cell.vAlign ?? "top",
                    borderTop: docxBorderCss(cell.borderTop),
                    borderRight: docxBorderCss(cell.borderRight),
                    borderBottom: docxBorderCss(cell.borderBottom),
                    borderLeft: docxBorderCss(cell.borderLeft),
                    padding: `0 ${CELL_PAD_X}px`,
                  }}
                >
                  <DocxBlocks blocks={cell.blocks} ctx={ctx} top={false} />
                </td>
              ))}
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}

function renderBlock(b: DocxBlock, key: number, ctx: RenderCtx, top: boolean): ReactNode {
  switch (b.type) {
    case "p":
      return <DocxParagraphView key={key} p={b} ctx={ctx} top={top} />;
    case "table":
      return <DocxTableView key={key} table={b} ctx={ctx} />;
    case "textbox":
      return (
        <div key={key} style={{ border: "1px solid #8c8c8c", padding: `4px ${CELL_PAD_X}px`, margin: "4px 0" }}>
          <DocxBlocks blocks={b.blocks} ctx={ctx} top={false} />
        </div>
      );
    case "pageBreak":
      return <div key={key} role="separator" style={{ borderTop: "1px dashed #b0b0b0", margin: "12px 0" }} />;
    default: {
      const never: never = b;
      return never;
    }
  }
}

/** 블록 묶음 — flex 세로 배치라 문단 앞뒤 간격(margin)이 겹치지 않고 Word 처럼 더해진다. */
function DocxBlocks({ blocks, ctx, top }: { blocks: DocxBlock[]; ctx: RenderCtx; top: boolean }) {
  // 쪽 나눔으로 갈린 문단(같은 at)을 새 글자 · 편집 상자로 바꿔 그릴 때는 첫 블록만 — 둘째부터 그리면 글자가 두 번 보인다.
  const replaced = new Set<number>();
  return (
    <div className="flex flex-col">
      {blocks.map((b, i) => {
        if (b.type === "p" && b.at !== undefined) {
          const st = docxParagraphEditState(ctx, b.at);
          if (st.editing || st.pendingText !== undefined) {
            if (replaced.has(b.at)) return null;
            replaced.add(b.at);
          }
        }
        return renderBlock(b, i, ctx, top);
      })}
    </div>
  );
}

/** 각주 · 미주 — 본문 끝 가는 줄 아래 목록. 앞의 화살표를 누르면 본문의 그 번호로 돌아간다. */
function DocxNotes({ kind, notes, ctx, backTitle }: { kind: NoteKind; notes: DocxNote[]; ctx: RenderCtx; backTitle: string }) {
  if (notes.length === 0) return null;
  return (
    <div className="flex flex-col" style={{ fontSize: "0.85em" }}>
      <div role="separator" style={{ borderTop: "1px solid #8c8c8c", width: "33%", margin: "20px 0 8px" }} />
      {notes.map((note, i) => (
        <div key={i} id={noteId(ctx, kind, i)} className="flex gap-1.5">
          <button
            type="button"
            title={backTitle}
            onClick={() => scrollToId(noteRefId(ctx, kind, i))}
            className="shrink-0 cursor-pointer self-start"
            style={{ color: DOCX_LINK_COLOR, fontSize: "0.8em", lineHeight: 1.6 }}
          >
            {/* 번호는 각주 본문이 스스로 찍는다(w:footnoteRef) — 여기 또 쓰면 "1 1" 이 된다. */}
            ↩
          </button>
          <div className="min-w-0 flex-1">
            <DocxBlocks blocks={note.blocks} ctx={ctx} top={false} />
          </div>
        </div>
      ))}
    </div>
  );
}

export default function DocxView({ projectId, path, rev }: { projectId: string; path: string; rev?: string }) {
  const msg = useMessages();
  const t = msg.office.docx;
  const pushToast = useUi((s) => s.pushToast);
  const [revParent, setRevParent] = useState(false);
  const revArgs = officeRevArgs(rev, revParent);
  const idBase = `docx${useId().replace(/[^a-zA-Z0-9_-]/g, "")}-`;
  // 파일은 밖(Word 저장·git checkout)에서 바뀐다 — 창이 다시 포커스되면 다시 읽는다. 커밋은 안 변하니 커밋 보기는 빼고.
  const q = useQuery({
    queryKey: ["docx", projectId, path, rev ?? null, revParent],
    queryFn: () => ipc.docxRead(projectId, path, revArgs),
    refetchOnWindowFocus: !rev,
  });
  const doc = q.data;
  const urls = useDocxImageUrls(doc?.images);
  const scrollRef = useRef<HTMLDivElement>(null);
  const [available, setAvailable] = useState(0);

  const hasDoc = !!doc;
  const rootRef = useRef<HTMLDivElement>(null);
  const find = useOfficeFind(rootRef);
  // 확대는 "폭에 맞춤" 배율에 곱하는 값(100 = 맞춤).
  const [zoom, setZoom] = useState(100);
  const zoomStep = (d: 1 | -1) => setZoom((z) => officeZoomStep(z, d));
  useOfficeCtrlWheelZoom(rootRef, hasDoc, zoomStep);
  // 종이 안 전부(본문 · 머리글 · 바닥글 · 각주)를 DOM 에서 찾는다. 커밋 보기 전환 · 다시 읽기는 doc 이 바뀌어 다시 찾는다.
  const [paperEl, setPaperEl] = useState<HTMLDivElement | null>(null);
  const edit = useOfficeTextEdit({
    projectId,
    path,
    rev,
    fileStamp: doc?.fileStamp,
    queryKey: ["docx", projectId, path],
    rootRef,
  });
  // 미저장 글자 · 편집 상자도 DOM 을 바꾼다 — 옛 Range 가 사라진 노드를 가리키지 않게 다시 찾는다.
  const findVersion = useMemo(() => [doc, edit.pending, edit.editing === null], [doc, edit.pending, edit.editing === null]);
  const findRanges = useOfficeFindRanges(paperEl, find.active, findVersion);
  const findCur = officeFindClamp(find.current, findRanges.length);
  useOfficeFindPaint(findRanges, findCur);

  useLayoutEffect(() => {
    const el = scrollRef.current;
    if (!el) return;
    const measure = () => setAvailable(el.clientWidth - PAPER_GUTTER * 2);
    measure();
    const ro = new ResizeObserver(measure);
    ro.observe(el);
    return () => ro.disconnect();
  }, [hasDoc]);

  const openButton = <OfficeOpenButton projectId={projectId} path={path} rev={rev} />;
  const revToggle = rev ? <OfficeRevToggle parent={revParent} onChange={setRevParent} /> : undefined;

  if (!doc) {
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

  const { page } = doc;
  const ctx: RenderCtx = {
    urls,
    openLink: (url) => void ipc.openExternalUrl(url).catch((e) => pushToast("error", errorMessage(e))),
    imageUnavailable: msg.office.common.imageUnavailable,
    charts: doc.charts,
    chartUnsupported: msg.office.common.chartUnsupported,
    contentWidth: page.width - page.marginLeft - page.marginRight,
    idBase,
    noteGoTitle: t.noteGoTitle,
    edit,
  };
  const parts = doc.parts;
  const scale = docxFitScale(available, page.width) * (zoom / 100);
  // 머리글 · 바닥글은 위 · 아래 여백 안에 옅게 — 여백을 넘치면 잘라 본문과 겹치지 않게 한다(Word 처럼 본문을 밀지는 않는다).
  const headerTop = Math.min(48, page.marginTop / 2);
  const footerBottom = Math.min(48, page.marginBottom / 2);

  return (
    <div
      ref={rootRef}
      tabIndex={-1}
      data-gpv="office-docx"
      onKeyDown={(e) => {
        if (!edit.onSaveKey(e)) find.onRootKeyDown(e);
      }}
      className="flex h-full min-w-0 flex-col bg-base outline-none"
    >
      <div className={OFFICE_TOOLBAR_CLS}>
        {revToggle}
        <div className="flex-1" />
        <OfficeTextSaveButtons edit={edit} />
        <OfficeZoomControls pct={zoom} onZoom={zoomStep} onFit={() => setZoom(100)} fitTitle={msg.office.zoom.fitTitle} />
        <button
          onClick={() => void q.refetch()}
          title={t.refreshTitle}
          className="flex shrink-0 items-center gap-1 rounded px-1.5 py-0.5 text-fg-dim hover:bg-raised hover:text-fg"
        >
          <RefreshCw size={12} className={q.isFetching ? "animate-spin" : undefined} /> {t.refresh}
        </button>
        {openButton}
      </div>
      {doc.truncated && (
        <div className="shrink-0 border-b border-edge bg-panel px-3 py-1 text-[11px] text-fg-dim">{t.truncated}</div>
      )}
      <div className="relative flex min-h-0 flex-1 flex-col">
        {find.open && (
          <OfficeFindBar
            inputRef={find.inputRef}
            query={find.query}
            current={findCur}
            total={findRanges.length}
            onQueryChange={find.setQuery}
            onStep={(d) => find.setCurrent(officeFindStep(findCur, findRanges.length, d))}
            onClose={find.close}
          />
        )}
        <div ref={scrollRef} className="min-h-0 flex-1 overflow-auto bg-[#e6e6e6]" style={{ padding: PAPER_GUTTER }}>
          {doc.blocks.length === 0 ? (
            <EmptyState title={t.emptyDoc} />
          ) : (
            // zoom 은 배치까지 줄여 바깥 높이 보정이 필요 없다(Chromium·WebKit 모두 지원 — 세 OS 웹뷰가 이 둘이다).
            <div
              ref={setPaperEl}
              className="relative mx-auto shadow select-text"
              style={{
                width: page.width,
                padding: `${page.marginTop}px ${page.marginRight}px ${page.marginBottom}px ${page.marginLeft}px`,
                background: "#fff",
                color: "#000",
                fontFamily: "Calibri, sans-serif",
                fontSize: (11 * 96) / 72,
                zoom: scale,
              }}
            >
              {doc.header && doc.header.length > 0 && (
                <div
                  className="absolute overflow-hidden"
                  style={{
                    top: headerTop,
                    left: page.marginLeft,
                    right: page.marginRight,
                    maxHeight: page.marginTop - headerTop,
                    opacity: 0.55,
                  }}
                >
                  <DocxBlocks blocks={doc.header} ctx={{ ...ctx, part: parts?.header }} top={false} />
                </div>
              )}
              <DocxBlocks blocks={doc.blocks} ctx={{ ...ctx, part: parts?.body }} top />
              <DocxNotes kind="foot" notes={doc.footnotes} ctx={{ ...ctx, part: parts?.footnotes }} backTitle={t.noteBackTitle} />
              <DocxNotes kind="end" notes={doc.endnotes} ctx={{ ...ctx, part: parts?.endnotes }} backTitle={t.noteBackTitle} />
              {doc.footer && doc.footer.length > 0 && (
                <div
                  className="absolute overflow-hidden"
                  style={{
                    bottom: footerBottom,
                    left: page.marginLeft,
                    right: page.marginRight,
                    maxHeight: page.marginBottom - footerBottom,
                    opacity: 0.55,
                  }}
                >
                  <DocxBlocks blocks={doc.footer} ctx={{ ...ctx, part: parts?.footer }} top={false} />
                </div>
              )}
            </div>
          )}
        </div>
      </div>
    </div>
  );
}
