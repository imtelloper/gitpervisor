//! Codex CLI 세션 기록(rollout) 읽기 — 칸 헤더 모델 칩·재시작 뒤 이어서 열기·완료 알림 본문이 쓴다.
//!
//! 기록은 `$CODEX_HOME(기본 ~/.codex)/sessions/YYYY/MM/DD/rollout-<로컬 시각>-<uuid>.jsonl`, 첫 줄이 `session_meta`.
//! Claude 의 `sessions/<pid>.json` 같은 pid → 세션 레지스트리가 **없다**(codex-cli 0.171 실측): 0.169 부터 TUI 가 아니라 공유
//! 데몬(`codex app-server --managed-daemon`)이 rollout 을 쓰므로 TUI 프로세스의 핸들로도 못 잇는다. 그래서 TUI 의 세션은
//! cwd·시작 시각·수정 시각으로 **추정**하고(`pick_codex_thread`), 하나로 못 정하면 모른다고 답한다 — 엉뚱한 세션을 이어
//! 열거나 칩에 붙이는 것은 아무것도 안 하는 것보다 나쁘다(claude_resume 과 같은 원칙).
//! rollout 한 줄이 수백 MB 일 수 있어(world_state·compacted, 실측 파일 155MB) 첫 줄은 상한을 두고, 나머지는 끝에서부터만 읽는다.
//! 세션 기록 대화상자(목록·상세)와 작업 리포트의 Codex 프롬프트도 여기서 읽는다 — 앞에서부터 읽을 때는 긴 줄을 모으지 않고 건너뛴다.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use memchr::memmem;
use serde::Deserialize;
use serde_json::Value;

use crate::claude_resume::SessionAgent;
use crate::claude_sessions::{
    collapse_ws, is_session_id, parse_rfc3339_ms, read_parallel, truncate_chars, AgentSession, AgentSessionDetail,
    AgentSessionMessage, AgentSessionRole, DETAIL_FIRST_PROMPT_CHARS, DETAIL_RECENT_CHARS, DETAIL_RECENT_COUNT, LIST_AGENT_CHARS,
    LIST_PROMPT_CHARS, TITLE_FROM_PROMPT_CHARS,
};
use crate::claude_usage::{home_dir, scan_lines_from_end_capped};
use crate::error::{ErrorCode, IpcError};
use crate::i18n::text_tools;

/// `session_meta` 첫 줄 상한. 실측 최대 29KB(base_instructions 포함) — 넉넉히.
const META_MAX_BYTES: u64 = 1024 * 1024;
/// 모델·effort 줄을 찾는 꼬리 창. 설정 줄(turn_context)은 턴마다 남지만 한 턴 안에 수 MB 짜리 이미지·compact 줄이 이어진다 —
/// 2026-11-25 이 기계의 155MB TUI rollout 에서 설정 줄 사이 최대 간격 18.9MB(줄 하나 최대 7.8MB). 평소엔 끝 근처라 몇 블록만 읽는다.
const MODEL_TAIL_BYTES: u64 = 24 * 1024 * 1024;
/// 마지막 응답을 찾는 꼬리 창 — 알림 본문용이라 못 찾으면 기본 문구로 간다.
const MESSAGE_TAIL_BYTES: u64 = 4 * 1024 * 1024;
/// 프로세스 시작과 rollout 수정 시각 비교의 여유. Unix 의 프로세스 시작은 초 단위라 1초보다 넓어야 한다.
const START_TOLERANCE_MS: i64 = 2_000;

/// `codex` 의 비대화 하위 커맨드(`codex --help`, 0.171) — 이것으로 뜬 프로세스는 TUI 가 아니다.
/// `resume`·`fork`·`agents`·인자 없음·프롬프트는 대화형이다. 옛 판의 이름(`mcp-server` 등)도 남겨 둔다.
const CODEX_BATCH_SUBCOMMANDS: &[&str] = &[
    "exec", "e", "review", "login", "logout", "mcp", "mcp-server", "plugin", "app-server", "remote-control", "app",
    "completion", "update", "doctor", "sandbox", "debug", "apply", "a", "queue", "archive", "delete", "migrate-rollouts",
    "migrate-nfs-db", "unarchive", "cloud", "exec-server", "features", "help", "responses-api-proxy", "stdio-to-uds",
];
/// 값을 받는 최상위 옵션(`codex --help`) — 그 값을 하위 커맨드로 읽지 않게 건너뛴다.
const CODEX_VALUE_OPTS: &[&str] = &[
    "-c", "--config", "--enable", "--disable", "--remote", "--remote-auth-token-env", "-i", "--image", "-m", "--model",
    "--local-provider", "-p", "--profile", "-s", "--sandbox", "-C", "--cd", "--add-dir", "-a", "--ask-for-approval",
];

pub(crate) fn codex_home() -> Option<PathBuf> {
    std::env::var_os("CODEX_HOME").filter(|v| !v.is_empty()).map(PathBuf::from).or_else(|| home_dir().map(|h| h.join(".codex")))
}

fn mtime_ms(t: SystemTime) -> i64 {
    t.duration_since(UNIX_EPOCH).map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

// ── rollout 목록·session_meta ──────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Rollout {
    pub path: PathBuf,
    /// 파일 이름 끝의 uuid(소문자) — `session_meta.payload.id` 와 같다.
    pub id: String,
    /// 마지막으로 쓰인 시각 — 파일의 수정 시각과 마지막 줄의 시각 가운데 늦은 쪽([`last_line_ms`]).
    pub mtime_ms: i64,
    /// 세션 기록 목록 캐시의 키(경로·mtime·크기) — 진행 중인 세션은 자라므로 mtime 만으로는 모자랄 수 있다.
    pub size: u64,
}

/// 마지막 줄을 찾는 꼬리 창 — 끝난 턴의 마지막 줄은 수백 바이트다. 이 안에 없으면 수정 시각만 믿는다.
const LAST_LINE_BYTES: u64 = 1024 * 1024;

/// 마지막 줄의 시각. Windows 는 데몬이 파일을 연 채 덧붙이면 수정 시각이 만든 때에 멈춘다 — 끝난 세션도 그대로다(codex 0.180,
/// 2026-12-29 실측: 이 기계 653개 가운데 257개). 그 값만 보던 동안 같은 폴더에서 Codex 를 끄고 곧바로 다시 켜면 새 대화를 끝내 못 찾았다.
fn last_line_ms(path: &Path) -> Option<i64> {
    scan_lines_from_end_capped(path, LAST_LINE_BYTES, |l| parse_rfc3339_ms(l.strip_prefix(r#"{"timestamp":""#)?.split('"').next()?))
}

/// 경로 → (크기, 마지막 줄의 시각) — 자라지 않은 파일은 다시 열지 않는다.
static LAST_LINE_CACHE: Mutex<BTreeMap<PathBuf, (u64, Option<i64>)>> = Mutex::new(BTreeMap::new());

fn raise_to_last_line(rollouts: &mut [Rollout]) {
    let mut cache = LAST_LINE_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    let grown: Vec<&Rollout> = rollouts.iter().filter(|r| !is_compressed(&r.path) && cache.get(&r.path).is_none_or(|(size, _)| *size != r.size)).collect();
    for (r, ms) in read_parallel(&grown, |r| last_line_ms(&r.path)) {
        cache.insert(r.path.clone(), (r.size, ms));
    }
    for r in rollouts {
        r.mtime_ms = r.mtime_ms.max(cache.get(&r.path).and_then(|(_, ms)| *ms).unwrap_or(0));
    }
}

/// Codex 는 한동안 안 쓴 rollout 을 `.jsonl.zst` 로 바꿔 두고, 이어서 열면 스스로 찾아 푼다(codex 0.180, 2026-12-29 실측).
fn is_compressed(path: &Path) -> bool {
    path.extension().is_some_and(|e| e == "zst")
}

/// rollout 을 `offset`(압축을 푼 뒤의 바이트)부터 읽는다. 끝에서부터 읽는 길(`scan_lines_from_end`)은 압축된 파일에 쓸 수 없다.
pub(crate) fn open_rollout(path: &Path, offset: u64) -> std::io::Result<Box<dyn Read>> {
    let mut f = std::fs::File::open(path)?;
    if !is_compressed(path) {
        f.seek(SeekFrom::Start(offset))?;
        return Ok(Box::new(f));
    }
    let mut rd = zstd::Decoder::new(f)?;
    std::io::copy(&mut rd.by_ref().take(offset), &mut std::io::sink())?;
    Ok(Box::new(rd))
}

/// 지금 쓰이고 있을 수 있는 rollout — 터미널에 뜬 Codex 와 짝지을 후보. 압축된 것은 넣지 않는다.
pub(crate) fn list_rollouts(home: &Path) -> Vec<Rollout> {
    scan_rollouts(home, false)
}

/// 압축된 것까지 — 지난 대화를 보여 주고 찾는 쪽(세션 기록 · 검색 · 작업 리포트)이 쓴다.
pub(crate) fn list_all_rollouts(home: &Path) -> Vec<Rollout> {
    let mut all = scan_rollouts(home, true);
    // 압축하거나 푸는 중에는 둘 다 있을 수 있다 — 안 압축된 쪽만 남긴다.
    let plain: HashSet<String> = all.iter().filter(|r| !is_compressed(&r.path)).map(|r| r.id.clone()).collect();
    all.retain(|r| !is_compressed(&r.path) || !plain.contains(&r.id));
    all
}

/// `sessions/YYYY/MM/DD/rollout-*-<uuid>.jsonl`(`compressed` 면 `.jsonl.zst` 도) 전부. 날짜 폴더로 자르지 않는다 — 이어서 연 옛 세션은
/// 처음 만든 날짜 폴더에 계속 쌓인다. 심볼릭 링크는 따라가지 않는다(폴더 밖을 가리킬 수 있다).
/// ponytail: 회차마다 전부 stat 한다(이 기계 132개) — 수천 개가 돼 느려지면 (경로, mtime) 캐시를 둔다.
fn scan_rollouts(home: &Path, compressed: bool) -> Vec<Rollout> {
    let digits = |s: &str, n: usize| s.len() == n && s.bytes().all(|b| b.is_ascii_digit());
    let subdirs = |dir: &Path, n: usize| -> Vec<PathBuf> {
        match std::fs::read_dir(dir) {
            Ok(rd) => rd
                .flatten()
                .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()) && e.file_name().to_str().is_some_and(|s| digits(s, n)))
                .map(|e| e.path())
                .collect(),
            // Codex 를 한 번도 안 띄웠으면 폴더가 없다.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => {
                log::warn!("[codex-sessions] {} 읽기 실패: {e}", dir.display());
                Vec::new()
            }
        }
    };
    let mut out = Vec::new();
    for day in subdirs(&home.join("sessions"), 4).iter().flat_map(|y| subdirs(y, 2)).flat_map(|m| subdirs(&m, 2)) {
        let Ok(rd) = std::fs::read_dir(&day) else { continue };
        for e in rd.flatten() {
            let Some(id) = e.file_name().to_str().and_then(rollout_id) else { continue };
            if !compressed && is_compressed(&e.path()) {
                continue;
            }
            // 지우는 중이거나 링크면 건너뛴다 — 다음 회차에 다시 본다. `e.metadata()` 는 Windows 에서 폴더 항목에 적힌 크기라 남이 연 채
            // 덧붙이는 파일에서는 옛 값일 수 있다 — 파일을 열어 묻는다.
            let Ok(meta) = std::fs::symlink_metadata(e.path()) else { continue };
            if !meta.is_file() {
                continue;
            }
            out.push(Rollout { path: e.path(), id, mtime_ms: meta.modified().map_or(0, mtime_ms), size: meta.len() });
        }
    }
    raise_to_last_line(&mut out);
    out
}

/// `rollout-<시각>-<uuid>.jsonl[.zst]` → uuid(소문자). 그 밖의 이름은 None.
fn rollout_id(name: &str) -> Option<String> {
    let stem = name.strip_prefix("rollout-")?.trim_end_matches(".zst").strip_suffix(".jsonl")?;
    let id = stem.get(stem.len().checked_sub(36)?..)?;
    is_session_id(id).then(|| id.to_ascii_lowercase())
}

/// uuid 로 rollout 하나 — 목록에서 고른다(입력으로 경로를 만들지 않는다).
pub(crate) fn find_rollout(home: &Path, id: &str) -> Option<Rollout> {
    if !is_session_id(id) {
        return None;
    }
    list_all_rollouts(home).into_iter().find(|r| r.id.eq_ignore_ascii_case(id))
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct SessionMeta {
    pub id: String,
    pub cwd: String,
    /// 사람이 TUI 에서 연 최상위 스레드인가 — `codex exec`·하위 에이전트 스레드는 이어서 열 대상도, 칩에 붙일 대상도 아니다.
    pub interactive_root: bool,
    /// originator 가 정확히 "codex-tui" 인가. 공유 데몬에는 IDE 확장·`codex app` 같은 다른 클라이언트도 rollout 을 쓰는데, 그들은
    /// 프로세스 표의 TUI 로 안 잡혀 같은 cwd 의 TUI 수에도 안 든다 — 터미널 매핑은 TUI 가 쓴 것만 본다(기록 목록은 더 넓게 본다).
    pub tui: bool,
}

/// 2026-11-25 이 기계 132개 실측: TUI 는 originator "codex-tui"·source "vscode"·thread_source "user", exec 는
/// "codex_exec"·"exec"·"user". 하위 에이전트 스레드는 이 기계에 없어 표본이 없다 — Codex 의 SessionSource 는 하위 에이전트를
/// 객체(`{"subagent":…}`)로 적으므로 객체 source 는 `{"custom":…}`(Codex 피커가 보이는 것)만 받고, thread_source 도 "user"(또는
/// 없음)만 받는다. 모르는 값은 뺀다 — 잘못 붙이느니 모른다고 답한다.
fn is_interactive_root(p: &Value) -> bool {
    let source_ok = match &p["source"] {
        Value::String(s) => !matches!(s.as_str(), "exec" | "mcp"),
        Value::Object(o) => o.len() == 1 && o.contains_key("custom"),
        Value::Null => true,
        _ => false,
    };
    let thread_ok = match &p["thread_source"] {
        Value::Null => true,
        Value::String(s) => s == "user",
        _ => false,
    };
    p["originator"].as_str() != Some("codex_exec") && source_ok && thread_ok
}

fn parse_meta(line: &str) -> Option<SessionMeta> {
    let v: Value = serde_json::from_str(line).ok()?;
    if v["type"] != "session_meta" {
        return None;
    }
    let p = &v["payload"];
    let id = p["id"].as_str().filter(|s| is_session_id(s))?.to_ascii_lowercase();
    Some(SessionMeta {
        id,
        cwd: p["cwd"].as_str().unwrap_or_default().to_string(),
        interactive_root: is_interactive_root(p),
        tui: p["originator"] == "codex-tui",
    })
}

/// 첫 줄만, [`META_MAX_BYTES`] 까지.
fn read_meta(path: &Path) -> Option<SessionMeta> {
    let f = open_rollout(path, 0).ok()?;
    let mut line = Vec::new();
    BufReader::new(f.take(META_MAX_BYTES)).read_until(b'\n', &mut line).ok()?;
    parse_meta(std::str::from_utf8(&line).ok()?.trim_end())
}

/// session_meta 는 한 번 쓰이면 바뀌지 않는다 — 경로별로 기억한다. 실패(막 만들어져 첫 줄이 아직 덜 쓰임)는 기억하지 않는다.
/// ponytail: 지워진 rollout 의 항목도 남는다(파일 수만큼, 한 항목 수백 바이트) — 문제 되면 목록에 없는 키를 지운다.
static META_CACHE: Mutex<Option<HashMap<PathBuf, SessionMeta>>> = Mutex::new(None);

pub(crate) fn meta_cached(path: &Path) -> Option<SessionMeta> {
    if let Some(m) = META_CACHE.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).get(path) {
        return Some(m.clone());
    }
    let m = read_meta(path)?;
    META_CACHE.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).insert(path.to_path_buf(), m.clone());
    Some(m)
}

