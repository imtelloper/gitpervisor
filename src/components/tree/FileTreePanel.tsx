import {
  ArrowDown,
  ArrowUp,
  ChevronDown,
  ChevronRight,
  ChevronsLeft,
  ClipboardCopy,
  ClipboardPaste,
  Copy,
  CopyPlus,
  Database,
  ExternalLink,
  FilePenLine,
  FilePlus,
  FolderPlus,
  Globe,
  Image as ImageIcon,
  ImageDown,
  Info,
  Link,
  Pencil,
  PencilLine,
  Play,
  Star,
  Trash2,
  Type,
  X,
} from "lucide-react";
import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";

import { useQueryClient } from "@tanstack/react-query";

import { fmtDate, fmtDateTime, fmtInt } from "../../i18n/format-locale";
import { currentMessages, useMessages } from "../../i18n/ui-language";
import { copyFilesWithToast, copyWithToast } from "../../lib/clipboard";
import { fileIcon, folderIcon } from "../../lib/file-icon";
import {
  bytesToBase64,
  encodeCanvas,
  extOf,
  FORMATS,
  type ImgFormat,
  loadImage,
} from "../../lib/image-codec";
import {
  FILE_KIND_TABS,
  fileKindOf,
  fileKindTabCounts,
  sortKindFiles,
  type FileKindSort,
  type FileKindTab,
} from "../../lib/fileKinds";
import { offerFfmpegForFilmvisor } from "../../lib/filmvisor-ffmpeg-offer";
import { openDocWindow, openFolderWindow } from "../../lib/floating";
import { formatBytes } from "../../lib/format";
import { errorMessage, ipc, isIpcError } from "../../lib/ipc";
import { logFatal } from "../../lib/logging";
import type { ChangeKind, DirEntry, FavoriteFile, FileChange, RepoStatus, TreeKindFile } from "../../lib/ipc";
import { isHtml, isImage, isPdf, isVideo } from "../../lib/language-map";
import { joinPath, parentDir, validateEntryName } from "../../lib/path";
import { isSqliteFileName, openSqliteFile } from "../../lib/sqlite-file";
import { collectDropped, droppedSources, importDropped, type DroppedItem, type ImportResult } from "../../lib/treeImport";
import { usePanelCollapsed, usePanelHeight, usePanelWidth } from "../../lib/use-panel-width";
import {
  invalidateAfterMove,
  keys,
  useCreateDir,
  useCreateFile,
  useDeletePath,
  useDir,
  useExpandedDirsPrefetch,
  useProjects,
  useRenamePath,
  useDuplicatePath,
  usePasteClipboardFiles,
  useSaveImage,
  useSetProjectLogo,
  useSettings,
  useStatus,
  useTreeKindFiles,
  useUpdateSettings,
} from "../../queries";
import { isPreviewUrl, useBrowsers } from "../../stores/browser";
import {
  finishImageConvertJob,
  isImageConvertCancelled,
  startImageConvertJob,
  updateImageConvertJob,
} from "../../stores/imageConvertJobs";
import { useOccludesWebview } from "../../stores/occlusion";
import { useTerminals } from "../../stores/terminals";
import { useTreeState } from "../../stores/treeState";
import { selectActiveDiff, selectBlockingOverlay, useUi } from "../../stores/ui";
import { CollapsedPanelStrip } from "../common/CollapsedPanelStrip";
import { DragGhost, type DragGhostHandle } from "../common/DragGhost";
import { useFigvisorAvailable, useFilmvisorAvailable, usePdfvisorAvailable } from "../launcher/BundledEditorTools";
import { sameFavoriteFile } from "../launcher/FavoriteFilesTool";
import { officeAppForFile, useOfficeApps, useOpenOfficeApp } from "../launcher/OfficeAppTools";
import { ProjectLogo } from "../common/ProjectLogo";
import { ResizeHandle } from "../common/ResizeHandle";
import { PathPropertiesDialog, type PropsTarget, usePathProperties } from "./PathPropertiesDialog";

const INDENT = 12;

// ── git 변경 색상 (JetBrains 컨벤션: 수정=파랑, 추가=초록, 삭제=회색, untracked=빨강) ──
function colorClassOf(kind: ChangeKind): string {
  switch (kind) {
    case "added":
      return "text-add";
    case "deleted":
      return "text-del";
    case "conflicted":
      return "text-danger";
    case "untracked":
      return "text-untrk";
    default:
      return "text-mod"; // modified / renamed / typechange
  }
}

interface TreeStatus {
  /** repo-상대 경로 → 변경 종류 */
  fileKind: Map<string, ChangeKind>;
  /** 하위에 변경이 있는 디렉토리(repo-상대 경로) */
  dirChanged: Set<string>;
}

/** RepoStatus → 파일/디렉토리 변경 맵. 우선순위: untracked < staged < unstaged < conflicted. */
function buildTreeStatus(status: RepoStatus | undefined): TreeStatus {
  const fileKind = new Map<string, ChangeKind>();
  const dirChanged = new Set<string>();
  if (status) {
    const apply = (changes: FileChange[]) => {
      for (const c of changes) {
        fileKind.set(c.path, c.kind);
        // 조상 디렉토리를 모두 "변경 포함"으로 표시
        let idx = c.path.lastIndexOf("/");
        while (idx > 0) {
          dirChanged.add(c.path.slice(0, idx));
          idx = c.path.lastIndexOf("/", idx - 1);
        }
      }
    };
    apply(status.untracked);
    apply(status.staged);
    apply(status.unstaged);
    apply(status.conflicted);
  }
  return { fileKind, dirChanged };
}

const TreeStatusCtx = createContext<TreeStatus | null>(null);

interface TreeMenu {
  x: number;
  y: number;
  path: string;
  name: string;
  isDir: boolean;
  /** 트리 빈 영역 우클릭(루트 대상) — 메뉴는 "새 폴더"만 표시 */
  root?: boolean;
}
const TreeMenuCtx = createContext<(m: TreeMenu) => void>(() => {});

/** 파일 행 상호작용(멀티선택·더블클릭 실행) — 깊은 트리 노드에 prop 드릴 없이 전달. */
interface TreeRowApi {
  /** 멀티선택된 파일 경로 집합 */
  sel: Set<string>;
  /** 클릭 — Ctrl/Cmd면 멀티선택 토글, 아니면 단일선택(diff) + 멀티선택 해제 */
  onClick: (path: string, e: React.MouseEvent) => void;
  /** 더블클릭 — 실행 파일이면 즉시 실행 */
  onDouble: (path: string, name: string) => void;
  /** 폴더 클릭 — 선택만 한다(펼치기는 더블클릭·화살표). Ctrl/Cmd면 멀티선택 토글 */
  onFolderClick: (path: string, e: React.MouseEvent) => void;
}
const TreeRowCtx = createContext<TreeRowApi | null>(null);

// 더블클릭으로 실행할 수 있는 파일 확장자(Windows 실행 파일 + macOS dmg). 프론트 1차 게이트.
// 플랫폼 구분은 안 한다 — 실행은 OS 기본 핸들러(open/ShellExecute)가 판단하고, 핸들러가
// 없는 플랫폼에서는 에러 토스트로 끝난다.
const EXEC_EXT = new Set(["exe", "bat", "cmd", "com", "msi", "dmg"]);

/** 우클릭한 행이 멀티선택 안이면 선택 전체를 지운다 — 고른 폴더 아래 항목은 뺀다(폴더째 지워지니 따로 부르면 NOT_FOUND). */
function deleteTargetsOf(path: string, sel: Set<string>): string[] {
  if (sel.size < 2 || !sel.has(path)) return [path];
  const all = [...sel];
  return all.filter((p) => !all.some((q) => p.startsWith(`${q}/`)));
}

/** 일괄 변환 동시 처리 수 — 백엔드 보기 줄(HEIC 해독)이 2칸이라 하나 더 두면 캔버스 인코딩이 다음 해독과 겹친다. */
const CONVERT_PARALLEL = 3;

/** 변환본의 형제 경로 — 같은 폴더, 확장자만 대상 형식으로. */
function convertTargetOf(relPath: string, fmt: ImgFormat): string {
  const slash = relPath.lastIndexOf("/");
  const baseName = relPath.slice(slash + 1);
  const dot = baseName.lastIndexOf(".");
  const stem = dot > 0 ? baseName.slice(0, dot) : baseName;
  return `${relPath.slice(0, slash + 1)}${stem}.${extOf(fmt)}`;
}

function formatLabelOf(fmt: ImgFormat): string {
  return FORMATS.find((f) => f.id === fmt)?.label ?? fmt;
}
function isRunnable(name: string): boolean {
  const dot = name.lastIndexOf(".");
  return dot >= 0 && EXEC_EXT.has(name.slice(dot + 1).toLowerCase());
}

function FileRow({
  name,
  path,
  isIgnored,
  depth,
}: {
  name: string;
  path: string;
  isIgnored: boolean;
  depth: number;
}) {
  // 강조 기준은 **활성 뷰어 패널**이 보는 파일이다(분할 시 패널을 옮기면 강조도 따라간다).
  const activeDiff = useUi(selectActiveDiff);
  const ts = useContext(TreeStatusCtx);
  const openMenu = useContext(TreeMenuCtx);
  const row = useContext(TreeRowCtx);
  const { Icon, color } = fileIcon(name);
  const multi = row?.sel.has(path) ?? false;
  const selected =
    multi ||
    (activeDiff?.target.mode === "file" && activeDiff.target.path === path);
  const kind = ts?.fileKind.get(path);
  const nameColor = kind ? colorClassOf(kind) : "";

  return (
    <div
      data-tree-file={path}
      data-tree-path={path}
      onClick={(e) => row?.onClick(path, e)}
      onDoubleClick={() => row?.onDouble(path, name)}
      onContextMenu={(e) => {
        e.preventDefault();
        e.stopPropagation(); // 빈 영역(컨테이너) 핸들러로 버블링 막기
        openMenu({ x: e.clientX, y: e.clientY, path, name, isDir: false });
      }}
      title={path}
      data-tree-row
      style={{ paddingLeft: depth * INDENT + 8 }}
      className={`flex cursor-pointer items-center gap-1.5 whitespace-nowrap py-0.5 pr-3 ${
        selected ? "bg-selection" : "hover:bg-raised"
      } ${isIgnored ? "italic text-fg-dim" : ""}`}
    >
      <span className="w-[13px] shrink-0" />
      <Icon size={14} color={color} className="shrink-0" />
      <span className={nameColor}>{name}</span>
    </div>
  );
}

// ── 종류별 탭: 프로젝트 전체에서 그 종류의 파일을 평평한 목록으로 ──

