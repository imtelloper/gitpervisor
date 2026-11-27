# ERD — nexus ERD 이식 설계

> 작성 2026-11-27. 원본: nexus 프로젝트의 ERD 기능(`FRONTEND/src/app/erd` · `BACKEND/apiErd` · `MCP_ERD`).
> 원본은 **읽기 전용**이다. 고치지 않는다.
>
> 요구(사용자 원문): "nexus 의 ERD 기능 넣자. ERD 페이지도 만들고 nexus 의 erd 기능처럼 전부 다 동작 가능하게,
> DB 접속하고 리스트에서 해당 DB 우클릭 → ERD 보기, ERD 추가도 가능하게."
>
> 이 문서만 보고 세 구현 패키지(§8)가 서로 안 부딪치고 일할 수 있게 쓴다. 계약 뼈대는 이미 있다:
> `src/lib/erd-types.ts`(타입 전부) · `src/lib/ipc.ts`(`erd*` 래퍼 전부) · `src/i18n/text-erd.ts`·`text-erd-editor.ts`(등록됨) ·
> `src/lib/erd/autoLayout.ts`·`tableWidth.ts`(nexus 순수 로직 이식 완료) · `package.json`(`@xyflow/react` 12.11.0, `html-to-image` 1.11.13).

---

## 0. 큰 결정

| 결정 | 내용 | 이유 |
|---|---|---|
| 서버 → 로컬 파일 | FastAPI+MSSQL 대신 `<data_root>/erd/` 의 JSON(§4) | 로컬 단일 사용자 앱. 설치본·dev 는 data_root 가 갈려 서로 안 덮는다(CLAUDE.md 「개발 실행」) |
| **REST 를 그대로 IPC 로** | nexus 의 엔티티 단위 API(테이블·컬럼·관계·메모 CRUD)를 커맨드 1:1 로 둔다(§5) | nexus `EditorRoot`(1594줄)가 낙관적 갱신 + 엔티티 API + 되돌리기 명령 구조다. 호출만 `Api.erd.X` → `ipc.erdX` 로 바꾸면 그대로 돈다 — 문서 통째 저장으로 바꾸면 편집기를 다시 짜야 한다. 덤으로 두 창이 같은 ERD 를 고쳐도 엔티티 단위라 서로의 변경을 통째로 덮지 않는다 |
| 순수 로직은 TS 그대로 | 자동 배치·폭/높이 모델·자동 색상·DDL/JSON 내보내기·DDL/JSON 가져오기 파서 = nexus `FRONTEND/src/lib/erd/*` 이식 | nexus 도 프런트에서 한다. Rust 로 옮기면 4방언 타입표·1043줄 파서를 복제한다 |
| Rust 가 하는 일 | 저장·버전·복제·비교·가져오기 저장·스키마 다시 읽기 병합·DB 스키마 읽기·내보내기 파일 쓰기 | 테스트(`cargo test`)로 지킬 수 있는 계산(비교·병합·id 재매핑)과 파일·DB 경계 |
| 화면 = DB 화면과 같은 자리 | 모아보기의 **ERD 탭**(DB 탭 옆) + "새 창으로 열기"(`doc-*` 창) | DB 화면이 열리는 방식 그대로(§2) |
| 라이브러리 | `@xyflow/react` 12(nexus 와 같은 판), `html-to-image`(PNG·썸네일), lucide-react, Tailwind + 테마 토큰 | MUI·sass·file-saver·date-fns 는 들이지 않는다 |

---

## 1. nexus 기능 목록과 대응

표기: **그대로** = 동작·UI 를 그대로 옮김 · **맞춰서** = 동작은 같고 이 앱 방식으로 바꿈 · **뺌** = 이유 적음.

### 1.1 목록 화면 (`app/erd/page.tsx`, `components/*`)

| nexus 기능 | 처리 | 비고 |
|---|---|---|
| 카드 그리드(썸네일·이름·버전 배지·설명·테이블 수·수정일) | 그대로 | 날짜는 `date-fns` 대신 `toLocaleDateString`(현재 로캘) |
| 제품군별 묶음(제품군 정렬 순서 → 이름, 미분류는 맨 뒤), 묶음 안은 이름 → 버전 내림차순 | 그대로 | `buildGroups`·`compareVersionDesc` 를 옮긴다 |
| 검색(이름·제품군 이름) | 그대로 | |
| 툴바: 새 프로젝트 / 가져오기 / 제품군 관리 | 그대로 | "새 ERD" 가 사용자 요구의 "ERD 추가" 중 빈 ERD 쪽 |
| 카드 메뉴: 설정 / 새 버전 / 버전 비교 / 복제 / 삭제 | 그대로 | `confirm()`·`alert()` → `useUi().askConfirm`·`pushToast` |
| 카드 메뉴: **새 창으로 열기** | 추가 | `openErdWindow({kind:"editor", projectId})` |
| 빈 상태(프로젝트 없음 / 검색 결과 없음), 불러오는 중 | 그대로 | |
| 프로젝트 폼 모달(이름·설명·제품군·버전) — 만들기/설정 | 그대로 | |
| 제품군 관리 모달(추가·이름 변경·삭제·드래그 순서·사용 ERD 수, 삭제 시 "N개는 미분류로") | 그대로 | 같은 이름 추가 = 기존 것 반환, 이름 변경 중복 = 오류 |
| 가져오기 모달(SQL DDL / ERD JSON 붙여넣기·파일 선택·실시간 미리보기 "테이블 N · 관계 M") | 그대로 | 파일은 `<input type=file>` + `file.text()`(웹뷰에서 동작) |
| 새 버전 모달(마지막 숫자 +1 제안, 이름 선택, 만든 뒤 편집기로) | 그대로 | |
| 버전 비교 모달(대상 선택 — 같은 제품군 먼저, 요약 3칸, 테이블·컬럼·관계 차이, 차이 없음 안내) | 그대로 | `changes` 는 객체 대신 배열(§3) |

### 1.2 편집기 (`app/erd/[uuid]/components/*`)

