// 세션 내용 검색의 상태 조회와 뜻 검색 모델 내려받기 — 세션 기록 창의 안내 줄과 설정 › AI 가 함께 쓴다.
//
// 내려받기 상태는 컴포넌트가 아니라 모듈 스토어에 둔다: 받는 동안 대화상자를 닫거나 설정 카테고리를 옮겨도 백엔드 작업은
// 계속되는데, 다시 열었을 때 버튼이 새로 보이면 두 번 누르게 된다(두 번째 호출은 백엔드가 BUSY 로 거절한다).
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { create } from "zustand";

import { useMessages } from "../i18n/ui-language";
import { errorMessage, ipc, isIpcError, type LlmProgress } from "./ipc";

/** Rust `SESSION_EMBED_MODEL.size` 와 같은 값 — 받기 전에는 status 에 크기가 없어 버튼 문구용으로 둔다. */
export const SESSION_SEARCH_MODEL_BYTES = 634_553_760;
/** Rust `SESSION_EMBED_PROGRESS_NAME` — 이 이름이 아닌 진행은 먼저 받는 llama.cpp 런타임이다. */
const SESSION_SEARCH_MODEL_PROGRESS_NAME = "session-search-model";
// 색인 · 임베딩 · 분석이 도는 동안 숫자가 움직이게 — 세션 기록 창의 주기 조회와 같은 간격.
const SESSION_SEARCH_STATUS_POLL_MS = 2_000;

export const SESSION_SEARCH_STATUS_KEY = ["session-search-status"] as const;

/** `enabled` — 세션 기록 창은 글을 칠 때만 묻는다(호버 패널을 열 때마다 색인 DB 를 열지 않게). */
export function useSessionSearchStatus(enabled = true) {
  return useQuery({
    queryKey: SESSION_SEARCH_STATUS_KEY,
    queryFn: ipc.sessionSearchStatus,
    enabled,
    staleTime: 5_000,
    refetchInterval: (q) =>
      q.state.data?.indexing || q.state.data?.embedding || q.state.data?.analyzing
        ? SESSION_SEARCH_STATUS_POLL_MS
        : false,
    refetchIntervalInBackground: true,
  });
}

interface SessionSearchModelDownloadState {
  busy: boolean;
  progress: LlmProgress | null;
  error: string | null;
}

const useSessionSearchModelDownloadStore = create<SessionSearchModelDownloadState>(() => ({
  busy: false,
  progress: null,
  error: null,
}));

export function useSessionSearchModelDownload() {
  const qc = useQueryClient();
  const t = useMessages().sessions;
  const { busy, progress, error } = useSessionSearchModelDownloadStore();
  const store = useSessionSearchModelDownloadStore;

  const start = () => {
    if (store.getState().busy) return;
    store.setState({ busy: true, progress: null, error: null });
    ipc
      .sessionSearchModelDownload((p) => store.setState({ progress: p }))
      .then(
        () => store.setState({ error: null }),
        // 취소는 사용자가 고른 끝이라 사유 줄을 띄우지 않는다.
        (e) => store.setState({ error: isIpcError(e) && e.code === "CANCELLED" ? null : errorMessage(e) }),
      )
      .finally(async () => {
        // 상태를 다시 읽은 뒤에 "받는 중"을 내린다 — 먼저 내리면 그 사이 "모델 받기" 버튼이 다시 보인다(옛 modelInstalled=false).
        await qc.invalidateQueries({ queryKey: SESSION_SEARCH_STATUS_KEY }).catch(() => undefined);
        store.setState({ busy: false, progress: null });
        void qc.invalidateQueries({ queryKey: ["session-search-semantic"] });
        // 런타임을 같이 받았을 수 있다 — 설정 › AI 의 런타임 표시도 맞춘다.
        void qc.invalidateQueries({ queryKey: ["llm-status"] });
      });
  };

  const cancel = () => {
    const name = store.getState().progress?.name;
    if (name) void ipc.llmDownloadCancel(name).catch((e) => store.setState({ error: errorMessage(e) }));
  };

  const progressText = (() => {
    if (!busy) return null;
    if (!progress) return t.modelPreparing;
    const runtime = progress.name !== SESSION_SEARCH_MODEL_PROGRESS_NAME;
    switch (progress.phase) {
      case "download":
        return t.modelDownloading(runtime, progress.percent);
      case "verify":
        return t.modelVerifying;
      case "extract":
        return t.modelExtracting;
      case "done":
      case "error":
        return t.modelPreparing;
      default: {
        const never: never = progress.phase;
        return String(never);
      }
    }
  })();

  return { busy, error, progressText, canCancel: !!progress, start, cancel };
}
