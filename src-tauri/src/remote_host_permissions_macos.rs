//! macOS: 원격 받기가 켜질 때 앱 본체가 화면 기록 · 손쉬운 사용 허용 창을 띄운다(DOCS/remote-desktop-design.md §5.6 · M1c).
//!
//! 도우미(창 없는 자식 프로세스)가 같은 요청을 하면 macOS 가 허용 창을 띄우지 않았고 시스템 설정 목록에도 항목이 생기지 않았다
//! (2026-12-02 실기 — 뷰어에 회색 화면만). 권한은 어차피 이 앱에 붙으므로(자식은 앱의 권한으로 묻는다) 앱이 직접 청한다.
//! 이미 허용됐으면 아무것도 띄우지 않는다. 한 번 거절한 권한은 OS 가 다시 묻지 않는다 — 시스템 설정에서 켠다.

use std::ffi::c_void;

type CFTypeRef = *const c_void;

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGPreflightScreenCaptureAccess() -> bool;
    fn CGRequestScreenCaptureAccess() -> bool;
}

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn AXIsProcessTrusted() -> bool;
    fn AXIsProcessTrustedWithOptions(options: CFTypeRef) -> bool;
    static kAXTrustedCheckOptionPrompt: CFTypeRef;
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    static kCFBooleanTrue: CFTypeRef;
    static kCFTypeDictionaryKeyCallBacks: c_void;
    static kCFTypeDictionaryValueCallBacks: c_void;
    fn CFDictionaryCreate(alloc: *const c_void, keys: *const CFTypeRef, values: *const CFTypeRef, count: isize, key_callbacks: *const c_void, value_callbacks: *const c_void) -> CFTypeRef;
    fn CFRelease(cf: CFTypeRef);
}

/// 빠진 권한의 허용 창을 띄운다. 허용 창은 OS 가 띄우므로 어느 스레드에서 불러도 된다.
pub(crate) fn ask_for_missing_remote_host_permissions() {
    // SAFETY: 인자 없는 질의 · 요청이다.
    let screen = unsafe { CGPreflightScreenCaptureAccess() };
    if !screen {
        // SAFETY: 위와 같다.
        unsafe { CGRequestScreenCaptureAccess() };
    }
    // SAFETY: 위와 같다.
    let input = unsafe { AXIsProcessTrusted() };
    if !input {
        // SAFETY: 키 · 값 하나짜리 사전을 만들어 넘기고 놓는다. 두 상수는 프레임워크가 가진 전역이다.
        unsafe {
            let keys = [kAXTrustedCheckOptionPrompt];
            let values = [kCFBooleanTrue];
            let options = CFDictionaryCreate(std::ptr::null(), keys.as_ptr(), values.as_ptr(), 1, &kCFTypeDictionaryKeyCallBacks, &kCFTypeDictionaryValueCallBacks);
            if !options.is_null() {
                AXIsProcessTrustedWithOptions(options);
                CFRelease(options);
            }
        }
    }
    log::info!("[remote] macOS permissions for receiving: screen recording {}, accessibility {}", if screen { "granted" } else { "asked" }, if input { "granted" } else { "asked" });
}
