//! X11 화면의 캡쳐 원본(DOCS/remote-native-capture-design.md §3.2) — `--capture --source x11:<x>,<y>,<w>x<h>` 가 쓴다.
//! 루트 창의 모니터 사각형을 MIT-SHM 으로 공유 메모리에 긁고(ffmpeg x11grab 이 하던 일), XFixes 의 커서 그림을 CPU 로 섞는다.
//!
//! 1/fps 마다 긁되 그림(커서 섞기 전)과 커서 자리 · 모양이 지난번과 같으면 내지 않는다 — 안 바뀐 화면도 소프트웨어 인코더에 넣으면
//! 1080p 한 장에 13ms 가 들었다(§8). 긁은 그림은 공유 메모리의 두 칸에 번갈아 받고 비교는 memcmp 한 번이다(복사가 없다).

use std::time::{Duration, Instant};

use x11rb::connection::{Connection, RequestConnection};
use x11rb::errors::ReplyError;
use x11rb::protocol::shm::{self, ConnectionExt as _};
use x11rb::protocol::xfixes::{self, ConnectionExt as _};
use x11rb::protocol::xproto::{ImageFormat, ImageOrder, VisualClass};
use x11rb::rust_connection::RustConnection;

use crate::capture_frame_scale::BgraBoxScaler;
use crate::native_capture::{CaptureBgraSource, NativeCaptureArgs, CAPTURE_EXIT_SOURCE_CHANGED, CAPTURE_EXIT_SOURCE_OPEN_FAILED};

/// 루트 창 좌표의 모니터 사각형(X 프로토콜의 폭 그대로).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct X11CaptureRect {
    pub(crate) left: i16,
    pub(crate) top: i16,
    pub(crate) width: u16,
    pub(crate) height: u16,
}

impl X11CaptureRect {
    /// `--source x11:` 의 값. X 좌표 · 크기는 16비트다 — 넘는 값은 이 X 서버의 모니터가 아니다.
    pub(crate) fn from_source(left: u32, top: u32, width: u32, height: u32) -> Option<Self> {
        Some(Self { left: i16::try_from(left).ok()?, top: i16::try_from(top).ok()?, width: u16::try_from(width).ok()?, height: u16::try_from(height).ok()? })
    }
}

/// 32비트 ZPixmap 이 리틀 엔디언 BGRX 인가. None = 받는다, Some = 받지 않는 이유. 깊이 30(채널 10비트) · 16비트 색 · 빅 엔디언
/// 서버는 바이트 배치가 달라 BGRA 로 읽으면 색이 틀린다 — 변환을 만들지 않고 그 사유로 끝낸다.
fn x11_bgrx_format_problem(lsb_first: bool, depth: u8, bits_per_pixel: Option<u8>, true_color: bool, masks: (u32, u32, u32)) -> Option<String> {
    if !lsb_first {
        return Some("the X server sends images most significant byte first".to_string());
    }
    if !matches!(depth, 24 | 32) || bits_per_pixel != Some(32) {
        return Some(format!("the root window is {depth} bits deep with {bits_per_pixel:?} bits per pixel, not 24 or 32 bits in 32"));
    }
    if !true_color || masks != (0x00ff_0000, 0x0000_ff00, 0x0000_00ff) {
        return Some(format!("the root visual is not 8-bit TrueColor BGRX (red/green/blue masks {:#x}/{:#x}/{:#x})", masks.0, masks.1, masks.2));
    }
    None
}

/// 커서 그림의 사각형(프레임 좌표, 왼쪽 위 `left` · `top` — 음수면 왼쪽 · 위로 삐져나갔다)을 프레임 안으로 자른 것:
/// (x0, y0, x1, y1), 반열림. None = 프레임에 걸치지 않는다.
fn cursor_rect_on_frame(frame_width: usize, frame_height: usize, cursor_width: usize, cursor_height: usize, left: i32, top: i32) -> Option<(usize, usize, usize, usize)> {
    let clip = |start: i32, length: usize, limit: usize| {
        let end = i64::from(start) + length as i64;
        let (from, to) = (i64::from(start).clamp(0, limit as i64), end.clamp(0, limit as i64));
        (from < to).then_some((from as usize, to as usize))
    };
    let (x0, x1) = clip(left, cursor_width, frame_width)?;
    let (y0, y1) = clip(top, cursor_height, frame_height)?;
    Some((x0, y0, x1, y1))
}

