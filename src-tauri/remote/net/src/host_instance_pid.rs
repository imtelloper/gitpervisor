//! 이전 인스턴스와 그 도우미를 거둔다(설계서 §11.4 마지막 행).
//!
//! 평소에는 "GUI 가 죽으면 net 이 stdin EOF 로 끝나고, net 이 죽으면 도우미가 링크 끊김으로 끝난다"로 충분하다. 이 파일은
//! 그 사슬이 끊겼을 때(강제 종료 · 전원 차단 뒤 남은 프로세스)를 맡는다: 시작할 때 상태 폴더의 pid 파일에 적힌 프로세스를
//! **pid 와 실행 파일 경로가 둘 다 맞고, 그 프로세스가 pid 파일보다 먼저 떴을 때만** 끝내고 자기 것을 적는다. 도우미는 부모가
//! 죽은 뒤에는 "이 부모의 자식"으로 찾을 수 없어서, 살아 있는 동안 그 pid 를 같이 적어 둔다.
//!
//! net 에는 OS API 크레이트를 넣지 않는다(§12.3 ②) — 프로세스 조회와 종료는 OS 가 주는 고정 경로의 도구로 한다.
//! 이 길은 남은 프로세스가 실제로 있을 때만 탄다.

use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};

use crate::host_peers::write_file_atomically;

