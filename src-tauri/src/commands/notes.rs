use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use tauri::{AppHandle, Emitter, State};

use super::note_images::{note_image_file_name, NOTE_IMAGES_DIR, NOTE_IMAGE_EXTS};
use crate::error::{ErrorCode, IpcError};
use crate::git::types::Memo;
use crate::i18n::text_git_net;
use crate::state::{self, AppState, Notes};

/// 카테고리 이름 길이 상한(글자 수). 프런트 입력칸의 maxLength 와 같은 값이다.
const MEMO_CATEGORY_MAX_CHARS: usize = 30;
const MEMO_LINKS_DIR: &str = "memo-links";

// ── 메모 링크: `<data_root>/memo-links/<memoId>.md` ──
// Claude Code·Codex 에 경로 하나만 건네면 메모를 바로 읽게 하려고 마크다운 파일로 내보낸다. 한 번 만든 링크는
// 메모가 바뀔 때 같이 갱신되고(refresh_memo_link) 메모를 지울 때 같이 지워진다(remove_memo_link).

/// memoId 가 곧 파일 이름이다 — note_images.rs 의 id 규칙처럼 소문자 정규형 UUID 만 받는다(프런트는 crypto.randomUUID()).
fn is_canonical_memo_id(id: &str) -> bool {
    uuid::Uuid::parse_str(id).is_ok_and(|u| u.hyphenated().to_string() == id)
}

fn memo_link_path(root: &Path, memo_id: &str) -> Result<PathBuf, IpcError> {
    if !is_canonical_memo_id(memo_id) {
        return Err(IpcError::new(ErrorCode::Io, text_git_net::memo_id_invalid(memo_id)));
    }
    Ok(root.join(MEMO_LINKS_DIR).join(format!("{memo_id}.md")))
}

/// 본문의 `memo-img/<uuid>.png` 를 이미지 파일의 절대 경로로. 뒤의 표시 폭 조각(`#w=320`)은 버린다 — 붙어 있으면
/// 더는 파일 경로가 아니다. 토큰 꼴이 아닌 `memo-img/` 는 그대로 둔다. 확장자는 디스크의 파일을 따른다 — 토큰은 `.png` 인데
/// 파일은 `.jpg` 일 수 있다(note_images.rs 머리 주석). 아직 파일이 없으면 토큰 것을 쓴다.
fn with_memo_image_paths(text: &str, images_dir: &Path) -> String {
    const PREFIX: &str = "memo-img/";
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find(PREFIX) {
        out.push_str(&rest[..i]);
        let after = &rest[i + PREFIX.len()..];
        let token = after
            .get(..36)
            .filter(|id| is_canonical_memo_id(id))
            .and_then(|id| {
                let after_dot = after[36..].strip_prefix('.')?;
                NOTE_IMAGE_EXTS.iter().find_map(|ext| Some((id, ext, after_dot.strip_prefix(ext)?)))
            });
        let Some((id, ext, tail)) = token else {
            out.push_str(PREFIX);
            rest = after;
            continue;
        };
        let file = note_image_file_name(images_dir, id).unwrap_or_else(|| format!("{id}.{ext}"));
        out.push_str(&images_dir.join(file).display().to_string());
        rest = match tail.strip_prefix("#w=") {
            Some(t) => {
                let digits = t.bytes().take_while(u8::is_ascii_digit).count();
                if (1..=5).contains(&digits) { &t[digits..] } else { tail }
            }
            None => tail,
        };
    }
    out.push_str(rest);
    out
}

/// 링크 파일 내용 — 최소 메타(front matter) + 본문. 문자열 값은 JSON 따옴표로 감싼다(YAML 의 큰따옴표 스칼라로도 읽힌다).
fn memo_link_markdown(memo: &Memo, scope_label: &str, images_dir: &Path) -> String {
    let quote = |s: &str| serde_json::Value::from(s).to_string();
    let mut out = format!("---\nproject: {}\n", quote(scope_label));
    if let Some(c) = &memo.category {
        out.push_str(&format!("category: {}\n", quote(c)));
    }
    out.push_str(&format!(
        "created: {}\nupdated: {}\nmemo_id: {}\n---\n\n",
        memo.created_at, memo.updated_at, memo.id
    ));
    out.push_str(&with_memo_image_paths(&memo.text, images_dir));
    if !out.ends_with('\n') {
        out.push('\n');
    }
    out
}

