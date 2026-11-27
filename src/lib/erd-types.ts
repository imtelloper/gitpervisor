// ERD 도메인 타입 — Rust `commands/erd_store.rs`·`erd_compare.rs`·`db/erd_schema.rs` 구조체와 1:1.
// 필드를 바꾸면 Rust 쪽도 **같은 커밋에서** 바꾼다(어긋나도 양쪽 컴파일은 통과하고 런타임에 undefined 로만 드러난다).
// 설계·저장 배치·IPC 계약은 DOCS/erd-design.md.
//
// nexus(IErd*) 원본과 다른 점: 키 `uuid`→`id`, `tableID`→`tableId` 처럼 이 저장소 표기를 따른다.
// 서버 전용 필드(createdBy)는 없고, DB 에서 만든 ERD 를 다시 읽기 위한 `source` 가 더해졌다.

export type ErdEndCount = "ONE" | "MANY";
export type ErdViewMode = "LOGICAL" | "PHYSICAL" | "BOTH";

export interface ErdColumn {
  id: string;
  tableId: string;
  name: string;
  type: string;
  /** 논리명(도메인) — LOGICAL 뷰에서 이름 대신 보인다. */
  domain: string | null;
  isPrimaryKey: boolean;
  isNullable: boolean;
  defaultValue: string | null;
  comment: string | null;
  sortOrder: number;
}

export interface ErdTable {
  id: string;
  projectId: string;
  name: string;
  comment: string | null;
  /** `#rrggbb` — null 이면 기본색. */
  color: string | null;
  posX: number;
  posY: number;
  columns: ErdColumn[];
}

/** FROM = 자식(FK 보유) 쪽, TO = 부모(참조되는) 쪽. */
export interface ErdRelation {
  id: string;
  projectId: string;
  fromTableId: string;
  fromColumnId: string;
  toTableId: string;
  toColumnId: string;
  fromCount: ErdEndCount;
  fromOptional: boolean;
  toCount: ErdEndCount;
  toOptional: boolean;
  identifying: boolean;
  label: string | null;
}

export interface ErdMemo {
  id: string;
  projectId: string;
  content: string;
  color: string | null;
  posX: number;
  posY: number;
  width: number;
  height: number;
}

/** DB 탐색기에서 만든 ERD 의 출처 — "스키마 다시 읽기"와 "ERD 보기"의 재사용 판정에 쓴다. */
export interface ErdDbSource {
  connectionId: string;
  database: string;
}

export interface ErdProject {
  id: string;
  name: string;
  description: string | null;
  tag: string | null;
  productLineId: string | null;
  version: string | null;
  /** 새 버전을 만든 원본(직전 버전). 원본이 지워지면 null 로 정리된다. */
  baseProjectId: string | null;
  source: ErdDbSource | null;
  viewMode: ErdViewMode;
  canvasWidth: number;
  canvasHeight: number;
  displayDomain: boolean;
  displayType: boolean;
  displayNull: boolean;
  displayDefault: boolean;
  displayComment: boolean;
  /** `data:image/...` URL — 목록 카드용. */
  thumbnail: string | null;
  /** RFC 3339 */
  createdAt: string;
  /** RFC 3339 — 프로젝트 안의 무엇이 바뀌어도 갱신된다. */
  updatedAt: string;
}

/** 목록용 — 테이블·관계·메모 없이 개수와 제품군 이름만 붙인다. */
export interface ErdProjectSummary extends ErdProject {
  tableCount: number;
  /** 제품군이 지워졌으면 null(미분류로 묶는다). */
  productLineName: string | null;
  productLineSortOrder: number | null;
}

export interface ErdProjectFull extends ErdProject {
  tables: ErdTable[];
  relations: ErdRelation[];
  memos: ErdMemo[];
}

// ── 요청 페이로드 ──
// Patch: 키가 없으면 그대로, `null` 이면 비운다(nullable 필드만). Rust 는 Option<Option<T>>.

