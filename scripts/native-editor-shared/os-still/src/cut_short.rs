//! 뒤가 잘린 카메라 RAW 알아보기 — 그림을 풀지 않고, 파일이 스스로 적어 둔 그림 조각의 끝이 파일 안에 있는지만 본다.
//!
//! 모르는 형식이거나 표가 이상하면 "잘리지 않았다"로 둔다. 멀쩡한 사진에 붙는 틀린 알림이 놓친 알림보다 나쁘다.

/// 따라가 볼 TIFF 목록(IFD) 수. 실제 파일은 열 개 안쪽이고, 서로 가리키는 목록에 갇히지 않게 한다.
const MAX_IFDS: usize = 64;

pub(crate) fn is_cut_short(bytes: &[u8]) -> bool {
    let end = if bytes.starts_with(b"FUJIFILMCCD-RAW") {
        raf_end(bytes)
    } else if bytes.get(4..12) == Some(b"ftypcrx ") {
        boxes_end(bytes)
    } else {
        tiff_end(bytes)
    };
    end.is_some_and(|end| end > bytes.len() as u64)
}

fn be32(bytes: &[u8], at: usize) -> Option<u64> {
    Some(u32::from_be_bytes(bytes.get(at..at.checked_add(4)?)?.try_into().ok()?).into())
}

/// Fujifilm RAF — 머리에 미리보기 · 센서 설명 · 센서 데이터의 (자리, 길이)가 차례로 있다.
fn raf_end(bytes: &[u8]) -> Option<u64> {
    [84, 92, 100].into_iter().map(|at| Some(be32(bytes, at)? + be32(bytes, at + 4)?)).collect::<Option<Vec<_>>>()?.into_iter().max()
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

struct Tiff<'a> {
    bytes: &'a [u8],
    big_endian: bool,
}

impl Tiff<'_> {
    fn number(&self, at: usize, size: usize) -> Option<u64> {
        let raw = self.bytes.get(at..at.checked_add(size)?)?;
        let digit = |n: u64, b: &u8| n << 8 | u64::from(*b);
        Some(if self.big_endian { raw.iter().fold(0, digit) } else { raw.iter().rev().fold(0, digit) })
    }

    /// 목록 칸 하나의 값들. 정수(SHORT · LONG · IFD)가 아니거나 값이 파일 밖에 있으면 없다.
    fn values(&self, entry: usize) -> Option<Vec<u64>> {
        let size = match self.number(entry + 2, 2)? {
            3 => 2,
            4 | 13 => 4,
            _ => return None,
        };
        let count = usize::try_from(self.number(entry + 4, 4)?).ok()?;
        let at = if count.checked_mul(size)? <= 4 { entry + 8 } else { usize::try_from(self.number(entry + 8, 4)?).ok()? };
        // 개수가 부풀려진 표에 메모리를 먼저 잡지 않는다.
        self.bytes.get(at..at.checked_add(count * size)?)?;
        (0..count).map(|i| self.number(at + i * size, size)).collect()
    }
}

/// TIFF 계열 — 가장 큰 그림(센서 데이터)의 띠(strip) · 타일 가운데 가장 뒤에서 끝나는 자리. 작은 그림의 자리는 보지 않는다: 갤럭시 S9 · S10 의
/// DNG 는 멀쩡한데도 손톱 그림의 길이가 두 배로 적혀 파일 끝을 넘고(실측), 손톱 그림만 잘린 사진은 온전하다.
fn tiff_end(bytes: &[u8]) -> Option<u64> {
    let tiff = Tiff { bytes, big_endian: bytes.starts_with(b"MM") };
    // 보통 TIFF 말고 ORF("RO" · "RS")와 RW2(0x55)도 겉 표시만 다르다.
    if !(tiff.big_endian || bytes.starts_with(b"II")) || !matches!(tiff.number(2, 2)?, 42 | 0x4f52 | 0x5352 | 0x55) {
        return None;
    }
    let mut largest = None;
    let mut ifds = vec![tiff.number(4, 4)?];
    let mut next = 0;
    while next < ifds.len().min(MAX_IFDS) {
        let ifd = usize::try_from(ifds[next]).ok()?;
        next += 1;
        let Some(count) = tiff.number(ifd, 2).map(|n| n as usize) else { continue };
        let entries = ifd + 2;
        let field = |tag: u64| (0..count).map(|i| entries + i * 12).find(|e| tiff.number(*e, 2) == Some(tag)).and_then(|e| tiff.values(e));
        // 목록 자체가 파일 끝을 넘으면 그 안의 값은 믿지 않는다.
        let Some(following) = tiff.number(entries + count * 12, 4) else { continue };
        ifds.extend(field(330).into_iter().flatten().take(MAX_IFDS).chain([following]).filter(|at| *at != 0));
        let one = |tag: u64| field(tag).and_then(|v| v.first().copied());
        // 압축하지 않았을 때의 바이트 수. 옛 Hasselblad 3FR 과 Panasonic DMC-L10 은 압축해 놓고 길이 칸에 이 값을 적는다(실측) — 그런 길이는
        // 믿지 않는다. Panasonic 은 크기를 제 칸(2 · 3)에 적고 풀면 픽셀마다 두 바이트다.
        let plain = one(256).zip(one(257)).zip(one(258)).map(|((w, h), bits)| [h, bits, one(277).unwrap_or(1)].into_iter().fold(w, u64::saturating_mul) / 8);
        let plain = plain.filter(|_| one(259).is_some_and(|compression| compression != 1));
        let panasonic = one(2).zip(one(3)).filter(|_| one(0x0b) == Some(34316));
        let plain = plain.or(panasonic.map(|(w, h)| w.saturating_mul(h).saturating_mul(2)));
        for (offsets, lengths) in [(273, 279), (324, 325)] {
            let (Some(offsets), Some(lengths)) = (field(offsets), field(lengths)) else { continue };
            if offsets.len() == lengths.len() && !plain.is_some_and(|size| lengths.contains(&size)) {
                // 비워 둔 칸(0, 0xffffffff)은 자리가 아니다.
                let pieces = offsets.iter().zip(&lengths).filter(|(at, length)| !matches!(**at, 0 | 0xffff_ffff) && **length != 0);
                largest = largest.max(pieces.map(|(at, length)| at + length).max().map(|end| (lengths.iter().sum::<u64>(), end)));
            }
        }
        // Panasonic RW2 는 띠 자리를 비워 두고 센서 데이터 자리(0x118)만 적는다. 길이 칸(279)은 0 이거나 틀려서(실측) 크기로 센다 —
        // 이 압축은 12비트 열네 픽셀을 늘 열여섯 바이트에 담는다. 새 기종의 가변 길이 압축은 세지 않는다.
        if let (Some(at), Some(34316), Some(12), Some(4), Some(width), Some(height)) = (one(0x118), one(0x0b), one(0x0a), one(0x2d), one(2), one(3)) {
            let size = width.checked_mul(height)?.checked_mul(8)? / 7;
            largest = largest.max(Some((size, at.checked_add(size)?)));
        }
    }
    largest.map(|(_, end)| end)
}
