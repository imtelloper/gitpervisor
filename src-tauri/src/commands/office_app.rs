//! 오피스 도구(Sheetvisor · Wordvisor · Deckvisor) — 기능 모음에서 여는 스프레드시트 · 문서 · 발표 편집기 창.
//!
//! 오픈소스 GridCraft · WordCraft · DeckCraft(MIT OR Apache-2.0)의 웹 판을 고쳐 빌드한 WASM 을 설치본에 함께 싣고
//! (`office-apps/<도구>/`, 만드는 법 · 페이지와의 계약은 scripts/office-apps/README.md) 도구마다 별도 창에 띄운다.
//!
//! ## 보안 경계
//! 그 창은 남이 만든 문서를 해석하는 큰 코드를 돌린다. 그래서 셋으로 가둔다:
//! 1. 페이지는 앱 origin 이 아니라 전용 스킴 `gpvoffice` 에서 온다. CSP 가 네트워크를 막고, 메인 창의 CSP 는 넓히지 않는다. 스킴은 오피스 창의
//!    요청에만 답한다 — 처리기는 모든 웹뷰에 등록되므로 인앱 브라우저의 외부 페이지도 주소를 만들 수 있다.
//! 2. 그 창이 부를 수 있는 앱 커맨드는 `OFFICE_APP_WINDOW_COMMANDS` 뿐이고(lib.rs 의 커맨드 가드), capability 가 없어 플러그인 커맨드는
//!    하나도 못 부른다.
//! 3. **파일 경로는 창에 주지 않고 창에서 받지도 않는다.** 쓰는 곳은 이 창이 연 파일이거나 사용자가 저장 대화상자에서 고른 곳뿐이다.
//!
//! 덮어쓰기는 Office 뷰어와 같은 길(`office_app_replace_file`)이다: 잠금 파일 · 외부 변경 검사 · 원본 백업 · 원자적 교체. 이 도구들은 문서를 통째로 다시
//! 쓰므로 모르는 기능이 사라진다 — 연 뒤 처음 덮어쓰기 전에 원본과 견줘(office/rewrite_loss.rs) 줄어든 것이 있으면 묻고, 백업이 그다음 보험이다.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex, MutexGuard, OnceLock};

use serde::{Deserialize, Serialize};
use tauri::http::{header, HeaderValue, Method, Request, Response, StatusCode};
use tauri::{AppHandle, Manager, State, UriSchemeContext, UriSchemeResponder, WebviewUrl, WebviewWindowBuilder, Wry};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind, MessageDialogResult};

use super::diff::stamp_of;
use super::office::{office_app_replace_file, office_backup_dir, OFFICE_FILE_MAX};
use super::projects::project_path;
use super::raw_file::request_body_bytes;
use super::tree::resolve_in_repo;
use crate::error::{ErrorCode, IpcError};
use crate::i18n::{self, text_files, text_office, text_office_app as text};
use crate::office::rewrite_loss::{is_ooxml_zip, office_malformed_part, office_rewrite_losses, OfficeFeatureLoss};
use crate::state::AppState;
use crate::WebviewEnv;

pub const OFFICE_APP_SCHEME: &str = "gpvoffice";
const OFFICE_APP_LABEL_PREFIX: &str = "office-app-";

/// 오피스 창의 페이지 CSP. `wasm-unsafe-eval` 은 WASM 컴파일만 허락한다. scripts/office-apps/harness.mjs 와 같은 글자여야 한다.
const OFFICE_APP_CSP: &str = "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; worker-src 'self' blob:; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; font-src 'self' data: blob:; media-src 'self' data: blob:; connect-src 'self' data: blob: ipc: http://ipc.localhost; form-action 'none'; frame-ancestors 'none'; base-uri 'none'";

/// 오피스 창이 부를 수 있는 앱 커맨드 전부.
const OFFICE_APP_WINDOW_COMMANDS: [&str; 8] = [
    "office_app_boot",
    "office_app_read_document",
    "office_app_save",
    "office_app_set_dirty",
    "office_app_document_replaced",
    "office_app_pick",
    "office_app_open_link",
    "office_app_set_fullscreen",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OfficeAppTool {
    Sheetvisor,
    Wordvisor,
    Deckvisor,
}

impl OfficeAppTool {
    const ALL: [Self; 3] = [Self::Sheetvisor, Self::Wordvisor, Self::Deckvisor];

    /// 폴더 이름 · 창 라벨 · URL 조각.
    fn id(self) -> &'static str {
        match self {
            Self::Sheetvisor => "sheetvisor",
            Self::Wordvisor => "wordvisor",
            Self::Deckvisor => "deckvisor",
        }
    }

    fn display_name(self) -> &'static str {
        match self {
            Self::Sheetvisor => "Sheetvisor",
            Self::Wordvisor => "Wordvisor",
            Self::Deckvisor => "Deckvisor",
        }
    }

    /// 업스트림 앱 id — 페이지 이벤트(`<id>:save` …)와 캔버스 이름이 이것을 쓴다.
    fn upstream_id(self) -> &'static str {
        match self {
            Self::Sheetvisor => "gridcraft",
            Self::Wordvisor => "wordcraft",
            Self::Deckvisor => "deckcraft",
        }
    }

    /// 열 수 있는 문서 확장자. 앞의 것이 기본 형식이다.
    fn document_extensions(self) -> &'static [&'static str] {
        match self {
            Self::Sheetvisor => &["xlsx", "xlsm", "xltx", "xltm", "xls", "xlsb", "ods", "csv", "tsv", "txt", "slk"],
            Self::Wordvisor => &["docx", "docm", "dotx", "doc", "odt", "rtf", "html", "htm", "md", "tex", "txt"],
            Self::Deckvisor => &["pptx", "pptm", "potx", "ppsx", "ppt", "pot", "pps", "deckcraft"],
        }
    }
}

/// 저장 · 내보내기로 만들 수 있는 확장자 — 페이지가 고른 이름으로 실행 파일 같은 것이 만들어지지 않게 막는다.
const EXPORT_EXTENSIONS: [&str; 9] = ["pdf", "png", "jpg", "jpeg", "gif", "svg", "json", "zip", "txt"];

fn lower_ext(path: &Path) -> Option<String> {
    path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase)
}

fn is_writable_extension(ext: &str) -> bool {
    EXPORT_EXTENSIONS.contains(&ext) || OfficeAppTool::ALL.iter().any(|t| t.document_extensions().contains(&ext))
}

// ───────────────────────── 함께 실린 파일 ─────────────────────────

/// 설치본은 리소스 폴더의 `office-apps/<도구>`. 디버그 빌드에는 리소스로 실리지 않으므로(릴리스 설정에만 있다) 빌드 스크립트가 놓은
/// 자리를 본다.
fn office_app_dir(app: &AppHandle, tool: OfficeAppTool) -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(dir) = app.path().resource_dir() {
        candidates.push(dir.join("office-apps"));
    }
    #[cfg(debug_assertions)]
    candidates.push(Path::new(env!("CARGO_MANIFEST_DIR")).join("office-apps"));
    candidates.into_iter().map(|d| d.join(tool.id())).find(|d| d.join("app.js").is_file() && d.join("app.wasm.br").is_file())
}

