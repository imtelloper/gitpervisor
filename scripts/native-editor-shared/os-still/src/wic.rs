//! Windows — WIC. HEIF · AV1 · RAW 디코더는 Windows 의 이미지 확장이 준다(Windows 11 24H2 부터 기본, 그 전 판 · Server 는 없을 수 있다).

use std::ffi::c_void;

use image::metadata::Orientation;
use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_ContainerFormatRaw, GUID_WICPixelFormat8bppGray, GUID_WICPixelFormat32bppRGBA, GUID_WICPixelFormat64bppRGBA,
    GUID_WICPixelFormat64bppRGBAHalf, IWICBitmapDecoder, IWICBitmapFrameDecode, IWICImagingFactory, IWICPixelFormatInfo2, IWICStream,
    WICColorContextProfile, WICConvertBitmapSource, WICDecodeMetadataCacheOnDemand, WICPixelFormatNumericRepresentationFloat,
};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize};
use windows::core::{GUID, HRESULT, IUnknown, IUnknown_Vtbl, Interface, Result as ComResult, w};

use crate::light::{WHITE, chroma, from_light, half};
use crate::{DEEP_PIXELS, Error, Picture, check_size, names_alpha};

impl From<windows::core::Error> for Error {
    fn from(e: windows::core::Error) -> Self {
        Self::CannotOpen(e.to_string())
    }
}

pub(crate) fn decode(bytes: &[u8], extension: &str, raw: bool) -> Result<Picture, Error> {
    let _com = ComGuard::init()?;
    // SAFETY: ComGuard 가 이 스레드의 COM 을 초기화했다.
    let wic: IWICImagingFactory = unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)? };
    if !raw {
        let picture = read_picture(&wic, open_any(&wic, bytes)?, false)?;
        return Ok(Picture { alpha_lost: picture.alpha_lost && names_alpha(bytes), ..picture });
    }
    // RAW 는 디코더를 콕 집어 부른다. 고르기를 WIC 에 맡기면 DNG 는 320×240 같은 미리보기가 본그림인 것처럼 나오고(실측), 다른 RAW 도 겉이
    // TIFF 라 TIFF 디코더가 첫 칸의 작은 그림을 낼 수 있다.
    // SAFETY: 부를 수 있는 WIC 다.
    let decoder = unsafe { wic.CreateDecoder(&GUID_ContainerFormatRaw, std::ptr::null()) };
    // 이미지 확장이 없으면 디코더를 부르는 것부터 안 된다(실측). 불렀는데 못 열면 모르는 기종이거나 망가진 파일이다.
    let installed = decoder.is_ok();
    // SAFETY: 살아 있는 스트림을 넘긴다.
    let opened = decoder.and_then(|d| unsafe { d.Initialize(&stream(&wic, bytes)?, WICDecodeMetadataCacheOnDemand).map(|()| d) });
    match opened.map_err(Error::from).and_then(|d| read_picture(&wic, d, true)) {
        // 센서 데이터가 손실 압축인 DNG 등 — 기본 DNG 디코더가 미리보기라도 크게 준다.
        Err(Error::CannotOpen(why)) if extension == "dng" => open_any(&wic, bytes)
            .map_err(Error::from)
            .and_then(|d| read_picture(&wic, d, true))
            .map(|p| Picture { camera_preview: true, ..p })
            .map_err(|_| Error::CannotOpen(why)),
        opened => opened,
    }
    .map_err(|e| match e {
        Error::CannotOpen(why) if installed => Error::UnknownCamera(why),
        e => e,
    })
}

fn stream(wic: &IWICImagingFactory, bytes: &[u8]) -> ComResult<IWICStream> {
    // SAFETY: 스트림은 `bytes` 를 복사하지 않고 가리킨다 — 이 모듈이 만든 WIC 객체는 모두 `decode` 안에서 끝난다.
    unsafe {
        let stream = wic.CreateStream()?;
        stream.InitializeFromMemory(bytes)?;
        Ok(stream)
    }
}

fn open_any(wic: &IWICImagingFactory, bytes: &[u8]) -> ComResult<IWICBitmapDecoder> {
    // SAFETY: 살아 있는 스트림을 넘긴다.
    unsafe { wic.CreateDecoderFromStream(&stream(wic, bytes)?, std::ptr::null(), WICDecodeMetadataCacheOnDemand) }
}

