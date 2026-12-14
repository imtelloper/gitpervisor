// 임베딩 서버를 직접 띄워 재고(메모리 · 콜드 기동 · 처리량 · 실패 입력), answer 와 질의를 임베딩한다(설계 §6).
//
//   사용법:  node tests/bench/session-search/embed.mjs --out <extract 산출물 폴더> --server <llama-server 경로> --model <bge-m3 gguf>
//            [--ngl 99] [--dev Vulkan0] [--ctx 2048] [--sample 200] [--tag gpu] [--port 18431]
//
// --sample N 이면 고르게 N턴만 재고 벡터 파일은 쓰지 않는다(CPU 처리량용). 없으면 전부 임베딩해
// vectors.f32(행 = turns.jsonl 순서, L2 정규화)와 qvecs.json(queries.json 의 질의 + B2)을 쓴다.
// 결과 요약은 embed-<tag>.json. 띄운 서버는 이 스크립트가 PID 로 거둔다.
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { spawn, execFileSync } from "node:child_process";
import { parseArgs } from "node:util";
import { loadTurns, pickRareIdentifiers } from "./rank.mjs";

const { values: arg } = parseArgs({
  options: {
    out: { type: "string" }, server: { type: "string" }, model: { type: "string" }, ngl: { type: "string", default: "99" }, dev: { type: "string", default: "" },
    ctx: { type: "string", default: "2048" }, sample: { type: "string" }, tag: { type: "string", default: "gpu" }, port: { type: "string", default: "18431" }, b2: { type: "string" },
  },
});
for (const k of ["out", "server", "model"]) if (!arg[k]) throw new Error(`--${k} 가 필요하다`);
const BASE = `http://127.0.0.1:${arg.port}`;
const BATCH = 8;
const turns = loadTurns(arg.out);
const sample = arg.sample ? Number(arg.sample) : 0;
const idx = sample ? Array.from({ length: sample }, (_, k) => Math.floor(k * turns.length / sample)) : turns.map((_, i) => i);

const sh = (cmd, args) => execFileSync(cmd, args, { encoding: "utf8" }).trim();
const vramMiB = () => { try { return Number(sh("nvidia-smi", ["--query-gpu=memory.used", "--format=csv,noheader,nounits"]).split("\n")[0]); } catch { return null; } };
// Windows 전용 측정(설계 §10: macOS·Linux 는 실기 필수로 남겼다).
const procMem = (pid) => {
  if (os.platform() !== "win32") return null;
  const o = sh("powershell.exe", ["-NoProfile", "-Command", `$p=Get-Process -Id ${pid}; "$($p.WorkingSet64) $($p.PrivateMemorySize64) $($p.PeakWorkingSet64)"`]).split(" ").map(Number);
  const mb = (x) => Math.round(x / 1048576);
  return { workingSetMB: mb(o[0]), privateMB: mb(o[1]), peakWorkingSetMB: mb(o[2]) };
};
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
async function post(p, body) {
  const r = await fetch(BASE + p, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(body) });
  const j = await r.json().catch(() => ({}));
  if (!r.ok) throw new Error(`HTTP ${r.status}: ${JSON.stringify(j).slice(0, 300)}`);
  return j;
}
const embed = async (input) => (await post("/v1/embeddings", { input })).data.sort((a, b) => a.index - b.index).map((d) => d.embedding);

