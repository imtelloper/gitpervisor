//! 세션 내용 검색 M1(키워드) — 지난 Claude Code·Codex 세션의 턴을 SQLite FTS5 에 색인하고 세션 기록 창이 질의한다
//! (DOCS/session-search-design.md). 모델·임베딩(M2)·MCP 도구(M3)는 아직 없다.
//!
//! 갱신은 질의가 깨운다(기다리지 않는다) — 첫 색인은 백그라운드로 최신 파일부터 돌고, 검색은 그때까지 들어간 것으로 답하며
//! 진행률을 같이 돌려준다. 세션 파일은 뒤에 붙기만 하므로 파일마다 마지막 턴의 시작 위치부터 다시 읽는다 — 마지막 턴은
//! 진행 중일 수 있어 매번 다시 만든다.

mod index_db;
mod search_tokens;
mod turns;

use std::collections::HashSet;
use std::io::{Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::Serialize;
use sqlx::SqlitePool;
use tauri::{AppHandle, Manager};

use crate::claude_resume::SessionAgent;
use crate::claude_sessions::find_transcripts;
use crate::claude_usage::claude_config_dir;
use crate::codex_sessions;
use crate::error::{ErrorCode, IpcError};
use crate::i18n::text_tools;
use index_db::IndexedSessionFile;
use search_tokens::search_fts_query;
use turns::SessionTurn;

const SESSION_SEARCH_DEFAULT_LIMIT: u32 = 50;
const SESSION_SEARCH_MAX_LIMIT: u32 = 200;

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionSearchHit {
    pub agent: SessionAgent,
    pub session_id: String,
    pub project_dir: String,
    pub turn_no: u32,
    pub ts_ms: Option<i64>,
    pub answer_text: String,
    /// 식별자 길에서 왜 걸렸는지 — `keyword_text` 안 질의 식별자 앞뒤 100자. `answer_text` 에 없는 일치를 보여 준다.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub match_snippet: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionSearchIndexing {
    pub done: u32,
    pub total: u32,
}

/// 어느 길로 찾았나(§5). 식별자 질의는 통째 토큰 AND(좁은 본문 → 넓은 본문) 뒤 넓은 본문 OR, 그 밖은 좁은 본문 OR — 단계는
/// `session_fts_match`. M2 가 벡터 길을 더한다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SessionSearchRoute {
    Identifier,
    Keyword,
}

impl SessionSearchRoute {
    fn of_query(query: &str) -> Self {
        if search_tokens::is_identifier_query(query) {
            Self::Identifier
        } else {
            Self::Keyword
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionSearchResult {
    pub hits: Vec<SessionSearchHit>,
    pub route: SessionSearchRoute,
    /// 색인 갱신이 도는 중이면 진행률(파일 수), 아니면 null.
    pub indexing: Option<SessionSearchIndexing>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionSearchStatus {
    pub turns: u32,
    pub files: u32,
    pub indexing: bool,
    pub db_bytes: u64,
}

/// 회차가 끝난 뒤 이 안에 온 질의는 파일을 다시 나열하지 않는다. 살아 있는 세션 파일은 계속 자라므로, 없으면 화면이 열려 있는
/// 내내(색인 중 2초 폴링) 다시 색인한다.
const SESSION_SYNC_MIN_INTERVAL: Duration = Duration::from_secs(15);

pub(crate) struct SessionIndex {
    pool: SqlitePool,
    /// 에러 메시지의 대상.
    db_path: String,
    running: AtomicBool,
    done: AtomicU32,
    /// 이 회차가 처리할(바뀐) 파일 수.
    total: AtomicU32,
    last_sync_end: Mutex<Option<Instant>>,
    /// 테스트가 줄이거나 늘린다(실제로 기다리지 않게).
    min_interval: Duration,
}

/// 갱신이 도는 동안 쥐는 표 — 놓으면(패닉 포함) 다음 갱신이 시작할 수 있고, 끝난 시각이 남는다.
struct SessionSyncRunning<'a>(&'a SessionIndex);

impl Drop for SessionSyncRunning<'_> {
    fn drop(&mut self) {
        *self.0.last_sync_end.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
        self.0.running.store(false, Ordering::SeqCst);
    }
}

/// 처리할 회차 — 바뀐 파일과 각각 다시 읽기 시작할 (턴 번호, 바이트 위치).
struct SessionSyncJob<'a> {
    _running: SessionSyncRunning<'a>,
    files: Vec<(SessionFile, u32, u64)>,
}

impl SessionIndex {
    fn new(pool: SqlitePool, db_path: &Path) -> Self {
        Self {
            pool,
            db_path: db_path.display().to_string(),
            running: AtomicBool::new(false),
            done: AtomicU32::new(0),
            total: AtomicU32::new(0),
            last_sync_end: Mutex::new(None),
            min_interval: SESSION_SYNC_MIN_INTERVAL,
        }
    }

