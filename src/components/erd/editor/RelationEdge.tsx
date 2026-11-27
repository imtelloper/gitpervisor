// 관계선 — nexus RelationEdge 이식. 라우팅 계획(형제 분산·직선화·코리도 레인)은 EditorCanvas 가 data 로 넘긴다.

import { memo, useCallback, useState } from "react";
import { BaseEdge, EdgeLabelRenderer, getSmoothStepPath, useReactFlow, type Edge, type EdgeProps } from "@xyflow/react";
import { CardinalityMarker, markerVariantFor } from "./cardinalityMarkers";
import { useEditorDisplay } from "./EditorContext";
import type { ErdEndCount } from "../../../lib/erd-types";
import { useMessages } from "../../../i18n/ui-language";

export type RelationEdgeData = {
  fromCount: ErdEndCount;
  fromOptional: boolean;
  toCount: ErdEndCount;
  toOptional: boolean;
  identifying: boolean;
  label?: string | null;
  fromTableName?: string;
  fromColumnName?: string;
  toTableName?: string;
  toColumnName?: string;
  /** 같은 source 핸들을 공유하는 엣지들의 부채꼴 분산용 부호 있는 인덱스 */
  sourceOffsetIndex?: number;
  /** 같은 target 핸들을 공유하는 엣지들의 부채꼴 분산용 부호 있는 인덱스 */
  targetOffsetIndex?: number;
  /** [0,1] 비율 — 테이블 가장자리의 어느 위치에 붙을지 (0=좌/상, 1=우/하) */
  sourceEdgeRatio?: number;
  targetEdgeRatio?: number;
  /** 코리도를 공유하는 엣지의 굴곡 중점을 어긋나게 하는 부호 있는 레인 인덱스(0 = 오프셋 없음). */
  corridorLane?: number;
  /** 'x' = 굴곡을 X축으로 스태거(수직 흐름). 수평 흐름은 bendX 로 처리한다. */
  corridorAxis?: "x" | "y";
  /** 한쪽 끝 앵커를 테이블 변을 따라 반대쪽 행 Y로 미끄러뜨려 완전 수평 한 구간(최단)으로 만든다. */
  straighten?: "source" | "target";
  /** 부분 슬라이드된 target 앵커의 절대 Y(반대쪽 행이 테이블 세로 범위 밖이라 변 끝으로 클램프될 때). */
  targetYAbs?: number;
  /** 수평 흐름 엣지의 수직 구간 절대 X — 두 테이블 사이 빈 간격(BAND) 단위로 배정돼 평행선이 겹치지 않는다. */
  bendX?: number;
  onEdgeClick: (edgeId: string, x: number, y: number) => void;
};

export type RelationEdgeType = Edge<RelationEdgeData, "relation">;

// 관계 한쪽 끝의 "0..1", "0..N", "1..1", "1..N" 압축 레이블.
const endLabel = (count: ErdEndCount, optional: boolean) => `${optional ? "0" : "1"}..${count === "MANY" ? "N" : "1"}`;

const EDGE_PAD = 20; // 둥근 모서리에 닿지 않도록 모서리에서 안쪽으로 들임
const SIBLING_STRIDE = 14; // 같은 컬럼 핸들을 공유하는 형제 엣지 간 간격(px)
const CORRIDOR_STRIDE = 28;
const VBIAS_THRESH = 60;

