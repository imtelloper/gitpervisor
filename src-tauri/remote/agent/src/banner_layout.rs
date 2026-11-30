//! 세션 배너(설계서 §5.4 · T7)의 배치와 감시 판정 — OS 를 부르지 않는 순수 함수만 둔다. 창을 띄우고 재는 것은
//! `banner_windows`(Win32)와 `banner_x11`(x11rb)이다.

use gpv_remote_core::pointer::DesktopPixelRect;

/// 배너가 제자리에 보이지 않는 감시가 연달아 이 횟수에 닿으면 세션을 끊는다. 감시는 1초에 한 번이고 어긋난 것을 볼 때마다 되돌려
/// 놓으므로, 닿는다는 것은 되돌린 직후마다 다시 숨겨지거나 덮였다는 뜻이다 — 가려진 채로 가는 시간은 길어야 약 5초다.
/// 1~2 로 두면 헛되이 끊긴다: 이 창이 넘을 수 없는 시스템 화면(Alt+Tab · 작업 보기 · 창 맞춤 안내 · 화면 캡쳐 도구)이 배너 자리를
/// 잠깐 덮을 때, 전체 화면 전환 · 해상도 변경 · 탐색기 재시작으로 창 배치가 한두 박자 흔들릴 때, 스스로 맨 위로 올라오는 다른
/// 항상 위 창과 자리를 한 번 주고받을 때다. 크게 두면 조작자가 배너를 가린 채 움직일 수 있는 시간이 그만큼 는다.
/// **[가정 · 미실측]** 재서 정한 값이 아니다 — 전체 화면 독점 앱과 위의 시스템 화면이 `WindowFromPoint` 에 어떻게 보이고 얼마나
/// 머무는지는 재지 못했다(이 PC 에서는 입력 주입 · 디스플레이 설정 변경을 하지 않는다). 실기에서 헛된 끊김이 보이면 이 값을 올린다.
pub(crate) const SESSION_BANNER_WRONG_CHECKS_BEFORE_SESSION_END: u32 = 5;

// 배율 100%(96 DPI)에서의 픽셀 값들.
const SESSION_BANNER_HEIGHT_AT_96_DPI: i32 = 36;
const SESSION_BANNER_SIDE_PADDING_AT_96_DPI: i32 = 14;
const SESSION_BANNER_BUTTON_TEXT_PADDING_AT_96_DPI: i32 = 12;
const SESSION_BANNER_BUTTON_INSET_AT_96_DPI: i32 = 6;

/// 창의 클라이언트 영역 안의 사각형(픽셀).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SessionBannerClientRect {
    pub(crate) left: i32,
    pub(crate) top: i32,
    pub(crate) right: i32,
    pub(crate) bottom: i32,
}

impl SessionBannerClientRect {
    pub(crate) fn contains(&self, x: i32, y: i32) -> bool {
        (self.left..self.right).contains(&x) && (self.top..self.bottom).contains(&y)
    }

