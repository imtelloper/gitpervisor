//! 세션 검색 색인 — `app_local_data_dir/session-search.db`(SQLite, DOCS/session-search-design.md §4.1). 앱 내부 전용이라
//! db.rs 의 사용자 DB 풀과 섞지 않는다. 지워도 세션 파일에서 다시 만드는 파생 데이터라 스키마 판이 바뀌면 통째로 버린다.

use std::collections::HashMap;
use std::path::Path;

use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePool, SqlitePoolOptions, SqliteSynchronous};
use sqlx::Row;

use super::search_tokens::search_tokens;
use super::turns::SessionTurn;
use super::SessionSearchHit;
use crate::claude_resume::SessionAgent;

/// 바꾸면 다음 실행에서 색인을 버리고 다시 만든다(`PRAGMA user_version`). 스키마뿐 아니라 턴 추출 규칙(`turns.rs`)이 바뀔 때도 올린다 —
/// 안 바뀐 파일은 다시 읽지 않으므로 옛 규칙으로 만든 행이 남는다.
const SESSION_INDEX_SCHEMA_VERSION: i64 = 4;

/// `turn_fts` 의 두 열에는 `search_tokens` 로 이미 자른 토큰을 공백으로 이어 넣는다 — `answer_tokens` 는 `answer_text`(자연어
/// 질의), `keyword_tokens` 는 `keyword_text`(식별자 질의, §5). 한 열에 다 넣으면 자연어 순위가 묽어진다(§2.1).
/// unicode61 은 `_` 를 구분자로 보므로 tokenchars 로 붙여 둔다 — 안 그러면 `try_clone` 이 try · clone 구절 검색이 돼 통째 토큰의 정확 일치가 사라진다.
const SESSION_INDEX_SCHEMA: &[&str] = &[
    "DROP TABLE IF EXISTS turn_fts",
    "DROP TABLE IF EXISTS turn",
    "DROP TABLE IF EXISTS indexed_file",
    "CREATE TABLE indexed_file (path TEXT PRIMARY KEY, agent TEXT NOT NULL, session_id TEXT NOT NULL, project_dir TEXT NOT NULL,
       size INTEGER NOT NULL, mtime_ms INTEGER NOT NULL, last_turn_no INTEGER NOT NULL, last_turn_offset INTEGER NOT NULL)",
    // ponytail: 원문 그대로 저장(2026-12-14 이 기계 133개 파일·1,876턴에 20MB, DB 전체 39MB) — 커지면 압축하거나 원본 jsonl 에서 다시 뽑는다
    "CREATE TABLE turn (id INTEGER PRIMARY KEY, path TEXT NOT NULL, turn_no INTEGER NOT NULL, ts_ms INTEGER,
       answer_text TEXT NOT NULL, keyword_text TEXT NOT NULL, embedding BLOB, embed_model TEXT, UNIQUE(path, turn_no))",
    "CREATE VIRTUAL TABLE turn_fts USING fts5(answer_tokens, keyword_tokens, content='', contentless_delete=1,
       tokenize=\"unicode61 remove_diacritics 0 tokenchars '_'\")",
];

pub(crate) async fn open_session_index_db(path: &Path) -> Result<SqlitePool, sqlx::Error> {
    let opts = SqliteConnectOptions::new()
        .filename(path)
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal)
        .synchronous(SqliteSynchronous::Normal);
    let pool = SqlitePoolOptions::new().max_connections(4).connect_with(opts).await?;
    let version: i64 = sqlx::query_scalar("PRAGMA user_version").fetch_one(&pool).await?;
    if version != SESSION_INDEX_SCHEMA_VERSION {
        let mut tx = pool.begin().await?;
        for stmt in SESSION_INDEX_SCHEMA {
            sqlx::query(stmt).execute(&mut *tx).await?;
        }
        sqlx::query(&format!("PRAGMA user_version = {SESSION_INDEX_SCHEMA_VERSION}")).execute(&mut *tx).await?;
        tx.commit().await?;
    }
    Ok(pool)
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
}

pub(crate) async fn indexed_session_files(pool: &SqlitePool) -> Result<HashMap<String, IndexedSessionFile>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT path, agent, session_id, project_dir, size, mtime_ms, last_turn_no, last_turn_offset FROM indexed_file",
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
        "INSERT INTO indexed_file (path, agent, session_id, project_dir, size, mtime_ms, last_turn_no, last_turn_offset)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
         ON CONFLICT(path) DO UPDATE SET agent = excluded.agent, session_id = excluded.session_id,
           project_dir = excluded.project_dir, size = excluded.size, mtime_ms = excluded.mtime_ms,
           last_turn_no = excluded.last_turn_no, last_turn_offset = excluded.last_turn_offset",
    )
    .bind(&file.path)
    .bind(session_agent_key(file.agent))
    .bind(&file.session_id)
    .bind(&file.project_dir)
    .bind(file.size as i64)
    .bind(file.mtime_ms)
    .bind(i64::from(file.last_turn_no))
    .bind(file.last_turn_offset as i64)
    .execute(&mut *tx)
    .await?;
    tx.commit().await
}

/// 디스크에서 사라진 파일의 행을 전부 지운다.
pub(crate) async fn remove_session_file(pool: &SqlitePool, path: &str) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM turn_fts WHERE rowid IN (SELECT id FROM turn WHERE path = ?1)").bind(path).execute(&mut *tx).await?;
    sqlx::query("DELETE FROM turn WHERE path = ?1").bind(path).execute(&mut *tx).await?;
    sqlx::query("DELETE FROM indexed_file WHERE path = ?1").bind(path).execute(&mut *tx).await?;
    tx.commit().await
}

/// `fts_query` 는 열 필터까지 붙은 MATCH 식(`session_fts_match`). 순위는 bm25(작을수록 잘 맞는다). 둘째 값은 그 턴의
/// `keyword_text`(일치 스니펫용).
pub(crate) async fn query_session_turns(
    pool: &SqlitePool,
    fts_query: &str,
    limit: u32,
) -> Result<Vec<(SessionSearchHit, String)>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT f.agent, f.session_id, f.project_dir, t.turn_no, t.ts_ms, t.answer_text, t.keyword_text
         FROM turn_fts JOIN turn t ON t.id = turn_fts.rowid JOIN indexed_file f ON f.path = t.path
         WHERE turn_fts MATCH ?1 ORDER BY bm25(turn_fts) LIMIT ?2",
    )
    .bind(fts_query)
    .bind(i64::from(limit))
    .fetch_all(pool)
    .await?;
    let mut hits = Vec::with_capacity(rows.len());
    for r in rows {
        let agent: String = r.try_get(0)?;
        let Some(agent) = session_agent_from_key(&agent) else { continue };
        let hit = SessionSearchHit {
            agent,
            session_id: r.try_get(1)?,
            project_dir: r.try_get(2)?,
            turn_no: r.try_get::<i64, _>(3)? as u32,
            ts_ms: r.try_get(4)?,
            answer_text: r.try_get(5)?,
            match_snippet: None,
        };
        hits.push((hit, r.try_get(6)?));
    }
    Ok(hits)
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
