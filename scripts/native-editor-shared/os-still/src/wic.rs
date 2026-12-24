//! Windows — WIC. HEIF · AV1 · RAW 디코더는 Windows 의 이미지 확장이 준다(Windows 11 24H2 부터 기본, 그 전 판 · Server 는 없을 수 있다).

use image::metadata::Orientation;
use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_ContainerFormatRaw, GUID_WICPixelFormat32bppRGBA, IWICBitmapDecoder, IWICBitmapFrameDecode, IWICImagingFactory, IWICStream,
    WICColorContextProfile, WICConvertBitmapSource, WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize};
use windows::core::{Result as ComResult, w};

use crate::{Error, Picture, check_size};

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
        return read_picture(&wic, open_any(&wic, bytes)?, false);
    }
    // RAW 는 디코더를 콕 집어 부른다. 고르기를 WIC 에 맡기면 DNG 는 320×240 같은 미리보기가 본그림인 것처럼 나오고(실측), 다른 RAW 도 겉이
    // TIFF 라 TIFF 디코더가 첫 칸의 작은 그림을 낼 수 있다.
    match open_raw(&wic, bytes).map_err(Error::from).and_then(|d| read_picture(&wic, d, true)) {
        // 센서 데이터가 손실 압축인 DNG 등 — 기본 DNG 디코더가 미리보기라도 크게 준다.
        Err(Error::CannotOpen(_)) if extension == "dng" => Ok(Picture { camera_preview: true, ..read_picture(&wic, open_any(&wic, bytes)?, true)? }),
        opened => opened,
    }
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

fn open_raw(wic: &IWICImagingFactory, bytes: &[u8]) -> ComResult<IWICBitmapDecoder> {
    // SAFETY: 살아 있는 스트림을 넘긴다.
    unsafe {
        let decoder = wic.CreateDecoder(&GUID_ContainerFormatRaw, std::ptr::null())?;
        decoder.Initialize(&stream(wic, bytes)?, WICDecodeMetadataCacheOnDemand)?;
        Ok(decoder)
    }
}

/// 첫 장을 읽는다. HEIF 는 디코더가 회전까지 해서 주고, RAW 는 센서 방향 그대로 주며 회전값만 따로 알린다(실측) — `turn` 은 RAW 에만 켠다.
fn read_picture(wic: &IWICImagingFactory, decoder: IWICBitmapDecoder, turn: bool) -> Result<Picture, Error> {
    // SAFETY: 살아 있는 객체만 쓰고, 버퍼는 줄 길이 × 줄 수만큼 잡는다. 크기 상한 덕에 u32 를 넘지 않는다.
    unsafe {
        let frame = decoder.GetFrame(0)?;
        let (mut width, mut height) = (0, 0);
        frame.GetSize(&mut width, &mut height)?;
        check_size(width, height)?;
        let pixels = WICConvertBitmapSource(&GUID_WICPixelFormat32bppRGBA, &frame)?;
        let mut rgba = vec![0; width as usize * height as usize * 4];
        pixels.CopyPixels(std::ptr::null(), width * 4, &mut rgba)?;
        // 색 정보를 못 읽는다고 그림까지 버리지는 않는다 — sRGB 로 본다.
        let icc = icc_profile(wic, &frame).unwrap_or(None);
        let orientation = if turn { orientation(&frame) } else { None };
        Ok(Picture { width, height, rgba, icc, camera_preview: false }.upright(orientation.unwrap_or(Orientation::NoTransforms)))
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
