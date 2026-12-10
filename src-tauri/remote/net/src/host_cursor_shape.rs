//! 캡쳐 자식이 FLV 에 끼운 커서 모양 → 제어 스트림의 `CursorShape`(input-1 1단계, 설계서 §8 M). 세션 루프와 떼어 둔 순수 판단이다:
//! 초당 상한 · 최신 것만 · id 캐시.

use std::hash::{Hash, Hasher};

use gpv_remote_core::flv::FlvCursorShape;
use gpv_remote_core::wire::{HostToViewerMessage, RemoteCursorImage};

/// 초당 10건 — 모양은 사람이 보는 것이라 그보다 빠를 까닭이 없고, 커서를 빠르게 바꾸는 앱이 제어 스트림을 채우지 않게.
pub const HOST_CURSOR_SHAPE_MIN_INTERVAL_MS: u64 = 100;
/// 이 세션에서 픽셀을 이미 보낸 id 의 수. 넘치면 전부 잊고 다시 보낸다 — 뷰어 창의 캐시(64개, 오래 안 쓴 것부터 버림)가 이 안의
/// id 를 늘 쥐고 있게 같은 수로 둔다.
pub const HOST_CURSOR_SHAPE_IDS_REMEMBERED: usize = 64;

/// 모양의 내용 해시(하위 32비트) — 뷰어가 이것으로 캐시한다. JS 숫자로 정확히 읽히게 u32 다.
pub fn host_cursor_shape_id(shape: &FlvCursorShape) -> u32 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    shape.hash(&mut hasher);
    hasher.finish() as u32
}

#[derive(Default)]
pub struct HostCursorShapeGate {
    /// 아직 보내지 않은 가장 새 모양 — 밀린 것은 버린다.
    pending: Option<FlvCursorShape>,
    last_sent_ms: Option<u64>,
    /// 뷰어가 지금 보이는 모양 — 같은 모양이 다시 오면(새 실행의 첫 모양) 보내지 않는다.
    last_sent_id: Option<u32>,
    sent_ids: Vec<u32>,
}

impl HostCursorShapeGate {
    /// 틀린 모양(크기 · 핫스팟 · 길이)과 보이는 픽셀이 없는 모양은 받지 않는다 — 후자로 바꾸면 뷰어 포인터가 사라져 조작할 수 없다.
    /// 숨음 표지(§10-P)는 받는다 — 뷰어가 포인터를 지우지 않고 작은 점으로 바꾼다.
    pub fn offer(&mut self, shape: FlvCursorShape) {
        if (shape.fits() && !shape.is_invisible()) || shape.is_hidden() {
            self.pending = Some(shape);
        }
    }

    /// 보기 전용으로 낮췄다 — 밀려 있던 모양도 보내지 않는다.
    pub fn forget_pending(&mut self) {
        self.pending = None;
    }

    /// 밀린 모양이 있으면 보낼 수 있을 때까지 남은 ms(0 = 지금).
    pub fn wait_ms(&self, now_ms: u64) -> Option<u64> {
        self.pending.as_ref()?;
        Some(self.last_sent_ms.map_or(0, |last| (last + HOST_CURSOR_SHAPE_MIN_INTERVAL_MS).saturating_sub(now_ms)))
    }

