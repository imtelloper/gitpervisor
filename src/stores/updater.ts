import { getVersion } from "@tauri-apps/api/app";
import { invoke } from "@tauri-apps/api/core";
import { relaunch } from "@tauri-apps/plugin-process";
import { check, type Update } from "@tauri-apps/plugin-updater";
import { create } from "zustand";

import { currentMessages } from "../i18n/ui-language";
import { errorMessage, ipc, isIpcError, type UpdateApplyEvent } from "../lib/ipc";
import { isWindows } from "../lib/platform";
import { useUi } from "./ui";

function downloadPercent(downloaded: number, total: number): number {
  return total > 0 ? Math.min(100, Math.round((downloaded / total) * 100)) : 0;
}

// 자동 업데이트(Tauri updater) 상태. 서명 검증·다운로드·설치는 플러그인이 처리하고, 여기선
// "언제 확인하고 어떤 상태를 보여줄지"만 다룬다. 업데이트 확인은 네이티브 HTTP라 웹뷰 CSP와 무관.
//
//  idle → checking → (upToDate | available | error)
//  available → downloading(percent) → installed → relaunch()                  (macOS · Linux)
//  available → downloading(percent) → launchingInstaller → installed → 앱 종료  (Windows)
//                                      ├ 권한 창 거절 → available
//                                      └ 조용한 경로 실패 → available + "권한 창으로 설치할까요"(설계 K13)
export type UpdaterStatus =
  | "idle"
  | "checking"
  | "upToDate"
  | "available"
  | "downloading"
  /** Windows: 설치 프로그램을 띄우는 중 — 관리자 권한(UAC) 창 대기. */
  | "launchingInstaller"
  | "installed"
  | "error";

const LS_AUTOCHECK = "gp:update-autocheck";

interface UpdaterState {
  status: UpdaterStatus;
  /** 설치할 Update 핸들(메모리 전용, 직렬화 안 함). */
  update: Update | null;
  currentVersion: string | null;
  newVersion: string | null;
  /** 릴리스 노트(마크다운 원문). */
  notes: string | null;
  /** 0–100 다운로드 진행률. */
  progress: number;
  error: string | null;
  lastCheckedAt: number | null;
  /** 이번 세션에 토스트로 알린 버전 — 같은 버전으로 두 번 조르지 않는다(메모리 전용). */
  notifiedVersion: string | null;
  autoCheck: boolean;
  setAutoCheck: (v: boolean) => void;
  /** 업데이트 확인. silent면 실패를 조용히(수동 확인만 에러 노출·있음 시 토스트). */
  check: (opts?: { silent?: boolean }) => Promise<void>;
  /** Windows: 권한 창 없는 경로(예약 작업 — DOCS/windows-silent-update-design.md)가 있는가. null = 아직 묻지 않음. */
  silentPathAvailable: boolean | null;
  /** 진행 중인 Windows 설치가 조용한 경로인가 — 진행 문구가 권한 창 승인을 청하지 않게. */
  silentInstalling: boolean;
  /** 조용한 경로 유무를 다시 묻는다(실패하면 false). */
  refreshSilentPath: () => Promise<boolean>;
  /** 다운로드+설치 후 재실행(Windows 는 설치 프로그램이 앱을 다시 켠다). `confirmElevated` 는 Windows 에서 권한 창
   *  경로로 갈 때만 부른다 — 원격 세션 확인(설계 K9)은 화면이 가진 정보라 호출자가 넘긴다. 조용한 경로에는 권한 창이 없다. */
  downloadAndInstall: (confirmElevated?: (proceed: () => void) => void) => Promise<void>;
}

