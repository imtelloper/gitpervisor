// ERD 가져오기 — nexus FRONTEND/src/lib/erd/importInfer.ts 이식(알고리즘 동일). nexus 는 erdway 를 옮긴 것이다:
//   - SQL DDL 파서: WEBAPP/src/server/import/ddl.ts (parseSqlServerDDL)
//   - 노이즈 필터 / 관계 추론: WEBAPP/src/server/import/infer.ts
//   - ErdImportRequest 조립: WEBAPP/src/server/import/buildProject.ts
//
// SQL Server DDL parser: parses the kind of script SSMS "Generate Scripts"
// produces: CREATE TABLE with inline column / PK definitions, ALTER TABLE ADD
// CONSTRAINT (PK / FK), and extended-property comments. It is intentionally
// tolerant — anything it doesn't understand (indexes, triggers, SET/USE,
// WITH (...) option blocks) is skipped.
//
// Descriptions are imported from EVERY common syntax:
//   - `sp_addextendedproperty` / `sp_updateextendedproperty` MS_Description
//   - trailing line comments on a column line:  `[ip] varchar(64),  -- NVR IP`
//   - MySQL-style COMMENT clauses:  `name varchar(50) COMMENT '이름'`,
//     `) ENGINE=InnoDB COMMENT='회원';`
//   - Postgres/Oracle:  `COMMENT ON TABLE|COLUMN x IS '...'`
//
// JSON 입력은 jsonExport.ts 의 ErdJsonExport(version 1) 포맷을 받는다.
// DB 스키마(erd_db_schema_read)는 ParsedTable 과 같은 모양이라 같은 조립 경로를 탄다(erdImportFromDbSchema).

import { currentMessages } from "../../i18n/ui-language";
import type {
  ErdDbColumn,
  ErdDbForeignKey,
  ErdDbSchema,
  ErdDbSource,
  ErdDbTable,
  ErdEndCount,
  ErdImportRelation,
  ErdImportRequest,
  ErdImportTable,
} from "../erd-types";
import { computeLayoutKeyed } from "./autoLayout";
import { estimateColumnsWidth } from "./tableWidth";

// ─── Parsed shapes ───────────────────────────────────────────

export type ParsedColumn = ErdDbColumn;
export type ParsedForeignKey = ErdDbForeignKey;
export type ParsedTable = ErdDbTable;

export type ParseResult = {
  tables: ParsedTable[];
  warnings: string[];
};

// ─── Low-level scanning helpers ──────────────────────────────

/**
 * Strip `--` line comments and block comments, while respecting single-quote
 * string literals and `[bracketed]` identifiers so we never cut inside them.
 */
const stripComments = (sql: string): string => {
  let out = "";
  let i = 0;
  const n = sql.length;
  while (i < n) {
    const c = sql[i];
    const next = sql[i + 1];
    if (c === "'") {
      // string literal — copy verbatim (handle '' escape)
      out += c;
      i++;
      while (i < n) {
        out += sql[i];
        if (sql[i] === "'") {
          if (sql[i + 1] === "'") {
            out += sql[i + 1];
            i += 2;
            continue;
          }
          i++;
          break;
        }
        i++;
      }
      continue;
    }
    if (c === "[") {
      out += c;
      i++;
      while (i < n) {
        out += sql[i];
        if (sql[i] === "]") {
          i++;
          break;
        }
        i++;
      }
      continue;
    }
    if (c === "-" && next === "-") {
      while (i < n && sql[i] !== "\n") i++;
      continue;
    }
    if (c === "/" && next === "*") {
      i += 2;
      while (i < n && !(sql[i] === "*" && sql[i + 1] === "/")) i++;
      i += 2;
      continue;
    }
    out += c;
    i++;
  }
  return out;
};

/** Index of a real `--` start on a single line (outside strings/brackets), or -1. */
const findLineCommentStart = (line: string): number => {
  let i = 0;
  const n = line.length;
  while (i < n) {
    const c = line[i];
    if (c === "'") {
      i++;
      while (i < n) {
        if (line[i] === "'") {
          if (line[i + 1] === "'") {
            i += 2;
            continue;
          }
          i++;
          break;
        }
        i++;
      }
      continue;
    }
    if (c === "[") {
      i++;
      while (i < n && line[i] !== "]") i++;
      i++;
      continue;
    }
    if (c === "-" && line[i + 1] === "-") return i;
    i++;
  }
  return -1;
};

const LETTER_OR_DIGIT_RE = /[\p{L}\p{N}]/u;

/**
 * Convert TRAILING line comments into inline `COMMENT '...'` clauses so they
 * survive stripComments and land on the column they annotate:
 *   `[ip] varchar(64) NULL,  -- NVR IP 주소`
 *     → `[ip] varchar(64) NULL COMMENT 'NVR IP 주소',`
 * Full-line comments (banners, separators) are dropped as before. Comments
 * with no letter/digit (e.g. `-----`) are treated as decoration, not a
 * description.
 */