function RelationEdgeImpl(props: EdgeProps<RelationEdgeType>) {
  const { id, source, target, sourceX, sourceY, targetX, targetY, sourcePosition, targetPosition, selected, data: d } = props;
  const { getNode } = useReactFlow();
  const msg = useMessages().erdEditor;
  const display = useEditorDisplay();

  const fromCount = d?.fromCount ?? "MANY";
  const fromOptional = d?.fromOptional ?? true;
  const toCount = d?.toCount ?? "ONE";
  const toOptional = d?.toOptional ?? false;
  const identifying = d?.identifying ?? false;
  const label = d?.label;

  // 두 가지 부착 지점:
  //   - 컬럼 레벨 핸들(좌/우): 선이 실제 컬럼 행에 닿고, 같은 행을 공유하는 엣지들은 행을 중심으로 위아래로 분산.
  //   - 테이블 레벨 핸들(상/하, 수직 흐름): [0,1] 비율로 테이블 가장자리 전체에 가로로 분산(단독 = 중앙).
  const sRatio = d?.sourceEdgeRatio ?? 0.5;
  const tRatio = d?.targetEdgeRatio ?? 0.5;
  const sIdx = d?.sourceOffsetIndex ?? 0;
  const tIdx = d?.targetOffsetIndex ?? 0;
  const sIsHorizontalHandle = sourcePosition === "left" || sourcePosition === "right";
  const tIsHorizontalHandle = targetPosition === "left" || targetPosition === "right";

  const sNode = getNode(source);
  const tNode = getNode(target);
  const sw = sNode?.measured?.width ?? sNode?.width ?? 280;
  const tw = tNode?.measured?.width ?? tNode?.width ?? 280;

  const effSourceX = sIsHorizontalHandle
    ? sourceX
    : (sNode?.position.x ?? sourceX) + EDGE_PAD + sRatio * Math.max(sw - 2 * EDGE_PAD, 1);
  let effSourceY = sIsHorizontalHandle ? sourceY + sIdx * SIBLING_STRIDE : sourceY;
  const effTargetX = tIsHorizontalHandle
    ? targetX
    : (tNode?.position.x ?? targetX) + EDGE_PAD + tRatio * Math.max(tw - 2 * EDGE_PAD, 1);
  let effTargetY = tIsHorizontalHandle ? targetY + tIdx * SIBLING_STRIDE : targetY;

  // 앵커 슬라이딩(수평 흐름): 완전 슬라이드는 유지하는 쪽 Y 를 복사해 smoothstep 이 수평 한 구간으로 붕괴,
  // 클램프 슬라이드는 반대쪽 행이 범위 밖이라 변 끝(절대 Y)에서 멈춘다.
  if (d?.straighten === "target") effTargetY = effSourceY;
  else if (d?.straighten === "source") effSourceY = effTargetY;
  else if (d?.targetYAbs !== undefined && tIsHorizontalHandle) effTargetY = d.targetYAbs;

  // 굴곡 배치 — 수평 흐름은 bendX(BAND 단위 절대 X), 수직 흐름(corridorAxis 'x')은 방향 바이어스된 중점 기준
  // 레인 스태거: 강하게 오른쪽으로 가는 선은 소스 근처에서, 왼쪽은 타깃 근처에서 꺾어 상충하는 흐름을 가른다.
  const corridorLane = d?.corridorLane ?? 0;
  const corridorAxis = d?.corridorAxis;
  const dx = effTargetX - effSourceX;
  const dy = effTargetY - effSourceY;
  const biasFraction =
    corridorAxis === "x" && dx > VBIAS_THRESH ? 0.3 : corridorAxis === "x" && dx < -VBIAS_THRESH ? 0.7 : 0.5;

  const centerY =
    corridorAxis === "x" && (corridorLane !== 0 || biasFraction !== 0.5)
      ? effSourceY + biasFraction * dy + corridorLane * CORRIDOR_STRIDE
      : undefined;

  const [edgePath, labelX, labelY] = getSmoothStepPath({
    sourceX: effSourceX,
    sourceY: effSourceY,
    sourcePosition,
    targetX: effTargetX,
    targetY: effTargetY,
    targetPosition,
    borderRadius: 8,
    centerX: d?.bendX,
    centerY,
  });

  const startVariant = markerVariantFor(fromCount, fromOptional);
  const endVariant = markerVariantFor(toCount, toOptional);
  const bg = "var(--color-base)";

  const [hovered, setHovered] = useState(false);
  const highlighted = selected || hovered;
  const color = highlighted ? "var(--erd-edge-active)" : "var(--erd-edge)";
  const baseWidth = identifying ? 2.2 : 1.6;
  const strokeWidth = highlighted ? baseWidth + 1 : baseWidth;
  const markerNs = `m-${id}`;

  const handleClick = useCallback(
    (e: React.MouseEvent) => {
      e.stopPropagation();
      d?.onEdgeClick(id, e.clientX, e.clientY);
    },
    [d, id],
  );

  return (
    <>
      <defs>
        <CardinalityMarker idPrefix={markerNs} variant={startVariant} color={color} bg={bg} />
        {endVariant !== startVariant && <CardinalityMarker idPrefix={markerNs} variant={endVariant} color={color} bg={bg} />}
      </defs>
      <BaseEdge
        id={id}
        path={edgePath}
        style={{ stroke: color, strokeWidth, transition: "stroke 120ms, stroke-width 120ms" }}
        markerStart={`url(#${markerNs}-${startVariant})`}
        markerEnd={`url(#${markerNs}-${endVariant})`}
      />
      {/* 클릭 타깃 + 호버 감지를 위한 넓은 투명 패스 */}
      <path
        d={edgePath}
        stroke="transparent"
        strokeWidth={16}
        fill="none"
        onClick={handleClick}
        onMouseEnter={() => setHovered(true)}
        onMouseLeave={() => setHovered(false)}
        style={{ cursor: "pointer", pointerEvents: "stroke" }}
      />
      {label && (
        <EdgeLabelRenderer>
          <div
            className="erdEditor__edgeLabel"
            style={{
              position: "absolute",
              transform: `translate(-50%, -50%) translate(${labelX}px, ${labelY}px)`,
              pointerEvents: "all",
            }}
            onClick={handleClick}
          >
            {label}
          </div>
        </EdgeLabelRenderer>
      )}
      {hovered && display.showRelationInfo && (
        <EdgeLabelRenderer>
          <div
            className="erdEditor__edgeInfo"
            style={{
              position: "absolute",
              transform: `translate(-50%, calc(-100% - 8px)) translate(${labelX}px, ${labelY}px)`,
              pointerEvents: "none",
            }}
          >
            <div className="erdEditor__edgeInfoCard">
              <div className="erdEditor__edgeInfoCardinality">
                <span>{endLabel(fromCount, fromOptional)}</span>
                <span className="erdEditor__edgeInfoArrow">↔</span>
                <span>{endLabel(toCount, toOptional)}</span>
                {identifying && <span className="erdEditor__edgeInfoIdent">{msg.edge.identifying}</span>}
              </div>
              {(d?.fromTableName || d?.toTableName) && (
                <div className="erdEditor__edgeInfoRefs">
                  <span>
                    {d?.fromTableName ?? "?"}
                    {d?.fromColumnName ? `.${d.fromColumnName}` : ""}
                  </span>
                  <span className="erdEditor__edgeInfoArrow">→</span>
                  <span>
                    {d?.toTableName ?? "?"}
                    {d?.toColumnName ? `.${d.toColumnName}` : ""}
                  </span>
                </div>
              )}
            </div>
          </div>
        </EdgeLabelRenderer>
      )}
    </>
  );
}

export default memo(RelationEdgeImpl);
