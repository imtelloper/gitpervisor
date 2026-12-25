use image::codecs::jpeg::JpegEncoder;

use super::*;

/// `width` × `height` 단색 JPEG.
fn jpeg(width: u32, height: u32, rgb: [u8; 3]) -> Vec<u8> {
    let mut out = Vec::new();
    let pixels = rgb.repeat((width * height) as usize);
    JpegEncoder::new(&mut out).encode(&pixels, width, height, image::ExtendedColorType::Rgb8).expect("jpeg");
    out
}

/// TIFF 칸 하나: (태그, 형, 값 바이트). 형 3 = SHORT, 4 = LONG, 5 = RATIONAL, 10 = SRATIONAL.
type Entry = (u16, u16, Vec<u8>);

fn shorts(tag: u16, values: &[u16]) -> Entry {
    (tag, 3, values.iter().flat_map(|v| v.to_le_bytes()).collect())
}

fn longs(tag: u16, values: &[usize]) -> Entry {
    (tag, 4, values.iter().flat_map(|v| (*v as u32).to_le_bytes()).collect())
}

/// `out` 끝에 IFD 하나를 쓰고 그 자리를 돌려준다.
fn write_ifd(out: &mut Vec<u8>, mut entries: Vec<Entry>) -> usize {
    entries.sort_by_key(|e| e.0);
    let at = out.len();
    let mut spill_at = at + 2 + 12 * entries.len() + 4;
    let mut spill = Vec::new();
    out.extend((entries.len() as u16).to_le_bytes());
    for (tag, kind, mut value) in entries {
        let size = match kind {
            1 | 2 => 1,
            3 => 2,
            4 => 4,
            _ => 8,
        };
        out.extend(tag.to_le_bytes());
        out.extend(kind.to_le_bytes());
        out.extend(((value.len() / size) as u32).to_le_bytes());
        if value.len() <= 4 {
            value.resize(4, 0);
            out.extend(value);
        } else {
            out.extend((spill_at as u32).to_le_bytes());
            value.resize(value.len().next_multiple_of(4), 0);
            spill_at += value.len();
            spill.extend(value);
        }
    }
    out.extend([0; 4]);
    out.extend(spill);
    at
}

/// 비율 자리(`x`, `y` = 0 ~ 1)의 픽셀.
fn at(p: &Picture, x: f64, y: f64) -> [u8; 4] {
    let i = ((f64::from(p.height) * y) as usize * p.width as usize + (f64::from(p.width) * x) as usize) * 4;
    p.rgba[i..i + 4].try_into().expect("four bytes")
}

