# 양쪽 창 파일 매니저(로컬 ↔ 원격) — 기능 설계서

> 2026-12-03 초안. 상태: **설계 — 구현 전.** 원격 쪽 구현 둘은 따로 설계한다:
> SSH(SFTP) = `DOCS/ssh-manager-design.md`, 원격 데스크톱 = `DOCS/remote-file-transfer-design.md`.
> 표기: `[가정]` = 아직 재지 않은 것, `파일:줄` = 이 저장소(2026-12-03 기준).

## 0. 한 줄 요약

**왼쪽은 이 PC, 가운데는 원격, 오른쪽은 전송 목록인 창 하나를 만든다(RustDesk·AnyDesk의 파일 창 모양). 원격이 SSH 서버든
원격 데스크톱으로 붙은 PC든 화면과 전송 엔진은 같고, 원격 쪽 입출력만 enum 하나로 갈린다.**

## 1. 범위

| 넣는다 | 넣지 않는다(요구가 생기면) |
|---|---|
| 양쪽 창 탐색(뒤로·위로·경로 표시줄·홈·새로 고침·이 폴더 안에서 이름 걸러 보기) | 원격 ↔ 원격 전송(왼쪽은 늘 이 PC다) |
| 정렬(이름·수정 날짜·크기, 폴더 먼저), 다중 선택(Ctrl·Shift), 숨김 파일 보기 토글 | 파일 미리보기·편집(원격 파일을 뷰어로 열기) |
| 새 폴더 · 이름 바꾸기 · 삭제 | 이어받기(끊긴 전송을 중간부터) |
| 보내기 ▶ · ◀ 받기(파일·폴더, 버튼 · 반대편으로 끌어 놓기 · 우클릭) | 동시 전송 여러 개(한 번에 파일 하나씩 순서대로) |
| 전송 목록(진행률·속도·취소·실패 사유), 같은 이름 충돌 묻기 | 폴더 비교·동기화, 권한(chmod) 편집 |

## 2. 핵심 결정

| # | 갈림길 | 고른 것 | 이유 |
|---|---|---|---|
| F1 | 창 | 기존 문서 창(`doc-*`)에 종류 하나 추가 | Rust 창 코드·capability를 안 건드린다(`default.json`의 `doc-*`). 손대는 곳은 `src/lib/floating.ts`·`src/DocWindow.tsx`뿐 |
| F2 | 대상 전달 | **라벨이 곧 대상** — `doc-fm-ssh-<hostId>` · `doc-fm-rd-<sessionId>`. `docTarget(docId)`(`src/lib/floating.ts`)가 `fm-` 접두어를 먼저 본다 | 원격 뷰어 창은 웹 저장소를 메인과 같이 쓰지 않아(incognito) 기존의 localStorage `putDocTarget` 길로는 대상을 넘길 수 없다. 라벨에서 읽으면 두 진입점(SSH 패널 · 뷰어 툴바)이 같은 길을 쓴다 |
| F3 | 원격 추상화 | Rust `enum FileManagerRemote { Ssh { host_id }, RemoteDesktop { session_id } }` + `match` | 구현이 둘이고 분기는 컴파일러가 빠짐없이 본다. TS는 원격 종류를 모른다 — 커맨드 이름을 런타임에 조립하지 않는다 |
| F4 | 전송 엔진 위치 | GUI Rust(`src-tauri/src/file_manager/`) | 폴더 걷기·충돌 처리·대기열·진행 이벤트는 원격 종류와 무관하다. 파일 하나를 실제로 나르는 것만 종류별로 갈린다(§5) |
| F5 | 로컬 파일 커맨드 | 새로 만든다 — `fm_local_*`(절대 경로) | 기존 `fav_*`는 즐겨찾기·프로젝트 아래만 허용하고(`favorites.rs:83 allowed`), 새 폴더·이동은 프로젝트 상대 경로뿐이다(`tree.rs:139`). 파일 매니저는 `C:\Users\…` 어디든 가야 한다 |
| F6 | 로컬 커맨드 가드 | `fm_*` 커맨드는 **라벨이 `doc-fm-`로 시작하는 창**만 부를 수 있다 | 임의 절대 경로를 읽고 지우는 커맨드가 모든 창에 열리지 않게 한다(원격 뷰어 창의 `tab_owned_by`와 같은 식의 창 검사, `remote_viewer_link.rs:441`) |
| F7 | 삭제 | 이 PC = 휴지통(`trash` 크레이트 — `fav_delete`와 같다). 원격은 종류별(§5) | 되돌릴 수 있는 쪽이 기본. 원격이 영구 삭제뿐이면 확인 창 문구가 그것을 말한다 |
| F8 | 쓰는 방법 | `이름.gpv-part`에 쓰고 다 받은 뒤 rename. 취소·실패면 그 파일을 지운다 | 반쯤 받은 파일이 완성본 이름으로 남지 않는다 |
| F9 | 동시성 | 창 하나에 전송 하나, 파일 하나씩 | 순서·취소·충돌 질문이 단순해진다. `// ponytail:` 느리면 파일 2~3개 병렬 |
| F10 | 창을 닫으면 | 진행 중이면 한 번 묻고, 닫으면 전부 취소 | 전송의 진행 `Channel`은 창이 주인이다. 창 없이 도는 전송은 보이지도 멈출 수도 없다 |

