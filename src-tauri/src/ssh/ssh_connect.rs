//! 접속 · 호스트 키 판정 · 인증 순서(설계 S-K4·S-K5). 묻는 일은 `SshPrompter` 뒤에 있다 — 묻는 곳이 터미널 칸
//! 안(S1, ssh_terminal.rs)과 파일 창 대화상자(S2) 둘이고, 접속·인증 코드는 한 벌이다.
//!
//! 비밀번호·패스프레이즈·키 내용은 로그에 남기지 않는다 — 로그에는 접속 대상과 실패 사유만.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use russh::client::{self, AuthResult, KeyboardInteractiveAuthResponse};
use russh::keys::agent::client::{AgentClient, AgentStream};
use russh::keys::agent::AgentIdentity;
use russh::keys::{HashAlg, PrivateKey, PrivateKeyWithHashAlg, PublicKey, PublicKeyOrCertificate};
use russh::{MethodKind, MethodSet};
use gpv_remote_core::redacted::Redacted;
use tokio::sync::{mpsc, oneshot};

use super::ssh_secrets::{SshHostSecrets, SshSecretKind};
use crate::i18n::text_ssh;

/// TCP 연결 · 핸드셰이크 한 단계가 이 안에 끝나야 한다(사용자가 답을 고르는 시간은 세지 않는다).
pub const SSH_CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const SSH_KEEPALIVE: Duration = Duration::from_secs(30);
/// 비밀번호 · keyboard-interactive · 패스프레이즈를 각각 이만큼 묻는다(OpenSSH NumberOfPasswordPrompts 기본값).
const SSH_PROMPT_TRIES: usize = 3;
const SSH_AGENT_TIMEOUT: Duration = Duration::from_secs(3);

/// 접속 중에 사용자에게 알리고 묻는 곳.
pub trait SshPrompter: Send {
    /// 안내문. 줄바꿈은 `\n`.
    fn ssh_say(&mut self, text: &str) -> impl Future<Output = ()> + Send;
    /// 한 줄 답을 받는다. `echo=false` 면 입력을 보이지 않는다(비밀번호). None = 취소(Ctrl+C · 칸이 닫힘).
    fn ssh_ask(&mut self, prompt: &str, echo: bool) -> impl Future<Output = Option<String>> + Send;
    /// 모르는 호스트 키를 믿을지 묻는다 — 답은 "yes" | "no". 터미널은 한 줄 질문 그대로, 파일 창 대화상자는 예/아니오
    /// 단추로 묻는다(ssh_sftp.rs) — 그래서 보통 질문과 갈라 둔다.
    fn ssh_confirm_host_key(&mut self, prompt: &str) -> impl Future<Output = Option<String>> + Send {
        self.ssh_ask(prompt, true)
    }
}

pub struct SshTarget {
    pub label: String,
    pub host: String,
    pub port: u16,
    pub user: Option<String>,
    pub identity_file: Option<PathBuf>,
}

impl SshTarget {
    /// 안내문·로그에 쓰는 `user@host:port`(사용자를 아직 모르면 `host:port`).
    pub fn ssh_target_text(&self, user: Option<&str>) -> String {
        match user.or(self.user.as_deref()) {
            Some(u) => format!("{u}@{}:{}", self.host, self.port),
            None => format!("{}:{}", self.host, self.port),
        }
    }
}

/// 사용자의 SSH 환경 — 테스트가 임시 파일로 바꿔 끼운다.
pub struct SshClientEnv {
    pub known_hosts: PathBuf,
    /// 호스트에 키 파일이 지정되지 않았을 때 시도할 키(있는 것만).
    pub default_identities: Vec<PathBuf>,
    pub use_agent: bool,
    /// 저장된 호스트의 키체인 비밀(S3). None = 저장된 비밀을 쓰지 않는다.
    pub secrets: Option<SshHostSecrets>,
}

impl SshClientEnv {
    pub fn ssh_user_default(home: &Path, host_id: &str) -> Self {
        let dot = home.join(".ssh");
        Self {
            known_hosts: dot.join("known_hosts"),
            default_identities: ["id_ed25519", "id_ecdsa", "id_rsa"].iter().map(|n| dot.join(n)).collect(),
            use_agent: true,
            secrets: Some(SshHostSecrets::ssh_keyring(host_id)),
        }
    }
}

#[derive(Debug)]
pub enum SshConnectError {
    /// 사용자가 취소했다(Ctrl+C) 또는 묻는 곳이 사라졌다.
    Cancelled,
    /// 사용자에게 보일 사유(i18n, `\n` 으로 끝난다).
    Failed(String),
}

pub struct SshConnected {
    pub handle: client::Handle<SshClientHandler>,
    pub user: String,
}

// ── 호스트 키 ────────────────────────────────────────────────────────────────

#[derive(Debug, PartialEq)]
pub(crate) enum SshKnownHost {
    Known,
    Unknown,
    /// 같은 알고리즘의 다른 키가 기록돼 있다 — 파일의 실제 줄 번호(1부터).
    Changed { line: usize },
    Unreadable(String),
}

/// known_hosts 판정. 해시된 호스트(`|1|…`)와 `[host]:port` 표기는 russh 가 처리한다(설계 가정 A1).
pub(crate) fn ssh_known_host_verdict(host: &str, port: u16, key: &PublicKey, path: &Path) -> SshKnownHost {
    match russh::keys::check_known_hosts_path(host, port, key, path) {
        Ok(true) => SshKnownHost::Known,
        Ok(false) => SshKnownHost::Unknown,
        Err(russh::keys::Error::KeyChanged { line }) => SshKnownHost::Changed {
            line: ssh_known_hosts_physical_line(path, line),
        },
        Err(e) => SshKnownHost::Unreadable(e.to_string()),
    }
}

/// russh 의 줄 번호는 `#` 주석 줄을 세지 않는다 — 사용자가 편집기에서 찾을 실제 줄로 바꾼다.
fn ssh_known_hosts_physical_line(path: &Path, logical: usize) -> usize {
    let Ok(bytes) = std::fs::read(path) else {
        return logical;
    };
    let mut counted = 0;
    for (i, line) in bytes.split(|b| *b == b'\n').enumerate() {
        if line.first() == Some(&b'#') {
            continue;
        }
        counted += 1;
        if counted == logical {
            return i + 1;
        }
    }
    logical
}

