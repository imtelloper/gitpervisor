// 채팅 보기 — 터미널 칸을 대화로 보고, 거기서 말하고, 승인은 드러난 진짜 터미널에서 한다(DOCS/agent-chat-view-design.md).
//
// 질문은 카드로 답하고(키는 앱이 화면을 보며 누른다), 화면이 예상과 다르면 한 키도 누르지 않고 터미널을 드러낸다.
//
// 가짜 Claude(lib/fake-claude.mjs)를 앱 터미널에서 띄운다. 가짜는 받은 키를 한 덩어리씩 파일에 적는다 — "무엇이 터미널로 들어갔나"를 앱이
// 아니라 받는 쪽에서 잰다. 가장 위험한 결함은 승인 창에 Enter 가 새는 것이다(그 Enter 가 승인이 된다).
// 세션 루트는 앱 기동 때 정해지므로(80 과 같다) 실제 ~/.claude 아래에 자기 폴더 · 자기 파일만 만들고 지운다.
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { homedir, tmpdir } from "node:os";
import { join, resolve } from "node:path";

import { createMinimalRepo } from "../lib/git-fixture.mjs";

export const name = "채팅 보기 (전환 · 대화 · 수정 내용 · 파일 열기 · 자동 완성 · 눈금 · 보내기 · 승인 창 드러내기 · 질문 카드 · 확인 안 되면 안 누름 · 끝나면 걷힘)";

const J = JSON.stringify;
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const poll = async (fn, ok = Boolean, tries = 60, ms = 200) => {
  let v;
  for (let i = 0; i < tries; i++) {
    v = await Promise.resolve(fn()).catch(() => null);
    if (ok(v)) return v;
    await sleep(ms);
  }
  return v;
};

