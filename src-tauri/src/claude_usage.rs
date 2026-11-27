//! Claude 사용량(rate_limits) — 하단 상태바.
//!
//! 1순위는 계정 사용량 API(Claude Code 의 `/usage` 가 묻는 그 엔드포인트) — 로그인 토큰은 Claude Code 가 저장해 둔 것을
//! 읽기만 한다. 예전엔 사용자의 `~/.claude/statusline.js` 가 rate_limits 를 `~/.claude/gitpervisor-usage.json` 으로 떨궈
//! 두는 다리에만 기댔는데, statusline.js 를 바꾸면서 다리가 빠져 바가 2026-09-04 이후 조용히 사라져 있었다(2026-11-04
//! 발견). 다리 파일은 API 를 못 쓸 때(토큰 없음·네트워크)의 폴백으로 남긴다.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::claude_resume::SessionAgent;

/// 한 사용량 창(5시간·주간·모델별 등) — 사용률%와 리셋 시각(epoch초).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageWindow {
    /// 원본 키 (five_hour / seven_day / seven_day_opus …) — 프론트가 라벨 매핑에 사용.
    pub key: String,
    pub used_percentage: f32,
    /// 리셋까지 남은 시간 계산용 epoch초. 없으면 시간 대신 키 라벨을 보인다.
    pub resets_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentUsage {
    pub windows: Vec<UsageWindow>,
    /// 파일이 마지막으로 갱신된 epoch초 — 프론트가 오래된 데이터를 숨기는 데 쓴다.
    pub updated_at: i64,
}

#[derive(Deserialize)]
struct WindowJson {
    used_percentage: Option<f32>,
    resets_at: Option<i64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UsageFile {
    #[serde(default)]
    rate_limits: HashMap<String, WindowJson>,
    #[serde(default)]
    updated_at: i64,
}

/// pub(crate): 작업 리포트(report.rs)가 같은 전사 경로 규약을 쓴다.
pub(crate) fn home_dir() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
}

/// 표시 순서 — 세션(5h) → 주간(7d) → 모델별, 그 외는 뒤로.
const ORDER: &[&str] = &["five_hour", "seven_day", "seven_day_opus", "seven_day_sonnet", "seven_day_oauth"];

/// 상태바가 폴링하는 커맨드. API → 다리 파일 순. 둘 다 없으면 None(바를 숨긴다).
#[tauri::command(async)]
pub async fn claude_usage() -> Option<AgentUsage> {
    if let Some(u) = api_usage().await {
        return Some(u);
    }
    let not_before = API_CACHE.lock().unwrap_or_else(|e| e.into_inner()).creds_changed_at;
    bridge_file_usage(not_before)
}

// ── 계정 사용량 API ─────────────────────────────────────────────────────────

/// 문서화되지 않은 엔드포인트다 — 바뀌면 조회가 실패하고 다리 파일로 떨어질 뿐 앱은 멀쩡하다.
const USAGE_API: &str = "https://api.anthropic.com/api/oauth/usage";
/// 사용률은 대화 한 번에 1~2%씩 움직인다 — 3분이면 충분하다. 1분이던 때 429 가 났다(2026-11-05): 같은 계정 토큰으로
/// 설치본·dev 앱·e2e 앱이 **프로세스마다** 따로 묻는다. 리셋까지 남은 시간은 프론트가 30초마다 줄여 그린다.
const API_TTL: Duration = Duration::from_secs(180);
/// 연결 오류는 곧 다시 묻는다 — 앱을 켠 직후 첫 요청이 연결 오류로 떨어지는 일이 실제로 있었다(2026-11-04, 바로 다음 요청은 성공).
const API_RETRY: Duration = Duration::from_secs(15);
/// 429 인데 `Retry-After` 가 없으면 이만큼 쉰다 — 15초 재시도로 두드리면 제한이 풀리지 않는다.
const API_BACKOFF_429: Duration = Duration::from_secs(600);
/// 응답 가운데 보이는 창 — 나머지 키(내부 코드명·크레딧)는 버린다.
const API_WINDOWS: &[&str] = &["five_hour", "seven_day", "seven_day_opus", "seven_day_sonnet"];

#[derive(Default)]
struct ApiCache {
    /// 이때까지는 다시 묻지 않는다.
    next: Option<Instant>,
    /// 마지막 성공 — 한 번 실패했다고(네트워크 순단) 바를 지우지 않는다. 오래되면 프론트가 숨긴다(updated_at).
    last: Option<AgentUsage>,
    /// 같은 실패를 1분마다 로그에 쌓지 않게 — 달라졌을 때만 남긴다.
    last_err: Option<String>,
    /// 자격 증명의 값싼 표식([`creds_stamp`]) — 바뀌면 그때만 토큰을 다시 읽어 견준다.
    stamp: Option<String>,
    /// 계정이 바뀔 때마다 늘린다 — 옛 토큰으로 떠난 조회가 늦게 돌아와 옛 계정 숫자를 다시 심지 못하게.
    generation: u64,
    /// 자격 증명이 바뀐 epoch초 — 그보다 오래된 다리 파일은 옛 계정 세션이 쓴 것이다.
    creds_changed_at: Option<i64>,
}