/// XFixes 커서 그림(ARGB32 · 미리 곱한 알파 — 화소마다 0xAARRGGBB)을 BGRA 프레임의 (`left`, `top`)에 얹는다. 프레임 밖은 잘린다.
/// 미리 곱한 알파의 덮기: 결과 = 커서 + 바탕 × (255 − 알파) / 255.
fn blend_premultiplied_cursor_onto_bgra(frame: &mut [u8], frame_width: usize, frame_height: usize, cursor: &[u32], cursor_width: usize, cursor_height: usize, left: i32, top: i32) {
    let Some((x0, y0, x1, y1)) = cursor_rect_on_frame(frame_width, frame_height, cursor_width, cursor_height, left, top) else { return };
    for y in y0..y1 {
        let cursor_row = (y as i64 - i64::from(top)) as usize * cursor_width;
        for x in x0..x1 {
            let argb = cursor[cursor_row + (x as i64 - i64::from(left)) as usize];
            let alpha = argb >> 24;
            if alpha == 0 && argb & 0x00ff_ffff == 0 {
                continue;
            }
            let pixel = &mut frame[(y * frame_width + x) * 4..][..4];
            for (channel, shift) in [(0, 0), (1, 8), (2, 16)] {
                let over = (argb >> shift) & 0xff;
                let under = u32::from(pixel[channel]) * (255 - alpha);
                pixel[channel] = (over + (under + 127) / 255).min(255) as u8;
            }
        }
    }
}

/// 지난번 그린 커서 — 그림 · 자리가 바뀌었는지 가르는 열쇠이자 섞을 그림. 모니터에 걸치지 않으면 None 으로 둔다(옆 모니터에서
/// 움직이는 커서로 이 모니터의 프레임을 내지 않는다).
#[derive(Debug, PartialEq, Eq)]
struct X11VisibleCursor {
    /// 모니터 좌표의 그림 왼쪽 위(핫스폿을 뺀 자리).
    left: i32,
    top: i32,
    width: usize,
    height: usize,
    /// 모양이 바뀔 때마다 서버가 올린다.
    serial: u32,
    argb: Vec<u32>,
    /// 그림 왼쪽 위에서 핫스폿까지 — 모양 전송(`take_cursor_shape`)만 쓴다.
    hot: (u16, u16),
}

/// XFixes 커서 그림(미리 곱한 ARGB) → 뷰어 포인터가 쓸 RGBA(곱하지 않은 알파). 128×128 을 넘으면 None — 브라우저가 무시한다.
fn x11_cursor_shape(argb: &[u32], width: usize, height: usize, hot: (u16, u16)) -> Option<gpv_remote_core::flv::FlvCursorShape> {
    let side_max = gpv_remote_core::wire::CURSOR_SHAPE_SIDE_MAX as usize;
    if width == 0 || height == 0 || width > side_max || height > side_max || argb.len() != width * height {
        return None;
    }
    let rgba = argb
        .iter()
        .flat_map(|&pixel| {
            let alpha = pixel >> 24;
            let straight = |shift: u32| -> u8 {
                if alpha == 0 {
                    return 0;
                }
                ((((pixel >> shift) & 0xff) * 255 + alpha / 2) / alpha).min(255) as u8
            };
            [straight(16), straight(8), straight(0), alpha as u8]
        })
        .collect();
    let shape = gpv_remote_core::flv::FlvCursorShape {
        width: width as u16,
        height: height as u16,
        hot_x: hot.0.min(width as u16 - 1),
        hot_y: hot.1.min(height as u16 - 1),
        rgba,
    };
    // 앱이 커서를 숨기면 X 는 전부 투명한 그림을 준다 — 숨음 표지로 바꾼다(§10-P, 뷰어가 포인터를 작은 점으로 바꾼다)
    if shape.is_invisible() {
        return Some(gpv_remote_core::flv::FlvCursorShape::hidden());
    }
    Some(shape)
}

impl X11VisibleCursor {
    fn same_look_and_place(&self, other: &Self) -> bool {
        (self.left, self.top, self.width, self.height, self.serial) == (other.left, other.top, other.width, other.height, other.serial)
    }
}

/// 공유 메모리에 섞은 커서 밑의 원래 화소 — 다음 긁기와 비교하기 전에 되돌린다(비교는 커서 없는 그림끼리 해야 한다).
struct CursorUnderlay {
    half: usize,
    rect: (usize, usize, usize, usize),
    pixels: Vec<u8>,
}

