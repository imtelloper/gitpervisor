# 에이전트 워크트리 · 오케스트레이션 설계

Orca(stablyai/orca)의 "Orca CLI + 스킬"에서 가져올 것만 추린 설계. 2026-12-03.

한 줄 요약: **에이전트가 Gitpervisor 를 조작해 다른 워크트리에 다른 에이전트를 띄우고, 일을 시키고,
끝나기를 기다렸다가 결과를 읽는다.** 사람도 같은 일을 버튼 하나로 한다.

세 단계로 나눈다. 각 단계는 혼자서도 쓸모가 있다.

| 단계 | 내용 | 크기 |
|---|---|---|
| **W** | git 워크트리 만들기 · 묶어 보기 · 지우기 | 보통 |
| **M** | MCP 쓰기 도구 — 터미널 열기 · 입력 · 기다리기 · 워크트리 만들기 | 보통 |
| **F** | 같은 지시를 여러 에이전트에게 맡기고 비교 | 작음(W·M 위에 얹는다) |

## 1. 목표와 비목표

**목표**
- 프로젝트 우클릭 → "새 워크트리"로 워크트리 + 브랜치 + 에이전트 세션이 한 번에 뜬다.
- 워크트리는 사이드바에서 부모 레포 아래에 묶여 보인다.
- 에이전트(Claude Code · Codex 등 MCP 클라이언트)가 같은 일을 도구로 한다.
- 세 OS 같은 코드. git 과 기존 PTY 경로만 쓴다.

**비목표** — Orca 에 있지만 가져오지 않는다.
- **작업 수신함**(run · task · worker_done · heartbeat · ask · gate). Orca 도 실험 기능이고 크다.
  부모는 "기다리기 → 화면 읽기 → 다시 입력"으로 같은 일을 한다(§4.4). 부족함이 실측되면 그때 넣는다.
- **별도 CLI 실행 파일**(`orca …`). MCP 가 이미 있다 — 기존 설계(`mcp-server-design.md` §7)대로 브리지를 만들지 않는다.
- **에이전트용 스킬 파일 설치.** 사용법은 MCP `instructions` 에 적는다(§4.6) — 클라이언트가 접속하면 자동으로 읽는다.
- 브라우저 · 에뮬레이터 조작 도구, 모바일 동반 앱, 예약 실행.
- 워크트리 **지우기**를 에이전트에게 여는 것(§4.2).

## 2. 지금 있는 것 · 없는 것

| | 상태 |
|---|---|
| MCP 서버(읽기 7개) | 있음 — `mcp.rs`. `list_terminals` · `read_terminal` 포함 |
| 새 터미널을 에이전트 세션으로 열기 | 있음 — `lib/agent-launch.ts` 의 `openTerminalWith(projectId, agent)` |
| 터미널 id 를 밖에서 정해 열기 | 있음 — `openTerminal(projectId, { paneId })` |
| 에이전트가 일하는 중인지 판정 | 프런트에만 있음 — `stores/agentActivity.ts` 의 화면 정규식 |
| 터미널 출력 사본 | 있음 — 세션마다 256KB 꼬리 링 + `vt100` 재생 |
| `.git` 파일(`gitdir:`) 해석 | 있음 — `commands/status.rs` 의 `resolve_git_dir` |
| `git worktree add/remove` | **없음** |
| 워크트리 ↔ 부모 레포 관계 | **없음** — 워크트리를 프로젝트로 추가하면 남남으로 보인다 |
| MCP 쓰기 도구 | **없음** — 기존 설계 §6 의 "2차 후보" |

## 3. W — git 워크트리

### 3.1 모델: 워크트리 = 프로젝트, 관계는 저장하지 않고 계산한다

워크트리를 **평범한 `Project` 로 등록**한다. 상태 · diff · 터미널 · 워처 · 변경 패널이 전부 `projectId` 에
묶여 있어 그대로 동작한다. 별도 엔터티로 두면 그 전부를 고쳐야 한다.

부모 관계는 `projects.json` 에 **저장하지 않는다.** 워크트리의 `.git` 은 한 줄짜리 파일이다:

```
gitdir: F:/gitpervisor/.git/worktrees/auth-pr-1
```

`…/.git/worktrees/<이름>` 꼴이면 그 앞(`F:/gitpervisor`)이 부모 작업 폴더다. 등록된 프로젝트 중 경로가 같은
것이 부모다. git 프로세스를 띄우지 않는다(`resolve_git_dir` 와 같은 이유 — 레포마다 프로세스 하나는 비싸다).