static API_CACHE: Mutex<ApiCache> = Mutex::new(ApiCache {
    next: None,
    last: None,
    last_err: None,
    stamp: None,
    generation: 0,
    creds_changed_at: None,
});

/// `claude logout` → 다른 계정 `login` 뒤에도 쥐고 있던 옛 토큰(아직 만료 전)으로 계속 물어 옛 계정 사용량이 남았다
/// (2026-11-27 사용자 지적). 폴링마다 자격 증명 표식을 보고, 바뀌었으면 토큰을 다시 읽어 견준다.
async fn api_usage() -> Option<AgentUsage> {
    let stamp = creds_stamp().await;
    let changed = stamp_changed(&mut API_CACHE.lock().unwrap_or_else(|e| e.into_inner()).stamp, stamp);
    if changed {
        // 로그아웃(파일 없음·claudeAiOauth 없음)과 읽기 실패는 둘 다 "토큰 없음"으로 본다.
        let fresh = read_creds().await.ok();
        let mut c = API_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        let mut held = TOKEN.lock().unwrap_or_else(|e| e.into_inner());
        if apply_creds_reload(&mut c, &mut held, fresh, chrono::Utc::now().timestamp()) {
            log::info!("[claude-usage] 로그인 자격 증명이 바뀌어(로그아웃·계정 전환·토큰 갱신) 사용량 캐시를 비우고 다시 조회한다");
        }
    }
    let generation = {
        let c = API_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if !api_due(&c, Instant::now()) {
            return c.last.clone();
        }
        c.generation
    };
    let fetched = fetch_api_usage().await;
    let mut c = API_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    apply_api_fetch(&mut c, fetched, generation, Instant::now());
    c.last.clone()
}

fn api_due(c: &ApiCache, now: Instant) -> bool {
    c.next.is_none_or(|t| now >= t)
}

/// 첫 관찰은 바뀜이 아니다(앱 시작 — 비울 캐시가 없다). pub(crate): Codex 사용량(codex_usage.rs)도 같은 규칙.
pub(crate) fn stamp_changed(seen: &mut Option<String>, now: String) -> bool {
    let changed = seen.as_ref().is_some_and(|s| *s != now);
    *seen = Some(now);
    changed
}

/// 파일의 크기·수정 시각 — 내용(토큰)은 읽지 않는다. 파일이 없어진 것(로그아웃)도 하나의 표식이다.
pub(crate) fn file_stamp(path: &std::path::Path) -> String {
    match std::fs::metadata(path) {
        Ok(m) => format!("{}:{:?}", m.len(), m.modified().ok()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => "missing".into(),
        Err(e) => format!("error:{:?}", e.kind()),
    }
}

/// 다시 읽은 자격 증명을 쥐고 있던 것과 견준다. 같은 파일의 다른 항목(mcpOAuth 등)만 바뀌었으면 토큰이 같다 —
/// 그때 캐시를 비우면 429 로 쉬는 중에도 다시 두드리게 된다. 토큰이 달라졌으면(계정 전환·로그아웃·갱신) 비우고 true.
fn apply_creds_reload(c: &mut ApiCache, held: &mut Option<OauthCreds>, fresh: Option<OauthCreds>, now_secs: i64) -> bool {
    if held.as_ref().map(|h| &h.access_token) == fresh.as_ref().map(|f| &f.access_token) {
        return false;
    }
    *held = fresh;
    c.next = None;
    c.last = None;
    c.last_err = None;
    c.generation += 1;
    c.creds_changed_at = Some(now_secs);
    true
}

fn apply_api_fetch(c: &mut ApiCache, fetched: Result<AgentUsage, (String, Duration)>, generation: u64, now: Instant) {
    if generation != c.generation {
        return;
    }
    match fetched {
        Ok(u) => {
            c.next = Some(now + API_TTL);
            c.last = Some(u);
            c.last_err = None;
        }
        Err((e, wait)) => {
            c.next = Some(now + wait);
            if c.last_err.as_deref() != Some(e.as_str()) {
                log::info!("[claude-usage] 사용량 API 조회 실패 — {e} (다음 조회 {}초 뒤)", wait.as_secs());
                c.last_err = Some(e);
            }
        }
    }
}

/// 429 의 쉬는 시간 — `Retry-After`(초)를 따르되 1~30분으로 자른다(0·터무니없는 값에 두드리거나 영영 멈추지 않게).
fn backoff_429(retry_after: Option<&str>) -> Duration {
    retry_after
        .and_then(|v| v.trim().parse::<u64>().ok())
        .map_or(API_BACKOFF_429, |s| Duration::from_secs(s.clamp(60, 1800)))
}

/// 실패는 (사유, 다음 조회까지 쉴 시간).
async fn fetch_api_usage() -> Result<AgentUsage, (String, Duration)> {
    let retry = |e: String| (e, API_RETRY);
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    let token = oauth_token().await.map_err(retry)?;
    let client = CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .timeout(Duration::from_secs(8))
            .user_agent(concat!("gitpervisor/", env!("CARGO_PKG_VERSION")))
            .build()
            .unwrap_or_default()
    });
    let resp = client
        .get(USAGE_API)
        .bearer_auth(token)
        .header("anthropic-beta", "oauth-2025-04-20")
        .send()
        .await
        .map_err(|e| retry(format!("request: {e}")))?;
    let status = resp.status();
    if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
        let after = resp.headers().get(reqwest::header::RETRY_AFTER).and_then(|v| v.to_str().ok());
        return Err((format!("HTTP {status}"), backoff_429(after)));
    }
    if status == reqwest::StatusCode::UNAUTHORIZED {
        // Claude Code 가 토큰을 새로 받았을 수 있다 — 다음 조회 때 다시 읽는다.
        *TOKEN.lock().unwrap_or_else(|e| e.into_inner()) = None;
        // 같은 무효 토큰으로 15초마다 다시 두드리지 않는다 — 그렇게 17분 두드리니 429 로 30분 막혔다(2026-11-27 실측).
        // 자격 증명이 바뀌면(토큰 갱신·다시 로그인) api_usage 의 표식 검사가 next 를 비워 바로 다시 묻는다.
        return Err((format!("HTTP {status}"), API_TTL));
    }
    if !status.is_success() {
        return Err(retry(format!("HTTP {status}")));
    }
    let body: serde_json::Value = resp.json().await.map_err(|e| retry(format!("body: {e}")))?;
    Ok(parse_api_usage(&body, chrono::Utc::now().timestamp()))
}

