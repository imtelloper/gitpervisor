mod agent_chat;
mod agent_chat_assist;
mod agent_chat_edits;
mod claude_resume;
mod claude_sessions;
mod claude_term_model;
mod term_ssh;
mod claude_usage;
mod codex_sessions;
mod codex_usage;
mod code_map;
mod commands;
// 콘솔 창이 닫힐 때 쓰던 창 대신 다른 우리 창이 앞으로 나오는 것을 되돌린다
#[cfg(windows)]
mod console_close_focus;
mod db;
mod disk_scan;
mod error;
mod fetch_scheduler;
mod file_manager;
mod git;
mod health;
// UI 언어 — 설정 해석·OS 표시 언어 판정·사용자 노출 문구의 언어(DOCS/i18n-design.md).
mod i18n;
mod llm;
mod log_queue;
mod lsp;
mod mac_shell_launcher;
mod mcp;
mod mcp_terminal_tools;
mod mcp_pm_tools;
mod mcp_session_search_tool;
mod monitor;
mod notifications;
mod office;
mod pc_care;
mod proc_icons;
// 타이핑 경로 우선순위 — 비특권 우선순위 상향이 Windows에만 있다(모듈 머리 주석).
#[cfg(windows)]
mod process_priority;
// 원격 데스크톱 — 호스트 net 을 자식으로 띄우고 stdio 프레임으로 말한다(DOCS/remote-desktop-design.md §3.2).
mod remote_host_link;
// 원격 접속 긴급 끊기 전역 단축키(§5.4) — 릴리스 빌드에만 등록한다.
mod remote_host_panic_stop;
// macOS: 받기를 켤 때 앱이 직접 화면 기록 · 손쉬운 사용 허용 창을 띄운다(도우미가 청하면 OS 가 띄우지 않는다).
#[cfg(target_os = "macos")]
mod remote_host_permissions_macos;
// 뷰어 쪽 클립보드 텍스트 자동 동기화(§7.7) — 로컬 클립보드는 뷰어 창이 아니라 이 프로세스가 다룬다.
mod remote_viewer_clipboard;
// 뷰어 net 링크와, 뷰어 창이 부를 수 있는 커맨드를 좁히는 가드(§9.3).
mod remote_viewer_link;
// 뷰어 창의 화면 코덱 실패 · 초기화를 앱 로그 한 줄로(뷰어 창에는 로그 권한이 없다).
mod remote_viewer_screen_log;
// 뷰어 창의 스냅샷 파일 저장 — 저장 대화상자 · 쓰기는 이 프로세스가 한다(창에는 권한이 없다).
mod remote_viewer_snapshot;
// macOS: 뷰어 창이 앞에 있는 동안 단축키 없는 앱 메뉴 — ⌘Q 가 이 앱을 끄지 않고 원격 PC 로 가게(§7.2).
#[cfg(target_os = "macos")]
mod remote_viewer_menu;
// 뷰어 창이 앞에 있는 동안 물리 Win 키를 이 PC 의 셸이 아니라 원격 PC 로(§7.2 — Windows 만 구현).
mod remote_viewer_system_keys;
mod report;
mod session_search;
mod state;
mod stt;
mod ssh;
mod sysinfo_static;
mod text;
mod tools;
// Windows 업데이트 — 설치 프로그램이 떠진 뒤에만 앱을 내린다(DOCS/windows-silent-update-design.md §4.2).
mod update_apply;
// 권한 창 없는 업데이트 — 관리자 권한 도우미와 그것을 띄우는 예약 작업(같은 설계서 §5 · §6).
#[cfg(windows)]
mod update_elevated_helper;
#[cfg(windows)]
mod update_task;
// 원격 데스크톱의 권한 입력 중계를 띄우는 SYSTEM 예약 작업의 등록(DOCS/remote-desktop-design.md 부록 D-6).
#[cfg(windows)]
mod remote_input_task;
// 로그온 화면 원격 접속을 켜고 끄는 승격 단계와 GUI 커맨드(DOCS/remote-logon-screen-design.md §3.2 · §5).
mod remote_logon_access;
// 그 서비스의 임대(호스트 net 을 띄우기 전에 받기를 넘겨받는다)와 내리는 변경 전파(같은 설계서 §3.3 · §4.4).
mod remote_logon_lease;
mod watcher;
mod webview_guard;

use std::path::PathBuf;

use tauri::{Emitter, Manager, WebviewUrl, WebviewWindowBuilder};

use state::AppState;

/// 패닉이 나도 어딘가에 흔적을 남긴다 — 메인 스레드/스폰 스레드 어디서 패닉해도 크래시 로그가
/// 남도록 전역 패닉 훅을 건다. 로그 플러그인이 떠 있으면 거기에도, 항상 크래시 파일(append)에도
/// 패닉 메시지+위치+백트레이스를 기록한 뒤 기본 훅(stderr)을 호출한다.
static CRASH_LOG: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

fn install_panic_hook() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        use std::io::Write;
        let bt = std::backtrace::Backtrace::force_capture();
        let when = chrono::Local::now().to_rfc3339();
        let body = format!("\n===== PANIC @ {when} =====\n{info}\n--- backtrace ---\n{bt}\n");
        log::error!("패닉: {info}");
        let path = CRASH_LOG
            .get()
            .cloned()
            .unwrap_or_else(|| std::env::temp_dir().join("gitpervisor-crash.log"));
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
        {
            let _ = f.write_all(body.as_bytes());
        }
        // 위 log::error! 는 대기열에 넣기만 했다 — 기본 훅 뒤 abort 될 수 있으니 짧게 내려 보내고 간다.
        log_queue::drain_log_queue(std::time::Duration::from_millis(500));
        default(info);
    }));
}

/// 프로세스 AUMID(AppUserModelID)를 명시 설정 — Windows 토스트 알림 아이콘 해석에 필요.
/// 설치본의 시작메뉴 바로가기가 같은 AUMID·아이콘을 가지면 토스트가 앱 아이콘으로 뜬다.
#[cfg(windows)]
fn set_app_user_model_id(id: &str) {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID;
    let wide: Vec<u16> = std::ffi::OsStr::new(id)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    // 실패해도 무해(알림이 일반 아이콘으로 뜰 뿐) — best-effort.
    unsafe {
        let _ = SetCurrentProcessExplicitAppUserModelID(wide.as_ptr());
    }
}

/// 번들 ConPTY를 DLL 검색 경로에 넣는다 — Windows 10 내장 conhost의 ConPTY(2018~2022년 세대)에는
/// TUI 스크롤백/리플로우 수정이 없어 Claude Code 출력이 위로 안 올라간다.
///
/// portable-pty 0.8.1은 첫 PTY 생성 시 `LoadLibraryW("conpty.dll")`를 먼저 시도하고 실패할 때만
/// kernel32로 폴백한다(`win/psuedocon.rs:32-63`, `lazy_static`이라 **프로세스당 1회** 결정).
/// 베어 파일명이므로 `SetDllDirectoryW`로 넣은 디렉터리가 검색 순서에 들어간다. conpty.dll은
/// **자기 디렉터리의** OpenConsole.exe를 띄우므로 두 파일이 같은 폴더에 있어야 한다.
/// 실패해도 무해 — 크레이트가 kernel32(OS 내장)로 폴백한다.
#[cfg(windows)]
fn install_bundled_conpty(app: &tauri::AppHandle) -> Option<std::path::PathBuf> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::System::LibraryLoader::SetDllDirectoryW;

    let arch = match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        other => {
            log::info!("ConPTY: 번들 없음(미지원 아키텍처 {other}) — OS 내장");
            return None;
        }
    };
    // 둘 다 있어야 의미가 있다 — DLL만 있고 OpenConsole.exe가 없으면 PTY 생성이 실패한다.
    let has_both =
        |d: &std::path::Path| d.join("conpty.dll").is_file() && d.join("OpenConsole.exe").is_file();

    // dev는 **소스 폴더**를 먼저 본다. 실행 중인 앱이 target/debug의 conpty.dll을 잠그면 다음
    // 빌드에서 tauri-build의 리소스 복사가 os error 32로 실패해 재빌드가 통째로 막힌다 —
    // 소스 폴더는 빌드가 덮어쓰지 않으니 잠겨 있어도 무해하다. 릴리스는 그대로 resource_dir.
    let src_dir =
        std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/resources/conpty")).join(arch);
    let dir = if cfg!(debug_assertions) && has_both(&src_dir) {
        src_dir
    } else {
        let d = app.path().resource_dir().ok()?.join("conpty").join(arch);
        if !has_both(&d) {
            log::info!("ConPTY: OS 내장 사용 (번들 없음: {})", d.display());
            return None;
        }
        d
    };
    let wide: Vec<u16> = dir
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    // best-effort — 실패하면 크레이트가 kernel32로 폴백한다.
    let ok = unsafe { SetDllDirectoryW(wide.as_ptr()) } != 0;
    if ok {
        log::info!("ConPTY: 번들 1.24.260710001 사용 ({})", dir.display());
        Some(dir)
    } else {
        log::info!("ConPTY: SetDllDirectoryW 실패 — OS 내장으로 진행");
        None
    }
}

/// 번들 conpty.dll이 **실제로 로드됐는지** 확인한다 — `GetModuleHandleW`가 non-null이면 사이드로드.
/// portable-pty의 로드는 첫 PTY 생성 시점(lazy_static)이므로 `term_open` 성공 뒤에 부른다.
#[cfg(windows)]
pub(crate) fn conpty_sideloaded() -> bool {
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    let name: Vec<u16> = "conpty.dll"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    !unsafe { GetModuleHandleW(name.as_ptr()) }.is_null()
}

/// 패닉 훅과 동일한 형식으로 크래시 로그(panic.log)에 한 줄 남긴다 — 런타임 실행 실패처럼
/// 패닉이 아닌 치명적 종료도 같은 파일에서 사후 디버깅되게 한다.
fn append_crash_log(body: &str) {
    use std::io::Write;
    let Some(path) = CRASH_LOG.get().cloned() else {
        return;
    };
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        let _ = f.write_all(body.as_bytes());
    }
}

/// WebView2 스로틀링 억제 인자 (최소화/백그라운드에서도 watcher·타이머 정상 동작). 전 빌드 공통.
const BASE_BROWSER_ARGS: &str = "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtocol,msSleepingTabs,IntensiveWakeUpThrottling --disable-backgrounding-occluded-windows --disable-renderer-backgrounding --disable-background-timer-throttling";

/// 모든 창이 동일한 WebView2 환경 인자를 써야 한다 — 같은 user-data 폴더를 공유하는 웹뷰는
/// 환경 인자가 일치하지 않으면 추가 웹뷰가 초기화에 실패해 빈 창이 된다. 메인·플로팅 공용.
pub(crate) fn browser_args() -> String {
    let mut s = String::from(BASE_BROWSER_ARGS);
    #[cfg(debug_assertions)]
    {
        // 샤딩(`GPV_E2E_CDP_PORT`)이 아니면 기존 그대로 29222 — e2e 러너 기본값이다.
        let port = std::env::var("GPV_E2E_CDP_PORT")
            .ok()
            .filter(|p| p.chars().all(|c| c.is_ascii_digit()) && !p.is_empty())
            .unwrap_or_else(|| "29222".into());
        s.push_str(&format!(" --remote-debugging-port={port}"));
    }
    s
}

/// **디버그 빌드 전용** WebView2 유저데이터 폴더 오버라이드(`GPV_WEBVIEW_DIR`).
///
/// e2e 샤딩의 **네 번째** 전제다. 앞의 셋(데이터 디렉터리·CDP 포트·픽스처)을 갈라도 여기서 막힌다:
/// Tauri 는 이 폴더도 `identifier` 에서 파생시키는데(`tauri/src/manager/webview.rs:534`),
/// 인스턴스마다 `--remote-debugging-port` 가 다르면 WebView2 가 **"같은 폴더에 다른 환경 옵션"**
/// 이라며 두 번째부터 환경 생성을 거부한다 — `HRESULT(0x8007139F)` ERROR_INVALID_STATE.
/// (CLAUDE.md 가 "같은 user-data 폴더를 공유하는 웹뷰는 환경 인자가 일치하지 않으면 초기화에
/// 실패한다"고 적어 둔 그 함정이다. 다른 워크트리의 `.dev` 앱이 떠 있어도 같은 이유로 막힌다.)
///
/// 같은 파일이 해법도 알려 준다 — `// but we do respect user-specification`: 앱이
/// `data_directory` 를 지정하면 Tauri 는 건드리지 않는다.
///
/// **릴리스엔 없다**(`cfg!(debug_assertions)`). 있으면 환경변수 하나로 사용자의 쿠키·localStorage·
/// 로그인 세션이 통째로 빈 폴더로 갈아치워진다 — 값을 지우는 것과 다름없다.
///
/// `None` 이면 **아무것도 지정하지 않는다.** 기본값을 여기서 계산해 넣지 않는 게 중요하다:
/// Tauri 의 계산과 1바이트라도 어긋나면 릴리스에서 사용자 웹뷰 상태가 조용히 초기화된다.
pub(crate) fn webview_data_dir() -> Option<std::path::PathBuf> {
    if !cfg!(debug_assertions) {
        return None;
    }
    let raw = std::env::var_os("GPV_WEBVIEW_DIR")?;
    let dir = std::path::PathBuf::from(raw);
    match std::fs::create_dir_all(&dir) {
        Ok(()) => Some(dir),
        // 조용히 기본값으로 떨어지면 샤드 둘이 같은 폴더를 쓰게 되고, 증상은 "두 번째 앱이
        // 안 뜬다"로만 보인다 — 원인이 로그 어디에도 없다.
        Err(e) => {
            log::error!("[webview] GPV_WEBVIEW_DIR 을 만들지 못했습니다({e}): {dir:?}");
            None
        }
    }
}

/// 설치본 identifier. setup 의 AUMID 줄은 이 값을 **일부러** 직접 적어 둔다(CLAUDE.md "여기 손대지
/// 마라") — 이 상수는 "테스트 인스턴스가 설치본 폴더를 쓰려 하는가" 판정에만 쓴다.
const INSTALLED_IDENTIFIER: &str = "com.greathoon.gitpervisor";

/// e2e 격리 환경변수를 받은 디버그 앱이 **설치본 identifier 로 빌드돼 있는가.**
///
/// 2026-09-17: plain `cargo build` 로 만든 debug exe 는 `tauri.dev.conf.json` 이 안 먹어 설치본
/// identifier 를 달았고, 샤드 앱 4개가 **설치본의** 로그·session.json(거짓 "비정상 종료")·썸네일
/// 캐시·인앱 브라우저 프로필에 썼다. `GPV_DATA_DIR`·`GPV_WEBVIEW_DIR` 은 경로 일부만 가른다.
/// 어느 런처로 띄우든 여기서 막는다 — 로그 플러그인이 파일을 열기 **전**이어야 한다.
fn e2e_env_on_installed_identifier(debug: bool, identifier: &str, has_e2e_env: bool) -> bool {
    debug && has_e2e_env && identifier == INSTALLED_IDENTIFIER
}

/// 샤드 드라이버(`tests/e2e/shard.mjs`)가 띄운 테스트 인스턴스인가 — 디버그 빌드 전용.
pub(crate) fn is_e2e_shard_instance() -> bool {
    cfg!(debug_assertions) && std::env::var_os("GPV_E2E_CDP_PORT").is_some()
}

/// 창을 앞으로 가져온다 — **샤드 테스트 인스턴스만 빼고.** tao 의 `set_focus` 는 전경을 못 얻으면
/// 전역 Alt 키를 `SendInput` 으로 주입해 강제로 뺏는다(tao `platform_impl/windows/window.rs`
/// `force_window_active`). 사용자가 설치본에서 타이핑하는 중에 샤드 앱들이 그러면 입력이 테스트
/// 창으로 새고 Alt 가 섞인다. 스위트는 CDP 로 입력하므로 창 활성화가 필요 없고, 웹뷰 포커스는 러너가
/// 전경을 안 뺏는 MoveFocus 로 되돌린다(`tests/e2e/run.mjs` restoreMainWebviewFocus).
///
/// 최소화된 창은 먼저 되살린다 — tao 의 `set_focus` 는 최소화된 창이면 세 OS 모두 조용히 아무 일도 하지 않는다. 작업 표시줄로
/// 내려 둔 리소스 모니터는 제목줄 지표를 눌러도 나타나지 않아 버튼이 고장 난 것처럼 보였다(2026-12-28 사용자 보고).
pub(crate) fn focus_window<R: tauri::Runtime>(win: &tauri::WebviewWindow<R>) {
    if let Err(e) = win.unminimize() {
        log::warn!("[window] {} 최소화 해제 실패: {e}", win.label());
    }
    if !is_e2e_shard_instance() {
        let _ = win.set_focus();
    }
}

/// 모든 `WebviewWindowBuilder` 가 지나는 단일 훅 — 브라우저 인자와 유저데이터 폴더를 **한 곳에서**
/// 맞춘다. 한 창이라도 빠뜨리면 그 창만 다른 폴더/인자를 써서 초기화에 실패한다(같은 프로세스
/// 안에서도 그렇다). 그래서 `.additional_browser_args()` 를 직접 부르지 말고 이걸 쓴다.
pub(crate) trait WebviewEnv: Sized {
    fn gpv_webview_env(self) -> Self;
}

impl<'a, R: tauri::Runtime, M: tauri::Manager<R>> WebviewEnv
    for WebviewWindowBuilder<'a, R, M>
{
    fn gpv_webview_env(self) -> Self {
        let b = self.additional_browser_args(&browser_args());
        match webview_data_dir() {
            Some(d) => b.data_directory(d),
            None => b,
        }
    }
}

/// 터미널 패널을 별도 OS 창으로 띄운다(플로팅). JS의 new WebviewWindow는 기본 인자로 생성돼
/// 메인 창과 환경 인자가 어긋나 웹뷰가 로드되지 않으므로, 같은 인자로 Rust에서 생성한다.
/// paneId는 창 라벨(`float-<paneId>`)로 전달한다 — WebviewUrl::App은 쿼리스트링을 지원하지
/// 않아(쿼리를 넣으면 about:blank로 떨어진다) URL 대신 라벨에서 프론트가 paneId를 읽는다.
// async 커맨드 — 워커 스레드에서 실행돼 메인 이벤트 루프를 막지 않는다. 그래야 run_on_main_thread
// 가 보낸 창 생성 클로저를 루프가 정상 펌프하며 처리해 웹뷰가 끝까지 초기화된다(아니면 webview가
// about:blank로 멈춘다 — tao/wry 메인스레드 펌프 이슈, 메모리 노트).
#[tauri::command]
async fn open_float_window(
    app: tauri::AppHandle,
    pane_id: String,
    origin: String,
) -> Result<(), String> {
    // 메인 창이 이미 떠 있는 origin을 그대로 로드한다 — dev(localhost devUrl)·prod(tauri://localhost)
    // 모두에서 같은 index를 띄운다. 런타임의 WebviewUrl::App은 dev에서 about:blank로 떨어진다.
    let url = tauri::Url::parse(&origin).map_err(|e| i18n::text_system::window_origin_invalid(e))?;

    // 프리워밍 풀에서 먼저 꺼낸다 — 있으면 창 생성·번들 로드·React 부트스트랩이 전부 이미
    // 끝나 있으므로 paneId를 이벤트로 넘기고 보여주는 것으로 끝난다(수십 ms). 없으면(앱 시작
    // 직후·연타) 아래 직접 생성 경로로 떨어진다 — 기존과 동일 동작.
    let claimed = {
        let mut pool = FLOAT_POOL.lock().unwrap_or_else(|e| e.into_inner());
        pool.ready.pop().map(|label| {
            pool.claims
                .insert(label.clone(), PoolClaim::Float(pane_id.clone()));
            label
        })
    };
    if let Some(label) = claimed {
        if let Some(win) = app.get_webview_window(&label) {
            let _ = app.emit(
                "float://claim",
                FloatClaim {
                    label: label.clone(),
                    pane_id: pane_id.clone(),
                },
            );
            let _ = win.show();
            focus_window(&win);
            // 다음 분리에 대비해 풀을 보충한다(백그라운드 — 이번 분리 속도와 무관).
            spawn_float_pool_window(&app, url);
            return Ok(());
        }
        // 창이 사라져 있었다(웹뷰 크래시 등) — claim을 되돌리고 직접 생성으로 진행.
        FLOAT_POOL
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .claims
            .remove(&label);
    }

    let label = format!("{FLOAT_LABEL_PREFIX}{pane_id}");
    let app2 = app.clone();
    app.run_on_main_thread(move || {
        let r = WebviewWindowBuilder::new(&app2, &label, WebviewUrl::External(url))
            .title(i18n::text_system::window_title_terminal())
            .inner_size(900.0, 600.0)
            .min_inner_size(360.0, 240.0)
            .center()
            // OS 기본 타이틀바 제거 — 프론트의 커스텀 FloatTitleBar로 대체 (리사이즈 유지)
            .decorations(false)
            .background_color(tauri::window::Color(30, 31, 34, 255))
            .gpv_webview_env()
            .build();
        if let Err(e) = r {
            log::error!("플로팅 창 생성 실패: {e}");
        }
    })
    .map_err(|e| i18n::text_system::window_float_schedule_failed(e))?;
    Ok(())
}