#[test]
fn the_largest_embedded_jpeg_is_the_preview_and_stands_upright() {
    // 회전 6(시계 방향 90도)인 TIFF 겉에 작은 그림 · 큰 그림 · 그보다 큰 무손실 조각(센서 원본)
    let mut raw = b"II*\0\0\0\0\0".to_vec();
    let ifd = write_ifd(&mut raw, vec![shorts(274, &[6])]);
    raw[4..8].copy_from_slice(&(ifd as u32).to_le_bytes());
    raw.extend(jpeg(16, 8, [0, 0, 200]));
    raw.extend([0xff, 0xd8, 0xff, 0x12, 0xff]);
    raw.extend(jpeg(96, 64, [0, 200, 0]));
    let mut lossless = jpeg(200, 200, [0, 0, 0]);
    let sof = lossless.windows(2).position(|w| w == [0xff, 0xc0]).expect("SOF0");
    lossless[sof + 1] = 0xc3;
    raw.extend(lossless);

    let p = preview::decode(&raw).expect("a preview");
    assert_eq!((p.width, p.height, p.camera_preview), (64, 96, true));
    let [r, g, b, a] = at(&p, 0.5, 0.5);
    assert!(r < 20 && g > 180 && b < 20 && a == 255, "{:?}", (r, g, b, a));

    // ORF: 앞 표시만 다른 TIFF 다.
    raw[..4].copy_from_slice(b"IIRO");
    assert_eq!(preview::decode(&raw).map(|p| (p.width, p.height)), Some((64, 96)));

    // CR3: 회전값이 CMT1 상자 속 TIFF 에 있다.
    let mut cr3 = b"\0\0\0\x18ftypcrx \0\0\0\x01crx isom\0\0\0\x2aCMT1".to_vec();
    let mut cmt1 = b"II*\0\x08\0\0\0".to_vec();
    write_ifd(&mut cmt1, vec![shorts(274, &[8])]);
    cr3.extend(cmt1);
    cr3.extend(jpeg(96, 64, [0, 200, 0]));
    assert_eq!(preview::decode(&cr3).map(|p| (p.width, p.height)), Some((64, 96)));

    // CRW: 회전값(도)이 CIFF 묶음 속 묶음에 있다. 270도로 돌리면 왼쪽 끝이 아래로 간다.
    let mut half = image::RgbImage::from_pixel(96, 64, image::Rgb([0, 0, 200]));
    (0..64).for_each(|y| (0..48).for_each(|x| half.put_pixel(x, y, image::Rgb([200, 0, 0]))));
    let mut picture = Vec::new();
    JpegEncoder::new(&mut picture).encode_image(&half).expect("jpeg");
    for (degrees, size, top) in [(0, (96, 64), None), (90, (64, 96), Some(0)), (180, (96, 64), None), (270, (64, 96), Some(2))] {
        let p = preview::decode(&crw(degrees, &picture)).expect("a preview");
        assert_eq!((p.width, p.height), size, "{degrees}");
        if let Some(strong) = top {
            assert!(at(&p, 0.5, 0.2)[strong] > 150, "{degrees}: {:?}", at(&p, 0.5, 0.2));
        }
    }
    // 끝이 없으면 목록도 없다. 미리보기가 남아 있으면 그것이고, 센서 데이터만 남았으면 그림이 없는 것이다.
    let whole = crw(0, &picture);
    assert_eq!(preview::decode(&whole[..whole.len() - 1]).map(|p| (p.width, p.height)), Some((96, 64)));
    let before_preview = whole.windows(picture.len()).position(|w| w == picture).expect("the preview");
    assert!(preview::decode(&whole[..before_preview]).is_none());
}

/// CIFF 묶음 하나: 내용들 뒤에 목록, 맨 끝에 목록의 자리.
fn ciff_heap(items: &[(u16, &[u8])]) -> Vec<u8> {
    let mut heap: Vec<u8> = items.iter().flat_map(|(_, content)| content.iter().copied()).collect();
    let list = heap.len() as u32;
    heap.extend((items.len() as u16).to_le_bytes());
    let mut at = 0u32;
    for (tag, content) in items {
        heap.extend(tag.to_le_bytes());
        heap.extend((content.len() as u32).to_le_bytes());
        heap.extend(at.to_le_bytes());
        at += content.len() as u32;
    }
    heap.extend(list.to_le_bytes());
    heap
}

/// `preview` 가 든 Canon CRW — PowerShot 처럼 센서 데이터가 그보다 큰 흑백 JPEG 꼴이다. 그림 정보는 가로 · 세로 · 픽셀 비율 · 회전(도) 순서다.
fn crw(degrees: u32, preview: &[u8]) -> Vec<u8> {
    let info = [96, 64, 1f32.to_bits(), degrees].map(u32::to_le_bytes).concat();
    let properties = ciff_heap(&[(0x0805, b"note"), (0x1810, &info)]);
    let mut sensor = Vec::new();
    JpegEncoder::new(&mut sensor).encode_image(&image::GrayImage::from_pixel(200, 100, image::Luma([128]))).expect("jpeg");
    [&b"II\x1a\0\0\0HEAPCCDR\0\0\0\0\0\0\0\0\0\0\0\0"[..], &ciff_heap(&[(0x2005, &sensor), (0x2007, preview), (0x300a, &properties)])].concat()
}

/// 첫 목록에는 작은 그림, 딸린 목록에는 센서 조각 둘과 미리보기가 있는 카메라 TIFF.
fn camera_tiff() -> Vec<u8> {
    camera_tiff_with_small_picture(8, 300)
}

