import { Channel, invoke, type InvokeArgs, type InvokeOptions } from "@tauri-apps/api/core";

// `ui-language`(currentMessages)는 이 파일을 import 하므로 여기서 부르면 순환이다 — 잎 모듈 둘로 직접 만든다.
import { currentLocale } from "../i18n/locale-state";
import { messagesFor } from "../i18n/messages";
import type { ThemeId, ThemeName } from "./themes";
import type { RemoteVideoCodecName } from "./remote-video-decoder";
import type { RemoteScreenCodecLogEvent } from "./screen-codec-client";
import type {
  ErdColumn,
  ErdColumnCreate,
  ErdColumnOrder,
  ErdColumnPatch,
  ErdCompareResult,
  ErdDbSchema,
  ErdExportPayload,
  ErdImportRequest,
  ErdMemo,
  ErdMemoCreate,
  ErdMemoPatch,
  ErdNewVersionRequest,
  ErdProductLine,
  ErdProductLineCreate,
  ErdProductLineOrder,
  ErdProductLinePatch,
  ErdProject,
  ErdProjectCreate,
  ErdProjectFull,
  ErdProjectPatch,
  ErdProjectSummary,
  ErdRelation,
  ErdRelationCreate,
  ErdRelationPatch,
  ErdSyncSummary,
  ErdTable,
  ErdTableBulkPatch,
  ErdTableCreate,
  ErdTablePatch,
} from "./erd-types";
import type {
  PmActivity,
  PmProject,
  PmProjectChange,
  PmProjectSummary,
  PmTaskChange,
  PmTaskDraft,
  PmView,
} from "./pm-types";

export interface FontCandidate {
  path: string;
  family: string;
  collection: boolean;
}

export interface Project {
  id: string;
  name: string;
  path: string;
  order: number;
  addedAt: string;
  /** 수동 지정 로고의 레포 상대경로. 없거나 null이면 자동 감지(태스크 54). */
  logo?: string | null;
  /** 사이드바 태그 — 백엔드가 정규화(공백·빈 것·대소문자 무시 중복 제거)해 돌려준다. */
  tags: string[];
}

export type ChangeKind =
  | "modified"
  | "added"
  | "deleted"
  | "renamed"
  | "typechange"
  | "conflicted"
  | "untracked";

export interface FileChange {
  path: string;
  origPath: string | null;
  kind: ChangeKind;
  staged: boolean;
}

export type RepoOpState =
  | "normal"
  | "merging"
  | "rebasing"
  | "cherry-picking"
  | "bisecting";

export interface RepoStatus {
  projectId: string;
  branch: string | null;
  detachedSha: string | null;
  upstream: string | null;
  ahead: number;
  behind: number;
  opState: RepoOpState;
  staged: FileChange[];
  unstaged: FileChange[];
  untracked: FileChange[];
  conflicted: FileChange[];
  error: string | null;
  /** `error` 의 분류 — 분기는 문구가 아니라 이 값으로 한다. */
  errorCode: ErrorCode | null;
  /** 임베디드(중첩) 저장소면 부모 프로젝트 id — Changes 패널이 이 항목을 별도 섹션으로 렌더. */
  parentId: string | null;
  /** 임베디드 저장소의 부모 루트 기준 상대 경로(예: "APPLICATION/nexus-application"). */
  relPath: string | null;
  /** 이 프로젝트 하위 임베디드 저장소들의 변경 총합(사이드바 표시용). */
  nestedChanges: number;
  /** 배경/수동 fetch 마지막 성공 시각(ISO 8601) — behind 배지 툴팁의 "마지막 확인" 표기용. */
  lastFetchAt: string | null;
  /** 마지막 배경 fetch 실패 사유 — 조용한 CloudOff 배지용. null=정상. */
  fetchError: string | null;
}

export interface FileDiff {
  path: string;
  oldContent: string | null;
  newContent: string | null;
  isBinary: boolean;
  tooLarge: boolean;
  /**
   * 이 내용을 **무엇으로 읽었는지** ("UTF-8" / "EUC-KR" / "Shift_JIS" / "UTF-16LE" …).
   * 저장할 때 그대로 되돌려 보내야 원본 인코딩이 유지된다(설계 B-K1·B-K3) — 안 보내면
   * CP949 파일이 저장 한 번에 UTF-8 로 통째 변환된다(동의 없는 파일 변경).
   */
  encoding: string;
  /** 원본에 BOM 이 있었다(텍스트에는 없다). 저장 시 다시 붙인다. */
  bom: boolean;
  /** 어떤 인코딩으로도 깨끗이 못 읽었다 — 뷰어는 읽기 전용 + 배너(저장하면 원본이 손상된다). */
  lossy: boolean;
}

/** 이미지 미리보기용 파일 바이트 (read_file_base64). */
export interface FileBytes {
  mime: string;
  base64: string;
  /**
   * 읽은 시점의 파일 정체(불투명 문자열). 해석하지 말고 그대로 들고 있다가
   * `writeFileBytes` 의 `expectedStamp` 로 되돌려 준다 — 그 사이 남이 파일을 바꿨으면
   * 저장이 CONFLICT 로 거절된다. 메타를 못 읽는 환경에서는 없을 수 있다.
   */
  stamp?: string;
  /**
   * `fav_read` 가 변환본(HEIC→JPEG)을 줄 때만: 원본 EXIF 의 TIFF 블록(base64, Rust `exif_tiff`). 변환본엔 메타데이터가
   * 없어서 편집기가 JPEG 로 저장할 때 이것을 옮겨 심는다(`lib/jpeg-exif.ts`). 원본 그대로 줄 때는 없다.
   */
  exifTiff?: string;
}

/**
 * 이미지 편집기 벡터 문서 사이드카의 종류 (commands/image_doc.rs).
 * `'doc'` = 문서 1벌, `'snapshots'` = 명명 스냅샷 배열(자동저장이 스냅샷을 매번 다시 쓰지 않게 분리).
 */
export type ImageDocKind = "doc" | "snapshots";

/** 사이드카 1개의 내용과 정체 (image_doc_read). */
export interface ImageDocRead {
  /** 저장된 적 없으면 null — 오류가 아니라 "아직 편집하지 않은 이미지"다. */
  json: string | null;
  /**
   * 읽은 시점의 사이드카 정체(불투명 문자열). 해석하지 말고 그대로 들고 있다가
   * `imageDocWrite` 의 `expectedStamp` 로 되돌려 준다 — 그 사이 다른 창이 저장했으면
   * CONFLICT 로 거절된다.
   */
  stamp: string | null;
}

/** 레포 밖에서 고른 이미지 바이트 (asset_pick_file). 경로는 프론트에 노출되지 않는다. */
export interface AssetBytes {
  mime: string;
  base64: string;
}

/** 인식된 글줄의 자리 — **원본 이미지 px**, 좌상단 원점(태스크 68 §3.2).
 *  뷰어가 `<img>`와 같은 transform 을 준 형제 div 안에 그대로 얹으므로 좌표 변환이 없다. */
export type OcrBox = { x: number; y: number; w: number; h: number };

/** 인식된 글줄 하나. 단어 상자·신뢰도는 Rust 안에서만 쓰고 IPC로 넘어오지 않는다. */
export type OcrLine = { text: string; box: OcrBox };

/** ocr_image 결과. `engine`은 OS가 정하고 프론트는 표기만 한다(설정 UI 없음). */
export type OcrResult = {
  engine: "windows_ocr" | "apple_vision" | "tesseract_cli";
  languages: string[];
  lines: OcrLine[];
  /** lines.text 를 '\n' 으로 이은 것 — 클립보드는 이것만 쓴다. */
  text: string;
  /** "글자가 작아 2배 확대해 다시 읽음" 등 품질에 영향을 준 사실. 숨기지 않고 패널 꼬리에 띄운다. */
  warnings: string[];
};

/** 중앙 diff 뷰어가 표시할 대상 (설계 §6). */
export type DiffTarget =
  | { mode: "worktree"; path: string } // 인덱스(없으면 HEAD) ↔ 워크트리
  | { mode: "index"; path: string } // HEAD ↔ 인덱스 (staged 검토)
  | { mode: "commit"; sha: string; path: string } // 부모 ↔ 해당 커밋
  | { mode: "file"; path: string; line?: number; column?: number }; // 단일 파일 보기 (line/column=점프 도착 심볼 위치)

/** Go-to-Definition 후보 (commands/tree.rs find_definition). */
export interface DefMatch {
  path: string; // 레포 상대 경로
  line: number; // 1-based
  column: number; // 1-based
  signature: string; // 데코레이터 + 정의줄 + 파라미터
  doc?: string; // 정의 문서(py 독스트링/JSDoc/`///`) — 백엔드가 skip_serializing이라 없으면 undefined
}

/** Go to Symbol 후보 (commands/tree.rs find_symbols). */
export interface SymbolMatch {
  name: string;
  path: string;
  line: number;
  column: number;
  signature: string;
}

/** 참조 찾기 결과 (commands/tree.rs find_references). */
export interface RefMatch {
  path: string;
  line: number;
  column: number;
}
export interface RefsResult {
  matches: RefMatch[];
  truncated: boolean;
}

/** Find in Files 결과 (commands/search.rs search_in_project). */
export interface SearchMatch {
  line: number;
  column: number;
  text: string;
}
export interface SearchFileHit {
  path: string;
  matches: SearchMatch[];
}
export interface SearchResult {
  files: SearchFileHit[];
  totalMatches: number;
  truncated: boolean;
}
export interface SearchOpts {
  regex: boolean;
  caseSensitive: boolean;
  wholeWord: boolean;
  include: string[];
}

// ---- M3: 히스토리 ----

export interface Commit {
  sha: string;
  parents: string[];
  subject: string;
  body: string;
  authorName: string;
  authorEmail: string;
  authoredAt: string; // ISO 8601
  refs: string[]; // ["HEAD -> main", "origin/main", "tag: v1.0"]
}

export interface LocalBranch {
  name: string;
  upstream: string | null;
  ahead: number;
  behind: number;
}

export interface RemoteBranch {
  name: string; // "origin/main" 형태
}

export interface Branches {
  head: string | null;
  local: LocalBranch[];
  remote: RemoteBranch[];
}

export interface CommitFile {
  path: string;
  origPath: string | null;
  kind: ChangeKind;
}

export interface CommitDetail {
  commit: Commit;
  files: CommitFile[];
}

export interface LogPage {
  limit?: number;
  skip?: number;
  allRefs?: boolean;
}

// ---- M4: 설정 ----
// 테마 유니온의 원천은 themes.ts(레지스트리) — 여기선 재노출만 한다.
// (themes.ts는 ipc를 import하지 않으므로 순환 없음)
export type { ThemeId, ThemeName };

/** AI 완료 알림 모드 — off=끔, project-inactive=프로젝트 단위·창 비활성 시만,
 *  terminal=터미널 단위 매번, always=항상. */
export type NotifyMode = "off" | "project-inactive" | "terminal" | "always";

/** UI 언어(판정 결과). 설정값은 여기에 "system"이 더해진다 — 해석은 Rust `i18n.rs` 한 곳에서만 한다. */
export type UiLocale = "ko" | "en";

/** 폴더 창 압축 형식 — Rust `FmArchiveFormat`. */
export type ArchiveFormat = "zip" | "7z";
/** 압축 강도 — Rust `FmArchiveLevel` · 설정 `archiveLevel`. */
export type ArchiveLevel = "fast" | "normal" | "max";
export const archiveLevelOf = (v: unknown): ArchiveLevel => (v === "normal" || v === "max" ? v : "fast");

export interface Settings {
  uiLanguage: "system" | UiLocale; // UI 언어 — "system"이면 OS 표시 언어(DOCS/i18n-design.md §4.1)
  gitPath: string | null; // null/빈값 = PATH 자동 탐색
  remoteRefreshMinutes: number; // 원격 새로고침(배경 fetch) 주기 — 0 = 끔, 기본 5분
  diffFontSize: number;
  confirmDiscard: boolean;
  theme: ThemeId; // 내장 6종 또는 사용자 정의 `custom-…`(정의는 localStorage — 태스크 29)
  terminalShell: string | null; // null/빈값 = 자동(pwsh→powershell→cmd / $SHELL)
  terminalFontSize: number;
  /** 종류를 고르지 않고 여는 새 터미널이 띄울 에이전트 — "" = 셸만 (lib/agent-launch.ts) */
  terminalStartAgent: "" | "claude" | "codex" | "opencode";
  /** OpenCode가 처음 고를 모델 — "local"은 설정 › AI의 로컬 모델(llm/relay.rs 중계) */
  opencodeModel: "free" | "local";
  /** 앱을 다시 켜면 터미널마다 지난번 Claude·Codex 세션을 `claude --resume`·`codex resume` 으로 다시 연다(DOCS/task/78).
   *  기본 true. 이름은 Codex 이전 그대로(저장된 설정 키). */
  resumeClaudeOnRestart: boolean;
  notifyMode: NotifyMode;
  // ---- AI 완료 외부 알림 (Slack 웹훅 / SMTP email) ----
  // 시크릿(웹훅 URL·SMTP 비번)은 여기 두지 않고 OS 키링에 저장한다(notifySetSecret).
  slackEnabled: boolean;
  emailEnabled: boolean;
  smtpHost: string | null;
  smtpPort: number;
  smtpUsername: string | null;
  smtpFrom: string | null;
  smtpTo: string | null;
  smtpTls: boolean; // true=암호화(465 implicit / 587 STARTTLS), false=평문
  // 포매터/린터 (태스크 15/16)
  formatterRuffPath: string | null;
  formatterBiomePath: string | null;
  formatterProjectLocal: boolean; // 프로젝트 로컬 바이너리 허용 — 기본 false(공급망)
  formatOnSave: boolean;
  // LSP (태스크 17)
  lspEnabledProjects: string[]; // 옵트인 프로젝트 id 목록 — 기본 빈(전부 OFF)
  lspWorkspaceTsserver: boolean; // 워크스페이스 node_modules/typescript 사용 — 기본 false(공급망)
  // 동영상 편집 (video.rs)
  videoFfmpegPath: string | null; // null/빈값 = 자동 발견(앱에서 받은 것 → PATH). 지정 시 그것만.
  // 로컬 LLM (태스크 59 §3.6 — llm/*.rs)
  llmProvider: "managed" | "external"; // managed=앱이 llama-server 관리, external=Ollama 등
  llmModel: string; // 카탈로그 id 또는 "custom"
  reportAutoWeekly: boolean; // 주간 리포트 예약 생성(태스크 70 §10) — 메인 창이 지난주 것을 1회 만든다
  llmReportModel: string | null; // 리포트(60·67) 전용 모델 — null/빈값이면 llmModel
  reportPrompt: string | null; // 리포트 요약 생성 system 프롬프트(사용자 편집) — null/빈값이면 DEFAULT_REPORT_PROMPT
  llmCustomModelPath: string | null;
  llmExternalUrl: string | null; // 예: http://localhost:11434/v1
  llmExternalModel: string | null; // 외부 서버의 모델 이름(예: qwen3:4b)
  llmExternalKey: string | null; // 로컬 서버 키라 키링 미사용(§7)
  llmGpuLayers: number; // -ngl, 기본 99
  llmContext: number; // -c, 저장 시 2048..32768 클램프
  llmLanguage: string; // "ko" | "en" — 요약·번역 기본 언어
  llmBackend: "auto" | "cpu"; // Windows Vulkan 폴백이 "cpu"를 기록
  // 영상 자동 자막 (태스크 72 — stt/*.rs)
  sttModel: string; // STT_MODELS id — 기본 "turbo-q5"
  sttLanguage: string; // whisper -l: "auto" | "ko" | "en" … (저장 시 소문자)
  /** 즐겨찾기 폴더 (태스크 66). **이 목록이 곧 백엔드의 허용 루트다** — `fav_*` 커맨드는 여기
   *  등록된 폴더 아래가 아니면 거부한다. 비어 있으면 폴더 창을 열 수 있는 경로가 없다. */
  /** 폴더 창 [압축하기]의 강도(Rust `archive_level`). 모르는 값은 "fast" 로 본다(`archiveLevelOf`). */
  archiveLevel: ArchiveLevel;
  favoriteFolders: FavoriteFolder[];
  urlGroups: UrlGroup[];
  favoriteFiles: FavoriteFile[];
  captureAutoSave: boolean; // 캡쳐 확정 시 스크린샷 폴더에도 PNG — 기본 true(commands/capture.rs)
  // 화면 캡처·녹화 (commands/capture.rs · record.rs) — 폴더 null = OS 기본(recordDefaultDirs)
  captureSaveDir: string | null;
  recordSaveDir: string | null;
  recordFps: number; // 30 | 60, 기본 60
  recordDrawMouse: boolean; // 기본 true
  recordAudioDevice: string | null; // DirectShow 오디오 장치 이름 — null = 무음(기본)
  recordCountdownSecs: number; // 0 | 3 | 5 | 10, 기본 3
  recordMaxMinutes: number; // 1..120, 기본 10
  // 로컬 MCP 서버 (DOCS/mcp-server-design.md — mcp.rs)
  mcpEnabled: boolean; // 기본 false
  mcpPort: number; // 기본 47820 — 클라이언트 등록 명령에 박힌다
  mcpToken: string; // Bearer 토큰 — 켤 때 McpSection 이 만든다, 비면 서버가 안 뜬다
  mcpAllowWrites: boolean; // 기본 false — 쓰기 도구(터미널 열기·입력)를 연다(DOCS/agent-worktree-orchestration-design.md §4.1)
  mcpSessionSearch: boolean; // 기본 false — 읽기 도구 search_sessions(지난 대화 검색)를 연다. 쓰기 토글과 독립(DOCS/session-search-design.md §9)
  sessionAnalysis: boolean; // 기본 false — 세션 검색 색인의 턴마다 설정의 LLM 이 중요도 · 사실을 뽑는다(DOCS/session-search-design.md §13)
}

/** 저장된 설정 기준의 MCP 서버 상태 — 폼의 미저장 값과 다를 수 있다. */
export interface McpStatus {
  running: boolean;
  port: number | null;
  error: string | null; // 마지막 시작 실패(포트 사용 중 등)의 OS 메시지
}

/** 즐겨찾기 폴더 한 칸 — `path`는 절대경로, `name`은 드롭다운 표시용(기본 = 폴더명). */
/** SSH 호스트 한 건(`ssh-hosts.json`) — 비밀은 없다. 설계 `DOCS/ssh-manager-design.md` §5.
 *  `id` 가 빈 문자열이면 `sshHostSave` 가 새로 만든다. */
export interface SshHost {
  id: string;
  label: string;
  group: string | null;
  host: string;
  /** null = 22 */
  port: number | null;
  /** null = 접속할 때 터미널 안에서 묻는다 */
  user: string | null;
  identityFile: string | null;
  lastConnectedAtMs: number | null;
}

/** 호스트별 비밀의 종류 — OS 키체인(서비스 `gitpervisor-ssh`, 계정 `<id>:password` · `<id>:passphrase`)에 둔다. */
export type SshSecretKind = "password" | "passphrase";

/** 저장돼 있는지만 — 값은 프런트로 오지 않는다. */
export interface SshHostSecretState {
  password: boolean;
  passphrase: boolean;
}

/** `~/.ssh/config` 에서 읽은 가져오기 후보. `unsupported` 가 있으면 옮길 수 없는 설정(ProxyJump 등)의 이름이다. */
export interface SshConfigCandidate {
  alias: string;
  host: string;
  port: number | null;
  user: string | null;
  identityFile: string | null;
  unsupported: string | null;
}

// ---- 양쪽 창 파일 매니저(DOCS/file-manager-design.md §4) — 왼쪽은 이 PC, 오른쪽은 원격 ----
/** 원격 종류 — Rust `FileManagerRemote`. remoteDesktop 은 원격 데스크톱 뷰어 세션(DOCS/remote-file-transfer-design.md). */
export type FileManagerRemote = { kind: "ssh"; hostId: string } | { kind: "remoteDesktop"; sessionId: number };
export type FmEntryKind = "dir" | "file" | "symlink" | "other";
export interface FmEntry {
  name: string;
  kind: FmEntryKind;
  /** 폴더는 0 */
  size: number;
  mtimeMs: number | null;
}
export interface FmRemoteInfo {
  label: string;
  /** 경로 구분자와 루트 모양 — 원격의 OS 를 따른다 */
  pathStyle: "windows" | "unix";
  home: string;
  /** 원격 삭제가 되돌릴 수 없는가(SFTP = true) — 확인 창 문구가 이것을 말한다 */
  deleteIsPermanent: boolean;
}
/** 원격에 붙는 동안 사용자에게 묻는 것(SSH 호스트 키 확인·비밀번호·패스프레이즈·2단계 코드). `fmPromptAnswer` 로 답한다.
 *  hostKey 의 답은 "yes" | "no", secret 은 가려서 입력받는다. */
export interface FmPromptRequest {
  promptId: string;
  kind: "hostKey" | "secret" | "text";
  message: string;
}
/** 폴더 하나의 재귀 크기. complete=false 면 하한값(상한에 걸렸거나 못 읽은 하위 폴더가 있다) */
export interface FmDirSize {
  name: string;
  bytes: number;
  complete: boolean;
}
export type FmTransferDirection = "upload" | "download";
/** 보낼/받을 항목 — 원본 쪽의 절대 경로 */
export interface FmTransferItem {
  path: string;
  isDir: boolean;
}
export type FmTransferEvent =
  /** 폴더를 다 걸은 뒤 한 번 */
  | { type: "planned"; files: number; bytes: number }
  | { type: "fileStarted"; index: number; path: string; bytes: number }
  /** 전송 전체 누적 — 초당 10번 이하 */
  | { type: "progress"; bytesDone: number; bytesPerSec: number }
  /** 받는 쪽에 같은 이름이 있다 — `fmTransferAnswer` 를 기다린다 */
  | { type: "conflict"; path: string }
  | { type: "fileEnded"; index: number; outcome: "done" | "skipped" | "failed"; message: string | null };
export type FmConflictAnswer = "overwrite" | "skip" | "keepBoth";
export interface FmTransferSummary {
  done: number;
  skipped: number;
  failed: number;
  cancelled: boolean;
  /** 원격 데스크톱 접속이 끝나 거기서 멈췄다 — 그 파일은 실패로 세지 않았다(remote-file-transfer-design §12 ③) */
  disconnected: boolean;
}

export interface FavoriteFolder {
  path: string;
  name: string;
}

/** URL 묶음 — 기능 모음의 [URL 묶음]에서 [열기]를 누르면 크롬 새 창에 탭으로 한꺼번에 연다(commands/url_group.rs). */
export interface UrlGroup {
  id: string;
  name: string;
  urls: string[];
}

/** Hyper-V VM 하나(commands/hyperv.rs `HyperVVm`). state 는 PowerShell VMState 이름, 드문 것은 "Other". */
export type HyperVVmState =
  | "Running" | "Off" | "Saved" | "Paused" | "Starting" | "Stopping" | "Saving" | "Pausing" | "Resuming" | "Other";
export interface HyperVVm {
  id: string;
  name: string;
  state: HyperVVmState;
  cpuUsage: number;
  memoryAssignedMb: number;
  uptimeSecs: number;
}
export type HyperVAction = "start" | "shutdown" | "turnOff" | "save" | "pause" | "resume";

/** 즐겨찾는 파일 — 파일 트리 우클릭으로 등록, 기능 모음에서 눌러 실행(runExecutable). */
export interface FavoriteFile {
  projectId: string;
  relPath: string;
}

/** 즐겨찾기 폴더 안의 항목 하나 (commands/favorites.rs `fav_list`). */
export interface FavEntry {
  name: string;
  isDir: boolean;
  size: number;
  mtimeMs: number;
  /** 만든 시각 = 이 폴더에 들어온 시각(못 읽으면 0). */
  createdMs: number;
  /** 확장자로 가른 종류 — 프론트가 아이콘·썸네일·라이트박스 대상을 이걸로 정한다. */
  kind: "dir" | "image" | "video" | "other";
}

/** 파일 트리 속성(commands/tree_props.rs `PathProperties`). 시각은 epoch ms, 그 FS 가 못 주면 null. */
export interface PathProperties {
  absPath: string;
  isDir: boolean;
  isSymlink: boolean;
  size: number;
  createdMs: number | null;
  modifiedMs: number | null;
  accessedMs: number | null;
  readonly: boolean;
  hidden: boolean;
}

/** 폴더 합계(commands/tree_props.rs `DirStats`). unreadable > 0 이면 합계가 모자란다. */
export interface DirStats {
  files: number;
  dirs: number;
  bytes: number;
  unreadable: number;
}

/** OS 파일 유형 질의(commands/os_file_type.rs) — 폴더 일반 · 확장자(그 확장자 파일 하나가 대표) · 이 파일 자체. */
export type OsTypeKind = "folder" | "ext" | "file";
/** 탐색기·Finder·파일 관리자와 같은 유형 이름·아이콘(`data:image/png` URL). OS 가 못 준 칸은 null. */
export interface OsFileType {
  typeName: string | null;
  icon: string | null;
}

/** "최신순"의 시각 — 수정·들어온 시각 중 늦은 것. 다운로드·복사·압축 해제한 파일은 수정 시각이 원본 것이라 그것만
 *  보면 방금 받은 파일이 옛 날짜 자리에 묻힌다(사용자 지적 2026-11-16). 썸네일 캐시 키는 계속 `mtimeMs` 다. */
export const favRecentMs = (e: FavEntry) => Math.max(e.mtimeMs, e.createdMs);

/** 사진 EXIF 요약 (commands/exif.rs `ExifSummary`). 파일에 없는 태그는 **키째** 빠진다. */
export interface ExifSummary {
  /** `YYYY-MM-DD HH:MM:SS` — 시간대 없음(카메라 시계 그대로). */
  takenAt?: string;
  make?: string;
  model?: string;
  lens?: string;
  /** 노출 시간(초). */
  exposure?: number;
  fNumber?: number;
  iso?: number;
  /** 초점 거리(mm). */
  focalLength?: number;
  /** 1~8(TIFF 규약). */
  orientation?: number;
  /** 십진 도 — 남위·서경은 음수. */
  gpsLat?: number;
  gpsLon?: number;
}

/** 사진 뷰어 정보 (commands/favorites.rs `fav_image_info`). */
export interface FavImageInfo {
  /** 내용으로 가른 형식(JPEG·PNG·HEIC…), 못 가르면 확장자 대문자. */
  format: string;
  /** 보이는 방향 기준. 백엔드가 헤더를 못 읽는 형식(HEIC 등)은 null — 디코드한 그림 크기로 채운다. */
  width: number | null;
  height: number | null;
  bytes: number;
  modifiedMs: number;
  exif: ExifSummary | null;
}

/** 포맷 결과 (commands/format.rs format_source). */
export interface FormatResult {
  formatted: string | null;
  changed: boolean;
  tool: string;
}
export interface FormatToolStatus {
  tool: string;
  found: boolean;
  path: string | null;
  source: string | null;
  version: string | null;
}

/** 린트 진단 (commands/lint.rs lint_file). */
export interface LintDiag {
  line: number;
  column: number;
  endLine: number;
  endColumn: number;
  code: string | null;
  message: string;
  severity: "error" | "warning" | "info" | "hint";
  url: string | null;
}
export interface LintReport {
  tool: "ruff" | "biome" | null; // null = 비대상/미설치/실패 → 프론트 no-op
  diags: LintDiag[];
  truncated: boolean;
}

/** LSP 서버 획득 결과 (commands/lsp.rs lsp_ensure). */
export interface LspEnsureResult {
  ready: boolean; // 서버 전부 설치 + node 발견
  nodeFound: boolean;
  installed: string[];
  missing: string[]; // 다운로드 실패 패키지
}
export interface LspEnsureProgress {
  name: string;
  phase: "download" | "done" | "error";
  message?: string;
}

// ---- 동영상 편집 (commands/video.rs — DOCS/video-editor-design.md) ----

/** ffmpeg 발견 상태. source: explicit(설정 경로) | path | wellknown(관례 설치 경로) | managed(앱 내 다운로드). 적어 둔 경로에 없으면 found 가 false 이고 source 는 explicit. */
export interface VideoToolStatus {
  found: boolean;
  source: string | null;
  path: string | null;
  probeFound: boolean; // ffprobe 동반 여부 — 없으면 프로브·편집 불가
  version: string | null;
  managedSupported: boolean; // 이 플랫폼에 앱 내 다운로드가 있는가
  downloadHelps: boolean; // 앱에서 받으면 쓰는 것이 바뀌는가 — 컴퓨터에 깔린 것보다 먼저 쓴다
  /** 자막 번인(libass `subtitles` 필터)이 되는 빌드인가 — false면 소프트 자막으로 안내(태스크 72 §3.6-5). */
  hasSubtitlesFilter: boolean;
}

export interface VideoEnsureProgress {
  name: string;
  phase: "download" | "extract" | "done" | "error";
  percent?: number | null;
  message?: string | null;
}

/** ffprobe 메타데이터. width/height는 회전 반영 **표시 기준**(크롭 좌표계와 일치). */
export interface VideoMeta {
  durationMs: number;
  width: number;
  height: number;
  fps: number;
  vcodec: string | null;
  acodec: string | null;
  bitrateKbps: number | null;
  rotation: number;
  hasAudio: boolean;
  hasVideo: boolean;
  /** ffprobe format.start_time(ms, 음수 가능). 직접 재생의 currentTime은 컨테이너 절대 pts, 자막 문서·HLS는
   *  start_time 상대 — 플레이어 경계 한 곳에서 `docT/1000 + (usingHls ? 0 : startTimeMs/1000)`(태스크 72 §3.5). */
  startTimeMs: number;
  /** 오디오 트랙 목록(파일 순) — 자막을 만들 트랙 고르기(OBS 다중 트랙 녹화). */
  audioStreams: VideoAudioStream[];
  /** 곡 태그(오디오 플레이어) — format.tags 우선, 없으면 첫 오디오 스트림 tags. 키 대소문자 무시. */
  tags: MediaTags;
  sizeBytes: number | null;
}

export interface MediaTags {
  title: string | null;
  artist: string | null;
  album: string | null;
  date: string | null;
  genre: string | null;
  track: string | null;
}

export interface VideoAudioStream {
  /** 오디오 스트림 안 순번(ffmpeg `0:a:<index>`) — `TranscribeReq.audioStream`에 이 값을 넘긴다. 전체 스트림 번호가 아니다. */
  index: number;
  codec: string | null;
  channels: number | null;
  /** 컨테이너 태그 그대로(`kor`·`und` 등). */
  language: string | null;
  title: string | null;
  sampleRate: number | null;
}

/** mp4 계열 최상위 박스 판정 — Rust `VideoContainerInfo`(video_container.rs). ftyp로 시작하지 않으면 둘 다 false. */
export interface VideoContainerInfo {
  /** 최상위에 moof가 있다(조각 MP4). */
  fragmented: boolean;
  /** 첫 moof 앞의 sidx 또는 꼬리 mfra가 있다 — 없으면 웹뷰가 파일 전체를 훑어야 재생·탐색이 시작된다. */
  indexed: boolean;
}

/** 내보내기 스펙 — copy(무손실, 키프레임 스냅)는 배속·크롭·화질과 양립 불가. */
export interface VideoExportSpec {
  srcRel: string;
  outRel: string;
  overwrite: boolean;
  range: { startMs: number; endMs: number } | null;
  mode: "copy" | "encode";
  speed: number | null;
  crop: { x: number; y: number; w: number; h: number } | null;
  /** 가릴 영역들(원본 video px — crop과 같은 좌표계). crop/scale **이전**에 적용된다. */
  masks: Array<{ x: number; y: number; w: number; h: number }> | null;
  /** 가림 방식. masks가 비면 무시된다. */
  maskKind: "mosaic" | "blur";
  crf: number | null;
  maxHeight: number | null;
  removeAudio: boolean;
  durationMs: number; // 진행률 분모 (probe 값)
  hasAudio: boolean;
  /** 대본 편집본(태스크 72 §3.6) — Rust가 **저장된** 자막 문서로 남길 구간을 계산해 이어 붙인다(keep은 넘기지 않는다).
   *  encode·mp4/mov 전용, `range`와 함께 쓸 수 없다. 단어 시각이 근사(`approx`)거나 원본이 바뀐(stale) 문서는 거절된다. */
  captionCut?: boolean;
  /** 자막 입힌 영상(태스크 72 §3.6) — **저장된** 자막 문서의 자막을 번인하거나 자막 스트림으로 싣는다. mp4/mov 전용.
   *  소리는 문서가 전사한 오디오 트랙(`source.audioStream`)이다. */
  captionSubs?: CaptionSubsSpec | null;
  /** 음량 맞추기 — EBU R128 loudnorm으로 -16 LUFS(배속 뒤에 건다). encode 전용, copy와 함께면 백엔드가 거절. */
  loudnorm?: boolean;
}

export type CaptionStylePreset = "basic" | "box" | "large";

