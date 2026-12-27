//! macOS — ImageIO. HEIC · AVIF · RAW 를 시스템이 푼다. RAW 는 macOS 판마다 여는 기종이 다르다.
//!
//! 회전 · 색 · 투명 · DNG 크기는 CI 의 macOS 실행기에서 시험이 본다. 실물 카메라 RAW 는 Mac 에서 열어 보지 못했다.

use std::ptr::NonNull;

use image::metadata::Orientation;
use objc2_core_foundation::{CFData, CFDictionary, CFNumber, CFRetained, CFString, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{CGBitmapContextCreate, CGColorSpace, CGContext, CGImage, CGImageAlphaInfo, kCGColorSpaceSRGB};
use objc2_image_io::{CGImageSource, kCGImagePropertyOrientation, kCGImageSourceTypeIdentifierHint};

use crate::{Error, Picture, check_size, names_alpha};

#[link(name = "CoreServices", kind = "framework")]
unsafe extern "C" {
    // 이 함수 하나 때문에 바인딩 꾸러미(UniformTypeIdentifiers)를 새로 들이지 않는다.
    fn UTTypeCreatePreferredIdentifierForTag(tag_class: &CFString, tag: &CFString, conforming_to: Option<&CFString>) -> Option<NonNull<CFString>>;
}

pub(crate) fn decode(bytes: &[u8], extension: &str, raw: bool) -> Result<Picture, Error> {
    let cannot = |why: &str| Error::CannotOpen(why.into());
    let data = CFData::from_bytes(bytes);
    // 확장자로 형식을 귀띔한다 — RAW 는 겉이 TIFF 라 내용만 주면 못 알아보는 것이 있다. 이름이 `.tif` 인 RAW 는 그 귀띔 때문에 보통 TIFF 로 열린다.
    let extension = if raw && matches!(extension, "tif" | "tiff") { "dng" } else { extension };
    // SAFETY: 돌려받은 문자열은 우리 몫이다("Create" 규칙). 옵션 사전은 CFString → CFString 이다.
    let source = unsafe {
        let tag_class = CFString::from_static_str("public.filename-extension");
        let kind = UTTypeCreatePreferredIdentifierForTag(&tag_class, &CFString::from_str(extension), None).map(|k| CFRetained::from_raw(k));
        let options = kind.map(|k| CFDictionary::from_slices(&[kCGImageSourceTypeIdentifierHint], &[&*k]));
        CGImageSource::with_data(&data, options.as_ref().map(|o| o.as_opaque()))
    }
    .ok_or_else(|| cannot("ImageIO doesn't know the format"))?;
    // SAFETY: 살아 있는 source 를 읽기만 한다. 속성 사전의 회전값은 CFNumber 다(문서).
    let (image, orientation) = unsafe {
        // 모르는 기종의 RAW 는 겉모습대로 TIFF 로 열려 첫 칸의 작은 그림이 본그림처럼 나온다.
        if raw && source.r#type().is_some_and(|t| t.to_string() == "public.tiff") {
            return Err(cannot("ImageIO only sees the TIFF container of this raw file"));
        }
        let first = source.primary_image_index();
        let orientation = source.properties_at_index(first, None).and_then(|p| {
            let value = p.value((kCGImagePropertyOrientation as *const CFString).cast());
            value.cast::<CFNumber>().as_ref().and_then(CFNumber::as_i32)
        });
        (source.image_at_index(first, None).ok_or_else(|| cannot("ImageIO can't decode the picture"))?, orientation)
    };
    let (width, height) = (CGImage::width(Some(&image)), CGImage::height(Some(&image)));
    let (stored_width, stored_height) = (width.try_into().unwrap_or(u32::MAX), height.try_into().unwrap_or(u32::MAX));
    check_size(stored_width, stored_height)?;

    // 픽셀은 파일의 색 공간 그대로 받고 ICC 를 함께 준다. 그 공간에 8비트 RGBA 로 그릴 수 없으면(회색조 · CMYK · 확장 범위) sRGB 로 바꿔 받는다.
    // SAFETY: 프레임워크가 주는 상수다.
    let srgb = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }));
    let (rgba, space) = [CGImage::color_space(Some(&image)), srgb]
        .into_iter()
        .flatten()
        .find_map(|space| Some((draw(&image, width, height, &space)?, space)))
        .ok_or_else(|| cannot("CoreGraphics can't draw the picture"))?;
    let icc = CGColorSpace::icc_data(Some(&space)).map(|d| d.to_vec());

    // ImageIO 는 저장된 방향 그대로 주고 회전값을 따로 알려 준다.
    let orientation = orientation.and_then(|o| Orientation::from_exif(o.try_into().ok()?)).unwrap_or(Orientation::NoTransforms);
    // ImageIO 는 AVIF 의 투명 보조 그림을 합쳐 준다(macOS 26 에서 시험이 본다). 합치지 않은 그림이 왔을 때만 알린다.
    let opaque = matches!(CGImage::alpha_info(Some(&image)), CGImageAlphaInfo::None | CGImageAlphaInfo::NoneSkipFirst | CGImageAlphaInfo::NoneSkipLast);
    let alpha_lost = !raw && opaque && names_alpha(bytes);
    Ok(Picture { width: stored_width, height: stored_height, rgba, icc, camera_preview: false, alpha_lost, cut_short: false }.upright(orientation))
}

/// `image` 를 `space` 의 RGBA 8비트로 그린다. CoreGraphics 는 알파를 곱한 형식으로만 그려 주므로 뒤에 되돌린다.
fn draw(image: &CGImage, width: usize, height: usize, space: &CGColorSpace) -> Option<Vec<u8>> {
    let mut rgba = vec![0u8; width * height * 4];
    // SAFETY: 버퍼는 줄 길이 × 줄 수만큼이고, 그림판은 이 블록에서 끝난다.
    unsafe {
        let canvas = CGBitmapContextCreate(rgba.as_mut_ptr().cast(), width, height, 8, width * 4, Some(space), CGImageAlphaInfo::PremultipliedLast.0)?;
        let whole = CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(width as f64, height as f64));
        CGContext::draw_image(Some(&canvas), whole, Some(image));
    }
    for pixel in rgba.chunks_exact_mut(4) {
        let alpha = u32::from(pixel[3]);
        if alpha != 0 && alpha != 255 {
            for c in &mut pixel[..3] {
                *c = ((u32::from(*c) * 255 + alpha / 2) / alpha).min(255) as u8;
            }
        }
    }
    Some(rgba)
}
