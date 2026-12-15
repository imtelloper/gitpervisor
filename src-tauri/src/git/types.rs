use serde::{Deserialize, Serialize};

use crate::error::ErrorCode;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Project {
    pub id: String,
    pub name: String,
    pub path: String,
    pub order: u32,
    pub added_at: String,
    /// 수동 지정 로고의 레포 상대경로(forward-slash). None = 자동 감지(commands/logo.rs).
    /// `#[serde(default)]` — 이 필드가 없는 옛 projects.json이 그대로 읽혀야 한다(격리 금지).
    #[serde(default)]
    pub logo: Option<String>,
    /// 사이드바 태그(태그별 묶어 보기). 옛 projects.json 엔 없다 — `logo`와 같은 이유로 `default`.
    #[serde(default)]
    pub tags: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ChangeKind {
    Modified,
    Added,
    Deleted,
    Renamed,
    Typechange,
    Conflicted,
    Untracked,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileChange {
    pub path: String,
    pub orig_path: Option<String>,
    pub kind: ChangeKind,
    pub staged: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum RepoOpState {
    Normal,
    Merging,
    Rebasing,
    CherryPicking,
    Bisecting,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RepoStatus {
    pub project_id: String,
    pub branch: Option<String>,
    pub detached_sha: Option<String>,
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    pub op_state: RepoOpState,
    pub staged: Vec<FileChange>,
    pub unstaged: Vec<FileChange>,
    pub untracked: Vec<FileChange>,
    pub conflicted: Vec<FileChange>,
    /// 경로 소실·git 실패 등 — 값이 있으면 사이드바에서 회색(오류) 상태로 표시한다.
    pub error: Option<String>,
    /// `error` 의 분류. 프론트는 문구가 아니라 이 값으로 분기한다 — 번역문을 비교하면
    /// 문구를 고치는 순간 타임아웃 판별(keepLastGoodStatuses)이 조용히 꺼진다.
    pub error_code: Option<ErrorCode>,
    /// 이 status가 임베디드(중첩) 저장소면 그 부모 프로젝트 id. 최상위 프로젝트는 None.
    /// 프론트는 배치에서 parent_id == 선택 프로젝트 인 항목을 Changes 패널에 별도 섹션으로 렌더한다.
    pub parent_id: Option<String>,
    /// 임베디드 저장소의 부모 루트 기준 상대 경로(예: "APPLICATION/nexus-application"). 최상위는 None.
    pub rel_path: Option<String>,
    /// 이 프로젝트에 속한 (모든 깊이의) 임베디드 저장소들의 변경 총합 — 사이드바 뱃지/점 표시용.
    pub nested_changes: u32,
    /// 배경/수동 fetch 마지막 성공 시각(ISO 8601) — get_statuses가 freshness 맵을 조인해 채운다.
    pub last_fetch_at: Option<String>,
    /// 마지막 배경 fetch 실패 사유 — 조용한 배지(CloudOff)용. None=정상.
    pub fetch_error: Option<String>,
}

impl RepoStatus {
    pub fn empty(project_id: &str) -> Self {
        Self {
            project_id: project_id.to_string(),
            branch: None,
            detached_sha: None,
            upstream: None,
            ahead: 0,
            behind: 0,
            op_state: RepoOpState::Normal,
            staged: Vec::new(),
            unstaged: Vec::new(),
            untracked: Vec::new(),
            conflicted: Vec::new(),
            error: None,
            error_code: None,
            parent_id: None,
            rel_path: None,
            nested_changes: 0,
            last_fetch_at: None,
            fetch_error: None,
        }
    }

    pub fn with_error(project_id: &str, code: ErrorCode, message: impl Into<String>) -> Self {
        let mut status = Self::empty(project_id);
        status.error = Some(message.into());
        status.error_code = Some(code);
        status
    }
}

/// diff 내용은 패치가 아니라 양쪽 전체 텍스트 — Monaco DiffEditor가 비교를 수행한다.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileDiff {
    pub path: String,
    pub old_content: Option<String>,
    pub new_content: Option<String>,
    pub is_binary: bool,
    pub too_large: bool,
    /// 이 내용을 **무엇으로 읽었는지**(encoding_rs 정규 이름: "UTF-8" / "EUC-KR" / "UTF-16LE" …).
    /// 저장할 때 그대로 되돌려 보내야 원본 인코딩이 유지된다(설계 B-K1·B-K3). 이 필드가
    /// 왕복하지 않으면 CP949 파일이 저장 한 번에 UTF-8 로 통째 변환된다(동의 없는 파일 변경).
    pub encoding: String,
    /// 원본에 BOM 이 있었다(텍스트에는 포함돼 있지 않다) — 저장 시 다시 붙인다.
    pub bom: bool,
    /// 어떤 인코딩으로도 깨끗이 읽지 못했다(치환 문자 발생). 프론트는 **읽기 전용**으로 연다 —
    /// 이 상태로 저장하면 읽으면서 잃은 바이트가 그대로 디스크에 박힌다.
    pub lossy: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "mode", rename_all = "lowercase")]
pub enum DiffTarget {
    Worktree { path: String },
    // IPC 계약(설계 §7)의 일부 — 핸들러는 M3에서 구현되며 그때까지 필드를 읽지 않는다
    #[allow(dead_code)]
    Index { path: String },
    #[allow(dead_code)]
    Commit { sha: String, path: String },
    /// 트리에서 클릭한 단일 파일 보기 — 워크트리 내용만(diff 아님)
    #[allow(dead_code)]
    File { path: String },
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GitCheck {
    pub found: bool,
    pub version: Option<String>,
    pub path: Option<String>,
    pub reason: Option<String>,
    /// git 이 없을 때 Linux 배포판에 맞는 설치 명령(`sudo apt install git` 등). 다른 OS · 모르는 배포판은 None.
    pub install_hint: Option<String>,
}

// ---- M3: 히스토리 (로그 / 브랜치 / 커밋 상세) ----

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Commit {
    pub sha: String,
    pub parents: Vec<String>,
    pub subject: String,
    pub body: String,
    pub author_name: String,
    pub author_email: String,
    /// ISO 8601 (git %aI)
    pub authored_at: String,
    /// 데코레이션: ["HEAD -> main", "origin/main", "tag: v1.0"]
    pub refs: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalBranch {
    pub name: String,
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteBranch {
    /// "origin/main" 형태
    pub name: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Branches {
    pub head: Option<String>,
    pub local: Vec<LocalBranch>,
    pub remote: Vec<RemoteBranch>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitFile {
    pub path: String,
    pub orig_path: Option<String>,
    pub kind: ChangeKind,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitDetail {
    pub commit: Commit,
    pub files: Vec<CommitFile>,
}

// ---- M4: 설정 ----

/// 즐겨찾기 폴더 한 칸 — `path` 는 절대경로, `name` 은 드롭다운 표시용(기본 = 폴더명).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FavoriteFolder {
    pub path: String,
    pub name: String,
}

/// URL 묶음 하나(타이틀바 기능 모음) — [열기]를 누르면 `urls` 를 크롬 새 창에 탭으로 한꺼번에 연다(commands/url_group.rs).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UrlGroup {
    pub id: String,
    pub name: String,
    pub urls: Vec<String>,
}

/// 즐겨찾는 파일 — 파일 트리 우클릭으로 등록, 기능 모음에서 눌러 실행한다(`run_executable` 과 같은 경로·가드).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FavoriteFile {
    pub project_id: String,
    pub rel_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    /// UI 언어: "system"(OS 표시 언어를 따름) | "ko" | "en". 해석은 `i18n.rs` 한 곳에서만 한다.
    pub ui_language: String,
    /// null/빈 문자열 = PATH 자동 탐색
    pub git_path: Option<String>,
    /// 원격 새로고침(배경 fetch) 주기 — 0 = 끔, 기본 5분. 구 auto_fetch_minutes를 대체하며
    /// 저장값에 이 키가 없으면 로드 시 1회 마이그레이션한다(state.rs, 태스크 04 §3.7).
    pub remote_refresh_minutes: u32,
    pub diff_font_size: u32,
    pub confirm_discard: bool,
    /// UI 테마 이름 ("darcula" | "monokai" | "monokai-soft" | "light" | "dracula" | "nord" | "solarized-light").
    /// 새 설치의 기본은 monokai-soft(사용자 요청 2026-12-15).
    /// 자유 문자열 통과 — 검증·렌더는 프론트(themes.ts, 미지 id는 darcula 폴백)가 담당.
    pub theme: String,
    /// 임베디드 터미널 셸 (null/빈값 = 자동: pwsh→powershell→cmd / $SHELL)
    pub terminal_shell: Option<String>,
    pub terminal_font_size: u32,
    /// 종류를 고르지 않고 여는 새 터미널(단축키·분할·우클릭 "새 터미널")이 띄울 에이전트:
    /// "" (셸만) | "claude" | "codex" | "opencode". 모르는 값은 프론트가 셸로 본다(lib/agent-launch.ts).
    pub terminal_start_agent: String,
    /// 앱을 다시 켜면 터미널마다 돌던 Claude Code·Codex 세션을 `claude --resume`·`codex resume` 으로 이어서 연다(태스크 78).
    /// 기본 켬. 이름은 Codex 이전 그대로 — 바꾸면 저장된 설정을 잃는다.
    pub resume_claude_on_restart: bool,
    /// OpenCode가 처음 고를 모델: "free"(OpenCode 무료 클라우드 모델) | "local"(설정 › AI의 로컬 모델 —
    /// `llm/relay.rs` 중계로 붙는다). 어느 쪽이든 OpenCode 안에서 `/models`로 바꿀 수 있다.
    pub opencode_model: String,
    /// AI 작업 완료 알림 모드: "off" | "project-inactive" | "terminal" | "always"
    pub notify_mode: String,
    // ---- AI 완료 외부 알림 (Slack 웹훅 / SMTP email) ----
    // 시크릿(웹훅 URL·SMTP 비번)은 여기 두지 않고 OS 키링에 저장한다(notify.rs).
    pub slack_enabled: bool,
    pub email_enabled: bool,
    pub smtp_host: Option<String>,
    pub smtp_port: u16,
    pub smtp_username: Option<String>,
    pub smtp_from: Option<String>,
    pub smtp_to: Option<String>,
    /// true = 암호화(465 implicit TLS / 587 STARTTLS), false = 평문
    pub smtp_tls: bool,
    // ---- 포매터/린터 외부 도구 (태스크 15/16) ----
    /// ruff/biome 명시 경로 (null/빈값 = 자동 발견: PATH). 지정 시 그것만 사용(폴백 금지).
    pub formatter_ruff_path: Option<String>,
    pub formatter_biome_path: Option<String>,
    /// 프로젝트 로컬 바이너리(node_modules/.bin·.venv) 실행 허용 — 기본 false(공급망 위험).
    /// 이 옵트인은 린트(파일 열람만으로 자동 실행)에도 적용된다 — 열람=실행으로 위험 확대.
    pub formatter_project_local: bool,
    /// 저장 시 자동 포맷 — 기본 false.
    pub format_on_save: bool,
    /// LSP 활성 프로젝트 id 목록 — 옵트인 기본 빈(전부 OFF). 태스크 17 §3.4.
    pub lsp_enabled_projects: Vec<String>,
    /// 워크스페이스 node_modules/typescript를 tsserver로 쓰기(옵트인 기본 false — 레포 공급 코드
    /// 실행 공급망 표면, §3.2). false면 관리 사본 typescript 사용.
    pub lsp_workspace_tsserver: bool,
    /// ffmpeg 명시 경로 (null/빈값 = 자동 발견: PATH → 관리 설치본). 지정 시 그것만(폴백 금지).
    pub video_ffmpeg_path: Option<String>,
    // ---- 로컬 LLM (태스크 59 §3.6) ----
    /// "managed"(앱이 llama-server를 관리) | "external"(이미 쓰는 Ollama/LM Studio 등)
    pub llm_provider: String,
    /// 카탈로그 id(llm/acquire.rs MODELS) 또는 "custom".
    pub llm_model: String,
    /// 주간 리포트 예약 생성(태스크 70 §10). 켜면 메인 창이 10분마다 "지난주 요약이 저장돼
    /// 있나"를 보고 없으면 만든다. **별도 상태를 두지 않는다** — 저장본 존재가 곧 중복 방지라
    /// 앱이 한 주 꺼져 있었어도 켜는 순간 한 번 만들고 끝난다. 기본 꺼짐.
    pub report_auto_weekly: bool,
    /// 작업 리포트 요약·채팅(60·67)에만 쓸 모델. null/빈값 = `llm_model` 을 쓴다.
    ///
    /// **왜 갈랐나**: 요약은 예약·배치로 돌려 기다려도 되고 정확도가 돈이 되지만(태스크 70 §8 —
    /// Gemma 4 12B 가 블라인드 14.11 vs 8B 9.22), 번역·대화는 즉답이라 같은 모델이면 답답하다.
    /// 다만 **서버는 한 번에 한 모델만** 물고 있으므로(`ensure_server`) 두 기능을 번갈아 쓰면
    /// 매번 죽였다 다시 띄운다(12B 로드 ~7~25초). 그래서 기본은 null(=하나만 쓰기)이다.
    pub llm_report_model: Option<String>,
    /// 작업 리포트 요약 생성의 system 프롬프트(사용자 편집). null/빈값 = 앱 기본
    /// (`lib/report.ts` `DEFAULT_REPORT_PROMPT`). 기본값을 복사해 저장하지 않는 이유: 앱이 기본
    /// 프롬프트를 고쳐도 손대지 않은 사용자는 따라와야 한다.
    pub report_prompt: Option<String>,
    /// llm_model == "custom"일 때 쓸 절대경로 .gguf.
    pub llm_custom_model_path: Option<String>,
    /// 외부 OpenAI 호환 base URL — 예: http://localhost:11434/v1
    pub llm_external_url: Option<String>,
    /// 외부 서버의 모델 이름 — 예: qwen3:4b
    pub llm_external_model: Option<String>,
    /// 외부 서버 API 키. 시크릿이지만 **로컬 서버용**이라 키링을 쓰지 않는다(§7).
    /// 원격 OpenAI 호환 서비스를 지원하게 되면 notify_set_secret 관례로 옮긴다.
    pub llm_external_key: Option<String>,
    /// GPU 오프로드 레이어 수(-ngl). 기본 99 = 가능한 만큼 전부.
    pub llm_gpu_layers: u32,
    /// 컨텍스트 길이(-c). 저장 시 2048..32768로 클램프한다.
    pub llm_context: u32,
    /// 요약·번역 기본 출력 언어 ("ko" | "en").
    pub llm_language: String,
    /// "auto" | "cpu" — Windows Vulkan 초기화 실패 시 폴백이 여기에 "cpu"를 기록한다.
    pub llm_backend: String,
    // ---- 영상 자동 자막 (태스크 72 §3.4) ----
    /// 음성 인식 모델 — stt/acquire.rs STT_MODELS id.
    pub stt_model: String,
    /// whisper `-l` 값: "auto" | "ko" | "en" … (저장 시 소문자로 정리).
    pub stt_language: String,
    /// 즐겨찾기 폴더 (태스크 66). **이 목록이 곧 `commands/favorites.rs` 의 허용 루트다** —
    /// 등록되지 않은 경로는 읽기·썸네일·열기가 전부 거부된다. 비어 있으면 폴더 창을 열 수 없다.
    /// 폴더 창 [압축하기]의 강도: "fast"(기본 — 반디집식 빠른 압축) | "normal" | "max". 모르는 값은 프런트가 fast 로 본다.
    pub archive_level: String,
    pub favorite_folders: Vec<FavoriteFolder>,
    pub url_groups: Vec<UrlGroup>,
    pub favorite_files: Vec<FavoriteFile>,
    /// 화면 캡쳐를 확정하면 클립보드에 더해 스크린샷 폴더에도 PNG 로 남긴다(commands/capture.rs). 기본 켬 —
    /// 사용자가 쓰던 캡쳐 툴(PicPick)이 "자동 저장 + 항상 클립보드" 였다(2026-11-10).
    pub capture_auto_save: bool,
    /// 스크린샷 저장 폴더(절대경로). null/빈값 = OS 스크린샷 폴더. 상대경로는 무시한다 — 앱 작업 폴더 기준으로
    /// 풀려 엉뚱한 곳에 쌓인다(commands/capture.rs `setting_dir`).
    pub capture_save_dir: Option<String>,
    // ---- 화면 녹화 (commands/record.rs, DOCS/screen-capture-design.md §5.4) ----
    /// 녹화 저장 폴더(절대경로). null/빈값 = Windows 캡처 도구와 같은 `동영상\Screen Recordings`.
    pub record_save_dir: Option<String>,
    /// 30 | 60 — 그 밖의 값은 60 으로 본다. CPU 인코딩(x264·gdigrab)은 이 값과 무관하게 30 이 상한이다.
    pub record_fps: u32,
    /// 결과물에 마우스 커서를 그린다.
    pub record_draw_mouse: bool,
    /// 같이 녹음할 DirectShow 오디오 장치 표시 이름(`record_audio_devices` 가 주는 이름 그대로). null = 무음.
    pub record_audio_device: Option<String>,
    /// 녹화 시작 전 카운트다운(초). 0 = 바로 시작, 최대 10.
    pub record_countdown_secs: u32,
    /// 자동 정지 길이(분, 1..=120) — 무한 증가 방어(설계 §4.8). 일시정지한 시간은 세지 않는다.
    pub record_max_minutes: u32,
    // ---- 로컬 MCP 서버 (DOCS/mcp-server-design.md §8) ----
    /// 기본 꺼짐 — 켜면 `127.0.0.1:<mcp_port>/mcp`에서 읽기 도구를 연다(`mcp.rs` — 쓰기는 `mcp_allow_writes`).
    pub mcp_enabled: bool,
    /// 클라이언트 등록 명령에 박히므로 고정 포트다. dev 앱과 둘 다 켜려면 서로 다르게.
    pub mcp_port: u16,
    /// Bearer 토큰 — 켤 때 프런트가 만든다. 비어 있으면 서버를 띄우지 않는다(§4).
    pub mcp_token: String,
    /// 기본 꺼짐 — 켜면 쓰기 도구(터미널 열기·입력 등)도 목록에 나온다. 요청마다 읽으므로 서버 재시작이 필요 없다
    /// (DOCS/agent-worktree-orchestration-design.md §4.1).
    pub mcp_allow_writes: bool,
    /// 기본 꺼짐 — 켜면 읽기 도구 `search_sessions`(지난 Claude Code·Codex 대화 검색)가 목록에 나온다. 쓰기 토글과 독립이고
    /// 요청마다 읽는다(DOCS/session-search-design.md §9).
    pub mcp_session_search: bool,
    /// 원격 받기에서 Cisco 가 배포한 OpenH264 바이너리를 Cisco 서버에서 받아 쓴다(remote_openh264_codec.rs) — 하드웨어 인코더가 없는
    /// PC 와 Linux 의 화면 보내기. 기본 켬. 끄면 받지 않고 받아 둔 파일도 지운다(Cisco 배포 조건: 사용자가 끌 수 있어야 한다).
    pub remote_cisco_openh264: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            ui_language: "system".to_string(),
            git_path: None,
            remote_refresh_minutes: 5,
            diff_font_size: 13,
            confirm_discard: true,
            theme: "monokai-soft".to_string(),
            terminal_shell: None,
            terminal_font_size: 13,
            terminal_start_agent: String::new(),
            resume_claude_on_restart: true,
            opencode_model: "free".to_string(),
            notify_mode: "project-inactive".to_string(),
            slack_enabled: false,
            email_enabled: false,
            smtp_host: None,
            smtp_port: 587,
            smtp_username: None,
            smtp_from: None,
            smtp_to: None,
            smtp_tls: true,
            formatter_ruff_path: None,
            formatter_biome_path: None,
            formatter_project_local: false,
            format_on_save: false,
            lsp_enabled_projects: Vec::new(),
            lsp_workspace_tsserver: false,
            video_ffmpeg_path: None,
            llm_provider: "managed".to_string(),
            llm_model: "qwen3-4b-q4".to_string(),
            report_auto_weekly: false,
            llm_report_model: None,
            report_prompt: None,
            llm_custom_model_path: None,
            llm_external_url: None,
            llm_external_model: None,
            llm_external_key: None,
            llm_gpu_layers: 99,
            llm_context: 8192,
            llm_language: "ko".to_string(),
            llm_backend: "auto".to_string(),
            stt_model: "turbo-q5".to_string(),
            stt_language: "auto".to_string(),
            archive_level: "fast".to_string(),
            favorite_folders: Vec::new(),
            url_groups: Vec::new(),
            favorite_files: Vec::new(),
            capture_auto_save: true,
            capture_save_dir: None,
            record_save_dir: None,
            record_fps: 60,
            record_draw_mouse: true,
            record_audio_device: None,
            record_countdown_secs: 3,
            record_max_minutes: 10,
            mcp_enabled: false,
            mcp_port: 47820,
            mcp_token: String::new(),
            mcp_allow_writes: false,
            mcp_session_search: false,
            remote_cisco_openh264: true,
        }
    }
}

// ---- 프로젝트 메모 (프로젝트당 여러 개) ----

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Memo {
    pub id: String,
    pub text: String,
    /// ISO 8601
    pub created_at: String,
    pub updated_at: String,
    /// 카테고리 **이름 그 자체**(None = 미분류). 카테고리 목록은 따로 저장하지 않고 한 스코프 메모들의
    /// 고유값에서 도출한다 — 그래서 빈 카테고리는 존재할 수 없다(DOCS/memo-todo-category-image-design.md §2.1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    /// 즐겨찾기. 꺼진 메모는 키를 쓰지 않아 기존 notes.json 과 똑같이 남는다.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub favorite: bool,
}

/// 할 일 한 줄(전역 목록 하나, todos.json). **날짜 필드가 없다** — "오늘 목록"은 프런트가
/// `done_at` 으로 계산한다(미완료 전부 + 오늘 완료한 것). 그래서 자정에 도는 이월 작업이 없다.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Todo {
    pub id: String,
    pub text: String,
    /// RFC3339 UTC
    pub created_at: String,
    /// 완료 시각(RFC3339 UTC). None = 미완료
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub done_at: Option<String>,
}

// ---- 파일 트리 탐색기 ----

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DirEntry {
    pub name: String,
    pub is_dir: bool,
    /// .gitignore에 의해 무시되는 항목 (.git 포함) — UI에서 흐리게 표시
    pub is_ignored: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// TS 는 `errorCode === "TIMEOUT"` 로 비교한다. 직렬화 이름이 어긋나면 양쪽 다 컴파일되고
    /// 타임아웃 판별만 조용히 꺼지므로 이름 계약을 여기서 못 박는다.
    #[test]
    fn repo_status_error_code_serializes_for_ts() {
        let v = serde_json::to_value(RepoStatus::with_error("p", ErrorCode::Timeout, "x")).unwrap();
        assert_eq!(v["errorCode"], "TIMEOUT");
        assert_eq!(v["error"], "x");
        let ok = serde_json::to_value(RepoStatus::empty("p")).unwrap();
        assert!(ok["errorCode"].is_null());
    }
}