- 저장하지 않으므로 어긋날 수 없다. 사용자가 터미널에서 직접 만든 워크트리도 프로젝트로 추가하면 자동으로 묶인다.
  CLI 로 지워 버린 워크트리는 기존 "경로 없음" 표시를 그대로 탄다.
- 부모가 등록돼 있지 않으면 관계 없음 = 지금처럼 독립 프로젝트로 보인다.
- 서브모듈(`gitdir: ../.git/modules/x`)은 `worktrees` 꼴이 아니라 걸리지 않는다.

**새 IPC(조회)**: `worktree_parents() -> BTreeMap<String, String>` (자식 projectId → 부모 projectId).
순수 함수 `worktree_parent_dir(dot_git_text, repo) -> Option<PathBuf>` 로 떼어 `#[cfg(test)]` 로 잰다.
`projects://changed` 때 다시 부른다.

### 3.2 만들기

**IPC(변경, `callMutating`)**: `worktree_create(project_id, name, base) -> Project`

1. `name` 검증 — 폴더 이름이자 브랜치 이름이다. 빈 값 · 경로 구분자 · `..` · 앞뒤 공백/점 거절(`create_project_folder`
   와 같은 검사) + `git check-ref-format --branch <name>` 통과.
2. 경로 = `<부모 폴더의 부모>/<레포 이름>.worktrees/<name>`. 예: `F:\gitpervisor` → `F:\gitpervisor.worktrees\auth-pr-1`.
   - **레포 안(`.worktrees/`)에 두지 않는다** — 부모의 워처 · 검색 · 파일 트리 · 임베디드 저장소 탐지가 워크트리를
     통째로 다시 훑는다.
   - 이미 있으면 거절(덮어쓰지 않는다).
3. `git worktree add -b <name> <경로> <base>`. `base` 생략 = 부모의 HEAD. 브랜치가 이미 있으면 git 오류를 그대로 보인다.
4. `add_project` 와 같은 경로로 등록(중복 검사 · 워처 등록 재사용) → `projects://changed`.

**넣지 않는 것**: 준비 명령(`npm ci` 등) 자동 실행. 새 워크트리에는 `node_modules` · gitignore 된 리소스가 없다.
에이전트가 스스로 설치하거나 사용자가 한다. 프로젝트별 "워크트리 준비 명령" 설정은 실제로 불편이 확인되면 넣는다.

### 3.3 지우기 — 파일을 지우는 경로

**IPC(변경)**: `worktree_remove(project_id, force) -> ()`. 부모가 아니라 **워크트리 프로젝트**에만 동작한다
(`worktree_parents` 에 없으면 거절 — 부모 레포를 지우는 사고를 구조로 막는다).

1. 그 프로젝트의 터미널 · LSP 를 먼저 닫는다. PTY 셸의 CWD 가 폴더를 붙잡으면 Windows 에서 삭제가 EPERM 으로
   굳는다(e2e 픽스처에서 겪은 그 누수 — `remove_project` 는 지금 터미널을 거두지 않는다).
2. `git worktree remove <경로>`. 수정 · 미추적 파일이 있으면 **git 이 거절한다** — 그 오류를 그대로 보이고,
   확인 창에서 사용자가 "변경을 버리고 지우기"를 고른 때만 `--force` 를 붙인다.
3. 성공하면 `remove_project`.
4. 브랜치는 **지우지 않는다.** 병합 안 된 작업이 브랜치에만 남아 있을 수 있다.

MCP 로 열지 않는다. UI 에서 사람만 한다.

### 3.4 UI

- **프로젝트 우클릭 메뉴** "새 워크트리…" → 작은 대화상자: 이름 · 기준(기본 현재 브랜치) · 시작 에이전트
  (없음/Claude/Codex/OpenCode — 기본은 설정 "새 터미널 시작"). 확인 → `worktree_create` → 그 프로젝트 선택 →
  `openTerminalWith(newProjectId, agent)`.
- **사이드바**: 워크트리는 부모 바로 아래 들여쓰기로, 이름 자리에 브랜치를 보인다. 수동 순서 · 변경 우선 정렬 ·
  태그 묶음에서 **부모를 따라다닌다**(자식은 자기 순서 · 태그를 갖지 않는다).
- 워크트리 우클릭 메뉴에 "워크트리 지우기". 일반 "프로젝트 제거"(목록에서만 빼기)는 그대로 둔다.

### 3.5 같이 고칠 것

