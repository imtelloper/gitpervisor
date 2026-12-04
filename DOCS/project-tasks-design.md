# 프로젝트(작업 관리) — 기능 설계서

> 상태: 설계 · 대상: gitpervisor 0.22.x (Tauri 2.11.2 + React + TS) · 세 OS 공통(OS 별 코드 없음)
> 참고: `프로젝트관리툴 설계서.docx`(ClickUp 레퍼런스, 2026-12-03) · ClickUp 스크린샷 7장(List·Board·Calendar·Gantt·Table·작업 상세·+View)
> 근거: 2026-12-03 코드 실측. 인용한 `파일:줄`은 직접 확인했다.
> 이름이 비슷한 `DOCS/project-management-design.md` 는 **다른 기능**이다(자동 작업 기록 · 미구현 · 칸반을 범위 밖으로 명시). 관계는 §8.2.

---

## 0. 요구사항

> "프로젝트 관리툴을 넣을것이다. 기존에 원격, SSH 우측에 "프로젝트" 이렇게 넣으면 될것 같다.
>  (설계서 · ClickUp 스크린샷) 참고해서 우리도 프로젝트 관리 할 수 있도록 설계해보자.
>  메모장 처럼 모달 방식으로 크게 열려서 그 위에서 작업하고 쉽게 닫고 하는 방식. 물론 float도 되어야한다."

| # | 요구 | 성공 판정 |
|---|---|---|
| R-1 | 타이틀바 SSH 버튼 오른쪽에 **[프로젝트]** | 버튼 한 번에 열리고, 다시 누르면 닫힌다 |
| R-2 | 메모장처럼 **크게 뜨는 모달** — 열고 닫기가 가볍다 | Esc · 바깥 클릭 · 버튼 재클릭으로 닫히고, 닫아도 잃는 입력이 없다 |
| R-3 | **float** = 별도 OS 창으로도 쓴다 | 같은 화면이 창으로 뜨고, 모달과 창이 서로의 변경을 바로 본다 |
| R-4 | ClickUp 식 관리 — 작업 하나를 목록 · 보드 · 캘린더 · 간트 · 표로 본다 | 한 뷰에서 고친 것이 다른 뷰에 그대로 보인다 |

---

## 1. 결론 — 6줄

1. **참고 설계서의 뼈대(데이터는 하나, 뷰는 설정)는 그대로 가져오고 서버 절반은 버린다.** Next.js · FastAPI · PostgreSQL · Redis · WebSocket 은 여러 사람이 한 서버를 볼 때 필요한 것이다. 이 앱은 한 대의 PC 안에서 끝나므로 Rust IPC + 로컬 파일 + 창 간 이벤트가 같은 일을 한다.
2. **저장은 프로젝트 하나 = JSON 파일 하나**(`<data_root>/pm/projects/<id>.json`). ERD 가 이미 쓰는 방식 그대로다(원자적 쓰기 + 프로세스 내 잠금). 새 크레이트 0개.
3. **모달과 별도 창은 같은 컴포넌트(`PmWorkspace`)를 그린다.** 별도 창은 기존 `doc-*` 창 인프라를 탄다 — Rust 창 코드 변경 0줄(리포트 · DB 창과 같은 방식).
4. **새 npm 의존성 0개로 시작한다.** 드래그는 기존 포인터 방식(`DragGhost`), 긴 목록은 DB 결과 표의 "보이는 행만 그리기", 설명 편집은 메모 편집기(`MemoEditor`), 날짜는 `<input type="date">`.
5. **저장소(사이드바 프로젝트)와는 연결하지 않는다.** 일정 · 문서 중심의 프로젝트 관리다. 대신 **MCP 도구로 에이전트가 작업을 읽고 쓴다** — 쓰기는 별도 토글 뒤(§8.1).
6. **6단계로 나눠 낸다.** 1단계(목록 뷰 + 작업 상세 + 모달 · 창)만으로 쓸 수 있고, 보드 → 캘린더 → 간트 → 표 · 모든 작업 → MCP 순으로 얹는다(§10).

---

## 2. 참고 설계서에서 가져오는 것 · 바꾸는 것