/// `{"five_hour":{"utilization":78.0,"resets_at":"2026-11-05T23:00:00.08+00:00"},"seven_day":null,…}` → 창 목록.
fn parse_api_usage(body: &serde_json::Value, now: i64) -> AgentUsage {
    let mut windows: Vec<UsageWindow> = API_WINDOWS
        .iter()
        .filter_map(|key| {
            let w = body.get(*key)?;
            Some(UsageWindow {
                key: (*key).to_string(),
                used_percentage: w.get("utilization")?.as_f64()? as f32,
                resets_at: w
                    .get("resets_at")
                    .and_then(|v| v.as_str())
                    .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
                    .map(|d| d.timestamp()),
            })
        })
        .collect();
    windows.extend(model_scoped_windows(body));
    AgentUsage { windows, updated_at: now }
}

/// 모델별 주간 한도는 이제 `seven_day_opus` 같은 고정 키가 아니라 `limits` 배열의 `weekly_scoped` 항목으로 온다
/// (2026-11-19 실측: Fable 64% 가 여기에만 있고 `seven_day_opus`·`_sonnet` 은 null — 사용자가 Fable 사용량이 안 보인다고 지적).
/// 키는 `model:<표시 이름>` — 프론트가 접두사를 떼어 라벨로 쓴다. 모델이 아닌 범위(surface 등)는 버린다.
fn model_scoped_windows(body: &serde_json::Value) -> Vec<UsageWindow> {
    let Some(limits) = body.get("limits").and_then(|v| v.as_array()) else { return Vec::new() };
    limits
        .iter()
        .filter(|l| l.get("kind").and_then(|v| v.as_str()) == Some("weekly_scoped"))
        .filter_map(|l| {
            let name = l.pointer("/scope/model/display_name")?.as_str()?;
            Some(UsageWindow {
                key: format!("model:{name}"),
                used_percentage: l.get("percent")?.as_f64()? as f32,
                resets_at: l
                    .get("resets_at")
                    .and_then(|v| v.as_str())
                    .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
                    .map(|d| d.timestamp()),
            })
        })
        .collect()
}

#[derive(Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
struct OauthCreds {
    access_token: String,
    /// epoch ms
    #[serde(default)]
    expires_at: Option<i64>,
}

#[derive(Deserialize)]
struct CredsFile {
    #[serde(rename = "claudeAiOauth")]
    oauth: Option<OauthCreds>,
}

/// 읽어 둔 토큰 — 만료되거나 401 이 나면 다시 읽는다. macOS 키체인은 읽을 때마다 허락 창이 뜰 수 있어 자주 읽지 않는다.
static TOKEN: Mutex<Option<OauthCreds>> = Mutex::new(None);

fn token_fresh(c: &OauthCreds, now_ms: i64) -> bool {
    c.expires_at.is_none_or(|t| now_ms < t - 60_000)
}

async fn oauth_token() -> Result<String, String> {
    let now_ms = chrono::Utc::now().timestamp_millis();
    if let Some(c) = TOKEN.lock().unwrap_or_else(|e| e.into_inner()).as_ref().filter(|c| token_fresh(c, now_ms)) {
        return Ok(c.access_token.clone());
    }
    let creds = read_creds().await?;
    if !token_fresh(&creds, now_ms) {
        // 갱신은 Claude Code 몫이다 — 우리가 refresh token 을 돌리면 Claude Code 쪽 로그인이 끊긴다.
        return Err("token expired (refreshed when Claude Code runs next)".into());
    }
    *TOKEN.lock().unwrap_or_else(|e| e.into_inner()) = Some(creds.clone());
    Ok(creds.access_token)
}

