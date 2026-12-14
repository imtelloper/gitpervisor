//! 세션 뜻 검색(M2)의 임베딩 서버 — bge-m3 를 채팅 서버(`AppState.llm`)와 **별개의** llama-server 로 띄운다(DOCS/session-search-design.md §6).
//! 메모리 검사·런타임·GPU 실패 시 CPU 재시도는 채팅 서버의 `launch_llama_server` 를 같이 쓴다. 필요할 때 띄우고 60초 안 쓰면 내린다.
//!
//! 뜻 검색의 스위치는 설정이 아니라 이 모델 파일의 존재다 — 받으면 켜지고 지우면 꺼진다.

use std::path::PathBuf;
use std::sync::{Mutex, Once};
use std::time::Duration;

use serde_json::Value;
use tauri::ipc::Channel;
use tauri::{AppHandle, Manager};

use crate::error::IpcError;
use crate::i18n::text_tools;
use crate::llm::acquire::{self, ModelSpec};
use crate::llm::server::{self, LlmSession};
use crate::state::AppState;

/// 채팅 모델 목록(`acquire::MODELS`)에 넣지 않는다 — 채팅 모델 선택 화면에 나오면 안 된다.
/// 2026-12-14 tree API(`/api/models/ggml-org/bge-m3-Q8_0-GGUF/tree/main`)의 `lfs.oid`·`size` 가 스파이크 때 받아 잰 파일과 같다.
/// MIT · `gated:false` · GGUF 메타데이터 pooling_type 2(CLS) — 질의 접두어 없이 쓴다.
pub(crate) const SESSION_EMBED_MODEL: ModelSpec = ModelSpec {
    id: "bge-m3-q8",
    label: "BGE-M3 (Q8_0)",
    repo: "ggml-org/bge-m3-Q8_0-GGUF",
    file: "bge-m3-q8_0.gguf",
    sha256: "aa473d51f451a22f0fcf39ba3330c14bed38a385712b1113440f69df4047a173",
    size: 634_553_760,
    min_ram: 0,
    note: || "",
};
pub(crate) const SESSION_EMBED_DIM: usize = 1024;
/// 다운로드 진행 이벤트 이름 = 취소 키(`llm_download_cancel`). 런타임은 기존 이름("runtime" · "runtime-cpu")을 그대로 쓴다.
pub(crate) const SESSION_EMBED_PROGRESS_NAME: &str = "session-search-model";
const SESSION_EMBED_IDLE: Duration = Duration::from_secs(60);
const SESSION_EMBED_REAPER_INTERVAL: Duration = Duration::from_secs(15);
const SESSION_EMBED_CTX: u32 = 2048;
/// 묶음 하나(8턴)가 CPU 전용이면 10초쯤 걸린다 — 멈춘 서버에 영원히 매달리지 않을 만큼만.
const SESSION_EMBED_REQUEST_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum SessionEmbedError {
    /// 서버는 살아 있고 이 입력을 거절했다(너무 긴 입력 등) — 그 턴만 건너뛴다.
    Rejected(String),
    /// 서버를 못 띄우거나 닿지 않는다(메모리 부족 · 런타임 없음 · 응답 형식) — 채우기를 멈추고 사유를 남긴다.
    Unavailable(String),
}

/// 임베딩은 입력 전체가 한 ubatch 에 들어가야 한다 — `-ub` 를 최대 입력(M0 실측 1,305토큰)보다 줄이면 긴 입력이 실패한다.
/// 이 인자로 유휴 0.6GB · 처리 중 1.9GB(§2.1). `-c`·`-np 1` 은 `spawn_server` 가 넣는다.
pub(super) fn session_embed_server_args() -> Vec<String> {
    ["--embedding", "-b", "2048", "-ub", "2048"].map(String::from).to_vec()
}

/// Windows 는 장치를 지정하지 않으면 내장 GPU 까지 잡아 층을 나눈다(§6 M0 실측) — 첫 Vulkan 장치로 고정한다. CPU 빌드에는
/// 붙지 않는다(`launch_llama_server` 의 `gpu_extra`).
// ponytail: "첫 Vulkan 장치 = 외장 GPU" 라고 가정한다(이 PC 는 Vulkan0 이 RTX, Vulkan1 이 Intel). 내장이 0번인 PC 는 내장 GPU 로 돈다 —
// 문제 되면 `--list-devices` 를 파싱해 장치 이름으로 고른다.
pub(super) fn session_embed_gpu_args() -> Vec<String> {
    if cfg!(windows) {
        vec!["-dev".into(), "Vulkan0".into()]
    } else {
        Vec::new()
    }
}

/// 살아 있는 임베딩 서버. 채팅 서버 레지스트리(`AppState.llm`)와 섞지 않는다 — 한쪽을 띄우거나 내려도 다른 쪽은 그대로다.
static SESSION_EMBED_SESSION: Mutex<Option<LlmSession>> = Mutex::new(None);
/// 기동·모델 삭제를 한 줄로 세운다 — 삭제가 서버를 내린 뒤 다른 호출이 지워질 파일로 다시 띄우지 못하게.
static SESSION_EMBED_START: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub(crate) fn installed_session_embed_model(app: &AppHandle) -> Option<PathBuf> {
    acquire::installed_model(app, &SESSION_EMBED_MODEL)
}

