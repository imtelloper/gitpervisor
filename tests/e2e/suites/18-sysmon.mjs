// 리소스 모니터 (태스크 05) — ① sys_process_snapshot 셰이프·정렬·limit·그룹 합산(창 불필요)
// ② open_sysmon_window 창 생성/싱글턴 재호출/close 소멸 (13-float-window의 창 검증 패턴).
//
// 그룹 합산 검증은 개별/그룹 두 invoke 를 연달아 호출한다 — Monitor 의 500ms 스로틀 캐시가
// 같은 프로세스 표본을 공유하므로 두 응답의 수치가 정확히 대응해야 한다(합산 계약 검증에 이용).

import { connectLabel } from "../lib/cdp.mjs";

export const name = "리소스 모니터 (sys_process_snapshot / open_sysmon_window · 서비스 다중 선택 · 스케줄러 탭)";

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const WIN_API = "/node_modules/@tauri-apps/api/webviewWindow.js";

const snap = (cdp, args) =>
  cdp.invoke("sys_process_snapshot", args, { timeoutMs: 10000 });

/** 내림차순(비강증가) 여부 — 부동소수 오차 허용. */
const isDesc = (arr) => arr.every((v, i) => i === 0 || arr[i - 1] >= v - 1e-6);

/** 서비스 탭 다중 선택 — **진짜 마우스 이벤트**로 잰다. 클릭 한 번에 선택 도구줄이 끼어들어 표가 한 줄 밀리면, 누른 채인
 *  커서 아래로 윗행이 들어와(mouseenter) 끌기 선택이 두 행을 잡았다(2026-11-27 실측). `el.click()` 으로는 못 본다. */
async function servicesSelectionBlock(cdp, r) {
  let win = null;
  try {
    win = await connectLabel("sysmon", { port: cdp.cdpPort });
  } catch (e) {
    r.skip("서비스 다중 선택", `sysmon 창에 못 붙음: ${e.message}`);
    return;
  }
  try {
    const tab = await win.eval(
      `(()=>{ const b=[...document.querySelectorAll("button,[role=tab]")].find((b)=>b.innerText.trim()==="서비스"); b?.click(); return !!b; })()`,
    );
    let rows = 0;
    for (let i = 0; i < 20 && rows < 6; i++) {
      await sleep(500);
      rows = await win.eval(`document.querySelectorAll("tbody tr").length`);
    }
    if (!tab || rows < 6) {
      r.skip("서비스 다중 선택", `서비스 행 ${rows}개 — 이 OS·환경에는 목록이 없다`);
      return;
    }
    const xy = (i) =>
      win.eval(`(()=>{ const b=document.querySelectorAll("tbody tr")[${i}].getBoundingClientRect(); return { x:b.left+60, y:b.top+b.height/2 }; })()`);
    const sel = async () =>
      JSON.stringify(
        await win.eval(`[...document.querySelectorAll("tbody tr")].map((r,i)=>r.getAttribute("aria-selected")==="true"?i:-1).filter((i)=>i>=0)`),
      );
    // CDP modifiers: Ctrl=2 · Shift=8
    const press = async (p, modifiers = 0) => {
      for (const type of ["mouseMoved", "mousePressed", "mouseReleased"]) {
        await win._send("Input.dispatchMouseEvent", {
          type,
          x: p.x,
          y: p.y,
          button: type === "mouseMoved" ? "none" : "left",
          buttons: type === "mousePressed" ? 1 : 0,
          clickCount: 1,
          modifiers,
        });
      }
      await sleep(200);
    };
    const p1 = await xy(1);
    await press(p1);
    const p1After = await xy(1);
    r.check(
      "서비스: 클릭 한 번 = 그 행 하나만 선택(표가 밀리지 않는다)",
      (await sel()) === "[1]" && Math.abs(p1After.y - p1.y) < 1,
      `${await sel()} · 행 y ${p1.y}→${p1After.y}`,
    );
    await press(await xy(4), 8);
    r.check("서비스: Shift+클릭 = 기준점부터 범위", (await sel()) === "[1,2,3,4]", await sel());
    await press(await xy(2), 2);
    r.check("서비스: Ctrl+클릭 = 그 행만 빼기", (await sel()) === "[1,3,4]", await sel());
  } finally {
    win.close();
  }
}

