// 세션 내용 검색(DOCS/session-search-design.md §7~§9) — 키워드 검색 화면 · 없는 낱말 · MCP 토글 · 원본 없음 보존.
//
//   A. 키워드(화면): 가짜 Claude 세션(3턴, 고유 낱말은 가운데 턴에만)을 만들고 색인을 기다린 뒤 세션 기록 창에 낱말을 실제로
//      입력한다 → "내용에서 찾음" 구역에 그 턴이 뜬다(프롬프트 줄 · 일치 스니펫 · "원본 없음" 배지 없음 · 펼치면 "세션으로 가기").
//      IPC 로도 route=identifier · sessionId · turnNo=1 · sourceMissing=false.
//   B. 없는 낱말: 또 다른 무작위 낱말은 hit 0 — A 가 "무엇을 넣어도 뜬다"가 아님을 보인다.
//   D. MCP: search_sessions 는 설정(mcpSessionSearch)이 꺼져 있으면 목록에 없고 호출이 거절된다. 설정 화면의 체크박스를 눌러
//      저장하면(재시작 없이) 목록에 생기고 그 턴을 돌려준다. 다시 끄면 다시 거절.
//   C. 원본 없음: 세션 파일을 지운 뒤 다시 찾으면 같은 턴이 sourceMissing=true 로 남고, 화면에 "원본 없음" 배지가 뜨며
//      펼쳐도 "세션으로 가기"가 없다.
//
// **세션 루트는 앱 기동 때 정해진다**(`CLAUDE_CONFIG_DIR`/`~/.claude`) — 48 처럼 실제 `~/.claude/projects/<가짜 cwd 인코딩>/`
// 에 이 스위트의 jsonl 하나만 만들고 finally 에서 그 폴더만 지운다. 사용자의 실제 기록도 같이 색인되므로 모든 단언은
// **실행마다 새로 만든 낱말**로 좁힌 결과에만 건다. 낱말을 소스에 박으면 이 파일을 읽은 Claude 세션 기록에 남아 다음 회차에
// 사용자의 세션이 hit 으로 섞인다. 낱말은 `_`·대문자 없이 소문자+숫자만 — 조각 토큰(`gpv`·`needle`)이 생기면 식별자 길의
// 마지막 OR 단계가 조각으로 사용자의 기록을 끌어온다(search_tokens.rs push_ident_tokens). 숫자가 있어 식별자 질의다.
// 뜻 검색 모델은 받지도 지우지도 않는다 — 식별자 질의는 모델이 있어도 뜻 길을 타지 않는다.
import { createServer } from "node:net";
import { existsSync, mkdirSync, rmSync, unlinkSync, writeFileSync } from "node:fs";
import { randomUUID } from "node:crypto";
import { homedir, tmpdir } from "node:os";
import { join } from "node:path";

export const name = "세션 내용 검색 (키워드 화면 · 없는 낱말 · MCP search_sessions 토글 · 원본 없음 보존)";

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const J = JSON.stringify;

/** Claude Code 전사 폴더 이름 규약(`claude_usage.rs encode_project_dir` — 48 과 같다). */
const encodeDir = (p) => p.replace(/[/\\:.]/g, "-");
const rand36 = () => Math.random().toString(36).slice(2, 10).replace(/[^a-z0-9]/g, "");
/** 실행마다 새 낱말 — 소문자+숫자만(위 머리 주석). */
const freshWord = (tag) => `gpv${tag}${Date.now()}${rand36()}`;

// e2e 는 한국어 UI 로 돈다 — text-sessions.ts · text-settings.ts 의 값 그대로.
const T = {
  searchPlaceholder: "제목·프롬프트·대화·브랜치·경로·ID 검색 (띄어 쓰면 모두 포함)",
  scopeAll: "전체",
  contentHeading: "내용에서 찾음",
  matchedIn: "일치",
  sourceMissing: "원본 없음",
  goToSession: "세션으로 가기",
  mcpSessionSearch: "지난 세션 검색 허용",
  save: "저장",
};
const MCP_KEYS = ["mcpEnabled", "mcpPort", "mcpToken", "mcpAllowWrites", "mcpSessionSearch"];
const PREAMBLE = "Past conversation records";

async function until(fn, timeoutMs, stepMs = 400) {
  const t0 = Date.now();
  for (;;) {
    const v = await fn().catch(() => null);
    if (v) return v;
    if (Date.now() - t0 > timeoutMs) return null;
    await sleep(stepMs);
  }
}

