//! DXGI 캡쳐의 GPU 변화 지도: CPU 가 되읽을 텍스처를 마지막으로 되읽은 장과 GPU 에서 8x8 블록으로 견주고(셰이더
//! `capture_dxgi_change_map.hlsl`), 블록 비트 지도(4K 16.2KB)만 먼저 읽은 뒤 바뀐 블록을 덮는 띠만 되읽어 화면 거울을 고친다.
//! 4K 에서 장마다 33MB 를 통째로 되읽던 몫을 바뀐 곳만큼으로 줄이려는 것이다. 거울은 늘 "마지막 장 전체"라 인코더 입력은 그대로다.
//!
//! OS 가 주는 바뀐 사각형은 쓰지 않는다 — 화소 비교와 결과가 같아야 하고, OS 가 빠뜨린 변화가 화면에 남는 위험을 지지 않는다
//! (DOCS/remote-screen-codec-design.md §3 C9). 이 길이 안 되는 장치(소프트웨어 렌더러 · 컴퓨트 셰이더 없음 · 자가 시험 실패 ·
//! 실행 중 오류)는 장마다 통째로 되읽는 지금 길로 내려간다.

use windows::Win32::Graphics::Direct3D11::{
    ID3D11Buffer, ID3D11ComputeShader, ID3D11Device, ID3D11DeviceContext, ID3D11ShaderResourceView, ID3D11Texture2D, ID3D11UnorderedAccessView, D3D11_BIND_CONSTANT_BUFFER,
    D3D11_BIND_SHADER_RESOURCE, D3D11_BIND_UNORDERED_ACCESS, D3D11_BOX, D3D11_BUFFER_DESC, D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_READ, D3D11_SUBRESOURCE_DATA,
    D3D11_USAGE_DEFAULT, D3D11_USAGE_IMMUTABLE, D3D11_USAGE_STAGING,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R32_UINT};
use windows::Win32::Graphics::Dxgi::DXGI_ADAPTER_FLAG_SOFTWARE;

use crate::capture_dxgi_windows::{create_dxgi_texture, dxgi_pixel_bytes_mut, dxgi_whole_box, log_dxgi_failure, read_staging_boxes};
use crate::native_capture::CAPTURE_EXIT_ENCODE_FAILED;

/// fxc 가 만든 cs_5_0 바이트코드(만드는 명령은 .hlsl 머리) — 실행 중에 컴파일하지 않는다(SYSTEM 캡쳐 자식에서도 첫 장이 늦지 않고
/// d3dcompiler DLL 을 찾지 않는다).
const CHANGE_MAP_SHADER: &[u8] = include_bytes!("capture_dxgi_change_map.dxbc");
/// .hlsl 의 FNV-1a 64. 원본만 고치고 바이트코드를 다시 만들지 않으면 시험이 이것으로 알린다.
#[cfg(test)]
const CHANGE_MAP_SHADER_SOURCE_FNV: u64 = 0x32c8_c119_be3a_2abb;
const CHANGE_MAP_BLOCK: u32 = 8;
/// 띠는 64줄 타일 줄마다 하나 — 4K 에서 CopySubresourceRegion 이 많아야 34번이다(타일마다 하나면 최악 2,040번).
const CHANGE_MAP_STRIP_BLOCK_ROWS: u32 = 8;
/// WARP · Basic Render Driver · Hyper-V 기본 어댑터. SOFTWARE 플래그 없이 나오는 판이 있어 번호로도 거른다.
const CHANGE_MAP_MICROSOFT_VENDOR: u32 = 0x1414;
/// 이 길을 켜는 그래픽 벤더 — 4K 의 조금 바뀐 장(블록 하나 · 타일 1%)에서 "원본 받기 + 인코드"가 지금 길의 절반 이하로 잰 종류만이다
/// (설계서 §6.4). 내장(0x8086)은 견주는 셰이더가 통째 읽기의 절반쯤 걸려 0.59 · 0.79배였다. 재지 못한 벤더는 켜지 않는다.
const CHANGE_MAP_MEASURED_VENDORS: [u32; 1] = [0x10de];
/// 열 때 자가 시험의 크기 — 블록 열 33개(지도 단어 둘째 칸 · 비트 0 을 지난다), 두 변 모두 8 배수가 아니다.
const CHANGE_MAP_SELF_TEST_SIZE: (u32, u32) = (263, 71);

// ── 큰 변화 갈래의 상수(`change_map_pace_after`). 시간을 재지 않고 정한 보수적인 값이다 — 조용한 PC 에서 재서 고칠 때 이 셋만 본다. ──
/// 띠 넓이 합이 화면의 이 몇 분의 4 이상이면 "큰 변화" 장이다. 화면 전체가 바뀌는 장에서는 셰이더 몫이 그대로 더해져 지금 길보다 느리다
/// (시제품: 내장 그래픽 4K 15.8 ~ 19.3ms 대 지금 길 8.3 ~ 9.8ms) — 그만큼 넓으면 지도로 아낄 되읽기도 없다. 통째 복사 문턱과 같은 3/4.
const CHANGE_MAP_LARGE_QUARTERS: u64 = 3;
/// 큰 변화 장이 이만큼 이어지면 셰이더를 쉰다. 셋 — 스크롤 한 번 · 창 바꾸기처럼 한두 장으로 끝나는 큰 변화에는 쉬지 않고, 동영상처럼
/// 이어지는 것에만 쉰다. 쉬기 전 장들은 셰이더 몫만큼 늦다(최악 이 수만큼).
const CHANGE_MAP_LARGE_IN_A_ROW_TO_REST: u32 = 3;
/// 쉬는 동안 통째로 읽는 장 수. 그 뒤 한 장(Look)에서 셰이더를 돌려 앞 장을 다시 맞추고, 그 넓이가 크면(쉬는 동안의 누적이라 스크롤 한 번으로도
/// 크다) 한 장 더 견줘 그 장의 넓이로 정한다. 큰 변화가 계속되면 이 주기마다 셰이더 몫(내장 4K 약 4.7ms — 통째 되읽기의 절반쯤)이 두 번
/// 더해진다: 평균 +2 × 0.5/62 ≈ +1.6% 로 1.03배 안이다. 작은 변화로 돌아오면 GPU 길로 돌아가기까지 많아야 이만큼 + 2장(60fps 약 1초) —
/// 그동안은 지금 길과 같은 비용이라 잃는 것은 없다.
pub(crate) const CHANGE_MAP_REST_FRAMES: u32 = 60;
/// 지도로 읽은 장(띠만 · 읽을 것 없음)이 이만큼 쌓일 때마다 한 번 통째로 되읽어 거울과 견준다(감사). 실제 GPU · 드라이버에서 미리 확인할
/// 수 없는 "말없이 틀린 지도"의 안전망이다 — 틀린 블록은 많아야 이만큼(60fps 5초 · 30fps 10초) 화면에 남는다. 감사하는 장은 지금 길의
/// 통째 되읽기(4K 7 ~ 9ms)와 견주기 몫이 한 번 더해진다 — 300장에 한 번이라 장 시간의 p50 · p90 에는 보이지 않는다.
const CHANGE_MAP_AUDIT_EVERY: u32 = 300;

/// 큰 변화가 이어질 때 셰이더를 쉬는 상태 기계. 바뀐 넓이만 본다 — 잰 시간 · 내용 종류 · 망 상태로 고르지 않는다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChangeMapPace {
    /// 셰이더로 견주고 지도로 읽는다. 이어진 큰 변화 장 수.
    Compare { large_in_a_row: u32 },
    /// 셰이더를 쉬고 통째로 읽는다 — GPU 의 앞 장(`previous`)이 낡는다. 남은 장 수.
    Rest { frames_left: u32 },
    /// 쉰 뒤 첫 장: 셰이더로 앞 장을 다시 맞추되 지도는 낡은 앞 장 대비라 쓰지 않고 통째로 읽는다. 그 넓이가 작으면 견주기로 돌아가고,
    /// 크면 다음 한 장을 견줘(큰 변화 하나만 더 오면 쉬는 셈으로) 그 장의 넓이로 정한다.
    Look,
}

const CHANGE_MAP_PACE_START: ChangeMapPace = ChangeMapPace::Compare { large_in_a_row: 0 };

/// 이번 장을 읽은 뒤의 상태(= 다음 장의 길). `changed` = 셰이더가 돌고 지도를 읽은 장이면 (띠 넓이 합, 화면 넓이), 아니면 None.
fn change_map_pace_after(pace: ChangeMapPace, changed: Option<(u64, u64)>) -> ChangeMapPace {
    let large = changed.map(|(area, screen)| area * 4 >= screen * CHANGE_MAP_LARGE_QUARTERS);
    match (pace, large) {
        (ChangeMapPace::Compare { .. } | ChangeMapPace::Look, Some(false)) => ChangeMapPace::Compare { large_in_a_row: 0 },
        (ChangeMapPace::Compare { large_in_a_row }, Some(true)) if large_in_a_row + 1 < CHANGE_MAP_LARGE_IN_A_ROW_TO_REST => ChangeMapPace::Compare { large_in_a_row: large_in_a_row + 1 },
        (ChangeMapPace::Compare { .. }, Some(true)) => ChangeMapPace::Rest { frames_left: CHANGE_MAP_REST_FRAMES },
        (ChangeMapPace::Look, Some(true)) => ChangeMapPace::Compare { large_in_a_row: CHANGE_MAP_LARGE_IN_A_ROW_TO_REST - 1 },
        (ChangeMapPace::Rest { frames_left }, _) if frames_left <= 1 => ChangeMapPace::Look,
        (ChangeMapPace::Rest { frames_left }, _) => ChangeMapPace::Rest { frames_left: frames_left - 1 },
        (pace, None) => pace,
    }
}

