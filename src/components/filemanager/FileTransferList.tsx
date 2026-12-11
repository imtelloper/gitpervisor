import { ArrowDownToLine, ArrowUpFromLine, ChevronDown, ChevronRight, FileArchive, RotateCw, X } from "lucide-react";
import { useState } from "react";

import { useMessages } from "../../i18n/ui-language";
import { formatBytes } from "../../lib/format";
import type { FmConflictAnswer } from "../../lib/ipc";
import { fmJobCanResume, type FmJob, useFileTransfers } from "../../stores/fileTransfers";

const lastSegment = (p: string) => p.split(/[\\/]/).filter(Boolean).pop() ?? p;

function jobPercent(job: FmJob): number {
  if (job.status === "ended") return 100;
  if (!job.planned) return 0;
  if (job.planned.bytes > 0) return Math.min(100, (job.bytesDone / job.planned.bytes) * 100);
  return job.planned.files > 0 ? Math.min(100, (job.filesEnded / job.planned.files) * 100) : 0;
}

function JobCard({ job }: { job: FmJob }) {
  const t = useMessages().fileManager.transfers;
  const cancel = useFileTransfers((s) => s.cancel);
  const resume = useFileTransfers((s) => s.resume);
  const [showFailures, setShowFailures] = useState(false);
  const task = job.task;
  const zip = task.kind === "zip";
  const Icon = zip ? FileArchive : task.direction === "upload" ? ArrowUpFromLine : ArrowDownToLine;
  const kindLabel = zip ? t.zip : task.direction === "upload" ? t.upload : t.download;
  const name = zip ? task.zipName : t.itemsLabel(lastSegment(task.items[0]?.path ?? ""), task.items.length);
  const sources = zip ? task.names : task.items.map((i) => i.path);
  const s = job.summary;
  const pct = jobPercent(job);

  return (
    <li data-gpv="fm-transfer-job" className="rounded border border-edge bg-base px-2 py-1.5">
      <div className="flex items-center gap-1.5">
        <Icon size={13} className="shrink-0 text-fg-dim" aria-label={kindLabel} />
        <span className="min-w-0 flex-1 truncate font-medium" title={zip ? `${kindLabel}\n${sources.join("\n")}` : sources.join("\n")}>
          {name}
        </span>
        {job.status !== "ended" && (
          <button
            title={t.cancel}
            aria-label={t.cancel}
            onClick={() => cancel(job.id)}
            className="shrink-0 rounded p-0.5 text-fg-dim hover:bg-raised hover:text-fg"
          >
            <X size={13} />
          </button>
        )}
      </div>

      {job.status === "queued" && <div className="mt-1 text-[11px] text-fg-dim">{t.queued}</div>}

      {job.status === "running" && (
        <>
          <div
            role="progressbar"
            aria-valuenow={Math.round(pct)}
            aria-valuemin={0}
            aria-valuemax={100}
            className="mt-1.5 h-1.5 overflow-hidden rounded bg-raised"
          >
            <div className="h-full bg-accent" style={{ width: `${pct}%` }} />
          </div>
          <div className="mt-1 flex items-center justify-between gap-2 text-[11px] text-fg-dim">
            {job.planned ? (
              <>
                <span className="truncate">
                  {formatBytes(job.bytesDone)} / {formatBytes(job.planned.bytes)}
                  {zip ? "" : ` · ${t.files(job.filesEnded, job.planned.files)}`}
                </span>
                <span className="shrink-0">{formatBytes(job.bytesPerSec)}/s</span>
              </>
            ) : (
              <span>{t.planning}</span>
            )}
          </div>
        </>
      )}

      {job.status === "ended" && (
        <div className="mt-1 text-[11px]">
          {job.error ? (
            <span className="break-all text-danger">{t.failedWhole(job.error)}</span>
          ) : (
            s && (
              <span className={s.failed > 0 ? "text-danger" : "text-fg-dim"}>
                {s.cancelled ? `${t.cancelled} · ` : ""}
                {s.disconnected ? `${t.disconnected} · ` : ""}
                {t.result(s.done, s.skipped, s.failed)}
              </span>
            )
          )}
          {job.awaitingReconnect && (
            <div data-gpv="fm-transfer-awaiting-reconnect" className="mt-1 flex items-start gap-1 text-fg-muted">
              <span className="min-w-0 flex-1">{t.awaitingReconnect}</span>
              <button
                title={t.stopAwaiting}
                aria-label={t.stopAwaiting}
                onClick={() => cancel(job.id)}
                className="shrink-0 rounded p-0.5 text-fg-dim hover:bg-raised hover:text-fg"
              >
                <X size={12} />
              </button>
            </div>
          )}
          {fmJobCanResume(job) && (
            <button
              data-gpv="fm-transfer-resume"
              title={t.resumeTitle}
              onClick={() => resume(job.id)}
              className="mt-1 flex items-center gap-1 rounded border border-edge px-2 py-0.5 text-fg-muted hover:bg-raised hover:text-fg"
            >
              <RotateCw size={11} aria-hidden />
              {t.resume}
            </button>
          )}
          {job.failures.length > 0 && (
            <>
              <button
                onClick={() => setShowFailures((v) => !v)}
                aria-expanded={showFailures}
                className="mt-0.5 flex items-center gap-0.5 text-fg-muted hover:text-fg"
              >
                {showFailures ? <ChevronDown size={11} /> : <ChevronRight size={11} />}
                {t.failures}
              </button>
              {showFailures && (
                <ul className="mt-0.5 max-h-40 space-y-1 overflow-auto">
                  {job.failures.map((f, i) => (
                    <li key={i} className="break-all text-fg-dim">
                      <span className="font-mono">{f.path}</span>
                      <br />
                      <span className="text-danger">{f.message || t.noReason}</span>
                    </li>
                  ))}
                </ul>
              )}
            </>
          )}
        </div>
      )}
    </li>
  );
}

