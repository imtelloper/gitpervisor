// 앱이 받아 주는 것과 같은 FFmpeg(주소 · 해시는 commands/video.rs 의 ffmpeg_spec)를 배포처에서 받아 <폴더> 에 풀고 그 실행 파일의 경로를 찍는다.
// CI 의 편집기 창 시험(native-editor-smoke.mjs)이 쓴다.
//
//   node scripts/pinned-ffmpeg.mjs <새로 만들 폴더>
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdirSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";

const ARCHIVE = {
  "win32-x64": /-essentials_build\.zip$/,
  "linux-x64": /\/linux\/amd64\/.*\/ffmpeg\.zip$/,
  "linux-arm64": /-linuxarm64-gpl-.*\.tar\.xz$/,
  "darwin-arm64": /\/macos\/arm64\/.*\/ffmpeg\.zip$/,
  "darwin-x64": /\/macos\/amd64\/.*\/ffmpeg\.zip$/,
}[`${process.platform}-${process.arch}`];
const dir = resolve(process.argv[2]);
const spec = readFileSync(join(import.meta.dirname, "../src-tauri/src/commands/video.rs"), "utf8");
const url = [...spec.matchAll(/"(https:\/\/[^"]+)"/g)].find(([, link]) => ARCHIVE?.test(link));
if (!url) throw new Error(`no FFmpeg for ${process.platform}-${process.arch} in video.rs`);
const wanted = /sha256: "([0-9a-f]{64})"/.exec(spec.slice(url.index))[1];

const answer = await fetch(url[1]);
if (!answer.ok) throw new Error(`${url[1]}: ${answer.status}`);
const archive = Buffer.from(await answer.arrayBuffer());
const got = createHash("sha256").update(archive).digest("hex");
if (got !== wanted) throw new Error(`${url[1]}: sha256 ${got}, not ${wanted}`);
mkdirSync(dir);
const packed = join(dir, url[1].split("/").pop());
writeFileSync(packed, archive);
// GNU tar 는 zip 을 못 푼다. Windows 와 macOS 의 tar 는 푼다 — Git Bash 의 tar 가 먼저 잡히지 않게 자리를 적는다.
if (process.platform === "linux" && packed.endsWith(".zip")) execFileSync("unzip", ["-q", packed, "-d", dir]);
else execFileSync(process.platform === "win32" ? "C:\\Windows\\System32\\tar.exe" : "tar", ["-xf", packed, "-C", dir]);
const program = readdirSync(dir, { recursive: true, withFileTypes: true }).find((entry) => entry.isFile() && /^ffmpeg(\.exe)?$/.test(entry.name));
console.log(join(program.parentPath, program.name));
