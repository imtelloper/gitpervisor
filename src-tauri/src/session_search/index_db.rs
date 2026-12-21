//! 세션 검색 색인 — `app_local_data_dir/session-search.db`(SQLite, DOCS/session-search-design.md §4.1). 앱 내부 전용이라
//! db.rs 의 사용자 DB 풀과 섞지 않는다. 지워도 세션 파일에서 다시 만드는 파생 데이터라 스키마 판이 바뀌면 통째로 버린다.

use std::collections::HashMap;
use std::path::Path;

use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePool, SqlitePoolOptions, SqliteSynchronous};
use sqlx::Row;

use super::search_tokens::search_tokens;
use super::turns::SessionTurn;
use super::analysis::{SessionFact, SessionTurnAnalysis};
use super::{SessionFactRow, SessionSearchHit};
use crate::claude_resume::SessionAgent;

/// 바꾸면 다음 실행에서 색인을 버리고 다시 만든다(`PRAGMA user_version`). 스키마뿐 아니라 턴 추출 규칙(`turns.rs`)이 바뀔 때도 올린다 —
/// 안 바뀐 파일은 다시 읽지 않으므로 옛 규칙으로 만든 행이 남는다.
const SESSION_INDEX_SCHEMA_VERSION: i64 = 6;
/// 이 판에서 6 으로는 버리지 않고 열만 더한다(`migrate_session_index_v5_to_v6`) — 버리면 원본이 지워진 턴(§12-4)이 영영 사라진다.
const SESSION_INDEX_SCHEMA_V5: i64 = 5;

/// `turn_fts` 의 두 열에는 `search_tokens` 로 이미 자른 토큰을 공백으로 이어 넣는다 — `answer_tokens` 는 `answer_text`(자연어
/// 질의), `keyword_tokens` 는 `keyword_text`(식별자 질의, §5). 한 열에 다 넣으면 자연어 순위가 묽어진다(§2.1).
/// unicode61 은 `_` 를 구분자로 보므로 tokenchars 로 붙여 둔다 — 안 그러면 `try_clone` 이 try · clone 구절 검색이 돼 통째 토큰의 정확 일치가 사라진다.
const SESSION_INDEX_SCHEMA: &[&str] = &[
    "DROP TABLE IF EXISTS turn_fts",
    "DROP TABLE IF EXISTS turn_fact",
    "DROP TABLE IF EXISTS turn",
    "DROP TABLE IF EXISTS indexed_file",
    // source_missing = 원본 jsonl 이 디스크에서 사라졌다(Claude Code 가 한 달쯤 지난 기록을 스스로 지운다 — 행은 남긴다, §12-4).
    // cwd = 그 세션의 작업 경로 — 원본이 없어도 화면이 범위(이 프로젝트 · 등록 프로젝트)를 가를 수 있게 색인할 때 적어 둔다.
    "CREATE TABLE indexed_file (path TEXT PRIMARY KEY, agent TEXT NOT NULL, session_id TEXT NOT NULL, project_dir TEXT NOT NULL,
       size INTEGER NOT NULL, mtime_ms INTEGER NOT NULL, last_turn_no INTEGER NOT NULL, last_turn_offset INTEGER NOT NULL,
       cwd TEXT, source_missing INTEGER NOT NULL DEFAULT 0)",
    // ponytail: 원문 그대로 저장(2026-12-14 이 기계 133개 파일·1,876턴에 20MB, DB 전체 39MB) — 커지면 압축하거나 원본 jsonl 에서 다시 뽑는다
    "CREATE TABLE turn (id INTEGER PRIMARY KEY, path TEXT NOT NULL, turn_no INTEGER NOT NULL, ts_ms INTEGER,
       answer_text TEXT NOT NULL, keyword_text TEXT NOT NULL, embedding BLOB, embed_model TEXT,
       importance REAL, analysis_version INTEGER, UNIQUE(path, turn_no))",
    SESSION_TURN_FACT_TABLE,
    SESSION_TURN_FACT_INDEX,
    "CREATE VIRTUAL TABLE turn_fts USING fts5(answer_tokens, keyword_tokens, content='', contentless_delete=1,
       tokenize=\"unicode61 remove_diacritics 0 tokenchars '_'\")",
];