export function FileTransferList() {
  const t = useMessages().fileManager.transfers;
  const jobs = useFileTransfers((s) => s.jobs);
  const clearEnded = useFileTransfers((s) => s.clearEnded);
  const hasEnded = jobs.some((j) => j.status === "ended");

  return (
    <section data-gpv="fm-transfers" aria-label={t.title} className="flex h-full min-w-0 flex-col border-l border-edge bg-panel">
      <div className="flex h-8 shrink-0 items-center gap-2 border-b border-edge px-2">
        <span className="flex-1 text-[11px] font-semibold tracking-widest text-fg-dim">{t.title}</span>
        {hasEnded && (
          <button
            title={t.clearEnded}
            aria-label={t.clearEnded}
            onClick={clearEnded}
            className="rounded p-1 text-fg-dim hover:bg-raised hover:text-fg"
          >
            <X size={13} />
          </button>
        )}
      </div>
      {jobs.length === 0 ? (
        <div className="px-3 py-4 text-center text-[12px] text-fg-dim">{t.empty}</div>
      ) : (
        // 새로 쌓인 전송이 맨 위. 배열을 뒤집어 그린다 — flex-col-reverse 는 목록을 아래쪽에 붙여 위가 텅 비었다.
        <ul className="flex min-h-0 flex-1 flex-col gap-1.5 overflow-auto p-2 text-[12px]">
          {[...jobs].reverse().map((job) => (
            <JobCard key={job.id} job={job} />
          ))}
        </ul>
      )}
    </section>
  );
}

/** 충돌 질문 — 대기열의 첫 번째 질문 하나만 띄운다(전송은 한 번에 하나라 사실상 하나뿐이다). */
export function FileConflictDialog() {
  const t = useMessages().fileManager.conflict;
  const job = useFileTransfers((s) => s.jobs.find((j) => j.conflict !== null));
  const answerConflict = useFileTransfers((s) => s.answerConflict);
  const [applyToRest, setApplyToRest] = useState(false);
  // 기본은 꺼짐 — 크기 · 수정 시각만 보고 건너뛰므로 고를 때만 건다.
  const [skipIdentical, setSkipIdentical] = useState(false);
  if (!job || job.conflict === null) return null;

  const answer = (a: FmConflictAnswer) => {
    answerConflict(job.id, a, applyToRest, skipIdentical);
    setApplyToRest(false);
    setSkipIdentical(false);
  };
  const btn = "rounded border border-edge px-3 py-1.5 text-[13px] text-fg-muted hover:bg-raised hover:text-fg";

  return (
    <div className="fixed inset-0 z-[60] flex items-center justify-center bg-black/50">
      <div role="alertdialog" aria-label={t.title} className="w-[420px] rounded-lg border border-edge bg-panel p-4 shadow-xl">
        <div className="font-semibold">{t.title}</div>
        <div className="mt-2 break-all text-[13px] leading-5 text-fg-muted">{t.message(job.conflict)}</div>
        <label className="mt-3 flex items-center gap-2 text-[12px] text-fg-muted">
          <input type="checkbox" checked={applyToRest} onChange={(e) => setApplyToRest(e.target.checked)} />
          {t.applyToRest}
        </label>
        <label className="mt-1.5 flex items-center gap-2 text-[12px] text-fg-muted">
          <input type="checkbox" checked={skipIdentical} onChange={(e) => setSkipIdentical(e.target.checked)} />
          {t.skipIdentical}
        </label>
        <div className="mt-0.5 pl-5 text-[11px] leading-4 text-fg-dim">{t.skipIdenticalHint}</div>
        <div className="mt-4 flex justify-end gap-2">
          <button autoFocus onClick={() => answer("overwrite")} className="rounded bg-accent px-3 py-1.5 text-[13px] font-medium text-on-accent hover:bg-accent-hover">
            {t.overwrite}
          </button>
          <button onClick={() => answer("skip")} className={btn}>
            {t.skip}
          </button>
          <button onClick={() => answer("keepBoth")} className={btn}>
            {t.keepBoth}
          </button>
        </div>
      </div>
    </div>
  );
}