| 참고 설계서 | 여기서는 | 이유 |
|---|---|---|
| "데이터는 하나, 뷰는 설정" · ViewConfig → 쿼리 → 렌더러 | **그대로** (§6) | 설계의 핵심. 새 뷰 = 렌더러 하나 |
| 필드 레지스트리(셀 · 카드 · 상세가 같은 부품) | **그대로** (§6.3) | 뷰 5개에서 같은 배지를 다시 만들지 않는다 |
| "프로젝트 단위로 전부 받아 그룹 · 정렬은 클라이언트" | **그대로** | 로컬 파일이라 "전부 받기"가 곧 파일 읽기다 |
| Workspace > Space > Folder > List > Task | **프로젝트 > 작업 > 하위 작업** | 테넌트(Workspace)는 PC 한 대라 없다. Space · Folder 는 프로젝트가 수십 개가 되기 전엔 빈 계층이다 |
| 상태 세트를 Space 가 소유, List 가 상속 | 프로젝트가 소유, 새 프로젝트는 기본값 또는 다른 프로젝트에서 **복사** | 상속 해석 코드가 없어진다 |
| REST + WebSocket + 버전 충돌 판정 | Tauri 커맨드 + `pm://changed` 이벤트 | 쓰는 프로세스가 하나라 충돌 자체가 없다 |
| PostgreSQL · JSONB · fractional index | JSON 파일 · **배열 순서 = 수동 정렬 순서** | 파일을 통째로 쓰므로 "한 행만 갱신"할 이유가 없다 |
| 멤버 · 역할 · @멘션 · 권한 | 없음. 담당자는 **이름표**(§5) | 계정이 없다 |
| Tiptap(JSON 본문) | 마크다운 문자열 + `MemoEditor` | 이미 있는 편집기 · 이미지 붙여넣기 파이프라인 재사용 |
| TanStack Table/Virtual · dnd-kit | 기존 구현 재사용(§1-4) | 같은 일을 하는 코드가 이미 세 군데 있다 |
| S3 첨부 · presign | 후순위 — 설명에 이미지 붙여넣기로 대신 | 메모 이미지 저장 경로 재사용 |
| 커스텀 필드 · 시간 기록 · 자동화 · 대시보드 | 후순위(참고 설계서도 MVP 밖) | — |

---

## 3. 용어 — 이름 충돌부터 정리

이 앱에는 이미 "프로젝트"(사이드바의 등록 저장소, Rust `Project`)와 "Task"(`TaskCenter.tsx` 백그라운드 작업)가 있다.

| 개념 | UI 문구(한/영) | 코드 이름 |
|---|---|---|
| 이 기능 전체 · 타이틀바 버튼 | 프로젝트 / Projects | `Pm*`, `pm_*`, `pm://` (저장소 전체에서 미사용 접두어 — grep 0건 확인) |
| 작업 묶음(ClickUp 의 List) | 프로젝트 / Project | `PmProject` |
| 작업 · 하위 작업 | 작업 · 하위 작업 / Task · Subtask | `PmTask` (`parentId`) |
| 뷰 | 목록 · 보드 · 캘린더 · 간트 · 표 | `PmView`, `PmViewKind` |

사이드바의 프로젝트(등록 저장소)와 이 화면의 프로젝트는 **이름만 같고 서로 모른다**(§8.2). 문구가 같은 자리에 나란히 놓이는 곳은 없다 — 한쪽은 사이드바, 한쪽은 이 모달 안이다.

---

## 4. 화면

### 4.1 진입 — 버튼 · 모달 · 별도 창

- **버튼**: `TitleBar.tsx:86` 의 `<SshButton />` 바로 뒤에 `<PmButton />`. 모양은 SSH 버튼과 같다(아이콘 + "프로젝트"). 기한 지난 작업이 있으면 숫자 배지(메모장의 할 일 배지와 같은 자리). 모아보기 창 타이틀바에는 넣지 않는다(SSH 버튼과 같다).
- **모달**: 클릭 → 타이틀바 아래 · 창 가운데에 크게. 껍데기는 `GlobalMemoPopover` 와 같은 구조다(fixed + 백드롭 + `useDragSize` 로 크기 기억 + `useOccludesWebview(true)`). 다른 점 셋:
  - 기본 크기가 크다 — 1280×800, 창보다 크면 `100vw-24px` · 타이틀바 아래 전부.
  - 열림 상태를 버튼 로컬 state 가 아니라 `useUi` 에 둔다(`pmOpen`) — 단축키가 열 수 있어야 하고, 버튼의 배지와 모달이 같은 상태를 본다.
  - 백드롭이 살짝 어둡다. 닫기는 **누름과 뗌이 모두 백드롭일 때만** — 카드를 끌다 밖에서 놓았을 때 닫히면 안 된다.
- **닫기**: Esc · 백드롭 · 버튼 재클릭 · ✕. Esc 는 안쪽부터 닫는다(인라인 편집 취소 → 작업 상세 → 모달). 모든 변경은 그 자리에서 저장되므로 닫을 때 잃는 것은 없다. 설명 편집기의 디바운스 입력만 닫기 전에 flush 한다(메모장의 `flushRef` 와 같은 이유).
- **별도 창(float)**: 모달 헤더의 [새 창으로] 버튼, 또는 타이틀바 버튼 우클릭(리포트 버튼과 같은 관용구). `lib/floating.ts` 에 `openPmWindow()` 를 더한다 — `openReportWindow()`(같은 파일)처럼 고정 id `"pm"` 을 `open_doc_window` 에 넘기면 라벨 `doc-pm` 싱글턴이 되고, 다시 누르면 기존 창에 포커스만 간다. `DocWindow.tsx` 의 갈림길(`target?.report` · `target?.erd` …)에 `target?.pm` 한 줄. 창을 띄우면 모달은 닫는다.
- 모달과 창이 **동시에 떠 있어도 된다.** 둘 다 같은 파일의 뷰이고 변경은 이벤트로 서로에게 간다(§7.3).

### 4.2 레이아웃

