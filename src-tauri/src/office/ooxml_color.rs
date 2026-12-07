//! OOXML 색 계산 공용 부품 — xlsx 의 tint 와 pptx 의 lumMod · lumOff 가 같은 HSL 변환을 쓴다.

/// "RRGGBB" 또는 "AARRGGBB" → (r, g, b). 알파는 버린다(셀 색에 반투명이 없다).
pub(super) fn hex_rgb(hex: &str) -> Option<(u8, u8, u8)> {
    let hex = if hex.len() == 8 { &hex[2..] } else { hex };
    if hex.len() != 6 {
        return None;
    }
    let ch = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok();
    Some((ch(0)?, ch(2)?, ch(4)?))
}

/// 0~1 의 (r, g, b) → (h 0~1, s, l).
pub(super) fn rgb_to_hsl(r: f64, g: f64, b: f64) -> (f64, f64, f64) {
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let l = (max + min) / 2.0;
    if max == min {
        return (0.0, 0.0, l);
    }
    let d = max - min;
    let s = if l > 0.5 { d / (2.0 - max - min) } else { d / (max + min) };
    let h = if max == r {
        (g - b) / d + if g < b { 6.0 } else { 0.0 }
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    (h / 6.0, s, l)
}

/// (h, s, l) → 0~1 의 (r, g, b). l 은 0~1 로 자른다.
pub(super) fn hsl_to_rgb(h: f64, s: f64, l: f64) -> (f64, f64, f64) {
    let l = l.clamp(0.0, 1.0);
    if s == 0.0 {
        return (l, l, l);
    }
    let q = if l < 0.5 { l * (1.0 + s) } else { l + s - l * s };
    let p = 2.0 * l - q;
    let hue = |t: f64| {
        let t = t.rem_euclid(1.0);
        if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        }
    };
    (hue(h + 1.0 / 3.0), hue(h), hue(h - 1.0 / 3.0))
}

pub(super) fn unit_to_byte(v: f64) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// HLS 밝기에 tint 를 건다: tint<0 → L*(1+tint), tint>0 → L*(1-tint)+tint.
pub(super) fn apply_tint((r, g, b): (u8, u8, u8), tint: f64) -> (u8, u8, u8) {
    if tint == 0.0 {
        return (r, g, b);
    }
    let (h, s, l) = rgb_to_hsl(r as f64 / 255.0, g as f64 / 255.0, b as f64 / 255.0);
    let l = if tint < 0.0 { l * (1.0 + tint) } else { l * (1.0 - tint) + tint };
    let (r, g, b) = hsl_to_rgb(h, s, l);
    (unit_to_byte(r), unit_to_byte(g), unit_to_byte(b))
}
