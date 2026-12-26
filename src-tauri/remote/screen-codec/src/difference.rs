//! 장 조립 — 구조 탐색(제안) → MB 방식 결정(J = D + λR) → 구조층 쓰기 → 무손실 화소층 / 변환층 → 복원 해시.
//!
//! 방식은 모두 같은 비용 J = D + λR 로 고른다(설계서 §8 규칙 2). MB(16x16)마다 `묶음`(8x8 넷이 각각 그대로 · 채우기 · 복사 · 무손실 화소)과
//! `변환`(변환층이 그리고, 앞 장 그대로 둘 8x8 만 비트로 남긴다)을 견준다. 묶음 안에서도 채우기 · 복사 · 무손실 화소는 비트로 견준다 —
//! 구조 탐색은 후보를 **제안**만 하고, 찾은 복사 · 단색이라고 다른 방식을 건너뛰지 않는다.
//! - R: 구조층 명령은 쓰는 차례대로 고른 명령을 배워 가는 모델 사본으로 센 비트(MB 방식 · 남김 비트는 장 시작 확률), 무손실 · 변환은
//!   두 층의 결정적 추정에 전역 보정 계수 하나씩(앞 장들의 실제/추정 비율).
//! - D: 묶음은 0(화소 그대로), 변환은 추정 왜곡. λ = 2 · Q² / 16(Q = 변환 양자화 간격, 8비트 단위). 화소 내용으로 방식을 고르거나
//!   후보를 거르지 않고, 방식 사이의 조기 종료는 비용 비교로만 한다(무손실 추정의 누적 비트가 다른 방식의 비용을 넘는 순간 그만 센다,
//!   묶음 비용이 변환의 가장 싼 비용 — 1비트로 친다 — 보다 작으면 변환을 따져 보지 않는다).
//!
//! 무손실 화소 블록이 있는 묶음 MB 는 구조층에 문맥 벡터 하나를 더 쓴다: 무손실 층이 그 MB 에서 `age` 장 앞 화면을 (x + dx, y + dy) 로 읽는다
//! (움직이는 글자 · 흐르는 차트가 앞 장에 그대로 있는데 화소까지 맞지 않아 복사가 안 되는 곳). 방식을 다 정한 뒤 MB 마다
//! {0, 같은 MB 줄에서 바로 앞에 고른 것, 이 장의 복사가 많이 쓴 앞 장 화면 벡터 넷} 가운데 비트가 가장 적은 것을 고른다.
//!
//! 화질 눈금 0 은 무손실이다 — 변환 후보를 만들지 않을 뿐 나머지는 같다. 1 ~ 63 은 변환 양자화 눈금 그대로다.
//! 변환 눈금 0(간격 0.5)도 원본과 다른 화소를 내므로 "가장 좋은 눈금 = 원본 그대로" 를 지키려면 0 을 무손실에 줘야 한다.
//!
//! ## 비트열 명세(gsc1)
//! 스트림 머리(`lib.rs`): `GSC1` · 표시 폭 u16 LE · 높이 u16 LE(1 ~ 8192) · 세로 기둥 수 u8(1 ~ 4) · 코덱 인자(지금은 0바이트 — 남으면 열기 거절).
//! 동영상 프로필(gsc2)은 머리가 `GSC2` 이고 기둥 수 뒤에 프로필 바이트 1 이 붙는다 — 장 문법은 아래 그대로이고 변환층 안만 다르다(색 잔차가
//! 반 해상도, `transform_layer` 머리 주석).
//! 큰 블록 프로필(gsc3)은 머리가 `GSC3` · 폭 · 높이뿐이고 기둥은 늘 하나다. 장 문법에서 다른 곳은 넷이다: q 자리의 바이트가 간격 번호(0 ~ 127,
//! `large_block_tables`)이고, 구조층에 벡터 목록이 없고(`structure_layer` 머리 주석), 무손실 화소층이 띠 머리 없는 띠 하나이고 확률을 섞지 않으며
//! (`exact_layer` 머리 주석), 변환층 구간이 큰 블록 변환층(`large_block_syntax` 머리 주석)이다.
//! 안쪽 그림은 두 변을 8의 배수(최소 16)로 채운 크기다. 정수는 모두 LE, varint 는 7비트씩 아래부터(최대 5바이트).
//! 채운 그림은 세로 기둥으로 나뉘고 기둥마다 아래 장이 따로 돈다 — 기둥 경계와 기둥 장을 잇는 모양은 `screen_columns` 머리 주석. 기둥이
//! 하나면 장은 아래 그대로다. 이 아래의 "캔버스 · 장" 은 기둥 하나의 것이다.
//! 장 하나: [종류 u8: 1 = 초기화 장, 2 = 변환층 있음, 그 밖의 비트는 거절][varint 순번 — 초기화 장에서 0, 장마다 1씩(2^32 에서 돈다)]
//! [q u8 — 변환이 있을 때만, 0 ~ 63][varint 길이 + 구조층(MB 방식 · 8x8 명령 · 문맥 벡터 — `structure_layer` 머리 주석)]
//! [무손실 화소층(변환이 있으면 varint 길이를 앞에) — 띠 머리 · 띠들(`exact_layer` 머리 주석)]
//! [변환층 — 있을 때: 장 벡터 목록 · 띠 머리 · 띠들(`transform_layer` 머리 주석)][복원 해시 u32 LE — 이 장에서 바뀐 블록을 반영한 캔버스 전체의 해시].
//! 마지막 층은 장 끝 - 4 까지라 길이를 쓰지 않는다. 층을 푸는 차례가 위의 차례다(무손실 · 변환층은 구조층이 정한 블록만 쓴다).
//! 오류 규약: 층 구간마다 복호기는 부호기가 쓴 만큼만 받는다(뒤에 덧붙은 바이트 · 순번 틈 · 모르는 종류 · 범위 밖 값 · 해시 불일치는 모두 `Err`).
//! `Err` 뒤 디코더 상태는 쓸 수 없고, 겉면(`ScreenDecoder`)은 다음 초기화 장까지 `NeedsReset` 으로 답한다. 화소 복원은 정수 연산만으로 정해진다.
//! 비트열을 바꾸면 `SCREEN_CODEC_NAME` 을 올리고 `bitstream_fixed_vectors` 의 표를 다시 적는다.
//!
//! 한 장에서 캔버스가 바뀌는 곳은 구조층 명령이 "그대로" 가 아닌 블록뿐이다(무손실 · 변환층도 그 안의 부호화 블록만 쓴다). 그래서 장 조립의
//! 복사 · 해시는 그 블록만 한다 — 글자 하나 친 장에 1080p 전체를 베끼고 훑던 몇 ms 가 없어진다.
//!
//! 디코더가 잡는 메모리(타일 기억이 다 찼을 때 1080p 약 155MB, 8192x8192 약 2.6GB — 어느 쪽도 WASM 의 4GiB 주소 안이다):
//! 캔버스 4B/화소 · 구조층 직전 화면과 그 앞 장들 `HISTORY_AGES` x 4B/화소 · 변환 평면 6장 2B/화소(여백 40 포함) · 변환 격자 3 x 73B/8x8 블록 ·
//! 블록 명령 16B/블록 · 블록이 바뀐 장 4B/블록 · 문맥 벡터와 그 오프셋 24B/MB · 복원 해시 8B/블록 · 무손실 모델 고정 약 8MB(띠 시작값 사본 포함) · 타일 기억 최대 64MiB, 그리고 뷰어(wasm_abi)의
//! RGBA 사본 4B/화소. 8192x8192 = 256 + 1024 + 785 + 219 + 16 + 4 + 8 + 8 + 64 + 256 MiB. 큰 버퍼는 `try_filled_vec` 로 잡아 실패하면
//! 열기 · 초기화 장을 거절한다.

use crate::encoder_threads::EncoderThreads;
use crate::exact_layer::{ContextOffset, ExactLayer, ExactTemporalContext};
use crate::large_block_layer::{LargeBlockLayer, Screen};
use crate::large_block_search::LargeBlockEncoder;
use crate::quick_decision::{decide_transform_cells, fresh_pixels, QuickInputs};
use crate::reconstruction_hash::ReconstructionHash;
use crate::structure_layer::{
    block_class, block_op_context, run_busy_pieces, BlockOp, ContextVector, StructureDecoder, StructureFrame, StructureGeometry, StructureModel, StructureReconstruction,
    BLOCK_OP_CONTEXTS, HISTORY_AGES, SOURCE_PREVIOUS,
};
use crate::structure_search::{frequent_motion_vectors, BlockProposal, StructureSearch};
use crate::transform_layer::{TransformLayer, TRANSFORM_STEP};
use crate::transform_search::BundleQuote;
use crate::{EncodedScreenFrame, ScreenCodecError, ScreenCodecProfile, SCREEN_BLOCK};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

const FRAME_RESET: u8 = 1;
const FRAME_HAS_TRANSFORM: u8 = 2;
const FRAME_HASH_BYTES: usize = 4;
/// λ = 이 값 · Q² / 16.
const LAMBDA_SCALE: f64 = 2.0;
/// 초기화 장(빈 무손실 모델)의 무손실 실제/추정 비율. 첫 장 측정값은 0.13~0.55(중앙 0.27)지만 120장 시험에서 0.25 가 0.2 보다
/// video_window +3.1% · slides +0.3% 나빠 0.2 를 둔다(시제품 측정).
const EXACT_FIRST_FRAME_RATIO: f64 = 0.2;
/// 큰 블록 변환층이 쓰는 비트 / `quick_decision` 의 어림: 뒤 장, 초기화 장.
const LARGE_BLOCK_BIT_RATIO: [f64; 2] = [0.45, 1.0];
/// 큰 블록 변환층은 초기화 장을 눈금 이만큼 더 곱게 그린다 — 뒤 장들이 거기에 기댄다.
const LARGE_BLOCK_RESET_FINER: u8 = 2;
/// 묶음은 큰 블록 변환보다 이만큼까지 비싸도 고른다 — 오차 없이 그린 칸은 뒤 장들이 그대로 물려받는다.
const BUNDLE_WORTH: f64 = 1.1;
/// 새 화소 하나가 무손실에서 쓰는 비트의 하한: 뒤 장, 초기화 장. 그리고 화면이 통째로 바뀐 장에서 믿는 상한.
const FRESH_PIXEL_BITS: [f64; 2] = [6.0, 12.0];
const FRESH_PIXEL_BITS_MOST: f64 = 12.0;

pub(crate) fn frame_is_reset(frame: &[u8]) -> bool {
    frame.first().is_some_and(|flags| flags & FRAME_RESET != 0)
}

fn put_varint(out: &mut Vec<u8>, mut v: u32) {
    while v >= 128 {
        out.push((v as u8) | 128);
        v >>= 7;
    }
    out.push(v as u8);
}

fn get_varint(bytes: &[u8], position: &mut usize) -> Result<u32, String> {
    let mut v = 0u32;
    for shift in 0..5 {
        let byte = *bytes.get(*position).ok_or("varint past the end")?;
        *position += 1;
        v |= ((byte & 127) as u32) << (7 * shift);
        if byte < 128 {
            return Ok(v);
        }
    }
    Err("varint too long".into())
}

fn take_section<'a>(bytes: &'a [u8], position: &mut usize) -> Result<&'a [u8], String> {
    let n = get_varint(bytes, position)? as usize;
    let end = position.checked_add(n).filter(|&e| e <= bytes.len()).ok_or_else(|| format!("section length {n} past the end"))?;
    let section = &bytes[*position..end];
    *position = end;
    Ok(section)
}

/// 8x8 블록 격자와 16x16 MB 격자.
struct FrameGeometry {
    structure: StructureGeometry,
    width: usize,
    blocks_wide: usize,
    mbs_wide: usize,
    mbs_high: usize,
}

impl FrameGeometry {
    fn new(width: usize, height: usize) -> FrameGeometry {
        let structure = StructureGeometry::new(width, height);
        FrameGeometry { structure, width, blocks_wide: width / 8, mbs_wide: structure.macroblocks_wide(), mbs_high: structure.macroblocks_high() }
    }

    fn macroblock_of(&self, block: usize) -> usize {
        self.structure.macroblock_of(block)
    }

    fn blocks_of(&self, mb: usize) -> impl Iterator<Item = usize> {
        self.structure.macroblock_blocks(mb)
    }

