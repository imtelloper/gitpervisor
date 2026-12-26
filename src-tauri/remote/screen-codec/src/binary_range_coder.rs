//! 세 층(구조 · 무손실 화소 · 변환)이 같이 쓰는 이진 범위 부호기와 적응 확률.
//!
//! 부호기는 LZMA(I. Pavlov, 1999 공개 소스) 식이다 — 32비트 구간과 캐시 한 바이트로 자리 올림을 미룬다. 확률은 "비트가 1일 확률"을
//! 16비트로 들고, 관측 횟수 n 에 따라 1/(n + 2) 씩 다가간다(Krichevsky · Trofimov 1981 의 추정 (n1 + ½)/(n + 1) 을 한 번 볼 때마다 고쳐 쓴 식이다.
//! n 은 30 에서 멈춘다 — 그 뒤는 1/32 고정 갱신이다).
//! 정수 연산뿐이라 x86_64 · aarch64 · wasm32 에서 비트까지 같다.
//!
//! 시제품에는 층마다 부호기가 하나씩 있었다(11 · 12 · 16비트 확률). 자리 올림은 하나로 합쳤고, 확률은 셋 다 16비트 횟수 적응으로 맞췄다 —
//! 구조층의 고정 1/32 갱신보다 처음 몇 번을 빨리 배우고, 변환층의 12비트보다 정밀하다.

/// 이 횟수부터는 갱신 속도가 더 줄지 않는다(새 내용에 따라가는 빠르기의 하한).
const ADAPTATION_COUNT_LIMIT: u16 = 30;

/// 갱신 속도 1/(n + 2) 를 16비트 고정소수로.
static ADAPTATION_RATE: [u32; ADAPTATION_COUNT_LIMIT as usize + 1] = {
    let mut table = [0u32; ADAPTATION_COUNT_LIMIT as usize + 1];
    let mut n = 0;
    while n < table.len() {
        table[n] = 65536 / (n as u32 + 2);
        n += 1;
    }
    table
};

/// 부호화에 쓰는 확률의 하한 · 상한(16비트). 끝까지 치우친 확률이 한 번 틀렸을 때 치르는 비트를 묶는다.
const CODING_PROBABILITY_MIN: u32 = 48;
const CODING_PROBABILITY_MAX: u32 = 65536 - 48;
pub(crate) const EVEN_PROBABILITY: u32 = 1 << 15;

#[derive(Clone, Copy)]
pub(crate) struct AdaptiveBit {
    probability_of_one: u16,
    observations: u16,
}

impl AdaptiveBit {
    pub(crate) const EVEN: AdaptiveBit = AdaptiveBit { probability_of_one: 32768, observations: 0 };

    /// 학습된 시작값(`initial_probability_table`). `observations` 는 그 값을 몇 번 본 것으로 치나다.
    pub(crate) const fn with_probability(probability_of_one: u16, observations: u16) -> AdaptiveBit {
        let observations = if observations < ADAPTATION_COUNT_LIMIT { observations } else { ADAPTATION_COUNT_LIMIT };
        AdaptiveBit { probability_of_one, observations }
    }

    #[inline(always)]
    pub(crate) fn probability_of_one(&self) -> u32 {
        (self.probability_of_one as u32).clamp(CODING_PROBABILITY_MIN, CODING_PROBABILITY_MAX)
    }

    #[inline(always)]
    pub(crate) fn learn(&mut self, bit: bool) {
        let target = 65535 * bit as i64;
        let distance = target - self.probability_of_one as i64;
        let rate = ADAPTATION_RATE[self.observations as usize] as i64;
        self.probability_of_one = (self.probability_of_one as i64 + ((distance * rate) >> 16)) as u16;
        if self.observations < ADAPTATION_COUNT_LIMIT {
            self.observations += 1;
        }
    }
}

/// 부호기와 복호기가 같은 문법 함수를 돈다: 부호기는 `bit` 를 쓰고 그대로 돌려주고, 복호기는 `bit` 를 무시하고 읽은 값을 돌려준다.
pub(crate) trait BinaryCoder {
    const ENCODES: bool;