// 세션 분석(§13) — `importance` 0~10, `analysis_version` = 이 판의 분석 규칙(`analysis::SESSION_ANALYSIS_VERSION`)으로 처리했다(NULL = 아직).
// 분석이 돌았는데 importance 가 NULL 이면 모델 답을 못 읽어 건너뛴 턴이다. 사실은 턴마다 여럿이라 따로 둔다.
const SESSION_TURN_FACT_TABLE: &str = "CREATE TABLE turn_fact (turn_id INTEGER NOT NULL, key TEXT NOT NULL, value TEXT NOT NULL)";
const SESSION_TURN_FACT_INDEX: &str = "CREATE INDEX turn_fact_turn ON turn_fact(turn_id)";

pub(crate) async fn open_session_index_db(path: &Path) -> Result<SqlitePool, sqlx::Error> {
    let opts = SqliteConnectOptions::new()
        .filename(path)
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal)
        .synchronous(SqliteSynchronous::Normal);
    let pool = SqlitePoolOptions::new().max_connections(4).connect_with(opts).await?;
    let version: i64 = sqlx::query_scalar("PRAGMA user_version").fetch_one(&pool).await?;
    if version == SESSION_INDEX_SCHEMA_V5 {
        migrate_session_index_v5_to_v6(&pool).await?;
    } else if version != SESSION_INDEX_SCHEMA_VERSION {
        recreate_session_index_schema(&pool).await?;
    }
    Ok(pool)
}

/// 표를 전부 버리고 새로 만든다 — 한 트랜잭션이라 반쯤 지워진 상태로 남지 않는다.
async fn recreate_session_index_schema(pool: &SqlitePool) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    for stmt in SESSION_INDEX_SCHEMA {
        sqlx::query(stmt).execute(&mut *tx).await?;
    }
    sqlx::query(&format!("PRAGMA user_version = {SESSION_INDEX_SCHEMA_VERSION}")).execute(&mut *tx).await?;
    tx.commit().await
}

async fn migrate_session_index_v5_to_v6(pool: &SqlitePool) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    for stmt in [
        "ALTER TABLE turn ADD COLUMN importance REAL",
        "ALTER TABLE turn ADD COLUMN analysis_version INTEGER",
        SESSION_TURN_FACT_TABLE,
        SESSION_TURN_FACT_INDEX,
    ] {
        sqlx::query(stmt).execute(&mut *tx).await?;
    }
    sqlx::query(&format!("PRAGMA user_version = {SESSION_INDEX_SCHEMA_VERSION}")).execute(&mut *tx).await?;
    tx.commit().await
}

/// 색인 지우기 — 행을 전부 버리고 파일도 줄인다(VACUUM 뒤 WAL 을 본 파일에 접어 넣어야 디스크가 실제로 준다).
/// 다음 질의가 남아 있는 원본으로 다시 색인한다.
pub(crate) async fn reset_session_index(pool: &SqlitePool) -> Result<(), sqlx::Error> {
    recreate_session_index_schema(pool).await?;
    sqlx::query("VACUUM").execute(pool).await?;
    sqlx::query("PRAGMA wal_checkpoint(TRUNCATE)").execute(pool).await?;
    Ok(())
}

pub(crate) fn session_agent_key(agent: SessionAgent) -> &'static str {
    match agent {
        SessionAgent::Claude => "claude",
        SessionAgent::Codex => "codex",
    }
}

fn session_agent_from_key(key: &str) -> Option<SessionAgent> {
    match key {
        "claude" => Some(SessionAgent::Claude),
        "codex" => Some(SessionAgent::Codex),
        _ => None,
    }
}

/// 색인한 파일 한 줄 — 경로는 문자열 키다(다시 열 때는 목록의 PathBuf 를 쓴다).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct IndexedSessionFile {
    pub path: String,
    pub agent: SessionAgent,
    pub session_id: String,
    pub project_dir: String,
    pub size: u64,
    pub mtime_ms: i64,
    pub last_turn_no: u32,
    pub last_turn_offset: u64,
    /// None 이면 갱신 때 있던 값을 그대로 둔다(증분으로 읽은 마지막 턴의 cwd 는 세션 목록이 쓰는 첫 프롬프트의 cwd 가 아니다).
    pub cwd: Option<String>,
    pub source_missing: bool,
}

