# SSH 관리(호스트 목록 · 접속 · SFTP) — 기능 설계서

> 2026-12-03. 상태: **설계 확정 — S1 구현 중.** 사용자 요청: "원격 탭 우측에 ssh 관리 탭", "Termius처럼".
> 사용자 결정(2026-12-03): **SSH는 내장한다**(시스템 `ssh`를 띄우지 않는다). 파일 창 자체는 `DOCS/file-manager-design.md`.
> 표기: `[가정]` = 아직 재지 않은 것, `파일:줄` = 이 저장소(2026-12-03 기준).

## 0. 한 줄 요약

**타이틀바 「원격」 오른쪽에 「SSH」 버튼. 누르면 호스트 목록이 뜨고, 호스트를 누르면 터미널 칸에서 바로 접속하고, 파일 버튼을
누르면 SFTP 파일 창이 열린다. SSH는 앱 안의 클라이언트(`russh`)가 하고, 터미널 쪽은 기존 PTY 세션 자리에 그대로 끼운다.**

## 1. 지금 있는 것

- 셸에서 직접 친 `ssh`의 접속 대상을 칸 헤더에 보여 주는 칩뿐이다(`term_ssh.rs:18` → `TermSessionControls.tsx:772 SshChip`).
- 호스트 목록 · SFTP · SSH 라이브러리는 없다(`Cargo.lock`에 `russh`·`ssh2` 없음).
- 터미널 세션(`commands/terminal.rs:200 TerminalSession`)은 `portable-pty`의 트레이트 객체 셋을 쥔다 —
  `Box<dyn Write>`(입력) · `Box<dyn MasterPty>`(크기) · `Box<dyn Child>`(종료). 읽기는 `master.try_clone_reader()`가 준
  `Read`를 전용 스레드가 돌린다(`:515~`). 출력 합치기 · 속도 제한 · 꼬리 버퍼 · 창 옮기기(attach) · 종료 이벤트가 전부 그 위에 있다.
- 비밀 저장의 본보기는 DB 연결이다 — 메타는 `connections.json`, 비밀번호는 OS 키체인(`db.rs:41`, `:182~199`).

## 2. 범위 — Termius의 무엇을 가져오나

| Termius | 여기서 | 단계 |
|---|---|---|
| Hosts(그룹·검색·추가·편집) | 넣는다. `~/.ssh/config`에서 가져오기 포함 | S1 |
| 터미널 접속(비밀번호 · 키 · 에이전트 · 2단계 인증) | 넣는다 — 모아보기 칸으로 | S1 |
| SFTP | 넣는다 — 양쪽 창 파일 매니저 | S2 |
| 비밀번호·패스프레이즈 저장 | 넣는다 — OS 키체인 | S3 |
| Keychain(키 생성·공개키 복사·서버에 설치) · Snippets · Port Forwarding | 요청 시 | S4 |
| 클라우드 동기화 · 여러 호스트 동시 입력 · 팀 공유 | 만들지 않는다 | — |

## 3. 핵심 결정

