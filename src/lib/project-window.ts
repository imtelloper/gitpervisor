import { invoke } from "@tauri-apps/api/core";
import { emit, listen } from "@tauri-apps/api/event";
import { getAllWebviewWindows, getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { useSyncExternalStore } from "react";
import { create } from "zustand";

import { useUi } from "../stores/ui";
import { readWindowGeom } from "./aggregate-window";
import { errorMessage } from "./ipc";

/**
 * 프로젝트 창(label=`project-<projectId>`) — 프로젝트 하나만 따로 띄운 별도 창.
 *
 * ## 화면 두 가지 — 어디서 열었느냐가 정한다(2026-12-16 사용자 지시)
 * 사이드바 프로젝트 목록에서 열면 **작업 화면**(파일 트리·툴바·변경·뷰어·터미널 탭 — components/workspace/ProjectWorkspace),
 * 모아보기 칩에서 열면 **모아보기**(그 프로젝트 셀만 거른 그리드). 창은 프로젝트마다 하나다 — 둘을 따로 띄우면 같은 PTY 를
 * 서로 뺏는다. 이미 떠 있는데 다른 쪽에서 열면 그 창의 화면만 바뀐다(useProjectWindowView 가 storage 로 듣는다).
 *
 * ## 소유권
 * 모아보기 별도 창과 같은 소유권 이전이다(lib/aggregate-window.ts 머리 주석 — PTY 출력 소비자는 하나뿐).
 * 프로젝트 창이 떠 있는 동안 **그 프로젝트의 터미널은 그 창이 갖는다**: 메인 TerminalPane 은 "다른 창에서
 * 표시 중"으로 접고, 메인 안 모아보기·모아보기 창은 그 프로젝트 셀을 목록에서 뺀다. 같은 PTY 를 두 창이 attach
 * 하면 서로 뺏어 한쪽이 멈춘 화면이 된다. 닫히면 원래 주인(모아보기 창이 떠 있으면 그 창, 아니면 메인)이 다시 붙인다.
 *
 * ## 열림 상태
 * "켜짐"은 그 창이 마운트되며 알리고(announceProjectWindow), "꺼짐"은 Rust 의 Destroyed 훅이 모든 창에 보낸다(lib.rs).
 * 이벤트를 놓쳐도 되도록 포커스를 얻을 때마다 실제 창 목록으로 재확인한다(watchAggregateWindow 와 같은 두 겹).
 *
 * 앱을 끌 때 떠 있던 창은 다음 실행에서 다시 연다(restoreProjectWindows). 창 자리 · 크기는 프로젝트마다 기억한다(projectWindowGeomKey).
 */
const EVENT = "project-window://state";

/** Rust `PROJECT_WINDOW_LABEL_PREFIX` 와 같아야 한다. `float-` 로 시작하면 안 된다(Destroyed 훅이 PTY 를 죽인다). */
export const PROJECT_WINDOW_LABEL_PREFIX = "project-";

/** `shutdown` = 앱 종료(shutdown_children)가 창을 닫은 것 — 그때는 다시 붙일 필요가 없다(PTY 도 곧 죽는다). */
interface ProjectWindowState {
  projectId: string;
  open: boolean;
  shutdown?: boolean;
}

/** 이 창이 프로젝트 창이면 그 프로젝트 id — 라벨이 곧 id 다(Rust 가 라벨로 왕복하는 문자만 받는다). */
export const THIS_PROJECT_WINDOW_ID: string | null = (() => {
  try {
    const label = getCurrentWebviewWindow().label;
    return label.startsWith(PROJECT_WINDOW_LABEL_PREFIX) ? label.slice(PROJECT_WINDOW_LABEL_PREFIX.length) : null;
  } catch {
    return null;
  }
})();

/**
 * 지금 떠 있는 프로젝트 창들(프로젝트 id). 메인과 모아보기 창만 채운다(watchProjectWindows).
 * `ready` = 첫 확인이 끝났다 — 그 전엔 어느 프로젝트를 가져갔는지 모르므로 터미널을 붙이지 않는다. 안 그러면 프로젝트 창이
 * 떠 있는 채 메인을 새로고침하거나 모아보기 창을 열 때, 목록을 받기 전에 붙어 그 창의 출력을 도로 뺏는다.
 * 기본값이 true 인 이유: 구독하지 않는 창(플로팅 터미널 등)은 기다릴 것이 없다 — watchProjectWindows 가 렌더 전에 false 로 내린다.
 */
export const useProjectWindows = create<{ open: ReadonlySet<string>; ready: boolean }>(() => ({
  open: new Set(),
  ready: true,
}));

export type ProjectWindowView = "workspace" | "aggregate";

const viewKey = (projectId: string) => `gp:project-window-view:${projectId}`;

/** 기록이 없으면 모아보기 — 이 구분이 생기기 전(v0.27)에 떠 있던 창은 전부 모아보기였다. */
function readProjectWindowView(projectId: string): ProjectWindowView {
  return localStorage.getItem(viewKey(projectId)) === "workspace" ? "workspace" : "aggregate";
}

function subscribeStorage(onChange: () => void): () => void {
  window.addEventListener("storage", onChange);
  return () => window.removeEventListener("storage", onChange);
}

/** 프로젝트 창 자신이 그릴 화면 — 여는 쪽(openProjectWindow)이 적은 값을 따라간다. */
export function useProjectWindowView(projectId: string): ProjectWindowView {
  return useSyncExternalStore(subscribeStorage, () => readProjectWindowView(projectId));
}

/** 프로젝트 창마다의 지난 자리 — 창 자신이 적고(AggregateWindow 의 persistWindowGeom) 열 때 Rust 에 넘긴다.
 *  ponytail: 지운 프로젝트의 항목은 남는다(한 줄짜리라 무해) — 쌓여서 문제가 되면 remove_project 때 지운다. */
export const projectWindowGeomKey = (projectId: string) => `gp:project-window-geom:${projectId}`;

function invokeOpenProjectWindow(projectId: string): Promise<void> {
  return invoke<void>("open_project_window", {
    origin: window.location.origin,
    projectId,
    geom: readWindowGeom(projectWindowGeomKey(projectId)),
  });
}

/** 프로젝트 창을 `view` 화면으로 연다(이미 떠 있으면 화면만 바꾸고 포커스 — 창은 백엔드가 싱글턴 처리). 실패(지워진 프로젝트
 *  등)는 토스트로 알린다. 화면은 재시작 복원도 그대로 따른다. */
export function openProjectWindow(projectId: string, view: ProjectWindowView): void {
  localStorage.setItem(viewKey(projectId), view);
  invokeOpenProjectWindow(projectId).catch((e: unknown) => {
    console.error(`[project-window] 창 열기 실패 ${projectId}:`, e);
    useUi.getState().pushToast("error", errorMessage(e));
  });
}

/** 프로젝트 창 자신이 마운트 때 부른다 — 다른 창이 그 프로젝트 터미널을 놓게 한다. */
export function announceProjectWindow(projectId: string): void {
  const payload: ProjectWindowState = { projectId, open: true };
  void emit(EVENT, payload).catch((e) => console.error(`[project-window] 열림 알림 실패 ${projectId}:`, e));
}

const SAVED_KEY = "gp:project-windows";
/** 창 생성은 메인 스레드에 예약될 뿐이라 응답 직후엔 목록에 아직 없다 — 모아보기 창 복원과 같은 유예. */
const BOOT_OPEN_GRACE_MS = 15_000;
// 앱 종료가 창을 닫은 뒤로는 목록을 다시 쓰지 않는다 — 그 "닫힘"을 적으면 다음 실행에서 되살릴 것이 사라진다.
let shutdownSeen = false;

/** 지난번 떠 있던 프로젝트 창들 — 메인이 열림이 바뀔 때마다 적는다(watchProjectWindows persist). */
function readSavedProjectWindows(): string[] {
  try {
    const v: unknown = JSON.parse(localStorage.getItem(SAVED_KEY) || "[]");
    return Array.isArray(v) ? v.filter((x): x is string => typeof x === "string") : [];
  } catch {
    return []; // 손상 값 — 되살릴 것이 없을 뿐이다(다음 저장이 덮는다)
  }
}

function saveProjectWindows(open: ReadonlySet<string>): void {
  if (shutdownSeen) return;
  localStorage.setItem(SAVED_KEY, JSON.stringify([...open]));
}

/**
 * 메인 부팅 때 지난번 프로젝트 창을 다시 연다(이미 떠 있는 것은 건너뛴다 — 메인 새로고침이 포커스를 뺏지 않게). 메인은
 * watchProjectWindows 를 **먼저** 불러 유예 동안 그 프로젝트 터미널을 붙이지 않는다. 지워진 프로젝트는 Rust 가 거절하고,
 * 유예가 끝나면 목록에서 빠진다 — 사용자가 연 것이 아니라 토스트는 띄우지 않는다.
 */
export async function restoreProjectWindows(): Promise<void> {
  const saved = readSavedProjectWindows();
  if (!saved.length) return;
  const already = await listOpenProjectWindows().catch(() => new Set<string>());
  for (const projectId of saved) {
    if (already.has(projectId)) continue;
    await invokeOpenProjectWindow(projectId).catch((e: unknown) =>
      console.warn(`[project-window] 복원 실패 ${projectId}:`, e),
    );
  }
}

async function listOpenProjectWindows(): Promise<Set<string>> {
  const wins = await getAllWebviewWindows();
  return new Set(
    wins
      .map((w) => w.label)
      .filter((l) => l.startsWith(PROJECT_WINDOW_LABEL_PREFIX))
      .map((l) => l.slice(PROJECT_WINDOW_LABEL_PREFIX.length)),
  );
}

/**
 * 메인·모아보기 창에서 호출 — 프로젝트 창 열림을 `useProjectWindows` 에 반영한다. 정리 함수를 돌려준다.
 * `onClosed` = 그 프로젝트 창이 닫혔다(종료 정리가 닫은 것은 빼고) — 메인이 그 프로젝트 터미널을 다시 붙이는 자리.
 */
export function watchProjectWindows(onClosed?: (projectId: string) => void, { persist = false } = {}): () => void {
  let disposed = false;
  useProjectWindows.setState({ ready: false });
  // 부팅 복원(restoreProjectWindows)이 여는 창은 잠시 목록에 없다 — 유예 동안은 저장된 것을 "열림"으로 친다. 안 그러면 그 사이
  // 메인 · 모아보기 창이 그 프로젝트 PTY 를 먼저 열어 새 창과 같은 터미널을 두 번 연다(모아보기 창 복원의 bootOpenUntil 과 같은 이유).
  const pending = new Set(readSavedProjectWindows());
  const pendingUntil = Date.now() + BOOT_OPEN_GRACE_MS;
  const graceTimer = window.setTimeout(() => sync(), BOOT_OPEN_GRACE_MS + 100);
  const apply = (next: ReadonlySet<string>, notify: boolean) => {
    const { open: prev, ready } = useProjectWindows.getState();
    const same = prev.size === next.size && [...next].every((id) => prev.has(id));
    if (same && ready) return;
    useProjectWindows.setState({ open: next, ready: true });
    if (persist) saveProjectWindows(next);
    if (notify) for (const id of prev) if (!next.has(id)) onClosed?.(id);
  };
  const sync = () => {
    listOpenProjectWindows().then(
      (ids) => {
        if (disposed) return;
        if (Date.now() < pendingUntil) for (const id of pending) ids.add(id);
        apply(ids, true);
      },
      (e) => {
        console.warn("[project-window] 창 목록 확인 실패 — 이벤트로만 따라간다:", e);
        if (!disposed) apply(useProjectWindows.getState().open, false);
      },
    );
  };

  sync();
  const unlisten = listen<ProjectWindowState>(EVENT, (e) => {
    const { projectId, open, shutdown } = e.payload ?? {};
    if (disposed || typeof projectId !== "string") return;
    // 창이 스스로 알렸다(열림이든 닫힘이든) — 이 id 는 이제 실제 목록이 진실이다.
    pending.delete(projectId);
    // 종료가 닫은 창은 저장 목록에서 지우지 않는다 — 다음 실행에서 되살릴 것이다.
    if (shutdown) shutdownSeen = true;
    const next = new Set(useProjectWindows.getState().open);
    if (open) next.add(projectId);
    else next.delete(projectId);
    apply(next, !shutdown);
  });
  window.addEventListener("focus", sync);

  return () => {
    disposed = true;
    window.clearTimeout(graceTimer);
    window.removeEventListener("focus", sync);
    void unlisten.then((f) => f()).catch((e) => console.warn("[project-window] 리스너 해제 실패:", e));
  };
}
