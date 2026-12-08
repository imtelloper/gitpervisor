# 원격 데스크톱 파일 전송(원격 PC 폴더 탐색 · 보내기 · 받기) — 기능 설계서

> 2026-12-03. 상태: **구현 완료(R1 · R2 — `22c22c4`, v0.22.0부터 릴리스). 남은 것: §10 의 실기(PC 두 대 1GB 왕복 · 릴레이 경유 속도).** 사용자 요청: "RustDesk·AnyDesk처럼 원격 프로그램에서 쓰는 파일 매니저".
> 사용자 결정(2026-12-03): **권한은 RustDesk처럼 — 제어 권한 세션이면 파일도 된다**(기기별 "파일 허용"·승인 창 체크를 두지 않는다).
> 이 문서는 `DOCS/remote-desktop-design.md`(아래 "본 설계서")의 **§1.2 · K9 · T11이 비목표로 둔 파일 전송을 뒤집는다** —
> 본 설계서의 그 세 곳은 구현 커밋에서 이 문서를 가리키게 고친다. 화면과 전송 엔진은 `DOCS/file-manager-design.md`.
> 표기: `[가정]` = 아직 재지 않은 것, `파일:줄` = 이 저장소(2026-12-03 기준, 원격 크레이트는 `src-tauri/remote/`).

## 0. 한 줄 요약

**제어 권한으로 붙은 세션이면 뷰어가 호스트의 폴더를 탐색하고 파일을 주고받는다(보기 전용 세션에는 없다).
파일은 제어 스트림과 별개의 QUIC 스트림으로 흐르고, 양쪽 모두 네트워크 프로세스(net)가 로그인한 사용자 권한으로 읽고 쓴다.**

## 1. 왜 비목표였고, 무엇이 달라지나

본 설계서 §1.2: "파일 전송 · 클립보드 파일 — 붙여넣기만으로 임의 경로에 파일이 떨어진 사례`[보안 R18]` → 요구가 생기면 별도 설계."
그 사고의 모양은 **상대가 준 이름·경로가 받는 쪽의 저장 위치를 정한 것**이다. 이 설계는 그 자리를 구조로 없앤다:

- **받는 쪽이 저장 위치를 정한다.** 뷰어가 받을 때 경로는 `사용자가 고른 폴더 + 검사한 이름 한 조각`뿐이다(file-manager-design §5-2).
  호스트가 받을 때는 뷰어가 경로를 주지만, 그 뷰어는 이미 **제어 권한**이다(마우스·키보드로 같은 일을 할 수 있다).
- **암묵 전송이 없다.** 클립보드에 파일이 실려 넘어가지 않는다. 모든 전송은 뷰어의 파일 창에서 사람이 시작한다.

## 2. 위협 → 대응

