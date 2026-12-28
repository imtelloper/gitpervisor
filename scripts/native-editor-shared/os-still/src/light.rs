//! 빛의 양으로 풀어 sRGB 로 옮기기 — 넓은 색(P3 · BT.2020 · 파일이 적은 색도)과 HDR(PQ · HLG · 선형). 식과 상수는 모두 공개 표준의 것이다:
//! IEC 61966-2-1(sRGB), ITU-R BT.2100(PQ · HLG), BT.2408(기준 흰색 203 cd/m²), BT.2390(밝은 쪽을 접는 EETF).

/// 색도 좌표 넷: 빨강 · 초록 · 파랑 · 흰색의 (x, y).
pub(crate) type Chroma = [[f32; 2]; 4];
type Matrix = [[f32; 3]; 3];

const D65: [f32; 2] = [0.3127, 0.3290];
const BT709: Chroma = [[0.64, 0.33], [0.30, 0.60], [0.15, 0.06], D65];
const P3: Chroma = [[0.680, 0.320], [0.265, 0.690], [0.150, 0.060], D65];
const BT2020: Chroma = [[0.708, 0.292], [0.170, 0.797], [0.131, 0.046], D65];
/// 색 대신 CIE XYZ 를 그대로 담았다는 표시. 흰색이 (1/3, 1/3)이라고 적지만 그것에 맞춰 옮기면 색이 틀어진다.
const XYZ: Chroma = [[1.0, 0.0], [0.0, 1.0], [0.0, 0.0], [1.0 / 3.0; 2]];

/// 1.0 = 흰색으로 두는 밝기(cd/m²)와, HDR 그림의 가장 밝은 곳으로 보는 밝기.
pub(crate) const WHITE: f32 = 203.0;
const BRIGHTEST: f32 = 1000.0;

/// 값을 빛의 양으로 푸는 곡선.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Curve {
    /// sRGB 와, 같은 것으로 보는 SDR 곡선들
    Srgb,
    Linear,
    Pq,
    Hlg,
}

impl Curve {
    /// FFmpeg 가 적는 이름에서. 모르는 곡선이면 없다.
    pub(crate) fn named(name: &str) -> Option<Self> {
        Some(match name {
            "" | "bt709" | "smpte170m" | "iec61966-2-1" | "bt470m" | "bt470bg" | "bt2020-10" | "bt2020-12" => Self::Srgb,
            "linear" => Self::Linear,
            "smpte2084" => Self::Pq,
            "arib-std-b67" => Self::Hlg,
            _ => return None,
        })
    }

    /// 0 ~ 1 의 값 하나를 빛의 양으로(1.0 = 흰색). HLG 는 여기까지가 장면의 빛이고, 화면의 빛은 [`hlg_screen`] 이 낸다.
    fn light(self, v: f32) -> f32 {
        match self {
            Self::Linear => v,
            Self::Srgb if v <= 0.04045 => v / 12.92,
            Self::Srgb => ((v + 0.055) / 1.055).powf(2.4),
            Self::Pq => pq_light(v) / WHITE,
            Self::Hlg if v <= 0.5 => v * v / 3.0,
            Self::Hlg => (((v - HLG_C) / HLG_A).exp() + HLG_B) / 12.0,
        }
    }
}

const PQ_M: [f32; 2] = [2610.0 / 16384.0, 2523.0 / 4096.0 * 128.0];
const PQ_C: [f32; 3] = [3424.0 / 4096.0, 2413.0 / 4096.0 * 32.0, 2392.0 / 4096.0 * 32.0];
const HLG_A: f32 = 0.178_832_77;
const HLG_B: f32 = 1.0 - 4.0 * HLG_A;
const HLG_C: f32 = 0.559_910_7;

/// PQ 값 → cd/m²
fn pq_light(v: f32) -> f32 {
    let v = v.powf(1.0 / PQ_M[1]);
    10_000.0 * ((v - PQ_C[0]).max(0.0) / (PQ_C[1] - PQ_C[2] * v)).powf(1.0 / PQ_M[0])
}

/// cd/m² → PQ 값
fn pq(light: f32) -> f32 {
    let v = (light / 10_000.0).max(0.0).powf(PQ_M[0]);
    ((PQ_C[0] + PQ_C[1] * v) / (1.0 + PQ_C[2] * v)).powf(PQ_M[1])
}

