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
  | { kind: "transfer"; direction: FmTransferDirection; items: FmTransferItem[]; destDir: string }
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
    pushJob({ kind: "transfer", direction, items, destDir });
  },
  enqueueZip: (dir, names, zipName) => {
    if (names.length === 0) return;
    pushJob({ kind: "zip", dir, names, zipName });
  },
  cancel: (id) => {
    const job = get().jobs.find((j) => j.id === id);
    if (!job) return;
    if (job.status === "queued") {
      patchJob(id, { status: "ended", summary: { done: 0, skipped: 0, failed: 0, cancelled: true } });
      return;
    }
    if (job.status === "running") {
      ipc.fmTransferCancel(id).catch((e) => {
        console.warn(`[file-manager] 전송 취소 요청 실패 — ${id}:`, e);
      });
    }
  },
  answerConflict: (id, answer, applyToRest, skipIdentical) => {
    patchJob(id, { conflict: null });
    ipc.fmTransferAnswer(id, answer, applyToRest, skipIdentical).catch((e) => {
      console.warn(`[file-manager] 충돌 답 전달 실패 — ${id}:`, e);
    });
  },
  clearEnded: () => set((s) => ({ jobs: s.jobs.filter((j) => j.status !== "ended") })),
}));

function pushJob(task: FmJobTask): void {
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
  };
  useFileTransfers.setState((s) => ({ jobs: [...s.jobs, job] }));
  pumpQueue();
}

function startJob(job: FmJob, remote: FileManagerRemote, onEvent: (e: FmTransferEvent) => void): Promise<FmTransferSummary> {
  const task = job.task;
  switch (task.kind) {
    case "transfer":
      return ipc.fmTransferRun(job.id, remote, task.direction, task.items, task.destDir, onEvent);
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
  try {
    const summary = await startJob(job, remote, (e) => {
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
    patchJob(job.id, { status: "ended", summary, conflict: null });
  } catch (e) {
    patchJob(job.id, { status: "ended", error: errorMessage(e), conflict: null });
  }
  // 받은 쪽(= 방향의 도착지, zip 은 원격)을 새로 고친다 — 일부만 끝났거나 취소됐어도 이미 쓴 파일이 있다.
  useFileTransfers.setState((s) =>
    job.task.kind === "transfer" && job.task.direction === "download"
      ? { refreshLocal: s.refreshLocal + 1 }
      : { refreshRemote: s.refreshRemote + 1 },
  );
  pumpQueue();
}