const attachLineComments = (sql: string): string =>
  sql
    .split("\n")
    .map((rawLine) => {
      const line = rawLine.replace(/\r$/, "");
      const idx = findLineCommentStart(line);
      if (idx === -1) return line;
      const content = line.slice(0, idx).trimEnd();
      const comment = line.slice(idx + 2).trim();
      if (!content) return ""; // full-line comment
      if (!LETTER_OR_DIGIT_RE.test(comment)) return content; // `----` decoration
      if (content.endsWith("(")) return content; // can't attach mid-open-paren
      const esc = comment.replace(/'/g, "''");
      if (content.endsWith(",")) return `${content.slice(0, -1)} COMMENT '${esc}',`;
      return `${content} COMMENT '${esc}'`;
    })
    .join("\n");

/**
 * Given text where text[openIdx] === '(', return the index of the matching
 * ')'. Respects strings and bracketed identifiers. Returns -1 if unbalanced.
 */
const matchParen = (text: string, openIdx: number): number => {
  let depth = 0;
  let i = openIdx;
  const n = text.length;
  while (i < n) {
    const c = text[i];
    if (c === "'") {
      i++;
      while (i < n) {
        if (text[i] === "'") {
          if (text[i + 1] === "'") {
            i += 2;
            continue;
          }
          i++;
          break;
        }
        i++;
      }
      continue;
    }
    if (c === "[") {
      i++;
      while (i < n && text[i] !== "]") i++;
      i++;
      continue;
    }
    if (c === "(") depth++;
    else if (c === ")") {
      depth--;
      if (depth === 0) return i;
    }
    i++;
  }
  return -1;
};

/** Split text on a separator char that appears at paren-depth 0 (and outside strings/brackets). */
const splitTopLevel = (text: string, sep: string): string[] => {
  const parts: string[] = [];
  let depth = 0;
  let cur = "";
  let i = 0;
  const n = text.length;
  while (i < n) {
    const c = text[i];
    if (c === "'") {
      cur += c;
      i++;
      while (i < n) {
        cur += text[i];
        if (text[i] === "'") {
          if (text[i + 1] === "'") {
            cur += text[i + 1];
            i += 2;
            continue;
          }
          i++;
          break;
        }
        i++;
      }
      continue;
    }
    if (c === "[") {
      cur += c;
      i++;
      while (i < n) {
        cur += text[i];
        if (text[i] === "]") {
          i++;
          break;
        }
        i++;
      }
      continue;
    }
    if (c === "(") depth++;
    else if (c === ")") depth--;
    if (c === sep && depth === 0) {
      parts.push(cur);
      cur = "";
      i++;
      continue;
    }
    cur += c;
    i++;
  }
  if (cur.trim() !== "") parts.push(cur);
  return parts;
};

/** Remove brackets / double-quotes from a single identifier part. */
const unquoteIdent = (raw: string): string => {
  const t = raw.trim();
  if (t.startsWith("[") && t.endsWith("]")) return t.slice(1, -1);
  if (t.startsWith('"') && t.endsWith('"')) return t.slice(1, -1);
  return t;
};

/** Parse a possibly schema-qualified name like `[dbo].[Member]` → {schema, name}. */
const splitQualified = (raw: string): { schema: string | null; name: string } => {
  const parts = splitTopLevel(raw.trim(), ".").map((p) => unquoteIdent(p));
  if (parts.length >= 2) {
    return { schema: parts[parts.length - 2], name: parts[parts.length - 1] };
  }
  return { schema: null, name: parts[0] ?? "" };
};

/** Strip balanced outer parentheses repeatedly: `((1))` → `1`, `(getdate())` → `getdate()`. */
const stripOuterParens = (s: string): string => {
  let v = s.trim();
  while (v.startsWith("(") && matchParen(v, 0) === v.length - 1) {
    v = v.slice(1, -1).trim();
  }
  return v;
};

/** Read the column list inside the first `( ... )` of a fragment → array of column names. */
const readColumnList = (fragment: string): string[] => {
  const open = fragment.indexOf("(");
  if (open === -1) return [];
  const close = matchParen(fragment, open);
  if (close === -1) return [];
  const inner = fragment.slice(open + 1, close);
  return splitTopLevel(inner, ",")
    .map((c) => unquoteIdent(c.trim().replace(/\s+(ASC|DESC)\s*$/i, "")))
    .filter(Boolean);
};

// ─── Column / constraint parsing ─────────────────────────────

const CONSTRAINT_HEAD =
  /^\s*(?:CONSTRAINT\s+(?:\[[^\]]+\]|"[^"]+"|\w+)\s+)?(PRIMARY\s+KEY|FOREIGN\s+KEY|UNIQUE|CHECK)\b/i;

const parseColumnDef = (item: string): ParsedColumn | null => {
  let s = item.trim();
  if (!s) return null;

  // Column name (bracketed, quoted, or bare).
  let name = "";
  if (s.startsWith("[")) {
    const end = s.indexOf("]");
    if (end === -1) return null;
    name = s.slice(1, end);
    s = s.slice(end + 1).trim();
  } else if (s.startsWith('"')) {
    const end = s.indexOf('"', 1);
    if (end === -1) return null;
    name = s.slice(1, end);
    s = s.slice(end + 1).trim();
  } else {
    const m = /^(\w+)\s*/.exec(s);
    if (!m) return null;
    name = m[1];
    s = s.slice(m[0].length);
  }

  // Type: identifier (bracketed or bare) + optional (params).
  let typeName = "";
  s = s.trim();
  if (s.startsWith("[")) {
    const end = s.indexOf("]");
    typeName = s.slice(1, end);
    s = s.slice(end + 1).trim();
  } else {
    const m = /^([A-Za-z_]\w*)/.exec(s);
    if (!m) return null;
    typeName = m[1];
    s = s.slice(m[0].length).trim();
  }
  // Multi-word types: handle a couple of common ones.
  const extraType = /^(VARYING|PRECISION)\b/i.exec(s);
  if (extraType) {
    typeName += " " + extraType[1];
    s = s.slice(extraType[0].length).trim();
  }
  let typeParams = "";
  if (s.startsWith("(")) {
    const close = matchParen(s, 0);
    if (close !== -1) {
      typeParams = s.slice(0, close + 1).replace(/\s+/g, " ");
      s = s.slice(close + 1).trim();
    }
  }
  const type =
    typeName.toLowerCase() + (typeParams ? typeParams.replace(/\(\s*/, "(").replace(/\s*\)/, ")") : "");

  // COMMENT clause (MySQL syntax, also produced by attachLineComments from
  // trailing `--` comments). Extract AND remove it before the keyword checks
  // below so a description like 'must be NOT NULL' can't fake a clause.
  let comment: string | null = null;
  const cm = /\bCOMMENT\s*=?\s*N?'((?:[^']|'')*)'/i.exec(s);
  if (cm) {
    comment = cm[1].replace(/''/g, "'").trim() || null;
    s = `${s.slice(0, cm.index)} ${s.slice(cm.index + cm[0].length)}`.trim();
  }

  // Remaining clauses.
  const rest = " " + s + " ";
  let isNullable = true;
  if (/\bNOT\s+NULL\b/i.test(rest)) isNullable = false;
  else if (/\bNULL\b/i.test(rest)) isNullable = true;

  const isPrimaryKey = /\bPRIMARY\s+KEY\b/i.test(rest);

  let defaultValue: string | null = null;
  const defMatch = /\bDEFAULT\b/i.exec(s);
  if (defMatch) {
    const after = s.slice(defMatch.index + defMatch[0].length).trim();
    if (after.startsWith("(")) {
      const close = matchParen(after, 0);
      if (close !== -1) {
        defaultValue = stripOuterParens(after.slice(0, close + 1));
      }
    } else if (after.startsWith("'")) {
      const m = /^'((?:[^']|'')*)'/.exec(after);
      if (m) defaultValue = "'" + m[1] + "'";
    } else {
      const m = /^([^\s,]+)/.exec(after);
      if (m) defaultValue = m[1];
    }
  }

  return { name, type, isNullable, isPrimaryKey, defaultValue, comment };
};