fn ssh_key_fingerprint(key: &PublicKey) -> String {
    key.fingerprint(HashAlg::Sha256).to_string()
}

struct SshHostKeyQuestion {
    key: PublicKey,
    reply: oneshot::Sender<bool>,
}

/// russh 세션 태스크 안에서 돈다. 묻는 일은 직접 하지 않고 `ssh_connect` 에게 넘긴다 — 프롬프터는 접속 태스크가 쥐고 있다.
pub struct SshClientHandler {
    host: String,
    port: u16,
    known_hosts: PathBuf,
    ask: mpsc::Sender<SshHostKeyQuestion>,
    banners: mpsc::UnboundedSender<String>,
}

#[derive(Debug)]
pub enum SshHandlerError {
    Russh(russh::Error),
    /// 호스트 키를 거절했다 — 사용자에게 보일 사유.
    Refused(String),
}

impl From<russh::Error> for SshHandlerError {
    fn from(e: russh::Error) -> Self {
        SshHandlerError::Russh(e)
    }
}

impl client::Handler for SshClientHandler {
    type Error = SshHandlerError;

    async fn check_server_key(&mut self, server_key: &PublicKeyOrCertificate) -> Result<bool, Self::Error> {
        // 호스트 인증서는 알고리즘 목록에 올리지 않으므로(russh 기본값) 오지 않는다. 와도 CA 신뢰를 다루지 않으니 거절.
        let PublicKeyOrCertificate::PublicKey { key, .. } = server_key else {
            return Ok(false);
        };
        match ssh_known_host_verdict(&self.host, self.port, key, &self.known_hosts) {
            SshKnownHost::Known => Ok(true),
            SshKnownHost::Changed { line } => Err(SshHandlerError::Refused(text_ssh::ssh_term_hostkey_changed(
                &self.host,
                &self.known_hosts.display(),
                line,
                key.algorithm().as_str(),
                &ssh_key_fingerprint(key),
            ))),
            SshKnownHost::Unreadable(e) => Err(SshHandlerError::Refused(text_ssh::ssh_term_known_hosts_unreadable(
                &self.known_hosts.display(),
                &e,
            ))),
            SshKnownHost::Unknown => {
                let (reply, answer) = oneshot::channel();
                let question = SshHostKeyQuestion { key: key.clone(), reply };
                // 묻는 쪽이 사라졌으면(접속을 접었다) 받아들이지 않는다.
                if self.ask.send(question).await.is_err() {
                    return Ok(false);
                }
                Ok(answer.await.unwrap_or(false))
            }
        }
    }

    async fn auth_banner(&mut self, banner: &str, _session: &mut client::Session) -> Result<(), Self::Error> {
        // 받는 쪽이 이미 끝났으면 배너도 보일 곳이 없다.
        let _ = self.banners.send(banner.to_string());
        Ok(())
    }
}

/// 서버가 보낸 글(배너 · keyboard-interactive 문구)에서 제어 문자를 걷는다 — 터미널에 그대로 찍히므로
/// 이스케이프 시퀀스로 화면 · 제목을 바꾸지 못하게. 줄바꿈과 탭만 남긴다.
pub(crate) fn ssh_sanitize_remote_text(s: &str) -> String {
    s.chars().filter(|c| !c.is_control() || *c == '\n' || *c == '\t').collect()
}

async fn ssh_ask_host_key<P: SshPrompter>(
    prompter: &mut P,
    host: &str,
    port: u16,
    key: &PublicKey,
    known_hosts: &Path,
) -> Result<bool, SshConnectError> {
    let mut prompt = text_ssh::ssh_term_hostkey_unknown(
        &ssh_known_hosts_name(host, port),
        key.algorithm().as_str(),
        &ssh_key_fingerprint(key),
    );
    // OpenSSH 처럼 낱말 전체를 요구한다 — 실수로 친 y 한 글자로 신뢰가 생기지 않게.
    let yes = loop {
        let answer = prompter.ssh_confirm_host_key(&prompt).await.ok_or(SshConnectError::Cancelled)?;
        match answer.trim().to_ascii_lowercase().as_str() {
            "yes" => break true,
            "no" => break false,
            _ => prompt = text_ssh::ssh_term_answer_yes_or_no().to_string(),
        }
    };
    if yes {
        match russh::keys::known_hosts::learn_known_hosts_path(host, port, key, known_hosts) {
            Ok(()) => {
                prompter
                    .ssh_say(&text_ssh::ssh_term_hostkey_learned(&ssh_known_hosts_name(host, port), &known_hosts.display()))
                    .await
            }
            Err(e) => {
                log::warn!("ssh known_hosts write failed {}: {e}", known_hosts.display());
                prompter
                    .ssh_say(&text_ssh::ssh_term_hostkey_learn_failed(&known_hosts.display(), &e))
                    .await;
            }
        }
    }
    Ok(yes)
}

/// known_hosts 에 적히는 이름(포트 22 가 아니면 `[host]:port`) — 사용자에게도 이 이름으로 보인다.
fn ssh_known_hosts_name(host: &str, port: u16) -> String {
    if port == 22 {
        host.to_string()
    } else {
        format!("[{host}]:{port}")
    }
}

// ── 접속 ────────────────────────────────────────────────────────────────────