| # | 갈림길 | 고른 것 | 이유 |
|---|---|---|---|
| S-K1 | SSH 엔진 | **내장 — `russh`**(순수 Rust) | 사용자 결정. 비밀번호·패스프레이즈를 앱이 직접 다루고(S3 저장), 이 PC에 OpenSSH가 없어도 된다. 대가는 §9 |
| S-K2 | 터미널에 끼우는 방법 | `SshPty`가 `portable-pty`의 **`MasterPty`·`Child`·`Read`·`Write`를 구현**한다. `term_open`은 "셸을 띄운다" 한 곳만 갈린다 | `TerminalSession`과 그 위의 전부(출력 펌프 · 꼬리 · attach · resize · close · `term://exit` · MCP `read_terminal`)를 한 줄도 안 바꾼다. 터미널은 공유 경로다 — 바뀌는 면을 최소로 |
| S-K3 | 접속 중에 묻는 것(터미널) | **터미널 안에서 묻는다** — 호스트 키 확인 · 비밀번호 · 패스프레이즈 · 2단계 인증 코드 | OpenSSH와 같은 경험이다. 대화상자·이벤트·창 사이 배선이 없고, 별도 창(Float)·모아보기 어디서든 똑같이 된다. `term_open`은 곧바로 돌아오고 접속은 뒤에서 진행한다 |
| S-K4 | 호스트 키 | 사용자의 `~/.ssh/known_hosts`를 같이 쓴다(`russh`의 known_hosts 함수`[가정 A1]`). 모르는 키 = 지문을 보이고 묻는다 → 추가. **바뀐 키 = 거절**하고 어느 줄인지 말한다(자동으로 고치지 않는다) | 터미널의 `ssh`와 신뢰 저장소가 하나다. 중간자 공격의 방어선이라 "그냥 진행"이 없다 |
| S-K5 | 인증 순서 | ① 에이전트(있으면) ② 지정한 키 파일, 없으면 `~/.ssh/id_ed25519`·`id_ecdsa`·`id_rsa` ③ 저장된 비밀번호(S3) ④ 물어서 — keyboard-interactive, 그다음 비밀번호(3번까지) | OpenSSH의 기본 순서. 서버가 받는 방식만 시도한다 |
| S-K6 | `~/.ssh/config` | **가져오기(복사)** — `Host` 블록의 `HostName`·`User`·`Port`·`IdentityFile`만 읽어 저장 호스트로 만든다 | 내장 클라이언트는 config를 따르지 않는다. 전부 해석하는 대신 흔한 넷만 옮긴다. `// ponytail:` `ProxyJump`·`Match`·`Include`는 못 옮긴다 — 그 호스트는 목록에 "지원하지 않는 설정"으로 표시한다 |
| S-K7 | 프런트가 넘기는 것 | **호스트 id만.** 주소·키 경로는 Rust가 저장 파일에서 읽는다 | 임의 주소로 접속시키는 IPC를 만들지 않는다(홈 탭이 경로를 받지 않는 것과 같다, `terminal.rs:359`) |
| S-K8 | 저장 | `ssh-hosts.json`(`state::save_json`, `state.rs:264`) — 비밀은 넣지 않는다 | `connections.json`과 같은 길(원자적 쓰기 · 손상 시 `.corrupt`) |
| S-K9 | 암호 백엔드 | `ring`(이미 `Cargo.lock`에 있다). **`aws-lc-sys`가 새로 딸려 오면 안 된다** | `aws-lc`는 Windows 빌드에 NASM·cmake를 요구한다 — 로컬·CI 빌드가 깨진다 |
| S-K10 | 진입점 | 타이틀바 버튼 → 팝오버(원격 패널과 같은 anchor 방식, `TitleBar.tsx:497~537`) | 사용자 요청 그대로 |

## 4. 화면

**SSH 버튼**: `TitleBar.tsx:83`의 `RemoteButton` 바로 다음. 원격 기능이 숨겨진 빌드에서도 보인다.

**패널**(폭 360 안팎):

```
┌ SSH ──────────────────────────────┐
│ 🔍 호스트 검색                     │
│ ▾ 운영                             │
│   web-1     deploy@10.0.0.5   ⌨ 📁 ✎│
│   db-1      root@10.0.0.9:2222     │
│ ▾ 그룹 없음                        │
│   generator                        │
│ ─────────────────────────────────  │
│ ＋ 호스트 추가    config에서 가져오기 │
└────────────────────────────────────┘
```

- 행 클릭 = 터미널 접속. 호버 버튼 ⌨ 터미널 · 📁 파일(S2부터) · ✎ 편집. 우클릭 = 같은 것 + 복제 · 삭제.
- 검색은 이름·주소·그룹을 대소문자 무시로 건다. 그룹은 접을 수 있고 접힘 상태는 localStorage.
- **호스트 편집 창**(모달): 이름 · 주소 · 포트(빈칸 = 22) · 사용자 · 키 파일([찾기]) · 그룹(있던 이름 자동 완성).
- **가져오기 창**: config에서 읽은 후보를 체크박스 목록으로 보이고(이미 같은 주소·사용자·포트가 있으면 체크 해제), 고른 것만 저장한다.

**터미널 칸**: 탭에 `ssh: { hostId, label }`를 싣는다(홈 탭의 `home`과 같은 자리, `stores/terminals.ts:100`). 헤더는 프로젝트
이름 대신 서버 아이콘 + 호스트 이름(홈 탭 헤더와 같은 분기). 탭 제목 = 호스트 이름.

- 칸은 프로젝트 하나에 묶여야 한다(칩 묶음 — 홈 탭과 같은 제약). 고른 프로젝트 → 없으면 첫 프로젝트. **프로젝트가 0개면 접속을
  막고 이유를 말한다**(모아보기 "+"와 같은 제약).
- 접속이 끊기거나 `exit`하면 칸은 "끝난 칸"이 되고, 기존 [다시 시작]이 곧 재접속이다.
- 분할하면 새 칸이 같은 호스트에 **새 접속**을 연다(홈 탭의 분할과 같은 규칙).
- 재시작 복원은 다른 탭과 같다 — 칸이 보일 때 다시 접속한다(묻는 것은 그 칸 안에서 묻는다).
- 접속 중 화면: `web-1 (deploy@10.0.0.5:22) 에 접속하는 중…` → 묻는 것 → 서버의 첫 출력.

## 5. 데이터 · IPC

