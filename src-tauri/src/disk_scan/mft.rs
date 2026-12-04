//! NTFS MFT 직독 — 볼륨 루트 스캔의 고속 경로(DOCS/disk-usage-analyzer-design.md 결정 A · §2.1-d).
//!
//! 볼륨을 읽기 전용으로 열어 $MFT 를 큰 덩어리로 순차 읽고, 레코드를 I/O 와 떨어진 순수 함수(parse_record)로
//! 풀어 walk 와 **같은 ScanResult**(arena DirNode + top_files)를 만든다. 볼륨 열기에는 관리자 권한이 필요하다 —
//! 앱이 승격돼 있지 않으면 이 앱 자신을 도우미(HELPER_FLAG)로 UAC 승격해 띄우고 결과를 임시 JSON 으로 받는다.
//! 어떤 실패든 Err(사유)로 돌려주고, 호출자(disk_scan_start)가 walk 로 폴백한다.
//!
//! 이 파일의 해석 코드는 관리자 프로세스가 디스크의 임의 바이트를 읽는 자리다 — 모든 오프셋·길이는 레코드
//! 경계 안인지 확인하고(rd_* 가 Option), 손상된 레코드는 패닉 대신 버리고 센다.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, VecDeque};
use std::os::windows::fs::{FileExt, OpenOptionsExt};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::Instant;

use serde::{Deserialize, Serialize};

use super::{aggregate, DirNode, OwnTotals, ScanResult, TopFile, NODE_CAP, TOP_FILES_CAP};
use crate::error::ErrorCode;
use crate::pc_care::elevate::{run_elevated, ElevatedProgram};

/// 도우미 명령줄: `<exe> HELPER_FLAG <드라이브 문자> <결과 파일>`.
const HELPER_FLAG: &str = "--gpv-elevated-mft-scan";
const HELPER_RESULT_PREFIX: &str = "gpv-mft-scan-";

const ROOT_FRN: u64 = 5;
/// FRN 0~15 는 NTFS 메타파일($MFT·$LogFile·$Bitmap…) — walk 가 보지 못하는 것들이라 뺀다(루트 5 는 예외).
const FIRST_USER_FRN: u64 = 16;
/// 파일 참조의 하위 48비트가 레코드 번호, 상위 16비트는 재사용 순번.
const FRN_MASK: u64 = 0x0000_FFFF_FFFF_FFFF;
/// update sequence 는 물리 섹터 크기와 무관하게 512바이트 구간마다 하나다.
const USA_STRIDE: usize = 512;
/// 순차 읽기 덩어리 — 클러스터·섹터 크기의 배수(2의 거듭제곱)라 오프셋·길이 정렬이 저절로 맞는다.
const READ_CHUNK: u64 = 4 << 20;

const ATTR_STANDARD_INFORMATION: u32 = 0x10;
const ATTR_ATTRIBUTE_LIST: u32 = 0x20;
const ATTR_FILE_NAME: u32 = 0x30;
const ATTR_DATA: u32 = 0x80;
const ATTR_REPARSE_POINT: u32 = 0xC0;
const ATTR_END: u32 = 0xFFFF_FFFF;
const NAMESPACE_DOS: u8 = 2;
const WOF_STREAM: &str = "WofCompressedData";

/// 이번 앱 실행에서 사용자가 UAC 를 거절했다 — 다시 묻지 않고 곧장 walk 로 간다.
static UAC_DECLINED: AtomicBool = AtomicBool::new(false);

// ── 순수 해석 ──

fn rd_u16(b: &[u8], o: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(o..o.checked_add(2)?)?.try_into().ok()?))
}

fn rd_u32(b: &[u8], o: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(o..o.checked_add(4)?)?.try_into().ok()?))
}

fn rd_u64(b: &[u8], o: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(o..o.checked_add(8)?)?.try_into().ok()?))
}

fn filetime_ms(t: u64) -> Option<i64> {
    use windows_sys::Win32::Foundation::FILETIME;
    super::win_enum::filetime_ms(&FILETIME { dwLowDateTime: t as u32, dwHighDateTime: (t >> 32) as u32 })
}

/// update sequence(fixup) 적용 — 512바이트 구간마다 끝 2바이트가 USN 과 같아야 하고, 원래 값으로 되돌린다.
/// 하나라도 어긋나면(찢긴 쓰기·손상) None 이고 레코드는 건드리지 않는다.
fn apply_fixup(rec: &mut [u8]) -> Option<()> {
    let ofs = rd_u16(rec, 4)? as usize;
    let count = rd_u16(rec, 6)? as usize;
    // 배열(USN + 구간마다 1개)은 첫 구간의 꼬리보다 앞에 있어야 한다 — 겹치면 되돌리는 도중 배열이 바뀐다.
    if count < 2 || (count - 1) * USA_STRIDE != rec.len() || ofs + count * 2 > USA_STRIDE - 2 {
        return None;
    }
    let usn = rd_u16(rec, ofs)?;
    for i in 1..count {
        if rd_u16(rec, i * USA_STRIDE - 2)? != usn {
            return None;
        }
    }
    for i in 1..count {
        let fix = rd_u16(rec, ofs + 2 * i)?;
        rec[i * USA_STRIDE - 2..i * USA_STRIDE].copy_from_slice(&fix.to_le_bytes());
    }
    Some(())
}

/// 레코드 하나에서 뽑은 것.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Record {
    /// 확장 레코드면 base 레코드 번호, base 면 0.
    pub base: u64,
    pub is_dir: bool,
    /// 첫(DOS 전용이 아닌) $FILE_NAME 의 부모 레코드 번호 · 이름.
    pub parent: u64,
    pub name: Option<String>,
    pub modified: Option<i64>,
    /// 이름 없는 $DATA(시작 VCN 0)의 (논리 크기, 할당 크기).
    pub data: Option<(u64, u64)>,
    /// WOF 압축 스트림(WofCompressedData)의 할당 크기 — 있으면 data 의 할당 크기를 대신한다.
    pub wof_alloc: Option<u64>,
    /// $ATTRIBUTE_LIST 가 있다 — 크기가 확장 레코드에 있을 수 있다.
    pub has_attr_list: bool,
    /// symlink·정션(name-surrogate reparse) — walk 처럼 계상도 재귀도 하지 않는다.
    pub surrogate: bool,
}

#[derive(Debug, PartialEq)]
pub(super) enum Parsed {
    /// 쓰이지 않는 레코드(서명 없음 · in-use 아님).
    Skip,
    /// fixup 불일치 · 경계 밖 오프셋 · 길이 0 속성 등 — 버리고 센다.
    Bad,
    Rec(Record),
}

/// 속성 이름(attr[9] UTF-16 단위, 오프셋 0x0A). 경계 밖이면 None.
fn attr_name(attr: &[u8]) -> Option<String> {
    let chars = *attr.get(9)? as usize;
    let off = rd_u16(attr, 0x0A)? as usize;
    let raw = attr.get(off..off.checked_add(chars * 2)?)?;
    let units: Vec<u16> = raw.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    Some(String::from_utf16_lossy(&units))
}

/// resident 속성의 값 부분.
fn resident_value(attr: &[u8]) -> Option<&[u8]> {
    let len = rd_u32(attr, 0x10)? as usize;
    let off = rd_u16(attr, 0x14)? as usize;
    attr.get(off..off.checked_add(len)?)
}

/// 레코드 하나 해석(제자리 fixup). I/O 없음 — 테스트는 합성 바이트로 이 함수를 직접 찌른다.
pub(super) fn parse_record(rec: &mut [u8]) -> Parsed {
    if rec.get(0..4) != Some(b"FILE".as_slice()) {
        return Parsed::Skip;
    }
    if apply_fixup(rec).is_none() {
        return Parsed::Bad;
    }
    match rd_u16(rec, 0x16) {
        Some(flags) if flags & 0x1 == 0 => return Parsed::Skip,
        Some(_) => {}
        None => return Parsed::Bad,
    }
    parse_attributes(rec).map_or(Parsed::Bad, Parsed::Rec)
}

fn parse_attributes(rec: &[u8]) -> Option<Record> {
    let flags = rd_u16(rec, 0x16)?;
    let used = (rd_u32(rec, 0x18)? as usize).min(rec.len());
    let rec = &rec[..used];
    let mut r = Record {
        base: rd_u64(rec, 0x20)? & FRN_MASK,
        is_dir: flags & 0x2 != 0,
        ..Record::default()
    };
    let mut off = rd_u16(rec, 0x14)? as usize;
    loop {
        let ty = rd_u32(rec, off)?;
        if ty == ATTR_END {
            break;
        }
        let len = rd_u32(rec, off + 4)? as usize;
        // 길이 0(무한 루프)·헤더보다 짧음·레코드 밖 — 손상.
        if len < 0x18 {
            return None;
        }
        let attr = rec.get(off..off.checked_add(len)?)?;
        off += len;
        let non_resident = *attr.get(8)? != 0;
        let unnamed = *attr.get(9)? == 0;
        match ty {
            ATTR_STANDARD_INFORMATION if !non_resident => {
                r.modified = filetime_ms(rd_u64(resident_value(attr)?, 0x08)?);
            }
            ATTR_ATTRIBUTE_LIST => r.has_attr_list = true,
            ATTR_FILE_NAME if !non_resident => {
                let v = resident_value(attr)?;
                let chars = *v.get(0x40)? as usize;
                let ns = *v.get(0x41)?;
                let raw = v.get(0x42..0x42 + chars * 2)?;
                // 하드링크로 이름이 여럿이면 첫 이름 하나만 — 같은 파일을 두 번 세지 않는다.
                if ns != NAMESPACE_DOS && r.name.is_none() {
                    let units: Vec<u16> = raw.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
                    r.parent = rd_u64(v, 0)? & FRN_MASK;
                    r.name = Some(String::from_utf16_lossy(&units));
                }
            }
            // 이름 있는 $DATA(ADS)는 walk 가 세지 않으니 같이 뺀다.
            ATTR_DATA if unnamed => {
                if non_resident {
                    // 조각난 $DATA 의 뒷부분(시작 VCN ≠ 0)에는 크기 필드가 유효하지 않다.
                    if rd_u64(attr, 0x10)? != 0 {
                        continue;
                    }
                    let aflags = rd_u16(attr, 0x0C)?;
                    let allocated = rd_u64(attr, 0x28)?;
                    let real = rd_u64(attr, 0x30)?;
                    // walk 와 같은 규약(삭제가 빼는 값도 이것) — 압축(0x00FF)·스파스(0x8000)면 compressed size
                    // (GetCompressedFileSizeW 와 같은 값), 그 외는 논리 크기(클러스터 반올림 미반영).
                    let alloc = if aflags & (0x00FF | 0x8000) != 0 {
                        rd_u64(attr, 0x40).unwrap_or(allocated)
                    } else {
                        real
                    };
                    r.data = Some((real, alloc));
                } else {
                    let len = resident_value(attr)?.len() as u64;
                    r.data = Some((len, len));
                }
            }
            // WOF 압축(CompactOS · compact /exe) — 이름 없는 $DATA 는 스파스 껍데기라 할당이 0 근처이고,
            // 실제 데이터는 이 이름 있는 스트림에 있다. GetCompressedFileSizeW 도 이 크기를 돌려준다.
            ATTR_DATA if attr_name(attr)? == WOF_STREAM => {
                if non_resident {
                    if rd_u64(attr, 0x10)? == 0 {
                        r.wof_alloc = Some(rd_u64(attr, 0x28)?);
                    }
                } else {
                    r.wof_alloc = Some(resident_value(attr)?.len() as u64);
                }
            }
            ATTR_REPARSE_POINT if !non_resident => {
                r.surrogate = rd_u32(resident_value(attr)?, 0)? & 0x2000_0000 != 0;
            }
            _ => {}
        }
    }
    Some(r)
}

