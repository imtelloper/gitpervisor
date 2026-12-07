// 프로젝트(작업 관리) 타입 — Rust `src-tauri/src/commands/pm_store.rs` 와 1:1(camelCase). 설계 DOCS/project-tasks-design.md §5~§7.
// 이 파일은 타입만 둔다 — `node --test`(tests/unit)가 값 import 없이 지나가게.

export type PmStatusKind = "todo" | "active" | "done";
export type PmPriority = "urgent" | "high" | "normal" | "low";
/** 누가 바꿨나 — 화면(user)과 MCP 도구(agent)를 이력·댓글에서 가른다(§8.1). */
export type PmActor = "user" | "agent";

export interface PmStatus {
  id: string;
  name: string;
  color: string;
  kind: PmStatusKind;
}

/** 태그·담당자 공용 이름표. 담당자는 계정이 아니다. */
export interface PmLabel {
  id: string;
  name: string;
  color: string;
}

export interface PmChecklistItem {
  id: string;
  text: string;
  done: boolean;
}

export interface PmComment {
  id: string;
  body: string;
  actor: PmActor;
  createdAt: string;
  editedAt: string | null;
}

export interface PmTask {
  id: string;
  /** 프로젝트 안 일련번호 — 화면에는 `<key>-<seq>` 로 보인다. */
  seq: number;
  parentId: string | null;
  title: string;
  /** 마크다운 */
  description: string;
  statusId: string;
  priority: PmPriority | null;
  assigneeIds: string[];
  tagIds: string[];
  /** "YYYY-MM-DD" — 시각 없음 */
  startDate: string | null;
  dueDate: string | null;
  estimateMin: number | null;
  checklist: PmChecklistItem[];
  comments: PmComment[];
  dependsOn: string[];
  createdAt: string;
  updatedAt: string;
  /** kind "done" 상태로 들어갈 때 찍히고 나오면 지워진다(Rust 가 관리). */
  closedAt: string | null;
  /** 휴지통. null 이 아니면 뷰에 안 보인다. */
  deletedAt: string | null;
}

export type PmViewKind = "list" | "board" | "calendar" | "gantt" | "table";
export type PmFieldKey =
  | "title"
  | "status"
  | "priority"
  | "assignees"
  | "tags"
  | "startDate"
  | "dueDate"
  | "estimate"
  | "seq"
  | "createdAt"
  | "updatedAt";
export type PmFilterCmp = "is" | "isNot" | "contains" | "before" | "after" | "empty" | "notEmpty";

export interface PmFilterRule {
  field: PmFieldKey;
  cmp: PmFilterCmp;
  /** id·날짜·검색어 — 비교 종류에 따라 0개 이상 */
  value: string[];
}

export interface PmViewConfig {
  filter: { op: "and" | "or"; rules: PmFilterRule[] };
  /** 비면 수동 순서(= tasks 배열 순서) */
  sort: { field: PmFieldKey; dir: "asc" | "desc" }[];
  groupBy: PmFieldKey | null;
  subtasks: "hidden" | "nested" | "flat";
  showDone: boolean;
  columns: { field: PmFieldKey; width: number | null }[];
  calendarMode: "month" | "week";
  ganttScale: "day" | "week" | "month";
}

export interface PmView {
  id: string;
  name: string;
  kind: PmViewKind;
  config: PmViewConfig;
}

export interface PmProject {
  schema: number;
  /** 저장할 때마다 +1 */
  rev: number;
  id: string;
  name: string;
  /** 작업 번호 접두어(영문 대문자·숫자 1~6자) */
  key: string;
  color: string;
  nextSeq: number;
  /** 배열 순서 = 보드 열 순서 */
  statuses: PmStatus[];
  tags: PmLabel[];
  members: PmLabel[];
  /** 배열 순서 = 탭 순서 */
  views: PmView[];
  /** 배열 순서 = 수동 정렬 순서. 휴지통에 있는 것도 들어 있다(deletedAt). */
  tasks: PmTask[];
  createdAt: string;
}

export interface PmProjectSummary {
  id: string;
  name: string;
  key: string;
  color: string;
  /** 완료(kind "done")도 휴지통도 아닌 작업 수 */
  openCount: number;
  /** openCount 중 dueDate 가 오늘(로컬)보다 앞선 것 */
  overdueCount: number;
}

/** 새 작업 — id 는 프런트가 만든다(낙관적 갱신·응답 유실 대비, 할 일과 같다). */
export interface PmTaskDraft {
  id: string;
  title: string;
  parentId: string | null;
  /** null = 하위 작업이면 부모와 같은 상태(부모가 완료면 첫 "todo"), 아니면 첫 "todo" 상태 */
  statusId: string | null;
  /** 날짜와 함께 만들기(캘린더 빈 칸) — 저장 한 번 · 이력 "created" 한 줄 */
  startDate?: string | null;
  dueDate?: string | null;
}

/** 작업 변경 한 갈래 = 이력 한 줄. Rust `PmTaskChange`(tag = "field", content = "value"). */
export type PmTaskChange =
  | { field: "title"; value: string }
  | { field: "description"; value: string }
  | { field: "status"; value: string }
  | { field: "priority"; value: PmPriority | null }
  | { field: "assignees"; value: string[] }
  | { field: "tags"; value: string[] }
  | { field: "startDate"; value: string | null }
  | { field: "dueDate"; value: string | null }
  | { field: "estimateMin"; value: number | null }
  | { field: "checklist"; value: PmChecklistItem[] }
  | { field: "dependsOn"; value: string[] };

/** 프로젝트 변경. Rust `PmProjectChange`(tag = "field", content = "value"). */
export type PmProjectChange =
  | { field: "name"; value: string }
  | { field: "key"; value: string }
  | { field: "color"; value: string }
  /** remap: 사라지는 상태 id → 그 상태의 작업이 옮겨 갈 상태 id. 빠진 상태에 작업이 남아 있는데 remap 에 없으면 거절. */
  | { field: "statuses"; value: { statuses: PmStatus[]; remap: Record<string, string> } }
  /** 목록에서 빠진 id 는 작업의 tagIds 에서도 지워진다. */
  | { field: "tags"; value: PmLabel[] }
  | { field: "members"; value: PmLabel[] };

export type PmActivityKind = "created" | "changed" | "deleted" | "restored" | "commented";

/** `<id>.activity.jsonl` 한 줄. */
export interface PmActivity {
  at: string;
  taskId: string;
  actor: PmActor;
  kind: PmActivityKind;
  /** kind "changed" 일 때 PmTaskChange 의 field */
  field: string | null;
  /** 바뀌기 전·후를 **그 시점의 이름으로** 적은 짧은 글(상태 이름·날짜·이름표 이름을 ", " 로). 우선순위는 키 그대로("high").
   *  설명·체크리스트처럼 길어지는 필드는 null. */
  from: string | null;
  to: string | null;
}

/** `pm://changed` 이벤트. projectId null = 프로젝트 목록(추가·삭제·순서)이 바뀌었다. */
export interface PmChangedEvent {
  projectId: string | null;
  rev: number;
  /** 바꾼 창의 라벨 — 받은 쪽이 자기 것이면 무시한다. MCP 가 바꿨으면 "mcp". */
  origin: string;
}