export interface CaptionSubsSpec {
  /** burn: 화면에 그려 넣음(encode·`hasSubtitlesFilter` 필요, 없으면 백엔드가 TOOL_NOT_FOUND). soft: mov_text 자막 스트림(copy와도 됨). */
  mode: "burn" | "soft";
  /** "edited"는 captionCut과 짝이다 — 편집본에는 편집본 시각, 아니면 원본 시각(백엔드가 어긋나면 거절). */
  timeline: "source" | "edited";
  /** "translation"·"both"는 lang 필수, 내보낼 줄마다 번역이 있어야 한다. both = 원문 아래 번역 2단. */
  text: "caption" | "translation" | "both";
  lang: string | null;
  /** 번인 스타일(src/lib/captionStyle.ts 값 표). soft에서는 쓰이지 않는다. */
  preset: CaptionStylePreset;
}

/** 타임라인 V1 트랙용 필름스트립 — 프레임 N장을 가로로 이어 붙인 스프라이트 1장.
 *  N장을 개별 전송하면 base64 오버헤드와 라운드트립이 N배다. 배경 이미지 1장이면
 *  CSS `background-position`만 옮겨 셀을 그린다. */
export interface VideoFilmstrip {
  /** `data:image/jpeg;base64,…` — 폭 cols*tileW, 높이 tileH */
  dataUri: string;
  cols: number;
  tileW: number;
  tileH: number;
}

// ── Office 차트 — 세 형식 공용(DOCS/office-viewer-design.md「⑤ 차트」). 값은 차트 부품의 캐시에서 ──

export interface OfficeChart {
  kind: "bar" | "line" | "area" | "pie" | "doughnut" | "scatter" | "radar" | "unsupported";
  horizontal?: boolean;
  grouping?: "clustered" | "stacked" | "percentStacked";
  title?: string;
  categories: string[];
  series: {
    name: string;
    values: (number | null)[];
    /** scatter */
    xValues?: (number | null)[];
    color?: string;
    /** 혼합 차트에서 판 종류와 다를 때 */
    kind?: "bar" | "line" | "area" | "scatter";
  }[];
  /** pie · doughnut 의 점 색 */
  pointColors?: (string | null)[];
  /** 테마 accent1~6 */
  palette: string[];
  legend?: "right" | "left" | "top" | "bottom";
  xTitle?: string;
  yTitle?: string;
}

/** Office 보기의 커밋 보기 인자 — 없으면 작업 폴더 파일, `rev` 면 그 커밋, `revParent` 면 그 부모 커밋의 파일. */
export interface OfficeRev {
  rev?: string;
  revParent?: boolean;
}

// ── xlsx 보기(DOCS/office-viewer-design.md「IPC 계약」) — Rust `xlsx_read_sheet` 와 필드를 같이 맞춘다 ──

/** 시트 왼쪽 위(A1 모서리) 기준 px. row_start = 0 응답에만 온다. */
export type XlsxDrawing = { x: number; y: number; w: number; h: number } & (
  | { type: "pic"; part: string; mime: string }
  | { type: "chart"; chart: OfficeChart }
);

export interface XlsxBorder {
  color: string;
  width: 1 | 2 | 3;
  line: "solid" | "dashed" | "dotted" | "double";
}

export interface XlsxCellStyle {
  bold: boolean;
  italic: boolean;
  underline: boolean;
  strike: boolean;
  color?: string;
  bg?: string;
  /** pt */
  fontSize?: number;
  fontName?: string;
  hAlign?: "left" | "center" | "right";
  vAlign?: "top" | "middle" | "bottom";
  wrap: boolean;
  borderTop?: XlsxBorder;
  borderRight?: XlsxBorder;
  borderBottom?: XlsxBorder;
  borderLeft?: XlsxBorder;
}

export interface XlsxCell {
  /** 0 기반 열 */
  c: number;
  /** 표시 문자열(숫자 서식 적용 끝) */
  v: string;
  /** 숫자·날짜 / 글자 / 참거짓 / 오류 — 기본 정렬을 가른다 */
  k: "n" | "s" | "b" | "e";
  /** styles 인덱스 */
  s?: number;
  /** 수식 원문("=" 없이) */
  f?: string;
  /** 조건부 서식 데이터 막대 */
  bar?: { pct: number; color: string };
  /** 편집 원문 — 표시 문자열 v 와 다를 때만(서식 없는 숫자 · ISO 날짜 · "TRUE"/"FALSE") */
  e?: string;
}

export interface XlsxMerge {
  r1: number;
  c1: number;
  r2: number;
  c2: number;
}

export interface XlsxSheetView {
  /** 숨김 시트 제외, 통합 문서 순서 */
  sheetNames: string[];
  sheetIndex: number;
  /** px. 길이 = 보여 줄 열 수. 0 = 숨긴 열 */
  colWidths: number[];
  defaultRowHeight: number;
  /** 기본과 다른 행만. h=0 = 숨긴 행 */
  rowHeights: { r: number; h: number }[];
  rowCount: number;
  /** r 오름차순, 빈 행 생략. cells 는 c 오름차순 */
  rows: { r: number; cells: XlsxCell[] }[];
  /** 0 기반, 양끝 포함 */
  merges: XlsxMerge[];
  /** 조각마다 다시 번호를 매긴다 — 화면이 합칠 때 밀어서 붙인다 */
  styles: XlsxCellStyle[];
  /** 열 상한에 걸렸다 */
  truncated: boolean;
  totalRows: number;
  /** 있으면 행이 더 있다 — 이 값을 rowStart 로 다시 부른다 */
  nextRowStart?: number;
  /** row_start = 0 응답에만(옛 Rust 는 안 준다 — ipc.xlsxReadSheet 가 [] 로 채운다) */
  drawings: XlsxDrawing[];
  /** `<mtime_ms>:<len>` — row_start = 0 · 작업 트리 파일일 때만. 저장의 expectedStamp 로 돌려준다 */
  fileStamp?: string;
  /** 시트 보호 · 읽기 상한에서 끊긴 시트 — 고칠 수 없다 */
  readOnly?: "protected" | "cut";
  /** 이 앱으로 저장한 뒤 Excel 이 아직 다시 계산하지 않았다 — 수식 칸의 값이 옛 값일 수 있다 */
  formulasStale?: boolean;
}

/** `xlsx_save_cells` 편집 하나 — sheet 는 읽기의 sheetIndex(숨김 제외), text 는 친 그대로 */
export interface XlsxCellEdit {
  sheet: number;
  r: number;
  c: number;
  text: string;
}

export interface XlsxSaveResult {
  stamp: string;
  /** 이번 저장에서 원본 백업을 만들었을 때 */
  backupPath?: string;
}

/** `office_save_text` 편집 하나(DOCS/office-viewer-design.md「④ … 글자(2차)」) — was 는 편집을 시작할 때 `office_paragraph_text` 로 받은 글자 */
export interface OfficeTextEdit {
  part: string;
  at: number;
  was: string;
  text: string;
}

export type OfficeSaveResult = XlsxSaveResult;

// ── docx 보기(DOCS/office-viewer-design.md「② Word 보기」) — Rust `docx_read` 와 필드를 같이 맞춘다 ──

export interface DocxBorder {
  color: string;
  /** px, 최소 1 */
  width: number;
  line: "solid" | "dashed" | "dotted" | "double";
}

export type DocxRun =
  | {
      t: "text";
      text: string;
      bold?: boolean;
      italic?: boolean;
      underline?: boolean;
      strike?: boolean;
      caps?: boolean;
      color?: string;
      highlight?: string;
      /** pt — 상속을 끝낸 값 */
      fontSize?: number;
      fontName?: string;
      fontNameEa?: string;
      vertAlign?: "super" | "sub";
      link?: string;
      /** 각주 번호 run — 누르면 그 각주로 간다 */
      note?: { kind: "foot" | "end"; index: number };
    }
  | { t: "image"; /** images 인덱스 */ image: number; width: number; height: number }
  | { t: "break" }
  | { t: "chart"; /** charts 인덱스 */ chart: number; width: number; height: number }
  | { t: "math"; math: MathNode; /** m:oMathPara — 한 줄을 차지한다 */ block?: boolean };

/** OMML 수식 — serde tag = "m" */
export type MathNode =
  | { m: "row"; items: MathNode[] }
  | { m: "text"; text: string; /** m:nor — 기울이지 않는다 */ plain?: boolean }
  | { m: "frac"; num: MathNode; den: MathNode }
  | { m: "sup"; base: MathNode; sup: MathNode }
  | { m: "sub"; base: MathNode; sub: MathNode }
  | { m: "subsup"; base: MathNode; sub: MathNode; sup: MathNode }
  | { m: "rad"; deg?: MathNode; body: MathNode }
  | { m: "nary"; op: string; sub?: MathNode; sup?: MathNode; body: MathNode }
  | { m: "delim"; open: string; close: string; sep: string; items: MathNode[] }
  | { m: "func"; name: MathNode; arg: MathNode }
  | { m: "matrix"; rows: MathNode[][] }
  | { m: "over"; body: MathNode; mark: string }
  | { m: "under"; body: MathNode; mark: string };

export interface DocxNote {
  /** "1", "i" 또는 사용자 지정 기호 */
  mark: string;
  blocks: DocxBlock[];
}

export interface DocxParagraph {
  runs: DocxRun[];
  align?: "left" | "center" | "right" | "justify";
  /** px. 내어쓰기는 indentFirstLine 음수 */
  indentLeft?: number;
  indentRight?: number;
  indentFirstLine?: number;
  spaceBefore?: number;
  spaceAfter?: number;
  /** 배수(lineRule auto) */
  lineHeight?: number;
  /** px(exact · atLeast) */
  lineHeightPx?: number;
  /** 1~9 */
  heading?: number;
  list?: { marker: string; level: number };
  bg?: string;
  borderTop?: DocxBorder;
  borderBottom?: DocxBorder;
  /** 문단 주소 — 자기 부품(DocxView.parts) 기준. 작업 트리 파일만, 쪽 나눔으로 갈린 블록은 같은 값 */
  at?: number;
}

export interface DocxCell {
  blocks: DocxBlock[];
  colSpan?: number;
  rowSpan?: number;
  bg?: string;
  vAlign?: "top" | "middle" | "bottom";
  borderTop?: DocxBorder;
  borderRight?: DocxBorder;
  borderBottom?: DocxBorder;
  borderLeft?: DocxBorder;
}

export interface DocxTable {
  /** px (tblGrid) */
  colWidths: number[];
  align?: "left" | "center" | "right";
  rows: { height?: number; cells: DocxCell[] }[];
}

export type DocxBlock =
  | ({ type: "p" } & DocxParagraph)
  | ({ type: "table" } & DocxTable)
  | { type: "textbox"; blocks: DocxBlock[] }
  | { type: "pageBreak" };

export interface DocxView {
  /** px */
  page: { width: number; marginTop: number; marginRight: number; marginBottom: number; marginLeft: number };
  blocks: DocxBlock[];
  /** base64. 그릴 수 없는 형식·상한 초과분은 data: "" */
  images: { mime: string; data: string }[];
  truncated: boolean;
  header?: DocxBlock[];
  footer?: DocxBlock[];
  /** 아래 셋은 옛 Rust 가 안 준다 — ipc.docxRead 가 [] 로 채운다 */
  footnotes: DocxNote[];
  endnotes: DocxNote[];
  charts: OfficeChart[];
  /** 아래 둘은 작업 트리 파일일 때만(커밋 보기는 없다) — `<mtime_ms>:<len>` */
  fileStamp?: string;
  /** 문단 at 의 기준 부품 경로 — 본문 · 표 칸 · 글상자는 body */
  parts?: { body: string; header?: string; footer?: string; footnotes?: string; endnotes?: string };
}

// ── pptx 보기(DOCS/office-viewer-design.md「③ PowerPoint 보기」) — Rust `pptx_read` 와 필드를 같이 맞춘다. 길이 px · 글자 pt ──

export type PptxFill =
  | { kind: "solid"; color: string }
  | { kind: "gradient"; /** CSS linear-gradient 각도 */ angle: number; stops: { pos: number; color: string }[] }
  | { kind: "image"; part: string; mime: string };

export interface PptxLine {
  color: string;
  width: number;
  dash?: "dash" | "dot";
  headArrow?: boolean;
  tailArrow?: boolean;
}

export type PptxRun =
  | {
      t: "text";
      text: string;
      fontSize: number;
      bold?: boolean;
      italic?: boolean;
      underline?: boolean;
      strike?: boolean;
      color?: string;
      fontName?: string;
      fontNameEa?: string;
      vertAlign?: "super" | "sub";
      link?: string;
    }
  | { t: "break"; fontSize: number };

export interface PptxParagraph {
  runs: PptxRun[];
  align?: "left" | "center" | "right" | "justify";
  marginLeft?: number;
  /** 음수 = 내어쓰기 */
  indent?: number;
  spaceBefore?: number;
  spaceAfter?: number;
  /** 배수(spcPct) */
  lineHeight?: number;
  /** spcPts */
  lineHeightPx?: number;
  bullet?: { text: string; color?: string; font?: string; sizePct?: number };
  /** pt. run 이 없을 때 이 문단 높이를 정하는 글자 크기 */
  emptySize: number;
  /** 문단 주소(PptxSlide.part 기준) — 슬라이드 부품에서 온 문단만(레이아웃 · 마스터 · 노트 글자는 없음 = 고칠 수 없음) */
  at?: number;
}

export interface PptxTextBody {
  anchor: "top" | "middle" | "bottom";
  /** 왼 · 위 · 오른 · 아래 */
  insets: [number, number, number, number];
  wrap: boolean;
  vert?: "vert" | "vert270" | "eaVert";
  paragraphs: PptxParagraph[];
}

export interface PptxCell {
  text: PptxTextBody;
  colSpan?: number;
  rowSpan?: number;
  fill?: string;
  borderTop?: { color: string; width: number };
  borderRight?: { color: string; width: number };
  borderBottom?: { color: string; width: number };
  borderLeft?: { color: string; width: number };
}

interface PptxShapeBox {
  x: number;
  y: number;
  w: number;
  h: number;
  /** 도, 시계 방향 */
  rot?: number;
  flipH?: boolean;
  flipV?: boolean;
}

/** a:outerShdw — px */
export interface PptxShadow {
  dx: number;
  dy: number;
  blur: number;
  color: string;
}

export type PptxShape = PptxShapeBox &
  (
    | {
        type: "shape";
        geom: string;
        path?: string;
        fill?: PptxFill;
        line?: PptxLine;
        text?: PptxTextBody;
        /** a:avLst 의 gd(name → "val N" 의 N 그대로) */
        adj?: Record<string, number>;
        shadow?: PptxShadow;
      }
    | {
        type: "pic";
        part: string;
        /** "" = 못 그리는 형식 */
        mime: string;
        crop?: { l: number; t: number; r: number; b: number };
        shadow?: PptxShadow;
        /** 포스터 그림 + 재생 표시(재생은 못 한다) */
        media?: "video" | "audio";
      }
    | { type: "table"; colWidths: number[]; rows: { height: number; cells: PptxCell[] }[] }
    | { type: "chart"; chart: OfficeChart }
    | { type: "placeholder"; kind: "chart" | "diagram" | "ole" | "media" | "other" }
  );

export interface PptxSlide {
  bg?: PptxFill;
  /** 그리는 순서(뒤가 위) */
  shapes: PptxShape[];
  hidden?: boolean;
  notes?: string;
  /** 슬라이드 부품 경로(예 `ppt/slides/slide3.xml`) — 작업 트리 파일만 */
  part?: string;
}

export interface PptxView {
  width: number;
  height: number;
  slides: PptxSlide[];
  truncated: boolean;
  /** 작업 트리 파일일 때만 */
  fileStamp?: string;
}

/** 프로젝트 로고 — 레포 안에서 찾은 이미지, 없으면 GitHub 소유자 아바타. 못 찾으면 null. */
export interface ProjectLogo {
  /** `data:image/…;base64,…` — 16px로 그려지므로 원본이 작으면 그대로 통과시킨다. */
  dataUri: string;
  /** 출처 표시용 — 레포 상대 경로 또는 `github:<owner>`. */
  source: string;
}

/** 간격 프레임 추출 — Rust `FramesEvent`(video.rs). 종결(done/failed/cancelled)도 이 채널로 온다. */
export type VideoFramesFormat = "jpg" | "png";
export type VideoFramesEvent =
  | { phase: "progress"; percent: number; frames: number; expected: number }
  | { phase: "done"; outRel: string; count: number }
  | { phase: "failed"; message: string }
  | { phase: "cancelled" };
export interface VideoFramesDone {
  outRel: string;
  count: number;
}

export interface VideoExportProgress {
  jobId: string;
  projectId: string;
  percent: number;
  outTimeMs: number;
  speed: string | null;
}

export interface VideoExportFinished {
  jobId: string;
  projectId: string;
  ok: boolean;
  cancelled: boolean;
  error: string | null;
  outRel: string;
}

/** 외부 알림 시크릿 종류 — 키링 계정 키. */
export type NotifySecret = "slack" | "smtp";

export type OpenTarget = "explorer" | "terminal";

// ---- DB 탐색기 (M6 §17) ----
export type DbEngine =
  | "mongodb"
  | "postgres"
  | "mysql"
  | "sqlite"
  | "mssql"
  | "redis";

/** SQL 계열 엔진 — 편집기 언어(sql)·셀 편집·테이블 메타(컬럼/키/인덱스)·실행계획 대상.
 *  mongodb/redis는 비-SQL(문서·키값) — 쿼리 콘솔만 제공. */
export const SQL_ENGINES: DbEngine[] = ["mssql", "postgres", "mysql", "sqlite"];
export function isSqlEngine(e: DbEngine | null | undefined): boolean {
  return !!e && SQL_ENGINES.includes(e);
}
export interface DbConnection {
  id: string;
  name: string;
  engine: DbEngine;
  host: string;
  port: number;
  database: string | null;
  username: string;
  options: string | null;
  readOnly: boolean;
  color: string | null;
}
export interface DbColumn {
  name: string;
  typeName: string | null;
}
export interface DbResult {
  columns: DbColumn[];
  rows: unknown[][];
  rowCount: number;
}

// 오브젝트 탐색기 메타(SQL 엔진)
export interface ColumnInfo {
  name: string;
  typeName: string;
  nullable: boolean;
  pk: boolean;
  identity: boolean;
  hasDefault: boolean;
  /** 저장 크기(바이트, -1 = MAX) — MSSQL 만 */
  maxBytes: number | null;
}
export interface KeyInfo {
  name: string;
  kind: string; // PRIMARY KEY | UNIQUE | FOREIGN KEY
  columns: string[];
  references: string | null;
}
export interface IndexOption {
  name: string;
  value: string;
}
export interface IndexInfo {
  name: string;
  kind: string; // MSSQL: CLUSTERED | NONCLUSTERED …, 그 외: BTREE | GIN …
  unique: boolean;
  primary: boolean;
  /** 키 컬럼(순서대로) — 식을 알 수 없는 엔진의 식 컬럼은 name 이 빈 문자열 */
  columns: { name: string; descending: boolean }[];
  included: string[];
  /** 필터링된(부분) 인덱스의 조건 */
  filter: string | null;
  disabled: boolean;
  sizeBytes: number | null;
  /** 이름은 엔진의 SQL 옵션 이름 그대로 */
  options: IndexOption[];
  /** MSSQL 확장 속성, PG·MySQL 인덱스 주석 */
  properties: IndexOption[];
  /** 다시 만드는 문장 — 만들 수 없는 종류면 null */
  script: string | null;
}
/** 리프 수준 조각화(MSSQL) — 파티션이 여럿이면 페이지 수로 가중 평균 */
export interface IndexFragmentation {
  fragmentationPct: number;
  pageFullnessPct: number | null;
  pages: number;
  depth: number;
  rows: number | null;
  ghostRows: number | null;
}
export interface ConstraintInfo {
  name: string;
  kind: string; // CHECK | DEFAULT
  column: string | null;
  definition: string;
}
export interface TriggerInfo {
  name: string;
  events: string; // "INSERT, UPDATE"
  disabled: boolean;
}
export interface TableMeta {
  columns: ColumnInfo[];
  keys: KeyInfo[];
  indexes: IndexInfo[];
  constraints: ConstraintInfo[];
  triggers: TriggerInfo[];
}
/** 결과 그리드 편집 대상 — `key`가 비어 있으면 편집 불가(이유는 `refusal`). `table`은 행 추가에도 쓴다. */
export interface DbEditTarget {
  table: string | null;
  key: string[];
  refusal: string | null;
}
/** 행을 겨냥하는 키 값 / 바꿀 값 — Rust `PkCell`. */
export interface DbCellValue {
  col: string;
  value: unknown;
}
export interface ProcParam {
  name: string;
  typeName: string;
  output: boolean;
  hasDefault: boolean;
}

// ---- 프로젝트 메모 (프로젝트당 여러 개) ----
export interface Memo {
  id: string;
  text: string;
  createdAt: string;
  updatedAt: string;
  /** 카테고리 이름 그 자체. 없으면(미분류) 키가 아예 오지 않는다 — Rust `skip_serializing_if`. */
  category?: string;
  /** 즐겨찾기. 꺼져 있으면 키가 아예 오지 않는다 — Rust `skip_serializing_if`. */
  favorite?: boolean;
}
export type NotesMap = Record<string, Memo[]>;
/** 카테고리 이름 길이 상한 — Rust `MEMO_CATEGORY_MAX_CHARS`(commands/notes.rs)와 같은 값. */
export const MEMO_CATEGORY_MAX_CHARS = 30;

// ---- 할 일 (전역 목록 하나, commands/todos.rs) ----
export interface Todo {
  id: string;
  text: string;
  /** RFC3339 UTC */
  createdAt: string;
  /** 완료 시각(RFC3339 UTC). 미완료면 키가 아예 오지 않는다. */
  doneAt?: string;
}
/** 전역 메모(프로젝트 무관)를 담는 예약 키 — 프로젝트 id는 UUIDv4라 절대 충돌하지 않는다. */
export const GLOBAL_NOTES_ID = "__global__";

// ---- 타이틀바 시스템 모니터 ----
export interface SysMetrics {
  cpu: number; // 0-100
  gpu: number | null; // PDH 미지원 시 null
  ram: number;
  storage: number;
  ramUsed: number; // bytes
  ramTotal: number;
  storageUsed: number;
  storageTotal: number;
  storageMount: string; // 실제 측정한 볼륨의 마운트 지점("C:\\", "/"). 못 찾으면 ""
}

// ---- 리소스 모니터 팝업 (sys_process_snapshot, 태스크 05) ----
export interface ProcessSample {
  pid: number;
  name: string; // 실행 파일명 (Windows "chrome.exe", macOS "Google Chrome Helper" 등)
  cpu: number; // 0-100 — 코어수로 나눈 전역 스케일
  ram: number; // bytes
  gpu: number | null; // Windows PDH 3D 엔진 pid 집계, 그 외/비대상 null
  groupCount: number | null; // 프로그램별 합산 행이면 묶인 프로세스 수
  exePath?: string; // exe 절대경로 — 아이콘 키·파일 위치 열기. 미해결이면 생략
  diskBps?: number; // 디스크 read+write 바이트/초. 측정 불가면 생략
  groupPids?: number[]; // 그룹 모드에서 묶인 멤버 pid 전체(작업 끝내기 대상)
}
export interface ProcessSnapshot {
  totals: SysMetrics; // 팝업 헤더 게이지 — 별도 sys_metrics 호출 불필요(배치)
  processes: ProcessSample[]; // 정렬·Top-N 절단 완료
  totalCount: number; // 절단 전 행 수 ("… 외 N개")
}
export type ProcSortKey = "cpu" | "ram" | "gpu" | "disk";

// ---- 디스크 용량 분석 (disk_scan.rs — DOCS/disk-usage-analyzer-design.md) ----
export type DiskScanPhase = "idle" | "scanning" | "done" | "cancelled" | "error";
/** mft = Windows NTFS 볼륨 루트의 MFT 직독(관리자 권한) — 실패하면 스캔 중에 walk 로 바뀐다. */
export type DiskScanMethod = "walk" | "mft";
/** disk_scan_status 응답 + 스캔 진행 Channel 메시지 공용. */
export interface DiskScanStatus {
  phase: DiskScanPhase;
  method: DiskScanMethod;
  root: string | null;
  bytes: number;
  alloc: number; // 디스크 할당 크기 합(압축·스파스 실측 — §2.2)
  files: number;
  dirs: number;
  skipped: number; // 권한 거부 등으로 못 들어간 폴더 수
  elapsedMs: number;
  done: boolean; // Channel 마지막 메시지 판별
  error: string | null;
}
export interface DiskDirRow {
  name: string;
  bytes: number; // 하위 전체 합산(스캔 캐시)
  alloc: number;
  files: number;
  dirs: number;
  modified: number | null; // epoch ms
}
export interface DiskFileRow {
  name: string;
  bytes: number;
  alloc: number;
  modified: number | null;
}
/** 트리맵 노드 — 자식은 상위 24개, 나머지는 otherBytes("기타"), 직속 파일은 ownBytes. */
export interface DiskTreemapNode {
  name: string;
  rel: string; // 스캔 루트 기준 — 드릴다운·탐색기 열기
  bytes: number;
  ownBytes: number;
  ownFiles: number;
  otherBytes: number;
  children: DiskTreemapNode[];
}
export interface DiskListing {
  bytes: number; // 이 폴더 합산(부모 % 계산용)
  dirs: DiskDirRow[]; // bytes 내림차순 정렬 완료
  files: DiskFileRow[]; // live read_dir, 1000 캡
  truncatedFiles: number; // "외 N개"
}
export interface DiskTopFile {
  path: string;
  bytes: number;
  modified: number | null;
}
export interface DiskRoot {
  mount: string;
  total: number;
  available: number;
}
/** disk_delete_entry — 휴지통(기본) / 영구 삭제(공간이 바로 는다). */
export type DiskDeleteMode = "trash" | "permanent";
export interface DiskDeleteResult {
  bytes: number; // 지운(옮긴) 크기
  status: DiskScanStatus; // 트리를 고친 뒤의 스캔 요약
}
/** disk_open_grant — 디스크 탭 "열기"가 울타리를 넓힌 부모 폴더(실제 경로)와 파일 이름. */
export interface DiskOpenGrant {
  dir: string;
  name: string;
}
/** 작업 끝내기 결과 — 종료 성공 수 + 실패(권한 부족) pid + 자기보호로 건너뛴 pid. */
export interface KillOutcome {
  killed: number;
  failed: number[];
  skipped: number[]; // 앱 자신·앱 번들 안 프로세스 — 시도조차 하지 않음
}

// ---- 시스템 정보 (sys_info_static — DOCS/task/31-sysmon-system-info.md §3.2) ----
// 전 필드가 Rust 구조체와 camelCase 1:1. 못 구한 항목은 null(플랫폼별로 다르다) —
// 이유는 SystemInfo.notes에 문장으로 담기고, 뷰가 "정보 없음" 툴팁에 쓴다.
export interface OsInfo {
  name: string;
  version: string;
  build: string;
  kernel: string;
  arch: string;
  hostName: string;
  bootTimeMs: number;
  uptimeSecs: number;
  installDate: string | null;
  userName: string | null;
}
export interface CpuInfo {
  brand: string;
  vendor: string;
  physicalCores: number | null;
  logicalCores: number;
  baseMhz: number | null;
  maxMhz: number | null;
  currentMhzAvg: number | null;
  cacheL1Kb: number | null;
  cacheL2Kb: number | null;
  cacheL3Kb: number | null;
}
export interface MemoryModule {
  slot: string;
  capacityBytes: number;
  speedMhz: number | null;
  manufacturer: string | null;
  partNumber: string | null;
}
export interface MemoryInfo {
  totalBytes: number;
  swapTotalBytes: number;
  modules: MemoryModule[]; // 슬롯별 물리 모듈 — Windows(CIM)만. 그 외는 빈 배열
}
export interface GpuInfo {
  name: string;
  driverVersion: string | null;
  driverDate: string | null;
  vramBytes: number | null;
  isDiscrete: boolean | null;
}
export interface BoardInfo {
  manufacturer: string;
  product: string;
  biosVendor: string;
  biosVersion: string;
  biosDate: string;
}
export interface VolumeInfo {
  name: string;
  mount: string;
  fs: string;
  kind: "ssd" | "hdd" | "unknown";
  totalBytes: number;
  availableBytes: number;
  removable: boolean;
}
export interface AppInfo {
  version: string;
  tauriVersion: string;
  webviewVersion: string;
  buildProfile: "debug" | "release";
}
// ---- 리소스 모니터 PC 관리 타입 (pc_care/*.rs ↔ DOCS/pc-care-design.md §4) ----
// ── pc_care types: health ──
export type DiskHealthStatus = "ok" | "warning" | "critical" | "unknown";
export interface DiskHealth {
  index: number;
  model: string;
  serial: string | null;
  bus: string;
  sizeBytes: number | null;
  kind: "nvme" | "ata" | "other";
  status: DiskHealthStatus;
  temperatureC: number | null;
  percentageUsed: number | null;
  availableSparePct: number | null;
  availableSpareThresholdPct: number | null;
  powerOnHours: number | null;
  powerCycles: number | null;
  unsafeShutdowns: number | null;
  mediaErrors: number | null;
  errorLogEntries: number | null;
  dataReadBytes: number | null;
  dataWrittenBytes: number | null;
  criticalWarning: number | null;
  unreadableReason: string | null;
}
export interface GpuTemperature {
  name: string;
  temperatureC: number | null;
  source: string;
}
export interface GpuTemperatures {
  supported: boolean;
  unsupportedReason: string | null;
  gpus: GpuTemperature[];
}
export interface CpuTemperature {
  temperatureC: number | null;
  source: string | null;
  unavailableReason: string | null;
}
export type CrashKind = "bugcheck" | "unexpectedShutdown" | "kernelPanic";
export interface CrashEvent {
  timeMs: number;
  kind: CrashKind;
  code: string | null;
  detail: string | null;
}
export interface CrashHistory {
  supported: boolean;
  unsupportedReason: string | null;
  events: CrashEvent[];
}
// ── pc_care types: startup ──
export type StartupScope = "user" | "machine";
export interface StartupItem {
  id: string;
  name: string;
  command: string;
  location: string;
  scope: StartupScope;
  enabled: boolean;
  publisher: string | null;
  exePath: string | null;
}
export interface StartupList {
  items: StartupItem[];
  unreadable: string[];
}
export type ScheduledTaskState = "ready" | "running" | "disabled" | "queued" | "unknown";
export interface ScheduledTask {
  path: string;
  name: string;
  enabled: boolean;
  state: ScheduledTaskState;
  lastRunMs: number | null;
  nextRunMs: number | null;
  lastResult: number | null;
  /** 결과 코드의 뜻 — 시스템이 모르는 코드면 null */
  lastResultText: string | null;
  /** 실행 조건 하나에 한 줄 */
  triggers: string[];
  author: string | null;
  command: string | null;
  canToggle: boolean;
  canRun: boolean;
}
export interface ScheduledTaskList {
  tasks: ScheduledTask[];
  unreadable: string[];
}
// ── pc_care types: services ──
export type ServiceState = "running" | "stopped" | "startPending" | "stopPending" | "paused" | "unknown";
export type ServiceStartType = "auto" | "autoDelayed" | "manual" | "disabled" | "boot" | "system" | "unknown";
export type ServiceAction = "start" | "stop" | "restart";
export type ServiceStartTypeChoice = "auto" | "manual" | "disabled";
export interface ServiceInfo {
  name: string;
  displayName: string;
  description: string | null;
  state: ServiceState;
  startType: ServiceStartType;
  pid: number | null;
  binaryPath: string | null;
  isMicrosoft: boolean;
  canStop: boolean;
}
/** 일괄 제어의 서비스 하나 결과 — error 가 null 이면 성공. */
export interface ServiceControlOutcome {
  name: string;
  error: IpcError | null;
}
export interface ServicesList {
  services: ServiceInfo[];
  hiddenMicrosoft: number;
  filtersMicrosoft: boolean;
  controlSupported: boolean;
  unsupportedReason: string | null;
}
// ── pc_care types: programs ──
export type InstalledAppCategory = "security" | "finance" | "other";
export interface InstalledApp {
  /** 불투명 값 — 제거 명령은 Rust 가 이 id 로 레지스트리를 다시 읽는다. */
  id: string;
  name: string;
  publisher: string | null;
  version: string | null;
  /** 날짜뿐이라 UTC 자정 — UTC 로 그린다. */
  installDateMs: number | null;
  sizeBytes: number | null;
  location: string | null;
  category: InstalledAppCategory;
  scope: "user" | "machine";
  canUninstall: boolean;
  /** Linux 전용 — 앱이 지우지 않고 사용자가 칠 명령. */
  uninstallCommand: string | null;
}
export interface ActiveXControl {
  clsid: string;
  name: string;
  version: string | null;
  codebase: string | null;
  files: string[];
  lastUsedMs: number | null;
}
export interface ActiveXList {
  supported: boolean;
  unsupportedReason: string | null;
  controls: ActiveXControl[];
}
// ── pc_care types: network (pc_care/net_connections.rs) ──
export type NetProtocol = "tcp" | "udp";
export type NetTcpState =
  | "closed" | "listen" | "synSent" | "synReceived" | "established" | "finWait1"
  | "finWait2" | "closeWait" | "closing" | "lastAck" | "timeWait" | "deleteTcb";