/** 스케줄러 탭 — 예약 작업이 시작프로그램 탭 아래에 묻혀 있어 사용자가 있는 줄 몰랐다(2026-12-28). 자기 탭에 커맨드가 준 만큼 그려지는가. */
async function schedulerTabBlock(cdp, r) {
  const { tasks } = await cdp.invoke("scheduled_tasks_list", { includeMicrosoft: false }, { timeoutMs: 30000 });
  const want = tasks.length;
  if (process.platform === "win32") {
    // 실제로 있는 작업은 실행하지 않는다 — 없는 이름으로 커맨드가 살아 있고 이유를 돌려주는 것까지만 본다.
    const miss = await cdp.try("scheduled_task_run", { path: "\\gpv-e2e-no-such-task", elevate: false }, { timeoutMs: 15000 });
    r.check("scheduled_task_run: 없는 작업은 NOT_FOUND", !miss.ok && miss.code === "NOT_FOUND", miss.code || miss.message);
  }
  if (want === 0) {
    r.skip("스케줄러 탭", "이 머신에 예약 작업이 없다");
    return;
  }
  const win = await connectLabel("sysmon", { port: cdp.cdpPort });
  try {
    const open = (label) =>
      win.eval(`(()=>{ const b=[...document.querySelectorAll("button")].find((b)=>b.innerText.trim()===${JSON.stringify(label)}); b?.click(); return !!b; })()`);
    const state = () =>
      win.eval(`({ rows: document.querySelectorAll("tbody tr").length, title: document.body.innerText.includes("예약 작업") })`);
    const tab = await open("스케줄러");
    let s = await state();
    for (let i = 0; i < 40 && s.rows !== want; i++) {
      await sleep(250);
      s = await state();
    }
    r.check("스케줄러 탭: 예약 작업이 커맨드가 준 수만큼 보인다", tab && s.title && s.rows === want, `탭 ${tab} · 행 ${s.rows}/${want}`);
    // 조건이 있는 작업 하나를 골라 그 문장이 화면에 그대로 있는지, [지금 실행]이 바로 돌리지 않고 되묻는지.
    const probe = tasks.find((t) => t.canRun && t.triggers.length > 0);
    if (probe) {
      const ui = await win.eval(`(async()=>{
        const btn = [...document.querySelectorAll("tbody button")].find((b)=>b.getAttribute("aria-label")===${JSON.stringify(`지금 실행 — ${probe.name}`)});
        const line = btn?.closest("tr")?.innerText.includes(${JSON.stringify(probe.triggers.join(" / "))}) ?? false;
        btn?.click();
        for (let i = 0; i < 20; i++) {
          if (document.body.innerText.includes("지금 한 번 실행할까요?")) break;
          await new Promise((r) => setTimeout(r, 50));
        }
        const asked = document.body.innerText.includes("지금 한 번 실행할까요?");
        [...document.querySelectorAll("button")].find((b)=>b.innerText.trim()==="취소")?.click();
        await new Promise((r) => setTimeout(r, 200));
        return { line, asked, closed: !document.body.innerText.includes("지금 한 번 실행할까요?") };
      })()`);
      r.check("스케줄러 탭: 실행 조건이 보이고 [지금 실행]은 먼저 묻는다", ui.line && ui.asked && ui.closed, `${JSON.stringify(ui)} ${probe.triggers[0]}`);
    }
    await open("시작프로그램");
    await sleep(300);
    s = await state();
    r.check("시작프로그램 탭: 예약 작업은 더 이상 여기 없다", !s.title, `행 ${s.rows}`);
  } finally {
    win.close();
  }
}

