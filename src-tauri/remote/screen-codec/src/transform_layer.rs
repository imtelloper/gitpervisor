//! 변환층 — 사진 · 영상 조각을 손실 부호화한다. 이 파일은 문법 · 복원 · 디블로킹 · 복호기다(결정은 `transform_search`).
//!
//! 도구는 전부 2006년 이전 공개(MPEG-4 Visual · H.263 급): 8x8 · 16x16 정수 DCT(인터 밝기 8x8 은 4x4 넷으로 나눌 수 있다 — 가변 블록
//! 크기 DCT, Chen 1989 · Vaisey · Gersho 1992), 균일 데드존 양자화, MPEG-4 식 DC 예측, 16x16 1/4 화소 움직임 보상(밝기는 MPEG-4 8탭,
//! 색은 MB 마다 8탭 또는 쌍선형을 명시 — 적응 보간 필터, Wedi 2002), H.263 중앙값 벡터 예측, H.263 Annex J 디블로킹, 블록 밝기 보상 a·ref + b
//! (Kamikura 1998 · Gilge 1988 — 배율 a 는 1/64 단위, 오프셋 b 는 `WEIGHT_OFFSET_UNIT` 단위, 부호는 적응 비트), 양자화 간격은 MPEG-2 비선형 눈금(ISO/IEC 13818-2:1994 표 7-6) 식.
//! 색은 BT.709 YCbCr(x4 정밀도, 정수) 4:4:4 이고 색 평면은 늘 16x16 변환이다. 참조는 YCbCr 평면으로 들고 있고 바뀐 MB 만 다시 읽는다.
//!
//! 장 벡터 목록: 변환층 앞에 이 장에서 많이 쓰는 벡터를 최대 넷 명시로 싣고, 인터 MB 는 벡터를 [목록에서?] 다음 목록 번호(고정 길이
//! 이진 나무) 또는 예측 벡터와의 차로 쓴다 — MPEG-4 Visual(ISO/IEC 14496-2, 1999)의 전역 움직임 보상처럼 장 하나에 지배 움직임을
//! 한 번 싣는 생각이다. 벡터를 이웃에서 말없이 물려받지는 않는다. 인터 MB 는 벡터 뒤에 [잔차 있음?] 한 비트를 쓰고 없으면 거기서 끝난다
//! (H.263(1996)의 COD · CBP 와 같은 정보). 인터 MB 는 벡터 하나 대신 8x8 밝기 칸마다 벡터 넷을 쓸 수 있다(MPEG-4 Visual 1999 의
//! 4MV — 색 평면도 4:4:4 라 같은 칸에 같은 벡터다). 칸 벡터의 예측은 왼쪽 · 위 · 오른쪽 위(넷째 칸은 왼쪽 위) 칸 벡터의 중앙값이다.
//! 인터 MB 의 벡터(넷이면 넷 중 하나라도)에 부화소 몫이 있으면 벡터 뒤에 [색 8탭?] 한 비트(0 = 쌍선형)를 쓴다. 잔차가 있는 인터 MB 의
//! 8x8 배치에서는 밝기 8x8 블록마다 계수 앞에 [4x4 넷?] 한 비트(문맥 = 같은 MB 의 앞 블록이 나뉘었나)를 쓰고, 나뉘었으면 4x4 넷의
//! 계수를 차례로 쓴다(크기 문맥은 8x8 의 같은 주파수 자리, `ZIGZAG4_TO_ZIGZAG8`).
//!
//! 앞 장 참조(H.263 부속 U(2000) · Wiegand · Zhang · Girod 1999 의 긴 기간 움직임 보상): 장 머리 [앞 장 참조?] 가 1 인 장은 인터 MB 마다
//! [화면내?] 다음에 참조 번호 0..=3 을 쓴다(깊이 2 고정 이진 나무, 마디 문맥 = 왼쪽 MB 가 쓴 참조 번호 그대로). 참조 0 은 지금의 참조
//! 평면, 참조 k(≥ 1)는 구조층이 들고 있는 나이 k 의 복원 화면(RGB)이다 — 변환층이 따로 앞 장 평면을 들거나 밀지 않는다. 참조 k 의 MB 는
//! 정수 화소 벡터 하나만 쓴다(밝기 보상 · 칸 벡터 넷 플래그가 없고, 1/4 화소 몫이 있으면 손상이다). 예측 = 그 화면의 (x0 + dx, y0 + dy)
//! 16x16 을 화면 안으로 잘라 읽어 YCbCr 로 바꾼 것. skip 은 늘 참조 0 의 0 벡터다. 두 참조를 섞지 않는다.
//!
//! 동영상 프로필(스트림 머리가 정한다 — `ScreenCodecProfile::Video`)의 변환층은 색이 4:2:0 이다(H.261(1990) · MPEG-1(1993)의 표본).
//! 캔버스 · 무손실층 · 구조층 · 복원 해시는 그대로 4:4:4 RGB 이고, 변환층만 밝기 전 해상도 + 색 가로 · 세로 반의 평면을 든다(MB 하나 =
//! 밝기 16x16 + 색 8x8 둘). 화면 프로필과 다른 것은 아래뿐이다.
//! - 색은 평면마다 8x8 변환 하나. 계수 문법은 밝기 8x8 과 같은 꼴이고 문맥 종류는 색(3)의 칸을 쓴다(이 프로필에는 색 16x16 이 없다).
//! - [색 8탭?] 비트가 없다. 색 예측은 늘 색 격자 1/4 화소 쌍선형(`interpolate_bilinear8`, 가중 합 16)이다.
//! - 색 벡터 = 밝기 벡터 ÷ 2(H.263(1996)), 칸 벡터 넷인 MB 는 네 벡터 합 ÷ 8 의 색 벡터 하나(H.263 부속 F(1996)의 꼴) — `chroma_vector`.
//! - 캔버스(RGB)에서 참조로 오는 MB(다른 층이 바꾼 MB, 앞 장 참조 k ≥ 1 의 예측)는 화소마다 YCbCr 로 바꾼 뒤 색을 2x2 평균으로 내린다
//!   (`subsample_chroma`). 변환 MB 를 캔버스에 쓸 때는 MB 안에서 색을 올린 뒤(`upsample_chroma`) RGB 로 바꾼다.
//! - 디블로킹: 색은 MB 경계(= 색 8x8 경계)만, 세기 · 식은 같다. 화면내 DC 예측: 색 8x8 의 이웃 = 왼쪽 · 왼위 · 위 MB 의 색 블록.
//! - 초기화 장의 시작 확률 표가 따로다(`transform_initial_probabilities_video.bin`).
//!
//! 변환층 바이트: [앞 장 참조? u8 0 · 1][목록 수 u8][목록마다 x i16 LE, y i16 LE(1/4 화소)][띠 머리(`put_transform_band_header`)][띠마다 범위 부호].
//! 띠는 모두 같은 확률 시작값에서 출발한다: 보통 장은 앞 장이 끝났을 때(화면 순서로 마지막 띠의 끝) 상태, 초기화 장은 코드에 박은
//! 고정 초기 표(`transform_initial_probabilities.bin` — JPEG(1992) 부록 K 의 표준 표처럼 견본 장면 첫 장의 빈도로 만든 것).

use crate::binary_range_coder::{BinaryCoder, RangeDecoder};
use crate::encoder_threads::EncoderThreads;
use crate::transform_coefficients::*;
use crate::transform_kernels::*;
use crate::try_filled_vec;
use std::ops::Range;
use std::sync::Mutex;

/// 양자화 간격(x4 화소 영역, 1/16 단위). 구간마다 증분이 2배가 되고 한 옥타브에 8칸 — q 0..=63 → 8비트 영역 간격 0.5 .. 112.
pub(crate) const TRANSFORM_STEP: [i32; 64] = {
    let mut t = [0i32; 64];
    let mut v = 32i32;
    let mut q = 0;
    while q < 64 {
        t[q] = v;
        let mut p = 1;
        while p * 2 <= v {
            p *= 2;
        }
        v += p / 8;
        q += 1;
    }
    t
};
pub(crate) const TRANSFORM_Q_MAX: u8 = 63;

/// 가로 띠 하나가 맡는 MB 의 최소 수와 띠 수 상한 — 띠마다 확률이 장 시작 상태로 돌아가고 띠 위쪽 이웃을 못 보는 손해를
/// 띠 하나의 일이 충분히 클 때만 치른다. 상한은 8 스레드 인코더가 다 쓸 수 있는 수다(1080p 전체가 변환이면 띠 여덟).
pub(crate) const TRANSFORM_BAND_MIN_MACROBLOCKS: usize = 960;
pub(crate) const TRANSFORM_BANDS_MAX: usize = 8;
/// 띠 하나에 필요한 이 장의 추정 변환 바이트. 띠 하나를 더 두면 시작 확률에서 다시 배우는 값을 치르므로, 범위 부호화가
/// 짧은 장(작은 변환)은 띠를 덜 나눈다.
pub(crate) const TRANSFORM_BAND_MIN_ESTIMATED_BYTES: u64 = 16 * 1024;

/// 벡터가 화면 밖으로 나갈 수 있는 한계(참조 여백 40 안).
const VECTOR_OUTSIDE_LIMIT: i32 = 32;
/// 벡터 성분의 절대값 상한(1/4 화소) — 문법이 받는 값의 한계다. 화면 안을 가리키는지는 MB 마다 따로 본다.
const VECTOR_COMPONENT_MAX: i32 = 1 << 14;
/// 참조 번호의 수(참조 0 + 구조층의 나이 1..=3) — 번호가 깊이 2 의 이진 나무에 꼭 맞는다.
pub(crate) const TRANSFORM_REFERENCES_MAX: usize = crate::structure_layer::HISTORY_AGES;

/// 참조 k(≥ 1)의 예측: 구조층의 앞 장 화면 `rgb` 에서 (x, y) 를 왼쪽 위로 하는 16x16 을 화면 안으로 잘라 읽는다(가장자리 화소 반복).
pub(crate) fn load_history_macroblock(rgb: &[u32], w: i32, h: i32, x: i32, y: i32, out: &mut MacroblockPixels) {
    let [luma, cb, cr] = &mut out.planes;
    let inside = x >= 0 && x + 16 <= w;
    for (((row, luma), cb), cr) in (0..16).zip(luma.chunks_exact_mut(16)).zip(cb.chunks_exact_mut(16)).zip(cr.chunks_exact_mut(16)) {
        let sy = (y + row).clamp(0, h - 1) as usize;
        let line = &rgb[sy * w as usize..(sy + 1) * w as usize];
        let pixels: [u32; 16] = if inside { line[x as usize..x as usize + 16].try_into().expect("16 pixels") } else { std::array::from_fn(|k| line[(x + k as i32).clamp(0, w - 1) as usize]) };
        let planes = [luma, cb, cr].map(|p| <&mut [i16; 16]>::try_from(p).expect("16 samples"));
        rgb_row_to_ycbcr(&pixels, planes);
    }
}

/// 4:2:0 이면 MB 의 색 둘을 2x2 평균으로 내린다(왼쪽 위 8x8 칸에).
pub(crate) fn subsample_macroblock_chroma(px: &mut MacroblockPixels) {
    for plane in &mut px.planes[1..] {
        subsample_chroma(plane);
    }
}

/// 4:2:0 색 벡터(색 격자의 1/4 화소): 벡터 하나면 밝기 벡터 ÷ 2, 칸 벡터 넷이면 네 벡터의 합 ÷ 8. 나눗셈은 표 없이 산술 시프트(내림)다.
/// 성분 ≤ 2^14 라 합도 넘치지 않는다.
pub(crate) fn chroma_vector(mv: [i32; 2], four_vectors: Option<&[[i32; 2]; 4]>) -> [i32; 2] {
    match four_vectors {
        None => mv.map(|v| v >> 1),
        Some(v) => [0, 1].map(|c| (v[0][c] + v[1][c] + v[2][c] + v[3][c]) >> 3),
    }
}

/// 4:2:0 색 예측 8x8 둘(MB (x0, y0) 의 색 자리, 가중 전).
pub(crate) fn predict_subsampled_chroma(reference: &[Plane; 3], x0: i32, y0: i32, chroma_mv: [i32; 2], out: &mut MacroblockPixels) {
    for plane in 1..3 {
        interpolate_bilinear8(&reference[plane], x0 / 2, y0 / 2, chroma_mv, &mut out.planes[plane]);
    }
}

/// 장 벡터 목록의 최대 길이 — 번호가 깊이 2 의 이진 나무에 들어가는 수다.
pub(crate) const FRAME_VECTORS_MAX: usize = 4;

/// 장 벡터 목록(이 장의 인터 MB 가 번호로 가리킬 수 있는 벡터).
#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub(crate) struct FrameVectorList {
    entries: [[i32; 2]; FRAME_VECTORS_MAX],
    len: usize,
}