const parseCreateTableBody = (table: ParsedTable, body: string): void => {
  const items = splitTopLevel(body, ",");
  for (const raw of items) {
    const item = raw.trim();
    if (!item) continue;
    const cons = CONSTRAINT_HEAD.exec(item);
    if (cons) {
      const kind = cons[1].toUpperCase().replace(/\s+/g, " ");
      if (kind === "PRIMARY KEY") {
        table.primaryKey = readColumnList(item);
      } else if (kind === "FOREIGN KEY") {
        const ref = /\bREFERENCES\b/i.exec(item);
        if (ref) {
          const cols = readColumnList(item.slice(0, ref.index));
          const afterRef = item.slice(ref.index + ref[0].length).trim();
          const nameMatch = /^([[\]\w."]+)/.exec(afterRef);
          const refTable = nameMatch ? splitQualified(nameMatch[1]).name : "";
          const refCols = readColumnList(afterRef);
          if (refTable) table.foreignKeys.push({ columns: cols, refTable, refColumns: refCols });
        }
      }
      // UNIQUE / CHECK: ignored
      continue;
    }
    const col = parseColumnDef(item);
    if (col) {
      table.columns.push(col);
      if (col.isPrimaryKey && !table.primaryKey.includes(col.name)) {
        table.primaryKey.push(col.name);
      }
    }
  }
};

// ─── Top-level statement extraction ──────────────────────────

export const parseSqlDdl = (sql: string): ParseResult => {
  const text = stripComments(attachLineComments(sql));
  const warnings: string[] = [];
  const tables: ParsedTable[] = [];
  const byName = new Map<string, ParsedTable>(); // lowercased name → table

  // 1) CREATE TABLE
  const createRe = /CREATE\s+TABLE\s+([[\]\w."]+(?:\s*\.\s*[[\]\w."]+)*)\s*\(/gi;
  let m: RegExpExecArray | null;
  while ((m = createRe.exec(text)) !== null) {
    const openIdx = m.index + m[0].length - 1; // position of '('
    const close = matchParen(text, openIdx);
    if (close === -1) {
      warnings.push(`Unbalanced parentheses in CREATE TABLE near offset ${m.index}.`);
      continue;
    }
    const { schema, name } = splitQualified(m[1]);
    if (!name) continue;
    const table: ParsedTable = {
      schema,
      name,
      columns: [],
      primaryKey: [],
      foreignKeys: [],
      comment: null,
    };
    parseCreateTableBody(table, text.slice(openIdx + 1, close));
    // Table options after the closing paren (up to the statement boundary) may
    // carry a MySQL-style table comment: `) ENGINE=InnoDB COMMENT='members';`
    const optTail = text.slice(close + 1);
    const optStop = /(?:\bGO\b|\bCREATE\s+TABLE\b|\bALTER\s+TABLE\b|\bEXEC\b|;)/i.exec(optTail);
    const options = optStop ? optTail.slice(0, optStop.index) : optTail;
    const tcm = /\bCOMMENT\s*=?\s*N?'((?:[^']|'')*)'/i.exec(options);
    if (tcm) table.comment = tcm[1].replace(/''/g, "'").trim() || null;
    tables.push(table);
    byName.set(name.toLowerCase(), table);
    createRe.lastIndex = close + 1;
  }

  // 2) ALTER TABLE ... ADD CONSTRAINT ... (PRIMARY KEY | FOREIGN KEY)
  const alterRe =
    /ALTER\s+TABLE\s+([[\]\w."]+(?:\s*\.\s*[[\]\w."]+)*)\s+(?:WITH\s+(?:NO)?CHECK\s+)?ADD\s+(?:CONSTRAINT\s+(?:\[[^\]]+\]|"[^"]+"|\w+)\s+)?(PRIMARY\s+KEY|FOREIGN\s+KEY)\b/gi;
  while ((m = alterRe.exec(text)) !== null) {
    const tname = splitQualified(m[1]).name.toLowerCase();
    const table = byName.get(tname);
    const kind = m[2].toUpperCase().replace(/\s+/g, " ");
    // The clause runs from here to the next statement boundary (next GO / ALTER / CREATE / ; / EXEC).
    const tail = text.slice(m.index + m[0].length);
    const stop = /(?:\bGO\b|\bALTER\s+TABLE\b|\bCREATE\s+TABLE\b|\bEXEC\b|;)/i.exec(tail);
    const clause = stop ? tail.slice(0, stop.index) : tail;
    if (!table) {
      warnings.push(`ALTER TABLE references unknown table "${splitQualified(m[1]).name}".`);
      continue;
    }
    if (kind === "PRIMARY KEY") {
      const cols = readColumnList(clause);
      if (cols.length) table.primaryKey = cols;
    } else {
      const ref = /\bREFERENCES\b/i.exec(clause);
      if (ref) {
        const cols = readColumnList(clause.slice(0, ref.index));
        const afterRef = clause.slice(ref.index + ref[0].length).trim();
        const nameMatch = /^([[\]\w."]+)/.exec(afterRef);
        const refTable = nameMatch ? splitQualified(nameMatch[1]).name : "";
        const refCols = readColumnList(afterRef);
        if (refTable) table.foreignKeys.push({ columns: cols, refTable, refColumns: refCols });
      }
    }
  }

  // 3) COMMENT ON TABLE / COLUMN (Postgres / Oracle style).
  const conRe =
    /COMMENT\s+ON\s+(TABLE|COLUMN)\s+([[\]\w."]+(?:\s*\.\s*[[\]\w."]+)*)\s+IS\s+N?'((?:[^']|'')*)'/gi;
  while ((m = conRe.exec(text)) !== null) {
    const kind = m[1].toUpperCase();
    const parts = splitTopLevel(m[2].trim(), ".").map((p) => unquoteIdent(p));
    const value = m[3].replace(/''/g, "'").trim();
    if (!value) continue;
    if (kind === "TABLE") {
      const table = byName.get((parts[parts.length - 1] ?? "").toLowerCase());
      if (table) table.comment = value;
    } else {
      const colName = parts[parts.length - 1] ?? "";
      const tblName = parts[parts.length - 2] ?? "";
      const table = byName.get(tblName.toLowerCase());
      const col = table?.columns.find((c) => c.name.toLowerCase() === colName.toLowerCase());
      if (col) col.comment = value;
    }
  }

  // 4) Extended-property comments (MS_Description).
  const epRe = /sp_(?:add|update)extendedproperty\b([\s\S]*?)(?:\bGO\b|;|$)/gi;
  while ((m = epRe.exec(text)) !== null) {
    const args = m[1];
    const getArg = (key: string): string | null => {
      const re = new RegExp(`@${key}\\s*=\\s*N?'((?:[^']|'')*)'`, "i");
      const mm = re.exec(args);
      return mm ? mm[1].replace(/''/g, "'") : null;
    };
    if ((getArg("name") ?? "").toLowerCase() !== "ms_description") continue;
    const value = getArg("value");
    const level1 = getArg("level1name"); // table
    const level2 = getArg("level2name"); // column (optional)
    if (!value || !level1) continue;
    const table = byName.get(level1.toLowerCase());
    if (!table) continue;
    if (level2) {
      const col = table.columns.find((c) => c.name.toLowerCase() === level2.toLowerCase());
      if (col) col.comment = value;
    } else {
      table.comment = value;
    }
  }

  // Mark PK flags on columns from the resolved primary-key lists.
  for (const t of tables) {
    const pkset = new Set(t.primaryKey.map((c) => c.toLowerCase()));
    for (const c of t.columns) c.isPrimaryKey = pkset.has(c.name.toLowerCase());
  }

  if (tables.length === 0) {
    warnings.push("No CREATE TABLE statements were found in the input.");
  }

  return { tables, warnings };
};