export async function run({ cdp, report: r }) {
  if (!(await cdp.eval(`!!(window.__gpv && window.__gpv.terminals && window.__gpv.term && window.__gpv.queryClient)`))) {
    r.skip("채팅 보기", "window.__gpv 미노출(dev 빌드 아님) — 스킵");
    return;
  }
  const mini = createMinimalRepo();
  mkdirSync(join(mini.repo, "src"), { recursive: true });
  writeFileSync(join(mini.repo, "src", "a.ts"), "// 첫 줄\n// 새 줄\n");
  const work = mkdtempSync(join(tmpdir(), "gpv-e2e-chat-"));
  const log = join(work, "keys.log");
  const root = process.env.CLAUDE_CONFIG_DIR || join(homedir(), ".claude");
  const session = `gpv-e2e-chat-${process.pid}`;
  const folder = `-${session}`;
  const origSelected = await cdp.eval(`window.__gpv.ui.getState().selectedProjectId`);
  let pid = null;
  let term = null;

  const keys = () => (existsSync(log) ? readFileSync(log, "utf8").trim().split("\n").filter(Boolean).map((l) => JSON.parse(l)) : []);
  const CHAT = () => `document.querySelector('[data-agent-chat="${term.paneId}"]')`;
  const chatText = () => cdp.eval(`${CHAT()}?.innerText ?? null`);
  const chatState = () => cdp.eval(`${CHAT()}?.dataset.agentChatState ?? null`);
  const draft = () => cdp.eval(`${CHAT()}?.querySelector('textarea')?.value ?? null`);
  const termInput = (d) => cdp.eval(`window.__gpv.term.get(${J(term.paneId)}).term.input(${J(d)})`);
  const size = () => cdp.eval(`(()=>{ const t=window.__gpv.term.get(${J(term.paneId)}).term; return t.cols+'x'+t.rows; })()`);
  const button = (title) => `[...document.querySelectorAll('button[title=${J(title)}]')].find(b=>b.getBoundingClientRect().width>0)`;
  /** 왼쪽에 가까운 자리를 누른다 — 오른쪽 아래에는 앱의 알림 카드가 뜬다. */
  const click = async (expr, { park = true } = {}) => {
    // 마우스가 단추 위에 남아 있으면 호버 메뉴가 떠 있고, 그동안 그 단추의 title 이 비어 셀렉터가 못 찾는다.
    if (park) await cdp._send("Input.dispatchMouseEvent", { type: "mouseMoved", x: 2, y: 2, button: "none" });
    const b = await poll(() => cdp.eval(`(()=>{ const el=${expr}; if(!el) return null; const b=el.getBoundingClientRect(); return b.width?{x:b.left+Math.min(b.width/2,60),y:b.top+b.height/2}:null; })()`));
    if (!b) return false;
    await cdp._send("Input.dispatchMouseEvent", { type: "mouseMoved", ...b, button: "none" });
    await cdp._send("Input.dispatchMouseEvent", { type: "mousePressed", ...b, button: "left", buttons: 1, clickCount: 1 });
    await cdp._send("Input.dispatchMouseEvent", { type: "mouseReleased", ...b, button: "left", clickCount: 1 });
    return true;
  };
  const type = (text) => cdp._send("Input.insertText", { text });
  const enter = async (modifiers = 0) => {
    const k = { key: "Enter", code: "Enter", windowsVirtualKeyCode: 13, modifiers };
    await cdp._send("Input.dispatchKeyEvent", { type: "keyDown", text: "\r", ...k });
    await cdp._send("Input.dispatchKeyEvent", { type: "keyUp", ...k });
  };
  const press = async (key, windowsVirtualKeyCode) => {
    await cdp._send("Input.dispatchKeyEvent", { type: "keyDown", key, code: key, windowsVirtualKeyCode });
    await cdp._send("Input.dispatchKeyEvent", { type: "keyUp", key, code: key, windowsVirtualKeyCode });
  };
  const paste = (t) => `\x1b[200~${t}\x1b[201~`;
  const refreshTerms = () => cdp.eval(`window.__gpv.queryClient.invalidateQueries({ queryKey: ["agent-chat-terms"] })`);

  try {
    pid = (await cdp.invoke("add_project", { path: mini.repo }, { timeoutMs: 30000 })).id;
    await cdp.eval(`window.__gpv.queryClient.invalidateQueries({ queryKey: ["projects"] })`);
    await cdp.eval(`(()=>{ const u=window.__gpv.ui.getState(); u.setAggregateOpen(false); u.selectProject(${J(pid)}); })()`);
    term = await cdp.eval(`window.__gpv.terminals.getState().openTerminal(${J(pid)})`);
    const screen = () => cdp.eval(`(()=>{ const b=window.__gpv.term.get(${J(term.paneId)})?.term.buffer.active; if(!b) return ""; let o=""; for(let y=0;y<b.length;y++) o+=(b.getLine(y)?.translateToString(true)||"")+"\\n"; return o; })()`);
    await poll(screen, (t) => /\S/.test(t || ""), 100);
    r.check("에이전트가 없는 터미널에는 전환 버튼이 없다", !(await cdp.eval(`!!${button("채팅으로 보기")}`)));

    const args = [resolve("tests/e2e/lib/fake-claude.mjs"), root, folder, session, log];
    await termInput(`node ${args.map((a) => `"${a}"`).join(" ")}\r`);
    if (!r.check("전제: 가짜 에이전트가 떴다", /가짜 Claude Code/.test((await poll(screen, (t) => /가짜 Claude Code/.test(t || ""), 150)) || ""))) return;
    const shown = await poll(async () => (await refreshTerms(), cdp.eval(`!!${button("채팅으로 보기")}`)), Boolean, 40, 500);
    if (!r.check("에이전트가 돌면 전환 버튼이 뜬다", !!shown)) return;

    // ── 대화 ─────────────────────────────────────────────────────────
    const before = await size();
    await click(button("채팅으로 보기"));
    const first = await poll(chatText, (t) => /고쳤습니다/.test(t || ""));
    r.check("누르면 지난 대화가 보인다", /빌드해줘[\s\S]*고쳤습니다/.test(first || ""), J((first || "").slice(0, 200)));
    r.check("도구 호출은 한 줄로 접고 실패는 접혀 있어도 센다", /도구 2개\s*· 파일 1개 수정\s*· 1개 실패/.test(first || "") && !/Bash/.test(first || ""), J((first || "").slice(0, 200)));
    r.check("답 속의 외부 그림은 그리지 않는다(밖으로 요청이 나간다)", (await cdp.eval(`${CHAT()}.querySelectorAll('img').length`)) === 0);
    await cdp._send("Input.dispatchMouseEvent", { type: "mouseMoved", x: 2, y: 2, button: "none" }); // 단추 위에 있으면 title 이 빈다
    const bar = await poll(() => cdp.eval(`(()=>{ const s=${CHAT()}.querySelector('[role="log"]'); return { under: ${button("터미널로 보기")}.closest('.absolute').getBoundingClientRect().bottom, first: s.querySelector('[data-chat-row]').getBoundingClientRect().top + s.scrollTop }; })()`));
    r.check("칸 위쪽 도구 줄이 첫 말을 가리지 않는다", bar?.first >= bar?.under, J(bar));
    r.check("터미널 크기는 그대로다", (await size()) === before, `${before} → ${await size()}`);
    await click(`[...${CHAT()}.querySelectorAll('summary')][0]`);
    const run1 = await poll(chatText, (t) => /Bash\s*npm run build/.test(t || ""));
    r.check("펼치면 명령과 실패 표시가 보인다", /Bash\s*npm run build\s*실패/.test(run1 || ""), J((run1 || "").slice(0, 300)));

    r.check("고친 도구에는 늘고 준 줄 수가 보인다", /Edit\s*src\/a\.ts\s*\+1\s*−1/.test(run1 || ""), J((run1 || "").slice(0, 300)));
    await click(`[...${CHAT()}.querySelectorAll('summary')].find(s=>/^Edit/.test(s.innerText))`);
    const diff = await poll(chatText, (t) => /새 줄/.test(t || ""));
    r.check("펼치면 뺀 줄과 넣은 줄이 보인다", /-\s*옛 줄[\s\S]*2\s*\+\s*새 줄/.test(diff || ""), J((diff || "").slice(0, 400)));

    // ── 파일 열기 ─────────────────────────────────────────────────────
    r.check("명령은 파일 링크가 아니다", (await cdp.eval(`[...${CHAT()}.querySelectorAll('code[data-chat-file]')].map(c=>c.dataset.chatFile).join()`)) === "src/a.ts:2,gpv-none.ts");
    const tab = await cdp.eval(`window.__gpv.terminals.getState().activeTab[${J(pid)}]`);
    await click(`${CHAT()}.querySelector('code[data-chat-file="src/a.ts:2"]')`);
    const viewed = await poll(() => cdp.eval(`window.__gpv.ui.getState().viewerTabs.find(t=>t.outerId===${J(pid)})?.target ?? null`));
    r.check("답 속의 경로를 누르면 앱 뷰어가 그 줄로 연다", viewed?.mode === "file" && viewed.path === "src/a.ts" && viewed.line === 2, J(viewed));
    await cdp.eval(`window.__gpv.terminals.getState().setActiveTab(${J(pid)}, ${J(tab)})`);
    await click(`${CHAT()}.querySelector('code[data-chat-file="gpv-none.ts"]')`);
    r.check("없는 파일이면 그렇다고 말한다", (await poll(() => cdp.eval(`window.__gpv.ui.getState().toasts.some(t=>/gpv-none\\.ts/.test(t.message))`))) === true);

    await cdp.eval(`(async()=>{ const { ipc } = await import('/src/lib/ipc.ts'); window.__gpvChat = { ipc, orig: ipc.openExternalUrl, opened: [] }; ipc.openExternalUrl = (u) => { window.__gpvChat.opened.push(u); return Promise.resolve(); }; })()`);
    await click(`${CHAT()}.querySelector('a[href*="/doc"]')`);
    const opened = await poll(() => cdp.eval(`window.__gpvChat.opened`), (o) => o?.length > 0, 10);
    r.check("답 속의 링크는 기본 브라우저로 연다", J(opened) === J(["https://gpv-e2e.invalid/doc"]), J(opened));

    // ── 자동 완성 ─────────────────────────────────────────────────────
    const options = () => cdp.eval(`[...${CHAT()}.querySelectorAll('[role="option"]')].map(o=>o.innerText.replace(/\\s+/g,' ').trim())`);
    const clearDraft = () => cdp.eval(`(()=>{ const t=${CHAT()}.querySelector('textarea'); t.focus(); t.select(); document.execCommand('delete'); })()`);
    await click(`${CHAT()}.querySelector('textarea')`);
    await type("/gpv");
    const skills = await poll(options, (o) => /gpv-e2e/.test(o?.[0] ?? "")); // 한 글자씩 들어가면 `/g` 의 목록이 먼저 보인다
    r.check("/ 를 치면 더해진 스킬이 설명과 함께 뜬다", skills?.[0] === "/gpv-e2e:살피기 가짜 스킬 설명", J(skills));
    await enter();
    r.check("Enter 는 고르기다 — 글에 넣기만 하고 보내지 않는다", (await poll(draft, (d) => /살피기 $/.test(d || ""))) === "/gpv-e2e:살피기 " && keys().length === 0, J([await draft(), keys()]));
    await clearDraft();
    await type("/");
    r.check("프로그램에 든 명령도 우리말 설명으로 뜬다", (await poll(options, (o) => o?.length > 5))?.some((o) => /^\/compact 대화를 요약/.test(o)));
    await press("Escape", 27);
    r.check("Esc 는 목록만 닫는다", (await poll(options, (o) => o?.length === 0))?.length === 0 && (await draft()) === "/" && keys().length === 0);
    await clearDraft();
    await type("이것 봐 @a.t");
    await poll(options, (o) => o?.includes("src/a.ts"));
    await press("Tab", 9);
    r.check("@ 는 파일을 찾아 경로로 넣는다", (await poll(draft, (d) => /a\.ts $/.test(d || ""))) === "이것 봐 @src/a.ts ", J(await draft()));
    await clearDraft();

    // ── 보내기 ───────────────────────────────────────────────────────
    await click(`${CHAT()}.querySelector('textarea')`);
    await type("첫째 줄");
    await enter(8); // Shift+Enter
    await type("둘째 줄");
    await sleep(300);
    r.check("Shift+Enter 는 줄바꿈이다", (await draft()) === "첫째 줄\n둘째 줄", J(await draft()));
    r.check("쓰는 동안 터미널로 한 글자도 새지 않는다", keys().length === 0, J(keys()));
    await cdp.eval(`${CHAT()}.querySelector('textarea').dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', isComposing: true, bubbles: true, cancelable: true }))`);
    await sleep(500);
    r.check("한글 조합 중의 Enter 는 보내지 않는다", keys().length === 0 && (await draft()) !== "", J(keys()));
    await enter();
    const landed = await poll(chatText, (t) => /받은 말: 첫째 줄 \/ 둘째 줄/.test(t || ""));
    r.check("보내면 에이전트가 두 줄을 한 말로 받는다", /받은 말: 첫째 줄 \/ 둘째 줄/.test(landed || ""), J((landed || "").slice(-300)));
    r.check("글과 Enter 를 따로 한 번씩만 넣는다", J(keys()) === J([paste("첫째 줄\r둘째 줄"), "\r"]), J(keys()));
    r.check("보낸 뒤 입력칸이 비고 '보내는 중'이 남지 않는다", (await draft()) === "" && !/보내는 중/.test(landed || ""));

    // ── 승인 ─────────────────────────────────────────────────────────
    await type("승인");
    await enter();
    await poll(chatState, (s) => s === "waiting");
    const cover = await poll(
      () => cdp.eval(`(()=>{ const c=${CHAT()}.getBoundingClientRect(); const h=window.__gpv.term.get(${J(term.paneId)}).host.getBoundingClientRect(); return { chat: Math.round(c.height), shown: Math.round(h.bottom-c.bottom), host: Math.round(h.height) }; })()`),
      (c) => c?.shown > 0,
    );
    // 창은 9줄이다 — 그만큼은 보이고, 채팅도 남아 있어야 한다.
    const rowPx = await cdp.eval(`(()=>{ const i=window.__gpv.term.get(${J(term.paneId)}); return i.host.querySelector('.xterm-screen').getBoundingClientRect().height/i.term.rows; })()`);
    r.check("승인 창이 뜨면 덮개가 줄어 그 창이 드러난다", cover?.shown >= rowPx * 9 && cover.chat > 100, J({ ...cover, rowPx }));
    const n = keys().length;
    await click(`${CHAT()}.querySelector('textarea')`);
    await type("새면 안 되는 말");
    await enter();
    await sleep(1500);
    r.check("승인 창이 떠 있으면 채팅에서 친 Enter 가 터미널로 가지 않는다", keys().length === n && (await chatState()) === "waiting", J(keys().slice(n)));
    r.check("…쓴 글은 남고 까닭을 말한다", (await draft()) === "새면 안 되는 말" && /아래 터미널에서 골라/.test((await chatText()) || ""));
    await click(`(()=>{ const c=${CHAT()}.getBoundingClientRect(); const h=window.__gpv.term.get(${J(term.paneId)}).host.getBoundingClientRect(); return { getBoundingClientRect: () => ({ left: h.left, width: h.width, top: c.bottom, height: h.bottom - c.bottom }) }; })()`);
    await type("1");
    const after = await poll(() => cdp.eval(`(()=>{ const c=${CHAT()}; return { state: c.dataset.agentChatState, bottom: c.style.bottom, text: c.innerText.slice(-400) }; })()`), (v) => v?.state === "idle" && v.bottom === "0px" && /승인받아/.test(v.text));
    r.check("드러난 터미널을 눌러 고르면 이어지고 덮개가 돌아온다", after?.state === "idle" && after.bottom === "0px" && /승인받아 실행했습니다/.test(after.text), J(after));

    const k1 = keys().length;
    await cdp.eval(`(()=>{ const t=${CHAT()}.querySelector('textarea'); t.value && t.select(); })()`);
    await type("이어 쓰는 글");
    await sleep(300);
    r.check("덮개가 돌아오면 초점도 입력칸으로 온다(가려진 터미널에 글자가 들어가지 않는다)", keys().length === k1 && (await draft()) === "이어 쓰는 글", J([keys().slice(k1), await draft()]));

    const send = async (text) => {
      await cdp.eval(`(()=>{ const t=${CHAT()}.querySelector('textarea'); t.focus(); t.select(); })()`);
      await type(text);
      await enter();
    };

    // ── 질문 카드 ─────────────────────────────────────────────────────
    const CARD = () => `${CHAT()}.querySelector('[data-agent-chat-question]')`;
    const cardButton = (label) => `[...(${CARD()}?.querySelectorAll('button') ?? [])].find(b=>b.innerText.trim().startsWith(${J(label)}))`;
    await send("질문");
    const card = await poll(() => cdp.eval(`(()=>{ const c=${CARD()}; return c && { text: c.innerText, bottom: ${CHAT()}.style.bottom }; })()`));
    r.check("질문은 카드로 뜨고 터미널은 드러나지 않는다", /어떤 색으로 할까요\?[\s\S]*파랑[\s\S]*과일은\?[\s\S]*배/.test(card?.text || "") && card.bottom === "0px", J(card));
    const q1 = keys().length;
    await click(cardButton("빨강"));
    await click(cardButton("사과"));
    await click(cardButton("배"));
    await sleep(300);
    r.check("고르는 동안에는 터미널에 아무것도 누르지 않는다", keys().length === q1, J(keys().slice(q1)));
    await click(cardButton("답하기"));
    const told1 = await poll(chatText, (t) => /고른 답:/.test(t || ""));
    r.check("답하기를 누르면 고른 그대로 전해진다", /고른 답: 빨강 \/ 사과, 배/.test(told1 || ""), J([(told1 || "").slice(-200), keys().slice(q1)]));
    r.check("질문 창에는 필요한 키만 누른다", J(keys().slice(q1)) === J(["2", "1", "2", "\x1b[C", "1"]), J(keys().slice(q1)));
    const settled = await poll(() => cdp.eval(`({ card: !!${CARD()}, focus: document.activeElement === ${CHAT()}.querySelector('textarea'), bottom: ${CHAT()}.style.bottom })`), (v) => v && !v.card && v.focus);
    r.check("답하면 카드가 물음과 답으로 바뀌고 초점은 입력칸으로 온다", settled && !settled.card && settled.focus && settled.bottom === "0px" && /과일은\?\s*사과, 배/.test(told1 || ""), J(settled));

    // 터미널의 보기가 카드와 다르다(기록과 화면이 어긋난 경우) — 번호를 누르면 딴것이 골라진다.
    await send("딴질문");
    await poll(() => cdp.eval(`!!${CARD()}`));
    const q2 = keys().length;
    await click(cardButton("사과"));
    await click(cardButton("답하기"));
    const handed = await poll(() => cdp.eval(`(()=>{ const c=${CHAT()}; return { card: !!${CARD()}, shown: parseFloat(c.style.bottom) > 0, text: c.innerText.slice(-300) }; })()`), (v) => v && !v.card && v.shown);
    r.check("질문 창이 카드와 다르면 한 키도 누르지 않고 터미널을 드러낸다", handed && !handed.card && handed.shown && keys().length === q2 && /마저 답해 주세요/.test(handed.text), J([handed, keys().slice(q2)]));
    for (const k of ["1", "\x1b[C", "\r"]) await termInput(k);
    await poll(chatText, (t) => /고른 답: 배/.test(t || ""));

    // ── 눈금 ──────────────────────────────────────────────────────────
    await send("길게");
    await poll(chatText, (t) => /80번째 줄/.test(t || ""));
    await sleep(300);
    const firstTop = () => cdp.eval(`(()=>{ const s=${CHAT()}.querySelector('[role="log"]'); return Math.round(s.querySelector('[data-chat-row]').getBoundingClientRect().top - s.getBoundingClientRect().top); })()`);
    const away = await firstTop();
    const strip = await cdp.eval(`(()=>{ const b=${CHAT()}.querySelector('nav > div').getBoundingClientRect(); return { x: b.left + b.width / 2, y: b.top + b.height / 2 }; })()`);
    await cdp._send("Input.dispatchMouseEvent", { type: "mouseMoved", ...strip, button: "none" });
    // 마우스가 눈금을 벗어나면 목록이 닫힌다 — 그대로 목록 안으로 옮긴다.
    await click(`[...${CHAT()}.querySelectorAll('nav button')].find(b=>b.innerText.trim()==='빌드해줘')`, { park: false });
    const came = await poll(firstTop, (t) => t >= 0 && t < 60);
    r.check("오른쪽 눈금에서 지난 말을 누르면 그 자리로 간다", away < 0 && came >= 0 && came < 60, J({ away, came }));

    // ── 확인되지 않으면 Enter 를 누르지 않는다 ───────────────────────
    const enters = keys().filter((x) => x === "\r").length;
    await send("먹통");
    await poll(() => keys(), (k) => k.filter((x) => x === "\r").length === enters + 1);
    await sleep(500);
    const m = keys().length;
    await send("묻히는 글");
    const told = await poll(chatText, (t) => /Enter 를 누르지 않았습니다/.test(t || ""), 40);
    r.check("입력칸에서 확인하지 못하면 Enter 를 누르지 않는다", J(keys().slice(m)) === J([paste("묻히는 글")]), J(keys().slice(m)));
    r.check("…까닭을 말하고 쓴 글을 남긴다", /Enter 를 누르지 않았습니다/.test(told || "") && (await draft()) === "묻히는 글", J((told || "").slice(-200)));
    await termInput("u");

    // ── 돌아가기 · 끝 ─────────────────────────────────────────────────
    await click(button("터미널로 보기"));
    const back = await poll(() => cdp.eval(`!${CHAT()} && window.__gpv.term.get(${J(term.paneId)}).host.contains(document.activeElement)`));
    r.check("터미널로 돌아가면 덮개가 걷히고 키 입력이 터미널로 간다", back === true);
    r.check("오가는 동안 터미널 크기는 그대로다", (await size()) === before, `${before} → ${await size()}`);
    await click(button("채팅으로 보기"));
    await poll(chatText, (t) => /빌드해줘/.test(t || ""));
    r.check("다시 열면 쓰던 글이 남아 있다", (await draft()) === "묻히는 글", J(await draft()));
    await send("/exit");
    const gone = await poll(() => cdp.eval(`!${CHAT()}`), Boolean, 60);
    r.check("에이전트가 끝나면 덮개가 걷힌다(셸이 숨지 않게)", gone === true);
    await refreshTerms();
    r.check("…전환 버튼도 사라진다", (await poll(async () => (await refreshTerms(), cdp.eval(`!${button("채팅으로 보기")} && !${button("터미널로 보기")}`)), Boolean, 20, 500)) === true);
  } finally {
    await cdp.eval(`(()=>{ const s=window.__gpvChat; if(s){ s.ipc.openExternalUrl=s.orig; delete window.__gpvChat; } })()`).catch(() => {});
    if (pid) {
      await cdp.eval(`window.__gpv.terminals.getState().closeProjectTerminals(${J(pid)})`).catch(() => {});
      await cdp.eval(`window.__gpv.ui.getState().selectProject(${J(origSelected)})`).catch(() => {});
      await cdp.try("remove_project", { id: pid });
      await cdp.eval(`window.__gpv.queryClient.invalidateQueries({ queryKey: ["projects"] })`).catch(() => {});
    }
    await sleep(500);
    // 터미널째 끝난 가짜는 자기 상태 파일을 못 지운다 — 내 세션 id 가 적힌 것만 지운다.
    const regs = join(root, "sessions");
    for (const f of existsSync(regs) ? readdirSync(regs) : []) {
      const p = join(regs, f);
      if (f.endsWith(".json") && readFileSync(p, "utf8").includes(session)) rmSync(p, { force: true });
    }
    for (const p of [join(root, "projects", folder), work]) rmSync(p, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 });
    mini.cleanup();
  }
}
