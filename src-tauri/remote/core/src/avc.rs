//! avcC → WebCodecs `codec` 문자열(설계서 §6.5)과, 뷰어 net 이 영상 스트림에 거는 두 검사.
//!
//! 스트림 머리의 width/height 는 호스트가 적은 숫자일 뿐이다. 디코더가 따르는 해상도는 avcC 안의 SPS 이고,
//! 설정이 끝난 뒤에도 프레임에 SPS·PPS 를 끼우면 WebView 디코더가 오류 없이 해상도를 바꾼다(M0 V4 실측:
//! 1440p 로 설정한 디코더가 16000x16000 한 장에 RSS +553MB). 그래서 SPS 를 직접 읽고, 프레임마다 NAL 사슬을 걷는다.

use crate::wire::{VIDEO_HEIGHT_HARD_MAX, VIDEO_WIDTH_HARD_MAX};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AvcConfigError {
    TooShort { len: usize },
    UnsupportedVersion(u8),
}

impl std::fmt::Display for AvcConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooShort { len } => write!(f, "avcC of {len} bytes is too short to carry profile and level"),
            Self::UnsupportedVersion(version) => write!(f, "avcC configurationVersion {version} is not 1"),
        }
    }
}

impl std::error::Error for AvcConfigError {}

/// `avc1.PPCCLL` — avcC 의 프로파일 · 제약 플래그 · 레벨 바이트를 16진수로 잇는다.
pub fn avc_codec_string(avcc: &[u8]) -> Result<String, AvcConfigError> {
    if avcc.len() < 4 {
        return Err(AvcConfigError::TooShort { len: avcc.len() });
    }
    if avcc[0] != 1 {
        return Err(AvcConfigError::UnsupportedVersion(avcc[0]));
    }
    Ok(format!("avc1.{:02x}{:02x}{:02x}", avcc[1], avcc[2], avcc[3]))
}

const NAL_TYPE_SPS: u8 = 7;
const NAL_TYPE_PPS: u8 = 8;
const NAL_TYPE_SUBSET_SPS: u8 = 15;

/// 실제 avcC 는 40~61바이트다(x264 · nvenc · qsv 실측). 상한이 없으면 PPS 항목에 채운 바이트가 제어 메시지 상한(256KiB)까지
/// 영상 머리에 실려 GUI 로 간다.
pub const AVCC_MAX_BYTES: usize = 1024;

// SPS 허용 목록 — 호스트의 인코더가 실제로 내는 것만 받는다(§6.1: H.264 4:2:0 8비트). 실측(ffmpeg 8.0, 1080p testsrc2 와 M0 캡쳐):
//   libx264 veryfast·zerolatency = High, 참조 1 / ultrafast = Constrained Baseline, 1 / 프리셋 없음(medium) = High, 3
//   h264_nvenc p1·ull = `-profile:v high` 면 High 아니면 Main, 3 / h264_qsv low_delay_brc = High, 2
// 전부 chroma_format_idc 1 · 8비트다. amf · videotoolbox · VA 는 이 PC 에서 못 쟀다 — 하드웨어 인코더가 High 10 · 4:2:2 · 4:4:4 를
// 내는 것은 그 프로파일이나 10비트 · 4:4:4 픽셀 형식을 따로 청했을 때뿐이고(ffmpeg 8.0 의 `-h encoder=` 옵션 목록), 호스트의 인자는
// 8비트 4:2:0(nv12 · yuv420p)만 넣으므로 프로파일은 Baseline · Main · High 안이다. 참조 수는 M1b 가 그 후보를 넣을 때 avcC 를 아래
// 테스트의 벡터에 더해 견준다(넘으면 그 후보의 인자에 `-refs` 를 준다).
// 지금 호스트의 인코더는 Windows 의 Media Foundation 소프트웨어 MFT(High)와 macOS 의 VideoToolbox 다. 옛 판의 호스트는 하드웨어 MFT(NVIDIA
// 실측 High, 참조 1)와 OpenH264(Constrained Baseline, 참조 1)도 낸다 — 이 목록 안이다(DOCS/remote-native-capture-design.md §7 · §8).
// 이 밖의 프로파일은 디코더마다 SPS 문법 분기가 달라 같은 비트열이 다른 해상도로 읽힌다. 4:4:4 · 고비트 · 참조 16장은 해상도 상한
// 안에서도 디코더 버퍼를 수십 배로 만든다.
const AVC_PROFILE_BASELINE: u32 = 66;
const AVC_PROFILE_MAIN: u32 = 77;
const AVC_PROFILE_HIGH: u32 = 100;
/// 실측 최대 3 에 한 장의 여유.
pub const AVC_SPS_REF_FRAMES_MAX: u32 = 4;

/// SPS 가 말하는 그림 크기. `coded_*` 는 크롭 전 — 디코더가 실제로 잡는 버퍼라 상한은 이것으로도 본다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AvcPictureSize {
    pub width: u32,
    pub height: u32,
    pub coded_width: u32,
    pub coded_height: u32,
    /// VUI timing_info 에서. 없거나 240 을 넘으면 0(모름).
    pub fps: u32,
}

