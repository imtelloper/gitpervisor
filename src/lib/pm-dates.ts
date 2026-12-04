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

/** now 에서 다음 로컬 자정(다음 날의 첫 순간)까지 ms. 24시간을 더하지 않고 달력 필드로 — 서머타임 날은 23·25시간이다. */
export function pmMsUntilNextLocalMidnight(now: Date): number {
  return new Date(now.getFullYear(), now.getMonth(), now.getDate() + 1).getTime() - now.getTime();
}

/** 필터 규칙의 날짜 값 — "YYYY-MM-DD" 그대로, 또는 상대 토큰 "today" · "today+N" · "today-N"(N 일). 못 읽으면 null.
 *  상대 토큰을 쓰는 이유: 뷰는 파일에 저장된다 — "7일 안"을 날짜로 박으면 다음 날부터 틀린 필터가 된다. */
export function pmResolveDateToken(token: string, today: string): string | null {
  if (/^\d{4}-\d{2}-\d{2}$/.test(token)) return token;
  const m = /^today(?:([+-])(\d{1,5}))?$/.exec(token);
  const t = /^(\d{4})-(\d{2})-(\d{2})$/.exec(today);
  if (!m || !t) return null;
  const n = m[2] ? Number(m[2]) * (m[1] === "-" ? -1 : 1) : 0;
  // UTC 로 센다 — 로컬 Date 는 서머타임 경계에서 하루가 23·25시간이라 자정 근처에서 날짜가 밀린다.
  const d = new Date(Date.UTC(Number(t[1]), Number(t[2]) - 1, Number(t[3]) + n));
  return `${d.getUTCFullYear()}-${pad2(d.getUTCMonth() + 1)}-${pad2(d.getUTCDate())}`;
}

/** "YYYY-MM-DD" 의 UTC 자정 — Intl 로 표시할 때는 timeZone "UTC" 와 짝지어 쓴다. */
export function pmYmdToUtcMs(ymd: string): number {
  return Date.UTC(Number(ymd.slice(0, 4)), Number(ymd.slice(5, 7)) - 1, Number(ymd.slice(8, 10)));
}

function pmUtcMsToYmd(ms: number): string {
  const d = new Date(ms);
  return `${d.getUTCFullYear()}-${pad2(d.getUTCMonth() + 1)}-${pad2(d.getUTCDate())}`;
}

/** "YYYY-MM-DD" 에서 n 일 뒤(음수면 앞). */
export function pmAddDays(ymd: string, n: number): string {
  return pmUtcMsToYmd(pmYmdToUtcMs(ymd) + n * 86_400_000);
}

/** a → b 일수(b 가 뒤면 양수). */
export function pmDiffDays(a: string, b: string): number {
  return Math.round((pmYmdToUtcMs(b) - pmYmdToUtcMs(a)) / 86_400_000);
}

/** 요일 0(일)~6(토). */
export function pmWeekday(ymd: string): number {
  return new Date(pmYmdToUtcMs(ymd)).getUTCDay();
}

/** ymd 가 든 달의 1일에서 n 달 뒤의 1일(캘린더 ◀ ▶). */
export function pmMonthShift(ymd: string, n: number): string {
  const total = Number(ymd.slice(0, 4)) * 12 + Number(ymd.slice(5, 7)) - 1 + n;
  const y = Math.floor(total / 12);
  return `${y}-${pad2(total - y * 12 + 1)}-01`;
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
