//! ERD 용 DB 스키마 읽기 — 테이블·컬럼·PK·FK·주석을 엔진별로 **한 번에** 읽는다(DOCS/erd-design.md §6.1).
//! nexus `BACKEND/scripts/erd_import_from_db.py`(MSSQL dbo 전용 CLI)를 4엔진·모든 스키마로 넓힌 것이다.
//!
//! 테이블마다 `db_table_meta` 를 부르면 큰 DB 에서 왕복이 N배라, 엔진마다 카탈로그 조회 몇 개로 끝낸다(sqlite 만 PRAGMA 가
//! 테이블 단위라 예외 — 로컬 파일이라 싸다). 읽기 전용 카탈로그 조회만 쓴다. 행 → 스키마 조립은 DB 없이 테스트하는 순수 함수다.

use std::collections::HashMap;
use std::sync::Arc;

use serde::Serialize;
use sqlx::Row as _;
use tauri::State;

use super::{client_of, err, format_sql_type, gstr, run_rows, DbClient, DbEngine, DbState, MssqlClient};
use crate::error::IpcError;
use crate::i18n::text_erd;

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ErdDbColumn {
    pub name: String,
    #[serde(rename = "type")]
    pub col_type: String,
    pub is_nullable: bool,
    pub is_primary_key: bool,
    pub default_value: Option<String>,
    pub comment: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ErdDbForeignKey {
    pub columns: Vec<String>,
    pub ref_table: String,
    pub ref_columns: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ErdDbTable {
    pub schema: Option<String>,
    pub name: String,
    pub columns: Vec<ErdDbColumn>,
    pub primary_key: Vec<String>,
    pub foreign_keys: Vec<ErdDbForeignKey>,
    pub comment: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ErdDbSchema {
    pub tables: Vec<ErdDbTable>,
}

// ── 조립 입력(엔진별 조회 결과를 이미 문자열로 뽑은 것) ──

#[derive(Debug, Clone, Default)]
pub(crate) struct ColRow {
    pub schema: Option<String>,
    pub table: String,
    pub column: String,
    pub col_type: String,
    pub nullable: bool,
    pub default: Option<String>,
    pub comment: Option<String>,
}

/// PK 컬럼 — 키 순서대로 온다.
#[derive(Debug, Clone, Default)]
pub(crate) struct PkRow {
    pub schema: Option<String>,
    pub table: String,
    pub column: String,
}

/// FK 컬럼 한 짝 — 제약별로 컬럼 순서대로 온다.
#[derive(Debug, Clone, Default)]
pub(crate) struct FkRow {
    pub schema: Option<String>,
    pub table: String,
    pub constraint: String,
    pub column: String,
    pub ref_schema: Option<String>,
    pub ref_table: String,
    pub ref_column: String,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct TableCommentRow {
    pub schema: Option<String>,
    pub table: String,
    pub comment: String,
}

/// 기본 스키마면 테이블 이름만, 아니면 `schema.table` — FK 의 refTable 도 같은 규칙이라 이름으로 맞춰진다.
fn display_name(schema: Option<&str>, table: &str, default_schema: Option<&str>) -> String {
    match (schema, default_schema) {
        (None, _) => table.to_string(),
        (Some(s), Some(d)) if s.eq_ignore_ascii_case(d) => table.to_string(),
        (Some(s), _) => format!("{s}.{table}"),
    }
}

fn non_empty(s: Option<String>) -> Option<String> {
    s.filter(|v| !v.is_empty())
}

pub(crate) fn assemble_schema(
    default_schema: Option<&str>,
    cols: Vec<ColRow>,
    pks: Vec<PkRow>,
    fks: Vec<FkRow>,
    table_comments: Vec<TableCommentRow>,
) -> ErdDbSchema {
    let key = |schema: &Option<String>, table: &str| (schema.clone(), table.to_string());
    let mut tables: Vec<ErdDbTable> = Vec::new();
    let mut index: HashMap<(Option<String>, String), usize> = HashMap::new();

    for c in cols {
        let k = key(&c.schema, &c.table);
        let i = *index.entry(k).or_insert_with(|| {
            tables.push(ErdDbTable {
                name: display_name(c.schema.as_deref(), &c.table, default_schema),
                schema: c.schema.clone(),
                columns: Vec::new(),
                primary_key: Vec::new(),
                foreign_keys: Vec::new(),
                comment: None,
            });
            tables.len() - 1
        });
        tables[i].columns.push(ErdDbColumn {
            name: c.column,
            col_type: c.col_type,
            is_nullable: c.nullable,
            is_primary_key: false,
            default_value: c.default,
            comment: non_empty(c.comment),
        });
    }
    for pk in pks {
        let Some(&i) = index.get(&key(&pk.schema, &pk.table)) else { continue };
        let t = &mut tables[i];
        if let Some(c) = t.columns.iter_mut().find(|c| c.name == pk.column) {
            c.is_primary_key = true;
        }
        t.primary_key.push(pk.column);
    }
    // 같은 테이블·같은 제약 이름 = 다중 컬럼 FK 하나. 순서는 들어온 순서(제약 컬럼 순번)를 지킨다.
    let mut fk_index: HashMap<(usize, String), usize> = HashMap::new();
    for fk in fks {
        let Some(&i) = index.get(&key(&fk.schema, &fk.table)) else { continue };
        let t = &mut tables[i];
        let j = *fk_index.entry((i, fk.constraint.clone())).or_insert_with(|| {
            t.foreign_keys.push(ErdDbForeignKey {
                columns: Vec::new(),
                ref_table: display_name(fk.ref_schema.as_deref(), &fk.ref_table, default_schema),
                ref_columns: Vec::new(),
            });
            t.foreign_keys.len() - 1
        });
        t.foreign_keys[j].columns.push(fk.column);
        t.foreign_keys[j].ref_columns.push(fk.ref_column);
    }
    for tc in table_comments {
        if let Some(&i) = index.get(&key(&tc.schema, &tc.table)) {
            tables[i].comment = non_empty(Some(tc.comment));
        }
    }
    ErdDbSchema { tables }
}

/// SQL Server 기본값 표기 `((0))`·`(N'abc')`·`('x')` 에서 바깥 괄호와 따옴표를 벗긴다(nexus `default.strip("()'\" ")` 의 의도).
/// 안쪽 괄호(`getdate()`)는 함수 호출이라 남긴다 — nexus 처럼 문자 집합으로 깎으면 `getdate` 가 된다.
pub(crate) fn strip_mssql_default(raw: &str) -> String {
    let mut s = raw.trim();
    while s.len() >= 2 && s.starts_with('(') && s.ends_with(')') && outer_parens_match(s) {
        s = s[1..s.len() - 1].trim();
    }
    let unquoted = s.strip_prefix("N'").or_else(|| s.strip_prefix('\'')).and_then(|v| v.strip_suffix('\''));
    match unquoted {
        Some(v) => v.replace("''", "'"),
        None => s.to_string(),
    }
}

/// 첫 `(` 의 짝이 마지막 `)` 인가 — `(a)+(b)` 같은 식을 벗기지 않으려고.
fn outer_parens_match(s: &str) -> bool {
    let mut depth = 0i32;
    for (i, ch) in s.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return i == s.len() - 1;
                }
            }
            _ => {}
        }
    }
    false
}