- **백그라운드 fetch**: 워크트리는 부모와 remote · refs 를 공유한다. `fetch_scheduler` 가 둘 다 fetch 하면
  같은 ref 를 동시에 잠가 실패한다 → 자식은 건너뛰고, 부모 fetch 결과(ahead/behind 갱신 신호)를 자식에도 보낸다.
- 부모에서 워크트리가 쥔 브랜치로 체크아웃하면 git 이 거절한다 — 기존 오류 표시 그대로 둔다.

## 4. M — MCP 쓰기 도구

### 4.1 토글

설정 `mcpAllowWrites`(기본 꺼짐, `mcpEnabled` 와 별개). 꺼져 있으면 쓰기 도구는 `tools/list` 에 **아예 없고**
이름으로 불러도 거절한다. `wait_terminals` 만은 읽기 도구라 토글과 무관하게 늘 있다(사용자가 띄운 빌드를 기다리는 데도 쓴다). 설정 화면 문구는 위험을 그대로 적는다: "에이전트가 이 PC 에서 터미널을 열고 명령을 입력할 수 있습니다."

### 4.2 도구

| 도구 | 인자 | 하는 일 |
|---|---|---|
| `create_worktree` | `project`, `name`, `base?`, `agent?` | §3.2 + (agent 있으면) 그 워크트리에 터미널을 연다. 새 프로젝트 id · 경로 · term id 반환 |
| `open_terminal` | `project`, `agent?`(claude/codex/opencode) | 그 프로젝트에 새 터미널 탭. term id 반환 |
| `send_terminal` | `term_id`, `text`, `submit?`(기본 true) | 글자를 입력하고 Enter. **MCP 가 연 터미널에만** |
| `wait_terminals` | `term_ids[]`, `timeout_s?`(60, 최대 300) | 하나라도 한가해지거나 끝나면 반환. 그 터미널의 상태 + 화면 끝 30줄 |
| `close_terminal` | `term_id` | **MCP 가 연 터미널만** 닫는다 |

`remove_worktree` · `add_memo` · `stage`/`commit` 은 넣지 않는다 — 앞의 것은 삭제 경로라서, 뒤의 둘은 에이전트가
이미 git 을 직접 쓰므로.

### 4.3 터미널은 프런트가 연다

PTY 를 Rust 에서 바로 만들면 화면에 탭이 없는 유령 세션이 된다. 그래서:

1. MCP 핸들러가 term id(uuid)를 **먼저 만들어** 메인 창에 `mcp://open-terminal { projectId, paneId, agent }` 를 보낸다.
2. 메인 창이 `openTerminal(projectId, { paneId })` + 에이전트 초기 입력(`runWithAgent`)으로 연다 — 사람이 메뉴로
   여는 것과 같은 경로다. 모아보기 별도 창은 이 이벤트를 듣지 않는다.
3. 핸들러는 `state.terminals` 에 그 id 가 나타날 때까지 기다린다(최대 10초). 안 나타나면 오류
   (창이 없음 · OpenCode 준비 취소 등). **응답용 IPC 커맨드를 새로 만들지 않는다.**

화면을 뺏지 않는다 — 선택 프로젝트를 바꾸지 않고 토스트만 띄운다("에이전트가 <프로젝트>에 터미널을 열었습니다").

닫기도 같은 모양이다: `mcp://close-terminal { paneId }` → 프런트가 `closePane`. PTY 정리는 기존 `term_close` 가 한다.

### 4.4 입력 — `send_terminal`

- 글자와 Enter 를 **따로** 쓴다(글자 → 150ms → `\r`). 한 덩어리로 보내면 Codex TUI 가 붙여넣기로 취급해 제출하지 않는다.
- 여러 줄이면 bracketed paste(`ESC[200~ … ESC[201~`)로 감싼다. 그 터미널이 지금 그 모드를 켰는지는 꼬리 링을
  `vt100` 으로 재생해 본다(`Screen::bracketed_paste()`). 꺼져 있는데 여러 줄이면 **거절**한다 — 줄마다 따로 실행된다.