/// `\\?\C:\x` → `C:\x`, `\\?\UNC\srv\s` → `\\srv\s`. Codex 가 상태 DB 에 이 꼴로 적는다 — 셸에 넘기기 전에도 뗀다.
pub(crate) fn strip_verbatim(p: &str) -> String {
    if let Some(rest) = p.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{rest}");
    }
    p.strip_prefix(r"\\?\").unwrap_or(p).to_string()
}

fn cwd_key_for(p: &str, windows: bool) -> String {
    let s = strip_verbatim(p);
    if windows {
        s.replace('/', "\\").trim_end_matches('\\').to_lowercase()
    } else {
        s.trim_end_matches('/').to_string()
    }
}

/// 경로 비교 키 — `\\?\` 접두·끝 구분자를 떼고, Windows 는 대소문자·`/` 를 가리지 않는다.
pub(crate) fn cwd_key(p: &str) -> String {
    cwd_key_for(p, cfg!(windows))
}

// ── 실행 중인 TUI → 스레드 ─────────────────────────────────────────────────

/// 명령줄이 정한 **시작 모델** — 첫 기록 전의 새 세션은 rollout 이 없어 이것과 config.toml 로만 모델을 안다.
/// 이걸 안 보던 동안 `codex -m gpt-6-luna -c model_reasoning_effort=low` 로 띄운 세션의 칩이 config 기본값
/// (`GPT-6.2-Astra high`)을 보였다(2026-11-25 dev 앱 실측 — 화면은 `GPT-6-Luna low`).
#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct CodexStart {
    /// `-m/--model`, `-c model=…`, `-c model_reasoning_effort=…`.
    pub setting: ModelSetting,
    /// `-p/--profile` 로 떴다 — 프로필이 모델을 정할 수 있는데 프로필 표는 읽지 않는다.
    pub profile: bool,
    /// 일하는 폴더 — 첫 말을 하기 전에는 스레드가 없어 여기서만 안다(채팅의 `@` 목록). 명령줄만 풀었을 때는 빈 글.
    pub cwd: String,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct CodexArgv {
    /// `codex resume <uuid>` 로 뜬 경우 그 uuid(소문자).
    pub resume_id: Option<String>,
    /// `-C/--cd <dir>` 의 값 그대로(상대 경로일 수 있다) — TUI 는 session_meta.cwd 에 이 폴더를 적으므로 프로세스 cwd 가 아니라
    /// 이것이 그 TUI 의 cwd 다. 호출부가 프로세스 cwd 에 붙인다([`effective_cwd`]).
    pub cd: Option<String>,
    pub start: CodexStart,
}

/// `-c key=value` 한 개 — 값은 TOML 이라 따옴표가 붙어 올 수 있다(`model="gpt-6-luna"`).
fn apply_config_override(start: &mut ModelSetting, kv: &str) {
    let Some((key, value)) = kv.split_once('=') else { return };
    let value = value.trim().trim_matches(|c| c == '"' || c == '\'');
    if value.is_empty() {
        return;
    }
    match key.trim() {
        "model" => start.model = Some(value.to_string()),
        "model_reasoning_effort" => start.effort = Some(value.to_string()),
        _ => {}
    }
}

/// argv(0번은 프로그램) → 대화형 TUI 면 Some. 비대화 하위 커맨드·`--help`·`--version`·못 읽은 명령줄(빈 argv)은 None.
/// clap 은 위치 인자 뒤의 옵션도 받으므로(`codex resume <id> -C x`) 끝까지 훑는다.
pub(crate) fn codex_interactive_argv(args: &[String]) -> Option<CodexArgv> {
    if args.is_empty() {
        return None;
    }
    let mut out = CodexArgv::default();
    let mut sub: Option<&str> = None;
    let mut positional_only = false;
    let mut it = args.iter().skip(1);
    while let Some(a) = it.next() {
        let a = a.as_str();
        if !positional_only {
            match a {
                "-h" | "--help" | "-V" | "--version" => return None,
                "--" => {
                    positional_only = true;
                    continue;
                }
                "-C" | "--cd" => {
                    out.cd = it.next().cloned();
                    continue;
                }
                s if s.starts_with("--cd=") => {
                    out.cd = Some(s["--cd=".len()..].to_string());
                    continue;
                }
                "-m" | "--model" => {
                    out.start.setting.model = it.next().filter(|m| !m.is_empty()).cloned();
                    continue;
                }
                s if s.starts_with("--model=") => {
                    out.start.setting.model = Some(s["--model=".len()..].to_string()).filter(|m| !m.is_empty());
                    continue;
                }
                "-c" | "--config" => {
                    if let Some(kv) = it.next() {
                        apply_config_override(&mut out.start.setting, kv);
                    }
                    continue;
                }
                s if s.starts_with("--config=") => {
                    apply_config_override(&mut out.start.setting, &s["--config=".len()..]);
                    continue;
                }
                "-p" | "--profile" => {
                    out.start.profile = it.next().is_some();
                    continue;
                }
                s if s.starts_with("--profile=") => {
                    out.start.profile = true;
                    continue;
                }
                s if CODEX_VALUE_OPTS.contains(&s) => {
                    it.next();
                    continue;
                }
                s if s.starts_with('-') => continue,
                _ => {}
            }
        }
        match sub {
            None if CODEX_BATCH_SUBCOMMANDS.contains(&a) => return None,
            None => sub = Some(a),
            // fork 는 새 스레드를 만든다 — argv 의 id 는 지금 스레드가 아니다(새 rollout 이 시작 시각 규칙에 걸린다).
            Some("resume") if out.resume_id.is_none() && is_session_id(a) => out.resume_id = Some(a.to_ascii_lowercase()),
            Some(_) => {}
        }
    }
    out.cd = out.cd.filter(|d| !d.is_empty());
    Some(out)
}