/// TCP → 핸드셰이크(호스트 키) → 사용자 이름 → 인증. 성공하면 인증된 핸들.
pub async fn ssh_connect<P: SshPrompter>(
    target: &SshTarget,
    env: &SshClientEnv,
    prompter: &mut P,
) -> Result<SshConnected, SshConnectError> {
    let where_ = target.ssh_target_text(None);
    let failed = |e: &dyn std::fmt::Display| SshConnectError::Failed(text_ssh::ssh_term_connect_failed(&where_, e));
    let timed_out = || SshConnectError::Failed(text_ssh::ssh_term_connect_timed_out(&where_, SSH_CONNECT_TIMEOUT.as_secs()));

    let tcp = match tokio::time::timeout(SSH_CONNECT_TIMEOUT, tokio::net::TcpStream::connect((target.host.as_str(), target.port))).await {
        Err(_) => return Err(timed_out()),
        Ok(Err(e)) => return Err(failed(&e)),
        Ok(Ok(s)) => s,
    };
    // 실패해도 입력 반응이 조금 늦을 뿐이다(Nagle).
    let _ = tcp.set_nodelay(true);

    let config = Arc::new(client::Config {
        keepalive_interval: Some(SSH_KEEPALIVE),
        ..Default::default()
    });
    let (ask_tx, mut ask_rx) = mpsc::channel::<SshHostKeyQuestion>(1);
    let (banner_tx, mut banner_rx) = mpsc::unbounded_channel::<String>();
    let handler = SshClientHandler {
        host: target.host.clone(),
        port: target.port,
        known_hosts: env.known_hosts.clone(),
        ask: ask_tx,
        banners: banner_tx,
    };
    let connecting = client::connect_stream(config, tcp, handler);
    tokio::pin!(connecting);
    let mut deadline = tokio::time::Instant::now() + SSH_CONNECT_TIMEOUT;
    let mut declined = false;
    let joined = loop {
        tokio::select! {
            r = &mut connecting => break r,
            Some(q) = ask_rx.recv() => {
                let yes = ssh_ask_host_key(prompter, &target.host, target.port, &q.key, &env.known_hosts).await?;
                declined = !yes;
                // 핸드셰이크가 그새 끝났으면 받을 곳이 없다 — 결과는 위 분기가 낸다.
                let _ = q.reply.send(yes);
                deadline = tokio::time::Instant::now() + SSH_CONNECT_TIMEOUT;
            }
            _ = tokio::time::sleep_until(deadline) => return Err(timed_out()),
        }
    };
    let mut handle = match joined {
        Ok(h) => h,
        Err(SshHandlerError::Refused(msg)) => return Err(SshConnectError::Failed(msg)),
        Err(SshHandlerError::Russh(_)) if declined => {
            return Err(SshConnectError::Failed(text_ssh::ssh_term_hostkey_declined().to_string()))
        }
        Err(SshHandlerError::Russh(e)) => return Err(failed(&e)),
    };

    let user = match target.user.clone() {
        Some(u) => u,
        None => loop {
            let u = prompter
                .ssh_ask(&text_ssh::ssh_term_ask_user(&target.host), true)
                .await
                .ok_or(SshConnectError::Cancelled)?;
            let u = u.trim();
            if !u.is_empty() {
                break u.to_string();
            }
        },
    };

    SshAuth {
        handle: &mut handle,
        user: &user,
        banners: &mut banner_rx,
        rsa_hash: None,
    }
    .ssh_authenticate(target, env, prompter)
    .await?;
    Ok(SshConnected { handle, user })
}

/// 인증 한 번의 상태. 실패하면 `methods` 를 서버가 알려 준 "남은 방법"으로 바꾼다.
struct SshAuth<'a> {
    handle: &'a mut client::Handle<SshClientHandler>,
    user: &'a str,
    banners: &'a mut mpsc::UnboundedReceiver<String>,
    /// RSA 서명 해시 — 서버에 한 번만 묻는다(최대 1초 기다린다).
    rsa_hash: Option<Option<HashAlg>>,
}

/// 결과를 반영한다. true = 성공.
fn ssh_auth_step(result: AuthResult, methods: &mut MethodSet) -> bool {
    match result {
        AuthResult::Success => true,
        AuthResult::Failure { remaining_methods, .. } => {
            *methods = remaining_methods;
            false
        }
    }
}