pub(crate) async fn indexed_session_files(pool: &SqlitePool) -> Result<HashMap<String, IndexedSessionFile>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT path, agent, session_id, project_dir, size, mtime_ms, last_turn_no, last_turn_offset, cwd, source_missing FROM indexed_file",
    )
    .fetch_all(pool)
    .await?;
    let mut out = HashMap::new();
    for r in rows {
        let path: String = r.try_get(0)?;
        let agent: String = r.try_get(1)?;
        // 모르는 종류는 이 판이 쓴 줄이 아니다 — 갱신이 디스크에서 다시 찾아 덮는다.
        let Some(agent) = session_agent_from_key(&agent) else {
            log::warn!("[session-search] 알 수 없는 agent {agent:?}: {path}");
            continue;
        };
        out.insert(
            path.clone(),
            IndexedSessionFile {
                path,
                agent,
                session_id: r.try_get(2)?,
                project_dir: r.try_get(3)?,
                size: r.try_get::<i64, _>(4)? as u64,
                mtime_ms: r.try_get(5)?,
                last_turn_no: r.try_get::<i64, _>(6)? as u32,
                last_turn_offset: r.try_get::<i64, _>(7)? as u64,
                cwd: r.try_get(8)?,
                source_missing: r.try_get::<i64, _>(9)? != 0,
            },
        );
    }
    Ok(out)
}

/// 파일 하나의 갱신 — `turn_no >= from_turn_no` 인 행을 지우고 `turns` 를 넣은 뒤 `indexed_file` 을 맞춘다. 한 트랜잭션이라
/// 중간에 죽어도 그 파일은 갱신 전 상태로 남고, 다음 갱신이 같은 자리부터 다시 한다.
pub(crate) async fn replace_session_turns(
    pool: &SqlitePool,
    file: &IndexedSessionFile,
    from_turn_no: u32,
    turns: &[SessionTurn],
) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM turn_fact WHERE turn_id IN (SELECT id FROM turn WHERE path = ?1 AND turn_no >= ?2)")
        .bind(&file.path)
        .bind(i64::from(from_turn_no))
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM turn_fts WHERE rowid IN (SELECT id FROM turn WHERE path = ?1 AND turn_no >= ?2)")
        .bind(&file.path)
        .bind(i64::from(from_turn_no))
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM turn WHERE path = ?1 AND turn_no >= ?2")
        .bind(&file.path)
        .bind(i64::from(from_turn_no))
        .execute(&mut *tx)
        .await?;
    for t in turns {
        let id: i64 = sqlx::query_scalar(
            "INSERT INTO turn (path, turn_no, ts_ms, answer_text, keyword_text) VALUES (?1, ?2, ?3, ?4, ?5) RETURNING id",
        )
        .bind(&file.path)
        .bind(i64::from(t.turn_no))
        .bind(t.ts_ms)
        .bind(&t.answer_text)
        .bind(&t.keyword_text)
        .fetch_one(&mut *tx)
        .await?;
        sqlx::query("INSERT INTO turn_fts (rowid, answer_tokens, keyword_tokens) VALUES (?1, ?2, ?3)")
            .bind(id)
            .bind(search_tokens(&t.answer_text).join(" "))
            .bind(search_tokens(&t.keyword_text).join(" "))
            .execute(&mut *tx)
            .await?;
    }
    sqlx::query(
        "INSERT INTO indexed_file (path, agent, session_id, project_dir, size, mtime_ms, last_turn_no, last_turn_offset, cwd, source_missing)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 0)
         ON CONFLICT(path) DO UPDATE SET agent = excluded.agent, session_id = excluded.session_id,
           project_dir = excluded.project_dir, size = excluded.size, mtime_ms = excluded.mtime_ms,
           last_turn_no = excluded.last_turn_no, last_turn_offset = excluded.last_turn_offset,
           cwd = COALESCE(excluded.cwd, indexed_file.cwd), source_missing = 0",
    )
    .bind(&file.path)
    .bind(session_agent_key(file.agent))
    .bind(&file.session_id)
    .bind(&file.project_dir)
    .bind(file.size as i64)
    .bind(file.mtime_ms)
    .bind(i64::from(file.last_turn_no))
    .bind(file.last_turn_offset as i64)
    .bind(&file.cwd)
    .execute(&mut *tx)
    .await?;
    tx.commit().await
}

