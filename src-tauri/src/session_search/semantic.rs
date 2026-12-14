//! 뜻 검색(M2) — 턴의 `answer_text` 를 최신부터 임베딩해 두고(채우기), 질의 벡터와 전수 내적해 상위 N 을 고른다(§4.3·§5).
//! 색인 구조 없이 전부 비교한다 — §4.3 규모에서 충분하다. 임베딩 호출은 함수 인자로 받는다: 앱에서는 llama-server
//! (`embed_server::session_embed_texts`), 테스트는 결정적인 가짜 함수.

use std::future::Future;

use super::embed_server::{SessionEmbedError, SESSION_EMBED_DIM};
use super::index_db;
use super::{SessionIndex, SessionSearchHit, SessionSearchIndexing};

/// 한 요청의 턴 수. 서버가 `-np 1` 이라 뜻 검색 질의가 이 묶음 뒤에 줄 선다.
// ponytail: CPU 전용이면 8턴 ≈ 10초(0.8턴/초) — 그동안 온 질의가 그만큼 늦다. 문제 되면 질의가 오는 동안 채우기를 쉬게 한다.
pub(super) const SESSION_EMBED_BATCH: u32 = 8;

/// 차원을 확인하고 L2 정규화한다 — 저장 벡터와 질의 벡터가 둘 다 단위 벡터라 코사인 = 내적.
pub(super) fn normalize_session_embedding(mut v: Vec<f32>) -> Result<Vec<f32>, SessionEmbedError> {
    if v.len() != SESSION_EMBED_DIM {
        return Err(SessionEmbedError::Unavailable(crate::i18n::text_tools::session_search_embed_dim_mismatch(v.len(), SESSION_EMBED_DIM)));
    }
    let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if norm > 0.0 {
        v.iter_mut().for_each(|x| *x /= norm);
    }
    Ok(v)
}

/// 내적 큰 순으로 상위 `n` 개 턴 id. 유사도 하한은 두지 않는다(§5 — 상위 N 만).
pub(super) fn session_top_by_dot(query: &[f32], rows: &[(i64, Vec<f32>)], n: usize) -> Vec<i64> {
    let mut scored: Vec<(f32, i64)> = rows.iter().map(|(id, v)| (v.iter().zip(query).map(|(a, b)| a * b).sum(), *id)).collect();
    scored.sort_by(|a, b| b.0.total_cmp(&a.0).then(b.1.cmp(&a.1)));
    scored.into_iter().take(n).map(|(_, id)| id).collect()
}

/// 아직 이 모델로 처리 안 한 턴을 최신부터 묶음씩 임베딩해 저장한다. 묶음마다 색인 문(gate)을 잡고, 색인 지우기 · 모델 삭제가
/// 세대를 올리면 그 묶음 뒤에 멈춘다(그 둘은 문을 쓰기로 잡고 기다린다 — 반쯤 지운 DB 에 옛 벡터를 쓰지 않는다).
///
/// 묶음이 거절되면 하나씩 다시 보내 거절된 턴만 건너뜀으로 표시한다 — 그 턴 때문에 영원히 재시도하지 않게. 둘 이상인 묶음이 하나도
/// 빠짐없이 거절되면 입력이 아니라 서버 탓으로 본다(전부 건너뜀으로 굳히지 않는다). 서버를 못 쓰면 Err(사유).
pub(super) async fn run_session_embed_fill<F, Fut>(index: &SessionIndex, model_id: &str, mut embed: F) -> Result<(), String>
where
    F: FnMut(Vec<String>) -> Fut,
    Fut: Future<Output = Result<Vec<Vec<f32>>, SessionEmbedError>>,
{
    let generation = index.generation();
    let db = |e: sqlx::Error| e.to_string();
    loop {
        let _gate = index.gate.read().await;
        if index.generation() != generation {
            return Ok(());
        }
        let batch = index_db::session_embed_targets(&index.pool, model_id, SESSION_EMBED_BATCH).await.map_err(db)?;
        if batch.is_empty() {
            return Ok(());
        }
        let texts: Vec<String> = batch.iter().map(|(_, t)| t.clone()).collect();
        let embedded = match embed(texts.clone()).await {
            Ok(vecs) if vecs.len() == batch.len() => {
                vecs.into_iter().map(|v| normalize_session_embedding(v).map(Some)).collect::<Result<Vec<_>, _>>()
            }
            Ok(vecs) => Err(SessionEmbedError::Unavailable(crate::i18n::text_tools::session_search_embed_bad_response(&format!(
                "{} != {}",
                vecs.len(),
                batch.len()
            )))),
            Err(SessionEmbedError::Rejected(_)) => embed_one_by_one(&mut embed, texts).await,
            Err(e) => Err(e),
        };
        let embedded = match embedded {
            Ok(v) => v,
            // 지우기·삭제가 서버를 내려서 난 실패는 사유가 아니다.
            Err(_) if index.generation() != generation => return Ok(()),
            Err(SessionEmbedError::Unavailable(reason) | SessionEmbedError::Rejected(reason)) => return Err(reason),
        };
        if index.generation() != generation {
            return Ok(());
        }
        let rows: Vec<(i64, Option<Vec<f32>>)> = batch.iter().map(|(id, _)| *id).zip(embedded).collect();
        index_db::store_session_embeddings(&index.pool, model_id, &rows).await.map_err(db)?;
    }
}

