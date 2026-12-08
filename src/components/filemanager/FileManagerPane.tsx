import {
  ArrowLeft,
  ArrowUp,
  ArrowUpFromLine,
  ArrowDownToLine,
  ChevronDown,
  ChevronUp,
  Copy,
  FileArchive,
  FolderArchive,
  FolderPlus,
  Home,
  Link2,
  MoreVertical,
  Pencil,
  RefreshCw,
  Search,
  Trash2,
  X,
} from "lucide-react";
import { type ReactNode, useCallback, useEffect, useMemo, useRef, useState } from "react";

import { useMessages } from "../../i18n/ui-language";
import { fmtDate } from "../../i18n/format-locale";
import { copyWithToast } from "../../lib/clipboard";
import { fileIcon, folderIcon } from "../../lib/file-icon";
import { type FmSortKey, fmEntryTypeLabel, fmSortEntries } from "../../lib/fm-entry-sort";
import { type FmPathStyle, fmJoin, fmParent, fmZipName } from "../../lib/fm-paths";
import { formatBytes } from "../../lib/format";
import { errorMessage, type FmDirSize, type FmEntry, type FmTransferItem } from "../../lib/ipc";
import { useUi } from "../../stores/ui";
import { FileManagerPathBar } from "./FileManagerPathBar";

/** 행 높이가 고정이라 `scrollTop / ROW_H` 로 보일 구간을 바로 구한다(라이브러리 없이 창 자르기 — node_modules 같은 수만 행 폴더용). */
const ROW_H = 26;
const OVERSCAN = 8;
const COLS = "grid-cols-[minmax(0,1fr)_112px_64px_72px]";
/** 값 "1" = 숨김 파일을 감춘다. 기본(키 없음)은 보인다 — 개발 도구라 `.ssh`·`.env` 를 옮기는 일이 잦다. */
const HIDDEN_KEY = "gp:fm-hidden";

export interface FmPaneSource {
  list: (path: string) => Promise<FmEntry[]>;
  mkdir: (path: string) => Promise<void>;
  rename: (path: string, newName: string) => Promise<string>;
  remove: (paths: string[]) => Promise<void>;
  roots: () => Promise<string[]>;
  dirSizes: (dir: string, names: string[], onSize: (s: FmDirSize) => void) => Promise<void>;
  /** 이 PC 창만 — SFTP 에는 원격 실행이 없고 원격 데스크톱 호스트에는 그런 RPC 가 없다 */
  unzip?: (path: string) => Promise<string>;
  /** 원격 데스크톱 원격 창만 — 원격 PC 가 `dir` 안의 `names` 를 같은 폴더의 `zipName` 으로 묶게 전송 대기열에 넣는다 */
  zip?: (dir: string, names: string[], zipName: string) => void;
}

type PaneMenu = { x: number; y: number; kind: "row" | "more" };

function readHideHidden(): boolean {
  try {
    return localStorage.getItem(HIDDEN_KEY) === "1";
  } catch {
    return false; // 저장소를 못 읽으면 기본값(보임)
  }
}

function writeStorage(key: string, value: string): void {
  try {
    localStorage.setItem(key, value);
  } catch {
    /* 용량 초과·차단 — 기억만 못 할 뿐 화면은 그대로 동작한다 */
  }
}

function formatModified(ms: number | null): string {
  if (ms === null) return "";
  const d = new Date(ms);
  const p2 = (n: number) => String(n).padStart(2, "0");
  return `${fmtDate(d)} ${p2(d.getHours())}:${p2(d.getMinutes())}`;
}

function PaneMenuItem({ icon, label, danger, onClick }: { icon: ReactNode; label: string; danger?: boolean; onClick: () => void }) {
  return (
    <button
      role="menuitem"
      onClick={onClick}
      className={`flex w-full items-center gap-2 px-3 py-1.5 text-left hover:bg-raised ${danger ? "text-danger" : "text-fg-muted hover:text-fg"}`}
    >
      <span className="shrink-0">{icon}</span>
      <span className="truncate">{label}</span>
    </button>
  );
}

const toolBtn =
  "flex h-6 w-6 shrink-0 items-center justify-center rounded text-fg-dim hover:bg-raised hover:text-fg disabled:cursor-not-allowed disabled:opacity-40 disabled:hover:bg-transparent";

