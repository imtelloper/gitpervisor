import { invoke } from "@tauri-apps/api/core";
import { info as logInfo, warn as logWarn } from "@tauri-apps/plugin-log";
import { FitAddon } from "@xterm/addon-fit";
import { Unicode11Addon } from "@xterm/addon-unicode11";
import { WebglAddon } from "@xterm/addon-webgl";
import type { ITheme } from "@xterm/xterm";
import { Terminal } from "@xterm/xterm";
import "@xterm/xterm/css/xterm.css";

import { currentMessages } from "../i18n/ui-language";
import { collectPanes, useTerminals } from "../stores/terminals";
import { useTermThemes } from "../stores/termThemes";
import { useUi } from "../stores/ui";
import { copyFailMessage, copyText } from "./clipboard";
import { errorMessage, ipc } from "./ipc";
import { isMod, isWindows } from "./platform";
import { capturePtyInput } from "./prompt-capture";
import { termSchemeOf } from "./term-color-schemes";
import {
  attachOutputChannel,
  copyTerminalText,
  ensureExitListener,
  formatAgentResume,
  formatInitialInput,
  pasteIntoTerminal,
  registry,
  takeInitialInput,
  type TermInstance,
} from "./terminal";
import {
  noteTypedInput,
  noteWriteRoundtrip,
  startTerminalPerfLog,
} from "./terminal-perf-log";
import { themeOf } from "./themes";

// 이 모듈은 **무거운 xterm 엔진**이다(@xterm/xterm + addon-fit + addon-webgl + addon-unicode11 + css).
// 경량 코어(./terminal)에서 첫 터미널 탭이 열릴 때만 동적 import되어, 콜드 스타트 번들에서
// xterm을 제외한다. 레지스트리·인스턴스 조작·exit 구독은 코어가 소유한다(여기선 import만).

// PTY 입력 송신 — **termId별로 순서를 보장한다.**
//
// 백엔드 `term_write`는 `#[tauri::command(async)]`라 호출마다 워커 스레드로 흩어진다. 예전엔
// 동기 커맨드여서 IPC 스레드 하나가 도착 순서대로 처리하는 것이 **암묵적** 순서 보장이었는데,
// 패닉 격리를 위해 async로 바꾸면서 그 보장이 사라졌다. 이 파일의 송신은 키 입력·IME 델타·
// 붙여넣기·xterm 자동응답까지 전부 fire-and-forget이라, 체이닝하지 않으면 빠르게 친 키가
// 뒤바뀐다("ls" → "sl"). 호출자 입장에선 여전히 fire-and-forget이다(await도 throw도 없다).
//
// **대기 중에 들어온 입력은 이어붙여 한 번에 보낸다**(태스크 63 §4 P1). 예전에는 키마다 이전
// 왕복이 끝나기를 기다린 뒤 다음을 보냈고, 그래서 **정지 1회의 비용이 대기 중인 키 개수만큼
// 곱해졌다** — IPC 펌프가 993ms 막힌 사이 8키를 치면 그 8키가 993ms 뒤부터 다시 하나씩 왕복해
// 지속 타이핑이 187 → 26 키/초로 무너졌다(실측). 지금은 1왕복으로 나간다.
//
// 순서 불변식은 그대로다: 이어붙이기는 순서를 보존하고, 한 번의 `term_write` 안에서는 Rust가
// `write_all`로 순서대로 쓴다. **대기 자체를 없앤 게 아니다** — 없애면 다시 "ls"가 "sl"이 된다.
const writeChains = new Map<string, Promise<void>>();
// 지금 나가 있는 전송이 끝나기를 기다리는 입력(termId → 이어붙인 문자열).
const pendingWrites = new Map<string, string>();
// 대기분 상한 — 거대 붙여넣기가 한 문자열로 무한히 부풀지 않게. 넘으면 더 모으지 않고
// 체인에 이어 내보낸다(순서는 그대로).
const PENDING_MAX = 1024 * 1024;

/** 실제 전송. `after`가 있으면 그 뒤에 잇는다(순서 보장). 완료 시 그동안 모인 입력을 한 번에 보낸다. */
function sendWrite(termId: string, data: string, after?: Promise<void>) {
  const next = (after ?? Promise.resolve())
    .then(() => {
      // 이 왕복이 `[term-perf]`의 write_* 다 — 여기가 높으면 원인은 앱 전송로(IPC 펌프·PTY
      // stdin)이고, 낮은데 에코가 높으면 터미널 안 프로그램 쪽이다(태스크 69 §5의 판별표).
      const startedAt = performance.now();
      return invoke("term_write", { termId, data }).then(
        () => noteWriteRoundtrip(startedAt),
        () => {}, // 실패해도 체인을 끊지 않는다 — 한 번 실패가 이후 입력을 전부 막으면 안 된다
      );
    })
    .then(() => {
      // 내가 마지막 전송일 때만 대기분을 넘겨받는다(그 사이 다른 전송이 걸렸으면 그쪽이 맡는다).
      if (writeChains.get(termId) === next) flushPending(termId);
    });
  writeChains.set(termId, next);
}

/** 모인 입력을 한 번에 내보낸다. 없으면 체인 항목을 지운다 —
 *  터미널을 오래 여닫아도 맵이 자라지 않고, 다음 입력이 대기 없이 즉시 나간다. */
function flushPending(termId: string) {
  const data = pendingWrites.get(termId);
  if (data === undefined) {
    writeChains.delete(termId);
    return;
  }
  pendingWrites.delete(termId);
  sendWrite(termId, data);
}

// PTY 리사이즈 송신 — 입력과 같은 이유로 **termId별 순서를 보장한다**. `term_resize`도 async
// 커맨드라 연속 리사이즈(드래그·창 전환)가 워커에서 뒤바뀌면 마지막 크기가 아니라 이전 크기가
// PTY에 남는다.
//
// 맵으로 뺀 이유는 xterm의 `onResize` 말고 **강제 재동기화**(`resyncTerminalSizeImpl`)도 같은
// 줄에 세워야 하기 때문이다. 두 경로가 별개 체인이면 재동기화가 fit이 보낸 새 크기를 옛 크기로
// 덮을 수 있다.
const resizeChains = new Map<string, Promise<void>>();

function ptyResize(termId: string, cols: number, rows: number) {
  const next = (resizeChains.get(termId) ?? Promise.resolve()).then(() =>
    invoke("term_resize", { termId, cols, rows }).then(
      () => {},
      () => {}, // 실패해도 체인을 끊지 않는다(ptyWrite와 동일)
    ),
  );
  resizeChains.set(termId, next);
  void next.then(() => {
    if (resizeChains.get(termId) === next) resizeChains.delete(termId);
  });
}

/**
 * 지금 xterm 크기를 PTY에 **다시** 알린다 — 값이 같아도 보낸다.
 *
 * 왜 필요한가: PTY 출력 소비자는 하나뿐이라 모아보기 별도 창이 터미널을 가져가면 그 창의 작은
 * 셀 크기로 `term_resize`가 나간다. 창을 닫고 메인이 이어받을 때(`reattachAllTerminals`) 출력
 * 채널은 되돌아오지만 **크기는 그대로 작게 남는다** — 메인 창의 xterm은 처음부터 큰 상태였으니
 * `fit()`이 아무것도 바꾸지 않아 `onResize`가 발화하지 않기 때문이다.
 *
 * 결과는 실사용에서 이렇게 보인다: 넓은 터미널인데 글자가 왼쪽 절반에만 그려지고 오른쪽이
 * 통째로 비어 있다(2026-08-28 실사례 — 1718px 창에 내용이 810px, 딱 모아보기 2열 셀 폭).
 * TUI(claude 등)는 PTY가 알려준 폭에 맞춰 그리므로 화면이 깨진 것처럼 보인다.
 */
export function resyncTerminalSizeImpl(id: string): void {
  const inst = registry.get(id);
  if (!inst || inst.status !== "live") return;
  ptyResize(id, inst.term.cols, inst.term.rows);
}

function ptyWrite(termId: string, data: string) {
  // 프롬프트 기록 — 키 입력·IME 확정·붙여넣기가 전부 이 함수를 지나므로 여기 한 곳에서만 캡처한다
  // (자동응답 걸러내기는 prompt-capture가 담당). 이 줄이 던지면 아래 term_write가 통째로
  // 건너뛰어져 그 키가 PTY로 안 나가므로, capturePtyInput 안에서 전부 삼킨다.
  capturePtyInput(termId, data);
  // 키 에코 측정의 t0 — 같은 이유로 여기 한 곳이다. 안에서 전부 삼키므로 던지지 않는다.
  noteTypedInput(termId, data);
  const inflight = writeChains.get(termId);
  // 나가 있는 전송이 없으면 즉시 보낸다 — 조용할 때 지연 증가는 0이다.
  if (!inflight) {
    sendWrite(termId, data);
    return;
  }
  const pending = (pendingWrites.get(termId) ?? "") + data;
  if (pending.length > PENDING_MAX) {
    pendingWrites.delete(termId);
    sendWrite(termId, pending, inflight);
    return;
  }
  pendingWrites.set(termId, pending);
}

// Shift/Alt+Enter를 win32-input-mode로 보낼 때 실을 수식 상태(ControlKeyState).
// **Shift+Enter도 이 값(LEFT_ALT_PRESSED)** 이다 — 정직하게 SHIFT(0x10)를 실으면 ConPTY→libuv
// 번역이 그냥 `\r`이 돼(libuv는 Enter의 Shift를 구분하지 않는다) Claude Code가 "제출"로 본다.
// 대가는 pwsh PSReadLine의 Shift+Enter=AddLine 상실인데, 지금도 Shift+Enter는 Enter와 같아
// AddLine이 된 적이 없다(회귀 아님). 되돌릴 자리는 이 상수 하나다
// (DOCS/task/32-terminal-enter-modifiers.md §3.1).
const ENTER_MOD_CS = 0x02;

