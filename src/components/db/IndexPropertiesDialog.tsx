// 인덱스 속성 — SSMS "인덱스 속성"의 여섯 쪽(일반·옵션·스토리지·필터·조각화·확장 속성)과 [스크립트]를 한 장에 모은다. 읽기 전용.

import { useQuery } from "@tanstack/react-query";
import { Copy, KeyRound, ListTree } from "lucide-react";
import type { ReactNode } from "react";

import type { Messages } from "../../i18n/messages";
import { useMessages } from "../../i18n/ui-language";
import { fmtInt } from "../../i18n/format-locale";
import { copyWithToast } from "../../lib/clipboard";
import { formatBytes } from "../../lib/format";
import { errorMessage, ipc, type DbEngine, type IndexInfo, type IndexOption, type TableMeta } from "../../lib/ipc";
import { useOccludesWebview } from "../../stores/occlusion";

type Text = Messages["db"]["indexProps"];

function indexKindLabel(t: Text, kind: string): string {
  if (kind === "CLUSTERED") return t.clustered;
  if (kind === "NONCLUSTERED") return t.nonclustered;
  return kind; // 엔진 고유 이름(BTREE · GIN · NONCLUSTERED COLUMNSTORE …)은 그대로
}

/** SSMS 트리의 괄호 안과 같은 요약 — "비고유, 비클러스터형, 필터링됨". PK 는 고유가 당연해 유형만 적는다. */
export function indexSummary(t: Text, i: IndexInfo): string {
  return [
    i.primary ? null : i.unique ? t.unique : t.nonUnique,
    indexKindLabel(t, i.kind),
    i.filter !== null ? t.filtered : null,
    i.disabled ? t.disabled : null,
  ]
    .filter(Boolean)
    .join(", ");
}

/** 마우스를 올렸을 때 — 열지 않고도 어떤 컬럼인지 보인다. */
export function indexTooltip(t: Text, i: IndexInfo): string {
  return [
    `${i.name} (${indexSummary(t, i)})`,
    i.columns.map((c) => (c.name || t.expression) + (c.descending ? " DESC" : "")).join(", "),
    i.included.length > 0 ? `INCLUDE (${i.included.join(", ")})` : null,
    i.filter !== null ? `WHERE ${i.filter}` : null,
  ]
    .filter(Boolean)
    .join("\n");
}

export function IndexIcon({ index }: { index: IndexInfo }) {
  return index.primary ? (
    <KeyRound size={11} className="shrink-0 text-mod" />
  ) : (
    <ListTree size={11} className="shrink-0 text-fg-dim" />
  );
}

function ColumnTable({
  t,
  meta,
  rows,
  keys,
}: {
  t: Text;
  meta: TableMeta;
  rows: { name: string; descending: boolean }[];
  /** 키 컬럼 표에만 순번·정렬 순서가 있다 */
  keys: boolean;
}) {
  const showBytes = meta.columns.some((c) => c.maxBytes !== null);
  const head = [
    ...(keys ? ["#"] : []),
    t.columnName,
    ...(keys ? [t.sortOrder] : []),
    t.dataType,
    ...(showBytes ? [t.size] : []),
    t.identity,
    t.nullable,
  ];
  return (
    <div className="mt-1 overflow-x-auto rounded border border-edge">
      <table className="w-full border-collapse whitespace-nowrap text-left text-[12px]">
        <thead className="bg-raised text-fg-dim">
          <tr>
            {head.map((h) => (
              <th key={h} className="px-2 py-1 font-medium">
                {h}
              </th>
            ))}
          </tr>
        </thead>
        <tbody>
          {rows.map((row, n) => {
            const c = meta.columns.find((x) => x.name === row.name); // 식이면 없다
            const yesNo = (v: boolean | undefined) => (v === undefined ? "—" : v ? t.yes : t.no);
            const cells: ReactNode[] = [
              ...(keys ? [n + 1] : []),
              <span className="text-fg">{row.name || t.expression}</span>,
              ...(keys ? [row.descending ? t.descending : t.ascending] : []),
              c?.typeName ?? "—",
              ...(showBytes ? [c?.maxBytes == null ? "—" : c.maxBytes < 0 ? "MAX" : c.maxBytes] : []),
              yesNo(c?.identity),
              yesNo(c?.nullable),
            ];
            return (
              <tr key={n} className="border-t border-edge/60 text-fg-muted">
                {cells.map((cell, k) => (
                  <td key={k} className="px-2 py-1">
                    {cell}
                  </td>
                ))}
              </tr>
            );
          })}
        </tbody>
      </table>
    </div>
  );
}

