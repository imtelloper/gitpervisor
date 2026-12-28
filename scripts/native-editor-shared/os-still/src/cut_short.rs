//! 뒤가 잘린 카메라 RAW 알아보기 — 그림을 풀지 않고, 파일이 스스로 적어 둔 그림 조각의 끝 · 목록이 파일 안에 있는지만 본다.
//!
//! 모르는 형식이거나 표가 이상하면 "잘리지 않았다"로 둔다. 멀쩡한 사진에 붙는 틀린 알림이 놓친 알림보다 나쁘다.

use crate::preview::{ciff, le32};
use crate::tiff::{Tiff, raw_in_plain_tiff};

/// 따라가 볼 TIFF 목록(IFD) 수. 실제 파일은 열 개 안쪽이고, 서로 가리키는 목록에 갇히지 않게 한다.
const MAX_IFDS: usize = 64;

pub(crate) fn is_cut_short(bytes: &[u8]) -> bool {
    // 이 둘은 맨 끝에 목록이 있고, 그 목록의 자리가 목록 바로 뒤에 적혀 있다.
    if let Some(heap) = ciff(bytes) {
        return !crw_has_its_list(heap);
    }
    if bytes.starts_with(b"FOVb") {
        return !x3f_has_its_list(bytes);
    }
    let end = if bytes.starts_with(b"FUJIFILMCCD-RAW") {
        raf_end(bytes)
    } else if bytes.starts_with(b"\0MRM") {
        mrw_end(bytes)
    } else if bytes.get(4..12) == Some(b"ftypcrx ") {
        boxes_end(bytes)
    } else if bytes.starts_with(&[0xff, 0xd8]) {
        pi_end(bytes)
    } else if bytes.get(8..12) == Some(&[0xba, 0xb0, 0xac, 0xbb]) {
        canon_1d_end(bytes)
    } else if raw_in_plain_tiff(bytes) == Some("kdc") {
        kdc_end(bytes)
    } else {
        tiff_end(bytes)
    };
    end.is_some_and(|end| end > bytes.len() as u64)
}

fn be32(bytes: &[u8], at: usize) -> Option<u64> {
    Some(u32::from_be_bytes(bytes.get(at..at.checked_add(4)?)?.try_into().ok()?).into())
}

/// Canon CRW — 바깥 묶음의 목록(칸 수 두 바이트, 칸마다 열 바이트) 뒤에 그 자리가 묶음의 시작부터 센 값으로 있다. 누가 뒤에 다른 것을 덧붙인
/// 파일도 있을 수 있어 맨 끝만 보지 않는다.
fn crw_has_its_list(heap: &[u8]) -> bool {
    let list_ends_at = |end: usize| {
        let list = le32(heap, end)?;
        let count = u16::from_le_bytes(heap.get(list..list.checked_add(2)?)?.try_into().ok()?);
        Some(count != 0 && list + 2 + usize::from(count) * 10 == end)
    };
    (0..heap.len()).any(|end| list_ends_at(end) == Some(true))
}

/// Sigma X3F — `SECd` 로 시작하는 목록(칸 수는 여덟 바이트 뒤, 칸마다 열두 바이트).
fn x3f_has_its_list(bytes: &[u8]) -> bool {
    let points_back = |list: usize| le32(bytes, le32(bytes, list + 8)?.checked_mul(12)?.checked_add(list + 12)?).map(|at| at == list);
    bytes.windows(4).enumerate().any(|(at, mark)| mark == b"SECd" && points_back(at) == Some(true))
}

/// Minolta MRW — 머리(길이는 4)의 첫 칸 `PRD` 에 센서의 세로 · 가로와 픽셀마다 쓰는 비트 수가 있고, 압축하지 않은 센서 데이터가 머리 뒤에 붙는다.
fn mrw_end(bytes: &[u8]) -> Option<u64> {
    let [height, width] = [24, 26].map(|at| Some(be32(bytes, at)? >> 16));
    let bits = (bytes.get(8..12)? == b"\0PRD").then_some(u64::from(*bytes.get(32)?))?;
    Some(8 + be32(bytes, 4)? + height? * width? * bits / 8)
}

/// Fujifilm RAF — 머리에 미리보기 · 센서 설명 · 센서 데이터의 (자리, 길이)가 차례로 있고, 화소가 두 벌인 기종은 둘째 벌의 것이 더 있다(없으면 0).
fn raf_end(bytes: &[u8]) -> Option<u64> {
    [84, 92, 100, 128].into_iter().map(|at| Some(be32(bytes, at)? + be32(bytes, at + 4)?)).collect::<Option<Vec<_>>>()?.into_iter().max()
}

