//! 코드 지도(DOCS/code-map-design.md) — 저장소를 트리맵 한 장으로, 그 위에 바뀐 것을 겹친다.
//!
//! 합계 · 단계 · 정렬은 전부 여기서 한다(§5) — TS 에는 단위 테스트 러너가 없어 거기서 하는 계산은 배치(squarify)뿐이다.
//! 이 파일은 IO 없는 트리 조립만 둔다. git 출력 파서는 `numstat`, 세션 파일 읽기는 `session_edits`, 조합은
//! `commands/code_map.rs` 다.

pub(crate) mod numstat;
pub(crate) mod session_edits;

use std::collections::{BTreeMap, HashSet};

use serde::Serialize;

use numstat::TreeEntry;

/// 이진 파일 · 서브모듈의 고정 넓이(2KB 상당, §4.1). 겹침에만 있는 경로의 최소 넓이이기도 하다.
pub(crate) const FIXED_WEIGHT: u64 = 2048;
/// 겹침에만 있는 경로(지운 파일 · 새 파일 · 사라진 옛 경로)는 크기를 모른다 — 바뀐 줄 수로 넓이를 어림한다.
const BYTES_PER_CHANGED_LINE: u64 = 40;

/// 바이트로는 지도를 덮는 파일들(§2 관찰 7 — 이 저장소 상위 12개가 전부 `designs/*.png · *.pen`).
/// ponytail: 확장자 목록뿐이라 목록 밖 이진 파일은 글자 파일로 보고 크게 그린다 — 거슬리면 `.gitattributes` 의
/// `binary` 속성(`git check-attr`)을 읽는다. `git ls-files --eol` 은 전 파일을 읽어 큰 저장소에서 못 쓴다(§2 관찰 2).
const BINARY_EXTENSIONS: &[&str] = &[
    // 그림
    "png", "jpg", "jpeg", "gif", "bmp", "ico", "icns", "webp", "avif", "tif", "tiff", "psd", "heic",
    // 글꼴
    "ttf", "otf", "woff", "woff2", "eot",
    // 압축
    "zip", "gz", "tgz", "bz2", "xz", "7z", "rar", "zst", "tar", "jar",
    // 실행 파일 · 라이브러리
    "exe", "dll", "so", "dylib", "bin", "o", "a", "lib", "obj", "pdb", "wasm", "msi", "deb", "rpm", "dmg", "class", "node",
    // 미디어
    "mp3", "mp4", "wav", "ogg", "flac", "m4a", "aac", "mov", "avi", "mkv", "webm",
    // 문서 · 디자인
    "pdf", "pen", "docx", "xlsx", "pptx", "sqlite", "db",
];

pub(crate) fn has_binary_extension(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.rsplit_once('.').is_some_and(|(stem, ext)| !stem.is_empty() && BINARY_EXTENSIONS.iter().any(|b| b.eq_ignore_ascii_case(ext)))
}

/// 색 · 정렬 · "바뀐 곳만"의 넓이가 무엇 기준인가. 세션은 줄 수를 모른다(§4.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum CodeMapMetric {
    Lines,
    Touches,
}

/// TS 가 모든 필드를 필수로 읽는다 — `skip_serializing_if` 를 달지 마라.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CodeMapNode {
    pub name: String,
    pub is_dir: bool,
    pub weight: u64,
    pub added: u32,
    pub deleted: u32,
    pub touches: u32,
    pub changed_files: u32,
    pub level: u8,
    pub binary: bool,
    pub missing: bool,
    pub children: Vec<CodeMapNode>,
}

/// 파일 하나에 겹치는 변경. `binary` 는 numstat 의 이진 표시(`-\t-`) · 내용 검사로 안 경우만 Some — None 이면 확장자로 본다.
/// `missing` 은 지금 작업트리에 그 파일이 없는가(지운 파일 · 옛 커밋의 사라진 경로) — 디스크를 보는 쪽이 채운다.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct FileChange {
    pub added: u32,
    pub deleted: u32,
    pub touches: u32,
    pub binary: Option<bool>,
    pub missing: bool,
}

