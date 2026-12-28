//! 인덱스 속성 창의 나머지 — MSSQL CREATE 문 만들기와 조각화 측정(누를 때만).
//!
//! PostgreSQL·SQLite 는 서버가 정의문을 돌려주지만 MSSQL 에는 그런 함수가 없어 카탈로그 값으로 다시 짠다.
//! 모르는 종류(XML · 공간 · 해시 · 메모리 최적화)는 틀린 문장을 주느니 만들지 않는다.

use serde::Serialize;
use tauri::State;

use super::{build_mssql_client, client_of, connection_of, err, read_password, run_rows, DbClient, DbState, IndexInfo};
use crate::error::{ErrorCode, IpcError};
use crate::i18n::text_db;

/// `IndexInfo` 에 싣지 않는, CREATE 문에만 필요한 값.
#[derive(Debug, Clone, Default)]
pub(super) struct MssqlIndexExtra {
    pub unique_constraint: bool,
    pub memory_optimized: bool,
    /// 파일 그룹이거나 파티션 구성표 이름
    pub data_space: String,
    /// 파티션 구성표일 때 그 컬럼
    pub partition_column: Option<String>,
}

pub(super) fn bracket(name: &str) -> String {
    format!("[{}]", name.replace(']', "]]"))
}

/// `table` 은 이미 따옴표 처리된 `[스키마].[테이블]`. 옵션은 T-SQL 기본값과 다른 것만 적는다 — 기본값을 나열해도 뜻은 같고 길기만 하다.
// ponytail: SQL 2022 의 columnstore ORDER · XML_COMPRESSION 은 옛 서버에 없는 카탈로그 컬럼이라 읽지 않는다 — 쓰는 곳이 생기면 버전을 보고 더한다.
pub(super) fn mssql_index_script(table: &str, x: &IndexInfo, extra: &MssqlIndexExtra) -> Option<String> {
    let columnstore = matches!(x.kind.as_str(), "CLUSTERED COLUMNSTORE" | "NONCLUSTERED COLUMNSTORE");
    if extra.memory_optimized || !(columnstore || matches!(x.kind.as_str(), "CLUSTERED" | "NONCLUSTERED")) {
        return None;
    }
    let name = bracket(&x.name);
    let names = |cols: &[String]| cols.iter().map(|c| bracket(c)).collect::<Vec<_>>().join(", ");
    let keys = x
        .columns
        .iter()
        .map(|c| format!("    {} {}", bracket(&c.name), if c.descending { "DESC" } else { "ASC" }))
        .collect::<Vec<_>>()
        .join(",\n");

    let constraint = x.primary || extra.unique_constraint;
    let mut sql = if constraint {
        let what = if x.primary { "PRIMARY KEY" } else { "UNIQUE" };
        format!("ALTER TABLE {table} ADD CONSTRAINT {name} {what} {} (\n{keys}\n)", x.kind)
    } else if columnstore {
        // 클러스터형 columnstore 는 언제나 전 컬럼이라 목록을 적지 않는다(적으면 오류).
        let cols = if x.kind == "CLUSTERED COLUMNSTORE" { String::new() } else { format!(" ({})", names(&x.included)) };
        format!("CREATE {} INDEX {name} ON {table}{cols}", x.kind)
    } else {
        let unique = if x.unique { "UNIQUE " } else { "" };
        format!("CREATE {unique}{} INDEX {name} ON {table} (\n{keys}\n)", x.kind)
    };
    if !constraint && !columnstore && !x.included.is_empty() {
        sql.push_str(&format!("\nINCLUDE ({})", names(&x.included)));
    }
    if let Some(f) = &x.filter {
        sql.push_str(&format!("\nWHERE {f}"));
    }

    let mut mixed_compression = false;
    let with: Vec<String> = x
        .options
        .iter()
        .filter_map(|o| {
            let default = match o.name.as_str() {
                "FILLFACTOR" => "0",
                "PAD_INDEX" | "IGNORE_DUP_KEY" | "STATISTICS_NORECOMPUTE" | "OPTIMIZE_FOR_SEQUENTIAL_KEY" => "OFF",
                // columnstore 는 잠금 옵션이 없고 카탈로그엔 OFF 로 적혀 있다.
                "ALLOW_ROW_LOCKS" | "ALLOW_PAGE_LOCKS" if columnstore => return None,
                "ALLOW_ROW_LOCKS" | "ALLOW_PAGE_LOCKS" => "ON",
                "DATA_COMPRESSION" if o.value == MIXED_COMPRESSION => {
                    mixed_compression = true;
                    return None;
                }
                "DATA_COMPRESSION" => if columnstore { "COLUMNSTORE" } else { "NONE" },
                _ => return None,
            };
            (o.value != default).then(|| format!("{} = {}", o.name, o.value))
        })
        .collect();
    if !with.is_empty() {
        sql.push_str(&format!("\nWITH ({})", with.join(", ")));
    }
    if !extra.data_space.is_empty() {
        sql.push_str(&format!("\nON {}", bracket(&extra.data_space)));
        if let Some(c) = &extra.partition_column {
            sql.push_str(&format!("({})", bracket(c)));
        }
    }
    sql.push(';');
    if x.disabled {
        sql.push_str(&format!("\nALTER INDEX {name} ON {table} DISABLE;"));
    }
    if mixed_compression {
        sql.insert_str(0, "-- DATA_COMPRESSION differs per partition and is not included\n");
    }
    Some(sql)
}