async fn embed_one_by_one<F, Fut>(embed: &mut F, texts: Vec<String>) -> Result<Vec<Option<Vec<f32>>>, SessionEmbedError>
where
    F: FnMut(Vec<String>) -> Fut,
    Fut: Future<Output = Result<Vec<Vec<f32>>, SessionEmbedError>>,
{
    let (n, mut out, mut last_reject) = (texts.len(), Vec::with_capacity(texts.len()), String::new());
    for t in texts {
        let chars = t.chars().count();
        match embed(vec![t]).await {
            Ok(mut v) if v.len() == 1 => out.push(Some(normalize_session_embedding(v.remove(0))?)),
            Ok(v) => {
                return Err(SessionEmbedError::Unavailable(crate::i18n::text_tools::session_search_embed_bad_response(&format!("{} != 1", v.len()))))
            }
            Err(SessionEmbedError::Rejected(reason)) => {
                log::warn!("[session-search] 임베딩 거절 — 이 턴을 건너뜁니다 ({chars}자): {reason}");
                last_reject = reason;
                out.push(None);
            }
            Err(e) => return Err(e),
        }
    }
    if n >= 2 && out.iter().all(Option::is_none) {
        return Err(SessionEmbedError::Unavailable(last_reject));
    }
    Ok(out)
}

/// 질의 임베딩 → 이 모델로 임베딩된 턴 전부와 내적 → 상위 `limit`. 채우기가 도는 중이면 지금까지 임베딩된 턴으로 답한다.
pub(super) async fn semantic_session_hits<F, Fut>(
    index: &SessionIndex,
    model_id: &str,
    query: &str,
    limit: u32,
    embed: F,
) -> Result<Vec<SessionSearchHit>, SessionEmbedError>
where
    F: FnOnce(Vec<String>) -> Fut,
    Fut: Future<Output = Result<Vec<Vec<f32>>, SessionEmbedError>>,
{
    let mut q = embed(vec![query.to_string()]).await?;
    if q.len() != 1 {
        return Err(SessionEmbedError::Unavailable(crate::i18n::text_tools::session_search_embed_bad_response(&format!("{} != 1", q.len()))));
    }
    let q = normalize_session_embedding(q.remove(0))?;
    let db = |e: sqlx::Error| SessionEmbedError::Unavailable(index.db_error(e).to_string());
    let rows = index_db::session_embeddings(&index.pool, model_id).await.map_err(db)?;
    let ids = session_top_by_dot(&q, &rows, limit as usize);
    index_db::session_turn_hits(&index.pool, &ids).await.map_err(db)
}

/// 아직 이 모델로 처리 안 한 턴이 남아 있으면 (처리한 턴, 전체 턴).
pub(super) async fn session_embed_progress(index: &SessionIndex, model_id: &str) -> Result<Option<SessionSearchIndexing>, sqlx::Error> {
    let (_, done, total) = index_db::session_embed_counts(&index.pool, model_id).await?;
    Ok((done < total).then_some(SessionSearchIndexing { done, total }))
}
