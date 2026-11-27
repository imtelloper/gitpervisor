import { emit, listen } from "@tauri-apps/api/event";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import type { Terminal } from "@xterm/xterm";
import { useEffect } from "react";
import { create } from "zustand";

import type { TerminalAgent } from "../lib/agent-launch";
import { listTerminals } from "../lib/terminal";
import { useAgentTermModels } from "../queries";

export type AgentState = "working" | "done";

interface AgentActivityStore {
  /** projectId → 에이전트 상태. 키가 없으면 배지 표시 안 함. */
  byProject: Record<string, AgentState>;
  /** termId(=paneId) → 에이전트 상태. 터미널 탭 무지개 표시용. */
  byTerminal: Record<string, AgentState>;
  applyScan: (
    workingByProject: Map<string, boolean>,
    workingByTerminal: Map<string, boolean>,
  ) => void;
}

function sameRecord(
  a: Record<string, AgentState>,
  b: Record<string, AgentState>,
): boolean {
  const ka = Object.keys(a);
  if (ka.length !== Object.keys(b).length) return false;
  for (const k of ka) if (a[k] !== b[k]) return false;
  return true;
}

// 작업 맵 → 상태 맵. working이면 "working", 한 번이라도 working/done이었으면 "done" 유지,
// 그 외(처음 보는데 작업 안 함)는 표시 없음. 닫힌 키는 빠져 자연 해제된다.
function reduceStates(
  working: Map<string, boolean>,
  prevStates: Record<string, AgentState>,
): Record<string, AgentState> {
  const next: Record<string, AgentState> = {};
  for (const [key, isWorking] of working) {
    const prev = prevStates[key];
    if (isWorking) next[key] = "working";
    else if (prev === "working" || prev === "done") next[key] = "done";
  }
  return next;
}

export const useAgentActivity = create<AgentActivityStore>((set) => ({
  byProject: {},
  byTerminal: {},
  applyScan: (workingByProject, workingByTerminal) =>
    set((s) => {
      const nextProject = reduceStates(workingByProject, s.byProject);
      const nextTerminal = reduceStates(workingByTerminal, s.byTerminal);
      const projectSame = sameRecord(s.byProject, nextProject);
      const terminalSame = sameRecord(s.byTerminal, nextTerminal);
      if (projectSame && terminalSame) return s;
      return {
        byProject: projectSame ? s.byProject : nextProject,
        byTerminal: terminalSame ? s.byTerminal : nextTerminal,
      };
    }),
}));

// Claude Code는 한 턴을 처리하는 동안 하단 스피너에 작업 표시를 그린다. 버전에 따라 형태가 다르다:
//  - 구버전: "esc to interrupt"
//  - v2.1.x: "Perambulating… (19m 42s · ↓ 65.9k tokens)" — esc 문구 없이 경과시간 + 토큰 카운터(↑/↓)
// 둘 중 하나라도 보이면 작업 중. 토큰 카운터(화살표+숫자+tokens)는 idle 상태엔 없어 신뢰 마커.
// 사라지면 직전 턴이 끝난 것으로 본다(완료).
// 단위는 k 만이 아니다 — 백그라운드 에이전트 줄은 "10m14s · ↓ 1.5m tokens"처럼 m 으로도 찍힌다. k 만 받던 때는
// 100만 토큰을 넘는 순간 작업 표시가 꺼졌다(2026-11-25).
const CLAUDE_WORKING_RE = /esc to interrupt|[↑↓]\s?[\d.,]+\s?[km]?\s?tokens/i;
// OpenCode는 세션이 idle이 아닐 때만 프롬프트 아래에 "esc interrupt"를 그리고, esc를 한 번 누르면
// "esc again to interrupt"로 바뀐다(opencode v1.18 packages/tui/src/component/prompt/index.tsx).
// Claude의 "esc to interrupt"와는 겹치지 않는다. 홈 화면 팁은 "to stop the AI mid-response"라 안 걸린다.
const OPENCODE_WORKING_RE = /esc (?:again to )?interrupt/i;

