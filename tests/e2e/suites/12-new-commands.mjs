// 이번 세션 추가 백엔드 커맨드 — read_file_base64(#9 이미지뷰어) / reorder_projects(#8 드래그정렬) /
// term_attach·term_project(#3 플로팅 터미널 핵심). 픽스처 레포에서 invoke + 단언, 사용자 순서는 복원.
import { unlinkSync } from "node:fs";
import { join } from "node:path";

export const name =
  "신규 커맨드 (read_file_base64 / reorder_projects / term_attach / term_project)";

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

/**
 * 채널에 `re`가 나타날 때까지 모아 보며 기다린다(누적 — `text()`는 드레인이라 한 번에 다 읽힌다).
 *
 * 고정 대기(옛 800ms)로는 못 버틴다. 번들 ConPTY(태스크 33, OpenConsole 1.24)는 PTY를 열자마자
 * 터미널에 `ESC[1t ESC[c ESC[?1004h ESC[?9001h` 를 보내 **DA1 응답을 기다린다.** 이 하네스의
 * 원시 채널은 터미널이 아니라 답하지 않으므로 내부 타임아웃(실측 ~3.4s)이 끝날 때까지 셸 출력이
 * 통째로 밀린다 — 첫 프롬프트가 term_open 기준 ~5.0s(응답해 주면 ~1.7s)다. 앱 본체는 xterm이
 * 자동으로 DA1에 답하므로 이 지연이 없다(= 제품 결함이 아니라 하네스의 대기 예산 문제).
 */
const waitFor = async (ch, re, budgetMs = 15000) => {
  let acc = "";
  for (const end = Date.now() + budgetMs; ; ) {
    acc += await ch.text();
    if (re.test(acc) || Date.now() >= end) return acc;
    await sleep(100);
  }
};

// 1x1 PNG — read_file_base64는 확장자로 mime를 정하므로 내용 자체는 무관하다.
const PNG_B64 =
  "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";