- 64KB 상한. 제어 문자는 `\n` · `\t` 만 받는다(이스케이프 시퀀스로 붙여넣기 틀을 깨는 것을 막는다).
- 이름 붙은 키 `keys`(2026-12-04 추가): `up` · `down` · `left` · `right` · `enter` · `escape` · `tab` · `backspace` 고정 목록만, 한 번에
  32개까지. 글자 → 키 하나씩 → Enter 순으로 각각 150ms 간격을 두고 쓴다(ESC 가 뒤 바이트와 묶이면 다른 키로 읽힌다). 임의
  시퀀스는 이름으로도 못 들어오므로 붙여넣기 틀 닫기는 여전히 막힌다. 이유: Claude 의 폴더 신뢰 질문이 기본 "No, exit" 이고
  숫자 키를 안 받아 MCP 만으로는 넘길 수 없었다(§7). `text` 는 이제 생략 가능(기본 빈 문자열).

### 4.5 기다리기 — `wait_terminals`

부모 하나가 워커 여럿을 **연결 하나로** 기다린다(동시 연결 상한이 8이라 워커마다 연결을 물면 금방 찬다).

한가함 판정(터미널마다, 1초 간격):

- 화면 아래쪽에 "일하는 중" 표시가 **있다가 사라졌으면** 한가함.
- 표시를 본 적이 없으면(셸 명령 · 막 뜬 TUI) 화면 글자가 3초간 그대로일 때 한가함.
- 셸이 끝났으면 `exited`.

"일하는 중" 표시는 프런트가 이미 쓰는 것과 **같은 문구**다(`esc to interrupt`, `↓ 12.3k tokens`, `esc interrupt`).
Rust 에 순수 함수 `agent_screen_is_working(text) -> bool` 로 옮기고, 단위 테스트가 `src/stores/agentActivity.ts` 의
정규식 리터럴을 읽어 같은 예문에 같은 답을 내는지 잰다(두 곳이 따로 놀지 않게).

반환에 화면 끝 30줄을 싣는다. **권한 질문 · 폴더 신뢰 질문에서 멈춘 것도 "한가함"으로 나온다** — 부모가 그 화면을
읽고 `send_terminal` 로 답하거나 사용자에게 알린다. 이것이 Orca 의 `ask` · `worker_done` 메시지를 대신한다.

시간이 다 되면 오류가 아니라 `timeout` 상태로 돌려준다 — 모델이 다시 부른다.

### 4.6 사용법은 `instructions` 에

쓰기가 켜져 있으면 `initialize` 응답의 `instructions` 뒤에 붙인다(영어, 5줄 안팎):

> To delegate work: `create_worktree` (or `open_terminal`) with an agent → `wait_terminals` until idle →
> `send_terminal` the task → `wait_terminals` → `read_terminal` for the result. A terminal that is idle may be
> showing a permission or trust question — read it before sending anything. Close terminals you opened when done.

### 4.7 보안

호출하는 에이전트는 이미 사용자 권한으로 셸을 쓴다 — 터미널을 여는 것 자체는 권한을 넓히지 않는다.
넓어지는 곳은 셋이고, 각각 막는다.

1. **사용자가 직접 연 세션에 글자를 넣는 것.** 그 세션은 권한 확인을 끈 채일 수 있다 — 한 에이전트가 읽은 악성 문서가
   다른 세션을 통해 명령을 실행시키는 통로가 된다. → `send_terminal` · `close_terminal` 은 **MCP 가 연 터미널에만**
   동작한다. 장부는 메모리의 `HashSet<termId>` 이고 앱을 다시 켜면 비워진다(복원된 터미널에는 더 못 쓴다 — 의도한 제한).
2. **SSH 탭.** 원격 호스트는 에이전트가 원래 닿지 못하던 곳이다. → MCP 는 SSH 터미널을 열지 못한다
   (`open_terminal` 에 SSH 인자가 없다). 1번 때문에 기존 SSH 탭에도 쓰지 못한다.
3. **끝없이 불어나는 워커.** 워커가 또 워커를 연다. 호출자를 구분할 수 없어(HTTP) 깊이는 못 세므로 **총량**으로 막는다:
   MCP 가 연 살아 있는 터미널 6개까지(상수). 에이전트 하나가 수백 MB 다(2026-08 OOM 사건).

그리고 흔적: 쓰기 도구 호출은 전부 로그에 남긴다(`[mcp] send_terminal <id> <글자 수>자` — 내용은 남기지 않는다).
MCP 가 연 탭은 제목 앞에 표시를 붙여 사람이 연 것과 구분한다.

기존 방어(토큰 · Origin 403 · Host 검사 · 루프백)는 그대로다.

## 5. F — 여러 에이전트에게 맡기고 비교

W · M 이 있으면 대부분 이미 된다. 더하는 것은 둘뿐이다.

