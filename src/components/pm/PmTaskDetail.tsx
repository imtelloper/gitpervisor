import { ArrowUpLeft, Plus, Trash2, X } from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";

import { useMessages } from "../../i18n/ui-language";
import { pmTodayLocal } from "../../lib/pm-dates";
import { pmDependencyCandidates } from "../../lib/pm-gantt-layout";
import type { PmProject, PmTask, PmTaskChange } from "../../lib/pm-types";
import { usePmActions } from "../../queries";
import { usePm } from "../../stores/pm";
import MemoEditor, { type MemoEditorHandle } from "../memo/MemoEditor";
import {
  menuAtElement,
  PmDateField,
  PmMenu,
  PmMenuItem,
  PmPriorityPicker,
  PmStatusBadge,
  PmStatusDot,
  PmStatusMenu,
  type PmMenuAt,
} from "./pm-fields";
import { PmAssigneeChips, PmLabelPicker, PmTagChips, type PmLabelKind } from "./pm-label-fields";
import { PmTaskFeed } from "./PmTaskFeed";
import { PmInlineTitle } from "./PmTaskRow";

/** 설명 저장 디바운스 — 메모장과 같은 값 */
const DESCRIPTION_SAVE_DELAY_MS = 500;

/**
 * 작업 상세 — 본문 열을 오른쪽에서 덮는 패널(폭 최대 900px, 설계 §4.2). 모달 위에 모달을 띄우지 않는다.
 * 왼쪽 = 제목 · 속성 · 설명 · 하위 작업 · 체크리스트, 오른쪽 = 댓글 + 이력. 좁으면(@container) 위아래로 쌓는다.
 */
export function PmTaskDetail({ project, task }: { project: PmProject; task: PmTask | undefined }) {
  const msg = useMessages();
  const actions = usePmActions();
  const openTask = usePm((s) => s.openTask);
  const live = task && task.deletedAt === null ? task : undefined;
  const parent = live?.parentId ? project.tasks.find((t) => t.id === live.parentId) : undefined;

  return (
    <div
      data-gpv="pm-task-detail"
      className="@container absolute inset-y-0 right-0 z-10 flex w-full max-w-[900px] flex-col border-l border-edge bg-panel shadow-2xl"
    >
      <div className="flex h-10 shrink-0 items-center gap-2 border-b border-edge px-4">
        {parent && (
          <button
            onClick={() => openTask(parent.id)}
            title={msg.pm.detail.parentLinkTitle}
            className="flex min-w-0 items-center gap-1 rounded px-1.5 py-0.5 text-[12px] text-fg-muted hover:bg-raised hover:text-fg"
          >
            <ArrowUpLeft size={13} className="shrink-0" />
            <span className="truncate">{msg.pm.detail.parentLink(`${project.key}-${parent.seq}`, parent.title)}</span>
          </button>
        )}
        {live && <span className="shrink-0 font-mono text-[12px] text-fg-dim">{project.key}-{live.seq}</span>}
        <div className="flex-1" />
        {live && (
          <button
            onClick={() => {
              openTask(null);
              void actions.deleteTasks(project.id, [live.id]);
            }}
            title={msg.pm.detail.delete}
            className="flex items-center gap-1 rounded px-2 py-1 text-[12px] text-fg-muted hover:bg-raised hover:text-danger"
          >
            <Trash2 size={13} /> {msg.pm.detail.delete}
          </button>
        )}
        <button
          onClick={() => openTask(null)}
          title={msg.pm.detail.close}
          aria-label={msg.pm.detail.close}
          className="rounded p-1 text-fg-muted hover:bg-raised hover:text-fg"
        >
          <X size={15} />
        </button>
      </div>
      {live ? (
        <div className="min-h-0 flex-1 overflow-y-auto @3xl:flex @3xl:overflow-hidden">
          <div className="p-4 @3xl:min-w-0 @3xl:flex-[3] @3xl:overflow-y-auto">
            <PmTaskDetailMain project={project} task={live} />
          </div>
          <div className="border-t border-edge @3xl:flex @3xl:min-w-0 @3xl:flex-[2] @3xl:flex-col @3xl:border-l @3xl:border-t-0">
            <PmTaskFeed project={project} task={live} />
          </div>
        </div>
      ) : (
        <div className="p-6 text-[13px] text-fg-dim">{msg.pm.detail.missing}</div>
      )}
    </div>
  );
}