pub(crate) struct X11CaptureSource {
    conn: RustConnection,
    root: u32,
    display_name: String,
    rect: X11CaptureRect,
    frame_width: usize,
    frame_height: usize,
    frame_bytes: usize,
    poll_interval: Duration,
    /// 서버 쪽 이름(Seg)과 이 프로세스의 매핑. 두 칸(`frame_bytes` 씩)이 이어져 있다.
    shm_seg: shm::Seg,
    shm_addr: *mut u8,
    /// 다음 긁기가 들어갈 칸. 그 반대편이 지난번에 낸 그림이다.
    grab_half: usize,
    /// 지난번에 낸 그림이 있는가 — 첫 장은 비교 없이 낸다.
    shown_once: bool,
    /// XFixes 로 커서를 읽는다 — 없으면 커서를 그리지도 모양을 보내지도 않는다.
    reads_cursor: bool,
    /// 읽은 커서를 프레임에 섞는다 — false = `--no-cursor`(§10-P): 모양은 계속 읽어 보내되 섞지 않고 밑그림도 아껴 두지 않으며, 커서
    /// 이동은 프레임 변화로 치지 않는다.
    blends_cursor: bool,
    cursor: Option<X11VisibleCursor>,
    /// 마지막으로 모양을 내보낸 커서의 serial — 실행(이 프로세스)마다 처음 보이는 모양을 한 번 낸다.
    sent_cursor_serial: Option<u32>,
    underlay: Option<CursorUnderlay>,
    /// `--size` 가 모니터 크기와 다를 때만.
    scaler: Option<(BgraBoxScaler, Vec<u32>)>,
}

impl X11CaptureSource {
    /// Err = 종료 코드(사유는 로그에 남겼다).
    pub(crate) fn open(display_name: &str, rect: X11CaptureRect, request: &NativeCaptureArgs) -> Result<Self, i32> {
        Self::open_or_reason(display_name, rect, request).map_err(|problem| {
            agent_log!("capture: the X display {display_name} cannot be captured: {problem}");
            CAPTURE_EXIT_SOURCE_OPEN_FAILED
        })
    }

    fn open_or_reason(display_name: &str, rect: X11CaptureRect, request: &NativeCaptureArgs) -> Result<Self, String> {
        let (conn, screen_num) = RustConnection::connect(Some(display_name)).map_err(|error| format!("the display could not be reached: {error}"))?;
        let setup = conn.setup();
        let screen = setup.roots.get(screen_num).ok_or_else(|| format!("there is no screen {screen_num}"))?;
        let bits_per_pixel = setup.pixmap_formats.iter().find(|format| format.depth == screen.root_depth).map(|format| format.bits_per_pixel);
        let root_visual = screen.allowed_depths.iter().flat_map(|depth| &depth.visuals).find(|visual| visual.visual_id == screen.root_visual);
        let true_color = root_visual.is_some_and(|visual| matches!(visual.class, VisualClass::TRUE_COLOR | VisualClass::DIRECT_COLOR));
        let masks = root_visual.map_or((0, 0, 0), |visual| (visual.red_mask, visual.green_mask, visual.blue_mask));
        if let Some(problem) = x11_bgrx_format_problem(setup.image_byte_order == ImageOrder::LSB_FIRST, screen.root_depth, bits_per_pixel, true_color, masks) {
            return Err(problem);
        }
        let root = screen.root;

        match conn.extension_information(shm::X11_EXTENSION_NAME) {
            Ok(Some(_)) => {}
            Ok(None) => return Err("the X server has no MIT-SHM extension".to_string()),
            Err(error) => return Err(format!("the MIT-SHM extension could not be queried: {error}")),
        }
        conn.shm_query_version().map_err(ReplyError::from).and_then(|cookie| cookie.reply()).map_err(|error| format!("the MIT-SHM version could not be read: {error}"))?;
        // XFixes 는 버전을 먼저 말해야 다른 요청에 답한다.
        let reads_cursor = match conn.extension_information(xfixes::X11_EXTENSION_NAME) {
            Ok(Some(_)) => match conn.xfixes_query_version(5, 0).map_err(ReplyError::from).and_then(|cookie| cookie.reply()) {
                Ok(_) => true,
                Err(error) => {
                    agent_log!("capture: the XFixes version of {display_name} could not be read, so the cursor is not drawn: {error}");
                    false
                }
            },
            Ok(None) => {
                agent_log!("capture: the X display {display_name} has no XFixes extension, so the cursor is not drawn");
                false
            }
            Err(error) => {
                agent_log!("capture: the XFixes extension of {display_name} could not be queried, so the cursor is not drawn: {error}");
                false
            }
        };

        let (frame_width, frame_height) = (usize::from(rect.width), usize::from(rect.height));
        let frame_bytes = frame_width * frame_height * 4;
        let (shm_seg, shm_addr) = attach_shared_image_memory(&conn, frame_bytes * 2)?;
        let scaler = ((request.width, request.height) != (u32::from(rect.width), u32::from(rect.height))).then(|| {
            (BgraBoxScaler::new(u32::from(rect.width), u32::from(rect.height), request.width, request.height), vec![0; request.width as usize * request.height as usize])
        });
        agent_log!(
            "capture: X11 {display_name} {}x{}+{}+{} via MIT-SHM, sent as {}x{}, cursor {}",
            rect.width,
            rect.height,
            rect.left,
            rect.top,
            request.width,
            request.height,
            match (reads_cursor, request.no_cursor) {
                (false, _) => "not drawn",
                (true, false) => "drawn",
                (true, true) => "sent as shapes only (--no-cursor)",
            }
        );
        Ok(Self {
            conn,
            root,
            display_name: display_name.to_string(),
            rect,
            frame_width,
            frame_height,
            frame_bytes,
            poll_interval: Duration::from_secs(1) / request.fps,
            shm_seg,
            shm_addr,
            grab_half: 0,
            shown_once: false,
            reads_cursor,
            blends_cursor: !request.no_cursor,
            cursor: None,
            sent_cursor_serial: None,
            underlay: None,
            scaler,
        })
    }