/** 트리 행과 같은 data-tree-* 속성을 단다 — 멀티선택 범위(DOM 순서)·F2·드래그 이동·우클릭 메뉴가 그대로 동작한다. */
function KindFileRow({ file, sortKey }: { file: TreeKindFile; sortKey: FileKindSort }) {
  const activeDiff = useUi(selectActiveDiff);
  const ts = useContext(TreeStatusCtx);
  const openMenu = useContext(TreeMenuCtx);
  const row = useContext(TreeRowCtx);
  const slash = file.path.lastIndexOf("/");
  const name = file.path.slice(slash + 1);
  const dir = slash >= 0 ? file.path.slice(0, slash) : "";
  const { Icon, color } = fileIcon(name);
  const selected =
    (row?.sel.has(file.path) ?? false) ||
    (activeDiff?.target.mode === "file" && activeDiff.target.path === file.path);
  const kind = ts?.fileKind.get(file.path);
  const when = file.mtimeMs > 0 ? new Date(file.mtimeMs) : null;
  return (
    <div
      data-tree-file={file.path}
      data-tree-path={file.path}
      data-tree-row
      onClick={(e) => row?.onClick(file.path, e)}
      onDoubleClick={() => row?.onDouble(file.path, name)}
      onContextMenu={(e) => {
        e.preventDefault();
        e.stopPropagation();
        openMenu({ x: e.clientX, y: e.clientY, path: file.path, name, isDir: false });
      }}
      title={`${file.path}\n${formatBytes(file.size)}${when ? ` · ${fmtDateTime(when)}` : ""}`}
      className={`flex cursor-pointer items-center gap-1.5 py-0.5 pl-2 pr-2 ${selected ? "bg-selection" : "hover:bg-raised"}`}
    >
      <Icon size={14} color={color} className="shrink-0" />
      <span className={`shrink-0 ${kind ? colorClassOf(kind) : ""}`}>{name}</span>
      <span className="min-w-0 flex-1 truncate text-[11px] text-fg-dim">{dir}</span>
      <span className="shrink-0 text-[11px] tabular-nums text-fg-dim">
        {sortKey === "mtime" ? (when ? fmtDate(when) : "—") : formatBytes(file.size)}
      </span>
    </div>
  );
}

type KindQuery = ReturnType<typeof useTreeKindFiles>;

function KindFileList({ tab, kinds }: { tab: FileKindTab; kinds: KindQuery }) {
  const t = useMessages().tree.kinds;
  const { data, error } = kinds;
  const [sortKey, setSortKey] = useState<FileKindSort>("name");
  const [desc, setDesc] = useState(false);
  const files = useMemo(
    () => sortKindFiles((data?.files ?? []).filter((f) => fileKindOf(f.path) === tab), sortKey, desc),
    [data, tab, sortKey, desc],
  );
  // 같은 기준을 다시 누르면 뒤집고, 다른 기준이면 그 기준의 자연스러운 방향(이름 ↑, 크기·날짜 ↓)부터.
  const pickSort = (k: FileKindSort) => {
    if (k === sortKey) setDesc((d) => !d);
    else {
      setSortKey(k);
      setDesc(k !== "name");
    }
  };
  const sortBtn = (k: FileKindSort, label: string) => (
    <button
      key={k}
      data-kind-sort={k}
      onClick={() => pickSort(k)}
      title={t.sortTitle}
      className={`flex items-center gap-0.5 rounded px-1.5 py-0.5 ${
        sortKey === k ? "bg-raised text-fg" : "text-fg-dim hover:bg-raised hover:text-fg"
      }`}
    >
      {label}
      {sortKey === k && (desc ? <ArrowDown size={11} /> : <ArrowUp size={11} />)}
    </button>
  );

  // 다른 탭에서 넘어온 직후의 자리표시 데이터는 그 탭의 목록이다 — "없음"으로 깜빡이지 않게 읽는 중으로 본다.
  if (kinds.isLoading || kinds.isPlaceholderData)
    return <div className="px-3 py-2 text-xs text-fg-dim">{t.loading}</div>;
  if (error) return <div className="px-3 py-2 text-xs text-warn">{t.loadFailed(errorMessage(error))}</div>;
  return (
    <div data-gpv="tree-kind-list" className="min-w-0">
      <div className="sticky top-0 z-10 flex items-center gap-1 bg-panel px-2 py-1 text-[11px]">
        {sortBtn("name", t.sortName)}
        {sortBtn("size", t.sortSize)}
        {sortBtn("mtime", t.sortMtime)}
        <div className="flex-1" />
        <span className="text-fg-dim">{t.count(files.length)}</span>
      </div>
      {data?.truncated && <div className="px-3 pb-1 text-[11px] text-warn">{t.truncated}</div>}
      {data && !data.truncated && data.filesTruncated && (
        <div className="px-3 pb-1 text-[11px] text-warn">{t.filesTruncated(files.length)}</div>
      )}
      {files.length === 0 ? (
        <div className="px-3 py-2 text-xs text-fg-dim">{t.empty}</div>
      ) : (
        files.map((f) => <KindFileRow key={f.path} file={f} sortKey={sortKey} />)
      )}
    </div>
  );
}

/** 서브 패널 머리의 탭 줄 — 누르면 열고, 열린 탭을 다시 누르면 닫는다. 개수는 탭이 열려 있는 동안만 보인다(닫혀 있으면 디스크를 걷지 않는다). */
function KindTabBar({
  tab,
  onTab,
  kinds,
}: {
  tab: FileKindTab | null;
  onTab: (t: FileKindTab | null) => void;
  kinds: KindQuery;
}) {
  const t = useMessages().tree.kinds;
  const counts = useMemo(() => (kinds.data ? fileKindTabCounts(kinds.data.counts) : null), [kinds.data]);
  const chip = (active: boolean) =>
    `rounded px-1.5 py-0.5 ${active ? "bg-accent/20 text-accent" : "text-fg-dim hover:bg-raised hover:text-fg"}`;
  return (
    <div data-gpv="tree-kind-tabs" className="flex shrink-0 flex-wrap gap-0.5 px-1.5 py-1 text-[11px]">
      {FILE_KIND_TABS.map((k) => {
        const n = counts?.get(k) ?? 0;
        return (
          <button
            key={k}
            data-kind-tab={k}
            onClick={() => onTab(tab === k ? null : k)}
            title={t.tabTitle[k]}
            className={`${chip(tab === k)} ${counts && n === 0 && tab !== k ? "opacity-50" : ""}`}
          >
            {t.tab[k]}
            {counts && n > 0 && <span className="ml-0.5 tabular-nums opacity-70">{fmtInt(n)}</span>}
          </button>
        );
      })}
    </div>
  );
}

function TreeNode({
  projectId,
  entry,
  path,
  depth,
}: {
  projectId: string;
  entry: DirEntry;
  path: string;
  depth: number;
}) {
  // 펼침 상태는 프로젝트별 영속 스토어에서(전환·재시작 후 복원). 로컬 state였다면 리마운트로 소실.
  const expanded = useTreeState((s) => (s.expanded[projectId] ?? []).includes(path));
  const toggleFolder = useTreeState((s) => s.toggle);
  const ts = useContext(TreeStatusCtx);
  const openMenu = useContext(TreeMenuCtx);
  const row = useContext(TreeRowCtx);

  if (!entry.isDir) {
    return (
      <FileRow
        name={entry.name}
        path={path}
        isIgnored={entry.isIgnored}
        depth={depth}
      />
    );
  }

  const { Icon, color } = folderIcon(expanded);
  const dirHasChanges = !entry.isIgnored && ts?.dirChanged.has(path);
  const selected = row?.sel.has(path) ?? false;
  const Chevron = expanded ? ChevronDown : ChevronRight;
  return (
    <>
      <div
        // 더블클릭 = 펼침/접힘을 onDoubleClick 이 아니라 click 의 detail(연속 클릭 수)로 본다 — 빠르게
        // 더블클릭을 거듭하면 클릭 수가 3·4…로 이어져 dblclick 은 첫 번째(2)에만 오고 나머지는 묻힌다.
        onClick={(e) => {
          row?.onFolderClick(path, e);
          if (e.detail >= 2 && e.detail % 2 === 0) toggleFolder(projectId, path);
        }}
        onContextMenu={(e) => {
          e.preventDefault();
          e.stopPropagation();
          openMenu({
            x: e.clientX,
            y: e.clientY,
            path,
            name: entry.name,
            isDir: true,
          });
        }}
        title={path}
        data-tree-row
        data-tree-path={path}
        data-tree-isdir="1"
        style={{ paddingLeft: depth * INDENT + 8 }}
        className={`flex cursor-pointer items-center gap-1.5 whitespace-nowrap py-0.5 pr-3 ${
          selected ? "bg-selection" : "hover:bg-raised"
        } ${entry.isIgnored ? "italic text-fg-dim" : ""}`}
      >
        {/* 화살표는 한 번 눌러도 펼친다(VS Code 와 같다) — 행 클릭으로 번지면 짝수 번째 클릭에서 두 번 뒤집히므로 막는다. */}
        <Chevron
          size={13}
          className="shrink-0 text-fg-dim"
          onClick={(e) => {
            e.stopPropagation();
            toggleFolder(projectId, path);
          }}
        />
        <Icon size={14} color={color} className="shrink-0" />
        <span className={`font-medium ${dirHasChanges ? "text-mod" : ""}`}>
          {entry.name}
        </span>
      </div>
      {expanded && (
        <DirChildren projectId={projectId} path={path} depth={depth + 1} />
      )}
    </>
  );
}