## 3. 화면

```
┌ 이 PC ───────────────────┐ ┌ 원격(이름) ────────────────┐ ┌ 전송 ────────┐
│ ‹ ⌃  C:\ › Users › me  🔍 ⟳ │ │ ‹ ⌃  / › home › me    🔍 ⟳ │ │ a.zip  62% ✕ │
│ ⌂ ＋폴더 🗑 ⋮      [보내기 ▶] │ │ [◀ 받기]      ⌂ ＋폴더 🗑 ⋮ │ │ 3.2MB/s      │
│ 이름 ▲      수정 날짜   크기 │ │ 이름 ▲      수정 날짜   크기 │ │ b/   대기     │
│ 📁 src      12-03 09:32      │ │ 📁 logs     08-21 22:40     │ │ c.txt 실패 ⓘ │
└──────────────────────────┘ └────────────────────────────┘ └──────────────┘
```

- **경로 표시줄**: 조각을 누르면 그 폴더로, 빈 곳을 누르면 글자로 바뀌어 붙여넣기·직접 입력. 구분자는 그 쪽 OS를 따른다
  (원격이 알려 준 `pathStyle: "windows" | "unix"`).
- **행**: 더블클릭 = 폴더 들어가기(파일은 아무 일 없음 — 실수로 전송되지 않게). Enter 들어가기 · Backspace 위로 · F2 이름 바꾸기 ·
  Delete 삭제 · F5 새로 고침. 우클릭 메뉴 = 보내기/받기 · 이름 바꾸기 · 삭제 · 새 폴더 · 경로 복사.
- **선택·정렬**은 폴더 창의 것을 쓴다(`FolderWindow.tsx:251 clickItem`, `:205 compareSortValues`·`dirFirst`). 그 파일 안에 묻혀
  있으면 로직 변경 없는 이동 커밋으로 먼저 빼낸다.
- **큰 폴더**: 목록은 보이는 행만 그린다(행 높이가 고정이라 `scrollTop / 행 높이`로 창을 자르면 된다 — 라이브러리 없이).
  `node_modules`처럼 수만 개인 폴더가 흔하다.
- **숨김 파일**: 기본으로 보인다(개발 도구다 — `.ssh`·`.env`를 옮기는 일이 잦다). ⋮ 메뉴에서 끈다.
- **마지막 폴더**는 원격마다 기억한다(localStorage `gp:fm-last:<원격 키>`). 원격 뷰어 세션은 세션 번호가 매번 달라 기억하지 않는다.
- **끊김**: 원격이 끊기면 가운데 창이 사유와 [다시 연결]을 보이고, 진행 중 전송은 실패로 끝난다.
- 문구는 `src/i18n/text-file-manager.ts`(`msg.fileManager.*`), Rust 오류 문구는 `i18n/text_file_manager.rs`.

## 4. IPC

전부 `#[tauri::command(async)]` + `Result<T, IpcError>`, TS는 `src/lib/ipc.ts` 래퍼. 조회는 `call`, 나머지는 `callMutating`
(전송 시작을 `call`로 부르면 타임아웃 재시도로 두 번 시작된다).