impl FrameVectorList {
    /// 앞에서부터 겹치지 않는 벡터를 넷까지 담는다.
    pub(crate) fn from_vectors(vectors: impl IntoIterator<Item = [i32; 2]>) -> FrameVectorList {
        let mut list = FrameVectorList::default();
        for v in vectors {
            if list.len == FRAME_VECTORS_MAX {
                break;
            }
            if !list.as_slice().contains(&v) {
                list.entries[list.len] = v;
                list.len += 1;
            }
        }
        list
    }

    pub(crate) fn as_slice(&self) -> &[[i32; 2]] {
        &self.entries[..self.len]
    }

    pub(crate) fn position(&self, mv: [i32; 2]) -> Option<usize> {
        self.as_slice().iter().position(|&v| v == mv)
    }

    /// 번호 하나의 비트 수: 목록이 둘 이하면 0 · 1, 셋 · 넷이면 2.
    pub(crate) fn index_bits(&self) -> u32 {
        match self.len {
            0 | 1 => 0,
            2 => 1,
            _ => 2,
        }
    }
}

/// [목록 수 u8][목록마다 x i16 LE, y i16 LE].
pub(crate) fn put_frame_vector_list(out: &mut Vec<u8>, list: &FrameVectorList) {
    out.push(list.len as u8);
    for v in list.as_slice() {
        for c in v {
            out.extend_from_slice(&(*c as i16).to_le_bytes());
        }
    }
}

/// 목록 수는 넷 이하, 성분은 `VECTOR_COMPONENT_MAX` 안, 같은 벡터가 두 번 오지 않는다. 반환 = (목록, 읽은 바이트 수).
fn take_frame_vector_list(bytes: &[u8]) -> Result<(FrameVectorList, usize), String> {
    let count = *bytes.first().ok_or("transform: missing frame vector count")? as usize;
    if count > FRAME_VECTORS_MAX {
        return Err(format!("transform: {count} frame vectors"));
    }
    let used = 1 + count * 4;
    let fields = bytes.get(1..used).ok_or("transform: frame vectors past the end")?;
    let vectors: Vec<[i32; 2]> = fields.chunks_exact(4).map(|f| [i16::from_le_bytes([f[0], f[1]]) as i32, i16::from_le_bytes([f[2], f[3]]) as i32]).collect();
    if vectors.iter().flatten().any(|c| c.abs() > VECTOR_COMPONENT_MAX) {
        return Err("transform: frame vector out of range".into());
    }
    let list = FrameVectorList::from_vectors(vectors);
    if list.len != count {
        return Err("transform: repeated frame vector".into());
    }
    Ok((list, used))
}
/// 디블로킹 세기 = 양자화 간격 x 13 / 1024.
const DEBLOCK_STRENGTH_PER_1024: i32 = 13;

/// MB 하나의 결정과 수준값. 복호기는 읽은 값으로 채우고, 부호기는 결정을 넣고 쓴다.
#[derive(Clone)]
pub(crate) struct MacroblockData {
    pub(crate) skip: bool,
    pub(crate) intra: bool,
    pub(crate) t16: bool,
    pub(crate) weighted: bool,
    pub(crate) weight_scale: i32,
    pub(crate) weight_offset: i32,
    pub(crate) mv: [i32; 2],
    /// 8x8 칸(행 우선 2x2)마다 벡터를 따로 쓸 때의 넷 — 쓰면 `mv` 는 첫 칸 것이다
    pub(crate) four_vectors: Option<[[i32; 2]; 4]>,
    /// 색 예측을 8탭으로(4:4:4 이고 벡터에 부화소 몫이 있을 때만 문법에 있다)
    pub(crate) sharp_chroma: bool,
    /// 인터 예측의 참조 번호(0 = 참조 평면, k = 구조층의 나이 k 화면)
    pub(crate) reference: usize,
    /// 밝기 8x8 배치의 블록마다 4x4 넷으로 나눴나(인터만). 나눈 블록의 수준값은 4x4 넷의 지그재그 16칸씩을 차례로 잇는다
    pub(crate) split4: [bool; 4],
    pub(crate) levels: [[i32; 256]; 6],
    /// 블록마다 마지막 0 아닌 수준값 자리 + 1(지그재그 순) — 복원은 이 앞만 읽고, 복호기는 이 앞만 다시 0 으로 비운다
    pub(crate) level_end: [usize; 6],
}

impl Default for MacroblockData {
    fn default() -> Self {
        MacroblockData {
            skip: false,
            intra: false,
            t16: false,
            weighted: false,
            weight_scale: 64,
            weight_offset: 0,
            mv: [0; 2],
            four_vectors: None,
            sharp_chroma: false,
            reference: 0,
            split4: [false; 4],
            levels: [[0; 256]; 6],
            level_end: [0; 6],
        }
    }
}

/// MB 하나의 YCbCr 화소(평면마다 16x16).
#[derive(Clone, Copy)]
pub(crate) struct MacroblockPixels {
    pub(crate) planes: [MacroblockPlane; 3],
}

pub(crate) const EMPTY_MACROBLOCK: MacroblockPixels = MacroblockPixels { planes: [[0; 256]; 3] };

/// 8x8 블록 격자(평면마다). 표지(stamp)가 이번 장 번호인 칸만 이번 장에 부호화된 이웃이다.
pub(crate) struct BlockGrid {
    pub(crate) blocks_wide: i32,
    pub(crate) stamp: Vec<u32>,
    pub(crate) magnitude: Vec<[u8; 64]>,
    pub(crate) coded: Vec<bool>,
}

impl BlockGrid {
    fn new(blocks_wide: i32, blocks_high: i32) -> Result<BlockGrid, String> {
        let n = (blocks_wide * blocks_high) as usize;
        Ok(BlockGrid {
            blocks_wide,
            stamp: try_filled_vec(n, 0, "transform block grid")?,
            magnitude: try_filled_vec(n, [0; 64], "transform block grid")?,
            coded: try_filled_vec(n, false, "transform block grid")?,
        })
    }
}

/// MB 의 변환 블록 하나: (평면, MB 안 x, y, 격자 x, y, 한 변).
pub(crate) type TransformBlock = (usize, i32, i32, i32, i32, usize);

#[derive(Clone, Copy, Default)]
pub(crate) struct MacroblockInfo {
    pub(crate) stamp: u32,
    pub(crate) skip: bool,
    pub(crate) intra: bool,
    pub(crate) t16: bool,
    /// 인터 MB 의 벡터를 쓴 목록 번호(목록에서 오지 않았으면 None)
    pub(crate) list_index: Option<u8>,
    /// 계수를 썼다(화면내, 또는 잔차 있는 인터)
    pub(crate) residual: bool,
    /// 칸마다 벡터 넷을 썼다
    pub(crate) four_vectors: bool,
    /// 인터 MB 의 참조 번호(skip · 화면내는 None)
    pub(crate) reference: Option<u8>,
}

pub(crate) struct TransformLayer {
    pub(crate) width: i32,
    pub(crate) height: i32,
    pub(crate) padded_width: i32,
    pub(crate) padded_height: i32,
    pub(crate) mbs_wide: i32,
    pub(crate) mbs_high: i32,
    pub(crate) model: TransformModel,
    /// 이번 장의 장 벡터 목록(부호기는 `decide_frame` 이 정하고, 복호기는 변환층 머리에서 읽는다)
    pub(crate) frame_vectors: FrameVectorList,
    pub(crate) grids: [BlockGrid; 3],
    pub(crate) mb_info: Vec<MacroblockInfo>,
    /// 8x8 밝기 격자마다 벡터
    pub(crate) vectors: Vec<[i32; 2]>,
    /// 참조 0
    pub(crate) reference: [Plane; 3],
    /// 이번 장의 [앞 장 참조?] — 부호기가 정해 장 머리에 쓰고, 복호기는 읽는다
    pub(crate) older_references_in_frame: bool,
    pub(crate) current: [Plane; 3],
    /// MB 마다 "참조 평면이 캔버스보다 낡았다"
    pub(crate) stale: Vec<bool>,
    pub(crate) stamp: u32,
    pub(crate) step: i32,
    /// 부호기 전용 상태(복호기는 비워 둔다)
    pub(crate) search: crate::transform_search::TransformSearchState,
    /// 스트림 머리의 프로필 — 변환층의 색 표본은 이것으로만 정해진다(MB · 블록마다 고르지 않는다)
    pub(crate) profile: crate::ScreenCodecProfile,
}

#[inline]
pub(crate) fn transform_step(q: i32) -> i32 {
    TRANSFORM_STEP[q.clamp(0, TRANSFORM_Q_MAX as i32) as usize]
}

pub(crate) fn median(a: i32, b: i32, c: i32) -> i32 {
    a.max(b).min(a.min(b).max(c))
}

/// RGB 한 화소 → BT.709 YCbCr(x4 정밀도): 밝기 0..=1020, 색 -512..=512.
#[inline(always)]
pub(crate) fn rgb_to_ycbcr(v: u32) -> [i16; 3] {
    let (r, g, b) = (((v >> 16) & 255) as i32, ((v >> 8) & 255) as i32, (v & 255) as i32);
    let luma = r * 3483 + g * 11718 + b * 1183;
    [
        ((luma + 2048) >> 12) as i16,
        (((((b << 14) - luma) >> 7) * 35318 + (1 << 20)) >> 21) as i16,
        (((((r << 14) - luma) >> 7) * 41615 + (1 << 20)) >> 21) as i16,
    ]
}

/// RGB → YCbCr 한 MB(인코더 원본 · 참조 갱신 공용).
pub(crate) fn load_macroblock_pixels(rgb: &[u32], w: i32, h: i32, mbx: i32, mby: i32, out: &mut MacroblockPixels) {
    let [luma, cb, cr] = &mut out.planes;
    let x0 = (mbx * 16) as usize;
    for (((y, luma), cb), cr) in (0..16).zip(luma.chunks_exact_mut(16)).zip(cb.chunks_exact_mut(16)).zip(cr.chunks_exact_mut(16)) {
        let sy = (mby * 16 + y).min(h - 1) as usize;
        let row = &rgb[sy * w as usize..(sy + 1) * w as usize];
        let pixels: [u32; 16] = match row.get(x0..x0 + 16) {
            Some(inside) => inside.try_into().expect("16 pixels"),
            None => std::array::from_fn(|x| row[(x0 + x).min(w as usize - 1)]),
        };
        let planes = [luma, cb, cr].map(|p| <&mut [i16; 16]>::try_from(p).expect("16 samples"));
        rgb_row_to_ycbcr(&pixels, planes);
    }
}

/// MPEG-4 식 DC 예측: 왼쪽 · 왼위 · 위 블록 DC 의 기울기로 왼쪽 또는 위를 고른다(없는 이웃은 None).
pub(crate) fn dc_prediction(plane: usize, left: Option<i32>, up_left: Option<i32>, up: Option<i32>) -> i32 {
    match (left, up_left, up) {
        (Some(a), Some(b), Some(c)) => {
            if (a - b).abs() < (b - c).abs() {
                c
            } else {
                a
            }
        }
        (Some(a), _, None) => a,
        (None, _, Some(c)) => c,
        (Some(a), None, Some(c)) => (a + c + 1) >> 1,
        _ => {
            if plane == 0 {
                4096
            } else {
                0
            }
        }
    }
}

/// 블록의 예측: 화면내는 DC 예측값만, 인터는 MB 평면.
#[derive(Clone, Copy)]
pub(crate) enum BlockPrediction<'a> {
    Intra(i32),
    Inter(&'a MacroblockPlane),
}