/// 파티션마다 압축이 다를 때 `DATA_COMPRESSION` 옵션의 값.
pub(super) const MIXED_COMPRESSION: &str = "MIXED";

/// SSMS "조각화" 쪽의 값 — 리프 수준만, 파티션이 여럿이면 페이지 수로 가중 평균.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IndexFragmentation {
    pub fragmentation_pct: f64,
    pub page_fullness_pct: Option<f64>,
    pub pages: i64,
    pub depth: i32,
    pub rows: Option<i64>,
    pub ghost_rows: Option<i64>,
}

const FRAGMENTATION_TIMEOUT_SECS: u64 = 120;

/// 조각화 측정(MSSQL). SSMS 와 같은 SAMPLED — 1만 페이지가 넘으면 1%만 읽지만 큰 인덱스는 그래도 오래 걸린다.
/// 그래서 **전용 연결**을 따로 연다: 평소 연결은 쿼리 탭과 한 줄로 서 있어 재는 동안 다른 쿼리가 전부 멈춘다. 시간이
/// 다 되면 연결째 버려서 서버 쪽 작업도 끝난다. `None` = 잴 것이 없다(columnstore · 꺼진 인덱스 — 그대로 재면 오류 2530).
#[tauri::command(async)]
pub async fn db_index_fragmentation(
    state: State<'_, DbState>,
    id: String,
    database: String,
    table: String,
    index: String,
) -> Result<Option<IndexFragmentation>, IpcError> {
    if !matches!(client_of(&state, &id)?, DbClient::Mssql(_)) {
        return Err(err(text_db::db_fragmentation_mssql_only()));
    }
    let conn = connection_of(&state, &id)?;
    let (schema, name) = table.split_once('.').unwrap_or(("dbo", &table));
    let lit = |s: &str| s.replace('\'', "''");
    // CROSS APPLY 라 이름이 안 맞으면 함수가 아예 안 돈다 — 변수로 넘기면 NULL 이 "DB 의 모든 인덱스"가 되어 버린다.
    let sql = format!(
        "SELECT SUM(s.avg_fragmentation_in_percent*s.page_count)/NULLIF(SUM(s.page_count),0), \
           SUM(s.avg_page_space_used_in_percent*s.page_count)/NULLIF(SUM(s.page_count),0), \
           SUM(s.page_count), MAX(CAST(s.index_depth AS int)), SUM(s.record_count), SUM(s.ghost_record_count) \
         FROM sys.indexes i \
         CROSS APPLY sys.dm_db_index_physical_stats(DB_ID(), i.object_id, i.index_id, NULL, 'SAMPLED') s \
         WHERE i.object_id=OBJECT_ID(N'{}') AND i.name=N'{}' AND i.type IN (1,2) AND i.is_disabled=0 AND s.index_level=0 AND s.alloc_unit_type_desc='IN_ROW_DATA'",
        lit(&format!("{}.{}", bracket(schema), bracket(name))),
        lit(&index),
    );
    let measure = async {
        let mut client = build_mssql_client(&conn, read_password(&conn.id)).await?;
        client
            .simple_query(format!("USE {}", bracket(&database)))
            .await
            .map_err(|e| err(text_db::db_switch_database_failed(e)))?
            .into_results()
            .await
            .map_err(|e| err(text_db::db_switch_database_failed(e)))?;
        run_rows(&mut client, &sql).await
    };
    let rows = tokio::time::timeout(std::time::Duration::from_secs(FRAGMENTATION_TIMEOUT_SECS), measure)
        .await
        .map_err(|_| IpcError::new(ErrorCode::Timeout, text_db::db_fragmentation_timed_out(&index, FRAGMENTATION_TIMEOUT_SECS)))??;
    let Some(r) = rows.first() else { return Ok(None) };
    let float = |i: usize| r.try_get::<f64, _>(i).ok().flatten();
    let big = |i: usize| r.try_get::<i64, _>(i).ok().flatten();
    // 페이지가 0 이면(빈 테이블) 나눌 것이 없어 비율이 NULL 이다 — 0% 로 보인다.
    Ok(big(2).map(|pages| IndexFragmentation {
        fragmentation_pct: float(0).unwrap_or(0.0),
        page_fullness_pct: float(1),
        pages,
        depth: r.try_get::<i32, _>(3).ok().flatten().unwrap_or(0),
        rows: big(4),
        ghost_rows: big(5),
    }))
}

