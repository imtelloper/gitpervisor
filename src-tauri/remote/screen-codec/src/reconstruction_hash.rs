//! 복원 해시 — 장마다 인코더 캔버스와 디코더 캔버스가 같은지 보는 32비트 값. 어긋남 검사용이고 탐색 · 결정에 쓰지 않는다.
//!
//! 8x8 블록마다 섞은 값 하나를 들고 그 합(2^64 나머지)을 장 끝에 접는다. 한 장에서 캔버스가 바뀌는 곳은 구조층이 "그대로" 가 아닌
//! 블록뿐이라 그 블록만 다시 세면 된다 — 화면 전체를 장마다 훑지 않는다(1080p 한 장 약 1ms).
//! 블록 값은 열마다 한 갈래(32비트 곱 → 아래로 섞기)로 행을 쌓고, 갈래 여덟을 64비트로 차례로 섞은 뒤 블록 자리를 넣는다.
//! 곱만 쓰는 FNV 는 화소 윗비트의 오류가 해시 윗비트에만 남아 0.33% 를 놓쳤다(독립 검증) — 곱 뒤마다 오른쪽 시프트를 xor 해
//! 윗비트를 아래로 내린다. 단계마다 전단사라 화소 하나가 바뀌면 블록 값이 반드시 바뀐다.

use crate::structure_layer::JobRunner;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

const LANE_SEED: u32 = 0x811C_9DC5;
const LANE_MULTIPLIER: u32 = 0x9E37_79B1;
const BLOCK_MULTIPLIER: u64 = 0xBF58_476D_1CE4_E5B9;
const POSITION_MULTIPLIER: u64 = 0x9E37_79B9_7F4A_7C15;
const FOLD_MULTIPLIER: u64 = 0x94D0_49BB_1331_11EB;

/// 블록 하나(8행 x 8화소)의 섞은 값. `index` = 블록 번호(같은 내용이 다른 자리로 옮겨진 오류를 잡는다).
fn block_value(rows: &[[u32; 8]; 8], index: usize) -> u64 {
    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    let lanes = block_lanes_simd128(rows);
    #[cfg(not(all(target_arch = "wasm32", target_feature = "simd128")))]
    let lanes = block_lanes(rows);
    let mut value = (index as u64).wrapping_mul(POSITION_MULTIPLIER);
    for lane in lanes {
        value = (value ^ u64::from(lane)).wrapping_mul(BLOCK_MULTIPLIER);
        value ^= value >> 31;
    }
    value
}

/// 열 갈래 여덟.
#[inline(always)]
fn block_lanes(rows: &[[u32; 8]; 8]) -> [u32; 8] {
    let mut lanes = [LANE_SEED; 8];
    for row in rows {
        for (lane, &pixel) in lanes.iter_mut().zip(row) {
            let mixed = (*lane ^ pixel).wrapping_mul(LANE_MULTIPLIER);
            *lane = mixed ^ (mixed >> 15);
        }
    }
    lanes
}

/// 뷰어(wasm simd128)의 `block_lanes`: 갈래 넷씩 한 벡터로 — 자동 벡터화는 이 곱을 칸마다 따로 했다(글자 화면 디코드의 1/13).
/// 값은 본문과 같다(`block_lanes_self_check`).
#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
#[inline(always)]
fn block_lanes_simd128(rows: &[[u32; 8]; 8]) -> [u32; 8] {
    use core::arch::wasm32::*;
    let multiplier = u32x4_splat(LANE_MULTIPLIER);
    let mut lanes = [u32x4_splat(LANE_SEED); 2];
    for row in rows {
        for (half, lane) in lanes.iter_mut().enumerate() {
            let pixels = &row[half * 4..half * 4 + 4];
            // SAFETY: 위에서 자른 u32 네 칸(16바이트)을 읽는다 — v128_load 는 정렬을 요구하지 않는다
            let pixels = unsafe { v128_load(pixels.as_ptr() as *const v128) };
            let mixed = i32x4_mul(v128_xor(*lane, pixels), multiplier);
            *lane = v128_xor(mixed, u32x4_shr(mixed, 15));
        }
    }
    let [a, b] = lanes;
    [
        u32x4_extract_lane::<0>(a),
        u32x4_extract_lane::<1>(a),
        u32x4_extract_lane::<2>(a),
        u32x4_extract_lane::<3>(a),
        u32x4_extract_lane::<0>(b),
        u32x4_extract_lane::<1>(b),
        u32x4_extract_lane::<2>(b),
        u32x4_extract_lane::<3>(b),
    ]
}

/// `gsc_kernel_self_check`(wasm_abi)의 몫: 손 커널이 본문과 같은가.
#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
pub(crate) fn block_lanes_self_check() -> bool {
    let mut seed = 0x6A09_E667u32;
    (0..512).all(|round| {
        let rows: [[u32; 8]; 8] = std::array::from_fn(|_| {
            std::array::from_fn(|k| {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                match (round + k) % 4 {
                    0 => 0,
                    1 => u32::MAX,
                    _ => seed,
                }
            })
        });
        block_lanes_simd128(&rows) == block_lanes(&rows)
    })
}