```
┌ 타이틀바 ………………………………………… [메모장] [원격] [SSH] [프로젝트] ┐
│ ┌──────────────── 프로젝트 ─────────────────────────────────── ⧉ ✕ ┐
│ │ 모든 작업      │ NQVM 이관 ▾     목록  보드  캘린더  간트  표  ＋  │
│ │ ─────────────  │ 그룹:상태  하위작업  정렬  필터  완료  검색  [+ 작업]│
│ │ ● NQVM 이관  3 │ ▾ 진행 중 1                                       │
│ │ ● 사내 도구  5 │    NQ-1  NQVM-WEB 웹 이관 ↳1   12/11  ⚑  진행 중  │
│ │ ＋ 새 프로젝트 │ ▾ 할 일 2                                         │
│ │                │    NQ-2  NQVM-NVR 웹 이관      12/18  ⚑  할 일    │
│ └────────────────┴───────────────────────────────────────────────────┘
```

- **왼쪽**: 프로젝트 목록(열린 작업 수, 드래그로 순서) + "모든 작업"(5단계). 접을 수 있다.
- **위**: 프로젝트 이름 · 뷰 탭. 탭은 프로젝트에 저장된 `PmView` 들이고 [＋]로 추가한다.
- **툴바**: 모든 뷰가 같은 문법을 쓴다 — 그룹 · 하위 작업(숨김/중첩/독립 행) · 정렬 · 필터 · 완료 표시 · 검색 · [+ 작업]. 뷰에 따라 일부만 보인다(캘린더는 [오늘] · 월 이동, 간트는 [오늘] · 눈금).
- **작업 상세**: 본문 영역을 덮는 패널(오른쪽에서, 폭 최대 900px). 모달 위에 모달을 또 띄우지 않는다. 왼쪽 = 제목 · 속성 · 설명 · 하위 작업 · 체크리스트, 오른쪽 = 댓글 + 변경 이력(시간순으로 섞임). 폭이 좁으면 위아래로 쌓는다.

### 4.3 뷰 5종

| 뷰 | 보이는 것 | 손으로 하는 것 | 단계 |
|---|---|---|---|
| 목록 | 그룹 헤더 + 행, 하위 작업 펼치기, 열 선택 | 인라인 편집, 그룹 아래 빠른 추가, 행 드래그(순서 · 그룹 이동) | 1 |
| 보드 | 그룹 값 = 열(기본 상태), 카드에 기간 · 우선순위 · 하위 작업 수 | 카드 드래그 = 그룹 필드 값 변경 + 순서, 열 아래 추가, 상태 추가 | 2 |
| 캘린더 | 월 격자에 시작~마감 막대(상태 색), 옆에 일정 없음 · 기한 지남 | 막대 이동 · 양끝 조절, 빈 칸 클릭 = 생성, 옆 패널에서 끌어 일정 지정 | 3 |
| 표 | 그룹 없음 기본, 하위 작업도 독립 행, 행 번호 · 체크박스 | 방향키 · Enter · Tab 이동, 여러 행 일괄 변경, CSV 내보내기 | 5 |
| 간트 | 왼쪽 작업 트리 + 오른쪽 타임라인, 오늘 선, 주말 음영, 부모 요약 막대 | 막대 이동 · 길이 조절, 눈금(일/주/월), 의존성 화살표는 4단계 후반 | 4 |

**목록과 표는 렌더러 하나(`PmRowsView`)다.** 표는 "그룹 없음 + 하위 작업 독립 행 + 셀 단위 포커스"인 목록이다 — 따로 만들면 셀 편집기를 두 번 짓는다.
→ 5단계에서 바꿈: 목록이 그룹 헤더 · 드래그 · 중첩에 맞춰 커져서 **표는 별도 컴포넌트(`PmTableView`)이고 셀 부품(`pm-fields.tsx` · `pm-label-fields.tsx`)만 같이 쓴다** — 셀 편집기를 두 번 짓지 않는다는 취지는 그대로다.

---

## 5. 데이터 모델

`src/lib/pm-types.ts` ↔ `src-tauri/src/commands/pm_store.rs` 1:1(ERD 의 `erd-types.ts` ↔ `erd_store.rs` 와 같은 짝). 직렬화는 `camelCase`, 새 필드는 전부 `#[serde(default)]`.