#[tauri::command(async)]
pub async fn erd_db_schema_read(
    state: State<'_, DbState>,
    connection_id: String,
    database: String,
) -> Result<ErdDbSchema, IpcError> {
    match client_of(&state, &connection_id)? {
        DbClient::Mssql(c) => mssql_schema(&c, &database).await,
        DbClient::Sql(pool, DbEngine::Postgres) => pg_schema(&pool, &database).await,
        DbClient::Sql(pool, DbEngine::Mysql) => mysql_schema(&pool, &database).await,
        DbClient::Sql(pool, DbEngine::Sqlite) => sqlite_schema(&pool, &database).await,
        DbClient::Sql(..) | DbClient::Mongo(_) | DbClient::Redis(_) => Err(err(text_erd::schema_sql_only())),
    }
}

fn opt_str(r: &tiberius::Row, i: usize) -> Option<String> {
    r.try_get::<&str, _>(i).ok().flatten().map(str::to_string)
}

async fn mssql_schema(arc: &Arc<tokio::sync::Mutex<MssqlClient>>, database: &str) -> Result<ErdDbSchema, IpcError> {
    let columns_sql = "SELECT c.TABLE_SCHEMA, c.TABLE_NAME, c.COLUMN_NAME, c.DATA_TYPE, \
         CAST(c.CHARACTER_MAXIMUM_LENGTH AS int), CAST(c.NUMERIC_PRECISION AS int), CAST(c.NUMERIC_SCALE AS int), \
         c.IS_NULLABLE, c.COLUMN_DEFAULT \
         FROM INFORMATION_SCHEMA.COLUMNS c \
         JOIN INFORMATION_SCHEMA.TABLES t ON t.TABLE_SCHEMA = c.TABLE_SCHEMA AND t.TABLE_NAME = c.TABLE_NAME \
         WHERE t.TABLE_TYPE = 'BASE TABLE' \
         ORDER BY c.TABLE_SCHEMA, c.TABLE_NAME, c.ORDINAL_POSITION";
    let pk_sql = "SELECT ku.TABLE_SCHEMA, ku.TABLE_NAME, ku.COLUMN_NAME \
         FROM INFORMATION_SCHEMA.TABLE_CONSTRAINTS tc \
         JOIN INFORMATION_SCHEMA.KEY_COLUMN_USAGE ku \
           ON tc.CONSTRAINT_NAME = ku.CONSTRAINT_NAME AND tc.TABLE_SCHEMA = ku.TABLE_SCHEMA AND tc.TABLE_NAME = ku.TABLE_NAME \
         WHERE tc.CONSTRAINT_TYPE = 'PRIMARY KEY' \
         ORDER BY ku.TABLE_SCHEMA, ku.TABLE_NAME, ku.ORDINAL_POSITION";
    let fk_sql = "SELECT SCHEMA_NAME(pt.schema_id), pt.name, fk.name, cpar.name, \
           SCHEMA_NAME(rt.schema_id), rt.name, cref.name \
         FROM sys.foreign_keys fk \
         JOIN sys.foreign_key_columns fkc ON fkc.constraint_object_id = fk.object_id \
         JOIN sys.tables pt ON pt.object_id = fkc.parent_object_id \
         JOIN sys.tables rt ON rt.object_id = fkc.referenced_object_id \
         JOIN sys.columns cpar ON cpar.object_id = fkc.parent_object_id AND cpar.column_id = fkc.parent_column_id \
         JOIN sys.columns cref ON cref.object_id = fkc.referenced_object_id AND cref.column_id = fkc.referenced_column_id \
         ORDER BY SCHEMA_NAME(pt.schema_id), pt.name, fk.name, fkc.constraint_column_id";
    // minor_id 0 = 테이블 자체 주석(그때 컬럼 조인은 NULL).
    let comment_sql = "SELECT SCHEMA_NAME(t.schema_id), t.name, c.name, CAST(ep.value AS NVARCHAR(4000)) \
         FROM sys.extended_properties ep \
         JOIN sys.tables t ON t.object_id = ep.major_id \
         LEFT JOIN sys.columns c ON c.object_id = ep.major_id AND c.column_id = ep.minor_id \
         WHERE ep.class = 1 AND ep.name = 'MS_Description'";

    let mut client = arc.lock().await;
    // mssql_table_meta 와 같은 방식 — 대상 DB 로 전환해야 sys.* 가 그 DB 를 본다.
    client
        .simple_query(format!("USE [{}]", database.replace(']', "]]")))
        .await
        .map_err(|e| err(crate::i18n::text_db::db_switch_database_failed(e)))?
        .into_results()
        .await
        .map_err(|e| err(crate::i18n::text_db::db_switch_database_failed(e)))?;
    let col_rows = run_rows(&mut client, columns_sql).await?;
    let pk_rows = run_rows(&mut client, pk_sql).await?;
    let fk_rows = run_rows(&mut client, fk_sql).await?;
    let comment_rows = run_rows(&mut client, comment_sql).await?;
    drop(client);

    let mut column_comments: HashMap<(String, String, String), String> = HashMap::new();
    let mut table_comments = Vec::new();
    for r in &comment_rows {
        let (schema, table, comment) = (gstr(r, 0), gstr(r, 1), gstr(r, 3));
        match opt_str(r, 2) {
            Some(col) => {
                column_comments.insert((schema, table, col), comment);
            }
            None => table_comments.push(TableCommentRow { schema: Some(schema), table, comment }),
        }
    }
    let cols = col_rows
        .iter()
        .map(|r| {
            let (schema, table, column) = (gstr(r, 0), gstr(r, 1), gstr(r, 2));
            let comment = column_comments.remove(&(schema.clone(), table.clone(), column.clone()));
            ColRow {
                col_type: format_sql_type(
                    &gstr(r, 3),
                    r.try_get::<i32, _>(4).ok().flatten(),
                    r.try_get::<i32, _>(5).ok().flatten(),
                    r.try_get::<i32, _>(6).ok().flatten(),
                ),
                nullable: gstr(r, 7) == "YES",
                default: opt_str(r, 8).map(|d| strip_mssql_default(&d)),
                schema: Some(schema),
                table,
                column,
                comment,
            }
        })
        .collect();
    let pks = pk_rows
        .iter()
        .map(|r| PkRow { schema: Some(gstr(r, 0)), table: gstr(r, 1), column: gstr(r, 2) })
        .collect();
    let fks = fk_rows
        .iter()
        .map(|r| FkRow {
            schema: Some(gstr(r, 0)),
            table: gstr(r, 1),
            constraint: gstr(r, 2),
            column: gstr(r, 3),
            ref_schema: Some(gstr(r, 4)),
            ref_table: gstr(r, 5),
            ref_column: gstr(r, 6),
        })
        .collect();
    Ok(assemble_schema(Some("dbo"), cols, pks, fks, table_comments))
}

