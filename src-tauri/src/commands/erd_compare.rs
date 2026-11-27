//! ERD 버전 비교 — nexus `ErdProjectService.compare`(BACKEND/apiErd/erdService.py)를 그대로 옮긴 순수 함수.
//! 테이블·컬럼은 이름(소문자)으로 맞추고, 관계는 `"from테이블.컬럼 → to테이블.컬럼"` 라벨 집합으로 비교한다.
//! 차이: `changes` 가 `{attr: [base, target]}` 객체 대신 속성 순서를 지키는 배열이고, `summary` 가 고정 필드다.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde::Serialize;

use super::erd_store::{ErdColumn, ErdProjectFull, ErdTable};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ErdDiffStatus {
    Added,
    Removed,
    Modified,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ErdCompareAttr {
    Type,
    IsPrimaryKey,
    IsNullable,
    DefaultValue,
    Domain,
    Comment,
}

/// JSON `string | boolean` — null 은 바깥 `Option`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum ErdAttrValue {
    Bool(bool),
    Text(String),
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ErdColumnChange {
    pub attr: ErdCompareAttr,
    pub base: Option<ErdAttrValue>,
    pub target: Option<ErdAttrValue>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ErdColumnDiff {
    pub name: String,
    pub status: ErdDiffStatus,
    #[serde(rename = "type")]
    pub col_type: Option<String>,
    pub changes: Vec<ErdColumnChange>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ErdTableDiff {
    pub name: String,
    pub status: ErdDiffStatus,
    pub columns: Vec<ErdColumnDiff>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ErdRelationDiff {
    pub label: String,
    pub status: ErdDiffStatus,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ErdProjectRef {
    pub id: String,
    pub name: String,
    pub version: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ErdCompareSummary {
    pub tables_added: usize,
    pub tables_removed: usize,
    pub tables_modified: usize,
    pub columns_added: usize,
    pub columns_removed: usize,
    pub columns_modified: usize,
    pub relations_added: usize,
    pub relations_removed: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ErdCompareResult {
    pub base: ErdProjectRef,
    pub target: ErdProjectRef,
    pub tables: Vec<ErdTableDiff>,
    pub relations: Vec<ErdRelationDiff>,
    pub summary: ErdCompareSummary,
}

fn text(v: &Option<String>) -> Option<ErdAttrValue> {
    v.clone().map(ErdAttrValue::Text)
}

/// 비교 속성과 그 값 — 순서가 곧 표시 순서(nexus `_COL_ATTRS`).
fn column_view(c: &ErdColumn) -> [(ErdCompareAttr, Option<ErdAttrValue>); 6] {
    [
        (ErdCompareAttr::Type, Some(ErdAttrValue::Text(c.col_type.clone()))),
        (ErdCompareAttr::IsPrimaryKey, Some(ErdAttrValue::Bool(c.is_primary_key))),
        (ErdCompareAttr::IsNullable, Some(ErdAttrValue::Bool(c.is_nullable))),
        (ErdCompareAttr::DefaultValue, text(&c.default_value)),
        (ErdCompareAttr::Domain, text(&c.domain)),
        (ErdCompareAttr::Comment, text(&c.comment)),
    ]
}

/// 한 프로젝트 안에서 이름은 대소문자 무시 시 유일하다고 본다(SQL 식별자 관례 — nexus 와 같은 전제). 겹치면 뒤의 것이 이긴다.
fn table_index(p: &ErdProjectFull) -> BTreeMap<String, &ErdTable> {
    p.tables.iter().map(|t| (t.name.to_lowercase(), t)).collect()
}

fn whole_table(t: &ErdTable, status: ErdDiffStatus) -> ErdTableDiff {
    let mut cols: Vec<&ErdColumn> = t.columns.iter().collect();
    cols.sort_by_key(|c| c.sort_order);
    ErdTableDiff {
        name: t.name.clone(),
        status,
        columns: cols
            .into_iter()
            .map(|c| ErdColumnDiff { name: c.name.clone(), status, col_type: Some(c.col_type.clone()), changes: Vec::new() })
            .collect(),
    }
}

fn relation_labels(p: &ErdProjectFull) -> BTreeSet<String> {
    let tmap: HashMap<&str, &str> = p.tables.iter().map(|t| (t.id.as_str(), t.name.as_str())).collect();
    let cmap: HashMap<&str, &str> =
        p.tables.iter().flat_map(|t| &t.columns).map(|c| (c.id.as_str(), c.name.as_str())).collect();
    let name = |m: &HashMap<&str, &str>, id: &str| m.get(id).copied().unwrap_or("?").to_string();
    p.relations
        .iter()
        .map(|r| {
            format!(
                "{}.{} → {}.{}",
                name(&tmap, &r.from_table_id),
                name(&cmap, &r.from_column_id),
                name(&tmap, &r.to_table_id),
                name(&cmap, &r.to_column_id),
            )
        })
        .collect()
}

pub fn compare(base: &ErdProjectFull, target: &ErdProjectFull) -> ErdCompareResult {
    let b_tables = table_index(base);
    let t_tables = table_index(target);
    let mut summary = ErdCompareSummary::default();
    let mut tables = Vec::new();

    let keys: BTreeSet<&String> = b_tables.keys().chain(t_tables.keys()).collect();
    for key in keys {
        match (b_tables.get(key), t_tables.get(key)) {
            // 추가·삭제 테이블은 테이블 카운터만 올린다(컬럼 카운터엔 넣지 않는다 — nexus 와 같다).
            (Some(bt), None) => {
                summary.tables_removed += 1;
                tables.push(whole_table(bt, ErdDiffStatus::Removed));
            }
            (None, Some(tt)) => {
                summary.tables_added += 1;
                tables.push(whole_table(tt, ErdDiffStatus::Added));
            }
            (Some(bt), Some(tt)) => {
                let b_cols: BTreeMap<String, &ErdColumn> = bt.columns.iter().map(|c| (c.name.to_lowercase(), c)).collect();
                let t_cols: BTreeMap<String, &ErdColumn> = tt.columns.iter().map(|c| (c.name.to_lowercase(), c)).collect();
                let ckeys: BTreeSet<&String> = b_cols.keys().chain(t_cols.keys()).collect();
                let mut col_diffs = Vec::new();
                for ckey in ckeys {
                    match (b_cols.get(ckey), t_cols.get(ckey)) {
                        (Some(bc), None) => {
                            summary.columns_removed += 1;
                            col_diffs.push(ErdColumnDiff {
                                name: bc.name.clone(),
                                status: ErdDiffStatus::Removed,
                                col_type: Some(bc.col_type.clone()),
                                changes: Vec::new(),
                            });
                        }
                        (None, Some(tc)) => {
                            summary.columns_added += 1;
                            col_diffs.push(ErdColumnDiff {
                                name: tc.name.clone(),
                                status: ErdDiffStatus::Added,
                                col_type: Some(tc.col_type.clone()),
                                changes: Vec::new(),
                            });
                        }
                        (Some(bc), Some(tc)) => {
                            let changes: Vec<ErdColumnChange> = column_view(bc)
                                .into_iter()
                                .zip(column_view(tc))
                                .filter(|((_, b), (_, t))| b != t)
                                .map(|((attr, base), (_, target))| ErdColumnChange { attr, base, target })
                                .collect();
                            if !changes.is_empty() {
                                summary.columns_modified += 1;
                                col_diffs.push(ErdColumnDiff {
                                    name: tc.name.clone(),
                                    status: ErdDiffStatus::Modified,
                                    col_type: Some(tc.col_type.clone()),
                                    changes,
                                });
                            }
                        }
                        (None, None) => {}
                    }
                }
                if !col_diffs.is_empty() {
                    summary.tables_modified += 1;
                    tables.push(ErdTableDiff { name: tt.name.clone(), status: ErdDiffStatus::Modified, columns: col_diffs });
                }
            }
            (None, None) => {}
        }
    }

    let b_rels = relation_labels(base);
    let t_rels = relation_labels(target);
    let mut relations = Vec::new();
    for label in t_rels.difference(&b_rels) {
        summary.relations_added += 1;
        relations.push(ErdRelationDiff { label: label.clone(), status: ErdDiffStatus::Added });
    }
    for label in b_rels.difference(&t_rels) {
        summary.relations_removed += 1;
        relations.push(ErdRelationDiff { label: label.clone(), status: ErdDiffStatus::Removed });
    }

    let to_ref = |p: &ErdProjectFull| ErdProjectRef {
        id: p.project.id.clone(),
        name: p.project.name.clone(),
        version: p.project.version.clone(),
    };
    ErdCompareResult { base: to_ref(base), target: to_ref(target), tables, relations, summary }
}

#[cfg(test)]
mod tests {
    use super::super::erd_store::tests::{col, rel, sample, table};
    use super::*;

    #[test]
    fn erd_compare_counts_and_orders_like_nexus() {
        let base = sample(); // users(id), orders(id, user_id), orders.user_id → users.id
        let mut target = sample();
        // users: id 타입 변경 + 컬럼 추가 / orders 삭제 / Payments(대문자) 추가 / 관계: 기존 삭제·새로 하나
        target.tables[0].columns[0].col_type = "BIGINT".into();
        target.tables[0].columns[0].comment = Some("pk".into());
        target.tables[0].columns.push(col("c9", "t1", "Email", 1));
        target.tables.remove(1);
        target.tables.push(table("t3", "Payments", vec![col("p2", "t3", "user_id", 1), col("p1", "t3", "id", 0)]));
        target.relations = vec![rel("rx", "t3", "p2", "t1", "c1")];

        let r = compare(&base, &target);
        assert_eq!(
            r.summary,
            ErdCompareSummary {
                tables_added: 1,
                tables_removed: 1,
                tables_modified: 1,
                columns_added: 1,
                columns_removed: 0,
                columns_modified: 1,
                relations_added: 1,
                relations_removed: 1,
            }
        );
        // 소문자 이름순: orders, payments, users
        let names: Vec<(&str, ErdDiffStatus)> = r.tables.iter().map(|t| (t.name.as_str(), t.status)).collect();
        assert_eq!(
            names,
            vec![("orders", ErdDiffStatus::Removed), ("Payments", ErdDiffStatus::Added), ("users", ErdDiffStatus::Modified)]
        );
        // 추가 테이블은 sortOrder 순 전체 컬럼
        let pay: Vec<&str> = r.tables[1].columns.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(pay, vec!["id", "user_id"]);
        // users: email(추가) 다음 id(수정) — 소문자 이름순, 바뀐 속성만 순서대로
        let users = &r.tables[2].columns;
        assert_eq!((users[0].name.as_str(), users[0].status), ("Email", ErdDiffStatus::Added));
        assert_eq!(
            users[1].changes.iter().map(|c| c.attr).collect::<Vec<_>>(),
            vec![ErdCompareAttr::Type, ErdCompareAttr::Comment]
        );
        assert_eq!(users[1].changes[1].base, None);
        assert_eq!(
            r.relations,
            vec![
                ErdRelationDiff { label: "Payments.user_id → users.id".into(), status: ErdDiffStatus::Added },
                ErdRelationDiff { label: "orders.user_id → users.id".into(), status: ErdDiffStatus::Removed },
            ]
        );
        let json = serde_json::to_value(&r.tables[2].columns[1].changes[0]).unwrap();
        assert_eq!(json, serde_json::json!({ "attr": "type", "base": "INT", "target": "BIGINT" }));
    }

    #[test]
    fn erd_compare_identical_is_empty() {
        let r = compare(&sample(), &sample());
        assert!(r.tables.is_empty() && r.relations.is_empty());
        assert_eq!(r.summary, ErdCompareSummary::default());
    }
}