function PmTaskDetailMain({ project, task }: { project: PmProject; task: PmTask }) {
  const msg = useMessages();
  const actions = usePmActions();
  const openTask = usePm((s) => s.openTask);
  const [statusAt, setStatusAt] = useState<PmMenuAt | null>(null);
  const [editingTitle, setEditingTitle] = useState(false);
  const today = pmTodayLocal();
  const status = project.statuses.find((s) => s.id === task.statusId);
  const change = (c: PmTaskChange) => void actions.changeTasks(project.id, [task.id], [c]);
  const subtasks = project.tasks.filter((t) => t.parentId === task.id && t.deletedAt === null);

  return (
    <div className="flex flex-col gap-5">
      {editingTitle ? (
        <PmInlineTitle
          initial={task.title}
          onDone={(next) => {
            setEditingTitle(false);
            if (next !== null && next !== task.title) change({ field: "title", value: next });
          }}
          className="w-full rounded border border-accent bg-raised px-2 py-1 text-[18px] font-semibold text-fg outline-none"
        />
      ) : (
        <button
          onClick={() => setEditingTitle(true)}
          className="rounded px-2 py-1 text-left text-[18px] font-semibold break-words text-fg hover:bg-raised"
        >
          {task.title}
        </button>
      )}

      <div className="grid grid-cols-[6.5rem_1fr] items-center gap-x-3 gap-y-1.5 text-[12px]">
        <span className="text-fg-dim">{msg.pm.fields.status}</span>
        <div>
          <button
            onClick={(e) => setStatusAt(menuAtElement(e.currentTarget))}
            aria-label={msg.pm.rows.changeStatus}
            className="flex items-center gap-1.5 rounded px-1 py-0.5 hover:bg-raised"
          >
            <PmStatusDot status={status} size={12} />
            <PmStatusBadge status={status} />
          </button>
        </div>
        <span className="text-fg-dim">{msg.pm.fields.dates}</span>
        <div className="flex items-center gap-1 text-fg-dim">
          <PmDateField
            value={task.startDate}
            today={today}
            label={msg.pm.fields.startDate}
            onChange={(v) => change({ field: "startDate", value: v })}
          />
          <span aria-hidden>→</span>
          <PmDateField
            value={task.dueDate}
            today={today}
            label={msg.pm.fields.dueDate}
            warnOverdue={status?.kind !== "done"}
            onChange={(v) => change({ field: "dueDate", value: v })}
          />
        </div>
        <span className="text-fg-dim">{msg.pm.fields.priority}</span>
        <div>
          <PmPriorityPicker withLabel value={task.priority} onChange={(p) => change({ field: "priority", value: p })} />
        </div>
        <span className="text-fg-dim">{msg.pm.labels.assignee}</span>
        <PmLabelRow kind="members" project={project} task={task} onChange={(ids) => change({ field: "assignees", value: ids })} />
        <span className="text-fg-dim">{msg.pm.labels.tags}</span>
        <PmLabelRow kind="tags" project={project} task={task} onChange={(ids) => change({ field: "tags", value: ids })} />
        <span className="text-fg-dim">{msg.pm.gantt.dependsOn}</span>
        <PmDependencyRow project={project} task={task} onChange={(ids) => change({ field: "dependsOn", value: ids })} />
        <span className="text-fg-dim">{msg.pm.fields.estimate}</span>
        <div className="flex items-center gap-1">
          <input
            key={task.estimateMin ?? "none"}
            type="number"
            min={0}
            step={15}
            defaultValue={task.estimateMin ?? ""}
            aria-label={msg.pm.fields.estimate}
            onKeyDown={(e) => {
              if (e.key === "Enter") e.currentTarget.blur();
            }}
            onBlur={(e) => {
              const raw = e.currentTarget.value.trim();
              const n = raw === "" ? null : Math.max(0, Math.round(Number(raw)));
              if (n !== null && Number.isNaN(n)) return;
              if (n !== task.estimateMin) change({ field: "estimateMin", value: n });
            }}
            className="h-6 w-20 rounded border border-edge bg-raised px-1.5 text-[12px] text-fg outline-none focus:border-accent"
          />
          <span className="text-fg-dim">{msg.pm.fields.estimateUnit}</span>
        </div>
      </div>

      <PmDetailSection title={msg.pm.detail.description}>
        <PmTaskDescription projectId={project.id} task={task} />
      </PmDetailSection>

      <PmDetailSection title={msg.pm.detail.subtasks}>
        {subtasks.map((t) => (
          <button
            key={t.id}
            onClick={() => openTask(t.id)}
            className="flex w-full items-center gap-2 rounded px-2 py-1 text-left text-[13px] hover:bg-raised"
          >
            <PmStatusDot status={project.statuses.find((s) => s.id === t.statusId)} size={12} />
            <span className="w-14 shrink-0 font-mono text-[11px] text-fg-dim">
              {project.key}-{t.seq}
            </span>
            <span className="min-w-0 flex-1 truncate text-fg">{t.title}</span>
          </button>
        ))}
        <PmAddLine
          placeholder={msg.pm.detail.subtaskPlaceholder}
          label={msg.pm.rows.addSubtask}
          onAdd={(title) =>
            void actions.createTask(project.id, { id: crypto.randomUUID(), title, parentId: task.id, statusId: null })
          }
        />
      </PmDetailSection>

      <PmDetailSection title={msg.pm.detail.checklist}>
        <PmChecklist task={task} onChange={(items) => change({ field: "checklist", value: items })} />
      </PmDetailSection>

      {statusAt && (
        <PmStatusMenu
          statuses={project.statuses}
          current={task.statusId}
          at={statusAt}
          onClose={() => setStatusAt(null)}
          onPick={(id) => change({ field: "status", value: id })}
        />
      )}
    </div>
  );
}

