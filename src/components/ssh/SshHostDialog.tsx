// SSH 호스트 추가·편집 모달(DOCS/ssh-manager-design.md §4). 형식 검사는 Rust 가 한다(§5) — 여기서는 포트만
// 미리 거르고, 나머지는 저장이 돌려준 오류 문구를 창 안에 그대로 보인다.
// 비밀번호 · 패스프레이즈(§7 S3)는 OS 키체인에 따로 둔다 — 저장된 값은 다시 보여 주지 않고 "저장됨"만 표시한다.
import { useQueryClient } from "@tanstack/react-query";
import { open } from "@tauri-apps/plugin-dialog";
import { useState } from "react";

import { useMessages } from "../../i18n/ui-language";
import { errorMessage, ipc, type SshHost, type SshSecretKind } from "../../lib/ipc";
import { SSH_HOSTS_KEY, sshHostSecretStateKey, useSshHostSecretState } from "../../queries";
import { RemoteErrorLine, useRemoteAction } from "../remote/remote-panel-parts";

const sshHostInputCls = "w-full rounded border border-edge bg-base px-2 py-1 outline-none focus:border-accent";

/** 빈 칸 = 값 없음. */
const sshBlankToNull = (v: string): string | null => (v.trim() === "" ? null : v.trim());

function sshParsePort(v: string): number | null | "invalid" {
  const s = v.trim();
  if (s === "") return null;
  const n = Number(s);
  return Number.isInteger(n) && n >= 1 && n <= 65535 ? n : "invalid";
}