/// 함께 실린 도구들. 빠진 것은 기능 모음이 칸을 숨긴다.
#[tauri::command(async)]
pub fn office_apps_available(app: AppHandle) -> Result<Vec<OfficeAppTool>, IpcError> {
    Ok(OfficeAppTool::ALL.into_iter().filter(|t| office_app_dir(&app, *t).is_some()).collect())
}

fn unpack_wasm(packed: &Path) -> std::io::Result<Vec<u8>> {
    let mut out = Vec::new();
    brotli::BrotliDecompress(&mut std::io::BufReader::new(std::fs::File::open(packed)?), &mut out)?;
    Ok(out)
}

// ───────────────────────── 글꼴 ─────────────────────────
// 글꼴은 싣지 않는다(설치 파일 크기) — OS 에 깔린 것을 읽어 넘긴다.

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OfficeAppFont {
    id: usize,
    family: String,
    full_name: String,
    postscript_name: String,
    style: &'static str,
    /// 글꼴 모음(.ttc) 안의 번호.
    index: u32,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OfficeAppUiFont {
    id: usize,
    name: String,
    index: u32,
}

struct SystemFonts {
    files: Vec<PathBuf>,
    fonts: Vec<OfficeAppFont>,
    ui: Vec<OfficeAppUiFont>,
}

/// 도구의 화면 글꼴로 넘길 한글 글꼴, 앞에서부터. 하나도 없으면 한글이 네모로 나온다 — 그런 PC 는 다른 프로그램의 한글도 못 그린다.
const UI_FONT_FAMILIES: [&str; 14] = [
    "Malgun Gothic", "Apple SD Gothic Neo", "Noto Sans CJK KR", "Noto Sans KR", "Source Han Sans KR", "Source Han Sans K", "Pretendard",
    "NanumGothic", "Nanum Gothic", "NanumBarunGothic", "UnDotum", "Baekmuk Dotum", "Gulim", "Droid Sans Fallback",
];

fn font_style(face: &fontdb::FaceInfo) -> &'static str {
    match (face.weight.0 >= 600, face.style != fontdb::Style::Normal) {
        (false, false) => "Regular",
        (true, false) => "Bold",
        (false, true) => "Italic",
        (true, true) => "Bold Italic",
    }
}

fn read_system_fonts(db: &fontdb::Database) -> SystemFonts {
    let mut out = SystemFonts { files: Vec::new(), fonts: Vec::new(), ui: Vec::new() };
    let mut file_ids: HashMap<PathBuf, usize> = HashMap::new();
    for face in db.faces() {
        let fontdb::Source::File(path) = &face.source else { continue };
        let id = *file_ids.entry(path.clone()).or_insert_with(|| {
            out.files.push(path.clone());
            out.files.len() - 1
        });
        let style = font_style(face);
        // 한 글꼴에 이름이 여럿이다("Malgun Gothic" · "맑은 고딕") — 문서는 어느 쪽으로도 부르므로 이름마다 한 줄씩 준다.
        let mut seen = Vec::new();
        for (family, _) in &face.families {
            if seen.contains(&family) {
                continue;
            }
            seen.push(family);
            out.fonts.push(OfficeAppFont {
                id,
                family: family.clone(),
                full_name: if style == "Regular" { family.clone() } else { format!("{family} {style}") },
                postscript_name: face.post_script_name.clone(),
                style,
                index: face.index,
            });
        }
    }
    out.ui = pick_ui_fonts(&out.fonts);
    out
}

fn pick_ui_fonts(fonts: &[OfficeAppFont]) -> Vec<OfficeAppUiFont> {
    for family in UI_FONT_FAMILIES {
        let picked: Vec<_> = ["Regular", "Bold"]
            .into_iter()
            .filter_map(|style| fonts.iter().find(|f| f.family == family && f.style == style))
            .map(|f| OfficeAppUiFont { id: f.id, name: f.full_name.clone(), index: f.index })
            .collect();
        if !picked.is_empty() {
            return picked;
        }
    }
    Vec::new()
}

/// 처음 부를 때 한 번 훑는다(수백 개, 1초 안쪽) — 앱이 켜져 있는 동안 새로 깐 글꼴은 다시 켜야 보인다.
fn system_fonts() -> &'static SystemFonts {
    static FONTS: OnceLock<SystemFonts> = OnceLock::new();
    FONTS.get_or_init(|| {
        let mut db = fontdb::Database::new();
        db.load_system_fonts();
        read_system_fonts(&db)
    })
}

// ───────────────────────── 창 장부 ─────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
struct OpenFile {
    path: PathBuf,
    /// 마지막으로 읽거나 쓴 때의 stamp — 디스크가 이것과 다르면 덮어쓰지 않는다.
    stamp: String,
    /// 디스크의 내용이 이 도구가 쓴 것인가 — 아니면 덮어쓰기 전에 잃는 것을 견준다.
    written_by_tool: bool,
}

struct OfficeAppWindow {
    tool: OfficeAppTool,
    dark: bool,
    /// 이 창에 띄운 문서. 새 문서면 None.
    document: Option<PathBuf>,
    /// 도구가 부르는 문서 이름 → 실제 파일. 저장이 올 때 이 이름으로만 찾는다.
    files: HashMap<String, OpenFile>,
    dirty: bool,
    /// 닫기 확인 · 파일 대화상자가 떠 있다 — 겹쳐 띄우지 않는다.
    asking: bool,
    focused_at: u64,
}

static WINDOWS: LazyLock<Mutex<HashMap<String, OfficeAppWindow>>> = LazyLock::new(Default::default);
static COUNTER: AtomicU64 = AtomicU64::new(1);

fn windows() -> MutexGuard<'static, HashMap<String, OfficeAppWindow>> {
    WINDOWS.lock().unwrap_or_else(|e| e.into_inner())
}

fn not_an_office_window() -> IpcError {
    IpcError::new(ErrorCode::PermissionDenied, text::office_app_window_only())
}

fn with_window<T>(label: &str, f: impl FnOnce(&mut OfficeAppWindow) -> T) -> Result<T, IpcError> {
    windows().get_mut(label).map(f).ok_or_else(not_an_office_window)
}

pub(crate) fn is_office_app_window_label(label: &str) -> bool {
    label.starts_with(OFFICE_APP_LABEL_PREFIX)
}

/// 커맨드 가드(lib.rs) — 오피스 창은 허용 목록만 부른다. 다른 창은 여기서 막지 않는다(그 창들이 이 커맨드를 부르면 장부에 없어 거절된다).
pub(crate) fn office_app_window_may_call(label: &str, command: &str) -> bool {
    !is_office_app_window_label(label) || OFFICE_APP_WINDOW_COMMANDS.contains(&command)
}