/// 첫 장을 읽는다. HEIF 는 디코더가 회전까지 해서 주고, RAW 는 센서 방향 그대로 주며 회전값만 따로 알린다(실측) — `raw` 에만 돌린다.
/// `alpha_lost` 는 "OS 가 투명을 주지 않았다"는 뜻일 뿐이다 — 파일에 투명이 있었는지는 부르는 쪽이 본다.
fn read_picture(wic: &IWICImagingFactory, decoder: IWICBitmapDecoder, raw: bool) -> Result<Picture, Error> {
    // SAFETY: 살아 있는 객체만 쓰고, 버퍼는 줄 길이 × 줄 수만큼 잡는다. 크기 상한 덕에 u32 를 넘지 않는다.
    unsafe {
        let frame = decoder.GetFrame(0)?;
        let (mut width, mut height) = (0, 0);
        frame.GetSize(&mut width, &mut height)?;
        check_size(width, height)?;
        let size = width as usize * height as usize;
        let sixteens = |form: &GUID| -> ComResult<Vec<u16>> {
            let mut pixels = vec![0u16; size * 4];
            let (_, bytes, _) = pixels.align_to_mut::<u8>();
            WICConvertBitmapSource(form, &frame)?.CopyPixels(std::ptr::null(), width * 8, bytes)?;
            Ok(pixels)
        };
        let eights = || -> ComResult<Vec<u8>> {
            let mut rgba = vec![0; size * 4];
            WICConvertBitmapSource(&GUID_WICPixelFormat32bppRGBA, &frame)?.CopyPixels(std::ptr::null(), width * 4, &mut rgba)?;
            Ok(rgba)
        };
        let form: IWICPixelFormatInfo2 = wic.CreateComponentInfo(&frame.GetPixelFormat()?)?.cast()?;
        let empty = Picture { width, height, ..Picture::default() };
        let small = size as u64 <= DEEP_PIXELS;
        let mut picture = if form.GetNumericRepresentation()? == WICPixelFormatNumericRepresentationFloat {
            // HDR 그림은 빛의 양을 실수로 준다. 8비트로 달라고 하면 WIC 가 제 식으로 누르는데, 기준 흰색이 255 가 아니라 PQ 는 223, HLG 는
            // 132 가 된다(실측). 그래도 실수로 받기에 너무 큰 그림은 그렇게 연다.
            let picture = if small {
                empty.with_deep(from_scrgb(&sixteens(&GUID_WICPixelFormat64bppRGBAHalf)?, &eights()?))
            } else {
                Picture { rgba: eights()?, ..empty }
            };
            Picture { light_guessed: true, ..picture }
        } else {
            // 색 정보를 못 읽는다고 그림까지 버리지는 않는다 — sRGB 로 본다.
            let empty = Picture { icc: icc_profile(wic, &frame).unwrap_or(None), ..empty };
            // 색 셋을 네 바이트에 담는 8비트 형식(32bppBGR)도 있다.
            if small && form.GetBitsPerPixel()? >= form.GetChannelCount()? * 16 {
                empty.with_deep(sixteens(&GUID_WICPixelFormat64bppRGBA)?)
            } else {
                Picture { rgba: eights()?, ..empty }
            }
        };
        let mut stored = None;
        if raw {
            stored = orientation(&frame);
        } else if let Some(alpha) = alpha_map(&frame, width, height) {
            picture.set_alpha(alpha.into_iter());
        } else {
            picture.alpha_lost = picture.rgba.chunks_exact(4).all(|pixel| pixel[3] == 255);
        }
        Ok(picture.upright(stored.unwrap_or(Orientation::NoTransforms)))
    }
}

/// WIC 가 16비트 실수로 준 HDR 그림(sRGB 의 삼원색, 1.0 = 80 cd/m²)을 sRGB 로 옮긴다.
/// PQ 는 그 빛 그대로지만 HLG 는 10000 cd/m² 짜리 화면에 낸 빛이라(실측: 장면 빛의 밝기에 1.1 제곱) 1000 cd/m² 화면의 것으로 되돌린다.
/// 어느 쪽인지 WIC 는 말하지 않으므로, WIC 가 누른 8비트 값 `shown` 으로 가린다 — 같은 빛이 PQ 에서 훨씬 밝다. 가장 밝은 색의 빛이 0.2 · 1 · 12 · 60 일 때
/// PQ 는 75 · 155 · 249 · 254 이상, HLG 는 17 · 37 · 103 · 186 이하다(회색 · 원색 · 살색으로 잰 값). 그 사이를 95 × 빛^0.2 가 지난다.
/// 선형으로 담은 그림은 PQ 와 구별되지 않아 어둡게 나온다.
pub(crate) fn from_scrgb(light: &[u16], shown: &[u8]) -> Vec<u16> {
    let light = light.chunks_exact(4).map(|p| [half(p[0]), half(p[1]), half(p[2]), half(p[3])]);
    let told = light.clone().map(|[r, g, b, _]| r.max(g).max(b)).zip(shown.chunks_exact(4)).filter(|(light, _)| (0.2..60.0).contains(light));
    let hlg = told.map(|(light, p)| if f32::from(p[0].max(p[1]).max(p[2])) < 95.0 * light.powf(0.2) { 1i64 } else { -1 }).sum::<i64>() > 0;
    let to_white = |[r, g, b, alpha]: [f32; 4]| {
        let luminance = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        let scale = 80.0 / WHITE * if hlg { 0.1 * (luminance.max(0.0) / 125.0).powf(1.0 / 11.0) } else { 1.0 };
        [r * scale, g * scale, b * scale, alpha]
    };
    from_light(light.map(to_white), &chroma("bt709"))
}

