// 검색 품질 벤치(사람이 돌린다, CI 아님): ① 키워드 본문 구성 비교 ② 순위 가중치 비교.
//
//   사용법:  node tests/bench/session-search/eval.mjs --out <산출물 폴더> [--b2 <B2 질의 json>] [--kw-cap 20480] [--split 1] [--kw-fuse 0]
//            --kw-fuse 1 이면 ② 의 키워드 순위를 answer 색인 · keyword 색인의 1:1 RRF 로 쓴다(①의 "ans|kw").
// ①의 "kwKind" = 상한을 넘을 때 시간 순 대신 도구 입력부터 자른 keyword 본문.
//
// 입력: <out>/turns.jsonl(extract.mjs), 있으면 <out>/vectors.f32 · qvecs.json(embed.mjs) — 없으면 ②는 건너뛴다.
// 출력: <out>/eval.json · eval.md (순위 숫자만 — 본문은 안 싣는다).
// 정답: A = queries.json 의 판정 턴 id, B·B2 = 그 글자가 든 턴, partial = target 이 든 턴.
// B·partial 정답은 상한 없는 keyword 본문(추출 상한 64KB) 기준이라 answer 색인이 못 찾는 것도 정답 수에 잡힌다.
import fs from "node:fs";
import path from "node:path";
import { parseArgs } from "node:util";
import { loadTurns, bm25Index, bm25Rank, vectorRank, fuse, isIdentifierShaped, pickRareIdentifiers, keywordText } from "./rank.mjs";

const { values: arg } = parseArgs({ options: { out: { type: "string" }, b2: { type: "string" }, "kw-cap": { type: "string", default: "20480" }, split: { type: "string", default: "1" }, "kw-fuse": { type: "string", default: "0" } } });
if (!arg.out) throw new Error("--out <산출물 폴더> 가 필요하다");
const turns = loadTurns(arg.out);
const Q = JSON.parse(fs.readFileSync(new URL("./queries.json", import.meta.url), "utf8"));
const idIndex = new Map(turns.map((t, i) => [t.id, i]));
const full = turns.map((t) => keywordText(t, 1 << 30));
const lower = full.map((s) => s.toLowerCase());
const has = (q, cs = false) => new Set(turns.map((_, i) => i).filter((i) => (cs ? full[i].includes(q) : lower[i].includes(q.toLowerCase()))));

const b2Lists = { mech: pickRareIdentifiers(turns.map((t) => t.answer)) };
if (arg.b2) b2Lists.prev = JSON.parse(fs.readFileSync(arg.b2, "utf8"));
const groups = {
  A: Q.A.map((x) => ({ q: x.text, gold: new Set(x.gold.map((g) => idIndex.get(g)).filter((i) => i !== undefined)), lost: x.gold.filter((g) => !idIndex.has(g)) })).filter((x) => x.gold.size),
  B: Q.B.map((q) => ({ q, gold: has(q) })),
  partial: Q.partial.map((x) => ({ q: x.text, gold: has(x.target) })),
  ...Object.fromEntries(Object.entries(b2Lists).map(([k, l]) => [`B2_${k}`, l.map((q) => ({ q, gold: has(q, true) }))])),
};
const firstRank = (r, gold) => { const p = r.findIndex((i) => gold.has(i)); return p < 0 ? null : p + 1; };
const agg = (ranks) => ({ n: ranks.length, hit1: ranks.filter((r) => r === 1).length, hit3: ranks.filter((r) => r && r <= 3).length, hit10: ranks.filter((r) => r && r <= 10).length, mrr: +(ranks.reduce((s, r) => s + (r ? 1 / r : 0), 0) / ranks.length).toFixed(3) });

// ① 키워드 본문 구성
const configs = [["answer", false, 0], ["answer", true, 0], ...[10240, 20480, 40960].flatMap((c) => [["kw", false, c], ["kw", true, c]])];
// "ans|kw…" = answer 색인과 keyword 색인을 따로 BM25 하고 순위를 1:1 RRF 로 합친 것(FTS5 열 두 개에 해당).
// keyword 본문이 길어지면 자연어 질의의 BM25 가 묽어져서(문서 길이 정규화), answer 쪽 순위를 같이 쓴다.
const ansSplit = bm25Index(turns.map((t) => t.answer), true);
configs.push(["ans|kw", true, 20480], ["ans|kw", true, 40960], ["kwKind", true, 10240], ["kwKind", true, 20480]);
const kwRes = [];
for (const [src, split, cap] of configs) {
  const texts = src === "answer" ? turns.map((t) => t.answer) : turns.map((t) => keywordText(t, cap, src === "kwKind"));
  const t0 = performance.now(); const ix = bm25Index(texts, split); const buildMs = Math.round(performance.now() - t0);
  const rank = src === "ans|kw" ? (q) => fuse(bm25Rank(ansSplit, q), bm25Rank(ix, q), 1, 1, Infinity) : (q) => bm25Rank(ix, q);
  const row = { name: `${src}${cap ? cap / 1024 + "KB" : ""}${split ? "+split" : ""}`, bytes: texts.reduce((s, x) => s + Buffer.byteLength(x), 0), terms: ix.postings, tokens: ix.tokens, buildMs, groups: {} };
  const qms = [];
  for (const [g, list] of Object.entries(groups)) {
    const ranks = list.map((x) => { const a = performance.now(); const r = firstRank(rank(x.q), x.gold); qms.push(performance.now() - a); return r; });
    row.groups[g] = { ...agg(ranks), ranks: list.map((x, i) => `${x.q}=${ranks[i] ?? "-"}/${x.gold.size}`) };
  }
  qms.sort((a, b) => a - b); row.queryMsMedian = +qms[Math.floor(qms.length / 2)].toFixed(1);
  kwRes.push(row);
}

