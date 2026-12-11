import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { HardDrive, Server } from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import { useMessages } from "../../i18n/ui-language";
import { errorMessage, ipc, type FileManagerRemote, type FmPromptRequest, type FmRemoteInfo, type FmTransferItem } from "../../lib/ipc";
import { isWindows } from "../../lib/platform";
import { useFileTransfers } from "../../stores/fileTransfers";
import { useSettings } from "../../queries";
import { useUi } from "../../stores/ui";
import { ConfirmHost } from "../common/ConfirmDialog";
import { PromptHost } from "../common/PromptDialog";
import { Toasts } from "../common/Toast";
import { FloatTitleBar } from "../FloatTitleBar";
import { FileManagerPane, type FmPaneSource } from "./FileManagerPane";
import { FileManagerPromptDialog } from "./FileManagerPromptDialog";
import { FileConflictDialog, FileTransferList } from "./FileTransferList";

type RemoteStatus = { kind: "connecting" } | { kind: "ready"; info: FmRemoteInfo } | { kind: "failed"; reason: string };

/** 이 PC 창이 차지하는 비율(0.2~0.8) */
const SPLIT_KEY = "gp:fm-split";
const clampSplit = (v: number) => Math.min(0.8, Math.max(0.2, v));

function readSplit(): number {
  try {
    const v = Number(localStorage.getItem(SPLIT_KEY));
    return v >= 0.2 && v <= 0.8 ? v : 0.5;
  } catch {
    return 0.5; // 저장소를 못 읽으면 반반
  }
}

/**
 * 마지막 폴더 기억 키 — ssh 는 호스트마다. 원격 데스크톱은 세션 번호가 매번 달라 내가 붙인 호스트 이름(`label`)으로 가른다.
 * ponytail: 이름이 같은 호스트 둘은 한 칸을 나눠 쓴다(없는 폴더면 홈으로 떨어진다) — 거슬리면 호스트 고유 id 를 FmRemoteInfo 에 실어라.
 */
function lastFolderKey(remote: FileManagerRemote | "local", label: string): string {
  if (remote === "local") return "gp:fm-last:local";
  return remote.kind === "ssh" ? `gp:fm-last:ssh:${remote.hostId}` : `gp:fm-last:rd:${label}`;
}

/**
 * 양쪽 창 파일 매니저(DOCS/file-manager-design.md §3) — 왼쪽 이 PC · 가운데 원격 · 오른쪽 전송 목록.
 * 원격 종류(ssh·원격 데스크톱)를 가리지 않고 같은 코드로 돈다 — 갈리는 것은 Rust 쪽 입출력뿐이다.
 */