    fn code(&mut self, probability_of_one: u32, bit: bool) -> bool;

    /// 고른 확률의 비트 `count` 개(1..=16)를 한 번에: 구간을 2^count 등분해 `value` 번째 칸을 고른다. 복호기는 읽은 값을 돌려준다.
    fn code_bits(&mut self, value: u32, count: u32) -> u32;

    #[inline(always)]
    fn code_adaptive(&mut self, model: &mut AdaptiveBit, bit: bool) -> bool {
        let coded = self.code(model.probability_of_one(), bit);
        model.learn(coded);
        coded
    }

    #[inline(always)]
    fn code_even(&mut self, bit: bool) -> bool {
        self.code(EVEN_PROBABILITY, bit)
    }
}

pub(crate) struct RangeEncoder {
    low: u64,
    range: u32,
    cache: u8,
    pending_bytes: u64,
    out: Vec<u8>,
    first_byte_dropped: bool,
}

impl RangeEncoder {
    /// `out` 은 버퍼를 다시 쓰려고 받는다(내용은 비운다).
    pub(crate) fn new(mut out: Vec<u8>) -> RangeEncoder {
        out.clear();
        RangeEncoder { low: 0, range: u32::MAX, cache: 0, pending_bytes: 1, out, first_byte_dropped: false }
    }

    fn shift_low(&mut self) {
        if self.low < 0xFF00_0000 || self.low > 0xFFFF_FFFF {
            let carry = (self.low >> 32) as u8;
            let mut byte = self.cache;
            loop {
                // 첫 바이트는 구조상 늘 0 이다(첫 자리 올림 전에는 low + range 가 2^32 를 넘지 않는다) — 보내지 않는다
                if self.first_byte_dropped {
                    self.out.push(byte.wrapping_add(carry));
                } else {
                    self.first_byte_dropped = true;
                }
                byte = 0xFF;
                self.pending_bytes -= 1;
                if self.pending_bytes == 0 {
                    break;
                }
            }
            self.cache = (self.low >> 24) as u8;
        }
        self.pending_bytes += 1;
        self.low = (self.low & 0x00FF_FFFF) << 8;
    }

    /// 끝의 0 바이트는 복호기가 "다 읽은 뒤에는 0" 으로 채우므로 잘라낸다.
    pub(crate) fn finish(mut self) -> Vec<u8> {
        for _ in 0..5 {
            self.shift_low();
        }
        while self.out.last() == Some(&0) {
            self.out.pop();
        }
        self.out
    }
}

impl BinaryCoder for RangeEncoder {
    const ENCODES: bool = true;

    #[inline(always)]
    fn code(&mut self, probability_of_one: u32, bit: bool) -> bool {
        let bound = (self.range >> 16) * probability_of_one;
        if bit {
            self.range = bound;
        } else {
            self.low += bound as u64;
            self.range -= bound;
        }
        while self.range < 1 << 24 {
            self.range <<= 8;
            self.shift_low();
        }
        bit
    }

    #[inline(always)]
    fn code_bits(&mut self, value: u32, count: u32) -> u32 {
        debug_assert!((1..=16).contains(&count) && value >> count == 0);
        self.range >>= count;
        self.low += value as u64 * self.range as u64;
        while self.range < 1 << 24 {
            self.range <<= 8;
            self.shift_low();
        }
        value
    }
}

/// 입력 끝 뒤는 0 으로 읽는다 — 부호기가 잘라낸 꼬리다. 끝을 넘겨 읽어도 문법의 반복은 모두 화소 수 · 고정 상한에 묶여 있어 멈춘다.
pub(crate) struct RangeDecoder<'a> {
    bytes: &'a [u8],
    position: usize,
    range: u32,
    code: u32,
}