/// 원본이 사라졌거나(1) 같은 경로가 다시 생겼다(0) — 행은 지우지 않는다.
pub(crate) async fn set_session_file_missing(pool: &SqlitePool, path: &str, missing: bool) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE indexed_file SET source_missing = ?2 WHERE path = ?1").bind(path).bind(missing).execute(pool).await?;
    Ok(())
}

const SESSION_HIT_COLUMNS: &str =
    "f.agent, f.session_id, f.project_dir, t.turn_no, t.ts_ms, t.answer_text, f.cwd, f.source_missing, t.importance, t.id";
/// `SESSION_HIT_COLUMNS` 뒤에 붙는 열의 위치.
const SESSION_HIT_NEXT_COLUMN: usize = 10;

/// `SESSION_HIT_COLUMNS` 순서의 행 → (턴 id, hit). 사실은 비어 있다 — `attach_session_turn_facts` 가 채운다. 모르는 agent 는 None
/// (이 판이 쓴 줄이 아니다).
fn session_hit_from_row(r: &sqlx::sqlite::SqliteRow) -> Result<Option<(i64, SessionSearchHit)>, sqlx::Error> {
    let agent: String = r.try_get(0)?;
    let Some(agent) = session_agent_from_key(&agent) else { return Ok(None) };
    let id: i64 = r.try_get(9)?;
    Ok(Some((id, SessionSearchHit {
        agent,
        session_id: r.try_get(1)?,
        project_dir: r.try_get(2)?,
        turn_no: r.try_get::<i64, _>(3)? as u32,
        ts_ms: r.try_get(4)?,
        answer_text: r.try_get(5)?,
        cwd: r.try_get(6)?,
        source_missing: r.try_get::<i64, _>(7)? != 0,
        match_snippet: None,
        importance: r.try_get::<Option<f64>, _>(8)?.map(|v| v as f32),
        facts: Vec::new(),
    })))
}

/// 턴들의 사실을 붙인다 — 한 번의 질의로(턴마다 묻지 않는다). 순서는 넣은 순서(rowid).
async fn attach_session_turn_facts(pool: &SqlitePool, hits: &mut [(i64, SessionSearchHit)]) -> Result<(), sqlx::Error> {
    if hits.is_empty() {
        return Ok(());
    }
    let ids_json = format!("[{}]", hits.iter().map(|(id, _)| id.to_string()).collect::<Vec<_>>().join(","));
    let rows: Vec<(i64, String, String)> =
        sqlx::query_as("SELECT turn_id, key, value FROM turn_fact WHERE turn_id IN (SELECT value FROM json_each(?1)) ORDER BY rowid")
            .bind(ids_json)
            .fetch_all(pool)
            .await?;
    let mut by_id: HashMap<i64, Vec<SessionFact>> = HashMap::new();
    for (id, key, value) in rows {
        by_id.entry(id).or_default().push(SessionFact { key, value });
    }
    for (id, hit) in hits.iter_mut() {
        hit.facts = by_id.remove(id).unwrap_or_default();
    }
    Ok(())
}