```ts
interface PmProject {                 // <data_root>/pm/projects/<id>.json
  schema: 1;
  rev: number;                        // 저장할 때마다 +1 — 창 간 "누가 더 새것인가" 판정
  id: string;                         // 프런트가 만든 uuid(낙관적 갱신 — 할 일 · 메모와 같다)
  name: string;
  key: string;                        // 작업 번호 접두어("NQ" → NQ-12). MCP · 검색 · 대화에서 작업을 가리키는 이름
  color: string;
  nextSeq: number;
  statuses: PmStatus[];               // 배열 순서 = 보드 열 순서
  tags: PmLabel[];
  members: PmLabel[];                 // 담당자 후보 — 이름표일 뿐 계정이 아니다
  views: PmView[];                    // 배열 순서 = 탭 순서
  tasks: PmTask[];                    // 배열 순서 = 수동 정렬 순서(모든 그룹핑에 공통)
  createdAt: string;
}
interface PmStatus { id: string; name: string; color: string; kind: "todo" | "active" | "done" }
interface PmLabel  { id: string; name: string; color: string }
type PmPriority = "urgent" | "high" | "normal" | "low";

interface PmTask {
  id: string;
  seq: number;
  parentId: string | null;            // 하위 작업. 깊이 제한 없음(렌더러가 재귀로 편다)
  title: string;
  description: string;                // 마크다운
  statusId: string;
  priority: PmPriority | null;
  assigneeIds: string[];
  tagIds: string[];
  startDate: string | null;           // "YYYY-MM-DD" — 시각 없음, 시간대 무관
  dueDate: string | null;
  estimateMin: number | null;
  checklist: { id: string; text: string; done: boolean }[];
  comments: { id: string; body: string; actor: "user" | "agent"; createdAt: string; editedAt: string | null }[];
  dependsOn: string[];                // 4단계(간트 화살표)
  createdAt: string;
  updatedAt: string;
  closedAt: string | null;            // kind "done" 상태로 들어갈 때 찍고, 나오면 지운다
  deletedAt: string | null;           // 휴지통. 30일 지난 것은 다음 저장 때 버린다
}
```

- **상태 종류는 셋**(참고 설계서는 넷 — `closed` 는 `done` 과 구분해 쓸 곳이 없어 합쳤다). "완료 표시" 토글은 `kind === "done"` 을 숨긴다. 기본 상태 세트는 할 일 · 진행 중 · 완료이고 이름은 만들 때의 UI 언어로 넣는다.
- **수동 순서는 배열 순서 하나다.** 보드에서 카드를 옮기면 "이 작업을 저 작업 앞에"로 전체 배열에서의 자리만 바꾼다. 그룹핑이 달라져도 같은 순서가 그대로 보인다.
- **삭제는 휴지통**(`deletedAt`). 하위 작업은 같은 시각으로 함께 들어가고 함께 복원된다. 프로젝트 삭제는 파일을 `<data_root>/pm/trash/` 로 옮긴다 — 지우지 않는다.
- **변경 이력은 별도 파일**(`<id>.activity.jsonl`, 한 줄 = `{ at, taskId, actor, kind, field?, from?, to? }`, 덧붙이기만). 사용자가 쓴 것(댓글)은 본문 파일에, 기계가 적은 것(이력)은 로그에 둔다 — 이력이 쌓여도 본문 파일 크기가 안 변한다.
- **프로젝트 순서**만 `<data_root>/pm/index.json`(`{ projectOrder: string[] }`)에 둔다. 참고용이다 — 목록에 없는 파일은 뒤에 붙고, 없는 id 는 무시하므로 두 파일이 어긋나도 깨지지 않는다.

---

## 6. 뷰 엔진

### 6.1 PmView — 프로젝트 파일 안에 저장

```ts
type PmViewKind = "list" | "board" | "calendar" | "gantt" | "table";
type PmFieldKey = "title" | "status" | "priority" | "assignees" | "tags" | "startDate" | "dueDate"
                | "estimate" | "seq" | "createdAt" | "updatedAt";
interface PmView { id: string; name: string; kind: PmViewKind; config: PmViewConfig }
interface PmViewConfig {
  filter: { op: "and" | "or"; rules: PmFilterRule[] };   // 한 단계 — 중첩 조건은 요청이 오면
  sort: { field: PmFieldKey; dir: "asc" | "desc" }[];    // 비면 수동 순서
  groupBy: PmFieldKey | null;
  subtasks: "hidden" | "nested" | "flat";
  showDone: boolean;
  columns: { field: PmFieldKey; width: number | null }[];
  calendarMode: "month" | "week";
  ganttScale: "day" | "week" | "month";
}
```

뷰 종류마다 쓰는 키만 읽는다. 종류를 바꿔도 필터 · 정렬은 남는다. 뷰 설정은 바꾸는 즉시 저장한다 — 전부 메뉴 선택 · 토글이라 디바운스가 필요 없다(열 폭 끌기 같은 연속 입력이 생기면 그때 붙인다). 검색어와 고른 뷰는 저장하지 않는 창마다의 상태다.

2단계에서 정한 것:

- **그룹 기준**은 상태 · 우선순위 · 담당자 · 태그 · 없음. 담당자 · 태그로 묶으면 작업이 가진 값마다 한 번씩 나온다. 그룹 사이로 끌면 상태 · 우선순위는 값이 바뀌고, 담당자 · 태그는 떠난 그룹의 값이 빠지고 놓인 그룹의 값이 들어간다(`pmGroupChange`).
- **정렬이 켜져 있으면 끌어서 순서를 못 바꾼다**(그룹만 바뀐다). 수동 순서일 때만 놓은 자리가 저장된다.
- **필터 날짜 값**은 `YYYY-MM-DD` 또는 상대 토큰 `today` · `today±N` — "기한 지남"은 `dueDate before today` 한 줄이라 날이 바뀌어도 뜻이 유지된다. 엔진이 모르는 (필드, 비교) 조합은 없는 규칙으로 친다.
- **중첩 모드의 필터**: 자기가 맞거나 자손 중 하나가 맞으면 보인다(부모는 맥락으로 남는다).
- 뷰 탭 순서 바꾸기는 탭 우클릭 메뉴의 [왼쪽으로 이동] · [오른쪽으로 이동](`pm_reorder_views`)이다 — 이웃 탭과 자리를 바꾼다. 끌어서 옮기기는 없다.