// ─── Noise filtering / relation inference (원본 infer.ts) ────

export type ImportOptions = {
  /** Drop operational/archive tables (logs, temp, deleted, dev). Default true. */
  excludeNoise: boolean;
  /** Infer relations from naming conventions when FKs are missing. Default true. */
  inferRelations: boolean;
  /** Explicit table names to drop (case-insensitive), in addition to noise patterns. */
  excludeTables?: string[];
  /** If non-empty, keep ONLY these tables (case-insensitive); overrides noise filtering. */
  includeOnly?: string[];
};

export const DEFAULT_IMPORT_OPTIONS: ImportOptions = {
  excludeNoise: true,
  inferRelations: true,
};

// Monthly logs (Foo_Log_202401), temp / soft-delete / dev scratch tables.
export const DEFAULT_NOISE_PATTERNS: RegExp[] = [
  /_Log_\d{6}$/i,
  /_Log_(Empty|KMControl)$/i,
  /_Temp(_DEL)?$/i,
  /_DEL$/i,
  /_Dev$/i,
];

export type FilterResult = { kept: ParsedTable[]; excluded: string[] };

export const isNoiseTable = (name: string): boolean => DEFAULT_NOISE_PATTERNS.some((re) => re.test(name));

export const filterNoiseTables = (tables: ParsedTable[], opts: ImportOptions): FilterResult => {
  const kept: ParsedTable[] = [];
  const excluded: string[] = [];

  const includeOnly = (opts.includeOnly ?? []).map((s) => s.toLowerCase());
  const excludeSet = new Set((opts.excludeTables ?? []).map((s) => s.toLowerCase()));

  for (const t of tables) {
    const lname = t.name.toLowerCase();
    let drop = false;
    if (includeOnly.length > 0) {
      drop = !includeOnly.includes(lname);
    } else {
      if (excludeSet.has(lname)) drop = true;
      else if (opts.excludeNoise && isNoiseTable(t.name)) drop = true;
    }
    if (drop) excluded.push(t.name);
    else kept.push(t);
  }
  return { kept, excluded };
};

