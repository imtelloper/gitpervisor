// Word · PowerPoint 보기의 문단 글자 편집 · 저장 흐름(DOCS/office-viewer-design.md「④ … 글자(2차) › 화면」) — DocxView · PptxView 가
// 같이 쓴다. 저장 · 충돌 · 백업 알림은 XlsxView 와 같은 모양이다. 미저장 편집 저장소 · 순수 함수는 lib/office-text-pending.ts.

import { useQueryClient, type QueryKey } from "@tanstack/react-query";
import {
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  useSyncExternalStore,
  type CSSProperties,
  type KeyboardEvent as ReactKeyboardEvent,
  type RefObject,
} from "react";

import { useMessages } from "../../i18n/ui-language";
import { errorMessage, ipc, isIpcError } from "../../lib/ipc";
import {
  OFFICE_TEXT_PENDING_EMPTY,
  officeTextPendingClear,
  officeTextPendingCount,
  officeTextPendingDocKey,
  officeTextPendingGet,
  officeTextPendingSet,
  officeTextPendingSubscribe,
  officeTextPendingToEdits,
} from "../../lib/office-text-pending";
import { isMod, modLabel } from "../../lib/platform";
import { useUi } from "../../stores/ui";

/** 고칠 수 있는 문단 — 마우스를 올리면 옅은 테두리. outline 이라 배치가 흔들리지 않는다. */
export const OFFICE_EDITABLE_PARAGRAPH_CLS = "cursor-text hover:outline hover:outline-1 hover:outline-offset-1 hover:outline-accent/40";
/** 미저장 문단의 왼쪽 표시 줄 — box-shadow 라 배치가 그대로이고, content-visibility(페인트 격리) 문단에서도 잘리지 않는다. */
export const OFFICE_PENDING_PARAGRAPH_STYLE: CSSProperties = { boxShadow: "-4px 0 0 0 var(--color-accent)" };

export interface OfficeTextEditing {
  part: string;
  at: number;
  was: string;
  text: string;
}

