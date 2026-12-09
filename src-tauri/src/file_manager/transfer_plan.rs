//! 전송 계획 — 폴더 걷기 · 이름 검사 · 충돌 이름 · 원격 경로 표기(DOCS/file-manager-design.md §5). 전부 순수 함수라
//! 디스크·네트워크 없이 테스트한다. 실제 나열(로컬 `read_dir` · SFTP `read_dir`)은 transfer_run.rs 가 해서 여기 넣는다.
//!
//! **원격 경로 표기**: 화면·IPC 에 오가는 원격 경로는 원격 OS 의 모양(`FmPathStyle`)이다. SFTP 선 위로는 언제나 `/`
//! 구분자다. OpenSSH for Windows 의 sftp-server 는 홈을 `/C:/Users/me` 처럼 드라이브 문자 앞에 `/` 를 붙여 준다 —
//! 그래서 windows 모양이면 화면에는 `C:\Users\me` 로 보이고 선 위로는 `/C:/Users/me` 로 바꿔 보낸다
//! (`fm_native_to_wire`·`fm_wire_to_native`). 유닉스 모양은 그대로다.

use std::collections::{HashMap, HashSet, VecDeque};

use gpv_remote_core::file_paths::local_child_name_is_safe;

use super::FmPathStyle;

/// 걷기 상한(설계 §5-1 `[가정]`) — 넘으면 전송을 시작하지 않고 알린다. 파일 목록이 메모리에 통째로 있어야 해서다.
pub const FM_WALK_MAX_ENTRIES: usize = 200_000;
/// 받는 중인 파일의 이름 꼬리(설계 F8) — 다 받은 뒤 제 이름으로 rename 한다.
pub const FM_PART_SUFFIX: &str = ".gpv-part";

/// 원본 쪽 항목 하나의 종류(걷기가 본 것).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FmWalkKind {
    Dir,
    File { bytes: u64, mtime_secs: Option<i64>, mode: Option<u32> },
    /// 따라가지 않는 것(심볼릭 링크 폴더 · 장치 · 깨진 링크) — 계획에 넣지 않는다.
    Skip,
}

/// 나를 파일 하나. `rel` 은 받는 폴더(`dest_dir`) 아래의 경로 조각들 — 하나하나가 이름 검사를 통과했다(`blocked` 가 아니면).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct FmPlanFile {
    /// 원본 쪽 경로(원본 OS 표기) — 화면에 보이는 경로이기도 하다.
    pub src: String,
    pub rel: Vec<String>,
    pub bytes: u64,
    pub mtime_secs: Option<i64>,
    pub mode: Option<u32>,
    /// 받는 쪽에 만들 수 없다 — 나르지 않고 이 사유로 실패 처리한다.
    pub blocked: Option<String>,
}

#[derive(Debug, PartialEq)]
pub(crate) struct FmWalkTooLarge;

/// 너비 우선 걷기의 상태. 호출부는 `fm_plan_next_dir` 로 다음 폴더를 꺼내 나열하고 그 항목들을 `fm_plan_push` 한다.
pub(crate) struct FmPlan {
    /// 받는 쪽에 만들 폴더(얕은 것부터) — 빈 폴더도 옮겨지게.
    pub dirs: Vec<Vec<String>>,
    pub files: Vec<FmPlanFile>,
    entries: usize,
    max_entries: usize,
    pending: VecDeque<(String, Vec<String>)>,
    /// 받는 쪽이 Windows 인가 — 이름 검사 규칙.
    dest_windows: bool,
    blocked_message: String,
}

impl FmPlan {
    pub fn new(dest_windows: bool, blocked_message: &str) -> Self {
        Self::with_limit(dest_windows, blocked_message, FM_WALK_MAX_ENTRIES)
    }

    pub fn with_limit(dest_windows: bool, blocked_message: &str, max_entries: usize) -> Self {
        Self {
            dirs: Vec::new(),
            files: Vec::new(),
            entries: 0,
            max_entries,
            pending: VecDeque::new(),
            dest_windows,
            blocked_message: blocked_message.to_string(),
        }
    }