/// 블록 복원(부호기 · 복호기 공용): 수준값(지그재그 순) → 역양자화 → 역DCT + 예측 → 화소 범위로 자른다. `out` 은 MB 평면, 블록은 (ox, oy).
/// `end` 뒤의 수준값은 0 이다(지그재그 순 마지막 0 아닌 자리 + 1, 모르면 n x n).
#[allow(clippy::too_many_arguments)]
pub(crate) fn reconstruct_transform_block(
    plane: usize,
    levels: &[i32],
    end: usize,
    n: usize,
    zigzag: &[usize],
    step: i32,
    prediction: BlockPrediction,
    ox: usize,
    oy: usize,
    out: &mut MacroblockPlane,
) {
    let (lo, hi) = if plane == 0 { (0, 1020) } else { (-512, 512) };
    let end = end.min(n * n);
    let intra_dc = match prediction {
        BlockPrediction::Intra(dc) => Some(dc * (n as i32 / 8)),
        BlockPrediction::Inter(_) => None,
    };
    if end == 0 && intra_dc.is_none() {
        if let BlockPrediction::Inter(p) = prediction {
            for y in oy..oy + n {
                out[y * 16 + ox..][..n].copy_from_slice(&p[y * 16 + ox..][..n]);
            }
        }
        return;
    }
    let dc = (if end > 0 { dequantize_level(levels[0], step) } else { 0 } + intra_dc.unwrap_or(0)).clamp(-32767, 32767);
    // DC 만 있으면 블록 전체에 한 값을 더한다 — 역DCT 의 DC 경로와 같은 식
    if levels[1..end.max(1)].iter().all(|&v| v == 0) {
        let v = inverse_dct_of_dc(dc, n);
        for y in oy..oy + n {
            let row = &mut out[y * 16 + ox..][..n];
            match prediction {
                BlockPrediction::Inter(p) => {
                    for (o, &p) in row.iter_mut().zip(&p[y * 16 + ox..][..n]) {
                        *o = (v + p as i32).clamp(lo, hi) as i16;
                    }
                }
                BlockPrediction::Intra(_) => row.fill(v.clamp(lo, hi) as i16),
            }
        }
        return;
    }
    let mut c = [0i32; 256];
    c[0] = dc;
    for (&level, &at) in levels[1..end].iter().zip(&zigzag[1..]) {
        c[at] = dequantize_level(level, step);
    }
    let residual = inverse_dct(&c, n);
    for y in 0..n {
        let i = (oy + y) * 16 + ox;
        let row = &residual[y * n..y * n + n];
        let target = &mut out[i..i + n];
        match prediction {
            BlockPrediction::Inter(p) => {
                for ((o, &r), &p) in target.iter_mut().zip(row).zip(&p[i..i + n]) {
                    *o = (r + p as i32).clamp(lo, hi) as i16;
                }
            }
            BlockPrediction::Intra(_) => {
                for (o, &r) in target.iter_mut().zip(row) {
                    *o = r.clamp(lo, hi) as i16;
                }
            }
        }
    }
}

/// 4x4 넷으로 나눈 밝기 8x8(인터) 복원: `levels` 는 4x4 넷의 지그재그 16칸씩.
pub(crate) fn reconstruct_split_block(levels: &[i32], step: i32, prediction: BlockPrediction, ox: usize, oy: usize, out: &mut MacroblockPlane) {
    for (s, levels) in levels[..64].chunks_exact(16).enumerate() {
        reconstruct_transform_block(0, levels, 16, 4, &ZIGZAG4, step, prediction, ox + (s & 1) * 4, oy + (s >> 1) * 4, out);
    }
}

/// 8x8 칸의 DC = (칸 화소 합 + 4) >> 3 — 이웃 블록의 화면내 DC 예측이 읽는다. `quadrant` 는 MB 안 칸 번호(행 우선 2x2).
#[inline]
pub(crate) fn quadrant_dc(pixels: &MacroblockPlane, quadrant: usize) -> i32 {
    let (ox, oy) = ((quadrant & 1) * 8, (quadrant >> 1) * 8);
    let mut sum = 0i32;
    for y in oy..oy + 8 {
        for &v in &pixels[y * 16 + ox..y * 16 + ox + 8] {
            sum += v as i32;
        }
    }
    (sum + 4) >> 3
}

/// 일을 스레드 묶음이 있으면 나눠, 없으면(복호기) 차례로 한다.
fn run_jobs(threads: Option<&EncoderThreads>, jobs: usize, work: &(dyn Fn(usize) + Sync)) {
    match threads {
        Some(threads) => threads.run(jobs, work),
        None => (0..jobs).for_each(work),
    }
}

/// 블록 밝기 보상: 밝기와 색 모두 a·p/64 (+ 밝기는 b).
pub(crate) fn apply_weight(p: &mut MacroblockPixels, scale: i32, offset: i32) {
    for v in p.planes[0].iter_mut() {
        *v = (((scale * *v as i32 + 32) >> 6) + offset).clamp(0, 1020) as i16;
    }
    for plane in 1..3 {
        for v in p.planes[plane].iter_mut() {
            *v = ((scale * *v as i32 + 32) >> 6).clamp(-512, 512) as i16;
        }
    }
}

impl TransformLayer {
    /// 평면 여섯 장(참조 · 현재)과 격자가 화면 크기만큼이다 — 8192x8192 에서 약 1GiB 라 잡지 못하면 패닉 대신 `Err` 로 알린다.
    pub(crate) fn new(width: usize, height: usize, profile: crate::ScreenCodecProfile) -> Result<TransformLayer, String> {
        let (w, h) = (width as i32, height as i32);
        let (pw, ph) = ((w + 15) & !15, (h + 15) & !15);
        let mbs = (pw / 16 * ph / 16) as usize;
        let chroma_plane = || if profile.chroma_block() == SUBSAMPLED_BLOCK { Plane::new_subsampled(pw / 2, ph / 2) } else { Plane::new(pw, ph) };
        Ok(TransformLayer {
            width: w,
            height: h,
            padded_width: pw,
            padded_height: ph,
            mbs_wide: pw / 16,
            mbs_high: ph / 16,
            model: TransformModel::new(profile),
            frame_vectors: FrameVectorList::default(),
            grids: [BlockGrid::new(pw / 8, ph / 8)?, BlockGrid::new(pw / 8, ph / 8)?, BlockGrid::new(pw / 8, ph / 8)?],
            mb_info: try_filled_vec(mbs, MacroblockInfo::default(), "transform macroblock info")?,
            vectors: try_filled_vec((pw / 8 * ph / 8) as usize, [0; 2], "transform vectors")?,
            reference: [Plane::new(pw, ph)?, chroma_plane()?, chroma_plane()?],
            older_references_in_frame: false,
            current: [Plane::new(pw, ph)?, chroma_plane()?, chroma_plane()?],
            stale: try_filled_vec(mbs, false, "transform stale flags")?,
            stamp: 0,
            step: 0,
            search: crate::transform_search::TransformSearchState::default(),
            profile,
        })
    }

    /// 다른 층(구조 · 무손실)이 캔버스에서 바꾼 MB 를 적어 둔다 — 참조 평면에는 변환을 쓰기 직전에 `sync_stale_reference` 가 읽어 넣는다.
    /// 무손실 장이 이어지는 동안(눈금 0 · 글자 화면) YCbCr 변환을 하지 않으려는 것이다. 읽는 시점이 부호기와 복호기에서 달라도 결과는 같다:
    /// 적힌 MB 는 읽기 전까지 캔버스에서 다시 바뀌지 않았거나, 바뀌었으면 다시 적혀 있다.
    pub(crate) fn mark_stale_reference(&mut self, dirty: &[bool]) {
        for (stale, &d) in self.stale.iter_mut().zip(dirty) {
            *stale |= d;
        }
    }

    /// 적힌 MB 를 캔버스(직전 장 끝의 모습)에서 참조 평면으로 읽는다. 이번 장의 구조층을 캔버스에 적용하기 전에 부른다.
    /// 부호기는 MB 줄마다 스레드를 나눈다(스크롤 장은 화면 절반이 적혀 한 스레드로 몇 ms 다). 줄 안에서는 왼쪽 · 오른쪽 여백까지 채우고,
    /// 위 · 아래 여백(첫 줄 · 끝 줄 MB)은 줄을 건너 쓰므로 그 뒤 차례로 채운다 — `extend_edges_of_macroblock` 과 같은 값이다.
    pub(crate) fn sync_stale_reference(&mut self, rgb: &[u32], threads: Option<&EncoderThreads>) {
        if !self.stale.contains(&true) {
            return;
        }
        let (w, h, mbs_wide, mbs_high) = (self.width, self.height, self.mbs_wide as usize, self.mbs_high as usize);
        // 여백 조건은 평면 크기(16 의 배수로 채운 것)로 본다 — `extend_edges_of_macroblock` 과 같다. 평면마다 (줄 간격, 여백, MB 한 변, 폭)
        let layout = self.reference.each_ref().map(|p| (p.stride, PLANE_MARGIN as usize, p.macroblock as usize, p.width as usize));
        let (plane_height, subsampled) = (self.reference[0].height, self.profile.chroma_block() == SUBSAMPLED_BLOCK);
        let stale = &self.stale;
        let [a, b, c] = &mut self.reference;
        let rows: Vec<Mutex<[&mut [i16]; 3]>> =
            a.macroblock_rows(mbs_high).into_iter().zip(b.macroblock_rows(mbs_high)).zip(c.macroblock_rows(mbs_high)).map(|((a, b), c)| Mutex::new([a, b, c])).collect();
        run_jobs(threads, mbs_high, &|mby| {
            let stale_row = &stale[mby * mbs_wide..(mby + 1) * mbs_wide];
            if !stale_row.contains(&true) {
                return;
            }
            let mut planes = rows[mby].lock().unwrap_or_else(|e| e.into_inner());
            let mut pixels = EMPTY_MACROBLOCK;
            for mbx in (0..mbs_wide).filter(|&mbx| stale_row[mbx]) {
                load_macroblock_pixels(rgb, w, h, mbx as i32, mby as i32, &mut pixels);
                if subsampled {
                    subsample_macroblock_chroma(&mut pixels);
                }
                for ((plane, from), &(stride, margin, size, plane_width)) in planes.iter_mut().zip(&pixels.planes).zip(&layout) {
                    let at_right = mbx * size + size == plane_width;
                    put_macroblock_rows(plane, stride, margin + mbx * size, size, from);
                    if mbx > 0 && !at_right {
                        continue;
                    }
                    for line in plane.chunks_mut(stride).take(size) {
                        if mbx == 0 {
                            let edge = line[margin];
                            line[..margin].fill(edge);
                        }
                        if at_right {
                            let edge = line[margin + plane_width - 1];
                            line[margin + plane_width..2 * margin + plane_width].fill(edge);
                        }
                    }
                }
            }
        });
        drop(rows);
        for mby in [0, mbs_high - 1] {
            for mbx in 0..mbs_wide {
                if self.stale[mby * mbs_wide + mbx] && (mby == 0 || (mby as i32 + 1) * 16 == plane_height) {
                    for p in self.reference.iter_mut() {
                        p.extend_edges_of_macroblock(mbx as i32, mby as i32);
                    }
                }
            }
        }
        self.stale.fill(false);
    }

    /// 이번 장에 쓸 수 있는 참조 번호의 수.
    pub(crate) fn references_available(&self) -> usize {
        if self.older_references_in_frame { TRANSFORM_REFERENCES_MAX } else { 1 }
    }

    /// 변환 MB 의 참조 평면(YCbCr)을 캔버스(RGB)로 — MB 줄마다 나눠 한다. MB 안에서 `coded_blocks`(8x8, 행 우선)인 블록만 쓴다:
    /// 나머지는 구조층이 이미 정한 화소라 그대로 둔다(변환 복원으로 덮었다가 되돌리면 MB 마다 사본을 들어야 한다).
    fn store_rgb(&self, rgb: &mut [u32], mask: &[bool], coded_blocks: &[bool], threads: Option<&EncoderThreads>) {
        if self.profile.chroma_block() == SUBSAMPLED_BLOCK {
            return self.store_subsampled_rgb(rgb, mask, coded_blocks, threads);
        }
        let (w, h, r) = (self.width as usize, self.height as usize, &self.reference);
        let (blocks_wide, mbs_wide) = (w / 8, self.mbs_wide as usize);
        let rows: Vec<Mutex<&mut [u32]>> = rgb.chunks_mut(w * 16).map(Mutex::new).collect();
        run_jobs(threads, rows.len(), &|mby| {
            if !mask[mby * mbs_wide..(mby + 1) * mbs_wide].contains(&true) {
                return;
            }
            let mut out = rows[mby].lock().unwrap_or_else(|e| e.into_inner());
            for y in 0..16.min(h - mby * 16) {
                let block_row = (mby * 16 + y) / 8 * blocks_wide;
                let written = |bx: usize| mask[mby * mbs_wide + bx / 2] && coded_blocks[block_row + bx];
                // 쓸 블록이 이어진 구간을 한 번에 바꾼다
                let mut bx = 0;
                while bx < blocks_wide {
                    if !written(bx) {
                        bx += 1;
                        continue;
                    }
                    let start = bx;
                    while bx < blocks_wide && written(bx) {
                        bx += 1;
                    }
                    let (x0, x1) = (start * 8, bx * 8);
                    let i = r[0].index(x0 as i32, (mby * 16 + y) as i32);
                    let n = x1 - x0;
                    ycbcr_row_to_rgb(&r[0].data[i..i + n], &r[1].data[i..i + n], &r[2].data[i..i + n], &mut out[y * w + x0..y * w + x1]);
                }
            }
        });
    }