| 커맨드 | 인자 → 반환 | 비고 |
|---|---|---|
| `fm_local_home` | → `String` | |
| `fm_local_roots` | → `Vec<String>` | Windows 드라이브 목록 · 그 밖은 `/` |
| `fm_local_list` | `path` → `Vec<FmEntry>` | |
| `fm_local_mkdir` · `fm_local_rename` · `fm_local_trash` | `path` / `path, new_name` / `paths` | `rename`의 새 이름은 `tree::rename_in_place`와 같은 검사 |
| `fm_remote_open` | `remote` → `FmRemoteInfo { label, path_style, home, delete_is_permanent }` | SSH면 여기서 접속한다. 실패 사유를 그대로 보인다 |
| `fm_remote_close` | `remote` | 창이 닫힐 때. 창 파괴 이벤트에서도 Rust가 스스로 닫는다(TS가 못 부르고 죽는 경우) |
| `fm_remote_roots` · `fm_remote_list` · `fm_remote_mkdir` · `fm_remote_rename` · `fm_remote_delete` | `remote, …` | 로컬 것과 같은 모양 |
| `fm_transfer_start` | `remote, direction, items, dest_dir, on_event: Channel<FmTransferEvent>` → `transfer_id` | |
| `fm_transfer_answer` | `transfer_id, answer: Overwrite \| Skip \| KeepBoth, apply_to_rest` | 충돌 질문의 답 |
| `fm_transfer_cancel` | `transfer_id` | |

```rust
struct FmEntry { name: String, kind: FmEntryKind /* Dir | File | Symlink | Other */, size: u64, mtime_ms: Option<i64> }
enum FmTransferEvent {
    Planned { files: u64, bytes: u64 },                 // 폴더를 다 걸은 뒤 한 번
    FileStarted { index: u64, path: String, bytes: u64 },
    Progress { bytes_done: u64, bytes_per_sec: u64 },   // 초당 10번 이하
    Conflict { path: String },                          // fm_transfer_answer 를 기다린다
    FileEnded { index: u64, outcome: Done | Skipped | Failed { message } },
    Ended { done: u64, skipped: u64, failed: u64, cancelled: bool },   // 종결은 이 하나
}
```

Rust 필드 ↔ TS 타입은 같은 커밋에서 맞춘다. **같은 `Channel`을 두 번 넘기지 않는다** — 전송마다 새로 만든다(CLAUDE.md
「이 앱 특유의 함정」).

## 5. 전송 엔진

1. **걷기**: 고른 항목이 폴더면 원본 쪽을 너비 우선으로 나열해 파일 목록을 만든다. 심볼릭 링크 폴더는 따라가지 않는다(순환).
   항목 20만 개를 넘으면 멈추고 알린다`[가정 — 상한]`.
2. **이름 검사**(원격 → 이 PC일 때만): 원격이 준 이름은 **경로 조각 하나**여야 한다. 순수 함수 `local_child_name_is_safe`가
   빈 이름 · `.` · `..` · `/` `\` NUL 포함 · (Windows) `: * ? " < > |` · 끝의 점·공백 · 예약 이름(`CON`·`NUL`·`COM1`…)을 거절한다.
   **고쳐 쓰지 않는다** — 그 파일만 "이 PC에 만들 수 없는 이름"으로 실패 처리한다(조용히 다른 이름으로 떨어지는 것이 더 나쁘다).
   경로는 늘 `dest_dir.join(검사한 이름)`으로만 만든다 — 이것이 "붙여 넣었더니 엉뚱한 경로에 파일이 생긴" 부류를 막는 자리다.
3. **충돌**: 받는 쪽에 같은 이름이 있으면 `Conflict`를 보내고 답을 기다린다(덮어쓰기 · 건너뛰기 · 둘 다 유지 = `이름 (1).확장자`).
   "남은 항목에 모두 적용"을 고르면 다시 묻지 않는다. 폴더끼리는 합친다(묻지 않는다).
4. **나르기** — 여기만 원격 종류로 갈린다:

   | 원격 | 받기(원격 → 이 PC) | 보내기 | 삭제 |
   |---|---|---|---|
   | `Ssh` | GUI Rust가 SFTP 핸들에서 읽어 로컬 `.gpv-part`에 쓴다 | 반대로 | 영구(`delete_is_permanent = true`) |
   | `RemoteDesktop` | 뷰어 net에 "이 원격 경로를 이 로컬 경로로"를 맡기고 진행 통지를 받는다 | 반대로 | 호스트의 휴지통 |

5. **마무리**: rename → 수정 시각 복원 → 양쪽이 유닉스면 권한 비트(`mode & 0o777`) 복원(스크립트의 실행 권한이 사라지지 않게).
6. **취소·실패**: 지금 파일의 `.gpv-part`를 지우고, 이미 끝난 파일은 둔다. 실패는 그 파일만 실패로 적고 다음으로 간다.

