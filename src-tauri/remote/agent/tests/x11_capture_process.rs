//! X11 캡쳐 자식(`--capture --source x11:… --encoder gsc` — capture_x11.rs · screen_codec_capture.rs)을 실제 프로세스로 띄워 stdout 의 FLV 를
//! 화면 코덱 디코더로 푼다. Linux 의 후보는 gsc 뿐이다. 장은 청한 만큼만 나오므로 뷰어처럼 stdin 으로 다음 장을 청한다. 이 바이너리가
//! 자기 자신을 캡쳐 자식으로 다시 띄운다 — libtest 하네스는 `--capture` 를 모르는 옵션으로 거절하므로 하네스를 끈다.
//!
//! 기본은 이 시험만의 Xvfb 화면이다(Xvfb 가 없으면 SKIPPED). `-- --ignored` 는 지금 쓰는 X 화면(`$DISPLAY`)을 잡는다 — **사용자가
//! 허락했을 때만**: `DISPLAY=:0 XAUTHORITY=/run/user/1000/gdm/Xauthority cargo test -p gpv-remote-agent --test x11_capture_process -- --ignored`
//! 그 화면은 읽기만 한다: 입력을 만들지 않고 그 위에 그리지 않으며, 받은 프레임은 메모리에서 검사만 하고 버린다.

#[cfg(not(target_os = "linux"))]
fn main() {
    println!("SKIPPED x11_capture_process: the X11 capture source is Linux-only");
}

#[cfg(target_os = "linux")]
fn main() {
    x11::main();
}

#[cfg(target_os = "linux")]
mod x11 {
    use std::io::{Read, Write};
    use std::process::{Child, Command, Stdio};
    use std::sync::{Arc, Mutex};
    use std::thread::JoinHandle;
    use std::time::{Duration, Instant};

    use gpv_remote_core::flv::{FlvVideoItem, FlvVideoParser};
    use gpv_remote_core::wire::{SCREEN_FIRST_SCREEN_STRIPS, SCREEN_FRAMES_IN_FLIGHT_MAX};
    use gpv_screen_codec::ScreenDecoder;
    use x11rb::connection::Connection;
    use x11rb::protocol::randr::ConnectionExt as _;
    use x11rb::protocol::xproto::{ChangeGCAux, ConnectionExt as _, CreateGCAux, Rectangle};
    use x11rb::rust_connection::RustConnection;

    const TEST_APP_VERSION: &str = "0.0.0-test";
    /// native_capture.rs 의 `CAPTURE_EXIT_SOURCE_CHANGED`.
    const CAPTURE_EXIT_SOURCE_CHANGED: i32 = 23;
    /// 감독 루프의 첫 프레임 기한(capture_supervisor.rs).
    const FIRST_FRAME_DEADLINE: Duration = Duration::from_secs(2);
    /// screen_codec_capture.rs 의 stdin 메시지 — `[u8 종류][u32 LE drawn][u32 LE up_to][u32 LE viewer_ms]`, 종류 1 = 요청.
    const SCREEN_PULL_KIND_REQUEST: u8 = 1;

    pub(super) fn main() {
        let args: Vec<String> = std::env::args().skip(1).collect();
        if args.first().map(String::as_str) == Some("--capture") {
            std::process::exit(gpv_remote_agent::run_remote_agent(TEST_APP_VERSION, args));
        }
        let ignored_only = args.iter().any(|arg| arg == "--ignored");
        let with_ignored = ignored_only || args.iter().any(|arg| arg == "--include-ignored");
        if !ignored_only {
            a_virtual_x_screen_is_captured_only_when_it_changes();
        }
        if with_ignored {
            the_real_x_screen_is_captured_as_flv_the_viewer_accepts();
        } else {
            println!("SKIPPED the_real_x_screen_is_captured_as_flv_the_viewer_accepts: captures the real screen (run with -- --ignored)");
        }
        println!("x11_capture_process: passed");
    }

