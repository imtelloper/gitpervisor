//! 코드 지도의 git 출력 파서 — `ls-tree -r -l -z` · `numstat -z` · `log --numstat -z --format=%x01%H`.
//! 모양은 git 2.49 실측이다(DOCS/code-map-design.md §2). 경로는 `-z` 라 따옴표 · 이스케이프 없이 날것으로 온다.

use std::collections::BTreeMap;

use super::FileChange;

/// 바탕 지도의 파일 하나. `size` 가 None 이면 서브모듈(`ls-tree -l` 이 크기 자리에 `-` 를 쓴다).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct TreeEntry {
    pub path: String,
    pub size: Option<u64>,
}

/// `<mode> SP <type> SP <sha> SP+ <size>\t<path>\0` — 크기는 오른쪽 정렬이라 앞에 공백이 여럿 낀다.
pub(crate) fn parse_ls_tree_long(out: &[u8]) -> Vec<TreeEntry> {
    out.split(|&b| b == 0)
        .filter_map(|rec| {
            let tab = memchr::memchr(b'\t', rec)?;
            let path = String::from_utf8_lossy(&rec[tab + 1..]).into_owned();
            let size_field = std::str::from_utf8(&rec[..tab]).ok()?.split_ascii_whitespace().nth(3)?;
            if path.is_empty() {
                return None;
            }
            Some(TreeEntry { path, size: size_field.parse().ok() })
        })
        .collect()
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

/// `\x01<sha>\0\n<numstat -z>` 의 연속. 파일마다 몇 커밋이 건드렸나(touches)와 줄 합계. 빈 커밋(변경 없는 병합 등)도 센다.
pub(crate) fn parse_log_numstat_z(out: &[u8]) -> ChurnLog {
    let mut changes = BTreeMap::new();
    let mut commit_count = 0u32;
    for chunk in out.split(|&b| b == 0x01).skip(1) {
        commit_count += 1;
        let body = memchr::memchr(0, chunk).map_or(&[][..], |i| &chunk[i + 1..]);
        add_rows(&mut changes, parse_numstat_z(body));
    }
    ChurnLog { changes, commit_count }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_map_ls_tree_parses_files_submodule_and_unicode_paths() {
        // 이 저장소의 실제 출력 머리 + 서브모듈 · 공백 · 한글 경로.
        let mut out = Vec::new();
        out.extend_from_slice(b"100644 blob db341f3841be647e360eca8e3dc01347ee2f3e46   14111\t.claude/skills/release/SKILL.md\0");
        out.extend_from_slice(b"100644 blob 59f7da0057acb7515751130f169f2cc8e33d16a8     258\t.github/dependabot.yml\0");
        out.extend_from_slice(b"160000 commit 3da2a53b4daf1036477443717a6ee57da83c1c2a       -\tvendor/sub mod\0");
        out.extend_from_slice("100644 blob 3da2a53b4daf1036477443717a6ee57da83c1c2a       7\t문서/새 파일.md\0".as_bytes());
        let entries = parse_ls_tree_long(&out);
        assert_eq!(
            entries,
            [
                TreeEntry { path: ".claude/skills/release/SKILL.md".into(), size: Some(14111) },
                TreeEntry { path: ".github/dependabot.yml".into(), size: Some(258) },
                TreeEntry { path: "vendor/sub mod".into(), size: None },
                TreeEntry { path: "문서/새 파일.md".into(), size: Some(7) },
            ]
        );
        assert!(parse_ls_tree_long(b"").is_empty());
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
    fn code_map_log_numstat_counts_commits_and_touches() {
        // `git log --numstat -z -M --format=%x01%H` 의 실제 모양: 머리 `\x01<sha>\0\n`, 마지막 줄 `\0` 바로 뒤에 다음 `\x01`.
        let mut out = Vec::new();
        out.extend_from_slice(b"\x01362715115e2a90d26dfe29e82e5d6915af943b03\0\n10\t1\tsrc/a.tsx\0");
        out.extend_from_slice(b"4\t0\tsrc/i18n/text-app.ts\0");
        // 빈 커밋 — 머리만 있다.
        out.extend_from_slice(b"\x01baab78cff84943b9a6b9e719e925c2b602bc4313\0\n");
        out.extend_from_slice(b"\x01e19b10d28038782d597e4c02fd1bfd06ecae826d\0\n66\t28\tsrc/a.tsx\0-\t-\tdesigns/x.png\0");
        out.extend_from_slice(b"1\t1\t\0old/name.rs\0new/name.rs\0");
        let log = parse_log_numstat_z(&out);
        assert_eq!(log.commit_count, 3);
        let a = &log.changes["src/a.tsx"];
        assert_eq!((a.touches, a.added, a.deleted), (2, 76, 29));
        assert_eq!(log.changes["src/i18n/text-app.ts"].touches, 1);
        assert_eq!(log.changes["designs/x.png"].binary, Some(true));
        assert!(log.changes.contains_key("new/name.rs") && !log.changes.contains_key("old/name.rs"));
        assert_eq!(log.changes.len(), 4);

        let empty = parse_log_numstat_z(b"");
        assert_eq!((empty.commit_count, empty.changes.len()), (0, 0));
    }
}