/// HLG 의 장면 빛 → 1000 cd/m² 화면의 빛(1.0 = 흰색).
fn hlg_screen(scene: [f32; 3]) -> [f32; 3] {
    let luminance = 0.2627 * scene[0] + 0.678 * scene[1] + 0.0593 * scene[2];
    scene.map(|c| c * luminance.max(0.0).powf(0.2) * BRIGHTEST / WHITE)
}

/// 가장 밝은 곳이 `peak`(1.0 = 흰색)인 그림을 1.0 안으로 접는 배율 — 빛의 양(제곱근으로 나눈 칸)마다. 흰색보다 밝은 곳이 없으면 접지 않는다.
struct Fold {
    peak: f32,
    scale: Vec<f32>,
}

impl Fold {
    fn new(peak: f32) -> Option<Self> {
        let peak = peak.min(BRIGHTEST / WHITE);
        if peak <= 1.0 {
            return None;
        }
        let top = pq(peak * WHITE);
        let most = pq(WHITE) / top;
        let knee = 1.5 * most - 0.5;
        let fold = |light: f32| {
            let v = pq(light * WHITE) / top;
            if v <= knee {
                return light;
            }
            let t = (v - knee) / (1.0 - knee);
            let (t2, t3) = (t * t, t * t * t);
            let v = (2.0 * t3 - 3.0 * t2 + 1.0) * knee + (t3 - 2.0 * t2 + t) * (1.0 - knee) + (3.0 * t2 - 2.0 * t3) * most;
            pq_light(v * top) / WHITE
        };
        let scale = (0..=STEPS)
            .map(|i| i as f32 / STEPS as f32)
            .map(|root| if root == 0.0 { 1.0 } else { fold(root * root * peak) / (root * root * peak) })
            .collect();
        Some(Self { peak, scale })
    }

    /// 색조가 틀어지지 않게 셋을 같은 배율로 줄인다.
    fn apply(&self, light: [f32; 3]) -> [f32; 3] {
        let brightest = light[0].max(light[1]).max(light[2]);
        if brightest <= 0.0 {
            return light;
        }
        // 흰색 다섯 배(1000 cd/m²)보다 밝은 곳은 흰색이 된다.
        let scale = if brightest < self.peak { read(&self.scale, (brightest / self.peak).sqrt()) } else { self.scale[STEPS] * self.peak / brightest };
        light.map(|c| c * scale)
    }
}

const STEPS: usize = 4096;

/// 같은 간격으로 잰 표에서 `at`(0 ~ 1)의 값.
fn read(table: &[f32], at: f32) -> f32 {
    let at = at * (table.len() - 1) as f32;
    let left = (at as usize).min(table.len() - 2);
    table[left] + (table[left + 1] - table[left]) * (at - left as f32)
}

/// 빛의 양을 sRGB 값으로 옮기는 셈. 그림 하나에 하나씩 만든다.
struct ToSrgb {
    matrix: Option<Matrix>,
    fold: Option<Fold>,
    /// sRGB 곡선 — 어두운 쪽이 촘촘하게 빛의 양의 제곱근으로 나눴다.
    value: Vec<f32>,
}

impl ToSrgb {
    /// `brightest`: 그림에서 가장 밝은 값(1.0 = 흰색).
    fn new(from: &Chroma, brightest: f32) -> Self {
        let value = |light: f32| if light <= 0.003_130_8 { light * 12.92 } else { 1.055 * light.powf(1.0 / 2.4) - 0.055 };
        let value = (0..=STEPS).map(|i| value((i as f32 / STEPS as f32).powi(2))).collect();
        // 파일이 적은 색도가 삼원색을 이루지 않으면(모두 0 등) 셈할 수 없다. 적지 않은 것으로 본다.
        let matrix = (*from != BT709).then(|| to_bt709(from)).filter(|matrix| matrix.iter().flatten().all(|v| v.is_finite()));
        Self { matrix, fold: Fold::new(brightest), value }
    }

    /// sRGB 가 담지 못하는 색은 가장 가까운 끝 색이 된다.
    fn pixel(&self, light: [f32; 3]) -> [f32; 3] {
        let light = self.fold.as_ref().map_or(light, |fold| fold.apply(light));
        let light = self.matrix.as_ref().map_or(light, |matrix| times(matrix, light));
        light.map(|c| read(&self.value, c.max(0.0).min(1.0).sqrt()))
    }
}