### 6.2 파이프라인 — 전부 순수 함수(`src/lib/pm-view-engine.ts`)

```
PmProject.tasks ─▶ pmFilterTasks ─▶ pmSortTasks ─▶ pmGroupTasks ─┬▶ pmRowsLayout      (목록 · 표: 그룹 헤더 + 행을 한 줄 배열로)
                                                                 ├▶ pmBoardColumns
                                                                 ├▶ pmCalendarWeeks   (주 단위로 자르고 겹치지 않게 줄 배치)
                                                                 └▶ pmGanttRows       (부모 기간 = 자식 min/max)
```

- `pmRowsLayout` 이 헤더와 행을 **높이가 같은 한 줄 배열**로 펴 주므로 "보이는 행만 그리기"가 그대로 얹힌다(`DbWorkspace.tsx:365` 의 방식). 처음엔 통째로 그리고, 느려지는 게 재어지면 그 방식을 붙인다.
- 드래그 결과는 뷰마다 다르지 않다 — 전부 "작업 변경 묶음 + 놓을 자리"로 환원해 같은 커맨드(§7.1 `pm_move_tasks`)를 부른다.

### 6.3 필드 레지스트리(`src/components/pm/pm-fields.tsx`)

`PmFieldKey` 마다 `{ label, renderCell, renderEditor, compare, groupKey, filterOps }` 한 벌. 상태 배지 · 우선순위 깃발 · 날짜 · 태그가 목록 셀 · 보드 카드 · 표 셀 · 상세에서 같은 부품으로 그려진다. `Record<PmFieldKey, …>` 타입이라 필드를 더하고 빼먹으면 컴파일이 막는다.

---

## 7. IPC 계약

파일 둘: `commands/pm.rs`(커맨드 · 잠금 · 이벤트) + `commands/pm_store.rs`(구조체 · 경로 · 검증 · 변경 적용 순수 함수 · `#[cfg(test)]`). 전부 `#[tauri::command(async)]` + `Result<T, IpcError>`, TS 는 `src/lib/ipc.ts` 래퍼.

### 7.1 커맨드

| 커맨드 | 인자 → 결과 | TS 래퍼 |
|---|---|---|
| `pm_list_projects` | → `PmProjectSummary[]` (id · name · key · color · 열린 작업 수 · 기한 지난 수) | `call` |
| `pm_get_project` | `project_id` → `PmProject` | `call` |
| `pm_get_task_activity` | `project_id, task_id` → `PmActivity[]` | `call` |
| `pm_create_project` | `project_id, name, copy_from?` → `PmProject` | `callMutating` |
| `pm_update_project` | `project_id, patch: PmProjectChange[]` (이름 · 키 · 색 · 상태 세트 · 태그 · 담당자) → `PmProject` | `callMutating` |
| `pm_delete_project` · `pm_reorder_projects` | — | `callMutating` |
| `pm_create_task` | `project_id, draft` (id · title · parentId · statusId · 선택 `startDate` · `dueDate` — 날짜 형식과 시작 ≤ 마감을 넣기 전에 검증, 이력은 `created` 한 줄) → `PmProject` | `callMutating` |
| `pm_change_tasks` | `project_id, task_ids, changes: PmTaskChange[]` → `PmProject` | `callMutating` |
| `pm_move_tasks` | `project_id, task_ids, before_id?, changes` → `PmProject` | `callMutating` |
| `pm_delete_tasks` · `pm_restore_tasks` | `project_id, task_ids` → `PmProject` | `callMutating` |
| `pm_save_view` · `pm_delete_view` | `project_id, view` / `project_id, view_id` → `PmProject`. 이력은 남기지 않는다. 마지막 뷰는 못 지운다 | `callMutating` |
| `pm_reorder_views` | `project_id, view_ids` → `PmProject`. `view_ids` 는 지금 뷰 id 들의 순열이어야 한다(아니면 거절). 이력은 남기지 않는다 | `callMutating` |
| `pm_add_comment` · `pm_edit_comment` · `pm_delete_comment` | → `PmProject` | `callMutating` |

- **변경은 필드 단위 유니온으로 보낸다**: `PmTaskChange = { field: "status", value: string } | { field: "dueDate", value: string | null } | …`. 작업 통째로 보내면 다른 창의 낡은 사본이 방금 고친 필드를 덮는다. 유니온 한 갈래가 이력 한 줄에 그대로 대응하고, `null` 로 지우는 것과 "안 건드림"이 헷갈리지 않는다(Rust 는 `#[serde(tag = "field", content = "value")]` enum, TS 는 `never` 검사).
- 한 행 수정과 표의 일괄 수정이 같은 커맨드다(`task_ids` 길이만 다르다).
- 변경 커맨드는 **고친 뒤의 `PmProject` 전체**를 돌려준다 — 프런트는 낙관적으로 먼저 그리고, 응답으로 캐시를 통째로 갈아 끼운다. 다시 묻는 왕복이 없다.