| nexus 기능 | 처리 | 비고 |
|---|---|---|
| 상단바: ← 목록 / 실행 취소·다시 실행 / 프로젝트 이름(더블클릭 변경) / 테이블 수 / 자동 정렬 / 자동 색상 / 내보내기 / 설정 / 저장 상태(저장 중·저장됨·실패) | 그대로 | |
| 상단바: **스키마 다시 읽기** | 추가 | `project.source` 가 있을 때만(§6.3) |
| 왼쪽 도구줄: 선택(V) / 영역 선택 / 화면 이동 / 테이블 추가(캔버스 클릭) / 메모 추가 / 관계 프리셋 4종(0..1·0..N·1..1·1..N, 부모→자식 순서 선택) / 자동 정렬 / 자동 색상 / 관계 호버 정보 토글 / 논리·물리 뷰 토글 | 그대로 | |
| 관계 도구: 부모 클릭 → 자식 클릭 → 자식에 FK 컬럼 자동 생성 + 관계 생성, Esc 취소 | 그대로 | `pickRelationTable` |
| 핸들 드래그로 관계 연결(활성 프리셋 카디널리티) | 그대로 | |
| FK 컬럼 자동 정렬(`autoArrangeFKColumns`) | 그대로 | |
| 캔버스: 줌·팬·미니맵·컨트롤·도트 배경·Fit View·콘텐츠 bbox + 여백 1200 팬 영역·미니맵 앵커 | 그대로 | 색은 CSS 변수(§7.3) |
| 노드 선택 상태 미러링(선택 유지) | 그대로 | |
| 테이블 노드: 제목 더블클릭 변경, PK 클릭 토글, 타입·기본값·주석 더블클릭 편집, NULL 클릭 전환, ▲▼ 이동, ⠿ 행 드래그 재정렬(드롭 라인), ✎ 상세 편집, × 삭제, 빈 테이블 안내 | 그대로 | |
| 테이블 플로팅 툴바(선택 시: ＋컬럼·색상 팔레트·초기화·삭제) / 다중 선택 일괄 툴바("테이블 N개" + 일괄 색상·삭제) | 그대로 | |
| 줌아웃(<0.55) 대형 제목 오버레이(테이블 폭에 맞춘 글자 + 색 틴트, z-index 1001) | 그대로 | |
| Delete/Backspace 로 선택 노드·관계 삭제 | 그대로 | |
| 관계선: 4-pass 라우팅(직선화·클램프·de-collision·corridor lane), 카디널리티 마커(까마귀발), 식별/비식별 선, 호버 정보, 클릭 → 관계 팝오버 | 그대로 | |
| 관계 팝오버: FROM/TO 각각 하나·다수 + 선택(0), 식별 관계, 레이블, 삭제, 완료 | 그대로 | |
| 컬럼 편집 모달: 이름·타입(자주 쓰는 타입 목록)·도메인(논리명)·PK·NULL 허용·기본값·주석, 새 컬럼/수정 | 그대로 | |
| 메모 노드: 7색, 더블클릭 작성, 크기 조절(NodeResizer), 삭제 | 그대로 | |
| 설정 모달: 제목·설명·태그·시작 뷰 모드·표시 항목(도메인·타입·NULL·기본값·주석)·캔버스 크기·썸네일(파일 올리기 ≤3MB·화면 캡처·제거) | 그대로 | |
| 내보내기 모달: DDL(MySQL·PostgreSQL·Oracle·SQL Server) / JSON(백업) / PNG, 미리보기, 복사, 다운로드 | 맞춰서 | "다운로드" = `ipc.erdExportSave`(Rust 가 저장 대화상자를 띄움). 웹 `a[download]`·file-saver 안 씀 |
| 되돌리기/다시 실행(Ctrl+Z / Ctrl+Shift+Z·Ctrl+Y, 100단계, 입력 중 제외) | 그대로 | |
| 드래그 종료 때만 위치 저장, 다중 드래그 되돌리기 스냅샷 | 그대로 | |
| 자동 정렬(허브 팔방 3×3 / 계층, 16:9 shelf-pack) | 그대로 | `src/lib/erd/autoLayout.ts`(이식 완료) — 저장은 `erdTablesUpdate` 한 번 |
| 자동 색상(이름 계열 → 관계 → 낱개 무채색, 무리 수만큼 색 생성) | 그대로 | 저장은 `erdTablesUpdate` 한 번(nexus 의 테이블당 PATCH 를 고친다) |

### 1.3 DB 에서 ERD (`BACKEND/scripts/erd_import_from_db.py`)

| nexus | 처리 | 비고 |
|---|---|---|
| CLI 스크립트: MSSQL `dbo` 테이블·컬럼·PK·FK·MS_Description 주석 → 그리드 배치 → import API | 맞춰서 | DB 사이드바 우클릭 **ERD 보기 / ERD 추가**(§2.3). 엔진 4종 전부(mssql·postgres·mysql·sqlite), 모든 스키마. 배치는 그리드가 아니라 가져오기와 같은 자동 배치 |
| 다시 가져오면 새 프로젝트 | 맞춰서 | **스키마 다시 읽기**로 같은 프로젝트를 갱신(위치·색·논리명 유지, §6.3) |

### 1.4 뺀 것

| nexus | 이유 |
|---|---|
| 로그인·권한(AuthGuard, `canWrite`), `createdBy` | 로컬 단일 사용자 — 항상 쓰기 가능. `canWrite` 분기는 `true` 상수로 남기지 말고 지운다 |
| `MCP_ERD/`(에이전트용 MCP 서버 — erd_build_schema·auto_layout·auto_color·compare 툴) | 사용자에게 보이는 ERD 기능이 아니다. 이 앱의 MCP(`DOCS/mcp-server-design.md`)에 붙이는 것은 별도 요청 때 |
| 실시간 협업(SSE presence) | nexus 에도 없다(미착수) |
| Next.js 라우팅(`/erd`, `/erd/[uuid]`) | 화면 전환은 스토어 `route`(§2.4) |

---

## 2. 화면 구성·진입점

### 2.1 호스트 두 곳 — 같은 컴포넌트 `<ErdWorkspace />`

1. **모아보기 ERD 탭** — `AggregateTerminals.tsx` 의 DB 탭과 똑같이: 그리드를 언마운트하지 않고 `absolute inset-x-0 bottom-0 top-10 z-40` 로 덮는다.
   탭을 닫기 전까지는 뒤로 가도(`invisible`) 마운트를 유지한다(편집 중 상태·되돌리기 스택 보존). 칩 줄에 `[Workflow] ERD` 칩
   (누르면 앞↔뒤, `ExternalLink` = 새 창으로, `X` = 탭 닫기, 우클릭 = 새 창으로 메뉴). DB·리포트·ERD 는 **하나만 앞에** 온다.
   모아보기 별도 창(`AggregateWindow`)도 같은 컴포넌트라 그대로 된다.
2. **ERD 창** — `doc-*` 창 인프라(`lib/floating.ts`). `DocTarget.erd?: ErdRoute` 를 더하고 `DocWindow` 에 `ErdWindow` 분기
   (`DbWindow` 와 같은 모양: `FloatTitleBar` + `<ErdWorkspace/>` + `ConfirmHost`·`PromptHost`·`Toasts`).
   창 id: 목록 = 고정 `"erd"`, 편집기 = `fnv16("erd:" + projectId)` — 같은 대상을 다시 열면 Rust 싱글턴 분기가 기존 창에 포커스만 준다
   (`openLogWindow` 와 같은 규칙). 크기 `[1280, 860]`.

### 2.2 진입 버튼

| 어디 | 무엇 |
|---|---|
| 모아보기 "+" 메뉴 | DB 항목 **바로 아래** `[Workflow] ERD` → ERD 탭 열기(목록) |
| ERD 탭 칩 | 앞↔뒤 / 새 창으로 / 닫기 |
| ERD 목록 툴바 | 새 ERD · 가져오기 · 제품군 관리 |
| ERD 목록 카드 메뉴 | 설정 · 새 버전 · 버전 비교 · 복제 · 새 창으로 열기 · 삭제 |
| DB 사이드바 — **데이터베이스 노드 우클릭** | `ERD 보기` · `ERD 추가` (SQL 엔진만 — `isSqlEngine(engine)`, mongodb·redis 는 메뉴 자체를 안 띄운다) |