    /// `store_rgb` 의 4:2:0 판: 변환 MB 마다 색 8x8 을 MB 안에서 16x16 으로 올리고(`upsample_chroma`), 부호화 8x8 블록만 RGB 로 쓴다.
    fn store_subsampled_rgb(&self, rgb: &mut [u32], mask: &[bool], coded_blocks: &[bool], threads: Option<&EncoderThreads>) {
        let (w, h, r) = (self.width as usize, self.height as usize, &self.reference);
        let (blocks_wide, blocks_high, mbs_wide) = (w / 8, h / 8, self.mbs_wide as usize);
        let rows: Vec<Mutex<&mut [u32]>> = rgb.chunks_mut(w * 16).map(Mutex::new).collect();
        run_jobs(threads, rows.len(), &|mby| {
            if !mask[mby * mbs_wide..(mby + 1) * mbs_wide].contains(&true) {
                return;
            }
            let mut out = rows[mby].lock().unwrap_or_else(|e| e.into_inner());
            let (mut half, mut chroma) = ([0i16; 256], [[0i16; 256]; 2]);
            for mbx in (0..mbs_wide).filter(|&mbx| mask[mby * mbs_wide + mbx]) {
                // MB 안의 8x8 칸(행 우선 2x2) 중 화면 안이고 부호화된 것
                let coded: [bool; 4] = std::array::from_fn(|q| {
                    let (bx, by) = (mbx * 2 + (q & 1), mby * 2 + (q >> 1));
                    bx < blocks_wide && by < blocks_high && coded_blocks[by * blocks_wide + bx]
                });
                if !coded.contains(&true) {
                    continue;
                }
                for (plane, up) in chroma.iter_mut().enumerate() {
                    interpolate_bilinear8(&r[plane + 1], mbx as i32 * 8, mby as i32 * 8, [0, 0], &mut half);
                    upsample_chroma(&half, up);
                }
                for y in 0..16.min(h - mby * 16) {
                    for side in 0..2 {
                        if !coded[(y / 8) * 2 + side] {
                            continue;
                        }
                        let (x0, k) = (mbx * 16 + side * 8, y * 16 + side * 8);
                        let i = r[0].index(x0 as i32, (mby * 16 + y) as i32);
                        ycbcr_row_to_rgb(&r[0].data[i..i + 8], &chroma[0][k..k + 8], &chroma[1][k..k + 8], &mut out[y * w + x0..y * w + x0 + 8]);
                    }
                }
            }
        });
    }

    pub(crate) fn vector_in_range(&self, x0: i32, y0: i32, size: i32, mv: [i32; 2]) -> bool {
        vector_in_range(self.padded_width, self.padded_height, x0, y0, size, mv)
    }

    pub(crate) fn begin_frame(&mut self, q: u8) {
        self.stamp += 1;
        self.step = transform_step(q as i32);
    }

    /// 디블로킹 → 참조 평면에 반영 → 캔버스(RGB)의 부호화 블록에 쓴다. 평면 셋은 서로 닿지 않아 나눠 한다(복호기는 `threads` 없이 차례로).
    /// `alongside` 는 평면 일과 함께 도는 남의 일 하나다(인코더가 무손실 화소층 부호화를 여기에 얹는다 — 두 층의 바이트는 서로 독립이다).
    pub(crate) fn finish_frame(&mut self, canvas: &mut [u32], mask: &[bool], coded_blocks: &[bool], threads: Option<&EncoderThreads>, alongside: Option<&(dyn Fn() + Sync)>) {
        let deblocking = DeblockingFrame { grids: &self.grids, info: &self.mb_info, mask, mbs_wide: self.mbs_wide, stamp: self.stamp, step: self.step };
        let (mbs_wide, mbs_high) = (self.mbs_wide, self.mbs_high);
        let planes: Vec<Mutex<(&mut Plane, &mut Plane)>> = self.current.iter_mut().zip(self.reference.iter_mut()).map(Mutex::new).collect();
        let first_plane_job = alongside.is_some() as usize;
        run_jobs(threads, 3 + first_plane_job, &|job| {
            let Some(plane) = job.checked_sub(first_plane_job) else {
                // 가장 긴 일을 먼저 집게 0번에 둔다
                if let Some(alongside) = alongside {
                    alongside();
                }
                return;
            };
            let mut guard = planes[plane].lock().unwrap_or_else(|e| e.into_inner());
            let (current, reference) = &mut *guard;
            deblocking.filter_plane(plane, current);
            for mby in 0..mbs_high {
                for mbx in 0..mbs_wide {
                    if !mask[(mby * mbs_wide + mbx) as usize] {
                        continue;
                    }
                    let (size, stride) = (current.macroblock, current.stride);
                    let i = current.index(mbx * size, mby * size);
                    copy_macroblock_rows(&current.data[i..], &mut reference.data[i..], stride, size as usize);
                    reference.extend_edges_of_macroblock(mbx, mby);
                }
            }
        });
        drop(planes);
        self.store_rgb(canvas, mask, coded_blocks, threads);
    }

    /// 변환 MB(`mask`)를 풀어 캔버스의 부호화 블록(`coded_blocks`)에 쓴다. 바이트 = 띠 머리 + 띠마다의 범위 부호(`take_transform_band_header`).
    /// `history` = 구조층의 복원 화면(나이 0..), 이 장을 그리기 전 것(`StructureReconstruction::references`).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn decode(&mut self, bytes: &[u8], q: u8, canvas: &mut [u32], mask: &[bool], coded_blocks: &[bool], history: [&[u32]; TRANSFORM_REFERENCES_MAX]) -> Result<(), String> {
        if q > TRANSFORM_Q_MAX {
            return Err(format!("transform: q {q} out of range"));
        }
        let blocks = (self.width as usize / 8) * (self.height as usize / 8);
        if mask.len() != (self.mbs_wide * self.mbs_high) as usize || canvas.len() != (self.width * self.height) as usize || coded_blocks.len() != blocks {
            return Err("transform: size".into());
        }
        self.older_references_in_frame = match bytes.first() {
            Some(0) => false,
            Some(1) => true,
            _ => return Err("transform: older-references flag".into()),
        };
        let bytes = &bytes[1..];
        let (frame_vectors, list_bytes) = take_frame_vector_list(bytes)?;
        let references = self.references_available();
        self.frame_vectors = frame_vectors;
        let (bands, parts) = take_transform_band_header(&bytes[list_bytes..], self.mbs_high)?;
        self.begin_frame(q);
        let frame_start_model = self.model;
        let (mbs_wide, stamp, step, chroma_block) = (self.mbs_wide, self.stamp, self.step, self.profile.chroma_block());
        let (width, height, padded_width, padded_height) = (self.width, self.height, self.padded_width, self.padded_height);
        let (mut prediction, mut out) = (EMPTY_MACROBLOCK, EMPTY_MACROBLOCK);
        let mut d = MacroblockData::default();
        let mut corrupt = false;
        for (band, part) in bands.iter().zip(parts) {
            let mut syntax =
                band_syntaxes(&mut self.mb_info, &mut self.vectors, &mut self.grids, mbs_wide, stamp, std::slice::from_ref(band), &frame_start_model, frame_vectors, references, chroma_block)
                    .pop()
                    .expect("one band");
            let mut decoder = RangeDecoder::new(part);
            for mby in band.clone() {
                for mbx in 0..mbs_wide {
                    if !mask[(mby * mbs_wide + mbx) as usize] {
                        continue;
                    }
                    let count = syntax.code_macroblock(&mut decoder, mbx, mby, &mut d, &mut corrupt);
                    if corrupt {
                        return Err(format!("transform: corrupt macroblock ({mbx},{mby})"));
                    }
                    let predicted = d.intra
                        || if d.reference == 0 {
                            predict_macroblock(&self.reference, padded_width, padded_height, mbx, mby, &d, &mut prediction)
                        } else {
                            vector_in_range(padded_width, padded_height, mbx * 16, mby * 16, 16, d.mv) && {
                                load_history_macroblock(history[d.reference], width, height, mbx * 16 + (d.mv[0] >> 2), mby * 16 + (d.mv[1] >> 2), &mut prediction);
                                if chroma_block == SUBSAMPLED_BLOCK {
                                    subsample_macroblock_chroma(&mut prediction);
                                }
                                true
                            }
                        };
                    if !predicted {
                        return Err(format!("transform: vector out of range at macroblock ({mbx},{mby})"));
                    }
                    let frame = DecodedFrameNeighbours { current: &self.current, mask, mbs_wide };
                    frame.reconstruct_macroblock(mbx, mby, &d, count, step, &prediction, &mut out);
                    put_macroblock(&mut self.current, mbx, mby, &out);
                    for b in 0..count {
                        d.levels[b][..d.level_end[b]].fill(0);
                    }
                }
            }
            if !decoder.has_no_trailing_bytes() {
                return Err(format!("transform: bytes after the last macroblock of rows {band:?}"));
            }
            // 다음 장은 화면 순서로 마지막 띠가 끝난 상태에서 시작한다
            self.model = syntax.model;
        }
        self.finish_frame(canvas, mask, coded_blocks, None, None);
        Ok(())
    }
}

/// 가로 띠 나누기: 띠 수는 `macroblocks` 의 수(띠 하나가 `TRANSFORM_BAND_MIN_MACROBLOCKS` 이상)와 `bands_allowed` 중 작은 쪽으로,
/// 경계는 그 MB 가 고르게 나뉘는 MB 줄. 스레드 수가 아니라 장의 내용만으로 정해진다 — 같은 장이면 스레드 수와 무관하게 같은 띠가 나온다.
pub(crate) fn choose_transform_bands(macroblocks: &[bool], mbs_wide: usize, bands_allowed: usize) -> Vec<Range<i32>> {
    let rows: Vec<usize> = macroblocks.chunks(mbs_wide).map(|row| row.iter().filter(|&&c| c).count()).collect();
    let total: usize = rows.iter().sum();
    let count = (total / TRANSFORM_BAND_MIN_MACROBLOCKS).min(bands_allowed).clamp(1, TRANSFORM_BANDS_MAX).min(rows.len().max(1));
    let mut bands = Vec::with_capacity(count);
    let (mut start, mut covered) = (0, 0);
    for (row, &n) in rows.iter().enumerate() {
        covered += n;
        if bands.len() + 1 < count && covered * count >= (bands.len() + 1) * total && row + 1 < rows.len() {
            bands.push(start as i32..row as i32 + 1);
            start = row + 1;
        }
    }
    bands.push(start as i32..rows.len() as i32);
    bands
}

/// 띠 머리: [띠 수 u8] 그리고 띠마다 [시작 MB 줄 u16 LE][바이트 길이 u32 LE], 그 뒤 띠마다의 범위 부호를 화면 순서로 잇는다.
pub(crate) fn put_transform_band_header(out: &mut Vec<u8>, bands: &[Range<i32>], parts: &[Vec<u8>]) {
    out.push(bands.len() as u8);
    for (band, part) in bands.iter().zip(parts) {
        out.extend_from_slice(&(band.start as u16).to_le_bytes());
        out.extend_from_slice(&(part.len() as u32).to_le_bytes());
    }
}

/// 첫 띠는 0 줄에서, 시작 줄은 늘어나기만 하고 화면 안, 길이 합은 남은 바이트와 정확히 같아야 한다.
fn take_transform_band_header(bytes: &[u8], mbs_high: i32) -> Result<(Vec<Range<i32>>, Vec<&[u8]>), String> {
    let count = *bytes.first().ok_or("transform: missing band count")? as usize;
    if !(1..=TRANSFORM_BANDS_MAX).contains(&count) {
        return Err(format!("transform: band count {count}"));
    }
    let header = 1 + count * 6;
    let fields = bytes.get(1..header).ok_or("transform: band header past the end")?;
    let mut starts = Vec::with_capacity(count);
    let mut parts = Vec::with_capacity(count);
    let mut position = header;
    for (i, field) in fields.chunks_exact(6).enumerate() {
        let start = u16::from_le_bytes([field[0], field[1]]) as i32;
        let valid_start = if i == 0 { start == 0 } else { start > starts[i - 1] && start < mbs_high };
        if !valid_start {
            return Err(format!("transform: band {i} start row {start}"));
        }
        starts.push(start);
        let length = u32::from_le_bytes([field[2], field[3], field[4], field[5]]) as usize;
        let end = position.checked_add(length).filter(|&end| end <= bytes.len()).ok_or("transform: band past the end")?;
        parts.push(&bytes[position..end]);
        position = end;
    }
    if position != bytes.len() {
        return Err(format!("transform: {} bytes after the last band", bytes.len() - position));
    }
    let bands = (0..count).map(|i| starts[i]..starts.get(i + 1).copied().unwrap_or(mbs_high)).collect();
    Ok((bands, parts))
}

