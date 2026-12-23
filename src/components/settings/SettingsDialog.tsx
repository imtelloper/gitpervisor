// 설정 모달 (태스크 18) — 좌 사이드바 카테고리 + 검색. 셸이 폼 상태 전부 소유(테마 프리뷰·시크릿·
// LSP 진행·category/query), 섹션은 순수 표현. 저장 모델은 불변(전역 폼 + 단일 저장/취소).
import { useQueryClient } from "@tanstack/react-query";
import { Search, Settings as SettingsIcon, X } from "lucide-react";
import { useEffect, useMemo, useRef, useState } from "react";

import { useMessages } from "../../i18n/ui-language";
import type { NotifySecret, Settings, ThemeId } from "../../lib/ipc";
import { agentOf } from "../../lib/agent-launch";
import { errorMessage, ipc } from "../../lib/ipc";
import { refreshTerminalThemes } from "../../lib/terminal";
import { useProjects, useSetSettings, useSettings } from "../../queries";
import { useUi } from "../../stores/ui";
import { chat } from "../../lib/llm";
import { AiSection } from "./sections/AiSection";
import { AppearanceSection } from "./sections/AppearanceSection";
import { CaptureSection } from "./sections/CaptureSection";
import { CodeToolsSection } from "./sections/CodeToolsSection";
import { GeneralSection } from "./sections/GeneralSection";
import { MaintenanceSection } from "./sections/MaintenanceSection";
import { UpdateSection } from "./sections/UpdateSection";
import { NotifySection } from "./sections/NotifySection";
import { McpSection } from "./sections/McpSection";
import { RemoteSection } from "./sections/RemoteSection";
import { SessionSearchSection } from "./sections/SessionSearchSection";
import { SttSection } from "./sections/SttSection";
import { TerminalSection } from "./sections/TerminalSection";
import {
  AI_SETTINGS_TABS,
  CATEGORIES,
  matchesEntry,
  SETTINGS_INDEX,
  type AiSettingsTab,
  type SettingsCategory,
} from "./settings-index";

/** 저장 시점 정규화(클램프·trim→null) — dirty 비교와 저장 양쪽이 쓰는 순수 함수. */
function buildCleaned(f: Settings): Settings {
  return {
    ...f,
    gitPath: f.gitPath && f.gitPath.trim() ? f.gitPath.trim() : null,
    remoteRefreshMinutes: Math.max(0, Math.floor(f.remoteRefreshMinutes || 0)),
    diffFontSize: Math.min(24, Math.max(10, Math.floor(f.diffFontSize || 13))),
    terminalShell: f.terminalShell && f.terminalShell.trim() ? f.terminalShell.trim() : null,
    terminalFontSize: Math.min(24, Math.max(10, Math.floor(f.terminalFontSize || 13))),
    terminalStartAgent: agentOf(f.terminalStartAgent) ?? "",
    opencodeModel: f.opencodeModel === "local" ? "local" : "free",
    smtpHost: f.smtpHost?.trim() || null,
    smtpPort: Math.min(65535, Math.max(1, Math.floor(f.smtpPort || 587))),
    smtpUsername: f.smtpUsername?.trim() || null,
    smtpFrom: f.smtpFrom?.trim() || null,
    smtpTo: f.smtpTo?.trim() || null,
    videoFfmpegPath: f.videoFfmpegPath && f.videoFfmpegPath.trim() ? f.videoFfmpegPath.trim() : null,
    // 로컬 LLM (태스크 59 §3.6) — 컨텍스트는 2048..32768, 나머지 문자열은 trim→null.
    llmContext: Math.min(32768, Math.max(2048, Math.floor(f.llmContext || 8192))),
    llmGpuLayers: Math.min(999, Math.max(0, Math.floor(f.llmGpuLayers || 0))),
    llmCustomModelPath: f.llmCustomModelPath?.trim() || null,
    llmExternalUrl: f.llmExternalUrl?.trim() || null,
    llmExternalModel: f.llmExternalModel?.trim() || null,
    llmExternalKey: f.llmExternalKey?.trim() || null,
    // 음성 인식(태스크 72) — 언어 코드는 whisper -l 값이라 소문자로.
    sttModel: f.sttModel.trim() || "turbo-q5",
    sttLanguage: f.sttLanguage.trim().toLowerCase() || "auto",
    recordMaxMinutes: Math.min(120, Math.max(1, Math.floor(f.recordMaxMinutes || 10))),
  };
}

