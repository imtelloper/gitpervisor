//! macOS: 원격 뷰어 창이 앞에 있는 동안 앱 메뉴를 단축키 없는 메뉴로 바꾼다(DOCS/remote-desktop-design.md §7.2).
//!
//! Tauri 기본 메뉴의 ⌘Q · ⌘W · ⌘H · ⌘M 은 WKWebView 보다 먼저 먹힌다 — 원격 PC 에 보내려던 ⌘Q 가 이 앱 전체(로컬 터미널
//! 포함)를 껐다(2026-12-02 실기, 맥 뷰어 → Ubuntu 호스트). 뷰어 페이지의 `preventDefault` 로는 막히지 않는다. 메뉴에 단축키가
//! 없으면 그 키는 뷰어 창의 keydown 으로 가서 원격 PC 로 간다. 종료 · 창 닫기 · 가리기 · 최소화는 메뉴 막대를 눌러 그대로 할 수 있다.
//! 다른 창이 앞에 오면 원래 메뉴를 되돌린다. Windows · Linux 창에는 메뉴 막대가 없어 해당이 없다.

use std::sync::Mutex;

use tauri::menu::{Menu, MenuEvent, MenuItem, Submenu};
use tauri::{AppHandle, Manager, Wry};

use crate::i18n::text_remote;
use crate::remote_viewer_link::is_remote_viewer_window_label;

const VIEWER_MENU_QUIT: &str = "gpv-remote-viewer-menu-quit";
const VIEWER_MENU_HIDE: &str = "gpv-remote-viewer-menu-hide";
const VIEWER_MENU_CLOSE_WINDOW: &str = "gpv-remote-viewer-menu-close-window";
const VIEWER_MENU_MINIMIZE: &str = "gpv-remote-viewer-menu-minimize";

/// None = 원래 메뉴가 걸려 있다. Some(prev) = 뷰어 메뉴가 걸려 있고, prev 가 되돌릴 원래 메뉴다(없었으면 None).
static VIEWER_MENU_STASH: Mutex<Option<Option<Menu<Wry>>>> = Mutex::new(None);

fn build_viewer_menu(app: &AppHandle) -> tauri::Result<Menu<Wry>> {
    let no_accelerator: Option<&str> = None;
    let hide = MenuItem::with_id(app, VIEWER_MENU_HIDE, text_remote::remote_viewer_menu_hide(), true, no_accelerator)?;
    let quit = MenuItem::with_id(app, VIEWER_MENU_QUIT, text_remote::remote_viewer_menu_quit(), true, no_accelerator)?;
    let minimize = MenuItem::with_id(app, VIEWER_MENU_MINIMIZE, text_remote::remote_viewer_menu_minimize(), true, no_accelerator)?;
    let close = MenuItem::with_id(app, VIEWER_MENU_CLOSE_WINDOW, text_remote::remote_viewer_menu_close_window(), true, no_accelerator)?;
    // macOS 는 첫 하위 메뉴를 앱 메뉴로 쓴다(제목은 앱 이름으로 보인다)
    let app_menu = Submenu::with_items(app, "Gitpervisor", true, &[&hide, &quit])?;
    let window_menu = Submenu::with_items(app, text_remote::remote_viewer_menu_window(), true, &[&minimize, &close])?;
    Menu::with_items(app, &[&app_menu, &window_menu])
}

pub(crate) fn on_window_focused(window: &tauri::Window, focused: bool) {
    // 앱 밖으로 포커스가 나갈 때는 바꾸지 않는다 — 다시 돌아온 창의 Focused(true) 가 정한다
    if !focused {
        return;
    }
    let app = window.app_handle();
    let wants_viewer_menu = is_remote_viewer_window_label(window.label());
    let mut stash = VIEWER_MENU_STASH.lock().unwrap_or_else(|e| e.into_inner());
    match (wants_viewer_menu, stash.is_some()) {
        (true, false) => {
            let applied = build_viewer_menu(app).and_then(|menu| app.set_menu(menu));
            match applied {
                Ok(previous) => *stash = Some(previous),
                // 못 바꾸면 기본 메뉴 그대로다 — ⌘Q 가 이 앱을 끄는 원래 동작으로 남는다
                Err(e) => log::warn!("[remote-viewer] the shortcut-free app menu for {} was not set: {e}", window.label()),
            }
        }
        (false, true) => {
            let previous = stash.take().flatten();
            let restored = match previous {
                Some(menu) => app.set_menu(menu).map(|_| ()),
                None => Menu::default(app).and_then(|menu| app.set_menu(menu)).map(|_| ()),
            };
            if let Err(e) = restored {
                log::warn!("[remote-viewer] the app menu was not restored when {} got focus: {e}", window.label());
            }
        }
        _ => {}
    }
}

fn focused_viewer_window(app: &AppHandle) -> Option<tauri::WebviewWindow> {
    app.webview_windows().into_iter().find_map(|(label, window)| (is_remote_viewer_window_label(&label) && window.is_focused().unwrap_or(false)).then_some(window))
}

pub(crate) fn on_menu_event(app: &AppHandle, event: &MenuEvent) {
    let id = event.id().as_ref();
    let result = match id {
        VIEWER_MENU_QUIT => {
            app.exit(0);
            Ok(())
        }
        VIEWER_MENU_HIDE => app.hide(),
        VIEWER_MENU_MINIMIZE => focused_viewer_window(app).map_or(Ok(()), |window| window.minimize()),
        VIEWER_MENU_CLOSE_WINDOW => focused_viewer_window(app).map_or(Ok(()), |window| window.close()),
        _ => return,
    };
    if let Err(e) = result {
        log::warn!("[remote-viewer] the app menu item {id} failed: {e}");
    }
}
