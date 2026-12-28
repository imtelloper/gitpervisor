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
            1 | 2 | 7 => 1,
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
    // 화소가 두 벌인 Fujifilm — 둘째 벌의 (자리, 길이)는 떨어진 칸에 있다.
    let mut raf_two = raf.clone();
    raf_two[128..136].copy_from_slice(&[4300u32, 2000].map(u32::to_be_bytes).concat());
    raf_two.resize(6300, 0);
    // `tiff` 의 첫 목록 뒤, `length` 바이트까지가 센서 데이터다.
    let table = |mark: &[u8; 4], entries: Vec<Entry>, length: usize| {
        let mut out = [&mark[..], &8u32.to_le_bytes()].concat();
        write_ifd(&mut out, entries);
        out.resize(length, 0);
        out
    };
    // 옛 Panasonic: 자리는 띠 칸에 있고, 길이 칸에는 풀었을 때 크기가 적혀 있다.
    let l10 = table(b"II*\0", vec![shorts(2, &[140]), shorts(3, &[50]), shorts(0x0a, &[12]), shorts(0x0b, &[34316]), shorts(0x2d, &[3]), longs(273, &[512]), longs(279, &[14_000])], 512 + 8000);
    // 새 Panasonic: 세로로 자른 조각마다 (자리)와 (비트로 센 길이)가 있다.
    let columns = |values: [u32; 2]| [&[2, 0][..], &values.map(u32::to_le_bytes).concat(), &[0; 40]].concat();
    let gh6 = table(b"IIU\0", vec![shorts(0x0a, &[14]), shorts(0x2d, &[8]), (0x44, 7, columns([512, 1536])), (0x46, 7, columns([8000, 24_001])), longs(0x118, &[512])], 1536 + 3001);
    // Samsung NX10: 압축 번호는 있지만 정말 압축하지 않은 크기로 담는다.
    let nx10 = table(b"II*\0", vec![shorts(256, &[100]), shorts(257, &[50]), shorts(258, &[16]), shorts(259, &[32770]), longs(273, &[512]), longs(279, &[10_000])], 512 + 10_000);
    // Phase One: 센서 데이터가 앞, 목록이 파일 끝에 있다.
    let list_at_the_end = {
        let mut out = b"II*\0\0\0\0\0IIIICwaR".to_vec();
        out.resize(5000, 0);
        let ifd = write_ifd(&mut out, vec![shorts(256, &[100])]);
        out[4..8].copy_from_slice(&(ifd as u32).to_le_bytes());
        out
    };
    let mrw = {
        let mut out = [&b"\0MRM"[..], &100u32.to_be_bytes(), b"\0PRD\0\0\0\x18\0\0\0\0\0\0\0\0", &[0, 40, 0, 50, 0, 0, 0, 0, 12]].concat();
        out.resize(8 + 100 + 40 * 50 * 12 / 8, 0);
        out
    };
    let x3f = {
        let mut out = b"FOVb".to_vec();
        out.resize(3000, 0);
        out.extend([&b"SECd\0\0\x02\0"[..], &1u32.to_le_bytes(), &[0; 12], &3000u32.to_le_bytes()].concat());
        out
    };
    let kdc = table(b"II*\0", vec![longs(330, &[200]), longs(513, &[3000]), longs(514, &[2000])], 200);
    let kdc = {
        let mut out = kdc;
        write_ifd(&mut out, vec![shorts(0xfd03, &[32803])]);
        out.resize(5000, 0);
        out
    };
    // 센서 데이터(0x81)와 그 뒤 미리보기(0x82)의 자리만 있고, 길이는 없다.
    let canon_1d = {
        let mut out = b"II*\0\x10\0\0\0\xba\xb0\xac\xbb\0\0\0\0".to_vec();
        write_ifd(&mut out, vec![longs(0x8769, &[100])]);
        out.resize(100, 0);
        write_ifd(&mut out, vec![(0x927c, 7, vec![0; 60])]);
        let maker = out.len() - 60;
        out.truncate(maker);
        write_ifd(&mut out, vec![longs(0x81, &[400]), longs(0x82, &[3000])]);
        out.resize(2990, 0);
        out.extend([0xff, 0xd9, 0, 0, 0, 0, 0, 0, 0, 0]);
        out.resize(4000, 0);
        out.extend([0xff, 0xd9]);
        out
    };
    let pi = {
        let mut out = [&b"\xff\xd8\xff\xe0"[..], &[0; 90], b"\xff\xd9@BRCMo"].concat();
        let head = out.len() - 5;
        out.resize(head + 32_768 + 128 * 64, 0);
        // 가로 98 + 2, 세로 50 + 2, 10비트
        out[head + 208..head + 216].copy_from_slice(&[98, 0, 50, 0, 2, 0, 2, 0]);
        out[head + 245] = 3;
        out
    };
    let wholes = [
        ("kdc", kdc),
        ("canon_1d", canon_1d),
        ("pi", pi),
        ("tiff", camera_tiff()),
        ("orf", orf),
        ("raf", raf),
        ("raf_two", raf_two),
        ("cr3", cr3),
        ("rw2", rw2),
        ("l10", l10),
        ("gh6", gh6),
        ("nx10", nx10),
        ("mrw", mrw),
        ("x3f", x3f),
        ("crw", crw(90, &jpeg(16, 8, [9; 3]))),
    ];
    // 목록이 시작이라도 남아 있으면 그 안의 값만 모를 뿐이라 잘렸다고 하지 않는다.
    assert!(!is_cut_short(&list_at_the_end) && is_cut_short(&list_at_the_end[..5000]) && is_cut_short(&list_at_the_end[..3000]));
    for (name, whole) in wholes {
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
        // Panasonic 도 그렇게 적고, 모르는 압축 판이면 정말 길이를 셀 수 없다.
        with(vec![shorts(2, &[200]), shorts(3, &[50]), shorts(0x0a, &[12]), shorts(0x0b, &[34316]), shorts(0x2d, &[99]), longs(273, &[512]), longs(279, &[20_000])]),
        // 갤럭시 S9 · S10: 센서 데이터는 온전하고, 그 뒤 손톱 그림의 길이만 파일 끝을 넘게 적혀 있다.
        camera_tiff_with_small_picture(9000, 7000),
        // 딸린 목록이 엉뚱한 곳을 가리킨다.
        with(vec![longs(330, &[0xffff_fff0, 2000])]),
        b"II*\0\xff\xff\xff\xff".to_vec(),
        b"FUJIFILMCCD-RAW 0201".to_vec(),
        b"\0\0\0\x18ftypcrx \0\0\0\x01crx isom\xff\xff\xff\xff\x01\x02\x03\x04".to_vec(),
        b"\0\0\0\x18ftypcrx \0\0\0\x01crx isom\0\0\0\0mdat".to_vec(),
        crw(90, &jpeg(16, 8, [9; 3])),
        // 보통 JPEG 와, 제조사 정보가 없는 Canon
        jpeg(16, 8, [9; 3]),
        b"MM\0*\0\0\0\x10\xba\xb0\xac\xbb\0\x02\xad\0\0\0".to_vec(),
    ];
    for (i, bytes) in odd.iter().enumerate() {
        assert!(!cut_short::is_cut_short(bytes), "{i}");
    }
}