fn ssh_methods_text(methods: &MethodSet) -> String {
    if methods.is_empty() {
        return "-".into();
    }
    methods.iter().map(<&'static str>::from).collect::<Vec<_>>().join(", ")
}

impl SshAuth<'_> {
    /// 설계 S-K5 순서: none(서버가 받는 방법 알아내기) → 에이전트 → 키 파일 → (저장된 비밀번호) → keyboard-interactive → 비밀번호.
    /// 서버가 받지 않는 방법은 건너뛴다. 모두 실패하면 사유를 담은 `Failed`.
    async fn ssh_authenticate<P: SshPrompter>(
        &mut self,
        target: &SshTarget,
        env: &SshClientEnv,
        prompter: &mut P,
    ) -> Result<(), SshConnectError> {
        let lost = |e: &dyn std::fmt::Display| SshConnectError::Failed(text_ssh::ssh_term_connection_lost(e));
        let mut methods = MethodSet::empty();
        let r = self.handle.authenticate_none(self.user).await.map_err(|e| lost(&e))?;
        if ssh_auth_step(r, &mut methods) {
            return Ok(());
        }

        if env.use_agent && methods.contains(&MethodKind::PublicKey) {
            if let Some(mut agent) = ssh_agent_connect().await {
                match agent.request_identities().await {
                    Ok(ids) => {
                        for id in ids {
                            // 인증서 신원은 다루지 않는다(S4 범위 밖).
                            let AgentIdentity::PublicKey { key, .. } = id else { continue };
                            if !methods.contains(&MethodKind::PublicKey) {
                                break;
                            }
                            let hash = self.ssh_hash_for(key.algorithm().is_rsa()).await;
                            match self.handle.authenticate_publickey_with(self.user, key, hash, &mut agent).await {
                                Ok(r) => {
                                    if ssh_auth_step(r, &mut methods) {
                                        return Ok(());
                                    }
                                }
                                // 에이전트가 서명을 거절해도 다음 방법으로 간다 — 핸들은 그대로 쓸 수 있다.
                                Err(e) => log::info!("ssh agent sign failed {}: {e}", target.ssh_target_text(Some(self.user))),
                            }
                        }
                    }
                    Err(e) => log::info!("ssh agent identities unavailable: {e}"),
                }
            }
        }

        let secrets = env.secrets.as_ref();
        if methods.contains(&MethodKind::PublicKey) {
            let keys: Vec<PathBuf> = match &target.identity_file {
                Some(p) => vec![p.clone()],
                None => env.default_identities.iter().filter(|p| p.is_file()).cloned().collect(),
            };
            // 저장된 패스프레이즈는 접속 하나에 한 번만 — 잠긴 키를 처음 만났을 때 써 본다.
            let mut stored_passphrase = secrets.and_then(|s| s.ssh_secret_read(SshSecretKind::Passphrase));
            for path in keys {
                if !methods.contains(&MethodKind::PublicKey) {
                    break;
                }
                self.ssh_flush_banners(prompter).await;
                let Some(key) = ssh_load_key(prompter, &path, &mut stored_passphrase, secrets).await? else { continue };
                let hash = self.ssh_hash_for(key.algorithm().is_rsa()).await;
                let r = self
                    .handle
                    .authenticate_publickey(self.user, PrivateKeyWithHashAlg::new(Arc::new(key), hash))
                    .await
                    .map_err(|e| lost(&e))?;
                if ssh_auth_step(r, &mut methods) {
                    return Ok(());
                }
            }
        }

        // 저장된 비밀번호가 있으면 password 를 keyboard-interactive 보다 앞세운다. 흔한 서버(OpenSSH + PAM)는 둘 다 받는데,
        // keyboard-interactive 의 물음은 2단계 코드일 수 있어 자동으로 답하지 않는다 — 원래 순서대로면 저장된 비밀번호를
        // 써 보기도 전에 사용자에게 먼저 묻는다. 저장된 값은 한 번만 보낸다(틀린 값을 되풀이해 계정이 잠기지 않게).
        if methods.contains(&MethodKind::Password) {
            if let Some(stored) = secrets.and_then(|s| s.ssh_secret_read(SshSecretKind::Password)) {
                self.ssh_flush_banners(prompter).await;
                let r = self
                    .handle
                    .authenticate_password(self.user, stored.into_inner())
                    .await
                    .map_err(|e| lost(&e))?;
                if ssh_auth_step(r, &mut methods) {
                    prompter.ssh_say(text_ssh::ssh_term_password_stored_used()).await;
                    return Ok(());
                }
                ssh_stored_secret_rejected(prompter, secrets, SshSecretKind::Password).await;
            }
        }

        for attempt in 0..SSH_PROMPT_TRIES {
            if !methods.contains(&MethodKind::KeyboardInteractive) {
                break;
            }
            if attempt > 0 {
                prompter.ssh_say(text_ssh::ssh_term_password_denied()).await;
            }
            let mut r = self
                .handle
                .authenticate_keyboard_interactive_start(self.user, None::<String>)
                .await
                .map_err(|e| lost(&e))?;
            loop {
                match r {
                    KeyboardInteractiveAuthResponse::Success => return Ok(()),
                    KeyboardInteractiveAuthResponse::Failure { remaining_methods, .. } => {
                        methods = remaining_methods;
                        break;
                    }
                    KeyboardInteractiveAuthResponse::InfoRequest { name, instructions, prompts } => {
                        self.ssh_flush_banners(prompter).await;
                        for text in [name, instructions] {
                            let text = ssh_sanitize_remote_text(&text);
                            if !text.trim().is_empty() {
                                prompter.ssh_say(&format!("{}\n", text.trim_end())).await;
                            }
                        }
                        let mut answers = Vec::with_capacity(prompts.len());
                        for p in prompts {
                            let a = prompter
                                .ssh_ask(&ssh_sanitize_remote_text(&p.prompt), p.echo)
                                .await
                                .ok_or(SshConnectError::Cancelled)?;
                            answers.push(a);
                        }
                        r = self
                            .handle
                            .authenticate_keyboard_interactive_respond(answers)
                            .await
                            .map_err(|e| lost(&e))?;
                    }
                }
            }
        }

        for attempt in 0..SSH_PROMPT_TRIES {
            if !methods.contains(&MethodKind::Password) {
                break;
            }
            if attempt > 0 {
                prompter.ssh_say(text_ssh::ssh_term_password_denied()).await;
            }
            self.ssh_flush_banners(prompter).await;
            let password = prompter
                .ssh_ask(&text_ssh::ssh_term_password_prompt(self.user, &target.host), false)
                .await
                .ok_or(SshConnectError::Cancelled)?;
            let r = self.handle.authenticate_password(self.user, password).await.map_err(|e| lost(&e))?;
            if ssh_auth_step(r, &mut methods) {
                return Ok(());
            }
        }

        log::warn!(
            "ssh auth failed {} remaining={}",
            target.ssh_target_text(Some(self.user)),
            ssh_methods_text(&methods)
        );
        Err(SshConnectError::Failed(text_ssh::ssh_term_auth_failed(&ssh_methods_text(&methods))))
    }

    /// RSA 키면 서버가 받는 rsa-sha2 해시. 서버가 server-sig-algs 를 알리지 않으면 옛 ssh-rsa(SHA-1)로 둔다 —
    /// 그런 서버는 rsa-sha2 를 모르는 옛 서버다.
    async fn ssh_hash_for(&mut self, is_rsa: bool) -> Option<HashAlg> {
        if !is_rsa {
            return None;
        }
        if let Some(h) = self.rsa_hash {
            return h;
        }
        let h = match self.handle.best_supported_rsa_hash().await {
            Ok(Some(h)) => h,
            Ok(None) => None,
            Err(e) => {
                log::info!("ssh server-sig-algs unavailable: {e}");
                None
            }
        };
        self.rsa_hash = Some(h);
        h
    }

    async fn ssh_flush_banners<P: SshPrompter>(&mut self, prompter: &mut P) {
        while let Ok(b) = self.banners.try_recv() {
            let b = ssh_sanitize_remote_text(&b);
            if !b.trim().is_empty() {
                prompter.ssh_say(&format!("{}\n", b.trim_end())).await;
            }
        }
    }
}

/// 저장된 비밀이 맞지 않았다 — 지우고 알린다(다음 접속에서 또 틀린 값을 보내지 않게). 지우지 못하면 그것을 알린다.
async fn ssh_stored_secret_rejected<P: SshPrompter>(prompter: &mut P, secrets: Option<&SshHostSecrets>, kind: SshSecretKind) {
    let Some(secrets) = secrets else { return };
    match secrets.ssh_secret_delete(kind) {
        Ok(()) => {
            let text = match kind {
                SshSecretKind::Password => text_ssh::ssh_term_password_stored_wrong(),
                SshSecretKind::Passphrase => text_ssh::ssh_term_passphrase_stored_wrong(),
            };
            prompter.ssh_say(text).await;
        }
        Err(e) => {
            log::warn!("ssh keychain delete failed {} {kind:?}: {e}", secrets.host_id);
            prompter.ssh_say(&text_ssh::ssh_term_stored_secret_forget_failed(&e)).await;
        }
    }
}

