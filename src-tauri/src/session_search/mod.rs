//! 세션 내용 검색 — 지난 Claude Code·Codex 세션의 턴을 SQLite FTS5 에 색인하고 세션 기록 창이 질의한다
//! (DOCS/session-search-design.md). M1 키워드 + M2 뜻 검색(bge-m3 임베딩 — 모델 파일이 있을 때만). MCP 도구(M3)는
//! `mcp_session_search_tool.rs` 가 아래 두 질의 커맨드를 그대로 부른다.
//!
//! 갱신은 질의가 깨운다(기다리지 않는다) — 첫 색인은 백그라운드로 최신 파일부터 돌고, 검색은 그때까지 들어간 것으로 답하며
//! 진행률을 같이 돌려준다. 세션 파일은 뒤에 붙기만 하므로 파일마다 마지막 턴의 시작 위치부터 다시 읽는다 — 마지막 턴은
//! 진행 중일 수 있어 매번 다시 만든다. 원본이 사라진 파일(Claude Code 가 한 달쯤 지난 기록을 지운다)의 턴은 남긴다.
//! 임베딩은 키워드 색인 뒤에 최신 턴부터 백그라운드로 채운다 — 임베딩이 없는 턴도 키워드로는 바로 찾힌다.
//! 설정 `session_analysis` 를 켜면 같은 자리에서 턴마다 중요도 · 사실을 뽑는 분석(§13, `analysis.rs`)도 깨운다.

mod analysis;
mod embed_server;
mod index_db;
mod search_tokens;
mod semantic;
mod turns;

use std::collections::HashSet;
use std::future::Future;
use std::io::{Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::Serialize;
use sqlx::SqlitePool;
use tauri::ipc::Channel;
use tauri::{AppHandle, Manager, State};

use crate::claude_resume::SessionAgent;
use crate::claude_sessions::find_transcripts;
use crate::claude_usage::claude_config_dir;
use crate::codex_sessions;
use crate::error::{ErrorCode, IpcError};
use crate::i18n::{text_db, text_tools};
use crate::llm::acquire;
use crate::state::AppState;
use analysis::{SessionAnalysisError, SESSION_ANALYSIS_VERSION};
use embed_server::{SessionEmbedError, SESSION_EMBED_MODEL, SESSION_EMBED_PROGRESS_NAME};
use index_db::IndexedSessionFile;
use search_tokens::search_fts_query;
use turns::SessionTurn;

pub use analysis::SessionFact;
pub(crate) use embed_server::session_embed_server_kill;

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
    /// 그 세션의 작업 경로(색인할 때 적어 둔 값) — 원본이 없어도 화면이 범위를 가른다. 모르면 None.
    pub cwd: Option<String>,
    /// 원본 기록 파일이 디스크에서 사라졌다 — 이어서 열 수 없다.
    pub source_missing: bool,
    /// 식별자 길에서 왜 걸렸는지 — `keyword_text` 안 질의 식별자 앞뒤 100자. `answer_text` 에 없는 일치를 보여 준다.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub match_snippet: Option<String>,
    /// 세션 분석(§13)의 중요도 0~10. 아직 분석 안 했거나 건너뛴 턴은 None.
    pub importance: Option<f32>,
    /// 세션 분석이 뽑은 사실(최대 3개). 분석 전이면 비어 있다.
    pub facts: Vec<SessionFact>,
}

/// 사실 하나와 그 출처 턴 — MCP `session_facts` 가 쓴다. `superseded` = 같은 작업 경로에서 같은 키가 나중 턴에 다시 나왔다.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionFactRow {
    pub key: String,
    pub value: String,
    pub ts_ms: Option<i64>,
    pub cwd: Option<String>,
    pub agent: SessionAgent,
    pub session_id: String,
    pub turn_no: u32,
    pub importance: Option<f32>,
    pub source_missing: bool,
    pub superseded: bool,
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

/// 뜻 검색 결과 — `session_search_query` 와 따로 온다(서버 첫 기동이 2.3~3.5초라 화면은 키워드 결과를 먼저 보여 준다).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionSemanticResult {
    /// 내적 상위 순. `matchSnippet` 은 없다.
    pub hits: Vec<SessionSearchHit>,
    /// 아직 이 모델로 처리 안 한 턴이 남아 있으면 진행률(턴 수), 다 했으면 null.
    pub embedding: Option<SessionSearchIndexing>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionSearchStatus {
    pub turns: u32,
    pub files: u32,
    pub indexing: bool,
    pub db_bytes: u64,
    /// 지금 모델로 임베딩이 있는 턴 수(모델이 없으면 0).
    pub embedded_turns: u32,
    pub model_installed: bool,
    /// 설치돼 있으면 모델 파일 크기.
    pub model_bytes: Option<u64>,
    /// 임베딩 채우기가 도는 중인가.
    pub embedding: bool,
    /// 마지막 채우기가 서버를 못 써서 멈춘 사유(메모리 부족 · 런타임 없음 등). 다음 채우기가 성공하면 지워진다.
    pub embed_error: Option<String>,
    /// 설정 `session_analysis`.
    pub analysis_enabled: bool,
    /// 세션 분석(§13)이 도는 중인가.
    pub analyzing: bool,
    /// 지금 분석 규칙으로 처리한 턴 수(건너뜀 포함).
    pub analyzed_turns: u32,
    /// 마지막 분석이 LLM 을 못 써서 멈춘 사유. 다음 분석이 끝까지 돌면 지워진다.
    pub analysis_error: Option<String>,
}

/// 회차가 끝난 뒤 이 안에 온 질의는 파일을 다시 나열하지 않는다. 살아 있는 세션 파일은 계속 자라므로, 없으면 화면이 열려 있는
/// 내내(색인 중 2초 폴링) 다시 색인한다.
const SESSION_SYNC_MIN_INTERVAL: Duration = Duration::from_secs(15);
/// 채우기가 서버를 못 써서 멈추면 이만큼 다시 깨우지 않는다 — 질의마다 메모리 부족인 서버 기동을 되풀이하지 않게.
const SESSION_EMBED_RETRY_INTERVAL: Duration = Duration::from_secs(60);
/// 분석이 LLM 을 못 써서 멈추면 이만큼 다시 깨우지 않는다 — 모델이 없거나 메모리가 모자란 서버 기동을 질의마다 되풀이하지 않게.
const SESSION_ANALYSIS_RETRY_INTERVAL: Duration = Duration::from_secs(300);
/// 사람 요청이 LLM 을 쓰는 동안 분석이 쉬는 간격.
const SESSION_ANALYSIS_BUSY_WAIT: Duration = Duration::from_secs(15);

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
    /// 색인을 쓰는 긴 작업(갱신 회차 · 임베딩 묶음)은 읽기로, 색인 지우기 · 모델 삭제는 쓰기로 잡는다 — 지우는 동안 옛 행·벡터가
    /// 다시 써지지 않게. 긴 작업은 `generation` 이 바뀌면 다음 파일 · 묶음 앞에서 멈춘다(쓰기 쪽이 오래 기다리지 않게).
    gate: tokio::sync::RwLock<()>,
    generation: AtomicU64,
    embedding: AtomicBool,
    embed_error: Mutex<Option<String>>,
    embed_failed_at: Mutex<Option<Instant>>,
    embed_retry_interval: Duration,
    analyzing: AtomicBool,
    analysis_error: Mutex<Option<String>>,
    analysis_failed_at: Mutex<Option<Instant>>,
    analysis_retry_interval: Duration,
}

/// 세션 분석이 도는 동안 쥐는 표 — 동시에 하나만 돈다.
struct SessionAnalysisRunning<'a>(&'a SessionIndex);

impl Drop for SessionAnalysisRunning<'_> {
    fn drop(&mut self) {
        self.0.analyzing.store(false, Ordering::SeqCst);
    }
}

/// 갱신이 도는 동안 쥐는 표 — 놓으면(패닉 포함) 다음 갱신이 시작할 수 있고, 끝난 시각이 남는다.
struct SessionSyncRunning<'a>(&'a SessionIndex);

impl Drop for SessionSyncRunning<'_> {
    fn drop(&mut self) {
        *self.0.last_sync_end.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
        self.0.running.store(false, Ordering::SeqCst);
    }
}

/// 처리할 회차 — 바뀐 파일과 각각 다시 읽기 시작할 (턴 번호, 바이트 위치). 문(gate)을 읽기로 쥐고 있다.
struct SessionSyncJob<'a> {
    _running: SessionSyncRunning<'a>,
    _gate: tokio::sync::RwLockReadGuard<'a, ()>,
    generation: u64,
    files: Vec<(SessionFile, u32, u64)>,
}

/// 임베딩 채우기가 도는 동안 쥐는 표 — 동시에 하나만 돈다.
struct SessionEmbedRunning<'a>(&'a SessionIndex);