export interface NetConnection {
  protocol: NetProtocol;
  ipVersion: 4 | 6;
  localAddr: string;
  localPort: number;
  remoteAddr: string | null; // UDP 는 대개 null
  remotePort: number | null;
  state: NetTcpState | null; // UDP 는 null
  pid: number | null; // 권한이 없어 주인을 못 본 소켓(Linux · macOS 남의 프로세스)은 null
  processName: string | null;
  module: string | null; // Windows 소유 모듈 — svchost 면 서비스 이름
  createdMs: number | null; // Windows 만
  bytesSent: number | null; // 무엇부터 셌는지는 snapshot.traffic — 모르면 null
  bytesRecv: number | null;
}
/** 바이트 열의 기준(pc_care/net_traffic.rs) — Windows 는 수집을 켠 뒤부터, Linux · macOS 는 연결이 생긴 뒤부터. */
export type NetTraffic = "off" | "sinceCollectorStart" | "sinceConnectionStart";
export interface NetConnectionsSnapshot {
  connections: NetConnection[];
  closeSupported: boolean; // macOS 는 false
  note: string | null; // 목록이 일부일 때 이유
  traffic: NetTraffic;
  trafficStartable: boolean; // Windows 에서 수집이 꺼져 있을 때만 true
  trafficError: string | null;
}
export interface NetHostName {
  addr: string;
  host: string | null; // 이름 없음(PTR 없음 · 조회 실패)
  pending: boolean; // 3초 안에 못 풀었다 — 다음에 다시 물으면 캐시에서 온다
}
export interface NetWhois {
  server: string; // 마지막으로 답한 서버
  text: string;
}

// ── pc_care types: tools ──
/** 파일 잠금 찾기 한 행(file_locks.rs FileLocker). reason 은 백엔드가 현재 언어로 만든 문장. */
export interface FileLocker {
  pid: number;
  name: string;
  exePath: string | null;
  reason: string;
}
export interface FileLockReport {
  lockers: FileLocker[];
  truncated: boolean; // 폴더 안 파일이 상한(2,000개)을 넘어 일부만 확인
  notes: string[]; // 확인하지 못한 부분의 사유(권한 없는 프로세스 등)
}
export type CleanupKind = "temp" | "recycleBin" | "crashDumps" | "devCache" | "thumbnail";
export interface CleanupCandidate {
  id: string;
  label: string;
  path: string | null; // Windows 휴지통은 null(셸 API)
  bytes: number;
  files: number;
  kind: CleanupKind;
  note: string | null;
}
export interface CleanupResult {
  freedBytes: number;
  deletedFiles: number;
  skippedFiles: number;
}
/** 시스템 정보의 네트워크 어댑터(sysinfo_static.rs NetworkInfo). */
export interface NetworkInfo {
  name: string;
  mac: string | null;
  ipv4: string[];
  ipv6: string[];
  rxBytes: number;
  txBytes: number;
}

export interface SystemInfo {
  collectedAtMs: number;
  os: OsInfo;
  cpu: CpuInfo;
  memory: MemoryInfo;
  gpus: GpuInfo[];
  board: BoardInfo | null;
  volumes: VolumeInfo[];
  networks: NetworkInfo[];
  app: AppInfo;
  notes: string[]; // 수집 실패 항목 사유("CIM: 시간 초과" 등)
}

// ---- 에이전트 계정 사용량(rate_limits) — 하단 상태바 ----
export interface UsageWindow {
  key: string; // five_hour / seven_day / seven_day_opus …
  usedPercentage: number;
  resetsAt: number | null; // epoch초 — 리셋까지 시간 계산용
}
export interface AgentUsage {
  windows: UsageWindow[];
  updatedAt: number; // 마지막으로 받은 epoch초 (오래되면 숨김)
}

// ---- Claude·Codex 세션 기록(claude_sessions.rs·codex_sessions.rs · DOCS/task/77) ----
// 선택 필드는 Rust Option — 직렬화 설정에 따라 빠지거나 null 로 오므로 둘 다 받는다.
export interface AgentSession {
  id: string;
  agent: SessionAgent;
  /** `~/.claude/projects` 아래 인코딩된 폴더 이름 — 상세·위치 열기의 경로 성분. Codex 는 빈 문자열. */
  projectDir: string;
  title?: string | null;
  cwd?: string | null;
  gitBranch?: string | null;
  model?: string | null;
  version?: string | null;
  firstPrompt?: string | null; // ≤300자
  lastPrompt?: string | null; // ≤300자
  lastAgentText?: string | null; // ≤400자
  messageCount: number;
  humanPromptCount: number;
  subagentCount: number;
  startedAtMs?: number | null;
  updatedAtMs: number; // 파일 mtime
  sizeBytes: number;
}
export interface AgentSessionList {
  sessions: AgentSession[];
  scannedFiles: number;
  scannedAtMs: number;
}
export interface AgentSessionTurn {
  role: "user" | "assistant";
  text: string; // ≤1500자
  timestampMs?: number | null;
}
export interface AgentSessionDetail {
  firstPrompt: string; // ≤4000자
  recent: AgentSessionTurn[]; // 끝에서 텍스트 있는 대화 8개, 오래된 것부터
  cwd?: string | null;
  gitBranch?: string | null;
  accountUuid?: string | null;
  subagents: { id: string; description?: string | null }[];
  /** 작업 경로가 지금도 폴더로 있는가 — 없으면 이어서 열어도 cd 가 실패한다(이어서 버튼을 막는다). */
  cwdExists: boolean;
}

// ---- 세션 내용 검색(session_search/ · DOCS/session-search-design.md) ----
export interface SessionSearchHit {
  agent: SessionAgent;
  sessionId: string;
  projectDir: string; // Codex 는 빈 문자열
  turnNo: number;
  tsMs: number | null;
  /** 프롬프트 앞 600자 + "\n" + 그 턴의 마지막 답 앞 1,800자. */
  answerText: string;
  /** 그 세션의 작업 경로(색인할 때 적어 둔 값) — 원본이 없어도 범위(이 프로젝트 · 등록 프로젝트)를 가른다. 모르면 null. */
  cwd: string | null;
  /** 원본 기록 파일이 디스크에서 사라졌다(Claude Code 가 오래된 기록을 지운다) — 이어서 열 수 없다. */
  sourceMissing: boolean;
  /** 식별자 길에서 왜 걸렸는지 — 넓은 본문(도구 입력·중간 답) 속 질의 식별자 앞뒤 100자. answerText 에 없는 일치를 보여 준다. */
  matchSnippet?: string;
  /** 세션 분석(§13)의 중요도 0~10. 아직 분석 안 했거나 건너뛴 턴은 null. */
  importance: number | null;
  /** 세션 분석이 뽑은 사실(최대 3개). 분석 전이면 빈 배열. */
  facts: SessionFact[];
}
export interface SessionFact {
  key: string;
  value: string;
}
/** 어느 길로 찾았나 — 식별자 질의는 넓은 본문, 그 밖은 좁은 본문 BM25(설계 §5). 뜻 검색은 별도 커맨드(sessionSearchSemanticQuery)다. */
export type SessionSearchRoute = "identifier" | "keyword";
export interface SessionSearchResult {
  hits: SessionSearchHit[];
  route: SessionSearchRoute;
  /** 색인 갱신이 도는 중이면 진행률(파일 수), 아니면 null. */
  indexing: { done: number; total: number } | null;
}
/** 뜻 검색 결과 — 키워드 결과를 먼저 보여 주고 이것이 오면 앞에 얹는다(서버 첫 기동 2.3~3.5초). */
export interface SessionSemanticResult {
  /** 코사인 상위 순. matchSnippet 은 없다. */
  hits: SessionSearchHit[];
  /** 아직 임베딩 안 된 턴이 남아 있으면 진행률(턴 수), 다 했으면 null. */
  embedding: { done: number; total: number } | null;
}
export interface SessionSearchStatus {
  turns: number;
  files: number;
  indexing: boolean;
  dbBytes: number;
  /** 지금 모델로 임베딩이 있는 턴 수. */
  embeddedTurns: number;
  /** 뜻 검색 스위치 = 모델 파일의 존재(설정 키 없음). */
  modelInstalled: boolean;
  modelBytes: number | null;
  /** 임베딩 채우기가 도는 중인가. */
  embedding: boolean;
  /** 마지막 채우기가 서버를 못 써서 멈춘 사유(메모리 부족 · 런타임 없음 등). */
  embedError: string | null;
  /** 설정 sessionAnalysis(저장된 값). */
  analysisEnabled: boolean;
  /** 세션 분석이 도는 중인가. */
  analyzing: boolean;
  /** 지금 분석 규칙으로 처리한 턴 수(건너뜀 포함). */
  analyzedTurns: number;
  /** 마지막 분석이 LLM 을 못 써서 멈춘 사유(모델 없음 · 메모리 부족 · 서버 거절 등). */
  analysisError: string | null;
}

// ---- 재시작 뒤 Claude·Codex 세션 이어서 열기(claude_resume.rs · DOCS/task/78) ----
/** 세션을 기록·재개하는 에이전트 — Rust `SessionAgent`. */
export type SessionAgent = "claude" | "codex";

// 지난 실행에서 그 터미널(termId = paneId)에 떠 있던 세션. cwd = 에이전트를 띄운 위치.
export interface AgentResumeRec {
  sessionId: string;
  agent: SessionAgent;
  cwd: string;
  name?: string | null;
  updatedAtMs: number;
}

// 터미널에서 지금 도는 에이전트의 모델·effort(claude_term_model.rs) — 칸 헤더 칩.
export interface AgentTermModel {
  agent: SessionAgent;
  model: string;
  modelId: string;
  /** low…max. 외부(Claude 전사·Codex rollout) 값이라 유니온으로 좁히지 않는다. */
  effort?: string;
  /** effort 와 따로 — high 에서도 켜져 있을 수 있다. Codex 는 늘 false. */
  ultracode: boolean;
}

// ---- 에이전트 채팅 보기(agent_chat.rs · DOCS/agent-chat-view-design.md §7) ----
export interface AgentChatCursor {
  sessionId: string;
  offset: number;
}
export interface AgentChatQuestion {
  question: string;
  /** Codex 의 비동기 질문에는 없다(빈 글). */
  header: string;
  multiSelect: boolean;
  options: { label: string; description: string }[];
  /** 보기마다 미리보기 그림이 딸렸다 — 터미널에서만 답한다. */
  hasPreview: boolean;
}
export interface AgentChatFileEdit {
  path: string;
  /** 자르기 전의 줄 수. */
  added: number;
  removed: number;
  /** 줄은 ` ` · `-` · `+` 로 시작한다. */
  hunks: { oldStart: number; newStart: number; lines: string[] }[];
  /** 길어서 앞부분만 왔다. */
  cut: boolean;
}
export type AgentChatItem =
  | { kind: "userPrompt"; id: string; text: string; atMs: number | null }
  | { kind: "agentReply"; id: string; markdown: string; atMs: number | null }
  | { kind: "toolCall"; id: string; callId: string; name: string; summary: string; atMs: number | null; questions?: AgentChatQuestion[] }
  | {
      kind: "toolOutcome";
      id: string;
      callId: string;
      failed: boolean;
      preview: string;
      edits?: AgentChatFileEdit[];
      /** 질문 → 고른 답. */
      answers?: Record<string, string>;
    }
  | { kind: "chatNotice"; id: string; notice: "compacted" | "interrupted" | "apiError"; text: string };
export interface AgentChatFiles {
  /** 에이전트가 일하는 폴더 기준, `/` 구분. */
  files: string[];
  truncated: boolean;
}
/** `/` 목록의 한 줄 — `name` 은 앞의 `/` 없이. */
export interface AgentChatCommand {
  name: string;
  description: string;
}
/** 채팅으로 볼 수 있는 터미널 — `ambiguous` 는 같은 폴더에 Codex 가 여럿이라 어느 대화인지 모른다. */
export type AgentChatTermAgent = "ready" | "ambiguous";
/** `unknown` = 상태를 말해 주는 파일이 없다(Codex · 옛 Claude) — 화면으로 판정한다. */
export type AgentChatState = "idle" | "busy" | "waiting" | "unknown";
export type AgentChatRead =
  | { kind: "noAgent" }
  | { kind: "ambiguous" }
  | {
      kind: "page";
      agent: SessionAgent;
      state: AgentChatState;
      items: AgentChatItem[];
      cursor: AgentChatCursor;
      olderFrom: number | null;
      reset: boolean;
    };

// ---- 코드 지도(commands/code_map.rs · DOCS/code-map-design.md §5) ----
// 합계 · 단계 · 정렬은 Rust 가 한다 — 프런트는 배치(squarify)와 "바뀐 곳만" 거르기만 한다.
export type CodeMapSource =
  | { kind: "worktree" }
  | { kind: "commit"; sha: string }
  | { kind: "session"; agent: SessionAgent; projectDir: string; id: string }
  | { kind: "churn"; days: number };
/** 색 · "바뀐 곳만"의 넓이가 무엇 기준인가 — 세션 · 최근 변경은 고친 횟수다. */
export type CodeMapMetric = "lines" | "touches";
export interface CodeMapNode {
  /** 경로 성분(합친 폴더는 "a/b"). 루트는 "". */
  name: string;
  isDir: boolean;
  /** 전체 지도의 넓이(바이트, 이진 · 서브모듈은 고정값). 폴더는 합. */
  weight: number;
  added: number;
  deleted: number;
  touches: number;
  /** 파일은 0 또는 1, 폴더는 합. */
  changedFiles: number;
  /** 0..=4. 폴더는 자식 중 최대. */
  level: number;
  binary: boolean;
  /** 지금은 없는 파일(지운 파일 · 옛 커밋의 사라진 경로). */
  missing: boolean;
  /** 넓이 내림차순. 파일은 빈 배열. */
  children: CodeMapNode[];
}
export interface CodeMapScan {
  /** 짧은 sha. 빈 저장소면 null. */
  head: string | null;
  metric: CodeMapMetric;
  root: CodeMapNode;
  /** 세션: 저장소 밖 경로(앞 50개). */
  offMapPaths: string[];
  offMapCount: number;
  /** 최근 변경: 읽은 커밋 수. */
  commitCount: number;
  /** 최근 변경: 3,000 커밋에서 잘림. */
  truncated: boolean;
}

// ---- 파일 트리 ----
export interface DirEntry {
  name: string;
  isDir: boolean;
  isIgnored: boolean; // .gitignore 무시 (.git 포함)
}

export interface ProjectRoot {
  projectId: string;
  entries: DirEntry[];
  error: string | null;
}

/** 배치 폴더 나열(commands/tree.rs list_dirs) — 확장 상태 워밍용. */
export interface DirListing {
  relPath: string;
  entries: DirEntry[];
}

/** `tree_files_by_ext` 결과 한 줄 — path는 트리 행과 같은 `/` 상대 경로, mtimeMs 0 = 시각 모름. */
export interface TreeKindFile {
  path: string;
  size: number;
  mtimeMs: number;
}

export interface TreeKindFileList {
  /** listExts에 든 파일만, 경로순. */
  files: TreeKindFile[];
  /** countExts(+listExts)의 확장자별 개수(소문자 키) — 탭 개수 표시용. */
  counts: Record<string, number>;
  /** 걷기 상한에 걸렸다 — 목록도 개수도 전부가 아니다. */
  truncated: boolean;
  /** 목록만 상한(5천)에 걸렸다 — 개수는 정확하다. */
  filesTruncated: boolean;
}

/** Quick Open 파일 목록 (commands/tree.rs list_repo_files). */
export interface RepoFileList {
  projectId: string;
  files: string[]; // 저장소 루트 기준 상대 경로(forward-slash)
  truncated: boolean;
  error: string | null;
}

export interface GitCheck {
  found: boolean;
  version: string | null;
  path: string | null;
  reason: string | null;
  /** git 이 없을 때 Linux 배포판에 맞는 설치 명령(commands/check.rs). 다른 OS · 모르는 배포판은 null. */
  installHint: string | null;
}

// ---- Rust target 용량 관리 (commands/disk.rs) ----
export interface TargetSize {
  projectId: string;
  isRust: boolean; // Cargo.toml 존재 → 사이드바에 용량 표시
  bytes: number; // 모든 cargo target 디렉토리 합산
  targetCount: number; // 청소 대상 디렉토리 수
  paths: string[]; // 삭제될 정확한 절대 경로 (확인 다이얼로그 표시용)
}

export interface CleanResult {
  freedBytes: number;
  removed: number;
}

/** 프로젝트 폴더 전체 용량 (commands/disk.rs get_project_sizes). */
export interface ProjectSize {
  projectId: string;
  bytes: number;
  error: string | null; // 경로 소실 등 — 있으면 배지 숨김
}

/** 로그/크래시 상태 (commands/diagnostics.rs). */
export interface LogStatus {
  logDir: string;
  panicLogBytes: number;
  lastCrashAt: string | null; // panic.log 최종 수정 시각(RFC3339)
}

// ---- 헬스 조기경보 (health/) ----
export type HealthLevel = "ok" | "notice" | "warn" | "danger";

export interface HealthSample {
  anchorFullAvg10: number; // 메모리 압박 %(oomd 판정 입력)
  anchorSomeAvg10: number;
  killThreshold: number; // OS가 강제 종료하는 압박 % (기본 50)
  victimShare: number; // 0~1, 1에 가까울수록 종료 대상 1순위
  scopeMemBytes: number;
  scopeMemPct: number;
  // 앱에 딸린 살아있는 프로세스 수. 평상시 수준은 플랫폼마다 다르다 — Windows는 Claude 세션
  // 하나가 자손 15~35개를 달고 있어 세션 8개면 200을 넘는다(임계는 Rust `health::T_PROCS`).
  scopeProcs: number;
  memAvailablePct: number;
  swapUsedPct: number;
  available: boolean; // false면 이 플랫폼에서 신호를 못 읽음 → 경보 비활성
  /**
   * 앱 자체(gitpervisor.exe + 트리 안의 msedgewebview2.exe 전부)의 private 합.
   * scopeMemBytes에서 이걸 빼면 사용자가 터미널에서 띄운 프로그램 몫이 나온다 —
   * "앱 메모리 2GB"만 보면 어느 쪽을 줄여야 할지 알 수 없어서 나눠 담는다.
   * 옛 session.json에는 없다(Windows 전용, 비Windows는 0) → optional.
   */
  scopeCoreBytes?: number;
  /** private 큰 순 상위 8개(health/probe.rs). 옛 기록에는 없다. */
  top?: TopProc[];
}

/** 트리 안에서 메모리를 많이 쥔 프로세스 한 줄. */
export interface TopProc {
  name: string;
  pid: number;
  bytes: number;
}

// ---- 화면 캡쳐 (commands/capture.rs) ----

export interface CaptureSession {
  id: string;
  /** 프리즈 프레임의 실제 픽셀 크기(모니터 물리 해상도). 좌표 환산의 분모다. */
  width: number;
  height: number;
  /** 표시 **전용** JPEG data URL. 최종 결과물은 여기서 뜨지 않는다(원본은 Rust에 남는다). */
  preview: string;
  /** 고른 영역을 어디에 쓰나 — 정지 캡쳐 또는 화면 녹화(commands/record.rs). 선택 UI 는 같다. */
  mode: "capture" | "record";
}

/** 녹화 시작 결과(commands/record.rs `RecordStarted`). */
export interface RecordStarted {
  width: number;
  height: number;
  /** GPU 인코더를 못 써 CPU 로 녹화한다(30fps) — 바에 표시한다. */
  cpu: boolean;
  /** 이만큼 센 뒤 녹화가 실제로 시작된다(0 = 바로). 그동안 record://progress 는 오지 않는다. */
  countdownSecs: number;
  /** 오디오 장치를 함께 녹음한다(설정 recordAudioDevice). */
  audio: boolean;
}

/** 녹화 진행 이벤트 `record://progress` — 500ms 마다. 경과 시간은 일시정지한 시간을 뺀 값. */
export interface RecordProgress {
  elapsedMs: number;
  bytes: number;
  paused: boolean;
}

/** OS 기본 저장 폴더(설정 칸의 placeholder) — 못 찾으면 null. */
export interface RecordDefaultDirs {
  screenshots: string | null;
  recordings: string | null;
}

/** 녹화 저장 이벤트 `record://saved`. */
export interface RecordSaved {
  path: string;
  fileName: string;
  reason: "user" | "maxDuration" | "maxSize" | "diskLow" | "exited";
  /** ffmpeg 가 정상 종료하지 않았다 — 파일은 남겼지만 재생되지 않을 수 있다. */
  broken: boolean;
  detail: string;
}

/** 잘라낼 영역 — 프레임 버퍼 로컬 픽셀. 가상 데스크톱 좌표가 아니다(음수 원점·혼합 DPI 회피). */
export interface CaptureRect {
  x: number;
  y: number;
  w: number;
  h: number;
}

export interface HealthSnapshot {
  level: HealthLevel;
  sample: HealthSample;
  reasons: string[]; // 이 레벨이 된 이유(사용자에게 그대로 보여준다)
}

/** health://level 이벤트 페이로드 — 레벨이 바뀔 때만 발행된다. */
export interface HealthTransition extends HealthSnapshot {
  prev: HealthLevel;
}

export interface PrevSessionRecord {
  pid: number;
  version: string;
  startedAt: string;
  updatedAt: string;
  cleanExit: boolean;
  level: HealthLevel;
  last: HealthSample;
}

export interface PrevSession {
  crashed: boolean;
  /** health/session.rs `classify()`의 판정. 우선순위: alloc > panic > crash > power > reboot > oom. */
  verdict: "clean" | "oom" | "panic" | "crash" | "power" | "reboot" | "unknown";
  message: string;
  record: PrevSessionRecord | null;
  /**
   * Windows 이벤트 로그에서 건진 사후 단서 — 이미 한국어 한 줄로 포맷돼 있다.
   * 앱이 흔적 없이 사라지는 경로(할당 실패 abort·강제 종료·전원 차단·WER)는 앱 로그에
   * 아무것도 안 남아 전부 "oom"으로 찍혔다. 구분 근거가 여기밖에 없다.
   */
  osEvents?: string[];
}

// ---- macOS 격리 도구 (commands/quarantine.rs) ----
export interface QuarantinedItem {
  path: string; // 격리 속성이 박힌 실행 파일 절대경로
  name: string; // 파일명 (UI 표시용)
  cask: string; // brew cask 이름 (예: "claude-code")
}

export type ErrorCode =
  | "NOT_A_REPO"
  | "GIT_NOT_FOUND"
  | "DUPLICATE_PROJECT"
  | "NOT_FOUND"
  | "TIMEOUT"
  | "GIT_ERROR"
  | "OP_IN_PROGRESS"
  | "AUTH_FAILED"
  | "IO"
  | "ALREADY_EXISTS"
  // 읽은 뒤 대상이 바뀌었다(외부 변경). ALREADY_EXISTS 와 달리 **재시도 시 스탬프를 빼야** 한다.
  | "CONFLICT"
  // ---- API 클라이언트 (commands/http.rs §4.8) ----
  | "NETWORK"
  | "DNS_FAILURE"
  | "CONNECTION_REFUSED"
  | "TLS_ERROR"
  | "CANCELLED"
  | "INVALID_URL"
  | "TOOL_NOT_FOUND"
  // 같은 자원에 이미 요청이 진행 중 — 로컬 LLM은 한 번에 한 요청만 받는다(error.rs ErrorCode::Busy).
  // 61 번역 카드가 이 코드로 "대기 중"을 표시하고 3초 간격으로 재시도한다.
  | "BUSY"
  // 원본 인코딩으로 표현 못 하는 문자가 있어 저장을 **막았다**(설계 B-K4). 파일은 불변이다.
  // 실패 토스트가 아니라 "UTF-8 로 저장 / 취소" 확인창을 띄우는 것이 이 코드의 계약이다.
  | "UNMAPPABLE"
  // 대본 편집본의 구간이 너무 많은데 ffmpeg가 7 미만이라 그래프 파일을 못 읽는다(태스크 72 §3.6-3).
  | "TOO_MANY_RANGES"
  // 빠른 재생용 사본 리먹서가 이 파일 구조를 다루지 않는다(video_remux.rs) — 실패가 아니라 ffmpeg 경로로 넘기라는 신호다.
  | "UNSUPPORTED"
  // 관리자 권한 필요(리소스 모니터 PC 관리 — DOCS/pc-care-design.md §2). "관리자 권한으로 다시 시도"를 보인다.
  | "PERMISSION_DENIED"
  // 워크트리에 수정·미추적 파일이 있어 git 이 지우기를 거절했다(commands/worktree.rs). 폴더는 그대로다 —
  // "변경을 버리고 지우기"를 묻고 force 로 다시 부른다.
  | "WORKTREE_DIRTY";

// ---- API 클라이언트 전송 계약 (commands/http.rs §4.9 / §5.1) ----
// 백엔드 HttpRequest의 camelCase serde와 1:1 정합. lib/apiclient.ts에서 조립한
// PreparedRequest를 그대로(camelCase) 실어 백엔드 BodyKind/HttpRequest로 역직렬화한다.

/** §5.1 PreparedBody — 백엔드 BodyKind(§4.A.1/§4.9)와 동형의 태그드 유니온. */
export type PreparedBody =
  | { kind: "none" }
  | { kind: "json"; text: string }
  | { kind: "raw"; text: string }
  | { kind: "formUrlencoded"; fields: { key: string; value: string }[] }
  | { kind: "formData"; parts: PreparedMultipartPart[] }
  | { kind: "binary"; base64?: string; filePath?: string; contentType: string | null };

/** 백엔드 MultipartPart(§4.A.2) 미러 — text 파트는 value, file 파트는 filePath. */
export interface PreparedMultipartPart {
  field: string;
  value?: string;
  filePath?: string;
  fileName?: string;
  contentType?: string;
}

/** 백엔드 HttpRequest(§4.9)와 정확히 정합하는 전송 페이로드. */
export interface PreparedRequest {
  method: string; // HttpMethod | 커스텀 — reqwest from_bytes
  url: string;
  query: { key: string; value: string }[]; // 순서/중복 보존
  headers: { name: string; value: string }[]; // 순서/중복 보존
  body: PreparedBody;
  timeoutMs?: number; // 기본 30_000(백엔드)
  followRedirects?: boolean; // 기본 true(백엔드)
  maxRedirects?: number; // 기본 10(백엔드)
  verifyTls?: boolean; // 기본 true(백엔드)
  maxBodyBytes?: number; // 기본 25MB(백엔드)
  allowInsecureRedirect?: boolean; // https→http 다운그레이드 허용(기본 false — §10.3)
}

/** 백엔드 HttpTiming(§4.B.1) 프론트 미러. timingExact=false면 dns/connect/tls는 근사. */
export interface HttpTiming {
  dnsMs: number;
  connectMs: number;
  tlsMs: number;
  ttfbMs: number;
  downloadMs: number;
  totalMs: number;
  timingExact: boolean;
}

/** 백엔드 RedirectHop(§4.B.2) 프론트 미러. */
export interface RedirectHop {
  status: number;
  url: string;
  location: string | null;
}

/** 백엔드 HeaderKv 미러(응답 headers). */
export interface HttpHeaderKv {
  name: string;
  value: string;
}

/** 백엔드 SetCookie(§4.B) 미러. */
export interface HttpSetCookie {
  name: string;
  value: string;
  domain: string | null;
  path: string | null;
  expires: string | null;
  maxAge: number | null;
  httpOnly: boolean;
  secure: boolean;
  sameSite: string | null;
}

/** 백엔드 ResponseBody(§4.B) 미러. */
export interface HttpResponseBody {
  base64: string;
  contentType: string | null;
  size: number;
  truncated: boolean;
}

/** 백엔드 HttpResponse(§4.B) 1:1 — http_request 응답. */
export interface HttpResponse {
  status: number;
  statusText: string;
  httpVersion: string;
  headers: HttpHeaderKv[];
  cookies: HttpSetCookie[];
  timing: HttpTiming;
  body: HttpResponseBody;
  redirects: RedirectHop[];
  remoteAddr: string | null;
  verifyTls: boolean; // 실제 사용된 verifyTls echo — "검증 꺼짐" 경고 배지용(§4.A/§10.4)
}

/** Rust `UpdateApplyEvent`(src-tauri/src/update_apply.rs). */
export type UpdateApplyEvent =
  | { type: "downloadStarted"; total: number | null }
  /** 누적 바이트 */
  | { type: "progress"; downloaded: number }
  /** 설치 프로그램 실행 요청 — 여기서부터 권한(UAC) 창 대기(조용한 경로는 도우미의 결과 대기) */
  | { type: "launchingInstaller" }
  | { type: "installerStarted" };

export interface IpcError {
  code: ErrorCode;
  message: string;
  stderr: string | null;
}

export function isIpcError(e: unknown): e is IpcError {
  return typeof e === "object" && e !== null && "code" in e && "message" in e;
}

export function errorMessage(e: unknown): string {
  if (isIpcError(e)) return e.message;
  return e instanceof Error ? e.message : String(e);
}

/** `FileDiff.encoding`(encoding_rs 정규 이름)의 표시용 이름. 한국 사용자에게 "EUC-KR"은
 *  낯선 표기라 실제로 쓰는 이름(CP949)으로 보여 준다. 저장·재조회에 나가는 값은 언제나
 *  정규 이름 그대로다(이 함수는 화면 전용). */
export function encodingLabel(name: string): string {
  return name === "EUC-KR" ? "CP949" : name;
}

class IpcTimeoutError extends Error {
  constructor(cmd: string) {
    super(messagesFor(currentLocale()).lib.ipcTimeout(cmd));
  }
}

// Windows WebView2에서 페이지 로드 직후 동시 invoke 응답이 드물게 유실된다
// (Rust 커맨드는 완료되지만 JS 프라미스가 영원히 settle되지 않음).
// 유실된 응답은 복구되지 않으므로: 동시성 제한 + 타임아웃 + 재시도로 방어한다.
// 주의: 읽기 전용 커맨드 전제 — M2의 commit/push 등 변경 커맨드에는 자동 재시도 금지.
// 한도는 8 — 너무 낮으면(예: 3) 느린/유실된 커맨드가 슬롯을 잡았을 때 사용자 클릭
// (list_dir 등)이 큐에 갇혀 굶는다. 백엔드는 동시 실행에 문제없다(실측).
const MAX_CONCURRENT = 8;
const INVOKE_TIMEOUT_MS = 8000;
const MAX_ATTEMPTS = 3;

let active = 0;
const waiters: Array<() => void> = [];

interface CallOpts {
  timeoutMs?: number;
  attempts?: number;
  /** background는 큐 맨 뒤에 선다 — 프리페치가 사용자 클릭을 막지 않게 (§12) */
  lane?: "interactive" | "background";
  /** false면 single-flight 합치기를 건너뛴다(슬롯·타임아웃·재시도 규칙은 그대로). */
  dedup?: boolean;
}

// 진행 중인 동일 (cmd+args) 읽기 호출을 1건으로 합친다(single-flight).
// 같은 쿼리가 여러 번(예: react-query 키 흔들림으로 get_statuses 다중 생성) 들어와도
// invoke·슬롯은 1개만 쓴다 — 좀비(유실 응답)가 슬롯을 독점하는 폭주를 구조적으로 차단.
const inflightByKey = new Map<string, Promise<unknown>>();

async function call<T>(
  cmd: string,
  args?: Record<string, unknown>,
  opts: CallOpts = {},
): Promise<T> {
  // 소비 시 파괴되는 결과(워커로 transfer되는 ArrayBuffer) 전용 — 합치면 두 번째 소비자가 빈 버퍼를 받는다.
  if (opts.dedup === false) return runCall<T>(cmd, args, opts);
  const dedupKey = `${cmd}:${JSON.stringify(args ?? {})}`;
  const existing = inflightByKey.get(dedupKey);
  if (existing) return existing as Promise<T>;
  const p = runCall<T>(cmd, args, opts).finally(() =>
    inflightByKey.delete(dedupKey),
  );
  inflightByKey.set(dedupKey, p);
  return p;
}

async function runCall<T>(
  cmd: string,
  args: Record<string, unknown> | undefined,
  opts: CallOpts,
): Promise<T> {
  const {
    timeoutMs = INVOKE_TIMEOUT_MS,
    attempts = MAX_ATTEMPTS,
    lane = "interactive",
  } = opts;

  if (active >= MAX_CONCURRENT) {
    await new Promise<void>((r) =>
      lane === "background" ? waiters.push(r) : waiters.unshift(r),
    );
  }
  active++;
  try {
    for (let attempt = 1; ; attempt++) {
      try {
        return await Promise.race([
          invoke<T>(cmd, args),
          new Promise<never>((_, reject) =>
            setTimeout(() => reject(new IpcTimeoutError(cmd)), timeoutMs),
          ),
        ]);
      } catch (e) {
        if (!(e instanceof IpcTimeoutError) || attempt >= attempts) throw e;
      }
    }
  } finally {
    active--;
    waiters.shift()?.();
  }
}