fn file_name_of(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

fn window_title(tool: OfficeAppTool, document: Option<&Path>, dirty: bool) -> String {
    let mark = if dirty { "● " } else { "" };
    match document {
        Some(path) => format!("{mark}{} — {}", file_name_of(path), tool.display_name()),
        None => format!("{mark}{}", tool.display_name()),
    }
}

fn refresh_title(app: &AppHandle, label: &str) {
    let Some(title) = windows().get(label).map(|w| window_title(w.tool, w.document.as_deref(), w.dirty)) else { return };
    if let Some(window) = app.get_webview_window(label) {
        if let Err(e) = window.set_title(&title) {
            log::warn!("[office-app] could not set the title of {label}: {e}");
        }
    }
}

/// 저장 안 한 문서가 있는 오피스 창의 이름들 — 앱을 닫거나 업데이트하기 전에 묻는다.
pub(crate) fn office_app_unsaved_names() -> Vec<String> {
    windows().values().filter(|w| w.dirty).map(|w| w.document.as_deref().map_or_else(|| w.tool.display_name().to_string(), file_name_of)).collect()
}

#[tauri::command(async)]
pub fn office_app_unsaved() -> Result<Vec<String>, IpcError> {
    Ok(office_app_unsaved_names())
}

pub(crate) fn office_app_window_focused(label: &str) {
    if let Some(w) = windows().get_mut(label) {
        w.focused_at = COUNTER.fetch_add(1, Ordering::Relaxed);
    }
}

pub(crate) fn office_app_window_destroyed(label: &str) {
    windows().remove(label);
}

/// 닫기 요청 — 저장 안 한 것이 있으면 닫기를 막고 묻는다(true = 막아라).
pub(crate) fn office_app_close_requested(window: &tauri::Window) -> bool {
    let label = window.label().to_string();
    let message = {
        let mut all = windows();
        let Some(w) = all.get_mut(&label).filter(|w| w.dirty) else { return false };
        if std::mem::replace(&mut w.asking, true) {
            return true;
        }
        text::office_app_close_unsaved(&w.document.as_deref().map_or_else(|| w.tool.display_name().to_string(), file_name_of))
    };
    let target = window.clone();
    window
        .app_handle()
        .dialog()
        .message(message)
        .title(text::office_app_close_title())
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::OkCancelCustom(text::office_app_close_discard().into(), text::office_app_close_cancel().into()))
        .parent(window)
        .show(move |discard| {
            if let Some(w) = windows().get_mut(&label) {
                w.asking = false;
            }
            if discard {
                if let Err(e) = target.destroy() {
                    log::error!("[office-app] could not close {label}: {e}");
                }
            }
        });
    true
}

// ───────────────────────── 창 열기 ─────────────────────────

/// 열 수 있는 문서인가 — 링크는 거절한다. 저장이 링크 대상을 덮어쓰거나 링크를 파일로 바꿔 버린다(Figvisor 와 같은 가드).
fn check_document(tool: OfficeAppTool, path: &Path) -> Result<(), IpcError> {
    let shown = path.display();
    if !lower_ext(path).is_some_and(|e| tool.document_extensions().contains(&e.as_str())) {
        return Err(IpcError::new(ErrorCode::Unsupported, text::office_app_not_a_document(tool.display_name(), &shown)));
    }
    let meta = std::fs::symlink_metadata(path).map_err(|_| IpcError::new(ErrorCode::NotFound, text_files::file_not_found()))?;
    if meta.file_type().is_symlink() {
        return Err(IpcError::new(ErrorCode::Io, text_office::office_symlink_rejected()));
    }
    if !meta.is_file() {
        return Err(IpcError::new(ErrorCode::Io, text_files::not_a_file()));
    }
    if meta.len() > OFFICE_FILE_MAX {
        return Err(IpcError::new(ErrorCode::Io, text_office::office_file_too_large_100mb()));
    }
    Ok(())
}

fn focus_label(app: &AppHandle, label: &str) -> bool {
    let Some(window) = app.get_webview_window(label) else { return false };
    crate::focus_window(&window);
    true
}

/// `document` 를 띄운 창이 이미 있으면 그 창을 앞으로 — 같은 파일을 두 창에서 고치면 나중 저장이 앞 편집을 덮는다.
fn focus_window_of(app: &AppHandle, document: &Path) -> bool {
    let label = windows().iter().find(|(_, w)| w.document.as_deref() == Some(document)).map(|(l, _)| l.clone());
    label.is_some_and(|l| focus_label(app, &l))
}

fn open_window(app: &AppHandle, tool: OfficeAppTool, dark: bool, document: Option<PathBuf>) -> Result<(), IpcError> {
    if office_app_dir(app, tool).is_none() {
        return Err(IpcError::new(ErrorCode::ToolNotFound, text::office_app_missing(tool.display_name())));
    }
    let window_failed = |e: &dyn std::fmt::Display| IpcError::new(ErrorCode::Io, text::office_app_window_failed(tool.display_name(), e));
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let label = format!("{OFFICE_APP_LABEL_PREFIX}{}-{n}", tool.id());
    let url = tauri::Url::parse(&format!("{OFFICE_APP_SCHEME}://localhost/{}/index.html", tool.id())).map_err(|e| window_failed(&e))?;
    let title = window_title(tool, document.as_deref(), false);
    // 페이지가 뜨자마자 boot 를 부른다 — 장부가 창보다 먼저 있어야 한다.
    windows().insert(label.clone(), OfficeAppWindow { tool, dark, document, files: HashMap::new(), dirty: false, asking: false, focused_at: n });

    // 다른 보조 창과 같은 방법: async 커맨드에서 메인 스레드로 보내 만들고, 만들어졌는지까지 기다린다.
    let (tx, rx) = std::sync::mpsc::channel::<Result<(), String>>();
    let (builder_app, builder_label) = (app.clone(), label.clone());
    let sent = app.run_on_main_thread(move || {
        let background = if dark { tauri::window::Color(38, 38, 38, 255) } else { tauri::window::Color(243, 243, 243, 255) };
        let built = WebviewWindowBuilder::new(&builder_app, &builder_label, WebviewUrl::CustomProtocol(url))
            .title(title)
            .inner_size(1360.0, 880.0)
            .min_inner_size(720.0, 480.0)
            .center()
            .background_color(background)
            .on_navigation(is_office_app_url)
            // 리본의 [붙여넣기] 단추 — 웹뷰가 허락 창을 띄우지 않게. 읽은 것은 밖으로 못 나간다(CSP 가 네트워크를 막는다).
            .enable_clipboard_access()
            .on_new_window(|_, _| tauri::webview::NewWindowResponse::Deny)
            .gpv_webview_env()
            .build();
        // 받는 쪽이 먼저 떠났으면 답할 곳이 없다 — 아래에서 창 실패로 처리된다.
        let _ = tx.send(built.map(drop).map_err(|e| e.to_string()));
    });
    let result = sent
        .map_err(|e| window_failed(&e))
        .and_then(|()| rx.recv().map_err(|e| window_failed(&e))?.map_err(|e| window_failed(&e)));
    if result.is_err() {
        windows().remove(&label);
    }
    result
}

/// 이 창은 자기 페이지에서 벗어나지 않는다. Windows 는 커스텀 스킴을 `http://<스킴>.localhost` 로 연다.
fn is_office_app_url(url: &tauri::Url) -> bool {
    url.scheme() == OFFICE_APP_SCHEME || (matches!(url.scheme(), "http" | "https") && url.host_str() == Some(&format!("{OFFICE_APP_SCHEME}.localhost")))
}