/** 담당자 · 태그 속성 줄 — 칩(없으면 흐린 "없음")을 누르면 고르기 메뉴. */
function PmLabelRow({
  kind,
  project,
  task,
  onChange,
}: {
  kind: PmLabelKind;
  project: PmProject;
  task: PmTask;
  onChange: (ids: string[]) => void;
}) {
  const msg = useMessages();
  const [at, setAt] = useState<PmMenuAt | null>(null);
  const ids = kind === "tags" ? task.tagIds : task.assigneeIds;
  const name = kind === "tags" ? msg.pm.labels.tags : msg.pm.labels.assignee;
  const Chips = kind === "tags" ? PmTagChips : PmAssigneeChips;
  const has = ids.some((id) => project[kind].some((l) => l.id === id));
  return (
    <div>
      <button
        onClick={(e) => setAt(menuAtElement(e.currentTarget))}
        aria-label={name}
        title={name}
        className="flex min-h-6 max-w-full flex-wrap items-center gap-1 rounded px-1 py-0.5 hover:bg-raised"
      >
        {has ? <Chips project={project} ids={ids} /> : <span className="text-fg-dim/60">{msg.pm.labels.none}</span>}
      </button>
      {at && <PmLabelPicker kind={kind} project={project} value={ids} onChange={onChange} at={at} onClose={() => setAt(null)} />}
    </div>
  );
}

/**
 * 선행 작업 줄 — 칩(× 로 빼기) + [＋] 고르기 메뉴(검색 · Enter = 첫 후보). 고를 수 없는 작업(자기 · 자손 · 이미 고른 것 ·
 * 휴지통 · 고르면 순환이 되는 것)은 메뉴에 안 나온다 — Rust 도 자기 자신 · 순환을 거절하지만 고른 뒤 실패 토스트보다 낫다.
 * 휴지통에 간 선행 작업은 칩에서만 숨기고 값에는 남긴다(복원하면 관계도 돌아온다).
 */
