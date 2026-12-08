// pptx 보기 — 슬라이드를 위에서 아래로 늘어놓는다(DOCS/office-viewer-design.md「③ PowerPoint 보기」). 상속·테마 색·번호는 Rust 가
// 끝냈고 여기서는 좌표 그대로 놓기만 한다. 꼴·서식 계산은 lib/pptx-render-style.ts.
// 문서는 신뢰할 수 없는 입력이다 — 글자는 React 텍스트 노드로만 넣고, 링크는 ipc.openExternalUrl(Rust 가 스킴 검사)로만 연다.

import { useQuery } from "@tanstack/react-query";
import { Play, RefreshCw, Volume2 } from "lucide-react";
import { useEffect, useId, useLayoutEffect, useMemo, useRef, useState, type CSSProperties, type ReactNode, type RefObject } from "react";

import type { Messages } from "../../i18n/messages";
import { useMessages } from "../../i18n/ui-language";
import { docxFitScale } from "../../lib/docx-render-style";
import {
  errorMessage,
  ipc,
  type PptxCell,
  type PptxParagraph,
  type PptxRun,
  type PptxShape,
  type PptxSlide,
  type PptxTextBody,
  type PptxView as PptxViewData,
} from "../../lib/ipc";
import { officeFindClamp, officeFindSegmentHits, officeFindStep, officeZoomStep } from "../../lib/office-find";
import { officePptxSlideWithPending } from "../../lib/office-text-pending";
import { pptxPresetGeometry } from "../../lib/pptx-preset-geometry";
import {
  pptxBulletStyle,
  pptxFillCss,
  pptxFindSegments,
  pptxGeomPath,
  pptxGradientVector,
  pptxParagraphStyle,
  pptxRunStyle,
  pptxShadowFilter,
  pptxStrokeProps,
} from "../../lib/pptx-render-style";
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

/** 회색 바탕에서 슬라이드 둘레 여백(px) — 배율 계산에서 뺀다. */
const GUTTER = 16;

interface RenderCtx {
  bag: OfficeMediaBag;
  openLink: (url: string) => void;
  t: Messages["office"]["pptx"];
  tc: Messages["office"]["common"];
  /** SVG defs id 접두사 — 같은 창에 보기가 둘이어도 겹치지 않게 */
  idBase: string;
  edit: OfficeTextEditSession;
  /** 지금 그리는 슬라이드의 부품 경로 — 문단 at 의 기준. 없으면 고칠 수 없다 */
  part?: string;
}

function slideMediaParts(slide: PptxSlide): { part: string; mime: string }[] {
  const out: { part: string; mime: string }[] = [];
  if (slide.bg?.kind === "image") out.push(slide.bg);
  for (const s of slide.shapes) {
    if (s.type === "pic") out.push(s);
    else if (s.type === "shape" && s.fill?.kind === "image") out.push(s.fill);
  }
  return out.filter((m) => officeMediaDrawable(m.part, m.mime));
}

