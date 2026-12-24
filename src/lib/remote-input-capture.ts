// 원격 뷰어 창의 입력 수집(DOCS/remote-desktop-design.md §7.2·§7.3) — canvas 위 키·마우스·휠을
// `RemoteInputEvent` 묶음으로 만든다. 여기서는 **받은 그대로** 싣는다: 수식키 자리 바꿈 · 키 반복 규칙 ·
// macOS 의 ⌘ keyup 보정은 Rust(`remote/core` 의 key_fixups · keymap)가 한다.
import type { ErrorCode, RemoteInputEvent, RemoteOs } from "./ipc";

/** 정규화 좌표의 끝값 — Rust `pointer.rs` 의 NORMALIZED_MAX. */
export const REMOTE_POINTER_NORMALIZED_MAX = 65535;
/** 묶음 하나의 상한 — Rust `wire::INPUT_EVENTS_PER_BATCH_MAX`. 넘는 것은 다음 묶음으로 넘긴다. */
export const REMOTE_INPUT_BATCH_MAX = 256;
/** 버튼 번호는 0~4 만 보낸다 — Rust `wire::MOUSE_BUTTON_COUNT`. */
export const REMOTE_MOUSE_BUTTON_COUNT = 5;

// 휠 배율 — 와이어 단위는 "휠 한 칸 = 120". WebView2(Chromium)는 한 칸에 deltaY 100px 을 준다.
// WKWebView · WebKitGTK 의 값은 아직 재지 않았다(설계 §12.1 I4) — 재고 나면 이 셋만 고친다.
export const REMOTE_WHEEL_UNITS_PER_PIXEL = 1.2;
export const REMOTE_WHEEL_UNITS_PER_LINE = 40;
export const REMOTE_WHEEL_UNITS_PER_PAGE = 960;

/** 앞 묶음의 응답을 이만큼 기다려도 안 오면 유실로 보고 다음 묶음을 보낸다(WebView2 는 invoke 응답을 드물게 잃는다 — ipc.ts). */
const REMOTE_INPUT_REPLY_WAIT_MS = 500;
/** 보내기가 실패하면 이만큼 쉬고 떼기를 다시 보낸다 — 뷰어 net 의 대기열이 찬 동안(BUSY)은 호출이 곧바로 실패해서, 쉬지 않으면 실패가 IPC 왕복 속도로 돈다. */
export const REMOTE_INPUT_RETRY_WAIT_MS = 250;
/** "접속이 없다"는 답 — Rust `remote_viewer_link.rs` 의 viewer_net_send. */
const REMOTE_VIEWER_NOT_CONNECTED: ErrorCode = "NOT_FOUND";

export interface RemoteVideoRect {
  left: number;
  top: number;
  width: number;
  height: number;
}

/**
 * `object-fit: contain` 으로 그린 영상이 요소 상자 안에서 차지하는 사각형(레터박스 제외), 상자 왼쪽 위 기준.
 * 크기가 하나라도 0 이하면 null.
 */
export function remoteVideoRectInBox(
  boxWidth: number,
  boxHeight: number,
  videoWidth: number,
  videoHeight: number,
): RemoteVideoRect | null {
  if (!(boxWidth > 0 && boxHeight > 0 && videoWidth > 0 && videoHeight > 0)) return null;
  // 꽉 차는 축은 상자 값을 그대로 쓴다(배율을 곱했다 나누면 1000 이 1000.0000000000001 이 된다).
  const widthBound = boxWidth * videoHeight <= boxHeight * videoWidth;
  const width = widthBound ? boxWidth : (boxHeight * videoWidth) / videoHeight;
  const height = widthBound ? (boxWidth * videoHeight) / videoWidth : boxHeight;
  return { left: (boxWidth - width) / 2, top: (boxHeight - height) / 2, width, height };
}

/**
 * 상자 안의 점 → 원격 화면 기준 0~65535. `inside` 가 false 면 영상 밖(레터박스 · 상자 밖)이고 x·y 는
 * 가장 가까운 가장자리로 당긴 값이다(버튼을 누른 채 밖으로 끌 때 쓴다).
 */