/// `IWICBitmapFrameChainReader`(Windows SDK 26100 의 wincodec.h) — 본그림에 딸린 그림을 꺼내는 길. windows 0.62 바인딩에는 아직 없다.
#[repr(C)]
struct ChainReaderVtbl {
    base: IUnknown_Vtbl,
    get_chained_frame_count: unsafe extern "system" fn(this: *mut c_void, chain: i32, count: *mut u32) -> HRESULT,
    get_chained_frame: unsafe extern "system" fn(this: *mut c_void, chain: i32, index: u32, frame: *mut *mut c_void) -> HRESULT,
}
const CHAIN_READER: GUID = GUID::from_u128(0x0c599495_a120_4222_9130_a8c29410bd0b);
/// `WICBitmapChainType_AlphaMap`
const ALPHA_MAP: i32 = 5;

/// 투명 보조 그림의 값. HEIF 디코더는 본그림을 늘 불투명하게 주고(실측) 투명은 이렇게 따로 달라고 해야 준다.
/// 파일에 없거나 이 Windows 의 디코더가 이 길을 모르면 없다.
fn alpha_map(frame: &IWICBitmapFrameDecode, width: u32, height: u32) -> Option<Vec<u8>> {
    let mut found = std::ptr::null_mut();
    // SAFETY: 받은 포인터는 곧바로 소유하는 값으로 감싸 한 번만 놓는다. 함수표의 모양과 순서는 머리 파일 그대로다.
    unsafe {
        frame.query(&CHAIN_READER, &mut found).ok().ok()?;
        let reader = IUnknown::from_raw(found);
        let call = &**reader.as_raw().cast::<*const ChainReaderVtbl>();
        let mut found = std::ptr::null_mut();
        (call.get_chained_frame)(reader.as_raw(), ALPHA_MAP, 0, &mut found).ok().ok()?;
        let alpha = (!found.is_null()).then(|| IWICBitmapFrameDecode::from_raw(found))?;
        let (mut alpha_width, mut alpha_height) = (0, 0);
        alpha.GetSize(&mut alpha_width, &mut alpha_height).ok()?;
        if (alpha_width, alpha_height) != (width, height) {
            return None;
        }
        let mut values = vec![0; width as usize * height as usize];
        WICConvertBitmapSource(&GUID_WICPixelFormat8bppGray, &alpha).ok()?.CopyPixels(std::ptr::null(), width, &mut values).ok()?;
        Some(values)
    }
}

/// 회전값 칸이 없는 파일이 많다 — 없으면 저장된 방향이 곧 바른 방향이다.
fn orientation(frame: &IWICBitmapFrameDecode) -> Option<Orientation> {
    let mut value = PROPVARIANT::default();
    // SAFETY: 살아 있는 프레임에서 값 하나를 읽는다.
    unsafe { frame.GetMetadataQueryReader().ok()?.GetMetadataByName(w!("System.Photo.Orientation"), &mut value).ok()? };
    Orientation::from_exif(u16::try_from(&value).ok()?.try_into().ok()?)
}

fn icc_profile(wic: &IWICImagingFactory, frame: &IWICBitmapFrameDecode) -> ComResult<Option<Vec<u8>>> {
    // 개수를 먼저 묻지 않는다 — 바인딩에 빈 조각을 넘기면 널이 아니라서 성공이라며 0 을 준다(실측). 실제 파일은 한둘이다.
    // SAFETY: 받을 칸은 모두 우리가 잡았고 길이를 함께 넘긴다.
    unsafe {
        let mut contexts = (0..4).map(|_| wic.CreateColorContext().map(Some)).collect::<ComResult<Vec<_>>>()?;
        let mut count = 0;
        frame.GetColorContexts(&mut contexts, &mut count)?;
        for context in contexts.iter().flatten().take(count as usize) {
            if context.GetType()? == WICColorContextProfile {
                // 길이만 묻는 호출이다. 빈 조각이라 "버퍼가 작다"는 오류와 함께 길이가 온다.
                let mut length = 0;
                let _ = context.GetProfileBytes(&mut [], &mut length);
                let mut profile = vec![0; length as usize];
                context.GetProfileBytes(&mut profile, &mut length)?;
                return Ok(Some(profile));
            }
        }
        Ok(None)
    }
}

/// 이 스레드의 COM 초기화 짝.
struct ComGuard(bool);

impl ComGuard {
    fn init() -> ComResult<Self> {
        // SAFETY: 같은 스레드에서 Drop 이 짝을 맞춘다.
        let result = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if result == RPC_E_CHANGED_MODE {
            // 편집기가 이미 STA 로 초기화한 스레드 — 그대로 쓸 수 있고, 남의 초기화라 풀지 않는다.
            return Ok(Self(false));
        }
        result.ok()?;
        Ok(Self(true))
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: init 이 성공한 같은 스레드.
            unsafe { CoUninitialize() };
        }
    }
}