fn parse_creds(json: &str) -> Result<OauthCreds, String> {
    serde_json::from_str::<CredsFile>(json)
        .map_err(|e| format!("credentials: {e}"))?
        .oauth
        .filter(|o| !o.access_token.is_empty())
        .ok_or_else(|| "credentials: not logged in to claude.ai".into())
}

/// Claude Code 의 설정 폴더 — `CLAUDE_CONFIG_DIR` 이 있으면 그것.
pub(crate) fn claude_config_dir() -> Option<PathBuf> {
    std::env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from).or_else(|| home_dir().map(|h| h.join(".claude")))
}

async fn read_creds() -> Result<OauthCreds, String> {
    let file = claude_config_dir().ok_or("no home dir")?.join(".credentials.json");
    match tokio::fs::read_to_string(&file).await {
        Ok(s) => parse_creds(&s),
        #[cfg(target_os = "macos")]
        Err(_) => keychain_creds().await,
        #[cfg(not(target_os = "macos"))]
        Err(e) => Err(format!("{}: {e}", file.display())),
    }
}

async fn creds_stamp() -> String {
    let file = claude_config_dir().map_or_else(|| "no home dir".to_string(), |d| file_stamp(&d.join(".credentials.json")));
    #[cfg(target_os = "macos")]
    let file = format!("{file}|{}", keychain_stamp().await);
    file
}

/// 키체인 항목의 속성(수정 시각 mdat 등)만 — `-w` 없이 부르면 비밀 값을 읽지 않으므로 허락 창이 뜨지 않는다.
/// 프로세스를 띄우는 일이라 API_TTL 에 한 번만 다시 본다(계정 전환 반영이 그만큼 늦을 수 있다).
#[cfg(target_os = "macos")]
async fn keychain_stamp() -> String {
    static LAST: Mutex<Option<(Instant, String)>> = Mutex::new(None);
    let prev = LAST.lock().unwrap_or_else(|e| e.into_inner()).clone();
    if let Some((at, s)) = &prev {
        if at.elapsed() < API_TTL {
            return s.clone();
        }
    }
    let mut cmd = tokio::process::Command::new("/usr/bin/security");
    cmd.args(["find-generic-password", "-s", "Claude Code-credentials"]).kill_on_drop(true);
    let stamp = match tokio::time::timeout(Duration::from_secs(10), cmd.output()).await {
        Ok(Ok(out)) if out.status.success() => String::from_utf8_lossy(&out.stdout).into_owned(),
        // 항목 없음(로그아웃)도 하나의 표식이다.
        Ok(Ok(out)) => format!("exit {}", out.status),
        // 띄우지 못한 것은 계정이 바뀐 게 아니다 — 앞의 표식을 유지해 헛된 비밀 읽기(-w)를 부르지 않는다.
        failed => {
            let why = match failed {
                Ok(Err(e)) => e.to_string(),
                _ => "timed out".to_string(),
            };
            log::info!("[claude-usage] keychain attributes: {why}");
            prev.map_or_else(|| "unknown".to_string(), |(_, s)| s)
        }
    };
    *LAST.lock().unwrap_or_else(|e| e.into_inner()) = Some((Instant::now(), stamp.clone()));
    stamp
}

/// macOS 의 Claude Code 는 토큰을 파일이 아니라 로그인 키체인에 둔다(항목 이름 `Claude Code-credentials`).
#[cfg(target_os = "macos")]
async fn keychain_creds() -> Result<OauthCreds, String> {
    let mut cmd = tokio::process::Command::new("/usr/bin/security");
    cmd.args(["find-generic-password", "-s", "Claude Code-credentials", "-w"]).kill_on_drop(true);
    let out = tokio::time::timeout(Duration::from_secs(30), cmd.output())
        .await
        .map_err(|_| "keychain: timed out".to_string())?
        .map_err(|e| format!("keychain: {e}"))?;
    if !out.status.success() {
        return Err(format!("keychain: exit {}", out.status));
    }
    parse_creds(String::from_utf8_lossy(&out.stdout).trim())
}

// ── statusline.js 다리 파일(폴백) ────────────────────────────────────────────

fn bridge_file_usage(not_before: Option<i64>) -> Option<AgentUsage> {
    let path = home_dir()?.join(".claude").join("gitpervisor-usage.json");
    parse_bridge_file(&std::fs::read_to_string(&path).ok()?, not_before)
}

/// `not_before`(자격 증명이 바뀐 시각)보다 오래된 값은 옛 계정 세션의 statusline 이 쓴 것이라 버린다.
fn parse_bridge_file(data: &str, not_before: Option<i64>) -> Option<AgentUsage> {
    let file: UsageFile = serde_json::from_str(data).ok()?;
    if not_before.is_some_and(|t| file.updated_at < t) {
        return None;
    }

    let mut windows: Vec<UsageWindow> = file
        .rate_limits
        .into_iter()
        .filter_map(|(key, w)| {
            w.used_percentage.map(|p| UsageWindow {
                key,
                used_percentage: p,
                resets_at: w.resets_at,
            })
        })
        .collect();
    windows.sort_by_key(|w| ORDER.iter().position(|k| *k == w.key).unwrap_or(usize::MAX));
    Some(AgentUsage {
        windows,
        updated_at: file.updated_at,
    })
}