function PmDependencyRow({ project, task, onChange }: { project: PmProject; task: PmTask; onChange: (ids: string[]) => void }) {
  const msg = useMessages();
  const g = msg.pm.gantt;
  const [at, setAt] = useState<PmMenuAt | null>(null);
  const [query, setQuery] = useState("");
  const deps = task.dependsOn.flatMap((id) => project.tasks.find((t) => t.id === id && t.deletedAt === null) ?? []);
  const q = query.trim().toLowerCase();
  const candidates = at
    ? pmDependencyCandidates(project.tasks, task.id).filter(
        (t) => !q || t.title.toLowerCase().includes(q) || `${project.key}-${t.seq}`.toLowerCase().includes(q),
      )
    : [];
  const add = (id: string) => onChange([...task.dependsOn, id]);
  return (
    <div className="flex min-h-6 flex-wrap items-center gap-1">
      {deps.length === 0 && <span className="px-1 text-fg-dim/60">{g.noDependencies}</span>}
      {deps.map((d) => {
        const name = `${project.key}-${d.seq} ${d.title}`;
        return (
          <span key={d.id} className="flex max-w-full items-center gap-1 rounded bg-raised py-0.5 pr-0.5 pl-1.5">
            <span className="shrink-0 font-mono text-[11px] text-fg-dim">
              {project.key}-{d.seq}
            </span>
            <span className="min-w-0 truncate text-fg">{d.title}</span>
            <button
              onClick={() => onChange(task.dependsOn.filter((id) => id !== d.id))}
              title={g.dependsOnRemove(name)}
              aria-label={g.dependsOnRemove(name)}
              className="shrink-0 rounded p-0.5 text-fg-dim hover:bg-panel hover:text-danger"
            >
              <X size={11} />
            </button>
          </span>
        );
      })}
      <button
        onClick={(e) => {
          setQuery("");
          setAt(menuAtElement(e.currentTarget));
        }}
        title={g.dependsOnAdd}
        aria-label={g.dependsOnAdd}
        className="rounded p-1 text-fg-dim hover:bg-raised hover:text-fg"
      >
        <Plus size={12} />
      </button>
      {at && (
        <PmMenu at={at} onClose={() => setAt(null)}>
          <div className="w-64 px-2 pb-1">
            <input
              autoFocus
              value={query}
              placeholder={g.dependsOnSearch}
              aria-label={g.dependsOnSearch}
              onChange={(e) => setQuery(e.currentTarget.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter" && !e.nativeEvent.isComposing && candidates[0]) {
                  e.preventDefault();
                  add(candidates[0].id);
                }
              }}
              className="h-7 w-full rounded border border-edge bg-raised px-1.5 text-[12px] text-fg outline-none focus:border-accent"
            />
          </div>
          <div className="max-h-60 overflow-y-auto">
            {candidates.map((c) => (
              <PmMenuItem key={c.id} onClick={() => add(c.id)}>
                <PmStatusDot status={project.statuses.find((s) => s.id === c.statusId)} size={12} />
                <span className="w-14 shrink-0 font-mono text-[11px] text-fg-dim">
                  {project.key}-{c.seq}
                </span>
                <span className="truncate">{c.title}</span>
              </PmMenuItem>
            ))}
            {candidates.length === 0 && <div className="px-3 py-1.5 text-fg-dim">{g.dependsOnEmpty}</div>}
          </div>
        </PmMenu>
      )}
    </div>
  );
}

function PmDetailSection({ title, children }: { title: string; children: React.ReactNode }) {
  return (
    <section className="flex flex-col gap-1">
      <h3 className="px-2 text-[11px] font-semibold uppercase tracking-wide text-fg-dim">{title}</h3>
      {children}
    </section>
  );
}

/**
 * 설명 — 메모장 편집기(MemoEditor, 마크다운 · 이미지 붙여넣기)를 그대로 쓴다. 저장은 500ms 디바운스.
 * **언마운트할 때 flush 한다** — 상세 닫기(✕ · Esc) · 다른 작업 열기(key 로 다시 마운트) · 모달 닫기(버튼 재클릭 ·
 * 백드롭 · 새 창으로)가 전부 이 컴포넌트를 내리므로 닫기 경로마다 flush 를 따로 걸지 않아도 된다.
 * 메모장이 flushRef 를 쓰는 이유(StrictMode 가 빈 초안을 지움)는 여기 없다 — 여기 flush 는 보낼 것이 있을 때만 보낸다.
 */