| # | 위협 | 대응 |
|---|---|---|
| FT1 | 승인받지 않은 뷰어가 파일에 닿는다 | 파일 스트림은 `HelloAck { files: true }` **뒤에만** 받는다. 조건: 세션 권한 = `Control`(승인 창의 [제어 허용] 또는 자동 승인 기기의 `allow_control`) ∧ 뷰어가 `wantFiles`를 보냄. 그 전에는 QUIC 양방향 스트림 한도가 1(제어)이라 **열 수조차 없다**(§5) |
| FT2 | 보기 전용 세션이 파일로 권한을 넓힌다 | 파일은 제어 세션에만 있다(클립보드와 같은 규칙 — 본 설계서 §7.7). 제어 권한이 이미 할 수 있는 일의 지름길일 뿐 새 권한이 아니다 |
| FT3 | 악성 **호스트**가 뷰어 PC의 엉뚱한 곳에 파일을 쓴다 | 뷰어 net은 GUI가 준 **완성된 로컬 경로**에만 쓴다. GUI는 호스트가 준 이름을 `local_child_name_is_safe`로 거른다(거절이지 고쳐 쓰기가 아니다). 호스트는 "어디에 써라"를 말할 통로가 없다 |
| FT4 | 호스트가 UNC 경로를 열도록 유도돼 NTLM 인증이 밖으로 샌다 | 호스트는 `\\서버\공유` · `\\?\` · `\\.\` 로 시작하는 경로를 **거절**한다(§6). 드라이브 문자 경로만 받는다 |
| FT5 | 거대한 목록·느린 스트림으로 메모리·핸들을 붙잡는다 | 목록은 페이지(1000개 · 256KiB), 스트림 한도 3, 머리 5초 · 진행 없는 전송 60초 타임아웃, RPC 초당 50건 |
| FT6 | 호스트가 뷰어 GUI로 통지를 쏟는다 | 진행 통지는 뷰어 net이 전송당 초당 10건으로 줄인다(GUI는 JSON 초당 256건에서 끊는다 — `remote_viewer_link.rs:95`) |
| FT7 | SYSTEM 권한으로 파일을 읽고 쓴다(무인 · 서비스 모드) | 서비스 모드는 아직 없다(§8). 생길 때의 규칙을 지금 정해 둔다: **파일은 로그인한 사용자 토큰으로만**. 로그인 전에는 파일 기능이 없다 |
| FT8 | 무슨 파일이 오갔는지 남지 않는다 | 호스트가 변경·읽기마다 `file-audit.log`에 한 줄(§6) |
| FT9 | 반쯤 쓴 파일이 완성본으로 남는다 | `.gpv-part`에 쓰고 크기가 맞을 때만 rename. 세션이 끝나면 호스트가 열린 `.gpv-part`를 지운다 |

받은 실행 파일에 "인터넷에서 받음" 표시(MOTW·quarantine)를 붙이는 안은 넣지 않는다 — 제어 권한이 이미 실행까지 할 수 있어
막는 것이 없고, 스크립트·빌드 산출물을 옮기는 정상 사용에만 경고가 붙는다.

## 3. 핵심 결정

| # | 갈림길 | 고른 것 | 이유 |
|---|---|---|---|
| R-K1 | 권한 | **세션이 `Control`이면 파일도 된다**(사용자 결정 — RustDesk 방식). 기기별 토글·승인 창 체크 없음 | FT2: 제어 권한이 이미 할 수 있는 일의 지름길이다. `RemotePermission`(`wire.rs:43`) · host.json · 승인 창이 그대로다. 승인 창의 [제어 허용] 설명에 "파일 보내기·받기 포함"을 적는다 |
| R-K2 | 범위 | 호스트 사용자가 읽고 쓸 수 있는 전체(드라이브 문자 경로) | 요청이 RustDesk 방식이다. 제어 권한이 이미 전체에 닿으므로 폴더 제한은 보안이 아니라 불편만 만든다. UNC·장치 경로는 FT4로 뺀다 |
| R-K3 | 채널 | 뷰어가 여는 **양방향 스트림**: RPC 1개 + 전송 1개 | 호스트가 여는 단방향 스트림은 뷰어가 전부 영상으로 읽는다(`viewer.rs:318 forward_video_streams`) — 그 루프를 건드리지 않는다. 큰 파일이 제어 스트림(입력·클립보드)을 막지 않는다 |
| R-K4 | 기능 협상 | `Hello.wantFiles` · `HelloAck.files` 필드. `REMOTE_WIRE_MINOR`는 0 그대로 | 모르는 필드는 양쪽 다 무시한다(serde). 옛 호스트는 `files`를 안 실어 뷰어가 "원격 PC의 앱이 파일 전송을 지원하지 않습니다"를 보인다 |
| R-K5 | 호스트에서 누가 파일을 만지나 | **호스트 net**(`host_files.rs` 한 모듈) | 지금은 자식 모드뿐이고 net·도우미 둘 다 같은 사용자다(`remote_host_link.rs:383`, `host_agent_link.rs:57`). 도우미를 거치면 로컬 프레임에 이진 왕복·역압을 새로 만들어야 한다. Windows 서비스 모드가 생기면 이 모듈을 사용자 토큰 도우미로 옮긴다 — 와이어는 그대로이고 로컬 프레임만 바뀐다(§8) |
| R-K6 | 뷰어에서 누가 파일을 만지나 | **뷰어 net** — GUI가 준 로컬 경로에 직접 쓴다 | 영상처럼 GUI로 바이트를 넘기면 홉이 하나 늘고 역압을 또 만든다. net은 이미 사용자 권한이라 경계가 달라지지 않는다 |
| R-K7 | 폴더 전송 | 프로토콜에 없다 — GUI가 목록을 걸어 파일 하나씩 요청한다 | 호스트 쪽 코드는 "파일 하나"와 `mkdir`만 안다. 걷기·충돌·취소는 공용 엔진 한 벌(file-manager-design §5) |
| R-K8 | 호스트의 삭제 | 휴지통(`trash` 크레이트를 `remote/net`에 추가 — 네트워크 크레이트가 아니다) | 원격에서 지운 것을 호스트 앞의 사람이 되살릴 수 있다. 휴지통이 없는 환경이면 오류로 끝낸다(영구 삭제로 넘어가지 않는다) |
| R-K9 | 파일 창이 사는 곳 | 뷰어 창이 아니라 **별도 문서 창**(`doc-fm-rd-<sessionId>`) | 뷰어 창은 악성 호스트의 영상을 푸는 곳이라 커맨드를 이름 목록으로 묶어 뒀다(`remote_viewer_link.rs` `REMOTE_VIEWER_WINDOW_COMMANDS` — 파일 창 열기를 더해 15개). 거기에 로컬 파일 커맨드를 열지 않는다 |
| R-K10 | 화면 없는 "파일 전용" 접속 | 만들지 않는다 | 요구가 없다. 화면 세션 하나에 얹는다 — 동시 수신 세션 1(본 설계서 §5.3)과도 안 부딪친다 |

## 4. 사용자 흐름

1. **호스트**: 따로 켤 것이 없다. 그 기기에 제어를 허용하면(기기 설정의 제어 허용 · 승인 창의 [제어 허용]) 파일도 된다.
2. **유인 승인**: 승인 창([거절] · [보기 허용] · [제어 허용], `RemoteHostApprovalDialog.tsx:153~170`)의 [제어 허용] 설명에
   "마우스·키보드 조작과 **파일 보내기·받기**"를 적는다 — 무엇을 허락하는지 누르기 전에 보이게.
3. **뷰어**: 접속 뒤 툴바의 클립보드 토글 옆(`RemoteViewerToolbar.tsx:220` 뒤)에 **파일** 버튼. 안 되면 비활성 +
   이유 툴팁("보기 전용 세션" · "원격 PC의 앱이 지원하지 않습니다"). 누르면 파일 창이 뜬다(같은 세션이면 이미 뜬 창에 포커스).
4. **세션이 끝나면** 파일 창은 "연결이 끊겼습니다"로 바뀌고 진행 중 전송은 실패로 끝난다. 탭을 닫으면 파일 창도 닫는다.
5. **호스트 쪽 표시**: 원격 패널의 진행 중 세션 줄(`RemotePanel.tsx:229`)은 그대로다(제어 = 파일 포함). 무엇이 오갔는지는 감사 파일에 남는다(§6).

## 5. 와이어

**제어 스트림에 더하는 것은 필드 둘뿐이다.**

| 메시지 | 추가 필드 | 뜻 |
|---|---|---|
| `Hello`(V→H) | `wantFiles: bool`(기본 false) | 뷰어가 파일 기능을 쓸 줄 안다 |
| `HelloAck`(H→V) | `files: bool`(기본 false) | 이 세션에서 파일이 된다 = 권한이 `Control`이고 뷰어가 `wantFiles`를 보냈다 |

**스트림 한도**: 호스트는 양방향 1개만 받게 묶여 있다(`net_endpoint.rs:26 HOST_ACCEPTS_CONTROL_STREAMS_MAX`). 파일이 허용된
연결에 한해 `HelloAck` 직전에 그 **연결의** 한도를 3으로 올린다(quinn `Connection::set_max_concurrent_bi_streams`를 iroh가
내놓는지`[가정 A1]`). 못 올리면 엔드포인트 한도를 3으로 두고, 허용 전·허용되지 않은 연결의 둘째 스트림은 받자마자 reset한다.
호스트는 `accept_bi`를 한 번만 부르던 것(`host_session.rs:115`)을 파일 허용 뒤 루프로 바꾼다.

**파일 스트림의 첫 프레임** = `[u32 LE 길이][JSON]`, 64KiB 이하, 5초 안에. `#[serde(tag = "type")]` + `Unknown` — 모르는
종류는 reset.

