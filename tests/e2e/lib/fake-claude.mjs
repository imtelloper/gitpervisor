// 가짜 Claude Code — e2e 88(채팅 보기)이 앱 터미널 안에서 띄운다. 화면 모양 · 상태 파일 · 기록 줄은 실측 2.1.358 을 옮긴 것이다.
//   node fake-claude.mjs <설정 폴더(~/.claude)> <projects 아래 폴더 이름> <세션 id> <받은 입력을 적을 파일>
// 특별한 말: "승인" = 승인 창을 띄운다 · "질문" = 질문 둘을 묻는다 · "딴질문" = 기록과 다른 순서로 묻는다 · "길게" = 긴 답 ·
// "먹통" = 그 뒤 입력을 되비치지 않는다(글자 u 로 푼다) · "/exit" = 끝낸다.
import { execFileSync } from "node:child_process";
import { appendFileSync, mkdirSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";

import { questionDialog } from "./fake-question-dialog.mjs";

const [root, folder, sessionId, logFile] = process.argv.slice(2);
const reg = join(root, "sessions", `${process.pid}.json`);
const transcript = join(root, "projects", folder, `${sessionId}.jsonl`);
mkdirSync(join(root, "sessions"), { recursive: true });
mkdirSync(join(root, "projects", folder), { recursive: true });

const startedAt = Date.now();
const procStart =
  process.platform === "win32"
    ? execFileSync("powershell.exe", ["-NoProfile", "-Command", `(Get-Process -Id ${process.pid}).StartTime.ToFileTimeUtc()`]).toString().trim()
    : undefined;
const say = (o) => appendFileSync(transcript, JSON.stringify({ timestamp: new Date().toISOString(), sessionId, cwd: process.cwd(), ...o }) + "\n");
const user = (text) => say({ type: "user", message: { role: "user", content: text } });
const reply = (text) => say({ type: "assistant", message: { model: "claude-opus-5-6", content: [{ type: "text", text }] } });
const call = (id, name, input) => say({ type: "assistant", message: { model: "claude-opus-5-6", content: [{ type: "tool_use", id, name, input }] } });
const result = (id, content, is_error = false, toolUseResult) => say({ type: "user", toolUseResult, message: { role: "user", content: [{ type: "tool_result", tool_use_id: id, content, is_error }] } });

let box = "";
let dialog = false;
/** 떠 있는 질문 창. */
let question = null;
let mute = false;
let status = "idle";
const setStatus = (s) => {
  status = s;
  writeFileSync(reg, JSON.stringify({ pid: process.pid, sessionId, cwd: process.cwd(), kind: "interactive", procStart, startedAt, updatedAt: Date.now(), status }));
};
const quit = () => {
  rmSync(reg, { force: true });
  process.stdout.write("\x1b[?2004l\x1b[?1049l");
  process.exit(0);
};

function draw() {
  const rows = process.stdout.rows || 24;
  const rule = "─".repeat(Math.max(30, (process.stdout.columns || 80) - 1));
  const at = (r, s) => `\x1b[${r};1H${s}`;
  let out = "\x1b[H\x1b[2J" + at(1, "가짜 Claude Code");
  if (question) {
    const lines = question.lines();
    out += lines.map((l, i) => at(rows - lines.length + 1 + i, l)).join("");
  } else if (dialog) {
    const lines = [rule, " Bash command", " echo hi > m0.txt", "", " Do you want to proceed?", " ❯ 1. Yes", "   2. No", "", " tab to amend · esc to cancel"];
    out += lines.map((l, i) => at(rows - lines.length + 1 + i, l)).join("") + at(rows - 3, " ");
  } else {
    // 입력칸 글을 마지막에 그려 커서가 글 끝에 남게 한다. 빈 칸에는 안내 글이 있고 커서는 첫 글자 자리다.
    const lines = box ? box.split("\r").map((l, i) => (i ? "  " : "❯ ") + l) : ["❯ "];
    const top = rows - 2 - lines.length;
    out += at(top, rule) + at(top + lines.length + 1, rule) + at(rows, "  ⏸ manual mode on");
    if (!box) out += at(top + 1, '❯ Try "how do I log an error?"');
    out += lines.map((l, i) => at(top + 1 + i, l)).join("");
  }
  process.stdout.write(out);
}

function submit() {
  const text = box.replace(/\r/g, "\n");
  box = "";
  if (text === "/exit") quit();
  user(text);
  if (text === "먹통") mute = true;
  else if (text === "승인") {
    call("ask1", "Bash", { command: "echo hi > m0.txt" });
    dialog = true;
    setStatus("waiting");
  } else if (text === "질문" || text === "딴질문") {
    const questions = [
      { question: "어떤 색으로 할까요?", header: "색", multiSelect: false, options: [{ label: "파랑", description: "차분함" }, { label: "빨강", description: "눈에 띔" }] },
      { question: "과일은?", header: "과일", multiSelect: true, options: [{ label: "사과", description: "빨갛다" }, { label: "배", description: "크다" }] },
    ].slice(text === "질문" ? 0 : 1);
    call(`q-${text}`, "AskUserQuestion", { questions });
    const shown = text === "질문" ? questions : questions.map((q) => ({ ...q, options: [...q.options].reverse() }));
    question = Object.assign(questionDialog(shown, Math.max(30, (process.stdout.columns || 80) - 1)), { id: `q-${text}` });
    setStatus("waiting");
  } else if (text === "길게") setTimeout(() => reply(Array.from({ length: 80 }, (_, i) => `${i + 1}번째 줄`).join("\n\n")), 100);
  else setTimeout(() => reply(`받은 말: ${text.replace(/\n/g, " / ")}`), 200);
}

function key(k) {
  appendFileSync(logFile, JSON.stringify(k) + "\n");
  if (k === "u") mute = false;
  else if (question) {
    const answers = question.key(k);
    if (answers) {
      const { id } = question;
      question = null;
      setStatus("idle");
      result(id, "답함", false, { answers });
      reply(`고른 답: ${Object.values(answers).join(" / ")}`);
    }
  }
  else if (dialog) {
    if (k !== "1" && k !== "\r") return; // 진짜처럼 Enter 도 승인이다 — 새면 여기서 드러난다
    dialog = false;
    setStatus("idle");
    result("ask1", "승인됨");
    reply("승인받아 실행했습니다");
  } else if (mute) return;
  else if (k === "\r") box && submit();
  else if (k.startsWith("\x1b[200~")) box += k.slice(6, -6);
  draw();
}

user("빌드해줘");
call("t1", "Bash", { command: "npm run build" });
result("t1", "빌드 실패 로그", true);
call("t2", "Edit", { file_path: "src/a.ts" });
result("t2", "고침", false, { filePath: join(process.cwd(), "src", "a.ts"), structuredPatch: [{ oldStart: 1, oldLines: 3, newStart: 1, newLines: 3, lines: [" 첫 줄", "-옛 줄", "+새 줄"] }] });
say({ type: "attachment", attachment: { type: "skill_listing", isInitial: true, names: ["gpv-e2e:살피기"], content: "- gpv-e2e:살피기: 가짜 스킬 설명" } });
reply("`src/a.ts:2` 와 `npm run build` · `gpv-none.ts` 를 고쳤습니다. [문서](https://gpv-e2e.invalid/doc) ![그림](https://gpv-e2e.invalid/leak.png)");
setStatus("idle");
process.stdin.setRawMode(true);
process.stdin.setEncoding("utf8");
process.stdout.write("\x1b[?1049h\x1b[?2004h");
process.stdout.on("resize", draw);
draw();

let buf = "";
process.stdin.on("data", (d) => {
  buf += d;
  while (buf) {
    if ("\x1b[200~".startsWith(buf.slice(0, 6)) || buf.startsWith("\x1b[200~")) {
      const end = buf.indexOf("\x1b[201~");
      if (end < 0) {
        const held = buf;
        if (buf === "\x1b") setTimeout(() => buf === held && ((buf = ""), key("\x1b")), 100);
        return;
      }
      key(buf.slice(0, end + 6));
      buf = buf.slice(end + 6);
      continue;
    }
    const seq = /^\x1b\[[0-9;?]*[ -/]*[@-~]/.exec(buf)?.[0]; // 터미널의 자동 응답 — 버린다
    if (!seq || seq === "\x1b[C") key(seq ?? buf[0]); // → 는 질문 창에서 다음 질문으로 간다
    buf = buf.slice(seq ? seq.length : 1);
  }
});