```rust
struct SshHost {            // ssh-hosts.json 의 "hosts": [...]
    id: String,             // uuid. 저장 요청에서 빈 문자열이면 새로 만든다
    label: String,
    group: Option<String>,
    host: String,           // 주소 또는 이름
    port: Option<u16>,      // None = 22
    user: Option<String>,   // None = 접속할 때 터미널에서 묻는다
    identity_file: Option<String>,
    last_connected_at_ms: Option<i64>,
}
struct SshConfigCandidate { alias, host, port, user, identity_file, unsupported: Option<String> }
```

**저장 전 검사(순수 함수 + `#[cfg(test)]`)**: `label`·`host` 비어 있지 않음 · `host`·`user`에 공백·제어 문자 없음 · 255바이트 이하 ·
`identity_file`은 절대 경로(`~/`는 저장할 때 편다).

| 커맨드 | 인자 → 반환 | TS 래퍼 |
|---|---|---|
| `ssh_hosts_list` | → `Vec<SshHost>` | `call` |
| `ssh_host_save` | `host` → `SshHost` | `callMutating` |
| `ssh_host_delete` | `id` | `callMutating` |
| `ssh_config_import_candidates` | → `Vec<SshConfigCandidate>` (config가 없으면 빈 목록) | `call` |
| `term_open` | 기존 인자 + `ssh_host_id: Option<String>` — 있으면 셸 대신 SSH 세션을 띄운다 | 기존 `invoke` 한 곳(`terminal-engine.ts:1015`) |

## 6. Rust 구조

```
src-tauri/src/commands/ssh.rs     커맨드 넷(얇게)
src-tauri/src/ssh/
  ssh_hosts.rs            저장·검사 — 순수 함수 + 테스트
  ssh_config_import.rs    config 파서 — 순수 함수 + 테스트
  ssh_connect.rs          접속 · 호스트 키 판정 · 인증 순서. 묻는 일은 trait SshPrompter 뒤로
  ssh_terminal.rs         SshPty(MasterPty·Child 구현) + 터미널 안에서 묻는 SshPrompter
  ssh_sftp.rs             (S2) SFTP 세션 + 대화상자로 묻는 SshPrompter
src-tauri/src/i18n/text_ssh.rs    사용자에게 보이는 문구(터미널 안 안내문 포함)
```

**`SshPrompter`가 trait인 이유**: 묻는 곳이 둘이다 — 터미널 칸 안(S1)과 파일 창의 대화상자(S2). 접속·인증 코드는 한 벌이다.

**`SshPty`의 다리**: `russh`는 tokio 위의 async이고 터미널 세션은 블로킹 `Read`/`Write` + 전용 스레드다.

- 접속 태스크 하나(`tauri::async_runtime::spawn`)가 그 터미널의 수명을 가진다: 접속 → 호스트 키 → 인증 → `request_pty("xterm-256color", cols, rows)` →
  `request_shell` → 채널 루프.
- 서버 출력 → `tokio::sync::mpsc`(유한 큐) → 읽기 스레드의 `Read`가 `blocking_recv`. 큐가 차면 태스크가 채널을 안 읽는다 = SSH
  창(window) 흐름 제어로 서버까지 역압이 간다.
- 키 입력(`Write`) · 크기 변경(`MasterPty::resize`) · 종료(`Child::kill`) → 태스크로 가는 명령 큐 → `data` / `window_change` / 닫기.
- 접속 전(묻는 단계)에는 같은 두 큐를 `SshPrompter`가 쓴다 — 안내문을 출력 큐에 쓰고, 입력 큐에서 한 줄을 읽는다(비밀번호는
  되비추지 않는다 · Backspace · Ctrl+C = 취소).
- 채널이 닫히면 출력 큐를 닫는다 → 읽기 스레드가 EOF → 기존 코드가 `Child::wait()`로 종료 코드를 받아 `term://exit`를 쏜다.
- **`pid`**: 프로세스가 없다. 세션마다 **서로 다른 음수**를 준다 — 읽기 스레드가 끝날 때 "내 pid와 같은 엔트리만 지운다"
  (`terminal.rs:556`)는 대조가 재접속 직후의 새 세션을 지우지 않게. 음수라 프로세스 트리 종료(`pid > 0`)는 타지 않고
  `term_shell_pids`는 0으로 읽는다(`:320`).
- keepalive 30초. 접속 시도 타임아웃 15초.

**로그**: 비밀번호·패스프레이즈·키 내용은 어떤 로그에도 남기지 않는다. 접속 대상(`user@host:port`)과 실패 사유만.

## 7. SFTP(S2) · 비밀 저장(S3)

