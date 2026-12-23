// Deckvisor = DeckCraft 웹 판의 수정판. 항목의 뜻은 ../build.mjs, 규칙은 ../README.md.
// 릴리스 태그가 아니라 main 커밋이다 — v0.20.0 에는 번역 기능이 없다(craft-i18n 을 읽는 코드가 그 뒤에 들어왔다).
import path from "node:path";
import { fileURLToPath } from "node:url";

const licence = (name) => path.join(path.dirname(fileURLToPath(import.meta.url)), "licences", name);

export default {
  package: "deckcraft",
  upstream: { name: "DeckCraft", url: "https://github.com/storytold/deckcraft", sha: "54bbcbda07f9a925abf4132643c55130adb1a9aa", version: "0.20.0+main.20261222" },
  // .pptx 읽기 · 쓰기(craft-pptx · craft-drawingml)를 고친다. Cargo.lock 이 가리키는 커밋이다.
  craftLibs: "c7f3ca30aba60683533097983e3a3a18eace6348",
  i18nRev: "e388c15f1b3a5f0c4b6a8f7a9f1a2024f7aca832",
  // craft-libs 의 내장 테마 하나가 이 이름을 쓴다. Deckvisor 에는 테마를 고르는 화면이 없어 보이지 않는다.
  knownMarks: [/artcraft(?=\{\s*"schema": "craft-design-theme")/, /"id": "craft\.artcraft",\s*"name": "ArtCraft"/, /craft\.artcraft/g],
  noticeSections: () => [["Icons: Lucide, Phosphor, Carbon, Tabler", ["icons-NOTICE.txt", "lucide-LICENSE.txt", "phosphor-LICENSE.txt", "carbon-LICENSE.txt", "tabler-LICENSE.txt"].map(licence)]],
  maxCompressedMB: 6.2,
};
