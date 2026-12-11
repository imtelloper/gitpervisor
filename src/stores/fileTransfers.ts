// 파일 매니저 창 하나의 전송 대기열·진행 상태. 스토어는 창마다 별개(별도 웹뷰)라 이 창의 것만 담는다.
// 한 창에 전송은 한 번에 하나(DOCS/file-manager-design.md F9) — 요청이 겹치면 대기열에 쌓고 차례로 `fmTransferRun` 을 부른다.
// 원격 zip(`fmRemoteZipRun`)도 같은 창 자리를 쓰는 전송 하나라 같은 대기열에 선다.
import { create } from "zustand";

import {
  errorMessage,
  ipc,
  type FileManagerRemote,
  type FmConflictAnswer,
  type FmTransferDirection,
  type FmTransferEvent,
  type FmTransferItem,
  type FmTransferSummary,
} from "../lib/ipc";

export type FmJobStatus = "queued" | "running" | "ended";

export interface FmJobFailure {
  path: string;
  message: string;
}

export type FmJobTask =
  /** `skipIdentical` = 끊긴 전송을 이은 것 — 앞서 다 옮긴 파일(크기 · 수정 시각이 같은 파일)은 묻지 않고 건너뛴다 */
  | { kind: "transfer"; direction: FmTransferDirection; items: FmTransferItem[]; destDir: string; skipIdentical: boolean }
  /** 원격 PC 가 `dir` 안의 `names` 를 같은 폴더의 `zipName` 으로 묶는다 */
  | { kind: "zip"; dir: string; names: string[]; zipName: string };

export interface FmJob {
  id: string;
  task: FmJobTask;
  status: FmJobStatus;
  /** 폴더를 다 걸은 뒤에야 채워진다 */
  planned: { files: number; bytes: number } | null;
  bytesDone: number;
  bytesPerSec: number;
  filesEnded: number;
  /** 받는 쪽에 같은 이름이 있어 답을 기다리는 경로 */
  conflict: string | null;
  summary: FmTransferSummary | null;
  failures: FmJobFailure[];
  /** 전송 자체가 시작·진행을 못 한 사유(IPC 거절) */
  error: string | null;
  /** 원격 데스크톱 접속이 끊겨 멈췄고, 다시 붙으면 스스로 [이어서 전송]을 누른다(remote-file-transfer-design §12 ③) */
  awaitingReconnect: boolean;
  /** 이 전송 사슬이 재접속 뒤 스스로 이어 온 횟수 — `resume` 이 새 줄로 넘겨준다 */
  autoResumes: number;
}

// ponytail: 한 전송 사슬의 자동 이어 가기 상한 — 붙자마자 다시 끊기는 망(또는 끊김으로 잘못 읽힌 실패)에서 끝없이 돌지 않게. 19시간짜리
// 전송도 50번 끊기기는 드물다. 넘으면 기다리기를 끝내고 [이어서 전송]은 손으로 누른다.
export const FM_AUTO_RESUME_MAX = 50;
const FM_RECONNECT_POLL_MS = 5_000;

/**
 * 끝난 전송이 재접속을 기다릴 만한가 — 원격 데스크톱 전송이고, 엔진이 접속이 끝나 멈췄다고 했거나(`summary.disconnected`) 전송 전체가
 * 오류로 끝난 직후 원격에 닿지 않을 때(`remoteReachable === false` — 걷기 · 받는 폴더 목록 단계의 끊김)만. 자동은 끊김에만 건다 —
 * 권한 오류 같은 실패에 걸면 이어 갈 때마다 같은 실패로 끝없이 돈다. `remoteReachable` 은 오류로 끝났을 때만 잰다(그 밖엔 null).
 */
export function fmJobShouldAwaitReconnect(
  job: Pick<FmJob, "task" | "summary" | "error" | "autoResumes">,
  remoteKind: FileManagerRemote["kind"],
  remoteReachable: boolean | null,
): boolean {
  if (job.task.kind !== "transfer" || remoteKind !== "remoteDesktop") return false;
  if (job.autoResumes >= FM_AUTO_RESUME_MAX) return false;
  if (job.summary?.disconnected) return true;
  return job.error !== null && remoteReachable === false;
}