function renderRun(run: PptxRun, key: number, ctx: RenderCtx): ReactNode {
  switch (run.t) {
    case "text": {
      const style = pptxRunStyle(run);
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
    case "break":
      return (
        <span key={key} style={{ fontSize: (run.fontSize * 96) / 72 }}>
          <br />
        </span>
      );
    default: {
      const never: never = run;
      return never;
    }
  }
}

function ParagraphView({ p, ctx }: { p: PptxParagraph; ctx: RenderCtx }) {
  const { edit, part } = ctx;
  const at = p.at;
  const ps = pptxParagraphStyle(p);
  if (edit.editing !== null && part !== undefined && edit.editing.part === part && edit.editing.at === at) {
    // 글자 크기는 슬라이드 px 그대로 — 슬라이드 층의 zoom 이 확대 배율을 같이 곱한다.
    const first = p.runs.find((r) => r.t === "text");
    const font = first?.t === "text" ? pptxRunStyle({ ...first, link: undefined }) : null;
    return (
      <div style={{ ...ps, textIndent: undefined }}>
        <OfficeParagraphEditor
          edit={edit}
          style={{
            fontSize: font?.fontSize ?? ps.fontSize,
            fontFamily: font?.fontFamily,
            fontWeight: font?.fontWeight,
            fontStyle: font?.fontStyle,
            color: font?.color,
            textAlign: p.align,
            lineHeight: ps.lineHeight,
            background: "rgba(255,255,255,0.92)",
          }}
        />
      </div>
    );
  }
  // 미저장 글자는 이미 모형(officePptxSlideWithPending)에 입혀져 온다 — 여기서는 표시 줄만.
  const pending = part !== undefined && at !== undefined && edit.pending.get(part)?.has(at) === true;
  const editable = edit.canEdit(part, at);
  const hasContent = p.runs.some((r) => r.t !== "text" || r.text !== "");
  return (
    <div
      className={editable ? OFFICE_EDITABLE_PARAGRAPH_CLS : undefined}
      onDoubleClick={editable && part !== undefined && at !== undefined ? () => edit.start(part, at) : undefined}
      style={pending ? { ...ps, ...OFFICE_PENDING_PARAGRAPH_STYLE } : ps}
    >
      {/* PowerPoint 도 빈 문단에는 글머리 기호를 찍지 않는다. */}
      {p.bullet && hasContent && (
        <span data-office-find-skip style={pptxBulletStyle(p)}>
          {p.bullet.text}
        </span>
      )}
      {p.runs.map((r, i) => renderRun(r, i, ctx))}
      {!hasContent && <br />}
    </div>
  );
}

const JUSTIFY = { top: "flex-start", middle: "center", bottom: "flex-end" } as const;

/** 글자 층 — 도형 위(절대 위치, 여백·세로 정렬이 여기)나 표 칸 안(여백·세로 정렬은 td 몫). 넘쳐도 자르지 않는다. */
function TextBody({ body, ctx, inCell }: { body: PptxTextBody; ctx: RenderCtx; inCell: boolean }) {
  const [l, top, r, b] = body.insets;
  const style: CSSProperties = {
    whiteSpace: body.wrap ? "pre-wrap" : "pre",
    overflowWrap: body.wrap ? "break-word" : undefined,
    // 세로쓰기는 근사 — vert270 은 vertical-rl 을 뒤집는다.
    writingMode: body.vert ? "vertical-rl" : undefined,
    transform: body.vert === "vert270" ? "rotate(180deg)" : undefined,
    ...(inCell ? null : { padding: `${top}px ${r}px ${b}px ${l}px`, justifyContent: JUSTIFY[body.anchor] }),
  };
  return (
    <div className={inCell ? "flex flex-col" : "absolute inset-0 flex flex-col"} style={style}>
      {body.paragraphs.map((p, i) => (
        <ParagraphView key={i} p={p} ctx={ctx} />
      ))}
    </div>
  );
}

/** 꼴 층(SVG) — 채우기·선. 뒤집기는 이 층에만 건다(글자까지 뒤집으면 거울 글씨가 된다). */
function ShapeGeometry({ s, id, ctx }: { s: Extract<PptxShape, { type: "shape" }>; id: string; ctx: RenderCtx }) {
  // 자유형은 Rust 가 상자 좌표로 풀어 준 path 를 그대로 쓴다(없으면 꼴 없이 글자만). 미리 정의된 꼴은 넓힌 표(adj 반영)를
  // 먼저 보고, 거기 없는 이름만 기본 꼴 함수로 내려간다.
  const preset = s.geom === "custom" ? null : pptxPresetGeometry(s.geom, s.w, s.h, s.adj);
  const d = s.geom === "custom" ? (s.path ?? null) : (preset?.d ?? pptxGeomPath(s.geom, s.w, s.h));
  // 채우지 않는 꼴 — 선 · 연결선 · 대괄호 따위. 화살촉은 이런 path 의 양 끝에 단다.
  const isLine = !!preset?.open || s.geom === "line";
  const stroke = pptxStrokeProps(s.line);
  if (!d || ((isLine || !s.fill) && stroke.stroke === "none")) return null;

  const defs: ReactNode[] = [];
  let fill = "none";
  if (!isLine && s.fill) {
    switch (s.fill.kind) {
      case "solid":
        fill = s.fill.color;
        break;
      case "gradient":
        defs.push(
          <linearGradient key="g" id={`${id}g`} {...pptxGradientVector(s.fill.angle)}>
            {s.fill.stops.map((st, i) => (
              <stop key={i} offset={st.pos / 100} stopColor={st.color} />
            ))}
          </linearGradient>,
        );
        fill = `url(#${id}g)`;
        break;
      case "image": {
        const st = officeMediaDrawable(s.fill.part, s.fill.mime) ? ctx.bag.parts.get(s.fill.part) : undefined;
        if (st?.status === "ready") {
          defs.push(
            <pattern key="p" id={`${id}p`} patternUnits="objectBoundingBox" width="1" height="1">
              <image href={st.url} width={s.w} height={s.h} preserveAspectRatio="none" />
            </pattern>,
          );
          fill = `url(#${id}p)`;
        }
        break;
      }
      default: {
        const never: never = s.fill;
        return never;
      }
    }
  }
  const arrow = isLine && s.line && (s.line.headArrow || s.line.tailArrow);
  if (arrow && s.line) {
    // markerUnits 기본(strokeWidth)이라 화살촉이 선 굵기를 따라 커진다. auto-start-reverse 로 머리 쪽은 바깥을 향한다.
    defs.push(
      <marker key="a" id={`${id}a`} viewBox="0 0 10 10" refX="10" refY="5" markerWidth="4" markerHeight="4" orient="auto-start-reverse">
        <path d="M0 0L10 5L0 10Z" fill={s.line.color} />
      </marker>,
    );
  }
  const flip = s.flipH || s.flipV ? `scale(${s.flipH ? -1 : 1}, ${s.flipV ? -1 : 1})` : undefined;
  const svg = (
    <svg
      className="absolute top-0 left-0 overflow-visible"
      width={Math.max(s.w, 1)}
      height={Math.max(s.h, 1)}
      style={{ transform: flip }}
    >
      {defs.length > 0 && <defs>{defs}</defs>}
      <path
        d={d}
        fill={fill}
        {...stroke}
        markerStart={arrow && s.line?.headArrow ? `url(#${id}a)` : undefined}
        markerEnd={arrow && s.line?.tailArrow ? `url(#${id}a)` : undefined}
      />
    </svg>
  );
  // 그림자는 뒤집기 바깥 층에 건다 — 같은 요소에 걸면 그림자 방향까지 뒤집힌다.
  const shadow = pptxShadowFilter(s.shadow);
  return shadow ? (
    <div className="absolute inset-0" style={{ filter: shadow }}>
      {svg}
    </div>
  ) : (
    svg
  );
}

/** 동영상 · 소리 포스터 위의 재생 표시 — 재생은 못 한다(CSP media-src 가 blob 을 막는다). */
function mediaBadge(kind: "video" | "audio", w: number, h: number, title: string): ReactNode {
  const size = Math.max(24, Math.min(96, Math.min(w, h) * 0.3));
  const Icon = kind === "video" ? Play : Volume2;
  return (
    <div title={title} className="absolute inset-0 flex items-center justify-center">
      <div
        className="flex items-center justify-center rounded-full"
        style={{ width: size, height: size, background: "rgba(0,0,0,0.45)", color: "#fff" }}
      >
        <Icon size={size / 2} />
      </div>
    </div>
  );
}

function cellBorder(b: PptxCell["borderTop"]): string | undefined {
  return b && `${Math.max(b.width, 0.75)}px solid ${b.color}`;
}

function TableView({ s, ctx }: { s: Extract<PptxShape, { type: "table" }>; ctx: RenderCtx }) {
  const width = s.colWidths.reduce((a, b) => a + b, 0);
  return (
    <table className="absolute top-0 left-0" style={{ tableLayout: "fixed", borderCollapse: "collapse", width: width || s.w }}>
      <colgroup>
        {s.colWidths.map((w, i) => (
          <col key={i} style={{ width: w }} />
        ))}
      </colgroup>
      <tbody>
        {s.rows.map((row, ri) => (
          <tr key={ri} style={{ height: row.height }}>
            {row.cells.map((c, ci) => {
              const [l, top, r, b] = c.text.insets;
              return (
                <td
                  key={ci}
                  colSpan={c.colSpan}
                  rowSpan={c.rowSpan}
                  style={{
                    background: c.fill,
                    borderTop: cellBorder(c.borderTop),
                    borderRight: cellBorder(c.borderRight),
                    borderBottom: cellBorder(c.borderBottom),
                    borderLeft: cellBorder(c.borderLeft),
                    padding: `${top}px ${r}px ${b}px ${l}px`,
                    verticalAlign: c.text.anchor,
                  }}
                >
                  <TextBody body={c.text} ctx={ctx} inCell />
                </td>
              );
            })}
          </tr>
        ))}
      </tbody>
    </table>
  );
}

function placeholderLabel(kind: Extract<PptxShape, { type: "placeholder" }>["kind"], t: RenderCtx["t"]): string {
  switch (kind) {
    case "chart":
      return t.placeholderChart;
    case "diagram":
      return t.placeholderDiagram;
    case "ole":
      return t.placeholderOle;
    case "media":
      return t.placeholderMedia;
    case "other":
      return t.placeholderOther;
  }
}

function ShapeView({ s, id, ctx }: { s: PptxShape; id: string; ctx: RenderCtx }) {
  let body: ReactNode;
  switch (s.type) {
    case "shape":
      body = (
        <>
          <ShapeGeometry s={s} id={id} ctx={ctx} />
          {s.text && <TextBody body={s.text} ctx={ctx} inCell={false} />}
        </>
      );
      break;
    case "pic": {
      const shadow = pptxShadowFilter(s.shadow);
      body = (
        <>
          <div className="absolute inset-0" style={shadow ? { filter: shadow } : undefined}>
            <OfficeMediaBox
              part={s.part}
              mime={s.mime}
              crop={s.crop}
              bag={ctx.bag}
              style={s.flipH || s.flipV ? { transform: `scale(${s.flipH ? -1 : 1}, ${s.flipV ? -1 : 1})` } : undefined}
            />
          </div>
          {s.media && mediaBadge(s.media, s.w, s.h, ctx.tc.mediaNoPlayback)}
        </>
      );
      break;
    }
    case "table":
      body = <TableView s={s} ctx={ctx} />;
      break;
    case "chart":
      body =
        s.chart.kind === "unsupported" ? (
          officePlaceholderBox(ctx.tc.chartUnsupported)
        ) : (
          <OfficeChartView chart={s.chart} width={s.w} height={s.h} />
        );
      break;
    case "placeholder":
      body = officePlaceholderBox(placeholderLabel(s.kind, ctx.t));
      break;
    default: {
      const never: never = s;
      return never;
    }
  }
  return (
    <div
      className="absolute"
      style={{ left: s.x, top: s.y, width: s.w, height: s.h, transform: s.rot ? `rotate(${s.rot}deg)` : undefined }}
    >
      {body}
    </div>
  );
}

function SlideFrame({
  slide,
  index,
  doc,
  scale,
  rootRef,
  need,
  ctx,
  findQuery,
  findK,
}: {
  slide: PptxSlide;
  index: number;
  doc: PptxViewData;
  scale: number;
  rootRef: RefObject<HTMLDivElement | null>;
  need: (part: string, mime: string) => void;
  ctx: RenderCtx;
  findQuery: string;
  /** 현재 찾기 결과가 이 슬라이드의 몇 번째 일치인가(pptxFindSegments 순서). 아니면 null */
  findK: number | null;
}) {
  const ref = useRef<HTMLDivElement>(null);
  const [visible, setVisible] = useState(false);
  const [frameEl, setFrameEl] = useState<HTMLDivElement | null>(null);
  // 현재 결과의 슬라이드로 먼저 간다 — 내용은 보여야 그려지므로(IntersectionObserver) DOM 표시는 그다음이다.
  useEffect(() => {
    if (findK !== null) frameEl?.scrollIntoView({ block: "center" });
    // findQuery: 검색어가 바뀌어도 같은 슬라이드의 같은 번호일 수 있다 — 그사이 스크롤해 떠났으면 다시 데려와야 한다.
  }, [findK, frameEl, findQuery]);
  // slide: 미저장 글자가 입혀지면 DOM 이 바뀐다 — 옛 Range 가 사라진 노드를 가리키지 않게 다시 찾는다.
  const findVersion = useMemo(() => [visible, slide], [visible, slide]);
  const findRanges = useOfficeFindRanges(findK !== null && visible ? frameEl : null, findQuery, findVersion);
  useOfficeFindPaint(findRanges, findK === null ? -1 : findK < findRanges.length ? findK : 0);
  // 슬라이드 1,000장을 다 그리면 첫 화면이 멎는다 — 위아래 한 화면 여유 안의 것만 내용을 그리고, 멀어지면 다시 빈 상자로
  // 돌린다(DOM 을 작게 유지한다. 그림은 문서 캐시에 남으니 돌아와도 다시 가져오지 않는다).
  useEffect(() => {
    const el = ref.current;
    const root = rootRef.current;
    if (!el || !root) return;
    const io = new IntersectionObserver(([e]) => setVisible(e.isIntersecting), { root, rootMargin: "100% 0px" });
    io.observe(el);
    return () => io.disconnect();
  }, [rootRef]);
  useEffect(() => {
    if (!visible) return;
    for (const m of slideMediaParts(slide)) need(m.part, m.mime);
  }, [visible, slide, need]);

  const w = doc.width * scale;
  const h = doc.height * scale;
  const slideCtx: RenderCtx = { ...ctx, part: slide.part };
  return (
    <div ref={setFrameEl} className="flex flex-col">
      <div data-office-find-skip className="mb-1 flex items-center gap-2 text-[11px]" style={{ color: "#555" }}>
        <span className="tabular-nums">{index + 1}</span>
        {slide.hidden && (
          <span title={ctx.t.hiddenTitle} className="rounded px-1" style={{ background: "#cfcfcf", color: "#444" }}>
            {ctx.t.hidden}
          </span>
        )}
      </div>
      <div ref={ref} className="shadow" style={{ width: w, height: h, background: "#fff", opacity: slide.hidden ? 0.45 : 1 }}>
        {visible && (
          // zoom 은 배치까지 줄여 바깥 크기 보정이 필요 없다(docx 와 같다 — WebView2 실측).
          <div
            className="relative overflow-hidden select-text"
            style={{
              width: doc.width,
              height: doc.height,
              zoom: scale,
              background: pptxFillCss(slide.bg) ?? "#fff",
              backgroundSize: "100% 100%",
              color: "#000",
              fontFamily: "Calibri, sans-serif",
            }}
          >
            {slide.bg?.kind === "image" && <OfficeMediaBox part={slide.bg.part} mime={slide.bg.mime} bag={ctx.bag} quiet />}
            {slide.shapes.map((s, i) => (
              <ShapeView key={i} s={s} id={`${ctx.idBase}s${index}-${i}`} ctx={slideCtx} />
            ))}
          </div>
        )}
      </div>
      {slide.notes && (
        <div className="mt-2 text-[12px] leading-5 whitespace-pre-wrap select-text" style={{ width: w, color: "#333" }}>
          {slide.notes}
        </div>
      )}
    </div>
  );
}

export default function PptxView({ projectId, path, rev }: { projectId: string; path: string; rev?: string }) {
  const msg = useMessages();
  const t = msg.office.pptx;
  const pushToast = useUi((s) => s.pushToast);
  const [revParent, setRevParent] = useState(false);
  const revArgs = officeRevArgs(rev, revParent);
  // 파일은 밖(PowerPoint 저장·git checkout)에서 바뀐다 — 창이 다시 포커스되면 다시 읽는다. 커밋은 안 변하니 커밋 보기는 빼고.
  const q = useQuery({
    queryKey: ["pptx", projectId, path, rev ?? null, revParent],
    queryFn: () => ipc.pptxRead(projectId, path, revArgs),
    refetchOnWindowFocus: !rev,
  });
  const doc = q.data;
  const { bag, need } = useOfficeMedia(projectId, path, revArgs, doc);
  const idBase = `pptx${useId().replace(/[^a-zA-Z0-9_-]/g, "")}-`;
  const scrollRef = useRef<HTMLDivElement>(null);
  const [available, setAvailable] = useState(0);

  const hasDoc = !!doc;
  const rootRef = useRef<HTMLDivElement>(null);
  const find = useOfficeFind(rootRef);
  // 확대는 "폭에 맞춤" 배율에 곱하는 값(100 = 맞춤). 창보다 넓어지면 가로로 스크롤한다.
  const [zoom, setZoom] = useState(100);
  const zoomStep = (d: 1 | -1) => setZoom((z) => officeZoomStep(z, d));
  useOfficeCtrlWheelZoom(rootRef, hasDoc, zoomStep);
  const edit = useOfficeTextEdit({
    projectId,
    path,
    rev,
    fileStamp: doc?.fileStamp,
    queryKey: ["pptx", projectId, path],
    rootRef,
  });
  // 미저장 글자를 입힌 슬라이드 — 큰 슬라이드 · 찾기가 같은 모형을 본다(편집이 없는 슬라이드는 같은 객체).
  const slides = useMemo(
    () => (doc ? doc.slides.map((s) => officePptxSlideWithPending(s, s.part === undefined ? undefined : edit.pending.get(s.part))) : []),
    [doc, edit.pending],
  );
  // 결과 수 · 순서는 모델에서 센다(안 보이는 슬라이드에는 DOM 이 없다). 커밋 보기 전환 · 다시 읽기는 doc 이 바뀌어 다시 센다.
  const findHits = useMemo(
    () =>
      find.active.trim()
        ? slides.flatMap((s, slide) =>
            officeFindSegmentHits(pptxFindSegments(s), find.active).map((_, k) => ({ slide, k })),
          )
        : [],
    [slides, find.active],
  );
  const findCur = officeFindClamp(find.current, findHits.length);
  const curHit = findCur >= 0 ? findHits[findCur] : undefined;

  useLayoutEffect(() => {
    const el = scrollRef.current;
    if (!el) return;
    const measure = () => setAvailable(el.clientWidth - GUTTER * 2);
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

  const ctx: RenderCtx = {
    bag,
    openLink: (url) => void ipc.openExternalUrl(url).catch((e) => pushToast("error", errorMessage(e))),
    t,
    tc: msg.office.common,
    idBase,
    edit,
  };
  const scale = docxFitScale(available, doc.width) * (zoom / 100);

  return (
    <div
      ref={rootRef}
      tabIndex={-1}
      data-gpv="office-pptx"
      onKeyDown={(e) => {
        if (!edit.onSaveKey(e)) find.onRootKeyDown(e);
      }}
      className="flex h-full min-w-0 flex-col bg-base outline-none"
    >
      <div className={OFFICE_TOOLBAR_CLS}>
        {revToggle}
        <span className="text-fg-muted">{t.slideCount(doc.slides.length)}</span>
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
            total={findHits.length}
            onQueryChange={find.setQuery}
            onStep={(d) => find.setCurrent(officeFindStep(findCur, findHits.length, d))}
            onClose={find.close}
          />
        )}
        <div ref={scrollRef} className="min-h-0 flex-1 overflow-auto bg-[#e6e6e6]" style={{ padding: GUTTER }}>
          {doc.slides.length === 0 ? (
            <EmptyState title={t.emptyDoc} />
          ) : (
            // w-max + mx-auto: 좁으면 가운데, 확대해 창보다 넓으면 왼쪽부터 놓여 가로 스크롤로 끝까지 닿는다
            // (items-center 만 두면 넘친 왼쪽이 스크롤 범위 밖으로 잘린다).
            <div className="mx-auto flex w-max flex-col items-center gap-6">
              {slides.map((slide, i) => (
                <SlideFrame
                  key={i}
                  slide={slide}
                  index={i}
                  doc={doc}
                  scale={scale}
                  rootRef={scrollRef}
                  need={need}
                  ctx={ctx}
                  findQuery={find.active}
                  findK={curHit?.slide === i ? curHit.k : null}
                />
              ))}
            </div>
          )}
        </div>
      </div>
    </div>
  );
}