/// [`camera_tiff`] 의 작은 그림이 `small` 에 `length` 바이트로 적혀 있다.
fn camera_tiff_with_small_picture(small: usize, length: usize) -> Vec<u8> {
    let mut out = b"II*\0\0\0\0\0".to_vec();
    out.extend([9; 300]);
    let preview = jpeg(96, 64, [0, 200, 0]);
    out.extend(&preview);
    let ifds = out.len();
    let sensor = ifds + 1000;
    let sensor_ifd = write_ifd(&mut out, vec![longs(273, &[sensor, sensor + 4000]), longs(279, &[4000, 4000]), shorts(262, &[32803])]);
    let first_ifd = write_ifd(&mut out, vec![longs(273, &[small]), longs(279, &[length]), longs(330, &[sensor_ifd])]);
    out[4..8].copy_from_slice(&(first_ifd as u32).to_le_bytes());
    out.resize(sensor + 8000, 0);
    out
}

#[test]
fn a_raw_file_whose_end_is_missing_says_so_and_a_whole_one_does_not() {
    use cut_short::is_cut_short;
    let raf = {
        let mut out = b"FUJIFILMCCD-RAW 0201".to_vec();
        out.resize(84, 0);
        out.extend([148u32, 100, 248, 52, 300, 4000].map(u32::to_be_bytes).concat());
        out.resize(4300, 0);
        out
    };
    let cr3 = {
        let mut out = b"\0\0\0\x18ftypcrx \0\0\0\x01crx isom".to_vec();
        out.extend(b"\0\0\0\x10moov\0\0\0\0\0\0\0\0");
        // 센서 데이터 상자는 길이를 여덟 바이트로 적는다.
        out.extend(b"\0\0\0\x01mdat\0\0\0\0\0\0\x10\0");
        out.resize(24 + 16 + 4096, 0);
        out
    };
    let rw2 = {
        // 띠 자리는 비어 있고 길이는 틀렸다 — 실제 카메라가 그렇게 쓴다.
        let entries = |at: usize| {
            vec![shorts(2, &[140]), shorts(3, &[50]), shorts(0x0a, &[12]), shorts(0x0b, &[34316]), shorts(0x2d, &[4]), longs(273, &[0xffff_ffff]), longs(279, &[9_999_999]), longs(0x118, &[at])]
        };
        let mut out = b"IIU\0\x08\0\0\0".to_vec();
        write_ifd(&mut out, entries(512));
        out.resize(512 + 8000, 0);
        out
    };
    let mut orf = camera_tiff();
    orf[..4].copy_from_slice(b"IIRO");
    for (name, whole) in [("tiff", camera_tiff()), ("orf", orf), ("raf", raf), ("cr3", cr3), ("rw2", rw2)] {
        assert!(!is_cut_short(&whole), "{name}");
        assert!(!is_cut_short(&[&whole[..], b"padding"].concat()), "{name} with something behind it");
        for kept in [whole.len() - 1, whole.len() * 3 / 4] {
            assert!(is_cut_short(&whole[..kept]), "{name} cut to {kept} of {}", whole.len());
        }
    }
}

#[test]
fn a_raw_table_that_makes_no_sense_is_not_a_cut_file() {
    let with = |entries: Vec<Entry>| {
        let mut out = b"II*\0\x08\0\0\0".to_vec();
        write_ifd(&mut out, entries);
        out.resize(4096, 0);
        out
    };
    let odd = [
        with(vec![longs(273, &[0xffff_ffff]), longs(279, &[500])]),
        with(vec![longs(273, &[0]), longs(279, &[99_999])]),
        with(vec![longs(273, &[3000, 9000]), longs(279, &[500])]),
        with(vec![longs(273, &[99_999]), (279, 2, b"abcd".to_vec())]),
        with(vec![longs(273, &[99_999])]),
        // 압축한 조각의 길이 칸에 풀었을 때 크기(200 × 50 × 2)가 적혀 있다.
        with(vec![shorts(256, &[200]), shorts(257, &[50]), shorts(258, &[16]), shorts(259, &[7]), longs(273, &[512]), longs(279, &[20_000])]),
        // Panasonic DMC-L10 도 그렇게 적는다 — 크기와 압축은 제 칸에 있다.
        with(vec![shorts(2, &[200]), shorts(3, &[50]), shorts(0x0a, &[12]), shorts(0x0b, &[34316]), shorts(0x2d, &[3]), longs(273, &[512]), longs(279, &[20_000])]),
        // 갤럭시 S9 · S10: 센서 데이터는 온전하고, 그 뒤 손톱 그림의 길이만 파일 끝을 넘게 적혀 있다.
        camera_tiff_with_small_picture(9000, 7000),
        // 딸린 목록이 엉뚱한 곳을 가리킨다.
        with(vec![longs(330, &[0xffff_fff0, 2000])]),
        b"II*\0\xff\xff\xff\xff".to_vec(),
        b"FUJIFILMCCD-RAW 0201".to_vec(),
        b"\0\0\0\x18ftypcrx \0\0\0\x01crx isom\xff\xff\xff\xff\x01\x02\x03\x04".to_vec(),
        b"\0\0\0\x18ftypcrx \0\0\0\x01crx isom\0\0\0\0mdat".to_vec(),
        crw(90, &jpeg(16, 8, [9; 3])),
    ];
    for (i, bytes) in odd.iter().enumerate() {
        assert!(!cut_short::is_cut_short(bytes), "{i}");
    }
}

