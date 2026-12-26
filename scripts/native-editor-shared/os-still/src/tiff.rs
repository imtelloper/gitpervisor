//! TIFF 목록 읽기 — 카메라 RAW 는 대부분 겉이 TIFF 다.

pub(crate) struct Tiff<'a> {
    bytes: &'a [u8],
    big_endian: bool,
}

impl<'a> Tiff<'a> {
    /// 보통 TIFF 말고 ORF("RO" · "RS")와 RW2(0x55)도 겉 표시만 다르다.
    pub(crate) fn new(bytes: &'a [u8]) -> Option<Self> {
        let tiff = Self { bytes, big_endian: bytes.starts_with(b"MM") };
        ((tiff.big_endian || bytes.starts_with(b"II")) && matches!(tiff.number(2, 2)?, 42 | 0x4f52 | 0x5352 | 0x55)).then_some(tiff)
    }

    pub(crate) fn number(&self, at: usize, size: usize) -> Option<u64> {
        let raw = self.bytes.get(at..at.checked_add(size)?)?;
        let digit = |n: u64, b: &u8| n << 8 | u64::from(*b);
        Some(if self.big_endian { raw.iter().fold(0, digit) } else { raw.iter().rev().fold(0, digit) })
    }

    /// 첫 목록(IFD)의 자리.
    pub(crate) fn first(&self) -> Option<u64> {
        self.number(4, 4)
    }

    /// 목록 `ifd` 의 칸 `tag` 에 든 값들. 정수(SHORT · LONG · IFD)가 아니거나 값이 파일 밖에 있으면 없다.
    pub(crate) fn field(&self, ifd: usize, tag: u64) -> Option<Vec<u64>> {
        let (kind, value) = self.value(ifd, tag)?;
        let size = match kind {
            3 => 2,
            4 | 13 => 4,
            _ => return None,
        };
        (0..value.len() / size).map(|i| self.number(value.start + i * size, size)).collect()
    }

    /// 목록 `ifd` 의 칸 `tag` 의 종류와, 값이 있는 자리. 모르는 종류이거나 값이 파일 밖에 있으면 없다.
    pub(crate) fn value(&self, ifd: usize, tag: u64) -> Option<(u64, std::ops::Range<usize>)> {
        let count = self.number(ifd, 2)? as usize;
        let entry = (0..count).map(|i| ifd + 2 + i * 12).find(|entry| self.number(*entry, 2) == Some(tag))?;
        let kind = self.number(entry + 2, 2)?;
        let size = match kind {
            2 | 7 => 1,
            3 => 2,
            4 | 13 => 4,
            _ => return None,
        };
        let size = usize::try_from(self.number(entry + 4, 4)?).ok()?.checked_mul(size)?;
        let at = if size <= 4 { entry + 8 } else { usize::try_from(self.number(entry + 8, 4)?).ok()? };
        // 개수가 부풀려진 표에 메모리를 먼저 잡지 않는다.
        self.bytes.get(at..at.checked_add(size)?)?;
        Some((kind, at..at + size))
    }

    /// 목록 `ifd` 의 칸 `tag` 에 든 첫 값.
    pub(crate) fn one(&self, ifd: usize, tag: u64) -> Option<u64> {
        self.field(ifd, tag)?.first().copied()
    }

    /// 목록 `ifd` 의 다음 목록 자리(없으면 0). 목록이 파일 끝을 넘으면 없다.
    pub(crate) fn following(&self, ifd: usize) -> Option<u64> {
        self.number(ifd + 2 + self.number(ifd, 2)? as usize * 12, 4)
    }
}

/// 겉이 보통 TIFF 라서 표준 칸(센서 배열 · DNG 판 · RAW 압축 번호)으로는 알아볼 수 없는 카메라 RAW 면, 그런 파일이 흔히 쓰는 확장자. Phase One · Leaf 의
/// IIQ, Leaf 의 MOS, Canon EOS-1D · 1Ds 의 TIF, Kodak EasyShare 의 KDC, Kodak DCS 의 TIF 다. 놓치면 카메라가 넣어 둔 손톱 그림이 사진으로 열린다.
/// 이 카메라로 찍어 TIFF 로 내보낸 사진에도 제조사 · 기종 칸은 남으므로, 내보낸 파일에는 없는 표시만 본다.
pub fn raw_in_plain_tiff(bytes: &[u8]) -> Option<&'static str> {
    let tiff = Tiff::new(bytes)?;
    match bytes.get(8..16)? {
        b"IIIICwaR" => return Some("iiq"),
        [0xba, 0xb0, 0xac, 0xbb, ..] => return Some("tif"),
        _ => {}
    }
    let first = usize::try_from(tiff.first()?).ok()?;
    let text = |tag| tiff.value(first, tag).map_or(&b""[..], |(_, at)| &bytes[at]);
    // Leaf 가 제 정보를 담는 칸이다. 내보낸 사진에 남아 있어도 그것은 색이 셋이고, 센서 데이터는 하나다.
    if !text(34310).is_empty() && tiff.one(first, 277) == Some(1) {
        return Some("mos");
    }
    // Kodak 만 쓰는 칸에 센서 배열(32803)이라고 적혀 있다.
    if tiff.one(first, 330).and_then(|inner| tiff.one(usize::try_from(inner).ok()?, 0xfd03)) == Some(32803) {
        return Some("kdc");
    }
    let dcs = text(271).starts_with(b"KODAK") && text(272).windows(12).any(|w| w == b"FILE VERSION");
    dcs.then_some("tif")
}