/// 키 파일을 읽는다. 패스프레이즈가 걸려 있으면 저장된 것(`stored`, 한 번만)을 먼저 써 보고, 아니면 묻는다
/// (빈 답 = 이 키 건너뛰기). 못 쓰는 키는 알리고 None.
async fn ssh_load_key<P: SshPrompter>(
    prompter: &mut P,
    path: &Path,
    stored: &mut Option<Redacted<String>>,
    secrets: Option<&SshHostSecrets>,
) -> Result<Option<PrivateKey>, SshConnectError> {
    match russh::keys::load_secret_key(path, None) {
        Ok(k) => Ok(Some(k)),
        Err(russh::keys::Error::KeyIsEncrypted) => {
            if let Some(pass) = stored.take() {
                match russh::keys::load_secret_key(path, Some(pass.expose())) {
                    Ok(k) => {
                        prompter.ssh_say(text_ssh::ssh_term_passphrase_stored_used()).await;
                        return Ok(Some(k));
                    }
                    Err(_) => ssh_stored_secret_rejected(prompter, secrets, SshSecretKind::Passphrase).await,
                }
            }
            for _ in 0..SSH_PROMPT_TRIES {
                let pass = prompter
                    .ssh_ask(&text_ssh::ssh_term_passphrase_prompt(&path.display()), false)
                    .await
                    .ok_or(SshConnectError::Cancelled)?;
                if pass.is_empty() {
                    return Ok(None);
                }
                match russh::keys::load_secret_key(path, Some(&pass)) {
                    Ok(k) => return Ok(Some(k)),
                    Err(_) => prompter.ssh_say(text_ssh::ssh_term_passphrase_wrong()).await,
                }
            }
            Ok(None)
        }
        Err(e) => {
            log::info!("ssh key unusable {}: {e}", path.display());
            prompter.ssh_say(&text_ssh::ssh_term_key_unreadable(&path.display(), &e)).await;
            Ok(None)
        }
    }
}

type SshAgent = AgentClient<Box<dyn AgentStream + Send + Unpin + 'static>>;

/// 에이전트가 없거나 붙지 못하면 None(로그 한 줄) — 다음 방법으로 조용히 넘어간다.
async fn ssh_agent_connect() -> Option<SshAgent> {
    #[cfg(windows)]
    let connecting = async {
        AgentClient::connect_named_pipe(r"\\.\pipe\openssh-ssh-agent")
            .await
            .map(AgentClient::dynamic)
    };
    #[cfg(not(windows))]
    let connecting = async { AgentClient::connect_env().await.map(AgentClient::dynamic) };
    match tokio::time::timeout(SSH_AGENT_TIMEOUT, connecting).await {
        Ok(Ok(agent)) => Some(agent),
        Ok(Err(e)) => {
            log::info!("ssh agent unavailable: {e}");
            None
        }
        Err(_) => {
            log::info!("ssh agent did not answer within {}s", SSH_AGENT_TIMEOUT.as_secs());
            None
        }
    }
}

/// 테스트용 프롬프터 — 미리 정한 답을 차례로 낸다. 답이 떨어지면 취소.
#[cfg(test)]
pub(crate) struct SshScriptedPrompter {
    pub answers: std::collections::VecDeque<String>,
    pub asked: Vec<String>,
    pub said: String,
}

#[cfg(test)]
impl SshPrompter for SshScriptedPrompter {
    async fn ssh_say(&mut self, text: &str) {
        self.said.push_str(text);
    }
    async fn ssh_ask(&mut self, prompt: &str, _echo: bool) -> Option<String> {
        self.asked.push(prompt.to_string());
        self.answers.pop_front()
    }
}

/// 테스트 안 SSH 서버 — 127.0.0.1 임의 포트, 비밀번호 인증(tester/secret), 셸 채널은 받은 것을 되돌려 주고
/// `exit\r` 를 받으면 종료 코드 7 로 닫는다. 외부 sshd · 네트워크가 필요 없다.
#[cfg(test)]
pub(crate) mod ssh_test_server {
    use std::collections::{HashMap, HashSet};
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use russh::keys::{Algorithm, PrivateKey, PublicKey};
    use russh::server::{self, Auth, Msg, Session};
    use russh::{Channel, ChannelId, MethodKind, MethodSet};

    #[derive(Default)]
    pub struct SshTestState {
        pub auth_attempts: AtomicUsize,
        pub kbd_attempts: AtomicUsize,
        /// 있으면 이 공개 키의 publickey 인증을 받는다(서버가 PublicKey 방법을 알릴 때).
        pub authorized_key: Mutex<Option<PublicKey>>,
        pub pty: Mutex<Option<(String, u32, u32)>>,
        pub window: Mutex<Option<(u32, u32)>>,
        pub typed: Mutex<Vec<u8>>,
        /// 있으면 `sftp` 서브시스템을 받아 이 폴더를 `/` 로 보인다(ssh_sftp.rs 의 테스트 파일시스템).
        pub sftp_root: Mutex<Option<PathBuf>>,
        /// SFTP 나열에 덧붙일 가짜 항목 `(폴더, 이름)` — 만들 수 없는 이름을 주는 서버를 꾸민다.
        pub sftp_fakes: Mutex<Vec<(String, String)>>,
    }

    pub struct SshTestServer {
        pub port: u16,
        pub host_key: PublicKey,
        pub state: Arc<SshTestState>,
    }

    /// 접속 하나마다 새로 만든다 — 채널 번호는 접속마다 0 부터라 채널 장부를 접속끼리 나누면 안 된다.
    struct SshTestHandler {
        state: Arc<SshTestState>,
        /// 서브시스템 요청이 오면 그 채널을 SFTP 서버에 넘긴다 — 셸 채널은 쥐고만 있다.
        channels: HashMap<ChannelId, Channel<Msg>>,
        /// SFTP 로 넘긴 채널 — russh 는 채널 객체와 `data` 콜백 둘 다에 데이터를 준다. 셸 에코가 SFTP 패킷을 되돌려 보내지 않게.
        sftp_channels: HashSet<ChannelId>,
    }

