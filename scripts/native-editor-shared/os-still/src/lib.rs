//! OS 로 사진 열기 — HEIC · AVIF · 카메라 RAW 를 우리 코드로 풀지 않고 Windows 는 WIC, macOS 는 ImageIO 에 맡긴다(우리 배포물에 디코더를
//! 싣지 않는다). 세 편집기가 한 벌을 같이 쓴다.
//!
//! 부르는 쪽은 스스로 못 여는 형식만 넘긴다. OS 가 카메라 RAW 를 못 열면(없는 확장 · 모르는 기종 · Linux) 파일 속 JPEG 미리보기를 돌려주고
//! [`Picture::camera_preview`] 로 밝힌다. 사진이 온전하지 않다는 칸([`Picture::camera_preview`] · [`Picture::alpha_lost`] ·
//! [`Picture::cut_short`])이 켜져 있으면 화면에도 적어야 한다.

use image::metadata::Orientation;
use image::{DynamicImage, RgbaImage};

mod cut_short;
mod preview;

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
    /// 파일에는 투명 정보가 있는데 OS 가 주지 않아 불투명하게 나왔다.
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
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// 상한을 넘었다 — 다른 디코더로 다시 시도하지 말 것.
    TooLarge,
    /// 이 컴퓨터로는 못 연다(까닭은 로그용 영어). 다른 길(FFmpeg 등)이 있으면 그리로 넘긴다.
    CannotOpen(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooLarge => f.write_str("the picture is too large"),
            Self::CannotOpen(why) => write!(f, "the operating system can't open the picture: {why}"),
        }
    }
}

impl std::error::Error for Error {}

/// `bytes` 를 연다. `name` 은 확장자만 쓴다 — RAW 는 대부분 TIFF 라 내용만으로는 OS 가 알아보지 못하는 것이 있다.
/// 2400만 화소 RAW 에 1초 넘게 걸린다(실측) — 창 스레드에서 부르지 말 것.
pub fn decode(bytes: &[u8], name: &str) -> Result<Picture, Error> {
    if bytes.len() > MAX_BYTES {
        return Err(Error::TooLarge);
    }
    let extension = name.rsplit_once('.').map_or(String::new(), |(_, e)| e.to_ascii_lowercase());
    let raw = may_be_camera_raw(bytes);
    let picture = match os::decode(bytes, &extension, raw) {
        // HEIF · AVIF 에서는 미리보기를 찾지 않는다 — EXIF 에 든 손톱만 한 그림을 사진이라고 돌려주면, 본그림을 열 수 있는 다음 길(FFmpeg)을 막는다.
        Err(Error::CannotOpen(why)) if raw => preview::decode(bytes).ok_or(Error::CannotOpen(why)),
        opened => opened,
    }?;
    Ok(Picture { cut_short: raw && cut_short::is_cut_short(bytes), ..picture })
}

/// HEIF · AVIF 에 투명 보조 그림이 있는지 — 그릇을 풀지 않고, 표준이 그 그림에 붙이게 한 이름만 찾는다.
#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
fn names_alpha(bytes: &[u8]) -> bool {
    // 차례로 MIAF(AVIF 와 새 HEIC) · HEVC · AVC 의 이름. 끝의 0 까지 본다 — 같은 앞머리의 다른 번호는 깊이 같은 다른 그림이다.
    let names: [&[u8]; 3] = [b"urn:mpeg:mpegB:cicp:systems:auxiliary:alpha\0", b"urn:mpeg:hevc:2015:auxid:1\0", b"urn:mpeg:avc:2015:auxid:1\0"];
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