/// `-C` 값을 프로세스 cwd 에 붙인다(절대 경로면 그대로). `.`·`..` 는 글자로만 정리한다 — session_meta.cwd 와 비교할 키라서.
pub(crate) fn effective_cwd(proc_cwd: &str, cd: Option<&str>) -> String {
    let Some(cd) = cd else { return proc_cwd.to_string() };
    let mut out = PathBuf::new();
    for c in Path::new(proc_cwd).join(cd).components() {
        match c {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out.to_string_lossy().into_owned()
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct CodexThread {
    pub id: String,
    /// `\\?\` 를 뗀 세션 cwd — 이어서 열 때 `cd` 할 곳.
    pub cwd: String,
    pub rollout: PathBuf,
    pub mtime_ms: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum CodexPick {
    Thread(CodexThread),
    /// 이 TUI 가 시작한 뒤 쓰인 기록이 없다 — 막 띄운 새 세션(rollout 은 첫 설정 변경 때에야 생긴다). 칩은 config 기본값을 보인다.
    Fresh,
    /// 하나로 못 정한다(같은 cwd 에 TUI 둘 이상·argv 의 세션 기록이 없음) — 칩도 재개도 하지 않는다.
    Unknown,
}

/// 꺼진 TUI 가 마지막으로 보인 뒤에도 그것의 쓰기로 칠 시간 — 관찰은 폴링(15~20초) 사이로만 하므로 실제 종료는 마지막
/// 관찰보다 늦고, 데몬이 그 뒤에 rollout 을 한 번 더 쓸 수 있다.
const GONE_GRACE_MS: i64 = 30_000;
/// 안 보이는 것을 확인한 뒤의 여유 — 그때는 이미 꺼져 있었으므로 데몬이 남은 줄을 마저 쓸 시간만 준다.
const GONE_FLUSH_MS: i64 = 2_000;
/// 꺼진 TUI 의 관찰 기록을 들고 있는 기간(관찰 메모리가 끝없이 자라지 않게).
const OBS_KEEP_MS: i64 = 24 * 60 * 60 * 1000;

/// 지금 도는 Codex TUI 하나 — (pid, 시작)이 신원이다(pid 는 재사용된다). `cwd` 는 `-C` 를 반영한 유효 cwd.
#[derive(Debug, Clone, Copy)]
pub(crate) struct LiveTui<'a> {
    pub pid: u32,
    pub start_ms: i64,
    pub cwd: &'a str,
    pub resume_id: Option<&'a str>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct TuiSeen {
    pid: u32,
    start_ms: i64,
    last_seen_ms: i64,
    /// 처음으로 안 보인 회차.
    gone_ms: Option<i64>,
}

impl TuiSeen {
    /// 이때까지 쓰인 것은 이 TUI 의 것일 수 있다.
    fn may_write_until(&self) -> i64 {
        (self.last_seen_ms + GONE_GRACE_MS).min(self.gone_ms.map_or(i64::MAX, |g| g + GONE_FLUSH_MS))
    }
}

/// 프로세스 수명 동안만 드는 관찰 메모리(저장하지 않는다) — cwd 별로 본 TUI 전부와, TUI 마다 마지막으로 모호하지 않게 고른 스레드.
/// 같은 cwd 의 다른 TUI 가 살아 있던 동안 쓰인 rollout 은 누구 것인지 모르므로 어느 쪽에도 붙이지 않는다(검토 1번: 남이 쓴
/// 스레드가 살아남은 TUI 에 붙어 재시작 때 남의 대화를 이어 열었다).
pub(crate) struct CodexObs {
    by_cwd: BTreeMap<String, Vec<TuiSeen>>,
    memo: BTreeMap<(u32, i64), CodexThread>,
}

/// 실행 중인 Codex TUI 의 스레드를 고른다. 같은 cwd 에 TUI 가 둘 이상 살아 있으면 모두 Unknown. 하나(A)뿐이면:
/// 1) 같은 cwd·TUI 가 쓴 대화형 최상위 스레드 중 A 시작 −2초 뒤 수정됐고, 같은 cwd 의 다른 TUI B 가 살아 있던 구간
///    [B 시작 −2초, B 마지막 관찰 +30초 또는 안 보이는 것을 확인한 때 +2초 가운데 이른 쪽] 밖에서 수정된 가장 최근 것 — TUI 안의 /resume·/new 를 따라간다. 고르면 기억한다.
/// 2) 없으면 기억해 둔 A 의 스레드(경합 전에 고른 것). 3) 없으면 argv 의 `resume <uuid>`(기록이 없으면 Unknown).
/// 4) 그것도 없으면 Fresh — 단 A 와 수명이 겹친 다른 TUI 가 그 cwd 에 있었으면 Unknown(그 TUI 의 쓰기를 못 가른다).
/// ponytail: 남은 천장 — 두 폴링 사이(~20초 안)에 떠서 rollout 을 쓰고 꺼진 TUI 는 관찰에 안 잡혀 그 스레드가 A 에 붙을 수
/// 있다. 정확히 잇는 길은 Codex 가 pid → 스레드를 어딘가에 남기거나(훅 환경에 TUI pid 가 오는지 확인 필요) 데몬에 물을 수 있게 될 때다.
impl CodexObs {
    pub(crate) const fn new() -> Self {
        Self { by_cwd: BTreeMap::new(), memo: BTreeMap::new() }
    }

    /// `cands` = 후보 rollout 과 그 session_meta. 결과는 pid → 고른 것(`tuis` 전부).
    pub(crate) fn pick_all(&mut self, now_ms: i64, tuis: &[LiveTui<'_>], cands: &[(&Rollout, &SessionMeta)]) -> HashMap<u32, CodexPick> {
        let alive: std::collections::HashSet<(u32, i64)> = tuis.iter().map(|t| (t.pid, t.start_ms)).collect();
        for t in tuis {
            let seen = self.by_cwd.entry(cwd_key(t.cwd)).or_default();
            match seen.iter_mut().find(|s| (s.pid, s.start_ms) == (t.pid, t.start_ms)) {
                Some(s) => s.last_seen_ms = now_ms,
                None => seen.push(TuiSeen { pid: t.pid, start_ms: t.start_ms, last_seen_ms: now_ms, gone_ms: None }),
            }
        }
        for s in self.by_cwd.values_mut().flatten().filter(|s| !alive.contains(&(s.pid, s.start_ms))) {
            s.gone_ms.get_or_insert(now_ms);
        }
        // 오래전에 꺼진 것은 버린다 — 단 지금 살아 있는 TUI 와 수명이 겹쳤던 것은 그 TUI 가 살아 있는 동안 남긴다(그동안 쓰인
        // rollout 을 계속 빼야 한다).
        for seen in self.by_cwd.values_mut() {
            let alive_starts: Vec<i64> = seen.iter().filter(|s| alive.contains(&(s.pid, s.start_ms))).map(|s| s.start_ms).collect();
            seen.retain(|s| {
                alive.contains(&(s.pid, s.start_ms))
                    || s.last_seen_ms >= now_ms - OBS_KEEP_MS
                    || alive_starts.iter().any(|&a| a <= s.last_seen_ms + GONE_GRACE_MS)
            });
        }
        self.by_cwd.retain(|_, seen| !seen.is_empty());
        self.memo.retain(|k, _| self.by_cwd.values().flatten().any(|s| (s.pid, s.start_ms) == *k));
        tuis.iter().map(|t| (t.pid, self.pick_one(t, &alive, cands))).collect()
    }

    fn pick_one(&mut self, t: &LiveTui<'_>, alive: &std::collections::HashSet<(u32, i64)>, cands: &[(&Rollout, &SessionMeta)]) -> CodexPick {
        let key = cwd_key(t.cwd);
        let me = (t.pid, t.start_ms);
        let others: Vec<TuiSeen> =
            self.by_cwd.get(&key).map_or_else(Vec::new, |v| v.iter().filter(|s| (s.pid, s.start_ms) != me).copied().collect());
        if others.iter().any(|s| alive.contains(&(s.pid, s.start_ms))) {
            return CodexPick::Unknown;
        }
        let contested = |mtime: i64| others.iter().any(|s| (s.start_ms - START_TOLERANCE_MS..=s.may_write_until()).contains(&mtime));
        let usable = |r: &Rollout, m: &SessionMeta| m.interactive_root && m.tui && m.id == r.id;
        let thread = |r: &Rollout, m: &SessionMeta| CodexThread { id: r.id.clone(), cwd: strip_verbatim(&m.cwd), rollout: r.path.clone(), mtime_ms: r.mtime_ms };
        let recent = cands
            .iter()
            .filter(|(r, m)| usable(r, m) && cwd_key(&m.cwd) == key && r.mtime_ms >= t.start_ms - START_TOLERANCE_MS && !contested(r.mtime_ms))
            // 같은 ms 면 id 로 정해 회차마다 같은 답을 낸다.
            .max_by(|(a, _), (b, _)| (a.mtime_ms, &a.id).cmp(&(b.mtime_ms, &b.id)));
        if let Some((r, m)) = recent {
            let th = thread(r, m);
            self.memo.insert(me, th.clone());
            return CodexPick::Thread(th);
        }
        if let Some(th) = self.memo.get(&me) {
            // 수정 시각만 새로 — 같은 세션이 두 터미널에 잡힐 때 최신 쪽을 가르는 값이다.
            let fresh = cands.iter().find(|(r, m)| usable(r, m) && r.id == th.id).map(|(r, m)| thread(r, m));
            return CodexPick::Thread(fresh.unwrap_or_else(|| th.clone()));
        }
        if let Some(id) = t.resume_id {
            return cands.iter().find(|(r, m)| usable(r, m) && r.id.eq_ignore_ascii_case(id)).map_or(CodexPick::Unknown, |(r, m)| CodexPick::Thread(thread(r, m)));
        }
        if others.iter().any(|s| s.last_seen_ms >= t.start_ms - START_TOLERANCE_MS) {
            CodexPick::Unknown
        } else {
            CodexPick::Fresh
        }
    }
}

static CODEX_OBS: Mutex<CodexObs> = Mutex::new(CodexObs::new());

/// [`CodexObs::pick_all`] 의 입력을 디스크에서 모은다 — 가장 이른 시작 근처 뒤에 수정된 것·argv id·기억한 스레드만 session_meta 를 읽는다.
pub(crate) fn pick_codex_threads(rollouts: &[Rollout], tuis: &[LiveTui<'_>]) -> HashMap<u32, CodexPick> {
    let Some(earliest) = tuis.iter().map(|t| t.start_ms).min() else { return HashMap::new() };
    let mut obs = CODEX_OBS.lock().unwrap_or_else(|e| e.into_inner());
    let wanted = |r: &Rollout| {
        r.mtime_ms >= earliest - START_TOLERANCE_MS
            || tuis.iter().any(|t| t.resume_id.is_some_and(|id| r.id.eq_ignore_ascii_case(id)))
            || obs.memo.values().any(|th| th.id == r.id)
    };
    let metas: Vec<(&Rollout, SessionMeta)> = rollouts.iter().filter(|r| wanted(r)).filter_map(|r| Some((r, meta_cached(&r.path)?))).collect();
    let cands: Vec<(&Rollout, &SessionMeta)> = metas.iter().map(|(r, m)| (*r, m)).collect();
    obs.pick_all(mtime_ms(SystemTime::now()), tuis, &cands)
}

/// 이 cwd 에서 TUI 가 쓴 대화형 최상위 스레드 중 가장 최근 rollout — 완료 알림 본문용.
pub(crate) fn newest_rollout_for_cwd(home: &Path, cwd: &str) -> Option<Rollout> {
    let key = cwd_key(cwd);
    let mut rs = list_rollouts(home);
    rs.sort_by(|a, b| b.mtime_ms.cmp(&a.mtime_ms));
    rs.into_iter().find(|r| meta_cached(&r.path).is_some_and(|m| m.interactive_root && m.tui && m.id == r.id && cwd_key(&m.cwd) == key))
}

// ── 모델·effort ────────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct ModelSetting {
    pub model: Option<String>,
    pub effort: Option<String>,
}

fn non_empty(v: &Value) -> Option<String> {
    v.as_str().filter(|s| !s.is_empty()).map(str::to_string)
}

/// `event_msg/thread_settings_applied`(/model 하면 턴이 없어도 곧바로 붙는다) 또는 `turn_context`(턴마다). 첫 TSA 에는
/// `reasoning_effort` 키가 아예 없을 수 있어 collaboration_mode 쪽을 본다 — 둘 다 null 이면 기본값(config)이다.
fn model_line(line: &str) -> Option<ModelSetting> {
    let settings = if line.contains("thread_settings_applied") {
        let v: Value = serde_json::from_str(line).ok()?;
        if v["type"] != "event_msg" || v["payload"]["type"] != "thread_settings_applied" {
            return None;
        }
        let ts = &v["payload"]["thread_settings"];
        ModelSetting { model: non_empty(&ts["model"]), effort: non_empty(&ts["reasoning_effort"]).or_else(|| non_empty(&ts["collaboration_mode"]["settings"]["reasoning_effort"])) }
    } else if line.contains(r#""type":"turn_context""#) {
        let v: Value = serde_json::from_str(line).ok()?;
        if v["type"] != "turn_context" {
            return None;
        }
        let p = &v["payload"];
        ModelSetting { model: non_empty(&p["model"]), effort: non_empty(&p["effort"]).or_else(|| non_empty(&p["collaboration_mode"]["settings"]["reasoning_effort"])) }
    } else {
        return None;
    };
    (settings.model.is_some() || settings.effort.is_some()).then_some(settings)
}

/// 끝에 가장 가까운 설정 줄. 없으면(첫 턴 전·꼬리 창 밖) None.
pub(crate) fn read_model_tail(path: &Path) -> Option<ModelSetting> {
    model_tail_within(path, MODEL_TAIL_BYTES)
}

/// 칩 폴링(창마다 15초)이 설정 줄이 멀리 있는 rollout 의 꼬리 수 MB 를 매번 다시 읽지 않게 — (경로, 크기, mtime)이 같으면 지난 답.
static MODEL_TAIL_CACHE: Mutex<BTreeMap<PathBuf, ((u64, SystemTime), Option<ModelSetting>)>> = Mutex::new(BTreeMap::new());

fn read_model_tail_cached(path: &Path) -> Option<ModelSetting> {
    // stat 이 실패하면(지우는 중) 캐시 없이 읽어 본다 — 읽기도 실패하면 None 이다.
    let Some(stamp) = std::fs::metadata(path).ok().and_then(|m| Some((m.len(), m.modified().ok()?))) else { return read_model_tail(path) };
    if let Some((s, v)) = MODEL_TAIL_CACHE.lock().unwrap_or_else(|e| e.into_inner()).get(path) {
        if *s == stamp {
            return v.clone();
        }
    }
    let v = read_model_tail(path);
    let mut cache = MODEL_TAIL_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    // 칩에 붙는 rollout 은 터미널 수만큼이다 — 스레드를 갈아탄 옛 항목이 쌓이면 통째로 비운다.
    if cache.len() >= 64 {
        cache.clear();
    }
    cache.insert(path.to_path_buf(), (stamp, v.clone()));
    v
}

fn model_tail_within(path: &Path, max_bytes: u64) -> Option<ModelSetting> {
    scan_lines_from_end_capped(path, max_bytes, model_line)
}

/// `config.toml` 최상위의 `model`·`model_reasoning_effort` — 표(`[..]`) 앞의 `key = "value"` 만 본다.
/// toml 크레이트를 들이지 않으려고 두 키만 손으로 읽는다(값은 모델 이름·effort 낱말이라 이스케이프가 없다).
fn parse_config_defaults(text: &str) -> ModelSetting {
    let mut out = ModelSetting::default();
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            break;
        }
        let Some((key, value)) = line.split_once('=') else { continue };
        let value = value.trim();
        let quoted = match value.chars().next() {
            Some(q @ ('"' | '\'')) => value[1..].split(q).next().filter(|_| value[1..].contains(q)),
            _ => None,
        };
        let Some(v) = quoted.filter(|v| !v.is_empty()).map(str::to_string) else { continue };
        match key.trim() {
            "model" => out.model = Some(v),
            "model_reasoning_effort" => out.effort = Some(v),
            _ => {}
        }
    }
    out
}

pub(crate) fn read_config_defaults(home: &Path) -> ModelSetting {
    match std::fs::read_to_string(home.join("config.toml")) {
        Ok(t) => parse_config_defaults(&t),
        // 설정을 안 만졌으면 파일이 없다 — Codex 내장 기본값은 모른다(칩은 모델을 못 정하면 안 그린다).
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => ModelSetting::default(),
        Err(e) => {
            log::warn!("[codex-sessions] config.toml 읽기 실패: {e}");
            ModelSetting::default()
        }
    }
}

#[derive(Deserialize)]
struct ModelsCacheFile {
    #[serde(default)]
    models: Vec<CachedModel>,
}

#[derive(Deserialize)]
struct CachedModel {
    slug: String,
    #[serde(default)]
    display_name: Option<String>,
    #[serde(default)]
    default_reasoning_level: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct ModelInfo {
    pub display_name: Option<String>,
    pub default_effort: Option<String>,
}

fn parse_models_cache(bytes: &[u8]) -> HashMap<String, ModelInfo> {
    match serde_json::from_slice::<ModelsCacheFile>(bytes) {
        Ok(f) => f
            .models
            .into_iter()
            .map(|m| (m.slug, ModelInfo { display_name: m.display_name.filter(|d| !d.is_empty()), default_effort: m.default_reasoning_level }))
            .collect(),
        // 형식이 바뀌었으면 표시 이름 대신 slug 를 보일 뿐이다.
        Err(e) => {
            log::warn!("[codex-sessions] models_cache.json 파싱 실패: {e}");
            HashMap::new()
        }
    }
}

/// 600KB 남짓이라 칩 폴링마다 다시 파싱하지 않는다 — (mtime, 크기)가 같으면 지난 결과.
static MODELS_CACHE: Mutex<Option<((SystemTime, u64), HashMap<String, ModelInfo>)>> = Mutex::new(None);

fn models_info(home: &Path) -> HashMap<String, ModelInfo> {
    let path = home.join("models_cache.json");
    let Some(stamp) = std::fs::metadata(&path).ok().and_then(|m| Some((m.modified().ok()?, m.len()))) else { return HashMap::new() };
    let mut cache = MODELS_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, map)) = cache.as_ref().filter(|(s, _)| *s == stamp) {
        return map.clone();
    }
    let map = match std::fs::read(&path) {
        Ok(b) => parse_models_cache(&b),
        Err(e) => {
            log::warn!("[codex-sessions] {} 읽기 실패: {e}", path.display());
            return HashMap::new();
        }
    };
    *cache = Some((stamp, map.clone()));
    map
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct CodexModel {
    pub model_id: String,
    /// TUI 상태줄과 같은 표시 이름(`GPT-6.2-Astra`) — 모르면 slug 그대로.
    pub model: String,
    pub effort: Option<String>,
}

/// rollout 꼬리 → 명령줄의 시작 모델 → config.toml. effort 가 끝까지 비면 그 모델의 기본 effort.
fn resolve_model(
    tail: Option<ModelSetting>,
    start: &ModelSetting,
    config: &ModelSetting,
    models: &HashMap<String, ModelInfo>,
) -> Option<CodexModel> {
    let tail = tail.unwrap_or_default();
    let model_id = tail.model.or_else(|| start.model.clone()).or_else(|| config.model.clone())?;
    let info = models.get(&model_id);
    let effort = tail
        .effort
        .or_else(|| start.effort.clone())
        .or_else(|| config.effort.clone())
        .or_else(|| info.and_then(|i| i.default_effort.clone()));
    Some(CodexModel { model: info.and_then(|i| i.display_name.clone()).unwrap_or_else(|| model_id.clone()), model_id, effort })
}

/// 칩에 보일 모델 — `rollout` 이 None 이면 아직 기록이 없는 새 세션이라 명령줄과 config 기본값만 본다.
pub(crate) fn codex_model(home: &Path, rollout: Option<&Path>, start: &CodexStart) -> Option<CodexModel> {
    let tail = rollout.and_then(read_model_tail_cached);
    // 기록에도 명령줄에도 모델이 없는데 프로필로 떴으면 프로필이 정했을 수 있다 — 틀린 칩보다 빈 칩.
    if start.profile && start.setting.model.is_none() && tail.as_ref().is_none_or(|t| t.model.is_none()) {
        return None;
    }
    resolve_model(tail, &start.setting, &read_config_defaults(home), &models_info(home))
}

// ── 마지막 응답(완료 알림 본문) ────────────────────────────────────────────

/// `event_msg/task_complete.last_agent_message`, 없으면(null — exec 표본 10건) `item_completed` AgentMessage 의 본문.
fn agent_message_line(line: &str) -> Option<String> {
    if !line.contains("task_complete") && !line.contains("AgentMessage") {
        return None;
    }
    let v: Value = serde_json::from_str(line).ok()?;
    let p = &v["payload"];
    if v["type"] != "event_msg" {
        return None;
    }
    let text = match p["type"].as_str()? {
        "task_complete" => non_empty(&p["last_agent_message"])?,
        "item_completed" if p["item"]["type"] == "AgentMessage" => {
            p["item"]["content"].as_array()?.iter().filter_map(|c| c["text"].as_str()).collect::<Vec<_>>().join("\n")
        }
        _ => return None,
    };
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_string())
}

pub(crate) fn last_agent_message_in(path: &Path) -> Option<String> {
    scan_lines_from_end_capped(path, MESSAGE_TAIL_BYTES, agent_message_line)
}

// ── 세션 기록 대화상자(claude_sessions.rs 가 Claude 목록과 합친다) ─────────────

/// 앞에서부터 읽을 때 모으는 한 줄의 상한 — 넘는 줄(world_state·compacted)은 대화 글이 아니라 모으지 않고 건너뛴다.
/// 2026-11-25 이 기계 TUI rollout 의 메시지 줄은 최대 4.2KB 였다.
const HISTORY_MAX_LINE: usize = 4 * 1024 * 1024;
/// 상세의 첫 프롬프트를 찾는 앞쪽 창.
const DETAIL_HEAD_BYTES: u64 = 32 * 1024 * 1024;
/// 상세의 최근 대화를 찾는 꼬리 창 — 메시지 사이에 수 MB 짜리 이미지·compact 줄이 낀다(MODEL_TAIL_BYTES 와 같은 이유).
const DETAIL_TAIL_BYTES: u64 = 24 * 1024 * 1024;

/// 앞에서부터 한 줄씩 `f` 에 넘긴다. `max_line` 보다 긴 줄은 메모리에 모으지 않고 `None` 으로 알린다 — 한 줄이 수십 MB 일 수
/// 있어 `read_until` 로는 파일 크기만큼 메모리를 잡는다. `f` 가 false 면 멈춘다.
fn for_each_line_capped(rd: impl Read, max_line: usize, mut f: impl FnMut(Option<&[u8]>) -> bool) -> std::io::Result<()> {
    for_each_line_capped_at(rd, max_line, |_, line, _| f(line))
}

/// [`for_each_line_capped`] 에 줄이 시작하는 바이트 위치(읽기 시작점 기준)와 줄바꿈으로 끝났는지를 더 준다 — 세션 검색 색인이
/// 턴이 시작한 위치부터 다시 읽고, 쓰는 중인 마지막 줄을 건너뛰는 데 쓴다.
pub(crate) fn for_each_line_capped_at(
    rd: impl Read,
    max_line: usize,
    mut f: impl FnMut(u64, Option<&[u8]>, bool) -> bool,
) -> std::io::Result<()> {
    let mut rd = BufReader::with_capacity(1 << 20, rd);
    let mut line = Vec::new();
    let mut overlong = false;
    let (mut pos, mut start) = (0u64, 0u64);
    loop {
        let buf = rd.fill_buf()?;
        if buf.is_empty() {
            // 줄바꿈 없이 끝난 마지막 줄 — 쓰는 중이라 잘렸을 수 있지만 파싱이 걸러 낸다.
            if overlong || !line.is_empty() {
                f(start, (!overlong).then_some(line.as_slice()), false);
            }
            return Ok(());
        }
        let (chunk, used, ends) = match memchr::memchr(b'\n', buf) {
            Some(i) => (&buf[..i], i + 1, true),
            None => (buf, buf.len(), false),
        };
        if !overlong {
            if line.len() + chunk.len() > max_line {
                overlong = true;
                line = Vec::new();
            } else {
                line.extend_from_slice(chunk);
            }
        }
        rd.consume(used);
        pos += used as u64;
        if ends {
            if !f(start, (!overlong).then_some(line.as_slice()), true) {
                return Ok(());
            }
            line.clear();
            overlong = false;
            start = pos;
        }
    }
}

struct HistoryHead {
    cwd: Option<String>,
    started_at_ms: Option<i64>,
    version: Option<String>,
    git_branch: Option<String>,
}

/// 첫 줄 session_meta — 대화형 최상위 스레드이고 id 가 파일 이름과 같을 때만.
fn history_head(line: &[u8], id: &str) -> Option<HistoryHead> {
    if line.len() as u64 > META_MAX_BYTES {
        return None; // read_meta 와 같은 상한 — 기록에는 보이는데 재시작 재개에서는 못 찾는 세션을 만들지 않는다
    }
    let v: Value = serde_json::from_slice(line).ok()?;
    let p = &v["payload"];
    if v["type"] != "session_meta" || !is_interactive_root(p) || !p["id"].as_str().is_some_and(|m| m.eq_ignore_ascii_case(id)) {
        return None;
    }
    Some(HistoryHead {
        cwd: non_empty(&p["cwd"]).map(|c| strip_verbatim(&c)),
        started_at_ms: p["timestamp"].as_str().or(v["timestamp"].as_str()).and_then(parse_rfc3339_ms),
        version: non_empty(&p["cli_version"]),
        git_branch: non_empty(&p["git"]["branch"]),
    })
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct HistoryMessage {
    pub(crate) role: AgentSessionRole,
    pub(crate) text: String,
    pub(crate) at_ms: Option<i64>,
}

/// `event_msg/item_completed` 의 UserMessage(`content[type=text].text`, 붙인 그림은 `local_image`)·AgentMessage(`content[].text`,
/// phase commentary·final_answer 둘 다 대화다) — 2026-11-25 이 기계 TUI rollout 3개의 키 구조 실측. 옛 형식
/// (`event_msg/user_message`·`response_item/message`)은 이 기계에 0건이라 읽지 않는다. 맨 따옴표 `"type":"UserMessage"` 는
/// JSON 구조에만 나온다(문자열 안의 따옴표는 이스케이프된다) — 파싱 전 거르기로만 쓰고 판정은 파싱한 구조로 한다.
pub(crate) fn history_message(line: &[u8]) -> Option<HistoryMessage> {
    let user = memmem::find(line, br#""type":"UserMessage""#).is_some();
    if memmem::find(line, b"item_completed").is_none() || !(user || memmem::find(line, br#""type":"AgentMessage""#).is_some()) {
        return None;
    }
    let v: Value = serde_json::from_slice(line).ok()?;
    let item = &v["payload"]["item"];
    if v["type"] != "event_msg" || v["payload"]["type"] != "item_completed" {
        return None;
    }
    let role = match item["type"].as_str()? {
        "UserMessage" => AgentSessionRole::User,
        "AgentMessage" => AgentSessionRole::Assistant,
        _ => return None,
    };
    let text = item["content"]
        .as_array()?
        .iter()
        .filter(|c| role == AgentSessionRole::Assistant || c["type"] == "text")
        .filter_map(|c| c["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n");
    let text = text.trim();
    (!text.is_empty()).then(|| HistoryMessage { role, text: text.to_string(), at_ms: v["timestamp"].as_str().and_then(parse_rfc3339_ms) })
}

fn model_of_line(line: &[u8]) -> Option<String> {
    if memmem::find(line, b"thread_settings_applied").is_none() && memmem::find(line, br#""type":"turn_context""#).is_none() {
        return None;
    }
    model_line(std::str::from_utf8(line).ok()?)?.model
}

/// rollout 하나 → 기록 목록 한 줄. exec·하위 에이전트 스레드·사람 프롬프트가 없는 세션(띄우고 아무것도 안 친 TUI)은 None.
/// 앞에서 끝까지 한 번 읽는다(메시지 수·첫/마지막 프롬프트·마지막 응답·모델) — 결과는 (경로, mtime, 크기)로 캐시된다.
/// ponytail: 진행 중인 세션은 자라므로 대화상자를 열 때마다 rollout 전체를 처음부터 다시 읽는다(155MB 에 1.5초 실측, 그동안
/// HISTORY_CACHE 를 쥔다). 문제 되면 경로별로 읽은 바이트 위치와 누적 값을 두고 커진 만큼만 이어 읽는다 — 끝의 덜 쓴 줄을 두 번
/// 세지 않게 마지막 줄바꿈까지만 누적해야 해서 `for_each_line_capped` 가 소비한 바이트를 돌려줘야 한다.
fn read_history_session(path: &Path, id: &str, mtime_ms: i64, size: u64) -> std::io::Result<Option<AgentSession>> {
    let mut head: Option<HistoryHead> = None;
    let mut first_line = true;
    let (mut messages, mut prompts) = (0u32, 0u32);
    let (mut first, mut last): (Option<HistoryMessage>, Option<HistoryMessage>) = (None, None);
    let (mut reply, mut model): (Option<String>, Option<String>) = (None, None);
    let mut last_at = None;
    for_each_line_capped(open_rollout(path, 0)?, HISTORY_MAX_LINE, |line| {
        if std::mem::take(&mut first_line) {
            head = line.and_then(|l| history_head(l, id));
            return head.is_some();
        }
        let Some(line) = line else { return true };
        if let Some(m) = history_message(line) {
            messages += 1;
            last_at = last_at.max(m.at_ms);
            match m.role {
                AgentSessionRole::User => {
                    prompts += 1;
                    if first.is_none() {
                        first = Some(m);
                    } else {
                        last = Some(m);
                    }
                }
                AgentSessionRole::Assistant => reply = Some(m.text),
            }
        } else if let Some(m) = model_of_line(line) {
            model = Some(m);
        }
        true
    })?;
    let (Some(head), Some(first)) = (head, first) else { return Ok(None) };
    let newest = last.as_ref().unwrap_or(&first);
    let first_prompt = collapse_ws(&first.text);
    Ok(Some(AgentSession {
        id: id.to_string(),
        agent: SessionAgent::Codex,
        project_dir: String::new(),
        // session_index 의 이름은 목록을 만들 때 덮는다 — 이름만 바꿔도 이 파일을 다시 읽지 않게.
        title: Some(truncate_chars(&first_prompt, TITLE_FROM_PROMPT_CHARS)),
        cwd: head.cwd,
        git_branch: head.git_branch,
        model,
        version: head.version,
        first_prompt: Some(truncate_chars(&first_prompt, LIST_PROMPT_CHARS)),
        last_prompt: Some(truncate_chars(&collapse_ws(&newest.text), LIST_PROMPT_CHARS)),
        last_agent_text: reply.map(|t| truncate_chars(&collapse_ws(&t), LIST_AGENT_CHARS)),
        message_count: messages,
        human_prompt_count: prompts,
        subagent_count: 0,
        started_at_ms: head.started_at_ms.or(first.at_ms),
        // 압축된 파일은 만든 때에 멈춘 수정 시각을 물려받는다([`last_line_ms`]) — 마지막 말의 시각이 더 늦으면 그것이다.
        updated_at_ms: last_at.map_or(mtime_ms, |at| mtime_ms.max(at)),
        size_bytes: size,
    }))
}

/// `session_index.jsonl` — `{id, thread_name, updated_at}` 를 덧붙여 쓴다(이름을 바꾸면 줄이 또 붙는다) → 마지막 줄이 이긴다.
fn read_thread_names(home: &Path) -> HashMap<String, String> {
    let path = home.join("session_index.jsonl");
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        // 이름을 붙인 스레드가 없으면 파일이 없다.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return HashMap::new(),
        Err(e) => {
            log::warn!("[codex-sessions] {} 읽기 실패: {e}", path.display());
            return HashMap::new();
        }
    };
    let mut names = HashMap::new();
    for v in text.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()) {
        let Some(id) = v["id"].as_str().filter(|s| is_session_id(s)).map(str::to_ascii_lowercase) else { continue };
        match non_empty(&v["thread_name"]) {
            Some(name) => names.insert(id, name),
            None => names.remove(&id),
        };
    }
    names
}

struct CachedHistory {
    mtime_ms: i64,
    size: u64,
    /// None = 목록에 안 보이는 rollout(exec 등) — 다시 읽지 않도록 캐시는 한다.
    session: Option<AgentSession>,
}

/// 경로 → 마지막으로 읽은 결과. 목록 호출 전체가 쥔다(claude_sessions 의 LIST_CACHE 와 같은 이유).
static HISTORY_CACHE: Mutex<BTreeMap<PathBuf, CachedHistory>> = Mutex::new(BTreeMap::new());

/// 기록 대화상자의 Codex 세션들과 훑은 rollout 수.
pub(crate) fn history_sessions(home: &Path) -> (Vec<AgentSession>, u32) {
    let mut cache = HISTORY_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    history_sessions_in(home, &mut cache)
}

fn history_sessions_in(home: &Path, cache: &mut BTreeMap<PathBuf, CachedHistory>) -> (Vec<AgentSession>, u32) {
    let found = list_all_rollouts(home);
    let mut stale: Vec<&Rollout> =
        found.iter().filter(|r| !cache.get(&r.path).is_some_and(|c| c.mtime_ms == r.mtime_ms && c.size == r.size)).collect();
    stale.sort_by_key(|r| std::cmp::Reverse(r.size));
    for (r, read) in read_parallel(&stale, |r| read_history_session(&r.path, &r.id, r.mtime_ms, r.size)) {
        match read {
            Ok(session) => {
                cache.insert(r.path.clone(), CachedHistory { mtime_ms: r.mtime_ms, size: r.size, session });
            }
            Err(e) => {
                // 쓰는 중 잠김·권한 — 이번 목록에서만 빠지고 캐시하지 않아 다음에 다시 읽는다.
                log::warn!("[codex-sessions] {} 읽기 실패: {e}", r.path.display());
                cache.remove(&r.path);
            }
        }
    }
    let names = read_thread_names(home);
    let mut sessions = Vec::new();
    let mut fresh = BTreeMap::new();
    for r in &found {
        let Some(entry) = cache.remove(&r.path) else { continue };
        if let Some(s) = &entry.session {
            let mut s = s.clone();
            if let Some(name) = names.get(&s.id) {
                s.title = Some(name.clone());
            }
            sessions.push(s);
        }
        fresh.insert(r.path.clone(), entry);
    }
    // 지워진 rollout 의 캐시는 버린다.
    *cache = fresh;
    (sessions, found.len() as u32)
}

/// 상세·위치 열기가 받은 id → rollout. 경로는 받지 않는다 — uuid 를 검사하고 sessions 폴더를 훑어 찾는다(보안 경계).
/// exec·하위 에이전트 스레드는 목록에 없으니 없는 것으로 답한다.
pub(crate) fn history_rollout(home: &Path, id: &str) -> Result<Rollout, IpcError> {
    if !is_session_id(id) {
        return Err(IpcError::new(ErrorCode::Io, text_tools::codex_session_bad_id(id)));
    }
    find_rollout(home, id)
        .filter(|r| meta_cached(&r.path).is_some_and(|m| m.interactive_root && m.id == r.id))
        .ok_or_else(|| IpcError::new(ErrorCode::NotFound, text_tools::claude_session_not_found(id)))
}

pub(crate) fn history_detail_in(home: &Path, id: &str) -> Result<AgentSessionDetail, IpcError> {
    let r = history_rollout(home, id)?;
    let read_err = |e: std::io::Error| match e.kind() {
        std::io::ErrorKind::NotFound => IpcError::new(ErrorCode::NotFound, text_tools::claude_session_not_found(id)),
        _ => IpcError::new(ErrorCode::Io, text_tools::claude_session_read_failed(&r.path.display().to_string(), &e)),
    };
    let (mut cwd, mut git_branch) = (None, None);
    let mut first: Option<HistoryMessage> = None;
    let mut first_line = true;
    let file = open_rollout(&r.path, 0).map_err(read_err)?;
    for_each_line_capped(file.take(DETAIL_HEAD_BYTES), HISTORY_MAX_LINE, |line| {
        if std::mem::take(&mut first_line) {
            if let Some(h) = line.and_then(|l| history_head(l, id)) {
                (cwd, git_branch) = (h.cwd, h.git_branch);
            }
            return true;
        }
        first = line.and_then(history_message).filter(|m| m.role == AgentSessionRole::User);
        first.is_none()
    })
    .map_err(read_err)?;

    // 끝에서부터 모은다(최신 → 오래된). 끝 8개가 전부 에이전트 말이면 더 거슬러 올라가 마지막 사람 프롬프트를 가장 오래된
    // 칸과 바꾼다 — claude_sessions::detail_in 과 같은 규칙.
    let mut recent: Vec<AgentSessionMessage> = Vec::new();
    let mut has_user = false;
    let mut last_user: Option<AgentSessionMessage> = None;
    let mut take_older = |m: HistoryMessage| -> Option<()> {
        let full = recent.len() >= DETAIL_RECENT_COUNT;
        if full && m.role == AgentSessionRole::Assistant {
            return None;
        }
        let msg = AgentSessionMessage { role: m.role, text: truncate_chars(&m.text, DETAIL_RECENT_CHARS), timestamp_ms: m.at_ms };
        if full {
            last_user = Some(msg);
            return Some(());
        }
        has_user |= m.role == AgentSessionRole::User;
        recent.push(msg);
        (recent.len() >= DETAIL_RECENT_COUNT && has_user).then_some(())
    };
    if is_compressed(&r.path) {
        // 뒤에서부터 못 읽는다 — 끝까지 풀며 글만 모은 뒤 거꾸로 넘긴다.
        let mut all = Vec::new();
        for_each_line_capped(open_rollout(&r.path, 0).map_err(read_err)?, HISTORY_MAX_LINE, |line| {
            all.extend(line.and_then(history_message));
            true
        })
        .map_err(read_err)?;
        let _: Option<()> = all.into_iter().rev().find_map(take_older);
    } else {
        let _: Option<()> = scan_lines_from_end_capped(&r.path, DETAIL_TAIL_BYTES, |l| take_older(history_message(l.as_bytes())?));
    }
    if let Some(u) = last_user {
        recent.pop();
        recent.push(u);
    }
    recent.reverse();

    Ok(AgentSessionDetail {
        first_prompt: first.map_or_else(String::new, |m| truncate_chars(&m.text, DETAIL_FIRST_PROMPT_CHARS)),
        recent,
        cwd_exists: cwd.as_deref().is_some_and(|c| Path::new(c).is_dir()),
        cwd,
        git_branch,
        account_uuid: None,
        subagents: Vec::new(),
    })
}

// ── 작업 리포트의 Codex 프롬프트(report.rs) ────────────────────────────────

/// `history.jsonl`(`{session_id, ts(unix 초), text}`, TUI 프롬프트마다 한 줄) 중 그 세션 rollout 의 session_meta cwd 가
/// `project_path` 이고 대화형 최상위 스레드인 것 → (ts, 원문). exec 는 빠진다. rollout 이 없는 세션(지운 기록)은 어느
/// 프로젝트인지 몰라 뺀다 — 엉뚱한 프로젝트 리포트에 섞이느니 빠지는 쪽이 낫다. cwd 는 정확히 같을 때만(Claude 전사 폴더와 같은 기준).
pub(crate) fn project_prompts(home: &Path, project_path: &str) -> Vec<(i64, String)> {
    let key = cwd_key(project_path);
    prompt_index(home).iter().filter(|(k, _, _)| *k == key).map(|(_, ts, t)| (*ts, t.clone())).collect()
}

/// history.jsonl 한 줄 → (그 세션 rollout 의 cwd 키, ts, 원문). 대화형 최상위가 아니거나 rollout 이 없는 세션의 줄은 뺀다.
type PromptIndex = std::sync::Arc<Vec<(String, i64, String)>>;

/// 리포트·잔디가 프로젝트·기간마다 부르므로 history.jsonl 파싱과 sessions 폴더 훑기는 (경로, mtime, 크기)마다 한 번만 한다.
/// 프롬프트를 칠 때마다 이 파일이 자라 키가 바뀐다 — 그때 rollout 이 아직 없던 세션도 다시 이어 본다.
static PROMPT_INDEX: Mutex<Option<((PathBuf, SystemTime, u64), PromptIndex)>> = Mutex::new(None);

fn prompt_index(home: &Path) -> PromptIndex {
    let path = home.join("history.jsonl");
    let stamp = std::fs::metadata(&path).ok().and_then(|m| Some((path.clone(), m.modified().ok()?, m.len())));
    // 만드는 동안 쥔다 — 동시에 온 호출들이 같은 파일을 여러 번 파싱하지 않게.
    let mut cache = PROMPT_INDEX.lock().unwrap_or_else(|e| e.into_inner());
    if let (Some(s), Some((cached, idx))) = (&stamp, cache.as_ref()) {
        if s == cached {
            return idx.clone();
        }
    }
    let idx = std::sync::Arc::new(build_prompt_index(home, &path));
    if let Some(s) = stamp {
        *cache = Some((s, idx.clone()));
    }
    idx
}

fn build_prompt_index(home: &Path, path: &Path) -> Vec<(String, i64, String)> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        // 기록을 끈 설정·Codex 를 안 쓴 머신.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Vec::new(),
        Err(e) => {
            log::warn!("[codex-sessions] {} 읽기 실패: {e}", path.display());
            return Vec::new();
        }
    };
    let rollouts: HashMap<String, PathBuf> = list_all_rollouts(home).into_iter().map(|r| (r.id, r.path)).collect();
    let mut cwd_of: HashMap<String, Option<String>> = HashMap::new();
    let mut out = Vec::new();
    for v in text.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()) {
        let (Some(id), Some(ts), Some(prompt)) =
            (v["session_id"].as_str().filter(|s| is_session_id(s)), v["ts"].as_i64(), v["text"].as_str().filter(|t| !t.trim().is_empty()))
        else {
            continue;
        };
        let id = id.to_ascii_lowercase();
        let key = cwd_of
            .entry(id.clone())
            .or_insert_with(|| rollouts.get(&id).and_then(|p| meta_cached(p)).filter(|m| m.interactive_root && m.id == id).map(|m| cwd_key(&m.cwd)))
            .clone();
        if let Some(key) = key {
            out.push((key, ts, prompt.to_string()));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const U1: &str = "01a20635-598b-7000-8000-000000000001";
    const U2: &str = "01a20778-0000-7000-8000-000000000002";
    const U3: &str = "01a20999-0000-7000-8000-000000000003";

    fn meta_line(id: &str, cwd: &str, originator: &str, source: &str) -> String {
        format!(
            r#"{{"timestamp":"2026-11-25T08:14:57.225Z","type":"session_meta","payload":{{"id":"{id}","session_id":"{id}","cwd":{},"originator":"{originator}","source":{source},"thread_source":"user","base_instructions":{{"text":"x"}}}}}}"#,
            serde_json::to_string(cwd).unwrap()
        )
    }

    fn rollout(id: &str, mtime_ms: i64) -> Rollout {
        Rollout { path: PathBuf::from(format!("rollout-2026-11-25T17-14-57-{id}.jsonl")), id: id.into(), mtime_ms, size: 0 }
    }

    fn meta(id: &str, cwd: &str, root: bool) -> SessionMeta {
        SessionMeta { id: id.into(), cwd: cwd.into(), interactive_root: root, tui: true }
    }

    #[test]
    fn codex_sessions_meta_classifies_interactive_root_threads() {
        let tui = parse_meta(&meta_line(U1, r"\\?\F:\work", "codex-tui", r#""vscode""#)).unwrap();
        assert_eq!(tui, meta(U1, r"\\?\F:\work", true));
        let ide = parse_meta(&meta_line(U1, "F:\\w", "codex_vscode", r#""vscode""#)).unwrap();
        assert!(ide.interactive_root && !ide.tui, "other clients stay in the history list but are not terminal TUIs");
        assert!(!parse_meta(&meta_line(U1, "F:\\w", "codex_exec", r#""exec""#)).unwrap().interactive_root, "exec");
        assert!(!parse_meta(&meta_line(U1, "F:\\w", "codex-tui", r#"{"subagent":{"thread_spawn":{}}}"#)).unwrap().interactive_root, "sub-agent");
        assert!(parse_meta(&meta_line(U1, "F:\\w", "codex-tui", r#"{"custom":"atlas"}"#)).unwrap().interactive_root);
        assert!(parse_meta(&meta_line(U1, "F:\\w", "codex-tui", r#""cli""#)).unwrap().interactive_root);
        let child = meta_line(U1, "F:\\w", "codex-tui", r#""cli""#).replace(r#""thread_source":"user""#, r#""thread_source":"subagent""#);
        assert!(!parse_meta(&child).unwrap().interactive_root, "non-user thread_source");
        assert_eq!(parse_meta(r#"{"type":"turn_context","payload":{}}"#), None);
        assert_eq!(parse_meta(&meta_line("../../x", "F:\\w", "codex-tui", r#""cli""#)), None, "id must be a uuid");
    }

    #[test]
    fn codex_sessions_lists_rollouts_and_reads_first_line_only() {
        let dir = tempfile::tempdir().unwrap();
        let day = dir.path().join("sessions").join("2026").join("11").join("25");
        std::fs::create_dir_all(&day).unwrap();
        let name = format!("rollout-2026-11-25T17-14-57-{U1}.jsonl");
        // 둘째 줄이 거대해도 첫 줄만 읽는다.
        std::fs::write(day.join(&name), format!("{}\n{}\n", meta_line(U1, "F:\\w", "codex-tui", r#""vscode""#), "y".repeat(3_000_000))).unwrap();
        std::fs::write(day.join("rollout-2026-11-25T17-14-57-not-a-uuid.jsonl"), "{}").unwrap();
        std::fs::write(day.join(format!("other-{U2}.jsonl")), "{}").unwrap();
        std::fs::create_dir_all(dir.path().join("sessions").join("notes").join("11").join("25")).unwrap();
        let rs = list_rollouts(dir.path());
        assert_eq!(rs.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), [U1]);
        assert!(rs[0].mtime_ms > 0);
        assert_eq!(read_meta(&rs[0].path), Some(meta(U1, "F:\\w", true)));
        assert_eq!(find_rollout(dir.path(), &U1.to_uppercase()).map(|r| r.id), Some(U1.to_string()));
        assert_eq!(find_rollout(dir.path(), "../sessions"), None);
        assert!(list_rollouts(&dir.path().join("missing")).is_empty());
        // 첫 줄이 상한보다 길면 읽지 않는다.
        let big = day.join(format!("rollout-2026-11-25T17-14-58-{U2}.jsonl"));
        std::fs::write(&big, format!("{}\n", meta_line(U2, &"z".repeat(2 * 1024 * 1024), "codex-tui", r#""vscode""#))).unwrap();
        assert_eq!(read_meta(&big), None);
    }

    #[test]
    fn codex_sessions_rollout_id_and_uuid_validation() {
        assert_eq!(rollout_id(&format!("rollout-2026-11-25T17-14-57-{}.jsonl", U1.to_uppercase())).as_deref(), Some(U1));
        assert_eq!(rollout_id("rollout-.jsonl"), None);
        assert_eq!(rollout_id(&format!("rollout-x-{U1}.json")), None);
        assert_eq!(rollout_id("rollout-2026-11-25T17-14-57-0000000-0000-0000-0000-000000000000/.jsonl"), None);
    }

    #[test]
    fn codex_sessions_cwd_key_normalizes() {
        assert_eq!(cwd_key_for(r"\\?\F:\Work\Repo\", true), cwd_key_for("f:/work/repo", true));
        assert_eq!(cwd_key_for(r"\\?\UNC\srv\share\x", true), cwd_key_for(r"\\SRV\share\x", true));
        assert_ne!(cwd_key_for("/home/a/Repo/", false), cwd_key_for("/home/a/repo", false), "case matters off Windows");
        assert_eq!(cwd_key_for("/home/a/repo/", false), "/home/a/repo");
        assert_eq!(strip_verbatim(r"\\?\C:\x"), r"C:\x");
    }

    #[test]
    fn codex_sessions_argv_detects_interactive_tui() {
        let argv = |s: &str| codex_interactive_argv(&s.split_whitespace().map(str::to_string).collect::<Vec<_>>());
        let plain = Some(CodexArgv::default());
        assert_eq!(argv("codex.exe"), plain);
        let started = |model: Option<&str>, effort: Option<&str>, profile: bool| {
            Some(CodexArgv { start: CodexStart { setting: ModelSetting { model: model.map(Into::into), effort: effort.map(Into::into) }, profile, ..Default::default() }, ..Default::default() })
        };
        // 시작 모델 — 첫 기록 전의 칩은 이것으로 그린다(config 기본값이 아니라).
        assert_eq!(argv("codex -m gpt-6-luna fix the bug"), started(Some("gpt-6-luna"), None, false));
        assert_eq!(argv("codex --model=gpt-6-sol -c model_reasoning_effort=\"low\""), started(Some("gpt-6-sol"), Some("low"), false));
        assert_eq!(argv("codex -c model_reasoning_effort=max --config model=gpt-6-luna"), started(Some("gpt-6-luna"), Some("max"), false));
        assert_eq!(argv("codex -p work"), started(None, None, true));
        assert_eq!(argv("codex --profile=work -m gpt-6-luna"), started(Some("gpt-6-luna"), None, true));
        assert_eq!(argv("codex -c model=exec --no-alt-screen"), started(Some("exec"), None, false), "option values are not subcommands");
        assert_eq!(argv("codex fork 01a20635-598b-7000-8000-000000000001"), plain, "fork makes a new thread");
        assert_eq!(argv(&format!("codex resume --all {}", U1.to_uppercase())), Some(CodexArgv { resume_id: Some(U1.into()), ..Default::default() }));
        assert_eq!(argv("codex resume --last"), plain);
        // -C/--cd: TUI 의 cwd 는 이 폴더다. 위치 인자 뒤에 와도 받는다.
        let cd = |d: &str| Some(CodexArgv { cd: Some(d.into()), ..Default::default() });
        assert_eq!(argv(r"codex -C F:\repo"), cd(r"F:\repo"));
        assert_eq!(argv("codex --cd sub fix it"), cd("sub"));
        assert_eq!(argv("codex --cd=../x"), cd("../x"));
        assert_eq!(argv("codex fix -C exec"), cd("exec"), "the -C value is not a subcommand");
        assert_eq!(argv(&format!("codex resume {U1} -C repo")), Some(CodexArgv { resume_id: Some(U1.into()), cd: Some("repo".into()), ..Default::default() }));
        assert_eq!(argv("codex --cd="), plain);
        assert_eq!(argv("codex -C repo exec x"), None, "batch subcommand after -C");
        for batch in ["codex exec draw", "codex e x", "codex -m m exec x", "codex app-server --listen unix:// --managed-daemon", "codex app-server daemon pid-update-loop", "codex review", "codex login", "codex --help", "codex -V", "codex mcp list"] {
            assert_eq!(argv(batch), None, "{batch}");
        }
        assert_eq!(codex_interactive_argv(&[]), None, "unreadable command line");

        let sep = std::path::MAIN_SEPARATOR;
        let base = if cfg!(windows) { r"F:\other" } else { "/other" };
        let abs = if cfg!(windows) { r"F:\repo" } else { "/repo" };
        assert_eq!(effective_cwd(base, None), base);
        assert_eq!(effective_cwd(base, Some(abs)), abs, "absolute -C wins");
        assert_eq!(effective_cwd(base, Some("sub")), format!("{base}{sep}sub"));
        assert_eq!(cwd_key(&effective_cwd(base, Some("./a/../b/."))), cwd_key(&format!("{base}{sep}b")));
        assert_eq!(cwd_key(&effective_cwd(base, Some(".."))), cwd_key(if cfg!(windows) { r"F:\" } else { "/" }));
    }

    fn id_of(p: &CodexPick) -> String {
        match p {
            CodexPick::Thread(t) => t.id.clone(),
            other => format!("{other:?}"),
        }
    }

    fn tui<'a>(pid: u32, start_ms: i64, cwd: &'a str) -> LiveTui<'a> {
        LiveTui { pid, start_ms, cwd, resume_id: None }
    }

    // Windows 경로의 같음(대소문자 · `\\?\` · 끝 구분자)을 전제로 짠 벡터다 — cwd_key 는 다른 OS 에서 그 규칙을 쓰지 않는다
    #[cfg(windows)]
    #[test]
    fn codex_sessions_pick_thread_heuristic() {
        let cwd = r"F:\work";
        let start = 1_800_000_000_000;
        let fresh = rollout(U1, start + 400);
        let m_fresh = meta(U1, r"\\?\F:\Work\", true);
        let old = rollout(U2, start - 60_000);
        let m_old = meta(U2, cwd, true);
        // 관찰 이력이 없는 새 메모리로 한 번 고른다.
        let pick = |resume: Option<&str>, c: &[(&Rollout, &SessionMeta)]| {
            CodexObs::new().pick_all(start + 100_000, &[LiveTui { resume_id: resume, ..tui(1, start, cwd) }], c).remove(&1).unwrap()
        };

        // 새 세션: 시작 0.4초 뒤 생긴 rollout(cwd 는 대소문자·접두·끝 구분자가 달라도 같다). cwd 는 \\?\ 를 떼서 준다.
        assert_eq!(pick(None, &[(&fresh, &m_fresh), (&old, &m_old)]), CodexPick::Thread(CodexThread { id: U1.into(), cwd: r"F:\Work\".into(), rollout: fresh.path.clone(), mtime_ms: start + 400 }));
        // 아직 아무 기록도 없다 → Fresh(칩은 config 기본값).
        assert_eq!(pick(None, &[(&old, &m_old)]), CodexPick::Fresh);
        // `codex resume <id>` 로 떴고 아직 안 썼다 → argv 의 id.
        assert_eq!(id_of(&pick(Some(U2), &[(&old, &m_old)])), U2);
        assert_eq!(pick(Some(U3), &[(&old, &m_old)]), CodexPick::Unknown, "argv id without a rollout");
        // TUI 안에서 /resume 으로 옛 스레드(U2)로 갈아탔다 — 미끼(시작 직후 만든 U1)보다 나중에 쓰인 쪽.
        let switched = rollout(U2, start + 30_000);
        assert_eq!(id_of(&pick(None, &[(&fresh, &m_fresh), (&switched, &m_old)])), U2);
        // exec·하위 에이전트 스레드는 아무리 최근이어도 안 고른다.
        let exec = rollout(U3, start + 90_000);
        assert_eq!(id_of(&pick(None, &[(&fresh, &m_fresh), (&exec, &meta(U3, cwd, false))])), U1);
        // TUI 가 아닌 클라이언트(IDE 확장 등)가 쓴 스레드도 안 고른다.
        let ide = SessionMeta { tui: false, ..meta(U3, cwd, true) };
        assert_eq!(id_of(&pick(None, &[(&fresh, &m_fresh), (&exec, &ide)])), U1);
        // 다른 cwd 의 기록은 안 고른다.
        assert_eq!(pick(None, &[(&exec, &meta(U3, r"F:\other", true))]), CodexPick::Fresh);
        // 파일 이름과 meta id 가 다르면 쓰지 않는다.
        assert_eq!(pick(None, &[(&fresh, &meta(U2, cwd, true))]), CodexPick::Fresh);
        // 같은 cwd 에 TUI 가 둘 살아 있으면 무엇이 있든 둘 다 Unknown. 다른 cwd 의 TUI 는 상관없다.
        let got = CodexObs::new().pick_all(start + 100_000, &[tui(1, start, cwd), tui(2, start, r"f:/WORK/"), tui(3, start, r"F:\other")], &[(&fresh, &m_fresh)]);
        assert_eq!((&got[&1], &got[&2], &got[&3]), (&CodexPick::Unknown, &CodexPick::Unknown, &CodexPick::Fresh));
    }

    /// 검토 1번: 같은 cwd 의 다른 TUI 가 살아 있던 동안 쓰인 rollout 은 그 TUI 가 꺼진 뒤에도 살아남은 TUI 에 붙이지 않는다.
    #[test]
    fn codex_sessions_pick_excludes_rollouts_written_while_another_tui_lived() {
        let cwd = r"F:\work";
        let t0 = 1_800_000_000_000;
        let s = 1_000; // 초
        let (a, b, c) = (tui(1, t0, cwd), tui(2, t0 + 600 * s, cwd), tui(3, t0 + 2_000 * s, cwd));
        let m = |id: &str| meta(id, cwd, true);
        let (m1, m2, m3, m4) = (m(U1), m(U2), m(U3), m(U4));
        let mut obs = CodexObs::new();

        // A 는 자기 스레드 U1 을 쓰고 한동안 쉰다 — 모호하지 않으니 기억한다.
        let ta = rollout(U1, t0 + 10 * s);
        assert_eq!(id_of(&obs.pick_all(t0 + 20 * s, &[a], &[(&ta, &m1)])[&1]), U1);
        // B 가 같은 폴더에서 뜨며 미끼(U2)를 쓰고, 자기 스레드 U3 를 쓴다 — 둘이 사는 동안은 둘 다 Unknown.
        let decoy = rollout(U2, b.start_ms + 500);
        let got = obs.pick_all(b.start_ms + 5 * s, &[a, b], &[(&ta, &m1), (&decoy, &m2)]);
        assert_eq!((&got[&1], &got[&2]), (&CodexPick::Unknown, &CodexPick::Unknown));
        let tb = rollout(U3, b.start_ms + 60 * s);
        let got = obs.pick_all(b.start_ms + 70 * s, &[a, b], &[(&ta, &m1), (&decoy, &m2), (&tb, &m3)]);
        assert_eq!(got[&1], CodexPick::Unknown);
        // B 가 꺼졌다(마지막 관찰 +70초). 데몬이 그 뒤 20초에 U3 를 한 번 더 썼어도(유예 30초 안) A 는 여전히 자기 U1.
        let tb = rollout(U3, b.start_ms + 90 * s);
        assert_eq!(id_of(&obs.pick_all(b.start_ms + 100 * s, &[a], &[(&ta, &m1), (&decoy, &m2), (&tb, &m3)])[&1]), U1);

        // 둘째 경합: C 가 사는 동안 A 도 U1 을 썼다 → C 가 꺼진 뒤 U1 도 경합 구간 안이라 후보가 없다 → 기억한 U1(수정 시각은 새로).
        let got = obs.pick_all(c.start_ms + 10 * s, &[a, c], &[(&ta, &m1)]);
        assert_eq!(got[&1], CodexPick::Unknown);
        let ta2 = rollout(U1, c.start_ms + 20 * s);
        let tc = rollout(U4, c.start_ms + 30 * s);
        obs.pick_all(c.start_ms + 40 * s, &[a, c], &[(&ta2, &m1), (&tc, &m4)]);
        let all = [(&ta2, &m1), (&tc, &m4), (&tb, &m3), (&decoy, &m2)];
        match &obs.pick_all(c.start_ms + 80 * s, &[a], &all)[&1] {
            CodexPick::Thread(t) => assert_eq!((t.id.as_str(), t.mtime_ms), (U1, c.start_ms + 20 * s), "memo survives the contest"),
            other => panic!("{other:?}"),
        }
        // 경합이 끝난 뒤 A 가 /resume 으로 B 의 스레드(U3)로 갈아타 쓰면 그쪽을 따라간다.
        let tb2 = rollout(U3, c.start_ms + 200 * s);
        assert_eq!(id_of(&obs.pick_all(c.start_ms + 210 * s, &[a], &[(&ta2, &m1), (&tc, &m4), (&tb2, &m3)])[&1]), U3);
    }

    #[test]
    fn codex_sessions_pick_survivor_waits_for_a_write_after_the_other_tui_left() {
        let cwd = r"F:\work";
        let t0 = 1_800_000_000_000;
        let s = 1_000;
        let (a, b) = (tui(1, t0, cwd), tui(2, t0 + 100 * s, cwd));
        let (m1, m2) = (meta(U1, cwd, true), meta(U2, cwd, true));
        let mut obs = CodexObs::new();
        let ta = rollout(U1, t0 + 5 * s);
        obs.pick_all(t0 + 10 * s, &[a], &[(&ta, &m1)]);
        obs.pick_all(b.start_ms + 10 * s, &[a, b], &[(&ta, &m1)]);
        let tb = rollout(U2, b.start_ms + 20 * s);
        obs.pick_all(b.start_ms + 30 * s, &[a, b], &[(&ta, &m1), (&tb, &m2)]);
        // A 가 꺼졌다(마지막 관찰 b+30초). B 의 U2 는 A 가 살던 구간에 쓰였다 — 누구 것인지 모르고, A 와 수명이 겹쳤으니 Fresh 도 아니다.
        assert_eq!(obs.pick_all(b.start_ms + 50 * s, &[b], &[(&ta, &m1), (&tb, &m2)])[&2], CodexPick::Unknown);
        // A 의 마지막 관찰 +30초 뒤에 쓰이면 B 의 것이다.
        let tb = rollout(U2, b.start_ms + 61 * s);
        assert_eq!(id_of(&obs.pick_all(b.start_ms + 70 * s, &[b], &[(&ta, &m1), (&tb, &m2)])[&2]), U2);
        // A 와 수명이 겹치지 않은 새 TUI 는 기록이 없으면 Fresh 다.
        let d = tui(4, b.start_ms + 500 * s, cwd);
        assert_eq!(obs.pick_all(d.start_ms + 5 * s, &[d], &[(&tb, &m2)])[&4], CodexPick::Fresh, "B was last seen long before D started");
    }

    /// 끄고 곧바로 다시 켠 Codex — 앞의 것이 꺼진 것을 확인한 뒤에 쓰인 기록은 새 것의 대화다(30초를 기다리지 않는다).
    #[test]
    fn codex_sessions_pick_finds_the_new_tui_right_after_the_old_one_quit() {
        let cwd = r"F:\work";
        let t0 = 1_800_000_000_000;
        let (old, new) = (tui(1, t0, cwd), tui(2, t0 + 60_000, cwd));
        let (m1, m2) = (meta(U1, cwd, true), meta(U2, cwd, true));
        let ta = rollout(U1, t0 + 50_000);
        let mut obs = CodexObs::new();
        obs.pick_all(t0 + 58_000, &[old], &[(&ta, &m1)]);
        // 첫 줄은 앞의 것이 살아 있었을 수도 있는 때에 쓰였다.
        let tb = rollout(U2, t0 + 61_000);
        assert_ne!(id_of(&obs.pick_all(t0 + 62_000, &[new], &[(&ta, &m1), (&tb, &m2)])[&2]), U1);
        let tb = rollout(U2, t0 + 65_000);
        assert_eq!(id_of(&obs.pick_all(t0 + 66_000, &[new], &[(&ta, &m1), (&tb, &m2)])[&2]), U2);
    }

    #[test]
    fn codex_sessions_last_write_comes_from_the_last_line_when_mtime_is_stuck() {
        let dir = tempfile::tempdir().unwrap();
        let day = dir.path().join("sessions").join("2026").join("12").join("29");
        std::fs::create_dir_all(&day).unwrap();
        let path = day.join(format!("rollout-2026-12-29T11-52-58-{U1}.jsonl"));
        let line = |at: &str| format!("{{\"timestamp\":\"{at}\",\"type\":\"event_msg\",\"payload\":{{}}}}\n");
        let stuck = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000);
        let write = |text: String| {
            std::fs::write(&path, text).unwrap();
            std::fs::File::options().write(true).open(&path).unwrap().set_modified(stuck).unwrap();
            list_rollouts(dir.path())[0].mtime_ms
        };
        let (first, later) = ("2026-12-29T02:53:01.056Z", "2026-12-29T02:53:11.177Z");
        assert_eq!(Some(write(line(first))), parse_rfc3339_ms(first));
        assert_eq!(Some(write(line(first) + &line(later))), parse_rfc3339_ms(later), "a grown file is read again");
        assert_eq!(write("garbage\n".into()), 1_000_000, "falls back to the file time");
    }

    #[test]
    fn codex_sessions_observation_memory_is_pruned() {
        let cwd = r"F:\work";
        let t0 = 1_800_000_000_000;
        let (m1, ta) = (meta(U1, cwd, true), rollout(U1, t0 + 1_000));
        let mut obs = CodexObs::new();
        obs.pick_all(t0 + 2_000, &[tui(1, t0, cwd), tui(2, t0 + 500, r"F:\other")], &[(&ta, &m1)]);
        obs.pick_all(t0 + 2_000, &[tui(1, t0, cwd)], &[(&ta, &m1)]);
        assert_eq!(obs.memo.len(), 1);
        // 하루 안에 꺼진 것은 남는다(경합 구간을 기억해야 한다).
        obs.pick_all(t0 + OBS_KEEP_MS, &[], &[]);
        assert_eq!(obs.by_cwd.values().map(Vec::len).sum::<usize>(), 2);
        // 하루가 지나면 관찰도 기억한 스레드도 버린다.
        obs.pick_all(t0 + 2_001 + OBS_KEEP_MS, &[], &[]);
        assert!(obs.by_cwd.is_empty() && obs.memo.is_empty());
        // 단, 지금 살아 있는 TUI 와 수명이 겹쳤던 것은 그 TUI 가 사는 동안 남긴다.
        let mut obs = CodexObs::new();
        obs.pick_all(t0, &[tui(1, t0 - 10_000, cwd), tui(2, t0 - 5_000, cwd)], &[]);
        obs.pick_all(t0 + 2 * OBS_KEEP_MS, &[tui(1, t0 - 10_000, cwd)], &[]);
        assert_eq!(obs.by_cwd[&cwd_key(cwd)].len(), 2, "pid 2 overlapped the still-running pid 1");
        assert_eq!(obs.pick_all(t0 + 2 * OBS_KEEP_MS, &[tui(1, t0 - 10_000, cwd)], &[])[&1], CodexPick::Unknown);
    }

    #[test]
    fn codex_sessions_model_tail_takes_nearest_settings_line() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("r.jsonl");
        let tsa = |model: &str, effort: &str| format!(r#"{{"type":"event_msg","payload":{{"type":"thread_settings_applied","thread_settings":{{"model":"{model}",{effort}"collaboration_mode":{{"settings":{{"model":"{model}","reasoning_effort":null}}}}}}}}}}"#);
        let tc = |model: &str, effort: &str| format!(r#"{{"type":"turn_context","payload":{{"model":"{model}","effort":"{effort}","collaboration_mode":{{"settings":{{"reasoning_effort":"{effort}"}}}}}}}}"#);
        let write = |lines: &[String]| std::fs::write(&p, lines.join("\n") + "\n").unwrap();
        let setting = |m: &str, e: Option<&str>| Some(ModelSetting { model: Some(m.into()), effort: e.map(str::to_string) });

        // /model 이 턴 없이 바뀌면 TSA 가 turn_context 보다 뒤에 있다.
        write(&[meta_line(U1, "F:\\w", "codex-tui", r#""vscode""#), tc("gpt-6-sol", "high"), tsa("gpt-6.2-astra", r#""reasoning_effort":"max","#)]);
        assert_eq!(read_model_tail(&p), setting("gpt-6.2-astra", Some("max")));
        // 다음 턴의 turn_context 가 더 뒤면 그쪽.
        write(&[tsa("gpt-6.2-astra", r#""reasoning_effort":"max","#), tc("gpt-6-sol", "low"), r#"{"type":"event_msg","payload":{"type":"task_complete","last_agent_message":"thread_settings_applied"}}"#.into()]);
        assert_eq!(read_model_tail(&p), setting("gpt-6-sol", Some("low")));
        // 첫 TSA 에는 effort 키가 없다 — effort 는 None(뒤에서 config 로 채운다).
        write(&[tsa("gpt-6-luna", "")]);
        assert_eq!(read_model_tail(&p), setting("gpt-6-luna", None));
        // 설정 줄 뒤의 거대한 줄(compact)은 건너뛰고 그 너머를 찾는다.
        write(&[tc("gpt-6-sol", "xhigh"), format!(r#"{{"type":"compacted","payload":{{"x":"{}"}}}}"#, "q".repeat(9 * 1024 * 1024))]);
        assert_eq!(read_model_tail(&p), setting("gpt-6-sol", Some("xhigh")));
        // 꼬리 창 밖이면 못 찾는다(건너뛴 거대한 줄도 창에 센다 — 파일 전체를 읽지 않는다).
        write(&[tc("gpt-6-sol", "xhigh"), "z".repeat(2 * 1024 * 1024)]);
        assert_eq!(model_tail_within(&p, 1024 * 1024), None);
        assert_eq!(model_tail_within(&p, 3 * 1024 * 1024), setting("gpt-6-sol", Some("xhigh")));
        write(&[meta_line(U1, "F:\\w", "codex-tui", r#""vscode""#)]);
        assert_eq!(read_model_tail(&p), None);
    }

    #[test]
    fn codex_sessions_config_defaults_and_resolution() {
        let cfg = parse_config_defaults("# top\nmodel = \"gpt-6.2-astra\" # comment\nmodel_reasoning_effort='high'\nmodel_provider = \"openai\"\n[tui]\nmodel = \"ignored\"\n");
        assert_eq!(cfg, ModelSetting { model: Some("gpt-6.2-astra".into()), effort: Some("high".into()) });
        assert_eq!(parse_config_defaults("[profiles.x]\nmodel = \"x\"\n"), ModelSetting::default());
        assert_eq!(parse_config_defaults("model = \"unterminated\n"), ModelSetting::default());

        let models = parse_models_cache(br#"{"fetched_at":"x","models":[{"slug":"gpt-6.2-astra","display_name":"GPT-6.2-Astra","default_reasoning_level":"low","priority":1},{"slug":"gpt-6-luna","display_name":"","default_reasoning_level":"medium"}]}"#);
        let none = ModelSetting::default();
        // 새 세션(rollout 없음)을 `-m gpt-6-luna -c model_reasoning_effort=low` 로 띄웠으면 칩은 그 값이다 — config 기본값이 아니다.
        let argv_start = ModelSetting { model: Some("gpt-6-luna".into()), effort: Some("low".into()) };
        let m = resolve_model(None, &argv_start, &cfg, &models).unwrap();
        assert_eq!((m.model_id.as_str(), m.effort.as_deref()), ("gpt-6-luna", Some("low")));
        // 기록이 생기면 기록이 명령줄을 이긴다(TUI 안에서 /model 로 바꿨을 수 있다).
        let m = resolve_model(Some(ModelSetting { model: Some("gpt-6.2-astra".into()), effort: None }), &argv_start, &cfg, &models).unwrap();
        assert_eq!((m.model_id.as_str(), m.effort.as_deref()), ("gpt-6.2-astra", Some("low")), "effort still falls back to argv");
        // rollout 값이 config 보다 앞선다.
        let m = resolve_model(Some(ModelSetting { model: Some("gpt-6.2-astra".into()), effort: Some("max".into()) }), &none, &cfg, &models).unwrap();
        assert_eq!((m.model.as_str(), m.model_id.as_str(), m.effort.as_deref()), ("GPT-6.2-Astra", "gpt-6.2-astra", Some("max")));
        // effort 가 비면 config, config 도 없으면 그 모델의 기본 effort. 표시 이름이 비었으면 slug.
        let m = resolve_model(Some(ModelSetting { model: Some("gpt-6-luna".into()), effort: None }), &none, &cfg, &models).unwrap();
        assert_eq!((m.model.as_str(), m.effort.as_deref()), ("gpt-6-luna", Some("high")));
        let m = resolve_model(Some(ModelSetting { model: Some("gpt-6-luna".into()), effort: None }), &none, &ModelSetting::default(), &models).unwrap();
        assert_eq!(m.effort.as_deref(), Some("medium"));
        // 새 세션(rollout 없음) → config 기본값.
        let m = resolve_model(None, &none, &cfg, &models).unwrap();
        assert_eq!((m.model.as_str(), m.effort.as_deref()), ("GPT-6.2-Astra", Some("high")));
        assert_eq!(resolve_model(None, &none, &ModelSetting::default(), &models), None, "no model anywhere");
        assert!(parse_models_cache(b"not json").is_empty());
        let m = resolve_model(None, &none, &cfg, &HashMap::new()).unwrap();
        assert_eq!(m.model, "gpt-6.2-astra", "unknown slug shows as-is");
    }

    #[test]
    fn codex_sessions_last_agent_message() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("r.jsonl");
        let item = r#"{"type":"event_msg","payload":{"type":"item_completed","item":{"type":"AgentMessage","content":[{"type":"text","text":"part one"},{"type":"text","text":"part two"}]}}}"#;
        let done = |m: &str| format!(r#"{{"type":"event_msg","payload":{{"type":"task_complete","last_agent_message":{m}}}}}"#);
        let user = r#"{"type":"event_msg","payload":{"type":"item_completed","item":{"type":"UserMessage","content":[{"type":"text","text":"question"}]}}}"#;
        std::fs::write(&p, [item, &done(r#""final answer""#), user].join("\n")).unwrap();
        assert_eq!(last_agent_message_in(&p).as_deref(), Some("final answer"));
        std::fs::write(&p, [item, &done("null"), user].join("\n")).unwrap();
        assert_eq!(last_agent_message_in(&p).as_deref(), Some("part one\npart two"), "null last_agent_message falls back to the AgentMessage item");
        std::fs::write(&p, user).unwrap();
        assert_eq!(last_agent_message_in(&p), None);
    }

    const U4: &str = "01a20aaa-0000-7000-8000-000000000004";
    const U5: &str = "01a20bbb-0000-7000-8000-000000000005";

    fn item(kind: &str, text: &str, ts: &str) -> String {
        let t = serde_json::to_string(text).unwrap();
        let content = if kind == "UserMessage" {
            format!(r#"[{{"type":"text","text":{t},"text_elements":[]}},{{"type":"local_image","path":"x.png"}}]"#)
        } else {
            format!(r#"[{{"type":"Text","text":{t}}}]"#)
        };
        format!(r#"{{"timestamp":"{ts}","ordinal":1,"type":"event_msg","payload":{{"type":"item_completed","thread_id":"t","turn_id":"u","item":{{"type":"{kind}","id":"i","content":{content}}}}}}}"#)
    }

    fn tui_meta(id: &str, cwd: &str) -> String {
        meta_line(id, cwd, "codex-tui", r#""vscode""#)
            .replace(r#""thread_source":"user""#, r#""thread_source":"user","cli_version":"0.171.0","git":{"branch":"main"}"#)
    }

    fn write_rollout(home: &Path, id: &str, lines: &[String]) -> PathBuf {
        let day = home.join("sessions").join("2026").join("11").join("25");
        std::fs::create_dir_all(&day).unwrap();
        let p = day.join(format!("rollout-2026-11-25T17-14-57-{id}.jsonl"));
        std::fs::write(&p, lines.join("\n") + "\n").unwrap();
        p
    }

    fn set_mtime(path: &Path, t: SystemTime) {
        std::fs::File::options().write(true).open(path).unwrap().set_modified(t).unwrap();
    }

    fn tc(model: &str) -> String {
        format!(r#"{{"type":"turn_context","payload":{{"model":"{model}","effort":"high"}}}}"#)
    }

    #[test]
    fn codex_sessions_line_reader_skips_overlong_lines() {
        let body = format!("a\n{}\nb\nc", "x".repeat(100));
        let mut got = Vec::new();
        for_each_line_capped(body.as_bytes(), 10, |l| {
            got.push(l.map(|l| String::from_utf8(l.to_vec()).unwrap()));
            true
        })
        .unwrap();
        assert_eq!(got, [Some("a".into()), None, Some("b".into()), Some("c".into())], "unterminated last line is still passed");
        let mut n = 0;
        for_each_line_capped("a\nb\nc\n".as_bytes(), 10, |_| {
            n += 1;
            n < 2
        })
        .unwrap();
        assert_eq!(n, 2, "false stops the scan");
    }

    #[test]
    fn codex_sessions_history_list_excludes_exec_subagent_and_empty_threads() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let ts = |m: u32| format!("2026-11-25T08:{m:02}:00.000Z");
        // 대화 사이의 거대한 줄(compacted)은 모으지 않고 건너뛴다.
        let big = format!(r#"{{"type":"compacted","payload":{{"x":"{}"}}}}"#, "q".repeat(HISTORY_MAX_LINE + 10));
        write_rollout(home, U1, &[
            tui_meta(U1, r"\\?\F:\work"),
            tc("gpt-6-sol"),
            item("UserMessage", "first   question\nline two", &ts(1)),
            item("AgentMessage", "working on it", &ts(2)),
            big.clone(),
            tc("gpt-6.2-astra"),
            item("UserMessage", "second question", &ts(3)),
            item("AgentMessage", "final answer", &ts(4)),
        ]);
        let exec = meta_line(U2, r"F:\work", "codex_exec", r#""exec""#);
        write_rollout(home, U2, &[exec, item("UserMessage", "draw a cat", &ts(1))]);
        let sub = meta_line(U3, r"F:\work", "codex-tui", r#"{"subagent":{"thread_spawn":{}}}"#);
        write_rollout(home, U3, &[sub, item("UserMessage", "child task", &ts(1))]);
        write_rollout(home, U4, &[tui_meta(U4, r"F:\work"), tc("gpt-6-sol")]);
        write_rollout(home, U5, &[tui_meta(U5, r"F:\other"), item("UserMessage", "named thread prompt", &ts(5))]);
        // 이름: U5 는 이름이 붙었고, U1 은 붙었다가 지워졌다(마지막 줄이 이긴다).
        std::fs::write(
            home.join("session_index.jsonl"),
            format!(
                "{}\n{}\n{}\nnot json\n",
                format_args!(r#"{{"id":"{U1}","thread_name":"old name","updated_at":"x"}}"#),
                format_args!(r#"{{"id":"{}","thread_name":"My thread","updated_at":"x"}}"#, U5.to_uppercase()),
                format_args!(r#"{{"id":"{U1}","thread_name":null,"updated_at":"y"}}"#),
            ),
        )
        .unwrap();

        let (mut sessions, scanned) = history_sessions_in(home, &mut BTreeMap::new());
        sessions.sort_by(|a, b| a.id.cmp(&b.id));
        assert_eq!(scanned, 5);
        assert_eq!(sessions.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), [U1, U5], "exec, sub-agent and prompt-less threads are excluded");
        let a = &sessions[0];
        assert_eq!(a.agent, SessionAgent::Codex);
        assert_eq!(a.title.as_deref(), Some("first question line two"), "no thread name -> first prompt");
        assert_eq!(a.cwd.as_deref(), Some(r"F:\work"), "verbatim prefix stripped");
        assert_eq!(a.first_prompt.as_deref(), Some("first question line two"));
        assert_eq!(a.last_prompt.as_deref(), Some("second question"));
        assert_eq!(a.last_agent_text.as_deref(), Some("final answer"));
        assert_eq!(a.model.as_deref(), Some("gpt-6.2-astra"), "last settings line");
        assert_eq!((a.message_count, a.human_prompt_count, a.subagent_count), (4, 2, 0));
        assert_eq!(a.version.as_deref(), Some("0.171.0"));
        assert_eq!(a.git_branch.as_deref(), Some("main"));
        assert_eq!(a.started_at_ms, parse_rfc3339_ms("2026-11-25T08:14:57.225Z"));
        assert_eq!(a.project_dir, "");
        assert_eq!(sessions[1].title.as_deref(), Some("My thread"), "thread name wins over the first prompt");
        let j = serde_json::to_value(a).unwrap();
        assert_eq!(j["agent"], "codex");
    }

    #[test]
    fn codex_sessions_history_cache_hits_until_mtime_or_size_changes() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let body = |q: &str| [tui_meta(U1, r"F:\work"), item("UserMessage", q, "2026-11-25T08:01:00.000Z")];
        let p = write_rollout(home, U1, &body("AAAA"));
        let t0 = SystemTime::now() - std::time::Duration::from_secs(3600);
        set_mtime(&p, t0);
        let mut cache = BTreeMap::new();
        let title = |cache: &mut BTreeMap<PathBuf, CachedHistory>| history_sessions_in(home, cache).0[0].title.clone();
        assert_eq!(title(&mut cache).as_deref(), Some("AAAA"));
        write_rollout(home, U1, &body("BBBB"));
        set_mtime(&p, t0);
        assert_eq!(title(&mut cache).as_deref(), Some("AAAA"), "same size and mtime -> cached");
        set_mtime(&p, t0 + std::time::Duration::from_secs(10));
        assert_eq!(title(&mut cache).as_deref(), Some("BBBB"), "mtime changed -> reread");
        write_rollout(home, U1, &body("CCCCC"));
        set_mtime(&p, t0 + std::time::Duration::from_secs(10));
        assert_eq!(title(&mut cache).as_deref(), Some("CCCCC"), "size changed -> reread");
        std::fs::remove_file(&p).unwrap();
        assert!(history_sessions_in(home, &mut cache).0.is_empty());
        assert!(cache.is_empty(), "deleted rollouts leave the cache");
    }

    #[test]
    fn codex_sessions_history_detail_returns_recent_turns_and_rejects_bad_ids() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let work = home.join("work");
        let mut lines = vec![tui_meta(U1, work.to_str().unwrap()), item("UserMessage", &"f".repeat(5000), "2026-11-25T08:00:00.000Z")];
        for i in 0..6 {
            lines.push(item("UserMessage", &format!("q {i}"), &format!("2026-11-25T09:0{i}:00.000Z")));
            lines.push(format!(r#"{{"type":"compacted","payload":{{"x":"{}"}}}}"#, "z".repeat(1000)));
            lines.push(item("AgentMessage", &format!("a {i}"), &format!("2026-11-25T09:0{i}:30.000Z")));
        }
        write_rollout(home, U1, &lines);
        let d = history_detail_in(home, &U1.to_uppercase()).unwrap();
        assert_eq!(d.first_prompt.chars().count(), DETAIL_FIRST_PROMPT_CHARS);
        let got: Vec<_> = d.recent.iter().map(|m| (m.role, m.text.clone())).collect();
        use AgentSessionRole::{Assistant as As, User as Us};
        let want: Vec<_> = [(Us, "q 2"), (As, "a 2"), (Us, "q 3"), (As, "a 3"), (Us, "q 4"), (As, "a 4"), (Us, "q 5"), (As, "a 5")]
            .iter()
            .map(|(r, t)| (*r, t.to_string()))
            .collect();
        assert_eq!(got, want, "oldest -> newest, last 8");
        assert_eq!(d.recent[7].timestamp_ms, parse_rfc3339_ms("2026-11-25T09:05:30.000Z"));
        assert_eq!(d.git_branch.as_deref(), Some("main"));
        assert!(!d.cwd_exists);
        std::fs::create_dir_all(&work).unwrap();
        assert!(history_detail_in(home, U1).unwrap().cwd_exists);

        // 끝 8개가 전부 에이전트 말이면 마지막 사람 프롬프트를 맨 앞에 끼운다.
        let mut agentic = vec![tui_meta(U5, r"F:\w"), item("UserMessage", "keep going", "2026-11-25T08:00:00.000Z")];
        agentic.extend((0..10).map(|i| item("AgentMessage", &format!("step {i}"), "2026-11-25T08:01:00.000Z")));
        write_rollout(home, U5, &agentic);
        let d = history_detail_in(home, U5).unwrap();
        assert_eq!(d.recent.len(), DETAIL_RECENT_COUNT);
        assert_eq!((d.recent[0].role, d.recent[0].text.as_str()), (Us, "keep going"));
        assert_eq!(d.recent[7].text, "step 9");

        // id 는 uuid 여야 하고, 경로가 아니라 sessions 폴더를 훑어 찾는다. exec 스레드는 기록에 없다.
        write_rollout(home, U2, &[meta_line(U2, r"F:\w", "codex_exec", r#""exec""#), item("UserMessage", "x", "2026-11-25T08:00:00.000Z")]);
        for bad in ["", "..", "../sessions", &format!("../{U1}"), "2026/11/25/x", &format!("{U1}.jsonl")] {
            let e = history_detail_in(home, bad).unwrap_err();
            assert!(matches!(e.code, ErrorCode::Io), "{bad:?}");
            assert!(history_rollout(home, bad).is_err());
        }
        for missing in [U2, U3] {
            assert!(matches!(history_detail_in(home, missing).unwrap_err().code, ErrorCode::NotFound), "{missing}");
        }
        assert_eq!(history_rollout(home, U1).unwrap().id, U1);
    }

    /// `.jsonl` 을 Codex 가 하듯 `.jsonl.zst` 로 바꾼다.
    fn compress(path: &Path) -> PathBuf {
        let zst = path.with_extension("jsonl.zst");
        std::fs::write(&zst, zstd::encode_all(std::fs::File::open(path).unwrap(), 3).unwrap()).unwrap();
        std::fs::remove_file(path).unwrap();
        zst
    }

    #[test]
    fn codex_sessions_compressed_rollouts_show_in_history_but_never_match_a_live_tui() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let mut lines = vec![tui_meta(U1, r"F:\work"), item("UserMessage", "first", "2026-11-25T08:00:00.000Z")];
        for i in 0..10 {
            lines.push(format!(r#"{{"type":"compacted","payload":{{"x":"{}"}}}}"#, "z".repeat(1000)));
            lines.push(item("AgentMessage", &format!("step {i}"), &format!("2026-11-25T09:0{i}:00.000Z")));
        }
        let plain = write_rollout(home, U1, &lines);
        let list = || history_sessions_in(home, &mut BTreeMap::new()).0;
        let (before, detail) = (list(), history_detail_in(home, U1).unwrap());
        let zst = compress(&plain);
        set_mtime(&zst, UNIX_EPOCH + std::time::Duration::from_secs(1)); // 만든 때에 멈춘 시각을 물려받은 파일

        let after = list();
        assert_eq!(after.len(), 1);
        assert_eq!(after[0].updated_at_ms, parse_rfc3339_ms("2026-11-25T09:09:00.000Z").unwrap(), "마지막 말의 시각");
        let same = |s: &AgentSession| AgentSession { updated_at_ms: 0, size_bytes: 0, ..s.clone() };
        assert_eq!(same(&after[0]), same(&before[0]));
        let d = history_detail_in(home, U1).unwrap();
        assert_eq!((d.first_prompt, d.recent, d.cwd), (detail.first_prompt, detail.recent, detail.cwd), "압축 전과 같은 상세");
        assert_eq!(history_rollout(home, U1).unwrap().path, zst);
        let hist = home.join("history.jsonl");
        std::fs::write(&hist, format!("{{\"session_id\":\"{U1}\",\"ts\":5,\"text\":\"first\"}}\n")).unwrap();
        // `project_prompts` 는 전역 캐시를 한 칸만 쓴다 — 나란히 도는 캐시 시험을 밀어내지 않게 바로 만든다.
        assert_eq!(build_prompt_index(home, &hist), [(cwd_key(r"F:\work"), 5, "first".to_string())], "작업 리포트에서도 빠지지 않는다");

        assert!(list_rollouts(home).is_empty() && newest_rollout_for_cwd(home, r"F:\work").is_none(), "뜬 터미널의 후보는 아니다");
        // 푸는 중이라 둘 다 있으면 안 압축된 쪽 하나만.
        write_rollout(home, U1, &lines);
        assert_eq!(list_all_rollouts(home).iter().map(|r| r.path.clone()).collect::<Vec<_>>(), [plain]);
    }

    /// 실제 `~/.codex` 로 기록 목록·상세를 잰다(읽기만 한다). 대화 내용은 비공개라 개수·시간만 찍는다.
    /// `cargo test --lib codex_sessions_real_history_timing -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn codex_sessions_real_history_timing() {
        let home = codex_home().unwrap();
        let mut cache = BTreeMap::new();
        let t = std::time::Instant::now();
        let (cold, scanned) = history_sessions_in(&home, &mut cache);
        let cold_ms = t.elapsed().as_millis();
        let t = std::time::Instant::now();
        let (warm, _) = history_sessions_in(&home, &mut cache);
        println!("rollouts={scanned} sessions={} cold={cold_ms}ms warm={}ms", cold.len(), t.elapsed().as_millis());
        assert_eq!(cold, warm);
        for s in &cold {
            println!(
                "{} size={} msgs={} prompts={} model={:?} titled={} reply={} cwd_set={}",
                s.id, s.size_bytes, s.message_count, s.human_prompt_count, s.model, s.title.is_some(), s.last_agent_text.is_some(), s.cwd.is_some()
            );
            let t = std::time::Instant::now();
            let d = history_detail_in(&home, &s.id).unwrap();
            println!("   detail {}ms recent={} first_prompt_chars={}", t.elapsed().as_millis(), d.recent.len(), d.first_prompt.chars().count());
        }
    }

    #[test]
    fn codex_sessions_project_prompts_join_history_to_rollout_cwd() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        write_rollout(home, U1, &[tui_meta(U1, r"\\?\F:\work")]);
        write_rollout(home, U2, &[meta_line(U2, r"F:\work", "codex_exec", r#""exec""#)]);
        write_rollout(home, U5, &[tui_meta(U5, r"F:\other")]);
        let line = |id: &str, ts: i64, text: &str| format!(r#"{{"session_id":"{id}","ts":{ts},"text":{}}}"#, serde_json::to_string(text).unwrap());
        std::fs::write(
            home.join("history.jsonl"),
            [
                line(U1, 1_790_000_000, "fix the build"),
                line(U2, 1_790_000_001, "draw a cat"),
                line(U5, 1_790_000_002, "other project"),
                line(U3, 1_790_000_003, "no rollout"),
                line(&U1.to_uppercase(), 1_790_000_004, "second"),
                line(U1, 1_790_000_005, "   "),
                "broken".into(),
            ]
            .join("\n"),
        )
        .unwrap();
        let got = project_prompts(home, r"F:\work");
        assert_eq!(got, [(1_790_000_000, "fix the build".to_string()), (1_790_000_004, "second".to_string())]);
        assert!(project_prompts(home, r"F:\nowhere").is_empty());
        assert!(project_prompts(&home.join("missing"), r"F:\work").is_empty());

        // 파싱은 (경로, mtime, 크기)마다 한 번 — 같은 크기·mtime 으로 내용만 바꾸면 지난 결과, 줄이 늘면 다시 읽는다.
        let hist = home.join("history.jsonl");
        let t0 = SystemTime::now() - std::time::Duration::from_secs(3600);
        std::fs::write(&hist, line(U1, 1_790_000_010, "AAAA")).unwrap();
        set_mtime(&hist, t0);
        assert_eq!(project_prompts(home, r"F:\work"), [(1_790_000_010, "AAAA".to_string())]);
        std::fs::write(&hist, line(U1, 1_790_000_010, "BBBB")).unwrap();
        set_mtime(&hist, t0);
        assert_eq!(project_prompts(home, r"F:\work"), [(1_790_000_010, "AAAA".to_string())], "cached");
        std::fs::write(&hist, [line(U1, 1_790_000_010, "BBBB"), line(U1, 1_790_000_011, "CC")].join("\n")).unwrap();
        assert_eq!(project_prompts(home, r"F:\work").len(), 2, "grown file is re-parsed");
    }

    #[cfg(windows)] // 위와 같은 이유 — Windows 경로 벡터
    #[test]
    fn codex_sessions_newest_rollout_for_cwd_takes_tui_threads_only() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let t0 = SystemTime::now() - std::time::Duration::from_secs(3600);
        let a = write_rollout(home, U1, &[tui_meta(U1, r"\\?\F:\work")]);
        let b = write_rollout(home, U2, &[meta_line(U2, r"F:\work", "codex_vscode", r#""vscode""#)]);
        let c = write_rollout(home, U3, &[tui_meta(U3, r"F:\other")]);
        for (p, secs) in [(&a, 0), (&b, 10), (&c, 20)] {
            set_mtime(p, t0 + std::time::Duration::from_secs(secs));
        }
        assert_eq!(newest_rollout_for_cwd(home, r"f:\WORK").map(|r| r.id), Some(U1.to_string()), "newer IDE thread and other cwd are skipped");
        assert_eq!(newest_rollout_for_cwd(home, r"F:\none"), None);
    }

    #[test]
    fn codex_sessions_model_tail_cache_keys_on_size_and_mtime() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("r.jsonl");
        let t0 = SystemTime::now() - std::time::Duration::from_secs(3600);
        let model = |p: &Path| read_model_tail_cached(p).and_then(|m| m.model);
        std::fs::write(&p, tc("gpt-aaaa") + "\n").unwrap();
        set_mtime(&p, t0);
        assert_eq!(model(&p).as_deref(), Some("gpt-aaaa"));
        std::fs::write(&p, tc("gpt-bbbb") + "\n").unwrap();
        set_mtime(&p, t0);
        assert_eq!(model(&p).as_deref(), Some("gpt-aaaa"), "same size and mtime -> cached");
        set_mtime(&p, t0 + std::time::Duration::from_secs(5));
        assert_eq!(model(&p).as_deref(), Some("gpt-bbbb"), "mtime changed -> reread");
    }
}
