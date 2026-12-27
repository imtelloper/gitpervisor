//! OS 로 사진 열기 — HEIC · AVIF · 카메라 RAW 를 우리 코드로 풀지 않고 Windows 는 WIC, macOS 는 ImageIO 에 맡긴다(우리 배포물에 디코더를
//! 싣지 않는다). 세 편집기가 한 벌을 같이 쓴다.
//!
//! 부르는 쪽은 스스로 못 여는 형식만 넘긴다. OS 가 HEIC · AVIF 를 못 열면(없는 확장 · Linux) 사용자가 받은 FFmpeg 에 파일째 넘긴다. 카메라 RAW 를
//! 못 열면(없는 확장 · 모르는 기종 · Linux) 파일 속 미리보기를 돌려주고 [`Picture::camera_preview`] 로 밝힌다 — FFmpeg 는 RAW 를 카메라처럼
//! 현상하지 못해 쓰지 않는다. 사진이 온전하지 않다는 칸([`Picture::camera_preview`] · [`Picture::alpha_lost`] · [`Picture::cut_short`])이 켜져
//! 있으면 화면에도 적어야 한다.

use std::path::Path;

use image::metadata::Orientation;
use image::{DynamicImage, RgbaImage};

mod cut_short;
mod ffmpeg;
mod preview;
mod tiff;

pub use tiff::raw_in_plain_tiff;

#[cfg_attr(windows, path = "wic.rs")]
#[cfg_attr(target_os = "macos", path = "image_io.rs")]
#[cfg_attr(not(any(windows, target_os = "macos")), path = "no_os_decoder.rs")]
mod os;

/// 이보다 큰 파일은 열지 않는다(RAW 한 장은 수백 MB 까지다).
pub const MAX_BYTES: usize = 1 << 30;
/// 가로 · 세로 상한.
pub const MAX_SIDE: u32 = 65_535;
/// 픽셀 수 상한 — RGBA 로 1GiB. 작은 파일이 큰 크기를 적어 메모리를 채우는 것을 막는다.
pub const MAX_PIXELS: u64 = 1 << 28;

/// 바로 세운 그림(회전값을 이미 적용했다 — 다시 돌리지 말 것).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    /// 위 줄부터, 알파를 곱하지 않은 RGBA 8비트. 10비트 AVIF 와 RAW 도 Windows 디코더는 8비트로만 준다(실측) — 더 넓은 칸을 둘 까닭이 없다.
    pub rgba: Vec<u8>,
    /// 픽셀의 ICC 프로필. 없으면 sRGB 로 본다.
    pub icc: Option<Vec<u8>>,
    /// 본그림이 아니라 카메라가 파일에 넣어 둔 미리보기다 — 본그림보다 작을 수 있고, 카메라가 색과 노출을 이미 정한 그림이다.
    pub camera_preview: bool,
    /// 파일에는 투명 정보가 있는데 OS 도 FFmpeg 도 주지 않아 불투명하게 나왔다.
    pub alpha_lost: bool,
    /// RAW 파일의 뒷부분이 없다 — 그림 일부가 비거나 깨져 있을 수 있다. 확실할 때만 켠다.
    pub cut_short: bool,
}

impl Picture {
    /// 저장된 방향의 그림을 세운다.
    fn upright(mut self, orientation: Orientation) -> Self {
        if orientation != Orientation::NoTransforms {
            let stored = RgbaImage::from_raw(self.width, self.height, self.rgba).expect("rgba holds width * height pixels");
            let mut turned = DynamicImage::ImageRgba8(stored);
            turned.apply_orientation(orientation);
            (self.width, self.height) = (turned.width(), turned.height());
            self.rgba = turned.into_rgba8().into_raw();
        }
        self
    }

    /// 불투명하게 온 이 그림에 `also` 의 투명을 입힌다. 색과 방향은 그대로 둔다. 다른 그림이거나 거기에도 투명이 없으면 그대로다.
    fn with_alpha_of(mut self, also: &Self) -> Self {
        let size = (self.width, self.height);
        if !also.alpha_lost && size == (also.width, also.height) && same_picture(size, &self.rgba, &also.rgba) {
            self.rgba.chunks_exact_mut(4).zip(also.rgba.chunks_exact(4)).for_each(|(pixel, also)| pixel[3] = also[3]);
            self.alpha_lost = false;
        }
        self
    }
}

/// 크기가 같은 두 RGBA 그림이 같은 자리에 같은 것을 보이는지(투명은 빼고).
fn same_picture((width, height): (u32, u32), a: &[u8], b: &[u8]) -> bool {
    // 작게 줄여 본다 — 경계와 색을 읽는 방식의 차이는 세지 않는다.
    let small = |rgba| image::ImageBuffer::<image::Rgba<u8>, &[u8]>::from_raw(width, height, rgba).map(|p| image::imageops::thumbnail(&p, 32, 32));
    small(a).zip(small(b)).is_some_and(|(a, b)| a.pixels().zip(b.pixels()).all(|(a, b)| (0..3).all(|c| a[c].abs_diff(b[c]) < 48)))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// 상한을 넘었다 — 다른 디코더로 다시 시도하지 말 것.
    TooLarge,
    /// RAW 파일의 뒷부분이 없어 열 수 없다 — 이미지 확장을 받아도 열리지 않는다.
    CutShort,
    /// 이 컴퓨터로는 못 연다(까닭은 로그용 영어).
    CannotOpen(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooLarge => f.write_str("the picture is too large"),
            Self::CutShort => f.write_str("the end of the raw file is missing"),
            Self::CannotOpen(why) => write!(f, "the operating system can't open the picture: {why}"),
        }
    }
}