/// 변경 커맨드 전용: 자동 재시도 금지 (§10 — 중복 실행 위험).
/// 타임아웃은 응답 유실 시 UI가 영원히 멈추는 것만 막는다 — 실제 결과는 상태 재조회가 진실.
async function callMutating<T>(
  cmd: string,
  args: InvokeArgs,
  timeoutMs = 180_000,
  options?: InvokeOptions,
): Promise<T> {
  try {
    return await Promise.race([
      invoke<T>(cmd, args, options),
      new Promise<never>((_, reject) =>
        setTimeout(() => reject(new IpcTimeoutError(cmd)), timeoutMs),
      ),
    ]);
  } catch (e) {
    if (e instanceof IpcTimeoutError) {
      const err: IpcError = {
        code: "TIMEOUT",
        message: messagesFor(currentLocale()).lib.ipcMutatingTimeout(cmd),
        stderr: null,
      };
      throw err;
    }
    throw e;
  }
}

// raw 바이트 응답(`ipc::Response`)은 보통 ArrayBuffer 로 오지만, 커스텀 프로토콜 IPC 가 한 번 실패해 postMessage 로 굳은 창
// (Tauri ipc-protocol.js `customProtocolIpcFailed`)에서는 Rust 가 JSON 숫자 배열로 돌려보낸다(DOCS/TROUBLESHOOTING.md).
function rawResponseBytes(value: ArrayBuffer | number[]): ArrayBuffer {
  return value instanceof ArrayBuffer ? value : new Uint8Array(value).buffer;
}

/** 다운로드 진행 Channel — **호출마다 새로** 만든다. 같은 Channel을 두 번 넘기면 인덱스 카운터가 어긋나
 *  메시지가 조용히 영구 정지한다(CLAUDE.md). */
function progressChannel<T>(onProgress?: (p: T) => void): Channel<string> {
  const ch = new Channel<string>();
  if (onProgress) {
    ch.onmessage = (raw) => {
      try {
        onProgress(JSON.parse(raw) as T);
      } catch {
        /* 형식 오류 무시 — 진행 표시일 뿐, 결과는 invoke 응답이 진실이다 */
      }
    };
  }
  return ch;
}