/// 런리스트 디코드 — (LCN, 클러스터 수). LCN 은 앞 런 기준 부호 있는 델타이고, 오프셋 필드가 없으면 스파스(None).
pub(super) fn decode_runlist(b: &[u8]) -> Option<Vec<(Option<i64>, u64)>> {
    let mut out = Vec::new();
    let mut i = 0usize;
    let mut lcn: i64 = 0;
    loop {
        let h = *b.get(i)?;
        if h == 0 {
            return Some(out);
        }
        let (len_size, off_size) = ((h & 0x0F) as usize, (h >> 4) as usize);
        if len_size == 0 || len_size > 8 || off_size > 8 {
            return None;
        }
        let len_bytes = b.get(i + 1..i + 1 + len_size)?;
        let len = len_bytes.iter().rev().fold(0u64, |acc, &x| (acc << 8) | x as u64);
        let run = if off_size == 0 {
            None
        } else {
            let ob = b.get(i + 1 + len_size..i + 1 + len_size + off_size)?;
            // 맨 윗바이트의 부호를 펼친다.
            let mut d: i64 = if ob[off_size - 1] & 0x80 != 0 { -1 } else { 0 };
            for &x in ob.iter().rev() {
                d = (d << 8) | x as i64;
            }
            lcn = lcn.checked_add(d)?;
            Some(lcn)
        };
        out.push((run, len));
        i += 1 + len_size + off_size;
    }
}

type Run = (Option<i64>, u64);

/// fixup 을 마친 레코드의 속성들(사용 길이 안). 경계가 어긋나면 Err.
fn record_attrs<'a>(rec: &'a [u8], what: &str) -> Result<Vec<&'a [u8]>, String> {
    let used = (rd_u32(rec, 0x18).unwrap_or(0) as usize).min(rec.len());
    let rec = &rec[..used];
    let mut off = rd_u16(rec, 0x14).ok_or_else(|| format!("{what} 헤더 손상"))? as usize; // i18n-ok: 로그 전용
    let mut out = Vec::new();
    loop {
        let ty = rd_u32(rec, off).ok_or_else(|| format!("{what} 속성 경계 밖"))?; // i18n-ok: 로그 전용
        if ty == ATTR_END {
            return Ok(out);
        }
        let len = rd_u32(rec, off + 4).unwrap_or(0) as usize;
        let attr = rec.get(off..off + len).filter(|_| len >= 0x18).ok_or_else(|| format!("{what} 속성 손상"))?; // i18n-ok: 로그 전용
        out.push(attr);
        off += len;
    }
}

/// 이름 없는 non-resident $DATA 조각이면 (시작 VCN, 런).
fn unnamed_data_extent(attr: &[u8]) -> Result<Option<(u64, Vec<Run>)>, String> {
    if rd_u32(attr, 0).ok_or("$MFT 속성 손상")? != ATTR_DATA || attr[8] == 0 || attr[9] != 0 { // i18n-ok: 로그 전용
        return Ok(None);
    }
    let vcn = rd_u64(attr, 0x10).ok_or("$MFT $DATA 손상")?; // i18n-ok: 로그 전용
    let runs_at = rd_u16(attr, 0x20).unwrap_or(0) as usize;
    let runs = attr.get(runs_at..).and_then(decode_runlist).ok_or("$MFT 런리스트 손상")?; // i18n-ok: 로그 전용
    Ok(Some((vcn, runs)))
}

/// MFT 안의 바이트 오프셋 → 디스크 바이트 오프셋(VCN 0 부터 이어진 런 기준).
fn mft_offset_to_disk(runs: &[Run], cluster: u64, off: u64) -> Option<u64> {
    let want = off / cluster;
    let mut first = 0u64;
    for &(lcn, n) in runs {
        if want < first.checked_add(n)? {
            let lcn = u64::try_from(lcn?).ok()?;
            return lcn.checked_add(want - first)?.checked_mul(cluster)?.checked_add(off % cluster);
        }
        first = first.checked_add(n)?;
    }
    None
}

/// 시작 VCN 순으로 이어지는 앞부분만 이은 런 — 빈 VCN 이 나오면 거기서 멈춘다.
fn contiguous_runs(extents: &[(u64, Vec<Run>)]) -> Vec<Run> {
    let mut out = Vec::new();
    let mut next = 0u64;
    for (vcn, runs) in extents {
        if *vcn != next {
            break;
        }
        for &r in runs {
            next = next.saturating_add(r.1);
            out.push(r);
        }
    }
    out
}

/// 레코드 0($MFT)에서 MFT 자체의 런리스트와 논리 크기를 꺼낸다. MFT 가 많이 조각나면 런리스트가 $ATTRIBUTE_LIST
/// 로 확장 레코드들에 흩어진다 — 큰 볼륨에서 흔하다(2026-12-04 사용자 C: 843GB 실측에서 첫 MFT 시도가 이 이유로
/// 폴백했다). 그때는 목록의 $DATA 항목이 가리키는 확장 레코드를 `read_disk(디스크 바이트 오프셋, 버퍼)` 로 읽어
/// 조각을 시작 VCN 순으로 잇는다. 확장 레코드는 이미 이어진 앞쪽 런 안에 있어야 찾을 수 있다(없으면 Err → walk).
fn mft_runs(
    rec0: &mut [u8],
    cluster: u64,
    read_disk: &mut dyn FnMut(u64, &mut [u8]) -> Result<(), String>,
) -> Result<(Vec<Run>, u64), String> {
    if rec0.get(0..4) != Some(b"FILE".as_slice()) || apply_fixup(rec0).is_none() {
        return Err("$MFT 레코드 서명·fixup 불일치".into()); // i18n-ok: 폴백 사유 로그 전용
    }
    let rec_size = rec0.len() as u64;
    let mut extents: Vec<(u64, Vec<Run>)> = Vec::new();
    let mut size = None;
    let mut list: Option<Vec<u8>> = None;
    for attr in record_attrs(rec0, "$MFT")? {
        if let Some((vcn, runs)) = unnamed_data_extent(attr)? {
            if vcn == 0 {
                size = Some(rd_u64(attr, 0x30).ok_or("$MFT 크기 없음")?); // i18n-ok: 로그 전용
            }
            extents.push((vcn, runs));
        } else if rd_u32(attr, 0) == Some(ATTR_ATTRIBUTE_LIST) {
            list = Some(read_attr_value(attr, cluster, read_disk)?);
        }
    }
    let size = size.ok_or("$MFT 의 VCN 0 $DATA 없음")?; // i18n-ok: 로그 전용

    if let Some(list) = list {
        let mut wanted: Vec<(u64, u64)> = attr_list_entries(&list)?
            .into_iter()
            .filter(|&(ty, named, _, frn)| ty == ATTR_DATA && !named && frn != 0)
            .map(|(_, _, vcn, frn)| (vcn, frn))
            .collect();
        wanted.sort_unstable();
        for (vcn, frn) in wanted {
            if extents.iter().any(|(v, _)| *v == vcn) {
                continue;
            }
            extents.sort_by_key(|(v, _)| *v);
            let known = contiguous_runs(&extents);
            let mut rec = vec![0u8; rec_size as usize];
            // 클러스터가 레코드보다 작으면 레코드 한 장이 서로 다른 런에 걸칠 수 있다 — 클러스터 단위로 옮긴다.
            let piece = cluster.min(rec_size) as usize;
            for (i, chunk) in rec.chunks_mut(piece).enumerate() {
                let mft_off = frn
                    .checked_mul(rec_size)
                    .and_then(|o| o.checked_add((i * piece) as u64))
                    .ok_or("$MFT 확장 레코드 위치 overflow")?; // i18n-ok: 로그 전용
                let disk = mft_offset_to_disk(&known, cluster, mft_off)
                    .ok_or_else(|| format!("$MFT 확장 레코드 {frn} 이 아직 모르는 VCN 에 있다"))?; // i18n-ok: 로그 전용
                read_disk(disk, chunk)?;
            }
            if rec.get(0..4) != Some(b"FILE".as_slice()) || apply_fixup(&mut rec).is_none() {
                return Err(format!("$MFT 확장 레코드 {frn} 서명·fixup 불일치")); // i18n-ok: 로그 전용
            }
            let base = rd_u64(&rec, 0x20).unwrap_or(0);
            if base == 0 || base & FRN_MASK != 0 {
                return Err(format!("$MFT 확장 레코드 {frn} 의 base 가 $MFT 가 아니다")); // i18n-ok: 로그 전용
            }
            let found = record_attrs(&rec, "$MFT 확장")? // i18n-ok: 로그 전용
                .into_iter()
                .map(unnamed_data_extent)
                .collect::<Result<Vec<_>, _>>()?
                .into_iter()
                .flatten()
                .find(|(v, _)| *v == vcn)
                .ok_or_else(|| format!("$MFT 확장 레코드 {frn} 에 VCN {vcn} $DATA 없음"))?; // i18n-ok: 로그 전용
            extents.push(found);
        }
    }

    extents.sort_by_key(|(v, _)| *v);
    let runs = contiguous_runs(&extents);
    let joined: u64 = extents.iter().map(|(_, r)| r.len() as u64).sum();
    if runs.len() as u64 != joined {
        return Err("$MFT 런 조각 사이에 빈 VCN".into()); // i18n-ok: 로그 전용
    }
    Ok((runs, size))
}