/// OS 디코더가 거절하는 파일이라 어느 시스템에서나 미리보기로 열린다.
#[test]
fn an_opened_raw_photo_tells_that_its_file_is_cut() {
    let whole = camera_tiff();
    let shown = |bytes: &[u8]| decode(bytes, "a.nef", None).map(|p| (p.width, p.height, p.camera_preview, p.cut_short, p.alpha_lost));
    assert_eq!(shown(&whole), Ok((96, 64, true, false, false)));
    assert_eq!(shown(&whole[..whole.len() - 3000]), Ok((96, 64, true, true, false)));
    // 미리보기까지 잘려 나갔으면 까닭이 확장이 아니라 파일이라고 말한다.
    let mut no_preview = b"II*\0\0\0\0\0".to_vec();
    let ifd = write_ifd(&mut no_preview, vec![longs(273, &[1000]), longs(279, &[5000])]);
    no_preview[4..8].copy_from_slice(&(ifd as u32).to_le_bytes());
    no_preview.resize(6000, 0);
    assert!(matches!(decode(&no_preview, "a.nef", None), Err(Error::CannotOpen(_) | Error::UnknownCamera(_))));
    assert_eq!(decode(&no_preview[..4000], "a.nef", None), Err(Error::CutShort));
}

/// 첫 목록에 `width` × `height` 단색 그림을 압축 없이 띠 둘로 담은 TIFF.
fn plain_tiff((width, height): (u16, u16), rgb: [u8; 3], mut more: Vec<Entry>) -> Vec<u8> {
    let mut out = b"II*\0\0\0\0\0".to_vec();
    out.resize(32, 0);
    let size = usize::from(width) * usize::from(height) * 3;
    out.extend(rgb.repeat(size / 3));
    more.extend([shorts(256, &[width]), shorts(257, &[height]), shorts(258, &[8; 3]), shorts(259, &[1]), shorts(262, &[2]), shorts(277, &[3])]);
    more.extend([longs(273, &[32, 32 + 30]), longs(279, &[30, size - 30])]);
    let ifd = write_ifd(&mut out, more);
    out[4..8].copy_from_slice(&(ifd as u32).to_le_bytes());
    out
}

#[test]
fn a_raw_without_a_jpeg_shows_the_plain_picture_of_its_first_list() {
    let p = preview::decode(&plain_tiff((40, 20), [200, 90, 30], vec![shorts(274, &[6])])).expect("a preview");
    assert_eq!((p.width, p.height, p.camera_preview, at(&p, 0.9, 0.9)), (20, 40, true, [200, 90, 30, 255]));
    // JPEG 이 있으면 그것이다.
    let with_jpeg = [plain_tiff((40, 20), [200, 90, 30], Vec::new()), jpeg(16, 8, [0; 3])].concat();
    assert_eq!(preview::decode(&with_jpeg).map(|p| p.width), Some(16));
    // 크기와 맞지 않거나 파일 밖에 있는 띠는 그림이 아니다.
    let whole = plain_tiff((40, 20), [9; 3], Vec::new());
    let mut wide = whole.clone();
    let width = wide.windows(12).position(|w| w == [0, 1, 3, 0, 1, 0, 0, 0, 40, 0, 0, 0]).expect("the width") + 8;
    wide[width] = 41;
    assert!(preview::decode(&wide).is_none());
    let mut far = whole;
    let strip = far.windows(4).rposition(|w| w == 62u32.to_le_bytes()).expect("the second strip");
    far[strip..strip + 4].copy_from_slice(&9000u32.to_le_bytes());
    assert!(preview::decode(&far).is_none());
}

#[test]
fn a_camera_raw_that_looks_like_a_plain_tiff_is_told_from_an_exported_one() {
    let text = |tag, text: &str| (tag, 2, format!("{text}\0").into_bytes());
    let marked = |mark: &[u8]| {
        let mut out = plain_tiff((40, 20), [9; 3], Vec::new());
        out[8..8 + mark.len()].copy_from_slice(mark);
        out
    };
    let kdc = |kind: u16| {
        let mut out = plain_tiff((40, 20), [9; 3], Vec::new());
        let inner = write_ifd(&mut out, vec![shorts(0xfd03, &[kind])]);
        let first = write_ifd(&mut out, vec![text(271, "EASTMAN KODAK COMPANY"), longs(330, &[inner])]);
        out[4..8].copy_from_slice(&(first as u32).to_le_bytes());
        out
    };
    let with = |more| plain_tiff((40, 20), [9; 3], more);
    let mos = {
        let mut out = b"II*\0\x08\0\0\0".to_vec();
        write_ifd(&mut out, vec![shorts(277, &[1]), text(34310, "PKTS")]);
        out
    };
    for (bytes, extension) in [
        (marked(b"IIIICwaR"), Some("iiq")),
        (marked(&[0xba, 0xb0, 0xac, 0xbb]), Some("tif")),
        (mos, Some("mos")),
        (kdc(32803), Some("kdc")),
        (with(vec![text(271, "KODAK           "), text(272, "DCS460D         FILE VERSION 3  ")]), Some("tif")),
        // 같은 카메라로 찍어 내보낸 TIFF, 센서 배열이 아닌 Kodak 칸, 표준 칸으로 알아보는 RAW, 그 밖의 파일
        (with(vec![text(34310, "PKTS")]), None),
        (with(vec![text(271, "Canon"), text(272, "Canon EOS-1D")]), None),
        (with(vec![text(271, "EASTMAN KODAK COMPANY"), text(272, "KODAK EasyShare Z990 Digital Camera")]), None),
        (with(vec![text(271, "Phase One"), text(272, "P 25")]), None),
        (kdc(2), None),
        (camera_tiff(), None),
        (jpeg(16, 8, [9; 3]), None),
        (b"IIIICwaRIIIICwaR".to_vec(), None),
        (Vec::new(), None),
    ] {
        assert_eq!(raw_in_plain_tiff(&bytes), extension, "{:?}", &bytes[..bytes.len().min(16)]);
    }
}

/// FFmpeg 가 스스로 적는 말(9.0.1 에서 옮겨 줄였다).
mod ffmpeg_words {
    use super::*;
    use crate::ffmpeg::{Pixels, decode, light, pam, plan};
    use crate::light::{Curve, chroma};

    const VERSION: &str = "  libavutil      60.  8.100 / 60.  8.100\n  libavformat    62.  3.100 / 62.  3.100\n";
    const ALPHA: &[u8] = b"urn:mpeg:hevc:2015:auxid:1\0";
    /// 두 줄 · 두 칸으로 나뉜 100x70 과, 밝기 보탬 그림 · 손톱 그림.
    const TILES: &str = "\
  Stream group #0:0[0x2e]: Tile Grid: hevc (Main), yuvj420p(pc, smpte170m/smpte432/bt709, left), 100x70 (128x128) (default)
    Side data:
      Display Matrix: rotation of -90.00 degrees
    Stream #0:0[0x1]: Video: hevc (Main) (hvc1 / 0x31637668), yuvj420p(pc, smpte170m/smpte432/bt709, left), 64x64, 1 fps, 1 tbr, 1 tbn (dependent)
    Stream #0:1[0x2]: Video: hevc (Main) (hvc1 / 0x31637668), yuvj420p(pc, smpte170m/smpte432/bt709, left), 64x64, 1 fps, 1 tbr, 1 tbn (dependent)
    Stream #0:2[0x3]: Video: hevc (Main) (hvc1 / 0x31637668), yuvj420p(pc, smpte170m/smpte432/bt709, left), 64x64, 1 fps, 1 tbr, 1 tbn (dependent)
    Stream #0:3[0x4]: Video: hevc (Main) (hvc1 / 0x31637668), yuvj420p(pc, smpte170m/smpte432/bt709, left), 64x64, 1 fps, 1 tbr, 1 tbn (dependent)
  Stream #0:4[0x31]: Video: hevc (Main) (hvc1 / 0x31637668), gray(pc), 50x35, 1 fps, 1 tbr, 1 tbn
      Side data:
        Display Matrix: rotation of -90.00 degrees
";
    const STILL: &str = "  Stream #0:0[0x1]: Video: av1 (libdav1d) (Main) (av01 / 0x31307661), yuv420p(tv, bt709/bt709/iec61966-2-1), 64x48 [SAR 1:1 DAR 4:3], 1 fps, 1 tbr, 1 tbn (default)\n";

