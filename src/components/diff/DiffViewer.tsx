import { ensureMonacoTheme, monaco } from "./monaco-setup";
import {
  getDefContext,
  registerGotoDefinition,
  restoreDefContext,
  setDefContext,
  warmDefinitionCache,
} from "./goto-definition";
import { registerFindReferences } from "./find-references";
import {
  getFormatContext,
  registerFormatProviders,
  restoreFormatContext,
  setFormatContext,
} from "./format-provider";
import { clearLintMarkers, refreshLintMarkers } from "./lint-markers";
import { registerPythonOutline } from "./python-outline";

import { extToLang } from "../../lib/lsp/client";
import { registerLspProviders } from "../../lib/lsp/providers";
import { lspChangeDoc, lspCloseDoc, lspOpenDoc, lspSaveDoc } from "../../lib/lsp/sync";

import { DiffEditor, Editor } from "@monaco-editor/react";
import type { DiffOnMount, OnMount } from "@monaco-editor/react";
import {
  Code2,
  ExternalLink,
  Eye,
  FileQuestion,
  FileSpreadsheet,
  FileText,
  FileWarning,
  FoldVertical,
  Pencil,
  Presentation,
  Save,
  UnfoldVertical,
  Wand2,
  WrapText,
} from "lucide-react";
import { lazy, Suspense, useCallback, useEffect, useMemo, useRef, useState } from "react";

import type { Messages } from "../../i18n/messages";
import { currentMessages, useMessages } from "../../i18n/ui-language";
import { encodingLabel, errorMessage, ipc, isIpcError } from "../../lib/ipc";
import type { DiffTarget } from "../../lib/ipc";
import { isMod } from "../../lib/platform";
import { isDocx, isImage, isOffice, isPdf, isPlayable, isPptx, isXlsx, languageOf, opensInOwnViewer } from "../../lib/language-map";
import { translateRequest } from "../../lib/translate";
import { useDiff, useLargeFileStamp, useReopenWithEncoding, useSettings, useWriteFile } from "../../queries";
import { useUi } from "../../stores/ui";
import { EmptyState } from "../common/EmptyState";
import DocxView from "../office/DocxView";
import PptxView from "../office/PptxView";
import XlsxView from "../office/XlsxView";
import ImageView from "./ImageView";
import MediaView from "./MediaView";
import MarkdownView from "./MarkdownView";
import { HtmlLiveView } from "./HtmlLiveView";

// PDF 뷰어는 lazy — 이 파일은 유휴 선로딩(main.tsx)되므로 정적 import면 pdf.js가 앱 시작마다 실린다.
const PdfView = lazy(() => import("../pdf/PdfView"));

/** Office 문서 종류별 아이콘. 확장자 접두사로 가족을 가른다(doc/xls/ppt + m·x 변형). 이름은 officeKindName. */
const OFFICE_KIND = [
  { prefix: "doc", icon: FileText },
  { prefix: "xls", icon: FileSpreadsheet },
  { prefix: "ppt", icon: Presentation },
] as const;

function officeKindName(prefix: (typeof OFFICE_KIND)[number]["prefix"], msg: Messages): string {
  switch (prefix) {
    case "doc":
      return msg.git.diff.officeWord;
    case "xls":
      return msg.git.diff.officeExcel;
    case "ppt":
      return msg.git.diff.officePowerPoint;
  }
}

/**
 * Office 문서 카드 — 앱 안에서 그리지 않는 경우에 OS 기본 앱으로 넘긴다.
 *
 * OOXML(xlsx·xlsm → XlsxView, docx·docm → DocxView, pptx·pptm·ppsx → PptxView)은 커밋 보기까지 자체 보기가 그린다. 여기로
 * 오는 것은 구형 이진 형식(.doc·.xls·.ppt)뿐이다. 단계·범위는 DOCS/office-viewer-design.md.
 */
function OfficeView({
  projectId,
  path,
  mode,
}: {
  projectId: string;
  path: string;
  mode: DiffTarget["mode"];
}) {
  const msg = useMessages();
  const pushToast = useUi((s) => s.pushToast);
  const ext = path.split(".").pop()?.toLowerCase() ?? "";
  const kind = OFFICE_KIND.find((k) => ext.startsWith(k.prefix));
  // 커밋 뷰에서도 여는 건 **작업 트리의 현재 파일**이다(다른 뷰와 달리 과거 버전을 꺼내지
  // 않는다). 말 안 하면 사용자는 그 커밋 시점 문서를 본다고 믿는다 — 조용히 다른 내용이다.
  const desc = mode === "commit" ? msg.office.common.legacyDescCommit : msg.office.common.legacyDesc;
  return (
    <EmptyState
      icon={kind?.icon ?? FileQuestion}
      title={kind ? officeKindName(kind.prefix, msg) : msg.git.diff.officeGeneric}
      desc={desc}
      action={
        <button
          onClick={() =>
            void ipc
              .runExecutable(projectId, path)
              .catch((e) => pushToast("error", errorMessage(e)))
          }
          className="flex items-center gap-1.5 rounded border border-edge px-3 py-1.5 text-xs text-fg-muted hover:bg-raised hover:text-fg"
        >
          <ExternalLink size={13} /> {msg.git.diff.openExternally}
        </button>
      }
    />
  );
}

function modeLabel(target: DiffTarget, msg: Messages): string {
  switch (target.mode) {
    case "worktree":
      return msg.git.diff.modeWorktree;
    case "index":
      return msg.git.diff.modeIndex;
    case "commit":
      return msg.git.diff.modeCommit(target.sha.slice(0, 7));
    case "file":
      return msg.git.diff.modeFile;
  }
}

// ── 미저장 편집 초안 ──
//
// 편집 내용을 담고 있는 곳은 Monaco 모델 하나뿐이고, <Editor>의 key가 바뀌면(파일 전환·프로젝트
// 전환·커밋 뷰 전환) 모델이 dispose되면서 통째로 사라진다. 저장 전이면 git에도 없어 복구 수단이
// 0이다. 커밋 메시지는 CommitForm이 이미 같은 이유로 초안을 남기고 있는데(gp:commit-draft:*)
// 파일 편집만 빠져 있었다. 앱이 어떤 식으로 죽든(패닉·강제 종료·전원 차단) 살아남게 한다.
const fileDraftKey = (editorKey: string) => `gp:file-draft:${editorKey}`;

function loadFileDraft(editorKey: string): string | null {
  try {
    return localStorage.getItem(fileDraftKey(editorKey));
  } catch {
    return null;
  }
}

/** 디스크 내용(baseline)과 같아지면 지운다 — 되돌린 편집이 초안으로 남지 않게. */
function saveFileDraft(editorKey: string, content: string, baseline: string) {
  try {
    if (content === baseline) localStorage.removeItem(fileDraftKey(editorKey));
    else localStorage.setItem(fileDraftKey(editorKey), content);
  } catch {
    // 초안은 편의 기능이라 저장 실패(용량 초과 등)는 조용히 무시한다 — CommitForm과 동일.
  }
}