const freePort = () =>
  new Promise((res, rej) => {
    const s = createServer();
    s.once("error", rej);
    s.listen(0, "127.0.0.1", () => {
      const { port } = s.address();
      s.close(() => res(port));
    });
  });

function input(cdp) {
  const mouse = (type, x, y, extra = {}) =>
    cdp._send("Input.dispatchMouseEvent", { type, x, y, button: "left", clickCount: 1, ...extra });
  const click = async ({ x, y }) => {
    await mouse("mouseMoved", x, y, { button: "none" });
    await mouse("mousePressed", x, y, { buttons: 1 });
    await mouse("mouseReleased", x, y);
  };
  const rectOf = (expr) =>
    cdp.eval(
      `(()=>{ const el=(${expr}); if(!el) return null; el.scrollIntoView({block:"center"});
         const b=el.getBoundingClientRect(); if(!b.width||!b.height) return null;
         return {x:b.left+b.width/2,y:b.top+b.height/2}; })()`,
    );
  const clickEl = async (expr) => {
    const at = await rectOf(expr);
    if (!at) return false;
    await click(at);
    return true;
  };
  // insertText 는 포커스 요소에 들어간다 — 창이 OS 전경이 아니면 autoFocus 가 안 먹을 수 있어 한 번 더 건다.
  const typeInto = async (expr, text) => {
    const ok = await cdp.eval(
      `(()=>{ const el=(${expr}); if(!el) return false; if(document.activeElement!==el) el.focus(); return document.activeElement===el; })()`,
    );
    if (!ok) return false;
    await cdp._send("Input.insertText", { text });
    return await cdp.eval(`(()=>{ const el=(${expr}); return !!el && el.value===${J(text)}; })()`);
  };
  return { clickEl, typeInto };
}

// ── 화면 조각(세션 기록 창) ──
const SEARCH_INPUT = `document.querySelector('input[placeholder=${J(T.searchPlaceholder)}]')`;
const SCOPE_ALL = `[...document.querySelectorAll('[role="tab"]')].find(b=>b.textContent.trim().startsWith(${J(T.scopeAll)}))`;
const CONTENT_SECTION = `[...document.querySelectorAll('section')].find(s=>(s.firstElementChild?.textContent||'').includes(${J(T.contentHeading)}))`;
const rowFor = (word) => `[...((${CONTENT_SECTION})?.querySelectorAll('button[aria-expanded]') ?? [])].find(b=>b.textContent.includes(${J(word)}))`;
/** 행 버튼 + 펼친 영역(같은 부모) — 배지 · 스니펫 · "세션으로 가기" 유무. */
const rowState = (word) => `(()=>{ const b=(${rowFor(word)}); if(!b) return null; const box=b.parentElement;
  return { text: b.textContent, expanded: b.getAttribute('aria-expanded'),
    missingBadge: [...b.querySelectorAll('span')].some(s=>s.textContent.trim()===${J(T.sourceMissing)}),
    snippet: [...b.querySelectorAll('div')].map(d=>d.textContent).find(t=>t.startsWith(${J(T.matchedIn)})) ?? null,
    answerShown: !!box.querySelector('.whitespace-pre-wrap'),
    goTo: [...box.querySelectorAll('button')].some(x=>x.textContent.includes(${J(T.goToSession)})) }; })()`;