/// 속성 값 — resident 면 레코드 안 바이트, non-resident 면 디스크에서 읽어 논리 크기로 자른다.
fn read_attr_value(
    attr: &[u8],
    cluster: u64,
    read_disk: &mut dyn FnMut(u64, &mut [u8]) -> Result<(), String>,
) -> Result<Vec<u8>, String> {
    if attr[8] == 0 {
        let at = rd_u16(attr, 0x14).ok_or("$ATTRIBUTE_LIST 손상")? as usize; // i18n-ok: 로그 전용
        let len = rd_u32(attr, 0x10).ok_or("$ATTRIBUTE_LIST 손상")? as usize; // i18n-ok: 로그 전용
        return attr.get(at..at.saturating_add(len)).map(<[u8]>::to_vec).ok_or_else(|| "$ATTRIBUTE_LIST 값 경계 밖".into()); // i18n-ok: 로그 전용
    }
    let size = rd_u64(attr, 0x30).ok_or("$ATTRIBUTE_LIST 크기 없음")?; // i18n-ok: 로그 전용
    // 디스크의 임의 값으로 큰 메모리를 잡지 않게 — 실제 목록은 수십 KB 다.
    if size > 16 << 20 {
        return Err(format!("$ATTRIBUTE_LIST 크기 이상 {size}")); // i18n-ok: 로그 전용
    }
    let runs_at = rd_u16(attr, 0x20).unwrap_or(0) as usize;
    let runs = attr.get(runs_at..).and_then(decode_runlist).ok_or("$ATTRIBUTE_LIST 런리스트 손상")?; // i18n-ok: 로그 전용
    let mut out = Vec::new();
    for (lcn, n) in runs {
        if out.len() as u64 >= size {
            break;
        }
        let lcn = lcn.and_then(|l| u64::try_from(l).ok()).ok_or("$ATTRIBUTE_LIST 스파스·음수 LCN")?; // i18n-ok: 로그 전용
        let bytes = n.checked_mul(cluster).filter(|&b| b <= 16 << 20).ok_or("$ATTRIBUTE_LIST 런 크기 이상")?; // i18n-ok: 로그 전용
        let start = out.len();
        out.resize(start + bytes as usize, 0);
        read_disk(lcn.checked_mul(cluster).ok_or("$ATTRIBUTE_LIST 위치 overflow")?, &mut out[start..])?; // i18n-ok: 로그 전용
    }
    if (out.len() as u64) < size {
        return Err("$ATTRIBUTE_LIST 런이 크기보다 짧음".into()); // i18n-ok: 로그 전용
    }
    out.truncate(size as usize);
    Ok(out)
}

/// $ATTRIBUTE_LIST 항목들 — (속성 종류, 이름 있음, 시작 VCN, 담긴 레코드 번호).
fn attr_list_entries(list: &[u8]) -> Result<Vec<(u32, bool, u64, u64)>, String> {
    let mut out = Vec::new();
    let mut i = 0usize;
    while i + 0x1A <= list.len() {
        let ty = rd_u32(list, i).ok_or("$ATTRIBUTE_LIST 항목 손상")?; // i18n-ok: 로그 전용
        let len = rd_u16(list, i + 4).ok_or("$ATTRIBUTE_LIST 항목 손상")? as usize; // i18n-ok: 로그 전용
        if ty == ATTR_END || len == 0 {
            break;
        }
        if len < 0x1A {
            return Err("$ATTRIBUTE_LIST 항목 길이 이상".into()); // i18n-ok: 로그 전용
        }
        let named = list[i + 6] != 0;
        let vcn = rd_u64(list, i + 8).ok_or("$ATTRIBUTE_LIST 항목 손상")?; // i18n-ok: 로그 전용
        let frn = rd_u64(list, i + 0x10).ok_or("$ATTRIBUTE_LIST 항목 손상")? & FRN_MASK; // i18n-ok: 로그 전용
        out.push((ty, named, vcn, frn));
        i += len;
    }
    Ok(out)
}

// ── 레코드 → 트리 ──

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub(super) struct MftStats {
    pub records: u64,
    /// fixup 불일치 · 손상으로 버린 레코드.
    pub bad: u64,
    /// 부모가 폴더 표에 없어 버린 폴더·파일(메타 폴더 $Extend 아래 등).
    pub orphans: u64,
    /// 볼륨 열기부터 트리 완성까지 — 도우미는 로거가 없어 앱이 이 값으로 로그를 남긴다(UAC 대기 시간은 빠진다).
    #[serde(default)]
    pub read_ms: u64,
}

struct DirRec {
    parent: u64,
    name: String,
    modified: Option<i64>,
}

/// $ATTRIBUTE_LIST 가 있는 base 레코드 — 이름·크기가 확장 레코드에 있을 수 있어 finish 에서 합친다.
struct Deferred {
    is_dir: bool,
    parent: u64,
    name: Option<String>,
    modified: Option<i64>,
    data: Option<(u64, u64)>,
    wof_alloc: Option<u64>,
}

/// WOF 압축 파일이면 할당 크기만 WofCompressedData 스트림 크기로 바꾼다.
fn with_wof(data: Option<(u64, u64)>, wof_alloc: Option<u64>) -> Option<(u64, u64)> {
    match wof_alloc {
        Some(w) => Some((data.map_or(0, |d| d.0), w)),
        None => data,
    }
}

/// (크기, 부모 FRN, 이름, 수정 ms) — 경로는 트리가 선 뒤에 조립한다.
type MftTopHeap = BinaryHeap<Reverse<(u64, u64, String, i64)>>;

#[derive(Default)]
struct Collector {
    dirs: HashMap<u64, DirRec>,
    /// 부모 폴더 FRN → 직속 파일 합.
    own: HashMap<u64, OwnTotals>,
    top: MftTopHeap,
    deferred: HashMap<u64, Deferred>,
    /// base FRN → 확장 레코드에서 찾은 이름 없는 $DATA(VCN 0).
    ext_data: HashMap<u64, (u64, u64)>,
    /// base FRN → 확장 레코드에서 찾은 WofCompressedData 할당 크기.
    ext_wof: HashMap<u64, u64>,
    /// base FRN → 확장 레코드에서 찾은 첫 non-DOS 이름의 (부모, 이름). 하드링크가 많은 파일(pnpm 스토어 등)은
    /// $FILE_NAME 이 전부 확장 레코드로 밀려난다 — 폴더면 이게 없을 때 하위 트리 전체가 고아가 된다.
    ext_name: HashMap<u64, (u64, String)>,
    stats: MftStats,
}

impl Collector {
    fn add(&mut self, frn: u64, parsed: Parsed) {
        self.stats.records += 1;
        let r = match parsed {
            Parsed::Skip => return,
            Parsed::Bad => {
                self.stats.bad += 1;
                return;
            }
            Parsed::Rec(r) => r,
        };
        if r.base != 0 {
            if let Some(d) = r.data {
                self.ext_data.insert(r.base, d);
            }
            if let Some(w) = r.wof_alloc {
                self.ext_wof.insert(r.base, w);
            }
            if let Some(n) = r.name {
                self.ext_name.entry(r.base).or_insert((r.parent, n));
            }
            return;
        }
        if (frn < FIRST_USER_FRN && frn != ROOT_FRN) || r.surrogate {
            return;
        }
        if r.has_attr_list {
            self.deferred.insert(
                frn,
                Deferred {
                    is_dir: r.is_dir,
                    parent: r.parent,
                    name: r.name,
                    modified: r.modified,
                    data: r.data,
                    wof_alloc: r.wof_alloc,
                },
            );
            return;
        }
        let Some(name) = r.name else {
            self.stats.orphans += 1;
            return;
        };
        if r.is_dir {
            self.dirs.insert(frn, DirRec { parent: r.parent, name, modified: r.modified });
        } else {
            self.add_file(r.parent, name, with_wof(r.data, r.wof_alloc), r.modified);
        }
    }

    fn add_file(&mut self, parent: u64, name: String, data: Option<(u64, u64)>, modified: Option<i64>) {
        // 메타 폴더($Extend 등) 아래 — 이름도 없는 고아처럼 버린다(walk 가 볼 수 없다).
        if parent < FIRST_USER_FRN && parent != ROOT_FRN {
            self.stats.orphans += 1;
            return;
        }
        let (bytes, alloc) = data.unwrap_or((0, 0));
        let o = self.own.entry(parent).or_default();
        o.bytes = o.bytes.saturating_add(bytes);
        o.alloc = o.alloc.saturating_add(alloc);
        o.files += 1;
        let floor = self.top.peek().map(|Reverse((b, ..))| *b);
        if self.top.len() < TOP_FILES_CAP || floor.is_some_and(|f| bytes > f) {
            self.top.push(Reverse((bytes, parent, name, modified.unwrap_or(0))));
            if self.top.len() > TOP_FILES_CAP {
                self.top.pop();
            }
        }
    }