- "새 워크트리" 대화상자에서 에이전트를 **여러 개** 고르면 워크트리가 그만큼 생긴다(`<name>-claude`, `<name>-codex`).
  지시문 칸에 쓴 글은 각 세션이 한가해지면 입력된다 — §4.4 · §4.5 의 Rust 함수를 그대로 쓴다.
- 사이드바 워크트리 행에 **기준 브랜치 대비 변경량**(`+120 −14 · 파일 6`)을 보인다. 눌러서 보는 화면은 기존
  변경 패널 · git log 창이다. 고른 쪽을 합치는 것은 기존 git 기능으로 사람이 한다.

나란히 놓는 전용 비교 화면은 만들지 않는다 — 써 보고 필요하면.

## 6. 계약이 바뀌는 곳

| 곳 | 변경 |
|---|---|
| `Settings`(Rust) ↔ TS 타입 | `mcp_allow_writes: bool` / `mcpAllowWrites` — 같은 커밋 |
| IPC 커맨드 | `worktree_parents`(조회, `call`) · `worktree_create` · `worktree_remove`(변경, `callMutating`) |
| 이벤트 | `mcp://open-terminal` · `mcp://close-terminal`(Rust → 메인 창) |
| MCP `tools/list` | 쓰기 5개 추가(토글이 켜졌을 때만). 기존 7개는 그대로 |
| i18n | `text-git`(워크트리 메뉴 · 대화상자) · 설정 문구, Rust `text_git_net`(오류) |

## 7. 검증

**Rust 단위**
- `worktree_parent_dir`: 워크트리 꼴 · 서브모듈 꼴 · 상대 경로 · 빈 값 · `.git` 이 폴더.
- 이름 검증: 구분자 · `..` · 공백 · git 이 거절하는 ref 이름.
- `agent_screen_is_working` + TS 정규식과 같은 답(§4.5).
- 붙여넣기 틀: 여러 줄 + 모드 꺼짐 → 거절, 제어 문자 거절.
- MCP 문지기: 토글 꺼짐 → `tools/list` 에 쓰기 도구 없음 · 호출 거절 / 장부에 없는 term id → 거절 / 상한 초과 → 거절.

**e2e 스위트 1개(새 번호)** — 디스크와 DOM 으로 잰다.
- 워크트리 만들기 → 폴더와 `.git` 파일이 생김 → 사이드바에서 부모 아래에 보임.
- 파일을 고친 채 지우기 → 거절되고 폴더가 남음 → "변경을 버리고" → 폴더가 없어지고 **브랜치는 남음**.
- 부모 프로젝트에 "워크트리 지우기"가 없음.

**실동작(dev 앱)**
- `claude mcp add` 로 붙여 실제로 시킨다: 워크트리 둘을 만들고 각각에 작은 일을 맡긴 뒤 결과를 읽어 오기.
- Codex 도 같은 서버에 붙는지(HTTP MCP 등록 명령은 Codex 쪽 문법 확인 필요).

**실측해야 아는 것**
- 새 워크트리 폴더에서 Claude · Codex 가 **폴더 신뢰 질문**을 다시 띄우는지. 띄우면 §5 의 지시문 자동 입력은 그 화면에서
  멈추고 사용자에게 알려야 한다.
- 상태줄을 주기 갱신하는 Claude 세션에서 "3초간 그대로" 판정이 흔들리는지(표시가 사라진 경우는 영향 없음).
- macOS · Linux — 같은 코드지만 실기 확인 필요.

**2026-12-04 결과(Windows, 격리 데이터 폴더의 디버그 앱)** — W · M 구현.
- 단위: 워크트리 6개 · MCP/터미널 62개 통과. e2e 77 은 33/0, 터미널 공용 경로 회귀로 06 · 13 도 68/0.
- MCP 왕복(실제 HTTP): `create_worktree` → `open_terminal` → `wait_terminals`(idle) → `send_terminal` → 화면에서 결과 읽기 →
  `close_terminal` 12항목 통과. 제어 문자 · 장부 밖 id 거절 확인. 여러 줄 입력은 pwsh 프롬프트에서 거절(붙여넣기 모드를 안 켠다),
  bash 에서는 두 줄 모두 실행됨.
- **e2e 77 이 처음엔 3개 빨강이었다**: 터미널이 막 열리는 중(`term_open` 이 아직 `state.terminals` 에 등록 전)에 force 로 지우면
  그 셸을 못 닫아 `git worktree remove` 가 `Permission denied` 로 실패했고, git 은 이미 파일과 등록을 지운 뒤라 빈 폴더를 가리키는
  깨진 프로젝트가 남았다. → 실패하면 한 번 더 닫고 재시도하고, git 이 더는 그 워크트리를 모르면 빈 폴더가 남아도 목록에서 뺀다
  (`worktree_remove_from_disk`). 같은 스위트가 그 경합을 그대로 밟아 초록이 됐다.