fn open_document(app: &AppHandle, tool: OfficeAppTool, dark: bool, path: PathBuf) -> Result<(), IpcError> {
    check_document(tool, &path)?;
    if focus_window_of(app, &path) {
        return Ok(());
    }
    open_window(app, tool, dark, Some(path))
}

/// 기능 모음 타일 — 그 도구의 창이 있으면 마지막으로 본 것을 앞으로, 없으면 새로 연다.
#[tauri::command(async)]
pub async fn office_app_launch(app: AppHandle, tool: OfficeAppTool, dark: bool) -> Result<(), IpcError> {
    let last = windows().iter().filter(|(_, w)| w.tool == tool).max_by_key(|(_, w)| w.focused_at).map(|(l, _)| l.clone());
    if last.is_some_and(|l| focus_label(&app, &l)) {
        return Ok(());
    }
    open_window(&app, tool, dark, None)
}

/// 프로젝트 안의 문서를 도구로 연다.
#[tauri::command(async)]
pub async fn office_app_open_project_file(
    app: AppHandle,
    state: State<'_, AppState>,
    tool: OfficeAppTool,
    dark: bool,
    project_id: String,
    rel_path: String,
) -> Result<(), IpcError> {
    let repo = project_path(&state, &project_id)?;
    let target = resolve_in_repo(&repo, &rel_path)?;
    open_document(&app, tool, dark, target)
}

// ───────────────────────── 창이 부르는 커맨드 ─────────────────────────

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OfficeAppBoot {
    tool: OfficeAppTool,
    app: &'static str,
    lang: &'static str,
    theme: &'static str,
    /// 열 문서의 파일 이름. 새 문서면 None.
    document: Option<String>,
    fonts: &'static [OfficeAppFont],
    ui_fonts: &'static [OfficeAppUiFont],
    text: text::OfficeAppPageText,
}

#[tauri::command(async)]
pub fn office_app_boot(webview: tauri::Webview) -> Result<OfficeAppBoot, IpcError> {
    let fonts = system_fonts();
    with_window(webview.label(), |w| OfficeAppBoot {
        tool: w.tool,
        app: w.tool.upstream_id(),
        lang: i18n::lang().code(),
        theme: if w.dark { "dark" } else { "light" },
        document: w.document.as_deref().map(file_name_of),
        fonts: &fonts.fonts,
        ui_fonts: &fonts.ui,
        text: text::office_app_page_text(w.tool.display_name()),
    })
}

fn read_with_stamp(path: &Path) -> Result<(Vec<u8>, String), IpcError> {
    let fail = |e: std::io::Error| IpcError::new(ErrorCode::Io, text_files::file_read_failed(e));
    let stamp = |p: &Path| std::fs::metadata(p).map(|m| stamp_of(&m)).map_err(fail);
    let before = stamp(path)?;
    let bytes = std::fs::read(path).map_err(fail)?;
    // 읽는 사이에 바뀌었으면 반쪽 내용일 수 있다.
    match before.filter(|b| stamp(path).is_ok_and(|after| after.as_deref() == Some(b.as_str()))) {
        Some(stamp) => Ok((bytes, stamp)),
        None => Err(IpcError::new(ErrorCode::Conflict, text_office::office_save_conflict(path.display()))),
    }
}

#[tauri::command(async)]
pub fn office_app_read_document(webview: tauri::Webview) -> Result<tauri::ipc::Response, IpcError> {
    let label = webview.label();
    let (tool, path) = with_window(label, |w| w.document.clone().map(|d| (w.tool, d)))?
        .ok_or_else(|| IpcError::new(ErrorCode::NotFound, text_files::file_not_found()))?;
    check_document(tool, &path)?;
    let (bytes, stamp) = read_with_stamp(&path)?;
    with_window(label, |w| w.files.insert(file_name_of(&path), OpenFile { path, stamp, written_by_tool: false }))?;
    Ok(tauri::ipc::Response::new(bytes))
}

#[derive(Debug, PartialEq, Eq)]
enum SaveTarget {
    Overwrite(OpenFile),
    Ask,
}

/// 저장할 곳. **도구가 이름으로만 말하므로 이 창이 연(또는 사용자가 고른) 그 이름의 파일일 때만 묻지 않고 덮어쓴다.** 나머지는 전부 묻는다.
fn save_target(files: &HashMap<String, OpenFile>, name: &str, save_as: bool, export: bool) -> SaveTarget {
    match files.get(name) {
        Some(file) if !save_as && !export => SaveTarget::Overwrite(file.clone()),
        _ => SaveTarget::Ask,
    }
}

/// 도구가 준 이름 → 대화상자에 미리 채울 파일 이름. 경로 구분자와 Windows 금지 문자는 `_` 로.
fn suggested_file_name(name: &str) -> Result<String, IpcError> {
    let clean: String = name.chars().map(|c| if c.is_control() || r#"/\:*?"<>|"#.contains(c) { '_' } else { c }).take(200).collect();
    let clean = clean.trim().trim_start_matches('.').to_string();
    match lower_ext(Path::new(&clean)) {
        Some(ext) if is_writable_extension(&ext) => Ok(clean),
        _ => Err(IpcError::new(ErrorCode::Unsupported, text::office_app_extension_rejected(&clean))),
    }
}

/// 사용자가 고른 경로의 확장자를 내용과 맞춘다. 확장자를 지웠으면 붙이고, 다른 것으로 바꿨으면 거절한다 — xlsx 내용이 `.csv` 로 저장되면
/// 어느 프로그램에서도 안 열린다.
fn with_expected_extension(picked: PathBuf, expected: &str) -> Result<PathBuf, IpcError> {
    match lower_ext(&picked) {
        Some(ext) if ext == expected => Ok(picked),
        None => {
            let named = picked.with_file_name(format!("{}.{expected}", file_name_of(&picked)));
            // 대화상자는 확장자 없는 이름으로 덮어쓰기를 확인했다 — 붙인 이름의 파일이 이미 있으면 묻지 않은 덮어쓰기가 된다.
            if std::fs::symlink_metadata(&named).is_ok() {
                return Err(IpcError::new(ErrorCode::AlreadyExists, text::office_app_already_exists(named.display())));
            }
            Ok(named)
        }
        Some(_) => Err(IpcError::new(ErrorCode::Unsupported, text::office_app_extension_mismatch(expected))),
    }
}

/// 사용자가 고른 곳에 쓰고 새 stamp 를 돌려준다. 이미 있는 파일(대화상자가 덮어쓰기를 확인했다)은 백업을 남기는 교체로 간다.
fn write_picked(target: &Path, backup_dir: &Path, bytes: Vec<u8>) -> Result<String, IpcError> {
    let fail = |e: std::io::Error| IpcError::new(ErrorCode::Io, text_office::office_save_write_failed(target.display(), e));
    if let Ok(meta) = std::fs::symlink_metadata(target) {
        let stamp = stamp_of(&meta).ok_or_else(|| IpcError::new(ErrorCode::Io, text_files::not_a_file()))?;
        return office_app_replace_file(target, backup_dir, &stamp, bytes);
    }
    let tmp = target.with_file_name(format!(".{}.gpv-tmp-{}", file_name_of(target), uuid::Uuid::new_v4().simple()));
    let write = || -> std::io::Result<()> {
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        f.write_all(&bytes)?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, target)
    };
    if let Err(e) = write() {
        // 만들지도 못했으면 지울 것이 없다(NotFound) — 원래 오류를 돌려준다.
        let _ = std::fs::remove_file(&tmp);
        return Err(fail(e));
    }
    std::fs::metadata(target).map_err(fail).and_then(|m| stamp_of(&m).ok_or_else(|| IpcError::new(ErrorCode::Io, text_files::not_a_file())))
}