impl AvcPictureSize {
    /// 뷰어가 `Hello` 로 선언한 값과 절대 상한 안인가(§8.2). 크롭 전 크기는 매크로블록 한 줄(16px)까지만 더 클 수 있다
    /// — 1080p 의 실제 버퍼는 1088 줄이다.
    pub fn fits_viewer_limit(&self, max_width: u32, max_height: u32) -> bool {
        let max_width = max_width.min(VIDEO_WIDTH_HARD_MAX);
        let max_height = max_height.min(VIDEO_HEIGHT_HARD_MAX);
        self.width >= 1
            && self.height >= 1
            && self.width <= max_width
            && self.height <= max_height
            && self.coded_width <= max_width.next_multiple_of(16)
            && self.coded_height <= max_height.next_multiple_of(16)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AvcStreamShape {
    /// 프레임 안 NAL 길이 접두의 바이트 수(avcC 의 lengthSizeMinusOne + 1).
    pub nal_length_bytes: usize,
    /// SPS 가 여럿이면 항목마다 가장 큰 값 — PPS 가 어느 SPS 를 고르든 이 안이다.
    pub picture: AvcPictureSize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AvcBitstreamError {
    /// avcC 나 그 안의 SPS 가 중간에 끊겼거나 필드가 규격 밖이다. 두 목록 밖에 바이트가 있거나 항목이 그 목록의 NAL 이 아닌 것도.
    MalformedConfig,
    NoSps,
    UnsupportedNalLengthBytes(usize),
    ConfigTooLarge { len: usize },
    /// SPS 가 호스트의 인코더가 내지 않는 값을 선언한다(`AVC_SPS_REF_FRAMES_MAX` 위 주석).
    SpsNotAllowed { field: &'static str, value: u32 },
    /// 프레임의 NAL 길이 사슬이 프레임 끝과 맞지 않는다.
    BrokenNalChain { offset: usize },
    ParameterSetInFrame { nal_type: u8 },
    StartCodeInsideNal { offset: usize },
}

impl std::fmt::Display for AvcBitstreamError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::MalformedConfig => f.write_str("avcC is not a well-formed list of SPS and PPS (truncated, out of range, or carrying anything else)"),
            Self::NoSps => f.write_str("avcC carries no SPS"),
            Self::UnsupportedNalLengthBytes(bytes) => write!(f, "avcC declares a NAL length prefix of {bytes} bytes"),
            Self::ConfigTooLarge { len } => write!(f, "avcC of {len} bytes exceeds the {AVCC_MAX_BYTES} byte limit"),
            Self::SpsNotAllowed { field, value } => write!(f, "SPS declares {field}={value}, which no host encoder emits"),
            Self::BrokenNalChain { offset } => write!(f, "video frame NAL length chain breaks at byte {offset}"),
            Self::ParameterSetInFrame { nal_type } => write!(f, "video frame carries a parameter set (NAL type {nal_type})"),
            Self::StartCodeInsideNal { offset } => write!(f, "video frame carries a start code inside a NAL at byte {offset}"),
        }
    }
}

impl std::error::Error for AvcBitstreamError {}

/// avcC 를 끝까지 걸어 실제 해상도를 낸다. WebView 는 avcC 의 두 목록을 NAL 종류도 내용도 보지 않고 디코더에 넣는다 —
/// 그래서 SPS 목록만 읽으면 PPS 목록 · 꼬리 · 항목 안의 시작 코드 뒤에 숨긴 SPS 가 해상도 상한을 지나간다.
pub fn avc_stream_shape(avcc: &[u8]) -> Result<AvcStreamShape, AvcBitstreamError> {
    use AvcBitstreamError::{ConfigTooLarge, MalformedConfig, NoSps, UnsupportedNalLengthBytes};
    if avcc.len() > AVCC_MAX_BYTES {
        return Err(ConfigTooLarge { len: avcc.len() });
    }
    if avcc.len() < 6 || avcc[0] != 1 {
        return Err(MalformedConfig);
    }
    let nal_length_bytes = usize::from(avcc[4] & 3) + 1;
    if nal_length_bytes == 3 {
        return Err(UnsupportedNalLengthBytes(nal_length_bytes));
    }
    let sps_count = avcc[5] & 0x1f;
    let mut rest = &avcc[6..];
    let mut largest: Option<AvcPictureSize> = None;
    for _ in 0..sps_count {
        let (sps, after_sps) = split_avcc_parameter_set(rest)?;
        // 코덱 문자열(`avc_codec_string`)은 머리의 프로파일 바이트로 만든다 — 디코더를 고르는 값과 디코더가 읽는 값이 같아야 한다
        if sps.get(1) != Some(&avcc[1]) {
            return Err(MalformedConfig);
        }
        let size = sps_picture_size(sps)?;
        largest = Some(largest.map_or(size, |seen| AvcPictureSize {
            width: seen.width.max(size.width),
            height: seen.height.max(size.height),
            coded_width: seen.coded_width.max(size.coded_width),
            coded_height: seen.coded_height.max(size.coded_height),
            fps: seen.fps.max(size.fps),
        }));
        rest = after_sps;
    }
    let picture = largest.ok_or(NoSps)?;
    let (&pps_count, mut rest) = rest.split_first().ok_or(MalformedConfig)?;
    for _ in 0..pps_count {
        let (pps, after_pps) = split_avcc_parameter_set(rest)?;
        if pps.first().map(|header| header & 0x1f) != Some(NAL_TYPE_PPS) {
            return Err(MalformedConfig);
        }
        rest = after_pps;
    }
    // High 의 avcC 는 chroma_format · 비트 깊이 둘 · SPS 확장 수로 끝난다(ISO 14496-15 5.2.4.1.1) — SPS 허용 목록과 같은 값만 받는다
    let tail_is_allowed = match rest {
        [] => true,
        [chroma_format, bit_depth_luma_minus8, bit_depth_chroma_minus8, 0] => chroma_format & 3 == 1 && bit_depth_luma_minus8 & 7 == 0 && bit_depth_chroma_minus8 & 7 == 0,
        _ => false,
    };
    if !tail_is_allowed {
        return Err(MalformedConfig);
    }
    Ok(AvcStreamShape { nal_length_bytes, picture })
}

/// avcC 목록의 항목 `[u16 길이][NAL]` 하나를 떼어 낸다.
fn split_avcc_parameter_set(rest: &[u8]) -> Result<(&[u8], &[u8]), AvcBitstreamError> {
    use AvcBitstreamError::MalformedConfig;
    let (len, after_len) = rest.split_first_chunk::<2>().ok_or(MalformedConfig)?;
    let len = usize::from(u16::from_be_bytes(*len));
    if after_len.len() < len {
        return Err(MalformedConfig);
    }
    let (nal, after_nal) = after_len.split_at(len);
    if start_code_offset_inside_nal(nal).is_some() {
        return Err(MalformedConfig);
    }
    Ok((nal, after_nal))
}

/// NAL 안에서 `00 00` 뒤에 0x02 이하 바이트가 오는 자리. 규격을 지킨 인코더는 emulation prevention 때문에 이 모양을 내지 않는다
/// (x264 · nvenc · qsv 의 출력 4,800여 NAL 에서 0건). 디코더는 여기를 NAL 의 끝이나 새 NAL 의 시작으로 읽으므로, 이것을 두면
/// 길이 접두를 따라간 검사가 본 NAL 과 디코더가 읽는 NAL 이 갈린다.
fn start_code_offset_inside_nal(nal: &[u8]) -> Option<usize> {
    nal.windows(3).position(|window| window[0] == 0 && window[1] == 0 && window[2] <= 2)
}

/// AVCC 프레임의 NAL 길이 사슬을 끝까지 걷는다. 사슬이 프레임 끝과 맞지 않거나 SPS·PPS·subset SPS 가 끼어 있거나 NAL 안에
/// 시작 코드가 있으면 오류 — 뷰어 net 이 연결을 끊는다. ffmpeg 8.0 의 libx264·h264_nvenc 는 FLV 프레임에 이것들을 넣지 않는다(M0 실측).
pub fn check_avcc_frame_carries_no_parameter_sets(frame: &[u8], nal_length_bytes: usize) -> Result<(), AvcBitstreamError> {
    let mut offset = 0;
    while offset < frame.len() {
        let broken = AvcBitstreamError::BrokenNalChain { offset };
        let after_offset = &frame[offset..];
        let prefix = after_offset.get(..nal_length_bytes).ok_or(broken.clone())?;
        let nal_len = prefix.iter().fold(0usize, |len, byte| len << 8 | usize::from(*byte));
        let nal = after_offset[nal_length_bytes..].get(..nal_len).ok_or(broken)?;
        // 길이 0 인 NAL 은 종류가 없어 아무것도 싣지 못한다 — 건너뛴다
        if let Some(header) = nal.first() {
            let nal_type = header & 0x1f;
            if matches!(nal_type, NAL_TYPE_SPS | NAL_TYPE_PPS | NAL_TYPE_SUBSET_SPS) {
                return Err(AvcBitstreamError::ParameterSetInFrame { nal_type });
            }
        }
        if let Some(inside_nal) = start_code_offset_inside_nal(nal) {
            return Err(AvcBitstreamError::StartCodeInsideNal { offset: offset + nal_length_bytes + inside_nal });
        }
        offset += nal_length_bytes + nal_len;
    }
    Ok(())
}

const NAL_TYPE_IDR: u8 = 5;
const NAL_TYPE_AUD: u8 = 9;

/// 인코더가 낸 액세스 유닛 하나(Annex B)를 가른 결과. Debug 는 길이만 찍는다 — 화면 내용은 로그에 쓰지 않는다(§11.6).
#[derive(Clone, PartialEq, Eq)]
pub struct AnnexBAccessUnit {
    /// 이 유닛에 있던 SPS(7) · PPS(8) — 없으면 None. 여러 개면 마지막 것.
    pub sps: Option<Vec<u8>>,
    pub pps: Option<Vec<u8>>,
    /// IDR 슬라이스(5)가 있다.
    pub keyframe: bool,
    /// SPS · PPS · AUD 를 뗀 나머지 NAL 을 4바이트 빅엔디언 길이 접두로 이은 것. 남는 NAL 이 없으면 빈 Vec.
    pub avcc_frame: Vec<u8>,
}

impl std::fmt::Debug for AnnexBAccessUnit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "AnnexBAccessUnit(sps={:?} bytes, pps={:?} bytes, keyframe={}, {} bytes)",
            self.sps.as_ref().map(Vec::len),
            self.pps.as_ref().map(Vec::len),
            self.keyframe,
            self.avcc_frame.len()
        )
    }
}

/// Annex B 를 NAL 로 가른다. 시작 코드는 3바이트(`00 00 01`)로 찾는다 — 4바이트 코드의 앞 `00` 은 앞 NAL 의 trailing zero 로
/// 잘려 나간다. 시작 코드가 없으면 NAL 도 없다.
fn annexb_nals(annexb: &[u8]) -> Vec<&[u8]> {
    let mut starts = Vec::new();
    let mut at = 0;
    while at + 3 <= annexb.len() {
        if annexb[at..at + 3] == [0, 0, 1] {
            starts.push(at);
            at += 3;
        } else {
            at += 1;
        }
    }
    let mut nals = Vec::new();
    for (index, &start) in starts.iter().enumerate() {
        let nal = &annexb[start + 3..starts.get(index + 1).copied().unwrap_or(annexb.len())];
        // NAL 은 stop bit(1)로 끝나 0x00 으로 끝나지 않는다 — 끝의 0 은 다음 4바이트 코드의 앞 바이트이거나 인코더가 유닛
        // 뒤에 붙인 trailing zero 다. 마지막 NAL 도 같다: 떼지 않으면 프레임에 딸려 간다
        let nal = &nal[..nal.iter().rposition(|byte| *byte != 0).map_or(0, |last| last + 1)];
        if !nal.is_empty() {
            nals.push(nal);
        }
    }
    nals
}