interface FileTransfersState {
  remote: FileManagerRemote | null;
  jobs: FmJob[];
  /** 전송이 끝날 때마다 올라간다 — 받는 쪽 창이 이 값을 보고 새로 고친다 */
  refreshLocal: number;
  refreshRemote: number;
  setRemote: (remote: FileManagerRemote | null) => void;
  enqueue: (direction: FmTransferDirection, items: FmTransferItem[], destDir: string) => void;
  enqueueZip: (dir: string, names: string[], zipName: string) => void;
  cancel: (id: string) => void;
  /** 끝난 전송을 같은 항목으로 다시 대기열에 올린다 — 이미 옮겨진 파일은 건너뛴다. */
  resume: (id: string) => void;
  answerConflict: (id: string, answer: FmConflictAnswer, applyToRest: boolean, skipIdentical: boolean) => void;
  clearEnded: () => void;
}

export const useFileTransfers = create<FileTransfersState>((set, get) => ({
  remote: null,
  jobs: [],
  refreshLocal: 0,
  refreshRemote: 0,
  setRemote: (remote) => set({ remote }),
  enqueue: (direction, items, destDir) => {
    if (items.length === 0) return;
    pushJob({ kind: "transfer", direction, items, destDir, skipIdentical: false }, 0);
  },
  enqueueZip: (dir, names, zipName) => {
    if (names.length === 0) return;
    pushJob({ kind: "zip", dir, names, zipName }, 0);
  },
  cancel: (id) => {
    const job = get().jobs.find((j) => j.id === id);
    if (!job) return;
    if (job.awaitingReconnect) {
      patchJob(id, { awaitingReconnect: false });
      return;
    }
    if (job.status === "queued") {
      patchJob(id, { status: "ended", summary: { done: 0, skipped: 0, failed: 0, cancelled: true, disconnected: false } });
      return;
    }
    if (job.status === "running") {
      ipc.fmTransferCancel(id).catch((e) => {
        console.warn(`[file-manager] 전송 취소 요청 실패 — ${id}:`, e);
      });
    }
  },
  resume: (id) => {
    const job = get().jobs.find((j) => j.id === id);
    if (!job || !fmJobCanResume(job) || job.task.kind !== "transfer") return;
    // 옛 줄은 지운다 — 같은 전송이 실패 · 이어 보내기 두 줄로 남으면 무엇이 끝났는지 헷갈린다.
    set((s) => ({ jobs: s.jobs.filter((j) => j.id !== id) }));
    pushJob({ ...job.task, skipIdentical: true }, job.autoResumes + 1);
  },
  answerConflict: (id, answer, applyToRest, skipIdentical) => {
    patchJob(id, { conflict: null });
    ipc.fmTransferAnswer(id, answer, applyToRest, skipIdentical).catch((e) => {
      console.warn(`[file-manager] 충돌 답 전달 실패 — ${id}:`, e);
    });
  },
  // 재접속을 기다리는 전송은 남긴다 — 지우면 자동 이어 가기가 말없이 사라진다(기다리기는 그 줄의 X 로 멈춘다)
  clearEnded: () => set((s) => ({ jobs: s.jobs.filter((j) => j.status !== "ended" || j.awaitingReconnect) })),
}));

/** 다 끝나지 못한 전송인가(끊김 · 실패 · 취소) — [이어서 전송]을 보일 조건. zip 은 원격이 통째로 다시 묶어야 해 이을 것이 없다. */
export function fmJobCanResume(job: FmJob): boolean {
  if (job.status !== "ended" || job.task.kind !== "transfer") return false;
  return job.error !== null || (job.summary !== null && (job.summary.cancelled || job.summary.disconnected || job.summary.failed > 0));
}

// ── 재접속 기다리기(§12 ③) — 기다리는 전송이 있는 동안만 5초마다 가벼운 요청으로 탭이 다시 붙었는지 본다 ──
let fmReconnectTimer: ReturnType<typeof setInterval> | null = null;
let fmReconnectProbing = false;

function fmSyncReconnectTimer(jobs: FmJob[]): void {
  const waiting = jobs.some((j) => j.awaitingReconnect);
  if (waiting && fmReconnectTimer === null) {
    fmReconnectTimer = setInterval(() => void fmProbeReconnect(), FM_RECONNECT_POLL_MS);
  } else if (!waiting && fmReconnectTimer !== null) {
    clearInterval(fmReconnectTimer);
    fmReconnectTimer = null;
  }
}

async function fmProbeReconnect(): Promise<void> {
  const { remote } = useFileTransfers.getState();
  if (!remote || fmReconnectProbing) return;
  fmReconnectProbing = true;
  // 실패 = 아직 끊겨 있다 — 사유는 볼 것이 없고 다음 회차에 다시 본다
  const reachable = await ipc.fmRemoteRoots(remote).then(
    () => true,
    () => false,
  );
  fmReconnectProbing = false;
  if (!reachable) return;
  const { jobs, resume } = useFileTransfers.getState();
  for (const job of jobs) {
    if (job.awaitingReconnect) resume(job.id);
  }
}

