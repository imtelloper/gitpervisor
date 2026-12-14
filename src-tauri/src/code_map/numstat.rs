//! 코드 지도의 git 출력 파서 — `ls-files -s --debug -z` · `numstat -z` · `log --name-only -z --format=%x01%H`.
//! 모양은 git 2.49 실측이다(DOCS/code-map-design.md §2). 경로는 `-z` 라 따옴표 · 이스케이프 없이 날것으로 온다.

use std::collections::BTreeMap;

use super::FileChange;

/// 바탕 지도의 파일 하나. `size` 가 None 이면 서브모듈(모드 160000).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct TreeEntry {
    pub path: String,
    pub size: Option<u64>,
}

/// `git ls-files -s --debug -z` — 인덱스 파일 하나만 읽어 경로와 크기를 얻는다.
///
/// `ls-tree -l` 을 쓰지 않는 이유: 크기를 객체마다 열어 읽는다. 묶이지 않은 객체가 8천 개인 저장소(nqvm-vis, 5,212 파일)에서
/// 처음 열 때 10초 제한을 넘겼다(2026-12-14) — 같은 저장소에서 이 명령은 0.1초다.
///
/// 모양: `<mode> <sha> <stage>\t<path>\0  ctime: …\n  mtime: …\n  dev: …\n  uid: …\n  size: <n>\tflags: <f>\n` 이 항목마다 되풀이된다
/// — `\0` 으로 자르면 토막마다 "앞 항목의 덧붙은 줄들 + 다음 항목의 머리"다. git 문서는 `--debug` 모양이 바뀔 수 있다고 적는다.
/// 크기를 못 읽은 항목은 0 으로 두고 호출부가 파일을 stat 해 메운다(레이시 항목도 git 이 크기를 0 으로 적어 둔다).
/// 충돌 중인 경로는 단계(1 · 2 · 3)마다 한 줄씩 나온다 — 한 번만 넣는다.
pub(crate) fn parse_ls_files_debug(out: &[u8]) -> Vec<TreeEntry> {
    let mut entries: Vec<TreeEntry> = Vec::new();
    let mut header: &[u8] = &[];
    for (i, chunk) in out.split(|&b| b == 0).enumerate() {
        let (debug, next_header) = if i == 0 { (&chunk[..0], chunk) } else { split_debug_block(chunk) };
        if let Some(entry) = index_entry(header, debug) {
            if entries.last().map(|e| e.path.as_str()) != Some(entry.path.as_str()) {
                entries.push(entry);
            }
        }
        header = next_header;
    }
    entries
}

/// 덧붙은 줄들은 `flags: <f>\n` 으로 끝난다. 그 표식이 없으면(모양이 바뀜) 토막 전체를 다음 머리로 본다.
fn split_debug_block(chunk: &[u8]) -> (&[u8], &[u8]) {
    match memchr::memmem::find(chunk, b"flags: ") {
        Some(at) => match memchr::memchr(b'\n', &chunk[at..]) {
            Some(nl) => chunk.split_at(at + nl + 1),
            None => (chunk, &chunk[chunk.len()..]),
        },
        None => (&chunk[..0], chunk),
    }
}

