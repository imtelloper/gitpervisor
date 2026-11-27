// 내보내기 모달 — nexus ExportModal 이식. DDL(4방언)·JSON(백업)·PNG. 다운로드 대신 Rust 저장 대화상자(erdExportSave).

import { useEffect, useMemo, useState } from "react";
import { X } from "lucide-react";
import type { ErdProjectFull } from "../../../lib/erd-types";
import { generateDdl, type SqlDialect } from "../../../lib/erd/ddl";
import { generateJsonExport } from "../../../lib/erd/jsonExport";
import { errorMessage, ipc } from "../../../lib/ipc";
import { useUi } from "../../../stores/ui";
import { useMessages } from "../../../i18n/ui-language";

type Format = "ddl" | "json" | "png";

// 제품 이름이라 번역하지 않는다.
const DIALECT_LABEL: Record<SqlDialect, string> = {
  mysql: "MySQL",
  postgres: "PostgreSQL",
  oracle: "Oracle",
  mssql: "SQL Server",
};
const DIALECTS: SqlDialect[] = ["mysql", "postgres", "oracle", "mssql"];

/** 파일명 금지 문자(Windows 기준 — 세 OS 공통으로 안전)를 `_` 로. 빈 이름은 "erd". */
export function erdFileBaseName(name: string): string {
  // `"` 를 \x22 로 쓴다 — 맨 따옴표는 소스 가드(e2e 66)의 주석 제거기가 문자열 시작으로 읽는다.
  return name.trim().replace(/[\\/:*?\x22<>|]/g, "_") || "erd";
}

type Props = {
  project: ErdProjectFull;
  /** 현재 캔버스를 PNG data URL 로 캡처. 실패는 던진다. */
  onCapturePng: () => Promise<string>;
  onClose: () => void;
};

export default function ExportModal({ project, onCapturePng, onClose }: Props) {
  const msg = useMessages().erdEditor.export;
  const [format, setFormat] = useState<Format>("ddl");
  const [dialect, setDialect] = useState<SqlDialect>("mysql");
  const [error, setError] = useState<string | null>(null);
  const [copied, setCopied] = useState(false);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);

  // DDL/JSON 은 즉시 생성한다.
  const text = useMemo(() => {
    if (format === "ddl") return generateDdl(project, dialect);
    if (format === "json") return generateJsonExport(project);
    return "";
  }, [project, format, dialect]);

  const baseName = erdFileBaseName(project.name);
  const filename = format === "json" ? `${baseName}.json` : format === "png" ? `${baseName}.png` : `${baseName}.sql`;

  const onCopy = async () => {
    try {
      await navigator.clipboard.writeText(text);
      setCopied(true);
      setTimeout(() => setCopied(false), 1500);
    } catch (e) {
      setError(msg.copyFailed(errorMessage(e)));
    }
  };

  const onSaveFile = async () => {
    setError(null);
    setBusy(true);
    try {
      let payload: { kind: "text"; text: string } | { kind: "png"; base64: string };
      if (format === "png") {
        let dataUrl: string;
        try {
          dataUrl = await onCapturePng();
        } catch (e) {
          setError(msg.captureFailed(errorMessage(e)));
          return;
        }
        payload = { kind: "png", base64: dataUrl.slice(dataUrl.indexOf(",") + 1) };
      } else {
        payload = { kind: "text", text };
      }
      const path = await ipc.erdExportSave(filename, payload);
      if (path) useUi.getState().pushToast("success", msg.savedTo(path));
    } catch (e) {
      setError(msg.saveFailed(errorMessage(e)));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="erdEditor__settingsBackdrop" onMouseDown={(e) => e.target === e.currentTarget && onClose()}>
      <div className="erdEditor__export" aria-modal="true" role="dialog">
        <header className="erdEditor__settingsHeader">
          <h2 className="erdEditor__settingsTitle">{msg.title}</h2>
          <button type="button" className="erdEditor__settingsClose" onClick={onClose} aria-label={msg.close}>
            <X size={18} />
          </button>
        </header>

        <div className="erdEditor__exportControls">
          <div className="erdEditor__exportSeg">
            <span className="erdEditor__exportSegLabel">{msg.format}</span>
            <div className="erdEditor__radios">
              {(
                [
                  ["ddl", msg.ddl],
                  ["json", msg.json],
                  ["png", msg.png],
                ] as const
              ).map(([f, label]) => (
                <label key={f} className="erdEditor__radio">
                  <input type="radio" name="exp-fmt" checked={format === f} onChange={() => setFormat(f)} />
                  <span>{label}</span>
                </label>
              ))}
            </div>
          </div>

          {format === "ddl" && (
            <div className="erdEditor__exportSeg">
              <span className="erdEditor__exportSegLabel">{msg.dialect}</span>
              <div className="erdEditor__radios">
                {DIALECTS.map((d) => (
                  <label key={d} className="erdEditor__radio">
                    <input type="radio" name="exp-dialect" checked={dialect === d} onChange={() => setDialect(d)} />
                    <span>{DIALECT_LABEL[d]}</span>
                  </label>
                ))}
              </div>
            </div>
          )}
        </div>

        <div className="erdEditor__exportPreviewWrap">
          {error && <div className="erdEditor__exportError">{error}</div>}
          {!error && format === "png" && (
            <div className="erdEditor__exportLoading">
              {msg.pngHint1}
              <br />
              {msg.pngHint2}
            </div>
          )}
          {!error && format !== "png" && (
            <textarea
              className="erdEditor__exportPreview"
              readOnly
              value={text}
              spellCheck={false}
              onFocus={(e) => e.currentTarget.select()}
            />
          )}
        </div>

        <footer className="erdEditor__settingsFooter">
          <button type="button" className="erdEditor__btn" onClick={onClose}>
            {msg.close}
          </button>
          {format !== "png" && (
            <button type="button" className="erdEditor__btn" onClick={() => void onCopy()} disabled={!text}>
              {copied ? msg.copied : msg.copy}
            </button>
          )}
          <button
            type="button"
            className="erdEditor__btn erdEditor__btn--primary"
            onClick={() => void onSaveFile()}
            disabled={busy || (format !== "png" && !text)}
          >
            {busy ? msg.generating : msg.save(filename)}
          </button>
        </footer>
      </div>
    </div>
  );
}