    /// 동시에 한 번만 — 이미 돌고 있으면 None(그 회차가 끝까지 한다).
    fn try_begin_sync(&self) -> Option<SessionSyncRunning<'_>> {
        self.running.compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst).ok()?;
        self.done.store(0, Ordering::SeqCst);
        self.total.store(0, Ordering::SeqCst);
        Some(SessionSyncRunning(self))
    }

    fn synced_recently(&self) -> bool {
        self.last_sync_end.lock().unwrap_or_else(|e| e.into_inner()).is_some_and(|t| t.elapsed() < self.min_interval)
    }

    fn db_error(&self, e: sqlx::Error) -> IpcError {
        IpcError::new(ErrorCode::Io, text_tools::session_search_db_failed(&self.db_path, &e))
    }

    /// 바뀐 파일을 처리하는 중일 때만 Some. 나열 중(total 0, 수 ms)은 None — "0/0" 을 보이지 않는다.
    fn indexing(&self) -> Option<SessionSearchIndexing> {
        let total = self.total.load(Ordering::SeqCst);
        (self.running.load(Ordering::SeqCst) && total > 0)
            .then(|| SessionSearchIndexing { done: self.done.load(Ordering::SeqCst), total })
    }
}

/// 색인 대상 파일 하나.
struct SessionFile {
    path: PathBuf,
    /// DB 키(`indexed_file.path`).
    key: String,
    agent: SessionAgent,
    session_id: String,
    project_dir: String,
    size: u64,
    mtime_ms: i64,
}

fn system_time_ms(t: std::time::SystemTime) -> i64 {
    chrono::DateTime::<chrono::Utc>::from(t).timestamp_millis()
}

/// Claude = `projects/<폴더>/<uuid>.jsonl` 최상위만(서브에이전트 폴더 제외), Codex = 대화형 최상위 스레드만 — 세션 기록 창과 같은
/// 범위다. 최신(mtime) 순.
fn list_session_files(claude_projects_root: Option<&Path>, codex_home: Option<&Path>) -> Result<Vec<SessionFile>, IpcError> {
    let mut files = Vec::new();
    if let Some(root) = claude_projects_root {
        for t in find_transcripts(root)? {
            files.push(SessionFile {
                key: t.path.to_string_lossy().into_owned(),
                path: t.path,
                agent: SessionAgent::Claude,
                session_id: t.id,
                project_dir: t.project_dir,
                size: t.size,
                mtime_ms: system_time_ms(t.modified),
            });
        }
    }
    if let Some(home) = codex_home {
        for r in codex_sessions::list_rollouts(home) {
            if !codex_sessions::meta_cached(&r.path).is_some_and(|m| m.interactive_root && m.id == r.id) {
                continue;
            }
            files.push(SessionFile {
                key: r.path.to_string_lossy().into_owned(),
                path: r.path,
                agent: SessionAgent::Codex,
                session_id: r.id,
                project_dir: String::new(),
                size: r.size,
                mtime_ms: r.mtime_ms,
            });
        }
    }
    files.sort_by(|a, b| b.mtime_ms.cmp(&a.mtime_ms));
    Ok(files)
}

fn read_session_turns(path: &Path, agent: SessionAgent, offset: u64, first_turn_no: u32) -> std::io::Result<Vec<SessionTurn>> {
    let mut f = std::fs::File::open(path)?;
    f.seek(SeekFrom::Start(offset))?;
    match agent {
        SessionAgent::Claude => turns::claude_turns(f, offset, first_turn_no),
        SessionAgent::Codex => turns::codex_turns(f, offset, first_turn_no),
    }
}

fn join_error(e: tokio::task::JoinError) -> IpcError {
    IpcError::new(ErrorCode::Io, text_tools::agent_sessions_scan_failed(&e))
}

/// 회차를 연다 — 파일을 나열·stat 해 `indexed_file` 과 대조하고(이 기계 133개에 10ms 대), 사라진 파일의 행은 여기서 지운다.
/// 이미 도는 중이거나 직전 회차가 `min_interval` 안에 끝났거나 바뀐 파일이 없으면 None. 루트는 인자로 받는다 — 테스트가 임시
/// 폴더로 돌린다.
async fn begin_session_sync<'a>(
    index: &'a SessionIndex,
    claude_projects_root: Option<&Path>,
    codex_home: Option<&Path>,
) -> Result<Option<SessionSyncJob<'a>>, IpcError> {
    if index.synced_recently() {
        return Ok(None);
    }
    let Some(running) = index.try_begin_sync() else { return Ok(None) };
    let (claude_root, codex) = (claude_projects_root.map(Path::to_path_buf), codex_home.map(Path::to_path_buf));
    let files = tokio::task::spawn_blocking(move || list_session_files(claude_root.as_deref(), codex.as_deref()))
        .await
        .map_err(join_error)??;
    let known = index_db::indexed_session_files(&index.pool).await.map_err(|e| index.db_error(e))?;

    let live: HashSet<&str> = files.iter().map(|f| f.key.as_str()).collect();
    for gone in known.keys().filter(|k| !live.contains(k.as_str())) {
        index_db::remove_session_file(&index.pool, gone).await.map_err(|e| index.db_error(e))?;
    }

    let changed: Vec<(SessionFile, u32, u64)> = files
        .into_iter()
        .filter_map(|f| {
            let prev = known.get(&f.key);
            if prev.is_some_and(|p| p.size == f.size && p.mtime_ms == f.mtime_ms) {
                return None;
            }
            // 줄었으면 파일이 갈렸다 — 처음부터(turn_no >= 0 = 그 파일의 행 전부를 지운다).
            let (from_no, from_offset) = match prev {
                Some(p) if f.size >= p.size => (p.last_turn_no, p.last_turn_offset),
                _ => (0, 0),
            };
            Some((f, from_no, from_offset))
        })
        .collect();
    if changed.is_empty() {
        return Ok(None);
    }
    index.total.store(changed.len() as u32, Ordering::SeqCst);
    Ok(Some(SessionSyncJob { _running: running, files: changed }))
}

