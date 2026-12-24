import { useEffect, useState } from "react";

import { useMessages } from "../../i18n/ui-language";
import { errorMessage } from "../../lib/ipc";
import { memoImageJpegFallbackUrl, memoImageUrl } from "../../lib/memo-image-pipeline";
import { parseMemoImageUrl } from "../../lib/memo-tokens";

/**
 * 메모장 MD 보기의 `<img>` — 본문의 `memo-img/<id>.png#w=320` 을 앱 데이터의 이미지로 푼다.
 * 메모 이미지가 아닌 주소는 손대지 않고 그대로 그린다. 크기 조절은 편집 화면에서만 한다.
 */
export function MemoMarkdownImage({ src, alt }: { src?: string; alt?: string }) {
  const msg = useMessages();
  const memoImage = typeof src === "string" ? parseMemoImageUrl(src) : null;
  const id = memoImage?.id ?? null;
  const [url, setUrl] = useState<string | null>(null);
  const [failure, setFailure] = useState<string | null>(null);
  const [triedJpeg, setTriedJpeg] = useState(false);
  const missing = msg.notes.memoPanel.imageMissing;

  useEffect(() => {
    if (!id) return;
    let alive = true;
    setUrl(null);
    setFailure(null);
    setTriedJpeg(false);
    memoImageUrl(id).then(
      (u) => alive && setUrl(u),
      () => alive && setFailure(missing),
    );
    return () => {
      alive = false;
    };
  }, [id]);

  if (!id) return <img src={src} alt={alt} />;
  if (failure) return <span className="text-[12px] text-fg-dim">{failure}</span>;
  if (!url)
    return <span className="text-[12px] text-fg-dim">{msg.notes.memoPanel.imageLoading}</span>;
  return (
    <img
      src={url}
      alt={alt}
      style={memoImage?.width ? { width: memoImage.width } : undefined}
      // 옛 AVIF 를 못 그리는 웹뷰(배포판 WebKitGTK) — 한 번만 JPEG 로 바꿔 받는다.
      onError={() => {
        if (triedJpeg) return setFailure(missing);
        setTriedJpeg(true);
        memoImageJpegFallbackUrl(id).then(setUrl, (e) => setFailure(errorMessage(e)));
      }}
    />
  );
}