    /// 항목 하나를 넣는다. `parent_rel` = 받는 쪽에서 그 항목이 놓일 폴더(고른 항목이면 빈 조각).
    /// `name_decoded=false` = 원격이 준 이름이 UTF-8 이 아니다(이 앱은 그런 이름을 그대로 다룰 수 없다).
    /// 이름 검사를 통과 못 한 폴더는 걷지 않고 실패 항목 하나가 된다.
    pub fn fm_plan_push(
        &mut self,
        src: String,
        parent_rel: &[String],
        name: &str,
        name_decoded: bool,
        kind: FmWalkKind,
    ) -> Result<(), FmWalkTooLarge> {
        if kind == FmWalkKind::Skip {
            return Ok(());
        }
        self.entries += 1;
        if self.entries > self.max_entries {
            return Err(FmWalkTooLarge);
        }
        let mut rel = parent_rel.to_vec();
        rel.push(name.to_string());
        if !name_decoded || !local_child_name_is_safe(name, self.dest_windows) {
            self.files.push(FmPlanFile {
                src,
                rel,
                bytes: 0,
                mtime_secs: None,
                mode: None,
                blocked: Some(self.blocked_message.clone()),
            });
            return Ok(());
        }
        match kind {
            FmWalkKind::Dir => {
                self.dirs.push(rel.clone());
                self.pending.push_back((src, rel));
            }
            FmWalkKind::File { bytes, mtime_secs, mode } => self.files.push(FmPlanFile {
                src,
                rel,
                bytes,
                mtime_secs,
                mode,
                blocked: None,
            }),
            FmWalkKind::Skip => {}
        }
        Ok(())
    }

    /// 원본을 읽지 못한 항목 — 나르지 않고 이 사유로 실패 처리한다.
    pub fn fm_plan_fail(&mut self, src: String, parent_rel: &[String], name: &str, message: String) -> Result<(), FmWalkTooLarge> {
        self.entries += 1;
        if self.entries > self.max_entries {
            return Err(FmWalkTooLarge);
        }
        let mut rel = parent_rel.to_vec();
        rel.push(name.to_string());
        self.files.push(FmPlanFile {
            src,
            rel,
            bytes: 0,
            mtime_secs: None,
            mode: None,
            blocked: Some(message),
        });
        Ok(())
    }

    /// 나열하지 못한 폴더(`rel` = 그 폴더 자신의 조각) — 안의 항목을 모르니 폴더 하나를 실패 항목으로 적는다.
    pub fn fm_plan_fail_dir(&mut self, src: String, rel: &[String], message: String) -> Result<(), FmWalkTooLarge> {
        let (name, parent) = rel.split_last().map_or(("", &[][..]), |(n, p)| (n.as_str(), p));
        self.fm_plan_fail(src, parent, name, message)
    }

    /// 다음으로 나열할 폴더 `(원본 경로, 받는 쪽 조각)`.
    pub fn fm_plan_next_dir(&mut self) -> Option<(String, Vec<String>)> {
        self.pending.pop_front()
    }

    pub fn fm_plan_bytes(&self) -> u64 {
        self.files.iter().map(|f| f.bytes).sum()
    }
}

// ── 충돌 이름 ────────────────────────────────────────────────────────────────

/// "둘 다 유지"의 n 번째 이름 — `a.txt` → `a (1).txt`, `README` → `README (1)`, `.bashrc` → `.bashrc (1)`(앞의 점은
/// 확장자가 아니다), `a.tar.gz` → `a.tar (1).gz`(탐색기와 같다).
pub(crate) fn fm_numbered_name(name: &str, n: u32) -> String {
    match name.rfind('.') {
        Some(dot) if dot > 0 => format!("{} ({n}){}", &name[..dot], &name[dot..]),
        _ => format!("{name} ({n})"),
    }
}

/// 받는 쪽에 없는 첫 번째 번호 붙은 이름. 1만 개까지 다 차 있으면 None.
pub(crate) fn fm_keep_both_name(name: &str, taken: impl Fn(&str) -> bool) -> Option<String> {
    (1..=10_000).map(|n| fm_numbered_name(name, n)).find(|c| !taken(c))
}

/// 받는 쪽에 이미 있는 항목 하나 — "같은 파일" 판정에 쓴다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FmDestStat {
    pub is_file: bool,
    pub bytes: u64,
    pub mtime_secs: Option<i64>,
}