/// GPU 길을 만들지 않을 까닭. None = 만들어 본다(그 뒤 만들기 실패 · 자가 시험 실패도 지금 길로 내려간다).
pub(crate) fn dxgi_change_map_refusal(encoder_is_screen_codec: bool, adapter_vendor: u32, adapter_flags: u32) -> Option<&'static str> {
    // 띠 밖 거울의 알파는 묵은 값이다 — 알파를 버리는 화면 코덱만 받는다(mf-sw · 축소 화면은 지금 길).
    if !encoder_is_screen_codec {
        return Some("the encoder is not the screen codec");
    }
    // 소프트웨어 렌더러에서는 셰이더가 CPU 비교보다 느리다.
    if dxgi_adapter_is_software(adapter_vendor, adapter_flags) {
        return Some("software adapter");
    }
    if !CHANGE_MAP_MEASURED_VENDORS.contains(&adapter_vendor) {
        return Some("not measured to be faster on this adapter vendor");
    }
    None
}

pub(crate) fn dxgi_adapter_is_software(adapter_vendor: u32, adapter_flags: u32) -> bool {
    adapter_flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 || adapter_vendor == CHANGE_MAP_MICROSOFT_VENDOR
}

/// 8x8 블록 비트 지도의 기준 구현: 알파를 버린 화소로 견준다 — 인코더(`store_bgra_row` 의 `& 0x00FF_FFFF`)가 "바뀜"으로 보는 것과 같은 뜻.
/// 블록 줄마다 `words_per_row` 개의 u32, 블록 열 `bx` 는 단어 `bx / 32` 의 비트 `bx % 32`.
pub(crate) fn dxgi_change_map_between(previous: &[u32], current: &[u32], (width, height): (u32, u32)) -> Vec<u32> {
    let (blocks_wide, blocks_high) = change_map_blocks((width, height));
    let words_per_row = change_map_words_per_row(blocks_wide) as usize;
    let mut words = vec![0u32; words_per_row * blocks_high as usize];
    let width = width as usize;
    for (y, (before, now)) in previous.chunks_exact(width).zip(current.chunks_exact(width)).enumerate().take(height as usize) {
        let row = &mut words[(y / 8) * words_per_row..(y / 8 + 1) * words_per_row];
        for (x, (a, b)) in before.iter().zip(now).enumerate() {
            if (a ^ b) & 0x00FF_FFFF != 0 {
                row[x / 256] |= 1 << ((x / 8) % 32);
            }
        }
    }
    words
}

fn change_map_blocks((width, height): (u32, u32)) -> (u32, u32) {
    (width.div_ceil(CHANGE_MAP_BLOCK), height.div_ceil(CHANGE_MAP_BLOCK))
}

fn change_map_words_per_row(blocks_wide: u32) -> u32 {
    blocks_wide.div_ceil(32)
}

/// 바뀐 블록을 덮는 띠(타일 줄마다 하나, 화면에 맞춰 자름)를 `strips` 에 담고 넓이 합(화소)을 돌려준다.
/// CopySubresourceRegion 은 상자가 텍스처 밖으로 나가면 오류 없이 아무것도 하지 않는다 — 오른쪽 · 아래 끝을 자르는 것이 정확성 조건이다.
fn change_map_strips(words: &[u32], (width, height): (u32, u32), strips: &mut Vec<D3D11_BOX>) -> u64 {
    // ponytail: 한 타일 줄의 양 끝만 바뀌면 사이도 읽는다(4K 최악 띠 하나 1MB) — 잰 값이 모자라면 빈 틈이 넓을 때 띠를 나눈다.
    let (blocks_wide, blocks_high) = change_map_blocks((width, height));
    let words_per_row = change_map_words_per_row(blocks_wide) as usize;
    strips.clear();
    let mut area = 0u64;
    for first_block_row in (0..blocks_high).step_by(CHANGE_MAP_STRIP_BLOCK_ROWS as usize) {
        let (mut left, mut right, mut top, mut bottom) = (u32::MAX, 0u32, u32::MAX, 0u32);
        for by in first_block_row..(first_block_row + CHANGE_MAP_STRIP_BLOCK_ROWS).min(blocks_high) {
            let row = &words[by as usize * words_per_row..(by as usize + 1) * words_per_row];
            let Some(first) = row.iter().position(|&word| word != 0) else { continue };
            let last = row.iter().rposition(|&word| word != 0).expect("a non-zero word was found");
            left = left.min(first as u32 * 32 + row[first].trailing_zeros());
            right = right.max(last as u32 * 32 + 31 - row[last].leading_zeros());
            top = top.min(by);
            bottom = bottom.max(by);
        }
        if left == u32::MAX {
            continue;
        }
        let strip = D3D11_BOX {
            left: left * CHANGE_MAP_BLOCK,
            top: top * CHANGE_MAP_BLOCK,
            front: 0,
            right: ((right + 1) * CHANGE_MAP_BLOCK).min(width),
            bottom: ((bottom + 1) * CHANGE_MAP_BLOCK).min(height),
            back: 1,
        };
        area += u64::from(strip.right - strip.left) * u64::from(strip.bottom - strip.top);
        strips.push(strip);
    }
    area
}

/// 장치 하나 · "지금" 텍스처 하나(크기 고정)에 묶인 GPU 길. 불변식: 장마다 `previous`(GPU) = 거울(`staged`) = 마지막으로 되읽은 장(알파 뺀 값).
pub(crate) struct DxgiChangeMap {
    size: (u32, u32),
    blocks: (u32, u32),
    words_per_row: u32,
    shader: ID3D11ComputeShader,
    constants: ID3D11Buffer,
    current_view: ID3D11ShaderResourceView,
    previous_view: ID3D11UnorderedAccessView,
    changed: ID3D11Texture2D,
    changed_view: ID3D11UnorderedAccessView,
    changed_staging: ID3D11Texture2D,
    words: Vec<u32>,
    strips: Vec<D3D11_BOX>,
    /// 출하 빌드는 늘 `CHANGE_MAP_LARGE_QUARTERS` — 시간 탐침이 통째 복사 문턱을 바꿔 가며 잰다.
    #[cfg(test)]
    whole_copy_from_quarters: u64,
    /// 다음 장은 통째로 되읽고 지도를 "모름"으로 낸다([새로 고침] — 거울이 어떤 까닭으로 틀어졌어도 초기화 장에서 낫게).
    read_whole_next: bool,
    /// None = 늘 견준다(자가 시험 — 장마다 지도를 봐야 한다).
    pace: Option<ChangeMapPace>,
    /// `CHANGE_MAP_AUDIT_EVERY`. 개발 도구 빌드는 장마다로 바꿀 수 있다(실기에서 실제 화면 복제 길의 어긋남을 센다).
    audit_every: u32,
    mapped_since_audit: u32,
    #[cfg(test)]
    fail_map_in: Option<u32>,
}

impl DxgiChangeMap {
    /// `current` = CPU 가 장마다 되읽는 텍스처(B8G8R8A8_UNORM, SHADER_RESOURCE 바인드, 크기 `size`). 첫 장의 지도는 "검정과 다른 블록"이다 —
    /// 거울도 0 에서 시작해야 한다.
    pub(crate) fn new(device: &ID3D11Device, context: &ID3D11DeviceContext, current: &ID3D11Texture2D, size: (u32, u32)) -> windows::core::Result<Self> {
        let blocks = change_map_blocks(size);
        let words_per_row = change_map_words_per_row(blocks.0);
        let mut shader = None;
        let mut constants = None;
        let mut current_view = None;
        let (mut previous_view, mut changed_view) = (None, None);
        let previous = create_dxgi_texture(device, size, DXGI_FORMAT_R32_UINT, D3D11_USAGE_DEFAULT, D3D11_BIND_UNORDERED_ACCESS, false)?;
        let changed = create_dxgi_texture(device, (words_per_row, blocks.1), DXGI_FORMAT_R32_UINT, D3D11_USAGE_DEFAULT, D3D11_BIND_UNORDERED_ACCESS, false)?;
        let changed_staging = create_dxgi_texture(device, (words_per_row, blocks.1), DXGI_FORMAT_R32_UINT, D3D11_USAGE_STAGING, Default::default(), true)?;
        let frame = [size.0, size.1, 0, 0];
        let constants_description =
            D3D11_BUFFER_DESC { ByteWidth: 16, Usage: D3D11_USAGE_IMMUTABLE, BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32, CPUAccessFlags: 0, MiscFlags: 0, StructureByteStride: 0 };
        let constants_data = D3D11_SUBRESOURCE_DATA { pSysMem: frame.as_ptr().cast(), SysMemPitch: 0, SysMemSlicePitch: 0 };
        unsafe {
            device.CreateComputeShader(CHANGE_MAP_SHADER, None, Some(&mut shader))?;
            device.CreateBuffer(&constants_description, Some(&constants_data), Some(&mut constants))?;
            device.CreateShaderResourceView(current, None, Some(&mut current_view))?;
            device.CreateUnorderedAccessView(&previous, None, Some(&mut previous_view))?;
            device.CreateUnorderedAccessView(&changed, None, Some(&mut changed_view))?;
        }
        let missing = || windows::core::Error::from(windows::Win32::Foundation::E_POINTER);
        let previous_view = previous_view.ok_or_else(missing)?;
        unsafe { context.ClearUnorderedAccessViewUint(&previous_view, &[0; 4]) };
        Ok(Self {
            size,
            blocks,
            words_per_row,
            shader: shader.ok_or_else(missing)?,
            constants: constants.ok_or_else(missing)?,
            current_view: current_view.ok_or_else(missing)?,
            previous_view,
            changed,
            changed_view: changed_view.ok_or_else(missing)?,
            changed_staging,
            words: vec![0; (words_per_row * blocks.1) as usize],
            strips: Vec::new(),
            #[cfg(test)]
            whole_copy_from_quarters: CHANGE_MAP_LARGE_QUARTERS,
            read_whole_next: false,
            pace: Some(CHANGE_MAP_PACE_START),
            audit_every: CHANGE_MAP_AUDIT_EVERY,
            mapped_since_audit: 0,
            #[cfg(test)]
            fail_map_in: None,
        })
    }