export async function run({ cdp, report: r, fix }) {
  if (!(await cdp.eval(`!!(window.__gpv && window.__gpv.ui && window.__gpv.queryClient)`).catch(() => false))) {
    r.skip("세션 내용 검색", "window.__gpv 미노출(dev 빌드 아님) — 스킵");
    return;
  }
  const io = input(cdp);
  const NEEDLE = freshWord("needle");
  const ABSENT = freshWord("absent");
  const sessionId = randomUUID();
  // 존재하지 않는 가짜 작업 경로 — 전사 폴더 이름만 여기서 나온다(등록 프로젝트 밖이라 화면 범위는 "전체").
  const fakeCwd = join(tmpdir(), `gpv-e2e-sessearch-${rand36()}`);
  const transcriptDir = join(homedir(), ".claude", "projects", encodeDir(fakeCwd));
  const transcript = join(transcriptDir, `${sessionId}.jsonl`);
  let createdDir = false;
  let mcpTouched = false;
  const s0 = await cdp.invoke("get_settings");

  const query = (q) => cdp.invoke("session_search_query", { query: q, limit: 50 }, { timeoutMs: 30000 });
  const mine = (res) => (res?.hits ?? []).filter((h) => h.sessionId === sessionId);
  const openHistory = async () => {
    await cdp.eval(`(window.__gpv.ui.getState().closeSessionHistory(), true)`);
    await sleep(200);
    await cdp.eval(`(window.__gpv.ui.getState().openSessionHistory("e2e-sessearch", ${J(fix?.projectId ?? "")}), true)`);
    return !!(await until(() => cdp.eval(`!!(${SEARCH_INPUT})`), 10000, 200));
  };
  /** 창을 열고 "전체" 범위를 눌러 낱말을 친다 → 그 낱말의 행 상태(시한 안에 안 뜨면 null). */
  const searchOnScreen = async (word, wait = (s) => !!s) => {
    if (!(await openHistory())) return { opened: false, typed: false, row: null };
    await until(() => io.clickEl(SCOPE_ALL), 5000, 250);
    const typed = await io.typeInto(SEARCH_INPUT, word);
    const row = await until(async () => {
      const s = await cdp.eval(rowState(word));
      return wait(s) ? s : null;
    }, 30000, 400);
    return { opened: true, typed, row };
  };

  try {
    // ── 픽스처: 3턴, 고유 낱말은 가운데 턴(turn 1)에만 ──
    if (!r.check("픽스처 폴더가 아직 없다(무작위 이름)", !existsSync(transcriptDir), transcriptDir)) return;
    mkdirSync(transcriptDir, { recursive: true });
    createdDir = true;
    const base = Date.now() - 10 * 60_000;
    const at = (min) => new Date(base + min * 60_000).toISOString();
    const user = (text, min) => ({ type: "user", isSidechain: false, sessionId, cwd: fakeCwd, timestamp: at(min), message: { role: "user", content: text } });
    const reply = (text, min) => ({
      type: "assistant", isSidechain: false, sessionId, cwd: fakeCwd, timestamp: at(min),
      message: { role: "assistant", model: "claude-opus-5-5", content: [{ type: "text", text }] },
    });
    const PROMPT1 = `지어낸 질문 — 빌드 캐시 폴더 ${NEEDLE} 는 어디서 정리했지?`;
    const lines = [
      user("지어낸 첫 질문: 색인 픽스처의 첫 턴입니다.", 0),
      reply("지어낸 첫 답: 여기에는 찾을 낱말이 없습니다.", 1),
      user(PROMPT1, 2),
      reply(`지어낸 답: ${NEEDLE} 는 빌드 스크립트 끝에서 지운다.`, 3),
      user("지어낸 셋째 질문: 마지막 턴입니다.", 4),
      reply("지어낸 셋째 답: 끝.", 5),
    ];
    writeFileSync(transcript, `${lines.map((l) => J(l)).join("\n")}\n`);

    // ── 색인 대기: 사용자의 실제 기록 전체가 처음 색인된다(최신 파일부터라 픽스처는 앞쪽) ──
    const t0 = Date.now();
    let first = null;
    let sawIndexing = false;
    let tHit = null;
    for (;;) {
      first = await query(NEEDLE).catch(() => null);
      if (first?.indexing) sawIndexing = true;
      if (mine(first).length) {
        tHit = Date.now() - t0;
        break;
      }
      // 회차가 끝났는데도 없다 = 색인이 그 턴을 못 넣었다 — 시한까지 기다리지 않는다.
      const st = await cdp.invoke("session_search_status").catch(() => null);
      if (Date.now() - t0 > 5000 && first && !first.indexing && st && !st.indexing) break;
      if (Date.now() - t0 > 240_000) break;
      await sleep(2000);
    }
    const done = await until(async () => {
      const st = await cdp.invoke("session_search_status");
      return st.indexing ? null : st;
    }, 300_000, 2000);
    console.log(
      `  (80) 색인: 픽스처 턴까지 ${tHit === null ? "못 찾음" : `${(tHit / 1000).toFixed(1)}s`} · 회차 끝까지 ${((Date.now() - t0) / 1000).toFixed(1)}s` +
        ` · 진행 표시 ${sawIndexing ? "봄" : "못 봄"} · ${done ? `턴 ${done.turns} · 파일 ${done.files} · 모델 ${done.modelInstalled ? "있음" : "없음"}` : "300초 안에 안 끝남"}`,
    );

    // ── A. IPC ──
    const resA = await query(NEEDLE);
    const hitsA = mine(resA);
    const hA = hitsA[0];
    r.check("A IPC: 고유 낱말 질의는 식별자 길(route=identifier)", resA.route === "identifier", `route=${resA.route}`);
    r.check(
      "A IPC: 그 세션에서 걸린 턴은 낱말이 든 가운데 턴 하나(turnNo=1)",
      hitsA.length === 1 && hA.turnNo === 1 && hA.agent === "claude",
      J(hitsA.map((h) => [h.agent, h.turnNo])),
    );
    r.check(
      "A IPC: 낱말로 좁힌 hit 은 전부 이 픽스처 세션 것",
      resA.hits.length > 0 && resA.hits.every((h) => h.sessionId === sessionId),
      `hits=${resA.hits.length}`,
    );
    r.check("A IPC: sourceMissing=false · cwd = 픽스처 작업 경로", hA?.sourceMissing === false && hA?.cwd === fakeCwd, J(hA && { sourceMissing: hA.sourceMissing, cwd: hA.cwd }));
    r.check(
      "A IPC: answerText 는 그 턴의 프롬프트 + 마지막 답 · 일치 스니펫에 낱말",
      !!hA && hA.answerText.startsWith(PROMPT1) && hA.answerText.includes("빌드 스크립트 끝에서") && (hA.matchSnippet ?? "").includes(NEEDLE),
      J(hA && { answerHead: hA.answerText.slice(0, 20), snippet: !!hA.matchSnippet }),
    );

    // ── A. 화면 ──
    const scrA = await searchOnScreen(NEEDLE);
    r.check("A 화면: 세션 기록 창이 열리고 검색창에 낱말이 들어간다", scrA.opened && scrA.typed, J({ opened: scrA.opened, typed: scrA.typed }));
    const rowA = scrA.row;
    r.check(
      "A 화면: '내용에서 찾음' 구역에 그 턴의 행 — 프롬프트 줄이 보인다",
      !!rowA && rowA.text.includes("빌드 캐시 폴더") && rowA.text.includes("어디서 정리했지"),
      rowA ? "행 있음" : "행 없음",
    );
    r.check("A 화면: 행에 일치 스니펫(낱말 포함)", !!rowA?.snippet && rowA.snippet.includes(NEEDLE), rowA?.snippet ? "스니펫 있음" : "스니펫 없음");
    r.check("A 화면: 원본이 있을 때는 '원본 없음' 배지가 없다", rowA?.missingBadge === false, J(rowA && { missingBadge: rowA.missingBadge }));
    if (rowA) {
      await io.clickEl(rowFor(NEEDLE));
      const openA = await until(async () => {
        const s = await cdp.eval(rowState(NEEDLE));
        return s?.expanded === "true" && s.answerShown ? s : null;
      }, 5000, 200);
      r.check("A 화면: 행을 누르면 펼쳐지고 '세션으로 가기'가 있다", !!openA && openA.goTo === true, J(openA && { expanded: openA.expanded, goTo: openA.goTo }));
    }

    // ── B. 없는 낱말 ──
    const resB = await query(ABSENT);
    r.check("B: 다른 무작위 낱말은 hit 0(식별자 길)", resB.route === "identifier" && resB.hits.length === 0, `route=${resB.route} hits=${resB.hits.length}`);

    // ── D. MCP search_sessions 토글 ──
    // 세션 기록 창이 열린 채면 설정 창의 체크박스 클릭이 그 창에 먹힌다(첫 회차 "체크박스가 안 바뀐다").
    await cdp.eval(`(window.__gpv.ui.getState().closeSessionHistory(), true)`);
    await sleep(300);
    await mcpBlock({ cdp, r, io, needle: NEEDLE, sessionId, fakeCwd, onTouch: () => (mcpTouched = true) });

    // ── C. 원본 없음 ──
    await cdp.eval(`(window.__gpv.ui.getState().closeSessionHistory(), true)`);
    unlinkSync(transcript);
    // 회차가 끝나고 15초 안의 질의는 파일을 다시 나열하지 않는다(mod.rs SESSION_SYNC_MIN_INTERVAL) — 그 뒤 회차가 사라짐을 적는다.
    const tC = Date.now();
    const resC = await until(async () => {
      const res = await query(NEEDLE);
      return mine(res)[0]?.sourceMissing === true ? res : null;
    }, 120_000, 2000);
    console.log(`  (80) 원본 지운 뒤 sourceMissing 반영까지 ${((Date.now() - tC) / 1000).toFixed(1)}s`);
    const hitsC = mine(resC);
    r.check(
      "C IPC: 원본을 지워도 같은 턴이 남고 sourceMissing=true",
      hitsC.length === 1 && hitsC[0].turnNo === 1 && hitsC[0].sourceMissing === true && hitsC[0].answerText.startsWith(PROMPT1),
      J(hitsC.map((h) => [h.turnNo, h.sourceMissing])),
    );
    const scrC = await searchOnScreen(NEEDLE, (s) => !!s && s.missingBadge);
    const rowC = scrC.row;
    r.check("C 화면: 다시 찾으면 그 행에 '원본 없음' 배지", rowC?.missingBadge === true, rowC ? "행 있음" : "배지 달린 행 없음");
    if (rowC) {
      await io.clickEl(rowFor(NEEDLE));
      const openC = await until(async () => {
        const s = await cdp.eval(rowState(NEEDLE));
        return s?.expanded === "true" && s.answerShown ? s : null;
      }, 5000, 200);
      r.check("C 화면: 펼치면 본문은 보이고 '세션으로 가기'는 없다", !!openC && openC.goTo === false, J(openC && { expanded: openC.expanded, goTo: openC.goTo }));
    }
  } catch (e) {
    r.check("세션 내용 검색 (예외)", false, e.message);
  } finally {
    await cdp.eval(`(window.__gpv.ui.getState().closeSessionHistory(), window.__gpv.ui.getState().setSettingsOpen(false), true)`).catch(() => {});
    if (mcpTouched) {
      // 원래 MCP 다섯 값만 되돌린다(그 사이 다른 설정은 건드리지 않는다). 원래 꺼져 있었으면 서버도 내려간다.
      const cur = await cdp.invoke("get_settings").catch(() => null);
      const back = cur && (await cdp.try("set_settings", { settings: { ...cur, ...Object.fromEntries(MCP_KEYS.map((k) => [k, s0[k]])) } }));
      const s1 = await cdp.invoke("get_settings").catch(() => null);
      r.check(
        "E 설정 원복: MCP 다섯 값이 처음과 같다",
        !!back?.ok && !!s1 && MCP_KEYS.every((k) => s1[k] === s0[k]),
        J(s1 && Object.fromEntries(MCP_KEYS.filter((k) => k !== "mcpToken").map((k) => [k, s1[k]]))),
      );
    }
    if (createdDir) {
      if (existsSync(transcript)) unlinkSync(transcript);
      // 이 스위트가 만든 그 폴더 하나만 — 안에는 위 jsonl 하나뿐이었다.
      rmSync(transcriptDir, { recursive: true, force: true, maxRetries: 5 });
      r.check("E 정리: ~/.claude/projects 의 픽스처 폴더가 지워졌다", !existsSync(transcriptDir), transcriptDir);
    }
  }
}