// ── 작업 완료 알림 본문: 마지막 AI 메시지 ─────────────────────────────────────

/// 프로젝트 cwd → Claude Code 트랜스크립트 디렉토리명(경로 구분자·콜론·점을 `-`로).
/// 예: `C:\Users\a\proj` → `C--Users-a-proj` (Claude Code 규약).
/// pub(crate): 작업 리포트(report.rs)의 프롬프트 수집이 같은 규약을 쓴다.
pub(crate) fn encode_project_dir(path: &str) -> String {
    path.chars()
        .map(|c| if matches!(c, '/' | '\\' | ':' | '.') { '-' } else { c })
        .collect()
}

/// 알림 본문용 요약 — 앞부분(약 220자)만 잘라 말줄임. 줄 끝 공백은 정리.
fn snippet(s: &str) -> String {
    let collapsed = s
        .split('\n')
        .map(|l| l.trim_end())
        .collect::<Vec<_>>()
        .join("\n");
    let mut out: String = collapsed.chars().take(220).collect();
    if collapsed.chars().count() > 220 {
        out.push('…');
    }
    out
}

/// 프로젝트의 마지막 AI(assistant) 텍스트 메시지 — 작업 완료 알림 본문용. 최신 세션 트랜스크립트
/// (`~/.claude/projects/<encoded>/<newest>.jsonl`)의 끝에서부터 첫 assistant 텍스트를 뽑아 요약한다.
/// 트랜스크립트 없음·파싱 실패면 None(알림은 기본 문구로 폴백).
///
/// **async + 끝에서부터 읽기.** 예전엔 동기 커맨드(= UI 스레드)가 트랜스크립트를 통째로 읽었다 —
/// 파일이 11~32MB 라 에이전트가 끝날 때마다 UI 스레드가 수십 MB 를 할당·파싱했고, 메모리가 빠듯하면
/// 창 응답이 멈출 수 있었다(2026-09-17 설치본 멈춤 조사에서 후보로 꼽힘). 답은 거의 항상 마지막 몇 줄이다.
///
/// 어느 에이전트가 끝났는지는 프런트가 안다(`lastAgentKind`) — 그 에이전트의 기록만 읽는다. 예전처럼 수정 시각으로 고르면
/// 같은 프로젝트에서 둘이 같이 돌 때 남의 마지막 말을 알림에 실었다(검토 4번). Codex 기록이 없으면(TUI 를 하위 폴더에서 띄움 등)
/// Claude 전사로 돌아가지 않고 None — 기본 문구가 남의 말보다 낫다.
#[tauri::command(async)]
pub fn last_agent_message(agent: SessionAgent, project_path: String) -> Option<String> {
    match agent {
        SessionAgent::Codex => {
            let r = crate::codex_sessions::newest_rollout_for_cwd(&crate::codex_sessions::codex_home()?, &project_path)?;
            crate::codex_sessions::last_agent_message_in(&r.path).map(|t| snippet(&t))
        }
        SessionAgent::Claude => {
            // 이 프로젝트의 세션 중 가장 최근에 수정된 트랜스크립트(방금 끝난 세션).
            let dir = home_dir()?.join(".claude").join("projects").join(encode_project_dir(&project_path));
            let (_, newest) = std::fs::read_dir(dir)
                .ok()?
                .filter_map(|e| e.ok())
                .filter(|e| e.path().extension().map_or(false, |x| x == "jsonl"))
                .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
                .max_by_key(|(t, _)| *t)?;
            scan_lines_from_end(&newest, assistant_snippet)
        }
    }
}

/// 트랜스크립트 한 줄이 텍스트가 있는 assistant 메시지면 그 요약.
fn assistant_snippet(line: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(line).ok()?;
    if v.get("type").and_then(|t| t.as_str()) != Some("assistant") {
        return None;
    }
    let text = v
        .get("message")
        .and_then(|m| m.get("content"))
        .and_then(|c| c.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|b| {
                    if b.get("type").and_then(|t| t.as_str()) == Some("text") {
                        b.get("text").and_then(|t| t.as_str())
                    } else {
                        None
                    }
                })
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default();
    let text = text.trim();
    (!text.is_empty()).then(|| snippet(text))
}

/// 파일을 **끝에서부터** 한 줄씩(뒤→앞) `f` 에 넘기고 처음 `Some` 을 돌려준다. 64KB 블록으로 거꾸로
/// 읽으므로 답이 끝 근처에 있으면 파일 크기와 무관하게 몇 블록만 읽는다. 블록 경계에 걸친 줄은 앞
/// 블록과 이어 붙인 뒤에야 넘긴다(한 줄이 수 MB 인 tool_result 도 온전히 한 줄로 본다).
pub(crate) fn scan_lines_from_end<T>(
    path: &std::path::Path,
    f: impl FnMut(&str) -> Option<T>,
) -> Option<T> {
    scan_lines_from_end_capped(path, u64::MAX, f)
}

