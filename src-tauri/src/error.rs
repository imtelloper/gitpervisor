use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ErrorCode {
    // 비-git 폴더 등록 허용 이후 현재 Rust에서는 발화하지 않지만, IPC 코드 안정성을 위해 유지.
    #[allow(dead_code)]
    NotARepo,
    GitNotFound,
    DuplicateProject,
    NotFound,
    Timeout,
    GitError,
    OpInProgress,
    AuthFailed,
    Io,
    /// 대상이 이미 존재함 (새 폴더·이미지 변환 저장 충돌). 프론트는 이 코드로 덮어쓰기 확인을 띄운다.
    AlreadyExists,
    /// 읽은 뒤 대상이 **다른 무언가로 바뀌었다** — 덮어쓰면 남의 변경을 날린다.
    /// AlreadyExists 와 갈라 두는 이유: 프론트의 복구 동작이 다르다. AlreadyExists 는 그대로
    /// 재시도하면 되지만, 이쪽은 재시도 시 스탬프 검사를 **꺼야** 하고(안 그러면 무한 반복)
    /// 사용자에게 물어야 할 문장도 "이미 있습니다"가 아니라 "외부에서 바뀌었습니다"다.
    Conflict,
    // API 클라이언트 HTTP 엔진 (DOCS/api-client-design.md §4.8)
    Network,
    DnsFailure,
    ConnectionRefused,
    TlsError,
    Cancelled,
    InvalidUrl,
    // 외부 도구(ruff/biome 등) 미설치 — 프론트는 설치 안내 토스트를 띄운다(태스크 15/16).
    ToolNotFound,
    /// 같은 자원에 이미 요청이 진행 중 — 로컬 LLM은 v1에서 한 번에 한 요청만 받는다(태스크 59 §3.3).
    /// 프론트는 이 코드로 "대기 중" 표시 후 재시도한다(60 배치 ↔ 61 번역 경합).
    Busy,
    /// 원본 인코딩으로 **표현할 수 없는 문자**가 있어 저장을 막았다(설계 B-K4). Io 와 갈라 두는
    /// 이유는 프론트의 다음 행동이 다르기 때문이다 — 실패 토스트가 아니라 "UTF-8 로 저장 /
    /// 취소" 확인창을 띄운다. 이 코드가 왔을 때 **파일은 손대지 않은 상태**임이 보장된다.
    Unmappable,
    /// 대본 편집본의 남길 구간이 명령줄에 다 들어가지 않는데 ffmpeg가 그래프 파일(`-/filter_complex`, 7.0+)을
    /// 못 읽는다(태스크 72 §3.6-3). 다음 행동이 "무음 줄이기 목표를 늘리거나 ffmpeg를 바꾸기"라 Io와 가른다.
    TooManyRanges,
    /// 빠른 재생용 사본 리먹서(commands/video_remux.rs)가 이 파일 구조를 다루지 않는다(트랙 2개·암호화·잘린 파일 …).
    /// 실패가 아니다 — 프런트는 토스트 없이 같은 잡 id로 ffmpeg 경로(video_export copy)를 부른다. 임시 파일은 이미 지웠다.
    Unsupported,
    /// 관리자(root) 권한이 필요하다(리소스 모니터 PC 관리 — DOCS/pc-care-design.md §2). 프런트는 이 코드면
    /// "관리자 권한으로 다시 시도"를 보이고 같은 커맨드를 `elevate: true`로 다시 부른다. 대상은 손대지 않은 상태다.
    PermissionDenied,
    /// 워크트리에 수정·미추적 파일이 있어 git 이 `worktree remove` 를 거절했다(commands/worktree.rs). 프런트는
    /// 실패 토스트 대신 "변경을 버리고 지우기" 확인을 띄우고 `force: true` 로 다시 부른다. 폴더는 그대로다.
    WorktreeDirty,
}

/// 모든 IPC 커맨드의 공통 오류 형태. 프론트엔드는 code로 분기하고 stderr를 상세로 노출한다.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IpcError {
    pub code: ErrorCode,
    pub message: String,
    pub stderr: Option<String>,
}

impl IpcError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            stderr: None,
        }
    }

    pub fn git(message: impl Into<String>, stderr: impl Into<String>) -> Self {
        Self {
            code: ErrorCode::GitError,
            message: message.into(),
            stderr: Some(stderr.into()),
        }
    }
}

impl std::fmt::Display for IpcError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for IpcError {}