    impl server::Handler for SshTestHandler {
        type Error = russh::Error;

        async fn auth_none(&mut self, _user: &str) -> Result<Auth, Self::Error> {
            self.state.auth_attempts.fetch_add(1, Ordering::SeqCst);
            Ok(Auth::reject())
        }

        async fn auth_password(&mut self, user: &str, password: &str) -> Result<Auth, Self::Error> {
            self.state.auth_attempts.fetch_add(1, Ordering::SeqCst);
            // 거절할 때 비밀번호를 남은 방법으로 다시 알린다 — russh 서버 기본값은 한 번 틀리면 password 를 지워
            // 재시도를 막는데, OpenSSH sshd 는 MaxAuthTries 까지 받는다.
            Ok(if user == "tester" && password == "secret" {
                Auth::Accept
            } else {
                Auth::Reject {
                    proceed_with_methods: Some(MethodSet::from(&[MethodKind::Password][..])),
                    partial_success: false,
                }
            })
        }

        async fn auth_keyboard_interactive<'a>(
            &'a mut self,
            _user: &str,
            _submethods: &str,
            _response: Option<server::Response<'a>>,
        ) -> Result<Auth, Self::Error> {
            self.state.kbd_attempts.fetch_add(1, Ordering::SeqCst);
            Ok(Auth::Reject {
                proceed_with_methods: Some(MethodSet::from(&[MethodKind::Password][..])),
                partial_success: false,
            })
        }

        async fn auth_publickey(&mut self, _user: &str, key: server::VerifiedPublicKey<'_>) -> Result<Auth, Self::Error> {
            self.state.auth_attempts.fetch_add(1, Ordering::SeqCst);
            let ok = self.state.authorized_key.lock().unwrap_or_else(|e| e.into_inner()).as_ref() == Some(key.public_key);
            Ok(if ok { Auth::Accept } else { Auth::reject() })
        }

        async fn channel_open_session(
            &mut self,
            channel: Channel<Msg>,
            reply: server::ChannelOpenHandle,
            _session: &mut Session,
        ) -> Result<(), Self::Error> {
            self.channels.insert(channel.id(), channel);
            reply.accept().await;
            Ok(())
        }

        async fn pty_request(
            &mut self,
            channel: ChannelId,
            term: &str,
            col_width: u32,
            row_height: u32,
            _pix_width: u32,
            _pix_height: u32,
            _modes: &[(russh::Pty, u32)],
            session: &mut Session,
        ) -> Result<(), Self::Error> {
            *self.state.pty.lock().unwrap_or_else(|e| e.into_inner()) = Some((term.to_string(), col_width, row_height));
            session.channel_success(channel)
        }

        async fn shell_request(&mut self, channel: ChannelId, session: &mut Session) -> Result<(), Self::Error> {
            session.channel_success(channel)?;
            session.data(channel, b"WELCOME\r\n".to_vec())
        }

        async fn data(&mut self, channel: ChannelId, data: &[u8], session: &mut Session) -> Result<(), Self::Error> {
            if self.sftp_channels.contains(&channel) {
                return Ok(());
            }
            let done = {
                let mut typed = self.state.typed.lock().unwrap_or_else(|e| e.into_inner());
                typed.extend_from_slice(data);
                typed.windows(5).any(|w| w == b"exit\r")
            };
            if done {
                session.exit_status_request(channel, 7)?;
                session.eof(channel)?;
                return session.close(channel);
            }
            session.data(channel, data.to_vec())
        }

        async fn subsystem_request(&mut self, channel: ChannelId, name: &str, session: &mut Session) -> Result<(), Self::Error> {
            let root = self.state.sftp_root.lock().unwrap_or_else(|e| e.into_inner()).clone();
            match (name, root, self.channels.remove(&channel)) {
                ("sftp", Some(root), Some(ch)) => {
                    session.channel_success(channel)?;
                    self.sftp_channels.insert(channel);
                    let fakes = self.state.sftp_fakes.lock().unwrap_or_else(|e| e.into_inner()).clone();
                    crate::ssh::ssh_sftp::ssh_sftp_test_fs::ssh_sftp_test_serve(ch, root, fakes).await;
                    Ok(())
                }
                _ => session.channel_failure(channel),
            }
        }

        async fn window_change_request(
            &mut self,
            _channel: ChannelId,
            col_width: u32,
            row_height: u32,
            _pix_width: u32,
            _pix_height: u32,
            _session: &mut Session,
        ) -> Result<(), Self::Error> {
            *self.state.window.lock().unwrap_or_else(|e| e.into_inner()) = Some((col_width, row_height));
            Ok(())
        }
    }

    pub fn ssh_test_key() -> PrivateKey {
        PrivateKey::random(&mut russh::keys::key::safe_rng(), Algorithm::Ed25519).expect("ed25519 key")
    }

    pub fn ssh_test_server_start() -> SshTestServer {
        ssh_test_server_start_with(&[MethodKind::Password])
    }

    /// `methods`: 서버가 알리는 인증 방법. keyboard-interactive 는 늘 거절하고(시도 수만 센다) password 로 넘긴다.
    pub fn ssh_test_server_start_with(methods: &[MethodKind]) -> SshTestServer {
        let key = ssh_test_key();
        let host_key = key.public_key().clone();
        let config = Arc::new(server::Config {
            keys: vec![key],
            methods: MethodSet::from(methods),
            auth_rejection_time: Duration::ZERO,
            auth_rejection_time_initial: Some(Duration::ZERO),
            ..Default::default()
        });
        let listener = tauri::async_runtime::block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let state = Arc::new(SshTestState::default());
        let shared = Arc::clone(&state);
        tauri::async_runtime::spawn(async move {
            while let Ok((sock, _)) = listener.accept().await {
                let config = Arc::clone(&config);
                let handler = SshTestHandler {
                    state: Arc::clone(&shared),
                    channels: HashMap::new(),
                    sftp_channels: HashSet::new(),
                };
                tokio::spawn(async move {
                    if let Ok(running) = server::run_stream(config, sock, handler).await {
                        // 테스트 서버 — 세션 오류는 클라이언트 쪽 단언이 잡는다.
                        let _ = running.await;
                    }
                });
            }
        });
        SshTestServer { port, host_key, state }
    }
}