    /// arena 구성 — BFS 라 자식 인덱스가 항상 부모보다 뒤다(aggregate 의 역순 1패스 불변식).
    fn finish(mut self, root: &Path) -> Result<MftOutput, String> {
        // 루트 조회 · BFS 보다 먼저 — 이름이 확장 레코드에만 있던 폴더(루트 포함)가 여기서 폴더 표에 들어간다.
        for (frn, f) in std::mem::take(&mut self.deferred) {
            let named = f.name.map(|n| (f.parent, n)).or_else(|| self.ext_name.remove(&frn));
            let Some((parent, name)) = named else {
                self.stats.orphans += 1;
                continue;
            };
            if f.is_dir {
                self.dirs.insert(frn, DirRec { parent, name, modified: f.modified });
            } else {
                let data = f.data.or_else(|| self.ext_data.get(&frn).copied());
                let wof = f.wof_alloc.or_else(|| self.ext_wof.get(&frn).copied());
                self.add_file(parent, name, with_wof(data, wof), f.modified);
            }
        }
        let root_modified = self.dirs.get(&ROOT_FRN).ok_or("루트 폴더(FRN 5) 레코드 없음")?.modified; // i18n-ok: 로그 전용
        let mut kids: HashMap<u64, Vec<u64>> = HashMap::new();
        for (&frn, d) in &self.dirs {
            if frn != ROOT_FRN {
                kids.entry(d.parent).or_default().push(frn);
            }
        }
        let mut nodes = vec![DirNode {
            name: root.display().to_string(),
            parent: 0,
            bytes: 0,
            alloc: 0,
            files: 0,
            dirs: 0,
            modified: root_modified,
            children: Vec::new(),
        }];
        let mut idx_of: HashMap<u64, u32> = HashMap::from([(ROOT_FRN, 0)]);
        let mut queue = VecDeque::from([(ROOT_FRN, 0u32)]);
        while let Some((frn, idx)) = queue.pop_front() {
            // remove — 폴더마다 부모가 하나라 각 목록은 한 번만 소비되고, 순환은 루트에서 닿지 않아 버려진다.
            for child in kids.remove(&frn).unwrap_or_default() {
                if nodes.len() >= NODE_CAP {
                    return Err(crate::i18n::text_files::disk_scan_node_cap_exceeded(NODE_CAP));
                }
                let Some(d) = self.dirs.remove(&child) else { continue };
                let ci = nodes.len() as u32;
                nodes.push(DirNode {
                    name: d.name,
                    parent: idx,
                    bytes: 0,
                    alloc: 0,
                    files: 0,
                    dirs: 0,
                    modified: d.modified,
                    children: Vec::new(),
                });
                nodes[idx as usize].children.push(ci);
                idx_of.insert(child, ci);
                queue.push_back((child, ci));
            }
        }
        self.stats.orphans += kids.values().map(|v| v.len() as u64).sum::<u64>();
        for (parent, o) in &self.own {
            match idx_of.get(parent) {
                Some(&i) => {
                    let n = &mut nodes[i as usize];
                    n.bytes = o.bytes;
                    n.alloc = o.alloc;
                    n.files = o.files;
                }
                None => self.stats.orphans += o.files,
            }
        }
        for n in nodes.iter_mut() {
            n.dirs = n.children.len() as u64;
        }
        aggregate(&mut nodes);

        let mut top_files: Vec<TopFile> = self
            .top
            .into_iter()
            .filter_map(|Reverse((bytes, parent, name, modified))| {
                let path = node_path(&nodes, *idx_of.get(&parent)? as usize, root).join(name);
                Some(TopFile { path: path.display().to_string(), bytes, modified: (modified != 0).then_some(modified) })
            })
            .collect();
        top_files.sort_by(|a, b| b.bytes.cmp(&a.bytes));
        Ok(MftOutput { nodes, top_files, stats: self.stats })
    }
}

fn node_path(nodes: &[DirNode], mut idx: usize, root: &Path) -> PathBuf {
    let mut names = Vec::new();
    while idx != 0 {
        names.push(nodes[idx].name.as_str());
        idx = nodes[idx].parent as usize;
    }
    let mut p = root.to_path_buf();
    p.extend(names.iter().rev());
    p
}

/// 도우미 → 앱 전달 형식(임시 JSON).
#[derive(Serialize, Deserialize)]
pub(super) struct MftOutput {
    pub nodes: Vec<DirNode>,
    pub top_files: Vec<TopFile>,
    pub stats: MftStats,
}

/// 받은 arena 가 disk_children·delete 가 인덱싱해도 패닉하지 않는 모양인지 — 결과 파일은 같은 사용자가 바꿀 수 있다.
fn arena_is_sane(nodes: &[DirNode]) -> bool {
    !nodes.is_empty()
        && nodes.iter().enumerate().all(|(i, n)| {
            (i == 0 || (n.parent as usize) < i)
                && n.children.iter().all(|&c| (c as usize) > i && (c as usize) < nodes.len() && nodes[c as usize].parent as usize == i)
        })
}

// ── 볼륨 I/O ──

pub(super) enum MftError {
    /// 볼륨을 열 권한이 없다 — 도우미로 승격해 다시 해 볼 일.
    NeedElevation,
    Failed(String),
}

fn read_exact_at(f: &std::fs::File, mut buf: &mut [u8], mut off: u64) -> std::io::Result<()> {
    while !buf.is_empty() {
        let n = f.seek_read(buf, off)?;
        if n == 0 {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        buf = &mut buf[n..];
        off += n as u64;
    }
    Ok(())
}

/// `X:` 볼륨의 MFT 를 읽어 트리를 만든다(이 프로세스 안에서). 볼륨은 읽기 전용으로만 연다.
fn scan_volume(letter: char, cancel: &AtomicBool) -> Result<MftOutput, MftError> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE};
    use windows_sys::Win32::System::Ioctl::{FSCTL_GET_NTFS_VOLUME_DATA, NTFS_VOLUME_DATA_BUFFER};
    use windows_sys::Win32::System::IO::DeviceIoControl;

    let fail = |what: &str, e: &dyn std::fmt::Display| MftError::Failed(format!("{letter}: {what}: {e}"));
    let started = Instant::now();
    let vol = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .open(format!(r"\\.\{letter}:"))
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::PermissionDenied => MftError::NeedElevation,
            _ => fail("볼륨 열기", &e), // i18n-ok: 로그 전용
        })?;

    // SAFETY: 출력 버퍼는 NTFS_VOLUME_DATA_BUFFER 크기 그대로이고 호출 동안 산다. 핸들은 vol 이 쥐고 있다.
    let mut vd: NTFS_VOLUME_DATA_BUFFER = unsafe { std::mem::zeroed() };
    let mut got = 0u32;
    let ok = unsafe {
        DeviceIoControl(
            vol.as_raw_handle(),
            FSCTL_GET_NTFS_VOLUME_DATA,
            std::ptr::null(),
            0,
            &mut vd as *mut _ as *mut _,
            std::mem::size_of::<NTFS_VOLUME_DATA_BUFFER>() as u32,
            &mut got,
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        return Err(fail("FSCTL_GET_NTFS_VOLUME_DATA", &std::io::Error::last_os_error()));
    }
    let rec_size = vd.BytesPerFileRecordSegment as usize;
    let cluster = vd.BytesPerCluster as u64;
    let sector = vd.BytesPerSector as usize;
    let pow2 = |x: u64| x != 0 && x & (x - 1) == 0;
    if !pow2(rec_size as u64) || rec_size < USA_STRIDE || !pow2(cluster) || !pow2(sector as u64) || vd.MftStartLcn < 0 {
        return Err(fail("볼륨 기하 정보 이상", &format!("rec={rec_size} cluster={cluster} sector={sector}"))); // i18n-ok: 로그 전용
    }

    // 레코드 0 — 섹터 정렬된 길이로 읽고 앞 rec_size 만 쓴다.
    let mut head = vec![0u8; rec_size.max(sector)];
    let mft_at = (vd.MftStartLcn as u64).checked_mul(cluster).ok_or_else(|| fail("MFT 위치", &"overflow"))?; // i18n-ok: 로그 전용
    read_exact_at(&vol, &mut head, mft_at).map_err(|e| fail("$MFT 레코드 읽기", &e))?; // i18n-ok: 로그 전용
    // 원시 볼륨 읽기는 오프셋·길이가 섹터 정렬이어야 한다 — 감싸 읽고 필요한 부분만 옮긴다.
    let mut read_disk = |off: u64, buf: &mut [u8]| -> Result<(), String> {
        let s = sector as u64;
        let start = off / s * s;
        let end = off.checked_add(buf.len() as u64).ok_or("overflow")?.div_ceil(s) * s;
        let mut tmp = vec![0u8; (end - start) as usize];
        read_exact_at(&vol, &mut tmp, start).map_err(|e| format!("{letter}: $MFT 확장 읽기 {off}: {e}"))?; // i18n-ok: 로그 전용
        let o = (off - start) as usize;
        buf.copy_from_slice(&tmp[o..o + buf.len()]);
        Ok(())
    };
    let (runs, mft_size) = mft_runs(&mut head[..rec_size], cluster, &mut read_disk).map_err(MftError::Failed)?;
    let valid = (vd.MftValidDataLength.max(0) as u64).min(mft_size);
    let total = valid / rec_size as u64;

    let mut col = Collector::default();
    let mut carry: Vec<u8> = Vec::with_capacity(READ_CHUNK as usize + rec_size);
    let mut frn = 0u64;
    'runs: for (lcn, clusters) in runs {
        let lcn = lcn.filter(|&l| l >= 0).ok_or_else(|| fail("MFT 런", &"스파스·음수 LCN"))?; // i18n-ok: 로그 전용
        let mut off = (lcn as u64).checked_mul(cluster).ok_or_else(|| fail("MFT 런", &"overflow"))?; // i18n-ok: 로그 전용
        let mut left = clusters.checked_mul(cluster).ok_or_else(|| fail("MFT 런", &"overflow"))?; // i18n-ok: 로그 전용
        while left > 0 {
            if frn >= total {
                break 'runs;
            }
            if cancel.load(Ordering::Relaxed) {
                return Err(MftError::Failed("cancelled".into()));
            }
            let n = left.min(READ_CHUNK);
            let start = carry.len();
            carry.resize(start + n as usize, 0);
            read_exact_at(&vol, &mut carry[start..], off).map_err(|e| fail("MFT 읽기", &e))?; // i18n-ok: 로그 전용
            off += n;
            left -= n;
            // 클러스터가 레코드보다 작으면 레코드가 런 경계에 걸칠 수 있다 — 남는 조각은 다음 덩어리 앞에 붙는다.
            let whole = carry.len() / rec_size * rec_size;
            for r in carry[..whole].chunks_exact_mut(rec_size) {
                if frn >= total {
                    break;
                }
                col.add(frn, parse_record(r));
                frn += 1;
            }
            carry.drain(..whole);
        }
    }
    // 런이 유효 길이를 다 덮지 못했다 — 뒤쪽 레코드가 통째로 빠진 트리를 내놓느니 walk 로 간다.
    if frn < total {
        return Err(fail("MFT 런이 유효 길이보다 짧음", &format!("{frn}/{total}"))); // i18n-ok: 로그 전용
    }
    let root = PathBuf::from(format!("{letter}:\\"));
    let mut out = col.finish(&root).map_err(MftError::Failed)?;
    out.stats.read_ms = started.elapsed().as_millis() as u64;
    Ok(out)
}

