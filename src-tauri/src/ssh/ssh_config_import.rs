//! `~/.ssh/config` 가져오기(설계 S-K6) — 내장 클라이언트는 config 를 따르지 않으므로 `Host` 별칭마다 흔한 넷
//! (`HostName`·`User`·`Port`·`IdentityFile`)만 풀어 저장 후보로 만든다. 순수 파서 + 파일 읽기 한 곳.
//!
//! 값 결정은 OpenSSH 규칙을 따른다: 블록을 위에서부터 보며 별칭에 맞는 블록(와일드카드 `Host *` 포함)의 값을
//! **처음 나온 것만** 쓴다. `ProxyJump`·`ProxyCommand`·`Include`·`Match` 는 옮길 수 없다 — 그 후보에
//! `unsupported` 로 이름을 남긴다(목록에서 "지원하지 않는 설정"으로 보인다).

use std::path::Path;

use serde::Serialize;

use super::ssh_hosts::ssh_expand_tilde;

/// TS `SshConfigCandidate`(src/lib/ipc.ts)와 같은 모양이다.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SshConfigCandidate {
    pub alias: String,
    pub host: String,
    pub port: Option<u16>,
    pub user: Option<String>,
    pub identity_file: Option<String>,
    pub unsupported: Option<String>,
}

/// 블록 하나 — 첫 `Host`/`Match` 앞의 지시어는 모든 호스트에 걸리는 블록이다.
enum SshConfigScope {
    Global,
    Host(Vec<String>),
    /// `Match` 는 평가하지 않는다. `Some(패턴)` = `Match host …`/`originalhost …` 만 쓴 블록 → 그 패턴에 맞는 별칭만,
    /// `None` = 다른 조건(exec·user·all …) → 어느 별칭에 걸릴지 모르므로 전부.
    Match(Option<Vec<String>>),
}

struct SshConfigBlock {
    scope: SshConfigScope,
    /// (소문자 키워드, 인자들)
    directives: Vec<(String, Vec<String>)>,
}

/// `~/.ssh/config` 를 읽어 후보로. 파일이 없으면 빈 목록.
pub fn ssh_config_candidates_from_home(home: &Path) -> Result<Vec<SshConfigCandidate>, String> {
    let path = home.join(".ssh").join("config");
    match std::fs::read(&path) {
        Ok(bytes) => Ok(ssh_config_parse(&String::from_utf8_lossy(&bytes), Some(home))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(crate::i18n::text_ssh::ssh_config_read_failed(&path.display(), &e)),
    }
}

pub fn ssh_config_parse(text: &str, home: Option<&Path>) -> Vec<SshConfigCandidate> {
    let blocks = ssh_config_blocks(text);
    let mut aliases: Vec<String> = Vec::new();
    for b in &blocks {
        if let SshConfigScope::Host(patterns) = &b.scope {
            for p in patterns {
                let concrete = !p.starts_with('!') && !p.contains(['*', '?']);
                if concrete && !aliases.iter().any(|a| a.eq_ignore_ascii_case(p)) {
                    aliases.push(p.clone());
                }
            }
        }
    }
    aliases.iter().map(|alias| ssh_config_resolve(&blocks, alias, home)).collect()
}

fn ssh_config_resolve(blocks: &[SshConfigBlock], alias: &str, home: Option<&Path>) -> SshConfigCandidate {
    let mut host: Option<String> = None;
    let mut port: Option<Option<u16>> = None;
    let mut user: Option<String> = None;
    let mut identity: Option<String> = None;
    let mut unsupported: Option<String> = None;
    for b in blocks {
        let applies = match &b.scope {
            SshConfigScope::Global => true,
            SshConfigScope::Host(patterns) => ssh_config_patterns_match(patterns, alias),
            SshConfigScope::Match(Some(patterns)) => ssh_config_patterns_match(patterns, alias),
            SshConfigScope::Match(None) => true,
        };
        if !applies {
            continue;
        }
        if let SshConfigScope::Match(_) = b.scope {
            // 값은 옮기지 않는다(조건을 평가하지 않으므로). 무언가를 바꾸는 블록이면 표시만 한다.
            if !b.directives.is_empty() && unsupported.is_none() {
                unsupported = Some("Match".into());
            }
            continue;
        }
        for (key, args) in &b.directives {
            let first = args.first().map(String::as_str).unwrap_or("");
            match key.as_str() {
                "hostname" if host.is_none() => host = Some(ssh_config_expand_hostname(first, alias)),
                "port" if port.is_none() => port = Some(first.parse::<u16>().ok().filter(|p| *p != 0)),
                "user" if user.is_none() => user = Some(first.to_string()),
                "identityfile" if identity.is_none() => {
                    identity = Some(ssh_config_expand_identity(first, home));
                }
                "proxyjump" | "proxycommand" if !first.eq_ignore_ascii_case("none") && unsupported.is_none() => {
                    unsupported = Some(if key == "proxyjump" { "ProxyJump" } else { "ProxyCommand" }.into());
                }
                "include" if unsupported.is_none() => unsupported = Some("Include".into()),
                _ => {}
            }
        }
    }
    SshConfigCandidate {
        alias: alias.to_string(),
        host: host.filter(|h| !h.is_empty()).unwrap_or_else(|| alias.to_string()),
        port: port.flatten(),
        user: user.filter(|u| !u.is_empty()),
        identity_file: identity.filter(|i| !i.is_empty()),
        unsupported,
    }
}

fn ssh_config_blocks(text: &str) -> Vec<SshConfigBlock> {
    let mut blocks = vec![SshConfigBlock {
        scope: SshConfigScope::Global,
        directives: Vec::new(),
    }];
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, args)) = ssh_config_split(line) else {
            continue;
        };
        match key.as_str() {
            "host" => blocks.push(SshConfigBlock {
                scope: SshConfigScope::Host(args),
                directives: Vec::new(),
            }),
            "match" => blocks.push(SshConfigBlock {
                scope: SshConfigScope::Match(ssh_config_match_hosts(&args)),
                directives: Vec::new(),
            }),
            _ => {
                if let Some(b) = blocks.last_mut() {
                    b.directives.push((key, args));
                }
            }
        }
    }
    blocks
}