fn memo_scope_label(state: &AppState, project_id: &str) -> String {
    state
        .projects
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .find(|p| p.id == project_id)
        .map_or_else(|| project_id.to_string(), |p| p.name.clone())
}

fn write_memo_link_file(root: &Path, scope_label: &str, memo: &Memo) -> Result<PathBuf, IpcError> {
    let path = memo_link_path(root, &memo.id)?;
    let body = memo_link_markdown(memo, scope_label, &root.join(NOTE_IMAGES_DIR));
    state::save_bytes_at(&path, body.as_bytes()).map_err(|e| {
        IpcError::new(
            ErrorCode::Io,
            text_git_net::data_save_failed(text_git_net::data_label_memo_link(), format!("{}: {e}", path.display())),
        )
    })?;
    Ok(path)
}

/// 링크를 만든 적 있는 메모만 갱신한다. 실패는 로그로만 — 메모 저장은 이미 끝났고, 링크는 다시 복사하면 새로 써진다.
fn refresh_memo_link(app: &AppHandle, state: &AppState, project_id: &str, memo: &Memo) {
    // 데이터 폴더가 없거나 UUID 가 아닌 id 면 링크가 만들어졌을 수 없다.
    let Some(root) = state::data_root(app) else { return };
    let Ok(path) = memo_link_path(&root, &memo.id) else { return };
    if !path.is_file() {
        return;
    }
    if let Err(e) = write_memo_link_file(&root, &memo_scope_label(state, project_id), memo) {
        log::warn!("[memo-link] failed to refresh {}: {}", path.display(), e.message);
    }
}

/// 이미지 파일이 생긴 직후에 부른다 — 본문은 그보다 먼저 저장되므로, 그때 쓴 링크에는 파일의 진짜 확장자가 아직 없었을 수 있다.
pub(super) fn refresh_memo_links_with_image(app: &AppHandle, state: &AppState, image_id: &str) {
    let using: Vec<(String, Memo)> = state
        .notes
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .flat_map(|(project_id, list)| list.iter().map(move |m| (project_id, m)))
        .filter(|(_, m)| m.text.contains(image_id))
        .map(|(project_id, m)| (project_id.clone(), m.clone()))
        .collect();
    for (project_id, memo) in &using {
        refresh_memo_link(app, state, project_id, memo);
    }
}

fn remove_memo_link(app: &AppHandle, memo_id: &str) {
    let Some(root) = state::data_root(app) else { return };
    let Ok(path) = memo_link_path(&root, memo_id) else { return };
    match std::fs::remove_file(&path) {
        Ok(()) => {}
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e) => log::warn!("[memo-link] failed to remove {}: {e}", path.display()),
    }
}

/// 메모 링크(내보낸 마크다운 파일의 절대 경로)를 쓰고 그 경로를 돌려준다.
#[tauri::command(async)]
pub fn write_memo_link(
    app: AppHandle,
    state: State<'_, AppState>,
    project_id: String,
    memo_id: String,
) -> Result<String, IpcError> {
    let root =
        state::data_root(&app).ok_or_else(|| IpcError::new(ErrorCode::Io, text_git_net::data_folder_not_found()))?;
    let memo = state
        .notes
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .get(&project_id)
        .and_then(|list| list.iter().find(|m| m.id == memo_id).cloned())
        .ok_or_else(|| IpcError::new(ErrorCode::NotFound, text_git_net::memo_not_found(&memo_id)))?;
    write_memo_link_file(&root, &memo_scope_label(&state, &project_id), &memo).map(|p| p.display().to_string())
}