/// sqlx Any 행의 i번째 문자열 — NULL 은 None. 디코드 실패는 오류로 올린다(빈 값으로 숨기면 잘못된 ERD 가 조용히 만들어진다).
fn any_opt(r: &sqlx::any::AnyRow, i: usize, database: &str) -> Result<Option<String>, IpcError> {
    r.try_get::<Option<String>, _>(i).map_err(|e| err(text_erd::schema_query_failed(database, e)))
}

fn any_str(r: &sqlx::any::AnyRow, i: usize, database: &str) -> Result<String, IpcError> {
    Ok(any_opt(r, i, database)?.unwrap_or_default())
}

async fn fetch_any(
    pool: &sqlx::AnyPool,
    sql: &str,
    bind: Option<&str>,
    database: &str,
) -> Result<Vec<sqlx::any::AnyRow>, IpcError> {
    let mut q = sqlx::query(sql);
    if let Some(b) = bind {
        q = q.bind(b.to_string());
    }
    q.fetch_all(pool).await.map_err(|e| err(text_erd::schema_query_failed(database, e)))
}

/// PostgreSQL 은 연결(풀)이 한 DB 에 묶여 있다 — `sql_tables` 처럼 그 DB 의 카탈로그를 읽는다.
async fn pg_schema(pool: &sqlx::AnyPool, database: &str) -> Result<ErdDbSchema, IpcError> {
    // information_schema 도메인·name 타입은 Any 가 TEXT 만 디코드하므로 ::text 캐스트(db.rs 의 pg 조회와 같은 이유).
    let col_rows = fetch_any(
        pool,
        "SELECT n.nspname::text, c.relname::text, a.attname::text, format_type(a.atttypid, a.atttypmod)::text, \
                CASE WHEN a.attnotnull THEN 'NO' ELSE 'YES' END, pg_get_expr(d.adbin, d.adrelid)::text, \
                col_description(c.oid, a.attnum)::text, obj_description(c.oid, 'pg_class')::text \
         FROM pg_class c \
         JOIN pg_namespace n ON n.oid = c.relnamespace \
         JOIN pg_attribute a ON a.attrelid = c.oid AND a.attnum > 0 AND NOT a.attisdropped \
         LEFT JOIN pg_attrdef d ON d.adrelid = c.oid AND d.adnum = a.attnum \
         WHERE c.relkind IN ('r', 'p') AND n.nspname NOT IN ('pg_catalog', 'information_schema') \
           AND n.nspname NOT LIKE 'pg_toast%' \
         ORDER BY n.nspname, c.relname, a.attnum",
        None,
        database,
    )
    .await?;
    let key_rows = fetch_any(
        pool,
        "SELECT n.nspname::text, c.relname::text, con.contype::text, con.conname::text, a.attname::text, \
                rn.nspname::text, rc.relname::text, ra.attname::text \
         FROM pg_constraint con \
         JOIN pg_class c ON c.oid = con.conrelid \
         JOIN pg_namespace n ON n.oid = c.relnamespace \
         CROSS JOIN LATERAL unnest(con.conkey) WITH ORDINALITY AS k(attnum, ord) \
         JOIN pg_attribute a ON a.attrelid = con.conrelid AND a.attnum = k.attnum \
         LEFT JOIN pg_class rc ON rc.oid = con.confrelid \
         LEFT JOIN pg_namespace rn ON rn.oid = rc.relnamespace \
         LEFT JOIN pg_attribute ra ON ra.attrelid = con.confrelid AND ra.attnum = con.confkey[k.ord] \
         WHERE con.contype IN ('p', 'f') AND n.nspname NOT IN ('pg_catalog', 'information_schema') \
         ORDER BY n.nspname, c.relname, con.conname, k.ord",
        None,
        database,
    )
    .await?;

    let mut cols = Vec::with_capacity(col_rows.len());
    let mut comments: Vec<TableCommentRow> = Vec::new();
    for r in &col_rows {
        let (schema, table) = (any_str(r, 0, database)?, any_str(r, 1, database)?);
        if let Some(tc) = any_opt(r, 7, database)? {
            if !comments.iter().any(|c| c.schema.as_deref() == Some(schema.as_str()) && c.table == table) {
                comments.push(TableCommentRow { schema: Some(schema.clone()), table: table.clone(), comment: tc });
            }
        }
        cols.push(ColRow {
            column: any_str(r, 2, database)?,
            col_type: any_str(r, 3, database)?,
            nullable: any_str(r, 4, database)? == "YES",
            default: any_opt(r, 5, database)?,
            comment: any_opt(r, 6, database)?,
            schema: Some(schema),
            table,
        });
    }
    let (mut pks, mut fks) = (Vec::new(), Vec::new());
    for r in &key_rows {
        let (schema, table, column) = (any_str(r, 0, database)?, any_str(r, 1, database)?, any_str(r, 4, database)?);
        if any_str(r, 2, database)? == "p" {
            pks.push(PkRow { schema: Some(schema), table, column });
        } else {
            fks.push(FkRow {
                schema: Some(schema),
                table,
                constraint: any_str(r, 3, database)?,
                column,
                ref_schema: any_opt(r, 5, database)?,
                ref_table: any_str(r, 6, database)?,
                ref_column: any_str(r, 7, database)?,
            });
        }
    }
    Ok(assemble_schema(Some("public"), cols, pks, fks, comments))
}