    /// 바뀐 블록 줄(`changed_rows`)의 블록 번호 범위, 줄 차례.
    fn busy_block_rows<'a>(&self, changed_rows: &'a [bool]) -> impl Iterator<Item = std::ops::Range<usize>> + 'a {
        let blocks_wide = self.blocks_wide;
        changed_rows.iter().enumerate().filter(|(_, &busy)| busy).map(move |(by, _)| by * blocks_wide..(by + 1) * blocks_wide)
    }

    /// 바뀐 블록 줄이 든 MB 줄의 MB 들, 래스터 차례.
    fn busy_macroblocks<'a>(&self, changed_rows: &'a [bool]) -> impl Iterator<Item = usize> + 'a {
        let mbs_wide = self.mbs_wide;
        (0..self.mbs_high).filter(move |&my| macroblock_row_is_busy(changed_rows, my)).flat_map(move |my| my * mbs_wide..(my + 1) * mbs_wide)
    }

    /// 바뀐 블록이 든 MB 들.
    fn changed_macroblocks(&self, changed: &[bool], changed_rows: &[bool]) -> Vec<bool> {
        let mut out = vec![false; self.mbs_wide * self.mbs_high];
        for mb in self.busy_macroblocks(changed_rows) {
            out[mb] = self.blocks_of(mb).any(|k| changed[k]);
        }
        out
    }

    /// `exact_blocks` 의 인코더 판: 부호화 블록은 바뀐 블록 줄에만 있으므로 그 줄만 센다(나머지는 거짓 — 결과가 같다).
    fn exact_blocks_in_rows(&self, coded_blocks: &[bool], transform: &[bool], changed_rows: &[bool], out: &mut Vec<bool>) {
        debug_assert!(coded_blocks.chunks(self.blocks_wide).zip(changed_rows).all(|(row, &busy)| busy || !row.contains(&true)), "a coded block outside the changed rows");
        out.clear();
        out.resize(coded_blocks.len(), false);
        for row in self.busy_block_rows(changed_rows) {
            for k in row {
                out[k] = coded_blocks[k] && !transform[self.macroblock_of(k)];
            }
        }
    }

    /// `reference_dirty` 의 인코더 판: 바뀐 블록이 없는 MB 는 변환 MB 도 아니고 건드린 블록도 없어 늘 거짓이다.
    fn reference_dirty_in_rows(&self, touched_blocks: &[bool], coded_blocks: &[bool], transform: &[bool], changed_rows: &[bool]) -> Vec<bool> {
        let mut dirty = vec![false; self.mbs_wide * self.mbs_high];
        for mb in self.busy_macroblocks(changed_rows) {
            dirty[mb] = if transform[mb] { self.blocks_of(mb).any(|k| !coded_blocks[k]) } else { self.blocks_of(mb).any(|k| touched_blocks[k]) };
        }
        dirty
    }

    /// MB 안의 자리(0 왼쪽 위 · 1 오른쪽 위 · 2 왼쪽 아래 · 3 오른쪽 아래).
    fn position_in_macroblock(&self, block: usize) -> usize {
        (block / self.blocks_wide % 2) * 2 + block % self.blocks_wide % 2
    }

    /// 블록 줄마다 나눠 `pick(블록 번호)` 인 8x8 블록을 `source` 에서 `target` 으로 옮긴다(줄 안에서 이어진 블록은 한 번에).
    /// 고르는 블록은 `rows`(블록 줄마다 참 · 거짓) 가 참인 줄에만 있어야 한다 — 그 줄만 일로 나눈다.
    fn copy_picked_blocks(&self, target: &mut [u32], source: &[u32], rows: &[bool], pick: &(dyn Fn(usize) -> bool + Sync), threads: &EncoderThreads) {
        let (width, blocks_wide) = (self.width, self.blocks_wide);
        debug_assert!((0..rows.len()).all(|by| rows[by] || (0..blocks_wide).all(|bx| !pick(by * blocks_wide + bx))), "a picked block outside the named rows");
        run_busy_pieces(target.chunks_mut(width * 8), |by| rows[by], &|jobs, work| threads.run(jobs, work), &|by, row| {
            let mut bx = 0;
            while bx < blocks_wide {
                if !pick(by * blocks_wide + bx) {
                    bx += 1;
                    continue;
                }
                let start = bx;
                while bx < blocks_wide && pick(by * blocks_wide + bx) {
                    bx += 1;
                }
                let run = (bx - start) * 8;
                for line in 0..8 {
                    let at = line * width + start * 8;
                    row[at..at + run].copy_from_slice(&source[by * 8 * width + at..][..run]);
                }
            }
        });
    }

    /// 이 장에서 변환층 참조 평면이 캔버스보다 낡게 된 MB: 다른 층이 화소를 쓴 곳.
    /// 블록이 모두 변환으로 부호화된 MB 는 변환층 복원(YCbCr)을 그대로 참조로 둔다(RGB 왕복 손실을 피한다).
    /// `touched_blocks` = 구조층 명령이 "그대로" 가 아닌 블록.
    fn reference_dirty(&self, touched_blocks: &[bool], coded_blocks: &[bool], transform: &[bool]) -> Vec<bool> {
        (0..self.mbs_wide * self.mbs_high)
            .map(|mb| if transform[mb] { self.blocks_of(mb).any(|k| !coded_blocks[k]) } else { self.blocks_of(mb).any(|k| touched_blocks[k]) })
            .collect()
    }

    /// 무손실 화소층이 맡는 블록: 부호화 블록 가운데 변환 MB 에 들지 않은 것.
    fn exact_blocks(&self, coded_blocks: &[bool], transform: &[bool], out: &mut Vec<bool>) {
        out.clear();
        out.extend(coded_blocks.iter().enumerate().map(|(k, &c)| c && !transform[self.macroblock_of(k)]));
    }
}

/// MB 줄 `my` 의 블록 줄(둘, 마지막 줄은 하나일 수 있다)에 바뀐 블록이 있나.
fn macroblock_row_is_busy(changed_rows: &[bool], my: usize) -> bool {
    changed_rows[2 * my..(2 * my + 2).min(changed_rows.len())].contains(&true)
}

/// 구조층 명령에서 "그대로" 가 아닌 블록 — 이 장에 캔버스가 바뀌는 곳은 여기뿐이다.
fn collect_touched_blocks(ops: &[BlockOp], touched: &mut Vec<bool>) {
    touched.clear();
    touched.extend(ops.iter().map(|op| *op != BlockOp::Skip));
}

/// 묶음 MB 안 8x8 블록 하나의 결정. `bits` 는 1/256 비트로 센 묶음 비용(명령 비트 + 보정한 무손실 추정)이고,
/// `exact_pending` 이면 복사 · 채우기 후보가 없어 무손실 화소뿐이라 그 비트는 MB 단위로 나중에 센다(`bits` 에는 명령 비트만).
#[derive(Clone, Copy, Default)]
struct BundleBlockChoice {
    op: Option<BlockOp>,
    bits: u32,
    /// 무손실로 정한 블록의 추정(보정 전, 1/256 비트) — 보정 계수 학습용
    exact_estimate: u32,
    exact_pending: bool,
}

/// 묶음 결정이 읽는 것(장 안에서 바뀌지 않는다).
struct BundleCostInputs<'a> {
    geometry: &'a FrameGeometry,
    proposals: &'a [BlockProposal],
    structure: &'a StructureModel,
    exact: &'a ExactLayer,
    target: &'a [u32],
    references: [&'a [u32]; HISTORY_AGES],
    /// 무손실 추정 1/256 비트에 곱해 실제 비트로 옮기는 비율(앞 장들의 실제/추정)
    exact_ratio: f64,
    /// 이 장에 타일 기억에 넣는 타일 수 — 구조층은 블록 명령보다 먼저 쓰므로 그 뒤의 칸 수로 센다
    tile_pushes: usize,
}

/// 블록마다 묶음 안의 결정. 무손실 추정(비싼 몫)은 블록 줄마다 나눠 하고, 고르기는 구조층이 쓰는 차례(MB 래스터, MB 안 Z)로 한 번에 돈다 —
/// 명령 문맥 · 적응 확률 · 직전 벡터 · 직전 색이 앞에서 고른 명령으로 정해지므로, 모델 사본을 고른 명령으로 옮겨 가며 센다. 스레드 수와 무관하다.
fn choose_bundle_blocks(inputs: &BundleCostInputs<'_>, changed: &[bool], changed_rows: &[bool], out: &mut Vec<BundleBlockChoice>, threads: &EncoderThreads) {
    let (geometry, structure, ratio) = (inputs.geometry, inputs.structure, inputs.exact_ratio);
    let blocks_wide = geometry.blocks_wide;
    let estimate_exact = |k: usize, limit: f64| {
        let mut mask = [false; 4];
        mask[geometry.position_in_macroblock(k)] = true;
        let (bx, by) = (k % blocks_wide, k / blocks_wide);
        inputs.exact.estimate_blocks_bits(inputs.target, inputs.references, bx / 2, by / 2, mask, ContextVector::STILL, limit.min(4.0e9) as u32)
    };
    // 먼저 장 시작 모델로 센 복사 · 채우기 비트(가장 비싼 문맥 · 목록에 없는 경우)까지만 무손실을 센다. 장 안에서 확률이 옮겨
    // 다른 후보가 그보다 비싸지면 고르는 차례에서 그 비트까지 다시 센다(멈춘 값은 하한이라 그것만으로 무손실을 고르지 않는다)
    let worst_flags = |op: &BlockOp| (0..BLOCK_OP_CONTEXTS).map(|c| structure.op_flag_bits(c, op)).max().unwrap_or(0);
    let kept = structure.recent_vectors_kept();
    let worst_repeat = (0..kept).map(|i| structure.repeat_vector_bits(i)).max().unwrap_or(0);
    let first_limit = |proposal: &BlockProposal| -> Option<u32> {
        let copy = proposal.copy.map(|v| worst_flags(&BlockOp::Copy(v)) + worst_repeat.max(structure.new_vector_bits(v, kept)));
        let fill = proposal.fill.map(|color| worst_flags(&BlockOp::Fill(color)) + structure.color_bits(&[], color));
        copy.into_iter().chain(fill).min()
    };
    let mut estimates = vec![(0u32, 0u32); changed.len()];
    run_busy_pieces(estimates.chunks_mut(blocks_wide), |by| changed_rows[by], &|jobs, work| threads.run(jobs, work), &|by, row| {
        for (bx, estimate) in row.iter_mut().enumerate() {
            let k = by * blocks_wide + bx;
            // 바뀐 블록인지를 먼저 본다 — 제안(52바이트)은 바뀐 블록에서만 읽는다
            if let Some(bound) = changed[k].then(|| first_limit(&inputs.proposals[k])).flatten() {
                let limit = (bound as f64 / ratio).min(4.0e9) as u32;
                *estimate = (estimate_exact(k, limit as f64), limit);
            }
        }
    });
    // 장 사이에는 늘 모두 기본값이다(쓴 장이 끝에 바뀐 줄만 되돌린다) — 통째로 다시 채우지 않는다
    if out.len() != changed.len() {
        out.clear();
        out.resize(changed.len(), BundleBlockChoice::default());
    }
    debug_assert!(out.iter().all(|choice| choice.op.is_none() && choice.bits == 0 && choice.exact_estimate == 0 && !choice.exact_pending), "a bundle choice left from the last frame");
    let mut classes = vec![0u8; changed.len()];
    let mut live = structure.clone();
    live.tile_pushes += inputs.tile_pushes;
    // 바뀐 블록이 없는 MB 줄에는 고를 블록이 없다 — 빼도 고르는 차례가 같다
    for mb in geometry.busy_macroblocks(changed_rows) {
        for k in geometry.blocks_of(mb).filter(|&k| changed[k]) {
            let proposal = inputs.proposals[k];
            let context = block_op_context(&classes, blocks_wide, k);
            let mut alternative: Option<(BlockOp, u32)> = None;
            if let Some(v) = proposal.copy {
                let vector_bits = match live.recent_vectors[..live.recent_vector_count].iter().position(|&r| r == v) {
                    Some(i) => live.repeat_vector_bits(i),
                    None => live.new_vector_bits(v, live.recent_vector_count),
                };
                alternative = Some((BlockOp::Copy(v), live.op_flag_bits(context, &BlockOp::Copy(v)) + vector_bits));
            }
            if let Some(color) = proposal.fill {
                let bits = live.op_flag_bits(context, &BlockOp::Fill(color)) + live.color_bits(live.recent_colors(), color);
                if alternative.is_none_or(|(_, best)| bits < best) {
                    alternative = Some((BlockOp::Fill(color), bits));
                }
            }
            let code_flags = live.op_flag_bits(context, &BlockOp::Code);
            let choice = match alternative {
                None => BundleBlockChoice { op: Some(BlockOp::Code), bits: code_flags, exact_estimate: 0, exact_pending: true },
                Some((op, bits)) => {
                    let (mut estimate, limit) = estimates[k];
                    let exact_bits = |estimate: u32| code_flags + (estimate as f64 * ratio) as u32;
                    if estimate > limit && exact_bits(estimate) < bits {
                        estimate = estimate_exact(k, bits as f64 / ratio);
                    }
                    if exact_bits(estimate) < bits {
                        BundleBlockChoice { op: Some(BlockOp::Code), bits: exact_bits(estimate), exact_estimate: estimate, exact_pending: false }
                    } else {
                        BundleBlockChoice { op: Some(op), bits, exact_estimate: 0, exact_pending: false }
                    }
                }
            };
            let op = choice.op.unwrap_or(BlockOp::Code);
            live.learn_block_op(context, op);
            classes[k] = block_class(&op) as u8;
            out[k] = choice;
        }
    }
}

/// 문맥 벡터 결정이 읽는 것.
struct ContextVectorInputs<'a> {
    geometry: &'a FrameGeometry,
    /// 방식이 정해진 장(블록 명령 · 변환 MB)
    frame: &'a StructureFrame,
    structure: &'a StructureModel,
    exact: &'a ExactLayer,
    target: &'a [u32],
    references: [&'a [u32]; HISTORY_AGES],
    exact_ratio: f64,
    /// 이 장의 묶음이 복사로 가장 많이 쓴 앞 장 화면 벡터(많은 순)
    frequent: &'a [ContextVector],
}