    fn color(said: &str, bytes: &[u8]) -> Result<String, String> {
        plan(&format!("{VERSION}{said}"), bytes).map(|p| p.color).map_err(|e| e.to_string())
    }

    #[test]
    fn tiles_are_put_in_their_places_cropped_and_turned() {
        let whole = "[0:0][0:1][0:2][0:3]xstack=inputs=4:layout=0_0|64_0|0_64|64_64,format=rgba,crop=100:70:0:0,transpose=clock";
        assert_eq!(color(TILES, b"irot").as_deref(), Ok(whole));
        // 뒤집기는 말에서 돌리기와 구별되지 않아, 묶음째 불러 FFmpeg 가 세우게 한다.
        assert_eq!(color(TILES, b"imir").as_deref(), Ok("[0:g:0]format=rgba"));
        // 타일 하나가 모자라거나 크기가 다르면 어디에 놓을지 모른다.
        let missing: String = TILES.lines().filter(|l| !l.contains("#0:3[")).map(|l| format!("{l}\n")).collect();
        for odd in [missing, TILES.replacen("left), 64x64", "left), 64x32", 1)] {
            assert!(color(&odd, b"").is_err_and(|e| e.contains("tiles")));
        }
    }

    #[test]
    fn a_picture_that_would_come_out_wrong_is_refused() {
        assert_eq!(color(STILL, b"").as_deref(), Ok("[0:0]format=rgba"));
        // 7.x 는 회전 · 뒤집기 · 자르기를 말없이 빼먹고, 그림이 여럿이면 서로 바꿔 주기도 한다.
        for old in [VERSION.replace("62.", "61."), String::new()] {
            assert!(plan(&format!("{old}{STILL}"), b"").is_err_and(|e| e.to_string().contains("older than 8.0")));
        }
        assert!(crate::ffmpeg::check_version(&VERSION.replace("  lib", "[info]   lib")).is_ok(), "with the level in front of each line");
        // 행렬을 적지 않은 HEVC 는 BT.709 로, AVIF 는 FFmpeg 가 읽는 대로 BT.601 로 푼다.
        let unnamed = STILL.replace("bt709/bt709", "unknown/bt709");
        assert_eq!(color(&unnamed, b"").as_deref(), Ok("[0:0]format=rgba"));
        assert_eq!(color(&unnamed.replace("av1 (libdav1d)", "hevc"), b"").as_deref(), Ok("[0:0]scale=in_color_matrix=bt709,format=rgba"));
        // 삼원색에서 셈하는 행렬은 같은 것으로 바꿔 부르고, 모르는 행렬은 말없이 BT.601 로 풀리므로 거절한다.
        for (matrix, how) in [("chroma-derived-nc/bt2020", "bt2020nc"), ("chroma-derived-nc/smpte432", "bt709")] {
            assert_eq!(color(&STILL.replace("bt709/bt709", matrix), b"").as_deref(), Ok(format!("[0:0]setparams=colorspace={how},format=rgba").as_str()));
        }
        for matrix in ["ictcp", "bt2020c", "ycgco"] {
            assert!(color(&STILL.replace("bt709/bt709", &format!("{matrix}/bt2020")), b"").is_err_and(|e| e.contains(matrix)));
        }
        // 본그림이 없거나 둘이다.
        assert!(color(&STILL.replace(" (default)", ""), b"").is_err());
        assert!(color(&format!("{STILL}{}", STILL.replace("#0:0", "#0:1")), b"").is_err());
        assert!(color("", b"").is_err());
        assert_eq!(plan(&format!("{VERSION}{}", STILL.replace("64x48", "70000x48")), b"").err(), Some(Error::TooLarge));
        // 움직이는 사진 — 같이 든 동영상도 "(default)" 다.
        let movie = STILL.replace("#0:0", "#0:1").replace("1 fps, 1 tbr, 1 tbn", "2 kb/s, 25 fps, 25 tbr, 25k tbn");
        assert_eq!(color(&format!("{movie}{STILL}"), b"").as_deref(), Ok("[0:0]format=rgba"));
    }

    /// 그림을 내보내며 적는 말.
    fn written(colors: &str) -> String {
        format!("[info]   Stream #0:0[0x1]: Video: av1, yuv420p(tv, left), 64x48\n[info] Output #0, image2pipe, to 'pipe:1':\n[info]   Stream #0:0: Video: pam, rgba64be(pc, {colors}, progressive), 64x48\n")
    }

    #[test]
    fn the_curve_is_the_one_of_the_decoded_picture_or_else_of_the_file() {
        let how = |file: &str, picture: &str| light(&plan(&format!("{VERSION}{file}"), b"").expect("a plan").main, &written(picture)).map_err(|e| e.to_string());
        let of = |curve, primaries| Ok((curve, chroma(primaries)));
        let hdr = STILL.replace("bt709/bt709/iec61966-2-1", "bt2020nc/bt2020/smpte2084");
        assert_eq!(how(STILL, "gbr/bt709/iec61966-2-1"), of(Curve::Srgb, "bt709"));
        assert_eq!(how(&hdr, "gbr/unknown/unknown"), of(Curve::Pq, "bt2020"));
        assert_eq!(how(&hdr.replace("smpte2084", "arib-std-b67"), "gbr/bt2020/arib-std-b67"), of(Curve::Hlg, "bt2020"));
        assert_eq!(how(&STILL.replace("iec61966-2-1", "linear"), "gbr/bt709/linear"), of(Curve::Linear, "bt709"));
        // 그릇에는 HDR 화면의 밝기만 적혀 있다. 그림을 풀어 곡선을 알게 되면 열고, 끝내 모르면 열지 않는다.
        let mastered = STILL.replace("bt709/bt709/iec61966-2-1", "left") + "    Side data:\n      Mastering Display Metadata, has_primaries:1 has_luminance:1\n";
        assert_eq!(how(&mastered, "gbr/bt2020/smpte2084"), of(Curve::Pq, "bt2020"));
        assert!(how(&mastered, "gbr/unknown/unknown").is_err_and(|e| e.contains("HDR")));
        assert!(how(&STILL.replace("iec61966-2-1", "log316"), "gbr/bt709/log316").is_err_and(|e| e.contains("log316")));
    }

    #[test]
    fn a_picture_of_more_than_eight_bits_is_asked_for_in_sixteen() {
        let ten = STILL.replace("yuv420p(tv", "yuv420p10le(tv");
        assert_eq!(color(&ten, b"").as_deref(), Ok("[0:0]format=rgba64"));
        // 작은 파일이 큰 크기를 적어 메모리를 채우지 않게, 큰 그림은 8비트로 받는다.
        assert_eq!(color(&ten.replace("64x48", "16385x8192"), b"").as_deref(), Ok("[0:0]format=rgba"));
        let alpha = ten.replace("#0:0", "#0:1").replace(" (default)", "");
        assert_eq!(plan(&format!("{VERSION}{ten}{alpha}"), ALPHA).expect("a plan").alpha.as_deref(), Some("[0:1]scale=out_range=full,format=gray16"));
    }

