import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Loader2, Monitor, RefreshCw, Settings2 } from "lucide-react";
import { useState } from "react";

import { useMessages } from "../../i18n/ui-language";
import { errorMessage, ipc, type HyperVAction, type HyperVVm, type HyperVVmState } from "../../lib/ipc";
import { isWindows } from "../../lib/platform";
import { useUi } from "../../stores/ui";
import { ToolPopoverButton } from "./ToolPopoverButton";

const HYPERV_VMS_KEY = ["hyperv-vms"] as const;

/** Windows 이고 Hyper-V 가 켜져 있을 때만 true — 기능 모음이 [Hyper-V] 칸을 보일지 가른다. */
export function useHyperVAvailable(): boolean {
  const { data } = useQuery({
    queryKey: ["hyperv-available"],
    queryFn: ipc.hypervAvailable,
    enabled: isWindows,
    staleTime: Infinity,
  });
  return data === true;
}

/** 상태마다 누를 수 있는 전원 조작. [화면]은 상태와 무관하게 늘 있다(꺼진 VM 은 vmconnect 가 시작을 묻는다). */
export function hypervActionsFor(state: HyperVVmState): HyperVAction[] {
  switch (state) {
    case "Off":
    case "Saved":
      return ["start"];
    case "Running":
      return ["shutdown", "save", "pause", "turnOff"];
    case "Paused":
      return ["resume", "save", "turnOff"];
    case "Starting":
    case "Stopping":
    case "Saving":
    case "Pausing":
    case "Resuming":
    case "Other":
      return ["turnOff"];
    default: {
      const never: never = state;
      return never;
    }
  }
}

const STATE_DOT: Record<HyperVVmState, string> = {
  Running: "bg-ok",
  Off: "bg-fg-dim",
  Saved: "bg-accent",
  Paused: "bg-warn",
  Starting: "bg-ok animate-pulse",
  Stopping: "bg-warn animate-pulse",
  Saving: "bg-accent animate-pulse",
  Pausing: "bg-warn animate-pulse",
  Resuming: "bg-ok animate-pulse",
  Other: "bg-danger",
};

/** 기능 모음 [Hyper-V] — 이 PC의 VM 목록 · 전원 조작 · vmconnect 로 화면 열기. */
export function HyperVButton({ className }: { className?: string }) {
  const t = useMessages().app.titleBar;
  return (
    <ToolPopoverButton
      icon={Monitor}
      label={t.hypervButton}
      title={t.hypervTitle}
      dataGpv="hyperv-button"
      className={className}
    >
      {() => <HyperVPanel />}
    </ToolPopoverButton>
  );
}