/// [`scan_lines_from_end`] 와 같되 끝에서 `max_bytes` 넘게(블록 하나만큼 넘칠 수 있다) 거슬러 읽지 않는다 — 콜백의 바이트 세기와
/// 달리 **건너뛴 초대형 줄까지** 센다. Codex rollout 은 한 줄 수 MB 짜리 이미지·compact 가 이어져 답이 없으면 파일(실측 155MB)
/// 전체를 읽게 된다.
pub(crate) fn scan_lines_from_end_capped<T>(
    path: &std::path::Path,
    max_bytes: u64,
    mut f: impl FnMut(&str) -> Option<T>,
) -> Option<T> {
    use std::io::{Read, Seek, SeekFrom};
    const BLOCK: u64 = 64 * 1024;
    // 이보다 긴 줄(수십 MB tool_result)은 통째로 건너뛴다 — 블록마다 이어 붙이면 복사가 줄 길이의 제곱으로
    // 늘고, 프론트 시한(3s)이 지나도 Rust 쪽은 계속 돈다. assistant 텍스트 줄은 이만큼 크지 않다.
    const MAX_LINE: usize = 8 * 1024 * 1024;
    let mut file = std::fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    let mut pos = len;
    // 아직 줄머리를 못 본 조각(파일의 더 뒤쪽 바이트). 줄바꿈이 없음이 보장된다.
    let mut carry: Vec<u8> = Vec::new();
    // 너무 긴 줄의 앞부분을 버리는 중 — 그 줄의 머리(앞 줄바꿈)를 찾을 때까지 바이트를 모으지 않는다.
    let mut skipping = false;
    loop {
        if len - pos >= max_bytes {
            return None;
        }
        let start = pos.saturating_sub(BLOCK);
        let mut buf = vec![0u8; (pos - start) as usize];
        file.seek(SeekFrom::Start(start)).ok()?;
        file.read_exact(&mut buf).ok()?;
        // 줄바꿈은 새로 읽은 블록 안에만 있다(carry 에는 없다) — 거기만 훑는다.
        let mut search_end = buf.len();
        let mut end = if skipping { buf.len() } else { buf.extend_from_slice(&carry); buf.len() };
        let mut first = true;
        while let Some(nl) = buf[..search_end].iter().rposition(|&b| b == b'\n') {
            if !(skipping && first) {
                let line = std::str::from_utf8(&buf[nl + 1..end]).unwrap_or("");
                if let Some(hit) = f(line.trim_end_matches('\r')) {
                    return Some(hit);
                }
            }
            first = false;
            skipping = false;
            end = nl;
            search_end = nl;
        }
        if start == 0 {
            // 파일 첫 줄 — 앞에 줄바꿈이 없다.
            if skipping {
                return None;
            }
            let line = std::str::from_utf8(&buf[..end]).unwrap_or("");
            return f(line.trim_end_matches('\r'));
        }
        if skipping || end > MAX_LINE {
            skipping = true;
            carry.clear();
        } else {
            buf.truncate(end);
            carry = buf;
        }
        pos = start;
    }
}

#[cfg(test)]
mod api_tests {
    use super::*;