### 2.3 "ERD 보기" / "ERD 추가"

- **ERD 보기**: `erdProjectsList()` 에서 `source = {connectionId, database}` 가 같은 프로젝트를 찾는다(여럿이면 `updatedAt` 최신).
  있으면 그 편집기를 연다. 없으면 **ERD 추가**와 같은 생성 과정을 이름을 묻지 않고(이름 = DB 이름) 돌린 뒤 연다.
  → 보기 결과가 일반 ERD 프로젝트로 저장된다(위치·색을 고쳐도 다음에 그대로). 최신 DB 를 반영하려면 편집기의 "스키마 다시 읽기".
- **ERD 추가**: `askPrompt`(기본값 = DB 이름)로 이름을 받고 항상 새로 만든다.
- 생성 과정(shell): `erdDbSchemaRead(connId, db)` → `erdImportFromDbSchema(schema, name, source)`(importInfer, §6.2) → `erdProjectImport(req)` → `openRoute({kind:"editor", projectId})`.
  테이블이 0개면 만들지 않고 토스트로 알린다. 진행 중엔 토스트(`pushToast` "스키마를 읽는 중…")를 띄우고 끝나면 닫는다.
- DB 창(`doc-db`) 안의 사이드바에서 누르면 그 창엔 ERD 탭이 없으므로 ERD 창을 연다(§2.4 `openRoute`).

### 2.4 화면 전환 (스토어 `src/stores/erd.ts`, shell 소유)

```ts
import type { ErdRoute } from "../lib/erd-types";   // { kind: "list" } | { kind: "editor"; projectId }

interface ErdState {
  /** 모아보기에 ERD 칩이 있는가 / 그리드 위를 덮고 있는가. ERD 창에서는 쓰지 않는다. */
  tabOpen: boolean;
  front: boolean;
  route: ErdRoute;
  /** 이 창이 ERD 를 직접 그리는가. ERD 창은 마운트 때 "window" 로 둔다. 기본: doc 창이면 "none", 아니면 "tab". */
  host: "tab" | "window" | "none";
  /** host=tab: route 바꾸고 tabOpen·front=true. host=window: route 만. host=none(DB 창 등): openErdWindow(route). */
  openRoute: (route: ErdRoute) => void;
  setFront: (front: boolean) => void;
  closeTab: () => void;
  openFromDb: (conn: { id: string; name: string }, database: string, mode: "view" | "add") => Promise<void>;
  /** 편집기 "스키마 다시 읽기" — 결과 요약을 토스트로. 실패는 토스트(삼키지 않는다). */
  resyncFromDb: (projectId: string) => Promise<void>;
}
export const useErd = create<ErdState>()(...);
```

모아보기 쪽(`AggregateTerminals.tsx`) 연결: `erdActive = tabOpen && front && !reportActive`, DB 의 `dbActive` 에 `&& !erdActive`,
`showDb()`·리포트 버튼은 `setFront(false)`, `useOccludesWebview(reportActive || dbActive || erdActive)`, 466행 근처
"리포트/DB 가 앞이면" 판정에도 `erdActive` 를 더한다. **이 파일은 원격 데스크톱 WIP 가 3줄 고쳐 둔 상태다 — 작은 Edit 만.**

목록은 마운트·자기 변경 직후·`window` `focus` 때 다시 읽는다(다른 창 편집기가 바꾼 것을 따라간다). 실시간 동기화는 없다.

---

## 3. 데이터 모델

**정본은 `src/lib/erd-types.ts`** 다(주석에 의미까지 적혀 있다). Rust 는 같은 이름·같은 필드로 1:1:

- 구조체 `#[serde(rename_all = "camelCase")]`, 필드 snake_case(`table_id` ↔ `tableId`, `pos_x` ↔ `posX`, `is_primary_key` ↔ `isPrimaryKey`).
- 열거: `ErdEndCount` = `"ONE" | "MANY"`(`#[serde(rename_all = "UPPERCASE")]`), `ErdViewMode` = `"LOGICAL" | "PHYSICAL" | "BOTH"`,
  `ErdDiffStatus` = 소문자, `ErdCompareAttr` = camelCase(`isPrimaryKey`…).
- 디스크에서 읽는 구조체는 `#[serde(default)]` 로 필드 추가에 견딘다.
- **Patch** 의 nullable 필드(`description`, `tag`, `productLineId`, `version`, `thumbnail`, `comment`, `color`, `domain`, `defaultValue`, `label`)는
  `Option<Option<T>>` + `#[serde(default, deserialize_with = "some_or_null")]` — 키 없음 = 그대로, `null` = 비움.
  헬퍼는 erd 모듈 안에 하나(`fn some_or_null<'de, D, T: Deserialize<'de>>(d: D) -> Result<Option<Option<T>>, D::Error> { Option::deserialize(d).map(Some) }`).
- `ErdExportPayload` 는 `#[serde(tag = "kind", rename_all = "lowercase")]` enum `Text { text }` / `Png { base64 }`.
- `ErdAttrValue`(비교 값) = JSON `string | boolean | null` — Rust `Option<ErdAttrValue>` + `#[serde(untagged)] enum ErdAttrValue { Bool(bool), Text(String) }`.

nexus 와 다른 점: `uuid`→`id`, `xxxID`→`xxxId`, `createdBy` 없음, `source: ErdDbSource | null` 추가, 비교의 `changes` 가
`{attr: [base, target]}` 객체에서 `ErdColumnChange[]`(순서 = `type, isPrimaryKey, isNullable, defaultValue, domain, comment`)로, `summary` 가
`Record<string, number>` 에서 고정 필드 `ErdCompareSummary` 로, 위치 일괄 저장 `positions` 가 일반화된 `ErdTableBulkPatch[]` 로.

기본값(nexus DTO 그대로): 프로젝트 `viewMode BOTH, canvas 6000×4000, displayType·displayNull true, 나머지 false` ·
테이블 `name "table", pos 0,0` · 컬럼 `name "column", type "VARCHAR", isNullable true, sortOrder = 맨 끝` ·
관계 `fromCount MANY, fromOptional true, toCount ONE, toOptional false, identifying false` · 메모 `content "", 220×140`.
(기본 이름 `table`·`column` 은 식별자라 번역하지 않는다.)

---

## 4. 저장 배치

```
<data_root>/erd/
├── product-lines.json          {"productLines": [ {id, name, sortOrder, createdAt, updatedAt}, ... ]}   (erdCount 는 저장 안 함 — 목록 때 센다)
└── projects/
    └── <projectId>.json        ErdProjectFull 그대로(썸네일 data URL 포함), compact JSON
```

- `data_root` = `crate::state::data_root(app)` — 설치본(`com.greathoon.gitpervisor`)과 dev(`.dev`)가 다른 폴더라 프로세스 사이 동시 저장은 없다.
- **쓰기**: `crate::state::save_bytes_at(path, bytes)`(tmp → rename 원자적 쓰기 + 전역 `SAVE_LOCK`). 새 쓰기 함수를 만들지 않는다.
- **읽고-고치고-쓰기 직렬화**: erd 모듈의 `static ERD_LOCK: Mutex<()>` 하나로 모든 erd 변경 커맨드를 감싼다(같은 프로세스의 두 창·
  `Promise.all` 로 동시에 온 패치가 서로를 덮지 않게). `// ponytail: 전역 락 — 프로젝트별 락은 체감 지연이 생기면`. 락은
  `.unwrap_or_else(|e| e.into_inner())`(lib.rs 테스트가 잡는다).
