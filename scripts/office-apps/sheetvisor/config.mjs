// Sheetvisor = GridCraft 웹 판의 수정판. 항목의 뜻은 ../build.mjs, 규칙은 ../README.md.
import path from "node:path";
import { fileURLToPath } from "node:url";

const licence = (name) => path.join(path.dirname(fileURLToPath(import.meta.url)), "licences", name);

export default {
  package: "gridcraft",
  upstream: { name: "GridCraft", url: "https://github.com/storytold/gridcraft", sha: "fc9fd456b70041e7beced6d295085b83349c3ea3", version: "0.20.0" },
  // 수식 입력기(RaTeX)의 크레이트에는 라이선스 파일이 없고, 그 표는 KaTeX 에서 옮긴 것이다.
  noticeSections: () => [["Equations: RaTeX, KaTeX, mhchem", ["RaTeX-LICENSE.txt", "KaTeX-LICENSE.txt", "mhchem-NOTICE.txt"].map(licence)]],
  maxCompressedMB: 3.7,
};