    /// 2026-11-04 실제 응답에서 줄인 것 — null 창·내부 코드명 키가 섞여 온다.
    #[test]
    fn api_usage_keeps_known_windows_in_order() {
        let body: serde_json::Value = serde_json::from_str(
            r#"{"seven_day_opus":null,"five_hour":{"utilization":12.5,"resets_at":"2026-11-04T09:00:00+00:00"},
                "seven_day":{"utilization":81.0,"resets_at":"2026-11-05T23:00:00.085337+00:00","limit_dollars":null},
                "iguana_necktie":{"utilization":100.0,"resets_at":"2026-11-05T07:59:00+00:00"},
                "seven_day_sonnet":{"utilization":3.0}}"#,
        )
        .unwrap();
        let u = parse_api_usage(&body, 42);
        let got: Vec<_> = u.windows.iter().map(|w| (w.key.as_str(), w.used_percentage, w.resets_at)).collect();
        assert_eq!(
            got,
            [
                ("five_hour", 12.5, Some(1_793_782_800)),
                ("seven_day", 81.0, Some(1_793_919_600)),
                ("seven_day_sonnet", 3.0, None),
            ]
        );
        assert_eq!(u.updated_at, 42);
    }

    /// 2026-11-19 실제 응답에서 줄인 것 — Fable 주간 한도는 `limits` 의 weekly_scoped 에만 있다.
    #[test]
    fn api_usage_reads_model_scoped_weekly_limits() {
        let body: serde_json::Value = serde_json::from_str(
            r#"{"five_hour":{"utilization":50.0,"resets_at":"2026-11-19T10:20:00.99+00:00"},
                "seven_day":{"utilization":56.0,"resets_at":"2026-11-19T09:00:00+00:00"},"seven_day_opus":null,
                "limits":[
                  {"kind":"session","percent":50,"resets_at":"2026-11-19T10:20:00+00:00","scope":null},
                  {"kind":"weekly_all","percent":56,"resets_at":"2026-11-19T09:00:00+00:00","scope":null},
                  {"kind":"weekly_scoped","percent":64,"resets_at":"2026-11-19T09:00:00+00:00",
                   "scope":{"model":{"id":null,"display_name":"Fable"},"surface":null}},
                  {"kind":"weekly_scoped","percent":10,"scope":{"model":null,"surface":"cowork"}}]}"#,
        )
        .unwrap();
        let u = parse_api_usage(&body, 0);
        let got: Vec<_> = u.windows.iter().map(|w| (w.key.as_str(), w.used_percentage)).collect();
        assert_eq!(got, [("five_hour", 50.0), ("seven_day", 56.0), ("model:Fable", 64.0)]);
        assert_eq!(u.windows[2].resets_at, Some(1_795_078_800));
    }

    #[test]
    fn rate_limit_backs_off_instead_of_hammering() {
        assert_eq!(backoff_429(None), API_BACKOFF_429);
        assert_eq!(backoff_429(Some("120")), Duration::from_secs(120));
        assert_eq!(backoff_429(Some("0")), Duration::from_secs(60), "0 이면 바로 다시 두드린다");
        assert_eq!(backoff_429(Some("99999")), Duration::from_secs(1800), "영영 멈추지 않게");
        assert_eq!(backoff_429(Some("Wed, 21 Oct 2026 07:28:00 GMT")), API_BACKOFF_429, "날짜 형식은 기본값");
        assert!(backoff_429(None) > API_RETRY && API_TTL >= Duration::from_secs(180));
    }

    #[test]
    fn creds_need_a_claude_ai_token() {
        let c = parse_creds(r#"{"claudeAiOauth":{"accessToken":"t","expiresAt":1000000},"mcpOAuth":{}}"#).unwrap();
        assert_eq!((c.access_token.as_str(), c.expires_at), ("t", Some(1_000_000)));
        assert!(token_fresh(&c, 900_000) && !token_fresh(&c, 950_000), "만료 1분 전부터는 다시 읽는다");
        assert!(parse_creds(r#"{"mcpOAuth":{}}"#).is_err(), "API 키 로그인(claude.ai 아님)이면 계정 사용량이 없다");
        assert!(parse_creds("not json").is_err());
    }

    fn pct(p: f32) -> AgentUsage {
        AgentUsage { windows: vec![UsageWindow { key: "five_hour".into(), used_percentage: p, resets_at: None }], updated_at: 1 }
    }
    fn creds(token: &str) -> Option<OauthCreds> {
        Some(OauthCreds { access_token: token.into(), expires_at: None })
    }
    fn shown(c: &ApiCache) -> Option<f32> {
        c.last.as_ref().map(|u| u.windows[0].used_percentage)
    }
    /// 지금 계정으로 떠난 조회가 돌아온 것.
    fn fetch_now(c: &mut ApiCache, r: Result<AgentUsage, (String, Duration)>, now: Instant) {
        let generation = c.generation;
        apply_api_fetch(c, r, generation, now);
    }

    /// 사용자 보고(2026-11-27): logout → 다른 계정 login 뒤에도 옛 계정 사용량(5시간 74%)이 그대로였다.
    #[test]
    fn claude_usage_account_switch_drops_old_account_numbers() {
        let mut c = ApiCache::default();
        let mut held = creds("account-a");
        let t0 = Instant::now();
        assert!(!stamp_changed(&mut c.stamp, "100:t0".into()), "첫 관찰은 바뀜이 아니다");
        fetch_now(&mut c, Ok(pct(74.0)), t0);
        assert!(!api_due(&c, t0 + Duration::from_secs(1)));

        // 옛 토큰으로 떠난 조회가 아직 돌아오지 않은 채 계정이 바뀐다.
        let in_flight = c.generation;
        assert!(stamp_changed(&mut c.stamp, "120:t1".into()));
        assert!(apply_creds_reload(&mut c, &mut held, creds("account-b"), 500));
        assert_eq!(shown(&c), None, "옛 계정 숫자는 바로 사라진다");
        assert!(api_due(&c, t0 + Duration::from_secs(1)), "TTL 을 기다리지 않고 새 자격 증명으로 바로 묻는다");
        assert_eq!(held.as_ref().map(|h| h.access_token.as_str()), Some("account-b"));

        apply_api_fetch(&mut c, Ok(pct(74.0)), in_flight, t0 + Duration::from_secs(2));
        assert_eq!(shown(&c), None, "늦게 돌아온 옛 토큰 응답이 옛 숫자를 다시 심지 않는다");
        fetch_now(&mut c, Ok(pct(3.0)), t0 + Duration::from_secs(2));
        assert_eq!(shown(&c), Some(3.0));

        // 로그아웃 — 다리 파일도 그 전에 쓰인 값은 쓰지 않는다.
        assert!(apply_creds_reload(&mut c, &mut held, None, 900));
        assert_eq!(shown(&c), None);
        let bridge = |at: i64| format!(r#"{{"rateLimits":{{"five_hour":{{"used_percentage":74}}}},"updatedAt":{at}}}"#);
        assert!(parse_bridge_file(&bridge(899), c.creds_changed_at).is_none(), "옛 계정 세션이 쓴 다리 값");
        assert!(parse_bridge_file(&bridge(901), c.creds_changed_at).is_some());
        assert!(parse_bridge_file(&bridge(899), None).is_some(), "계정이 바뀐 적이 없으면 그대로 쓴다");
    }

    /// 같은 파일의 다른 항목(mcpOAuth 등)만 바뀌어 표식이 달라져도, 토큰이 같으면 429 쉬는 시간을 깨지 않는다.
    #[test]
    fn claude_usage_same_token_keeps_backoff() {
        let mut c = ApiCache::default();
        let mut held = creds("account-a");
        let t0 = Instant::now();
        fetch_now(&mut c, Ok(pct(40.0)), t0);
        fetch_now(&mut c, Err(("HTTP 429".into(), API_BACKOFF_429)), t0 + API_TTL);
        assert!(!apply_creds_reload(&mut c, &mut held, creds("account-a"), 0));
        assert!(!api_due(&c, t0 + API_TTL + Duration::from_secs(60)), "쉬는 중에 다시 두드리지 않는다");
        assert_eq!(shown(&c), Some(40.0));
    }

    #[test]
    fn file_stamp_sees_rewrite_and_removal() {
        let dir = std::env::temp_dir().join(format!("gpv-creds-stamp-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(".credentials.json");
        std::fs::write(&path, "{\"a\":1}").unwrap();
        let first = file_stamp(&path);
        std::fs::write(&path, "{\"a\":12}").unwrap();
        let second = file_stamp(&path);
        assert_ne!(first, second, "다른 계정으로 다시 쓰면 바뀐다");
        assert_eq!(file_stamp(&path), second, "그대로면 같다");
        std::fs::remove_file(&path).unwrap();
        assert_eq!(file_stamp(&path), "missing", "로그아웃(파일 삭제)도 바뀜이다");
        std::fs::remove_dir_all(&dir).ok();
    }
}

#[cfg(test)]
mod tail_tests {
    use super::*;

    #[test]
    fn scan_lines_from_end_matches_whole_file_reverse_across_blocks() {
        let dir = std::env::temp_dir().join(format!("gpv-tail-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.jsonl");
        // 블록(64KB) 경계를 여러 번 넘도록: 긴 줄(200KB) + CRLF 줄 + 한글 + 마지막 줄 개행 없음.
        let long = "x".repeat(200_000);
        let lines = vec![
            "first".to_string(),
            long.clone(),
            "가나다\r".to_string(),
            "mid".to_string(),
            long,
            "last-no-newline".to_string(),
        ];
        std::fs::write(&path, lines.join("\n")).unwrap();

        let mut seen = Vec::new();
        let none: Option<()> = scan_lines_from_end(&path, |l| {
            seen.push(l.to_string());
            None
        });
        assert!(none.is_none());
        let want: Vec<String> = lines.iter().rev().map(|l| l.trim_end_matches('\r').to_string()).collect();
        assert_eq!(seen, want, "전체를 뒤에서부터 한 줄씩, 경계 조각 없이");

        // 처음 Some 에서 멈춘다 — 더 앞 줄은 읽지 않는다.
        let mut visited = 0;
        let hit = scan_lines_from_end(&path, |l| {
            visited += 1;
            (l == "mid").then(|| l.to_string())
        });
        assert_eq!(hit.as_deref(), Some("mid"));
        assert_eq!(visited, 3);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn scan_lines_from_end_skips_lines_longer_than_cap() {
        let dir = std::env::temp_dir().join(format!("gpv-tail-big-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.jsonl");
        let huge = "y".repeat(9 * 1024 * 1024); // MAX_LINE(8MB) 초과
        std::fs::write(&path, format!("before\n{huge}\nafter")).unwrap();
        let mut seen = Vec::new();
        let none: Option<()> = scan_lines_from_end(&path, |l| {
            seen.push(if l.len() > 16 { format!("<{}B>", l.len()) } else { l.to_string() });
            None
        });
        assert!(none.is_none());
        // 초대형 줄은 건너뛰고 그 앞뒤 줄은 온전히 본다.
        assert_eq!(seen, vec!["after".to_string(), "before".to_string()]);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn assistant_snippet_picks_text_blocks_only() {
        let a = r#"{"type":"assistant","message":{"content":[{"type":"tool_use"},{"type":"text","text":"완료했습니다"}]}}"#;
        let u = r#"{"type":"user","message":{"content":[{"type":"text","text":"x"}]}}"#;
        let t = r#"{"type":"assistant","message":{"content":[{"type":"tool_use"}]}}"#;
        assert_eq!(assistant_snippet(a).as_deref(), Some("완료했습니다"));
        assert_eq!(assistant_snippet(u), None);
        assert_eq!(assistant_snippet(t), None);
        assert_eq!(assistant_snippet("not json"), None);
    }
}
