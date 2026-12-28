import { useMessages } from "../../i18n/ui-language";
import { errorMessage } from "../../lib/ipc";
import { resolveMarkdownImagePath } from "../../lib/markdown-image-path";
import { useFileImage } from "../../queries";

/**
 * 파일 뷰어로 연 마크다운의 `<img>` — 상대경로를 문서 폴더 기준으로 풀어 프로젝트 파일을 읽어 그린다.
 * 웹뷰에 그대로 맡기면 앱 주소(`http://tauri.localhost/images/…`) 기준으로 풀려 늘 깨진다.
 */
export function MarkdownFileImage({
  projectId,
  docPath,
  src,
  alt,
  title,
}: {
  projectId: string;
  docPath: string;
  src?: string;
  alt?: string;
  title?: string;
}) {
  const msg = useMessages();
  const path = src ? resolveMarkdownImagePath(docPath, src) : null;
  const { data, error } = useFileImage(projectId, path);

  if (!path) return <img src={src} alt={alt} title={title} />;
  if (error)
    return (
      <span className="text-[12px] text-fg-dim" title={errorMessage(error)}>
        {msg.git.imageView.loadFailed} — {path}
      </span>
    );
  if (!data) return <span className="text-[12px] text-fg-dim">{msg.git.imageView.loading}</span>;
  return <img src={`data:${data.mime};base64,${data.base64}`} alt={alt} title={title} />;
}