    /// 9.1 이 적은 말(libjxl 을 넣은 것과 넣지 않은 것).
    #[test]
    fn a_jpeg_xl_picture_is_the_only_one_of_its_file() {
        const JXL: &[u8] = b"\xff\x0a";
        let deep = "  Stream #0:0: Video: jpegxl (libjxl), rgba64le(12 bpc, pc, gbr/bt709/iec61966-2-1), 1024x1024, 25 fps, 25 tbr, 25 tbn\n";
        let plain = "  Stream #0:0: Video: jpegxl (libjxl), rgb24(pc, gbr/smpte432/iec61966-2-1), 50x80, 25 fps, 25 tbr, 25 tbn\n";
        let main = |said: &str| plan(&format!("{VERSION}{said}"), JXL).expect("a plan").main;
        assert_eq!((color(deep, JXL).as_deref(), main(deep).size, main(deep).primaries.as_str()), (Ok("[0:0]format=rgba64:alpha_modes=straight"), (1024, 1024), "bt709"));
        assert_eq!((color(plain, JXL).as_deref(), main(plain).primaries.as_str()), (Ok("[0:0]format=rgba"), "smpte432"));
        // HEIC 에서는 이런 줄이 본그림이 아니다.
        assert!(color(plain, b"").is_err());
    }

    #[test]
    fn only_a_single_picture_of_the_same_size_is_taken_for_the_transparency() {
        let other = |size: &str| STILL.replace("#0:0", "#0:1").replace("64x48", size).replace(" (default)", "");
        let alpha = |said: String, bytes: &[u8]| plan(&format!("{VERSION}{STILL}{said}"), bytes).expect("a plan").alpha;
        assert_eq!(alpha(other("64x48"), ALPHA).as_deref(), Some("[0:1]scale=out_range=full,format=gray"));
        let and = |size: &str| other("64x48") + &other(size).replace("#0:1", "#0:2");
        assert_eq!(alpha(and("32x24"), ALPHA).as_deref(), Some("[0:1]scale=out_range=full,format=gray"));
        for (said, bytes) in [(other("64x48"), &b"no names"[..]), (and("64x48"), ALPHA), (other("32x24"), ALPHA), (String::new(), ALPHA)] {
            assert_eq!(alpha(said, bytes), None);
        }
    }

    #[test]
    fn a_transparency_given_tile_by_tile_is_put_together_like_the_picture() {
        let grays = |count: usize| (5..5 + count).map(|n| format!("  Stream #0:{n}[0x9]: Video: hevc (Main), gray(pc), 64x64, 1 fps, 1 tbr, 1 tbn\n")).collect::<String>();
        let alpha = |count: usize, bytes: &[u8]| plan(&format!("{VERSION}{TILES}{}", grays(count)), bytes).expect("a plan").alpha;
        let whole = "[0:5][0:6][0:7][0:8]xstack=inputs=4:layout=0_0|64_0|0_64|64_64,scale=out_range=full,format=gray,crop=100:70:0:0,transpose=clock";
        assert_eq!(alpha(4, ALPHA).as_deref(), Some(whole));
        assert_eq!((alpha(3, ALPHA), alpha(4, b"no names"), alpha(4, &[ALPHA, b"imir"].concat())), (None, None, None));
    }

    /// 9.1 이 적는 꼴 — 투명이 묶음이고, 그 안에 본그림(또는 본그림의 타일)이 다시 나온다.
    #[test]
    fn a_picture_told_again_inside_a_group_is_counted_once() {
        let alpha = STILL.replace("#0:0", "#0:1").replace(" (default)", "");
        let group = "  Stream group #0:0[0x2]: Alpha: av1 (Main), yuv420p(tv, bt709/bt709/iec61966-2-1), 64x48 [SAR 1:1 DAR 4:3]\n";
        let made = plan(&format!("{VERSION}{group}{STILL}{alpha}"), ALPHA).expect("a plan");
        assert_eq!((made.color.as_str(), made.alpha.as_deref()), ("[0:0]format=rgba", Some("[0:1]scale=out_range=full,format=gray")));

        let tile = |n: usize, whose: &str| format!("    Stream #0:{n}[0x9]: Video: hevc (Main), gray(pc), 64x64, 1 fps, 1 tbr, 1 tbn{whose}\n");
        let groups: String = (0..4).map(|n| format!("  Stream group #0:{}[0x5]: Alpha: hevc (Main), 64x64\n{}{}", n + 1, tile(n, " (dependent)"), tile(n + 5, ""))).collect();
        let whole = plan(&format!("{VERSION}{TILES}{groups}"), ALPHA).expect("a plan");
        assert_eq!(whole.main.streams.len(), 4);
        assert!(whole.alpha.is_some_and(|a| a.starts_with("[0:5][0:6][0:7][0:8]xstack=")));
    }

    #[test]
    fn the_name_of_the_wide_colors_is_read() {
        let primaries = |said: &str| plan(&format!("{VERSION}{said}"), b"").expect("a plan").main.primaries;
        assert_eq!(primaries(TILES), "smpte432");
        for (written, read) in [("tv, bt709/bt709/iec61966-2-1", "bt709"), ("tv, bt709, progressive", "bt709"), ("pc", ""), ("tv, left", ""), ("pc, unknown/bt2020/unknown", "bt2020")] {
            assert_eq!(primaries(&STILL.replace("tv, bt709/bt709/iec61966-2-1", written)), read, "{written}");
        }
    }

    #[test]
    fn only_a_whole_picture_is_taken_from_the_pipe() {
        let file = [&b"P7\nWIDTH 2\nHEIGHT 1\nDEPTH 4\nMAXVAL 255\nTUPLTYPE RGB_ALPHA\nENDHDR\n"[..], &[1, 2, 3, 4, 5, 6, 7, 8]].concat();
        assert_eq!(pam(file.clone()), Some((2, 1, Pixels::Eight(vec![1, 2, 3, 4, 5, 6, 7, 8]))));
        let deep = [&b"P7\nWIDTH 1\nHEIGHT 1\nDEPTH 4\nMAXVAL 65535\nTUPLTYPE RGB_ALPHA\nENDHDR\n"[..], &[1, 2, 3, 4, 5, 6, 255, 255]].concat();
        assert_eq!(pam(deep), Some((1, 1, Pixels::Sixteen(vec![0x0102, 0x0304, 0x0506, 65535]))));
        assert_eq!(pam(file[..file.len() - 1].to_vec()), None);
        assert_eq!(pam([&file[..], b"x"].concat()), None);
        assert_eq!(pam(Vec::new()), None);
    }

    #[test]
    fn a_program_named_without_its_whole_path_is_never_started() {
        for path in ["ffmpeg", "./ffmpeg", ""] {
            assert!(decode(path.as_ref(), b"", false).is_err_and(|e| e.to_string().contains("absolute")), "{path}");
        }
        assert!(decode(&std::env::temp_dir().join("no such ffmpeg"), b"", false).is_err_and(|e| e.to_string().contains("didn't start")));
    }
}

