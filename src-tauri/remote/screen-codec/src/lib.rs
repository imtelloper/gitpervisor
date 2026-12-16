//! 자체 화면 코덱 gsc1 — 뷰어가 가진 화면과 지금 화면의 차이만 보낸다. 설계 · 비트열 명세 · 지킬 규칙은 DOCS/remote-screen-codec-design.md.
//!
//! 이 파일은 바깥이 쓰는 겉면이다: 크기 맞추기(8의 배수로 채움), BGRA 입력, 스트림 머리, 바뀐 사각형. 압축은 `difference` 가 한다.
//! 디코더는 어떤 바이트를 받아도 패닉하지 않고 `Err` 로 답한다 — 인코더와 어긋났으면 부른 쪽이 초기화 장(reset)을 청한다.

mod binary_range_coder;
mod difference;
mod encoder_threads;
mod exact_layer;
mod initial_probability_table;
mod reconstruction_hash;
mod rects;
mod structure_hash;
mod structure_layer;
mod structure_search;
mod transform_coefficients;
mod transform_kernels;
mod transform_layer;
mod transform_search;
#[cfg(target_arch = "wasm32")]
mod wasm_abi;

pub use rects::ScreenRect;

use std::sync::Mutex;

#[doc(hidden)]
pub use difference::ScreenEncoderStages;

/// 마지막으로 부호화한 장의 단계별 시간 · 층별 바이트 — 측정 도구와 앱 로그용.
#[doc(hidden)]
pub fn screen_encoder_last_stages(encoder: &ScreenEncoder) -> ScreenEncoderStages {
    encoder.codec.last_stages()
}

/// `Hello.screenCodecs` · 영상 스트림 머리에 실리는 이름. 비트열이 바뀌면 이름을 올린다(gsc2 …) — 옛 이름의 뜻은 바꾸지 않는다.
pub const SCREEN_CODEC_NAME: &str = "gsc1";
/// 한 변의 상한(화소).
pub const SCREEN_EDGE_MAX: u32 = 8192;
/// 화질 눈금 — 작을수록 좋다. 글자 · 단색은 어느 눈금에서도 대개 무손실이고, 사진 · 영상 조각만 거칠어진다.
pub const SCREEN_QUALITY_FINEST: u8 = 0;
pub const SCREEN_QUALITY_COARSEST: u8 = 63;

/// 안쪽 그림은 이 배수로 채운다(오른쪽 · 아래 가장자리 화소를 되풀이).
const SCREEN_BLOCK: usize = 8;
const STREAM_HEADER_MAGIC: &[u8; 4] = b"GSC1";
const STREAM_HEADER_FIXED_BYTES: usize = 8;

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
    if &fixed[..4] != STREAM_HEADER_MAGIC {
        return Err(ScreenCodecError::BadStreamHeader("not a gsc1 stream".into()));
    }
    let (width, height) = (u32::from(u16::from_le_bytes([fixed[4], fixed[5]])), u32::from(u16::from_le_bytes([fixed[6], fixed[7]])));
    check_screen_edges(width, height).map_err(|_| ScreenCodecError::BadStreamHeader(format!("{width}x{height} is out of range")))?;
    Ok(ScreenStreamSize { width, height })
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

pub struct ScreenEncoder {
    size: ScreenStreamSize,
    /// 채운 크기의 0x00RRGGBB.
    picture: Vec<u32>,
    has_picture: bool,
    codec: difference::DifferenceEncoder,
}

impl ScreenEncoder {
    /// `threads` = 한 장을 나눠 부호화할 스레드 수의 상한(1 이상).
    pub fn new(width: u32, height: u32, threads: usize) -> Result<Self, ScreenCodecError> {
        check_screen_edges(width, height)?;
        Ok(Self {
            size: ScreenStreamSize { width, height },
            picture: vec![0; padded(width) * padded(height)],
            has_picture: false,
            codec: difference::DifferenceEncoder::new(padded(width), padded(height), threads.max(1)),
        })
    }

    /// 디코더를 만드는 데 필요한 것 전부. 이 인코더가 사는 동안 바뀌지 않는다.
    pub fn stream_header(&self) -> Vec<u8> {
        let mut header = STREAM_HEADER_MAGIC.to_vec();
        header.extend((self.size.width as u16).to_le_bytes());
        header.extend((self.size.height as u16).to_le_bytes());
        header.extend(self.codec.parameters());
        header
    }

    /// 다음에 부호화하는 장부터 이 눈금을 쓴다(`SCREEN_QUALITY_FINEST` ~ `SCREEN_QUALITY_COARSEST`, 넘으면 자른다).
    pub fn set_quality(&mut self, quality: u8) {
        self.codec.set_quality(quality.min(SCREEN_QUALITY_COARSEST));
    }