/// Canon CR3 — 맨 바깥 상자를 길이만큼 건너뛴다. 센서 데이터가 든 상자가 맨 뒤에 있다.
fn boxes_end(bytes: &[u8]) -> Option<u64> {
    let mut at = 0u64;
    while at < bytes.len() as u64 {
        let here = usize::try_from(at).ok()?;
        let kind = bytes.get(here + 4..here + 8)?;
        let size = match be32(bytes, here)? {
            1 => (be32(bytes, here + 8)? << 32) + be32(bytes, here + 12)?,
            size => size,
        };
        // 길이 0 은 "파일 끝까지"라 잘렸는지 알 수 없다.
        if size < 8 || !kind.iter().all(|c| c.is_ascii_graphic() || *c == b' ') {
            return None;
        }
        at = at.checked_add(size)?;
    }
    Some(at)
}

/// 라즈베리파이 카메라의 `.raw` — JPEG 바로 뒤에 `@BRCM` 으로 시작하는 32KB 머리와 압축하지 않은 센서 데이터가 붙는다. 줄 길이는 서른둘, 줄 수는 열여섯의
/// 배수로 올린다(센서 세 가지의 공개 견본 일곱으로 확인한 셈). 머리까지 잘리면 보통 JPEG 와 같아 알 수 없다.
fn pi_end(bytes: &[u8]) -> Option<u64> {
    let head = bytes.windows(7).position(|w| w == b"\xff\xd9@BRCM")? + 3;
    let number = |at: usize| Some(u64::from(u16::from_le_bytes(bytes.get(head + at..head + at + 2)?.try_into().ok()?)));
    let (width, height) = (number(208)? + number(212)?, number(210)? + number(214)?);
    let bits = match bytes.get(head + 245)? {
        3 => 10,
        4 => 12,
        _ => return None,
    };
    Some(head as u64 + 32_768 + (width * bits).div_ceil(8).next_multiple_of(32) * height.next_multiple_of(16))
}

/// Canon EOS-1D · 1Ds — 제조사 정보에 센서 데이터(0x81)와, 있으면 그 뒤의 미리보기(0x82) 자리만 있다. 둘 다 JPEG 이라 끝 표시가 있어야 온전하다.
fn canon_1d_end(bytes: &[u8]) -> Option<u64> {
    let tiff = Tiff::new(bytes)?;
    let exif = usize::try_from(tiff.one(usize::try_from(tiff.first()?).ok()?, 0x8769)?).ok()?;
    let maker = tiff.value(exif, 0x927c)?.1.start;
    let last = [0x81, 0x82].into_iter().filter_map(|tag| tiff.one(maker, tag)).max()?;
    let ends = bytes.get(usize::try_from(last).ok()?..).is_some_and(|jpeg| jpeg.windows(2).any(|w| w == [0xff, 0xd9]));
    Some(if ends { 0 } else { u64::MAX })
}

/// Kodak EasyShare KDC — 센서 데이터 뒤, 파일 끝에 큰 미리보기가 있고 첫 목록에 그 자리와 길이가 있다. 센서 데이터의 길이는 어디에도 없다.
fn kdc_end(bytes: &[u8]) -> Option<u64> {
    let tiff = Tiff::new(bytes)?;
    let first = usize::try_from(tiff.first()?).ok()?;
    Some(tiff.one(first, 513)? + tiff.one(first, 514)?)
}