export const useUpdater = create<UpdaterState>((set, get) => ({
  status: "idle",
  update: null,
  currentVersion: null,
  newVersion: null,
  notes: null,
  progress: 0,
  error: null,
  lastCheckedAt: null,
  notifiedVersion: null,
  autoCheck: localStorage.getItem(LS_AUTOCHECK) !== "off",
  silentPathAvailable: null,
  silentInstalling: false,

  refreshSilentPath: async () => {
    let available = false;
    if (isWindows) {
      try {
        available = await ipc.updateSilentPathAvailable();
      } catch (e) {
        // 모르면 "없음"으로 친다 — 권한 창 경로는 늘 열려 있으니 조회 실패가 업데이트를 막지 않는다.
        console.warn("권한 창 없는 업데이트 경로 조회 실패(권한 창 경로로 진행):", e);
      }
    }
    set({ silentPathAvailable: available });
    return available;
  },

  setAutoCheck: (v) => {
    localStorage.setItem(LS_AUTOCHECK, v ? "on" : "off");
    set({ autoCheck: v });
  },

  check: async ({ silent = false } = {}) => {
    const busyStatus = get().status;
    if (busyStatus === "checking" || busyStatus === "downloading" || busyStatus === "launchingInstaller") return;
    set({ status: "checking", error: null });
    try {
      const current = await getVersion().catch(() => null);
      const update = await check();
      if (update) {
        set({
          status: "available",
          update,
          currentVersion: current ?? update.currentVersion,
          newVersion: update.version,
          notes: update.body ?? null,
          lastCheckedAt: Date.now(),
        });
        // 시작 시·주기 확인 어느 쪽이든 새 버전은 한 번 알린다. 토스트는 자동으로 사라지지
        // 않는다(durationMs: null) — 앱을 종일 켜 두는 사용법이라 6초 뒤 사라지면 못 본다.
        // 같은 버전은 세션당 1회만: 12시간 주기 확인이 돌 때마다 다시 조르지 않게.
        if (get().notifiedVersion !== update.version) {
          set({ notifiedVersion: update.version });
          useUi.getState().pushToast(
            "info",
            currentMessages().stores.updater.newVersionAvailable(update.version),
            {
              label: currentMessages().stores.updater.openUpdate,
              run: () => useUi.getState().openSettings("update"),
            },
            { durationMs: null },
          );
        }
      } else {
        set({
          status: "upToDate",
          update: null,
          currentVersion: current,
          newVersion: null,
          notes: null,
          lastCheckedAt: Date.now(),
        });
      }
    } catch (e) {
      // 오프라인·매니페스트 없음(첫 서명 릴리스 전) 등 — 조용한 확인은 무시, 수동만 노출.
      set({
        status: silent ? "idle" : "error",
        error: e instanceof Error ? e.message : String(e),
        lastCheckedAt: Date.now(),
      });
    }
  },

  downloadAndInstall: async (confirmElevated = (proceed) => proceed()) => {
    const { update, status } = get();
    // 버튼은 누른 뒤 원격 PC 판 조회(IPC)를 기다렸다 여기 온다 — 그 사이 여러 번 누르면 같은 조회 결과로 여러 번 불린다.
    if (!update || status !== "available") return;
    set({ status: "downloading", progress: 0, error: null });
    // 설치는 앱을 끝낸다 — 오피스 도구 창의 저장 안 한 문서가 말없이 사라진다. 조회가 실패하면 업데이트를 막지는 않는다(문서 창이 없는 것이 보통이다).
    const unsaved = await ipc.officeAppUnsaved().catch((e: unknown) => {
      console.error("office_app_unsaved", e);
      return [];
    });
    if (unsaved.length > 0) {
      set({ status: "available" });
      useUi.getState().pushToast("error", currentMessages().officeApp.updateBlocked(unsaved.join(", ")));
      return;
    }
    // Windows 는 플러그인의 install() 을 쓰지 않는다. 그 install 은 설치 프로그램을 띄우고 UAC 승인 여부와 무관하게
    // `std::process::exit(0)` 한다(tauri-plugin-updater 2.10.1 updater.rs). 예전에는 그 앞에서 prepare_relaunch 로 원격
    // 수신까지 내렸다 — 2026-12-07 원격으로 쓰던 PC 에서 UAC 를 누를 사람이 없어 설치는 시작도 안 되고 앱·원격 수신만
    // 꺼진 채 남았다(DOCS/windows-silent-update-design.md §1). Rust 가 직접 띄우고, 설치 프로그램이 떠진 뒤에만 앱을 내린다.
    if (isWindows) {
      // 조회하는 동안에도 downloading 이다 — 버튼이 사라져 두 번 눌러 설치가 겹치지 않게.
      if (await get().refreshSilentPath()) {
        await runWindowsInstall(true);
        return;
      }
      // 확인 창은 모달이라 그동안 버튼을 다시 누를 수 없다. 취소하면 그대로 available 로 남는다.
      set({ status: "available" });
      confirmElevated(() => void runWindowsInstall(false));
      return;
    }
    try {
      let total = 0;
      let downloaded = 0;
      // 다운로드와 설치를 **갈라서** 부른다 — 정리(prepare_relaunch)를 install 과 relaunch 사이에 끼워야 한다.
      // (옛 사고: downloadAndInstall 로 묶었을 때 Windows 에서 install 이 프로세스를 즉사시켜 정리가 영원히 안 돌았고,
      // `session::mark_clean()` 이 안 찍혀 **업데이트가 성공할 때마다** 다음 실행에 "지난 실행이 비정상 종료되었습니다"
      // 배너가 100% 거짓으로 떴다 — 진짜 크래시 경보를 늑대소년으로 만든 버그. Windows 는 이제 위의 Rust 경로가 맡는다.)
      await update.download((ev) => {
        if (ev.event === "Started") {
          total = ev.data.contentLength ?? 0;
        } else if (ev.event === "Progress") {
          downloaded += ev.data.chunkLength;
          set({ progress: downloadPercent(downloaded, total) });
        } else if (ev.event === "Finished") {
          set({ progress: 100 });
        }
      });
      // 설치 **먼저**. macOS · Linux 의 install 은 돌아온다. Linux deb 는 이 안에서 암호 창(pkexec)이 뜬다 — 예전처럼
      // 정리(원격 수신 포함)를 앞에 두면 원격으로 쓰던 PC 에서 그 창을 띄운 채 접속이 끊겼다(Windows 와 같은 사고, 설계서 U0).
      // 거절하면 install 이 throw 하고, 아직 아무것도 내리지 않았으니 앱·자식은 그대로다.
      await update.install();
      set({ status: "installed" });
      // 재실행 **전에** 자식(PTY 셸·LSP 서버·브라우저 webview·보조 창·원격 수신)을 정리한다.
      // relaunch()는 request_restart → 이벤트 루프 종료 → exec 순서라, 앱 쪽 RunEvent::Exit
      // 훅만 믿으면 이미 루프가 내려가는 중이라 창 close 메시지가 펌프되지 않는다. 여기서
      // await 하면 정리가 끝난 것을 확인한 뒤 새 프로세스가 떠, 구·신 버전의 자식 프로세스가
      // 겹쳐 사는 구간이 없어진다(2026-08-01 프로세스 누적 사건의 경로 중 하나).
      // shutdown_children이 마지막에 session::mark_clean()까지 찍으므로 "정상 종료" 표식이 남는다(거짓 크래시 배너 방지).
      // 실패해도 재실행은 막지 않는다 — Rust의 RunEvent::Exit 경로가 백스톱이고, 정리 실패로
      // 재실행이 중단되면 사용자는 "설치됐는데 안 바뀐다" 상태에 갇힌다.
      await invoke("prepare_relaunch").catch((e) => {
        console.warn("재실행 전 정리 실패(무시하고 진행):", e);
      });
      await relaunch();
    } catch (e) {
      set({
        status: "error",
        error: e instanceof Error ? e.message : String(e),
      });
    }
  },
}));