#[test]
fn a_lost_transparency_is_taken_only_from_the_same_picture() {
    let picture = |rgba: [u8; 4], alpha_lost| Picture { width: 40, height: 40, rgba: rgba.repeat(1600), icc: Some(vec![1]), alpha_lost, ..Picture::default() };
    let opaque = picture([200, 90, 30, 255], true);
    let mended = opaque.clone().with_alpha_of(&picture([190, 95, 40, 100], false));
    assert_eq!((at(&mended, 0.5, 0.5), mended.alpha_lost, mended.icc.is_some()), ([200, 90, 30, 100], false, true));
    let turned = Picture { width: 80, height: 20, ..picture([200, 90, 30, 100], false) };
    for other in [picture([30, 200, 200, 100], false), picture([200, 90, 30, 255], true), turned] {
        assert_eq!(opaque.clone().with_alpha_of(&other), opaque);
    }
}

#[test]
fn both_depths_of_a_picture_are_turned_and_given_their_transparency_alike() {
    let deep: Vec<u16> = (0..32 * 16 * 4).map(|i| if i % 4 == 3 { 65535 } else { (i * 31) as u16 }).collect();
    let picture = Picture { width: 32, height: 16, alpha_lost: true, ..Picture::default() }.with_deep(deep);
    let clear = Picture { alpha_lost: false, ..Picture { width: 32, height: 16, rgba: picture.rgba.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2], 51]).collect(), ..Picture::default() } };
    let turned = picture.with_alpha_of(&clear).upright(Orientation::Rotate90);
    assert_eq!((turned.width, turned.height), (16, 32));
    let deep = turned.rgba16.expect("sixteen bits");
    assert!(deep.iter().zip(&turned.rgba).all(|(deep, v)| ((u32::from(*deep) + 128) / 257) as u8 == *v));
    // 왼쪽 아래였던 것이 왼쪽 위로 간다.
    assert_eq!(deep[..4], [32 * 15 * 4 * 31, (32 * 15 * 4 + 1) * 31, (32 * 15 * 4 + 2) * 31, 51 * 257].map(|v| v as u16));
}

/// 색마다 half 인 칸들을 압축 없이 담은 OpenEXR. 픽셀 `i` 의 칸 `c` 값은 `value(c, i)` 다.
fn exr(channels: &[&str], data: [i32; 4], display: [i32; 4], compression: u8, value: impl Fn(usize, usize) -> u16) -> Vec<u8> {
    exr_file(2, &[exr_part(channels, data, display, compression, value)])
}

/// 부분(머리글, 조각들)으로 만든 파일. 부분이 여럿이면 조각마다 부분 번호가 앞에 붙는다.
fn exr_file(flags: u32, parts: &[(Vec<u8>, Vec<Vec<u8>>)]) -> Vec<u8> {
    let several = flags & 0x1000 != 0;
    let heads: Vec<u8> = parts.iter().flat_map(|(head, _)| head.iter().copied()).chain(several.then_some(0)).collect();
    let numbered = |(number, (_, blocks)): (usize, &(Vec<u8>, Vec<Vec<u8>>))| {
        let number = if several { (number as u32).to_le_bytes().to_vec() } else { Vec::new() };
        blocks.iter().map(|block| [&number[..], block].concat()).collect::<Vec<_>>()
    };
    let blocks: Vec<Vec<u8>> = parts.iter().enumerate().flat_map(numbered).collect();
    let mut file = [&b"\x76\x2f\x31\x01"[..], &flags.to_le_bytes(), &heads].concat();
    let mut at = file.len() + blocks.len() * 8;
    for block in &blocks {
        file.extend((at as u64).to_le_bytes());
        at += block.len();
    }
    [file, blocks.concat()].concat()
}

/// [`exr`] 파일의 머리글과, 줄마다 하나인 조각들.
fn exr_part(channels: &[&str], data: [i32; 4], display: [i32; 4], compression: u8, value: impl Fn(usize, usize) -> u16) -> (Vec<u8>, Vec<Vec<u8>>) {
    let (width, height) = ((data[2] - data[0] + 1) as usize, (data[3] - data[1] + 1) as usize);
    let attribute = |name: &str, kind: &str, value: &[u8]| [name.as_bytes(), b"\0", kind.as_bytes(), b"\0", &(value.len() as u32).to_le_bytes(), value].concat();
    let window = |w: [i32; 4]| w.map(i32::to_le_bytes).concat();
    let list = channels.iter().flat_map(|name| [name.as_bytes(), b"\0", &[1u32, 0, 1, 1].map(u32::to_le_bytes).concat()].concat()).chain([0]).collect::<Vec<_>>();
    let head = [
        attribute("chunkCount", "int", &(height as u32).to_le_bytes()),
        attribute("type", "string", b"scanlineimage"),
        attribute("channels", "chlist", &list),
        attribute("compression", "compression", &[compression]),
        attribute("dataWindow", "box2i", &window(data)),
        attribute("displayWindow", "box2i", &window(display)),
        attribute("lineOrder", "lineOrder", &[0]),
        attribute("pixelAspectRatio", "float", &1f32.to_le_bytes()),
        attribute("screenWindowCenter", "v2f", &[0; 8]),
        attribute("screenWindowWidth", "float", &1f32.to_le_bytes()),
        vec![0],
    ]
    .concat();
    let line = |y: usize| (0..channels.len()).flat_map(|c| (0..width).map(move |x| (c, y * width + x))).flat_map(|(c, i)| value(c, i).to_le_bytes()).collect::<Vec<_>>();
    let lines: Vec<Vec<u8>> = (0..height).map(|y| [&(data[1] + y as i32).to_le_bytes()[..], &((width * channels.len() * 2) as u32).to_le_bytes(), &line(y)].concat()).collect();
    (head, lines)
}

const HALF_ONE: u16 = 0x3c00;