export type AgentKind = TerminalAgent;

/** 화면 문구로는 작업 중인지만 믿는다. Codex 도 "esc to interrupt" 꼴을 그리지만(실화면 미확인) 종류를 화면 문구로 가르지 않는다 —
 *  백엔드가 프로세스 계보로 이 터미널에서 Codex 가 돈다고 했으면(`codexTerms`) Codex 다. */
function workingAgent(screen: string, isCodex: boolean): AgentKind | null {
  const kind = CLAUDE_WORKING_RE.test(screen) ? "claude" : OPENCODE_WORKING_RE.test(screen) ? "opencode" : null;
  return kind && isCodex ? "codex" : kind;
}

/** 백엔드(agent_term_models)가 Codex 가 돈다고 한 터미널 — 스캐너 훅이 쿼리 결과로 채운다(창마다 별개). */
let codexTerms: ReadonlySet<string> = new Set();

/** 마지막으로 작업 중이던 에이전트 — 키는 `p:<projectId>` / `t:<paneId>`(agent-notify의 알림 키).
 *  완료 알림이 에이전트 기록(Claude 전사·Codex rollout)을 읽을지 정한다: OpenCode 턴에 그걸 읽으면 같은 프로젝트의
 *  **지난 Claude·Codex 세션** 메시지가 본문에 실린다. 한 프로젝트에 둘이 함께 돌면 opencode가 이긴다
 *  (엉뚱한 본문보다 기본 문구가 낫다). */
const lastKind = new Map<string, AgentKind>();

export function lastAgentKind(key: string): AgentKind | undefined {
  return lastKind.get(key);
}

// 현재 화면(뷰포트)에 그려진 모든 줄을 읽는다. Claude Code는 "esc to interrupt"를 입력
// 커서 '아래' 푸터(plan mode 줄 등)에 그리기도 해서 커서 위쪽만 보면 놓친다. 또 새 터미널은
// 내용이 상단에 있고 하단이 빈 줄이라 "버퍼 끝줄"만 봐도 안 된다 → 보이는 화면 전체를 본다.
function visibleScreen(term: Terminal): string {
  const buf = term.buffer.active;
  const start = buf.baseY;
  const end = Math.min(buf.length, buf.baseY + term.rows);
  let s = "";
  for (let i = start; i < end; i++) {
    const line = buf.getLine(i);
    if (line) s += line.translateToString(true) + "\n";
  }
  return s;
}

/** 터미널 한 칸의 스캔 결과 — `kind` null = 작업 중 아님. 모아보기 별도 창이 메인에 보내는 단위이기도 하다. */
interface AgentScanRow {
  id: string; // paneId
  projectId: string;
  kind: AgentKind | null;
}

// 보조 창(모아보기 별도 창·플로팅 터미널 창) → 메인. 그 창이 터미널을 가져간 동안 PTY 출력은 그 창만 받는다
// (term_attach 가 sink 를 교체) — 메인의 xterm 버퍼는 멈춰 있거나 아예 없어 메인이 스캔해 봐야 아무것도 안 보인다.
// 그래서 버퍼를 가진 창이 스캔해 결과를 보낸다. 이게 없던 때는 보조 창을 쓰는 동안 셀·칩·사이드바·상태 줄·완료
// 알림이 전부 조용했다(2026-11-25 사용자 지적).
const AGENT_SCAN_EVENT = "agent-activity://scan";
interface AgentScanReport {
  from: string; // 보낸 창의 라벨
  rows: AgentScanRow[];
}
// 받은 지 이만큼 지난 결과는 버린다(3틱) — 그 창이 닫히거나 최소화돼 스캔이 멎으면 메인은 자기 버퍼로 돌아간다.
const REMOTE_SCAN_FRESH_MS = 4000;
/** 보낸 창 라벨 → 마지막 결과. 창마다 따로 둬야 모아보기 창과 플로팅 창이 서로의 것을 덮지 않는다. */
const remoteScans = new Map<string, { rows: AgentScanRow[]; at: number }>();
const WINDOW_LABEL = (() => {
  try {
    return getCurrentWebviewWindow().label;
  } catch {
    return "main"; // Tauri 밖(vite 단독) — 보낼 상대가 없다
  }
})();

