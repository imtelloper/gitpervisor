// 플로팅 터미널 창 (#3) — open_float_window 가 살아있는 PTY를 별도 OS 창으로 띄우는지 검증.
// 창 생성→존재 확인→close()→소멸까지 한 사이클. (창 열거/닫기는 webviewWindow JS API,
// dev 빌드에서 /node_modules 경로로 로드된다 — e2e는 dev 빌드 전용.)
//
// 라벨은 `float-<paneId>`가 **아닐 수 있다** — 프리워밍 풀(lib.rs FLOAT_POOL)이 비어 있을 때만
// 그 이름으로 직접 만들고, 풀에 대기 창이 있으면 숨겨져 있던 `float-pool-N`을 claim해 show 한다.
// 그래서 창 식별은 라벨 상수가 아니라 "새로 **보이게 된** float-* 창"으로 한다(아래 openFloat).
//
// redock(되돌리기) 케이스: 플로팅 창의 버튼은 이 러너의 CDP(메인 페이지 1개)로 누를 수 없으므로,
// FloatingTerminal.tsx가 하는 것과 같은 두 단계를 메인에서 직접 재현한다 —
// float_redock_begin 등록 → 창 close → `terminals://cmd` emit. 그 뒤 PTY 생존과 메인 탭 편입을 본다.

export const name = "플로팅 창 (open_float_window)";

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const J = JSON.stringify;
const WIN_API = "/node_modules/@tauri-apps/api/webviewWindow.js";
const EVT_API = "/node_modules/@tauri-apps/api/event.js";
const LABEL_EXPR = "window.__TAURI_INTERNALS__?.metadata?.currentWebview?.label";

/**
 * 한 페이지에 붙는 **최소** CDP 클라이언트 — eval 하나뿐이다.
 * 러너의 `cdp`는 라벨 `main` 페이지 하나라(lib/cdp.mjs connect) 플로팅 창의 DOM을 못 본다.
 * lib/cdp.mjs에 export를 늘리는 대신(다른 작업이 편집 중인 파일) 여기서 필요한 만큼만 갖는다.
 * 연결 실패는 throw 없이 null — 풀 창이 방금 닫혔을 수 있다.
 */
async function attachPage(page) {
  const ws = new WebSocket(page.webSocketDebuggerUrl);
  const ok = await new Promise((res) => {
    ws.onopen = () => res(true);
    ws.onerror = () => res(false);
  });
  if (!ok) return null;
  let seq = 0;
  const pending = new Map();
  ws.onmessage = (m) => {
    const msg = JSON.parse(m.data);
    const fn = pending.get(msg.id);
    if (fn) {
      pending.delete(msg.id);
      fn(msg);
    }
  };
  const send = (method, params) =>
    new Promise((res, rej) => {
      const mid = ++seq;
      const timer = setTimeout(() => {
        pending.delete(mid);
        rej(new Error(`CDP ${method} 응답 시간 초과`));
      }, 20000);
      pending.set(mid, (msg) => {
        clearTimeout(timer);
        res(msg);
      });
      ws.send(JSON.stringify({ id: mid, method, params: params || {} }));
    });
  await send("Runtime.enable");
  return {
    eval: async (expression) => {
      const res = await send("Runtime.evaluate", {
        expression,
        awaitPromise: true,
        returnByValue: true,
      });
      const d = res.result?.exceptionDetails;
      if (d) throw new Error(`page eval 예외: ${d.exception?.description || d.text || ""}`);
      return res.result?.result?.value;
    },
    close: () => {
      try {
        ws.close();
      } catch (_) {
        /* noop */
      }
    },
  };
}

