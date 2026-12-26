//! 카메라가 RAW 안에 넣어 둔 JPEG 미리보기 — OS 가 모르는 기종 · 확장이 없는 Windows · Linux 에서 쓴다.
//!
//! 제조사마다 다른 구조(TIFF · ISO 상자 · 독자 형식)를 풀지 않고 JPEG 시작 표시를 훑는다. 어느 그릇이든 같은 코드로 되고, 망가진 구조에 걸릴 일이 없다.
//! JPEG 이 하나도 없으면(Phase One · Leaf 의 IIQ, Canon EOS-1D) TIFF 첫 목록의 압축하지 않은 그림을 쓴다.
// ponytail: 손실 압축 DNG 는 센서 조각도 8비트 JPEG 라, 미리보기가 그보다 작으면 조각을 집을 수 있다. 문제가 되면 TIFF 태그로 미리보기 칸만 본다.

use image::codecs::jpeg::JpegDecoder;
use image::metadata::Orientation;
use image::{DynamicImage, ImageDecoder};

use crate::tiff::Tiff;
use crate::{Picture, check_size};

/// 크기 칸(SOF)까지 따라가 볼 JPEG 조각 수. 실제 파일은 스무 개 안쪽이다.
const MAX_SEGMENTS: usize = 64;

pub(crate) fn decode(bytes: &[u8]) -> Option<Picture> {
    jpeg(bytes).or_else(|| plain(bytes))
}

/// TIFF 첫 목록의 압축하지 않은 8비트 RGB 그림.
fn plain(bytes: &[u8]) -> Option<Picture> {
    let tiff = Tiff::new(bytes)?;
    let first = usize::try_from(tiff.first()?).ok()?;
    let one = |tag| tiff.one(first, tag);
    // 차례로 압축 없음 · RGB · 색 셋
    if [one(259)?, one(262)?, one(277)?] != [1, 2, 3] || tiff.field(first, 258)? != [8, 8, 8] {
        return None;
    }
    let (width, height) = (one(256)?.try_into().ok()?, one(257)?.try_into().ok()?);
    check_size(width, height).ok()?;
    let (offsets, lengths) = (tiff.field(first, 273)?, tiff.field(first, 279)?);
    // 같은 자리를 여러 번 적은 표가 크기보다 많은 메모리를 잡게 하지 않는다.
    if offsets.len() != lengths.len() || lengths.iter().sum::<u64>() != u64::from(width) * u64::from(height) * 3 {
        return None;
    }
    let mut rgb = Vec::new();
    for (at, length) in offsets.into_iter().zip(lengths) {
        let at = usize::try_from(at).ok()?;
        rgb.extend_from_slice(bytes.get(at..at.checked_add(usize::try_from(length).ok()?)?)?);
    }
    let rgba = rgb.chunks_exact(3).flat_map(|p| [p[0], p[1], p[2], 255]).collect();
    Some(Picture { width, height, rgba, icc: None, camera_preview: true, alpha_lost: false, cut_short: false }.upright(container_orientation(bytes)))
}

fn jpeg(bytes: &[u8]) -> Option<Picture> {
    let (start, ..) = largest_jpeg(bytes)?;
    let mut jpeg = JpegDecoder::new(std::io::Cursor::new(&bytes[start..])).ok()?;
    let (width, height) = jpeg.dimensions();
    check_size(width, height).ok()?;
    let icc = jpeg.icc_profile().ok()?;
    // 미리보기는 대개 센서 방향 그대로이고 회전값은 바깥 파일에만 있다. JPEG 스스로 회전값을 들고 있으면(RAF · RW2) 그것이 맞다.
    let orientation = match jpeg.orientation().ok()? {
        Orientation::NoTransforms => container_orientation(bytes),
        own => own,
    };
    let rgba = DynamicImage::from_decoder(jpeg).ok()?.into_rgba8().into_raw();
    Some(Picture { width, height, rgba, icc, camera_preview: true, alpha_lost: false, cut_short: false }.upright(orientation))
}

/// 넓이가 가장 큰 JPEG 의 (시작, 가로, 세로).
pub(crate) fn largest_jpeg(bytes: &[u8]) -> Option<(usize, u32, u32)> {
    // PowerShot 의 CRW 는 센서 데이터도 흑백 JPEG 꼴이라 미리보기보다 커서 뽑히면 회색 무늬가 나온다(G3 · S60 등 여덟 기종 실측). 미리보기는 늘
    // 컬러다. 미리보기 칸을 찾아가지 않고 이렇게 가린다 — 뒤가 잘린 파일에는 칸을 적은 목록이 없다.
    let least_components = if ciff(bytes).is_some() { 3 } else { 1 };
    let starts = bytes.windows(3).enumerate().filter(|(_, w)| *w == [0xff, 0xd8, 0xff]).map(|(at, _)| at);
    // 상한을 넘는 것은 여기서 거른다 — 센서 데이터가 우연히 JPEG 처럼 보여 진짜 미리보기를 밀어내지 않게.
    let sized = starts.filter_map(|at| jpeg_size(&bytes[at..], least_components).filter(|&(w, h)| check_size(w, h).is_ok()).map(|(w, h)| (at, w, h)));
    // 같은 넓이면 앞의 것(`max_by_key` 는 뒤의 것을 준다).
    sized.reduce(|best, next| if area(next) > area(best) { next } else { best })
}