/** dirty 판정용 비교 — 배열은 내용 비교, 나머지는 값 비교(정규화 후). */
function settingsEqual(a: Settings, b: Settings): boolean {
  for (const k of Object.keys(a) as (keyof Settings)[]) {
    const av = a[k];
    const bv = b[k];
    if (Array.isArray(av) && Array.isArray(bv)) {
      if (av.length !== bv.length) return false;
      const as = [...av].sort();
      const bs = [...bv].sort();
      if (as.some((v, i) => v !== bs[i])) return false;
    } else if (av !== bv) {
      return false;
    }
  }
  return true;
}

/** 설정 모달 호스트 — 툴바 ⚙ 버튼으로 연다. */
export function SettingsDialog() {
  const open = useUi((s) => s.settingsOpen);
  const setOpen = useUi((s) => s.setSettingsOpen);
  // openSettings("update") 같은 딥링크가 남긴 1회성 요청 — 아래 효과에서 소비한다.
  const requestedCategory = useUi((s) => s.settingsCategory);
  const requestedAiTab = useUi((s) => s.settingsAiTab);
  const { data: settings } = useSettings();
  const { data: projects } = useProjects();
  const save = useSetSettings();
  const qc = useQueryClient();
  const msg = useMessages();

  const [form, setForm] = useState<Settings | null>(null);
  const [category, setCategory] = useState<SettingsCategory>("general");
  const [aiTab, setAiTab] = useState<AiSettingsTab>("llm");
  const [query, setQuery] = useState("");
  const [lspBusy, setLspBusy] = useState(false);
  const [lspStatus, setLspStatus] = useState("");
  const [ffmpegBusy, setFfmpegBusy] = useState(false);
  const [ffmpegStatus, setFfmpegStatus] = useState("");
  // AI(태스크 59) — 2.5GB 다운로드 중 카테고리를 옮겨도 진행이 살아 있도록 셸이 소유한다(§3.6 I1).
  const [llmRuntimeBusy, setLlmRuntimeBusy] = useState(false);
  const [llmRuntimeStatus, setLlmRuntimeStatus] = useState("");
  const [llmModelBusy, setLlmModelBusy] = useState<string | null>(null);
  const [llmModelStatus, setLlmModelStatus] = useState("");
  const [llmTestBusy, setLlmTestBusy] = useState(false);
  const [llmTestOutput, setLlmTestOutput] = useState("");
  // 음성 인식(태스크 72) — 위 AI 다운로드와 같은 이유로 셸이 소유한다.
  const [sttRuntimeBusy, setSttRuntimeBusy] = useState(false);
  const [sttRuntimeStatus, setSttRuntimeStatus] = useState("");
  const [sttModelBusy, setSttModelBusy] = useState<string | null>(null);
  const [sttModelStatus, setSttModelStatus] = useState("");
  const [slackSecret, setSlackSecret] = useState("");
  const [smtpSecret, setSmtpSecret] = useState("");
  const [slackHas, setSlackHas] = useState(false);
  const [smtpHas, setSmtpHas] = useState(false);
  // 유지보수 섹션은 첫 진입 후 계속 마운트(hidden)해 자체 상태(선택 Set·busy·로그)를 보존(§3.6 I1).
  const [maintVisited, setMaintVisited] = useState(false);

  // 모달 열 때 폼 초기화 + 검색 리셋(I5) + 시크릿 저장 여부 조회.
  useEffect(() => {
    if (open && settings) setForm({ ...settings });
    if (open) {
      setSlackSecret("");
      setSmtpSecret("");
      setQuery("");
      void ipc.notifyHasSecret("slack").then(setSlackHas).catch(() => {});
      void ipc.notifyHasSecret("smtp").then(setSmtpHas).catch(() => {});
    }
  }, [open, settings]);

  // 딥링크 소비 — 요청이 있을 때만 카테고리를 옮기고 곧바로 비운다. 그래야 그냥 ⚙로 다시 열 때는
  // 기존 시맨틱(마지막에 보던 카테고리 유지)이 그대로 남는다.
  useEffect(() => {
    if (!open || !requestedCategory) return;
    setCategory(requestedCategory);
    // AI 딥링크는 대부분 "모델을 준비하세요" 안내(번역 · 요약 · 리포트)라 하위 탭을 안 주면 로컬 LLM 이다.
    if (requestedCategory === "ai") setAiTab(requestedAiTab ?? "llm");
    useUi.setState({ settingsCategory: null, settingsAiTab: null });
  }, [open, requestedCategory, requestedAiTab]);

  useEffect(() => {
    if (category === "maintenance") setMaintVisited(true);
  }, [category]);

  // 검색 매칭.
  const matched = useMemo(() => {
    const q = query.trim();
    if (!q) return null;
    return SETTINGS_INDEX.filter((e) => matchesEntry(e, q));
  }, [query]);
  const matchedCats = useMemo(
    () => (matched ? new Set(matched.map((m) => m.category)) : null),
    [matched],
  );
  const matchedAiTabs = useMemo(
    () => (matched ? new Set(matched.filter((m) => m.category === "ai").map((m) => m.aiTab ?? "llm")) : null),
    [matched],
  );

  // 검색 시 현재 카테고리가 매칭 밖이면 첫 매칭 카테고리로 자동 전환(I3). deps는 query만 —
  // 검색 중 사용자가 카테고리를 눌러도(setCategory) query 불변이라 그 선택이 유지된다.
  useEffect(() => {
    if (!matched || matched.length === 0) return;
    const cats = new Set(matched.map((m) => m.category));
    const nextCategory = cats.has(category) ? category : matched[0].category;
    if (nextCategory !== category) setCategory(nextCategory);
    // AI 안에서도 같은 규칙 — 지금 하위 탭에 맞는 항목이 없으면 첫 매칭 탭으로.
    const aiEntries = matched.filter((m) => m.category === "ai");
    if (nextCategory === "ai" && aiEntries.length > 0 && !aiEntries.some((m) => (m.aiTab ?? "llm") === aiTab))
      setAiTab(aiEntries[0].aiTab ?? "llm");
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [query]);

  // 하이라이트 키 — 현재 카테고리의 매칭 필드. 조건 렌더로 숨은 필드(부모 토글 off)는 토글로 폴백(C3).
  const hl = useMemo(() => {
    const s = new Set<string>();
    if (!matched || !form) return s;
    for (const m of matched) {
      if (m.category !== category) continue;
      const id = m.key ?? m.id;
      if (!id) continue;
      if (m.parentToggle && form[m.parentToggle] === false) s.add(m.parentToggle);
      else s.add(String(id));
    }
    return s;
  }, [matched, category, form]);

  // dirty(I2): 정규화 비교 + 배열 내용 비교 + 시크릿 입력 non-empty.
  const isDirty = useMemo(() => {
    if (!form || !settings) return false;
    if (slackSecret.trim() || smtpSecret.trim()) return true;
    return !settingsEqual(buildCleaned(form), settings);
  }, [form, settings, slackSecret, smtpSecret]);

  // Esc — 검색어 있으면 클리어, 없으면 닫기. 위층 모달(confirm/prompt)엔 양보(M3).
  const escRef = useRef<() => void>(() => {});
  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      const ui = useUi.getState();
      if (ui.prompt || ui.confirm) return;
      e.preventDefault();
      escRef.current();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [open]);

  if (!open || !form) return null;

  const update = <K extends keyof Settings>(key: K, value: Settings[K]) =>
    setForm((f) => (f ? { ...f, [key]: value } : f));

  // 테마 라이브 프리뷰 — App의 테마 effect는 저장값 의존이라 직접 dataset.theme + 터미널 재적용.
  const previewTheme = (id: ThemeId) => {
    update("theme", id);
    document.documentElement.dataset.theme = id;
    refreshTerminalThemes();
  };

  // 저장 없이 닫기 — 프리뷰로 바꾼 테마를 저장값으로 복원. 배경클릭·X·취소·Esc 4경로 전부 이 함수.
  const closeWithoutSave = () => {
    const saved = settings?.theme ?? "monokai-soft";
    if (document.documentElement.dataset.theme !== saved) {
      document.documentElement.dataset.theme = saved;
      refreshTerminalThemes();
    }
    setOpen(false);
  };
  escRef.current = () => {
    if (query) setQuery("");
    else closeWithoutSave();
  };

  async function persist(): Promise<boolean> {
    if (!form) return false;
    try {
      if (slackSecret.trim()) {
        await ipc.notifySetSecret("slack", slackSecret.trim());
        setSlackSecret("");
        setSlackHas(true);
      }
      if (smtpSecret.trim()) {
        await ipc.notifySetSecret("smtp", smtpSecret.trim());
        setSmtpSecret("");
        setSmtpHas(true);
      }
      await save.mutateAsync(buildCleaned(form));
      return true;
    } catch (e) {
      useUi.getState().pushToast("error", errorMessage(e));
      return false;
    }
  }

  function handleSave() {
    void persist().then((ok) => {
      if (ok) setOpen(false);
    });
  }

  // 테스트 — 현재 설정+시크릿을 먼저 저장(다른 카테고리 미저장분 포함)한 뒤 발송(§6 I4).
  function handleTest(channel: NotifySecret) {
    void persist().then((ok) => {
      if (!ok) return;
      void ipc
        .notifyTest(channel)
        .then(() => useUi.getState().pushToast("success", msg.settings.dialog.testNotifySent))
        .catch((e) => useUi.getState().pushToast("error", errorMessage(e)));
    });
  }

  async function downloadLspServers() {
    setLspBusy(true);
    setLspStatus(msg.settings.dialog.downloadPreparing);
    try {
      const failed: string[] = [];
      let noNode = false;
      // 앱 내 다운로드 가능한 서버만(php=npm, zig=네이티브). ruby/csharp/java/go는 PATH 발견 — 툴체인 설치본 사용.
      for (const lang of ["py", "ts", "php", "cpp", "rust", "lua", "zig"] as const) {
        const res = await ipc.lspEnsure(lang, (p) => {
          const ph =
            p.phase === "download"
              ? msg.settings.dialog.lspPhaseDownloading
              : p.phase === "done"
                ? msg.settings.dialog.lspPhaseDone
                : msg.settings.dialog.phaseFailed;
          setLspStatus(`${p.name}: ${ph}${p.message ? ` (${p.message})` : ""}`);
        });
        if (!res.nodeFound && (lang === "py" || lang === "ts" || lang === "php")) noNode = true;
        failed.push(...res.missing);
      }
      if (noNode) setLspStatus(msg.settings.dialog.lspNoNode);
      else if (failed.length)
        setLspStatus(msg.settings.dialog.lspPartialFailure([...new Set(failed)].join(", ")));
      else setLspStatus(msg.settings.dialog.lspInstalled);
    } catch {
      setLspStatus(msg.settings.dialog.lspDownloadFailed);
    }
    setLspBusy(false);
  }

  async function downloadFfmpeg() {
    setFfmpegBusy(true);
    setFfmpegStatus(msg.settings.dialog.downloadPreparing);
    try {
      const res = await ipc.videoToolEnsure((p) => {
        if (p.phase === "download") setFfmpegStatus(msg.settings.dialog.phaseDownloading(p.percent));
        else if (p.phase === "extract") setFfmpegStatus(msg.settings.dialog.phaseExtracting);
        else if (p.phase === "error")
          setFfmpegStatus(`⚠ ${p.message ?? msg.settings.dialog.phaseFailed}`);
      });
      setFfmpegStatus(
        res.found
          ? msg.settings.dialog.ffmpegInstalled(res.version)
          : msg.settings.dialog.ffmpegStillMissing,
      );
      // 열려 있는 플레이어·이 섹션의 발견 상태를 즉시 갱신.
      void qc.invalidateQueries({ queryKey: ["video-tool"] });
    } catch (e) {
      setFfmpegStatus(`⚠ ${errorMessage(e)}`);
    }
    setFfmpegBusy(false);
  }

  // ---- AI (태스크 59) ----
  // 다운로드 진행 phase → 상태 줄. ffmpeg 매핑과 같은 형식이라 그대로 재사용한다.
  const llmPhase = (p: { phase: string; percent: number | null; message: string | null }) => {
    if (p.phase === "download") return msg.settings.dialog.phaseDownloading(p.percent);
    if (p.phase === "verify") return msg.settings.dialog.phaseVerifying;
    if (p.phase === "extract") return msg.settings.dialog.phaseExtracting;
    if (p.phase === "error") return `⚠ ${p.message ?? msg.settings.dialog.phaseFailed}`;
    return msg.settings.dialog.phaseDone;
  };
  const refreshLlm = () => void qc.invalidateQueries({ queryKey: ["llm-status"] });

  async function downloadLlmRuntime() {
    setLlmRuntimeBusy(true);
    setLlmRuntimeStatus(msg.settings.dialog.downloadPreparing);
    try {
      await ipc.llmRuntimeEnsure((p) => setLlmRuntimeStatus(llmPhase(p)));
      setLlmRuntimeStatus(msg.settings.dialog.installed);
    } catch (e) {
      setLlmRuntimeStatus(`⚠ ${errorMessage(e)}`);
    }
    setLlmRuntimeBusy(false);
    refreshLlm();
  }

  async function downloadLlmModel(id: string) {
    setLlmModelBusy(id);
    setLlmModelStatus(msg.settings.dialog.downloadPreparing);
    try {
      await ipc.llmModelDownload(id, (p) => setLlmModelStatus(llmPhase(p)));
      setLlmModelStatus(msg.settings.dialog.installed);
    } catch (e) {
      setLlmModelStatus(`⚠ ${errorMessage(e)}`);
    }
    setLlmModelBusy(null);
    refreshLlm();
  }

  // GB 단위 재다운로드가 걸린 파괴적 동작 — 반드시 확인을 받는다(§7).
  function deleteLlmModel(id: string, label: string) {
    useUi.getState().askConfirm({
      title: msg.settings.ai.deleteModelTitle,
      message: msg.settings.ai.deleteModelMessage(label),
      confirmLabel: msg.settings.ai.delete,
      danger: true,
      onConfirm: () => {
        void ipc
          .llmModelDelete(id)
          .then(() => setLlmModelStatus(msg.settings.ai.deleted))
          .catch((e) => useUi.getState().pushToast("error", errorMessage(e)))
          .finally(refreshLlm);
      },
    });
  }

  // ---- 음성 인식(태스크 72) ----
  const refreshStt = () => void qc.invalidateQueries({ queryKey: ["stt-status"] });

  async function downloadSttRuntime() {
    setSttRuntimeBusy(true);
    setSttRuntimeStatus(msg.settings.dialog.downloadPreparing);
    try {
      await ipc.sttRuntimeEnsure((p) => setSttRuntimeStatus(llmPhase(p)));
      setSttRuntimeStatus(msg.settings.dialog.installed);
    } catch (e) {
      setSttRuntimeStatus(`⚠ ${errorMessage(e)}`);
    }
    setSttRuntimeBusy(false);
    refreshStt();
  }

  async function downloadSttModel(id: string) {
    setSttModelBusy(id);
    setSttModelStatus(msg.settings.dialog.downloadPreparing);
    try {
      await ipc.sttModelDownload(id, (p) => setSttModelStatus(llmPhase(p)));
      setSttModelStatus(msg.settings.dialog.installed);
    } catch (e) {
      setSttModelStatus(`⚠ ${errorMessage(e)}`);
    }
    setSttModelBusy(null);
    refreshStt();
  }

  function deleteSttModel(id: string, label: string) {
    useUi.getState().askConfirm({
      title: msg.settings.stt.deleteModelTitle,
      message: msg.settings.ai.deleteModelMessage(label),
      confirmLabel: msg.settings.ai.delete,
      danger: true,
      onConfirm: () => {
        void ipc
          .sttModelDelete(id)
          .then(() => setSttModelStatus(msg.settings.ai.deleted))
          .catch((e) => useUi.getState().pushToast("error", errorMessage(e)))
          .finally(refreshStt);
      },
    });
  }

  // 테스트 — 저장 전 폼 값이 아니라 **저장된 설정**으로 돈다(백엔드가 settings를 읽는다).
  // 그래서 먼저 persist한 뒤 보낸다(알림 테스트 I4와 같은 이유).
  function testLlm() {
    setLlmTestBusy(true);
    setLlmTestOutput("");
    void persist().then((ok) => {
      if (!ok) {
        setLlmTestBusy(false);
        return;
      }
      let acc = "";
      void chat(
        [{ role: "user", content: msg.settings.ai.testPrompt }],
        (delta) => {
          acc += delta;
          setLlmTestOutput(acc);
        },
        {
          maxTokens: 200,
          onProgress: (_phase, message) => setLlmTestOutput(message ?? ""),
        },
      )
        .catch((e) => setLlmTestOutput(`⚠ ${errorMessage(e)}`))
        .finally(() => {
          setLlmTestBusy(false);
          refreshLlm();
        });
    });
  }

  const noResults = matched != null && matched.length === 0;

  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/50"
      onClick={closeWithoutSave}
    >
      <div
        className="flex h-[min(640px,85vh)] w-[860px] max-w-[95vw] flex-col overflow-hidden rounded-lg border border-edge bg-panel shadow-xl"
        onClick={(e) => e.stopPropagation()}
      >
        {/* 헤더 */}
        <div className="flex shrink-0 items-center gap-2 border-b border-edge px-5 py-3">
          <SettingsIcon size={16} className="text-fg-muted" />
          <span className="font-semibold">{msg.settings.dialog.title}</span>
          <div className="flex-1" />
          <button
            onClick={closeWithoutSave}
            className="rounded p-1 text-fg-dim hover:bg-raised hover:text-fg"
          >
            <X size={15} />
          </button>
        </div>

        {/* 본문 — 좌 사이드바 + 우 카테고리 */}
        <div className="flex min-h-0 flex-1">
          <div className="flex w-[200px] shrink-0 flex-col border-r border-edge">
            <div className="flex items-center gap-2 border-b border-edge px-3 py-2">
              <Search size={13} className="text-fg-muted" />
              <input
                value={query}
                onChange={(e) => setQuery(e.target.value)}
                placeholder={msg.settings.dialog.searchPlaceholder}
                className="min-w-0 flex-1 bg-transparent text-[13px] outline-none placeholder:text-fg-dim"
              />
            </div>
            <div className="flex-1 overflow-y-auto py-1">
              {CATEGORIES.map((c) => {
                const active = category === c.id;
                const dimmed = matchedCats != null && !matchedCats.has(c.id);
                const Icon = c.icon;
                return (
                  <button
                    key={c.id}
                    onClick={() => setCategory(c.id)}
                    className={`flex w-full items-center gap-2 border-l-2 px-3 py-1.5 text-left text-[13px] ${
                      active
                        ? "border-accent bg-selection text-fg"
                        : "border-transparent text-fg-muted hover:bg-raised"
                    } ${dimmed ? "opacity-40" : ""}`}
                  >
                    <Icon size={14} className="shrink-0" />
                    <span className="truncate">{msg.settings.categoryLabel[c.id]}</span>
                  </button>
                );
              })}
            </div>
          </div>

          {category === "ai" && (
            <div className="flex w-[150px] shrink-0 flex-col overflow-y-auto border-r border-edge py-1">
              {AI_SETTINGS_TABS.map((tab) => {
                const active = aiTab === tab.id;
                const dimmed = matchedAiTabs != null && !matchedAiTabs.has(tab.id);
                const Icon = tab.icon;
                return (
                  <button
                    key={tab.id}
                    onClick={() => setAiTab(tab.id)}
                    className={`flex w-full items-center gap-2 border-l-2 px-3 py-1.5 text-left text-[13px] ${
                      active
                        ? "border-accent bg-selection text-fg"
                        : "border-transparent text-fg-muted hover:bg-raised"
                    } ${dimmed ? "opacity-40" : ""}`}
                  >
                    <Icon size={14} className="shrink-0" />
                    <span className="truncate">{msg.settings.aiTabLabel[tab.id]}</span>
                  </button>
                );
              })}
            </div>
          )}

          <div className="min-w-0 flex-1 space-y-4 overflow-y-auto p-5 text-[13px]">
            {noResults && (
              <div className="text-[12px] text-fg-dim">{msg.settings.dialog.noResults(query)}</div>
            )}
            {category === "general" && <GeneralSection form={form} update={update} hl={hl} />}
            {category === "capture" && <CaptureSection form={form} update={update} hl={hl} />}
            {category === "appearance" && (
              <AppearanceSection form={form} update={update} hl={hl} previewTheme={previewTheme} />
            )}
            {category === "codetools" && (
              <CodeToolsSection
                form={form}
                update={update}
                hl={hl}
                projects={projects}
                lspBusy={lspBusy}
                lspStatus={lspStatus}
                onDownload={() => void downloadLspServers()}
                ffmpegBusy={ffmpegBusy}
                ffmpegStatus={ffmpegStatus}
                onFfmpegDownload={() => void downloadFfmpeg()}
              />
            )}
            {category === "terminal" && <TerminalSection form={form} update={update} hl={hl} />}
            {category === "notify" && (
              <NotifySection
                form={form}
                update={update}
                hl={hl}
                slackSecret={slackSecret}
                setSlackSecret={setSlackSecret}
                smtpSecret={smtpSecret}
                setSmtpSecret={setSmtpSecret}
                slackHas={slackHas}
                smtpHas={smtpHas}
                onTest={handleTest}
              />
            )}
            {/* 유지보수 — 첫 진입 후 hidden 마운트 유지(I1). */}
            {maintVisited && (
              <div className={category === "maintenance" ? "space-y-4" : "hidden"}>
                <MaintenanceSection hl={hl} />
              </div>
            )}
            {/* 하위 탭마다 한 섹션 — 각 섹션 맨 위의 구분선 소제목은 탭 첫머리라 선을 뺀다. */}
            {category === "ai" && (
              <div className="space-y-4 [&>:first-child]:border-t-0 [&>:first-child]:pt-0">
                {aiTab === "llm" && (
                  <AiSection
                    form={form}
                    update={update}
                    hl={hl}
                    runtimeBusy={llmRuntimeBusy}
                    runtimeStatus={llmRuntimeStatus}
                    onRuntimeDownload={() => void downloadLlmRuntime()}
                    modelBusy={llmModelBusy}
                    modelStatus={llmModelStatus}
                    onModelDownload={(id) => void downloadLlmModel(id)}
                    onModelDelete={deleteLlmModel}
                    onCancel={(name) => void ipc.llmDownloadCancel(name)}
                    testBusy={llmTestBusy}
                    testOutput={llmTestOutput}
                    onTest={testLlm}
                  />
                )}
                {aiTab === "stt" && (
                  <SttSection
                    form={form}
                    update={update}
                    hl={hl}
                    runtimeBusy={sttRuntimeBusy}
                    runtimeStatus={sttRuntimeStatus}
                    onRuntimeDownload={() => void downloadSttRuntime()}
                    modelBusy={sttModelBusy}
                    modelStatus={sttModelStatus}
                    onModelDownload={(id) => void downloadSttModel(id)}
                    onModelDelete={deleteSttModel}
                    onCancel={(name) => void ipc.llmDownloadCancel(name)}
                  />
                )}
                {aiTab === "sessionSearch" && <SessionSearchSection form={form} update={update} hl={hl} />}
                {aiTab === "mcp" && <McpSection form={form} update={update} hl={hl} />}
              </div>
            )}
            {category === "update" && <UpdateSection hl={hl} />}
            {/* 범주 버튼은 remote-availability 가 숨긴다 — 여기까지 오는 길(사이드바·패널의 [원격 설정])이 그 뒤에 있다. */}
            {category === "remote" && <RemoteSection />}
          </div>
        </div>

        {/* 푸터 */}
        <div className="flex shrink-0 items-center gap-2 border-t border-edge px-5 py-3">
          {isDirty && (
            <span className="flex items-center gap-1.5 text-[11px] text-warn">
              <span className="h-1.5 w-1.5 rounded-full bg-warn" />
              {msg.settings.dialog.unsaved}
            </span>
          )}
          <div className="flex-1" />
          <button
            onClick={closeWithoutSave}
            className="rounded px-3 py-1.5 text-fg-muted hover:bg-raised"
          >
            {msg.settings.dialog.cancel}
          </button>
          <button
            onClick={handleSave}
            disabled={save.isPending}
            className="rounded bg-accent px-3 py-1.5 font-medium text-on-accent hover:bg-accent-hover disabled:opacity-50"
          >
            {save.isPending ? msg.settings.dialog.saving : msg.settings.dialog.save}
          </button>
        </div>
      </div>
    </div>
  );
}