export interface ErdProjectCreate {
  name: string;
  description?: string | null;
  tag?: string | null;
  productLineId?: string | null;
  version?: string | null;
  source?: ErdDbSource | null;
}

export type ErdProjectPatch = Partial<{
  name: string;
  description: string | null;
  tag: string | null;
  productLineId: string | null;
  version: string | null;
  viewMode: ErdViewMode;
  canvasWidth: number;
  canvasHeight: number;
  displayDomain: boolean;
  displayType: boolean;
  displayNull: boolean;
  displayDefault: boolean;
  displayComment: boolean;
  thumbnail: string | null;
}>;

export interface ErdTableCreate {
  name?: string;
  comment?: string | null;
  color?: string | null;
  posX?: number;
  posY?: number;
}

export type ErdTablePatch = Partial<{
  name: string;
  comment: string | null;
  color: string | null;
  posX: number;
  posY: number;
}>;

/** 자동 정렬(위치)·자동 색상(색) 같은 일괄 변경 — 파일 한 번 쓰기로 끝낸다. */
export interface ErdTableBulkPatch {
  tableId: string;
  patch: ErdTablePatch;
}

export interface ErdColumnCreate {
  name?: string;
  type?: string;
  domain?: string | null;
  isPrimaryKey?: boolean;
  isNullable?: boolean;
  defaultValue?: string | null;
  comment?: string | null;
  /** 없거나 0 이면 그 테이블 맨 끝(최대값 + 1). */
  sortOrder?: number;
}

export type ErdColumnPatch = Partial<{
  name: string;
  type: string;
  domain: string | null;
  isPrimaryKey: boolean;
  isNullable: boolean;
  defaultValue: string | null;
  comment: string | null;
  sortOrder: number;
}>;

export interface ErdColumnOrder {
  columnId: string;
  sortOrder: number;
}

export interface ErdRelationCreate {
  fromTableId: string;
  fromColumnId: string;
  toTableId: string;
  toColumnId: string;
  fromCount?: ErdEndCount;
  fromOptional?: boolean;
  toCount?: ErdEndCount;
  toOptional?: boolean;
  identifying?: boolean;
  label?: string | null;
}

export type ErdRelationPatch = Partial<{
  fromCount: ErdEndCount;
  fromOptional: boolean;
  toCount: ErdEndCount;
  toOptional: boolean;
  identifying: boolean;
  label: string | null;
}>;

export interface ErdMemoCreate {
  content?: string;
  color?: string | null;
  posX?: number;
  posY?: number;
  width?: number;
  height?: number;
}

export type ErdMemoPatch = Partial<{
  content: string;
  color: string | null;
  posX: number;
  posY: number;
  width: number;
  height: number;
}>;

// ── 가져오기(DDL·JSON·DB 스키마) ──
// id 는 임시값이다 — 백엔드가 전부 새로 발급하고 관계의 참조를 그 매핑으로 바꾼다.

export interface ErdImportColumn extends ErdColumnCreate {
  id: string;
}

export interface ErdImportTable extends ErdTableCreate {
  id: string;
  columns: ErdImportColumn[];
}

export interface ErdImportRelation extends ErdRelationCreate {
  id?: string;
}

export interface ErdImportRequest {
  project: ErdProjectCreate;
  tables: ErdImportTable[];
  relations: ErdImportRelation[];
  memos: ErdMemoCreate[];
}

/** 스키마 다시 읽기 결과 — 토스트 문구용. */
export interface ErdSyncSummary {
  tablesAdded: number;
  tablesRemoved: number;
  tablesUpdated: number;
  relationsAdded: number;
  relationsRemoved: number;
}

// ── 제품군(ERD 전용 그룹) ──

export interface ErdProductLine {
  id: string;
  name: string;
  sortOrder: number;
  /** 이 제품군을 쓰는 ERD 수 */
  erdCount: number;
  createdAt: string;
  updatedAt: string;
}

export interface ErdProductLineCreate {
  name: string;
  sortOrder?: number;
}