export function remotePointerToNormalized(
  offsetX: number,
  offsetY: number,
  rect: RemoteVideoRect,
): { x: number; y: number; inside: boolean } {
  const fx = (offsetX - rect.left) / rect.width;
  const fy = (offsetY - rect.top) / rect.height;
  const toUnit = (f: number) =>
    Math.round(Math.min(1, Math.max(0, f)) * REMOTE_POINTER_NORMALIZED_MAX);
  return { x: toUnit(fx), y: toUnit(fy), inside: fx >= 0 && fx < 1 && fy >= 0 && fy < 1 };
}

/**
 * 화면(client) 좌표 → 원격 0~65535. `canvasBox` 는 canvas 의 getBoundingClientRect 다 — 맞춤 모드가 무엇이든 이 하나로 된다:
 * 2D 창에 맞춤은 canvas 가 상자를 채우고 영상이 그 안에 object-contain 이고, WebGL 창에 맞춤 · 배율은 canvas 자체가 영상의
 * 사각형이다(배율에서 스크롤하면 left · top 이 음수가 되고 폭이 창보다 크다). 영상 크기를 모르면 null.
 */
export function remotePointerFromClient(
  clientX: number,
  clientY: number,
  canvasBox: { left: number; top: number; width: number; height: number },
  videoSize: { width: number; height: number },
): { x: number; y: number; inside: boolean } | null {
  const rect = remoteVideoRectInBox(canvasBox.width, canvasBox.height, videoSize.width, videoSize.height);
  return rect ? remotePointerToNormalized(clientX - canvasBox.left, clientY - canvasBox.top, rect) : null;
}

/** 포인터 이벤트의 수식키 플래그와 짝지을 물리 키 — 보정으로 누를 때는 왼쪽 키를 쓴다. */
const REMOTE_MODIFIER_CODES = {
  ctrl: ["ControlLeft", "ControlRight"],
  shift: ["ShiftLeft", "ShiftRight"],
  alt: ["AltLeft", "AltRight"],
} as const;
export type RemoteModifier = keyof typeof REMOTE_MODIFIER_CODES;

export function remoteKeyCodeIsModifier(code: string): boolean {
  return Object.values(REMOTE_MODIFIER_CODES).some((codes) => (codes as readonly string[]).includes(code));
}

/**
 * 포인터 이벤트가 "수식키가 눌려 있다"고 하는데 이 창이 그 키의 누름을 보낸 적이 없을 때(포커스가 오기 전에 누른 Shift ·
 * 핀치 줌 — Chromium 은 Ctrl 키 없이 ctrlKey 가 붙은 wheel 을 준다) 그 이벤트를 [누름, 이벤트, 뗌]으로 감쌀 키 이벤트.
 * 같은 묶음에서 짝을 지어 원격에 수식키가 눌린 채 남지 않는다. 반대 방향(보냈는데 플래그가 없다)은 고치지 않는다 — 놓친 keyup 은
 * blur 의 전부 떼기가 맡는다.
 */
export function remoteModifierWrap(
  flags: { ctrlKey: boolean; shiftKey: boolean; altKey: boolean },
  heldCodes: ReadonlySet<string>,
  modifiers: readonly RemoteModifier[],
): { before: RemoteInputEvent[]; after: RemoteInputEvent[] } {
  const before: RemoteInputEvent[] = [];
  const after: RemoteInputEvent[] = [];
  for (const modifier of modifiers) {
    const on = modifier === "ctrl" ? flags.ctrlKey : modifier === "shift" ? flags.shiftKey : flags.altKey;
    const codes = REMOTE_MODIFIER_CODES[modifier];
    if (!on || codes.some((code) => heldCodes.has(code))) continue;
    before.push({ t: "key", code: codes[0], down: true, repeat: false });
    after.unshift({ t: "key", code: codes[0], down: false, repeat: false });
  }
  return { before, after };
}

export interface RemoteWheelRemainder {
  x: number;
  y: number;
}

/**
 * DOM 휠 델타를 와이어 단위(한 칸 = 120)로 바꿔 **누적**하고, 정수로 찬 만큼만 내보낸다. 트랙패드는 한 칸에
 * 못 미치는 델타를 여러 번 주므로 버리면 스크롤이 사라지고, 매번 올림하면 몇 배로 빨라진다.
 */