/// OS 디코더가 거절하는 파일이라 어느 시스템에서나 미리보기로 열린다.
#[test]
fn an_opened_raw_photo_tells_that_its_file_is_cut() {
    let whole = camera_tiff();
    let shown = |bytes: &[u8]| decode(bytes, "a.nef").map(|p| (p.width, p.height, p.camera_preview, p.cut_short, p.alpha_lost));
    assert_eq!(shown(&whole), Ok((96, 64, true, false, false)));
    assert_eq!(shown(&whole[..whole.len() - 3000]), Ok((96, 64, true, true, false)));
}

#[test]
fn only_the_standard_names_tell_of_a_transparency() {
    for name in ["urn:mpeg:mpegB:cicp:systems:auxiliary:alpha\0", "urn:mpeg:hevc:2015:auxid:1\0"] {
        assert!(names_alpha(format!("ftypmif1 auxC{name}").as_bytes()), "{name}");
    }
    // 깊이 그림 · 애플의 밝기 보탬 그림
    for name in ["urn:mpeg:hevc:2015:auxid:2\0", "urn:mpeg:mpegB:cicp:systems:auxiliary:depth\0", "urn:com:apple:photo:2020:aux:hdrgainmap\0", "urn:mpeg:hevc:2015:auxid:11\0"] {
        assert!(!names_alpha(format!("ftypmif1 auxC{name}").as_bytes()), "{name}");
    }
}

#[test]
fn a_picture_the_system_cannot_open_says_so() {
    for (name, bytes) in [("a.nef", &b""[..]), ("a.nef", b"II"), ("a", b"II*\0\xff\xff\xff\xff"), ("a.dng", b"II*\0\x08\0\0\0\0\0"), ("a.heic", b"\0\0\0\x18ftypheic\0\0\0\0mif1heic")] {
        assert!(matches!(decode(bytes, name), Err(Error::CannotOpen(_))), "{name} {bytes:?}");
    }
    // HEIF 속 손톱 그림은 사진 대신 내놓지 않는다.
    let mut heic = b"\0\0\0\x18ftypheic\0\0\0\0mif1heic".to_vec();
    heic.extend(jpeg(96, 64, [0, 200, 0]));
    assert!(decode(&heic, "a.heic").is_err());
}

#[test]
fn sizes_past_the_limits_are_refused_before_any_pixels() {
    assert_eq!(check_size(MAX_SIDE + 1, 1), Err(Error::TooLarge));
    assert_eq!(check_size(MAX_SIDE, MAX_SIDE), Err(Error::TooLarge));
    assert!(matches!(check_size(0, 5), Err(Error::CannotOpen(_))));
    assert_eq!(check_size(1 << 14, 1 << 14), Ok(()));
    // 크기 칸만 부풀린 작은 JPEG — 뒤에 있는 진짜 미리보기를 가리지도 않는다.
    let mut bomb = jpeg(16, 16, [9, 9, 9]);
    let sof = bomb.windows(2).position(|w| w == [0xff, 0xc0]).expect("SOF0");
    bomb[sof + 5..sof + 9].fill(0xff);
    assert!(preview::decode(&bomb).is_none());
    bomb.extend(jpeg(96, 64, [0, 200, 0]));
    assert_eq!(preview::decode(&bomb).map(|p| (p.width, p.height)), Some((96, 64)));
}

/// 고정 씨앗의 난수(xorshift) — 실패한 회차를 그대로 다시 만들 수 있다.
fn next(seed: &mut u64) -> usize {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 7;
    *seed ^= *seed << 17;
    (*seed >> 8) as usize
}