- **S2**: `fm_remote_open(Ssh { host_id })`가 `ssh_connect`로 붙어 `sftp` 서브시스템 채널을 열고 `russh-sftp` 클라이언트를 올린다.
  묻는 것은 파일 창의 대화상자로(`fm_remote_open`의 `Channel<SshPromptRequest>` + `ssh_prompt_answer`). 삭제는 영구
  (`delete_is_permanent = true`). 홈은 `realpath(".")`. `// ponytail:` 읽기·쓰기는 순차 요청 — 느리면 겹쳐 보낸다.
- **S3**: 호스트 편집 창에 비밀번호 칸 · 접속 중 패스프레이즈를 물을 때 "저장" 선택 → OS 키체인(서비스명 `gitpervisor-ssh`,
  계정 = 호스트 id · 키 파일 경로). 저장된 비밀번호가 틀리면 지우고 다시 묻는다(틀린 값으로 계정이 잠기지 않게 한 번만 쓴다).
- **S3에서 같이 고칠 것**: `keyring = { version = "3", features = ["windows-native"] }`(`Cargo.toml:69`)는 Windows 저장소만 켠다.
  macOS·Linux에서는 **재시작하면 비밀이 사라질 수 있다**`[가정 A3 — DB 비밀번호도 같은 처지다. 실기 확인 필요]`.

## 8. 단계 · 검증

| 단계 | 내용 | 검증 |
|---|---|---|
| **S1** | 호스트 목록 + config 가져오기 + 터미널 접속 | 아래 |
| **S2** | SFTP + 파일 매니저 창 | file-manager-design §7 + 테스트 안 SFTP 서버 왕복 |
| **S3** | 키체인 저장 + keyring 피처 | 세 OS 재시작 뒤 읽히는지 · 틀린 저장 비밀번호 |
| S4 | 키 관리 · 스니펫 · 포트 포워딩 | 요청 시 |

**S1 검증** — 터미널 공유 경로(`term_open`)와 보안 경계(호스트 키)를 건드린다:

- **cargo(순수 함수)**: 호스트 검사 · config 파서(따옴표·`=`·주석·와일드카드 Host · 지원하지 않는 지시어) · 터미널 안 한 줄
  읽기(되비춤·Backspace·Ctrl+C).
- **cargo(테스트 안 SSH 서버)**: `russh`의 서버를 `127.0.0.1` 임의 포트에 띄워 실제 접속 전체를 돈다 — 비밀번호 인증 →
  PTY → 에코 왕복 → 크기 변경 → 종료 코드. **모르는 호스트 키에 "no"면 접속하지 않는다 · known_hosts의 키와 다르면 거절한다**
  (임시 known_hosts 파일로). 네트워크·외부 sshd가 필요 없다.
- **기존 터미널**: `cargo test --lib`(`no_poison_propagating_unwraps`·`hot_commands_stay_async` 포함) + 터미널 e2e 13·14.
- **변이 검증**: 호스트 키 판정을 "항상 통과"로 바꾸면 위 두 거절 테스트가 빨개지는지 한 번.
- **실기**: 사용자 서버에 한 번 접속(키 · 비밀번호 각각). 자동화하지 않는다.

## 9. 내장을 고른 대가 — 알고 간다

| 항목 | 내용 |
|---|---|
| `~/.ssh/config` | 따르지 않는다. 가져오기로 옮긴 넷(`HostName`·`User`·`Port`·`IdentityFile`)만. `ProxyJump`(점프 호스트)는 S1에 없다 |
| 에이전트 | Windows는 OpenSSH 에이전트 파이프(`\\.\pipe\openssh-ssh-agent`), 그 밖은 `SSH_AUTH_SOCK`. Pageant·1Password 에이전트는 실기 확인 전`[가정 A2]` |
| 메인 exe | SSH·암호 크레이트가 GUI 프로세스에 들어온다(크기 증가는 S1에서 잰다) |
| 알고리즘 | 아주 오래된 서버(구식 키 교환·암호만 받는 장비)는 `russh`가 지원하는 범위까지만 |

## 10. 미결정 · 미실측

| # | 내용 | 권장 / 확인 시점 |
|---|---|---|
| Q1 | 재시작 복원에서 SSH 탭 | 다른 탭처럼 복원(보일 때 재접속). 거슬리면 "끝난 칸으로 복원"으로 |
| Q2 | 프로젝트 0개에서의 접속 | 막고 안내 |
| A1 | `russh`의 known_hosts 함수가 해시된 호스트 이름(`\|1\|…`)·포트 표기(`[host]:2222`)를 처리하는가 | S1 테스트로 확인 |
| A2 | Windows 에이전트(파이프) · Pageant | S1 실기 |
| A3 | macOS·Linux 키체인 피처 | S3 실기 |
| A4 | `ring` 백엔드만으로 빌드되는가(`aws-lc-sys` 없이) | S1 첫 한 시간 |