// ─── Relation building ───────────────────────────────────────

export type ImportRelation = {
  fromTable: string;
  fromColumn: string;
  toTable: string;
  toColumn: string;
  source: "fk" | "inferred";
};

const FK_SUFFIX = /^(.*?)(no|id|code|key|seq|idx)$/i;
const ID_LIKE = new Set(["id", "no", "seq", "idx"]);

/** lowercase, drop non-alphanumerics, naive de-pluralize. */
const norm = (s: string): string => {
  const base = s.toLowerCase().replace(/[^a-z0-9]/g, "");
  return base.endsWith("s") && base.length > 3 ? base.slice(0, -1) : base;
};

/** The column an inferred relation should point at on the target table. */
const targetColumn = (t: ParsedTable): string | null => {
  if (t.primaryKey.length === 1) return t.primaryKey[0];
  const idLike = t.columns.find((c) => ID_LIKE.has(c.name.toLowerCase()));
  return idLike ? idLike.name : null;
};

export const buildRelations = (tables: ParsedTable[], opts: ImportOptions): ImportRelation[] => {
  const byName = new Map<string, ParsedTable>();
  tables.forEach((t) => byName.set(t.name.toLowerCase(), t));

  const relations: ImportRelation[] = [];
  const seen = new Set<string>(); // `${fromTable}.${fromColumn}->${toTable}.${toColumn}`
  const add = (r: ImportRelation) => {
    const key = `${r.fromTable.toLowerCase()}.${r.fromColumn.toLowerCase()}->${r.toTable.toLowerCase()}.${r.toColumn.toLowerCase()}`;
    if (seen.has(key)) return;
    seen.add(key);
    relations.push(r);
  };

  // 1) Real foreign keys (zip column ↔ refColumn pairs).
  for (const t of tables) {
    for (const fk of t.foreignKeys) {
      const target = byName.get(fk.refTable.toLowerCase());
      if (!target) continue;
      const pairs = Math.min(fk.columns.length, fk.refColumns.length);
      for (let i = 0; i < pairs; i++) {
        const fromCol = t.columns.find((c) => c.name.toLowerCase() === fk.columns[i].toLowerCase());
        const toCol = target.columns.find((c) => c.name.toLowerCase() === fk.refColumns[i].toLowerCase());
        if (!fromCol || !toCol) continue;
        add({
          fromTable: t.name,
          fromColumn: fromCol.name,
          toTable: target.name,
          toColumn: toCol.name,
          source: "fk",
        });
      }
    }
  }

  // 2) Inferred relations from naming conventions (unique candidate only).
  if (opts.inferRelations) {
    // normalized table name → table names (to detect ambiguity)
    const normIndex = new Map<string, ParsedTable[]>();
    for (const t of tables) {
      const k = norm(t.name);
      const arr = normIndex.get(k) ?? [];
      arr.push(t);
      normIndex.set(k, arr);
    }

    for (const t of tables) {
      const pkset = new Set(t.primaryKey.map((c) => c.toLowerCase()));
      for (const col of t.columns) {
        if (pkset.has(col.name.toLowerCase())) continue; // a table's own PK isn't an FK to itself
        const m = FK_SUFFIX.exec(col.name);
        const base = m ? m[1] : "";
        if (!base) continue; // skip bare `id` / `no` with no prefix
        const key = norm(base);
        if (key.length < 3) continue;
        const candidates = (normIndex.get(key) ?? []).filter((c) => c.name.toLowerCase() !== t.name.toLowerCase());
        if (candidates.length !== 1) continue; // require a unique target
        const target = candidates[0];
        const toCol = targetColumn(target);
        if (!toCol) continue;
        add({
          fromTable: t.name,
          fromColumn: col.name,
          toTable: target.name,
          toColumn: toCol,
          source: "inferred",
        });
      }
    }
  }

  return relations;
};