    /// 지금 보낼 메시지. 픽셀은 이 세션에서 그 id 를 처음 보낼 때만 싣는다.
    pub fn take_due(&mut self, now_ms: u64) -> Option<HostToViewerMessage> {
        if self.wait_ms(now_ms)? > 0 {
            return None;
        }
        let shape = self.pending.take()?;
        let id = host_cursor_shape_id(&shape);
        if self.last_sent_id == Some(id) {
            return None;
        }
        // 숨음은 픽셀 없이 간다. 그 id 가 "지금 보이는 모양"이 되므로 숨기 전과 같은 모양이 다시 와도 보낸다
        let hidden = shape.is_hidden();
        let image = if hidden || self.sent_ids.contains(&id) {
            None
        } else {
            // `offer` 가 크기를 봤으므로 여기서 None 이 나올 일은 없다 — 나오면 보내지 않는다
            let image = RemoteCursorImage::from_rgba(shape.width.into(), shape.height.into(), shape.hot_x.into(), shape.hot_y.into(), &shape.rgba)?;
            if self.sent_ids.len() >= HOST_CURSOR_SHAPE_IDS_REMEMBERED {
                self.sent_ids.clear();
            }
            self.sent_ids.push(id);
            Some(image)
        };
        self.last_sent_ms = Some(now_ms);
        self.last_sent_id = Some(id);
        Some(HostToViewerMessage::CursorShape { id, image, hidden })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shape(seed: u8) -> FlvCursorShape {
        FlvCursorShape { width: 2, height: 1, hot_x: 0, hot_y: 0, rgba: vec![seed, 0, 0, 255, 0, 0, 0, 0] }
    }

    fn sent(message: Option<HostToViewerMessage>) -> Option<(u32, bool)> {
        match message? {
            HostToViewerMessage::CursorShape { id, image, .. } => Some((id, image.is_some())),
            other => panic!("not a cursor shape: {other:?}"),
        }
    }

    #[test]
    fn at_most_ten_a_second_and_only_the_latest_of_a_burst_goes_out() {
        let mut gate = HostCursorShapeGate::default();
        assert_eq!(gate.wait_ms(0), None);
        gate.offer(shape(1));
        assert_eq!(gate.wait_ms(1_000), Some(0));
        assert_eq!(sent(gate.take_due(1_000)), Some((host_cursor_shape_id(&shape(1)), true)));
        // 100ms 안에 셋이 온다 — 마지막 것 하나만, 간격이 찬 뒤에 간다
        gate.offer(shape(2));
        gate.offer(shape(3));
        gate.offer(shape(4));
        assert_eq!(gate.wait_ms(1_040), Some(60));
        assert_eq!(gate.take_due(1_099), None);
        assert_eq!(sent(gate.take_due(1_100)), Some((host_cursor_shape_id(&shape(4)), true)));
        assert_eq!(gate.wait_ms(1_100), None);
        assert_eq!(gate.take_due(5_000), None);
    }

    #[test]
    fn a_shape_already_sent_goes_as_its_id_and_the_same_shape_again_is_not_sent() {
        let mut gate = HostCursorShapeGate::default();
        let mut now = 0;
        let mut send = |gate: &mut HostCursorShapeGate, seed: u8| {
            now += HOST_CURSOR_SHAPE_MIN_INTERVAL_MS;
            gate.offer(shape(seed));
            sent(gate.take_due(now))
        };
        assert!(send(&mut gate, 1).is_some_and(|(_, image)| image));
        // 새 실행이 첫 프레임 앞에 지금 모양을 다시 쓴다 — 뷰어가 이미 그 모양이다
        assert_eq!(send(&mut gate, 1), None);
        assert!(send(&mut gate, 2).is_some_and(|(_, image)| image));
        assert_eq!(send(&mut gate, 1), Some((host_cursor_shape_id(&shape(1)), false)), "the viewer cached it");
    }

    #[test]
    fn a_hidden_cursor_goes_without_pixels_and_the_shape_after_it_goes_again() {
        let mut gate = HostCursorShapeGate::default();
        let mut now = 0;
        let mut send = |gate: &mut HostCursorShapeGate, shape: FlvCursorShape| {
            now += HOST_CURSOR_SHAPE_MIN_INTERVAL_MS;
            gate.offer(shape);
            gate.take_due(now)
        };
        assert!(send(&mut gate, shape(1)).is_some());
        let hidden_id = host_cursor_shape_id(&FlvCursorShape::hidden());
        assert_eq!(send(&mut gate, FlvCursorShape::hidden()), Some(HostToViewerMessage::CursorShape { id: hidden_id, image: None, hidden: true }));
        assert_eq!(send(&mut gate, FlvCursorShape::hidden()), None, "already hidden");
        // 숨기 전과 같은 모양이어도 다시 보낸다 — 뷰어는 지금 점이다(픽셀은 이미 캐시에 있다)
        assert_eq!(send(&mut gate, shape(1)), Some(HostToViewerMessage::CursorShape { id: host_cursor_shape_id(&shape(1)), image: None, hidden: false }));
    }

    #[test]
    fn past_64_ids_the_cache_starts_over_and_sends_pixels_again() {
        let mut gate = HostCursorShapeGate::default();
        let mut now = 0;
        let mut images = Vec::new();
        for seed in (0..=HOST_CURSOR_SHAPE_IDS_REMEMBERED as u8).chain([0, 1]) {
            now += HOST_CURSOR_SHAPE_MIN_INTERVAL_MS;
            gate.offer(shape(seed));
            images.push(sent(gate.take_due(now)).unwrap().1);
        }
        // 0..=63 은 픽셀과 함께, 64 째에서 잊고 다시 — 그 뒤의 0 · 1 도 픽셀이 간다
        assert!(images.iter().all(|image| *image), "{images:?}");
        assert_eq!(gate.sent_ids.len(), 3);
    }

    #[test]
    fn broken_or_invisible_shapes_and_shapes_after_a_downgrade_are_not_sent() {
        let mut gate = HostCursorShapeGate::default();
        gate.offer(FlvCursorShape { width: 3, ..shape(1) });
        gate.offer(FlvCursorShape { rgba: vec![9, 9, 9, 0, 0, 0, 0, 0], ..shape(1) });
        gate.offer(FlvCursorShape { width: 129, height: 1, hot_x: 0, hot_y: 0, rgba: vec![255; 129 * 4] });
        assert_eq!(gate.wait_ms(0), None);
        gate.offer(shape(1));
        gate.forget_pending();
        assert_eq!(gate.take_due(0), None);
    }

    #[test]
    fn the_id_follows_the_content_not_the_order() {
        assert_eq!(host_cursor_shape_id(&shape(5)), host_cursor_shape_id(&shape(5)));
        assert_ne!(host_cursor_shape_id(&shape(5)), host_cursor_shape_id(&shape(6)));
        assert_ne!(host_cursor_shape_id(&shape(5)), host_cursor_shape_id(&FlvCursorShape { hot_x: 1, ..shape(5) }));
    }
}