/// 무손실 화소 블록이 있는 묶음 MB 마다 문맥 벡터를 고른다: {0, 같은 MB 줄에서 바로 앞에 고른 것, 이 장의 묶음이 복사로 많이 쓴 직전 화면 벡터 넷}
/// 가운데 벡터 비트 + 보정한 무손실 추정이 가장 작은 것. 묶음의 D 는 0 이라 J 는 λR 만 견준다. 후보마다 무손실 추정은 앞선
/// 후보의 최소 비용을 넘는 순간 그만 센다(쌓이기만 하는 비트의 하한). MB 줄마다 나눠 하고 줄 안에서는 왼쪽부터 — 스레드 수와 무관하다.
/// 무손실 화소 블록은 바뀐 블록에만 있으므로 바뀐 블록 줄(`changed_rows`)이 없는 MB 줄은 건너뛴다.
fn choose_context_vectors(inputs: &ContextVectorInputs<'_>, changed_rows: &[bool], out: &mut Vec<ContextVector>, threads: &EncoderThreads) {
    let geometry = inputs.geometry;
    let (mbs_wide, mbs_high) = (geometry.mbs_wide, geometry.mbs_high);
    out.clear();
    out.resize(mbs_wide * mbs_high, ContextVector::STILL);
    let ratio = inputs.exact_ratio;
    run_busy_pieces(out.chunks_mut(mbs_wide).take(mbs_high), |my| macroblock_row_is_busy(changed_rows, my), &|jobs, work| threads.run(jobs, work), &|my, row| {
        let mut left = ContextVector::STILL;
        for mx in 0..mbs_wide {
            let mb = my * mbs_wide + mx;
            if inputs.frame.transform_macroblocks[mb] {
                continue;
            }
            let mut blocks = [false; 4];
            for k in geometry.blocks_of(mb) {
                blocks[geometry.position_in_macroblock(k)] = inputs.frame.ops[k] == BlockOp::Code;
            }
            if !blocks.contains(&true) {
                continue;
            }
            let mut candidates: Vec<ContextVector> = Vec::with_capacity(6);
            for v in [ContextVector::STILL, left].into_iter().chain(inputs.frequent.iter().copied()) {
                if !candidates.contains(&v) && geometry.structure.context_vector_fits(mb, v) {
                    candidates.push(v);
                }
            }
            // 후보가 0 하나뿐이면(글자 치기처럼 복사가 없는 장) 견줄 것이 없다
            if candidates.len() == 1 {
                left = ContextVector::STILL;
                continue;
            }
            let mut best = (ContextVector::STILL, f64::INFINITY);
            for v in candidates {
                let vector_bits = inputs.structure.context_vector_bits(v) as f64;
                let limit = if best.1.is_finite() { ((best.1 - vector_bits) / ratio).max(0.0) } else { 4.0e9 };
                let estimate = inputs.exact.estimate_blocks_bits(inputs.target, inputs.references, mx, my, blocks, v, limit.min(4.0e9) as u32);
                let bits = vector_bits + ratio * estimate as f64;
                if bits < best.1 {
                    best = (v, bits);
                }
            }
            row[mx] = best.0;
            left = best.0;
        }
    });
}

/// MB 마다 문맥 벡터 → 무손실 층이 읽을 (나이, 오프셋 dy · 폭 + dx). 모두 `STILL` 이면 비워 둔다(무손실 층이 MB 마다 찾지 않는다).
fn context_offsets(geometry: &FrameGeometry, vectors: &[ContextVector], out: &mut Vec<ContextOffset>) {
    out.clear();
    if vectors.iter().any(|&v| v != ContextVector::STILL) {
        out.extend(vectors.iter().map(|v| (v.age as u8, v.dy as isize * geometry.width as isize + v.dx as isize)));
    }
}

/// λ (YCbCr 8비트 SSE 단위) = 2 · Q² / 16, Q = 변환 양자화 간격(8비트 단위) = TRANSFORM_STEP[q] / 64.
fn lambda(q: u8) -> f64 {
    let step = TRANSFORM_STEP[q.min(63) as usize] as f64 / 64.0;
    LAMBDA_SCALE * step * step / 16.0
}

/// 앞 장들의 실제/추정 비트 비율(전역 계수 하나, 지수 감쇠 합). 인코더 전용(부동소수 허용).
#[derive(Clone, Copy)]
struct EstimateCalibration {
    actual: f64,
    estimated: f64,
    prior: f64,
}

impl EstimateCalibration {
    /// 처음엔 실측 비율(prior)에서 출발해 실제 비트 4000 개 분량만큼만 믿는다
    fn ratio(&self) -> f64 {
        (self.actual + 4000.0 * self.prior) / (self.estimated + 4000.0)
    }
    fn add(&mut self, actual: f64, estimated: f64) {
        self.actual = self.actual * 0.85 + actual;
        self.estimated = self.estimated * 0.85 + estimated;
    }
}

/// 인코더 단계별 시간 · 층별 바이트(마지막 장). 앱 로그 · 측정 도구가 같은 것을 읽는다.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ScreenEncoderStages {
    /// 구조층 · 방식 결정 · 무손실 화소층 · 변환층 · 마무리(복원 · 해시 · 조립). 무손실 화소층이 변환층 마무리와 함께 돈 장은
    /// 그 시간이 변환층 칸에 들어 있다(무손실 칸은 거의 0)
    pub milliseconds: [f64; 5],
    /// 구조층 · 방식 비트 · 무손실 화소층 · 변환층
    pub section_bytes: [usize; 4],
}

impl ScreenEncoderStages {
    pub const NAMES: [&'static str; 5] = ["structure", "decision", "exact", "transform", "finish"];
}

#[cfg(not(target_arch = "wasm32"))]
type StageClock = std::time::Instant;
#[cfg(not(target_arch = "wasm32"))]
fn stage_clock() -> StageClock {
    std::time::Instant::now()
}
#[cfg(not(target_arch = "wasm32"))]
fn elapsed_ms(from: StageClock, to: StageClock) -> f64 {
    (to - from).as_secs_f64() * 1e3
}
// wasm32-unknown-unknown 에는 시계가 없다(Instant::now 가 패닉) — 단계 시간은 0 으로 둔다
#[cfg(target_arch = "wasm32")]
type StageClock = ();
#[cfg(target_arch = "wasm32")]
fn stage_clock() -> StageClock {}
#[cfg(target_arch = "wasm32")]
fn elapsed_ms(_: StageClock, _: StageClock) -> f64 {
    0.0
}

/// 변환층 자리에 앉는 것 — 프로필이 정한다.
enum TransformEncoder {
    /// gsc1 · gsc2
    Macroblock(TransformLayer),
    /// gsc3
    LargeBlock(Box<LargeBlockEncoder>),
}

/// 초기화 장마다 통째로 새로 만드는 인코더 상태.
struct EncoderCore {
    structure: StructureSearch,
    reconstruction: StructureReconstruction,
    exact: ExactLayer,
    transform: TransformEncoder,
    canvas: Vec<u32>,
    /// 부호화 목표: 장 사이에는 캔버스와 같고, 장 안에서는 이번 장 바뀐 블록 자리가 원본이다. 바뀐 블록만 고쳐 쓴다.
    target: Vec<u32>,
    hash: ReconstructionHash,
    sequence: u32,
    exact_calibration: EstimateCalibration,
    transform_calibration: EstimateCalibration,
}

impl EncoderCore {
    fn new(width: usize, height: usize, profile: ScreenCodecProfile) -> EncoderCore {
        const FITS: &str = "screen encoder buffers fit in memory";
        EncoderCore {
            structure: StructureSearch::new(width, height, profile),
            reconstruction: StructureReconstruction::new(width, height).expect(FITS),
            exact: ExactLayer::new(width, height, profile),
            transform: match profile {
                ScreenCodecProfile::Screen | ScreenCodecProfile::Video => TransformEncoder::Macroblock(TransformLayer::new(width, height, profile).expect(FITS)),
                ScreenCodecProfile::LargeBlock => TransformEncoder::LargeBlock(Box::new(LargeBlockEncoder::new(width.next_multiple_of(16), height.next_multiple_of(16)).expect(FITS))),
            },
            canvas: vec![0; width * height],
            target: vec![0; width * height],
            hash: ReconstructionHash::new(width, height).expect(FITS),
            sequence: 0,
            exact_calibration: EstimateCalibration { actual: 0.0, estimated: 0.0, prior: 0.6 },
            transform_calibration: EstimateCalibration { actual: 0.0, estimated: 0.0, prior: 0.9 },
        }
    }
}

pub(crate) struct DifferenceEncoder {
    geometry: FrameGeometry,
    height: usize,
    threads: EncoderThreads,
    /// 큰 블록 변환층이 비트열을 싣는 동안 나머지 일을 나누는 레인
    threads_beside: Option<EncoderThreads>,
    profile: ScreenCodecProfile,
    quality: u8,
    pending_reset: bool,
    core: EncoderCore,
    /// 만든 뒤 아직 한 장도 부호화하지 않은 상태 — 첫 초기화 장은 이것을 그대로 쓴다(1080p 에서 버퍼를 다시 잡는 데만 20ms 남짓이다)
    core_is_fresh: bool,
    changed: Vec<bool>,
    /// 블록 줄마다 바뀐 블록이 있나
    changed_rows: Vec<bool>,
    bundle: Vec<BundleBlockChoice>,
    coded_blocks: Vec<bool>,
    candidates: Vec<bool>,
    touched: Vec<bool>,
    transform: Vec<bool>,
    exact_blocks: Vec<bool>,
    context_vectors: Vec<ContextVector>,
    context_offsets: Vec<ContextOffset>,
    /// 앞 두 장의 가장 많이 쓴 직전 화면 벡터(최근 것 먼저)
    recent_motion: [Option<(i32, i32)>; 2],
    stages: ScreenEncoderStages,
}

impl DifferenceEncoder {
    #[cfg(test)]
    pub(crate) fn new(width: usize, height: usize, threads: usize) -> Self {
        Self::with_threads(width, height, EncoderThreads::new(threads), ScreenCodecProfile::Screen)
    }

    /// 풀을 받아 연다 — 기둥들이 풀 하나를 나눠 쓸 때 기둥마다 제 레인(`EncoderThreads::lane`)을 준다.
    pub(crate) fn with_threads(width: usize, height: usize, threads: EncoderThreads, profile: ScreenCodecProfile) -> Self {
        Self {
            geometry: FrameGeometry::new(width, height),
            height,
            threads_beside: (profile == ScreenCodecProfile::LargeBlock).then(|| threads.lane_beside()),
            threads,
            profile,
            quality: 0,
            pending_reset: true,
            core: EncoderCore::new(width, height, profile),
            core_is_fresh: true,
            changed: Vec::new(),
            changed_rows: Vec::new(),
            bundle: Vec::new(),
            coded_blocks: Vec::new(),
            candidates: Vec::new(),
            touched: Vec::new(),
            transform: Vec::new(),
            exact_blocks: Vec::new(),
            context_vectors: Vec::new(),
            context_offsets: Vec::new(),
            recent_motion: [None; 2],
            stages: ScreenEncoderStages::default(),
        }
    }

    /// 겉면(BGRA 옮기기)도 같은 스레드들로 나눠 한다.
    pub(crate) fn threads(&self) -> &EncoderThreads {
        &self.threads
    }

    pub(crate) fn set_quality(&mut self, quality: u8) {
        self.quality = quality.min(63);
    }

    pub(crate) fn request_reset(&mut self) {
        self.pending_reset = true;
    }

    /// 다음 장이 초기화 장이다(청했거나 아직 한 장도 안 냈다).
    pub(crate) fn reset_pending(&self) -> bool {
        self.pending_reset
    }

    pub(crate) fn last_stages(&self) -> ScreenEncoderStages {
        self.stages
    }

    #[cfg(test)]
    pub(crate) fn encode(&mut self, picture: &[u32], out: &mut Vec<u8>) -> EncodedScreenFrame {
        self.encode_looking(picture, out, None)
    }

    /// 바뀐 블록 지도가 이 기둥에 바뀐 블록이 없다고 한 장: `encode_looking` 이 모든 줄을 건너뛰어 냈을 것(빈 `out` · 빈 단계 · `Unchanged`)만
    /// 남긴다. 건너뛴 `propose` 가 했을 일은 지난 장 표시 되돌리기뿐인데, 바뀐 블록 목록이 그대로 남아 다음 `propose` 가 같은 자리를 되돌린다.
    /// 초기화 장(직전 원본이 0 · 코어를 새로 만듦)은 건너뛸 수 없다.
    pub(crate) fn unchanged_without_looking(&mut self, out: &mut Vec<u8>) -> EncodedScreenFrame {
        debug_assert!(!self.pending_reset, "a reset frame cannot be skipped");
        out.clear();
        self.stages = ScreenEncoderStages::default();
        EncodedScreenFrame::Unchanged
    }