| `type` | 뷰어가 보내는 머리 | 그 뒤 |
|---|---|---|
| `rpc` | — | 양쪽이 `[u32][JSON]` 프레임(256KiB 이하)을 주고받는다. 세션당 1개 |
| `download` | `path` | 호스트 → `[u32][JSON { ok: { size, mtimeMs, mode? } } \| { err }]` → **날 바이트 `size`개** → FIN |
| `upload` | `dir`, `name`, `size`, `mtimeMs`, `mode?`, `overwrite` | 호스트 → `{ ok } \| { err }` → 뷰어가 날 바이트 `size`개 + FIN → 호스트가 rename 뒤 최종 `{ ok } \| { err }` |
| `zip` | `dir`, `names[]`, `zipName` | 호스트가 자기 디스크에서 `dir` 바로 아래 `names` 를 같은 폴더의 `zipName` 으로 묶는다 — 원본을 다 걸면 묶을 바이트 합, 그 뒤 진행 · 끝. 같은 이름이 있으면 `{ err: exists }`(덮어쓰지 않는다). 프레임 세부는 net 구현을 본다 |

- 날 바이트에는 조각 프레임이 없다 — 순서·흐름 제어·끝(FIN)은 QUIC 스트림이 준다. 취소는 뷰어의 reset/`stop_sending`.
- `download`: 보내는 도중 파일이 줄면 호스트가 reset(= 실패). 뷰어는 `size`를 넘는 바이트가 오면 끊는다.
- `upload`: `overwrite`가 false인데 이름이 있으면 `{ err: exists }` — 충돌 질문은 GUI의 몫이다. 받은 양이 `size`와 다르면
  `.gpv-part`를 지우고 `{ err }`.

