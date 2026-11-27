// 관계 카디널리티 프리셋 — nexus FRONTEND/src/lib/erd/presets.ts 이식.
// 왼쪽 도구줄의 관계 도구 4종·핸들 드래그 연결의 카디널리티. FROM = 부모(ONE-필수), TO = 자식.

import type { ErdEndCount } from "../erd-types";

export interface RelationPreset {
  id: string;
  /** 표기 그대로 보인다("0..N") — 번역 대상이 아니다. */
  label: string;
  fromCount: ErdEndCount;
  fromOptional: boolean;
  toCount: ErdEndCount;
  toOptional: boolean;
}

export const RELATION_PRESETS: RelationPreset[] = [
  { id: "opt-one", label: "0..1", fromCount: "ONE", fromOptional: false, toCount: "ONE", toOptional: true },
  { id: "opt-many", label: "0..N", fromCount: "ONE", fromOptional: false, toCount: "MANY", toOptional: true },
  { id: "mand-one", label: "1..1", fromCount: "ONE", fromOptional: false, toCount: "ONE", toOptional: false },
  { id: "mand-many", label: "1..N", fromCount: "ONE", fromOptional: false, toCount: "MANY", toOptional: false },
];

export const DEFAULT_RELATION_PRESET: RelationPreset = RELATION_PRESETS[1];