    /// 자가 시험을 통과한 장치에서만 만든다 — 드라이버가 말없이 틀린 지도를 내면 빠진 변화가 화면에 그대로 남는다.
    pub(crate) fn open_checked(device: &ID3D11Device, context: &ID3D11DeviceContext, current: &ID3D11Texture2D, size: (u32, u32)) -> Result<Self, String> {
        dxgi_change_map_self_test(device, context)?;
        Self::new(device, context, current, size).map_err(|error| format!("making the change map failed: {error}"))
    }

    /// 지난 `read` 가 Ok(true) 였을 때 그 장의 지도(블록 줄마다 `words_per_row` 개).
    pub(crate) fn words(&self) -> &[u32] {
        &self.words
    }

    #[cfg(test)]
    fn words_per_row(&self) -> u32 {
        self.words_per_row
    }

    pub(crate) fn read_whole_next(&mut self) {
        self.read_whole_next = true;
    }

    pub(crate) fn whole_read_pending(&self) -> bool {
        self.read_whole_next
    }

    /// 큰 변화 갈래가 셰이더로 견주는 상태인지(시험 — 큰 변화 뒤 GPU 길로 돌아왔는지 본다).
    #[cfg(test)]
    pub(crate) fn is_comparing(&self) -> bool {
        matches!(self.pace, Some(ChangeMapPace::Compare { .. }))
    }

    #[cfg(feature = "remote-fault-injection")]
    pub(crate) fn audit_every_frame(&mut self) {
        self.audit_every = 1;
    }

    /// 지도를 비우고 셰이더를 돌린다(`previous` 도 이 장으로 맞춘다). 기다리지 않는다.
    fn dispatch(&self, context: &ID3D11DeviceContext) {
        unsafe {
            context.ClearUnorderedAccessViewUint(&self.changed_view, &[0; 4]);
            context.CSSetShader(&self.shader, None);
            context.CSSetShaderResources(0, Some(&[Some(self.current_view.clone())]));
            let views = [Some(self.previous_view.clone()), Some(self.changed_view.clone())];
            context.CSSetUnorderedAccessViews(0, 2, Some(views.as_ptr()), None);
            context.CSSetConstantBuffers(0, Some(&[Some(self.constants.clone())]));
            context.Dispatch(self.blocks.0, self.blocks.1, 1);
            // 풀어 둔다 — 다음 장에 `current` 를 쓰는 복사 · Blt 와 바인드가 겹치면 D3D11 이 말없이 한쪽을 null 로 푼다.
            context.CSSetShaderResources(0, Some(&[None]));
            let none: [Option<ID3D11UnorderedAccessView>; 2] = [None, None];
            context.CSSetUnorderedAccessViews(0, 2, Some(none.as_ptr()), None);
            context.CSSetShader(None, None);
        }
    }

