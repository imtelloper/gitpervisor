//! 초기화 장의 적응 확률 시작값 — 개발용 장면들의 첫 장에서 센 빈도로 만든, 코드에 박은 고정 표다
//! (JPEG(ISO 10918-1, 1992) 부록 K 의 표준 허프만 표를 견본 그림들의 빈도로 만든 것과 같은 방식).
//!
//! 표 바이트는 층의 적응 비트를 정해진 차례로 하나씩 적는다: 0 = 견본에서 한 번도 쓰이지 않음(반반에서 출발),
//! 1..=255 = "1 일 확률" x 256. 0 이 이어지는 곳은 [0][이어지는 수 - 1] 두 바이트로 줄인다. 표는 이 크레이트의 상수라
//! 바깥 입력이 아니다 — 길이가 층의 적응 비트 수와 맞는지는 시험이 본다.
//!
//! 학습 도구(`training`)는 시험 빌드에만 있다: 부호기를 감싸 적응 비트마다 0 · 1 을 세고, 센 것으로 표 바이트를 만든다.
//! 층마다 자기 적응 비트 표들을 같은 차례로 넘기면 된다(무손실 화소층 · 변환층 공용).

use crate::binary_range_coder::AdaptiveBit;

/// 무손실 화소층과 stc1 · stc2 의 변환층이 시작값을 몇 번 본 것으로 치나.
pub(crate) const TRAINED_OBSERVATIONS: u16 = 2;

/// `bytes` 를 `tables` 에 차례로 채운다. 표가 모자라면 남은 비트는 반반이다. `observations` = 시작값을 몇 번 본 것으로 치나 —
/// 적응 속도 1/(n + 2) 의 n. 작을수록 그 장의 내용으로 빨리 옮겨 간다.
pub(crate) fn load_initial_probabilities(bytes: &[u8], observations: u16, tables: &mut [&mut [AdaptiveBit]]) {
    let mut position = 0;
    let mut untrained_left = 0usize;
    for table in tables.iter_mut() {
        for bit in table.iter_mut() {
            if untrained_left > 0 {
                untrained_left -= 1;
                *bit = AdaptiveBit::EVEN;
                continue;
            }
            match bytes.get(position) {
                None | Some(0) => {
                    untrained_left = bytes.get(position + 1).map_or(usize::MAX, |&n| n as usize);
                    position += 2;
                    *bit = AdaptiveBit::EVEN;
                }
                Some(&probability) => {
                    position += 1;
                    *bit = AdaptiveBit::with_probability((probability as u16) << 8, observations);
                }
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod training {
    use crate::binary_range_coder::{AdaptiveBit, BinaryCoder, RangeEncoder};
    use std::collections::HashMap;

    /// 부호기를 감싸 적응 비트마다(자리로 가린다) 0 · 1 이 몇 번 나왔나 센다. 세는 동안 층의 모델이 옮겨지면 안 된다.
    pub(crate) struct CountingEncoder {
        inner: RangeEncoder,
        counts: HashMap<usize, [u64; 2]>,
    }

    impl CountingEncoder {
        pub(crate) fn new() -> CountingEncoder {
            CountingEncoder { inner: RangeEncoder::new(Vec::new()), counts: HashMap::new() }
        }

        /// 표의 비트마다 (0 의 수, 1 의 수).
        pub(crate) fn counts_of(&self, table: &[AdaptiveBit]) -> Vec<[u64; 2]> {
            table.iter().map(|bit| self.counts.get(&(bit as *const AdaptiveBit as usize)).copied().unwrap_or([0, 0])).collect()
        }
    }

    impl BinaryCoder for CountingEncoder {
        const ENCODES: bool = true;

        fn code(&mut self, probability_of_one: u32, bit: bool) -> bool {
            self.inner.code(probability_of_one, bit)
        }

        fn code_bits(&mut self, value: u32, count: u32) -> u32 {
            self.inner.code_bits(value, count)
        }

        fn code_adaptive(&mut self, model: &mut AdaptiveBit, bit: bool) -> bool {
            self.counts.entry(model as *const AdaptiveBit as usize).or_insert([0, 0])[bit as usize] += 1;
            self.inner.code_adaptive(model, bit)
        }
    }

    /// 센 값(층의 적응 비트 차례대로 이어 붙인 것)으로 표 바이트를 만든다. 확률은 KT 추정 (n1 + 1/2) / (n + 1).
    pub(crate) fn initial_table_bytes(counts: &[[u64; 2]]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut i = 0;
        while i < counts.len() {
            let [zeros, ones] = counts[i];
            if zeros + ones == 0 {
                let run = counts[i..].iter().take(256).take_while(|c| c[0] + c[1] == 0).count();
                out.extend([0, (run - 1) as u8]);
                i += run;
                continue;
            }
            let probability = ((2 * ones + 1) * 256 / (2 * (zeros + ones) + 2)).clamp(1, 255);
            out.push(probability as u8);
            i += 1;
        }
        out
    }

    /// 표 바이트가 적은 적응 비트 수 — 층의 비트 수와 맞는지 견주는 데 쓴다.
    pub(crate) fn table_bit_count(bytes: &[u8]) -> usize {
        let (mut position, mut bits) = (0, 0);
        while position < bytes.len() {
            if bytes[position] == 0 {
                bits += bytes[position + 1] as usize + 1;
                position += 2;
            } else {
                bits += 1;
                position += 1;
            }
        }
        bits
    }

    #[test]
    fn initial_table_bytes_load_back_into_the_same_probabilities() {
        let counts: Vec<[u64; 2]> = (0..1000u64).map(|i| if i % 7 < 3 { [0, 0] } else { [i % 13, i % 5] }).collect();
        let bytes = initial_table_bytes(&counts);
        let (mut first, mut second) = (vec![AdaptiveBit::EVEN; 600], vec![AdaptiveBit::EVEN; 400]);
        super::load_initial_probabilities(&bytes, super::TRAINED_OBSERVATIONS, &mut [&mut first, &mut second]);
        for (i, (bit, count)) in first.iter().chain(&second).zip(&counts).enumerate() {
            let expected = if count[0] + count[1] == 0 { 32768 } else { ((2 * count[1] + 1) * 256 / (2 * (count[0] + count[1]) + 2)).clamp(1, 255) as u32 * 256 };
            assert_eq!(bit.probability_of_one(), expected.clamp(48, 65536 - 48), "bit {i}");
        }
    }
}