/// MySQL 은 database 가 곧 스키마다 — 풀이 붙은 DB 와 달라도 information_schema 로 그 DB 를 읽는다.
async fn mysql_schema(pool: &sqlx::AnyPool, database: &str) -> Result<ErdDbSchema, IpcError> {
    // MySQL 8 의 information_schema 컬럼은 대문자 이름·여러 문자열 타입이라 CHAR 로 맞춰 Any 디코드를 고정한다.
    let col_rows = fetch_any(
        pool,
        "SELECT CAST(c.TABLE_NAME AS CHAR), CAST(c.COLUMN_NAME AS CHAR), CAST(c.COLUMN_TYPE AS CHAR), \
                CAST(c.IS_NULLABLE AS CHAR), CAST(c.COLUMN_DEFAULT AS CHAR), CAST(c.COLUMN_COMMENT AS CHAR), \
                CAST(t.TABLE_COMMENT AS CHAR) \
         FROM information_schema.COLUMNS c \
         JOIN information_schema.TABLES t ON t.TABLE_SCHEMA = c.TABLE_SCHEMA AND t.TABLE_NAME = c.TABLE_NAME \
         WHERE c.TABLE_SCHEMA = ? AND t.TABLE_TYPE = 'BASE TABLE' \
         ORDER BY c.TABLE_NAME, c.ORDINAL_POSITION",
        Some(database),
        database,
    )
    .await?;
    let pk_rows = fetch_any(
        pool,
        "SELECT CAST(TABLE_NAME AS CHAR), CAST(COLUMN_NAME AS CHAR) FROM information_schema.KEY_COLUMN_USAGE \
         WHERE TABLE_SCHEMA = ? AND CONSTRAINT_NAME = 'PRIMARY' ORDER BY TABLE_NAME, ORDINAL_POSITION",
        Some(database),
        database,
    )
    .await?;
    let fk_rows = fetch_any(
        pool,
        "SELECT CAST(TABLE_NAME AS CHAR), CAST(CONSTRAINT_NAME AS CHAR), CAST(COLUMN_NAME AS CHAR), \
                CAST(REFERENCED_TABLE_SCHEMA AS CHAR), CAST(REFERENCED_TABLE_NAME AS CHAR), CAST(REFERENCED_COLUMN_NAME AS CHAR) \
         FROM information_schema.KEY_COLUMN_USAGE \
         WHERE TABLE_SCHEMA = ? AND REFERENCED_TABLE_NAME IS NOT NULL \
         ORDER BY TABLE_NAME, CONSTRAINT_NAME, ORDINAL_POSITION",
        Some(database),
        database,
    )
    .await?;

    let schema = Some(database.to_string());
    let mut cols = Vec::with_capacity(col_rows.len());
    let mut comments: Vec<TableCommentRow> = Vec::new();
    for r in &col_rows {
        let table = any_str(r, 0, database)?;
        if let Some(tc) = any_opt(r, 6, database)?.filter(|c| !c.is_empty()) {
            if !comments.iter().any(|c| c.table == table) {
                comments.push(TableCommentRow { schema: schema.clone(), table: table.clone(), comment: tc });
            }
        }
        cols.push(ColRow {
            schema: schema.clone(),
            column: any_str(r, 1, database)?,
            col_type: any_str(r, 2, database)?,
            nullable: any_str(r, 3, database)? == "YES",
            default: any_opt(r, 4, database)?,
            comment: any_opt(r, 5, database)?,
            table,
        });
    }
    let mut pks = Vec::with_capacity(pk_rows.len());
    for r in &pk_rows {
        pks.push(PkRow { schema: schema.clone(), table: any_str(r, 0, database)?, column: any_str(r, 1, database)? });
    }
    let mut fks = Vec::with_capacity(fk_rows.len());
    for r in &fk_rows {
        fks.push(FkRow {
            schema: schema.clone(),
            table: any_str(r, 0, database)?,
            constraint: any_str(r, 1, database)?,
            column: any_str(r, 2, database)?,
            ref_schema: any_opt(r, 3, database)?,
            ref_table: any_str(r, 4, database)?,
            ref_column: any_str(r, 5, database)?,
        });
    }
    Ok(assemble_schema(Some(database), cols, pks, fks, comments))
}

