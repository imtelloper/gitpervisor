//! 원격 데스크톱의 순수 계산·파싱(DOCS/remote-desktop-design.md §9.1).
//!
//! 인터넷 바이트를 파싱하는 net 과 SYSTEM 으로 도는 도우미가 함께 링크하는 크레이트라
//! 네트워크·OS API·프로세스 스폰을 두지 않는다 — 의존성은 serde·serde_json·base64 뿐이다.

// unsafe 는 OS API 호출부(도우미)에만 둔다(설계서 §2.3 원칙 6).
#![forbid(unsafe_code)]

pub mod avc;
pub mod cisco_openh264;
pub mod display_restore_file;
pub mod encoder_fallback;
pub mod file_audit_lines;
pub mod file_paths;
pub mod file_wire;
pub mod flv;
pub mod host_address;
pub mod host_config_file;
pub mod host_control_messages;
pub mod key_fixups;
pub mod keymap;
pub mod link_health;
pub mod local_frame;
pub mod logon_macos_launchd;
pub mod logon_macos_store_check;
pub mod logon_revoke_request;
pub mod logon_store_check;
pub mod logon_store_config;
pub mod peer_text;
pub mod pointer;
pub mod pressed_keys;
pub mod quality_ladder;
pub mod redacted;
pub mod wire;