export function accumulateRemoteWheel(
  remainder: RemoteWheelRemainder,
  deltaX: number,
  deltaY: number,
  deltaMode: number,
): { remainder: RemoteWheelRemainder; dx: number; dy: number } {
  // WheelEvent.deltaMode: 0 = 픽셀, 1 = 줄, 2 = 쪽.
  const unitsPerDelta =
    deltaMode === 1
      ? REMOTE_WHEEL_UNITS_PER_LINE
      : deltaMode === 2
        ? REMOTE_WHEEL_UNITS_PER_PAGE
        : REMOTE_WHEEL_UNITS_PER_PIXEL;
  const step = (carried: number, delta: number) => {
    const total = carried + (Number.isFinite(delta) ? delta * unitsPerDelta : 0);
    // 와이어의 dx·dy 는 i16 이다.
    const whole = Math.min(32767, Math.max(-32768, Math.trunc(total)));
    // 잘린 만큼(i16 을 넘는 몫)은 버린다 — 나머지에 쌓아 두면 손을 뗀 뒤에도 스크롤이 이어진다.
    return { whole, rest: total - Math.trunc(total) };
  };
  const x = step(remainder.x, deltaX);
  const y = step(remainder.y, deltaY);
  return { remainder: { x: x.rest, y: y.rest }, dx: x.whole, dy: y.whole };
}

/**
 * 보낼 수 있는 키인가. `key` · `isComposing` 은 보지 않는다 — IME 가 조합 중이어도 호스트에는 물리 키를 보내고
 * 조합은 호스트의 IME 가 한다. 물리 위치를 모르는 키(가상 키보드 등)만 뺀다.
 */
export function remoteKeyCodeIsSendable(code: string): boolean {
  return code !== "" && code !== "Unidentified";
}

/**
 * 이 키가 한/영 키이고, 키 위치 대신 "한/영을 바꿔라"(`hangulToggle`)로 보내야 하는가. Rust 가 아니라 여기서 가르는 까닭: 한국어 배열의
 * 한/영 키는 `code` 가 오른쪽 Alt(`AltRight`)와 같고 `key`(`HangulMode`)로만 구분되는데(2026-12-16 VM 실측, Edge 158), `key` 는 와이어에 없다.
 * - macOS 호스트: `AltRight` 는 자리 바꿈으로 오른쪽 ⌘ 가 되고 `Lang1` 은 일본어 가나 키라 둘 다 전환이 안 된다.
 * - Windows 호스트: `AltRight` 는 한국어 배열이 한/영으로 받으니 그대로 보낸다. `Lang1`(Mac 에 꽂은 한국어 키보드)의 스캔코드는 그 배열이 모른다.
 * - Linux 호스트: 둘 다 그대로 — 사용자가 오른쪽 Alt 를 전환 키로 정해 둘 수 있다.
 */
export function remoteKeyIsHangulToggle(key: string, code: string, hostOs: RemoteOs): boolean {
  if (hostOs === "linux") return false;
  return code === "Lang1" || (hostOs === "macos" && key === "HangulMode");
}

/** 뷰어 키보드의 Lock 켜짐 — `KeyboardEvent.getModifierState`. */
export interface RemoteLockState {
  caps: boolean;
  num: boolean;
}

/**
 * 이 키 이벤트 **앞에** `lockState` 로 보낼 켜짐(설계서 rustdesk-adoption §8 L) — 보낼 것이 없으면 null. Lock 키가 아닌 키의 keydown
 * 에서만 읽고, 마지막에 보낸 값과 다를 때만 보낸다(`lastSent` null = 이 수집에서 아직 보낸 적 없음). Lock 키 자신의 이벤트에서는
 * 읽지 않는다 — 그 키는 그대로 건너가 원격을 뒤집으므로 켜짐까지 같이 보내면 두 번 뒤집힌다. 원격의 지금 상태와 맞는지는 호스트가 본다.
 */