/** win32-input-mode 키 레코드 한 쌍(down+up) — `ESC [ Vk;Sc;Uc;Kd;Cs;Rc _`.
 *  ConPTY가 이걸 받아 수식 상태가 살아 있는 INPUT_RECORD를 만들고, 클라이언트(libuv)가
 *  ALT+Enter를 `\x1b\r`로 번역한다. ESC+CR을 그냥 쓰면 ConPTY의 VT 파서가 ESC 키와 Enter 키
 *  **두 레코드**로 쪼개 취소+제출이 된다(같은 문서 §2). */
function win32Key(vk: number, sc: number, uc: number, cs: number): string {
  return `\x1b[${vk};${sc};${uc};1;${cs};1_\x1b[${vk};${sc};${uc};0;${cs};1_`;
}

// Linux 웹뷰(WebKitGTK)는 인쇄 가능한 키를 입력기(IME) textarea 경로로 흘려보내는데,
// 이 버퍼가 비워지지 않아 키마다 직전까지의 내용이 통째로 다시 전송된다(중복 누적,
// Backspace 무력화). Windows(WebView2)/macOS는 정상. 이 플랫폼에서만 우회한다.
const isWebKitGtk = /Linux/.test(navigator.userAgent);
// macOS WKWebView도 WebKit 계열이라 IME(한글 등) 조합 중 keydown으로 raw 자모가 PTY로
// 흘러나가 조합이 깨진다("이거"→"ㅇ거"). compositionend로만 확정 문자열을 송출하도록 가로챈다.
const isMacWebKit = /Mac/i.test(navigator.userAgent);
// WebGL 렌더러를 아예 만들지 않는 웹뷰 — 둘 다 WebKit이지만 이유는 따로다(webglRendererControl 주석).
const webglRendererDisabled = isWebKitGtk || isMacWebKit;

// macOS 한글 IME 입력 미러링용 순수 헬퍼 (원인·설계: DOCS/TROUBLESHOOTING.md §3).
// prev(미러) → next(목표 ta.value)로 가는 최소 PTY 델타: "코드포인트" 공통 접두 이후, prev의
// 남은 코드포인트 수만큼 \x7f(DEL) + next의 남은 접미. NFC 한글 1음절 = 1 코드포인트 = 셸
// readline의 1삭제 단위라 Array.from이 곧 음절 단위 카운트가 된다. (기존 "\x7f"+data 는 "직전
// 1자만 삭제"를 가정 → IME가 자모를 새 음절로 옮기는 빠른 타이핑에서 이미 확정된 앞 음절을
// 지웠다: 어떡하냐 → 어떡냐. 상세: DOCS/TROUBLESHOOTING.md §3)
function imeLineDelta(prev: string, next: string): string {
  const a = Array.from(prev);
  const b = Array.from(next);
  let p = 0;
  while (p < a.length && p < b.length && a[p] === b[p]) p++;
  return "\x7f".repeat(a.length - p) + b.slice(p).join("");
}

// data가 전부 ASCII면 xterm 기본 input 경로(검증된 영문/숫자/기호/space 처리)에 그대로 맡긴다.
function isAsciiStr(s: string): boolean {
  for (let i = 0; i < s.length; i++) if (s.charCodeAt(i) > 0x7f) return false;
  return true;
}

function readTheme(): ITheme {
  const css = getComputedStyle(document.documentElement);
  const v = (name: string, fallback: string) =>
    css.getPropertyValue(name).trim() || fallback;
  const fg = v("--color-fg", "#dfe1e5");
  const base: ITheme = {
    background: v("--color-base", "#1e1f22"),
    foreground: fg,
    cursor: fg,
    cursorAccent: v("--color-base", "#1e1f22"),
    selectionBackground: v("--color-raised", "#393b40"),
    brightBlack: v("--color-fg-dim", "#6f737a"),
    blue: v("--color-mod", "#56a8f5"),
    green: v("--color-add", "#62b543"),
    cyan: v("--color-accent", "#3574f0"),
  };
  // CSS 파생만으론 부족한 테마별 보정(라이트 ANSI 16색 등)을 레지스트리에서 병합.
  // 겹치는 키는 보정이 이긴다 — 다크 테마는 보정이 없어 기존 파생 그대로.
  const fix = themeOf(document.documentElement.dataset.theme).xterm;
  return fix ? { ...base, ...fix } : base;
}

/** 이 세션의 최종 xterm 테마 — 세션별 스킴 오버라이드가 있으면 그것, 없으면 앱 테마 파생.
 *  cssTheme(앱 테마)는 호출자가 한 번 계산해 넘긴다(readTheme는 getComputedStyle이라 비싸다). */
function themeFor(termId: string, cssTheme: ITheme): ITheme {
  const scheme = termSchemeOf(useTermThemes.getState().byTerminal[termId]);
  return scheme ? { ...scheme.theme } : { ...cssTheme };
}

/** 열린 모든 터미널에 테마 재적용 — 앱 테마 전환·세션 스킴 변경 시 코어가 호출한다.
 *  세션별 스킴이 선택된 터미널은 앱 테마 전환에도 자기 스킴을 유지한다(오버라이드 우선).
 *  xterm 6은 options.theme 참조 비교로 리렌더를 판단하므로 "새 객체" 대입이 필수. */
export function refreshTerminalThemesImpl(): void {
  const cssTheme = readTheme();
  for (const inst of registry.values()) {
    // 인스턴스 간 객체 공유는 무해(xterm이 내부 복사) — 참조만 새 것이면 된다.
    inst.term.options.theme = themeFor(inst.id, cssTheme);
  }
}

/** xterm 기본값 중 **이 앱이 뒤집는 것** — createTerminalImpl이 옵션에 그대로 펼친다.
 *  상수로 뺀 이유는 아래 DEV 노출이다(e2e 52가 선언 자체를 OS와 무관하게 잰다). */
export const XTERM_OVERRIDES = {
  // **macOS 기본값을 끈다.** xterm의 `rightClickSelectsWord` 기본은 "Macintosh면 true"라
  // (xterm.mjs), mac에서만 드래그 선택 밖을 우클릭하면 그 순간 커서 아래 단어로 선택이
  // 교체됐다 → 우클릭 메뉴의 [복사]가 엉뚱한 단어를 복사한다. 세 OS 모두 "우클릭은 선택을
  // 건드리지 않는다"로 통일한다(태스크 65).
  rightClickSelectsWord: false,
  // **mac에서 Option+드래그로 선택을 강제한다.** 앱이 마우스를 쓰는 중(vim·tmux·lazygit — 마우스
  // 추적 모드)엔 드래그가 앱으로 가서 선택이 안 생긴다. 이걸 뚫는 수식키가 xterm은 OS별로 다르다
  // (SelectionService.shouldForceSelection): Windows/Linux는 Shift, mac은 "Option **이고** 이 옵션이
  // 켜져 있을 때"뿐이다. 기본값이 false라 mac엔 뚫을 수단이 아예 없었다 — mac의 Shift+드래그는
  // 앱으로 그대로 간다. 안내 문구(TerminalPane `noSelectionHint`)가 이 수식키를 OS별로 말한다.
  // 대가: mac의 Option+드래그 **열(블록) 선택**이 사라진다(shouldColumnSelect가 이 옵션이 켜진
  // mac에선 Alt를 열 선택으로 보지 않는다). Windows/Linux는 이 옵션을 읽지 않는다.
  macOptionClickForcesSelection: true,
} as const;

// ── WebGL 렌더러는 **보이는 터미널만** 쥔다 (태스크 69 §3) ──
//
// Chromium(WebView2)은 WebGL 컨텍스트를 **정확히 16개**까지만 살려 두고, 17개째를 만들면 가장
// 오래된 것을 강제로 잃게 한다. xterm 인스턴스는 탭이 닫히기 전까지 레지스트리에 남으므로
// (host만 DOM에서 떨어진다) 예전엔 "한 번이라도 본 터미널" 수만큼 컨텍스트가 쌓였다 — 세션
// 24개를 열면 생존 16에 생성 292·손실 276의 핑퐁이 계속 돌았다(2026-09-18 실측).
// 그래서 획득/반납을 attach/뷰 언마운트에 묶고 상한을 16 미만으로 둔다(여유 4 — 이미지 뷰어 등
// 터미널 밖 캔버스 몫).
const WEBGL_LIVE_MAX = 12;
// 이 창(렌더러 프로세스)이 지금 쥔 컨텍스트 수. 창마다 JS 컨텍스트가 별개라 모듈 전역이면 된다.
// **증감은 아래 load/drop 한 쌍에만 둔다** — 여기서 새면 상한 기아로 이후 모든 터미널이 영구
// DOM 렌더러가 된다.
let liveWebglCount = 0;
// 지금 보이는데 DOM 렌더러로 떨어진 터미널 수(상한·생성 실패·손실 과다).
let domFallbackVisible = 0;
// 컨텍스트 손실 시각 — **모듈 전역** 60초 창이다. 예전엔 터미널별 클로저라, 서로 밀어내는
// 캐스케이드를 "각자 1~2회"로 세어 감지가 통째로 무력화됐다.
let webglLostAt: number[] = [];
// 여기 담기는 것은 손실 **사건**이지 손실 개수가 아니다. GPU 리셋·절전 복귀는 열려 있는
// 컨텍스트 전부를 같은 틱에 잃게 하므로(12개면 12), 개수로 세면 단 한 번의 리셋이 아래 8회
// 가드를 통째로 태워 9번째부터는 재시도 없이 DOM 렌더러로 굳는다. 반대로 진짜 캐스케이드
// (생성이 다른 컨텍스트를 밀어내는 핑퐁)는 300ms 재시도를 사이에 두고 시간차로 이어진다.
const WEBGL_LOSS_BURST_MS = 1000;
// 캐스케이드 가드에 걸린 터미널의 단 한 번뿐인 재시도 간격 = 손실 창 길이. 재마운트가 없는
// 뷰(종일 켜 두는 모아보기 별도 창)에서 "다음 attach가 재시도"는 영영 오지 않는다.
const WEBGL_LOSS_WINDOW_MS = 60_000;

