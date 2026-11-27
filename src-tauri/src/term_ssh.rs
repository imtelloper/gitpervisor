//! 터미널마다 셸에서 직접 친 ssh 의 접속 대상 — 칸 헤더에 "지금 어느 서버에 붙어 있나"를 보여 준다.
//! 프로세스 표는 sysinfo 로 세 OS 공통이다. 명령줄은 후보 ssh 만 읽는다 — Windows 는 명령줄을 읽을 때
//! 프로세스마다 핸들을 열어서, 전체를 읽으면 폴링 한 번이 수백 번의 OpenProcess 가 된다.

use std::collections::BTreeMap;

use tauri::State;

use crate::error::IpcError;
use crate::state::AppState;

/// 값을 받는 OpenSSH 옵션 글자(`ssh(1)` SYNOPSIS).
const SSH_VALUE_OPTS: &str = "BbcDEeFIiJLlmOoPpQRSWw";

/// termId → 그 터미널 셸 바로 아래에서 지금 도는 ssh 의 접속 대상(사용자가 친 그대로: `user@host`·`host`·`ssh://…`).
/// ssh 가 없으면 키가 없다. 대상을 못 읽었으면 빈 문자열(= ssh 인 것만 안다).
#[tauri::command(async)]
pub fn term_ssh_sessions(state: State<'_, AppState>) -> Result<BTreeMap<String, String>, IpcError> {
    use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

    let terms = crate::commands::term_shell_pids(state.inner());
    if terms.iter().all(|(_, shell)| *shell == 0) {
        return Ok(BTreeMap::new());
    }
    let mut sys = System::new();
    sys.refresh_processes_specifics(ProcessesToUpdate::All, false, ProcessRefreshKind::nothing());
    let procs: Vec<(u32, u32, String)> = sys
        .processes()
        .iter()
        .map(|(pid, p)| (pid.as_u32(), p.parent().map_or(0, |pp| pp.as_u32()), p.name().to_string_lossy().into_owned()))
        .collect();
    let picked = pick_ssh_children(&terms, &procs);
    if picked.is_empty() {
        return Ok(BTreeMap::new());
    }
    let pids: Vec<Pid> = picked.values().map(|&pid| Pid::from_u32(pid)).collect();
    sys.refresh_processes_specifics(ProcessesToUpdate::Some(&pids), true, ProcessRefreshKind::nothing().with_cmd(UpdateKind::Always));
    Ok(picked
        .into_iter()
        // 두 번 훑는 사이에 끝난 ssh 는 표에서 빠진다 — 그 칸은 이제 ssh 가 아니다.
        .filter_map(|(term, pid)| {
            let p = sys.process(Pid::from_u32(pid))?;
            let args: Vec<String> = p.cmd().iter().map(|a| a.to_string_lossy().into_owned()).collect();
            // 명령줄을 못 읽으면(권한) cmd 가 비어 None — ssh 인 것만 알리려고 빈 문자열로 둔다.
            Some((term, ssh_destination(&args).unwrap_or_default()))
        })
        .collect())
}

fn is_ssh_name(name: &str) -> bool {
    name.eq_ignore_ascii_case("ssh") || name.eq_ignore_ascii_case("ssh.exe")
}

/// `procs` = (pid, ppid, 이름). termId → 그 셸의 ssh 직계 자식 pid(여럿이면 나중에 뜬 큰 pid).
/// ponytail: 직계 자식만 — sshpass·autossh 같은 래퍼 너머는 못 본다. 필요해지면 hops 를 늘려라.
fn pick_ssh_children(terms: &[(String, u32)], procs: &[(u32, u32, String)]) -> BTreeMap<String, u32> {
    terms
        .iter()
        // 셸 pid 0(모름)이 ppid 0 인 시스템 프로세스와 맞물리면 안 된다.
        .filter(|(_, shell)| *shell != 0)
        .filter_map(|(term, shell)| {
            let pid = procs.iter().filter(|(_, ppid, name)| ppid == shell && is_ssh_name(name)).map(|(pid, ..)| *pid).max()?;
            Some((term.clone(), pid))
        })
        .collect()
}

/// argv(0번은 프로그램)에서 접속 대상 = 첫 비옵션 인자. getopt 규칙 그대로 — 묶음 안에서 값을 받는 글자가
/// 나오면 그 뒤 글자가 값이고, 그 글자가 묶음 끝이면 다음 인자가 값이다.
fn ssh_destination(args: &[String]) -> Option<String> {
    let mut it = args.iter().skip(1);
    while let Some(arg) = it.next() {
        if arg == "--" {
            return it.next().cloned();
        }
        let Some(flags) = arg.strip_prefix('-').filter(|f| !f.is_empty()) else { return Some(arg.clone()) };
        if flags.find(|c| SSH_VALUE_OPTS.contains(c)).is_some_and(|i| i + 1 == flags.len()) {
            it.next();
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dest(line: &str) -> Option<String> {
        ssh_destination(&line.split_whitespace().map(str::to_string).collect::<Vec<_>>())
    }

    #[test]
    fn term_ssh_destination_skips_options() {
        assert_eq!(dest("ssh host").as_deref(), Some("host"));
        assert_eq!(dest("ssh -p 2222 user@host").as_deref(), Some("user@host"));
        assert_eq!(dest("ssh -p2222 user@host").as_deref(), Some("user@host"));
        assert_eq!(dest("ssh -i key.pem -o A=b -J jump user@host uptime").as_deref(), Some("user@host"));
        assert_eq!(dest("ssh -oStrictHostKeyChecking=no host").as_deref(), Some("host"));
        assert_eq!(dest("ssh -vvv -tp 22 host").as_deref(), Some("host"));
        assert_eq!(dest("ssh -At host").as_deref(), Some("host"));
        assert_eq!(dest("ssh -- host").as_deref(), Some("host"));
        assert_eq!(dest("ssh ssh://user@host:2222").as_deref(), Some("ssh://user@host:2222"));
        assert_eq!(dest("ssh"), None);
        assert_eq!(dest("ssh -V"), None);
        assert_eq!(dest("ssh -p"), None);
    }

    #[test]
    fn term_ssh_name_matches_both_os_spellings() {
        assert!(is_ssh_name("ssh"));
        assert!(is_ssh_name("SSH.EXE"));
        assert!(!is_ssh_name("sshd"));
        assert!(!is_ssh_name("ssh-agent"));
    }

    #[test]
    fn term_ssh_picks_direct_children_only() {
        let terms = vec![("t1".to_string(), 100), ("t2".to_string(), 200), ("t3".to_string(), 300), ("t0".to_string(), 0)];
        let procs: Vec<(u32, u32, String)> = [
            (101, 100, "ssh"),
            // t2: git push 가 띄운 ssh(손자)는 세지 않는다.
            (201, 200, "git"),
            (202, 201, "ssh"),
            // t3: 둘이면 나중에 뜬 쪽.
            (301, 300, "ssh.exe"),
            (305, 300, "ssh.exe"),
            // 셸 pid 를 모르는 t0 가 ppid 0 짜리를 가져가면 안 된다.
            (4, 0, "ssh"),
        ]
        .into_iter()
        .map(|(pid, ppid, name)| (pid, ppid, name.to_string()))
        .collect();
        let got = pick_ssh_children(&terms, &procs);
        assert_eq!(got, BTreeMap::from([("t1".to_string(), 101), ("t3".to_string(), 305)]));
    }
}