/// 벡터가 가리키는 size x size 영역이 참조 여백 안인가.
pub(crate) fn vector_in_range(padded_width: i32, padded_height: i32, x0: i32, y0: i32, size: i32, mv: [i32; 2]) -> bool {
    let (x, y) = (x0 + (mv[0] >> 2), y0 + (mv[1] >> 2));
    x >= -VECTOR_OUTSIDE_LIMIT && y >= -VECTOR_OUTSIDE_LIMIT && x + size <= padded_width + VECTOR_OUTSIDE_LIMIT && y + size <= padded_height + VECTOR_OUTSIDE_LIMIT
}

/// 인터 예측(복호기). 벡터가 범위 밖이면 false.
fn predict_macroblock(reference: &[Plane; 3], padded_width: i32, padded_height: i32, mbx: i32, mby: i32, d: &MacroblockData, out: &mut MacroblockPixels) -> bool {
    let (x0, y0) = (mbx * 16, mby * 16);
    let vectors = d.four_vectors.unwrap_or([d.mv; 4]);
    if !vectors.iter().all(|&v| vector_in_range(padded_width, padded_height, x0, y0, 16, v)) {
        return false;
    }
    match d.four_vectors {
        None => predict_unweighted(reference, x0, y0, d.mv, d.sharp_chroma, out),
        Some(vectors) => predict_four_vectors(reference, x0, y0, &vectors, d.sharp_chroma, out),
    }
    if d.weighted {
        apply_weight(out, d.weight_scale, d.weight_offset);
    }
    true
}

/// 벡터 하나의 예측(가중 전): 밝기 8탭 1/4 화소, 색은 `chroma_interpolation`(4:2:0 이면 색 벡터 하나의 쌍선형).
pub(crate) fn predict_unweighted(reference: &[Plane; 3], x0: i32, y0: i32, mv: [i32; 2], sharp_chroma: bool, out: &mut MacroblockPixels) {
    interpolate_luma_quarter_pel(&reference[0], x0, y0, mv, &mut out.planes[0]);
    if reference[1].macroblock == SUBSAMPLED_BLOCK as i32 {
        return predict_subsampled_chroma(reference, x0, y0, chroma_vector(mv, None), out);
    }
    for plane in 1..3 {
        chroma_interpolation(sharp_chroma)(&reference[plane], x0, y0, mv, &mut out.planes[plane]);
    }
}

/// 칸마다 벡터인 예측(가중 전): 밝기 8탭, 색은 `chroma_interpolation`(4:2:0 이면 네 벡터에서 낸 색 벡터 하나의 쌍선형).
pub(crate) fn predict_four_vectors(reference: &[Plane; 3], x0: i32, y0: i32, vectors: &[[i32; 2]; 4], sharp_chroma: bool, out: &mut MacroblockPixels) {
    four_vector_plane(&reference[0], x0, y0, vectors, interpolate_luma_quarter_pel, &mut out.planes[0]);
    if reference[1].macroblock == SUBSAMPLED_BLOCK as i32 {
        return predict_subsampled_chroma(reference, x0, y0, chroma_vector(vectors[0], Some(vectors)), out);
    }
    for plane in 1..3 {
        four_vector_plane(&reference[plane], x0, y0, vectors, chroma_interpolation(sharp_chroma), &mut out.planes[plane]);
    }
}

/// 색 평면 보간: 8탭(밝기와 같은 필터 — 4:4:4 라 해상도가 같다) 또는 쌍선형. 날카로운 색 경계는 8탭이, 잡음 섞인 영상의 색은 쌍선형의
/// 저역 통과가 잔차를 줄이므로 MB 마다 비용으로 고른다.
pub(crate) fn chroma_interpolation(sharp: bool) -> fn(&Plane, i32, i32, [i32; 2], &mut MacroblockPlane) {
    if sharp {
        interpolate_chroma_quarter_pel
    } else {
        interpolate_bilinear
    }
}

/// 벡터들 중 하나라도 부화소 몫이 있나 — 없으면 두 색 필터가 같은 값이라 고르는 비트를 쓰지 않는다.
pub(crate) fn has_fraction(vectors: &[[i32; 2]]) -> bool {
    vectors.iter().any(|v| (v[0] | v[1]) & 3 != 0)
}

/// 칸마다 벡터인 한 평면 예측: 칸 벡터로 MB 전체를 보간해 그 칸만 가져온다(같은 벡터는 한 번만). 넷이 같으면 한 벡터 예측과 같은 화소다.
/// ponytail: 칸 하나에 16x16 보간을 하므로 이 MB 의 보간 일이 최대 네 배다 — 이런 MB 가 많아지면 8x8 보간 핵을 따로 둔다.
pub(crate) fn four_vector_plane(p: &Plane, x0: i32, y0: i32, vectors: &[[i32; 2]; 4], interpolate: fn(&Plane, i32, i32, [i32; 2], &mut MacroblockPlane), out: &mut MacroblockPlane) {
    let mut whole = [0i16; 256];
    for (quadrant, &v) in vectors.iter().enumerate() {
        if vectors[..quadrant].contains(&v) {
            continue;
        }
        interpolate(p, x0, y0, v, &mut whole);
        for (q, _) in vectors.iter().enumerate().filter(|&(_, &w)| w == v) {
            let (ox, oy) = ((q & 1) * 8, (q >> 1) * 8);
            for y in oy..oy + 8 {
                out[y * 16 + ox..y * 16 + ox + 8].copy_from_slice(&whole[y * 16 + ox..y * 16 + ox + 8]);
            }
        }
    }
}

pub(crate) fn put_macroblock(current: &mut [Plane; 3], mbx: i32, mby: i32, px: &MacroblockPixels) {
    for (plane, from) in current.iter_mut().zip(&px.planes) {
        let (size, stride) = (plane.macroblock, plane.stride);
        let i = plane.index(mbx * size, mby * size);
        put_macroblock_rows(&mut plane.data[i..], stride, 0, size as usize, from);
    }
}

/// MB 평면 배열(16x16 행 우선)의 왼쪽 위 `size` x `size`(16 또는 4:2:0 색의 8)를 평면 줄들(줄 간격 `stride`, 열 `x0` 부터)에 옮긴다. 한 변을
/// 상수로 펼친다 — 화면 프로필(16)의 복사가 고정 길이 복사로 남는다(스크롤 장은 참조 다시 읽기가 화면 전체라 인코더 시간에 보인다).
#[inline(always)]
pub(crate) fn put_macroblock_rows(rows: &mut [i16], stride: usize, x0: usize, size: usize, from: &MacroblockPlane) {
    fn put<const SIZE: usize>(rows: &mut [i16], stride: usize, x0: usize, from: &MacroblockPlane) {
        for (y, samples) in from.chunks_exact(16).take(SIZE).enumerate() {
            rows[y * stride + x0..y * stride + x0 + SIZE].copy_from_slice(&samples[..SIZE]);
        }
    }
    match size {
        16 => put::<16>(rows, stride, x0, from),
        _ => put::<SUBSAMPLED_BLOCK>(rows, stride, x0, from),
    }
}

/// 평면 하나의 MB 몫(`size` x `size`)을 같은 자리의 다른 평면으로(`put_macroblock_rows` 처럼 한 변을 상수로 펼친다).
fn copy_macroblock_rows(from: &[i16], to: &mut [i16], stride: usize, size: usize) {
    fn copy<const SIZE: usize>(from: &[i16], to: &mut [i16], stride: usize) {
        for y in 0..SIZE {
            to[y * stride..y * stride + SIZE].copy_from_slice(&from[y * stride..y * stride + SIZE]);
        }
    }
    match size {
        16 => copy::<16>(from, to, stride),
        _ => copy::<SUBSAMPLED_BLOCK>(from, to, stride),
    }
}

/// 복호기가 MB 를 복원할 때 읽는 이번 장의 이웃: 화면내 DC 예측은 이웃 8x8 칸의 복원 DC 를 쓰는데, 그 칸이 든 MB 가 이번 장 변환 MB 이면
/// (래스터 순서상 이미 복원됐다) 현재 평면(디블로킹 전)에서 그 자리에서 센다 — 부호기가 결정 단계의 복원 화소에서 세는 값과 같다.
struct DecodedFrameNeighbours<'a> {
    current: &'a [Plane; 3],
    mask: &'a [bool],
    mbs_wide: i32,
}

impl DecodedFrameNeighbours<'_> {
    fn cell_dc(&self, plane: usize, cx: i32, cy: i32, mbx: i32, mby: i32, out: &MacroblockPixels) -> Option<i32> {
        if cx < 0 || cy < 0 {
            return None;
        }
        if (cx >> 1, cy >> 1) == (mbx, mby) {
            return Some(quadrant_dc(&out.planes[plane], ((cy & 1) * 2 + (cx & 1)) as usize));
        }
        if !self.mask[((cy >> 1) * self.mbs_wide + (cx >> 1)) as usize] {
            return None;
        }
        let p = &self.current[plane];
        let mut sum = 0i32;
        for y in 0..8 {
            let i = p.index(cx * 8, cy * 8 + y);
            sum += p.data[i..i + 8].iter().map(|&v| v as i32).sum::<i32>();
        }
        Some((sum + 4) >> 3)
    }

    /// 4:2:0 색 블록의 DC(`cell_dc` 의 색 8x8 판): MB (mx, my) 가 이번 장 변환 MB 면 그 색 8x8 의 (합 + 4) >> 3.
    fn subsampled_chroma_dc(&self, plane: usize, mx: i32, my: i32) -> Option<i32> {
        if mx < 0 || my < 0 || !self.mask[(my * self.mbs_wide + mx) as usize] {
            return None;
        }
        let p = &self.current[plane];
        let mut sum = 0i32;
        for y in 0..8 {
            let i = p.index(mx * 8, my * 8 + y);
            sum += p.data[i..i + 8].iter().map(|&v| v as i32).sum::<i32>();
        }
        Some((sum + 4) >> 3)
    }

    /// 블록 순서대로 복원한다(8x8 배치에서 뒤 블록의 DC 예측이 같은 MB 의 앞 블록을 읽는다).
    #[allow(clippy::too_many_arguments)]
    fn reconstruct_macroblock(&self, mbx: i32, mby: i32, d: &MacroblockData, count: usize, step: i32, prediction: &MacroblockPixels, out: &mut MacroblockPixels) {
        if d.skip {
            *out = *prediction;
            return;
        }
        let (blocks, _) = transform_blocks(mbx, mby, d.t16, if self.current[1].macroblock == 16 { 16 } else { SUBSAMPLED_BLOCK });
        for (b, &(plane, ox, oy, gx, gy, n)) in blocks[..count].iter().enumerate() {
            let p = if d.intra && plane > 0 && n == SUBSAMPLED_BLOCK {
                let dc = |x, y| self.subsampled_chroma_dc(plane, x, y);
                BlockPrediction::Intra(dc_prediction(plane, dc(mbx - 1, mby), dc(mbx - 1, mby - 1), dc(mbx, mby - 1)))
            } else if d.intra {
                let dc = |x, y| self.cell_dc(plane, x, y, mbx, mby, out);
                BlockPrediction::Intra(dc_prediction(plane, dc(gx - 1, gy), dc(gx - 1, gy - 1), dc(gx, gy - 1)))
            } else {
                BlockPrediction::Inter(&prediction.planes[plane])
            };
            if plane == 0 && n == 8 && d.split4[b] {
                reconstruct_split_block(&d.levels[b], step, p, ox as usize, oy as usize, &mut out.planes[0]);
                continue;
            }
            let zigzag: &[usize] = if n == 16 { &ZIGZAG16 } else { &ZIGZAG8 };
            reconstruct_transform_block(plane, &d.levels[b], d.level_end[b], n, zigzag, step, p, ox as usize, oy as usize, &mut out.planes[plane]);
        }
    }
}

/// 밝기는 16x16 하나 또는 8x8 넷, 색은 평면마다 `chroma` x `chroma` 하나(4:4:4 는 16, 4:2:0 은 8 — 격자 칸은 둘 다 MB 의 왼쪽 위 칸).
pub(crate) fn transform_blocks(mbx: i32, mby: i32, t16: bool, chroma: usize) -> ([TransformBlock; 6], usize) {
    let mut blocks = [(0, 0, 0, 0, 0, 0); 6];
    let mut count = 0;
    if t16 {
        blocks[count] = (0, 0, 0, mbx * 2, mby * 2, 16);
        count += 1;
    } else {
        for i in 0..4 {
            blocks[count] = (0, (i & 1) * 8, (i >> 1) * 8, mbx * 2 + (i & 1), mby * 2 + (i >> 1), 8);
            count += 1;
        }
    }
    for plane in 1..3 {
        blocks[count] = (plane, 0, 0, mbx * 2, mby * 2, chroma);
        count += 1;
    }
    (blocks, count)
}