pub fn annexb_access_unit_to_avcc(annexb: &[u8]) -> AnnexBAccessUnit {
    let mut unit = AnnexBAccessUnit { sps: None, pps: None, keyframe: false, avcc_frame: Vec::new() };
    for nal in annexb_nals(annexb) {
        match nal[0] & 0x1f {
            NAL_TYPE_SPS => unit.sps = Some(nal.to_vec()),
            NAL_TYPE_PPS => unit.pps = Some(nal.to_vec()),
            NAL_TYPE_AUD => {}
            nal_type => {
                unit.keyframe |= nal_type == NAL_TYPE_IDR;
                unit.avcc_frame.extend((nal.len() as u32).to_be_bytes());
                unit.avcc_frame.extend_from_slice(nal);
            }
        }
    }
    unit
}

/// avcC(configurationVersion 1, lengthSizeMinusOne 3, SPS 1개 · PPS 1개). High(100)는 규격이 요구하는 꼬리 확장 필드
/// (4:2:0 · 8비트 · 확장 없음)를 붙인다 — `avc_stream_shape` 가 허용하는 값과 같고 NVENC 가 내는 avcC 와 바이트가 같다.
pub fn avcc_from_parameter_sets(sps: &[u8], pps: &[u8]) -> Option<Vec<u8>> {
    if sps.len() < 4 {
        return None;
    }
    let (sps_len, pps_len) = (u16::try_from(sps.len()).ok()?, u16::try_from(pps.len()).ok()?);
    let mut avcc = vec![1, sps[1], sps[2], sps[3], 0xff, 0xe1];
    avcc.extend(sps_len.to_be_bytes());
    avcc.extend_from_slice(sps);
    avcc.push(1);
    avcc.extend(pps_len.to_be_bytes());
    avcc.extend_from_slice(pps);
    if u32::from(sps[1]) == AVC_PROFILE_HIGH {
        avcc.extend([0xfd, 0xf8, 0xf8, 0]);
    }
    Some(avcc)
}

fn sps_picture_size(nal: &[u8]) -> Result<AvcPictureSize, AvcBitstreamError> {
    let rbsp = sps_rbsp(nal)?;
    let mut bits = RbspBitReader { bytes: &rbsp, bit_pos: 0 };
    let (picture, _) = read_sps_before_vui(&mut bits)?;
    let fps = if bits.bit()? { vui_frames_per_second(&mut bits)? } else { 0 };
    Ok(AvcPictureSize { fps, ..picture })
}

/// 프레임 순서를 바꾸지 않는 인코더의 SPS 에 그 사실을 적는다(VUI `bitstream_restriction` — `max_num_reorder_frames` 0). VideoToolbox 는
/// 재정렬을 꺼도 이것을 적지 않는다. 없으면 디코더는 순서가 바뀔 수 있다고 보고 레벨이 허락하는 만큼(2016x1308 이면 10장) 쥐고 있다가
/// 내놓는다(Chrome 하드웨어 디코더 실측, 1512x982: 5장 · 177ms → 적은 뒤 0장 · 2ms). 뷰어는 그것을 "밀렸다"고 보고 새 실행을 청하므로
/// 맥 호스트의 캡쳐가 몇 초마다 다시 떴다(2026-12-16, v0.27.1).
/// None = 이미 적혀 있거나 이 파서가 모르는 모양이다 — 부르는 쪽은 원래 것을 쓴다.
pub fn sps_declaring_no_frame_reordering(nal: &[u8]) -> Option<Vec<u8>> {
    let rbsp = sps_rbsp(nal).ok()?;
    let mut bits = RbspBitReader { bytes: &rbsp, bit_pos: 0 };
    let (_, max_num_ref_frames) = read_sps_before_vui(&mut bits).ok()?;
    let vui_flag_at = bits.bit_pos;
    let mut out = RbspBitWriter::default();
    if bits.bit().ok()? {
        skip_vui_to_bitstream_restriction(&mut bits).ok()?;
        let restriction_flag_at = bits.bit_pos;
        if bits.bit().ok()? {
            return None;
        }
        out.copy_head(&rbsp, restriction_flag_at);
    } else {
        out.copy_head(&rbsp, vui_flag_at);
        // vui_parameters_present_flag, 그리고 그 안의 앞 여덟 항목(화면비 ~ pic_struct)은 전부 없음
        out.bits(1, 1);
        out.bits(0, 8);
    }
    out.bits(1, 1); // bitstream_restriction_flag
    out.bits(1, 1); // motion_vectors_over_pic_boundaries_flag
    // 앞의 넷은 이 항목이 없을 때 규격이 치는 값 그대로다(H.264 E.2.1) — 뜻이 달라지는 것은 뒤의 둘뿐이다
    for value in [2, 1, 16, 16] {
        out.ue(value); // max_bytes_per_pic_denom · max_bits_per_mb_denom · log2_max_mv_length_{horizontal,vertical}
    }
    out.ue(0); // max_num_reorder_frames
    out.ue(max_num_ref_frames.max(1)); // max_dec_frame_buffering — 참조 수보다 작을 수 없다
    out.bits(1, 1); // rbsp_stop_one_bit
    let mut rewritten = vec![nal[0]];
    push_with_emulation_prevention(&mut rewritten, &out.bytes);
    Some(rewritten)
}

fn sps_rbsp(nal: &[u8]) -> Result<Vec<u8>, AvcBitstreamError> {
    let (&header, escaped) = nal.split_first().ok_or(AvcBitstreamError::MalformedConfig)?;
    if header & 0x1f != NAL_TYPE_SPS {
        return Err(AvcBitstreamError::MalformedConfig);
    }
    Ok(remove_emulation_prevention_bytes(escaped))
}

/// SPS 를 `vui_parameters_present_flag` 바로 앞까지 읽는다. 돌려주는 것은 그림 크기(fps 0)와 max_num_ref_frames.
fn read_sps_before_vui(bits: &mut RbspBitReader<'_>) -> Result<(AvcPictureSize, u32), AvcBitstreamError> {
    use AvcBitstreamError::MalformedConfig;
    let not_allowed = |field: &'static str, value: u32| AvcBitstreamError::SpsNotAllowed { field, value };
    let profile_idc = bits.bits(8)?;
    if !matches!(profile_idc, AVC_PROFILE_BASELINE | AVC_PROFILE_MAIN | AVC_PROFILE_HIGH) {
        return Err(not_allowed("profile_idc", profile_idc));
    }
    bits.bits(16)?; // 제약 플래그 + level_idc
    bits.ue()?; // seq_parameter_set_id
    // 셋 중 High 만 chroma_format_idc 이하 필드를 갖는다(H.264 7.3.2.1.1). Baseline · Main 은 정의상 4:2:0 8비트다
    if profile_idc == AVC_PROFILE_HIGH {
        for (field, allowed) in [("chroma_format_idc", 1), ("bit_depth_luma_minus8", 0), ("bit_depth_chroma_minus8", 0)] {
            let value = bits.ue()?;
            if value != allowed {
                return Err(not_allowed(field, value));
            }
        }
        bits.bit()?; // qpprime_y_zero_transform_bypass_flag
        if bits.bit()? {
            for list in 0..8 {
                if bits.bit()? {
                    skip_scaling_list(bits, if list < 6 { 16 } else { 64 })?;
                }
            }
        }
    }
    bits.ue()?; // log2_max_frame_num_minus4
    match bits.ue()? {
        0 => {
            bits.ue()?; // log2_max_pic_order_cnt_lsb_minus4
        }
        1 => {
            bits.bit()?; // delta_pic_order_always_zero_flag
            bits.se()?; // offset_for_non_ref_pic
            bits.se()?; // offset_for_top_to_bottom_field
            let cycle_len = bits.ue()?;
            if cycle_len > 255 {
                return Err(MalformedConfig);
            }
            for _ in 0..cycle_len {
                bits.se()?;
            }
        }
        2 => {}
        _ => return Err(MalformedConfig),
    }
    let max_num_ref_frames = bits.ue()?;
    if max_num_ref_frames > AVC_SPS_REF_FRAMES_MAX {
        return Err(not_allowed("max_num_ref_frames", max_num_ref_frames));
    }
    bits.bit()?; // gaps_in_frame_num_value_allowed_flag
    let width_in_mbs = bits.ue()?.checked_add(1).ok_or(MalformedConfig)?;
    let height_in_map_units = bits.ue()?.checked_add(1).ok_or(MalformedConfig)?;
    let frame_mbs_only = bits.bit()?;
    if !frame_mbs_only {
        bits.bit()?; // mb_adaptive_frame_field_flag
    }
    bits.bit()?; // direct_8x8_inference_flag
    let mut crop = [0u32; 4]; // left · right · top · bottom
    if bits.bit()? {
        for side in &mut crop {
            *side = bits.ue()?;
        }
    }

    // 필드 부호화면 맵 유닛 하나가 두 줄이다
    let rows_per_map_unit = if frame_mbs_only { 1 } else { 2 };
    let coded_width = width_in_mbs.checked_mul(16).ok_or(MalformedConfig)?;
    let coded_height = height_in_map_units.checked_mul(16 * rows_per_map_unit).ok_or(MalformedConfig)?;
    // 4:2:0 의 크롭 단위(H.264 7.4.2.1.1)
    let (crop_unit_x, crop_unit_y) = (2, 2 * rows_per_map_unit);
    let cropped = |coded: u32, unit: u32, near: u32, far: u32| {
        let cut = near.checked_add(far)?.checked_mul(unit)?;
        coded.checked_sub(cut).filter(|left| *left >= 1)
    };
    let picture = AvcPictureSize {
        width: cropped(coded_width, crop_unit_x, crop[0], crop[1]).ok_or(MalformedConfig)?,
        height: cropped(coded_height, crop_unit_y, crop[2], crop[3]).ok_or(MalformedConfig)?,
        coded_width,
        coded_height,
        fps: 0,
    };
    Ok((picture, max_num_ref_frames))
}