/// 살아 있으면 (base, key) 를 주고 유휴 시계를 민다. 죽어 있으면 거둔다.
fn live_session_embed_endpoint() -> Option<(String, String)> {
    let dead = {
        let mut slot = SESSION_EMBED_SESSION.lock().unwrap_or_else(|e| e.into_inner());
        match slot.as_ref() {
            Some(s) if s.alive() => {
                s.touch();
                return Some((format!("http://127.0.0.1:{}", s.port()), s.api_key().to_string()));
            }
            Some(_) => slot.take(),
            None => None,
        }
    };
    drop(dead); // Drop 이 kill+wait — 락 밖에서
    None
}

async fn ensure_session_embed_server(app: &AppHandle) -> Result<(String, String), SessionEmbedError> {
    if let Some(ep) = live_session_embed_endpoint() {
        return Ok(ep);
    }
    let _start = SESSION_EMBED_START.lock().await;
    if let Some(ep) = live_session_embed_endpoint() {
        return Ok(ep);
    }
    let model = installed_session_embed_model(app)
        .ok_or_else(|| SessionEmbedError::Unavailable(text_tools::session_search_model_not_installed().to_string()))?;
    let size = std::fs::metadata(&model).map_or(SESSION_EMBED_MODEL.size, |m| m.len());
    let state = app.state::<AppState>();
    let (backend, gpu_layers) = {
        let s = state.settings.read().unwrap_or_else(|e| e.into_inner());
        (s.llm_backend.clone(), s.llm_gpu_layers)
    };
    let silent = Channel::new(|_| Ok(()));
    let session = server::launch_llama_server(
        app,
        state.inner(),
        &backend,
        &model,
        SESSION_EMBED_MODEL.id,
        size,
        gpu_layers,
        SESSION_EMBED_CTX,
        &session_embed_server_args(),
        &session_embed_gpu_args(),
        &silent,
    )
    .await
    .map_err(|e| SessionEmbedError::Unavailable(e.to_string()))?;
    log::info!("[session-search] 임베딩 서버 준비 pid={}", session.pid());
    let ep = (format!("http://127.0.0.1:{}", session.port()), session.api_key().to_string());
    *SESSION_EMBED_SESSION.lock().unwrap_or_else(|e| e.into_inner()) = Some(session);
    spawn_session_embed_reaper_once();
    Ok(ep)
}

/// 필요하면 서버를 띄우고 `inputs` 를 임베딩한다(정규화 전 벡터). 채우기·뜻 검색이 이 함수를 주입받는다.
pub(crate) async fn session_embed_texts(app: &AppHandle, inputs: Vec<String>) -> Result<Vec<Vec<f32>>, SessionEmbedError> {
    let (base, key) = ensure_session_embed_server(app).await?;
    let out = session_embed_request(&base, &key, &inputs).await;
    // 요청이 길었으면 그동안 유휴로 보이지 않게 한 번 더 민다.
    live_session_embed_endpoint();
    out
}

/// `POST /v1/embeddings`. 앱 없이 서버를 띄운 실기 측정 테스트도 이 함수를 쓴다.
pub(crate) async fn session_embed_request(base: &str, key: &str, inputs: &[String]) -> Result<Vec<Vec<f32>>, SessionEmbedError> {
    let unavailable = |e: &dyn std::fmt::Display| SessionEmbedError::Unavailable(text_tools::session_search_embed_request_failed(e));
    let resp = server::http()
        .post(format!("{base}/v1/embeddings"))
        .bearer_auth(key)
        .timeout(SESSION_EMBED_REQUEST_TIMEOUT)
        .json(&serde_json::json!({ "input": inputs }))
        .send()
        .await
        .map_err(|e| unavailable(&e))?;
    let status = resp.status();
    let body = resp.text().await.map_err(|e| unavailable(&e))?;
    if !status.is_success() {
        let detail = format!("HTTP {status}: {}", body.chars().take(300).collect::<String>());
        // 입력 탓은 400(잘못된 입력)·500(너무 긴 입력 — "input is too large to process")뿐이다. 401·404·503 같은 것은 서버 쪽 문제라
        // 턴을 건너뛰면 안 된다(전부 건너뜀으로 굳는다).
        return Err(if matches!(status.as_u16(), 400 | 500) {
            SessionEmbedError::Rejected(detail)
        } else {
            SessionEmbedError::Unavailable(text_tools::session_search_embed_request_failed(&detail))
        });
    }
    parse_session_embed_response(&body, inputs.len())
}