/// "pid 파일보다 나중에 떴다"를 가를 때 봐주는 오차. 적힌 프로세스는 늘 파일을 쓰기 전에 떴지만(net 자신 · 방금 띄운 도우미),
/// 두 시각의 눈금이 다르다 — macOS 의 `ps etime` 은 1초 단위이고 FAT 계열의 수정 시각은 최대 2초 깎인다. 모자라면 진짜
/// 남은 프로세스를 거두지 못하고, 넘치면 그만큼의 창 안에서 pid 를 재사용한 프로세스를 끝낸다.
const HOST_PID_FILE_START_SLACK_MS: u64 = 2_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct HostInstanceProcess {
    pid: u32,
    exe: PathBuf,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct HostInstancePidFile {
    processes: Vec<HostInstanceProcess>,
}

pub struct HostInstancePid {
    path: PathBuf,
    own: HostInstanceProcess,
    agent: Option<HostInstanceProcess>,
}

impl HostInstancePid {
    /// pid 파일에 적힌 이전 인스턴스들을 끝내고 자기 것을 적는다.
    pub fn take_over(path: PathBuf) -> io::Result<Self> {
        let own = HostInstanceProcess { pid: std::process::id(), exe: std::env::current_exe()? };
        match std::fs::read(&path) {
            Ok(bytes) => {
                // 읽히지 않는 파일(쓰다 죽은 것)은 거둘 대상을 알려 주지 못한다 — 덮어쓰고 넘어간다
                let previous: HostInstancePidFile = serde_json::from_slice(&bytes).unwrap_or_default();
                let written_at = std::fs::metadata(&path)?.modified()?;
                for process in previous.processes.iter().filter(|process| process.pid != own.pid) {
                    end_process_if_it_is_still_the_recorded_one(process, written_at);
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        let instance = Self { path, own, agent: None };
        instance.write()?;
        Ok(instance)
    }

    /// 세션이 도우미를 띄우면 적고, 세션이 끝나면 None 으로 지운다.
    pub fn set_agent(&mut self, agent: Option<(u32, &Path)>) -> io::Result<()> {
        self.agent = agent.map(|(pid, exe)| HostInstanceProcess { pid, exe: exe.to_path_buf() });
        self.write()
    }

    /// 정상 종료 — 다음 실행이 거둘 것이 없다.
    pub fn release(self) -> io::Result<()> {
        std::fs::remove_file(&self.path)
    }

    fn write(&self) -> io::Result<()> {
        let file = HostInstancePidFile { processes: std::iter::once(self.own.clone()).chain(self.agent.clone()).collect() };
        write_file_atomically(&self.path, &serde_json::to_vec(&file).map_err(io::Error::other)?)
    }
}

fn end_process_if_it_is_still_the_recorded_one(process: &HostInstanceProcess, pid_file_written_at: SystemTime) {
    // pid 는 재사용된다 — 경로가 다르면 남의 프로세스다
    let Some((running_exe, started_at)) = running_process(process.pid) else { return };
    if !same_executable_path(&running_exe, &process.exe) {
        return;
    }
    // 경로까지 같아도 남일 수 있다: 같은 실행 파일의 다른 인스턴스(뷰어 net · 다른 앱 인스턴스의 호스트 net)가 그 pid 를
    // 물려받은 경우. 적힌 프로세스는 파일이 쓰이기 전에 떴으므로, 그 뒤에 뜬 것은 적힌 그 프로세스가 아니다
    if started_at > pid_file_written_at + Duration::from_millis(HOST_PID_FILE_START_SLACK_MS) {
        return;
    }
    eprintln!("remote-net: ending leftover process {} ({})", process.pid, process.exe.display());
    match end_process_command(process.pid).output() {
        Ok(output) if output.status.success() => {}
        Ok(output) => eprintln!("remote-net: ending leftover process {} failed: {}", process.pid, String::from_utf8_lossy(&output.stderr).trim()),
        Err(e) => eprintln!("remote-net: could not run the tool that ends leftover process {}: {e}", process.pid),
    }
}

fn same_executable_path(running: &Path, recorded: &Path) -> bool {
    if cfg!(windows) {
        running.to_string_lossy().eq_ignore_ascii_case(&recorded.to_string_lossy())
    } else {
        running == recorded
    }
}

#[cfg(windows)]
fn windows_system_tool(relative: &str) -> PathBuf {
    let system_root = std::env::var_os("SystemRoot").map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from);
    system_root.join("System32").join(relative)
}

/// 살아 있는 프로세스의 실행 파일 경로와 뜬 시각. 없는 pid · 조회 실패는 None(= 거두지 않는다).
#[cfg(windows)]
fn running_process(pid: u32) -> Option<(PathBuf, SystemTime)> {
    use std::os::windows::process::CommandExt as _;
    // 경로까지 주는 기본 도구가 이것뿐이다(tasklist 는 이미지 이름만, wmic 은 Windows 11 24H2 에서 빠졌다)
    let script = format!("$p = Get-Process -Id {pid} -ErrorAction SilentlyContinue; if ($p) {{ $p.Path; $p.StartTime.ToFileTimeUtc() }}");
    let output = Command::new(windows_system_tool(r"WindowsPowerShell\v1.0\powershell.exe"))
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&output.stdout);
    let mut lines = text.lines().map(str::trim).filter(|line| !line.is_empty());
    let path = PathBuf::from(lines.next()?);
    // FILETIME: 1601-01-01 부터의 100ns
    const FILETIME_TICKS_AT_UNIX_EPOCH: u64 = 116_444_736_000_000_000;
    let since_unix_epoch = lines.next()?.parse::<u64>().ok()?.checked_sub(FILETIME_TICKS_AT_UNIX_EPOCH)?;
    Some((path, SystemTime::UNIX_EPOCH + Duration::from_micros(since_unix_epoch / 10)))
}

/// `/proc/<pid>/stat` 의 starttime(부팅 뒤 clock tick). comm 에 공백·괄호가 들어가므로 마지막 `)` 뒤부터 센다 —
/// 그 뒤의 [0] 이 state 이고 starttime 은 [19] 다.
#[cfg(any(test, target_os = "linux"))]
fn linux_stat_start_ticks(stat: &str) -> Option<u64> {
    stat.rsplit_once(')')?.1.split_whitespace().nth(19)?.parse().ok()
}

#[cfg(target_os = "linux")]
fn running_process(pid: u32) -> Option<(PathBuf, SystemTime)> {
    // sysconf(_SC_CLK_TCK). Linux 의 사용자 공간 ABI 에서 100 으로 고정이다(alpha 만 다르다) — libc 를 들이지 않는다(§12.3 ②)
    const LINUX_CLOCK_TICKS_PER_SECOND: f64 = 100.0;
    let exe = std::fs::read_link(format!("/proc/{pid}/exe")).ok()?;
    let start_ticks = linux_stat_start_ticks(&std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?)?;
    let uptime_secs: f64 = std::fs::read_to_string("/proc/uptime").ok()?.split_whitespace().next()?.parse().ok()?;
    let age = Duration::try_from_secs_f64(uptime_secs - start_ticks as f64 / LINUX_CLOCK_TICKS_PER_SECOND).ok()?;
    Some((exe, SystemTime::now().checked_sub(age)?))
}

/// `ps -o etime=` 의 `[[dd-]hh:]mm:ss`.
#[cfg(any(test, all(unix, not(target_os = "linux"))))]
fn ps_elapsed_time(etime: &str) -> Option<Duration> {
    let (days, clock) = match etime.split_once('-') {
        Some((days, clock)) => (days.parse::<u64>().ok()?, clock),
        None => (0, etime),
    };
    let mut clock_secs = 0u64;
    for part in clock.split(':') {
        clock_secs = clock_secs * 60 + part.parse::<u64>().ok()?;
    }
    Some(Duration::from_secs(days * 86_400 + clock_secs))
}

#[cfg(all(unix, not(target_os = "linux")))]
fn running_process(pid: u32) -> Option<(PathBuf, SystemTime)> {
    // 경로에 공백이 있을 수 있어 etime 을 앞에 둔다
    let output = Command::new("/bin/ps").args(["-p", &pid.to_string(), "-o", "etime=,comm="]).output().ok()?;
    let text = String::from_utf8_lossy(&output.stdout);
    let (etime, path) = text.trim().split_once(char::is_whitespace)?;
    Some((PathBuf::from(path.trim_start()), SystemTime::now().checked_sub(ps_elapsed_time(etime)?)?))
}

/// Windows 는 트리째(`/T`) 끝낸다 — 남은 net 의 도우미와 캡쳐 자식까지. Unix 는 TERM: 도우미가 그 신호에서 세션 종료 정리를 한다(§11.1).
#[cfg(windows)]
fn end_process_command(pid: u32) -> Command {
    use std::os::windows::process::CommandExt as _;
    let mut command = Command::new(windows_system_tool("taskkill.exe"));
    command.args(["/PID", &pid.to_string(), "/T", "/F"]).creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    command
}

#[cfg(unix)]
fn end_process_command(pid: u32) -> Command {
    let mut command = Command::new("/bin/kill");
    command.args(["-TERM", &pid.to_string()]);
    command
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host_peers::{scratch_state_dir, HOST_PID_FILE_NAME};
    use std::process::{Child, Stdio};
    use std::time::{Duration, Instant};

    /// 이 테스트가 직접 띄우고 직접 거두는, 아무 일도 하지 않는 프로세스.
    fn spawn_idle_process() -> Child {
        let mut command = if cfg!(windows) {
            let mut command = Command::new(std::env::var_os("SystemRoot").map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from).join("System32").join("ping.exe"));
            command.args(["-n", "60", "127.0.0.1"]);
            command
        } else {
            let mut command = Command::new("/bin/sleep");
            command.arg("60");
            command
        };
        command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap()
    }

    fn exited_within(child: &mut Child, limit: Duration) -> bool {
        let started = Instant::now();
        while started.elapsed() < limit {
            if child.try_wait().unwrap().is_some() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        false
    }

    fn write_pid_file(path: &Path, processes: Vec<HostInstanceProcess>) {
        std::fs::write(path, serde_json::to_vec(&HostInstancePidFile { processes }).unwrap()).unwrap();
    }

    #[test]
    fn a_same_exe_process_started_after_the_pid_file_survives() {
        let dir = scratch_state_dir("pid-reuse");
        let path = dir.join(HOST_PID_FILE_NAME);
        // pid 를 재사용한 같은 바이너리의 다른 인스턴스: 적힌 pid · 적힌 경로로 돌고 있지만, 파일이 마지막으로 쓰인 뒤에 떴다
        let mut reused = spawn_idle_process();
        let (exe, started_at) = running_process(reused.id()).expect("방금 띄운 프로세스가 조회돼야 한다");
        assert!(started_at.elapsed().is_ok_and(|age| age < Duration::from_secs(30)), "방금 띄운 프로세스의 시작 시각이 {started_at:?} 로 읽혔다");
        write_pid_file(&path, vec![HostInstanceProcess { pid: reused.id(), exe }]);
        std::fs::File::options().write(true).open(&path).unwrap().set_modified(std::time::SystemTime::now() - Duration::from_secs(60)).unwrap();
        HostInstancePid::take_over(path.clone()).unwrap().release().unwrap();
        let survived = !exited_within(&mut reused, Duration::from_secs(2));
        if reused.try_wait().unwrap().is_none() {
            reused.kill().unwrap();
        }
        reused.wait().unwrap();
        assert!(survived, "pid 파일보다 나중에 뜬 프로세스를 끝냈다");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn process_start_times_are_read_from_what_each_os_reports() {
        // Linux: comm 에 공백과 괄호가 있어도 마지막 ')' 뒤의 스무 번째 필드
        let stat = "4242 (notify-rs inoti) x)) S 1 4242 4242 0 -1 4194304 120 0 0 0 3 1 0 0 20 0 2 0 8675309 1000000 300 18446744073709551615 1 1 0 0 0 0 0 0 0 0 0 0 17 3 0 0";
        assert_eq!(linux_stat_start_ticks(stat), Some(8_675_309));
        assert_eq!(linux_stat_start_ticks("no closing paren"), None);
        // macOS · BSD: ps 의 경과 시간
        assert_eq!(ps_elapsed_time("00:07"), Some(Duration::from_secs(7)));
        assert_eq!(ps_elapsed_time("01:02:03"), Some(Duration::from_secs(3_723)));
        assert_eq!(ps_elapsed_time("2-01:02:03"), Some(Duration::from_secs(2 * 86_400 + 3_723)));
        assert_eq!(ps_elapsed_time("ELAPSED"), None);
    }

    #[test]
    fn leftover_processes_are_ended_only_when_pid_and_exe_both_match() {
        let dir = scratch_state_dir("pid");
        let path = dir.join(HOST_PID_FILE_NAME);
        let mut leftover = spawn_idle_process();
        let mut bystander = spawn_idle_process();
        let (leftover_exe, _) = running_process(leftover.id()).expect("방금 띄운 프로세스의 경로가 조회돼야 한다");
        assert!(running_process(u32::MAX - 7).is_none());

        // 같은 pid 라도 적힌 경로가 다르면(pid 재사용) 건드리지 않는다
        write_pid_file(&path, vec![HostInstanceProcess { pid: leftover.id(), exe: leftover_exe.clone() }, HostInstanceProcess { pid: bystander.id(), exe: dir.join("some-other-program.exe") }]);
        let instance = HostInstancePid::take_over(path.clone()).unwrap();
        let leftover_ended = exited_within(&mut leftover, Duration::from_secs(10));
        let bystander_survived = bystander.try_wait().unwrap().is_none();
        // 단언에서 죽기 전에 내가 띄운 것을 먼저 거둔다
        for child in [&mut leftover, &mut bystander] {
            if child.try_wait().unwrap().is_none() {
                child.kill().unwrap();
            }
            child.wait().unwrap();
        }
        assert!(leftover_ended, "pid 와 경로가 맞는 남은 프로세스는 끝나야 한다");
        assert!(bystander_survived, "경로가 다른 프로세스를 끝냈다");

        // 자기 것을 적었고, 도우미를 적었다 지울 수 있고, 정상 종료하면 파일이 사라진다
        let mut instance = instance;
        let read = |path: &Path| serde_json::from_slice::<HostInstancePidFile>(&std::fs::read(path).unwrap()).unwrap().processes;
        assert_eq!(read(&path), vec![HostInstanceProcess { pid: std::process::id(), exe: std::env::current_exe().unwrap() }]);
        instance.set_agent(Some((4242, Path::new("agent.exe")))).unwrap();
        assert_eq!(read(&path)[1], HostInstanceProcess { pid: 4242, exe: "agent.exe".into() });
        instance.set_agent(None).unwrap();
        assert_eq!(read(&path).len(), 1);
        // 자기 pid 가 적힌 파일(같은 프로세스가 다시 take_over)로는 자기를 끝내지 않는다
        let again = HostInstancePid::take_over(path.clone()).unwrap();
        again.release().unwrap();
        assert!(!path.exists());
        // 깨진 파일은 덮어쓴다
        std::fs::write(&path, b"{not json").unwrap();
        HostInstancePid::take_over(path.clone()).unwrap().release().unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
