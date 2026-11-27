import { ArrowRight, GitCompare, Loader2 } from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import { useMessages } from "../../i18n/ui-language";
import type {
  ErdAttrValue,
  ErdColumnDiff,
  ErdCompareResult,
  ErdDiffStatus,
  ErdProjectSummary,
} from "../../lib/erd-types";
import { errorMessage, ipc } from "../../lib/ipc";
import { ErdButton, ErdError, ErdModal, erdInputClass } from "./ErdModal";

const STATUS_TONE: Record<ErdDiffStatus, string> = {
  added: "bg-add/15 text-add",
  removed: "bg-danger/15 text-danger",
  modified: "bg-mod/20 text-mod",
};

function fmtVal(v: ErdAttrValue): string {
  if (v === null || v === "") return "∅";
  if (v === true) return "Y";
  if (v === false) return "N";
  return v;
}

function StatusBadge({ status }: { status: ErdDiffStatus }) {
  const t = useMessages().erd.compare;
  return (
    <span className={`shrink-0 rounded px-1.5 py-0.5 text-[10px] font-semibold ${STATUS_TONE[status]}`}>
      {t[status]}
    </span>
  );
}

function ColumnDiffRow({ col }: { col: ErdColumnDiff }) {
  return (
    <li className="flex flex-wrap items-center gap-2 py-0.5 text-[12px]">
      <StatusBadge status={col.status} />
      <span className="font-mono">{col.name}</span>
      {col.status !== "modified" && col.type && <span className="font-mono text-fg-dim">{col.type}</span>}
      {col.status === "modified" &&
        col.changes.map((c) => (
          <span key={c.attr} className="inline-flex items-center gap-1 text-fg-dim">
            <code className="rounded bg-raised px-1 text-fg">{c.attr}</code> {fmtVal(c.base)}
            <ArrowRight size={11} /> {fmtVal(c.target)}
          </span>
        ))}
    </li>
  );
}

/** 버전 비교 — nexus ErdCompareModal. 같은 제품군(형제 버전)을 대상 목록 위로. */
export function ErdCompareModal({
  base,
  candidates,
  onClose,
}: {
  base: ErdProjectSummary;
  candidates: ErdProjectSummary[];
  onClose: () => void;
}) {
  const msg = useMessages();
  const t = msg.erd.compare;
  const others = useMemo(() => {
    const list = candidates.filter((p) => p.id !== base.id);
    return [...list].sort((a, b) => {
      const sa = a.productLineId === base.productLineId ? 0 : 1;
      const sb = b.productLineId === base.productLineId ? 0 : 1;
      if (sa !== sb) return sa - sb;
      return (b.version ?? "").localeCompare(a.version ?? "");
    });
  }, [candidates, base]);

  const [targetId, setTargetId] = useState(others[0]?.id ?? "");
  const [result, setResult] = useState<ErdCompareResult | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState("");

  const reqIdRef = useRef(0);
  const runCompare = useCallback(async () => {
    if (!targetId) return;
    const reqId = ++reqIdRef.current; // 대상 변경 시 늦게 온 응답이 최신 결과를 덮지 않게
    setLoading(true);
    setError("");
    setResult(null);
    try {
      const res = await ipc.erdProjectCompare(base.id, targetId);
      if (reqIdRef.current === reqId) setResult(res);
    } catch (e) {
      if (reqIdRef.current === reqId) setError(t.failed(errorMessage(e)));
    } finally {
      if (reqIdRef.current === reqId) setLoading(false);
    }
  }, [base.id, targetId, t]);

  useEffect(() => {
    void runCompare();
  }, [runCompare]);

  const label = (p: { name: string; version: string | null }) => (p.version ? `${p.name} · ${p.version}` : p.name);
  const s = result?.summary;
  const noChanges = result && result.tables.length === 0 && result.relations.length === 0;

  return (
    <ErdModal
      title={
        <>
          <GitCompare size={17} />
          {t.title}
        </>
      }
      onClose={onClose}
      wide
      footer={<ErdButton onClick={onClose}>{msg.erd.common.close}</ErdButton>}
    >
      <div className="flex items-center gap-2 text-[13px]">
        <span className="max-w-[45%] truncate rounded bg-raised px-2 py-1.5 font-medium" title={label(base)}>
          {label(base)}
        </span>
        <ArrowRight size={16} className="shrink-0 text-fg-dim" />
        {others.length > 0 ? (
          <select
            className={`${erdInputClass} min-w-0 flex-1`}
            value={targetId}
            onChange={(e) => setTargetId(e.target.value)}
            aria-label={t.targetAria}
          >
            {others.map((p) => (
              <option key={p.id} value={p.id}>
                {label(p)}
                {p.productLineId === base.productLineId ? "" : t.otherProductLine}
              </option>
            ))}
          </select>
        ) : (
          <span className="text-fg-dim">{t.noOthers}</span>
        )}
      </div>

      {loading && (
        <div role="status" className="flex items-center gap-2 py-4 text-[13px] text-fg-dim">
          <Loader2 size={14} className="animate-spin" />
          {t.comparing}
        </div>
      )}

      <ErdError text={error} />

      {result && s && !loading && (
        <>
          <div className="grid grid-cols-3 gap-2 text-[12px]">
            {[
              { label: t.tables, add: s.tablesAdded, del: s.tablesRemoved, mod: s.tablesModified as number | null },
              { label: t.columns, add: s.columnsAdded, del: s.columnsRemoved, mod: s.columnsModified as number | null },
              { label: t.relations, add: s.relationsAdded, del: s.relationsRemoved, mod: null },
            ].map((x) => (
              <span key={x.label} className="flex items-center gap-2 rounded border border-edge bg-raised px-3 py-2">
                <span className="text-fg-muted">{x.label}</span>
                <b className="text-add">+{x.add}</b>
                <b className="text-danger">-{x.del}</b>
                {x.mod !== null && <b className="text-mod">~{x.mod}</b>}
              </span>
            ))}
          </div>

          {noChanges && <p className="py-4 text-center text-[13px] text-fg-dim">{t.noChanges}</p>}

          {result.tables.map((tbl, ti) => (
            <div key={`${tbl.status}-${tbl.name}-${ti}`} className="rounded border border-edge">
              <div className="flex items-center gap-2 border-b border-edge bg-raised px-3 py-1.5">
                <StatusBadge status={tbl.status} />
                <span className="font-mono text-[13px] font-semibold">{tbl.name}</span>
              </div>
              {tbl.columns.length > 0 && (
                <ul className="px-3 py-1.5">
                  {tbl.columns.map((c, ci) => (
                    <ColumnDiffRow key={`${c.status}-${c.name}-${ci}`} col={c} />
                  ))}
                </ul>
              )}
            </div>
          ))}

          {result.relations.length > 0 && (
            <div className="rounded border border-edge">
              <h3 className="border-b border-edge bg-raised px-3 py-1.5 text-[13px] font-semibold">{t.relations}</h3>
              <ul className="px-3 py-1.5">
                {result.relations.map((r, ri) => (
                  <li key={`${r.status}-${r.label}-${ri}`} className="flex items-center gap-2 py-0.5 text-[12px]">
                    <StatusBadge status={r.status} />
                    <span className="font-mono">{r.label}</span>
                  </li>
                ))}
              </ul>
            </div>
          )}
        </>
      )}
    </ErdModal>
  );
}
