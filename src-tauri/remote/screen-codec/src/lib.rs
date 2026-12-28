//! 자체 화면 코덱 stc1 — 뷰어가 가진 화면과 지금 화면의 차이만 보낸다. 설계 · 비트열 명세 · 지킬 규칙은 DOCS/remote-screen-codec-design.md.
//!
//! 이 파일은 바깥이 쓰는 겉면이다: 크기 맞추기(8의 배수로 채움), BGRA 입력, 스트림 머리, 세로 기둥(`screen_columns`), 바뀐 사각형.
//! 압축은 `difference` 가 기둥마다 한다.
//! 디코더는 어떤 바이트를 받아도 패닉하지 않고 `Err` 로 답한다 — 인코더와 어긋났으면 부른 쪽이 초기화 장(reset)을 청한다.

mod binary_range_coder;
#[doc(hidden)]
mod difference;
mod encoder_threads;
mod exact_layer;
mod initial_probability_table;
mod large_block_coefficients;
mod large_block_filter;
mod large_block_kernels;
mod large_block_lanes;
mod large_block_layer;
mod large_block_motion;
mod large_block_predict;
mod large_block_search;
mod large_block_syntax;
mod large_block_tables;
mod quick_decision;
mod reconstruction_hash;
mod rects;
mod screen_columns;
mod structure_hash;
mod structure_layer;
mod structure_search;
#[cfg(feature = "thread-accounting")]
mod thread_accounting;
mod transform_coefficients;
mod transform_kernels;
mod transform_layer;
mod transform_search;
#[cfg(target_arch = "wasm32")]
mod wasm_abi;

pub use rects::ScreenRect;

use encoder_threads::EncoderThreads;
use std::sync::Mutex;

#[doc(hidden)]
pub use difference::ScreenEncoderStages;

/// 마지막으로 부호화한 장의 단계별 시간 · 층별 바이트 — 측정 도구와 앱 로그용. 기둥이 여럿이면 시간은 기둥 가운데 가장 긴 것(동시에 돈다),
/// 바이트는 합이다.
#[doc(hidden)]
pub fn screen_encoder_last_stages(encoder: &ScreenEncoder) -> ScreenEncoderStages {
    let mut total = ScreenEncoderStages::default();
    for stages in encoder.columns.iter().map(|column| column.codec.last_stages()) {
        total.milliseconds.iter_mut().zip(stages.milliseconds).for_each(|(sum, ms)| *sum = sum.max(ms));
        total.section_bytes.iter_mut().zip(stages.section_bytes).for_each(|(sum, bytes)| *sum += bytes);
    }
    total
}

/// 모든 인코더 스레드의 갈래별 누적 시간(ns) — (일 · W1 · W2 · W3 · W4 · 잠, 기둥마다 몰이 스레드의 회차 밖 시간). 장 앞뒤로 떠 뺀다.
/// 같은 프로세스의 모든 인코더를 함께 센다. 측정 도구 전용(기능 `thread-accounting`).
#[cfg(feature = "thread-accounting")]
#[doc(hidden)]
pub fn screen_encoder_thread_accounting() -> ([u64; 6], [u64; 8]) {
    thread_accounting::named(&thread_accounting::snapshot())
}

#[cfg(feature = "thread-accounting")]
#[doc(hidden)]
pub const SCREEN_ENCODER_THREAD_ACCOUNTING_NAMES: [&str; 6] = thread_accounting::NAMES;

/// `Hello.screenCodecs` · 영상 스트림 머리에 실리는 이름. STC = Super Tokki Codec(앱 로고의 토끼). 비트열이 바뀌면 새 이름을 쓴다(다음은 stc4) —
/// 옛 이름의 뜻은 바꾸지 않는다. v0.29.0 · v0.30.0 은 같은 비트열을 `gsc1` · `gsc2`(머리 `GSC1` · `GSC2`)로 냈다. 그 이름은 알아듣지 않고 다시 쓰지도
/// 않는다(DOCS/remote-screen-codec-design.md §4.6).
pub const SCREEN_CODEC_NAME: &str = "stc1";
/// 동영상 프로필(`ScreenCodecProfile::Video`)의 이름 — 2026-12-23 얼렸다. 뜻을 바꾸려면 이름을 올린다(DOCS/remote-screen-codec-design.md §4.6).
/// 이 이름을 더할 때 와이어 minor 는 올리지 않았다 — 호환은 `Hello.screenCodecs` 의 이름 목록이 정한다(§5.1).
pub const SCREEN_CODEC_VIDEO_NAME: &str = "stc2";
/// 큰 블록 프로필(`ScreenCodecProfile::LargeBlock`)의 이름.
pub const SCREEN_CODEC_LARGE_BLOCK_NAME: &str = "stc3";
/// 한 변의 상한(화소).
pub const SCREEN_EDGE_MAX: u32 = 8192;
/// 화질 눈금 — 작을수록 좋다. 글자 · 단색은 어느 눈금에서도 대개 무손실이고, 사진 · 영상 조각만 거칠어진다.
pub const SCREEN_QUALITY_FINEST: u8 = 0;
pub const SCREEN_QUALITY_COARSEST: u8 = 63;