    /// `look` = 블록 줄마다 견줄지(false = 직전에 부호화한 원본과 같다고 믿는다), None 이면 전부. 초기화 장은 직전 원본이 0 이라 무시한다.
    pub(crate) fn encode_looking(&mut self, picture: &[u32], out: &mut Vec<u8>, look: Option<&[bool]>) -> EncodedScreenFrame {
        out.clear();
        self.stages = ScreenEncoderStages::default();
        let reset = std::mem::take(&mut self.pending_reset);
        if reset && !std::mem::take(&mut self.core_is_fresh) {
            self.core = EncoderCore::new(self.geometry.width, self.height, self.profile);
        }
        let t0 = stage_clock();
        let (geometry, core, threads) = (&self.geometry, &mut self.core, &self.threads);
        let run_jobs = |jobs: usize, work: &(dyn Fn(usize) + Sync)| threads.run(jobs, work);
        if !core.structure.propose(picture, threads, look.filter(|_| !reset)) && !reset {
            return EncodedScreenFrame::Unchanged;
        }
        let proposals = core.structure.proposals();
        let quality = match core.transform {
            TransformEncoder::LargeBlock(_) if reset && self.quality > 0 => self.quality.saturating_sub(LARGE_BLOCK_RESET_FINER).max(1),
            _ => self.quality,
        };
        if let (true, TransformEncoder::Macroblock(layer)) = (quality > 0, &mut core.transform) {
            layer.sync_stale_reference(&core.canvas, Some(threads));
        }
        core.reconstruction.begin_frame(&core.canvas, &run_jobs);
        self.changed.clear();
        self.changed.extend_from_slice(core.structure.changed());
        debug_assert!(self.changed.iter().zip(proposals).all(|(&c, p)| c == p.changed), "changed flags differ from the proposals");
        let changed = &self.changed;
        // 이 장에 캔버스 · 목표가 바뀔 수 있는 곳은 바뀐 블록뿐이다(구조층 명령 · 변환 · 무손실 블록 모두 그 안) — 블록 줄마다 나누는 일은 이 줄만 돈다
        self.changed_rows.clear();
        self.changed_rows.extend(changed.chunks(geometry.blocks_wide).map(|row| row.contains(&true)));
        let changed_rows = &self.changed_rows;
        // 부호화 목표: 바뀐 블록은 원본. 나머지 블록은 이미 캔버스와 같다
        geometry.copy_picked_blocks(&mut core.target, picture, changed_rows, &|k| changed[k], threads);
        let t1 = stage_clock();
        let exact_ratio = if reset { EXACT_FIRST_FRAME_RATIO } else { core.exact_calibration.ratio() };
        let inputs = BundleCostInputs {
            geometry,
            proposals,
            structure: core.structure.model(),
            exact: &core.exact,
            target: &core.target,
            references: core.reconstruction.references(),
            exact_ratio,
            tile_pushes: core.structure.frame().push_tile.iter().filter(|&&push| push).count(),
        };
        choose_bundle_blocks(&inputs, changed, changed_rows, &mut self.bundle, threads);
        let bundle = &self.bundle;
        // 바뀌지 않은 블록의 묶음 결정은 기본값(명령 없음) · 제안은 기본값(증인 없음)이라 바뀐 블록 줄만 훑어도 나오는 벡터 · 차례가 같다
        let copies = || geometry.busy_block_rows(changed_rows).flat_map(|row| &bundle[row]).filter_map(|choice| if let Some(BlockOp::Copy(v)) = choice.op { Some(v) } else { None });
        // 변환층 탐색 출발점: 묶음 결정이 복사로 고른 블록에 가장 많이 쓴 직전 화면 벡터(스크롤 · 창 끌기 · 지도 이동의 전역 움직임).
        // 변환층은 출발점 둘레만 다듬어서, 출발점이 몇 블록의 우연에 달려 있으면 한 장이 몇 배가 된다(슬라이드 넘김) — 그래서 셋을 뒤에 붙인다
        // 큰 블록 변환층은 제 벡터를 스스로 찾는다 — 여기 모은 것을 넘기지 않는다
        if let TransformEncoder::Macroblock(layer) = &mut core.transform {
            let mut motion_hints: Vec<(i32, i32)> = frequent_motion_vectors(copies(), |age| age == 0).iter().map(|v| (v.dx, v.dy)).collect();
            if let [Some(a), Some(b)] = self.recent_motion {
                // 등가속 외삽(2a - b): 넘김 · 관성 스크롤은 장마다 속도가 고르게 줄어 직전 벡터에서 벗어난다
                // 복사 벡터가 없는 장이 이어지면 이 값이 recent_motion 으로 되먹여 끝없이 자란다(진짜 벡터가 끼면 폭이 뛴다). 화면 밖 벡터는
                // vector_in_range 가 버려 비트열에 닿지 않으니, 감아서 릴리스와 같은 값을 디버그에서도 낸다(넘침 검사가 켜진 dev 빌드의 긴 실행이 패닉했다).
                // ponytail: 되먹임 자체를 끊으면(고른 벡터만 넣기) 힌트 칸이 비어 인코더 출력이 바뀐다 — 장면 묶음으로 잰 뒤에 바꾼다
                let extrapolated = (a.0.wrapping_mul(2).wrapping_sub(b.0), a.1.wrapping_mul(2).wrapping_sub(b.1));
                if a != b && !motion_hints.contains(&extrapolated) {
                    motion_hints.push(extrapolated);
                }
            }
            if let Some(&top) = motion_hints.first() {
                self.recent_motion = [Some(top), self.recent_motion[0]];
            }
            // 굴려 찾기가 본 직전 화면 복사(다른 목록의 벡터에 가려 고르지 않은 것), 그리고 앞 장 복사의 벡터 — 멈췄다 움직이기 시작한 곳은
            // 두 장 전 벡터가 직전 장 움직임과 같다
            let witnesses = geometry.busy_block_rows(changed_rows).flat_map(|row| &core.structure.proposals()[row]).filter_map(|p| p.witness);
            for v in frequent_motion_vectors(witnesses, |_| true).into_iter().chain(frequent_motion_vectors(copies(), |age| age > 0)) {
                if !motion_hints.contains(&(v.dx, v.dy)) {
                    motion_hints.push((v.dx, v.dy));
                }
            }
            layer.set_motion_hints(&motion_hints);
            // 변환층의 앞 장 참조는 바뀐 블록의 1/4 이상을 구조층이 앞 장(나이 ≥ 1)에서 움직여 복사했을 때만 켠다: 흐르는 차트는 1/3 화소씩
            // 흘러 직전 화면에는 맞지 않고 몇 장 전 화면에 정수 화소로 맞는다(dashboard 는 장마다 바뀐 블록의 절반쯤). 지도 끌기는 앞 장 복사가
            // 바뀐 블록의 1% 도 안 되는데 켜면 MB 마다 후보를 더 재고 참조 번호를 써서 +1.2% · 인코드 +15% 였다. 1/8 로 두었을 때 ui_anim 은
            // 1/7 쯤인 장 15개에서 켜져 앞 장 참조를 고른 MB 가 모두 넷(그 벡터의 복사와 떨어진 곳)이었는데, 그 몇 MB 가 바꾼 복원이 뒤 장으로
            // 번져 눈금 44 · 48 이 +1.6 · +1.3% 였다
            let older_copies = copies().filter(|v| v.source == SOURCE_PREVIOUS && v.age > 0 && (v.dx, v.dy) != (0, 0)).count();
            let changed_blocks: usize = geometry.busy_block_rows(changed_rows).map(|row| changed[row].iter().filter(|&&c| c).count()).sum();
            let older: Vec<(u32, i32, i32)> = if older_copies > 0 && older_copies * 4 >= changed_blocks {
                frequent_motion_vectors(copies(), |age| age > 0).iter().map(|v| (v.age, v.dx, v.dy)).collect()
            } else {
                Vec::new()
            };
            layer.set_older_motion_hints(&older);
        }
        let frequent_vectors: Vec<ContextVector> = frequent_motion_vectors(copies(), |_| true).iter().map(|v| ContextVector { age: v.age, dx: v.dx, dy: v.dy }).collect();
        let transform = &mut self.transform;
        transform.clear();
        transform.resize(geometry.mbs_wide * geometry.mbs_high, false);
        let mut estimated_transform = 0u64;
        // 무손실 추정이 무손실로 정한 블록을 모두 덮었을 때만 보정 계수를 배운다(눈금 0 에서는 무손실뿐이라 따로 세지 않는다)
        let mut estimated_exact = None;
        let any_changed = changed.contains(&true);
        if let TransformEncoder::LargeBlock(encoder) = &mut core.transform {
            encoder.skip_look(&geometry.changed_macroblocks(changed, changed_rows));
        }
        if quality > 0 && any_changed {
            let lambda = lambda(quality);
            let transform_ratio = match core.transform {
                TransformEncoder::Macroblock(_) => core.transform_calibration.ratio(),
                TransformEncoder::LargeBlock(_) => LARGE_BLOCK_BIT_RATIO[reset as usize],
            };
            let structure = core.structure.model();
            let macroblocks = MacroblockBundleCosts::new(geometry, changed, changed_rows, bundle, structure, transform_ratio);
            // 묶음 비용이 변환의 가장 싼 비용(방식 · 남김 비트 + 변환 1비트, 왜곡 0 으로 친 값)보다 작으면 변환을 따져 보지 않는다
            let candidates = &mut self.candidates;
            candidates.clear();
            candidates.extend((0..transform.len()).map(|mb| macroblocks.changed[mb] && !macroblocks.bundle_is_surely_cheaper(mb)));
            let converted_exact: u64 = (0..transform.len()).filter(|&mb| macroblocks.changed[mb] && !candidates[mb]).map(|mb| macroblocks.exact_estimate[mb] as u64).sum();
            let (exact, target, references) = (&core.exact, &core.target, core.reconstruction.references());
            let fresh = |mx: usize, my: usize| fresh_pixels(target, references[0], geometry.width, mx, my, macroblocks.exact_pending[my * geometry.mbs_wide + mx]);
            let mut exact_ratio = exact_ratio;
            if let (TransformEncoder::LargeBlock(_), false) = (&core.transform, reset) {
                // 화면이 통째로 바뀐 장에는 앞 장들에서 배운 비율이 맞지 않는다: 다른 글자 화면으로 넘어가면 어림이 실제의 네 배라, 글자가 변환으로
                // 가 흐려진다. 후보 몇십 칸을 세어, 새 화소 하나에 `FRESH_PIXEL_BITS_MOST`(잰 장들의 위쪽)를 넘게 보는 비율은 거기까지 낮춘다
                let picked: Vec<usize> = (0..transform.len()).filter(|&mb| candidates[mb]).collect();
                if picked.len() * 8 >= transform.len() {
                    let samples: Vec<usize> = picked.iter().copied().step_by(picked.len().div_ceil(64)).collect();
                    let sums = [const { AtomicU64::new(0) }; 2];
                    threads.run(samples.len(), &|k| {
                        let (mx, my) = (samples[k] % geometry.mbs_wide, samples[k] / geometry.mbs_wide);
                        let bits = exact.estimate_blocks_bits(target, references, mx, my, macroblocks.exact_pending[samples[k]], ContextVector::STILL, u32::MAX);
                        sums[0].fetch_add(fresh(mx, my) as u64, Ordering::Relaxed);
                        sums[1].fetch_add(bits as u64, Ordering::Relaxed);
                    });
                    let [pixels, bits] = sums.map(AtomicU64::into_inner);
                    if pixels >= 1000 {
                        exact_ratio = exact_ratio.min(FRESH_PIXEL_BITS_MOST * 256.0 * pixels as f64 / bits.max(1) as f64);
                    }
                }
            }
            // 변환층이 MB 줄마다 스레드를 나눠 결정하며, MB 마다 이 견적과 견준다. 무손실 추정은 비용이 `cost_limit` 을 넘는 순간 멈춘다
            // (그때의 비용은 하한이라 그 값으로도 견줄 수 있다)
            let bundle_quote = |mx: usize, my: usize, cost_limit: f64| -> BundleQuote {
                let mb = my * geometry.mbs_wide + mx;
                let fixed = macroblocks.bundle_bits[mb] as f64 / 256.0;
                let pending = macroblocks.exact_pending[mb];
                let pending_estimate = if pending.contains(&true) && lambda * fixed <= cost_limit {
                    let limit = ((cost_limit / lambda - fixed) / exact_ratio * 256.0).min(4.0e9);
                    exact.estimate_blocks_bits(target, references, mx, my, pending, ContextVector::STILL, limit as u32)
                } else {
                    0
                };
                BundleQuote {
                    cost: lambda * (fixed + exact_ratio * pending_estimate as f64 / 256.0),
                    exact_bits: (pending_estimate + macroblocks.exact_estimate[mb]).div_ceil(256),
                    transform_syntax_cost: lambda * macroblocks.transform_syntax_bits[mb] as f64 / 256.0,
                    transform_bit_cost: lambda * transform_ratio,
                }
            };
            let (decided_transform, decided_exact) = match &mut core.transform {
                TransformEncoder::Macroblock(layer) => layer.decide_frame(target, candidates, reset, quality, threads, &bundle_quote, transform, references),
                TransformEncoder::LargeBlock(_) if !candidates.contains(&true) => (0, 0),
                TransformEncoder::LargeBlock(encoder) => {
                    if !reset {
                        encoder.sync(&core.canvas, geometry.width, threads);
                    }
                    encoder.look(target, geometry.width, &macroblocks.changed, threads);
                    encoder.search_nearest(candidates, 2 * quality, threads);
                    let (source, nearest) = encoder.nearest();
                    let vector_at = |cx: usize, cy: usize| nearest.and_then(|(_, field)| field.cell(cx, cy)).unwrap_or_default();
                    let inputs = QuickInputs {
                        source,
                        before: nearest.map(|(before, _)| (before, &vector_at as &(dyn Fn(usize, usize) -> [i16; 2] + Sync))),
                        candidates,
                        quality,
                        bit_cost: lambda,
                        fresh_cost: lambda * exact_ratio * FRESH_PIXEL_BITS[reset as usize],
                        fresh: &fresh,
                        bundle_quote: &bundle_quote,
                    };
                    let mut exact_bits = decide_transform_cells(&inputs, threads, transform);
                    if transform.contains(&true) {
                        // 어림으로 변환에 보낸 칸도 참 비용이 나오면 다시 견준다 — 글자는 어림보다 몇 배 비싸게 실린다
                        let returned = AtomicU64::new(0);
                        let blocks = geometry.mbs_wide.div_ceil(2);
                        let is_kept = |block: usize, cells: u8, bits: f64| {
                            let cells = || (0..4).filter(|k| cells >> k & 1 == 1).map(|k| (block % blocks * 2 + k % 2, block / blocks * 2 + k / 2));
                            let (mut bundle_least, mut transform) = (0.0, lambda * bits);
                            for (mx, my) in cells() {
                                let quote = bundle_quote(mx, my, -1.0);
                                bundle_least += quote.cost + fresh(mx, my) as f64 * inputs.fresh_cost;
                                transform += quote.transform_syntax_cost;
                            }
                            // 새 화소 수로 센 하한이 이미 비싸면 무손실 견적은 세지 않는다
                            if bundle_least >= transform * BUNDLE_WORTH {
                                return true;
                            }
                            let (mut bundle, mut exact_bits) = (0.0, 0);
                            for (mx, my) in cells() {
                                let quote = bundle_quote(mx, my, f64::INFINITY);
                                bundle += quote.cost;
                                exact_bits += quote.exact_bits as u64;
                            }
                            let is_kept = bundle >= transform * BUNDLE_WORTH;
                            if !is_kept {
                                returned.fetch_add(exact_bits, Ordering::Relaxed);
                            }
                            is_kept
                        };
                        encoder.decide(2 * quality, transform, &is_kept, threads);
                        exact_bits += returned.into_inner();
                    }
                    (0, exact_bits)
                }
            };
            estimated_transform = decided_transform;
            estimated_exact = Some(decided_exact + converted_exact.div_ceil(256));
        }
        // 정한 방식을 구조층 명령으로: 변환 MB 는 바뀐 블록을 변환층이 그리고 나머지는 남긴다, 묶음 MB 는 블록마다 고른 명령
        // 바뀐 블록이 없는 MB 는 변환 후보가 아니라 변환일 수 없고, 그 블록 명령 · MB 방식은 `propose` 가 이미 "그대로" 로 비워 두었다
        let frame = core.structure.frame_mut();
        debug_assert!((0..geometry.mbs_high).all(|my| macroblock_row_is_busy(changed_rows, my) || !transform[my * geometry.mbs_wide..(my + 1) * geometry.mbs_wide].contains(&true)));
        for mb in geometry.busy_macroblocks(changed_rows) {
            frame.transform_macroblocks[mb] = transform[mb];
            for k in geometry.blocks_of(mb) {
                frame.ops[k] = match (changed[k], transform[mb]) {
                    (false, _) => BlockOp::Skip,
                    (true, true) => BlockOp::Code,
                    (true, false) => bundle[k].op.unwrap_or(BlockOp::Code),
                };
            }
        }
        // 묶음 결정은 여기서 다 썼다 — 고른 자리(바뀐 블록 줄)만 기본값으로 되돌려 다음 장이 통째로 채우지 않게 한다
        for row in geometry.busy_block_rows(changed_rows) {
            self.bundle[row].fill(BundleBlockChoice::default());
        }
        let transform = &self.transform;
        let context_inputs = ContextVectorInputs {
            geometry,
            frame: core.structure.frame(),
            structure: core.structure.model(),
            exact: &core.exact,
            target: &core.target,
            references: core.reconstruction.references(),
            exact_ratio: if reset { EXACT_FIRST_FRAME_RATIO } else { core.exact_calibration.ratio() },
            frequent: &frequent_vectors,
        };
        choose_context_vectors(&context_inputs, changed_rows, &mut self.context_vectors, threads);
        core.structure.frame_mut().context_vectors.copy_from_slice(&self.context_vectors);
        context_offsets(geometry, &self.context_vectors, &mut self.context_offsets);
        let context_offsets = &self.context_offsets;
        let has_transform = transform.contains(&true);
        let mut structure_bytes = Vec::new();
        if any_changed {
            core.structure.write(&mut structure_bytes);
        }
        core.reconstruction
            .apply_by_rows(core.structure.frame(), &mut core.canvas, &mut self.coded_blocks, Some(changed_rows), &run_jobs)
            .expect("encoder structure frame fits the canvas");
        // "그대로" 가 아닌 명령은 바뀐 블록 줄에만 있다(apply_by_rows 가 디버그 빌드에서 확인한다) — 그 줄만 센다
        let ops = &core.structure.frame().ops;
        self.touched.clear();
        self.touched.resize(ops.len(), false);
        for row in geometry.busy_block_rows(changed_rows) {
            for k in row {
                self.touched[k] = ops[k] != BlockOp::Skip;
            }
        }
        let (touched, coded) = (&self.touched, &self.coded_blocks);
        geometry.exact_blocks_in_rows(coded, transform, changed_rows, &mut self.exact_blocks);
        let exact_blocks = &self.exact_blocks;
        let t2 = stage_clock();
        // 무손실 층은 부호화 블록 밖 이웃을 문맥으로 읽는다: 디코더는 그 시점에 무손실 블록 밖에는 구조층 값만 갖고 있으므로
        // 목표에서도 무손실 블록이 아닌 바뀐 블록을 캔버스(구조층 결과)로 되돌린다(변환층은 decide_frame 에서 원본을 이미 읽고 복원까지 마쳤다)
        geometry.copy_picked_blocks(&mut core.target, &core.canvas, changed_rows, &|k| touched[k] && !exact_blocks[k], threads);
        let mut exact_bytes = Vec::new();
        let has_exact = exact_blocks.contains(&true);
        // 띠 하나짜리 무손실 부호화는 한 스레드로 돈다 — 변환층 마무리(디블로킹 · 평면 셋)와 같은 회차에 얹어 기다리는 시간을 겹친다.
        // 띠가 여럿이면 무손실 층이 스레드를 다 쓰므로 차례로 한다
        // 큰 블록 변환층은 무손실 화소까지 그려 둔 화면에 그리므로 늘 그 뒤다
        let exact_alongside_transform = matches!(core.transform, TransformEncoder::Macroblock(_)) && has_exact && has_transform && threads.count() > 1 && ExactLayer::encodes_in_one_band(exact_blocks);
        if has_exact && !exact_alongside_transform {
            let previous = ExactTemporalContext { references: core.reconstruction.references(), offsets: context_offsets, macroblocks_wide: geometry.mbs_wide };
            core.exact.encode(&core.target, previous, exact_blocks, threads, &mut exact_bytes);
        }
        let t3 = stage_clock();
        let mut transform_bytes = Vec::new();
        if let (true, TransformEncoder::Macroblock(layer)) = (has_transform, &mut core.transform) {
            let previous = ExactTemporalContext { references: core.reconstruction.references(), offsets: context_offsets, macroblocks_wide: geometry.mbs_wide };
            let (exact, target) = (Mutex::new((&mut core.exact, &mut exact_bytes)), &core.target);
            let in_place = EncoderThreads::new(1);
            let exact_job = || {
                let mut guard = exact.lock().unwrap_or_else(|e| e.into_inner());
                let (layer, out) = &mut *guard;
                layer.encode(target, previous, exact_blocks, &in_place, out);
            };
            let alongside: Option<&(dyn Fn() + Sync)> = if exact_alongside_transform { Some(&exact_job) } else { None };
            layer.encode(&mut core.canvas, transform, coded, quality, threads, alongside, &mut transform_bytes);
        }
        if has_exact {
            geometry.copy_picked_blocks(&mut core.canvas, &core.target, changed_rows, &|k| exact_blocks[k], threads);
        }
        if let (true, TransformEncoder::LargeBlock(encoder)) = (has_transform, &mut core.transform) {
            // 복호기도 이 층을 풀 때 구조층 · 무손실 화소까지 그린 화면을 갖고 있다
            let beside = self.threads_beside.as_ref().unwrap_or(threads);
            transform_bytes = encoder.encode(2 * quality, transform, Some(Screen { pixels: &mut core.canvas, width: geometry.width, coded }), threads, beside);
        }
        let t4 = stage_clock();
        core.reconstruction.finish(&mut core.canvas);
        let dirty = geometry.reference_dirty_in_rows(touched, coded, transform, changed_rows);
        match &mut core.transform {
            TransformEncoder::Macroblock(layer) => layer.mark_stale_reference(&dirty),
            TransformEncoder::LargeBlock(encoder) => encoder.layer.mark_stale(&dirty),
        }
        // 다음 장을 위해 목표를 캔버스로 맞추고, 바뀐 블록만 해시를 다시 센다
        geometry.copy_picked_blocks(&mut core.target, &core.canvas, changed_rows, &|k| touched[k], threads);
        core.hash.update(&core.canvas, touched, &run_jobs);
        if let (false, Some(estimated)) = (reset, estimated_exact) {
            if !exact_bytes.is_empty() && estimated > 0 {
                core.exact_calibration.add(exact_bytes.len() as f64 * 8.0, estimated as f64);
            }
        }
        if !transform_bytes.is_empty() && estimated_transform > 0 {
            // 맨 앞 [앞 장 참조?] 바이트는 MB 추정에 없는 장마다의 고정 몫이다. 보정은 최근 장에 크게 기울어서(0.85) 변환 MB 한둘인 타자 장에서는
            // 이 한 바이트가 비율을 몇 % 씩 올려 변환을 비싸게 본다 — 넣고 재니 split_editor 가 앞 장 참조 후보를 다 끈 채로도 +1.6% · −0.09dB 였다
            core.transform_calibration.add((transform_bytes.len() - 1) as f64 * 8.0, estimated_transform as f64);
        }
        let sequence = core.sequence;
        core.sequence = core.sequence.wrapping_add(1);
        out.push(if reset { FRAME_RESET } else { 0 } | if has_transform { FRAME_HAS_TRANSFORM } else { 0 });
        put_varint(out, sequence);
        if has_transform {
            out.push(match core.transform {
                TransformEncoder::Macroblock(_) => quality,
                TransformEncoder::LargeBlock(_) => 2 * quality,
            });
        }
        let mut sections = vec![&structure_bytes, &exact_bytes];
        if has_transform {
            sections.push(&transform_bytes);
        }
        let last = sections.len() - 1;
        for (i, section) in sections.into_iter().enumerate() {
            if i < last {
                put_varint(out, section.len() as u32);
            }
            out.extend_from_slice(section);
        }
        out.extend_from_slice(&core.hash.value().to_le_bytes());
        let t5 = stage_clock();
        self.stages = ScreenEncoderStages {
            milliseconds: [elapsed_ms(t0, t1), elapsed_ms(t1, t2), elapsed_ms(t2, t3), elapsed_ms(t3, t4), elapsed_ms(t4, t5)],
            section_bytes: [structure_bytes.len(), 0, exact_bytes.len(), transform_bytes.len()],
        };
        if reset {
            EncodedScreenFrame::Reset
        } else {
            EncodedScreenFrame::Difference
        }
    }