/// `whole` 의 바이트 1 ~ 8개를 바꾸고 넷에 한 번은 뒤를 자른다.
fn damaged(whole: &[u8], seed: &mut u64) -> Vec<u8> {
    let mut bytes = whole.to_vec();
    for _ in 0..=next(seed) % 8 {
        let i = next(seed) % bytes.len();
        bytes[i] = next(seed) as u8;
    }
    if next(seed).is_multiple_of(4) {
        bytes.truncate(next(seed) % bytes.len());
    }
    bytes
}

#[test]
fn damaged_files_never_panic_the_preview_reader() {
    let mut whole = b"II*\0\0\0\0\0".to_vec();
    let ifd = write_ifd(&mut whole, vec![shorts(274, &[6])]);
    whole[4..8].copy_from_slice(&(ifd as u32).to_le_bytes());
    whole.extend(jpeg(16, 8, [0, 0, 200]));
    whole.extend(jpeg(40, 24, [200, 90, 30]));
    let mut seed = 0x5eed_0001;
    for (whole, times) in [(whole, 20_000), (camera_tiff(), 2000), (crw(90, &jpeg(40, 24, [200, 90, 30])), 2000)] {
        for _ in 0..times {
            let bytes = damaged(&whole, &mut seed);
            let _ = cut_short::is_cut_short(&bytes);
            // 크기 칸이 부풀려진 것은 풀기까지 하지 않는다 — 상한 안이라 메모리만 1GiB 씩 잡아 시험이 느려진다.
            if preview::largest_jpeg(&bytes).is_none_or(|(_, w, h)| u64::from(w) * u64::from(h) < 1 << 16) {
                let _ = preview::decode(&bytes);
            }
        }
    }
}

/// Windows 는 이미지 확장이 있어야 하고 macOS 는 아직 돌려 본 적이 없어, JPEG 하나 말고는 평소에 건너뛴다 — `cargo test -- --ignored`.
#[cfg(any(windows, target_os = "macos"))]
mod system_decoders {
    use super::*;

    fn long(tag: u16, value: usize) -> Entry {
        (tag, 4, (value as u32).to_le_bytes().to_vec())
    }

    fn rationals(tag: u16, kind: u16, values: &[i32]) -> Entry {
        (tag, kind, values.iter().flat_map(|v| [*v, 10_000]).flat_map(i32::to_le_bytes).collect())
    }

    const SENSOR: (usize, usize) = (256, 192);

    /// 첫 칸은 48×36 미리보기(빨강), 센서 원본(256×192, 왼쪽만 밝다)은 딸린 칸에 있는 DNG — 카메라가 쓰는 배치 그대로다.
    fn dng(orientation: u16, sensor_compression: u16) -> Vec<u8> {
        let (w, h) = SENSOR;
        let mut out = b"II*\0\0\0\0\0".to_vec();
        let preview_at = out.len();
        out.extend([200u8, 0, 0].repeat(48 * 36));
        let sensor_at = out.len();
        out.extend((0..h).flat_map(|_| 0..w).flat_map(|x| if x < w / 2 { 50_000u16 } else { 500 }.to_le_bytes()));
        let sensor = vec![
            long(254, 0),
            long(256, w),
            long(257, h),
            shorts(258, &[16]),
            shorts(259, &[sensor_compression]),
            shorts(262, &[32803]),
            long(273, sensor_at),
            shorts(277, &[1]),
            long(278, h),
            long(279, w * h * 2),
            shorts(33421, &[2, 2]),
            (33422, 1, vec![0, 1, 1, 2]),
            long(50717, 65535),
        ];
        let sensor_ifd = write_ifd(&mut out, sensor);
        let first = vec![
            long(254, 1),
            long(256, 48),
            long(257, 36),
            shorts(258, &[8, 8, 8]),
            shorts(259, &[1]),
            shorts(262, &[2]),
            (271, 2, b"Test\0".to_vec()),
            (272, 2, b"Camera\0".to_vec()),
            long(273, preview_at),
            shorts(274, &[orientation]),
            shorts(277, &[3]),
            long(278, 36),
            long(279, 48 * 36 * 3),
            long(330, sensor_ifd),
            (50706, 1, vec![1, 4, 0, 0]),
            (50707, 1, vec![1, 1, 0, 0]),
            (50708, 2, b"Test Camera\0".to_vec()),
            // XYZ(D65) → 카메라 = sRGB 행렬
            rationals(50721, 10, &[32405, -15371, -4985, -9693, 18760, 416, 556, -2040, 10572]),
            rationals(50728, 5, &[10_000, 10_000, 10_000]),
            shorts(50778, &[21]),
        ];
        let first_ifd = write_ifd(&mut out, first);
        out[4..8].copy_from_slice(&(first_ifd as u32).to_le_bytes());
        out
    }