/// 대화상자가 떠 있는 동안 같은 창이 또 띄우지 못하게 한다.
struct AskingGuard(String);

impl AskingGuard {
    fn take(label: &str) -> Result<Self, IpcError> {
        if with_window(label, |w| std::mem::replace(&mut w.asking, true))? {
            return Err(IpcError::new(ErrorCode::Busy, text::office_app_dialog_busy()));
        }
        Ok(Self(label.to_string()))
    }
}

impl Drop for AskingGuard {
    fn drop(&mut self) {
        if let Some(w) = windows().get_mut(&self.0) {
            w.asking = false;
        }
    }
}

fn save_header(request: &tauri::ipc::Request<'_>, name: &str) -> Option<String> {
    request.headers().get(name)?.to_str().ok().map(str::to_string)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LossAnswer {
    SaveAs,
    Overwrite,
    Cancel,
}

/// 덮어쓰면 원본에서 사라질 것을 보여 주고 묻는다. 창을 닫거나 Esc 면 취소다 — 원본은 그대로다.
async fn ask_about_losses(webview: &tauri::Webview, label: &str, path: &Path, losses: &[OfficeFeatureLoss]) -> Result<LossAnswer, IpcError> {
    let _asking = AskingGuard::take(label)?;
    let (save_as, overwrite, cancel) = (text::office_app_loss_save_as(), text::office_app_loss_overwrite(), text::office_app_close_cancel());
    let (tx, rx) = tokio::sync::oneshot::channel();
    webview
        .app_handle()
        .dialog()
        .message(text::office_app_loss_message(&file_name_of(path), losses))
        .title(text::office_app_loss_title())
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::YesNoCancelCustom(save_as.into(), overwrite.into(), cancel.into()))
        .parent(&webview.window())
        .show_with_result(move |answer| {
            // 창이 닫혀 받는 쪽이 사라졌으면 답할 곳도 없다.
            let _ = tx.send(answer);
        });
    let answer = rx.await.map_err(|_| IpcError::new(ErrorCode::Io, text_files::file_dialog_no_response()))?;
    Ok(loss_answer(&answer, save_as, overwrite))
}

/// 모르는 답은 취소로 — 덮어쓰기는 그 단추를 눌렀을 때만이다.
fn loss_answer(answer: &MessageDialogResult, save_as: &str, overwrite: &str) -> LossAnswer {
    match answer {
        MessageDialogResult::Custom(pressed) if pressed == overwrite => LossAnswer::Overwrite,
        MessageDialogResult::Custom(pressed) if pressed == save_as => LossAnswer::SaveAs,
        _ => LossAnswer::Cancel,
    }
}

/// 본문 = 파일 바이트, 헤더 `gpv-name`(%인코딩) · `gpv-save-as` · `gpv-export`. 저장했으면 true, 사용자가 대화상자를 취소했으면 false.
#[tauri::command(async)]
pub async fn office_app_save(webview: tauri::Webview, request: tauri::ipc::Request<'_>) -> Result<bool, IpcError> {
    let mut bytes = request_body_bytes(request.body()).ok_or_else(|| IpcError::new(ErrorCode::Io, text_files::raw_body_required()))?;
    let raw_name = save_header(&request, "gpv-name").unwrap_or_default();
    let name = percent_encoding::percent_decode_str(&raw_name).decode_utf8_lossy().into_owned();
    let flag = |h: &str| save_header(&request, h).as_deref() == Some("true");
    let (save_as, export) = (flag("gpv-save-as"), flag("gpv-export"));
    if bytes.is_empty() {
        // 도구가 실패한 저장을 빈 바이트로 보냈다 — 원본을 0바이트로 만들지 않는다.
        return Err(IpcError::new(ErrorCode::Io, text::office_app_empty_save()));
    }
    if is_ooxml_zip(&bytes) {
        bytes = blocking(move || match office_malformed_part(&bytes) {
            Some(part) => {
                log::error!("[office-app] refused a damaged file from the tool: {part}");
                Err(IpcError::new(ErrorCode::Io, text::office_app_malformed_save(&part)))
            }
            None => Ok(bytes),
        })
        .await?;
    }
    let label = webview.label().to_string();
    let app = webview.app_handle().clone();
    let backup_dir = office_backup_dir(&app)?;
    let (tool, folder, target) = with_window(&label, |w| {
        (w.tool, w.document.as_deref().and_then(Path::parent).map(Path::to_path_buf), save_target(&w.files, &name, save_as, export))
    })?;

    let target = match target {
        SaveTarget::Overwrite(file) if !file.written_by_tool && is_ooxml_zip(&bytes) => {
            let original = file.path.clone();
            let (bytes_back, losses) = blocking(move || {
                // 원본을 못 읽으면 아래 덮어쓰기의 stamp 검사가 이유를 알린다 — 여기서는 견줄 것이 없을 뿐이다.
                let losses = std::fs::read(&original).ok().and_then(|before| office_rewrite_losses(&before, &bytes));
                if losses.is_none() {
                    log::warn!("[office-app] could not compare {} with its new version", original.display());
                }
                Ok((bytes, losses.unwrap_or_default()))
            })
            .await?;
            bytes = bytes_back;
            match if losses.is_empty() { LossAnswer::Overwrite } else { ask_about_losses(&webview, &label, &file.path, &losses).await? } {
                LossAnswer::Overwrite => SaveTarget::Overwrite(file),
                LossAnswer::SaveAs => SaveTarget::Ask,
                LossAnswer::Cancel => return Ok(false),
            }
        }
        target => target,
    };

    let (path, stamp) = match target {
        SaveTarget::Overwrite(file) => {
            let path = file.path.clone();
            let stamp = blocking(move || {
                office_app_replace_file(&file.path, &backup_dir, &file.stamp, bytes).map_err(|e| match e.code {
                    // 뷰어의 문구("새로 고친 뒤 다시 저장")는 이 창에서 할 수 없는 일이다
                    ErrorCode::Conflict => IpcError::new(ErrorCode::Conflict, text::office_app_changed_outside(file.path.display())),
                    _ => e,
                })
            })
            .await?;
            (path, stamp)
        }
        SaveTarget::Ask => {
            let suggested = suggested_file_name(&name)?;
            let ext = lower_ext(Path::new(&suggested)).unwrap_or_default();
            let _asking = AskingGuard::take(&label)?;
            let (tx, rx) = tokio::sync::oneshot::channel();
            let mut dialog = app.dialog().file().set_parent(&webview.window()).set_title(text::office_app_save_title(tool.display_name())).set_file_name(&suggested).add_filter(ext.to_uppercase(), &[&ext]);
            if let Some(folder) = folder {
                dialog = dialog.set_directory(folder);
            }
            dialog.save_file(move |picked| {
                // 창이 닫혀 받는 쪽이 사라졌으면 쓸 곳도 없다.
                let _ = tx.send(picked);
            });
            let Some(picked) = rx.await.map_err(|_| IpcError::new(ErrorCode::Io, text_files::file_dialog_no_response()))? else {
                return Ok(false);
            };
            let picked = picked.into_path().map_err(|e| IpcError::new(ErrorCode::Io, text_files::file_path_read_failed(e)))?;
            let path = with_expected_extension(picked, &ext)?;
            if windows().iter().any(|(l, w)| *l != label && w.document.as_deref() == Some(path.as_path())) {
                return Err(IpcError::new(ErrorCode::Busy, text::office_app_open_elsewhere(path.display())));
            }
            let write_to = path.clone();
            let stamp = blocking(move || write_picked(&write_to, &backup_dir, bytes)).await?;
            (path, stamp)
        }
    };
    log::info!("[office-app] saved {} (save_as={save_as}, export={export})", path.display());
    if !export {
        with_window(&label, |w| {
            w.document = Some(path.clone());
            w.files.insert(name, OpenFile { path, stamp, written_by_tool: true });
        })?;
        refresh_title(&app, &label);
    }
    Ok(true)
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T, IpcError> + Send + 'static) -> Result<T, IpcError> {
    tauri::async_runtime::spawn_blocking(f).await.map_err(|e| IpcError::new(ErrorCode::Io, text_office::office_save_task_failed(e)))?
}