    #[cfg(test)]
    pub(crate) fn canvas(&self) -> &[u32] {
        &self.core.canvas
    }
}

/// MB 마다 묶음 · 변환의 비트 가운데 미리 정해지는 몫(1/256 비트).
struct MacroblockBundleCosts {
    changed: Vec<bool>,
    /// 묶음: 방식 비트 + 바뀌지 않은 블록의 "그대로" 명령 + 고른 명령들 + 보정한 무손실 추정(무손실뿐인 블록은 명령 비트만)
    bundle_bits: Vec<u32>,
    /// 무손실뿐이라 MB 단위로 셀 블록(MB 안 자리)
    exact_pending: Vec<[bool; 4]>,
    /// 묶음에서 무손실로 정한 블록의 추정 합(보정 전)
    exact_estimate: Vec<u32>,
    /// 변환: 방식 비트 + 남김 비트
    transform_syntax_bits: Vec<u32>,
    transform_ratio: f64,
}

impl MacroblockBundleCosts {
    /// 바뀐 블록이 없는 MB 줄은 0 · 거짓으로 둔다 — 값을 읽는 곳(변환 후보 고르기 · `bundle_quote`)은 바뀐 MB 만 본다.
    fn new(geometry: &FrameGeometry, changed: &[bool], changed_rows: &[bool], bundle: &[BundleBlockChoice], structure: &StructureModel, transform_ratio: f64) -> MacroblockBundleCosts {
        let macroblocks = geometry.mbs_wide * geometry.mbs_high;
        let mut costs = MacroblockBundleCosts {
            changed: vec![false; macroblocks],
            bundle_bits: vec![0; macroblocks],
            exact_pending: vec![[false; 4]; macroblocks],
            exact_estimate: vec![0; macroblocks],
            transform_syntax_bits: vec![0; macroblocks],
            transform_ratio,
        };
        let (bundle_mode, transform_mode) = (structure.macroblock_mode_bits(false), structure.macroblock_mode_bits(true));
        for mb in geometry.busy_macroblocks(changed_rows) {
            let mut keep = [false; 4];
            let mut blocks = 0;
            let mut bits = bundle_mode;
            for k in geometry.blocks_of(mb) {
                keep[blocks] = !changed[k];
                blocks += 1;
                if !changed[k] {
                    // 바뀌지 않은 블록의 "그대로" 비트는 문맥을 모르는 채 1/8 비트로 친다(대개 그보다 싸다)
                    bits += 32;
                    continue;
                }
                costs.changed[mb] = true;
                let choice = bundle[k];
                bits += choice.bits;
                costs.exact_estimate[mb] += choice.exact_estimate;
                costs.exact_pending[mb][geometry.position_in_macroblock(k)] = choice.exact_pending;
            }
            costs.bundle_bits[mb] = bits;
            costs.transform_syntax_bits[mb] = transform_mode + structure.keep_bits(&keep[..blocks]);
        }
        costs
    }