export type ErdProductLinePatch = Partial<{
  name: string;
  sortOrder: number;
}>;

export interface ErdProductLineOrder {
  productLineId: string;
  sortOrder: number;
}

// ── 버전·비교 ──

export interface ErdNewVersionRequest {
  version: string;
  /** 없거나 빈 문자열이면 원본 제품군을 잇는다. */
  productLineId?: string | null;
  /** 없거나 빈 문자열이면 원본 이름을 잇는다. */
  name?: string | null;
}

export type ErdDiffStatus = "added" | "removed" | "modified";

/** 비교하는 컬럼 속성 — 순서가 곧 표시 순서다. */
export type ErdCompareAttr = "type" | "isPrimaryKey" | "isNullable" | "defaultValue" | "domain" | "comment";

export type ErdAttrValue = string | boolean | null;

export interface ErdColumnChange {
  attr: ErdCompareAttr;
  base: ErdAttrValue;
  target: ErdAttrValue;
}

export interface ErdColumnDiff {
  name: string;
  status: ErdDiffStatus;
  /** added/removed: 그쪽 타입, modified: target 타입 */
  type: string | null;
  /** modified 일 때만 채워진다(나머지는 빈 배열). */
  changes: ErdColumnChange[];
}

export interface ErdTableDiff {
  name: string;
  status: ErdDiffStatus;
  /** added/removed 테이블: 전체 컬럼, modified: 바뀐 컬럼만 */
  columns: ErdColumnDiff[];
}

export interface ErdRelationDiff {
  /** "orders.user_id → users.id" */
  label: string;
  status: "added" | "removed";
}

export interface ErdProjectRef {
  id: string;
  name: string;
  version: string | null;
}

export interface ErdCompareSummary {
  tablesAdded: number;
  tablesRemoved: number;
  tablesModified: number;
  columnsAdded: number;
  columnsRemoved: number;
  columnsModified: number;
  relationsAdded: number;
  relationsRemoved: number;
}

export interface ErdCompareResult {
  base: ErdProjectRef;
  target: ErdProjectRef;
  tables: ErdTableDiff[];
  relations: ErdRelationDiff[];
  summary: ErdCompareSummary;
}

// ── DB 스키마 스냅샷(erd_db_schema_read) ──
// 모양이 importInfer 의 ParsedTable 과 같다 — DDL 파서 결과와 같은 길(buildRelations → 자동 배치)로 ERD 가 된다.

export interface ErdDbColumn {
  name: string;
  /** 엔진 표기 그대로에 길이·정밀도를 붙인 것 — "nvarchar(100)", "decimal(10,2)" */
  type: string;
  isNullable: boolean;
  isPrimaryKey: boolean;
  defaultValue: string | null;
  comment: string | null;
}

export interface ErdDbForeignKey {
  columns: string[];
  /** 참조 테이블 — `ErdDbTable.name` 과 같은 규칙으로 적는다(맞춰 찾는다). */
  refTable: string;
  refColumns: string[];
}

export interface ErdDbTable {
  /** 실제 스키마(mssql dbo, pg public 등). sqlite 는 null. */
  schema: string | null;
  /** 기본 스키마(mssql dbo·pg public·mysql 선택 DB·sqlite main)면 테이블 이름만, 아니면 "schema.table". */
  name: string;
  columns: ErdDbColumn[];
  /** PK 컬럼 이름 — 키 순서 */
  primaryKey: string[];
  foreignKeys: ErdDbForeignKey[];
  comment: string | null;
}

export interface ErdDbSchema {
  tables: ErdDbTable[];
}

// ── 화면 ──

/** ERD 화면이 보여 줄 곳 — 모아보기 ERD 탭과 ERD 창(DocTarget.erd)이 같은 값을 쓴다. 저장되지 않는다. */
export type ErdRoute = { kind: "list" } | { kind: "editor"; projectId: string };

// ── 내보내기 ──

export type ErdExportPayload = { kind: "text"; text: string } | { kind: "png"; base64: string };
