// Figvisor 네이티브 판(apps/figcraft)에 컴파일되는 크레이트와 그 라이선스.
//
//   node scripts/figvisor-native/license-inventory.mjs <figcraft 작업 사본> [--md | --json]
//   node scripts/figvisor-native/license-inventory.mjs --self-test
//
// 목록은 Gitpervisor 가 싣는 다섯 타깃 각각의 `cargo metadata --filter-platform <트리플>` resolve 그래프를 figcraft 에서
// normal 간선으로만 따라간 것의 합집합이다. proc-macro 는 컴파일러 안에서만 돌고 링크되지 않으므로 뺀다. cargo 는 피처를
// 워크스페이스 전체로 합쳐 resolve 하므로(figcraft-cli · figcraft-mcp 만 켜는 것도 섞인다) 이 목록은 **상한**이다.
// build.mjs 가 같은 모듈로 코덱 검사와 고지 파일(FIGVISOR-NOTICES.txt)을 만든다.
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

// release.yml 매트릭스: Windows x64 · Linux x64/ARM64 · macOS universal(aarch64 + x86_64).
export const TRIPLES = ["x86_64-pc-windows-msvc", "x86_64-unknown-linux-gnu", "aarch64-unknown-linux-gnu", "aarch64-apple-darwin", "x86_64-apple-darwin"];

// CLAUDE.md 「라이선스」의 허용 목록. MPL-2.0 은 파일을 고치지 않을 때만인데, ~/.cargo 아래는 아무것도 고치지 않는다.
const ALLOWED = new Set([
  "MIT", "MIT-0", "Apache-2.0", "Apache-2.0 WITH LLVM-exception", "BSD-2-Clause", "BSD-3-Clause", "0BSD", "ISC",
  "Zlib", "Unicode-3.0", "Unicode-DFS-2016", "CC0-1.0", "BSL-1.0", "MPL-2.0",
]);

export function cargoMetadata(figcraftDir, triple) {
  const args = ["metadata", "--format-version", "1", "--locked", "--filter-platform", triple];
  // 256 MiB: 이 워크스페이스의 그래프는 JSON 으로 10 MB 남짓이다.
  // stderr 는 받아 둔다(실패하면 예외 메시지에 실린다) — 성공 때는 egui [patch] 미사용 경고뿐이라 버린다.
  return JSON.parse(execFileSync("cargo", args, { cwd: figcraftDir, maxBuffer: 256 * 1024 * 1024, encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] }));
}

const isProcMacro = (pkg) => pkg.targets.some((t) => t.kind.includes("proc-macro"));

// root 에서 normal 간선으로 닿는 패키지(proc-macro 제외)와 그 resolve 노드.
export function nativePackages(meta, root = "figcraft") {
  const byId = new Map(meta.packages.map((p) => [p.id, p]));
  const nodes = new Map(meta.resolve.nodes.map((n) => [n.id, n]));
  const start = meta.packages.find((p) => p.name === root && meta.workspace_members.includes(p.id));
  if (!start) throw new Error(`${root} is not a member of the workspace`);
  const seen = new Set([start.id]);
  const queue = [start.id];
  while (queue.length) {
    const node = nodes.get(queue.shift());
    for (const dep of node.deps) {
      if (seen.has(dep.pkg) || !dep.dep_kinds.some((k) => k.kind === null)) continue;
      seen.add(dep.pkg);
      if (!isProcMacro(byId.get(dep.pkg))) queue.push(dep.pkg);
    }
  }
  return [...seen].map((id) => ({ ...byId.get(id), features: nodes.get(id).features })).filter((p) => !isProcMacro(p));
}

// 다섯 타깃의 합집합. 패키지마다 들어가는 타깃 목록을 단다.
export function unionPackages(figcraftDir, triples = TRIPLES) {
  const byId = new Map();
  for (const triple of triples) {
    for (const p of nativePackages(cargoMetadata(figcraftDir, triple))) {
      if (!byId.has(p.id)) byId.set(p.id, { ...p, triples: [] });
      byId.get(p.id).triples.push(triple);
    }
  }
  return [...byId.values()].sort((a, b) => a.name.localeCompare(b.name) || a.version.localeCompare(b.version));
}