    /// 묶음 비용이 변환의 가장 싼 비용(1비트로 친다)보다 작은가 — 무손실뿐인 블록이 없어 묶음 비용이 이미 다 정해졌을 때만 판정한다.
    fn bundle_is_surely_cheaper(&self, mb: usize) -> bool {
        !self.exact_pending[mb].contains(&true) && (self.bundle_bits[mb] as f64) < self.transform_syntax_bits[mb] as f64 + 256.0 * self.transform_ratio
    }
}

/// 변환층 자리에 앉는 것 — 프로필이 정한다.
enum TransformDecoder {
    /// gsc1 · gsc2
    Macroblock(TransformLayer),
    /// gsc3
    LargeBlock(Box<LargeBlockLayer>),
}

struct DecoderCore {
    structure: StructureDecoder,
    exact: ExactLayer,
    transform: TransformDecoder,
    canvas: Vec<u32>,
    hash: ReconstructionHash,
    sequence: u32,
}

impl DecoderCore {
    fn new(width: usize, height: usize, profile: ScreenCodecProfile) -> Result<DecoderCore, String> {
        // 가장 큰 것부터 잡는다 — 못 잡을 크기면 첫 할당에서 거절된다
        let canvas = crate::try_filled_vec(width * height, 0, "decoder canvas")?;
        Ok(DecoderCore {
            structure: StructureDecoder::new(width, height, profile)?,
            exact: ExactLayer::new(width, height, profile),
            transform: match profile {
                ScreenCodecProfile::Screen | ScreenCodecProfile::Video => TransformDecoder::Macroblock(TransformLayer::new(width, height, profile)?),
                ScreenCodecProfile::LargeBlock => TransformDecoder::LargeBlock(Box::new(LargeBlockLayer::new(width.next_multiple_of(16), height.next_multiple_of(16))?)),
            },
            canvas,
            hash: ReconstructionHash::new(width, height)?,
            sequence: 0,
        })
    }
}

pub(crate) struct DifferenceDecoder {
    geometry: FrameGeometry,
    height: usize,
    profile: ScreenCodecProfile,
    /// 초기화 장마다 새로 만든다 — 옛 것을 먼저 놓고 만든다(8192x8192 에서 둘이 겹치면 WASM 주소를 넘는다). 만들지 못했으면 비어 있다.
    core: Option<DecoderCore>,
    /// 만든 뒤 아직 한 장도 받지 않은 상태 — 첫 초기화 장은 이것을 그대로 쓴다(1080p WASM 에서 다시 잡고 0 으로 채우는 데 10ms 남짓이다).
    /// 실패한 장도 상태를 건드렸을 수 있으므로 어떤 장이든 받기 시작하면 내린다
    core_is_fresh: bool,
    coded_blocks: Vec<bool>,
    touched: Vec<bool>,
    transform: Vec<bool>,
    exact_blocks: Vec<bool>,
    context_offsets: Vec<ContextOffset>,
    changed: Vec<bool>,
}

impl DifferenceDecoder {
    pub(crate) fn new(width: usize, height: usize, profile: ScreenCodecProfile) -> Result<Self, ScreenCodecError> {
        let refuse = |why: String| ScreenCodecError::BadStreamHeader(format!("{width}x{height}: {why}"));
        let core = DecoderCore::new(width, height, profile).map_err(refuse)?;
        let changed = crate::try_filled_vec(width * height / (SCREEN_BLOCK * SCREEN_BLOCK), false, "changed block flags").map_err(refuse)?;
        Ok(Self {
            geometry: FrameGeometry::new(width, height),
            height,
            profile,
            core: Some(core),
            core_is_fresh: true,
            coded_blocks: Vec::new(),
            touched: Vec::new(),
            transform: Vec::new(),
            exact_blocks: Vec::new(),
            context_offsets: Vec::new(),
            changed,
        })
    }

    /// 돌려주는 것은 8x8 블록마다 "바뀌었나"(행 우선). 오류 뒤의 상태는 쓸 수 없다 — 부른 쪽이 초기화 장을 기다린다.
    pub(crate) fn decode(&mut self, frame: &[u8]) -> Result<&[bool], String> {
        let flags = *frame.first().ok_or("empty frame")?;
        if flags & !(FRAME_RESET | FRAME_HAS_TRANSFORM) != 0 {
            return Err(format!("unknown frame flags {flags:#x}"));
        }
        let body = frame.len().checked_sub(FRAME_HASH_BYTES).filter(|&end| end >= 1).ok_or("frame shorter than its hash")?;
        let (body, hash) = frame.split_at(body);
        let hash = u32::from_le_bytes([hash[0], hash[1], hash[2], hash[3]]);
        let reset = flags & FRAME_RESET != 0;
        let mut position = 1;
        let sequence = get_varint(body, &mut position)?;
        // 망가진 초기화 장은 상태를 새로 잡기 전에 거른다 — 몇 바이트로 큰 버퍼를 잡았다 놓게 하지 않는다
        if reset && sequence != 0 {
            return Err(format!("sequence gap: got {sequence} in a reset frame"));
        }
        if reset && !std::mem::take(&mut self.core_is_fresh) {
            self.core = None;
            self.core = Some(DecoderCore::new(self.geometry.width, self.height, self.profile)?);
        }
        self.core_is_fresh = false;
        let core = self.core.as_mut().ok_or("no decoder state: the last reset frame could not allocate it")?;
        if sequence != core.sequence {
            return Err(format!("sequence gap: got {sequence}, want {}", core.sequence));
        }
        let has_transform = flags & FRAME_HAS_TRANSFORM != 0;
        let quality = if has_transform {
            let q = *body.get(position).ok_or("missing transform q")?;
            position += 1;
            q
        } else {
            0
        };
        let structure_bytes = take_section(body, &mut position)?;
        let (exact_bytes, transform_bytes) = if has_transform { (take_section(body, &mut position)?, &body[position..]) } else { (&body[position..], &[][..]) };
        let geometry = &self.geometry;
        let run_jobs = |jobs: usize, work: &(dyn Fn(usize) + Sync)| (0..jobs).for_each(work);
        match &mut core.transform {
            _ if !has_transform => {}
            TransformDecoder::Macroblock(layer) => layer.sync_stale_reference(&core.canvas, None),
            TransformDecoder::LargeBlock(_) if reset => {}
            TransformDecoder::LargeBlock(layer) => {
                layer.sync(&core.canvas, geometry.width, &run_jobs)?;
            }
        }
        let draws_unseen = matches!(core.transform, TransformDecoder::LargeBlock(_));
        let frame = core.structure.decode_apply(structure_bytes, &mut core.canvas, &mut self.coded_blocks, draws_unseen)?;
        collect_touched_blocks(&frame.ops, &mut self.touched);
        for (changed, &touched) in self.changed.iter_mut().zip(&self.touched) {
            *changed = reset || touched;
        }
        self.transform.clear();
        self.transform.extend_from_slice(&frame.transform_macroblocks);
        let (coded, transform) = (&self.coded_blocks, &self.transform);
        if transform.contains(&true) != has_transform {
            return Err("transform layer presence does not match the macroblock modes".into());
        }
        geometry.exact_blocks(coded, transform, &mut self.exact_blocks);
        if self.exact_blocks.contains(&true) {
            context_offsets(geometry, &frame.context_vectors, &mut self.context_offsets);
            let previous = ExactTemporalContext {
                references: core.structure.reconstruction.references(),
                offsets: &self.context_offsets,
                macroblocks_wide: geometry.mbs_wide,
            };
            core.exact.decode(exact_bytes, &mut core.canvas, previous, &self.exact_blocks)?;
        } else if !exact_bytes.is_empty() {
            return Err("exact bytes without exact blocks".into());
        }
        match &mut core.transform {
            _ if !has_transform => {}
            TransformDecoder::Macroblock(layer) => layer.decode(transform_bytes, quality, &mut core.canvas, transform, coded, core.structure.reconstruction.references())?,
            TransformDecoder::LargeBlock(layer) => {
                let screen = Screen { pixels: &mut core.canvas, width: geometry.width, coded };
                layer.decode(transform_bytes, quality, transform, Some(screen)).map_err(|corrupt| corrupt.0.to_string())?;
            }
        }
        core.structure.reconstruction.finish(&mut core.canvas);
        let dirty = geometry.reference_dirty(&self.touched, coded, transform);
        match &mut core.transform {
            TransformDecoder::Macroblock(layer) => layer.mark_stale_reference(&dirty),
            TransformDecoder::LargeBlock(layer) => layer.mark_stale(&dirty),
        }
        core.sequence = core.sequence.wrapping_add(1);
        core.hash.update(&core.canvas, &self.touched, &run_jobs);
        if core.hash.value() != hash {
            return Err(format!("reconstruction hash mismatch at sequence {sequence}"));
        }
        Ok(&self.changed)
    }

    /// 큰 블록 변환층의 지금 확률.
    #[cfg(test)]
    pub(crate) fn large_block_model(&mut self) -> &mut crate::large_block_syntax::LargeBlockModel {
        match self.core.as_mut().map(|core| &mut core.transform) {
            Some(TransformDecoder::LargeBlock(layer)) => &mut layer.model,
            _ => panic!("no large block layer"),
        }
    }

    /// 초기화 장을 만들지 못한 디코더(할당 실패)는 빈 화면을 내놓는다 — 부른 쪽은 이미 `Err` 를 받아 초기화 장을 기다린다.
    pub(crate) fn canvas(&self) -> &[u32] {
        self.core.as_ref().map_or(&[], |core| &core.canvas)
    }
}

#[cfg(test)]
mod large_block_tests;

#[cfg(test)]
mod tests {
    use super::*;

    /// 글자 바탕 + 움직이는 잡음 사진 창 — 구조층 · 무손실 · 변환 세 층을 다 쓰게 한다.
    fn mixed_picture(width: usize, height: usize, frame: u32) -> Vec<u32> {
        let mut out = vec![0u32; width * height];
        for y in 0..height {
            for x in 0..width {
                let ink = ((x as u32 / 2).wrapping_mul(2654435761) ^ ((y as u32 + frame) / 3).wrapping_mul(40503)).rotate_left(7) % 5 == 0;
                out[y * width + x] = if ink { 0x203040 } else { 0xfaf8f6 };
            }
        }
        let (wx, wy) = (width / 4 + frame as usize % 7, height / 4);
        for y in wy..(wy + height / 2).min(height) {
            for x in wx..(wx + width / 2).min(width) {
                let (u, v) = ((x - wx) as u32 + frame * 3, (y - wy) as u32);
                let n = (u.wrapping_mul(374761393) ^ v.wrapping_mul(668265263)).wrapping_mul(2246822519) >> 27;
                let g = (u * 2 + v + n) & 255;
                out[y * width + x] = g | ((g * 3 / 4 + 20) << 8) | ((255 - g / 2) << 16);
            }
        }
        out
    }

    /// 변환층이 다른 두 프로필.
    const LAYERS: [ScreenCodecProfile; 2] = [ScreenCodecProfile::Screen, ScreenCodecProfile::LargeBlock];

    /// gsc1 · gsc2 의 변환층.
    fn macroblock_layer(encoder: &mut DifferenceEncoder) -> &mut TransformLayer {
        match &mut encoder.core.transform {
            TransformEncoder::Macroblock(layer) => layer,
            TransformEncoder::LargeBlock(_) => panic!("the large block profile has no macroblock layer"),
        }
    }

    fn encode_stream(profile: ScreenCodecProfile, width: usize, height: usize, threads: usize, qualities: &[u8]) -> Vec<(Vec<u8>, Vec<u32>)> {
        let mut encoder = DifferenceEncoder::with_threads(width, height, EncoderThreads::new(threads), profile);
        let mut frames = Vec::new();
        for (i, &q) in qualities.iter().enumerate() {
            encoder.set_quality(q);
            if i == qualities.len() / 2 + 1 {
                encoder.request_reset();
            }
            let mut out = Vec::new();
            let kind = encoder.encode(&mixed_picture(width, height, i as u32), &mut out);
            assert!(kind != EncodedScreenFrame::Unchanged);
            frames.push((out, encoder.canvas().to_vec()));
        }
        frames
    }

    #[test]
    fn lossy_and_lossless_frames_decode_to_the_encoder_canvas_across_quality_switches_and_resets() {
        // 6번째 장이 초기화 장이다(encode_stream). 바뀌지 않은 곳은 다시 보내지 않으므로, 손실 장 뒤의 눈금 0 장은 바뀐 곳만 원본과 같다 —
        // 원본과 통째로 같아야 하는 것은 초기화 뒤 눈금 0 만 이어진 장(0번 · 6번)이다
        let qualities = [0, 22, 22, 34, 0, 63, 0, 22, 0, 1];
        for (width, height, profile) in [(16, 16), (24, 40), (136, 88), (256, 144)].into_iter().flat_map(|(width, height)| LAYERS.map(|profile| (width, height, profile))) {
            let mut decoder = DifferenceDecoder::new(width, height, profile).unwrap();
            for (i, (frame, canvas)) in encode_stream(profile, width, height, 2, &qualities).iter().enumerate() {
                decoder.decode(frame).unwrap_or_else(|e| panic!("{profile:?} {width}x{height} frame {i}: {e}"));
                assert!(decoder.canvas() == &canvas[..], "{profile:?} {width}x{height} frame {i}");
                if i == 0 || i == 6 {
                    assert!(decoder.canvas() == &mixed_picture(width, height, i as u32)[..], "quality 0 is lossless");
                }
            }
        }
    }

    /// 눈금을 거칠게 하면 바이트가 2% 넘게 늘지 않는다 — 방식 결정이 같은 J 로 무손실 · 변환을 견주면 거친 눈금이 고운 눈금보다
    /// 비쌀 까닭이 없다(무손실 눈금 0 도 포함).
    #[test]
    fn a_coarser_quality_never_costs_more_than_two_percent_extra() {
        let (width, height) = (320, 192);
        for profile in LAYERS {
            let totals: Vec<(u8, usize)> = [0u8, 8, 16, 24, 32, 40, 48, 56, 63]
                .iter()
                .map(|&q| {
                    let mut encoder = DifferenceEncoder::with_threads(width, height, EncoderThreads::new(2), profile);
                    encoder.set_quality(q);
                    let bytes = (0..6u32).map(|frame| {
                        let mut out = Vec::new();
                        encoder.encode(&mixed_picture(width, height, frame), &mut out);
                        out.len()
                    });
                    (q, bytes.sum())
                })
                .collect();
            for pair in totals.windows(2) {
                let ((finer, finer_bytes), (coarser, coarser_bytes)) = (pair[0], pair[1]);
                assert!(coarser_bytes * 100 <= finer_bytes * 102, "{profile:?}: q{coarser} {coarser_bytes} bytes > q{finer} {finer_bytes} bytes + 2%: {totals:?}");
            }
        }
    }