// ─── ErdImportRequest 조립 (원본 buildProject.ts) ──

// 가져오기 직후 편집기가 type / NULL / comment 를 바로 보여 주는 전제의 폭 추정 플래그
// (원본 buildProject 의 importDisplay 와 동일).
const IMPORT_DISPLAY = {
  displayType: true,
  displayDomain: false,
  displayNull: true,
  displayDefault: false,
  displayComment: true,
};

const buildImportRequest = (
  projectName: string,
  tables: ParsedTable[],
  relations: ImportRelation[],
): ErdImportRequest => {
  // Relationship-aware, height-aware auto-layout (the source DDL has no
  // coordinates). Keeps related tables grouped and avoids overlapping tall
  // tables. Shared with the editor's auto-layout button via autoLayout.ts.
  const layout = computeLayoutKeyed(
    tables.map((t) => ({
      key: t.name,
      columnCount: t.columns.length,
      width: estimateColumnsWidth(t.columns, IMPORT_DISPLAY, true),
    })),
    relations.map((r) => ({ fromKey: r.fromTable, toKey: r.toTable })),
  );

  // computeLayoutKeyed draws in the positive quadrant (origin top-left). The
  // editor canvas is centered on the origin (translateExtent spans ±canvas/2),
  // so shift the whole drawing to be origin-centered. Otherwise the bottom half
  // of the import lands past +canvasH/2 and can't be reached by panning.
  const offsetX = layout.width / 2;
  const offsetY = layout.height / 2;

  const tableIdByName = new Map<string, string>();
  const colIdByKey = new Map<string, string>(); // `${tableLower}.${colLower}` → column id

  const importTables: ErdImportTable[] = tables.map((t) => {
    const pos = layout.positions.get(t.name) ?? { x: 100, y: 100 };
    // PK columns always render first — stable sort keeps the DDL's relative
    // order within each group (PKs, then the rest).
    const orderedColumns = [...t.columns].sort((a, b) => Number(b.isPrimaryKey) - Number(a.isPrimaryKey));
    const tableId = crypto.randomUUID();
    tableIdByName.set(t.name.toLowerCase(), tableId);
    return {
      id: tableId,
      name: t.name,
      comment: t.comment,
      posX: pos.x - offsetX,
      posY: pos.y - offsetY,
      columns: orderedColumns.map((c, idx) => {
        const colId = crypto.randomUUID();
        colIdByKey.set(`${t.name.toLowerCase()}.${c.name.toLowerCase()}`, colId);
        return {
          id: colId,
          name: c.name,
          type: c.type,
          isPrimaryKey: c.isPrimaryKey,
          isNullable: c.isNullable,
          defaultValue: c.defaultValue,
          comment: c.comment,
          sortOrder: idx,
        };
      }),
    };
  });

  // Relations — dedupe on the (fromColumn, toColumn) pair first (원본과 동일).
  const relData: ErdImportRelation[] = [];
  const pairSeen = new Set<string>();
  for (const r of relations) {
    const fromTableId = tableIdByName.get(r.fromTable.toLowerCase());
    const toTableId = tableIdByName.get(r.toTable.toLowerCase());
    const fromColumnId = colIdByKey.get(`${r.fromTable.toLowerCase()}.${r.fromColumn.toLowerCase()}`);
    const toColumnId = colIdByKey.get(`${r.toTable.toLowerCase()}.${r.toColumn.toLowerCase()}`);
    if (!fromTableId || !toTableId || !fromColumnId || !toColumnId) continue;
    const pair = `${fromColumnId}:${toColumnId}`;
    if (pairSeen.has(pair)) continue;
    pairSeen.add(pair);
    relData.push({
      id: crypto.randomUUID(),
      fromTableId,
      fromColumnId,
      toTableId,
      toColumnId,
      fromCount: "MANY",
      fromOptional: true,
      toCount: "ONE",
      toOptional: false,
      identifying: false,
      label: r.source === "inferred" ? "inferred" : null,
    });
  }

  return {
    project: { name: projectName || currentMessages().erd.import.defaultProjectName },
    tables: importTables,
    relations: relData,
    memos: [],
  };
};