#[cfg(test)]
mod tests {
    use super::ssh_test_server::{ssh_test_key, ssh_test_server_start, ssh_test_server_start_with, SshTestServer};
    use super::*;
    use crate::ssh::ssh_secrets::{SshMemorySecretStore, SshSecretStore};
    use std::sync::atomic::Ordering;

    fn ssh_test_target(port: u16, user: Option<&str>) -> SshTarget {
        SshTarget {
            label: "t".into(),
            host: "127.0.0.1".into(),
            port,
            user: user.map(str::to_string),
            identity_file: None,
        }
    }

    fn ssh_test_env(known_hosts: &Path) -> SshClientEnv {
        SshClientEnv {
            known_hosts: known_hosts.to_path_buf(),
            default_identities: Vec::new(),
            use_agent: false,
            secrets: None,
        }
    }

    /// 호스트 `h1` 의 비밀을 메모리 저장소에 미리 넣는다 — 실제 키체인은 건드리지 않는다.
    fn ssh_test_env_with_secrets(known_hosts: &Path, stored: &[(SshSecretKind, &str)]) -> (SshClientEnv, Arc<SshMemorySecretStore>) {
        let store = Arc::new(SshMemorySecretStore::default());
        for (kind, v) in stored {
            store.ssh_secret_write("h1", *kind, &Redacted::new(v.to_string())).expect("write");
        }
        let env = SshClientEnv {
            secrets: Some(SshHostSecrets {
                host_id: "h1".into(),
                store: Arc::clone(&store) as Arc<dyn SshSecretStore>,
            }),
            ..ssh_test_env(known_hosts)
        };
        (env, store)
    }

    /// 호스트 키를 미리 적어 둔 known_hosts — 접속 중 질문이 비밀번호 · 패스프레이즈뿐이게.
    fn ssh_known_hosts_for(srv: &SshTestServer, dir: &Path) -> PathBuf {
        let kh = dir.join("known_hosts");
        let ours = srv.host_key.to_openssh().expect("openssh");
        std::fs::write(&kh, format!("[127.0.0.1]:{} {ours}\n", srv.port)).expect("write");
        kh
    }

    fn ssh_prompter(answers: &[&str]) -> SshScriptedPrompter {
        SshScriptedPrompter {
            answers: answers.iter().map(|s| s.to_string()).collect(),
            asked: Vec::new(),
            said: String::new(),
        }
    }

    #[test]
    fn ssh_unknown_host_key_answered_no_never_authenticates() {
        let srv = ssh_test_server_start();
        let dir = tempfile::tempdir().expect("tempdir");
        let kh = dir.path().join("known_hosts");
        let mut p = ssh_prompter(&["no"]);
        let r = tauri::async_runtime::block_on(ssh_connect(&ssh_test_target(srv.port, Some("tester")), &ssh_test_env(&kh), &mut p));
        match r {
            Err(SshConnectError::Failed(m)) => assert_eq!(m, text_ssh::ssh_term_hostkey_declined()),
            Err(e) => panic!("unexpected error {e:?}"),
            Ok(_) => panic!("connected although the host key was declined"),
        }
        assert_eq!(p.asked.len(), 1, "only the host key question: {:?}", p.asked);
        assert!(p.asked[0].contains(&ssh_key_fingerprint(&srv.host_key)), "fingerprint shown: {}", p.asked[0]);
        assert_eq!(srv.state.auth_attempts.load(Ordering::SeqCst), 0, "no auth attempt after 'no'");
        assert!(!kh.exists(), "declined key must not be learned");
    }

