//! 세션 배너의 문구(한 · 영). 이 크레이트에서 사용자에게 보이는 한글은 이 파일에만 둔다 — 메인 lib 의 한글 가드
//! (`user_facing_korean_lives_in_i18n_modules`)가 원격 크레이트에서 이 파일 하나만 예외로 둔다. 배너는 GUI 가 꺼져 있어도
//! 떠야 해서(설계서 §5.4) 문구가 GUI 의 카탈로그가 아니라 여기에 산다. 낱말은 GUI 의 것과 맞춘다(`src/i18n/text-remote.ts` 의
//! `buttonSessionTitle` · `sessionStop`, DOCS/i18n-glossary.md §1-2).

use gpv_remote_core::wire::RemotePermission;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SessionBannerLanguage {
    Korean,
    English,
}

/// 배너에 그리는 상대 이름의 상한. 이름은 호스트 사용자가 붙인 것이고 200자까지 온다(`PEER_TEXT_MAX_CHARS`) — 배너는 한 줄이고
/// 화면 위쪽 가운데(창 제목 · 탭이 있는 자리)를 덮으므로 누구인지 알아볼 만큼만 남긴다.
const SESSION_BANNER_PEER_NAME_MAX_CHARS: usize = 24;

fn shortened_peer_name(peer_name: &str) -> String {
    let peer_name = peer_name.trim();
    if peer_name.chars().count() <= SESSION_BANNER_PEER_NAME_MAX_CHARS {
        return peer_name.to_string();
    }
    let mut shortened: String = peer_name.chars().take(SESSION_BANNER_PEER_NAME_MAX_CHARS - 1).collect();
    shortened.push('…');
    shortened
}

/// "원격 접속 중 — 이름 · 권한". `peer_name` 은 정리된(`sanitize_peer_text`) 것이 들어온다.
pub(crate) fn session_banner_label(language: SessionBannerLanguage, peer_name: &str, permission: RemotePermission) -> String {
    let (headline, permission) = match (language, permission) {
        (SessionBannerLanguage::Korean, RemotePermission::View) => ("원격 접속 중", "보기"),
        (SessionBannerLanguage::Korean, RemotePermission::Control) => ("원격 접속 중", "제어"),
        (SessionBannerLanguage::English, RemotePermission::View) => ("Remote session active", "view"),
        (SessionBannerLanguage::English, RemotePermission::Control) => ("Remote session active", "control"),
    };
    let peer_name = shortened_peer_name(peer_name);
    // 정리하고 나니 남은 글자가 없는 이름 — 빈 자리를 그리지 않는다.
    if peer_name.is_empty() {
        format!("{headline} · {permission}")
    } else {
        format!("{headline} — {peer_name} · {permission}")
    }
}

pub(crate) fn session_banner_disconnect_button(language: SessionBannerLanguage) -> &'static str {
    match language {
        SessionBannerLanguage::Korean => "끊기",
        SessionBannerLanguage::English => "Disconnect",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use SessionBannerLanguage::{English, Korean};

    #[test]
    fn the_label_names_the_peer_and_the_permission_in_both_languages() {
        assert_eq!(session_banner_label(Korean, "거실 노트북", RemotePermission::Control), "원격 접속 중 — 거실 노트북 · 제어");
        assert_eq!(session_banner_label(Korean, "거실 노트북", RemotePermission::View), "원격 접속 중 — 거실 노트북 · 보기");
        assert_eq!(session_banner_label(English, "desk", RemotePermission::Control), "Remote session active — desk · control");
        assert_eq!(session_banner_label(English, "desk", RemotePermission::View), "Remote session active — desk · view");
        assert_eq!(session_banner_disconnect_button(Korean), "끊기");
        assert_eq!(session_banner_disconnect_button(English), "Disconnect");
    }

    #[test]
    fn a_long_peer_name_is_cut_and_an_empty_one_leaves_no_gap() {
        let long_name = "가".repeat(200);
        let label = session_banner_label(Korean, &long_name, RemotePermission::View);
        assert_eq!(label, format!("원격 접속 중 — {}… · 보기", "가".repeat(23)));
        // 상한에 꼭 맞는 이름은 그대로 둔다
        let fitting = "a".repeat(SESSION_BANNER_PEER_NAME_MAX_CHARS);
        assert_eq!(session_banner_label(English, &fitting, RemotePermission::View), format!("Remote session active — {fitting} · view"));
        assert_eq!(session_banner_label(Korean, "", RemotePermission::Control), "원격 접속 중 · 제어");
        assert_eq!(session_banner_label(English, "   ", RemotePermission::Control), "Remote session active · control");
    }
}