/// 가로 띠 하나의 문법 상태: 적응 확률과, 이 띠의 MB 줄에 해당하는 이웃 기록(MB 정보 · 벡터 · 칸 크기 · 부호화 여부)만 빌린 것.
/// 문맥 · 벡터 예측은 같은 띠의 이웃만 본다 — 띠 위쪽 줄은 이 띠에 없는 것과 같다. 그래서 인코더는 띠마다 다른 스레드에서 부호화한다.
pub(crate) struct TransformBandSyntax<'a> {
    pub(crate) model: TransformModel,
    frame_vectors: FrameVectorList,
    /// 이 장에서 쓸 수 있는 참조 수
    references: usize,
    /// 색 블록의 한 변(`ScreenCodecProfile::chroma_block`)
    pub(crate) chroma_block: usize,
    first_mb_row: i32,
    mbs_wide: i32,
    stamp: u32,
    mb_info: &'a mut [MacroblockInfo],
    vectors: &'a mut [[i32; 2]],
    block_stamp: [&'a mut [u32]; 3],
    block_magnitude: [&'a mut [[u8; 64]]; 3],
    block_coded: [&'a mut [bool]; 3],
}

/// `rows` 를 이어진 MB 줄 범위들로 잘라 띠마다 한 조각씩 빌려 준다(`per_row` = MB 줄 하나의 원소 수).
fn split_into_bands<'a, T>(mut rest: &'a mut [T], per_row: usize, bands: &[Range<i32>]) -> Vec<&'a mut [T]> {
    let mut row = 0;
    let mut out = Vec::with_capacity(bands.len());
    for band in bands {
        let (_, after) = std::mem::take(&mut rest).split_at_mut((band.start - row) as usize * per_row);
        let (taken, after) = after.split_at_mut((band.end - band.start) as usize * per_row);
        out.push(taken);
        rest = after;
        row = band.end;
    }
    out
}

/// 띠마다 문법 상태를 만든다. 띠들은 서로 닿지 않는 오름차순 MB 줄 범위다.
pub(crate) fn band_syntaxes<'a>(
    mb_info: &'a mut [MacroblockInfo],
    vectors: &'a mut [[i32; 2]],
    grids: &'a mut [BlockGrid; 3],
    mbs_wide: i32,
    stamp: u32,
    bands: &[Range<i32>],
    model: &TransformModel,
    frame_vectors: FrameVectorList,
    references: usize,
    chroma_block: usize,
) -> Vec<TransformBandSyntax<'a>> {
    let (row, block_row) = (mbs_wide as usize, mbs_wide as usize * 4);
    let mut infos = split_into_bands(mb_info, row, bands).into_iter();
    let mut vectors = split_into_bands(vectors, block_row, bands).into_iter();
    let [g0, g1, g2] = grids;
    let mut stamps = [g0, g1, g2].map(|g| (split_into_bands(&mut g.stamp, block_row, bands).into_iter(), split_into_bands(&mut g.magnitude, block_row, bands).into_iter(), split_into_bands(&mut g.coded, block_row, bands).into_iter()));
    bands
        .iter()
        .map(|band| {
            let mut next = || stamps.each_mut().map(|(s, m, c)| (s.next().expect("band"), m.next().expect("band"), c.next().expect("band")));
            let [(s0, m0, c0), (s1, m1, c1), (s2, m2, c2)] = next();
            TransformBandSyntax {
                model: *model,
                frame_vectors,
                references,
                chroma_block,
                first_mb_row: band.start,
                mbs_wide,
                stamp,
                mb_info: infos.next().expect("band"),
                vectors: vectors.next().expect("band"),
                block_stamp: [s0, s1, s2],
                block_magnitude: [m0, m1, m2],
                block_coded: [c0, c1, c2],
            }
        })
        .collect()
}

impl TransformBandSyntax<'_> {
    /// 이 띠 안의 8x8 칸 번호(이번 장에 부호화된 칸만).
    #[inline]
    fn current_block(&self, plane: usize, gx: i32, gy: i32) -> Option<usize> {
        let blocks_wide = self.mbs_wide * 2;
        let y = gy - self.first_mb_row * 2;
        if gx < 0 || gx >= blocks_wide || y < 0 {
            return None;
        }
        let i = (y * blocks_wide + gx) as usize;
        (i < self.block_stamp[plane].len() && self.block_stamp[plane][i] == self.stamp).then_some(i)
    }

    fn block_index(&self, gx: i32, gy: i32) -> usize {
        ((gy - self.first_mb_row * 2) * self.mbs_wide * 2 + gx) as usize
    }

    fn predicted_vector(&self, gx: i32, gy: i32) -> [i32; 2] {
        let get = |x: i32, y: i32| self.current_block(0, x, y).map(|i| self.vectors[i]).unwrap_or([0, 0]);
        let (a, b, c) = (get(gx - 1, gy), get(gx, gy - 1), get(gx + 2, gy - 1));
        [median(a[0], b[0], c[0]), median(a[1], b[1], c[1])]
    }

    /// 인터 MB 의 벡터: 목록이 있으면 [목록에서?](문맥 = 이웃 둘이 목록을 썼나), 그렇다면 번호(고정 길이 이진 나무, 마디 문맥 = 왼쪽 MB 가
    /// 쓴 번호 그대로), 아니면 예측 벡터와의 차. 부호기는 벡터가 목록에 있으면 늘 번호로 쓴다. 반환 = 쓴 목록 번호.
    #[allow(clippy::too_many_arguments)]
    fn code_vector<C: BinaryCoder>(&mut self, coder: &mut C, predicted: [i32; 2], listed_neighbours: usize, left_index: Option<u8>, mv: &mut [i32; 2], corrupt: &mut bool) -> Option<u8> {
        let list = self.frame_vectors;
        let position = if C::ENCODES { list.position(*mv) } else { None };
        if list.len > 0 && coder.code_adaptive(&mut self.model.vector_from_list[listed_neighbours], position.is_some()) {
            let wanted = position.unwrap_or(0);
            let context = left_index.map_or(FRAME_VECTORS_MAX, |i| i as usize);
            let nodes = &mut self.model.vector_list_index[context];
            let index = match list.index_bits() {
                0 => 0,
                1 => coder.code_adaptive(&mut nodes[0], wanted & 1 == 1) as usize,
                _ => {
                    let high = coder.code_adaptive(&mut nodes[0], wanted >> 1 == 1) as usize;
                    let low = coder.code_adaptive(&mut nodes[1 + high], wanted & 1 == 1) as usize;
                    high * 2 + low
                }
            };
            match list.as_slice().get(index) {
                Some(&v) => *mv = v,
                None => *corrupt = true,
            }
            return Some(index as u8);
        }
        let p = predicted;
        for c in 0..2 {
            mv[c] = p[c] + code_signed(coder, &mut self.model, c, mv[c] - p[c], corrupt);
            if mv[c].abs() > VECTOR_COMPONENT_MAX {
                *corrupt = true;
            }
        }
        None
    }

    /// 칸(bx, by) 벡터의 예측: 왼쪽 · 위 · 오른쪽 위 칸(`up_left` 면 왼쪽 위 칸 — MB 의 넷째 칸은 오른쪽 위가 아직 없다)의 중앙값.
    fn predicted_block_vector(&self, bx: i32, by: i32, up_left: bool) -> [i32; 2] {
        let get = |x: i32, y: i32| self.current_block(0, x, y).map(|i| self.vectors[i]).unwrap_or([0, 0]);
        let (a, b) = (get(bx - 1, by), get(bx, by - 1));
        let c = if up_left { get(bx - 1, by - 1) } else { get(bx + 1, by - 1) };
        [median(a[0], b[0], c[0]), median(a[1], b[1], c[1])]
    }

    /// (같은 주파수 크기의 합, 왼쪽이 부호화됐나 + 2 · 위가 부호화됐나).
    fn neighbour_magnitudes(&self, plane: usize, gx: i32, gy: i32) -> ([u8; 64], usize) {
        let mut sum = [0u8; 64];
        let mut coded = 0;
        for (x, y) in [(gx - 1, gy), (gx, gy - 1)] {
            if let Some(i) = self.current_block(plane, x, y) {
                for (s, &m) in sum.iter_mut().zip(&self.block_magnitude[plane][i]) {
                    *s += m;
                }
                coded += (self.block_coded[plane][i] as usize) << (x == gx) as usize;
            }
        }
        (sum, coded)
    }

    /// MB 문법 전체(부호기 · 복호기 공용). 반환 = 이 MB 의 변환 블록 수(`transform_blocks`). 복호기의 `d.levels` 는 0 으로 비워 두고 부른다.
    pub(crate) fn code_macroblock<C: BinaryCoder>(&mut self, coder: &mut C, mbx: i32, mby: i32, d: &mut MacroblockData, corrupt: &mut bool) -> usize {
        let stamp = self.stamp;
        // 문맥 = 왼쪽 MB 의 `property` + 2 · 위 MB 의 `property`(이번 장 · 이 띠의 것만, 없으면 0)
        let neighbour_pair = |property: fn(&MacroblockInfo) -> bool| -> usize {
            let has = |x: i32, y: i32| {
                x >= 0 && y >= 0 && {
                    let e = &self.mb_info[(y * self.mbs_wide + x) as usize];
                    e.stamp == stamp && property(e)
                }
            };
            let row = mby - self.first_mb_row;
            has(mbx - 1, row) as usize + 2 * has(mbx, row - 1) as usize
        };
        let skips = neighbour_pair(|e| e.skip);
        let intras = neighbour_pair(|e| e.intra);
        let listed_neighbours = neighbour_pair(|e| e.list_index.is_some());
        let left_index = (mbx > 0)
            .then(|| self.mb_info[((mby - self.first_mb_row) * self.mbs_wide + mbx - 1) as usize])
            .filter(|e| e.stamp == stamp)
            .and_then(|e| e.list_index);
        let residual_neighbours = neighbour_pair(|e| e.residual);
        let split_neighbours = neighbour_pair(|e| e.four_vectors);
        let left_reference = (mbx > 0)
            .then(|| self.mb_info[((mby - self.first_mb_row) * self.mbs_wide + mbx - 1) as usize])
            .filter(|e| e.stamp == stamp)
            .and_then(|e| e.reference);
        let m = &mut self.model;
        d.skip = coder.code_adaptive(&mut m.skip[skips], d.skip);
        d.intra = !d.skip && coder.code_adaptive(&mut m.intra[intras], d.intra);
        let (gx, gy) = (mbx * 2, mby * 2);
        let quadrants = [(gx, gy), (gx + 1, gy), (gx, gy + 1), (gx + 1, gy + 1)].map(|(x, y)| self.block_index(x, y));
        let mut list_index = None;
        let mut residual = !d.skip;
        if d.skip || d.intra {
            d.reference = 0;
            d.mv = [0; 2];
            d.four_vectors = None;
            d.sharp_chroma = false;
            d.weighted = false;
            d.weight_scale = 64;
            d.weight_offset = 0;
            for i in quadrants {
                self.vectors[i] = [0, 0];
            }
        } else {
            // 참조 번호: 고정 길이 이진 나무(장 벡터 목록 번호와 같은 꼴), 마디 문맥 = 왼쪽 MB 의 참조 번호
            let nodes = &mut self.model.reference_index[left_reference.map_or(TRANSFORM_REFERENCES_MAX, |r| r as usize)];
            let wanted = d.reference;
            d.reference = if self.references > 1 {
                let high = coder.code_adaptive(&mut nodes[0], wanted >> 1 == 1) as usize;
                high * 2 + coder.code_adaptive(&mut nodes[1 + high], wanted & 1 == 1) as usize
            } else {
                0
            };
            if d.reference >= self.references {
                *corrupt = true;
                d.reference = 0;
            }
            d.weighted = d.reference == 0 && coder.code_adaptive(&mut self.model.weighted_prediction, d.weighted);
            if d.weighted {
                code_weight_values(coder, &mut self.model, &mut d.weight_scale, &mut d.weight_offset, corrupt);
                if !(0..=128).contains(&d.weight_scale) || d.weight_offset.abs() > 1020 {
                    *corrupt = true;
                }
            } else {
                d.weight_scale = 64;
                d.weight_offset = 0;
            }
            let split = d.reference == 0 && coder.code_adaptive(&mut self.model.four_vectors[split_neighbours], d.four_vectors.is_some());
            if split {
                // 칸 차례로 쓰고 곧바로 격자에 적는다 — 뒤 칸의 예측이 앞 칸을 읽는다
                let mut vectors = d.four_vectors.unwrap_or_default();
                for (q, v) in vectors.iter_mut().enumerate() {
                    let (bx, by) = (gx + (q & 1) as i32, gy + (q >> 1) as i32);
                    let predicted = self.predicted_block_vector(bx, by, q == 3);
                    self.code_vector(coder, predicted, listed_neighbours, left_index, v, corrupt);
                    let i = self.block_index(bx, by);
                    self.vectors[i] = *v;
                    self.block_stamp[0][i] = stamp;
                }
                d.four_vectors = Some(vectors);
                d.mv = vectors[0];
            } else {
                d.four_vectors = None;
                list_index = self.code_vector(coder, self.predicted_vector(gx, gy), listed_neighbours, left_index, &mut d.mv, corrupt);
                // 앞 장 화면은 정수 화소로만 읽는다
                if d.reference > 0 && (d.mv[0] & 3 != 0 || d.mv[1] & 3 != 0) {
                    *corrupt = true;
                }
                for i in quadrants {
                    self.vectors[i] = d.mv;
                    self.block_stamp[0][i] = stamp;
                }
            }
            let vectors = d.four_vectors.unwrap_or([d.mv; 4]);
            // 4:2:0 의 색은 늘 쌍선형이라 이 비트가 없다
            d.sharp_chroma = self.chroma_block == 16 && has_fraction(&vectors) && coder.code_adaptive(&mut self.model.sharp_chroma_prediction, d.sharp_chroma);
            // 부호기: 고른 배치의 수준값이 모두 0 이면 잔차 없음이다(배치와 무관하게 복원이 예측 그대로라 같은 뜻이다)
            let has_residual = C::ENCODES && {
                let (blocks, count) = transform_blocks(mbx, mby, d.t16, self.chroma_block);
                blocks[..count].iter().enumerate().any(|(b, block)| d.levels[b][..block.5 * block.5].iter().any(|&v| v != 0))
            };
            residual = coder.code_adaptive(&mut self.model.inter_residual[residual_neighbours], has_residual);
        }
        let intra = d.intra as usize;
        // 잔차 없는 인터 MB 는 16x16 배치로 둔다 — 빈 블록 셋이라 복원은 예측 그대로다
        d.t16 = !d.skip && (!residual || coder.code_adaptive(&mut self.model.t16[intra], d.t16));
        self.mb_info[((mby - self.first_mb_row) * self.mbs_wide + mbx) as usize] = MacroblockInfo {
            stamp,
            skip: d.skip,
            intra: d.intra,
            t16: d.t16,
            list_index,
            residual,
            four_vectors: d.four_vectors.is_some(),
            reference: (!d.skip && !d.intra).then_some(d.reference as u8),
        };
        let (blocks, count) = transform_blocks(mbx, mby, d.t16, self.chroma_block);
        let may_split = residual && !d.intra && !d.t16;
        for (b, &(plane, _, _, bx, by, n)) in blocks[..count].iter().enumerate() {
            let split = if may_split && plane == 0 {
                let context = (b > 0 && d.split4[b - 1]) as usize;
                coder.code_adaptive(&mut self.model.split4[context], d.split4[b])
            } else {
                false
            };
            if b < 4 {
                d.split4[b] = split;
            }
            // 4x4 넷이면 블록마다 따로 쓰고, 크기 문맥 · 이웃 크기는 8x8 의 같은 주파수 자리로 옮겨 센다
            let (parts, part_size, kind, to_zigzag8): (usize, usize, usize, &[u8]) = if split {
                (4, 16, 1, &ZIGZAG4_TO_ZIGZAG8)
            } else if n == 16 {
                // 색 16x16 은 밝기 16x16 과 문맥을 따로 쓴다 — 색 잔차는 낮은 주파수에 몰리고 블록이 더 자주 빈다
                (1, 256, if plane == 0 { 2 } else { 3 }, &ZIGZAG16_TO_ZIGZAG8)
            } else {
                // 4:2:0 의 색 8x8 은 색 종류(3)의 칸을 쓴다 — 그 프로필에는 색 16x16 이 없어 칸이 겹치지 않는다
                (1, 64, if plane == 0 { 0 } else { 3 }, &IDENTITY8)
            };
            let (neighbours, coded) = if residual { self.neighbour_magnitudes(plane, bx, by) } else { ([0; 64], 0) };
            let (mut nonzero, mut end) = (0, 0);
            let mut magnitudes = [0u8; 64];
            for part in 0..parts {
                let levels = &mut d.levels[b][part * part_size..(part + 1) * part_size];
                let (part_nonzero, part_end) =
                    if residual { code_coefficient_block(coder, &mut self.model, kind, plane.min(1), intra, levels, &neighbours, coded, to_zigzag8, corrupt) } else { (0, 0) };
                nonzero += part_nonzero;
                for (k, &v) in levels[..part_end].iter().enumerate() {
                    let j = to_zigzag8[k] as usize;
                    magnitudes[j] = magnitudes[j].max(v.unsigned_abs().min(2) as u8);
                }
                end = if split { 64 } else { part_end };
            }
            d.level_end[b] = end;
            // 16x16 과 색 블록은 MB 의 칸 넷에 적는다 — 이웃 MB 가 제 자리의 왼쪽 · 위 칸으로 읽는다
            for c in 0..(if n == 16 || plane > 0 { 4 } else { 1 }) {
                let i = self.block_index(bx + (c & 1), by + (c >> 1));
                self.block_stamp[plane][i] = stamp;
                self.block_coded[plane][i] = nonzero > 0 || d.intra;
                self.block_magnitude[plane][i] = magnitudes;
            }
        }
        count
    }
}