    /// 영상 같은 장: 장마다 밝기가 한 단계 흔들리는 매끈한 바탕(건너뛰기 MB) + 장마다 다른 자리의 새 무늬 칸 몇 개(화면 내 MB) — 화면 내 MB 바로 뒤에 건너뛰기 MB 가 온다.
    /// `grain` 은 장마다 새로 뿌리는 잡음의 세기다(0 이면 위 설명 그대로, 크면 화면 전체가 변환 MB 가 되어 변환 바이트가 커진다).
    fn video_like_picture(width: usize, height: usize, frame: u32, grain: u32) -> Vec<u32> {
        let mut out = vec![0u32; width * height];
        for y in 0..height {
            for x in 0..width {
                let noise = ((x as u32).wrapping_mul(2246822519) ^ (y as u32).wrapping_mul(3266489917) ^ frame.wrapping_mul(668265263)).wrapping_mul(374761393) >> 24;
                let g = ((x * 3 + y * 2) / 5 % 200) as u32 + 20 + (frame & 1) + noise * grain / 256;
                out[y * width + x] = g | ((g / 2 + 64) << 8) | ((255 - g) << 16);
            }
        }
        let squares = (width * height / 256 / 12) as u32;
        for k in 0..squares {
            let seed = (frame * squares + k).wrapping_mul(2654435761);
            let (bx, by) = ((seed >> 8) as usize % (width / 16), (seed >> 20) as usize % (height / 16));
            let (r, g) = (seed >> 24, (seed >> 16) & 255);
            for y in 0..16 {
                for x in 0..16 {
                    let n = ((x as u32 * 7 + y as u32 * 13) ^ seed) & 15;
                    out[(by * 16 + y) * width + bx * 16 + x] = ((r + x as u32 * 4 + n) & 255) << 16 | ((g + y as u32 * 4) & 255) << 8 | (n * 8);
                }
            }
        }
        out
    }

    #[test]
    fn a_video_like_stream_with_intra_and_skip_macroblocks_decodes_to_the_encoder_canvas() {
        // 2048x544 는 장의 변환이 커서 변환층이 가로 띠 여럿으로 나뉜다 — 띠 수가 스레드 수와 무관한지도 본다
        for (width, height, grain, profile) in [(320, 192, 0), (2048, 544, 24)].into_iter().flat_map(|(width, height, grain)| LAYERS.map(|profile| (width, height, grain, profile))) {
            let mut streams = Vec::new();
            for threads in [1, 8] {
                let mut encoder = DifferenceEncoder::with_threads(width, height, EncoderThreads::new(threads), profile);
                let mut decoder = DifferenceDecoder::new(width, height, profile).unwrap();
                let mut stream = Vec::new();
                for q in [24, 40] {
                    encoder.set_quality(q);
                    for i in 0..5 {
                        let mut out = Vec::new();
                        encoder.encode(&video_like_picture(width, height, i, grain), &mut out);
                        decoder.decode(&out).unwrap_or_else(|e| panic!("{profile:?} {width}x{height} q {q} frame {i}: {e}"));
                        assert!(decoder.canvas() == encoder.canvas(), "{profile:?} {width}x{height} q {q} frame {i}");
                        stream.push(out);
                    }
                }
                streams.push(stream);
            }
            assert!(streams[0] == streams[1], "{profile:?} {width}x{height}: 1 and 8 threads");
        }
    }

    /// 장마다 (5, 3) 씩 흐르는 글자 무늬에 장마다 다른 점이 드문드문 뿌려진다 — 점이 없는 블록은 복사되고(그 벡터가 후보가 된다),
    /// 점이 있는 블록은 무손실 층이 문맥 벡터로 앞 장의 옮긴 자리를 읽어야 싸다.
    fn drifting_speckled_picture(width: usize, height: usize, frame: u32) -> Vec<u32> {
        let mut out = vec![0u32; width * height];
        for y in 0..height {
            for x in 0..width {
                let (u, v) = (x as u32 + 5 * frame, y as u32 + 3 * frame);
                let ink = ((u / 2).wrapping_mul(2654435761) ^ (v / 3).wrapping_mul(40503)).rotate_left(7) % 5 == 0;
                let speck = ((x as u32).wrapping_mul(374761393) ^ (y as u32).wrapping_mul(668265263) ^ frame.wrapping_mul(2246822519)).wrapping_mul(3266489917) >> 24 == 0;
                out[y * width + x] = if speck { 0xd02020 } else if ink { 0x203040 } else { 0xfaf8f6 };
            }
        }
        out
    }

    /// 두 그림이 번갈아 나오면 세 번째 장부터는 두 장 전 화면(나이 1)에서 복사한다 — 직전 화면에는 없는 내용이다.
    #[test]
    fn alternating_pictures_copy_from_the_frame_before_last_and_decode_back() {
        let (width, height) = (256, 144);
        let pictures = [drifting_speckled_picture(width, height, 0), drifting_speckled_picture(width, height, 7)];
        let mut streams = Vec::new();
        for threads in [1, 8] {
            let mut encoder = DifferenceEncoder::new(width, height, threads);
            let mut decoder = DifferenceDecoder::new(width, height, ScreenCodecProfile::Screen).unwrap();
            let (mut stream, mut older_copies) = (Vec::new(), 0);
            for (i, q) in [0u8, 0, 0, 30, 0, 30].into_iter().enumerate() {
                encoder.set_quality(q);
                let mut out = Vec::new();
                encoder.encode(&pictures[i % 2], &mut out);
                older_copies += encoder.core.structure.frame().ops.iter().filter(|op| matches!(op, BlockOp::Copy(v) if v.age > 0)).count();
                decoder.decode(&out).unwrap_or_else(|e| panic!("{threads} threads frame {i}: {e}"));
                assert!(decoder.canvas() == encoder.canvas(), "{threads} threads frame {i}");
                stream.push(out);
            }
            assert!(older_copies > 0, "no block was copied from an earlier frame");
            streams.push(stream);
        }
        assert!(streams[0] == streams[1], "1 and 8 threads");
    }

    #[test]
    fn drifting_text_with_specks_uses_context_vectors_and_decodes_back() {
        // 256x144 에서는 새 문맥 벡터 비트(나이 한 비트를 더한 뒤)가 MB 하나의 이득과 1비트 안쪽으로 갈려 0 을 고르기도 한다 — 이득이 분명한 크기로 잰다
        let (width, height) = (512, 288);
        let mut streams = Vec::new();
        for threads in [1, 8] {
            let mut encoder = DifferenceEncoder::new(width, height, threads);
            let mut decoder = DifferenceDecoder::new(width, height, ScreenCodecProfile::Screen).unwrap();
            let (mut stream, mut moved) = (Vec::new(), 0);
            for (i, q) in [0u8, 0, 0, 30, 30, 0].into_iter().enumerate() {
                encoder.set_quality(q);
                let mut out = Vec::new();
                encoder.encode(&drifting_speckled_picture(width, height, i as u32), &mut out);
                // 나이 a 장 앞 화면이면 흐른 거리도 (a + 1) 배다
                let drift = |v: &&ContextVector| (v.dx.abs(), v.dy.abs()) == (5 * (v.age as i32 + 1), 3 * (v.age as i32 + 1));
                moved += encoder.core.structure.frame().context_vectors.iter().filter(drift).count();
                decoder.decode(&out).unwrap_or_else(|e| panic!("{threads} threads frame {i}: {e}"));
                assert!(decoder.canvas() == encoder.canvas(), "{threads} threads frame {i}");
                stream.push(out);
            }
            assert!(moved > 0, "no macroblock read an earlier frame through the drift vector");
            streams.push(stream);
        }
        assert!(streams[0] == streams[1], "1 and 8 threads");
    }

    /// 값 잡음(8화소 격자의 무작위 값을 쌍선형으로 이은 것)을 1/4 화소 좌표 (ox, oy)만큼 옮겨 그린다 — 장마다 1/4 화소 단위로 흐르는 지도.
    fn panning_picture(width: usize, height: usize, ox: i32, oy: i32) -> Vec<u32> {
        let lattice = |gx: i32, gy: i32| ((gx as u32).wrapping_mul(2654435761) ^ (gy as u32).wrapping_mul(40503)).wrapping_mul(2246822519) >> 24;
        let mut out = vec![0u32; width * height];
        for y in 0..height as i32 {
            for x in 0..width as i32 {
                // 1/32 화소 격자 좌표: 8화소 칸 = 32 x 4
                let (u, v) = (x * 4 + ox, y * 4 + oy);
                let (gx, gy, fx, fy) = (u.div_euclid(32), v.div_euclid(32), u.rem_euclid(32) as u32, v.rem_euclid(32) as u32);
                let top = lattice(gx, gy) * (32 - fx) + lattice(gx + 1, gy) * fx;
                let bottom = lattice(gx, gy + 1) * (32 - fx) + lattice(gx + 1, gy + 1) * fx;
                let g = (top * (32 - fy) + bottom * fy) >> 10;
                out[(y as usize) * width + x as usize] = g | ((g / 2 + 60) << 8) | ((200 - g / 2) << 16);
            }
        }
        out
    }

    /// 화면 전체가 1/4 화소 단위로 흐르면 변환층이 장 벡터 목록을 싣고 MB 들이 번호로 가리킨다 — 복호기가 그것을 같게 풀고,
    /// 목록을 정하는 표본 탐색도 스레드 수와 무관하다.
    #[test]
    fn a_panning_picture_uses_the_frame_vector_list_and_decodes_to_the_encoder_canvas() {
        let (width, height) = (320, 192);
        let mut streams = Vec::new();
        for threads in [1, 8] {
            let mut encoder = DifferenceEncoder::new(width, height, threads);
            let mut decoder = DifferenceDecoder::new(width, height, ScreenCodecProfile::Screen).unwrap();
            encoder.set_quality(40);
            let mut stream = Vec::new();
            let mut listed_macroblocks = 0;
            for i in 0..6 {
                let mut out = Vec::new();
                encoder.encode(&panning_picture(width, height, -9 * i, -5 * i), &mut out);
                decoder.decode(&out).unwrap_or_else(|e| panic!("{threads} threads frame {i}: {e}"));
                assert!(decoder.canvas() == encoder.canvas(), "{threads} threads frame {i}");
                let transform = macroblock_layer(&mut encoder);
                listed_macroblocks += transform.mb_info.iter().filter(|e| e.stamp == transform.stamp && e.list_index.is_some()).count();
                stream.push(out);
            }
            assert!(listed_macroblocks > 100, "{threads} threads: only {listed_macroblocks} macroblocks used the frame vector list");
            streams.push(stream);
        }
        assert!(streams[0] == streams[1], "1 and 8 threads");
    }

    /// 가만히 있는 무늬 바탕 위로 다른 무늬의 창이 장마다 (5.25, 3.25) 화소씩 끌려간다(창 안 무늬는 1/4 화소까지 따라 흐르고 테두리는
    /// 정수 화소로 내린 자리) — 창 테두리에 걸친 MB 는 칸마다 벡터가 다르다.
    fn dragged_window_picture(width: usize, height: usize, frame: i32) -> Vec<u32> {
        let mut out = panning_picture(width, height, 0, 0);
        let window = panning_picture(width, height, 4001 - 21 * frame, 2999 - 13 * frame);
        let (wx, wy) = (37 + 21 * frame / 4, 29 + 13 * frame / 4);
        for y in wy..(wy + 90).min(height as i32) {
            for x in wx..(wx + 150).min(width as i32) {
                out[y as usize * width + x as usize] = window[y as usize * width + x as usize] ^ 0x00_40_00_40;
            }
        }
        out
    }

    #[test]
    fn a_dragged_window_uses_four_vectors_on_its_border_and_decodes_to_the_encoder_canvas() {
        let (width, height) = (320, 192);
        let mut streams = Vec::new();
        for threads in [1, 8] {
            let mut encoder = DifferenceEncoder::new(width, height, threads);
            let mut decoder = DifferenceDecoder::new(width, height, ScreenCodecProfile::Screen).unwrap();
            encoder.set_quality(32);
            let mut stream = Vec::new();
            let mut split_macroblocks = 0;
            for i in 0..6 {
                let mut out = Vec::new();
                encoder.encode(&dragged_window_picture(width, height, i), &mut out);
                decoder.decode(&out).unwrap_or_else(|e| panic!("{threads} threads frame {i}: {e}"));
                assert!(decoder.canvas() == encoder.canvas(), "{threads} threads frame {i}");
                let transform = macroblock_layer(&mut encoder);
                split_macroblocks += transform.mb_info.iter().filter(|e| e.stamp == transform.stamp && e.four_vectors).count();
                stream.push(out);
            }
            assert!(split_macroblocks > 0, "{threads} threads: no macroblock used four vectors");
            streams.push(stream);
        }
        assert!(streams[0] == streams[1], "1 and 8 threads");
    }

    /// 무늬 바탕의 밝기가 장마다 줄어든다 — 밝기 보상(a · p + b)이 맞는 장면.
    fn fading_picture(width: usize, height: usize, frame: usize) -> Vec<u32> {
        let scale = 100 - 9 * frame as u32;
        panning_picture(width, height, 0, 0).iter().map(|&p| [16, 8, 0].iter().fold(0, |out, &shift| out | (((p >> shift) & 255) * scale / 100) << shift)).collect()
    }

    /// 두 무늬가 번갈아 나오고 같은 무늬는 나올 때마다 (4, 2) 화소 흐른다. 왼쪽 반은 그대로라 구조층이 두 장 전 화면(나이 1)에서 옮겨 복사하고,
    /// 오른쪽 반은 장마다 잡음이 얹혀 복사가 안 된다 — 변환층이 앞 장 참조(번호 1)로 예측해야 싼 곳이다.
    fn alternating_noisy_picture(width: usize, height: usize, frame: usize) -> Vec<u32> {
        let (base, step) = ((frame % 2) as i32 * 40_000, (frame / 2) as i32);
        let mut out = panning_picture(width, height, base + 16 * step, base + 8 * step);
        for y in 0..height {
            for x in width / 2..width {
                let n = ((x as u32).wrapping_mul(374761393) ^ (y as u32).wrapping_mul(668265263) ^ (frame as u32).wrapping_mul(2246822519)).wrapping_mul(3266489917) >> 29;
                out[y * width + x] = out[y * width + x].wrapping_add(n * 0x01_01_01) & 0x00ff_ffff;
            }
        }
        out
    }