function clearFileDraft(editorKey: string) {
  try {
    localStorage.removeItem(fileDraftKey(editorKey));
  } catch {
    /* 위와 동일 */
  }
}

/**
 * 단일 파일 보기(트리 클릭)용 — diff 전용 옵션 제외. 편집 가능(readOnly는 동적).
 *
 * Monaco 자체 메뉴(`contextmenu`)는 **여기서 끄지 않는다.** 상수에 `contextmenu: false`를 두면
 * 이 컴포넌트를 쓰는 모든 곳(Git 모달·문서 창)에서 우클릭 메뉴가 사라져 "선택 영역 번역"
 * (태스크 61)이 통째로 죽는다 — 대체 메뉴가 있는 곳(뷰어 탭)만 `suppressContextMenu`로 끈다.
 */
const FILE_OPTIONS = {
  automaticLayout: true,
  minimap: { enabled: false },
  renderOverviewRuler: false,
  scrollBeyondLastLine: false,
  fontSize: 13,
  fontFamily: '"Cascadia Code", Consolas, "D2Coding", monospace',
  lineNumbersMinChars: 4,
  padding: { top: 8 },
  hover: { delay: 150 }, // 기본 300ms — 시그니처 툴팁 반응을 반 박자 빠르게
} as const;

const DIFF_OPTIONS = {
  readOnly: true,
  originalEditable: false,
  renderSideBySide: true,
  automaticLayout: true,
  hideUnchangedRegions: { enabled: true },
  ignoreTrimWhitespace: false,
  minimap: { enabled: false },
  renderOverviewRuler: false,
  scrollBeyondLastLine: false,
  fontSize: 13,
  fontFamily: '"Cascadia Code", Consolas, "D2Coding", monospace',
  lineNumbersMinChars: 4,
  padding: { top: 8 },
  hover: { delay: 150 },
} as const;

/** 자동 줄 바꿈 토글 — Monaco 우클릭 메뉴(뷰어 패널 밖의 문서 창·Git 모달은 Monaco 메뉴를 쓴다)와
 *  Alt+Z(VS Code와 같은 키). 값은 전역 한 개(useUi.viewerWordWrap)라 모든 뷰어가 같이 바뀐다.
 *  1회 등록이라 라벨은 마운트 시점 언어로 만든다(gp.save와 같은 이유). */
function addWordWrapAction(editor: monaco.editor.IStandaloneCodeEditor): monaco.IDisposable {
  return editor.addAction({
    id: "gp.wordWrap",
    label: currentMessages().git.diff.wordWrapAction,
    keybindings: [monaco.KeyMod.Alt | monaco.KeyCode.KeyZ],
    contextMenuGroupId: "navigation",
    contextMenuOrder: 99,
    run: () => useUi.getState().toggleViewerWordWrap(),
  });
}

/** 에디터의 현재 선택 텍스트(없으면 ""). 번역 액션·pane 메뉴가 같은 값을 본다. */
function selectedText(editor: monaco.editor.ICodeEditor): string {
  const sel = editor.getSelection();
  return sel ? (editor.getModel()?.getValueInRange(sel) ?? "") : "";
}

/**
 * 우클릭 메뉴가 **열린 순간**의 선택을 바깥에서 읽는 통로(`selectionRef`).
 * 전역 싱글턴이 아니라 패널마다 하나씩 — 뷰어는 패널이 여럿이라 마지막 마운트가 이기면 안 된다.
 */
export type SelectionRef = { current: (() => string) | null };