function OptionGrid({ options, wide }: { options: IndexOption[]; wide?: boolean }) {
  return (
    <dl
      className={`mt-1 grid gap-x-4 gap-y-1 font-mono text-[11px] ${wide ? "grid-cols-[auto_1fr]" : "grid-cols-[auto_1fr_auto_1fr]"}`}
    >
      {options.map((o) => (
        <div key={o.name} className="contents">
          <dt className="text-fg-dim">{o.name}</dt>
          <dd className="whitespace-pre-wrap break-all text-fg">{o.value}</dd>
        </div>
      ))}
    </dl>
  );
}

/** 누를 때만 잰다 — 큰 인덱스는 서버가 수십 초 읽는다. */
function FragmentationSection({
  t,
  connId,
  database,
  table,
  index,
}: {
  t: Text;
  connId: string;
  database: string;
  table: string;
  index: string;
}) {
  const q = useQuery({
    queryKey: ["db-index-fragmentation", connId, database, table, index],
    queryFn: () => ipc.dbIndexFragmentation(connId, database, table, index),
    enabled: false,
    retry: false,
    gcTime: 0, // 창을 닫으면 버린다 — 다시 열었을 때 옛 값이 지금 값처럼 보이지 않게
  });
  const f = q.data;
  const pct = (n: number) => `${n.toFixed(2)}%`;
  return (
    <section className="mt-4" data-testid="index-fragmentation">
      <div className="flex items-center gap-2">
        <h3 className="font-medium">{t.fragmentation}</h3>
        <button
          // disabled 로 막으면 포커스를 잃어 Esc 로 창이 안 닫힌다 — 재는 중의 클릭은 진행 중인 측정에 합친다.
          onClick={() => void q.refetch({ cancelRefetch: false })}
          aria-busy={q.isFetching}
          className={`rounded border border-edge px-2 py-0.5 text-[12px] text-fg-muted hover:bg-raised hover:text-fg ${q.isFetching ? "opacity-50" : ""}`}
        >
          {q.isFetching ? t.measuring : q.isFetched ? t.measureAgain : t.measure}
        </button>
      </div>
      {q.error ? (
        <div role="alert" className="mt-1 break-all text-[12px] text-danger">
          {errorMessage(q.error)}
        </div>
      ) : f ? (
        <dl className="mt-1 grid grid-cols-[auto_1fr_auto_1fr] gap-x-4 gap-y-1 text-[12px]">
          {(
            [
              [t.fragmentationPct, pct(f.fragmentationPct)],
              [t.pageFullness, f.pageFullnessPct === null ? "—" : pct(f.pageFullnessPct)],
              [t.pages, fmtInt(f.pages)],
              [t.depth, f.depth],
              [t.rows, f.rows === null ? "—" : fmtInt(f.rows)],
              [t.ghostRows, f.ghostRows === null ? "—" : fmtInt(f.ghostRows)],
            ] as const
          ).map(([k, v]) => (
            <div key={k} className="contents">
              <dt className="text-fg-dim">{k}</dt>
              <dd className="tabular-nums text-fg">{v}</dd>
            </div>
          ))}
        </dl>
      ) : (
        <div className="mt-1 text-[12px] text-fg-dim">{f === null ? t.fragmentationNone : t.fragmentationHint}</div>
      )}
    </section>
  );
}