impl<'a> RangeDecoder<'a> {
    pub(crate) fn new(bytes: &'a [u8]) -> RangeDecoder<'a> {
        let mut decoder = RangeDecoder { bytes, position: 0, range: u32::MAX, code: 0 };
        for _ in 0..4 {
            decoder.code = (decoder.code << 8) | decoder.next_byte() as u32;
        }
        decoder
    }

    /// 구간의 마지막 기호를 푼 뒤에 부른다. 부호기는 끝에 구간 아래 끝(low)을 그대로 내보내고 끝의 0 을 자르므로, 제대로 된 구간이면
    /// 복호기가 읽은 창의 값이 low 와 같아 `code` 가 0 이고, 바이트 수는 읽은 자리(첫 4바이트 + 정규화마다 1)를 넘지 않으며 0 으로 끝나지 않는다.
    /// 셋 중 하나라도 어긋나면 뒤에 덧붙인 바이트다 — 같은 장을 여러 바이트열로 쓸 수 없게 막는다.
    pub(crate) fn has_no_trailing_bytes(&self) -> bool {
        self.code == 0 && self.bytes.len() <= self.position && self.bytes.last() != Some(&0)
    }

    #[inline(always)]
    fn next_byte(&mut self) -> u8 {
        let byte = self.bytes.get(self.position).copied().unwrap_or(0);
        self.position += 1;
        byte
    }
}

impl BinaryCoder for RangeDecoder<'_> {
    const ENCODES: bool = false;

    #[inline(always)]
    fn code(&mut self, probability_of_one: u32, _: bool) -> bool {
        // 갈래 없이: 비트가 반반에 가까운 문맥에서 분기 예측이 빗나가는 값이 해독 시간의 큰 몫이었다
        let bound = (self.range >> 16) * probability_of_one;
        let bit = self.code < bound;
        let zero = (bit as u32).wrapping_sub(1);
        self.code -= bound & zero;
        self.range = (bound & !zero) | ((self.range - bound) & zero);
        while self.range < 1 << 24 {
            self.range <<= 8;
            self.code = (self.code << 8) | self.next_byte() as u32;
        }
        bit
    }

    #[inline(always)]
    fn code_bits(&mut self, _: u32, count: u32) -> u32 {
        // 구간 2^24 이상을 16비트까지 줄이므로 칸 크기는 1 이상이다. 손상된 흐름은 code 가 마지막 칸을 넘을 수 있어 값을 칸 수 안으로 묶는다
        self.range >>= count;
        let value = (self.code / self.range).min((1 << count) - 1);
        self.code -= value * self.range;
        while self.range < 1 << 24 {
            self.range <<= 8;
            self.code = (self.code << 8) | self.next_byte() as u32;
        }
        value
    }
}

/// -log2(p / 65536) 를 1/256 비트 단위로(p 의 위 12비트로 찾는다). 인코더의 비트 추정용이지만 정수로 만들어 어디서나 같다.
static BIT_COST_IN_256THS: [u16; 4096] = {
    let mut table = [0u16; 4096];
    let mut i = 0;
    while i < 4096 {
        let x = (i as u64) * 16 + 8;
        // 고정소수 log2: 정수 부분 + 제곱을 거듭해 소수 8비트
        let integer_part = 63 - x.leading_zeros() as u64;
        let mut y = x << (32 - integer_part);
        let mut fraction = 0u64;
        let mut k = 0;
        while k < 8 {
            y = ((y as u128 * y as u128) >> 32) as u64;
            fraction <<= 1;
            if y >= 1 << 33 {
                y >>= 1;
                fraction |= 1;
            }
            k += 1;
        }
        table[i] = (16 * 256 - (integer_part * 256 + fraction)) as u16;
        i += 1;
    }
    table
};

#[inline(always)]
pub(crate) fn bit_cost_in_256ths(probability_of_one: u32, bit: bool) -> u32 {
    let probability = if bit { probability_of_one } else { 65536 - probability_of_one };
    BIT_COST_IN_256THS[((probability >> 4) as usize).min(4095)] as u32
}