// ── 보조 창 프리워밍 풀 ──
// 클릭 → 새 창이 쓸 수 있기까지의 시간은 WebView2 창 생성 + 번들 로드 + React 부트가 지배한다
// (터미널 attach 는 sink 교체라 ms급, git log 는 IPC 46~96ms — 둘 다 범인이 아니다). 그래서
// 숨김 창 1개를 미리 만들어 두고, 열 때 무엇이 될지만 이벤트로 배정해 즉시 show 한다.
// claim 직후 다음 창을 백그라운드로 보충한다.
//
// **풀 하나가 두 종류를 받는다** — 터미널 분리 창(`open_float_window`)과 문서 창
// (`open_doc_window`: 파일 뷰어·폴더·리포트·git log). 숨김 창 1개가 WebView2 렌더러 1벌
// (실측 273MB)이라 종류마다 풀을 두면 그 값을 두 번 낸다(태스크 73).
//
// 라벨은 `float-pool-<seq>` 그대로다 — 문서 창까지 받게 됐어도 **바꾸지 않는다**:
// `float-` 접두사에 기대는 분기가 여럿이고(is_secondary_window·종료 정리·retitle_aux_windows)
// e2e 도 그 이름으로 창을 고른다. `is_secondary_window`(종료 정리)에 자동 포함되고,
// Destroyed 훅에서는 **풀 분기가 float 분기보다 먼저** 걸린다(claims로 무엇이었는지 식별).

/// 풀 창 라벨 접두사. FLOAT_LABEL_PREFIX로도 시작하므로 분기 순서가 중요하다(위 주석).
const FLOAT_POOL_PREFIX: &str = "float-pool-";

/// 풀 창이 무엇으로 배정됐는가 — 같은 숨김 창 하나가 터미널 분리 창과 문서 창 둘 다에 쓰인다.
/// **Destroyed 훅이 PTY를 죽여야 하는지가 여기서 갈린다**(문서 창엔 죽일 PTY가 없다).
#[derive(Clone)]
enum PoolClaim {
    /// 터미널 분리 창 — 값은 paneId. 창이 닫히면 그 PTY를 종료한다.
    Float(String),
    /// 문서 창 — 값은 docId(프론트가 localStorage 에 적어 둔 대상의 키).
    /// 같은 문서를 두 창으로 열지 않게 조회에도 쓴다(라벨 `doc-<id>`가 하던 싱글턴 역할).
    Doc { doc_id: String },
}

impl PoolClaim {
    /// 이 창이 닫힐 때 종료해야 하는 PTY paneId — 문서 창은 None.
    fn pty_pane_id(&self) -> Option<&str> {
        match self {
            Self::Float(pane_id) => Some(pane_id),
            Self::Doc { .. } => None,
        }
    }
}

/// 이미 그 문서를 띄운 풀 창의 라벨. 라벨이 `doc-<id>`가 아니게 되면서 Tauri 의 "라벨이 같으면
/// 기존 창" 싱글턴을 못 쓰므로, 문서 중복 방지를 여기서 대신 본다(open_doc_window).
fn pool_label_for_doc(
    claims: &std::collections::HashMap<String, PoolClaim>,
    doc_id: &str,
) -> Option<String> {
    claims
        .iter()
        .find(|(_, c)| matches!(c, PoolClaim::Doc { doc_id: d } if d == doc_id))
        .map(|(label, _)| label.clone())
}

/// 그 문서를 띄운 풀 창의 라벨(직접 만든 창은 `doc-<id>` 라벨로 찾는다) — 원격 뷰어 탭이 닫힐 때 그 탭의 파일 창을 닫는 데 쓴다.
pub(crate) fn pool_window_label_for_doc(doc_id: &str) -> Option<String> {
    pool_label_for_doc(&FLOAT_POOL.lock().unwrap_or_else(|e| e.into_inner()).claims, doc_id)
}

/// 풀 창이 문서 창으로 배정됐으면 그 docId — 파일 매니저 커맨드의 창 가드가 쓴다(풀 창은 라벨이 `float-pool-N` 이라
/// 라벨만으로는 무슨 창인지 모른다, file_manager/mod.rs `fm_window_label_allowed`).
pub(crate) fn pool_window_doc_id(label: &str) -> Option<String> {
    if !label.starts_with(FLOAT_POOL_PREFIX) {
        return None;
    }
    match FLOAT_POOL.lock().unwrap_or_else(|e| e.into_inner()).claims.get(label) {
        Some(PoolClaim::Doc { doc_id }) => Some(doc_id.clone()),
        _ => None,
    }
}

#[derive(Default)]
struct FloatPool {
    /// float_pool_ready를 보내와 claim 가능한 창 라벨들.
    ready: Vec<String>,
    /// 생성 지시됐지만 아직 ready 신고 전인 창 수 — 중복 프리워밍 방지.
    pending: usize,
    /// claim된 라벨 → 배정 내용. Destroyed에서 PTY 정리, 리로드 시 claim 재전송,
    /// 문서 창 중복 방지에 쓴다.
    claims: std::collections::HashMap<String, PoolClaim>,
    seq: u64,
}

static FLOAT_POOL: std::sync::LazyLock<std::sync::Mutex<FloatPool>> =
    std::sync::LazyLock::new(Default::default);

/// claim 이벤트 페이로드 — 브로드캐스트라 풀 창이 자기 라벨을 보고 거른다.
#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct FloatClaim {
    label: String,
    pane_id: String,
}

/// 문서 창 claim 페이로드 — FloatClaim 과 같은 규칙(브로드캐스트 + 라벨 필터).
#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct DocClaim {
    label: String,
    doc_id: String,
}

/// 숨김 풀 창 1개를 만든다(open_float_window와 같은 검증된 레시피 + visible(false)).
///
/// **메모리 경보 게이트는 여기 있어야 한다.** 호출자가 둘(프론트 유휴 시점의 `float_pool_warm`,
/// claim 직후의 보충)인데 warm은 부트 직후 1회뿐이라 정상 운영 중 실제로 도는 쪽은 보충이다.
/// warm에만 걸면 경보 중 분리할 때마다 방금 `float_pool_drain`이 회수한 렌더러 1벌
/// (실측 273MB)이 되돌아온다 — 게다가 `on_health_level`은 **레벨 전이 시점에만** 불리므로
/// 압박이 Warn에 머무는 동안은 아무도 그것을 다시 회수하지 않는다.
fn spawn_float_pool_window(app: &tauri::AppHandle, url: tauri::Url) {
    if health::memory_level() >= health::Level::Warn {
        log::debug!("[float-pool] 메모리 경보 중 — 프리워밍 생략");
        return;
    }
    let label = {
        let mut pool = FLOAT_POOL.lock().unwrap_or_else(|e| e.into_inner());
        pool.seq += 1;
        pool.pending += 1;
        format!("{FLOAT_POOL_PREFIX}{}", pool.seq)
    };
    let app2 = app.clone();
    let scheduled = app.run_on_main_thread(move || {
        let r = WebviewWindowBuilder::new(&app2, &label, WebviewUrl::External(url))
            .title(i18n::text_system::window_title_terminal())
            .inner_size(900.0, 600.0)
            .min_inner_size(360.0, 240.0)
            .center()
            // 핵심 — 숨긴 채 번들 로드·React 부트까지 끝내 두고 claim 때 show만 한다.
            .visible(false)
            .decorations(false)
            // 문서 창으로 배정될 수도 있으므로 open_doc_window 와 **같은** 설정이어야 한다:
            // Windows(WebView2)에서 이게 켜져 있으면 OS 핸들러가 웹뷰 안의 HTML5 drag&drop 을
            // 가로채 이미지 편집기의 에셋 드롭이 죽는다(ImageEditor `onStageDrop`). 터미널 창은
            // OS 파일 드롭을 쓰지 않으므로 잃는 것이 없다.
            .disable_drag_drop_handler()
            .background_color(tauri::window::Color(30, 31, 34, 255))
            .gpv_webview_env()
            .build();
        if let Err(e) = r {
            log::error!("플로팅 풀 창 생성 실패: {e}");
            let mut pool = FLOAT_POOL.lock().unwrap_or_else(|e| e.into_inner());
            pool.pending = pool.pending.saturating_sub(1);
        }
    });
    if scheduled.is_err() {
        let mut pool = FLOAT_POOL.lock().unwrap_or_else(|e| e.into_inner());
        pool.pending = pool.pending.saturating_sub(1);
    }
}

/// 아직 아무도 claim하지 않은 풀 창을 전부 닫는다(메모리 경보 대응 — webview_guard).
///
/// 숨김 풀 창 1개가 WebView2 렌더러 프로세스 1벌(실측 273MB)을 통째로 잡고 있는데, 그게 사는
/// 이유는 "다음 분리를 수십 ms 빠르게" 뿐이다 — 압박이 오면 제일 먼저 버릴 사치다.
/// `claims`(사용자가 실제로 쓰는 창)는 건드리지 않는다. `pending`(아직 생성 중인 창)은 여기서
/// 손대지 못한다 — 그건 `float_pool_ready`가 신고를 받는 자리에서 거른다. `on_health_level`은
/// **레벨 전이 시점에만** 불리므로 거기서 안 막으면 Warn 내내 렌더러 1벌이 그대로 남는다.
pub(crate) fn float_pool_drain(app: &tauri::AppHandle) {
    let ready = {
        let mut pool = FLOAT_POOL.lock().unwrap_or_else(|e| e.into_inner());
        std::mem::take(&mut pool.ready)
    };
    if ready.is_empty() {
        return;
    }
    log::info!("[float-pool] 메모리 경보 — 미claim 풀 창 {}개 닫음", ready.len());
    for label in ready {
        if let Some(win) = app.get_webview_window(&label) {
            // Destroyed 훅의 풀 분기가 ready.retain(이미 비었다) + claims.remove(없다)를
            // 돌지만 둘 다 무해하다 — 미claim 창이라 종료할 PTY도 없다.
            let _ = win.close();
        }
    }
}

/// 메인 창 프론트가 부트 후 유휴 시점에 호출 — 풀이 비어 있으면 1개 프리워밍한다.
#[tauri::command]
async fn float_pool_warm(app: tauri::AppHandle, origin: String) -> Result<(), String> {
    let url = tauri::Url::parse(&origin).map_err(|e| i18n::text_system::window_origin_invalid(e))?;
    // 경보 게이트는 spawn_float_pool_window 안에 있다(호출자 전부를 덮는다).
    let need = {
        let pool = FLOAT_POOL.lock().unwrap_or_else(|e| e.into_inner());
        pool.ready.is_empty() && pool.pending == 0
    };
    if need {
        spawn_float_pool_window(&app, url);
    }
    Ok(())
}

/// 풀 창 프론트가 claim 리스너를 무장한 뒤 호출(핸드셰이크 — 이벤트 유실 방지).
/// 이미 claim된 창의 재신고(vite 리로드)면 배정 내용으로 claim을 재전송해 되살린다 —
/// 터미널이었으면 `float://claim`, 문서였으면 `doc://claim`이다(리로드 후 빈 창이 되지 않게).
#[tauri::command(async)]
fn float_pool_ready(app: tauri::AppHandle, window: tauri::Window) {
    let label = window.label().to_string();
    if !label.starts_with(FLOAT_POOL_PREFIX) {
        return;
    }
    let reclaim = {
        let mut pool = FLOAT_POOL.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(claim) = pool.claims.get(&label).cloned() {
            Some(claim)
        } else {
            if !pool.ready.contains(&label) {
                pool.ready.push(label.clone());
                pool.pending = pool.pending.saturating_sub(1);
            }
            None
        }
    };
    match reclaim {
        Some(PoolClaim::Float(pane_id)) => {
            let _ = app.emit("float://claim", FloatClaim { label, pane_id });
            return;
        }
        Some(PoolClaim::Doc { doc_id }) => {
            let _ = app.emit("doc://claim", DocClaim { label, doc_id });
            return;
        }
        None => {}
    }
    // 미claim 창인데 그새 경보가 올라갔다면(drain 시점에 pending이던 창) 바로 회수한다.
    // 여기서 안 막으면 Warn이 유지되는 동안 재drain이 없어 렌더러 1벌이 그대로 남는다.
    if health::memory_level() >= health::Level::Warn {
        float_pool_drain(&app);
    }
}

// ── 플로팅 → 메인 되돌리기 ──
// 플로팅 창이 닫히면 Destroyed 훅이 그 창의 PTY를 죽인다(풀 분기·float 분기 둘 다). 되돌리기는
// **창만** 닫고 PTY는 메인이 이어받아야 하므로, 창을 닫기 전에 그 정리를 1회 건너뛰게 등록한다.

/// 되돌리기 절차 2단계 — 이 창의 PTY id들을 Destroyed 우회 목록에 넣는다.
/// **창을 닫기 전에 완료돼야 한다**(닫힌 뒤에 등록하면 이미 세션이 죽어 있다).
#[tauri::command]
fn float_redock_begin(
    state: tauri::State<'_, AppState>,
    term_ids: Vec<String>,
) -> Result<(), String> {
    state
        .redock_skip
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .extend(term_ids);
    Ok(())
}

/// 등록돼 있으면 **제거하고** true — 우회는 1회성이다. 남겨 두면 그 뒤 진짜로 닫은 플로팅 창의
/// PTY가 정리되지 않아 셸이 고아로 남는다(2026-08 누수 경로).
fn take_redock_skip(skip: &mut std::collections::HashSet<String>, term_id: &str) -> bool {
    skip.remove(term_id)
}

/// Destroyed 훅의 PTY 정리 — 되돌리기로 등록된 id면 살려 둔다. 두 분기(풀/float) 공통.
/// 락 가드는 블록 안에서 끝낸다 — close_session은 PTY 종료를 기다리므로 잡은 채로 들어가지 않는다.
fn close_unless_redocking(state: &AppState, term_id: &str) {
    let redocking = {
        let mut skip = state.redock_skip.lock().unwrap_or_else(|e| e.into_inner());
        take_redock_skip(&mut skip, term_id)
    };
    if redocking {
        log::info!("redock: {term_id} PTY 유지");
    } else {
        commands::close_session(state, term_id);
    }
}

/// 리소스 모니터 팝업 창(태스크 05) — open_float_window와 같은 검증된 레시피를 그대로 미러:
/// async 커맨드 + run_on_main_thread + WebviewUrl::External(origin) + browser_args() 일치.
/// 라벨 "sysmon" 싱글턴 — 이미 떠 있으면 새로 만들지 않고 포커스만 준다. Destroyed 핸들러는
/// main/float-* 전용이라 이 창은 정리 코드가 필요 없다(그 외 라벨 no-op).
#[tauri::command]
async fn open_sysmon_window(app: tauri::AppHandle, origin: String) -> Result<(), String> {
    if let Some(win) = app.get_webview_window("sysmon") {
        focus_window(&win);
        return Ok(());
    }
    let url = tauri::Url::parse(&origin).map_err(|e| i18n::text_system::window_origin_invalid(e))?;
    let app2 = app.clone();
    app.run_on_main_thread(move || {
        let r = WebviewWindowBuilder::new(&app2, "sysmon", WebviewUrl::External(url))
            .title(i18n::text_system::window_title_resource_monitor())
            .inner_size(660.0, 640.0)
            .min_inner_size(480.0, 360.0)
            .center()
            // OS 기본 타이틀바 제거 — 프론트의 커스텀 FloatTitleBar로 대체 (리사이즈 유지)
            .decorations(false)
            .background_color(tauri::window::Color(30, 31, 34, 255))
            .gpv_webview_env()
            .build();
        if let Err(e) = r {
            log::error!("리소스 모니터 창 생성 실패: {e}");
        }
    })
    .map_err(|e| i18n::text_system::window_sysmon_schedule_failed(e))?;
    Ok(())
}

/// 터미널 모아보기를 별도 OS 창으로 띄운다(보조 모니터용 터미널 벽). sysmon과 같은 패턴 —
/// 라벨 "aggregate" 싱글턴, 이미 떠 있으면 포커스만.
///
/// 라벨이 `float-`로 시작하지 **않는** 것이 중요하다: Destroyed 핸들러의 float 분기가 PTY를
/// 종료시키는데, 이 창은 메인이 만든 PTY에 붙기만 하므로 닫혀도 세션이 살아 있어야 한다
/// (닫으면 메인 창이 다시 이어받는다).
///
/// `geom` = 지난번 이 창의 자리(물리 px, 태스크 78 D3) — 지금 모니터 중 하나와 충분히 겹칠 때만 쓴다.
#[tauri::command]
async fn open_aggregate_window(
    app: tauri::AppHandle,
    origin: String,
    geom: Option<SavedWindowGeom>,
) -> Result<(), String> {
    if let Some(win) = app.get_webview_window("aggregate") {
        focus_window(&win);
        return Ok(());
    }
    let url = tauri::Url::parse(&origin).map_err(|e| i18n::text_system::window_origin_invalid(e))?;
    let place = saved_geom_on_screen(&app, geom);
    let app2 = app.clone();
    app.run_on_main_thread(move || {
        let r = WebviewWindowBuilder::new(&app2, "aggregate", WebviewUrl::External(url))
            .title(i18n::text_system::window_title_aggregate())
            .inner_size(1100.0, 720.0)
            .min_inner_size(520.0, 320.0)
            .center()
            // 지난 자리로 옮길 때는 숨긴 채 만든다 — 가운데에 한 번 그렸다가 뛰는 게 보인다.
            .visible(place.is_none())
            // OS 기본 타이틀바 제거 — 프론트의 FloatTitleBar로 대체 (리사이즈 유지)
            .decorations(false)
            .background_color(tauri::window::Color(30, 31, 34, 255))
            .gpv_webview_env()
            .build();
        match (r, place) {
            (Err(e), _) => log::error!("모아보기 창 생성 실패: {e}"),
            (Ok(win), Some(g)) => place_saved_window(&win, g),
            (Ok(_), None) => {}
        }
    })
    .map_err(|e| i18n::text_system::window_aggregate_schedule_failed(e))?;
    Ok(())
}

/// 별도 창(모아보기 · 프로젝트 창)의 지난 자리 — 물리 px(위치 = 바깥 왼쪽 위, 크기 = 안쪽). 프런트 `SavedWindowGeom` 과 같은 모양.
#[derive(Debug, Clone, Copy, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct SavedWindowGeom {
    x: i32,
    y: i32,
    w: u32,
    h: u32,
    maximized: bool,
}

/// 지금 모니터 중 하나에 충분히 걸치는 지난 자리만 — 아니면 None(기본 자리). 모니터 목록은 메인 스레드 클로저 **밖**에서 읽는다 —
/// 안에서 부르면 이벤트 루프에 자기 자신을 기다리는 요청을 보낸다.
fn saved_geom_on_screen(app: &tauri::AppHandle, geom: Option<SavedWindowGeom>) -> Option<SavedWindowGeom> {
    geom.filter(|g| {
        let monitors: Vec<(i32, i32, u32, u32)> = match app.available_monitors() {
            Ok(ms) => ms.iter().map(|m| (m.position().x, m.position().y, m.size().width, m.size().height)).collect(),
            Err(e) => {
                log::warn!("[window] 모니터 목록 실패 — 기본 자리로 엽니다: {e}");
                Vec::new()
            }
        };
        geom_on_screen(g, &monitors)
    })
}

/// 어느 모니터와 가로 100px 이상 겹치고 **제목줄(창 위쪽 32px)이 그 모니터 안에** 있는가. 모니터를 뺐거나 배치를 바꾼 뒤
/// 옛 자리에 띄우면 화면 밖 창이 되고, 커스텀 타이틀바(decorations(false) + FloatTitleBar)라 제목줄이 화면 밖이면 끌어올
/// 방법이 없다 — 창 아래쪽만 100px 걸쳐도 통과시키던 판정은 위 모니터를 뺀 경우 창을 그대로 못 쓰게 만들었다.
/// 최대화된 창은 모니터보다 8px 위에서 시작한다(Windows) — 16px 여유. `monitors` = (x, y, w, h) 물리 px.
fn geom_on_screen(g: &SavedWindowGeom, monitors: &[(i32, i32, u32, u32)]) -> bool {
    const MIN_OVERLAP: i64 = 100;
    const TITLE_STRIP: i64 = 32;
    const MAXIMIZED_SLACK: i64 = 16;
    let span = |a: i32, alen: u32, b: i32, blen: u32| {
        (i64::from(a) + i64::from(alen)).min(i64::from(b) + i64::from(blen)) - i64::from(a).max(i64::from(b))
    };
    let top = i64::from(g.y);
    monitors.iter().any(|&(mx, my, mw, mh)| {
        span(g.x, g.w, mx, mw) >= MIN_OVERLAP
            && top >= i64::from(my) - MAXIMIZED_SLACK
            && top + TITLE_STRIP <= i64::from(my) + i64::from(mh)
    })
}

/// 물리 px 그대로 놓는다 — 논리 크기로 바꾸면 배율이 다른 모니터 사이에서 어긋난다. 위치를 먼저 옮겨야 배율이 다른
/// 모니터로 넘어갈 때 OS 가 고친 크기(WM_DPICHANGED)를 뒤의 크기 지정이 덮는다.
fn place_saved_window(win: &tauri::WebviewWindow, g: SavedWindowGeom) {
    let label = win.label();
    if let Err(e) = win.set_position(tauri::PhysicalPosition::new(g.x, g.y)) {
        log::warn!("[window] {label} 위치 복원 실패: {e}");
    }
    if let Err(e) = win.set_size(tauri::PhysicalSize::new(g.w, g.h)) {
        log::warn!("[window] {label} 크기 복원 실패: {e}");
    }
    if g.maximized {
        if let Err(e) = win.maximize() {
            log::warn!("[window] {label} 최대화 복원 실패: {e}");
        }
    }
    if let Err(e) = win.show() {
        log::error!("[window] {label} 창 표시 실패: {e}");
    }
    focus_window(win);
}