### 7.2 쓰기 한 번의 순서

`PM_LOCK`(프로세스 내 `Mutex`, `commands/erd.rs:21` 의 `ERD_LOCK` 과 같은 역할) 안에서: 파일 읽기 → 검증 → 순수 함수로 변경 적용 → `rev + 1` → `state::save_bytes_at`(tmp + rename, `state.rs:234`) → 이력 덧붙이기 → `pm://changed` emit.

**검증은 Rust 에서 한다**(IPC 는 신뢰 경계이고, 나중에 MCP 도 같은 함수를 부른다): id 문자 집합(파일 경로에 들어간다 — 경로 탈출 차단), 제목 비어 있지 않음 · 길이 상한, `statusId` · `parentId` 가 실재하는지, 부모 사슬에 순환이 없는지, 날짜 형식, 설명 크기 상한. 에러 메시지에는 프로젝트 id · 작업 id 를 넣는다.

이력 덧붙이기가 실패하면 로그만 남기고 커맨드는 성공시킨다 — 본문은 이미 저장됐고, 이력 때문에 사용자의 수정을 실패로 돌리면 안 된다(이 예외는 그 줄 주석으로 남긴다).

### 7.3 창 간 동기화

`pm://changed` `{ projectId, rev, origin }` — `todos://changed`(`commands/todos.rs`)와 같은 방식이다. 받은 창은 자기가 낸 것이면 무시하고, 아니면 `["pm","project",id]` · `["pm","projects"]` 쿼리를 무효화한다. 신호일 뿐 진실은 다시 읽은 파일이다.

---

## 8. MCP · 다른 기능과의 경계

### 8.1 MCP 도구 — 에이전트가 작업을 읽고 쓴다 (6단계)

`mcp.rs` 에 도구를 더한다. 기존 `list_projects` 가 **등록 저장소**를 돌려주므로 이름을 `pm_` 로 가르고, 설명문에 "task-management projects, not repositories"를 적는다.

| 도구 | 하는 일 | 구분 |
|---|---|---|
| `pm_list_projects` | 프로젝트 목록(id · 이름 · 키 · 상태 세트(이름 · 종류) · 열린 작업 수 · 기한 지난 수) | 읽기 |
| `pm_list_tasks` | `project?` · `status?`(이름 · id · 종류) · `due_before?`(그날 포함) · `overdue?` · `query?`(제목 · 키) · `include_done?` · `limit?`(100, 최대 500)로 거른 작업 목록. 휴지통 제외, 잘리면 `truncated` · `total` | 읽기 |
| `pm_get_task` | `NQ-12`(또는 작업 id) 로 조회 — 목록 필드 + 설명 · 견적 · 체크리스트 · 하위 작업 · 댓글 · 의존 | 읽기 |
| `pm_create_task` | 작업 · 하위 작업(`parent`) 추가 — 상태 · 설명 · 우선순위 · 기간을 같은 저장에서 | **쓰기** |
| `pm_update_task` | 제목 · 설명 · 상태 · 우선순위 · 기간 · 견적 · 체크리스트(전체 교체) 변경. 우선순위 · 날짜 · 견적은 `null` 로 지운다 | **쓰기** |
| `pm_add_comment` | 댓글 추가 | **쓰기** |

`project` 인자는 id · 키 · 이름(대소문자 무시) 아무 것이나. 휴지통 작업은 모든 도구가 거절한다(목록에도 없다) —
`pm_add_comment` 는 `pm_store` 가 휴지통을 막지 않으므로 도구 쪽 작업 해석에서 막는다. 구현은 `mcp_pm_tools.rs`, 잠금 · 이벤트는 `commands::pm::pm_write_locked`.