// ② 가중치(벡터 = answer 임베딩, 키워드 = 고른 구성)
let wRes = null;
const vf = path.join(arg.out, "vectors.f32"), qf = path.join(arg.out, "qvecs.json");
if (fs.existsSync(vf) && fs.existsSync(qf)) {
  const raw = fs.readFileSync(vf); const vecs = new Float32Array(raw.buffer, raw.byteOffset, raw.byteLength / 4); const dim = vecs.length / turns.length;
  const qv = JSON.parse(fs.readFileSync(qf, "utf8")); const skipped = []; // 질의 벡터가 없는 것(embed 이후 말뭉치가 바뀌어 B2 가 달라진 경우)
  const cap = Number(arg["kw-cap"]); const ix = bm25Index(turns.map((t) => keywordText(t, cap)), arg.split === "1");
  const W = [[1, 0], [3, 1], [2, 1], [1, 1], [1, 2], [1, 3], [0, 1]];
  const pre = Object.fromEntries(Object.entries(groups).map(([g, list]) => [g, list.filter((x) => qv[x.q] || !(skipped.push(x.q))).map((x) => ({ ...x, v: vectorRank(vecs, dim, qv[x.q]), k: arg["kw-fuse"] === "1" ? fuse(bm25Rank(ansSplit, x.q), bm25Rank(ix, x.q), 1, 1, Infinity) : bm25Rank(ix, x.q), shape: isIdentifierShaped(x.q) }))]));
  wRes = { keyword: `${arg["kw-fuse"] === "1" ? "ans|" : ""}kw${cap / 1024}KB${arg.split === "1" ? "+split" : ""}`, table: [], shapes: {}, skipped };
  for (const [g, list] of Object.entries(pre)) {
    wRes.shapes[g] = list.map((x) => `${x.q}=${x.shape ? "식별자" : "자연어"}`);
    for (const [a, b] of W) { const ranks = list.map((x) => firstRank(fuse(x.v, x.k, a, b), x.gold)); wRes.table.push({ group: g, w: `${a}:${b}`, ...agg(ranks), ranks: ranks.map((r) => r ?? "-").join(",") }); }
  }
  // 모양으로 가른 두 벌 조합
  wRes.routed = [];
  for (const nat of [[1, 0], [3, 1], [2, 1], [1, 1]]) for (const idf of [[1, 1], [1, 2], [1, 3], [0, 1]]) {
    const r = { nat: nat.join(":"), ident: idf.join(":") };
    for (const [g, list] of Object.entries(pre)) { const ranks = list.map((x) => { const [a, b] = x.shape ? idf : nat; return firstRank(fuse(x.v, x.k, a, b), x.gold); }); const s = agg(ranks); r[g] = `${s.hit1}/${s.hit3}/${s.mrr}`; }
    wRes.routed.push(r);
  }
}

const lost = groups.A.flatMap((x) => x.lost);
fs.writeFileSync(path.join(arg.out, "eval.json"), JSON.stringify({ turns: turns.length, lostGold: lost, keyword: kwRes, weights: wRes }, null, 2));
let md = `# session-search eval\n\nturns=${turns.length} · A(정답 있는 것)=${groups.A.length} · 사라진 판정 정답=${lost.length}\n\n## ① 키워드 본문\n\n| 구성 | 바이트 | 어휘 | 토큰 | 색인 ms | 질의 ms | ${Object.keys(groups).map((g) => `${g} h1/h3/h10/MRR`).join(" | ")} |\n|${"---|".repeat(6 + Object.keys(groups).length)}\n`;
for (const r of kwRes) md += `| ${r.name} | ${r.bytes} | ${r.terms} | ${r.tokens} | ${r.buildMs} | ${r.queryMsMedian} | ${Object.values(r.groups).map((s) => `${s.hit1}/${s.hit3}/${s.hit10}/${s.mrr}`).join(" | ")} |\n`;
for (const r of kwRes) md += `\n- ${r.name}: ${Object.entries(r.groups).filter(([g]) => g !== "A").map(([g, s]) => `${g} ${s.ranks.join(" ")}`).join(" · ")}\n  A ${r.groups.A.ranks.map((x) => x.split("=")[1]).join(" ")}`;
if (wRes) {
  md += `\n\n## ② 가중치 (키워드=${wRes.keyword}, 벡터 없어 뺀 질의 ${wRes.skipped.length})\n\n| 군 | w_vec:w_kw | n | hit@1 | hit@3 | MRR | 순위 |\n|---|---|---|---|---|---|---|\n`;
  for (const r of wRes.table) md += `| ${r.group} | ${r.w} | ${r.n} | ${r.hit1} | ${r.hit3} | ${r.mrr} | ${r.ranks} |\n`;
  md += `\n### 모양으로 가른 두 벌 (칸 = hit@1/hit@3/MRR)\n\n| 자연어 | 식별자 | ${Object.keys(groups).join(" | ")} |\n|${"---|".repeat(2 + Object.keys(groups).length)}\n`;
  for (const r of wRes.routed) md += `| ${r.nat} | ${r.ident} | ${Object.keys(groups).map((g) => r[g]).join(" | ")} |\n`;
  md += `\n### 식별자 모양 판정\n\n${Object.entries(wRes.shapes).map(([g, l]) => `- ${g}: ${l.join(" · ")}`).join("\n")}\n`;
}
fs.writeFileSync(path.join(arg.out, "eval.md"), md);
console.log(md);
