//! "스키마 다시 읽기" 병합 — DB 에서 새로 만든 가져오기 요청(fresh)을 저장된 ERD 에 합친다(DOCS/erd-design.md §6.3).
//! 사용자가 손댄 것(위치·색·논리명·관계 카디널리티·레이블·메모)은 남기고 DB 가 정하는 것(타입·키·NULL·기본값·주석)만 바꾼다.
//! 데이터 손실 쪽으로 기울지 않는다: DB 에서 FK 가 빠졌어도 끝점이 남은 사용자 관계는 지우지 않는다.

use std::collections::{HashMap, HashSet};

use serde::Serialize;

use super::erd_store::{
    map_import_relation, materialize_import_tables, new_id, ErdColumn, ErdImportRequest, ErdProjectFull, ErdTable,
};

/// `src/lib/erd/tableWidth.ts` 의 높이 모델(헤더 45px + 행 29px + 보더 1px)과 같은 상수.
const TABLE_HEADER_PX: f64 = 45.0;
const TABLE_ROW_PX: f64 = 29.0;
const NEW_TABLES_GAP_PX: f64 = 200.0;

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ErdSyncSummary {
    pub tables_added: usize,
    pub tables_removed: usize,
    pub tables_updated: usize,
    pub relations_added: usize,
    pub relations_removed: usize,
}

fn table_height(t: &ErdTable) -> f64 {
    TABLE_HEADER_PX + TABLE_ROW_PX * t.columns.len() as f64 + 1.0
}