    fn shared_pixels(&mut self) -> &mut [u8] {
        // SAFETY: `attach_shared_image_memory` 가 매핑한 `frame_bytes * 2` 바이트이고 `Drop` 까지 떼지 않는다. 서버는 우리가 답을
        // 기다리는 GetImage 동안에만 이곳에 쓴다 — 이 슬라이스를 쥔 동안에는 요청이 없다. IPC_PRIVATE 이고 지울 표시가 돼 있어 다른
        // 프로세스는 새로 붙지 못한다.
        unsafe { std::slice::from_raw_parts_mut(self.shm_addr, self.frame_bytes * 2) }
    }

    /// `grab_half` 칸에 한 장 긁고 커서를 읽는다. Ok(true) = 지난번에 낸 것과 그림이나 커서가 다르다.
    fn grab(&mut self) -> Result<bool, i32> {
        let offset = (self.grab_half * self.frame_bytes) as u32;
        let rect = self.rect;
        let image = self.conn.shm_get_image(self.root, rect.left, rect.top, rect.width, rect.height, !0, ImageFormat::Z_PIXMAP.into(), self.shm_seg, offset);
        let cursor = self.reads_cursor.then(|| self.conn.xfixes_get_cursor_image());
        let image = image.map_err(ReplyError::from).and_then(|cookie| cookie.reply()).map_err(|error| self.grab_failed(error))?;
        if image.size as usize != self.frame_bytes {
            agent_log!("capture: the X server copied {} bytes for a {}x{} rectangle, not {}", image.size, rect.width, rect.height, self.frame_bytes);
            return Err(CAPTURE_EXIT_SOURCE_CHANGED);
        }
        let cursor = match cursor.map(|cookie| cookie.map_err(ReplyError::from).and_then(|cookie| cookie.reply())) {
            None => None,
            Some(Ok(reply)) => {
                let (left, top) = (i32::from(reply.x) - i32::from(reply.xhot) - i32::from(rect.left), i32::from(reply.y) - i32::from(reply.yhot) - i32::from(rect.top));
                let (width, height) = (usize::from(reply.width), usize::from(reply.height));
                let visible = reply.cursor_image.len() == width * height && cursor_rect_on_frame(self.frame_width, self.frame_height, width, height, left, top).is_some();
                visible.then_some(X11VisibleCursor { left, top, width, height, serial: reply.cursor_serial, argb: reply.cursor_image, hot: (reply.xhot, reply.yhot) })
            }
            Some(Err(ReplyError::X11Error(error))) => {
                agent_log!("capture: the X server refused the cursor image ({:?}), so the cursor is no longer drawn", error.error_kind);
                self.reads_cursor = false;
                None
            }
            Some(Err(error)) => return Err(self.grab_failed(error)),
        };
        let image_changed = {
            let frame_bytes = self.frame_bytes;
            let pixels = self.shared_pixels();
            let (first, second) = pixels.split_at(frame_bytes);
            first != second
        };
        let cursor_changed = if self.blends_cursor {
            match (&self.cursor, &cursor) {
                (Some(before), Some(now)) => !before.same_look_and_place(now),
                (None, None) => false,
                _ => true,
            }
        } else {
            // 섞지 않으면 그림에는 변화가 없다 — 아직 보내지 않은 모양을 실을 장만 낸다(태그는 프레임 앞에만 실린다)
            cursor.as_ref().is_some_and(|now| self.sent_cursor_serial != Some(now.serial))
        };
        if self.shown_once && !image_changed && !cursor_changed {
            return Ok(false);
        }
        self.cursor = cursor;
        self.shown_once = true;
        self.grab_half = 1 - self.grab_half;
        Ok(true)
    }

    fn grab_failed(&self, error: ReplyError) -> i32 {
        let rect = self.rect;
        match error {
            // BadMatch = 사각형이 루트 창 밖이다 — 모니터 구성이 바뀌었다. 다시 띄우면 새 구성을 잡는다.
            ReplyError::X11Error(error) => {
                agent_log!("capture: the X server refused to copy {}x{}+{}+{} ({:?}) — the monitor layout changed", rect.width, rect.height, rect.left, rect.top, error.error_kind);
                CAPTURE_EXIT_SOURCE_CHANGED
            }
            ReplyError::ConnectionError(error) => {
                agent_log!("capture: the connection to the X display {} broke: {error}", self.display_name);
                CAPTURE_EXIT_SOURCE_OPEN_FAILED
            }
        }
    }