- **쓰기 도구는 별도 토글 뒤에 둔다** — 설정 `mcpAllowWrites`(기본 꺼짐). MCP 설계서 §6 이 쓰기 도구의 조건으로 미리 정해 둔 것이고, 이번에 처음 만든다. 꺼져 있으면 쓰기 도구는 `tools/list` 에 나오지 않고 불러도 거절된다. 읽기 도구는 MCP 서버가 켜져 있으면 바로 쓴다. 토큰 · `Origin` · `Host` 문지기는 그대로다.
- **삭제 도구는 없다.** 프로젝트 · 작업 삭제와 휴지통 비우기는 화면에서만 한다.
- 쓰기 도구는 화면이 쓰는 것과 **같은 함수**(`pm_store` 의 검증 + 변경 적용, §7.2)를 탄다 — 검증이 한 곳이고, 저장 뒤 `pm://changed` 가 나가므로 열려 있는 모달 · 창에 바로 보인다.
- **누가 했는지 남긴다.** 이력 한 줄과 댓글에 `actor: "user" | "agent"` 를 적고, 화면에서 에이전트가 한 변경 · 댓글에 표시를 붙인다. 에이전트가 상태를 옮겼는데 내가 한 것처럼 보이면 안 된다.
- **얹는 자리는 이미 있다**(2026-12-03, 터미널 쓰기 도구가 먼저 들어오며 만들어졌다): `mcp.rs` 의 `tool_def(name, description, properties, required, read_only)` 로 정의를 만들어 `tool_defs()` 에 더하고 `call_tool` 에 분기를 넣는다. 쓰기 여부의 출처는 정의의 `readOnlyHint` 하나이고, `dispatch` 가 `Settings.mcp_allow_writes` 를 보고 목록에서 거르고 호출을 거절한다 — 토글 · 설정 화면(`McpSection.tsx`) · 문지기를 새로 만들지 않는다. 설정 화면 안내 문구(`text-settings.ts` 의 `allowWritesHint`)에 작업 관리 도구를 한 구절 보탠다. 본보기는 `mcp_terminal_tools.rs`.
- `pm_store` 는 지금 비공개 모듈이다 — `mcp.rs` 는 `commands::pm::pm_mutate`(`pub(crate)`)를 `PmActor::Agent`, origin `"mcp"` 로 부르고, 순수 함수가 직접 필요하면 그때 `pub(crate) mod` 로 넓힌다.

### 8.2 다른 기능과의 경계

- **저장소(사이드바 프로젝트)와는 연결하지 않는다.** 이 기능은 일정 · 문서 중심의 프로젝트 관리다 — 작업에 저장소 · 브랜치 · 커밋 필드가 없고, 사이드바에서 넘어오는 진입점도 없다.
- **메모장의 할 일**: 그대로 둔다. 날짜도 상태도 없는 가벼운 체크 목록이고 쓰임이 다르다.
- **자동 작업 기록**(`DOCS/project-management-design.md`, 미구현): 별개 기능이다. 이 설계는 그걸 전제하지 않는다.
- **이 기능은 타이머 · 워처 · 자식 프로세스를 새로 만들지 않는다.** 2026-08 OOM 사건의 불변식과 부딪히는 것이 없다.

---

## 9. 파일 배치

| 파일 | 내용 |
|---|---|
| `src-tauri/src/commands/pm_store.rs` | 구조체 · 경로 · id 검증 · `pm_apply_task_change` 등 순수 함수 · 단위 테스트 |
| `src-tauri/src/commands/pm.rs` | 커맨드 · `PM_LOCK` · 이벤트 |
| `src-tauri/src/mcp.rs` · `git/types.rs`(`Settings`) | MCP 도구 6개 · `mcpAllowWrites` 설정(6단계) |
| `src-tauri/src/i18n/text_pm.rs` | Rust 쪽 문구(에러 · 기본 상태 이름) |
| `src/lib/pm-types.ts` · `src/lib/pm-view-engine.ts` · `src/lib/pm-dates.ts` | 타입 · 뷰 파이프라인 · 날짜 계산(전부 순수) |
| `src/stores/pm.ts` | 창마다의 UI 상태(고른 프로젝트 · 뷰 · 열린 작업). 마지막 위치는 `gp:pm-last` |
| `src/queries/index.ts` | `usePmProjects` · `usePmProject` · 변경 훅(낙관적 갱신) |
| `src/components/pm/` | `PmModal` · `PmWorkspace` · `PmSidebar` · `PmToolbar` · `PmRowsView` · `PmBoardView` · `PmCalendarView` · `PmGanttView` · `PmTaskDetail` · `pm-fields.tsx` |
| `src/i18n/text-pm.ts` | UI 문구(한 · 영) |
| `tests/unit/pm-*.test.ts` | 뷰 엔진 · 날짜 계산 단위 테스트 — `node --test`(§12-5). `package.json` 에 `test:unit` 스크립트 한 줄 |
| 손대는 기존 파일 | `TitleBar.tsx`(버튼) · `stores/ui.ts`(`pmOpen`) · `lib/floating.ts`(`openPmWindow`, `DocTarget.pm`) · `DocWindow.tsx`(갈림길) · `lib/ipc.ts` · `lib.rs`(커맨드 등록) · `DOCS/i18n-glossary.md` |

---

## 10. 단계 계획

각 단계는 그대로 내보낼 수 있다. 버튼은 1단계부터 보인다.