export const ipc = {
  checkGit: () => call<GitCheck>("check_git"),
  /** Windows 전용 — MinGit(약 50MB)을 받아 앱 데이터 폴더에 푼다(git/portable.rs). 느린 회선을 생각해 10분. */
  gitPortableInstall: () => callMutating<GitCheck>("git_portable_install", {}, 600_000),
  /** macOS 전용 — Xcode 명령줄 도구 설치 창만 띄우고 돌아온다(설치는 Apple 창에서 몇 분). */
  gitMacInstallTools: () => callMutating<void>("git_mac_install_tools", {}, 15_000),
  listProjects: () => call<Project[]>("list_projects"),
  addProject: (path: string) => callMutating<Project>("add_project", { path }),
  /** 부모 폴더 아래 새 프로젝트 폴더 생성(옵션 git init) → 절대경로 반환(이어서 addProject). */
  createProjectFolder: (parentDir: string, name: string, gitInit: boolean) =>
    callMutating<string>("create_project_folder", { parentDir, name, gitInit }),
  /** 옮긴 프로젝트 폴더의 등록 경로 변경 — id·순서·메모 유지, 이름은 새 폴더명으로. */
  updateProjectPath: (id: string, path: string) =>
    callMutating<Project>("update_project_path", { id, path }),
  removeProject: (id: string) => callMutating<void>("remove_project", { id }),
  // 사이드바 드래그 순서 영속화 — 새 id 순서대로 order 재할당. 재시도 금지.
  reorderProjects: (orderedIds: string[]) =>
    callMutating<void>("reorder_projects", { orderedIds }),
  /** 프로젝트 하나의 태그 집합을 통째로 교체 — 정규화된 결과 프로젝트를 돌려준다. */
  setProjectTags: (id: string, tags: string[]) =>
    callMutating<Project>("set_project_tags", { id, tags }),
  // ---- git 워크트리 (commands/worktree.rs — DOCS/agent-worktree-orchestration-design.md §3) ----
  /** 워크트리 자식 projectId → 부모 projectId. 관계는 저장하지 않고 `.git` 파일에서 계산한다. */
  worktreeParents: () => call<Record<string, string>>("worktree_parents"),
  /** base 가 null 이면 이 프로젝트의 HEAD 에서 갈라진다. 등록된 새 프로젝트를 돌려준다. */
  worktreeCreate: (projectId: string, name: string, base: string | null) =>
    callMutating<Project>("worktree_create", { projectId, name, base }),
  /** 워크트리 프로젝트만 — 부모·일반 레포는 거절된다. 브랜치는 남긴다. */
  worktreeRemove: (projectId: string, force: boolean) =>
    callMutating<void>("worktree_remove", { projectId, force }),
  // 배치: 레포 수 × 콜드 git spawn을 고려해 타임아웃을 넉넉히 잡는다.
  // attempts:1 — 유실돼도 재시도로 슬롯을 길게 점유하지 않는다(다음 이벤트/포커스가 재조회).
  getStatuses: (projectIds: string[]) =>
    call<RepoStatus[]>(
      "get_statuses",
      { projectIds },
      // 백엔드 status 타임아웃(45초)보다 길게 — 거대/바쁜 레포에서 status가 느려도
      // 프론트가 먼저 끊지 않게 한다.
      // **재시도는 백엔드를 두 배로 만든다**(위 주석이 원래 의도한 값이 1이다): 타임아웃은 프론트
      // 프라미스만 끊고 Rust 태스크는 취소되지 않아, 1차 배치의 git 프로세스가 살아 있는 채로
      // 2차 배치가 또 뜬다. 유실되면 다음 워처 이벤트·포커스 복귀가 다시 조회한다.
      { timeoutMs: 50000, attempts: 1, lane: "background" },
    ),
  // 단일 diff — DiffTarget(worktree/index/commit) 어느 모드든 처리.
  // encoding 을 주면 자동 탐지 대신 그 인코딩으로 읽는다(상태바의 "다른 인코딩으로 다시 열기", B-K6).
  getDiff: (projectId: string, target: DiffTarget, encoding?: string) =>
    call<FileDiff>("get_file_diff", { projectId, target, encoding }),
  // 플로팅 창이 floated PTY의 프로젝트 id를 조회 — 새 분할 패널을 같은 프로젝트로 연다.
  termProject: (termId: string) =>
    call<string | null>("term_project", { termId }),
  // 이 PTY가 실제로 띄운 셸 — 열린 터미널에 에이전트를 띄울 때 셸별 명령 문법을 고른다.
  termShell: (termId: string) => call<string>("term_shell", { termId }),
  // 이미지 미리보기 — 워크트리 파일을 base64로. 큰 파일 대비 타임아웃 넉넉히, 재시도 없음.
  readFileBase64: (projectId: string, relPath: string) =>
    call<FileBytes>(
      "read_file_base64",
      { projectId, relPath },
      { timeoutMs: 30_000, attempts: 1 },
    ),
  // PDF 외부 변경 감지 폴링 — `<mtime_ms>:<len>`(diff.rs stamp_of). PdfView만 mtime을 해석한다.
  // 파일이 없거나 파일이 아니면 null(오류 아님). 상위 폴더가 없으면 NOT_FOUND로 reject.
  fileStamp: (projectId: string, relPath: string) =>
    call<string | null>(
      "file_stamp",
      { projectId, relPath },
      { lane: "background", attempts: 1, timeoutMs: 4000 },
    ),
  // PDF 원본 바이트(raw IPC, 256MB 상한). 결과는 pdf.js 워커로 transfer되어 파괴되므로
  // 합치기 끔 — react-query 캐시에 넣거나 소비자끼리 공유하지 마라.
  readFileRaw: (projectId: string, relPath: string) =>
    call<ArrayBuffer | number[]>(
      "read_file_raw",
      { projectId, relPath },
      { timeoutMs: 60_000, attempts: 1, dedup: false },
    ).then(rawResponseBytes),
  // PDF 한글 임베드용 시스템 폰트 — 후보는 우선순위 순, 읽기는 Rust가 폰트 폴더 하위만 허용.
  pdfFontCandidates: () => call<FontCandidate[]>("pdf_font_candidates", {}),
  fontReadRaw: (path: string) =>
    call<ArrayBuffer | number[]>("font_read_raw", { path }, { timeoutMs: 30_000, attempts: 1, dedup: false }).then(
      rawResponseBytes,
    ),
  // PDF 증분 저장(raw_file.rs write_file_raw) — 본문은 raw, 인자는 헤더(parse_write_headers). 재시도 금지.
  // append 는 expectedStamp·baseLen 필수: 증분 xref 오프셋이 읽은 길이 기준 절대값이라 다른 내용 뒤에 붙으면 파일이 깨진다.
  // 성공하면 새 stamp(메타를 못 읽으면 null).
  writeFileRaw: (
    projectId: string,
    relPath: string,
    body: Uint8Array,
    o: { mode: "append" | "replace"; expectedStamp?: string; baseLen?: number; overwrite?: boolean },
  ) => {
    // 헤더 값은 ASCII 만 — 한글 경로는 UTF-8 base64 로 보낸다(x-gpv-path-b64).
    let bin = "";
    for (const b of new TextEncoder().encode(relPath)) bin += String.fromCharCode(b);
    const headers: Record<string, string> = {
      "x-gpv-project": projectId,
      "x-gpv-path-b64": btoa(bin),
      "x-gpv-mode": o.mode,
    };
    if (o.expectedStamp !== undefined) headers["x-gpv-expected-stamp"] = o.expectedStamp;
    if (o.baseLen !== undefined) headers["x-gpv-base-len"] = String(o.baseLen);
    if (o.overwrite) headers["x-gpv-overwrite"] = "1";
    return callMutating<string | null>("write_file_raw", body, 180_000, { headers });
  },
  // PDF 링크를 OS 기본 앱으로 — http/https/mailto만 허용(Rust가 신뢰 경계에서 재검증).
  openExternalUrl: (url: string) =>
    callMutating<void>("open_external_url", { url }, 10_000),
  /** http(s) 만 — 하나라도 아니면 통째로 거절. "default" = 크롬이 없어 기본 브라우저로 열었다. */
  openUrlsInChrome: (urls: string[]) =>
    callMutating<"chrome" | "default">("open_urls_in_chrome", { urls }, 15_000),
  hypervAvailable: () => call<boolean>("hyperv_available"),
  // PowerShell 기동만 ~1s — 부하가 걸려도 8초 재시도에 겹치지 않게 넉넉히, 폴링이라 재시도는 없다.
  hypervListVms: () => call<HyperVVm[]>("hyperv_list_vms", {}, { timeoutMs: 30_000, attempts: 1 }),
  /** 조작 뒤의 VM 목록을 돌려준다. 게스트 종료는 1분 넘게 걸릴 수 있다(Rust 170초). */
  hypervVmAction: (vmId: string, action: HyperVAction) =>
    callMutating<HyperVVm[]>("hyperv_vm_action", { vmId, action }, 180_000),
  hypervConnect: (vmId: string) => callMutating<void>("hyperv_connect", { vmId }, 10_000),
  hypervOpenManager: () => callMutating<void>("hyperv_open_manager", {}, 10_000),
  /** macOS · Windows — 화면만 끄고 컴퓨터는 깨워 둔다(commands/display_sleep.rs). Windows 는 화면이 꺼진 것을 보고 돌아온다(보통 1초 남짓). */
  displaySleepNow: () => callMutating<void>("display_sleep_now", {}, 10_000),
  // 프리페치 배치 (worktree 전용) — background 레인(클릭에 양보), 재시도 없음, 짧은 타임아웃
  getWorktreeDiffs: (projectId: string, paths: string[]) =>
    call<FileDiff[]>(
      "get_file_diffs",
      { projectId, paths },
      { timeoutMs: 12000, attempts: 1, lane: "background" },
    ),

  // ---- M3: 히스토리 (읽기 전용) ----
  getLog: (projectId: string, page: LogPage = {}) =>
    call<Commit[]>(
      "get_log",
      {
        projectId,
        limit: page.limit,
        skip: page.skip,
        allRefs: page.allRefs,
      },
      { timeoutMs: 15000 },
    ),
  getBranches: (projectId: string) =>
    call<Branches>("get_branches", { projectId }),
  getCommitDetail: (projectId: string, sha: string) =>
    call<CommitDetail>("get_commit_detail", { projectId, sha }),

  // ---- M4: 설정 / 열기 ----
  getSettings: () => call<Settings>("get_settings"),
  /** 지금 UI 언어 — 설정이 "system"이면 Rust가 판정한 OS 표시 언어. 프런트는 이 값만 쓴다. */
  uiLanguageResolved: () => call<UiLocale>("ui_language_resolved"),
  /** Windows 업데이트: 내려받아 설치 프로그램을 띄운다. 설치 프로그램이 시작되면 앱이 끝나 돌아오지 않는다.
   *  권한 창 거절은 CANCELLED(앱 그대로). 내려받기 + 권한 창 대기라 타임아웃을 길게 둔다. */
  updateDownloadAndLaunchInstaller: (onEvent: (e: UpdateApplyEvent) => void) => {
    // 호출마다 새 Channel — 같은 Channel 을 두 번 넘기면 출력이 영구 정지한다(CLAUDE.md).
    const onEventChannel = new Channel<UpdateApplyEvent>();
    onEventChannel.onmessage = onEvent;
    return callMutating<void>("update_download_and_launch_installer", { onEvent: onEventChannel }, 60 * 60_000);
  },
  /** Windows 릴리스 빌드에서 권한 창 없는 업데이트(예약 작업)를 쓸 수 있는가. dev 빌드 · 다른 OS 는 false. */
  updateSilentPathAvailable: () => call<boolean>("update_silent_path_available"),
  /** Windows 업데이트(권한 창 없이): 내려받아 예약 작업의 도우미에게 넘긴다. 설치가 시작되면 앱이 끝나 돌아오지 않는다.
   *  조용한 경로 실패(작업 실행 실패 · 도우미 거절 · 무응답)는 PERMISSION_DENIED — 앱 그대로(설계 K13). */
  updateDownloadAndApplySilently: (onEvent: (e: UpdateApplyEvent) => void) => {
    // 호출마다 새 Channel — 같은 Channel 을 두 번 넘기면 출력이 영구 정지한다(CLAUDE.md).
    const onEventChannel = new Channel<UpdateApplyEvent>();
    onEventChannel.onmessage = onEvent;
    return callMutating<void>("update_download_and_apply_silently", { onEvent: onEventChannel }, 60 * 60_000);
  },
  mcpStatus: () => call<McpStatus>("mcp_status", {}, { lane: "background", attempts: 1 }),
  setSettings: (settings: Settings) =>
    callMutating<void>("set_settings", { settings }),
  openIn: (projectId: string, target: OpenTarget) =>
    callMutating<void>("open_in", { projectId, target }),

  // ---- 즐겨찾기 폴더 (태스크 66 — commands/favorites.rs) ----
  // 전부 **절대경로**를 받는다. 백엔드가 첫 줄에서 `Settings.favoriteFolders` 루트 안인지
  // canonicalize 로 검사하고 아니면 거부한다 — 프론트를 믿지 않는다.
  /** OS별 스크린샷·다운로드·바탕화면 후보 중 **실제로 존재하는 것만**. */
  // ---- SSH 호스트(commands/ssh.rs) — 접속 자체는 term_open 의 sshHostId 가 한다(lib/terminal-engine.ts) ----
  sshHostsList: () => call<SshHost[]>("ssh_hosts_list"),
  /** 저장된 값(새로 만든 id 포함)을 돌려준다. 검사에 걸리면 저장하지 않고 사유를 던진다. */
  sshHostSave: (host: SshHost) => callMutating<SshHost>("ssh_host_save", { host }),
  /** 그 호스트의 키체인 비밀도 지운다. */
  sshHostDelete: (id: string) => callMutating<void>("ssh_host_delete", { id }),
  sshHostSecretState: (id: string) => call<SshHostSecretState>("ssh_host_secret_state", { id }),
  /** `value` null = 지우기. 빈 문자열은 거절된다. */
  sshHostSecretSet: (id: string, kind: SshSecretKind, value: string | null) =>
    callMutating<void>("ssh_host_secret_set", { id, kind, value }),
  /** `~/.ssh/config` 가 없으면 빈 목록. */
  sshConfigImportCandidates: () => call<SshConfigCandidate[]>("ssh_config_import_candidates"),
  // ---- 파일 매니저(commands/file_manager.rs) — 라벨이 `doc-fm-` 로 시작하는 창만 부를 수 있다 ----
  fmLocalHome: () => call<string>("fm_local_home"),
  /** Windows 드라이브 목록 · 그 밖은 ["/"] */
  fmLocalRoots: () => call<string[]>("fm_local_roots"),
  fmLocalList: (path: string) => call<FmEntry[]>("fm_local_list", { path }, { timeoutMs: 30_000, attempts: 1 }),
  fmLocalMkdir: (path: string) => callMutating<void>("fm_local_mkdir", { path }),
  /** 새 절대 경로를 돌려준다 */
  fmLocalRename: (path: string, newName: string) => callMutating<string>("fm_local_rename", { path, newName }),
  /** 휴지통으로 */
  fmLocalTrash: (paths: string[]) => callMutating<void>("fm_local_trash", { paths }),
  /** 같은 폴더에 zip 이름의 새 폴더를 만들어 풀고 그 절대 경로를 돌려준다(이미 있으면 "이름 (1)") */
  fmLocalUnzip: (path: string) => callMutating<string>("fm_local_unzip", { path }, 2 * 60 * 60_000),
  /** `dir` 안의 `names` 폴더를 차례로 재어 `onSize` 로 하나씩 보낸다. remote null = 이 PC. 같은 창·같은 쪽의 새 호출이 앞 스캔을 취소한다. */
  fmDirSizes: (remote: FileManagerRemote | null, dir: string, names: string[], onSize: (s: FmDirSize) => void) => {
    // 호출마다 새 Channel — 같은 Channel 을 두 번 넘기면 출력이 영구 정지한다(CLAUDE.md).
    const onSizeChannel = new Channel<FmDirSize>();
    onSizeChannel.onmessage = onSize;
    // call 이 아니라 callMutating — call 은 같은 인자의 진행 중 호출을 합치고 다시 불러 두 번째 Channel 이 아무것도 못 받는다.
    return callMutating<void>("fm_dir_sizes", { remote, dir, names, onSize: onSizeChannel }, 30 * 60_000);
  },
  /** 원격에 붙는다 — 묻는 것이 있으면 `onPrompt` 로 온다(답할 때까지 기다리므로 시한이 길다). 창이 닫히면 Rust 가 스스로 끊는다. */
  fmRemoteOpen: (remote: FileManagerRemote, onPrompt: (p: FmPromptRequest) => void) => {
    const onPromptChannel = new Channel<FmPromptRequest>();
    onPromptChannel.onmessage = onPrompt;
    return callMutating<FmRemoteInfo>("fm_remote_open", { remote, onPrompt: onPromptChannel }, 10 * 60_000);
  },
  /** answer null = 취소(접속을 그만둔다) */
  fmPromptAnswer: (promptId: string, answer: string | null) =>
    callMutating<void>("fm_prompt_answer", { promptId, answer }),
  fmRemoteClose: (remote: FileManagerRemote) => callMutating<void>("fm_remote_close", { remote }),
  fmRemoteRoots: (remote: FileManagerRemote) => call<string[]>("fm_remote_roots", { remote }),
  fmRemoteList: (remote: FileManagerRemote, path: string) =>
    call<FmEntry[]>("fm_remote_list", { remote, path }, { timeoutMs: 30_000, attempts: 1 }),
  fmRemoteMkdir: (remote: FileManagerRemote, path: string) => callMutating<void>("fm_remote_mkdir", { remote, path }),
  fmRemoteRename: (remote: FileManagerRemote, path: string, newName: string) =>
    callMutating<string>("fm_remote_rename", { remote, path, newName }),
  fmRemoteDelete: (remote: FileManagerRemote, paths: string[]) =>
    callMutating<void>("fm_remote_delete", { remote, paths }),
  /** 전송 하나를 끝까지 돈다(끝나야 resolve). `transferId` 는 호출부가 만든 uuid — 취소·충돌 답이 이것으로 가리킨다.
   *  진행은 `onEvent`. 같은 Channel 을 재사용하지 않게 호출마다 새로 만든다.
   *  `skipIdentical` = 끊긴 전송을 잇는다 — 받는 쪽에 크기·수정 시각이 같은 파일은 묻지 않고 건너뛴다. */
  fmTransferRun: (
    transferId: string,
    remote: FileManagerRemote,
    direction: FmTransferDirection,
    items: FmTransferItem[],
    destDir: string,
    skipIdentical: boolean,
    onEvent: (e: FmTransferEvent) => void,
  ) => {
    const onEventChannel = new Channel<FmTransferEvent>();
    onEventChannel.onmessage = onEvent;
    return callMutating<FmTransferSummary>(
      "fm_transfer_run",
      { transferId, remote, direction, items, destDir, skipIdentical, onEvent: onEventChannel },
      // 7일: 느린 망의 폴더 하나가 하루를 넘긴다(2026-12-11 실사용 130~158GB · 1.9MB/s ≈ 19~23시간) — 24시간이면 그 전송이
      // 도는 중에 호출만 타임아웃으로 끝나 화면이 실패로 적는다.
      7 * 24 * 60 * 60_000,
    );
  },
  /** 원격 PC 가 자기 디스크에서 `dir` 바로 아래 `names` 를 같은 폴더의 `zipName` 으로 묶는다(원격 데스크톱만, 이미 있으면 호스트가 거절).
   *  전송 하나처럼 돈다 — 같은 창 자리·`fmTransferCancel` 로 취소, 진행은 파일 하나짜리 `onEvent`. 호출마다 새 Channel. */
  fmRemoteZipRun: (
    transferId: string,
    remote: FileManagerRemote,
    dir: string,
    names: string[],
    zipName: string,
    onEvent: (e: FmTransferEvent) => void,
  ) => {
    const onEventChannel = new Channel<FmTransferEvent>();
    onEventChannel.onmessage = onEvent;
    return callMutating<FmTransferSummary>(
      "fm_remote_zip_run",
      { transferId, remote, dir, names, zipName, onEvent: onEventChannel },
      24 * 60 * 60_000,
    );
  },
  // skipIdentical: "같은 파일은 건너뛰기" — 이 파일과 그 전송의 남은 항목에 걸린다(크기 + 수정 시각 2초 이내).
  fmTransferAnswer: (transferId: string, answer: FmConflictAnswer, applyToRest: boolean, skipIdentical: boolean) =>
    callMutating<void>("fm_transfer_answer", { transferId, answer, applyToRest, skipIdentical }),
  fmTransferCancel: (transferId: string) => callMutating<void>("fm_transfer_cancel", { transferId }),
  favPresets: () => call<FavoriteFolder[]>("fav_presets"),
  favList: (path: string) => call<FavEntry[]>("fav_list", { path }),
  /** 썸네일 스킴(`gpvthumb`) URL 에 붙일 토큰 — 프로세스마다 하나. URL 은 `lib/fav-thumb.ts` 가 만든다
   *  (썸네일 자체는 IPC 를 타지 않는다 — commands/thumb_protocol.rs). */
  favThumbToken: () => call<string>("fav_thumb_token"),
  /** 라이트박스 원본 — 썸네일이 아니라 파일 그대로(크기 한도는 백엔드). `stamp` 는 **원본** 것(HEIC 변환본이어도) —
   *  `favWriteImage` 의 `expectedStamp` 로 되돌려 준다.
   *  재시도 끔·60초(태스크 79): HEIC 4096 해독이 줄에 서면 8초를 넘기는데, 재시도는 같은 해독을 한 번 더 줄 세울 뿐이다. */
  favRead: (path: string) => call<FileBytes>("fav_read", { path }, { timeoutMs: 60_000, attempts: 1 }),
  /** 이미지 편집기 경로 모드·사진 뷰어 "회전한 대로 저장"(태스크 76 D10·D11) — `writeFileBytes` 의 절대경로판.
   *  오류 계약(ALREADY_EXISTS·CONFLICT)과 반환(새 stamp)이 같아 편집기의 덮어쓰기·외부 변경 확인이 그대로 돈다.
   *  상위 폴더가 허용 루트 안이어야 한다(commands/favorites.rs `fav_write_image`). */
  favWriteImage: (path: string, base64: string, overwrite: boolean, expectedStamp?: string) =>
    callMutating<string | null>("fav_write_image", { path, base64, overwrite, expectedStamp }, 60_000),
  favOpen: (path: string, how: "default" | "reveal") =>
    callMutating<void>("fav_open", { path, how }),
  /** **휴지통으로** 보낸다(영구 삭제 아님) — 확인창 없이 나가는 동선이라 되돌릴 수 있어야 한다.
   *  백엔드가 다른 `fav_*` 와 같은 허용 루트 검사를 거친다(commands/favorites.rs `fav_delete`). 여러 개는 전부 검사한 뒤
   *  한 번에 보낸다 — 하나라도 루트 밖이면 아무것도 지우지 않는다. */
  favDelete: (paths: string[]) => callMutating<void>("fav_delete", { paths }),
  /** 폴더 창 [압축하기] — 같은 폴더의 항목들을 그 폴더의 `<이름>.zip`·`.7z`(있으면 번호)로 묶고 만든 파일 경로를 돌려준다(commands/favorites.rs `fav_archive`). */
  favArchive: (paths: string[], format: ArchiveFormat, level: ArchiveLevel) =>
    callMutating<string>("fav_archive", { paths, format, level }, 2 * 60 * 60_000),
  /** 폴더 창 [여기에 풀기] — zip · 7z 옆 새 폴더에 풀고 그 경로를 돌려준다(`fav_extract`). */
  favExtract: (path: string) => callMutating<string>("fav_extract", { path }, 2 * 60 * 60_000),
  /** 폴더 창 ⌘C — 고른 항목을 **파일로** 클립보드에 올린다(Windows 는 `text` 도 함께). commands/favorites.rs `fav_copy_files`. */
  favCopyFiles: (paths: string[], text: string) => callMutating<void>("fav_copy_files", { paths, text }),
  /** 설정 › 업데이트 [오픈소스 라이선스] — 설치본의 THIRD_PARTY_NOTICES.txt 를 기본 앱으로 연다(commands/open.rs). 외부 앱을 띄우니 callMutating. */
  openThirdPartyNotices: () => callMutating<void>("open_third_party_notices", {}),
  /** 폴더 창 → 앱 밖·메인 창 트리로 OS 드래그(복사). `startOsFileDrag` 와 같은 이유로 callMutating. 왼쪽 버튼이 눌린 채 불러야 한다. */
  favStartOsDrag: (paths: string[]) => callMutating<boolean>("fav_start_os_drag", { paths }),
  /** 폴더 창 아이콘·유형 이름 — 질의 순서대로 돌려준다(lib/os-file-type.ts). macOS·Linux 는 메인 스레드에서 그려 첫 회가
   *  느릴 수 있어 넉넉히 기다리고, 재시도는 같은 일을 두 번 할 뿐이라 끈다. */
  favOsFileTypes: (queries: { path: string; kind: OsTypeKind }[], px: 32 | 256) =>
    call<OsFileType[]>("fav_os_file_types", { queries, px }, { timeoutMs: 30_000, attempts: 1 }),
  /** 같은 폴더 안에서 이름만 바꾼다 — 새 절대경로를 돌려준다(commands/favorites.rs `fav_rename`). */
  favRename: (path: string, newName: string) => callMutating<string>("fav_rename", { path, newName }),
  /** 사진 뷰어 정보 패널 — 형식·치수·크기·EXIF(commands/favorites.rs `fav_image_info`). 파일 앞 1MB 만 읽는다. */
  favImageInfo: (path: string) => call<FavImageInfo>("fav_image_info", { path }),
  /** 사진 뷰어 [글자 인식] — `ocrImage` 의 절대경로판. HEIC 등은 ffmpeg 변환이 앞에 붙어 더 넉넉히 기다리고,
   *  재시도는 같은 무거운 작업을 두 번 돌릴 뿐이라 끈다. 상자는 뷰어가 보는 그림(`favRead`)의 px 다. */
  favOcrImage: (path: string) =>
    call<OcrResult>("fav_ocr_image", { path }, { timeoutMs: 90_000, attempts: 1 }),
  // 파일트리에서 실행 파일 더블클릭 → OS 기본 실행기로 띄운다(프론트가 확인 후 호출).
  runExecutable: (projectId: string, relPath: string) =>
    callMutating<void>("run_executable", { projectId, relPath }),
  /** xlsx 시트 하나 — 부를 때마다 zip 을 다시 연다(설계 DOCS/office-viewer-design.md). 수십 MB 통합 문서를 감안해 넉넉히 기다리고 재시도는 한 번만. */
  // 아래 셋의 `?? []` 는 계약 ⑤ 에서 늘어난 필드를 옛 응답에도 채워 두는 **유일한** 자리다 — 화면은 있다고 믿고 쓴다.
  xlsxReadSheet: (projectId: string, relPath: string, sheetIndex: number, rowStart = 0, r: OfficeRev = {}) =>
    call<XlsxSheetView>(
      "xlsx_read_sheet",
      { projectId, relPath, sheetIndex, rowStart, rev: r.rev, revParent: r.revParent },
      { timeoutMs: 30_000, attempts: 2 },
    ).then((v) => ({ ...v, drawings: v.drawings ?? [] })),
  /** xlsx 셀 편집 저장 — 여러 시트를 한 번에, 파일은 한 번만 쓴다. 읽은 뒤 파일이 바뀌었으면 CONFLICT. */
  xlsxSaveCells: (projectId: string, relPath: string, edits: XlsxCellEdit[], expectedStamp: string) =>
    callMutating<XlsxSaveResult>("xlsx_save_cells", { projectId, relPath, edits, expectedStamp }),
  /** docx 한 편 — 그림까지 base64 로 실려 올 수 있어 넉넉히 기다린다(설계 DOCS/office-viewer-design.md ②). */
  docxRead: (projectId: string, relPath: string, r: OfficeRev = {}) =>
    call<DocxView>(
      "docx_read",
      { projectId, relPath, rev: r.rev, revParent: r.revParent },
      { timeoutMs: 30_000, attempts: 2 },
    ).then((v) => ({ ...v, footnotes: v.footnotes ?? [], endnotes: v.endnotes ?? [], charts: v.charts ?? [] })),
  /** pptx 구조만 — 그림은 싣지 않고 부품 경로만 준다(설계 DOCS/office-viewer-design.md ③). */
  pptxRead: (projectId: string, relPath: string, r: OfficeRev = {}) =>
    call<PptxView>("pptx_read", { projectId, relPath, rev: r.rev, revParent: r.revParent }, { timeoutMs: 30_000, attempts: 2 }),
  /** docx · pptx 문단 하나의 편집 글자(편집 상자를 열 때) — 읽은 뒤 파일이 바뀌었으면 CONFLICT. */
  officeParagraphText: (projectId: string, relPath: string, part: string, at: number, expectedStamp: string) =>
    call<{ text: string }>("office_paragraph_text", { projectId, relPath, part, at, expectedStamp }).then((r) => r.text),
  /** docx · pptx 문단 글자 저장 — 파일은 한 번만 쓴다. 읽은 뒤 파일이 바뀌었으면 CONFLICT. */
  officeSaveText: (projectId: string, relPath: string, edits: OfficeTextEdit[], expectedStamp: string) =>
    callMutating<OfficeSaveResult>("office_save_text", { projectId, relPath, edits, expectedStamp }),
  /** Office 문서 안 그림 한 장(`ppt/media/…` · `xl/media/…` · `word/media/…`) raw 바이트 — readFileRaw 와 같은 모양.
   *  같은 부품을 두 번 부르지 않는 건 화면의 문서 단위 캐시 몫이다. */
  officeReadMedia: (projectId: string, relPath: string, part: string, r: OfficeRev = {}) =>
    call<ArrayBuffer | number[]>(
      "office_read_media",
      { projectId, relPath, part, rev: r.rev, revParent: r.revParent },
      { timeoutMs: 60_000, attempts: 1, dedup: false },
    ).then(rawResponseBytes),
  // 로컬 .html을 내장 브라우저에서 열 루프백 URL을 만든다(파일트리 우클릭 → "브라우저로 열기").
  // 반환된 http://127.0.0.1 URL은 classifyMode가 iframe 경로로 태워 렌더한다.
  // 폴더별 포트 캐시로 멱등이라 call(타임아웃+재시도)이 안전 — 응답 유실 시 영구 대기 방지.
  previewLocalUrl: (projectId: string, relPath: string) =>
    call<string>("preview_local_url", { projectId, relPath }),
  /** 정적으로 열 수 있는 index.html 들(트리 상대 경로, 얕은 것부터) — commands/preview.rs `preview_static_pages`.
   *  프로젝트 디스크를 걷어 큰 저장소는 수 초가 걸린다 — 재시도는 같은 걷기를 반복할 뿐이라 끈다. */
  previewStaticPages: (projectId: string) =>
    call<string[]>("preview_static_pages", { projectId }, { attempts: 1, timeoutMs: 60_000 }),
  listDir: (projectId: string, relPath: string, lane: "interactive" | "background" = "interactive") =>
    call<DirEntry[]>("list_dir", { projectId, relPath }, { lane }),
  // 여러 폴더 배치 나열 — 프로젝트 전환/시작 시 저장된 확장 상태 워밍(개별 실패는 결과에서 빠짐).
  listDirs: (projectId: string, relPaths: string[]) =>
    call<DirListing[]>("list_dirs", { projectId, relPaths }, {
      lane: "background",
      attempts: 1,
      timeoutMs: 20_000,
    }),
  // Viewer 편집 저장 — 텍스트 파일 내용을 디스크에 쓴다(레포 상대 경로). 재시도 금지.
  // encoding·bom 은 **열 때 받은 FileDiff 의 값을 그대로 되돌려 주는 것**이다(왕복, B-K3).
  // 생략하면 UTF-8(기존 동작). 그 인코딩으로 못 쓰는 문자가 있으면 UNMAPPABLE 로 거절되고
  // 파일은 손대지 않은 상태로 남는다 — 호출부가 "UTF-8 로 저장 / 취소"를 묻는다(B-K4).
  writeFile: (
    projectId: string,
    relPath: string,
    content: string,
    encoding?: string,
    bom?: boolean,
  ) =>
    callMutating<void>("write_file", { projectId, relPath, content, encoding, bom }),
  // 새 폴더 생성 (트리 컨텍스트 메뉴). 재시도 금지.
  createDir: (projectId: string, relPath: string) =>
    callMutating<void>("create_dir", { projectId, relPath }),
  // 앱 밖에서 끌어 놓은 파일 복사(tree_import.rs) — 시작(임시 파일)·조각(raw 본문)·마무리(rename)·취소. 재시도 금지.
  // 이미 있는 이름이면 begin 이 ALREADY_EXISTS.
  treeImportBegin: (projectId: string, relPath: string, size: number, overwrite: boolean) =>
    callMutating<string>("tree_import_begin", { projectId, relPath, size, overwrite }),
  treeImportChunk: (uploadId: string, offset: number, bytes: Uint8Array) =>
    invoke<void>("tree_import_chunk", bytes, {
      headers: { "x-gpv-upload": uploadId, "x-gpv-offset": String(offset) },
    }),
  treeImportFinish: (uploadId: string) => callMutating<void>("tree_import_finish", { uploadId }),
  treeImportAbort: (uploadId: string) => callMutating<void>("tree_import_abort", { uploadId }),
  // 새 파일 생성 (빈 파일, 임의 확장자). 같은 이름이 있으면 ALREADY_EXISTS. 재시도 금지.
  createFile: (projectId: string, relPath: string) =>
    callMutating<void>("create_file", { projectId, relPath }),
  // 파일/폴더 삭제 — 파괴적, 프론트 확인 후 호출. 재시도 금지.
  deletePath: (projectId: string, relPath: string) =>
    callMutating<void>("delete_path", { projectId, relPath }),
  // 이름 바꾸기 — 같은 폴더 안에서 이름만. 성공 시 새 레포-상대 경로를 돌려준다.
  renamePath: (projectId: string, relPath: string, newName: string) =>
    callMutating<string>("rename_path", { projectId, relPath, newName }),
  // 복제 — 같은 폴더에 `이름 - 복사본` 으로. 새 레포-상대 경로를 돌려준다.
  duplicatePath: (projectId: string, relPath: string) =>
    callMutating<string>("duplicate_path", { projectId, relPath }),
  /** 탐색기에서 복사한 파일(OS 클립보드 파일 목록)을 그 폴더에 붙여넣는다 → 새 레포-상대 경로들(빈 = 클립보드에 파일 없음). */
  pasteClipboardFiles: (projectId: string, destDir: string) =>
    callMutating<string[]>("paste_clipboard_files", { projectId, destDir }, 600_000),
  // 속성(commands/tree_props.rs) — 우클릭 메뉴의 파일 크기·속성 대화상자. 링크는 따라가지 않는다.
  pathProperties: (projectId: string, relPath: string) =>
    call<PathProperties>("path_properties", { projectId, relPath }),
  // 폴더 합계 — 큰 폴더는 수십 초라 넉넉히 기다리고 재시도는 같은 걷기를 반복할 뿐이라 끈다.
  // job 은 호출자가 정한 난수 — 같은 job 으로 취소한다(창마다 JS 카운터가 따로라 순번이면 창끼리 겹친다).
  pathDirStats: (projectId: string, relPath: string, job: number) =>
    call<DirStats>("path_dir_stats", { projectId, relPath, job }, { timeoutMs: 600_000, attempts: 1 }),
  pathDirStatsCancel: (job: number) => callMutating<void>("path_dir_stats_cancel", { job }),
  // 이동 — 이름 그대로 다른 폴더로(트리 드래그 앤 드롭). destDir 빈 문자열 = 루트.
  movePath: (projectId: string, relPath: string, destDir: string) =>
    callMutating<string>("move_path", { projectId, relPath, destDir }),
  // callMutating 인 이유: Windows 는 드롭될 때까지 응답이 안 온다 — `call` 의 8초 타임아웃 재시도가
  // 끼면 사용자가 끌고 있는 도중에 드래그가 한 번 더 시작된다.
  startOsFileDrag: (projectId: string, relPaths: string[]) =>
    callMutating<boolean>("start_os_file_drag", { projectId, relPaths }),
  // 이미지 변환·편집 저장 — base64 바이트를 디스크에 쓴다. overwrite=false면 기존 파일 충돌 시
  // ALREADY_EXISTS 오류(프론트가 덮어쓰기 확인). 큰 이미지 대비 타임아웃 넉넉히.
  // expectedStamp 를 주면 읽은 뒤 파일이 바뀌었는지 대조해 CONFLICT 로 거절한다(생략 = 종전 동작).
  // 성공 시 새 stamp(메타를 못 읽는 환경이면 null) — 저장 직후 파일 정체가 바뀌므로,
  // 다음 저장의 expectedStamp 로 그대로 쓴다(되읽지 않는다).
  writeFileBytes: (
    projectId: string,
    relPath: string,
    base64: string,
    overwrite: boolean,
    expectedStamp?: string,
  ) =>
    callMutating<string | null>(
      "write_file_bytes",
      { projectId, relPath, base64, overwrite, expectedStamp },
      60_000,
    ),
  // 이미지 글자 추출(OCR, 태스크 68) — OS 엔진이 읽는다. 조회라 `call`이지만 8초 기본 타임아웃으로는
  // 모자라고(디코드 + 2배 재인식), 재시도는 같은 무거운 작업을 두 번 돌릴 뿐이라 끈다.
  // 같은 인자의 진행 중 호출은 합쳐지므로 버튼 연타 방지가 공짜로 따라온다.
  ocrImage: (projectId: string, relPath: string) =>
    call<OcrResult>(
      "ocr_image",
      { projectId, relPath },
      { timeoutMs: 60_000, attempts: 1 },
    ),

  // ---- 이미지 편집기 벡터 문서 사이드카 (commands/image_doc.rs, 태스크 41) ----
  // 레포가 아니라 앱 데이터에 저장된다 — 레포 오염 0. 키는 sha256(projectId \0 relPath).
  // 없으면 json:null 을 돌려준다(오류 아님). 재시도 없음, 큰 문서 대비 타임아웃 넉넉히.
  imageDocRead: (projectId: string, relPath: string, kind: ImageDocKind) =>
    call<ImageDocRead>(
      "image_doc_read",
      { projectId, relPath, kind },
      { timeoutMs: 30_000, attempts: 1 },
    ),
  // 새 stamp를 돌려준다. expectedStamp 를 주면 그 사이 다른 창이 저장했는지 대조해 CONFLICT 로
  // 거절한다(생략 = 무조건 덮어쓰기). 32MB 초과는 IO 오류.
  imageDocWrite: (
    projectId: string,
    relPath: string,
    kind: ImageDocKind,
    json: string,
    expectedStamp?: string,
  ) =>
    callMutating<string>(
      "image_doc_write",
      { projectId, relPath, kind, json, expectedStamp },
      60_000,
    ),
  // 앱 안에서 이름변경·이동한 뒤 문서를 따라 옮긴다(문서·스냅샷 둘 다). 문서가 없으면 no-op.
  imageDocMove: (projectId: string, from: string, to: string) =>
    callMutating<void>("image_doc_move", { projectId, from, to }),
  // 이미지를 지웠거나 제자리 평탄화 저장이 끝났을 때 문서를 버린다. 없으면 no-op.
  imageDocDelete: (projectId: string, relPath: string) =>
    callMutating<void>("image_doc_delete", { projectId, relPath }),
  // ---- 이미지 스타일·컴포넌트 라이브러리 (commands/library.rs, 태스크 51) ----
  // 사이드카와 달리 이미지에 묶이지 않는다 — 창이 몇 개든 앱 데이터 파일 하나가 진실이다.
  // 저장된 적이 없으면 null(오류 아님). 내용 스키마는 Rust가 모른다(stores/imageLibrary.ts 소유).
  imageLibraryGet: () =>
    call<string | null>("image_library_get", {}, { timeoutMs: 30_000 }),
  // 8MB 초과·JSON 파손은 **쓰기 전에** IO 오류로 거절된다(마지막 성공본이 그대로 남는다).
  // 성공하면 Rust가 `image-library://changed` 를 전 창에 쏜다 — 보낸 창은 payload.origin 이
  // 자기 라벨이라 스스로 거른다(안 거르면 자기가 쓴 것을 다시 읽는 왕복이 된다).
  imageLibrarySet: (json: string) =>
    callMutating<void>("image_library_set", { json }, 30_000),
  // 레포 밖 이미지 1개 선택 → 바이트만(경로 미노출·16MB 상한). 취소하면 null.
  // 다이얼로그가 열려 있는 동안 응답이 없으므로 타임아웃을 길게 잡는다.
  assetPickFile: () =>
    callMutating<AssetBytes | null>("asset_pick_file", {}, 600_000),
  // Go-to-Definition — 심볼 정의 후보를 휴리스틱 검색(ripgrep). 읽기 레인.
  // lane: 예열(prefetch)은 background — 사용자 클릭/호버(interactive)에 슬롯을 양보한다.
  findDefinition: (
    projectId: string,
    symbol: string,
    ext: string,
    lane: "interactive" | "background" = "interactive",
  ) =>
    // 백엔드 git grep 시한(READ_TIMEOUT 10s)보다 길게, 재시도 없이 — 8s×3 이면 느린 grep 을 겹쳐 다시 띄운다.
    call<DefMatch[]>("find_definition", { projectId, symbol, ext }, { lane, timeoutMs: 12_000, attempts: 1 }),
  // Go to Symbol — 프로젝트 전체 심볼 부분일치. interactive 레인, 재시도 없음(낡은 쿼리
  // 재시도는 슬롯 낭비 — 다음 키 입력이 새 요청을 만들고 프론트가 seq로 무효화).
  findSymbols: (projectId: string, query: string, extHint: string | null) =>
    call<SymbolMatch[]>(
      "find_symbols",
      { projectId, query, extHint },
      { lane: "interactive", attempts: 1 },
    ),
  // 참조 찾기 — interactive 레인(Shift+F12 직결).
  findReferences: (projectId: string, symbol: string, ext: string) =>
    call<RefsResult>(
      "find_references",
      { projectId, symbol, ext },
      { lane: "interactive", timeoutMs: 12_000, attempts: 1 },
    ),
  // Find in Files — 재시도 없음(무거운 검색 자동 재실행 방지). 백엔드 10s + 여유.
  searchInProject: (projectId: string, query: string, opts: SearchOpts) =>
    call<SearchResult>(
      "search_in_project",
      { projectId, query, ...opts },
      { timeoutMs: 15_000, attempts: 1 },
    ),
  // 포맷 — 프로세스 스폰이라 재시도 없음(이중 스폰 방지), 백엔드 10s + 여유.
  formatSource: (projectId: string, relPath: string, content: string) =>
    call<FormatResult>(
      "format_source",
      { projectId, relPath, content },
      { timeoutMs: 20_000, attempts: 1 },
    ),
  formatToolStatus: (projectId: string) =>
    call<FormatToolStatus[]>("format_tool_status", { projectId }, {
      attempts: 1,
      lane: "background",
    }),
  // LSP 서버 획득(태스크 17 M2) — 없으면 다운로드+검증+설치. 진행률은 Channel 콜백으로.
  lspEnsure: (
    lang: "py" | "ts" | "cpp" | "rust" | "lua" | "go" | "php" | "zig" | "ruby" | "csharp" | "java",
    onProgress?: (msg: LspEnsureProgress) => void,
  ) => {
    const ch = new Channel<string>();
    if (onProgress) {
      ch.onmessage = (raw) => {
        try {
          onProgress(JSON.parse(raw) as LspEnsureProgress);
        } catch {
          /* 형식 오류 무시 */
        }
      };
    }
    return invoke<LspEnsureResult>("lsp_ensure", { lang, onProgress: ch });
  },
  // ---- 동영상 편집 (video.rs) ----
  // 도구 상태 — ffmpeg -version 1회 스폰이라 재시도 없음, background lane.
  videoToolStatus: () =>
    call<VideoToolStatus>("video_tool_status", {}, { attempts: 1, lane: "background", timeoutMs: 10_000 }),
  // ffmpeg 앱 내 다운로드(40~111MB) — 설정 버튼 클릭으로만("클릭이 곧 동의"). 진행률은 Channel.
  videoToolEnsure: (onProgress?: (p: VideoEnsureProgress) => void) => {
    const ch = new Channel<string>();
    if (onProgress) {
      ch.onmessage = (raw) => {
        try {
          onProgress(JSON.parse(raw) as VideoEnsureProgress);
        } catch {
          /* 형식 오류 무시 */
        }
      };
    }
    return invoke<VideoToolStatus>("video_tool_ensure", { onProgress: ch });
  },
  // ffprobe 메타데이터 — 프로세스 스폰이라 재시도 없음(이중 스폰 방지).
  videoProbe: (projectId: string, relPath: string) =>
    call<VideoMeta>("video_probe", { projectId, relPath }, { attempts: 1, timeoutMs: 20_000 }),
  // 조각 MP4 판정 — 박스 헤더 몇 개와 꼬리 16바이트만 읽는다(파일 크기와 무관하게 즉시). 조회라 재시도해도 무해.
  videoContainerInfo: (projectId: string, relPath: string) =>
    call<VideoContainerInfo>("video_container_info", { projectId, relPath }),
  // 웹뷰가 못 푸는 코덱(AV1 등)을 H.264 HLS로 흘릴 재생목록 URL. 같은 파일이면 같은 세션을
  // 돌려주는 멱등 호출이라 keep-alive 핑으로도 쓴다(세션 유휴 시계 리셋 — hls.rs).
  // 최초 발급만 ffprobe 1회를 태우고 그 뒤 호출은 조회뿐이다.
  videoHlsUrl: (projectId: string, relPath: string) =>
    call<string>("video_hls_url", { projectId, relPath }, { attempts: 1, timeoutMs: 30_000 }),
  // 내보내기 — 장시간 잡. 진행·종결은 video:// 이벤트가 진실이고, 이 프라미스는 보조다
  // (Windows 응답 유실 대비 — events.ts가 이벤트만으로 UI를 정리한다). 재시도 절대 금지.
  videoExport: (projectId: string, jobId: string, spec: VideoExportSpec) =>
    callMutating<void>("video_export", { projectId, jobId, spec }, 6 * 60 * 60_000),
  // 빠른 재생용 사본(조각 MP4 → 일반 MP4, 한 번의 순차 패스) — 진행·종결·취소는 videoExport와 같은 이벤트·잡 레지스트리다.
  // UNSUPPORTED(트랙 2개·암호화·잘린 파일 …)는 종결 이벤트 없이 돌아온다 — 호출부가 같은 jobId로 videoExport(copy)를 부른다.
  videoFastStartCopy: (projectId: string, jobId: string, relPath: string, outRel: string) =>
    callMutating<void>("video_fast_start_copy", { projectId, jobId, relPath, outRel }, 6 * 60 * 60_000),
  // 멱등 취소 — 모르는 jobId는 no-op.
  videoExportCancel: (jobId: string) =>
    callMutating<void>("video_export_cancel", { jobId }, 10_000),
  // 프로젝트 로고 — 없으면 null(에러 아님). 파일 탐색 + 최초 1회 네트워크라 재시도 없음.
  projectLogo: (projectId: string) =>
    call<ProjectLogo | null>("project_logo", { projectId }, { attempts: 1, timeoutMs: 20_000 }),
  // 타임라인 필름스트립 — 스프라이트 1장. 재시도 없음(프로세스 스폰).
  videoFilmstrip: (projectId: string, relPath: string, cols: number, height: number) =>
    call<VideoFilmstrip>(
      "video_filmstrip",
      { projectId, relPath, cols, height },
      { attempts: 1, timeoutMs: 120_000 },
    ),
  // 오디오 파형 피크 — buckets개, 각 0..1. 오디오가 없으면 빈 배열.
  videoWaveform: (projectId: string, relPath: string, buckets: number) =>
    call<number[]>(
      "video_waveform",
      { projectId, relPath, buckets },
      { attempts: 1, timeoutMs: 120_000 },
    ),
  // 오디오 내장 커버 → `data:image/jpeg;base64,…`, 커버가 없으면 null(에러 아님). 재시도 없음(프로세스 스폰).
  audioCoverArt: (projectId: string, relPath: string) =>
    call<string | null>("audio_cover_art", { projectId, relPath }, { attempts: 1, timeoutMs: 30_000 }),
  // 현재 프레임 PNG 캡처 — 캔버스 불가(루프백이 cross-origin이라 taint) → ffmpeg 경유.
  videoCaptureFrame: (
    projectId: string,
    relPath: string,
    atMs: number,
    outRel: string,
    overwrite: boolean,
    hls: boolean,
  ) =>
    callMutating<void>(
      "video_capture_frame",
      { projectId, relPath, atMs, outRel, overwrite, hls },
      // 백엔드 상한 = ffprobe 5초 ×2 + ffmpeg 60초 — 먼저 끊으면 저장은 되는데 실패 토스트가 뜬다.
      75_000,
    ),
  // 간격 프레임 추출 — 장시간 잡(1시간 영상이면 수 분). 채널은 **호출마다 새로**(같은 채널 재사용 금지).
  // 취소는 videoExportCancel(jobId) — 같은 잡 레지스트리다. 재시도 절대 금지.
  videoExtractFrames: (
    projectId: string,
    jobId: string,
    relPath: string,
    intervalSecs: number,
    format: VideoFramesFormat,
    durationMs: number,
    /** 영상 0초 지점의 벽시계 시각(시간대 없이 UTC 로 센 초) — 있으면 장마다 왼쪽 위에 시각을 찍는다(video.rs frames_osd_filter). */
    osdStartSecs: number | null,
    onEvent: (e: VideoFramesEvent) => void,
  ) => {
    const onProgress = new Channel<VideoFramesEvent>();
    onProgress.onmessage = onEvent;
    return callMutating<VideoFramesDone>(
      "video_extract_frames",
      { projectId, jobId, relPath, intervalSecs, format, durationMs, osdStartSecs, onProgress },
      6 * 60 * 60_000,
    );
  },
  // 린트 — 마커는 배경 장식이라 background lane, 재시도 없음(다음 트리거가 자기치유).
  // content 있으면 ruff는 stdin으로 저장 전 버퍼를 실시간 린트(on-type). biome는 디스크 파일.
  lintFile: (projectId: string, relPath: string, content?: string) =>
    call<LintReport>("lint_file", { projectId, relPath, content: content ?? null }, {
      lane: "background",
      attempts: 1,
      timeoutMs: 15_000,
    }),
  // 배치: 전 프로젝트 루트를 한 invoke로 병렬 읽기 (응답 유실 회피, §12).
  // background 레인 — 시작 프리페치가 사용자 폴더 클릭(list_dir)보다 슬롯을 양보한다.
  listProjectRoots: (projectIds: string[]) =>
    call<ProjectRoot[]>("list_project_roots", { projectIds }, {
      timeoutMs: 20000,
      lane: "background",
    }),
  // Quick Open — 저장소들의 전체 파일 목록(추적+미추적, .gitignore 제외) 배치 수집.
  // 모달 진입 경로라 interactive 레인(기본). 합성 id(임베디드) 포함 가능.
  listRepoFiles: (projectIds: string[]) =>
    call<RepoFileList[]>("list_repo_files", { projectIds }, { timeoutMs: 20000 }),
  // 파일 트리 종류별 탭 — 프로젝트 전체를 디스크에서 걸어 확장자가 맞는 파일(.gitignore된 것·git 아닌 폴더 포함).
  // 큰 폴더는 최대 30만 항목까지만 걷는다(truncated). 재시도 없음(디스크 걷기를 두 번 돌리지 않는다).
  // 목록은 listExts만, 개수는 countExts까지.
  treeFilesByExt: (projectId: string, listExts: string[], countExts: string[]) =>
    call<TreeKindFileList>("tree_files_by_ext", { projectId, listExts, countExts }, { attempts: 1, timeoutMs: 60_000 }),
  // ---- DB 탐색기 ----
  dbListConnections: () => call<DbConnection[]>("db_list_connections"),
  dbSaveConnection: (connection: DbConnection, password: string | null) =>
    callMutating<DbConnection>("db_save_connection", {
      payload: { connection, password },
    }),
  dbDeleteConnection: (id: string) =>
    callMutating<void>("db_delete_connection", { id }),
  dbConnect: (id: string) => callMutating<void>("db_connect", { id }, 60_000),
  dbDisconnect: (id: string) => callMutating<void>("db_disconnect", { id }),
  dbDatabases: (id: string) =>
    callMutating<string[]>("db_databases", { id }, 60_000),
  dbTables: (id: string, database: string) =>
    callMutating<string[]>("db_tables", { id, database }, 60_000),
  // 테이블별 행 수(통계 값, 뷰·Redis 키는 빠진다). 조회만 — 큰 DB 는 느려 재시도하지 않는다.
  dbTableCounts: (id: string, database: string) =>
    call<Record<string, number>>("db_table_counts", { id, database }, { timeoutMs: 60_000, attempts: 1 }),
  dbQuery: (id: string, database: string, query: string, limit: number) =>
    callMutating<DbResult>("db_query", { id, database, query, limit }, 120_000),
  dbTableMeta: (id: string, database: string, table: string) =>
    callMutating<TableMeta>("db_table_meta", { id, database, table }, 60_000),
  // 조회지만 서버가 인덱스를 훑는다 — 재시도하면 같은 일을 겹쳐 시킨다. Rust 쪽 제한(120초)보다 길게 둔다.
  dbIndexFragmentation: (id: string, database: string, table: string, index: string) =>
    callMutating<IndexFragmentation | null>("db_index_fragmentation", { id, database, table, index }, 130_000),
  dbExplain: (id: string, database: string, query: string) =>
    callMutating<string>("db_explain", { id, database, query }, 60_000),
  // 결과가 한 테이블의 행인지·어느 키로 행을 겨냥할지 판정(조회만). 느린 DB 메타 조회라 재시도하지 않는다.
  dbEditTarget: (id: string, database: string, query: string, columns: string[]) =>
    call<DbEditTarget>("db_edit_target", { id, database, query, columns }, { timeoutMs: 60_000, attempts: 1 }),
  // 키가 정확히 한 행에 맞을 때만 바꾼다(아니면 되돌리고 오류). 셀 하나 편집도 values 한 개로 이것을 쓴다.
  dbUpdateRow: (id: string, database: string, table: string, pk: DbCellValue[], values: DbCellValue[]) =>
    callMutating<void>("db_update_row", { id, database, table, pk, values }, 60_000),
  dbDeleteRow: (id: string, database: string, table: string, pk: DbCellValue[]) =>
    callMutating<void>("db_delete_row", { id, database, table, pk }, 60_000),
  dbInsertRow: (
    id: string,
    database: string,
    table: string,
    values: { col: string; value: unknown }[],
  ) =>
    callMutating<void>(
      "db_insert_row",
      { id, database, table, values },
      60_000,
    ),
  // DROP TABLE — 파괴적, 재시도 금지.
  dbDropTable: (id: string, database: string, table: string) =>
    callMutating<void>("db_drop_table", { id, database, table }, 60_000),
  dbProcedures: (id: string, database: string) =>
    callMutating<string[]>("db_procedures", { id, database }, 60_000),
  dbProcParams: (id: string, database: string, proc: string) =>
    callMutating<ProcParam[]>("db_proc_params", { id, database, proc }, 60_000),
  // ERD 스키마 읽기(db/erd_schema.rs) — 테이블·컬럼·PK·FK 를 한 번에. 큰 DB 는 느려서 재시도하지 않는다(같은 무거운 조회를 두 번 줄 세울 뿐).
  erdDbSchemaRead: (connectionId: string, database: string) =>
    call<ErdDbSchema>("erd_db_schema_read", { connectionId, database }, { timeoutMs: 120_000, attempts: 1 }),

  // ---- ERD(commands/erd.rs — DOCS/erd-design.md §5) ----
  // 저장은 <data_root>/erd/ 의 JSON 파일이다. 변경 커맨드는 파일을 한 번 읽고-고치고-원자적으로 쓴다.
  erdProductLinesList: () => call<ErdProductLine[]>("erd_product_lines_list"),
  /** 같은 이름이 있으면 새로 만들지 않고 그것을 돌려준다. */
  erdProductLineCreate: (input: ErdProductLineCreate) =>
    callMutating<ErdProductLine>("erd_product_line_create", { input }),
  /** 다른 제품군과 이름이 겹치면 CONFLICT. */
  erdProductLineUpdate: (productLineId: string, patch: ErdProductLinePatch) =>
    callMutating<ErdProductLine>("erd_product_line_update", { productLineId, patch }),
  /** 이 제품군을 쓰던 ERD 는 미분류(productLineId = null)가 된다. */
  erdProductLineDelete: (productLineId: string) =>
    callMutating<void>("erd_product_line_delete", { productLineId }),
  erdProductLinesReorder: (orders: ErdProductLineOrder[]) =>
    callMutating<void>("erd_product_lines_reorder", { orders }),

  erdProjectsList: () => call<ErdProjectSummary[]>("erd_projects_list"),
  erdProjectGet: (projectId: string) => call<ErdProjectFull>("erd_project_get", { projectId }),
  erdProjectCreate: (input: ErdProjectCreate) => callMutating<ErdProject>("erd_project_create", { input }),
  erdProjectUpdate: (projectId: string, patch: ErdProjectPatch) =>
    callMutating<ErdProject>("erd_project_update", { projectId, patch }),
  /** 이 프로젝트를 원본(baseProjectId)으로 삼던 버전들은 baseProjectId = null 로 정리된다. */
  erdProjectDelete: (projectId: string) => callMutating<void>("erd_project_delete", { projectId }),
  /** 테이블·컬럼·관계·메모 전체 복제(id 재발급), 이름에 "(복사본)" 이 붙는다. */
  erdProjectDuplicate: (projectId: string) => callMutating<ErdProject>("erd_project_duplicate", { projectId }),
  /** 깊은 복사 + version·baseProjectId 지정. 이름은 그대로(또는 input.name). */
  erdProjectNewVersion: (projectId: string, input: ErdNewVersionRequest) =>
    callMutating<ErdProject>("erd_project_new_version", { projectId, input }),
  erdProjectCompare: (baseId: string, targetId: string) =>
    call<ErdCompareResult>("erd_project_compare", { baseId, targetId }),
  /** DDL·JSON·DB 스키마에서 만든 요청을 새 프로젝트로 저장한다(임시 id → 새 id 매핑). */
  erdProjectImport: (input: ErdImportRequest) => callMutating<ErdProject>("erd_project_import", { input }),
  /** 스키마 다시 읽기 — 같은 이름(대소문자 무시) 테이블은 위치·색을 지키고 컬럼을 DB 기준으로 맞춘다. */
  erdProjectSyncSchema: (projectId: string, input: ErdImportRequest) =>
    callMutating<ErdSyncSummary>("erd_project_sync_schema", { projectId, input }),
  /** 네이티브 저장 대화상자를 Rust 가 띄우고 거기 쓴다. 취소하면 null, 저장하면 그 경로. 대화상자가 떠 있는 동안 기다린다. */
  erdExportSave: (suggestedName: string, payload: ErdExportPayload) =>
    callMutating<string | null>("erd_export_save", { suggestedName, payload }, 30 * 60_000),

  erdTableCreate: (projectId: string, input: ErdTableCreate) =>
    callMutating<ErdTable>("erd_table_create", { projectId, input }),
  erdTableUpdate: (projectId: string, tableId: string, patch: ErdTablePatch) =>
    callMutating<ErdTable>("erd_table_update", { projectId, tableId, patch }),
  /** 그 테이블에 물린 관계도 함께 지운다. */
  erdTableDelete: (projectId: string, tableId: string) =>
    callMutating<void>("erd_table_delete", { projectId, tableId }),
  /** 자동 정렬·자동 색상 — 여러 테이블을 파일 한 번 쓰기로. 없는 tableId 는 건너뛴다. */
  erdTablesUpdate: (projectId: string, items: ErdTableBulkPatch[]) =>
    callMutating<void>("erd_tables_update", { projectId, items }),

  erdColumnCreate: (projectId: string, tableId: string, input: ErdColumnCreate) =>
    callMutating<ErdColumn>("erd_column_create", { projectId, tableId, input }),
  erdColumnUpdate: (projectId: string, columnId: string, patch: ErdColumnPatch) =>
    callMutating<ErdColumn>("erd_column_update", { projectId, columnId, patch }),
  /** 그 컬럼에 물린 관계도 함께 지운다. */
  erdColumnDelete: (projectId: string, columnId: string) =>
    callMutating<void>("erd_column_delete", { projectId, columnId }),
  erdColumnsReorder: (projectId: string, tableId: string, orders: ErdColumnOrder[]) =>
    callMutating<void>("erd_columns_reorder", { projectId, tableId, orders }),

  erdRelationCreate: (projectId: string, input: ErdRelationCreate) =>
    callMutating<ErdRelation>("erd_relation_create", { projectId, input }),
  erdRelationUpdate: (projectId: string, relationId: string, patch: ErdRelationPatch) =>
    callMutating<ErdRelation>("erd_relation_update", { projectId, relationId, patch }),
  erdRelationDelete: (projectId: string, relationId: string) =>
    callMutating<void>("erd_relation_delete", { projectId, relationId }),

  erdMemoCreate: (projectId: string, input: ErdMemoCreate) =>
    callMutating<ErdMemo>("erd_memo_create", { projectId, input }),
  erdMemoUpdate: (projectId: string, memoId: string, patch: ErdMemoPatch) =>
    callMutating<ErdMemo>("erd_memo_update", { projectId, memoId, patch }),
  erdMemoDelete: (projectId: string, memoId: string) =>
    callMutating<void>("erd_memo_delete", { projectId, memoId }),

  getNotes: () => call<NotesMap>("get_notes"),
  addMemo: (projectId: string, memoId: string, category?: string) =>
    callMutating<Memo>("add_memo", { projectId, memoId, category: category ?? null }),
  updateMemo: (projectId: string, memoId: string, text: string) =>
    callMutating<Memo | null>("update_memo", { projectId, memoId, text }),
  deleteMemo: (projectId: string, memoId: string) =>
    callMutating<void>("delete_memo", { projectId, memoId }),
  /** 메모 하나의 카테고리 지정. null = 미분류. */
  setMemoCategory: (projectId: string, memoId: string, category: string | null) =>
    callMutating<Memo | null>("set_memo_category", { projectId, memoId, category }),
  setMemoFavorite: (projectId: string, memoId: string, favorite: boolean) =>
    callMutating<Memo | null>("set_memo_favorite", { projectId, memoId, favorite }),
  /** 카테고리 이름 바꾸기(그 이름의 메모 일괄 갱신). to 가 null 이면 해제 — 메모는 남는다. */
  renameMemoCategory: (projectId: string, from: string, to: string | null) =>
    callMutating<void>("rename_memo_category", { projectId, from, to }),
  /** 메모 링크 — 메모를 마크다운으로 내보낸 파일(`memo-links/<memoId>.md`)을 쓰고 절대 경로를 돌려준다. */
  writeMemoLink: (projectId: string, memoId: string) =>
    callMutating<string>("write_memo_link", { projectId, memoId }),
  // 메모 이미지(commands/note_images.rs) — 본문은 raw PNG · JPEG 바이트(16MB 상한), id 는 헤더. 재시도 금지(같은 id 두 번 = AlreadyExists).
  noteImagePut: (id: string, bytes: Uint8Array) =>
    callMutating<void>("note_image_put", bytes, 60_000, { headers: { "x-gpv-note-image-id": id } }),
  // 받은 ArrayBuffer 를 transfer 하지 마라 — call 은 같은 인자의 진행 중 호출을 합쳐서, 한쪽이 넘기면 다른 쪽이 빈 버퍼를 받는다.
  // 합치기는 켜 둔다: 같은 이미지가 메모에 여러 번 나오면 한 번만 읽는다.
  // avifAsJpeg = 옛 AVIF 를 못 그리는 웹뷰용 — 백엔드가 사용자의 FFmpeg 로 바꿔 준다(다른 형식은 그대로 온다).
  noteImageGet: (id: string, avifAsJpeg = false) =>
    call<ArrayBuffer | number[]>("note_image_get", { id, avifAsJpeg }, { timeoutMs: 30_000, attempts: 1 }).then(rawResponseBytes),

  /** PNG 바이트 → AVIF 바이트(commands/still_image.rs). 사용자의 FFmpeg 로 굽는다 — 없거나 AV1 인코더가 없으면 TOOL_NOT_FOUND. */
  imageEncodeAvif: (png: Uint8Array, quality: number, alpha: boolean) =>
    callMutating<ArrayBuffer | number[]>("image_encode_avif", png, 180_000, {
      headers: { "x-gpv-quality": String(quality), "x-gpv-alpha": alpha ? "1" : "0" },
    }).then(rawResponseBytes),

  // ---- 할 일 (commands/todos.rs) ----
  getTodos: () => call<Todo[]>("get_todos"),
  addTodo: (todoId: string, text: string) =>
    callMutating<Todo>("add_todo", { todoId, text }),
  updateTodoText: (todoId: string, text: string) =>
    callMutating<Todo | null>("update_todo_text", { todoId, text }),
  setTodoDone: (todoId: string, done: boolean) =>
    callMutating<Todo | null>("set_todo_done", { todoId, done }),
  deleteTodo: (todoId: string) => callMutating<void>("delete_todo", { todoId }),
  // 타이틀바 폴링 — 사용자 클릭에 양보(background), 재시도 없음, 짧은 타임아웃
  sysMetrics: () =>
    call<SysMetrics>("sys_metrics", undefined, {
      lane: "background",
      attempts: 1,
      timeoutMs: 4000,
    }),
  // 리소스 모니터 팝업 폴링 — 틱당 커맨드 1개(totals 포함 배치, 동시 invoke 유실 회피).
  // sysMetrics와 동일 규약: background 레인, 재시도 없음(다음 틱이 자기치유), 짧은 타임아웃.
  sysProcessSnapshot: (
    sortBy: ProcSortKey,
    limit: number,
    groupByName: boolean,
  ) =>
    call<ProcessSnapshot>(
      "sys_process_snapshot",
      { sortBy, limit, groupByName },
      { lane: "background", attempts: 1, timeoutMs: 4000 },
    ),
  // 리소스 모니터 팝업 창(싱글턴 라벨 "sysmon") — origin 전달은 floating.ts 전례와 동일.
  openSysmonWindow: () =>
    invoke<void>("open_sysmon_window", { origin: window.location.origin }),
  // 프로세스 아이콘 배치 조회 — 캐시에 없는 exe 경로만 추출(정적이라 세션당 1회). background 레인.
  getProcessIcons: (paths: string[]) =>
    call<Record<string, string>>(
      "get_process_icons",
      { paths },
      { lane: "background", attempts: 1, timeoutMs: 6000 },
    ),
  // 작업 끝내기 — pid 목록 종료(프론트가 파괴적 확인 후 호출). 실패 pid는 결과로 안내.
  killProcesses: (pids: number[]) =>
    callMutating<KillOutcome>("kill_processes", { pids }),
  // 시스템 정보 탭 — 탭을 열 때 1회 수집하고 백엔드가 캐시한다(force로 재수집).
  // PowerShell CIM/system_profiler 기동이 수 초라 타임아웃만 길게, 나머지는 폴링 커맨드와
  // 같은 규약(background 레인, 재시도 없음 — 실패는 "수집 실패"로 보여주고 사용자가 재시도).
  sysInfoStatic: (force = false) =>
    call<SystemInfo>(
      "sys_info_static",
      { force },
      { lane: "background", attempts: 1, timeoutMs: 30_000 },
    ),
  // ---- 리소스 모니터 PC 관리 (pc_care/*.rs, DOCS/pc-care-design.md) ----
  // ── pc_care: health ──
  // 디스크마다 IOCTL 몇 번(USB는 거절이 빠르다) — smartctl을 쓰는 OS는 디스크당 수 초라 길게.
  diskHealthList: () =>
    call<DiskHealth[]>("disk_health_list", {}, { lane: "background", attempts: 1, timeoutMs: 60_000 }),
  gpuTemperatures: () =>
    call<GpuTemperatures>("gpu_temperatures", {}, { lane: "background", attempts: 1, timeoutMs: 4000 }),
  // 프로세스 탭 머리 2초 폴링 — 공유 메모리 한 번 읽기/sysfs 몇 개라 가볍다.
  cpuTemperature: () =>
    call<CpuTemperature>("cpu_temperature", {}, { lane: "background", attempts: 1, timeoutMs: 4000 }),
  crashHistoryList: () =>
    call<CrashHistory>("crash_history_list", {}, { lane: "background", attempts: 1, timeoutMs: 25_000 }),
  // ── pc_care: startup ──
  startupList: () =>
    call<StartupList>("startup_list", {}, { lane: "background", attempts: 1, timeoutMs: 15_000 }),
  startupSetEnabled: (id: string, enabled: boolean, elevate: boolean) =>
    callMutating<void>("startup_set_enabled", { id, enabled, elevate }),
  scheduledTasksList: (includeMicrosoft: boolean) =>
    call<ScheduledTaskList>(
      "scheduled_tasks_list",
      { includeMicrosoft },
      { lane: "background", attempts: 1, timeoutMs: 30_000 },
    ),
  scheduledTaskSetEnabled: (path: string, enabled: boolean, elevate: boolean) =>
    callMutating<void>("scheduled_task_set_enabled", { path, enabled, elevate }),
  scheduledTaskRun: (path: string, elevate: boolean) =>
    callMutating<void>("scheduled_task_run", { path, elevate }),
  // ── pc_care: services ──
  servicesList: (includeMicrosoft: boolean) =>
    call<ServicesList>(
      "services_list",
      { includeMicrosoft },
      { lane: "background", attempts: 1, timeoutMs: 20_000 },
    ),
  // 서비스마다 최대 20초씩 기다릴 수 있어(중지→시작) 기본 3분으로는 큰 묶음이 잘린다.
  servicesControlBatch: (names: string[], action: ServiceAction, elevate: boolean) =>
    callMutating<ServiceControlOutcome[]>("services_control_batch", { names, action, elevate }, 600_000),
  serviceSetStartType: (name: string, startType: ServiceStartTypeChoice, elevate: boolean) =>
    callMutating<void>("service_set_start_type", { name, startType, elevate }),
  // ── pc_care: programs ──
  // 레지스트리 수백 키(Windows)·dpkg 수천 줄(Linux) — 수 초 걸릴 수 있다.
  installedAppsList: () =>
    call<InstalledApp[]>(
      "installed_apps_list",
      {},
      { lane: "background", attempts: 1, timeoutMs: 30_000 },
    ),
  /** 제거 프로그램 실행까지만(끝을 기다리지 않는다) — 관리자 매니페스트면 UAC 응답까지 막힌다. */
  installedAppUninstall: (id: string) =>
    callMutating<void>("installed_app_uninstall", { id }),
  activexList: () =>
    call<ActiveXList>("activex_list", {}, { lane: "background", attempts: 1, timeoutMs: 15_000 }),
  /** 항상 승격 — 파일마다 UAC 창(60초씩)이 뜰 수 있어 길게 둔다. */
  activexRemove: (clsid: string) =>
    callMutating<void>("activex_remove", { clsid }, 600_000),
  // ── pc_care: network ──
  // 2초 폴링 — 재시도 없이 다음 회차를 기다린다. 표 4개 + 프로세스 이름이라 보통 수십 ms.
  netConnectionsList: () =>
    call<NetConnectionsSnapshot>("net_connections_list", {}, { lane: "background", attempts: 1, timeoutMs: 15_000 }),
  /** 권한이 없으면 PERMISSION_DENIED — elevate=true 로 다시 부르면 UAC · pkexec 창이 뜬다. */
  netConnectionClose: (localAddr: string, localPort: number, remoteAddr: string, remotePort: number, elevate: boolean) =>
    callMutating<void>("net_connection_close", { localAddr, localPort, remoteAddr, remotePort, elevate }, 90_000),
  /** 주소 최대 256개. 백엔드는 3초만 기다리고 못 푼 주소는 pending 으로 준다(계속 풀어 10분 캐시). */
  netResolveHosts: (addrs: string[]) =>
    call<NetHostName[]>("net_resolve_hosts", { addrs }, { lane: "background", attempts: 1, timeoutMs: 15_000 }),
  /** IANA → 지역 등록 기관 두 번 묻는다(각 8초 상한). 공인 주소만. */
  netWhois: (addr: string) => call<NetWhois>("net_whois", { addr }, { attempts: 1, timeoutMs: 30_000 }),
  /** Windows 만 의미 있다 — 관리자 도우미가 커널 ETW 세션을 연다(UAC 창). 그 뒤 목록에 바이트가 붙는다. */
  netTrafficStart: () => callMutating<void>("net_traffic_start", {}, 180_000),
  netTrafficStop: () => callMutating<void>("net_traffic_stop", {}, 10_000),
  // ── pc_care: tools ──
  // 파일 잠금 찾기 — 조회 전용. 폴더는 Restart Manager 등록·프로세스 작업 폴더 조사가 수 초라 길게.
  fileLockers: (path: string) =>
    call<FileLockReport>(
      "file_lockers",
      { path },
      { lane: "background", attempts: 1, timeoutMs: 30_000 },
    ),
  // 정리 가능 공간 검사 — 후보마다 3초 상한으로 센다(병렬).
  cleanupScan: () =>
    call<CleanupCandidate[]>("cleanup_scan", undefined, {
      lane: "background",
      attempts: 1,
      timeoutMs: 30_000,
    }),
  // 정리 실행 — 캐시가 수십만 파일이면 수 분이 걸린다. 경로는 서버의 고정 후보표에서 id로만 고른다.
  cleanupRun: (ids: string[]) =>
    callMutating<CleanupResult>("cleanup_run", { ids }, 600_000),
  // ---- 디스크 용량 분석 (disk_scan.rs) ----
  // 스캔 대상 후보 볼륨 — 클릭 시 1회 열거.
  diskRoots: () =>
    call<DiskRoot[]>("disk_roots", undefined, { attempts: 1, timeoutMs: 10_000 }),
  // 스캔 시작 — 장시간 잡. 진행·종결은 Channel(250ms 스로틀, 마지막 메시지 done=true).
  // 스캔마다 새 Channel을 만든다(재사용 시 출력 영구 정지 — CLAUDE.md 함정).
  diskScanStart: (path: string, onProgress: (s: DiskScanStatus) => void) => {
    const ch = new Channel<string>();
    ch.onmessage = (raw) => {
      try {
        onProgress(JSON.parse(raw) as DiskScanStatus);
      } catch {
        /* 형식 오류 무시 */
      }
    };
    return invoke<void>("disk_scan_start", { path, onProgress: ch });
  },
  diskScanCancel: () => invoke<void>("disk_scan_cancel"),
  // 창 재오픈 시 재동기화 — 진행 중이면 진행값, 완료면 결과 요약.
  diskScanStatus: () =>
    call<DiskScanStatus>("disk_scan_status", undefined, {
      lane: "background",
      attempts: 1,
      timeoutMs: 4000,
    }),
  // 스캔 결과에서 폴더 1개의 자식 목록(폴더=캐시, 파일=live). 클릭 응답 — interactive 기본 레인.
  diskChildren: (rel: string) =>
    call<DiskListing>("disk_children", { rel }, { attempts: 1, timeoutMs: 20_000 }),
  diskTopFiles: (limit: number) =>
    call<DiskTopFile[]>("disk_top_files", { limit }, { attempts: 1, timeoutMs: 10_000 }),
  // 트리맵 — rel 하위 depth 레벨(레벨당 상위 24, 예산 1500 타일)을 중첩 JSON으로.
  diskTreemap: (rel: string, depth: number) =>
    call<DiskTreemapNode>("disk_treemap", { rel, depth }, { attempts: 1, timeoutMs: 20_000 }),
  // 스캔 결과의 항목 하나 삭제 — 큰 폴더 영구 삭제는 수 분 걸릴 수 있어 시한을 길게(재시도 없음).
  diskDeleteEntry: (path: string, mode: DiskDeleteMode) =>
    callMutating<DiskDeleteResult>("disk_delete_entry", { path, mode }, 60 * 60_000),
  // 스캔 결과 안의 파일을 앱 뷰어·기본 앱으로 열 수 있게 그 폴더를 허용 목록에 넣는다(리소스 모니터 창만).
  diskOpenGrant: (path: string) => callMutating<DiskOpenGrant>("disk_open_grant", { path }),
  // 파일 위치 열기 — 탐색기에서 폴더 열고 그 파일 선택(리소스 모니터).
  revealPath: (path: string) => callMutating<void>("reveal_path", { path }),
  // 레포 안 파일의 위치 열기(오디오 플레이어) — 백엔드가 레포 밖 경로를 거절한다.
  revealInRepo: (projectId: string, relPath: string) =>
    callMutating<void>("reveal_in_repo", { projectId, relPath }),

  // ---- 화면 캡쳐 (commands/capture.rs · DOCS/screen-capture-design.md) ----
  // 단축키와 같은 동작을 IPC로도 연다(설정의 "지금 캡쳐"·e2e).
  captureTrigger: () => invoke<void>("capture_trigger"),
  // 오버레이가 마운트 직후 현재 세션을 당겨 간다 — 창을 **처음 만든** 순간에는 아직 리스너가
  // 없어 capture://begin 이벤트가 유실되기 때문이다(두 경로가 같은 상태로 수렴).
  captureCurrent: () => invoke<CaptureSession | null>("capture_current"),
  // 새 프레임을 실제로 그린 뒤 부른다 → 백엔드가 그때 창을 띄운다. 먼저 띄우면 첫 캡쳐엔
  // 웹뷰 로딩 중 검은 전체화면이, 두 번째부터는 직전 캡쳐 잔상이 보인다.
  captureOverlayReady: (id: string) => invoke<void>("capture_overlay_ready", { id }),
  // 확정 — 원본에서 잘라 클립보드로 직행하고 오버레이를 닫는다. 픽셀이 프론트를 거치지 않는다.
  // 자동 저장이 켜져 있으면 스크린샷 폴더에 잡은 PNG 경로(내용은 반환 뒤 채워진다 — capture://saved), 아니면 null.
  captureToClipboard: (id: string, rect: CaptureRect) =>
    invoke<string | null>("capture_to_clipboard", { id, rect }),
  captureCancel: (id: string) => invoke<void>("capture_cancel", { id }),
  // ---- 화면 녹화 (commands/record.rs) ---- 녹화 단축키와 같다: 녹화 중이면 정지, 아니면 영역 선택을 연다.
  recordTrigger: () => invoke<void>("record_trigger"),
  // 오버레이에서 영역 확정 → ffmpeg 시작, 오버레이는 컨트롤 바로 줄어든다. 실패는 record://failed 로도 온다.
  recordStart: (id: string, rect: CaptureRect) => invoke<RecordStarted>("record_start", { id, rect }),
  // 정지 — ffmpeg 가 마무리할 때까지(최대 10초) 기다린다. 결과는 record://saved · record://failed.
  // 카운트다운 중이면 취소다 — 파일 없이 record://cancelled.
  recordStop: () => invoke<void>("record_stop"),
  // 카운트다운 중엔 오류다(아직 녹화가 없다). 반환 = 바뀐 뒤의 일시정지 상태.
  recordPause: (paused: boolean) => invoke<boolean>("record_pause", { paused }),
  recordAudioDevices: () => invoke<string[]>("record_audio_devices"),
  recordDefaultDirs: () => invoke<RecordDefaultDirs>("record_default_dirs"),
  // Claude 계정 사용량 — 계정 사용량 API(3분 캐시, 429 면 더 쉰다), 못 쓰면 statusline.js 다리 파일(claude_usage.rs). 없으면 null.
  // 시한은 백엔드 HTTP 시한(8초)보다 넉넉히.
  claudeUsage: () =>
    call<AgentUsage | null>(
      "claude_usage",
      {},
      { lane: "background", attempts: 1, timeoutMs: 12_000 },
    ),
  codexUsage: () =>
    call<AgentUsage | null>("codex_usage", {}, { lane: "background", attempts: 1, timeoutMs: 12_000 }),
  // 작업 완료 알림 본문용 — 그 에이전트(Claude 전사·Codex rollout)의 프로젝트 최신 세션 마지막 AI 텍스트(없으면 null).
  lastAgentMessage: (agent: SessionAgent, projectPath: string) =>
    call<string | null>(
      "last_agent_message",
      { agent, projectPath },
      { lane: "background", attempts: 1, timeoutMs: 3000 },
    ),
  // Claude·Codex 세션 기록 — 첫 스캔은 기록 전체(GB 단위)를 훑어 몇 초 걸린다(이후는 바뀐 파일만).
  // 재시도는 백엔드 스캔을 두 번 돌리므로 1회.
  agentSessionsList: () =>
    call<AgentSessionList>("agent_sessions_list", {}, { attempts: 1, timeoutMs: 90_000 }),
  // projectDir 은 Claude 만 쓴다 — Codex 는 백엔드가 id 로 rollout 을 찾는다.
  agentSessionDetail: (agent: SessionAgent, projectDir: string, id: string) =>
    call<AgentSessionDetail>("agent_session_detail", { agent, projectDir, id }, { attempts: 1, timeoutMs: 20_000 }),
  // 탐색기를 띄우는 부작용이 있다 — 재시도하면 창이 두 번 뜬다(revealPath 와 같은 이유).
  agentSessionReveal: (agent: SessionAgent, projectDir: string, id: string) =>
    callMutating<void>("agent_session_reveal", { agent, projectDir, id }),
  // 코드 지도 — 큰 저장소는 git diff 만 20초 넘게 걸린다(추적 파일 9만 3천 개에서 실측). Rust 쪽 git 제한(60초)보다 길게 잡는다.
  // 재시도하면 같은 스캔을 다시 돌리므로 1회.
  codeMapScan: (projectId: string, source: CodeMapSource) =>
    call<CodeMapScan>("code_map_scan", { projectId, source }, { attempts: 1, timeoutMs: 90_000 }),
  // 세션 내용 검색 — 색인 갱신을 깨우기만 하고 지금 색인에 든 것으로 답한다(갱신은 한 번에 하나라 재시도해도 겹치지 않는다).
  sessionSearchQuery: (query: string, limit?: number) =>
    call<SessionSearchResult>("session_search_query", { query, limit }),
  sessionSearchStatus: () => call<SessionSearchStatus>("session_search_status", {}),
  // 식별자 질의거나 모델이 없으면 null. 서버 첫 기동이 수 초(CPU 전용이면 채우기 묶음 뒤에 줄 서 더)라 기본 8초 타임아웃은
  // 늘리고, 느린 서버에 같은 질의를 세 번 쌓지 않게 재시도는 하지 않는다.
  sessionSearchSemanticQuery: (query: string, limit?: number) =>
    call<SessionSemanticResult | null>(
      "session_search_semantic_query",
      { query, limit },
      { timeoutMs: 60_000, attempts: 1 },
    ),
  // 진행 이름: 런타임 "runtime" | "runtime-cpu", 모델 "session-search-model" — 취소는 llmDownloadCancel(name).
  // 재시도 절대 금지(중복 실행은 수백 MB 낭비).
  sessionSearchModelDownload: (onProgress?: (p: LlmProgress) => void) =>
    callMutating<SessionSearchStatus>(
      "session_search_model_download",
      { onProgress: progressChannel(onProgress) },
      60 * 60_000,
    ),
  sessionSearchModelDelete: () => callMutating<SessionSearchStatus>("session_search_model_delete", {}),
  // 도는 갱신 · 채우기를 멈추게 하고 기다린다 — 수 초 걸릴 수 있다.
  sessionSearchIndexReset: () => callMutating<SessionSearchStatus>("session_search_index_reset", {}, 120_000),
  // 꺼내면 백엔드가 지운다(1회성) — 재시도하면 두 번째는 null 이라 이어서 열기를 잃는다.
  agentResumeTake: (termId: string) =>
    callMutating<AgentResumeRec | null>("agent_resume_take", { termId }),
  agentResumeForget: (termId: string) =>
    callMutating<void>("agent_resume_forget", { termId }),
  agentTermModels: () => call<Record<string, AgentTermModel>>("agent_term_models"),
  /** termId → 채팅으로 볼 수 있는가. 에이전트가 없는 터미널은 빠진다. */
  agentChatTerms: () => call<Record<string, AgentChatTermAgent>>("agent_chat_terms"),
  /** 이 터미널의 에이전트 대화 — `after` 뒤에 붙은 것, `before` 는 그 앞의 것. `fresh` 는 터미널 → 세션 캐시(5초)를 건너뛴다(보내기 직전).
   *  부르는 쪽이 0.7초마다 다시 묻는다 — 실패해도 재시도하지 않는다. */
  agentChatRead: (termId: string, q: { after?: AgentChatCursor; before?: number; fresh?: boolean } = {}) =>
    call<AgentChatRead>(
      "agent_chat_read",
      { termId, after: q.after ?? null, before: q.before ?? null, fresh: q.fresh ?? false },
      { attempts: 1, timeoutMs: 15_000 },
    ),
  /** 채팅 입력칸의 `@` 목록 · `/` 목록(스킬 등 이 PC 에서 더해진 것) · 답 속의 경로가 가리키는 파일. */
  agentChatFiles: (termId: string) => call<AgentChatFiles>("agent_chat_files", { termId }, { timeoutMs: 20_000 }),
  agentChatCommands: (termId: string) => call<AgentChatCommand[]>("agent_chat_commands", { termId }),
  agentChatFindFile: (termId: string, path: string) =>
    call<{ projectId: string; path: string } | null>("agent_chat_find_file", { termId, path }, { timeoutMs: 20_000 }),
  /** termId → 그 터미널 셸에서 지금 도는 ssh 의 접속 대상(`user@host` 꼴, 못 읽었으면 빈 문자열). ssh 가 없으면 키가 없다. */
  termSshSessions: () => call<Record<string, string>>("term_ssh_sessions"),

  // ---- 변경 커맨드 (재시도 없음) ----
  stageFiles: (projectId: string, paths: string[]) =>
    callMutating<void>("stage_files", { projectId, paths }),
  unstageFiles: (projectId: string, paths: string[]) =>
    callMutating<void>("unstage_files", { projectId, paths }),
  discardFiles: (projectId: string, tracked: string[], untracked: string[]) =>
    callMutating<void>("discard_files", { projectId, tracked, untracked }),
  commit: (projectId: string, message: string, amend: boolean) =>
    callMutating<void>("commit", { projectId, message, amend }),
  push: (projectId: string, setUpstream: boolean) =>
    callMutating<void>("push", { projectId, setUpstream }),
  pull: (projectId: string) => callMutating<void>("pull", { projectId }),
  fetch: (projectId: string) => callMutating<void>("fetch", { projectId }),
  // 원격 새로고침(배경 fetch) 트리거 — 백엔드가 즉시 반환하고 백그라운드로 진행한다.
  // projectIds 비면 전체, force=false면 60초 스로틀(백엔드 판정). 결과는 이벤트/statuses로.
  refreshRemotes: (projectIds: string[], force = false) =>
    callMutating<void>("refresh_remotes", { projectIds, force }),

  // ---- API 클라이언트 (commands/http.rs) ----
  // 비멱등 네트워크 호출 — callMutating(재시도 금지). requestId는 프론트 UUID라
  // invoke 응답이 유실돼도 "아는 id"로 httpCancel 가능(고아 in-flight 방지).
  httpRequest: (reqId: string, prepared: PreparedRequest) =>
    callMutating<HttpResponse>(
      "http_request",
      { requestId: reqId, req: prepared },
      120_000,
    ),
  // 진행 중 요청 취소 — 멱등(없으면 백엔드 no-op).
  httpCancel: (reqId: string) =>
    callMutating<void>("http_cancel", { requestId: reqId }, 8_000),

  // ---- Rust target 용량 (commands/disk.rs) ----
  // 배치: 전 프로젝트의 target 용량을 한 invoke로. 거대 디렉토리 열거가 수 초 걸릴 수
  // 있어 타임아웃을 넉넉히, background 레인, 재시도 없음(다음 새로고침이 재조회).
  getTargetSizes: (projectIds: string[]) =>
    call<TargetSize[]>("get_target_sizes", { projectIds }, {
      timeoutMs: 60_000,
      attempts: 1,
      lane: "background",
    }),
  // target 디렉토리 통째 삭제(= cargo clean). 대용량 삭제는 오래 걸릴 수 있어 길게.
  cleanTarget: (projectId: string) =>
    callMutating<CleanResult>("clean_target", { projectId }, 300_000),
  // 배치: 전 프로젝트의 폴더 전체 용량. 거대 트리 워크가 수 초 걸릴 수 있어 길게,
  // background 레인, 재시도 없음(다음 새로고침이 재조회). get_target_sizes와 동형.
  getProjectSizes: (projectIds: string[]) =>
    call<ProjectSize[]>("get_project_sizes", { projectIds }, {
      timeoutMs: 120_000,
      attempts: 1,
      lane: "background",
    }),

  // ---- 진단/로그 (commands/diagnostics.rs) ----
  openLogsFolder: () => callMutating<void>("open_logs_folder", {}),
  getLogStatus: () =>
    call<LogStatus>("get_log_status", undefined, {
      lane: "background",
      attempts: 1,
      timeoutMs: 6000,
    }),
  readCrashLog: (maxBytes: number) =>
    call<string>("read_crash_log", { maxBytes }, {
      attempts: 1,
      timeoutMs: 10_000,
    }),
  clearCrashLog: () => callMutating<void>("clear_crash_log", {}),

  // ---- 헬스 조기경보 (health/mod.rs) ----
  // 현재 메모리 압박·프로세스 수 스냅샷. 백그라운드 레인 — 압박 상황에서 UI를 막지 않는다.
  healthSnapshot: () =>
    call<HealthSnapshot | null>("health_snapshot", undefined, {
      lane: "background",
      attempts: 1,
      timeoutMs: 6000,
    }),
  // 지난 실행이 비정상 종료(OOM 강제 종료 등)였는지 + 그 시점 상태.
  healthPrevSession: () =>
    call<PrevSession>("health_prev_session", undefined, {
      lane: "background",
      attempts: 1,
      timeoutMs: 6000,
    }),

  // ---- AI 완료 외부 알림 (commands/notify.rs) ----
  // 시크릿(웹훅 URL·SMTP 비번)을 OS 키링에 저장/제거. 빈 문자열이면 제거.
  notifySetSecret: (kind: NotifySecret, value: string) =>
    callMutating<void>("notify_set_secret", { kind, value }),
  // 시크릿 저장 여부 — UI에서 "저장됨" 표시용.
  notifyHasSecret: (kind: NotifySecret) =>
    call<boolean>("notify_has_secret", { kind }),
  // 설정된 한 채널로 테스트 알림 전송(설정 화면 "테스트").
  notifyTest: (channel: NotifySecret) =>
    callMutating<void>("notify_test", { channel }, 30_000),
  // working→done 엣지에서 활성 외부 채널(Slack/email)로 팬아웃. 실패는 호출 측이 무시한다.
  notifyExternal: (title: string, body: string) =>
    callMutating<void>("notify_external", { title, body }, 30_000),
  // Windows 전용 OS 토스트 — 앱 AUMID로 직접 띄워 gitpervisor 아이콘이 보이게 한다(플러그인은
  // dev에서 PowerShell 명의로 뜸). 비-Windows에선 호출하지 않는다.
  notifyOs: (title: string, body: string) =>
    callMutating<void>("notify_os", { title, body }, 10_000),

  // ---- macOS 격리 도구 (commands/quarantine.rs, macOS 전용) ----
  // brew cask로 깐 CLI에 박힌 com.apple.quarantine을 스캔/해제한다.
  // 비-macOS에서는 백엔드가 빈 배열을 반환한다.
  scanQuarantinedTools: () =>
    call<QuarantinedItem[]>("scan_quarantined_tools", {}, {
      timeoutMs: 30_000,
      attempts: 1,
      lane: "background",
    }),
  clearQuarantine: (paths: string[]) =>
    callMutating<void>("clear_quarantine", { paths }, 60_000),

  // ---- 메모 순서 (commands/notes.rs) ----
  // 메모 배열 순서가 곧 사용자 순서다(표시는 그 역순) — 드래그로 정한 순서를 그대로 영속화한다.
  reorderMemos: (projectId: string, orderedIds: string[]) =>
    callMutating<void>("reorder_memos", { projectId, orderedIds }),

  // ---- 프로젝트 로고 수동 지정 (commands/logo.rs, 태스크 54) ----
  // relPath = 레포 상대경로(forward-slash), null이면 해제 → 자동 감지로 복귀.
  // 쓸 수 없는 파일은 저장 전에 Io 에러로 거절된다(토스트).
  setProjectLogo: (id: string, relPath: string | null) =>
    callMutating<Project>("set_project_logo", { id, relPath }),

  // ---- 관리형 OpenCode (commands/opencode.rs) — "OpenCode 세션으로 새 터미널" ----
  opencodeStatus: () =>
    call<OpencodeStatus>("opencode_status", {}, { attempts: 1, timeoutMs: 8_000 }),
  // 미설치면 수십 MB를 받는다 — 클릭으로만(첫 다운로드 전 안내·확인은 lib/opencode.ts). 재시도 금지.
  opencodeEnsure: (onProgress?: (p: LlmProgress) => void) => {
    const ch = new Channel<string>();
    if (onProgress) {
      ch.onmessage = (raw) => {
        try {
          onProgress(JSON.parse(raw) as LlmProgress);
        } catch {
          /* 형식 오류 무시 */
        }
      };
    }
    return invoke<OpencodeLaunch>("opencode_ensure", { onProgress: ch });
  },

  // ---- 로컬 LLM (llm/*.rs, 태스크 59) ----
  // 대화는 src/lib/llm.ts의 chat()만 쓴다(60·61의 유일한 계약) — 여기 것은 그 아래 계층이다.
  // Channel은 **호출마다 새로** 만든다. 재사용하면 인덱스 카운터가 어긋나 출력이 무증상으로
  // 영구 정지한다(CLAUDE.md).
  llmStatus: () =>
    call<LlmStatus>("llm_status", {}, { lane: "background", attempts: 1, timeoutMs: 8_000 }),
  // 런타임(11~35MB) 다운로드 — 설정 버튼 클릭으로만("클릭이 곧 동의").
  llmRuntimeEnsure: (onProgress?: (p: LlmProgress) => void) => {
    const ch = new Channel<string>();
    if (onProgress) {
      ch.onmessage = (raw) => {
        try {
          onProgress(JSON.parse(raw) as LlmProgress);
        } catch {
          /* 형식 오류 무시 */
        }
      };
    }
    return invoke<LlmStatus>("llm_runtime_ensure", { onProgress: ch });
  },
  // GGUF 모델(1.8~5.0GB) 다운로드. 재시도 절대 금지 — 중복 실행은 GB 단위 낭비다.
  llmModelDownload: (modelId: string, onProgress?: (p: LlmProgress) => void) => {
    const ch = new Channel<string>();
    if (onProgress) {
      ch.onmessage = (raw) => {
        try {
          onProgress(JSON.parse(raw) as LlmProgress);
        } catch {
          /* 형식 오류 무시 */
        }
      };
    }
    return invoke<LlmStatus>("llm_model_download", { modelId, onProgress: ch });
  },
  // name = "runtime" | "runtime-cpu" | 모델 id. 없으면 백엔드 no-op(멱등).
  llmDownloadCancel: (name: string) => invoke<void>("llm_download_cancel", { name }),
  llmModelDelete: (modelId: string) => callMutating<LlmStatus>("llm_model_delete", { modelId }),
  // 서버 수동 종료 — 멱등. 유휴 10분·앱 종료에도 자동으로 내려간다.
  llmStop: () => invoke<void>("llm_stop"),
  // 스트리밍 채팅. 토큰과 진행(모델 로드)이 **다른 채널**이다 — 한 채널에 섞으면
  // `{"phase":…}`처럼 생긴 토큰과 구분할 수 없다.
  llmChat: (
    req: LlmChatReq,
    onToken: (delta: string) => void,
    onProgress?: (p: LlmChatProgress) => void,
  ) => {
    const tokens = new Channel<string>();
    tokens.onmessage = onToken;
    const progress = new Channel<string>();
    progress.onmessage = (raw) => {
      try {
        onProgress?.(JSON.parse(raw) as LlmChatProgress);
      } catch {
        /* 형식 오류 무시 */
      }
    };
    return invoke<ChatDone>("llm_chat", { req, onToken: tokens, onProgress: progress });
  },
  // 진행 중 요청 취소 — id가 다르면 no-op(늦은 취소가 다음 요청을 죽이지 않는다).
  llmCancel: (requestId: string) => invoke<void>("llm_cancel", { requestId }),

  // ---- 영상 자동 자막 (stt/*.rs, 태스크 72) ----
  // 다운로드 취소는 llmDownloadCancel("stt-runtime" | "stt-model-<id>")을 그대로 쓴다(같은 레지스트리).
  sttStatus: () =>
    call<SttStatus>("stt_status", {}, { lane: "background", attempts: 1, timeoutMs: 8_000 }),
  // 엔진(8~10MB) + VAD — 설정 버튼 클릭으로만("클릭이 곧 동의"). 스모크 통과 시에만 설치됨.
  sttRuntimeEnsure: (onProgress?: (p: LlmProgress) => void) =>
    callMutating<SttStatus>("stt_runtime_ensure", { onProgress: progressChannel(onProgress) }, 30 * 60_000),
  // 모델(57~547MiB) — 재시도 절대 금지(중복 실행은 수백 MB 낭비).
  sttModelDownload: (modelId: string, onProgress?: (p: LlmProgress) => void) =>
    callMutating<SttStatus>(
      "stt_model_download",
      { modelId, onProgress: progressChannel(onProgress) },
      60 * 60_000,
    ),
  // 그 모델로 전사 중이면 BUSY.
  sttModelDelete: (modelId: string) => callMutating<SttStatus>("stt_model_delete", { modelId }),
  // 장시간 잡 — 진행·종결은 stt://progress·stt://finished 이벤트가 진실이고 이 프라미스는 보조다
  // (Windows 응답 유실 대비: 먼저 온 쪽을 한 번만 처리). jobId는 crypto.randomUUID(). 재시도 절대 금지.
  sttTranscribe: (req: TranscribeReq) =>
    callMutating<CaptionLoaded>("stt_transcribe", { req }, 6 * 60 * 60_000),
  // 멱등 취소 — 모르는 jobId는 no-op.
  sttTranscribeCancel: (jobId: string) =>
    callMutating<void>("stt_transcribe_cancel", { jobId }, 10_000),
  // 자막 문서 — 없으면 null. stale이면 "원본이 바뀜" 배너(편집은 막지 않는다).
  captionDocLoad: (projectId: string, relPath: string) =>
    call<CaptionLoaded | null>("caption_doc_load", { projectId, relPath }, { attempts: 1, timeoutMs: 20_000 }),
  // baseRev = 마지막으로 읽거나 저장한 rev(새 문서는 0). 어긋나면 CONFLICT. 성공하면 caption://changed.
  captionDocSave: (projectId: string, relPath: string, doc: CaptionDoc, baseRev: number) =>
    callMutating<CaptionSaved>("caption_doc_save", { projectId, relPath, doc, baseRev }, 30_000),
  // 레포에 SRT/VTT/TXT — 이미 있으면 ALREADY_EXISTS(overwrite=true로 재시도). 반환 = 쓴 상대 경로.
  captionExportSubs: (projectId: string, relPath: string, spec: SubExportSpec) =>
    callMutating<string>("caption_export_subs", { projectId, relPath, spec }, 60_000),
  // SRT·VTT 자막 파일(subPath = 파일 대화상자의 절대 경로, 읽기만) → 이 영상의 자막 문서. 직전 문서는 .bak 한 세대로
  // 남는다(재전사와 같다). 단어 시각은 근사라 컷 편집은 안 된다. 성공하면 caption://changed.
  captionImportSubs: (projectId: string, relPath: string, subPath: string) =>
    callMutating<CaptionLoaded>("caption_import_subs", { projectId, relPath, subPath }, 60_000),

  // ---- 작업 리포트 (report.rs, 태스크 60) ----
  // 히트맵은 1년치를 **프로젝트마다** 부른다 — background 레인·재시도 없음(다음 무효화가 재조회).
  gitActivity: (projectId: string, since: string, until: string, mine: boolean) =>
    call<DayCount[]>("git_activity", { projectId, since, until, mine }, {
      lane: "background",
      attempts: 1,
      timeoutMs: 20_000,
    }),
  // 요약 입력 커밋(최대 200) — 카드가 클릭 시 부르므로 interactive 레인.
  commitsBetween: (projectId: string, since: string, until: string, mine: boolean) =>
    call<Commit[]>("commits_between", { projectId, since, until, mine }, {
      attempts: 1,
      timeoutMs: 20_000,
    }),
  // Claude Code 전사 + Codex 기록 스캔 — 프로젝트에 따라 수백 MB를 훑을 수 있어 넉넉히(설계 §5.2 실기 대상).
  agentPrompts: (projectPath: string, since: string, until: string) =>
    call<PromptDump>("agent_prompts", { projectPath, since, until }, {
      lane: "background",
      attempts: 1,
      timeoutMs: 60_000,
    }),
  reportGetAll: () =>
    call<ReportMap>("report_get_all", {}, { attempts: 1, timeoutMs: 10_000 }),
  reportSet: (key: string, record: ReportRecord) =>
    callMutating<void>("report_set", { key, record }),
  reportDelete: (key: string) => callMutating<void>("report_delete", { key }),

  // ---- 원격 데스크톱 (DOCS/remote-desktop-design.md §9.2 — M1 유인 접속) ----
  // 뷰어 쪽(내가 접속하는 PC) — 전부 로컬 조회·저장이고 네트워크를 타지 않는다.
  remoteViewerIdentity: () => call<string>("remote_viewer_identity"),
  remoteViewerHosts: () => call<RemoteViewerHost[]>("remote_viewer_hosts"),
  // 업데이트 전 경고(설정 › 업데이트)가 묻는다 — 판이 이 PC 보다 낮았거나 모르는 저장된 원격 PC, 최근 접속 순.
  remoteViewerHostsBehind: () => call<RemoteViewerHostBehind[]>("remote_viewer_hosts_behind"),
  // 같은 호스트가 이미 저장돼 있으면 이름·릴레이를 덮어쓰고 그 항목을 돌려준다(오류 아님).
  remoteViewerAddHost: (address: string, name: string) =>
    callMutating<RemoteViewerHost>("remote_viewer_add_host", { address, name }),
  remoteViewerEditHost: (hostId: string, name: string, relayUrls: string[]) =>
    callMutating<RemoteViewerHost>("remote_viewer_edit_host", { hostId, name, relayUrls }),
  remoteViewerForgetHost: (hostId: string) =>
    callMutating<void>("remote_viewer_forget_host", { hostId }),
  // 뷰어 창(라벨 "remote-viewer-<n>")에 탭으로 연다 — 열린 뷰어 창(여럿이면 마지막으로 포커스된 것)에 붙고, 없으면 새 창.
  // 같은 PC 의 탭이 이미 있으면 새 접속 대신 그 탭을 고른다. origin 전달은 openSysmonWindow 와 같다.
  openRemoteViewerWindow: (hostId: string, want: RemotePermission) =>
    callMutating<void>("open_remote_viewer_window", { origin: window.location.origin, hostId, want }),
  // ---- 뷰어 창(라벨 "remote-viewer-<n>") 안에서만 부른다 — 그 창은 허용 목록의 remote_viewer_* 커맨드만 부를 수 있다(§9.3) ----
  // 세션 id 를 받는 것은 전부 **그 탭의 주인 창**에서만 듣는다(Rust 가 거절한다).
  remoteViewerBootstrap: () => call<RemoteViewerBootstrap>("remote_viewer_bootstrap"),
  // 페이지가 뜰 때 한 번, 접속을 걸기 **전에** — 이 창의 탭 목록을 받고, 이후 이 창에 붙는 탭은 onEvent 로 온다.
  remoteViewerWindowAttach: (onEvent: (event: RemoteViewerWindowEvent) => void) => {
    const channel = new Channel<RemoteViewerWindowEvent>();
    channel.onmessage = onEvent;
    return callMutating<RemoteViewerTab[]>("remote_viewer_window_attach", { onEvent: channel });
  },
  // 접속 대상은 인자로 받지 않는다 — 메인 창이 탭을 열 때 정한 것에 Rust 가 묶어 둔다. 그 탭이 이미 접속해 있으면(새 창으로
  // 옮겼다 · 창을 다시 로드했다) 새로 걸지 않고 이 Channel 로 갈아 탄다.
  // Channel 은 **호출마다 새로** 만든다(다시 접속도) — 같은 Channel 을 두 번 넘기면 메시지가 조용히 영구 정지한다(CLAUDE.md).
  // 메시지 하나 = [u8 종류][본문]. 푸는 곳은 lib/remote-video-decoder.ts 의 parseRemoteViewerLinkMessage.
  // `handover` = 로그온 화면 세션의 인계 뒤 다시 거는 접속 — 뷰어 net 이 다이얼을 짧게 끊어 다시 건다(remote-viewer-handover-reconnect.ts).
  // `videoCursor` = 영상에 커서를 그리기를 바라는가(§10-P, `remoteViewerWantsVideoCursor`) — 제어를 청하는 접속에만 실린다.
  // `screenCodec` = 이 창이 자체 화면 코덱(stc1)을 풀 수 있다(Hello 에 싣는다) · `h264Fallback` = 화면 코덱이 거듭 실패해 H.264 로 받는다 ·
  // `screenProfile` = 탭의 [화면] 단계. 이미 접속해 있어 갈아 타는 경우(새 창으로 옮김)에는 쓰이지 않는다 — remoteViewerScreenProfile 로 다시 맞춘다.
  remoteViewerConnect: (
    sessionId: number,
    onLinkMessage: (message: ArrayBuffer) => void,
    handover: boolean,
    videoCursor: boolean,
    screenCodec: boolean,
    h264Fallback: boolean,
    screenProfile: RemoteScreenProfile,
  ) => {
    const onMessage = new Channel<ArrayBuffer>();
    onMessage.onmessage = onLinkMessage;
    return callMutating<void>("remote_viewer_connect", { sessionId, onMessage, handover, videoCursor, screenCodec, h264Fallback, screenProfile });
  },
  // stc 실행의 당김 — 장 하나를 그렸거나 버릴 때마다 부른다(초당 수십 회). 누계라 다시 불려도 · 순서가 바뀌어도 해가 없어 invoke 그대로.
  remoteViewerScreenRequest: (sessionId: number, runId: number, drawn: number, upTo: number, viewerMs: number) =>
    invoke<void>("remote_viewer_screen_request", { sessionId, runId, drawn, upTo, viewerMs }),
  // stc 실행의 초기화 장 요청 — 디코드 실패 · 그림을 잃음 · 툴바 [새로 고침].
  remoteViewerScreenReset: (sessionId: number, runId: number) =>
    callMutating<void>("remote_viewer_screen_reset", { sessionId, runId }),
  // [화면] 단계 · H.264 안전망 — 호스트가 청할 것이 바뀌면 캡쳐를 다시 띄운다(새 run). 같으면 아무 일도 없다.
  remoteViewerScreenProfile: (sessionId: number, profile: RemoteScreenProfile, h264Fallback: boolean) =>
    callMutating<void>("remote_viewer_screen_profile", { sessionId, profile, h264Fallback }),
  // 초당 수십 회 경로다 — call(같은 인자를 합치고 재시도한다)도 callMutating(호출마다 180초 타이머를 남긴다)도 쓰지 않는다.
  remoteViewerInput: (sessionId: number, events: RemoteInputEvent[]) =>
    invoke<void>("remote_viewer_input", { sessionId, events }),
  remoteViewerFramesDone: (
    sessionId: number,
    bytes: number,
    lastDrawn: RemoteViewerLastDrawnFrame | null,
    decodeQueue: number,
  ) => invoke<void>("remote_viewer_frames_done", { sessionId, bytes, lastDrawn, decodeQueue }),
  // 로그에 한 줄만 남긴다 — 다시 불려도 해가 없지만 실패해도 다시 부를 것이 아니라 invoke 그대로.
  remoteViewerVideoStats: (
    sessionId: number,
    stats: {
      fps: number;
      kbps: number;
      width: number;
      height: number;
      decodeMs: number | null;
      lagMs: number | null;
      lagAvgMs: number | null;
      webgl: boolean;
      inputEchoMs: number | null;
      inputEchoMaxMs: number | null;
      inputEchoCount: number;
      codec: RemoteVideoCodecName | null;
      screenSimd: boolean | null;
      screenFailures: number;
      screenStalls: number;
    },
  ) => invoke<void>("remote_viewer_video_stats", { sessionId, ...stats }),
  // 화면 코덱 사건(실패 · 멎음 · 포기) 한 줄 — 위와 같이 로그만 남기고, 실패해도 다시 부를 것이 아니라 invoke 그대로.
  remoteViewerScreenEvent: (sessionId: number, view: RemoteViewerScreenView, event: RemoteScreenCodecLogEvent) =>
    invoke<void>("remote_viewer_screen_event", { sessionId, view, event }),
  remoteViewerReleaseAll: (sessionId: number) => callMutating<void>("remote_viewer_release_all", { sessionId }),
  remoteViewerPause: (sessionId: number) => callMutating<void>("remote_viewer_pause", { sessionId }),
  // 호스트는 새 캡쳐 run(새 runId 의 VideoHeader + 키프레임)으로 답한다 — 디코더 오류 복구 · 숨었던 탭의 복귀도 pause → resume 이다.
  remoteViewerResume: (sessionId: number) => callMutating<void>("remote_viewer_resume", { sessionId }),
  remoteViewerSelectDisplay: (sessionId: number, displayId: number) =>
    callMutating<void>("remote_viewer_select_display", { sessionId, displayId }),
  /** 모니터 고르기 카드의 축소 화면을 청한다 — 답은 그 탭의 링크로 `DisplayThumbnail` 이 모니터마다 온다. 원격 PC 는 3초에 한 번만 따른다. */
  remoteViewerDisplayThumbnails: (sessionId: number) =>
    callMutating<void>("remote_viewer_display_thumbnails", { sessionId }),
  /** 그 탭의 다른 모니터를 새 창(보조 화면)으로 연다 — 이미 그 모니터의 창이 있으면 그 창을 올린다. `displayNumber` 는 제목의 순번(1부터). */
  remoteViewerOpenDisplayWindow: (sessionId: number, displayId: number, displayNumber: number) =>
    callMutating<void>("remote_viewer_open_display_window", { sessionId, displayId, displayNumber }),
  /** 보조 화면 창이 자기 화면에 붙는다 — 부를 때마다 새 Channel 이다(같은 Channel 을 두 번 넘기면 출력이 멎는다). 호스트는 새 캡쳐 실행으로 다시 보낸다. */
  remoteViewerViewAttach: (onLinkMessage: (message: ArrayBuffer) => void) => {
    const onMessage = new Channel<ArrayBuffer>();
    onMessage.onmessage = onLinkMessage;
    return callMutating<RemoteViewerViewWindow>("remote_viewer_view_attach", { onMessage });
  },
  /** 그 탭의 원격 PC 를 지금 잠근다(§8-K) — 제어 세션만 지나간다. */
  remoteViewerLockHost: (sessionId: number) => callMutating<void>("remote_viewer_lock_host", { sessionId }),
  /** "끝나면 잠그기" — 켜 두면 세션이 어떻게 끝나든 원격 PC 가 잠긴다. */
  remoteViewerLockOnEnd: (sessionId: number, on: boolean) => callMutating<void>("remote_viewer_lock_on_end", { sessionId, on }),
  /** 원격 PC 모니터의 해상도를 바꾼다(§8-N) — 제어 세션만 지나가고, 못 바꾸면 `displayModeFailed` 알림이 온다. 세션이 끝나면 되돌아간다. */
  remoteViewerSetDisplayMode: (sessionId: number, displayId: number, width: number, height: number) =>
    callMutating<void>("remote_viewer_set_display_mode", { sessionId, displayId, width, height }),
  /** 세션 도중 커서 선택을 바꿨다(§10-P) — `on` = 영상에 커서를 그린다. 제어 세션만 지나가고, 원격 PC 가 캡처를 다시 띄운다. */
  remoteViewerVideoCursor: (sessionId: number, on: boolean) => callMutating<void>("remote_viewer_video_cursor", { sessionId, on }),
  // 그 탭의 접속만 끊는다(탭은 남는다). 접속이 없어도 오류가 아니다(이미 끊긴 뒤의 정리 호출).
  remoteViewerDisconnect: (sessionId: number) => callMutating<void>("remote_viewer_disconnect", { sessionId }),
  // 탭 닫기 = 그 접속 끊기.
  remoteViewerCloseTab: (sessionId: number) => callMutating<void>("remote_viewer_close_tab", { sessionId }),
  // 접속을 끊지 않고 그 탭을 새 뷰어 창으로 옮긴다 — 성공한 뒤에 이 창에서 그 탭을 지운다.
  remoteViewerMoveTabToNewWindow: (sessionId: number) =>
    callMutating<void>("remote_viewer_move_tab_to_new_window", { sessionId }),
  // 창 플러그인의 close 를 쓰지 않는다 — 그 권한은 라벨 인자로 다른 창(메인)도 닫을 수 있다. 부른 창만 닫힌다.
  remoteViewerCloseWindow: () => callMutating<void>("remote_viewer_close_window", {}),
  // 클립보드 텍스트 자동 동기화(§7.7)의 조건 — 이 탭이 보이는가 · 토글이 켜졌는가. 보낼지는 Rust 가 창 포커스 · 제어 접속과 함께 정한다
  // (클립보드 내용은 이 창을 지나지 않는다).
  remoteViewerClipboardSync: (sessionId: number, visible: boolean, enabled: boolean) =>
    callMutating<void>("remote_viewer_clipboard_sync", { sessionId, visible, enabled }),
  // 그 탭의 원격 PC 파일 창(별도 문서 창 `doc-fm-rd-<sessionId>`)을 연다 — 이미 떠 있으면 그 창을 올린다. 파일 커맨드는 이 창에 열지 않는다.
  remoteViewerOpenFiles: (sessionId: number) => callMutating<void>("remote_viewer_open_files", { sessionId }),
  // 스냅샷 PNG 를 파일로 — Rust 가 저장 대화상자를 띄워 쓴다(이 창은 파일 권한이 없다). 본문은 raw 바이트, 취소하면 null.
  // 대화상자가 열려 있는 동안 기다리므로 타임아웃을 길게 둔다.
  remoteViewerSaveSnapshot: (png: Uint8Array) => callMutating<string | null>("remote_viewer_save_snapshot", png, 600_000),
  // 호스트 쪽(이 PC 를 받게 하기). 상태 줄이 2초마다 다시 묻는다 — 재시도는 다음 주기가 한다.
  remoteHostStatus: () => call<RemoteHostStatus>("remote_host_status", {}, { attempts: 1 }),
  remoteHostConfigGet: () => call<RemoteHostConfig>("remote_host_config_get"),
  remoteHostConfigSet: (patch: RemoteHostConfigPatch) =>
    callMutating<void>("remote_host_config_set", { patch }),
  remoteHostAddress: () => call<RemoteHostAddress>("remote_host_address"),
  remoteHostPeers: () => call<RemoteHostPeer[]>("remote_host_peers"),
  remoteHostPeerAdd: (viewerId: string, name: string, allowControl: boolean) =>
    callMutating<RemoteHostPeer>("remote_host_peer_add", { viewerId, name, allowControl }),
  // autoApprove 는 allowControl 이 false 면 백엔드가 false 로 저장한다. logonAccess: 빼면 그대로 — 켜도 autoApprove 가 꺼져 있으면 false 로
  // 저장되고, 효력은 이어서 부르는 remoteLogonAccessSet(enable|refresh) 뒤다. 꺼지면 백엔드가 서비스 사본에서도 뺀다.
  remoteHostPeerUpdate: (viewerId: string, name: string, allowControl: boolean, autoApprove: boolean, logonAccess?: boolean) =>
    callMutating<RemoteHostPeer>("remote_host_peer_update", { viewerId, name, allowControl, autoApprove, logonAccess }),
  remoteHostPeerRemove: (viewerId: string) =>
    callMutating<void>("remote_host_peer_remove", { viewerId }),
  // remember: 제어 승인과 같은 요청에서 그 기기에 autoApprove 를 켠다(따로 보내면 막 시작한 세션 때문에 busy).
  remoteHostSessionDecide: (requestId: string, decision: RemoteApprovalDecision, remember: boolean) =>
    callMutating<void>("remote_host_session_decide", { requestId, decision, remember }),
  // sessionId 가 지금 세션과 다르면 no-op — 늦은 클릭이 그 사이 새로 붙은 세션을 끊지 않게.
  remoteHostSessionStop: (sessionId: string) =>
    callMutating<void>("remote_host_session_stop", { sessionId }),
  // 지금 세션을 보기 전용으로 낮춘다(올리는 커맨드는 없다). sessionId 가 다르거나 이미 보기 전용이면 no-op.
  remoteHostSessionDowngrade: (sessionId: string) =>
    callMutating<void>("remote_host_session_downgrade", { sessionId }),
  remoteHostAuditTail: (limit: number) =>
    call<RemoteAuditEntry[]>("remote_host_audit_tail", { limit }),
  // 파일 기록(file-audit.log) — net 을 거치지 않고 상태 폴더의 파일을 읽는다(remote_host_link.rs).
  remoteHostFileAuditTail: (limit: number) =>
    call<RemoteFileAuditEntry[]>("remote_host_file_audit_tail", { limit }),
  // 로그온 화면 원격 접속(remote_logon_access.rs — DOCS/remote-logon-screen-design.md §3.2 · §5). Windows 전용 — 그 밖은 TOOL_NOT_FOUND.
  remoteLogonAccessStatus: () => call<RemoteLogonAccessStatus>("remote_logon_access_status"),
  // UAC 한 번 + 승격 단계의 확인 창. 확인 창에서 취소하면 CANCELLED. 끝날 때까지(최대 10분) 기다린다.
  remoteLogonAccessSet: (action: RemoteLogonAccessAction) =>
    callMutating<void>("remote_logon_access_set", { action }, 600_000),
  // 지금 호스트 net 이 쥔 서비스 임대와 서비스 사본의 어긋남(remote_logon_lease.rs). 설정 줄이 다시 묻는다 — 재시도는 다음 주기가 한다.
  remoteHostLogonLease: () => call<RemoteLogonLeaseForUi>("remote_host_logon_lease", {}, { attempts: 1 }),

  // ---- 프로젝트(작업 관리, commands/pm.rs — DOCS/project-tasks-design.md §7) ----
  // 저장은 <data_root>/pm/projects/<id>.json. 변경 커맨드는 고친 뒤의 프로젝트 전체를 돌려준다 — 캐시를 그걸로 갈아 끼운다.
  pmListProjects: () => call<PmProjectSummary[]>("pm_list_projects"),
  pmGetProject: (projectId: string) => call<PmProject>("pm_get_project", { projectId }),
  pmGetTaskActivity: (projectId: string, taskId: string) =>
    call<PmActivity[]>("pm_get_task_activity", { projectId, taskId }),
  // copyFrom: 그 프로젝트의 상태·태그·담당자를 복사해 시작한다. null 이면 기본 상태 세트.
  pmCreateProject: (projectId: string, name: string, copyFrom: string | null) =>
    callMutating<PmProject>("pm_create_project", { projectId, name, copyFrom }),
  pmUpdateProject: (projectId: string, changes: PmProjectChange[]) =>
    callMutating<PmProject>("pm_update_project", { projectId, changes }),
  // 파일을 지우지 않고 <data_root>/pm/trash/ 로 옮긴다.
  pmDeleteProject: (projectId: string) => callMutating<void>("pm_delete_project", { projectId }),
  pmReorderProjects: (projectIds: string[]) => callMutating<void>("pm_reorder_projects", { projectIds }),
  pmCreateTask: (projectId: string, draft: PmTaskDraft) =>
    callMutating<PmProject>("pm_create_task", { projectId, draft }),
  pmChangeTasks: (projectId: string, taskIds: string[], changes: PmTaskChange[]) =>
    callMutating<PmProject>("pm_change_tasks", { projectId, taskIds, changes }),
  // beforeId 앞으로 옮긴다(null = 맨 끝). changes 는 같은 저장 안에서 함께 적용된다(보드: 상태, 캘린더: 날짜).
  pmMoveTasks: (projectId: string, taskIds: string[], beforeId: string | null, changes: PmTaskChange[]) =>
    callMutating<PmProject>("pm_move_tasks", { projectId, taskIds, beforeId, changes }),
  // 휴지통으로(deletedAt). 하위 작업도 함께 들어가고 함께 복원된다.
  pmDeleteTasks: (projectId: string, taskIds: string[]) =>
    callMutating<PmProject>("pm_delete_tasks", { projectId, taskIds }),
  pmRestoreTasks: (projectId: string, taskIds: string[]) =>
    callMutating<PmProject>("pm_restore_tasks", { projectId, taskIds }),
  pmAddComment: (projectId: string, taskId: string, commentId: string, body: string) =>
    callMutating<PmProject>("pm_add_comment", { projectId, taskId, commentId, body }),
  pmEditComment: (projectId: string, taskId: string, commentId: string, body: string) =>
    callMutating<PmProject>("pm_edit_comment", { projectId, taskId, commentId, body }),
  pmDeleteComment: (projectId: string, taskId: string, commentId: string) =>
    callMutating<PmProject>("pm_delete_comment", { projectId, taskId, commentId }),
  // 뷰 탭(§6.1). 같은 id 가 있으면 그 자리에서 바꾸고, 없으면 맨 끝에 더한다. 이력은 남기지 않는다(작업이 아니라 보는 방식이다).
  pmSaveView: (projectId: string, view: PmView) =>
    callMutating<PmProject>("pm_save_view", { projectId, view }),
  // 마지막 남은 뷰는 지울 수 없다(거절).
  pmDeleteView: (projectId: string, viewId: string) =>
    callMutating<PmProject>("pm_delete_view", { projectId, viewId }),
  /** 표 뷰 CSV — 저장 대화상자를 Rust 가 띄우고 거기 쓴다. 취소하면 null, 저장하면 그 경로. 대화상자가 떠 있는 동안 기다린다. */
  pmExportCsv: (suggestedName: string, text: string) =>
    callMutating<string | null>("pm_export_csv", { suggestedName, text }, 30 * 60_000),
  pmReorderViews: (projectId: string, viewIds: string[]) => callMutating<PmProject>("pm_reorder_views", { projectId, viewIds }),

  // ---- Figvisor · Filmvisor · Pdfvisor (commands/figvisor.rs · filmvisor.rs · pdfvisor.rs) — 설치본에 함께 실린 별도 프로그램. 열기 · 저장은 스스로 한다 ----
  figvisorAvailable: () => call<boolean>("figvisor_available"),
  figvisorLaunch: () => callMutating<void>("figvisor_launch", {}),
  figvisorOpenProjectFile: (projectId: string, relPath: string) =>
    callMutating<void>("figvisor_open_project_file", { projectId, relPath }),
  filmvisorAvailable: () => call<boolean>("filmvisor_available"),
  filmvisorLaunch: () => callMutating<void>("filmvisor_launch", {}),
  filmvisorOpenProjectFile: (projectId: string, relPath: string) =>
    callMutating<void>("filmvisor_open_project_file", { projectId, relPath }),
  pdfvisorAvailable: () => call<boolean>("pdfvisor_available"),
  pdfvisorLaunch: () => callMutating<void>("pdfvisor_launch", {}),
  pdfvisorOpenProjectFile: (projectId: string, relPath: string) =>
    callMutating<void>("pdfvisor_open_project_file", { projectId, relPath }),

  // ---- 오피스 도구 (commands/office_app.rs) — 함께 실린 WASM 편집기 창. 열기 · 저장은 그 창과 Rust 가 스스로 한다 ----
  /** 함께 실린 도구만 온다 — 빠진 것은 기능 모음이 칸을 숨긴다. */
  officeAppsAvailable: () => call<OfficeAppTool[]>("office_apps_available"),
  officeAppLaunch: (tool: OfficeAppTool, dark: boolean) => callMutating<void>("office_app_launch", { tool, dark }),
  officeAppOpenProjectFile: (tool: OfficeAppTool, dark: boolean, projectId: string, relPath: string) =>
    callMutating<void>("office_app_open_project_file", { tool, dark, projectId, relPath }),
  /** 저장 안 한 문서가 있는 오피스 도구 창의 문서 이름들 — 앱을 끝내기 전에 본다. */
  officeAppUnsaved: () => call<string[]>("office_app_unsaved"),
};

