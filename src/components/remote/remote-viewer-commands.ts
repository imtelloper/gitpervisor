// 원격 뷰어 창의 커맨드 순서와 실패 기록 — 창 하나에 탭이 여럿이라 창 전체가 한 줄을 같이 쓴다.
import { errorMessage, ipc, type RemoteViewerScreenView } from "../../lib/ipc";
import type { RemoteScreenCodecLogEvent } from "../../lib/screen-codec-client";

// 이 창이 보내는 제어 커맨드(접속 · 끊기 · 일시정지 · 다시 보기 · 모니터 선택 · 탭 닫기)는 한 줄로 세워 앞의 것이 끝난 뒤에 부른다.
// Rust 의 async 커맨드는 부른 순서대로 돈다는 보장이 없다 — [다시 접속]의 끊기 → 접속, 탭 전환의 앞 탭 일시정지 → 새 탭 다시 보기가
// 뒤집히면 새 접속이 바로 끊기거나 엉뚱한 탭이 멈춘다.
let remoteViewerCommandTail: Promise<void> = Promise.resolve();

export function enqueueRemoteViewerCommand(name: string, run: () => Promise<void>): Promise<void> {
  const done = remoteViewerCommandTail.then(run);
  remoteViewerCommandTail = done.catch((e: unknown) => {
    console.warn(`[remote-viewer] ${name} failed: ${errorMessage(e)}`);
  });
  return done;
}

// 입력 묶음과 소화 바이트 보고는 초당 수십 번 나간다 — 접속이 죽으면 그만큼 실패하므로 5초에 한 줄만 남긴다.
let remoteViewerHotPathWarnedAtMs = Number.NEGATIVE_INFINITY;

export function warnRemoteViewerHotPathFailure(command: string, e: unknown): void {
  const now = performance.now();
  if (now - remoteViewerHotPathWarnedAtMs < 5_000) return;
  remoteViewerHotPathWarnedAtMs = now;
  console.warn(`[remote-viewer] ${command} failed: ${errorMessage(e)}`);
}

/** 이 창을 닫는다 — 이 창의 탭(접속)은 Rust 의 Destroyed 훅이 전부 끝낸다. */
export function closeRemoteViewerWindow(): void {
  void enqueueRemoteViewerCommand("close_window", ipc.remoteViewerCloseWindow);
}

/** 화면 코덱 사건을 앱 로그로(이 창에는 로그 권한이 없다) — 쏘고 잊는다. 줄 모양 · 상한은 Rust(remote_viewer_screen_log.rs)가 정한다. */
export function sendRemoteViewerScreenEvent(sessionId: number | null, view: RemoteViewerScreenView, event: RemoteScreenCodecLogEvent): void {
  if (sessionId === null) return;
  ipc.remoteViewerScreenEvent(sessionId, view, event).catch((e: unknown) => warnRemoteViewerHotPathFailure("screen_event", e));
}
