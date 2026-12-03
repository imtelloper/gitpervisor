// 타이틀바 "SSH" 버튼의 팝오버(DOCS/ssh-manager-design.md §4) — 저장한 호스트 목록에서 터미널로 접속한다.
// 접속 자체는 터미널이 뜰 때 Rust 가 한다(term_open) — 여기서는 탭만 연다.
import { useQueryClient } from "@tanstack/react-query";
import { Copy, FolderInput, FolderOpen, Pencil, Plus, Search, Server, TerminalSquare, Trash2, ChevronDown, ChevronRight } from "lucide-react";
import { useEffect, useMemo, useState } from "react";

import { useMessages } from "../../i18n/ui-language";
import { openFileManagerWindow } from "../../lib/floating";
import { errorMessage, ipc, type SshHost } from "../../lib/ipc";
import { SSH_HOSTS_KEY, useProjects, useSshHosts } from "../../queries";
import { useOccludesWebview } from "../../stores/occlusion";
import { useTerminals } from "../../stores/terminals";
import { useUi } from "../../stores/ui";
import { RemoteErrorLine, useRemoteAction } from "../remote/remote-panel-parts";
import { MenuItem } from "../workspace/TerminalPane";
import { SshConfigImportDialog } from "./SshConfigImportDialog";
import { SshHostDialog } from "./SshHostDialog";

const SSH_COLLAPSED_KEY = "gp:ssh-collapsed-groups";
const sshRowBtnCls =
  "shrink-0 rounded p-1 text-fg-dim opacity-0 hover:bg-panel hover:text-fg focus-visible:opacity-100 group-hover/host:opacity-100";

function sshReadCollapsed(): Set<string> {
  try {
    const raw: unknown = JSON.parse(localStorage.getItem(SSH_COLLAPSED_KEY) ?? "[]");
    return new Set(Array.isArray(raw) ? raw.filter((v): v is string => typeof v === "string") : []);
  } catch {
    return new Set(); // 손상된 값은 전부 펼친 상태로 시작한다
  }
}

/** 그룹 없음을 가리키는 키 — 사용자가 같은 이름의 그룹을 만들 수 없게 제어 문자를 쓴다. */
const SSH_NO_GROUP = "\u0000";

const sshTarget = (h: SshHost) => `${h.user ? `${h.user}@` : ""}${h.host}${h.port ? `:${h.port}` : ""}`;