- **id**: Rust 가 `uuid::Uuid::new_v4().to_string()` 으로 발급. 경로에 쓰는 id(`projectId`)는 **반드시 검증** — `[0-9A-Za-z-]{1,64}` 가
  아니면 파일을 건드리기 전에 거절한다(경로 탈출 차단, 보안 경계 — 오류 코드는 §5 끝). 엔티티 id(테이블·컬럼…)는 파일 안 검색 키일 뿐이라 검증 불필요.
- **변경 시각**: 모든 변경 커맨드는 그 프로젝트의 `updatedAt` 을 지금(RFC 3339, `chrono::Utc::now().to_rfc3339()`)으로.
- **손상 파일**: 파싱 실패 시 `state.rs::load_json_at` 철학 그대로 — `<id>.corrupt` 로 옮기고 `log::error!` 를 남긴다. 목록에서는 빠지고,
  `erd_project_get` 은 오류를 돌려준다(조용히 빈 프로젝트를 만들지 않는다).
- **크기 상한**: `thumbnail` 은 `data:image/` 로 시작하고 4MiB + 256바이트 이하만 받는다(아니면 거절 — 편집기의 3MB 파일 상한을 base64 로 실은 data URL 이 정확히 4MiB + 머리라서). 프로젝트 파일 하나에 썸네일이 들어 있어 위치 하나 바꿀 때도
  통째로 다시 쓴다 — 수백 KB 라 문제없다. `// ponytail: 썸네일 분리 파일은 쓰기 지연이 체감될 때`.
- 삭제는 파일 삭제(휴지통 아님 — 앱 데이터). 삭제 전 확인은 프런트가 한다.

---

## 5. IPC 계약

모든 커맨드: `#[tauri::command(async)]` + `Result<T, IpcError>`, 이름 `erd_*`. 인자 키는 TS camelCase ↔ Rust snake_case(Tauri 자동 변환).
TS 래퍼는 **이미 `src/lib/ipc.ts` 에 있다**(`erdDbSchemaRead` 는 DB 구역 끝, 나머지는 바로 아래 `---- ERD ----` 구역). 시그니처를 바꾸면 양쪽을 같은 커밋에서.

| TS (`ipc.`) | 커맨드 | 인자 | 반환 | 종류 | 의미 |
|---|---|---|---|---|---|
| erdProductLinesList | erd_product_lines_list | — | `ErdProductLine[]` | call | sortOrder → name 순, erdCount 계산 |
| erdProductLineCreate | erd_product_line_create | input: ErdProductLineCreate | ErdProductLine | mutating | 이름 trim, 빈 이름 거절, 같은 이름이면 기존 것 반환 |
| erdProductLineUpdate | erd_product_line_update | productLineId, patch | ErdProductLine | mutating | 이름 중복 = `ErrorCode::Conflict` |
| erdProductLineDelete | erd_product_line_delete | productLineId | void | mutating | 쓰던 프로젝트의 productLineId = null |
| erdProductLinesReorder | erd_product_lines_reorder | orders: ErdProductLineOrder[] | void | mutating | |
| erdProjectsList | erd_projects_list | — | `ErdProjectSummary[]` | call | updatedAt 내림차순, tableCount·제품군 이름/순서 붙임 |
| erdProjectGet | erd_project_get | projectId | ErdProjectFull | call | 없으면 NotFound |
| erdProjectCreate | erd_project_create | input: ErdProjectCreate | ErdProject | mutating | 이름 trim, 빈 이름 거절 |
| erdProjectUpdate | erd_project_update | projectId, patch | ErdProject | mutating | |
| erdProjectDelete | erd_project_delete | projectId | void | mutating | 다른 프로젝트의 baseProjectId 가 이것이면 null |
| erdProjectDuplicate | erd_project_duplicate | projectId | ErdProject | mutating | 깊은 복사·id 재매핑, 이름 + `text_erd::project_copy_suffix()`(" (복사본)"/" (copy)"), source 는 **복사하지 않는다**(보기 재사용 대상이 둘이 되지 않게) |
| erdProjectNewVersion | erd_project_new_version | projectId, input: ErdNewVersionRequest | ErdProject | mutating | 깊은 복사, version 지정(빈 값 거절), baseProjectId = 원본, 빈 productLineId·name 은 원본 상속, source 복사 안 함 |
| erdProjectCompare | erd_project_compare | baseId, targetId | ErdCompareResult | call | nexus `compare` 그대로(§6.4) |
| erdProjectImport | erd_project_import | input: ErdImportRequest | ErdProject | mutating | 임시 id → 새 id, 매핑 안 되는 관계는 버림 |
| erdProjectSyncSchema | erd_project_sync_schema | projectId, input: ErdImportRequest | ErdSyncSummary | mutating | §6.3 병합 |
| erdExportSave | erd_export_save | suggestedName, payload: ErdExportPayload | `string \| null` | mutating(30분) | Rust 가 저장 대화상자(`app.dialog().file().set_file_name(..).add_filter(..).save_file(cb)` + oneshot — `image_doc.rs::asset_pick_file` 과 같은 방식)를 띄우고 고른 경로에 쓴다. 취소 = null. 경로는 프런트에서 받지 않는다(보안 경계). png 는 base64 디코드 |
| erdTableCreate | erd_table_create | projectId, input | ErdTable | mutating | columns = [] |
| erdTableUpdate | erd_table_update | projectId, tableId, patch | ErdTable | mutating | |
| erdTableDelete | erd_table_delete | projectId, tableId | void | mutating | 물린 관계 삭제 |
| erdTablesUpdate | erd_tables_update | projectId, items: ErdTableBulkPatch[] | void | mutating | 파일 한 번 쓰기, 없는 tableId 는 건너뜀 |
| erdColumnCreate | erd_column_create | projectId, tableId, input | ErdColumn | mutating | sortOrder 없거나 0 → 그 테이블 최대 + 1(빈 테이블이면 0) |
| erdColumnUpdate | erd_column_update | projectId, columnId, patch | ErdColumn | mutating | |
| erdColumnDelete | erd_column_delete | projectId, columnId | void | mutating | 물린 관계 삭제 |
| erdColumnsReorder | erd_columns_reorder | projectId, tableId, orders: ErdColumnOrder[] | void | mutating | 그 테이블의 컬럼만 |
| erdRelationCreate | erd_relation_create | projectId, input | ErdRelation | mutating | 네 참조가 다 있어야 함(아니면 NotFound) |
| erdRelationUpdate | erd_relation_update | projectId, relationId, patch | ErdRelation | mutating | |
| erdRelationDelete | erd_relation_delete | projectId, relationId | void | mutating | |
| erdMemoCreate / Update / Delete | erd_memo_create / _update / _delete | projectId, (memoId), input/patch | ErdMemo / void | mutating | |
| erdDbSchemaRead | erd_db_schema_read | connectionId, database | ErdDbSchema | call(attempts 1, 120초) | §6.1 |

