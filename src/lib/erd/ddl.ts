// DDL 내보내기 — nexus FRONTEND/src/lib/erd/ddl.ts 이식(원본은 erdway export/ddl.ts).
// 방언 키: 'mysql' | 'postgres' | 'oracle' | 'mssql'. 생성되는 SQL·주석은 식별자·키워드라 번역하지 않는다.

import type { ErdColumn, ErdProjectFull, ErdRelation, ErdTable } from "../erd-types";

export type SqlDialect = "mysql" | "postgres" | "oracle" | "mssql";

// ─── 방언별 식별자 인용 ──
const quote = (id: string, dialect: SqlDialect): string => {
  // 따옴표류를 걷어낸다 — 정상 식별자는 이를 담지 않는다.
  const safe = id.replace(/[`"[\]]/g, "");
  switch (dialect) {
    case "mysql":
      return `\`${safe}\``;
    case "postgres":
    case "oracle":
      return `"${safe}"`;
    case "mssql":
      return `[${safe}]`;
  }
};

const quoteLit = (s: string): string => `'${s.replace(/'/g, "''")}'`;

// ─── 타입 매핑 ──
// column.type 은 자유 입력이다. 머리("varchar(100)" → "varchar")를 정규화해 방언 이름으로 바꾸고 괄호 인자는 유지한다.
const TYPE_TABLE: Record<string, Partial<Record<SqlDialect, string>>> = {
  varchar: { mysql: "VARCHAR", postgres: "VARCHAR", oracle: "VARCHAR2", mssql: "NVARCHAR" },
  char: { mysql: "CHAR", postgres: "CHAR", oracle: "CHAR", mssql: "NCHAR" },
  text: { mysql: "TEXT", postgres: "TEXT", oracle: "CLOB", mssql: "NVARCHAR(MAX)" },
  string: { mysql: "VARCHAR(255)", postgres: "TEXT", oracle: "VARCHAR2(255)", mssql: "NVARCHAR(255)" },
  int: { mysql: "INT", postgres: "INTEGER", oracle: "NUMBER(10)", mssql: "INT" },
  integer: { mysql: "INT", postgres: "INTEGER", oracle: "NUMBER(10)", mssql: "INT" },
  smallint: { mysql: "SMALLINT", postgres: "SMALLINT", oracle: "NUMBER(5)", mssql: "SMALLINT" },
  bigint: { mysql: "BIGINT", postgres: "BIGINT", oracle: "NUMBER(19)", mssql: "BIGINT" },
  tinyint: { mysql: "TINYINT", postgres: "SMALLINT", oracle: "NUMBER(3)", mssql: "TINYINT" },
  numeric: { mysql: "DECIMAL", postgres: "NUMERIC", oracle: "NUMBER", mssql: "NUMERIC" },
  decimal: { mysql: "DECIMAL", postgres: "NUMERIC", oracle: "NUMBER", mssql: "DECIMAL" },
  float: { mysql: "FLOAT", postgres: "REAL", oracle: "BINARY_FLOAT", mssql: "REAL" },
  double: { mysql: "DOUBLE", postgres: "DOUBLE PRECISION", oracle: "BINARY_DOUBLE", mssql: "FLOAT" },
  boolean: { mysql: "TINYINT(1)", postgres: "BOOLEAN", oracle: "NUMBER(1)", mssql: "BIT" },
  bool: { mysql: "TINYINT(1)", postgres: "BOOLEAN", oracle: "NUMBER(1)", mssql: "BIT" },
  date: { mysql: "DATE", postgres: "DATE", oracle: "DATE", mssql: "DATE" },
  time: { mysql: "TIME", postgres: "TIME", oracle: "DATE", mssql: "TIME" },
  datetime: { mysql: "DATETIME", postgres: "TIMESTAMP", oracle: "TIMESTAMP", mssql: "DATETIME2" },
  timestamp: { mysql: "TIMESTAMP", postgres: "TIMESTAMP", oracle: "TIMESTAMP", mssql: "DATETIME2" },
  uuid: { mysql: "CHAR(36)", postgres: "UUID", oracle: "CHAR(36)", mssql: "UNIQUEIDENTIFIER" },
  json: { mysql: "JSON", postgres: "JSONB", oracle: "CLOB", mssql: "NVARCHAR(MAX)" },
  jsonb: { mysql: "JSON", postgres: "JSONB", oracle: "CLOB", mssql: "NVARCHAR(MAX)" },
  blob: { mysql: "BLOB", postgres: "BYTEA", oracle: "BLOB", mssql: "VARBINARY(MAX)" },
};

const PARAMETRIC = new Set(["varchar", "char", "nvarchar", "nchar", "numeric", "decimal", "float", "datetime", "timestamp"]);

const mapType = (rawType: string, dialect: SqlDialect): string => {
  const raw = rawType.trim();
  const head = raw.toLowerCase().replace(/\s*\(.*\)$/, "");
  const params = raw.match(/\(([^)]*)\)/)?.[0] ?? "";

  const cell = TYPE_TABLE[head]?.[dialect];
  if (!cell) return raw.toUpperCase();

  if (params && PARAMETRIC.has(head)) {
    // 템플릿에 이미 괄호가 있으면 인자를 덧붙이지 않는다.
    return cell.includes("(") ? cell : `${cell}${params}`;
  }
  return cell;
};

// ─── 기본값 ──
// 키워드(CURRENT_TIMESTAMP, NULL, NOW(), nextval(...))는 그대로, 숫자는 그대로, 나머지는 문자열 리터럴로.
const KEYWORD_RE =
  /^(CURRENT_TIMESTAMP|CURRENT_DATE|CURRENT_TIME|NULL|TRUE|FALSE|NOW\(\)|GETDATE\(\)|SYSDATE|UUID\(\)|gen_random_uuid\(\)|nextval\([^)]*\))$/i;