fn area((_, width, height): (usize, u32, u32)) -> u64 {
    u64::from(width) * u64::from(height)
}

/// `jpeg` 가 사진으로 볼 수 있고 색 성분이 `least_components` 이상인 JPEG 면 그 크기. 무손실(SOF3)과 12비트는 센서 원본이라 뺀다.
fn jpeg_size(jpeg: &[u8], least_components: u8) -> Option<(u32, u32)> {
    let be16 = |at: usize| jpeg.get(at..at + 2).map(|b| u16::from_be_bytes([b[0], b[1]]));
    let mut at = 2;
    for _ in 0..MAX_SEGMENTS {
        let (marker, length) = (be16(at)?, usize::from(be16(at + 2)?));
        match marker {
            0xffc0..=0xffc2 => {
                let (precision, components) = (*jpeg.get(at + 4)?, *jpeg.get(at + 9)?);
                let (height, width) = (be16(at + 5)?, be16(at + 7)?);
                return (precision == 8 && matches!(components, 1 | 3) && components >= least_components).then_some((width.into(), height.into()));
            }
            // 표 · 앱 정보 · 설명
            0xffc4 | 0xffdb | 0xffdd | 0xffe0..=0xffef | 0xfffe if length >= 2 => at += 2 + length,
            _ => return None,
        }
    }
    None
}

/// 바깥 파일(TIFF 계열 · ORF · CR3 · CRW)에 적힌 회전값.
fn container_orientation(bytes: &[u8]) -> Orientation {
    // CR3 은 ISO 상자라 회전값이 앞쪽 CMT1 상자 속 TIFF 에 있다.
    let head = &bytes[..bytes.len().min(1 << 16)];
    let cmt1 = head.windows(4).position(|w| w == b"CMT1").map(|at| &bytes[at + 4..]);
    // ORF 는 앞 표시만 다른 TIFF 인데 image 크레이트는 표준 표시만 안다 — 첫 칸이 든 앞머리를 떠서 표시를 바꿔 읽는다.
    let orf_as_tiff = match bytes.get(..4) {
        Some(b"IIRO" | b"IIRS") => Some([b"II*\0", &head[4..]].concat()),
        Some(b"MMOR") => Some([b"MM\0*", &head[4..]].concat()),
        _ => None,
    };
    ciff_orientation(bytes)
        .or_else(|| Orientation::from_exif_chunk(orf_as_tiff.as_deref().or(cmt1).unwrap_or(bytes)))
        .unwrap_or(Orientation::NoTransforms)
}

/// 옛 Canon CRW(CIFF)의 맨 바깥 묶음.
pub(crate) fn ciff(bytes: &[u8]) -> Option<&[u8]> {
    if bytes.starts_with(b"II") && bytes.get(6..14) == Some(b"HEAPCCDR") { bytes.get(le32(bytes, 2)?..) } else { None }
}

/// CRW 의 회전값 — 그림 속성 묶음(0x300a) 속 그림 정보(0x1810)의 열두 바이트째에 도(°)로 있다.
fn ciff_orientation(bytes: &[u8]) -> Option<Orientation> {
    let info = ciff_item(ciff_item(ciff(bytes)?, 0x300a)?, 0x1810)?;
    match le32(info, 12)? {
        90 => Some(Orientation::Rotate90),
        180 => Some(Orientation::Rotate180),
        270 => Some(Orientation::Rotate270),
        _ => None,
    }
}

/// CIFF 묶음에서 `tag` 의 내용. 묶음의 끝 네 바이트가 목록의 자리이고, 목록은 개수 뒤에 (태그, 길이, 자리) 열 바이트씩이다.
fn ciff_item(heap: &[u8], tag: u16) -> Option<&[u8]> {
    let list = heap.get(le32(heap, heap.len().checked_sub(4)?)?..)?;
    let count = u16::from_le_bytes([*list.first()?, *list.get(1)?]);
    let entry = list[2..].chunks_exact(10).take(count.into()).find(|entry| entry[..2] == tag.to_le_bytes())?;
    let (length, at) = (le32(entry, 2)?, le32(entry, 6)?);
    heap.get(at..at.checked_add(length)?)
}

pub(crate) fn le32(bytes: &[u8], at: usize) -> Option<usize> {
    usize::try_from(u32::from_le_bytes(bytes.get(at..at.checked_add(4)?)?.try_into().ok()?)).ok()
}