impl Drop for SessionEmbedRunning<'_> {
    fn drop(&mut self) {
        self.0.embedding.store(false, Ordering::SeqCst);
    }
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
            gate: tokio::sync::RwLock::new(()),
            generation: AtomicU64::new(0),
            embedding: AtomicBool::new(false),
            embed_error: Mutex::new(None),
            embed_failed_at: Mutex::new(None),
            embed_retry_interval: SESSION_EMBED_RETRY_INTERVAL,
            analyzing: AtomicBool::new(false),
            analysis_error: Mutex::new(None),
            analysis_failed_at: Mutex::new(None),
            analysis_retry_interval: SESSION_ANALYSIS_RETRY_INTERVAL,
        }
    }

    /// 이미 돌고 있거나 직전 분석이 LLM 을 못 써서 멈춘 지 얼마 안 됐으면 None.
    fn try_begin_analysis_fill(&self) -> Option<SessionAnalysisRunning<'_>> {
        let failed = *self.analysis_failed_at.lock().unwrap_or_else(|e| e.into_inner());
        if failed.is_some_and(|t| t.elapsed() < self.analysis_retry_interval) {
            return None;
        }
        self.analyzing.compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst).ok()?;
        Some(SessionAnalysisRunning(self))
    }

    fn set_analysis_error(&self, reason: Option<String>) {
        *self.analysis_failed_at.lock().unwrap_or_else(|e| e.into_inner()) = reason.as_ref().map(|_| Instant::now());
        *self.analysis_error.lock().unwrap_or_else(|e| e.into_inner()) = reason;
    }

    fn generation(&self) -> u64 {
        self.generation.load(Ordering::SeqCst)
    }

    /// 색인 지우기 · 모델 삭제 — 돌고 있는 갱신 · 채우기를 다음 파일 · 묶음 앞에서 멈추게 하고 문을 쓰기로 잡는다.
    async fn stop_writers(&self) -> tokio::sync::RwLockWriteGuard<'_, ()> {
        self.generation.fetch_add(1, Ordering::SeqCst);
        self.gate.write().await
    }

    /// 이미 돌고 있거나 직전 채우기가 서버를 못 써서 멈춘 지 얼마 안 됐으면 None.
    fn try_begin_embed_fill(&self) -> Option<SessionEmbedRunning<'_>> {
        let failed = *self.embed_failed_at.lock().unwrap_or_else(|e| e.into_inner());
        if failed.is_some_and(|t| t.elapsed() < self.embed_retry_interval) {
            return None;
        }
        self.embedding.compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst).ok()?;
        Some(SessionEmbedRunning(self))
    }

    fn set_embed_error(&self, reason: Option<String>) {
        *self.embed_failed_at.lock().unwrap_or_else(|e| e.into_inner()) = reason.as_ref().map(|_| Instant::now());
        *self.embed_error.lock().unwrap_or_else(|e| e.into_inner()) = reason;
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

    /// 회차가 도는 중이면 total 이 0(나열 중, 수 ms)이어도 Some — 그 구간에 도착한 질의도 화면이 색인 뒤에 다시 묻게 한다.
    /// "0/0" 을 숨기는 것은 보여 주는 쪽(화면 · MCP 문구) 몫이다.
    fn indexing(&self) -> Option<SessionSearchIndexing> {
        self.running
            .load(Ordering::SeqCst)
            .then(|| SessionSearchIndexing { done: self.done.load(Ordering::SeqCst), total: self.total.load(Ordering::SeqCst) })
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
    /// Codex 는 세션 메타의 cwd(세션 기록 창과 같은 값). Claude 는 None — 첫 프롬프트 줄에서 읽는다.
    cwd: Option<String>,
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
                cwd: None,
            });
        }
    }
    if let Some(home) = codex_home {
        for r in codex_sessions::list_all_rollouts(home) {
            let Some(meta) = codex_sessions::meta_cached(&r.path).filter(|m| m.interactive_root && m.id == r.id) else {
                continue;
            };
            files.push(SessionFile {
                // Codex 가 나중에 `.zst` 로 압축해도 같은 대화다 — 이름이 바뀌었다고 두 번 색인하지 않는다.
                key: r.path.to_string_lossy().trim_end_matches(".zst").to_string(),
                path: r.path,
                agent: SessionAgent::Codex,
                session_id: r.id,
                project_dir: String::new(),
                size: r.size,
                mtime_ms: r.mtime_ms,
                // 세션 기록 창(`codex_sessions` 의 head)과 같은 값 — `\\?\` 를 떼고, 비었으면 None.
                cwd: Some(codex_sessions::strip_verbatim(&meta.cwd)).filter(|c| !c.is_empty()),
            });
        }
    }
    files.sort_by(|a, b| b.mtime_ms.cmp(&a.mtime_ms));
    Ok(files)
}

fn read_session_turns(path: &Path, agent: SessionAgent, offset: u64, first_turn_no: u32) -> std::io::Result<Vec<SessionTurn>> {
    match agent {
        SessionAgent::Claude => {
            let mut f = std::fs::File::open(path)?;
            f.seek(SeekFrom::Start(offset))?;
            turns::claude_turns(f, offset, first_turn_no)
        }
        SessionAgent::Codex => turns::codex_turns(codex_sessions::open_rollout(path, offset)?, offset, first_turn_no),
    }
}

fn join_error(e: tokio::task::JoinError) -> IpcError {
    IpcError::new(ErrorCode::Io, text_tools::agent_sessions_scan_failed(&e))
}

/// 회차를 연다 — 파일을 나열·stat 해 `indexed_file` 과 대조한다(이 기계 133개에 10ms 대). 사라진 파일의 행은 지우지 않고
/// `source_missing` 만 켠다(같은 경로가 다시 생기면 끈다 — 값이 바뀐 행만 쓴다). 이미 도는 중이거나 직전 회차가 `min_interval`
/// 안에 끝났거나 바뀐 파일이 없으면 None. 루트는 인자로 받는다 — 테스트가 임시 폴더로 돌린다.
async fn begin_session_sync<'a>(
    index: &'a SessionIndex,
    claude_projects_root: Option<&Path>,
    codex_home: Option<&Path>,
) -> Result<Option<SessionSyncJob<'a>>, IpcError> {
    if index.synced_recently() {
        return Ok(None);
    }
    let gate = index.gate.read().await;
    let generation = index.generation();
    let Some(running) = index.try_begin_sync() else { return Ok(None) };
    let (claude_root, codex) = (claude_projects_root.map(Path::to_path_buf), codex_home.map(Path::to_path_buf));
    let files = tokio::task::spawn_blocking(move || list_session_files(claude_root.as_deref(), codex.as_deref()))
        .await
        .map_err(join_error)??;
    let known = index_db::indexed_session_files(&index.pool).await.map_err(|e| index.db_error(e))?;

    let live: HashSet<&str> = files.iter().map(|f| f.key.as_str()).collect();
    for (key, row) in &known {
        let missing = !live.contains(key.as_str());
        if row.source_missing != missing {
            index_db::set_session_file_missing(&index.pool, key, missing).await.map_err(|e| index.db_error(e))?;
        }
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
    Ok(Some(SessionSyncJob { _running: running, _gate: gate, generation, files: changed }))
}

/// 회차의 바뀐 파일을 최신 순으로 다시 읽어 넣는다. 끝나면(실패해도) 표가 풀리고 끝난 시각이 남는다. 색인 지우기 · 모델 삭제가
/// 세대를 올리면 다음 파일 앞에서 멈춘다 — 남은 파일은 다음 질의의 회차가 다시 찾는다.
async fn run_session_sync(index: &SessionIndex, job: SessionSyncJob<'_>) -> Result<(), IpcError> {
    for (f, from_no, from_offset) in &job.files {
        if index.generation() != job.generation {
            break;
        }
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
            // 처음부터 읽을 때만 턴에서 얻는다 — 증분으로 읽은 마지막 턴의 cwd 는 세션 목록이 쓰는 첫 프롬프트의 것이 아니다(None = 그대로).
            cwd: f.cwd.clone().or_else(|| if from_no == 0 { turns.first().and_then(|t| t.cwd.clone()) } else { None }),
            source_missing: false,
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
/// 색인으로 답한다(검색 자체를 막지 않는다). 회차가 끝나면 새 턴의 임베딩을 깨운다.
async fn refresh_session_index(app: &AppHandle, index: &'static SessionIndex) {
    let claude_root = claude_config_dir().map(|d| d.join("projects"));
    let codex_home = codex_sessions::codex_home();
    match begin_session_sync(index, claude_root.as_deref(), codex_home.as_deref()).await {
        Ok(Some(job)) => {
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                if let Err(e) = run_session_sync(index, job).await {
                    log::warn!("[session-search] 색인 갱신 실패: {e}");
                }
                wake_session_embed_fill(&app, index);
                wake_session_analysis_fill(&app, index);
            });
        }
        Ok(None) => {}
        Err(e) => log::warn!("[session-search] 색인 대상 나열 실패: {e}"),
    }
}

