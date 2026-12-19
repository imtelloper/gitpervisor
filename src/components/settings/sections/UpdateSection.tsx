// 업데이트 (자동 업데이트) — 폼이 아닌 즉시 액션 섹션. 시작 시 자동 확인은 localStorage 토글이라
// 백엔드 Settings 스키마를 건드리지 않는다. 실제 확인·다운로드·설치는 useUpdater(Tauri updater).
import { useQueryClient } from "@tanstack/react-query";
import { getVersion } from "@tauri-apps/api/app";
import { ArrowUpCircle, CheckCircle2, Download, FileText, RefreshCw } from "lucide-react";
import { useEffect, useState } from "react";

import { fmtDateTime } from "../../../i18n/format-locale";
import { useMessages } from "../../../i18n/ui-language";
import { relativeTime } from "../../../lib/format";
import { errorMessage, ipc, type RemoteHostStatus, type RemoteViewerHostBehind } from "../../../lib/ipc";
import { isWindows } from "../../../lib/platform";
import { REMOTE_QUERY_KEYS } from "../../../stores/remote";
import { useUi } from "../../../stores/ui";
import { useUpdater } from "../../../stores/updater";
import { Hl } from "./shared";

const subHeading = "border-t border-edge pt-3 text-[11px] font-semibold tracking-widest text-fg-dim";