/// 회차의 바뀐 파일을 최신 순으로 다시 읽어 넣는다. 끝나면(실패해도) 표가 풀리고 끝난 시각이 남는다.
async fn run_session_sync(index: &SessionIndex, job: SessionSyncJob<'_>) -> Result<(), IpcError> {
    for (f, from_no, from_offset) in &job.files {
        let (path, agent, from_no, from_offset) = (f.path.clone(), f.agent, *from_no, *from_offset);
        let read = tokio::task::spawn_blocking(move || read_session_turns(&path, agent, from_offset, from_no)).await.map_err(join_error)?;
        let turns = match read {
            Ok(t) => t,
            Err(e) => {
                // 쓰는 중 잠김·권한 — 이 파일만 건너뛰고 DB 를 그대로 둬 다음 갱신이 다시 읽는다.
                log::warn!("[session-search] {} 읽기 실패: {e}", f.path.display());
                index.done.fetch_add(1, Ordering::SeqCst);
                continue;
            }
        };
        let (last_turn_no, last_turn_offset) = turns.last().map_or((from_no, from_offset), |t| (t.turn_no, t.start_offset));
        let row = IndexedSessionFile {
            path: f.key.clone(),
            agent: f.agent,
            session_id: f.session_id.clone(),
            project_dir: f.project_dir.clone(),
            size: f.size,
            mtime_ms: f.mtime_ms,
            last_turn_no,
            last_turn_offset,
        };
        index_db::replace_session_turns(&index.pool, &row, from_no, &turns).await.map_err(|e| index.db_error(e))?;
        index.done.fetch_add(1, Ordering::SeqCst);
    }
    Ok(())
}

static SESSION_INDEX: tokio::sync::OnceCell<SessionIndex> = tokio::sync::OnceCell::const_new();

async fn session_index(app: &AppHandle) -> Result<&'static SessionIndex, IpcError> {
    SESSION_INDEX
        .get_or_try_init(|| async {
            let debug_dir = session_index_debug_dir(cfg!(debug_assertions), std::env::var_os("GPV_DATA_DIR"));
            let dir = match debug_dir {
                Some(d) => d,
                None => app
                    .path()
                    .app_local_data_dir()
                    .map_err(|e| IpcError::new(ErrorCode::NotFound, text_tools::session_search_db_open_failed("app_local_data_dir", &e)))?,
            };
            let path = dir.join("session-search.db");
            let open_err = |e: &dyn std::fmt::Display| {
                IpcError::new(ErrorCode::Io, text_tools::session_search_db_open_failed(&path.display().to_string(), e))
            };
            std::fs::create_dir_all(&dir).map_err(|e| open_err(&e))?;
            let pool = index_db::open_session_index_db(&path).await.map_err(|e| open_err(&e))?;
            Ok(SessionIndex::new(pool, &path))
        })
        .await
}

/// 디버그 빌드의 e2e 샤드 앱(`GPV_DATA_DIR`)은 그 폴더에 둔다 — `app_local_data_dir()` 은 identifier 에서만 나와 샤드끼리 같은 DB 를
/// 쓰게 된다(`state::data_root` 와 같은 이유). 릴리스 빌드는 환경변수로 위치를 바꾸지 못한다.
fn session_index_debug_dir(debug_build: bool, gpv_data_dir: Option<std::ffi::OsString>) -> Option<PathBuf> {
    gpv_data_dir.filter(|d| debug_build && !d.is_empty()).map(PathBuf::from)
}

/// 바뀐 파일을 구해(수 ms) 있으면 처리를 백그라운드로 넘긴다 — 응답은 그 회차의 진행률을 싣는다. 실패는 로그로 남기고 지금
/// 색인으로 답한다(검색 자체를 막지 않는다).
async fn refresh_session_index(index: &'static SessionIndex) {
    let claude_root = claude_config_dir().map(|d| d.join("projects"));
    let codex_home = codex_sessions::codex_home();
    match begin_session_sync(index, claude_root.as_deref(), codex_home.as_deref()).await {
        Ok(Some(job)) => {
            tauri::async_runtime::spawn(async move {
                if let Err(e) = run_session_sync(index, job).await {
                    log::warn!("[session-search] 색인 갱신 실패: {e}");
                }
            });
        }
        Ok(None) => {}
        Err(e) => log::warn!("[session-search] 색인 대상 나열 실패: {e}"),
    }
}

#[tauri::command(async)]
pub async fn session_search_query(app: AppHandle, query: String, limit: Option<u32>) -> Result<SessionSearchResult, IpcError> {
    let index = session_index(&app).await?;
    refresh_session_index(index).await;
    query_session_index(index, &query, limit.unwrap_or(SESSION_SEARCH_DEFAULT_LIMIT)).await
}