/// 안쪽 그림은 이 배수로 채운다(오른쪽 · 아래 가장자리 화소를 되풀이).
const SCREEN_BLOCK: usize = 8;
const STREAM_HEADER_MAGIC: &[u8; 4] = b"STC1";
/// 프로필 바이트를 싣는 머리. 프로필 0(화면)은 이 머리를 쓰지 않는다 — 그 스트림은 stc1 머리 · 비트열 그대로다.
const STREAM_HEADER_MAGIC_PROFILED: &[u8; 4] = b"STC2";
const STREAM_PROFILE_VIDEO: u8 = 1;
/// 큰 블록 프로필의 머리 — 표시 크기뿐이다(기둥은 늘 하나).
const STREAM_HEADER_MAGIC_LARGE_BLOCK: &[u8; 4] = b"STC3";
/// 큰 블록 프로필의 채운 화소 수 상한. 화소마다 약 50바이트를 잡고 기둥이 하나라 4K 스트림이 뷰어 메모리 약 500MB 다 — 줄여 보내는 단계에만 쓰므로 그 위는 받지 않는다.
const LARGE_BLOCK_PIXELS_MAX: usize = 4096 * 2304;
const STREAM_HEADER_FIXED_BYTES: usize = 8;

/// 스트림 하나의 부호화 프로필 — 스트림 머리가 정하고 스트림 전체에 하나다(MB · 블록마다 고르지 않는다).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScreenCodecProfile {
    /// 글자 우선 — stc1 의 머리 · 비트열 그대로.
    Screen,
    /// 동영상 프로필(머리 `STC2` · 프로필 바이트 1, 이름 `SCREEN_CODEC_VIDEO_NAME`) — 변환층이 색 잔차만 반 해상도로
    /// 보낸다(`transform_layer` 머리 주석). 평면 · 예측 · 무손실층 · 구조층은 `Screen` 과 같다. 기둥 경계는 고르게 나눈다(`screen_column_edges`).
    Video,
    /// 큰 블록 프로필(머리 `STC3`, 이름 `SCREEN_CODEC_LARGE_BLOCK_NAME`) — 변환층이 32×32 매크로블록의 새것이고, 구조층 · 무손실층은 위의 것에서 벡터 목록 · 띠 · 확률 섞기를 뺀 꼴이다
    /// (`large_block_layer` 머리 주석). 기둥은 늘 하나다.
    LargeBlock,
}

impl ScreenCodecProfile {
    /// 변환층 색 블록의 한 변: 화면 프로필은 전 해상도 잔차(16x16), 동영상 프로필은 반 해상도 잔차(8x8). 참조 · 예측은 둘 다 4:4:4 이고
    /// 잔차 해상도는 프로필에만 달렸다 — MB · 블록마다 고르지 않는다.
    pub(crate) fn chroma_block(self) -> usize {
        match self {
            ScreenCodecProfile::Screen => 16,
            // 큰 블록 프로필은 이 변환층을 쓰지 않는다
            ScreenCodecProfile::Video | ScreenCodecProfile::LargeBlock => transform_layer::HALF_RESOLUTION_CHROMA_BLOCK,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScreenCodecError {
    /// 크기가 1 ~ `SCREEN_EDGE_MAX` 밖이거나 입력 버퍼가 크기와 맞지 않는다.
    BadSize(String),
    /// 스트림 머리를 읽을 수 없다(다른 코덱 · 잘림 · 모르는 값).
    BadStreamHeader(String),
    /// 장을 풀 수 없다. 이 뒤로는 초기화 장이 올 때까지 `NeedsReset` 이다.
    BadFrame(String),
    /// 앞 장에서 어긋났다(또는 아직 첫 초기화 장을 못 받았다) — 초기화 장을 청해야 한다.
    NeedsReset,
}

impl std::fmt::Display for ScreenCodecError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::BadSize(why) => write!(f, "screen codec: bad size: {why}"),
            Self::BadStreamHeader(why) => write!(f, "screen codec: bad stream header: {why}"),
            Self::BadFrame(why) => write!(f, "screen codec: bad frame: {why}"),
            Self::NeedsReset => f.write_str("screen codec: waiting for a reset frame"),
        }
    }
}

impl std::error::Error for ScreenCodecError {}

/// 스트림 머리에서 누구나 읽어야 하는 것(표시 크기). 나머지 바이트는 코덱의 것이다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScreenStreamSize {
    pub width: u32,
    pub height: u32,
}

/// 스트림 머리의 표시 크기 — 뷰어 net 이 선언한 상한과 견준다(디코더를 만들지 않는다).
pub fn screen_stream_size(stream_header: &[u8]) -> Result<ScreenStreamSize, ScreenCodecError> {
    let fixed = stream_header.get(..STREAM_HEADER_FIXED_BYTES).ok_or_else(|| ScreenCodecError::BadStreamHeader(format!("{} bytes is too short", stream_header.len())))?;
    if ![STREAM_HEADER_MAGIC, STREAM_HEADER_MAGIC_PROFILED, STREAM_HEADER_MAGIC_LARGE_BLOCK].iter().any(|magic| fixed[..4] == magic[..]) {
        return Err(ScreenCodecError::BadStreamHeader("not a stream of this screen codec".into()));
    }
    let (width, height) = (u32::from(u16::from_le_bytes([fixed[4], fixed[5]])), u32::from(u16::from_le_bytes([fixed[6], fixed[7]])));
    check_screen_edges(width, height).map_err(|_| ScreenCodecError::BadStreamHeader(format!("{width}x{height} is out of range")))?;
    Ok(ScreenStreamSize { width, height })
}