/// `Match host a,b originalhost c` 처럼 호스트 조건만 있으면 그 패턴들, 다른 조건이 하나라도 있으면 None.
fn ssh_config_match_hosts(args: &[String]) -> Option<Vec<String>> {
    let mut patterns = Vec::new();
    let mut it = args.iter();
    while let Some(crit) = it.next() {
        let crit = crit.to_ascii_lowercase();
        if crit != "host" && crit != "originalhost" {
            return None;
        }
        patterns.extend(it.next()?.split(',').map(str::to_string));
    }
    (!patterns.is_empty()).then_some(patterns)
}

/// 한 줄 → (소문자 키워드, 인자). `Key Value` · `Key=Value` · `Key = Value` 모두 받고, 인자는 큰따옴표로 묶을 수 있다.
fn ssh_config_split(line: &str) -> Option<(String, Vec<String>)> {
    let end = line.find(|c: char| c.is_whitespace() || c == '=').unwrap_or(line.len());
    let key = line[..end].to_ascii_lowercase();
    if key.is_empty() {
        return None;
    }
    let mut rest = line[end..].trim_start();
    if let Some(r) = rest.strip_prefix('=') {
        rest = r.trim_start();
    }
    Some((key, ssh_config_tokens(rest)))
}

/// 공백으로 가르되 `"…"` 안의 공백은 지킨다. 줄 끝 주석(`# …`, 따옴표 밖)은 버린다.
fn ssh_config_tokens(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_quote = false;
    let mut started = false;
    for c in s.chars() {
        match c {
            '"' => {
                in_quote = !in_quote;
                started = true;
            }
            '#' if !in_quote && !started => break,
            c if c.is_whitespace() && !in_quote => {
                if started {
                    out.push(std::mem::take(&mut cur));
                    started = false;
                }
            }
            c => {
                cur.push(c);
                started = true;
            }
        }
    }
    if started {
        out.push(cur);
    }
    out
}

/// 패턴 목록이 별칭에 맞는가 — 맞는 긍정 패턴이 하나라도 있고 맞는 부정(`!`) 패턴이 없을 때.
fn ssh_config_patterns_match(patterns: &[String], alias: &str) -> bool {
    let mut hit = false;
    for p in patterns {
        if let Some(neg) = p.strip_prefix('!') {
            if ssh_glob_match(neg, alias) {
                return false;
            }
        } else if ssh_glob_match(p, alias) {
            hit = true;
        }
    }
    hit
}

/// `*`·`?` 글롭, ASCII 대소문자 무시(OpenSSH 도 호스트 이름을 소문자로 비교한다).
fn ssh_glob_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.to_ascii_lowercase().chars().collect();
    let t: Vec<char> = text.to_ascii_lowercase().chars().collect();
    let (mut pi, mut ti) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some((pi, ti));
            pi += 1;
        } else if let Some((sp, st)) = star {
            pi = sp + 1;
            ti = st + 1;
            star = Some((sp, st + 1));
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|c| *c == '*')
}

/// `HostName` 의 `%h`(= 별칭)·`%%`. 다른 토큰은 그대로 둔다 — 저장할 때 검사가 걸러 사용자가 고친다.
fn ssh_config_expand_hostname(v: &str, alias: &str) -> String {
    v.replace("%%", "\u{0}").replace("%h", alias).replace('\u{0}', "%")
}