async function mcpBlock({ cdp, r, io, needle, sessionId, fakeCwd, onTouch }) {
  const TOKEN = `gpv-e2e-sessearch-token-${Date.now()}`;
  let port = 0;
  let seq = 0;
  const rpc = async (method, params) => {
    const res = await fetch(`http://127.0.0.1:${port}/mcp`, {
      method: "POST",
      headers: { "content-type": "application/json", authorization: `Bearer ${TOKEN}` },
      body: J({ jsonrpc: "2.0", id: ++seq, method, params }),
    });
    return res.json();
  };
  const listed = async () => ((await rpc("tools/list", {})).result?.tools ?? []).some((t) => t.name === "search_sessions");
  const call = async () => {
    const body = await rpc("tools/call", { name: "search_sessions", arguments: { query: needle } });
    return { isError: body?.result?.isError === true, text: body?.result?.content?.[0]?.text ?? J(body) };
  };
  const refusedNow = async (label) => {
    r.check(`D ${label}: tools/list 에 search_sessions 가 없다`, (await listed()) === false);
    const c = await call();
    r.check(
      `D ${label}: tools/call search_sessions → isError 거절("turned off") · 결과 없음`,
      c.isError && c.text.includes("turned off") && !c.text.includes(sessionId),
      c.text.slice(0, 120),
    );
  };
  // 설정 › AI › MCP 서버의 "지난 세션 검색 허용" 체크박스를 실제로 눌러 저장한다 — 저장되면 대화상자가 닫힌다.
  const BOX = `[...document.querySelectorAll('label')].find(l=>l.textContent.includes(${J(T.mcpSessionSearch)}))?.querySelector('input[type="checkbox"]')`;
  const SAVE = `(()=>{ const bs=[...((${BOX})?.closest('.fixed.inset-0')?.querySelectorAll('button') ?? [])].filter(b=>b.textContent.trim()===${J(T.save)}); return bs[bs.length-1] ?? null; })()`;
  const toggleViaSettings = async (want) => {
    // 설정 폼은 열 때 ["settings"] 캐시로 채운다 — IPC 로 바꾼 MCP 값이 캐시에 들어온 뒤 연다(settings://changed 무효화).
    await until(
      () => cdp.eval(`(window.__gpv.queryClient.getQueryData(["settings"])?.mcpPort === ${port})`),
      8000,
      200,
    );
    // AI 는 하위 탭으로 나뉜다 — MCP 서버 탭으로 바로 연다.
    await cdp.eval(`(window.__gpv.ui.getState().openSettings("ai", "mcp"), true)`);
    const ready = await until(() => cdp.eval(`(()=>{ const b=(${BOX}); return !!b && !b.disabled; })()`), 10000, 200);
    if (!ready) return { ok: false, why: "체크박스가 없거나 꺼져 있다" };
    if ((await cdp.eval(`(${BOX}).checked`)) !== want) await io.clickEl(BOX);
    const flipped = await until(async () => (await cdp.eval(`(${BOX})?.checked`)) === want, 3000, 100);
    if (!flipped) return { ok: false, why: "체크박스가 안 바뀐다" };
    await io.clickEl(SAVE);
    const closed = await until(async () => (await cdp.eval(`window.__gpv.ui.getState().settingsOpen`)) === false, 8000, 200);
    const saved = (await cdp.invoke("get_settings")).mcpSessionSearch;
    return { ok: !!closed && saved === want, why: `닫힘=${!!closed} 저장값=${saved}` };
  };

  try {
    port = await freePort();
    const cur = await cdp.invoke("get_settings");
    onTouch();
    await cdp.invoke("set_settings", {
      settings: { ...cur, mcpEnabled: true, mcpPort: port, mcpToken: TOKEN, mcpSessionSearch: false },
    });
    const st = await cdp.invoke("mcp_status");
    if (!r.check("D MCP 서버 켜짐(mcp_status)", st.running && st.port === port, J(st))) return;

    await refusedNow("꺼짐(기본)");

    const on = await toggleViaSettings(true);
    if (!r.check("D 설정 화면에서 '지난 세션 검색 허용'을 눌러 저장 → mcpSessionSearch=true", on.ok, on.why)) return;
    r.check("D 켜짐(재시작 없이): tools/list 에 search_sessions", (await listed()) === true);
    const c = await call();
    r.check(
      "D 켜짐: search_sessions 가 그 턴을 돌려준다(머리말 · session · turn 1 · identifier · cwd · 프롬프트)",
      !c.isError &&
        c.text.startsWith(PREAMBLE) &&
        c.text.includes(`| cwd ${fakeCwd} | session ${sessionId} | turn 1 | matched by identifier`) &&
        c.text.includes("빌드 캐시 폴더"),
      c.isError ? c.text.slice(0, 160) : `${c.text.length}자`,
    );
    r.check("D 켜짐: 원본이 있으니 '삭제됨' 표시가 없다", !c.text.includes("original session file deleted"));

    const off = await toggleViaSettings(false);
    if (!r.check("D 설정 화면에서 다시 끄고 저장 → mcpSessionSearch=false", off.ok, off.why)) return;
    await refusedNow("다시 꺼짐");
  } catch (e) {
    r.check("D MCP search_sessions (예외)", false, e.message);
  } finally {
    await cdp.eval(`(window.__gpv.ui.getState().setSettingsOpen(false), true)`).catch(() => {});
  }
}
