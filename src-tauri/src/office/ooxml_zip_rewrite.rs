//! 저장 공용 — 고친 zip 항목만 새로 압축하고 나머지는 원본 그대로 옮긴다(xlsx 셀 · docx/pptx 글자 저장이 같이 쓴다).

use std::collections::HashMap;
use std::io::{Cursor, Write};

use zip::ZipWriter;

use super::ooxml_package::open_package;

/// 바꾼 항목만 새로 압축하고 나머지는 압축된 바이트(CRC 포함) 그대로, 원본 순서대로.
pub(super) fn rebuild_ooxml_zip(original: &[u8], replaced: &HashMap<String, Vec<u8>>, dropped: &[String]) -> Result<Vec<u8>, String> {
    let mut src = open_package(original).map_err(|e| format!("{e:?}"))?;
    let mut out = ZipWriter::new(Cursor::new(Vec::with_capacity(original.len() + 4096)));
    out.set_raw_comment(src.comment().into());
    for i in 0..src.len() {
        let name = src.name_for_index(i).ok_or_else(|| format!("zip entry {i} has no name"))?.to_string();
        if dropped.contains(&name) {
            continue;
        }
        let entry = src.by_index_raw(i).map_err(|e| format!("{name}: {e}"))?;
        match replaced.get(&name) {
            Some(body) => {
                let options = entry.options();
                drop(entry);
                out.start_file(name.as_str(), options).map_err(|e| format!("{name}: {e}"))?;
                out.write_all(body).map_err(|e| format!("{name}: {e}"))?;
            }
            None => out.raw_copy_file(entry).map_err(|e| format!("{name}: {e}"))?,
        }
    }
    Ok(out.finish().map_err(|e| e.to_string())?.into_inner())
}