/// 프로젝트 창 라벨 접두사 — `project-<projectId>`, 그 프로젝트의 터미널·브라우저 셀만 모아 보는 별도 창.
/// **`float-`와 달라야 한다** — Destroyed 훅의 float 분기가 라벨 뒷부분을 PTY paneId로 보고 세션을 죽인다.
/// 이 창도 모아보기 창처럼 메인이 만든 PTY 에 붙기만 하고, 닫히면 원래 주인이 이어받는다(lib/project-window.ts).
const PROJECT_WINDOW_LABEL_PREFIX: &str = "project-";

/// 프로젝트 창 라벨. Tauri 라벨 허용 문자(`a-zA-Z0-9-/:_`) 밖의 id 는 None — 프로젝트 id 는 UUID 라 늘 통과하지만,
/// 손으로 고친 projects.json 의 id 가 창 생성 실패로 조용히 끝나지 않게 먼저 거른다. `/`·`:` 는 받지 않는다 — 프런트가
/// 라벨에서 id 를 도로 떼어 쓰므로(THIS_PROJECT_WINDOW_ID) 그대로 왕복하는 문자만 둔다.
fn project_window_label(project_id: &str) -> Option<String> {
    let ok = !project_id.is_empty()
        && project_id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    ok.then(|| format!("{PROJECT_WINDOW_LABEL_PREFIX}{project_id}"))
}

/// 라벨 `project-<id>` 의 프로젝트 이름 — 창 제목용. 프로젝트가 지워졌으면 None.
fn project_window_name(app: &tauri::AppHandle, project_id: &str) -> Option<String> {
    let state = app.try_state::<AppState>()?;
    let projects = state.projects.read().unwrap_or_else(|e| e.into_inner());
    projects.iter().find(|p| p.id == project_id).map(|p| p.name.clone())
}

/// 프로젝트 하나의 터미널·브라우저만 따로 띄운다(모아보기 묶음 칩 · 사이드바 우클릭 "프로젝트 새 창으로 띄우기").
/// 프로젝트마다 하나 — 이미 떠 있으면 포커스만. `geom` = 그 프로젝트 창의 지난 자리(프런트가 프로젝트별로 적어 둔다 ·
/// 모아보기 창과 같은 판정). 다시 열기는 프런트 restoreProjectWindows.
#[tauri::command(async)]
fn open_project_window(
    app: tauri::AppHandle,
    origin: String,
    project_id: String,
    geom: Option<SavedWindowGeom>,
) -> Result<(), error::IpcError> {
    use error::{ErrorCode, IpcError};
    let name = project_window_name(&app, &project_id)
        .ok_or_else(|| IpcError::new(ErrorCode::NotFound, i18n::text_git_net::project_not_found()))?;
    let label = project_window_label(&project_id)
        .ok_or_else(|| IpcError::new(ErrorCode::NotFound, i18n::text_system::window_project_id_invalid(&project_id)))?;
    if let Some(win) = app.get_webview_window(&label) {
        focus_window(&win);
        return Ok(());
    }
    let url = tauri::Url::parse(&origin)
        .map_err(|e| IpcError::new(ErrorCode::Io, i18n::text_system::window_origin_invalid(e)))?;
    let place = saved_geom_on_screen(&app, geom);
    let app2 = app.clone();
    app.run_on_main_thread(move || {
        let r = WebviewWindowBuilder::new(&app2, &label, WebviewUrl::External(url))
            .title(i18n::text_system::window_title_project(&name))
            .inner_size(1100.0, 720.0)
            .min_inner_size(520.0, 320.0)
            .center()
            // 지난 자리로 옮길 때는 숨긴 채 만든다 — 가운데에 한 번 그렸다가 뛰는 게 보인다.
            .visible(place.is_none())
            // OS 기본 타이틀바 제거 — 프론트의 FloatTitleBar로 대체 (리사이즈 유지)
            .decorations(false)
            .background_color(tauri::window::Color(30, 31, 34, 255))
            .gpv_webview_env()
            .build();
        match (r, place) {
            (Err(e), _) => log::error!("프로젝트 창 생성 실패 {label}: {e}"),
            (Ok(win), Some(g)) => place_saved_window(&win, g),
            (Ok(_), None) => {}
        }
    })
    .map_err(|e| IpcError::new(ErrorCode::Io, i18n::text_system::window_project_schedule_failed(e)))?;
    Ok(())
}

/// 파일 하나를 별도 OS 창으로 띄운다(파일트리 우클릭 → 새 창으로 열기).
///
/// **직접 만드는 창의 라벨이 `float-`로 시작하면 안 된다** — Destroyed 핸들러의 float 분기가 그
/// 라벨을 PTY paneId로 보고 세션을 종료시킨다. `doc-` 접두사를 쓴다(그 외 라벨은 no-op).
/// 프리워밍 풀에서 꺼낸 창은 라벨이 `float-pool-N`인데 그건 안전하다 — 풀 분기가 먼저 걸리고
/// 거기서 `PoolClaim::Doc`은 PTY를 건드리지 않는다(태스크 73).
///
/// 무엇을 띄울지는 **라벨의 id로만** 전달한다. 파일 경로를 라벨에 넣을 수는 없다 — Tauri 창
/// 라벨은 문자 집합이 제한적이라 공백·한글·`.`이 든 경로가 통과하지 못한다. 실제 대상
/// (projectId·상대경로)은 프론트가 같은 origin의 localStorage에 적어 두고, 새 창이 자기 라벨의
/// id로 찾아 읽는다(`lib/floating.ts`).
#[tauri::command]
async fn open_doc_window(
    app: tauri::AppHandle,
    doc_id: String,
    title: String,
    origin: String,
    size: Option<(f64, f64)>,
) -> Result<(), String> {
    open_doc_window_now(&app, doc_id, title, origin, size)
}

/// `open_doc_window` 의 몸통 — 원격 뷰어 창의 [파일](commands/remote.rs `remote_viewer_open_files`)도 같은 길로 연다.
pub(crate) fn open_doc_window_now(
    app: &tauri::AppHandle,
    doc_id: String,
    title: String,
    origin: String,
    size: Option<(f64, f64)>,
) -> Result<(), String> {
    // 프론트가 만든 값이 그대로 창 라벨이 된다 — 문자 집합을 강제해 라벨 주입을 막는다.
    if doc_id.is_empty()
        || doc_id.len() > 64
        || !doc_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    {
        return Err(i18n::text_system::window_doc_id_invalid().into());
    }
    let label = format!("{DOC_LABEL_PREFIX}{doc_id}");
    if let Some(win) = app.get_webview_window(&label) {
        focus_window(&win);
        return Ok(());
    }
    // 풀에서 꺼낸 창은 라벨이 `float-pool-N`이라 위의 라벨 싱글턴에 걸리지 않는다 — 같은 문서를
    // 두 창으로 열지 않게 배정 장부를 직접 본다(claims). 이걸 빼면 폴더·리포트·로그 창이
    // 누를 때마다 하나씩 늘어난다(lib/floating.ts 의 결정적 id 주석).
    //
    // **중복 조회와 풀 꺼내기는 한 락 안에서 한다.** 나눠 잡으면 같은 문서를 연타했을 때 두 호출이
    // 모두 "없음"을 보고 각각 창을 가져가 창이 둘 뜬다 — 라벨로 열던 시절엔 Tauri 가 같은 라벨
    // 생성을 거절해 막아 주던 자리다(풀 라벨은 매번 달라서 그 보호가 없다).
    let (already, claimed) = {
        let mut pool = FLOAT_POOL.lock().unwrap_or_else(|e| e.into_inner());
        match pool_label_for_doc(&pool.claims, &doc_id) {
            Some(open_label) => (Some(open_label), None),
            None => {
                let label = pool.ready.pop();
                if let Some(l) = &label {
                    pool.claims.insert(
                        l.clone(),
                        PoolClaim::Doc {
                            doc_id: doc_id.clone(),
                        },
                    );
                }
                (None, label)
            }
        }
    };
    if let Some(open_label) = already {
        if let Some(win) = app.get_webview_window(&open_label) {
            focus_window(&win);
            return Ok(());
        }
        // 창이 사라진 배정이 남아 있었다 — 장부를 정리하고 새로 연다.
        FLOAT_POOL
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .claims
            .remove(&open_label);
    }
    let url = tauri::Url::parse(&origin).map_err(|e| i18n::text_system::window_origin_invalid(e))?;
    // 프론트가 준 크기는 **클램프**한다 — 화면보다 큰 창은 타이틀바(커스텀)가 화면 밖으로 나가
    // 움직일 수도 닫을 수도 없는 창이 된다. 기본은 텍스트 뷰어에 맞춘 900×760이고,
    // 이미지처럼 넓은 편집 UI가 들어가는 대상만 프론트가 더 큰 값을 넘긴다(태스크 30 §3.2).
    let (w, h) = size.unwrap_or((900.0, 760.0));
    let (w, h) = (w.clamp(420.0, 3000.0), h.clamp(300.0, 3000.0));

    // 위에서 이미 꺼내 배정해 둔 풀 창(있으면) — 창 생성·번들 로드·React 부트가 끝나 있으므로
    // docId를 이벤트로 넘기고 제목·크기를 입혀 보여주는 것으로 끝난다. 없으면(앱 시작 직후·연타·
    // 메모리 경보 중) 아래 직접 생성 경로 — 기존과 동일 동작.
    if let Some(pool_label) = claimed {
        if let Some(win) = app.get_webview_window(&pool_label) {
            let _ = app.emit(
                "doc://claim",
                DocClaim {
                    label: pool_label,
                    doc_id,
                },
            );
            let _ = win.set_title(&title);
            // 풀 창은 터미널 크기(900×600 · 최소 360×240)로 만들어졌다 — 문서 창 계약으로 되돌린다.
            let _ = win.set_min_size(Some(tauri::LogicalSize::new(420.0, 300.0)));
            let _ = win.set_size(tauri::LogicalSize::new(w, h));
            let _ = win.center();
            let _ = win.show();
            focus_window(&win);
            // 다음 창에 대비해 풀을 보충한다(백그라운드 — 이번 열기 속도와 무관).
            spawn_float_pool_window(app, url);
            return Ok(());
        }
        // 창이 사라져 있었다(웹뷰 크래시 등) — claim을 되돌리고 직접 생성으로 진행.
        FLOAT_POOL
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .claims
            .remove(&pool_label);
    }

    let app2 = app.clone();
    app.run_on_main_thread(move || {
        let r = WebviewWindowBuilder::new(&app2, &label, WebviewUrl::External(url))
            .title(title)
            .inner_size(w, h)
            .min_inner_size(420.0, 300.0)
            .center()
            // OS 기본 타이틀바 제거 — 프론트의 FloatTitleBar로 대체(리사이즈는 유지)
            .decorations(false)
            // 메인 창과 같은 이유 — "Windows(WebView2)에서 이게 켜져 있으면 OS 핸들러가 웹뷰 안의
            // HTML5 drag&drop 이벤트를 가로챈다". 이미지 편집기가 사는 창이라 레이어 드래그·에셋
            // 드롭이 여기서 죽는다. 이 창도 OS 파일 드롭을 쓰지 않는다.
            .disable_drag_drop_handler()
            .background_color(tauri::window::Color(30, 31, 34, 255))
            .gpv_webview_env()
            .build();
        if let Err(e) = r {
            log::error!("문서 창 생성 실패: {e}");
        }
    })
    .map_err(|e| i18n::text_system::window_doc_schedule_failed(e))?;
    Ok(())
}

/// 화면 캡쳐 전역 단축키(`Ctrl+Shift+X`)를 등록한다.
///
/// **실패를 조용히 넘기지 않는다.** 등록은 두 가지로 실패한다: (a) 다른 앱이 같은 조합을
/// 선점했다 (b) OS가 거부했다. 어느 쪽이든 "단축키가 있는데 안 눌리는" 상태가 되는데, 그건
/// 사용자가 원인을 알 방법이 없는 종류의 고장이다. 그래서 메인 창에 이벤트로 알린다.
///
/// 고칠 수 없는 제약 하나는 미리 적어 둔다: **UIPI** — 관리자 권한으로 뜬 창이 포커스를 쥐고
/// 있으면 일반 권한 프로세스의 훅에 키가 오지 않는다. 등록은 성공한 채로 그 순간만 안 먹는다.
fn register_capture_hotkey(app: &tauri::AppHandle) {
    use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Modifiers, Shortcut};

    // 둘은 따로 실패한다 — 설치본이 캡쳐 단축키를 쥐고 있어도 dev 의 녹화 단축키는 등록된다(2026-11-10 실측).
    let keys = [
        (Modifiers::CONTROL | Modifiers::SHIFT, "Ctrl+Shift+X", i18n::text_system::capture_hotkey_register_failed()),
        (
            Modifiers::CONTROL | Modifiers::SHIFT | Modifiers::ALT,
            "Ctrl+Shift+Alt+X",
            i18n::text_system::record_hotkey_register_failed(),
        ),
    ];
    for (mods, name, failed) in keys {
        match app.global_shortcut().register(Shortcut::new(Some(mods), Code::KeyX)) {
            Ok(()) => log::info!("[capture] 전역 단축키 {name} 등록"),
            Err(e) => {
                log::error!("[capture] 전역 단축키 {name} 등록 실패: {e}");
                let _ = app.emit("capture://hotkey-error", failed);
            }
        }
    }
}