    /// 띄운 캡쳐 자식 하나. stdout 은 읽기 스레드가 메모리에 모으고, 받은 장을 세어 다음 장을 청한다(뷰어가 다 그렸다고 하는 것과 같다).
    struct CaptureChild {
        process: Child,
        started: Instant,
        received: Arc<Mutex<Vec<u8>>>,
        reader: Option<JoinHandle<()>>,
    }

    fn screen_pull_request(drawn: u32, up_to: u32) -> [u8; 13] {
        let mut message = [0u8; 13];
        message[0] = SCREEN_PULL_KIND_REQUEST;
        message[1..5].copy_from_slice(&drawn.to_le_bytes());
        message[5..9].copy_from_slice(&up_to.to_le_bytes());
        message
    }

    impl CaptureChild {
        fn spawn(display: &str, source: &str, (width, height): (u32, u32), fps: u32, max_kbps: u32) -> Self {
            let args = format!("--capture --source {source} --encoder gsc --size {width}x{height} --fps {fps} --max-kbps {max_kbps}");
            let started = Instant::now();
            let mut process = Command::new(std::env::current_exe().unwrap())
                .args(args.split(' '))
                .env("DISPLAY", display)
                .env("XDG_SESSION_TYPE", "x11")
                .env_remove("WAYLAND_DISPLAY")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap_or_else(|error| panic!("the capture child did not start: {error}"));
            let mut stdout = process.stdout.take().unwrap();
            let mut requests = process.stdin.take().unwrap();
            let received = Arc::new(Mutex::new(Vec::new()));
            let sink = Arc::clone(&received);
            let reader = std::thread::spawn(move || {
                let mut chunk = vec![0; 1 << 16];
                let mut granted_after = 0;
                // 0 = 자식이 끝나 파이프가 닫혔다. 읽기 오류도 같은 끝이다 — 단언은 받은 바이트로 한다.
                while let Ok(read) = stdout.read(&mut chunk) {
                    if read == 0 {
                        break;
                    }
                    let frames = {
                        let mut received = sink.lock().unwrap_or_else(|e| e.into_inner());
                        received.extend_from_slice(&chunk[..read]);
                        frame_count_in(&received)
                    };
                    if frames > granted_after {
                        granted_after = frames;
                        let drawn = frames as u32;
                        // 쓰기 실패 = 자식이 끝났다 — 위의 읽기가 곧 0 을 본다
                        let _ = requests.write_all(&screen_pull_request(drawn, drawn + SCREEN_FRAMES_IN_FLIGHT_MAX)).and_then(|()| requests.flush());
                    }
                }
            });
            println!("  capture child pid {}: {args}", process.id());
            Self { process, started, received, reader: Some(reader) }
        }

        fn frame_count(&self) -> usize {
            frame_count_in(&self.received.lock().unwrap_or_else(|e| e.into_inner()))
        }