function HyperVPanel() {
  const t = useMessages().app.titleBar;
  const qc = useQueryClient();
  // 열려 있는 동안만 3초마다 — 시작 · 종료 중인 VM 의 상태가 바뀌는 걸 따라간다. 패널은 열릴 때만 마운트된다.
  const { data: vms, error, isFetching, refetch } = useQuery({
    queryKey: HYPERV_VMS_KEY,
    queryFn: ipc.hypervListVms,
    refetchInterval: 3000,
    retry: false,
  });
  /** 조작이 진행 중인 VM id — 그 줄의 버튼을 막고 돌림표를 보인다. */
  const [busy, setBusy] = useState<ReadonlySet<string>>(new Set());
  const pushToast = useUi.getState().pushToast;

  const run = async (vm: HyperVVm, action: HyperVAction) => {
    setBusy((s) => new Set(s).add(vm.id));
    try {
      qc.setQueryData(HYPERV_VMS_KEY, await ipc.hypervVmAction(vm.id, action));
    } catch (e) {
      pushToast("error", `${vm.name}: ${errorMessage(e)}`);
    } finally {
      setBusy((s) => {
        const next = new Set(s);
        next.delete(vm.id);
        return next;
      });
    }
  };

  const onAction = (vm: HyperVVm, action: HyperVAction) => {
    if (action !== "turnOff") return void run(vm, action);
    useUi.getState().askConfirm({
      title: t.hypervTurnOff,
      message: t.hypervTurnOffConfirm(vm.name),
      detail: t.hypervTurnOffDetail,
      danger: true,
      onConfirm: () => void run(vm, action),
    });
  };

  const connect = (vm: HyperVVm) =>
    ipc.hypervConnect(vm.id).catch((e: unknown) => pushToast("error", errorMessage(e)));

  const actionLabel: Record<HyperVAction, string> = {
    start: t.hypervStart,
    shutdown: t.hypervShutdown,
    turnOff: t.hypervTurnOff,
    save: t.hypervSave,
    pause: t.hypervPause,
    resume: t.hypervResume,
  };

  return (
    <>
      <div className="flex items-center gap-1">
        <div className="flex-1 text-[12px] font-semibold">{t.hypervButton}</div>
        <button
          onClick={() => ipc.hypervOpenManager().catch((e: unknown) => pushToast("error", errorMessage(e)))}
          title={t.hypervOpenManager}
          className="flex items-center gap-1 rounded px-1.5 py-0.5 text-[11px] text-fg-muted hover:bg-raised hover:text-fg"
        >
          <Settings2 size={11} /> {t.hypervOpenManager}
        </button>
        <button
          onClick={() => void refetch()}
          title={t.hypervRefresh}
          aria-label={t.hypervRefresh}
          className="rounded p-1 text-fg-muted hover:bg-raised hover:text-fg"
        >
          <RefreshCw size={12} className={isFetching ? "animate-spin" : ""} />
        </button>
      </div>

      {error && <div className="text-[11px] break-words whitespace-pre-wrap text-danger">{errorMessage(error)}</div>}
      {!vms && !error && <div className="py-2 text-[11px] text-fg-dim">{t.hypervLoading}</div>}
      {vms?.length === 0 && <div className="py-2 text-[11px] text-fg-dim">{t.hypervEmpty}</div>}

      {vms?.map((vm) => {
        const isBusy = busy.has(vm.id);
        const up = Math.floor(vm.uptimeSecs / 60);
        return (
          <div key={vm.id} data-gpv="hyperv-vm" className="flex flex-col gap-1.5 rounded border border-edge px-2 py-1.5">
            <div className="flex items-center gap-2">
              <span className={`h-2 w-2 shrink-0 rounded-full ${STATE_DOT[vm.state]}`} />
              <div className="min-w-0 flex-1">
                <div className="truncate font-medium" title={vm.name}>{vm.name}</div>
                <div className="truncate text-[10px] text-fg-dim">
                  {t.hypervState[vm.state]}
                  {vm.state === "Running" &&
                    ` · ${t.hypervStats(vm.cpuUsage, vm.memoryAssignedMb, t.hypervUptime(Math.floor(up / 60), up % 60))}`}
                </div>
              </div>
              <button
                data-gpv="hyperv-connect"
                onClick={() => void connect(vm)}
                title={t.hypervConnectTitle}
                className="flex shrink-0 items-center gap-1 rounded bg-accent px-2 py-1 text-[11px] font-semibold text-on-accent hover:opacity-90"
              >
                <Monitor size={11} /> {t.hypervConnect}
              </button>
            </div>
            <div className="flex flex-wrap items-center gap-1">
              {hypervActionsFor(vm.state).map((a) => (
                <button
                  key={a}
                  data-gpv={`hyperv-${a}`}
                  disabled={isBusy}
                  onClick={() => onAction(vm, a)}
                  className={`rounded border border-edge px-2 py-0.5 text-[11px] hover:bg-raised disabled:opacity-40 ${
                    a === "turnOff" ? "text-danger" : "text-fg-muted hover:text-fg"
                  }`}
                >
                  {actionLabel[a]}
                </button>
              ))}
              {isBusy && <Loader2 size={12} className="animate-spin text-fg-dim" />}
            </div>
          </div>
        );
      })}
    </>
  );
}
