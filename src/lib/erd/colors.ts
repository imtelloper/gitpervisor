// 테이블 색상 팔레트 + 자동 색상 지정 — nexus FRONTEND/src/lib/erd/colors.ts 이식.
//
// 임포트한 ERD 는 모든 테이블이 기본 색(파랑) 한 가지라 한눈에 구분이 안 된다.
// computeAutoColors 가 테이블을 묶어 그룹마다 다른 색을 준다. 묶는 기준은 우선순위대로:
//
//   1순위. 이름 계열  — EQUIP_COMMON_*, EQUIP_PROCESS_* 처럼 같은 접두를 공유하는 무리.
//   2순위. 관계       — 1순위에서 안 묶인 것들 중 관계로 연결된 무리.
//   3순위. 나머지     — 이름도 관계도 안 겹치는 낱개들. 한데 묶어 무채색 하나로.
//
// 색은 무리 수만큼 생성한다(고정 팔레트를 순환하지 않는다) — 실제 스키마(31테이블)만 해도 무리가
// 8개라 8색 팔레트로는 관계없는 무리끼리 같은 색이 되어버린다. COLOR_PALETTE 는 수동 색상 선택기 전용.

import type { ErdRelation, ErdTable } from "../erd-types";

export const COLOR_PALETTE = [
  "#3b82f6", // blue
  "#22c55e", // green
  "#a855f7", // purple
  "#eab308", // yellow
  "#f97316", // orange
  "#ef4444", // red
  "#06b6d4", // cyan
  "#64748b", // slate
];

export const DEFAULT_TABLE_COLOR = COLOR_PALETTE[0];

/** 어디에도 안 묶인 낱개들이 함께 쓰는 무채색. 채도가 없어 유채색 무리와 확실히 구분된다. */
export const UNGROUPED_COLOR = "#64748b";

const hslToHex = (h: number, s: number, l: number): string => {
  const a = (s / 100) * Math.min(l / 100, 1 - l / 100);
  const f = (n: number) => {
    const k = (n + h / 30) % 12;
    const c = l / 100 - a * Math.max(-1, Math.min(k - 3, 9 - k, 1));
    return Math.round(255 * c)
      .toString(16)
      .padStart(2, "0");
  };
  return `#${f(0)}${f(8)}${f(4)}`;
};

/**
 * 무리 n개에 서로 다른 색을 만든다. 색상환을 균등 분할하되 명도를 두 단으로 번갈아 줘서, 무리가 많아
 * 색상 간격이 좁아져도 이웃끼리 구분된다. 파랑(210°)에서 시작해 무리가 적을 때는 기본색 인상을 유지한다.
 */
export const groupColors = (n: number): string[] =>
  Array.from({ length: n }, (_, i) => hslToHex((210 + (i * 360) / n) % 360, 72, i % 2 ? 45 : 57));

/** 그룹이 되려면 최소 이 수 이상 모여야 한다. 혼자면 다음 순위로 넘어간다. */
const MIN_GROUP = 2;

/** 이 수 이하로 모인 계열은 더 쪼개지 않는다 — 접두를 깊게 파고들수록 무리가 잘게 부서져 색이 의미를 잃는다. */
const SPLIT_MIN = 6;

/** 이름을 대문자 토큰으로 쪼갠다. 구분자(_ - . 공백)와 camelCase 경계 모두 인식. */
const tokenize = (name: string): string[] =>
  name
    .replace(/([a-z0-9])([A-Z])/g, "$1 $2")
    .split(/[^A-Za-z0-9]+/)
    .filter(Boolean)
    .map((s) => s.toUpperCase());

type Item = { id: string; tokens: string[] };

/**
 * 이름 접두 트리를 훑어 계열을 만든다. 한 마디(depth)씩 내려가되 **더 쪼개는 게 이득일 때만** 내려간다 —
 * 무리가 충분히 크고(SPLIT_MIN 초과) 쪼갠 결과 중 둘 이상이 여전히 무리를 이룰 때. 이 조건이 없으면
 * EQUIP_* 40개가 한 색이 되거나(안 쪼갬), 반대로 SYS_CODE/SYS_USER/SYS_MENU 가 전부 낱개로 흩어진다(무조건 쪼갬).
 */