/// 전체 메모(projectId → 메모 목록) — 시작 시 1회 로드해 캐시.
#[tauri::command(async)]
pub fn get_notes(state: State<'_, AppState>) -> Notes {
    state.notes.read().unwrap_or_else(|e| e.into_inner()).clone()
}

/// 저장하고 다른 창에 알린다. 메모장은 메인과 모아보기 별도 창 둘에 뜨는데 프런트 캐시는 창마다 따로이고
/// staleTime 이 Infinity 다 — 알리지 않으면 한 창이 옛 캐시의 "빈 메모"를 정리하면서 다른 창이 채운 내용을 지운다.
/// 페이로드는 **바꾼 창의 라벨**: 받은 쪽이 자기 것이면 무시한다(자기 저장마다 재조회할 이유가 없다).
fn persist(app: &AppHandle, state: &AppState, origin: &tauri::Window) -> Result<(), IpcError> {
    let snapshot = state.notes.read().unwrap_or_else(|e| e.into_inner()).clone();
    state::save_notes(app, &snapshot)?;
    // 신호일 뿐 진실은 재조회다 — 실패해도 저장은 끝났고, 그 창은 다음 재조회 때 따라온다.
    let _ = app.emit("notes://changed", Some(origin.label()));
    Ok(())
}

/// 카테고리 이름 정리 — 앞뒤 공백 제거, 개행은 공백으로, 상한까지 자르기. 비면 None(미분류).
/// 거절하지 않고 고쳐 받는다: 이름은 표시용 문자열일 뿐 경로나 키로 쓰이지 않는다.
fn normalize_memo_category(raw: Option<String>) -> Option<String> {
    let cleaned: String = raw?
        .replace(['\r', '\n'], " ")
        .trim()
        .chars()
        .take(MEMO_CATEGORY_MAX_CHARS)
        .collect();
    let cleaned = cleaned.trim().to_string();
    (!cleaned.is_empty()).then_some(cleaned)
}

/// 한 스코프의 메모에서 카테고리 `from` 을 `to` 로 바꾼다(None = 해제). 바뀐 개수를 돌려준다.
/// `updated_at` 은 올리지 않는다 — 분류만 옮겼는데 "수정일순" 맨 위로 튀면 안 된다.
fn rename_category_in(list: &mut [Memo], from: &str, to: Option<&str>) -> usize {
    let mut changed = 0;
    for m in list.iter_mut().filter(|m| m.category.as_deref() == Some(from)) {
        m.category = to.map(str::to_string);
        changed += 1;
    }
    changed
}

/// 새 메모 추가. memoId는 프론트가 생성해 전달(낙관적 갱신·응답 유실 대비).
/// `category` 는 필터가 걸린 채 만든 메모가 그 카테고리로 들어가게 하기 위함이다(안 주면 미분류).
#[tauri::command]
pub fn add_memo(
    app: AppHandle,
    window: tauri::Window,
    state: State<'_, AppState>,
    project_id: String,
    memo_id: String,
    category: Option<String>,
) -> Result<Memo, IpcError> {
    let now = chrono::Utc::now().to_rfc3339();
    let memo = Memo {
        id: memo_id,
        text: String::new(),
        created_at: now.clone(),
        updated_at: now,
        category: normalize_memo_category(category),
        favorite: false,
    };
    state
        .notes
        .write()
        .unwrap_or_else(|e| e.into_inner())
        .entry(project_id)
        .or_default()
        .push(memo.clone());
    persist(&app, &state, &window)?;
    Ok(memo)
}

/// 메모 본문 수정. 없으면 null.
#[tauri::command]
pub fn update_memo(
    app: AppHandle,
    window: tauri::Window,
    state: State<'_, AppState>,
    project_id: String,
    memo_id: String,
    text: String,
) -> Result<Option<Memo>, IpcError> {
    let result = {
        let mut notes = state.notes.write().unwrap_or_else(|e| e.into_inner());
        notes.get_mut(&project_id).and_then(|list| {
            list.iter_mut().find(|m| m.id == memo_id).map(|m| {
                m.text = text;
                m.updated_at = chrono::Utc::now().to_rfc3339();
                m.clone()
            })
        })
    };
    persist(&app, &state, &window)?;
    if let Some(m) = &result {
        refresh_memo_link(&app, &state, &project_id, m);
    }
    Ok(result)
}

