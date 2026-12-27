# Gitpervisor — 트러블슈팅 기록

> 디버깅에 오래 걸렸던 문제와 그 근본 원인·해결을 남긴다. "dev는 되는데 설치본만 안 된다" 류는 거의 항상 **실행 환경(환경변수)** 차이다.

- 대상 플랫폼: Linux(WebKitGTK) 중심. Windows(WebView2)는 메커니즘이 다름.

---

## 1. 임베디드 터미널 입력줄이 깨진다 — "dev는 되는데 설치본만"

### 1.1 증상

설치본(GNOME 메뉴로 실행한 `.deb`)에서 임베디드 터미널에 타이핑하면 입력 줄이 깨진다.

- 한글 입력 시 커서가 어긋나 글자가 흩어지고 큰 공백이 생김 (`테   스트 123`)
- `zsh-autosuggestions` 회색 추천(고스트)이 안 지워지고 입력과 겹침
- 영문·Space·Backspace도 한글 뒤에서 이상해짐

**결정적 단서:** `npm run tauri dev` 나 터미널에서 직접 띄운 바이너리는 **정상**인데, **GNOME 메뉴로 띄운 설치본만** 깨졌다. 같은 코드/같은 바이너리인데도.

### 1.2 근본 원인 — PTY 셸의 `TERM` 미설정

터미널 에뮬레이터는 PTY 셸에게 `TERM` 환경변수를 **직접 지정**해야 한다(자신의 에스케이프 능력을 알려주는 값). gitpervisor의 `term_open`(`src-tauri/src/commands/terminal.rs`)은 이걸 안 하고 **앱 프로세스의 `TERM`을 상속**시키고만 있었다.

| 실행 방법 | 앱이 받는 `TERM` | PTY 셸의 `TERM` | 결과 |
|---|---|---|---|
| 터미널 / `tauri dev` | `xterm-256color` (터미널이 줌) | `xterm-256color` | 정상 |
| GNOME 메뉴 / systemd | **없음** (systemd user env에 `TERM` 없음) | **빈 값** | 깨짐 |

빈 `TERM`이면 terminfo 능력 조회가 실패한다. 검증:

```sh
TERM= tput el     # clear-to-end-of-line → exit 2 (실패)
TERM= tput cuf1   # cursor-forward       → exit 2 (실패)
TERM=xterm-256color tput el   # → exit 0 (정상)
```

`zsh-autosuggestions`/`zsh-syntax-highlighting`은 매 키마다 줄을 다시 그리며 `el`(줄지움)·`cuf1`(커서이동) 같은 능력을 쓰는데, 이게 실패하니 **고스트가 안 지워지고 커서가 어긋난** 것이다.

### 1.3 해결

`term_open`에서 PTY 셸을 띄울 때 `TERM`을 명시한다:

```rust
cmd.env("TERM", "xterm-256color");
cmd.env("COLORTERM", "truecolor");
```

이제 실행 방법(터미널/메뉴)과 무관하게 셸이 올바른 `TERM`을 받는다.

### 1.4 검증

메뉴 실행을 모사(`env -i …`로 `TERM` 없이 바이너리 실행)한 뒤, 앱이 띄운 PTY 셸의 환경을 `/proc/<shell>/environ`으로 확인 → `TERM=xterm-256color`가 들어감을 확인.

### 1.5 함께 적용한 보조 수정

- **IME (`src-tauri/src/lib.rs`)**: 메뉴 실행 시 `GTK_IM_MODULE` 등이 비어 WebKitGTK 한글 조합이 깨지는 것을 `run()` 초입에서 `ibus`로 보정(비어 있을 때만).
- **한글 폰트 (`src/lib/terminal.ts`)**: xterm `fontFamily`에 고정폭 한글 폰트 `Noto Sans Mono CJK KR`를 명시. generic `monospace` 폴백이 한글을 프로포셔널 `Noto Sans CJK`로 대체해(`fc-match 'monospace:lang=ko'`로 확인) 칸이 틀어지던 문제 해소.

### 1.6 교훈

- "dev는 되는데 설치본만 이상" = 거의 항상 **런치 환경변수 차이**. 비교는 `systemctl --user show-environment`(메뉴) vs 터미널 `env`로, 실제 자식 프로세스가 받은 값은 `/proc/<pid>/environ`으로 확인한다.
- IME 깨짐(`GTK_IM_MODULE`)과 셸 렌더링 깨짐(`TERM`)은 **별개 원인**이다. 하나 고쳤다고 다른 게 같이 낫지 않는다.

---

## 2. Linux 빌드가 막히던 것들 (참고)

위 문제를 빌드하려다 만난, Linux 빌드를 막던 별개 이슈들:

- **`react-markdown`/`remark-gfm` 미설치**: `package.json`엔 있는데 `node_modules`에 없어 `tsc` 실패 → `npm install`.
- **MSSQL `AuthMethod::Integrated`(Windows 전용)**: `#[cfg(windows)]` 가드 없이 써서 Linux 컴파일 실패(`src-tauri/src/db.rs`) → cfg로 가드하고 비-Windows에선 명확한 에러 반환.
- **`libssl-dev` 부재**: `tiberius`의 `native-tls`가 openssl을 요구. Linux 빌드 머신엔 `sudo apt install libssl-dev pkg-config`가 필요(또는 `OPENSSL_*` 환경변수로 헤더·lib 경로 지정).
- **`bundle.targets`가 `nsis`(Windows)뿐**: Linux에선 `tauri build -- --bundles deb,appimage`로 타깃을 오버라이드해야 deb가 나온다.

---

## 3. macOS 임베디드 터미널에서 한글 입력이 깨진다

### 3.1 증상

macOS(`Gitpervisor.app` / `tauri dev`) 터미널 패널에서 한글을 입력하면 각 음절의 첫 자모만 남고 나머지가 사라진다.

- 입력: `이거 실행해봐`
- 화면: `ㅇ거 ㅅ해ㅎ보`

영문 입력·복사·붙여넣기·Backspace는 정상. Linux 빌드는 §1 수정 이후 멀쩡(WebKitGTK는 composition 이벤트 모델). Windows(WebView2)도 정상.

### 3.2 근본 원인 — macOS WKWebView 한글 IME 이벤트 모델

진단 인스트루먼테이션(textarea의 keydown/input/composition* 전 이벤트를 stderr로 흘림)을 박고 "이거"를 타이핑한 로그:

```
keydown key="ㅇ" kc=229
input data="ㅇ" type=insertText             ta="ㅇ"
keydown key="ㅣ" kc=229
input data="이" type=insertReplacementText  ta="이"   ← ㅇ을 통째로 "이"로 교체
keydown key="ㄱ" kc=229
input data="익" type=insertReplacementText  ta="익"   ← 이→익 (IME 추정)
keydown key="ㅓ" kc=229
input data="이" type=insertReplacementText  ta="이"   ← 익→이 (decommit)
input data="거" type=insertText             ta="이거"  ← 새 음절 거 시작
```

핵심 사실:
- **macOS WKWebView 한글 IME는 `compositionstart`/`compositionupdate`/`compositionend`를 발화하지 않는다.** 음절이 바뀔 때마다 textarea의 `input` 이벤트로 `inputType=insertReplacementText`를 흘리며 textarea 내용을 통째로 갈아끼운다.
- xterm.js의 기본 input 핸들러는 `inputType=insertText`만 `onData`로 PTY에 전달한다. `insertReplacementText`는 무시 → 새 음절의 시작(insertText)만 PTY에 도착하고, 같은 음절의 갱신(insertReplacementText)은 모두 누락.
- 결과적으로 각 "음절 세션"의 첫 자모만 PTY 입력 라인에 남는다.

WebKitGTK(Linux)와 같은 WebKit 계열이지만 IME 이벤트 모델이 다르다는 점이 함정. Linux용 `compositionend` 우회만으로는 macOS는 안 고쳐진다.

### 3.3 해결

`src/lib/terminal.ts`에서 `isMacWebKit` 분기와 textarea `input` 리스너를 추가해 `insertReplacementText`를 가로챈다. **"직전 1자 삭제(`\x7f`) + 새 데이터"** 를 PTY로 보낸다 — 셸의 readline이 `\x7f`(DEL)를 받으면 입력 라인의 직전 한 글자(한글 1음절 포함)를 지운다.

```ts
const isMacWebKit = /Mac/i.test(navigator.userAgent);

ta.addEventListener("input", (e) => {
  const ie = e as InputEvent;
  if (isMacWebKit && ie.inputType === "insertReplacementText") {
    e.stopImmediatePropagation();
    const data = ie.data ?? "";
    void invoke("term_write", { termId, data: "\x7f" + data });
  }
}, true);
```

또한 IME 조합 중 raw 자모가 xterm의 keydown 경로로 새지 않도록 `attachCustomKeyEventHandler` 초반에 다음 가드를 둔다:

```ts
if (e.isComposing || e.keyCode === 229 || e.key === "Process" || e.key === "Unidentified") {
  return false;
}
```

### 3.4 검증

같은 로그 인스트루먼테이션으로 다시 "이거 실행해봐"를 입력:

```
>>> REPLACE handler firing: data="이" sending=\x7f+이
>>> REPLACE handler firing: data="익" sending=\x7f+익
>>> REPLACE handler firing: data="이" sending=\x7f+이
>>> REPLACE handler firing: data="거" sending=\x7f+거
...
```

화면 표시: `이거 실행해봐` ✅

### 3.5 교훈

- "같은 WebKit이니 Linux용 우회가 macOS에도 통하겠지"는 함정. **WKWebView와 WebKitGTK의 IME 이벤트 표현이 다르다** — Linux는 `composition*` 이벤트, macOS는 `input` 이벤트의 `insertReplacementText`.
- IME 디버깅은 추측보다 **textarea의 모든 keydown/input/composition* 이벤트를 backend stderr로 흘려 dev 로그에서 관측**하는 게 가장 빠르다. xterm 내부의 `onData`도 같이 찍어 "어떤 글자가 PTY에 실제로 갔는지"를 함께 보면 누락 지점이 즉시 드러난다.
- 셸 readline의 `\x7f`(DEL) 한 글자 삭제는 한글 1음절도 한 단위로 삭제한다 — IME의 replacement를 "백스페이스 + 새 데이터"로 PTY에 모사할 때 활용.

### 3.6 후속: 빠르게 치면 글자가 씹힌다 (§3.3 방식의 근본 한계 → 전체 라인 미러로 재설계)

**증상**: §3.3 수정 후에도 macOS에서 **빠르게** 한글을 치면 글자가 사라진다("글자 씹힘"). 예: `어떡하냐`를 빨리 → 화면 `어떡냐`(하 누락).

**근본 원인**: §3.3의 `"\x7f"+data`는 "insertReplacementText는 **직전 1음절**을 교체한다"고 가정한다. 느리게 치면 IME가 음절마다 확정(commit)해 맞다. 그러나 빠르게 치면 IME가 확정을 미루다가, 자모를 **새 음절로 넘길 때**(하 + ㄴㅕ → 하냐)도 `insertReplacementText "냐"`로 보고한다. 그러면 코드가 무조건 붙인 `\x7f`가 **이미 확정된 앞 음절 "하"를 지운다** → `어떡하` + `\x7f냐` = `어떡냐`.

**진단 방법**: `term_write`에 발신 순번(seq)·스레드·바이트를 실어 dev stderr로 관측. 확인된 사실:
- PTY 전송은 **단일 스레드 순서 보장**(재정렬 아님) — 순서 문제 가설 기각.
- 실측 바이트: 빠른 `어떡하냐` → `어떡하` 누적 후 `\x7f냐` → 셸에 `어떡냐`. 원인 확정.
- (부수 관측) TUI(Claude Code 등)가 커서 위치를 초당 수십~수백 번 질의 → xterm이 응답(`\x1b[?..R`)을 매번 개별 `term_write`로 쏘는 홍수가 있으나, 씹힘의 직접 원인은 아님(순서 보장됨).

**해결**: 이벤트별 `\x7f` 개수를 추측하지 않는다. **캡처 단계에서 읽는 `ta.value`(= 누적된 전체 조합 라인)를 미러(`imeSent`)와 코드포인트 diff** 하여 "정확한 백스페이스 수 + 추가분"만 보낸다(`src/lib/terminal-engine.ts`의 `imeLineDelta`). `어떡하`→`어떡하냐`면 공통 접두 `[어,떡,하]`가 보존되고 `냐`만 추가(=`\x7f` 0개) → `하`가 안 지워진다. NFC 한글 1음절 = 1 코드포인트 = 셸의 1삭제 단위라 `Array.from`이 곧 음절 단위 카운트.

