// ERD 설정 모달 — nexus SettingsModal 이식. 제목·설명·태그·시작 뷰·표시 항목·캔버스 크기·썸네일.

import { useEffect, useRef, useState } from "react";
import { Camera, ImageOff, Upload, X } from "lucide-react";
import type { ErdProject, ErdProjectPatch } from "../../../lib/erd-types";
import { errorMessage } from "../../../lib/ipc";
import { useMessages } from "../../../i18n/ui-language";

type Props = {
  settings: ErdProject;
  onClose: () => void;
  onSave: (patch: ErdProjectPatch) => Promise<void>;
  /** 캡처해 저장한 썸네일 data URL 을 돌려준다. 실패는 던진다(메시지 = 화면 문구). */
  onCaptureThumbnail: () => Promise<string>;
  onUploadFile: (file: File) => Promise<string>;
  onRemoveThumbnail: () => Promise<void>;
};

export default function SettingsModal({ settings, onClose, onSave, onCaptureThumbnail, onUploadFile, onRemoveThumbnail }: Props) {
  const msg = useMessages().erdEditor.settings;
  const [s, setS] = useState<ErdProject>(settings);
  const [thumbBusy, setThumbBusy] = useState(false);
  const [thumbErr, setThumbErr] = useState<string | null>(null);
  const fileRef = useRef<HTMLInputElement>(null);

  // 외부 설정이 바뀌면 렌더 중에 로컬 폼 상태를 맞춘다.
  const [prevSettings, setPrevSettings] = useState(settings);
  if (prevSettings !== settings) {
    setPrevSettings(settings);
    setS(settings);
  }

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);

  const update = <K extends keyof ErdProject>(key: K, value: ErdProject[K]) => setS((prev) => ({ ...prev, [key]: value }));

  const submit = async (e: React.FormEvent) => {
    e.preventDefault();
    await onSave({
      name: s.name,
      description: s.description || null,
      tag: s.tag || null,
      viewMode: s.viewMode,
      canvasWidth: s.canvasWidth,
      canvasHeight: s.canvasHeight,
      displayDomain: s.displayDomain,
      displayType: s.displayType,
      displayNull: s.displayNull,
      displayDefault: s.displayDefault,
      displayComment: s.displayComment,
    });
    onClose();
  };

  const runThumb = async (fn: () => Promise<string | null>) => {
    setThumbErr(null);
    setThumbBusy(true);
    try {
      const thumbnail = await fn();
      setS((prev) => ({ ...prev, thumbnail }));
    } catch (err) {
      setThumbErr(errorMessage(err));
    } finally {
      setThumbBusy(false);
    }
  };

  const onFileChange = (e: React.ChangeEvent<HTMLInputElement>) => {
    const file = e.target.files?.[0];
    e.currentTarget.value = "";
    if (file) void runThumb(() => onUploadFile(file));
  };

  return (
    <div className="erdEditor__settingsBackdrop" onMouseDown={(e) => e.target === e.currentTarget && onClose()}>
      <form className="erdEditor__settings" onSubmit={(e) => void submit(e)} aria-modal="true" role="dialog">
        <header className="erdEditor__settingsHeader">
          <h2 className="erdEditor__settingsTitle">{msg.title}</h2>
          <button type="button" className="erdEditor__settingsClose" onClick={onClose} aria-label={msg.close}>
            <X size={18} />
          </button>
        </header>

        <div className="erdEditor__settingsBody">
          <div className="erdEditor__settingsForm">
            <Row label={msg.name}>
              <input value={s.name} onChange={(e) => update("name", e.target.value)} maxLength={80} required />
            </Row>

            <Row label={msg.description}>
              <input
                value={s.description ?? ""}
                onChange={(e) => update("description", e.target.value)}
                placeholder={msg.description}
                maxLength={500}
              />
            </Row>

            <Row label={msg.tag}>
              <input value={s.tag ?? ""} onChange={(e) => update("tag", e.target.value)} placeholder={msg.tag} maxLength={60} />
            </Row>

            <Row label={msg.viewMode}>
              <div className="erdEditor__radios">
                {(
                  [
                    ["BOTH", msg.viewBoth],
                    ["LOGICAL", msg.viewLogical],
                    ["PHYSICAL", msg.viewPhysical],
                  ] as const
                ).map(([v, label]) => (
                  <label key={v} className="erdEditor__radio">
                    <input type="radio" name="viewMode" checked={s.viewMode === v} onChange={() => update("viewMode", v)} />
                    <span>{label}</span>
                  </label>
                ))}
              </div>
            </Row>

            <Row label={msg.display}>
              <div className="erdEditor__checks">
                <DisplayCheck label={msg.displayDomain} v={s.displayDomain} onChange={(v) => update("displayDomain", v)} />
                <DisplayCheck label={msg.displayType} v={s.displayType} onChange={(v) => update("displayType", v)} />
                <DisplayCheck label={msg.displayNull} v={s.displayNull} onChange={(v) => update("displayNull", v)} />
                <DisplayCheck label={msg.displayDefault} v={s.displayDefault} onChange={(v) => update("displayDefault", v)} />
                <DisplayCheck label={msg.displayComment} v={s.displayComment} onChange={(v) => update("displayComment", v)} />
              </div>
            </Row>

            <Row label={msg.canvasSize}>
              <div className="erdEditor__size">
                <input
                  type="number"
                  min={800}
                  max={50000}
                  step={100}
                  value={s.canvasWidth}
                  onChange={(e) => update("canvasWidth", Math.round(Number(e.target.value)) || 0)}
                />
                <span className="erdEditor__sizeX">×</span>
                <input
                  type="number"
                  min={600}
                  max={50000}
                  step={100}
                  value={s.canvasHeight}
                  // Rust 는 i64 로 받는다 — 소수를 넣으면 역직렬화가 통째로 실패한다.
                  onChange={(e) => update("canvasHeight", Math.round(Number(e.target.value)) || 0)}
                />
              </div>
            </Row>
          </div>

          <aside className="erdEditor__settingsThumb">
            <div className="erdEditor__settingsThumbLabel">{msg.thumbnail}</div>
            <div className="erdEditor__settingsThumbPreview">
              {s.thumbnail ? (
                <img src={s.thumbnail} alt="" />
              ) : (
                <div className="erdEditor__settingsThumbEmpty">
                  <ImageOff size={28} />
                  {msg.noImage}
                </div>
              )}
            </div>
            <div className="erdEditor__settingsThumbActions">
              <button type="button" className="erdEditor__thumbBtn" onClick={() => fileRef.current?.click()} disabled={thumbBusy}>
                <Upload size={13} /> {msg.upload}
              </button>
              <button type="button" className="erdEditor__thumbBtn" onClick={() => void runThumb(onCaptureThumbnail)} disabled={thumbBusy}>
                <Camera size={13} /> {msg.capture}
              </button>
              {s.thumbnail && (
                <button
                  type="button"
                  className="erdEditor__thumbBtnGhost"
                  onClick={() => void runThumb(() => onRemoveThumbnail().then(() => null))}
                  disabled={thumbBusy}
                >
                  {msg.remove}
                </button>
              )}
              {thumbErr && <div className="erdEditor__thumbErr">{thumbErr}</div>}
              <input ref={fileRef} type="file" accept="image/png,image/webp,image/jpeg" onChange={onFileChange} style={{ display: "none" }} />
            </div>
          </aside>
        </div>

        <footer className="erdEditor__settingsFooter">
          <button type="button" className="erdEditor__btn" onClick={onClose}>
            {msg.cancel}
          </button>
          <button type="submit" className="erdEditor__btn erdEditor__btn--primary" disabled={!s.name.trim()}>
            {msg.save}
          </button>
        </footer>
      </form>
    </div>
  );
}

function Row({ label, children }: { label: string; children: React.ReactNode }) {
  return (
    <div className="erdEditor__settingsRow">
      <div className="erdEditor__settingsRowLabel">{label}</div>
      <div className="erdEditor__settingsRowValue">{children}</div>
    </div>
  );
}

function DisplayCheck({ label, v, onChange }: { label: string; v: boolean; onChange: (v: boolean) => void }) {
  return (
    <label className="erdEditor__checkLabel">
      <input type="checkbox" checked={v} onChange={(e) => onChange(e.target.checked)} />
      <span>{label}</span>
    </label>
  );
}