/** 상한에 걸려 DOM 렌더러로 떨어진, **지금 보이는** 터미널들의 재시도 대기열.
 *  슬롯이 반납되는 순간 하나를 깨운다 — 반납 유예(1.5초) 때문에 상한을 먼저 채운 경우
 *  그 유예가 끝나도 아무도 승격되지 않던 자리다(모아보기를 닫았다 열기 전까지 DOM 렌더러). */
const webglWaiting = new Set<() => void>();

function wakeWebglWaiter(): void {
  const first = webglWaiting.values().next();
  if (first.done) return;
  webglWaiting.delete(first.value);
  // 반납 하나당 하나만 깨운다. load 자체가 상한·wanted 가드를 갖고 있어 그 사이 슬롯이 다시
  // 찼으면 그냥 되돌아가고(다시 대기열에 든다), 그래서 중복 호출도 안전하다.
  setTimeout(first.value, 0);
}

/** 측정 로그(`[term-perf]`)와 e2e가 읽는 WebGL 상태. `contextLost`는 **최근 60초** 손실
 *  사건 수다(1초 안의 동시 손실은 한 건 — 위 `WEBGL_LOSS_BURST_MS`).
 *  60초 요약 한 줄과 창을 맞춘다 — 누적값이면 줄마다 델타를 다시 계산해야 한다. */
export function terminalWebglStats(): {
  live: number;
  contextLost: number;
  domFallbackVisible: number;
} {
  const now = Date.now();
  return {
    live: liveWebglCount,
    contextLost: webglLostAt.filter((t) => now - t < WEBGL_LOSS_WINDOW_MS).length,
    domFallbackVisible,
  };
}

// ── 글리프 아틀라스가 **병합**되면 이 창의 WebGL 렌더러를 전부 새 아틀라스로 갈아 끼운다 ──
//
// addon-webgl 0.19의 아틀라스는 새 페이지를 뒤에 붙이기만 하는 동안은 멀쩡하다. 페이지가
// `maxAtlasPages`(보통 16)에 닿아 병합(`_mergePages` + `_deletePage`)이 한 번 일어나면 그 뒤로
// 글자가 조용히 사라지거나 엉뚱한 글자가 된다(2026-09-29 맥 설치본 — 분할 4개의 글자가 절반쯤
// 비고 diff 초록 배경만 남았다. 배경은 RectangleRenderer, 글자는 아틀라스 텍스처다):
//  - 텍스처 재업로드를 페이지별 `version` 비교로 정하는데, 병합이 페이지를 앞으로 당기면 같은
//    인덱스에 **다른 페이지가 같은 version으로** 올 수 있다. 꽉 찬 페이지는 글리프 수가 거의 같아
//    우연이 아니다. 그러면 옛 페이지 텍스처로 새 좌표를 읽는다 — 페이지가 다 차 있으면 영영.
//  - 병합이 한 터미널의 모델 갱신 **도중에** 일어나면 그 프레임 앞쪽 셀은 옛 좌표를 쥔다.
//  - 아틀라스는 설정이 같은 모든 터미널이 공유하고 한 번 만들어지면 줄지 않는다.
// upstream은 0.20 베타에서 고쳤다(`AtlasPage.nextVersion`·`pageLayoutVersion`·`_evictAllPages`).
// 그 전까지는 병합 신호(공개 이벤트 `onRemoveTextureAtlasCanvas` — 0.19에서는 병합만 쏜다)를 받으면
// 모든 소유자를 놓고 다시 쥔다. 마지막 소유자가 놓이면 캐시가 아틀라스를 버리므로, 다시 쥘 때
// 붙이기만 하는 새 아틀라스에서 출발한다. **0.20으로 올리면 이 가드를 걷어낸다.**
//
// macOS는 여기까지 오지 않는다 — WebGL을 아예 쓰지 않는다(webglRendererControl 주석).

/** 지금 WebGL 애드온을 쥔 터미널의 drop/load. load 성공 시 넣고 drop에서 뺀다 —
 *  닫힌 터미널이 여기 붙잡혀 xterm째로 새는 일이 없게(닫기 경로는 dispose 전에 반납한다). */
const liveWebglRenderers = new Set<{ drop: (reclaim: boolean) => void; load: () => void }>();

// 재생성 직후 **보이는 글리프만으로** 페이지가 다시 차면(터미널이 아주 많거나 글꼴이 아주 크면)
// 병합 → 재생성이 프레임마다 돈다. 간격을 두고, 그 사이에 온 병합은 간격이 끝날 때 한 번에 거둔다.
// 간격 동안은 병합된 아틀라스로 그리므로 짧을수록 좋다 — 터미널 4개에 고유 한글 4만여 자를 쉬지 않고
// 쏟는 하네스(Chromium·실제 0.19 애드온)에서 옛 페이지 텍스처가 바인딩된 채 그린 프레임이
// 가드 없음 590 · 10초 47 · 3초 1~4였고, 출력이 멎은 뒤 다시 그렸을 때 남는 것은 가드가 있으면 0이다
// (2026-09-29 실측).
const ATLAS_RECYCLE_MIN_INTERVAL_MS = 3_000;
let atlasRecycleTimer = 0;
let lastAtlasRecycleAt = -Infinity;

function scheduleWebglAtlasRecycle(): void {
  if (atlasRecycleTimer) return; // 병합 1회에 페이지 4개 × 소유자 수만큼 이벤트가 온다
  // 병합은 어떤 터미널의 렌더 **도중에** 일어난다 — 그 자리에서 렌더러를 부수면 안 되니 태스크를 넘긴다.
  const wait = Math.max(0, lastAtlasRecycleAt + ATLAS_RECYCLE_MIN_INTERVAL_MS - performance.now());
  atlasRecycleTimer = window.setTimeout(recycleWebglRenderers, wait);
}

function recycleWebglRenderers(): void {
  atlasRecycleTimer = 0;
  lastAtlasRecycleAt = performance.now();
  const all = [...liveWebglRenderers];
  // **전부 먼저 놓는다.** 소유자가 하나라도 남으면 캐시가 옛 아틀라스를 살려 두고, 다시 쥐는
  // 렌더러가 설정이 같다는 이유로 거기 도로 붙는다(addon-webgl CharAtlasCache.acquireTextureAtlas).
  for (const r of all) r.drop(true);
  for (const r of all) r.load();
  void logInfo(`[term] WebGL 글리프 아틀라스 병합 감지 — 렌더러 ${all.length}개를 새 아틀라스로 재생성`);
}

/** host 안에서 WebGL2 컨텍스트를 쥐고 있는 캔버스의 gl. xterm의 2D 캔버스(커서·링크 레이어)는
 *  같은 인자에 null을 준다. **dispose 전에** 집어야 한다 — dispose가 캔버스를 떼어 버린다. */
function webglContextOf(host: HTMLElement): WebGL2RenderingContext | null {
  for (const canvas of host.querySelectorAll("canvas")) {
    const gl = canvas.getContext("webgl2");
    if (gl) return gl;
  }
  return null;
}

/**
 * 이 터미널의 WebGL 렌더러 획득/반납 — 인스턴스에 실려 코어가 부른다(`attachTerminal` ·
 * `unmountTerminalView`). 상한에 걸리거나 생성이 실패하면 **그 터미널만** xterm 기본 DOM
 * 렌더러로 돌고, 영구가 아니다(다음 acquire가 곧 재시도다).
 *
 * WebKitGTK(Linux)에서는 아예 만들지 않는다: 그 조합(특히 NVIDIA 프로프라이어터리 드라이버·
 * 소프트웨어 GL)에서 WebGL 컨텍스트가 웹뷰 렌더러 프로세스를 크래시시켜 화면 전체가 까맣게
 * 먹통이 된다(분할로 여럿 띄우면 더 잘 터진다).
 *
 * macOS(WKWebView)에서도 만들지 않는다: 2026-09-29 맥 설치본에서 분할 터미널 4개의 글자가 절반쯤
 * 통째로 사라졌다 — 글리프 아틀라스 결함이다(위 "병합" 절). Retina는 글리프 면적이 4배라 병합이
 * 훨씬 일찍 오고, 맥에서는 병합 가드를 WebKit에서 실측해 보지 못했다. DOM 렌더러는 아틀라스가
 * 없어서 이 부류가 **원리적으로** 생기지 않는다. 대가는 대량 출력 때의 렌더 비용이다 — Linux가
 * 이미 같은 경로로 돈다. 되돌리는 자리는 `webglRendererDisabled` 한 줄이다.
 */