/// 임베딩 채우기를 하나만 돌리고 결과(사유)를 상태에 남긴다. 임베딩 호출은 주입 — 테스트가 llama 없이 돌린다.
async fn fill_session_embeddings<F, Fut>(index: &SessionIndex, model_id: &str, embed: F)
where
    F: FnMut(Vec<String>) -> Fut,
    Fut: Future<Output = Result<Vec<Vec<f32>>, SessionEmbedError>>,
{
    let Some(_running) = index.try_begin_embed_fill() else { return };
    match semantic::run_session_embed_fill(index, model_id, embed).await {
        Ok(()) => index.set_embed_error(None),
        Err(reason) => {
            log::warn!("[session-search] 임베딩 채우기 멈춤: {reason}");
            index.set_embed_error(Some(reason));
        }
    }
}

/// 모델이 있으면 백그라운드 채우기를 깨운다(이미 돌면 그 회차가 끝까지 한다).
fn wake_session_embed_fill(app: &AppHandle, index: &'static SessionIndex) {
    if embed_server::installed_session_embed_model(app).is_none() {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        fill_session_embeddings(index, SESSION_EMBED_MODEL.id, |inputs| {
            let app = app.clone();
            async move { embed_server::session_embed_texts(&app, inputs).await }
        })
        .await;
    });
}

/// 분석을 하나만 돌리고 결과(사유)를 상태에 남긴다. 모델 호출은 주입 — 테스트가 llama 없이 돌린다.
async fn fill_session_analysis<E, F, Fut>(index: &SessionIndex, enabled: E, busy_wait: Duration, analyze: F)
where
    E: Fn() -> bool,
    F: FnMut(String) -> Fut,
    Fut: Future<Output = Result<analysis::SessionTurnAnalysis, SessionAnalysisError>>,
{
    let Some(_running) = index.try_begin_analysis_fill() else { return };
    match analysis::run_session_analysis_fill(index, enabled, busy_wait, analyze).await {
        Ok(()) => index.set_analysis_error(None),
        Err(reason) => {
            log::warn!("[session-analysis] 분석 멈춤: {reason}");
            index.set_analysis_error(Some(reason));
        }
    }
}

fn session_analysis_enabled(app: &AppHandle) -> bool {
    app.state::<AppState>().settings.read().unwrap_or_else(|e| e.into_inner()).session_analysis
}

/// 설정이 켜져 있으면 백그라운드 분석을 깨운다(이미 돌면 그 회차가 끝까지 한다). 설정의 대화 상대(관리형 채팅 서버 또는 외부 서버)에
/// 턴을 하나씩 묻는다.
fn wake_session_analysis_fill(app: &AppHandle, index: &'static SessionIndex) {
    if !session_analysis_enabled(app) {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let enabled_app = app.clone();
        fill_session_analysis(index, || session_analysis_enabled(&enabled_app), SESSION_ANALYSIS_BUSY_WAIT, |text| {
            let app = app.clone();
            async move {
                let state = app.state::<AppState>();
                let reply = crate::llm::chat::llm_background_json(
                    &app,
                    state.inner(),
                    analysis::session_analysis_messages(&text),
                    analysis::session_analysis_schema(),
                    analysis::SESSION_ANALYSIS_MAX_TOKENS,
                )
                .await
                .map_err(|e| match e {
                    crate::llm::chat::BackgroundLlmError::Busy => SessionAnalysisError::Busy,
                    crate::llm::chat::BackgroundLlmError::Unavailable(m) => SessionAnalysisError::Unavailable(m),
                })?;
                analysis::parse_session_turn_analysis(&reply).map_err(SessionAnalysisError::Unreadable)
            }
        })
        .await;
    });
}

/// 설정 저장(`set_settings`) 뒤 — 분석을 막 켰으면 질의를 기다리지 않고 시작한다. 색인이 비어 있으면 갱신부터 깨운다(회차 끝에 분석도 깨운다).
pub(crate) fn session_analysis_wake(app: &AppHandle) {
    if !session_analysis_enabled(app) {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        match session_index(&app).await {
            Ok(index) => {
                // 실패 쉼을 풀어 준다 — 사용자가 모델을 받고 다시 켠 경우.
                index.set_analysis_error(None);
                refresh_session_index(&app, index).await;
                wake_session_analysis_fill(&app, index);
            }
            Err(e) => log::warn!("[session-analysis] 색인 열기 실패: {e}"),
        }
    });
}

const SESSION_FACTS_MAX_LIMIT: u32 = 200;

/// 사실 목록(MCP `session_facts`) — 색인 갱신 · 분석을 깨우고 기다리지 않는다.
pub(crate) async fn session_search_facts(
    app: &AppHandle,
    needle: Option<&str>,
    include_superseded: bool,
    limit: u32,
) -> Result<Vec<SessionFactRow>, IpcError> {
    let index = session_index(app).await?;
    refresh_session_index(app, index).await;
    wake_session_analysis_fill(app, index);
    index_db::query_session_facts(&index.pool, needle, include_superseded, limit.clamp(1, SESSION_FACTS_MAX_LIMIT))
        .await
        .map_err(|e| index.db_error(e))
}

#[tauri::command(async)]
pub async fn session_search_query(app: AppHandle, query: String, limit: Option<u32>) -> Result<SessionSearchResult, IpcError> {
    let index = session_index(&app).await?;
    refresh_session_index(&app, index).await;
    query_session_index(index, &query, limit.unwrap_or(SESSION_SEARCH_DEFAULT_LIMIT)).await
}

const SESSION_SEMANTIC_DEFAULT_LIMIT: u32 = 20;

/// 뜻 검색 — 키워드 질의(`session_search_query`)와 별개다. 식별자 질의거나 모델이 없으면 null. 채우기가 도는 중이면 지금까지
/// 임베딩된 턴으로 답하고 진행률을 싣는다. 이 호출이 채우기를 깨운다.
#[tauri::command(async)]
pub async fn session_search_semantic_query(
    app: AppHandle,
    query: String,
    limit: Option<u32>,
) -> Result<Option<SessionSemanticResult>, IpcError> {
    if search_tokens::is_identifier_query(&query) || embed_server::installed_session_embed_model(&app).is_none() {
        return Ok(None);
    }
    let index = session_index(&app).await?;
    wake_session_embed_fill(&app, index);
    let limit = limit.unwrap_or(SESSION_SEMANTIC_DEFAULT_LIMIT).clamp(1, SESSION_SEARCH_MAX_LIMIT);
    let hits = if query.trim().is_empty() {
        Vec::new()
    } else {
        semantic::semantic_session_hits(index, SESSION_EMBED_MODEL.id, &query, limit, |inputs| {
            embed_server::session_embed_texts(&app, inputs)
        })
        .await
        .map_err(|(SessionEmbedError::Rejected(m) | SessionEmbedError::Unavailable(m))| IpcError::new(ErrorCode::Io, m))?
    };
    let embedding = semantic::session_embed_progress(index, SESSION_EMBED_MODEL.id).await.map_err(|e| index.db_error(e))?;
    Ok(Some(SessionSemanticResult { hits, embedding }))
}

/// 뜻 검색 모델(bge-m3, 635MB)을 받는다. llama-server 런타임이 없으면(로컬 LLM 을 한 번도 안 쓴 사람) 같은 흐름에서 먼저 받는다.
/// 진행 채널 메시지는 `llm_*` 다운로드와 같은 꼴(`{name, phase, percent, message}`) — name 은 런타임 "runtime"·"runtime-cpu",
/// 모델 "session-search-model". 취소는 `llm_download_cancel(name)`.
#[tauri::command(async)]
pub async fn session_search_model_download(
    app: AppHandle,
    state: State<'_, AppState>,
    on_progress: Channel<String>,
) -> Result<SessionSearchStatus, IpcError> {
    let backend = state.settings.read().unwrap_or_else(|e| e.into_inner()).llm_backend.clone();
    let art = acquire::spec_for_backend(&backend)
        .ok_or_else(|| IpcError::new(ErrorCode::ToolNotFound, text_db::llm_runtime_unsupported_platform()))?;
    if let Err(e) = acquire::ensure_runtime(&app, state.inner(), &art, &on_progress).await {
        let msg = e.to_string().replace('"', "'");
        acquire::send_progress(&on_progress, art.progress_name, "error", None, Some(&msg));
        return Err(e);
    }
    // 실패하면 error 진행은 download_model 이 보낸다.
    acquire::download_model(&app, state.inner(), &SESSION_EMBED_MODEL, SESSION_EMBED_PROGRESS_NAME, &on_progress).await?;
    let index = session_index(&app).await?;
    index.set_embed_error(None);
    wake_session_embed_fill(&app, index);
    session_search_status_of(&app, index).await
}

/// 임베딩 서버를 내리고 모델 파일을 지우고 저장된 벡터를 비운다 — 뜻 검색이 꺼진다.
#[tauri::command(async)]
pub async fn session_search_model_delete(app: AppHandle) -> Result<SessionSearchStatus, IpcError> {
    let index = session_index(&app).await?;
    {
        let _writers = index.stop_writers().await;
        embed_server::session_embed_model_remove(&app).await?;
        index_db::clear_session_embeddings(&index.pool).await.map_err(|e| index.db_error(e))?;
        index.set_embed_error(None);
    }
    session_search_status_of(&app, index).await
}