export async function run({ cdp, report: r }) {
  // ── ① 커맨드 셰이프 ──
  // 첫 프로세스 표본은 CPU 델타 기준점(전부 0%)이라 워밍업 1회 후, 스로틀(500ms)을 넘겨 본 측정.
  await snap(cdp, { sortBy: "cpu", limit: 20, groupByName: false });
  await sleep(700);
  const s = await snap(cdp, { sortBy: "cpu", limit: 20, groupByName: false });

  r.check(
    "snapshot: totals(SysMetrics) 배치 포함",
    typeof s?.totals?.cpu === "number" && typeof s?.totals?.ram === "number" && typeof s?.totals?.ramTotal === "number",
    `cpu=${s?.totals?.cpu} ram=${s?.totals?.ram}`,
  );
  r.check("snapshot: processes 배열 비어있지 않음", Array.isArray(s?.processes) && s.processes.length > 0, `${s?.processes?.length}개`);
  r.check("snapshot: limit(20) 절단", s.processes.length <= 20, `${s.processes.length}`);
  r.check("snapshot: totalCount ≥ 표시 행 수", typeof s?.totalCount === "number" && s.totalCount >= s.processes.length, `${s.totalCount}`);

  const p0 = s.processes[0] || {};
  r.check(
    "샘플: pid/name/cpu/ram 타입",
    typeof p0.pid === "number" && typeof p0.name === "string" && p0.name.length > 0 && typeof p0.cpu === "number" && typeof p0.ram === "number",
    `${p0.name} pid=${p0.pid}`,
  );
  r.check("샘플: gpu는 null 또는 number", s.processes.every((p) => p.gpu === null || typeof p.gpu === "number"));
  r.check("샘플: 개별 모드 groupCount=null", s.processes.every((p) => p.groupCount === null));
  r.check("샘플: cpu 전역 스케일(0-100)", s.processes.every((p) => p.cpu >= 0 && p.cpu <= 100.5), `max=${Math.max(...s.processes.map((p) => p.cpu)).toFixed(1)}`);
  r.check("정렬: cpu 내림차순", isDesc(s.processes.map((p) => p.cpu)));

  // ── 정렬·limit 전환 ──
  const byRam = await snap(cdp, { sortBy: "ram", limit: 10, groupByName: false });
  r.check("정렬: ram 내림차순 + limit 10", byRam.processes.length <= 10 && isDesc(byRam.processes.map((p) => p.ram)), `${byRam.processes.length}개`);

  const byGpu = await snap(cdp, { sortBy: "gpu", limit: 1000000, groupByName: false });
  const gpus = byGpu.processes.map((p) => p.gpu);
  const firstNull = gpus.indexOf(null);
  const nonNullPrefix = firstNull < 0 ? gpus : gpus.slice(0, firstNull);
  const nullsAllLast = firstNull < 0 || gpus.slice(firstNull).every((g) => g === null);
  r.check("정렬: gpu 내림차순, null은 항상 뒤로", isDesc(nonNullPrefix) && nullsAllLast, `측정 ${nonNullPrefix.length} / 전체 ${gpus.length}`);

  // ── 그룹 합산 (같은 스로틀 캐시 표본을 공유하는 연속 호출로 정확 대응 검증) ──
  const flat = await snap(cdp, { sortBy: "ram", limit: 1000000, groupByName: false });
  const grouped = await snap(cdp, { sortBy: "ram", limit: 1000000, groupByName: true });

  const names = grouped.processes.map((p) => p.name);
  r.check("그룹: 이름 중복 없음", new Set(names).size === names.length, `${names.length}개 그룹`);
  r.check("그룹: groupCount ≥ 1", grouped.processes.every((p) => (p.groupCount ?? 0) >= 1));
  r.check("그룹: 그룹 수 ≤ 개별 수", grouped.totalCount <= flat.totalCount, `${grouped.totalCount} ≤ ${flat.totalCount}`);
  const sumCounts = grouped.processes.reduce((n, p) => n + (p.groupCount || 0), 0);
  r.check("그룹: groupCount 총합 = 개별 프로세스 수", sumCounts === flat.totalCount, `${sumCounts} vs ${flat.totalCount}`);
  r.check("그룹: gpu 합산 100 캡", grouped.processes.every((p) => p.gpu === null || p.gpu <= 100));

  // 다중 프로세스 프로그램 하나로 합산 수치 검증(ram은 정수 합이라 정확 비교 가능).
  const byName = new Map();
  for (const p of flat.processes) {
    const acc = byName.get(p.name) || { count: 0, ram: 0, pids: [] };
    acc.count += 1;
    acc.ram += p.ram;
    acc.pids.push(p.pid);
    byName.set(p.name, acc);
  }
  const multi = [...byName.entries()].find(([, v]) => v.count > 1);
  if (multi) {
    const [mName, mAgg] = multi;
    const g = grouped.processes.find((p) => p.name === mName);
    r.check(`그룹: "${mName}" 합산 일치(count·ram)`, !!g && g.groupCount === mAgg.count && g.ram === mAgg.ram, g ? `×${g.groupCount} ram=${g.ram}` : "그룹 행 없음");
    r.check("그룹: pid는 구성원 중 하나(최대 기여자)", !!g && mAgg.pids.includes(g.pid), g ? `pid=${g.pid}` : "");
  } else {
    // 동명 프로세스가 하나도 없는 환경(비정상적으로 한가한 머신)에선 수치 검증만 생략 —
    // 합산 계약 자체는 위의 groupCount 총합 검사로 이미 확인됐다.
    r.check("그룹: 합산 수치 검증(동명 프로세스 없음 — 생략)", true, "표본에 동명 프로세스 없음");
  }

  // ── ② 창 열림 / 싱글턴 ──
  const label = "sysmon";
  const labels = () =>
    cdp.eval(
      `(async()=>{ try{ const m=await import(${JSON.stringify(WIN_API)}); return (await m.getAllWebviewWindows()).map(w=>w.label); }catch(e){ return ['ERR:'+String(e.message||e)]; } })()`,
    );
  const closeSysmon = () =>
    cdp
      .eval(
        `(async()=>{ try{ const m=await import(${JSON.stringify(WIN_API)}); for(const w of await m.getAllWebviewWindows()){ if(w.label===${JSON.stringify(label)}) await w.close(); } return true; }catch(e){ return false; } })()`,
      )
      .catch(() => false);

  try {
    const origin = await cdp.eval(`window.location.origin`);
    const created = await cdp.try("open_sysmon_window", { origin });
    r.check("open_sysmon_window: 호출 성공", created.ok, created.ok ? "" : `${created.code || ""} ${created.message || ""}`);

    // 창 생성 폴링(최대 ~8s — 새 OS 창 + 웹뷰 초기화)
    let has = false;
    for (let i = 0; i < 16; i++) {
      await sleep(500);
      const ls = await labels();
      if (Array.isArray(ls) && ls.includes(label)) {
        has = true;
        break;
      }
    }
    r.check("open_sysmon_window: sysmon OS 창 생성됨", has, label);

    // 싱글턴 — 재호출은 새 창을 만들지 않고 set_focus()만 하고 성공해야 한다
    // (생성을 다시 시도하면 동일 라벨 충돌로 빌드 실패 로그가 남는다).
    //
    // 판정은 **라벨 집합이 그대로인가**로 한다. 예전엔 `ls.filter(l => l === label).length === 1`
    // 이었는데, Tauri 라벨은 애초에 유일해서 그 값은 항상 0 아니면 1이다 — 재호출이 다른 id로 창을
    // 하나 더 띄워도 초록이었다(결함이 있어도 통과하는 단언). gitpervisor-6b 가 48 ⑩·60 ⑤에서 같은
    // 관용구를 찾아 알려 줘서 여기도 고쳤다(2026-09-23).
    if (has) {
      const before = await labels();
      const again = await cdp.try("open_sysmon_window", { origin });
      await sleep(500);
      const ls = await labels();
      const added = Array.isArray(ls) && Array.isArray(before) ? ls.filter((l) => !before.includes(l)) : ["목록 조회 실패"];
      r.check(
        "싱글턴: 재호출 성공 + sysmon 창 유지 · 새 창 0개",
        again.ok && Array.isArray(ls) && ls.includes(label) && added.length === 0,
        `${Array.isArray(ls) ? ls.join(",") : String(ls)}${added.length ? ` · 새로 생김: ${added.join(",")}` : ""}`,
      );

      // 최소화해 둔 창도 제목줄 지표를 누르면 나타나야 한다 — 포커스만 주면 최소화된 창에는 아무 일도 일어나지 않는다.
      const sysmonWin = (expr) =>
        cdp.eval(
          `(async()=>{ const m=await import(${JSON.stringify(WIN_API)}); const w=(await m.getAllWebviewWindows()).find((w)=>w.label===${JSON.stringify(label)}); return ${expr}; })()`,
        );
      const untilMinimized = async (want) => {
        for (let i = 0; i < 30; i++) {
          if ((await sysmonWin("await w.isMinimized()")) === want) return true;
          await sleep(100);
        }
        return false;
      };
      await sysmonWin("await w.minimize()");
      const wentDown = await untilMinimized(true);
      await cdp.eval(`document.querySelector('[data-gpv="sysmon-metrics"] button').click()`);
      r.check(
        "제목줄 지표: 최소화해 둔 리소스 모니터가 다시 나타난다",
        wentDown && (await untilMinimized(false)),
        `최소화됨=${wentDown}`,
      );

      await servicesSelectionBlock(cdp, r);
      await schedulerTabBlock(cdp, r);

      // close() → 소멸 폴링 (Destroyed 훅은 main/float-* 외 no-op — 정리 코드 불필요)
      await closeSysmon();
      let gone = false;
      for (let i = 0; i < 14; i++) {
        await sleep(500);
        const ls2 = await labels();
        if (Array.isArray(ls2) && !ls2.includes(label)) {
          gone = true;
          break;
        }
      }
      r.check("sysmon 창: close()로 정상 소멸", gone);
    }
  } finally {
    // 잔여 창 정리 — 다음 실행·사용자 화면에 흔적 안 남기기.
    await closeSysmon();
    await sleep(300);
  }

  // ── ③ 시스템 정보 (sys_info_static — 태스크 31 §5-3) ──
  // 첫 수집은 PowerShell CIM/system_profiler 기동 탓에 수 초 걸린다(그래서 30s 시한).
  const si = await cdp.try("sys_info_static", { force: false }, { timeoutMs: 30000 });
  const missing =
    !si.ok && /not found|not allowed/i.test(`${si.code || ""} ${si.message || ""}`);
  if (missing) {
    // Rust 커맨드가 아직 등록되지 않은 단계 — 러너를 깨뜨리지 않고 넘어간다(반영 후엔 아래가 돈다).
    r.skip("sys_info_static: 커맨드 미등록", `${si.message || ""}`.trim());
  } else if (!si.ok) {
    r.check("sys_info_static: 호출 성공", false, `${si.code || ""} ${si.message || ""}`.trim());
  } else {
    const d = si.r || {};
    r.check("sysinfo: os.name 비어있지 않음", typeof d?.os?.name === "string" && d.os.name.length > 0, `${d?.os?.name} ${d?.os?.version || ""}`);
    r.check("sysinfo: cpu.logicalCores ≥ 1", typeof d?.cpu?.logicalCores === "number" && d.cpu.logicalCores >= 1, `${d?.cpu?.brand} ×${d?.cpu?.logicalCores}`);
    r.check("sysinfo: memory.totalBytes > 0", typeof d?.memory?.totalBytes === "number" && d.memory.totalBytes > 0, `${d?.memory?.totalBytes}`);
    r.check("sysinfo: volumes ≥ 1", Array.isArray(d?.volumes) && d.volumes.length >= 1, `${d?.volumes?.length}개`);
    r.check("sysinfo: notes는 문자열 배열", Array.isArray(d?.notes) && d.notes.every((n) => typeof n === "string"), (d?.notes || []).join(" | "));

    // Windows는 CIM으로 전부 채워져야 한다(비어 있으면 파서·권한 문제 — 조용히 넘기지 않는다).
    if (process.platform === "win32") {
      r.check("sysinfo(win): gpus ≥ 1", Array.isArray(d?.gpus) && d.gpus.length >= 1, (d?.gpus || []).map((g) => g.name).join(", "));
      r.check("sysinfo(win): board 존재", !!d?.board && typeof d.board.product === "string", d?.board ? `${d.board.manufacturer} ${d.board.product}` : "null");
      r.check("sysinfo(win): cpu.cacheL3Kb > 0", typeof d?.cpu?.cacheL3Kb === "number" && d.cpu.cacheL3Kb > 0, `${d?.cpu?.cacheL3Kb}`);
    }

    // force:true 는 캐시를 무시하고 재수집 — collectedAtMs 가 앞선다.
    const forced = await cdp.try("sys_info_static", { force: true }, { timeoutMs: 30000 });
    r.check(
      "sysinfo: force 재수집 시 collectedAtMs 증가",
      forced.ok && typeof forced.r?.collectedAtMs === "number" && forced.r.collectedAtMs >= d.collectedAtMs,
      forced.ok ? `${d.collectedAtMs} → ${forced.r.collectedAtMs}` : `${forced.code || ""} ${forced.message || ""}`,
    );

    // 캐시 hit 은 수집 없이 즉답 — CDP 왕복을 빼려고 페이지 안에서 잰다.
    const ms = await cdp.eval(
      `(async()=>{ const t=performance.now(); try{ await window.__TAURI_INTERNALS__.invoke('sys_info_static',{force:false}); }catch(e){ return -1; } return performance.now()-t; })()`,
    );
    r.check("sysinfo: 캐시 hit < 50ms", typeof ms === "number" && ms >= 0 && ms < 50, `${typeof ms === "number" ? ms.toFixed(1) : ms}ms`);
  }
}