/// VUI 를 `bitstream_restriction_flag` 바로 앞까지 지난다. HRD 항목이 있으면 거절한다 — 이 함수를 쓰는 인코더(VideoToolbox)는 내지 않는다.
fn skip_vui_to_bitstream_restriction(bits: &mut RbspBitReader<'_>) -> Result<(), AvcBitstreamError> {
    skip_vui_before_timing(bits)?;
    if bits.bit()? {
        bits.bits(32)?; // num_units_in_tick
        bits.bits(32)?; // time_scale
        bits.bit()?; // fixed_frame_rate_flag
    }
    let (nal_hrd, vcl_hrd) = (bits.bit()?, bits.bit()?);
    if nal_hrd || vcl_hrd {
        return Err(AvcBitstreamError::MalformedConfig);
    }
    bits.bit()?; // pic_struct_present_flag
    Ok(())
}

/// VUI 를 timing_info 까지만 읽는다(H.264 E.1.1). 그 뒤는 해상도와 무관하다.
fn vui_frames_per_second(bits: &mut RbspBitReader<'_>) -> Result<u32, AvcBitstreamError> {
    skip_vui_before_timing(bits)?;
    if !bits.bit()? {
        return Ok(0);
    }
    let num_units_in_tick = u64::from(bits.bits(32)?);
    let time_scale = u64::from(bits.bits(32)?);
    if num_units_in_tick == 0 {
        return Ok(0);
    }
    // time_scale 은 필드 단위라 프레임률의 두 배다. 29.97(60000/1001)이 29 가 되지 않게 반올림한다
    let fps = (time_scale + num_units_in_tick) / (2 * num_units_in_tick);
    Ok(if fps <= 240 { fps as u32 } else { 0 })
}

/// VUI 의 화면비 · 오버스캔 · 영상 신호 · 색차 위치 — `timing_info_present_flag` 바로 앞까지.
fn skip_vui_before_timing(bits: &mut RbspBitReader<'_>) -> Result<(), AvcBitstreamError> {
    const ASPECT_RATIO_EXTENDED_SAR: u32 = 255;
    if bits.bit()? && bits.bits(8)? == ASPECT_RATIO_EXTENDED_SAR {
        bits.bits(32)?; // sar_width + sar_height
    }
    if bits.bit()? {
        bits.bit()?; // overscan_appropriate_flag
    }
    if bits.bit()? {
        bits.bits(4)?; // video_format + video_full_range_flag
        if bits.bit()? {
            bits.bits(24)?; // colour_primaries · transfer_characteristics · matrix_coefficients
        }
    }
    if bits.bit()? {
        bits.ue()?;
        bits.ue()?; // chroma_sample_loc_type_{top,bottom}_field
    }
    Ok(())
}

fn skip_scaling_list(bits: &mut RbspBitReader<'_>, entries: usize) -> Result<(), AvcBitstreamError> {
    let (mut last_scale, mut next_scale) = (8i64, 8i64);
    for _ in 0..entries {
        if next_scale != 0 {
            next_scale = (last_scale + bits.se()? + 256).rem_euclid(256);
        }
        if next_scale != 0 {
            last_scale = next_scale;
        }
    }
    Ok(())
}

/// NAL 본문의 `00 00 03` 에서 03 을 뺀다(시작 코드와 겹치지 않게 인코더가 끼운 바이트).
fn remove_emulation_prevention_bytes(escaped: &[u8]) -> Vec<u8> {
    let mut rbsp = Vec::with_capacity(escaped.len());
    let mut zeros = 0;
    for &byte in escaped {
        if zeros >= 2 && byte == 3 {
            zeros = 0;
            continue;
        }
        zeros = if byte == 0 { zeros + 1 } else { 0 };
        rbsp.push(byte);
    }
    rbsp
}

/// `remove_emulation_prevention_bytes` 의 반대 — `00 00` 뒤의 0~3 앞에 03 을 끼운다.
fn push_with_emulation_prevention(nal: &mut Vec<u8>, rbsp: &[u8]) {
    let mut zeros = 0;
    for &byte in rbsp {
        if zeros >= 2 && byte <= 3 {
            nal.push(3);
            zeros = 0;
        }
        zeros = if byte == 0 { zeros + 1 } else { 0 };
        nal.push(byte);
    }
}

#[derive(Default)]
struct RbspBitWriter {
    bytes: Vec<u8>,
    bit_len: usize,
}

impl RbspBitWriter {
    /// `rbsp` 의 앞 `bit_count` 비트를 그대로 옮긴다(비어 있을 때만 부른다).
    fn copy_head(&mut self, rbsp: &[u8], bit_count: usize) {
        for at in 0..bit_count {
            self.bits(u32::from(rbsp[at / 8] >> (7 - at % 8) & 1), 1);
        }
    }

    fn bits(&mut self, value: u32, count: u32) {
        for shift in (0..count).rev() {
            if self.bit_len % 8 == 0 {
                self.bytes.push(0);
            }
            self.bytes[self.bit_len / 8] |= ((value >> shift & 1) as u8) << (7 - self.bit_len % 8);
            self.bit_len += 1;
        }
    }

    /// 부호 없는 지수 골롬 — 작은 값만 쓴다.
    fn ue(&mut self, value: u32) {
        let code = value + 1;
        let code_bits = 32 - code.leading_zeros();
        self.bits(0, code_bits - 1);
        self.bits(code, code_bits);
    }
}

struct RbspBitReader<'a> {
    bytes: &'a [u8],
    bit_pos: usize,
}