/// 캡쳐 오버레이 창을 확보한다 — **없으면 만들고, 있으면 그대로 돌려준다.**
///
/// 새로 만들면 내용이 뜰 때까지 이 개발기 실측 **1367ms**다(dev 빌드). 그래서 한 번 만든 창은
/// 닫지 않고 `hide()`로만 숨긴다 — 두 번째 캡쳐부터는 `show()` 몇 ms로 끝난다
/// (`DOCS/screen-capture-design.md` §3 D4). 파괴 정책(유휴 회수)은 M2 이후다.
///
/// **반드시 메인 스레드에서 부른다** — 웹뷰 창 생성은 메인 스레드 전용이다.
pub(crate) fn ensure_capture_overlay(
    app: &tauri::AppHandle,
) -> Result<tauri::WebviewWindow, String> {
    if let Some(w) = app.get_webview_window(commands::CAPTURE_OVERLAY_LABEL) {
        return Ok(w);
    }
    // 메인 창이 실제로 보고 있는 URL을 그대로 쓴다 — dev는 개발서버, 설치본은 tauri://.
    // origin을 프론트에서 받아 넘기는 다른 보조 창과 달리, 이 창은 **단축키(Rust)에서** 뜨므로
    // 프론트를 거칠 기회가 없다.
    let url = app
        .get_webview_window("main")
        .and_then(|w| w.url().ok())
        .map(WebviewUrl::External)
        .unwrap_or_else(|| WebviewUrl::App("index.html".into()));
    WebviewWindowBuilder::new(app, commands::CAPTURE_OVERLAY_LABEL, url)
        .title(i18n::text_system::window_title_screen_capture())
        // 숨긴 채로 만든다 — 프리워밍 경로에서 화면에 잠깐 뜨면 그게 캡쳐에 찍힌다.
        .visible(false)
        .decorations(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .resizable(false)
        .shadow(false)
        // 프리즈 프레임을 깔기 때문에 투명일 필요가 없다. 투명이면 아래가 **살아 움직여**
        // 선택 중 화면이 바뀐다(설계 §4.4).
        .background_color(tauri::window::Color(0, 0, 0, 255))
        .disable_drag_drop_handler()
        .gpv_webview_env()
        .build()
        .map_err(|e| e.to_string())
}

/// 녹화 영역 테두리 창(`rec-frame`)을 만든다 — 숨긴 채로 돌려주고, 자리·크기·표시는 `commands/record.rs` 가 한다.
///
/// 오버레이와 달리 **데워 두지 않는다** — 녹화하는 동안만 있고 끝나는 모든 경로에서 닫는다(웹뷰 하나가 수십 MB).
/// 클릭 통과여야 녹화 대상 앱을 그대로 조작할 수 있고, 녹화 제외(WDA_EXCLUDEFROMCAPTURE)라 영역 경계에 1px 겹쳐도
/// 결과물에 안 찍힌다(설계 §4.8·R14). IPC 를 안 쓰는 정적 페이지라 capability 가 필요 없다.
///
/// **반드시 메인 스레드에서 부른다** — 웹뷰 창 생성은 메인 스레드 전용이다.
pub(crate) fn ensure_rec_frame(app: &tauri::AppHandle) -> Result<tauri::WebviewWindow, String> {
    if let Some(w) = app.get_webview_window(commands::REC_FRAME_LABEL) {
        return Ok(w);
    }
    // 오버레이와 같은 이유로 메인 창 URL 기준(dev 는 개발서버, 설치본은 tauri://). 절대경로로 잇는다 —
    // 메인 URL 에 경로가 붙어 있어도 루트의 `public/rec-frame.html` 을 가리키게.
    let url = app
        .get_webview_window("main")
        .and_then(|w| w.url().ok())
        .and_then(|u| u.join("/rec-frame.html").ok())
        .map(WebviewUrl::External)
        .unwrap_or_else(|| WebviewUrl::App("rec-frame.html".into()));
    let builder = WebviewWindowBuilder::new(app, commands::REC_FRAME_LABEL, url)
        .title(i18n::text_system::window_title_record_frame())
        .visible(false)
        // 녹화 대상 앱의 포커스를 뺏지 않는다(tao 는 첫 show 를 SW_SHOWNOACTIVATE 로 한다).
        .focused(false)
        .decorations(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .resizable(false)
        .shadow(false)
        .disable_drag_drop_handler()
        .gpv_webview_env();
    // macOS 투명 창은 `macos-private-api` 피처가 필요하다 — 녹화는 Windows 전용이라 거기선 불투명 그대로 둔다.
    #[cfg(not(target_os = "macos"))]
    let builder = builder.transparent(true);
    let win = builder.build().map_err(|e| e.to_string())?;
    if let Err(e) = win.set_ignore_cursor_events(true) {
        log::warn!("[record] 테두리 창 클릭 통과 설정 실패: {e}");
    }
    if let Err(e) = win.set_content_protected(true) {
        log::warn!("[record] 테두리 창 녹화 제외 실패: {e}");
    }
    Ok(win)
}

/// 플로팅 터미널 창 라벨 접두사 — 라벨이 곧 paneId 전달 통로다(open_float_window 주석 참고).
const FLOAT_LABEL_PREFIX: &str = "float-";

/// 파일 뷰어 창 라벨 접두사. **`float-`와 달라야 한다** — Destroyed 훅의 float 분기가 라벨 뒷부분을
/// PTY paneId로 보고 세션을 죽인다(open_doc_window 주석).
const DOC_LABEL_PREFIX: &str = "doc-";

/// v0.29 까지 원격 받기가 Cisco 서버에서 받아 두던 OpenH264 폴더(`<앱 로컬 데이터>/openh264/`)를 지운다 — 원격은 이제 그것을 쓰지 않는다.
/// 매 시작마다 부른다(없으면 아무것도 안 한다 · 지우지 못하면 다음 시작에 다시 한다). 다음 판에서 이 함수와 호출을 지워도 된다.
fn remove_leftover_cisco_openh264_dir(app: &tauri::AppHandle) {
    let dir = match app.path().app_local_data_dir() {
        Ok(base) => base.join("openh264"),
        Err(e) => {
            log::warn!("[remote] could not resolve the app local data folder to remove the old OpenH264 folder: {e}");
            return;
        }
    };
    match std::fs::remove_dir_all(&dir) {
        Ok(()) => log::info!("[remote] removed the old Cisco OpenH264 folder {}", dir.display()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => log::warn!("[remote] could not remove the old Cisco OpenH264 folder {}: {e}", dir.display()),
    }
}

/// UI 언어가 바뀌면 떠 있는 보조 창의 제목을 새 언어로 다시 쓴다 — 제목은 창을 만들 때 한 번만 받는다
/// (DOCS/i18n-design.md §4.4). 문서 창(`doc-`)의 제목은 프론트가 준 파일 이름이라 언어와 무관하다.
pub(crate) fn retitle_aux_windows(app: &tauri::AppHandle) {
    let doc_pool_labels: Vec<String> = {
        let pool = FLOAT_POOL.lock().unwrap_or_else(|e| e.into_inner());
        pool.claims
            .iter()
            .filter(|(_, c)| matches!(c, PoolClaim::Doc { .. }))
            .map(|(l, _)| l.clone())
            .collect()
    };
    for (label, win) in app.webview_windows() {
        // 문서로 배정된 풀 창은 건너뛴다 — 라벨이 `float-`로 시작해도 제목은 프론트가 준 파일
        // 이름이라 언어와 무관하다(그냥 두면 UI 언어를 바꾸는 순간 "터미널"로 덮인다).
        if doc_pool_labels.contains(&label) {
            continue;
        }
        // `float-pool-` 도 `float-` 로 시작한다 — 터미널로 배정된 풀 창은 터미널 창이다.
        let title = if label.starts_with(FLOAT_LABEL_PREFIX) {
            i18n::text_system::window_title_terminal()
        } else if label == "sysmon" {
            i18n::text_system::window_title_resource_monitor()
        } else if label == "aggregate" {
            i18n::text_system::window_title_aggregate()
        } else if label == commands::CAPTURE_OVERLAY_LABEL {
            i18n::text_system::window_title_screen_capture()
        } else if let Some(name) = label
            .strip_prefix(PROJECT_WINDOW_LABEL_PREFIX)
            .and_then(|id| project_window_name(app, id))
        {
            // 제목만 String 이라 여기서 바로 쓴다 — 아래 공용 줄은 &'static str 만 받는다.
            if let Err(e) = win.set_title(&i18n::text_system::window_title_project(&name)) {
                log::warn!("[i18n] 창 제목 갱신 실패 {label}: {e}");
            }
            continue;
        } else {
            continue;
        };
        if let Err(e) = win.set_title(title) {
            log::warn!("[i18n] 창 제목 갱신 실패 {label}: {e}");
        }
    }
}

/// 메인 창 "닫기 확인"을 이미 띄웠는가.
///
/// **두 번째 닫기 요청은 무조건 통과시킨다.** 웹뷰가 굳어 확인 응답이 오지 않으면 앱을 영영
/// 닫지 못하는 막다른 골목이 생기기 때문이다 — 닫기 확인은 작업을 지키자고 넣는 것인데,
/// 그것 때문에 앱을 강제 종료(=정리 훅 미실행)하게 만들면 본말이 전도된다.
/// 사용자가 취소하면 프론트가 `reset_close_guard`로 되돌려 다음 X는 다시 물어본다.
static CLOSE_ASKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// 이번 닫기 요청에서 확인을 띄워야 하는가. false면 **이미 물어봤으므로 그냥 닫는다.**
fn claim_close_ask() -> bool {
    !CLOSE_ASKED.swap(true, std::sync::atomic::Ordering::SeqCst)
}

/// 닫기 확인 다이얼로그가 닫혔다(확인이든 취소든) — 다음 닫기 요청에서 다시 물어보게 되돌린다.
#[tauri::command(async)]
fn reset_close_guard() {
    CLOSE_ASKED.store(false, std::sync::atomic::Ordering::SeqCst);
}

/// 메인 창과 수명을 같이 하는 보조 창 라벨.
/// 메인이 사라졌는데 이 창들만 남으면 앱이 종료되지 않고 창 하나짜리 잔여 상태가 된다
/// (macOS는 Dock에도 남는다). 팝업(`gpv-popup-*`)은 browser.rs의 popup_kill_all이 맡는다.
/// 녹화 테두리(`rec-frame`)는 녹화가 끝나는 모든 경로에서 닫히지만 그중 하나가 빠져도 남지 않게 여기서도 걷는다.
/// **캡쳐 오버레이(`capture`)도 여기 있어야 한다** — 한 번 만들면 숨긴 채 상주하는 창이라(재사용, 설계 D4) 빠지면 캡쳐를
/// 한 번이라도 쓴 뒤 메인을 닫았을 때 프로세스가 창 없이 남는다. 설치본은 single-instance 라 다시 실행해도 그 유령에게
/// 넘어가 앱이 안 열린다(2026-11-10 녹화 검증 중 발견 — M1 부터 있던 결함).
/// 원격 뷰어 창(`remote-viewer-<n>`)도 메인과 같이 닫힌다(`is_secondary_window`) — 그 창의 접속은 Destroyed 훅과 종료 정리의
/// `remote-viewer` 단계가 끝낸다.
const AUX_WINDOW_LABELS: [&str; 4] = ["sysmon", "aggregate", commands::REC_FRAME_LABEL, commands::CAPTURE_OVERLAY_LABEL];

/// 메인 창이 사라질 때 같이 닫아야 하는 창인가.
///
/// `aggregate`가 `float-`로 시작하지 **않는** 것이 중요하다 — Destroyed 훅의 float 분기가
/// PTY를 종료시키는데 모아보기 창은 메인이 만든 PTY에 붙기만 하기 때문이다
/// (open_aggregate_window 주석). 그 불변식을 아래 테스트가 지킨다.
///
/// 문서 창(`doc-*`)도 여기 포함된다 — 메인이 곧 앱이므로 파일 뷰어 창만 남아 앱이 종료되지
/// 않는 상태를 만들지 않는다. PTY가 없어 Destroyed 훅에는 분기가 필요 없다(태스크 30 §3.4).
fn is_secondary_window(label: &str) -> bool {
    label.starts_with(FLOAT_LABEL_PREFIX)
        || label.starts_with(DOC_LABEL_PREFIX)
        || label.starts_with(PROJECT_WINDOW_LABEL_PREFIX)
        || AUX_WINDOW_LABELS.contains(&label)
        || remote_viewer_link::is_remote_viewer_window_label(label)
        || commands::is_office_app_window_label(label)
}

/// 종료 정리가 이미 돌았는가 — 종료 경로가 여러 개라 중복 실행을 막는다.
static SHUTDOWN_DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// 정리 권한을 딱 한 번만 준다. 두 경로가 동시에 들어와도 CAS에 성공한 쪽만 true를 받는다.
/// (테스트에서 임의의 플래그를 넘길 수 있게 인자로 받는다.)
fn claim_shutdown(done: &std::sync::atomic::AtomicBool) -> bool {
    use std::sync::atomic::Ordering;
    done.compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_ok()
}

/// 정리 한 단계를 실행하고 패닉을 여기서 삼킨다.
///
/// 한 단계가 패닉하면(예: 다른 스레드가 패닉해 오염된 뮤텍스의 `lock().unwrap()`) 나머지
/// 단계가 통째로 건너뛰어져 PTY 셸·LSP 서버가 그대로 남는다. 종료 정리는 "가능한 만큼 최대한"이
/// 목적이므로 단계별로 격리한다. 패닉 내용 자체는 전역 패닉 훅이 crash 로그에 남긴다.
/// (릴리스 프로필도 panic=unwind라 catch_unwind가 실제로 동작한다 — Cargo.toml 주석 참고.)
fn shutdown_step(name: &str, f: impl FnOnce()) {
    if std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).is_err() {
        log::error!("[shutdown] '{name}' 단계 패닉 — 나머지 단계는 계속 진행한다");
    }
}

/// 로그용 카운트 — 락을 못 잡았으면 "?"(정리 자체는 그대로 진행한다).
fn fmt_count(v: Option<usize>) -> String {
    v.map_or_else(|| "?".to_string(), |n| n.to_string())
}

/// 앱 종료 시 자식 자원 정리의 **단일 진입점**.
///
/// 예전에는 메인 창 `WindowEvent::Destroyed` 훅 하나뿐이었는데, 실제 종료 경로는 최소 셋이다.
///
/// 1. 메인 창 닫기 → `Destroyed`
/// 2. 이벤트 루프 종료 → `RunEvent::Exit`
/// 3. 업데이터 재시작(`AppHandle::request_restart`) → Destroyed 없이 `RunEvent::Exit`만 지나간다
///    (tauri-2.11.2 app.rs: 재시작은 `cleanup_before_exit` → `process::restart`이고 창
///    Destroyed를 emit하지 않는다)
///
/// (2)·(3)이 비어 있으면 PTY 셸·LSP 서버가 그대로 남아 다음 실행의 자식과 겹친다 —
/// 2026-08-01 "프로세스 387개 + systemd-oomd SIGKILL" 사건의 누적 경로 중 하나다.
/// 어느 입구로 들어오든 같은 순서로 정리하도록 여기 한 곳에 모은다.
///
/// **한 번만** 돈다(`SHUTDOWN_DONE`). 여러 경로가 연달아 불러도 두 번째부터는 즉시 반환한다 —
/// `kill_all`은 자식 종료를 join으로 기다리므로(세션당 최대 300ms) 중복 실행은 종료를 그만큼 늦춘다.
pub(crate) fn shutdown_children(app: &tauri::AppHandle) {
    if !claim_shutdown(&SHUTDOWN_DONE) {
        return;
    }
    let t0 = std::time::Instant::now();
    let mut n_term = None;
    let mut n_lsp = None;
    let mut closed = 0usize;

    // 로그오프 · 시스템 종료: 시스템이 이 정리를 기다려 주는 시간은 약 5초다 — 터미널 정리가 그 시간을 다 쓰기 전에 원격 수신 세션의
    // 뷰어에게 끝(인계면 `hostHandover`)을 알린다(remote-logon-screen §4.5 (1)). 아래 같은 단계는 net 이 없어 곧바로 돌아온다.
    if remote_host_link::windows_session_is_ending() {
        shutdown_step("remote", remote_host_link::host_net_shutdown);
    }

    if let Some(state) = app.try_state::<AppState>() {
        let state = state.inner();
        // 규모는 정리 전에 읽어 둔다(로그 전용). try_lock — 여기서 기다리면 종료만 늦어진다.
        n_term = state.terminals.try_lock().ok().map(|g| g.len());
        n_lsp = state.lsp.try_lock().ok().map(|g| g.len());
        // 터미널↔Claude 대응표는 PTY 를 죽이기 **전에** 찍는다 — 죽이면 Claude 도 죽고 레지스트리 파일이 사라진다(태스크 78).
        shutdown_step("claude-resume", || claude_resume::snapshot_for_shutdown(state));
        // 자식 **프로세스**부터 보낸다(좀비 셸/서버 방지, 설계 §16.8 + 태스크 17).
        shutdown_step("terminals", || commands::kill_all(state));
        shutdown_step("lsp", || commands::lsp_kill_all(state));
        shutdown_step("llm", || llm::llm_kill_all(state));
        shutdown_step("session-search-embed", session_search::session_embed_server_kill);
        shutdown_step("browser", || commands::browser_kill_all(app, state));
        // 녹화가 video 보다 먼저 — ffmpeg 를 kill 하면 mp4 가 깨진다. 여기선 `q` 로 마무리해 저장까지 한다.
        shutdown_step("record", || commands::record_shutdown(app));
        shutdown_step("video", || commands::video_kill_all(state));
        shutdown_step("hls", commands::hls_kill_all);
        shutdown_step("capture", commands::capture_release_all);
    } else {
        // setup 실패 등으로 manage 전에 끝난 경우 — 정리할 자식도 아직 없다.
        log::warn!("[shutdown] AppState 미등록 — 자식 프로세스 정리 생략");
    }
    // 원격 호스트 net — stdin 을 닫아 정상 종료를 청하고 2초까지 기다린 뒤 남으면 kill 한다. "보낸다"에서 끝내면
    // 업데이터가 이어서 덮어쓸 exe 가 아직 잠겨 있다(DOCS/remote-desktop-design.md §11.4). 창 닫기보다 앞이다.
    // 뷰어 net 이 먼저다 — 같은 exe 라 같은 이유로 기다리고, 이 PC 가 자기 자신에게 붙어 있을 때 호스트가 Bye 를 받고 끝난다.
    shutdown_step("remote-viewer-system-keys", remote_viewer_system_keys::remote_viewer_system_keys_shutdown);
    shutdown_step("remote-viewer", remote_viewer_link::viewer_net_shutdown);
    shutdown_step("remote", remote_host_link::host_net_shutdown);

    // 그다음 창. 팝업은 전용 헬퍼가, float-*/보조 창은 라벨로 판별해 한 번에 닫는다.
    // 창 정리는 자식 프로세스 종료 뒤에 해야 한다 — float 창의 Destroyed 훅이 close_session을
    // 부르는데, kill_all이 이미 레지스트리를 비워서 중복 종료가 no-op이 되기 때문이다.
    shutdown_step("popups", || commands::popup_kill_all(app));
    shutdown_step("windows", || {
        for (label, win) in app.webview_windows() {
            if is_secondary_window(&label) && win.close().is_ok() {
                closed += 1;
            }
        }
    });

    // 정상 종료 표시는 **반드시 맨 마지막**. 위 단계 도중에 죽으면 다음 실행이 "비정상 종료"로
    // 판정해야 한다 — mark_clean이 먼저 찍히면 사후 진단이 통째로 거짓말이 된다.
    shutdown_step("session", health::end_session);

    log::info!(
        "[shutdown] 자식 정리 완료 {}ms — 터미널 {} · LSP {} · 창 {}개 닫음", // i18n-ok: 로그
        t0.elapsed().as_millis(),
        fmt_count(n_term),
        fmt_count(n_lsp),
        closed,
    );
    // RunEvent::Exit 을 거치지 않고 바로 process::exit 하는 길(health 의 강제 종료·update_apply 의 설치 프로그램
    // 넘김)도 여기를 지나간다 — 위 정리 로그가 대기열에 남은 채 프로세스가 끝나지 않게 비운다.
    log_queue::drain_log_queue(std::time::Duration::from_secs(2));
}

/// 업데이터가 재실행하기 직전에 프론트가 await 하는 정리 커맨드(src/stores/updater.ts).
///
/// `relaunch()`는 `request_restart()` → 이벤트 루프 종료 → `RunEvent::Exit` → `exec` 순서라
/// 정리 자체는 아래 RunEvent 경로도 잡는다. 다만 그 시점엔 루프가 이미 내려가는 중이라 창
/// close 메시지가 펌프되지 않는다. 프론트가 미리 await 하면 정리가 **끝난 것을 확인한 뒤**
/// 새 프로세스가 뜬다(구·신 프로세스의 PTY·LSP가 겹치는 창이 사라진다).
///
/// `async` 필수 — kill_all이 자식 종료를 join으로 기다리므로 동기 커맨드로 두면 그 수백 ms
/// 동안 GTK 메인 루프가 멈춘다(terminal.rs spawn_terminate와 같은 이유).
#[tauri::command(async)]
fn prepare_relaunch(app: tauri::AppHandle) {
    shutdown_children(&app);
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // 업데이트 권한 도우미(예약 작업이 관리자 권한으로 띄운다)와 그 작업의 등록(설치 프로그램 훅) — 다른 도우미보다 먼저,
    // 창·플러그인·WebView2 를 올리기 전에 끝낸다(DOCS/windows-silent-update-design.md §6 · SU6).
    #[cfg(windows)]
    if let Some(code) = update_elevated_helper::run_update_elevated_helper() {
        std::process::exit(code);
    }
    #[cfg(windows)]
    if let Some(code) = update_task::run_update_task_registrar() {
        std::process::exit(code);
    }
    #[cfg(windows)]
    if let Some(code) = remote_input_task::run_remote_input_task_registrar() {
        std::process::exit(code);
    }
    // 로그온 화면 원격 접속의 켜기 · 끄기 승격 단계(GUI 가 UAC 로 띄운다) — 주인 확인 · 사본 · 서비스 등록 뒤 종료 코드로 끝난다.
    #[cfg(windows)]
    if let Some(code) = remote_logon_access::platform::run_remote_logon_access_mode() {
        std::process::exit(code);
    }
    // 원격 뷰어의 Win 키 훅 자식(창 없음) — 같은 프로세스의 창이 전경이면 그 프로세스 안 LL 훅이 키를 못 받는다(remote_viewer_system_keys.rs).
    #[cfg(windows)]
    if let Some(code) = remote_viewer_system_keys::remote_viewer_win_key_hook_child::run_remote_viewer_win_key_hook_child() {
        std::process::exit(code);
    }
    // 서비스 일괄 제어의 관리자 권한 도우미로 띄워진 경우 — 창·플러그인·로그 없이 일만 하고 끝낸다(pc_care/services.rs).
    #[cfg(windows)]
    if let Some(code) = pc_care::services::run_elevated_batch_helper() {
        std::process::exit(code);
    }
    // 디스크 용량 분석의 NTFS MFT 직독 관리자 권한 도우미 — 같은 모양(disk_scan/mft.rs).
    #[cfg(windows)]
    if let Some(code) = disk_scan::mft::run_mft_scan_helper() {
        std::process::exit(code);
    }
    // 리소스 모니터 [네트워크] 탭의 관리자 도우미 둘 — 송수신 바이트 ETW(pc_care/net_traffic.rs) · 연결 끊기(pc_care/net_connections.rs).
    #[cfg(windows)]
    if let Some(code) = pc_care::net_traffic::run_net_traffic_helper() {
        std::process::exit(code);
    }
    #[cfg(windows)]
    if let Some(code) = pc_care::net_connections::run_elevated_tcp_close_helper() {
        std::process::exit(code);
    }
    #[cfg(windows)]
    std::thread::spawn(disk_scan::mft::remove_stale_helper_results);

    // 클립보드 보정 (macOS): Finder/Launchpad로 띄운 .app 은 셸의 로케일(LANG/LC_*)을 물려받지
    // 못한다(터미널에서 직접 띄울 때만 상속). 그러면 CoreFoundation 의 +[NSString
    // defaultCStringEncoding] 이 UTF-8 이 아니라 MacRoman 으로 폴백하고, WKWebView 의 네이티브
    // Cmd+C(copy:)가 선택 텍스트를 그 인코딩으로 pasteboard 에 써 한글이 UTF-8→MacRoman 이중
    // 인코딩으로 깨진다("이제" → "Ïù¥Ï†ú"). CF/AppKit 이 인코딩을 캐시하기 전에 UTF-8 로케일을
    // 심어 항상 정상 동작하게 한다(§1 TERM·§3 IME 와 같은 "메뉴/Finder 실행 = 환경변수 없음" 부류).
    // 실측: 같은 바이너리를 LANG 없이 vs LANG=UTF-8 로 띄워 pbpaste|xxd 로 확인 — DOCS/TROUBLESHOOTING.md §7.
    #[cfg(target_os = "macos")]
    {
        let empty = |k: &str| std::env::var_os(k).map_or(true, |v| v.is_empty());
        if empty("LANG") && empty("LC_ALL") && empty("LC_CTYPE") {
            std::env::set_var("LC_CTYPE", "UTF-8");
        }
    }

    // IME 보정 (Linux/X11): GNOME 메뉴·세션에서 앱을 띄우면 GTK_IM_MODULE 가 비어 있어
    // WebKitGTK 의 한글(IME) 조합이 깨진다(같은 바이너리도 터미널에서 직접 띄우면 정상).
    // GTK init 전에(=Tauri 빌드 전에) 시스템 기본 입력기 ibus 를 명시해 항상 동일 동작하게 한다.
    #[cfg(target_os = "linux")]
    {
        let empty = |k: &str| std::env::var_os(k).map_or(true, |v| v.is_empty());
        if empty("GTK_IM_MODULE") {
            std::env::set_var("GTK_IM_MODULE", "ibus");
        }
        if empty("XMODIFIERS") {
            std::env::set_var("XMODIFIERS", "@im=ibus");
        }
        if empty("QT_IM_MODULE") {
            std::env::set_var("QT_IM_MODULE", "ibus");
        }
        // 앱이 받는 FFmpeg(정적 빌드)는 fontconfig 설정이 어디 있는지 몰라 자막 글꼴을 못 찾는다. 배포판이 늘 쓰는 자리를 알려 준다.
        if empty("FONTCONFIG_FILE") && std::path::Path::new("/etc/fonts/fonts.conf").is_file() {
            std::env::set_var("FONTCONFIG_FILE", "/etc/fonts/fonts.conf");
        }
        // WebKitGTK 가 NVIDIA 등 일부 GPU/드라이버에서 DMABUF 렌더러로 웹뷰 렌더러 프로세스를
        // 크래시(화면이 통째로 까맣게 먹통)시키는 사례가 잦다. DMABUF 렌더러를 끄면 안정화된다
        // (약간의 가속 손실 — 터미널 WebGL 렌더러는 어차피 Linux에서 끈다). GTK init 전에 설정.
        if empty("WEBKIT_DISABLE_DMABUF_RENDERER") {
            std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1");
        }
    }

    let context = tauri::generate_context!();
    let has_e2e_env = ["GPV_DATA_DIR", "GPV_WEBVIEW_DIR", "GPV_E2E_CDP_PORT"]
        .iter()
        .any(|k| std::env::var_os(k).is_some());
    if e2e_env_on_installed_identifier(cfg!(debug_assertions), &context.config().identifier, has_e2e_env) {
        // 한 줄로 둔다 — 여러 줄 문자열은 줄마다 로그 매크로로 인식되지 않아 i18n 가드에 걸린다(개발자용 stderr).
        eprintln!("[e2e] 이 디버그 exe 는 설치본 identifier({INSTALLED_IDENTIFIER})로 빌드됐다 — 띄우면 설치본의 로그·세션·캐시를 쓴다. tests/e2e/shard.mjs 가 .dev 설정으로 다시 빌드한다(또는 npm run dev:app).");
        std::process::exit(3);
    }

    install_panic_hook();

    let builder = tauri::Builder::default();
    // 같은 identifier 로 두 번 뜨면 두 프로세스가 각자 메모리 사본으로 projects.json·settings.json 을 통째로
    // 덮고 session.json·배경 fetch·터미널 복원도 겹친다. 저장마다 파일 락을 거는 대신 두 번째 실행을 시작
    // 시점에 첫 창으로 넘기고 끝낸다(DOCS/rea-takeaways-design.md 보류 E). 첫 플러그인이어야 다른 플러그인
    // 초기화 전에 빠진다. 릴리스만 — e2e 샤드는 .dev identifier 로 앱 여럿을 일부러 나란히 띄운다.
    // 업데이트 재실행(relaunch)은 RunEvent::Exit 에서 잠금이 풀린 뒤 exec 하므로 막히지 않는다.
    #[cfg(all(desktop, not(debug_assertions)))]
    let builder = builder.plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
        if let Some(win) = app.get_webview_window("main") {
            // 실패해도 할 수 있는 게 없다 — 두 번째 프로세스는 어차피 곧 끝나고 첫 창은 그대로 산다.
            let _ = win.unminimize();
            let _ = win.show();
            focus_window(&win);
        }
    }));
    let result = builder
        .plugin(tauri_plugin_process::init())
        // 화면 캡쳐(Ctrl+Shift+X)·녹화(Ctrl+Shift+Alt+X)·원격 긴급 끊기(Ctrl+Alt+Shift+F12) 전역 단축키. 등록은 setup에서 하고, 여기선 눌림만 받는다.
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, shortcut, event| {
                    if event.state() == tauri_plugin_global_shortcut::ShortcutState::Pressed {
                        use remote_host_panic_stop::GlobalHotkeyAction;
                        match remote_host_panic_stop::global_hotkey_action(shortcut.key, shortcut.mods) {
                            Some(GlobalHotkeyAction::Capture) => commands::run_capture(app, commands::CaptureMode::Capture),
                            Some(GlobalHotkeyAction::Record) => commands::record_hotkey(app),
                            Some(GlobalHotkeyAction::RemoteHostPanicStop) => remote_host_panic_stop::stop_remote_host_sessions_now(app),
                            None => log::warn!("[capture] global shortcut {shortcut:?} has no action"),
                        }
                    }
                })
                .build(),
        )
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_dialog::init())
        // 등록만 되어 있고 이 앱 코드는 더 이상 쓰지 않는다(capabilities/default.json의
        // "store:default" 때문에 남겨 둔다). **사용자 데이터 저장에 다시 쓰지 마라** —
        // 이 플러그인의 save는 비원자적 fs::write라 정전 시 파일이 깨진다.
        // 영속화는 state.rs의 load_json/save_json(tmp+rename)을 쓴다.
        .plugin(tauri_plugin_store::Builder::new().build())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        // 폴더 창 썸네일 — `<img src>` 로 바로 받는다(IPC·base64 를 타지 않는다). 토큰·허용 루트 검사는
        // 처리기가 한다(commands/thumb_protocol.rs). CSP img-src 에 이 스킴이 있어야 뜬다.
        .register_asynchronous_uri_scheme_protocol(commands::THUMB_SCHEME, commands::thumb_scheme_handler)
        // 오피스 도구 창의 페이지 · WASM · OS 글꼴 — 그 창의 요청에만 답한다(commands/office_app.rs).
        .register_asynchronous_uri_scheme_protocol(commands::OFFICE_APP_SCHEME, commands::office_app_scheme_handler)
        .setup(|app| {
            // 파일 로그(앱 로그 폴더) + stdout. log::error!·패닉·프론트 미처리 에러까지 한 파일에 모인다.
            // 무한 증가 방지: 10MB마다 회전하고 최신 8개 아카이브만 보존(= 활성 + 8 ≈ 최신 90MB).
            // 플러그인이 회전·시작 시점마다 오래된 것부터 지워 항상 "최신 내용"만 남긴다(KeepAll은 무한 누적).
            // 플러그인이 전역 로거를 직접 걸지 않게 split 으로 받아 log_queue 로 감싼다 — 플러그인(fern)의 쓰기 뮤텍스에
            // 메인 스레드까지 줄 섰던 2026-12-08 멈춤 때문이다(log_queue.rs 머리 주석). 그래서 setup 맨 처음이다.
            let (log_plugin, log_max_level, plugin_logger) = tauri_plugin_log::Builder::new()
                .level(log::LevelFilter::Info)
                // 의존 크레이트의 연결/핸드셰이크 INFO 노이즈를 잘라낸다. 이게 없으면 알림 1건마다
                // 6줄씩 쌓이는 zbus SASL 핸드셰이크가 로그를 채워 정작 앱 신호가 묻힌다
                // — 2026-08 OOM 사건 당시 5주치 로그 160줄 중 84줄(52%)이 zbus였고
                // 앱 자신의 기록은 "시작 v0.x" 9줄이 전부라 사후 진단이 불가능했다.
                .level_for("zbus", log::LevelFilter::Warn)
                .level_for("tracing", log::LevelFilter::Warn)
                .level_for("hyper", log::LevelFilter::Warn)
                .level_for("reqwest", log::LevelFilter::Warn)
                .level_for("rustls", log::LevelFilter::Warn)
                .level_for("notify", log::LevelFilter::Warn)
                .level_for("notify_debouncer_full", log::LevelFilter::Warn)
                // GNOME Wayland 에는 data-control 프로토콜이 없어 arboard 가 클립보드를 열 때마다 "X11 로 내려간다"는 WARN 을 찍는다.
                // 원격 뷰어의 클립보드 동기화가 0.4초마다 여니 접속 중 로그의 9할이 이 줄이었다(2026-12-20 VM: 3분 반에 562줄 중 514줄).
                .level_for("arboard", log::LevelFilter::Error)
                .max_file_size(10_000_000)
                .rotation_strategy(tauri_plugin_log::RotationStrategy::KeepSome(8))
                // 줄 머리는 QueuedLogger 가 호출 시각으로 이미 붙였다 — 플러그인이 또 붙이면 두 번 찍히고 시각도 "쓴 시각"이 된다.
                .format(|out, message, _record| out.finish(format_args!("{message}")))
                .split(app.handle())?;
            app.handle().plugin(log_plugin)?;
            log_queue::install_queued_logger(plugin_logger, log_max_level)?;
            // 크래시 로그 경로 확정(패닉 훅이 여기에 남긴다) + 시작 로그.
            if let Ok(dir) = app.path().app_log_dir() {
                let _ = std::fs::create_dir_all(&dir);
                let _ = CRASH_LOG.set(dir.join("panic.log"));
                // 무한 증가 차단 — 패닉 로그 1세대 보존 + 로그 폴더 총량 상한(best-effort).
                commands::prune_logs(&dir);
            }
            // Windows 토스트 알림이 앱 아이콘으로 뜨도록 프로세스 AUMID를 식별자에 맞춘다.
            // 설치본은 NSIS가 같은 AUMID·아이콘의 시작메뉴 바로가기를 등록 → 토스트가 그 아이콘을
            // 사용한다. dev는 바로가기가 없어 일반 아이콘이 정상 — 실제 아이콘은 설치본에서 확인.
            #[cfg(windows)]
            set_app_user_model_id("com.greathoon.gitpervisor");
            #[cfg(windows)]
            console_close_focus::watch_console_close();
            // 첫 PTY 생성(term_open)보다 반드시 앞이어야 한다 — portable-pty의 conpty.dll 로드는
            // lazy_static이라 프로세스당 1회뿐이고, 그때 DLL 검색 경로가 확정된다.
            #[cfg(windows)]
            let _ = install_bundled_conpty(app.handle());
            log::info!("Gitpervisor 시작 v{}", env!("CARGO_PKG_VERSION"));
            // 터미널 `gitpervisor` 명령(mac_shell_launcher.rs 머리 주석). 릴리스만 — dev 가 만들면 .dev 식별자를 가리켜 설치본 대신 dev 를 연다.
            #[cfg(all(target_os = "macos", not(debug_assertions)))]
            {
                let script = mac_shell_launcher::mac_shell_launcher_script(&app.config().identifier);
                let outcome = mac_shell_launcher::ensure_mac_shell_launcher(&mac_shell_launcher::mac_shell_launcher_dirs(), &script);
                log::info!("터미널 명령 gitpervisor: {outcome:?}");
            }
            // "갑자기 꺼짐" 조기경보 — 이전 세션이 비정상 종료였는지 먼저 판정하고(하트비트
            // 센티널), 이번 세션의 감시를 시작한다. systemd-oomd는 SIGKILL이라 종료 훅이
            // 돌지 않으므로 살아있는 동안 미리 적어 두는 것 말고는 진단할 방법이 없다.
            // 지난 세션 안내 문구(health/session.rs)가 여기서 만들어진다 — 그 전에 UI 언어를 정해 둔다.
            // 프런트도 첫 화면 전에 `ui_language_resolved`를 묻는데, IPC는 setup이 끝난 뒤에야 처리된다.
            i18n::apply_setting(&state::load_settings(app.handle()).ui_language);
            health::begin_session(app.handle(), env!("CARGO_PKG_VERSION"));
            health::spawn_watchdog(
                app.handle().clone(),
                env!("CARGO_PKG_VERSION").to_string(),
                chrono::Local::now().to_rfc3339(),
            );
            // UI 스레드 멈춤 감시 — 덤프는 하위 폴더에 둔다(로그 폴더 총량 정리 `prune_logs`가 덤프와 로그를 서로 밀어내지 않게).
            if let Ok(dir) = app.path().app_log_dir() {
                health::ui_stall::spawn(app.handle().clone(), dir.join("ui-stall"));
            }

            // 메인 창을 코드에서 생성한다 — 원격 디버깅 포트(CDP)는 debug 빌드에서만 열고
            // release 빌드에는 노출하지 않기 위함 (정적 config로는 빌드별 분기가 불가).
            let main_window = WebviewWindowBuilder::new(app, "main", WebviewUrl::default())
                // dev 인스턴스는 설치본과 동시에 뜰 수 있다(tauri.dev.conf.json이 identifier를
                // 갈라 데이터 디렉터리를 분리한다). 창 제목이 같으면 어느 쪽을 보고 있는지
                // 구분이 안 된다 — 설치본에 대고 디버깅하는 사고의 원인이 된다.
                .title(if cfg!(debug_assertions) {
                    "Gitpervisor (dev)"
                } else {
                    "Gitpervisor"
                })
                .inner_size(1440.0, 900.0)
                .min_inner_size(1100.0, 700.0)
                .center()
                // 샤드 테스트 앱이라도 `.focused(false)` 로 만들지 마라 — 한 번도 활성화되지 않은 창은
                // WebView2 내부 포커스를 영영 못 받아 Monaco 가 안 뜨고 peek·클립보드가 조용히 죽는다
                // (2026-09-17 실측, CDP 포커스 에뮬레이션으로도 안 메워진다). 생성 시 tao 는 SW_SHOW 만
                // 쓰고 Alt 주입(force_window_active)은 set_focus 경로에만 있다 — 그쪽은 focus_window 가 막는다.
                // OS 기본 타이틀바 제거 — 프론트의 커스텀 TitleBar로 대체 (리사이즈는 유지)
                .decorations(false)
                // OS 레벨 드래그-드롭을 끈다 — Windows(WebView2)에서 이게 켜져 있으면 OS 핸들러가
                // 웹뷰 안의 HTML5 drag&drop 이벤트를 가로채, PROJECTS 사이드바 드래그 정렬이 안 먹는다.
                // 앱은 OS 파일 드롭을 쓰지 않으므로(전부 다이얼로그/클릭) 꺼도 잃는 기능이 없다.
                .disable_drag_drop_handler()
                .background_color(tauri::window::Color(30, 31, 34, 255))
                .gpv_webview_env()
                // main webview의 window.open(localhost 프리뷰 iframe 포함) — wry 기본은 침묵
                // 차단이라 아무 반응이 없다 → 명시적 OS 위임으로 개선. 플로팅 승격은 금지:
                // 오프너 environment가 특권 프로필이라 팝업이 임의 사이트로 가면 특권 쿠키를
                // 공유하는 원격 창이 된다(06 설계 §3.2 — 별도 프로필 검토 후 후속).
                .on_new_window(|url, _features| {
                    if matches!(url.scheme(), "http" | "https") {
                        commands::open_external(url.as_str());
                    }
                    tauri::webview::NewWindowResponse::Deny
                })
                // 창/작업표시줄 아이콘을 런타임에 새 로고로 명시 설정 — Windows 아이콘 캐시나
                // exe 리소스 임베드 상태와 무관하게 살아 있는 창에 즉시 반영(dev·설치본 공통).
                .icon(tauri::image::Image::from_bytes(include_bytes!(
                    "../icons/128x128.png"
                ))?)?
                .build()?;
            // WebView2 렌더러/GPU/브라우저 프로세스가 죽으면 wry도 tauri도 아무 것도 하지 않아
            // 로그 한 줄 없이 "빈 창"만 남는다 — 최소한 원인을 남긴다(webview_guard 모듈 주석).
            // 다른 창(float/float-pool/aggregate/sysmon/doc)은 생성 지점이 5곳이라 이번엔 메인만
            // 건다. 메인 창이 곧 앱이고, 보조 창은 닫았다 다시 열면 복구된다.
            webview_guard::install(&main_window);

            let projects = state::load_projects(app.handle());
            let settings = state::load_settings(app.handle());
            let notes = state::load_notes(app.handle());
            let todos = state::load_todos(app.handle());
            let reports = state::load_reports(app.handle());
            // 저장된 git 경로를 부팅 시 적용 (이후 set_settings로 갱신)
            git::runner::set_git_override(settings.git_path.as_ref().map(PathBuf::from));
            match app.path().app_local_data_dir() {
                Ok(dir) => git::portable::init(&dir),
                Err(e) => log::warn!("[portable-git] 앱 데이터 경로 없음 — 받아 둔 git 을 쓰지 않는다: {e}"),
            }
            // 바인드만 하고 accept는 자기 스레드라 setup을 막지 않는다. 기본 꺼짐(DOCS/mcp-server-design.md).
            mcp::apply(app.handle(), &settings);
            app.manage(AppState::new(projects.clone(), settings, notes, todos, reports));
            // 안 쓰는 메모 이미지를 보관함으로, 30일 지난 보관함은 삭제 — 디스크를 훑으니 부팅을 막지 않게 따로 돈다
            // (DOCS/memo-todo-category-image-design.md §7.4).
            let note_images_handle = app.handle().clone();
            std::thread::spawn(move || commands::sweep_note_images(&note_images_handle));
            // 원격 접속 받기 — 한 번이라도 켠 적이 있을 때만(remote-host/host.json) 호스트 net 을 띄운다. 켜져 있는지는
            // net 이 자기 enabled 를 보고 정한다(DOCS/remote-desktop-design.md §3.2). AppState(ffmpeg 경로 설정) 뒤여야 한다.
            // 승인 요청의 OS 알림은 net 을 띄우기 전에 걸어 둔다 — 뜨자마자 온 요청도 놓치지 않게(§5.4).
            commands::notify_remote_host_approval_requests(app.handle());
            remote_host_link::start_if_enabled(app.handle());
            remove_leftover_cisco_openh264_dir(app.handle());
            // 재시작 때 이어서 열 Claude 세션 — 지난 기록을 읽고 20초 주기 스냅샷을 시작한다(태스크 78).
            claude_resume::start(app.handle());
            // LSP 유휴 서버 리퍼 — 10분 방치된 언어 서버 종료(태스크 17 §3.4).
            commands::lsp_spawn_idle_reaper(app.handle().clone());
            // 로컬 LLM 유휴 리퍼 — 10분 방치된 llama-server 종료(태스크 59 §3.3).
            llm::llm_spawn_idle_reaper(app.handle().clone());
            // DB 탐색기 — 연결 메타 로드 + 활성 연결 상태 (M6 §17)
            let db_conns = db::load_connections(app.handle());
            app.manage(db::DbState::new(db_conns));
            // 파일 감시 등록을 백그라운드 스레드로 미룬다. 재귀 감시 + 캐시 인덱싱이 거대 레포는
            // 레포당 수 초씩 걸려, 메인 스레드(setup)에서 하면 이벤트 루프가 시작도 못 해 시작 시
            // 창이 수십 초 멈춘다("응답 없음"). 등록 전까지는 수동/포커스 새로고침이 상태를 채운다.
            let watch_handle = app.handle().clone();
            std::thread::spawn(move || {
                for project in &projects {
                    watcher::register(&watch_handle, project);
                }
            });
            // 원격 최신상태 배경 fetch 스케줄러 — 주기 실행에 invoke가 없다 (태스크 04 §3.1).
            fetch_scheduler::spawn(app.handle().clone());
            // 샤드 테스트 앱이 Ctrl+Shift+X 를 쥐면 회차 중 재시작한 설치본이 단축키를 잃는다.
            if !is_e2e_shard_instance() {
                register_capture_hotkey(app.handle());
                // 디버그 빌드는 등록하지 않는다 — dev 앱과 설치본이 같은 조합을 두고 늘 한쪽이 실패한다(§5.4)
                #[cfg(not(debug_assertions))]
                remote_host_panic_stop::register_remote_host_panic_stop(app.handle());
            }
            Ok(())
        })
        // 앱 커맨드는 모든 창에 열려 있다(AppManifest 없음) — 원격 뷰어 창만은 이 가드가 허용 목록의 이름으로 좁힌다(§9.3).
        // `.invoke_handler` 를 한 번 더 부르면 이것을 통째로 갈아치운다 — 구조 테스트가 본다.
        .invoke_handler(remote_viewer_link::guard_remote_viewer_window_commands(tauri::generate_handler![
            commands::check_git,
            git::portable::git_portable_install,
            git::portable::git_mac_install_tools,
            commands::capture_trigger,
            commands::capture_current,
            commands::capture_overlay_ready,
            commands::capture_to_clipboard,
            commands::capture_cancel,
            commands::record_trigger,
            commands::record_start,
            commands::record_stop,
            commands::record_pause,
            commands::record_audio_devices,
            commands::record_default_dirs,
            commands::list_projects,
            commands::add_project,
            commands::create_project_folder,
            commands::update_project_path,
            commands::remove_project,
            commands::reorder_projects,
            commands::set_project_tags,
            commands::worktree_parents,
            commands::worktree_create,
            commands::worktree_remove,
            commands::get_statuses,
            commands::get_log,
            commands::code_map_scan,
            commands::get_branches,
            commands::get_commit_detail,
            commands::get_file_diff,
            commands::get_file_diffs,
            commands::read_file_base64,
            commands::stage_files,
            commands::unstage_files,
            commands::discard_files,
            commands::commit,
            commands::push,
            commands::pull,
            commands::fetch,
            fetch_scheduler::refresh_remotes,
            commands::get_settings,
            commands::set_settings,
            commands::ui_language_resolved,
            mcp::mcp_status,
            commands::open_in,
            commands::run_executable,
            commands::preview_local_url,
            commands::reveal_path,
            commands::reveal_in_repo,
            commands::list_dir,
            commands::list_dirs,
            commands::project_logo,
            commands::set_project_logo,
            commands::list_project_roots,
            commands::list_repo_files,
            commands::tree_files_by_ext,
            commands::tree_import_begin,
            commands::tree_import_chunk,
            commands::tree_import_finish,
            commands::tree_import_abort,
            commands::write_file,
            commands::create_dir,
            commands::create_file,
            commands::delete_path,
            commands::rename_path,
            commands::duplicate_path,
            commands::paste_clipboard_files,
            commands::path_properties,
            commands::path_dir_stats,
            commands::path_dir_stats_cancel,
            commands::move_path,
            commands::start_os_file_drag,
            commands::write_file_bytes,
            commands::file_stamp,
            commands::read_file_raw,
            commands::write_file_raw,
            commands::pdf_font_candidates,
            commands::font_read_raw,
            commands::open_external_url,
            commands::open_urls_in_chrome,
            commands::hyperv_available,
            commands::hyperv_list_vms,
            commands::hyperv_vm_action,
            commands::hyperv_connect,
            commands::hyperv_open_manager,
            commands::display_sleep_now,
            commands::xlsx_read_sheet,
            commands::xlsx_save_cells,
            commands::docx_read,
            commands::pptx_read,
            commands::office_read_media,
            commands::office_paragraph_text,
            commands::office_save_text,
            commands::ocr_image,
            commands::image_doc_read,
            commands::image_doc_write,
            commands::image_doc_move,
            commands::image_doc_delete,
            commands::image_library_get,
            commands::image_library_set,
            commands::asset_pick_file,
            commands::find_definition,
            commands::find_symbols,
            commands::find_references,
            commands::search_in_project,
            commands::format_source,
            commands::format_tool_status,
            commands::lint_file,
            commands::lsp_start,
            commands::lsp_send,
            commands::lsp_stop,
            commands::lsp_ensure,
            commands::get_notes,
            commands::add_memo,
            commands::update_memo,
            commands::delete_memo,
            commands::reorder_memos,
            commands::set_memo_category,
            commands::set_memo_favorite,
            commands::rename_memo_category,
            commands::write_memo_link,
            commands::note_image_put,
            commands::note_image_get,
            commands::image_encode_avif,
            commands::get_todos,
            commands::add_todo,
            commands::update_todo_text,
            commands::set_todo_done,
            commands::delete_todo,
            open_float_window,
            float_pool_warm,
            float_pool_ready,
            float_redock_begin,
            open_sysmon_window,
            open_aggregate_window,
            open_project_window,
            open_doc_window,
            prepare_relaunch,
            update_apply::update_download_and_launch_installer,
            update_apply::update_silent_path_available,
            update_apply::update_download_and_apply_silently,
            commands::term_open,
            commands::term_attach,
            commands::term_project,
            commands::term_shell,
            commands::term_write,
            commands::term_resize,
            commands::term_close,
            commands::term_paste,
            commands::fav_presets,
            commands::fav_list,
            commands::fav_thumb_token,
            commands::fav_read,
            commands::fav_open,
            commands::fav_delete,
            commands::fav_archive,
            commands::open_third_party_notices,
            commands::fav_extract,
            commands::fav_copy_files,
            commands::fav_start_os_drag,
            commands::fav_os_file_types,
            commands::preview_static_pages,
            commands::fav_rename,
            commands::fav_image_info,
            commands::fav_ocr_image,
            commands::fav_write_image,
            commands::browser_open,
            commands::browser_navigate,
            commands::browser_set_bounds,
            commands::browser_set_visible,
            commands::browser_back,
            commands::browser_forward,
            commands::browser_reload,
            commands::browser_stop,
            commands::browser_focus,
            commands::browser_blur,
            commands::browser_close,
            commands::browser_scan_dev_ports,
            commands::browser_clear_data,
            commands::http_request,
            commands::http_cancel,
            commands::opencode_status,
            commands::opencode_ensure,
            commands::figvisor_available,
            commands::figvisor_launch,
            commands::figvisor_open_project_file,
            commands::filmvisor_available,
            commands::filmvisor_launch,
            commands::filmvisor_open_project_file,
            commands::pdfvisor_available,
            commands::pdfvisor_launch,
            commands::pdfvisor_open_project_file,
            commands::office_apps_available,
            commands::office_app_launch,
            commands::office_app_open_project_file,
            commands::office_app_unsaved,
            commands::office_app_boot,
            commands::office_app_read_document,
            commands::office_app_save,
            commands::office_app_set_dirty,
            commands::office_app_document_replaced,
            commands::office_app_pick,
            commands::office_app_open_link,
            commands::office_app_set_fullscreen,
            commands::video_tool_status,
            commands::video_tool_ensure,
            commands::video_probe,
            commands::video_container_info,
            commands::video_hls_url,
            commands::video_export,
            commands::video_export_cancel,
            commands::video_fast_start_copy,
            commands::video_capture_frame,
            commands::video_extract_frames,
            commands::video_filmstrip,
            commands::video_waveform,
            commands::audio_cover_art,
            commands::get_target_sizes,
            commands::get_project_sizes,
            commands::clean_target,
            commands::scan_quarantined_tools,
            commands::clear_quarantine,
            commands::open_logs_folder,
            commands::get_log_status,
            commands::read_crash_log,
            commands::clear_crash_log,
            monitor::sys_metrics,
            monitor::sys_process_snapshot,
            monitor::kill_processes,
            sysinfo_static::sys_info_static,
            disk_scan::disk_scan_start,
            disk_scan::disk_scan_cancel,
            disk_scan::disk_scan_status,
            disk_scan::disk_children,
            disk_scan::disk_top_files,
            disk_scan::disk_treemap,
            disk_scan::disk_roots,
            disk_scan::delete::disk_delete_entry,
            disk_scan::open_grant::disk_open_grant,
            proc_icons::get_process_icons,
            // pc_care: health
            pc_care::disk_health::disk_health_list,
            pc_care::gpu_temp::gpu_temperatures,
            pc_care::cpu_temp::cpu_temperature,
            pc_care::crash_history::crash_history_list,
            // pc_care: startup
            pc_care::startup_items::startup_list,
            pc_care::startup_items::startup_set_enabled,
            pc_care::scheduled_tasks::scheduled_tasks_list,
            pc_care::scheduled_tasks::scheduled_task_set_enabled,
            pc_care::scheduled_tasks::scheduled_task_run,
            // pc_care: services
            pc_care::services::services_list,
            pc_care::services::services_control_batch,
            pc_care::services::service_set_start_type,
            // pc_care: programs
            pc_care::installed_apps::installed_apps_list,
            pc_care::installed_apps::installed_app_uninstall,
            pc_care::activex::activex_list,
            pc_care::activex::activex_remove,
            // pc_care: tools
            pc_care::file_locks::file_lockers,
            pc_care::net_connections::net_connections_list,
            pc_care::net_connections::net_connection_close,
            pc_care::net_names::net_resolve_hosts,
            pc_care::net_names::net_whois,
            pc_care::net_traffic::net_traffic_start,
            pc_care::net_traffic::net_traffic_stop,
            pc_care::cleanup::cleanup_scan,
            pc_care::cleanup::cleanup_run,
            claude_usage::claude_usage,
            codex_usage::codex_usage,
            claude_usage::last_agent_message,
            claude_sessions::agent_sessions_list,
            claude_sessions::agent_session_detail,
            claude_sessions::agent_session_reveal,
            session_search::session_search_query,
            session_search::session_search_status,
            session_search::session_search_semantic_query,
            session_search::session_search_model_download,
            session_search::session_search_model_delete,
            session_search::session_search_index_reset,
            claude_resume::agent_resume_take,
            claude_resume::agent_resume_forget,
            claude_term_model::agent_term_models,
            agent_chat::agent_chat_read,
            agent_chat::agent_chat_terms,
            agent_chat_assist::agent_chat_files,
            agent_chat_assist::agent_chat_find_file,
            agent_chat_assist::agent_chat_commands,
            term_ssh::term_ssh_sessions,
            commands::ssh_hosts_list,
            commands::ssh_host_save,
            commands::ssh_host_delete,
            commands::ssh_host_secret_state,
            commands::ssh_host_secret_set,
            commands::ssh_config_import_candidates,
            db::db_list_connections,
            db::db_save_connection,
            db::db_delete_connection,
            db::db_connect,
            db::db_disconnect,
            db::db_databases,
            db::db_tables,
            db::db_table_counts,
            db::db_query,
            db::db_table_meta,
            db::index_detail::db_index_fragmentation,
            db::db_explain,
            db::grid_edit::db_edit_target,
            db::grid_edit::db_update_row,
            db::grid_edit::db_delete_row,
            db::db_drop_table,
            db::db_insert_row,
            db::db_procedures,
            db::db_proc_params,
            db::erd_schema::erd_db_schema_read,
            commands::erd::erd_product_lines_list,
            commands::erd::erd_product_line_create,
            commands::erd::erd_product_line_update,
            commands::erd::erd_product_line_delete,
            commands::erd::erd_product_lines_reorder,
            commands::erd::erd_projects_list,
            commands::erd::erd_project_get,
            commands::erd::erd_project_create,
            commands::erd::erd_project_update,
            commands::erd::erd_project_delete,
            commands::erd::erd_project_duplicate,
            commands::erd::erd_project_new_version,
            commands::erd::erd_project_compare,
            commands::erd::erd_project_import,
            commands::erd::erd_project_sync_schema,
            commands::erd::erd_export_save,
            commands::erd::erd_table_create,
            commands::erd::erd_table_update,
            commands::erd::erd_table_delete,
            commands::erd::erd_tables_update,
            commands::erd::erd_column_create,
            commands::erd::erd_column_update,
            commands::erd::erd_column_delete,
            commands::erd::erd_columns_reorder,
            commands::erd::erd_relation_create,
            commands::erd::erd_relation_update,
            commands::erd::erd_relation_delete,
            commands::erd::erd_memo_create,
            commands::erd::erd_memo_update,
            commands::erd::erd_memo_delete,
            // 프로젝트(작업 관리) — DOCS/project-tasks-design.md §7.
            commands::pm::pm_list_projects,
            commands::pm::pm_get_project,
            commands::pm::pm_get_task_activity,
            commands::pm::pm_create_project,
            commands::pm::pm_update_project,
            commands::pm::pm_delete_project,
            commands::pm::pm_reorder_projects,
            commands::pm::pm_create_task,
            commands::pm::pm_change_tasks,
            commands::pm::pm_move_tasks,
            commands::pm::pm_delete_tasks,
            commands::pm::pm_restore_tasks,
            commands::pm::pm_add_comment,
            commands::pm::pm_edit_comment,
            commands::pm::pm_delete_comment,
            commands::pm::pm_save_view,
            commands::pm::pm_delete_view,
            commands::pm::pm_export_csv,
            commands::pm::pm_reorder_views,
            notifications::notify_set_secret,
            notifications::notify_has_secret,
            notifications::notify_external,
            notifications::notify_test,
            notifications::notify_os,
            health::health_snapshot,
            health::health_prev_session,
            reset_close_guard,
            // 로컬 LLM (태스크 59) — 커맨드는 commands/를 거치지 않고 llm 모듈 경로로 등록한다.
            llm::acquire::llm_status,
            llm::acquire::llm_runtime_ensure,
            llm::acquire::llm_model_download,
            llm::acquire::llm_download_cancel,
            llm::acquire::llm_model_delete,
            llm::chat::llm_chat,
            llm::chat::llm_cancel,
            llm::server::llm_stop,
            // 영상 자동 자막(태스크 72) — llm과 같이 모듈 경로로 등록. 다운로드 취소는 llm_download_cancel 재사용.
            stt::acquire::stt_status,
            stt::acquire::stt_runtime_ensure,
            stt::acquire::stt_model_download,
            stt::acquire::stt_model_delete,
            stt::transcribe::stt_transcribe,
            stt::transcribe::stt_transcribe_cancel,
            stt::store::caption_doc_load,
            stt::store::caption_doc_save,
            stt::subs::caption_export_subs,
            stt::subs_import::caption_import_subs,
            // 작업 리포트(태스크 60) — 히트맵·요약 입력·요약 저장.
            report::git_activity,
            report::commits_between,
            report::agent_prompts,
            report::report_get_all,
            report::report_set,
            report::report_delete,
            // 원격 데스크톱(DOCS/remote-desktop-design.md §9.2) — 뷰어 쪽 저장소와 호스트 쪽, 그 아래에 뷰어 창.
            commands::remote_viewer_identity,
            commands::remote_viewer_hosts,
            commands::remote_viewer_hosts_behind,
            commands::remote_viewer_add_host,
            commands::remote_viewer_edit_host,
            commands::remote_viewer_forget_host,
            commands::remote_host_status,
            commands::remote_host_config_get,
            commands::remote_host_config_set,
            commands::remote_host_address,
            commands::remote_host_peers,
            commands::remote_host_peer_add,
            commands::remote_host_peer_update,
            commands::remote_host_peer_remove,
            commands::remote_host_session_decide,
            commands::remote_host_session_stop,
            remote_host_link::remote_host_session_downgrade,
            commands::remote_host_audit_tail,
            remote_host_link::remote_host_file_audit_tail,
            remote_logon_access::remote_logon_access_status,
            remote_logon_access::remote_logon_access_set,
            remote_logon_lease::remote_host_logon_lease,
            // 뷰어 창(탭)을 여는 것(메인 창이 부른다)과, 그 창이 부를 수 있는 전부 — 아래 15개가 곧
            // remote_viewer_link::REMOTE_VIEWER_WINDOW_COMMANDS 다(구조 테스트가 둘을 맞춰 본다).
            commands::open_remote_viewer_window,
            commands::remote_viewer_bootstrap,
            commands::remote_viewer_window_attach,
            commands::remote_viewer_connect,
            commands::remote_viewer_input,
            commands::remote_viewer_frames_done,
            commands::remote_viewer_video_stats,
            commands::remote_viewer_screen_event,
            commands::remote_viewer_release_all,
            commands::remote_viewer_pause,
            commands::remote_viewer_resume,
            commands::remote_viewer_select_display,
            commands::remote_viewer_display_thumbnails,
            commands::remote_viewer_open_display_window,
            commands::remote_viewer_view_attach,
            commands::remote_viewer_lock_host,
            commands::remote_viewer_lock_on_end,
            commands::remote_viewer_set_display_mode,
            commands::remote_viewer_video_cursor,
            commands::remote_viewer_screen_request,
            commands::remote_viewer_screen_reset,
            commands::remote_viewer_screen_profile,
            commands::remote_viewer_disconnect,
            commands::remote_viewer_close_tab,
            commands::remote_viewer_move_tab_to_new_window,
            commands::remote_viewer_close_window,
            commands::remote_viewer_clipboard_sync,
            commands::remote_viewer_open_files,
            remote_viewer_snapshot::remote_viewer_save_snapshot,
            commands::fm_local_home,
            commands::fm_local_roots,
            commands::fm_local_list,
            commands::fm_local_mkdir,
            commands::fm_local_rename,
            commands::fm_local_trash,
            commands::fm_remote_open,
            commands::fm_prompt_answer,
            commands::fm_remote_close,
            commands::fm_remote_roots,
            commands::fm_remote_list,
            commands::fm_remote_mkdir,
            commands::fm_remote_rename,
            commands::fm_remote_delete,
            commands::fm_transfer_run,
            commands::fm_remote_zip_run,
            commands::fm_transfer_answer,
            commands::fm_transfer_cancel,
            commands::fm_dir_sizes,
            commands::fm_local_unzip,
        ]))
        .on_menu_event(|_app, _event| {
            #[cfg(target_os = "macos")]
            remote_viewer_menu::on_menu_event(_app, &_event);
        })
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::Focused(focused) = event {
                webview_guard::on_window_focus(window, *focused);
                #[cfg(target_os = "macos")]
                remote_viewer_menu::on_window_focused(window, *focused);
                if *focused {
                    commands::office_app_window_focused(window.label());
                    // 다음 [접속]의 새 탭이 마지막으로 본 뷰어 창에 붙는다
                    remote_viewer_link::note_viewer_window_focused(window.label());
                }
                // 클립보드 동기화는 포커스를 가진 뷰어 창의 보이는 탭에만 보낸다(§7.7)
                if remote_viewer_link::is_remote_viewer_window_label(window.label()) {
                    // 손잡이가 먼저다 — 아래의 포커스 기록이 Win 키 가로채기의 대상을 다시 정할 때 그 창을 찾는다. 창을 만들 때 이미
                    // 기억했지만 이벤트가 올 때마다 다시 적는다(값은 믿지 않으니 조건을 걸지 않는다 — remote_viewer_clipboard.rs)
                    remote_viewer_system_keys::remote_viewer_system_keys_remember_window(window);
                    remote_viewer_clipboard::note_viewer_window_focus(window.label(), *focused);
                }
                return;
            }
            if let tauri::WindowEvent::DragDrop(tauri::DragDropEvent::Drop { paths, .. }) = event {
                commands::office_app_files_dropped(window.app_handle(), window.label(), paths);
                return;
            }
            // 메인 창을 실수로 닫는 경로가 두 개 있다: 최대화 버튼 옆 X 오클릭, 그리고 Alt+F4.
            // 둘 다 지금까지는 **확인 없이** 빌드·dev 서버·AI 에이전트가 도는 터미널을 통째로
            // 종료시켰다. 잃을 게 실제로 있을 때(살아있는 PTY 세션)만 한 번 물어본다.
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                if window.label() != "main" {
                    // 오피스 도구 창 — 저장 안 한 문서가 있으면 묻고, 답이 올 때까지 닫지 않는다. 종료 정리가 닫는 중이면 막지 않는다:
                    // 메인 닫기 확인에서 이미 물었고, 막으면 메인 없이 이 창만 남아 프로세스가 끝나지 않는다.
                    if !SHUTDOWN_DONE.load(std::sync::atomic::Ordering::SeqCst) && commands::office_app_close_requested(window) {
                        api.prevent_close();
                        return;
                    }
                    // 이 창이 가진 브라우저 webview를 원하는 창(메인)으로 넘긴다 — 창과 같이 사라지지 않게.
                    // 닫힘 전에 해야 한다(Destroyed에선 webview가 이미 없다). browser.rs 모듈 주석.
                    commands::browser_window_closing(window.app_handle(), window.label());
                    return;
                }
                // 이미 물어봤으면 그냥 닫는다 — CLOSE_ASKED 주석 참고(막다른 골목 금지).
                if !claim_close_ask() {
                    return;
                }
                let live = window.try_state::<AppState>().map_or(0, |s| {
                    s.terminals
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .len()
                });
                // 이 PC 로 들어온 원격 세션(동시에 하나) — 닫으면 끊기고 앱을 다시 켤 때까지 원격으로는 못 들어온다
                let remote_hosting = usize::from(remote_host_link::remote_host_session_now().is_some());
                // 저장 안 한 문서가 있는 오피스 도구 창 — 메인과 함께 닫히므로(is_secondary_window) 여기서 묻지 않으면 말없이 사라진다
                let office_unsaved = commands::office_app_unsaved_names();
                if live == 0 && remote_hosting == 0 && office_unsaved.is_empty() {
                    // 물어보지 않았으므로 표식을 되돌린다(다음 X도 정상 판정되게).
                    CLOSE_ASKED.store(false, std::sync::atomic::Ordering::SeqCst);
                    return;
                }
                api.prevent_close();
                // 메인 창에만 보낸다 — 플로팅/모아보기 창은 확인 UI(ConfirmHost)가 없다. 모양은 App.tsx 의 `AppCloseRequest`.
                let _ = window.emit_to("main", "app://close-requested", serde_json::json!({ "terminals": live, "remoteHosting": remote_hosting, "officeUnsaved": office_unsaved }));
                return;
            }
            if let tauri::WindowEvent::Destroyed = event {
                let label = window.label();
                if label != "main" {
                    commands::browser_window_destroyed(window.app_handle(), label);
                    shutdown_step("office-app-close", || commands::office_app_window_destroyed(label));
                    // 파일 매니저 창이었으면 그 창의 원격 연결 · 전송 · 질문을 접는다(file_manager/mod.rs). 아니면 할 일이 없다.
                    shutdown_step("file-manager-close", || file_manager::fm_window_destroyed(label));
                }
                if label == "main" {
                    // 메인 창이 닫히면 자식 자원을 전부 정리한다(좀비 셸 방지, 설계 §16.8).
                    // 순서·재진입 방지는 shutdown_children 한 곳에 모여 있다.
                    shutdown_children(window.app_handle());
                } else if label.starts_with(FLOAT_POOL_PREFIX) {
                    // 풀 창 — 터미널로 배정됐으면 그 PTY만 종료, 문서 창으로 배정됐거나
                    // 미claim(숨김 대기 중 소멸)이면 목록 정리만(문서 창엔 죽일 PTY가 없다).
                    // **float 분기보다 먼저** 와야 한다(라벨이 float-로도 시작).
                    shutdown_step("float-pool-close", || {
                        let claimed = {
                            let mut pool =
                                FLOAT_POOL.lock().unwrap_or_else(|e| e.into_inner());
                            pool.ready.retain(|l| l != label);
                            pool.claims.remove(label)
                        };
                        if let Some(pane_id) =
                            claimed.as_ref().and_then(PoolClaim::pty_pane_id)
                        {
                            if let Some(state) = window.try_state::<AppState>() {
                                close_unless_redocking(state.inner(), pane_id);
                            }
                        }
                    });
                } else if let Some(term_id) = label.strip_prefix(FLOAT_LABEL_PREFIX) {
                    // 플로팅 터미널 창이 닫히면 그 세션의 PTY만 종료한다(나머지는 메인이 유지).
                    //
                    // 이 훅은 **메인 이벤트 루프 위에서** 돈다. 여기서 패닉이 새면 위쪽 main 분기와
                    // 달리 감싸는 catch_unwind가 없어 프로세스가 통째로 abort하고, 그러면 메인 창의
                    // PTY·LSP·브라우저 자식이 전부 고아로 남는다(2026-08-01 누수 경로). main 분기는
                    // shutdown_children이 내부적으로 shutdown_step으로 격리하는데 이쪽만 빠져 있었다.
                    // try_state를 쓰는 이유도 같다 — state()는 상태 미등록 시 패닉한다.
                    shutdown_step("float-close", || {
                        if let Some(state) = window.try_state::<AppState>() {
                            close_unless_redocking(state.inner(), term_id);
                        }
                    });
                } else if label == "sysmon" {
                    // 디스크 스캔은 이 창 전용 — 닫히면 진행 중 스캔을 취소하고 결과(arena
                    // 수십 MB)를 반환한다(disk_scan 설계 §2.4). 다시 열면 재스캔.
                    shutdown_step("sysmon-close", || {
                        if let Some(state) = window.try_state::<AppState>() {
                            state
                                .disk_scan
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .reset();
                        }
                    });
                } else if label == "aggregate" {
                    // 모아보기 창의 "꺼짐"은 여기서 메인에 알린다. 그 창의 beforeunload가 보내던
                    // 이벤트는 창이 죽는 중의 비동기 IPC라 유실됐고, 그러면 메인이 터미널을 "다른
                    // 창에서 표시 중"으로 접은 채 갇힌다(lib/aggregate-window.ts § 열림 상태).
                    // PTY는 건드리지 않는다 — 메인이 다시 이어받는다.
                    // `shutdown` = 종료 정리가 닫은 것 — 메인은 그때 "사용자가 닫음"으로 기록하지 않아야
                    // 다음 실행에서 이 창을 되살린다(태스크 78 D3).
                    shutdown_step("aggregate-close", || {
                        let shutdown = SHUTDOWN_DONE.load(std::sync::atomic::Ordering::SeqCst);
                        let _ = window.emit_to(
                            "main",
                            "aggregate-window://state",
                            serde_json::json!({ "open": false, "shutdown": shutdown }),
                        );
                    });
                } else if let Some(project_id) = label.strip_prefix(PROJECT_WINDOW_LABEL_PREFIX) {
                    // 프로젝트 창의 "꺼짐" — 모아보기 창과 같은 이유로 여기서 알린다(창 자신의 beforeunload 는 유실된다).
                    // 메인 **과 모아보기 창** 둘 다 들어야 한다: 그 프로젝트 터미널을 원래 주인이 다시 붙인다. PTY 는 그대로다.
                    shutdown_step("project-window-close", || {
                        let shutdown = SHUTDOWN_DONE.load(std::sync::atomic::Ordering::SeqCst);
                        let _ = window.app_handle().emit(
                            "project-window://state",
                            serde_json::json!({ "projectId": project_id, "open": false, "shutdown": shutdown }),
                        );
                    });
                } else if remote_viewer_link::is_remote_viewer_window_label(label) {
                    // 창을 닫으면 페이지는 끊기를 부르지 못한다 — 그 창의 탭(뷰어 net)을 여기서 전부 끝낸다(§11.4). 다른 창의 탭은 그대로다.
                    // 세션을 떼어 내기만 하고 net 의 종료는 다른 스레드가 기다린다(이 훅은 메인 이벤트 루프다).
                    shutdown_step("remote-viewer-close", || remote_viewer_link::viewer_window_destroyed(label));
                }
            }
        })
        // `.run(context)`는 `build(context)?.run(|_, _| {})`의 축약이라 RunEvent를 못 받는다.
        // build/run을 갈라 이벤트 루프 종료를 직접 잡는다 — 업데이터 재시작은 창 Destroyed 없이
        // 여기만 지나가므로(shutdown_children 주석 §3) 이 경로가 없으면 재시작 때 자식이 남는다.
        // build()가 돌려주는 Err는 예전 `.run()`이 돌려주던 Err와 동일하다(setup 실패는 build가
        // 아니라 RunEvent::Ready에서 패닉 → 전역 패닉 훅이 crash 로그에 남긴다). 따라서 아래
        // 실패 처리(append_crash_log + exit 1)는 이전과 정확히 같은 조건에서 돈다.
        .build(context);
    match result {
        Ok(app) => app.run(|app, event| {
            if matches!(event, tauri::RunEvent::Exit) {
                shutdown_children(app);
                log_queue::drain_log_queue(std::time::Duration::from_secs(2));
            }
        }),
        Err(e) => {
            let when = chrono::Local::now().to_rfc3339();
            log::error!("Tauri 런타임 실행 실패: {e:?}");
            append_crash_log(&format!("\n===== RUNTIME FAILURE @ {when} =====\n{e:?}\n"));
            eprintln!("error while running tauri application: {e:?}");
            log_queue::drain_log_queue(std::time::Duration::from_secs(2));
            std::process::exit(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;

    #[test]
    fn e2e_env_refused_only_on_debug_installed_identifier() {
        assert!(e2e_env_on_installed_identifier(true, INSTALLED_IDENTIFIER, true));
        // .dev 빌드·환경변수 없음·릴리스는 그대로 뜬다.
        assert!(!e2e_env_on_installed_identifier(true, "com.greathoon.gitpervisor.dev", true));
        assert!(!e2e_env_on_installed_identifier(true, INSTALLED_IDENTIFIER, false));
        assert!(!e2e_env_on_installed_identifier(false, INSTALLED_IDENTIFIER, true));
    }

    /// 종료 정리는 경로가 여럿이라(창 Destroyed / RunEvent::Exit / 업데이터 커맨드)
    /// 반드시 한 번만 돌아야 한다 — kill_all이 join으로 기다리므로 중복은 종료 지연이 된다.
    #[test]
    fn shutdown_is_claimed_only_once() {
        let done = AtomicBool::new(false);
        assert!(claim_shutdown(&done), "첫 호출은 정리를 수행해야 한다");
        assert!(!claim_shutdown(&done), "두 번째 호출은 건너뛰어야 한다");
        assert!(!claim_shutdown(&done));
    }

    /// 두 종료 경로가 동시에 들어와도(예: Destroyed가 다른 스레드에서 처리되는 런타임)
    /// 정확히 하나만 통과해야 한다. `load`+`store`였다면 여기서 깨진다.
    #[test]
    fn concurrent_shutdown_claims_exactly_one_winner() {
        static DONE: AtomicBool = AtomicBool::new(false);
        let winners: usize = std::thread::scope(|s| {
            let hs: Vec<_> = (0..8)
                .map(|_| s.spawn(|| usize::from(claim_shutdown(&DONE))))
                .collect();
            hs.into_iter().map(|h| h.join().unwrap()).sum()
        });
        assert_eq!(winners, 1, "정리는 정확히 한 경로만 수행해야 한다");
    }

    /// 메인이 사라지면 같이 닫아야 하는 창 / 아닌 창.
    /// 특히 `aggregate`가 float 접두사에 걸리면 Destroyed 훅의 float 분기가 살아있는 PTY를
    /// 죽인다(모아보기 창은 메인의 PTY에 붙기만 한다) — 라벨을 바꿀 때 여기서 걸린다.
    #[test]
    fn secondary_window_labels() {
        assert!(is_secondary_window("float-abc123"));
        assert!(is_secondary_window("sysmon"));
        assert!(is_secondary_window("aggregate"));
        assert!(is_secondary_window(commands::REC_FRAME_LABEL));
        assert!(is_secondary_window(commands::CAPTURE_OVERLAY_LABEL), "숨긴 채 상주하는 캡쳐 오버레이가 남으면 프로세스가 안 끝난다");
        assert!(
            is_secondary_window("doc-abc"),
            "문서 창만 남아 앱이 안 닫히면 안 된다"
        );
        assert!(!"doc-abc".starts_with(FLOAT_LABEL_PREFIX));
        assert!(!is_secondary_window("main"), "메인은 대상이 아니다");
        assert!(
            !is_secondary_window("gpv-popup-1"),
            "팝업은 popup_kill_all이 맡는다"
        );
        assert!(!"aggregate".starts_with(FLOAT_LABEL_PREFIX));
        assert!(!"sysmon".starts_with(FLOAT_LABEL_PREFIX));
        // 원격 뷰어 창: 메인과 같이 닫히되, float 분기(라벨 뒷부분을 PTY id 로 본다)에도 문서 창 풀에도 걸리지 않아야 한다
        for viewer in ["remote-viewer-1", "remote-viewer-12"] {
            assert!(remote_viewer_link::is_remote_viewer_window_label(viewer));
            assert!(is_secondary_window(viewer), "뷰어 창만 남으면 앱이 안 닫히고 뷰어 net 이 산다");
            assert!(!viewer.starts_with(FLOAT_LABEL_PREFIX) && !viewer.starts_with(DOC_LABEL_PREFIX));
        }
        let stem = remote_viewer_link::REMOTE_VIEWER_WINDOW_LABEL_STEM;
        assert!(!stem.starts_with(FLOAT_LABEL_PREFIX) && !stem.starts_with(DOC_LABEL_PREFIX));
        // 오피스 도구 창: 메인과 같이 닫히되 float · 문서 창 분기에 걸리지 않아야 한다
        assert!(is_secondary_window("office-app-sheetvisor-3"));
        assert!(!"office-app-sheetvisor-3".starts_with(FLOAT_LABEL_PREFIX) && !"office-app-sheetvisor-3".starts_with(DOC_LABEL_PREFIX));
        // 프로젝트 창: 메인과 같이 닫히되 float 분기에 걸려 그 프로젝트 PTY 를 죽이면 안 된다(모아보기 창과 같은 이유)
        let project = project_window_label("0b6c1c62-7d0e-4d2a-9a51-2f3c4d5e6f70").expect("UUID 는 라벨이 된다");
        assert!(is_secondary_window(&project));
        assert!(!project.starts_with(FLOAT_LABEL_PREFIX) && !project.starts_with(DOC_LABEL_PREFIX));
        assert!(!PROJECT_WINDOW_LABEL_PREFIX.starts_with(FLOAT_LABEL_PREFIX));
    }

    /// 라벨에 못 쓰는 문자(`.`·공백·한글)와 라벨에서 도로 떼어 쓸 때 어긋나는 `/`·`:` 는 거절한다.
    #[test]
    fn project_window_label_rejects_unsafe_ids() {
        assert_eq!(project_window_label("abc-1_2").as_deref(), Some("project-abc-1_2"));
        for bad in ["", "a b", "a.b", "a/b", "a:b", "프로젝트"] {
            assert_eq!(project_window_label(bad), None, "{bad:?}");
        }
    }

    /// 지난 자리는 지금 모니터와 가로 100px 이상 겹치고 제목줄이 그 모니터 안일 때만 쓴다(태스크 78 D3).
    #[test]
    fn aggregate_geom_needs_100px_on_some_monitor() {
        let g = |x, y, w, h| SavedWindowGeom { x, y, w, h, maximized: false };
        // 주 모니터 1920×1080 + 왼쪽 보조 모니터 2560×1440(배율이 달라 물리 좌표가 음수다).
        let mons = [(0, 0, 1920, 1080), (-2560, -200, 2560, 1440)];
        assert!(geom_on_screen(&g(100, 100, 1100, 720), &mons));
        assert!(geom_on_screen(&g(-2000, 0, 1100, 720), &mons), "보조 모니터");
        assert!(geom_on_screen(&g(1820, 980, 1100, 720), &mons), "딱 100px 겹침");
        assert!(!geom_on_screen(&g(1821, 100, 1100, 720), &mons), "가로 99px");
        assert!(geom_on_screen(&g(100, 1048, 1100, 720), &mons), "제목줄 32px 가 화면 맨 아래에 걸림 — 끌어올 수 있다");
        assert!(!geom_on_screen(&g(100, 1049, 1100, 720), &mons), "제목줄이 화면 아래로 잘림");
        // 위에 있던 모니터를 뺐다 — 창 아래 100px 만 주 모니터에 걸치고 제목줄은 화면 밖.
        assert!(!geom_on_screen(&g(200, -900, 1100, 1000), &[(0, 0, 1920, 1080)]), "제목줄이 화면 위로 나감");
        assert!(!geom_on_screen(&g(5000, 100, 1100, 720), &mons), "뺀 모니터 자리");
        assert!(!geom_on_screen(&g(100, 100, 50, 50), &mons), "너무 작으면 100px 이 안 된다");
        assert!(!geom_on_screen(&g(100, 100, 1100, 720), &[]), "모니터 목록을 못 읽으면 기본 자리");
        // 최대화된 창은 모니터보다 8px 씩 크게 걸친다(Windows).
        assert!(geom_on_screen(&g(-8, -8, 1936, 1096), &mons));
        assert!(!geom_on_screen(&g(i32::MAX, i32::MAX, u32::MAX, u32::MAX), &mons), "넘침 없이 거절");
    }

    /// 풀 창 하나가 두 종류를 받는다(태스크 73) — **문서 창을 닫을 때 PTY를 죽이면 안 된다.**
    /// 라벨이 `float-pool-`(→`float-`)로 시작하므로, 배정 내용을 안 보면 Destroyed 훅이 docId를
    /// paneId로 착각해 엉뚱한 세션을 종료시킬 자리다.
    #[test]
    fn pool_claim_closes_pty_only_for_terminal_windows() {
        assert_eq!(
            PoolClaim::Float("pane-a".into()).pty_pane_id(),
            Some("pane-a")
        );
        assert_eq!(
            PoolClaim::Doc {
                doc_id: "abc123".into()
            }
            .pty_pane_id(),
            None,
            "문서 창엔 죽일 PTY가 없다"
        );
    }

    /// 문서 창 싱글턴 — 라벨이 `doc-<id>`가 아니게 되면서 Tauri 의 라벨 싱글턴을 못 쓰므로
    /// 배정 장부로 본다. 이게 없으면 폴더·리포트·로그 창이 누를 때마다 하나씩 늘어난다.
    #[test]
    fn pool_doc_claim_is_singleton_per_doc() {
        let mut claims = std::collections::HashMap::new();
        claims.insert(
            "float-pool-1".to_string(),
            PoolClaim::Float("pane-a".into()),
        );
        claims.insert(
            "float-pool-2".to_string(),
            PoolClaim::Doc {
                doc_id: "report".into(),
            },
        );
        assert_eq!(
            pool_label_for_doc(&claims, "report").as_deref(),
            Some("float-pool-2")
        );
        assert_eq!(
            pool_label_for_doc(&claims, "other"),
            None,
            "다른 문서는 새 창을 얻는다"
        );
        assert_eq!(
            pool_label_for_doc(&claims, "pane-a"),
            None,
            "터미널 배정을 docId로 잘못 집으면 분리 창에 문서를 덮어쓴다"
        );
    }

    /// 되돌리기 우회는 **1회성**이다. 등록이 남으면 그 뒤 진짜로 닫은 플로팅 창의 PTY가
    /// 정리되지 않아 셸이 고아로 남는다 — 미등록 id는 당연히 기존 동작(close_session)이다.
    #[test]
    fn redock_skip_is_consumed_once() {
        let mut skip = std::collections::HashSet::new();
        skip.insert("pane-a".to_string());
        assert!(take_redock_skip(&mut skip, "pane-a"), "등록된 id는 PTY를 유지한다");
        assert!(
            !take_redock_skip(&mut skip, "pane-a"),
            "두 번째 닫기는 정상 정리해야 한다"
        );
        assert!(
            !take_redock_skip(&mut skip, "pane-b"),
            "등록한 적 없는 id는 우회 대상이 아니다"
        );
    }

    /// 닫기 확인은 **한 번만** 묻고, 두 번째 요청은 통과시킨다.
    ///
    /// 웹뷰가 굳어 확인 응답이 영영 안 오면 X를 눌러도 앱이 안 닫히는 막다른 골목이 된다 —
    /// 작업을 지키려고 넣은 확인이 오히려 강제 종료(=정리 훅 미실행)를 부르면 본말전도다.
    /// 취소 후에는 다시 물어야 한다(안 그러면 그다음 오클릭이 확인 없이 통과한다).
    #[test]
    fn close_ask_is_claimed_once_then_lets_through() {
        use std::sync::atomic::Ordering;
        CLOSE_ASKED.store(false, Ordering::SeqCst);
        assert!(claim_close_ask(), "첫 닫기 요청은 물어봐야 한다");
        assert!(!claim_close_ask(), "두 번째는 그냥 닫아야 한다");
        reset_close_guard();
        assert!(claim_close_ask(), "취소 후에는 다시 물어봐야 한다");
        CLOSE_ASKED.store(false, Ordering::SeqCst); // 다른 테스트에 영향 주지 않게 복원
    }

    /// 한 단계가 패닉해도 나머지 단계가 계속 돌아야 한다(정리는 "가능한 만큼 최대한").
    #[test]
    fn shutdown_step_swallows_panic() {
        let mut after = false;
        shutdown_step("panicking", || panic!("일부러"));
        shutdown_step("next", || after = true);
        assert!(after, "앞 단계 패닉이 뒤 단계를 막으면 안 된다");
    }

    #[test]
    fn fmt_count_marks_unknown() {
        assert_eq!(fmt_count(Some(3)), "3");
        assert_eq!(fmt_count(None), "?", "락 실패는 0이 아니라 미상으로 남긴다");
    }

    /// 구조 가드가 걷는 소스 루트 — 메인 `src/` 와 원격 크레이트들의 `remote/*/src`(DOCS/remote-desktop-design.md §9.1).
    /// 원격 크레이트(core · net · agent 와 두 실행 파일의 `remote/bins`)는 메인 패키지와 따로 컴파일되지만 같은 규칙
    /// (락 poison · 한글 문구의 자리) 아래에 둔다 — `CARGO_MANIFEST_DIR/src` 만 걸으면 그것들이 가드 밖에 놓인다.
    /// i18n.rs 의 한글 가드도 이것을 쓴다.
    pub(crate) fn guarded_source_roots() -> Vec<std::path::PathBuf> {
        let manifest_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut remote_roots: Vec<std::path::PathBuf> = std::fs::read_dir(manifest_dir.join("remote"))
            .expect("remote/ 읽기")
            .flatten()
            .map(|entry| entry.path().join("src"))
            .filter(|src| src.is_dir())
            .collect();
        assert!(!remote_roots.is_empty(), "remote/*/src 를 하나도 못 찾았다 — 원격 크레이트가 가드 밖에 놓인다");
        remote_roots.sort();
        let mut roots = vec![manifest_dir.join("src")];
        roots.append(&mut remote_roots);
        roots
    }

    /// `src/` 와 `remote/*/src` 아래 모든 .rs 경로.
    fn all_sources() -> Vec<std::path::PathBuf> {
        fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            let Ok(entries) = std::fs::read_dir(dir) else {
                return;
            };
            for e in entries.flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, out);
                } else if p.extension().is_some_and(|x| x == "rs") {
                    out.push(p);
                }
            }
        }
        let mut out = Vec::new();
        for root in guarded_source_roots() {
            walk(&root, &mut out);
        }
        assert!(!out.is_empty(), "소스를 하나도 못 찾았다 — 테스트가 무의미해진다");
        out
    }

    /// 메인 exe 와 도우미 exe 는 인터넷을 만지는 크레이트를 링크하지 않는다(DOCS/remote-desktop-design.md §9.1).
    ///
    /// 메인 패키지는 그 크레이트에 의존하지 않는다(두 원격 실행 파일은 `remote/bins` 패키지가 만든다) — 메인 `src/` 가 그 이름을
    /// 부르면 지금은 컴파일러가 막는다. 이 검사는 누가 의존성을 되돌려 놓는 날에도 메인 `src/` 전체가 그 이름을 쓰지 못하게 한다.
    /// 도우미 bin 은 컴파일러가 못 막는다: net bin 과 같은 패키지에 있어 그것을 `use` 해도 통과한다 — 그 한 파일도 같이 본다.
    /// 주석도 본다 — 주석에 적을 일이 생기면 "네트워크 크레이트"라고 쓴다.
    #[test]
    fn main_crate_sources_never_name_the_network_crate() {
        // 조각내 이어 붙인다 — 리터럴로 쓰면 이 테스트가 자기 자신을 잡는다.
        let forbidden = [format!("ir{}", "oh"), format!("gpv_remote_{}", "net")];
        let manifest_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let src_root = manifest_dir.join("src");
        let agent_bin = manifest_dir.join("remote").join("bins").join("src").join("bin").join("gitpervisor-remote-agent.rs");
        let main_sources: Vec<_> = all_sources().into_iter().filter(|path| path.starts_with(&src_root) || *path == agent_bin).collect();
        assert!(
            main_sources.contains(&src_root.join("remote_host_link.rs")) && main_sources.contains(&agent_bin),
            "원격 링크 소스나 도우미 bin 이 검사 대상에 없다 — 가장 어기기 쉬운 파일을 안 보고 통과한다"
        );
        let mut hits = Vec::new();
        for path in main_sources {
            let src = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            for name in &forbidden {
                if src.contains(name.as_str()) {
                    hits.push(format!("{} — {name}", path.display()));
                }
            }
        }
        assert!(hits.is_empty(), "메인 크레이트 소스나 도우미 bin 이 네트워크 크레이트를 가리킨다 — remote/net 과 net bin 밖에서는 쓰지 못한다:\n{}", hits.join("\n"));
    }

    /// 도우미(무인 접속에서는 SYSTEM 으로 돈다)에는 네트워크 코드가 들어가지 않는다 — 크레이트의 의존 목록에 없으면
    /// 컴파일러가 막아 준다(DOCS/remote-desktop-design.md §9.1 · §12.3 ②).
    #[test]
    fn remote_agent_manifest_has_no_network_crates() {
        let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("remote").join("agent").join("Cargo.toml");
        let Ok(text) = std::fs::read_to_string(&manifest) else {
            // 통과가 아니라 **건너뜀**이다 — 도우미 크레이트가 아직 없다. 생기는 순간부터 아래 단언이 돈다.
            eprintln!("SKIPPED remote_agent_manifest_has_no_network_crates: {} does not exist yet", manifest.display());
            return;
        };
        assert!(text.contains("[package]"), "{} 가 Cargo 매니페스트로 읽히지 않는다", manifest.display());
        let network_crates = [format!("ir{}", "oh"), "reqwest".to_string(), "hyper".to_string(), "quinn".to_string()];
        let network_crate_lines = |manifest_text: &str| -> Vec<String> {
            manifest_text
                .lines()
                .filter(|line| !line.trim_start().starts_with('#'))
                .filter(|line| network_crates.iter().any(|name| line.contains(name.as_str())))
                .map(str::to_string)
                .collect()
        };
        // 판정 자체가 고장 나 있으면(늘 빈 목록) 아래 단언이 무엇이든 통과시킨다 — 걸려야 할 것이 걸리는지 먼저 본다.
        assert_eq!(
            network_crate_lines("[dependencies]\n# quinn 은 쓰지 않는다\nserde = \"1\"\nhyper-util = \"0.1\"\nreqwest = { version = \"0.13\" }\n"),
            ["hyper-util = \"0.1\"", "reqwest = { version = \"0.13\" }"]
        );
        let offending = network_crate_lines(&text);
        assert!(offending.is_empty(), "도우미 크레이트가 네트워크 크레이트에 의존한다:\n{}", offending.join("\n"));
    }

    /// H.264 특허: 원격은 OpenH264 를 싣지도 받지도 않는다(CLAUDE.md 「라이선스」 — 코덱을 소스에서 빌드해 배포하면 사용료가 우리에게
    /// 온다). 도우미 Cargo.toml 에 openh264 줄이 다시 생기거나 잠금 파일에 openh264 · openh264-sys2 · nasm-rs(어셈블러 빌드 도구)가 나타나면
    /// 빨갛다 — 어느 크레이트가 끌어왔든 잠금 파일에는 남는다.
    #[test]
    fn remote_agent_openh264_is_never_built_from_source() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let openh264_lines = |manifest_text: &str| -> Vec<String> {
            manifest_text.lines().map(str::trim).filter(|line| !line.starts_with('#') && line.starts_with("openh264")).map(str::to_string).collect()
        };
        let locked_packages = |lock_text: &str| -> Vec<String> {
            ["openh264", "openh264-sys2", "nasm-rs"].into_iter().filter(|name| lock_text.lines().any(|line| line.trim() == format!("name = \"{name}\""))).map(str::to_string).collect()
        };
        // 판정 자체가 고장 나 있으면 아래 단언이 무엇이든 통과시킨다 — 걸려야 할 것이 걸리는지 먼저 본다.
        assert_eq!(openh264_lines("# openh264 = \"0.9\"\nopenh264 = { version = \"0.9\", default-features = false }\nserde = \"1\"\n"), ["openh264 = { version = \"0.9\", default-features = false }"]);
        assert_eq!(locked_packages("[[package]]\nname = \"openh264-sys2\"\n[[package]]\nname = \"nasm-rs\"\n[[package]]\nname = \"openh264-extra\"\n"), ["openh264-sys2", "nasm-rs"]);

        let agent_manifest = root.join("remote").join("agent").join("Cargo.toml");
        let text = std::fs::read_to_string(&agent_manifest).expect("remote/agent/Cargo.toml");
        let lines = openh264_lines(&text);
        assert!(lines.is_empty(), "{}: the remote agent depends on openh264 again — the remote desktop ships no OpenH264 (H.264 patent): {lines:?}", agent_manifest.display());
        let lock = std::fs::read_to_string(root.join("Cargo.lock")).expect("Cargo.lock");
        let locked = locked_packages(&lock);
        assert!(locked.is_empty(), "Cargo.lock pulls {locked:?} again — something brings OpenH264 back (H.264 patent)");
    }

    /// 원격에서 받은 입력을 이 PC 에 넣는 길은 net → 도우미뿐이다(DOCS/remote-desktop-design.md §2.3 원칙 3) —
    /// 웹뷰가 부를 수 있는 커맨드로는 두지 않는다. 웹뷰의 스크립트 실행을 얻은 쪽이 그대로 입력을 넣게 된다.
    #[test]
    fn remote_commands_expose_no_input_injection() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/commands/remote.rs");
        let src = std::fs::read_to_string(&path).expect("commands/remote.rs");
        let production = src.split("#[cfg(test)]").next().unwrap_or(&src);
        let commands: Vec<&str> = production
            .split("#[tauri::command")
            .skip(1)
            .filter_map(|after_attr| {
                let decl = after_attr.split_once("fn ")?.1;
                Some(&decl[..decl.find('(')?])
            })
            .collect();
        assert!(
            commands.contains(&"remote_host_session_decide") && commands.contains(&"remote_viewer_add_host"),
            "커맨드 이름을 못 읽었다 — 아래 단언이 빈 목록을 통과시킨다: {commands:?}"
        );
        for name in &commands {
            assert!(
                !name.contains("inject") && !name.contains("send_input"),
                "{name}: 입력을 넣는 커맨드는 commands/remote.rs 에 둘 수 없다"
            );
        }
        // 이 파일의 커맨드는 전부 async 다 — 프로세스 스폰·파이프 I/O 가 UI 스레드에서 돌면 창이 멈춘다.
        // (hot_commands_stay_async 의 목록은 이름을 하나씩 적으므로, 새 커맨드가 목록에서 빠져도 여기서 잡는다.)
        assert!(
            !production.contains(&format!("#[tauri::{}]", "command")),
            "commands/remote.rs 에 동기 커맨드가 있다 — #[tauri::command(async)] 로 바꿔라"
        );
    }

    /// `[patch.crates-io] tauri` 는 버전이 어긋나면 "쓰이지 않는 패치" 경고 한 줄만 내고 풀린다 — 그러면 원본 tauri 로 돌아가
    /// 권한 없는 창(원격 뷰어 창 · 인앱 브라우저의 외부 사이트)이 다른 창의 Channel 데이터(터미널 출력)를 다시 꺼내 갈 수 있다.
    /// 동작(남의 창의 fetch 가 거절되고 항목이 남는다)은 e2e 가 실제 창으로 잰다 — 여기서 mock 런타임(`tauri::test`)으로 재지 못하는
    /// 까닭: `mock_app()` 이 메뉴 코드를 끌어와 Windows 의 lib 테스트 exe 가 comctl32 v6 매니페스트 없이는 뜨지 못한다
    /// (STATUS_ENTRYPOINT_NOT_FOUND — 테스트 전부가 죽는다).
    #[test]
    fn tauri_channel_queue_patch_is_wired() {
        let manifest_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let read = |relative: &str| std::fs::read_to_string(manifest_dir.join(relative)).unwrap_or_else(|e| panic!("{relative}: {e}"));
        let reapply = "tauri 를 올렸다면 vendor/tauri 를 새 버전의 crates.io 사본으로 바꾸고, 그 src/ipc/channel.rs 에 `gitpervisor patch` 주석이 붙은 곳들\
            (큐 값의 주인 라벨 · 큐에 넣는 두 곳 · fetch 의 주인 대조 · Webview::pending_channel_data_bytes / discard_pending_channel_data)을 다시 얹은 뒤 \
            Cargo.lock 을 갱신한다(바뀌는 것은 tauri 항목의 source · checksum 줄뿐이어야 한다)";

        // 잠금 파일의 tauri 가 경로 의존인가 — crates.io 에서 온 항목에는 source 줄이 있다
        let lock = read("Cargo.lock");
        let locked_tauri = lock.split("[[package]]").find(|entry| entry.lines().any(|line| line == "name = \"tauri\"")).expect("Cargo.lock 에 tauri 항목이 없다");
        assert!(!locked_tauri.contains("source = "), "Cargo.lock 의 tauri 가 vendor/tauri 가 아니라 crates.io 에서 온다 — [patch.crates-io] 가 풀렸다. {reapply}");

        // 사본의 버전이 Cargo.toml 이 고정한 버전인가 — 다르면 다음 lock 갱신 때 위가 깨진다
        let pinned = read("Cargo.toml");
        let pinned = pinned.lines().find_map(|line| line.strip_prefix("tauri = { version = \"=")).and_then(|rest| rest.split('"').next()).expect("Cargo.toml 이 tauri 를 `=버전` 으로 고정하지 않는다");
        let vendored = read("vendor/tauri/Cargo.toml");
        let vendored = vendored.lines().skip_while(|line| *line != "name = \"tauri\"").find_map(|line| line.strip_prefix("version = \"")).and_then(|rest| rest.split('"').next()).expect("vendor/tauri/Cargo.toml 의 version");
        assert_eq!(vendored, pinned, "vendor/tauri 는 {vendored} 인데 Cargo.toml 은 tauri {pinned} 를 고정한다. {reapply}");

        // 사본의 fetch 가 주인을 대조하는가
        let channel = read("vendor/tauri/src/ipc/channel.rs");
        let fetch = channel.split("\nfn fetch<").nth(1).and_then(|rest| rest.split("\npub fn plugin<").next()).unwrap_or_default();
        assert!(
            fetch.contains("gitpervisor patch") && fetch.contains("&**owner == webview.label()"),
            "vendor/tauri/src/ipc/channel.rs 의 fetch 가 요청한 webview 와 큐 항목의 주인을 대조하지 않는다. {reapply}"
        );
    }

    /// 뜨거운 IPC 커맨드는 반드시 `#[tauri::command(async)]`여야 한다.
    ///
    /// 동기 커맨드는 호출 스레드에서 **인라인** 실행되는데, Windows에서 그 스레드는 WebView2의
    /// COM 콜백(`extern "system"` = nounwind ABI) 안이다. 거기서 패닉이 새면 unwind가 금지된
    /// 경계라 Rust가 프로세스를 통째로 abort한다 — 종료 훅이 한 줄도 안 돌아 PTY 셸·LSP 서버·
    /// 브라우저 자식이 전부 고아로 남는다(2026-08-01 누수 경로와 동일). `(async)`면 tokio 태스크
    /// 하네스의 catch_unwind가 삼켜 해당 호출만 실패한다.
    ///
    /// **Cargo.toml의 "crash 내성" 주석은 async 커맨드에만 성립한다** — 이 목록이 그 보장을
    /// 실제로 받는 경로다. `(async)`를 떼면 조용히 P0가 되므로 여기서 막는다.
    #[test]
    fn hot_commands_stay_async() {
        const HOT: &[(&str, &str)] = &[
            ("commands/terminal.rs", "term_open"),
            ("commands/terminal.rs", "term_write"),
            ("commands/terminal.rs", "term_resize"),
            ("commands/terminal.rs", "term_close"),
            ("commands/lsp.rs", "lsp_send"),
            ("commands/settings.rs", "get_settings"),
            ("commands/projects.rs", "list_projects"),
            ("commands/notes.rs", "get_notes"),
            ("commands/todos.rs", "get_todos"),
            ("commands/note_images.rs", "note_image_put"), // 최대 16MB 디스크 쓰기·fsync
            ("commands/note_images.rs", "note_image_get"),
            ("commands/still_image.rs", "image_encode_avif"), // ffmpeg 를 기다린다(큰 사진은 수 초)
            // 외부 프로세스·큰 파일·클립보드·COM 에 막힐 수 있는 것 — UI 스레드에서 돌면 창이 멈춘다
            // (2026-09-17 설치본 멈춤 조사).
            ("commands/lsp.rs", "lsp_start"),
            ("claude_usage.rs", "last_agent_message"),
            ("claude_usage.rs", "claude_usage"), // 네트워크(계정 사용량 API)
            // 태스크 77 — 세션 기록 전체(GB 단위)를 훑는다.
            ("claude_sessions.rs", "agent_sessions_list"),
            ("claude_sessions.rs", "agent_session_detail"),
            ("claude_sessions.rs", "agent_session_reveal"),
            // 태스크 78 — 레지스트리 읽기 + 프로세스 표(Toolhelp·OpenProcess) + Codex rollout 목록·꼬리 읽기.
            ("claude_resume.rs", "agent_resume_take"),
            ("claude_resume.rs", "agent_resume_forget"),
            ("claude_term_model.rs", "agent_term_models"),
            ("agent_chat.rs", "agent_chat_terms"), // 프로세스 표를 훑는다
            ("agent_chat.rs", "agent_chat_read"), // 채팅이 보이는 칸마다 0.7초에 한 번 — 처음엔 기록 파일 수십 MB
            ("agent_chat_assist.rs", "agent_chat_files"), // 저장소 전체 목록
            ("agent_chat_assist.rs", "agent_chat_find_file"),
            ("agent_chat_assist.rs", "agent_chat_commands"), // 기록 파일을 끝에서 수십 MB 까지 거슬러 읽는다
            ("commands/terminal.rs", "term_paste"),
            // SSH 호스트 목록 — 디스크 읽기·원자적 쓰기, ~/.ssh/config 읽기.
            ("commands/ssh.rs", "ssh_hosts_list"),
            ("commands/ssh.rs", "ssh_host_save"),
            ("commands/ssh.rs", "ssh_host_delete"),
            // 키체인 — macOS 는 잠금 해제 창 뒤에서 막힐 수 있다.
            ("commands/ssh.rs", "ssh_host_secret_state"),
            ("commands/ssh.rs", "ssh_host_secret_set"),
            ("commands/ssh.rs", "ssh_config_import_candidates"),
            // 파일 매니저 — 임의 폴더 나열(수만 항목)·휴지통 셸 작업·SFTP 왕복·전송(수 GB).
            ("commands/file_manager.rs", "fm_local_roots"),
            ("commands/file_manager.rs", "fm_local_list"),
            ("commands/file_manager.rs", "fm_local_mkdir"),
            ("commands/file_manager.rs", "fm_local_rename"),
            ("commands/file_manager.rs", "fm_local_trash"),
            ("commands/file_manager.rs", "fm_remote_open"),
            ("commands/file_manager.rs", "fm_remote_close"),
            ("commands/file_manager.rs", "fm_remote_roots"),
            ("commands/file_manager.rs", "fm_remote_list"),
            ("commands/file_manager.rs", "fm_remote_mkdir"),
            ("commands/file_manager.rs", "fm_remote_rename"),
            ("commands/file_manager.rs", "fm_remote_delete"),
            ("commands/file_manager.rs", "fm_transfer_run"),
            ("commands/file_manager.rs", "fm_remote_zip_run"),
            ("proc_icons.rs", "get_process_icons"),
            ("notifications.rs", "notify_os"),
            ("commands/ocr.rs", "ocr_image"),
            ("commands/favorites.rs", "fav_ocr_image"),
            ("commands/favorites.rs", "fav_write_image"), // 최대 64MB 디코드·원자적 쓰기
            // 태스크 72 — 외부 프로세스(whisper-cli·ffmpeg)·다운로드·디스크 스캔·레포 쓰기.
            ("stt/acquire.rs", "stt_status"),
            ("stt/acquire.rs", "stt_runtime_ensure"),
            ("stt/acquire.rs", "stt_model_download"),
            ("stt/transcribe.rs", "stt_transcribe"),
            ("stt/subs.rs", "caption_export_subs"),
            ("stt/subs_import.rs", "caption_import_subs"),
            // 파일 트리 종류별 탭 — 프로젝트 전체 디스크 걷기(최대 30만 항목).
            ("commands/file_kinds.rs", "tree_files_by_ext"),
            ("commands/tree_props.rs", "path_dir_stats"), // 폴더 속성 — 하위 전체 디스크 걷기
            ("disk_scan/delete.rs", "disk_delete_entry"), // 큰 폴더 영구 삭제·휴지통 셸 작업 — 수 분 걸릴 수 있다
            // ERD — 프로젝트 파일 전체 읽기(썸네일 포함)·저장 대화상자·DB 카탈로그 조회.
            ("commands/erd.rs", "erd_projects_list"),
            ("commands/erd.rs", "erd_project_get"),
            ("commands/erd.rs", "erd_export_save"),
            ("db/erd_schema.rs", "erd_db_schema_read"),
            // 수 GB 영상의 박스 헤더 읽기 — 느린 디스크(외장·네트워크)에서 UI 스레드를 잡으면 안 된다.
            ("commands/video_container.rs", "video_container_info"),
            // 수 GB를 읽고 쓰는 한 패스 — 본체는 spawn_blocking이지만 커맨드 자체도 UI 스레드 밖에 둔다.
            ("commands/video_remux.rs", "video_fast_start_copy"),
            // 원격 데스크톱 — 호스트 net 스폰·파이프 왕복(응답을 최대 20초 기다린다)·바이너리 해시·디스크 쓰기.
            ("commands/remote.rs", "remote_viewer_identity"),
            ("commands/remote.rs", "remote_viewer_hosts"),
            ("commands/remote.rs", "remote_viewer_hosts_behind"),
            ("commands/remote.rs", "remote_viewer_add_host"),
            ("commands/remote.rs", "remote_viewer_edit_host"),
            ("commands/remote.rs", "remote_viewer_forget_host"),
            ("commands/remote.rs", "remote_host_status"),
            ("commands/remote.rs", "remote_host_config_get"),
            ("commands/remote.rs", "remote_host_config_set"),
            ("commands/remote.rs", "remote_host_address"),
            // 화면 코덱 실행 동안 장마다 불린다 — 뷰어 net 의 대기열이 차 있으면 기다리지 않고 실패하지만, 메인 스레드에 두지 않는다.
            ("commands/remote.rs", "remote_viewer_screen_request"),
            ("commands/remote.rs", "remote_viewer_screen_reset"),
            ("commands/remote.rs", "remote_viewer_screen_profile"),
            // 앱 로그에 동기로 쓴다 — 메인 스레드의 로그 쓰기가 화면을 멈춘 적이 있다(2026-12-08).
            ("commands/remote.rs", "remote_viewer_screen_event"),
            ("commands/remote.rs", "remote_host_peers"),
            ("commands/remote.rs", "remote_host_peer_add"),
            ("commands/remote.rs", "remote_host_peer_update"),
            ("commands/remote.rs", "remote_host_peer_remove"),
            ("commands/remote.rs", "remote_host_session_decide"),
            ("commands/remote.rs", "remote_host_session_stop"),
            ("commands/remote.rs", "remote_host_audit_tail"),
            // 로그온 화면 원격 접속 — SCM 조회 · UAC 승격 단계를 끝까지 기다린다(확인 창 · 서비스 정지 30초).
            ("remote_logon_access.rs", "remote_logon_access_status"),
            ("remote_logon_access.rs", "remote_logon_access_set"),
            // 임대 파이프 왕복(최대 3초) · host.json 읽기.
            ("remote_logon_lease.rs", "remote_host_logon_lease"),
        ];
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        for (file, name) in HOT {
            let src = std::fs::read_to_string(root.join(file)).expect(file);
            // 플랫폼별로 선언이 여럿일 수 있다(term_paste·get_process_icons) — **전부** 본다.
            // `pub async fn` 은 그 자체로 async 커맨드다(spawn_blocking 으로 감싼 lsp_start).
            let sync_decls: Vec<usize> = src.match_indices(&format!("pub fn {name}(")).map(|(i, _)| i).collect();
            let async_decls = src.matches(&format!("pub async fn {name}(")).count();
            assert!(
                !sync_decls.is_empty() || async_decls > 0,
                "{name} 선언을 못 찾았다 — 이름이 바뀌었나?"
            );
            for idx in sync_decls {
                assert!(
                    src[..idx].trim_end().ends_with("#[tauri::command(async)]"),
                    "{name}이 동기 커맨드다. 이 안에서 패닉이 나면 프로세스가 abort한다 — \
                     #[tauri::command(async)]로 되돌려라",
                );
            }
        }
    }

    /// 로그 플러그인의 로거는 log_queue 를 거쳐야 한다. `.build()` 로 되돌리면 플러그인이 fern 로거를 전역에 직접 걸어
    /// 모든 스레드가 다시 그 쓰기 뮤텍스에 줄 선다.
    #[test]
    fn log_plugin_logger_goes_through_log_queue() {
        let src = include_str!("lib.rs");
        // 테스트 모듈 앞까지만 본다 — 아래 검사 문자열이 이 테스트 안에서 스스로 참이 되지 않게.
        let body = &src[..src.find("\n#[cfg(test)]\nmod tests").expect("테스트 모듈 경계")];
        let why = "2026-12-08 설치본이 하루 11번 11~35초 멈췄다 — 메인 스레드가 웹뷰 로그를 직접 파일에 쓰다 로거 뮤텍스 줄에 섰다(log_queue.rs 머리 주석)";
        let builder = "tauri_plugin_log::Builder::new()";
        assert_eq!(body.matches(builder).count(), 1, "로그 플러그인 빌더는 setup 의 한 곳에만 있어야 한다. {why}");
        let start = body.find(builder).unwrap_or_default();
        let chain = &body[start..start + body[start..].find("?;").expect("로그 플러그인 빌더 체인의 끝(`?;`)")];
        assert!(
            chain.contains(".split(") && !chain.contains(".build()"),
            "로그 플러그인은 .split( 으로 만들어 로거를 손에 쥐어야 한다(.build() 는 전역 로거를 직접 건다). {why}"
        );
        assert!(body.contains("log_queue::install_queued_logger("), "split 으로 받은 로거를 install_queued_logger( 로 걸어야 한다. {why}");
    }

    /// 코드 내비게이션 커맨드는 git grep 실패를 빈 결과로 바꾸지 않는다 — 예전엔 `Err(_) => return Ok(빈것)`
    /// 이라 저장소 아님·PCRE 없음·타임아웃이 전부 "정의 없음"으로 보였다. **있어야 할 호출**을 단언한다:
    /// "삼키는 패턴이 없음"을 보면 `.ok()`·`if let Ok` 로 다시 삼켜도 통과한다.
    #[test]
    fn code_nav_commands_route_through_grep_helper() {
        let src = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/commands/tree.rs"),
        )
        .unwrap();
        for name in ["find_definition", "find_symbols", "find_references"] {
            let start = src
                .find(&format!("pub async fn {name}("))
                .unwrap_or_else(|| panic!("{name} 선언을 못 찾았다 — 이름이 바뀌었나?"));
            // 최상위 fn 본문의 끝 = 0열의 `}`.
            let end = start + src[start..].find("\n}\n").expect("본문 끝");
            assert!(
                src[start..end].contains("grep_output_or_error("),
                "{name} 이 git grep 결과를 grep_output_or_error 로 판정하지 않는다"
            );
        }
    }

    /// poison된 락에 `.unwrap()`을 쓰면 안 된다.
    ///
    /// 어느 스레드가 락을 쥔 채 패닉하면(그 패닉 자체는 tokio가 조용히 삼킬 수 있다) 뮤텍스가
    /// 영구 오염되고, 그 뒤 그 락을 잡는 모든 `unwrap()`이 **전부** 패닉한다. 동기 커맨드에서 그
    /// 패닉은 곧 프로세스 abort다(위 테스트 참고). 원인과 증상이 시간적으로 분리돼 "가끔 그냥
    /// 사라진다"로만 보이는 최악의 진단성이라, 연쇄 자체를 만들지 않는다.
    ///
    /// 대신 `unwrap_or_else(|e| e.into_inner())` — 이 앱의 상태는 오염된 채로 계속 쓰는 편이
    /// 죽는 것보다 낫다(어차피 사용자 데이터는 별도 파일에 원자적으로 쓴다).
    #[test]
    fn no_poison_propagating_unwraps() {
        // 검사 문자열을 조각내 이어 붙인다 — 리터럴로 쓰면 이 테스트가 자기 자신을 잡는다.
        // 같은 이유로 주석 줄은 건너뛴다(규칙을 설명하는 주석이 위반으로 잡히면 안 된다).
        let tail = format!("().un{}", "wrap()");
        let needles: Vec<String> = ["lock", "read", "write"]
            .iter()
            .map(|m| format!(".{m}{tail}"))
            .collect();
        let mut hits = Vec::new();
        for path in all_sources() {
            let Ok(src) = std::fs::read_to_string(&path) else {
                continue;
            };
            // 주석 줄을 걷어낸 뒤 **공백을 전부 접는다.** 줄 단위로만 보면
            // `.lock()\n    .unwrap()` 처럼 rustfmt가 쪼개 놓은 체인을 놓친다 —
            // 실제로 그 형태로 17곳이 숨어 있었고, 한 줄짜리만 고친 채 통과했다.
            let folded: String = src
                .lines()
                .filter(|l| !l.trim_start().starts_with("//"))
                .flat_map(|l| l.chars())
                .filter(|c| !c.is_whitespace())
                .collect();
            if needles.iter().any(|n| folded.contains(n.as_str())) {
                hits.push(path.display().to_string());
            }
        }
        assert!(
            hits.is_empty(),
            "락 poison을 전파하는 unwrap이 있다 — unwrap_or_else(|e| e.into_inner())로 바꿔라:\n{}",
            hits.join("\n"),
        );
    }
}