pub fn sync_schema(saved: &mut ErdProjectFull, fresh: ErdImportRequest) -> ErdSyncSummary {
    let pid = saved.project.id.clone();
    let mut summary = ErdSyncSummary::default();
    // fresh 의 임시 id → 최종 id(맞은 테이블은 저장본 id, 새 테이블은 새 id)
    let mut table_map: HashMap<String, String> = HashMap::new();
    let mut column_map: HashMap<String, String> = HashMap::new();

    let mut saved_by_name: HashMap<String, ErdTable> =
        std::mem::take(&mut saved.tables).into_iter().map(|t| (t.name.to_lowercase(), t)).collect();
    let mut kept: Vec<ErdTable> = Vec::new();
    let mut new_tables = Vec::new();

    for ft in fresh.tables {
        let Some(mut st) = saved_by_name.remove(&ft.table.name.clone().unwrap_or_default().to_lowercase()) else {
            new_tables.push(ft);
            continue;
        };
        table_map.insert(ft.id.clone(), st.id.clone());
        let mut changed = st.comment != ft.table.comment;
        st.comment = ft.table.comment;

        let mut old_cols: HashMap<String, ErdColumn> =
            std::mem::take(&mut st.columns).into_iter().map(|c| (c.name.to_lowercase(), c)).collect();
        for (i, fc) in ft.columns.into_iter().enumerate() {
            let input = fc.column;
            let name = input.name.clone().unwrap_or_else(|| "column".into());
            let col = match old_cols.remove(&name.to_lowercase()) {
                Some(old) => {
                    let updated = ErdColumn {
                        col_type: input.col_type.unwrap_or_else(|| old.col_type.clone()),
                        is_primary_key: input.is_primary_key.unwrap_or(false),
                        is_nullable: input.is_nullable.unwrap_or(true),
                        default_value: input.default_value,
                        comment: input.comment,
                        sort_order: input.sort_order.unwrap_or(i as i64),
                        ..old.clone()
                    };
                    changed |= updated != old;
                    updated
                }
                None => {
                    changed = true;
                    ErdColumn {
                        id: new_id(),
                        table_id: st.id.clone(),
                        name,
                        col_type: input.col_type.unwrap_or_else(|| "VARCHAR".into()),
                        domain: input.domain,
                        is_primary_key: input.is_primary_key.unwrap_or(false),
                        is_nullable: input.is_nullable.unwrap_or(true),
                        default_value: input.default_value,
                        comment: input.comment,
                        sort_order: input.sort_order.unwrap_or(i as i64),
                    }
                }
            };
            column_map.insert(fc.id, col.id.clone());
            st.columns.push(col);
        }
        // 저장본에만 있던 컬럼은 사라진다(물린 관계는 아래에서 함께 정리된다).
        changed |= !old_cols.is_empty();
        if changed {
            summary.tables_updated += 1;
        }
        kept.push(st);
    }
    summary.tables_removed = saved_by_name.len();

    // 새 테이블: fresh 배치를 통째로 옮겨 기존 테이블들 아래(최하단 + 200, 최좌단 맞춤)에 둔다.
    let (mut added, new_tmap, new_cmap) = materialize_import_tables(new_tables, &pid);
    summary.tables_added = added.len();
    if !kept.is_empty() && !added.is_empty() {
        let left = kept.iter().map(|t| t.pos_x).fold(f64::INFINITY, f64::min);
        let bottom = kept.iter().map(|t| t.pos_y + table_height(t)).fold(f64::NEG_INFINITY, f64::max);
        let fresh_left = added.iter().map(|t| t.pos_x).fold(f64::INFINITY, f64::min);
        let fresh_top = added.iter().map(|t| t.pos_y).fold(f64::INFINITY, f64::min);
        let (dx, dy) = (left - fresh_left, bottom + NEW_TABLES_GAP_PX - fresh_top);
        for t in &mut added {
            t.pos_x += dx;
            t.pos_y += dy;
        }
    }
    table_map.extend(new_tmap);
    column_map.extend(new_cmap);
    kept.extend(added);
    saved.tables = kept;

    // 끝점이 사라진 관계 삭제.
    let live_cols: HashSet<(&str, &str)> =
        saved.tables.iter().flat_map(|t| t.columns.iter().map(move |c| (t.id.as_str(), c.id.as_str()))).collect();
    let before = saved.relations.len();
    let relations = std::mem::take(&mut saved.relations);
    saved.relations = relations
        .into_iter()
        .filter(|r| {
            live_cols.contains(&(r.from_table_id.as_str(), r.from_column_id.as_str()))
                && live_cols.contains(&(r.to_table_id.as_str(), r.to_column_id.as_str()))
        })
        .collect();
    summary.relations_removed = before - saved.relations.len();

    // fresh 관계: 같은 (from 컬럼, to 컬럼)이 이미 있으면 사용자가 고친 카디널리티·레이블을 지키려고 그대로 둔다.
    for fr in fresh.relations {
        let Some(r) = map_import_relation(fr.relation, &pid, &table_map, &column_map) else {
            continue;
        };
        let exists = saved
            .relations
            .iter()
            .any(|x| x.from_column_id == r.from_column_id && x.to_column_id == r.to_column_id);
        if !exists {
            summary.relations_added += 1;
            saved.relations.push(r);
        }
    }
    summary
}

#[cfg(test)]
mod tests {
    use super::super::erd_store::tests::sample;
    use super::*;

    /// DB 쪽 새 모습: users(id BIGINT, email) / orders 사라짐 / payments(id, user_id → users.id) 추가.
    fn fresh() -> ErdImportRequest {
        serde_json::from_value(serde_json::json!({
            "project": { "name": "x" },
            "tables": [
                { "id": "fu", "name": "USERS", "comment": "people", "columns": [
                    { "id": "fu1", "name": "id", "type": "BIGINT", "isPrimaryKey": true, "isNullable": false, "sortOrder": 0 },
                    { "id": "fu2", "name": "email", "type": "VARCHAR(100)", "sortOrder": 1 }
                ]},
                { "id": "fp", "name": "payments", "posX": 50, "posY": 10, "columns": [
                    { "id": "fp1", "name": "id", "sortOrder": 0 },
                    { "id": "fp2", "name": "user_id", "sortOrder": 1 }
                ]}
            ],
            "relations": [
                { "fromTableId": "fp", "fromColumnId": "fp2", "toTableId": "fu", "toColumnId": "fu1" }
            ],
            "memos": []
        }))
        .unwrap()
    }