/// 메모 하나의 카테고리 지정(None·빈 문자열 = 미분류). 없으면 null. `updated_at` 은 그대로 둔다.
#[tauri::command]
pub fn set_memo_category(
    app: AppHandle,
    window: tauri::Window,
    state: State<'_, AppState>,
    project_id: String,
    memo_id: String,
    category: Option<String>,
) -> Result<Option<Memo>, IpcError> {
    let category = normalize_memo_category(category);
    let result = {
        let mut notes = state.notes.write().unwrap_or_else(|e| e.into_inner());
        notes.get_mut(&project_id).and_then(|list| {
            list.iter_mut().find(|m| m.id == memo_id).map(|m| {
                m.category = category;
                m.clone()
            })
        })
    };
    persist(&app, &state, &window)?;
    if let Some(m) = &result {
        refresh_memo_link(&app, &state, &project_id, m);
    }
    Ok(result)
}

/// 메모 하나의 즐겨찾기 켜기·끄기. 없으면 null. `updated_at` 은 그대로 둔다.
/// 링크 파일(메타 + 본문)에는 즐겨찾기가 들어가지 않아 refresh_memo_link 를 부르지 않는다.
#[tauri::command]
pub fn set_memo_favorite(
    app: AppHandle,
    window: tauri::Window,
    state: State<'_, AppState>,
    project_id: String,
    memo_id: String,
    favorite: bool,
) -> Result<Option<Memo>, IpcError> {
    let result = {
        let mut notes = state.notes.write().unwrap_or_else(|e| e.into_inner());
        notes.get_mut(&project_id).and_then(|list| {
            list.iter_mut().find(|m| m.id == memo_id).map(|m| {
                m.favorite = favorite;
                m.clone()
            })
        })
    };
    persist(&app, &state, &window)?;
    Ok(result)
}

/// 카테고리 이름 바꾸기 = 그 이름을 가진 메모 일괄 갱신(카테고리 테이블이 없다). `to` 가 None·빈 문자열이면 해제.
#[tauri::command]
pub fn rename_memo_category(
    app: AppHandle,
    window: tauri::Window,
    state: State<'_, AppState>,
    project_id: String,
    from: String,
    to: Option<String>,
) -> Result<(), IpcError> {
    let to = normalize_memo_category(to);
    let mut renamed = Vec::new();
    {
        let mut notes = state.notes.write().unwrap_or_else(|e| e.into_inner());
        if let Some(list) = notes.get_mut(&project_id) {
            let ids: Vec<String> =
                list.iter().filter(|m| m.category.as_deref() == Some(from.as_str())).map(|m| m.id.clone()).collect();
            rename_category_in(list, &from, to.as_deref());
            renamed.extend(list.iter().filter(|m| ids.contains(&m.id)).cloned());
        }
    }
    persist(&app, &state, &window)?;
    for m in &renamed {
        refresh_memo_link(&app, &state, &project_id, m);
    }
    Ok(())
}

/// 드래그로 정한 메모 순서를 영속화한다 — ordered_ids 순서대로 재배열.
/// 목록에 없는 id는 상대 순서를 유지한 채 뒤로 보낸다(reorder_projects의 tail 규칙과 동일).
#[tauri::command]
pub fn reorder_memos(
    app: AppHandle,
    window: tauri::Window,
    state: State<'_, AppState>,
    project_id: String,
    ordered_ids: Vec<String>,
) -> Result<(), IpcError> {
    {
        let mut notes = state.notes.write().unwrap_or_else(|e| e.into_inner());
        if let Some(list) = notes.get_mut(&project_id) {
            let rank: std::collections::HashMap<&str, usize> = ordered_ids
                .iter()
                .enumerate()
                .map(|(i, id)| (id.as_str(), i))
                .collect();
            let tail = ordered_ids.len();
            // sort_by_key는 안정 정렬 — ordered_ids에 없는 메모끼리의 순서는 그대로 남는다.
            list.sort_by_key(|m| rank.get(m.id.as_str()).copied().unwrap_or(tail));
        }
    }
    persist(&app, &state, &window)
}