export function useOfficeTextEdit({
  projectId,
  path,
  rev,
  fileStamp,
  queryKey,
  rootRef,
}: {
  projectId: string;
  path: string;
  rev: string | undefined;
  fileStamp: string | undefined;
  /** 저장 · 충돌 새로 고침에서 무효화할 읽기 쿼리(경로 단위 접두사) */
  queryKey: QueryKey;
  /** 편집 상자를 Enter · Esc 로 닫은 뒤 포커스를 돌려줄 뷰어 루트 — Ctrl+F · Ctrl+S 가 계속 먹게 */
  rootRef: RefObject<HTMLElement | null>;
}) {
  const tc = useMessages().office.common;
  const pushToast = useUi((s) => s.pushToast);
  const qc = useQueryClient();
  const docKey = officeTextPendingDocKey(projectId, path);
  const stored = useSyncExternalStore(officeTextPendingSubscribe, () => officeTextPendingGet(docKey));
  // 커밋 보기는 같은 경로라도 작업 트리 편집을 보여 주지 않는다.
  const pending = rev ? OFFICE_TEXT_PENDING_EMPTY : stored;
  const count = officeTextPendingCount(pending);
  // ref 들은 연타 · blur 와 Enter 가 같은 렌더 안에서 겹쳐도 한 번만 처리하는 몫이다(state 는 다음 렌더에야 보인다).
  const [saving, setSaving] = useState(false);
  const savingRef = useRef(false);
  const [loading, setLoading] = useState(false);
  const loadingRef = useRef(false);
  const [editing, setEditing] = useState<OfficeTextEditing | null>(null);
  const editingRef = useRef(editing);
  // 글자를 받는 동안 문서 · 판이 바뀌거나 뷰어가 닫히면 늦게 온 글자로 상자를 열지 않는다.
  const tokenRef = useRef(0);
  useEffect(
    () => () => {
      tokenRef.current++;
    },
    [docKey, rev, fileStamp],
  );

  const editable = !rev && !!fileStamp && !saving;
  const reload = () => qc.invalidateQueries({ queryKey });
  const conflictToast = (message: string) => pushToast("error", message, { label: tc.refresh, run: () => void reload() });

  const canEdit = (part: string | undefined, at: number | undefined): boolean =>
    editable && part !== undefined && at !== undefined;

  const start = (part: string, at: number) => {
    if (!editable || !fileStamp || loadingRef.current || editingRef.current) return;
    const token = ++tokenRef.current;
    loadingRef.current = true;
    setLoading(true);
    ipc
      .officeParagraphText(projectId, path, part, at, fileStamp)
      .then((was) => {
        if (token !== tokenRef.current) return;
        const next = { part, at, was, text: officeTextPendingGet(docKey).get(part)?.get(at)?.text ?? was };
        editingRef.current = next;
        setEditing(next);
      })
      .catch((e: unknown) => {
        if (token !== tokenRef.current) return;
        if (isIpcError(e) && e.code === "CONFLICT") conflictToast(tc.editConflict);
        else pushToast("error", errorMessage(e));
      })
      .finally(() => {
        loadingRef.current = false;
        setLoading(false);
      });
  };

  const setText = (text: string) => {
    const cur = editingRef.current;
    if (!cur) return;
    const next = { ...cur, text };
    editingRef.current = next;
    setEditing(next);
  };

  const finish = (commit: boolean, refocus: boolean) => {
    const ed = editingRef.current;
    if (!ed) return;
    editingRef.current = null;
    if (commit) officeTextPendingSet(docKey, ed.part, ed.at, ed.was, ed.text);
    setEditing(null);
    if (refocus) rootRef.current?.focus({ preventScroll: true });
  };

  const save = () => {
    // 저장소에서 바로 읽는다 — 편집 상자의 Ctrl+S 는 같은 이벤트에서 방금 확정한 편집까지 보내야 한다.
    const edits = officeTextPendingToEdits(officeTextPendingGet(docKey));
    if (savingRef.current || rev || !fileStamp || edits.length === 0) return;
    savingRef.current = true;
    setSaving(true);
    ipc
      .officeSaveText(projectId, path, edits, fileStamp)
      .then(async (res) => {
        // 다시 읽은 뒤에 비운다 — 먼저 비우면 새 내용이 올 때까지 옛 글자가 잠깐 보인다.
        await reload();
        officeTextPendingClear(docKey);
        pushToast("success", res.backupPath ? tc.savedWithBackup(res.backupPath) : tc.saved);
      })
      .catch((e: unknown) => {
        // 충돌이면 편집은 남긴다 — 다시 읽으면 새 fileStamp 로 그 위에 다시 저장할 수 있다(주소가 낡았으면 Rust 가 거절한다).
        if (isIpcError(e) && e.code === "CONFLICT") conflictToast(tc.saveConflict);
        else pushToast("error", errorMessage(e));
      })
      .finally(() => {
        savingRef.current = false;
        setSaving(false);
      });
  };

  const revert = () =>
    useUi.getState().askConfirm({
      title: tc.revertConfirmTitle,
      message: tc.revertConfirmMessage(officeTextPendingCount(officeTextPendingGet(docKey))),
      confirmLabel: tc.revert,
      danger: true,
      onConfirm: () => officeTextPendingClear(docKey),
    });

  /** 뷰어 루트의 Ctrl+S / ⌘S — 처리했으면 true. */
  const onSaveKey = (e: ReactKeyboardEvent): boolean => {
    if (!(isMod(e) && !e.shiftKey && !e.altKey && e.key.toLowerCase() === "s")) return false;
    e.preventDefault();
    if (!rev && officeTextPendingCount(officeTextPendingGet(docKey)) > 0) {
      e.stopPropagation();
      save();
    }
    return true;
  };

  return { pending, count, editable, saving, loading, editing, canEdit, start, setText, finish, save, revert, onSaveKey };
}

export type OfficeTextEditSession = ReturnType<typeof useOfficeTextEdit>;