#[test]
fn an_openexr_file_is_given_to_ffmpeg_only_when_it_decodes_it_right() {
    use crate::exr::head;
    let window = [0, 0, 7, 5];
    let rgb = ["B", "G", "R"];
    let plain = |channels: &[&str], compression| exr(channels, window, window, compression, |_, _| HALF_ONE);
    let found = head(&plain(&rgb, 0)).expect("a head");
    assert_eq!((found.size, found.alone), ((8, 6), None));
    for channels in [&["A", "B", "G", "R"][..], &["B", "G", "R", "Z"], &["B", "G", "R", "diffuse.R"], &["Y"], &["A", "Y"]] {
        assert!(head(&plain(channels, 0)).is_ok(), "{channels:?}");
    }
    let why = |bytes: &[u8]| head(bytes).expect_err("refused").to_string();
    // 밝기와 색 차이로 나눈 그림, 이름 있는 층만 있는 그림, 빨강으로 잘못 읽히는 칸, DWA 에 다른 칸이 딸린 것, 모르는 압축
    for (channels, compression) in [(&["BY", "RY", "Y"][..], 0), (&["a.B", "a.G", "a.R"], 0), (&["G", "R"], 0), (&["B", "G", "R", "X"], 0), (&["B", "G", "R", "Z"], 8), (&["Y"], 9), (&rgb, 10)] {
        why(&plain(channels, compression));
    }
    // 앞 조각만 있는 파일을 FFmpeg 는 나머지가 검은 그림으로 연다.
    let whole = plain(&rgb, 0);
    for cut in [whole.len() - 1, whole.len() / 2, 100, 5] {
        why(&whole[..cut]);
    }
    let line = whole.len() / 2;
    let mut unfinished = whole.clone();
    let table = whole.len() - 6 * (8 + 8 * 6) - 6 * 8;
    unfinished[table + 8..table + 16].fill(0);
    assert!(why(&unfinished).contains("missing") && line > 0);
    // 보이는 창은 0, 0 에서 시작해야 하고, 담은 창은 어디 있어도 된다.
    assert!(head(&exr(&rgb, [-2, 3, 20, 4], window, 0, |_, _| 0)).is_ok());
    why(&exr(&rgb, window, [1, 0, 7, 5], 0, |_, _| 0));
    assert_eq!(head(&exr(&rgb, [0, 0, 0, 0], [0, 0, 60_000, 3000], 0, |_, _| 0)), Err(Error::TooLarge));
    // 부분이 여럿이면 색이 있는 부분만 담은 파일을 만든다. 조각 하나를 여러 번 적은 표와 끝없는 부분에는 메모리를 쓰지 않는다.
    let part = |channels: &[&str], value| exr_part(channels, window, window, 0, move |_, _| value);
    let parts = [part(&["Z"], 7), part(&rgb, HALF_ONE), part(&rgb, 9)];
    let several = exr_file(0x1002, &parts);
    assert_eq!(head(&several).expect("a head").alone, Some(exr_file(2, &parts[1..2])));
    let mut repeated = exr_file(0x1002, &parts[1..2]);
    let blocks = repeated.len() - 6 * (12 + 8 * 6);
    assert!(head(&repeated).is_ok());
    let rest = (repeated.len() - blocks - 12) as u32;
    repeated[blocks + 8..blocks + 12].copy_from_slice(&rest.to_le_bytes());
    assert!(head(&repeated).is_ok(), "one long line");
    repeated[blocks - 48..blocks].copy_from_slice(&(blocks as u64).to_le_bytes().repeat(6));
    why(&repeated);
    assert!(why(&[&b"\x76\x2f\x31\x01\x02\x10\0\0"[..], &b"a\0b\0\0\0\0\0\0".repeat(5000)].concat()).contains("too many"));
    // 줄로 담은 그림에 남은 타일 크기 칸은 뜻이 없다.
    let (mut left, lines) = part(&rgb, HALF_ONE);
    left.splice(0..0, *b"tiles\0tiledesc\0\x09\0\0\0\x10\0\0\0\x10\0\0\0\0");
    assert!(head(&exr_file(2, &[(left, lines)])).is_ok());
    // 망가진 머리글에서 죽지 않는다.
    let mut seed = 0x5eed_0003;
    for file in [&whole, &several] {
        (0..20_000).for_each(|_| drop(head(&damaged(file, &mut seed))));
    }
}

#[test]
fn openexr_light_becomes_srgb_and_its_transparency_is_taken_out_of_the_color() {
    let head = exr::head(&exr(&["B", "G", "R"], [0, 0, 1, 0], [0, 0, 1, 0], 0, |_, _| 0)).expect("a head");
    let floats = |all: &[f32]| all.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<_>>();
    // 색마다 한 판: 초록 · 파랑 · 빨강 · 투명. 첫 픽셀은 반쯤 비치는 흰색, 둘째는 18% 회색
    let p = exr::picture(&head, "gbrapf32le", &floats(&[0.5, 0.18, 0.5, 0.18, 0.5, 0.18, 0.5, 1.0])).expect("a picture");
    assert_eq!((p.width, p.height, &p.rgba[..]), (2, 1, &[255, 255, 255, 128, 118, 118, 118, 255][..]));
    // half 와 흑백, 픽셀마다 나란한 흑백 · 투명
    let halves = [HALF_ONE, 0x3400].map(u16::to_le_bytes).concat();
    assert_eq!(exr::picture(&head, "grayf16le", &halves).expect("a picture").rgba, [255, 255, 255, 255, 137, 137, 137, 255]);
    assert_eq!(exr::picture(&head, "yaf32le", &floats(&[1.0, 1.0, 0.0, 0.0])).expect("a picture").rgba, [255, 255, 255, 255, 0, 0, 0, 0]);
    // 투명 칸이 통째로 비었으면 투명이 아니다.
    assert_eq!(exr::picture(&head, "yaf32le", &floats(&[1.0, 0.0, 0.18, 0.0])).expect("a picture").rgba, [255, 255, 255, 255, 118, 118, 118, 255]);
    // 흰색보다 밝은 곳이 있으면 접는다: 밝은 곳이 흰색 끝이고, 흰색은 그보다 어둡다.
    let bright = exr::picture(&head, "grayf32le", &floats(&[4.0, 1.0])).expect("a picture").rgba;
    assert!(bright[0] == 255 && (200..250).contains(&bright[4]), "{bright:?}");
    // 색 순서와 크기가 맞지 않는 것은 그림이 아니다.
    for (format, count) in [("gbrpf32le", 5), ("gbrp10le", 6), ("rgbf32le", 6), ("", 6)] {
        assert!(exr::picture(&head, format, &floats(&vec![0.0; count])).is_none(), "{format}");
    }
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
        // RAW 디코더가 깔린 Windows 는 파일 탓이라고 말한다.
        assert!(matches!(decode(bytes, name, None), Err(Error::CannotOpen(_) | Error::UnknownCamera(_))), "{name} {bytes:?}");
    }
    // HEIF 속 손톱 그림은 사진 대신 내놓지 않는다.
    let mut heic = b"\0\0\0\x18ftypheic\0\0\0\0mif1heic".to_vec();
    heic.extend(jpeg(96, 64, [0, 200, 0]));
    assert!(decode(&heic, "a.heic", None).is_err());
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
    let plain = plain_tiff((40, 20), [9; 3], vec![(271, 2, b"KODAK\0".to_vec()), shorts(0x2d, &[8]), (0x44, 7, vec![1; 50]), (0x46, 7, vec![1; 50])]);
    for (whole, times) in [(whole, 20_000), (camera_tiff(), 2000), (crw(90, &jpeg(40, 24, [200, 90, 30])), 2000), (plain, 20_000)] {
        for _ in 0..times {
            let bytes = damaged(&whole, &mut seed);
            let _ = (cut_short::is_cut_short(&bytes), raw_in_plain_tiff(&bytes));
            // 크기 칸이 부풀려진 것은 풀기까지 하지 않는다 — 상한 안이라 메모리만 1GiB 씩 잡아 시험이 느려진다.
            if preview::largest_jpeg(&bytes).is_none_or(|(_, w, h)| u64::from(w) * u64::from(h) < 1 << 16) {
                let _ = preview::decode(&bytes);
            }
        }
    }
}

/// 견본의 원본은 왼쪽 위 빨강 · 오른쪽 위 초록 · 왼쪽 아래 파랑 · 오른쪽 아래 흰색인 640×480 이다. HEIC 는 Windows 의 인코더로 만들어 회전 상자(반시계 90도)와
/// Display P3 프로필을 넣었고(세워 찍은 전화기 사진과 같은 꼴), AVIF 는 FFmpeg 로 만들었다. 끝의 것은 투명이 차례로 없음 · 절반 · 전부 · 없음이다.
const HEIC: &[u8] = include_bytes!("../testdata/rotated-p3.heic");
const AVIF: &[u8] = include_bytes!("../testdata/quad.avif");
const ALPHA_AVIF: &[u8] = include_bytes!("../testdata/quad-alpha.avif");