        /// 프레임이 `count` 장이 된 때(시작부터). None = `timeout` 안에 오지 않았다.
        fn wait_for_frames(&self, count: usize, timeout: Duration) -> Option<Duration> {
            let give_up_at = Instant::now() + timeout;
            while Instant::now() < give_up_at {
                if self.frame_count() >= count {
                    return Some(self.started.elapsed());
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            None
        }

        /// 지금까지 쓴 CPU 초(사용자 + 커널). `/proc/<pid>/stat` 은 마지막 `)` 뒤부터 읽는다 — 이름에 공백 · 괄호가 들어갈 수 있다.
        fn cpu_seconds(&self) -> f64 {
            let stat = std::fs::read_to_string(format!("/proc/{}/stat", self.process.id())).unwrap();
            let fields: Vec<&str> = stat[stat.rfind(')').unwrap() + 2..].split(' ').collect();
            // ) 뒤의 [11] = utime, [12] = stime (클록 틱)
            let ticks: u64 = fields[11].parse::<u64>().unwrap() + fields[12].parse::<u64>().unwrap();
            ticks as f64 / unsafe { libc::sysconf(libc::_SC_CLK_TCK) } as f64
        }

        /// 스스로 끝날 때까지 기다린다. None = `timeout` 안에 끝나지 않았다.
        fn wait_exit(&mut self, timeout: Duration) -> Option<i32> {
            let give_up_at = Instant::now() + timeout;
            while Instant::now() < give_up_at {
                if let Some(status) = self.process.try_wait().unwrap() {
                    return status.code();
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            None
        }

        /// SIGKILL — 감독 루프가 자식을 거두는 방법 그대로다(공유 메모리가 남지 않아야 한다). 받은 FLV 를 돌려준다.
        fn kill(mut self) -> Vec<u8> {
            // 이미 끝났으면 죽일 것이 없다 — 거두기만 하면 된다.
            let _ = self.process.kill();
            self.process.wait().unwrap();
            self.reader.take().unwrap().join().unwrap();
            std::mem::take(&mut *self.received.lock().unwrap_or_else(|e| e.into_inner()))
        }
    }

    fn flv_items(flv: &[u8]) -> Vec<FlvVideoItem> {
        let mut parser = FlvVideoParser::new();
        parser.feed(flv);
        std::iter::from_fn(|| parser.next_item().expect("capture output is FLV video")).collect()
    }

    fn frame_count_in(flv: &[u8]) -> usize {
        flv_items(flv).iter().filter(|item| matches!(item, FlvVideoItem::Frame { .. })).count()
    }

    /// 뷰어가 하는 대로 화면 코덱 디코더로 푼다. 프레임 수를 돌려준다.
    fn check_the_viewer_accepts(flv: &[u8], picture: (u32, u32), label: &str) -> usize {
        let mut items = flv_items(flv).into_iter();
        let Some(FlvVideoItem::ScreenConfig(header)) = items.next() else { panic!("{label}: the first video tag is not a screen codec header") };
        let mut decoder = ScreenDecoder::new(&header).unwrap_or_else(|error| panic!("{label}: the viewer would refuse the stream header: {error:?}"));
        let size = decoder.size();
        assert_eq!((size.width, size.height), picture, "{label}");
        let (mut frames, mut last_ts_ms) = (0, None);
        for item in items {
            let (keyframe, ts_ms, data) = match item {
                FlvVideoItem::Frame { keyframe, ts_ms, data } => (keyframe, ts_ms, data),
                // X11 은 커서 모양을 프레임 사이에 끼운다(input-1 1단계)
                FlvVideoItem::CursorShape(_) => continue,
                FlvVideoItem::AvcConfig(_) | FlvVideoItem::ScreenConfig(_) => panic!("{label}: a second stream head in one run"),
            };
            // 초기화 장은 실행 머리에만 — 청하지 않은 초기화(`ScreenReset`)는 없다
            assert_eq!(keyframe, frames == 0, "{label}: frame {frames} — only the first frame resets the picture");
            // 첫 화면의 띠들은 한 번 긁은 그림이라 시각이 같을 수 있다
            assert!(last_ts_ms.is_none_or(|last| ts_ms >= last), "{label}: frame {frames} has timestamp {ts_ms} after {last_ts_ms:?}");
            decoder.decode(&data).unwrap_or_else(|error| panic!("{label}: the viewer would refuse frame {frames}: {error:?}"));
            last_ts_ms = Some(ts_ms);
            frames += 1;
        }
        println!("  {label}: {frames} frames, {} bytes of FLV, {}", flv.len(), gpv_screen_codec::SCREEN_CODEC_NAME);
        frames
    }

    /// 이 프로세스들이 만든 System V 공유 메모리가 남았는가 — `/proc/sysvipc/shm` 의 cpid(만든 프로세스)로 센다. 서버는 연결이 끊긴
    /// 것을 알아챈 뒤에 떼므로 잠깐 기다린다.
    fn assert_no_shared_memory_left_by(pids: &[u32]) {
        let left = || -> Vec<String> {
            let table = std::fs::read_to_string("/proc/sysvipc/shm").unwrap();
            table.lines().skip(1).filter(|row| row.split_whitespace().nth(4).and_then(|cpid| cpid.parse().ok()).is_some_and(|cpid: u32| pids.contains(&cpid))).map(str::to_string).collect()
        };
        let give_up_at = Instant::now() + Duration::from_secs(3);
        while !left().is_empty() && Instant::now() < give_up_at {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(left(), Vec::<String>::new(), "shared memory segments outlived the capture children {pids:?}");
    }

    struct XvfbForTest {
        process: Child,
        display_name: String,
    }

    impl XvfbForTest {
        /// desktop_x11.rs 의 테스트용 Xvfb 와 같다(그쪽은 크레이트 안의 테스트 모듈이라 여기서 부를 수 없다). None = Xvfb 가 없다.
        fn start(test_name: &str, width: u32, height: u32) -> Option<Self> {
            use std::io::{BufRead, BufReader};
            use std::os::fd::{FromRawFd, OwnedFd};
            let mut fds = [0; 2];
            // CLOEXEC 없이 만든다 — 쓰는 쪽을 Xvfb 가 물려받아야 한다.
            assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0, "pipe failed: {}", std::io::Error::last_os_error());
            let (read_end, write_end) = unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) };
            let spawned = Command::new("Xvfb")
                .args(["-displayfd", &fds[1].to_string(), "-screen", "0", &format!("{width}x{height}x24"), "-nolisten", "tcp", "-noreset"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn();
            drop(write_end);
            let process = match spawned {
                Ok(process) => process,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    println!("SKIPPED {test_name}: no Xvfb on this machine");
                    return None;
                }
                Err(error) => panic!("Xvfb did not start: {error}"),
            };
            let mut display_number = String::new();
            BufReader::new(std::fs::File::from(read_end)).read_line(&mut display_number).expect("Xvfb did not report its display number");
            let display_number = display_number.trim();
            assert!(!display_number.is_empty(), "Xvfb exited before reporting its display number");
            Some(Self { process, display_name: format!(":{display_number}") })
        }
    }

    impl Drop for XvfbForTest {
        fn drop(&mut self) {
            // SIGTERM 이어야 Xvfb 가 소켓과 잠금 파일을 지우고 끝난다.
            unsafe { libc::kill(self.process.id() as libc::pid_t, libc::SIGTERM) };
            let give_up_at = Instant::now() + Duration::from_secs(2);
            while matches!(self.process.try_wait(), Ok(None)) && Instant::now() < give_up_at {
                std::thread::sleep(Duration::from_millis(10));
            }
            // 기한 안에 끝나지 않았으면 죽인다. 이미 끝났으면 거두기만 한다.
            let _ = self.process.kill();
            let _ = self.process.wait();
        }
    }

    /// 이 시험의 Xvfb 루트 창에 칠한다(이 시험만의 화면이다).
    struct XvfbPainter {
        conn: RustConnection,
        root: u32,
        gc: u32,
    }

    impl XvfbPainter {
        fn connect(display_name: &str) -> Self {
            let (conn, screen_num) = RustConnection::connect(Some(display_name)).unwrap();
            let root = conn.setup().roots[screen_num].root;
            let gc = conn.generate_id().unwrap();
            conn.create_gc(gc, root, &CreateGCAux::new().foreground(0x00ff_0000)).unwrap().check().unwrap();
            Self { conn, root, gc }
        }

        fn fill(&self, colour: u32, x: i16, y: i16, width: u16, height: u16) {
            self.conn.change_gc(self.gc, &ChangeGCAux::new().foreground(colour)).unwrap();
            self.conn.poly_fill_rectangle(self.root, self.gc, &[Rectangle { x, y, width, height }]).unwrap();
            // 칠이 서버에 닿은 뒤에 돌아온다
            self.conn.get_input_focus().unwrap().reply().unwrap();
        }
    }

    fn a_virtual_x_screen_is_captured_only_when_it_changes() {
        const NAME: &str = "a_virtual_x_screen_is_captured_only_when_it_changes";
        const SIZE: (u32, u32) = (1920, 1080);
        let Some(xvfb) = XvfbForTest::start(NAME, SIZE.0, SIZE.1) else { return };
        let painter = XvfbPainter::connect(&xvfb.display_name);
        let whole_screen = format!("x11:0,0,{}x{}", SIZE.0, SIZE.1);
        let mut pids = Vec::new();
        // Xvfb 는 검은 화면으로 뜬다 — 그대로면 첫 화면의 띠 중 검은 것은 부호기의 빈 그림과 같아 "그대로"로 빠져 띠 수만큼 오지 않는다
        painter.fill(0x0040_4040, 0, 0, SIZE.0 as u16, SIZE.1 as u16);

        // ① 멈춘 화면: 첫 화면(띠 `SCREEN_FIRST_SCREEN_STRIPS` 장)은 곧바로, 그 뒤로는 청해도 아무것도 내지 않는다 — 칠하면 다음 장이 온다
        let first_screen = SCREEN_FIRST_SCREEN_STRIPS as usize;
        let child = CaptureChild::spawn(&xvfb.display_name, &whole_screen, SIZE, 60, 8000);
        pids.push(child.process.id());
        let first_frame_after = child.wait_for_frames(1, Duration::from_secs(10)).expect("no first frame within 10 s");
        assert!(child.wait_for_frames(first_screen, Duration::from_secs(10)).is_some(), "the first screen did not arrive in {first_screen} strips");
        let cpu_before_still = child.cpu_seconds();
        std::thread::sleep(Duration::from_secs(1));
        let still_cpu = child.cpu_seconds() - cpu_before_still;
        assert_eq!(child.frame_count(), first_screen, "a still screen produced more frames");
        painter.fill(0x0000_ff00, 200, 200, 300, 120);
        assert!(child.wait_for_frames(first_screen + 1, Duration::from_secs(2)).is_some(), "painting the screen did not produce a frame");
        // ② 계속 바뀌는 화면(띠 하나가 10ms 마다 움직인다): 청하는 만큼 낸다
        let moving_for = Duration::from_secs(2);
        let (frames_before, cpu_before, moving_from) = (child.frame_count(), child.cpu_seconds(), Instant::now());
        let mut step = 0u16;
        while moving_from.elapsed() < moving_for {
            painter.fill(0x0010_1010 * u32::from(step % 15 + 1), 0, (step * 8 % 1000) as i16, 1920, 80);
            step += 1;
            std::thread::sleep(Duration::from_millis(10));
        }
        let moving_frames = child.frame_count() - frames_before;
        let moving_cpu = child.cpu_seconds() - cpu_before;
        let flv = child.kill();
        println!(
            "  still screen: first frame after {first_frame_after:?}, CPU {:.0}% while still; moving screen: {moving_frames} frames in {moving_for:?} ({:.1} fps), CPU {:.0}%",
            still_cpu * 100.0,
            moving_frames as f64 / moving_for.as_secs_f64(),
            moving_cpu / moving_for.as_secs_f64() * 100.0
        );
        assert!(first_frame_after < FIRST_FRAME_DEADLINE, "the first frame came after {first_frame_after:?}");
        check_the_viewer_accepts(&flv, SIZE, "1920x1080 still then moving");
        // 바뀐 띠만 싣고 장마다 청하는 왕복이 끼어도 초당 15장은 낸다(상한 60)
        assert!(moving_frames >= 30, "{moving_frames} frames in {moving_for:?} of a moving screen");

        // ③ 2/3 로 줄여 내보낸다(뷰어 상자가 작을 때 — `shrink_inside_viewer_box`)
        let child = CaptureChild::spawn(&xvfb.display_name, &whole_screen, (1280, 720), 60, 8000);
        pids.push(child.process.id());
        painter.fill(0x00ff_00ff, 0, 0, 640, 360);
        assert!(child.wait_for_frames(1, Duration::from_secs(10)).is_some(), "no scaled first frame within 10 s");
        check_the_viewer_accepts(&child.kill(), (1280, 720), "1920x1080 sent as 1280x720");

        // ④ 루트 창 밖의 사각형(모니터 구성이 바뀐 뒤의 옛 인자): "원본이 바뀜" 으로 스스로 끝난다 — 감독 루프가 새 인자로 다시 띄운다
        let mut child = CaptureChild::spawn(&xvfb.display_name, "x11:1000,0,1920x1080", SIZE, 60, 8000);
        pids.push(child.process.id());
        assert_eq!(child.wait_exit(Duration::from_secs(10)), Some(CAPTURE_EXIT_SOURCE_CHANGED));
        assert!(child.kill().is_empty(), "a refused rectangle still wrote to stdout");

        assert_no_shared_memory_left_by(&pids);
    }

    /// 주 모니터(RandR 1.5 — 없으면 루트 창 전체)의 루트 창 사각형.
    fn primary_monitor(display_name: &str) -> (i16, i16, u16, u16) {
        let (conn, screen_num) = RustConnection::connect(Some(display_name)).unwrap();
        let screen = &conn.setup().roots[screen_num];
        let monitors = conn.randr_query_version(1, 5).ok().and_then(|cookie| cookie.reply().ok()).and_then(|_| conn.randr_get_monitors(screen.root, true).ok()?.reply().ok());
        match monitors.as_ref().and_then(|reply| reply.monitors.iter().find(|monitor| monitor.primary).or(reply.monitors.first())) {
            Some(monitor) => (monitor.x, monitor.y, monitor.width, monitor.height),
            None => (0, 0, screen.width_in_pixels, screen.height_in_pixels),
        }
    }

    fn the_real_x_screen_is_captured_as_flv_the_viewer_accepts() {
        const RUN_FOR: Duration = Duration::from_secs(3);
        let display_name = std::env::var("DISPLAY").expect("set DISPLAY (and XAUTHORITY) to the X display to capture");
        let (left, top, width, height) = primary_monitor(&display_name);
        let source = format!("x11:{left},{top},{width}x{height}");
        let (width, height) = (u32::from(width), u32::from(height));
        let mut pids = Vec::new();
        // 화면 크기 그대로(capture_args.rs 의 x11_screen_codec_capture_child_spec) · 뷰어 상자가 작을 때의 2/3
        for size in [(width, height), (width * 2 / 3, height * 2 / 3)] {
            let child = CaptureChild::spawn(&display_name, &source, size, 60, 8000);
            pids.push(child.process.id());
            let first_frame_after = child.wait_for_frames(1, Duration::from_secs(10)).unwrap_or_else(|| panic!("{size:?}: no first frame within 10 s"));
            std::thread::sleep(RUN_FOR);
            let cpu = child.cpu_seconds();
            let flv = child.kill();
            let frames = check_the_viewer_accepts(&flv, size, &format!("{width}x{height} sent as {}x{}", size.0, size.1));
            println!("  {size:?}: first frame after {first_frame_after:?}, {frames} frames in {RUN_FOR:?} after it (only changed pictures are sent), CPU {cpu:.2} s");
            assert!(first_frame_after < FIRST_FRAME_DEADLINE, "{size:?}: the first frame came after {first_frame_after:?}");
        }
        assert_no_shared_memory_left_by(&pids);
    }
}