/// FAT · exFAT 의 수정 시각 해상도가 2초다 — 그 안의 차이는 같은 시각으로 본다.
const FM_SAME_FILE_MTIME_SLACK_SECS: u64 = 2;

/// "같은 파일"(충돌 창의 "같은 파일은 건너뛰기") — 받는 쪽이 일반 파일이고 크기가 같고 수정 시각이 2초 안이다. 내용은 보지 않는다.
/// **어느 쪽이든 수정 시각을 모르면 같다고 보지 않는다** — 같다고 보면 그 파일이 말없이 옮겨지지 않는다.
pub(crate) fn fm_same_file(src_bytes: u64, src_mtime_secs: Option<i64>, dest: &FmDestStat) -> bool {
    let (Some(src), Some(dst)) = (src_mtime_secs, dest.mtime_secs) else { return false };
    dest.is_file && src_bytes == dest.bytes && src.abs_diff(dst) <= FM_SAME_FILE_MTIME_SLACK_SECS
}

/// 받는 폴더 하나의 목록. 올리기가 폴더마다 한 번 받아 로컬에서 충돌을 가른다 — 파일마다 원격에 묻던 확인 RPC 를 대신한다
/// (호스트 RPC 초당 상한이 파일 수가 아니라 폴더 수에 걸리게).
#[derive(Debug, Default)]
pub(crate) struct FmDestDir {
    exact: HashMap<String, FmDestStat>,
    /// 소문자로 접은 이름 — Windows · macOS 받는 쪽은 대소문자만 다른 이름을 같은 이름으로 친다.
    folded: HashSet<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FmDestLookup {
    Absent,
    Exact(FmDestStat),
    /// 대소문자만 다른 이름이 있다 — 받는 쪽 파일시스템에 따라 같은 이름일 수도 아닐 수도 있어 원격에 직접 묻는다.
    CaseOnly,
}

impl FmDestDir {
    pub fn from_entries(entries: impl IntoIterator<Item = (String, FmDestStat)>) -> Self {
        let mut dir = Self::default();
        for (name, stat) in entries {
            dir.insert(&name, stat);
        }
        dir
    }

    /// 이 전송이 방금 만든 파일도 넣는다 — 뒤의 "둘 다 유지" 새 이름이 그 이름을 피하게.
    pub fn insert(&mut self, name: &str, stat: FmDestStat) {
        self.folded.insert(name.to_lowercase());
        self.exact.insert(name.to_string(), stat);
    }

    pub fn lookup(&self, name: &str) -> FmDestLookup {
        match self.exact.get(name) {
            Some(stat) => FmDestLookup::Exact(*stat),
            None if self.folded.contains(&name.to_lowercase()) => FmDestLookup::CaseOnly,
            None => FmDestLookup::Absent,
        }
    }

    /// "둘 다 유지" 새 이름 고르기 — 대소문자만 다른 이름도 차지된 것으로 친다(대소문자를 가르는 받는 쪽에서는 번호 하나를 더 쓸 뿐이다).
    pub fn taken(&self, name: &str) -> bool {
        self.folded.contains(&name.to_lowercase())
    }
}

// ── 원격 경로 표기 ───────────────────────────────────────────────────────────

/// `realpath(".")` 가 준 홈(선 위 표기)으로 원격 OS 를 가른다 — `/C:/…`·`C:/…` = windows, 그 밖의 `/…` = unix.
pub(crate) fn fm_path_style_from_wire_home(wire: &str) -> FmPathStyle {
    let s = wire.strip_prefix('/').unwrap_or(wire);
    if fm_starts_with_drive(s) {
        FmPathStyle::Windows
    } else {
        FmPathStyle::Unix
    }
}

fn fm_starts_with_drive(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b.len() == 2 || b[2] == b'/' || b[2] == b'\\')
}

fn fm_sep(style: FmPathStyle) -> char {
    match style {
        FmPathStyle::Unix => '/',
        FmPathStyle::Windows => '\\',
    }
}