export async function run({ cdp, report: r, fix, port }) {
  const cdpPort = port ?? cdp.cdpPort ?? 29222;
  const TID = "gpv-e2e-float"; // 기존 케이스 — 생성·소멸
  const TID_R = "gpv-e2e-redock"; // redock — 창이 죽어도 PTY 생존
  const TID_N = "gpv-e2e-noredock"; // 회귀 가드 — 미등록이면 기존대로 PTY 종료
  const TID_H = "gpv-e2e-float-hist"; // 히스토리 마스터 토글·토스트 호스트
  const TID_S = "gpv-e2e-float-size"; // PTY 크기 자가 복구
  const TID_A = "gpv-e2e-float-agg"; // 모아보기 별도 창이 붙는 PTY
  const opened = new Set(); // finally 정리용(실패로 빠져나가도 창을 남기지 않는다)
  let redockTabId = null;
  let aggTabId = null;

  const arr = (v) => (Array.isArray(v) ? v : []);
  const labels = () =>
    cdp.eval(
      `(async()=>{ try{ const m=await import(${J(WIN_API)}); return (await m.getAllWebviewWindows()).map(w=>w.label); }catch(e){ return ['ERR:'+String(e.message||e)]; } })()`,
    );
  // 보이는 플로팅 창만 — 풀의 대기 창은 숨김(visible(false))이라 여기 안 잡힌다(실측 확인).
  const visibleFloats = () =>
    cdp.eval(
      `(async()=>{ try{ const m=await import(${J(WIN_API)}); const out=[];
         for(const w of await m.getAllWebviewWindows())
           if(w.label.startsWith("float-") && await w.isVisible()) out.push(w.label);
         return out; }catch(e){ return []; } })()`,
    );
  const closeLabel = (label) =>
    cdp
      .eval(
        `(async()=>{ try{ const m=await import(${J(WIN_API)}); for(const w of await m.getAllWebviewWindows()){ if(w.label===${J(label)}) await w.close(); } return true; }catch(e){ return false; } })()`,
      )
      .catch(() => false);
  const gone = async (label) => {
    for (let i = 0; i < 14; i++) {
      await sleep(500);
      const ls = await labels();
      if (Array.isArray(ls) && !ls.includes(label)) return true;
    }
    return false;
  };

  /**
   * 플로팅 창을 열고 그 창의 라벨을 알아낸다. claim 직후 풀이 **다음 숨김 창을 보충**하므로
   * "새로 생긴 라벨"만 보면 보충 창을 잡는다. 그래서 후보를 두 가지로 좁힌다:
   *   (a) `float-<paneId>` — 풀이 비어 직접 생성된 창
   *   (b) 호출 전에 **이미 있던** 라벨이 새로 보이게 된 것 — claim된 풀 창
   * 보충 창은 "새 라벨 + 숨김"이라 둘 중 어디에도 걸리지 않는다.
   */
  const openFloat = async (termId) => {
    const beforeAll = arr(await labels());
    const beforeVis = arr(await visibleFloats());
    const origin = await cdp.eval(`window.location.origin`);
    const res = await cdp.try("open_float_window", { paneId: termId, origin });
    if (!res.ok) return { res, label: null };
    for (let i = 0; i < 16; i++) {
      await sleep(500);
      const fresh = arr(await visibleFloats()).filter((l) => !beforeVis.includes(l));
      const label =
        fresh.find((l) => l === `float-${termId}`) ?? fresh.find((l) => beforeAll.includes(l));
      if (label) {
        opened.add(label);
        return { res, label };
      }
    }
    return { res, label: null };
  };

  const openPty = async (termId) => {
    const ch = await cdp.openChannel();
    const res = await cdp.try("term_open", {
      termId,
      projectId: fix.projectId,
      cols: 80,
      rows: 24,
      onData: ch.ref,
    });
    return { ...res, ch };
  };

  const poll = async (fn, ok, tries = 20, ms = 300) => {
    let v;
    for (let i = 0; i < tries; i++) {
      v = await fn().catch(() => null);
      if (ok(v)) return v;
      await sleep(ms);
    }
    return v;
  };

  /** 라벨이 label인 플로팅 페이지에 두 번째 CDP를 붙인다. 풀 보충 창도 float-* 라벨이라
   *  **정확히 일치**하는 것만 채택하고 나머지 연결은 즉시 닫는다(cdp.mjs connect와 같은 규칙). */
  const attachFloat = async (label) => {
    for (let i = 0; i < 20; i++) {
      const list = await fetch(`http://127.0.0.1:${cdpPort}/json`, {
        signal: AbortSignal.timeout(3000),
      })
        .then((res) => res.json())
        .catch(() => []);
      for (const p of (Array.isArray(list) ? list : []).filter((t) => t.type === "page")) {
        const c = await attachPage(p).catch(() => null);
        if (!c) continue;
        if ((await c.eval(LABEL_EXPR).catch(() => null)) === label) return c;
        c.close();
      }
      await sleep(500);
    }
    return null;
  };

  try {
    // ── 기존 케이스: 살아있는 PTY 하나 → 플로팅 창이 term_attach로 이어받는다 ──
    const open = await openPty(TID);
    if (!r.check("term_open: 플로팅용 PTY 생성", open.ok, open.code || "")) return;

    const baseline = await labels();
    r.check(
      "사전: 이 pane의 플로팅 창 없음",
      Array.isArray(baseline) && !baseline.includes(`float-${TID}`),
      arr(baseline).join(","),
    );

    const first = await openFloat(TID);
    r.check(
      "open_float_window: 호출 성공",
      first.res.ok,
      first.res.ok ? "" : `${first.res.code || ""} ${first.res.message || ""}`,
    );
    r.check("open_float_window: 플로팅 OS 창이 떴다", !!first.label, first.label || "미발견");

    if (first.label) {
      await closeLabel(first.label);
      const dead = await gone(first.label);
      opened.delete(first.label);
      r.check("플로팅 창: close()로 정상 소멸", dead, first.label);
    }

    // ── redock: float_redock_begin 등록 → 창 close → PTY 생존 → 메인 탭으로 편입 ──
    const openR = await openPty(TID_R);
    if (!r.check("term_open: redock용 PTY 생성", openR.ok, openR.code || "")) return;

    const fl = await openFloat(TID_R);
    r.check("redock: 플로팅 창이 떴다", !!fl.label, fl.label || "미발견");

    if (fl.label) {
      const begin = await cdp.try("float_redock_begin", { termIds: [TID_R] });
      r.check(
        "float_redock_begin: 우회 등록 성공",
        begin.ok,
        begin.ok ? "" : `${begin.code || ""} ${begin.message || ""}`,
      );

      await closeLabel(fl.label);
      const dead = await gone(fl.label);
      opened.delete(fl.label);
      r.check("redock: 창은 닫힌다", dead, fl.label);

      // Destroyed 훅이 close_unless_redocking으로 들어간 뒤를 본다 — 등록된 id면 PTY를 살려 둔다.
      await sleep(1500);
      const alive = await cdp.try("term_project", { termId: TID_R });
      r.check(
        "redock: 창이 닫혀도 PTY 생존(Destroyed 우회)",
        alive.ok && alive.r != null,
        `term_project=${J(alive.r ?? null)}`,
      );

      // FloatingTerminal의 4단계(sendTerminalsCmd)와 같은 경로 — 메인 창이 자기 리스너로 받아
      // openTerminal(projectId, { paneId })로 살아있는 pane을 담은 새 탭을 만든다.
      const emitted = await cdp
        .eval(
          `(async()=>{ try{ const m=await import(${J(EVT_API)});
             await m.emitTo("main","terminals://cmd",{op:"openTerminal",projectId:${J(fix.projectId)},paneId:${J(TID_R)}});
             return true; }catch(e){ return 'ERR:'+String(e.message||e); } })()`,
        )
        .catch((e) => `ERR:${e.message}`);
      r.check("redock: terminals://cmd emit 성공", emitted === true, String(emitted));

      const hasStore = await cdp.eval(`typeof window.__gpv?.terminals?.getState === "function"`);
      if (!hasStore) {
        r.skip("redock: 메인 스토어에 pane 편입", "window.__gpv 미노출(dev 빌드 아님)");
      } else {
        for (let i = 0; i < 12; i++) {
          await sleep(500);
          redockTabId = await cdp.eval(
            `(()=>{ const t=window.__gpv.terminals.getState().terminals||[];
               const f=t.find(x=>JSON.stringify(x.layout).includes(${J(TID_R)})); return f?f.id:null; })()`,
          );
          if (redockTabId) break;
        }
        r.check(
          "redock: 메인 스토어에 그 pane을 담은 탭 생성",
          !!redockTabId,
          redockTabId || "탭 없음",
        );

        // 정리이자 검증 — 되돌아온 탭을 닫으면 PTY도 함께 죽어야 한다(고아 셸 방지).
        if (redockTabId) {
          await cdp.eval(`window.__gpv.terminals.getState().closeTab(${J(redockTabId)})`);
          let closed = false;
          for (let i = 0; i < 8; i++) {
            await sleep(500);
            const p = await cdp.try("term_project", { termId: TID_R });
            if (p.ok && p.r == null) {
              closed = true;
              break;
            }
          }
          redockTabId = null;
          r.check("redock 정리: 탭을 닫으면 PTY도 종료", closed);
        }
      }
    }

    // ── 모아보기 별도 창(label="aggregate") — 살아 있는 PTY 에 새 xterm 이 붙는 또 하나의 경로 ──
    // 플로팅 분리와 같은 `createTerminal → term_attach(replay)` 를 타지만 진입점이 다르다(AggregateTerminals 의 셀).
    // 셀이 빈 화면이면 사용자는 Enter 를 쳐야 프롬프트를 본다(2026-11-25 보고의 그 증상).
    const openA = await openPty(TID_A);
    if (r.check("term_open: 모아보기 창용 PTY 생성", openA.ok, openA.code || "")) {
      await cdp.invoke("term_write", { termId: TID_A, data: "echo GPV_REPLAY_AGG\r" });
      let beforeAgg = "";
      await poll(
        async () => (beforeAgg += await openA.ch.text()),
        (t) => /GPV_REPLAY_AGG/.test(t || ""),
        60,
      );
      // 메인 스토어에 탭으로 편입한다(redock 과 같은 경로) — 모아보기 창은 영속 스토어에서 탭 목록을 읽는다.
      await cdp.eval(
        `(async()=>{ const m=await import(${J(EVT_API)});
           await m.emitTo("main","terminals://cmd",{op:"openTerminal",projectId:${J(fix.projectId)},paneId:${J(TID_A)}}); })()`,
      );
      aggTabId = await poll(
        () =>
          cdp.eval(`(()=>{ const t=window.__gpv.terminals.getState().terminals||[];
            const f=t.find(x=>JSON.stringify(x.layout).includes(${J(TID_A)})); return f?f.id:null; })()`),
        (v) => !!v,
      );
      const aggOrigin = await cdp.eval(`window.location.origin`);
      const aggOpen = await cdp.try("open_aggregate_window", { origin: aggOrigin, geom: null });
      const aggUp = await poll(labels, (ls) => arr(ls).includes("aggregate"), 30, 500);
      if (arr(aggUp).includes("aggregate")) opened.add("aggregate");
      const acdp = arr(aggUp).includes("aggregate") ? await attachFloat("aggregate") : null;
      if (!r.check("모아보기 별도 창이 떴다", aggOpen.ok && !!aggTabId && !!acdp, `open=${aggOpen.ok} tab=${aggTabId} cdp=${!!acdp}`)) {
        acdp?.close();
      } else {
        try {
          const aggScreen = () =>
            acdp.eval(`(()=>{ const i = window.__gpv?.term?.get(${J(TID_A)}); if(!i) return null;
              const b=i.term.buffer.active; let out='';
              for(let y=0;y<b.length;y++) out+=(b.getLine(y)?.translateToString(true)||'')+'\\n';
              return out; })()`);
          const aggText = (await poll(aggScreen, (v) => /GPV_REPLAY_AGG/.test(v || ""), 40, 500)) ?? null;
          r.check(
            "모아보기 별도 창(attach): 붙기 전에 찍힌 출력이 셀에 그려져 있다 — 빈 화면이 아니다",
            /GPV_REPLAY_AGG/.test(aggText || ""),
            aggText == null ? "셀이 이 터미널을 마운트하지 않았다" : `화면 ${aggText.trim().length}자`,
          );
        } finally {
          acdp.close();
        }
      }
      // 창을 닫고 메인이 터미널을 되찾을 때까지 기다린다 — 아래 플로팅 검사들이 "모아보기 창 없음"을 전제한다.
      if (opened.has("aggregate")) {
        await closeLabel("aggregate");
        if (await gone("aggregate")) opened.delete("aggregate");
        await poll(
          () => cdp.eval(`window.__gpv.ui.getState().aggregateWindowOpen`),
          (v) => v === false,
          20,
        );
      }
      if (aggTabId) {
        await cdp.eval(`window.__gpv.terminals.getState().closeTab(${J(aggTabId)})`);
        aggTabId = null;
      }
    }

    // ── 히스토리 마스터 토글 + 토스트 호스트(태스크 25) ──
    const openH = await openPty(TID_H);
    if (r.check("term_open: 히스토리용 PTY 생성", openH.ok, openH.code || "")) {
      // ── 되그리기 중 자동응답 누출 검사의 준비(Windows·PowerShell 만) ──
      // 되그린 출력 속 DA1 질의(ESC[c)에 xterm 이 또 답하면 그 응답(ESC[?1;2c)이 셸 입력줄에 "[?1;2c" 로 찍힌다
      // (2026-11-25 dev 앱 셸 5개에서 실제로 봤다). ConPTY 는 **첫** DA1 응답만 자기 것으로 삼키므로 먼저 한 번
      // 답해 둔다 — 이 준비 없이는 누출이 있어도 삼켜져 단언이 늘 초록이다(처음 넣은 판이 그랬다).
      const shellH = await cdp.try("term_shell", { termId: TID_H });
      const leakTestable =
        /Windows/i.test(await cdp.eval(`navigator.userAgent`)) && /pwsh|powershell/i.test(String(shellH.r || ""));
      if (leakTestable) {
        await cdp.invoke("term_write", { termId: TID_H, data: "\x1b[?1;2c" });
        await sleep(800);
        // 꼬리에 DA1 질의가 확실히 남게 셸이 직접 찍는다(원시 채널이라 지금은 아무도 답하지 않는다).
        await cdp.invoke("term_write", { termId: TID_H, data: 'Write-Host "$([char]27)[c"\r' });
      }
      // 창을 띄우기 **전에** 화면에 흔적을 남긴다 — 아래 "붙은 창이 빈 화면이 아니다" 단언의 재료.
      await cdp.invoke("term_write", { termId: TID_H, data: "echo GPV_REPLAY_13\r" });
      let beforeFloat = "";
      await poll(
        async () => (beforeFloat += await openH.ch.text()),
        (t) => /GPV_REPLAY_13/.test(t || ""),
        60,
      );
      r.check("사전: 플로팅 창을 띄우기 전 PTY 가 표식을 찍었다", /GPV_REPLAY_13/.test(beforeFloat), `${beforeFloat.length}B`);
      const fh = await openFloat(TID_H);
      const fcdp = fh.label ? await attachFloat(fh.label) : null;
      if (!fcdp)
        r.skip(
          "플로팅 창 히스토리 마스터 토글",
          fh.label ? "플로팅 페이지 CDP 연결 실패" : "창 미발견",
        );
      else {
        const openCols = () =>
          fcdp.eval(`document.querySelectorAll('button[title="프롬프트 목록 닫기"]').length`);
        const clickMaster = () =>
          fcdp.eval(`(()=>{ const b=[...document.querySelectorAll('header button')].find(x=>/히스토리/.test(x.textContent||''));
            if(b){ b.click(); return true; } return false; })()`);
        try {
          // 시드 완료(attach 뒤 로컬 스토어에 탭 1개) → 창 안에서 분할 → pane 2개. 메인 스토어는 불변.
          const seeded = await poll(
            () => fcdp.eval(`window.__gpv.terminals.getState().terminals.length`),
            (n) => n === 1,
          );
          r.check("플로팅 창: 로컬 스토어 시드", seeded === 1, `tabs=${seeded}`);
          // **붙은 창이 빈 화면이면 안 된다.** PTY 는 이미 찍은 것을 다시 보내지 않아서, 예전엔 새 창(플로팅
          // 분리·모아보기 별도 창·화면 새로고침)이 빈 화면으로 붙고 Enter 를 쳐야 프롬프트가 보였다(2026-11-25).
          // `term_attach(replay)` 가 그동안의 출력을 첫 메시지로 주고 xterm 이 그것을 되그린다.
          const floatScreen = () =>
            fcdp.eval(`(()=>{ const s=window.__gpv.terminals.getState(); const t=s.terminals[0];
              const i = t && window.__gpv.term.get(t.activePaneId); if(!i) return null;
              const b=i.term.buffer.active; let out='';
              for(let y=0;y<b.length;y++) out+=(b.getLine(y)?.translateToString(true)||'')+'\\n';
              return out; })()`);
          const replayedScreen = (await poll(floatScreen, (v) => /GPV_REPLAY_13/.test(v || ""))) || "";
          r.check(
            "플로팅 창(attach): 붙기 전에 찍힌 출력이 새 창 화면에 그려져 있다 — 빈 화면이 아니다",
            /GPV_REPLAY_13/.test(replayedScreen),
            `화면 ${replayedScreen.trim().length}자`,
          );
          const lastLineOf = (s) => (s || "").trim().split("\n").filter((l) => l.trim()).pop()?.trim() ?? "";
          if (!leakTestable) {
            r.skip("되그리기 중 자동응답 누출", "Windows·PowerShell 이 아니다 — ConPTY 가 첫 DA1 응답만 삼킨다는 전제가 없다");
          } else {
            await sleep(1000); // 누출이 있었다면 입력줄에 찍힐 시간
            const afterReplay = (await floatScreen()) || "";
            r.check(
              "전제: 미리 보낸 첫 DA1 응답은 ConPTY 가 삼켰다(입력줄에 안 찍혔다)",
              !/\?1;2c/.test(beforeFloat),
              `${beforeFloat.length}B`,
            );
            r.check(
              "플로팅 창(attach): 되그리는 동안 xterm 자동응답(DA1)이 셸 입력줄에 새지 않는다",
              !/\?1;2c/.test(afterReplay),
              lastLineOf(afterReplay),
            );
            // 양성 대조 — 같은 조건에서 **차단 밖**으로 같은 질의에 답하게 하면 실제로 찍힌다는 것을 보인다.
            // 이게 안 찍히면 위 단언은 아무것도 재지 못한 것이다(소스를 고장 내는 변이 대신 런타임으로 잰다 —
            // 소스 변이는 같은 vite 를 쓰는 dev 앱 셸에 그대로 새 나갔다).
            await fcdp.eval(`(()=>{ const s=window.__gpv.terminals.getState(); const t=s.terminals[0];
              window.__gpv.term.get(t.activePaneId).term.write('\\x1b[c'); })()`);
            const leaked = (await poll(floatScreen, (v) => /\?1;2c/.test(v || ""), 20, 300)) || "";
            r.check(
              "양성 대조: 차단 밖에서 같은 질의에 답하면 입력줄에 찍힌다(위 단언이 잴 수 있는 조건)",
              /\?1;2c/.test(leaked),
              lastLineOf(leaked),
            );
            // 입력줄을 비운다(Esc = PSReadLine RevertLine) — 대조가 남긴 글자가 뒤 검사에 섞이지 않게.
            await cdp.invoke("term_write", { termId: TID_H, data: "\x1b" });
            await sleep(600);
          }

          // ── 0크기 컨테이너(= 최소화된 창)에서는 xterm·PTY 를 줄이지 않는다 ──
          // 최소화된 창은 뷰포트가 144×18 로 줄고 문서는 hidden 이 아니라 ResizeObserver 가 그대로 돈다. 예전엔
          // FitAddon 의 바닥값(2열·1행)이 그대로 PTY 로 가 ConPTY 가 화면을 2칸 폭으로 다시 내보냈고, 복원해도
          // 프롬프트가 "PS" 두 글자로 남았다(2026-11-25 dev 앱 실측). 창 최소화 대신 컨테이너를 직접 줄여 잰다.
          const fitGuard = await fcdp.eval(`(async()=>{ const s=window.__gpv.terminals.getState(); const t=s.terminals[0];
            const i = window.__gpv.term.get(t.activePaneId); const box = i.host.parentElement;
            const wait = (ms) => new Promise((r) => setTimeout(r, ms));
            const size = () => ({ cols: i.term.cols, rows: i.term.rows });
            const saved = box.style.cssText;
            const before = size();
            const fitsWindow = i.fit.proposeDimensions() || null;
            box.style.cssText = saved + ';width:320px;height:160px;flex:none;';
            await wait(700);
            const small = size();
            box.style.cssText = saved + ';width:6px;height:4px;flex:none;';
            await wait(700);
            const proposal = i.fit.proposeDimensions() || null;
            const degenerate = size();
            box.style.cssText = saved;
            await wait(900);
            return { before, fitsWindow, small, proposal, degenerate, after: size() }; })()`);
          const dim = (d) => (d ? `${d.cols}x${d.rows}` : "없음");
          // 되그리기는 xterm 을 먼저 PTY 크기(이 PTY 는 80x24)로 맞춘다. 그 뒤 창 크기로 **다시** 안 맞추면 화면이
          // 옛 크기에 굳는다 — 프레임이 첫 fit 보다 늦게 오는 경합이라 평소엔 안 보이고 크기가 다른 창에서만 드러난다.
          r.check(
            "플로팅 창(attach): 되그린 뒤 xterm 이 이 창 크기에 맞춰져 있다(PTY 의 옛 크기에 머물지 않는다)",
            !!fitGuard.fitsWindow &&
              fitGuard.before.cols === fitGuard.fitsWindow.cols &&
              fitGuard.before.rows === fitGuard.fitsWindow.rows,
            `xterm ${dim(fitGuard.before)} · 창에 맞는 크기 ${dim(fitGuard.fitsWindow)}`,
          );
          r.check(
            "대조: 유효한 크기 변화에는 xterm 이 따라 줄어든다(ResizeObserver→fit 경로가 살아 있다)",
            fitGuard.small.cols < fitGuard.before.cols,
            `${dim(fitGuard.before)} → ${dim(fitGuard.small)}`,
          );
          r.check(
            "전제: 6×4px 컨테이너에서 FitAddon 제안이 바닥값(2열 또는 1행)이다",
            !!fitGuard.proposal && (fitGuard.proposal.cols <= 2 || fitGuard.proposal.rows <= 1),
            dim(fitGuard.proposal),
          );
          r.check(
            "0크기 컨테이너에서는 xterm 크기를 줄이지 않는다 — 최소화가 화면을 2칸 폭으로 뭉개지 않는다",
            fitGuard.degenerate.cols === fitGuard.small.cols && fitGuard.degenerate.rows === fitGuard.small.rows,
            `직전 ${dim(fitGuard.small)} → 0크기 중 ${dim(fitGuard.degenerate)}`,
          );
          r.check(
            "컨테이너가 돌아오면 원래 크기로 다시 맞춘다",
            fitGuard.after.cols === fitGuard.before.cols && fitGuard.after.rows === fitGuard.before.rows,
            `${dim(fitGuard.before)} → ${dim(fitGuard.after)}`,
          );
          // **분리한 창에서도 Shift/Alt+Enter 가 같은 바이트로 나가야 한다.** 이 창의 xterm 은
          // 살아 있는 PTY 에 `term_attach` 로 붙어 ConPTY 시작 프리앰블(`\x1b[?9001h`)을 다시 못
          // 본다 — 감지에만 기대면 Windows 에서 win32Input 이 false 로 남아 `\x1b\r` 폴백을 타고,
          // Claude Code 에서 줄바꿈이 안 된다(태스크 32 의 경로가 분리 창에서만 새던 구멍).
          const fWin32 = await poll(
            () =>
              fcdp.eval(`(()=>{ const s=window.__gpv.terminals.getState(); const t=s.terminals[0];
                const i = t && window.__gpv.term.get(t.activePaneId); return i ? i.win32Input : null; })()`),
            (v) => v !== null,
          );
          const fIsWin = await fcdp.eval(`/Windows/i.test(navigator.userAgent)`);
          r.check(
            "플로팅 창(attach)도 win32-input-mode 로 친다 — Shift/Alt+Enter 가 메인과 같은 바이트",
            fWin32 === fIsWin,
            `win32Input=${fWin32} isWindows=${fIsWin}`,
          );
          const mainTabs = await cdp.eval(`window.__gpv.terminals.getState().terminals.length`);
          await fcdp.eval(`(()=>{ const s=window.__gpv.terminals.getState(); const t=s.terminals[0];
            s.splitPane(t.id, t.activePaneId, "row", false); })()`);
          const panes = await poll(
            () => fcdp.eval(`document.querySelectorAll('.xterm').length`),
            (n) => n >= 2,
          );
          r.check("플로팅 창: 분할로 pane 2개", panes >= 2, `xterm=${panes}`);
          r.check(
            "분할이 메인 스토어를 건드리지 않음(창별 독립)",
            (await cdp.eval(`window.__gpv.terminals.getState().terminals.length`)) === mainTabs,
          );

          r.check("사전: 프롬프트 컬럼 0개", (await openCols()) === 0);
          r.check("타이틀바에 히스토리 버튼 존재·클릭", await clickMaster());
          const openedCols = await poll(openCols, (n) => n === panes); // `opened`(Set)와 이름 충돌 금지
          r.check("마스터 켬 → 이 창의 모든 pane에 컬럼", openedCols === panes, `${openedCols}/${panes}`);
          // 상태는 세션 단위 영속 — 같은 origin localStorage를 메인 페이지에서 읽어 확인(promptHistory PANEL_KEY).
          const persisted = await cdp.eval(
            `(()=>{ try { return !!JSON.parse(localStorage.getItem('gp:prompt-panel-open')||'{}')[${J(TID_H)}]; } catch { return false; } })()`,
          );
          r.check("열림 상태 localStorage 영속(메인에서 관측)", persisted === true);

          await clickMaster();
          const closed = await poll(openCols, (n) => n === 0);
          r.check("마스터 끔 → 컬럼 0개", closed === 0, `cols=${closed}`);

          // 토스트 호스트 — 항목 클릭은 클립보드를 건드리므로 pushToast로 호스트 존재만 확인.
          await fcdp.eval(`window.__gpv.ui.getState().pushToast("success","e2e-float-toast")`);
          const toast = await poll(
            () => fcdp.eval(`document.body.textContent.includes('e2e-float-toast')`),
            (v) => v === true,
            10,
            200,
          );
          r.check("플로팅 창에 토스트 렌더(호스트 존재)", toast === true);
          await fcdp
            .eval(
              `(()=>{ const u=window.__gpv.ui.getState(); u.toasts.forEach(t=>u.dismissToast(t.id)); })()`,
            )
            .catch(() => {});
        } finally {
          // 컬럼이 열린 채 창을 닫으면 gp:prompt-panel-open에 e2e id가 남는다 — 끄고 닫는다(best-effort).
          await fcdp
            .eval(
              `(()=>{ const n=document.querySelectorAll('button[title="프롬프트 목록 닫기"]').length;
                if(n){ const b=[...document.querySelectorAll('header button')].find(x=>/히스토리/.test(x.textContent||'')); b&&b.click(); } })()`,
            )
            .catch(() => {});
          fcdp.close();
          if (fh.label) {
            await closeLabel(fh.label);
            opened.delete(fh.label);
          }
        }
      }
    }

    // ── 회귀 가드: 등록 없이 닫으면 기존 동작 그대로 PTY가 죽는다 ──
    // (redock 케이스 뒤에 둔다 — redock_skip에 잔여가 남았다면 여기서 PTY가 살아남아 실패한다.)
    const openN = await openPty(TID_N);
    if (!r.check("term_open: 회귀 가드용 PTY 생성", openN.ok, openN.code || "")) return;

    const fn = await openFloat(TID_N);
    r.check("회귀 가드: 플로팅 창이 떴다", !!fn.label, fn.label || "미발견");

    if (fn.label) {
      await closeLabel(fn.label);
      const dead = await gone(fn.label);
      opened.delete(fn.label);
      r.check("회귀 가드: 창은 닫힌다", dead, fn.label);

      let killed = false;
      let last = null;
      for (let i = 0; i < 8; i++) {
        await sleep(500);
        last = await cdp.try("term_project", { termId: TID_N });
        if (last.ok && last.r == null) {
          killed = true;
          break;
        }
      }
      r.check(
        "회귀 가드: 미등록 창을 닫으면 PTY 종료(우회는 1회성)",
        killed,
        `term_project=${J(last?.r ?? null)}`,
      );
    }
    // ── PTY 크기 자가 복구 (2026-09-23 실사례) ──
    //
    // 분리 창의 PTY 크기는 `fit()`이 xterm 크기를 **바꿀 때만** 갱신된다(onResize → term_resize).
    // 그 한 번을 놓치면 되돌릴 경로가 없어 PTY가 옛 크기에 박제된다 — 실제로 창은 950×1028인데
    // PTY는 분리 시점 900×600(37행) 그대로라 Claude Code TUI가 창 위쪽 37행에만 그려진 채 하루를
    // 갔다. 놓치는 경로는 여럿이라(가려진 창의 ResizeObserver 지연·최소화 중 크기 변경·절전 복귀)
    // 원인을 하나씩 막는 대신 코어가 **마지막 크기를 한 번 더 보낸다**(lib/terminal.ts).
    //
    // 관측은 **셸에게 직접 묻는다** — IPC 호출을 세는 것으로는 PTY가 실제로 그 크기가 됐음을
    // 증명하지 못한다(스위트 14 #2b와 같은 이유). 축소가 실제로 먹었다는 전제를 먼저 단언해
    // "복구됐다"가 공허해지지 않게 한다.
    const openS = await openPty(TID_S);
    if (r.check("term_open: 크기 복구용 PTY 생성", openS.ok, openS.code || "")) {
      const fsz = await openFloat(TID_S);
      const fcdp = fsz.label ? await attachFloat(fsz.label) : null;
      if (!fcdp)
        r.skip(
          "분리 창 PTY 크기 자가 복구",
          fsz.label ? "플로팅 페이지 CDP 연결 실패" : "창 미발견",
        );
      else {
        try {
          const probe = await fcdp.eval(
            `(async()=>{
              const inv = (c, a) => window.__TAURI_INTERNALS__.invoke(c, a);
              let inst = null;
              for (let i = 0; i < 40 && !inst; i++) {
                inst = window.__gpv?.term?.get(${J(TID_S)}) ?? null;
                if (!inst) await new Promise((r) => setTimeout(r, 250));
              }
              if (!inst) return { skip: "이 창에 xterm 인스턴스가 아직 없다" };
              const read = () => { const b = inst.term.buffer.active; let s = "";
                for (let i = Math.max(0, b.length - 60); i < b.length; i++)
                  s += (b.getLine(i)?.translateToString(true) ?? "") + "\\n";
                return s; };
              // 정규식을 조립하지 않는다(스위트 14 #2b 주석) — 태그 뒤 숫자는 손으로 판다.
              const grab = (tag) => { const s = read(), key = tag + ":"; let out = null, i = -1;
                while ((i = s.indexOf(key, i + 1)) >= 0) {
                  const rest = s.slice(i + key.length), e = rest.indexOf(":");
                  if (e > 0) { const p = rest.slice(0, e).split("x");
                    const w = Number(p[0]), h = Number(p[1]);
                    if (w > 0 && h > 0) out = { w, h }; } }
                return out; };
              const ask = async (tag) => {
                try {
                  await inv("term_write", { termId: inst.id,
                    data: 'Write-Host "' + tag + ':$($Host.UI.RawUI.WindowSize.Width)x$($Host.UI.RawUI.WindowSize.Height):"\\r' });
                } catch (e) { return null; }
                for (let i = 0; i < 36; i++) { const v = grab(tag); if (v) return v;
                  await new Promise((r) => setTimeout(r, 250)); }
                return null;
              };
              const before = await ask("GPVF0");
              if (!before) return { skip: "셸이 크기를 보고하지 않는다(비-PowerShell 또는 미준비)" };
              // 크기 변화를 놓친 상태를 그대로 만든다 — PTY만 줄이고 xterm 은 그대로 둔다.
              await inv("term_resize", { termId: inst.id, cols: 40, rows: 10 });
              const stale = await ask("GPVF1");
              // 복구 지점: 창이 다시 보이는 순간(사용자가 창을 클릭·복원하는 그 동작).
              window.dispatchEvent(new Event("focus"));
              let after = await ask("GPVF2");
              for (let i = 0; i < 6 && (after?.w !== inst.term.cols || after?.h !== inst.term.rows); i++) {
                await new Promise((r) => setTimeout(r, 500));
                after = await ask("GPVF2" + i); // 태그를 바꾼다 — 같은 태그면 grab 이 옛 답을 집는다
              }
              return { want: { w: inst.term.cols, h: inst.term.rows }, before, stale, after };
            })()`,
          );
          if (probe?.skip) r.skip("분리 창 PTY 크기 자가 복구", probe.skip);
          else {
            r.check(
              "전제: PTY 축소가 실제로 먹는다(40x10)",
              probe?.stale?.w === 40 && probe?.stale?.h === 10,
              `40x10 기대 · 실제 ${J(probe?.stale ?? null)}`,
            );
            r.check(
              "창이 다시 보이면 PTY 크기가 그 창 xterm 크기로 돌아온다",
              probe?.after?.w === probe?.want?.w && probe?.after?.h === probe?.want?.h,
              `xterm ${J(probe?.want)} · 분리 직후 ${J(probe?.before)} → 축소 ${J(probe?.stale)} → 복구 ${J(probe?.after)}`,
            );
          }
        } finally {
          fcdp.close();
        }
      }
    }
  } finally {
    // 잔여 창/탭/세션 정리 — 다음 실행·사용자 화면에 흔적 안 남기기(이미 정리됐어도 무해).
    for (const label of opened) await closeLabel(label);
    for (const tabId of [redockTabId, aggTabId].filter(Boolean))
      await cdp
        .eval(`window.__gpv?.terminals?.getState().closeTab(${J(tabId)})`)
        .catch(() => {});
    await sleep(300);
    for (const id of [TID, TID_R, TID_N, TID_H, TID_S, TID_A]) await cdp.try("term_close", { termId: id });
  }
}