fn block_rows(canvas: &[u32], width: usize, blocks_wide: usize, block: usize) -> [[u32; 8]; 8] {
    let (x, y) = (block % blocks_wide * 8, block / blocks_wide * 8);
    std::array::from_fn(|row| canvas[(y + row) * width + x..][..8].try_into().unwrap_or_else(|_| unreachable!("a block row is 8 pixels")))
}

/// 블록 값과 그 합. 인코더 · 디코더가 같은 순서로 같은 블록을 고친다.
pub(crate) struct ReconstructionHash {
    width: usize,
    blocks_wide: usize,
    block_values: Vec<u64>,
    sum: u64,
}

impl ReconstructionHash {
    /// 0 으로 채운 캔버스의 해시로 시작한다(초기화 장 직후의 캔버스).
    pub(crate) fn new(width: usize, height: usize) -> Result<ReconstructionHash, String> {
        let (blocks_wide, blocks) = (width / 8, (width / 8) * (height / 8));
        let mut block_values = crate::try_filled_vec(blocks, 0u64, "reconstruction hash")?;
        let zero_rows = [[0u32; 8]; 8];
        let mut sum = 0u64;
        for (index, value) in block_values.iter_mut().enumerate() {
            *value = block_value(&zero_rows, index);
            sum = sum.wrapping_add(*value);
        }
        Ok(ReconstructionHash { width, blocks_wide, block_values, sum })
    }

    /// `changed`(8x8 블록마다, 행 우선)인 블록의 캔버스 내용이 바뀌었다 — 그 블록만 다시 센다. 블록 줄마다 나눠 해도 합은
    /// 2^64 나머지 덧셈이라 순서와 무관하다(인코더는 스레드들로, 디코더는 차례로).
    pub(crate) fn update(&mut self, canvas: &[u32], changed: &[bool], run_jobs: JobRunner<'_>) {
        let (width, blocks_wide) = (self.width, self.blocks_wide);
        let delta = AtomicU64::new(0);
        let rows: Vec<Mutex<&mut [u64]>> = self.block_values.chunks_mut(blocks_wide).map(Mutex::new).collect();
        run_jobs(rows.len(), &|by| {
            let row_changed = &changed[by * blocks_wide..(by + 1) * blocks_wide];
            if !row_changed.contains(&true) {
                return;
            }
            let mut values = rows[by].lock().unwrap_or_else(|e| e.into_inner());
            let mut row_delta = 0u64;
            for (bx, value) in values.iter_mut().enumerate().filter(|&(bx, _)| row_changed[bx]) {
                let block = by * blocks_wide + bx;
                let new_value = block_value(&block_rows(canvas, width, blocks_wide, block), block);
                row_delta = row_delta.wrapping_add(new_value).wrapping_sub(*value);
                *value = new_value;
            }
            delta.fetch_add(row_delta, Ordering::Relaxed);
        });
        self.sum = self.sum.wrapping_add(delta.into_inner());
    }

    /// 장 끝에 싣는 32비트 값.
    pub(crate) fn value(&self) -> u32 {
        let folded = (self.sum ^ (self.sum >> 29)).wrapping_mul(FOLD_MULTIPLIER);
        (folded >> 32) as u32 ^ folded as u32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn in_order(jobs: usize, work: &(dyn Fn(usize) + Sync)) {
        (0..jobs).for_each(work);
    }

    #[test]
    fn reconstruction_hash_catches_every_single_bit_error_and_matches_a_full_recount() {
        let (width, height) = (64usize, 48usize);
        let all = vec![true; (width / 8) * (height / 8)];
        let mut canvas: Vec<u32> = (0..width * height).map(|i| (i as u32).wrapping_mul(2654435761) & 0x00FF_FFFF).collect();
        let mut hash = ReconstructionHash::new(width, height).unwrap();
        hash.update(&canvas, &all, &in_order);
        let good = hash.value();
        // 검증자가 0.33% 놓친 경우(빨강 최상위 비트 등)를 포함해 모든 자리 · 모든 비트의 오류 하나를 잡는다
        let mut noise = 0x2545_F491_4F6C_DD1Du64;
        for _ in 0..20_000 {
            noise ^= noise << 13;
            noise ^= noise >> 7;
            noise ^= noise << 17;
            let (at, bit) = (noise as usize % canvas.len(), (noise >> 32) as u32 % 24);
            canvas[at] ^= 1 << bit;
            let mut changed = vec![false; all.len()];
            changed[(at / width) / 8 * (width / 8) + (at % width) / 8] = true;
            hash.update(&canvas, &changed, &in_order);
            assert_ne!(hash.value(), good, "pixel {at} bit {bit}");
            canvas[at] ^= 1 << bit;
            hash.update(&canvas, &changed, &in_order);
            assert_eq!(hash.value(), good);
        }
        // 같은 블록 두 개를 맞바꾼 오류도 잡는다(블록 자리를 섞어 넣었다)
        let mut swapped = canvas.clone();
        for row in 0..8 {
            let (a, b) = (row * width, row * width + 8);
            for x in 0..8 {
                swapped.swap(a + x, b + x);
            }
        }
        let mut swapped_hash = ReconstructionHash::new(width, height).unwrap();
        swapped_hash.update(&swapped, &all, &in_order);
        assert_ne!(swapped_hash.value(), good);
    }
}
