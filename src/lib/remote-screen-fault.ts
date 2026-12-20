// 원격 뷰어의 화면 코덱(gsc) 결함 주입 — **개발 빌드 전용**. 부르는 쪽은 전부 `import.meta.env?.DEV` 분기 안이라 릴리스 번들에서는 이 모듈째
// 빠진다(tests/remote/check-remote-fault-not-shipped.mjs 가 릴리스 번들을 구워 이 키 · 문구가 없음을 본다). `?.` 는 node 로 TS 원본을 바로
// 돌리는 검사들 때문이다 — 거기에는 `import.meta.env` 가 없다(Vite 는 `?.` 꼴도 상수로 바꿔 지운다).
//
// 진짜 디코드 실패는 드물어 복구 사다리(초기화 장 · 스칼라 Worker · 새 Worker · 새 캡쳐 실행 · 끝)를 실기에서 잴 수 없었다. 뷰어 창의 개발자 도구에서
// `localStorage["gpv.remoteFault"] = "corrupt@3"` 처럼 넣고 접속하면 디코더를 만들 때 한 번 읽는다(창마다 · 접속마다).
//
// | 값 | 하는 일 |
// |---|---|
// | `corrupt@N` · `corrupt@every:K` | N번째(또는 K번째마다) gsc 장의 바이트 하나를 뒤집어 Worker 에 넘긴다 |
// | `drop@N` | N번째 장을 Worker 에 넘기지 않고 버린 것으로 센다 — 다음 장이 순번 어긋남으로 실패한다 |
// | `stall@N` | Worker 가 N번째 장부터 답하지 않는다 |
// | `trap@N` | Worker 가 N번째 장에서 멈춘다(WASM trap 과 같은 갈래) |
// | `slow@MS` | Worker 가 장마다 MS 밀리초 늦게 푼다 |
// | `load` · `loadSimd` | Worker 가 WASM 을 못 올린다(둘 다 · SIMD 판만) |
//
// 호스트 쪽 주입(장을 깨뜨려 보내기 · 캡쳐 자식 죽이기)은 도우미의 capture_fault_injection.rs(GPV_REMOTE_FAULT)다.

export const REMOTE_SCREEN_FAULT_STORAGE_KEY = "gpv.remoteFault";

export type RemoteScreenFault =
  /** `every` 가 있으면 `at` 은 쓰지 않고 그 배수 번째 장마다. */
  | { kind: "corrupt"; at: number; every: number | null }
  | { kind: "drop"; at: number }
  | { kind: "stall"; at: number }
  | { kind: "trap"; at: number }
  | { kind: "slow"; ms: number }
  | { kind: "load"; simdOnly: boolean };

/** Worker 안에서 거는 주입 — `open` 메시지에 실려 간다. */
export type RemoteScreenWorkerFault = Extract<RemoteScreenFault, { kind: "stall" | "trap" | "slow" | "load" }>;

/** 틀린 값은 null — 부른 쪽이 경고한다. */
export function parseRemoteScreenFault(text: string): RemoteScreenFault | null {
  const value = text.trim();
  if (value === "load") return { kind: "load", simdOnly: false };
  if (value === "loadSimd") return { kind: "load", simdOnly: true };
  const match = /^(corrupt|drop|stall|trap|slow)@(every:)?(\d+)$/.exec(value);
  if (!match) return null;
  const [, kind, every, digits] = match;
  const n = Number(digits);
  if (!Number.isSafeInteger(n) || n <= 0) return null;
  if (every) return kind === "corrupt" ? { kind: "corrupt", at: 0, every: n } : null;
  switch (kind) {
    case "corrupt":
      return { kind: "corrupt", at: n, every: null };
    case "slow":
      return { kind: "slow", ms: n };
    case "drop":
    case "stall":
    case "trap":
      return { kind, at: n };
    default:
      return null;
  }
}

/** 디코더를 만들 때 한 번 부른다. 걸린 값을 콘솔에 남긴다 — 주입이 걸린 줄 모르고 잰 숫자가 헛것이 되지 않게. */
export function readRemoteScreenFault(): RemoteScreenFault | null {
  const text = globalThis.localStorage?.getItem(REMOTE_SCREEN_FAULT_STORAGE_KEY) ?? null;
  if (text === null) return null;
  const fault = parseRemoteScreenFault(text);
  if (fault) console.warn(`[remote] screen codec fault injection armed: ${JSON.stringify(fault)}`);
  else console.warn(`[remote] ${REMOTE_SCREEN_FAULT_STORAGE_KEY}=${JSON.stringify(text)} ignored — not a screen codec fault`);
  return fault;
}

/** 이 창에서 `n` 번째(1부터) gsc 장에 할 일. */
export function remoteScreenFaultFrameAction(fault: RemoteScreenFault, n: number): "corrupt" | "drop" | null {
  if (fault.kind === "corrupt") return (fault.every === null ? n === fault.at : n % fault.every === 0) ? "corrupt" : null;
  if (fault.kind === "drop") return n === fault.at ? "drop" : null;
  return null;
}

export function remoteScreenWorkerFault(fault: RemoteScreenFault | null): RemoteScreenWorkerFault | null {
  if (fault === null) return null;
  switch (fault.kind) {
    case "stall":
    case "trap":
    case "slow":
    case "load":
      return fault;
    case "corrupt":
    case "drop":
      return null;
    default: {
      const unreachable: never = fault;
      return unreachable;
    }
  }
}

/** 가운데 바이트 하나를 뒤집은 사본 — 머리(장 종류 · 기둥 구간)가 아니라 부호화된 내용을 건드려야 확인값 · 문법 검사를 탄다. 호스트 주입과 같은 자리다. */
export function corruptRemoteScreenFrame(frame: Uint8Array): Uint8Array {
  const copy = frame.slice();
  if (copy.length > 0) copy[copy.length >> 1] ^= 0x5a;
  return copy;
}