/** Windows 두 경로 — 조용한 경로(예약 작업의 도우미) · 권한 창 경로(U1). 진행 이벤트는 같고 부르는 커맨드만 다르다. */
async function runWindowsInstall(silent: boolean): Promise<void> {
  const set = useUpdater.setState;
  set({ status: "downloading", progress: 0, error: null, silentInstalling: silent });
  let total = 0;
  const onEvent = (ev: UpdateApplyEvent) => {
    switch (ev.type) {
      case "downloadStarted":
        total = ev.total ?? 0;
        break;
      case "progress":
        set({ progress: downloadPercent(ev.downloaded, total) });
        break;
      case "launchingInstaller":
        set({ status: "launchingInstaller", progress: 100 });
        break;
      case "installerStarted":
        set({ status: "installed" });
        break;
      default: {
        const unreachable: never = ev;
        void unreachable;
      }
    }
  };
  try {
    await (silent ? ipc.updateDownloadAndApplySilently(onEvent) : ipc.updateDownloadAndLaunchInstaller(onEvent));
    // 설치 프로그램이 떠졌으면 Rust 가 프로세스를 끝내 여기로 돌아오지 않는다.
  } catch (e) {
    if (isIpcError(e) && e.code === "CANCELLED") {
      // 권한 창 거절 — 오류가 아니다. 앱·원격 수신은 그대로이고 다시 누를 수 있게 둔다.
      set({ status: "available", progress: 0 });
      useUi.getState().pushToast("info", currentMessages().stores.updater.installCancelled);
      return;
    }
    if (silent && isIpcError(e) && e.code === "PERMISSION_DENIED") {
      // 조용한 경로 실패(작업 실행 실패 · 도우미 거절 · 무응답) — 앱은 아무것도 내리지 않았다. 자동으로 권한 창 경로로 넘어가지
      // 않는다: 원격에서는 그 창을 누를 수 없다(설계 K13). 이 확인이 원격 세션 확인(K9)을 겸하므로 그것을 또 띄우지 않는다.
      set({ status: "available", progress: 0 });
      const t = currentMessages().stores.updater;
      useUi.getState().askConfirm({
        title: t.silentInstallFailedTitle,
        message: t.silentInstallFailedMessage(e.message),
        confirmLabel: t.silentInstallFailedConfirmLabel,
        onConfirm: () => void runWindowsInstall(false),
      });
      return;
    }
    set({ status: "error", error: errorMessage(e) });
  }
}