impl FileChange {
    pub(crate) fn merge(&mut self, other: &FileChange) {
        self.added = self.added.saturating_add(other.added);
        self.deleted = self.deleted.saturating_add(other.deleted);
        self.touches = self.touches.saturating_add(other.touches);
        self.binary = match (self.binary, other.binary) {
            (None, b) | (b, None) => b,
            (Some(a), Some(b)) => Some(a || b),
        };
        self.missing |= other.missing;
    }
}

/// §4.5 — 절대 기준. 바뀐 파일은 줄 수가 0 이어도(이름만 바뀜 · 이진 · 줄을 안 센 새 파일) 1 이다.
pub(crate) fn change_level(change: &FileChange, metric: CodeMapMetric) -> u8 {
    match metric {
        CodeMapMetric::Lines => match change.added.saturating_add(change.deleted) {
            0..=9 => 1,
            10..=49 => 2,
            50..=199 => 3,
            _ => 4,
        },
        CodeMapMetric::Touches => match change.touches {
            0..=1 => 1,
            2..=3 => 2,
            4..=7 => 3,
            _ => 4,
        },
    }
}

fn file_node(name: &str, base_size: Option<Option<u64>>, change: Option<&FileChange>, metric: CodeMapMetric) -> CodeMapNode {
    let binary = change.and_then(|c| c.binary).unwrap_or_else(|| has_binary_extension(name));
    let weight = match base_size {
        // 서브모듈(크기 `-`)
        Some(None) => FIXED_WEIGHT,
        Some(Some(_)) if binary => FIXED_WEIGHT,
        // 빈 파일도 0 이 아니게 — 넓이 0 인 폴더는 배치에서 0 으로 나누게 된다.
        Some(Some(size)) => size.max(1),
        None if binary => FIXED_WEIGHT,
        None => change
            .map_or(0, |c| u64::from(c.added.saturating_add(c.deleted)) * BYTES_PER_CHANGED_LINE)
            .max(FIXED_WEIGHT),
    };
    CodeMapNode {
        name: name.to_string(),
        is_dir: false,
        weight,
        added: change.map_or(0, |c| c.added),
        deleted: change.map_or(0, |c| c.deleted),
        touches: change.map_or(0, |c| c.touches),
        changed_files: u32::from(change.is_some()),
        level: change.map_or(0, |c| change_level(c, metric)),
        binary,
        missing: change.is_some_and(|c| c.missing),
        children: Vec::new(),
    }
}

#[derive(Default)]
struct DirBuild {
    dirs: BTreeMap<String, DirBuild>,
    files: Vec<CodeMapNode>,
}

impl DirBuild {
    fn insert(&mut self, path: &str, make: impl FnOnce(&str) -> CodeMapNode) {
        let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
        let Some((file, dirs)) = parts.split_last() else { return };
        let mut at = self;
        for d in dirs {
            at = at.dirs.entry((*d).to_string()).or_default();
        }
        at.files.push(make(file));
    }

    fn finish(self, name: String) -> CodeMapNode {
        let mut children: Vec<CodeMapNode> = self.dirs.into_iter().map(|(n, d)| compact_single_dir_chain(d.finish(n))).collect();
        children.extend(self.files);
        children.sort_by(|a, b| b.weight.cmp(&a.weight).then_with(|| a.name.cmp(&b.name)));
        let mut node = CodeMapNode {
            name,
            is_dir: true,
            weight: 0,
            added: 0,
            deleted: 0,
            touches: 0,
            changed_files: 0,
            level: 0,
            binary: false,
            missing: false,
            children: Vec::new(),
        };
        for c in &children {
            node.weight = node.weight.saturating_add(c.weight);
            node.added = node.added.saturating_add(c.added);
            node.deleted = node.deleted.saturating_add(c.deleted);
            node.touches = node.touches.saturating_add(c.touches);
            node.changed_files = node.changed_files.saturating_add(c.changed_files);
            // 합이 아니라 최대 — 합으로 칠하면 큰 폴더가 늘 가장 진해진다(§3).
            node.level = node.level.max(c.level);
        }
        node.children = children;
        node
    }
}