/// 질의 → (길, 열 필터를 붙인 MATCH 식들 — 앞 식의 결과부터 채운다). 토큰이 없으면 식이 없다(검색하지 않는다).
/// 식별자 길은 (통째 토큰이 둘 이상이면) ⓪ 구 일치(좁은 본문 → 넓은 본문 — `os error 112` 가 그 순서로 붙은 턴) → ① 좁은 본문의
/// 통째 토큰 AND(프롬프트·최종 답이 그 식별자를 말한 턴) → ② 넓은 본문 AND(도구 입력에 스친 턴) → ③ 넓은 본문 OR. OR 만이면 흔한
/// 낱말 하나(`112`)를 여러 번 가진 무관한 턴이 bm25 로 앞선다. 자연어 길은 좁은 본문 OR 하나.
fn session_fts_match(query: &str) -> (SessionSearchRoute, Vec<String>) {
    let route = SessionSearchRoute::of_query(query);
    let column = |col: &str, e: String| format!("{col} : ({e})");
    let exprs = match route {
        SessionSearchRoute::Identifier => {
            let whole = search_tokens::identifier_whole_tokens(query);
            // 색인은 조각 토큰을 통째 토큰 바로 뒤에 넣는다(`try_clone foo` → `try_clone try clone foo`) — 그런 질의는 구 단계에서
            // 인접이 깨져 안 걸리고 AND 단계가 받는다.
            let phrase = (whole.len() >= 2).then(|| format!("\"{}\"", whole.join(" ")));
            let and = search_tokens::fts_join(&whole, " AND ");
            phrase
                .iter()
                .map(|e| column("answer_tokens", e.clone()))
                .chain(phrase.iter().map(|e| column("keyword_tokens", e.clone())))
                .chain(and.iter().map(|e| column("answer_tokens", e.clone())))
                .chain(and.iter().map(|e| column("keyword_tokens", e.clone())))
                .chain(search_fts_query(query).map(|e| column("keyword_tokens", e)))
                .collect()
        }
        SessionSearchRoute::Keyword => search_fts_query(query).map(|e| column("answer_tokens", e)).into_iter().collect(),
    };
    (route, exprs)
}

async fn query_session_index(index: &SessionIndex, query: &str, limit: u32) -> Result<SessionSearchResult, IpcError> {
    let limit = limit.clamp(1, SESSION_SEARCH_MAX_LIMIT);
    let (route, exprs) = session_fts_match(query);
    let mut rows: Vec<(SessionSearchHit, String)> = Vec::new();
    for fts in exprs {
        if rows.len() >= limit as usize {
            break;
        }
        // 뒤 식은 앞 식의 결과를 (거의) 품는다 — limit 만큼 받아 이미 든 턴을 빼면 남은 자리를 채우기에 넉넉하다.
        let more = index_db::query_session_turns(&index.pool, &fts, limit).await.map_err(|e| index.db_error(e))?;
        let fresh: Vec<_> = more.into_iter().filter(|(h, _)| !rows.iter().any(|(r, _)| r == h)).collect();
        rows.extend(fresh.into_iter().take(limit as usize - rows.len()));
    }
    let tokens = match route {
        SessionSearchRoute::Identifier => search_tokens::identifier_whole_tokens(query),
        SessionSearchRoute::Keyword => Vec::new(),
    };
    let hits = rows
        .into_iter()
        .map(|(mut hit, keyword_text)| {
            hit.match_snippet = (!tokens.is_empty()).then(|| search_tokens::match_snippet(&keyword_text, query, &tokens)).flatten();
            hit
        })
        .collect();
    Ok(SessionSearchResult { hits, route, indexing: index.indexing() })
}