impl std::error::Error for Error {}

/// `bytes` 를 연다. `name` 은 확장자만 쓴다 — RAW 는 대부분 TIFF 라 내용만으로는 OS 가 알아보지 못하는 것이 있다.
/// `ffmpeg` 는 사용자가 받은 FFmpeg 실행 파일의 절대 경로다. 없으면 OS 가 여는 것만 연다.
/// 2400만 화소 RAW 에 1초 넘게 걸린다(실측) — 창 스레드에서 부르지 말 것.
pub fn decode(bytes: &[u8], name: &str, ffmpeg: Option<&Path>) -> Result<Picture, Error> {
    if bytes.len() > MAX_BYTES {
        return Err(Error::TooLarge);
    }
    let extension = name.rsplit_once('.').map_or(String::new(), |(_, e)| e.to_ascii_lowercase());
    let raw = may_be_camera_raw(bytes);
    // 디버그 빌드에서만 있는 스위치 — 디코더가 없는 컴퓨터의 화면을 이 컴퓨터에서 본다.
    let opened = if cfg!(debug_assertions) && std::env::var_os("OS_STILL_NO_SYSTEM").is_some() {
        Err(Error::CannotOpen("OS_STILL_NO_SYSTEM is set".into()))
    } else {
        os::decode(bytes, &extension, raw)
    };
    if raw {
        let cut_short = cut_short::is_cut_short(bytes);
        return match opened {
            Err(Error::CannotOpen(why)) => preview::decode(bytes).ok_or(if cut_short { Error::CutShort } else { Error::CannotOpen(why) }),
            opened => opened,
        }
        .map(|picture| Picture { cut_short, ..picture });
    }
    // HEIF · AVIF 에서는 미리보기를 찾지 않는다 — EXIF 에 든 손톱만 한 그림을 사진이라고 돌려주게 된다.
    match (opened, ffmpeg) {
        (Err(Error::CannotOpen(why)), Some(ffmpeg)) => ffmpeg::decode(ffmpeg, bytes).map_err(|e| match e {
            Error::CannotOpen(also) => Error::CannotOpen(format!("{why}; {also}")),
            e => e,
        }),
        (Ok(picture), Some(ffmpeg)) if picture.alpha_lost => Ok(match ffmpeg::decode(ffmpeg, bytes) {
            Ok(also) => picture.with_alpha_of(&also),
            Err(_) => picture,
        }),
        (opened, _) => opened,
    }
}

/// HEIF · AVIF 에 투명 보조 그림이 있는지 — 표준이 그 그림에 붙이게 한 이름만 찾는다.
fn names_alpha(bytes: &[u8]) -> bool {
    // 차례로 MIAF(AVIF 와 새 HEIC) · HEVC · AVC 의 이름. 끝의 0 까지 본다 — 같은 앞머리의 다른 번호는 깊이 같은 다른 그림이다.
    names(bytes, &[b"urn:mpeg:mpegB:cicp:systems:auxiliary:alpha\0", b"urn:mpeg:hevc:2015:auxid:1\0", b"urn:mpeg:avc:2015:auxid:1\0"])
}

/// 그릇을 풀지 않고, 어디엔가 이 이름이 적혀 있는지만 본다.
fn names(bytes: &[u8], names: &[&[u8]]) -> bool {
    names.iter().any(|name| bytes.windows(name.len()).any(|w| w == *name))
}

/// HEIF · AVIF · JPEG XL · OpenEXR 이 아니면 카메라 RAW 로 본다. RAW 앞머리는 제조사마다 달라 다 적을 수 없고, 어떤 형식인지는 부르는 쪽이 이미 가렸다.
fn may_be_camera_raw(bytes: &[u8]) -> bool {
    let iso_picture = bytes.get(4..8) == Some(b"ftyp") && bytes.get(8..12) != Some(b"crx ");
    !(iso_picture || bytes.starts_with(&[0xff, 0x0a]) || bytes.starts_with(b"\0\0\0\x0cJXL ") || bytes.starts_with(&[0x76, 0x2f, 0x31, 0x01]))
}

/// 픽셀을 풀기 전에 부른다.
fn check_size(width: u32, height: u32) -> Result<(), Error> {
    if width == 0 || height == 0 {
        return Err(Error::CannotOpen("the picture has no pixels".into()));
    }
    if width > MAX_SIDE || height > MAX_SIDE || u64::from(width) * u64::from(height) > MAX_PIXELS {
        return Err(Error::TooLarge);
    }
    Ok(())
}

#[cfg(test)]
mod tests;