export default function FileManagerWindow({ remote }: { remote: FileManagerRemote }) {
  const msg = useMessages();
  const t = msg.fileManager;
  const { data: settings } = useSettings();
  useEffect(() => {
    if (settings?.theme) document.documentElement.dataset.theme = settings.theme;
  }, [settings?.theme]);

  const [status, setStatus] = useState<RemoteStatus>({ kind: "connecting" });
  const [attempt, setAttempt] = useState(0);
  const [prompt, setPrompt] = useState<FmPromptRequest | null>(null);
  const [localHome, setLocalHome] = useState<string | null>(null);
  const [localHomeError, setLocalHomeError] = useState<string | null>(null);
  const localPath = useRef("");
  const remotePath = useRef("");
  const refreshLocal = useFileTransfers((s) => s.refreshLocal);
  const refreshRemote = useFileTransfers((s) => s.refreshRemote);
  const [split, setSplit] = useState(readSplit);
  const splitBox = useRef<HTMLDivElement | null>(null);
  useEffect(() => {
    try {
      localStorage.setItem(SPLIT_KEY, String(split));
    } catch {
      /* 용량 초과·차단 — 기억만 못 할 뿐 폭 조절은 그대로 동작한다 */
    }
  }, [split]);

  useEffect(() => {
    useFileTransfers.getState().setRemote(remote);
  }, [remote]);

  useEffect(() => {
    ipc
      .fmLocalHome()
      .then(setLocalHome)
      .catch((e) => setLocalHomeError(errorMessage(e)));
  }, []);

  // 접속 — 재시도(attempt)마다 새로. 늦게 도착한 옛 결과가 새 상태를 덮지 않게 stale 로 막는다(StrictMode 이중 마운트 포함).
  useEffect(() => {
    let stale = false;
    setStatus({ kind: "connecting" });
    setPrompt(null);
    ipc
      .fmRemoteOpen(remote, (p) => {
        if (!stale) setPrompt(p);
      })
      .then((info) => {
        if (!stale) setStatus({ kind: "ready", info });
      })
      .catch((e) => {
        if (!stale) setStatus({ kind: "failed", reason: errorMessage(e) });
      })
      .finally(() => {
        if (!stale) setPrompt(null);
      });
    return () => {
      stale = true;
      ipc.fmRemoteClose(remote).catch((e) => console.warn("[file-manager] 원격 닫기 실패:", e));
    };
  }, [remote, attempt]);

  // 진행 중·대기 중인 전송이 있는 채로 창을 닫으려 하면 한 번 묻는다(설계 F10) — destroy() 는 CloseRequested 를 다시 발화시키지 않는다.
  // 재접속을 기다리는 전송도 센다 — 창을 닫으면 자동 이어 가기가 말없이 사라진다.
  useEffect(() => {
    const win = getCurrentWebviewWindow();
    let off: (() => void) | undefined;
    let gone = false;
    void win
      .onCloseRequested((e) => {
        if (!useFileTransfers.getState().jobs.some((j) => j.status !== "ended" || j.awaitingReconnect)) return;
        e.preventDefault();
        const w = t.window;
        useUi.getState().askConfirm({
          title: w.closeBusyTitle,
          message: w.closeBusyMessage,
          confirmLabel: w.closeBusyConfirm,
          danger: true,
          onConfirm: () => void win.destroy(),
        });
      })
      .then((f) => {
        if (gone) f();
        else off = f;
      })
      .catch((e) => console.warn("[file-manager] 창 닫기 가로채기를 걸지 못했습니다:", e));
    return () => {
      gone = true;
      off?.();
    };
  }, [t]);

  const localSource = useMemo<FmPaneSource>(
    () => ({
      list: ipc.fmLocalList,
      mkdir: ipc.fmLocalMkdir,
      rename: ipc.fmLocalRename,
      remove: ipc.fmLocalTrash,
      roots: ipc.fmLocalRoots,
      dirSizes: (dir, names, onSize) => ipc.fmDirSizes(null, dir, names, onSize),
      unzip: ipc.fmLocalUnzip,
    }),
    [],
  );
  const remoteSource = useMemo<FmPaneSource>(
    () => ({
      list: (path) => ipc.fmRemoteList(remote, path),
      mkdir: (path) => ipc.fmRemoteMkdir(remote, path),
      rename: (path, newName) => ipc.fmRemoteRename(remote, path, newName),
      remove: (paths) => ipc.fmRemoteDelete(remote, paths),
      roots: () => ipc.fmRemoteRoots(remote),
      dirSizes: (dir, names, onSize) => ipc.fmDirSizes(remote, dir, names, onSize),
      zip:
        remote.kind === "remoteDesktop"
          ? (dir, names, zipName) => useFileTransfers.getState().enqueueZip(dir, names, zipName)
          : undefined,
    }),
    [remote],
  );

  const onLocalPath = useCallback((p: string) => {
    localPath.current = p;
  }, []);
  const onRemotePath = useCallback((p: string) => {
    remotePath.current = p;
  }, []);
  const send = (items: FmTransferItem[]) => {
    if (remotePath.current) useFileTransfers.getState().enqueue("upload", items, remotePath.current);
  };
  const receive = (items: FmTransferItem[]) => {
    if (localPath.current) useFileTransfers.getState().enqueue("download", items, localPath.current);
  };

  const ready = status.kind === "ready";
  const title = ready ? status.info.label : t.badge;

  return (
    <div className="relative flex h-screen flex-col bg-base">
      <FloatTitleBar title={title} badge={t.badge} />
      <div className="flex min-h-0 flex-1">
        <div ref={splitBox} className="flex min-w-0 flex-1">
          <div className="flex min-w-0 shrink-0" style={{ width: `${split * 100}%` }}>
            {localHome !== null ? (
              <FileManagerPane
                side="local"
                name={t.localName}
                icon={<HardDrive size={14} />}
                pathStyle={isWindows ? "windows" : "unix"}
                home={localHome}
                source={localSource}
                deletePermanent={false}
                storageKey={lastFolderKey("local", "")}
                refreshTick={refreshLocal}
                canTransfer={ready}
                onTransfer={send}
                onPathChange={onLocalPath}
              />
            ) : (
              <div className="flex min-w-0 flex-1 items-center justify-center px-4 text-center text-[12px] text-fg-dim">
                {localHomeError ?? msg.fileManager.pane.loading}
              </div>
            )}
          </div>
          <div
            role="separator"
            aria-orientation="vertical"
            aria-label={t.window.splitResize}
            title={t.window.splitResize}
            data-gpv="fm-split"
            onPointerDown={(e) => {
              if (e.button !== 0) return;
              e.preventDefault();
              e.currentTarget.setPointerCapture(e.pointerId);
            }}
            onPointerMove={(e) => {
              const box = splitBox.current;
              if (!box || !e.currentTarget.hasPointerCapture(e.pointerId)) return;
              const r = box.getBoundingClientRect();
              if (r.width > 0) setSplit(clampSplit((e.clientX - r.left) / r.width));
            }}
            onDoubleClick={() => setSplit(0.5)}
            className="w-[3px] shrink-0 cursor-col-resize bg-edge transition-colors hover:bg-accent/60"
          />
          <div className="flex min-w-0 flex-1">
            {status.kind === "ready" ? (
              <FileManagerPane
                key={attempt}
                side="remote"
                name={status.info.label}
                icon={<Server size={14} />}
                pathStyle={status.info.pathStyle}
                home={status.info.home}
                source={remoteSource}
                deletePermanent={status.info.deleteIsPermanent}
                storageKey={lastFolderKey(remote, status.info.label)}
                refreshTick={refreshRemote}
                canTransfer
                onTransfer={receive}
                onPathChange={onRemotePath}
              />
            ) : (
              <div className="flex min-w-0 flex-1 flex-col items-center justify-center gap-3 px-4 text-center text-[12px] text-fg-dim">
                {status.kind === "connecting" ? (
                  <span>{t.window.connecting}</span>
                ) : (
                  <>
                    <span role="alert" className="break-all text-danger">
                      {t.window.connectFailed(status.reason)}
                    </span>
                    <button
                      onClick={() => setAttempt((n) => n + 1)}
                      className="rounded border border-edge px-3 py-1.5 text-[13px] text-fg-muted hover:bg-raised hover:text-fg"
                    >
                      {t.window.reconnect}
                    </button>
                  </>
                )}
              </div>
            )}
          </div>
        </div>
        <div className="w-[280px] shrink-0">
          <FileTransferList />
        </div>
      </div>
      {prompt && <FileManagerPromptDialog request={prompt} onAnswer={(a) => answerPrompt(prompt.promptId, a, setPrompt)} />}
      <FileConflictDialog />
      <ConfirmHost />
      <PromptHost />
      <Toasts />
    </div>
  );
}

function answerPrompt(promptId: string, answer: string | null, setPrompt: (p: FmPromptRequest | null) => void): void {
  setPrompt(null);
  ipc.fmPromptAnswer(promptId, answer).catch((e) => console.warn(`[file-manager] 접속 질문 답 전달 실패 — ${promptId}:`, e));
}