    #[test]
    fn ssh_changed_host_key_is_refused_with_line_number() {
        let srv = ssh_test_server_start();
        let dir = tempfile::tempdir().expect("tempdir");
        let kh = dir.path().join("known_hosts");
        let other = ssh_test_key().public_key().to_openssh().expect("openssh");
        std::fs::write(&kh, format!("# comment line\n[127.0.0.1]:{} {other}\n", srv.port)).expect("write");
        let mut p = ssh_prompter(&["yes", "secret"]);
        let r = tauri::async_runtime::block_on(ssh_connect(&ssh_test_target(srv.port, Some("tester")), &ssh_test_env(&kh), &mut p));
        let expected = text_ssh::ssh_term_hostkey_changed(
            "127.0.0.1",
            &kh.display(),
            2,
            srv.host_key.algorithm().as_str(),
            &ssh_key_fingerprint(&srv.host_key),
        );
        match r {
            Err(SshConnectError::Failed(m)) => assert_eq!(m, expected),
            Err(e) => panic!("unexpected error {e:?}"),
            Ok(_) => panic!("connected although the recorded host key differs"),
        }
        assert!(p.asked.is_empty(), "a changed key is never asked about: {:?}", p.asked);
        assert_eq!(srv.state.auth_attempts.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn ssh_known_host_key_connects_with_password_retry() {
        let srv = ssh_test_server_start();
        let dir = tempfile::tempdir().expect("tempdir");
        let kh = dir.path().join("known_hosts");
        let ours = srv.host_key.to_openssh().expect("openssh");
        std::fs::write(&kh, format!("[127.0.0.1]:{} {ours}\n", srv.port)).expect("write");
        let mut p = ssh_prompter(&["wrong", "secret"]);
        let r = tauri::async_runtime::block_on(ssh_connect(&ssh_test_target(srv.port, Some("tester")), &ssh_test_env(&kh), &mut p));
        let c = r.expect("connected");
        assert_eq!(c.user, "tester");
        let pw = text_ssh::ssh_term_password_prompt("tester", "127.0.0.1");
        assert_eq!(p.asked, [pw.clone(), pw]);
        assert_eq!(p.said.matches(text_ssh::ssh_term_password_denied()).count(), 1);
    }

    #[test]
    fn ssh_stored_password_connects_without_asking() {
        let srv = ssh_test_server_start();
        let dir = tempfile::tempdir().expect("tempdir");
        let kh = ssh_known_hosts_for(&srv, dir.path());
        let (env, store) = ssh_test_env_with_secrets(&kh, &[(SshSecretKind::Password, "secret")]);
        let mut p = ssh_prompter(&[]);
        let r = tauri::async_runtime::block_on(ssh_connect(&ssh_test_target(srv.port, Some("tester")), &env, &mut p));
        r.expect("connected with the stored password");
        assert!(p.asked.is_empty(), "never asked: {:?}", p.asked);
        assert!(p.said.contains(text_ssh::ssh_term_password_stored_used()), "said: {}", p.said);
        assert!(store.ssh_has("h1", SshSecretKind::Password), "a working password stays stored");
    }

    #[test]
    fn ssh_wrong_stored_password_is_forgotten_then_asked_once_sent() {
        let srv = ssh_test_server_start();
        let dir = tempfile::tempdir().expect("tempdir");
        let kh = ssh_known_hosts_for(&srv, dir.path());
        let (env, store) = ssh_test_env_with_secrets(&kh, &[(SshSecretKind::Password, "stale")]);
        let mut p = ssh_prompter(&["secret"]);
        let r = tauri::async_runtime::block_on(ssh_connect(&ssh_test_target(srv.port, Some("tester")), &env, &mut p));
        r.expect("connected with the typed password");
        assert_eq!(p.asked, [text_ssh::ssh_term_password_prompt("tester", "127.0.0.1")]);
        assert!(p.said.contains(text_ssh::ssh_term_password_stored_wrong()), "said: {}", p.said);
        assert!(!store.ssh_has("h1", SshSecretKind::Password), "the wrong password is deleted");
        // none + 저장값 한 번 + 입력값 한 번 — 틀린 저장값을 되풀이하지 않는다.
        assert_eq!(srv.state.auth_attempts.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn ssh_stored_password_goes_before_keyboard_interactive() {
        let methods = [MethodKind::KeyboardInteractive, MethodKind::Password];
        let srv = ssh_test_server_start_with(&methods);
        let dir = tempfile::tempdir().expect("tempdir");
        let kh = ssh_known_hosts_for(&srv, dir.path());
        let (env, _store) = ssh_test_env_with_secrets(&kh, &[(SshSecretKind::Password, "secret")]);
        let mut p = ssh_prompter(&[]);
        let r = tauri::async_runtime::block_on(ssh_connect(&ssh_test_target(srv.port, Some("tester")), &env, &mut p));
        r.expect("connected with the stored password");
        assert!(p.asked.is_empty(), "never asked: {:?}", p.asked);
        assert_eq!(srv.state.kbd_attempts.load(Ordering::SeqCst), 0, "keyboard-interactive not tried first");

        // 저장값이 없으면 원래 순서(keyboard-interactive → password) 그대로다.
        let srv = ssh_test_server_start_with(&methods);
        let kh = ssh_known_hosts_for(&srv, dir.path());
        let mut p = ssh_prompter(&["secret"]);
        let r = tauri::async_runtime::block_on(ssh_connect(&ssh_test_target(srv.port, Some("tester")), &ssh_test_env(&kh), &mut p));
        r.expect("connected with the typed password");
        assert_eq!(srv.state.kbd_attempts.load(Ordering::SeqCst), 1);
        assert_eq!(p.asked, [text_ssh::ssh_term_password_prompt("tester", "127.0.0.1")]);
    }

    /// 패스프레이즈 `pp` 로 잠긴 키 파일 — 서버는 그 공개 키만 받는다.
    fn ssh_locked_key_server(dir: &Path) -> (SshTestServer, PathBuf) {
        let srv = ssh_test_server_start_with(&[MethodKind::PublicKey]);
        let key = ssh_test_key();
        *srv.state.authorized_key.lock().unwrap_or_else(|e| e.into_inner()) = Some(key.public_key().clone());
        let locked = key.encrypt(&mut russh::keys::key::safe_rng(), "pp").expect("encrypt");
        let path = dir.join("id_locked");
        let text = locked.to_openssh(russh::keys::ssh_key::LineEnding::LF).expect("openssh");
        std::fs::write(&path, text.as_bytes()).expect("write key");
        (srv, path)
    }

    #[test]
    fn ssh_stored_passphrase_unlocks_key_or_is_forgotten() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (srv, key_path) = ssh_locked_key_server(dir.path());
        let kh = ssh_known_hosts_for(&srv, dir.path());
        let mut target = ssh_test_target(srv.port, Some("tester"));
        target.identity_file = Some(key_path);

        let (env, store) = ssh_test_env_with_secrets(&kh, &[(SshSecretKind::Passphrase, "pp")]);
        let mut p = ssh_prompter(&[]);
        tauri::async_runtime::block_on(ssh_connect(&target, &env, &mut p)).expect("unlocked with the stored passphrase");
        assert!(p.asked.is_empty(), "never asked: {:?}", p.asked);
        assert!(p.said.contains(text_ssh::ssh_term_passphrase_stored_used()), "said: {}", p.said);
        assert!(store.ssh_has("h1", SshSecretKind::Passphrase));

        let (env, store) = ssh_test_env_with_secrets(&kh, &[(SshSecretKind::Passphrase, "stale")]);
        let mut p = ssh_prompter(&["pp"]);
        tauri::async_runtime::block_on(ssh_connect(&target, &env, &mut p)).expect("unlocked with the typed passphrase");
        let path = target.identity_file.as_ref().expect("path");
        assert_eq!(p.asked, [text_ssh::ssh_term_passphrase_prompt(&path.display())]);
        assert!(p.said.contains(text_ssh::ssh_term_passphrase_stored_wrong()), "said: {}", p.said);
        assert!(!store.ssh_has("h1", SshSecretKind::Passphrase), "the wrong passphrase is deleted");
    }

    #[test]
    fn ssh_known_hosts_physical_line_skips_comment_lines() {
        let dir = tempfile::tempdir().expect("tempdir");
        let kh = dir.path().join("known_hosts");
        std::fs::write(&kh, "# a\n# b\nhost1 x\n\nhost2 y\n").expect("write");
        assert_eq!(ssh_known_hosts_physical_line(&kh, 1), 3);
        assert_eq!(ssh_known_hosts_physical_line(&kh, 3), 5);
    }

    #[test]
    fn ssh_sanitize_remote_text_drops_escape_sequences() {
        assert_eq!(ssh_sanitize_remote_text("hi\u{1b}]0;x\u{7}\r\nthere\t!"), "hi]0;x\nthere\t!");
    }
}