/// `IdentityFile` 의 `~/` · `%d`(홈). 펴지 못하면 원문 그대로.
fn ssh_config_expand_identity(v: &str, home: Option<&Path>) -> String {
    let v = match home {
        Some(h) if v.starts_with("%d") => format!("{}{}", h.display(), &v[2..]),
        _ => v.to_string(),
    };
    ssh_expand_tilde(&v, home).map_or(v, |p| p.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn ssh_find<'a>(c: &'a [SshConfigCandidate], alias: &str) -> &'a SshConfigCandidate {
        c.iter().find(|x| x.alias == alias).unwrap_or_else(|| panic!("no candidate {alias}"))
    }

    #[test]
    fn ssh_config_parse_reads_common_four_with_quotes_equals_and_comments() {
        let home = PathBuf::from("/home/me");
        let text = "\
# 전역 주석
User globaluser

Host web-1 web-alias
    HostName 10.0.0.5   # 줄 끝 주석
    Port=2222
    User = deploy
    IdentityFile \"~/.ssh/my key\"

host=db-1
  hostname db.internal
  identityfile ~/.ssh/id_db
  IdentityFile ~/.ssh/second_is_ignored

Host gen
";
        let c = ssh_config_parse(text, Some(&home));
        assert_eq!(c.iter().map(|x| x.alias.as_str()).collect::<Vec<_>>(), ["web-1", "web-alias", "db-1", "gen"]);

        let web = ssh_find(&c, "web-1");
        assert_eq!(web.host, "10.0.0.5");
        assert_eq!(web.port, Some(2222));
        // 전역 User 가 먼저 나왔다 — 처음 나온 값이 이긴다(OpenSSH 규칙).
        assert_eq!(web.user.as_deref(), Some("globaluser"));
        assert_eq!(web.identity_file.as_deref().map(PathBuf::from), Some(home.join(".ssh/my key")));
        assert_eq!(web.unsupported, None);
        assert_eq!(ssh_find(&c, "web-alias").host, "10.0.0.5");

        let db = ssh_find(&c, "db-1");
        assert_eq!(db.host, "db.internal");
        assert_eq!(db.port, None);
        assert_eq!(db.identity_file.as_deref().map(PathBuf::from), Some(home.join(".ssh/id_db")));

        // HostName 이 없으면 별칭이 주소다.
        assert_eq!(ssh_find(&c, "gen").host, "gen");
    }

    #[test]
    fn ssh_config_parse_wildcards_are_not_candidates_but_apply() {
        let text = "\
Host *.corp !skip.corp
    User corpuser
Host app.corp skip.corp
Host *
    Port 2200
    IdentityFile %d/.ssh/id_ed25519
Host ??
";
        let c = ssh_config_parse(text, Some(Path::new("/h")));
        assert_eq!(c.iter().map(|x| x.alias.as_str()).collect::<Vec<_>>(), ["app.corp", "skip.corp"]);
        let app = ssh_find(&c, "app.corp");
        assert_eq!(app.user.as_deref(), Some("corpuser"));
        assert_eq!(app.port, Some(2200));
        assert_eq!(app.identity_file.as_deref().map(PathBuf::from), Some(PathBuf::from("/h/.ssh/id_ed25519")));
        // 부정 패턴에 걸린 별칭에는 그 블록이 안 걸린다.
        assert_eq!(ssh_find(&c, "skip.corp").user, None);
    }

    #[test]
    fn ssh_config_parse_marks_unsupported() {
        let text = "\
Host jumped
    ProxyJump bastion
Host plain
    ProxyCommand none
Host cmd
    ProxyCommand ssh -W %h:%p bastion
Host matched other
Match host matched
    User x
Match exec \"true\"
";
        let c = ssh_config_parse(text, None);
        assert_eq!(ssh_find(&c, "jumped").unsupported.as_deref(), Some("ProxyJump"));
        assert_eq!(ssh_find(&c, "plain").unsupported, None);
        assert_eq!(ssh_find(&c, "cmd").unsupported.as_deref(), Some("ProxyCommand"));
        // Match host … 는 그 호스트만, 값도 옮기지 않는다.
        assert_eq!(ssh_find(&c, "matched").unsupported.as_deref(), Some("Match"));
        assert_eq!(ssh_find(&c, "matched").user, None);
        // 지시어가 없는 Match exec 블록은 아무것도 바꾸지 않는다.
        assert_eq!(ssh_find(&c, "other").unsupported, None);

        let any = ssh_config_parse("Host a\nMatch all\n  User z\n", None);
        assert_eq!(ssh_find(&any, "a").unsupported.as_deref(), Some("Match"));
        let inc = ssh_config_parse("Include ~/.ssh/conf.d/*\nHost a\n", None);
        assert_eq!(ssh_find(&inc, "a").unsupported.as_deref(), Some("Include"));
    }

    #[test]
    fn ssh_config_parse_hostname_token_and_bad_port() {
        let c = ssh_config_parse("Host box\n  HostName %h.example.com\n  Port nope\n", None);
        assert_eq!(c[0].host, "box.example.com");
        assert_eq!(c[0].port, None);
    }

    #[test]
    fn ssh_glob_match_cases() {
        assert!(ssh_glob_match("*", "anything"));
        assert!(ssh_glob_match("*.corp", "App.Corp"));
        assert!(!ssh_glob_match("*.corp", "corp"));
        assert!(ssh_glob_match("db-?", "db-1"));
        assert!(!ssh_glob_match("db-?", "db-10"));
        assert!(ssh_glob_match("a*b*c", "axxbyyc"));
    }

    #[test]
    fn ssh_config_missing_file_is_empty() {
        let dir = tempfile::tempdir().expect("tempdir");
        assert_eq!(ssh_config_candidates_from_home(dir.path()), Ok(Vec::new()));
    }
}