export function remoteLockStateBeforeKey(
  code: string,
  down: boolean,
  now: RemoteLockState,
  lastSent: RemoteLockState | null,
): RemoteLockState | null {
  if (!down || code === "CapsLock" || code === "NumLock") return null;
  if (lastSent && lastSent.caps === now.caps && lastSent.num === now.num) return null;
  return now;
}

function remoteInputEventSkipsFrame(event: RemoteInputEvent): boolean {
  return event.t === "key" || event.t === "button" || event.t === "hangulToggle";
}

/** 대기열에 더한다. 연달아 온 이동은 마지막 것만 남긴다 — 버튼·키 사이의 순서는 그대로다. */
export function appendRemoteInputEvent(queue: RemoteInputEvent[], event: RemoteInputEvent): void {
  if (event.t === "move" && queue.length > 0 && queue[queue.length - 1].t === "move") {
    queue[queue.length - 1] = event;
    return;
  }
  queue.push(event);
}

/**
 * 보내기가 실패한 뒤 호스트의 키를 전부 떼야 하는가. 버린 묶음에 keyup 이나 떼기가 있었으면 호스트에 키가 눌린 채 남고,
 * 세션 중에는 그것을 풀 다른 계기가 없다. "접속이 없다"만 뺀다 — 그때는 호스트의 도우미가 세션을 끝내며 전부 뗐고(T17),
 * 다시 보내도 같은 답만 돌아온다.
 */
export function remoteInputSendFailureNeedsRelease(error: unknown): boolean {
  const notConnected =
    typeof error === "object" && error !== null && "code" in error && error.code === REMOTE_VIEWER_NOT_CONNECTED;
  return !notConnected;
}

export interface RemoteInputCaptureHooks {
  hostOs: RemoteOs;
  /** 지금 canvas 에 그려진 원격 화면의 크기 — 아직 없으면 null(포인터 입력을 보내지 않는다). */
  videoSize(): { width: number; height: number } | null;
  sendInputBatch(events: RemoteInputEvent[]): Promise<void>;
  releaseAll(): Promise<void>;
  onSendFailure(command: "input" | "release_all", error: unknown): void;
  /** 키 누름(반복 제외) · 버튼 누름 · 휠 — 입력 → 화면 지연을 재는 시작점. DOM 이벤트를 받은 시각이라 rAF · 전송 대기도 지연에 든다. */
  onUserInput(nowMs: number): void;
}

/**
 * canvas 에 입력 수집을 건다. 돌려주는 함수가 걷는다. 제어 권한이고 화면이 살아 있을 때만 건다 —
 * 보기 전용 · 일시정지 · 끊김에서는 걸지 않는 것이 "입력을 보내지 않는다"의 구현이다.
 */