/// 세 견본을 `open` 으로 열어 크기 · 방향 · 색 · 투명을 본다.
fn opens_the_samples(open: impl Fn(&[u8], &str) -> Result<Picture, Error>) {
    let [r, g, b, w] = [[255u8, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255], [255; 4]];
    let clear = [r, [0, 255, 0, 128], [0, 0, 255, 0], w];
    // ImageIO 는 행렬을 적지 않은 HEIC 를 BT.601 로 읽는다 — BT.709 로 부호화한 순색을 그렇게 되돌린 값이다.
    let heic = if cfg!(target_os = "macos") { [[20, 255, 9, 255], w, [233, 0, 2, 255], [3, 0, 245, 255]] } else { [g, w, r, b] };
    // CoreGraphics 는 다 투명한 자리의 색을 남기지 않는다.
    let same = |got: [u8; 4], want: [u8; 4]| (got[3], want[3]) == (0, 0) || got.iter().zip(want).all(|(g, w)| g.abs_diff(w) < 12);
    for (name, bytes, size, corners) in [("a.heic", HEIC, (480, 640), heic), ("a.avif", AVIF, (640, 480), [r, g, b, w]), ("b.avif", ALPHA_AVIF, (640, 480), clear)] {
        let p = open(bytes, name).expect(name);
        assert_eq!((p.width, p.height, p.camera_preview, p.alpha_lost), (size.0, size.1, false, false), "{name}");
        for ((x, y), want) in [(0.25, 0.25), (0.75, 0.25), (0.25, 0.75), (0.75, 0.75)].into_iter().zip(corners) {
            let got = at(&p, x, y);
            assert!(same(got, want), "{name} {x} {y}: {got:?}");
        }
    }
    // 프로필을 놓치면 전화기 사진이 물빠진 색으로 보인다.
    assert_eq!(open(HEIC, "a.heic").expect("heic").icc.map(|i| i.len()), Some(598));
}

/// OS 디코더 없이 FFmpeg 만으로도 같게 열린다 — `OS_STILL_FFMPEG=<8.0 이상> cargo test -- --ignored`.
#[test]
#[ignore = "FFmpeg 8.0 이상이 있어야 한다"]
fn ffmpeg_opens_them_as_the_system_does() {
    let ffmpeg = std::path::PathBuf::from(std::env::var_os("OS_STILL_FFMPEG").expect("OS_STILL_FFMPEG"));
    opens_the_samples(|bytes, _| ffmpeg::decode(&ffmpeg, bytes, false));
    // 뒤가 없는 파일은 읽힌 데까지 그린 그림을 온전한 것처럼 주지 않는다.
    assert!(ffmpeg::decode(&ffmpeg, &AVIF[..AVIF.len() * 9 / 10], false).is_err());
    assert!(ffmpeg::decode(&ffmpeg, &HEIC[..HEIC.len() * 9 / 10], false).is_err());
}

/// FFmpeg 로 만든 HDR AVIF(왼쪽은 기준 흰색 203 cd/m², 오른쪽은 그 18%)와 손으로 쓴 OpenEXR 이 sRGB 로, 16비트로 열린다.
#[test]
#[ignore = "FFmpeg 8.0 이상이 있어야 한다"]
fn hdr_pictures_and_openexr_come_out_of_ffmpeg_as_srgb() {
    let ffmpeg = std::path::PathBuf::from(std::env::var_os("OS_STILL_FFMPEG").expect("OS_STILL_FFMPEG"));
    let file = std::env::temp_dir().join(format!("os-still-hdr-{}.avif", std::process::id()));
    for (curve, white, grey) in [("smpte2084", 573, 424), ("arib-std-b67", 721, 446)] {
        let source = format!(
            "color=s=64x64,format=yuv444p10le,geq=lum='if(lt(X,32),{white},{grey})':cb=512:cr=512,setparams=range=tv:color_primaries=bt2020:color_trc={curve}:colorspace=bt2020nc"
        );
        let mut make = std::process::Command::new(&ffmpeg);
        make.args(["-nostdin", "-v", "error", "-y", "-f", "lavfi", "-i", &source, "-frames:v", "1", "-c:v", "libaom-av1", "-still-picture", "1"]).arg(&file);
        assert!(make.status().expect("ffmpeg").success());
        let hdr = std::fs::read(&file).expect("the file");
        std::fs::remove_file(&file).expect("the file");
        let p = ffmpeg::decode(&ffmpeg, &hdr, false).expect(curve);
        // Windows 는 곡선을 말하지 않는다 — FFmpeg 가 있으면 FFmpeg 의 그림을 쓴다.
        #[cfg(windows)]
        assert!(decode(&hdr, "a.avif", Some(&ffmpeg)).is_ok_and(|shown| shown == p), "{curve}");
        for (x, want) in [(0.25, 255u8), (0.75, 118)] {
            assert!(at(&p, x, 0.5)[..3].iter().all(|v| v.abs_diff(want) < 5), "{curve}: {:?}", at(&p, x, 0.5));
        }
        assert!(p.icc.is_none() && p.rgba16.is_some_and(|deep| deep.iter().any(|v| v % 257 != 0)), "{curve}");
    }

    // 파랑 · 초록 · 빨강 순서로 담긴 half. 왼쪽 반은 빨강(1, 0, 0), 오른쪽 반은 회색(0.25)이고, 담은 창은 보이는 창보다 작다.
    let half = |c: usize, i: usize| if i % 8 >= 4 { 0x3400 } else if c == 2 { HALF_ONE } else { 0 };
    for compression in [0, 1, 2, 3, 4, 5, 6, 7] {
        let whole = exr(&["B", "G", "R"], [0, 0, 7, 5], [0, 0, 7, 9], compression, half);
        // 압축 번호만 바꾼 파일이라 압축 없음 말고는 깨진 파일이다 — 검은 그림을 주지 않고 거절해야 한다.
        match (compression, ffmpeg::decode(&ffmpeg, &whole, false)) {
            (0, opened) => {
                let p = opened.expect("a picture");
                assert_eq!((p.width, p.height, at(&p, 0.2, 0.2), at(&p, 0.8, 0.2), at(&p, 0.2, 0.9)), (8, 10, [255, 0, 0, 255], [137, 137, 137, 255], [0, 0, 0, 255]));
            }
            (_, opened) => assert!(opened.is_err() || opened.is_ok_and(|p| at(&p, 0.2, 0.2) == [255, 0, 0, 255]), "{compression}"),
        }
        assert!(ffmpeg::decode(&ffmpeg, &whole[..whole.len() - 1], false).is_err());
    }
    // 깊이 뒤에 색이 있는 파일 — FFmpeg 는 첫 부분이 아닌 부분을 말없이 틀리게 준다.
    let window = [0, 0, 7, 5];
    let several = exr_file(0x1002, &[exr_part(&["Z"], window, window, 0, |_, _| 7), exr_part(&["B", "G", "R"], window, window, 0, half)]);
    let p = ffmpeg::decode(&ffmpeg, &several, false).expect("a picture");
    assert_eq!((p.width, p.height, at(&p, 0.2, 0.2), at(&p, 0.8, 0.2)), (8, 6, [255, 0, 0, 255], [137, 137, 137, 255]));
}