/** 오피스 도구 — 이름은 Rust `OfficeAppTool` 의 직렬화 값이다. */
export type OfficeAppTool = "sheetvisor" | "wordvisor" | "deckvisor";

// ---- 로컬 LLM 타입 (llm/acquire.rs · chat.rs, 태스크 59) ----

/** 다운로드 진행 — ffmpeg/LSP와 같은 형식(SettingsDialog의 phase 매핑을 재사용한다). */
export interface OpencodeStatus {
  supported: boolean;
  installed: boolean;
  version: string;
  downloadSize: number;
  /** 설정이 로컬 모델을 기본으로 고르는가 — 첫 실행 안내 문구가 달라진다 */
  localModel: boolean;
}

export interface OpencodeLaunch {
  exe: string;
  /** `OPENCODE_CONFIG`로 넘길 gitpervisor 설정 파일 */
  config: string;
}

/** 관리형 다운로드 진행 — 로컬 LLM·OpenCode 공용(`llm/acquire.rs` send_progress). */
export interface LlmProgress {
  name: string; // "runtime" | "runtime-cpu" | 모델 id
  phase: "download" | "verify" | "extract" | "done" | "error";
  percent: number | null;
  message: string | null;
}

/**
 * 첫 요청의 서버 기동·모델 로드 진행(20~60초). 토큰이 흐르기 시작하면 더 오지 않는다.
 *
 * Windows Vulkan 기동이 실패하면 CPU 빌드(18MB) 다운로드가 **같은 채널로** 흐른다 —
 * 그때는 `LlmProgress` 모양이라 두 모양을 다 받는다(`phase`로 갈린다).
 */
