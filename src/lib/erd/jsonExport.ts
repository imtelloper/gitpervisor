// JSON 내보내기(백업) — nexus FRONTEND/src/lib/erd/jsonExport.ts 이식.
// ErdJsonExport version 1 포맷을 그대로 둔다 — nexus·이 앱의 가져오기(importInfer)가 같은 포맷을 읽는다.

import type { ErdEndCount, ErdProjectFull } from "../erd-types";

export type ErdJsonExport = {
  version: 1;
  exportedAt: string;
  project: {
    name: string;
    description: string | null;
    tag: string | null;
    viewMode: string;
    canvasWidth: number;
    canvasHeight: number;
    displayDomain: boolean;
    displayType: boolean;
    displayNull: boolean;
    displayDefault: boolean;
    displayComment: boolean;
  };
  tables: Array<{
    name: string;
    comment: string | null;
    color: string | null;
    posX: number;
    posY: number;
    columns: Array<{
      name: string;
      type: string;
      domain: string | null;
      isPrimaryKey: boolean;
      isNullable: boolean;
      defaultValue: string | null;
      comment: string | null;
      sortOrder: number;
    }>;
  }>;
  relations: Array<{
    fromTable: string;
    fromColumn: string;
    toTable: string;
    toColumn: string;
    fromCount: ErdEndCount;
    fromOptional: boolean;
    toCount: ErdEndCount;
    toOptional: boolean;
    identifying: boolean;
    label: string | null;
  }>;
};

export const buildJsonExport = (project: ErdProjectFull): ErdJsonExport => {
  const colById = new Map<string, { tableName: string; columnName: string }>();
  for (const t of project.tables) {
    for (const c of t.columns) colById.set(c.id, { tableName: t.name, columnName: c.name });
  }

  const relations: ErdJsonExport["relations"] = [];
  for (const r of project.relations) {
    const fromCol = colById.get(r.fromColumnId);
    const toCol = colById.get(r.toColumnId);
    if (!fromCol || !toCol) continue;
    relations.push({
      fromTable: fromCol.tableName,
      fromColumn: fromCol.columnName,
      toTable: toCol.tableName,
      toColumn: toCol.columnName,
      fromCount: r.fromCount,
      fromOptional: r.fromOptional,
      toCount: r.toCount,
      toOptional: r.toOptional,
      identifying: r.identifying,
      label: r.label ?? null,
    });
  }

  return {
    version: 1,
    exportedAt: new Date().toISOString(),
    project: {
      name: project.name,
      description: project.description ?? null,
      tag: project.tag ?? null,
      viewMode: project.viewMode,
      canvasWidth: project.canvasWidth,
      canvasHeight: project.canvasHeight,
      displayDomain: project.displayDomain,
      displayType: project.displayType,
      displayNull: project.displayNull,
      displayDefault: project.displayDefault,
      displayComment: project.displayComment,
    },
    tables: project.tables.map((t) => ({
      name: t.name,
      comment: t.comment ?? null,
      color: t.color ?? null,
      posX: t.posX,
      posY: t.posY,
      columns: t.columns.map((c) => ({
        name: c.name,
        type: c.type,
        domain: c.domain ?? null,
        isPrimaryKey: c.isPrimaryKey,
        isNullable: c.isNullable,
        defaultValue: c.defaultValue ?? null,
        comment: c.comment ?? null,
        sortOrder: c.sortOrder,
      })),
    })),
    relations,
  };
};

export function generateJsonExport(project: ErdProjectFull): string {
  return JSON.stringify(buildJsonExport(project), null, 2);
}