export function UpdateSection({ hl }: { hl: Set<string> }) {
  const msg = useMessages();
  const s = useUpdater();
  const [appVersion, setAppVersion] = useState<string | null>(null);
  useEffect(() => {
    void getVersion().then(setAppVersion).catch(() => {});
  }, []);
  const current = s.currentVersion ?? appVersion;

  const busy =
    s.status === "checking" ||
    s.status === "downloading" ||
    s.status === "launchingInstaller" ||
    s.status === "installed";

  // 버튼 아래 안내가 맞는 말을 하게 — 조용한 경로가 있는 PC 에서 "권한 창이 뜹니다"라고 하지 않는다.
  useEffect(() => {
    void useUpdater.getState().refreshSilentPath();
  }, []);

  const qc = useQueryClient();
  // Windows 권한 창 경로(조용한 경로가 없을 때 — 스토어가 고른다)는 관리자 권한(UAC) 창이 뜬다. 이 PC 에 원격 세션이
  // 붙어 있으면 그 창을 원격으로 누를 수 없으니 먼저 묻는다(설계 K9). 붙어 있지 않으면 묻지 않는다 — 그 PC 앞의 사람에게는
  // 버튼 아래 uacNote 로 충분하다.
  // 세션은 react-query 캐시에서만 읽는다: remote_host_status 를 새로 부르면 수신이 꺼진 PC 에서도 호스트 net 을
  // 띄운다(ensure_host_net_child). 캐시는 제목 줄 원격 버튼이 채우고 remote://host-session 이벤트가 갱신한다.
  // 캐시가 없거나 조회가 실패한 상태면 묻지 않고 진행한다 — 상태를 모른다는 이유로 업데이트를 막지 않는다.
  const confirmUacIfRemote = (proceed: () => void) => {
    const hostStatus = qc.getQueryState<RemoteHostStatus>(REMOTE_QUERY_KEYS.hostStatus);
    const session = hostStatus?.status === "error" ? null : (hostStatus?.data?.session ?? null);
    if (!isWindows || session === null) {
      proceed();
      return;
    }
    useUi.getState().askConfirm({
      title: msg.settings.update.remoteUacConfirmTitle,
      message: msg.settings.update.remoteUacConfirmMessage,
      confirmLabel: msg.settings.update.remoteUacConfirmLabel,
      onConfirm: proceed,
    });
  };
  // 이 PC 를 먼저 올리면 원격으로만 닿는 옛 판 원격 PC 에 다시 못 들어갈 수 있다 — 저장된 원격 PC 중 마지막 접속 때 판이 이 PC 보다 낮았거나
  // 판을 모르는 것이 있으면 먼저 묻는다(DOCS/remote-desktop-design.md §8.4). 조회가 실패하면 묻지 않고 진행한다 — 판을 모른다는 이유로 업데이트를
  // 막지 않는다(위 K9 와 같은 원칙).
  const confirmRemoteHostsBehind = async (proceed: () => void) => {
    let behind: RemoteViewerHostBehind[];
    try {
      behind = await ipc.remoteViewerHostsBehind();
    } catch (e) {
      console.warn("remote_viewer_hosts_behind failed — updating without the remote PC check:", e);
      proceed();
      return;
    }
    if (behind.length === 0) {
      proceed();
      return;
    }
    const t = msg.settings.update;
    const shown = 5;
    const lines = behind.slice(0, shown).map((host) =>
      t.hostsBehindItem(
        host.name,
        // 앱 판을 알리지 않는 원격 PC 는 v0.29.0 이하다(minor 0). 접속 기록이 없거나 그 전 기록이면 판을 모른다
        host.peerApp ? `v${host.peerApp}` : host.peerMinor === 0 ? t.hostsBehindVersionOld : t.hostsBehindVersionUnknown,
        host.lastConnectedAtMs === null ? null : fmtDateTime(new Date(host.lastConnectedAtMs)),
      ),
    );
    if (behind.length > shown) lines.push(t.hostsBehindMore(behind.length - shown));
    useUi.getState().askConfirm({
      title: t.hostsBehindTitle,
      message: t.hostsBehindMessage,
      detail: lines.join("\n"),
      confirmLabel: t.hostsBehindLabel,
      onConfirm: proceed,
    });
  };
  const startInstall = () => void confirmRemoteHostsBehind(() => void s.downloadAndInstall(confirmUacIfRemote));

  return (
    <div className="space-y-3">
      <Hl id="appUpdate" hl={hl}>
        <div className="space-y-2">
          <div className={subHeading}>{msg.settings.update.heading}</div>

          {/* 버전 표시 */}
          <div className="flex items-baseline gap-2 text-[12px]">
            <span className="text-fg-muted">{msg.settings.update.currentVersion}</span>
            <span className="font-mono text-fg">v{current ?? "…"}</span>
            {s.status === "available" && s.newVersion && (
              <>
                <ArrowUpCircle size={13} className="text-accent" />
                <span className="font-mono text-accent">v{s.newVersion}</span>
                <span className="rounded bg-accent/20 px-1.5 py-0.5 text-[10px] text-accent">
                  {msg.settings.update.newVersionBadge}
                </span>
              </>
            )}
          </div>

          {/* 상태 줄 */}
          {s.status === "upToDate" && (
            <div className="flex items-center gap-1.5 text-[12px] text-add">
              <CheckCircle2 size={13} />
              {msg.settings.update.upToDate}
            </div>
          )}
          {s.status === "error" && (
            <div className="text-[12px] text-danger">
              {msg.settings.update.checkFailed}
              {s.error ? <span className="block font-mono text-[10px] text-fg-dim">{s.error}</span> : null}
            </div>
          )}

          {/* 새 버전: 릴리스 노트 + 업데이트 버튼 */}
          {s.status === "available" && (
            <>
              {s.notes && (
                <pre className="max-h-40 overflow-auto whitespace-pre-wrap rounded border border-edge bg-base p-2 text-[11px] leading-5 text-fg-muted">
                  {s.notes}
                </pre>
              )}
              <button
                onClick={startInstall}
                className="flex items-center gap-1.5 rounded bg-accent px-3 py-1.5 text-[12px] font-medium text-on-accent hover:bg-accent-hover"
              >
                <Download size={13} />
                {msg.settings.update.installNow}
              </button>
              <div className="text-[10px] leading-4 text-fg-dim">
                {s.silentPathAvailable ? msg.settings.update.silentNote : msg.settings.update.uacNote}
              </div>
            </>
          )}

          {/* 다운로드 진행률 */}
          {s.status === "downloading" && (
            <div className="space-y-1">
              <div className="h-1.5 w-full overflow-hidden rounded-full bg-edge">
                <div
                  className="h-full rounded-full bg-accent transition-[width] duration-200"
                  style={{ width: `${s.progress}%` }}
                />
              </div>
              <div className="text-[11px] text-fg-muted">
                {msg.settings.update.downloadingPercent(s.progress)}
              </div>
            </div>
          )}
          {s.status === "launchingInstaller" && (
            <div className="text-[12px] text-fg-muted">
              {s.silentInstalling ? msg.settings.update.launchingInstallerSilent : msg.settings.update.launchingInstaller}
            </div>
          )}
          {s.status === "installed" && (
            <div className="text-[12px] text-fg-muted">{msg.settings.update.installedRestarting}</div>
          )}
        </div>
      </Hl>

      {/* 자동 확인 토글 + 수동 확인 */}
      <Hl id="autoUpdateCheck" hl={hl}>
        <div className="space-y-2">
          <label className="flex cursor-pointer items-center gap-2 text-[12px] text-fg-muted">
            <input
              type="checkbox"
              checked={s.autoCheck}
              onChange={(e) => s.setAutoCheck(e.target.checked)}
              className="accent-accent"
            />
            {msg.settings.update.autoCheck}
          </label>
          <div className="flex items-center gap-2">
            <button
              onClick={() => void s.check()}
              disabled={busy}
              className="flex items-center gap-1.5 rounded border border-edge px-2.5 py-1 text-[12px] text-fg-muted hover:bg-raised hover:text-fg disabled:opacity-50"
            >
              <RefreshCw size={12} className={s.status === "checking" ? "animate-spin" : ""} />
              {s.status === "checking" ? msg.settings.update.checking : msg.settings.update.checkNow}
            </button>
            {s.lastCheckedAt && (
              <span className="text-[11px] text-fg-dim">
                {msg.settings.update.lastChecked(relativeTime(s.lastCheckedAt))}
              </span>
            )}
          </div>
        </div>
      </Hl>

      {/* 설치본에 실린 THIRD_PARTY_NOTICES.txt — 배포물에 든 오픈소스의 라이선스 전문(scripts/third-party-notices.mjs). */}
      <Hl id="thirdPartyNotices" hl={hl}>
        <div className="space-y-1">
          <button
            data-gpv="settings-third-party-notices"
            onClick={() =>
              void ipc.openThirdPartyNotices().catch((e: unknown) => useUi.getState().pushToast("error", errorMessage(e)))
            }
            className="flex items-center gap-1.5 rounded border border-edge px-2.5 py-1 text-[12px] text-fg-muted hover:bg-raised hover:text-fg"
          >
            <FileText size={12} />
            {msg.settings.update.thirdPartyNotices}
          </button>
          <div className="text-[11px] text-fg-dim">{msg.settings.update.thirdPartyNoticesHint}</div>
        </div>
      </Hl>
    </div>
  );
}