/// `fts_query` 는 열 필터까지 붙은 MATCH 식(`session_fts_match`). 순위는 bm25(작을수록 잘 맞는다). 둘째 값은 그 턴의
/// `keyword_text`(일치 스니펫용).
pub(crate) async fn query_session_turns(
    pool: &SqlitePool,
    fts_query: &str,
    limit: u32,
) -> Result<Vec<(SessionSearchHit, String)>, sqlx::Error> {
    let rows = sqlx::query(&format!(
        "SELECT {SESSION_HIT_COLUMNS}, t.keyword_text
         FROM turn_fts JOIN turn t ON t.id = turn_fts.rowid JOIN indexed_file f ON f.path = t.path
         WHERE turn_fts MATCH ?1 ORDER BY bm25(turn_fts) LIMIT ?2"
    ))
    .bind(fts_query)
    .bind(i64::from(limit))
    .fetch_all(pool)
    .await?;
    let (mut hits, mut keyword_texts) = (Vec::with_capacity(rows.len()), Vec::with_capacity(rows.len()));
    for r in rows {
        if let Some(hit) = session_hit_from_row(&r)? {
            hits.push(hit);
            keyword_texts.push(r.try_get::<String, _>(SESSION_HIT_NEXT_COLUMN)?);
        }
    }
    attach_session_turn_facts(pool, &mut hits).await?;
    Ok(hits.into_iter().map(|(_, h)| h).zip(keyword_texts).collect())
}

/// 턴 id 들 → hit, 준 순서 그대로(뜻 검색의 내적 순위).
pub(crate) async fn session_turn_hits(pool: &SqlitePool, ids: &[i64]) -> Result<Vec<SessionSearchHit>, sqlx::Error> {
    let ids_json = format!("[{}]", ids.iter().map(i64::to_string).collect::<Vec<_>>().join(","));
    let rows = sqlx::query(&format!(
        "SELECT {SESSION_HIT_COLUMNS} FROM turn t JOIN indexed_file f ON f.path = t.path
         WHERE t.id IN (SELECT value FROM json_each(?1))"
    ))
    .bind(ids_json)
    .fetch_all(pool)
    .await?;
    let mut hits = Vec::with_capacity(rows.len());
    for r in rows {
        if let Some(hit) = session_hit_from_row(&r)? {
            hits.push(hit);
        }
    }
    attach_session_turn_facts(pool, &mut hits).await?;
    let mut by_id: HashMap<i64, SessionSearchHit> = hits.into_iter().collect();
    Ok(ids.iter().filter_map(|id| by_id.remove(id)).collect())
}

// ── 임베딩(M2, §4.1) — `embedding` 은 L2 정규화한 f32 LE × 1024. `embed_model` 은 "이 모델로 처리했다" 표시다: 임베딩이 NULL 인데
//    embed_model 이 지금 모델이면 서버가 그 입력을 거절해 건너뛴 턴이다(영원히 다시 시도하지 않게). 모델이 바뀌면 다시 대상이 된다.

pub(crate) fn encode_session_embedding(v: &[f32]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_le_bytes()).collect()
}

pub(crate) fn decode_session_embedding(b: &[u8]) -> Vec<f32> {
    b.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect()
}

/// 아직 이 모델로 처리 안 한 턴 — 최신부터(`ts_ms` 없는 턴은 맨 뒤).
pub(crate) async fn session_embed_targets(pool: &SqlitePool, model_id: &str, limit: u32) -> Result<Vec<(i64, String)>, sqlx::Error> {
    sqlx::query_as("SELECT id, answer_text FROM turn WHERE embed_model IS NOT ?1 ORDER BY ts_ms DESC NULLS LAST, id DESC LIMIT ?2")
        .bind(model_id)
        .bind(i64::from(limit))
        .fetch_all(pool)
        .await
}

/// 묶음 하나를 한 트랜잭션으로(작게 — 그동안의 검색을 막지 않는다). None = 거절된 입력(건너뜀 표시). 그사이 증분 갱신이 턴을
/// 다시 만들었으면 옛 id 가 없어 아무 행도 안 바뀐다 — 새 행은 NULL 로 들어와 다음 묶음의 대상이 된다.
pub(crate) async fn store_session_embeddings(
    pool: &SqlitePool,
    model_id: &str,
    rows: &[(i64, Option<Vec<f32>>)],
) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    for (id, v) in rows {
        sqlx::query("UPDATE turn SET embedding = ?2, embed_model = ?3 WHERE id = ?1")
            .bind(id)
            .bind(v.as_deref().map(encode_session_embedding))
            .bind(model_id)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await
}