| 단계 | 내용 | 검증 |
|---|---|---|
| **1. 뼈대** | 저장 · 커맨드 · 이벤트 / 버튼 · 모달 · 별도 창 / 사이드바(프로젝트 CRUD · 순서) / 목록 뷰(상태 그룹 · 인라인 편집 · 빠른 추가 · 하위 작업) / 작업 상세(속성 · 설명 · 체크리스트 · 댓글 · 이력) / 휴지통 | `cargo test --lib pm_store` · `tsc` · e2e 새 스위트 76 |
| **2. 보드 + 툴바** | 보드 뷰(카드 · 열 드래그, 상태 추가) / 그룹 · 정렬 · 필터 · 검색 · 완료 표시 / 뷰 탭 추가 · 이름 · 삭제 / 태그 · 담당자 | e2e 76 에 보드 이동 → 디스크 확인 |
| **3. 캘린더** | 월 · 주, 막대 이동 · 양끝 조절, 일정 없음 · 기한 지남 패널, 빈 칸 클릭 생성 / 타이틀바 배지(기한 지남) | 주 자르기 · 줄 배치 단위 테스트 · e2e 로 막대 끌기 → 날짜 변경 |
| **4. 간트** | 트리 + 타임라인 · 막대 이동 · 길이 조절 · 눈금 · 오늘 선 · 주말 음영 · 요약 막대 → 그 다음 의존성 화살표 | 요약 기간 단위 테스트 · e2e 로 막대 끌기 → 날짜 변경 |
| **5. 표 + 모든 작업** | 표(셀 이동 · 일괄 변경 · CSV) / "모든 작업"(프로젝트를 가로지르는 뷰) | e2e |
| **6. MCP** | 읽기 도구 3개 → 쓰기 도구 3개 + `mcpAllowWrites` 토글 + 이력 · 댓글의 에이전트 표시 | `mcp.rs` 의 `#[cfg(test)]` 에 단언 — 토글이 꺼져 있으면 쓰기 도구가 목록에 없고 호출이 거절되는지, 켜면 파일이 바뀌는지 |

- 캘린더 · 간트가 이 기능의 중심이라 표보다 앞에 뒀다. 보드를 그 앞에 둔 것은 2단계의 툴바(필터 · 정렬 · 그룹)를 캘린더 · 간트가 그대로 쓰기 때문이다.
- 1단계가 가장 크다(저장 계층 + 셸 + 상세). 구현은 저장 계층 → 셸 → 목록 → 상세 네 조각으로 나눠 조각마다 커밋한다.
- **e2e 76 의 뼈대 단언**: 프로젝트 생성 → 작업 추가 → 디스크의 `pm/projects/<id>.json` 을 직접 읽어 확인 → 앱 재시작 후에도 보임 → 별도 창에서 고친 것이 모달에 보임. 훅이 아니라 DOM 과 디스크로 잰다.
- 파일을 쓰고 옮기는 경로(저장 · 휴지통 · 프로젝트 삭제)는 변경 크기와 무관하게 Rust 테스트를 붙인다 — 쓰다 실패해도 기존 파일이 남는지, 삭제가 실제로는 이동인지.

---

## 11. 한계와 위험

| 항목 | 내용 | 넘으면 |
|---|---|---|
| 파일 통째 쓰기 | 변경마다 프로젝트 파일 전체를 다시 쓴다. 작업 2,000개(약 1MB)까지는 문제없을 크기 — **재지는 않았다**, 1단계에서 2,000개 픽스처로 저장 시간을 잰다 | 프로젝트당 SQLite 로(`sqlx` 의 `sqlite` 피처는 이미 `Cargo.toml` 에 있다). IPC 계약은 그대로 둘 수 있다 |
| 이력 파일 전체 훑기 | 작업 이력을 볼 때 `.activity.jsonl` 을 처음부터 읽는다 | 10MB 를 넘으면 연도별로 가른다 |
| 설치본 + dev 동시 실행 | identifier 가 달라 데이터 폴더가 따로다 — 서로 안 보이고 서로 안 덮는다(의도된 격리) | — |
| 에이전트의 잘못된 쓰기 | MCP 쓰기를 켜면 에이전트가 작업을 엉뚱하게 고칠 수 있다 | 삭제 도구가 없고, 모든 변경이 이력에 `agent` 로 남아 되짚을 수 있다. 토글은 기본 꺼짐 |
| 드래그 접근성 | 포인터 드래그는 키보드로 못 한다 | 모든 드래그에 같은 일을 하는 메뉴 · 필드 편집 경로를 둔다(상태 변경 · 날짜 입력) |
| 모달 위 네이티브 웹뷰 | 브라우저 탭이 React 위에 그려진다 | `useOccludesWebview(true)`(메모장과 같다) |

---

## 12. 결정 기록 (2026-12-03 사용자 확정)

| # | 결정 | 확정 |
|---|---|---|
| 1 | 개인용(이 PC 안) vs 팀 공유 | **개인용** |
| 2 | 저장소와의 관계 | **연결하지 않는다.** 저장소와 무관한 일정 · 문서 중심 프로젝트 관리다(간트 · 캘린더가 중심). 처음 안의 저장소 연결 · 에이전트 세션 시작 · 커밋 연결은 뺐다 |
| 3 | 스페이스 · 폴더 계층 | 없음 — 프로젝트를 평면으로 |
| 4 | 담당자 | 이름표 수준으로 넣는다 |
| 5 | 순수 TS 단위 테스트 | `node --test` 도입(의존성 0개) |
| 6 | MCP | **넣는다 — 읽기 · 쓰기 모두.** 쓰기는 `mcpAllowWrites` 토글 뒤(§8.1) |