// ─── JSON 입력 (jsonExport.ts ErdJsonExport 포맷) ────────────

type JsonColumn = {
  name?: unknown;
  type?: unknown;
  domain?: unknown;
  isPrimaryKey?: unknown;
  isNullable?: unknown;
  defaultValue?: unknown;
  comment?: unknown;
  sortOrder?: unknown;
  order?: unknown; // erdway 레거시 포맷 호환
};

type JsonTable = {
  name?: unknown;
  comment?: unknown;
  color?: unknown;
  posX?: unknown;
  posY?: unknown;
  columns?: JsonColumn[];
};

type JsonRelation = {
  fromTable?: unknown;
  fromColumn?: unknown;
  toTable?: unknown;
  toColumn?: unknown;
  fromCount?: unknown;
  fromOptional?: unknown;
  toCount?: unknown;
  toOptional?: unknown;
  identifying?: unknown;
  label?: unknown;
};

type JsonImport = {
  project?: { name?: unknown; description?: unknown; tag?: unknown };
  tables?: JsonTable[];
  relations?: JsonRelation[];
};

const str = (v: unknown): string | null => (typeof v === "string" ? v : null);
const num = (v: unknown): number | null => (typeof v === "number" && Number.isFinite(v) ? v : null);
const bool = (v: unknown, fallback: boolean): boolean => (typeof v === "boolean" ? v : fallback);
const endCount = (v: unknown, fallback: ErdEndCount): ErdEndCount => (v === "ONE" || v === "MANY" ? v : fallback);