/// 화면 표기 → SFTP 선 위 표기. windows: `C:\a\b` → `/C:/a/b`, `C:\` → `/C:/`.
pub(crate) fn fm_native_to_wire(native: &str, style: FmPathStyle) -> String {
    match style {
        FmPathStyle::Unix => native.to_string(),
        FmPathStyle::Windows => {
            let s = native.replace('\\', "/");
            if fm_starts_with_drive(&s) {
                let mut w = format!("/{s}");
                if w.len() == 3 {
                    w.push('/');
                }
                w
            } else {
                s
            }
        }
    }
}

/// SFTP 선 위 표기 → 화면 표기. windows: `/C:/a/b` → `C:\a\b`, `/C:` · `/C:/` → `C:\`.
pub(crate) fn fm_wire_to_native(wire: &str, style: FmPathStyle) -> String {
    match style {
        FmPathStyle::Unix => wire.to_string(),
        FmPathStyle::Windows => {
            let s = wire.strip_prefix('/').filter(|rest| fm_starts_with_drive(rest)).unwrap_or(wire);
            let mut n = s.replace('/', "\\");
            if n.len() == 2 && fm_starts_with_drive(&n) {
                n.push('\\');
            }
            n
        }
    }
}

/// 원격 폴더 + 이름(원격 표기).
pub(crate) fn fm_remote_join(dir: &str, name: &str, style: FmPathStyle) -> String {
    let sep = fm_sep(style);
    if dir.ends_with(sep) {
        format!("{dir}{name}")
    } else {
        format!("{dir}{sep}{name}")
    }
}

/// 루트(`/` · `C:\`)를 뺀 끝의 구분자를 걷는다.
fn fm_remote_trim(path: &str, style: FmPathStyle) -> &str {
    let sep = fm_sep(style);
    let mut p = path;
    while p.len() > 1 && p.ends_with(sep) && !(style == FmPathStyle::Windows && p.len() == 3 && fm_starts_with_drive(p)) {
        p = &p[..p.len() - 1];
    }
    p
}

/// 원격 경로의 상위 폴더(원격 표기). 루트면 None.
pub(crate) fn fm_remote_parent(path: &str, style: FmPathStyle) -> Option<String> {
    let p = fm_remote_trim(path, style);
    let i = p.rfind(fm_sep(style))?;
    if i + 1 == p.len() {
        return None;
    }
    let parent = &p[..i];
    Some(match style {
        FmPathStyle::Unix if parent.is_empty() => "/".to_string(),
        FmPathStyle::Windows if parent.len() == 2 && fm_starts_with_drive(parent) => format!("{parent}\\"),
        _ => parent.to_string(),
    })
}