    #[cfg(test)]
    pub(crate) fn center(&self) -> (i32, i32) {
        ((self.left + self.right) / 2, (self.top + self.bottom) / 2)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SessionBannerLayout {
    pub(crate) width: i32,
    pub(crate) height: i32,
    pub(crate) label: SessionBannerClientRect,
    pub(crate) button: SessionBannerClientRect,
}

pub(crate) fn pixels_at_dpi(pixels_at_96_dpi: i32, dpi: u32) -> i32 {
    (pixels_at_96_dpi * dpi as i32 + 48) / 96
}

/// 문구 왼쪽 · [끊기] 오른쪽의 한 줄. 문구가 길어 화면 폭을 넘으면 문구 쪽을 줄인다(그릴 때 말줄임표가 붙는다) — [끊기]는 언제나
/// 다 보여야 한다.
pub(crate) fn session_banner_layout(dpi: u32, label_text_width: i32, button_text_width: i32, display_width: i32) -> SessionBannerLayout {
    let height = pixels_at_dpi(SESSION_BANNER_HEIGHT_AT_96_DPI, dpi);
    let side_padding = pixels_at_dpi(SESSION_BANNER_SIDE_PADDING_AT_96_DPI, dpi);
    let button_inset = pixels_at_dpi(SESSION_BANNER_BUTTON_INSET_AT_96_DPI, dpi);
    let button_width = button_text_width + 2 * pixels_at_dpi(SESSION_BANNER_BUTTON_TEXT_PADDING_AT_96_DPI, dpi);
    let width_without_label = side_padding + side_padding + button_width + button_inset;
    let label_width = label_text_width.min(display_width - width_without_label).max(0);
    let width = width_without_label + label_width;
    SessionBannerLayout {
        width,
        height,
        label: SessionBannerClientRect { left: side_padding, top: 0, right: side_padding + label_width, bottom: height },
        button: SessionBannerClientRect { left: width - button_inset - button_width, top: button_inset, right: width - button_inset, bottom: height - button_inset },
    }
}

/// 주 모니터 위쪽 가운데. `primary_display` 는 데스크톱 좌표 위의 주 모니터다 — Windows 는 언제나 원점에 있고, X11 은 루트 창의
/// 어디든 될 수 있다.
pub(crate) fn session_banner_desktop_rect(banner_width: i32, banner_height: i32, primary_display: DesktopPixelRect) -> DesktopPixelRect {
    DesktopPixelRect {
        left: primary_display.left + (primary_display.width as i32 - banner_width) / 2,
        top: primary_display.top,
        width: banner_width.max(0) as u32,
        height: banner_height.max(0) as u32,
    }
}

/// 감시 한 번이 본 것.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SessionBannerObservation {
    /// 창이 없다 — 창 스레드가 죽었거나 누가 창을 없앴다.
    WindowGone,
    Present {
        visible: bool,
        rect: DesktopPixelRect,
        topmost: bool,
        /// 배너가 있어야 할 자리 한가운데에서 마우스를 받는 창이 배너인가(다른 창에 덮이지 않았는가).
        center_hit_is_banner: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SessionBannerWatchAction {
    Keep,
    /// 다시 보이게 하고 제자리 · 맨 위로 돌려놓는다.
    Restore,
    /// 되돌려지지 않는다 — 표시 없이 세션을 이어가지 않는다(T7).
    EndSession,
}

/// (할 일, 이어진 어긋남 횟수). 어긋남 = 보이지 않음 · 자리가 다름 · 항상 위가 풀림 · 덮임 가운데 하나라도.
pub(crate) fn session_banner_watch_action(observed: SessionBannerObservation, expected_rect: DesktopPixelRect, wrong_checks_so_far: u32) -> (SessionBannerWatchAction, u32) {
    let SessionBannerObservation::Present { visible, rect, topmost, center_hit_is_banner } = observed else {
        // 되돌릴 창이 없다 — 기다려도 달라지지 않는다.
        return (SessionBannerWatchAction::EndSession, wrong_checks_so_far + 1);
    };
    if visible && rect == expected_rect && topmost && center_hit_is_banner {
        return (SessionBannerWatchAction::Keep, 0);
    }
    let wrong_checks = wrong_checks_so_far + 1;
    if wrong_checks >= SESSION_BANNER_WRONG_CHECKS_BEFORE_SESSION_END {
        (SessionBannerWatchAction::EndSession, wrong_checks)
    } else {
        (SessionBannerWatchAction::Restore, wrong_checks)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use SessionBannerWatchAction::{EndSession, Keep, Restore};

    const EXPECTED: DesktopPixelRect = DesktopPixelRect { left: 1700, top: 0, width: 440, height: 54 };

    fn in_view() -> SessionBannerObservation {
        SessionBannerObservation::Present { visible: true, rect: EXPECTED, topmost: true, center_hit_is_banner: true }
    }

    fn wrong_observations() -> [SessionBannerObservation; 4] {
        let SessionBannerObservation::Present { visible, rect, topmost, center_hit_is_banner } = in_view() else { unreachable!() };
        [
            // ShowWindowAsync(SW_HIDE)
            SessionBannerObservation::Present { visible: false, rect, topmost, center_hit_is_banner },
            // 화면 밖으로 옮김 · 최소화(-32000)
            SessionBannerObservation::Present { visible, rect: DesktopPixelRect { left: -32000, top: -32000, ..rect }, topmost, center_hit_is_banner },
            // 항상 위를 풂
            SessionBannerObservation::Present { visible, rect, topmost: false, center_hit_is_banner },
            // 다른 창으로 덮음
            SessionBannerObservation::Present { visible, rect, topmost, center_hit_is_banner: false },
        ]
    }

    #[test]
    fn a_banner_in_view_is_left_alone_and_clears_the_count() {
        assert_eq!(session_banner_watch_action(in_view(), EXPECTED, 0), (Keep, 0));
        assert_eq!(session_banner_watch_action(in_view(), EXPECTED, SESSION_BANNER_WRONG_CHECKS_BEFORE_SESSION_END - 1), (Keep, 0));
    }

    #[test]
    fn each_way_of_losing_the_banner_is_restored_until_it_keeps_failing() {
        for wrong in wrong_observations() {
            assert_eq!(session_banner_watch_action(wrong, EXPECTED, 0), (Restore, 1), "{wrong:?}");
            let mut wrong_checks = 0;
            let mut actions = Vec::new();
            for _ in 0..SESSION_BANNER_WRONG_CHECKS_BEFORE_SESSION_END {
                let (action, counted) = session_banner_watch_action(wrong, EXPECTED, wrong_checks);
                wrong_checks = counted;
                actions.push(action);
            }
            // 마지막 한 번만 세션을 끊는다 — 그 전에는 매번 되돌린다
            assert_eq!(actions.last(), Some(&EndSession), "{wrong:?}");
            assert!(actions[..actions.len() - 1].iter().all(|action| *action == Restore), "{wrong:?}: {actions:?}");
        }
    }

    #[test]
    fn a_banner_that_comes_back_between_checks_never_ends_the_session() {
        // 다른 항상 위 창과 자리를 주고받는 흐름: 덮였다 되돌아오기를 되풀이해도 연달아가 아니면 끊지 않는다
        let covered = wrong_observations()[3];
        let mut wrong_checks = 0;
        for round in 0..100 {
            for observed in [covered, covered, covered, covered, in_view()] {
                let (action, counted) = session_banner_watch_action(observed, EXPECTED, wrong_checks);
                wrong_checks = counted;
                assert_ne!(action, EndSession, "round {round}");
            }
        }
    }

    #[test]
    fn a_banner_window_that_is_gone_ends_the_session_at_once() {
        assert_eq!(session_banner_watch_action(SessionBannerObservation::WindowGone, EXPECTED, 0).0, EndSession);
    }

    #[test]
    fn the_layout_scales_with_the_display_and_never_squeezes_the_button() {
        let at_100 = session_banner_layout(96, 300, 40, 1920);
        assert_eq!((at_100.width, at_100.height), (14 + 300 + 14 + 64 + 6, 36));
        assert_eq!(at_100.label, SessionBannerClientRect { left: 14, top: 0, right: 314, bottom: 36 });
        assert_eq!(at_100.button, SessionBannerClientRect { left: 328, top: 6, right: 392, bottom: 30 });
        // 배율 150%: 글자 폭은 그 글꼴로 잰 값이 들어오고, 여백과 높이가 같이 커진다
        let at_150 = session_banner_layout(144, 450, 60, 3840);
        assert_eq!((at_150.width, at_150.height), (21 + 450 + 21 + 96 + 9, 54));
        // 화면보다 긴 문구: 문구 자리만 줄고 버튼은 화면 안에 다 남는다
        let narrow = session_banner_layout(96, 5000, 40, 800);
        assert_eq!(narrow.width, 800);
        assert_eq!(narrow.button, SessionBannerClientRect { left: 800 - 6 - 64, top: 6, right: 794, bottom: 30 });
        assert!(narrow.label.right <= narrow.button.left);
        // 버튼 안팎
        assert!(at_100.button.contains(328, 6) && at_100.button.contains(391, 29));
        assert!(!at_100.button.contains(327, 10) && !at_100.button.contains(392, 10) && !at_100.button.contains(340, 30) && !at_100.button.contains(100, 18));
    }

    #[test]
    fn the_banner_sits_at_the_top_center_of_the_primary_display() {
        let at_origin = |width, height| DesktopPixelRect { left: 0, top: 0, width, height };
        assert_eq!(session_banner_desktop_rect(440, 54, at_origin(3840, 2160)), DesktopPixelRect { left: 1700, top: 0, width: 440, height: 54 });
        assert_eq!(session_banner_desktop_rect(392, 36, at_origin(1920, 1080)), DesktopPixelRect { left: 764, top: 0, width: 392, height: 36 });
        // X11: 주 모니터가 루트 창의 원점에 있지 않다(왼쪽에 다른 모니터 · 위가 어긋난 배치)
        let right_of_a_laptop_panel = DesktopPixelRect { left: 2560, top: 120, width: 1920, height: 1080 };
        assert_eq!(session_banner_desktop_rect(392, 36, right_of_a_laptop_panel), DesktopPixelRect { left: 2560 + 764, top: 120, width: 392, height: 36 });
    }
}
