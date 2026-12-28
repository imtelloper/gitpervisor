//! 리소스 모니터 PC 관리(startup) 문구 — 문구 하나 = 함수 하나(DOCS/i18n-design.md §4.4, DOCS/pc-care-design.md).
//! 시작프로그램(§4.4)과 예약 작업(§4.5) 둘 다 여기 둔다 — 한 탭이다.

use std::fmt::Display;

use super::{lang, Lang};

pub fn startup_bad_id(id: &str) -> String {
    match lang() {
        Lang::Ko => format!("알 수 없는 시작프로그램 항목입니다: {id}"),
        Lang::En => format!("Unknown startup item: {id}"),
    }
}

#[cfg(windows)]
pub fn startup_item_missing(name: &str) -> String {
    match lang() {
        Lang::Ko => format!("시작프로그램 항목이 더 이상 없습니다: {name} (목록을 새로 고치세요)"),
        Lang::En => format!("The startup item no longer exists: {name} (refresh the list)"),
    }
}

#[cfg(windows)]
pub fn startup_list_failed(err: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("시작프로그램 목록을 읽지 못했습니다: {err}"),
        Lang::En => format!("Failed to read startup items: {err}"),
    }
}

pub fn startup_read_failed(location: &str, err: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("{location}을(를) 읽지 못했습니다: {err}"),
        Lang::En => format!("Could not read {location}: {err}"),
    }
}

pub fn startup_write_failed(target: &str, err: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("{target}에 쓰지 못했습니다: {err}"),
        Lang::En => format!("Failed to write {target}: {err}"),
    }
}

#[cfg(any(windows, target_os = "macos"))]
pub fn startup_needs_admin() -> &'static str {
    match lang() {
        Lang::Ko => "관리자 권한이 필요합니다",
        Lang::En => "Administrator permission is required",
    }
}

#[cfg(windows)]
pub fn tasks_list_failed(err: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("작업 스케줄러에서 목록을 읽지 못했습니다: {err}"),
        Lang::En => format!("Failed to read the Task Scheduler list: {err}"),
    }
}

#[cfg(windows)]
pub fn tasks_skipped(count: u32) -> String {
    match lang() {
        Lang::Ko => format!("권한이 없거나 열 수 없는 폴더·작업 {count}개는 건너뛰었습니다"),
        Lang::En => format!("Skipped {count} folders or tasks that could not be opened"),
    }
}

#[cfg(windows)]
pub fn tasks_bad_path(path: &str) -> String {
    match lang() {
        Lang::Ko => format!("예약 작업을 찾을 수 없습니다: {path}"),
        Lang::En => format!("Scheduled task not found: {path}"),
    }
}

#[cfg(any(windows, target_os = "linux"))]
pub fn tasks_set_failed(path: &str, err: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("예약 작업 상태를 바꾸지 못했습니다: {path} ({err})"),
        Lang::En => format!("Failed to change the scheduled task: {path} ({err})"),
    }
}

#[cfg(unix)]
pub fn tasks_not_toggleable() -> &'static str {
    match lang() {
        Lang::Ko => "이 항목은 여기서 켜고 끌 수 없습니다",
        Lang::En => "This item cannot be turned on or off here",
    }
}

#[cfg(unix)]
pub fn tasks_timed_out(program: &str, secs: u64) -> String {
    match lang() {
        Lang::Ko => format!("{program}이(가) {secs}초 안에 끝나지 않았습니다"),
        Lang::En => format!("{program} did not finish within {secs}s"),
    }
}

#[cfg(any(windows, target_os = "linux"))]
pub fn tasks_run_failed(path: &str, err: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("예약 작업을 실행하지 못했습니다: {path} ({err})"),
        Lang::En => format!("Failed to run the scheduled task: {path} ({err})"),
    }
}

#[cfg(unix)]
pub fn tasks_not_runnable() -> &'static str {
    match lang() {
        Lang::Ko => "이 항목은 여기서 바로 실행할 수 없습니다",
        Lang::En => "This item cannot be run from here",
    }
}

#[cfg(windows)]
pub use task_scheduler_text::*;

