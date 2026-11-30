//! 디스플레이 목록의 번호 · 주 모니터 · 세션 도중 구성 변경의 판정(설계서 §11.3). OS 를 부르지 않는 순수 함수만 둔다 —
//! Windows(DXGI 출력, `displays_windows`)와 X11(RandR 모니터, `displays_x11`)이 같은 규칙을 쓴다.

use gpv_remote_core::wire::RemoteDisplay;

use crate::desktop_backend::{DisplayChange, DisplayChangeCapture};

/// 열거한 디스플레이 하나가 판정에 내놓는 것.
pub(crate) trait LayoutDisplayOutput: PartialEq {
    fn is_primary(&self) -> bool;
    fn size(&self) -> (u32, u32);
    /// 구성이 바뀐 뒤에도 같은 디스플레이인가 — 목록의 자리 · 좌표는 꽂고 뽑거나 주 모니터를 바꾸면 달라진다.
    fn is_same_display(&self, other: &Self) -> bool;
    /// 캡쳐 인자를 정하는 값이 같은가 — 같으면 돌던 캡쳐를 다시 띄울 까닭이 없다.
    fn has_same_capture_source(&self, other: &Self) -> bool;
}

/// 뷰어에 보내는 목록. `id` 는 열거한 목록에서의 자리다 — 모니터를 꽂고 뽑으면 같은 번호가 다른 출력을 가리킬 수 있어, 구성이
/// 바뀌면 목록을 다시 보내고 잡던 디스플레이의 새 번호를 net 에 알린다(`plan_display_change`). 장치 이름에서 뽑은 고정 번호로 바꾸지
/// 않은 까닭: `RemoteDisplay.id` 가 u32 라 이름을 담지 못하고(해시는 겹칠 수 있다), 뷰어가 가진 번호는 어차피 마지막으로 들은
/// 목록의 것이라 다시 보내기만 하면 맞는다.
pub(crate) fn remote_displays_from_outputs<T: LayoutDisplayOutput>(outputs: &[T]) -> Vec<RemoteDisplay> {
    outputs
        .iter()
        .enumerate()
        .map(|(id, output)| {
            let (width, height) = output.size();
            RemoteDisplay { id: id as u32, width, height, primary: output.is_primary() }
        })
        .collect()
}

/// `CaptureStart.display_id` 가 가리키는 출력. 그 번호가 사라졌으면 주 모니터로 돌아간다(§11.3). None = 잡을 출력이 없다.
pub(crate) fn display_output_for_id<T: LayoutDisplayOutput>(outputs: &[T], display_id: u32) -> Option<&T> {
    outputs.get(display_id as usize).or_else(|| outputs.get(fallback_display_index(outputs)?))
}

/// 고른 디스플레이가 없을 때 가는 곳: 주 모니터, 주 모니터가 없으면(열거가 중간에 끊겼다) 첫 출력.
fn fallback_display_index<T: LayoutDisplayOutput>(outputs: &[T]) -> Option<usize> {
    outputs.iter().position(T::is_primary).or((!outputs.is_empty()).then_some(0))
}

/// net 이 고른 번호(마지막으로 알린 목록 `offered` 의 자리)를 지금 목록의 자리로 옮긴다. 구성이 바뀐 뒤 1초 감시가 아직 새 목록을
/// 알리기 전에 온 `CaptureStart`(사다리 · Resume)도 net 이 뜻한 디스플레이를 잡게 한다.
pub(crate) fn current_display_id<T: LayoutDisplayOutput>(offered: &[T], now: &[T], display_id: u32) -> u32 {
    let Some(wanted) = offered.get(display_id as usize) else { return display_id };
    // 그 디스플레이가 사라졌으면 주 모니터 — 같은 자리의 다른 출력을 잡지 않는다
    now.iter().position(|output| output.is_same_display(wanted)).or_else(|| fallback_display_index(now)).map_or(display_id, |index| index as u32)
}

/// 세션 도중 다시 센 출력(`now`)을 마지막으로 알린 목록(`offered`)과 견준다(§11.3). None = 그대로다. `captured` = 지금 캡쳐 ·
/// 포인터가 가리키는 출력 — 새 목록에서 "같은 디스플레이"로 찾는다.
pub(crate) fn plan_display_change<T: LayoutDisplayOutput>(offered: &[T], now: &[T], captured: Option<&T>) -> Option<DisplayChange> {
    if offered == now {
        return None;
    }
    let capture = match captured {
        None => DisplayChangeCapture::NoTarget,
        Some(captured) => match now.iter().position(|output| output.is_same_display(captured)) {
            Some(index) if now[index].has_same_capture_source(captured) => DisplayChangeCapture::Keep { display_id: index as u32 },
            Some(index) => DisplayChangeCapture::Restart { display_id: index as u32 },
            None => match fallback_display_index(now) {
                Some(index) => DisplayChangeCapture::Move { display_id: index as u32 },
                None => DisplayChangeCapture::NoTarget,
            },
        },
    };
    Some(DisplayChange { displays: remote_displays_from_outputs(now), capture })
}