export async function run({ cdp, report: r, fix }) {
  // ── read_file_base64 (#9) ──
  const txt = await cdp.try("read_file_base64", {
    projectId: fix.projectId,
    relPath: "README.md",
  });
  r.check(
    "read_file_base64: 텍스트 파일 → {mime,base64}",
    txt.ok && typeof txt.r?.base64 === "string" && txt.r.base64.length > 0,
    txt.ok ? `mime=${txt.r.mime} len=${txt.r.base64.length}` : txt.code,
  );

  fix.writeFile("pixel.png", Buffer.from(PNG_B64, "base64"));
  const img = await cdp.try("read_file_base64", {
    projectId: fix.projectId,
    relPath: "pixel.png",
  });
  r.check(
    "read_file_base64: .png → image/png mime",
    img.ok && img.r?.mime === "image/png",
    img.ok ? img.r.mime : img.code,
  );
  try {
    unlinkSync(join(fix.repo, "pixel.png"));
  } catch {
    /* cleanup이 픽스처 통째로 지운다 */
  }

  const nof = await cdp.try("read_file_base64", {
    projectId: fix.projectId,
    relPath: "__missing__.bin",
  });
  r.check("read_file_base64: 없는 파일 → 오류", !nof.ok, nof.code || "");

  const esc = await cdp.try("read_file_base64", {
    projectId: fix.projectId,
    relPath: "../escape.txt",
  });
  r.check("read_file_base64: 레포 밖 경로(..) 차단", !esc.ok, esc.code || "");

  // ── reorder_projects (#8) — 역순 반영 후 원래 순서로 복원(사용자 순서 보존) ──
  const before = (await cdp.invoke("list_projects")).map((p) => p.id);
  if (before.length >= 2) {
    const reversed = [...before].reverse();
    await cdp.invoke("reorder_projects", { orderedIds: reversed });
    const after = (await cdp.invoke("list_projects")).map((p) => p.id);
    r.check(
      "reorder_projects: 역순 반영·영속",
      JSON.stringify(after) === JSON.stringify(reversed),
      `${after.length}개`,
    );
    await cdp.invoke("reorder_projects", { orderedIds: before });
    const restored = (await cdp.invoke("list_projects")).map((p) => p.id);
    r.check(
      "reorder_projects: 원래 순서 복원",
      JSON.stringify(restored) === JSON.stringify(before),
    );
  } else {
    r.skip("reorder_projects", "프로젝트 2개 미만 — 스킵");
  }

  // ── term_attach (#3 출력 sink 스왑) + term_project ──
  const TID = "gpv-e2e-attach";
  try {
    const ch1 = await cdp.openChannel();
    const open = await cdp.try("term_open", {
      termId: TID,
      projectId: fix.projectId,
      cols: 80,
      rows: 24,
      onData: ch1.ref,
    });
    r.check("term_open: PTY 생성", open.ok, open.code || "");
    if (open.ok) {
      const proj = await cdp.try("term_project", { termId: TID });
      r.check(
        "term_project: PTY 프로젝트 id 반환",
        proj.ok && proj.r === fix.projectId,
        proj.ok ? proj.r : proj.code,
      );

      await sleep(1000);
      await ch1.drain();
      await cdp.invoke("term_write", {
        termId: TID,
        data: "echo ATTACH_BEFORE\r",
      });
      // `before`는 위 reorder_projects가 쓰는 이름이라 가린다 — 다른 이름으로 둔다.
      const oldChOut = await waitFor(ch1, /ATTACH_BEFORE/);
      r.check("term_attach 전: ch1으로 출력 수신", /ATTACH_BEFORE/.test(oldChOut), `${oldChOut.length}B`);
      // 위는 **명령 에코**만 보고도 통과한다. 출력 줄까지 다 나온 뒤에 붙여야 한다 — 아니면 그 출력이 새 채널로
      // 흘러 아래 "replay 없음: 다시 보내지 않는다"가 제품과 무관하게 빨개진다.
      if (!/ATTACH_BEFORE[\s\S]*ATTACH_BEFORE/.test(oldChOut)) await waitFor(ch1, /ATTACH_BEFORE/, 5000);
      await sleep(500);

      const ch2 = await cdp.openChannel();
      const att = await cdp.try("term_attach", { termId: TID, onData: ch2.ref });
      r.check("term_attach: 싱크 교체 성공", att.ok, att.code || "");
      // replay 를 안 주면 이전 출력은 다시 오지 않는다 — 이미 화면을 쥔 xterm 을 되붙이는 경로
      // (reattachAllTerminals)가 같은 내용을 두 번 그리지 않게 하는 계약이다. **아무것도 치기 전에** 잰다 —
      // 다음 명령을 친 뒤에 보면 PSReadLine 의 히스토리 제안이 앞 명령(…BEFORE)을 회색으로 그려 넣는다.
      await sleep(500);
      const idleAfterAttach = await ch2.text();
      r.check(
        "term_attach(replay 없음): 붙기 전 출력을 다시 보내지 않는다",
        !/ATTACH_BEFORE/.test(idleAfterAttach),
        `${idleAfterAttach.length}B`,
      );

      await ch1.drain();
      await cdp.invoke("term_write", {
        termId: TID,
        data: "echo ATTACH_AFTER\r",
      });
      const newCh = await waitFor(ch2, /ATTACH_AFTER/);
      const oldCh = await ch1.text();
      r.check("term_attach 후: ch2(새 채널) 출력 수신", /ATTACH_AFTER/.test(newCh));
      r.check("term_attach 후: ch1(옛 채널) 출력 안 받음", !/ATTACH_AFTER/.test(oldCh));

      // replay: 이 터미널을 **처음 그리는** 창이 붙을 때 그동안의 화면을 준다 — 첫 메시지 =
      // [cols u16 LE][rows u16 LE] + 최근 원시 출력. 이게 없던 동안 붙은 창(플로팅 분리·모아보기 별도 창·
      // 화면 새로고침)은 빈 화면이라 Enter 를 쳐야 프롬프트가 보였다(2026-11-25).
      const ch3 = await cdp.openChannel();
      const rep = await cdp.try("term_attach", { termId: TID, replay: true, onData: ch3.ref });
      let frame = [];
      for (const end = Date.now() + 5000; frame.length < 4 && Date.now() < end; await sleep(100))
        frame = frame.concat(await ch3.drain());
      const replayed = Buffer.from(frame.slice(4)).toString("utf8");
      r.check(
        "term_attach(replay): 첫 메시지 머리가 PTY 크기(80x24)",
        rep.ok && frame.slice(0, 4).join() === "80,0,24,0",
        rep.ok ? `머리=${frame.slice(0, 4).join()}` : rep.code || "",
      );
      r.check(
        "term_attach(replay): 붙기 전에 찍힌 출력이 다시 온다 — 새로 붙은 창이 빈 화면이 아니다",
        /ATTACH_BEFORE/.test(replayed) && /ATTACH_AFTER/.test(replayed),
        `${replayed.length}B`,
      );

      const ghost = await cdp.openChannel();
      const gat = await cdp.try("term_attach", {
        termId: "no-such-term",
        onData: ghost.ref,
      });
      r.check("term_attach: 없는 세션 → 오류", !gat.ok, gat.code || "");

      const gp = await cdp.try("term_project", { termId: "no-such-term" });
      r.check(
        "term_project: 없는 세션 → null",
        gp.ok && gp.r === null,
        gp.ok ? String(gp.r) : gp.code,
      );
    }
  } finally {
    await cdp.try("term_close", { termId: TID });
  }

  // ── 진단/로그 + 외부 알림 (읽기 전용 스모크 — 사용자 시크릿/채널은 건드리지 않는다) ──
  const logSt = await cdp.try("get_log_status", {});
  r.check(
    "get_log_status: {logDir,panicLogBytes,lastCrashAt}",
    logSt.ok &&
      typeof logSt.r?.logDir === "string" &&
      typeof logSt.r?.panicLogBytes === "number",
    logSt.ok ? logSt.r.logDir : logSt.code,
  );
  const crashLog = await cdp.try("read_crash_log", { maxBytes: 4096 });
  r.check(
    "read_crash_log: 문자열 반환",
    crashLog.ok && typeof crashLog.r === "string",
    crashLog.ok ? `len=${crashLog.r.length}` : crashLog.code,
  );

  const hasSlack = await cdp.try("notify_has_secret", { kind: "slack" });
  r.check(
    "notify_has_secret(slack): boolean",
    hasSlack.ok && typeof hasSlack.r === "boolean",
    hasSlack.ok ? String(hasSlack.r) : hasSlack.code,
  );
  const hasBad = await cdp.try("notify_has_secret", { kind: "bogus" });
  r.check("notify_has_secret: 알 수 없는 종류 → 오류", !hasBad.ok, hasBad.code || "(ok?)");

  // notify_test 는 시크릿이 없을 때만 — 설정돼 있으면 실제 전송되므로 사용자 채널 보호로 스킵.
  if (hasSlack.ok && hasSlack.r === false) {
    const t = await cdp.try("notify_test", { channel: "slack" }, { timeoutMs: 9000 });
    r.check(
      "notify_test(미설정 slack) → 설정 안내 오류",
      !t.ok && t.code !== "E2E_TIMEOUT",
      t.code || t.message?.slice(0, 40) || "(ok?)",
    );
  } else {
    r.skip("notify_test(slack)", "사용자 웹훅이 설정돼 있어 실제 전송 방지로 스킵");
  }
}