    /// 어느 길로 읽었든 `staged` 는 지금 장 전체다(감사가 어긋남을 찾았으면 통째 값으로 고친 뒤다).
    fn read(&mut self, context: &ID3D11DeviceContext, current: &ID3D11Texture2D, staging: &ID3D11Texture2D, staged: &mut [u32]) -> windows::core::Result<ChangeMapRead> {
        let whole_requested = std::mem::take(&mut self.read_whole_next);
        let pace = self.pace.unwrap_or(CHANGE_MAP_PACE_START);
        if let ChangeMapPace::Rest { .. } = pace {
            self.pace = Some(change_map_pace_after(pace, None));
            read_whole_frame(context, current, staging, self.size, staged)?;
            return Ok(ChangeMapRead::Whole);
        }
        self.dispatch(context);
        // 셰이더는 그래도 돌렸다 — `previous` 가 이 장으로 맞춰져야 다음 장의 지도가 맞다.
        if whole_requested && pace != ChangeMapPace::Look {
            read_whole_frame(context, current, staging, self.size, staged)?;
            return Ok(ChangeMapRead::Whole);
        }
        #[cfg(test)]
        {
            if let Some(left) = self.fail_map_in.as_mut() {
                if *left == 0 {
                    return Err(windows::Win32::Foundation::E_FAIL.into());
                }
                *left -= 1;
            }
        }
        unsafe {
            context.CopyResource(&self.changed_staging, &self.changed);
            read_staging_boxes(context, &self.changed_staging, &[dxgi_whole_box((self.words_per_row, self.blocks.1))], dxgi_pixel_bytes_mut(&mut self.words), self.words_per_row as usize * 4)?;
        }
        let area = change_map_strips(&self.words, self.size, &mut self.strips);
        let screen = u64::from(self.size.0) * u64::from(self.size.1);
        if let Some(pace) = self.pace {
            self.pace = Some(change_map_pace_after(pace, Some((area, screen))));
        }
        // 쉰 뒤 첫 장의 지도는 낡은 앞 장 대비다 — 쉬는 동안 바뀌었다 되돌아온 블록이 빠진다. 거울은 통째로 맞춘다.
        if pace == ChangeMapPace::Look {
            read_whole_frame(context, current, staging, self.size, staged)?;
            return Ok(ChangeMapRead::Whole);
        }
        // 띠 넓이 합이 이만큼이면 띠 대신 통째로 복사한다(`CopyResource` 한 번). 화면 전체가 바뀐 장에서 내장 그래픽은 통째 복사가
        // 띠(4K 34번)보다 3 ~ 10% 빨랐다(외장은 같음) — 100% 한 칸만 쟀고 3/4 은 어림이다.
        #[cfg(not(test))]
        let whole_copy_from_quarters = CHANGE_MAP_LARGE_QUARTERS;
        #[cfg(test)]
        let whole_copy_from_quarters = self.whole_copy_from_quarters;
        if area * 4 >= screen * whole_copy_from_quarters {
            read_whole_frame(context, current, staging, self.size, staged)?;
            return Ok(ChangeMapRead::Mapped);
        }
        if !self.strips.is_empty() {
            unsafe {
                for strip in &self.strips {
                    context.CopySubresourceRegion(staging, 0, strip.left, strip.top, 0, current, 0, Some(strip));
                }
                read_staging_boxes(context, staging, &self.strips, dxgi_pixel_bytes_mut(staged), self.size.0 as usize * 4)?;
            }
        }
        self.mapped_since_audit += 1;
        if self.mapped_since_audit >= self.audit_every {
            self.mapped_since_audit = 0;
            let missed = audit_mirror_against_whole_frame(context, current, staging, self.size, staged)?;
            if missed > 0 {
                return Ok(ChangeMapRead::AuditMissed { pixels: missed });
            }
        }
        Ok(ChangeMapRead::Mapped)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChangeMapRead {
    /// 지도가 이 장의 변화다.
    Mapped,
    /// 통째로 읽었다(지도 모름).
    Whole,
    /// 감사에서 거울이 통째 값과 달랐다 — 거울은 고쳤고, 지도는 믿을 수 없다.
    AuditMissed { pixels: usize },
}

/// 감사: `current` 를 통째로 되읽어 거울(`staged`)과 rgb 를 견주며 거울을 그 값으로 고친다. 다른 화소 수를 돌려준다.
fn audit_mirror_against_whole_frame(context: &ID3D11DeviceContext, current: &ID3D11Texture2D, staging: &ID3D11Texture2D, (width, height): (u32, u32), staged: &mut [u32]) -> windows::core::Result<usize> {
    let mut missed = 0;
    unsafe {
        context.CopyResource(staging, current);
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        context.Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
        for (y, mirror_row) in staged.chunks_exact_mut(width as usize).take(height as usize).enumerate() {
            let source = std::slice::from_raw_parts((mapped.pData as *const u8).add(y * mapped.RowPitch as usize), width as usize * 4);
            for (pixel, bgra) in mirror_row.iter_mut().zip(source.chunks_exact(4)) {
                let now = u32::from_le_bytes([bgra[0], bgra[1], bgra[2], bgra[3]]);
                missed += usize::from((*pixel ^ now) & 0x00FF_FFFF != 0);
                *pixel = now;
            }
        }
        context.Unmap(staging, 0);
    }
    Ok(missed)
}

/// 지금 길: `current` 를 통째로 스테이징에 복사해 `staged` 로 읽는다.
fn read_whole_frame(context: &ID3D11DeviceContext, current: &ID3D11Texture2D, staging: &ID3D11Texture2D, size: (u32, u32), staged: &mut [u32]) -> windows::core::Result<()> {
    unsafe {
        context.CopyResource(staging, current);
        read_staging_boxes(context, staging, &[dxgi_whole_box(size)], dxgi_pixel_bytes_mut(staged), size.0 as usize * 4)
    }
}

/// 장 하나를 `staged`(크기 `size` 의 BGRA, 줄 간격 = 폭)로 읽는다. Ok(true) = `change_map` 의 지도가 이 장의 변화다. Ok(false) = 통째로
/// 읽었다(지도 모름 — 다음 부호화는 전부 견준다). GPU 길이 실패하면 그 장을 통째로 읽고 이 캡쳐가 끝날 때까지 GPU 길을 버린다 — 다시 켜려면
/// `previous` 와 거울을 다시 맞춰야 하는데 그 값을 들일 까닭이 없다. 통째 읽기마저 실패하면(장치 잃음) 지금 길과 같이 인코드 실패다.
pub(crate) fn read_frame_through_change_map(
    context: &ID3D11DeviceContext,
    change_map: &mut Option<DxgiChangeMap>,
    current: &ID3D11Texture2D,
    staging: &ID3D11Texture2D,
    size: (u32, u32),
    staged: &mut [u32],
) -> Result<bool, i32> {
    if let Some(map) = change_map.as_mut() {
        match map.read(context, current, staging, staged) {
            Ok(ChangeMapRead::Mapped) => return Ok(true),
            Ok(ChangeMapRead::Whole) => return Ok(false),
            Ok(ChangeMapRead::AuditMissed { pixels }) => {
                agent_log!("capture: the GPU change map missed {pixels} changed pixels of {}x{} (found by a whole-frame audit); reading whole frames for the rest of this capture", size.0, size.1);
                *change_map = None;
                return Ok(false);
            }
            Err(error) => {
                log_dxgi_failure("the GPU change map (reading whole frames for the rest of this capture)", &error);
                *change_map = None;
            }
        }
    }
    read_whole_frame(context, current, staging, size, staged).map_err(|error| {
        log_dxgi_failure("mapping a staging texture", &error);
        CAPTURE_EXIT_ENCODE_FAILED
    })?;
    Ok(false)
}

/// 열 때 한 번: 작은 합성 장 다섯을 실제 길(`read_frame_through_change_map` — 바인드 · 풀기 · 띠 · Map)로 흘려 지도와 거울이 CPU 기준과
/// 같은지 본다. 따로 만든 텍스처 · 지도라 실제 캡쳐의 `previous` 를 건드리지 않는다.
fn dxgi_change_map_self_test(device: &ID3D11Device, context: &ID3D11DeviceContext) -> Result<(), String> {
    let size = CHANGE_MAP_SELF_TEST_SIZE;
    let failed = |what: &str, error: windows::core::Error| format!("change map self-test: {what} failed: {error}");
    let current = create_dxgi_texture(device, size, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_USAGE_DEFAULT, D3D11_BIND_SHADER_RESOURCE, false).map_err(|error| failed("the test texture", error))?;
    let staging = create_dxgi_texture(device, size, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_USAGE_STAGING, Default::default(), true).map_err(|error| failed("the test staging texture", error))?;
    let mut change_map = Some(DxgiChangeMap::new(device, context, &current, size).map_err(|error| failed("making the change map", error))?);
    if let Some(map) = change_map.as_mut() {
        map.pace = None;
    }
    let pixels = (size.0 * size.1) as usize;
    let mut staged = vec![0u32; pixels];
    let mut previous = vec![0u32; pixels];
    for (index, frame) in dxgi_change_map_self_test_frames(size).iter().enumerate() {
        unsafe { context.UpdateSubresource(&current, 0, None, frame.as_ptr().cast(), size.0 * 4, 0) };
        let known = read_frame_through_change_map(context, &mut change_map, &current, &staging, size, &mut staged).map_err(|code| format!("change map self-test: frame {index} could not be read ({code})"))?;
        let Some(map) = change_map.as_ref().filter(|_| known) else {
            return Err(format!("change map self-test: frame {index} fell back to a whole read"));
        };
        if map.words() != dxgi_change_map_between(&previous, frame, size) {
            return Err(format!("change map self-test: the map of frame {index} differs from the pixel comparison"));
        }
        if staged.iter().zip(frame).any(|(a, b)| (a ^ b) & 0x00FF_FFFF != 0) {
            return Err(format!("change map self-test: frame {index} was read back wrong"));
        }
        previous.clone_from(frame);
    }
    Ok(())
}

/// 무늬 · 화소 하나(오른쪽 아래 끝 블록 · 둘째 단어) · 최하위 비트 · 알파만 · 그대로 · 0..255 계단과 그 최하위 비트.
fn dxgi_change_map_self_test_frames((width, height): (u32, u32)) -> Vec<Vec<u32>> {
    let (width, height) = (width as usize, height as usize);
    let mut seed = 0x9e37_79b9_u32;
    let base: Vec<u32> = (0..width * height)
        .map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed
        })
        .collect();
    let mut touched = base.clone();
    touched[(height - 1) * width + width - 1] ^= 0x0000_8000;
    touched[10 * width + 100] ^= 0x0000_0100;
    touched[5 * width + 5] ^= 0xFF00_0000;
    touched[40 * width + 257] ^= 0x0001_0000;
    let ladder: Vec<u32> = (0..width * height).map(|i| 0xFF00_0000 | ((i as u32 % 256) * 0x0001_0101)).collect();
    let ladder_low_bit: Vec<u32> = ladder.iter().enumerate().map(|(i, pixel)| if (i / 8) % 2 == 0 { pixel ^ 0x0001_0101 } else { *pixel }).collect();
    vec![base, touched.clone(), touched, ladder, ladder_low_bit]
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use windows::core::Interface;
    use windows::Win32::Foundation::HMODULE;
    use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_UNKNOWN, D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL, D3D_FEATURE_LEVEL_10_0, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1};
    use windows::Win32::Graphics::Direct3D11::{D3D11CreateDevice, ID3D11Query, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_QUERY_DESC, D3D11_QUERY_EVENT, D3D11_SDK_VERSION};
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIAdapter, IDXGIAdapter1, IDXGIDevice, IDXGIFactory1, DXGI_ERROR_NOT_FOUND};

    pub(crate) struct TestDevice {
        pub(crate) name: String,
        vendor: u32,
        flags: u32,
        pub(crate) device: ID3D11Device,
        pub(crate) context: ID3D11DeviceContext,
    }

    fn create_device(adapter: Option<&IDXGIAdapter>, driver: D3D_DRIVER_TYPE, levels: &[D3D_FEATURE_LEVEL]) -> windows::core::Result<(ID3D11Device, ID3D11DeviceContext)> {
        let (mut device, mut context) = (None, None);
        unsafe { D3D11CreateDevice(adapter, driver, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT, Some(levels), D3D11_SDK_VERSION, Some(&mut device), None, Some(&mut context))? };
        Ok((device.expect("D3D11CreateDevice gave a device"), context.expect("D3D11CreateDevice gave a context")))
    }

    fn describe(device: &ID3D11Device) -> (String, u32, u32) {
        let adapter: IDXGIAdapter1 = unsafe { device.cast::<IDXGIDevice>().and_then(|dxgi| dxgi.GetAdapter()) }.and_then(|adapter| adapter.cast()).expect("the device's adapter");
        let description = unsafe { adapter.GetDesc1() }.expect("the adapter's description");
        let name = String::from_utf16_lossy(&description.Description).trim_end_matches('\0').to_string();
        (format!("{name} ({:04x}:{:04x})", description.VendorId, description.DeviceId), description.VendorId, description.Flags)
    }

    /// 이 PC 의 어댑터 전부 + WARP. 창을 띄우지 않고 화면을 복제하지 않는다 — 장치만 만든다.
    pub(crate) fn test_devices(hardware_only: bool) -> Vec<TestDevice> {
        let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1() }.expect("CreateDXGIFactory1");
        let mut devices = Vec::new();
        for index in 0.. {
            let adapter = match unsafe { factory.EnumAdapters1(index) } {
                Ok(adapter) => adapter,
                Err(error) if error.code() == DXGI_ERROR_NOT_FOUND => break,
                Err(error) => panic!("EnumAdapters1({index}): {error}"),
            };
            match create_device(Some(&adapter.cast::<IDXGIAdapter>().expect("IDXGIAdapter")), D3D_DRIVER_TYPE_UNKNOWN, &[D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0]) {
                Ok((device, context)) => {
                    let (name, vendor, flags) = describe(&device);
                    devices.push(TestDevice { name: format!("adapter {index}: {name}"), vendor, flags, device, context });
                }
                Err(error) => eprintln!("adapter {index}: no Direct3D 11 device ({error}) - skipped"),
            }
        }
        if !hardware_only {
            let (device, context) = create_device(None, D3D_DRIVER_TYPE_WARP, &[D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0]).expect("a WARP device");
            let (name, vendor, flags) = describe(&device);
            devices.push(TestDevice { name: format!("WARP: {name}"), vendor, flags, device, context });
        }
        devices.retain(|device| !hardware_only || !dxgi_adapter_is_software(device.vendor, device.flags));
        devices
    }

    struct Rig {
        size: (u32, u32),
        current: ID3D11Texture2D,
        staging: ID3D11Texture2D,
        change_map: Option<DxgiChangeMap>,
        staged: Vec<u32>,
    }

    impl Rig {
        fn new(device: &TestDevice, size: (u32, u32)) -> Self {
            let current = create_dxgi_texture(&device.device, size, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_USAGE_DEFAULT, D3D11_BIND_SHADER_RESOURCE, false).expect("current texture");
            let staging = create_dxgi_texture(&device.device, size, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_USAGE_STAGING, Default::default(), true).expect("staging texture");
            let change_map = Some(DxgiChangeMap::new(&device.device, &device.context, &current, size).expect("change map"));
            Rig { size, current, staging, change_map, staged: vec![0; (size.0 * size.1) as usize] }
        }

        fn upload(&self, context: &ID3D11DeviceContext, frame: &[u32]) {
            unsafe { context.UpdateSubresource(&self.current, 0, None, frame.as_ptr().cast(), self.size.0 * 4, 0) };
        }

        fn read(&mut self, context: &ID3D11DeviceContext) -> Result<bool, i32> {
            read_frame_through_change_map(context, &mut self.change_map, &self.current, &self.staging, self.size, &mut self.staged)
        }
    }

    pub(crate) fn rgb_equal(a: &[u32], b: &[u32]) -> bool {
        a.iter().zip(b).all(|(a, b)| (a ^ b) & 0x00FF_FFFF == 0)
    }

    pub(crate) struct XorShift(pub(crate) u64);

    impl XorShift {
        pub(crate) fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
        pub(crate) fn below(&mut self, limit: usize) -> usize {
            (self.next() % limit as u64) as usize
        }
    }

    #[derive(Debug, Clone, Copy)]
    enum Change {
        Nothing,
        OnePixel,
        LowBitOfOneChannel,
        AlphaOnly,
        ScatteredPoints,
        OneLine,
        WholeScreen,
        EdgeBlocks,
        RectAcrossBlocks,
        RectAcrossTiles,
        MostOfTheScreen,
        EveryValueLadder,
        LadderLowBits,
    }

    const CHANGES: [Change; 13] = [
        Change::Nothing,
        Change::OnePixel,
        Change::LowBitOfOneChannel,
        Change::AlphaOnly,
        Change::ScatteredPoints,
        Change::OneLine,
        Change::WholeScreen,
        Change::EdgeBlocks,
        Change::RectAcrossBlocks,
        Change::RectAcrossTiles,
        Change::MostOfTheScreen,
        Change::EveryValueLadder,
        Change::LadderLowBits,
    ];

    pub(crate) fn fill_rect(frame: &mut [u32], width: usize, (x, y, w, h): (usize, usize, usize, usize), value: u32) {
        for row in frame.chunks_exact_mut(width).skip(y).take(h) {
            row[x..x + w].fill(value);
        }
    }

    /// 앞 장에서 다음 장을 만든다. 계단은 블록마다 한 값(채널 하나의 0..255)이라 반올림이 두 값을 하나로 합치면 그 블록이 빠진다.
    fn next_frame(previous: &[u32], (width, height): (u32, u32), change: Change, random: &mut XorShift) -> Vec<u32> {
        let (width, height) = (width as usize, height as usize);
        let mut frame = previous.to_vec();
        let pixel = |random: &mut XorShift| random.below(width * height);
        match change {
            Change::Nothing => {}
            Change::OnePixel => {
                let at = pixel(random);
                frame[at] ^= 0x0080_4020;
            }
            Change::LowBitOfOneChannel => {
                let at = pixel(random);
                frame[at] ^= 1 << (8 * random.below(3));
            }
            Change::AlphaOnly => {
                for _ in 0..1 + random.below(500) {
                    let at = pixel(random);
                    frame[at] ^= 0xFF00_0000;
                }
            }
            Change::ScatteredPoints => {
                for _ in 0..1 + random.below(500) {
                    let at = pixel(random);
                    frame[at] = random.next() as u32;
                }
            }
            Change::OneLine => {
                let value = random.next() as u32;
                if random.below(2) == 0 {
                    fill_rect(&mut frame, width, (0, random.below(height), width, 1), value);
                } else {
                    fill_rect(&mut frame, width, (random.below(width), 0, 1, height), value);
                }
            }
            Change::WholeScreen => frame.iter_mut().for_each(|pixel| *pixel ^= 0x0001_0101 | (random.next() as u32 & 0x00FF_FFFF)),
            Change::EdgeBlocks => {
                let value = random.next() as u32;
                fill_rect(&mut frame, width, (width - 1, random.below(height), 1, 1), value);
                fill_rect(&mut frame, width, (random.below(width), height - 1, 1, 1), value ^ 1);
                frame[width * height - 1] ^= 0x0000_0100;
            }
            Change::RectAcrossBlocks => {
                let (x, y) = ((8 * (1 + random.below(width / 8 - 1)) - 3).min(width - 6), (8 * (1 + random.below(height / 8 - 1)) - 2).min(height - 4));
                fill_rect(&mut frame, width, (x, y, 6, 4), random.next() as u32);
            }
            Change::RectAcrossTiles => {
                let (x, y) = ((64 * (1 + random.below(width / 64 - 1)) - 20).min(width - 40), (64 * (1 + random.below(height / 64 - 1)) - 9).min(height - 30));
                fill_rect(&mut frame, width, (x, y, 40, 30), random.next() as u32);
            }
            Change::MostOfTheScreen => {
                let rows = height * 4 / 5;
                fill_rect(&mut frame, width, (0, random.below(height - rows + 1), width, rows), random.next() as u32);
            }
            Change::EveryValueLadder => {
                for (index, pixel) in frame.iter_mut().enumerate() {
                    let block = (index % width) / 8 + ((index / width) / 8) * width.div_ceil(8);
                    let (channel, value) = ((block / 256) % 3, (block % 256) as u32);
                    *pixel = 0xFF80_8080 & !(0xFF << (8 * channel)) | (value << (8 * channel));
                }
            }
            Change::LadderLowBits => {
                // 앞 장이 계단이다 — 짝 · 홀 짝을 둘 다 보게 블록 반은 최하위 비트를 뒤집고(0↔1) 반은 1을 더한다(1→2, 255→0).
                for (index, pixel) in frame.iter_mut().enumerate() {
                    let block = (index % width) / 8 + ((index / width) / 8) * width.div_ceil(8);
                    let channel = 8 * ((block / 256) % 3);
                    let value = (*pixel >> channel) & 0xFF;
                    let changed = if block % 2 == 0 { value ^ 1 } else { (value + 1) & 0xFF };
                    *pixel = *pixel & !(0xFF << channel) | (changed << channel);
                }
            }
        }
        frame
    }

    /// 문 P1: 장 201개 사슬(쌍 200)에서 GPU 지도 == CPU 화소 비교(칸까지), 되읽은 거울 == 지금 장. 이 PC 의 어댑터 전부 + WARP.
    fn the_gpu_map_matches_the_pixel_comparison(size: (u32, u32), seed: u64) {
        let devices = test_devices(false);
        assert!(devices.len() >= 2, "expected at least one adapter and WARP");
        for device in &devices {
            let mut rig = Rig::new(device, size);
            // 사슬에 큰 변화가 셋 이어지는 곳이 있다 — 여기서는 장마다 지도를 본다(쉬는 갈래는 따로 시험한다)
            rig.change_map.as_mut().expect("change map").pace = None;
            let mut random = XorShift(seed);
            let mut previous = vec![0u32; (size.0 * size.1) as usize];
            let mut frame: Vec<u32> = (0..previous.len()).map(|_| random.next() as u32).collect();
            let (mut strip_frames, mut whole_frames) = (0, 0);
            let mut strips = Vec::new();
            for index in 0..201 {
                let change = if index == 0 { Change::Nothing } else { CHANGES[(index - 1) % CHANGES.len()] };
                if index > 0 {
                    frame = next_frame(&previous, size, change, &mut random);
                }
                rig.upload(&device.context, &frame);
                let known = rig.read(&device.context).unwrap_or_else(|code| panic!("{}: {size:?} frame {index}: read failed ({code})", device.name));
                assert!(known, "{}: {size:?} frame {index} ({change:?}) fell back to a whole read", device.name);
                let map = rig.change_map.as_ref().expect("the GPU path stays on");
                let expected = dxgi_change_map_between(&previous, &frame, size);
                if map.words() != expected {
                    let at = map.words().iter().zip(&expected).position(|(a, b)| a != b).expect("the maps differ somewhere");
                    let words_per_row = map.words_per_row() as usize;
                    panic!("{}: {size:?} frame {index} ({change:?}): map differs at block row {}, word {}: gpu {:#010x} cpu {:#010x}", device.name, at / words_per_row, at % words_per_row, map.words()[at], expected[at]);
                }
                assert!(rgb_equal(&rig.staged, &frame), "{}: {size:?} frame {index} ({change:?}): the mirror differs from the frame", device.name);
                let area = change_map_strips(&expected, size, &mut strips);
                if area * 4 >= u64::from(size.0 * size.1) * 3 {
                    whole_frames += 1;
                } else if area > 0 {
                    strip_frames += 1;
                }
                std::mem::swap(&mut previous, &mut frame);
            }
            assert!(strip_frames > 0 && whole_frames > 0, "{}: the chain should read both strips ({strip_frames}) and whole frames ({whole_frames})", device.name);
            eprintln!("{}: {size:?} 200 pairs equal ({strip_frames} strip reads, {whole_frames} whole reads)", device.name);
        }
    }

    #[test]
    fn the_gpu_change_map_equals_the_pixel_comparison_at_1080p() {
        the_gpu_map_matches_the_pixel_comparison((1920, 1080), 0x1080);
    }

    #[test]
    fn the_gpu_change_map_equals_the_pixel_comparison_at_4k() {
        the_gpu_map_matches_the_pixel_comparison((3840, 2160), 0x2160);
    }

    #[test]
    fn the_gpu_change_map_equals_the_pixel_comparison_at_1366x768() {
        the_gpu_map_matches_the_pixel_comparison((1366, 768), 0x1366);
    }

    #[test]
    fn the_gpu_change_map_equals_the_pixel_comparison_at_1023x767() {
        the_gpu_map_matches_the_pixel_comparison((1023, 767), 0x1023);
    }

    #[test]
    fn the_self_test_passes_on_every_adapter_and_warp() {
        for device in test_devices(false) {
            let size = (64, 64);
            let current = create_dxgi_texture(&device.device, size, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_USAGE_DEFAULT, D3D11_BIND_SHADER_RESOURCE, false).expect("texture");
            if let Err(why) = DxgiChangeMap::open_checked(&device.device, &device.context, &current, size) {
                panic!("{}: {why}", device.name);
            }
        }
    }

    #[test]
    fn strips_cover_the_changed_blocks_of_each_tile_row_and_stop_at_the_screen_edge() {
        let size = (1023, 130);
        let mut previous = vec![0u32; 1023 * 130];
        let mut current = previous.clone();
        current[1022] = 1; // 오른쪽 끝 블록(127), 첫 타일 줄
        current[5 * 1023 + 300] = 1; // 블록 37, 첫 타일 줄
        current[129 * 1023] = 1; // 아래 끝 블록 줄(16), 셋째 타일 줄
        let words = dxgi_change_map_between(&previous, &current, size);
        let mut strips = Vec::new();
        let area = change_map_strips(&words, size, &mut strips);
        let boxes: Vec<_> = strips.iter().map(|s| (s.left, s.top, s.right, s.bottom)).collect();
        assert_eq!(boxes, [(296, 0, 1023, 8), (0, 128, 8, 130)]);
        assert_eq!(area, 727 * 8 + 8 * 2);
        previous.clone_from(&current);
        assert_eq!(change_map_strips(&dxgi_change_map_between(&previous, &current, size), size, &mut strips), 0);
        assert!(strips.is_empty());
    }

    /// 문 P3 ①: 판정 표.
    #[test]
    fn the_change_map_is_refused_for_other_encoders_software_adapters_and_unmeasured_vendors() {
        assert_eq!(dxgi_change_map_refusal(true, 0x10de, 0), None);
        assert_eq!(dxgi_change_map_refusal(true, 0x8086, 0), Some("not measured to be faster on this adapter vendor"));
        assert_eq!(dxgi_change_map_refusal(true, 0x1002, 0), Some("not measured to be faster on this adapter vendor"));
        assert_eq!(dxgi_change_map_refusal(false, 0x10de, 0), Some("the encoder is not the screen codec"));
        assert_eq!(dxgi_change_map_refusal(true, 0x10de, DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32), Some("software adapter"));
        assert_eq!(dxgi_change_map_refusal(true, CHANGE_MAP_MICROSOFT_VENDOR, 0), Some("software adapter"));
    }

    /// 문 P3 ②: 실제 WARP 장치가 내는 어댑터 설명을 판정이 거른다.
    #[test]
    fn a_real_warp_device_is_refused() {
        let (device, _) = create_device(None, D3D_DRIVER_TYPE_WARP, &[D3D_FEATURE_LEVEL_11_0]).expect("a WARP device");
        let (name, vendor, flags) = describe(&device);
        assert_eq!(dxgi_change_map_refusal(true, vendor, flags), Some("software adapter"), "{name}");
    }

    /// 문 P3 ③: 컴퓨트 셰이더(cs_5_0)를 못 쓰는 장치(기능 수준 10_0)에서는 만들기가 실패로 끝난다(패닉 없이) — 지금 길로 내려간다.
    #[test]
    fn a_device_without_compute_shader_5_cannot_make_the_change_map() {
        let (device, context) = create_device(None, D3D_DRIVER_TYPE_WARP, &[D3D_FEATURE_LEVEL_10_0]).expect("a feature level 10.0 WARP device");
        assert_eq!(unsafe { device.GetFeatureLevel() }, D3D_FEATURE_LEVEL_10_0);
        let size = (64, 64);
        let current = create_dxgi_texture(&device, size, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_USAGE_DEFAULT, D3D11_BIND_SHADER_RESOURCE, false).expect("texture");
        assert!(DxgiChangeMap::new(&device, &context, &current, size).is_err());
        assert!(DxgiChangeMap::open_checked(&device, &context, &current, size).is_err());
    }

    /// 문 P3 ④: 실행 중 지도 Map 이 실패하면 그 장은 통째로 읽고(지도 모름) 남은 캡쳐는 GPU 길 없이 같은 결과를 낸다.
    #[test]
    fn a_failing_map_reads_that_frame_whole_and_drops_the_gpu_path() {
        for device in test_devices(false) {
            let size = (1366, 768);
            let mut rig = Rig::new(&device, size);
            rig.change_map.as_mut().expect("change map").fail_map_in = Some(3);
            let mut random = XorShift(7);
            let mut frame: Vec<u32> = (0..size.0 * size.1).map(|_| random.next() as u32).collect();
            for index in 0..8 {
                frame = next_frame(&frame, size, CHANGES[1 + index % 10], &mut random);
                rig.upload(&device.context, &frame);
                let known = rig.read(&device.context).expect("the frame is read either way");
                assert_eq!(known, index < 3, "{}: frame {index}", device.name);
                assert_eq!(rig.change_map.is_some(), index < 3, "{}: frame {index}", device.name);
                assert!(rgb_equal(&rig.staged, &frame), "{}: frame {index}: the mirror differs from the frame", device.name);
            }
        }
    }

    /// 초기화 요청 뒤의 장은 통째로 읽어 거울을 다시 맞추고(지도 모름), 그다음 장의 지도도 맞다(셰이더가 `previous` 를 맞췄다).
    #[test]
    fn reading_whole_on_request_resyncs_the_mirror_and_keeps_the_next_map_right() {
        for device in test_devices(false) {
            let size = (1023, 767);
            let mut rig = Rig::new(&device, size);
            let mut random = XorShift(11);
            let first: Vec<u32> = (0..size.0 * size.1).map(|_| random.next() as u32).collect();
            rig.upload(&device.context, &first);
            assert_eq!(rig.read(&device.context), Ok(true));
            // 거울이 틀어진 것처럼 만든다 — 통째 읽기가 낫게 해야 한다.
            rig.staged.iter_mut().for_each(|pixel| *pixel = !*pixel);
            let second = next_frame(&first, size, Change::OnePixel, &mut random);
            rig.upload(&device.context, &second);
            rig.change_map.as_mut().expect("change map").read_whole_next();
            assert_eq!(rig.read(&device.context), Ok(false), "{}", device.name);
            assert!(rgb_equal(&rig.staged, &second), "{}: the whole read did not resync the mirror", device.name);
            let third = next_frame(&second, size, Change::RectAcrossTiles, &mut random);
            rig.upload(&device.context, &third);
            assert_eq!(rig.read(&device.context), Ok(true), "{}", device.name);
            assert_eq!(rig.change_map.as_ref().expect("change map").words(), dxgi_change_map_between(&second, &third, size), "{}", device.name);
            assert!(rgb_equal(&rig.staged, &third), "{}", device.name);
        }
    }

    /// 큰 변화 갈래의 표: 큰 변화가 셋 이어지면 쉬고, 쉬는 동안은 넓이를 모른 채 세기만 하고, 다시 보는 장의 넓이로 돌아갈지 정한다.
    #[test]
    fn the_change_map_pace_rests_after_large_changes_in_a_row_and_looks_again() {
        use ChangeMapPace::{Compare, Look, Rest};
        let screen = 1000u64;
        let (small, large, just_large, just_small) = (Some((10, screen)), Some((screen, screen)), Some((750, screen)), Some((749, screen)));
        let table = [
            (Compare { large_in_a_row: 0 }, small, Compare { large_in_a_row: 0 }),
            (Compare { large_in_a_row: 0 }, large, Compare { large_in_a_row: 1 }),
            (Compare { large_in_a_row: 1 }, just_large, Compare { large_in_a_row: 2 }),
            (Compare { large_in_a_row: 2 }, large, Rest { frames_left: CHANGE_MAP_REST_FRAMES }),
            (Compare { large_in_a_row: 2 }, just_small, Compare { large_in_a_row: 0 }),
            (Compare { large_in_a_row: 2 }, None, Compare { large_in_a_row: 2 }),
            (Rest { frames_left: CHANGE_MAP_REST_FRAMES }, None, Rest { frames_left: CHANGE_MAP_REST_FRAMES - 1 }),
            (Rest { frames_left: 2 }, None, Rest { frames_left: 1 }),
            (Rest { frames_left: 1 }, None, Look),
            (Look, small, Compare { large_in_a_row: 0 }),
            // 다시 보는 장의 넓이는 쉬기 전 장 대비 누적이라 쉬는 동안 스크롤 한 번만 있어도 크다 — 쉬기로 바로 가지 않고 다음 한 장의 넓이로 정한다
            (Look, large, Compare { large_in_a_row: CHANGE_MAP_LARGE_IN_A_ROW_TO_REST - 1 }),
            (Compare { large_in_a_row: CHANGE_MAP_LARGE_IN_A_ROW_TO_REST - 1 }, small, Compare { large_in_a_row: 0 }),
            (Look, None, Look),
        ];
        for (pace, changed, next) in table {
            assert_eq!(change_map_pace_after(pace, changed), next, "{pace:?} {changed:?}");
        }
        // 큰 변화만 이어지는 열: 셋 견주고, 쉬는 장, 다시 보는 장 하나와 견주는 장 하나, 다시 쉼
        let mut pace = CHANGE_MAP_PACE_START;
        let mut paths = String::new();
        for _ in 0..3 + CHANGE_MAP_REST_FRAMES as usize + 3 {
            paths.push(match pace {
                Compare { .. } => 'c',
                Rest { .. } => 'r',
                Look => 'l',
            });
            pace = change_map_pace_after(pace, if let Rest { .. } = pace { None } else { large });
        }
        assert_eq!(paths, format!("ccc{}lcr", "r".repeat(CHANGE_MAP_REST_FRAMES as usize)));
    }

    /// 쉬는 동안 GPU 의 앞 장이 낡는다. 다시 보는 장은 낡은 앞 장 대비 지도를 내지 않고(통째로 읽음) 셰이더로 앞 장을 맞춰, 그다음 장의 지도가
    /// 맞다. 쉬는 동안 바뀌었다가 다시 보는 장에서 원래 값으로 돌아온 블록이 낡은 지도로는 빠지는 꼴을 일부러 만든다.
    #[test]
    fn the_frame_after_a_rest_resyncs_the_gpu_copy_and_gives_no_stale_map() {
        for device in test_devices(false) {
            let size = (1366, 768);
            let mut rig = Rig::new(&device, size);
            let mut random = XorShift(0x5e57);
            let mut frame: Vec<u32> = (0..size.0 * size.1).map(|_| random.next() as u32).collect();
            let read = |rig: &mut Rig, frame: &[u32]| {
                rig.upload(&device.context, frame);
                let known = rig.read(&device.context).expect("read");
                assert!(rgb_equal(&rig.staged, frame), "{}: the mirror differs from the frame", device.name);
                known
            };
            // 첫 장(검정 대비)도 큰 변화다 — 작은 변화 한 장으로 셈을 비운다
            assert_eq!(read(&mut rig, &frame), true);
            frame = next_frame(&frame, size, Change::OnePixel, &mut random);
            assert_eq!(read(&mut rig, &frame), true);
            for index in 0..CHANGE_MAP_LARGE_IN_A_ROW_TO_REST {
                frame = next_frame(&frame, size, Change::WholeScreen, &mut random);
                assert_eq!(read(&mut rig, &frame), true, "{}: large frame {index} is still compared", device.name);
            }
            let last_compared = frame.clone();
            let (rect, other) = ((100, 100, 64, 40), (900, 500, 30, 30));
            for index in 0..CHANGE_MAP_REST_FRAMES {
                fill_rect(&mut frame, size.0 as usize, rect, 0x00AB_CDEF ^ index);
                fill_rect(&mut frame, size.0 as usize, other, 0x0012_3456 ^ index);
                assert_eq!(read(&mut rig, &frame), false, "{}: rest frame {index} reads whole", device.name);
            }
            // 다시 보는 장: 사각형을 쉬기 전 값으로 되돌린다 — 낡은 앞 장 대비로는 "안 바뀜"이다
            for row in (rect.1..rect.1 + rect.3).map(|y| y * size.0 as usize) {
                frame[row + rect.0..row + rect.0 + rect.2].copy_from_slice(&last_compared[row + rect.0..row + rect.0 + rect.2]);
            }
            let looked = frame.clone();
            assert_eq!(read(&mut rig, &frame), false, "{}: the look frame must not trust a map against the stale copy", device.name);
            // 다시 보는 장의 넓이가 작았다 — 다음 장은 견주고, 지도는 다시 보는 장 대비다(`other` 는 쉬기 전 값과 다르지만 바뀌지 않았다)
            frame = next_frame(&frame, size, Change::OnePixel, &mut random);
            assert_eq!(read(&mut rig, &frame), true, "{}", device.name);
            assert_eq!(rig.change_map.as_ref().expect("change map").words(), dxgi_change_map_between(&looked, &frame, size), "{}: the map after the look frame", device.name);
        }
    }

    /// 주기 감사: 지도로 읽은 장을 세다가 정해진 장에서 통째로 되읽어 거울과 견준다. 거울을 일부러 틀어 두면 감사 전까지는 띠 읽기가 그
    /// 자리를 안 고치고(감사만이 잡는다), 감사 장에서 거울이 낫고 GPU 길이 꺼져 그 뒤는 통째로 읽는다. 틀어지지 않았으면 감사가 길을 끄지 않는다.
    #[test]
    fn the_audit_catches_a_mirror_that_went_wrong_and_drops_the_gpu_path() {
        for device in test_devices(false) {
            let size = (1023, 767);
            let mut rig = Rig::new(&device, size);
            rig.change_map.as_mut().expect("change map").audit_every = 3;
            let mut random = XorShift(0xa0d17);
            let mut frame: Vec<u32> = (0..size.0 * size.1).map(|_| random.next() as u32).collect();
            rig.upload(&device.context, &frame);
            // 첫 장은 화면 전체가 바뀌어 통째로 읽는다 — 지도로 읽은 장으로 세지 않는다
            assert_eq!(rig.read(&device.context), Ok(true));
            let wrong_at = 700 * size.0 as usize + 900;
            for index in 1..=4 {
                frame = next_frame(&frame, size, Change::OnePixel, &mut random);
                rig.upload(&device.context, &frame);
                if index == 1 {
                    assert_eq!(rig.read(&device.context), Ok(true));
                    rig.staged[wrong_at] ^= 0x0000_0040;
                    continue;
                }
                let known = rig.read(&device.context).expect("read");
                match index {
                    2 => {
                        assert!(known, "{}", device.name);
                        assert!(!rgb_equal(&rig.staged, &frame), "{}: the strips should not have touched the spoilt pixel", device.name);
                    }
                    3 => {
                        assert!(!known && rig.change_map.is_none(), "{}: the audit should have dropped the GPU path", device.name);
                        assert!(rgb_equal(&rig.staged, &frame), "{}: the audit should have fixed the mirror", device.name);
                    }
                    _ => assert!(!known && rgb_equal(&rig.staged, &frame), "{}", device.name),
                }
            }
            // 틀어지지 않은 거울: 장마다 감사해도 길은 그대로다
            let mut rig = Rig::new(&device, size);
            rig.change_map.as_mut().expect("change map").audit_every = 1;
            rig.upload(&device.context, &frame);
            assert_eq!(rig.read(&device.context), Ok(true));
            for _ in 0..5 {
                frame = next_frame(&frame, size, Change::RectAcrossTiles, &mut random);
                rig.upload(&device.context, &frame);
                assert_eq!(rig.read(&device.context), Ok(true), "{}", device.name);
                assert!(rgb_equal(&rig.staged, &frame), "{}", device.name);
            }
        }
    }

    /// 개발 스위치 둘(WARP 에서도 켬 · 장마다 감사)은 출하 빌드에 없다: 이름은 결함 주입 모듈(피처 remote-fault-injection 일 때만 컴파일 —
    /// 메인 크레이트의 시험이 릴리스 설정에 그 피처가 없음을 지킨다)에만 있고, 그 모듈을 부르는 줄은 컴파일러가 피처 밖에서 거른다.
    /// 이름은 조각으로 둔다 — 통째로 쓰면 이 파일이 걸린다.
    #[test]
    fn the_change_map_development_switches_live_only_in_the_fault_injection_module() {
        let source_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let lib = std::fs::read_to_string(source_dir.join("lib.rs")).expect("lib.rs");
        let lines: Vec<&str> = lib.lines().map(str::trim).collect();
        let at = lines.iter().position(|line| *line == "mod capture_fault_injection;").expect("lib.rs declares the fault injection module");
        assert_eq!(lines[at - 1], "#[cfg(feature = \"remote-fault-injection\")]");
        // 접두사도 조각으로 — 메인 크레이트의 스위치 시험이 이 폴더에서 접두사 뒤에 바로 따옴표 · 중괄호가 오는 줄(조립한 이름)을 막는다
        let prefix = ["GPV", "REMOTE", ""].join("_");
        let names = [["CHANGE", "MAP", "FORCE"].join("_"), ["CHANGE", "MAP", "AUDIT", "EVERY", "FRAME"].join("_")];
        let mut defined = 0;
        for entry in std::fs::read_dir(&source_dir).expect("src") {
            let path = entry.expect("src entry").path();
            if path.extension().is_none_or(|extension| extension != "rs") {
                continue;
            }
            let text = std::fs::read_to_string(&path).expect("source");
            for name in &names {
                let literal = format!("\"{prefix}{name}\"");
                if text.contains(&literal) {
                    assert_eq!(path.file_name().and_then(|n| n.to_str()), Some("capture_fault_injection.rs"), "{} names {literal}", path.display());
                    defined += 1;
                }
            }
        }
        assert_eq!(defined, names.len(), "the switch names moved — update this test");
        // 쓰는 곳은 피처 cfg 바로 아래에서만 그 모듈을 부른다
        let windows_source = include_str!("capture_dxgi_windows.rs");
        let windows_lines: Vec<&str> = windows_source.lines().map(str::trim).collect();
        let uses: Vec<usize> = windows_lines.iter().enumerate().filter(|(_, line)| line.contains("capture_fault_injection::change_map")).map(|(index, _)| index).collect();
        assert!(!uses.is_empty());
        for index in uses {
            assert_eq!(windows_lines[index - 1], "#[cfg(feature = \"remote-fault-injection\")]", "capture_dxgi_windows.rs:{} uses a development switch outside the feature", index + 1);
        }
    }

    fn fnv1a64(bytes: &[u8]) -> u64 {
        bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, &byte| (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3))
    }

    /// 문 P4: 원본과 실린 바이트코드가 어긋나지 않게 — 빨개지면 .hlsl 머리의 fxc 명령으로 .dxbc 를 다시 만들고 상수를 고친다. 바이트코드의
    /// 행동은 위의 같음 시험이 어댑터마다 지킨다. 여기서는 다시 컴파일해 바이트를 견주지 않는다(fxc 판마다 바이트가 다를 수 있다) — 상수만 고치고
    /// .dxbc 를 안 만든 빈틈은 손으로 돌리는 `tests/change_map_rules.rs` 의 fxc 비교가 잡는다.
    #[test]
    fn rebuild_the_change_map_bytecode_when_its_hlsl_changes() {
        assert_eq!(fnv1a64(include_bytes!("capture_dxgi_change_map.hlsl")), CHANGE_MAP_SHADER_SOURCE_FNV, "rebuild capture_dxgi_change_map.dxbc with fxc (see the .hlsl header), then update the constant");
        assert_eq!(&CHANGE_MAP_SHADER[..4], b"DXBC");
    }

    /// 문 P4: 실행 중 셰이더 컴파일이 없다(컴파일러 기능을 켜지 않는다), 이 시험들은 화면을 복제하지 않는다.
    #[test]
    fn the_change_map_never_compiles_shaders_or_duplicates_the_screen() {
        let manifest = include_str!("../Cargo.toml");
        assert!(!manifest.contains("Direct3D_Fxc"), "the agent must not turn on the shader compiler bindings");
        let source = include_str!("capture_dxgi_change_map.rs");
        assert!(!source.contains(concat!("Duplicate", "Output")), "the change map and its tests must not duplicate a real screen");
    }

    // ───────────── 시간 탐침(문 P2) — 손으로 돌린다: cargo test … change_map_timing -- --ignored --nocapture ─────────────

    pub(crate) fn wait_for_idle_gpu(device: &ID3D11Device, context: &ID3D11DeviceContext) {
        let mut query: Option<ID3D11Query> = None;
        unsafe { device.CreateQuery(&D3D11_QUERY_DESC { Query: D3D11_QUERY_EVENT, MiscFlags: 0 }, Some(&mut query)) }.expect("event query");
        let query = query.expect("event query");
        unsafe { context.End(&query) };
        let mut done = 0i32;
        while done == 0 {
            unsafe { context.GetData(&query, Some((&mut done as *mut i32).cast()), 4, 0) }.expect("GetData");
        }
    }

    pub(crate) fn percentiles(mut samples: Vec<f64>) -> String {
        samples.sort_by(f64::total_cmp);
        let at = |q: f64| samples[((samples.len() - 1) as f64 * q).round() as usize];
        format!("p50 {:.3} ms  p90 {:.3} ms  (n={})", at(0.5), at(0.9), samples.len())
    }

    /// 장마다 `prepare(회차)` 로 `current` 를 다시 쓰고 GPU 가 빈 뒤 `read` 를 잰다. 되읽은 뒤에 건 GPU 일도 센다(끝에서 다시 기다림).
    fn time_reads(device: &TestDevice, rig: &mut Rig, rounds: usize, prepare: &dyn Fn(&ID3D11Texture2D, usize)) -> Vec<f64> {
        let mut samples = Vec::with_capacity(rounds);
        for round in 0..rounds {
            prepare(&rig.current, round);
            wait_for_idle_gpu(&device.device, &device.context);
            let started = std::time::Instant::now();
            rig.read(&device.context).expect("read");
            wait_for_idle_gpu(&device.device, &device.context);
            samples.push(started.elapsed().as_secs_f64() * 1000.0);
        }
        samples
    }

    /// 짝수 회차는 `b`, 홀수 회차는 `a` 를 `current` 로 복사한다.
    fn alternating<'a>(context: &'a ID3D11DeviceContext, a: &'a ID3D11Texture2D, b: &'a ID3D11Texture2D) -> impl Fn(&ID3D11Texture2D, usize) + 'a {
        move |current, round| unsafe { context.CopyResource(current, if round % 2 == 0 { b } else { a }) }
    }

    /// `base` 위에 `other` 의 상자들을 얹은 텍스처.
    fn texture_with_boxes(device: &TestDevice, size: (u32, u32), base: &ID3D11Texture2D, other: &ID3D11Texture2D, boxes: &[D3D11_BOX]) -> ID3D11Texture2D {
        let texture = create_dxgi_texture(&device.device, size, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_USAGE_DEFAULT, Default::default(), false).expect("texture");
        unsafe {
            device.context.CopyResource(&texture, base);
            for region in boxes {
                device.context.CopySubresourceRegion(&texture, 0, region.left, region.top, 0, other, 0, Some(region));
            }
        }
        texture
    }

    fn tiles(size: (u32, u32), fraction: f64, random: &mut XorShift) -> Vec<D3D11_BOX> {
        let (tiles_wide, tiles_high) = (size.0.div_ceil(64), size.1.div_ceil(64));
        let mut all: Vec<_> = (0..tiles_wide * tiles_high).collect();
        for index in (1..all.len()).rev() {
            all.swap(index, random.below(index + 1));
        }
        let count = ((all.len() as f64 * fraction).round() as usize).max(1);
        all[..count]
            .iter()
            .map(|tile| {
                let (x, y) = ((tile % tiles_wide) * 64, (tile / tiles_wide) * 64);
                D3D11_BOX { left: x, top: y, front: 0, right: (x + 64).min(size.0), bottom: (y + 64).min(size.1), back: 1 }
            })
            .collect()
    }

    #[test]
    #[ignore = "timing probe, run by hand with --ignored --nocapture"]
    fn change_map_timing_probe() {
        const ROUNDS: usize = 200;
        for device in test_devices(true) {
            for size in [(3840u32, 2160u32), (1920, 1080)] {
                let mut random = XorShift(5);
                let pixels = (size.0 * size.1) as usize;
                let mut rig = Rig::new(&device, size);
                rig.change_map.as_mut().expect("change map").pace = None;
                let frames: Vec<Vec<u32>> = (0..2).map(|_| (0..pixels).map(|_| random.next() as u32).collect()).collect();
                let sources: Vec<ID3D11Texture2D> = frames
                    .iter()
                    .map(|frame| {
                        let texture = create_dxgi_texture(&device.device, size, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_USAGE_DEFAULT, Default::default(), false).expect("source texture");
                        unsafe { device.context.UpdateSubresource(&texture, 0, None, frame.as_ptr().cast(), size.0 * 4, 0) };
                        texture
                    })
                    .collect();
                unsafe { device.context.CopyResource(&rig.current, &sources[0]) };
                rig.read(&device.context).expect("first read");
                let screen = [dxgi_whole_box(size)];
                let label = |what: &str| format!("{} {}x{} {what}", device.name, size.0, size.1);
                let report = |what: &str, samples: Vec<f64>| println!("{}: {}", label(what), percentiles(samples));
                // 실제 캡쳐처럼 장마다 GPU 복사로 다시 쓴다(`compose` — 화소가 같아도 텍스처는 새로 쓰인다). 짝수 회차라 늘 sources[0] 으로 끝난다.
                report("unchanged pixels (compare + map)", time_reads(&device, &mut rig, ROUNDS, &alternating(&device.context, &sources[0], &sources[0])));
                report("unchanged pixels, texture not rewritten (compare + map)", time_reads(&device, &mut rig, ROUNDS, &|_, _| {}));
                // 나눠 보기: 셰이더만(지도 Map 없이, GPU 가 끝날 때까지).
                let mut shader_only = Vec::with_capacity(ROUNDS);
                for _ in 0..ROUNDS {
                    wait_for_idle_gpu(&device.device, &device.context);
                    let started = std::time::Instant::now();
                    rig.change_map.as_ref().expect("change map").dispatch(&device.context);
                    wait_for_idle_gpu(&device.device, &device.context);
                    shader_only.push(started.elapsed().as_secs_f64() * 1000.0);
                }
                report("unchanged pixels, shader only (no map read)", shader_only);
                report("unchanged pixels, texture uploaded from the CPU (compare + map)", time_reads(&device, &mut rig, ROUNDS, &|current, _| unsafe { device.context.UpdateSubresource(current, 0, None, frames[0].as_ptr().cast(), size.0 * 4, 0) }));
                // 흩어진 타일의 곡선 — 큰 변화 갈래의 문턱(CHANGE_MAP_LARGE_QUARTERS)은 띠 넓이로 고르므로 띠 넓이도 적는다. 지금 길의
                // 통째 되읽기(아래 "current way, whole read only")보다 느려지는 띠 넓이가 문턱의 근거다.
                for fraction in [0.01, 0.05, 0.10, 0.20, 0.35, 0.50] {
                    let changed = texture_with_boxes(&device, size, &sources[0], &sources[1], &tiles(size, fraction, &mut random));
                    let samples = time_reads(&device, &mut rig, ROUNDS, &alternating(&device.context, &sources[0], &changed));
                    let area = change_map_strips(rig.change_map.as_ref().expect("change map").words(), size, &mut Vec::new());
                    report(&format!("{:.0}% tiles changed, strips {:.0}% of the screen (compare + map + strips)", fraction * 100.0, area as f64 * 100.0 / pixels as f64), samples);
                }
                // 타일 줄마다 양 끝 블록만 바뀐 최악 띠(띠 = 화면 폭 × 8줄)
                let worst: Vec<D3D11_BOX> = (0..size.1 / 64)
                    .flat_map(|t| [D3D11_BOX { left: 0, top: t * 64, front: 0, right: 8, bottom: t * 64 + 8, back: 1 }, D3D11_BOX { left: size.0 - 8, top: t * 64, front: 0, right: size.0, bottom: t * 64 + 8, back: 1 }])
                    .collect();
                let worst = texture_with_boxes(&device, size, &sources[0], &sources[1], &worst);
                report("worst strips (both ends of every tile row)", time_reads(&device, &mut rig, ROUNDS, &alternating(&device.context, &sources[0], &worst)));
                for (quarters, what) in [(5, "whole screen changed, strips"), (0, "whole screen changed, one CopyResource")] {
                    rig.change_map.as_mut().expect("change map").whole_copy_from_quarters = quarters;
                    report(what, time_reads(&device, &mut rig, ROUNDS, &alternating(&device.context, &sources[0], &sources[1])));
                }
                // 지금 방식: 통째 되읽기 + 거울과 CPU 비교(한 스레드), 화소 그대로인 장. 텍스처는 같은 식으로 다시 쓴다.
                let mut mirror = rig.staged.clone();
                let (mut read_only, mut samples) = (Vec::with_capacity(ROUNDS), Vec::with_capacity(ROUNDS));
                for _ in 0..ROUNDS {
                    unsafe { device.context.CopyResource(&rig.current, &sources[0]) };
                    wait_for_idle_gpu(&device.device, &device.context);
                    let started = std::time::Instant::now();
                    unsafe {
                        device.context.CopyResource(&rig.staging, &rig.current);
                        read_staging_boxes(&device.context, &rig.staging, &screen, dxgi_pixel_bytes_mut(&mut rig.staged), size.0 as usize * 4).expect("whole read");
                    }
                    read_only.push(started.elapsed().as_secs_f64() * 1000.0);
                    let words = dxgi_change_map_between(&mirror, &rig.staged, size);
                    samples.push(started.elapsed().as_secs_f64() * 1000.0);
                    assert!(words.iter().all(|&word| word == 0));
                    mirror.clone_from(&rig.staged);
                }
                report("current way, whole read only", read_only);
                report("current way (whole read + CPU compare, unchanged)", samples);
            }
        }
    }
}

#[cfg(test)]
#[path = "capture_dxgi_change_map_audit_tests.rs"]
mod equality_audit;