/// Windows 작업 스케줄러의 실행 결과 · 실행 조건 문구.
#[cfg(windows)]
mod task_scheduler_text {
    use super::{lang, Lang};

    pub fn task_result_ok() -> &'static str {
        match lang() {
            Lang::Ko => "성공",
            Lang::En => "Success",
        }
    }

    pub fn task_result_never_ran() -> &'static str {
        match lang() {
            Lang::Ko => "실행된 적 없음",
            Lang::En => "Never ran",
        }
    }

    pub fn task_result_exit_code(code: i32) -> String {
        match lang() {
            Lang::Ko => format!("종료 코드 {code}"),
            Lang::En => format!("Exit code {code}"),
        }
    }

    /// 켜진 비트의 이름을 이어 붙인다 — 비트 0 이 `names[0]`.
    fn joined(mask: i32, names: &[&str]) -> Vec<String> {
        names.iter().enumerate().filter(|(i, _)| mask & (1 << i) != 0).map(|(_, n)| n.to_string()).collect()
    }

    fn sep() -> &'static str {
        match lang() {
            Lang::Ko => "·",
            Lang::En => ", ",
        }
    }

    fn weekdays(mask: i16) -> String {
        let names = match lang() {
            Lang::Ko => ["일", "월", "화", "수", "목", "금", "토"],
            Lang::En => ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"],
        };
        joined(mask.into(), &names).join(sep())
    }

    fn months(mask: i16) -> String {
        if mask & 0xFFF == 0xFFF {
            return match lang() {
                Lang::Ko => "매달".into(),
                Lang::En => "Every month".into(),
            };
        }
        match lang() {
            Lang::Ko => joined(mask.into(), &["1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11", "12"]).join("·") + "월",
            Lang::En => {
                joined(mask.into(), &["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"]).join(", ")
            }
        }
    }

    fn last() -> &'static str {
        match lang() {
            Lang::Ko => "마지막",
            Lang::En => "last",
        }
    }

    pub fn trigger_once(at: &str) -> String {
        match lang() {
            Lang::Ko => format!("한 번 {at}"),
            Lang::En => format!("Once at {at}"),
        }
    }

    /// 그때부터 되풀이하는 조건 — 뒤에 반복 간격이 붙는다.
    pub fn trigger_from(at: &str) -> String {
        match lang() {
            Lang::Ko => format!("{at}부터"),
            Lang::En => format!("From {at}"),
        }
    }

    pub fn trigger_daily(every: i16, at: &str) -> String {
        match (lang(), every) {
            (Lang::Ko, ..=1) => format!("매일 {at}"),
            (Lang::Ko, n) => format!("{n}일마다 {at}"),
            (Lang::En, ..=1) => format!("Daily at {at}"),
            (Lang::En, n) => format!("Every {n} days at {at}"),
        }
    }

    pub fn trigger_weekly(every: i16, days: i16, at: &str) -> String {
        let days = weekdays(days);
        match (lang(), every) {
            (Lang::Ko, ..=1) => format!("매주 {days} {at}"),
            (Lang::Ko, n) => format!("{n}주마다 {days} {at}"),
            (Lang::En, ..=1) => format!("Weekly on {days} at {at}"),
            (Lang::En, n) => format!("Every {n} weeks on {days} at {at}"),
        }
    }

    /// `days` 는 비트 0 = 1일 … 비트 30 = 31일. 마지막 날은 따로 온다.
    pub fn trigger_monthly(month_mask: i16, days: i32, last_day: bool, at: &str) -> String {
        let mut list: Vec<String> = (0..31).filter(|i| days & (1 << i) != 0).map(|i| (i + 1).to_string()).collect();
        if last_day {
            list.push(last().into());
        }
        let (months, days) = (months(month_mask), list.join(sep()));
        match lang() {
            Lang::Ko if last_day => format!("{months} {days} 날 {at}"),
            Lang::Ko => format!("{months} {days}일 {at}"),
            Lang::En => format!("{months} on day {days} at {at}"),
        }
    }

    pub fn trigger_monthly_weekday(month_mask: i16, weeks: i16, last_week: bool, days: i16, at: &str) -> String {
        let names = match lang() {
            Lang::Ko => ["첫째", "둘째", "셋째", "넷째"],
            Lang::En => ["first", "second", "third", "fourth"],
        };
        let mut list = joined(weeks.into(), &names);
        if last_week {
            list.push(last().into());
        }
        let (months, weeks, days) = (months(month_mask), list.join(sep()), weekdays(days));
        match lang() {
            Lang::Ko => format!("{months} {weeks} {days}요일 {at}"),
            Lang::En => format!("{months} on the {weeks} {days} at {at}"),
        }
    }

    pub fn trigger_event() -> &'static str {
        match lang() {
            Lang::Ko => "지정한 이벤트가 기록될 때",
            Lang::En => "On an event",
        }
    }

    pub fn trigger_idle() -> &'static str {
        match lang() {
            Lang::Ko => "컴퓨터가 유휴 상태일 때",
            Lang::En => "When the computer is idle",
        }
    }

    pub fn trigger_registration() -> &'static str {
        match lang() {
            Lang::Ko => "작업을 만들거나 고칠 때",
            Lang::En => "When the task is created or changed",
        }
    }

    pub fn trigger_boot() -> &'static str {
        match lang() {
            Lang::Ko => "컴퓨터를 켤 때",
            Lang::En => "At startup",
        }
    }

    pub fn trigger_logon(user: Option<&str>) -> String {
        match (lang(), user) {
            (Lang::Ko, None) => "로그온할 때".into(),
            (Lang::Ko, Some(u)) => format!("{u} 로그온할 때"),
            (Lang::En, None) => "At sign-in".into(),
            (Lang::En, Some(u)) => format!("At sign-in of {u}"),
        }
    }

    /// TASK_SESSION_STATE_CHANGE_TYPE 의 값.
    pub fn trigger_session(change: i32) -> &'static str {
        match (lang(), change) {
            (Lang::Ko, 1) => "이 컴퓨터에서 세션에 연결할 때",
            (Lang::Ko, 2) => "이 컴퓨터에서 세션 연결이 끊길 때",
            (Lang::Ko, 3) => "원격으로 세션에 연결할 때",
            (Lang::Ko, 4) => "원격 세션 연결이 끊길 때",
            (Lang::Ko, 7) => "화면을 잠글 때",
            (Lang::Ko, 8) => "잠금을 풀 때",
            (Lang::Ko, _) => "세션 상태가 바뀔 때",
            (Lang::En, 1) => "On local connection to the session",
            (Lang::En, 2) => "On local disconnect from the session",
            (Lang::En, 3) => "On remote connection to the session",
            (Lang::En, 4) => "On remote disconnect from the session",
            (Lang::En, 7) => "When the session is locked",
            (Lang::En, 8) => "When the session is unlocked",
            (Lang::En, _) => "When the session state changes",
        }
    }

    pub fn trigger_other() -> &'static str {
        match lang() {
            Lang::Ko => "기타 조건",
            Lang::En => "Other trigger",
        }
    }

    pub fn trigger_repeat(every: &str) -> String {
        match lang() {
            Lang::Ko => format!(", {every}마다 반복"),
            Lang::En => format!(", repeating every {every}"),
        }
    }

    pub fn trigger_until(date: &str) -> String {
        match lang() {
            Lang::Ko => format!(", {date}까지"),
            Lang::En => format!(", until {date}"),
        }
    }

    pub fn trigger_off() -> &'static str {
        match lang() {
            Lang::Ko => " (꺼짐)",
            Lang::En => " (off)",
        }
    }

    pub fn duration(secs: u64) -> String {
        let units = match lang() {
            Lang::Ko => ["일", "시간", "분", "초"],
            Lang::En => [" d", " h", " min", " s"],
        };
        [secs / 86_400, secs / 3600 % 24, secs / 60 % 60, secs % 60]
            .iter()
            .zip(units)
            .filter(|(n, _)| **n > 0)
            .map(|(n, u)| format!("{n}{u}"))
            .collect::<Vec<_>>()
            .join(" ")
    }
}
