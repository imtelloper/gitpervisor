// 토큰화 · BM25 · 가중 RRF · 코사인 · 식별자 모양 판정(설계 §4.1 · §5). extract/embed/eval 이 같이 쓴다.
import fs from "node:fs";
import path from "node:path";

// split=false: 1차 실측 규칙 그대로(소문자 [a-z0-9_]+ + 한글 바이그램).
// split=true : 식별자는 통째 + `_` 조각 + camelCase 조각도 넣는다 — "clone" 으로 try_clone 을 찾게.
// 대소문자 경계를 보려면 소문자로 바꾸기 전에 잘라야 해서 정규식이 [A-Za-z0-9_] 다.
export function tokenize(s, split = false) {
  const out = [];
  for (const m of s.matchAll(/[A-Za-z0-9_]+|[가-힣]+/g)) {
    const t = m[0];
    if (/^[가-힣]/.test(t)) {
      if (t.length === 1) out.push(t); else for (let i = 0; i + 1 < t.length; i++) out.push(t.slice(i, i + 2));
      continue;
    }
    const whole = t.toLowerCase(); out.push(whole);
    if (!split) continue;
    const parts = t.split("_").flatMap((p) => p.split(/(?<=[a-z0-9])(?=[A-Z])|(?<=[A-Z])(?=[A-Z][a-z])/)).map((p) => p.toLowerCase()).filter(Boolean);
    if (parts.length > 1) for (const p of new Set(parts)) if (p !== whole) out.push(p);
  }
  return out;
}

export function bm25Index(texts, split = false) {
  const tf = [], df = new Map(), len = [];
  for (const s of texts) {
    const m = new Map(); const toks = tokenize(s, split);
    for (const t of toks) m.set(t, (m.get(t) || 0) + 1);
    for (const t of m.keys()) df.set(t, (df.get(t) || 0) + 1);
    tf.push(m); len.push(toks.length);
  }
  return { tf, df, len, avgdl: len.reduce((a, b) => a + b, 0) / Math.max(1, len.length), split, postings: df.size, tokens: len.reduce((a, b) => a + b, 0) };
}

const order = (s) => Array.from(s.keys()).sort((a, b) => s[b] - s[a]);

export function bm25Rank(ix, q, k1 = 1.2, b = 0.75) {
  const N = ix.tf.length; const s = new Float64Array(N);
  for (const t of new Set(tokenize(q, ix.split))) {
    const n = ix.df.get(t); if (!n) continue;
    const idf = Math.log(1 + (N - n + 0.5) / (n + 0.5));
    for (let i = 0; i < N; i++) { const f = ix.tf[i].get(t); if (f) s[i] += idf * f * (k1 + 1) / (f + k1 * (1 - b + b * ix.len[i] / ix.avgdl)); }
  }
  return order(s).filter((i) => s[i] > 0); // 하나도 안 겹친 턴은 "못 찾음"
}

export function vectorRank(vecs, dim, qv) {
  const N = vecs.length / dim; const s = new Float64Array(N);
  for (let i = 0; i < N; i++) { let d = 0; const o = i * dim; for (let k = 0; k < dim; k++) d += vecs[o + k] * qv[k]; s[i] = d; }
  return order(s);
}

// 설계 §5: 한쪽 상위 50 밖이면 그 항은 0.
export function fuse(vec, kw, wVec, wKw, top = 50) {
  const s = new Map();
  if (wVec) vec.slice(0, top).forEach((id, i) => s.set(id, (s.get(id) || 0) + wVec / (60 + i + 1)));
  if (wKw) kw.slice(0, top).forEach((id, i) => s.set(id, (s.get(id) || 0) + wKw / (60 + i + 1)));
  return [...s.keys()].sort((a, b) => s.get(b) - s.get(a));
}

// 공백·한글 없음 + (`_` | 대소문자 섞임 | 숫자) 중 하나.
export const isIdentifierShaped = (q) => !/\s|[가-힣]/.test(q) && (/_/.test(q) || (/[a-z]/.test(q) && /[A-Z]/.test(q)) || /[0-9]/.test(q));

// B2: 1차와 같은 방식으로 말뭉치(answer)에서 1~3턴에만 나오는 10자 이상 식별자를 고르게 12개.
export function pickRareIdentifiers(answers, n = 12) {
  const df = new Map();
  answers.forEach((a, i) => { for (const t of new Set(a.match(/\b(?:[A-Za-z][A-Za-z0-9]*_[A-Za-z0-9_]+|[a-z]+[A-Z][A-Za-z0-9]+)\b/g) || [])) if (t.length >= 10) (df.get(t) || df.set(t, new Set()).get(t)).add(i); });
  const cand = [...df].filter(([, s]) => s.size <= 3).map(([t]) => t).sort();
  const step = Math.floor(cand.length / n); return Array.from({ length: n }, (_, k) => cand[k * step]);
}

export const loadTurns = (dir) => fs.readFileSync(path.join(dir, "turns.jsonl"), "utf8").trim().split("\n").map(JSON.parse);

// 상한 cap 바이트까지 kw 조각을 잇는다. byKind=false 면 시간 순(뒤를 자른다),
// true 면 프롬프트 → assistant 글 → 서브에이전트 보고 → 도구 입력 순(도구 입력부터 잘린다).
const KIND_ORDER = { prompt: 0, asst: 1, sub: 2, tool: 3 };
export function keywordText(turn, cap, byKind = false) {
  let s = "";
  const segs = byKind ? [...turn.kw].sort((a, b) => KIND_ORDER[a[0]] - KIND_ORDER[b[0]]) : turn.kw;
  for (const [, t] of segs) { s += (s ? "\n" : "") + t; if (Buffer.byteLength(s) >= cap) break; }
  const b = Buffer.from(s); return b.length > cap ? b.subarray(0, cap).toString().replace(/�$/, "") : s;
}

// 자체 점검: node tests/bench/session-search/rank.mjs
if (process.argv[1] && import.meta.url.endsWith(process.argv[1].replaceAll("\\", "/").split("/").pop())) {
  const assert = (await import("node:assert/strict")).default;
  assert.deepEqual(tokenize("scheduleSizeResync 서식"), ["schedulesizeresync", "서식"]);
  assert.deepEqual(tokenize("scheduleSizeResync try_clone", true), ["schedulesizeresync", "schedule", "size", "resync", "try_clone", "try", "clone"]);
  assert.deepEqual(tokenize("HTTPServer", true), ["httpserver", "http", "server"]);
  assert.deepEqual(tokenize("세션검색"), ["세션", "션검", "검색"]);
  for (const q of ["try_clone", "GPV_DATA_DIR", "resumeFromRunId", "os112"]) assert.ok(isIdentifierShaped(q), q);
  for (const q of ["clone", "os error 112", "앱이 멈춘 원인", "try_clone 원인"]) assert.ok(!isIdentifierShaped(q), q);
  assert.deepEqual(fuse([1, 2], [2, 3], 1, 1), [2, 1, 3]);
  console.log("rank.mjs ok");
}