export type LlmChatProgress = { phase: "loading"; seconds: number } | LlmProgress;

export interface LlmModelStatus {
  id: string;
  label: string;
  repo: string;
  file: string;
  size: number;
  minRam: number;
  note: string;
  present: boolean;
  path: string | null;
}

export interface LlmServerStatus {
  model: string;
  port: number;
  ready: boolean;
  idleSecs: number;
}

export interface LlmStatus {
  runtime: string | null; // 설치된 빌드 태그("b10809")
  runtimePath: string | null;
  runtimeSize: number; // 아직 없을 때 버튼에 적을 다운로드 크기(바이트)
  runtimeSupported: boolean; // 이 플랫폼에 관리형 스펙이 있는가
  models: LlmModelStatus[];
  server: LlmServerStatus | null;
  customModelOk: boolean;
}

export interface LlmChatReq {
  messages: { role: "system" | "user" | "assistant"; content: string }[];
  maxTokens?: number;
  temperature?: number;
  requestId: string;
  /** 이 요청에만 쓸 모델 id — 리포트가 `llmReportModel` 을 넘긴다(비면 기본 모델). */
  modelId?: string;
}

export interface ChatDone {
  text: string;
  promptTokens: number;
  completionTokens: number;
  /** finish_reason === "length" — max_tokens에서 잘렸다. */
  truncated: boolean;
}

// ---- 영상 자동 자막 타입 (stt/*.rs, 태스크 72) — Rust serde 구조체가 원본, 같은 작업에서 맞춘다 ----

export type SttSource = "managed" | "path" | "wellknown";

export type SttRuntime =
  | { state: "found"; path: string; source: SttSource }
  /** 관리형 스펙이 있는데 아직 안 받았다. */
  | { state: "missing" }
  /** 관리형이 없는 플랫폼(macOS 등)이고 발견된 것도 없다 — `brew install whisper-cpp` 안내. */
  | { state: "unsupported" };

export interface SttModelStatus {
  id: string;
  label: string;
  size: number;
  note: string;
  installed: boolean;
}

export interface SttStatus {
  runtime: SttRuntime;
  /** 아직 안 받았을 때 버튼에 적을 크기(바이트, VAD 포함). 관리형이 없으면 0. */
  runtimeSize: number;
  models: SttModelStatus[];
  vadInstalled: boolean;
}

export interface TranscribeReq {
  jobId: string;
  projectId: string;
  relPath: string;
  modelId: string;
  language: string;
  /** 용어 힌트(≤500자). Windows는 ASCII만 — 엔진이 명령줄 한글을 깨뜨린다. */
  prompt: string | null;
  /** 전사할 오디오 트랙(`VideoMeta.audioStreams[].index`, 기본 0). 문서 `source.audioStream`에 남는다. */
  audioStream?: number;
}

export type SttPhase = "extract" | "transcribe" | "parse";

/** `stt://progress` — percent는 전체 진행(0~100, 추출 0~10 · 인식 10~95 · 정리 95~100). */
export interface SttProgressEvent {
  jobId: string;
  phase: SttPhase;
  percent: number;
}

/** `stt://finished` — 모든 결과에 한 번. 성공이면 captionDocLoad로 다시 읽는다(결과는 이미 디스크에 있다). */
export interface SttFinishedEvent {
  jobId: string;
  ok: boolean;
  cancelled: boolean;
  error: string | null;
}

/** 시각은 전부 정수 ms, start_time 상대(ffmpeg 디코드 기준). gap은 text·p가 없다. */
export type CaptionToken =
  | { id: string; kind: "word"; startMs: number; endMs: number; text: string; p?: number; cut: boolean }
  | { id: string; kind: "gap"; startMs: number; endMs: number; cut: boolean };

export type CaptionSuspect = "repeat" | "invalid-utf8";

export interface CaptionCue {
  id: string;
  firstTokenId: string;
  lastTokenId: string;
  /** 자막 줄 override(Correct). 없으면 남은 word를 이어 붙인다. */
  caption?: string;
  suspect?: CaptionSuspect;
}

