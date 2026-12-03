// 프로젝트(작업 관리) 날짜 계산 — 순수 함수(DOCS/project-tasks-design.md §9). React·tauri·i18n import 금지:
// `node --test`(tests/unit/pm-dates.test.ts)가 이 파일을 그대로 실행한다.
//
// 작업 날짜는 "YYYY-MM-DD" 문자열이다(시각·시간대 없음). 같은 형식끼리는 문자열 비교가 곧 날짜 비교라
// Date 로 바꾸지 않는다 — Date("2026-12-03") 은 UTC 자정으로 읽혀 UTC 보다 늦은 시간대에서 하루 밀린다.

const pad2 = (n: number) => String(n).padStart(2, "0");

/** 로컬(이 PC 시간대) 오늘 — "YYYY-MM-DD". */
export function pmTodayLocal(now: Date = new Date()): string {
  return `${now.getFullYear()}-${pad2(now.getMonth() + 1)}-${pad2(now.getDate())}`;
}

/** 마감일이 오늘보다 앞서면 기한 지남. 오늘 마감은 아직 지나지 않았다. */
export function pmIsOverdue(due: string | null, today: string): boolean {
  return due !== null && due < today;
}

/** 표시용 짧은 날짜 — 올해면 "12/11", 다른 해면 "2027/1/5". 형식이 깨진 값은 그대로 돌려준다. */
export function pmShortDate(ymd: string, today: string): string {
  const m = /^(\d{4})-(\d{2})-(\d{2})$/.exec(ymd);
  if (!m) return ymd;
  const md = `${Number(m[2])}/${Number(m[3])}`;
  return m[1] === today.slice(0, 4) ? md : `${m[1]}/${md}`;
}

/** 댓글·이력 시각 표시 — ISO 시각을 로컬 "12/3 14:05"(다른 해면 연도 앞에). 읽을 수 없으면 원문. */
export function pmShortDateTime(iso: string, now: Date = new Date()): string {
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return iso;
  const hm = `${pad2(d.getHours())}:${pad2(d.getMinutes())}`;
  return `${pmShortDate(pmTodayLocal(d), pmTodayLocal(now))} ${hm}`;
}
