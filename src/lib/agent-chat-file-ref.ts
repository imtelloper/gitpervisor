// 답 속의 글이 파일 경로인가(DOCS/agent-chat-view-design.md §5) — 순수 함수. 진짜 있는 파일인지는 누를 때 Rust 가 확인한다.
import { languageOf } from "./language-map.ts";

export interface ChatFileRef {
  path: string;
  line?: number;
  column?: number;
}

/** 줄 표시 — `:12` · `:12:5` · `:12-20` · `#L12` · `#L12-L20`. */
const LINE_RE = /(?::(\d+)(?::(\d+))?(?:-\d+)?|#L(\d+)(?:-L?\d+)?)$/;

/** 폴더 없이 이름만 적은 것 가운데 파일로 볼 이름 — 나머지는 `state.items` · `.map` 과 못 가린다. */
const BARE_NAME_RE = /\.(?:txt|png|jpe?g|gif|webp|pdf|csv|lock)$|^\.(?:env|git[a-z]+|[a-z]+rc|[a-z]+ignore|editorconfig)$/i;

/** 좁은 칸에서는 끝(파일 이름)이 잘리면 쓸모가 없다 — 앞을 줄인다. */
export const shortChatPath = (path: string) => path.replace(/^.*[\\/](?=(?:[^\\/]+[\\/]){2}[^\\/]+$)/, "…/");

/** 경로로 보이면 경로와 줄. 명령(`npm run build`) · 속성(`state.items`) · 주소는 null. */
export function parseChatFileRef(text: string): ChatFileRef | null {
  const raw = text.trim();
  if (!raw || raw.length > 300 || /[\n<>|\x22?*\x60$(){};=]/.test(raw) || /^[a-z][a-z0-9+.-]+:\/\//i.test(raw)) return null;
  const mark = LINE_RE.exec(raw);
  const path = mark ? raw.slice(0, mark.index) : raw;
  const parts = path.split(/[\\/]/);
  // `node src/a.ts` 는 명령이다 — 빈칸은 첫 폴더 뒤의 이름에서만 받는다(`src/한글 이름.txt`).
  if (/\s/.test(parts[0])) return null;
  const name = parts[parts.length - 1];
  if (!/^.+\.(?=[^.]*[a-z])[a-z0-9_]{1,12}$/i.test(name) && !name.startsWith(".")) return null;
  if (name === "." || name === "..") return null;
  if (parts.length === 1 && languageOf(name) === "plaintext" && !BARE_NAME_RE.test(name)) return null;
  const line = Number(mark?.[1] ?? mark?.[3]) || undefined;
  return { path, line, column: Number(mark?.[2]) || undefined };
}