export function IndexPropertiesDialog({
  connId,
  database,
  engine,
  table,
  index,
  meta,
  onClose,
}: {
  connId: string;
  database: string;
  engine: DbEngine;
  table: string;
  index: IndexInfo;
  meta: TableMeta;
  onClose: () => void;
}) {
  const t = useMessages().db.indexProps;
  useOccludesWebview(true);
  const rows: [string, ReactNode][] = [
    [t.table, table],
    [t.indexName, index.name],
    [t.indexType, indexKindLabel(t, index.kind) + (index.primary ? ` · ${t.primaryKey}` : "")],
    [t.uniqueLabel, index.unique ? t.yes : t.no],
    ...(index.disabled ? [[t.status, <span className="text-warn">{t.disabled}</span>] as [string, ReactNode]] : []),
    [t.filter, index.filter !== null ? <code className="font-mono text-[12px]">{index.filter}</code> : t.none],
    ...(index.sizeBytes !== null ? [[t.diskSize, formatBytes(index.sizeBytes)] as [string, ReactNode]] : []),
  ];
  return (
    <div
      className="fixed inset-0 z-[60] flex items-center justify-center bg-black/50"
      onClick={onClose}
      onKeyDown={(e) => {
        e.stopPropagation(); // 뒤쪽 DB 탭의 단축키(F5 실행 등)가 돌지 않게
        if (e.key === "Escape") onClose();
      }}
    >
      <div
        role="dialog"
        tabIndex={-1} // 안의 글자를 눌러도 포커스가 창 안에 남아 Esc 가 먹게
        aria-modal="true"
        aria-label={t.title(index.name)}
        data-testid="index-properties"
        className="flex max-h-[85vh] w-[620px] max-w-[92vw] select-text flex-col rounded-lg border border-edge bg-panel p-4 text-[13px] shadow-xl outline-none"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="flex items-center gap-2 font-semibold">
          <IndexIcon index={index} />
          <span className="truncate">{t.title(index.name)}</span>
        </div>
        <div className="mt-3 min-h-0 flex-1 overflow-y-auto">
          <dl className="grid grid-cols-[auto_1fr] gap-x-4 gap-y-1.5">
            {rows.map(([k, v]) => (
              <div key={k} className="contents">
                <dt className="text-fg-dim">{k}</dt>
                <dd className="min-w-0 break-all text-fg">{v}</dd>
              </div>
            ))}
          </dl>
          {index.columns.length > 0 && (
            <section className="mt-4">
              <h3 className="font-medium">{t.keyColumns(index.columns.length)}</h3>
              <ColumnTable t={t} meta={meta} rows={index.columns} keys />
            </section>
          )}
          <section className="mt-4">
            <h3 className="font-medium">{t.includedColumns(index.included.length)}</h3>
            {index.included.length > 0 ? (
              <ColumnTable t={t} meta={meta} rows={index.included.map((name) => ({ name, descending: false }))} keys={false} />
            ) : (
              <div className="mt-1 text-[12px] text-fg-dim">{t.none}</div>
            )}
          </section>
          {index.options.length > 0 && (
            <section className="mt-4">
              <h3 className="font-medium">{t.options}</h3>
              <OptionGrid options={index.options} />
            </section>
          )}
          {engine === "mssql" && (
            <FragmentationSection t={t} connId={connId} database={database} table={table} index={index.name} />
          )}
          {engine !== "sqlite" && (
            <section className="mt-4">
              <h3 className="font-medium">{t.properties}</h3>
              {index.properties.length > 0 ? (
                <OptionGrid options={index.properties} wide />
              ) : (
                <div className="mt-1 text-[12px] text-fg-dim">{t.none}</div>
              )}
            </section>
          )}
          <section className="mt-4">
            <div className="flex items-center gap-2">
              <h3 className="font-medium">{t.script}</h3>
              {index.script !== null && (
                <button
                  onClick={() => index.script !== null && copyWithToast(index.script)}
                  className="flex items-center gap-1 rounded border border-edge px-2 py-0.5 text-[12px] text-fg-muted hover:bg-raised hover:text-fg"
                >
                  <Copy size={11} />
                  {t.copyScript}
                </button>
              )}
            </div>
            {index.script !== null ? (
              <pre
                data-testid="index-script"
                className="mt-1 whitespace-pre-wrap break-all rounded border border-edge bg-base p-2 font-mono text-[11px] text-fg"
              >
                {index.script}
              </pre>
            ) : (
              <div className="mt-1 text-[12px] text-fg-dim">{t.scriptUnavailable}</div>
            )}
          </section>
        </div>
        <div className="mt-4 flex justify-end">
          <button
            autoFocus
            onClick={onClose}
            className="rounded bg-accent px-3 py-1.5 font-medium text-on-accent hover:bg-accent-hover"
          >
            {t.close}
          </button>
        </div>
      </div>
    </div>
  );
}