export function FileManagerPane({
  side,
  name,
  icon,
  pathStyle,
  home,
  source,
  deletePermanent,
  storageKey,
  refreshTick,
  canTransfer,
  onTransfer,
  onPathChange,
}: {
  side: "local" | "remote";
  name: string;
  icon: ReactNode;
  pathStyle: FmPathStyle;
  home: string;
  source: FmPaneSource;
  deletePermanent: boolean;
  /** 마지막 폴더를 기억할 localStorage 키 */
  storageKey: string;
  refreshTick: number;
  canTransfer: boolean;
  /** 이 창의 선택을 반대편으로 — 보내기/받기 버튼·우클릭·끌어 놓기가 모두 이것을 부른다 */
  onTransfer: (items: FmTransferItem[]) => void;
  onPathChange: (path: string) => void;
}) {
  const msg = useMessages();
  const t = msg.fileManager.pane;

  const [path, setPath] = useState("");
  const pathRef = useRef("");
  const [entries, setEntries] = useState<FmEntry[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [history, setHistory] = useState<string[]>([]);
  const [roots, setRoots] = useState<string[]>([]);
  const [sel, setSel] = useState<Set<string>>(new Set());
  const [cursor, setCursor] = useState<number | null>(null);
  const anchor = useRef<number | null>(null);
  const [sort, setSort] = useState<{ key: FmSortKey; desc: boolean }>({ key: "name", desc: false });
  const [dirSizes, setDirSizes] = useState<Map<string, FmDirSize>>(new Map());
  const [sizing, setSizing] = useState(false);
  const sizeScan = useRef(0);
  // 크기가 폴더마다 하나씩 와서(node_modules 면 수백 번) 한 프레임에 모아 한 번만 다시 그린다.
  const pendingSizes = useRef<FmDirSize[]>([]);
  const sizeFrame = useRef(0);
  useEffect(() => () => cancelAnimationFrame(sizeFrame.current), []);
  const [hideHidden, setHideHidden] = useState(readHideHidden);
  const [filterOpen, setFilterOpen] = useState(false);
  const [filter, setFilter] = useState("");
  const [menu, setMenu] = useState<PaneMenu | null>(null);
  const [ghost, setGhost] = useState<{ x: number; y: number; count: number } | null>(null);
  const suppressClick = useRef(false);

  const scroller = useRef<HTMLDivElement | null>(null);
  const [scrollTop, setScrollTop] = useState(0);
  const [viewH, setViewH] = useState(400);
  useEffect(() => {
    const el = scroller.current;
    if (!el) return;
    const ro = new ResizeObserver(() => setViewH(el.clientHeight));
    ro.observe(el);
    setViewH(el.clientHeight);
    return () => ro.disconnect();
  }, []);

  const seq = useRef(0);
  /** 폴더를 읽어 성공했을 때만 화면을 바꾼다 — 실패하면 지금 폴더에 머물고 사유만 보인다. */
  const go = useCallback(
    async (target: string, opts: { push?: boolean } = {}): Promise<boolean> => {
      const my = ++seq.current;
      setLoading(true);
      try {
        const list = await source.list(target);
        if (my !== seq.current) return false;
        const prev = pathRef.current;
        if (opts.push !== false && prev !== "" && prev !== target) setHistory((h) => [...h, prev]);
        pathRef.current = target;
        setPath(target);
        setEntries(list);
        setError(null);
        setSel((s) => {
          if (prev !== target) return new Set();
          const names = new Set(list.map((e) => e.name));
          return new Set([...s].filter((n) => names.has(n)));
        });
        if (prev !== target) {
          setCursor(null);
          anchor.current = null;
          setFilter("");
          if (scroller.current) scroller.current.scrollTop = 0;
        }
        writeStorage(storageKey, target);
        // 폴더가 0개여도 부른다 — 새 호출이 앞 폴더의 스캔을 멈추게 한다(Rust 쪽 계약).
        const scan = ++sizeScan.current;
        pendingSizes.current = [];
        if (prev !== target) setDirSizes(new Map());
        setSizing(true);
        const dirNames = list.filter((e) => e.kind === "dir").map((e) => e.name);
        source
          .dirSizes(target, dirNames, (s) => {
            if (scan !== sizeScan.current) return;
            pendingSizes.current.push(s);
            if (sizeFrame.current) return;
            sizeFrame.current = requestAnimationFrame(() => {
              sizeFrame.current = 0;
              const batch = pendingSizes.current;
              pendingSizes.current = [];
              if (batch.length > 0)
                setDirSizes((m) => {
                  const next = new Map(m);
                  for (const b of batch) next.set(b.name, b);
                  return next;
                });
            });
          })
          // 목록은 이미 보인다 — 크기를 못 재도 화면 오류로 올리지 않는다.
          .catch((e) => console.warn(`[file-manager] ${name} 폴더 크기 실패 — ${target}:`, e))
          .finally(() => {
            if (scan === sizeScan.current) setSizing(false);
          });
        return true;
      } catch (e) {
        if (my === seq.current) setError(t.loadFailed(target, errorMessage(e)));
        return false;
      } finally {
        if (my === seq.current) setLoading(false);
      }
    },
    [source, storageKey, t, name],
  );

  // 마운트: 마지막 폴더 → 안 열리면 홈. 루트 목록(드라이브)도 함께.
  useEffect(() => {
    let last: string | null = null;
    try {
      last = localStorage.getItem(storageKey);
    } catch {
      last = null; // 못 읽으면 홈에서 시작
    }
    void (async () => {
      const ok = last ? await go(last, { push: false }) : false;
      if (!ok) await go(home, { push: false });
    })();
    source
      .roots()
      .then(setRoots)
      .catch((e) => console.warn(`[file-manager] ${name} 루트 목록 실패:`, e));
    // 마운트 때 한 번만 — 원격이 바뀌면 부모가 key 로 이 창을 새로 만든다.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  useEffect(() => {
    if (path) onPathChange(path);
  }, [path, onPathChange]);

  const lastTick = useRef(refreshTick);
  useEffect(() => {
    if (refreshTick === lastTick.current) return;
    lastTick.current = refreshTick;
    if (pathRef.current) void go(pathRef.current, { push: false });
  }, [refreshTick, go]);

  const typeLabels = useMemo(() => ({ folder: t.typeFolder, link: t.typeLink, file: t.typeFile }), [t]);
  // 크기 정렬일 때만 폴더 크기가 순서를 바꾼다 — 다른 정렬은 크기가 올 때마다 다시 줄 세우지 않는다.
  const sizesForSort = sort.key === "size" ? dirSizes : null;
  const visible = useMemo(() => {
    const q = filter.trim().toLowerCase();
    const shown = entries.filter((e) => (!hideHidden || !e.name.startsWith(".")) && (q === "" || e.name.toLowerCase().includes(q)));
    return fmSortEntries(shown, sort.key, sort.desc, typeLabels, (n) => sizesForSort?.get(n)?.bytes);
  }, [entries, hideHidden, filter, sort, typeLabels, sizesForSort]);

  const selected = useMemo(() => visible.filter((e) => sel.has(e.name)), [visible, sel]);

  const refresh = () => {
    if (path) void go(path, { push: false });
  };
  const goUp = () => {
    const parent = fmParent(pathStyle, path);
    if (parent !== null) void go(parent);
  };
  const goBack = () => {
    const prev = history[history.length - 1];
    if (prev === undefined) return;
    void go(prev, { push: false }).then((ok) => {
      if (ok) setHistory((h) => h.slice(0, -1));
    });
  };
  const openEntry = (e: FmEntry) => {
    // 파일은 아무 일 없다 — 실수로 전송되지 않게(설계 Q1). 심볼릭 링크는 폴더일 수 있어 시도하고, 못 열면 사유가 뜬다.
    if (e.kind === "dir" || e.kind === "symlink") void go(fmJoin(pathStyle, path, e.name));
  };

  const fail = (e: unknown) => useUi.getState().pushToast("error", msg.fileManager.window.actionFailed(errorMessage(e)));
  const pathsOf = (list: FmEntry[]) => list.map((e) => fmJoin(pathStyle, path, e.name));
  const itemsOf = (list: FmEntry[]): FmTransferItem[] => list.map((e) => ({ path: fmJoin(pathStyle, path, e.name), isDir: e.kind === "dir" }));
  const nameError = (v: string) => (/[\\/]/.test(v) || v === "." || v === ".." ? t.nameInvalid : null);

  const newFolder = () =>
    useUi.getState().askPrompt({
      title: t.newFolderTitle,
      label: t.newFolderLabel,
      defaultValue: t.newFolderDefault,
      validate: nameError,
      onConfirm: (v) => {
        void source
          .mkdir(fmJoin(pathStyle, path, v))
          .then(() => go(path, { push: false }))
          .then(() => setSel(new Set([v])))
          .catch(fail);
      },
    });
  const rename = () => {
    const only = selected.length === 1 ? selected[0] : null;
    if (!only) return;
    useUi.getState().askPrompt({
      title: t.renameTitle,
      label: t.renameLabel,
      defaultValue: only.name,
      validate: nameError,
      onConfirm: (v) => {
        if (v === only.name) return;
        void source
          .rename(fmJoin(pathStyle, path, only.name), v)
          .then(() => go(path, { push: false }))
          .then(() => setSel(new Set([v])))
          .catch(fail);
      },
    });
  };
  const unzipTarget = source.unzip && selected.length === 1 && selected[0].kind === "file" && /\.zip$/i.test(selected[0].name) ? selected[0] : null;
  const unzip = () => {
    if (!source.unzip || !unzipTarget) return;
    const dir = path;
    useUi.getState().pushToast("info", t.unzipStarted(unzipTarget.name));
    void source
      .unzip(fmJoin(pathStyle, dir, unzipTarget.name))
      .then(async (out) => {
        const folder = out.split(/[\\/]/).filter(Boolean).pop() ?? out;
        // 큰 zip 은 오래 걸린다 — 그사이 다른 폴더로 갔으면 끌고 돌아오지 않는다.
        if (pathRef.current === dir && (await go(dir, { push: false }))) setSel(new Set([folder]));
        useUi.getState().pushToast("success", t.unzipDone(folder));
      })
      .catch(fail);
  };
  const zip = () => {
    if (!source.zip || selected.length === 0) return;
    const zipName = fmZipName(pathStyle, path, selected, entries.map((e) => e.name));
    source.zip(path, selected.map((e) => e.name), zipName);
  };
  const remove = () => {
    if (selected.length === 0) return;
    const list = selected;
    useUi.getState().askConfirm({
      title: t.deleteTitle,
      message: list.length === 1 ? t.deleteOne(list[0].name) : t.deleteMany(list.length),
      detail: deletePermanent ? t.deletePermanentNote : t.deleteTrashNote,
      confirmLabel: deletePermanent ? t.deletePermanentConfirm : t.deleteConfirm,
      danger: true,
      onConfirm: () => {
        void source
          .remove(pathsOf(list))
          .catch(fail)
          .finally(() => void go(path, { push: false }));
      },
    });
  };
  const transferSelected = () => {
    if (canTransfer && selected.length > 0) onTransfer(itemsOf(selected));
  };
  const toggleHidden = () => {
    const next = !hideHidden;
    setHideHidden(next);
    writeStorage(HIDDEN_KEY, next ? "1" : "0");
  };

  // ---- 선택 · 키보드 ----
  const ensureVisible = (i: number) => {
    const el = scroller.current;
    if (!el) return;
    const top = i * ROW_H;
    if (top < el.scrollTop) el.scrollTop = top;
    else if (top + ROW_H > el.scrollTop + el.clientHeight) el.scrollTop = top + ROW_H - el.clientHeight;
  };
  const selectRange = (from: number, to: number) => {
    const [a, b] = from <= to ? [from, to] : [to, from];
    setSel(new Set(visible.slice(a, b + 1).map((e) => e.name)));
  };
  const clickRow = (i: number, e: React.MouseEvent) => {
    if (suppressClick.current) {
      suppressClick.current = false;
      return;
    }
    const n = visible[i].name;
    if (e.shiftKey && anchor.current !== null) selectRange(anchor.current, i);
    else if (e.ctrlKey || e.metaKey) {
      setSel((s) => {
        const next = new Set(s);
        if (!next.delete(n)) next.add(n);
        return next;
      });
      anchor.current = i;
    } else {
      setSel(new Set([n]));
      anchor.current = i;
    }
    setCursor(i);
  };
  const moveCursor = (to: number, extend: boolean) => {
    if (visible.length === 0) return;
    const i = Math.max(0, Math.min(visible.length - 1, to));
    if (extend && anchor.current !== null) selectRange(anchor.current, i);
    else {
      setSel(new Set([visible[i].name]));
      anchor.current = i;
    }
    setCursor(i);
    ensureVisible(i);
  };
  const onGridKey = (e: React.KeyboardEvent) => {
    const page = Math.max(1, Math.floor(viewH / ROW_H) - 1);
    const at = cursor ?? -1;
    const handled = (fn: () => void) => {
      e.preventDefault();
      fn();
    };
    switch (e.key) {
      case "ArrowDown":
        return handled(() => moveCursor(at + 1, e.shiftKey));
      case "ArrowUp":
        return handled(() => moveCursor(at < 0 ? 0 : at - 1, e.shiftKey));
      case "PageDown":
        return handled(() => moveCursor(at + page, e.shiftKey));
      case "PageUp":
        return handled(() => moveCursor(at - page, e.shiftKey));
      case "Home":
        return handled(() => moveCursor(0, e.shiftKey));
      case "End":
        return handled(() => moveCursor(visible.length - 1, e.shiftKey));
      case "Enter":
        return handled(() => {
          const target = cursor !== null ? visible[cursor] : selected[0];
          if (target) openEntry(target);
        });
      case "Backspace":
        return handled(goUp);
      case "F2":
        return handled(rename);
      case "Delete":
        return handled(remove);
      case "F5":
        return handled(refresh);
      case "Escape":
        return handled(() => setSel(new Set()));
      case "a":
      case "A":
        if (e.ctrlKey || e.metaKey) handled(() => setSel(new Set(visible.map((v) => v.name))));
        return;
      default:
        return;
    }
  };

  // ---- 끌어 놓기: HTML5 DnD 는 WebView2 에서 불안정해 포인터 이벤트로 직접 한다 ----
  const startDrag = (e: React.PointerEvent, i: number) => {
    suppressClick.current = false;
    if (e.button !== 0 || !canTransfer) return;
    const row = visible[i];
    const plain = !e.ctrlKey && !e.metaKey && !e.shiftKey;
    // 선택에 없는 행을 끌면 그 행만 끌린다 — 끌기 전에 선택해 두어야 눈에 보이는 것과 보내는 것이 같다.
    const dragged = sel.has(row.name) ? selected : [row];
    if (plain && !sel.has(row.name)) {
      setSel(new Set([row.name]));
      anchor.current = i;
      setCursor(i);
    }
    const sx = e.clientX;
    const sy = e.clientY;
    let dragging = false;
    const move = (ev: PointerEvent) => {
      if (!dragging && Math.hypot(ev.clientX - sx, ev.clientY - sy) > 6) dragging = true;
      if (dragging) setGhost({ x: ev.clientX, y: ev.clientY, count: dragged.length });
    };
    const end = (ev: PointerEvent) => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", end);
      window.removeEventListener("pointercancel", end);
      setGhost(null);
      if (!dragging) return;
      suppressClick.current = true;
      if (ev.type === "pointercancel") return;
      const dropSide = document.elementFromPoint(ev.clientX, ev.clientY)?.closest("[data-fm-pane]")?.getAttribute("data-fm-pane");
      if (dropSide && dropSide !== side) onTransfer(itemsOf(dragged));
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", end);
    window.addEventListener("pointercancel", end);
  };

  const first = Math.max(0, Math.floor(scrollTop / ROW_H) - OVERSCAN);
  const last = Math.min(visible.length, Math.ceil((scrollTop + viewH) / ROW_H) + OVERSCAN);
  const rows = visible.slice(first, last);
  const atRoot = fmParent(pathStyle, path) === null;
  const activeRoot = roots.find((r) => path.toLowerCase().startsWith(r.replace(/[\\/]+$/, "").toLowerCase())) ?? "";
  const sortHeader = (key: FmSortKey, label: string, extra = "") => (
    <button
      role="columnheader"
      aria-sort={sort.key === key ? (sort.desc ? "descending" : "ascending") : "none"}
      title={t.sortBy(label)}
      onClick={() => setSort((s) => (s.key === key ? { key, desc: !s.desc } : { key, desc: false }))}
      className={`flex items-center gap-0.5 truncate px-2 text-left hover:bg-raised hover:text-fg ${extra}`}
    >
      <span className="truncate">{label}</span>
      {sort.key === key && (sort.desc ? <ChevronDown size={11} /> : <ChevronUp size={11} />)}
    </button>
  );

  const transferBtn = (
    <button
      data-gpv={`fm-${side === "local" ? "send" : "receive"}`}
      title={side === "local" ? t.sendTitle : t.receiveTitle}
      disabled={!canTransfer || selected.length === 0}
      onClick={transferSelected}
      className="flex h-6 shrink-0 items-center gap-1 rounded border border-edge px-2 text-[12px] text-fg-muted hover:bg-raised hover:text-fg disabled:cursor-not-allowed disabled:opacity-40 disabled:hover:bg-transparent"
    >
      {side === "local" ? (
        <>
          {t.send} <ArrowUpFromLine size={12} className="rotate-90" />
        </>
      ) : (
        <>
          <ArrowDownToLine size={12} className="rotate-90" /> {t.receive}
        </>
      )}
    </button>
  );
  const tools = (
    <div className="flex items-center gap-0.5">
      <button title={t.home} aria-label={t.home} onClick={() => void go(home)} className={toolBtn}>
        <Home size={14} />
      </button>
      <button title={t.newFolder} aria-label={t.newFolder} onClick={newFolder} className={toolBtn}>
        <FolderPlus size={14} />
      </button>
      <button title={t.delete} aria-label={t.delete} disabled={selected.length === 0} onClick={remove} className={toolBtn}>
        <Trash2 size={14} />
      </button>
      <button
        title={t.more}
        aria-label={t.more}
        aria-haspopup="menu"
        onClick={(e) => {
          const r = e.currentTarget.getBoundingClientRect();
          setMenu({ x: r.left, y: r.bottom + 2, kind: "more" });
        }}
        className={toolBtn}
      >
        <MoreVertical size={14} />
      </button>
    </div>
  );

  return (
    <section
      data-fm-pane={side}
      data-gpv={`fm-pane-${side}`}
      aria-label={name}
      className="flex min-w-0 flex-1 flex-col bg-base text-[12px]"
    >
      <div className="flex h-8 shrink-0 items-center gap-1.5 border-b border-edge bg-panel px-2">
        <span className="text-fg-dim">{icon}</span>
        <span className="min-w-0 flex-1 truncate font-medium">{name}</span>
        {loading && <RefreshCw size={12} className="animate-spin text-fg-dim" aria-label={t.loading} />}
      </div>

      <div className="flex shrink-0 items-center gap-1 px-2 pt-1.5">
        <button title={t.back} aria-label={t.back} disabled={history.length === 0} onClick={goBack} className={toolBtn}>
          <ArrowLeft size={14} />
        </button>
        <button title={t.up} aria-label={t.up} disabled={atRoot} onClick={goUp} className={toolBtn}>
          <ArrowUp size={14} />
        </button>
        {roots.length > 1 && (
          <select
            aria-label={t.drive}
            title={t.drive}
            value={activeRoot}
            onChange={(e) => void go(e.target.value)}
            className="h-6 shrink-0 rounded border border-edge bg-base px-1 text-[12px]"
          >
            {activeRoot === "" && <option value="" />}
            {roots.map((r) => (
              <option key={r} value={r}>
                {r}
              </option>
            ))}
          </select>
        )}
        <FileManagerPathBar style={pathStyle} path={path} onGo={(p) => void go(p)} />
        {filterOpen ? (
          <div className="flex h-6 w-32 shrink-0 items-center rounded border border-accent bg-base pl-1.5">
            <input
              autoFocus
              aria-label={t.filter}
              placeholder={t.filterPlaceholder}
              value={filter}
              spellCheck={false}
              onChange={(e) => setFilter(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Escape") {
                  setFilter("");
                  setFilterOpen(false);
                }
              }}
              className="min-w-0 flex-1 bg-transparent text-[12px] outline-none"
            />
            <button
              title={t.filterClear}
              aria-label={t.filterClear}
              onClick={() => {
                setFilter("");
                setFilterOpen(false);
              }}
              className="px-1 text-fg-dim hover:text-fg"
            >
              <X size={12} />
            </button>
          </div>
        ) : (
          <button title={t.filter} aria-label={t.filter} onClick={() => setFilterOpen(true)} className={toolBtn}>
            <Search size={14} />
          </button>
        )}
        <button title={t.refresh} aria-label={t.refresh} onClick={refresh} className={toolBtn}>
          <RefreshCw size={14} />
        </button>
      </div>

      <div className="flex shrink-0 items-center justify-between gap-2 px-2 py-1.5">
        {side === "local" ? (
          <>
            {tools}
            {transferBtn}
          </>
        ) : (
          <>
            {transferBtn}
            {tools}
          </>
        )}
      </div>

      {error && (
        <div role="alert" className="mx-2 mb-1 break-all rounded border border-danger/40 bg-danger/10 px-2 py-1 text-[11px] text-danger">
          {error}
        </div>
      )}

      <div
        role="grid"
        aria-label={t.gridLabel(name)}
        aria-rowcount={visible.length}
        aria-multiselectable
        tabIndex={0}
        onKeyDown={onGridKey}
        onContextMenu={(e) => {
          e.preventDefault();
          setMenu({ x: e.clientX, y: e.clientY, kind: "row" });
        }}
        className="mx-2 flex min-h-0 flex-1 flex-col overflow-hidden rounded border border-edge outline-none focus-visible:border-accent"
      >
        <div role="row" className={`grid h-6 shrink-0 ${COLS} border-b border-edge bg-panel text-[11px] text-fg-dim`}>
          {sortHeader("name", t.colName)}
          {sortHeader("mtime", t.colModified)}
          {sortHeader("type", t.colType)}
          {sortHeader("size", t.colSize, "justify-end")}
        </div>
        <div ref={scroller} onScroll={(e) => setScrollTop(e.currentTarget.scrollTop)} className="relative min-h-0 flex-1 overflow-y-auto overflow-x-hidden">
          {visible.length === 0 && (
            <div className="px-3 py-6 text-center text-fg-dim">{loading ? t.loading : filter.trim() !== "" ? t.emptyFiltered : t.empty}</div>
          )}
          <div role="rowgroup" style={{ height: visible.length * ROW_H, position: "relative" }}>
            {rows.map((e, k) => {
              const i = first + k;
              const isSel = sel.has(e.name);
              const { Icon, color } = e.kind === "symlink" ? { Icon: Link2, color: undefined } : e.kind === "dir" ? folderIcon(false) : fileIcon(e.name);
              const dirSize = e.kind === "dir" ? dirSizes.get(e.name) : undefined;
              const sizeText =
                e.kind !== "dir"
                  ? formatBytes(e.size)
                  : dirSize
                    ? `${formatBytes(dirSize.bytes)}${dirSize.complete ? "" : "+"}`
                    : sizing
                      ? "…"
                      : "";
              return (
                <div
                  key={e.name}
                  role="row"
                  aria-selected={isSel}
                  aria-rowindex={i + 1}
                  data-gpv="fm-row"
                  style={{ position: "absolute", top: i * ROW_H, left: 0, right: 0, height: ROW_H }}
                  onPointerDown={(ev) => startDrag(ev, i)}
                  onClick={(ev) => clickRow(i, ev)}
                  onDoubleClick={() => openEntry(e)}
                  onContextMenu={(ev) => {
                    ev.preventDefault();
                    ev.stopPropagation();
                    if (!sel.has(e.name)) {
                      setSel(new Set([e.name]));
                      anchor.current = i;
                      setCursor(i);
                    }
                    setMenu({ x: ev.clientX, y: ev.clientY, kind: "row" });
                  }}
                  className={`grid select-none items-center ${COLS} ${isSel ? "bg-selection" : "hover:bg-raised"} ${
                    cursor === i ? "outline outline-1 -outline-offset-1 outline-accent/50" : ""
                  }`}
                >
                  <span role="gridcell" className="flex min-w-0 items-center gap-1.5 px-2" title={e.name}>
                    <Icon size={13} color={color} className={`shrink-0 ${color ? "" : "text-fg-dim"}`} />
                    <span className="truncate">{e.name}</span>
                  </span>
                  <span role="gridcell" className="truncate px-2 text-fg-dim">
                    {formatModified(e.mtimeMs)}
                  </span>
                  <span role="gridcell" className="truncate px-2 text-fg-dim">
                    {fmEntryTypeLabel(e, typeLabels)}
                  </span>
                  <span
                    role="gridcell"
                    title={dirSize && !dirSize.complete ? t.sizePartial : undefined}
                    className="truncate px-2 text-right text-fg-dim"
                  >
                    {sizeText}
                  </span>
                </div>
              );
            })}
          </div>
        </div>
      </div>
      <div className="shrink-0 px-3 py-1 text-[11px] text-fg-dim">{t.counts(visible.length, selected.length)}</div>

      {menu && (
        <>
          <div
            className="fixed inset-0 z-[53]"
            onClick={() => setMenu(null)}
            onContextMenu={(e) => {
              e.preventDefault();
              setMenu(null);
            }}
          />
          <div
            role="menu"
            style={{ left: Math.min(menu.x, window.innerWidth - 200), top: Math.min(menu.y, window.innerHeight - 220) }}
            className="fixed z-[54] min-w-[180px] cursor-auto rounded border border-edge bg-panel py-1 text-[12px] font-normal shadow-lg"
          >
            {menu.kind === "more" ? (
              <>
                <label className="flex cursor-pointer items-center gap-2 px-3 py-1.5 text-fg-muted hover:bg-raised hover:text-fg">
                  <input
                    type="checkbox"
                    checked={!hideHidden}
                    onChange={() => {
                      toggleHidden();
                      setMenu(null);
                    }}
                  />
                  {t.showHidden}
                </label>
                <PaneMenuItem
                  icon={<Pencil size={13} />}
                  label={t.rename}
                  onClick={() => {
                    setMenu(null);
                    rename();
                  }}
                />
              </>
            ) : (
              <>
                {canTransfer && selected.length > 0 && (
                  <PaneMenuItem
                    icon={side === "local" ? <ArrowUpFromLine size={13} className="rotate-90" /> : <ArrowDownToLine size={13} className="rotate-90" />}
                    label={side === "local" ? t.sendMenu : t.receiveMenu}
                    onClick={() => {
                      setMenu(null);
                      transferSelected();
                    }}
                  />
                )}
                {unzipTarget && (
                  <PaneMenuItem
                    icon={<FolderArchive size={13} />}
                    label={t.unzip}
                    onClick={() => {
                      setMenu(null);
                      unzip();
                    }}
                  />
                )}
                {source.zip && selected.length > 0 && (
                  <PaneMenuItem
                    icon={<FileArchive size={13} />}
                    label={t.zip}
                    onClick={() => {
                      setMenu(null);
                      zip();
                    }}
                  />
                )}
                {selected.length === 1 && (
                  <PaneMenuItem
                    icon={<Pencil size={13} />}
                    label={t.rename}
                    onClick={() => {
                      setMenu(null);
                      rename();
                    }}
                  />
                )}
                {selected.length > 0 && (
                  <PaneMenuItem
                    icon={<Trash2 size={13} />}
                    label={t.delete}
                    danger
                    onClick={() => {
                      setMenu(null);
                      remove();
                    }}
                  />
                )}
                <PaneMenuItem
                  icon={<FolderPlus size={13} />}
                  label={t.newFolder}
                  onClick={() => {
                    setMenu(null);
                    newFolder();
                  }}
                />
                <PaneMenuItem
                  icon={<Copy size={13} />}
                  label={t.copyPath}
                  onClick={() => {
                    setMenu(null);
                    copyWithToast(selected.length > 0 ? pathsOf(selected).join("\n") : path);
                  }}
                />
              </>
            )}
          </div>
        </>
      )}

      {ghost && (
        <div
          style={{ left: ghost.x + 12, top: ghost.y + 12 }}
          className="pointer-events-none fixed z-[70] rounded border border-accent bg-panel px-2 py-0.5 text-[12px] text-fg shadow-lg"
        >
          {t.dragGhost(ghost.count)}
        </div>
      )}
    </section>
  );
}
