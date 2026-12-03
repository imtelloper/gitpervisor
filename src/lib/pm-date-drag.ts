// 프로젝트(작업 관리) 막대 끌기 → 날짜 변경 — 순수 함수. 캘린더 · 간트가 같이 쓴다.
// React·tauri·i18n import 금지: `node --test`(tests/unit/pm-date-drag.test.ts)가 그대로 실행한다.

import { pmAddDays } from "./pm-dates.ts";
import type { PmTask, PmTaskChange } from "./pm-types";

/** 막대를 끌었을 때의 날짜 변경. part: 통째 이동 | 시작 끝 | 마감 끝. 바뀌는 게 없으면 빈 배열. */
export function pmDateDragChanges(
  task: Pick<PmTask, "startDate" | "dueDate">,
  part: "move" | "start" | "end",
  deltaDays: number,
): PmTaskChange[] {
  const { startDate, dueDate } = task;
  const from = startDate ?? dueDate;
  const to = dueDate ?? startDate;
  if (from === null || to === null || deltaDays === 0) return [];
  const changes: PmTaskChange[] = [];
  switch (part) {
    case "move":
      // 있는 날짜만 옮긴다 — 마감만 있던 작업에 시작일을 만들어 넣지 않는다.
      if (startDate !== null) changes.push({ field: "startDate", value: pmAddDays(startDate, deltaDays) });
      if (dueDate !== null) changes.push({ field: "dueDate", value: pmAddDays(dueDate, deltaDays) });
      break;
    case "start": {
      const moved = pmAddDays(from, deltaDays);
      const next = moved > to ? to : moved;
      // 구간이 그대로면 없는 날짜를 만들지도 않는다(마감만 있는 작업의 시작을 앞으로 밀어 막힌 경우).
      if (next === from) return [];
      changes.push({ field: "startDate", value: next });
      // 시작만 있던 작업이면 마감 끝이 지금까지 시작일에 기대고 있었다 — 제자리에 고정해 둔다.
      if (dueDate === null) changes.push({ field: "dueDate", value: to });
      break;
    }
    case "end": {
      const moved = pmAddDays(to, deltaDays);
      const next = moved < from ? from : moved;
      if (next === to) return [];
      changes.push({ field: "dueDate", value: next });
      if (startDate === null) changes.push({ field: "startDate", value: from });
      break;
    }
    default: {
      const never: never = part;
      throw new Error(`pmDateDragChanges: unknown part ${String(never)}`);
    }
  }
  return changes;
}
