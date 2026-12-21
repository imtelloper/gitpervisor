// AI › 세션 내용 검색 소제목(DOCS/session-search-design.md) — 색인 상태 · 뜻 검색 모델 받기/삭제 · 턴 분석(중요도 · 사실, §13) ·
// 색인 지우기.
//
// 모델 내려받기 상태는 세션 기록 창의 안내 줄과 같은 스토어(lib/session-search-model)를 쓴다 — 한쪽에서 받는 중이면
// 다른 쪽에서도 진행률이 보이고 두 번 누를 수 없다.
import { useQueryClient } from "@tanstack/react-query";
import { Loader2 } from "lucide-react";

import { useMessages } from "../../../i18n/ui-language";
import { formatBytes } from "../../../lib/format";
import { errorMessage, ipc } from "../../../lib/ipc";
import {
  SESSION_SEARCH_MODEL_BYTES,
  SESSION_SEARCH_STATUS_KEY,
  useSessionSearchModelDownload,
  useSessionSearchStatus,
} from "../../../lib/session-search-model";
import { useUi } from "../../../stores/ui";
import { subHeading } from "./AiSection";
import { Hl, type SectionProps } from "./shared";

export function SessionSearchSection({ form, update, hl }: SectionProps) {
  const msg = useMessages();
  const t = msg.settings.sessionSearch;
  const qc = useQueryClient();
  const { data: st } = useSessionSearchStatus();
  const download = useSessionSearchModelDownload();

  const refresh = () => {
    void qc.invalidateQueries({ queryKey: SESSION_SEARCH_STATUS_KEY });
    // 세션 기록 창이 열려 있으면 결과도 다시 묻는다.
    void qc.invalidateQueries({ queryKey: ["session-search"] });
    void qc.invalidateQueries({ queryKey: ["session-search-semantic"] });
  };

  const modelSize = formatBytes(st?.modelBytes ?? SESSION_SEARCH_MODEL_BYTES);

  const deleteModel = () =>
    useUi.getState().askConfirm({
      title: t.modelDeleteTitle,
      message: t.modelDeleteMessage(modelSize),
      confirmLabel: msg.settings.ai.delete,
      danger: true,
      onConfirm: () => {
        void ipc
          .sessionSearchModelDelete()
          .catch((e) => useUi.getState().pushToast("error", errorMessage(e)))
          .finally(refresh);
      },
    });

  // 원본이 지워진 턴은 색인에만 남아 있어 되돌릴 수 없다 — 반드시 확인을 받는다.
  const resetIndex = () =>
    useUi.getState().askConfirm({
      title: t.indexResetTitle,
      message: t.indexResetMessage,
      confirmLabel: t.indexReset,
      danger: true,
      onConfirm: () => {
        void ipc
          .sessionSearchIndexReset()
          .then(() => useUi.getState().pushToast("success", t.indexResetDone))
          .catch((e) => useUi.getState().pushToast("error", errorMessage(e)))
          .finally(refresh);
      },
    });

  return (
    <>
      <div className={`border-t border-edge pt-3 ${subHeading}`}>{t.heading}</div>
      <div className="text-[11px] text-fg-dim">{t.intro}</div>

      <div className="flex flex-wrap items-center gap-x-3 gap-y-1 text-[12px] text-fg-muted">
        {st ? (
          <>
            <span>{t.statusLine(st.turns, formatBytes(st.dbBytes))}</span>
            {st.modelInstalled && <span>{t.embedded(st.embeddedTurns, st.turns)}</span>}
            {st.analysisEnabled && <span>{t.analyzed(st.analyzedTurns, st.turns)}</span>}
            {st.analyzing && (
              <span className="flex items-center gap-1 text-fg-dim">
                <Loader2 size={11} className="animate-spin" />
                {t.analyzing}
              </span>
            )}
            {(st.indexing || st.embedding) && (
              <span className="flex items-center gap-1 text-fg-dim">
                <Loader2 size={11} className="animate-spin" />
                {t.indexing}
              </span>
            )}
          </>
        ) : (
          <Loader2 size={12} className="animate-spin text-fg-dim" />
        )}
      </div>
      {st?.embedError && (
        <div className="truncate text-[11px] text-warn" title={st.embedError}>
          {t.embedError(st.embedError)}
        </div>
      )}

      <Hl id="sessionSearchModel" hl={hl}>
        <div className="flex min-w-0 items-center gap-2">
          {st?.modelInstalled ? (
            <>
              <span className="min-w-0 flex-1 truncate text-[12px]">{t.modelInstalled(modelSize)}</span>
              <button
                onClick={deleteModel}
                className="shrink-0 rounded px-2 py-0.5 text-[11px] text-danger hover:bg-danger/15"
              >
                {t.modelDelete}
              </button>
            </>
          ) : (
            <>
              <button
                onClick={download.busy ? download.cancel : download.start}
                disabled={!st || (download.busy && !download.canCancel)}
                title={msg.sessions.modelDownloadTitle}
                className="shrink-0 rounded bg-accent/20 px-2 py-1 text-xs text-accent hover:bg-accent/30 disabled:opacity-50"
              >
                {download.busy ? msg.sessions.modelCancel : msg.sessions.modelDownload(modelSize)}
              </button>
              <span
                className={`min-w-0 truncate text-[11px] ${download.error ? "text-warn" : "text-fg-dim"}`}
                title={download.error ?? undefined}
              >
                {download.progressText ??
                  (download.error ? `${msg.sessions.modelDownloadFailed} — ${download.error}` : t.modelMissing)}
              </span>
            </>
          )}
        </div>
      </Hl>

      <Hl id="sessionAnalysis" hl={hl}>
        <label className="flex items-start gap-2">
          <input
            type="checkbox"
            checked={form.sessionAnalysis}
            onChange={(e) => update("sessionAnalysis", e.target.checked)}
            className="mt-0.5 accent-accent"
          />
          <span>
            {t.analysisToggle}
            <span className="block text-[11px] text-fg-dim">{t.analysisHint}</span>
          </span>
        </label>
      </Hl>
      {st?.analysisEnabled && st.analysisError && (
        <div className="truncate text-[11px] text-warn" title={st.analysisError}>
          {t.analysisError(st.analysisError)}
        </div>
      )}

      <Hl id="sessionSearchIndexReset" hl={hl}>
        <div className="flex items-center gap-2">
          <button
            onClick={resetIndex}
            disabled={!st}
            className="shrink-0 rounded px-2 py-1 text-xs text-danger hover:bg-danger/15 disabled:opacity-50"
          >
            {t.indexReset}
          </button>
        </div>
      </Hl>
    </>
  );
}
