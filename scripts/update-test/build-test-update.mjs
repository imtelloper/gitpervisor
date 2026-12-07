// 업데이트 왕복 실기용 시험 판을 만든다(DOCS/windows-silent-update-design.md §10 — 격리된 Windows VM 에서만 쓴다).
//
// 릴리스 키로는 로컬에서 서명할 수 없고(개인키는 CI 시크릿 전용), 정식 판은 정식 엔드포인트만 본다. 그래서 시험 판은
// **시험용 키 + 로컬 엔드포인트**로 따로 만든다 — 시험 판끼리(N → N+1)만 업데이트되고 정식 판과는 서로 업데이트되지 않는다.
// 키 · 산출물은 저장소 밖(<outDir>)에 둔다. 시험 키는 버려도 되는 키지만 저장소에는 넣지 않는다.
//
//   node scripts/update-test/build-test-update.mjs <outDir> <version> [--publish]
//     <outDir>\test-updater.key(.pub)      없으면 만든다(비밀번호 없음)
//     <outDir>\www\Gitpervisor_<version>_x64-setup.exe(.sig)
//     <outDir>\www\latest.json             --publish 일 때만 — 이 판을 "새 버전"으로 내건다
//
//   예: N 설치용          node scripts/update-test/build-test-update.mjs F:\gpv-update-test 0.90.0
//       N+1 업데이트 대상  node scripts/update-test/build-test-update.mjs F:\gpv-update-test 0.90.1 --publish
//   내걸기(호스트 PC):   python -m http.server 8765 --bind 0.0.0.0 --directory F:\gpv-update-test\www
//   VM 의 hosts 파일:     <호스트 PC 의 IP>  gpv-update.test
//
// 공유 작업 트리에서 그대로 빌드한다(릴리스가 아니라 버리는 시험 판이라 태그 워크트리를 쓰지 않는다) — 다른 세션의
// 미커밋 코드가 같이 들어간다.
import { execFileSync, spawnSync } from "node:child_process";
import { copyFileSync, existsSync, mkdirSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const UPDATE_HOST = "gpv-update.test";
const UPDATE_PORT = 8765;

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..", "..");
const [outArg, version, ...flags] = process.argv.slice(2);
if (!outArg || !/^\d+\.\d+\.\d+$/.test(version ?? "")) {
  console.error("usage: node scripts/update-test/build-test-update.mjs <outDir> <x.y.z> [--publish]");
  process.exit(2);
}
const publish = flags.includes("--publish");
const outDir = resolve(outArg);
const www = join(outDir, "www");
mkdirSync(www, { recursive: true });

const run = (cmd, args, env = process.env) => {
  // npx · npm 은 Windows 에서 .cmd 라 셸을 거쳐야 뜬다. 인자는 전부 이 스크립트가 만든 값이다.
  const r = spawnSync(cmd, args, { cwd: root, stdio: "inherit", shell: true, env });
  if (r.status !== 0) throw new Error(`${cmd} ${args.join(" ")} → exit ${r.status}`);
};

const keyPath = join(outDir, "test-updater.key");
if (!existsSync(keyPath)) run("npx", ["tauri", "signer", "generate", "--ci", "-w", keyPath]);
const pubkey = readFileSync(`${keyPath}.pub`, "utf8").trim();

const overridePath = join(outDir, `tauri.test-update-${version}.conf.json`);
writeFileSync(
  overridePath,
  JSON.stringify(
    {
      version,
      plugins: {
        updater: {
          pubkey,
          endpoints: [`http://${UPDATE_HOST}:${UPDATE_PORT}/latest.json`],
          // 로컬 http 엔드포인트 — 시험 판에서만. 정식 설정에는 없다.
          dangerousInsecureTransportProtocol: true,
        },
      },
    },
    null,
    2,
  ),
);

// 원격 수신이 업데이트 뒤 돌아오는지가 시험 항목이라 원격 exe 둘도 릴리스와 같은 길로 싣는다(release.yml 과 같은 두 단계).
execFileSync(process.execPath, [join(root, "scripts", "stage-remote-bins.mjs")], { cwd: root, stdio: "inherit" });

const startedAt = Date.now();
run(
  "npx",
  ["tauri", "build", "--bundles", "nsis", "--config", "src-tauri/tauri.remote-bins.conf.json", "--config", overridePath],
  { ...process.env, TAURI_SIGNING_PRIVATE_KEY: readFileSync(keyPath, "utf8"), TAURI_SIGNING_PRIVATE_KEY_PASSWORD: "" },
);

const setupName = `Gitpervisor_${version}_x64-setup.exe`;
const built = join(root, "src-tauri", "target", "release", "bundle", "nsis", setupName);
for (const p of [built, `${built}.sig`]) {
  // 옛 빌드의 같은 이름 파일을 새 것으로 착각하지 않게 — 이번 실행에서 만들어졌는지 본다.
  if (!existsSync(p) || statSync(p).mtimeMs < startedAt) throw new Error(`이번 빌드의 산출물이 없다: ${p}`);
}
copyFileSync(built, join(www, setupName));
copyFileSync(`${built}.sig`, join(www, `${setupName}.sig`));
console.log(`[update-test] ${join(www, setupName)}`);

if (publish) {
  const latest = {
    version,
    notes: `update test build ${version}`,
    pub_date: new Date().toISOString(),
    platforms: {
      "windows-x86_64": {
        signature: readFileSync(`${built}.sig`, "utf8"),
        url: `http://${UPDATE_HOST}:${UPDATE_PORT}/${setupName}`,
      },
    },
  };
  writeFileSync(join(www, "latest.json"), JSON.stringify(latest, null, 2));
  console.log(`[update-test] latest.json → ${version}`);
}