/// H.263 Annex J(1998) 식 디블로킹의 한 장 몫 판정 재료. 두 블록이 다 이번 장 변환 MB 이고 둘 중 하나라도 계수가 있을 때, 16x16 변환 안쪽
/// 경계는 빼고 거른다. 판정은 8x8 칸 경계마다 한 번이라 화소 값과 무관하다 — 세로 경계를 모두 거른 뒤 가로 경계를 거른다.
struct DeblockingFrame<'a> {
    grids: &'a [BlockGrid; 3],
    info: &'a [MacroblockInfo],
    mask: &'a [bool],
    mbs_wide: i32,
    stamp: u32,
    step: i32,
}

impl DeblockingFrame<'_> {
    /// 거르는 경계는 두 칸이 다 이번 장 변환 MB 일 때뿐이라 변환 MB 안의 칸만 본다(경계의 오른쪽 · 아래 칸이 든 MB 에서 센다).
    /// 같은 방향의 경계끼리는 고치는 화소가 겹치지 않으므로 MB 차례로 돌아도 래스터 차례와 결과가 같다.
    /// 경계 a · b 를 거르는 때: 두 칸이 든 MB 가 다 변환 MB 이고, 둘 중 하나라도 이번 장에 계수가 있고, 16x16 변환 안쪽 경계가 아니다.
    /// 판정을 MB 의 경계 종류(왼쪽 · 위 MB 와의 경계 / MB 안)마다 펼쳐 둔다 — 경계마다 칸 좌표에서 MB 를 다시 세던 판정이 1080p 동영상의
    /// 디블로킹 시간의 절반을 넘었다. 칸은 늘 격자 안이다(변환 MB 의 칸).
    fn filter_plane(&self, plane: usize, p: &mut Plane) {
        if p.macroblock == SUBSAMPLED_BLOCK as i32 {
            return self.filter_subsampled_chroma(plane, p);
        }
        let strength = ((self.step * DEBLOCK_STRENGTH_PER_1024) >> 10).max(1);
        let (lo, hi) = if plane == 0 { (0, 1020) } else { (-512, 512) };
        let mbs_wide = self.mbs_wide as usize;
        let g = &self.grids[plane];
        let blocks_wide = g.blocks_wide as usize;
        let coded = |cx: usize, cy: usize| {
            let i = cy * blocks_wide + cx;
            g.stamp[i] == self.stamp && g.coded[i]
        };
        let inside_16x16 = |mb: usize| {
            let e = &self.info[mb];
            e.stamp == self.stamp && (e.t16 || (plane > 0 && !e.skip))
        };
        let transform_macroblocks = || self.mask.iter().enumerate().filter(|(_, &m)| m).map(|(mb, _)| (mb, mb % mbs_wide, mb / mbs_wide));
        let stride = p.stride;
        // 세로 경계: 경계를 사이에 둔 네 화소를 8줄에서 모아 거르고 되돌린다
        for (mb, mbx, mby) in transform_macroblocks() {
            let (left_is_transform, inside) = (mbx > 0 && self.mask[mb - 1], inside_16x16(mb));
            for cy in mby * 2..mby * 2 + 2 {
                let (left, middle, right) = (left_is_transform && coded(mbx * 2 - 1, cy), coded(mbx * 2, cy), coded(mbx * 2 + 1, cy));
                for (cx, filters) in [(mbx * 2, left_is_transform && (left || middle)), (mbx * 2 + 1, !inside && (middle || right))] {
                    if filters {
                        let i = p.index(cx as i32 * 8 - 2, cy as i32 * 8);
                        deblock_vertical_edge(&mut p.data[i..i + 7 * stride + 4], stride, strength, lo, hi);
                    }
                }
            }
        }
        // 가로 경계: 경계 위아래 네 줄이 각각 이어진 8화소다
        for (mb, mbx, mby) in transform_macroblocks() {
            let (up_is_transform, inside) = (mby > 0 && self.mask[mb - mbs_wide], inside_16x16(mb));
            for (cy, edge) in [(mby * 2, 0), (mby * 2 + 1, 1)] {
                for cx in mbx * 2..mbx * 2 + 2 {
                    let filters = if edge == 0 {
                        up_is_transform && (coded(cx, cy - 1) || coded(cx, cy))
                    } else {
                        !inside && (coded(cx, cy - 1) || coded(cx, cy))
                    };
                    if filters {
                        let i = p.index(cx as i32 * 8, cy as i32 * 8 - 2);
                        deblock_horizontal_edge(&mut p.data[i..i + 3 * stride + 8], stride, strength, lo, hi);
                    }
                }
            }
        }
    }

    /// 4:2:0 색 평면: MB 하나가 색 8x8 하나라 거르는 경계는 MB 경계뿐이다(경계 자리는 H.263 부속 J 처럼 4:2:0 색 8x8 경계, 식 · 세기는
    /// 밝기와 같은 이 코덱의 것).
    /// 두 MB 가 다 변환 MB 이고 둘 중 하나라도 이번 장에 그 색 블록의 계수가 있을 때 — 세로 경계를 모두 거른 뒤 가로 경계.
    fn filter_subsampled_chroma(&self, plane: usize, p: &mut Plane) {
        let strength = ((self.step * DEBLOCK_STRENGTH_PER_1024) >> 10).max(1);
        let (mbs_wide, stride) = (self.mbs_wide as usize, p.stride);
        let g = &self.grids[plane];
        let blocks_wide = g.blocks_wide as usize;
        // 색 블록은 MB 의 칸 넷에 같은 값으로 적혀 있다 — 왼쪽 위 칸을 본다
        let coded = |mb: usize| {
            let i = (mb / mbs_wide) * 2 * blocks_wide + (mb % mbs_wide) * 2;
            g.stamp[i] == self.stamp && g.coded[i]
        };
        let transform_macroblocks = || self.mask.iter().enumerate().filter(|(_, &m)| m).map(|(mb, _)| (mb, mb % mbs_wide, mb / mbs_wide));
        for (mb, mbx, mby) in transform_macroblocks() {
            if mbx > 0 && self.mask[mb - 1] && (coded(mb - 1) || coded(mb)) {
                let i = p.index(mbx as i32 * 8 - 2, mby as i32 * 8);
                deblock_vertical_edge(&mut p.data[i..i + 7 * stride + 4], stride, strength, -512, 512);
            }
        }
        for (mb, mbx, mby) in transform_macroblocks() {
            if mby > 0 && self.mask[mb - mbs_wide] && (coded(mb - mbs_wide) || coded(mb)) {
                let i = p.index(mbx as i32 * 8, mby as i32 * 8 - 2);
                deblock_horizontal_edge(&mut p.data[i..i + 3 * stride + 8], stride, strength, -512, 512);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_macroblocks_are_read_inside_the_picture_even_far_outside() {
        let (w, h) = (20, 18);
        let rgb: Vec<u32> = (0..w * h).map(|i| 0xff00_0000 | ((i as u32).wrapping_mul(2654435761) >> 8)).collect();
        let (mut inside, mut clamped) = (EMPTY_MACROBLOCK, EMPTY_MACROBLOCK);
        load_history_macroblock(&rgb, w, h, 2, 1, &mut inside);
        let mut direct = EMPTY_MACROBLOCK;
        let window: Vec<u32> = (0..256).map(|k| rgb[((1 + k / 16) * w + 2 + k % 16) as usize]).collect();
        load_macroblock_pixels(&window, 16, 16, 0, 0, &mut direct);
        assert!(inside.planes == direct.planes, "a block inside the picture is the plain conversion");
        // 손상된 벡터가 화면 밖 멀리를 가리켜도 가장자리 화소를 되풀이할 뿐 화면 밖을 읽지 않는다
        for (x, y) in [(-1000, -1000), (1000, 5), (5, 1000), (w - 3, h - 2)] {
            load_history_macroblock(&rgb, w, h, x, y, &mut clamped);
        }
        load_history_macroblock(&rgb, w, h, -1000, -1000, &mut clamped);
        let mut corner = EMPTY_MACROBLOCK;
        load_macroblock_pixels(&vec![rgb[0]; 256], 16, 16, 0, 0, &mut corner);
        assert!(clamped.planes == corner.planes, "far outside reads the nearest corner");
    }

    /// 밝기 벡터 검사(`vector_in_range`)를 지난 어떤 벡터도(칸 벡터 넷의 합에서 낸 것 포함) 4:2:0 색 쌍선형이 색 평면 여백 밖을 읽지 않는다.
    /// 최악값: 밝기 MB 왼쪽 끝 −32 → 색 −16, 오른쪽 끝 채운 폭 + 16 → 색 채운 폭/2 + 8 에서 8칸 + 쌍선형 한 칸 = 색 채운 폭/2 + 17 (끝 제외).
    /// 쌍선형 커널은 두 몫 중 하나라도 0 이 아니면 두 축 모두 9칸을 읽으므로 모델도 그렇게 센다.
    #[test]
    fn subsampled_chroma_reads_stay_inside_the_chroma_margin_for_every_vector_that_passes_the_luma_check() {
        let (pw, ph) = (48, 32);
        let plane = Plane::new_subsampled(pw / 2, ph / 2).unwrap();
        let (mut lowest, mut highest_end) = (i32::MAX, i32::MIN);
        let mut seed = 77u32;
        let mut next = move |m: i32| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed >> 8) as i32 % m
        };
        let mut out = EMPTY_MACROBLOCK;
        let mut check = |x0: i32, y0: i32, c: [i32; 2]| {
            for axis in 0..2 {
                let start = [x0, y0][axis] / 2 + (c[axis] >> 2);
                let end = start + 8 + ((c[0] | c[1]) & 3 != 0) as i32;
                let side = [pw, ph][axis] / 2;
                assert!(start >= -PLANE_MARGIN && end <= side + PLANE_MARGIN, "origin ({x0},{y0}) chroma vector {c:?}");
                lowest = lowest.min(start);
                highest_end = highest_end.max(end - side);
            }
            out = EMPTY_MACROBLOCK;
            predict_subsampled_chroma(&[plane.clone(), plane.clone(), plane.clone()], x0, y0, c, &mut out);
        };
        let limit = (VECTOR_OUTSIDE_LIMIT + pw) * 4 + 8;
        for mby in 0..ph / 16 {
            for mbx in 0..pw / 16 {
                let (x0, y0) = (mbx * 16, mby * 16);
                let inside: Vec<i32> = (-limit..=limit).filter(|&v| vector_in_range(pw, ph, x0, y0, 16, [v, 0]) && vector_in_range(pw, ph, x0, y0, 16, [0, v])).collect();
                for &v in &inside {
                    check(x0, y0, chroma_vector([v, v], None));
                }
                for _ in 0..4000 {
                    let pick = |n: &mut dyn FnMut(i32) -> i32| if n(4) == 0 { inside[if n(2) == 0 { 0 } else { inside.len() - 1 }] } else { inside[n(inside.len() as i32) as usize] };
                    let four: [[i32; 2]; 4] = std::array::from_fn(|_| [pick(&mut next), pick(&mut next)]);
                    check(x0, y0, chroma_vector(four[0], Some(&four)));
                }
            }
        }
        // 위 최악값이 실제로 닿는다 — 검사가 빈 것이 아니다
        assert_eq!((lowest, highest_end), (-16, 17));
    }

    #[test]
    fn the_frame_vector_list_round_trips_and_refuses_damage() {
        let list = FrameVectorList::from_vectors([[-37, -17], [0, 0], [-37, -17], [VECTOR_COMPONENT_MAX, -VECTOR_COMPONENT_MAX], [5, 6], [7, 8]]);
        assert_eq!(list.as_slice(), &[[-37, -17], [0, 0], [VECTOR_COMPONENT_MAX, -VECTOR_COMPONENT_MAX], [5, 6]], "repeats dropped, at most four");
        let mut bytes = Vec::new();
        put_frame_vector_list(&mut bytes, &list);
        bytes.push(0xAB);
        assert_eq!(take_frame_vector_list(&bytes), Ok((list, 17)));
        assert_eq!(take_frame_vector_list(&[0]), Ok((FrameVectorList::default(), 1)));
        let damaged = |at: usize, value: u8| {
            let mut b = bytes.clone();
            b[at] = value;
            take_frame_vector_list(&b).is_err()
        };
        assert!(damaged(0, FRAME_VECTORS_MAX as u8 + 1), "too many vectors");
        assert!(damaged(10, 0x7F), "component beyond the syntax limit");
        let mut repeated = bytes.clone();
        repeated.copy_within(1..5, 5);
        assert!(take_frame_vector_list(&repeated).is_err(), "a repeated vector");
        assert!(take_frame_vector_list(&bytes[..12]).is_err() && take_frame_vector_list(&[]).is_err(), "cut short");
    }

    #[test]
    fn transform_bands_follow_the_candidate_count_and_their_header_refuses_damage() {
        let mbs_wide = 64;
        // 34 MB 줄 x 64 = 2176 MB → 띠 둘
        let candidates = vec![true; 34 * mbs_wide];
        let plenty = usize::MAX;
        let bands = choose_transform_bands(&candidates, mbs_wide, plenty);
        assert_eq!(bands, vec![0..17, 17..34]);
        assert_eq!(choose_transform_bands(&candidates, mbs_wide, 1), vec![0..34], "one band allowed");
        assert_eq!(choose_transform_bands(&candidates[..10 * mbs_wide], mbs_wide, plenty), vec![0..10]);
        let many = choose_transform_bands(&vec![true; 300 * mbs_wide], mbs_wide, plenty);
        assert_eq!(many.len(), TRANSFORM_BANDS_MAX);
        assert!(many.windows(2).all(|w| w[0].end == w[1].start && w[0].start < w[0].end));

        let parts = vec![vec![1u8, 2, 3], vec![4u8, 5]];
        let mut bytes = Vec::new();
        put_transform_band_header(&mut bytes, &bands, &parts);
        bytes.extend(parts.concat());
        let (read_bands, read_parts) = take_transform_band_header(&bytes, 34).unwrap();
        assert_eq!(read_bands, bands);
        assert_eq!(read_parts, vec![&[1u8, 2, 3][..], &[4u8, 5][..]]);
        let damaged = |at: usize, value: u8| {
            let mut b = bytes.clone();
            b[at] = value;
            take_transform_band_header(&b, 34).is_err()
        };
        assert!(damaged(0, 0) && damaged(0, TRANSFORM_BANDS_MAX as u8 + 1) && damaged(0, 3), "band count");
        assert!(damaged(1, 1), "first band not at row 0");
        assert!(damaged(7, 0) && damaged(7, 34), "second start row 0 or past the frame");
        assert!(damaged(3, 9) && damaged(3, 2), "band lengths that do not add up to the bytes");
        let mut longer = bytes.clone();
        longer.push(0);
        assert!(take_transform_band_header(&longer, 34).is_err(), "a byte after the last band");
        assert!(take_transform_band_header(&bytes[..4], 34).is_err() && take_transform_band_header(&[], 34).is_err());
    }

    /// MB 문법이 4x4 나눔(블록마다) · 색 필터 고르기 · 수준값을 그대로 되돌려 준다 — 부호기와 복호기가 같은 함수를 돌므로 한쪽만 바뀐 실수를 잡는다.
    /// 동영상 프로필(4:2:0)은 색 블록이 8x8 이고 [색 8탭?] 비트가 없다 — 같은 MB 들이 그 문법으로도 돌아온다.
    #[test]
    fn macroblock_syntax_round_trips_split_blocks_weights_references_and_the_chroma_filter_choice() {
        for profile in [crate::ScreenCodecProfile::Screen, crate::ScreenCodecProfile::Video] {
            macroblock_syntax_round_trip(profile);
        }
    }

    fn macroblock_syntax_round_trip(profile: crate::ScreenCodecProfile) {
        use crate::binary_range_coder::{RangeDecoder, RangeEncoder};
        let chroma = profile.chroma_block();
        let mut seed = 5u32;
        let mut next = |m: u32| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed >> 8) % m
        };
        let mut sent = Vec::new();
        for _ in 0..8 {
            let mut d = MacroblockData { mv: [next(9) as i32 - 4, next(9) as i32 - 4], t16: next(3) == 0, ..MacroblockData::default() };
            d.split4 = std::array::from_fn(|_| !d.t16 && next(2) == 1);
            d.sharp_chroma = chroma == 16 && has_fraction(&[d.mv]) && next(2) == 1;
            // 밝기 보상 값도 그대로 돌아와야 한다 — 같은 값 · 다른 값 · 보상 없음이 섞이게
            d.weighted = next(3) > 0;
            (d.weight_scale, d.weight_offset) = if d.weighted && next(2) == 0 { (70, -12) } else if d.weighted { (40 + next(60) as i32, (next(50) as i32 - 25) * WEIGHT_OFFSET_UNIT) } else { (64, 0) };
            // 앞 장 참조 MB 는 정수 화소 벡터 하나뿐이다(밝기 보상 · 8탭 색 플래그가 없다)
            d.reference = next(TRANSFORM_REFERENCES_MAX as u32) as usize;
            if d.reference > 0 {
                (d.mv, d.sharp_chroma, d.weighted, d.weight_scale, d.weight_offset) = ([d.mv[0] * 4, d.mv[1] * 4], false, false, 64, 0);
            }
            let (blocks, count) = transform_blocks(0, 0, d.t16, chroma);
            for (b, block) in blocks[..count].iter().enumerate() {
                for v in d.levels[b][..block.5 * block.5].iter_mut() {
                    *v = match next(16) {
                        0 => next(600) as i32 - 300,
                        1..=3 => next(5) as i32 - 2,
                        _ => 0,
                    };
                }
            }
            sent.push(d);
        }
        let code = |layer: &mut TransformLayer, coder: &mut dyn FnMut(&mut TransformBandSyntax, i32, i32, &mut MacroblockData, &mut bool), macroblocks: &mut [MacroblockData]| {
            layer.stamp += 1;
            let (mbs_wide, stamp, model) = (layer.mbs_wide, layer.stamp, layer.model);
            let chroma_block = layer.profile.chroma_block();
            let mut syntax =
                band_syntaxes(&mut layer.mb_info, &mut layer.vectors, &mut layer.grids, mbs_wide, stamp, &[0..layer.mbs_high], &model, FrameVectorList::default(), TRANSFORM_REFERENCES_MAX, chroma_block)
                    .pop()
                    .unwrap();
            let mut corrupt = false;
            for (i, d) in macroblocks.iter_mut().enumerate() {
                coder(&mut syntax, i as i32 % 4, i as i32 / 4, d, &mut corrupt);
            }
            assert!(!corrupt);
        };
        let mut encoder = RangeEncoder::new(Vec::new());
        code(&mut TransformLayer::new(64, 32, profile).unwrap(), &mut |s, x, y, d, c| _ = s.code_macroblock(&mut encoder, x, y, d, c), &mut sent.clone());
        let bytes = encoder.finish();
        let mut decoder = RangeDecoder::new(&bytes);
        let mut received = vec![MacroblockData::default(); sent.len()];
        code(&mut TransformLayer::new(64, 32, profile).unwrap(), &mut |s, x, y, d, c| _ = s.code_macroblock(&mut decoder, x, y, d, c), &mut received);
        for (a, b) in sent.iter().zip(&received) {
            assert_eq!((a.mv, a.t16, a.sharp_chroma, a.reference), (b.mv, b.t16, b.sharp_chroma, b.reference));
            assert_eq!((a.weighted, a.weight_scale, a.weight_offset), (b.weighted, b.weight_scale, b.weight_offset));
            let (blocks, count) = transform_blocks(0, 0, a.t16, chroma);
            for (k, block) in blocks[..count].iter().enumerate() {
                if block.0 == 0 && block.5 == 8 {
                    assert_eq!(a.split4[k], b.split4[k], "block {k}");
                }
                assert_eq!(&a.levels[k][..block.5 * block.5], &b.levels[k][..block.5 * block.5], "block {k}");
            }
        }
    }

}