// ponytail: 질의마다 벡터 전부를 DB 에서 읽는다 — 2026-12-14 이 PC 1,899턴(7.8MB) 릴리스 빌드 실측: 읽기 34ms · 내적 1ms, 뜻 질의 전체
// p50 45ms(최대 63ms). 읽기가 턴 수에 비례하므로 연 1.7만 턴(70MB)이면 300ms 대가 된다 — 그 전에 (모델 id, 임베딩된 턴 수) 를 키로 한
// TTL 캐시(5분)로 메모리에 둔다(§4.3).
pub(crate) async fn session_embeddings(pool: &SqlitePool, model_id: &str) -> Result<Vec<(i64, Vec<f32>)>, sqlx::Error> {
    let rows: Vec<(i64, Vec<u8>)> =
        sqlx::query_as("SELECT id, embedding FROM turn WHERE embed_model = ?1 AND embedding IS NOT NULL").bind(model_id).fetch_all(pool).await?;
    Ok(rows.into_iter().map(|(id, b)| (id, decode_session_embedding(&b))).collect())
}

pub(crate) async fn clear_session_embeddings(pool: &SqlitePool) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE turn SET embedding = NULL, embed_model = NULL WHERE embed_model IS NOT NULL").execute(pool).await?;
    Ok(())
}

/// (임베딩이 있는 턴, 이 모델로 처리한 턴(건너뜀 포함), 전체 턴).
pub(crate) async fn session_embed_counts(pool: &SqlitePool, model_id: &str) -> Result<(u32, u32, u32), sqlx::Error> {
    let (embedded, processed, total): (i64, i64, i64) = sqlx::query_as(
        "SELECT count(*) FILTER (WHERE embed_model = ?1 AND embedding IS NOT NULL), count(*) FILTER (WHERE embed_model = ?1), count(*) FROM turn",
    )
    .bind(model_id)
    .fetch_one(pool)
    .await?;
    Ok((embedded as u32, processed as u32, total as u32))
}

// ── 세션 분석(§13) ──

/// 아직 이 판의 규칙으로 분석 안 한 턴 하나 — 최신부터(`ts_ms` 없는 턴은 맨 뒤).
pub(crate) async fn session_analysis_target(pool: &SqlitePool, version: i64) -> Result<Option<(i64, String)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, answer_text FROM turn WHERE analysis_version IS NOT ?1 ORDER BY ts_ms DESC NULLS LAST, id DESC LIMIT 1",
    )
    .bind(version)
    .fetch_optional(pool)
    .await
}

/// 턴 하나의 분석 결과를 한 트랜잭션으로 넣는다. None = 모델 답을 못 읽어 건너뛴다(중요도 없이 처리 표시만). 그사이 증분 갱신이 턴을
/// 다시 만들었으면 옛 id 가 없어 아무것도 쓰지 않는다 — 새 행은 다음 차례의 대상이 된다.
pub(crate) async fn store_session_analysis(
    pool: &SqlitePool,
    turn_id: i64,
    version: i64,
    analysis: Option<&SessionTurnAnalysis>,
) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    let updated = sqlx::query("UPDATE turn SET importance = ?2, analysis_version = ?3 WHERE id = ?1")
        .bind(turn_id)
        .bind(analysis.map(|a| f64::from(a.importance)))
        .bind(version)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    sqlx::query("DELETE FROM turn_fact WHERE turn_id = ?1").bind(turn_id).execute(&mut *tx).await?;
    if updated > 0 {
        for f in analysis.map_or(&[][..], |a| &a.facts[..]) {
            sqlx::query("INSERT INTO turn_fact (turn_id, key, value) VALUES (?1, ?2, ?3)")
                .bind(turn_id)
                .bind(&f.key)
                .bind(&f.value)
                .execute(&mut *tx)
                .await?;
        }
    }
    tx.commit().await
}

/// (이 판으로 분석한 턴(건너뜀 포함), 전체 턴).
pub(crate) async fn session_analysis_counts(pool: &SqlitePool, version: i64) -> Result<(u32, u32), sqlx::Error> {
    let (done, total): (i64, i64) =
        sqlx::query_as("SELECT count(*) FILTER (WHERE analysis_version = ?1), count(*) FROM turn").bind(version).fetch_one(pool).await?;
    Ok((done as u32, total as u32))
}