export function attachRemoteInputCapture(
  canvas: HTMLCanvasElement,
  hooks: RemoteInputCaptureHooks,
): () => void {
  const queue: RemoteInputEvent[] = [];
  const heldButtons = new Set<number>();
  // 이 창이 누름을 보내고 아직 뗌을 보내지 않은 키 — 수식키는 remoteModifierWrap 이, 나머지는 걷을 때 떼기가 필요한지 본다.
  const heldKeyCodes = new Set<string>();
  let wheelRemainder: RemoteWheelRemainder = { x: 0, y: 0 };
  // 마지막으로 보낸 Lock 켜짐(remoteLockStateBeforeKey). 수집을 다시 걸면(재접속 · 화면 재개) 새 값으로 시작하고, blur · 보내기 실패
  // (dropUnsentAndRelease)에서도 지운다 — 포커스가 없는 동안 원격 사용자가 Lock 키를 눌렀을 수 있다.
  let lastSentLock: RemoteLockState | null = null;
  let releasePending = false;
  let frameRequest = 0;
  // 앞 묶음이 끝난 뒤에 다음 것을 보낸다 — Rust 의 async 커맨드는 호출 순서대로 돈다는 보장이 없어서,
  // 겹쳐 보내면 keyup 이 keydown 을 앞질러 호스트에 키가 눌린 채 남을 수 있다.
  let inFlightSinceMs: number | null = null;
  // 실패 뒤 다시 보내기를 기다리는 타이머 — 0 이 아니면 그때까지 아무것도 보내지 않는다.
  let retryTimer = 0;
  let detached = false;

  // 아직 안 보낸 입력을 버리고 호스트에서 전부 떼게 한다. 버린 입력이 떼기 뒤에 도착하면 뗀 키가 다시 눌린다.
  const dropUnsentAndRelease = () => {
    queue.length = 0;
    heldButtons.clear();
    heldKeyCodes.clear();
    wheelRemainder = { x: 0, y: 0 };
    // 버린 묶음에 lockState 가 들었을 수 있다 — 다음 키에서 다시 보낸다.
    lastSentLock = null;
    releasePending = true;
  };

  // 걷은 뒤에도 돈다: blur 가 예약한 떼기가 앞 묶음의 응답을 기다리는 사이에 걷히면(툴바의 일시정지를 누른 순간)
  // 그 떼기는 그래도 나가야 한다. 걷을 때 대기열을 비우므로 걷은 뒤에 나갈 수 있는 것은 떼기뿐이다.
  const sendNext = () => {
    if (retryTimer !== 0) return;
    if (inFlightSinceMs !== null && performance.now() - inFlightSinceMs < REMOTE_INPUT_REPLY_WAIT_MS) return;
    let command: "input" | "release_all";
    let sent: Promise<void>;
    if (releasePending) {
      releasePending = false;
      command = "release_all";
      sent = hooks.releaseAll();
    } else if (queue.length > 0) {
      command = "input";
      sent = hooks.sendInputBatch(queue.splice(0, REMOTE_INPUT_BATCH_MAX));
    } else {
      return;
    }
    const startedAtMs = performance.now();
    inFlightSinceMs = startedAtMs;
    sent
      .catch((e: unknown) => {
        hooks.onSendFailure(command, e);
        // 유실로 보고 넘어간 호출의 늦은 실패(응답만 잃은 것)는 그 뒤에 보낸 입력을 건드리지 않는다.
        if (inFlightSinceMs !== startedAtMs || !remoteInputSendFailureNeedsRelease(e)) return;
        // 실패한 묶음은 이미 대기열에서 꺼냈다 — 그 안의 keyup · 떼기가 사라졌으니 성공할 때까지 떼기를 다시 보낸다.
        dropUnsentAndRelease();
        retryTimer = window.setTimeout(() => {
          retryTimer = 0;
          sendNext();
        }, REMOTE_INPUT_RETRY_WAIT_MS);
      })
      .finally(() => {
        // 유실로 보고 넘어간 뒤 늦게 온 응답이 지금 날아가 있는 호출의 표시를 지우면 안 된다.
        if (inFlightSinceMs === startedAtMs) inFlightSinceMs = null;
        // 떼기는 다음 프레임을 기다리지 않는다 — 창이 최소화되면 requestAnimationFrame 이 오지 않는다.
        if (releasePending) sendNext();
        else {
          // 기다리던 키 · 버튼도 마찬가지다 — 창이 가려지거나 컴포지터가 밀리면 rAF 가 늦거나 오지 않는다. Linux 호스트는 자동 반복을
          // 호스트가 만들어서, 누름이 나간 뒤 뗌이 rAF 를 기다리는 동안 글자가 되풀이된다(2026-12-24 VM 실기).
          if (queue.some(remoteInputEventSkipsFrame)) sendNext();
          scheduleSend();
        }
      });
  };

  const scheduleSend = () => {
    if (detached || frameRequest !== 0 || queue.length === 0) return;
    frameRequest = requestAnimationFrame(() => {
      frameRequest = 0;
      sendNext();
      // 앞 묶음이 아직 날아가 있어 못 보냈으면 다음 프레임에 다시 본다.
      scheduleSend();
    });
  };

  const enqueue = (event: RemoteInputEvent) => {
    appendRemoteInputEvent(queue, event);
    // 키 · 버튼은 다음 프레임을 기다리지 않는다 — 이동 · 휠과 달리 브라우저가 프레임에 맞춰 주지 않아 rAF 를 기다리면 0~16.7ms 를 그냥 버린다.
    // 앞 묶음이 날아가 있으면 sendNext 가 물러나고 그 응답이(답을 잃었으면 500ms 뒤 rAF 가) 이어 보낸다(그 앞에 쌓인 이동도 같은 묶음으로 순서대로 나간다).
    if (remoteInputEventSkipsFrame(event)) sendNext();
    scheduleSend();
  };

  // 수식키 보정으로 감싼 것은 한꺼번에 넣고 나서 보낸다 — 하나씩 넣으면 첫 키가 혼자 먼저 나가 짝이 다른 묶음으로 갈라진다.
  const enqueueWrapped = (wrap: { before: RemoteInputEvent[]; after: RemoteInputEvent[] }, events: RemoteInputEvent[]) => {
    if (wrap.before.length === 0) {
      for (const event of events) enqueue(event);
      return;
    }
    for (const event of [...wrap.before, ...events, ...wrap.after]) appendRemoteInputEvent(queue, event);
    sendNext();
    scheduleSend();
  };

  const pointerAt = (e: MouseEvent) => {
    const size = hooks.videoSize();
    return size ? remotePointerFromClient(e.clientX, e.clientY, canvas.getBoundingClientRect(), size) : null;
  };

  const onKey = (e: KeyboardEvent) => {
    // WebView 가 먹는 기본 동작(F5 · Ctrl+R · Ctrl+P · F12 · Ctrl+F · Tab 의 포커스 이동)을 막는다 — 그 키는 원격 PC 의 것이다.
    // Windows 의 Win 키는 이것으로 못 막는다(셸이 먼저 먹는다) — Rust 의 저수준 훅이 가로채 원격으로 보내므로 여기로 오지 않고,
    // Win 을 누른 동안의 R · E 같은 키만 평소처럼 여기로 와서 원격에서 Win+R 이 된다(remote_viewer_system_keys.rs).
    e.preventDefault();
    if (!remoteKeyCodeIsSendable(e.code)) return;
    const down = e.type === "keydown";
    if (remoteKeyIsHangulToggle(e.key, e.code, hooks.hostOs)) {
      // 누를 때 한 번 — 반복과 뗌은 보낼 것이 없다(호스트가 누름 · 뗌을 한 묶음에 넣는다).
      if (down && !e.repeat) {
        hooks.onUserInput(performance.now());
        enqueue({ t: "hangulToggle" });
      }
      return;
    }
    if (down) heldKeyCodes.add(e.code);
    else heldKeyCodes.delete(e.code);
    if (down && !e.repeat) hooks.onUserInput(performance.now());
    const lock = remoteLockStateBeforeKey(
      e.code,
      down,
      { caps: e.getModifierState("CapsLock"), num: e.getModifierState("NumLock") },
      lastSentLock,
    );
    if (lock) {
      lastSentLock = lock;
      // 키와 같은 묶음으로 나가게 대기열에만 넣는다 — 아래 enqueue 가 보낸다.
      appendRemoteInputEvent(queue, { t: "lockState", caps: lock.caps, num: lock.num });
    }
    enqueue({ t: "key", code: e.code, down, repeat: down && e.repeat });
  };

  const onMouseDown = (e: MouseEvent) => {
    // preventDefault 가 포커스 이동도 막으므로 직접 준다(키 입력은 포커스가 canvas 에 있을 때만 잡힌다).
    e.preventDefault();
    canvas.focus();
    const at = pointerAt(e);
    if (!at || !at.inside || e.button < 0 || e.button >= REMOTE_MOUSE_BUTTON_COUNT) return;
    heldButtons.add(e.button);
    hooks.onUserInput(performance.now());
    enqueueWrapped(remoteModifierWrap(e, heldKeyCodes, ["shift", "ctrl", "alt"]), [
      { t: "move", x: at.x, y: at.y },
      { t: "button", n: e.button, down: true },
    ]);
  };

  // 이동과 버튼 떼기는 window 에서 듣는다 — 누른 채 canvas 밖으로 끌고 나가도 끝까지 따라가야 한다.
  const onMouseMove = (e: MouseEvent) => {
    if (heldButtons.size === 0 && e.target !== canvas) return;
    const at = pointerAt(e);
    // 영상 밖은 보내지 않는다. 버튼을 누른 채면 가장자리로 당겨 보낸다(끝까지 끌어 선택하기 · 스크롤바 끌기).
    if (!at || (!at.inside && heldButtons.size === 0)) return;
    enqueue({ t: "move", x: at.x, y: at.y });
  };

  const onMouseUp = (e: MouseEvent) => {
    if (!heldButtons.delete(e.button)) return;
    e.preventDefault();
    const at = pointerAt(e);
    if (at) enqueue({ t: "move", x: at.x, y: at.y });
    // 누름을 보낸 버튼의 뗌은 어디서 떼든 보낸다 — 안 보내면 호스트에서 버튼이 눌린 채 남는다.
    enqueue({ t: "button", n: e.button, down: false });
  };

  const onWheel = (e: WheelEvent) => {
    e.preventDefault();
    const at = pointerAt(e);
    if (!at || !at.inside) return;
    const wheel = accumulateRemoteWheel(wheelRemainder, e.deltaX, e.deltaY, e.deltaMode);
    wheelRemainder = wheel.remainder;
    if (wheel.dx === 0 && wheel.dy === 0) return;
    hooks.onUserInput(performance.now());
    // 핀치 줌 · 포커스 전에 누른 Ctrl 만 — Shift+휠은 브라우저가 이미 가로 휠(deltaX)로 바꿔 준 경우가 있어 감싸지 않는다.
    enqueueWrapped(remoteModifierWrap(e, heldKeyCodes, ["ctrl"]), [{ t: "wheel", dx: wheel.dx, dy: wheel.dy }]);
  };

  // 포커스가 canvas 를 떠나면(창 blur · 최소화 · 툴바 클릭) 그 뒤의 keyup 은 여기로 오지 않는다 — 호스트에서 전부 뗀다.
  const onBlur = () => {
    dropUnsentAndRelease();
    sendNext();
  };

  const preventDefault = (e: Event) => e.preventDefault();

  canvas.addEventListener("keydown", onKey);
  canvas.addEventListener("keyup", onKey);
  canvas.addEventListener("mousedown", onMouseDown);
  canvas.addEventListener("wheel", onWheel, { passive: false });
  canvas.addEventListener("blur", onBlur);
  // 우클릭 메뉴 · 가운데/뒤로/앞으로 버튼의 기본 동작 · 끌어서 놓기 시작.
  canvas.addEventListener("contextmenu", preventDefault);
  canvas.addEventListener("auxclick", preventDefault);
  canvas.addEventListener("dragstart", preventDefault);
  window.addEventListener("mousemove", onMouseMove);
  window.addEventListener("mouseup", onMouseUp);

  return () => {
    detached = true;
    // 누른 채 걷히면 그 뒤의 keyup · mouseup 은 오지 않는다 — 탭 바꾸기는 포커스를 옮기지 않아 blur 도 없다. Linux 호스트는 눌린 키를
    // 끝없이 되풀이한다. 이 수집이 누른 것이 없으면 보내지 않는다: 떼기는 세션 전체라 같은 세션의 다른 창(보조 화면)이 누른 것까지 떼고,
    // 끝난 세션에는 헛 호출이다. 날아가 있는 묶음의 키는 장부(눌림) · 대기열(뗌)이 이미 안다.
    if (heldKeyCodes.size > 0 || heldButtons.size > 0 || queue.some((event) => event.t === "key" || event.t === "button")) {
      dropUnsentAndRelease();
      sendNext();
    }
    queue.length = 0;
    if (frameRequest !== 0) cancelAnimationFrame(frameRequest);
    canvas.removeEventListener("keydown", onKey);
    canvas.removeEventListener("keyup", onKey);
    canvas.removeEventListener("mousedown", onMouseDown);
    canvas.removeEventListener("wheel", onWheel);
    canvas.removeEventListener("blur", onBlur);
    canvas.removeEventListener("contextmenu", preventDefault);
    canvas.removeEventListener("auxclick", preventDefault);
    canvas.removeEventListener("dragstart", preventDefault);
    window.removeEventListener("mousemove", onMouseMove);
    window.removeEventListener("mouseup", onMouseUp);
  };
}