    /// 지난번에 섞은 커서 밑을 되돌린다.
    fn restore_cursor_underlay(&mut self) {
        let Some(underlay) = self.underlay.take() else { return };
        let (frame_width, frame_bytes) = (self.frame_width, self.frame_bytes);
        let pixels = self.shared_pixels();
        let (x0, y0, x1, y1) = underlay.rect;
        let row_bytes = (x1 - x0) * 4;
        for (row, y) in (y0..y1).enumerate() {
            let at = underlay.half * frame_bytes + (y * frame_width + x0) * 4;
            pixels[at..at + row_bytes].copy_from_slice(&underlay.pixels[row * row_bytes..][..row_bytes]);
        }
    }

    /// 방금 낸 칸에 커서를 섞고(밑은 아껴 둔다) 내보낼 크기로 줄인다.
    fn render(&mut self) -> &[u8] {
        let half = 1 - self.grab_half;
        let (frame_width, frame_height, frame_bytes) = (self.frame_width, self.frame_height, self.frame_bytes);
        // SAFETY: `shared_pixels` 와 같다 — `self` 의 다른 필드를 같이 빌리려고 직접 만든다.
        let pixels = unsafe { std::slice::from_raw_parts_mut(self.shm_addr, frame_bytes * 2) };
        let frame = &mut pixels[half * frame_bytes..][..frame_bytes];
        if let (true, Some(cursor)) = (self.blends_cursor, &self.cursor) {
            if let Some(rect) = cursor_rect_on_frame(frame_width, frame_height, cursor.width, cursor.height, cursor.left, cursor.top) {
                let (x0, y0, x1, y1) = rect;
                let mut saved = Vec::with_capacity((x1 - x0) * (y1 - y0) * 4);
                for y in y0..y1 {
                    saved.extend_from_slice(&frame[(y * frame_width + x0) * 4..(y * frame_width + x1) * 4]);
                }
                self.underlay = Some(CursorUnderlay { half, rect, pixels: saved });
                blend_premultiplied_cursor_onto_bgra(frame, frame_width, frame_height, &cursor.argb, cursor.width, cursor.height, cursor.left, cursor.top);
            }
        }
        match &mut self.scaler {
            Some((scaler, scaled)) => {
                // SAFETY: u32 은 어느 바이트 배치든 유효하다. 공유 메모리는 페이지 경계에서 시작하고 칸은 4의 배수 자리라 정렬돼 있다(아래 단언).
                let (unaligned_head, pixels, unaligned_tail) = unsafe { frame.align_to::<u32>() };
                assert!(unaligned_head.is_empty() && unaligned_tail.is_empty(), "the shared image memory is not 4-byte aligned");
                scaler.scale(pixels, scaled);
                // SAFETY: u32 화소를 바이트로 읽기만 한다 — 길이는 화소 수 × 4.
                unsafe { std::slice::from_raw_parts(scaled.as_ptr().cast::<u8>(), scaled.len() * 4) }
            }
            None => &frame[..],
        }
    }
}

impl CaptureBgraSource for X11CaptureSource {
    fn next_frame(&mut self, wait_until: Instant) -> Result<Option<&[u8]>, i32> {
        self.restore_cursor_underlay();
        // 고정 간격으로 긁는다(XDamage 는 재서 넣는다 — §3.2). 바뀐 것이 없으면 `wait_until` 까지 다시 본다.
        while !self.grab()? {
            if Instant::now() + self.poll_interval >= wait_until {
                return Ok(None);
            }
            std::thread::sleep(self.poll_interval);
        }
        Ok(Some(self.render()))
    }

    // 이 모니터에 걸친 커서만 본다 — 옆 모니터에 있는 동안 바뀐 모양은 돌아왔을 때 낸다.
    fn take_cursor_shape(&mut self) -> Option<gpv_remote_core::flv::FlvCursorShape> {
        let cursor = self.cursor.as_ref()?;
        if self.sent_cursor_serial == Some(cursor.serial) {
            return None;
        }
        self.sent_cursor_serial = Some(cursor.serial);
        x11_cursor_shape(&cursor.argb, cursor.width, cursor.height, cursor.hot)
    }
}

impl Drop for X11CaptureSource {
    fn drop(&mut self) {
        // 연결이 이미 끊겼으면 서버가 먼저 뗐다 — 실패는 알릴 곳도 고칠 것도 없다.
        let _ = self.conn.shm_detach(self.shm_seg).map(|_| ()).and_then(|()| self.conn.flush());
        // SAFETY: `attach_shared_image_memory` 의 shmat 주소이고 여기서 한 번만 뗀다.
        if unsafe { libc::shmdt(self.shm_addr.cast()) } != 0 {
            agent_log!("capture: the shared image memory could not be unmapped: {}", std::io::Error::last_os_error());
        }
    }
}