#[tauri::command(async)]
pub async fn session_search_status(app: AppHandle) -> Result<SessionSearchStatus, IpcError> {
    let index = session_index(&app).await?;
    let (turns, files, db_bytes) = index_db::session_index_counts(&index.pool).await.map_err(|e| index.db_error(e))?;
    // 질의 응답의 indexing 과 같은 뜻 — 회차가 도는 중인가.
    Ok(SessionSearchStatus { turns, files, indexing: index.running.load(Ordering::SeqCst), db_bytes })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    const A: &str = "11111111-1111-4111-8111-111111111111";
    const B: &str = "22222222-2222-4222-8222-222222222222";

    fn prompt(text: &str) -> Value {
        json!({"type": "user", "isSidechain": false, "turnOrigin": "human", "timestamp": "2026-12-01T00:01:00.000Z",
            "message": {"role": "user", "content": text}})
    }

    fn reply(text: &str) -> Value {
        json!({"type": "assistant", "isSidechain": false, "message": {"model": "m", "role": "assistant", "content": [{"type": "text", "text": text}]}})
    }

    fn write_lines(path: &Path, lines: &[Value], append: bool) {
        use std::io::Write;
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut f = std::fs::OpenOptions::new().create(true).write(true).append(append).truncate(!append).open(path).unwrap();
        for l in lines {
            writeln!(f, "{l}").unwrap();
        }
    }

    /// 회차 간격 없이(매번 나열) — 간격 자체는 따로 시험한다.
    async fn test_index(dir: &Path) -> SessionIndex {
        let db = dir.join("s.db");
        let mut index = SessionIndex::new(index_db::open_session_index_db(&db).await.unwrap(), &db);
        index.min_interval = Duration::ZERO;
        index
    }

    async fn sync(index: &SessionIndex, root: &Path) {
        if let Some(job) = begin_session_sync(index, Some(root), None).await.unwrap() {
            run_session_sync(index, job).await.unwrap();
        }
    }

    async fn search(index: &SessionIndex, q: &str) -> Vec<SessionSearchHit> {
        query_session_index(index, q, 50).await.unwrap().hits
    }

    async fn turn_rows(index: &SessionIndex) -> Vec<(i64, i64, String)> {
        sqlx::query_as("SELECT id, turn_no, answer_text FROM turn ORDER BY path, turn_no").fetch_all(&index.pool).await.unwrap()
    }

    #[tokio::test]
    async fn session_search_index_appends_rebuilds_and_forgets_files() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("projects");
        let file = root.join("F--repo").join(format!("{A}.jsonl"));
        let index = test_index(dir.path()).await;

        write_lines(&file, &[prompt("서식 깨짐을 고쳐줘"), reply("socket.try_clone 으로 고쳤습니다"), prompt("둘째 질문"), reply("둘째 답")], false);
        // 하위 폴더의 jsonl(서브에이전트 기록)은 색인 대상이 아니다 — 이름이 uuid 꼴이어도.
        write_lines(&root.join("F--repo").join(A).join("subagents").join(format!("{B}.jsonl")), &[prompt("subfolderonlyword"), reply("x")], false);
        sync(&index, &root).await;

        let hits = search(&index, "서식").await;
        assert_eq!(hits.len(), 1, "{hits:?}");
        assert_eq!(
            (hits[0].agent, hits[0].session_id.as_str(), hits[0].project_dir.as_str(), hits[0].turn_no),
            (SessionAgent::Claude, A, "F--repo", 0)
        );
        assert!(hits[0].answer_text.starts_with("서식 깨짐을 고쳐줘\nsocket.try_clone"));
        assert_eq!(search(&index, "clone").await.iter().map(|h| h.turn_no).collect::<Vec<_>>(), [0], "식별자 조각으로 찾힌다");
        assert_eq!(search(&index, "try_clone").await.len(), 1);
        assert!(search(&index, "subfolderonlyword").await.is_empty());
        let first = turn_rows(&index).await;
        assert_eq!(first.len(), 2);

        // 턴을 덧붙이면 그만큼만 늘고, 확정된 앞 턴의 행(id)은 그대로다.
        write_lines(&file, &[prompt("셋째 rollback 질문"), reply("셋째 답")], true);
        sync(&index, &root).await;
        let second = turn_rows(&index).await;
        assert_eq!(second.len(), 3, "{second:?}");
        assert_eq!(second[0].0, first[0].0, "앞 턴은 다시 쓰지 않는다");
        assert_eq!(search(&index, "rollback").await.iter().map(|h| h.turn_no).collect::<Vec<_>>(), [2]);

        // 마지막 턴에 답만 덧붙으면(진행 중이던 턴) 그 턴이 다시 만들어진다.
        write_lines(&file, &[reply("덧붙인 답 appendixword")], true);
        sync(&index, &root).await;
        let third = turn_rows(&index).await;
        assert_eq!(third.len(), 3);
        assert_eq!(third[2].2, "셋째 rollback 질문\n덧붙인 답 appendixword", "answer_text 는 마지막 답으로 바뀐다");
        assert_eq!(search(&index, "appendixword").await.iter().map(|h| h.turn_no).collect::<Vec<_>>(), [2]);

        // 바뀐 게 없으면 건너뛴다 — 다시 읽었다면 마지막 턴이 새로 들어가 id 가 바뀐다.
        let (files, turns_before) = (index_db::indexed_session_files(&index.pool).await.unwrap(), turn_rows(&index).await);
        sync(&index, &root).await;
        assert_eq!(turn_rows(&index).await, turns_before);
        assert_eq!(files.len(), 1);

        // 줄어들면(파일이 갈렸다) 처음부터 다시 만든다.
        write_lines(&file, &[prompt("새 shrunkword")], false);
        sync(&index, &root).await;
        let fourth = turn_rows(&index).await;
        assert_eq!(fourth.len(), 1, "{fourth:?}");
        assert!(search(&index, "rollback").await.is_empty());
        assert_eq!(search(&index, "shrunkword").await.len(), 1);

        // 디스크에서 사라지면 행이 지워진다.
        std::fs::remove_file(&file).unwrap();
        sync(&index, &root).await;
        assert!(turn_rows(&index).await.is_empty());
        assert!(search(&index, "shrunkword").await.is_empty());
        assert!(index_db::indexed_session_files(&index.pool).await.unwrap().is_empty());
        let (turns, files, bytes) = index_db::session_index_counts(&index.pool).await.unwrap();
        assert_eq!((turns, files), (0, 0));
        assert!(bytes > 0);
    }

    fn bash(command: &str) -> Value {
        json!({"type": "assistant", "isSidechain": false, "message": {"model": "m", "role": "assistant",
            "content": [{"type": "tool_use", "id": "b1", "name": "Bash", "input": {"command": command}}]}})
    }

    /// 자연어 질의는 좁은 본문(answer_tokens)에서만, 식별자 질의는 넓은 본문(keyword_tokens)에서 찾는다(§5). 열 필터를 빼면
    /// "빌드 폴더"가 도구 입력에만 그 낱말이 있는 턴 B 도 집어 와 빨개진다.
    #[tokio::test]
    async fn session_search_routes_natural_and_identifier_queries_to_their_columns() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("projects");
        let index = test_index(dir.path()).await;
        let pad = "x".repeat(700);
        write_lines(
            &root.join("F--repo").join(format!("{A}.jsonl")),
            &[
                prompt("정리 부탁"),
                reply("빌드 폴더 정리를 마쳤습니다"),
                prompt("다음 작업"),
                bash("rm -rf 빌드 폴더 || echo os error 112"),
                reply("끝났습니다"),
                prompt("서브에이전트 일"),
                json!({"type": "assistant", "isSidechain": false, "message": {"model": "m", "role": "assistant", "content": [
                    {"type": "tool_use", "id": "a1", "name": "Agent", "input": {"prompt": format!("{pad} alpha_inagent")}},
                    {"type": "tool_use", "id": "b2", "name": "Bash", "input": {"command": format!("{pad} omega_inbash")}}]}}),
            ],
            false,
        );
        sync(&index, &root).await;

        let natural = query_session_index(&index, "빌드 폴더", 50).await.unwrap();
        assert_eq!(natural.route, SessionSearchRoute::Keyword);
        assert_eq!(natural.hits.iter().map(|h| h.turn_no).collect::<Vec<_>>(), [0], "도구 입력에만 있는 턴 B 는 안 나온다");

        let ident = query_session_index(&index, "os error 112", 50).await.unwrap();
        assert_eq!(ident.route, SessionSearchRoute::Identifier);
        assert!(ident.hits.iter().any(|h| h.turn_no == 1), "{:?}", ident.hits);
        assert!(!ident.hits.iter().any(|h| h.turn_no == 0));

        assert_eq!(search(&index, "alpha_inagent").await.iter().map(|h| h.turn_no).collect::<Vec<_>>(), [2], "서브에이전트 지시는 600자 뒤도");
        assert!(search(&index, "omega_inbash").await.is_empty(), "다른 도구 입력은 500자에서 자른다");

        let empty = query_session_index(&index, "!?", 50).await.unwrap();
        assert!(empty.hits.is_empty());
        assert_eq!(serde_json::to_value(&ident).unwrap()["route"], "identifier");
        assert_eq!(serde_json::to_value(&natural).unwrap()["route"], "keyword");
    }

    /// 식별자 길은 AND 적중이 먼저, OR 적중이 뒤에 붙는다. Y 는 `112` 만 여러 번 든 짧은 턴이라 OR 만 쓰면 bm25 로 X 를
    /// 앞선다(`os`·`error` 는 거의 모든 턴에 있어 IDF 가 0 에 가깝다) — AND 단계를 빼면 1위가 Y 가 돼 빨개진다.
    #[tokio::test]
    async fn session_search_identifier_route_ranks_all_word_hits_first() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("projects");
        let index = test_index(dir.path()).await;
        let mut lines = Vec::new();
        for _ in 0..8 {
            lines.extend([prompt("filler"), bash("echo os error ok")]);
        }
        lines.extend([
            prompt("작업"),
            bash("cargo build failed with os error 112 lorem ipsum dolor sit amet consectetur adipiscing elit sed do eiusmod tempor"),
            prompt("번호"),
            reply("#112 #112 #112 #112 #112 #112"),
            prompt("소켓"),
            reply("socket.try_clone 이 문제"),
        ]);
        write_lines(&root.join("F--repo").join(format!("{A}.jsonl")), &lines, false);
        sync(&index, &root).await;

        let res = query_session_index(&index, "os error 112", 50).await.unwrap();
        assert_eq!(res.route, SessionSearchRoute::Identifier);
        let order: Vec<u32> = res.hits.iter().map(|h| h.turn_no).collect();
        assert_eq!(order.first(), Some(&8), "모든 낱말이 든 턴 X 가 1위: {order:?}");
        assert!(order.contains(&9), "112 만 든 턴 Y 도 뒤에 남는다: {order:?}");
        assert_eq!(order.len(), 10, "필러 8 + X + Y, 겹침 없이: {order:?}");

        let mixed = query_session_index(&index, "try_clone 원인", 50).await.unwrap();
        assert_eq!(mixed.route, SessionSearchRoute::Identifier);
        assert_eq!(mixed.hits.first().map(|h| h.turn_no), Some(10), "\"원인\" 이 없어도 try_clone 턴이 찾힌다");
    }

    #[test]
    fn session_search_fts_match_adds_column_filter() {
        let owned = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            session_fts_match("try_clone 원인"),
            (
                SessionSearchRoute::Identifier,
                owned(&[
                    r#"answer_tokens : ("try_clone")"#,
                    r#"keyword_tokens : ("try_clone")"#,
                    r#"keyword_tokens : ("try_clone" OR "try" OR "clone" OR "원인")"#
                ])
            )
        );
        assert_eq!(
            session_fts_match("os error 112").1[..4],
            owned(&[
                r#"answer_tokens : ("os error 112")"#,
                r#"keyword_tokens : ("os error 112")"#,
                r#"answer_tokens : ("os" AND "error" AND "112")"#,
                r#"keyword_tokens : ("os" AND "error" AND "112")"#
            ]),
            "여러 낱말 식별자 질의는 구 일치 → AND"
        );
        assert_eq!(session_fts_match("서식"), (SessionSearchRoute::Keyword, owned(&[r#"answer_tokens : ("서식")"#])), "자연어 길은 OR 하나");
        assert_eq!(session_fts_match(""), (SessionSearchRoute::Keyword, Vec::new()));
    }

    #[tokio::test]
    async fn session_search_sync_runs_once_at_a_time() {
        let dir = tempfile::tempdir().unwrap();
        let index = test_index(dir.path()).await;
        assert_eq!(index.indexing(), None);
        let running = index.try_begin_sync().unwrap();
        assert!(index.try_begin_sync().is_none(), "도는 중이면 새로 시작하지 않는다");
        assert_eq!(index.indexing(), None, "나열 중(total 0)에는 진행률을 싣지 않는다 — 화면의 \"0/0\"");
        index.total.store(3, Ordering::SeqCst);
        assert_eq!(index.indexing(), Some(SessionSearchIndexing { done: 0, total: 3 }));
        drop(running);
        assert_eq!(index.indexing(), None);
        assert!(index.try_begin_sync().is_some());
    }

    /// 질의가 여는 회차: 바뀐 파일 수가 진행률의 total 이고, 바뀐 게 없으면 진행률이 없고, 직전 회차가 간격 안이면 나열도 안 한다.
    #[tokio::test]
    async fn session_search_query_reports_changed_files_and_respects_interval() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("projects");
        let mut index = test_index(dir.path()).await;
        index.min_interval = Duration::from_secs(3600);
        let file_a = root.join("F--repo").join(format!("{A}.jsonl"));
        write_lines(&file_a, &[prompt("alphaword 질문"), reply("답")], false);
        write_lines(&root.join("F--other").join(format!("{B}.jsonl")), &[prompt("betaword 질문"), reply("답")], false);

        let job = begin_session_sync(&index, Some(&root), None).await.unwrap().expect("빈 DB 라 두 파일 다 바뀜");
        let during = query_session_index(&index, "alphaword", 50).await.unwrap();
        assert_eq!(during.indexing, Some(SessionSearchIndexing { done: 0, total: 2 }));
        assert!(begin_session_sync(&index, Some(&root), None).await.unwrap().is_none(), "도는 중이면 나열하지 않는다");
        run_session_sync(&index, job).await.unwrap();
        let after = query_session_index(&index, "alphaword", 50).await.unwrap();
        assert_eq!((after.indexing, after.hits.len()), (None, 1));

        // 회차 직후(간격 안)에는 파일이 바뀌어도 다시 나열하지 않는다.
        write_lines(&file_a, &[prompt("gammaword 질문"), reply("답")], true);
        assert!(begin_session_sync(&index, Some(&root), None).await.unwrap().is_none());
        assert!(query_session_index(&index, "gammaword", 50).await.unwrap().hits.is_empty());

        // 간격이 지나면 바뀐 그 파일 하나만 처리한다.
        index.min_interval = Duration::ZERO;
        let job = begin_session_sync(&index, Some(&root), None).await.unwrap().expect("한 파일이 바뀜");
        assert_eq!(index.indexing(), Some(SessionSearchIndexing { done: 0, total: 1 }));
        run_session_sync(&index, job).await.unwrap();
        assert_eq!(query_session_index(&index, "gammaword", 50).await.unwrap().hits.len(), 1);
        // 바뀐 게 없으면 회차가 열리지 않고 진행률도 없다.
        assert!(begin_session_sync(&index, Some(&root), None).await.unwrap().is_none());
        assert_eq!(query_session_index(&index, "gammaword", 50).await.unwrap().indexing, None);
    }

    /// 식별자 길: 프롬프트·최종 답이 그 식별자를 말한 턴(P)이 도구 입력에만 여러 번 스친 턴(Q)보다 앞선다. ①(answer_tokens AND)을
    /// 빼면 Q 가 bm25 로 앞서 빨개진다. 스니펫은 keyword_text 에서 뽑는다.
    #[tokio::test]
    async fn session_search_identifier_route_prefers_turns_that_mention_it_in_the_answer() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("projects");
        let index = test_index(dir.path()).await;
        write_lines(
            &root.join("F--repo").join(format!("{A}.jsonl")),
            &[
                prompt("원인 정리"),
                reply(&format!("{} 원인은 frame_pacer_x 의 타이밍이었습니다 {}", "설명 ".repeat(60), "부연 ".repeat(60))),
                prompt("다시 해봐"),
                bash("grep frame_pacer_x src"),
                bash("cargo test frame_pacer_x"),
                bash("rg frame_pacer_x"),
                reply("끝"),
            ],
            false,
        );
        sync(&index, &root).await;
        let res = query_session_index(&index, "frame_pacer_x", 50).await.unwrap();
        assert_eq!(res.hits.iter().map(|h| h.turn_no).collect::<Vec<_>>(), [0, 1], "답에서 말한 턴이 먼저");
        let snip = res.hits[1].match_snippet.as_deref().unwrap();
        assert!(snip.contains("grep frame_pacer_x src"), "도구 입력에서 걸린 곳: {snip}");
        assert!(!res.hits[1].answer_text.contains("frame_pacer_x"), "그래서 스니펫이 필요하다");
        assert!(query_session_index(&index, "원인", 50).await.unwrap().hits.iter().all(|h| h.match_snippet.is_none()), "자연어 길은 스니펫 없음");
        let j = serde_json::to_value(&res.hits[1]).unwrap();
        assert!(j["matchSnippet"].is_string());
    }

    /// 여러 낱말 식별자 질의: 낱말이 떨어져 여러 번 나오는 턴(X)보다 그 순서로 붙어 있는 턴(Y)이 앞선다. 구 단계를 빼면 X 가
    /// bm25 로 앞서 빨개진다. 스니펫은 질의 전체가 붙은 곳을 보인다.
    #[tokio::test]
    async fn session_search_identifier_route_puts_phrase_matches_first() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("projects");
        let index = test_index(dir.path()).await;
        write_lines(
            &root.join("F--repo").join(format!("{A}.jsonl")),
            &[
                prompt("디스크 확인"),
                reply("os error os error 로그에 112 112 줄"),
                prompt("빌드 실패"),
                reply(&format!("{} 빌드가 OS Error 112 로 멈췄습니다 {}", "설명 ".repeat(60), "부연 ".repeat(60))),
            ],
            false,
        );
        sync(&index, &root).await;
        let res = query_session_index(&index, "os error 112", 50).await.unwrap();
        assert_eq!(res.hits.iter().map(|h| h.turn_no).collect::<Vec<_>>(), [1, 0], "붙어 있는 턴이 먼저");
        assert!(res.hits[0].match_snippet.as_deref().unwrap().contains("OS Error 112 로"));
    }

    #[test]
    fn session_search_db_dir_follows_gpv_data_dir_only_in_debug() {
        let dir = Some(std::ffi::OsString::from("F:/shard1"));
        assert_eq!(session_index_debug_dir(true, dir.clone()), Some(PathBuf::from("F:/shard1")));
        assert_eq!(session_index_debug_dir(false, dir), None, "릴리스 빌드는 환경변수로 위치를 바꾸지 못한다");
        assert_eq!(session_index_debug_dir(true, None), None);
        assert_eq!(session_index_debug_dir(true, Some(std::ffi::OsString::new())), None);
    }

    /// 이 PC 의 실제 `~/.claude/projects`·`~/.codex` 를 **임시 폴더의 DB** 에 색인해 시간·크기·질의 상위 3건을 잰다(세션 파일은 읽기만).
    /// `cargo test --lib session_search_real_machine -- --ignored --nocapture`
    #[tokio::test(flavor = "multi_thread")]
    #[ignore]
    async fn session_search_real_machine_index_timing() {
        let dir = tempfile::tempdir().unwrap();
        let index = test_index(dir.path()).await;
        let claude_root = claude_config_dir().map(|d| d.join("projects"));
        let codex_home = codex_sessions::codex_home();
        async fn timed(index: &SessionIndex, claude_root: Option<&Path>, codex_home: Option<&Path>) -> std::time::Duration {
            let t = std::time::Instant::now();
            if let Some(job) = begin_session_sync(index, claude_root, codex_home).await.unwrap() {
                run_session_sync(index, job).await.unwrap();
            }
            t.elapsed()
        }
        let cold = timed(&index, claude_root.as_deref(), codex_home.as_deref()).await;
        let warm = timed(&index, claude_root.as_deref(), codex_home.as_deref()).await;
        let (turns, files, bytes) = index_db::session_index_counts(&index.pool).await.unwrap();
        println!("cold={cold:?} warm={warm:?} files={files} turns={turns} db_bytes={bytes}");
        let line = |h: &SessionSearchHit| {
            let when = h.ts_ms.and_then(chrono::DateTime::from_timestamp_millis).map(|d| d.format("%Y-%m-%d").to_string());
            let prompt: String = h.answer_text.lines().next().unwrap_or_default().chars().take(60).collect();
            format!("{:?} {} #{} {} {} | {prompt}", h.agent, &h.session_id[..8], h.turn_no, when.unwrap_or_default(), h.project_dir)
        };
        let (kw_bytes, capped): (i64, i64) = sqlx::query_as(
            "SELECT sum(length(CAST(keyword_text AS BLOB))), count(*) FILTER (WHERE length(CAST(keyword_text AS BLOB)) > ?1) FROM turn",
        )
        .bind((turns::KEYWORD_TEXT_MAX_BYTES - 4) as i64)
        .fetch_one(&index.pool)
        .await
        .unwrap();
        println!("keyword_text_bytes={kw_bytes} turns_at_cap={capped}");
        for (q, n) in [("try_clone", 5), ("os error 112", 3), ("서식", 3), ("빌드 폴더가 디스크를", 3)] {
            let t = std::time::Instant::now();
            let res = query_session_index(&index, q, n).await.unwrap();
            println!("\nquery {q:?} route={:?} ({:?})", res.route, t.elapsed());
            for h in &res.hits {
                println!("  {}\n      snippet: {:?}", line(h), h.match_snippet.as_deref().map(|s| s.chars().take(220).collect::<String>()));
            }
        }
        // try_clone 을 실제로 고친 턴(커밋 7b43b79 — e77a1d06 의 2026-12-11 "그래 마저 다해봐" 턴, 서브에이전트가 고치고 hand-back 으로 보고).
        let top50 = query_session_index(&index, "try_clone", 50).await.unwrap().hits;
        println!("\ntry_clone top50 hits from e77a1d06:");
        for (rank, h) in top50.iter().enumerate().filter(|(_, h)| h.session_id.starts_with("e77a1d06")) {
            println!("  rank={} {}\n      snippet: {:?}", rank + 1, line(h), h.match_snippet.as_deref().map(|s| s.chars().take(220).collect::<String>()));
        }
        // 턴 프롬프트가 사람이 친 말만인지 — hand-back·알림 줄이 턴을 열면 여기 섞인다.
        let prompts: Vec<(i64, String)> = sqlx::query_as(
            "SELECT t.turn_no, t.answer_text FROM turn t JOIN indexed_file f ON f.path = t.path WHERE f.session_id LIKE '97fce483%' ORDER BY t.turn_no",
        )
        .fetch_all(&index.pool)
        .await
        .unwrap();
        println!("\n97fce483 prompts ({}):", prompts.len());
        for (no, answer) in &prompts {
            println!("  #{no} {}", answer.lines().next().unwrap_or_default().chars().take(90).collect::<String>());
        }
        index.pool.close().await;
    }
}