/// 원격 경로의 마지막 조각. 루트면 None.
pub(crate) fn fm_remote_name(path: &str, style: FmPathStyle) -> Option<&str> {
    let p = fm_remote_trim(path, style);
    let i = p.rfind(fm_sep(style))?;
    let name = &p[i + 1..];
    (!name.is_empty()).then_some(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    const BLOCKED: &str = "blocked";

    fn file(bytes: u64) -> FmWalkKind {
        FmWalkKind::File { bytes, mtime_secs: Some(1), mode: None }
    }

    #[test]
    fn fm_numbered_name_cases() {
        assert_eq!(fm_numbered_name("a.txt", 1), "a (1).txt");
        assert_eq!(fm_numbered_name("README", 2), "README (2)");
        assert_eq!(fm_numbered_name(".bashrc", 1), ".bashrc (1)");
        assert_eq!(fm_numbered_name("a.tar.gz", 1), "a.tar (1).gz");
    }

    #[test]
    fn fm_keep_both_name_skips_taken_numbers() {
        let taken = ["a.txt", "a (1).txt", "a (2).txt"];
        assert_eq!(fm_keep_both_name("a.txt", |c| taken.contains(&c)).as_deref(), Some("a (3).txt"));
        assert_eq!(fm_keep_both_name("a (1).txt", |c| taken.contains(&c)).as_deref(), Some("a (1) (1).txt"));
        assert_eq!(fm_keep_both_name("noext", |_| false).as_deref(), Some("noext (1)"));
        assert_eq!(fm_keep_both_name("x", |_| true), None);
    }

    #[test]
    fn fm_same_file_needs_a_file_same_size_and_both_mtimes_within_two_seconds() {
        let dest = |is_file, bytes, mtime_secs| FmDestStat { is_file, bytes, mtime_secs };
        assert!(fm_same_file(10, Some(1_000), &dest(true, 10, Some(1_000))));
        assert!(fm_same_file(10, Some(1_000), &dest(true, 10, Some(1_002))), "FAT 2초 해상도");
        assert!(fm_same_file(10, Some(1_002), &dest(true, 10, Some(1_000))));
        assert!(!fm_same_file(10, Some(1_000), &dest(true, 10, Some(1_003))));
        assert!(!fm_same_file(10, Some(1_003), &dest(true, 10, Some(1_000))));
        assert!(!fm_same_file(10, Some(1_000), &dest(true, 11, Some(1_000))), "크기가 다르다");
        assert!(!fm_same_file(10, Some(1_000), &dest(false, 10, Some(1_000))), "받는 쪽이 폴더 · 링크");
        // 수정 시각을 모르면 같다고 보지 않는다 — 건너뛰면 말없이 안 옮겨진다
        assert!(!fm_same_file(10, None, &dest(true, 10, Some(1_000))));
        assert!(!fm_same_file(10, Some(1_000), &dest(true, 10, None)));
        assert!(!fm_same_file(0, None, &dest(true, 0, None)));
        // 넘침 없이 먼 시각을 다룬다
        assert!(!fm_same_file(1, Some(i64::MIN), &dest(true, 1, Some(i64::MAX))));
    }

    #[test]
    fn fm_dest_dir_lookup_separates_exact_case_only_and_absent() {
        let f = FmDestStat { is_file: true, bytes: 3, mtime_secs: Some(7) };
        let mut dir = FmDestDir::from_entries([("Report.TXT".to_string(), f)]);
        assert_eq!(dir.lookup("Report.TXT"), FmDestLookup::Exact(f));
        assert_eq!(dir.lookup("report.txt"), FmDestLookup::CaseOnly);
        assert_eq!(dir.lookup("other.txt"), FmDestLookup::Absent);
        assert!(dir.taken("REPORT.txt") && !dir.taken("other.txt"));
        // 이 전송이 만든 파일은 뒤의 확인 · 새 이름 고르기에 보인다
        let made = FmDestStat { is_file: true, bytes: 9, mtime_secs: None };
        dir.insert("Report (1).TXT", made);
        assert_eq!(dir.lookup("Report (1).TXT"), FmDestLookup::Exact(made));
        assert_eq!(fm_keep_both_name("report.txt", |c| dir.taken(c)).as_deref(), Some("report (2).txt"));
    }

    #[test]
    fn fm_remote_paths_unix() {
        let u = FmPathStyle::Unix;
        assert_eq!(fm_path_style_from_wire_home("/home/me"), u);
        assert_eq!(fm_remote_join("/home/me", "a.txt", u), "/home/me/a.txt");
        assert_eq!(fm_remote_join("/", "etc", u), "/etc");
        assert_eq!(fm_remote_parent("/home/me/", u).as_deref(), Some("/home"));
        assert_eq!(fm_remote_parent("/home", u).as_deref(), Some("/"));
        assert_eq!(fm_remote_parent("/", u), None);
        assert_eq!(fm_remote_name("/home/me/", u), Some("me"));
        assert_eq!(fm_remote_name("/", u), None);
        assert_eq!(fm_native_to_wire("/a b/c", u), "/a b/c");
        assert_eq!(fm_wire_to_native("/a b/c", u), "/a b/c");
    }

    #[test]
    fn fm_remote_paths_windows_openssh() {
        let w = FmPathStyle::Windows;
        assert_eq!(fm_path_style_from_wire_home("/C:/Users/me"), w);
        assert_eq!(fm_path_style_from_wire_home("C:/Users/me"), w);
        assert_eq!(fm_wire_to_native("/C:/Users/me", w), r"C:\Users\me");
        assert_eq!(fm_wire_to_native("/C:/", w), r"C:\");
        assert_eq!(fm_wire_to_native("/C:", w), r"C:\");
        assert_eq!(fm_native_to_wire(r"C:\Users\me", w), "/C:/Users/me");
        assert_eq!(fm_native_to_wire(r"C:\", w), "/C:/");
        assert_eq!(fm_native_to_wire("C:", w), "/C:/");
        assert_eq!(fm_remote_join(r"C:\Users", "me", w), r"C:\Users\me");
        assert_eq!(fm_remote_join(r"C:\", "Users", w), r"C:\Users");
        assert_eq!(fm_remote_parent(r"C:\Users\me", w).as_deref(), Some(r"C:\Users"));
        assert_eq!(fm_remote_parent(r"C:\Users", w).as_deref(), Some(r"C:\"));
        assert_eq!(fm_remote_parent(r"C:\", w), None);
        assert_eq!(fm_remote_name(r"C:\Users\me\", w), Some("me"));
        assert_eq!(fm_remote_name(r"C:\", w), None);
    }

    #[test]
    fn fm_plan_walks_breadth_first_and_blocks_bad_names() {
        let mut plan = FmPlan::new(true, BLOCKED);
        plan.fm_plan_push("/r/top".into(), &[], "top", true, FmWalkKind::Dir).unwrap();
        plan.fm_plan_push("/r/one.txt".into(), &[], "one.txt", true, file(3)).unwrap();
        let (src, rel) = plan.fm_plan_next_dir().unwrap();
        assert_eq!((src.as_str(), rel.clone()), ("/r/top", vec!["top".to_string()]));
        plan.fm_plan_push("/r/top/sub".into(), &rel, "sub", true, FmWalkKind::Dir).unwrap();
        plan.fm_plan_push("/r/top/link".into(), &rel, "link", true, FmWalkKind::Skip).unwrap();
        plan.fm_plan_push("/r/top/../x".into(), &rel, "../x", true, file(9)).unwrap();
        plan.fm_plan_push("/r/top/evil".into(), &rel, "a/b", true, FmWalkKind::Dir).unwrap();
        plan.fm_plan_push("/r/top/NUL.txt".into(), &rel, "NUL.txt", true, file(1)).unwrap();
        plan.fm_plan_push("/r/top/raw".into(), &rel, "raw", false, file(1)).unwrap();
        plan.fm_plan_push("/r/top/b.txt".into(), &rel, "b.txt", true, file(4)).unwrap();
        assert_eq!(plan.fm_plan_next_dir().map(|d| d.1), Some(vec!["top".to_string(), "sub".to_string()]));
        // 막힌 폴더(`a/b`)는 걷지 않는다.
        assert_eq!(plan.fm_plan_next_dir(), None);
        assert_eq!(plan.dirs, vec![vec!["top".to_string()], vec!["top".to_string(), "sub".to_string()]]);
        let blocked: Vec<_> = plan.files.iter().filter(|f| f.blocked.is_some()).map(|f| f.src.as_str()).collect();
        assert_eq!(blocked, ["/r/top/../x", "/r/top/evil", "/r/top/NUL.txt", "/r/top/raw"]);
        assert_eq!(plan.fm_plan_bytes(), 3 + 4);
    }

    #[test]
    fn fm_plan_stops_at_entry_limit() {
        let mut plan = FmPlan::with_limit(false, BLOCKED, 3);
        for i in 0..3 {
            plan.fm_plan_push(format!("/f{i}"), &[], &format!("f{i}"), true, file(1)).unwrap();
        }
        // 건너뛰는 항목은 세지 않는다.
        plan.fm_plan_push("/l".into(), &[], "l", true, FmWalkKind::Skip).unwrap();
        assert_eq!(plan.fm_plan_push("/f3".into(), &[], "f3", true, file(1)), Err(FmWalkTooLarge));
        assert_eq!(FM_WALK_MAX_ENTRIES, 200_000);
    }

    #[test]
    fn fm_plan_unix_dest_allows_colon_names() {
        let mut plan = FmPlan::new(false, BLOCKED);
        plan.fm_plan_push("/a:b".into(), &[], "a:b", true, file(1)).unwrap();
        assert!(plan.files[0].blocked.is_none());
        let mut win = FmPlan::new(true, BLOCKED);
        win.fm_plan_push("/a:b".into(), &[], "a:b", true, file(1)).unwrap();
        assert!(win.files[0].blocked.is_some());
    }
}