- 폴더 신뢰 질문: **신뢰한 적 없는 레포**의 새 워크트리에서 Claude 는 질문을 띄운다("Saying yes trusts that whole repository").
  `wait_terminals` 는 그 화면을 idle 로 돌려주며 글자를 그대로 싣는다.

**2026-12-04 추가 실측**(격리 앱, Claude Code 2.1.336 · Codex 0.172.0):
- **이미 신뢰한 레포의 워크트리에서는 Claude · Codex 모두 신뢰 질문 없이 바로 시작한다**(`create_worktree` + `agent: claude`,
  같은 워크트리에 `open_terminal` + `agent: codex`).
- **MCP 만으로는 Claude 의 신뢰 질문에 답할 수 없다.** 지금 Claude 의 신뢰 화면은 기본 선택이 "No, exit" 이고 숫자 키로 고르지
  못한다 — `send_terminal "2"` 를 보내면 Enter 가 기본값으로 들어가 Claude 가 종료됐다. 화살표는 제어 문자라 `send_terminal` 이
  거절한다. 그래서 **신뢰한 적 없는 레포에 Claude 를 위임하면 막다른 길**이었다(사용자가 그 레포에서 한 번 신뢰해 두면 그 뒤
  워크트리는 위와 같이 통과). → `send_terminal` 에 `keys` 를 넣어 해결(§4.4): 새 레포에서 `keys: ["down"]` 한 번으로 신뢰 질문을
  넘겨 Claude 프롬프트까지 가는 것을 격리 앱에서 확인했다. 쓰기 안내문(`WRITE_INSTRUCTIONS`)이 이 방법과 Codex 업데이트 안내
  건너뛰기를 에이전트에게 알려 준다.
- Codex 는 숫자 키로 고른다: 신뢰 질문(`1. Trust and continue`)은 `send_terminal "1"` 로 통과. **업데이트 안내는 기본 선택이
  "Update now"(`npm install -g`)** 라 Enter 만 보내면 전역 설치가 돈다 — `"2"`(Skip)를 `submit: false` 로 보내야 한다.
- 실제 에이전트의 위임 왕복: `claude -p --model haiku --mcp-config …`(HTTP + Bearer)로 붙인 Claude 가 `open_terminal` →
  `wait_terminals` → `send_terminal "Write-Output ("RESULT-" + (6*7))"` → `read_terminal` → `close_terminal` 을 스스로 돌려
  `RESULT-42` 를 답했고 터미널도 닫았다.
- 미실측: OpenCode(이 PC 에 미설치), 상태줄 주기 갱신 세션의 idle 판정, macOS · Linux.
- 알려진 한계: 분리 창으로 옮긴 칸은 `close_terminal` 로 못 닫는다(5초 뒤 사유를 돌려준다) · 상한 6 은 동시 요청이 몰리면 넘칠 수 있다 ·
  `ESC[?1049;2004h` 처럼 매개변수를 묶은 꼴은 붙여넣기 모드로 못 읽는다.

## 8. 순서

1. **W** — `worktree_parents` + 사이드바 묶음 → `worktree_create` + 대화상자 → `worktree_remove` → fetch 건너뛰기.
2. **M** — 토글 + `open_terminal`/`close_terminal`(이벤트 왕복) → `send_terminal` → `wait_terminals` → `create_worktree`.
3. **F** — 여러 에이전트 선택 + 지시문 입력 → 변경량 표시.

W 와 M 은 서로 기다리지 않는다(M 의 `create_worktree` 만 W 뒤). 릴리스도 따로 낼 수 있다.

## 9. 정해야 할 것

1. **워크트리 폴더 위치.** 이 설계는 `<레포>.worktrees/<이름>`(레포 옆 묶음 폴더). 지금까지 손으로 쓰던 관례는
   `<레포>-<이름>`(예 `F:\gitpervisor-oom`)이다.
2. **`send_terminal` 범위.** 이 설계는 MCP 가 연 터미널만. 사용자가 연 터미널까지 열면 "옆 세션에 일 넘기기"가 되지만
   §4.7 의 1번 위험을 진다.
3. **F 를 이번에 할지.** W · M 을 써 본 뒤로 미뤄도 된다.