async fn sqlite_schema(pool: &sqlx::AnyPool, database: &str) -> Result<ErdDbSchema, IpcError> {
    let failed = |e: sqlx::Error| err(text_erd::schema_query_failed(database, e));
    let names = fetch_any(
        pool,
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name",
        None,
        database,
    )
    .await?;
    let (mut cols, mut pks, mut fks) = (Vec::new(), Vec::new(), Vec::new());
    for n in &names {
        let table = any_str(n, 0, database)?;
        let quoted = format!("\"{}\"", table.replace('"', "\"\""));
        let info = fetch_any(pool, &format!("PRAGMA table_info({quoted})"), None, database).await?;
        let mut pk_pos: Vec<(i64, String)> = Vec::new();
        for r in &info {
            let column: String = r.try_get("name").map_err(failed)?;
            let pos: i64 = r.try_get("pk").map_err(failed)?;
            if pos > 0 {
                pk_pos.push((pos, column.clone()));
            }
            cols.push(ColRow {
                schema: None,
                table: table.clone(),
                col_type: r.try_get::<Option<String>, _>("type").map_err(failed)?.unwrap_or_default(),
                nullable: r.try_get::<i64, _>("notnull").map_err(failed)? == 0,
                default: r.try_get::<Option<String>, _>("dflt_value").map_err(failed)?,
                comment: None,
                column,
            });
        }
        pk_pos.sort_by_key(|(p, _)| *p);
        pks.extend(pk_pos.into_iter().map(|(_, column)| PkRow { schema: None, table: table.clone(), column }));

        let fk_rows = fetch_any(pool, &format!("PRAGMA foreign_key_list({quoted})"), None, database).await?;
        let mut pairs: Vec<(i64, i64, FkRow)> = Vec::new();
        for r in &fk_rows {
            let id: i64 = r.try_get("id").map_err(failed)?;
            let from: String = r.try_get("from").map_err(failed)?;
            let ref_table: String = r.try_get("table").map_err(failed)?;
            // `to` 가 NULL 이면 참조 테이블의 PK 를 뜻한다 — 이름을 모르는 채로 두면 관계가 매칭되지 않아 빈 칸으로 둔다.
            let to = r.try_get::<Option<String>, _>("to").map_err(failed)?.unwrap_or_default();
            pairs.push((
                id,
                r.try_get("seq").map_err(failed)?,
                FkRow {
                    schema: None,
                    table: table.clone(),
                    constraint: format!("fk_{id}"),
                    column: from,
                    ref_schema: None,
                    ref_table,
                    ref_column: to,
                },
            ));
        }
        pairs.sort_by_key(|(id, seq, _)| (*id, *seq));
        fks.extend(pairs.into_iter().map(|(_, _, f)| f));
    }
    Ok(assemble_schema(None, cols, pks, fks, Vec::new()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(schema: Option<&str>, table: &str, column: &str) -> ColRow {
        ColRow {
            schema: schema.map(str::to_string),
            table: table.into(),
            column: column.into(),
            col_type: "int".into(),
            nullable: true,
            ..ColRow::default()
        }
    }

    fn fk(schema: &str, table: &str, constraint: &str, column: &str, ref_schema: &str, ref_table: &str, ref_column: &str) -> FkRow {
        FkRow {
            schema: Some(schema.into()),
            table: table.into(),
            constraint: constraint.into(),
            column: column.into(),
            ref_schema: Some(ref_schema.into()),
            ref_table: ref_table.into(),
            ref_column: ref_column.into(),
        }
    }

    #[test]
    fn erd_schema_assembles_names_pk_and_multi_column_fk() {
        let cols = vec![
            c(Some("dbo"), "orders", "id"),
            c(Some("dbo"), "orders", "line"),
            c(Some("dbo"), "orders", "cust_id"),
            c(Some("sales"), "items", "order_id"),
            c(Some("sales"), "items", "order_line"),
            c(Some("DBO"), "customers", "id"),
        ];
        let pks = vec![
            PkRow { schema: Some("dbo".into()), table: "orders".into(), column: "line".into() },
            PkRow { schema: Some("dbo".into()), table: "orders".into(), column: "id".into() },
        ];
        let fks = vec![
            fk("sales", "items", "fk_items_orders", "order_id", "dbo", "orders", "id"),
            fk("sales", "items", "fk_items_orders", "order_line", "dbo", "orders", "line"),
            fk("dbo", "orders", "fk_cust", "cust_id", "DBO", "customers", "id"),
            fk("dbo", "ghost", "fk_x", "a", "dbo", "orders", "id"), // 컬럼 조회에 없는 테이블 — 무시
        ];
        let comments = vec![TableCommentRow { schema: Some("dbo".into()), table: "orders".into(), comment: "주문".into() }];
        let s = assemble_schema(Some("dbo"), cols, pks, fks, comments);

        let names: Vec<&str> = s.tables.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, vec!["orders", "sales.items", "customers"]);
        let orders = &s.tables[0];
        assert_eq!(orders.primary_key, vec!["line", "id"], "PK 는 키 순서");
        assert_eq!(orders.columns.iter().map(|c| c.is_primary_key).collect::<Vec<_>>(), vec![true, true, false]);
        assert_eq!(orders.comment.as_deref(), Some("주문"));
        assert_eq!(orders.foreign_keys[0].ref_table, "customers", "대소문자만 다른 기본 스키마도 이름만");

        let items = &s.tables[1];
        assert_eq!(items.schema.as_deref(), Some("sales"));
        assert_eq!(items.foreign_keys.len(), 1, "같은 제약은 하나로 묶는다");
        assert_eq!(items.foreign_keys[0].columns, vec!["order_id", "order_line"]);
        assert_eq!(items.foreign_keys[0].ref_columns, vec!["id", "line"]);
        assert_eq!(items.foreign_keys[0].ref_table, "orders");
    }

    #[test]
    fn erd_schema_sqlite_has_no_schema_prefix() {
        let s = assemble_schema(None, vec![c(None, "a", "id")], Vec::new(), Vec::new(), Vec::new());
        assert_eq!((s.tables[0].name.as_str(), s.tables[0].schema.as_deref()), ("a", None));
        let json = serde_json::to_value(&s.tables[0].columns[0]).unwrap();
        assert_eq!(json["type"], "int");
        assert_eq!(json["isPrimaryKey"], false);
    }

    #[test]
    fn erd_schema_strips_mssql_default_wrappers() {
        assert_eq!(strip_mssql_default("((0))"), "0");
        assert_eq!(strip_mssql_default("(N'abc')"), "abc");
        assert_eq!(strip_mssql_default("('it''s')"), "it's");
        assert_eq!(strip_mssql_default("(getdate())"), "getdate()");
        assert_eq!(strip_mssql_default("((1)+(2))"), "(1)+(2)");
        assert_eq!(strip_mssql_default("(newid())"), "newid()");
    }
}
