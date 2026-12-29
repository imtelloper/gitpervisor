// Claude Code 의 질문 창(AskUserQuestion) 흉내 — 화면 모양과 키 동작은 2026-12-29 실측(2.1.358)을 옮긴 것이다.
// 단위 시험(agent-chat-answer)과 가짜 Claude(e2e 88)가 같이 쓴다. 터미널에 그리는 일은 부르는 쪽이 한다.

/** `questions` 는 AskUserQuestion 의 입력 그대로. `lines()` 는 칸막이 줄부터, `key()` 는 끝나면 { 질문: 답 } 을 돌려준다. */
export function questionDialog(questions, width = 80) {
  const state = questions.map(() => ({ checked: new Set(), other: "" }));
  let at = 0;
  let row = 0;
  const several = questions.length > 1;
  const answer = (i) => [...[...state[i].checked].sort().map((n) => questions[i].options[n].label), state[i].other].filter(Boolean).join(", ");
  const finish = () => Object.fromEntries(questions.map((q, i) => [q.question, answer(i)]));
  const next = () => {
    at++;
    row = 0;
    return several ? null : finish();
  };
  return {
    lines() {
      const tabs = several
        ? "  Ask  " + questions.map((q, i) => ` ${q.header}${answer(i) ? " ✔" : ""} `).join(" ") + "  Submit"
        : `  Ask · ${questions[0].header}`;
      const out = ["─".repeat(width), tabs, ""];
      if (at === questions.length) {
        return [...out, ...questions.map((q, i) => `  ${q.header}:  ${answer(i)}`), "", "  ❯ 1. Submit answers", "    2. Cancel", "", "  ↑/↓ to navigate · enter to select · esc to cancel"];
      }
      const q = questions[at];
      const n = q.options.length;
      const point = (i) => (row === i ? "❯" : " ");
      const box = (on) => (q.multiSelect ? `[${on ? "✔" : " "}] ` : "");
      // 긴 물음은 앞에 막대를 긋고 꺾어 그린다.
      for (let i = 0; i < q.question.length; i += 30) out.push(q.question.length > 30 ? `  │ ${q.question.slice(i, i + 30)}` : `  ${q.question}`);
      q.options.forEach((o, i) => out.push(`  ${point(i)} ${i + 1}. ${box(state[at].checked.has(i))}${o.label}`, `       ${o.description}`));
      out.push(`  ${point(n)} ${n + 1}. ${box(!!state[at].other)}${state[at].other || "Type something else"}`);
      if (q.multiSelect) out.push(`  ${point(n + 1)}    ${several ? "Next" : "Submit"}`);
      return [...out, "", "  ↑/↓ to navigate · enter to select · esc to cancel"];
    },
    key(k) {
      if (at === questions.length) return k === "1" || k === "\r" ? finish() : null;
      const q = questions[at];
      const n = q.options.length;
      if (k.startsWith("\x1b[200~")) {
        if (q.multiSelect || row === n) {
          row = n;
          state[at].other += k.slice(6, -6);
        }
        return null;
      }
      if (k === "\x1b[C") {
        if (several) return next();
        if (q.multiSelect) row = n + 1;
        return null;
      }
      if (k === "\r") {
        if (row === n + 1) return next();
        if (row === n) {
          if (!q.multiSelect) return state[at].other ? next() : null;
          row = n + 1;
          return null;
        }
        k = String(row + 1);
      }
      const i = Number(k) - 1;
      if (!(i >= 0 && i <= n) || (row === n && state[at].other)) return null;
      if (i === n) {
        if (!q.multiSelect) row = n;
        return null;
      }
      if (q.multiSelect) {
        if (!state[at].checked.delete(i)) state[at].checked.add(i);
        return null;
      }
      state[at].checked = new Set([i]);
      return next();
    },
  };
}