// ── 앱 쪽 진입점 ──

/// `X:\` 꼴의 실제 NTFS 볼륨 루트면 드라이브 문자. subst·네트워크 드라이브는 마운트 지점이 아니라 걸러진다
/// (subst 의 `\\.\X:` 는 다른 볼륨을 가리켜 엉뚱한 트리를 만든다).
pub(super) fn volume_root_letter(root: &Path) -> Option<char> {
    use windows_sys::Win32::Storage::FileSystem::{GetVolumeInformationW, GetVolumeNameForVolumeMountPointW};

    let s = root.to_str()?;
    let b = s.as_bytes();
    if b.len() != 3 || !b[0].is_ascii_alphabetic() || b[1] != b':' || b[2] != b'\\' {
        return None;
    }
    let wide: Vec<u16> = s.encode_utf16().chain(std::iter::once(0)).collect();
    let mut vol_name = [0u16; 64];
    let mut fs_name = [0u16; 32];
    // SAFETY: 입력은 NUL 종결, 출력 버퍼 길이는 각 배열 길이 그대로.
    let ok = unsafe {
        GetVolumeNameForVolumeMountPointW(wide.as_ptr(), vol_name.as_mut_ptr(), vol_name.len() as u32) != 0
            && GetVolumeInformationW(
                wide.as_ptr(),
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                fs_name.as_mut_ptr(),
                fs_name.len() as u32,
            ) != 0
    };
    let len = fs_name.iter().position(|&c| c == 0).unwrap_or(fs_name.len());
    (ok && String::from_utf16_lossy(&fs_name[..len]) == "NTFS").then(|| (b[0] as char).to_ascii_uppercase())
}

/// 볼륨 루트를 MFT 로 스캔한다 — 이미 관리자면 이 프로세스에서, 아니면 UAC 도우미로. Err 는 폴백 사유(로그용).
pub(super) fn scan_root(root: &Path, letter: char, cancel: &AtomicBool) -> Result<ScanResult, String> {
    let mut out = match scan_volume(letter, cancel) {
        Ok(o) => o,
        Err(MftError::Failed(e)) => return Err(e),
        Err(MftError::NeedElevation) if UAC_DECLINED.load(Ordering::Relaxed) => {
            return Err("이번 실행에서 UAC 를 거절했다 — 다시 묻지 않음".into()); // i18n-ok: 로그 전용
        }
        Err(MftError::NeedElevation) if helper_failed_before(letter) => {
            return Err("이 드라이브는 이번 실행에서 도우미가 실패했다 — 다시 묻지 않음".into()); // i18n-ok: 로그 전용
        }
        Err(MftError::NeedElevation) => {
            let Some(_slot) = HelperSlot::acquire() else {
                return Err("앞선 MFT 도우미가 아직 돈다".into()); // i18n-ok: 로그 전용
            };
            scan_volume_elevated(letter)?
        }
    };
    if !arena_is_sane(&out.nodes) {
        return Err("MFT 결과의 트리 모양이 깨졌다".into()); // i18n-ok: 로그 전용
    }
    log::info!(
        "[disk_scan] MFT {letter}: 레코드 {} · 손상 {} · 고아 {} · 폴더 {} · 읽기 {}ms", // i18n-ok: 로그
        out.stats.records,
        out.stats.bad,
        out.stats.orphans,
        out.nodes.len(),
        out.stats.read_ms
    );
    out.nodes[0].name = root.display().to_string();
    Ok(ScanResult { root: root.to_path_buf(), nodes: out.nodes, top_files: out.top_files })
}

/// 이번 실행에서 도우미가 실패한(Err 결과 · 시간 초과) 드라이브 — 같은 이유로 또 실패할 테니 스캔마다 UAC 를 띄우지 않는다.
static MFT_HELPER_FAILED: Mutex<Vec<char>> = Mutex::new(Vec::new());
/// 도우미가 도는 중 — MFT 취소 직후 재스캔이 첫 도우미가 살아 있는 채 두 번째 UAC 를 띄우지 않게.
static ELEVATED_HELPER_RUNNING: AtomicBool = AtomicBool::new(false);

fn helper_failed_before(letter: char) -> bool {
    MFT_HELPER_FAILED.lock().unwrap_or_else(|e| e.into_inner()).contains(&letter)
}

fn remember_helper_failure(letter: char) {
    let mut failed = MFT_HELPER_FAILED.lock().unwrap_or_else(|e| e.into_inner());
    if !failed.contains(&letter) {
        failed.push(letter);
    }
}

/// ELEVATED_HELPER_RUNNING 자리 — Drop 이 모든 반환 경로에서 푼다.
struct HelperSlot;

impl HelperSlot {
    fn acquire() -> Option<Self> {
        ELEVATED_HELPER_RUNNING
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .ok()
            .map(|_| HelperSlot)
    }
}

impl Drop for HelperSlot {
    fn drop(&mut self) {
        ELEVATED_HELPER_RUNNING.store(false, Ordering::Release);
    }
}

/// 이 시간보다 오래된 결과 파일만 지운다 — 도우미 시간 제한(600초)보다 넉넉하다.
const STALE_RESULT_AGE: std::time::Duration = std::time::Duration::from_secs(15 * 60);

/// %TEMP% 에 남은 오래된 `gpv-mft-scan-*.json` 을 지운다(앱이 결과를 읽기 전에 죽은 경우 등).
/// 수정 시각으로만 거르는 이유: dev 앱과 설치본이 같은 %TEMP% 를 쓴다 — 서로의 진행 중 결과를 지우면 안 된다.
pub(crate) fn remove_stale_helper_results() {
    let dir = std::env::temp_dir();
    let entries = match std::fs::read_dir(&dir) {
        Ok(rd) => rd,
        Err(e) => {
            log::warn!("[disk_scan] 임시 폴더를 읽지 못함 {}: {e}", dir.display());
            return;
        }
    };
    for e in entries.flatten() {
        let name = e.file_name();
        let ours = name.to_str().is_some_and(|n| n.starts_with(HELPER_RESULT_PREFIX) && n.ends_with(".json"));
        let stale = || e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age > STALE_RESULT_AGE);
        if ours && stale() {
            if let Err(err) = std::fs::remove_file(e.path()) {
                if err.kind() != std::io::ErrorKind::NotFound {
                    log::warn!("[disk_scan] 오래된 MFT 결과 파일을 지우지 못함 {}: {err}", e.path().display());
                }
            }
        }
    }
}

fn scan_volume_elevated(letter: char) -> Result<MftOutput, String> {
    remove_stale_helper_results();
    let path = std::env::temp_dir().join(format!("{HELPER_RESULT_PREFIX}{}.json", uuid::Uuid::new_v4()));
    let args = vec![HELPER_FLAG.to_string(), letter.to_string(), path.to_string_lossy().into_owned()];
    let run = tauri::async_runtime::block_on(run_elevated(ElevatedProgram::MftScanHelper, &args));
    let body = std::fs::read(&path);
    // 읽기 성공 여부와 상관없이 지운다 — 읽다 실패한 파일도 %TEMP% 에 남기지 않는다.
    if let Err(e) = std::fs::remove_file(&path) {
        if e.kind() != std::io::ErrorKind::NotFound {
            log::warn!("[disk_scan] MFT 결과 파일을 지우지 못함 {}: {e}", path.display());
        }
    }
    if let Err(e) = run {
        match e.code {
            ErrorCode::Cancelled => UAC_DECLINED.store(true, Ordering::Relaxed),
            ErrorCode::Timeout => remember_helper_failure(letter),
            _ => {}
        }
        return Err(format!("도우미 실패({:?}): {}", e.code, e.message)); // i18n-ok: 로그 전용
    }
    let body = body.map_err(|e| format!("결과 파일 읽기 {}: {e}", path.display()))?; // i18n-ok: 로그 전용
    let out = serde_json::from_slice::<Result<MftOutput, String>>(&body)
        .map_err(|e| format!("결과 파일 해석: {e}"))?; // i18n-ok: 로그 전용
    if out.is_err() {
        remember_helper_failure(letter);
    }
    out
}

// ── 관리자 쪽(도우미) ──

/// HELPER_FLAG 뒤 인자 — 드라이브 문자(ASCII 영문자 한 글자) + 이 앱이 짓는 꼴의 결과 파일 절대 경로. 그 외는 None.
fn parse_helper_args(rest: &[String]) -> Option<(char, PathBuf)> {
    let [letter, path] = rest else { return None };
    let mut cs = letter.chars();
    let (Some(c), None) = (cs.next(), cs.next()) else { return None };
    if !c.is_ascii_alphabetic() {
        return None;
    }
    let p = PathBuf::from(path);
    // 관리자 권한으로 만드는 파일이다 — 이 앱이 짓는 이름 꼴만 받아, 남이 이 도우미로 임의 이름의 파일을 심지 못하게.
    let own_name = p
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.starts_with(HELPER_RESULT_PREFIX) && n.ends_with(".json"));
    let no_parent_hops = p.components().all(|c| !matches!(c, Component::ParentDir));
    (p.is_absolute() && own_name && no_parent_hops).then_some((c.to_ascii_uppercase(), p))
}

/// 앱 진입점(lib.rs run)이 서비스 도우미 다음으로 부른다. MFT 도우미로 띄워진 경우에만 Some(종료 코드).
/// 하는 일은 둘뿐이다 — 볼륨을 읽기 전용으로 열어 MFT 를 읽기, 결과 파일 하나 쓰기.
pub(crate) fn run_mft_scan_helper() -> Option<i32> {
    // args() 는 UTF-16 이 깨진 인자에서 패닉한다 — 평범한 앱 실행이 여기서 죽으면 안 되니 args_os 로 깃발만 먼저 본다.
    let mut args = std::env::args_os().skip(1);
    if args.next().as_deref() != Some(std::ffi::OsStr::new(HELPER_FLAG)) {
        return None;
    }
    let rest: Vec<String> = args.map(|a| a.to_string_lossy().into_owned()).collect();
    let Some((letter, path)) = parse_helper_args(&rest) else { return Some(2) };
    let out: Result<MftOutput, String> = scan_volume(letter, &AtomicBool::new(false)).map_err(|e| match e {
        MftError::NeedElevation => "관리자 권한으로도 볼륨을 열 수 없음".into(), // i18n-ok: 로그 전용
        MftError::Failed(e) => e,
    });
    let Ok(body) = serde_json::to_vec(&out) else { return Some(3) };
    // create_new: 미리 놓인 파일·링크를 따라가 관리자 권한으로 엉뚱한 파일을 덮어쓰지 않게.
    let written = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .and_then(|mut f| std::io::Write::write_all(&mut f, &body));
    Some(if written.is_ok() { 0 } else { 3 })
}