**RPC**(요청 `{ id, op, … }` → 응답 `{ id, ok: … } | { id, err: { code, message } }`, 호스트는 순서대로 처리):

| `op` | 인자 | `ok` |
|---|---|---|
| `info` | — | `{ pathStyle, home }` |
| `roots` | — | `{ roots[] }` (Windows 드라이브 · 그 밖은 `/`) |
| `list` | `path`, `cursor?` | `{ entries[{ name, kind, size, mtimeMs? }], next? }` — 1000개씩 |
| `stat` | `path` | `{ kind, size, mtimeMs? }` (충돌 확인용) |
| `mkdir` · `rename` · `trash` | `path` / `path, newName` / `paths[]` | `{}` |

오류 코드(enum 하나, 양쪽이 같이 쓴다): `notFound` · `permissionDenied` · `exists` · `notADirectory` · `invalidPath` ·
`unsupportedPath` · `diskFull` · `tooManyEntries` · `trashUnavailable` · `io`. `message`는 본 설계서의 통지 문구와 같은 정리
(제어·양방향 제어 문자 제거 · 길이 자르기 — `peer_text.rs`)를 거쳐 텍스트로만 보인다.

## 6. 호스트 net

- **경로 검사**(순수 함수 `host_file_path_is_acceptable`, `remote/core` — `#[cfg(test)]`): 절대 경로 · NUL 없음 · 4096바이트 이하 ·
  `..` 조각 없음(정규화하지 않고 거절) · Windows는 `X:\`로 시작(UNC · `\\?\` · `\\.\` 거절 — FT4). `rename`의 `newName`과
  `upload`의 `name`은 뷰어 쪽과 **같은 함수**(`local_child_name_is_safe`)로 본다 — 이 함수는 `remote/core`에 두고 GUI도 쓴다.
- **입출력**(`host_files.rs`): `std::fs` 그대로. 심볼릭 링크는 목록에 `symlink`로 보이고 읽기는 따라간다(사용자가 읽을 수 있는
  것이면 읽힌다). 쓰기는 `create_new`로 `.gpv-part`를 만들고, 덮어쓰기는 rename 단계에서만 일어난다.
- **상한**: RPC 초당 50건(넘으면 버리지 않고 **늦춘다** — 폴더 걷기가 정상적으로 수천 건을 낸다) · 전송 스트림 1개 ·
  진행 없는 60초 · 머리 5초.
- **세션 끝**: 열린 파일 스트림 reset, 쓰던 `.gpv-part` 삭제. 세션 종료 정리의 한 항목으로 넣는다.
- **감사**: `file-audit.log`(JSON Lines, 4MiB에서 한 세대 회전 — `host_audit.rs`의 회전 코드를 쓴다). 한 줄 =
  `{ atUtcMs, viewerId, op: "download" | "upload" | "mkdir" | "rename" | "trash", path, bytes?, ok }`. `list`·`stat`은 적지 않는다.
  세션 감사 로그(`audit.log`, 1MiB)와 파일을 가른 이유: 폴더 하나에 수천 줄이라 접속 기록을 밀어낸다. `SessionStarted`에는
  `files: bool`을 더한다.
- **경로를 로그에 통째로 남기는 것**은 감사 파일뿐이다. 일반 로그에는 건수·바이트만.

## 7. 뷰어

```
파일 창(doc-fm-rd-<n>) ─ fm_* 커맨드 ─ GUI Rust(file_manager/remote_desktop.rs)
        ─ viewer_net_send_to_session(remote_viewer_link.rs:1140) ─ 로컬 프레임 ─ 뷰어 net(viewer_files.rs) ─ QUIC ─ 호스트