const vramBefore = vramMiB();
const args = ["-m", arg.model, "--host", "127.0.0.1", "--port", arg.port, "--embedding", "-ngl", arg.ngl, "-c", arg.ctx, "-np", "1", "-b", arg.ctx, "-ub", arg.ctx, "--no-webui"];
if (arg.dev) args.push("-dev", arg.dev);
const t0 = performance.now();
const child = spawn(arg.server, args, { stdio: ["ignore", "ignore", "pipe"], windowsHide: true });
let log = ""; child.stderr.on("data", (d) => { log += d; });
let exited = null; child.on("exit", (c) => { exited = c; });
const summary = { tag: arg.tag, args: args.filter((a) => a !== arg.model).join(" "), pid: child.pid, turns: idx.length, vramBeforeMiB: vramBefore };
try {
  while (true) {
    if (exited !== null) throw new Error(`서버가 종료됨(code ${exited}): ${log.slice(-800)}`);
    try { if ((await fetch(BASE + "/health")).ok) break; } catch { /* 아직 안 뜸 */ }
    if (performance.now() - t0 > 120000) throw new Error("기동 120초 초과");
    await sleep(50);
  }
  summary.coldHealthMs = Math.round(performance.now() - t0);
  await embed(["warm up"]);
  summary.coldFirstEmbedMs = Math.round(performance.now() - t0);
  await sleep(3000);
  summary.idle = procMem(child.pid); summary.vramIdleMiB = vramMiB();

  const vecs = new Array(turns.length); const errors = []; let peakVram = summary.vramIdleMiB;
  const t1 = performance.now();
  for (let s = 0; s < idx.length; s += BATCH) {
    const part = idx.slice(s, s + BATCH);
    try { (await embed(part.map((i) => turns[i].answer))).forEach((v, k) => { vecs[part[k]] = v; }); }
    catch { // 묶음 실패 → 하나씩, 그래도 실패면 기록
      for (const i of part) { try { vecs[i] = (await embed([turns[i].answer]))[0]; } catch (e) { errors.push({ id: turns[i].id, chars: turns[i].answer.length, err: String(e.message).slice(0, 200) }); } }
    }
    if ((s / BATCH) % 25 === 0) { const v = vramMiB(); if (v > peakVram) peakVram = v; }
  }
  summary.embedSec = +((performance.now() - t1) / 1000).toFixed(2);
  summary.turnsPerSec = +(idx.length / summary.embedSec).toFixed(1);
  summary.busy = procMem(child.pid); summary.vramPeakSampledMiB = peakVram;
  summary.errors = errors.length; summary.errorSamples = errors.slice(0, 5);

  const toks = [];
  for (const i of idx) toks.push((await post("/tokenize", { content: turns[i].answer })).tokens.length);
  toks.sort((a, b) => a - b);
  summary.answerTokens = { median: toks[Math.floor(toks.length / 2)], p95: toks[Math.floor(toks.length * 0.95)], max: toks.at(-1), over2048: toks.filter((x) => x > 2048).length, over512: toks.filter((x) => x > 512).length };

  if (!sample) {
    const dim = vecs.find(Boolean).length; const buf = new Float32Array(turns.length * dim);
    vecs.forEach((v, i) => { if (!v) return; let n = 0; for (const x of v) n += x * x; n = Math.sqrt(n) || 1; for (let k = 0; k < dim; k++) buf[i * dim + k] = v[k] / n; });
    fs.writeFileSync(path.join(arg.out, "vectors.f32"), Buffer.from(buf.buffer));
    const q = JSON.parse(fs.readFileSync(new URL("./queries.json", import.meta.url), "utf8"));
    const texts = new Set([...q.A.map((x) => x.text), ...q.B, ...q.partial.map((x) => x.text), ...pickRareIdentifiers(turns.map((t) => t.answer))]);
    if (arg.b2) for (const t of JSON.parse(fs.readFileSync(arg.b2, "utf8"))) texts.add(t);
    const qv = {}; const lat = [];
    for (const t of texts) { const a = performance.now(); const v = (await embed([t]))[0]; lat.push(performance.now() - a); let n = 0; for (const x of v) n += x * x; n = Math.sqrt(n); qv[t] = v.map((x) => x / n); }
    fs.writeFileSync(path.join(arg.out, "qvecs.json"), JSON.stringify(qv));
    lat.sort((a, b) => a - b); summary.queryEmbedMsMedian = +lat[Math.floor(lat.length / 2)].toFixed(1);
  }
} finally {
  child.kill();
  await sleep(1500);
  summary.exitedAfterKill = exited !== null || child.exitCode !== null || child.signalCode !== null;
  summary.vramAfterKillMiB = vramMiB();
  fs.writeFileSync(path.join(arg.out, `embed-${arg.tag}.json`), JSON.stringify(summary, null, 2));
  fs.writeFileSync(path.join(arg.out, `server-${arg.tag}.log`), log);
  console.log(JSON.stringify(summary, null, 2));
}