    /// 다음 장은 초기화 장이다 — 뷰어가 어긋났거나 새로 왔다.
    pub fn request_reset(&mut self) {
        self.codec.request_reset();
    }

    /// `bgra` = 표시 크기의 BGRA 한 장(행 간격 = 폭 × 4). `out` 은 비우고 쓴다.
    pub fn encode_bgra(&mut self, bgra: &[u8], out: &mut Vec<u8>) -> Result<EncodedScreenFrame, ScreenCodecError> {
        let (width, height) = (self.size.width as usize, self.size.height as usize);
        if bgra.len() != width * height * 4 {
            return Err(ScreenCodecError::BadSize(format!("{} bytes of BGRA for {width}x{height}", bgra.len())));
        }
        let stride = padded(self.size.width);
        // 1080p 한 장이 읽기 8MB · 쓰기 8MB 라 한 스레드로는 1ms 남짓이다 — 인코더 스레드들로 줄 묶음씩 나눈다
        let row_groups: Vec<Mutex<&mut [u32]>> = self.picture[..height * stride].chunks_mut(BGRA_ROWS_PER_JOB * stride).map(Mutex::new).collect();
        self.codec.threads().run(row_groups.len(), &|group| {
            let mut rows = row_groups[group].lock().unwrap_or_else(|e| e.into_inner());
            let first_row = group * BGRA_ROWS_PER_JOB;
            for (target, source) in rows.chunks_exact_mut(stride).zip(bgra[first_row * width * 4..].chunks_exact(width * 4)) {
                store_bgra_row(target, source, width);
            }
        });
        for row in height..padded(self.size.height) {
            self.picture.copy_within((height - 1) * stride..height * stride, row * stride);
        }
        self.has_picture = true;
        Ok(self.codec.encode(&self.picture, out))
    }

    /// 마지막으로 받은 그림을 초기화 장으로 다시 낸다(화면이 멈춰 새 그림이 없을 때의 초기화). 받은 그림이 없으면 `Unchanged`.
    pub fn encode_last_picture_as_reset(&mut self, out: &mut Vec<u8>) -> EncodedScreenFrame {
        out.clear();
        if !self.has_picture {
            return EncodedScreenFrame::Unchanged;
        }
        self.codec.request_reset();
        self.codec.encode(&self.picture, out)
    }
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

pub struct ScreenDecoder {
    size: ScreenStreamSize,
    codec: difference::DifferenceDecoder,
    rects: Vec<ScreenRect>,
    needs_reset: bool,
}

impl ScreenDecoder {
    pub fn new(stream_header: &[u8]) -> Result<Self, ScreenCodecError> {
        let size = screen_stream_size(stream_header)?;
        let codec = difference::DifferenceDecoder::new(padded(size.width), padded(size.height), &stream_header[STREAM_HEADER_FIXED_BYTES..])?;
        Ok(Self { size, codec, rects: Vec::new(), needs_reset: true })
    }

    pub fn size(&self) -> ScreenStreamSize {
        self.size
    }

    /// 성공하면 `pixels()` 가 새 화면이고 `changed_rects()` 가 바뀐 자리다. 실패하면 화면은 쓸 수 없고 초기화 장을 청해야 한다.
    pub fn decode(&mut self, frame: &[u8]) -> Result<(), ScreenCodecError> {
        self.rects.clear();
        if self.needs_reset && !difference::frame_is_reset(frame) {
            return Err(ScreenCodecError::NeedsReset);
        }
        match self.codec.decode(frame) {
            Ok(changed) => {
                self.needs_reset = false;
                rects::merge_changed_blocks(changed, SCREEN_BLOCK, padded(self.size.width) / SCREEN_BLOCK, self.size, &mut self.rects);
                Ok(())
            }
            Err(why) => {
                self.needs_reset = true;
                Err(ScreenCodecError::BadFrame(why))
            }
        }
    }

    /// 마지막 `decode` 가 바꾼 자리 — 표시 크기 안으로 자른, 서로 겹치지 않는 사각형.
    pub fn changed_rects(&self) -> &[ScreenRect] {
        &self.rects
    }

    /// 0x00RRGGBB 화소와 행 간격(화소). 행 간격은 표시 폭보다 클 수 있다.
    pub fn pixels(&self) -> (&[u32], usize) {
        (self.codec.canvas(), padded(self.size.width))
    }
}

#[cfg(test)]
mod bitstream_fixed_vectors;
#[cfg(test)]
mod decoder_fuzzing;
#[cfg(test)]
mod tests;