    /// JPEG 는 확장 없이 열린다. 나머지 시험은 평소에 건너뛰므로, 이것이 없으면 OS 갈래가 통째로 고장 나도 `cargo test` 가 초록이다.
    #[test]
    fn the_system_decoder_opens_a_plain_picture() {
        let p = os::decode(&jpeg(96, 64, [0, 200, 0]), "jpg", false).expect("a JPEG");
        assert_eq!((p.width, p.height, p.camera_preview), (96, 64, false));
        let [r, g, b, a] = at(&p, 0.5, 0.5);
        assert!(r < 20 && g > 180 && b < 20 && a == 255, "{:?}", (r, g, b, a));
    }

    /// 두 견본의 원본은 왼쪽 위 빨강 · 오른쪽 위 초록 · 왼쪽 아래 파랑 · 오른쪽 아래 흰색인 640×480 이다. HEIC 는 Windows 의 인코더로 만들어 회전 상자(반시계 90도)와
    /// Display P3 프로필을 넣었고(세워 찍은 전화기 사진과 같은 꼴), AVIF 는 FFmpeg 로 만들었다.
    const HEIC: &[u8] = include_bytes!("../testdata/rotated-p3.heic");
    const AVIF: &[u8] = include_bytes!("../testdata/quad.avif");

    #[test]
    #[ignore = "HEIF · HEVC · AV1 이미지 확장이 있어야 한다"]
    fn heic_and_avif_open_whole_and_upright() {
        let [r, g, b, w] = [[255u8, 0, 0], [0, 255, 0], [0, 0, 255], [255; 3]];
        for (name, bytes, size, corners) in [("a.heic", HEIC, (480, 640), [g, w, r, b]), ("a.avif", AVIF, (640, 480), [r, g, b, w])] {
            let p = decode(bytes, name).expect(name);
            assert_eq!((p.width, p.height, p.camera_preview), (size.0, size.1, false), "{name}");
            for ((x, y), want) in [(0.25, 0.25), (0.75, 0.25), (0.25, 0.75), (0.75, 0.75)].into_iter().zip(corners) {
                let got = at(&p, x, y);
                assert!(got[3] == 255 && got.iter().zip(want).all(|(g, w)| g.abs_diff(w) < 12), "{name} {x} {y}: {got:?}");
            }
        }
        // 프로필을 놓치면 전화기 사진이 물빠진 색으로 보인다.
        assert_eq!(decode(HEIC, "a.heic").expect("heic").icc.map(|i| i.len()), Some(598));
    }

    /// 같은 네 칸에 투명이 차례로 없음 · 절반 · 전부 · 없음인 그림(FFmpeg 로 만들었다).
    const ALPHA_AVIF: &[u8] = include_bytes!("../testdata/quad-alpha.avif");

    #[test]
    #[ignore = "HEIF · AV1 이미지 확장이 있어야 한다"]
    fn a_transparent_picture_keeps_its_transparency() {
        let p = decode(ALPHA_AVIF, "a.avif").expect("avif");
        assert_eq!((p.width, p.height, p.alpha_lost), (640, 480, false));
        for ((x, y), want) in [(0.25, 0.25), (0.75, 0.25), (0.25, 0.75), (0.75, 0.75)].into_iter().zip([[255u8, 0, 0, 255], [0, 255, 0, 128], [0, 0, 255, 0], [255; 4]]) {
            let got = at(&p, x, y);
            assert!(got.iter().zip(want).all(|(g, w)| g.abs_diff(w) < 12), "{x} {y}: {got:?}");
        }
        for (name, bytes) in [("a.heic", HEIC), ("a.avif", AVIF)] {
            assert!(!decode(bytes, name).expect(name).alpha_lost, "{name}");
        }
    }