```

- **파일 창 열기**: 뷰어 창이 부를 수 있는 커맨드에 `remote_viewer_open_files(session_id)` 하나를 더한다(허용 목록 14 → 15,
  `tab_owned_by` 검사). Rust가 그 세션의 `files` 허용을 확인하고 문서 창을 연다.
- **`fm_*` 커맨드의 세션 검사**: 세션이 살아 있고 `files`가 허용됐는지. 창 주인 검사는 하지 않는다(파일 창은 탭의 주인이 아니다) —
  대신 `doc-fm-` 라벨 가드(file-manager-design F6)가 선다.
- **로컬 프레임 추가**(`local_frame.rs` — 이쪽 enum에는 `Unknown`이 없고 버전을 정확히 맞춘다, `:108`):
  - GUI → net: `FileRpc { id, request }` · `FileDownload { transfer_id, remote_path, local_path, overwrite }` ·
    `FileUpload { transfer_id, local_path, remote_dir, name, overwrite }` · `FileTransferCancel { transfer_id }`
  - net → GUI: `FileRpcReply { id, reply }` · `FileTransferProgress { transfer_id, bytes_done }`(초당 10건 이하) ·
    `FileTransferEnded { transfer_id, result }`
  - zip(원격 창 우클릭 "zip 으로 압축"): GUI → net `FileZip { transfer_id, remote_dir, names, zip_name }`, net → GUI
    `FileZipStarted { transfer_id, total_bytes }`(원본을 다 걸은 뒤 한 번). 그 뒤는 받기 · 보내기와 같다 — 진행 `FileTransferProgress`,
    끝 `FileTransferEnded`, 취소 `FileTransferCancel`. **전송 하나로 센다**(뷰어 net 은 세션에 받기 · 보내기 · zip 합쳐 하나만 받는다).
    취소 = 스트림 놓기. 호스트는 `.gpv-part` 에 쓰고 완성되면 rename 한다. 옛 호스트는 `zip` 스트림을 모르는 종류로 reset 하고, 뷰어 net
    은 그것을 "원격 앱이 오래됐을 수 있다"는 실패로 끝낸다. GUI 는 `fm_remote_zip_run`(file_manager/remote_zip.rs)이 전송과 같은
    창 자리 · 취소 토큰을 쓰고 소식을 파일 하나짜리 전송 이벤트로 옮긴다 — 화면에서는 전송 목록의 한 작업이다. zip 이름은 프런트가
    지금 목록과 겹치지 않게 고른다(`fmZipName`, src/lib/fm-paths.ts).
- **뷰어 net**은 받을 때 `local_path + ".gpv-part"`에 쓰고 rename, 보낼 때 `local_path`를 읽는다. 경로는 GUI가 만든 것만 쓴다 —
  호스트가 준 글자로 경로를 만들지 않는다(FT3).
- **호스트 응답에 대한 상한**(악성 호스트 기준): 목록 한 페이지 1000개 · 프레임 256KiB · 이름 255바이트 · `size`를 넘는 바이트
  거절 · RPC 응답 없는 30초.

## 8. 서비스 모드가 생길 때(지금은 구현하지 않는다)

서비스 모드(무인 접속, 본 설계서 §5.6)는 코드가 아직 없다 — net 인자는 `--host`·`--viewer`뿐이다(`net/src/lib.rs:119~138`).
그때의 규칙만 정해 둔다:

| 호스트 상태 | 파일을 만지는 주체 | 파일 기능 |
|---|---|---|
| 자식 모드(현재) · Linux · macOS 1단계 | net(사용자) | 있음 |
| Windows 서비스 모드, 사용자가 로그인해 있음 | **사용자 토큰 도우미**(net은 LocalService라 사용자 파일을 못 읽는다) | 있음 — `host_files.rs`를 도우미로 옮기고 net ↔ 도우미 로컬 프레임에 요청/응답을 더한다 |
| Windows 서비스 모드, 로그인 전(도우미가 SYSTEM) | 없음 | **없음** — SYSTEM으로는 파일을 읽지도 쓰지도 않는다(FT7) |

## 9. 바뀌는 곳

| 곳 | 무엇 |
|---|---|
| `remote/core` | `file_wire.rs`(스트림 머리·RPC·오류 코드·상한) · `file_paths.rs`(경로·이름 검사) · `wire.rs`(`wantFiles`·`files`) · `local_frame.rs` · `host_control_messages.rs`(감사 이벤트의 `files`) |
| `remote/net` | `host_files.rs` · `host_file_streams.rs`(accept 루프·한도) · `host_file_audit.rs` · `host.rs`(`HostPolicy` — 파일 허용 판정) · `host_session.rs` · `net_endpoint.rs` · `viewer_files.rs` · `viewer.rs` · `Cargo.toml`(`trash`) |
| `remote/agent` | 없음 |
| GUI Rust | `commands/remote.rs`(`remote_viewer_open_files`) · `remote_viewer_link.rs`(허용 목록 · 세션의 `files` · 응답 대기 표) · `file_manager/remote_desktop.rs` |
| TS | `ipc.ts` · `RemoteViewerToolbar.tsx`(파일 버튼) · `RemoteViewerSession.tsx` · `RemoteHostApprovalDialog.tsx`(설명 문구) · `i18n/text-remote.ts` |
| 문서 | 본 설계서 §1.2 · K9 · T11 · §5.3 표 · §8.3 표 |

구조 테스트는 그대로 지켜진다 — 메인 crate는 네트워크 크레이트 이름을 쓰지 않고(`lib.rs:2161`), 도우미에는 네트워크 크레이트가
없다(`:2187`).

## 10. 단계 · 검증

보안 경계이자 파일을 쓰고 지우는 경로다 — "큰 변경" 등급(CLAUDE.md 「검증」).

| 단계 | 내용 | 규모 |
|---|---|---|
| **R1** | core 타입·검사 함수 + 호스트 net(RPC · download · upload · 감사) + net 통합 시험 | 1일 |
| **R2** | 뷰어 net + GUI 연결 + 툴바 버튼 + 승인 창 문구 → 파일 창에서 실제로 오간다 | 1일 |
| **R3** | e2e 스위트 · prod 모드 · 본 설계서 갱신 | 반나절 |

- **cargo(순수 함수)**: `host_file_path_is_acceptable`(UNC · 장치 경로 · 상대 · `..` · NUL) · `local_child_name_is_safe` ·
  스트림 머리 길이 상한 · 오류 코드 직렬화.
- **net 통합 시험**(`net/tests/relay_session.rs` 방식 — 메모리 파이프 + 실제 QUIC, 클립보드 3건이 본보기 `:589~633`):
  임시 폴더로 목록·받기·보내기 왕복 바이트 비교 · **보기 전용 세션은 둘째 스트림을 못 연다** · `wantFiles` 없이 붙은 제어 세션도
  못 연다 · `size`보다 짧게/길게 보낸 upload가 `.gpv-part`를 남기지 않는다 · 세션 종료 시 `.gpv-part` 삭제 · 감사 줄.
- **e2e**(자기 접속 `GPV_REMOTE_E2E=1`, 스위트 74 방식): 파일 창에서 받기·보내기·폴더·충돌·취소·삭제(휴지통)를 디스크로 잰다.
  보기 전용으로 붙으면 파일 버튼이 비활성인지.
- **prod 모드**(`node tests/e2e/shard.mjs prod`): 74가 이미 prod 스위트다 — 파일 왕복 한 건을 prod 블록에 넣는다(실제 번들의
  net 실행 파일로 도는지).
- **변이 검증**(조용히 실패하는 가드 셋): 권한 판정 · UNC 거절 · 이름 검사를 각각 꺼서 해당 단언이 빨개지는지.
- **실기**(자동화 못 하는 것): 서로 다른 PC 두 대에서 1GB 파일 왕복 · 릴레이 경유 속도 · Windows ↔ Linux 이름 충돌
  (`a:b` 같은 이름이 "만들 수 없는 이름"으로 실패하는지).

## 11. 미결정 · 미실측

| # | 내용 | 권장 |
|---|---|---|
| ~~Q1~~ | 권한 모양(R-K1) | **결정됨(2026-12-03)**: 제어 세션이면 파일 포함 |
| Q2 | 범위(R-K2) | 전체 드라이브. "지정 폴더만"·"파일 전송 끄기"는 요구가 생기면 호스트 설정으로 |
| Q3 | 호스트 삭제(R-K8) | 휴지통 |
| A1 | iroh `Connection`이 연결별 스트림 한도 변경을 내놓는가 | R1 첫 한 시간. 안 되면 §5의 대안(엔드포인트 한도 3 + 즉시 reset) |
| A2 | 릴레이 경유 처리량 | R3 실기. 릴레이는 호스트 쪽 서버라 대역이 그쪽 사정이다 |
| A3 | Linux 호스트의 휴지통(`trash` 크레이트, 데스크톱 세션 없는 경우) | R1에서 확인. 안 되면 `trashUnavailable` |
| A4 | 전송 중 영상 품질 사다리의 반응(대역을 나눠 쓴다) | R3 실기. 거슬리면 파일 스트림 우선순위를 영상보다 낮춘다 |