/// OpenAI 꼴 응답 → 입력 순서의 벡터들. 개수나 차원이 어긋나면 서버 쪽 문제로 본다.
fn parse_session_embed_response(body: &str, expect: usize) -> Result<Vec<Vec<f32>>, SessionEmbedError> {
    let bad = |what: &str| SessionEmbedError::Unavailable(text_tools::session_search_embed_bad_response(what));
    let v: Value = serde_json::from_str(body).map_err(|e| bad(&e.to_string()))?;
    let mut data: Vec<(u64, Vec<f32>)> = v["data"]
        .as_array()
        .ok_or_else(|| bad("data"))?
        .iter()
        .map(|d| {
            let emb = d["embedding"].as_array().ok_or_else(|| bad("embedding"))?;
            let vec = emb.iter().map(|x| x.as_f64().map(|f| f as f32).ok_or_else(|| bad("embedding"))).collect::<Result<Vec<_>, _>>()?;
            Ok((d["index"].as_u64().ok_or_else(|| bad("index"))?, vec))
        })
        .collect::<Result<_, SessionEmbedError>>()?;
    if data.len() != expect {
        return Err(bad(&format!("{} != {expect}", data.len())));
    }
    data.sort_by_key(|(i, _)| *i);
    if let Some((_, v)) = data.iter().find(|(_, v)| v.len() != SESSION_EMBED_DIM) {
        return Err(SessionEmbedError::Unavailable(text_tools::session_search_embed_dim_mismatch(v.len(), SESSION_EMBED_DIM)));
    }
    Ok(data.into_iter().map(|(_, v)| v).collect())
}

/// 60초 안 쓴 서버를 내린다. 처음 띄울 때 한 번 시작한다(채팅 서버 리퍼와 같은 꼴 — 스레드라 기다려도 UI 와 무관).
fn spawn_session_embed_reaper_once() {
    static STARTED: Once = Once::new();
    STARTED.call_once(|| {
        std::thread::spawn(|| loop {
            std::thread::sleep(SESSION_EMBED_REAPER_INTERVAL);
            let taken = {
                let mut slot = SESSION_EMBED_SESSION.lock().unwrap_or_else(|e| e.into_inner());
                if slot.as_ref().is_some_and(|s| s.idle() > SESSION_EMBED_IDLE || !s.alive()) {
                    slot.take()
                } else {
                    None
                }
            };
            if let Some(s) = taken {
                log::info!("[session-search] 임베딩 서버 유휴 — 내립니다 (pid={})", s.pid());
                drop(s);
            }
        });
    });
}

/// 앱 종료 · 모델 삭제 — 떠 있으면 내린다(완료까지 기다린다 — 앱이 먼저 사라지면 서버가 고아가 된다).
pub(crate) fn session_embed_server_kill() {
    let taken = SESSION_EMBED_SESSION.lock().unwrap_or_else(|e| e.into_inner()).take();
    drop(taken);
}

/// 서버를 내리고 모델 파일을 지운다. 기동 줄을 쥔 채라 그사이 다른 호출이 지워질 파일로 다시 띄우지 못한다 — 띄운 채로 두면
/// Windows 에서는 mmap 이 파일을 잠가 지워지지도 않는다.
pub(crate) async fn session_embed_model_remove(app: &AppHandle) -> Result<(), IpcError> {
    let _start = SESSION_EMBED_START.lock().await;
    session_embed_server_kill();
    acquire::delete_model(app, &SESSION_EMBED_MODEL)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vec_json(fill: f32, dim: usize) -> String {
        format!("[{}]", vec![fill.to_string(); dim].join(","))
    }

    #[test]
    fn session_search_embed_response_is_ordered_by_index_and_dim_checked() {
        let body = format!(
            r#"{{"data":[{{"index":1,"embedding":{}}},{{"index":0,"embedding":{}}}],"usage":{{"prompt_tokens":3}}}}"#,
            vec_json(0.5, SESSION_EMBED_DIM),
            vec_json(0.25, SESSION_EMBED_DIM)
        );
        let got = parse_session_embed_response(&body, 2).unwrap();
        assert_eq!((got[0][0], got[1][0]), (0.25, 0.5), "index 순서로 돌려준다");
        assert!(matches!(parse_session_embed_response(&body, 3), Err(SessionEmbedError::Unavailable(_))), "개수가 다르면 서버 쪽 문제");
        let short = format!(r#"{{"data":[{{"index":0,"embedding":{}}}]}}"#, vec_json(1.0, 768));
        assert!(matches!(parse_session_embed_response(&short, 1), Err(SessionEmbedError::Unavailable(m)) if m.contains("768")), "1024차원이 아니면 오류");
        assert!(matches!(parse_session_embed_response("not json", 1), Err(SessionEmbedError::Unavailable(_))));
    }

    /// 채팅 모델 목록에 섞이면 채팅 모델 선택 화면에 나온다. sha256 은 64자 소문자 hex.
    #[test]
    fn session_search_embed_model_is_not_a_chat_model() {
        assert!(acquire::model_spec(SESSION_EMBED_MODEL.id).is_none());
        let sha = SESSION_EMBED_MODEL.sha256;
        assert!(sha.len() == 64 && sha.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)));
        assert!(session_embed_server_args().windows(2).any(|w| w == ["-ub", "2048"]), "-ub 를 줄이면 긴 입력이 실패한다");
    }
}
