//! OpenEXR — 머리글만 읽고, 그림은 사용자의 FFmpeg 가 푼 실수 값을 받아 sRGB 로 옮긴다. 압축을 푸는 코드는 두지 않는다.
//!
//! FFmpeg 는 머리글의 일부만 본다. 앞 조각만 있는 파일의 나머지를 검게, 밝기와 색 차이로 담은 그림을 흑백으로, 일부 DWA 를 다른 그림으로, 첫 부분이
//! 아닌 부분(part)을 검게 또는 다른 부분의 그림으로 내면서 아무 말도 하지 않는다(8.0 · 9.0.1 실측). 그래서 바르게 푸는 모양인지 여기서 먼저 보고,
//! 부분이 여럿이면 보일 것 하나만 담은 파일로 고쳐 준다.

use std::path::Path;

use crate::ffmpeg::{PHOTO, cannot, check_version, input, run, words};
use crate::light::{Chroma, chroma, from_light, half};
use crate::{DEEP_PIXELS, Error, Picture, check_size};

/// 부분의 수 상한. 층마다 부분을 나눈 렌더링도 백 개 안팎이다. 부분 하나는 아홉 바이트로도 적을 수 있어, 읽는 동안의 메모리가 파일의 수십 배가 된다.
const MAX_PARTS: usize = 4096;

/// 보일 그림이 든 부분(part)의 머리글.
#[derive(Debug, PartialEq)]
pub(crate) struct Head {
    pub size: (u32, u32),
    pub chroma: Chroma,
    /// 부분이 여럿인 파일이면, 이 부분만 담은 파일
    pub alone: Option<Vec<u8>>,
}

/// 그림 칸(channel)의 표본 종류
const HALF: u32 = 1;
const FLOAT: u32 = 2;

/// 부분 하나의 머리글에서 쓰는 칸들
#[derive(Default)]
struct Part<'a> {
    /// 이 부분의 머리글 전체(끝의 0 까지)
    head: &'a [u8],
    /// (이름, 종류)
    channels: Vec<(&'a [u8], u32)>,
    subsampled: bool,
    compression: u8,
    /// x · y 의 처음, x · y 의 끝(그 자리를 포함한다)
    data: [i32; 4],
    display: [i32; 4],
    tile: Option<[u32; 2]>,
    kind: &'a [u8],
    chunks: Option<u32>,
    chroma: Option<Chroma>,
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, count: usize) -> Option<&'a [u8]> {
        let (taken, rest) = self.0.split_at_checked(count)?;
        self.0 = rest;
        Some(taken)
    }

    /// 0 으로 끝나는 이름
    fn text(&mut self) -> Option<&'a [u8]> {
        let text = self.take(self.0.iter().position(|b| *b == 0)?)?;
        self.take(1)?;
        Some(text)
    }

    fn number(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }

    fn numbers<const N: usize>(&mut self) -> Option<[u32; N]> {
        let mut all = [0; N];
        for one in &mut all {
            *one = self.number()?;
        }
        Some(all)
    }
}

/// 머리글이 끊겼거나 표준과 다르면 없다.
fn part<'a>(file: &mut Reader<'a>) -> Option<Part<'a>> {
    let mut part = Part::default();
    let start = file.0;
    loop {
        let name = file.text()?;
        if name.is_empty() {
            return Some(Part { head: &start[..start.len() - file.0.len()], ..part });
        }
        let _kind = file.text()?;
        let size = file.number()?;
        let mut value = Reader(file.take(size as usize)?);
        let window = |mut value: Reader<'_>| Some(value.numbers::<4>()?.map(|v| v as i32));
        match name {
            b"channels" => loop {
                let name = value.text()?;
                if name.is_empty() {
                    break;
                }
                let [kind, _, across, down] = value.numbers()?;
                part.channels.push((name, kind));
                part.subsampled |= [across, down] != [1, 1];
            },
            b"compression" => part.compression = *value.0.first()?,
            b"dataWindow" => part.data = window(value)?,
            b"displayWindow" => part.display = window(value)?,
            b"tiles" => part.tile = Some(value.numbers()?),
            b"type" => part.kind = value.0,
            b"chunkCount" => part.chunks = Some(value.number()?),
            b"chromaticities" => {
                let [rx, ry, gx, gy, bx, by, wx, wy] = value.numbers()?.map(f32::from_bits);
                part.chroma = Some([[rx, ry], [gx, gy], [bx, by], [wx, wy]]);
            }
            _ => {}
        }
    }
}