/// 스트림 머리를 끝까지 읽는다 — (표시 크기, 기둥 수, 프로필). `STC1` 은 코덱 인자가 0바이트, `STC2` 는 프로필 바이트 하나(1)뿐이다. `STC3` 은
/// 표시 크기에서 끝난다. 남는 바이트 · 모르는 프로필은 거절한다.
fn read_stream_header(stream_header: &[u8]) -> Result<(ScreenStreamSize, usize, ScreenCodecProfile), ScreenCodecError> {
    let size = screen_stream_size(stream_header)?;
    if &stream_header[..4] == STREAM_HEADER_MAGIC_LARGE_BLOCK {
        return match stream_header.len() - STREAM_HEADER_FIXED_BYTES {
            0 => Ok((size, 1, ScreenCodecProfile::LargeBlock)),
            rest => Err(ScreenCodecError::BadStreamHeader(format!("{rest} unknown parameter bytes"))),
        };
    }
    let (&column_count, parameters) =
        stream_header[STREAM_HEADER_FIXED_BYTES..].split_first().ok_or_else(|| ScreenCodecError::BadStreamHeader("missing the column count".into()))?;
    let profile = match (&stream_header[..4] == STREAM_HEADER_MAGIC, parameters) {
        (true, []) => ScreenCodecProfile::Screen,
        (true, rest) => return Err(ScreenCodecError::BadStreamHeader(format!("{} unknown parameter bytes", rest.len()))),
        (false, [STREAM_PROFILE_VIDEO]) => ScreenCodecProfile::Video,
        (false, rest) => return Err(ScreenCodecError::BadStreamHeader(format!("unknown profile bytes {rest:?}"))),
    };
    Ok((size, usize::from(column_count), profile))
}

/// 스트림 머리가 말하는 코덱 이름 — 실행 머리(`RemoteScreenStreamConfig.codec`)에 싣고, 뷰어는 머리와 이름이 맞는지 본다.
pub fn screen_stream_codec_name(stream_header: &[u8]) -> Result<&'static str, ScreenCodecError> {
    Ok(match read_stream_header(stream_header)?.2 {
        ScreenCodecProfile::Screen => SCREEN_CODEC_NAME,
        ScreenCodecProfile::Video => SCREEN_CODEC_VIDEO_NAME,
        ScreenCodecProfile::LargeBlock => SCREEN_CODEC_LARGE_BLOCK_NAME,
    })
}

fn check_screen_edges(width: u32, height: u32) -> Result<(), ScreenCodecError> {
    if (1..=SCREEN_EDGE_MAX).contains(&width) && (1..=SCREEN_EDGE_MAX).contains(&height) {
        return Ok(());
    }
    Err(ScreenCodecError::BadSize(format!("{width}x{height}")))
}

/// 화면 크기만큼의 버퍼를 잡되 못 잡으면 `Err` 로 돌려준다. 디코더는 남이 보낸 크기로 버퍼를 잡는다 — WASM(주소 4GiB)에서 할당 실패는
/// 패닉도 아닌 즉시 중단이라, 열기 · 초기화 장을 거절로 끝내려면 이 길로만 잡아야 한다.
pub(crate) fn try_filled_vec<T: Clone>(len: usize, value: T, what: &str) -> Result<Vec<T>, String> {
    let mut buffer = Vec::new();
    buffer.try_reserve_exact(len).map_err(|_| format!("cannot allocate {what} ({len} x {} bytes)", std::mem::size_of::<T>()))?;
    buffer.resize(len, value);
    Ok(buffer)
}

