//! pptx 자유형(`a:custGeom`) → SVG path. 설계 「③ PowerPoint 보기」 파싱 규칙의 자유형.
//! 회사 서식의 표지 장식이 자유형이라 빼면 그 위의 흰 로고가 흰 바탕에서 사라진다.

use super::ooxml_package::OoxmlNode;
use super::pptx_theme::round2;

fn num(node: &OoxmlNode, key: &str) -> Option<f64> {
    node.attr(key)?.trim().parse().ok()
}

fn fmt(v: f64) -> String {
    let v = round2(v);
    // -0 을 "-0" 으로 찍지 않게.
    format!("{}", if v == 0.0 { 0.0 } else { v })
}

/// `a:pathLst` 의 path 들을 도형 상자 (0,0)~`box_px` 좌표로 이은 한 문자열. path 에 w · h 가 없으면 `shape_emu`(도형 EMU 크기) 좌표계다.
/// 숫자가 아닌 값(가이드 이름 참조)이 하나라도 있으면 None — 문서를 실패시키지 않고 그 도형만 꼴 없이 둔다.
/// `fill="none"` path(선 전용 보조 경로)는 뺀다 — 단순화.
pub(super) fn custom_geom_path(cust: &OoxmlNode, shape_emu: (f64, f64), box_px: (f64, f64)) -> Option<String> {
    let mut out: Vec<String> = Vec::new();
    for path in cust.child("pathLst")?.children_named("path") {
        if path.attr("fill") == Some("none") {
            continue;
        }
        let dim = |key: &str, default: f64| match path.attr(key) {
            None => Some(default),
            Some(_) => num(path, key),
        };
        let (pw, ph) = (dim("w", shape_emu.0)?, dim("h", shape_emu.1)?);
        let sx = if pw > 0.0 { box_px.0 / pw } else { 0.0 };
        let sy = if ph > 0.0 { box_px.1 / ph } else { 0.0 };
        let xy = |(x, y): (f64, f64)| format!("{},{}", fmt(x * sx), fmt(y * sy));
        let points = |cmd: &OoxmlNode, n: usize| -> Option<Vec<(f64, f64)>> {
            let pts: Vec<(f64, f64)> = cmd.children_named("pt").map(|p| Some((num(p, "x")?, num(p, "y")?))).collect::<Option<_>>()?;
            (pts.len() >= n).then_some(pts)
        };
        let (mut cur, mut start) = ((0.0, 0.0), (0.0, 0.0));
        for cmd in &path.children {
            match cmd.name.as_str() {
                "moveTo" => {
                    cur = points(cmd, 1)?[0];
                    start = cur;
                    out.push(format!("M{}", xy(cur)));
                }
                "lnTo" => {
                    cur = points(cmd, 1)?[0];
                    out.push(format!("L{}", xy(cur)));
                }
                "cubicBezTo" => {
                    let p = points(cmd, 3)?;
                    cur = p[2];
                    out.push(format!("C{} {} {}", xy(p[0]), xy(p[1]), xy(p[2])));
                }
                "quadBezTo" => {
                    let p = points(cmd, 2)?;
                    cur = p[1];
                    out.push(format!("Q{} {}", xy(p[0]), xy(p[1])));
                }
                "arcTo" => {
                    let (wr, hr) = (num(cmd, "wR")?, num(cmd, "hR")?);
                    let mut st = (num(cmd, "stAng")? / 60_000.0).to_radians();
                    let sw = (num(cmd, "swAng")? / 60_000.0).to_radians();
                    // 현재 점이 타원의 stAng 자리다 → 중심을 되짚는다.
                    let center = (cur.0 - wr * st.cos(), cur.1 - hr * st.sin());
                    // 한 바퀴 이상은 SVG 호 하나로 못 그린다(시작 = 끝) — 둘로 쪼갠다.
                    let parts = if sw.abs() >= std::f64::consts::TAU { 2 } else { 1 };
                    let seg = sw / parts as f64;
                    for _ in 0..parts {
                        let end = (center.0 + wr * (st + seg).cos(), center.1 + hr * (st + seg).sin());
                        let large = u8::from(seg.abs() > std::f64::consts::PI);
                        let sweep = u8::from(seg > 0.0);
                        out.push(format!("A{},{} 0 {large} {sweep} {}", fmt(wr * sx), fmt(hr * sy), xy(end)));
                        cur = end;
                        st += seg;
                    }
                }
                "close" => {
                    cur = start;
                    out.push("Z".into());
                }
                _ => {}
            }
        }
    }
    (!out.is_empty()).then(|| out.join(" "))
}