/// FFmpeg 에 맡겨도 되는 그림을 찾는다. 아니면 까닭(로그용 영어)을 댄다.
pub(crate) fn head(bytes: &[u8]) -> Result<Head, Error> {
    let broken = || cannot("the head of the OpenEXR file is broken");
    let mut file = Reader(bytes.get(4..).ok_or_else(broken)?);
    let flags = file.number().ok_or_else(broken)?;
    let several = flags & 0x1000 != 0;
    let mut parts = Vec::new();
    // 부분이 여럿이면 빈 머리글이 끝을 알린다.
    while parts.is_empty() || (several && file.0.first().ok_or_else(broken)? != &0) {
        if parts.len() == MAX_PARTS {
            return Err(cannot("the OpenEXR file has too many parts"));
        }
        parts.push(part(&mut file).ok_or_else(broken)?);
    }
    if several {
        file.take(1);
    }
    let has = |part: &Part, name: &[u8]| part.channels.iter().any(|(c, _)| *c == name);
    let shows = |part: &Part, names: &[&[u8]]| names.iter().all(|name| has(part, name));
    let shown = parts.iter().position(|p| shows(p, &[b"R", b"G", b"B"])).or_else(|| parts.iter().position(|p| shows(p, &[b"Y"])));
    let number = shown.ok_or_else(|| cannot("the OpenEXR file has no R, G, B or Y channel of its own"))?;
    let shown = &parts[number];
    // 줄로 담은 그림에도 타일 크기 칸이 남아 있을 수 있다. 부분이 하나면 앞머리의 표시가, 여럿이면 종류가 말한다.
    let tile = shown.tile.filter(|_| if several { shown.kind.starts_with(b"tiled") } else { flags & 0x200 != 0 });

    // FFmpeg 는 칸 이름의 첫 글자 여럿을 색 하나로 본다(X · U 도 빨강, V · Y 도 초록, Z · W 도 파랑) — 앞선 것이 이긴다.
    let colors: &[&[u8]] = if has(shown, b"R") { &[b"R", b"G", b"B", b"A"] } else { &[b"Y", b"A"] };
    let kinds: Vec<(&[u8], u32)> = shown.channels.iter().copied().filter(|(name, _)| colors.contains(name)).collect();
    let taken_for_a_color =
        |name: &[u8]| matches!(name, [c] if b"XUVYWZxuvywzrgba".contains(c)) && !colors.contains(&name) && !name.eq_ignore_ascii_case(b"z");
    let unlike = shown.channels.iter().any(|(name, _)| taken_for_a_color(name) || [&b"RY"[..], b"BY"].contains(name));
    let kind = kinds[0].1;
    if unlike || shown.subsampled || !matches!(kind, HALF | FLOAT) || kinds.iter().any(|(_, k)| *k != kind) || shown.kind.starts_with(b"deep") {
        return Err(cannot("FFmpeg can't show the channels of this OpenEXR file"));
    }
    let lines = match shown.compression {
        // 없음 · RLE · ZIPS / ZIP · PXR24 / PIZ · B44 · B44A
        0..=2 => 1,
        3 | 5 => 16,
        4 | 6 | 7 => 32,
        // DWAA · DWAB — 색 셋만 든 줄 그림과, 투명까지 든 half 줄 그림만 맞게 푼다.
        8 | 9 if tile.is_none() && shown.channels.len() == kinds.len() && matches!((kinds.len(), kind), (3, _) | (4, HALF)) => {
            [32, 256][usize::from(shown.compression) - 8]
        }
        _ => return Err(cannot("FFmpeg can't decompress this OpenEXR file")),
    };

    let side = |from: i32, to: i32| u32::try_from(i64::from(to) - i64::from(from) + 1).unwrap_or(0);
    let size = |[left, top, right, bottom]: [i32; 4]| (side(left, right), side(top, bottom));
    let (shown_size, stored) = (size(shown.display), size(shown.data));
    for (width, height) in [shown_size, stored] {
        check_size(width, height)?;
        if u64::from(width) * u64::from(height) > DEEP_PIXELS {
            return Err(Error::TooLarge);
        }
    }
    // FFmpeg 는 보이는 창이 0, 0 에서 시작하는 것으로 본다.
    if shown.display[..2] != [0, 0] {
        return Err(cannot("the picture of this OpenEXR file doesn't start at 0, 0"));
    }
    let count = match tile {
        Some([width, height]) if width != 0 && height != 0 => u64::from(stored.0.div_ceil(width)) * u64::from(stored.1.div_ceil(height)),
        Some(_) => return Err(broken()),
        None => u64::from(stored.1.div_ceil(lines)),
    };
    // 부분마다 조각의 자리 표가 머리글 뒤에 차례로 있다.
    let before = parts[..number].iter().try_fold(0u64, |sum, p| Some(sum + u64::from(p.chunks?) * 8)).ok_or_else(broken)?;
    let table = usize::try_from(before).ok().and_then(|before| file.0.get(before..)).ok_or_else(broken)?;
    // 조각의 머리: 부분 번호(여럿일 때), 줄 번호나 타일 자리 넷, 길이. 부분 번호는 떼고 본다.
    let sized = if tile.is_some() { 16 } else { 4 };
    let block = |offset: &[u8]| {
        let at = usize::try_from(u64::from_le_bytes(offset.try_into().ok()?)).ok().filter(|at| *at != 0)?;
        let block = bytes.get(at.checked_add(if several { 4 } else { 0 })?..)?;
        let size = Reader(block.get(sized..)?).number()? as usize;
        block.get(..size.checked_add(sized + 4)?)
    };
    let table_size = usize::try_from(count * 8).map_err(|_| broken())?;
    let blocks = table.get(..table_size).and_then(|table| table.chunks_exact(8).map(block).collect::<Option<Vec<_>>>());
    let blocks = blocks.ok_or_else(|| cannot("a part of the OpenEXR file is missing"))?;
    // 같은 조각을 여러 번 적은 표가 파일보다 많은 메모리를 잡게 하지 않는다.
    if blocks.iter().map(|block| block.len()).sum::<usize>() > bytes.len() {
        return Err(broken());
    }
    let alone = several.then(|| {
        let flags = flags & !0x1000 | if tile.is_some() { 0x200 } else { 0 };
        let mut file = [&bytes[..4], &flags.to_le_bytes(), shown.head].concat();
        let mut at = file.len() + table_size;
        for block in &blocks {
            file.extend((at as u64).to_le_bytes());
            at += block.len();
        }
        blocks.iter().for_each(|block| file.extend_from_slice(block));
        file
    });
    Ok(Head { size: shown_size, chroma: shown.chroma.unwrap_or_else(|| chroma("")), alone })
}