function webglRendererControl(term: Terminal, host: HTMLDivElement) {
  let addon: WebglAddon | null = null;
  // acquire~release 사이 = 이 터미널이 지금 보인다. 손실 재시도의 게이트이기도 하다.
  let wanted = false;
  let domFallback = false;
  let retryTimer = 0;

  const setDomFallback = (on: boolean) => {
    if (domFallback === on) return;
    domFallback = on;
    domFallbackVisible += on ? 1 : -1;
  };

  /** `reclaim`=true면 컨텍스트를 강제로 잃게 해 슬롯을 즉시 반납한다(손실로 들어온 경우엔 이미
   *  잃은 뒤라 부르지 않는다). 두 번 불러도 안전하다 — addon을 먼저 비운다. */
  const drop = (reclaim: boolean) => {
    const current = addon;
    if (!current) return;
    addon = null;
    liveWebglCount--;
    // 슬롯이 하나 비었다 — 상한 때문에 DOM 렌더러로 떨어져 기다리던 터미널을 깨운다.
    wakeWebglWaiter();
    const gl = reclaim ? webglContextOf(host) : null;
    try {
      current.dispose();
    } catch (e) {
      // 카운터는 위에서 이미 내렸다 — 여기서 멈추면 안 된다. 사유는 남긴다.
      console.warn("WebGL 애드온 dispose 실패:", e);
    }
    // dispose **뒤에** 잃게 한다. 순서가 뒤집히면 xterm의 손실 핸들러가 아직 살아 있어
    // 우리 재생성 로직(onLoss)을 건드린다. GC를 기다리지 않고 슬롯이 바로 비는 게 요점이다.
    gl?.getExtension("WEBGL_lose_context")?.loseContext();
    liveWebglRenderers.delete(recycleHooks);
  };
  const recycleHooks = { drop, load };

  // 서로를 부르므로(load → onLoss → load) 호이스팅되는 function 선언으로 둔다.
  function load(): void {
    if (addon || !wanted) return;
    if (liveWebglCount >= WEBGL_LIVE_MAX) {
      setDomFallback(true);
      webglWaiting.add(load); // 슬롯이 반납되면 그때 승격된다(Set이라 중복 등록도 안전)
      return;
    }
    try {
      const next = new WebglAddon();
      next.onContextLoss(() => onLoss(next));
      next.onRemoveTextureAtlasCanvas(() => scheduleWebglAtlasRecycle());
      term.loadAddon(next); // 컨텍스트 생성은 여기서 — 던지면 카운터를 올리지 않는다
      addon = next;
      liveWebglCount++;
      liveWebglRenderers.add(recycleHooks);
      webglWaiting.delete(load);
      setDomFallback(false);
      term.refresh(0, term.rows - 1);
    } catch (e) {
      // GPU 비활성·드라이버 문제 — 이 터미널만 DOM 렌더러로 돈다(치명적이지 않다).
      setDomFallback(true);
      console.warn("WebGL 렌더러 생성 실패 — DOM 렌더러로 동작:", e);
    }
  }

  /** 컨텍스트 손실(절전 복귀·GPU 리셋·다른 컨텍스트가 밀어냄). */
  function onLoss(lost: WebglAddon): void {
    if (addon !== lost) return; // release가 이미 거둔 것 — 같은 애드온을 두 번 dispose 하지 않는다
    drop(false);
    const now = Date.now();
    webglLostAt = webglLostAt.filter((t) => now - t < WEBGL_LOSS_WINDOW_MS);
    // 1초 안에 이어진 손실은 **한 사건**으로 묶는다(위 WEBGL_LOSS_BURST_MS 주석).
    const last = webglLostAt[webglLostAt.length - 1];
    if (last === undefined || now - last > WEBGL_LOSS_BURST_MS) webglLostAt.push(now);
    term.refresh(0, term.rows - 1); // DOM 렌더러로 잔상 지우기
    // 창 전체가 60초에 8번 넘게 잃으면 자동 재시도를 멈춘다 — 그건 개별 사고가 아니라
    // 캐스케이드고, 재시도가 연료가 된다.
    if (!wanted || !host.isConnected) {
      setDomFallback(true);
    } else if (webglLostAt.length <= 8) {
      retryTimer = window.setTimeout(load, 300);
    } else {
      setDomFallback(true);
      // 손실 창이 빌 때쯤 **한 번만** 다시 시도한다. 여기서 멈춰 두면 재마운트가 없는 뷰에서
      // 사실상 영구 DOM 렌더러가 된다. 슬롯 반납 대기열(webglWaiting)에 넣지 않는 이유:
      // 캐스케이드 중에는 남의 손실이 곧 반납이라 그게 그대로 연료가 된다.
      retryTimer = window.setTimeout(load, WEBGL_LOSS_WINDOW_MS);
    }
  }

  return {
    acquire: () => {
      wanted = true;
      load();
    },
    release: () => {
      wanted = false;
      clearTimeout(retryTimer);
      retryTimer = 0;
      webglWaiting.delete(load); // 안 보이는 터미널이 슬롯을 받아 가면 안 된다
      setDomFallback(false);
      drop(true);
    },
  };
}

if (import.meta.env.DEV) {
  // e2e 52가 **선언**을 잰다 — 실효값(`term.options`)만 보면 rightClickSelectsWord는 mac이 아닌
  // 곳에서 기본값이 이미 false라 위 줄을 지워도 초록이다. main.tsx의 `__gpv`를 건드리지 않는
  // 이유는 clipboard.ts `__gpvClipboard`와 같다(그 파일은 저장 시 vite 풀 리로드). 이 모듈은 첫
  // 터미널에서 동적 import되므로 그 전엔 없다.
  (window as unknown as { __gpvXterm?: unknown }).__gpvXterm = {
    overrides: XTERM_OVERRIDES,
    // e2e 14가 "보이는 터미널만 WebGL"을 잰다 — 탭을 바꾸고 유예가 지나면 이전 터미널의
    // 컨텍스트가 반납돼 live가 늘지 않아야 한다.
    webglStats: terminalWebglStats,
  };
}

/** 마우스 추적 DECSET — 1000(클릭) · 1002(버튼 드래그) · 1003(모든 이동).
 *  Claude Code는 셋을 **다 켠다**(`?1000h ?1002h ?1003h ?1006h`). 이 중 하나라도 켜지거나
 *  꺼지면 선택 스태시를 버린다. 1006(SGR)은 인코딩이라 추적 자체를 켜지 않으므로 뺀다. */
const MOUSE_TRACKING_MODES = [1000, 1002, 1003];

// 재개(태스크 78)는 실패해도 터미널은 그대로 연다 — 대신 흔적은 남긴다(왜 안 이어졌는지 로그로만 알 수 있다).
function warnResume(line: string): void {
  void logWarn(`[claude-resume] ${line}`).catch((e: unknown) =>
    console.warn("[claude-resume]", line, e),
  );
}

// 홈 탭(TermTab.home)의 패널인가 — 분할로 생긴 패널도 같은 탭이라 홈에서 뜬다. Float 창은 스토어를 안 불러와
// false 지만 거기선 attach(셸을 새로 안 띄움)라 상관없다.
function isHomePane(paneId: string): boolean {
  return useTerminals
    .getState()
    .terminals.some((t) => t.home === true && collectPanes(t.layout).includes(paneId));
}

// SSH 탭(TermTab.ssh)의 패널이면 그 호스트 id — 분할로 생긴 패널도 같은 호스트에 새 접속을 연다(홈 탭과 같은 규칙).
function sshHostIdOfPane(paneId: string): string | null {
  return (
    useTerminals.getState().terminals.find((t) => t.ssh && collectPanes(t.layout).includes(paneId))
      ?.ssh?.hostId ?? null
  );
}

// 셸이 시작하는 폴더 = term_open 이 쓰는 프로젝트 경로. 모르면 "" — formatAgentResume 이 그때는 늘 이동한다(맞되 한 줄 더).
async function projectRootOf(projectId: string): Promise<string> {
  try {
    return (await ipc.listProjects()).find((p) => p.id === projectId)?.path ?? "";
  } catch (e) {
    warnResume(`프로젝트 경로 조회 실패 — 이동을 생략하지 않는다: ${errorMessage(e)}`); // i18n-ok: 로그
    return "";
  }
}

/** xterm 인스턴스를 만들고 PTY를 띄운다. 이미 있으면 기존 것을 반환(멱등).
 *  attach=true면 새 PTY를 spawn하지 않고 살아있는 세션에 출력만 재연결(term_attach) —
 *  플로팅(별도 OS 창)에서 메인 창이 만든 세션을 이어받을 때 쓴다. */