function PmTaskDescription({ projectId, task }: { projectId: string; task: PmTask }) {
  const msg = useMessages();
  const actions = usePmActions();
  const editorRef = useRef<MemoEditorHandle>(null);
  const pending = useRef<string | null>(null);
  const timer = useRef<number | null>(null);
  const taskId = task.id;

  const flush = useCallback(() => {
    if (timer.current !== null) window.clearTimeout(timer.current);
    timer.current = null;
    const text = pending.current;
    if (text === null) return;
    pending.current = null;
    void actions.changeTasks(projectId, [taskId], [{ field: "description", value: text }]);
  }, [actions, projectId, taskId]);
  useEffect(() => () => flush(), [flush]);

  // 다른 창이 고친 설명을 따라간다 — 내가 보낼 것이 남아 있으면 내 입력이 이긴다(곧 저장돼 저쪽에도 간다).
  useEffect(() => {
    if (pending.current === null) editorRef.current?.replaceDoc(task.description);
  }, [task.description]);

  return (
    <div className="flex h-56 flex-col overflow-hidden rounded border border-edge bg-base">
      <MemoEditor
        ref={editorRef}
        initialText={task.description}
        placeholder={msg.pm.detail.descriptionPlaceholder}
        onChange={(text) => {
          pending.current = text;
          if (timer.current !== null) window.clearTimeout(timer.current);
          timer.current = window.setTimeout(flush, DESCRIPTION_SAVE_DELAY_MS);
        }}
        onBlur={flush}
      />
    </div>
  );
}

/** 한 줄 추가 입력 — Enter 로 추가하고 비운다(포커스 유지), Esc 로 비우기(전파를 끊는다). */
function PmAddLine({ placeholder, label, onAdd }: { placeholder: string; label: string; onAdd: (text: string) => void }) {
  return (
    <div className="flex items-center gap-2 px-2">
      <Plus size={13} className="shrink-0 text-fg-dim" />
      <input
        placeholder={placeholder}
        aria-label={label}
        onKeyDown={(e) => {
          if (e.key === "Escape" && e.currentTarget.value) {
            e.preventDefault();
            e.stopPropagation();
            e.currentTarget.value = "";
          } else if (e.key === "Enter" && !e.nativeEvent.isComposing) {
            const text = e.currentTarget.value.trim();
            if (!text) return;
            e.currentTarget.value = "";
            onAdd(text);
          }
        }}
        className="h-7 min-w-0 flex-1 rounded border border-transparent bg-transparent px-1 text-[13px] text-fg outline-none hover:border-edge focus:border-accent"
      />
    </div>
  );
}

function PmChecklist({ task, onChange }: { task: PmTask; onChange: (items: PmTask["checklist"]) => void }) {
  const msg = useMessages();
  const items = task.checklist;
  return (
    <>
      {items.map((it) => (
        <div key={it.id} className="group flex items-center gap-2 px-2">
          <input
            type="checkbox"
            checked={it.done}
            aria-label={it.text}
            onChange={(e) => {
              const done = e.currentTarget.checked;
              onChange(items.map((x) => (x.id === it.id ? { ...x, done } : x)));
            }}
            className="shrink-0 accent-accent"
          />
          <input
            key={it.text}
            defaultValue={it.text}
            aria-label={msg.pm.detail.checklistItemLabel}
            onKeyDown={(e) => {
              if (e.key === "Enter" && !e.nativeEvent.isComposing) e.currentTarget.blur();
              else if (e.key === "Escape") {
                e.preventDefault();
                e.stopPropagation();
                e.currentTarget.value = it.text;
                e.currentTarget.blur();
              }
            }}
            onBlur={(e) => {
              const text = e.currentTarget.value.trim();
              if (!text) {
                e.currentTarget.value = it.text;
                return;
              }
              if (text !== it.text) onChange(items.map((x) => (x.id === it.id ? { ...x, text } : x)));
            }}
            className={`h-7 min-w-0 flex-1 rounded border border-transparent bg-transparent px-1 text-[13px] outline-none hover:border-edge focus:border-accent ${
              it.done ? "text-fg-dim line-through" : "text-fg"
            }`}
          />
          <button
            onClick={() => onChange(items.filter((x) => x.id !== it.id))}
            title={msg.pm.detail.removeChecklistItem}
            aria-label={msg.pm.detail.removeChecklistItem}
            className="shrink-0 rounded p-1 text-fg-dim opacity-0 hover:bg-raised hover:text-danger group-hover:opacity-100 focus:opacity-100"
          >
            <X size={12} />
          </button>
        </div>
      ))}
      <PmAddLine
        placeholder={msg.pm.detail.checklistPlaceholder}
        label={msg.pm.detail.checklist}
        onAdd={(text) => onChange([...items, { id: crypto.randomUUID(), text, done: false }])}
      />
    </>
  );
}