#[cfg(test)]
mod tests {
    use super::*;

    const REC: usize = 1024;

    fn put16(b: &mut [u8], o: usize, v: u16) {
        b[o..o + 2].copy_from_slice(&v.to_le_bytes());
    }
    fn put32(b: &mut [u8], o: usize, v: u32) {
        b[o..o + 4].copy_from_slice(&v.to_le_bytes());
    }
    fn put64(b: &mut [u8], o: usize, v: u64) {
        b[o..o + 8].copy_from_slice(&v.to_le_bytes());
    }

    fn pad8(mut v: Vec<u8>) -> Vec<u8> {
        while v.len() % 8 != 0 {
            v.push(0);
        }
        v
    }

    fn resident(ty: u32, name: &str, value: &[u8]) -> Vec<u8> {
        let name16: Vec<u8> = name.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
        let voff = (0x18 + name16.len() + 7) / 8 * 8;
        let mut a = vec![0u8; voff];
        put32(&mut a, 0, ty);
        a[9] = name.encode_utf16().count() as u8;
        put16(&mut a, 0x0A, 0x18);
        a[0x18..0x18 + name16.len()].copy_from_slice(&name16);
        put32(&mut a, 0x10, value.len() as u32);
        put16(&mut a, 0x14, voff as u16);
        a.extend_from_slice(value);
        let mut a = pad8(a);
        let len = a.len() as u32;
        put32(&mut a, 4, len);
        a
    }

    fn data_nonres(name: &str, flags: u16, vcn: u64, alloc: u64, real: u64, compressed: u64, runs: &[u8]) -> Vec<u8> {
        let name16: Vec<u8> = name.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
        let runs_at = (0x48 + name16.len() + 7) / 8 * 8;
        let mut a = vec![0u8; runs_at];
        put32(&mut a, 0, ATTR_DATA);
        a[8] = 1;
        a[9] = name.encode_utf16().count() as u8;
        put16(&mut a, 0x0A, 0x48);
        put16(&mut a, 0x0C, flags);
        put64(&mut a, 0x10, vcn);
        put16(&mut a, 0x20, runs_at as u16);
        put64(&mut a, 0x28, alloc);
        put64(&mut a, 0x30, real);
        put64(&mut a, 0x38, real);
        put64(&mut a, 0x40, compressed);
        a[0x48..0x48 + name16.len()].copy_from_slice(&name16);
        a.extend_from_slice(runs);
        a.push(0);
        let mut a = pad8(a);
        let len = a.len() as u32;
        put32(&mut a, 4, len);
        a
    }

    fn std_info(modified_ft: u64) -> Vec<u8> {
        let mut v = vec![0u8; 0x48];
        put64(&mut v, 0x08, modified_ft);
        resident(ATTR_STANDARD_INFORMATION, "", &v)
    }

    fn file_name(parent: u64, name: &str, ns: u8) -> Vec<u8> {
        let mut v = vec![0u8; 0x42];
        put64(&mut v, 0, parent | (1 << 48)); // 상위 16비트 순번은 버려져야 한다
        v[0x40] = name.encode_utf16().count() as u8;
        v[0x41] = ns;
        v.extend(name.encode_utf16().flat_map(|u| u.to_le_bytes()));
        resident(ATTR_FILE_NAME, "", &v)
    }

    /// 합성 레코드(1024바이트, fixup 인코딩까지). flags: 0x1 in-use, 0x2 폴더.
    fn record(flags: u16, base: u64, attrs: &[Vec<u8>]) -> Vec<u8> {
        let mut r = vec![0u8; REC];
        r[0..4].copy_from_slice(b"FILE");
        put16(&mut r, 4, 0x30);
        put16(&mut r, 6, 3);
        put16(&mut r, 0x14, 0x38);
        put16(&mut r, 0x16, flags);
        put64(&mut r, 0x20, base);
        let mut off = 0x38;
        for a in attrs {
            r[off..off + a.len()].copy_from_slice(a);
            off += a.len();
        }
        put32(&mut r, off, ATTR_END);
        put32(&mut r, 0x18, (off + 8) as u32);
        put32(&mut r, 0x1C, REC as u32);
        // fixup 인코딩 — 구간 꼬리의 원래 값을 배열로 옮기고 꼬리에 USN 을 쓴다.
        let usn = 0x0007u16;
        put16(&mut r, 0x30, usn);
        for i in 1..=2 {
            let end = i * USA_STRIDE;
            let orig = rd_u16(&r, end - 2).unwrap();
            put16(&mut r, 0x30 + 2 * i, orig);
            put16(&mut r, end - 2, usn);
        }
        r
    }

    fn file(parent: u64, name: &str, data: Vec<u8>) -> Vec<u8> {
        record(0x1, 0, &[std_info(0), file_name(parent, name, 1), data])
    }

    fn dir(parent: u64, name: &str) -> Vec<u8> {
        record(0x3, 0, &[std_info(0), file_name(parent, name, 1)])
    }

    fn rec_of(mut r: Vec<u8>) -> Record {
        match parse_record(&mut r) {
            Parsed::Rec(rec) => rec,
            other => panic!("레코드여야 함: {other:?}"),
        }
    }

    fn tree(records: Vec<(u64, Vec<u8>)>) -> MftOutput {
        let mut col = Collector::default();
        for (frn, mut r) in records {
            col.add(frn, parse_record(&mut r));
        }
        col.finish(Path::new("C:\\")).unwrap()
    }

    #[test]
    fn mft_fixup_restores_sector_tails_and_rejects_mismatch() {
        let mut r = file(5, "a.txt", resident(ATTR_DATA, "", &[1, 2, 3]));
        // 인코딩 전 꼬리는 0이었다 — 해석 뒤 0으로 돌아와야 한다.
        assert!(matches!(parse_record(&mut r), Parsed::Rec(_)));
        assert_eq!(&r[510..512], &[0, 0]);
        assert_eq!(&r[1022..1024], &[0, 0]);

        let mut torn = file(5, "a.txt", resident(ATTR_DATA, "", &[1, 2, 3]));
        put16(&mut torn, 1022, 0x1234); // 두 번째 구간이 찢긴 쓰기
        assert_eq!(parse_record(&mut torn), Parsed::Bad);
    }

    #[test]
    fn mft_unused_and_unsigned_records_are_skipped() {
        let mut free = file(5, "a", resident(ATTR_DATA, "", &[]));
        put16(&mut free, 0x16, 0); // in-use 아님 — fixup 은 맞는 채로
        assert_eq!(parse_record(&mut free), Parsed::Skip);
        assert_eq!(parse_record(&mut vec![0u8; REC]), Parsed::Skip);
    }

    #[test]
    fn mft_resident_and_nonresident_data_sizes() {
        let r = rec_of(file(5, "small.txt", resident(ATTR_DATA, "", &[0u8; 123])));
        assert_eq!((r.parent, r.name.as_deref(), r.data), (5, Some("small.txt"), Some((123, 123))));
        assert!(!r.is_dir);

        let r = rec_of(file(5, "big.bin", data_nonres("", 0, 0, 12288, 10000, 0, &[0x11, 3, 0x40])));
        assert_eq!(r.data, Some((10000, 10000)), "일반 파일 할당 = 논리 크기(walk 규약)");

        // 압축 · 스파스면 compressed size 가 할당 크기.
        let r = rec_of(file(5, "c.bin", data_nonres("", 0x0001, 0, 65536, 50000, 4096, &[0x11, 1, 0x40])));
        assert_eq!(r.data, Some((50000, 4096)));
        let r = rec_of(file(5, "s.bin", data_nonres("", 0x8000, 0, 1 << 30, 1 << 30, 8192, &[0x11, 1, 0x40])));
        assert_eq!(r.data, Some((1 << 30, 8192)));

        // 이름 있는 스트림(ADS)은 세지 않는다.
        let r = rec_of(file(5, "ads.txt", data_nonres("Zone", 0, 0, 4096, 4000, 0, &[0x11, 1, 0x40])));
        assert_eq!(r.data, None);
    }

    #[test]
    fn mft_standard_information_gives_modified() {
        // 2020-01-01T00:00:00Z = FILETIME 132223104000000000
        let r = rec_of(record(0x1, 0, &[std_info(132_223_104_000_000_000), file_name(5, "t", 1)]));
        assert_eq!(r.modified, Some(1_577_836_800_000));
    }

    #[test]
    fn mft_dos_name_dropped_and_hardlink_counted_once() {
        let r = rec_of(record(0x1, 0, &[file_name(99, "LONGNA~1.TXT", NAMESPACE_DOS), file_name(16, "long name.txt", 1)]));
        assert_eq!((r.parent, r.name.as_deref()), (16, Some("long name.txt")));

        let out = tree(vec![
            (5, dir(5, ".")),
            (16, dir(5, "a")),
            (17, dir(5, "b")),
            (20, record(0x1, 0, &[file_name(16, "x", 1), file_name(17, "x-link", 1), resident(ATTR_DATA, "", &[0u8; 50])])),
        ]);
        assert_eq!((out.nodes[0].bytes, out.nodes[0].files), (50, 1));
        let a = out.nodes.iter().find(|n| n.name == "a").unwrap();
        let b = out.nodes.iter().find(|n| n.name == "b").unwrap();
        assert_eq!((a.bytes, b.bytes), (50, 0), "첫 이름의 부모에만 귀속");
    }