// SPDX 일부: OR / AND / WITH / 괄호, 그리고 OR 로 쓰던 옛 "MIT/Apache-2.0" 빗금.
export function licenceAllowed(expr) {
  if (!expr) return false;
  const tokens = expr.replace(/\//g, " OR ").match(/\(|\)|[^\s()]+/g) ?? [];
  let i = 0;
  const primary = () => {
    if (tokens[i] === "(") {
      i++;
      const v = orExpr();
      if (tokens[i++] !== ")") throw new Error(`unbalanced: ${expr}`);
      return v;
    }
    let id = tokens[i++];
    if (tokens[i] === "WITH") { id = `${id} WITH ${tokens[i + 1]}`; i += 2; }
    return ALLOWED.has(id) || ALLOWED.has(id.split(" WITH ")[0]);
  };
  const andExpr = () => { let v = primary(); while (tokens[i] === "AND") { i++; v = primary() && v; } return v; };
  const orExpr = () => { let v = andExpr(); while (tokens[i] === "OR") { i++; v = andExpr() || v; } return v; };
  const v = orExpr();
  if (i !== tokens.length) throw new Error(`could not parse licence: ${expr}`);
  return v;
}

const LICENCE_FILE = /^(licen[cs]e|copying|copyright|notice|unlicense)([-._].*)?$/i;

// 패키지의 라이선스 전문 파일: 자기 폴더 것, 없으면 위로 올라가 처음 나오는 것(git 의존성은 워크스페이스 루트에 둔다).
// 정렬한다 — 디렉터리 순서는 파일 시스템마다 달라 고지 파일이 OS 마다 바뀐다.
export function licenceFiles(pkg) {
  let dir = path.dirname(pkg.manifest_path);
  const named = pkg.license_file ? [path.resolve(dir, pkg.license_file)] : [];
  for (let depth = 0; depth < 4; depth++) {
    const found = fs.readdirSync(dir).filter((f) => LICENCE_FILE.test(f)).sort().map((f) => path.join(dir, f)).filter((f) => fs.statSync(f).isFile());
    if (found.length || named.length) return [...new Set([...named, ...found])];
    if (fs.existsSync(path.join(dir, ".git")) || fs.existsSync(path.join(dir, ".cargo-ok")) || fs.existsSync(path.join(dir, ".cargo_vcs_info.json"))) break;
    const up = path.dirname(dir);
    if (up === dir) break;
    dir = up;
  }
  return named;
}

export function source(pkg) {
  if (!pkg.source) return "workspace";
  if (pkg.source.startsWith("registry+")) return "crates.io";
  const m = pkg.source.match(/^git\+([^?#]+).*#([0-9a-f]+)$/);
  return m ? `${m[1].replace(/\.git$/, "")}@${m[2].slice(0, 7)}` : pkg.source;
}

const SHORT = { "x86_64-pc-windows-msvc": "win", "x86_64-unknown-linux-gnu": "linux-x64", "aarch64-unknown-linux-gnu": "linux-arm64", "aarch64-apple-darwin": "mac-arm64", "x86_64-apple-darwin": "mac-x64" };
const targetsLabel = (p) => (p.triples.length === TRIPLES.length ? "all" : p.triples.map((t) => SHORT[t] ?? t).join(", "));

function markdown(pkgs) {
  const esc = (s) => String(s ?? "").replace(/\|/g, "\\|");
  const rows = (list) => list.map((p) => `| ${p.name} | ${p.version} | ${esc(p.license ?? "(none — " + (p.license_file ?? "no file") + ")")} | ${source(p)} | ${targetsLabel(p)} |`).join("\n");
  const outside = pkgs.filter((p) => !licenceAllowed(p.license));
  const per = TRIPLES.map((t) => `${SHORT[t]} ${pkgs.filter((p) => p.triples.includes(t)).length}`).join(" · ");
  return [
    `Crates compiled into the native build (union of ${TRIPLES.length} targets): ${pkgs.length} (outside the allowlist: ${outside.length}). Per target: ${per}.`,
    "",
    "### Outside the allowlist",
    "",
    "| crate | version | licence | source | targets |",
    "|---|---|---|---|---|",
    rows(outside),
    "",
    "### All",
    "",
    "| crate | version | licence | source | targets |",
    "|---|---|---|---|---|",
    rows(pkgs),
    "",
  ].join("\n");
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const [dir, mode = "--md"] = process.argv.slice(2);
  if (dir === "--self-test") {
    const cases = [
      ["MIT OR Apache-2.0", true], ["MIT/Apache-2.0", true], ["Apache-2.0 OR GPL-2.0-only", true],
      ["(MIT OR Apache-2.0) AND OFL-1.1 AND Ubuntu-font-1.0", false], ["(MIT OR Apache-2.0) AND Unicode-3.0", true],
      ["(MIT OR Apache-2.0) AND IJG", false], ["MPL-2.0+", false], ["GPL-3.0-only", false], [null, false],
      ["Apache-2.0 WITH LLVM-exception", true], ["BSD-3-Clause AND MIT", true], ["CDLA-Permissive-2.0", false],
    ];
    for (const [expr, want] of cases) if (licenceAllowed(expr) !== want) throw new Error(`licenceAllowed(${expr}) != ${want}`);
    console.log(`self-test ok (${cases.length})`);
    process.exit(0);
  }
  if (!dir) {
    console.error("usage: node license-inventory.mjs <figcraft checkout> [--md | --json] | --self-test");
    process.exit(2);
  }
  const pkgs = unionPackages(dir);
  if (mode === "--json") {
    console.log(JSON.stringify(pkgs.map((p) => ({ name: p.name, version: p.version, license: p.license, source: source(p), targets: p.triples, allowed: licenceAllowed(p.license) })), null, 1));
  } else {
    process.stdout.write(markdown(pkgs));
  }
}
