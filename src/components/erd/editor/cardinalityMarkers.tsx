// 관계선 양끝 까마귀발(crow's-foot) 마커 — nexus cardinalityMarkers 이식.

import type { ErdEndCount } from "../../../lib/erd-types";

export type MarkerVariant = "one-req" | "one-opt" | "many-req" | "many-opt";

export const markerVariantFor = (count: ErdEndCount, optional: boolean): MarkerVariant => {
  if (count === "ONE") return optional ? "one-opt" : "one-req";
  return optional ? "many-opt" : "many-req";
};

/**
 * 표준 까마귀발 표기: 선 ─── [최소 글리프] [최대 글리프] [엔티티].
 * 선에 가까운 수식어 = MIN(바=필수, 원=선택), 엔티티에 가까운 수식어 = MAX(바=하나, 까마귀발=다수).
 * 선은 마커 뷰포트 왼쪽(x=0)에서 들어오고 글리프는 refX(엔티티에 닿는 점) 근처에 있다.
 */
function GlyphPaths({ variant, color, bg }: { variant: MarkerVariant; color: string; bg: string }) {
  const stroke = {
    stroke: color,
    strokeWidth: 1.4,
    fill: "none",
    strokeLinecap: "round" as const,
    strokeLinejoin: "round" as const,
  };
  // 원은 배경색으로 채워 뒤를 지나는 연결선을 가린다.
  const circleProps = { stroke: color, strokeWidth: 1.4, fill: bg };

  if (variant === "one-req") {
    // 단일 바 = "정확히 하나, 필수" — 선택(O) 표시가 없으면 필수-하나가 기본 해석이라 min-바는 생략.
    return (
      <g {...stroke}>
        <path d="M19 1 V13" />
      </g>
    );
  }
  if (variant === "one-opt") {
    return (
      <g {...stroke}>
        <circle {...circleProps} cx="6" cy="7" r="3.2" />
        <path d="M19 1 V13" />
      </g>
    );
  }
  if (variant === "many-req") {
    return (
      <g {...stroke}>
        <path d="M5 1 V13" />
        <path d="M10 7 L20 1" />
        <path d="M10 7 L20 7" />
        <path d="M10 7 L20 13" />
      </g>
    );
  }
  return (
    <g {...stroke}>
      <circle {...circleProps} cx="4" cy="7" r="2.8" />
      <path d="M9 7 L20 1" />
      <path d="M9 7 L20 7" />
      <path d="M9 7 L20 13" />
    </g>
  );
}

const GLYPH_WIDTH = 22;
const GLYPH_HEIGHT = 14;
const GLYPH_REF_X = 22;
const GLYPH_REF_Y = 7;

/** start 마커는 orient="auto-start-reverse" 로 자동 미러링된다 — 같은 마커를 양 끝에 쓴다. */
export function CardinalityMarker({
  idPrefix,
  variant,
  color,
  bg,
}: {
  /** 엣지 인스턴스마다 고유한 defs 네임스페이스 */
  idPrefix: string;
  variant: MarkerVariant;
  color: string;
  bg: string;
}) {
  return (
    <marker
      id={`${idPrefix}-${variant}`}
      viewBox={`0 0 ${GLYPH_WIDTH} ${GLYPH_HEIGHT}`}
      markerWidth={GLYPH_WIDTH}
      markerHeight={GLYPH_HEIGHT}
      refX={GLYPH_REF_X}
      refY={GLYPH_REF_Y}
      orient="auto-start-reverse"
      markerUnits="userSpaceOnUse"
    >
      <GlyphPaths variant={variant} color={color} bg={bg} />
    </marker>
  );
}
