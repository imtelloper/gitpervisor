import { Bot, Send } from "lucide-react";
import { useMemo, useState } from "react";

import { useMessages } from "../../i18n/ui-language";
import type { Messages } from "../../i18n/messages";
import { errorMessage } from "../../lib/ipc";
import { pmShortDateTime } from "../../lib/pm-dates";
import type { PmActivity, PmComment, PmPriority, PmProject, PmTask } from "../../lib/pm-types";
import { pmTaskFeed } from "../../lib/pm-view-engine";
import { usePmActions, usePmTaskActivity } from "../../queries";
import { usePm } from "../../stores/pm";

type PmFeedText = Messages["pm"]["feed"];

/** 이력의 field 는 Rust 가 PmTaskChange 의 field 이름을 그대로 적은 문자열이다 — 모르는 이름이면 그대로 보인다. */
function pmFieldName(f: PmFeedText, field: string | null): string {
  switch (field) {
    case "title":
      return f.fieldNames.title;
    case "description":
      return f.fieldNames.description;
    case "status":
      return f.fieldNames.status;
    case "priority":
      return f.fieldNames.priority;
    case "assignees":
      return f.fieldNames.assignees;
    case "tags":
      return f.fieldNames.tags;
    case "startDate":
      return f.fieldNames.startDate;
    case "dueDate":
      return f.fieldNames.dueDate;
    case "estimateMin":
      return f.fieldNames.estimateMin;
    case "checklist":
      return f.fieldNames.checklist;
    case "dependsOn":
      return f.fieldNames.dependsOn;
    default:
      return field ?? "";
  }
}

const isPmPriority = (v: string): v is PmPriority => v === "urgent" || v === "high" || v === "normal" || v === "low";

/** 이력 한 줄을 문장으로 — 상태 · 날짜 · 이름표는 Rust 가 그 시점 이름으로 적어 두었고, 우선순위만 키("high")라 여기서 옮긴다. */
function pmActivitySentence(msg: Messages, a: PmActivity): string {
  const f = msg.pm.feed;
  switch (a.kind) {
    case "created":
      return f.created;
    case "deleted":
      return f.deleted;
    case "restored":
      return f.restored;
    case "commented":
      return ""; // pmTaskFeed 가 뺀다 — 댓글 자체가 보인다
    case "changed": {
      const name = pmFieldName(f, a.field);
      if (a.field === "description" || a.field === "checklist" || (a.from === null && a.to === null))
        return f.editedField(name);
      const show = (v: string | null) =>
        v === null || v === "" ? f.none : isPmPriority(v) ? msg.pm.fields.priorityNames[v] : v;
      return f.changed(name, show(a.from), show(a.to));
    }
    default: {
      const never: never = a.kind;
      return never;
    }
  }
}

/** 작업 상세 오른쪽 — 댓글과 변경 이력을 시간순으로 섞어 보이고, 아래에 댓글 입력. */
export function PmTaskFeed({ project, task }: { project: PmProject; task: PmTask }) {
  const msg = useMessages();
  const actions = usePmActions();
  const { data: activity, error } = usePmTaskActivity(project.id, task.id);
  const items = useMemo(() => pmTaskFeed(task, activity ?? []), [task, activity]);
  const draft = usePm((s) => s.commentDrafts[task.id] ?? "");
  const setDraft = usePm((s) => s.setCommentDraft);
  const [sending, setSending] = useState(false);

  const send = () => {
    const body = draft.trim();
    if (!body || sending) return;
    setSending(true);
    void actions.addComment(project.id, task.id, body).then((ok) => {
      setSending(false);
      if (ok) setDraft(task.id, ""); // 실패하면 입력을 남긴다(토스트가 떴다)
    });
  };

  return (
    <div className="flex flex-col @3xl:min-h-0 @3xl:flex-1">
      <h3 className="shrink-0 px-4 pt-4 pb-2 text-[11px] font-semibold uppercase tracking-wide text-fg-dim">
        {msg.pm.feed.heading}
      </h3>
      <div className="flex flex-col gap-2 px-4 pb-3 @3xl:min-h-0 @3xl:flex-1 @3xl:overflow-y-auto">
        {error && <div className="text-[12px] text-danger">{msg.pm.feed.loadFailed(errorMessage(error))}</div>}
        {items.length === 0 && !error && <div className="text-[12px] text-fg-dim">{msg.pm.feed.empty}</div>}
        {items.map((it) =>
          it.kind === "comment" ? (
            <PmCommentItem key={it.key} projectId={project.id} taskId={task.id} comment={it.comment} />
          ) : (
            <div key={it.key} className="flex items-baseline gap-1.5 text-[11px] text-fg-dim">
              <span className="size-1.5 shrink-0 translate-y-[-1px] rounded-full bg-edge" />
              {it.activity.actor === "agent" && <PmAgentMark />}
              <span className="min-w-0 flex-1 break-words">{pmActivitySentence(msg, it.activity)}</span>
              <span className="shrink-0">{pmShortDateTime(it.activity.at)}</span>
            </div>
          ),
        )}
      </div>
      <div className="shrink-0 border-t border-edge p-3">
        <textarea
          data-gpv="pm-comment-input"
          value={draft}
          rows={3}
          placeholder={msg.pm.feed.commentPlaceholder}
          aria-label={msg.pm.feed.commentPlaceholder}
          onChange={(e) => setDraft(task.id, e.currentTarget.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter" && e.ctrlKey) {
              e.preventDefault();
              send();
            }
          }}
          className="w-full resize-none rounded border border-edge bg-base px-2 py-1.5 text-[13px] text-fg outline-none focus:border-accent"
        />
        <div className="mt-1.5 flex justify-end">
          <button
            onClick={send}
            disabled={!draft.trim() || sending}
            className="flex items-center gap-1 rounded bg-accent px-3 py-1 text-[12px] font-medium text-on-accent hover:bg-accent-hover disabled:opacity-40"
          >
            <Send size={12} /> {msg.pm.feed.send}
          </button>
        </div>
      </div>
    </div>
  );
}