/// 색인 지우기 — 행을 전부 버리고 DB 파일도 줄인다. 갱신 · 채우기가 도는 중이면 다음 파일 · 묶음 앞에서 멈추게 하고 기다린다.
/// 다음 질의가 남아 있는 원본으로 다시 색인한다(원본이 지워진 턴은 돌아오지 않는다).
#[tauri::command(async)]
pub async fn session_search_index_reset(app: AppHandle) -> Result<SessionSearchStatus, IpcError> {
    let index = session_index(&app).await?;
    reset_session_index_now(index).await?;
    session_search_status_of(&app, index).await
}

async fn reset_session_index_now(index: &SessionIndex) -> Result<(), IpcError> {
    let _writers = index.stop_writers().await;
    index_db::reset_session_index(&index.pool).await.map_err(|e| index.db_error(e))?;
    *index.last_sync_end.lock().unwrap_or_else(|e| e.into_inner()) = None;
    index.set_embed_error(None);
    index.set_analysis_error(None);
    Ok(())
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
    // 설정 화면이 분석 진행을 보는 동안 멈춘 분석(사람 요청에 양보 뒤 끝남 등)을 다시 깨운다 — 돌고 있으면 아무 일도 없다.
    wake_session_analysis_fill(&app, index);
    session_search_status_of(&app, index).await
}

async fn session_search_status_of(app: &AppHandle, index: &SessionIndex) -> Result<SessionSearchStatus, IpcError> {
    let model = embed_server::installed_session_embed_model(app);
    // 방금 is_file 로 확인한 파일이라 stat 실패는 그사이 지워진 경합뿐 — 카탈로그 크기로 둔다.
    let mut st = session_index_status(index, model.map(|p| std::fs::metadata(p).map_or(SESSION_EMBED_MODEL.size, |m| m.len()))).await?;
    st.analysis_enabled = session_analysis_enabled(app);
    Ok(st)
}