function nameGroups(items: Item[], depth: number, out: string[][]): void {
  const children = new Map<string, Item[]>();
  const ended: Item[] = []; // 이 깊이에서 이름이 끝난 것들(접두 그 자체)
  for (const it of items) {
    if (it.tokens.length <= depth) {
      ended.push(it);
      continue;
    }
    const tok = it.tokens[depth];
    const arr = children.get(tok);
    if (arr) arr.push(it);
    else children.set(tok, [it]);
  }

  // depth 0(뿌리)은 항상 쪼갠다 — 안 그러면 전부 한 무리.
  const worthSplitting =
    depth === 0 ||
    (items.length > SPLIT_MIN && [...children.values()].filter((v) => v.length >= MIN_GROUP).length >= 2);

  if (!worthSplitting) {
    out.push(items.map((i) => i.id));
    return;
  }
  if (ended.length) out.push(ended.map((i) => i.id));
  for (const sub of children.values()) nameGroups(sub, depth + 1, out);
}

/** 테이블별 색상을 계산한다. 색이 바뀌는 테이블만 돌려준다. */
export function computeAutoColors(tables: ErdTable[], relations: ErdRelation[]): { id: string; color: string }[] {
  if (tables.length === 0) return [];

  // ── 1순위: 이름 계열 ──
  const raw: string[][] = [];
  nameGroups(
    tables.map((t) => ({ id: t.id, tokens: tokenize(t.name) })),
    0,
    raw,
  );
  const groups = raw.filter((g) => g.length >= MIN_GROUP);
  const assigned = new Set(groups.flat());

  // ── 2순위: 남은 것들 중 관계로 연결된 무리 ──
  const rest = tables.map((t) => t.id).filter((u) => !assigned.has(u));
  const restSet = new Set(rest);
  const adj = new Map<string, string[]>(rest.map((u) => [u, []]));
  for (const r of relations) {
    // 양끝이 모두 남은 테이블일 때만 잇는다 — 이미 계열이 정해진 테이블을 끌어들이면 1순위가 무의미해진다.
    if (!restSet.has(r.fromTableId) || !restSet.has(r.toTableId)) continue;
    if (r.fromTableId === r.toTableId) continue;
    adj.get(r.fromTableId)?.push(r.toTableId);
    adj.get(r.toTableId)?.push(r.fromTableId);
  }
  const seen = new Set<string>();
  const singles: string[] = [];
  for (const start of rest) {
    if (seen.has(start)) continue;
    const stack = [start];
    const comp: string[] = [];
    seen.add(start);
    for (let cur = stack.pop(); cur !== undefined; cur = stack.pop()) {
      comp.push(cur);
      for (const nb of adj.get(cur) ?? []) {
        if (!seen.has(nb)) {
          seen.add(nb);
          stack.push(nb);
        }
      }
    }
    // ── 3순위: 관계도 없는 낱개는 따로 모아 무채색 하나로 ──
    if (comp.length >= MIN_GROUP) groups.push(comp);
    else singles.push(comp[0]);
  }

  // 큰 무리부터 색상환 앞쪽(파랑 계열)을 받는다.
  groups.sort((a, b) => b.length - a.length);

  const colorOf = new Map<string, string>();
  const palette = groupColors(groups.length);
  groups.forEach((g, i) => {
    for (const u of g) colorOf.set(u, palette[i]);
  });
  for (const u of singles) colorOf.set(u, UNGROUPED_COLOR);

  const out: { id: string; color: string }[] = [];
  for (const t of tables) {
    const c = colorOf.get(t.id);
    if (c !== undefined && c !== t.color) out.push({ id: t.id, color: c });
  }
  return out;
}