/// 빛의 양(1.0 = 흰색)을 실수로 담은, 알파를 곱하지 않은 RGBA 를 16비트 sRGB 로 옮긴다.
pub(crate) fn from_light(pixels: impl Iterator<Item = [f32; 4]> + Clone, from: &Chroma) -> Vec<u16> {
    // 셀 수 없는 값은 0, 끝없는 값은 16비트 실수가 담는 가장 큰 값
    let pixels = pixels.map(|pixel| pixel.map(|v| if v.is_nan() { 0.0 } else { v.clamp(-65504.0, 65504.0) }));
    // 거의 다 비치는 곳의 터무니없이 밝은 색은 세지 않는다.
    let brightest = pixels.clone().map(|[r, g, b, alpha]| r.max(g).max(b) * alpha).fold(0.0, f32::max);
    let to = ToSrgb::new(from, brightest);
    pixels
        .flat_map(|[r, g, b, alpha]| {
            let [r, g, b] = to.pixel([r, g, b]);
            [r, g, b, alpha].map(|v| (v * 65535.0).round() as u16)
        })
        .collect()
}

/// IEEE 754 의 16비트 실수
pub(crate) fn half(bits: u16) -> f32 {
    let (exponent, fraction) = (i32::from(bits >> 10 & 31), f32::from(bits & 1023));
    let size = match exponent {
        0 => fraction / 16_777_216.0,
        31 if fraction == 0.0 => f32::INFINITY,
        31 => f32::NAN,
        _ => (1.0 + fraction / 1024.0) * 2f32.powi(exponent - 15),
    };
    if bits >> 15 == 0 { size } else { -size }
}

/// FFmpeg 가 적는 삼원색 이름에서. 적지 않았거나 BT.709 와 거의 같은 것은 BT.709 로 본다.
pub(crate) fn chroma(name: &str) -> Chroma {
    match name {
        "smpte432" => P3,
        "bt2020" => BT2020,
        _ => BT709,
    }
}

/// `curve` · `from` 으로 담긴 RGBA 를 sRGB 로 옮긴다. `most` 는 칸 하나의 가장 큰 값이다.
pub(crate) fn to_srgb<T: Copy + Into<u32> + TryFrom<u32>>(rgba: &mut [T], most: u32, curve: Curve, from: &Chroma) {
    if curve == Curve::Srgb && *from == BT709 {
        return;
    }
    let lights: Vec<f32> = (0..=most).map(|v| curve.light(v as f32 / most as f32)).collect();
    let light = |pixel: &[T]| {
        let light = [0, 1, 2].map(|c| lights[pixel[c].into() as usize]);
        if curve == Curve::Hlg { hlg_screen(light) } else { light }
    };
    let brightest = if matches!(curve, Curve::Pq | Curve::Hlg) { rgba.chunks_exact(4).flat_map(light).fold(0.0, f32::max) } else { 1.0 };
    let to = ToSrgb::new(from, brightest);
    for pixel in rgba.chunks_exact_mut(4) {
        for (c, v) in to.pixel(light(pixel)).into_iter().enumerate() {
            if let Ok(v) = T::try_from((v * most as f32).round() as u32) {
                pixel[c] = v;
            }
        }
    }
}

fn times(m: &Matrix, v: [f32; 3]) -> [f32; 3] {
    [0, 1, 2].map(|r| m[r][0] * v[0] + m[r][1] * v[1] + m[r][2] * v[2])
}

fn product(a: &Matrix, b: &Matrix) -> Matrix {
    let column = |c: usize| times(a, [b[0][c], b[1][c], b[2][c]]);
    let [x, y, z] = [column(0), column(1), column(2)];
    [0, 1, 2].map(|r| [x[r], y[r], z[r]])
}

fn inverse(m: &Matrix) -> Matrix {
    let minor = |r: usize, c: usize| {
        let at = |i: usize, j: usize| m[(r + i) % 3][(c + j) % 3];
        at(1, 1) * at(2, 2) - at(1, 2) * at(2, 1)
    };
    let size = (0..3).map(|c| m[0][c] * minor(0, c)).sum::<f32>();
    [0, 1, 2].map(|r| [0, 1, 2].map(|c| minor(c, r) / size))
}

/// 색도 (x, y)의 XYZ(밝기 1).
fn xyz([x, y]: [f32; 2]) -> [f32; 3] {
    [x / y, 1.0, (1.0 - x - y) / y]
}