/// 자식이 폴더 하나뿐인 폴더는 이름을 이어 붙여 한 칸으로(`src-tauri/src`, §4.1). 합계는 하나뿐인 자식과 같다.
fn compact_single_dir_chain(mut node: CodeMapNode) -> CodeMapNode {
    while node.children.len() == 1 && node.children[0].is_dir {
        let Some(only) = node.children.pop() else { break };
        node.name = format!("{}/{}", node.name, only.name);
        node.children = only.children;
    }
    node
}

/// 바탕 파일 목록(HEAD 의 `ls-tree`) + 겹침 → 지도. 겹침에만 있는 경로도 칸으로 넣는다 — 숨기지 않는다(§3).
pub(crate) fn build_code_map_tree(base: &[TreeEntry], changes: &BTreeMap<String, FileChange>, metric: CodeMapMetric) -> CodeMapNode {
    let mut root = DirBuild::default();
    let mut in_base: HashSet<&str> = HashSet::with_capacity(base.len());
    for entry in base {
        in_base.insert(entry.path.as_str());
        root.insert(&entry.path, |name| file_node(name, Some(entry.size), changes.get(&entry.path), metric));
    }
    for (path, change) in changes {
        if !in_base.contains(path.as_str()) {
            root.insert(path, |name| file_node(name, None, Some(change), metric));
        }
    }
    root.finish(String::new())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(path: &str, size: Option<u64>) -> TreeEntry {
        TreeEntry { path: path.to_string(), size }
    }

    fn lines(added: u32, deleted: u32) -> FileChange {
        FileChange { added, deleted, touches: 1, binary: Some(false), missing: false }
    }

    fn child<'a>(n: &'a CodeMapNode, name: &str) -> &'a CodeMapNode {
        n.children.iter().find(|c| c.name == name).unwrap_or_else(|| panic!("{name} 없음: {:?}", n.children.iter().map(|c| &c.name).collect::<Vec<_>>()))
    }

    #[test]
    fn code_map_tree_sums_folders_and_takes_max_level() {
        let base = [entry("src/a.rs", Some(100)), entry("src/b.rs", Some(300)), entry("README.md", Some(50))];
        let mut changes = BTreeMap::new();
        changes.insert("src/a.rs".to_string(), lines(5, 0)); // 단계 1
        changes.insert("src/b.rs".to_string(), lines(150, 60)); // 210줄 → 단계 4
        let root = build_code_map_tree(&base, &changes, CodeMapMetric::Lines);
        assert_eq!(root.name, "");
        assert!(root.is_dir);
        assert_eq!(root.weight, 450);
        let src = child(&root, "src");
        assert_eq!((src.weight, src.added, src.deleted, src.touches, src.changed_files), (400, 155, 60, 2, 2));
        assert_eq!(src.level, 4, "폴더 단계는 자식 최대");
        assert_eq!(child(src, "a.rs").level, 1);
        assert_eq!(child(&root, "README.md").level, 0, "안 바뀐 파일은 0");
        assert_eq!(root.changed_files, 2);
    }

    #[test]
    fn code_map_levels_follow_absolute_table() {
        let l = |n| change_level(&lines(n, 0), CodeMapMetric::Lines);
        assert_eq!([l(0), l(1), l(9), l(10), l(49), l(50), l(199), l(200)], [1, 1, 1, 2, 2, 3, 3, 4]);
        let t = |n| change_level(&FileChange { touches: n, ..Default::default() }, CodeMapMetric::Touches);
        assert_eq!([t(1), t(2), t(3), t(4), t(7), t(8), t(100)], [1, 2, 2, 3, 3, 4, 4]);
    }

    #[test]
    fn code_map_single_child_folders_merge() {
        let base = [entry("src-tauri/src/lib.rs", Some(10)), entry("src-tauri/src/code_map/mod.rs", Some(5)), entry("x.txt", Some(1))];
        let root = build_code_map_tree(&base, &BTreeMap::new(), CodeMapMetric::Lines);
        let merged = child(&root, "src-tauri/src");
        assert!(merged.is_dir);
        assert_eq!(merged.weight, 15);
        // code_map 은 파일 하나뿐이라 합쳐지지 않는다(폴더 하나뿐일 때만).
        assert!(child(merged, "code_map").is_dir);
        // 루트는 이름이 "" 그대로다.
        assert_eq!(root.name, "");
        // 깊은 사슬도 끝까지 합친다.
        let root = build_code_map_tree(&[entry("a/b/c/d.txt", Some(1)), entry("e.txt", Some(1))], &BTreeMap::new(), CodeMapMetric::Lines);
        assert_eq!(child(&root, "a/b/c").children[0].name, "d.txt");
    }

    #[test]
    fn code_map_overlay_only_paths_enter_as_missing() {
        let base = [entry("keep.rs", Some(10_000))];
        let mut changes = BTreeMap::new();
        changes.insert("gone/old.rs".to_string(), FileChange { missing: true, ..lines(0, 120) });
        changes.insert("tiny.rs".to_string(), FileChange { missing: true, ..lines(0, 3) });
        let root = build_code_map_tree(&base, &changes, CodeMapMetric::Lines);
        let old = child(child(&root, "gone"), "old.rs");
        assert!(old.missing && !old.is_dir);
        assert_eq!(old.weight, 120 * BYTES_PER_CHANGED_LINE);
        assert_eq!(old.level, 3);
        assert_eq!(child(&root, "tiny.rs").weight, FIXED_WEIGHT, "최소 고정 넓이");
        assert!(!child(&root, "keep.rs").missing);
    }

    #[test]
    fn code_map_children_sorted_by_weight_desc() {
        let base = [entry("s.rs", Some(5)), entry("big.rs", Some(500)), entry("m/x.rs", Some(50)), entry("m/y.rs", Some(60))];
        let root = build_code_map_tree(&base, &BTreeMap::new(), CodeMapMetric::Lines);
        let names: Vec<&str> = root.children.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["big.rs", "m", "s.rs"]);
        let m: Vec<&str> = child(&root, "m").children.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(m, ["y.rs", "x.rs"]);
    }

    #[test]
    fn code_map_binary_and_submodule_get_fixed_weight() {
        let base = [entry("designs/big.png", Some(5_400_000)), entry("vendor/sub", None), entry("logo.svg", Some(9_000))];
        let mut changes = BTreeMap::new();
        // numstat 이 글자 파일이라 하면 확장자를 덮는다.
        changes.insert("logo.svg".to_string(), FileChange { binary: Some(true), ..Default::default() });
        let root = build_code_map_tree(&base, &changes, CodeMapMetric::Lines);
        let png = child(&root, "designs");
        assert_eq!(png.weight, FIXED_WEIGHT);
        assert!(png.children[0].binary);
        assert_eq!(child(&root, "vendor").weight, FIXED_WEIGHT);
        let svg = child(&root, "logo.svg");
        assert!(svg.binary);
        assert_eq!((svg.weight, svg.level), (FIXED_WEIGHT, 1), "이진 변경은 단계 1");
        assert!(has_binary_extension("a/B.PNG") && !has_binary_extension(".png") && !has_binary_extension("src/lib.rs"));
    }

    #[test]
    fn code_map_serializes_camel_case_with_every_field() {
        let root = build_code_map_tree(&[entry("a.rs", Some(3))], &BTreeMap::new(), CodeMapMetric::Touches);
        let v = serde_json::to_value(&root).unwrap();
        for key in ["name", "isDir", "weight", "added", "deleted", "touches", "changedFiles", "level", "binary", "missing", "children"] {
            assert!(v.get(key).is_some(), "{key} 없음: {v}");
            assert!(v["children"][0].get(key).is_some(), "파일 노드에 {key} 없음");
        }
        assert_eq!(serde_json::to_value(CodeMapMetric::Lines).unwrap(), "lines");
        assert_eq!(serde_json::to_value(CodeMapMetric::Touches).unwrap(), "touches");
    }
}
