// 서비스 목록 다중 선택·태그 편집의 순수 계산 — 화면(ServicesView)과 떼어 둔다.

/** anchor 부터 target 까지(양 끝 포함), **정렬·필터가 적용된 지금 보이는 순서**의 이름들.
 *  anchor 가 지금 안 보이면(필터로 빠짐) target 하나만 — 숨은 행까지 끌려 들어오면 안 된다. */
export function rangeSelect(visible: readonly string[], anchor: string | null, target: string): string[] {
  const b = visible.indexOf(target);
  if (b < 0) return [];
  const a = anchor == null ? -1 : visible.indexOf(anchor);
  if (a < 0) return [target];
  return a <= b ? visible.slice(a, b + 1) : visible.slice(b, a + 1);
}

/** 서비스 이름 → 사용자가 붙인 태그(정렬·중복 없음). 태그가 없으면 키가 없다. */
export type ServiceTags = Record<string, string[]>;

const MAX_TAG_LEN = 32;

/** "개발, db ,개발" → ["db", "개발"] — 쉼표로 나누고 다듬어 중복·빈 값을 뺀다. */
export function parseTagInput(raw: string): string[] {
  const tags = raw
    .split(/[,，]/)
    .map((t) => t.trim().slice(0, MAX_TAG_LEN))
    .filter((t) => t.length > 0);
  return [...new Set(tags)].sort((a, b) => a.localeCompare(b));
}

/** 고른 서비스 모두에 붙은 태그 — 여럿을 한꺼번에 편집할 때 입력란의 처음 값. */
export function commonTags(tags: ServiceTags, names: readonly string[]): string[] {
  if (names.length === 0) return [];
  const [first, ...rest] = names;
  return (tags[first] ?? []).filter((t) => rest.every((n) => (tags[n] ?? []).includes(t)));
}

/** 공통 태그 `before` 를 `after` 로 바꾼다 — 서비스마다 따로 붙은 태그는 그대로 둔다
 *  (여러 개를 골라 "태그 지정"할 때 각자의 다른 태그를 지우지 않게). */
export function applyTagEdit(
  tags: ServiceTags,
  names: readonly string[],
  before: readonly string[],
  after: readonly string[],
): ServiceTags {
  const next: ServiceTags = { ...tags };
  for (const n of names) {
    const kept = (tags[n] ?? []).filter((t) => !before.includes(t));
    const merged = [...new Set([...kept, ...after])].sort((a, b) => a.localeCompare(b));
    if (merged.length > 0) next[n] = merged;
    else delete next[n];
  }
  return next;
}

/** 어딘가에 붙어 있는 태그 전부(필터 칩 목록). */
export function allTags(tags: ServiceTags): string[] {
  return [...new Set(Object.values(tags).flat())].sort((a, b) => a.localeCompare(b));
}
