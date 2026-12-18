//! 바뀐 8x8 블록 → 뷰어가 텍스처에 올릴 사각형.

use crate::ScreenStreamSize;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScreenRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// 이보다 많이 쪼개지면 감싸는 사각형 하나로 낸다 — 사각형마다 텍스처 올리기 호출이 하나씩이다.
pub(crate) const CHANGED_RECTS_MAX: usize = 64;

/// 블록 행마다 이어진 바뀐 블록을 한 줄로 묶고, 바로 위 행의 같은 폭 사각형에 이어 붙인다.
pub(crate) fn merge_changed_blocks(changed: &[bool], block: usize, blocks_wide: usize, size: ScreenStreamSize, out: &mut Vec<ScreenRect>) {
    out.clear();
    let (width, height) = (size.width as usize, size.height as usize);
    // 앞 행의 사각형들 — out 안의 번호
    let mut open: Vec<usize> = Vec::new();
    let mut bounds: Option<(usize, usize, usize, usize)> = None;
    for (row, blocks) in changed.chunks_exact(blocks_wide).enumerate() {
        let top = row * block;
        let mut next_open = Vec::new();
        let mut column = 0;
        while column < blocks_wide {
            if !blocks[column] {
                column += 1;
                continue;
            }
            let start = column;
            while column < blocks_wide && blocks[column] {
                column += 1;
            }
            let (left, right, bottom) = (start * block, (column * block).min(width), (top + block).min(height));
            if left >= right || top >= bottom {
                continue;
            }
            bounds = Some(bounds.map_or((left, top, right, bottom), |(l, t, r, b)| (l.min(left), t.min(top), r.max(right), b.max(bottom))));
            let above = open.iter().copied().find(|&index| {
                let rect: &ScreenRect = &out[index];
                rect.x as usize == left && rect.width as usize == right - left
            });
            match above {
                Some(index) => {
                    out[index].height = (bottom - out[index].y as usize) as u32;
                    next_open.push(index);
                }
                None => {
                    next_open.push(out.len());
                    out.push(ScreenRect { x: left as u32, y: top as u32, width: (right - left) as u32, height: (bottom - top) as u32 });
                }
            }
        }
        open = next_open;
    }
    if out.len() > CHANGED_RECTS_MAX {
        if let Some((left, top, right, bottom)) = bounds {
            *out = vec![ScreenRect { x: left as u32, y: top as u32, width: (right - left) as u32, height: (bottom - top) as u32 }];
        }
    }
}