pub(crate) fn decode(ffmpeg: &Path, folder: &Path, bytes: &[u8]) -> Result<Picture, Error> {
    let head = head(bytes)?;
    if let Some(alone) = &head.alone {
        let photo = folder.join(PHOTO);
        std::fs::write(&photo, alone).map_err(|e| cannot(format!("{}: {e}", photo.display())))?;
    }
    // 형식을 바꾸는 필터는 실수를 0 ~ 1 의 정수로 잘라 버린다. 푼 그대로 받는다.
    let mut args = words(&["-nostdin", "-nostats", "-loglevel", "level+info", "-xerror"]);
    args.extend(input(folder, "exr_pipe"));
    args.extend(words(&["-frames:v", "1", "-c:v", "rawvideo", "-f", "rawvideo", "pipe:1"]));
    let (width, height) = head.size;
    let ran = run(ffmpeg, &args, u64::from(width) * u64::from(height) * 16 + 1)?;
    check_version(&ran.said)?;
    // 깨진 조각은 검게 두고 오류라고 적기만 한다.
    if let Some(trouble) = ran.trouble().or((!ran.well).then_some("it stopped")) {
        return Err(cannot(format!("FFmpeg: {trouble}")));
    }
    let written = ran.said.lines().filter_map(|line| line.split_once(": Video: rawvideo")).next_back();
    let format = written.and_then(|(_, rest)| rest.split(", ").nth(1)?.split('(').next()).unwrap_or_default();
    picture(&head, format, &ran.out).ok_or_else(|| cannot(format!("FFmpeg gave no whole picture ({format})")))
}

/// FFmpeg 가 `format` 으로 낸 표본들(색마다 한 판씩)로 그림을 만든다.
pub(crate) fn picture(head: &Head, format: &str, samples: &[u8]) -> Option<Picture> {
    let (order, deep) = format.strip_suffix("le")?.split_at_checked(format.len().checked_sub(5)?)?;
    // 빨강 · 초록 · 파랑 · 투명이 몇 번째 판에 있는지. 흑백에 투명이 있으면 두 값이 픽셀마다 나란히 온다.
    let (places, side_by_side): (&[usize], bool) = match order {
        "gbrap" => (&[2, 0, 1, 3], false),
        "gbrp" => (&[2, 0, 1], false),
        "gray" => (&[0, 0, 0], false),
        "ya" => (&[0, 0, 0, 1], true),
        _ => return None,
    };
    let bytes = match deep {
        "f16" => 2,
        "f32" => 4,
        _ => return None,
    };
    let (width, height) = head.size;
    let pixels = width as usize * height as usize;
    let planes = places.iter().max()? + 1;
    if samples.len() != pixels * planes * bytes {
        return None;
    }
    let sample = |place: usize, i: usize| {
        let at = if side_by_side { i * planes + place } else { place * pixels + i } * bytes;
        match samples[at..at + bytes] {
            [a, b] => half(u16::from_le_bytes([a, b])),
            [a, b, c, d] => f32::from_le_bytes([a, b, c, d]),
            _ => 0.0,
        }
    };
    // 투명 칸을 비워 둔 채 색만 채운 파일이 있다(실측). 그대로 따르면 아무것도 보이지 않는다.
    let alpha = places.get(3).filter(|place| (0..pixels).any(|i| sample(**place, i) > 0.0));
    let pixel = |i: usize| {
        // 투명은 색에 미리 곱해져 있다.
        let alpha = alpha.map_or(1.0, |place| sample(*place, i).clamp(0.0, 1.0));
        let color = |place: usize| if alpha > 0.0 { sample(places[place], i) / alpha } else { 0.0 };
        [color(0), color(1), color(2), alpha]
    };
    Some(Picture { width, height, ..Picture::default() }.with_deep(from_light((0..pixels).map(pixel), &head.chroma)))
}
