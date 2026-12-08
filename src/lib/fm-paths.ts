// 파일 매니저(양쪽 창)의 경로 조작 — 순수 함수. 화면은 원격이 알려 준 `pathStyle` 만 믿는다.
//
// 원격이 windows 인데 SFTP 가 `/C:/Users/…` 꼴을 줄 수 있다. 그 꼴이 오면 Rust 가 pathStyle 을 "unix" 로
// 주므로 여기서도 그대로 unix 규칙으로 다룬다(드라이브 문자를 추측해 고쳐 쓰지 않는다 — 추측이 틀리면 엉뚱한 경로로 간다).

export type FmPathStyle = "windows" | "unix";

export interface FmCrumb {
  label: string;
  /** 이 조각까지의 전체 경로 */
  path: string;
}

const WIN_DRIVE_ROOT = /^[A-Za-z]:\\$/;

/** 구분자를 그 스타일로 통일하고 끝 구분자를 뗀다(루트는 제외). 윈도 `C:` 는 `C:\` 로. */
export function fmNormalize(style: FmPathStyle, path: string): string {
  if (path === "") return "";
  if (style === "unix") {
    const collapsed = path.replace(/\/{2,}/g, "/");
    return collapsed.length > 1 ? collapsed.replace(/\/+$/, "") || "/" : collapsed;
  }
  let p = path.replace(/\//g, "\\").replace(/\\{2,}/g, "\\");
  if (/^[A-Za-z]:$/.test(p)) return `${p}\\`;
  if (WIN_DRIVE_ROOT.test(p) || p === "\\") return p;
  p = p.replace(/\\+$/, "");
  return p === "" ? "\\" : p;
}

export function fmIsRoot(style: FmPathStyle, path: string): boolean {
  return fmParent(style, path) === null;
}

/** 한 칸 위 폴더. 루트(또는 빈 경로)에서는 null. */
export function fmParent(style: FmPathStyle, path: string): string | null {
  const p = fmNormalize(style, path);
  if (p === "") return null;
  if (style === "unix") {
    if (p === "/") return null;
    const i = p.lastIndexOf("/");
    return i <= 0 ? "/" : p.slice(0, i);
  }
  if (WIN_DRIVE_ROOT.test(p) || p === "\\") return null;
  const i = p.lastIndexOf("\\");
  if (i < 0) return null;
  const head = p.slice(0, i);
  return /^[A-Za-z]:$/.test(head) ? `${head}\\` : head === "" ? "\\" : head;
}

export function fmJoin(style: FmPathStyle, dir: string, name: string): string {
  const d = fmNormalize(style, dir);
  if (d === "") return name;
  const sep = style === "windows" ? "\\" : "/";
  return d.endsWith(sep) ? `${d}${name}` : `${d}${sep}${name}`;
}

/** 경로 표시줄의 조각들 — 첫 조각이 루트다. */
export function fmCrumbs(style: FmPathStyle, path: string): FmCrumb[] {
  const p = fmNormalize(style, path);
  if (p === "") return [];
  const crumbs: FmCrumb[] = [];
  for (let cur: string | null = p; cur !== null; cur = fmParent(style, cur)) {
    const parent = fmParent(style, cur);
    const label =
      parent === null
        ? style === "windows"
          ? cur.replace(/\\$/, "") || "\\"
          : cur
        : cur.slice(parent.length + (parent.endsWith(style === "windows" ? "\\" : "/") ? 0 : 1));
    crumbs.unshift({ label, path: cur });
  }
  return crumbs;
}

/**
 * 원격 zip 의 새 이름 — 호스트는 같은 이름이 있으면 덮지 않고 거절하므로 빈 이름을 여기서 고른다. 하나면 그 이름(파일은 마지막 확장자를
 * 뗀다), 여럿이면 지금 폴더 이름, 루트면 `archive`. 겹치면 `이름 (1).zip` … — windows 원격은 대소문자를 가리지 않는다.
 */
export function fmZipName(
  style: FmPathStyle,
  dir: string,
  selected: { name: string; kind: string }[],
  existing: string[],
): string {
  let base: string;
  if (selected.length === 1) {
    const { name, kind } = selected[0];
    const dot = name.lastIndexOf(".");
    base = kind === "file" && dot > 0 ? name.slice(0, dot) : name;
  } else {
    const crumbs = fmCrumbs(style, dir);
    base = crumbs.length > 1 ? crumbs[crumbs.length - 1].label : "archive";
  }
  const fold = (n: string) => (style === "windows" ? n.toLowerCase() : n);
  const taken = new Set(existing.map(fold));
  for (let i = 0; ; i++) {
    const candidate = i === 0 ? `${base}.zip` : `${base} (${i}).zip`;
    if (!taken.has(fold(candidate))) return candidate;
  }
}

// ---- 자체 점검: `node --experimental-strip-types src/lib/fm-paths.ts --self-test` ----
// 이 파일이 직접 실행됐을 때만 돈다(번들·브라우저에선 process 가 없어 건너뛴다).
function fmPathsSelfTest(): void {
  const eq = (name: string, got: unknown, want: unknown) => {
    const a = JSON.stringify(got);
    const b = JSON.stringify(want);
    if (a !== b) throw new Error(`fm-paths self-test failed — ${name}: got ${a}, want ${b}`);
  };
  // windows
  eq("win norm drive", fmNormalize("windows", "C:"), "C:\\");
  eq("win norm slash", fmNormalize("windows", "C:/Users/me/"), "C:\\Users\\me");
  eq("win root", fmIsRoot("windows", "C:\\"), true);
  eq("win root bare", fmIsRoot("windows", "C:"), true);
  eq("win not root", fmIsRoot("windows", "C:\\Users"), false);
  eq("win parent of root", fmParent("windows", "C:\\"), null);
  eq("win parent of child", fmParent("windows", "C:\\Users"), "C:\\");
  eq("win parent deep", fmParent("windows", "C:\\Users\\me\\"), "C:\\Users");
  eq("win parent slash input", fmParent("windows", "C:/Users/me"), "C:\\Users");
  eq("win join root", fmJoin("windows", "C:\\", "a.txt"), "C:\\a.txt");
  eq("win join bare drive", fmJoin("windows", "C:", "a.txt"), "C:\\a.txt");
  eq("win join", fmJoin("windows", "C:\\Users\\", "me"), "C:\\Users\\me");
  eq("win crumbs", fmCrumbs("windows", "C:\\Users\\me"), [
    { label: "C:", path: "C:\\" },
    { label: "Users", path: "C:\\Users" },
    { label: "me", path: "C:\\Users\\me" },
  ]);
  eq("win crumbs root", fmCrumbs("windows", "C:"), [{ label: "C:", path: "C:\\" }]);
  // unix
  eq("unix norm", fmNormalize("unix", "/home//me/"), "/home/me");
  eq("unix root", fmIsRoot("unix", "/"), true);
  eq("unix parent of root", fmParent("unix", "/"), null);
  eq("unix parent top", fmParent("unix", "/home"), "/");
  eq("unix parent deep", fmParent("unix", "/home/me/"), "/home");
  eq("unix join root", fmJoin("unix", "/", "etc"), "/etc");
  eq("unix join", fmJoin("unix", "/home/me/", "a b"), "/home/me/a b");
  eq("unix crumbs", fmCrumbs("unix", "/home/me"), [
    { label: "/", path: "/" },
    { label: "home", path: "/home" },
    { label: "me", path: "/home/me" },
  ]);
  // SFTP 가 주는 `/C:/Users` 꼴 — unix 규칙 그대로
  eq("unix drive-like parent", fmParent("unix", "/C:/Users"), "/C:");
  eq("unix drive-like parent 2", fmParent("unix", "/C:"), "/");
  eq("unix drive-like crumbs", fmCrumbs("unix", "/C:/Users").map((c) => c.label), ["/", "C:", "Users"]);
  // 빈 문자열
  eq("empty parent", fmParent("unix", ""), null);
  eq("empty crumbs", fmCrumbs("windows", ""), []);
  eq("empty join", fmJoin("unix", "", "x"), "x");
  console.log("fm-paths self-test ok");
}

const selfTestArgv = (globalThis as { process?: { argv?: string[] } }).process?.argv;
if (selfTestArgv?.includes("--self-test") && selfTestArgv[1]?.replace(/\\/g, "/").endsWith("/fm-paths.ts")) {
  fmPathsSelfTest();
}