/// TIFF 계열 — 가장 큰 그림(센서 데이터)의 띠(strip) · 타일 가운데 가장 뒤에서 끝나는 자리. 작은 그림의 자리는 보지 않는다: 갤럭시 S9 · S10 의
/// DNG 는 멀쩡한데도 손톱 그림의 길이가 두 배로 적혀 파일 끝을 넘고(실측), 손톱 그림만 잘린 사진은 온전하다.
fn tiff_end(bytes: &[u8]) -> Option<u64> {
    let tiff = Tiff::new(bytes)?;
    // Phase One · Leaf 는 센서 데이터 뒤, 파일 끝에 목록이 있다. 터무니없이 먼 자리는 잘린 것이 아니라 틀린 표다.
    let missing = |at: &u64| (bytes.len() as u64..=crate::MAX_BYTES as u64).contains(at);
    let mut largest = None;
    let mut ifds = vec![tiff.first()?];
    if missing(&ifds[0]) {
        return Some(ifds[0] + 1);
    }
    let mut next = 0;
    while next < ifds.len().min(MAX_IFDS) {
        let ifd = usize::try_from(ifds[next]).ok()?;
        next += 1;
        let field = |tag: u64| tiff.field(ifd, tag);
        // 목록 자체가 파일 끝을 넘으면 그 안의 값은 믿지 않는다.
        let Some(following) = tiff.following(ifd) else { continue };
        let inner = field(330).unwrap_or_default();
        if let Some(at) = inner.iter().find(|at| missing(at)) {
            return Some(at + 1);
        }
        ifds.extend(inner.into_iter().take(MAX_IFDS).chain([following]).filter(|at| *at != 0));
        let one = |tag: u64| tiff.one(ifd, tag);
        // 압축하지 않았을 때의 바이트 수. 옛 Hasselblad 3FR 과 Panasonic DMC-L10 은 압축해 놓고 길이 칸에 이 값을 적는다(실측) — 그런 길이는
        // 믿지 않는다. 그래서 3FR 은 데이터가 통째로 없을 때만 안다. 3FR 의 압축은 7(JPEG)이다. 다른 번호는 삼성 NX10 계열처럼 정말 그 길이로 담은 것이다. Panasonic 은 크기를 제 칸(2 · 3)에
        // 적고 풀면 픽셀마다 두 바이트다.
        let plain = one(256).zip(one(257)).zip(one(258)).map(|((w, h), bits)| [h, bits, one(277).unwrap_or(1)].into_iter().fold(w, u64::saturating_mul) / 8);
        let plain = plain.filter(|_| one(259) == Some(7));
        let panasonic = one(2).zip(one(3)).filter(|_| one(0x0b) == Some(34316));
        let plain = plain.or(panasonic.map(|(w, h)| w.saturating_mul(h).saturating_mul(2)));
        for (offsets, lengths) in [(273, 279), (324, 325)] {
            let (Some(offsets), Some(lengths)) = (field(offsets), field(lengths)) else { continue };
            if plain.is_some_and(|size| lengths.contains(&size)) {
                if missing(offsets.first()?) {
                    return Some(u64::MAX);
                }
            } else if offsets.len() == lengths.len() {
                // 비워 둔 칸(0, 0xffffffff)은 자리가 아니다.
                let pieces = offsets.iter().zip(&lengths).filter(|(at, length)| !matches!(**at, 0 | 0xffff_ffff) && **length != 0);
                largest = largest.max(pieces.map(|(at, length)| at + length).max().map(|end| (lengths.iter().sum::<u64>(), end)));
            }
        }
        // Panasonic RW2 는 띠 자리를 비워 두고 센서 데이터 자리(0x118, DMC-L10 은 띠 자리)만 적는다. 길이 칸(279)은 0 이거나 틀려서(실측) 크기로
        // 센다 — 열여섯 바이트에 담는 픽셀 수가 (비트 수, 압축 판)마다 정해져 있다(GF1 부터 S5 까지 공개 견본으로 잰 값). 모르는 판은 세지 않는다.
        let pixels = match (one(0x0a), one(0x2d)) {
            (Some(12), Some(3 | 4 | 6)) => 14,
            (Some(12), Some(5)) => 10,
            (Some(14), Some(5 | 7)) => 9,
            (Some(14), Some(6)) => 11,
            (_, Some(8)) => {
                largest = largest.max(rw2_columns_end(&tiff, ifd).map(|end| (u64::MAX, end)));
                continue;
            }
            _ => continue,
        };
        if let (Some(at), Some(width), Some(height)) = (one(0x118).or_else(|| one(273)), one(2), one(3)) {
            let size = width.checked_mul(height)?.checked_mul(16)? / pixels;
            largest = largest.max(Some((size, at.checked_add(size)?)));
        }
    }
    largest.map(|(_, end)| end)
}

/// 새 Panasonic(GH6 · S5M2 부터) — 센서를 세로로 잘라 따로 압축하고, 칸 0x44 에 (개수, 자리…)를, 0x46 에 (개수, 비트로 센 길이…)를 적는다.
fn rw2_columns_end(tiff: &Tiff<'_>, ifd: usize) -> Option<u64> {
    let list = |tag| {
        let (_, value) = tiff.value(ifd, tag)?;
        let count = tiff.number(value.start, 2)? as usize;
        (2 + count * 4 <= value.len()).then(|| (0..count).map(|i| tiff.number(value.start + 2 + i * 4, 4)).collect::<Option<Vec<_>>>())?
    };
    list(0x44)?.into_iter().zip(list(0x46)?).map(|(at, bits)| at + bits.div_ceil(8)).max()
}