/// 그룹 한 겹(`p:grpSp` 의 xfrm). 자식 좌표 → 부모 좌표: X = tx + x × sx. 회전 · 뒤집기는 부모 좌표의 그룹 중심 (cx, cy) 기준.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct GroupLevel {
    pub sx: f64,
    pub sy: f64,
    pub tx: f64,
    pub ty: f64,
    pub cx: f64,
    pub cy: f64,
    /// 도, 시계 방향
    pub rot: f64,
    pub flip_h: bool,
    pub flip_v: bool,
}

/// 도형 상자(EMU) + 회전(도) · 뒤집기.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(super) struct PlacedBox {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub rot: f64,
    pub flip_h: bool,
    pub flip_v: bool,
}

/// 안쪽 그룹부터 바깥으로(`levels` 는 바깥 → 안 순서): 비율 · 이동 → 그룹 중심 기준 뒤집기 → 회전(OOXML 변환 순서).
/// 자식의 중심을 옮기고 자식 회전에 그룹 각도를 더한다. 뒤집기는 자식 회전의 방향도 뒤집는다.
pub(super) fn place_in_groups(mut b: PlacedBox, levels: &[GroupLevel]) -> PlacedBox {
    for g in levels.iter().rev() {
        let (w, h) = (b.w * g.sx, b.h * g.sy);
        let mut cx = g.tx + (b.x + b.w / 2.0) * g.sx;
        let mut cy = g.ty + (b.y + b.h / 2.0) * g.sy;
        if g.flip_h {
            cx = 2.0 * g.cx - cx;
            b.flip_h = !b.flip_h;
            b.rot = -b.rot;
        }
        if g.flip_v {
            cy = 2.0 * g.cy - cy;
            b.flip_v = !b.flip_v;
            b.rot = -b.rot;
        }
        if g.rot != 0.0 {
            let (sin, cos) = g.rot.to_radians().sin_cos();
            let (dx, dy) = (cx - g.cx, cy - g.cy);
            cx = g.cx + dx * cos - dy * sin;
            cy = g.cy + dx * sin + dy * cos;
            b.rot += g.rot;
        }
        b = PlacedBox { x: cx - w / 2.0, y: cy - h / 2.0, w, h, rot: b.rot.rem_euclid(360.0), ..b };
    }
    b
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::office::ooxml_package::parse_ooxml_tree;

    fn path(xml: &str, shape_emu: (f64, f64), box_px: (f64, f64)) -> Option<String> {
        custom_geom_path(&parse_ooxml_tree(format!("<a:custGeom><a:pathLst>{xml}</a:pathLst></a:custGeom>").as_bytes()).unwrap(), shape_emu, box_px)
    }

    #[test]
    fn pptx_geom_group_rotate_and_flip() {
        let round = |b: PlacedBox| ((b.x * 100.0).round() / 100.0, (b.y * 100.0).round() / 100.0, b.w, b.h, (b.rot * 100.0).round() / 100.0, b.flip_h);
        // 그룹 (100,100)–(300,200), 자식 좌표 = 부모 좌표, 중심 (200,150). 자식은 그룹 안 오른쪽 가운데(중심 (300,150)).
        let level = |rot: f64, flip_h: bool| GroupLevel { sx: 1.0, sy: 1.0, tx: 0.0, ty: 0.0, cx: 200.0, cy: 150.0, rot, flip_h, flip_v: false };
        let child = PlacedBox { x: 260.0, y: 140.0, w: 80.0, h: 20.0, ..Default::default() };
        // 90도 → 자식 중심이 그룹 중심 바로 아래 (200,250) · 자식 rot 90
        assert_eq!(round(place_in_groups(child, &[level(90.0, false)])), (160.0, 240.0, 80.0, 20.0, 90.0, false));
        // 좌우 뒤집기 → 중심 x 가 거울(300 → 100)
        assert_eq!(round(place_in_groups(child, &[level(0.0, true)])), (60.0, 140.0, 80.0, 20.0, 0.0, true));
        // 비율 · 이동만 있는 두 겹(안 → 바깥)
        let outer = GroupLevel { sx: 0.5, sy: 0.5, tx: 100.0, ty: 100.0, cx: 200.0, cy: 150.0, rot: 0.0, flip_h: false, flip_v: false };
        let inner = GroupLevel { sx: 0.5, sy: 0.5, tx: 0.0, ty: 0.0, cx: 100.0, cy: 50.0, rot: 0.0, flip_h: false, flip_v: false };
        let b = PlacedBox { x: 40.0, y: 20.0, w: 80.0, h: 40.0, ..Default::default() };
        assert_eq!(round(place_in_groups(b, &[outer, inner])), (110.0, 105.0, 20.0, 10.0, 0.0, false));
    }

    #[test]
    fn pptx_geom_custom_path_commands() {
        let rect = r#"<a:path w="100" h="50"><a:moveTo><a:pt x="0" y="0"/></a:moveTo><a:lnTo><a:pt x="100" y="0"/></a:lnTo><a:lnTo><a:pt x="100" y="50"/></a:lnTo><a:lnTo><a:pt x="0" y="50"/></a:lnTo><a:close/></a:path>"#;
        assert_eq!(path(rect, (1.0, 1.0), (200.0, 100.0)).as_deref(), Some("M0,0 L200,0 L200,100 L0,100 Z"));
        let cubic = r#"<a:path w="20" h="20"><a:moveTo><a:pt x="0" y="0"/></a:moveTo><a:cubicBezTo><a:pt x="10" y="0"/><a:pt x="20" y="10"/><a:pt x="20" y="20"/></a:cubicBezTo><a:quadBezTo><a:pt x="10" y="20"/><a:pt x="0" y="0"/></a:quadBezTo></a:path>"#;
        assert_eq!(path(cubic, (1.0, 1.0), (40.0, 40.0)).as_deref(), Some("M0,0 C20,0 40,20 40,40 Q20,40 0,0"));
        // 반원: (0,50) 에서 stAng 180° · swAng 180° → 중심 (100,50), 끝 (200,50), large 0 · sweep 1
        let arc = r#"<a:path w="200" h="100"><a:moveTo><a:pt x="0" y="50"/></a:moveTo><a:arcTo wR="100" hR="50" stAng="10800000" swAng="10800000"/></a:path>"#;
        assert_eq!(path(arc, (1.0, 1.0), (200.0, 100.0)).as_deref(), Some("M0,50 A100,50 0 0 1 200,50"));
        // 270° 반시계 → large 1 · sweep 0, 끝 = 중심(100,50) + (100cos(-90°), 50sin(-90°)) = (100,0)
        let big = r#"<a:path w="200" h="100"><a:moveTo><a:pt x="0" y="50"/></a:moveTo><a:arcTo wR="100" hR="50" stAng="10800000" swAng="-16200000"/></a:path>"#;
        assert_eq!(path(big, (1.0, 1.0), (200.0, 100.0)).as_deref(), Some("M0,50 A100,50 0 1 0 100,0"));
        // 한 바퀴는 둘로 쪼갠다
        let full = r#"<a:path w="200" h="100"><a:moveTo><a:pt x="0" y="50"/></a:moveTo><a:arcTo wR="100" hR="50" stAng="10800000" swAng="21600000"/></a:path>"#;
        assert_eq!(path(full, (1.0, 1.0), (200.0, 100.0)).as_deref(), Some("M0,50 A100,50 0 0 1 200,50 A100,50 0 0 1 0,50"));
        // fill="none" path 는 빠지고 나머지 path 는 잇는다 · w · h 가 없으면 도형 EMU 크기 기준
        let two = r#"<a:path fill="none" w="10" h="10"><a:moveTo><a:pt x="0" y="0"/></a:moveTo><a:lnTo><a:pt x="10" y="10"/></a:lnTo></a:path>
            <a:path><a:moveTo><a:pt x="0" y="0"/></a:moveTo><a:lnTo><a:pt x="952500" y="476250"/></a:lnTo></a:path>"#;
        assert_eq!(path(two, (952500.0, 476250.0), (100.0, 50.0)).as_deref(), Some("M0,0 L100,50"));
        // 가이드 이름 참조면 꼴 없이
        let guide = r#"<a:path w="10" h="10"><a:moveTo><a:pt x="0" y="0"/></a:moveTo><a:lnTo><a:pt x="w" y="10"/></a:lnTo></a:path>"#;
        assert_eq!(path(guide, (1.0, 1.0), (10.0, 10.0)), None);
        assert_eq!(path("", (1.0, 1.0), (10.0, 10.0)), None);
    }
}