/// 비트만 센다(1/256 비트 단위). 모형은 배우지 않는다.
#[derive(Default)]
pub(crate) struct CostCounter(pub(crate) u32);

impl BinaryCoder for CostCounter {
    const ENCODES: bool = true;

    #[inline(always)]
    fn code(&mut self, probability_of_one: u32, bit: bool) -> bool {
        self.0 += bit_cost_in_256ths(probability_of_one, bit);
        bit
    }

    #[inline(always)]
    fn code_bits(&mut self, value: u32, count: u32) -> u32 {
        self.0 += count << 8;
        value
    }

    #[inline(always)]
    fn code_adaptive(&mut self, model: &mut AdaptiveBit, bit: bool) -> bool {
        self.code(model.probability_of_one(), bit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decoder_reads_back_what_the_encoder_wrote() {
        let mut seed = 0x1234_5678u32;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed
        };
        let bits: Vec<(u32, bool)> = (0..20_000).map(|_| (48 + next() % 65440, next() % 7 == 0)).collect();
        // 다섯째마다 여러 비트 쓰기(1..=16비트, 값은 그 폭 안의 아무것)
        let fields: Vec<(u32, u32)> = (0..20_000u32).map(|i| (i % 16 + 1, next())).map(|(count, v)| (v & ((1 << count) - 1), count)).collect();
        let mut models = [AdaptiveBit::EVEN; 8];
        let mut encoder = RangeEncoder::new(Vec::new());
        for (i, &(probability, bit)) in bits.iter().enumerate() {
            if i % 5 == 4 {
                encoder.code_bits(fields[i].0, fields[i].1);
            } else if i % 3 == 0 {
                encoder.code(probability, bit);
            } else {
                encoder.code_adaptive(&mut models[i % 8], bit);
            }
        }
        let bytes = encoder.finish();
        let mut models = [AdaptiveBit::EVEN; 8];
        let mut decoder = RangeDecoder::new(&bytes);
        for (i, &(probability, bit)) in bits.iter().enumerate() {
            if i % 5 == 4 {
                assert_eq!(decoder.code_bits(0, fields[i].1), fields[i].0, "field {i}");
                continue;
            }
            let read = if i % 3 == 0 { decoder.code(probability, false) } else { decoder.code_adaptive(&mut models[i % 8], false) };
            assert_eq!(read, bit, "bit {i}");
        }
        assert!(decoder.has_no_trailing_bytes());
    }

    #[test]
    fn every_finished_stream_ends_exactly_where_its_decoder_stops() {
        let mut seed = 0x9E37_79B9u32;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed
        };
        // 길이 · 치우침이 다른 흐름 여럿(자리 올림 · 끝의 0 자르기가 다 나오게) — 제대로 된 흐름은 통과하고, 바이트 하나를 덧붙이면 거절한다
        for stream in 0..3000 {
            let length = (next() % 64) as usize * (1 + stream % 5);
            let skew = 1 + next() % 64;
            let symbols: Vec<(u32, bool)> = (0..length).map(|_| (48 + next() % 65440, next() % skew == 0)).collect();
            let mut encoder = RangeEncoder::new(Vec::new());
            for &(probability, bit) in &symbols {
                encoder.code(probability, bit);
            }
            let bytes = encoder.finish();
            let decode = |bytes: &[u8]| {
                let mut decoder = RangeDecoder::new(bytes);
                let same = symbols.iter().all(|&(probability, bit)| decoder.code(probability, false) == bit);
                same && decoder.has_no_trailing_bytes()
            };
            assert!(decode(&bytes), "stream {stream}: {} symbols, {} bytes", symbols.len(), bytes.len());
            for extra in [0x00, 0x01, 0x80, 0xFF, next() as u8] {
                let mut longer = bytes.clone();
                longer.push(extra);
                assert!(!decode(&longer), "stream {stream}: a trailing {extra:#x} was accepted");
            }
        }
    }
}