useFileTransfers.subscribe((s) => fmSyncReconnectTimer(s.jobs));

function pushJob(task: FmJobTask, autoResumes: number): void {
  const job: FmJob = {
    id: crypto.randomUUID(),
    task,
    status: "queued",
    planned: null,
    bytesDone: 0,
    bytesPerSec: 0,
    filesEnded: 0,
    conflict: null,
    summary: null,
    failures: [],
    error: null,
    awaitingReconnect: false,
    autoResumes,
  };
  useFileTransfers.setState((s) => ({ jobs: [...s.jobs, job] }));
  pumpQueue();
}

function startJob(job: FmJob, remote: FileManagerRemote, onEvent: (e: FmTransferEvent) => void): Promise<FmTransferSummary> {
  const task = job.task;
  switch (task.kind) {
    case "transfer":
      return ipc.fmTransferRun(job.id, remote, task.direction, task.items, task.destDir, task.skipIdentical, onEvent);
    case "zip":
      return ipc.fmRemoteZipRun(job.id, remote, task.dir, task.names, task.zipName, onEvent);
    default: {
      const unreachable: never = task;
      return unreachable;
    }
  }
}

function patchJob(id: string, patch: Partial<FmJob>): void {
  useFileTransfers.setState((s) => ({ jobs: s.jobs.map((j) => (j.id === id ? { ...j, ...patch } : j)) }));
}

function pumpQueue(): void {
  const { jobs } = useFileTransfers.getState();
  if (jobs.some((j) => j.status === "running")) return;
  const next = jobs.find((j) => j.status === "queued");
  if (next) void runJob(next);
}

async function runJob(job: FmJob): Promise<void> {
  const { remote } = useFileTransfers.getState();
  if (!remote) {
    patchJob(job.id, { status: "ended", error: "no remote" }); // 창이 붙기 전에는 버튼이 비활성이라 도달하지 않는다
    pumpQueue();
    return;
  }
  patchJob(job.id, { status: "running" });
  const pathOfIndex = new Map<number, string>();
  let summary: FmTransferSummary | null = null;
  let error: string | null = null;
  try {
    summary = await startJob(job, remote, (e) => {
      switch (e.type) {
        case "planned":
          patchJob(job.id, { planned: { files: e.files, bytes: e.bytes } });
          break;
        case "fileStarted":
          pathOfIndex.set(e.index, e.path);
          break;
        case "progress":
          patchJob(job.id, { bytesDone: e.bytesDone, bytesPerSec: e.bytesPerSec });
          break;
        case "conflict":
          patchJob(job.id, { conflict: e.path });
          break;
        case "fileEnded": {
          const failure = e.outcome === "failed" ? { path: pathOfIndex.get(e.index) ?? "", message: e.message ?? "" } : null;
          useFileTransfers.setState((s) => ({
            jobs: s.jobs.map((j) =>
              j.id === job.id
                ? { ...j, filesEnded: j.filesEnded + 1, failures: failure ? [...j.failures, failure] : j.failures }
                : j,
            ),
          }));
          break;
        }
        default: {
          const unreachable: never = e;
          void unreachable;
        }
      }
    });
  } catch (e) {
    error = errorMessage(e);
  }
  // 전송 전체가 오류로 끝났으면 그것이 끊김(걷기 · 받는 폴더 목록 단계)인지 가벼운 요청으로 가른다. 실패 = 닿지 않는다 — 사유는 이미 error 에 있다
  const remoteReachable =
    error !== null && job.task.kind === "transfer" && remote.kind === "remoteDesktop"
      ? await ipc.fmRemoteRoots(remote).then(
          () => true,
          () => false,
        )
      : null;
  const awaitingReconnect = fmJobShouldAwaitReconnect({ ...job, summary, error }, remote.kind, remoteReachable);
  patchJob(job.id, { status: "ended", summary, error, conflict: null, awaitingReconnect });
  // 받은 쪽(= 방향의 도착지, zip 은 원격)을 새로 고친다 — 일부만 끝났거나 취소됐어도 이미 쓴 파일이 있다.
  useFileTransfers.setState((s) =>
    job.task.kind === "transfer" && job.task.direction === "download"
      ? { refreshLocal: s.refreshLocal + 1 }
      : { refreshRemote: s.refreshRemote + 1 },
  );
  pumpQueue();
}