export function SshHostDialog({
  host,
  groups,
  onClose,
}: {
  /** 편집이면 그 호스트, 추가면 null. */
  host: SshHost | null;
  /** datalist 자동 완성용 — 이미 쓰는 그룹 이름. */
  groups: string[];
  onClose: () => void;
}) {
  const t = useMessages().ssh.hostDialog;
  const qc = useQueryClient();
  const save = useRemoteAction();
  const [label, setLabel] = useState(host?.label ?? "");
  const [address, setAddress] = useState(host?.host ?? "");
  const [port, setPort] = useState(host?.port ? String(host.port) : "");
  const [user, setUser] = useState(host?.user ?? "");
  const [identityFile, setIdentityFile] = useState(host?.identityFile ?? "");
  const [group, setGroup] = useState(host?.group ?? "");
  // 새 호스트는 첫 저장에서 id 가 생긴다 — 비밀 저장만 실패해 다시 누를 때 호스트를 또 만들지 않게 기억한다.
  const [savedId, setSavedId] = useState(host?.id ?? "");
  const [password, setPassword] = useState("");
  const [passphrase, setPassphrase] = useState("");
  const [secretError, setSecretError] = useState<string | null>(null);
  const secretState = useSshHostSecretState(savedId === "" ? null : savedId);
  const clearSecret = useRemoteAction();

  const parsedPort = sshParsePort(port);
  const canSave = label.trim() !== "" && address.trim() !== "" && parsedPort !== "invalid" && !save.busy;

  const submit = () => {
    if (!canSave) return;
    setSecretError(null);
    void save.run(async () => {
      const saved = await ipc.sshHostSave({
        id: savedId,
        label: label.trim(),
        group: sshBlankToNull(group),
        host: address.trim(),
        port: parsedPort,
        user: sshBlankToNull(user),
        identityFile: sshBlankToNull(identityFile),
        lastConnectedAtMs: host?.lastConnectedAtMs ?? null,
      });
      setSavedId(saved.id);
      await qc.invalidateQueries({ queryKey: SSH_HOSTS_KEY });
      // 입력한 칸만 보낸다 — 빈 칸은 "그대로 둔다"이지 지우기가 아니다(지우기는 [지우기] 단추).
      const failures: string[] = [];
      const pending: [SshSecretKind, string, (v: string) => void][] = [
        ["password", password, setPassword],
        ["passphrase", passphrase, setPassphrase],
      ];
      for (const [kind, value, setValue] of pending) {
        if (value === "") continue;
        try {
          await ipc.sshHostSecretSet(saved.id, kind, value);
          setValue("");
        } catch (e) {
          failures.push(errorMessage(e));
        }
      }
      await qc.invalidateQueries({ queryKey: sshHostSecretStateKey(saved.id) });
      if (failures.length > 0) {
        setSecretError(failures.join(" · "));
        return;
      }
      onClose();
    });
  };
  const clear = (kind: SshSecretKind) => {
    if (savedId === "") return;
    void clearSecret.run(async () => {
      await ipc.sshHostSecretSet(savedId, kind, null);
      await qc.invalidateQueries({ queryKey: sshHostSecretStateKey(savedId) });
    });
  };
  const secretField = (kind: SshSecretKind, value: string, setValue: (v: string) => void) => {
    const stored = kind === "password" ? secretState.data?.password : secretState.data?.passphrase;
    const inputId = `ssh-host-${kind}`;
    return (
      <div>
        <label htmlFor={inputId} className="mb-1 block font-medium">
          {kind === "password" ? t.password : t.passphrase}
        </label>
        <div className="flex gap-2">
          <input
            id={inputId}
            data-gpv={inputId}
            type="password"
            autoComplete="new-password"
            value={value}
            onChange={(e) => setValue(e.target.value)}
            onKeyDown={submitOnEnter}
            placeholder={
              stored ? t.secretStoredPlaceholder : kind === "password" ? t.passwordPlaceholder : t.passphrasePlaceholder
            }
            className={`${sshHostInputCls} min-w-0 flex-1`}
          />
          {stored && (
            <button
              type="button"
              data-gpv={`${inputId}-clear`}
              disabled={clearSecret.busy}
              onClick={() => clear(kind)}
              className="shrink-0 rounded border border-edge px-3 text-fg-muted hover:bg-raised hover:text-fg disabled:opacity-50"
            >
              {t.secretClear}
            </button>
          )}
        </div>
      </div>
    );
  };
  const submitOnEnter = (e: React.KeyboardEvent) => {
    // 한글 조합을 확정하는 Enter(WebKit 은 key 가 "Enter"로 온다)로 제출되지 않게.
    if (e.key === "Enter" && !e.nativeEvent.isComposing) submit();
  };

  const browse = async () => {
    const picked = await open({ multiple: false, directory: false, title: t.browseTitle });
    if (typeof picked === "string") setIdentityFile(picked);
  };

  return (
    // z-[52]: 팝오버 패널(z-50) 위. 확인 대화상자(z-[60])와 같은 값은 쓰지 않는다 — e2e 34 가 그 클래스로 확인창을 판별한다.
    <div className="fixed inset-0 z-[52] flex cursor-auto items-center justify-center bg-black/50 select-text" onClick={onClose}>
      <div
        data-gpv="ssh-host-dialog"
        tabIndex={-1}
        className="w-[440px] max-w-[95vw] space-y-3 rounded-lg border border-edge bg-panel p-4 text-[13px] font-normal text-fg shadow-xl outline-none"
        onClick={(e) => e.stopPropagation()}
        onKeyDown={(e) => {
          // 아래 팝오버 패널의 Esc 로 새면 패널까지 같이 닫힌다.
          if (e.key === "Escape") {
            e.stopPropagation();
            onClose();
          }
        }}
      >
        <div className="font-semibold">{host ? t.titleEdit : t.titleNew}</div>

        <label className="block">
          <span className="mb-1 block font-medium">{t.label}</span>
          <input
            autoFocus
            value={label}
            onChange={(e) => setLabel(e.target.value)}
            onKeyDown={submitOnEnter}
            placeholder={t.labelPlaceholder}
            className={sshHostInputCls}
          />
        </label>

        <div className="flex gap-2">
          <label className="min-w-0 flex-1">
            <span className="mb-1 block font-medium">{t.host}</span>
            <input
              value={address}
              onChange={(e) => setAddress(e.target.value)}
              onKeyDown={submitOnEnter}
              placeholder={t.hostPlaceholder}
              spellCheck={false}
              className={`${sshHostInputCls} font-mono text-[12px]`}
            />
          </label>
          <label className="w-20 shrink-0">
            <span className="mb-1 block font-medium">{t.port}</span>
            <input
              value={port}
              onChange={(e) => setPort(e.target.value)}
              onKeyDown={submitOnEnter}
              placeholder={t.portPlaceholder}
              inputMode="numeric"
              className={`${sshHostInputCls} font-mono text-[12px]`}
            />
          </label>
        </div>
        {parsedPort === "invalid" && <div className="text-[11px] text-warn">{t.portInvalid}</div>}

        <label className="block">
          <span className="mb-1 block font-medium">{t.user}</span>
          <input
            value={user}
            onChange={(e) => setUser(e.target.value)}
            onKeyDown={submitOnEnter}
            placeholder={t.userPlaceholder}
            spellCheck={false}
            className={sshHostInputCls}
          />
        </label>

        <div>
          <label htmlFor="ssh-host-identity-file" className="mb-1 block font-medium">
            {t.identityFile}
          </label>
          <div className="flex gap-2">
            <input
              id="ssh-host-identity-file"
              value={identityFile}
              onChange={(e) => setIdentityFile(e.target.value)}
              onKeyDown={submitOnEnter}
              placeholder={t.identityFilePlaceholder}
              spellCheck={false}
              className={`${sshHostInputCls} min-w-0 flex-1 font-mono text-[12px]`}
            />
            <button
              type="button"
              onClick={() => void browse()}
              className="shrink-0 rounded border border-edge px-3 text-fg-muted hover:bg-raised hover:text-fg"
            >
              {t.browse}
            </button>
          </div>
        </div>

        <label className="block">
          <span className="mb-1 block font-medium">{t.group}</span>
          <input
            list="ssh-host-groups"
            value={group}
            onChange={(e) => setGroup(e.target.value)}
            onKeyDown={submitOnEnter}
            placeholder={t.groupPlaceholder}
            className={sshHostInputCls}
          />
          <datalist id="ssh-host-groups">
            {groups.map((g) => (
              <option key={g} value={g} />
            ))}
          </datalist>
        </label>

        {secretField("password", password, setPassword)}
        {secretField("passphrase", passphrase, setPassphrase)}
        <div className="text-[11px] text-fg-dim">{t.secretHint}</div>
        {secretState.error && <RemoteErrorLine text={t.secretStateFailed(errorMessage(secretState.error))} />}
        {clearSecret.error && <RemoteErrorLine text={t.secretClearFailed(clearSecret.error)} />}

        {save.error && <RemoteErrorLine text={t.saveFailed(save.error)} />}
        {secretError && <RemoteErrorLine text={t.secretSaveFailed(secretError)} />}

        <div className="flex justify-end gap-2">
          <button onClick={onClose} className="rounded px-3 py-1.5 text-fg-muted hover:bg-raised">
            {t.cancel}
          </button>
          <button
            data-gpv="ssh-host-save"
            disabled={!canSave}
            onClick={submit}
            className="rounded bg-accent px-3 py-1.5 font-medium text-on-accent hover:bg-accent-hover disabled:opacity-50"
          >
            {t.save}
          </button>
        </div>
      </div>
    </div>
  );
}