/** 도구 줄 — 미저장 편집이 있으면 [되돌리기] · [저장 (N)], 없고 고칠 수 있으면 편집 안내 한 줄. */
export function OfficeTextSaveButtons({ edit }: { edit: OfficeTextEditSession }) {
  const tc = useMessages().office.common;
  if (edit.count === 0) {
    return edit.editable ? <span className="min-w-0 shrink truncate text-fg-dim">{tc.editHint}</span> : null;
  }
  return (
    <>
      <button
        data-gpv="office-revert"
        onClick={edit.revert}
        disabled={edit.saving}
        title={tc.revertTitle}
        className="shrink-0 rounded px-1.5 py-0.5 text-fg-dim hover:bg-raised hover:text-fg disabled:opacity-50"
      >
        {tc.revert}
      </button>
      <button
        data-gpv="office-save"
        onClick={edit.save}
        disabled={edit.saving || !edit.editable}
        title={tc.saveTitle(modLabel)}
        className="shrink-0 rounded bg-accent px-2 py-0.5 font-medium text-on-accent hover:bg-accent-hover disabled:opacity-50"
      >
        {tc.save(edit.count)}
      </button>
    </>
  );
}

/**
 * 문단 자리에 뜨는 편집 상자 — 문단 너비, 내용 높이에 맞춰 자란다. Enter 확정 · Shift+Enter 줄바꿈 · Esc 취소 · 바깥 클릭 확정.
 * style 에는 그 문단의 글꼴 · 정렬 · 줄 간격을 넘긴다.
 */
export function OfficeParagraphEditor({ edit, style }: { edit: OfficeTextEditSession; style: CSSProperties }) {
  const tc = useMessages().office.common;
  const ref = useRef<HTMLTextAreaElement>(null);
  const value = edit.editing?.text ?? "";
  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    el.focus({ preventScroll: true });
    el.setSelectionRange(el.value.length, el.value.length);
  }, []);
  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    el.style.height = "auto";
    // CSS zoom 아래에서 offsetHeight · scrollHeight 를 배율 곱한 값으로 주는 웹뷰(옛 zoom 구현)가 있다 — 계산 스타일(제 좌표)과의
    // 비로 되돌린다. 새 구현에서는 비가 1 이다.
    const k = el.offsetHeight > 0 ? parseFloat(getComputedStyle(el).height) / el.offsetHeight : 1;
    el.style.height = `${(el.scrollHeight + el.offsetHeight - el.clientHeight) * k}px`;
  }, [value]);

  const onKeyDown = (e: ReactKeyboardEvent<HTMLTextAreaElement>) => {
    // 조합 중(IME)의 Enter 는 조합을 확정하는 키다 — keyCode 229 는 WebKit 이 조합을 끝내는 Enter 에 isComposing 을 false 로 주는 경우.
    if (e.nativeEvent.isComposing || e.keyCode === 229) {
      e.stopPropagation();
      return;
    }
    if (isMod(e) && !e.shiftKey && !e.altKey && e.key.toLowerCase() === "s") {
      // 확정만 하고 뷰어 루트로 올려 보낸다 — 루트가 방금 확정한 편집까지 저장한다.
      edit.finish(true, true);
      return;
    }
    // 그 밖의 키는 상자 몫이다(Ctrl+F · 방향키 · PageUp/Down) — 뷰어 루트 · 창 단축키가 가로채지 않게.
    e.stopPropagation();
    if (e.key === "Enter" && !e.shiftKey) {
      e.preventDefault();
      edit.finish(true, true);
    } else if (e.key === "Escape") {
      e.preventDefault();
      edit.finish(false, true);
    }
  };

  return (
    <textarea
      ref={ref}
      value={value}
      rows={1}
      aria-label={tc.editParagraph}
      spellCheck={false}
      // 찾기 표시는 그려진 문서 글자만 본다 — 상자 안 글자까지 세면 결과 순서가 어긋난다.
      data-office-find-skip
      onChange={(e) => edit.setText(e.target.value)}
      onKeyDown={onKeyDown}
      onBlur={() => edit.finish(true, false)}
      onMouseDown={(e) => e.stopPropagation()}
      onDoubleClick={(e) => e.stopPropagation()}
      className="block w-full resize-none overflow-hidden p-0 outline outline-2 outline-offset-2 outline-accent"
      style={{ background: "#fff", color: "#000", textIndent: 0, ...style }}
    />
  );
}
