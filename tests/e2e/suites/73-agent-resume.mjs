// 세션 이어서 열기(Claude·Codex)의 입력 줄 — 셸별 따옴표·거절 규칙.
//
// 이 줄은 사용자의 터미널에 **그대로 타이핑된다.** cwd 는 전사·rollout 에서 온 값(복제한 저장소의 폴더 이름일 수 있다)이라
// 따옴표를 빠져나가면 임의 명령이 된다 — 보안 경계다. TS 단위 테스트 러너가 없어 dev 훅(__gpv.agentResume)으로 순수 함수를
// 직접 부른다(48 ⑧ 의 buildMessages 와 같은 방식). 앱 상태를 바꾸지 않는다.
//
// 재는 것:
//  - formatAgentResume(rec, shell, startDir): 재시작 재개·"새 탭에서 이어서"가 쓰는 줄. 이동이 실패하면 재개하지 않는 한 줄.
//  - planResume(session, target, …): "이 터미널에서 이어서"는 앞에서 도는 프로그램이 띄운 셸이 아닐 수 있어(ssh·wsl·중첩 셸)
//    어느 셸에서든 특별한 글자가 든 cwd 를 거절한다.

export const name = "세션 이어서 열기 줄 (Claude·Codex — 셸별 따옴표·거절)";

const J = JSON.stringify;
const ID = "01a20635-598b-7000-8000-000000000001";

export async function run({ cdp, report: r }) {
  const has = await cdp.eval(`!!(window.__gpv && window.__gpv.agentResume && window.__gpv.agentResume.formatAgentResume)`);
  if (!has) {
    r.skip("세션 이어서 열기 줄", "window.__gpv.agentResume 미노출(dev 빌드 아님)");
    return;
  }
  const line = (agent, cwd, shell, startDir = "", sessionId = ID) =>
    cdp.eval(`window.__gpv.agentResume.formatAgentResume(${J({ agent, sessionId, cwd })}, ${J(shell)}, ${J(startDir)})`);
  const eq = async (label, got, want) => r.check(label, (await got) === want, `기대 ${J(want)} · 실제 ${J(await got)}`);

  // ── 에이전트별 명령 ──
  await eq("Claude: 같은 폴더면 이동 없이 claude --resume", line("claude", "C:\\repo", "pwsh.exe", "C:\\repo"), `claude --resume ${ID}\r`);
  await eq("Codex: 같은 폴더면 이동 없이 codex resume", line("codex", "C:\\repo", "pwsh.exe", "c:/repo/"), `codex resume ${ID}\r`);

  // ── 셸별 한 줄: 이동이 실패하면 재개하지 않는다 ──
  await eq(
    "pwsh: Set-Location -LiteralPath … ; if ($?) { … }",
    line("codex", "C:\\src\\my repo", "C:\\Program Files\\PowerShell\\7\\pwsh.exe"),
    `Set-Location -LiteralPath 'C:\\src\\my repo'; if ($?) { codex resume ${ID} }\r`,
  );
  await eq(
    "powershell: 작은따옴표(곧은 것·둥근 것)는 두 번 써서 닫히지 않게",
    line("claude", "C:\\it's\\a’b", "powershell.exe"),
    `Set-Location -LiteralPath 'C:\\it''s\\a’’b'; if ($?) { claude --resume ${ID} }\r`,
  );
  await eq("cmd: cd /d \"…\" && …", line("codex", "C:\\src\\my repo", "cmd.exe"), `cd /d "C:\\src\\my repo" && codex resume ${ID}\r`);
  await eq("bash: cd -- '…' && … (작은따옴표는 '\\'' 로)", line("claude", "/home/u/it's", "/bin/bash"), `cd -- '/home/u/it'\\''s' && claude --resume ${ID}\r`);
  await eq("zsh: 옵션처럼 보이는 폴더도 -- 뒤라 안전", line("codex", "-rf", "/usr/bin/zsh"), `cd -- '-rf' && codex resume ${ID}\r`);
  await eq(
    "fish: 백슬래시·작은따옴표 앞에 \\ , && 대신 ; and",
    line("codex", "/tmp/a\\'b", "/usr/bin/fish"),
    `cd -- '/tmp/a\\\\\\'b'; and codex resume ${ID}\r`,
  );

  // ── 거절: 따옴표로 막을 수 없으면 아무것도 보내지 않는다(null) ──
  for (const [why, cwd] of [
    ["큰따옴표", 'C:\\a"b'],
    ["% (변수 확장)", "C:\\a%PATH%"],
    ["! (지연 확장)", "C:\\a!b"],
    ["UNC 경로(cmd 는 cd 못 함)", "\\\\srv\\share\\repo"],
  ])
    await eq(`cmd 거절: ${why}`, line("codex", cwd, "cmd.exe"), null);
  await eq("제어 문자가 든 cwd 는 어느 셸에서도 거절", line("claude", "C:\\a\nwhoami", "pwsh.exe"), null);
  for (const bad of ["", "abc", `${ID}; whoami`, `${ID}\r`, "../../x", `'${ID}'`])
    await eq(`세션 id 가 UUID 가 아니면 거절: ${J(bad)}`, line("codex", "C:\\repo", "pwsh.exe", "", bad), null);

  // ── "이 터미널에서 이어서": 앞에서 도는 것이 띄운 셸이 아닐 수 있다 → 특수 문자 cwd 는 거절 ──
  const plan = (cwd, target) =>
    cdp.eval(`window.__gpv.agentResume.planResume(${J({ id: ID, cwd })}, ${J(target)}, "p1", []).kind`);
  for (const cwd of ["C:\\src\\a&calc", "C:\\x\\$(id)", "C:\\src\\it's", "C:\\src\\(old)", 'C:\\a"b', "C:\\a`b", "C:\\a;b", "C:\\a|b", "C:\\a%b", "C:\\a’b"]) {
    await eq(`이 터미널: 특수 문자 cwd 거절 ${J(cwd)}`, plan(cwd, "thisTerminal"), "unsafeCwd");
    await eq(`새 탭: 같은 cwd 는 셸별 따옴표로 처리(ok) ${J(cwd)}`, plan(cwd, "newTab"), "ok");
  }
  await eq("이 터미널: 평범한 경로(공백 포함)는 ok", plan("C:\\src\\my repo", "thisTerminal"), "ok");
  await eq("세션 id 가 UUID 가 아니면 badId", cdp.eval(`window.__gpv.agentResume.planResume({ id: "x; whoami", cwd: "C:\\\\r" }, "newTab", "p1", []).kind`), "badId");
}