const inferFromJson = (input: string): ErdImportRequest => {
  const t = currentMessages().erd.import;
  let parsed: unknown;
  try {
    parsed = JSON.parse(input);
  } catch {
    throw new Error(t.jsonParse);
  }
  if (parsed === null || typeof parsed !== "object" || Array.isArray(parsed)) {
    throw new Error(t.jsonNotObject);
  }
  const data = parsed as JsonImport;
  const jsonTables = Array.isArray(data.tables) ? data.tables : [];
  if (jsonTables.length === 0) {
    throw new Error(t.jsonNoTables);
  }

  // 위치가 없는 테이블이 하나라도 있으면 전체 레이아웃을 계산해 보충한다.
  const needLayout = jsonTables.some((jt) => num(jt.posX) === null || num(jt.posY) === null);
  const jsonRelations = Array.isArray(data.relations) ? data.relations : [];
  let layoutPositions: Map<string, { x: number; y: number }> | null = null;
  let layoutOffsetX = 0;
  let layoutOffsetY = 0;
  if (needLayout) {
    const layout = computeLayoutKeyed(
      jsonTables.map((jt, i) => ({
        key: str(jt.name) ?? `table_${i + 1}`,
        columnCount: Array.isArray(jt.columns) ? jt.columns.length : 0,
      })),
      jsonRelations
        .map((r) => ({ fromKey: str(r.fromTable) ?? "", toKey: str(r.toTable) ?? "" }))
        .filter((r) => r.fromKey && r.toKey),
    );
    layoutPositions = layout.positions;
    layoutOffsetX = layout.width / 2;
    layoutOffsetY = layout.height / 2;
  }

  const tableIdByName = new Map<string, string>();
  const colIdByKey = new Map<string, string>();

  const importTables: ErdImportTable[] = jsonTables.map((jt, i) => {
    const name = str(jt.name) ?? `table_${i + 1}`;
    const tableId = crypto.randomUUID();
    tableIdByName.set(name.toLowerCase(), tableId);
    const fallbackPos = layoutPositions?.get(name) ?? { x: 100, y: 100 };
    const columns = (Array.isArray(jt.columns) ? jt.columns : []).map((c, idx) => {
      const colName = str(c.name) ?? `column_${idx + 1}`;
      const colId = crypto.randomUUID();
      colIdByKey.set(`${name.toLowerCase()}.${colName.toLowerCase()}`, colId);
      return {
        id: colId,
        name: colName,
        type: str(c.type) ?? "varchar(255)",
        domain: str(c.domain),
        isPrimaryKey: bool(c.isPrimaryKey, false),
        isNullable: bool(c.isNullable, true),
        defaultValue: str(c.defaultValue),
        comment: str(c.comment),
        sortOrder: num(c.sortOrder) ?? num(c.order) ?? idx,
      };
    });
    return {
      id: tableId,
      name,
      comment: str(jt.comment),
      color: str(jt.color),
      posX: num(jt.posX) ?? fallbackPos.x - layoutOffsetX,
      posY: num(jt.posY) ?? fallbackPos.y - layoutOffsetY,
      columns,
    };
  });

  const relData: ErdImportRelation[] = [];
  const pairSeen = new Set<string>();
  for (const r of jsonRelations) {
    const fromTable = str(r.fromTable) ?? "";
    const toTable = str(r.toTable) ?? "";
    const fromColumn = str(r.fromColumn) ?? "";
    const toColumn = str(r.toColumn) ?? "";
    const fromTableId = tableIdByName.get(fromTable.toLowerCase());
    const toTableId = tableIdByName.get(toTable.toLowerCase());
    const fromColumnId = colIdByKey.get(`${fromTable.toLowerCase()}.${fromColumn.toLowerCase()}`);
    const toColumnId = colIdByKey.get(`${toTable.toLowerCase()}.${toColumn.toLowerCase()}`);
    if (!fromTableId || !toTableId || !fromColumnId || !toColumnId) continue;
    const pair = `${fromColumnId}:${toColumnId}`;
    if (pairSeen.has(pair)) continue;
    pairSeen.add(pair);
    relData.push({
      id: crypto.randomUUID(),
      fromTableId,
      fromColumnId,
      toTableId,
      toColumnId,
      fromCount: endCount(r.fromCount, "MANY"),
      fromOptional: bool(r.fromOptional, true),
      toCount: endCount(r.toCount, "ONE"),
      toOptional: bool(r.toOptional, false),
      identifying: bool(r.identifying, false),
      label: str(r.label),
    });
  }

  return {
    project: {
      name: str(data.project?.name) || t.defaultProjectName,
      description: str(data.project?.description),
      tag: str(data.project?.tag),
    },
    tables: importTables,
    relations: relData,
    memos: [],
  };
};

// ─── Public ──────────────────────────────────────────────────

/**
 * SQL DDL 또는 JSON(ErdJsonExport) 문자열을 파싱해 ErdImportRequest 를 만든다.
 * 모든 엔티티에 crypto.randomUUID() 로 임시 id 를 발급하고(백엔드가 새로 발급해 다시 매핑한다), 테이블 위치는
 * 관계 인식 자동 배치(computeLayoutKeyed)로 정한다(원점 중심). 파싱 실패 시 현재 언어 문구로 Error 를 던진다.
 */
export function inferSchema(input: string): ErdImportRequest {
  const t = currentMessages().erd.import;
  const trimmed = input.trim();
  if (!trimmed) {
    throw new Error(t.empty);
  }

  // JSON 입력 (jsonExport.ts 가 만드는 ErdJsonExport 포맷)
  if (trimmed.startsWith("{")) {
    return inferFromJson(trimmed);
  }

  // SQL DDL 입력
  const { tables } = parseSqlDdl(trimmed);
  if (tables.length === 0) {
    throw new Error(t.noCreateTable);
  }

  // 노이즈 테이블(월별 로그, temp, soft-delete 등) 제외 — 전부 걸러지면 원본 유지.
  const { kept } = filterNoiseTables(tables, DEFAULT_IMPORT_OPTIONS);
  const effective = kept.length > 0 ? kept : tables;

  const relations = buildRelations(effective, DEFAULT_IMPORT_OPTIONS);
  return buildImportRequest(t.defaultProjectName, effective, relations);
}

/**
 * DB 탐색기 → ERD(DOCS/erd-design.md §6.2). DB 는 실제 FK 가 있으므로 이름 추론·노이즈 필터는 끈다
 * (nexus erd_import_from_db.py 도 FK 만 쓴다). 설명(description)은 연결 이름을 아는 호출부(stores/erd.ts)가 채운다.
 */
export function erdImportFromDbSchema(
  schema: ErdDbSchema,
  projectName: string,
  source: ErdDbSource,
): ErdImportRequest {
  const relations = buildRelations(schema.tables, { excludeNoise: false, inferRelations: false });
  const req = buildImportRequest(projectName, schema.tables, relations);
  req.project.source = source;
  return req;
}
