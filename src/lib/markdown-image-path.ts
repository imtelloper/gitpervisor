/**
 * 마크다운 `![](…)` 의 주소를 **문서가 있는 폴더 기준**의 프로젝트 상대경로로 푼다. `/` 로 시작하면 프로젝트 루트 기준이다(GitHub 와 같다).
 * 웹 주소 · data URL 처럼 파일이 아닌 것과 프로젝트 밖으로 나가는 경로는 null — 부르는 쪽이 원래 주소를 그대로 그린다.
 */
export function resolveMarkdownImagePath(docPath: string, src: string): string | null {
  if (!src || /^[a-z][a-z0-9+.-]*:/i.test(src) || src.startsWith("//")) return null;
  let rel = src.replace(/[?#].*$/s, "");
  try {
    // 렌더러가 한글 · 공백을 %XX 로 바꿔 넘긴다 — 디스크의 이름으로 되돌린다.
    rel = decodeURIComponent(rel);
  } catch {
    // 이름에 `%` 가 그대로 든 파일(`50%ab.png`)이다 — 받은 글자가 곧 이름이다.
  }
  rel = rel.replace(/\\/g, "/");
  if (!rel) return null;
  const parts = rel.startsWith("/") ? [] : docPath.split("/").slice(0, -1);
  for (const seg of rel.split("/")) {
    if (seg === "" || seg === ".") continue;
    if (seg !== "..") parts.push(seg);
    else if (parts.pop() === undefined) return null;
  }
  return parts.join("/") || null;
}