function PmAgentMark() {
  const msg = useMessages();
  return (
    <span
      title={msg.pm.feed.agentTitle}
      className="inline-flex shrink-0 items-center gap-0.5 rounded bg-selection px-1 text-[10px] font-medium text-accent"
    >
      <Bot size={10} /> {msg.pm.feed.agent}
    </span>
  );
}

function PmCommentItem({ projectId, taskId, comment }: { projectId: string; taskId: string; comment: PmComment }) {
  const msg = useMessages();
  const actions = usePmActions();
  const [editing, setEditing] = useState(false);
  const [text, setText] = useState(comment.body);
  const mine = comment.actor === "user";

  const save = () => {
    const body = text.trim();
    if (!body) return;
    setEditing(false);
    if (body !== comment.body) void actions.editComment(projectId, taskId, comment.id, body);
  };

  return (
    <div className="group rounded border border-edge bg-base px-3 py-2">
      <div className="flex items-center gap-1.5 text-[11px] text-fg-dim">
        {mine ? <span className="font-medium text-fg-muted">{msg.pm.feed.you}</span> : <PmAgentMark />}
        <span>{pmShortDateTime(comment.createdAt)}</span>
        {comment.editedAt && <span>· {msg.pm.feed.edited}</span>}
        <div className="flex-1" />
        {mine && !editing && (
          <span className="flex gap-1 opacity-0 group-hover:opacity-100 focus-within:opacity-100">
            <button
              onClick={() => {
                setText(comment.body);
                setEditing(true);
              }}
              className="rounded px-1 hover:bg-raised hover:text-fg"
            >
              {msg.pm.feed.edit}
            </button>
            <button
              onClick={() => void actions.deleteComment(projectId, taskId, comment.id)}
              className="rounded px-1 hover:bg-raised hover:text-danger"
            >
              {msg.pm.feed.delete}
            </button>
          </span>
        )}
      </div>
      {editing ? (
        <div className="mt-1">
          <textarea
            autoFocus
            value={text}
            rows={3}
            aria-label={msg.pm.feed.edit}
            onChange={(e) => setText(e.currentTarget.value)}
            onKeyDown={(e) => {
              if (e.key === "Escape") {
                e.preventDefault();
                e.stopPropagation();
                setEditing(false);
              } else if (e.key === "Enter" && e.ctrlKey) {
                e.preventDefault();
                save();
              }
            }}
            className="w-full resize-none rounded border border-accent bg-raised px-2 py-1 text-[13px] text-fg outline-none"
          />
          <div className="mt-1 flex justify-end gap-1 text-[12px]">
            <button onClick={() => setEditing(false)} className="rounded px-2 py-0.5 text-fg-muted hover:bg-raised">
              {msg.pm.feed.cancel}
            </button>
            <button onClick={save} className="rounded bg-accent px-2 py-0.5 text-on-accent hover:bg-accent-hover">
              {msg.pm.feed.save}
            </button>
          </div>
        </div>
      ) : (
        <div className="mt-1 whitespace-pre-wrap break-words text-[13px] text-fg">{comment.body}</div>
      )}
    </div>
  );
}