없는 대상: `ErrorCode::NotFound`(메시지에 종류와 id). 잘못된 입력(빈 이름·빈 버전·잘못된 id·큰 썸네일): 이 저장소엔 입력 오류 전용
코드가 없으므로 `ErrorCode::Io` + 무엇이 왜 틀렸는지 담은 메시지(문구는 `text_erd`). 제품군 이름 중복만 `ErrorCode::Conflict`.

---

## 6. DB 스키마·병합·비교

### 6.1 `erd_db_schema_read` (Rust, `src-tauri/src/db/erd_schema.rs`)

`db.rs` 의 비공개 항목(`client_of`, `DbClient`, `run_rows`, `gstr`, `format_sql_type`, `err`)을 써야 하므로 `db/grid_edit.rs` 처럼
**db 의 자식 모듈**로 둔다(`db.rs` 에 `pub mod erd_schema;` 한 줄). 연결은 `client_of(&state, &connection_id)` — 연결 안 됐으면 그 오류 그대로.

엔진별로 **테이블 전체를 한 번에** 읽는다(테이블마다 왕복하지 않는다 — `db_table_meta` 를 N번 부르면 큰 DB 에서 느리다):

| 엔진 | 테이블·컬럼 | PK | FK(다중 컬럼은 제약별로 묶고 순서 유지) | 주석 |
|---|---|---|---|---|
| mssql | `INFORMATION_SCHEMA.COLUMNS` ⋈ `TABLES`(BASE TABLE, 모든 스키마), ORDINAL_POSITION 순 | TABLE_CONSTRAINTS ⋈ KEY_COLUMN_USAGE(스키마까지 조인, ORDINAL_POSITION) | `sys.foreign_keys` ⋈ `sys.foreign_key_columns`(constraint_column_id 순) + 스키마 이름 | `sys.extended_properties` `MS_Description`(minor_id 0 = 테이블) |
| postgres | `information_schema.columns`(pg_catalog·information_schema 제외) | `pg_constraint contype='p'`(conkey 순) | `pg_constraint contype='f'`(conkey·confkey 짝) | `obj_description`·`col_description` |
| mysql | `information_schema.COLUMNS WHERE TABLE_SCHEMA = database` | `COLUMN_KEY='PRI'` + `KEY_COLUMN_USAGE`(PRIMARY) 순서 | `KEY_COLUMN_USAGE` 의 `REFERENCED_*` (CONSTRAINT_NAME 별, ORDINAL_POSITION) | `COLUMN_COMMENT`·`TABLES.TABLE_COMMENT` |
| sqlite | `sqlite_master type='table' AND name NOT LIKE 'sqlite_%'` + `PRAGMA table_info` | table_info 의 `pk` 순번 | `PRAGMA foreign_key_list`(id 별, seq 순) | 없음(null) |

- mssql 은 `db_table_meta` 와 같은 방식으로 대상 database 를 고른다(`mssql_table_meta` 참고). sqlx 엔진은 `sql_tables` 가 database 를 다루는 방식을 따른다.
- 타입 문자열: mssql 은 `format_sql_type`(이미 있음) — `nvarchar(100)`, `nvarchar(MAX)`, `decimal(10,2)`. 다른 엔진은 그 엔진이 주는 전체 타입
  (pg `format_type()`, mysql `COLUMN_TYPE`, sqlite 선언 타입).
- 기본값: mssql 은 바깥 `(( ))`·따옴표를 nexus 스크립트처럼 벗긴다. 나머지는 그대로.
- **이름 규칙**(`ErdDbTable.name`·`ErdDbForeignKey.refTable` 둘 다): 기본 스키마(mssql `dbo`, pg `public`, mysql 선택 DB, sqlite)면 테이블 이름만,
  아니면 `schema.table`. 그래야 FK 가 이름으로 맞춰진다.
- 순수 함수로 뗀다: 행(이미 문자열로 뽑은 튜플들) → `ErdDbSchema` 조립(그룹핑·PK 표시·FK 묶기·이름 규칙)은 DB 없이 테스트한다.

### 6.2 스키마 → ERD (TS, shell — `src/lib/erd/importInfer.ts`)

`ErdDbTable` 은 importInfer 의 `ParsedTable` 과 **같은 모양**이다(`ParsedTable = ErdDbTable` 로 둔다). 새 공개 함수:

```ts
export function erdImportFromDbSchema(schema: ErdDbSchema, projectName: string, source: ErdDbSource): ErdImportRequest
// = buildRelations(schema.tables, { excludeNoise: false, inferRelations: false }) → buildImportRequest(...)
//   + project.source = source, project.description = msg.erd.(…)(connection·database)
```
DB 는 실제 FK 가 있으므로 이름 추론·노이즈 필터는 끈다(nexus 스크립트도 FK 만 쓴다). 배치는 가져오기와 같은 `computeLayoutKeyed`.

### 6.3 스키마 다시 읽기 병합 (Rust 순수 함수, `commands/erd_sync.rs`)

`erd_project_sync_schema(projectId, fresh: ErdImportRequest)` — 프런트가 §6.2 로 만든 새 요청과 저장된 프로젝트를 합친다:

1. 테이블은 이름(소문자)으로 맞춘다.
2. **맞은 테이블**: id·posX·posY·color 유지, comment 는 DB 값. 컬럼은 이름(소문자)으로 맞춰 — 맞은 컬럼은 id·**domain(논리명) 유지**하고
   type·isPrimaryKey·isNullable·defaultValue·comment·sortOrder 를 DB 값으로. DB 에만 있는 컬럼은 추가, 저장본에만 있는 컬럼은 삭제(+물린 관계).
   하나라도 바뀌면 tablesUpdated += 1.
3. **새 테이블**: 새 id. 위치 = fresh 의 배치를 통째로 옮겨 기존 테이블들 아래(기존 최하단 + 200, 기존 최좌단에 맞춤)에 둔다. 높이는
   `45 + 29 × 컬럼 수 + 1`(`src/lib/erd/tableWidth.ts` 의 높이 모델과 같은 상수). 기존 테이블이 없으면 fresh 위치 그대로.
4. **사라진 테이블**: 삭제(+물린 관계).
5. **관계**: fresh 관계를 최종 컬럼 id 로 바꿔, 같은 (fromColumnId, toColumnId) 관계가 이미 있으면 그대로 두고(사용자가 고친 카디널리티·레이블 유지),
   없으면 추가. 끝점이 사라진 기존 관계는 삭제. 끝점이 남은 사용자 관계는 **유지**(DB 에서 FK 가 빠졌어도 지우지 않는다 — 데이터 손실 쪽으로 기울지 않는다).
6. 메모·프로젝트 설정 불변, updatedAt 갱신. 반환 `ErdSyncSummary`.

### 6.4 버전 비교 (Rust 순수 함수, `commands/erd_compare.rs`)