fn index_entry(header: &[u8], debug: &[u8]) -> Option<TreeEntry> {
    let tab = memchr::memchr(b'\t', header)?;
    let path = String::from_utf8_lossy(&header[tab + 1..]).into_owned();
    if path.is_empty() {
        return None;
    }
    if header.starts_with(b"160000 ") {
        return Some(TreeEntry { path, size: None });
    }
    let size = memchr::memmem::find(debug, b"size: ")
        .and_then(|at| {
            let digits = &debug[at + 6..];
            let end = digits.iter().position(|b| !b.is_ascii_digit()).unwrap_or(digits.len());
            std::str::from_utf8(&digits[..end]).ok()?.parse().ok()
        })
        .unwrap_or(0);
    Some(TreeEntry { path, size: Some(size) })
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct NumstatRow {
    pub path: String,
    pub added: u32,
    pub deleted: u32,
    pub binary: bool,
}

/// `추가\t삭제\t경로\0` 줄들. 이진은 `-\t-\t경로\0`, 이름 바꾸기는 `추가\t삭제\t\0옛경로\0새경로\0` — 새 경로에 귀속한다(§2 관찰 4).
/// `log` 출력 안에서는 커밋 머리 뒤에 `\n` 이 하나 끼어 오므로 토막 앞의 줄바꿈은 걷는다.
pub(crate) fn parse_numstat_z(out: &[u8]) -> Vec<NumstatRow> {
    let mut rows = Vec::new();
    let mut tokens = out.split(|&b| b == 0);
    while let Some(tok) = tokens.next() {
        let tok = trim_leading_newlines(tok);
        if tok.is_empty() {
            continue;
        }
        let mut fields = tok.splitn(3, |&b| b == b'\t');
        let (Some(a), Some(d), Some(p)) = (fields.next(), fields.next(), fields.next()) else { continue };
        let path = if p.is_empty() {
            let _old = tokens.next();
            match tokens.next() {
                Some(new) => new,
                None => break,
            }
        } else {
            p
        };
        let binary = a == b"-" && d == b"-";
        let num = |f: &[u8]| std::str::from_utf8(f).ok().and_then(|s| s.parse::<u32>().ok()).unwrap_or(0);
        rows.push(NumstatRow { path: String::from_utf8_lossy(path).into_owned(), added: num(a), deleted: num(d), binary });
    }
    rows
}

fn trim_leading_newlines(mut tok: &[u8]) -> &[u8] {
    while let [b'\n' | b'\r', rest @ ..] = tok {
        tok = rest;
    }
    tok
}

/// 작업트리 · 커밋 하나의 numstat → 파일별 변경(touches 1).
pub(crate) fn numstat_changes(out: &[u8]) -> BTreeMap<String, FileChange> {
    let mut changes = BTreeMap::new();
    add_rows(&mut changes, parse_numstat_z(out));
    changes
}

fn add_rows(changes: &mut BTreeMap<String, FileChange>, rows: Vec<NumstatRow>) {
    for r in rows {
        let c = FileChange { added: r.added, deleted: r.deleted, touches: 1, binary: Some(r.binary), missing: false };
        changes.entry(r.path).or_default().merge(&c);
    }
}

pub(crate) struct ChurnLog {
    pub changes: BTreeMap<String, FileChange>,
    pub commit_count: u32,
}

/// `git log --name-only -z --format=%x01%H` — `\x01<sha>\0\n<경로>\0<경로>\0…` 의 연속. 파일마다 몇 커밋이 건드렸나(touches)만 센다.
/// 빈 커밋(변경 없는 병합 등)도 커밋 수에 든다.
///
/// 줄 수(`--numstat`)를 세지 않는 이유: 커밋마다 파일 내용을 읽어 diff 를 낸다 — 28커밋짜리 저장소(nqvm-homepage)에서 처음 열 때
/// 17.6초였고 캐시가 데워진 뒤에도 1.7초다. 이름만 뽑으면 트리 객체만 읽어 0.15초다(2026-12-14). 이 원천의 색은 어차피 횟수다.
/// 이름 바꾸기도 잇지 않는다(`-M` 은 내용을 읽는다) — 옛 경로와 새 경로가 따로 한 번씩 센다.
pub(crate) fn parse_log_name_only_z(out: &[u8]) -> ChurnLog {
    let mut changes: BTreeMap<String, FileChange> = BTreeMap::new();
    let mut commit_count = 0u32;
    for chunk in out.split(|&b| b == 0x01).skip(1) {
        commit_count += 1;
        let body = memchr::memchr(0, chunk).map_or(&[][..], |i| &chunk[i + 1..]);
        for path in body.split(|&b| b == 0).map(trim_leading_newlines).filter(|p| !p.is_empty()) {
            let change = changes.entry(String::from_utf8_lossy(path).into_owned()).or_default();
            change.touches = change.touches.saturating_add(1);
        }
    }
    ChurnLog { changes, commit_count }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_map_ls_files_debug_parses_sizes_submodule_conflict_and_unknown_shape() {
        // git 2.49 의 실제 모양(nqvm-vis 머리) + 서브모듈 · 충돌 단계 · 한글과 공백 경로.
        let debug = |size: u64| format!("  ctime: 1795418442:250160400\n  mtime: 1795422066:644116100\n  dev: 0\tino: 0\n  uid: 0\tgid: 0\n  size: {size}\tflags: 0\n");
        let mut out = Vec::new();
        let mut push = |header: &str, size: u64| {
            out.extend_from_slice(header.as_bytes());
            out.push(0);
            out.extend_from_slice(debug(size).as_bytes());
        };
        push("100644 234ac1484d89df09c8715513c5407417719af2be 0\t.claude/settings.json", 551);
        push("160000 3da2a53b4daf1036477443717a6ee57da83c1c2a 0\tvendor/sub mod", 0);
        push("100644 1111111111111111111111111111111111111111 1\tsrc/conflict.rs", 10);
        push("100644 2222222222222222222222222222222222222222 2\tsrc/conflict.rs", 12);
        push("100644 3333333333333333333333333333333333333333 3\tsrc/conflict.rs", 14);
        push("100644 59d538c01566d585b61db175512e46c197d56e3a 0\t문서/새 파일.md", 7);
        assert_eq!(
            parse_ls_files_debug(&out),
            [
                TreeEntry { path: ".claude/settings.json".into(), size: Some(551) },
                TreeEntry { path: "vendor/sub mod".into(), size: None },
                TreeEntry { path: "src/conflict.rs".into(), size: Some(10) },
                TreeEntry { path: "문서/새 파일.md".into(), size: Some(7) },
            ]
        );
        assert!(parse_ls_files_debug(b"").is_empty());
        // `--debug` 없이 온 것(또는 모양이 바뀐 것) — 경로는 다 건지고 크기는 0 으로 둔다(호출부가 stat 으로 메운다).
        assert_eq!(
            parse_ls_files_debug(b"100644 aaaa 0\ta.rs\0100644 bbbb 0\tdir/b.rs\0"),
            [TreeEntry { path: "a.rs".into(), size: Some(0) }, TreeEntry { path: "dir/b.rs".into(), size: Some(0) }]
        );
    }

    #[test]
    fn code_map_numstat_parses_plain_binary_rename_and_empty() {
        let mut out = Vec::new();
        out.extend_from_slice(b"10\t1\tsrc/components/ProjectPathMissing.tsx\0");
        out.extend_from_slice(b"-\t-\tdesigns/audio-viewer-v2.png\0");
        // 실제 출력(`git log -M --diff-filter=R -1 --numstat -z`)의 이름 바꾸기 조각.
        out.extend_from_slice(b"0\t0\t\0src-tauri/remote/agent/src/logon_store_check.rs\0src-tauri/remote/core/src/logon_store_check.rs\0");
        out.extend_from_slice("3\t2\t한글 경로/a b.ts\0".as_bytes());
        let rows = parse_numstat_z(&out);
        assert_eq!(rows.len(), 4, "{rows:?}");
        assert_eq!(rows[0], NumstatRow { path: "src/components/ProjectPathMissing.tsx".into(), added: 10, deleted: 1, binary: false });
        assert_eq!(rows[1], NumstatRow { path: "designs/audio-viewer-v2.png".into(), added: 0, deleted: 0, binary: true });
        assert_eq!(rows[2].path, "src-tauri/remote/core/src/logon_store_check.rs", "새 경로에 귀속");
        assert_eq!(rows[3].path, "한글 경로/a b.ts");
        assert!(parse_numstat_z(b"").is_empty());
        let changes = numstat_changes(&out);
        assert_eq!(changes["designs/audio-viewer-v2.png"].binary, Some(true));
        assert_eq!(changes["src/components/ProjectPathMissing.tsx"].touches, 1);
    }

    #[test]
    fn code_map_log_name_only_counts_commits_and_touches() {
        // `git log --name-only -z --format=%x01%H` 의 실제 모양(nqvm-homepage): 머리 `\x01<sha>\0\n`, 마지막 경로 `\0` 바로 뒤에 다음 `\x01`.
        let mut out = Vec::new();
        out.extend_from_slice(b"\x0110edd3b84baaeaf0838fab4ad685b18aac3cea30\0\nDOCS/themes.md\0WEB/app/brochure/actions.ts\0");
        // 빈 커밋 — 머리만 있다.
        out.extend_from_slice(b"\x01baab78cff84943b9a6b9e719e925c2b602bc4313\0");
        out.extend_from_slice("\x01e19b10d28038782d597e4c02fd1bfd06ecae826d\0\nDOCS/themes.md\0문서/새 파일.md\0".as_bytes());
        let log = parse_log_name_only_z(&out);
        assert_eq!(log.commit_count, 3);
        let touches: Vec<(&str, u32)> = log.changes.iter().map(|(p, c)| (p.as_str(), c.touches)).collect();
        assert_eq!(touches, [("DOCS/themes.md", 2), ("WEB/app/brochure/actions.ts", 1), ("문서/새 파일.md", 1)]);
        assert!(log.changes.values().all(|c| c.added == 0 && c.deleted == 0));

        let empty = parse_log_name_only_z(b"");
        assert_eq!((empty.commit_count, empty.changes.len()), (0, 0));
    }
}