/// 메모 삭제. 프로젝트의 메모가 모두 없어지면 키도 제거.
#[tauri::command]
pub fn delete_memo(
    app: AppHandle,
    window: tauri::Window,
    state: State<'_, AppState>,
    project_id: String,
    memo_id: String,
) -> Result<(), IpcError> {
    {
        let mut notes = state.notes.write().unwrap_or_else(|e| e.into_inner());
        if let Some(list) = notes.get_mut(&project_id) {
            list.retain(|m| m.id != memo_id);
            if list.is_empty() {
                notes.remove(&project_id);
            }
        }
    }
    persist(&app, &state, &window)?;
    remove_memo_link(&app, &memo_id);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn memo(id: &str, category: Option<&str>) -> Memo {
        Memo {
            id: id.into(),
            text: String::new(),
            created_at: "2026-11-24T00:00:00+00:00".into(),
            updated_at: "2026-11-24T00:00:00+00:00".into(),
            category: category.map(str::to_string),
            favorite: false,
        }
    }

    #[test]
    fn memo_favorite_key_is_omitted_when_off_and_defaults_false() {
        let json = serde_json::to_value(memo("a", None)).unwrap();
        assert!(json.get("favorite").is_none());
        let mut on = memo("a", None);
        on.favorite = true;
        assert_eq!(serde_json::to_value(&on).unwrap()["favorite"], true);
        let old: Memo = serde_json::from_str(
            r#"{"id":"a","text":"","createdAt":"x","updatedAt":"x"}"#,
        )
        .unwrap();
        assert!(!old.favorite);
    }

    #[test]
    fn memo_category_is_trimmed_capped_and_empty_means_none() {
        assert_eq!(normalize_memo_category(None), None);
        assert_eq!(normalize_memo_category(Some("   ".into())), None);
        assert_eq!(normalize_memo_category(Some("  work ".into())), Some("work".into()));
        assert_eq!(normalize_memo_category(Some("a\r\nb".into())), Some("a  b".into()));
        // 바이트가 아니라 글자 수로 자른다 — 여러 바이트 문자로 확인.
        let long = "é".repeat(MEMO_CATEGORY_MAX_CHARS + 5);
        assert_eq!(
            normalize_memo_category(Some(long)).map(|s| s.chars().count()),
            Some(MEMO_CATEGORY_MAX_CHARS)
        );
    }

    #[test]
    fn rename_memo_category_touches_only_that_category_and_keeps_updated_at() {
        let mut list = vec![memo("a", Some("work")), memo("b", Some("home")), memo("c", None), memo("d", Some("work"))];
        assert_eq!(rename_category_in(&mut list, "work", Some("corp")), 2);
        let cats: Vec<_> = list.iter().map(|m| m.category.as_deref()).collect();
        assert_eq!(cats, [Some("corp"), Some("home"), None, Some("corp")]);
        assert!(list.iter().all(|m| m.updated_at == "2026-11-24T00:00:00+00:00"));
        // 해제: 메모는 남고 분류만 사라진다.
        assert_eq!(rename_category_in(&mut list, "corp", None), 2);
        assert!(list.iter().filter(|m| m.id != "b").all(|m| m.category.is_none()));
        assert_eq!(list.len(), 4);
    }

    const A: &str = "0f8fad5b-d9cb-469f-a165-70867728950e";
    const B: &str = "7c9e6679-7425-40de-944b-e07fc1f90ae7";

    #[test]
    fn memo_link_path_accepts_only_canonical_uuid_ids() {
        let root = Path::new("data");
        assert_eq!(memo_link_path(root, A).unwrap(), root.join(MEMO_LINKS_DIR).join(format!("{A}.md")));
        let owned = [A.to_uppercase(), format!("{{{A}}}"), A.replace('-', ""), format!("{A}/../x"), format!("../{A}")];
        for bad in ["", "..", "../x", "a/b", "a\\b", "CON"].into_iter().chain(owned.iter().map(String::as_str)) {
            assert!(memo_link_path(root, bad).is_err(), "accepted {bad:?}");
        }
    }

    #[test]
    fn memo_link_markdown_has_meta_and_absolute_image_paths() {
        let images = Path::new("C:/data/note-images");
        let mut m = memo(A, Some("작업 \"A\""));
        m.text = format!(
            "제목\n![](memo-img/{A}.avif#w=183) 그리고 ![x](memo-img/{B}.avif)\nmemo-img/not-a-uuid.avif memo-img/{B}.av memo-img/{A}.avif#w=123456"
        );
        let md = memo_link_markdown(&m, "Gitpervisor", images);
        let a = images.join(format!("{A}.avif")).display().to_string();
        let b = images.join(format!("{B}.avif")).display().to_string();
        assert!(md.starts_with("---\nproject: \"Gitpervisor\"\ncategory: \"작업 \\\"A\\\"\"\n"), "{md}");
        assert!(md.contains(&format!("memo_id: {A}\n---\n\n제목\n")), "{md}");
        assert!(md.contains(&format!("![]({a}) 그리고 ![x]({b})\n")), "{md}");
        // 토큰 꼴이 아닌 것은 그대로, 6자리 폭 조각은 폭이 아니므로 남긴다.
        assert!(md.contains(&format!("memo-img/not-a-uuid.avif memo-img/{B}.av {a}#w=123456\n")), "{md}");
        assert!(md.ends_with('\n'));

        // 확장자는 파일을 따른다 — 토큰은 `.png` 로 먼저 들어가고 파일은 `.jpg` 로 끝날 수 있다. 파일이 없으면 토큰 그대로.
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join(format!("{A}.jpg")), b"x").unwrap();
        m.text = format!("![](memo-img/{A}.png#w=90) ![](memo-img/{B}.png) memo-img/{B}.gif");
        let md = memo_link_markdown(&m, "Gitpervisor", d.path());
        let at = |name: String| d.path().join(name).display().to_string();
        let want = format!("![]({}) ![]({}) memo-img/{B}.gif\n", at(format!("{A}.jpg")), at(format!("{B}.png")));
        assert!(md.ends_with(&want), "{md}");

        let plain = memo_link_markdown(&memo(B, None), "__global__", images);
        assert!(!plain.contains("category:"), "{plain}");
    }

    #[test]
    fn memo_link_file_is_written_atomically_under_memo_links() {
        let d = tempfile::tempdir().unwrap();
        let mut m = memo(A, None);
        m.text = "본문".into();
        let path = write_memo_link_file(d.path(), "p", &m).unwrap();
        assert_eq!(path, d.path().join(MEMO_LINKS_DIR).join(format!("{A}.md")));
        assert!(std::fs::read_to_string(&path).unwrap().ends_with("본문\n"));
        assert!(write_memo_link_file(d.path(), "p", &memo("../evil", None)).is_err());
        assert_eq!(std::fs::read_dir(d.path().join(MEMO_LINKS_DIR)).unwrap().count(), 1, "no tmp leftovers");
    }

    /// 필드가 없는 옛 notes.json 이 그대로 읽히고, 미분류 메모는 저장할 때 키를 만들지 않는다.
    #[test]
    fn memo_without_category_field_round_trips() {
        let old = r#"{"id":"m1","text":"hi","createdAt":"t0","updatedAt":"t1"}"#;
        let m: Memo = serde_json::from_str(old).unwrap();
        assert_eq!(m.category, None);
        assert!(!serde_json::to_string(&m).unwrap().contains("category"));
    }
}