    /// 동영상 프로필(변환층 색 잔차 반 해상도): 화면내 · 칸 벡터 넷 · 밝기 보상 · 앞 장 참조가 실제로 나오는 장면들이 인코더가 쥔 캔버스 그대로 풀리고(복원 해시도
    /// 맞는다), 스레드 수(1 · 3 · 8 · 16)와 무관하게 같은 바이트다. 초기화 장 · 무손실 장 뒤의 변환 장, MB 격자가 16 의 배수가 아닌 크기도 지난다.
    #[test]
    fn video_and_large_block_streams_use_every_transform_tool_and_decode_to_the_encoder_canvas() {
        type Scene = fn(usize, usize, usize) -> Vec<u32>;
        let scenes: [(&str, usize, usize, Scene, &[u8], Option<usize>); 4] = [
            ("video", 200, 120, |w, h, i| video_like_picture(w, h, i as u32, 24), &[0, 24, 40, 40, 0, 24, 24], Some(4)),
            ("dragged window", 320, 192, |w, h, i| dragged_window_picture(w, h, i as i32), &[32; 6], None),
            ("fade", 320, 192, fading_picture, &[32; 6], None),
            ("alternating", 256, 144, alternating_noisy_picture, &[0, 30, 30, 30, 30, 30, 30, 30], None),
        ];
        // 화면내 · 칸 벡터 넷 · 밝기 보상 · 앞 장 참조를 고른 MB 수(스레드 하나에서)
        let mut tools = [0usize; 4];
        let profiles = [ScreenCodecProfile::Video, ScreenCodecProfile::LargeBlock];
        for ((name, width, height, picture, qualities, reset_at), profile) in scenes.into_iter().flat_map(|scene| profiles.map(|profile| (scene, profile))) {
            let mut streams = Vec::new();
            for threads in [1, 3, 8, 16] {
                let mut encoder = DifferenceEncoder::with_threads(width, height, EncoderThreads::new(threads), profile);
                let mut decoder = DifferenceDecoder::new(width, height, profile).unwrap();
                let mut stream = Vec::new();
                for (i, &q) in qualities.iter().enumerate() {
                    encoder.set_quality(q);
                    if reset_at == Some(i) {
                        encoder.request_reset();
                    }
                    let mut out = Vec::new();
                    encoder.encode(&picture(width, height, i), &mut out);
                    decoder.decode(&out).unwrap_or_else(|e| panic!("{name} {threads} threads frame {i}: {e}"));
                    assert!(decoder.canvas() == encoder.canvas(), "{name} {threads} threads frame {i}");
                    if threads == 1 && q > 0 && profile == ScreenCodecProfile::Video {
                        for (intra, weighted, four_vectors, reference) in macroblock_layer(&mut encoder).decided_tools() {
                            for (count, used) in tools.iter_mut().zip([intra, four_vectors, weighted, reference > 0]) {
                                *count += used as usize;
                            }
                        }
                    }
                    stream.push(out);
                }
                streams.push(stream);
            }
            assert!(streams[1..].iter().all(|s| *s == streams[0]), "{profile:?} {name}: the thread count changed the bitstream");
        }
        assert!(tools.iter().all(|&n| n > 0), "intra, four vectors, weighted prediction, older reference: {tools:?}");
    }

    #[test]
    fn the_bitstream_is_the_same_for_one_two_and_eight_threads() {
        let qualities = [22, 22, 0, 34, 22];
        let (width, height) = (256, 144);
        for profile in LAYERS {
            let one = encode_stream(profile, width, height, 1, &qualities);
            for threads in [2, 8] {
                assert!(encode_stream(profile, width, height, threads, &qualities) == one, "{profile:?} {width}x{height} {threads} threads");
            }
        }
    }

    /// 장을 (머리, 층 구간들, 해시)로 나눈다 — 머리 = 종류 · 순번 · q.
    /// 무손실 층 시작 확률 표를 만든다(손으로 돌린다 — crate/train-initial-state 의 안내대로).
    /// GSC_TRAINING_SCENES = 1920x1080 BGR 원본 파일들(';' 로 구분), GSC_TRAINING_OUT = 쓸 표 파일. 각 장면의 첫 장(초기화 장)만 센다.
    #[test]
    #[ignore]
    fn train_exact_initial_probabilities() {
        let (width, height) = (1920, 1080);
        let scenes = std::env::var("GSC_TRAINING_SCENES").expect("GSC_TRAINING_SCENES");
        let out = std::env::var("GSC_TRAINING_OUT").expect("GSC_TRAINING_OUT");
        let mut totals: Vec<[u64; 2]> = Vec::new();
        for path in scenes.split(';').filter(|p| !p.is_empty()) {
            let mut bgr = vec![0u8; width * height * 3];
            std::io::Read::read_exact(&mut std::fs::File::open(path).expect(path), &mut bgr).expect(path);
            let picture: Vec<u32> = bgr.chunks_exact(3).map(|p| u32::from_le_bytes([p[0], p[1], p[2], 0])).collect();
            let mut encoder = DifferenceEncoder::new(width, height, 8);
            encoder.encode(&picture, &mut Vec::new());
            let counts = crate::exact_layer::count_initial_events(&picture, &vec![0; width * height], &encoder.exact_blocks, width);
            totals.resize(counts.len(), [0, 0]);
            for (total, count) in totals.iter_mut().zip(counts) {
                total[0] += count[0];
                total[1] += count[1];
            }
        }
        std::fs::write(&out, crate::initial_probability_table::training::initial_table_bytes(&totals)).expect(&out);
    }

    /// 변환층 시작 확률 표를 만든다(손으로 돌린다). 환경 변수는 `train_exact_initial_probabilities` 와 같다.
    /// 각 장면의 첫 장(초기화 장)을 자주 쓰는 눈금 몇으로 부호화해 변환 MB 의 적응 비트를 센다.
    #[test]
    #[ignore]
    fn train_transform_initial_probabilities() {
        train_transform_initial_probabilities_for(ScreenCodecProfile::Screen);
    }

    /// 동영상 프로필(색 잔차 반 해상도)의 표(`transform_initial_probabilities_video.bin`) — 같은 방법으로 그 프로필의 부호기가 센다. 개발용 장면만 넣는다
    /// (처음 보는 장면은 학습에 쓰지 않는다).
    #[test]
    #[ignore]
    fn train_video_transform_initial_probabilities() {
        train_transform_initial_probabilities_for(ScreenCodecProfile::Video);
    }

    fn train_transform_initial_probabilities_for(profile: ScreenCodecProfile) {
        let (width, height) = (1920, 1080);
        let scenes = std::env::var("GSC_TRAINING_SCENES").expect("GSC_TRAINING_SCENES");
        let out = std::env::var("GSC_TRAINING_OUT").expect("GSC_TRAINING_OUT");
        let mut totals: Vec<[u64; 2]> = Vec::new();
        for path in scenes.split(';').filter(|p| !p.is_empty()) {
            let mut bgr = vec![0u8; width * height * 3];
            std::io::Read::read_exact(&mut std::fs::File::open(path).expect(path), &mut bgr).expect(path);
            let picture: Vec<u32> = bgr.chunks_exact(3).map(|p| u32::from_le_bytes([p[0], p[1], p[2], 0])).collect();
            for quality in [24, 32, 40, 48] {
                let mut encoder = DifferenceEncoder::with_threads(width, height, EncoderThreads::new(8), profile);
                encoder.set_quality(quality);
                encoder.encode(&picture, &mut Vec::new());
                let counts = crate::transform_search::count_initial_transform_events(match &mut encoder.core.transform { TransformEncoder::Macroblock(layer) => layer, TransformEncoder::LargeBlock(_) => panic!("{profile:?}") }, &encoder.transform);
                totals.resize(counts.len(), [0, 0]);
                for (total, count) in totals.iter_mut().zip(counts) {
                    total[0] += count[0];
                    total[1] += count[1];
                }
            }
        }
        std::fs::write(&out, crate::initial_probability_table::training::initial_table_bytes(&totals)).expect(&out);
    }

    fn split_frame(frame: &[u8]) -> (Vec<u8>, Vec<Vec<u8>>, Vec<u8>) {
        let (body, hash) = frame.split_at(frame.len() - FRAME_HASH_BYTES);
        let has_transform = body[0] & FRAME_HAS_TRANSFORM != 0;
        let mut position = 1;
        get_varint(body, &mut position).unwrap();
        position += has_transform as usize;
        let head = body[..position].to_vec();
        let mut sections = Vec::new();
        for _ in 0..1 + has_transform as usize {
            sections.push(take_section(body, &mut position).unwrap().to_vec());
        }
        sections.push(body[position..].to_vec());
        (head, sections, hash.to_vec())
    }

    fn join_frame(head: &[u8], sections: &[Vec<u8>], hash: &[u8]) -> Vec<u8> {
        let mut out = head.to_vec();
        for (i, section) in sections.iter().enumerate() {
            if i + 1 < sections.len() {
                put_varint(&mut out, section.len() as u32);
            }
            out.extend_from_slice(section);
        }
        out.extend_from_slice(hash);
        out
    }

    #[test]
    fn a_byte_added_after_any_layer_section_is_refused() {
        for profile in LAYERS {
            let frames = encode_stream(profile, 136, 88, 1, &[0, 22, 34, 22, 0]);
            let mut checked_sections = 0;
            for (index, (frame, _)) in frames.iter().enumerate() {
                let (head, sections, hash) = split_frame(frame);
                assert!(join_frame(&head, &sections, &hash) == *frame);
                for section in 0..sections.len() {
                    for extra in [0x00, 0xA5] {
                        let mut longer = sections.clone();
                        longer[section].push(extra);
                        let mut decoder = DifferenceDecoder::new(136, 88, profile).unwrap();
                        for (earlier, _) in &frames[..index] {
                            decoder.decode(earlier).unwrap();
                        }
                        let result = decoder.decode(&join_frame(&head, &longer, &hash));
                        assert!(result.is_err(), "{profile:?} frame {index} section {section} + {extra:#x} was accepted");
                    }
                    checked_sections += !sections[section].is_empty() as usize;
                }
            }
            assert!(checked_sections >= 9, "{profile:?}: the stream must exercise structure, exact and transform sections");
        }
    }

    #[test]
    fn a_reset_frame_after_a_damaged_first_frame_rebuilds_the_decoder_state() {
        for (profile, qualities) in LAYERS.into_iter().flat_map(|profile| [(profile, [0, 22]), (profile, [22, 30])]) {
            let frames = encode_stream(profile, 136, 88, 1, &qualities);
            let (reset, canvas) = &frames[0];
            // 새 디코더의 첫 초기화 장은 만든 상태를 그대로 쓴다 — 망가진 첫 장이 그 상태를 더럽혔다면 다음 초기화 장은 새로 만들어야 한다
            for cut in [reset.len() / 3, reset.len() / 2, reset.len() - 5] {
                let mut damaged = reset.clone();
                damaged[cut] ^= 0x5A;
                let mut decoder = DifferenceDecoder::new(136, 88, profile).unwrap();
                let _ = decoder.decode(&damaged);
                decoder.decode(reset).unwrap_or_else(|e| panic!("{profile:?} byte {cut} damaged first: {e}"));
                assert!(decoder.canvas() == &canvas[..], "{profile:?} byte {cut} damaged first");
                decoder.decode(&frames[1].0).unwrap_or_else(|e| panic!("{profile:?} byte {cut} damaged first, then the next frame: {e}"));
                assert!(decoder.canvas() == &frames[1].1[..]);
            }
        }
    }

    #[test]
    fn corrupted_frames_are_refused_or_decoded_without_panicking() {
        let streams = LAYERS.map(|profile| (profile, encode_stream(profile, 136, 88, 1, &[22, 22, 34])));
        let mut noise = 0x9E37_79B9_7F4A_7C15u64;
        let mut next = || {
            noise ^= noise << 13;
            noise ^= noise >> 7;
            noise ^= noise << 17;
            noise
        };
        for round in 0..4000 {
            let (profile, frames) = &streams[round / 4 % 2];
            let mut decoder = DifferenceDecoder::new(136, 88, *profile).unwrap();
            let target = round % 2;
            if target == 1 {
                decoder.decode(&frames[0].0).unwrap();
            }
            let mut broken = frames[target].0.clone();
            if round % 4 < 2 {
                broken.truncate(next() as usize % broken.len());
                assert!(decoder.decode(&broken).is_err(), "round {round}: truncated frame accepted");
            } else {
                for _ in 0..1 + next() % 3 {
                    let at = next() as usize % broken.len();
                    broken[at] ^= 1 << (next() % 8);
                }
                // 뒤집힌 비트는 거의 늘 해시가 잡는다 — 여기서 보는 것은 패닉 · 무한 반복이 없다는 것
                let _ = decoder.decode(&broken);
            }
        }
        assert!(DifferenceDecoder::new(usize::MAX / 64, 8, ScreenCodecProfile::Screen).is_err(), "a size that cannot be allocated is refused, not aborted");
        let mut decoder = DifferenceDecoder::new(136, 88, ScreenCodecProfile::Screen).unwrap();
        let mut unknown_flags = streams[0].1[0].0.clone();
        unknown_flags[0] |= 0x80;
        assert!(decoder.decode(&unknown_flags).is_err());
    }

    #[test]
    fn a_runaway_motion_extrapolation_does_not_overflow_in_a_debug_build() {
        // 앞 장 복사 벡터가 없는 장이 이어지면 외삽값이 recent_motion 으로 되먹여 자란다 — 무작위 긴 열에서 실제로 이 크기에 닿았다
        let (width, height) = (64, 48);
        let mut encoder = DifferenceEncoder::new(width, height, 1);
        let mut out = Vec::new();
        encoder.encode(&mixed_picture(width, height, 0), &mut out);
        encoder.recent_motion = [Some((0, 1_087_486_487)), Some((0, 0))];
        assert_ne!(encoder.encode(&mixed_picture(width, height, 1), &mut out), EncodedScreenFrame::Unchanged);
    }
}