impl RbspBitReader<'_> {
    fn bit(&mut self) -> Result<bool, AvcBitstreamError> {
        let byte = self.bytes.get(self.bit_pos / 8).ok_or(AvcBitstreamError::MalformedConfig)?;
        let bit = byte >> (7 - self.bit_pos % 8) & 1;
        self.bit_pos += 1;
        Ok(bit == 1)
    }

    fn bits(&mut self, count: u32) -> Result<u32, AvcBitstreamError> {
        let mut value = 0u32;
        for _ in 0..count {
            value = value << 1 | u32::from(self.bit()?);
        }
        Ok(value)
    }

    /// 부호 없는 지수 골롬. 앞의 0 이 32개 이상이면 u32 에 들지 않는다 — 규격 안의 SPS 에는 없는 값이다.
    fn ue(&mut self) -> Result<u32, AvcBitstreamError> {
        let mut leading_zeros = 0;
        while !self.bit()? {
            leading_zeros += 1;
            if leading_zeros > 31 {
                return Err(AvcBitstreamError::MalformedConfig);
            }
        }
        Ok(((1u64 << leading_zeros) - 1 + u64::from(self.bits(leading_zeros)?)) as u32)
    }

    fn se(&mut self) -> Result<i64, AvcBitstreamError> {
        let code = i64::from(self.ue()?);
        Ok(if code % 2 == 1 { (code + 1) / 2 } else { -(code / 2) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flv::tests::{parse_flv_in_chunks, FLV_FIXTURE_8_FRAMES};
    use crate::flv::FlvVideoItem;
    use crate::wire::{RemoteVideoStreamHeader, VIEWER_MAX_HEIGHT_DEFAULT, VIEWER_MAX_WIDTH_DEFAULT};

    fn bytes_from_hex(hex: &str) -> Vec<u8> {
        (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect()
    }

    // 화면을 잡지 않고 만든 avcC 들(ffmpeg 8.0-essentials):
    //   ffmpeg -f lavfi -i testsrc2=size=<W>x<H>:rate=<R> -frames:v 2 -c:v libx264 -preset ultrafast -tune zerolatency
    //     -bf 0 -pix_fmt yuv420p -flvflags no_duration_filesize -f flv x.flv   → 첫 영상 태그(AVCPacketType 0)의 본문
    // 크기는 이 파서가 아니라 `ffprobe -show_entries stream=width,height` 로 읽은 것, fps 는 넣은 rate 다.
    // 다섯째 · 여섯째는 M0 캡쳐 스파이크가 2560x1600 화면에서 낸 것(h264_nvenc 60fps · libx264 30fps)의 avcC 다.
    // 끝 둘은 같은 testsrc2 1080p 를 하드웨어 인코더로: `-c:v h264_nvenc -preset p1 -tune ull`(프로파일 지정 없음 = Main) ·
    // `-vf format=nv12 -c:v h264_qsv -low_delay_brc 1 -async_depth 1`(SPS · PPS 의 NAL 머리가 0x27 · 0x28 이다).
    const AVCC_VECTORS: [(&str, u32, u32, u32, u32, u32); 8] = [
        ("0142c028ffe100196742c028da01e0089f970110000003001000000303c8f1832a01000468ce0fc8", 1920, 1080, 1920, 1088, 30),
        ("0142c034ffe100186742c034da004000486c0440000003004000000f23c60ca801000468ce0fc8", 4096, 2304, 4096, 2304, 30),
        ("0142c03cffe1001a6742c03cda0020000876c0440000030004000003007a3c2010a801000468ce0fc8", 8192, 4320, 8192, 4320, 15),
        ("0142c02affe100186742c02ada01581879bc0440000003004000001e23c60ca801000468ce0fc8", 1366, 768, 1376, 768, 60),
        (
            "01640033ffe1002a67640033ac2b200500193602d404341500000303e80001d4c0e000001e848000007a1200bbca23e3854901000468eb8f2cfdf8f800",
            2560,
            1600,
            2560,
            1600,
            60,
        ),
        ("01640032ffe1001c67640032acb40140064d80b5010d0240000003004000000f23c60ca801000468ef1f2cfdf8f800", 2560, 1600, 2560, 1600, 30),
        ("014d4028ffe10025674d402895900780227e5c04400000fa00003a9838000005b8d80001e8482ef288f8e1524001000468eb8f20", 1920, 1080, 1920, 1088, 30),
        ("01640028ffe1001b27640028ac2b603c0113f2e022000003000200000300793b43865c01000428ee3cb0fdf8f800", 1920, 1080, 1920, 1088, 30),
    ];

    fn push_bits(bits: &mut Vec<bool>, value: u32, count: u32) {
        for bit in (0..count).rev() {
            bits.push(value >> bit & 1 == 1);
        }
    }

    fn push_ue(bits: &mut Vec<bool>, value: u32) {
        let code = value + 1;
        let code_bits = 32 - code.leading_zeros();
        push_bits(bits, 0, code_bits - 1);
        push_bits(bits, code, code_bits);
    }

    /// 손으로 짠 1920x1088 SPS(POC 종류 2 · 크롭 · VUI 없음) — 허용 목록 밖의 값은 호스트의 인코더로 뽑을 수 없다.
    /// `chroma_and_bit_depths` = chroma_format_idc · bit_depth_luma_minus8 · bit_depth_chroma_minus8(그 필드를 쓸 때만 Some).
    fn handmade_sps(profile_idc: u32, chroma_and_bit_depths: Option<[u32; 3]>, max_num_ref_frames: u32) -> Vec<u8> {
        let mut bits = Vec::new();
        push_bits(&mut bits, profile_idc, 8);
        push_bits(&mut bits, 40, 16); // 제약 플래그 0 + level_idc 40
        push_ue(&mut bits, 0); // seq_parameter_set_id
        if let Some([chroma_format_idc, luma_depth_minus8, chroma_depth_minus8]) = chroma_and_bit_depths {
            push_ue(&mut bits, chroma_format_idc);
            if chroma_format_idc == 3 {
                bits.push(false); // separate_colour_plane_flag
            }
            push_ue(&mut bits, luma_depth_minus8);
            push_ue(&mut bits, chroma_depth_minus8);
            push_bits(&mut bits, 0, 2); // qpprime_y_zero_transform_bypass_flag · seq_scaling_matrix_present_flag
        }
        push_ue(&mut bits, 0); // log2_max_frame_num_minus4
        push_ue(&mut bits, 2); // pic_order_cnt_type
        push_ue(&mut bits, max_num_ref_frames);
        bits.push(false); // gaps_in_frame_num_value_allowed_flag
        push_ue(&mut bits, 1920 / 16 - 1);
        push_ue(&mut bits, 1088 / 16 - 1);
        push_bits(&mut bits, 0b1100, 4); // frame_mbs_only · direct_8x8_inference · 크롭 없음 · VUI 없음
        bits.push(true); // rbsp_stop_one_bit
        let mut nal = vec![0x67];
        for byte_bits in bits.chunks(8) {
            let byte = byte_bits.iter().enumerate().fold(0u8, |byte, (index, bit)| byte | u8::from(*bit) << (7 - index));
            if nal.ends_with(&[0, 0]) && byte <= 3 {
                nal.push(3);
            }
            nal.push(byte);
        }
        nal
    }

    /// SPS 하나 · PPS 하나짜리 avcC. 머리의 프로파일 · 제약 · 레벨은 SPS 의 것 그대로다(ffmpeg 의 FLV 먹서가 그렇게 쓴다).
    fn avcc_with_sps(sps: &[u8]) -> Vec<u8> {
        let mut avcc = vec![1, sps[1], sps[2], sps[3], 0xff, 0xe1];
        avcc.extend((sps.len() as u16).to_be_bytes());
        avcc.extend(sps);
        avcc.extend([1, 0, 4, 0x68, 0xce, 0x0f, 0xc8]);
        avcc
    }

    fn fixture_avcc_and_frames() -> (Vec<u8>, Vec<Vec<u8>>) {
        let mut items = parse_flv_in_chunks(FLV_FIXTURE_8_FRAMES, 4096).into_iter();
        let Some(FlvVideoItem::AvcConfig(avcc)) = items.next() else { panic!("첫 항목이 avcC 가 아니다") };
        let frames = items
            .map(|item| match item {
                FlvVideoItem::Frame { data, .. } => data,
                FlvVideoItem::AvcConfig(_) => panic!("avcC 가 둘이다"),
                FlvVideoItem::ScreenConfig(_) => panic!("고정 파일은 H.264 다"),
                FlvVideoItem::CursorShape(_) => panic!("고정 파일에 커서 모양이 있다"),
            })
            .collect();
        (avcc, frames)
    }

    #[test]
    fn avcc_maps_to_avc1_codec_string() {
        let items = parse_flv_in_chunks(FLV_FIXTURE_8_FRAMES, 4096);
        let FlvVideoItem::AvcConfig(avcc) = &items[0] else { panic!("첫 항목이 avcC 가 아니다") };
        // libx264 기본 = High(0x64), 320x240@10 = 레벨 1.1(0x0b) — ffprobe 의 profile=High · level=11 과 같다
        assert_eq!(avc_codec_string(avcc).unwrap(), "avc1.64000b");
        assert_eq!(avc_codec_string(&[1, 0x42, 0xe0, 0x1e]).unwrap(), "avc1.42e01e");
        assert_eq!(avc_codec_string(&[1, 0x64, 0x00]), Err(AvcConfigError::TooShort { len: 3 }));
        assert_eq!(avc_codec_string(&[0, 0x64, 0x00, 0x0b]), Err(AvcConfigError::UnsupportedVersion(0)));
    }

    #[test]
    fn sps_inside_avcc_gives_the_real_picture_size() {
        let (fixture_avcc, _) = fixture_avcc_and_frames();
        // flv.rs 의 고정 파일: 320x240@10, 크롭 없음
        assert_eq!(
            avc_stream_shape(&fixture_avcc),
            Ok(AvcStreamShape { nal_length_bytes: 4, picture: AvcPictureSize { width: 320, height: 240, coded_width: 320, coded_height: 240, fps: 10 } })
        );
        for (hex, width, height, coded_width, coded_height, fps) in AVCC_VECTORS {
            let shape = avc_stream_shape(&bytes_from_hex(hex)).unwrap();
            assert_eq!(shape, AvcStreamShape { nal_length_bytes: 4, picture: AvcPictureSize { width, height, coded_width, coded_height, fps } }, "{width}x{height}");
        }
    }

    #[test]
    fn picture_size_limit_follows_the_sps_not_the_stream_header() {
        let size_of = |index: usize| avc_stream_shape(&bytes_from_hex(AVCC_VECTORS[index].0)).unwrap().picture;
        let (full_hd, wide_4k, wide_8k) = (size_of(0), size_of(1), size_of(2));
        // 1080p 의 크롭 전 높이 1088 은 상한 1080 을 넘지만 매크로블록 한 줄 안이다
        assert!(full_hd.fits_viewer_limit(1920, 1080));
        assert!(!full_hd.fits_viewer_limit(1919, 1080));
        assert!(!full_hd.fits_viewer_limit(1920, 1079));
        assert!(!wide_4k.fits_viewer_limit(VIEWER_MAX_WIDTH_DEFAULT, VIEWER_MAX_HEIGHT_DEFAULT));
        assert!(wide_4k.fits_viewer_limit(4096, 2304));
        // 뷰어가 무엇을 선언하든 절대 상한(7680x4320)이 이긴다
        assert!(!wide_8k.fits_viewer_limit(u32::MAX, u32::MAX));
        // 크롭으로 작게 보이게 해도 버퍼 크기가 걸린다
        assert!(!AvcPictureSize { width: 320, height: 240, coded_width: 16_000, coded_height: 16_000, fps: 0 }.fits_viewer_limit(3840, 2160));

        // 머리의 숫자만 보면 통과한다 — 그래서 머리를 믿지 않는다
        let lying_header = RemoteVideoStreamHeader {
            run_id: 1,
            display_id: 0,
            width: 1280,
            height: 720,
            fps: 30,
            rung: 0,
            boost: false,
            view: 0,
            avcc: RemoteVideoStreamHeader::encode_avcc(&bytes_from_hex(AVCC_VECTORS[2].0)),
            screen: None,
        };
        assert!(lying_header.fits_viewer_limit(VIEWER_MAX_WIDTH_DEFAULT, VIEWER_MAX_HEIGHT_DEFAULT));
        let real = avc_stream_shape(&lying_header.avcc_bytes().unwrap()).unwrap().picture;
        assert!(!real.fits_viewer_limit(VIEWER_MAX_WIDTH_DEFAULT, VIEWER_MAX_HEIGHT_DEFAULT));
    }

    #[test]
    fn several_sps_report_the_largest_and_broken_avcc_is_rejected() {
        let small = bytes_from_hex(AVCC_VECTORS[0].0);
        let large = bytes_from_hex(AVCC_VECTORS[2].0);
        let sps_of = |avcc: &[u8]| avcc[6..8 + usize::from(u16::from_be_bytes([avcc[6], avcc[7]]))].to_vec();
        // 작은 SPS 뒤에 큰 SPS 를 숨긴 avcC
        let mut two = vec![1, 0x42, 0xc0, 0x28, 0xff, 0xe2];
        two.extend(sps_of(&small));
        two.extend(sps_of(&large));
        two.extend([1, 0, 4, 0x68, 0xce, 0x0f, 0xc8]);
        let picture = avc_stream_shape(&two).unwrap().picture;
        assert_eq!((picture.width, picture.height, picture.coded_height, picture.fps), (8192, 4320, 4320, 30));

        // 어디서 잘라도 패닉 없이 거절한다 — SPS 만 있고 PPS 목록이 없는 것도 avcC 가 아니다
        for cut in 0..small.len() {
            assert_eq!(avc_stream_shape(&small[..cut]), Err(AvcBitstreamError::MalformedConfig), "cut at {cut}");
        }
        assert!(avc_stream_shape(&small).is_ok());

        let mut no_sps = small.clone();
        no_sps[5] = 0xe0;
        assert_eq!(avc_stream_shape(&no_sps), Err(AvcBitstreamError::NoSps));
        let mut three_byte_lengths = small.clone();
        three_byte_lengths[4] = 0xfe;
        assert_eq!(avc_stream_shape(&three_byte_lengths), Err(AvcBitstreamError::UnsupportedNalLengthBytes(3)));
        // SPS 자리에 PPS 를 넣은 것
        let mut pps_as_sps = small.clone();
        pps_as_sps[8] = 0x68;
        assert_eq!(avc_stream_shape(&pps_as_sps), Err(AvcBitstreamError::MalformedConfig));
        // 앞의 0 이 끝없이 이어지는 지수 골롬(0 은 emulation prevention 을 끼워야 NAL 안에 들어간다)
        let mut zeros = small[..9].to_vec();
        zeros[7] = 28;
        zeros.extend([0x42, 0xc0, 0x28]);
        zeros.extend([0, 0, 3].repeat(8));
        zeros.extend([1, 0, 4, 0x68, 0xce, 0x0f, 0xc8]);
        assert_eq!(avc_stream_shape(&zeros), Err(AvcBitstreamError::MalformedConfig));
    }

    #[test]
    fn sps_hidden_in_the_pps_list_or_behind_a_parameter_set_is_rejected() {
        use AvcBitstreamError::MalformedConfig;
        let small = bytes_from_hex(AVCC_VECTORS[0].0);
        let large = bytes_from_hex(AVCC_VECTORS[2].0);
        let sps_of = |avcc: &[u8]| avcc[8..8 + usize::from(u16::from_be_bytes([avcc[6], avcc[7]]))].to_vec();
        let item = |nal: &[u8]| [&(nal.len() as u16).to_be_bytes()[..], nal].concat();
        let (small_sps, large_sps) = (sps_of(&small), sps_of(&large));
        let head = [1, 0x42, 0xc0, 0x28, 0xff, 0xe1];
        let pps = [0x68, 0xce, 0x0f, 0xc8];

        // SPS 목록에는 1080p 하나, PPS 목록의 첫 항목이 8192x4320 SPS — WebView 는 목록의 NAL 종류를 보지 않고 디코더에 넣는다
        let in_pps_list = [&head[..], &item(&small_sps), &[2], &item(&large_sps), &item(&pps)].concat();
        assert_eq!(avc_stream_shape(&in_pps_list), Err(MalformedConfig));
        // SPS 항목의 뒤(파서가 읽기를 멈춘 VUI 다음)에 시작 코드와 SPS 를 붙이고 길이를 늘렸다
        let behind_sps = [&head[..], &item(&[&small_sps[..], &[0, 0, 1], &large_sps].concat()), &[1], &item(&pps)].concat();
        assert_eq!(avc_stream_shape(&behind_sps), Err(MalformedConfig));
        // PPS 항목의 뒤에 붙여도 같다(시작 코드 4바이트)
        let behind_pps = [&head[..], &item(&small_sps), &[1], &item(&[&pps[..], &[0, 0, 0, 1], &large_sps].concat())].concat();
        assert_eq!(avc_stream_shape(&behind_pps), Err(MalformedConfig));
        // 목록이 끝난 뒤의 꼬리
        for tail in [&[0u8][..], &[0, 0, 1, 0x67], &[0xfd, 0xf8, 0xf8, 0, 0]] {
            assert_eq!(avc_stream_shape(&[&small[..], tail].concat()), Err(MalformedConfig), "tail {tail:?}");
        }

        // High 의 avcC 에는 chroma_format · 비트 깊이 둘 · SPS 확장 수가 붙는다 — 4:2:0 8비트 · 확장 0개일 때만 받는다
        let high = bytes_from_hex(AVCC_VECTORS[5].0);
        assert!(high.ends_with(&[0xfd, 0xf8, 0xf8, 0]) && avc_stream_shape(&high).is_ok());
        for (from_end, value) in [(4, 0xff), (3, 0xfa), (2, 0xf9), (1, 1)] {
            let mut bad_tail = high.clone();
            let at = bad_tail.len() - from_end;
            bad_tail[at] = value;
            assert_eq!(avc_stream_shape(&bad_tail), Err(MalformedConfig), "tail byte -{from_end} = {value:#x}");
        }
    }

    #[test]
    fn only_the_sps_values_a_host_encoder_emits_are_accepted() {
        let size = |sps: Vec<u8>| avc_stream_shape(&avcc_with_sps(&sps)).map(|shape| (shape.picture.width, shape.picture.coded_height));
        let not_allowed = |field, value| Err(AvcBitstreamError::SpsNotAllowed { field, value });
        const YUV420_8BIT: Option<[u32; 3]> = Some([1, 0, 0]);
        // Baseline · Main 에는 chroma · 비트 깊이 필드가 없다(정의상 4:2:0 8비트)
        for allowed in [handmade_sps(66, None, 1), handmade_sps(77, None, 3), handmade_sps(100, YUV420_8BIT, 0), handmade_sps(100, YUV420_8BIT, AVC_SPS_REF_FRAMES_MAX)] {
            assert_eq!(size(allowed), Ok((1920, 1088)));
        }
        // High 10 · 4:2:2 · 4:4:4 계열 · Extended · 스케일러블/멀티뷰 — 뒤의 넷(139 · 134 · 135 · 144)은 파서마다 chroma 필드를 읽는지가 갈린다
        for profile_idc in [110, 122, 244, 44, 88, 83, 86, 118, 128, 138, 139, 134, 135, 144] {
            assert_eq!(size(handmade_sps(profile_idc, YUV420_8BIT, 1)), not_allowed("profile_idc", profile_idc));
            assert_eq!(size(handmade_sps(profile_idc, None, 1)), not_allowed("profile_idc", profile_idc));
        }
        for chroma_format_idc in [0, 2, 3] {
            assert_eq!(size(handmade_sps(100, Some([chroma_format_idc, 0, 0]), 1)), not_allowed("chroma_format_idc", chroma_format_idc));
        }
        assert_eq!(size(handmade_sps(100, Some([1, 2, 0]), 1)), not_allowed("bit_depth_luma_minus8", 2));
        assert_eq!(size(handmade_sps(100, Some([1, 0, 4]), 1)), not_allowed("bit_depth_chroma_minus8", 4));
        for max_num_ref_frames in [AVC_SPS_REF_FRAMES_MAX + 1, 16] {
            assert_eq!(size(handmade_sps(100, YUV420_8BIT, max_num_ref_frames)), not_allowed("max_num_ref_frames", max_num_ref_frames));
            assert_eq!(size(handmade_sps(66, None, max_num_ref_frames)), not_allowed("max_num_ref_frames", max_num_ref_frames));
        }

        // 머리의 프로파일 바이트(= 코덱 문자열)와 SPS 가 다르면 디코더를 고르는 값과 디코더가 읽는 값이 갈린다
        let mut head_says_high = avcc_with_sps(&handmade_sps(66, None, 1));
        head_says_high[1] = 100;
        assert_eq!(avc_stream_shape(&head_says_high), Err(AvcBitstreamError::MalformedConfig));
    }

    #[test]
    fn an_avcc_padded_past_its_size_limit_is_rejected() {
        let sps = handmade_sps(100, Some([1, 0, 0]), 1);
        // 종류가 PPS 이고 시작 코드도 없는 채움 — 모양 검사는 전부 지난다
        let padded_pps = [&[0x68u8][..], &[0xff; AVCC_MAX_BYTES]].concat();
        let mut avcc = vec![1, sps[1], sps[2], sps[3], 0xff, 0xe1];
        avcc.extend((sps.len() as u16).to_be_bytes());
        avcc.extend(&sps);
        avcc.push(1);
        avcc.extend((padded_pps.len() as u16).to_be_bytes());
        avcc.extend(&padded_pps);
        assert_eq!(avc_stream_shape(&avcc), Err(AvcBitstreamError::ConfigTooLarge { len: avcc.len() }));
        // 실제 인코더의 것은 상한의 십분의 일도 안 된다
        assert!(AVCC_VECTORS.iter().all(|vector| vector.0.len() / 2 <= AVCC_MAX_BYTES / 10));
    }

    #[test]
    fn frames_with_parameter_sets_or_a_broken_nal_chain_are_rejected() {
        let (_, frames) = fixture_avcc_and_frames();
        assert_eq!(frames.len(), 8);
        // x264 의 첫 키프레임은 SEI(6) + IDR(5) — 파라미터 세트가 없다
        for frame in &frames {
            assert_eq!(check_avcc_frame_carries_no_parameter_sets(frame, 4), Ok(()));
        }
        for (nal_type, header) in [(7u8, 0x67u8), (8, 0x68), (15, 0x6f)] {
            let mut smuggled = frames[1].clone();
            smuggled.extend([0, 0, 0, 2, header, 0x42]);
            assert_eq!(check_avcc_frame_carries_no_parameter_sets(&smuggled, 4), Err(AvcBitstreamError::ParameterSetInFrame { nal_type }));
            // 맨 앞에 끼워도 같다
            let mut leading = vec![0, 0, 0, 2, header, 0x42];
            leading.extend(&frames[1]);
            assert_eq!(check_avcc_frame_carries_no_parameter_sets(&leading, 4), Err(AvcBitstreamError::ParameterSetInFrame { nal_type }));
        }
        // 길이가 프레임 끝을 넘는다 · 길이 접두가 중간에 끊긴다
        assert_eq!(check_avcc_frame_carries_no_parameter_sets(&[0, 0, 0, 9, 0x65, 1], 4), Err(AvcBitstreamError::BrokenNalChain { offset: 0 }));
        let mut dangling = frames[1].clone();
        dangling.extend([0, 0]);
        assert_eq!(check_avcc_frame_carries_no_parameter_sets(&dangling, 4), Err(AvcBitstreamError::BrokenNalChain { offset: frames[1].len() }));
        // 길이 접두 2바이트 · 길이 0 인 NAL
        assert_eq!(check_avcc_frame_carries_no_parameter_sets(&[0, 1, 0x65, 0, 0, 0, 2, 0x41, 9], 2), Ok(()));
        assert_eq!(check_avcc_frame_carries_no_parameter_sets(&[0, 1, 0x65, 0, 1, 0x67], 2), Err(AvcBitstreamError::ParameterSetInFrame { nal_type: 7 }));
        assert_eq!(check_avcc_frame_carries_no_parameter_sets(&[], 4), Ok(()));
    }

    const OPENH264_AVCC: &str = "0142c028ffe100136742c0288c680780227e59a80808083c2211a801000468ce3c80";
    const OPENH264_SPS: &str = "6742c0288c680780227e59a80808083c2211a8";
    const NVENC_4K_AVCC: &str = "01640034ffe1001d67640034ac2b401e0021f602d404040500000303e80001d4c00f1c2aa001000468ee3cb0fdf8f800";

    #[test]
    fn avcc_is_rebuilt_from_parameter_sets_byte_for_byte() {
        let (sps, pps) = (bytes_from_hex(OPENH264_SPS), bytes_from_hex("68ce3c80"));
        let avcc = avcc_from_parameter_sets(&sps, &pps).unwrap();
        assert_eq!(avcc, bytes_from_hex(OPENH264_AVCC));
        let picture = avc_stream_shape(&avcc).unwrap().picture;
        assert_eq!((picture.width, picture.height, picture.coded_width, picture.coded_height), (1920, 1080, 1920, 1088));

        // High 는 꼬리 확장 필드까지 NVENC 의 avcC 와 같다 — 꼬리가 있어도 shape 가 3840x2160 을 준다
        let nvenc = bytes_from_hex(NVENC_4K_AVCC);
        let (sps, pps) = (&nvenc[8..8 + 29], &nvenc[8 + 29 + 3..8 + 29 + 3 + 4]);
        assert_eq!(pps, [0x68, 0xee, 0x3c, 0xb0]);
        let rebuilt = avcc_from_parameter_sets(sps, pps).unwrap();
        assert_eq!(rebuilt, nvenc);
        let picture = avc_stream_shape(&rebuilt).unwrap().picture;
        assert_eq!((picture.width, picture.height), (3840, 2160));
        // 꼬리가 없어도 shape 는 통과한다(허용 꼬리는 비어 있거나 4바이트뿐) — 붙이는 것은 규격을 따르기 위해서다
        assert!(avc_stream_shape(&nvenc[..nvenc.len() - 4]).is_ok());

        assert_eq!(avcc_from_parameter_sets(&[0x67, 0x42, 0xc0], &pps), None);
        assert_eq!(avcc_from_parameter_sets(&sps, &vec![0x68; 0x1_0000]), None);
        assert_eq!(avcc_from_parameter_sets(&vec![0x67; 0x1_0000], &pps), None);
    }

    /// 손으로 푼 답과 견준다: 재정렬 제한이 붙고, 그 앞의 비트 · 해상도 · fps 는 그대로다.
    #[test]
    fn a_videotoolbox_sps_gains_the_no_reordering_declaration_and_nothing_else_changes() {
        // VideoToolbox(macOS 27.2) 가 낸 SPS: 2016x1308 30fps 4000k · 1512x982 15fps 1500k — VUI 는 있고 bitstream_restriction 은 없다
        for (hex, width, height) in [("27640032ac56807e0297ee6a02020204", 2016, 1308), ("27640028ac56805f07de59a6a020202040", 1512, 982)] {
            let sps = bytes_from_hex(hex);
            let rewritten = sps_declaring_no_frame_reordering(&sps).unwrap();
            let (before, after) = (sps_picture_size(&sps).unwrap(), sps_picture_size(&rewritten).unwrap());
            assert_eq!((after.width, after.height), (width, height));
            assert_eq!(before, after);
            assert_eq!(restriction_of(&rewritten), Some((0, 1)), "max_num_reorder_frames · max_dec_frame_buffering");
            assert_eq!(restriction_of(&sps), None);
            // 두 번 고치지 않는다
            assert_eq!(sps_declaring_no_frame_reordering(&rewritten), None);
            // 뷰어의 검사를 그대로 지난다
            assert!(avc_stream_shape(&avcc_from_parameter_sets(&rewritten, &[0x28, 0xee, 0x3c, 0xb0]).unwrap()).is_ok());
        }
        // VUI 가 아예 없는 SPS
        let bare = handmade_sps(77, None, 3);
        let rewritten = sps_declaring_no_frame_reordering(&bare).unwrap();
        assert_eq!(sps_picture_size(&bare).unwrap(), sps_picture_size(&rewritten).unwrap());
        assert_eq!(restriction_of(&rewritten), Some((0, 3)));
        // 이미 적는 인코더(x264 · OpenH264)와 SPS 가 아닌 것은 건드리지 않는다
        assert_eq!(sps_declaring_no_frame_reordering(&bytes_from_hex(OPENH264_SPS)), None);
        assert_eq!(sps_declaring_no_frame_reordering(&[0x68, 0xce, 0x0f, 0xc8]), None);
        assert_eq!(sps_declaring_no_frame_reordering(&[]), None);
    }

    fn restriction_of(nal: &[u8]) -> Option<(u32, u32)> {
        let rbsp = sps_rbsp(nal).unwrap();
        let mut bits = RbspBitReader { bytes: &rbsp, bit_pos: 0 };
        read_sps_before_vui(&mut bits).unwrap();
        if !bits.bit().unwrap() {
            return None;
        }
        skip_vui_to_bitstream_restriction(&mut bits).unwrap();
        if !bits.bit().unwrap() {
            return None;
        }
        bits.bit().unwrap();
        (0..4).for_each(|_| assert!(bits.ue().is_ok()));
        Some((bits.ue().unwrap(), bits.ue().unwrap()))
    }

    #[test]
    fn annexb_access_unit_splits_parameter_sets_from_the_frame() {
        let (sps, pps) = (bytes_from_hex(OPENH264_SPS), bytes_from_hex("68ce3c80"));
        let idr = [0x65, 0x88, 0x84, 0x21];
        let annexb = [&[0, 0, 0, 1, 0x09, 0xf0][..], &[0, 0, 0, 1], &sps, &[0, 0, 1], &pps, &[0, 0, 1], &idr].concat();
        let unit = annexb_access_unit_to_avcc(&annexb);
        assert_eq!((unit.sps.as_ref(), unit.pps.as_ref(), unit.keyframe), (Some(&sps), Some(&pps), true));
        assert_eq!(unit.avcc_frame, [0, 0, 0, 4, 0x65, 0x88, 0x84, 0x21]);
        assert_eq!(check_avcc_frame_carries_no_parameter_sets(&unit.avcc_frame, 4), Ok(()));
        // Debug 는 길이만
        assert_eq!(format!("{unit:?}"), "AnnexBAccessUnit(sps=Some(19) bytes, pps=Some(4) bytes, keyframe=true, 8 bytes)");

        let p_frame = annexb_access_unit_to_avcc(&[0, 0, 0, 1, 0x41, 0x9a, 0x24, 0, 0, 1, 0x06, 0x05]);
        assert!(!p_frame.keyframe && p_frame.sps.is_none() && p_frame.pps.is_none());
        assert_eq!(p_frame.avcc_frame, [0, 0, 0, 3, 0x41, 0x9a, 0x24, 0, 0, 0, 2, 0x06, 0x05]);
    }

    #[test]
    fn annexb_start_codes_trailing_zeros_and_garbage_are_handled() {
        // trailing zero 는 NAL 에 넣지 않는다 — 4바이트 코드의 앞 00 · NAL 끝의 00 · 마지막 NAL 뒤에 인코더가 붙인 00
        let unit = annexb_access_unit_to_avcc(&[0, 0, 1, 0x41, 0x9a, 0, 0, 0, 0, 1, 0x41, 0x80, 0, 0, 0]);
        assert_eq!(unit.avcc_frame, [0, 0, 0, 2, 0x41, 0x9a, 0, 0, 0, 2, 0x41, 0x80]);
        // 빈 NAL(시작 코드 연속)은 버린다
        let unit = annexb_access_unit_to_avcc(&[0, 0, 1, 0, 0, 1, 0, 0, 0, 1, 0x41, 0x9a]);
        assert_eq!(unit.avcc_frame, [0, 0, 0, 2, 0x41, 0x9a]);
        // SPS/PPS 가 여럿이면 마지막 것
        let unit = annexb_access_unit_to_avcc(&[0, 0, 1, 0x67, 1, 0, 0, 1, 0x67, 2, 0, 0, 1, 0x68, 3, 0, 0, 1, 0x68, 4]);
        assert_eq!((unit.sps, unit.pps, unit.avcc_frame.is_empty()), (Some(vec![0x67, 2]), Some(vec![0x68, 4]), true));

        for no_nal in [&[][..], &[0, 0], &[0x65, 0x88, 0x84], &[0, 0, 0, 0, 0], &[0, 1, 0x65, 0x88]] {
            let unit = annexb_access_unit_to_avcc(no_nal);
            assert!(unit.sps.is_none() && unit.pps.is_none() && !unit.keyframe && unit.avcc_frame.is_empty(), "{no_nal:?}");
        }
    }

    #[test]
    fn a_start_code_inside_a_nal_is_rejected() {
        use AvcBitstreamError::StartCodeInsideNal;
        let (_, frames) = fixture_avcc_and_frames();
        // 길이 접두로는 SEI 하나지만, 본문의 시작 코드 뒤를 디코더는 SPS 로 읽는다(emulation prevention 을 일부러 걸지 않은 것)
        let sei = [0x06, 0x05, 0x01, 0xaa, 0x00, 0x00, 0x01, 0x67, 0x42, 0xc0, 0x28];
        let mut smuggled = vec![0, 0, 0, sei.len() as u8];
        smuggled.extend(sei);
        smuggled.extend(&frames[1]);
        assert_eq!(check_avcc_frame_carries_no_parameter_sets(&smuggled, 4), Err(StartCodeInsideNal { offset: 8 }));
        // 슬라이스 꼬리에 붙여도 같다
        let mut behind_slice = frames[1].clone();
        behind_slice.extend([0, 0, 0, 6, 0x41, 0x9a, 0, 0, 1, 0x68]);
        assert_eq!(check_avcc_frame_carries_no_parameter_sets(&behind_slice, 4), Err(StartCodeInsideNal { offset: frames[1].len() + 6 }));
        // `00 00` 뒤의 00 · 02 도 디코더는 NAL 의 끝으로 읽는다. 03(emulation prevention)부터는 정상이다
        for (third, expected) in [(0, Err(StartCodeInsideNal { offset: 5 })), (1, Err(StartCodeInsideNal { offset: 5 })), (2, Err(StartCodeInsideNal { offset: 5 })), (3, Ok(())), (4, Ok(()))] {
            assert_eq!(check_avcc_frame_carries_no_parameter_sets(&[0, 0, 0, 5, 0x41, 0, 0, third, 0x80], 4), expected, "00 00 {third:02x}");
        }
        // NAL 이 `00 00` 으로 끝나는 것은 건드리지 않는다 — 다음 NAL 의 길이 접두와 이어 읽지 않는다
        assert_eq!(check_avcc_frame_carries_no_parameter_sets(&[0, 0, 0, 3, 0x41, 0, 0, 0, 0, 0, 1, 0x41], 4), Ok(()));
    }
}