/// Windows 는 이미지 확장이 있어야 해서 JPEG 하나 말고는 평소에 건너뛴다 — `cargo test -- --ignored`. macOS 는 CI 가 전부 돌린다.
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

    #[test]
    #[ignore = "HEIF · HEVC · AV1 이미지 확장이 있어야 한다"]
    fn heic_and_avif_open_whole_and_upright() {
        opens_the_samples(|bytes, name| decode(bytes, name, None));
    }

    /// 왼쪽은 기준 흰색(203 cd/m²), 오른쪽은 그 18% 인 그림. FFmpeg 로 만들었다.
    #[test]
    #[ignore = "HEIF · AV1 이미지 확장이 있어야 한다"]
    fn hdr_pictures_come_out_as_srgb() {
        for (name, bytes) in [("PQ", &include_bytes!("../testdata/hdr-pq.avif")[..]), ("HLG", include_bytes!("../testdata/hdr-hlg.avif"))] {
            let p = decode(bytes, "a.avif", None).expect(name);
            for (x, want) in [(0.25, 255u8), (0.75, 118)] {
                assert!(at(&p, x, 0.5)[..3].iter().all(|v| v.abs_diff(want) < 5), "{name}: {:?}", at(&p, x, 0.5));
            }
            assert!(p.icc.is_none() && p.rgba16.is_some(), "{name}");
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

    /// WIC 가 기준 흰색(203 cd/m²)과 그 18% 를 어떻게 주는지 잰 값 — 실수로 준 빛과 8비트로 누른 값.
    #[cfg(windows)]
    #[test]
    fn the_light_of_hdr_pictures_comes_out_as_srgb() {
        let pq = [(2.544_921_9f32, 0x4117, 223), (0.457_031_25, 0x3750, 112)];
        let hlg = [(29.0, 0x4f40, 132), (6.011_718_8, 0x4603, 66)];
        // 밝은 곳만 있거나 어두운 곳만 있어도 어느 곡선인지 안다(차례로 HLG 62% · 14%, PQ 38%).
        for (bits, shown, want) in [(0x4b3e, 95, 181), (0x3831, 28, 29), (0x3558, 96, 101)] {
            let srgb = os::from_scrgb(&[bits, bits, bits, HALF_ONE], &[shown, shown, shown, 255]);
            assert!((srgb[1] / 257).abs_diff(want) < 2, "{shown}: {}", srgb[1] / 257);
        }
        for (name, white_and_grey) in [("PQ", pq), ("HLG", hlg)] {
            assert!(white_and_grey.iter().all(|(value, bits, _)| crate::light::half(*bits) == *value));
            let light: Vec<u16> = white_and_grey.iter().flat_map(|(_, bits, _)| [*bits, *bits, *bits, HALF_ONE]).collect();
            let shown: Vec<u8> = white_and_grey.iter().flat_map(|(.., v)| [*v, *v, *v, 255]).collect();
            let srgb: Vec<u16> = os::from_scrgb(&light, &shown).chunks_exact(4).map(|p| p[1].div_ceil(257)).collect();
            assert_eq!(srgb, [255, 118], "{name}");
        }
    }

    /// 기본 호출은 48×36 짜리를 본그림이라고 준다 — RAW 디코더를 콕 집어 불러야 센서 크기가 나온다.
    #[test]
    #[ignore = "RAW 이미지 확장이 있어야 한다"]
    fn a_dng_opens_at_the_sensor_size_and_upright() {
        let (w, h) = SENSOR;
        for (orientation, size, bright, dark) in [(1, (w, h), (0.2, 0.5), (0.8, 0.5)), (6, (h, w), (0.5, 0.2), (0.5, 0.8)), (8, (h, w), (0.5, 0.8), (0.5, 0.2))] {
            for name in ["a.dng", "a.DNG", "a.tif"] {
                let p = decode(&dng(orientation, 1), name, None).expect(name);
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
        let p = decode(&damaged, "a.dng", None).expect("the preview");
        assert_eq!((p.width, p.height, p.camera_preview), (36, 48, true));
        // 다른 RAW 는 TIFF 첫 칸의 작은 그림을 본그림이라고 내놓지 않는다.
        assert!(matches!(os::decode(&damaged, "nef", true), Err(Error::UnknownCamera(_))));
    }

    #[test]
    #[ignore = "이미지 확장이 있어야 한다"]
    fn damaged_files_never_panic_the_system_decoders() {
        let mut seed = 0x5eed_0002;
        for (name, whole) in [("a.heic", HEIC.to_vec()), ("a.avif", ALPHA_AVIF.to_vec()), ("a.dng", dng(6, 1))] {
            for _ in 0..300 {
                let _ = decode(&damaged(&whole, &mut seed), name, None);
            }
        }
    }

    /// 실물 견본 표 — `OS_STILL_SAMPLES=<사진 폴더> [OS_STILL_FFMPEG=<FFmpeg>] cargo test --release real_samples -- --ignored --nocapture`.
    /// FFmpeg 를 주면 OS 없이 그것만으로도 열어, 크기와 색이 OS 가 준 것과 얼마나 다른지 적는다.
    #[test]
    #[ignore = "실물 사진 폴더가 있어야 한다"]
    fn real_samples() {
        let folder = std::env::var("OS_STILL_SAMPLES").expect("OS_STILL_SAMPLES");
        let ffmpeg = std::env::var_os("OS_STILL_FFMPEG").map(std::path::PathBuf::from);
        let mut files: Vec<_> = std::fs::read_dir(&folder).expect("folder").flatten().map(|entry| entry.path()).collect();
        files.sort();
        for path in files {
            let (name, bytes) = (path.file_name().expect("name").to_string_lossy().into_owned(), std::fs::read(&path).expect("file"));
            let shown = |opened: Result<Picture, Error>, took: std::time::Duration| match &opened {
                Ok(p) => {
                    let clear = p.rgba.chunks_exact(4).filter(|c| c[3] < 255).count();
                    let icc = p.icc.as_ref().map(Vec::len);
                    format!("{}x{} preview={} cut={} alpha_lost={} clear={clear} icc={icc:?} {}ms", p.width, p.height, p.camera_preview, p.cut_short, p.alpha_lost, took.as_millis())
                }
                Err(e) => format!("{e} {}ms", took.as_millis()),
            };
            let started = std::time::Instant::now();
            let by_os = decode(&bytes, &name, None);
            println!("{name}: {}", shown(by_os.clone(), started.elapsed()));
            if may_be_camera_raw(&bytes) {
                println!("    겉이 TIFF: {:?}, 미리보기 {:?}", raw_in_plain_tiff(&bytes), preview::decode(&bytes).map(|p| (p.width, p.height)));
            }
            let Some(ffmpeg) = &ffmpeg else { continue };
            let started = std::time::Instant::now();
            let by_ffmpeg = ffmpeg::decode(ffmpeg, &bytes, false);
            println!("    FFmpeg {}", shown(by_ffmpeg.clone(), started.elapsed()));
            let (Ok(a), Ok(b)) = (by_os, by_ffmpeg) else { continue };
            if (a.width, a.height) != (b.width, b.height) {
                println!("    !! 크기가 다르다");
                continue;
            }
            // 칸(빨강 · 초록 · 파랑 · 투명)마다 차이의 평균과, 32×32 로 줄였을 때의 가장 큰 차이
            let mean = |c: usize| a.rgba.iter().zip(&b.rgba).skip(c).step_by(4).map(|(a, b)| u64::from(a.abs_diff(*b))).sum::<u64>() as f64 / (a.rgba.len() / 4) as f64;
            let small = |p: &Picture| image::imageops::thumbnail(&RgbaImage::from_raw(p.width, p.height, p.rgba.clone()).expect("rgba"), 32, 32);
            let most = small(&a).iter().zip(small(&b).iter()).map(|(a, b)| a.abs_diff(*b)).max();
            let icc = if a.icc == b.icc { "" } else { " !! ICC 가 다르다" };
            println!("    차이 {:.2} {:.2} {:.2} 투명 {:.2} 줄여서 {} {}{icc}", mean(0), mean(1), mean(2), mean(3), most.unwrap_or(0), if same_picture((a.width, a.height), &a.rgba, &b.rgba) { "같음" } else { "!! 다름" });
        }
    }
}