nexus `erdService.compare` 그대로: 테이블·컬럼은 이름(소문자) 매칭, 정렬은 소문자 이름순, 추가/삭제 테이블은 테이블 카운터만 올리고 컬럼 목록은
sortOrder 순으로 전부 싣는다, 양쪽에 있는 테이블은 바뀐 컬럼만(속성 순서 §3), 관계는 `"from테이블.컬럼 → to테이블.컬럼"` 라벨 집합 차.

---

## 7. 내보내기·가져오기·테마·CSP

### 7.1 내보내기
- DDL·JSON: `src/lib/erd/ddl.ts`·`jsonExport.ts`(editor 가 nexus 에서 이식) → 미리보기·복사(`navigator.clipboard.writeText`)·저장(`erdExportSave(name, {kind:"text", text})`).
- PNG: `html-to-image` `toPng(.react-flow 요소, { backgroundColor: getComputedStyle(root).getPropertyValue("--color-base"), pixelRatio, cacheBust: true, filter: 미니맵·컨트롤 제외 })` →
  `data:image/png;base64,` 를 떼고 `erdExportSave(name, {kind:"png", base64})`. 썸네일 캡처도 같은 함수(pixelRatio 낮게) → `erdProjectUpdate(id, {thumbnail})`.
- 파일 이름: 프로젝트 이름에서 파일명 금지 문자(`\/:*?"<>|`)를 `_` 로.

### 7.2 가져오기
- DDL/JSON: `importInfer.ts`(shell 이 이식) `inferSchema(text)` → 미리보기 → `erdProjectImport`. 파서가 던지는 오류 문구는 `msg.erd.*`(currentMessages)로.

### 7.3 테마
- React Flow 기본 CSS(`@xyflow/react/dist/style.css`)는 `src/components/erd/editor/erd-editor.css` 에서 import 하고(`pdf.css` 와 같은 방식),
  색은 앱 토큰 CSS 변수로 덮는다: 배경 `--color-base`, 노드 카드 `--color-panel`, 보더 `--color-edge`, 강조·선택 `--color-accent`, 글자 `--color-fg`/`--color-fg-dim`,
  PK `--color-mod`, 위험 `--color-danger`. 다크/라이트·사용자 테마가 자동으로 따라온다. 테이블 팔레트 8색은 nexus 값 그대로(사용자 데이터 색).
- 나머지 UI 는 Tailwind 클래스(`bg-panel`, `border-edge`, `text-fg-dim`, `hover:bg-raised`, `text-accent` …). 모달은 기존 모달 모양을 본뜬다.

### 7.4 CSP(릴리스 번들) — 바꿀 것 없음
`src-tauri/tauri.conf.json`: `img-src 'self' data: blob: …` · `style-src(-attr/-elem) 'unsafe-inline'` · `connect-src 'self' ipc: http://ipc.localhost` · `font-src 'self' data:`.
- 썸네일 `<img src="data:…">`: img-src data: ✓
- html-to-image: DOM → SVG foreignObject → `data:image/svg+xml` 를 `<img>` 로 로드(img-src data: ✓) → canvas `toDataURL`(CSP 무관) ✓. 인라인 style 복제 ✓.
  웹폰트 임베드용 `fetch` 는 같은 origin(`'self'`) 자산만 — 외부 폰트가 없어 막히는 요청이 없다.
- React Flow: 인라인 style·SVG 만 쓴다 ✓. eval·Worker·WASM 없음.
- 그래도 dev 창은 CSP 가 없으므로 PNG 내보내기·썸네일 캡처는 **prod 모드에서 한 번 실기 확인**(`node tests/e2e/shard.mjs prod` — 릴리스 전, CLAUDE.md 「검증」).

---

## 8. 구현 패키지

공통: CLAUDE.md 「코드 규칙」 전체. 문구는 카탈로그(한국어·영어 나란히), `confirm()`·`alert()` 금지(→ `askConfirm`·`pushToast`), 에러 삼키지 않기,
`any` 금지. nexus 코드 이식 시: `uuid`→`id`, `xxxID`→`xxxId`, `IErd*`→`Erd*`(`src/lib/erd-types.ts`), `Api.erd.X(...)` → `ipc.erdX(projectId, ...)`
(Rust 는 파일이 프로젝트 단위라 엔티티 커맨드에 **projectId 가 먼저 붙는다**), `next/navigation`·MUI·scss 제거. tsc 가 빠진 이름을 전부 잡는다.

### 8.1 패키지 backend — Rust

소유 파일(새로 만든다):
- `src-tauri/src/commands/erd.rs` — 커맨드(얇게: 락 → load → 순수 함수 → save)
- `src-tauri/src/commands/erd_store.rs` — 구조체(§3)·경로(§4)·id 검증·load/save·엔티티 조작 순수 함수·`some_or_null`·`#[cfg(test)]`
- `src-tauri/src/commands/erd_compare.rs` — §6.4 순수 함수 + 테스트
- `src-tauri/src/commands/erd_sync.rs` — §6.3 순수 함수 + 테스트
- `src-tauri/src/db/erd_schema.rs` — `erd_db_schema_read` + 엔진별 조회 + 행→스키마 순수 조립 + 테스트
- `src-tauri/src/i18n/text_erd.rs` — 문구 함수(복사본 접미사, 빈 이름, 빈 버전, 대상 없음, 잘못된 id, 큰 썸네일, 제품군 이름 중복, 저장 실패 what, 대화상자 제목·필터 이름 …)

공유 파일(작은 Edit 만, 자기 줄을 Grep 으로 확인):
- `src-tauri/src/commands/mod.rs` — `pub mod erd; pub mod erd_store; pub mod erd_compare; pub mod erd_sync;`(기존 줄 옆)
- `src-tauri/src/db.rs` — `pub mod grid_edit;` 아래 `pub mod erd_schema;` 한 줄
- `src-tauri/src/i18n.rs` — `pub mod text_db;` 아래 `pub mod text_erd;`
- `src-tauri/src/lib.rs` — `invoke_handler` 의 `db::db_proc_params,` 근처에 `db::erd_schema::erd_db_schema_read` 와 `commands::erd::*` 30개,
  `hot_commands_stay_async` HOT 목록에 `("commands/erd.rs", "erd_projects_list")`, `("commands/erd.rs", "erd_project_get")`, `("commands/erd.rs", "erd_export_save")`,
  `("db/erd_schema.rs", "erd_db_schema_read")`

테스트(같은 파일 `#[cfg(test)]`, `cargo test --lib erd`):
- id 검증(`../x`, 빈 값, 65자 거절)
- 복제·새 버전: id 전부 새로, 관계 참조가 새 id 로 재매핑, 깨진 관계는 버려짐, source 미복사
- 가져오기: 임시 id 매핑, 매핑 안 되는 관계 버림
- 테이블/컬럼 삭제가 물린 관계를 지움 · 컬럼 생성 sortOrder 기본값
- Patch: 키 없음 = 유지, null = 비움(serde 왕복으로)
- 제품군 삭제 → 프로젝트 미분류, 같은 이름 생성 = 기존 반환, 이름 변경 중복 = Conflict
- 비교: 추가/삭제/수정 테이블·컬럼·관계 카운트와 순서(nexus 와 같은 결과)
- 병합: 위치·색·domain 유지, 새 테이블이 기존 아래에 놓임, 사라진 테이블·관계 삭제, 사용자 관계 유지, 요약 카운트
- 스키마 조립: 다중 컬럼 FK 묶기·순서, 기본 스키마 이름 규칙, PK 표시
- 저장: tmp 잔여 없음, 손상 파일 격리(`.corrupt`) 후 목록에서 빠짐