/// `bytes` 바이트의 System V 공유 메모리를 만들어 이 프로세스와 X 서버에 붙인다. 서버가 붙은 직후 지울 표시(IPC_RMID)를 한다 —
/// 그러면 이 프로세스가 kill 로 죽어도 마지막으로 떼는 쪽(서버는 연결이 끊기면 뗀다)과 함께 사라진다. 표시를 서버가 붙기 전에 하지
/// 않는 것은, 표시된 세그먼트에 새로 붙는 것을 막는 시스템이 있어서다(리눅스는 받지만 기대지 않는다).
fn attach_shared_image_memory(conn: &RustConnection, bytes: usize) -> Result<(shm::Seg, *mut u8), String> {
    let remove = |shmid: libc::c_int| {
        // SAFETY: 이 함수가 만든 세그먼트 id 다.
        unsafe { libc::shmctl(shmid, libc::IPC_RMID, std::ptr::null_mut()) }
    };
    // SAFETY: 인자만 넘기는 시스템 호출이다.
    let shmid = unsafe { libc::shmget(libc::IPC_PRIVATE, bytes, libc::IPC_CREAT | 0o600) };
    if shmid < 0 {
        return Err(format!("a {bytes} byte shared memory segment could not be created: {}", std::io::Error::last_os_error()));
    }
    // SAFETY: 방금 만든 세그먼트를 커널이 고른 주소에 읽기 · 쓰기로 붙인다.
    let addr = unsafe { libc::shmat(shmid, std::ptr::null(), 0) };
    if addr as isize == -1 {
        let error = std::io::Error::last_os_error();
        remove(shmid);
        return Err(format!("the shared memory segment could not be mapped: {error}"));
    }
    let attached = conn
        .generate_id()
        .map_err(|error| error.to_string())
        .and_then(|seg| conn.shm_attach(seg, shmid as u32, false).map_err(ReplyError::from).and_then(|cookie| cookie.check()).map(|()| seg).map_err(|error| error.to_string()));
    let seg = match attached {
        Ok(seg) => seg,
        Err(error) => {
            // SAFETY: 위의 shmat 주소다.
            unsafe { libc::shmdt(addr) };
            remove(shmid);
            return Err(format!("the X server could not attach the shared memory segment: {error}"));
        }
    };
    if remove(shmid) != 0 {
        let error = std::io::Error::last_os_error();
        let _ = conn.shm_detach(seg).map(|_| ()).and_then(|()| conn.flush());
        // SAFETY: 위의 shmat 주소다.
        unsafe { libc::shmdt(addr) };
        return Err(format!("the shared memory segment could not be marked for removal, so it would outlive a killed capture: {error}"));
    }
    Ok((seg, addr.cast()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ARROW: u32 = 0xff00_0000; // 불투명 검정
    const HALF_WHITE: u32 = 0x8080_8080; // 미리 곱한 50% 흰색
    const CLEAR: u32 = 0;

    #[test]
    fn only_little_endian_bgrx_in_32_bits_is_accepted() {
        let bgrx = (0x00ff_0000, 0x0000_ff00, 0x0000_00ff);
        assert_eq!(x11_bgrx_format_problem(true, 24, Some(32), true, bgrx), None);
        assert_eq!(x11_bgrx_format_problem(true, 32, Some(32), true, bgrx), None);
        assert!(x11_bgrx_format_problem(false, 24, Some(32), true, bgrx).unwrap().contains("most significant byte first"));
        // 깊이 30(채널 10비트) · 16비트 색 · 24비트 화소
        assert!(x11_bgrx_format_problem(true, 30, Some(32), true, (0x3ff0_0000, 0x000f_fc00, 0x0000_03ff)).unwrap().contains("30 bits deep"));
        assert!(x11_bgrx_format_problem(true, 16, Some(16), true, (0xf800, 0x07e0, 0x001f)).is_some());
        assert!(x11_bgrx_format_problem(true, 24, Some(24), true, bgrx).is_some());
        assert!(x11_bgrx_format_problem(true, 24, None, true, bgrx).is_some());
        // RGBX 배치 · 색 팔레트
        assert!(x11_bgrx_format_problem(true, 24, Some(32), true, (0x0000_00ff, 0x0000_ff00, 0x00ff_0000)).unwrap().contains("masks"));
        assert!(x11_bgrx_format_problem(true, 24, Some(32), false, bgrx).is_some());
    }

    #[test]
    fn the_source_rectangle_must_fit_the_x_protocol() {
        assert_eq!(X11CaptureRect::from_source(1920, 0, 2560, 1440), Some(X11CaptureRect { left: 1920, top: 0, width: 2560, height: 1440 }));
        assert_eq!(X11CaptureRect::from_source(40_000, 0, 1920, 1080), None);
        assert_eq!(X11CaptureRect::from_source(0, 0, 70_000, 1080), None);
    }

    #[test]
    fn the_cursor_rectangle_is_clipped_to_the_frame() {
        assert_eq!(cursor_rect_on_frame(100, 50, 16, 16, 10, 20), Some((10, 20, 26, 36)));
        // 왼쪽 위 · 오른쪽 아래로 삐져나감
        assert_eq!(cursor_rect_on_frame(100, 50, 16, 16, -4, -10), Some((0, 0, 12, 6)));
        assert_eq!(cursor_rect_on_frame(100, 50, 16, 16, 90, 45), Some((90, 45, 100, 50)));
        // 완전히 밖(옆 모니터) · 딱 경계에 닿기만
        assert_eq!(cursor_rect_on_frame(100, 50, 16, 16, 100, 0), None);
        assert_eq!(cursor_rect_on_frame(100, 50, 16, 16, -16, 0), None);
        assert_eq!(cursor_rect_on_frame(100, 50, 16, 16, 0, -40), None);
        assert_eq!(cursor_rect_on_frame(100, 50, 0, 0, 10, 10), None);
    }

    /// 4×3 회색(100) 프레임.
    fn grey_frame() -> Vec<u8> {
        [100, 100, 100, 0].repeat(4 * 3)
    }

    fn pixel(frame: &[u8], x: usize, y: usize) -> [u8; 3] {
        let at = (y * 4 + x) * 4;
        [frame[at], frame[at + 1], frame[at + 2]]
    }

    #[test]
    fn a_premultiplied_cursor_is_blended_over_the_screen() {
        let mut frame = grey_frame();
        // 2×2 커서: 불투명 검정 · 50% 흰색 / 투명 · 불투명 파랑(0xff0000ff)
        let cursor = [ARROW, HALF_WHITE, CLEAR, 0xff00_00ff];
        blend_premultiplied_cursor_onto_bgra(&mut frame, 4, 3, &cursor, 2, 2, 1, 1);
        assert_eq!(pixel(&frame, 1, 1), [0, 0, 0]);
        // 128 + 100 × 127 / 255 = 178
        assert_eq!(pixel(&frame, 2, 1), [178, 178, 178]);
        assert_eq!(pixel(&frame, 1, 2), [100, 100, 100], "a clear pixel leaves the screen alone");
        assert_eq!(pixel(&frame, 2, 2), [255, 0, 0], "BGRA order: blue is the first byte");
        // 커서 밖은 그대로, 알파 바이트도 그대로
        assert_eq!(pixel(&frame, 0, 0), [100, 100, 100]);
        assert!(frame.chunks_exact(4).all(|pixel| pixel[3] == 0));
    }

    #[test]
    fn a_cursor_at_the_edge_is_cut_not_wrapped() {
        // 오른쪽 아래 모서리에 걸친 3×3 불투명 검정 — 걸친 한 칸만 칠해지고, 줄을 넘어 다음 줄 왼쪽에 번지지 않는다
        let mut frame = grey_frame();
        blend_premultiplied_cursor_onto_bgra(&mut frame, 4, 3, &[ARROW; 9], 3, 3, 3, 2);
        let blackened: Vec<_> = (0..3).flat_map(|y| (0..4).map(move |x| (x, y))).filter(|&(x, y)| pixel(&frame, x, y) == [0, 0, 0]).collect();
        assert_eq!(blackened, [(3, 2)]);
        // 왼쪽 위로 삐져나간 커서: 그림의 오른쪽 아래 칸이 프레임 (0,0)에 온다
        let mut frame = grey_frame();
        let cursor = [CLEAR, CLEAR, CLEAR, 0xff00_ff00];
        blend_premultiplied_cursor_onto_bgra(&mut frame, 4, 3, &cursor, 2, 2, -1, -1);
        assert_eq!(pixel(&frame, 0, 0), [0, 255, 0]);
        assert_eq!(frame.chunks_exact(4).filter(|pixel| pixel[..3] != [100, 100, 100]).count(), 1);
        // 완전히 밖이면 아무것도 하지 않는다
        let mut frame = grey_frame();
        blend_premultiplied_cursor_onto_bgra(&mut frame, 4, 3, &[ARROW; 4], 2, 2, 4, 0);
        assert_eq!(frame, grey_frame());
    }

    #[test]
    fn a_premultiplied_cursor_becomes_straight_rgba_for_the_viewer() {
        let shape = x11_cursor_shape(&[ARROW, HALF_WHITE, CLEAR, 0xff00_00ff], 2, 2, (1, 0)).unwrap();
        assert!(shape.fits());
        assert_eq!((shape.width, shape.height, shape.hot_x, shape.hot_y), (2, 2, 1, 0));
        // 50% 흰색(미리 곱한 0x80)은 곱하지 않은 255 로 돌아간다. 파랑은 RGBA 순서로 셋째 바이트다
        assert_eq!(shape.rgba, [0, 0, 0, 255, 255, 255, 255, 128, 0, 0, 0, 0, 0, 0, 255, 255]);
        // 핫스폿이 그림 밖이면 안으로 당기고, 128 을 넘거나 길이가 틀리면 내지 않는다
        let pulled = x11_cursor_shape(&[ARROW; 4], 2, 2, (9, 9)).unwrap();
        assert_eq!((pulled.hot_x, pulled.hot_y), (1, 1));
        assert!(x11_cursor_shape(&vec![ARROW; 129 * 2], 129, 2, (0, 0)).is_none());
        assert!(x11_cursor_shape(&[ARROW; 3], 2, 2, (0, 0)).is_none());
    }

    #[test]
    fn an_all_clear_cursor_becomes_the_hidden_marker() {
        // 앱이 커서를 숨긴 그림(§10-P) — 색이 남아 있어도 알파가 전부 0 이면 숨음이다
        assert_eq!(x11_cursor_shape(&[CLEAR; 4], 2, 2, (0, 0)), Some(gpv_remote_core::flv::FlvCursorShape::hidden()));
        assert_eq!(x11_cursor_shape(&[0x00ff_ffff; 4], 2, 2, (1, 1)), Some(gpv_remote_core::flv::FlvCursorShape::hidden()));
        // 한 점이라도 보이면 모양이다
        assert!(x11_cursor_shape(&[CLEAR, CLEAR, CLEAR, ARROW], 2, 2, (0, 0)).is_some_and(|shape| shape.fits()));
    }

    /// 지금 쓰는 X 화면을 읽기만 해서(입력을 만들지 않고 프레임을 남기지 않는다) 긁기 · 커서 · 섞기 · 축소의 ms 를 잰다 —
    /// **사용자가 허락했을 때만**:
    /// `DISPLAY=:0 XAUTHORITY=/run/user/1000/gdm/Xauthority cargo test -p gpv-remote-agent --lib -- --ignored --nocapture the_real_x_screen_grab`
    #[test]
    #[ignore = "reads the real screen"]
    fn the_real_x_screen_grab_blend_and_scale_times() {
        use crate::native_capture::{NativeCaptureEncoder, NativeCaptureSource};
        const ROUNDS: usize = 60;
        let display_name = std::env::var("DISPLAY").expect("set DISPLAY (and XAUTHORITY) to the X display to read");
        let x = crate::displays_x11::X11DisplayConnection::open(&display_name).unwrap();
        let monitor = crate::displays_x11::enumerate_x11_monitors(&x).into_iter().find(|monitor| monitor.primary).expect("no primary monitor").root_rect;
        let rect = X11CaptureRect::from_source(monitor.left as u32, monitor.top as u32, monitor.width, monitor.height).unwrap();
        let p50 = |mut times: Vec<Duration>| {
            times.sort();
            times[times.len() / 2]
        };
        for (width, height) in [(monitor.width, monitor.height), (monitor.width * 2 / 3 & !1, monitor.height * 2 / 3 & !1)] {
            let source = NativeCaptureSource::X11 { left: monitor.left as u32, top: monitor.top as u32, width: monitor.width, height: monitor.height };
            let request = NativeCaptureArgs { source, encoder: NativeCaptureEncoder::ScreenCodec, width, height, fps: 30, max_kbps: 8000, source_fd: None, no_cursor: false, threads: None, columns: None, window_extra: 0, codec_profile: gpv_screen_codec::ScreenCodecProfile::Screen };
            let mut capture = X11CaptureSource::open(&display_name, rect, &request).unwrap();
            let (mut grabs, mut renders, mut changed) = (Vec::new(), Vec::new(), 0);
            for _ in 0..ROUNDS {
                capture.restore_cursor_underlay();
                let started = Instant::now();
                let fresh = capture.grab().unwrap();
                grabs.push(started.elapsed());
                // 안 바뀐 장도 섞기 · 축소의 값을 재려고 그린다 — 낸 칸을 다시 그리므로 상태는 그대로다
                if fresh {
                    changed += 1;
                }
                let started = Instant::now();
                std::hint::black_box(capture.render());
                renders.push(started.elapsed());
                std::thread::sleep(Duration::from_millis(33));
            }
            let cursor = capture.cursor.as_ref().map(|cursor| format!("{}x{}", cursor.width, cursor.height));
            println!(
                "  {}x{} -> {width}x{height}: grab + compare + cursor query p50 {:?}, cursor blend + scale p50 {:?}, {changed} of {ROUNDS} grabs changed, cursor {cursor:?}",
                monitor.width,
                monitor.height,
                p50(grabs),
                p50(renders)
            );
        }
    }
}