    #[test]
    fn mft_extension_record_size_goes_to_base() {
        let attr_list = resident(ATTR_ATTRIBUTE_LIST, "", &[0u8; 32]);
        let out = tree(vec![
            (5, dir(5, ".")),
            (16, dir(5, "d")),
            // 확장 레코드가 base 보다 먼저 와도 합쳐져야 한다.
            (30, record(0x1, 20 | (3 << 48), &[data_nonres("", 0, 0, 8192, 5000, 0, &[0x11, 2, 0x40])])),
            // 뒷조각(VCN ≠ 0)의 크기 필드는 무시.
            (31, record(0x1, 20, &[data_nonres("", 0, 2, 999_999, 999_999, 0, &[0x11, 2, 0x50])])),
            (20, record(0x1, 0, &[std_info(0), attr_list, file_name(16, "frag.bin", 1)])),
        ]);
        let d = out.nodes.iter().find(|n| n.name == "d").unwrap();
        assert_eq!((d.bytes, d.alloc, d.files), (5000, 5000, 1));
        assert_eq!(out.nodes[0].bytes, 5000);
    }

    #[test]
    fn mft_metafiles_orphans_and_surrogates_excluded() {
        let mut reparse = vec![0u8; 16];
        put32(&mut reparse, 0, 0xA000_000C); // IO_REPARSE_TAG_SYMLINK — name surrogate
        let out = tree(vec![
            (3, file(5, "$Volume", resident(ATTR_DATA, "", &[0u8; 40]))),
            (5, dir(5, ".")),
            (11, dir(5, "$Extend")),
            (16, dir(5, "d")),
            (17, file(16, "ok.bin", resident(ATTR_DATA, "", &[0u8; 10]))),
            (18, file(999, "orphan.bin", resident(ATTR_DATA, "", &[0u8; 70]))),
            (19, dir(11, "$RmMetadata")),
            (21, file(19, "under-meta.bin", resident(ATTR_DATA, "", &[0u8; 80]))),
            (22, file(11, "direct-meta.bin", resident(ATTR_DATA, "", &[0u8; 90]))),
            (23, record(0x3, 0, &[file_name(16, "junction", 1), resident(ATTR_REPARSE_POINT, "", &reparse)])),
        ]);
        let names: Vec<&str> = out.nodes.iter().map(|n| n.name.as_str()).collect();
        assert_eq!(names, vec!["C:\\", "d"], "메타 폴더 · 정션은 노드가 아니다");
        assert_eq!((out.nodes[0].bytes, out.nodes[0].files, out.nodes[0].dirs), (10, 1, 1));
        // orphan.bin · $RmMetadata 폴더 · under-meta.bin · direct-meta.bin
        assert_eq!(out.stats.orphans, 4);
    }

    #[test]
    fn mft_tree_shape_aggregates_and_top_files() {
        let out = tree(vec![
            (5, dir(5, ".")),
            (16, dir(5, "a")),
            (17, dir(16, "inner")),
            (18, file(5, "root.bin", resident(ATTR_DATA, "", &[0u8; 100]))),
            (19, file(16, "mid.bin", resident(ATTR_DATA, "", &[0u8; 200]))),
            (20, file(17, "big.bin", data_nonres("", 0, 0, 4096, 3000, 0, &[0x11, 1, 0x40]))),
        ]);
        assert!(arena_is_sane(&out.nodes));
        let root = &out.nodes[0];
        assert_eq!((root.bytes, root.alloc, root.files, root.dirs), (3300, 3300, 3, 2));
        let a = &out.nodes[root.children[0] as usize];
        assert_eq!((a.name.as_str(), a.bytes, a.files, a.dirs), ("a", 3200, 2, 1));
        let paths: Vec<(&str, u64)> = out.top_files.iter().map(|f| (f.path.as_str(), f.bytes)).collect();
        assert_eq!(paths, vec![("C:\\a\\inner\\big.bin", 3000), ("C:\\a\\mid.bin", 200), ("C:\\root.bin", 100)]);
    }

    #[test]
    fn mft_folder_named_only_in_extension_record_keeps_subtree() {
        let attr_list = resident(ATTR_ATTRIBUTE_LIST, "", &[0u8; 32]);
        let out = tree(vec![
            (5, dir(5, ".")),
            // 이름 없는 has_attr_list base 폴더 — $FILE_NAME 은 확장 레코드에만 있다(하드링크 많은 pnpm 스토어 꼴).
            (16, record(0x3, 0, &[std_info(0), attr_list])),
            (17, file(16, "pkg.tgz", resident(ATTR_DATA, "", &[0u8; 300]))),
            (40, record(0x1, 16 | (2 << 48), &[file_name(5, "store", 1)])),
        ]);
        let store = out.nodes.iter().find(|n| n.name == "store").expect("폴더 노드가 있어야 한다");
        assert_eq!((store.bytes, store.files), (300, 1));
        assert_eq!(out.nodes[0].bytes, 300);
        assert_eq!(out.stats.orphans, 0);
    }

    #[test]
    fn mft_wof_compressed_stream_is_allocation() {
        // CompactOS: 이름 없는 $DATA 는 스파스 껍데기(compressed 0), 실제 데이터는 WofCompressedData.
        let rec = record(
            0x1,
            0,
            &[
                std_info(0),
                file_name(5, "app.exe", 1),
                data_nonres("", 0x8000, 0, 16384, 10000, 0, &[0x01, 0x04]),
                data_nonres(WOF_STREAM, 0, 0, 8192, 6000, 0, &[0x11, 2, 0x40]),
            ],
        );
        let r = rec_of(rec.clone());
        assert_eq!((r.data, r.wof_alloc), (Some((10000, 0)), Some(8192)));
        let out = tree(vec![(5, dir(5, ".")), (20, rec)]);
        assert_eq!((out.nodes[0].bytes, out.nodes[0].alloc), (10000, 8192));

        // 다른 이름의 스트림(ADS)은 할당에 끼어들지 않는다.
        let r = rec_of(file(5, "x", data_nonres("Zone.Identifier", 0, 0, 4096, 26, 0, &[0x11, 1, 0x40])));
        assert_eq!(r.wof_alloc, None);
    }

    #[test]
    fn mft_huge_sizes_saturate_instead_of_panicking() {
        let big = |name: &str| file(5, name, data_nonres("", 0, 0, u64::MAX, u64::MAX, 0, &[0x11, 1, 0x40]));
        let out = tree(vec![(5, dir(5, ".")), (16, dir(5, "d")), (20, big("a")), (21, big("b")), (22, file(16, "c", data_nonres("", 0, 0, u64::MAX, u64::MAX, 0, &[0x11, 1, 0x40])))]);
        assert_eq!((out.nodes[0].bytes, out.nodes[0].alloc), (u64::MAX, u64::MAX));
    }

    #[test]
    fn mft_helper_failure_memory_and_single_slot() {
        assert!(!helper_failed_before('Q'));
        remember_helper_failure('Q');
        remember_helper_failure('Q');
        assert!(helper_failed_before('Q'));
        assert_eq!(MFT_HELPER_FAILED.lock().unwrap_or_else(|e| e.into_inner()).iter().filter(|&&c| c == 'Q').count(), 1);

        let first = HelperSlot::acquire().expect("첫 자리");
        assert!(HelperSlot::acquire().is_none(), "도우미가 도는 동안 두 번째는 막힌다");
        drop(first);
        assert!(HelperSlot::acquire().is_some(), "Drop 이 자리를 푼다");
    }

    #[test]
    fn mft_missing_root_is_error() {
        let mut col = Collector::default();
        col.add(16, parse_record(&mut dir(5, "a")));
        assert!(col.finish(Path::new("C:\\")).is_err());
    }

    #[test]
    fn mft_corrupt_records_are_skipped_without_panic() {
        // 길이 0 속성 — 무한 루프가 아니라 Bad.
        let mut zero_len = file(5, "z", resident(ATTR_DATA, "", &[1]));
        put32(&mut zero_len, 0x38 + 4, 0);
        // fixup 이 끝난 뒤 손상을 보려면 꼬리가 아닌 곳을 바꿔야 한다 — 0x3C 는 첫 속성의 길이.
        assert_eq!(parse_record(&mut zero_len), Parsed::Bad);

        // 속성 길이가 레코드 밖.
        let mut long = file(5, "z", resident(ATTR_DATA, "", &[1]));
        put32(&mut long, 0x38 + 4, 5000);
        assert_eq!(parse_record(&mut long), Parsed::Bad);

        // 첫 속성 오프셋이 레코드 밖.
        let mut far = file(5, "z", resident(ATTR_DATA, "", &[1]));
        put16(&mut far, 0x14, 4000);
        assert_eq!(parse_record(&mut far), Parsed::Bad);

        // 이름 길이가 값 밖.
        let mut fname = file_name(5, "abc", 1);
        let voff = rd_u16(&fname, 0x14).unwrap() as usize;
        fname[voff + 0x40] = 200;
        assert_eq!(parse_record(&mut record(0x1, 0, &[fname])), Parsed::Bad);

        // 잘린 레코드 · USA 배열이 첫 구간 꼬리와 겹침.
        assert_eq!(parse_record(&mut file(5, "z", resident(ATTR_DATA, "", &[1]))[..100].to_vec()), Parsed::Bad);
        let mut usa = file(5, "z", resident(ATTR_DATA, "", &[1]));
        put16(&mut usa, 4, 508);
        assert_eq!(parse_record(&mut usa), Parsed::Bad);

        // 바이트 하나씩 0x00 · 0xFF · 0x80 으로 망가뜨려도 패닉이 없어야 한다(관리자 프로세스가 임의 바이트를 읽는다).
        let good = file(5, "fuzz.bin", data_nonres("", 0x0001, 0, 4096, 3000, 1024, &[0x21, 4, 0x00, 0x01]));
        for i in 0..REC {
            for v in [0x00u8, 0xFF, 0x80] {
                let mut r = good.clone();
                r[i] = v;
                let mut r0 = r.clone();
                let _ = parse_record(&mut r);
                let _ = mft_runs(&mut r0, REC as u64, &mut |_, _| Err("디스크 없음".into()));
            }
        }
    }