function DirChildren({
  projectId,
  path,
  depth,
}: {
  projectId: string;
  path: string;
  depth: number;
}) {
  const msg = useMessages();
  const { data, isLoading, error } = useDir(projectId, path);
  const openMenu = useContext(TreeMenuCtx);
  const pad = { paddingLeft: depth * INDENT + 24 };
  const qc = useQueryClient();

  // 하위 1단계 선읽기 — 다음 클릭을 캐시 히트(0ms 펼침)로 만든다(설계 §3.3).
  // background lane이라 클릭(interactive)을 굶기지 않고, 이미 캐시된 폴더와
  // ignored 폴더(node_modules 등)는 건너뛴다. 상한 30개 · 4개씩 순차 청크.
  // ponytail: 프리페치 in-flight 중 정확히 그 폴더를 펼치면 클릭이 background 순번에
  // 합류한다(react-query 키 합류 + ipc 디덥이 lane을 구분 안 함). 백엔드 ms급이라
  // 최악도 슬롯 8개가 좀비로 찬 드문 경우뿐 — 아프면 lane별 디덥 분리로 승급.
  useEffect(() => {
    if (!data) return;
    const dirs = data
      .filter((e) => e.isDir && !e.isIgnored)
      .slice(0, 30)
      .map((e) => joinPath(path, e.name));
    let cancelled = false;
    void (async () => {
      for (let i = 0; i < dirs.length && !cancelled; i += 4) {
        const chunk = dirs
          .slice(i, i + 4)
          .filter((d) => !qc.getQueryState(keys.dir(projectId, d)));
        await Promise.all(
          chunk.map((d) =>
            qc.prefetchQuery({
              queryKey: keys.dir(projectId, d),
              queryFn: () => ipc.listDir(projectId, d, "background"),
              staleTime: Infinity,
            }),
          ),
        );
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [data, projectId, path, qc]);

  // 펼친 폴더의 빈/로딩/오류 자리 우클릭 → 그 폴더 기준 메뉴(루트로 새지 않게 stopPropagation).
  const onPlaceholderMenu = (e: React.MouseEvent) => {
    e.preventDefault();
    e.stopPropagation();
    if (path)
      openMenu({
        x: e.clientX,
        y: e.clientY,
        path,
        name: path.split("/").pop() ?? path,
        isDir: true,
      });
    else
      openMenu({ x: e.clientX, y: e.clientY, path: "", name: "", isDir: true, root: true });
  };

  // 자리표시자에도 폴더 경로를 단다 — "비어 있음"에 드래그로 떨어뜨리면 그 (빈) 폴더가
  // 대상이 되는 것이 맞다. 안 달면 히트테스트가 컨테이너로 새서 루트로 이동해 버린다.
  if (isLoading)
    return (
      <div
        style={pad}
        onContextMenu={onPlaceholderMenu}
        data-tree-path={path}
        data-tree-isdir="1"
        className="py-0.5 text-xs text-fg-dim"
      >
        …
      </div>
    );
  if (error)
    return (
      <div
        style={pad}
        onContextMenu={onPlaceholderMenu}
        data-tree-path={path}
        data-tree-isdir="1"
        className="py-0.5 text-xs text-fg-dim"
      >
        {msg.tree.dir.loadFailed}
      </div>
    );
  if (!data || data.length === 0)
    return (
      <div
        style={pad}
        onContextMenu={onPlaceholderMenu}
        data-tree-path={path}
        data-tree-isdir="1"
        className="py-0.5 text-xs text-fg-dim"
      >
        {msg.tree.dir.empty}
      </div>
    );

  return (
    <>
      {data.map((e) => (
        <TreeNode
          key={e.name}
          projectId={projectId}
          entry={e}
          path={joinPath(path, e.name)}
          depth={depth}
        />
      ))}
    </>
  );
}

function MenuItem({
  icon: Icon,
  label,
  onClick,
  danger,
  hint,
}: {
  icon: typeof Copy;
  label: string;
  onClick: () => void;
  danger?: boolean;
  /** 오른쪽 끝의 흐린 글씨(예: 속성 옆 파일 크기). */
  hint?: string;
}) {
  return (
    <button
      onClick={onClick}
      className={`flex w-full items-center gap-2 px-3 py-1.5 text-left ${
        danger
          ? "text-danger hover:bg-danger/15"
          : "text-fg-muted hover:bg-raised hover:text-fg"
      }`}
    >
      <Icon size={14} className="shrink-0" />
      {label}
      {hint && <span className="ml-auto pl-4 text-[11px] tabular-nums text-fg-dim">{hint}</span>}
    </button>
  );
}

// 드롭 대상 폴더 행 하이라이트 — React state 대신 classList 직접 조작(DragGhost와 같은 이유).
// 문자열 리터럴이라 Tailwind JIT가 클래스를 생성한다.
const DROP_HL = ["ring-1", "ring-inset", "ring-accent", "bg-accent/15"];

/**
 * 프로젝트의 전체 파일 트리 (지연 로딩). 파일 클릭 → 중앙 뷰어에 내용/diff.
 *
 * `variant="modal"`은 같은 트리를 파일 트리 모달(FileTreeDialog, 태스크 62) 안에 그린다 —
 * 패널 크롬(고정 폭·접기·ResizeHandle)을 빼고 헤더를 프로젝트 로고+이름+닫기로 바꾼다.
 * 사본을 만들지 않는 이유는 우클릭 메뉴·드래그 이동·이미지 변환이 한쪽에만 고쳐지지 않게
 * 하기 위함이다(설계 §5).
 *
 * `onActivate`는 파일 활성화 라우팅을 갈아 끼운다(기본은 중앙 뷰어). 모달은 `openDocWindow`를
 * 넘긴다 — `selectDiff`는 repoId를 안 넘겨 **현재 선택된 프로젝트 기준으로** 경로를 풀고,
 * 뷰어 탭을 만들며, 모아보기를 닫는다(설계 §2·§3.4).
 */
export function FileTreePanel({
  projectId,
  variant = "panel",
  onActivate,
  onClose,
}: {
  projectId: string;
  variant?: "panel" | "modal";
  onActivate?: (path: string, name: string) => void;
  /** modal에서만 그리는 닫기(X) 버튼 핸들러. */
  onClose?: () => void;
}) {
  const msg = useMessages();
  const modal = variant === "modal";
  // 훅은 variant와 무관하게 **항상** 호출한다 — 분기로 건너뛰면 같은 컴포넌트의 훅 수가
  // variant에 따라 달라져 React가 깨진다. modal에서는 반환값만 쓰지 않는다.
  const { width, startResize, resizeTo } = usePanelWidth("gp:filetree-width", 260, 180, 520);
  const { collapsed, toggle: toggleCollapsed } = usePanelCollapsed("gp:filetree-collapsed");
  const { data: status } = useStatus(projectId);
  const { data: projects } = useProjects();
  const pushToast = useUi((s) => s.pushToast);
  const askConfirm = useUi((s) => s.askConfirm);
  const { data: settings } = useSettings();
  const updateSettings = useUpdateSettings();
  const askPrompt = useUi((s) => s.askPrompt);
  const selectDiff = useUi((s) => s.selectDiff);
  // 로컬 .html을 내장 브라우저 탭으로 열기 위한 스토어 액션.
  const openBrowserTab = useBrowsers((s) => s.openBrowser);
  const createDir = useCreateDir(projectId);
  const createFile = useCreateFile(projectId);
  const deletePath = useDeletePath(projectId);
  const renamePath = useRenamePath(projectId);
  const duplicatePath = useDuplicatePath(projectId);
  const pasteFiles = usePasteClipboardFiles(projectId);
  // 폴더면 그 안에, 파일이면 같은 폴더에 — 새 파일·새 폴더와 같은 규칙.
  const pasteInto = (m: { path: string; isDir: boolean }) => pasteFiles.mutate(m.isDir ? m.path : parentDir(m.path));
  const pasteRef = useRef(pasteInto);
  pasteRef.current = pasteInto;
  // 붙여넣기는 OS 클립보드의 파일 목록을 읽는다 — 트리에 "파일로 복사"가 없어서 트리에서 Ctrl+C 한 파일을 붙이면
  // 클립보드에 파일이 없어 실패했다(사용자 제보 2026-11-27). 폴더 창 ⌘C 와 같은 문으로 파일을 올린다.
  const copyFilesOf = (m: { path: string }) => copyFilesWithToast(deleteTargetsOf(m.path, treeSel).map(absOf));
  const copyRef = useRef(copyFilesOf);
  copyRef.current = copyFilesOf;
  const [propsTarget, setPropsTarget] = useState<PropsTarget | null>(null);
  const saveImage = useSaveImage(projectId);
  const setLogo = useSetProjectLogo();
  const qc = useQueryClient();
  // 저장된 확장 폴더를 invoke 1개로 워밍 — 프로젝트 전환 직후에도 트리가 즉시 뜬다.
  useExpandedDirsPrefetch(projectId);

  // 이미지 쓰기 후 관련 쿼리를 한 번만 무효화한다 — 일괄 변환에서 N회 무효화(리페치 폭주) 회피.
  const invalidateImageWrites = useCallback(() => {
    void qc.invalidateQueries({ queryKey: ["dir"] });
    void qc.invalidateQueries({ queryKey: ["statuses"] });
    void qc.invalidateQueries({ queryKey: ["diff"] });
    void qc.invalidateQueries({ queryKey: ["file-image"] });
  }, [qc]);

  const project = projects?.find((p) => p.id === projectId);
  const projectPath = project?.path ?? "";
  const treeStatus = useMemo(() => buildTreeStatus(status), [status]);

  // 파일 활성화 — 기본은 지금까지의 동작(중앙 뷰어로 라우팅). 행 클릭·새 파일 생성이 모두
  // 이 한 곳을 지나므로, 훅을 넘긴 호출부는 세 경로가 한꺼번에 갈린다.
  const activate = useCallback(
    (path: string, name: string) => {
      if (onActivate) onActivate(path, name);
      else selectDiff({ mode: "file", path });
    },
    [onActivate, selectDiff],
  );

  const [menu, setMenu] = useState<TreeMenu | null>(null);
  // 트리 아래 종류별 서브 패널 — null이면 탭 줄만(목록 닫힘). 프로젝트가 바뀌면 닫는다.
  const [kindTab, setKindTab] = useState<FileKindTab | null>(null);
  useEffect(() => setKindTab(null), [projectId]);
  const kinds = useTreeKindFiles(projectId, kindTab);
  const { height: kindHeight, startResize: startKindResize } = usePanelHeight("gp:filetree-kinds-height", 260, 90);
  // 우클릭 메뉴가 워크스페이스 영역으로 넘어가면 네이티브 webview에 가린다 — 열린 동안 숨긴다.
  useOccludesWebview(!!menu);
  // 파일 멀티선택(Ctrl/Cmd 토글, Shift 범위) — 이미지 일괄 변환에 사용. 프로젝트 전환 시 비운다.
  const [treeSel, setTreeSel] = useState<Set<string>>(new Set());
  // Shift 범위 선택의 기준(앵커) 파일 경로 + 트리 컨테이너 ref(DOM 순서로 범위 계산).
  const anchorRef = useRef<string | null>(null);
  const treeRef = useRef<HTMLDivElement | null>(null);
  // 종류별 서브 패널의 목록 — 행은 트리 행과 같은 data-tree-* 속성이라 F2·Shift 범위·드래그 소스가 여기도 본다.
  const kindRef = useRef<HTMLDivElement | null>(null);
  const inRowLists = (el: Element) => !!(treeRef.current?.contains(el) || kindRef.current?.contains(el));

  // 핸들 더블클릭 — 현재 펼쳐진 행들의 최장 자연 폭에 맞춰 패널 폭 자동 조절(grow/shrink 모두).
  // 행은 whitespace-nowrap(잘림 없음)이라 각 행 이름 span의 자연 우측 끝을 측정한다(스크롤 위치 보정).
  const fitToContent = () => {
    const cont = treeRef.current;
    if (!cont) return;
    const rows = cont.querySelectorAll<HTMLElement>("[data-tree-row]");
    if (!rows.length) return;
    const contLeft = cont.getBoundingClientRect().left;
    const scrollLeft = cont.scrollLeft;
    let maxRight = 0;
    for (const row of rows) {
      const last = row.lastElementChild; // 이름 span(파일·폴더 공통 마지막 자식)
      if (!last) continue;
      const right = last.getBoundingClientRect().right - contLeft + scrollLeft;
      if (right > maxRight) maxRight = right;
    }
    // pr-3(12px) + 여유(12px) + 세로 스크롤바(약 12px). resizeTo가 min/max로 클램프.
    if (maxRight > 0) resizeTo(maxRight + 36);
  };
  useEffect(() => {
    setTreeSel(new Set());
    anchorRef.current = null;
  }, [projectId]);

  // 메뉴 열림 동안 바깥 클릭 / Esc 로 닫는다 (ProjectList와 동일 패턴)
  useEffect(() => {
    if (!menu) return;
    const close = () => setMenu(null);
    const onKey = (e: KeyboardEvent) => e.key === "Escape" && setMenu(null);
    window.addEventListener("click", close);
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("click", close);
      window.removeEventListener("keydown", onKey);
    };
  }, [menu]);

  // F2 = 마지막으로 누른 행 이름 바꾸기(파일 탐색기 관례). 트리 **포커스**로 판정하지 않는다 — 파일을 누르면
  // 뷰어가 포커스를 가져간다(영상·오디오 플레이어는 단축키를 받으려고 스스로 포커스한다). 그래서 "마지막 포인터가
  // 이 트리의 행이었는가"를 본다: 트리 밖을 누르면 지우고, 입력 요소·모달 위에서는 양보한다.
  const lastRowRef = useRef<TreeMenu | null>(null);
  const renameRef = useRef<(m: TreeMenu) => void>(() => {});
  useEffect(() => {
    const onDown = (e: PointerEvent) => {
      const el = e.target instanceof Element ? e.target : null;
      const row = el && inRowLists(el) ? el.closest<HTMLElement>("[data-tree-path][data-tree-row]") : null;
      const path = row?.dataset.treePath;
      lastRowRef.current = path
        ? { x: 0, y: 0, path, name: path.split("/").pop() ?? path, isDir: row.dataset.treeIsdir === "1" }
        : null;
    };
    const onKey = (e: KeyboardEvent) => {
      // Ctrl/⌘+V = 탐색기에서 복사한 파일을 마지막으로 누른 행(폴더면 그 안, 파일이면 같은 폴더)에 붙여넣기 — F2 와 같은 판정.
      // Ctrl/⌘+C = 그 행(멀티선택에 들어 있으면 선택 전체)을 파일로 클립보드에.
      const mod = (e.ctrlKey || e.metaKey) && !e.altKey && !e.shiftKey;
      const paste = mod && e.code === "KeyV";
      const copyKey = mod && e.code === "KeyC";
      const chord = paste || copyKey;
      if ((!chord && e.key !== "F2") || (!chord && (e.ctrlKey || e.metaKey || e.altKey || e.shiftKey)) || e.defaultPrevented) return;
      const t = e.target instanceof HTMLElement ? e.target : null;
      if (t && (t.tagName === "INPUT" || t.tagName === "TEXTAREA" || t.tagName === "SELECT" || t.isContentEditable)) return;
      // 화면 글자를 끌어 고른 채라면 그 글자 복사가 먼저다.
      if (copyKey && window.getSelection()?.toString()) return;
      if (selectBlockingOverlay(useUi.getState())) return;
      const r = lastRowRef.current;
      // 그사이 목록이 바뀌어 그 행이 사라졌으면(삭제·폴더 접힘) 옛 경로를 고치지 않는다.
      if (!r) return;
      const sel = `[data-tree-row][data-tree-path="${CSS.escape(r.path)}"]`;
      if (!(treeRef.current?.querySelector(sel) || kindRef.current?.querySelector(sel))) return;
      e.preventDefault();
      if (paste) pasteRef.current(r);
      else if (copyKey) copyRef.current(r);
      else renameRef.current(r);
    };
    // 캡처 — 행의 onPointerDown(드래그 시작)이 막아도 "누른 곳"은 기록돼야 한다.
    window.addEventListener("pointerdown", onDown, true);
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("pointerdown", onDown, true);
      window.removeEventListener("keydown", onKey);
    };
  }, []);

  // 윈도우는 역슬래시, 그 외 슬래시 — project.path 형식을 따른다.
  const sep = projectPath.includes("\\") ? "\\" : "/";
  const toOsPath = (rel: string) => rel.split("/").join(sep);
  const absOf = (rel: string) =>
    projectPath ? `${projectPath}${sep}${toOsPath(rel)}` : toOsPath(rel);

  function copy(text: string, ok: string) {
    copyWithToast(text, ok);
    setMenu(null);
  }

  // 행 클릭 — Shift면 앵커~클릭 사이 파일을 범위 선택, Ctrl/Cmd면 토글(누적),
  // 아니면 그 파일을 **단일 선택**으로 세우고 앵커로 삼는다(파일 탐색기처럼). 함수형 setState 로 참조 안정.
  const onRowClick = useCallback(
    (path: string, e: React.MouseEvent) => {
      const baseName = path.split("/").pop() ?? path;
      // Shift 범위 — 화면에 보이는 파일 행의 DOM 순서로 앵커~클릭 사이를 모두 선택.
      if (e.shiftKey && anchorRef.current) {
        // 누른 행이 사는 목록(트리 또는 종류별) 안에서만 — 앵커가 다른 목록이면 아래 단일 선택으로 넘어간다.
        const scope = e.target instanceof Node && kindRef.current?.contains(e.target) ? kindRef.current : treeRef.current;
        const order = Array.from(
          scope?.querySelectorAll<HTMLElement>("[data-tree-file]") ?? [],
        )
          .map((el) => el.dataset.treeFile)
          .filter((p): p is string => !!p);
        const a = order.indexOf(anchorRef.current);
        const b = order.indexOf(path);
        if (a >= 0 && b >= 0) {
          const [lo, hi] = a < b ? [a, b] : [b, a];
          setTreeSel(new Set(order.slice(lo, hi + 1)));
          activate(path, baseName);
          return; // 앵커는 유지(연속 Shift 클릭으로 범위 조절 가능)
        }
      }
      if (e.ctrlKey || e.metaKey) {
        setTreeSel((prev) => {
          const next = new Set(prev);
          if (next.has(path)) next.delete(path);
          else next.add(path);
          return next;
        });
        anchorRef.current = path;
      } else {
        setTreeSel(new Set([path]));
        activate(path, baseName);
        anchorRef.current = path;
      }
    },
    [activate],
  );

  const figvisorAvailable = useFigvisorAvailable();
  const filmvisorAvailable = useFilmvisorAvailable();
  const pdfvisorAvailable = usePdfvisorAvailable();
  const officeApps = useOfficeApps();
  const openOfficeApp = useOpenOfficeApp();
  // 더블클릭 — 실행 파일이면 즉시 OS로 실행한다.
  // 확인 다이얼로그는 사용자 요청으로 제거했다(2026-08-27) — 매번 묻는 것이 더 큰 마찰이었다.
  // 더블클릭 자체가 의도 표현이고, 실행 여부·결과는 성공/실패 토스트가 알린다.
  const onDouble = useCallback(
    (path: string, name: string) => {
      if (figvisorAvailable && name.toLowerCase().endsWith(".figcraft")) {
        void ipc
          .figvisorOpenProjectFile(projectId, path)
          .catch((err: unknown) => pushToast("error", currentMessages().figvisor.launchFailed(errorMessage(err))));
        return;
      }
      if (filmvisorAvailable && name.toLowerCase().endsWith(".fcproj")) {
        void ipc
          .filmvisorOpenProjectFile(projectId, path)
          .then(() => void offerFfmpegForFilmvisor())
          .catch((err: unknown) => pushToast("error", currentMessages().filmvisor.launchFailed(errorMessage(err))));
        return;
      }
      if (isRunnable(name)) {
        void ipc
          .runExecutable(projectId, path)
          .then(() => pushToast("success", currentMessages().tree.toast.executed(name)))
          .catch((err) => pushToast("error", errorMessage(err)));
        return;
      }
      // 이미지는 별도 창으로 — 우클릭 "새 창으로 열기"와 **같은 함수**다(태스크 30 §3.1).
      // 그 창은 뷰어에 더해 편집기까지 띄우므로(DocWindow) 넓게 연다: 편집기 우측 패널이
      // 고정 폭이라 기본 900×760에서는 stage가 눌린다. svg도 이미지로 본다 — 뷰어가 그리고,
      // 편집기는 래스터화 경고를 헤더에 표시한다.
      // 동영상도 같은 경로다(태스크 35 §2.1) — 그 창의 DiffViewer가 VideoPlayer+ExportPanel을
      // 그대로 그려 구간·분할·내보내기까지 된다. 오디오는 제외(별도 창으로 띄울 이유가 없다).
      if (isImage(name) || isVideo(name)) {
        openDocWindow(projectId, path, { size: [1180, 860] });
      }
    },
    // pushToast는 스토어 액션이라 안정.
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [projectId, figvisorAvailable, filmvisorAvailable],
  );

  // 폴더는 뷰어에 열 것이 없으니 선택만 세운다. 앵커로도 삼는다 — Shift 범위는 파일 행만 세므로 폴더 앵커는 단일 선택으로 떨어진다.
  const onFolderClick = useCallback((path: string, e: React.MouseEvent) => {
    if (e.ctrlKey || e.metaKey)
      setTreeSel((prev) => {
        const next = new Set(prev);
        if (next.has(path)) next.delete(path);
        else next.add(path);
        return next;
      });
    else setTreeSel(new Set([path]));
    anchorRef.current = path;
  }, []);

  const rowApi = useMemo<TreeRowApi>(
    () => ({ sel: treeSel, onClick: onRowClick, onDouble, onFolderClick }),
    [treeSel, onRowClick, onDouble, onFolderClick],
  );

  // ── 드래그로 이동 ──
  // HTML5 DnD가 아니라 포인터 이벤트로 직접 구현한다: Tauri는 창의 dragDropEnabled(네이티브
  // 파일 드롭)가 켜져 있으면 Windows(WebView2)에서 DOM drag 이벤트를 가로채 내부 DnD가
  // 아예 발화하지 않는다. 포인터 방식은 세 플랫폼 공통이고 창 설정도 건드리지 않는다.
  //
  // 규칙: 행(파일·폴더)을 5px 이상 끌면 드래그 시작. 폴더 행 = 그 폴더로, 파일 행 = 그 파일의
  // 폴더로, 빈 영역 = 루트로 떨어뜨린다. 멀티선택된 파일을 끌면 선택 전체가 함께 간다.
  // 패널 밖으로 나가면 OS 드래그(복사)로 넘어가 앱 밖에 파일로 떨어진다.
  const ghostRef = useRef<DragGhostHandle>(null);
  const panelRef = useRef<HTMLDivElement | null>(null);
  const dragRef = useRef<{
    path: string;
    isDir: boolean;
    startX: number;
    startY: number;
    active: boolean;
    /** Escape로 취소됨 — 버튼을 놓을 때까지 리스너는 유지하되 이동·고스트는 죽인다. */
    canceled: boolean;
    paths: string[];
    overEl: HTMLElement | null;
    destDir: string | null;
    cleanup: () => void;
  } | null>(null);
  // 언마운트(프로젝트 전환 등) 중 드래그가 걸쳐 있으면 리스너·하이라이트를 거둔다.
  useEffect(() => () => dragRef.current?.cleanup(), []);

  async function moveItems(paths: string[], destDir: string) {
    let ok = 0;
    const errors: string[] = [];
    const moved: [string, string][] = [];
    for (const p of paths) {
      if (parentDir(p) === destDir) continue; // 제자리 — 멀티선택에 섞여 있으면 건너뛴다
      try {
        const to = await ipc.movePath(projectId, p, destDir);
        // 이름 바꾸기와 같은 이유로 사이드카 편집 문서도 따라간다(41 §3.1) — 실패해도 이동
        // 자체는 성공이므로 삼킨다. 폴더 이동이면 그 안의 문서는 남지만 조용히 무시된다.
        await ipc.imageDocMove(projectId, p, to).catch(() => {});
        moved.push([p, to]);
        ok++;
      } catch (e) {
        errors.push(`${p.split("/").pop()}: ${errorMessage(e)}`);
      }
    }
    if (ok) {
      // 펼침 상태·뷰어 탭·멀티선택을 새 경로로 — 이름 바꾸기와 같은 이관 규칙(하위 포함).
      for (const [from, to] of moved) {
        useTreeState.getState().renameTo(projectId, from, to);
        useUi.getState().renameViewerPaths(projectId, from, to);
      }
      setTreeSel((prev) => {
        const next = new Set<string>();
        for (const p of prev) {
          const m = moved.find(([f]) => p === f || p.startsWith(`${f}/`));
          next.add(m ? m[1] + p.slice(m[0].length) : p);
        }
        return next;
      });
      // 대상 폴더가 접혀 있으면 펼친다 — 옮긴 결과가 보이지 않으면 이동이 실패한 줄 안다.
      const ts = useTreeState.getState();
      if (destDir && !(ts.expanded[projectId] ?? []).includes(destDir))
        ts.toggle(projectId, destDir);
      invalidateAfterMove(qc);
      pushToast("success", msg.tree.toast.moved(ok, destDir ? toOsPath(destDir) : msg.tree.moveDestRoot));
    }
    if (errors.length)
      pushToast(
        "error",
        msg.tree.toast.moveFailed(errors.length, errors[0], errors.length > 1),
      );
  }

  // ── 앱 밖(탐색기·바탕화면)에서 끌어 온 파일을 폴더에 복사 ── (lib/treeImport.ts)
  // HTML5 드롭으로 받는다 — 창의 OS 드롭 핸들러는 꺼져 있다(lib.rs). 놓을 자리 규칙은 위 드래그 이동과 같다:
  // 폴더 행 = 그 폴더, 파일 행 = 그 파일의 폴더, 빈 영역 = 루트.
  // 우리 트리에서 OS 드래그로 내보낸 파일이 이 창에 도로 떨어지면(Windows 는 드롭까지 startOsFileDrag 가 안 끝난다) 받지 않는다.
  const osDragOutRef = useRef(false);
  const osDropHlRef = useRef<HTMLElement | null>(null);
  const setOsDropHl = (el: HTMLElement | null) => {
    if (osDropHlRef.current === el) return;
    osDropHlRef.current?.classList.remove(...DROP_HL);
    el?.classList.add(...DROP_HL);
    osDropHlRef.current = el;
  };
  const isOsFileDrag = (e: React.DragEvent) => e.dataTransfer.types.includes("Files") && !osDragOutRef.current;
  const osDropTarget = (e: React.DragEvent): { dir: string; row: HTMLElement | null } => {
    const hit = e.target instanceof Element ? e.target.closest<HTMLElement>("[data-tree-path]") : null;
    if (!hit) return { dir: "", row: treeRef.current };
    const path = hit.dataset.treePath ?? "";
    if (hit.dataset.treeIsdir === "1") return { dir: path, row: hit };
    const dir = parentDir(path);
    const row = dir
      ? (treeRef.current?.querySelector<HTMLElement>(
          `[data-tree-row][data-tree-isdir="1"][data-tree-path="${CSS.escape(dir)}"]`,
        ) ?? null)
      : treeRef.current;
    return { dir, row };
  };
  const onOsDragOver = (e: React.DragEvent) => {
    if (!isOsFileDrag(e)) return;
    e.preventDefault();
    e.dataTransfer.dropEffect = "copy";
    setOsDropHl(osDropTarget(e).row);
  };
  const onOsDragLeave = (e: React.DragEvent) => {
    if (!(e.relatedTarget instanceof Node && treeRef.current?.contains(e.relatedTarget))) setOsDropHl(null);
  };
  const onOsDrop = (e: React.DragEvent) => {
    if (!isOsFileDrag(e)) return;
    e.preventDefault();
    setOsDropHl(null);
    const sources = droppedSources(e.dataTransfer);
    if (sources.length) void importFromOs(sources, osDropTarget(e).dir);
  };

  async function importFromOs(entries: (FileSystemEntry | File)[], destDir: string) {
    const dest = destDir ? toOsPath(destDir) : msg.tree.moveDestRoot;
    let items: DroppedItem[];
    try {
      items = await collectDropped(entries);
    } catch (err) {
      pushToast("error", msg.tree.toast.importFailed(entries.length, errorMessage(err), false));
      return;
    }
    const files = items.filter((it) => it.file);
    // 큰 복사는 시작을 알린다 — 수 GB 영상은 수십 초가 걸리고 그동안 트리에 아무 변화가 없다.
    if (files.reduce((n, it) => n + (it.file?.size ?? 0), 0) > 32 * 1024 * 1024)
      pushToast("info", msg.tree.toast.importing(files.length, dest));
    const report = (r: ImportResult) => {
      if (r.copied || items.some((it) => !it.file)) {
        const ts = useTreeState.getState();
        if (destDir && !(ts.expanded[projectId] ?? []).includes(destDir)) ts.toggle(projectId, destDir);
        invalidateAfterMove(qc);
      }
      if (r.copied) pushToast("success", msg.tree.toast.imported(r.copied, dest));
      if (r.failed.length) {
        const first = r.failed[0];
        pushToast(
          "error",
          msg.tree.toast.importFailed(r.failed.length, `${first.rel}: ${first.error}`, r.failed.length > 1),
        );
      }
    };
    const r = await importDropped(projectId, destDir, items, false, () => {});
    report(r);
    if (!r.conflicts.length) return;
    const again = items.filter((it) => it.file && r.conflicts.includes(it.rel));
    const n = again.length;
    askConfirm({
      title: msg.tree.dialog.overwriteTitle,
      message:
        n === 1
          ? msg.tree.dialog.overwriteMessage(again[0].rel.split("/").pop() ?? again[0].rel)
          : msg.tree.dialog.batchOverwriteMessage(n),
      detail: again.slice(0, 8).map((it) => it.rel).join("\n") + (n > 8 ? "\n…" : ""),
      confirmLabel: n === 1 ? msg.tree.dialog.overwriteTitle : msg.tree.dialog.overwriteAll,
      danger: true,
      onConfirm: () => void importDropped(projectId, destDir, again, true, () => {}).then(report),
      onCancel: () => pushToast("info", msg.tree.toast.importSkipped(n)),
    });
  }

  function onTreePointerDown(e: React.PointerEvent) {
    if (e.button !== 0 || dragRef.current) return;
    // 드래그 "소스"는 실제 행만 — 자리표시자("비어 있음")는 대상은 되지만 끌 수는 없다.
    const rowEl = (e.target as HTMLElement).closest?.(
      "[data-tree-path][data-tree-row]",
    ) as HTMLElement | null;
    if (!rowEl || !inRowLists(rowEl)) return;
    const path = rowEl.dataset.treePath;
    if (!path) return;
    const isDir = rowEl.dataset.treeIsdir === "1";
    const startX = e.clientX;
    const startY = e.clientY;

    const onMove = (ev: PointerEvent) => {
      const st = dragRef.current;
      if (!st || st.canceled) return;
      if (!st.active) {
        // 임계값 전엔 평범한 클릭 후보다 — 여기서 시작해야 클릭/더블클릭이 안 죽는다.
        if (Math.hypot(ev.clientX - st.startX, ev.clientY - st.startY) < 5) return;
        st.active = true;
        st.paths =
          !st.isDir && treeSel.has(st.path) && treeSel.size > 1
            ? [...treeSel]
            : [st.path];
        document.body.style.userSelect = "none"; // 드래그 중 텍스트 선택 방지
      }
      // 패널 밖으로 나가면 OS 드래그로 넘긴다 — 메일 첨부·탐색기처럼 앱 밖이 대상이다. 창이 아니라
      // 패널 경계인 이유: 창을 최대화하고 브라우저 창을 그 위에 띄워 두면 커서가 남의 창 위에 있어도
      // 좌표는 여전히 우리 창 안이다. 버튼이 눌린 채여야 OS 가 이어받으므로 pointerup 이 아니라 여기다.
      const pr = panelRef.current?.getBoundingClientRect();
      if (
        pr &&
        (ev.clientX < pr.left || ev.clientX > pr.right || ev.clientY < pr.top || ev.clientY > pr.bottom)
      ) {
        const { paths } = st;
        st.cleanup();
        osDragOutRef.current = true;
        ipc
          .startOsFileDrag(projectId, paths)
          .catch((err) => pushToast("error", errorMessage(err)))
          .finally(() => {
            osDragOutRef.current = false;
          });
        return;
      }
      const cont = treeRef.current;
      const el = document.elementFromPoint(ev.clientX, ev.clientY) as HTMLElement | null;
      const hit =
        el && cont?.contains(el)
          ? ((el.closest("[data-tree-path]") as HTMLElement | null) ?? null)
          : null;
      let destDir: string | null = null;
      if (hit) {
        const tPath = hit.dataset.treePath ?? "";
        destDir = hit.dataset.treeIsdir === "1" ? tPath : parentDir(tPath);
      } else if (el && cont?.contains(el)) {
        destDir = ""; // 트리 빈 영역 = 루트
      }
      if (destDir !== null) {
        // 자기 자신/자손 안으로는 불가(폴더), 전부 제자리면 이동할 것이 없다.
        const invalid = st.paths.some(
          (p) => destDir === p || destDir!.startsWith(`${p}/`),
        );
        const allNoop = st.paths.every((p) => parentDir(p) === destDir);
        if (invalid || allNoop) destDir = null;
      }
      st.destDir = destDir;
      // 폴더 행을 직접 겨냥했을 때만 하이라이트 — 파일 행/빈 영역은 고스트 문구가 대상을 알린다.
      const hl =
        destDir !== null && hit?.dataset.treeIsdir === "1" && hit.dataset.treePath === destDir
          ? hit
          : null;
      if (st.overEl !== hl) {
        st.overEl?.classList.remove(...DROP_HL);
        hl?.classList.add(...DROP_HL);
        st.overEl = hl;
      }
      // 컨테이너 가장자리 자동 스크롤 — 긴 트리에서 화면 밖 폴더로도 끌어갈 수 있게.
      if (cont) {
        const r = cont.getBoundingClientRect();
        if (ev.clientY < r.top + 28) cont.scrollTop -= 10;
        else if (ev.clientY > r.bottom - 28) cont.scrollTop += 10;
      }
      ghostRef.current?.update({
        x: ev.clientX,
        y: ev.clientY,
        label:
          st.paths.length > 1
            ? msg.tree.dragItemCount(st.paths.length)
            : (st.paths[0] ?? st.path).split("/").pop() ?? "",
        dest: destDir === null ? null : destDir ? toOsPath(destDir) : "",
      });
    };

    const onUp = () => {
      const st = dragRef.current;
      if (!st) return;
      const { active, paths, destDir } = st;
      st.cleanup();
      if (!active) return;
      // 드래그로 끝난 pointerup 뒤에 따라오는 click이 행 선택/폴더 토글을 바꾸지 않게 한 번 삼킨다.
      const suppress = (ce: MouseEvent) => {
        ce.stopPropagation();
        ce.preventDefault();
        window.removeEventListener("click", suppress, true);
      };
      window.addEventListener("click", suppress, true);
      setTimeout(() => window.removeEventListener("click", suppress, true), 120);
      if (destDir !== null) void moveItems(paths, destDir);
    };

    const onKey = (ev: KeyboardEvent) => {
      if (ev.key !== "Escape") return;
      const st = dragRef.current;
      if (!st) return;
      // 임계값 전이면 평범한 클릭 후보 — 통째로 걷어도 뒤따르는 click이 자연스럽다.
      if (!st.active) {
        st.cleanup();
        return;
      }
      // 활성 드래그 취소: 시각 요소만 즉시 걷고 리스너는 유지한다 — 버튼을 놓을 때 onUp이
      // 리스너 해제와 "드래그로 끝난 click 한 번 삼키기"까지 처리한다. 여기서 cleanup()을
      // 해 버리면 Escape 후 pointerup에 딸려 오는 click이 밑에 있던 행을 선택/토글해 버린다.
      st.canceled = true;
      st.destDir = null;
      st.overEl?.classList.remove(...DROP_HL);
      st.overEl = null;
      ghostRef.current?.update(null);
    };

    // 터치/펜 드래그를 스크롤 제스처가 가로채면 pointerup 없이 pointercancel만 온다 —
    // 안 걷으면 고스트·리스너·userSelect가 남고 dragRef가 차 있어 이후 드래그가 전부 막힌다.
    // 드래그 중 포커스 상실(Alt+Tab)도 같다: 남겨 두면 복귀 후 첫 pointerup이 옛 드래그의
    // 이동을 실행해 버린다. 둘 다 click이 따라오지 않으므로 억제 없이 즉시 접는다.
    const onCancel = () => dragRef.current?.cleanup();
    // 드래그 중 우클릭 메뉴 차단 — 곧 옮겨질 경로를 가리키는 메뉴(삭제/이름 바꾸기)가 열리면
    // 액션 대상이 이동과 어긋난다. capture라 행의 onContextMenu(React 위임)보다 먼저 먹는다.
    const onCtx = (ev: MouseEvent) => {
      if (dragRef.current?.active) {
        ev.preventDefault();
        ev.stopPropagation();
      }
    };

    const cleanup = () => {
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", onUp);
      window.removeEventListener("keydown", onKey);
      window.removeEventListener("pointercancel", onCancel);
      window.removeEventListener("blur", onCancel);
      window.removeEventListener("contextmenu", onCtx, true);
      dragRef.current?.overEl?.classList.remove(...DROP_HL);
      ghostRef.current?.update(null);
      document.body.style.userSelect = "";
      dragRef.current = null;
    };

    dragRef.current = {
      path,
      isDir,
      startX,
      startY,
      active: false,
      canceled: false,
      paths: [path],
      overEl: null,
      destDir: null,
      cleanup,
    };
    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", onUp);
    window.addEventListener("keydown", onKey);
    window.addEventListener("pointercancel", onCancel);
    window.addEventListener("blur", onCancel);
    window.addEventListener("contextmenu", onCtx, true);
  }

  // 새 폴더 — 대상이 폴더면 그 안에, 파일이면 같은 폴더에 만든다.
  function newFolder(m: TreeMenu) {
    const baseDir = m.isDir ? m.path : parentDir(m.path);
    setMenu(null);
    askPrompt({
      title: msg.tree.menu.newFolder,
      label: baseDir ? msg.tree.dialog.createIn(toOsPath(baseDir)) : msg.tree.dialog.createInRoot,
      placeholder: msg.tree.dialog.folderNamePlaceholder,
      confirmLabel: msg.tree.dialog.create,
      validate: validateEntryName,
      onConfirm: (name) => createDir.mutate(joinPath(baseDir, name.trim())),
    });
  }

  // 새 파일 — 임의 확장자(.py/.html/.js/.css …). 폴더면 그 안에, 파일이면 같은 폴더에.
  // 생성 성공 시 방금 만든 파일을 뷰어로 연다(확장자로 구문강조 구동).
  function newFile(m: TreeMenu) {
    const baseDir = m.isDir ? m.path : parentDir(m.path);
    setMenu(null);
    askPrompt({
      title: msg.tree.menu.newFile,
      label: baseDir ? msg.tree.dialog.createIn(toOsPath(baseDir)) : msg.tree.dialog.createInRoot,
      placeholder: msg.tree.dialog.fileNamePlaceholderExample,
      confirmLabel: msg.tree.dialog.create,
      validate: validateEntryName,
      onConfirm: (name) => {
        const rel = joinPath(baseDir, name.trim());
        createFile.mutate(rel, {
          onSuccess: () => activate(rel, name.trim()),
        });
      },
    });
  }

  // 삭제 — 파괴적이라 확인 다이얼로그를 거친다. 멀티선택 안을 우클릭했으면 선택 전체다(사용자 지적 2026-11-09 —
  // 여러 개를 골라 삭제해도 우클릭한 하나만 지워졌다).
  function removeEntry(m: TreeMenu) {
    setMenu(null);
    const targets = deleteTargetsOf(m.path, treeSel);
    if (targets.length > 1) {
      askConfirm({
        title: msg.tree.dialog.deleteManyTitle(targets.length),
        message: msg.tree.dialog.deleteManyMessage(targets.length),
        detail: targets.map(toOsPath).join("\n"),
        confirmLabel: msg.tree.menu.delete,
        danger: true,
        onConfirm: () => {
          deletePath.mutate(targets);
          setTreeSel(new Set());
        },
      });
      return;
    }
    askConfirm({
      title: msg.tree.dialog.deleteTitle(m.isDir),
      message: msg.tree.dialog.deleteMessage(m.name),
      detail: absOf(m.path),
      confirmLabel: msg.tree.menu.delete,
      danger: true,
      onConfirm: () => deletePath.mutate([m.path]),
    });
  }

  // 이름 바꾸기 — 같은 폴더 안에서 이름만 바꾼다. 성공 후 펼침 상태·뷰어 탭·멀티선택을 새 경로로
  // 옮긴다: 안 옮기면 방금 이름 바꾼 폴더가 접히고, 열려 있던 탭이 사라진 경로를 가리킨다.
  renameRef.current = renameEntry;
  function renameEntry(m: TreeMenu) {
    setMenu(null);
    askPrompt({
      title: msg.tree.dialog.renameTitle(m.isDir),
      label: toOsPath(m.path),
      placeholder: m.isDir ? msg.tree.dialog.folderNamePlaceholder : msg.tree.dialog.fileNamePlaceholder,
      defaultValue: m.name,
      confirmLabel: msg.tree.dialog.renameConfirm,
      validate: validateEntryName,
      onConfirm: (v) => {
        const newName = v.trim();
        if (newName === m.name) return; // 이름이 그대로면 호출할 이유가 없다
        renamePath.mutate(
          { relPath: m.path, newName },
          {
            onSuccess: (newRel) => {
              useTreeState.getState().renameTo(projectId, m.path, newRel);
              useUi.getState().renameViewerPaths(projectId, m.path, newRel);
              // 멀티선택에도 옛 경로가 남는다 — 같은 규칙으로 옮겨 일괄 변환이 죽은 경로를 잡지 않게.
              setTreeSel((prev) => {
                const next = new Set<string>();
                for (const p of prev)
                  next.add(
                    p === m.path
                      ? newRel
                      : p.startsWith(`${m.path}/`)
                        ? newRel + p.slice(m.path.length)
                        : p,
                  );
                return next;
              });
            },
          },
        );
      },
    });
  }

  // 변환 바이트를 디스크에 쓴다 — 기존 파일 충돌 시 덮어쓰기 확인 후 재시도(데이터 손실 방지).
  // note: 첫 프레임만 변환되는 애니메이션(gif) 등 사용자에게 알릴 꼬리표.
  function saveConverted(
    target: string,
    base64: string,
    note = "",
    overwrite = false,
  ) {
    saveImage.mutate(
      { relPath: target, base64, overwrite },
      {
        onSuccess: () =>
          pushToast("success", currentMessages().tree.toast.converted(target.split("/").pop() ?? "", note)),
        onError: (e) => {
          if (isIpcError(e) && e.code === "ALREADY_EXISTS") {
            const d = currentMessages().tree.dialog;
            askConfirm({
              title: d.overwriteTitle,
              message: d.overwriteMessage(target.split("/").pop() ?? ""),
              detail: absOf(target),
              confirmLabel: d.overwriteTitle,
              danger: true,
              onConfirm: () => saveConverted(target, base64, note, true),
            });
          } else {
            pushToast("error", errorMessage(e));
          }
        },
      },
    );
  }

  // 한 이미지를 대상 포맷으로 디코드+인코딩해 {대상경로, base64, 꼬리표}를 만든다(쓰기 직전 단계).
  async function encodeImageToTarget(relPath: string, fmt: ImgFormat) {
    const { mime, base64 } = await ipc.readFileBase64(projectId, relPath);
    const image = await loadImage(`data:${mime};base64,${base64}`);
    if (!image.naturalWidth || !image.naturalHeight) {
      throw new Error(msg.tree.convert.imageSizeUnknown);
    }
    const c = document.createElement("canvas");
    c.width = image.naturalWidth;
    c.height = image.naturalHeight;
    const ctx = c.getContext("2d");
    if (!ctx) throw new Error(msg.tree.convert.canvasContextFailed);
    if (fmt === "jpeg") {
      ctx.fillStyle = "#ffffff";
      ctx.fillRect(0, 0, c.width, c.height);
    }
    ctx.drawImage(image, 0, 0);
    const bytes = await encodeCanvas(c, fmt, 90);
    // 일괄 변환은 3장씩 겹친다 — 24MP 캔버스 하나가 ~100MB 라 GC 를 기다리지 않고 바로 놓는다.
    c.width = c.height = 0;
    // 애니메이션 gif 는 캔버스가 첫 프레임만 래스터화하므로 사용자에게 알린다.
    const note = /\.gif$/i.test(relPath) ? msg.tree.convert.gifFirstFrameNote : "";
    return {
      target: convertTargetOf(relPath, fmt),
      base64: bytesToBase64(bytes),
      note,
    };
  }

  // 로컬 .html을 내장 브라우저에서 연다. 백엔드가 루프백 http URL을 만들어 주면(파일의 상위
  // 폴더가 서버 루트라 상대·루트절대 서브리소스 모두 로드된다) classifyMode가 iframe으로 렌더한다.
  async function openHtmlInBrowser(m: TreeMenu) {
    setMenu(null);
    try {
      // 같은 파일의 프리뷰 탭이 이미 있으면 재사용한다(중복 탭 방지).
      const bs = useBrowsers.getState();
      const existing = bs.tabIds.find((id) => {
        const p = bs.items[id]?.preview;
        return p?.projectId === projectId && p?.relPath === m.path;
      });
      if (existing) {
        // 시작 시 재발급이 실패해 URL이 빈(죽은) 탭이면 지금 재발급해 되살린다 —
        // 안 그러면 매번 빈 탭만 활성화돼 그 파일 프리뷰가 조용히 잠긴다.
        const cur = bs.items[existing]?.url ?? "";
        if (!cur || !isPreviewUrl(cur)) {
          const url = await ipc.previewLocalUrl(projectId, m.path);
          bs.refreshPreview(existing, url, { projectId, relPath: m.path });
        }
        useTerminals.getState().setActiveTab(projectId, existing);
        return;
      }
      const url = await ipc.previewLocalUrl(projectId, m.path); // m.path = 트리 상대(슬래시) 경로
      // preview 출처를 함께 저장 — 앱 재시작 후에도 이 탭의 URL을 재발급해 되살릴 수 있다.
      // 제목은 만들 때 같이 넘긴다(없으면 "127.0.0.1:<port>"로 뜬다) — 모아보기 창에선 탭이 메인에서 만들어져
      // 나중에 setTitle을 불러도 이 창엔 아직 항목이 없다.
      openBrowserTab(projectId, url, { projectId, relPath: m.path }, { title: m.name });
    } catch (e) {
      pushToast("error", errorMessage(e));
    }
  }

  // 단일 변환 — 같은 폴더에 형제 파일로 저장(충돌 시 덮어쓰기 확인).
  async function convert(m: TreeMenu, fmt: ImgFormat) {
    setMenu(null);
    const jobId = startImageConvertJob(formatLabelOf(fmt), 1);
    updateImageConvertJob(jobId, { current: m.name });
    try {
      const { target, base64, note } = await encodeImageToTarget(m.path, fmt);
      saveConverted(target, base64, note);
    } catch (e) {
      pushToast("error", errorMessage(e));
    } finally {
      finishImageConvertJob(jobId);
    }
  }

  // 일괄 변환 — 선택한 이미지들을 한꺼번에. 기존 파일 충돌은 모아서 한 번에 덮어쓰기 확인하고,
  // 같은 대상 이름끼리의 배치 내 충돌(예: a.png+a.jpg→a.webp)은 뒤엣것을 건너뛴다(자기덮어쓰기 방지).
  // 쓰기는 ipc.writeFileBytes 직접 호출 후 끝에 한 번만 무효화한다(리페치 폭주 회피).
  async function convertBatch(paths: string[], fmt: ImgFormat) {
    setMenu(null);
    const conflicts: { target: string; base64: string }[] = [];
    // 대상 이름은 경로만으로 정해진다 — 해독 전에 배치 내 중복을 걸러 순서(앞엣것 우선)를 병렬과 무관하게 지킨다.
    const seenTargets = new Set<string>();
    const todo = paths.filter((p) => {
      const t = convertTargetOf(p, fmt);
      if (seenTargets.has(t)) return false;
      seenTargets.add(t);
      return true;
    });
    const dup = paths.length - todo.length;
    let ok = 0;
    let fail = 0;
    let done = 0;
    // 실패는 건너뛰되 **사유는 남긴다** — 첫 사유는 끝의 토스트에, 전부는 로그 파일에. 예전엔 개수만 셌다: 릴리스에서
    // AVIF 가 한 장도 안 되는데(CSP 가 코덱 WASM 을 거절) 화면엔 "실패 24"뿐이라 넉 달 동안 원인을 알 길이 없었다(2026-11-25).
    let firstFailure = "";
    const failed = (p: string, e: unknown) => {
      fail++;
      logFatal(`[image-convert] ${p} → ${formatLabelOf(fmt)}:`, e);
      if (!firstFailure) firstFailure = `${p.split("/").pop() ?? p}: ${errorMessage(e)}`;
    };
    const jobId = startImageConvertJob(formatLabelOf(fmt), todo.length);
    let next = 0;
    const worker = async () => {
      while (next < todo.length && !isImageConvertCancelled(jobId)) {
        const p = todo[next++];
        updateImageConvertJob(jobId, { current: p.split("/").pop() ?? p });
        try {
          const { target, base64 } = await encodeImageToTarget(p, fmt);
          try {
            await ipc.writeFileBytes(projectId, target, base64, false);
            ok++;
          } catch (e) {
            if (isIpcError(e) && e.code === "ALREADY_EXISTS")
              conflicts.push({ target, base64 });
            else failed(p, e);
          }
        } catch (e) {
          failed(p, e); // 디코드/인코드 실패(손상·미지원·코덱 로드 실패)
        }
        updateImageConvertJob(jobId, { done: ++done, failed: fail });
      }
    };
    const failureNote = () => (firstFailure ? msg.tree.toast.batchFirstFailure(firstFailure) : "");
    try {
      await Promise.all(Array.from({ length: Math.min(CONVERT_PARALLEL, todo.length) }, worker));
    } finally {
      finishImageConvertJob(jobId);
    }
    if (ok) invalidateImageWrites();
    if (conflicts.length) {
      pushToast(
        "info",
        msg.tree.toast.batchConvertedWithConflicts(ok, conflicts.length, dup, fail) + failureNote(),
      );
      askConfirm({
        title: msg.tree.dialog.overwriteTitle,
        message: msg.tree.dialog.batchOverwriteMessage(conflicts.length),
        confirmLabel: msg.tree.dialog.overwriteAll,
        danger: true,
        onConfirm: () => {
          void (async () => {
            let ok2 = 0;
            for (const c of conflicts) {
              try {
                await ipc.writeFileBytes(projectId, c.target, c.base64, true);
                ok2++;
              } catch {
                /* 개별 실패는 무시 */
              }
            }
            if (ok2) invalidateImageWrites();
            pushToast("success", currentMessages().tree.toast.batchOverwritten(ok2));
          })();
        },
      });
    } else {
      pushToast(fail ? "error" : "success", msg.tree.toast.batchConverted(ok, dup, fail) + failureNote());
    }
  }

  // 로고로 지정할 수 있는지 — 변환·편집(menuIsImage)과 달리 **svg를 포함한다**.
  // 로고는 `<img>`로 그리기만 하므로 캔버스 래스터화 제약이 없다(태스크 54).
  const menuIsLogoable = menu ? !menu.isDir && isImage(menu.name) : false;
  // 이미지 변환/편집 대상은 캔버스가 안정적으로 래스터화하는 파일만 — SVG(벡터·무내재크기)는 제외.
  const menuIsImage = menu
    ? !menu.isDir && isImage(menu.name) && !/\.svg$/i.test(menu.name)
    : false;
  // 브라우저로 열 수 있는 HTML 문서인지 — 파일(디렉토리·루트 아님)이면서 .html류.
  const menuIsHtml = menu ? !menu.isDir && !menu.root && isHtml(menu.name) : false;
  // 실행 파일(더블클릭 실행과 같은 게이트) — 우클릭 메뉴에도 실행 항목을 노출한다.
  const menuIsRunnable = menu
    ? !menu.isDir && !menu.root && isRunnable(menu.name)
    : false;
  // 오피스 도구로 고칠 수 있는 문서 — 더블클릭은 앱 안의 뷰어 그대로 두고 우클릭에만 둔다.
  const menuOfficeApp = menu && !menu.isDir && !menu.root ? officeAppForFile(menu.name) : null;
  // 즐겨찾는 파일(기능 모음) — 파일만. 실행 파일이 아니어도 된다: 누르면 OS 기본 앱으로 열린다.
  const menuFavorite: FavoriteFile | null =
    menu && !menu.isDir && !menu.root ? { projectId, relPath: menu.path } : null;
  const menuIsFavorite =
    !!menuFavorite && (settings?.favoriteFiles ?? []).some((f) => sameFavoriteFile(f, menuFavorite));
  const toggleFavoriteFile = (f: FavoriteFile) =>
    void updateSettings((cur) => {
      const list = cur.favoriteFiles ?? [];
      return {
        favoriteFiles: list.some((x) => sameFavoriteFile(x, f))
          ? list.filter((x) => !sameFavoriteFile(x, f))
          : [...list, f],
      };
    });
  // 멀티선택된 변환 가능 이미지들 — 우클릭 대상이 선택에 포함되면 일괄 변환 메뉴를 띄운다.
  const selImages = useMemo(
    () => [...treeSel].filter((p) => isImage(p) && !/\.svg$/i.test(p)),
    [treeSel],
  );
  const menuDeleteCount = menu && !menu.root ? deleteTargetsOf(menu.path, treeSel).length : 1;
  // 파일 크기는 메뉴를 여는 순간 stat 한 번 — 폴더 합계는 비싸서 속성 대화상자에서만 걷는다.
  const menuProps = usePathProperties(projectId, menu && !menu.isDir && !menu.root ? menu.path : null);
  const showBatch =
    !!menu &&
    !menu.isDir &&
    !menu.root &&
    selImages.length >= 2 &&
    treeSel.has(menu.path);

  // 접힘·폭은 **사이드바 패널의** 영속 상태다. 모달이 그것을 따르면 사이드바를 접어 둔
  // 사용자는 모달에서도 28px 스트립만 보게 된다(태스크 55에서 같은 유형의 실사고).
  if (collapsed && !modal)
    return <CollapsedPanelStrip title="Files" onExpand={toggleCollapsed} />;

  return (
    <div
      ref={panelRef}
      style={modal ? undefined : { width }}
      className={`relative flex h-full flex-col bg-panel ${
        modal ? "w-full min-w-0" : "shrink-0 border-r border-edge"
      }`}
    >
      <div className="flex items-center gap-2 border-b border-edge px-3 py-2">
        {modal ? (
          <>
            <ProjectLogo projectId={projectId} />
            <span className="min-w-0 truncate font-semibold">
              {project?.name ?? projectId}
            </span>
          </>
        ) : (
          <span className="font-semibold">Files</span>
        )}
        <div className="flex-1" />
        <button
          title={msg.tree.header.newFileRootTitle}
          onClick={() =>
            newFile({ x: 0, y: 0, name: "", path: "", isDir: true })
          }
          className="rounded p-1 text-fg-dim hover:bg-raised hover:text-fg"
        >
          <FilePlus size={14} />
        </button>
        <button
          title={msg.tree.header.newFolderRootTitle}
          onClick={() =>
            newFolder({ x: 0, y: 0, name: "", path: "", isDir: true })
          }
          className="rounded p-1 text-fg-dim hover:bg-raised hover:text-fg"
        >
          <FolderPlus size={14} />
        </button>
        {/* 모달에는 접을 패널이 없다 — 그 자리에 닫기(X)를 둔다. */}
        {modal ? (
          <button
            title={msg.tree.header.close}
            onClick={onClose}
            className="rounded p-1 text-fg-dim hover:bg-raised hover:text-fg"
          >
            <X size={14} />
          </button>
        ) : (
          <button
            title={msg.tree.header.collapsePanel}
            onClick={toggleCollapsed}
            className="rounded p-1 text-fg-dim hover:bg-raised hover:text-fg"
          >
            <ChevronsLeft size={14} />
          </button>
        )}
      </div>
      <div
        ref={treeRef}
        onPointerDown={onTreePointerDown}
        onDragOver={onOsDragOver}
        onDragLeave={onOsDragLeave}
        onDrop={onOsDrop}
        className="min-h-0 flex-1 overflow-auto py-1 text-[13px]"
        onContextMenu={(e) => {
          // 빈 영역 우클릭 → 루트 새 폴더 메뉴 (행은 stopPropagation으로 여기 안 온다).
          e.preventDefault();
          setMenu({
            x: e.clientX,
            y: e.clientY,
            path: "",
            name: "",
            isDir: true,
            root: true,
          });
        }}
      >
        <TreeStatusCtx.Provider value={treeStatus}>
          <TreeRowCtx.Provider value={rowApi}>
            <TreeMenuCtx.Provider value={setMenu}>
              <div key={projectId} className="w-max min-w-full">
                <DirChildren projectId={projectId} path="" depth={0} />
              </div>
            </TreeMenuCtx.Provider>
          </TreeRowCtx.Provider>
        </TreeStatusCtx.Provider>
      </div>
      {/* 종류별 서브 패널 — 닫혀 있으면 탭 줄만, 열면 위 가장자리를 끌어 높이를 바꾼다(트리가 나머지를 쓴다). */}
      <div
        data-gpv="tree-kind-panel"
        style={kindTab ? { height: kindHeight } : undefined}
        className={`flex shrink-0 flex-col border-t border-edge ${kindTab ? "max-h-[80%] min-h-0" : ""}`}
      >
        {kindTab && (
          <div
            onMouseDown={startKindResize}
            className="h-[3px] shrink-0 cursor-row-resize transition-colors hover:bg-accent"
          />
        )}
        <KindTabBar tab={kindTab} onTab={setKindTab} kinds={kinds} />
        {kindTab && (
          <div
            ref={kindRef}
            onPointerDown={onTreePointerDown}
            onContextMenu={(e) => e.preventDefault()}
            className="min-h-0 flex-1 overflow-auto border-t border-edge text-[13px]"
          >
            <TreeStatusCtx.Provider value={treeStatus}>
              <TreeRowCtx.Provider value={rowApi}>
                <TreeMenuCtx.Provider value={setMenu}>
                  <KindFileList key={projectId} tab={kindTab} kinds={kinds} />
                </TreeMenuCtx.Provider>
              </TreeRowCtx.Provider>
            </TreeStatusCtx.Provider>
          </div>
        )}
      </div>
      {/* 모달은 고정 크기라 폭 핸들이 없다 — 남기면 사이드바의 영속 폭을 모달이 바꾼다. */}
      {!modal && (
        <ResizeHandle onMouseDown={startResize} onDoubleClick={fitToContent} />
      )}
      {/* 드래그 이동 고스트 — 커서 옆 라벨 + 대상 폴더 안내 */}
      <DragGhost ref={ghostRef} />

      {menu && (
        <div
          className="fixed z-50 max-h-[80vh] min-w-52 overflow-y-auto rounded-md border border-edge bg-panel py-1 text-[13px] shadow-xl"
          style={
            // 아래쪽 절반에서 열면 메뉴를 위로 펼쳐(커서에 하단 고정) 화면 밖으로 잘리지 않게 한다.
            menu.y > window.innerHeight / 2
              ? {
                  left: Math.min(menu.x, window.innerWidth - 220),
                  bottom: window.innerHeight - menu.y,
                }
              : {
                  left: Math.min(menu.x, window.innerWidth - 220),
                  top: menu.y,
                }
          }
          onClick={(e) => e.stopPropagation()}
        >
          {menu.root ? (
            <>
              <MenuItem
                icon={FilePlus}
                label={msg.tree.menu.newFile}
                onClick={() => newFile(menu)}
              />
              <MenuItem
                icon={FolderPlus}
                label={msg.tree.menu.newFolder}
                onClick={() => newFolder(menu)}
              />
            </>
          ) : (
            <>
              {/* 파일 종류를 가리지 않는다 — 뷰어(DiffViewer)가 마크다운·텍스트·이미지·동영상·
                  Office를 이미 다 분기하므로, 여기서 확장자 화이트리스트를 두면 "왜 이 파일은
                  안 되지?"만 만든다. 메인 창에서 열리는 것은 여기서도 열린다. */}
              {menuIsRunnable && (
                <MenuItem
                  icon={Play}
                  label={msg.tree.menu.run}
                  onClick={() => {
                    // 더블클릭 실행과 동일 경로 — 토스트 처리까지 onDouble이 담당한다.
                    onDouble(menu.path, menu.name);
                    setMenu(null);
                  }}
                />
              )}
              {menuOfficeApp && officeApps.includes(menuOfficeApp) && (
                <MenuItem
                  icon={Pencil}
                  label={msg.officeApp.openIn(msg.officeApp.names[menuOfficeApp])}
                  onClick={() => {
                    openOfficeApp(menuOfficeApp, { projectId, relPath: menu.path });
                    setMenu(null);
                  }}
                />
              )}
              {menuFavorite && (
                <MenuItem
                  icon={Star}
                  label={menuIsFavorite ? msg.tree.menu.removeFavoriteFile : msg.tree.menu.addFavoriteFile}
                  onClick={() => {
                    toggleFavoriteFile(menuFavorite);
                    setMenu(null);
                  }}
                />
              )}
              <MenuItem
                icon={ExternalLink}
                label={msg.tree.menu.openInNewWindow}
                onClick={() => {
                  // 이 트리가 보고 있는 저장소 id를 넘긴다 — 임베디드 저장소 파일이 바깥 레포
                  // 기준으로 해석되지 않게(이미지 편집과 같은 이유).
                  // 폴더는 파일 뷰어가 못 읽는다(os error 5) — 폴더 창(썸네일·목록·탐색)으로 연다.
                  if (menu.isDir) {
                    if (projectPath)
                      openFolderWindow(absOf(menu.path), { id: projectId, root: projectPath });
                  } else openDocWindow(projectId, menu.path);
                  setMenu(null);
                }}
              />
              {pdfvisorAvailable && !menu.isDir && isPdf(menu.name) && (
                <MenuItem
                  icon={FilePenLine}
                  label={msg.pdfvisor.openFile}
                  onClick={() => {
                    void ipc
                      .pdfvisorOpenProjectFile(projectId, menu.path)
                      .catch((err: unknown) => pushToast("error", currentMessages().pdfvisor.launchFailed(errorMessage(err))));
                    setMenu(null);
                  }}
                />
              )}
              {!menu.isDir && isSqliteFileName(menu.name) && (
                <MenuItem
                  icon={Database}
                  label={msg.tree.menu.openAsSqlite}
                  onClick={() => {
                    void openSqliteFile(qc, projectId, absOf(menu.path));
                    setMenu(null);
                    // 모달 트리 뒤에 DB 탭이 열리므로 모달을 닫아 보이게 한다(패널 변형엔 onClose 가 없다).
                    onClose?.();
                  }}
                />
              )}
              <div className="my-1 border-t border-edge/60" />
              {showBatch && (
                <>
                  <div className="px-3 py-1 text-[11px] text-fg-dim">
                    {msg.tree.menu.selectedImages(selImages.length)}
                  </div>
                  {FORMATS.map((f) => (
                    <MenuItem
                      key={`batch-${f.id}`}
                      icon={ImageDown}
                      label={msg.tree.menu.batchConvertTo(f.label)}
                      onClick={() => void convertBatch(selImages, f.id)}
                    />
                  ))}
                  <div className="my-1 border-t border-edge/60" />
                </>
              )}
              {menuIsHtml && (
                <>
                  <MenuItem
                    icon={Globe}
                    label={msg.tree.menu.openInBrowser}
                    onClick={() => openHtmlInBrowser(menu)}
                  />
                  <div className="my-1 border-t border-edge/60" />
                </>
              )}
              {menuIsImage && (
                <>
                  <MenuItem
                    icon={Pencil}
                    label={msg.tree.menu.editImage}
                    onClick={() => {
                      // 더블클릭과 **같은 함수·같은 크기**로 별도 창을 연다 — 여기만 모달로
                      // 두면 같은 파일이 진입 경로에 따라 다른 UI로 갈린다. 저장소 id를 함께
                      // 넘기는 이유는 그대로다: 임베디드 저장소 파일이 바깥 레포 기준으로
                      // 저장되는 것을 막는다(설계 D1).
                      openDocWindow(projectId, menu.path, {
                        size: [1180, 860],
                        edit: true,
                      });
                      setMenu(null);
                    }}
                  />
                  {FORMATS.map((f) => (
                    <MenuItem
                      key={f.id}
                      icon={ImageDown}
                      label={msg.tree.menu.convertTo(f.label)}
                      onClick={() => void convert(menu, f.id)}
                    />
                  ))}
                  <div className="my-1 border-t border-edge/60" />
                </>
              )}
              {menuIsLogoable && (
                <>
                  <MenuItem
                    icon={ImageIcon}
                    label={msg.tree.menu.setAsLogo}
                    onClick={() => {
                      // menu.path는 outer 레포 기준 상대경로 — 임베디드 저장소 파일도 같은 기준이라
                      // 패널 prop인 projectId와 그대로 맞는다.
                      setLogo.mutate({ id: projectId, relPath: menu.path });
                      setMenu(null);
                    }}
                  />
                  <div className="my-1 border-t border-edge/60" />
                </>
              )}
              <MenuItem
                icon={FilePlus}
                label={msg.tree.menu.newFile}
                onClick={() => newFile(menu)}
              />
              <MenuItem
                icon={FolderPlus}
                label={msg.tree.menu.newFolder}
                onClick={() => newFolder(menu)}
              />
              <MenuItem
                icon={ClipboardCopy}
                label={menuDeleteCount > 1 ? msg.tree.menu.copyMany(menuDeleteCount) : msg.tree.menu.copy}
                onClick={() => {
                  copyFilesOf(menu);
                  setMenu(null);
                }}
              />
              <MenuItem
                icon={ClipboardPaste}
                label={msg.tree.menu.paste}
                onClick={() => {
                  pasteInto(menu);
                  setMenu(null);
                }}
              />
              <MenuItem
                icon={CopyPlus}
                label={msg.tree.menu.duplicate}
                onClick={() => {
                  duplicatePath.mutate(menu.path);
                  setMenu(null);
                }}
              />
              <MenuItem
                icon={PencilLine}
                label={msg.tree.menu.rename}
                onClick={() => renameEntry(menu)}
              />
              <MenuItem
                icon={Trash2}
                label={menuDeleteCount > 1 ? msg.tree.menu.deleteMany(menuDeleteCount) : msg.tree.menu.delete}
                danger
                onClick={() => removeEntry(menu)}
              />
              <div className="my-1 border-t border-edge/60" />
              <MenuItem
                icon={Copy}
                label={msg.tree.menu.copyPath}
                onClick={() => copy(absOf(menu.path), msg.tree.toast.copyPathDone)}
              />
              <MenuItem
                icon={Link}
                label={msg.tree.menu.copyRelPath}
                onClick={() => copy(toOsPath(menu.path), msg.tree.toast.copyRelPathDone)}
              />
              <MenuItem
                icon={Type}
                label={msg.tree.menu.copyName}
                onClick={() => copy(menu.name, msg.tree.toast.copyNameDone)}
              />
              <div className="my-1 border-t border-edge/60" />
              <MenuItem
                icon={Info}
                label={msg.tree.menu.properties}
                hint={!menu.isDir && menuProps.data ? formatBytes(menuProps.data.size) : undefined}
                onClick={() => {
                  setPropsTarget({ path: menu.path, name: menu.name, isDir: menu.isDir });
                  setMenu(null);
                }}
              />
            </>
          )}
        </div>
      )}
      {propsTarget && (
        <PathPropertiesDialog projectId={projectId} target={propsTarget} onClose={() => setPropsTarget(null)} />
      )}
    </div>
  );
}