## 6. 파일 배치

```
src-tauri/src/commands/file_manager.rs      커맨드(얇게) + 창 라벨 가드
src-tauri/src/file_manager/
  local_files.rs        이 PC 나열·새 폴더·이름 바꾸기·휴지통
  transfer_plan.rs      걷기·충돌·이름 검사 — 순수 함수 + #[cfg(test)]
  transfer_run.rs       대기열·진행 이벤트·취소
  remote_ssh.rs         SFTP (ssh-manager-design §6)
  remote_desktop.rs     뷰어 net 위임 (remote-file-transfer-design §7)
src/components/filemanager/
  FileManagerWindow.tsx     양쪽 창 + 전송 목록
  FileManagerPane.tsx       창 하나(경로 표시줄·표·메뉴)
  FileTransferList.tsx
src/stores/fileTransfers.ts
src/i18n/text-file-manager.ts
```

## 7. 검증

"파일을 쓰거나 지우는 경로"라 크기와 무관하게 실제 동작을 본다(CLAUDE.md 「검증」).

- **cargo**: `local_child_name_is_safe`(위 거절 목록 전부 + 정상 이름), 충돌 이름 만들기, 걷기 상한.
- **e2e 새 스위트**: 임시 폴더 둘 사이에서 받기·보내기·폴더·충돌 세 답·취소·삭제를 **디스크의 바이트 비교**로 잰다(훅이 아니라 파일로).
  원격은 원격 데스크톱의 자기 접속(`GPV_REMOTE_E2E=1`, 스위트 74의 방식)을 쓴다 — 네트워크 없이 실제 경로 전체가 돈다.
- **변이 검증**: 이름 검사를 꺼 보면 `..\x` 이름을 가진 가짜 항목이 대상 폴더 밖에 생기는지(= 단언이 빨개지는지) 한 번 확인한다.
  조용히 실패하는 종류라 한다.

## 8. 미결정 · 미실측

| # | 내용 | 권장 |
|---|---|---|
| Q1 | 파일 더블클릭 | 아무 일 없음(실수 전송 방지). RustDesk와 다르면 바꾼다 |
| Q2 | 숨김 파일 기본값 | 보임 |
| A1 | 가상 스크롤 없이 5만 행 | 구현 때 실측 — 고정 행 높이 창 자르기로 충분한지 |
| A2 | 걷기 상한 20만 | 구현 때 조정 |

## 9. 폴더 크기 · zip 풀기

- **`fm_dir_sizes(remote?, dir, names, onSize)`**: `dir` 안의 폴더를 하나씩 재귀로 재어 끝날 때마다 `{name, bytes, complete}` 를 보낸다. 파일 크기만 더하고 링크 · 정션은 따라가지 않는다.
  (창, 이 PC/원격)마다 스캔 하나 — 새 호출(names 가 비어도)과 창 닫힘이 앞 스캔을 멈추고, 멈춘 스캔은 더 보내지 않는다.
- **`complete: false` = 하한**(화면은 `+`): 항목 상한 20만(`FM_WALK_MAX_ENTRIES`)에 걸렸거나 읽지 못한 하위 폴더를 건너뛰었다. 원격 데스크톱은
  폴더마다 RPC 하나라(호스트가 초당 50건으로 늦춘다) 폴더 하나당 방문 폴더 3천 개 상한이 더 있다. SSH 는 나열 속성을 stat 으로 주는 서버에서
  폴더 링크를 따라갈 수 있다 — 항목 상한이 순환을 끊는다.
- **`fm_local_unzip(path)`**: 이 PC 의 zip 옆에 `create_dir` 로 새 폴더(있으면 `이름 (1)` …)를 만들어 그 안에만 푼다. `..` · 절대 경로 · 드라이브 ·
  `:` · NUL · 만들 수 없는 이름 · 심볼릭 링크 항목이 하나라도 있거나 도중에 실패하면 그 폴더를 지우고 사유를 돌려준다(일부만 풀린 결과를 남기지 않는다).
  UTF-8 이 아닌 이름은 CP949 로 읽는다. 압축 방식은 deflate · stored 만, 암호 zip 은 크레이트 오류가 사유로 보인다.
- **원격의 zip 은 풀지 않는다**: SFTP 에는 명령 실행이 없고, 원격 데스크톱 호스트에는 그런 RPC 가 없다(받아서 풀면 된다).