    #[test]
    fn mft_runlist_decode_with_negative_delta_and_sparse() {
        // 0x21: 길이 1바이트 · 오프셋 2바이트 → 16클러스터 @ 256
        // 0x11: 8클러스터 @ 256 + (-16) = 240
        // 0x01: 스파스 4클러스터
        let rl = [0x21, 0x10, 0x00, 0x01, 0x11, 0x08, 0xF0, 0x01, 0x04, 0x00];
        assert_eq!(decode_runlist(&rl), Some(vec![(Some(256), 16), (Some(240), 8), (None, 4)]));
        assert_eq!(decode_runlist(&[0x21, 0x10]), None, "잘린 런리스트");
        assert_eq!(decode_runlist(&[0x90, 0x01]), None, "오프셋 필드 9바이트");
        // 음수 LCN 자체는 디코드된다 — 읽기 쪽(scan_volume)이 거절한다.
        assert_eq!(decode_runlist(&[0x11, 0x01, 0x80, 0x00]), Some(vec![(Some(-128), 1)]));
        assert_eq!(decode_runlist(&[0x01, 0x01]), None, "종결 0 없이 끝남");
    }

    #[test]
    fn mft_record0_runs_without_attribute_list() {
        let mut r0 = record(0x1, 0, &[std_info(0), file_name(5, "$MFT", 3), data_nonres("", 0, 0, 1 << 20, 1 << 20, 0, &[0x32, 0x00, 0x01, 0x00, 0x00, 0x0C])]);
        let (runs, size) = mft_runs(&mut r0, REC as u64, &mut |_, _| Err("디스크 없음".into())).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!((runs, size), (vec![(Some(0x0C_0000), 256)], 1 << 20));

        // 목록만 있고 VCN 0 $DATA 가 없으면 Err.
        let mut listed = record(0x1, 0, &[std_info(0), resident(ATTR_ATTRIBUTE_LIST, "", &[0u8; 32])]);
        assert!(mft_runs(&mut listed, REC as u64, &mut |_, _| Err("디스크 없음".into())).is_err());
    }

    /// $ATTRIBUTE_LIST 항목 하나(0x20바이트).
    fn list_entry(ty: u32, vcn: u64, frn: u64) -> Vec<u8> {
        let mut e = vec![0u8; 0x20];
        put32(&mut e, 0, ty);
        put16(&mut e, 4, 0x20);
        e[7] = 0x1A;
        put64(&mut e, 8, vcn);
        put64(&mut e, 0x10, frn | (1 << 48));
        e
    }

    /// 클러스터 = 레코드 = 1024바이트인 가짜 디스크에서 mft_runs 를 돌린다.
    fn runs_from_disk(rec0: Vec<u8>, disk: &[(u64, Vec<u8>)]) -> Result<(Vec<Run>, u64), String> {
        let mut image = vec![0u8; 64 * REC];
        for (lcn, bytes) in disk {
            let at = *lcn as usize * REC;
            image[at..at + bytes.len()].copy_from_slice(bytes);
        }
        let mut read = |off: u64, buf: &mut [u8]| -> Result<(), String> {
            let o = off as usize;
            buf.copy_from_slice(image.get(o..o + buf.len()).ok_or("디스크 밖")?);
            Ok(())
        };
        let mut rec0 = rec0;
        mft_runs(&mut rec0, REC as u64, &mut read)
    }

    #[test]
    fn mft_runs_follow_attribute_list_into_extension_records() {
        // 레코드 0 에 VCN 0~3(LCN 10~13), 확장 레코드 2(= VCN 2 = LCN 12)에 VCN 4~5(LCN 30~31).
        let head = data_nonres("", 0, 0, 6 * REC as u64, 6 * REC as u64, 0, &[0x11, 4, 10]);
        let ext = record(0x1, 1 << 48, &[data_nonres("", 0, 4, 0, 0, 0, &[0x11, 2, 30])]);
        let entries = [list_entry(ATTR_STANDARD_INFORMATION, 0, 0), list_entry(ATTR_DATA, 0, 0), list_entry(ATTR_DATA, 4, 2)].concat();
        let want = vec![(Some(10), 4), (Some(30), 2)];

        // 목록이 resident 일 때.
        let rec0 = record(0x1, 0, &[std_info(0), resident(ATTR_ATTRIBUTE_LIST, "", &entries), head.clone()]);
        assert_eq!(runs_from_disk(rec0, &[(12, ext.clone())]).unwrap(), (want.clone(), 6 * REC as u64));

        // 목록이 non-resident(LCN 40) 일 때.
        let mut list_attr = data_nonres("", 0, 0, REC as u64, entries.len() as u64, 0, &[0x11, 1, 40]);
        put32(&mut list_attr, 0, ATTR_ATTRIBUTE_LIST);
        let rec0 = record(0x1, 0, &[std_info(0), list_attr, head.clone()]);
        assert_eq!(runs_from_disk(rec0, &[(12, ext.clone()), (40, entries.clone())]).unwrap(), (want, 6 * REC as u64));

        // 목록이 없으면 레코드 0 의 런 그대로.
        let rec0 = record(0x1, 0, &[std_info(0), head.clone()]);
        assert_eq!(runs_from_disk(rec0, &[]).unwrap(), (vec![(Some(10), 4)], 6 * REC as u64));

        // 확장 조각이 빈 VCN 을 남기거나(5 ≠ 4), 확장 레코드가 $MFT 것이 아니면 Err(→ walk).
        let gap = record(0x1, 1 << 48, &[data_nonres("", 0, 5, 0, 0, 0, &[0x11, 2, 30])]);
        let gap_entries = [list_entry(ATTR_DATA, 0, 0), list_entry(ATTR_DATA, 5, 2)].concat();
        let rec0 = record(0x1, 0, &[resident(ATTR_ATTRIBUTE_LIST, "", &gap_entries), head.clone()]);
        assert!(runs_from_disk(rec0, &[(12, gap)]).is_err());
        let foreign = record(0x1, 7, &[data_nonres("", 0, 4, 0, 0, 0, &[0x11, 2, 30])]);
        let rec0 = record(0x1, 0, &[resident(ATTR_ATTRIBUTE_LIST, "", &entries), head.clone()]);
        assert!(runs_from_disk(rec0, &[(12, foreign)]).is_err());

        // 확장 레코드가 아직 모르는 VCN(레코드 9 = VCN 9)에 있으면 Err.
        let far = [list_entry(ATTR_DATA, 0, 0), list_entry(ATTR_DATA, 4, 9)].concat();
        let rec0 = record(0x1, 0, &[resident(ATTR_ATTRIBUTE_LIST, "", &far), head]);
        assert!(runs_from_disk(rec0, &[]).is_err());
    }

    #[test]
    fn mft_helper_args_are_revalidated() {
        let ok_path = std::env::temp_dir().join("gpv-mft-scan-1.json").to_string_lossy().into_owned();
        let a = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(parse_helper_args(&a(&["c", &ok_path])), Some(('C', PathBuf::from(&ok_path))));
        for bad in ["", "CD", "1", ":", "é", "C:"] {
            assert!(parse_helper_args(&a(&[bad, &ok_path])).is_none(), "드라이브 문자 {bad:?}");
        }
        let foreign = std::env::temp_dir().join("evil.dll").to_string_lossy().into_owned();
        let wrong_ext = std::env::temp_dir().join("gpv-mft-scan-1.cmd").to_string_lossy().into_owned();
        let hop = format!("{}\\..\\gpv-mft-scan-1.json", std::env::temp_dir().display());
        for bad in [foreign.as_str(), wrong_ext.as_str(), hop.as_str(), "gpv-mft-scan-1.json"] {
            assert!(parse_helper_args(&a(&["C", bad])).is_none(), "경로 {bad:?}");
        }
        assert!(parse_helper_args(&a(&["C"])).is_none());
        assert!(parse_helper_args(&a(&["C", &ok_path, "extra"])).is_none());
    }

    #[test]
    fn mft_arena_sanity_rejects_bad_indices() {
        let mut out = tree(vec![(5, dir(5, ".")), (16, dir(5, "a"))]);
        assert!(arena_is_sane(&out.nodes));
        out.nodes[0].children.push(7);
        assert!(!arena_is_sane(&out.nodes));
        assert!(!arena_is_sane(&[]));
    }

    /// 실제 볼륨 대조(관리자 권한 필요, 기본 무시) — 같은 볼륨을 MFT 와 walk 로 스캔해 비교한다. 예:
    /// `GP_MFT_VOLUME=C cargo test --lib mft_matches_walk_on_real_volume -- --ignored --nocapture`
    /// 하드링크(MFT 는 한 번만) · 접근 불가 폴더(MFT 는 보인다) 때문에 정확히 같지는 않다 — 3% 안이면 통과.
    #[test]
    #[ignore = "관리자 권한 · 실제 NTFS 볼륨"]
    fn mft_matches_walk_on_real_volume() {
        use std::sync::Arc;

        use super::super::{run_scan, Counters};

        let letter = std::env::var("GP_MFT_VOLUME").ok().and_then(|v| v.chars().next()).unwrap_or('C');
        let t = Instant::now();
        let mft = match scan_volume(letter, &AtomicBool::new(false)) {
            Ok(o) => o,
            Err(MftError::NeedElevation) => panic!("관리자 권한으로 돌려라"),
            Err(MftError::Failed(e)) => panic!("MFT 실패: {e}"),
        };
        let mft_secs = t.elapsed().as_secs_f64();
        let t = Instant::now();
        let walk = run_scan(PathBuf::from(format!("{letter}:\\")), Arc::new(Counters::default()), Arc::new(AtomicBool::new(false)))
            .unwrap_or_else(|e| panic!("walk 실패: {e}"));
        let walk_secs = t.elapsed().as_secs_f64();
        let (m, w) = (&mft.nodes[0], &walk.nodes[0]);
        println!(
            "MFT  {mft_secs:.2}s bytes={:.2}GB files={} dirs={} bad={} orphans={}",
            m.bytes as f64 / 1e9,
            m.files,
            m.dirs,
            mft.stats.bad,
            mft.stats.orphans
        );
        println!("walk {walk_secs:.2}s bytes={:.2}GB files={} dirs={}", w.bytes as f64 / 1e9, w.files, w.dirs);
        let off = |a: u64, b: u64| (a as f64 - b as f64).abs() / (b.max(1) as f64);
        assert!(off(m.bytes, w.bytes) < 0.03, "bytes 차이 {:.2}%", off(m.bytes, w.bytes) * 100.0);
        assert!(off(m.files, w.files) < 0.03, "files 차이 {:.2}%", off(m.files, w.files) * 100.0);
    }
}