const NUMERIC_RE = /^-?\d+(\.\d+)?$/;

const renderDefault = (value: string): string => {
  const v = value.trim();
  if (!v) return "";
  if (KEYWORD_RE.test(v)) return v.toUpperCase();
  if (NUMERIC_RE.test(v)) return v;
  return quoteLit(v);
};

const isOneToOne = (r: ErdRelation) => r.fromCount === "ONE" && r.toCount === "ONE";
const isManyToMany = (r: ErdRelation) => r.fromCount === "MANY" && r.toCount === "MANY";

// 제약 이름 — 안전한 식별자로 ~60자 안에서 자른다.
const constraintName = (prefix: string, parts: string[], dialect: SqlDialect): string => {
  const safe = parts
    .map((p) => p.replace(/[^a-zA-Z0-9_]/g, "_"))
    .join("_")
    .slice(0, 56);
  return quote(`${prefix}_${safe}`, dialect);
};

const renderColumnLine = (col: ErdColumn, dialect: SqlDialect): string => {
  const parts: string[] = [quote(col.name, dialect), mapType(col.type, dialect)];
  if (!col.isNullable) parts.push("NOT NULL");
  if (col.defaultValue) {
    const def = renderDefault(col.defaultValue);
    if (def) parts.push(`DEFAULT ${def}`);
  }
  if (dialect === "mysql" && col.comment) parts.push(`COMMENT ${quoteLit(col.comment)}`);
  return parts.join(" ");
};

const renderCreateTable = (table: ErdTable, dialect: SqlDialect): string => {
  const lines = table.columns.map((col) => `  ${renderColumnLine(col, dialect)}`);
  const pks = table.columns.filter((c) => c.isPrimaryKey);
  if (pks.length > 0) lines.push(`  PRIMARY KEY (${pks.map((c) => quote(c.name, dialect)).join(", ")})`);

  let stmt = `CREATE TABLE ${quote(table.name, dialect)} (\n${lines.join(",\n")}\n)`;
  if (dialect === "mysql") {
    if (table.comment) stmt += ` COMMENT=${quoteLit(table.comment)}`;
    stmt += " ENGINE=InnoDB";
  }
  return `${stmt};`;
};

// MySQL 은 인라인, SQL Server 는 sp_addextendedproperty 가 장황해 생략 — 나머지만 별도 문장.
const renderComments = (table: ErdTable, dialect: SqlDialect): string[] => {
  if (dialect === "mysql" || dialect === "mssql") return [];
  const out: string[] = [];
  if (table.comment) out.push(`COMMENT ON TABLE ${quote(table.name, dialect)} IS ${quoteLit(table.comment)};`);
  for (const c of table.columns) {
    if (!c.comment) continue;
    out.push(`COMMENT ON COLUMN ${quote(table.name, dialect)}.${quote(c.name, dialect)} IS ${quoteLit(c.comment)};`);
  }
  return out;
};

const renderForeignKeys = (relations: ErdRelation[], tablesById: Map<string, ErdTable>, dialect: SqlDialect): string[] => {
  const out: string[] = [];
  for (const r of relations) {
    if (isManyToMany(r)) {
      // 정션 테이블은 만들지 않는다 — 주석 한 줄로 알린다.
      out.push(
        `-- MANY_TO_MANY between ${quote(tablesById.get(r.fromTableId)?.name ?? "?", dialect)} and ${quote(
          tablesById.get(r.toTableId)?.name ?? "?",
          dialect,
        )} requires a junction table.`,
      );
      continue;
    }
    const fromTable = tablesById.get(r.fromTableId);
    const toTable = tablesById.get(r.toTableId);
    if (!fromTable || !toTable) continue;
    const fromCol = fromTable.columns.find((c) => c.id === r.fromColumnId);
    const toCol = toTable.columns.find((c) => c.id === r.toColumnId);
    if (!fromCol || !toCol) continue;

    const fkName = constraintName("fk", [fromTable.name, fromCol.name], dialect);
    out.push(
      `ALTER TABLE ${quote(fromTable.name, dialect)} ADD CONSTRAINT ${fkName} FOREIGN KEY (${quote(
        fromCol.name,
        dialect,
      )}) REFERENCES ${quote(toTable.name, dialect)} (${quote(toCol.name, dialect)});`,
    );

    if (isOneToOne(r)) {
      const uqName = constraintName("uq", [fromTable.name, fromCol.name], dialect);
      out.push(
        `ALTER TABLE ${quote(fromTable.name, dialect)} ADD CONSTRAINT ${uqName} UNIQUE (${quote(fromCol.name, dialect)});`,
      );
    }
  }
  return out;
};

export function generateDdl(project: ErdProjectFull, dialect: SqlDialect): string {
  const tablesById = new Map(project.tables.map((t) => [t.id, t]));

  const head = `-- Gitpervisor ERD DDL export\n-- Project: ${project.name}\n-- Dialect: ${dialect}\n-- Generated: ${new Date().toISOString()}\n`;

  const tableStmts = project.tables.map((t) => renderCreateTable(t, dialect));
  const commentStmts = project.tables.flatMap((t) => renderComments(t, dialect));
  const fkStmts = renderForeignKeys(project.relations, tablesById, dialect);

  const body = [tableStmts.join("\n\n"), commentStmts.join("\n"), fkStmts.join("\n")].filter(Boolean).join("\n\n");

  return `${head}\n${body}\n`;
}