/**
 * 이 창의 라이브 터미널 버퍼를 스캔해 프로젝트별·터미널별 작업중 여부를 스토어에 반영한다.
 * `publish` = 보조 창 — 결과를 메인에도 보낸다. 메인은 받은 것을 자기 것 위에 덮어 합친다.
 */
export function scanAgents(publish: boolean) {
  // 창이 보이지 않으면(최소화/비포커스) 표시가 어차피 안 보이므로 스캔을 건너뛴다 —
  // 매 1.2초 전 터미널 버퍼를 읽는 비용을 절약. 복귀 시 다음 틱(≤1.2s)에 현재 상태로 복원된다.
  if (typeof document !== "undefined" && document.hidden) return;
  const rows = new Map<string, AgentScanRow>();
  for (const t of listTerminals()) {
    if (t.status !== "live") continue;
    rows.set(t.id, { id: t.id, projectId: t.projectId, kind: workingAgent(visibleScreen(t.term), codexTerms.has(t.id)) });
  }
  if (publish) {
    const report: AgentScanReport = { from: WINDOW_LABEL, rows: [...rows.values()] };
    // 실패(창이 닫히는 중 등)는 버린다 — 다음 틱이 다시 보낸다.
    void emit(AGENT_SCAN_EVENT, report).catch(() => {});
  } else {
    const now = Date.now();
    for (const [from, scan] of remoteScans) {
      if (now - scan.at >= REMOTE_SCAN_FRESH_MS) remoteScans.delete(from);
      // 같은 터미널이 양쪽에 있으면 받은 쪽이 이긴다 — 메인에 남은 xterm 은 가져가기 직전 화면에서 멈춰 있다.
      else for (const r of scan.rows) rows.set(r.id, r);
    }
  }
  const byProject = new Map<string, boolean>();
  const byTerminal = new Map<string, boolean>();
  const kindByProject = new Map<string, AgentKind>();
  for (const { id, projectId, kind } of rows.values()) {
    const isWorking = kind !== null;
    byTerminal.set(id, isWorking);
    byProject.set(projectId, (byProject.get(projectId) ?? false) || isWorking);
    if (kind) {
      lastKind.set(`t:${id}`, kind);
      if (kindByProject.get(projectId) !== "opencode") kindByProject.set(projectId, kind);
    }
  }
  for (const [pid, kind] of kindByProject) lastKind.set(`p:${pid}`, kind);
  useAgentActivity.getState().applyScan(byProject, byTerminal);
}

/** 1.2초 간격 스캐너 — 창마다 1회 마운트. 메인(사이드바)은 `publish` 없이, 보조 창(모아보기 별도 창·플로팅 터미널 창)은 `publish` 로. */
export function useAgentScanner(publish = false) {
  const models = useAgentTermModels().data;
  useEffect(() => {
    codexTerms = new Set(
      Object.entries(models ?? {})
        .filter(([, m]) => m.agent === "codex")
        .map(([id]) => id),
    );
  }, [models]);
  useEffect(() => {
    const id = window.setInterval(() => scanAgents(publish), 1200);
    const unlisten = publish
      ? null
      : listen<AgentScanReport>(AGENT_SCAN_EVENT, (e) => {
          const { from, rows } = e.payload ?? {};
          if (typeof from === "string" && Array.isArray(rows)) remoteScans.set(from, { rows, at: Date.now() });
        });
    return () => {
      window.clearInterval(id);
      // 해제 실패는 창이 사라지는 중뿐이다 — 리스너도 같이 사라진다.
      void unlisten?.then((f) => f()).catch(() => {});
    };
  }, [publish]);
}

