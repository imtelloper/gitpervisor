import { ExternalLink, Link2, Pencil, Plus, Trash2 } from "lucide-react";
import { useState } from "react";

import { useMessages } from "../../i18n/ui-language";
import { errorMessage, ipc, type UrlGroup } from "../../lib/ipc";
import { useSettings, useUpdateSettings } from "../../queries";
import { useUi } from "../../stores/ui";
import { ToolPopoverButton } from "./ToolPopoverButton";

/** 한 줄에 주소 하나 — 빈 줄은 버리고, http(s) 가 아닌 첫 줄을 돌려준다(Rust 가 열 때 다시 검사한다). */
function splitUrlLines(text: string): { urls: string[]; invalid: string | null } {
  const urls = text.split(/\r?\n/).map((l) => l.trim()).filter(Boolean);
  const invalid =
    urls.find((u) => {
      try {
        return !["http:", "https:"].includes(new URL(u).protocol);
      } catch {
        return true; // 주소로 읽히지 않는다 = 잘못된 줄
      }
    }) ?? null;
  return { urls, invalid };
}

/** 기능 모음 [URL 묶음] — 묶음마다 [열기]를 누르면 크롬 새 창 하나에 탭으로 한꺼번에 연다. */
export function UrlGroupsButton({ className }: { className?: string }) {
  const msg = useMessages();
  const t = msg.app.titleBar;
  return (
    <ToolPopoverButton
      icon={Link2}
      label={t.urlGroupsButton}
      title={t.urlGroupsTitle}
      dataGpv="url-groups-button"
      className={className}
    >
      {() => <UrlGroupsPanel />}
    </ToolPopoverButton>
  );
}

function UrlGroupsPanel() {
  const msg = useMessages();
  const t = msg.app.titleBar;
  const { data: settings } = useSettings();
  const update = useUpdateSettings();
  const groups = settings?.urlGroups ?? [];
  /** 고치는 중인 묶음 id — "new" 는 새 묶음. */
  const [editing, setEditing] = useState<string | null>(null);

  const open = async (g: UrlGroup) => {
    const pushToast = useUi.getState().pushToast;
    try {
      const how = await ipc.openUrlsInChrome(g.urls);
      pushToast(
        "success",
        how === "chrome" ? t.urlGroupsOpenedChrome(g.urls.length) : t.urlGroupsOpenedDefault(g.urls.length),
      );
    } catch (e) {
      pushToast("error", errorMessage(e));
    }
  };

  const save = async (g: UrlGroup) => {
    const ok = await update((cur) => {
      const list = cur.urlGroups ?? [];
      return {
        urlGroups: list.some((x) => x.id === g.id) ? list.map((x) => (x.id === g.id ? g : x)) : [...list, g],
      };
    });
    if (ok) setEditing(null);
  };

  const remove = (g: UrlGroup) =>
    useUi.getState().askConfirm({
      title: t.urlGroupsDelete,
      message: t.urlGroupsDeleteConfirm(g.name),
      detail: g.urls.join("\n"),
      danger: true,
      onConfirm: () => void update((cur) => ({ urlGroups: (cur.urlGroups ?? []).filter((x) => x.id !== g.id) })),
    });

  return (
    <>
      <div className="text-[12px] font-semibold">{t.urlGroupsButton}</div>
      {groups.length === 0 && editing === null && (
        <div className="py-2 text-[11px] text-fg-dim">{t.urlGroupsEmpty}</div>
      )}
      {groups.map((g) =>
        editing === g.id ? (
          <UrlGroupEditor key={g.id} initial={g} onSave={save} onCancel={() => setEditing(null)} />
        ) : (
          <div key={g.id} className="group/url flex items-center gap-2 rounded border border-edge px-2 py-1.5">
            <div className="min-w-0 flex-1" title={g.urls.join("\n")}>
              <div className="truncate font-medium">{g.name}</div>
              <div className="truncate text-[10px] text-fg-dim">
                {t.urlGroupsCount(g.urls.length)} · {g.urls[0]}
              </div>
            </div>
            <button
              onClick={() => setEditing(g.id)}
              title={t.urlGroupsEdit}
              className="rounded p-1 text-fg-dim opacity-0 hover:bg-raised hover:text-fg group-hover/url:opacity-100"
            >
              <Pencil size={12} />
            </button>
            <button
              onClick={() => remove(g)}
              title={t.urlGroupsDelete}
              className="rounded p-1 text-fg-dim opacity-0 hover:bg-raised hover:text-danger group-hover/url:opacity-100"
            >
              <Trash2 size={12} />
            </button>
            <button
              data-gpv="url-group-open"
              onClick={() => void open(g)}
              className="flex shrink-0 items-center gap-1 rounded bg-accent px-2 py-1 text-[11px] font-semibold text-on-accent hover:opacity-90"
            >
              <ExternalLink size={11} /> {t.urlGroupsOpen}
            </button>
          </div>
        ),
      )}
      {editing === "new" ? (
        <UrlGroupEditor
          initial={{ id: crypto.randomUUID(), name: "", urls: [] }}
          onSave={save}
          onCancel={() => setEditing(null)}
        />
      ) : (
        <button
          onClick={() => setEditing("new")}
          className="flex items-center justify-center gap-1 rounded border border-dashed border-edge py-1.5 text-[11px] text-fg-muted hover:bg-raised hover:text-fg"
        >
          <Plus size={12} /> {t.urlGroupsAdd}
        </button>
      )}
    </>
  );
}

function UrlGroupEditor({
  initial,
  onSave,
  onCancel,
}: {
  initial: UrlGroup;
  onSave: (g: UrlGroup) => void;
  onCancel: () => void;
}) {
  const msg = useMessages();
  const t = msg.app.titleBar;
  const [name, setName] = useState(initial.name);
  const [text, setText] = useState(initial.urls.join("\n"));
  const [error, setError] = useState<string | null>(null);

  const submit = () => {
    const { urls, invalid } = splitUrlLines(text);
    if (!name.trim()) return setError(t.urlGroupsNameRequired);
    if (urls.length === 0) return setError(t.urlGroupsUrlsRequired);
    if (invalid) return setError(t.urlGroupsInvalidUrl(invalid));
    onSave({ id: initial.id, name: name.trim(), urls });
  };

  return (
    <div data-gpv="url-group-editor" className="flex flex-col gap-1.5 rounded border border-accent/40 p-2">
      <input
        autoFocus
        value={name}
        onChange={(e) => setName(e.target.value)}
        placeholder={t.urlGroupsNamePlaceholder}
        className="rounded border border-edge bg-base px-2 py-1 text-[12px] outline-none focus:border-accent"
      />
      <textarea
        value={text}
        onChange={(e) => setText(e.target.value)}
        placeholder={t.urlGroupsUrlsPlaceholder}
        rows={5}
        spellCheck={false}
        className="resize-y rounded border border-edge bg-base px-2 py-1 font-mono text-[11px] outline-none focus:border-accent"
      />
      {error && <div className="text-[11px] text-danger">{error}</div>}
      <div className="flex justify-end gap-1.5">
        <button
          onClick={onCancel}
          className="rounded border border-edge px-2.5 py-1 text-[11px] text-fg-muted hover:bg-raised hover:text-fg"
        >
          {t.urlGroupsCancel}
        </button>
        <button
          onClick={submit}
          className="rounded bg-accent px-2.5 py-1 text-[11px] font-semibold text-on-accent hover:opacity-90"
        >
          {t.urlGroupsSave}
        </button>
      </div>
    </div>
  );
}
