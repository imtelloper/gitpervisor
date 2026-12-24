// 오픈소스 고지 파일(src-tauri/resources/THIRD_PARTY_NOTICES.txt) 생성 — 설치본에 함께 싣는다(tauri.conf.json resources).
//
// 왜: MIT · Apache · BSD 등은 바이너리로 배포할 때 원저작자의 저작권 · 라이선스 문구를 함께 넣으라고 요구한다. 2026-12-15 까지
// 고지 파일이 아예 없었다(사용자 지시: 라이선스 문제는 무조건 피한다 — CLAUDE.md 「라이선스」).
//
// 무엇을 담나(= 실제로 배포물에 들어가는 것만):
//   - Rust: 워크스페이스 전체(메인 앱 + 원격 exe 둘)의 **일반** 의존성. 빌드 전용 의존성은 빼되 C 소스를 통째로 싣는 `*-src`
//     (openssl-src) 는 넣는다 — 그 C 코드가 바이너리에 정적으로 들어간다. 플랫폼을 거르지 않는다(세 OS 의 합집합 — 어느 OS 에서
//     만들어도 같은 파일이 나온다).
//   - npm: `npm run build`(vite) 가 **번들에 실제로 넣은** 패키지(vite.config.ts 의 gpvBundledPackages 가 적는 목록). package.json
//     의 dependencies 를 그대로 쓰면 esbuild · lightningcss 같은 빌드 도구까지 섞인다.
//   - 번들 바이너리 · 글꼴 · 색 배합: 패키지 메타데이터에 안 드러나는 것(ConPTY · WebView2Loader · 편집기 아이콘 글꼴 · 테마 색값)은 손으로 적는다.
//   - 별도 창 편집기(메인 exe 옆에 싣는 별도 실행 파일 — Figvisor · Filmvisor · Pdfvisor): 각각의 scripts/<이름>-native/build.mjs 가 만든
//     <이름>-NOTICES.txt 를 파일 끝에 한 절씩 그대로 붙인다. 그 파일은 커밋 대상이라 없으면 멈춘다.
//   - 오피스 도구(함께 싣는 WASM — GridCraft · WordCraft · DeckCraft 수정판): scripts/office-apps/build.mjs --notices 가 만든
//     OFFICE-APPS-NOTICES.txt 를 같은 방식으로 붙인다.
// 앱이 실행 중에 사용자 요청으로 받아 오는 것(ffmpeg · whisper.cpp · llama.cpp · LSP · node)은 그쪽 배포처에서 직접 받으므로 여기
// 없다 — 대신 파일 머리에 그 사실을 적는다.
//
// 라이선스 문구는 패키지 폴더(와 그 한 단계 아래 — 번들된 C 라이브러리 자리)의 LICENSE · COPYING · NOTICE 파일에서 읽는다.
// 파일이 없는 패키지는 SPDX 식별자로 표준 문구를 붙인다(MIT 는 저작자 줄을 Cargo/npm 메타데이터에서).
//
// 사용: node scripts/third-party-notices.mjs        (npm run build 가 vite 다음에 부른다)
//       node scripts/third-party-notices.mjs --list (분류 요약만 출력, 파일은 안 쓴다)
import { execFileSync } from "node:child_process";
import { existsSync, readdirSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const REPO = join(dirname(fileURLToPath(import.meta.url)), "..");
const OUT = join(REPO, "src-tauri", "resources", "THIRD_PARTY_NOTICES.txt");
const BUNDLED_NPM = join(REPO, "node_modules", ".gpv", "bundled-packages.json");
const BUNDLED_EDITORS = [
  { name: "Figvisor", what: "the design tool", whatKo: "디자인 도구", upstream: "FigCraft", notices: "scripts/figvisor-native/FIGVISOR-NOTICES.txt" },
  { name: "Filmvisor", what: "the video editor", whatKo: "영상 편집기", upstream: "FilmCraft", notices: "scripts/filmvisor-native/FILMVISOR-NOTICES.txt" },
  { name: "Pdfvisor", what: "the PDF editor", whatKo: "PDF 편집기", upstream: "PdfCraft", notices: "scripts/pdfvisor-native/PDFVISOR-NOTICES.txt" },
];
const OFFICE_APPS_NOTICES = join(REPO, "scripts", "office-apps", "OFFICE-APPS-NOTICES.txt");
const LICENSE_FILE = /^(licen[cs]e|copying|notice|copyright|unlicense|third-?party-?notices)([-._].*)?$/i;
// tailwindcss 는 import 되는 모듈이 아니지만 빌드한 CSS 에 그 코드(preflight)가 그대로 들어간다.
const NPM_BUILD_OUTPUT = ["node_modules/tailwindcss"];
// react-icons 는 세트마다 라이선스가 다르다(Font Awesome · Game Icons 는 CC BY — 출처 표기 의무). 쓰는 세트만 여기 적고, 목록에
// 없는 세트를 import 하면 이 스크립트가 멈춘다 — 새 세트를 쓰기 전에 라이선스를 보고 여기 더하라(node_modules/react-icons/README.md 표).
const REACT_ICON_SETS = {
  di: { name: "Devicons", license: "MIT", url: "https://vorillaz.github.io/devicons/" },
  si: { name: "Simple Icons", license: "CC0-1.0", url: "https://simpleicons.org/" },
  tb: { name: "Tabler Icons", license: "MIT", url: "https://github.com/tabler/tabler-icons" },
};

function cargoBin() {
  const local = join(homedir(), ".cargo", "bin", process.platform === "win32" ? "cargo.exe" : "cargo");
  return existsSync(local) ? local : "cargo";
}

function licenseTexts(dir) {
  const out = [];
  const scan = (d, depth) => {
    let names;
    try {
      names = readdirSync(d).sort();
    } catch {
      return; // 읽을 수 없는 폴더(권한) — 그 아래 라이선스는 SPDX 표준 문구로 메운다
    }
    for (const n of names) {
      const p = join(d, n);
      let st;
      try {
        st = statSync(p);
      } catch {
        continue; // 깨진 링크
      }
      if (st.isFile() && LICENSE_FILE.test(n) && st.size < 200_000) {
        out.push({ file: depth ? `${d.slice(dir.length + 1).replaceAll("\\", "/")}/${n}` : n, text: normalize(readFileSync(p, "utf8")) });
      } else if (st.isDirectory() && depth === 0 && !["node_modules", "target", ".git", "tests", "test", "benches", "examples"].includes(n)) {
        scan(p, 1);
      }
    }
  };
  scan(dir, 0);
  return out.filter((t) => t.text);
}

const normalize = (s) => s.replace(/\r\n?/g, "\n").replace(/[ \t]+$/gm, "").trim();

function rustPackages() {
  const raw = execFileSync(cargoBin(), ["metadata", "--format-version", "1", "--locked"], {
    cwd: join(REPO, "src-tauri"),
    maxBuffer: 512 * 1024 * 1024,
    encoding: "utf8",
  });
  const meta = JSON.parse(raw);
  const pkgs = new Map(meta.packages.map((p) => [p.id, p]));
  const nodes = new Map(meta.resolve.nodes.map((n) => [n.id, n]));
  const members = new Set(meta.workspace_members);
  const seen = new Set();
  const stack = [...members];
  while (stack.length) {
    const id = stack.pop();
    if (seen.has(id)) continue;
    seen.add(id);
    for (const d of nodes.get(id).deps) {
      const normal = d.dep_kinds.some((k) => k.kind === null);
      const bundledSource = d.dep_kinds.some((k) => k.kind === "build") && pkgs.get(d.pkg).name.endsWith("-src");
      if (normal || bundledSource) stack.push(d.pkg);
    }
  }
  return [...seen]
    .filter((id) => !members.has(id))
    .map((id) => pkgs.get(id))
    .map((p) => ({
      kind: "Rust",
      name: p.name,
      version: p.version,
      license: p.license || (p.license_file ? `(파일: ${p.license_file})` : "UNKNOWN"),
      url: p.repository || p.homepage || `https://crates.io/crates/${p.name}`,
      authors: p.authors || [],
      texts: licenseTexts(dirname(p.manifest_path)),
    }));
}

function npmPackages() {
  if (!existsSync(BUNDLED_NPM)) {
    throw new Error(`${BUNDLED_NPM} 이 없습니다 — vite build 가 먼저 돌아야 합니다(npm run build).`);
  }
  const list = [...new Set([...JSON.parse(readFileSync(BUNDLED_NPM, "utf8")), ...NPM_BUILD_OUTPUT])].sort();
  return list.map((dir) => {
    const pj = JSON.parse(readFileSync(join(REPO, dir, "package.json"), "utf8"));
    const repo = typeof pj.repository === "string" ? pj.repository : pj.repository?.url;
    const author = typeof pj.author === "string" ? pj.author : pj.author?.name;
    return {
      kind: "npm",
      name: pj.name,
      version: pj.version,
      license: (typeof pj.license === "string" ? pj.license : pj.license?.type) || "UNKNOWN",
      url: (repo || pj.homepage || `https://www.npmjs.com/package/${pj.name}`).replace(/^git\+/, ""),
      authors: author ? [author] : [],
      // scripts/copy-pdfjs-assets.mjs 가 LiberationSans 를 빼고 복사한다 — 싣지 않는 글꼴의 문구는 고지에 넣지 않는다.
      texts: licenseTexts(join(REPO, dir)).filter((t) => t.file !== "standard_fonts/LICENSE_LIBERATION"),
    };
  });
}

/** src 가 import 하는 react-icons 세트 — 각 세트를 별도 구성 요소로 적는다(라이선스 문구는 세트 원문 링크로). */
function reactIconSets() {
  const used = new Set();
  const walk = (d) => {
    for (const n of readdirSync(d)) {
      const p = join(d, n);
      if (statSync(p).isDirectory()) walk(p);
      else if (/\.(ts|tsx)$/.test(n)) for (const m of readFileSync(p, "utf8").matchAll(/["']react-icons\/(\w+)["']/g)) used.add(m[1]);
    }
  };
  walk(join(REPO, "src"));
  const unknown = [...used].filter((k) => !REACT_ICON_SETS[k]);
  if (unknown.length) {
    throw new Error(`react-icons 세트 ${unknown.join(", ")} 의 라이선스가 확인되지 않았습니다 — README 표를 보고 REACT_ICON_SETS 에 더하세요(CC BY 계열은 쓰지 않는다).`);
  }
  return [...used].sort().map((k) => {
    const s = REACT_ICON_SETS[k];
    return { kind: "icons (react-icons)", name: s.name, version: `react-icons/${k}`, license: s.license, url: s.url, authors: [], texts: [] };
  });
}

function bundledBinaries() {
  return [
    {
      kind: "binary (Windows)",
      name: "Microsoft Terminal ConPTY (OpenConsole.exe, conpty.dll)",
      version: "1.24.260710001",
      license: "MIT",
      url: "https://github.com/microsoft/terminal",
      authors: ["Microsoft Corporation"],
      texts: [{ file: "LICENSE.txt", text: normalize(readFileSync(join(REPO, "src-tauri", "resources", "conpty", "LICENSE.txt"), "utf8")) }],
    },
    {
      // 정적 링크된다. webview2-com-sys 크레이트는 자기 라이선스(MIT)만 적고 이 lib 의 문구를 싣지 않는다 — 크레이트를 올리면
      // CHANGELOG 의 SDK 판을 보고 여기도 맞춘다.
      kind: "binary (Windows)",
      name: "Microsoft Edge WebView2 SDK (WebView2LoaderStatic.lib)",
      version: "1.0.3650.58",
      license: "BSD-3-Clause",
      url: "https://www.nuget.org/packages/Microsoft.Web.WebView2",
      authors: ["Microsoft Corporation"],
      texts: [{ file: "LICENSE.txt", text: WEBVIEW2_LICENSE }],
    },
    {
      // Monaco 가 싣는 codicon.ttf(그림이 CC BY 4.0) 대신 싣는 글꼴이다. 판은 scripts/make-editor-icons.py 의 TABLER_VERSION.
      kind: "icon font",
      name: "Tabler Icons (editor-icons.ttf)",
      version: "3.61.0",
      license: "MIT",
      url: "https://github.com/tabler/tabler-icons",
      authors: ["Paweł Kuna"],
      texts: [{ file: "LICENSE", text: normalize(readFileSync(join(REPO, "src", "assets", "fonts", "editor-icons.LICENSE.txt"), "utf8")) }],
    },
  ];
}

/** 앱 테마 · 터미널 색 배합(src/lib/themes.ts · term-color-schemes.ts · styles.css)이 색값을 가져온 원본. 저작권 줄은 원본 저장소의 것 그대로다. */
function colorSchemes() {
  return [
    ["Dracula", "https://github.com/dracula/dracula-theme", "Copyright (c) 2023 Dracula Theme"],
    // 원본 저장소에 LICENSE 파일이 없다 — README 가 MIT/X11, package.json 이 MIT 와 만든 사람을 적는다. 연도 표기도 없다.
    ["Gruvbox", "https://github.com/morhetz/gruvbox", "Copyright (c) Pavel Pertsev"],
    ["Nord", "https://github.com/nordtheme/nord", "Copyright (c) 2016-present Sven Greb <development@svengreb.de> (https://www.svengreb.de)"],
    ["One Dark", "https://github.com/atom/one-dark-syntax", "Copyright (c) 2016 GitHub Inc."],
    ["Solarized", "https://github.com/altercation/solarized", "Copyright (c) 2011 Ethan Schoonover"],
    ["Tokyo Night", "https://github.com/tokyo-night/tokyo-night-vscode-theme", "Copyright (c) 2018-present Enkia"],
  ].map(([name, url, copyright]) => ({
    kind: "color scheme",
    name,
    version: "palette",
    license: "MIT",
    url,
    authors: [],
    texts: [{ file: "LICENSE", text: `MIT License\n\n${copyright}\n\n${MIT_BODY}` }],
  })).concat([
    {
      kind: "color scheme",
      // 다크 · 라이트 테마의 편집기 구문색(src/components/diff/monaco-setup.ts).
      name: "IntelliJ Platform (editor syntax colors of the Dark and Light themes)",
      version: "palette",
      license: "Apache-2.0",
      url: "https://github.com/JetBrains/intellij-community",
      authors: [],
      // 저장소 NOTICE.txt 원문. Apache-2.0 전문은 render 가 표준 문구(spdxText)를 덧붙인다.
      texts: [{ file: "NOTICE.txt", text: "This software includes code from IntelliJ IDEA\nCopyright (C) JetBrains s.r.o.\nhttps://www.jetbrains.com/idea/" }],
      spdxText: true,
    },
    {
      kind: "color scheme",
      // 라이트 테마의 터미널 16색(src/lib/themes.ts LIGHT_ANSI — Light+).
      name: "Visual Studio Code (16 terminal colors of the Light theme)",
      version: "palette",
      license: "MIT",
      url: "https://github.com/microsoft/vscode",
      authors: [],
      texts: [{ file: "LICENSE.txt", text: `MIT License\n\nCopyright (c) 2015 - present Microsoft Corporation\n\n${MIT_BODY}` }],
    },
  ]);
}

function committedNotices(file, madeBy) {
  if (!existsSync(file)) throw new Error(`${file} 이 없습니다 — 커밋 대상입니다(node ${madeBy} 가 만든다).`);
  return normalize(readFileSync(file, "utf8"));
}

const MIT_BODY = `Permission is hereby granted, free of charge, to any person obtaining a copy of this software and associated documentation files (the "Software"), to deal in the Software without restriction, including without limitation the rights to use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of the Software, and to permit persons to whom the Software is furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.`;

const BSD_CONDITIONS = [
  "1. Redistributions of source code must retain the above copyright notice, this list of conditions and the following disclaimer.",
  "2. Redistributions in binary form must reproduce the above copyright notice, this list of conditions and the following disclaimer in the documentation and/or other materials provided with the distribution.",
  "3. Neither the name of the copyright holder nor the names of its contributors may be used to endorse or promote products derived from this software without specific prior written permission.",
];
const BSD_DISCLAIMER = `THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS" AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.`;

const WEBVIEW2_LICENSE = `Copyright (C) Microsoft Corporation. All rights reserved.

Redistribution and use in source and binary forms, with or without
modification, are permitted provided that the following conditions are
met:

   * Redistributions of source code must retain the above copyright
notice, this list of conditions and the following disclaimer.
   * Redistributions in binary form must reproduce the above
copyright notice, this list of conditions and the following disclaimer
in the documentation and/or other materials provided with the
distribution.
   * The name of Microsoft Corporation, or the names of its contributors
may not be used to endorse or promote products derived from this
software without specific prior written permission.

THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS
"AS IS" AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT
LIMITED TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR
A PARTICULAR PURPOSE ARE DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT
OWNER OR CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL,
SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT
LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES; LOSS OF USE,
DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY
THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT
(INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE
OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.`;

/**
 * 라이선스 파일을 싣지 않은 패키지 — SPDX 식별자로 표준 문구를 붙인다. `A OR B` 는 하나를 고른다(MIT → Apache-2.0 → 나머지 순).
 * 저작자 줄이 들어가는 MIT · BSD 는 Cargo/npm 의 authors 로 채우고, 저작자 줄이 없는 문구(Apache · MPL · BSL · Unlicense)는 다른
 * 패키지가 실은 원문 중 가장 흔한 판을 쓴다(`canonical`).
 */
function fallbackText(p, canonical) {
  const holder = p.authors.length ? p.authors.join(", ").replace(/\s*<[^>]*>/g, "") : `the ${p.name} authors`;
  const choices = p.license.includes(" AND ") ? [p.license] : p.license.split(/\s+OR\s+|\//).map((s) => s.replace(/[()]/g, "").trim());
  const pick = ["MIT", "Apache-2.0", ...choices].find((id) => choices.includes(id));
  const bsd = (n) => `Copyright (c) ${holder}\n\nRedistribution and use in source and binary forms, with or without modification, are permitted provided that the following conditions are met:\n\n${BSD_CONDITIONS.slice(0, n).join("\n\n")}\n\n${BSD_DISCLAIMER}`;
  if (pick === "MIT") return [{ file: "(SPDX: MIT)", text: `MIT License\n\nCopyright (c) ${holder}\n\n${MIT_BODY}` }];
  if (pick === "BSD-2-Clause") return [{ file: "(SPDX: BSD-2-Clause)", text: bsd(2) }];
  if (pick === "BSD-3-Clause") return [{ file: "(SPDX: BSD-3-Clause)", text: bsd(3) }];
  if (canonical.has(pick)) return [{ file: `(SPDX: ${pick})`, text: canonical.get(pick) }];
  return [{ file: `(SPDX: ${p.license})`, text: `${p.name}: ${p.license} — license text: ${p.url}` }];
}

/** 저작자 줄이 없는 표준 문구 — 그 라이선스 하나만 쓰는 패키지들이 실은 원문 중 가장 흔한 판. */
function canonicalTexts(all) {
  const marks = {
    "Apache-2.0": /Apache License\s+Version 2\.0, January 2004/,
    "MPL-2.0": /Mozilla Public License Version 2\.0/,
    "BSL-1.0": /Boost Software License - Version 1\.0/,
    Unlicense: /This is free and unencumbered software released into the public domain/,
  };
  const out = new Map();
  for (const [id, re] of Object.entries(marks)) {
    const counts = new Map();
    for (const p of all) for (const t of p.texts) if (re.test(t.text)) counts.set(t.text, (counts.get(t.text) ?? 0) + 1);
    const best = [...counts.entries()].sort((a, b) => b[1] - a[1] || a[0].length - b[0].length)[0]?.[0];
    if (best) out.set(id, best);
  }
  return out;
}

function render(all, editors, officeApps) {
  const canonical = canonicalTexts(all);
  for (const p of all) {
    p.fallback = !p.texts.length;
    if (p.fallback) p.texts = fallbackText(p, canonical);
    else if (p.spdxText) p.texts = [...p.texts, ...fallbackText(p, canonical)];
  }
  all.sort((a, b) => a.kind.localeCompare(b.kind) || a.name.localeCompare(b.name) || a.version.localeCompare(b.version));
  // 같은 문구(예: 수백 개가 같은 Apache-2.0 본문)는 한 번만 싣고 적용 대상을 모아 적는다.
  // 줄바꿈 · 들여쓰기만 다른 판(같은 Apache-2.0 본문이 수십 가지로 접혀 있다)은 같은 문구로 본다 — 처음 본 판을 싣는다.
  const groups = new Map();
  for (const p of all)
    for (const t of p.texts) {
      const key = t.text.replace(/\s+/g, " ").toLowerCase();
      if (!groups.has(key)) groups.set(key, { text: t.text, users: [] });
      groups.get(key).users.push(`${p.name} ${p.version} (${t.file})`);
    }
  const lines = [
    "Gitpervisor — Third-party software notices / 오픈소스 고지",
    "",
    "Gitpervisor includes the open-source components listed below. Each is distributed under its own license,",
    "reproduced in full in the second part of this file.",
    "Gitpervisor 에는 아래 오픈소스 구성 요소가 들어 있습니다. 각각의 라이선스 전문은 이 파일 뒷부분에 있습니다.",
    "",
    "Components that Gitpervisor downloads on request at run time (FFmpeg, whisper.cpp, llama.cpp, language servers,",
    "Node.js, AI models) are fetched from their publishers and are not part of this distribution; they keep their own licenses.",
    "실행 중 요청에 따라 받는 구성 요소(FFmpeg · whisper.cpp · llama.cpp · 언어 서버 · Node.js · AI 모델)는 각 배포처에서 직접",
    "받으며 이 배포물에 들어 있지 않습니다. 각자의 라이선스를 따릅니다.",
    "",
    "Source code for components under the MPL-2.0 is available at the URLs listed for them.",
    "",
    ...editors.flatMap(({ name, what, whatKo, upstream }) => [
      `${name}, ${what} shipped as a separate executable next to Gitpervisor, is a modified build of ${upstream};`,
      `its own notices are reproduced unchanged near the end of this file (section ${name.toUpperCase()}).`,
      `Gitpervisor 옆에 별도 실행 파일로 함께 실리는 ${whatKo} ${name} 는 ${upstream} 수정판이며, 그 고지는 이 파일 끝의 ${name.toUpperCase()} 절에 그대로 있습니다.`,
    ]),
    "Sheetvisor, Wordvisor and Deckvisor, the office tools shipped inside Gitpervisor, are modified WebAssembly builds of GridCraft,",
    "WordCraft and DeckCraft; their notices are reproduced unchanged in the last section of this file (OFFICE APPS).",
    "함께 실리는 오피스 도구 Sheetvisor · Wordvisor · Deckvisor 는 GridCraft · WordCraft · DeckCraft 수정판이며, 그 고지는 이 파일 마지막 절(OFFICE APPS)에 그대로 있습니다.",
    "",
    "=".repeat(100),
    `COMPONENTS (${all.length})`,
    "=".repeat(100),
    "",
  ];
  for (const p of all) lines.push(`${p.name} ${p.version} — ${p.license} — ${p.kind} — ${p.url}`);
  lines.push("", "=".repeat(100), "LICENSE TEXTS", "=".repeat(100));
  for (const { text, users } of groups.values()) {
    lines.push("", "-".repeat(100), `Applies to: ${users.join(", ")}`, "-".repeat(100), "", text);
  }
  for (const { name, notices, text } of editors) {
    lines.push("", "=".repeat(100), `${name.toUpperCase()} (separate executable — ${notices}, unchanged)`, "=".repeat(100), "", text);
  }
  lines.push("", "=".repeat(100), "OFFICE APPS (WebAssembly, office-apps/ — scripts/office-apps/OFFICE-APPS-NOTICES.txt, unchanged)", "=".repeat(100), "", officeApps);
  return `${lines.join("\n")}\n`;
}

function summary(all) {
  const by = new Map();
  for (const p of all) by.set(p.license, (by.get(p.license) ?? 0) + 1);
  return [...by.entries()].sort((a, b) => b[1] - a[1]).map(([k, v]) => `${String(v).padStart(4)}  ${k}`).join("\n");
}

const all = [...rustPackages(), ...npmPackages(), ...reactIconSets(), ...bundledBinaries(), ...colorSchemes()];
const editors = BUNDLED_EDITORS.map((e) => ({ ...e, text: committedNotices(join(REPO, e.notices), `${dirname(e.notices)}/build.mjs`) }));
const officeApps = committedNotices(OFFICE_APPS_NOTICES, "scripts/office-apps/build.mjs --notices");
if (process.argv.includes("--list")) {
  console.log(summary(all));
  const missing = all.filter((p) => !p.texts.length);
  console.log(`\n라이선스 파일 없는 패키지 ${missing.length}개:`, missing.map((p) => `${p.name}@${p.version}(${p.license})`).join(", "));
  for (const e of editors) console.log(`\n${e.name} 고지(파일 끝에 그대로): ${e.notices} ${(e.text.length / 1024).toFixed(0)}KB`);
} else {
  const text = render(all, editors, officeApps);
  const prev = existsSync(OUT) ? readFileSync(OUT, "utf8") : "";
  if (prev !== text) writeFileSync(OUT, text);
  console.log(`[third-party-notices] ${all.length}개 구성 요소 · ${(text.length / 1024).toFixed(0)}KB ${prev === text ? "(그대로)" : "→ " + OUT}`);
}