#[cfg(test)]
mod tests {
    use super::super::IndexColumn;
    use super::*;

    fn index(name: &str, kind: &str, columns: &[(&str, bool)]) -> IndexInfo {
        IndexInfo {
            name: name.into(),
            kind: kind.into(),
            columns: columns.iter().map(|(n, d)| IndexColumn { name: n.to_string(), descending: *d }).collect(),
            ..Default::default()
        }
    }
    fn on(space: &str) -> MssqlIndexExtra {
        MssqlIndexExtra { data_space: space.into(), ..Default::default() }
    }

    #[test]
    fn mssql_index_script_writes_every_part() {
        let mut x = index("IX]a", "NONCLUSTERED", &[("UserID", false), ("Connect", true)]);
        x.unique = true;
        x.included = vec!["WaitURL".into(), "Host".into()];
        x.filter = Some("([Connect]='N')".into());
        x.disabled = true;
        for (k, v) in [("FILLFACTOR", "80"), ("PAD_INDEX", "ON"), ("ALLOW_ROW_LOCKS", "ON"), ("DATA_COMPRESSION", "PAGE"), ("FILEGROUP", "PRIMARY")] {
            x.option(k, v);
        }
        assert_eq!(
            mssql_index_script("[dbo].[t]", &x, &on("PRIMARY")).unwrap(),
            "CREATE UNIQUE NONCLUSTERED INDEX [IX]]a] ON [dbo].[t] (\n    [UserID] ASC,\n    [Connect] DESC\n)\n\
             INCLUDE ([WaitURL], [Host])\nWHERE ([Connect]='N')\n\
             WITH (FILLFACTOR = 80, PAD_INDEX = ON, DATA_COMPRESSION = PAGE)\nON [PRIMARY];\n\
             ALTER INDEX [IX]]a] ON [dbo].[t] DISABLE;"
        );
    }

    #[test]
    fn mssql_index_script_handles_constraints_columnstore_partitions_and_refuses_unknown_kinds() {
        let mut pk = index("PK", "CLUSTERED", &[("id", false)]);
        pk.primary = true;
        pk.unique = true;
        pk.option("FILLFACTOR", 0);
        let ps = MssqlIndexExtra { partition_column: Some("d".into()), ..on("ps") };
        assert_eq!(
            mssql_index_script("[dbo].[t]", &pk, &ps).unwrap(),
            "ALTER TABLE [dbo].[t] ADD CONSTRAINT [PK] PRIMARY KEY CLUSTERED (\n    [id] ASC\n)\nON [ps]([d]);"
        );
        let mut cs = index("N", "NONCLUSTERED COLUMNSTORE", &[]);
        cs.included = vec!["a".into()];
        cs.option("ALLOW_ROW_LOCKS", "OFF");
        cs.option("DATA_COMPRESSION", "COLUMNSTORE");
        assert_eq!(mssql_index_script("[t]", &cs, &on("PRIMARY")).unwrap(), "CREATE NONCLUSTERED COLUMNSTORE INDEX [N] ON [t] ([a])\nON [PRIMARY];");
        cs.kind = "CLUSTERED COLUMNSTORE".into();
        assert!(mssql_index_script("[t]", &cs, &on("PRIMARY")).unwrap().starts_with("CREATE CLUSTERED COLUMNSTORE INDEX [N] ON [t]\n"));

        let mut mixed = index("M", "NONCLUSTERED", &[("a", false)]);
        mixed.option("DATA_COMPRESSION", MIXED_COMPRESSION);
        let sql = mssql_index_script("[t]", &mixed, &on("PRIMARY")).unwrap();
        assert!(sql.starts_with("-- ") && !sql.contains("WITH"), "{sql}");

        assert!(mssql_index_script("[t]", &index("S", "SPATIAL", &[("g", false)]), &on("PRIMARY")).is_none());
        let mem = MssqlIndexExtra { memory_optimized: true, ..on("") };
        assert!(mssql_index_script("[t]", &index("H", "NONCLUSTERED", &[("a", false)]), &mem).is_none());
    }
}