/// 사실 목록 — 작업 경로(cwd) 안에서 같은 키는 가장 나중 턴의 값이 지금 값이고 앞의 것은 `superseded` 다. `needle` 은 키 · 값의
/// 부분 문자열(대소문자 무시, ASCII 만). 최신 순.
// ponytail: 키가 글자 그대로 같을 때만 대체로 본다 — 모델이 같은 것을 다른 키로 부르면 둘 다 "지금 값"으로 남는다. 문제 되면 키를
// 임베딩해 가까운 키끼리 묶는다.
pub(crate) async fn query_session_facts(
    pool: &SqlitePool,
    needle: Option<&str>,
    include_superseded: bool,
    limit: u32,
) -> Result<Vec<SessionFactRow>, sqlx::Error> {
    let pattern = needle.map(|n| format!("%{}%", n.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_")));
    let rows = sqlx::query(
        "SELECT * FROM (
           SELECT fa.key, fa.value, t.ts_ms, f.cwd, f.agent, f.session_id, t.turn_no, t.importance, f.source_missing,
                  ROW_NUMBER() OVER (PARTITION BY COALESCE(f.cwd, ''), lower(fa.key) ORDER BY t.ts_ms DESC NULLS LAST, t.id DESC) AS rank
           FROM turn_fact fa JOIN turn t ON t.id = fa.turn_id JOIN indexed_file f ON f.path = t.path
         )
         WHERE (?1 OR rank = 1) AND (?2 IS NULL OR key LIKE ?2 ESCAPE '\\' OR value LIKE ?2 ESCAPE '\\')
         ORDER BY ts_ms DESC NULLS LAST LIMIT ?3",
    )
    .bind(include_superseded)
    .bind(pattern)
    .bind(i64::from(limit))
    .fetch_all(pool)
    .await?;
    let mut out = Vec::with_capacity(rows.len());
    for r in rows {
        let agent: String = r.try_get(4)?;
        let Some(agent) = session_agent_from_key(&agent) else { continue };
        out.push(SessionFactRow {
            key: r.try_get(0)?,
            value: r.try_get(1)?,
            ts_ms: r.try_get(2)?,
            cwd: r.try_get(3)?,
            agent,
            session_id: r.try_get(5)?,
            turn_no: r.try_get::<i64, _>(6)? as u32,
            importance: r.try_get::<Option<f64>, _>(7)?.map(|v| v as f32),
            source_missing: r.try_get::<i64, _>(8)? != 0,
            superseded: r.try_get::<i64, _>(9)? != 1,
        });
    }
    Ok(out)
}

/// (턴 수, 파일 수, DB 바이트). 바이트는 페이지 수 × 페이지 크기 — WAL 에 아직 남은 몫은 빠진다.
pub(crate) async fn session_index_counts(pool: &SqlitePool) -> Result<(u32, u32, u64), sqlx::Error> {
    let turns: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM turn").fetch_one(pool).await?;
    let files: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM indexed_file").fetch_one(pool).await?;
    let pages: i64 = sqlx::query_scalar("PRAGMA page_count").fetch_one(pool).await?;
    let page_size: i64 = sqlx::query_scalar("PRAGMA page_size").fetch_one(pool).await?;
    Ok((turns as u32, files as u32, (pages * page_size) as u64))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 번들 SQLite(libsqlite3-sys 0.30.1)에 FTS5 와 contentless_delete 가 있는가 — 없으면 설계가 바뀐다(§4.1).
    #[tokio::test]
    async fn session_search_bundled_sqlite_has_fts5_contentless_delete() {
        let dir = tempfile::tempdir().unwrap();
        let pool = open_session_index_db(&dir.path().join("s.db")).await.expect("스키마 생성(FTS5·contentless_delete)");
        let version: String = sqlx::query_scalar("SELECT sqlite_version()").fetch_one(&pool).await.unwrap();
        println!("sqlite_version={version}");
        for (id, tokens) in [(1i64, "try_clone try clone"), (2, "서식 식을")] {
            sqlx::query("INSERT INTO turn_fts (rowid, answer_tokens, keyword_tokens) VALUES (?1, '', ?2)")
                .bind(id)
                .bind(tokens)
                .execute(&pool)
                .await
                .unwrap();
        }
        let hit = |q: &'static str| {
            let pool = pool.clone();
            async move {
                sqlx::query_scalar::<_, i64>("SELECT rowid FROM turn_fts WHERE turn_fts MATCH ?1")
                    .bind(q)
                    .fetch_all(&pool)
                    .await
                    .unwrap()
            }
        };
        assert_eq!(hit(r#""try_clone""#).await, [1], "`_` 가 토큰 글자여야 통째로 찾힌다");
        assert_eq!(hit(r#""서식""#).await, [2]);
        sqlx::query("DELETE FROM turn_fts WHERE rowid = 1").execute(&pool).await.expect("contentless_delete=1 이면 rowid 로 지운다");
        assert!(hit(r#""clone""#).await.is_empty());
        let version_now: i64 = sqlx::query_scalar("PRAGMA user_version").fetch_one(&pool).await.unwrap();
        assert_eq!(version_now, SESSION_INDEX_SCHEMA_VERSION);
    }

    /// 5 판 DB 는 버리지 않고 열만 더한다 — 원본이 지워진 턴이 남아 있어야 한다.
    #[tokio::test]
    async fn session_search_schema_v5_migrates_in_place() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.db");
        {
            let opts = SqliteConnectOptions::new().filename(&path).create_if_missing(true);
            let pool = SqlitePoolOptions::new().max_connections(1).connect_with(opts).await.unwrap();
            sqlx::query(
                "CREATE TABLE turn (id INTEGER PRIMARY KEY, path TEXT NOT NULL, turn_no INTEGER NOT NULL, ts_ms INTEGER,
                   answer_text TEXT NOT NULL, keyword_text TEXT NOT NULL, embedding BLOB, embed_model TEXT, UNIQUE(path, turn_no))",
            )
            .execute(&pool)
            .await
            .unwrap();
            sqlx::query("INSERT INTO turn (path, turn_no, answer_text, keyword_text) VALUES ('gone', 0, 'kept', 'kept')").execute(&pool).await.unwrap();
            sqlx::query("PRAGMA user_version = 5").execute(&pool).await.unwrap();
            pool.close().await;
        }
        let pool = open_session_index_db(&path).await.unwrap();
        let kept: Vec<(String, Option<f64>, Option<i64>)> =
            sqlx::query_as("SELECT answer_text, importance, analysis_version FROM turn").fetch_all(&pool).await.unwrap();
        assert_eq!(kept, [("kept".to_string(), None, None)]);
        sqlx::query("INSERT INTO turn_fact (turn_id, key, value) VALUES (1, 'k', 'v')").execute(&pool).await.unwrap();
        let version: i64 = sqlx::query_scalar("PRAGMA user_version").fetch_one(&pool).await.unwrap();
        assert_eq!(version, SESSION_INDEX_SCHEMA_VERSION);
    }

    #[tokio::test]
    async fn session_search_schema_version_mismatch_rebuilds() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.db");
        let pool = open_session_index_db(&path).await.unwrap();
        sqlx::query("INSERT INTO turn (path, turn_no, answer_text, keyword_text) VALUES ('p', 0, 'x', 'x')").execute(&pool).await.unwrap();
        sqlx::query("PRAGMA user_version = 999").execute(&pool).await.unwrap();
        pool.close().await;
        let pool = open_session_index_db(&path).await.unwrap();
        assert_eq!(session_index_counts(&pool).await.unwrap().0, 0, "판이 다르면 버리고 다시 만든다");
        let pool2 = open_session_index_db(&path).await.unwrap();
        sqlx::query("INSERT INTO turn (path, turn_no, answer_text, keyword_text) VALUES ('p', 0, 'x', 'x')").execute(&pool2).await.unwrap();
        drop(pool2);
        assert_eq!(session_index_counts(&open_session_index_db(&path).await.unwrap()).await.unwrap().0, 1, "같은 판이면 그대로");
    }
}