export default function DiffViewer({
  projectId,
  target,
  onOpenFile,
  onReplaceFile,
  suppressContextMenu = false,
  selectionRef,
}: {
  projectId: string;
  target: DiffTarget;
  /**
   * 보고 있는 파일을 형제 파일로 **갈아 끼운다**(탭 수 불변) — 오디오 곡 전환 전용. 곡마다 탭이
   * 쌓이면 플레이리스트가 탭 바를 채운다. 안 주면 onOpenFile 경로(문서 창은 거기서 이미 제자리 교체다).
   */
  onReplaceFile?: (target: DiffTarget) => void;
  /**
   * 뷰어 안에서 **다른 파일을 열 때** 쓸 함수("편집" 버튼·정의 이동). 안 주면 전역 selectDiff —
   * 그건 뷰어 탭을 업서트하고 모아보기를 닫으므로, 모달 안 뷰어(Git 모달)는 자기 로컬 선택을
   * 넘겨 전역을 건드리지 않는다(태스크 55 §3.1). 신원이 매 렌더 바뀌지 않게 useCallback으로 넘길 것
   * — 정의 이동 opener가 모듈 컨텍스트로 들고 있다.
   */
  onOpenFile?: (target: DiffTarget, repoId: string) => void;
  /**
   * Monaco 자체 우클릭 메뉴를 끈다 — **대체 메뉴가 있는 호출부만** 켠다(뷰어 탭의 pane 메뉴).
   * Git 모달·문서 창은 대체가 없으므로 넘기지 않는다(끄면 "선택 영역 번역"이 사라진다).
   */
  suppressContextMenu?: boolean;
  /** 끈 자리를 메울 메뉴가 선택 텍스트를 읽는 통로. 마운트된 에디터의 선택을 준다. */
  selectionRef?: SelectionRef;
}) {
  const msg = useMessages();
  const { data: diff, isLoading, error, isPlaceholderData } = useDiff(projectId, target);
  const { data: settings } = useSettings();
  const monacoTheme = ensureMonacoTheme(settings?.theme);
  const collapseUnchanged = useUi((s) => s.diffCollapseUnchanged);
  const toggleDiffCollapse = useUi((s) => s.toggleDiffCollapse);
  const wordWrap = useUi((s) => s.viewerWordWrap);
  const wrapMode: "on" | "off" = wordWrap ? "on" : "off";
  const toggleWordWrap = useUi((s) => s.toggleViewerWordWrap);
  const selectDiff = useUi((s) => s.selectDiff);
  const pushToast = useUi((s) => s.pushToast);

  /** 뷰어 안에서 형제 파일로 갈아타는 통로 — "편집" 버튼·정의 이동과 **같은 opener**를 쓴다.
   *  덕분에 패널 안에서 열면 그 패널에, 모달 안에서 열면 그 모달에 뜬다(전역 유출 없음). */
  const openPath = useCallback(
    (p: string) => (onOpenFile ?? selectDiff)({ mode: "file", path: p }, projectId),
    [onOpenFile, selectDiff, projectId],
  );
  const replacePath = useCallback(
    (p: string) => (onReplaceFile ? onReplaceFile({ mode: "file", path: p }) : openPath(p)),
    [onReplaceFile, openPath],
  );

  const options = useMemo(
    () => ({
      ...DIFF_OPTIONS,
      contextmenu: !suppressContextMenu,
      fontSize: settings?.diffFontSize ?? 13,
      hideUnchangedRegions: { enabled: collapseUnchanged },
      wordWrap: wrapMode,
    }),
    [settings?.diffFontSize, collapseUnchanged, suppressContextMenu, wrapMode],
  );
  const isFileView = target.mode === "file";
  // 이미지 파일은 모드와 무관하게 워크트리 파일을 이미지로 렌더(텍스트 diff 대신).
  const isImageView = isImage(target.path);
  // 동영상·오디오도 같은 원칙 — 워크트리 파일을 재생한다(git이 바이너리로 보는 대상이라 diff 무의미).
  const isMediaView = isPlayable(target.path);
  // Office 문서(docx/xlsx/pptx…) — 웹뷰가 못 그리는 바이너리라 OS 기본 앱으로 넘긴다.
  const isOfficeView = isOffice(target.path);
  // 커밋 보기는 그 커밋의 판을 꺼내 그린다(뷰어 안 [이 커밋 | 이전] 으로 부모 판).
  const officeRev = target.mode === "commit" ? target.sha : undefined;
  // PDF — 모드와 무관하게 워크트리 파일을 내장 pdf.js 뷰어로 렌더(보기 전용, M1).
  const isPdfView = isPdf(target.path);
  // 자기 뷰어로 여는 파일(이미지·미디어·Office·PDF)은 useDiff 가 꺼져 있어 diff 가 **직전 파일의
  // placeholder** 다 — 그 값으로 이 파일을 판정하면 안 된다(아래 lossy·nonUtf8·예열 공용 가드).
  const ownViewer = opensInOwnViewer(target.path);
  const isMarkdown =
    isFileView && !isImageView && !isMediaView && languageOf(target.path) === "markdown";
  // HTML 은 [바로보기]로 브라우저처럼 렌더해 본다(HtmlLiveView) — 원본 편집기는 숨겨 둘 뿐 그대로 둔다.
  const isHtml = isFileView && !ownViewer && /\.(html?|xhtml)$/i.test(target.path);
  // 인코딩을 확정하지 못했다(어떤 인코딩으로도 깨끗이 못 읽음) — 저장하면 읽으면서 잃은
  // 바이트가 그대로 디스크에 박히므로 **읽기 전용**으로 연다(설계 B.3). placeholder(직전 파일
  // 데이터)로는 판정하지 않는다 — 파일 전환 순간에 엉뚱한 파일이 잠긴다.
  const lossy = !!diff?.lossy && !isPlaceholderData && !ownViewer;
  // 비-UTF8 파일은 LSP 를 끈다(B-K8). LSP 프로토콜은 UTF-8 오프셋 전제라 위치가 어긋나고,
  // 이름 바꾸기 같은 **되돌리기 어려운** 오작동으로 이어진다.
  const nonUtf8 =
    !!diff && !isPlaceholderData && !ownViewer && diff.encoding !== "UTF-8";
  // 파일뷰만 직접 편집한다. diff뷰(worktree/index)는 "편집" 버튼으로 파일뷰 전환.
  // 이미지·미디어는 편집 불가.
  const editable =
    isFileView && !isImageView && !isMediaView && !isOfficeView && !isPdfView && !lossy;
  const fileOptions = useMemo(
    () => ({
      ...FILE_OPTIONS,
      contextmenu: !suppressContextMenu,
      readOnly: !editable,
      fontSize: settings?.diffFontSize ?? 13,
      wordWrap: wrapMode,
    }),
    [settings?.diffFontSize, editable, suppressContextMenu, wrapMode],
  );

  const path = target.path;
  // 포맷 지원 언어(ruff/biome) — 파일뷰에서만. 포맷 버튼·저장 시 포맷 게이트.
  const canFormat =
    editable &&
    ["py", "pyi", "ts", "tsx", "js", "jsx", "mjs", "cjs", "json", "jsonc", "css"].includes(
      path.split(".").pop() ?? "",
    );
  // LSP 옵트인 — 이 프로젝트가 활성 목록에 있고 지원 언어일 때만 서버 기동(태스크 17 §3.4).
  const lspOn =
    editable &&
    !nonUtf8 && // B-K8 — 비-UTF8 파일에서는 LSP 를 아예 켜지 않는다
    (settings?.lspEnabledProjects ?? []).includes(projectId) &&
    extToLang(path.split(".").pop() ?? "") != null;
  // projectId 포함 — 프로젝트가 달라도 상대경로가 같으면(예: 둘 다 src/App.tsx) 키가 겹쳐
  // 리마운트가 안 되고 이전 프로젝트의 내용·편집 상태가 그대로 남는 사고를 막는다.
  const editorKey =
    target.mode === "commit"
      ? `${projectId}:commit:${target.sha}:${path}`
      : `${projectId}:${target.mode}:${path}`;

  // go-to-def로 줄 지정해 열린 경우 그 줄로 스크롤(파일뷰만). editorKey엔 line을 안 넣어
  // 같은 파일 내 줄 이동은 재마운트 없이 effect로 처리한다.
  const targetLine = target.mode === "file" ? target.line : undefined;
  const targetColumn = target.mode === "file" ? target.column : undefined;
  const targetLineRef = useRef<number | undefined>(undefined);
  targetLineRef.current = targetLine;
  const targetColRef = useRef<number | undefined>(undefined);
  targetColRef.current = targetColumn;

  // 점프 도착 표시 — 줄로 스크롤하고 커서를 심볼 위에 놓는다(단어 전체 선택 + 포커스).
  // 열 정보가 없거나 단어가 아니면 커서만 그 위치로.
  const revealTarget = useCallback((editor: Parameters<OnMount>[0]) => {
    const ln = targetLineRef.current;
    if (!ln || ln <= 0) return;
    const col = targetColRef.current ?? 1;
    editor.revealPositionInCenter({ lineNumber: ln, column: col });
    const word = editor.getModel()?.getWordAtPosition({ lineNumber: ln, column: col });
    if (word) {
      editor.setSelection(new monaco.Range(ln, word.startColumn, ln, word.endColumn));
    } else {
      editor.setPosition({ lineNumber: ln, column: col });
    }
    editor.focus();
  }, []);

  // Go-to-Definition + 파이썬 아웃라인 provider 1회 등록 + 현재 파일 컨텍스트 갱신.
  useEffect(() => {
    registerGotoDefinition();
    registerPythonOutline();
    registerFindReferences();
    registerFormatProviders();
    registerLspProviders();
  }, []);

  // mod+Shift+O 구조 팝업 비포커스 폴백 — 뷰어는 보이지만 에디터에 포커스가 없을 때(파일트리
  // 클릭 직후 등) 구조 팝업을 연다. 에디터 포커스 중엔 Monaco 내장 바인딩이 처리하므로 통과.
  // (monaco를 KeyboardShortcuts에 import하면 콜드스타트 번들이 무거워지므로 여기에 둔다.)
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (!isMod(e) || !e.shiftKey || e.altKey || e.key.toLowerCase() !== "o") return;
      const ed = editorRef.current;
      if (!ed || ed.hasTextFocus()) return; // 포커스 중이면 내장 바인딩에 맡김
      e.preventDefault();
      ed.focus();
      void ed.getAction("editor.action.quickOutline")?.run();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);
  // 두 컨텍스트는 모듈 전역이라 뷰어가 둘 이상 떠 있으면(Git 모달이 메인 뷰어 위에 뜬다) 나중에
  // 마운트한 쪽이 이긴다 — 언마운트에서 직전 값을 되돌리지 않으면 모달을 닫은 뒤에도 정의 검색·
  // 포맷이 **모달의 프로젝트**를 가리킨 채 남는다.
  useEffect(() => {
    const prevDef = getDefContext();
    const prevFmt = getFormatContext();
    setDefContext(projectId, path.split(".").pop() ?? "", onOpenFile);
    setFormatContext(projectId, path);
    return () => {
      restoreDefContext(prevDef);
      restoreFormatContext(prevFmt);
    };
  }, [projectId, path, onOpenFile]);
  // 파일 내용이 로드되면 import 심볼 정의를 백그라운드로 예열 — Ctrl+호버 첫 반응 가속.
  // setDefContext 효과 뒤에 선언돼 컨텍스트가 잡힌 상태에서 돈다. 캐시가 중복을 걸러낸다.
  const warmedKeyRef = useRef("");
  // 자기 뷰어로 여는 파일(이미지·미디어·Office·PDF)은 useDiff 가 꺼져 있어 diff 가 **직전 파일의 placeholder**
  // (keepPreviousData)다 — 그 import 로 이 파일 확장자(pdf 등, pathspec 없는 레포 전체 git grep)를 데우지 않는다.
  // (ownViewer 는 위에서 정의 — lossy/nonUtf8 판정도 같은 가드를 쓴다.)
  // **placeholder 로는 데우지 않는다**(텍스트→텍스트 전환도 같은 함정이다). 새 파일의 쿼리가 아직
  // pending 인 첫 렌더에서 diff 는 직전 파일 내용이다. 그대로 돌면 warmedKeyRef 에 **새 키**를 찍어
  // 버려서, 진짜 내용이 도착한 렌더는 키가 같다는 이유로 건너뛴다 → 새 파일 import 는 첫 방문에
  // 영영 예열되지 않고, 직전 파일 심볼만 새 확장자 키(:ext 포함)로 헛조회된다.
  useEffect(() => {
    const content = diff?.newContent;
    if (!content || ownViewer || isPlaceholderData || warmedKeyRef.current === editorKey) return;
    warmedKeyRef.current = editorKey;
    warmDefinitionCache(content);
  }, [diff, editorKey, ownViewer, isPlaceholderData]);

  // ── 편집/저장 상태 ──
  const writeFile = useWriteFile(projectId);
  const reopenWithEncoding = useReopenWithEncoding();
  // 저장 때 **그대로 되돌려 줄** 인코딩(왕복 — B-K3). placeholder(직전 파일 데이터)로는
  // 판정하지 않는다 — 값이 없으면 UTF-8 로 쓰는 기존 동작이다.
  const encoding = diff && !isPlaceholderData ? diff.encoding : undefined;
  const bom = diff && !isPlaceholderData ? diff.bom : undefined;
  const [dirty, setDirty] = useState(false);
  const editorRef = useRef<Parameters<OnMount>[0] | null>(null);
  const baselineRef = useRef<string>(""); // 로드(또는 저장) 시 내용 — 변경 판정 기준
  const saveRef = useRef<() => void>(() => {});
  // 미저장 편집 초안 저장기. onFileMount는 1회 등록 useCallback이라 stale 클로저이므로,
  // 이 파일의 lintRef/lspChangeRef와 같은 "매 렌더 갱신 ref" 패턴으로 최신 editorKey를 본다.
  const [recoveredDraft, setRecoveredDraft] = useState(false);
  const editorKeyRef = useRef(editorKey);
  editorKeyRef.current = editorKey;
  const draftTimerRef = useRef<number | undefined>(undefined);
  const draftSaveRef = useRef<() => void>(() => {});
  draftSaveRef.current = () => {
    const ed = editorRef.current;
    if (!editable || !ed) return;
    // 키·내용·기준을 **예약 시점에** 캡처한다. 타이머가 도는 300ms 사이에 파일이 바뀌면
    // editorRef.current는 이미 새 파일의 에디터라, 발화 시점에 읽으면 새 파일 내용을
    // 옛 파일 키로 쓰게 된다.
    const key = editorKeyRef.current;
    const value = ed.getValue();
    const baseline = baselineRef.current;
    window.clearTimeout(draftTimerRef.current);
    draftTimerRef.current = window.setTimeout(
      () => saveFileDraft(key, value, baseline),
      300,
    );
  };
  // 린트 재실행 — 매 렌더 갱신(saveRef 미러)이라 projectId/path가 항상 최신. 파일뷰만.
  const lintTimerRef = useRef<number | undefined>(undefined);
  const lintRef = useRef<(debounce?: boolean) => void>(() => {});
  lintRef.current = (debounce = false) => {
    const model = editorRef.current?.getModel();
    if (!isFileView || !model) return;
    window.clearTimeout(lintTimerRef.current);
    // 버퍼 내용을 넘긴다 — ruff는 저장 전 편집 중 코드를 실시간 린트(구문 오류 즉시 밑줄).
    const go = () => void refreshLintMarkers(model, projectId, path, model.getValue());
    if (debounce) lintTimerRef.current = window.setTimeout(go, 500);
    else go();
  };
  // LSP 문서 동기화 — 현재 바인딩된 모델 추적(파일 전환 시 didClose 대상) + didChange 디바운스.
  // onFileMount는 stale 클로저라 lintRef처럼 매 렌더 갱신 ref로 최신 lspOn/projectId/path를 본다.
  const lspModelRef = useRef<Parameters<typeof lspOpenDoc>[3] | null>(null);
  const lspChangeTimerRef = useRef<number | undefined>(undefined);
  const lspOpenRef = useRef<() => void>(() => {});
  lspOpenRef.current = () => {
    const model = editorRef.current?.getModel();
    if (!model) return;
    // 파일 전환: 이전 바인딩 닫기(didClose + 마커 정리).
    if (lspModelRef.current && lspModelRef.current !== model) {
      lspCloseDoc(lspModelRef.current);
      lspModelRef.current = null;
    }
    if (lspOn) {
      lspModelRef.current = model;
      void lspOpenDoc(projectId, path.split(".").pop() ?? "", path, model);
    }
  };
  const lspChangeRef = useRef<() => void>(() => {});
  lspChangeRef.current = () => {
    if (!lspOn) return;
    const model = editorRef.current?.getModel();
    if (!model) return;
    window.clearTimeout(lspChangeTimerRef.current);
    lspChangeTimerRef.current = window.setTimeout(() => lspChangeDoc(model), 250);
  };
  // 마운트 시점의 diff 는 직전 파일의 placeholder 일 수 있어 nonUtf8 판정이 뒤늦게 확정된다 —
  // 진짜 데이터가 온 뒤 여기서 바로잡는다(B-K8). 이게 없으면 CP949 파일이 UTF-8 파일에 이어
  // 열렸을 때 LSP 가 그대로 붙어 있고, 반대로 UTF-8 파일이 영영 LSP 없이 열린다.
  useEffect(() => {
    if (!isFileView) return;
    if (nonUtf8) {
      if (lspModelRef.current) {
        lspCloseDoc(lspModelRef.current);
        lspModelRef.current = null;
      }
    } else if (lspOn && !lspModelRef.current) {
      lspOpenRef.current();
    }
  }, [nonUtf8, lspOn, isFileView, editorKey]);

  // 저장 성공 뒤 뒤처리(기준 갱신·초안 폐기·린트·LSP didSave) — 원래 인코딩 저장과
  // "UTF-8 로 저장" 폴백(확인창)이 같은 것을 해야 하므로 한 곳에 둔다.
  //
  // `key` 는 **저장을 시작한 시점의** 파일이다. 확인창은 사용자가 누를 때까지 떠 있으므로
  // 그 사이 다른 파일로 갈아탈 수 있는데, 그때 현재 에디터의 기준(baseline)을 남의 내용으로
  // 덮으면 그 파일이 통째로 "변경 없음"이 되거나 방금 편집이 사라진다.
  const afterSave = (content: string, key: string) => {
    pushToast("success", msg.git.diff.saved);
    clearFileDraft(key); // 디스크에 반영됐으니 그 파일의 초안은 역할이 끝났다
    if (editorKeyRef.current !== key) return; // 다른 파일로 옮겨 갔다 — 에디터 상태는 그쪽 것
    baselineRef.current = content;
    setDirty(false);
    window.clearTimeout(draftTimerRef.current); // 대기 중 디바운스도 함께 취소
    setRecoveredDraft(false);
    lintRef.current(true); // 저장 후 린트 재실행(500ms 디바운스)
    const savedModel = editorRef.current?.getModel();
    if (savedModel) lspSaveDoc(savedModel); // LSP didSave(바인딩 안 됐으면 no-op)
  };

  // 저장 — 에디터 현재 내용을 디스크에 쓴다. addCommand 클로저가 최신 값을 보도록 ref로.
  saveRef.current = () => {
    const ed = editorRef.current;
    if (!editable || !ed || writeFile.isPending) return;
    void (async () => {
      // 저장 시 자동 포맷(옵트인) — 포맷 실패(미설치·구문 오류)여도 저장은 진행.
      if (settings?.formatOnSave && canFormat) {
        try {
          await ed.getAction("editor.action.formatDocument")?.run();
        } catch {
          /* 포맷 실패는 무시 — 저장을 인질로 잡지 않는다 */
        }
      }
      const content = ed.getValue();
      if (content === baselineRef.current) return; // 변경 없음
      const key = editorKeyRef.current;
      try {
        // **연 인코딩 그대로 되돌려 쓴다**(B-K3). 이 두 값을 빼먹으면 CP949 파일이 저장
        // 한 번에 UTF-8 로 통째 변환된다 — 동의 없는 파일 변경이고 git diff 가 전체로 뜬다.
        await writeFile.mutateAsync({ path, content, encoding, bom });
        afterSave(content, key);
      } catch (e) {
        // 표현 불가 문자(B-K4) — **파일은 손대지 않은 상태**다. 조용히 `?` 로 뭉개지 않고 묻는다.
        if (!isIpcError(e) || e.code !== "UNMAPPABLE") return; // 그 외는 useWriteFile 이 토스트
        useUi.getState().askConfirm({
          title: msg.git.diff.cannotSaveInEncoding(encodingLabel(encoding ?? "UTF-8")),
          message: msg.git.diff.unmappableMessage,
          detail: errorMessage(e),
          confirmLabel: msg.git.diff.saveAsUtf8,
          onConfirm: () =>
            void (async () => {
              try {
                await writeFile.mutateAsync({ path, content, encoding: "UTF-8", bom: false });
                afterSave(content, key);
                // 파일이 실제로 UTF-8 이 됐으니 수동 인코딩 선택(있었다면)도 풀어 자동 탐지로
                // 돌린다 — 안 그러면 다음 조회가 UTF-8 파일을 옛 인코딩으로 읽는다.
                reopenWithEncoding(projectId, target, null);
              } catch {
                /* useWriteFile onError가 토스트 처리 */
              }
            })(),
        });
      }
    })();
  };

  // 초안 버리기 — 디스크 내용으로 되돌리고 저장된 초안을 지운다.
  const discardDraft = useCallback(() => {
    window.clearTimeout(draftTimerRef.current);
    clearFileDraft(editorKeyRef.current);
    editorRef.current?.setValue(baselineRef.current);
    setDirty(false);
    setRecoveredDraft(false);
  }, []);

  // 파일 전환 시 dirty 해제(새 에디터 mount가 baseline을 다시 잡는다).
  // 복구 배너도 같이 내린다 — 새 파일의 onFileMount가 초안이 있을 때만 다시 올린다
  // (Monaco 로딩이 비동기라 이 효과보다 onMount가 항상 뒤에 돈다).
  useEffect(() => {
    setDirty(false);
    setRecoveredDraft(false);
  }, [editorKey]);

  // 화면 내용을 실제 데이터와 동기화 — useDiff는 keepPreviousData라 파일 전환 직후엔
  // "이전 파일" 내용이 placeholder로 들어오고, <Editor defaultValue>는 마운트 후 값 변경을
  // 무시하므로 그대로 두면 이전 파일이 새 탭 이름 아래 영구 표시된다(내용·경로 불일치 버그).
  // 진짜 내용이 도착하면 여기서 교체한다. 디스크 변경(watcher invalidate) 반영도 겸한다.
  // 사용자가 편집 중(dirty)이면 입력을 보존하기 위해 덮어쓰지 않는다.
  // dirty는 ref로만 읽는다 — 의존성에 넣으면 저장 직후(dirty→false, 쿼리는 아직 이전 내용)
  // 효과가 돌아 방금 저장한 화면을 구 데이터로 되돌린다. 쿼리 데이터가 바뀔 때만 동기화.
  const dirtyRef = useRef(dirty);
  dirtyRef.current = dirty;
  useEffect(() => {
    const ed = editorRef.current;
    const content = diff?.newContent;
    if (!isFileView || !ed || content == null || dirtyRef.current) return;
    if (ed.getValue() === content) return;
    baselineRef.current = content; // setValue의 change 리스너가 새 기준으로 dirty를 계산하게 선행
    ed.setValue(content);
    setDirty(false);
    revealTarget(ed); // 교체로 스크롤/선택이 초기화되므로 점프 대상 재표시
    lintRef.current(); // 외부 디스크 변경 반영 시 구 마커 위치가 무효 → 재계산
  }, [diff, isFileView, revealTarget]);

  // onFileMount 는 1회 등록 useCallback(=stale 클로저)이라 editable 을 ref 로 본다.
  // 인코딩 탐지 실패 파일(lossy)은 editable=false 이므로 마운트에서 잠가야 한다.
  const editableRef = useRef(editable);
  editableRef.current = editable;
  const onFileMount: OnMount = useCallback((editor) => {
    editorRef.current = editor;
    if (selectionRef) selectionRef.current = () => selectedText(editor);
    // options.readOnly가 마운트 시 안 먹는 경우가 있어 에디터 API로 명시 적용한다.
    editor.updateOptions({ readOnly: !editableRef.current });
    baselineRef.current = editor.getValue();
    // 미저장 초안 복구 — 지난번 편집이 남아 있고 디스크 내용과 다르면 그 내용으로 되살린다.
    // 변경 리스너를 걸기 **전에** setValue 해야 복구 자체가 초안 저장을 다시 트리거하지 않는다.
    const draft = loadFileDraft(editorKeyRef.current);
    let recovered = false;
    if (draft !== null && draft !== baselineRef.current) {
      editor.setValue(draft);
      recovered = true;
    }
    setDirty(recovered);
    setRecoveredDraft(recovered);
    editor.onDidChangeModelContent(() => {
      setDirty(editor.getValue() !== baselineRef.current);
      draftSaveRef.current(); // 미저장 편집 초안(300ms 디바운스)
      // on-type 린트: 파이썬만(ruff는 stdin 버퍼 린트 지원 → 저장 전 실시간 밑줄).
      // biome는 stdin JSON이 안 돼서 저장 시에만 재계산(디스크). 디바운스로 타자 중 폭주 방지.
      if (editor.getModel()?.getLanguageId() === "python") lintRef.current(true);
      lspChangeRef.current(); // LSP didChange(full sync, 250ms 디바운스)
    });
    // Ctrl+S / Cmd+S 저장 (Monaco 내부에서 가로채 브라우저 저장 다이얼로그 방지).
    // **addCommand 를 쓰지 마라** — 반환이 커맨드 id 문자열뿐이라 해제할 길이 없는데
    // (standaloneCodeEditor.js: 내부 IDisposable 을 버린다) 등록은 **모듈 전역** CommandsRegistry·
    // StandaloneKeybindingService._dynamicKeybindings 에 쌓인다. 핸들러가 saveRef→editorRef 를 통해
    // 에디터를 붙잡아, 패널을 접어도 dispose 된 에디터와 분리된 DOM 서브트리가 힙에 남았다.
    // addAction 은 IDisposable 을 돌려주고 when 이 그 에디터로 한정돼(editorId) 다른 Monaco 에서
    // 누른 Ctrl+S 가 남의 에디터를 저장하는 경로도 같이 막힌다.
    // 1회 등록 콜백이라 msg 클로저는 낡는다 — 마운트 시점 언어로 라벨을 만든다.
    const labels = currentMessages().git;
    const regs = [
      editor.addAction({
        id: "gp.save",
        label: labels.diff.saveAction,
        keybindings: [monaco.KeyMod.CtrlCmd | monaco.KeyCode.KeyS],
        run: () => saveRef.current(),
      }),
      addWordWrapAction(editor),
    ];
    // 우클릭 → "선택 영역 번역"(태스크 61). Monaco 컨텍스트 메뉴는 네이티브 DOM이라 항목 클릭
    // 시점엔 마우스 좌표가 없다 — 메뉴를 연 그 이벤트에서 미리 잡아 카드 위치로 쓴다.
    let ctxPos = { x: 0, y: 0 };
    editor.onContextMenu((e) => {
      ctxPos = { x: e.event.posx, y: e.event.posy };
    });
    // precondition이 선택 없을 때 항목을 **비활성**으로 보인다(Monaco 관례 — 앱 메뉴와 다르다).
    regs.push(editor.addAction({
      id: "gp.translate",
      label: labels.paneMenu.translateSelection,
      contextMenuGroupId: "9_cutcopypaste",
      contextMenuOrder: 9,
      precondition: "editorHasSelection",
      run: (ed) => {
        const text = selectedText(ed);
        if (text) useUi.getState().openTranslate(translateRequest(text, ctxPos.x, ctxPos.y));
      },
    }));
    // 에디터 자신이 죽을 때 거둔다 — 파일 전환(<Editor key={editorKey}> 리마운트)과 뷰어 언마운트
    // 두 경로를 한 줄로 덮고, React 의 mount/unmount 순서 가정이 필요 없다.
    editor.onDidDispose(() => {
      for (const d of regs) d.dispose();
      regs.length = 0;
      if (editorRef.current === editor) editorRef.current = null; // dispose 된 에디터를 붙잡지 않는다
    });
    // go-to-def로 줄 지정해 열렸으면 해당 심볼로 스크롤 + 선택(마운트 시점 1회).
    revealTarget(editor);
    lintRef.current(); // 열람 시 1회 린트
    lspOpenRef.current(); // LSP didOpen(옵트인 + 지원 언어일 때만 서버 기동)
  }, [revealTarget, selectionRef]);

  // 파일뷰 언마운트 시 마커 정리(모델 dispose가 원 방어 — 이중 방어 + 대기 중 디바운스 취소).
  useEffect(() => {
    return () => {
      // draftTimerRef는 **일부러 취소하지 않는다.** 그 콜백은 예약 시점에 캡처한 값만 쓰고
      // localStorage만 건드리므로 언마운트 뒤 발화해도 안전하며, 여기서 취소하면 마지막
      // 300ms 분량의 편집이 사라진다 — 초안이 막으려는 바로 그 상황이다.
      window.clearTimeout(lintTimerRef.current);
      window.clearTimeout(lspChangeTimerRef.current);
      if (selectionRef) selectionRef.current = null; // dispose된 에디터를 가리킨 채 남기지 않는다
      if (lspModelRef.current) lspCloseDoc(lspModelRef.current); // LSP didClose(전체 언마운트)
      const model = editorRef.current?.getModel();
      if (model) clearLintMarkers(model);
    };
  }, []);

  // 같은 파일 내에서 위치만 바뀌면(에디터 미재마운트) 그 심볼로 이동.
  useEffect(() => {
    if (targetLine && targetLine > 0 && editorRef.current)
      revealTarget(editorRef.current);
  }, [targetLine, targetColumn, editorKey, revealTarget]);

  // Monaco 테마는 전역 — 열려 있는 에디터도 즉시 바뀌도록 명시적으로 적용한다.
  useEffect(() => {
    monaco.editor.setTheme(monacoTheme);
  }, [monacoTheme]);

  // onMount 콜백(1회 등록)에서 최신 토글 값을 참조하기 위한 ref
  const collapseRef = useRef(collapseUnchanged);
  collapseRef.current = collapseUnchanged;

  // .md 파일은 기본 미리보기(렌더). 파일이 바뀌면 다시 미리보기로 돌아간다.
  const [mdRaw, setMdRaw] = useState(false);
  useEffect(() => setMdRaw(false), [editorKey]);
  const [htmlLiveToggled, setHtmlLiveToggled] = useState(false);
  useEffect(() => setHtmlLiveToggled(false), [editorKey]);
  // 1.5MB 를 넘는 HTML 은 원본 편집기를 못 띄우지만 바로보기는 프리뷰 서버가 파일을 직접 내주므로 크기와 무관하다
  // (이미지를 본문에 품은 4MB 짜리 index.html 이 "너무 큽니다"로 막혔다 — 2026-12-28). 바꿀 원본이 없으니 토글도 없다.
  const htmlLiveOnly = isHtml && !!diff?.tooLarge && !isPlaceholderData;
  const htmlLive = htmlLiveToggled || htmlLiveOnly;
  const largeHtmlStamp = useLargeFileStamp(projectId, path, htmlLiveOnly);

  // 파일 전환 시 "펼쳐진 채 잠깐 보였다가 접히는" 깜빡임을 없앤다:
  // 대상이 바뀌면 에디터를 숨기고(opacity-0), 접기가 적용된 뒤 다시 보여준다.
  const [pendingCollapse, setPendingCollapse] = useState(false);
  useEffect(() => {
    setPendingCollapse(true);
    // 안전 폴백 — onDidUpdateDiff가 오지 않는 경우에도 일정 시간 뒤 노출
    const t = window.setTimeout(() => setPendingCollapse(false), 500);
    return () => window.clearTimeout(t);
  }, [editorKey]);

  // Monaco 버그 우회: 모델만 교체되는 파일 전환에서는 hideUnchangedRegions 접기가
  // 재계산되지 않아 전체가 펼쳐진 채 나온다(옵션 값이 그대로라 변화 없음으로 간주).
  // 같은 값 재설정은 no-op이므로, diff 계산 완료(onDidUpdateDiff) 시점에 반대값으로
  // 한 번 뒤집었다 되돌려 강제로 재계산시킨다(동기 호출이라 그 자체로 깜빡임 없음).
  // 접기가 적용된 직후 에디터를 다시 노출해 펼쳐진 중간 프레임이 보이지 않게 한다.
  const handleMount: DiffOnMount = useCallback((editor) => {
    // diff는 좌우 두 에디터다 — 선택이 있는 쪽을 준다(수정본 우선).
    if (selectionRef)
      selectionRef.current = () =>
        selectedText(editor.getModifiedEditor()) || selectedText(editor.getOriginalEditor());
    const wrapActions = [editor.getOriginalEditor(), editor.getModifiedEditor()].map(addWordWrapAction);
    editor.onDidDispose(() => wrapActions.forEach((d) => d.dispose()));
    editor.onDidUpdateDiff(() => {
      const want = collapseRef.current;
      editor.updateOptions({ hideUnchangedRegions: { enabled: !want } });
      editor.updateOptions({ hideUnchangedRegions: { enabled: want } });
      requestAnimationFrame(() => setPendingCollapse(false));
    });
  }, [selectionRef]);

  // ownViewer 면 diff 는 직전 파일의 placeholder 라 그 추가됨·삭제됨을 이 헤더에 붙이면 안 된다(warm 과 같은 이유).
  const stateBadge =
    !isFileView && diff && !ownViewer
      ? diff.oldContent === null && diff.newContent !== null
        ? { text: msg.git.diff.stateAdded, className: "text-add" }
        : diff.newContent === null && diff.oldContent !== null
          ? { text: msg.git.diff.stateDeleted, className: "text-del" }
          : null
      : null;

  // diff뷰에서 워킹 파일을 편집 가능한 파일뷰로 여는 버튼 표시 여부.
  const canEditFromDiff =
    !isImageView &&
    !isMediaView &&
    !isOfficeView &&
    !isPdfView &&
    (target.mode === "worktree" || target.mode === "index");

  return (
    <div className="flex h-full min-w-0 flex-col bg-base">
      <div className="flex h-9 shrink-0 items-center gap-2 border-b border-edge px-3">
        <span className="truncate font-mono text-xs text-fg-muted">{path}</span>
        {stateBadge && (
          <span className={`shrink-0 text-xs ${stateBadge.className}`}>
            {stateBadge.text}
          </span>
        )}
        <div className="flex-1" />
        {canFormat && (
          <button
            onClick={() => void editorRef.current?.getAction("editor.action.formatDocument")?.run()}
            title={msg.git.diff.formatTitle}
            className="flex shrink-0 items-center gap-1 rounded px-2 py-0.5 text-xs text-fg-dim hover:bg-raised hover:text-fg"
          >
            <Wand2 size={13} />
            {msg.git.diff.format}
          </button>
        )}
        {editable && (
          <button
            onClick={() => saveRef.current()}
            disabled={!dirty || writeFile.isPending}
            title={msg.git.diff.saveTitle}
            className={`flex shrink-0 items-center gap-1 rounded px-2 py-0.5 text-xs ${
              dirty
                ? "bg-accent/20 text-accent hover:bg-accent/30"
                : "text-fg-dim"
            } disabled:opacity-50`}
          >
            <Save size={13} />
            {writeFile.isPending
              ? msg.git.diff.saving
              : dirty
                ? msg.git.diff.saveDirty
                : msg.git.diff.saved}
          </button>
        )}
        {canEditFromDiff && (
          <button
            onClick={() => (onOpenFile ?? selectDiff)({ mode: "file", path }, projectId)}
            title={msg.git.diff.editTitle}
            className="flex shrink-0 items-center gap-1 rounded px-2 py-0.5 text-xs text-fg-dim hover:bg-raised hover:text-fg"
          >
            <Pencil size={13} />
            {msg.git.diff.edit}
          </button>
        )}
        {isMarkdown && (
          <button
            onClick={() => setMdRaw((v) => !v)}
            title={
              mdRaw ? msg.git.diff.markdownPreviewTitle : msg.git.diff.markdownSourceTitle
            }
            className="shrink-0 rounded p-1 text-fg-dim hover:bg-raised hover:text-fg"
          >
            {mdRaw ? <Eye size={14} /> : <Code2 size={14} />}
          </button>
        )}
        {isHtml && !htmlLiveOnly && (
          <button
            onClick={() => setHtmlLiveToggled((v) => !v)}
            title={htmlLive ? msg.git.diff.htmlSourceTitle : msg.git.diff.htmlLiveTitle}
            className={`flex shrink-0 items-center gap-1 rounded px-2 py-0.5 text-xs hover:bg-raised ${
              htmlLive ? "bg-raised text-accent" : "text-fg-dim hover:text-fg"
            }`}
          >
            {htmlLive ? <Code2 size={13} /> : <Eye size={13} />}
            {htmlLive ? msg.git.diff.htmlSource : msg.git.diff.htmlLive}
          </button>
        )}
        {!isFileView && !isImageView && !isMediaView && !isOfficeView && !isPdfView && (
          <button
            onClick={toggleDiffCollapse}
            title={
              collapseUnchanged
                ? msg.git.diff.expandAllTitle
                : msg.git.diff.collapseUnchangedTitle
            }
            className="shrink-0 rounded p-1 text-fg-dim hover:bg-raised hover:text-fg"
          >
            {collapseUnchanged ? (
              <UnfoldVertical size={14} />
            ) : (
              <FoldVertical size={14} />
            )}
          </button>
        )}
        {/* Monaco로 글자를 보는 화면에서만 — 이미지·미디어·Office·PDF·마크다운 미리보기엔 의미가 없다. */}
        {!isImageView && !isMediaView && !isOfficeView && !isPdfView && !(isMarkdown && !mdRaw) && !htmlLive && (
          <button
            onClick={toggleWordWrap}
            title={wordWrap ? msg.git.diff.wordWrapOffTitle : msg.git.diff.wordWrapOnTitle}
            className={`shrink-0 rounded p-1 hover:bg-raised ${
              wordWrap ? "bg-raised text-accent" : "text-fg-dim hover:text-fg"
            }`}
          >
            <WrapText size={14} />
          </button>
        )}
        <span className="shrink-0 text-[11px] text-fg-dim">
          {modeLabel(target, msg)}
        </span>
      </div>

      {lossy && (
        <div className="flex h-7 shrink-0 items-center gap-2 border-b border-edge bg-panel px-3 text-[11px]">
          <FileWarning size={12} className="shrink-0 text-warn" />
          <span className="flex-1 truncate text-fg-muted">
            {msg.git.diff.lossyBanner}
          </span>
        </div>
      )}

      {recoveredDraft && (
        <div className="flex h-7 shrink-0 items-center gap-2 border-b border-edge bg-panel px-3 text-[11px]">
          <FileWarning size={12} className="shrink-0 text-warn" />
          <span className="flex-1 truncate text-fg-muted">
            {msg.git.diff.draftRecovered}
          </span>
          <button
            type="button"
            onClick={discardDraft}
            className="shrink-0 rounded px-1.5 py-0.5 text-fg-dim hover:bg-raised hover:text-fg"
          >
            {msg.git.diff.discardDraft}
          </button>
        </div>
      )}

      <div className="min-h-0 flex-1">
        {isImageView ? (
          <ImageView projectId={projectId} path={path} />
        ) : isMediaView ? (
          <MediaView
            projectId={projectId}
            path={path}
            onOpenPath={openPath}
            onReplacePath={replacePath}
          />
        ) : isPdfView ? (
          // isLoading보다 앞이어야 한다 — keepPreviousData가 이전 파일 diff를 잔상으로 남긴다.
          <Suspense fallback={<EmptyState title={msg.git.diff.pdfViewerLoading} />}>
            <PdfView
              key={`${projectId}:${path}`}
              projectId={projectId}
              path={path}
              mode={target.mode}
              selectionRef={selectionRef}
            />
          </Suspense>
        ) : isOfficeView && isXlsx(path) ? (
          <XlsxView key={`${projectId}:${path}:${officeRev ?? ""}`} projectId={projectId} path={path} rev={officeRev} />
        ) : isOfficeView && isDocx(path) ? (
          <DocxView key={`${projectId}:${path}:${officeRev ?? ""}`} projectId={projectId} path={path} rev={officeRev} />
        ) : isOfficeView && isPptx(path) ? (
          <PptxView key={`${projectId}:${path}:${officeRev ?? ""}`} projectId={projectId} path={path} rev={officeRev} />
        ) : isOfficeView ? (
          <OfficeView projectId={projectId} path={path} mode={target.mode} />
        ) : isLoading ? (
          <EmptyState title={msg.git.diff.diffLoading} />
        ) : error ? (
          <EmptyState
            icon={FileWarning}
            title={msg.git.diff.diffLoadFailed}
            desc={errorMessage(error)}
          />
        ) : diff?.isBinary ? (
          <EmptyState
            icon={FileQuestion}
            title={msg.git.diff.binaryTitle}
            desc={msg.git.diff.binaryDesc}
          />
        ) : htmlLiveOnly ? (
          // 스탬프를 기다렸다 그린다 — 먼저 그리면 스탬프가 도착할 때 페이지를 한 번 더 읽는다.
          largeHtmlStamp.isPending ? (
            <EmptyState title={msg.git.diff.diffLoading} />
          ) : (
            <HtmlLiveView projectId={projectId} path={path} version={largeHtmlStamp.data} dirty={false} />
          )
        ) : diff?.tooLarge ? (
          <EmptyState
            icon={FileWarning}
            title={msg.git.diff.tooLargeTitle}
            desc={msg.git.diff.tooLargeDesc}
          />
        ) : diff && isMarkdown && !mdRaw ? (
          <MarkdownView content={diff.newContent ?? ""} file={{ projectId, path }} />
        ) : diff && isFileView ? (
          <>
            {/* 바로보기 중에도 편집기는 숨기기만 한다 — 언마운트하면 저장 안 한 편집이 사라진다. */}
            <div className={htmlLive ? "hidden" : "h-full"}>
              <Editor
                key={editorKey}
                defaultValue={diff.newContent ?? ""}
                language={languageOf(path)}
                theme={monacoTheme}
                options={fileOptions}
                onMount={onFileMount}
                loading={
                  <span className="text-xs text-fg-dim">{msg.git.diff.editorLoading}</span>
                }
              />
            </div>
            {htmlLive && (
              <HtmlLiveView projectId={projectId} path={path} version={diff.newContent} dirty={dirty} />
            )}
          </>
        ) : diff ? (
          <div
            className={`h-full ${pendingCollapse ? "opacity-0" : "opacity-100"}`}
          >
            <DiffEditor
              original={diff.oldContent ?? ""}
              modified={diff.newContent ?? ""}
              language={languageOf(path)}
              theme={monacoTheme}
              options={options}
              onMount={handleMount}
              loading={
                <span className="text-xs text-fg-dim">{msg.git.diff.editorLoading}</span>
              }
            />
          </div>
        ) : null}
      </div>
    </div>
  );
}