### 8.2 패키지 editor — 편집기

소유 파일:
- `src/components/erd/editor/` 전부 — `ErdEditor.tsx`(진입·상태·되돌리기·IPC 조율 = nexus `EditorRoot`), `EditorCanvas.tsx`, `TableNode.tsx`, `RelationEdge.tsx`,
  `cardinalityMarkers.tsx`, `EdgePopover.tsx`, `ColumnEditor.tsx`, `MemoNode.tsx`, `EditorLeftToolbar.tsx`, `EditorTopBar.tsx`, `SettingsModal.tsx`, `ExportModal.tsx`,
  `EditorContext.tsx`, `EditorToolContext.tsx`, `erd-editor.css`(nexus `editor.scss` 를 Tailwind + 이 CSS 로) — 파일이 2000줄을 넘으면 나눈다
- `src/lib/erd/colors.ts`, `presets.ts`, `ddl.ts`, `jsonExport.ts`(nexus 이식 — 문구는 카탈로그로)
- `src/i18n/text-erd-editor.ts` (키 추가만 — `topBar` 4개는 이미 있다)
- 공유로 쓰기만: `src/lib/erd/autoLayout.ts`(`computeLayout(tables, relations, display) → ErdTablePosition[]`), `tableWidth.ts`. 고칠 일이 생기면 importInfer(shell)도 쓰므로 시그니처는 유지.

**접점(shell 이 이것을 부른다 — 바꾸지 않는다):**
```ts
// src/components/erd/editor/ErdEditor.tsx — default export
export interface ErdEditorProps {
  projectId: string;
  /** "← ERD 목록" */
  onBack: () => void;
  /** 주어졌고 project.source 가 있을 때만 상단바에 "스키마 다시 읽기"를 보인다. 누르면 부른다 —
   *  shell 이 병합을 끝내면 key 를 바꿔 편집기를 다시 마운트한다(편집기는 다시 읽기를 직접 하지 않는다). */
  onResyncSchema?: () => void;
  /** 다시 읽기 진행 중 — 그 버튼 비활성·스피너 */
  resyncing?: boolean;
}
export default function ErdEditor(props: ErdEditorProps): React.JSX.Element;
```
- 편집기는 `erdProjectGet(projectId)` 로 한 번 읽고 nexus 처럼 낙관적 갱신 + 엔티티 커맨드. 위치는 드래그 종료 때만, 자동 정렬·자동 색상은 `erdTablesUpdate` 한 번.
- `ReactFlowProvider` 로 감싼다. `@xyflow/react/dist/style.css` 는 `erd-editor.css` 에서.
- 저장 상태 표시(`trackSave`)·실패는 상단바 "저장 실패" + 토스트(오류 메시지 포함).
- 전역 키(Ctrl+Z 등)는 **편집기가 보일 때만** 동작해야 한다 — 모아보기에서 ERD 탭이 뒤로 가 `invisible` 이어도 마운트는 남는다. 키 핸들러는
  편집기 루트가 화면에 있을 때(예: `rootRef.current?.offsetParent !== null` 또는 `checkVisibility()`)만 처리한다. 터미널 입력을 가로채면 안 된다.
- `window.confirm` 대신 `useUi.getState().askConfirm`, 알림은 `pushToast`.

### 8.3 패키지 shell — 목록·모달·스토어·진입점

소유 파일(새로):
- `src/components/erd/ErdWorkspace.tsx` — `export function ErdWorkspace()`: `useErd` route 로 `ErdProjectList` 화면 ↔ `lazy(() => import("./editor/ErdEditor"))`.
  편집기에 `onBack = openRoute({kind:"list"})`, source 있는 프로젝트면 `onResyncSchema = () => resyncFromDb(id)` + 끝나면 key 증가.
- `src/components/erd/ErdProjectList.tsx`, `ErdToolbar.tsx`, `ErdProjectFormModal.tsx`, `ErdProductLineManagerModal.tsx`, `ErdImportModal.tsx`, `ErdNewVersionModal.tsx`, `ErdCompareModal.tsx`
- `src/stores/erd.ts` — §2.4
- `src/lib/erd/importInfer.ts` — nexus 이식 + `erdImportFromDbSchema`(§6.2). 오류 문구는 `currentMessages().erd.*`
- `src/i18n/text-erd.ts` (키 추가만 — `entry` 7개는 이미 있다)

공유·남의 파일(작은 Edit 만):
- `src/components/AggregateTerminals.tsx` — "+" 메뉴 ERD 항목, ERD 칩, ERD 오버레이(`lazy(ErdWorkspace)`), `erdActive` 연동(§2.4). **원격 WIP 가 고친 파일**
- `src/components/db/DbSidebar.tsx` — `DatabaseNode` 의 DB 행에 `onContextMenu`(SQL 엔진만) → 기존 메뉴 패턴(`menu` 상태·`MenuItem`)으로 `ERD 보기`·`ERD 추가`.
  `DatabaseNode` 에 `connName` prop 추가(ConnNode 가 넘김). 테이블 우클릭 메뉴(테이블 삭제)는 건드리지 않는다
- `src/lib/floating.ts` — `DocTarget.erd?: ErdRoute`(옵셔널 — 주석의 이유 그대로), `openErdWindow(route: ErdRoute)`(§2.1 id 규칙, 크기 [1280, 860])
- `src/DocWindow.tsx` — `if (target?.erd) return <ErdWindow route={target.erd} />;` + `ErdWindow`(`DbWindow` 모양, 마운트 때 `useErd.setState({ host: "window", route })`)

e2e: 바꾸는 기존 동작이 없다(새 메뉴·새 탭). DB 사이드바 단언(`tests/e2e/suites` 에서 `data-aggregate-db`·DB 우클릭 grep)이 DB 행 우클릭을 "메뉴 없음"으로 가정하면 고친다(실행은 하지 않는다).

### 8.4 패키지 사이 의존과 순서

- 셋 다 `erd-types.ts`·`ipc.ts`(이미 있음)만 공통으로 본다. editor 는 store 를 모른다. shell 은 `ErdEditor` 의 기본 export·props 만 안다.
- shell 의 `ErdWorkspace` 는 editor 의 `ErdEditor.tsx` 가 생기기 전엔 tsc 가 그 import 를 빨갛게 본다 — 정상이다, 끝날 때 다시 돌린다.
- backend 가 끝나기 전에도 프런트 tsc 는 통과한다(IPC 는 런타임 계약). 실제 동작 확인은 backend 머지 뒤 dev 앱에서.

---

## 9. 검증

- `npx tsc --noEmit`(뼈대 시점 오류 0), Rust `cargo check` + `cargo test --lib erd`.
- e2e 는 사용자가 개발 중이라 돌리지 않는다. 실기(앱 화면)로만 확인되는 것 — 아래를 사용자 확인 목록으로 보고한다:
  ERD 탭·창 열림, DB 우클릭 메뉴(4엔진), 편집기 드래그·관계 라우팅·줌아웃 제목, PNG 내보내기·썸네일(**prod 모드**), 저장 대화상자(Windows·macOS·Linux).