    #[test]
    fn erd_sync_keeps_user_edits_and_places_new_tables_below() {
        let mut saved = sample();
        saved.tables[0].pos_x = 100.0;
        saved.tables[0].pos_y = 300.0;
        saved.tables[0].color = Some("#ff0000".into());
        saved.tables[0].columns[0].domain = Some("User ID".into());

        let s = sync_schema(&mut saved, fresh());
        assert_eq!(
            s,
            ErdSyncSummary { tables_added: 1, tables_removed: 1, tables_updated: 1, relations_added: 1, relations_removed: 1 }
        );
        let users = saved.tables.iter().find(|t| t.id == "t1").expect("users 는 id 를 유지한다");
        assert_eq!((users.pos_x, users.pos_y, users.color.as_deref()), (100.0, 300.0, Some("#ff0000")));
        assert_eq!(users.comment.as_deref(), Some("people"));
        assert_eq!(users.name, "users", "이름은 저장본 표기를 유지");
        let id = &users.columns[0];
        assert_eq!((id.id.as_str(), id.domain.as_deref(), id.col_type.as_str(), id.is_nullable), ("c1", Some("User ID"), "BIGINT", false));
        assert_eq!(users.columns[1].name, "email");

        assert!(saved.tables.iter().all(|t| t.name != "orders"));
        let pay = saved.tables.iter().find(|t| t.name == "payments").unwrap();
        // 기존 users: 위 300 + 높이(45 + 29×2 + 1 = 104) → 아래 404, + 200 = 604. 왼쪽은 100 에 맞춤.
        assert_eq!((pay.pos_x, pay.pos_y), (100.0, 604.0));
        assert_eq!(pay.project_id, "p");

        // orders 와 함께 옛 관계는 지워지고 payments.user_id → users.id 만 남는다.
        assert_eq!(saved.relations.len(), 1);
        let r = &saved.relations[0];
        assert_eq!((r.to_table_id.as_str(), r.to_column_id.as_str(), r.from_table_id.as_str()), ("t1", "c1", pay.id.as_str()));
        assert_eq!(saved.memos.len(), 1, "메모는 그대로");
    }

    #[test]
    fn erd_sync_keeps_existing_relation_edits_and_user_relations() {
        let mut saved = sample();
        saved.relations[0].label = Some("buyer".into());
        // DB 에 없는 사용자 관계: users.id → orders.id(끝점은 살아 있다)
        saved.relations.push(super::super::erd_store::tests::rel("ru", "t1", "c1", "t2", "c2"));
        let same: ErdImportRequest = serde_json::from_value(serde_json::json!({
            "project": { "name": "x" },
            "tables": [
                { "id": "a", "name": "users", "columns": [ { "id": "a1", "name": "id", "type": "INT", "sortOrder": 0 } ] },
                { "id": "b", "name": "orders", "columns": [
                    { "id": "b1", "name": "id", "type": "INT", "sortOrder": 0 },
                    { "id": "b2", "name": "user_id", "type": "INT", "sortOrder": 1 }
                ]}
            ],
            "relations": [ { "fromTableId": "b", "fromColumnId": "b2", "toTableId": "a", "toColumnId": "a1" } ]
        }))
        .unwrap();
        let s = sync_schema(&mut saved, same);
        assert_eq!(s, ErdSyncSummary::default(), "바뀐 것이 없다");
        assert_eq!(saved.relations.len(), 2);
        assert_eq!(saved.relations[0].label.as_deref(), Some("buyer"));
        assert!(saved.relations.iter().any(|r| r.id == "ru"));
    }

    #[test]
    fn erd_sync_into_empty_project_keeps_fresh_positions() {
        let mut saved = sample();
        saved.tables.clear();
        saved.relations.clear();
        let s = sync_schema(&mut saved, fresh());
        assert_eq!((s.tables_added, s.tables_removed, s.relations_added), (2, 0, 1));
        let pay = saved.tables.iter().find(|t| t.name == "payments").unwrap();
        assert_eq!((pay.pos_x, pay.pos_y), (50.0, 10.0));
    }
}
