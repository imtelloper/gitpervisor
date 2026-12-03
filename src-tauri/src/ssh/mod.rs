// 내장 SSH(DOCS/ssh-manager-design.md) — 호스트 목록(ssh_hosts) · ~/.ssh/config 가져오기(ssh_config_import) ·
// 접속과 인증(ssh_connect) · 터미널 칸에 끼우는 다리(ssh_terminal) · 파일 창의 SFTP 세션(ssh_sftp, S2) ·
// 비밀번호 · 패스프레이즈의 키체인 저장(ssh_secrets, S3).
//
// 커맨드는 commands/ssh.rs(얇게), 터미널 접속은 commands/terminal.rs 의 term_open(ssh_host_id)이 부른다.
pub mod ssh_config_import;
pub mod ssh_connect;
pub mod ssh_hosts;
pub mod ssh_secrets;
pub mod ssh_sftp;
pub mod ssh_terminal;