/// `model_bytes` 가 Some 이면 모델이 설치돼 있다(뜻 검색 스위치 = 모델 파일).
async fn session_index_status(index: &SessionIndex, model_bytes: Option<u64>) -> Result<SessionSearchStatus, IpcError> {
    let (turns, files, db_bytes) = index_db::session_index_counts(&index.pool).await.map_err(|e| index.db_error(e))?;
    let (embedded_turns, _, _) = index_db::session_embed_counts(&index.pool, SESSION_EMBED_MODEL.id).await.map_err(|e| index.db_error(e))?;
    let (analyzed_turns, _) = index_db::session_analysis_counts(&index.pool, SESSION_ANALYSIS_VERSION).await.map_err(|e| index.db_error(e))?;
    Ok(SessionSearchStatus {
        turns,
        files,
        // 질의 응답의 indexing 과 같은 뜻 — 회차가 도는 중인가.
        indexing: index.running.load(Ordering::SeqCst),
        db_bytes,
        embedded_turns,
        model_installed: model_bytes.is_some(),
        model_bytes,
        embedding: index.embedding.load(Ordering::SeqCst),
        embed_error: index.embed_error.lock().unwrap_or_else(|e| e.into_inner()).clone(),
        // 설정은 앱 핸들이 있는 쪽(`session_search_status_of`)이 채운다.
        analysis_enabled: false,
        analyzing: index.analyzing.load(Ordering::SeqCst),
        analyzed_turns,
        analysis_error: index.analysis_error.lock().unwrap_or_else(|e| e.into_inner()).clone(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};
    use std::cell::RefCell;

    const A: &str = "11111111-1111-4111-8111-111111111111";
    const B: &str = "22222222-2222-4222-8222-222222222222";

    fn prompt(text: &str) -> Value {
        prompt_at(text, "2026-12-01T00:01:00.000Z")
    }

    fn prompt_at(text: &str, ts: &str) -> Value {
        json!({"type": "user", "isSidechain": false, "turnOrigin": "human", "timestamp": ts, "cwd": "F:\\repo",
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
    async fn session_search_index_appends_rebuilds_and_keeps_missing_files() {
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

        // 디스크에서 사라져도 행은 남고 sourceMissing 이 켜진다(Claude Code 가 지운 한 달 넘은 기록 — §12-4). cwd 는 색인할 때 적어 둔 값.
        let before_missing = turn_rows(&index).await;
        std::fs::remove_file(&file).unwrap();
        sync(&index, &root).await;
        assert_eq!(turn_rows(&index).await, before_missing, "행을 지우지 않는다");
        let hits = search(&index, "shrunkword").await;
        assert_eq!(hits.len(), 1);
        assert!(hits[0].source_missing);
        assert_eq!(hits[0].cwd.as_deref(), Some("F:\\repo"));
        let j = serde_json::to_value(&hits[0]).unwrap();
        assert_eq!((j["sourceMissing"].clone(), j["cwd"].clone()), (json!(true), json!("F:\\repo")));
        assert!(index_db::indexed_session_files(&index.pool).await.unwrap()[&file_key(&file)].source_missing);
        let (turns, files, bytes) = index_db::session_index_counts(&index.pool).await.unwrap();
        assert_eq!((turns, files), (1, 1));
        assert!(bytes > 0);

        // 같은 경로가 다시 생기면 꺼지고, 그 뒤는 size/mtime 대조가 맡는다.
        write_lines(&file, &[prompt("돌아온 returnedword")], false);
        sync(&index, &root).await;
        let back = search(&index, "returnedword").await;
        assert_eq!(back.len(), 1);
        assert!(!back[0].source_missing);
        assert!(!index_db::indexed_session_files(&index.pool).await.unwrap()[&file_key(&file)].source_missing);
    }

    /// Codex 가 안 쓰는 대화를 `.zst` 로 압축해도 같은 대화다 — 두 번 들어가지도, "원본 없음"이 되지도 않고, 이어서 열면 이어 읽는다.
    #[tokio::test]
    async fn session_search_compressed_codex_rollout_stays_one_session() {
        let dir = tempfile::tempdir().unwrap();
        let index = test_index(dir.path()).await;
        let home = dir.path().join("codex");
        let file = home.join("sessions/2026/12/01").join(format!("rollout-2026-12-01T00-00-00-{A}.jsonl"));
        let item = |kind: &str, text: &str| {
            json!({"timestamp": "2026-12-01T00:01:00.000Z", "type": "event_msg",
                "payload": {"type": "item_completed", "item": {"type": kind, "content": [{"type": "text", "text": text}]}}})
        };
        let meta = json!({"timestamp": "2026-12-01T00:00:00.000Z", "type": "session_meta",
            "payload": {"id": A, "cwd": "F:\\repo", "originator": "codex-tui", "source": "vscode", "thread_source": "user"}});
        write_lines(&file, &[meta, item("UserMessage", "첫 firstword"), item("AgentMessage", "첫 답"), item("UserMessage", "둘째 secondword")], false);
        let sync = || async {
            if let Some(job) = begin_session_sync(&index, None, Some(&home)).await.unwrap() {
                run_session_sync(&index, job).await.unwrap();
            }
            let hits = search(&index, "secondword").await;
            assert_eq!(hits.iter().map(|h| (h.turn_no, h.source_missing)).collect::<Vec<_>>(), [(1, false)]);
            turn_rows(&index).await.into_iter().map(|(_, no, text)| (no, text)).collect::<Vec<_>>()
        };
        let before = sync().await;
        assert_eq!(before.len(), 2);

        let all = read_session_turns(&file, SessionAgent::Codex, 0, 0).unwrap();
        let body = std::fs::read(&file).unwrap();
        let zst = file.with_extension("jsonl.zst");
        std::fs::write(&zst, zstd::encode_all(&body[..], 3).unwrap()).unwrap();
        std::fs::remove_file(&file).unwrap();
        assert_eq!(read_session_turns(&zst, SessionAgent::Codex, all[1].start_offset, 1).unwrap(), all[1..], "위치는 푼 뒤의 바이트");
        assert_eq!(sync().await, before);
        assert_eq!(index_db::session_index_counts(&index.pool).await.unwrap().1, 1, "파일 하나");

        std::fs::write(&file, &body).unwrap();
        std::fs::remove_file(&zst).unwrap();
        write_lines(&file, &[item("AgentMessage", "둘째 답"), item("UserMessage", "셋째")], true);
        assert_eq!(sync().await, [before[0].clone(), (1, "둘째 secondword\n둘째 답".into()), (2, "셋째\n".into())]);
    }

    fn file_key(path: &Path) -> String {
        path.to_string_lossy().into_owned()
    }

    // ── M2 임베딩 — 임베딩 호출을 가짜 함수로 주입해 llama 없이 결정적으로 시험한다 ──

    const FAKE_WORDS: &[&str] = &["apple", "banana", "cherry", "durian"];

    /// 낱말마다 축 하나 — 같은 낱말을 가진 글끼리 내적이 크다. 마지막 축은 0 벡터를 피하는 작은 값.
    fn fake_vec(text: &str) -> Vec<f32> {
        let mut v = vec![0.0; embed_server::SESSION_EMBED_DIM];
        for (i, w) in FAKE_WORDS.iter().enumerate() {
            if text.contains(w) {
                v[i] = 1.0;
            }
        }
        v[embed_server::SESSION_EMBED_DIM - 1] = 0.01;
        v
    }

    type FakeEmbedOut = std::future::Ready<Result<Vec<Vec<f32>>, SessionEmbedError>>;

    /// 받은 입력을 기록하는 가짜 임베딩. `reject` 가 든 입력이 있으면 서버가 거절한다(묶음째로도, 하나만 보내도).
    fn fake_embed<'a>(calls: &'a RefCell<Vec<Vec<String>>>, reject: &'a str) -> impl FnMut(Vec<String>) -> FakeEmbedOut + 'a {
        move |inputs| {
            calls.borrow_mut().push(inputs.clone());
            std::future::ready(if !reject.is_empty() && inputs.iter().any(|t| t.contains(reject)) {
                Err(SessionEmbedError::Rejected("input is too large".into()))
            } else {
                Ok(inputs.iter().map(|t| fake_vec(t)).collect())
            })
        }
    }

    /// 턴 n 의 프롬프트에 낱말 FAKE_WORDS[n % 4], 시각은 n 분 — 최신 = 큰 n.
    fn fruit_session(n: u32) -> Vec<Value> {
        (0..n)
            .flat_map(|i| {
                let word = FAKE_WORDS[i as usize % FAKE_WORDS.len()];
                [prompt_at(&format!("질문{i} {word}"), &format!("2026-12-01T00:{i:02}:00.000Z")), reply("답")]
            })
            .collect()
    }

    fn turn_nos(calls: &[String]) -> Vec<u32> {
        calls.iter().map(|t| t.trim_start_matches("질문").split(' ').next().unwrap().parse().unwrap()).collect()
    }

    async fn embed_rows(index: &SessionIndex) -> Vec<(i64, Option<Vec<u8>>, Option<String>)> {
        sqlx::query_as("SELECT turn_no, embedding, embed_model FROM turn ORDER BY turn_no").fetch_all(&index.pool).await.unwrap()
    }

    #[tokio::test]
    async fn session_search_embed_fill_newest_first_and_semantic_top_by_dot() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("projects");
        let mut index = test_index(dir.path()).await;
        index.embed_retry_interval = Duration::ZERO;
        let file = root.join("F--repo").join(format!("{A}.jsonl"));
        let mut lines = fruit_session(10);
        lines.extend([prompt_at("질문10 banana cherry", "2026-12-01T00:10:00.000Z"), reply("답")]);
        write_lines(&file, &lines, false);
        sync(&index, &root).await;

        let calls = RefCell::new(Vec::new());
        fill_session_embeddings(&index, "m1", fake_embed(&calls, "")).await;
        let got: Vec<Vec<u32>> = calls.borrow().iter().map(|c| turn_nos(c)).collect();
        assert_eq!(got, [vec![10, 9, 8, 7, 6, 5, 4, 3], vec![2, 1, 0]], "최신 턴부터, {}턴 묶음", semantic::SESSION_EMBED_BATCH);
        let rows = embed_rows(&index).await;
        assert!(rows.iter().all(|(_, e, m)| e.as_ref().is_some_and(|b| b.len() == 4 * 1024) && m.as_deref() == Some("m1")));
        // BLOB 왕복 — 저장된 것은 정규화한 벡터 그대로다.
        let want = semantic::normalize_session_embedding(fake_vec("질문9 banana")).unwrap();
        assert_eq!(index_db::decode_session_embedding(rows[9].1.as_ref().unwrap()), want);
        assert_eq!(index_db::encode_session_embedding(&want).len(), 4096);
        assert_eq!(index.embed_error.lock().unwrap_or_else(|e| e.into_inner()).clone(), None);

        // 다 했으면 부르지 않는다.
        calls.borrow_mut().clear();
        fill_session_embeddings(&index, "m1", fake_embed(&calls, "")).await;
        assert!(calls.borrow().is_empty());
        assert_eq!(semantic::session_embed_progress(&index, "m1").await.unwrap(), None);

        // 내적 상위 순: banana 만 든 턴(9·5·1 — 같은 점수는 최신 행부터)이 banana+cherry 턴(10, 내적 0.71)보다 앞선다.
        let hits = semantic::semantic_session_hits(&index, "m1", "banana", 4, fake_embed(&calls, "")).await.unwrap();
        assert_eq!(hits.iter().map(|h| h.turn_no).collect::<Vec<_>>(), [9, 5, 1, 10]);
        assert_eq!((hits[0].session_id.as_str(), hits[0].cwd.as_deref(), hits[0].match_snippet.as_deref()), (A, Some("F:\\repo"), None));

        // 증분 갱신이 마지막 턴을 다시 만들면 그 턴만 다시 대상이 된다.
        write_lines(&file, &[reply("덧붙인 답")], true);
        sync(&index, &root).await;
        assert_eq!(semantic::session_embed_progress(&index, "m1").await.unwrap(), Some(SessionSearchIndexing { done: 10, total: 11 }));
        calls.borrow_mut().clear();
        fill_session_embeddings(&index, "m1", fake_embed(&calls, "")).await;
        assert_eq!(calls.borrow().iter().map(|c| turn_nos(c)).collect::<Vec<_>>(), [vec![10]]);

        // 모델이 바뀌면 전부 다시.
        calls.borrow_mut().clear();
        fill_session_embeddings(&index, "m2", fake_embed(&calls, "")).await;
        assert_eq!(calls.borrow().iter().map(Vec::len).sum::<usize>(), 11);
        assert_eq!(index_db::session_embed_counts(&index.pool, "m1").await.unwrap(), (0, 0, 11));

        // 모델 삭제는 임베딩을 비운다 — 상태의 embeddedTurns 도 0.
        assert_eq!(session_index_status(&index, Some(1)).await.unwrap().embedded_turns, 0, "상태는 지금 모델(bge-m3) 기준");
        index_db::clear_session_embeddings(&index.pool).await.unwrap();
        assert!(embed_rows(&index).await.iter().all(|(_, e, m)| e.is_none() && m.is_none()));
        assert_eq!(index_db::session_embed_counts(&index.pool, "m2").await.unwrap(), (0, 0, 11));
    }

    /// 거절된 입력은 그 턴만 건너뜀으로 표시돼 다시 보내지 않고 뜻 검색에서 빠진다. 둘 이상 묶음이 전부 거절되면 서버 탓 — 아무것도
    /// 건너뜀으로 굳히지 않고 사유를 남기며, 재시도 간격 안에는 다시 돌지 않는다.
    #[tokio::test]
    async fn session_search_embed_fill_skips_rejected_input_but_not_a_broken_server() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("projects");
        let mut index = test_index(dir.path()).await;
        index.embed_retry_interval = Duration::ZERO;
        let file = root.join("F--repo").join(format!("{A}.jsonl"));
        write_lines(&file, &[prompt("apple 하나"), reply("답"), prompt("toolong apple"), reply("답"), prompt("apple 셋"), reply("답")], false);
        sync(&index, &root).await;

        let calls = RefCell::new(Vec::new());
        fill_session_embeddings(&index, "m1", fake_embed(&calls, "toolong")).await;
        assert_eq!(calls.borrow().iter().map(Vec::len).collect::<Vec<_>>(), [3, 1, 1, 1], "묶음이 거절되면 하나씩");
        let rows = embed_rows(&index).await;
        assert_eq!(rows.iter().map(|(_, e, m)| (e.is_some(), m.as_deref())).collect::<Vec<_>>(), [
            (true, Some("m1")),
            (false, Some("m1")),
            (true, Some("m1"))
        ]);
        calls.borrow_mut().clear();
        fill_session_embeddings(&index, "m1", fake_embed(&calls, "toolong")).await;
        assert!(calls.borrow().is_empty(), "건너뛴 턴 때문에 다시 부르지 않는다");
        let hits = semantic::semantic_session_hits(&index, "m1", "apple", 10, fake_embed(&calls, "")).await.unwrap();
        assert_eq!(hits.iter().map(|h| h.turn_no).collect::<Vec<_>>(), [2, 0], "건너뛴 턴은 검색에서 빠진다");
        assert_eq!(semantic::session_embed_progress(&index, "m1").await.unwrap(), None);

        // 묶음 전부가 거절 = 서버 탓.
        let dir2 = tempfile::tempdir().unwrap();
        let root2 = dir2.path().join("projects");
        let mut broken = test_index(dir2.path()).await;
        broken.embed_retry_interval = Duration::from_secs(3600);
        write_lines(&root2.join("F--repo").join(format!("{A}.jsonl")), &[prompt("toolong 1"), reply("답"), prompt("toolong 2"), reply("답")], false);
        sync(&broken, &root2).await;
        calls.borrow_mut().clear();
        fill_session_embeddings(&broken, "m1", fake_embed(&calls, "toolong")).await;
        assert!(embed_rows(&broken).await.iter().all(|(_, _, m)| m.is_none()), "건너뜀으로 굳히지 않는다");
        let status = session_index_status(&broken, Some(1)).await.unwrap();
        assert!(status.embed_error.as_deref().is_some_and(|e| e.contains("too large")), "{:?}", status.embed_error);
        assert!((status.model_installed, status.embedding) == (true, false));
        calls.borrow_mut().clear();
        fill_session_embeddings(&broken, "m1", fake_embed(&calls, "")).await;
        assert!(calls.borrow().is_empty(), "재시도 간격 안에는 다시 돌지 않는다(뜨거운 재시도 없음)");
    }

    /// 모델 삭제(문을 쓰기로 잡고 벡터를 비움)가 채우기 도중에 와도, 채우기는 그 묶음 뒤에 멈춰 비운 뒤에 다시 쓰지 않는다. 세대 확인을
    /// 빼면 채우기가 문을 다시 잡아 남은 턴 · 첫 묶음까지 다시 채워 빨개진다.
    #[tokio::test]
    async fn session_search_embed_fill_stops_when_model_is_deleted_mid_batch() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("projects");
        let mut index = test_index(dir.path()).await;
        index.embed_retry_interval = Duration::ZERO;
        write_lines(&root.join("F--repo").join(format!("{A}.jsonl")), &fruit_session(10), false);
        sync(&index, &root).await;

        // 묶음은 release 가 열릴 때까지 멈춰 있다. 한 번 열면 계속 열려 있다(멈추지 못한 채우기가 매달리지 않고 빨개지게).
        let release = tokio::sync::Semaphore::new(0);
        let entered = tokio::sync::Notify::new();
        let slow_embed = |inputs: Vec<String>| {
            let (release, entered) = (&release, &entered);
            async move {
                entered.notify_one();
                release.acquire().await.expect("세마포어는 닫지 않는다").forget();
                Ok::<_, SessionEmbedError>(inputs.iter().map(|t| fake_vec(t)).collect())
            }
        };
        let delete = async {
            entered.notified().await;
            let writers = index.stop_writers();
            tokio::pin!(writers);
            // 쓰기 문은 묶음이 끝나야 열린다 — 그동안 묶음을 풀어 준다.
            tokio::select! {
                _ = &mut writers => panic!("묶음이 도는 중에 쓰기 문이 열리면 안 된다"),
                _ = tokio::time::sleep(Duration::from_millis(50)) => release.add_permits(64),
            }
            let _w = writers.await;
            index_db::clear_session_embeddings(&index.pool).await.unwrap();
        };
        tokio::join!(fill_session_embeddings(&index, "m1", slow_embed), delete);
        assert_eq!(index_db::session_embed_counts(&index.pool, "m1").await.unwrap(), (0, 0, 10));
        assert!(!index.embedding.load(Ordering::SeqCst));
    }

    /// 색인 지우기: 행이 0 이 되고 DB 파일(본 파일 + WAL)이 실제로 줄며, 다음 동기화가 남아 있는 원본으로 다시 채운다. 원본이 지워진
    /// 턴은 돌아오지 않는다.
    #[tokio::test]
    async fn session_search_index_reset_empties_and_shrinks_then_resyncs() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("projects");
        let index = test_index(dir.path()).await;
        let filler = "채움 글 padding ".repeat(400);
        for n in 0..30 {
            let id = format!("{n:08}-1111-4111-8111-111111111111");
            write_lines(&root.join("F--repo").join(format!("{id}.jsonl")), &[prompt(&format!("질문 {n} keepword")), reply(&filler)], false);
        }
        let gone = root.join("F--repo").join(format!("{B}.jsonl"));
        write_lines(&gone, &[prompt("사라질 goneword"), reply("답")], false);
        sync(&index, &root).await;
        std::fs::remove_file(&gone).unwrap();
        sync(&index, &root).await;
        assert_eq!(search(&index, "goneword").await.len(), 1, "원본이 지워져도 남아 있다");
        let disk = || {
            let db = dir.path().join("s.db");
            let wal = dir.path().join("s.db-wal");
            std::fs::metadata(&db).map_or(0, |m| m.len()) + std::fs::metadata(&wal).map_or(0, |m| m.len())
        };
        let before = disk();

        reset_session_index_now(&index).await.unwrap();
        let (turns, files, _) = index_db::session_index_counts(&index.pool).await.unwrap();
        assert_eq!((turns, files), (0, 0));
        let after = disk();
        assert!(after < before / 2, "디스크가 실제로 줄어야 한다: {before} → {after}");
        assert!(!index.synced_recently(), "다음 질의가 바로 다시 나열한다");

        sync(&index, &root).await;
        assert_eq!(search(&index, "keepword").await.len(), 30);
        assert!(search(&index, "goneword").await.is_empty(), "원본이 없는 턴은 돌아오지 않는다");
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
        assert_eq!(
            index.indexing(),
            Some(SessionSearchIndexing { done: 0, total: 0 }),
            "나열 중(total 0)에도 Some — 그 구간에 온 질의도 화면이 다시 묻게"
        );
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

    /// 실기 측정에 쓸 llama-server — `GPV_LLAMA_SERVER`, 없으면 이 PC 에 설치된 앱(dev · 설치본)의 런타임. 읽어 실행만 한다.
    fn real_machine_llama_server() -> Option<PathBuf> {
        if let Some(p) = std::env::var_os("GPV_LLAMA_SERVER") {
            return Some(PathBuf::from(p));
        }
        let art = acquire::runtime_spec()?;
        let local = PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
        ["com.greathoon.gitpervisor.dev", "com.greathoon.gitpervisor"].iter().find_map(|id| {
            let dir = local.join(id).join("llm").join(art.dir);
            let exe = dir.join(art.exe_rel);
            (dir.join(".ok").is_file() && exe.is_file()).then_some(exe)
        })
    }

    /// 질문 번호 = 중요도(10 넘으면 10), 사실은 모든 턴이 같은 키(`favorite_fruit`)에 그 턴의 과일 — 같은 작업 경로라 가장 나중 턴만
    /// 지금 값이다. "rotten" 이 든 턴은 읽지 못한 답, "busy" 는 사람 요청이 쓰는 중(한 번만), "down" 은 서버 없음.
    fn fake_analyze<'a>(
        calls: &'a RefCell<Vec<String>>,
        busy_once: &'a std::cell::Cell<bool>,
    ) -> impl FnMut(String) -> std::future::Ready<Result<analysis::SessionTurnAnalysis, SessionAnalysisError>> + 'a {
        move |text: String| {
            calls.borrow_mut().push(text.clone());
            let first = text.lines().next().unwrap_or_default().to_string();
            let out = if first.contains("down") {
                Err(SessionAnalysisError::Unavailable("server down".into()))
            } else if first.contains("busy") && busy_once.replace(false) {
                Err(SessionAnalysisError::Busy)
            } else if first.contains("rotten") {
                Err(SessionAnalysisError::Unreadable("not json".into()))
            } else {
                let no: f32 = first.trim_start_matches("질문").split(' ').next().unwrap().parse().unwrap();
                let word = first.split(' ').nth(1).unwrap_or_default().to_string();
                Ok(analysis::SessionTurnAnalysis {
                    importance: no.min(10.0),
                    facts: vec![SessionFact { key: "favorite_fruit".into(), value: word }],
                })
            };
            std::future::ready(out)
        }
    }

    async fn analysis_rows(index: &SessionIndex) -> Vec<(i64, Option<f64>, Option<i64>)> {
        sqlx::query_as("SELECT turn_no, importance, analysis_version FROM turn ORDER BY turn_no").fetch_all(&index.pool).await.unwrap()
    }

    #[tokio::test]
    async fn session_analysis_fill_newest_first_and_hits_carry_importance_and_facts() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("projects");
        let index = test_index(dir.path()).await;
        let file = root.join("F--repo").join(format!("{A}.jsonl"));
        let mut lines = fruit_session(4);
        lines.extend([prompt_at("질문4 rotten", "2026-12-01T00:04:30.000Z"), reply("답")]);
        lines.extend([prompt_at("질문5 busy", "2026-12-01T00:05:00.000Z"), reply("답")]);
        write_lines(&file, &lines, false);
        sync(&index, &root).await;

        let (calls, busy) = (RefCell::new(Vec::new()), std::cell::Cell::new(true));
        fill_session_analysis(&index, || true, Duration::ZERO, fake_analyze(&calls, &busy)).await;
        let asked: Vec<String> = calls.borrow().iter().map(|t| t.lines().next().unwrap().to_string()).collect();
        assert_eq!(asked[..2], ["질문5 busy", "질문5 busy"], "사람 요청이 쓰는 중이면 쉬고 같은 턴을 다시 묻는다");
        assert_eq!(asked[2], "질문4 rotten", "최신 턴부터");
        assert_eq!(asked.len(), 7);
        let rows = analysis_rows(&index).await;
        assert!(rows.iter().all(|(_, _, v)| *v == Some(SESSION_ANALYSIS_VERSION)), "{rows:?}");
        assert_eq!(rows[4].1, None, "읽지 못한 답은 중요도 없이 처리 표시만");
        assert_eq!(rows[3].1, Some(3.0));
        assert_eq!(index.analysis_error.lock().unwrap_or_else(|e| e.into_inner()).clone(), None);
        let st = session_index_status(&index, None).await.unwrap();
        assert_eq!((st.analyzed_turns, st.turns, st.analyzing), (6, 6, false));

        // 다 했으면 부르지 않는다.
        calls.borrow_mut().clear();
        fill_session_analysis(&index, || true, Duration::ZERO, fake_analyze(&calls, &busy)).await;
        assert!(calls.borrow().is_empty());

        // 검색 결과(키워드 · 뜻 둘 다)에 중요도와 사실이 붙는다.
        let hits = search(&index, "질문3").await;
        let hit = hits.iter().find(|h| h.turn_no == 3).expect("질문3 턴");
        assert_eq!(hit.importance, Some(3.0));
        assert_eq!(hit.facts, [SessionFact { key: "favorite_fruit".into(), value: FAKE_WORDS[3].into() }]);
        let ids: Vec<i64> = sqlx::query_scalar("SELECT id FROM turn WHERE turn_no IN (1, 4) ORDER BY turn_no DESC").fetch_all(&index.pool).await.unwrap();
        let by_id = index_db::session_turn_hits(&index.pool, &ids).await.unwrap();
        assert_eq!(by_id.iter().map(|h| (h.turn_no, h.importance, h.facts.len())).collect::<Vec<_>>(), [(4, None, 0), (1, Some(1.0), 1)]);

        // 사실: 같은 작업 경로 · 같은 키면 가장 나중 턴(질문3 — 4·5 는 사실이 없거나 busy 뒤 값)만 지금 값이다.
        let current = index_db::query_session_facts(&index.pool, None, false, 50).await.unwrap();
        assert_eq!(current.len(), 1, "{current:?}");
        assert_eq!((current[0].turn_no, current[0].superseded, current[0].cwd.as_deref()), (5, false, Some("F:\\repo")));
        let all = index_db::query_session_facts(&index.pool, None, true, 50).await.unwrap();
        assert_eq!(all.iter().map(|r| (r.turn_no, r.superseded)).collect::<Vec<_>>(), [(5, false), (3, true), (2, true), (1, true), (0, true)]);
        let needle = FAKE_WORDS[2];
        let found = index_db::query_session_facts(&index.pool, Some(needle), true, 50).await.unwrap();
        assert_eq!(found.iter().map(|r| r.turn_no).collect::<Vec<_>>(), [2], "키 · 값의 부분 문자열");
        assert!(index_db::query_session_facts(&index.pool, Some("%"), true, 50).await.unwrap().is_empty(), "LIKE 와일드카드는 글자 그대로");

        // 증분 갱신이 마지막 턴을 다시 만들면 그 턴의 분석 · 사실도 같이 지워지고 다시 대상이 된다.
        write_lines(&file, &[reply("덧붙인 답")], true);
        sync(&index, &root).await;
        let fact_turns: Vec<i64> =
            sqlx::query_scalar("SELECT t.turn_no FROM turn_fact fa JOIN turn t ON t.id = fa.turn_id ORDER BY t.turn_no").fetch_all(&index.pool).await.unwrap();
        assert_eq!(fact_turns, [0, 1, 2, 3], "다시 만든 턴의 사실은 남지 않는다");
        let orphans: i64 = sqlx::query_scalar("SELECT count(*) FROM turn_fact WHERE turn_id NOT IN (SELECT id FROM turn)").fetch_one(&index.pool).await.unwrap();
        assert_eq!(orphans, 0);
        calls.borrow_mut().clear();
        fill_session_analysis(&index, || true, Duration::ZERO, fake_analyze(&calls, &busy)).await;
        assert_eq!(calls.borrow().len(), 1);

        // 색인 지우기는 사실까지 비운다.
        reset_session_index_now(&index).await.unwrap();
        let facts: i64 = sqlx::query_scalar("SELECT count(*) FROM turn_fact").fetch_one(&index.pool).await.unwrap();
        assert_eq!(facts, 0);
    }

    /// 서버를 못 쓰면 멈추고 사유를 남기며 재시도 간격 안에는 다시 돌지 않는다. 설정을 끄면 다음 턴 앞에서 멈춘다.
    #[tokio::test]
    async fn session_analysis_fill_stops_on_unavailable_server_and_when_disabled() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("projects");
        let mut index = test_index(dir.path()).await;
        let file = root.join("F--repo").join(format!("{A}.jsonl"));
        let mut lines = fruit_session(3);
        lines.extend([prompt_at("질문3 down", "2026-12-01T00:03:00.000Z"), reply("답")]);
        write_lines(&file, &lines, false);
        sync(&index, &root).await;
        let (calls, busy) = (RefCell::new(Vec::new()), std::cell::Cell::new(false));

        fill_session_analysis(&index, || true, Duration::ZERO, fake_analyze(&calls, &busy)).await;
        assert_eq!(calls.borrow().len(), 1);
        assert_eq!(index.analysis_error.lock().unwrap_or_else(|e| e.into_inner()).as_deref(), Some("server down"));
        assert!(analysis_rows(&index).await.iter().all(|(_, _, v)| v.is_none()), "서버 탓이면 아무 턴도 처리 표시하지 않는다");
        calls.borrow_mut().clear();
        fill_session_analysis(&index, || true, Duration::ZERO, fake_analyze(&calls, &busy)).await;
        assert!(calls.borrow().is_empty(), "재시도 간격 안");

        // 문제의 턴을 처리된 것으로 치우고, 첫 턴 뒤에 꺼지는 설정으로 돌린다.
        index.analysis_retry_interval = Duration::ZERO;
        sqlx::query("UPDATE turn SET analysis_version = ?1 WHERE turn_no = 3").bind(SESSION_ANALYSIS_VERSION).execute(&index.pool).await.unwrap();
        let asked = std::cell::Cell::new(0);
        let enabled = || asked.get() == 0;
        let mut inner = fake_analyze(&calls, &busy);
        fill_session_analysis(&index, enabled, Duration::ZERO, |t| {
            asked.set(asked.get() + 1);
            inner(t)
        })
        .await;
        assert_eq!(asked.get(), 1, "끈 뒤에는 묻지 않는다");
        assert_eq!(index.analysis_error.lock().unwrap_or_else(|e| e.into_inner()).clone(), None, "끝까지 못 돌아도 끈 것은 실패가 아니다");
    }

    /// 세션 분석 실기 — 이 PC 의 실제 세션을 **임시 폴더의 DB** 에 색인하고 최신 턴 N 개(기본 12)를 앱과 같은 요청(`background_json_request`)
    /// · 파싱으로 분석해 중요도 · 사실 · 턴당 시간을 찍는다. 대상은 둘 중 하나:
    /// - 외부 서버: `GPV_SESSION_ANALYSIS_URL=http://host:port/v1 GPV_SESSION_ANALYSIS_EXT_MODEL=<모델 이름> GPV_SESSION_ANALYSIS_KEY=<키>`
    /// - 로컬: `GPV_SESSION_ANALYSIS_MODEL=<채팅 모델.gguf>` — llama-server 를 띄운다. 여유 메모리 12GB 미만이면 돌지 않는다.
    /// `[GPV_SESSION_ANALYSIS_TURNS=12] cargo test --lib session_analysis_real_machine -- --ignored --nocapture`
    #[tokio::test(flavor = "multi_thread")]
    #[ignore]
    async fn session_analysis_real_machine() {
        let want: u32 = std::env::var("GPV_SESSION_ANALYSIS_TURNS").ok().and_then(|v| v.parse().ok()).unwrap_or(12);
        let dir = tempfile::tempdir().unwrap();
        let index = test_index(dir.path()).await;
        let claude_root = claude_config_dir().map(|d| d.join("projects"));
        if let Some(job) = begin_session_sync(&index, claude_root.as_deref(), codex_sessions::codex_home().as_deref()).await.unwrap() {
            run_session_sync(&index, job).await.unwrap();
        }

        let (base, key, model_name, _session) = if let Ok(url) = std::env::var("GPV_SESSION_ANALYSIS_URL") {
            let base = url.trim_end_matches('/').trim_end_matches("/v1").to_string();
            let model = std::env::var("GPV_SESSION_ANALYSIS_EXT_MODEL").expect("GPV_SESSION_ANALYSIS_EXT_MODEL");
            println!("외부 서버 {base} · 모델 {model}");
            (base, std::env::var("GPV_SESSION_ANALYSIS_KEY").ok(), model, None)
        } else {
            let model = PathBuf::from(std::env::var_os("GPV_SESSION_ANALYSIS_MODEL").expect("GPV_SESSION_ANALYSIS_MODEL 또는 _URL"));
            let exe = real_machine_llama_server().expect("llama-server 런타임을 못 찾음 — GPV_LLAMA_SERVER 로 지정");
            let mut sys = sysinfo::System::new();
            sys.refresh_memory();
            let free_gb = sys.available_memory() as f64 / (1u64 << 30) as f64;
            assert!(free_gb >= 12.0, "여유 메모리 {free_gb:.1}GB < 12GB — 돌리지 않는다");
            let size = std::fs::metadata(&model).unwrap().len();
            let silent = Channel::new(|_| Ok(()));
            let t = Instant::now();
            let session = crate::llm::server::launch_session(
                &exe, &model, "analysis-test", 99, 8192, crate::llm::server::llama_threads(), size, &[], &silent,
            )
            .await
            .map_err(|(e, log, _, _)| format!("{e}\n{log}"))
            .unwrap();
            println!("모델 {} 기동 {:?} (free {free_gb:.1}GB)", model.display(), t.elapsed());
            let base = format!("http://127.0.0.1:{}", session.port());
            let key = Some(session.api_key().to_string());
            (base, key, "analysis-test".to_string(), Some(session))
        };

        let asked = std::cell::Cell::new(0u32);
        let (times, unreadable) = (RefCell::new(Vec::new()), std::cell::Cell::new(0u32));
        let t = Instant::now();
        let filled = analysis::run_session_analysis_fill(&index, || asked.get() < want, Duration::from_secs(1), |text: String| {
            asked.set(asked.get() + 1);
            let (base, key, model_name) = (base.clone(), key.clone(), model_name.clone());
            let (times, unreadable) = (&times, &unreadable);
            async move {
                let t = Instant::now();
                let reply = crate::llm::chat::background_json_request(
                    &base,
                    key.as_deref(),
                    &model_name,
                    &analysis::session_analysis_messages(&text),
                    &analysis::session_analysis_schema(),
                    analysis::SESSION_ANALYSIS_MAX_TOKENS,
                )
                .await
                .map_err(SessionAnalysisError::Unavailable)?;
                times.borrow_mut().push(t.elapsed());
                let parsed = analysis::parse_session_turn_analysis(&reply);
                let prompt: String = text.lines().next().unwrap_or_default().chars().take(70).collect();
                match &parsed {
                    Ok(a) => {
                        println!("\n[{:>4.1}] {prompt}  ({:?})", a.importance, t.elapsed());
                        for f in &a.facts {
                            println!("       {} = {}", f.key, f.value);
                        }
                    }
                    Err(e) => {
                        unreadable.set(unreadable.get() + 1);
                        println!("\n[읽기 실패] {prompt}: {e}\n  답: {}", reply.chars().take(300).collect::<String>());
                    }
                }
                parsed.map_err(SessionAnalysisError::Unreadable)
            }
        })
        .await;
        let mut times = times.into_inner();
        times.sort();
        println!(
            "\n결과 {filled:?}: {} 턴, 읽기 실패 {} · 턴당 p50 {:?} · 최대 {:?} · 전체 {:?}",
            asked.get(),
            unreadable.get(),
            times.get(times.len() / 2),
            times.last(),
            t.elapsed()
        );
        let current = index_db::query_session_facts(&index.pool, None, false, 200).await.unwrap();
        println!("지금 값 사실 {}개", current.len());
        index.pool.close().await;
    }

    /// 뜻 검색 실기 측정 — 이 PC 의 실제 세션을 **임시 폴더의 DB** 에 색인하고, 설치된 llama-server 로 bge-m3 를 띄워 ① 기동~첫 응답
    /// ② 채우기 처리량 ③ 뜻 질의 지연 ④ `tests/bench/session-search/queries.json` 자연어 질의(gold 있는 것)의 상위 3건 적중을 뜻 검색 대
    /// 키워드로 잰다. 여유 메모리 4GB 미만이면 돌지 않는다. 끝나면 서버를 내린다(Drop).
    /// `GPV_SESSION_EMBED_MODEL=<bge-m3-q8_0.gguf> cargo test --lib session_search_real_machine_semantic -- --ignored --nocapture`
    #[tokio::test(flavor = "multi_thread")]
    #[ignore]
    async fn session_search_real_machine_semantic() {
        let model = PathBuf::from(std::env::var_os("GPV_SESSION_EMBED_MODEL").expect("GPV_SESSION_EMBED_MODEL=<bge-m3-q8_0.gguf>"));
        let exe = real_machine_llama_server().expect("llama-server 런타임을 못 찾음 — GPV_LLAMA_SERVER 로 지정");
        let mut sys = sysinfo::System::new();
        sys.refresh_memory();
        let free_gb = sys.available_memory() as f64 / (1u64 << 30) as f64;
        assert!(free_gb >= 4.0, "여유 메모리 {free_gb:.1}GB < 4GB — 돌리지 않는다");
        println!("exe={} free={free_gb:.1}GB", exe.display());

        let dir = tempfile::tempdir().unwrap();
        let index = test_index(dir.path()).await;
        let claude_root = claude_config_dir().map(|d| d.join("projects"));
        let codex_home = codex_sessions::codex_home();
        let t = Instant::now();
        if let Some(job) = begin_session_sync(&index, claude_root.as_deref(), codex_home.as_deref()).await.unwrap() {
            run_session_sync(&index, job).await.unwrap();
        }
        let (turns, files, _) = index_db::session_index_counts(&index.pool).await.unwrap();
        println!("index files={files} turns={turns} ({:?})", t.elapsed());

        let size = std::fs::metadata(&model).unwrap().len();
        let extra: Vec<String> =
            embed_server::session_embed_server_args().into_iter().chain(embed_server::session_embed_gpu_args()).collect();
        let silent = Channel::new(|_| Ok(()));
        let t = Instant::now();
        let session = crate::llm::server::launch_session(
            &exe, &model, SESSION_EMBED_MODEL.id, 99, 2048, crate::llm::server::llama_threads(), size, &extra, &silent,
        )
        .await
        .map_err(|(e, log, _, _)| format!("{e}\n{log}"))
        .unwrap();
        let (base, key) = (format!("http://127.0.0.1:{}", session.port()), session.api_key().to_string());
        let first = embed_server::session_embed_request(&base, &key, &["첫 요청".to_string()]).await;
        println!("① 기동~첫 응답 {:?} (pid={}, ok={}, extra={extra:?})", t.elapsed(), session.pid(), first.is_ok());

        let embed = |inputs: Vec<String>| {
            let (b, k) = (base.clone(), key.clone());
            async move { embed_server::session_embed_request(&b, &k, &inputs).await }
        };
        let t = Instant::now();
        let filled = semantic::run_session_embed_fill(&index, SESSION_EMBED_MODEL.id, embed).await;
        let secs = t.elapsed().as_secs_f64();
        let (embedded, processed, total) = index_db::session_embed_counts(&index.pool, SESSION_EMBED_MODEL.id).await.unwrap();
        println!(
            "② 채우기 {filled:?}: 임베딩 {embedded} · 건너뜀 {} · 전체 {total} — {secs:.1}초, {:.1}턴/초",
            processed - embedded,
            f64::from(embedded) / secs
        );

        let t = Instant::now();
        let vecs = index_db::session_embeddings(&index.pool, SESSION_EMBED_MODEL.id).await.unwrap();
        let read = t.elapsed();
        let q = semantic::normalize_session_embedding(fake_vec("x")).unwrap();
        let t = Instant::now();
        std::hint::black_box(semantic::session_top_by_dot(&q, &vecs, 20));
        println!("③ 벡터 읽기 {}개({:.1}MB) {read:?} · 전수 내적 {:?}", vecs.len(), (vecs.len() * 4096) as f64 / 1e6, t.elapsed());

        let bench_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/bench/session-search/queries.json");
        let bench: Value = serde_json::from_str(&std::fs::read_to_string(&bench_path).unwrap()).unwrap();
        let hit_key = |h: &SessionSearchHit| format!("{}:{}", h.session_id, h.turn_no);
        let (mut lat, mut n, mut sem_hits, mut kw_hits) = (Vec::new(), 0, 0, 0);
        for q in bench["A"].as_array().unwrap() {
            let text = q["text"].as_str().unwrap();
            let gold: HashSet<String> = q["gold"].as_array().unwrap().iter().filter_map(|g| g.as_str().map(str::to_owned)).collect();
            let t = Instant::now();
            let sem = semantic::semantic_session_hits(&index, SESSION_EMBED_MODEL.id, text, 3, embed).await.unwrap();
            lat.push(t.elapsed());
            if gold.is_empty() {
                continue;
            }
            let kw = query_session_index(&index, text, 3).await.unwrap();
            let (s, k) = (sem.iter().any(|h| gold.contains(&hit_key(h))), kw.hits.iter().any(|h| gold.contains(&hit_key(h))));
            n += 1;
            sem_hits += usize::from(s);
            kw_hits += usize::from(k);
            println!("  A{} 뜻={s} 키워드={k} ({:?})", q["n"], kw.route);
        }
        lat.sort();
        println!("③ 뜻 질의(임베딩+읽기+내적+행) p50={:?} max={:?} (n={})", lat[lat.len() / 2], lat.last().unwrap(), lat.len());
        println!("④ 상위 3건 적중 (gold 있는 자연어 {n}건): 뜻 {sem_hits} · 키워드 {kw_hits}");
        let pid = session.pid();
        drop(session);
        println!("임베딩 서버 pid={pid} 내림");
        index.pool.close().await;
    }
}
