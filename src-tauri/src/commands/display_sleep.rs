//! 화면 끄기(타이틀바 기능 모음) — 화면만 끄고 컴퓨터는 깨워 둔다(터미널 · 빌드는 계속 돈다). 버튼은 macOS · Windows 에서만 보인다.

use crate::error::{ErrorCode, IpcError};
use crate::i18n::text_tools;

#[tauri::command(async)]
pub fn display_sleep_now() -> Result<(), IpcError> {
    #[cfg(target_os = "macos")]
    {
        // 절대 경로 — GUI 로 띄운 앱의 PATH 에 기대지 않는다. pmset 은 곧바로 끝난다(관리자 권한도 필요 없다).
        let out = std::process::Command::new("/usr/bin/pmset")
            .arg("displaysleepnow")
            .output()
            .map_err(|e| IpcError::new(ErrorCode::Io, text_tools::display_sleep_failed(&format!("pmset displaysleepnow: {e}"))))?;
        if out.status.success() {
            return Ok(());
        }
        let stderr = String::from_utf8_lossy(&out.stderr);
        let reason = format!("pmset displaysleepnow: {} {}", out.status, stderr.trim());
        Err(IpcError::new(ErrorCode::Io, text_tools::display_sleep_failed(&reason.trim())))
    }
    #[cfg(windows)]
    {
        windows_display::turn_off_and_keep_awake().map_err(|reason| IpcError::new(ErrorCode::Io, text_tools::display_sleep_failed(&reason)))
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    Err(IpcError::new(ErrorCode::ToolNotFound, text_tools::display_sleep_unsupported()))
}

#[cfg(windows)]
mod windows_display {
    use std::ffi::c_void;
    use std::io;
    use std::sync::{Condvar, Mutex, OnceLock};
    use std::time::Duration;

    use windows_sys::core::w;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Power::{
        PowerCreateRequest, PowerRequestSystemRequired, PowerSetRequest, PowerSettingRegisterNotification,
        DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS, POWERBROADCAST_SETTING,
    };
    use windows_sys::Win32::System::SystemServices::{GUID_SESSION_DISPLAY_STATUS, PowerMonitorOff, POWER_REQUEST_CONTEXT_VERSION};
    use windows_sys::Win32::System::Threading::{POWER_REQUEST_CONTEXT_SIMPLE_STRING, REASON_CONTEXT, REASON_CONTEXT_0};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DEVICE_NOTIFY_CALLBACK, HWND_MESSAGE, SC_MONITORPOWER, WM_SYSCOMMAND,
    };

    use crate::i18n::text_tools;

    /// 버튼을 누른 손이 마우스를 건드리면 꺼지자마자 다시 켜진다 — 손을 뗄 틈을 둔다.
    const HAND_OFF_MOUSE: Duration = Duration::from_secs(1);
    const TURN_OFF_TIMEOUT: Duration = Duration::from_secs(5);
    /// `SC_MONITORPOWER` 의 lParam — 화면을 끈다(1 은 저전력, -1 은 켜기).
    const MONITOR_SHUT_OFF: isize = 2;

    /// 화면을 끄고, 다시 켜질 때까지 PC 를 깨워 둔다. 최신 대기 모드(S0) PC 는 화면이 꺼지면 대기로 들어가 얼마 뒤 데스크톱 앱을 모두
    /// 멈춘다 — 그러면 터미널 · 빌드가 선다. 배터리로 쓸 때는 Windows 가 이 요청을 5분까지만 들어 준다(PowerSetRequest 문서).
    pub(super) fn turn_off_and_keep_awake() -> Result<(), String> {
        watch_display().map_err(|e| e.to_string())?;
        let awake = KeptAwake::request().map_err(|e| e.to_string())?;
        std::thread::sleep(HAND_OFF_MOUSE);
        let before = DISPLAY.times_off();
        send_shut_off().map_err(|e| e.to_string())?;
        if !DISPLAY.wait_turned_off_since(before, TURN_OFF_TIMEOUT) {
            return Err(text_tools::display_sleep_no_effect().to_string());
        }
        std::thread::Builder::new()
            .name("display-off-keep-awake".into())
            .spawn(move || {
                DISPLAY.wait_on();
                drop(awake);
            })
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// `WM_SYSCOMMAND` 를 메인 창이 아니라 이 스레드의 보이지 않는 창에 바로 처리시킨다 — UI 스레드를 거치지 않는다.
    fn send_shut_off() -> io::Result<()> {
        // SAFETY: 이미 등록된 창 클래스로 메시지 전용 창을 만들고, 만든 스레드에서 처리한 뒤 없앤다.
        unsafe {
            let window = CreateWindowExW(0, w!("STATIC"), std::ptr::null(), 0, 0, 0, 0, 0, HWND_MESSAGE, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null());
            if window.is_null() {
                return Err(io::Error::last_os_error());
            }
            DefWindowProcW(window, WM_SYSCOMMAND, SC_MONITORPOWER as usize, MONITOR_SHUT_OFF);
            DestroyWindow(window);
        }
        Ok(())
    }

    /// 놓으면 풀리는 "잠들지 마라" 요청 — 화면은 붙들지 않는다.
    struct KeptAwake(HANDLE);

    // SAFETY: 전원 요청 핸들은 어느 스레드에서 닫아도 된다.
    unsafe impl Send for KeptAwake {}

    impl KeptAwake {
        fn request() -> io::Result<Self> {
            let mut reason: Vec<u16> = "Gitpervisor: display turned off, keeping the PC awake\0".encode_utf16().collect();
            let context = REASON_CONTEXT {
                Version: POWER_REQUEST_CONTEXT_VERSION,
                Flags: POWER_REQUEST_CONTEXT_SIMPLE_STRING,
                Reason: REASON_CONTEXT_0 { SimpleReasonString: reason.as_mut_ptr() },
            };
            // SAFETY: `context` 와 문자열은 호출 동안 살아 있고, Windows 가 사본을 뜬다.
            let request = unsafe { PowerCreateRequest(&context) };
            if request.is_null() || request == INVALID_HANDLE_VALUE {
                return Err(io::Error::last_os_error());
            }
            let kept = Self(request);
            // SAFETY: 방금 만든 핸들이다.
            if unsafe { PowerSetRequest(kept.0, PowerRequestSystemRequired) } == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(kept)
        }
    }

    impl Drop for KeptAwake {
        fn drop(&mut self) {
            // SAFETY: 이 값만 가진 핸들이다. 닫으면 건 요청도 풀린다.
            unsafe { CloseHandle(self.0) };
        }
    }

    struct DisplaySeen {
        off: bool,
        times_off: u32,
    }

    struct DisplayWatch {
        seen: Mutex<DisplaySeen>,
        changed: Condvar,
    }

    impl DisplayWatch {
        const fn new() -> Self {
            Self { seen: Mutex::new(DisplaySeen { off: false, times_off: 0 }), changed: Condvar::new() }
        }

        fn note(&self, off: bool) {
            let mut seen = self.seen.lock().unwrap_or_else(|e| e.into_inner());
            if off && !seen.off {
                seen.times_off += 1;
            }
            seen.off = off;
            self.changed.notify_all();
        }

        fn times_off(&self) -> u32 {
            self.seen.lock().unwrap_or_else(|e| e.into_inner()).times_off
        }

        /// 지금 꺼져 있는지가 아니라 **꺼진 적이 있는지**를 본다 — 마우스가 흔들려 곧바로 다시 켜졌어도 끄기는 된 것이다.
        fn wait_turned_off_since(&self, before: u32, timeout: Duration) -> bool {
            let seen = self.seen.lock().unwrap_or_else(|e| e.into_inner());
            let (seen, _) = self.changed.wait_timeout_while(seen, timeout, |s| s.times_off == before).unwrap_or_else(|e| e.into_inner());
            seen.times_off != before
        }

        fn wait_on(&self) {
            let seen = self.seen.lock().unwrap_or_else(|e| e.into_inner());
            drop(self.changed.wait_while(seen, |s| s.off).unwrap_or_else(|e| e.into_inner()));
        }
    }

    static DISPLAY: DisplayWatch = DisplayWatch::new();

    /// 화면이 켜지고 꺼지는 알림을 앱이 사는 동안 한 번만 건다 — 풀지 않으니 도는 중인 콜백과 다툴 일이 없다.
    fn watch_display() -> io::Result<()> {
        static REGISTERED: OnceLock<Result<(), i32>> = OnceLock::new();
        let registered = REGISTERED.get_or_init(|| {
            let recipient = DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS { Callback: Some(on_display_status), Context: std::ptr::null_mut() };
            let mut registration = std::ptr::null_mut();
            // SAFETY: `recipient` 는 호출 동안만 읽히고, 콜백은 정적 값만 만진다.
            let code = unsafe {
                PowerSettingRegisterNotification(&GUID_SESSION_DISPLAY_STATUS, DEVICE_NOTIFY_CALLBACK, (&raw const recipient) as HANDLE, &mut registration)
            };
            if code == 0 { Ok(()) } else { Err(code as i32) }
        });
        registered.map_err(io::Error::from_raw_os_error)
    }

    unsafe extern "system" fn on_display_status(_context: *const c_void, _event: u32, setting: *const c_void) -> u32 {
        // SAFETY: 이 알림의 `setting` 은 POWERBROADCAST_SETTING 이고 Data 는 DWORD(0 꺼짐 · 1 켜짐 · 2 어두워짐)다.
        if let Some(setting) = unsafe { setting.cast::<POWERBROADCAST_SETTING>().as_ref() } {
            DISPLAY.note(i32::from(setting.Data[0]) == PowerMonitorOff);
        }
        0
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn display_watch_does_not_miss_a_display_that_came_right_back_on() {
            let watch = DisplayWatch::new();
            let before = watch.times_off();
            watch.note(false); // 등록하면 지금 상태가 먼저 온다
            assert!(!watch.wait_turned_off_since(before, Duration::from_millis(10)), "켜짐 알림만으로 꺼졌다고 하지 않는다");
            watch.note(true);
            watch.note(true);
            watch.note(false);
            assert!(watch.wait_turned_off_since(before, Duration::ZERO));
            assert_eq!(watch.times_off(), before + 1, "같은 상태가 두 번 와도 한 번이다");
            watch.wait_on(); // 켜져 있으니 곧바로 돌아온다
        }

        #[test]
        fn display_off_holds_until_the_display_is_on() {
            let watch = DisplayWatch::new();
            watch.note(true);
            std::thread::scope(|s| {
                let waiting = s.spawn(|| watch.wait_on());
                std::thread::sleep(Duration::from_millis(50));
                assert!(!waiting.is_finished(), "꺼져 있는 동안은 붙들고 있다");
                watch.note(false);
                waiting.join().unwrap();
            });
        }

        #[test]
        fn display_status_notification_and_awake_request_are_accepted() {
            watch_display().unwrap();
            drop(KeptAwake::request().unwrap());
        }
    }
}