---

## 10. 상태 (2026-11-27)

**구현됨 — main 작업 트리, 미커밋·미릴리스.** backend·editor·shell 세 패키지가 이 문서대로 들어갔고 통합 점검을 한 번 거쳤다.

- 정적 확인: TS 래퍼(`ipc.ts` `erd*` 31개)의 커맨드 이름·인자 키와 Rust 커맨드(snake_case 인자)·반환 구조체(camelCase serde, flatten)를 하나씩 대조 — 어긋남 없음.
  `lib.rs` `invoke_handler` 에 31개 전부 등록, HOT 목록 4개. 진입 동선(모아보기 "+" → ERD 탭 → 목록 → 편집기, DB 행 우클릭 → ERD 보기/추가 → 스키마 읽기 →
  가져오기 저장 → 편집기, 새 ERD·가져오기·새 버전 → 편집기, 비교·복제·삭제·새 창)이 코드로 이어져 있음.
- 통합 점검에서 고친 것: 설정 모달의 캔버스 크기 소수 입력(Rust `i64` 역직렬화 실패) → 반올림 · 썸네일 상한(위 §4) · DB 행 메뉴(2항목)가 화면 아래에서 잘리던 위치 보정.
- 검사: `npx tsc --noEmit` 0 · `cargo check` · `cargo test --lib erd`(18) + 구조 가드 3종 = 21 통과(F: 디스크가 가득 차 임시 target 을 C: 에 두고 돌렸다) · e2e 66 스캐너(`scanHangulFiles`·`scanDynamicCatalogAccess`)로 한글 UI 리터럴 0.
- nexus 와 같아서 그대로 둔 것: 관계선은 Delete 키로 안 지워진다(팝오버의 삭제) · 관계 도구로 그린 관계는 FROM = 부모(PK) 쪽이라 FK 표시가 부모 PK 에 붙고
  DDL 내보내기의 `FOREIGN KEY` 방향도 그 관계에선 뒤집혀 나온다(DB·DDL 가져오기로 만든 관계는 FROM = 자식이라 정상). 고치려면 관계 도구가 FROM/TO 를 바꿔 저장해야 한다 — 별도 요청 때.

**실측(2026-11-27, 격리 데이터 폴더로 띄운 디버그 앱 — CDP 로 실제 클릭·마우스·키보드):**
- 진입·목록: 모아보기 "+" 메뉴 → ERD 탭 → 목록 → 새 ERD → 편집기, 목록 카드와 카드 메뉴, 새 버전 만들기, 버전 비교 모달, 제품군 만들기, DDL 가져오기(미리보기 "테이블 3 · 관계 2" → 저장), 새 창으로 열기(ERD 창에 편집기가 그려진다).
- DB → ERD(DB 사이드바 우클릭 "ERD 보기 / ERD 추가", 같은 DB 는 재사용):
  - **SQLite** — 테이블 4·관계 3.
  - **PostgreSQL 17**(임시 클러스터) — 복합 PK·복합 FK(순서 유지)·`public` 밖 스키마(`audit.log`)·테이블/컬럼 주석(한글)·기본값·identity. 테이블 5·FK 4.
  - **SQL Server**(로컬 인스턴스, Windows 통합 인증, 읽기만) — DB 6개를 각각 0.2초대에 읽음. 테이블 30·FK 28 인 DB 가 `MS_Description` 주석까지 ERD 로 그려진다.
- 편집기 손 조작: 테이블 드래그 → 위치 저장, Ctrl+Z / Ctrl+Y(저장까지 되돌아감), 관계 도구(부모 → 자식 클릭으로 관계 + 자식에 FK 컬럼), Delete 키 → 확인 취소 시 테이블·관계 그대로, 내보내기 모달의 DDL 미리보기(`FOREIGN KEY` 방향 맞음).
- 스키마 다시 읽기: DB 에서 컬럼 추가·테이블 추가·테이블 삭제 뒤 병합 — 옮겨 둔 위치 유지, 새 테이블은 기존 아래, 요약 토스트(`테이블 +1 −1 ~1 · 관계 +1 −2`). **DB 에 없는 컬럼은 지워진다** — 관계 도구가 자식에 만든 FK 컬럼과 거기 물린 관계도 같이 사라진다(DB 기준으로 맞추는 동작. DB 에서 지워진 컬럼과 구별할 수 없다).
- 내보내기 저장(`erd_export_save`, Windows): 대화상자 취소 → null, .sql 저장(UTF-8 한글 그대로), .png 저장(base64 → 바이트).
- 실측에서 고친 것: 상단 "+ 테이블"이 위치 없이 만들어 두 번째부터 (0,0)에 정확히 겹치던 것(nexus 도 같았다) → 빈 대각선 자리로 비켜 놓는다 · `importInfer.ts` 주석 속 한글 예시 두 줄(e2e 66 이 잡았다).
- e2e `75-erd.mjs`: dev 모드 18 단언(저장 IPC 왕복·삭제 연쇄·새 버전·비교·경로 탈출 거절 · SQLite 스키마 읽기 → ERD 보기 동선 · 편집기 DOM · "+ 테이블" 겹침 · 썸네일 화면 캡처). prod 모드(`PROD_SUITES`)에서는 훅 없이 단축키·클릭으로 모아보기 → "+" → ERD → 새 ERD → 편집기 → 썸네일 캡처까지 간다.

**미실측(아직 안 봄):**
- DB → ERD 를 **MySQL/MariaDB** 에서(이 머신에 서버가 없다 — 카탈로그 쿼리는 행 조립 단위 테스트뿐).
- 편집기: 테이블·메모 크기 조절, 컬럼 행 드래그 재정렬, 관계선 라우팅의 모양, 설정 모달의 파일 올리기.
- 저장 대화상자의 macOS·Linux.

**남은 것:** 릴리스 전에 `node tests/e2e/shard.mjs prod` 를 한 번(§7.4).

---

## 계약 변경 기록

- (shell) `useErd.host` 기본값은 `"none"` — 모아보기(`AggregateTerminals`)가 마운트된 동안만 `"tab"`(effect 로 켜고 끈다), ERD 창은 `"window"`. 메인 창에서 모아보기를 닫고 워크스페이스 DB 탭에서 "ERD 보기"를 누르면 그릴 곳이 없어서다(그때는 ERD 창). 다른 패키지 영향 없음.
- (shell) `useErd.resyncFromDb` 반환을 `Promise<boolean>`(병합까지 끝났으면 true)으로 — 실패 때 편집기를 다시 마운트해 되돌리기 스택을 날리지 않게. 빈 스키마(테이블 0개)면 병합하지 않는다(전부 삭제 방지).
- (shell) `erdImportFromDbSchema` 는 `project.source` 만 채우고 `description` 은 채우지 않는다 — 연결 이름을 아는 `openFromDb` 가 `msg.erd.entry.sourceDescription(conn, db)` 로 넣는다.