    /// 투명을 따로 주지 않는 디코더(JPEG 것)로 "파일에는 투명이 있다는데 불투명하게 나온" 경우를 만든다 — 옛 Windows 의 HEIF 확장이 그렇다.
    #[cfg(windows)]
    #[test]
    fn a_transparency_the_system_does_not_give_is_told() {
        let mut file = jpeg(16, 8, [9; 3]);
        assert!(!os::decode(&file, "heic", false).expect("a picture").alpha_lost);
        file.extend(b"urn:mpeg:mpegB:cicp:systems:auxiliary:alpha\0");
        assert!(os::decode(&file, "heic", false).expect("a picture").alpha_lost);
    }

    /// 기본 호출은 48×36 짜리를 본그림이라고 준다 — RAW 디코더를 콕 집어 불러야 센서 크기가 나온다.
    #[test]
    #[ignore = "RAW 이미지 확장이 있어야 한다"]
    fn a_dng_opens_at_the_sensor_size_and_upright() {
        let (w, h) = SENSOR;
        for (orientation, size, bright, dark) in [(1, (w, h), (0.2, 0.5), (0.8, 0.5)), (6, (h, w), (0.5, 0.2), (0.5, 0.8)), (8, (h, w), (0.5, 0.8), (0.5, 0.2))] {
            for name in ["a.dng", "a.DNG", "a.tif"] {
                let p = decode(&dng(orientation, 1), name).expect(name);
                assert_eq!((p.width as usize, p.height as usize, p.camera_preview), (size.0, size.1, false), "{name} {orientation}");
                let (light, shade) = (at(&p, bright.0, bright.1), at(&p, dark.0, dark.1));
                assert!(light[1] > shade[1].saturating_add(60), "{name} {orientation}: {light:?} {shade:?}");
            }
        }
    }

    /// RAW 디코더가 못 푸는 압축이면 DNG 만 기본 호출로 내려가고, 그 그림은 미리보기라고 밝힌다.
    #[cfg(windows)]
    #[test]
    #[ignore = "RAW 이미지 확장이 있어야 한다"]
    fn a_dng_the_raw_decoder_refuses_opens_as_a_preview() {
        let damaged = dng(6, 34892);
        let p = decode(&damaged, "a.dng").expect("the preview");
        assert_eq!((p.width, p.height, p.camera_preview), (36, 48, true));
        // 다른 RAW 는 TIFF 첫 칸의 작은 그림을 본그림이라고 내놓지 않는다.
        assert!(matches!(decode(&damaged, "a.nef"), Err(Error::CannotOpen(_))));
    }

    #[test]
    #[ignore = "이미지 확장이 있어야 한다"]
    fn damaged_files_never_panic_the_system_decoders() {
        let mut seed = 0x5eed_0002;
        for (name, whole) in [("a.heic", HEIC.to_vec()), ("a.avif", ALPHA_AVIF.to_vec()), ("a.dng", dng(6, 1))] {
            for _ in 0..300 {
                let _ = decode(&damaged(&whole, &mut seed), name);
            }
        }
    }

    /// 실물 견본 표 — `OS_STILL_SAMPLES=<사진 폴더> cargo test --release real_samples -- --ignored --nocapture`.
    #[test]
    #[ignore = "실물 사진 폴더가 있어야 한다"]
    fn real_samples() {
        let folder = std::env::var("OS_STILL_SAMPLES").expect("OS_STILL_SAMPLES");
        for entry in std::fs::read_dir(&folder).expect("folder").flatten() {
            let (name, bytes) = (entry.file_name().to_string_lossy().into_owned(), std::fs::read(entry.path()).expect("file"));
            let started = std::time::Instant::now();
            match decode(&bytes, &name) {
                Ok(p) => {
                    let clear = p.rgba.chunks_exact(4).filter(|c| c[3] < 255).count();
                    println!(
                        "{name}: {}x{} preview={} cut={} alpha_lost={} clear={clear} icc={:?} {:?}",
                        p.width,
                        p.height,
                        p.camera_preview,
                        p.cut_short,
                        p.alpha_lost,
                        p.icc.as_ref().map(Vec::len),
                        started.elapsed()
                    );
                }
                Err(e) => println!("{name}: {e} {:?}", started.elapsed()),
            }
        }
    }
}