#[tauri::command(async)]
pub fn office_app_set_dirty(webview: tauri::Webview, dirty: bool) -> Result<(), IpcError> {
    with_window(webview.label(), |w| w.dirty = dirty)?;
    refresh_title(webview.app_handle(), webview.label());
    Ok(())
}

/// 도구가 이 창의 문서를 다른 것(새 문서 · 견본)으로 갈아 끼웠다. 옛 문서와의 끈을 끊는다 — 안 끊으면 제목이 옛 이름으로 남고, 그 파일을 다시 열 때
/// 그것이 없는 이 창이 앞으로 온다. 이름표도 비운다: 새 문서의 첫 저장은 늘 묻는다.
#[tauri::command(async)]
pub fn office_app_document_replaced(webview: tauri::Webview) -> Result<(), IpcError> {
    with_window(webview.label(), |w| {
        w.document = None;
        w.files.clear();
    })?;
    refresh_title(webview.app_handle(), webview.label());
    Ok(())
}

/// 도구의 [열기]. 이 창이 아직 빈 새 문서면 여기서 연다(파일 이름을 돌려준다 — 페이지가 이어서 `office_app_read_document` 를 부른다).
/// 아니면 새 창으로 열고 None.
#[tauri::command(async)]
pub async fn office_app_pick(webview: tauri::Webview) -> Result<Option<String>, IpcError> {
    let label = webview.label().to_string();
    let app = webview.app_handle().clone();
    let (tool, dark, folder) = with_window(&label, |w| (w.tool, w.dark, w.document.as_deref().and_then(Path::parent).map(Path::to_path_buf)))?;
    let picked = {
        let _asking = AskingGuard::take(&label)?;
        let (tx, rx) = tokio::sync::oneshot::channel();
        let mut dialog = app.dialog().file().set_parent(&webview.window()).set_title(text::office_app_open_title(tool.display_name())).add_filter(text::office_app_open_filter(), tool.document_extensions());
        if let Some(folder) = folder {
            dialog = dialog.set_directory(folder);
        }
        dialog.pick_file(move |picked| {
            // 창이 닫혀 받는 쪽이 사라졌으면 열 곳도 없다.
            let _ = tx.send(picked);
        });
        rx.await.map_err(|_| IpcError::new(ErrorCode::Io, text_files::file_dialog_no_response()))?
    };
    let Some(picked) = picked else { return Ok(None) };
    let path = picked.into_path().map_err(|e| IpcError::new(ErrorCode::Io, text_files::file_path_read_failed(e)))?;
    check_document(tool, &path)?;
    if focus_window_of(&app, &path) {
        return Ok(None);
    }
    let here = with_window(&label, |w| {
        let blank = w.document.is_none() && !w.dirty;
        if blank {
            w.document = Some(path.clone());
        }
        blank
    })?;
    if here {
        refresh_title(&app, &label);
        return Ok(Some(file_name_of(&path)));
    }
    open_window(&app, tool, dark, Some(path))?;
    Ok(None)
}

/// 창에 끌어다 놓은 문서 — 도구에 넘기지 않고 [열기]처럼 새 창으로 연다(놓은 바이트에는 경로가 없어 저장할 곳을 잃는다).
pub(crate) fn office_app_files_dropped(app: &AppHandle, label: &str, paths: &[PathBuf]) {
    let Some((tool, dark)) = windows().get(label).map(|w| (w.tool, w.dark)) else { return };
    for path in paths.iter().filter(|p| check_document(tool, p).is_ok()).take(10) {
        let (app, path) = (app.clone(), path.clone());
        // 이 훅은 메인 이벤트 루프다 — 창 만들기는 그 루프를 기다리므로 다른 스레드에서 한다.
        tauri::async_runtime::spawn_blocking(move || {
            if let Err(e) = open_document(&app, tool, dark, path) {
                log::error!("[office-app] could not open a dropped file: {}", e.message);
            }
        });
    }
}

#[tauri::command(async)]
pub fn office_app_open_link(webview: tauri::Webview, url: String) -> Result<(), IpcError> {
    with_window(webview.label(), |_| ())?;
    super::open_external_url(url)
}

#[tauri::command(async)]
pub fn office_app_set_fullscreen(webview: tauri::Webview, fullscreen: bool) -> Result<(), IpcError> {
    with_window(webview.label(), |_| ())?;
    webview.window().set_fullscreen(fullscreen).map_err(|e| IpcError::new(ErrorCode::Io, text::office_app_fullscreen_failed(e)))
}

// ───────────────────────── 스킴 ─────────────────────────

