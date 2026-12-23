// Wordvisor = WordCraft 웹 판의 수정판. 항목의 뜻은 ../build.mjs, 규칙은 ../README.md.
import path from "node:path";
import { fileURLToPath } from "node:url";

const licence = (name) => path.join(path.dirname(fileURLToPath(import.meta.url)), "licences", name);

export default {
  package: "wordcraft",
  upstream: { name: "WordCraft", url: "https://github.com/storytold/wordcraft", sha: "261c6192c03d90fe6de6ca2ccd4beae37f865159", version: "0.21.0" },
  // 문서 읽기 · 쓰기(craft-docx 등)를 고친 사본. patches/0008 이 Cargo.toml [patch] 로 ../craft-libs-wordvisor 를 가리킨다.
  craftLibs: "21804e1e7e523b7d17d6ad6b80d401eee3e14320",
  i18nRev: "02f5956811881daad9ea25c87501671b1e140a97",
  // 영어(미국) 맞춤법 · 하이픈 넣기만 싣는다. 사전은 SCOWL(자체 허용형 라이선스, 접사 파일은 Ispell BSD), 하이픈 패턴은 CC0, 나머지는
  // craft-i18n 것이다(craft-i18n ATTRIBUTION.md). 다른 언어 사전은 라이선스가 섞여 있어 넣지 않는다.
  languageData: [
    "en-us/spelling.aff", "en-us/spelling.dic", "en-us/LICENCE-SCOWL.txt",
    "en-us/hyphenation.pat", "en-us/en-variants.txt", "en-us/en-extra.txt",
  ],
  // craft-proof 의 build.rs 는 1 이면 영어 네 갈래와 다섯 언어의 사전이 다 있어야 통과한다 — 위 목록만 싣는 빌드라 끈다.
  // 한국어 카탈로그가 들어갔는지는 PROVENANCE.md 의 화면 확인으로 본다.
  i18nRequired: false,
  // 코드가 아닌 것(화면 글꼴 · 아이콘 · 맞춤법 사전)의 라이선스와 jpeg-encoder(IJG)가 요구하는 문장.
  noticeSections: () => [
    ["Interface font: Inter (subset)", [licence("Inter-OFL.txt")]],
    ["Interface icons: Phosphor, Lucide, Tabler, IBM Carbon, emoji-icon-font", ["Phosphor", "Lucide", "Tabler", "Carbon", "emoji-icon-font"].map((n) => licence(`${n}-LICENSE.txt`))],
    ["English spelling dictionary: SCOWL", [licence("SCOWL-LICENCE.txt")]],
    ["JPEG encoder: Independent JPEG Group", [licence("IJG-NOTICE.txt")]],
  ],
  // craft-libs 의 내장 테마 이름과, 맞춤법 낱말 목록의 한 줄. 이 앱에는 테마 이름을 보여 주는 화면이 없다.
  knownMarks: [/artcraft(?=\{\s*"schema": "craft-design-theme")/, /"id": "craft\.artcraft",\s*"name": "ArtCraft"/, /craft\.artcraft/g, /\bartcraft(?=\nautocomplete\n)/],
  maxCompressedMB: 11.0,
};