/// 안쪽 그림은 한 변이 16 이상이다 — 구조층의 창 탐색이 블록 주변 15x15 를 읽는다.
fn padded(edge: u32) -> usize {
    (edge as usize).next_multiple_of(SCREEN_BLOCK).max(2 * SCREEN_BLOCK)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EncodedScreenFrame {
    /// 뷰어가 가진 화면과 같다 — 보낼 바이트가 없다.
    Unchanged,
    /// 앞 장 위에 얹는 차이.
    Difference,
    /// 혼자 풀리는 장(초기화).
    Reset,
}

/// 부호기가 이 크기에 고르는 기둥 수(`screen_columns`) — 캡쳐 자식이 스레드 수를 정할 때 본다.
pub fn screen_codec_columns(width: u32, height: u32) -> usize {
    screen_columns::screen_column_count(padded(width), padded(height))
}

/// 기둥 하나의 부호기 — 채운 화면의 [left, left + width) 세로 띠를 혼자 부호화한다.
struct EncoderColumn {
    left: usize,
    width: usize,
    /// 기둥 폭 x 채운 높이의 0x00RRGGBB.
    picture: Vec<u32>,
    codec: difference::DifferenceEncoder,
    frame: Vec<u8>,
}

impl EncoderColumn {
    /// 1080p 한 장이 읽기 8MB · 쓰기 8MB 라 한 스레드로는 1ms 남짓이다 — 기둥의 인코더 스레드들로 줄 묶음씩 나눈다.
    /// `rows` 아래 줄은 그림에 있던 그대로 둔다. 아래 채움 줄은 마지막 줄까지 받았을 때만 다시 채운다.
    /// `compare` 면 줄마다 그림에 있는 값과 견줘 처음 다른 곳부터만 쓰고, 그림이 바뀐 블록 줄(`look`)을 돌려준다 — 부호기는 나머지 블록 줄을
    /// 원본과 견주지 않는다(장 끝마다 원본 = 그림이라 견줘도 바뀐 블록이 없다). 아래 채움 줄은 마지막 줄의 사본이라 앞 장도 화면 전체였고
    /// 높이가 8 을 넘으면 마지막 블록 줄 안에서 그 줄과 함께 바뀐다 — 부른 쪽은 그때만 켠다.
    /// `map`(바뀐 블록 지도에서 뽑은 블록 줄, `compare` 일 때만)이 false 인 블록 줄은 읽지도 쓰지도 않는다 — 그 줄은 그림에 있는 것과 같다는
    /// 것이 부른 쪽의 약속이다(디버그 빌드는 확인한다). 지도는 넓게 줄 수 있으니 지도에 있는 줄도 견줘서 실제로 다른 줄만 `look` 에 넣는다.
    fn store_bgra(&mut self, bgra: &[u8], size: ScreenStreamSize, rows: usize, compare: bool, map: Option<&[bool]>) -> Option<Vec<bool>> {
        debug_assert!(compare || map.is_none(), "a changed-block map without comparing against the picture");
        let (width, height) = (size.width as usize, size.height as usize);
        let (left, stride) = (self.left, self.width);
        let visible = (left + stride).min(width) - left;
        let padded_height = self.picture.len() / stride;
        let mut look = vec![false; padded_height / SCREEN_BLOCK];
        let row_groups: Vec<Mutex<(&mut [u32], &mut [bool])>> =
            self.picture[..rows * stride].chunks_mut(BGRA_ROWS_PER_JOB * stride).zip(look.chunks_mut(BGRA_ROWS_PER_JOB / SCREEN_BLOCK)).map(Mutex::new).collect();
        self.codec.threads().run(row_groups.len(), &|group| {
            let mut guard = row_groups[group].lock().unwrap_or_else(|e| e.into_inner());
            let (rows, look) = &mut *guard;
            let first_row = group * BGRA_ROWS_PER_JOB;
            for (offset, target) in rows.chunks_exact_mut(stride).enumerate() {
                let row = first_row + offset;
                let start = (row * width + left) * 4;
                let source = &bgra[start..start + visible * 4];
                if map.is_some_and(|map| !map[row / SCREEN_BLOCK]) {
                    debug_assert!(
                        first_differing_pixel(&target[..visible], source).is_none(),
                        "row {row} (columns {left}..{}) changed outside the changed-block map",
                        left + visible
                    );
                    continue;
                }
                let from = match compare {
                    false => 0,
                    true => match first_differing_pixel(&target[..visible], source) {
                        Some(from) => from,
                        None => continue,
                    },
                };
                look[offset / SCREEN_BLOCK] = true;
                store_bgra_row(&mut target[from..], &source[from * 4..], visible - from);
            }
        });
        drop(row_groups);
        if rows == height {
            for row in height..padded_height {
                self.picture.copy_within((height - 1) * stride..height * stride, row * stride);
            }
        }
        compare.then_some(look)
    }
}

pub struct ScreenEncoder {
    size: ScreenStreamSize,
    columns: Vec<EncoderColumn>,
    /// 기둥들을 동시에 띄우는 회차 — 기둥이 여럿이면 기둥들과 같은 풀의 바깥 레인이다. 그 일 안에서 기둥의 `run`(제 레인)을 부른다.
    column_threads: EncoderThreads,
    /// 기둥을 띄우는 차례(`screen_column_order`)
    column_order: Vec<usize>,
    has_picture: bool,
    /// 마지막으로 받은 그림이 화면 전체였다(첫 화면 띠 도중 · 새 인코더면 false) — 그림 견주기 · 바뀐 블록 지도는 그때만(`may_compare_with_picture`).
    picture_is_whole: bool,
    profile: ScreenCodecProfile,
}

impl ScreenEncoder {
    /// `threads` = 한 장을 나눠 부호화할 스레드 수의 상한(1 이상).
    pub fn new(width: u32, height: u32, threads: usize) -> Result<Self, ScreenCodecError> {
        Self::new_with_columns(width, height, threads, screen_codec_columns(width, height))
    }

    /// 기둥 수를 정해 연다 — 측정 도구 · 시험, 그리고 도우미가 [화면] 단계의 기둥 수 하한(크기로 고른 수보다 많을 때)으로 쓴다.
    #[doc(hidden)]
    pub fn new_with_columns(width: u32, height: u32, threads: usize, columns: usize) -> Result<Self, ScreenCodecError> {
        Self::new_with_profile(width, height, threads, columns, ScreenCodecProfile::Screen)
    }

    /// 프로필을 정해 연다 — 기둥 수는 `new_with_columns` 와 같다(크기로 고른 수는 `screen_codec_columns`).
    pub fn new_with_profile(width: u32, height: u32, threads: usize, columns: usize, profile: ScreenCodecProfile) -> Result<Self, ScreenCodecError> {
        check_screen_edges(width, height)?;
        let (padded_width, padded_height) = (padded(width), padded(height));
        if profile == ScreenCodecProfile::LargeBlock && padded_width * padded_height > LARGE_BLOCK_PIXELS_MAX {
            return Err(ScreenCodecError::BadSize(format!("{width}x{height} is too large for the large block profile")));
        }
        let edges = screen_columns::screen_column_edges(padded_width, columns, profile).ok_or_else(|| ScreenCodecError::BadSize(format!("{width}x{height} in {columns} columns")))?;
        let widths: Vec<usize> = edges.windows(2).map(|pair| pair[1] - pair[0]).collect();
        // 기둥들은 풀 하나를 나눠 쓴다: 바깥 레인의 일 하나가 기둥 하나를 끝까지 몰고, 기둥마다 제 레인이 있어 먼저 끝난 기둥의 스레드가 남은
        // 기둥의 일을 집는다. 스레드를 기둥마다 묶어 두면 몫이 적거나 가장 넓은(마지막) 기둥을 모두가 기다렸다 — 1080p 기둥 넷 7스레드를
        // 2 · 2 · 1 · 2 로 묶고 장당 47.9ms, 나눠 쓰고 37.4ms(2026-12-21 실측). 동시에 도는 스레드는 `threads` 를 넘지 않는다: 합이 코어를
        // 넘으면 파면 진행의 기다림이 코어를 다투어 크게 느려진다(4K 기둥 넷, 12코어에 묶고 기둥마다 셋 87ms, 넷 241ms, 여섯 153ms — 2026-12-17 실측).
        let pool = EncoderThreads::new(threads.max(1));
        let (column_threads, lanes) = if widths.len() == 1 {
            (EncoderThreads::new(1), vec![pool])
        } else {
            let lanes: Vec<EncoderThreads> = widths.iter().map(|_| pool.lane()).collect();
            (pool, lanes)
        };
        let columns: Vec<EncoderColumn> = edges
            .windows(2)
            .zip(lanes)
            .map(|(pair, lane)| {
                let column_width = pair[1] - pair[0];
                EncoderColumn {
                    left: pair[0],
                    width: column_width,
                    picture: vec![0; column_width * padded_height],
                    codec: difference::DifferenceEncoder::with_threads(column_width, padded_height, lane, profile),
                    frame: Vec::new(),
                }
            })
            .collect();
        Ok(Self { size: ScreenStreamSize { width, height }, column_threads, column_order: screen_columns::screen_column_order(&widths), columns, has_picture: false, picture_is_whole: false, profile })
    }

    /// 디코더를 만드는 데 필요한 것 전부. 이 인코더가 사는 동안 바뀌지 않는다.
    pub fn stream_header(&self) -> Vec<u8> {
        let magic = match self.profile {
            ScreenCodecProfile::Screen => STREAM_HEADER_MAGIC,
            ScreenCodecProfile::Video => STREAM_HEADER_MAGIC_PROFILED,
            ScreenCodecProfile::LargeBlock => STREAM_HEADER_MAGIC_LARGE_BLOCK,
        };
        let mut header = magic.to_vec();
        header.extend((self.size.width as u16).to_le_bytes());
        header.extend((self.size.height as u16).to_le_bytes());
        match self.profile {
            ScreenCodecProfile::Screen => header.push(self.columns.len() as u8),
            ScreenCodecProfile::Video => header.extend([self.columns.len() as u8, STREAM_PROFILE_VIDEO]),
            ScreenCodecProfile::LargeBlock => {}
        }
        header
    }

    /// 다음에 부호화하는 장부터 이 눈금을 쓴다(`SCREEN_QUALITY_FINEST` ~ `SCREEN_QUALITY_COARSEST`, 넘으면 자른다).
    pub fn set_quality(&mut self, quality: u8) {
        self.columns.iter_mut().for_each(|column| column.codec.set_quality(quality.min(SCREEN_QUALITY_COARSEST)));
    }

    /// 다음 장은 초기화 장이다 — 뷰어가 어긋났거나 새로 왔다. 초기화는 모든 기둥이 함께다.
    pub fn request_reset(&mut self) {
        self.columns.iter_mut().for_each(|column| column.codec.request_reset());
    }

    /// `bgra` = 표시 크기의 BGRA 한 장(행 간격 = 폭 × 4). `out` 은 비우고 쓴다.
    pub fn encode_bgra(&mut self, bgra: &[u8], out: &mut Vec<u8>) -> Result<EncodedScreenFrame, ScreenCodecError> {
        self.encode_bgra_rows(bgra, self.size.height, out)
    }

    /// 위쪽 `rows` 줄만 받아 부호화한다(`bgra` = 그 줄들, 행 간격 = 폭 × 4). 아래 줄은 그림 버퍼에 있던 그대로 — 처음엔 0(검정)이다.
    /// 실행의 첫 화면을 가로 띠로 나눠 내면(첫 장은 위쪽만 채운 초기화 장, 다음은 채운 줄을 늘린 차이 장) 인코드 · 전송 · 디코드가 겹쳐
    /// 위쪽이 먼저 보인다. 비트열은 보통 장 그대로다.
    pub fn encode_bgra_rows(&mut self, bgra: &[u8], rows: u32, out: &mut Vec<u8>) -> Result<EncodedScreenFrame, ScreenCodecError> {
        let (width, height) = (self.size.width as usize, self.size.height as usize);
        if !(1..=self.size.height).contains(&rows) || bgra.len() != width * rows as usize * 4 {
            return Err(ScreenCodecError::BadSize(format!("{} bytes of BGRA for {rows} of {width}x{height}", bgra.len())));
        }
        let compare = self.may_compare_with_picture(rows);
        self.has_picture = true;
        self.picture_is_whole = rows == self.size.height;
        Ok(self.encode_columns(Some((bgra, rows as usize, compare)), None, out))
    }

    /// 그림과 견줘 다른 곳만 옮겨도 되는가 — 바뀐 블록 지도도 이때만 쓴다(초기화를 기다리는 기둥은 `encode_columns` 가 뺀다).
    /// 앞 그림이 화면 전체가 아니면(새 인코더 · 첫 화면 띠 도중) 그림 아래쪽이 지난 장의 원본이 아니고, 한 변이 8 이하면 채운 줄 · 칸이
    /// 다음 블록에 있어 지도보다 넓다.
    fn may_compare_with_picture(&self, rows: u32) -> bool {
        let (width, height) = (self.size.width as usize, self.size.height as usize);
        self.picture_is_whole && rows == self.size.height && width > SCREEN_BLOCK && height > SCREEN_BLOCK
    }

    /// `encode_bgra` 와 같고, `changed` = 마지막으로 넘긴 그림 뒤로 바뀌었을 수 있는 8x8 블록이다 — 블록 줄마다 ceil(ceil(폭 / 8) / 32) 개의
    /// u32, 블록 열 bx 는 단어 bx / 32 의 비트 bx % 32. 기둥마다 지도에 바뀐 블록이 하나도 없는 블록 줄은 옮기지도 견주지도 않는다 —
    /// 장 끝마다 원본 = 그림이고 그 줄은 이번 그림도 같으니, 옮겨도 그대로고 견줘도 바뀐 블록이 없다. 그래서 비트열은 `encode_bgra` 와
    /// 바이트까지 같다(`changed_blocks_tests.rs`).
    /// 계약: 지도에서 0 인 블록은 마지막으로 넘긴 그림과 rgb 가 같아야 한다. 어기면 틀린 그림이 나간다(디버그 빌드는 옮기지 않는 줄을 견줘
    /// 패닉한다). 바뀌지 않은 블록까지 넓게 준 것은 괜찮다. 지도를 쓸 수 없는 때는 무시하고 전부 견준다 — 초기화 장, 앞 그림이 화면 전체가
    /// 아님(새 인코더 · 첫 화면 띠 도중), 한 변이 8 이하(채운 그림이 지도보다 넓다), 길이가 맞지 않는 지도.
    pub fn encode_bgra_changed(&mut self, bgra: &[u8], changed: &[u32], out: &mut Vec<u8>) -> Result<EncodedScreenFrame, ScreenCodecError> {
        let (width, height) = (self.size.width as usize, self.size.height as usize);
        if bgra.len() != width * height * 4 {
            return Err(ScreenCodecError::BadSize(format!("{} bytes of BGRA for {width}x{height}", bgra.len())));
        }
        let compare = self.may_compare_with_picture(self.size.height);
        let usable = compare && changed.len() == changed_block_words_per_row(width) * height.div_ceil(SCREEN_BLOCK);
        self.has_picture = true;
        self.picture_is_whole = true;
        Ok(self.encode_columns(Some((bgra, height, compare)), usable.then_some(changed), out))
    }

    /// 마지막으로 받은 그림을 초기화 장으로 다시 낸다(화면이 멈춰 새 그림이 없을 때의 초기화). 받은 그림이 없으면 `Unchanged`.
    pub fn encode_last_picture_as_reset(&mut self, out: &mut Vec<u8>) -> EncodedScreenFrame {
        out.clear();
        if !self.has_picture {
            return EncodedScreenFrame::Unchanged;
        }
        self.request_reset();
        self.encode_columns(None, None, out)
    }

    /// 기둥들을 동시에 부호화해 한 장으로 잇는다. `bgra` 가 없으면 기둥마다 들고 있는 그림을 다시 쓴다. 셋째 값 = 그림과 견줘 바뀐 블록 줄만
    /// 부호기가 견주게 해도 되는가(`may_compare_with_picture`). `changed` = 쓸 수 있다고 확인한 바뀐 블록 지도(`encode_bgra_changed`, 셋째 값이
    /// 참일 때만).
    fn encode_columns(&mut self, bgra: Option<(&[u8], usize, bool)>, changed: Option<&[u32]>, out: &mut Vec<u8>) -> EncodedScreenFrame {
        let size = self.size;
        let words_per_row = changed_block_words_per_row(size.width as usize);
        let cells: Vec<Mutex<(&mut EncoderColumn, EncodedScreenFrame)>> = self.columns.iter_mut().map(|column| Mutex::new((column, EncodedScreenFrame::Unchanged))).collect();
        let order = &self.column_order;
        self.column_threads.run(cells.len(), &|job| {
            // 기둥을 모는 스레드가 회차 밖에서 혼자 하는 시간 — 회차의 일 · 기다림은 그 안에서 제 갈래로 옮겨 간다
            #[cfg(feature = "thread-accounting")]
            let _serial = thread_accounting::enter(thread_accounting::Category::Serial(order[job]));
            let mut cell = cells[order[job]].lock().unwrap_or_else(|e| e.into_inner());
            let (column, kind) = &mut *cell;
            // 초기화 장은 직전 원본이 0 이라 그림과 같지 않고 지도도 맞지 않는다
            let compare = bgra.is_some_and(|(_, _, compare)| compare) && !column.codec.reset_pending();
            let map = changed.filter(|_| compare).map(|changed| changed_block_rows(changed, words_per_row, column.left / SCREEN_BLOCK..(column.left + column.width) / SCREEN_BLOCK));
            if map.as_deref().is_some_and(|map| !map.contains(&true)) {
                // 지도에 이 기둥의 바뀐 블록이 없다 — 그림 옮기기 · 견주기 · 회차 없이 "바뀌지 않음". 디버그 빌드는 그래도 줄마다 그림과 같은지
                // 견줘 계약 위반(기둥 전체 0 인 틀린 지도가 가장 흔할 꼴)에 패닉한다 — 모든 줄이 지도 밖이라 store_bgra 는 그림을 바꾸지 않고 단언만 한다
                if cfg!(debug_assertions) {
                    if let Some((bgra, rows, _)) = bgra {
                        column.store_bgra(bgra, size, rows, compare, map.as_deref());
                    }
                }
                *kind = column.codec.unchanged_without_looking(&mut column.frame);
                return;
            }
            let look = bgra.and_then(|(bgra, rows, _)| column.store_bgra(bgra, size, rows, compare, map.as_deref()));
            *kind = column.codec.encode_looking(&column.picture, &mut column.frame, look.as_deref());
        });
        let kinds: Vec<EncodedScreenFrame> = cells.into_iter().map(|cell| cell.into_inner().unwrap_or_else(|e| e.into_inner()).1).collect();
        out.clear();
        if kinds.iter().all(|&kind| kind == EncodedScreenFrame::Unchanged) {
            return EncodedScreenFrame::Unchanged;
        }
        // 바뀌지 않은 기둥의 `frame` 은 부호기가 비워 두었다 — 길이 0 으로 나간다
        let parts: Vec<&[u8]> = self.columns.iter().map(|column| column.frame.as_slice()).collect();
        screen_columns::join_column_frames(&parts, out);
        if kinds.contains(&EncodedScreenFrame::Reset) {
            EncodedScreenFrame::Reset
        } else {
            EncodedScreenFrame::Difference
        }
    }

    /// 부호기의 복원 화면(표시 크기 0x00RRGGBB) — 복호기의 `picture` 와 견준다.
    #[cfg(test)]
    pub(crate) fn reconstructed_picture(&self) -> Vec<u32> {
        let (width, height) = (self.size.width as usize, self.size.height as usize);
        let mut out = vec![0; width * height];
        for column in &self.columns {
            copy_column_rows(&mut out, width, height, column.left, column.width, column.codec.canvas());
        }
        out
    }
}

fn changed_block_words_per_row(width: usize) -> usize {
    width.div_ceil(SCREEN_BLOCK).div_ceil(32)
}

/// 바뀐 블록 지도에서 블록 열 `blocks` 안에 바뀐 블록이 있는 블록 줄.
fn changed_block_rows(changed: &[u32], words_per_row: usize, blocks: std::ops::Range<usize>) -> Vec<bool> {
    changed.chunks_exact(words_per_row).map(|row| blocks.clone().any(|bx| row[bx / 32] >> (bx % 32) & 1 != 0)).collect()
}

/// BGRA 를 옮길 때 일 하나가 맡는 줄 수(1080p 에서 68개 — 스레드 여덟이 고르게 나눈다).
const BGRA_ROWS_PER_JOB: usize = 16;

/// BGRA 한 줄 → 0x00RRGGBB, 오른쪽 채움은 마지막 화소를 되풀이. 바이트 넷을 그대로 읽고 알파만 지워 컴파일러가 벡터로 묶는다.
fn store_bgra_row(target: &mut [u32], source: &[u8], width: usize) {
    for (pixel, bgra) in target[..width].iter_mut().zip(source.chunks_exact(4)) {
        *pixel = u32::from_le_bytes([bgra[0], bgra[1], bgra[2], bgra[3]]) & 0x00FF_FFFF;
    }
    let edge = target[width - 1];
    target[width..].fill(edge);
}

/// 그림 줄과 BGRA 줄(알파 빼고)이 처음 다른 화소, 8칸 단위로 내림 — 같으면 None. 8칸은 갈래 없이 모아 견줘 컴파일러가 벡터로 묶는다.
fn first_differing_pixel(target: &[u32], source: &[u8]) -> Option<usize> {
    let chunk_differs = |(pixels, bgra): (&[u32], &[u8])| pixels.iter().zip(bgra.chunks_exact(4)).fold(0, |acc, (&p, b)| acc | (p ^ (u32::from_le_bytes([b[0], b[1], b[2], b[3]]) & 0x00FF_FFFF))) != 0;
    target.chunks(8).zip(source.chunks(32)).position(chunk_differs).map(|chunk| chunk * 8)
}

/// 기둥 캔버스(폭 `column_width`)의 표시 영역을 화면 크기 그림 `out` 의 제자리에 옮긴다. 캔버스가 없으면(할당 실패) 그대로 둔다.
fn copy_column_rows(out: &mut [u32], width: usize, height: usize, left: usize, column_width: usize, canvas: &[u32]) {
    let visible = (left + column_width).min(width) - left;
    if canvas.len() < height * column_width {
        return;
    }
    for (target, source) in out.chunks_exact_mut(width).zip(canvas.chunks_exact(column_width)) {
        target[left..left + visible].copy_from_slice(&source[..visible]);
    }
}

/// 기둥 하나의 복호기.
struct DecoderColumn {
    /// 장 안에서 몇 번째 기둥인가
    index: usize,
    left: usize,
    width: usize,
    codec: difference::DifferenceDecoder,
}

pub struct ScreenDecoder {
    size: ScreenStreamSize,
    column_count: usize,
    /// 맡은 기둥들 — 전부이거나(`new`) 하나다(`for_column`).
    columns: Vec<DecoderColumn>,
    rects: Vec<ScreenRect>,
    /// `rects` 마다 그 사각형을 낸 기둥(`columns` 안 번호)
    rect_columns: Vec<usize>,
    column_rects: Vec<ScreenRect>,
    needs_reset: bool,
}

impl ScreenDecoder {
    /// 모든 기둥을 차례로 푸는 복호기(시험 · 측정 · 네이티브용).
    pub fn new(stream_header: &[u8]) -> Result<Self, ScreenCodecError> {
        Self::open(stream_header, None)
    }

    /// 기둥 `column` 하나만 맡는 복호기 — 뷰어는 기둥마다 Worker 하나로 이것을 연다. 장은 통째로 받고 제 구간만 푼다(부른 쪽이 장의
    /// 모양을 몰라도 되게). 사각형은 화면 좌표다.
    pub fn for_column(stream_header: &[u8], column: usize) -> Result<Self, ScreenCodecError> {
        Self::open(stream_header, Some(column))
    }

    fn open(stream_header: &[u8], only: Option<usize>) -> Result<Self, ScreenCodecError> {
        let (size, column_count, profile) = read_stream_header(stream_header)?;
        let (padded_width, padded_height) = (padded(size.width), padded(size.height));
        if profile == ScreenCodecProfile::LargeBlock && padded_width * padded_height > LARGE_BLOCK_PIXELS_MAX {
            return Err(ScreenCodecError::BadStreamHeader(format!("{}x{} is too large for the large block profile", size.width, size.height)));
        }
        let edges = screen_columns::screen_column_edges(padded_width, column_count, profile)
            .ok_or_else(|| ScreenCodecError::BadStreamHeader(format!("{}x{} cannot be cut into {column_count} columns", size.width, size.height)))?;
        if let Some(column) = only.filter(|&column| column >= column_count) {
            return Err(ScreenCodecError::BadStreamHeader(format!("column {column} of {column_count}")));
        }
        let mut columns = Vec::new();
        for (index, pair) in edges.windows(2).enumerate().filter(|(index, _)| only.is_none_or(|column| column == *index)) {
            let width = pair[1] - pair[0];
            columns.push(DecoderColumn { index, left: pair[0], width, codec: difference::DifferenceDecoder::new(width, padded_height, profile)? });
        }
        Ok(Self { size, column_count, columns, rects: Vec::new(), rect_columns: Vec::new(), column_rects: Vec::new(), needs_reset: true })
    }

    pub fn size(&self) -> ScreenStreamSize {
        self.size
    }

    /// 성공하면 `changed_rects()` 가 바뀐 자리(맡은 기둥 안)다. 실패하면 화면은 쓸 수 없고 초기화 장을 청해야 한다 — 기둥 하나라도
    /// 못 풀면 장 전체가 실패다.
    pub fn decode(&mut self, frame: &[u8]) -> Result<(), ScreenCodecError> {
        self.rects.clear();
        self.rect_columns.clear();
        let (parts, reset) = match screen_columns::split_column_frame(frame, self.column_count) {
            Ok(split) => split,
            Err(_) if self.needs_reset => return Err(ScreenCodecError::NeedsReset),
            Err(why) => {
                self.needs_reset = true;
                return Err(ScreenCodecError::BadFrame(why));
            }
        };
        if self.needs_reset && !reset {
            return Err(ScreenCodecError::NeedsReset);
        }
        let Self { size, columns, rects, rect_columns, column_rects, .. } = self;
        for (position, column) in columns.iter_mut().enumerate() {
            let part = parts[column.index];
            if part.is_empty() {
                continue;
            }
            match column.codec.decode(part) {
                Ok(changed) => {
                    let visible = ScreenStreamSize { width: ((column.left + column.width).min(size.width as usize) - column.left) as u32, height: size.height };
                    rects::merge_changed_blocks(changed, SCREEN_BLOCK, column.width / SCREEN_BLOCK, visible, column_rects);
                    rects.extend(column_rects.iter().map(|rect| ScreenRect { x: rect.x + column.left as u32, ..*rect }));
                    rect_columns.resize(rects.len(), position);
                }
                Err(why) => {
                    rects.clear();
                    rect_columns.clear();
                    self.needs_reset = true;
                    return Err(ScreenCodecError::BadFrame(why));
                }
            }
        }
        self.needs_reset = false;
        Ok(())
    }

    /// 마지막 `decode` 가 바꾼 자리 — 표시 크기 안으로 자른, 서로 겹치지 않는 사각형(화면 좌표).
    pub fn changed_rects(&self) -> &[ScreenRect] {
        &self.rects
    }

    /// `changed_rects()` 의 화소를 차례로 이어 붙인 RGBA(행 사이 빈틈 없음) — 뷰어가 텍스처에 올리는 모양 그대로다. `out` 은 비우고 쓴다.
    pub fn changed_rects_rgba(&self, out: &mut Vec<u8>) {
        out.clear();
        for (rect, &position) in self.rects.iter().zip(&self.rect_columns) {
            let column = &self.columns[position];
            let canvas = column.codec.canvas();
            let x = rect.x as usize - column.left;
            for row in rect.y as usize..(rect.y + rect.height) as usize {
                let start = row * column.width + x;
                // 0x00RRGGBB → 메모리 순서 R G B A
                out.extend(canvas[start..start + rect.width as usize].iter().flat_map(|&pixel| (pixel.swap_bytes() >> 8 | 0xFF00_0000).to_le_bytes()));
            }
        }
    }

    /// 기둥 하나만 맡은 복호기(`for_column`)의 캔버스 — (기둥 왼쪽 x, 행 간격 = 기둥 폭, 화소 0x00RRGGBB). `changed_rects()` 의 화소를
    /// RGBA 로 바꿔 한 번 더 쓰지 않고 그대로 옮겨 가는 쪽(뷰어 Worker)이 읽는다. 기둥이 여럿이면 None. 초기화 장을 아직 못 풀었으면 비었다.
    pub fn column_canvas(&self) -> Option<(usize, usize, &[u32])> {
        match self.columns.as_slice() {
            [column] => Some((column.left, column.width, column.codec.canvas())),
            _ => None,
        }
    }

    /// 지금 화면 전체(표시 크기, 0x00RRGGBB, 행 간격 = 폭)를 베낀다 — 시험 · 도구용. 맡지 않은 기둥 자리는 0 이다.
    pub fn picture(&self) -> Vec<u32> {
        let (width, height) = (self.size.width as usize, self.size.height as usize);
        let mut out = vec![0; width * height];
        for column in &self.columns {
            copy_column_rows(&mut out, width, height, column.left, column.width, column.codec.canvas());
        }
        out
    }
}

#[cfg(test)]
mod bitstream_fixed_vectors;
#[cfg(test)]
mod changed_blocks_tests;
#[cfg(test)]
mod changed_blocks_equality_audit;
#[cfg(test)]
mod decoder_fuzzing;
#[cfg(test)]
mod speed_probe;
#[cfg(test)]
mod tests;