enum OfficeAppAsset {
    Bytes(&'static str, &'static [u8]),
    File(&'static str, PathBuf),
    Wasm(PathBuf),
}

/// 주소의 경로 → 줄 것. 이름은 전부 여기 적힌 것뿐이다 — 주소의 글자를 파일 경로에 붙이지 않는다.
fn office_app_asset(path: &str, dir: impl Fn(OfficeAppTool) -> Option<PathBuf>, font_file: impl Fn(usize) -> Option<PathBuf>) -> Option<OfficeAppAsset> {
    use OfficeAppAsset::{Bytes, File, Wasm};
    let mut parts = path.strip_prefix('/')?.split('/');
    let (first, second) = (parts.next()?, parts.next()?);
    if parts.next().is_some() {
        return None;
    }
    match (first, second) {
        ("page", "host.js") => Some(Bytes("text/javascript; charset=utf-8", include_bytes!("../../office-page/host.js"))),
        ("page", "host.css") => Some(Bytes("text/css; charset=utf-8", include_bytes!("../../office-page/host.css"))),
        ("fonts", id) => font_file(id.parse().ok()?).map(|p| File("application/octet-stream", p)),
        (tool, file) => {
            let tool = OfficeAppTool::ALL.into_iter().find(|t| t.id() == tool)?;
            match file {
                "index.html" => Some(Bytes("text/html; charset=utf-8", include_bytes!("../../office-page/index.html"))),
                "app.js" => dir(tool).map(|d| File("text/javascript; charset=utf-8", d.join("app.js"))),
                "app.wasm" => dir(tool).map(|d| Wasm(d.join("app.wasm.br"))),
                // 크레이트의 inline_js 조각(build.mjs flattenSnippets) — 번호만 받아 이름을 새로 만든다
                _ => {
                    let n: u8 = file.strip_prefix("snippet-")?.strip_suffix(".js")?.parse().ok()?;
                    dir(tool).map(|d| File("text/javascript; charset=utf-8", d.join(format!("snippet-{n}.js"))))
                }
            }
        }
    }
}

fn office_app_response(status: StatusCode, content_type: &'static str, body: Vec<u8>) -> Response<Vec<u8>> {
    let mut r = Response::new(body);
    *r.status_mut() = status;
    let h = r.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    h.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static(OFFICE_APP_CSP));
    h.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    // 앱을 업데이트해도 주소는 그대로다 — 웹뷰가 옛 판을 들고 있지 않게.
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

/// `Builder::register_asynchronous_uri_scheme_protocol` 에 넘기는 처리기. Windows 는 이것을 UI 스레드에서 부른다 — 디스크 · 압축 풀기는 곧바로
/// 다른 스레드로 넘긴다.
pub fn office_app_scheme_handler(ctx: UriSchemeContext<'_, Wry>, request: Request<Vec<u8>>, responder: UriSchemeResponder) {
    if !is_office_app_window_label(ctx.webview_label()) || request.method() != Method::GET {
        return responder.respond(office_app_response(StatusCode::FORBIDDEN, "text/plain", Vec::new()));
    }
    let app = ctx.app_handle().clone();
    let path = request.uri().path().to_string();
    tauri::async_runtime::spawn_blocking(move || {
        let asset = office_app_asset(&path, |t| office_app_dir(&app, t), |id| system_fonts().files.get(id).cloned());
        let read = match asset {
            None => return responder.respond(office_app_response(StatusCode::NOT_FOUND, "text/plain", Vec::new())),
            Some(OfficeAppAsset::Bytes(kind, bytes)) => Ok((kind, bytes.to_vec())),
            Some(OfficeAppAsset::File(kind, file)) => std::fs::read(file).map(|b| (kind, b)),
            Some(OfficeAppAsset::Wasm(file)) => unpack_wasm(&file).map(|b| ("application/wasm", b)),
        };
        responder.respond(match read {
            Ok((kind, bytes)) => office_app_response(StatusCode::OK, kind, bytes),
            Err(e) => {
                log::error!("[office-app] could not serve {path}: {e}");
                office_app_response(StatusCode::INTERNAL_SERVER_ERROR, "text/plain", Vec::new())
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open_file(path: &str) -> OpenFile {
        OpenFile { path: PathBuf::from(path), stamp: "1:2".into(), written_by_tool: false }
    }

    /// 이름만 보고 덮어쓰는 유일한 길 — 이 창이 연 그 이름의 파일, 그리고 보통 저장일 때뿐이다.
    #[test]
    fn save_overwrites_only_a_known_name_on_a_plain_save() {
        let files = HashMap::from([("a.xlsx".to_string(), open_file("/p/a.xlsx"))]);
        assert_eq!(save_target(&files, "a.xlsx", false, false), SaveTarget::Overwrite(open_file("/p/a.xlsx")));
        assert_eq!(save_target(&files, "a.xlsx", true, false), SaveTarget::Ask, "다른 이름으로 저장");
        assert_eq!(save_target(&files, "a.xlsx", false, true), SaveTarget::Ask, "내보내기");
        assert_eq!(save_target(&files, "A.xlsx", false, false), SaveTarget::Ask, "모르는 이름");
        assert_eq!(save_target(&HashMap::new(), "a.xlsx", false, false), SaveTarget::Ask);
    }

    /// 덮어쓰기는 그 단추를 눌렀을 때만 — Esc · 창 닫기 · 플랫폼이 준 모르는 답은 취소다.
    #[test]
    fn losing_content_needs_an_explicit_overwrite() {
        let pressed = |s: &str| MessageDialogResult::Custom(s.into());
        assert_eq!(loss_answer(&pressed("over"), "as", "over"), LossAnswer::Overwrite);
        assert_eq!(loss_answer(&pressed("as"), "as", "over"), LossAnswer::SaveAs);
        for other in [pressed("cancel"), MessageDialogResult::Cancel, MessageDialogResult::Ok, MessageDialogResult::Yes, MessageDialogResult::No] {
            assert_eq!(loss_answer(&other, "as", "over"), LossAnswer::Cancel, "{other:?}");
        }
    }

    #[test]
    fn suggested_name_has_no_path_and_a_known_extension() {
        assert_eq!(suggested_file_name("보고서 1.xlsx").unwrap(), "보고서 1.xlsx"); // i18n-ok: 테스트
        assert_eq!(suggested_file_name("../../etc/a.docx").unwrap(), "_.._etc_a.docx");
        assert_eq!(suggested_file_name("C:\\x\\b.pdf").unwrap(), "C__x_b.pdf");
        for bad in ["run.exe", "a.xlsx.lnk", "noext", "", ".xlsx", "a.bat"] {
            assert!(suggested_file_name(bad).is_err(), "{bad:?} 을 받아들였다");
        }
    }

    #[test]
    fn picked_path_keeps_the_extension_of_the_content() {
        let dir = tempfile::tempdir().unwrap();
        let at = |n: &str| dir.path().join(n);
        assert_eq!(with_expected_extension(at("a.XLSX"), "xlsx").unwrap(), at("a.XLSX"));
        assert_eq!(with_expected_extension(at("a"), "xlsx").unwrap(), at("a.xlsx"));
        assert!(with_expected_extension(at("a.csv"), "xlsx").is_err());
        std::fs::write(at("b.xlsx"), b"x").unwrap();
        assert_eq!(with_expected_extension(at("b"), "xlsx").unwrap_err().code, ErrorCode::AlreadyExists, "묻지 않은 덮어쓰기");
    }

    #[test]
    fn overwriting_leaves_a_backup_and_refuses_an_outside_change() {
        let dir = tempfile::tempdir().unwrap();
        let backups = dir.path().join("backups");
        let target = dir.path().join("a.docx");
        std::fs::write(&target, b"original").unwrap();
        let (bytes, stamp) = read_with_stamp(&target).unwrap();
        assert_eq!(bytes, b"original");

        let stamp2 = office_app_replace_file(&target, &backups, &stamp, b"edited".to_vec()).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"edited");
        let kept: Vec<_> = std::fs::read_dir(&backups).unwrap().flatten().map(|e| std::fs::read(e.path()).unwrap()).collect();
        assert_eq!(kept, vec![b"original".to_vec()]);

        // 밖에서 바뀌었다 — 옛 stamp 로는 덮어쓰지 못하고 그 내용이 남는다.
        std::fs::write(&target, b"changed outside!").unwrap();
        let err = office_app_replace_file(&target, &backups, &stamp2, b"mine".to_vec()).unwrap_err();
        assert_eq!(err.code, ErrorCode::Conflict);
        assert_eq!(std::fs::read(&target).unwrap(), b"changed outside!");
    }

    #[test]
    fn writing_a_picked_path_creates_or_replaces_with_backup() {
        let dir = tempfile::tempdir().unwrap();
        let backups = dir.path().join("backups");
        let target = dir.path().join("새 문서.pptx"); // i18n-ok: 테스트
        write_picked(&target, &backups, b"one".to_vec()).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"one");
        assert!(!backups.exists(), "새 파일에는 백업할 것이 없다");
        let other = dir.path().join("other.pdf");
        std::fs::write(&other, b"someone else's").unwrap();
        write_picked(&other, &backups, b"export".to_vec()).unwrap();
        assert_eq!(std::fs::read(&other).unwrap(), b"export");
        assert_eq!(std::fs::read_dir(&backups).unwrap().count(), 1);
        let left: Vec<_> = std::fs::read_dir(dir.path()).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.contains("gpv-tmp")).collect();
        assert!(left.is_empty(), "임시 파일이 남았다: {left:?}");
    }

    #[test]
    fn documents_are_checked_by_extension_kind_and_link() {
        let dir = tempfile::tempdir().unwrap();
        let doc = dir.path().join("a.XLSX");
        std::fs::write(&doc, b"x").unwrap();
        assert!(check_document(OfficeAppTool::Sheetvisor, &doc).is_ok());
        assert_eq!(check_document(OfficeAppTool::Wordvisor, &doc).unwrap_err().code, ErrorCode::Unsupported);
        assert_eq!(check_document(OfficeAppTool::Sheetvisor, &dir.path().join("none.xlsx")).unwrap_err().code, ErrorCode::NotFound);
        std::fs::create_dir(dir.path().join("d.xlsx")).unwrap();
        assert!(check_document(OfficeAppTool::Sheetvisor, &dir.path().join("d.xlsx")).is_err());
    }

    #[test]
    fn office_windows_call_only_their_own_commands() {
        assert!(office_app_window_may_call("office-app-sheetvisor-3", "office_app_save"));
        for command in ["term_write", "read_file", "office_app_launch", "office_app_open_project_file", "office_app_unsaved", "run_executable"] {
            assert!(!office_app_window_may_call("office-app-sheetvisor-3", command), "{command}");
            assert!(office_app_window_may_call("main", command));
        }
        // 등록되지 않은 이름이 목록에 있으면 창이 조용히 실패한다.
        let lib = include_str!("../lib.rs");
        for command in OFFICE_APP_WINDOW_COMMANDS {
            assert!(lib.contains(&format!("commands::{command},")), "{command} 가 generate_handler! 에 없다");
        }
    }

    /// 오피스 창에 닿는 capability 가 생기면 플러그인 커맨드(파일 대화상자 · 클립보드 · 이벤트)가 열린다.
    #[test]
    fn no_capability_reaches_the_office_windows() {
        for entry in std::fs::read_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("capabilities")).unwrap().flatten() {
            let json: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(entry.path()).unwrap()).unwrap();
            for key in ["windows", "webviews"] {
                for pattern in json[key].as_array().into_iter().flatten().filter_map(|p| p.as_str()) {
                    let stem = pattern.trim_end_matches('*');
                    assert!(!OFFICE_APP_LABEL_PREFIX.starts_with(stem) && !stem.starts_with(OFFICE_APP_LABEL_PREFIX), "{:?}: {pattern}", entry.path());
                }
            }
        }
    }

    #[test]
    fn assets_are_a_fixed_list() {
        let dir = |t: OfficeAppTool| Some(PathBuf::from("/apps").join(t.id()));
        let font = |id: usize| (id == 0).then(|| PathBuf::from("/fonts/a.ttf"));
        for ok in ["/page/host.js", "/page/host.css", "/sheetvisor/index.html", "/wordvisor/app.js", "/deckvisor/app.wasm", "/deckvisor/snippet-0.js", "/fonts/0"] {
            assert!(office_app_asset(ok, dir, font).is_some(), "{ok}");
        }
        for bad in ["/", "/sheetvisor", "/sheetvisor/", "/sheetvisor/../wordvisor/app.js", "/sheetvisor/..%2fx", "/page/index.html", "/fonts/1", "/fonts/-1", "/fonts/a", "/other/app.js", "/sheetvisor/manifest.json", "/sheetvisor/snippet-x.js", "/sheetvisor/snippet-0.js.map", "app.js"] {
            assert!(office_app_asset(bad, dir, font).is_none(), "{bad}");
        }
    }

    #[test]
    fn harness_serves_the_same_csp() {
        assert!(include_str!("../../../scripts/office-apps/harness.mjs").contains(OFFICE_APP_CSP), "harness.mjs 의 CSP 가 어긋났다");
    }

    #[test]
    fn navigation_stays_on_the_office_scheme() {
        let url = |u: &str| tauri::Url::parse(u).unwrap();
        assert!(is_office_app_url(&url("gpvoffice://localhost/sheetvisor/index.html")));
        assert!(is_office_app_url(&url("http://gpvoffice.localhost/sheetvisor/index.html")));
        for bad in ["https://example.com/", "http://localhost:39090/", "http://gpvoffice.localhost.evil.com/", "tauri://localhost/", "file:///c:/x"] {
            assert!(!is_office_app_url(&url(bad)), "{bad}");
        }
    }

    #[test]
    fn ui_fonts_prefer_a_known_korean_family_in_two_weights() {
        let font = |id, family: &str, style: &'static str| OfficeAppFont { id, family: family.into(), full_name: format!("{family} {style}"), postscript_name: String::new(), style, index: 0 };
        let fonts = [font(0, "Arial", "Regular"), font(1, "NanumGothic", "Regular"), font(2, "Malgun Gothic", "Bold"), font(3, "Malgun Gothic", "Regular")];
        assert_eq!(pick_ui_fonts(&fonts).iter().map(|f| f.id).collect::<Vec<_>>(), vec![3, 2]);
        assert!(pick_ui_fonts(&fonts[..1]).is_empty());
    }

    #[test]
    fn title_marks_unsaved_changes() {
        assert_eq!(window_title(OfficeAppTool::Sheetvisor, None, false), "Sheetvisor");
        assert_eq!(window_title(OfficeAppTool::Wordvisor, Some(Path::new("/x/a.docx")), true), "● a.docx — Wordvisor");
    }
}