export interface CaptionDoc {
  /** 이 앱이 아는 것은 1. 더 크면 새 앱의 문서 — 읽기 전용으로 보여 주고 저장하지 않는다(백엔드도 거절). */
  version: number;
  rev: number;
  source: {
    rel: string;
    sizeBytes: number;
    mtimeMs: number;
    durationMs: number;
    startTimeMs: number;
    audioStream: number;
  };
  engine: {
    /** "import" = 자막 파일 가져오기(caption_import_subs) — build는 "srt"|"vtt", modelId는 빈 문자열, wordTiming은 항상 approx. */
    name: "whisper.cpp" | "import";
    build: string;
    modelId: string;
    language: string;
    detectedLanguage?: string;
    vad: boolean;
    prompt?: string;
    /** "approx"면 단어 시각이 부정확하다(대응표·DTW 없음) — 컷 편집(P2)은 막는다. */
    wordTiming: "dtw" | "approx";
  };
  tokens: CaptionToken[];
  cues: CaptionCue[];
  /** 무음 줄이기 목표(ms) — 조건보다 긴 쉼을 이 길이로 줄인다. 필드 삭제 = 복구. */
  silenceKeepMs?: number;
  /** 무음 줄이기 조건(ms, "X초 초과"). 없으면 목표 길이가 곧 조건. */
  silenceMinMs?: number;
  /** 번역 자막(P4): lang → cueId → 번역문. 번역의 원문은 원본 시각 cue 글(잘린 어절 포함, Rust `source_cues`). */
  translations?: Record<string, Record<string, string>>;
  /** lang → cueId → 번역할 때 원문의 해시(`captionTranslationSrc`). 지금 원문의 해시와 다르면 "원문이 바뀐 번역"으로
   *  표시하고 이어서 번역할 때 다시 번역한다. 백엔드는 읽지 않는다. */
  translationSrc?: Record<string, Record<string, string>>;
  /** 자막 스타일 — 미리보기 오버레이와 번인 기본값(없으면 basic). 재전사해도 남는다. 백엔드는 번인 때 이 값이 아니라
   *  `CaptionSubsSpec.preset`을 쓴다. */
  stylePreset?: CaptionStylePreset;
  /** 대본 요약(로컬 LLM, `captionSummary`). 백엔드는 읽지 않는다. */
  summary?: CaptionSummary;
}

export interface CaptionSummary {
  /** 요약을 쓴 언어(UI 언어). */
  lang: string;
  /** 요약할 때 대본의 해시(`captionSummarySrc`) — 지금과 다르면 "대본이 바뀜". */
  src: string;
  overview: string;
  points: string[];
  /** startMs = 문서 시각(토큰 startMs와 같은 축). */
  chapters: { startMs: number; title: string }[];
}

export interface RangeMs {
  startMs: number;
  endMs: number;
}

export interface CaptionOutCue {
  cueId: string;
  startMs: number;
  endMs: number;
  text: string;
}

/** Rust `caption_plan`의 결과 — 미리보기·타임라인 음영은 이것만 쓴다(계획 구현은 Rust 하나). */
export interface CaptionPlan {
  keep: RangeMs[];
  outCues: CaptionOutCue[];
  outDurationMs: number;
}

export interface CaptionLoaded {
  doc: CaptionDoc;
  /** 원본 크기·수정 시각이 문서와 다르다(또는 원본이 없다). */
  stale: boolean;
  plan: CaptionPlan;
}

export interface CaptionSaved {
  rev: number;
  plan: CaptionPlan;
}

/** `caption://changed` — 다른 창의 저장. 미저장 편집이 없으면 다시 읽고, 있으면 충돌 배너. */
export interface CaptionChangedEvent {
  projectId: string;
  relPath: string;
  rev: number;
}

export interface SubExportSpec {
  format: "srt" | "vtt" | "txt";
  timeline: "source" | "edited";
  /** "translation"·"both"는 lang 필수, 내보낼 줄마다 `doc.translations[lang]`이 있어야 한다(없으면 거절). */
  text: "caption" | "translation" | "both";
  lang: string | null;
  outRel: string;
  overwrite: boolean;
}

// ---- 작업 리포트 타입 (report.rs, 태스크 60) ----

/** 히트맵 한 칸 — 날짜(YYYY-MM-DD)와 그 날의 건수. 커밋·프롬프트 두 시리즈가 같은 모양이다. */
export interface DayCount {
  date: string;
  count: number;
}

/** 사용자 프롬프트 1건 — Claude Code 전사 또는 Codex history.jsonl(at = UTC ISO). */
export interface PromptItem {
  at: string;
  text: string;
  agent: SessionAgent;
}

export interface PromptDump {
  items: PromptItem[];
  /** 기간 전체의 날짜별 개수 — items는 상한(2000)에 잘려도 이쪽은 온전하다. */
  days: DayCount[];
}

/** 저장된 요약 1건. 키는 `lib/report.ts`의 `reportKey()`가 만든다. */
export interface ReportRecord {
  text: string;
  generatedAt: string;
  /** 입력(커밋 sha + 프롬프트 시각) SHA-1 — 달라지면 "입력이 바뀜" 뱃지. */
  inputHash: string;
  model: string;
}

export type ReportMap = Record<string, ReportRecord>;

// ---- 원격 데스크톱 타입 (DOCS/remote-desktop-design.md §9.2 — M1 유인 접속) ----
// Rust serde 구조체가 원본이고 같은 작업에서 맞춘다(camelCase). 시각은 전부 epoch ms.
// ID 문자열은 사람이 옮기는 표기 그대로다 — 뷰어 ID `gpv-rv1:…`, 호스트 주소 `gpv-rh1:…`(§5.1).

/** 뷰어가 요청하고 호스트가 허락하는 권한. */
export type RemotePermission = "view" | "control";

/** 호스트의 승인 창 응답. */
export type RemoteApprovalDecision = RemotePermission | "reject";

export type RemoteRelayState = "notConfigured" | "connecting" | "connected" | "failed";

/** 그 세션의 경로 — 홀펀칭이 서면 direct, 못 서면 호스트 릴레이가 암호문을 중계한다. */
export type RemoteConnectionPath = "direct" | "relayed";

/** 뷰어가 저장해 둔 호스트(`remote-hosts.json`). */
export interface RemoteViewerHost {
  /** 호스트 EndpointId 의 base64url — 목록의 키. */
  hostId: string;
  /** 내가 붙인 이름(상대에게서 받지 않는다). */
  name: string;
  /** 호스트 주소에 실려 온, 또는 내가 고친 릴레이 URL(1~2개). */
  relayUrls: string[];
  addedAtMs: number;
  lastConnectedAtMs: number | null;
  /** 마지막 접속 때 원격 PC 가 알린 와이어 minor — 접속한 적 없거나 그 전 기록이면 null(판 모름). */
  peerMinor: number | null;
  /** 마지막 접속 때 원격 PC 의 앱 판(판 글자만) — 옛 판 원격 PC 는 null. */
  peerApp: string | null;
}

/** 이 PC 를 먼저 올리면 닿지 못할 수 있는 저장된 원격 PC — 판이 이 PC 보다 낮았거나 모른다(`remote_viewer_hosts_behind`). */
export interface RemoteViewerHostBehind {
  hostId: string;
  name: string;
  peerApp: string | null;
  peerMinor: number | null;
  lastConnectedAtMs: number | null;
}

/** 이 PC 에 지금 들어와 있는 수신 세션(동시에 하나). */
export interface RemoteHostSession {
  sessionId: string;
  viewerId: string;
  /** 호스트 사용자가 그 기기에 붙인 이름. */
  name: string;
  permission: RemotePermission;
  startedAtMs: number;
  /** 아직 판정 전이면 null. */
  path: RemoteConnectionPath | null;
  /** 이 세션이 모니터 해상도를 바꿨다(§8-N) — from 은 처음 값. 바꾸지 않았으면 없다. */
  displayMode?: { from: RemoteDisplayMode; to: RemoteDisplayMode };
}

/** `remote_host_status` · 이벤트 `remote://host-status` — 저장된 값이 아니라 **지금 실제 상태**. */
export interface RemoteHostStatus {
  /** `host.json` 의 enabled(켬/끔의 정본). */
  enabled: boolean;
  /** 엔드포인트가 실제로 떠서 받고 있는가. 스위치 옆 상태 줄이 이 값을 보인다(스위치 자체는 enabled || listening). */
  listening: boolean;
  relay: RemoteRelayState;
  /** 직접 연결(홀펀칭)에 필요한 공인 주소를 확인했는가. */
  publicAddressKnown: boolean;
  session: RemoteHostSession | null;
  /** 지금 미결인 승인 요청 — `remote://host-approval` 이벤트를 놓친 창(리로드 직후)이 승인 창을 되살리는 데 쓴다. */
  pendingApproval: RemoteHostApprovalRequest | null;
  /** 켜져 있는데 못 받는 사유·릴레이가 거절한 사유 — 현재 UI 언어의 문구. 없으면 null. */
  error: string | null;
  /**
   * 이 실행에서는 받을 수 없는 사유(관리자 권한 실행 — 호스트 net 을 띄우지 못한다). 그때 나머지 값은 `host.json` 만 읽은
   * 것이다(enabled 는 그 값, listening 은 false). 스위치는 그대로 끌 수 있고, 켜기는 같은 사유로 거절된다.
   */
  unavailableReason: string | null;
}

/** `remote_host_config_get` — 호스트 net 의 `host.json` 에서 사용자가 고치는 값(켬/끔은 `RemoteHostStatus.enabled`). */
export interface RemoteHostConfig {
  /** 내 릴레이 URL(보통 1개, 서버 이전 중에만 2개). 비어 있으면 이 PC 는 원격에서 접속되지 않는다. */
  relayUrls: string[];
  /** 제어 세션에 입력이 이만큼(분) 없으면 호스트가 끊는다. 0 = 끔(기본). */
  idleDisconnectMinutes: number;
  /** 공유기에 포트를 열어 달라고 요청(UPnP · NAT-PMP · PCP) — 대칭형 NAT 뒤 상대와도 직결되게. 기본 끔. */
  portMapping: boolean;
}

/** `remote_host_config_set` — 준 필드만 바꾼다. 켜기 · 릴레이 변경 · 포트 매핑 켜기 · 유휴 끊김을 늘리거나 끄기는 권한을 올리는 변경(§5.7)이라 `BUSY` 로 거절될 수 있다. */
export interface RemoteHostConfigPatch {
  enabled?: boolean;
  relayUrls?: string[];
  idleDisconnectMinutes?: number;
  portMapping?: boolean;
}

/** `remote_host_address` — 호스트 키나 릴레이 URL 이 아직 없으면 둘 다 null. */
export interface RemoteHostAddress {
  /** 뷰어에 붙여 넣을 이 PC 의 호스트 주소. */
  address: string | null;
  /** 릴레이 설정에 넣는 `access.allowlist = [...]` 한 줄(이 PC + 등록한 기기 전부). */
  allowlistLine: string | null;
}

/** 이 PC 에 접속을 요청할 수 있게 등록한 기기. */
export interface RemoteHostPeer {
  /** 뷰어 ID 문자열 — 목록의 키. */
  viewerId: string;
  name: string;
  /** 꺼져 있으면 승인 창이 [제어 허용]을 내놓지 않는다(백엔드도 거절한다). */
  allowControl: boolean;
  addedAtMs: number;
  lastConnectedAtMs: number | null;
  /** 승인 없이 바로 접속 — allowControl 이 켜진 기기에서만 true 일 수 있다(§5.5 2026-12-01 결정). */
  autoApprove: boolean;
  /** 로그아웃 상태 · 재부팅 직후의 로그온 화면에서도 접속(remote-logon-screen §3.3) — autoApprove 가 켜진 기기에서만 true 일 수 있다. */
  logonAccess: boolean;
}

/** 이벤트 `remote://host-approval` 의 payload — 미결 요청이 사라지면(응답·시간 초과·상대가 끊음) null 이 온다. */
export interface RemoteHostApprovalRequest {
  requestId: string;
  viewerId: string;
  name: string;
  want: RemotePermission;
  /** 그 기기의 `RemoteHostPeer.allowControl`. */
  allowControl: boolean;
  /** 이 기기에 제어를 한 번도 허용한 적이 없다 — [제어 허용]을 10초 묶는다(§5.4). */
  firstControlApproval: boolean;
  /** 이 시각이 지나면 호스트 net 이 스스로 거절한다. */
  expiresAtMs: number;
}

export type RemoteSessionEndReason =
  | "hostStopped"
  | "viewerLeft"
  | "connectionLost"
  | "peerRemoved"
  | "hostDisabled"
  /** 로그온 화면 세션이 끝나고 로그온한 사용자의 앱이 이어받음 — 뷰어가 같은 주소로 스스로 다시 접속하는 유일한 사유(remote-logon-screen §4.5). */
  | "hostHandover"
  /** 원격 PC 콘솔에 주인 아닌 사용자가 로그온했거나 콘솔 세션이 바뀌어 로그온 화면 세션을 끝냄(remote-logon-screen §4.3). */
  | "consoleUserChanged"
  | "hostShutdown"
  /** PIN 을 통과한 무인 기기에 밀려남(§5.2). */
  | "preempted"
  /** 마지막 인코더 후보까지 연속 실패(§6.9). */
  | "captureFailed"
  /** 호스트의 세션 배너를 올리지 못했거나 가려진 것을 되돌리지 못해 도우미가 끊음(§5.4 배너 감시). 호스트 PC 가 잠겨도 이것이다. */
  | "bannerLost"
  /** 호스트(Wayland) 앞의 사용자가 화면 공유 동의 창에 기한(60초) 안에 답하지 않아 도우미가 끝냄. */
  | "hostConsentTimedOut"
  /** 제어 세션에 입력이 호스트 설정만큼 없어 호스트가 끊음(`idleDisconnectMinutes`). */
  | "idle"
  /** 이 앱이 모르는 사유 — 더 새 버전의 상대가 보낸 값(Rust `#[serde(other)]`). */
  | "unknown";

// ---- 뷰어 창(라벨 "remote-viewer-<n>") ----
// 아래 모양의 정본은 Rust `remote/core` 의 serde 타입이다(wire.rs · local_frame.rs) — 여기서 새 모양을 만들지 않는다.

export type RemoteOs = "windows" | "macos" | "linux";

/** `peerOutdated` = 원격 PC 가 이 PC 에 보낼 수 있는 화면 형식이 없다 — 이 PC 를 올려야 한다. */
export type RemoteDeniedReason = "busy" | "rejected" | "timeout" | "noUi" | "peerOutdated" | "unknown";

/** 제어가 안 닿거나 품질이 내려간 호스트 상태(§7.5). */
export type RemoteHostNoticeKind =
  | "elevatedWindow"
  | "secureDesktop"
  /** 위 둘이 풀렸다 — 그 둘의 표시를 내리는 신호라 화면에는 남기지 않는다(`remote-viewer-session.ts`). */
  | "controlRestored"
  | "permissionNeeded"
  | "unlocking"
  | "needsLocalConsent"
  | "locked"
  | "noDisplay"
  | "awaitingHostConfirm"
  /** `detail` = 내려간 뒤의 인코더 이름. */
  | "encoderFallback"
  /** 옛 호스트만 보낸다 — 캡쳐 도구(ffmpeg)를 쓰던 판. 지금 호스트는 화면을 직접 잡는다. */
  | "captureToolMissing"
  /** `detail` = 지난 접속 이후 PIN 실패 횟수. */
  | "pinFailuresSinceLastSession"
  /** 모니터 구성이 바뀌어 보던 디스플레이가 사라졌고 원격 PC 가 주 모니터로 옮겨 보여 준다. */
  | "displayMoved"
  /** 고른 해상도로 바꾸지 못했다(§8-N) — 메뉴에 없는 값 · 사라진 모니터 · OS 거절 · 3초 안의 거듭된 요청. */
  | "displayModeFailed"
  /** 원격 PC 에 로그온한 사용자가 없어 로그온 화면을 보내고 있다(remote-logon-screen §4.5). */
  | "logonScreen"
  /** 로그온이 끝나 사용자 데스크톱으로 넘어가는 중 — 그동안 화면이 멈추고 입력이 전달되지 않는다(remote-logon-screen §4.2). */
  | "handingOver"
  /** 원격 PC 의 판(와이어 minor)이 이 PC 보다 낮다 — 그 PC 를 먼저 올리라는 알림. 뷰어 net 이 붙인다. `detail` = 원격 PC 앱 판(옛 판은 없다). */
  | "hostOutdated"
  /** 원격 PC 의 판이 이 PC 보다 높다 — 이 PC 를 올리라는 알림. `detail` 은 위와 같다. */
  | "viewerOutdated"
  /** 원격 PC 의 화면 캡쳐가 되풀이해 끝나 그 PC 가 포기했다 — 곧 세션이 `captureFailed` 로 끝난다. `detail` = 원인(`"stc exit 101 (panic)"` 꼴). */
  | "captureGaveUp"
  | "unknown";

export interface RemoteHostNotice {
  kind: RemoteHostNoticeKind;
  /** 상대가 준 문구 — Rust 가 `sanitize_peer_text` 를 거쳐 넘기고 화면은 텍스트로만 그린다. */
  detail?: string;
}

export interface RemoteDisplayMode {
  width: number;
  height: number;
}

export interface RemoteDisplay {
  id: number;
  width: number;
  height: number;
  primary: boolean;
  /** 바꿀 수 있는 해상도(§8-N, 큰 것부터 · 지금 값 포함). 못 바꾸는 모니터 · 옛 호스트는 없거나 비어 있다. */
  modes?: RemoteDisplayMode[];
}

/** Rust `RemoteInputEvent`(태그 `t`). `code` 는 W3C `KeyboardEvent.code`, x·y 는 지금 보이는 원격 화면 기준 0~65535. */
export type RemoteInputEvent =
  | { t: "key"; code: string; down: boolean; repeat: boolean }
  | { t: "move"; x: number; y: number }
  /** `n` = DOM `MouseEvent.button`(0 왼쪽 · 1 가운데 · 2 오른쪽 · 3 뒤로 · 4 앞으로). */
  | { t: "button"; n: number; down: boolean }
  /** 휠 한 칸 = 120, 부호는 DOM `WheelEvent` 와 같다(dy > 0 = 아래로). */
  | { t: "wheel"; dx: number; dy: number }
  /** 툴바의 [Ctrl+Alt+Del] — 호스트에 SAS 를 내라(Windows 호스트의 권한 입력 중계가 SendSAS). 다른 OS · 옛 호스트는 버린다. */
  | { t: "secureAttention" }
  /** 툴바의 [한/영] — 키 위치가 아니라 "호스트의 한/영을 바꿔라"(Windows 호스트는 VK_HANGUL). 옛 호스트는 버린다. */
  | { t: "hangulToggle" }
  /** 뷰어의 Caps Lock · Num Lock 켜짐 — Lock 키가 아닌 키의 keydown 앞에 넣는다(remote-input-capture.ts). 옛 호스트는 버린다. */
  | { t: "lockState"; caps: boolean | null; num: boolean | null };

/** 자체 화면 코덱 실행의 디코더를 만드는 것(Rust `RemoteScreenStreamConfig`). `streamHeader` 는 base64. */
export interface RemoteScreenStreamConfig {
  codec: string;
  streamHeader: string;
}

/** 캡쳐 run 하나의 머리 — 인코더 실행 1회 = run 1개. H.264 실행이면 `avcc`(base64), 자체 화면 코덱 실행이면 `screen`. */
export interface RemoteVideoStreamHeader {
  runId: number;
  displayId: number;
  width: number;
  height: number;
  fps: number;
  /** 원격 PC 가 고른 화질 단(0 이 가장 높다). */
  rung: number;
  /** 단 0 의 직결 최고 비트레이트(두 배)가 켜진 실행 — 꺼져 있거나 이 필드 전의 원격 PC 면 없다. */
  boost?: boolean;
  /** 보조 화면(모니터를 새 창으로)의 번호 1..3 — 주 화면이면 없다. */
  view?: number;
  avcc?: string;
  screen?: RemoteScreenStreamConfig;
}

export type RemoteViewerDisconnectReason =
  /** 이 창이 끊었다(`remote_viewer_disconnect`). */
  | { kind: "stopped" }
  | { kind: "denied"; reason: RemoteDeniedReason }
  | { kind: "bye"; reason: RemoteSessionEndReason }
  /** 호스트가 메시지 없이 끊었다 — 이 기기가 호스트의 기기 목록에 없다(§5.1). */
  | { kind: "unknownToHost" }
  | { kind: "relayRefused" }
  | { kind: "protocolViolation" }
  | { kind: "connectionLost" };

export type RemoteViewerLinkState =
  | { phase: "connecting" }
  | { phase: "pinRequired"; attemptsLeft: number }
  | { phase: "awaitingApproval" }
  | {
      phase: "connected";
      /** 원격 PC 의 `HelloAck.minor`(v0.29.0 이하는 0). 기능을 켤지 정할 때는 이 PC 의 minor 와의 작은 값을 쓴다. */
      minor: number;
      /** 원격 PC 의 앱 판(판 글자만) — 옛 판 원격 PC 는 없다. */
      app?: string;
      permission: RemotePermission;
      hostOs: RemoteOs;
      displays: RemoteDisplay[];
      notices: RemoteHostNotice[];
      /** 이 세션에서 파일 창을 쓸 수 있다(호스트의 `HelloAck.files` — 제어 세션만). 이 필드 전의 뷰어 net 은 false 로 온다. */
      files: boolean;
      /** 승인 창 없이 선 세션(호스트의 `HelloAck.autoApproved`) — 망 단절 뒤 이 창이 스스로 다시 접속하는 근거(session-2). 옛 호스트는 false. */
      autoApproved: boolean;
      /** 원격 PC 를 잠글 수 있다(호스트의 `HelloAck.canLock` — 제어 세션만, §8-K). 옛 호스트 · 옛 뷰어 net 은 싣지 않는다. */
      canLock?: boolean;
    }
  | { phase: "disconnected"; reason: RemoteViewerDisconnectReason };

/**
 * `remote_viewer_connect` 의 Channel 에 종류 1(JSON)로 오는 메시지 — Rust `ViewerNetToGuiMessage`. 그 enum 의 `ClipboardText` 는
 * 오지 않는다(Rust 가 받아 로컬 클립보드에 넣는다 — 이 창은 클립보드 내용을 보지 않는다).
 */
export type ViewerNetToGuiMessage =
  | { type: "State"; state: RemoteViewerLinkState }
  | { type: "Path"; path: RemoteConnectionPath; rttMs: number }
  /**
   * 뷰어 net 이 Ping 으로 잰 링크 상태 — 바뀔 때 + RTT 갱신은 2초마다. `rttMs` = 앱 수준 왕복(불안정이면 null).
   * 원격 PC 가 Pong 을 한 번도 안 보냈으면(옛 앱) 오지 않는다. 표시일 뿐 접속을 끊지 않는다.
   */
  | { type: "LinkHealth"; rttMs: number | null; unstable: boolean }
  | ({ type: "VideoHeader" } & RemoteVideoStreamHeader)
  | ({ type: "Notice" } & RemoteHostNotice)
  /**
   * 세션 도중 바뀐 호스트의 디스플레이 목록(모니터 구성 변경) — connected 의 `displays` 를 갈아 끼운다.
   * `captureDisplayId` = 보던 디스플레이의 새 번호(옛 호스트 · 아직 잡은 적 없음이면 없다).
   */
  | { type: "Displays"; displays: RemoteDisplay[]; captureDisplayId?: number }
  /** 원격 PC 가 세션 도중 보기 전용으로 낮췄다 — 뷰어 net 은 낮추는 것만 넘긴다(입력 · 클립보드 · 파일은 이미 막혔다). */
  | { type: "PermissionChanged"; permission: RemotePermission }
  /**
   * 원격 커서 모양(제어 세션만) — `id` = 내용 해시, `image` 는 그 세션에서 처음 오는 id 에만 있다(창이 id 로 캐시한다).
   * 뷰어 net 이 크기 · 핫스팟 · 길이 · base64 를 검사한 뒤지만 창도 다시 본다(`decodeRemoteCursorImage`).
   * `hidden` = 원격 커서가 숨었다(§10-P) — 이때 `image` 는 없다. 다음 모양이 오면 다시 보인다.
   */
  | { type: "CursorShape"; id: number; image?: RemoteCursorImage; hidden?: boolean }
  /**
   * 모니터 고르기 카드의 축소 화면(`remoteViewerDisplayThumbnails` 의 답, 모니터마다 하나). `image` 가 없으면 원격 PC 가 그 모니터를
   * 잡지 못했다 — 카드는 모양만 그린다. 뷰어 net 이 크기 · 길이 · base64 를 검사한 뒤다.
   */
  | { type: "DisplayThumbnail"; displayId: number; image?: RemoteDisplayThumbnail }
  /** 보조 화면이 끝났다 — 원격 PC 가 거절했다 · 모니터 구성이 바뀌었다 · 주 화면이 그 모니터를 골랐다. 그 보조 창만 받는다. */
  | { type: "ViewEnded"; view: number };

/** Rust `RemoteDisplayThumbnail` — RGB(알파 없음)를 base64 로, 256×160 상자 안. */
export interface RemoteDisplayThumbnail {
  w: number;
  h: number;
  rgb: string;
}

/** Rust `RemoteCursorImage` — RGBA(곱하지 않은 알파)를 base64 로, 128×128 까지. */
export interface RemoteCursorImage {
  w: number;
  h: number;
  hotX: number;
  hotY: number;
  rgba: string;
}

/** `remote_viewer_bootstrap` — 뷰어 창은 일반 커맨드를 못 부르므로 화면을 그리는 데 필요한 것을 전부 여기서 받는다. */
export interface RemoteViewerBootstrap {
  uiLanguage: UiLocale;
  theme: ThemeId;
  /** 호스트에 선언한 최대 해상도 — 이보다 큰 프레임이 디코더에서 나오면 뷰어 창이 스스로 끊는다. */
  maxWidth: number;
  maxHeight: number;
}

/** 보조 화면 창이 붙을 때 받는 것(Rust `RemoteViewerViewWindow`) — 세션 · 번호 · 모니터는 Rust 가 정했다. */
export interface RemoteViewerViewWindow {
  sessionId: number;
  view: number;
  displayId: number;
  /** 주 창의 모니터 카드 순번(1부터) — 제목에 쓴다. */
  displayNumber: number;
  hostName: string;
}

/** 뷰어가 고르는 [화면] 단계(Rust `RemoteScreenProfile` — 탭에는 아는 넷만 온다). 넷 다 자체 화면 코덱 실행이다. */
export type RemoteScreenProfile = "textFirst" | "videoSharp" | "videoSmooth" | "slowLink";

/** 뷰어 창의 탭 하나 = 접속 하나(Rust `RemoteViewerTab`). */
export interface RemoteViewerTab {
  sessionId: number;
  /** 접속 대상에 내가 붙인 이름(`RemoteViewerHost.name`). */
  hostName: string;
  /** 메인 창이 고른 요청 권한. 허락된 권한은 `RemoteViewerLinkState` 의 connected 에 온다. */
  want: RemotePermission;
  /** 이 탭의 [화면] 단계 · H.264 안전망 — 마지막으로 remoteViewerScreenProfile 에 넘긴 값. 탭을 새 창으로 옮겨도 이어지게 Rust 가 들고 있다. */
  screenProfile: RemoteScreenProfile;
  h264Fallback: boolean;
}

/** `remote_viewer_window_attach` 의 Channel 로 오는 알림(Rust `RemoteViewerWindowEvent`). */
export type RemoteViewerWindowEvent =
  /** 이 탭이 이 창의 것이다 — 없으면 붙이고, 있으면 고른다(끝난 탭이면 다시 접속한다). */
  | { type: "focusTab"; tab: RemoteViewerTab }
  /** 복사한 텍스트가 상한(128KiB)을 넘어 그 탭의 호스트로 보내지 않았다. 내용은 오지 않는다. */
  | { type: "clipboardTooLarge"; sessionId: number; bytes: number };

/** 화면 코덱 사건을 낸 창 — 탭 창의 주 화면 · 다른 모니터 새 창(보조 화면). Rust `RemoteViewerScreenView`. */
export type RemoteViewerScreenView = "main" | "extra";

/** `remote_viewer_frames_done` 에 싣는, 마지막으로 그린 프레임 — 호스트의 품질 판단(VideoAck)에 쓰인다. */
export interface RemoteViewerLastDrawnFrame {
  runId: number;
  tsMs: number;
}

/** `remote_logon_access_set` — Rust `RemoteLogonAccessAction`. refresh = 사본 다시 쓰기 + 서비스 설정 되돌리기(DISABLED 복구 포함). */
export type RemoteLogonAccessAction = "enable" | "refresh" | "disable";
/** Rust `RemoteLogonServiceState`(SERVICE_STATUS.dwCurrentState). */
export type RemoteLogonServiceState =
  | "stopped"
  | "startPending"
  | "stopPending"
  | "running"
  | "continuePending"
  | "pausePending"
  | "paused";
/** `remote_logon_access_status` — 일반 권한으로 보이는 것만(저장소 안의 파일은 못 본다). */
export interface RemoteLogonAccessStatus {
  serviceInstalled: boolean;
  /** 서비스가 없거나 모르는 상태 값이면 null. */
  serviceState: RemoteLogonServiceState | null;
  /** 업데이트 설치가 끝까지 못 가 서비스가 DISABLED 로 남음 — "다시 켜기"(refresh)를 보인다. */
  startDisabled: boolean;
  storePresent: boolean;
}
/** Rust `RemoteLogonLeaseState` — 호스트 net 을 띄우기 전에 서비스에서 받은 임대(설계서 §4.4). */
export type RemoteLogonLeaseState =
  | "none"
  | "starting"
  | "held"
  | "timedOut"
  | "serviceMissing"
  | "notOwner"
  | "serverMismatch"
  | "failed";
/** 서비스 사본이 지금 설정과 다른 곳. 키가 다르면 백엔드가 이미 사본을 껐다 — 릴레이 · 빠진 기기는 [다시 맞추기](refresh) 몫. */
export interface RemoteLogonCopyDrift {
  /** 켜 둔 기기가 있는데 서비스에 쓸 사본이 없다(지워졌거나 저장소 검사에 걸렸다) — [다시 맞추기]가 고친다. */
  copyMissing: boolean;
  endpointDiffers: boolean;
  relayDiffers: boolean;
  missingPeers: string[];
}
/** `remote_host_logon_lease`. copyDrift 는 임대를 쥐었을 때만 있다. */
export interface RemoteLogonLeaseForUi {
  state: RemoteLogonLeaseState;
  copyDrift: RemoteLogonCopyDrift | null;
}

/** `remote_host_file_audit_tail` 의 동작 — Rust `FileAuditOp`(core/file_audit_lines.rs). 새 판의 net 이 적은 모르는 동작은 "unknown". */
export type RemoteFileAuditOp = "download" | "upload" | "mkdir" | "rename" | "trash" | "zip" | "unknown";
/** `remote_host_file_audit_tail` 의 한 줄(최신이 먼저). path 는 이 PC(호스트) 쪽 경로다. */
export interface RemoteFileAuditEntry {
  atUtcMs: number;
  viewerId: string;
  op: RemoteFileAuditOp;
  path: string;
  bytes: number | null;
  ok: boolean;
}

/** `remote_host_audit_tail` 의 한 줄(최신이 먼저) — net 은 문구를 만들지 않고 코드로 올린다(§9.5). */
export type RemoteAuditEntry = { atMs: number } & (
  | { kind: "peerAdded"; name: string; viewerId: string; allowControl: boolean }
  | { kind: "peerUpdated"; name: string; viewerId: string; allowControl: boolean; autoApprove: boolean }
  | { kind: "peerRemoved"; name: string; viewerId: string }
  /** 등록되지 않은 키의 접속 — 잡음으로 기록을 밀어내지 못하게 건수로 뭉친다. */
  | { kind: "unknownKeyRefused"; count: number }
  /** 등록된 기기지만 이 PC 가 보낼 화면 형식이 없어 거절했다 — 자체 화면 코덱을 모르는 옛 뷰어 + H.264 인코더가 없는 이 PC. */
  | { kind: "peerOutdatedRefused"; name: string; viewerId: string }
  /** autoApproved: 승인 창 없이 기기의 autoApprove 로 섰다. */
  | { kind: "sessionStarted"; name: string; viewerId: string; permission: RemotePermission; autoApproved: boolean }
  | {
      kind: "sessionEnded";
      name: string;
      viewerId: string;
      permission: RemotePermission;
      durationMs: number;
      reason: RemoteSessionEndReason;
      path: RemoteConnectionPath | null;
      /** 세션 끝 정리에서 이 PC 를 잠갔고 잠긴 것을 확인했다("끝나면 잠그기"). 잠그지 않았으면 싣지 않는다. */
      locked?: boolean;
    }
  /** 세션 도중 보기 전용으로 낮췄다 — 뒤따르는 sessionEnded 의 permission 은 view 다. */
  | { kind: "sessionDowngraded"; name: string; viewerId: string }
  /** 세션이 모니터 해상도를 바꿨다(§8-N). 끝에 되돌린 것은 따로 적지 않는다. */
  | { kind: "displayModeChanged"; name: string; viewerId: string; from: RemoteDisplayMode; to: RemoteDisplayMode }
  | { kind: "hostEnabled" }
  | { kind: "hostDisabled" }
  | { kind: "relayChanged"; relayUrls: string[] }
  | { kind: "portMappingChanged"; enabled: boolean }
);