export function SshPanel({
  anchor,
  onClose,
}: {
  /** 버튼 rect 에서 구한 자리 — 우측 모서리 정렬(RemotePanel 과 같다). */
  anchor: { right: number; top: number };
  onClose: () => void;
}) {
  const msg = useMessages();
  const t = msg.ssh.panel;
  const qc = useQueryClient();
  // 네이티브 자식 webview(브라우저 탭)는 DOM 위에 그려진다 — 등록하지 않으면 패널이 그 뒤로 숨는다.
  useOccludesWebview(true);

  const hosts = useSshHosts();
  const { data: projects } = useProjects();
  const selectedProjectId = useUi((s) => s.selectedProjectId);
  const action = useRemoteAction();

  const [query, setQuery] = useState("");
  const [collapsed, setCollapsed] = useState(sshReadCollapsed);
  const [dialog, setDialog] = useState<{ kind: "host"; host: SshHost | null } | { kind: "import" } | null>(null);
  const [menu, setMenu] = useState<{ x: number; y: number; host: SshHost } | null>(null);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      // 삭제 확인·편집 창·우클릭 메뉴가 위에 떠 있으면 그쪽이 먼저 닫힌다.
      const ui = useUi.getState();
      if (ui.prompt || ui.confirm) return;
      // 창 안에 포커스가 없을 때의 Esc 는 여기로 온다(가져올 호스트가 없는 가져오기 창에는 포커스 받을 것이 없다 —
      // 창 자신의 onKeyDown 만으로는 Esc 가 먹지 않았다). 포커스가 창 안이면 그쪽이 전파를 끊어 여기 오지 않는다.
      if (dialog) setDialog(null);
      else if (menu) setMenu(null);
      else onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose, dialog, menu]);

  // 칸은 프로젝트 하나에 묶여야 한다(칩 묶음) — 고른 프로젝트, 없으면 첫 프로젝트.
  const projectId =
    (selectedProjectId && projects?.some((p) => p.id === selectedProjectId) ? selectedProjectId : null) ??
    projects?.[0]?.id ??
    null;
  const noProject = projects !== undefined && projectId === null;

  const connect = (h: SshHost) => {
    if (!projectId) return;
    // 모아보기가 열려 있으면 새 칸이 거기 자동 편입되고, 닫혀 있으면 그 프로젝트의 활성 탭이 되도록 프로젝트를 고른다.
    if (useUi.getState().selectedProjectId !== projectId) useUi.getState().selectProject(projectId);
    useTerminals.getState().openTerminal(projectId, { ssh: { hostId: h.id, label: h.label } });
    onClose();
  };

  // 파일 창은 프로젝트와 무관하다 — 프로젝트 0개 제약은 터미널 접속에만 걸린다.
  const openFiles = (h: SshHost) => {
    openFileManagerWindow({ kind: "ssh", hostId: h.id }, h.label);
    onClose();
  };

  const reload = () => qc.invalidateQueries({ queryKey: SSH_HOSTS_KEY });
  const duplicate = (h: SshHost) =>
    void action.run(async () => {
      await ipc.sshHostSave({ ...h, id: "", label: `${h.label}${t.duplicateSuffix}`, lastConnectedAtMs: null });
      await reload();
    });
  const remove = (h: SshHost) =>
    useUi.getState().askConfirm({
      title: t.deleteTitle,
      message: t.deleteMessage(h.label),
      confirmLabel: t.deleteConfirm,
      danger: true,
      onConfirm: () =>
        void action.run(async () => {
          await ipc.sshHostDelete(h.id);
          await reload();
        }),
    });

  const groups = useMemo(() => {
    const q = query.trim().toLowerCase();
    const matches = (h: SshHost) =>
      q === "" || [h.label, h.host, h.group ?? ""].some((s) => s.toLowerCase().includes(q));
    const byGroup = new Map<string, SshHost[]>();
    for (const h of hosts.data ?? []) {
      if (!matches(h)) continue;
      const key = h.group?.trim() || SSH_NO_GROUP;
      byGroup.set(key, [...(byGroup.get(key) ?? []), h]);
    }
    // 그룹 없음은 맨 아래 한 묶음.
    return [...byGroup.entries()].sort(([a], [b]) =>
      a === SSH_NO_GROUP ? 1 : b === SSH_NO_GROUP ? -1 : a.localeCompare(b),
    );
  }, [hosts.data, query]);
  const existingGroups = useMemo(
    () => [...new Set((hosts.data ?? []).map((h) => h.group?.trim()).filter((g): g is string => !!g))].sort(),
    [hosts.data],
  );

  const toggleGroup = (key: string) =>
    setCollapsed((prev) => {
      const next = new Set(prev);
      if (!next.delete(key)) next.add(key);
      try {
        localStorage.setItem(SSH_COLLAPSED_KEY, JSON.stringify([...next]));
      } catch (e) {
        console.warn("[ssh] 그룹 접힘 상태 저장 실패 — 이번 실행 동안만 유지된다:", e);
      }
      return next;
    });

  const searching = query.trim() !== "";
  const total = hosts.data?.length ?? 0;

  return (
    <>
      <div className="fixed inset-0 z-40" onClick={onClose} />
      <div
        data-gpv="ssh-panel"
        // cursor-auto·select-text: 타이틀바(<header> select-none cursor-default) 안에 DOM 으로 들어가 상속을 받는다.
        className="fixed z-50 flex w-[360px] cursor-auto flex-col gap-2 overflow-y-auto rounded-lg border border-edge bg-panel p-3 text-[12px] font-normal text-fg shadow-xl select-text"
        style={{
          right: anchor.right,
          top: anchor.top,
          maxWidth: `calc(100vw - ${anchor.right}px - 12px)`,
          maxHeight: `calc(100vh - ${anchor.top}px - 12px)`,
        }}
      >
        <div className="text-[11px] font-semibold tracking-widest text-fg-dim">{t.title}</div>

        {noProject && (
          <div data-gpv="ssh-no-project" className="rounded border border-warn/40 bg-warn/10 px-2 py-1.5 text-[11px] text-warn">
            {t.noProject}
          </div>
        )}

        <div className="relative">
          <Search size={12} className="pointer-events-none absolute left-2 top-1/2 -translate-y-1/2 text-fg-dim" />
          <input
            data-gpv="ssh-search"
            aria-label={t.searchLabel}
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder={t.searchPlaceholder}
            spellCheck={false}
            className="w-full rounded border border-edge bg-base py-1 pl-7 pr-2 outline-none focus:border-accent"
          />
        </div>

        {hosts.isError && <RemoteErrorLine text={t.loadFailed(errorMessage(hosts.error))} onRetry={() => void hosts.refetch()} />}
        {action.error && <RemoteErrorLine text={t.actionFailed(action.error)} />}

        <div className="flex flex-col gap-1">
          {hosts.isSuccess && total === 0 && <div className="px-1 py-2 text-fg-dim">{t.empty}</div>}
          {hosts.isSuccess && total > 0 && groups.length === 0 && <div className="px-1 py-2 text-fg-dim">{t.noMatch}</div>}
          {groups.map(([key, list]) => {
            const name = key === SSH_NO_GROUP ? t.noGroup : key;
            // 검색 중에는 접힌 그룹 안의 결과도 보여야 한다.
            const open = searching || !collapsed.has(key);
            return (
              <div key={key}>
                <button
                  onClick={() => toggleGroup(key)}
                  aria-expanded={open}
                  aria-label={t.groupToggle(name)}
                  className="flex w-full items-center gap-1 rounded px-1 py-0.5 text-left text-[11px] font-medium text-fg-muted hover:bg-raised"
                >
                  {open ? <ChevronDown size={12} /> : <ChevronRight size={12} />}
                  <span className="min-w-0 flex-1 truncate">{name}</span>
                  <span className="text-fg-dim">{list.length}</span>
                </button>
                {open &&
                  list.map((h) => (
                    <div
                      key={h.id}
                      data-gpv="ssh-host-row"
                      role="button"
                      tabIndex={0}
                      aria-disabled={noProject}
                      title={noProject ? t.connectBlocked : t.connectTitle(h.label)}
                      onClick={() => connect(h)}
                      onKeyDown={(e) => {
                        if (e.target === e.currentTarget && (e.key === "Enter" || e.key === " ")) {
                          e.preventDefault();
                          connect(h);
                        }
                      }}
                      onContextMenu={(e) => {
                        e.preventDefault();
                        setMenu({ x: e.clientX, y: e.clientY, host: h });
                      }}
                      className={`group/host flex items-center gap-2 rounded py-1 pl-5 pr-1 hover:bg-raised ${
                        noProject ? "cursor-not-allowed opacity-50" : "cursor-pointer"
                      }`}
                    >
                      <Server size={13} className="shrink-0 text-fg-dim" />
                      <span className="min-w-0 flex-1">
                        <span className="block truncate font-medium">{h.label}</span>
                        <span className="block truncate font-mono text-[11px] text-fg-dim">{sshTarget(h)}</span>
                      </span>
                      <button
                        title={noProject ? t.connectBlocked : t.connect}
                        aria-label={t.connect}
                        disabled={noProject}
                        onClick={(e) => {
                          e.stopPropagation();
                          connect(h);
                        }}
                        className={sshRowBtnCls}
                      >
                        <TerminalSquare size={13} />
                      </button>
                      <button
                        title={t.filesTitle(h.label)}
                        aria-label={t.files}
                        onClick={(e) => {
                          e.stopPropagation();
                          openFiles(h);
                        }}
                        className={sshRowBtnCls}
                      >
                        <FolderOpen size={13} />
                      </button>
                      <button
                        title={t.edit}
                        aria-label={t.edit}
                        onClick={(e) => {
                          e.stopPropagation();
                          setDialog({ kind: "host", host: h });
                        }}
                        className={sshRowBtnCls}
                      >
                        <Pencil size={13} />
                      </button>
                    </div>
                  ))}
              </div>
            );
          })}
        </div>

        <div className="flex gap-1.5 border-t border-edge pt-2">
          <button
            data-gpv="ssh-add-host"
            onClick={() => setDialog({ kind: "host", host: null })}
            className="flex items-center gap-1 rounded border border-edge px-2 py-1 text-[11px] text-fg-muted hover:bg-raised hover:text-fg"
          >
            <Plus size={12} /> {t.addHost}
          </button>
          <button
            data-gpv="ssh-import-config"
            onClick={() => setDialog({ kind: "import" })}
            className="flex items-center gap-1 rounded border border-edge px-2 py-1 text-[11px] text-fg-muted hover:bg-raised hover:text-fg"
          >
            <FolderInput size={12} /> {t.importConfig}
          </button>
        </div>
      </div>

      {menu && (
        <>
          <div
            className="fixed inset-0 z-[53]"
            onClick={() => setMenu(null)}
            onContextMenu={(e) => {
              e.preventDefault();
              setMenu(null);
            }}
          />
          <div
            data-gpv="ssh-host-menu"
            style={{
              left: Math.min(menu.x, window.innerWidth - 200),
              top: Math.min(menu.y, window.innerHeight - 170),
            }}
            className="fixed z-[54] min-w-[180px] cursor-auto rounded border border-edge bg-panel py-1 text-[12px] font-normal shadow-lg"
          >
            {!noProject && (
              <MenuItem
                icon={<TerminalSquare size={13} />}
                label={t.connect}
                onClick={() => {
                  setMenu(null);
                  connect(menu.host);
                }}
              />
            )}
            <MenuItem
              icon={<FolderOpen size={13} />}
              label={t.files}
              onClick={() => {
                setMenu(null);
                openFiles(menu.host);
              }}
            />
            <MenuItem
              icon={<Pencil size={13} />}
              label={t.edit}
              onClick={() => {
                setMenu(null);
                setDialog({ kind: "host", host: menu.host });
              }}
            />
            <MenuItem
              icon={<Copy size={13} />}
              label={t.duplicate}
              onClick={() => {
                setMenu(null);
                duplicate(menu.host);
              }}
            />
            <MenuItem
              icon={<Trash2 size={13} />}
              label={t.delete}
              danger
              onClick={() => {
                setMenu(null);
                remove(menu.host);
              }}
            />
          </div>
        </>
      )}

      {dialog?.kind === "host" && (
        <SshHostDialog host={dialog.host} groups={existingGroups} onClose={() => setDialog(null)} />
      )}
      {dialog?.kind === "import" && <SshConfigImportDialog saved={hosts.data ?? []} onClose={() => setDialog(null)} />}
    </>
  );
}