/// 삼원색의 빛 → XYZ
fn to_xyz(from: &Chroma) -> Matrix {
    let [r, g, b] = [from[0], from[1], from[2]].map(|[x, y]| [x, y, 1.0 - x - y]);
    let columns = [0, 1, 2].map(|i| [r[i], g[i], b[i]]);
    let amounts = times(&inverse(&columns), xyz(from[3]));
    columns.map(|row| [row[0] * amounts[0], row[1] * amounts[1], row[2] * amounts[2]])
}

/// 삼원색의 빛 → BT.709(sRGB)의 빛. 흰색이 다르면 흰색이 흰색으로 보이게 옮긴다(Bradford).
fn to_bt709(from: &Chroma) -> Matrix {
    const EYE: Matrix = [[0.8951, 0.2664, -0.1614], [-0.7502, 1.7135, 0.0367], [0.0389, -0.0685, 1.0296]];
    let mut to = to_xyz(from);
    if from[3] != D65 && *from != XYZ {
        let (had, wanted) = (times(&EYE, xyz(from[3])), times(&EYE, xyz(D65)));
        let scale = [0, 1, 2].map(|r| [0, 1, 2].map(|c| if r == c { wanted[r] / had[r] } else { 0.0 }));
        to = product(&product(&inverse(&EYE), &product(&scale, &EYE)), &to);
    }
    product(&inverse(&to_xyz(&BT709)), &to)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(got: [f32; 3], want: [f32; 3], by: f32) -> bool {
        got.iter().zip(want).all(|(g, w)| (g - w).abs() <= by)
    }

    #[test]
    fn the_curves_meet_the_values_the_standards_give() {
        // BT.2408 표: 기준 흰색은 PQ 58%, HLG 75%. 1000 cd/m² 는 PQ 75%, HLG 100%.
        assert!((Curve::Pq.light(0.5807) - 1.0).abs() < 0.01 && (pq(1000.0) - 0.7518).abs() < 0.001 && (pq_light(pq(203.0)) - 203.0).abs() < 0.5);
        let hlg = |v: f32| hlg_screen([Curve::Hlg.light(v); 3]);
        assert!(
            close(hlg(0.75), [1.0; 3], 0.01) && close(hlg(1.0), [BRIGHTEST / WHITE; 3], 0.01) && close(hlg(0.0), [0.0; 3], 0.0),
            "{:?}",
            hlg(0.75)
        );
        assert!((Curve::Hlg.light(0.5) - 1.0 / 12.0).abs() < 1e-6 && (Curve::Srgb.light(1.0) - 1.0).abs() < 1e-6);
        for (name, curve) in [("smpte2084", Some(Curve::Pq)), ("", Some(Curve::Srgb)), ("log316", None), ("mastering display metadata", None)] {
            assert_eq!(Curve::named(name), curve, "{name}");
        }
    }

    #[test]
    fn colours_keep_their_place_between_primaries() {
        // P3 로 적은 sRGB 의 빨강 · 초록(sRGB 표준의 원색을 색도 좌표에서 셈한 값), 회색은 어느 쪽에서나 회색이다.
        let to = |from: &Chroma, light| times(&to_bt709(from), light);
        assert!(close(to(&P3, [0.8225, 0.0332, 0.0171]), [1.0, 0.0, 0.0], 0.002) && close(to(&P3, [0.1774, 0.9669, 0.0724]), [0.0, 1.0, 0.0], 0.002));
        assert!(close(to(&BT2020, [0.6274, 0.0691, 0.0164]), [1.0, 0.0, 0.0], 0.002));
        let aces: Chroma = [[0.7347, 0.2653], [0.0, 1.0], [0.0001, -0.077], [0.32168, 0.33767]];
        for from in [&P3, &BT2020, &BT709, &aces] {
            assert!(close(to(from, [0.5; 3]), [0.5; 3], 0.002), "{from:?}: {:?}", to(from, [0.5; 3]));
        }
        assert!(close(to(&XYZ, xyz(D65)), [1.0; 3], 0.002));
        // 셈할 수 없는 색도는 적지 않은 것과 같다. 그림이 검게 나오지 않는다.
        for odd in [[[0.0; 2]; 4], [[0.3; 2]; 4], [[f32::NAN; 2]; 4]] {
            assert_eq!(from_light([[0.5, 0.2, 0.1, 1.0]].into_iter(), &odd), from_light([[0.5, 0.2, 0.1, 1.0]].into_iter(), &BT709), "{odd:?}");
        }
    }

    #[test]
    fn a_picture_brighter_than_white_is_folded_and_any_other_is_not() {
        let grey = |to: &ToSrgb, light: f32| to.pixel([light; 3])[0];
        let plain = ToSrgb::new(&BT709, 1.0);
        for light in [0.0f32, 0.001, 0.0031, 0.18, 0.5, 1.0] {
            let want = if light <= 0.003_130_8 { light * 12.92 } else { 1.055 * light.powf(1.0 / 2.4) - 0.055 };
            assert!((grey(&plain, light) - want).abs() < 1.0 / 65535.0, "{light}");
        }
        assert!(close(plain.pixel([2.0, f32::NAN, -1.0]), [1.0, 0.0, 0.0], 1e-6));
        // 가장 밝은 곳이 흰색 끝이 되고, 어두운 곳은 그대로이며, 밝을수록 밝다.
        let hdr = ToSrgb::new(&BT709, 50.0);
        assert!((grey(&hdr, BRIGHTEST / WHITE) - 1.0).abs() < 0.001 && grey(&hdr, 50.0) > 0.999);
        assert!((grey(&hdr, 0.18) - grey(&plain, 0.18)).abs() < 0.001, "{} {}", grey(&hdr, 0.18), grey(&plain, 0.18));
        let ramp: Vec<f32> = (1..500).map(|i| grey(&hdr, i as f32 / 100.0)).collect();
        assert!(ramp.windows(2).all(|two| two[1] > two[0] - 1e-6) && ramp[99] > 0.8 && ramp[99] < 0.97, "{}", ramp[99]);
        // 색조는 그대로다: 셋의 비가 남는다.
        let folded = Fold::new(4.0).expect("a fold").apply([4.0, 2.0, 1.0]);
        assert!(close(folded, [1.0, 0.5, 0.25], 0.002), "{folded:?}");
    }

    #[test]
    fn light_in_half_floats_comes_out_as_srgb_whatever_is_in_it() {
        for (bits, value) in [(0x3c00, 1.0), (0xc000, -2.0), (0x3555, 0.33325195), (0x0001, 5.9604645e-8), (0x7bff, 65504.0), (0x7c00, f32::INFINITY)]
        {
            assert_eq!(half(bits), value);
        }
        assert!(half(0x7e00).is_nan());
        // 거의 비치는 곳의 밝은 색은 다른 곳을 어둡게 하지 않고, 끝없는 값은 흰색, 셀 수 없는 값은 검정이 된다.
        let pixels = [[1.0, 0.0, 0.18, 1.0], [900.0, 0.0, 0.0, 0.001], [f32::NAN, -1.0, 0.0, 0.0]];
        assert_eq!(from_light(pixels.into_iter(), &BT709), [65535, 0, 30235, 65535, 65535, 0, 0, 66, 0, 0, 0, 0]);
        let endless = from_light([[f32::INFINITY, 0.0, 0.0, 1.0], [1.0; 4]].into_iter(), &BT709);
        assert!(endless[0] == 65535 && (50_000..64_000).contains(&endless[4]), "{endless:?}");
    }

    #[test]
    fn values_come_out_as_srgb_and_transparency_stays() {
        // P3 로 적은 sRGB 의 빨강 · 초록, 회색, sRGB 밖의 초록
        for (from, to) in [
            ([234u8, 51, 35, 7], [255, 0, 0, 7]),
            ([117, 251, 76, 255], [0, 255, 0, 255]),
            ([90, 90, 90, 0], [90, 90, 90, 0]),
            ([0, 255, 0, 255], [0, 255, 0, 255]),
        ] {
            let mut pixel = from;
            to_srgb(&mut pixel, 255, Curve::Srgb, &P3);
            assert!(pixel.iter().zip(to).all(|(got, want)| got.abs_diff(want) <= 4), "{from:?}: {pixel:?}");
            let mut kept = from;
            to_srgb(&mut kept, 255, Curve::Srgb, &BT709);
            assert_eq!(kept, from);
        }
        // 흰색(203 cd/m²)까지만 있는 PQ 그림은 흰색이 흰색으로, 18% 회색이 그 회색으로 남는다.
        let code = |light: f32| (pq(light * WHITE) * 65535.0).round() as u16;
        let mut pixels = [code(1.0), code(1.0), code(1.0), 9, code(0.18), code(0.18), code(0.18), 65535];
        to_srgb(&mut pixels, 65535, Curve::Pq, &BT2020);
        let want = [65535u16, 65535, 65535, 9, 30266, 30266, 30266, 65535];
        assert!(pixels.iter().zip(want).all(|(got, want)| got.abs_diff(want) < 160), "{pixels:?}");
    }
}