export function createTerminalImpl(opts: {
  id: string;
  projectId: string;
  fontSize: number;
  attach?: boolean;
  label?: string;
}): TermInstance {
  ensureExitListener();
  // 측정 로그는 **첫 터미널에서** 설치한다(이 모듈 자체가 그때 동적 import 된다) — 터미널을
  // 한 번도 안 연 창에는 타이머도 옵저버도 두지 않는다. 상태 출처를 여기서 넘기는 이유는
  // 거꾸로 import 하면 xterm 청크가 경량 코어를 타고 콜드 스타트 번들에 딸려 들어가서다.
  startTerminalPerfLog({
    webglStats: terminalWebglStats,
    terminalCount: () => registry.size,
  });
  const existing = registry.get(opts.id);
  if (existing) return existing;

  const host = document.createElement("div");
  host.style.width = "100%";
  host.style.height = "100%";

  const term = new Terminal({
    fontSize: opts.fontSize,
    // 한글은 반드시 "고정폭" CJK 폰트로 렌더해야 칸(2셀)에 맞아 커서가 안 어긋난다.
    // generic monospace 폴백은 한글을 프로포셔널 폰트(Noto Sans CJK)로 대체해 깨져 보인다.
    // → 고정폭 한글(Noto Sans Mono CJK KR / D2Coding)을 명시적으로 끼워넣는다.
    fontFamily:
      '"Cascadia Code", Consolas, "D2Coding", "Noto Sans Mono CJK KR", "Nanum Gothic Coding", monospace',
    cursorBlink: true,
    scrollback: 5000,
    // 우클릭·Option+드래그 선택 동작 — 이유는 XTERM_OVERRIDES 주석.
    ...XTERM_OVERRIDES,
    // Unicode11Addon(아래 :223)이 `term.unicode`를 건드리는데 그게 proposed API다 — 이 플래그가
    // 없으면 `loadAddon`이 "You must set the allowProposedApi option to true"로 **던지고**,
    // createTerminalImpl이 통째로 중단돼 **터미널이 하나도 안 뜬다**(0036d06 이후 실측).
    allowProposedApi: true,
    // Windows 백엔드는 ConPTY(portable_pty native) — xterm에 이를 알려 ConPTY 전용 워크어라운드를
    // 켠다: ① 행 증가 시 스크롤백을 뷰포트로 끌어오지 않고 빈 행 처리(ConPTY 실제 동작) ② 리플로우
    // 비활성 + "마지막 문자가 공백 아니면 wrap" 휴리스틱. 이걸 안 켜면 리사이즈 시 ConPTY 재방출과
    // xterm 기본 리플로우가 충돌해 TUI(Claude Code 등) 출력이 우측에 유령 텍스트로 깨진다.
    ...(isWindows ? { windowsPty: { backend: "conpty" as const } } : {}),
    // 세션별 스킴이 있으면 그것으로 시작 — 재시작·창 이동(attach) 후에도 같은 색을 복원한다.
    theme: themeFor(opts.id, readTheme()),
  });
  const fit = new FitAddon();
  term.loadAddon(fit);

  // xterm 코어에는 Unicode v6 폭 표만 들어있어 astral emoji(U+1F300~U+1FAFF)를 **1칸**으로 센다.
  // Claude Code 같은 TUI는 Unicode 9+ 기준(2칸)으로 폭을 재고 그 폭에 맞춰 잘라 보내므로,
  // 그대로 두면 한 줄에 emoji 개수만큼 열이 어긋나고 WebGL 렌더러가 emoji에 대해서는
  // rescaling을 건너뛰기 때문에(allowRescaling의 !isEmoji 가드) 글자 위로 번진다.
  term.loadAddon(new Unicode11Addon());
  term.unicode.activeVersion = "11";

  // WebGL 렌더러는 **보이는 동안만** 쥔다(위 webglRendererControl 주석). 여기서는 컨트롤만
  // 만들고, 실제 획득은 코어의 attachTerminal이 host를 붙인 뒤에 한다 — loadAddon은 반드시
  // term.open() 이후라야 하는데 그 조건도 그때는 이미 만족돼 있다.
  const webglControl = webglRendererDisabled ? null : webglRendererControl(term, host);

  // 인스턴스는 여기서 만든다(레지스트리 등록은 아래 open 직전) — 아래 CSI/키 핸들러가
  // `win32Input`을 읽고 쓰려면 클로저에 인스턴스가 이미 있어야 한다.
  const inst: TermInstance = {
    id: opts.id,
    projectId: opts.projectId,
    term,
    fit,
    host,
    status: "live",
    // **Windows 는 참으로 시작한다.** ConPTY 는 portable-pty 가 PSEUDOCONSOLE_WIN32_INPUT_MODE 로
    // 무조건 열어서 항상 이 모드다. 감지(아래 CSI 9001)에만 기대면, 살아 있는 PTY 에 나중에 붙는
    // 창(플로팅 분리·모아보기 재도킹 = `term_attach`)은 시작 프리앰블을 다시 못 받아 영영 false 로
    // 남고, Shift/Alt+Enter 가 `\x1b\r` 폴백을 타 Claude Code 에서 줄바꿈이 안 된다.
    // 감지는 보조로 남긴다 — 9001 을 끄는 판이 오면 아래 `?l` 핸들러가 false 로 내린다.
    win32Input: isWindows,
    lastSelection: "",
    acquireWebglRenderer: () => webglControl?.acquire(),
    releaseWebglRenderer: () => webglControl?.release(),
  };

  // win32-input-mode(DECSET 9001) 감지 — ConPTY가 시작 시 `\x1b[?9001h`를 보낸다(portable-pty가
  // PSEUDOCONSOLE_WIN32_INPUT_MODE로 무조건 연다). xterm 6은 이 모드를 조용히 무시하므로
  // 여기서만 관측한다. `return false`로 기본 경로도 계속 타게 둔다(무시라서 무해).
  // 같은 핸들러에서 마우스 추적 DECSET도 본다 — 켜고 끄는 **양쪽 모두**에서 선택 스태시를 비워
  // 한 TUI 에피소드 밖으로 새지 않게 한다(아래 `onSelectionChange` 주석).
  term.parser.registerCsiHandler({ prefix: "?", final: "h" }, (params) => {
    if (params.includes(9001)) inst.win32Input = true;
    if (MOUSE_TRACKING_MODES.some((m) => params.includes(m)))
      inst.lastSelection = "";
    return false;
  });
  term.parser.registerCsiHandler({ prefix: "?", final: "l" }, (params) => {
    if (params.includes(9001)) inst.win32Input = false;
    if (MOUSE_TRACKING_MODES.some((m) => params.includes(m)))
      inst.lastSelection = "";
    return false;
  });

  // **마우스 추적 TUI 안에서는 xterm 선택이 마우스 리포트 한 번에 지워진다.** SGR 인코딩
  // (DECSET 1006)이 켜져 있으면 리포트가 `triggerDataEvent(report, true)`로 나가고
  // (xterm 6 CoreMouseService.ts:328-331), 그 `wasUserInput`이 CoreService의 onUserInput을
  // 때리며(CoreService.ts:74-76 — 주석부터가 "eg. clear selection"), SelectionService가 거기
  // 걸려 선택을 지운다(SelectionService.ts:139-143).
  //
  // 그래서 **우클릭 메뉴가 열릴 때 선택은 언제나 비어 있다.** SelectionService는 `button === 2
  // && hasSelection`이면 "컨텍스트 메뉴를 위해" 보존하려 하지만(:451-455), 같은 element에 걸린
  // 두 번째 mousedown 리스너가 버튼을 안 가리고 리포트를 쏴 그 앞에서 터뜨린다
  // (CoreBrowserTerminal.ts:779-790). `stopPropagation()`은 같은 element의 다른 리스너를 못 막는다.
  // ?1003(ANY)을 켠 앱(Claude Code 기본값 — `?1000h ?1002h ?1003h ?1006h`)에서는 그 전에
  // **버튼 없이 마우스를 움직이기만 해도** 이미 지워진다(CoreBrowserTerminal.ts:720-724).
  //
  // 결과: Shift+드래그로 선택을 만들어도 우클릭 메뉴에 [복사]가 뜨는 일이 원리적으로 없었고,
  // 메뉴는 "Shift+드래그로 선택하세요" — 그대로 해도 도달하지 못하는 안내만 그렸다.
  // 마지막으로 사용자가 만든 선택을 여기 남겨 메뉴가 그것을 복사 대상으로 쓴다(`snapshotSelection`).
  term.onSelectionChange(() => {
    const sel = term.getSelection();
    if (sel) inst.lastSelection = sel;
  });

  // OSC 52 — TUI가 "이걸 클립보드에 넣어라"로 보내는 표준 통로(vim `"+y`, tmux, helix, SSH 너머의
  // Claude Code). xterm 6은 52를 **등록조차 하지 않아**(InputHandler는 0·1·2·4·8·10~12·104·110~112만)
  // 지금까지 통째로 증발했다 — 원격에서는 복사가 무음으로 실패했다.
  // 읽기 요청("?")에는 **응답하지 않는다**: 터미널에 뜬 아무 프로그램이나 사용자 클립보드를 훔쳐
  // 가는 통로가 된다. 쓰기만 받는다.
  term.parser.registerOscHandler(52, (data) => {
    // 되그리는 중의 52 는 예전에 이미 복사된 것 — 다시 넣으면 사용자의 지금 클립보드를 옛 내용으로 덮는다.
    if (inst.replaying) return true;
    // 페이로드는 `<selection>;<base64>` — selection(c/p/s…)이 무엇이든 클립보드로 본다.
    const semi = data.indexOf(";");
    if (semi < 0) return true;
    const b64 = data.slice(semi + 1);
    if (!b64 || b64 === "?") return true;
    try {
      // atob은 latin1 바이트를 준다 — 한글은 UTF-8로 되돌려야 안 깨진다.
      const text = new TextDecoder().decode(
        Uint8Array.from(atob(b64), (c) => c.charCodeAt(0)),
      );
      // 실패는 **말한다**. TUI는 자기가 복사했다고 믿고 넘어가므로, 무음이면 사용자는
      // 한참 뒤 엉뚱한 옛 내용을 붙여넣고서야 안다(태스크 65의 그 규약).
      if (text)
        void copyText(text).then((ok) => {
          if (!ok) useUi.getState().pushToast("error", copyFailMessage());
        });
    } catch {
      /* 잘렸거나 base64가 아닌 페이로드 — 무시 */
    }
    return true;
  });

  // 마우스 프로토콜을 켠 TUI(Claude Code 등) 위에서는 휠이 PTY로 전달되고 뷰포트 스크롤이
  // 꺼진다 — Shift+휠을 뷰포트 스크롤 탈출구로 남긴다(Windows Terminal·VS Code와 동일).
  // 대체화면(alt 버퍼)은 스크롤백이 없으므로 기본 동작(↑/↓ 변환)에 맡긴다.
  term.attachCustomWheelEventHandler((ev) => {
    if (
      ev.shiftKey &&
      term.modes.mouseTrackingMode !== "none" &&
      term.buffer.active.type === "normal"
    ) {
      term.scrollLines(Math.sign(ev.deltaY) * 3);
      return false;
    }
    return true;
  });

  // macOS WKWebView 한글 IME 미러 상태(인스턴스별). imeSent = 지금 셸 입력 라인에서 "이번 한글
  // 조합 런"이 반영해 둔 꼬리 문자열(마지막으로 diff한 ta.value). ASCII/Enter/방향키 등 조합 런
  // 밖의 입력에서 리셋되어 다음 조합이 실제 라인 끝에서 새로 시작한다. keydown 핸들러가 아래에서
  // resetImeMirror를 참조하므로 attachCustomKeyEventHandler 앞에 선언한다. macOS에서만 실사용.
  let imeSent = "";
  const resetImeMirror = () => {
    imeSent = "";
    // macOS에서만 호출된다 — Linux ta.value를 지우면 WebKitGTK composition 경로가 깨진다.
    if (term.textarea) term.textarea.value = "";
  };

  term.attachCustomKeyEventHandler((e) => {
    if (e.type !== "keydown") return true;
    const k = e.key.toLowerCase();

    // Tab/Shift+Tab은 물리 키(e.code)로 IME 가드보다 "먼저" 잡는다. WebKitGTK가 Shift+Tab의
    // e.key를 "Unidentified"로 보고하면 아래 IME 가드에 걸려 핸들러가 우회되고 웹뷰 포커스가
    // 다른 요소로 튄다. e.code는 IME 무관 물리 키라 항상 "Tab". preventDefault로 포커스 이동을
    // 막고 Tab→\t / Shift+Tab→\x1b[Z 를 PTY로 보낸다(xterm은 Shift+Tab에 cancel을 안 거는 버그).
    if (e.code === "Tab" && !e.ctrlKey && !e.altKey && !e.metaKey) {
      e.preventDefault();
      if (isMacWebKit) resetImeMirror(); // 탭 완성/백탭이 라인을 다시 쓰므로 IME 미러 리셋
      ptyWrite(opts.id, e.shiftKey ? "\x1b[Z" : "\t");
      return false;
    }

    // IME 조합 중 keydown은 PTY로 흘리지 않는다 — 한글 첫 자모(ㅇ 등)만 raw로 송출되면
    // 조합이 깨진다. composition 종료 시 아래 compositionend 핸들러가 확정 문자열을 보낸다.
    // - keyCode 229: Chromium/WebKit이 IME 조합 중 keydown에 부여
    // - "Process"/"Unidentified": Safari/WKWebView가 일부 케이스에서 부여
    // - isComposing: compositionstart 이후의 keydown
    if (
      e.isComposing ||
      e.keyCode === 229 ||
      e.key === "Process" ||
      e.key === "Unidentified"
    ) {
      return false;
    }
    // Shift+Enter / Alt+Enter = 줄바꿈(Claude Code 등 TUI). xterm 기본은 Shift를 무시해 그냥
    // `\r`(=제출)을 보내고, Alt는 `\x1b\r`을 보내지만 Windows ConPTY가 그 ESC+CR을 ESC 키와
    // Enter 키 두 레코드로 쪼개 역시 줄바꿈이 안 된다. 그래서 ConPTY(9001 수신)에서는
    // win32-input-mode 레코드로, 그 외에는 VS Code·iTerm2와 같은 `\x1b\r`로 보낸다.
    if (
      e.key === "Enter" &&
      (e.shiftKey || e.altKey) &&
      !e.ctrlKey &&
      !e.metaKey
    ) {
      e.preventDefault();
      if (isMacWebKit) resetImeMirror(); // 줄이 바뀌므로 IME 미러 리셋(Tab 분기와 동일)
      ptyWrite(
        opts.id,
        isWindows && inst.win32Input
          ? win32Key(13, 28, 13, ENTER_MOD_CS) // VK_RETURN, 스캔코드 28, U+000D
          : "\x1b\r",
      );
      return false;
    }

    // macOS WKWebView 안전망: IME가 첫 keydown의 keyCode를 정상 키로 보내고 e.key에 자모를
    // 그대로 끼워주는 케이스 — 단일 비-ASCII 인쇄 문자(한글 자모/CJK 등)는 xterm으로 보내지
    // 말고 textarea(=composition 경로)에 맡긴다.
    if (
      isMacWebKit &&
      !e.ctrlKey &&
      !e.altKey &&
      !e.metaKey &&
      e.key.length === 1 &&
      e.key.charCodeAt(0) > 0x7f
    ) {
      return false;
    }

    // macOS IME(§3): 여기 도달한 keydown은 조합키(kc229/Process/Unidentified, 위에서 return)도
    // 단일 비-ASCII IME 라우팅(바로 위 return)도 아니다. 그중 "조합 런 밖에서 라인을 바꾸거나
    // 소비/커서이동하는 키"에서만 미러를 리셋한다. 맨수식키(Shift/Ctrl/Alt/Meta 단독)와 평범한
    // 인쇄 ASCII는 제외 — 후자는 input(insertText) 경로에서 리셋되고, 전자를 리셋하면 Shift+ㄱ(ㄲ)
    // 조합 도중 미러가 지워진다.
    if (isMacWebKit) {
      const rk =
        e.key === "Enter" ||
        e.key === "Backspace" ||
        e.key === "Delete" ||
        e.key === "Escape" ||
        e.key === "Home" ||
        e.key === "End" ||
        e.key === "PageUp" ||
        e.key === "PageDown" ||
        e.key.startsWith("Arrow") ||
        ((e.ctrlKey || e.metaKey || e.altKey) && e.key.length === 1);
      if (rk) resetImeMirror();
    }

    // 앱 단축키(터미널 토글 Ctrl+`, 분할 Ctrl+Shift+D/E, 닫기 Ctrl+Shift+W)는
    // PTY로 보내지 않고 window 핸들러로 흘려보낸다.
    // 터미널 토글만 세 플랫폼 공통 Ctrl+` 다(mac 의 ⌘` 는 시스템이 창 순환에 쓴다).
    if (e.ctrlKey && e.key === "`") return false;
    if (isMod(e) && e.shiftKey && ["d", "e", "w"].includes(k)) return false;
    // 프로젝트 위/아래 이동(mod+Shift+↑/↓)도 PTY로 보내지 않고 window 핸들러로 흘려보낸다.
    if (isMod(e) && e.shiftKey && (e.key === "ArrowUp" || e.key === "ArrowDown"))
      return false;
    // 모아보기 토글(mod+Shift+A) — 모아보기 그리드는 전부 터미널이라 이 통과가 닫기 경로에 필수.
    if (isMod(e) && e.shiftKey && k === "a") return false;
    // Go to Symbol(mod+Alt+N) — 터미널 포커스 중에도 window 핸들러로 흘려보낸다.
    if (isMod(e) && e.altKey && k === "n") return false;
    // Find in Files(mod+Shift+F) — 터미널 포커스 중에도 window로 버블.
    if (isMod(e) && e.shiftKey && k === "f") return false;
    // Ctrl+W: 포커스된(=이 키를 받은) 이 터미널 패널을 닫는다(Shift 없이 — Ctrl+Shift+W는
    // 기존대로 활성 패널 닫기). dispose를 키 이벤트 도중 하지 않도록 마이크로태스크로 미뤄,
    // 처리 중인 xterm을 그 자리에서 파괴하는 걸 피한다.
    // mac 에서는 **⌘W** 다. ⌃W 를 가로채면 셸의 단어 삭제(unix-word-rubout)가 죽는다 —
    // 터미널에서 가장 자주 쓰는 편집 키 중 하나라 앱이 먹으면 안 된다.
    if (isMod(e) && !e.shiftKey && !e.altKey && k === "w") {
      e.preventDefault();
      const id = opts.id;
      queueMicrotask(() => {
        const ts = useTerminals.getState();
        const tab = ts.terminals.find((t) => collectPanes(t.layout).includes(id));
        if (tab) ts.closePane(tab.id, id);
      });
      return false;
    }

    // 복사: Ctrl+Shift+C, 또는 선택영역이 있을 때 Ctrl+C (없으면 통과 → SIGINT)
    // 성공 시에만 선택을 해제한다 — 실패 시 선택을 유지하고 토스트로 알린다(무음+선택 해제면
    // 사용자는 복사가 된 줄 알고, SIGINT도 안 나가서 "복사가 안 된다"로만 체감된다).
    // **mac 은 제외한다.** 거기서 ⌃C 는 언제나 SIGINT 여야 한다 — 선택이 남아 있다는 이유로
    // 복사로 새면 "실행 중인 명령이 안 멈춘다"가 된다(복사는 ⌘C 로, 아래 블록).
    if (!isMacWebKit && e.ctrlKey && k === "c" && (e.shiftKey || term.hasSelection())) {
      copyTerminalText(opts.id, term.getSelection());
      e.preventDefault();
      return false;
    }
    // 붙여넣기: Ctrl+V / Ctrl+Shift+V — 스마트(파일·이미지→경로) 붙여넣기로 대체.
    // term_paste는 세 플랫폼 모두 실구현이다(win: clipboard-win, unix: arboard —
    // DOCS/TROUBLESHOOTING.md §6).
    // 같은 이유로 mac 제외 — ⌃V 는 터미널에서 "다음 문자를 그대로"(literal-next)다.
    if (!isMacWebKit && e.ctrlKey && k === "v") {
      e.preventDefault();
      void pasteIntoTerminal(opts.id);
      return false;
    }
    // macOS Cmd+C/Cmd+V: WKWebView 네이티브 copy/paste 커맨드의 클립보드 "쓰기"가 비-ASCII
    // (한글)를 UTF-8→MacRoman 이중인코딩으로 깨뜨린다(§7) — 가로채서 네이티브 플러그인
    // 경로(clipboard.ts)로 보낸다. Cmd+V도 잡는 이유: 읽기까지 네이티브로 통일 + 스마트
    // 붙여넣기(이미지→PNG 경로)가 macOS에서도 동작하게. Cmd+C는 선택 있을 때만(없으면 통과 —
    // 터미널에선 무해). preventDefault가 웹뷰 기본 커맨드(=깨지는 경로) 실행을 차단한다.
    if (isMacWebKit && e.metaKey && !e.ctrlKey && !e.altKey) {
      if (k === "c" && term.hasSelection()) {
        copyTerminalText(opts.id, term.getSelection());
        e.preventDefault();
        return false;
      }
      if (k === "v") {
        e.preventDefault();
        void pasteIntoTerminal(opts.id);
        return false;
      }
    }

    // WebKitGTK IME 누적 버그 우회(영문/비조합): 조합 중이 아닌 단일 인쇄 문자는 깨진
    // textarea 경로를 거치지 않고 PTY로 직접 보낸다. preventDefault로 textarea 입력 자체를
    // 막아 누적을 차단한다. Enter·Backspace·방향키 등(key.length>1)은 xterm 기본 경로로,
    // 조합 키(한글 등, isComposing)는 아래 compositionend 핸들러가 처리한다.
    if (
      isWebKitGtk &&
      !e.isComposing &&
      !e.ctrlKey &&
      !e.altKey &&
      !e.metaKey &&
      e.key.length === 1
    ) {
      e.preventDefault();
      ptyWrite(opts.id, e.key);
      return false;
    }
    return true;
  });
  term.open(host); // 분리된 host에 먼저 연다 — 실제 fit은 attach 시점에 (DOM 렌더러는 0크기 허용)

  // WebKit 계열(Linux WebKitGTK / macOS WKWebView) 한글(IME 조합) 입력 우회.
  // 두 플랫폼이 같은 WebKit이지만 IME 이벤트 모델이 다르다(진단: DOCS/TROUBLESHOOTING.md §3).
  //  - Linux WebKitGTK: 표준 composition* 발화 → compositionend 확정 문자열만 송출(기존 방식 유지).
  //  - macOS WKWebView: 한글 IME가 composition* 을 발화하지 않고 textarea input 이벤트
  //    (insertText=새 음절 / insertReplacementText=현재 음절 갱신)로만 상태를 흘린다. 이벤트별
  //    "\x7f"+data(직전 1자 삭제 가정)는 빠른 타이핑에서 이미 확정된 앞 음절을 지운다(어떡하냐→
  //    어떡냐). 근본 해결: 캡처 단계에서 읽는 ta.value(=누적된 전체 조합 라인)를 미러(imeSent)와
  //    grapheme-diff 하여 "정확한 백스페이스 수 + 추가분"만 보낸다. 음절 경계를 추측하지 않으므로
  //    IME 재분할에도 정확. ASCII는 xterm 기본 경로에 그대로 맡겨(영문 회귀 위험 최소화) 미러만 리셋.
  if ((isWebKitGtk || isMacWebKit) && term.textarea) {
    const ta = term.textarea;
    // Linux WebKitGTK: composition* 이벤트로 조합이 들어온다 — 기본 처리를 가로채고 확정
    // 문자(compositionend.data)만 PTY로 보낸다. macOS는 이 이벤트를 발화하지 않으므로 no-op.
    ta.addEventListener("compositionstart", (e) => e.stopImmediatePropagation(), true);
    ta.addEventListener("compositionupdate", (e) => e.stopImmediatePropagation(), true);
    ta.addEventListener(
      "compositionend",
      (e) => {
        e.stopImmediatePropagation();
        const data = (e as CompositionEvent).data;
        if (data) ptyWrite(opts.id, data);
        ta.value = "";
      },
      true,
    );
    // Linux WebKitGTK: 조합 input은 위 compositionend가 확정 처리 → 여기서 차단(누적 방지).
    // (macOS 처리는 아래 host 캡처 리스너 — 이 textarea 리스너는 xterm 것보다 늦게 등록돼
    //  같은 타깃에서 등록 순서상 xterm 뒤에 실행되므로, macOS 가로채기에 쓰면 xterm의 자체
    //  insertText 전송을 못 막아 한글이 이중 전송된다: ㅇ→"ㅇㅇ", 이어 \x7f야→"ㅇ야".)
    ta.addEventListener(
      "input",
      (e) => {
        const ie = e as InputEvent;
        if (ie.isComposing || ie.inputType === "insertCompositionText") {
          e.stopImmediatePropagation();
          ta.value = "";
        }
      },
      true,
    );

    // ── macOS WKWebView 한글 IME (compositionstart/update/end 미발화) ──
    // 반드시 host(조상) "캡처" 리스너로 가로챈다: 조상의 캡처 리스너는 타깃(textarea)의 어떤
    // 리스너보다도 항상 먼저 실행됨이 스펙으로 보장된다(등록 순서 무관). 여기서 stopPropagation
    // 하면 xterm의 textarea input 핸들러가 아예 호출되지 않아, xterm 가드
    // (!e.composed||!_keyDownSeen)를 통과하는 한글 insertText의 자체 전송(이중 전송 원인)을
    // 원천 차단한다.
    if (isMacWebKit) {
      host.addEventListener(
        "input",
        (e) => {
          const ie = e as InputEvent;
          if (ie.target !== term.textarea) return;
          // 진짜 composition 이벤트를 쓰는 IME(일본어 등) 안전망 — 한글은 여기 안 옴(§3).
          if (ie.isComposing || ie.inputType === "insertCompositionText") {
            e.stopPropagation();
            if (term.textarea) term.textarea.value = "";
            imeSent = "";
            return;
          }
          // ASCII(영문·숫자·기호·space)는 stop하지 않아 xterm 기본 경로가 ev.data를 보낸다.
          // 단 xterm 6은 일반 ASCII insertText에서 textarea를 비우지 않으므로(blur/Enter/Ctrl-C만)
          // resetImeMirror로 ta.value+imeSent를 함께 비워 diff 기준선을 맞춘다 — 안 하면 다음
          // 한글이 직전 런을 통째로 재전송한다("이거 실행"→"이거 이거 실행"). xterm _inputEvent는
          // ev.data를 읽으므로 ta.value를 비워도 이 ASCII 문자는 정상 전달된다.
          if (ie.inputType === "insertText" && ie.data && isAsciiStr(ie.data)) {
            resetImeMirror();
            return;
          }
          // 한글(비-ASCII) 새 음절(insertText) 또는 현재 음절 갱신(insertReplacementText):
          // stopPropagation으로 xterm 도달을 차단(이중 전송·textarea 클리어 방지) → ta.value가
          // 조합 런 전체를 누적 → 미러와 diff해 정확한 델타만 PTY로 보낸다(data가 null/""인
          // decommit이어도 ta.value로 판단하므로 안전).
          if (
            ie.inputType === "insertText" ||
            ie.inputType === "insertReplacementText"
          ) {
            e.stopPropagation();
            const next = (ie.target as HTMLTextAreaElement).value;
            const delta = imeLineDelta(imeSent, next);
            imeSent = next;
            if (delta) ptyWrite(opts.id, delta);
          }
        },
        true,
      );
      // 포커스 상실 시 조합 문맥이 사라지므로 미러 리셋(다음 포커스+입력이 깨끗이 시작).
      ta.addEventListener("blur", () => resetImeMirror(), true);

      // Cmd+C/V 키다운 가로채기의 보조 안전망 — 메뉴(Edit→복사/붙여넣기) 등 키다운을 거치지
      // 않는 경로도 copy/paste "이벤트"는 발화한다. 조상(host) 캡처는 타깃(xterm textarea)의
      // 리스너·웹뷰 기본 동작보다 먼저 개입이 보장되므로, 여기서 깨지는 WebKit 클립보드 경로를
      // 차단하고 네이티브 플러그인 경로로 대체한다.
      host.addEventListener(
        "copy",
        (e) => {
          const sel = term.getSelection();
          if (!sel) return; // 선택 없으면 기본 동작(사실상 no-op)에 맡긴다
          e.preventDefault();
          e.stopPropagation();
          // 결과를 버리지 않는다 — 여기서 실패하면 웹뷰 기본 복사도 막아 둔 뒤라 아무 일도
          // 안 일어난 것처럼 보인다(태스크 65 §2 #5).
          copyTerminalText(opts.id, sel);
        },
        true,
      );
      host.addEventListener(
        "paste",
        (e) => {
          e.preventDefault();
          e.stopPropagation();
          void pasteIntoTerminal(opts.id);
        },
        true,
      );
    }
  }

  registry.set(opts.id, inst);

  // 출력: Channel(raw bytes) → xterm. 멀티바이트 경계 안전을 위해 바이트 그대로 write.
  // 채널 생성은 코어의 attachOutputChannel 한 곳에서만 한다 — 재연결도 같은 함수를 쓴다.
  // **채널 재사용 금지**의 이유가 그 함수 주석에 있다(재사용하면 출력이 영구히 멎는다).
  // attach 는 이 xterm 이 빈 채로 살아 있는 PTY 에 붙는 것 — 첫 메시지로 그동안의 화면을 받는다(replay).
  const channel = attachOutputChannel(inst, !!opts.attach);

  // attach=새 창이 살아있는 PTY 출력만 이어받음(term_attach), 아니면 새 PTY spawn(term_open).
  const startCmd = opts.attach
    ? invoke("term_attach", { termId: opts.id, replay: true, onData: channel })
    : invoke("term_open", {
        termId: opts.id,
        projectId: opts.projectId,
        cols: term.cols || 80,
        rows: term.rows || 24,
        label: opts.label ?? null,
        home: isHomePane(opts.id),
        sshHostId: sshHostIdOfPane(opts.id),
        onData: channel,
      });
  void startCmd.catch((e: unknown) => {
    inst.status = "exited";
    // errorMessage는 IpcError({code,message,...})까지 푼다 — String(e)로는 "[object Object]"가
    // 찍혀 원인이 통째로 가려진다(실제로 겪음: term_attach의 "세션을 찾을 수 없습니다"가 묻혔다).
    term.writeln(
      `\r\n\x1b[31m${currentMessages().lib.terminal.connectFailed(errorMessage(e))}\x1b[0m`,
    );
  });

  // 입력·리사이즈는 **open 완료 뒤부터** 보낸다. term_open은 셸 spawn이 끝나야 세션을
  // 등록하는데(Windows ConPTY+PowerShell은 수백 ms), xterm은 분리된 host에서 80x24로 시작하고
  // fit은 attach 후 다음 프레임에 돌아서 첫 term_resize가 거의 항상 이긴다 — 세션이 없어
  // "세션을 찾을 수 없습니다"로 조용히 버려지고 재시도가 없어 **PTY가 80x24로 박제**됐다.
  // 셸 프롬프트는 멀쩡해 보여 못 알아채다가, TUI(claude 등)를 띄우는 순간 화면 좌상단
  // 80x24 영역에 UI가 통째로 구겨져 그려진다(실사례). 실패(스폰 불가)는 무해 no-op으로 흘린다.
  const opened = startCmd.then(
    () => {},
    () => {},
  );
  // 첫 키 입력도 같은 레이스가 가능하므로 쓰기 체인을 open으로 시드한다. open이 끝나면 그동안
  // 모인 입력을 한 번에 내보낸다(없으면 항목을 지운다 — ptyWrite의 정리 규칙과 동일).
  writeChains.set(opts.id, opened);
  void opened.then(() => {
    if (writeChains.get(opts.id) === opened) flushPending(opts.id);
  });

  // 첫 입력을 **셸이 프롬프트를 찍은 뒤에** 보낸다. 프롬프트 전에 쓰면 셸 초기화가 삼킬 수 있다
  // (pwsh PSReadLine). 단 `onWriteParsed` 첫 발화 = 셸 출력이 아니다 — Windows ConPTY는
  // spawn 직후 `\x1b[?9001h`를 무조건 보낸다(:238-243). 그 발화에 보내면 우리가 피하려던
  // 극초기 구간 그대로다. 그래서 **화면에 글자가 생겼는지**로 판정한다.
  // 입력은 **실제로 뜬 셸**의 문법으로 만든다 — term_open이 폴백으로 다른 셸을 골랐을 수 있어
  // 예약 시점엔 알 수 없다(lib/terminal.ts formatInitialInput·formatAgentResume). null이면 안 보낸다.
  const sendAfterPrompt = (compose: (shell: string) => string | null) => {
    let off: { dispose: () => void } | null = null;
    let timer = 0;
    const send = () => {
      off?.dispose();
      off = null;
      clearTimeout(timer);
      // 실패한 open에는 보내지 않는다 — 세션이 없어 쓰기는 버려지고 프롬프트 기록에 유령
      // 항목만 남는다(실패 배너 writeln 자체가 파싱을 유발해 여기까지 온다).
      void startCmd.then(
        (opened) => {
          const data = compose((opened as { shell?: string } | null)?.shell ?? "");
          if (data) ptyWrite(opts.id, data);
        },
        () => {},
      );
    };
    const hasGlyph = () => {
      const b = term.buffer.active;
      const end = b.baseY + term.rows;
      for (let i = 0; i <= end; i++) {
        if (b.getLine(i)?.translateToString(true).trim()) return true;
      }
      return false;
    };
    // 재개는 take 응답 뒤에 걸리므로 그 사이 프롬프트가 이미 찍혔을 수 있다.
    if (hasGlyph()) {
      send();
      return;
    }
    off = term.onWriteParsed(() => {
      if (hasGlyph()) send();
    });
    // 끝내 아무 글자도 안 찍는 셸(조용한 초기화)에서도 명령을 잃지 않게 상한을 둔다. 3초는 **셸이 뜬 뒤부터** 센다 —
    // 부팅 때 모아보기 칸이 한꺼번에 셸을 띄우면 term_open 자체가 3초를 넘겨(실측 ≈4.5s), 생성 시점부터 세면 프롬프트
    // 전에 써서 PSReadLine 초기화가 재개 명령을 삼킨다(재개는 이미 꺼냈으니 그대로 사라진다).
    void startCmd.then(
      () => {
        if (off) timer = window.setTimeout(send, 3000);
      },
      () => {},
    );
  };

  // 예약된 초기 입력("Claude Code 세션으로 새 터미널" — lib/terminal.ts queueInitialInput)을
  // 이 창이 소비한다. attach는 남의 세션을 이어받는 것뿐이라 소비하지 않는다 — open한 창이 보낸다.
  // 재개(지난 실행에서 이 터미널에 떠 있던 Claude·Codex — 태스크 78)도 같은 규칙: open한 창이 한 번만 꺼낸다.
  const initial = opts.attach ? null : takeInitialInput(opts.id);
  if (initial) {
    sendAfterPrompt((shell) => {
      const line = formatInitialInput(initial, shell);
      if (!line)
        warnResume(`셸 한 줄로 못 옮기는 세션이라 건너뜀 term=${opts.id.slice(0, 8)} shell=${shell}`); // i18n-ok: 로그
      return line;
    });
    // 방금 사용자가 명시적으로 띄운 것이 이긴다 — 남은 재개는 버린다(다음 open에서 엉뚱하게 살아나지 않게).
    void ipc.agentResumeForget(opts.id).catch((e: unknown) =>
      warnResume(`forget 실패 term=${opts.id.slice(0, 8)}: ${errorMessage(e)}`), // i18n-ok: 로그
    );
  } else if (!opts.attach) {
    void ipc
      .agentResumeTake(opts.id)
      .then(async (rec) => {
        // 그 사이 닫힌 터미널이면 보낼 곳이 없다(닫기가 dropPane → forget 으로 백엔드 기록도 지운다).
        if (!rec || registry.get(opts.id) !== inst) return;
        // 홈 탭은 셸이 프로젝트 폴더에서 시작하지 않는다 — "" 면 formatAgentResume 이 늘 이동한다.
        const root = isHomePane(opts.id) ? "" : await projectRootOf(opts.projectId);
        sendAfterPrompt((shell) => {
          const line = formatAgentResume(rec, shell, root);
          if (!line)
            warnResume(`셸 한 줄로 못 옮기는 세션이라 건너뜀 term=${opts.id.slice(0, 8)} shell=${shell}`); // i18n-ok: 로그
          return line;
        });
      })
      .catch((e: unknown) =>
          warnResume(`take 실패 term=${opts.id.slice(0, 8)}: ${errorMessage(e)}`), // i18n-ok: 로그
      );
  }

  // 입력 → PTY stdin
  // 주의: 여기서 IME 미러를 리셋하면 안 된다 — onData에는 키 입력만 아니라 xterm의 "자동응답"
  // (커서위치 \x1b[?..R, DA, 포커스 \x1b[I/O, 마우스 리포트)이 상시 흐른다(TUI/프롬프트가 초당
  // 수십 회 질의). 제어바이트 매칭으로 리셋하면 한글 조합 도중 미러+textarea가 계속 지워져
  // 입력이 깨진다(자모 파편·중복). 리셋은 keydown 목록/ASCII input/blur가 담당한다.
  // 되그리는 동안(inst.replaying)은 보내지 않는다 — 옛 출력 속 질의(ConPTY 시작 때의 DA1 등)에 xterm 이
  // 또 답하면 그 응답이 셸 입력줄에 글자로 찍힌다. 수십 ms 라 그 사이의 키 입력을 잃는 건 감수한다.
  term.onData((data) => {
    if (!inst.replaying) ptyWrite(opts.id, data);
  });
  // 리사이즈 → ConPTY. 체인을 open으로 시드해 **term_open 완료 뒤부터** 나가게 한다(위 주석의
  // "PTY가 80x24로 박제" 레이스). 순서 보장·정리 규칙은 ptyResize가 맡는다.
  resizeChains.set(opts.id, opened);
  void opened.then(() => {
    if (resizeChains.get(opts.id) === opened) resizeChains.delete(opts.id);
  });
  term.onResize(({ cols, rows }) => ptyResize(opts.id, cols, rows));

  return inst;
}