- 한글(비-ASCII) `insertText`/`insertReplacementText` 가로채기는 **반드시 host(조상) 캡처 리스너**로 한다. textarea에 직접 붙이면(1차 구현 실패) xterm이 자기 input 리스너를 먼저 등록해둬서 — 같은 타깃에서는 등록 순서대로 실행 — 우리 `stopImmediatePropagation`이 xterm을 못 막는다. xterm 가드(`!e.composed||!_keyDownSeen`)가 WKWebView 한글 insertText를 통과시켜 **xterm도 보내고 우리도 보내는 이중 전송**이 된다(`ㅇ`→`ㅇㅇ`, 이어 `\x7f야`→`ㅇ야`). 조상의 캡처 리스너는 타깃의 어떤 리스너보다 먼저 실행이 스펙으로 보장되므로 `stopPropagation`으로 xterm 도달을 원천 차단할 수 있고, 그래야 xterm이 textarea를 비우지 않아 `ta.value`가 조합 런 전체를 누적한다 → 전체 라인 diff 성립.
- **ASCII(영문·숫자·기호·공백)는 xterm 기본 경로에 그대로 맡긴다**(영문 회귀 위험 최소화). 단 조합 런이 끝나므로 미러를 리셋한다 — 여기서 함정: **xterm 6은 일반 ASCII `insertText`에서 textarea를 비우지 않는다**(blur/Enter/Ctrl-C에서만). `imeSent`만 비우면 `ta.value`에 직전 한글 런이 남아, 다음 한글이 그 전체를 재전송해 **중복**된다(`이거 실행`→`이거 이거 실행`). 그래서 ASCII 분기에서 `resetImeMirror()`로 `ta.value`까지 비워 diff 기준선을 맞춘다.
- 조합 런 밖에서 라인을 바꾸는 키(Enter/Backspace/방향키/Tab/단축키)와 blur에서 미러를 리셋한다. 맨 Shift 등 수식키 단독은 제외(`가+Shift+ㄱ→가까` 조합 중 미러가 지워지지 않도록). **`term.onData`에서 제어바이트를 보고 리셋하면 절대 안 된다**(1차 구현 실패 #2): onData에는 키 입력만 아니라 xterm의 **자동응답**(커서위치 `\x1b[?..R`, DA, 포커스 `\x1b[I/O`, 마우스 리포트)이 상시 흐른다 — 프롬프트(starship/p10k)·TUI가 초당 수십 회 질의한다. 여기서 리셋하면 한글 조합 도중 미러+textarea가 계속 지워져 입력이 자모 파편·중복으로 깨진다.

**교훈**:
- 이벤트 단위 `\x7f` diffing은 IME의 **음절 경계가 흔들리는 빠른 타이핑**을 못 따라간다. 정답은 **textarea 값 자체를 셸 라인의 미러로 보고 전체를 diff** 하는 것(xterm이 Chromium에서 composition 이벤트로 하는 일을, 이벤트를 안 쏘는 WKWebView에서 손으로 재현).
- 같은 요소에 나중에 등록한 리스너로는 앞선 리스너를 못 막는다(`stopImmediatePropagation` 무효 — at-target은 등록 순서). **서드파티(xterm)가 소유한 요소의 이벤트를 가로채려면 조상 캡처**가 유일하게 순서가 보장되는 방법.
- **xterm 6은 평범한 ASCII `input`에서 textarea를 비우지 않는다**(blur/Enter/Ctrl-C만). `ta.value`를 미러로 읽으려면 리셋을 직접 해야 한다.
- `term.onData`는 "사용자 키 입력"이 아니라 "터미널이 앱에 응답하는 모든 바이트"다 — 자동응답이 상시 섞이므로 여기에 상태 리셋 같은 부수효과를 걸면 안 된다.
- (미해결/후속 여지) 커서 위치 응답 홍수는 `term_write` 배치(coalesce)로 IPC를 줄일 수 있으나 별개 과제.

> 상태: macOS 실측 검증 **완료** — 빠른 한글(`어떡하냐`, `야 이제 잘 좀 하자`), 한/영 혼합(`안a녕`), 겹자음(`가까`), 느린 입력 회귀 모두 정상.

---

## 4. 터미널에서 Shift+Tab이 포커스를 다른 요소로 옮긴다 (Claude Code 모드 전환 안 됨)

### 4.1 증상

임베디드 터미널에서 **Shift+Tab**을 누르면 터미널이 받지 못하고 웹뷰 포커스가 다른 UI 요소로 튄다. 터미널에서 Claude Code를 쓸 때 Shift+Tab(권한/모드 전환)이 안 먹힌다. 일반 Tab은 정상.

### 4.2 근본 원인 (두 겹)

1. **xterm 버그**: xterm은 일반 Tab엔 `cancel=true`(preventDefault)를 걸지만 Shift+Tab(`\x1b[Z`)엔 안 건다 — 키보드 처리부 `case 9: if(shiftKey){key=ESC+"[Z"; break}`. 그래서 웹뷰 기본 포커스 이동(Shift+Tab=이전 요소)이 안 막힌다.
2. **IME 가드에 삼켜짐**: 직접 `e.key === "Tab"`으로 잡아도, WebKitGTK가 Shift+Tab의 `e.key`를 때때로 `"Unidentified"`로 보고한다. 핸들러 상단의 IME 가드(`e.key === "Unidentified"` → return false, §3 참고)가 이를 먼저 삼켜 Tab 처리가 우회된다.

### 4.3 해결

`terminal-engine.ts`의 `attachCustomKeyEventHandler`에서 Tab/Shift+Tab을 **물리 키 `e.code === "Tab"`로, IME 가드보다 먼저** 잡는다. `e.code`는 IME/`e.key` 보고값과 무관한 물리 키라 항상 `"Tab"`이다.

```ts
if (e.code === "Tab" && !e.ctrlKey && !e.altKey && !e.metaKey) {
  e.preventDefault();                       // 웹뷰 포커스 이동 차단
  void invoke("term_write", {
    termId: opts.id,
    data: e.shiftKey ? "\x1b[Z" : "\t",      // Shift+Tab→백탭, Tab→탭
  }).catch(() => {});
  return false;
}
```

### 4.4 교훈

- 키 이벤트는 `e.key`(논리값, IME에 흔들림)보다 **`e.code`(물리 키)** 가 안정적이다. 특수키/단축키는 `e.code`로 잡으면 IME·레이아웃에 안 흔들린다.
- IME 가드(`Unidentified`/`Process`/keyCode 229)는 광범위해서 Tab 같은 **비-IME 키도 삼킬 수 있다** — 비-IME 키 처리는 IME 가드 **앞**에 둔다.

---

## 5. 화면이 통째로 까맣게 먹통 — WebKitGTK + NVIDIA + 터미널 WebGL 렌더러

### 5.1 증상

앱을 한참 쓰다 보면(특히 분할로 터미널을 여러 개 띄운 상태) **창 전체가 갑자기 까맣게** 먹통된다. 입력도 안 되고 아무것도 안 그려진다.

### 5.2 근본 원인

WebKitGTK의 **웹뷰 렌더러 프로세스(WebKitWebProcess)가 크래시**한 것. 메인(Rust) 프로세스는 살아 있어 창틀은 떠 있지만 내용이 안 그려진다.

- 확인: `pstree -p <앱PID>`에 **WebKitWebProcess가 없고**(NetworkProcess만 남음), `/var/crash/..._WebKitWebProcess..._crash` 덤프가 먹통 시각에 남는다. 앱 로그·panic.log엔 안 남는다(네이티브 렌더러 크래시라 Rust 패닉 훅·JS 둘 다 못 잡는다).
- 원인: **NVIDIA 프로프라이어터리 드라이버 + WebKitGTK + WebGL**. 터미널이 GPU 가속 렌더러(`@xterm/addon-webgl`)를 쓰는데, 이 조합에서 WebGL 컨텍스트가 렌더러 프로세스를 죽인다. 분할로 터미널이 많으면 WebGL 컨텍스트가 여럿이라 더 잘 터진다(`card0`가 `simple-framebuffer`로 잡히는 등 GL 경로가 비정상인 환경에서 특히).

### 5.3 해결 (두 겹)

1. **터미널 WebGL을 WebKitGTK(Linux)에서 끈다** — `terminal-engine.ts`에서 `if (!isWebKitGtk)`로 감싸 WebView2(Windows)/WKWebView(macOS)에서만 WebGL을 켜고, WebKitGTK에서는 안정적인 기본 DOM 렌더러를 쓴다.
2. **WebKitGTK DMABUF 렌더러를 끈다** — `lib.rs`에서 GTK init 전에 `WEBKIT_DISABLE_DMABUF_RENDERER=1` 설정(NVIDIA에서 웹뷰 렌더링 안정화).

### 5.4 교훈

- WebKitGTK(Linux)의 **WebGL/하드웨어 가속 렌더링은 GPU 드라이버 조합에 매우 취약**하다 — Chromium(WebView2)에서 멀쩡한 GPU 기능이 WebKitGTK에선 렌더러를 죽인다. GPU 가속 기능은 플랫폼별로 분기하라.
- "메인은 살아있는데 화면만 까맣다" = 거의 항상 **웹뷰 렌더러 프로세스 크래시**. `pstree`로 WebKitWebProcess 생존 여부 + `/var/crash`를 먼저 본다.

---

## 6. Linux에서 터미널 붙여넣기가 완전히 안 된다 (macOS는 정상)

### 6.1 증상

우분투에서 임베디드 터미널에 붙여넣기가 **어떤 방법으로도** 안 된다 — Ctrl+V, Ctrl+Shift+V, 우클릭 메뉴의 '붙여넣기' 전부 무반응(에러도 토스트도 없음). macOS에서는 Cmd+V가 정상 동작. 유일하게 `Shift+Insert`만 동작했다(진단 단서 — 아래 참고).

### 6.2 근본 원인 — Windows 전용 `term_paste` + 전 경로 인터셉트

두 결함의 합작. 어느 한쪽만이었으면 부분적으로라도 동작했다.

1. **백엔드가 Windows 전용**: 스마트 붙여넣기(`term_paste`)가 `#[cfg(windows)]` + `clipboard-win`으로만 구현돼 있었고, `#[cfg(not(windows))]`는 **빈 문자열을 돌려주는 스텁**이었다. 프론트의 `if (text)` 가드가 빈 문자열을 걸러 무음 no-op.
2. **프론트가 모든 경로를 그리로 보냄**: `terminal-engine.ts`의 키 핸들러가 `e.ctrlKey && k === "v"`로 Ctrl+V/Ctrl+Shift+V를 **둘 다** `preventDefault()` 후 `term_paste` 경로로 보낸다. 이 preventDefault가 WebKitGTK의 네이티브 Paste 키바인딩(권한 불필요, DOM paste 이벤트 → xterm 기본 처리)까지 차단. 우클릭도 커스텀 메뉴가 네이티브 메뉴를 대체하며 같은 경로.

macOS가 "됐던" 건 우연: Cmd+V는 metaKey라 인터셉트에 안 걸리고 WKWebView 네이티브 붙여넣기가 xterm 기본 경로로 동작했다. 죽은 코드가 macOS에선 실행조차 안 됐던 것. `Shift+Insert`가 됐던 이유도 같다 — 인터셉트 안 걸리는 유일한 키라 WebKitGTK 네이티브 경로를 탔다.

참고(수정 방식 선택에 영향): JS 쪽 `navigator.clipboard.readText()`는 대안이 못 된다 — wry(WebKitGTK 백엔드)가 `permission-request` 시그널을 연결하지 않아 WebKitClipboardPermissionRequest가 **항상 자동 거부**된다(외부 앱에서 복사한 내용은 무조건 NotAllowedError).

### 6.3 해결

1. **unix `term_paste` 실구현** (`terminal.rs`): `arboard`로 이미지(스크린샷)→임시 PNG 경로, 그 외 텍스트 — Windows 스마트 붙여넣기와 동급. 반드시 **`#[tauri::command(async)]`**: 동기 커맨드는 GTK 메인루프에서 돌아, 웹뷰 자신이 클립보드 소유자일 때(X11은 소유자 응답 모델) 자기 자신을 기다리는 데드락이 된다(tauri plugins-workspace#2267과 동일 기전). 워커 스레드 + 2초 타임아웃으로 최악에도 UI가 안 매달리게 했다. arboard의 `wayland-data-control` feature는 끔 — GNOME엔 그 프로토콜이 없어 깨지는 사례(tauri#8515)가 있고 XWayland 경유 X11 경로가 안정적.
2. **붙여넣기를 `term.paste()` 경유로** (`terminal.ts`): PTY 직접 write는 bracketed paste(ESC[200~)를 우회해 멀티라인이 줄마다 즉시 실행됐다. xterm을 거치면 개행 정규화와 래핑을 xterm이 처리한다.
3. **복사 실패 무음 제거**: `writeText(...).catch(() => {})`가 실패를 삼키고 선택까지 해제해 "복사가 안 된다"로 체감됐다. 성공 시에만 선택 해제, 실패 시 토스트.
4. **e2e 왕복 검증**: 기존 검사는 `typeof === "string"`이라 빈 문자열 스텁도 통과했다. 호스트에서 클립보드를 심고(xclip/pbcopy/Set-Clipboard) 내용 일치까지 확인하도록 보강.

### 6.4 교훈

- **`#[cfg(...)]` 플랫폼 분기의 "나머지" 갈래에 스텁을 넣을 거면 컴파일 에러나 로그라도 남겨라.** 조용한 빈 값 스텁 + 프론트의 falsy 가드 + `.catch(() => {})` 3중 무음이 겹치면, 기능이 통째로 죽어 있어도 어떤 로그에도 안 남는다.
- **한 플랫폼에서만 검증한 기능이 "다른 플랫폼에서 되는 것"도 의심하라** — macOS 붙여넣기는 구현이 돼서가 아니라 인터셉트를 비껴가서 됐다. 그 우연이 리눅스 증상 파악을 늦춘다.
- e2e에서 **타입/성공 여부만 확인하는 검사는 회귀 그물이 아니다** — 내용 왕복까지 확인해야 잡힌다.

---

## 7. macOS에서 복사한 한글이 깨진다 — WKWebView 클립보드 MacRoman 이중인코딩

### 7.1 증상

macOS에서 앱 안(터미널·diff 뷰어 등)의 한글 텍스트를 복사해 붙여넣으면 깨진다:

- 복사: `❯ 이제 ios로 구현한것들을…` → 붙여넣기: `‚ùØ¬†Ïù¥Ï†ú iosÎ°ú Íµ¨ÌòÑÌïúÍ≤ÉÎì§…`

영문/숫자는 정상. Windows(WebView2)/Linux(WebKitGTK)는 정상.

### 7.2 진단 — 클립보드 실물 검사로 "복사 쪽" 확정

`pbpaste | xxd`로 클립보드 바이트를 직접 보면 UTF-8 flavor 자체에 깨진 문자열이 들어 있다:
`❯`(UTF-8 `e2 9d af`)의 각 바이트를 **MacRoman 문자로 재해석**(`‚`,`ù`,`Ø`)해 다시 UTF-8로 인코딩한 것.
즉 붙여넣기가 아니라 **복사 시점**에 깨진다. WKWebView의 클립보드 "쓰기" 계층(웹 `navigator.clipboard.writeText`,
copy 이벤트의 `clipboardData.setData`, Cmd+C 네이티브 copy 커맨드 공통)이 원인.

### 7.3 해결 — 모든 복사·붙여넣기를 네이티브 클립보드로 일원화

`tauri-plugin-clipboard-manager`(arboard 기반, UTF-8 정상)를 추가하고 WebKit 경로를 전부 우회:

1. **명시적 복사 버튼/메뉴**: `navigator.clipboard.writeText` 7곳 → 플러그인 `writeText`.
2. **터미널 Cmd+C/Cmd+V**: keydown에서 가로채 플러그인 경로로(`terminal-engine.ts`). 메뉴(Edit→복사/붙여넣기)
   경로도 host 캡처 copy/paste 리스너로 커버.
3. **앱 전역 Cmd+C**(`clipboard.ts installMacCopyInterceptor`, 두 겹):
   - 캡처: 일반 DOM 선택·진짜 textarea/input 선택은 직접 취해 preventDefault+네이티브 기록.
   - 버블: 자체 copy 핸들러를 가진 에디터(Monaco)가 `setData(전체 텍스트)+preventDefault`로 확정한 복사는
     그 최종 텍스트를 되읽어 네이티브로 **재기록**(비동기라 WebKit의 깨진 기록 뒤에 도착 → 최종 승자).
4. **붙여넣기**: macOS `term_paste`가 빈 문자열이었던 것을 플러그인 `readText` 폴백으로 해결하고,
   PTY 전송은 `term.paste()` 경유로 바꿔 bracketed paste 모드 보존(멀티라인 줄별 실행 사고 방지).

### 7.4 함정 (적대적 리뷰가 잡아준 것)

- **Monaco의 숨은 textarea를 "선택"으로 읽으면 안 된다** — 그건 잘린 접근성(스크린리더) 미러다.
  긴 선택은 중간이 `…`로 대체되고(>1000자는 앞뒤 500자만), 멀티커서는 첫 범위만 들어 있다.
  캡처 인터셉터가 이걸 읽으면 **긴 diff 복사가 조용히 잘린다**(ASCII 포함 — 원래 버그보다 악화).
  → Monaco는 캡처에서 제외하고 버블 미러 방식(에디터가 확정한 텍스트만 재기록)으로 처리.
- macOS 사용자의 실제 복사는 **Cmd+C** — Ctrl+Shift+C/우클릭만 고치면 "고쳤는데 여전히 깨진다"가 된다.
  가로채기는 keydown(preventDefault로 WebKit copy 커맨드 차단) + copy 이벤트(메뉴 경로) 양쪽 다.

### 7.5 남은 한계 (수용)

- `cut` 이벤트 미가로채기(커밋 폼에서 한글 잘라내기는 여전히 깨질 수 있음 — 드묾).
- 비터미널 입력란의 네이티브 붙여넣기(WebKit 읽기 쪽)는 미검증 — 증상 제보 시 확장.
- 전역 인터셉터는 plain text만 기록 — text/html flavor 다운그레이드(코드/디프 중심 앱이라 수용).
- 플로팅 분리로 새로 만든 xterm은 `?2004h`를 못 봐 그 창의 첫 멀티라인 붙여넣기가 비브래킷일 수 있음
  (Rust 세션별 모드 추적으로 후속 해결 가능).

### 7.6 교훈

- 클립보드 버그는 **`pbpaste | xxd`로 실물 바이트부터** 본다 — 복사/붙여넣기 어느 쪽인지 즉시 갈린다.
- UTF-8 바이트가 `Ïù¥`/`‚ùØ`처럼 보이면 = **UTF-8 → MacRoman 재해석** 시그니처.
- 서드파티 에디터(xterm/Monaco)의 숨은 textarea는 각자 의미가 다르다(xterm=IME 버퍼, Monaco=잘린 미러).
  전역 훅을 걸 땐 자체 copy 로직을 가진 컴포넌트를 반드시 제외하고, 그들의 **최종 출력만** 미러링한다.

### 7.7 후속(진짜 원인): 설치본만 복사가 깨진다 — Finder 실행 .app의 로케일 미상속

**증상**: §7.3의 플러그인 일원화 + 인터셉터(Cmd+C keydown/copy 가로채기)를 다 넣었는데도 **릴리스 .app(설치본)에서는 여전히** Cmd+C 복사가 mojibake. dev(`npm run tauri dev`)에선 정상이라 "고쳐졌다" 착각을 반복.

> 참고(막다른 길): 처음엔 "기본 메뉴 Edit>Copy의 performKeyEquivalent가 DOM 밖에서 네이티브 copy를 실행해 preventDefault로 못 막는다"고 추정해 커스텀 메뉴로 Copy/Cut을 뺐으나 — **릴리스에서 그대로 깨졌다.** 메뉴를 없애도 Cmd+C→copy:는 NSResponder 키바인딩으로 여전히 실행되고, 애초에 그 copy:가 "왜" 깨진 인코딩으로 쓰는지가 진짜 질문이었다.

**진짜 원인 — `defaultCStringEncoding` 폴백(로케일 환경변수)**:
- 실행 중인 설치본 프로세스의 환경을 `ps eww`로 확인 → **`LANG`/`LC_*`가 하나도 없었다.** Finder/Launchpad로 띄운 `.app`은 셸의 로케일을 **물려받지 못한다**(터미널에서 직접 띄울 때만 상속).
- 로케일이 비면 CoreFoundation의 `+[NSString defaultCStringEncoding]`이 UTF-8이 아니라 **MacRoman(0)으로 폴백**한다. WKWebView의 네이티브 Cmd+C(`copy:`)가 선택 텍스트를 이 인코딩으로 pasteboard에 써 한글 UTF-8 바이트가 MacRoman으로 재해석돼 이중인코딩으로 깨진다("이제" → "Ïù¥Ï†ú").
- **dev가 됐던 진짜 이유**: `npm run tauri dev`는 **터미널에서 실행**돼 셸의 `LANG=…UTF-8`를 상속 → `defaultCStringEncoding=UTF-8` → 네이티브 copy가 정확. tauri:// vs http, charset 유무가 아니라 **로케일 상속 여부**가 갈랐다. → **dev는 이 버그를 재현조차 못 하는 무효 환경.**
- **실측 확정**: 같은 릴리스 바이너리를 `LANG`/`LC_CTYPE` 없이 vs `LC_CTYPE=UTF-8`로 띄워 각각 한글 Cmd+C → `pbpaste | xxd`. 없을 때 MacRoman(`c3xx…`), 있을 때 정상 UTF-8(`ec/ed…`). 코드 한 줄 안 바꾸고 로케일만으로 갈림.
- wry/tao/arboard엔 이 변환 코드 없음(grep 확인) — 손상은 WebKit 내부이고, 그 트리거는 **프로세스 로케일**이다.

**해결(`src-tauri/src/lib.rs`, `run()` 최상단, CF/AppKit 초기화 전)**:
```rust
#[cfg(target_os = "macos")]
{
    let empty = |k: &str| std::env::var_os(k).map_or(true, |v| v.is_empty());
    if empty("LANG") && empty("LC_ALL") && empty("LC_CTYPE") {
        std::env::set_var("LC_CTYPE", "UTF-8"); // macOS Terminal 기본값과 동일. 인코딩만 보정.
    }
}
```
`LC_CTYPE`만 심어 문자 인코딩(=pasteboard 인코딩)만 UTF-8로 고정하고 날짜·숫자·메시지 로케일은 시스템 설정 그대로 둔다. (막다른 길이던 커스텀 메뉴/`copyText` 지연-belt는 되돌렸다 — 로케일 한 줄로 결정적으로 해결.)

**교훈**:
- **"dev는 되는데 설치본만 깨짐" = 거의 항상 실행 환경(환경변수) 차이** — 이 저장소만 §1(TERM), §3(GTK_IM_MODULE), §7.7(LC_CTYPE)로 **세 번째** 같은 부류다. **Finder/메뉴 실행 = 셸 환경 없음**을 항상 먼저 의심하라.
- 클립보드·pasteboard 버그는 반드시 **번들 .app로, `pbpaste | xxd`**로 검증한다. dev green은 이 클래스 버그에 아무 것도 증명 못 한다. 실행 중 프로세스의 실제 환경은 **`ps eww <pid>`**로 본다.
- "keydown에서 이미 preventDefault 하는데 여전히 동작/깨진다" = 그 동작이 **웹(DOM) 레이어의 문제가 아니라는** 강력한 단서 — 네이티브/환경 쪽을 보라.

---

## 8. 로컬 HTML 프리뷰가 스타일 없이 뜬다 — WebKit이 cross-site iframe에서 Referer를 깎는다

### 8.1 증상

파일트리에서 `.html`을 "브라우저로 열기" 하면 **HTML 텍스트는 나오는데 CSS가 하나도 안 먹은** 날것 페이지가 뜬다
(세리프 폰트, 파란 밑줄 링크). Safari에서 같은 URL을 직접 열면 **정상**. Chrome에서도 정상.

### 8.2 진단 — 재현 환경이 실제와 달라 두 번 헛짚었다

프리뷰 서버(`preview.rs`)는 최초 문서만 `?t=<토큰>`으로 인증하고, 서브리소스(`./style.css`)는 쿼리에 토큰이 없으니
**Referer에 실린 원본 URL의 쿼리**에서 토큰을 찾아 통과시키는 구조였다.

처음엔 부모를 `127.0.0.1:8931`, iframe을 `127.0.0.1:8941`로 놓고 Safari에서 재현을 시도했다 — **정상 동작해서
"iframe·sandbox·WebKit 모두 무죄"라는 틀린 결론**을 냈다. 함정은 여기다:

> **포트가 달라도 호스트가 같으면 same-site다.** `127.0.0.1:8931` ↔ `127.0.0.1:8941`은 origin은 다르지만
> same-site라 WebKit이 Referer에 **전체 URL(쿼리 포함)** 을 실어준다. 반면 앱은 부모가
> `tauri://localhost`(dev는 `localhost:*`), 프리뷰가 `127.0.0.1` — **`localhost`와 `127.0.0.1`은 브라우저에게
> 다른 호스트**라 진짜 cross-site다.

부모를 `localhost`, 콘텐츠를 `127.0.0.1`로 둔 프로브 서버를 만들어 실제 헤더를 찍으니 결론이 나왔다:

```
/design-system/styles.css
    Referer: http://127.0.0.1:8941/     ← 경로·쿼리가 잘린 origin만
    Sec-Fetch-Site: same-origin
```

**WebKit은 문서가 cross-site iframe 안에 있으면 서브리소스 Referer를 origin만 남기고 깎는다.** 쿼리가 없으니
토큰 검사가 실패 → 모든 CSS/JS가 **403** → 스타일 없는 페이지.

### 8.3 해결 — Referer의 쿼리가 아니라 **출처(origin)** 로 판정

```rust
let query_ok = has_token(query, token);                    // 최초 문서(앱이 URL로 전달)
let self_origin = format!("http://127.0.0.1:{port}/");     // 끝의 '/'까지 비교 — 접두사 위장 차단
let referer_ok = referer.starts_with(&self_origin);        // 우리가 서빙한 문서가 낸 요청
```

서브리소스·CSS `@import`·페이지 간 링크가 모두 이 규칙 하나로 통과한다. 토큰을 URL에 덧붙이던 **302 리다이렉트는
제거**했다(요청 수가 2배가 되고 원본 쿼리스트링을 훼손하던 부작용도 함께 사라짐).

위협 모델은 유지된다 — 원격 페이지는 Referer가 자기 출처라 403이고, 최초 문서는 여전히 토큰이 필요하며,
dotfile 차단·폴더 단위 스코프·유휴 종료가 노출 면적을 좁힌다. 같은 기계의 다른 프로세스는 Referer를 위조할 수
있으나 애초에 포트를 자유롭게 탐색할 수 있는 위치라 실익이 없다.

### 8.4 교훈

- **`localhost`와 `127.0.0.1`은 same-site가 아니다.** 루프백이라 같아 보여도 브라우저의 site 판정은 호스트 문자열
  기준이다. 재현 환경을 만들 때 이걸 맞추지 않으면 **버그가 그냥 사라진다**.
- **Referer는 인증 수단으로 신뢰할 수 없다.** 브라우저는 cross-site·`Referrer-Policy`·프라이버시 모드에서
  경로·쿼리를 예고 없이 깎는다. 토큰을 Referer에 실어 나르는 설계는 깨지기 쉽다.
- 세 번 추측이 빗나갔을 때 결국 답을 준 건 **헤더를 직접 찍는 프로브 서버**였다. 엔진 동작이 의심되면
  가설을 쌓지 말고 실물을 측정하라.
- Safari(WKWebView)에서 되는데 앱에서만 깨지면, 엔진이 아니라 **문서가 놓인 컨텍스트**(iframe·site 관계)를 의심하라.

---

## 9. TUI(claude 등)가 화면 좌상단에 구겨져 그려진다 — PTY 80x24 박제

### 9.1 증상

임베디드 터미널에서 `claude` 같은 TUI를 띄우면 UI가 **화면 좌상단 80x24 영역에만** 그려진다 —
프롬프트 박스 선이 약 80컬럼에서 끊기고, 상태줄이 화면 중간(24행 부근)에 떠 있으며 그 아래는 통째로 빈다.
셸 프롬프트만 쓸 때는 멀쩡해 보여서(줄 단위 출력이라) 한참 못 알아챈다. 결정적 단서: **창 크기를 한 번
바꾸면 그 터미널은 정상**이 된다(ResizeObserver → fit → term_resize가 그제야 성공).

### 9.2 근본 원인 — 첫 term_resize가 term_open을 이긴다

`term_open`(Rust)은 PTY 생성 + 셸 spawn이 **끝난 뒤에야** 세션을 레지스트리에 등록한다
(Windows ConPTY + PowerShell spawn은 수백 ms). 프론트의 xterm은 분리된 host에서 기본 80x24로 시작하고,
fit은 attach 후 다음 프레임(~16ms)에 돈다. 그래서 fit이 쏘는 첫 `term_resize`가 거의 항상 open보다
먼저 백엔드에 도착하는데, 세션이 없으니 `NOT_FOUND`로 거절되고 프론트는 `.catch(() => {})`로
조용히 삼켰다 — **재시도가 없어 PTY가 spawn 크기(80x24)로 박제**된다. ConPTY가 TUI에 알려주는
크기가 80x24이므로 TUI는 정직하게 80x24 화면을 그린 것이다.

(예전에는 커맨드가 동기라 IPC 스레드가 도착 순서대로 처리해 이 레이스가 가려져 있었다 —
`#[tauri::command(async)]` 전환으로 순서 보장이 사라진 것. term_write의 "ls → sl" 문제와 같은 뿌리다.)

### 9.3 해결 — 입력·리사이즈를 open 완료 뒤로 체이닝 (`lib/terminal-engine.ts`)

- `createTerminalImpl`이 `startCmd`(term_open/term_attach)로 **쓰기 체인을 시드**한다 — 첫 키 입력도
  같은 레이스가 가능했다.
- `term.onResize`는 자체 체인(`resizeChain`)으로 open 뒤 + **서로 순서 보장**하며 보낸다.
  term_resize도 async 커맨드라, 연속 리사이즈(경계 드래그)가 워커에서 뒤바뀌면 마지막 크기가 아니라
  이전 크기가 남는다.

검증(실측): open을 기다리지 않고 resize를 쏘면 `NOT_FOUND`로 버려지고 셸에서
`[console]::WindowWidth`가 80을 돌려줌(재현). 수정 후 UI로 연 새 터미널은 즉시 251x92(fit 결과)로 수렴.

### 9.4 교훈

- **동기 → async 커맨드 전환은 "암묵적 순서 보장"을 깨뜨린다.** 같은 세션을 향한 open/write/resize처럼
  순서가 계약인 호출은 프론트에서 명시적으로 체이닝해야 한다.
- 오류를 `.catch(() => {})`로 삼키는 자리는 **유실이 시스템 상태로 굳는 지점**이다. 삼키더라도
  "이 실패가 영구 상태를 남기는가"를 물어라 — 여기선 리사이즈 한 번의 유실이 박제로 굳었다.

---

## 10. Windows 10에서 TUI 스크롤/줄바꿈이 깨진다 — 번들 ConPTY

### 10.1 증상

Windows 10에서만 Claude Code 같은 TUI의 **출력이 스크롤백에 남지 않아 위로 올라갈 수 없다**
(휠·스크롤바 모두 안 먹는다). 창 크기를 바꾸면 이전 출력의 줄바꿈이 어긋나기도 한다.
Windows 11·Linux·macOS는 정상. 같은 앱·같은 xterm 설정인데 OS로만 갈린다.

### 10.2 원인 — OS 내장 ConPTY(conhost)의 세대 차

ConPTY는 앱이 아니라 **OS에 박혀 있다**. Windows 10의 것은 2018~2022년 세대라 Windows Terminal
1.17+/Windows 11 22H2+에 들어간 스크롤백 보존·리플로우 수정이 없다. PTY가 위로 지나간 줄을 애초에
보존하지 않으므로 프론트(xterm)로는 못 고친다. VS Code도 같은 이유로 번들 conpty.dll 옵션
(`terminal.integrated.windowsUseConptyDll`)을 뒀고, WezTerm은 항상 사이드로드한다.

### 10.3 해결 — 최신 ConPTY 사이드로드

`Microsoft.Windows.Console.ConPTY` 1.24.260710001의 `conpty.dll` + `OpenConsole.exe`를 번들하고,
**첫 PTY 생성 전에** `SetDllDirectoryW`로 그 폴더를 DLL 검색 경로에 넣는다
(`lib.rs`의 `install_bundled_conpty`). portable-pty 0.8.1이 `LoadLibraryW("conpty.dll")`를 먼저
시도하고 실패할 때만 kernel32로 폴백하므로(`win/psuedocon.rs`) 크레이트 수정이 필요 없다.
로드는 `lazy_static`이라 **프로세스당 1회** 결정된다 — 그래서 setup에서 미리 넣는다.

### 10.4 확인 — 로그 두 줄

```
[INFO] ConPTY: 번들 1.24.260710001 사용 (…\resources\conpty\x64)   ← 검색 경로 등록(시작 직후)
[INFO] ConPTY: 사이드로드 확인                                      ← 실제로 로드됨(첫 터미널 뒤)
```

`ConPTY: OS 내장 사용 (번들 없음: …)`이면 바이너리가 안 깔린 것이다(§10.5). 두 번째 줄이 없으면
DLL을 못 찾았거나 `SetDllDirectoryW`가 실패한 것 — 이때도 앱은 OS 내장으로 정상 동작한다.
`term_open` 응답의 `conpty: "bundled"|"os"` 필드로도 같은 판정을 볼 수 있다. 프로세스로도 보인다:
터미널마다 `OpenConsole.exe`가 하나 늘고(`conhost.exe`는 늘지 않는다) 닫으면 사라진다.

실측(2026-09-03, Win11 26200 dev): `term_open` 응답 `{"conpty":"bundled"}`, 터미널 0→3개에서
`OpenConsole.exe` 9→12, 닫으면 9로 복귀(`conhost.exe`는 90~104 사이 무관한 잡음), 첫 PTY 출력 23B에
`\x1b[?9001h` 포함 — 번들 ConPTY도 win32-input-mode를 켠다(`DOCS/task/33-windows-conpty-bundle.md` §9).

### 10.5 바이너리 받기 (레포에 없다)

```bash
npm run fetch-tools -- conpty              # 호스트 아키텍처만(x64 또는 arm64)
npm run fetch-tools -- conpty --all-arch   # 둘 다
```

nupkg sha256을 **고정값과 대조**하고 불일치면 중단한다. 배치 위치는
`src-tauri/resources/conpty/<arch>/`(출처·해시·갱신 절차는 그 폴더의 `README.md`).

**dev는 이 소스 폴더에서 로드한다** — 실행 중인 앱이 `target/debug`의 DLL을 잠그면 다음 빌드의
리소스 복사가 `os error 32`로 실패해 재빌드가 막히기 때문이다(`CLAUDE.md` › 개발 실행).

---

## 11. "닫기"를 눌러도 창이 안 닫힌다 — `core:window:allow-destroy` 권한 누락

### 11.1 증상

두 자리에서 확인 대화상자의 **확인 버튼이 아무 일도 하지 않았다.**

- 메인 창 X → "터미널이 실행 중입니다" → **[닫기]** → 창이 그대로 남는다
- 이미지 편집기 닫기 → "저장하지 못했습니다" → **[그래도 닫기]** → 창이 그대로 남는다

조용히 실패한다 — 토스트도, 대화상자 잔류 외의 단서도 없다. 웹뷰 콘솔에만 뜬다:

```
[unhandledrejection] window.destroy not allowed.
Permissions associated with this command: core:window:allow-destroy
```

### 11.2 근본 원인

`capabilities/default.json`이 `core:window:allow-close`만 부여하고 **`allow-destroy`를 빠뜨렸다.**
Tauri v2의 ACL은 허용 목록이라, 목록에 없는 커맨드는 호출 시 거부되고 **JS 프라미스가 reject**된다.
두 호출부 모두 `void win.destroy()`로 부르고 있어 그 reject를 아무도 잡지 않는다 → 무반응.

### 11.3 왜 `close()`로 바꾸면 안 되는가

둘 다 **`CloseRequested`를 가로챈 안에서** 부르는 호출이다:

- `App.tsx` — 백엔드가 살아있는 PTY를 보고 닫기를 막은 뒤 보낸 `app://close-requested` 핸들러
- `ImageEditor.tsx` — `onCloseRequested`에서 `e.preventDefault()` 한 뒤의 후속 처리

`close()`는 그 이벤트를 **다시 발화**시키므로 같은 확인 대화상자가 무한히 뜬다.
`destroy()`가 그 고리를 끊는 유일한 수단이라, 답은 권한을 주는 것이다.

### 11.4 해결

```json
"core:window:allow-close",
"core:window:allow-destroy",
```

부여 대상은 `default.json`의 기존 `windows` 스코프 그대로다(`main`·`float-*`·`sysmon`·
`aggregate`·`capture`·`doc-*` — 전부 우리가 만든 창이고, 외부 브라우저/팝업 webview는 애초에
이 capability를 받지 않는다).

### 11.5 교훈

**Tauri 권한 누락은 컴파일도 테스트도 통과한다.** 잘못된 권한 *식별자*는 빌드가 잡아 주지만,
**빠뜨린** 권한은 그 코드를 실제로 실행해 봐야만 드러난다. 그리고 실패가 unhandled rejection이라
화면에는 아무 것도 안 나온다 — 이 건도 다른 기능을 검증하다 로그에서 우연히 걸렸다.
창 제어·파일시스템 등 ACL이 걸린 API를 새로 쓸 때는 **그 경로를 한 번 실제로 눌러 봐야 한다.**

---

## 12. 터미널이 1분 넘게 빈 화면이다가 `os error 1920` — Store PowerShell 별칭이 옛 버전을 가리킨다

### 12.1 증상

설치본(v0.5.2)을 재시작하자 복원된 터미널이 전부 빈 화면(커서만)으로 멈췄다가, 60~80초 뒤 하나씩 빨간 줄로 바뀌었다:

```
[터미널 연결 실패] 셸 실행 실패(pwsh.exe): CreateProcessW `"C:\Users\…\AppData\Local\Microsoft\WindowsApps\pwsh.exe -NoLogo"`
in cwd `…` failed: 시스템에서 파일에 액세스할 수 없습니다. (os error 1920)
```

앱 로그(UTC): 시작 00:02:26 → 실패 00:03:29, 00:03:49(7건 동시). 같은 시각 이 PC의 다른 pwsh 사용처
(에이전트의 PowerShell 도구는 출력 없이 exit 1)도 같은 이유로 죽어 있었다 — 앱만의 문제가 아니다.

### 12.2 근본 원인 — 업데이트를 따라가지 못한 앱 실행 별칭

- Microsoft Store가 PowerShell을 7.6.5.0 → 7.6.6.0으로 자동 업데이트했다(2026-09-09 설치). 그런데
  `%LOCALAPPDATA%\Microsoft\WindowsApps\pwsh.exe`(APPEXECLINK 재분석 지점)와
  `WindowsApps\Microsoft.PowerShell_8wekyb3d8bbwe\pwsh.exe`는 **여전히 7.6.5.0 폴더를 가리켰다.**
  `Get-AppxPackage`는 7.6.6.0 / Status Ok.
- 별칭을 실행하면 AppInfo가 on-demand 복구(`RegisterByPackageFamilyName … SkipReregisterIfPackageStatusOk`,
  AppXDeploymentServer/Operational 603)를 걸고, 패키지 상태가 Ok라 재등록을 **건너뛴** 뒤 활성화에 실패한다
  (AppModel-Runtime/Admin 202 "0x69004D"). 그 사이 **CreateProcessW가 20~80초 블록**되고 1920으로 끝난다.
  실행할 때마다 반복되고 스스로 낫지 않는다(1분 간격으로 16분간 관측).
- 앱의 셸 선택(`default_shell`)은 `where pwsh`로 **파일 존재만** 봤다. 별칭 파일은 있으니 pwsh를 골랐다.
- 옛 7.6.5.0 폴더는 디스크에 남아 있었다 → "별칭 대상 파일이 있나"로도 가려지지 않는다.
- 추정 경위: 터미널의 pwsh가 늘 켜져 있어 업데이트 등록이 미뤄졌고, 별칭이 갱신되지 않은 채 재부팅됐다.
  **Store 업데이트마다 재발할 수 있는 구조**다.

판별 — 두 버전이 다르면 이 건이다(대조군: 같은 머신의 `winget.exe` 별칭은 264ms에 정상 실행):

```bash
ls -la ~/AppData/Local/Microsoft/WindowsApps/pwsh.exe      # Git Bash가 별칭 대상 경로를 보여 준다
powershell.exe -NoProfile -c "(Get-AppxPackage Microsoft.PowerShell).Version"   # 등록된 버전
```

### 12.3 앱 안에서 pwsh 7을 살릴 수 없는 이유 (실측)

- 패키지 exe 직접 실행(`C:\Program Files\WindowsApps\Microsoft.PowerShell_7.6.6.0_…\pwsh.exe`):
  icacls에 `BUILTIN\Users:(RX)`가 보여도 **40초 넘게 블록된 뒤 "액세스가 거부"**.
- 7.6.6.0을 가리키는 APPEXECLINK를 직접 만들어 실행: **60초 블록 후 1920.**

→ 앱이 할 일은 **기다리지 않고 다른 셸로 여는 것**이다.

### 12.4 해결 — `src-tauri/src/commands/terminal/shell.rs`

`term_open`의 셸 선택을 "후보를 순서대로 **사전 검사 → 시간 제한 실행**, 막히면 다음 후보"로 바꿨다.

- **후보:** 설정 셸 → PATH의 `pwsh.exe` **전부** → `%ProgramFiles%\PowerShell\*\pwsh.exe`(MSI) →
  Windows PowerShell 5.1(절대경로) → `%ComSpec%`/cmd. 패키지 설치 폴더 직접 실행은 넣지 않는다(12.3).
- **사전 검사(프로세스 없이 즉시):** 후보가 앱 실행 별칭이면 재분석 데이터(버전 3 + NUL 종료 UTF-16
  문자열 4개: 패밀리명·AUMID·대상 exe·앱 타입 — 문서화된 형식이 아니라 fsutil 덤프로 확인)를 읽고,
  대상 경로의 패키지 full name이 `GetPackagesByPackageFamily`가 돌려준 **등록 목록에 있는지** 본다.
  없으면(= 옛 버전) 실행하지 않고 건너뛴다. 이 건의 60~80초가 **0.2초 안쪽**으로 줄었다
  (`cargo test --lib terminal::shell -- --ignored` 머신 회귀 테스트: 145~192ms에 5.1 선택).
  dev 앱 실측(CDP로 `term_open` 직접 구동, 같은 깨진 상태): 첫 열기 0.73초, 8개 동시 최대 0.17초,
  UI 터미널 탭의 xterm 버퍼에 안내 줄 + 프롬프트 확인.
- **시간 제한:** 판정으로 못 잡는 고장에 대비해 후보마다 새 PTY 쌍 + 10초. 늦게 뜬 셸은 거둔다.
  PTY를 연 뒤 셸 실행에서 막힌 경우만 10분간 기억해 다음 터미널부터 기다리지 않는다(별칭 파일이 바뀌면
  즉시 재시도). 빠른 실패는 기억하지 않는다 — 긴 cwd의 os error 267처럼 셸 탓이 아닐 수 있어서다.
  마지막 후보(cmd)는 기록을 무시한다 — 터미널이 아예 안 열리는 상태는 만들지 않는다.
- **안내:** 폴백하면 그 셸이 **자기 출력으로** 첫 줄에 노란 글씨로 사유를 찍는다
  (`-NoExit -Command "Write-Host '…'"` / `cmd /K echo …`). 프론트가 xterm에 먼저 쓰면 ConPTY 시작 시퀀스의
  `ESC[2J`에 지워지고, 출력 스트림에 끼워 넣으면 ConPTY 화면 모델과 어긋나기 때문이다.
  `-EncodedCommand`는 백신이 악성 지표로 봐서 쓰지 않는다.
- 터미널마다 `where` 프로세스를 띄우던 것도 사라졌다(인프로세스 PATH 스캔).

### 12.5 OS 쪽 복구 — pwsh 7로 되돌리기 (2026-09-11 실측)

- **패키지 재등록은 안 됐다.** `Add-AppxPackage -Register "<InstallLocation>\AppxManifest.xml" -DisableDevelopmentMode`가
  300초 넘게 멈춰 강제 종료했다. 같은 시각 winget도 자기 소스 패키지를 까는 AddPackage에서 `Begin blocking for operation`
  으로 멈췄다 → **AppX 배포 서비스가 통째로 막힌 상태**였다(사용자 프로세스 중 옛 패키지 폴더를 쥔 것은 없었다).
  이 상태에서는 AppX를 거치는 복구(재등록·winget, 설정의 별칭 토글도 같은 경로로 추정)가 전부 같이 막힌다.
  재부팅이 풀어 줄 가능성이 가장 크다(미검증).
- **실제로 쓴 해결 — MSI PowerShell 7 설치.** AppX를 거치지 않는다. winget도 막혀 있어 GitHub 공식 릴리스에서 직접 받았다:

  ```bash
  gh release download v7.6.6 --repo PowerShell/PowerShell --pattern "*-win-x64.msi" --pattern "hashes.sha256"
  # hashes.sha256은 UTF-16LE다 — iconv -f UTF-16 로 풀어 SHA256을 대조하고, Get-AuthenticodeSignature로 Microsoft 서명 확인
  msiexec /i PowerShell-7.6.6-win-x64.msi /passive /norestart ADD_PATH=1 USE_MU=1 ENABLE_MU=1   # UAC 1회
  ```

  Git Bash에서 msiexec를 직접 부르면 `//l*v`처럼 `*`가 든 인자는 슬래시 변환이 안 돼 msiexec가 **사용법 창을 띄운 채 멈춘다**
  (창 제목 "Windows Installer", 로그도 안 생긴다). PowerShell의 `Start-Process -ArgumentList @(...)`로 부른다.
- 결과: `C:\Program Files\PowerShell\7\`이 **시스템 PATH**에 들어가, 사용자 PATH의 WindowsApps(Store 별칭)보다 먼저 잡힌다.
  옛 버전 앱도 **재시작하면**(새 환경) pwsh 7을 쓰고, 12.4의 수정은 PATH와 무관하게 `%ProgramFiles%\PowerShell\*`를 훑어
  재시작 전에도 찾는다(이때 안내는 `pwsh.exe [Microsoft Store] 를 열 수 없어 pwsh.exe [C:\Program Files\PowerShell\7] 로…`).
  Store 버전의 업데이트 지연·별칭 고장과 무관해져 **재발도 막힌다.**

### 12.6 교훈

- **"파일이 있다"는 "실행된다"가 아니다.** 앱 실행 별칭은 존재 검사·`where`를 통과하면서 실행만 실패한다.
  외부 프로그램을 고를 때는 실행 가능성을 판정할 신호(여기선 패키지 등록 상태)를 보거나, 시간 제한을 걸고
  실제로 띄워 봐야 한다.
- **CreateProcessW도 수십 초 막힐 수 있다.** 별칭 활성화는 AppInfo 서비스를 거친다 — 실행 호출에도 시간 제한이 필요하다.
- 셸 하나가 깨지면 앱의 **모든** 터미널이 동시에 죽는다 — 대체 경로가 항상 있어야 한다.

---

## 13. Claude Code에서 Shift+Enter·Alt+Enter로 줄바꿈이 안 된다

**증상.** 앱 터미널에서 Claude Code를 쓰는데 Shift+Enter(또는 Alt+Enter)를 누르면 줄이 바뀌는 대신
**메시지가 그대로 전송**된다. 메인 pane에서는 되는데 **플로팅 창으로 분리한 터미널에서만** 그런 경우도 있다.

**배경.** xterm.js는 기본적으로 Shift+Enter를 그냥 CR로 보낸다(Shift를 아예 안 본다) — Enter와 구분이
없다. 그래서 앱이 직접 가로채 보낸다(`terminal-engine.ts`의 커스텀 키 핸들러):

| 환경 | 나가는 바이트 |
|---|---|
| Windows + ConPTY(win32-input-mode) | `ESC [ 13;28;13;1;2;1 _` + up 레코드 (VK_RETURN, ALT 수식) |
| macOS·Linux | `ESC CR` |

Claude Code는 둘 다 줄바꿈으로 받는다(태스크 32에서 실측). **Windows에서 win32-input-mode 분기를 타지
못하면** ESC CR 폴백이 나가는데, Windows ConPTY는 그걸 분해해 버려 전송으로 읽힐 수 있다.

**확인.** 어느 경로를 타는지 그 창에서 직접 본다(디버그 빌드) — `window.__gpv.term.get(paneId).win32Input`
이 Windows면 true여야 한다. PTY로 실제 나가는 바이트는 그 터미널에서 node를 raw 모드로 띄워 키를 눌러
찍히는 값으로 본다(e2e 06이 같은 방식): CR이면 전송, ESC+CR이나 `ESC [ 13;28;…`이면 줄바꿈이다.

**원인과 수정(2026-09-16).** `win32Input`은 그 xterm이 ConPTY 시작 프리앰블(DECSET 9001)을 **직접 파싱**
했을 때만 켜졌다. 플로팅 분리·모아보기 재도킹은 살아 있는 PTY에 `term_attach`로 붙어 프리앰블을 다시
받지 못하므로 영영 false로 남았다 — 그 창에서만 줄바꿈이 죽는 이유다. 지금은 Windows에서 **참으로 시작**
한다(portable-pty가 `PSEUDOCONSOLE_WIN32_INPUT_MODE`로 무조건 연다). 감지는 보조로 남아 9001을 끄는 판이
오면 내려간다. 회귀 가드는 e2e 13(플로팅 창의 `win32Input`)과 06(PTY 실제 바이트).

**고치지 말 것.** CSI u(kitty 키보드 프로토콜)로 바꾸지 마라 — xterm.js 6에는 그 프로토콜 코드가 아예
없어 협상이 불가능하고, 요청하지 않은 클라이언트에는 시퀀스가 프롬프트에 리터럴로 찍힌다.

---

## 14. macOS에서 받은 앱이 더블클릭으로 안 열린다 — 공증 없는 번들 + 격리 속성

### 증상

릴리스 `.dmg`를 브라우저로 받아 `/Applications`에 넣고 더블클릭하면 Gatekeeper 창이 떠서 실행이 막힌다.
"우클릭 → 열기"는 macOS 15부터 우회로가 아니다. 시스템 설정 › 개인정보 보호 및 보안 › **그래도 열기**를
눌러야 한 번 열린다(2026-09-16, macOS 26.5에서 실측: 두 번 막힌 뒤 세 번째에 열림).

### 원인

- CI가 만드는 `.app`은 **번들 서명이 없다.** 실행파일에 링커가 붙인 ad-hoc 서명만 있다
  (`codesign -dv` → `flags=0x20002(adhoc,linker-signed)`, `Info.plist=not bound`, `Sealed Resources=none`).
  `spctl -a -t exec` → `rejected / source=no usable signature`.
- Chrome 등 브라우저는 받은 파일에 `com.apple.quarantine`을 붙이고, DMG에서 복사한 앱에도 그대로 이어진다.
  Gatekeeper는 **격리 속성이 있는 앱만** 첫 실행 때 검사한다.

### 해결

- **배포**: `website/public/install.sh`(`curl -fsSL https://gitpervisor.aickyway.com/install.sh | bash`).
  `curl`은 격리 속성을 붙이지 않으므로 이 경로로 설치하면 차단 창이 뜨지 않는다. `latest.json`의 `darwin-*`
  URL(자동 업데이트가 받는 것과 같은 `.app.tar.gz`)을 설치한다. 사이트는 macOS 방문자에게만 이 명령을 보여준다
  (`website/components/DownloadButtons.tsx`). 차단 창 자체를 없애는 근본 해결은
  Apple Developer ID 서명 + 공증(연 $99)이며, 아직 도입하지 않았다.
- **이미 설치한 앱**: `xattr -dr com.apple.quarantine /Applications/Gitpervisor.app`.
- 앱 내 자동 업데이트로 받은 번들은 격리 속성이 붙지 않아 이 문제가 없다.

### 진단할 때의 함정

- **터미널(iTerm/Claude Code 셸)에서 `open`으로 띄우면 차단이 재현되지 않는다.** 격리 속성을 붙인 무서명
  복사본도 그냥 실행됐다(터미널의 "개발자 도구" 예외로 추정, 미확인).
- **셸에서 차단을 재현하려면 launchd 작업으로 띄운다.** `ProgramArguments=[/usr/bin/open, <앱>]`,
  `RunAtLoad=true`, `KeepAlive=false` plist를 `launchctl bootstrap gui/$(id -u) <plist>` → 끝나면 `bootout`.
  Finder 더블클릭과 같은 판정을 받는다(2026-09-17 실측: 격리 속성 있는 더미 앱 → 차단 창, `main()` 미실행 /
  curl로 받은 같은 앱 → 차단 없이 실행). 실제 앱 대신 **다른 bundle id의 더미 앱**으로 시험하라 —
  같은 identifier로 띄우면 위의 `session.json` 공유 문제가 난다. 대조군을 띄우면 화면에 차단 창이 하나 남는다. 판정은 사용자가 실행을 시도한 시각의
  `/usr/bin/log show --predicate 'process == "CoreServicesUIAgent"'`에서 `present code-evaluation prompt`로 확인한다.
- **zsh에 `log` 별칭이 있어 `log show`가 조용히 실패한다**(`too many arguments`). 반드시 `/usr/bin/log`.
- **Claude Code 샌드박스에서는 `pgrep`이 실행 중인 앱을 못 찾는다.** `ps -Axo pid,comm | grep Gitpervisor`를 쓴다.
  `pgrep`만 믿고 "안 떠 있다"고 판단해 같은 identifier의 복사본을 띄우면, 실행 중인 설치본과
  `session.json`을 공유해 세션 기록이 덮인다(이 조사 중 실제로 한 번 그랬다).

---

## 15. Claude Code에서 타자가 몰아서 찍힌다 — statusline `refreshInterval` (Windows)

### 증상

터미널 안의 Claude Code 입력줄에 한글을 치면, 조합 중인 한 글자만 보이다가 그 앞에 친 글자들이 1~3초 뒤
한꺼번에 찍힌다. 조합 중인 글자는 xterm이 직접 그리고, 확정된 글자는 Claude가 다시 그려 줘야 보이기 때문이다.
같은 앱의 pwsh 탭은 멀쩡하다.

### 원인 — 앱이 아니다

`~/.claude/settings.json`의 `statusLine.refreshInterval`이다. 이 값이 있으면 Claude Code가 그 주기마다 statusline
명령을 새로 띄운다(Windows: `bash.exe` → 명령 → `taskkill.exe`). 그렇게 띄우는 동안에는 키 입력을 처리하지 못한다.
**명령 내용과는 무관하다** — `echo x`로 바꿔도 똑같이 멈췄다.

2026-10-06 실측. Gitpervisor 없이 pywinpty ConPTY로 Claude를 띄우고 120초 동안 한글을 쳤다. 입력한 글자가 출력에
나타나기까지 걸린 시간이다.

| 조건 | p50 | 최대 | 5초 안에 안 찍힌 키 |
|---|---|---|---|
| `refreshInterval: 3` | 2957ms | 4983ms | 224/425 |
| 주기 갱신 끔 | 4ms | 60ms | 0 |
| `echo x`를 3초마다 | 2241ms | 4965ms | 250/425 |
| pwsh(대조군) | 4ms | 22ms | 0 |

실사용 세션은 이보다 덜하다(평소 10~40ms, 가끔 1~2초). 다만 대기 중인 claude.exe 6개가 각각 분당 약 20번
`taskkill`을 띄우고, 분당 2~5번 0.5~0.9초씩 CPU 한 코어를 채우고 있었다.

### 해결

`statusLine`에서 `refreshInterval` 키를 뺀다. statusline은 메시지가 오갈 때마다 계속 갱신되고, 시계성 값
(리셋 카운트다운 같은 것)만 덜 자주 바뀐다. 떠 있는 세션에도 재시작 없이 바로 반영된다(키를 뺀 뒤 `taskkill` 0회).

### 진단할 때

- **설치본 `Gitpervisor.log`의 `[term-perf]` 줄부터 본다**(읽는 법: `DOCS/task/69-terminal-lag-fixes-and-perf-log.md` §5).
  이 경우는 `write_p50`이 4ms이고 `lag`·`long`이 낮은데 `arrive_p90`이 `echo_p90`만큼 컸다. 앱은 키를 바로 보내고
  출력을 바로 그렸는데, PTY 안의 프로그램이 출력을 늦게 냈다는 뜻이다.
- 같은 앱의 **새 pwsh 탭에서 타자가 멀쩡하면** 앱 전송로가 아니라 터미널 안 프로그램 쪽이다.
- **Claude를 원시 PTY 하네스로 띄웠다 죽이지 마라.** 하네스가 터미널 질의(DA1·XTVERSION·DECRQM 등)에 다 답하지
  못하면 fullscreen 렌더러 시동이 "실패"로 쳐진다. 두 번이면 `~/.claude.json`에 `fullscreenAutoDisabled`가 남아
  **그 머신의 모든 Claude 세션이 classic 렌더러로 떨어진다.** 되돌리려면 `/tui fullscreen`을 실행하거나 그 키를
  지운다. 굳이 재야 하면 `--settings '{"tui":"default"}'`로 띄운다.

---

## 16. macOS에서 앱이 안 뜬다·업데이트 뒤 먹통 — 외장 디스크 I/O 정지로 이전 프로세스가 종료를 못 끝낸다

### 증상

2026-11-05, macOS 26.5에서 겪었다.
- 독·Finder·`open -a`로 실행해도 창이 안 뜬다. 실행파일을 직접 돌리면 **출력 없이 곧바로 `exit 0`**이고,
  `Gitpervisor.log`에도 새 줄이 한 줄도 남지 않는다.
- 앱 내 "업데이트"를 누르면 새 버전 설치까지는 되는데(`Info.plist` 버전은 올라감) 재시작한 앱이 뜨지 않는다.

### 원인

- 외장 USB 디스크(`/Volumes/GreatPhotos`, HFS)가 응답을 멈췄다. 그 볼륨에 `ls`만 해도 영구히 멈췄다.
  이 정지가 `fseventsd`·`mds`·`filecoordinationd`·`backupd`·`photolibraryd`까지 커널 대기(`U`)에 묶었다.
- Gitpervisor는 그 볼륨을 쓰지 않는다(로그·설정에 `/Volumes/` 없음). 그런데도 종료할 때 정리 로그
  (`[shutdown] 자식 정리 완료`)와 `session.json`의 `cleanExit: true`까지 다 남긴 뒤, **프로세스가 `E`(종료 중)
  상태로 남았다.** 스레드는 0개이고 `kill -9`도 듣지 않는다. 파일 감시가 `fseventsd`를 거치므로 그쪽에 걸린
  것으로 추정한다(직접 확인하지 못했다).
- 단일 인스턴스 플러그인의 소켓 `/tmp/com_greathoon_gitpervisor_si.sock`은 그 `E` 프로세스가 계속 쥐고 있다.
  새로 띄운 앱은 이 소켓에 **접속이 되므로** 실행을 넘기고 `exit 0` 한다. 이게 "조용히 안 뜸"의 정체다.
- 업데이트 재시작은 이전 앱이 새 앱을 자식으로 띄우고 종료하는 방식이다. 그래서 이전 앱이 `E`, 새 앱이 그 자식으로
  `U`에 묶였다.

### 진단

```bash
ps -axo pid,ppid,stat,lstart,command | grep -i "[g]itpervisor"     # E 또는 U 가 남아 있나
ps -axo pid,ppid,stat,command | awk '$3 ~ /E|U/'                    # 시스템 프로세스도 같이 묶였나
mount | grep /Volumes                                                 # 외장 볼륨 후보
```

- Gitpervisor 말고도 `fseventsd`·`mds` 같은 시스템 프로세스가 `U`면 **앱 문제가 아니라 시스템 I/O 정지**다.
- 의심 볼륨을 `ls`로 찌를 때는 **백그라운드로** 돌린다. 커널 대기에 빠지면 `perl -e 'alarm N'`·`timeout`으로도
  못 끊고, 그 셸까지 같이 멈춘다.
- 시스템 로그에는 아무것도 안 남았다(`/usr/bin/log show`로 시각 범위 검색 → 해당 PID 줄 없음).

### 해결

- **급할 때(앱만 띄우기)**: `rm /tmp/com_greathoon_gitpervisor_si.sock` 뒤 다시 실행한다. 이전 프로세스는 이미
  정리와 `cleanExit` 기록을 마쳤으므로 설정 파일을 더 건드리지 않는다. 단, I/O 정지가 계속되면 새 앱도 다시
  `E`로 남을 수 있다(실제로 그랬다).
- **근본**: 외장 디스크를 뽑았다가 다시 꽂는다. 안 풀리면 재부팅한다(`launchd`까지 묶였으면 강제 전원 종료가 필요할
  수 있다). 다시 켠 뒤 디스크 유틸리티로 그 볼륨을 응급 처치한다.
- **재발 방지(디스크 쪽)**: 허브 대신 본체 포트에 직접 연결한다. 시스템 설정 › 에너지의
  "가능한 경우 하드 디스크를 잠자기 상태로 두기"를 끈다.

### 앱을 고치지 않은 이유

"소켓 주인이 `E`면 새 실행이 소켓을 가져간다"는 보완을 검토했지만 넣지 않았다.
- 그 상황이면 시스템 I/O가 이미 걸려 있어서 새 앱도 시작 단계에서 묶인다. 효과가 거의 없다.
- 판정이 한 번이라도 틀리면 앱 두 개가 동시에 돌아, `projects.json`·`settings.json`을 서로 통째로 덮어쓴다
  (`CLAUDE.md` "개발 실행"). 단일 인스턴스가 막아 주는 데이터 유실을 드문 장애 때문에 풀 이유가 없다.

디스크를 정리한 뒤에도 앱을 끌 때마다 `E`로 남는다면 그때는 앱 종료 경로(`shutdown_children`, 파일 감시 해제)를
다시 본다.

---

## 17. 메모 이미지가 안 들어간다 — "note_image_put: 이미지 바이트(raw 본문)가 필요합니다"

### 증상

2026-11-27 설치본(v0.17.0). 메모장에 이미지를 붙여 넣으면 토스트에
`이미지를 넣지 못했습니다(<uuid>): note_image_put: 이미지 바이트(raw 본문)가 필요합니다`가 뜨고 자리표시만 남는다.
한 번 이렇게 되면 **그 창을 닫거나 새로 고칠 때까지** 계속 실패한다. 같은 원인으로 PDF 저장(`write_file_raw`)과
파일 트리로 끌어 놓기(`tree_import_chunk`)도 `raw 본문이 필요합니다`로 실패한다.

### 원인 — Tauri 의 IPC 폴백이 바이트를 JSON 숫자 배열로 바꾼다

- Tauri 가 창에 주입하는 `scripts/ipc-protocol.js`(tauri 2.11.2)는 IPC 를 커스텀 프로토콜(fetch `http://ipc.localhost/<cmd>`)로
  보낸다. 그 fetch 가 **한 번이라도** 거절되면 `customProtocolIpcFailed = true` 로 굳고, 그 창의 이후 IPC 는 전부
  `window.ipc.postMessage` 로 간다. 되돌리는 길은 페이지 새로 고침뿐이다.
- 그 경로는 페이로드를 `JSON.stringify` 하면서 `Uint8Array` 를 `Array.from` 으로 바꾼다(`process-ipc-message-fn.js`).
  Rust 에는 `InvokeBody::Raw` 가 아니라 `InvokeBody::Json([..숫자..])` 로 도착한다. 헤더(`x-gpv-note-image-id`)는
  `options.headers` 로 그대로 온다(`src/ipc/protocol.rs` `handle_ipc_message`).
- `note_image_put`·`write_file_raw`·`tree_import_chunk` 가 `let InvokeBody::Raw(body) = request.body() else { 오류 }` 로
  Raw 만 받고 있었다 → 폴백 창에서는 늘 오류.
- 반대 방향도 바뀐다: 폴백 창(`customProtocolIpcBlocked`)에서는 `ipc::Response` 의 raw 바이트가 ArrayBuffer 가 아니라
  JSON 숫자 배열로 돌아온다(`note_image_get`·`read_file_raw`·`font_read_raw`).
- fetch 가 왜 한 번 거절됐는지는 **확인하지 못했다.** Tauri 는 그 이유를 `console.warn("IPC custom protocol failed, …")`
  로만 남기는데, 당시에는 웹뷰 콘솔이 로그 파일로 가지 않았다(설치본 로그에 흔적 없음). 오래 켜 둔 창에서 웹뷰
  네트워크 서비스가 재시작되는 경우 등이 후보다.
- 실측으로 **배제한 것**(2026-11-27, 격리 디버그 앱): 본문 크기(0.5~7.9MB 전부 정상), 8MB 상한 초과로 Rust 가 거절한 호출,
  200KB 30건 동시 호출, CDP 의 오프라인 에뮬레이션(`Network.emulateNetworkConditions offline`) — 어느 것도 창을 폴백으로
  굳히지 않았다. **재현되는 것**: `window.fetch` 가 한 번 거절되면 즉시 굳는다(`ipc.localhost` 요청을 일부러 거절해 확인),
  그리고 요청이 날아가는 중에 페이지가 이동·새로 고침되면 `TypeError: Failed to fetch` 로 같은 경고가 찍힌다(그 창은
  어차피 사라지므로 무해). 폴백 상태에서 이미지 넣기·읽기(1MB 포함)가 되는 것까지 그 앱에서 확인했다.

### 해결

- raw 본문은 `commands/raw_file.rs` 의 `request_body_bytes` 한 곳에서만 꺼낸다 — `Raw` 는 그대로, `Json` 이 0..=255 정수
  배열이면 바이트로 받고, 그 밖은 거절. 세 커맨드를 전부 이 헬퍼로 보냈다. 폴백 형태를 처음 받으면 `[ipc] raw body
  arrived as a JSON number array` 경고를 한 번 남긴다.
- raw 응답은 `src/lib/ipc.ts` 의 `rawResponseBytes` 가 숫자 배열이면 ArrayBuffer 로 바꾼다.
- 웹뷰의 Tauri 경고 한 줄을 로그 파일로 보낸다(`src/lib/logging.ts`, `[ipc-fallback] <창 주소> IPC custom protocol failed …`).
  다음에 재현되면 이 줄의 시각·사유부터 본다(로그 시각은 UTC).

### 재발 방지

- `raw_file.rs` 의 `request_body_bytes_accepts_raw_and_postmessage_byte_arrays_only`(형태별 수락·거절)와
  `raw_body_goes_through_request_body_bytes`(소스를 훑어 헬퍼 밖에서 `InvokeBody` 의 바이트 변형을 직접 매칭하는
  코드가 없음을 단언). 새로 raw 본문 커맨드를 만들 때 Raw 를 직접 매칭하면 이 테스트가 빨개진다.

### 당장 우회

그 창을 닫았다 열거나(모아보기·문서 창) 앱을 다시 시작한다 — 새 페이지는 커스텀 프로토콜부터 다시 쓴다.

---

## 18. dev 앱 첫 화면이 2분쯤 비어 있다 · e2e 가 "프론트 로드: 120초 안에 준비되지 않음" — Tailwind 가 `src-tauri/target` 을 훑는다

### 증상

2026-11-27. `npm run dev:app`·e2e 샤드 앱이 뜨긴 하는데 창이 1~2분 비어 있다(`about:blank`, `window.__gpv` 없음). e2e 는
`샤드 N 앱 프론트 로드: 120초 안에 준비되지 않음` 으로 죽거나, 늦게 뜬 샤드에서 훅을 쓰는 스위트가 무더기로 건너뛴다
(`앱 dev 훅이 덜 떴다 — {"gpv":false,"monaco":false}`). vite 를 켠 지 몇 분 지난 뒤에 띄운 앱은 멀쩡해서 간헐로 보인다.

### 원인

- vite 를 **새로 띄운 직후** `src/styles.css`(Tailwind v4) 변환 한 번이 100~130초 걸리고, 동기 작업이라 그동안 vite 가
  다른 요청(`/`·모듈)에도 답하지 못한다. `vite --debug` 로그의 `vite:transform 102447ms /src/styles.css` 가 그것이다.
- 시간을 쓰는 곳은 클래스 스캔이 아니라 **감시용 폴더 목록 단계**(`@tailwindcss/oxide` 의 `scanner.globs`)다. 기본값(저장소
  루트 자동 탐지)에서는 이 단계가 `.gitignore` 로 빠진 폴더까지 구조를 훑는다. `src-tauri/target` 이 181GB(항목 수십만 개,
  exFAT)로 불어난 날 133,553ms 가 됐다. 같은 스캐너의 `scan()` 은 0.5초다.

### 해결

- `src/styles.css` 를 `@import "tailwindcss" source("./");` 로 — 탐지 기준을 `src` 로 못 박는다. `scanner.globs` 133,553ms → 39ms,
  콜드 vite 의 `styles.css` 응답 102초 → 1.3초. Tailwind 클래스는 `src` 안에서만 쓴다(index.html·Rust 에는 없다). **`src` 밖에
  클래스를 쓰는 파일을 번들에 넣게 되면 `@source` 로 그 경로를 더해야 한다** — 안 그러면 그 클래스의 CSS 가 안 만들어진다.

### 다시 느려지면

1. 콜드 vite 에 직접 물어 잰다: `curl -s -o /dev/null -w "%{time_total}s" http://localhost:39090/src/styles.css`.
2. 수 초를 넘으면 `node node_modules/vite/bin/vite.js --port 39111 --strictPort --debug` 로그에서 `vite:transform` 이 큰 줄을 찾는다.
3. `src-tauri/target` 크기도 본다 — 타깃 폴더(`e2e-prod`·`claude-test`·교차 타깃·`debug/incremental` 100여 개)가 쌓여 181GB 였다.
   리소스 모니터 › 디스크의 우클릭 "영구 삭제…"(v0.17.0 이후)나 `cargo clean` 으로 비운다(다음 빌드는 처음부터).

---

## 19. 창이 10~40초 "응답 없음"이 됐다가 스스로 풀린다 — 메인 스레드가 로그 쓰기 줄에 섰다 (Windows 설치본 v0.23.0)

### 증상

- 모아보기·메인 창 제목에 "(응답 없음)"이 붙고 흐려졌다가 11~35초 뒤 풀린다. 앱은 죽지 않는다. 2026-12-08 하루 11번.
- 같은 시각 웹뷰는 멀쩡하다(`[term-perf] … lag_max=4`). 원격 화면을 보고 있으면 그 그림도 20~40초 멈췄다 몰아서 나온다.
- 로그에 `[ui-stall] 메인 스레드 10초 무응답` 이 남지만, 같이 남은 덤프의 메인 스레드는 맨 위 `GetMessageW` 에서 한가하다.

### 원인

- 로그 플러그인의 `log` 커맨드는 동기라, 웹뷰가 보낸 로그(`[term-perf]` 등)를 **메인 스레드가 직접 파일에 썼다.**
- 플러그인(fern)은 출력마다 뮤텍스 하나로 모든 스레드의 쓰기를 줄 세운다. 맨 앞 스레드의 파일 쓰기가 10~40초 막히면 뒤가 전부 선다.
- 감시 스레드도 덤프보다 로그를 먼저 쓰다 같은 줄에 서서, 덤프가 **풀린 뒤에** 찍혔다 — 그래서 덤프가 한가해 보였다.
- 맨 앞 쓰기가 막히는 것은 Windows 의 쓰기 캐시 한도다(같은 날 실측). 누가 2~6GB 를 몰아 쓰면 `\Cache\Dirty Pages` 가
  `\Cache\Dirty Page Threshold`(이 PC ≈ 0.94GB)를 넘고, 한도 아래로 내려갈 때까지 **모든 프로그램의 버퍼 쓰기**가 선다.
  그동안 C: 는 유휴 0% 로 90~110MB/s 만 받아(풀린 직후 560~1,080MB/s) 5~33초가 걸렸다. 디스크 오류는 아니다.
- 몰아 쓴 쪽: 그날 멈춤 26번 중 20번이 Hyper-V 시험 VM(`C:\gpv-vm`)의 저장 · 복원 · 병합 · 켜짐 · 꺼짐 ±30초 안이었다(아무 순간이나 찍으면 32%).
  한 번은 6.25GB ISO 복사(`scripts/update-test/vm-create.ps1`)로 프로세스까지 잡혔다. 나머지 6번은 미확인.

### 확인하는 법 (고치기 전 판)

- 로그 파일의 **줄 순서**를 본다. 앞선 시각의 줄이 더 늦은 시각의 줄 뒤에 적혀 있으면 그 스레드는 로거 안에서 기다린 것이다
  (시각은 호출 때 찍히고 쓰기는 나중이었다).
- 멈춤 감지 10~11초 전 마지막 줄이 `[webview…]` 줄이면 이 유형이다.
- `덤프를 남긴다` 줄과 `덤프 <경로>` 줄 사이가 몇 초씩 벌어져 있으면 그 덤프는 풀린 뒤의 것이다.

### 해결

- 로그는 대기열에 넣기만 하고 파일 쓰기는 `log-writer` 스레드 하나가 한다(`src-tauri/src/log_queue.rs`). 어떤 스레드도 로그 때문에 서지 않는다.
- 감시 스레드는 멈춤 줄이 내려가기를 300ms 만 기다리고 덤프한다. 덤프 보관은 3 → 10개.
- 대가: 강제 종료 순간 대기열에 남은 줄은 사라진다(패닉은 `panic.log` 에 따로 남는다).

### 다시 보이면 (고친 판)

1. 로그에서 `[log-queue] 로그 쓰기 한 번에 N초 걸렸다` 를 찾는다 — 파일 쓰기가 언제 얼마나 막혔는지가 여기 남는다. 이 줄만 있고
   `[ui-stall]` 이 없으면 고친 대로 동작한 것이다(쓰기는 막혔지만 화면은 안 멈췄다).
2. `[ui-stall]` 이 또 남으면 로그가 아닌 다른 원인이다. `logs/ui-stall/*.dmp` 의 메인 스레드 스택부터 본다 — 이제 덤프는 멈춘 동안 찍힌다.
3. `[log-queue] N줄을 버렸다` 는 로그 폭주로 대기열(8192줄)이 찬 것이다.
4. 누가 몰아 쓰는지는 성능 모니터의 `\Cache\Dirty Pages` 가 한도를 넘는 순간, 작업 관리자 › 세부 정보의 "I/O 쓰기 바이트"가
   급히 느는 프로세스로 찾는다. Hyper-V 이벤트 로그(Worker-Admin 18510 저장 · 18596 복원)의 시각과도 맞춰 본다.

---

## 20. Ubuntu(GNOME Wayland)에서 앱이 흔적 없이 끝난다 — 원인 미확정

### 증상

- 창이 사라지고 프로세스가 없다. 다음 실행에 "지난번에 비정상 종료됐습니다 — 원인을 알 수 없습니다"가 뜬다.
- 2026-12-08 Ubuntu 24.04.5 Desktop(Hyper-V VM · Wayland 세션)에서 3번: 20분 쓰던 중 1번(v0.23.0, 밖에서 `wl-copy` 로 클립보드를
  바꾼 순간), 패키지를 다시 깐 직후 첫 실행이 **뜬 지 1~2초 만에** 2번(HEAD 빌드). Xorg 세션에서는 못 봤다(짧게만 봤다).

### 확인한 것

- 치명 신호가 아니다: apport 가 켜져 있고 시험 삼아 `kill -ABRT` 한 프로세스는 `/var/log/apport.log` 에 남는데, 앱은 한 줄도 없다.
  커널 로그에 segfault · OOM · AppArmor 거부도 없다. systemd-oomd 기록도 없다.
- 밖에서 멈춘 것이 아니다: 저널에 그 scope 의 `Stopping` 줄 없이 `Consumed … CPU time` 만 있다(안의 프로세스가 스스로 다 끝났다).
- 앱의 종료 경로를 타지 않았다: `session.json` 이 `cleanExit: false`, 로그에 `[health] 종료 신호 수신` 이 없다.
  stderr(저널)에도 GTK · Xlib 의 종료 문구가 없다. 마지막 로그 줄은 평소 시작 로그 그대로다(대기열에 남은 줄은 사라질 수 있다 — 19번).
- 재현: 같은 세션에서 종료 → 실행 3번, 새 세션 직후 실행 3번, 재설치 직후 실행 15번(그중 10번은 아래 추적기를 켠 채) 모두 정상.

### 다시 보이면

누가 `exit` 를 부르는지, 누가 신호를 보내는지를 잡는다(`sudo apt install bpftrace`, 앱을 띄우기 **전에** 켜 둔다):

```
sudo bpftrace --unsafe -e '
tracepoint:sched:sched_process_exec /str(args->filename) == "/usr/bin/gitpervisor"/ { @app[pid] = 1; }
tracepoint:signal:signal_generate /args->sig == 9 || args->sig == 15 || args->sig == 1 || args->sig == 13/
  { printf("%s SIGNAL %d -> %s(%d) by %s(%d)\n", strftime("%H:%M:%S", nsecs), args->sig, args->comm, args->pid, comm, pid); }
uprobe:/lib/x86_64-linux-gnu/libc.so.6:exit, uprobe:/lib/x86_64-linux-gnu/libc.so.6:_exit /@app[pid]/
  { printf("%s %s(%d) pid %d thread %s\n%s\n", strftime("%H:%M:%S", nsecs), probe, arg0, pid, comm, ustack(perf, 40)); signal("SIGSTOP"); }'
```

`exit` 에 들어선 프로세스는 SIGSTOP 으로 멈춰 두므로 스택 · `/proc/<pid>/maps` 를 그대로 읽을 수 있다(릴리스 바이너리는 심볼이 없어
모듈 + 오프셋으로 나온다). 두 번째 인스턴스가 single-instance 로 끝나는 것(`exit(0)`, 메인 스레드)도 여기 잡히니 부모가 누구인지부터 본다.
이 추적기를 켠 동안에는 앱을 평소처럼 끄면 그 `exit` 도 붙잡힌다 — `pkill -KILL -x gitpervisor` 로 끈다.

---

## 21. 로그아웃 상태 · 재부팅 직후에 원격 접속이 안 된다 (Windows — "로그아웃 상태에서도 접속")

설계 `DOCS/remote-logon-screen-design.md`. 아무도 로그인하지 않은 로그인 화면은 앱이 아니라 서비스 `GitpervisorRemoteLogon`(SYSTEM ·
`gitpervisor-remote-agent.exe --logon-service`)이 받는다. 사용자가 로그인해 있고 앱이 떠 있으면 서비스는 쉬고 앱이 받는다(임대).

### 21.1 먼저 볼 것 — 차례대로

1. **설정 › 원격의 "로그아웃 상태에서도 접속" 줄.** 노란 안내가 있으면 그 버튼(승격 한 번)으로 푼다.
   - "업데이트 설치가 끝까지 가지 못해 … 꺼진 채 남았습니다" — 설치 훅이 서비스를 `DISABLED` 로 바꾼 뒤 설치가 끝까지 가지 못했다. 앱 시작 때도
     같은 문구의 알림이 한 번 뜬다. [다시 맞추기]가 시작 유형 · 실패 동작을 되돌리고 서비스를 띄운다.
   - "설정이 비어 있습니다" · "지금의 기기 목록 · 릴레이와 다릅니다" — 서비스 사본이 없거나 저장소 검사에 걸렸다(아래 `storeRejected`). [다시 맞추기].
   - 기기 줄의 스위치는 "승인 없이 바로 접속" + "조작 허용"인 기기에서만 켜진다.
2. **서비스 상태** — 관리자 아닌 터미널에서도 된다:
   ```
   sc query GitpervisorRemoteLogon
   sc qc GitpervisorRemoteLogon      # START_TYPE 이 AUTO_START 인지, BINARY_PATH_NAME 이 Program Files 아래 도우미인지
   ```
   `1060`(없음)이면 켠 적이 없거나 지워졌다 — 설정에서 기기 스위치를 다시 켠다. `STOPPED` 이고 `DISABLED` 면 1의 첫 경우다.
3. **서비스 로그 · 감사 기록**(관리자 권한으로만 읽힌다 — 저장소는 SYSTEM · Administrators 전용이고 `audit.log` 만 주인에게 읽기를 준다):
   ```
   C:\ProgramData\Gitpervisor\remote-logon\service.log   # 판정 · net · 도우미 기동 · 캡쳐 실패의 사람이 읽는 줄
   C:\ProgramData\Gitpervisor\remote-logon\audit.log     # 접속 · 받기 시작/멈춤 · 인계 · 잠금 · 저장소 검사 실패(JSON Lines)
   ```
   - `storeRejected` — 저장소(폴더 · 파일 · 회수 대기열)가 검사(소유자 · DACL · 리파스 · 크기)에 걸려 서비스가 **받지 않는다**. 0.95.6 이전에 켠
     PC 는 대기열 · `audit.log` 의 DACL 에 SYSTEM 이 없어 여기에 걸린다. 설정의 [다시 맞추기]가 걸린 것을 옆 이름으로 옮기고 새로 만든다
     (지우지 않는다 — 옮긴 폴더는 확인 뒤 손으로 지운다).
   - `busy` — 이미 다른 뷰어가 로그인 화면 세션을 쓰고 있다(새 접속은 거절된다).
   - 화면이 안 오고 `captureFailed` 가 보이면: 꺼진 모니터는 도우미가 첫 프레임 없이 끝난 캡쳐를 세기 전에 화면을 한 번 깨우고 다시 띄운다
     (0.95.8 부터, 후보마다 한 번). v0.30 까지의 GPU 없는 PC 는 하드웨어 인코더(h264_mf)를 깨우기 없이 건너뛰고
     Windows 내장 소프트웨어 인코더(h264_mf_sw)로 간다. 그 뒤 판의 H.264 후보는 h264_mf_sw 하나다.
   - 툴바 [Ctrl+Alt+Del]이 안 먹고 `logon-child …: Ctrl+Alt+Del was not raised: --input-relay-sas could not be started in session 0: Access is
     denied. (os error 5)` 가 보이면 VM 시험 판 0.95.14 까지의 결함이다 — 도우미가 서비스의 잡 안에서 세션 0 자식을 띄우려 했다. 로그온 전
     Ctrl+Alt+Del 을 요구하는 PC(Windows Server 기본 · 그 정책을 켠 회사 · 도메인 PC)는 원격이 로그온 화면을 지나가지 못한다. 그 뒤 판은 서비스가
     직접 `SendSAS` 를 부른다 — 정상이면 `Ctrl+Alt+Del: SendSAS was called by the logon service (…)`, 걸렀으면 `a Ctrl+Alt+Del request from the
     logon child was ignored: …` 줄이 남는다(VM 재확인 전).
4. **이벤트 뷰어** › Windows 로그 › 응용 프로그램, 원본 `GitpervisorRemoteLogon` — 앱 없이도 보이는 사건(인계 실패 · 도우미 기동 실패 ·
   저장소 검사 실패 · 로그온 접속 꺼짐).

### 21.2 서비스는 도는데 뷰어가 못 붙는다

- **방화벽 · 프록시**: 로그인 화면을 받는 net 은 `LocalService` 계정의 제한 토큰으로 돈다 — 사용자 계정에 걸린 프록시 설정(사용자 WinINET ·
  환경 변수)은 그 계정에 없을 것이다(추정 — 프록시 환경은 실측하지 않았다, 설계 §10). 사용자가 로그인했을 때는 붙고 로그아웃 상태에서만 안 붙으면
  이것부터 의심한다. 방화벽이 `gitpervisor-remote-net.exe`
  를 프로그램 단위로 막고 있으면 두 경우 모두 막힌다. 릴레이(HTTPS 443)만 열려 있어도 릴레이 경유로 붙는다.
- **주소가 다르다**: 서비스는 사용자 호스트 키의 사본으로 같은 주소를 쓴다. 키를 새로 만들었으면(원격 설정 초기화) 사본이 지워지고 로그아웃
  상태 접속이 꺼진다 — 기기 스위치를 다시 켠다.
- **절전 · 최대 절전**: 잠든 PC 에는 못 붙는다(막지 않는다).
- **빠른 사용자 전환으로 다른 사람이 콘솔에 로그인해 있다**: 서비스는 그 사람의 화면을 내보내지 않는다(설계 §4.3) — 의도된 동작이다.
- **주인이 RDP 로 들어와 있다**: 그 RDP 세션의 앱이 받기를 쥐고 있어 뷰어는 RDP 세션 화면을 본다. RDP 를 닫아(끊김) 두면 앱이 몇 초 뒤
  받기를 서비스에 넘기고, 뷰어는 콘솔 로그인 화면에 붙는다(설계 §9-Q12 — 2026-12-10 기본값).

### 21.3 끄기 · 손으로 지우기

- 보통은 설정에서 마지막 기기 스위치를 끄면 "서비스도 지울까요"를 묻는다(승격 한 번). 앱을 지우면(제거 프로그램) 서비스 · 저장소 · 이벤트
  원본을 같이 지운다.
- 앱이 이미 없고 서비스만 남았으면(관리자 터미널):
  ```
  sc stop GitpervisorRemoteLogon
  sc delete GitpervisorRemoteLogon
  rmdir /s /q C:\ProgramData\Gitpervisor\remote-logon
  reg delete HKLM\SYSTEM\CurrentControlSet\Services\EventLog\Application\GitpervisorRemoteLogon /f
  ```
  `remote-logon` 폴더에는 호스트 키 사본이 있다 — 서비스를 지웠으면 같이 지운다. `rmdir` 전에 그 폴더가 정션이 아닌지(`dir /al C:\ProgramData\Gitpervisor`)
  본다.

---

## 22. 원격: 화면이 안 온다 — 인코더(H.264 · Windows N/KN 판)

이 판의 뷰어에는 모든 OS 의 호스트가 먼저 자체 화면 코덱(gsc1)으로 보낸다 — 아래 H.264 인코더는 H.264 안전망(뷰어의 화면 코덱 디코드가 거듭 실패했을 때) · 옛 판 뷰어 · 호스트가
gsc1 캡쳐를 못 띄웠을 때만 쓴다. 그때 쓰는 인코더는 Windows 가 내장 소프트웨어 인코더(v0.30 까지는 GPU 인코더가 먼저였다),
macOS 가 VideoToolbox 이고, Linux 에는 H.264 인코더가 없다. 앱은 H.264 코덱을 싣지도 받지도 않는다(H.264 특허 — 설계
`DOCS/remote-native-capture-design.md` §3.1 · §5). H.264 인코더가 하나도 없는 호스트는 옛 판 뷰어가 [동영상 모드]를 켜도 자체 화면 코덱으로 이어서 보낸다.

- **뷰어에 "원격 PC의 앱이 옛 버전이라 쓸 수 있는 H.264 인코더가 없습니다"**: v0.29 까지의 호스트가 보내는 알림이다(그 판은 H.264 를
  Cisco OpenH264 코덱에 기댔다). 그 PC 의 앱을 업데이트한다. 그때까지는 옛 판 뷰어면 [동영상 모드]를 끄면 주 화면은 보인다(이 판의 뷰어에는 그 토글이 없고 늘 자체 화면 코덱이 먼저다).
- **자체 화면 코덱을 모르는 옛 판 뷰어(v0.28 까지)로 Linux 호스트에 붙으면 접속이 거절된다**: Linux 호스트에는 H.264 인코더가 없어
  그 뷰어에게 보낼 화면 형식이 없다. 호스트는 승인 창 없이 거절하고 접속 기록에 "옛 판 뷰어 {기기}의 접속을 거절했습니다"를 남긴다.
  v0.28 뷰어에는 "원격 PC가 접속을 거절했습니다(이 버전이 모르는 사유)"로 보인다. 뷰어 PC 의 앱을 업데이트한다.
- **v0.29 뷰어로 Linux 호스트의 모니터를 [새 창]으로 열면 창이 곧바로 닫힌다**: v0.29 뷰어는 보조 화면을 H.264 로만 받는데 Linux
  호스트에는 H.264 인코더가 없다(주 화면은 자체 화면 코덱으로 보인다). 뷰어 PC 의 앱을 업데이트한다.
- **H.264 인코더가 없는 호스트에서 "원격 화면을 푸는 데 되풀이해 실패해 접속을 끊었습니다 — … (확인값 불일치 n번 · …)"**: 뷰어의 자체 화면 코덱
  복구 사다리가 끝에 닿으면 평소에는 H.264 안전망으로 내려가는데, 그 호스트에는 내려갈 곳이 없어 세션을 끝낸다. §23 을 본다.
- **Windows N · KN 판 호스트**: 그 판에는 Media Foundation 이 없어 H.264 인코더가 하나도 없다. 이 판의 뷰어는 자체 화면 코덱으로 받아
  평소 화면 · 잠금 화면 · UAC 창 · 로그온 화면이 다 보인다. 옛 판 뷰어로 봐야 하면 호스트 PC 에 **Media Feature Pack** 을 깐다
  (설정 › 앱 › 선택적 기능 › 기능 추가 › "미디어 기능 팩", 재부팅).
- 어느 인코더가 골라졌는지는 호스트 PC 로그(`Gitpervisor.log`)의 `capture child spawned encoder=…` 줄로 본다.

## 23. 원격: 화면이 되풀이해 끊긴다 · "화면을 다시 받는 중…"이 오래 뜬다

자체 화면 코덱(gsc1)이 장을 못 풀면 뷰어는 사다리를 탄다: 초기화 장 → 스칼라 판 Worker → 새 Worker → 새 캡쳐 실행 → 끝(설계
`DOCS/remote-screen-codec-design.md` §5.4). 횟수는 마지막 실패 뒤 60초 동안 실패 없이 그리면 비워진다. 끝에서 원격 PC 가 H.264 를 내면
툴바 [화면]에 "H.264 로 받는 중"이 보이고(흐려진다 — [화면] 단계를 다시 고르면 자체 화면 코덱으로 돌아온다), 아니면 접속이 끝나고 끝 화면에 요약이 나온다.

**볼 로그**(뷰어 PC 와 원격 PC 의 `Gitpervisor.log` — 시각은 UTC):

- 뷰어 PC `[screen-codec] viewer decode-failed kind=<종류> n=<몇 번째> step=<단계> run=… seq=… wasm=<simd|scalar> view=<main|extra> …: <사유>` —
  실패 하나에 한 줄(창마다 1분에 20줄까지). `kind` 가 `checksum` · `corrupt` · `sequence` 면 장이 깨져 왔거나 순서가 어긋났고, `stall` 이면 디코더가
  5초 넘게 답이 없었고, `load` 면 이 창이 화면 코덱(WebAssembly)을 못 올렸다(다시 설치). 끝에 닿으면 `gave-up total=<누계> then=<h264|end-session|view-failed>`.
- 뷰어 PC 10초 통계 줄 `video stats … codec gsc1 simd|scalar, screen codec failures N worker stalls M` — 실패가 나기 전후의 해상도 · 밀림.
- 원격 PC `[screen-codec] host reset-followed|deferred|skipped|ignored view=V run=R after-frames=F` — 뷰어의 초기화 요청을 따랐는지(실행마다 처음 6줄).
  `skipped` 는 정상이다: 앞서 보낸 초기화 장이 아직 그려지지 않아 그 장이 요청을 채운다.
- 원격 PC `[screen-codec] host capture-failed encoder=gsc ended=… exit=<코드> then=<retry-same n/m in … ms|next-candidate|end-session>` — 캡쳐 자식이
  죽어 다시 띄웠다. 마지막 후보가 연속 5번 실패하면 뷰어에 "원격 PC 에서 화면 인코더가 되풀이해 멈춰 접속을 끝냅니다(<원인>)"가 뜨고 접속이 끝난다.

**"화면을 다시 받는 중…"이 오래 뜬다**: 실패 뒤 초기화 장(화면 전체)을 1초 넘게 기다리는 중이다. 느린 회선 · 큰 화면이면 정상이다 — 4K 사진
화면의 초기화 장은 2Mbps 에서 약 10초 걸린다. 원격 PC 로그에 `reset-followed` 가 있는데 뷰어의 그 시각 `video stats` 의 kbps 가 낮으면 회선이 좁은
것이다: [화면] 단계를 "느린 회선"으로 고른다. `reset-followed` · `skipped` 가 하나도 없으면 요청이 원격 PC 에 닿지 않은 것이다 — 그 시각의
`[remote-conn]` 줄(경로 · 끊김)을 본다.

**되풀이해 끊긴다**: 같은 화면에서 늘 `kind=checksum` 이 나면 인코더와 뷰어 디코더가 그 화면에서 어긋나는 결함이다 — 두 PC 의 로그와 그 화면을
설명해 보고한다. 개발 빌드에서는 결함 주입(설계 §5.5)으로 같은 길을 일부러 탈 수 있다.
