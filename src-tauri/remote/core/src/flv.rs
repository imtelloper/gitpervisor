//! 캡쳐 자식의 stdout(FLV) → avcC 와 프레임(설계서 §6.3).
//!
//! FLV 를 고른 이유가 이 파서의 모양이다: 태그 머리에 길이가 적혀 있어 **다음 프레임을 기다리지 않고**
//! 프레임 하나가 끝났음을 안다. 그래서 고정 오프셋만 읽는다 — H.264 비트스트림은 들여다보지 않는다.

use crate::wire::VIDEO_FRAME_MAX_BYTES;

const FLV_FILE_HEADER_BYTES: usize = 9;
const FLV_PREVIOUS_TAG_SIZE_BYTES: usize = 4;
const FLV_TAG_HEADER_BYTES: usize = 11;
const FLV_TAG_AUDIO: u8 = 8;
const FLV_TAG_VIDEO: u8 = 9;
const FLV_TAG_SCRIPT: u8 = 18;
/// 영상 태그 본문의 고정부: 프레임 종류·코덱(1) + AVC 패킷 종류(1) + 합성 시각 오프셋(3).
const FLV_AVC_VIDEO_HEAD_BYTES: usize = 5;
const FLV_CODEC_AVC: u8 = 7;
const FLV_FRAME_TYPE_KEY: u8 = 1;
const FLV_AVC_PACKET_CONFIG: u8 = 0;
const FLV_AVC_PACKET_NALU: u8 = 1;

/// 태그 본문 상한 — 와이어의 프레임 상한과 같은 크기까지만 받는다.
pub const FLV_TAG_DATA_MAX_BYTES: usize = VIDEO_FRAME_MAX_BYTES + FLV_AVC_VIDEO_HEAD_BYTES;

/// Debug 는 길이만 찍는다 — 화면 내용은 로그에 쓰지 않는다(§11.6).
#[derive(Clone, PartialEq, Eq)]
pub enum FlvVideoItem {
    /// 첫 영상 태그의 avcC — WebCodecs `description` 과 `VideoStreamHeader.avcc` 가 된다.
    AvcConfig(Vec<u8>),
    /// `data` 는 AVCC(길이 접두 NAL) 그대로다.
    Frame { keyframe: bool, ts_ms: u32, data: Vec<u8> },
}

impl std::fmt::Debug for FlvVideoItem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::AvcConfig(avcc) => write!(f, "AvcConfig({} bytes)", avcc.len()),
            Self::Frame { keyframe, ts_ms, data } => write!(f, "Frame(keyframe={keyframe}, ts_ms={ts_ms}, {} bytes)", data.len()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FlvError {
    BadSignature,
    UnknownTagType(u8),
    TagTooLarge { len: usize },
    VideoTagTooShort { len: usize },
    UnsupportedVideoCodec(u8),
}

impl std::fmt::Display for FlvError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::BadSignature => f.write_str("capture output does not start with an FLV header"),
            Self::UnknownTagType(tag) => write!(f, "FLV tag type {tag} is not audio, video or script data"),
            Self::TagTooLarge { len } => write!(f, "FLV tag of {len} bytes exceeds the {FLV_TAG_DATA_MAX_BYTES} byte limit"),
            Self::VideoTagTooShort { len } => write!(f, "FLV video tag of {len} bytes is shorter than its fixed head"),
            Self::UnsupportedVideoCodec(codec) => write!(f, "FLV video codec id {codec} is not H.264"),
        }
    }
}

impl std::error::Error for FlvError {}

/// 조각이 FLV 파일 머리로 시작하는가. 도우미는 캡쳐 자식의 stdout 을 읽은 그대로 넘기므로, 캡쳐를 다시 띄우면
/// (품질 단 변경 · `Resume` · 감독 루프의 재시작) 새 자식의 첫 조각이 이렇게 시작한다 — 호스트 net 은 이것으로
/// 새 실행(= 새 영상 스트림)의 경계를 안다. 영상 본문의 조각이 우연히 이 모양으로 시작할 확률은 2^-69 다
/// (서명 · 버전 · 머리 길이가 고정이고 flags 의 예약 비트 5개가 0).
pub fn flv_chunk_starts_new_file(chunk: &[u8]) -> bool {
    chunk.len() >= FLV_FILE_HEADER_BYTES && chunk[..4] == *b"FLV\x01" && chunk[4] & 0xfa == 0 && chunk[5..9] == [0, 0, 0, 9]
}

/// 조각 단위로 먹이는 증분 파서. 오류를 한 번 내면 그 실행(캡쳐 자식)은 버린다 — 다시 맞출 경계가 없다.
#[derive(Default)]
pub struct FlvVideoParser {
    pending: Vec<u8>,
    file_header_consumed: bool,
}

impl FlvVideoParser {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn feed(&mut self, chunk: &[u8]) {
        self.pending.extend_from_slice(chunk);
    }

    /// `Ok(None)` = 더 필요하다(태그가 아직 다 오지 않았다).
    pub fn next_item(&mut self) -> Result<Option<FlvVideoItem>, FlvError> {
        if !self.file_header_consumed {
            if self.pending.len() < FLV_FILE_HEADER_BYTES {
                return Ok(None);
            }
            if &self.pending[..3] != b"FLV" {
                return Err(FlvError::BadSignature);
            }
            let header_len = u32::from_be_bytes([self.pending[5], self.pending[6], self.pending[7], self.pending[8]]) as usize;
            if header_len != FLV_FILE_HEADER_BYTES {
                return Err(FlvError::BadSignature);
            }
            if self.pending.len() < FLV_FILE_HEADER_BYTES + FLV_PREVIOUS_TAG_SIZE_BYTES {
                return Ok(None);
            }
            self.pending.drain(..FLV_FILE_HEADER_BYTES + FLV_PREVIOUS_TAG_SIZE_BYTES);
            self.file_header_consumed = true;
        }
        loop {
            if self.pending.len() < FLV_TAG_HEADER_BYTES {
                return Ok(None);
            }
            let tag_type = self.pending[0];
            if !matches!(tag_type, FLV_TAG_AUDIO | FLV_TAG_VIDEO | FLV_TAG_SCRIPT) {
                return Err(FlvError::UnknownTagType(tag_type));
            }
            let data_len = u32::from_be_bytes([0, self.pending[1], self.pending[2], self.pending[3]]) as usize;
            // 본문이 다 오기를 기다리기 전에 거절한다 — 길이 필드만 믿고 버퍼를 키우지 않는다
            if data_len > FLV_TAG_DATA_MAX_BYTES {
                return Err(FlvError::TagTooLarge { len: data_len });
            }
            // 타임스탬프는 하위 24비트 뒤에 상위 8비트가 따로 온다
            let ts_ms = u32::from_be_bytes([self.pending[7], self.pending[4], self.pending[5], self.pending[6]]);
            let tag_len = FLV_TAG_HEADER_BYTES + data_len + FLV_PREVIOUS_TAG_SIZE_BYTES;
            if self.pending.len() < tag_len {
                return Ok(None);
            }
            let item = if tag_type == FLV_TAG_VIDEO {
                flv_video_item(&self.pending[FLV_TAG_HEADER_BYTES..FLV_TAG_HEADER_BYTES + data_len], ts_ms)?
            } else {
                None
            };
            self.pending.drain(..tag_len);
            if item.is_some() {
                return Ok(item);
            }
        }
    }
}

/// 파일 머리(9바이트) + 첫 PreviousTagSize(0). 영상만 있다고 적는다(flags 0x01).
pub fn flv_file_header() -> Vec<u8> {
    let mut header = b"FLV\x01\x01".to_vec();
    header.extend((FLV_FILE_HEADER_BYTES as u32).to_be_bytes());
    header.extend(0u32.to_be_bytes());
    header
}

/// 영상 태그 하나(머리 + 본문 + PreviousTagSize). 본문이 `FLV_TAG_DATA_MAX_BYTES` 를 넘으면 파서가 거절하므로
/// 그 상한은 부르는 쪽이 지킨다.
fn flv_avc_video_tag(frame_type: u8, avc_packet_type: u8, ts_ms: u32, body: &[u8]) -> Vec<u8> {
    let data_len = (FLV_AVC_VIDEO_HEAD_BYTES + body.len()) as u32;
    let (len, ts) = (data_len.to_be_bytes(), ts_ms.to_be_bytes());
    // 타임스탬프는 하위 24비트 뒤에 상위 8비트가 따로 간다 — 파서(`next_item`)의 짝
    let mut tag = vec![FLV_TAG_VIDEO, len[1], len[2], len[3], ts[1], ts[2], ts[3], ts[0], 0, 0, 0];
    tag.extend([frame_type << 4 | FLV_CODEC_AVC, avc_packet_type, 0, 0, 0]);
    tag.extend_from_slice(body);
    tag.extend((FLV_TAG_HEADER_BYTES as u32 + data_len).to_be_bytes());
    tag
}

/// avcC 를 싣는 첫 영상 태그. ts 는 0.
pub fn flv_avc_config_tag(avcc: &[u8]) -> Vec<u8> {
    flv_avc_video_tag(FLV_FRAME_TYPE_KEY, FLV_AVC_PACKET_CONFIG, 0, avcc)
}

/// 프레임 하나(AVCC — 길이 접두 NAL)를 싣는 영상 태그. 합성 시각 오프셋은 0 이다(B 프레임 없음).
pub fn flv_avc_frame_tag(keyframe: bool, ts_ms: u32, avcc_frame: &[u8]) -> Vec<u8> {
    flv_avc_video_tag(if keyframe { FLV_FRAME_TYPE_KEY } else { 2 }, FLV_AVC_PACKET_NALU, ts_ms, avcc_frame)
}

fn flv_video_item(data: &[u8], ts_ms: u32) -> Result<Option<FlvVideoItem>, FlvError> {
    if data.len() < FLV_AVC_VIDEO_HEAD_BYTES {
        return Err(FlvError::VideoTagTooShort { len: data.len() });
    }
    let codec = data[0] & 0x0f;
    if codec != FLV_CODEC_AVC {
        return Err(FlvError::UnsupportedVideoCodec(codec));
    }
    let body = &data[FLV_AVC_VIDEO_HEAD_BYTES..];
    Ok(match data[1] {
        FLV_AVC_PACKET_CONFIG => Some(FlvVideoItem::AvcConfig(body.to_vec())),
        // 빈 프레임은 넘기지 않는다 — 와이어가 길이 0 프레임을 거절한다
        FLV_AVC_PACKET_NALU if !body.is_empty() => {
            Some(FlvVideoItem::Frame { keyframe: data[0] >> 4 == FLV_FRAME_TYPE_KEY, ts_ms, data: body.to_vec() })
        }
        // 시퀀스 끝 표시 등
        _ => None,
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    // 화면을 잡지 않고 만든 고정 파일(ffmpeg 8.0-essentials, gyan.dev 빌드):
    //   ffmpeg -f lavfi -i testsrc2=size=320x240:rate=10 -frames:v 8 -c:v libx264 -preset veryfast
    //     -tune zerolatency -bf 0 -g 4 -pix_fmt yuv420p -flvflags no_duration_filesize -fflags +bitexact
    //     -f flv testsrc2_x264_8frames.flv
    // 아래 기대값은 이 파서가 아니라 `ffprobe -show_entries packet=pts,flags,size` 로 읽은 것이다.
    pub(crate) const FLV_FIXTURE_8_FRAMES: &[u8] = include_bytes!("../tests/fixtures/testsrc2_x264_8frames.flv");
    const FFPROBE_PACKETS: [(bool, u32, usize); 8] = [
        (true, 0, 5954),
        (false, 100, 2617),
        (false, 200, 2745),
        (false, 300, 2706),
        (true, 400, 6452),
        (false, 500, 2403),
        (false, 600, 2507),
        (false, 700, 2457),
    ];

    pub(crate) fn parse_flv_in_chunks(bytes: &[u8], chunk_len: usize) -> Vec<FlvVideoItem> {
        let mut parser = FlvVideoParser::new();
        let mut items = Vec::new();
        for chunk in bytes.chunks(chunk_len) {
            parser.feed(chunk);
            while let Some(item) = parser.next_item().unwrap() {
                items.push(item);
            }
        }
        items
    }

    #[test]
    fn captured_flv_yields_one_avc_config_and_eight_frames() {
        let items = parse_flv_in_chunks(FLV_FIXTURE_8_FRAMES, FLV_FIXTURE_8_FRAMES.len());
        assert_eq!(items.len(), 9);
        let FlvVideoItem::AvcConfig(avcc) = &items[0] else { panic!("첫 항목이 avcC 가 아니다: {:?}", items[0]) };
        // ffprobe 가 보인 extradata 의 머리(버전 1 · High · 제약 0 · 레벨 1.1)
        assert_eq!(&avcc[..4], &[0x01, 0x64, 0x00, 0x0b]);
        assert_eq!(avcc.len(), 42);
        for (item, (keyframe, ts_ms, size)) in items[1..].iter().zip(FFPROBE_PACKETS) {
            let FlvVideoItem::Frame { keyframe: got_key, ts_ms: got_ts, data } = item else { panic!("프레임이 아니다: {item:?}") };
            assert_eq!((*got_key, *got_ts, data.len()), (keyframe, ts_ms, size));
        }
    }

    #[test]
    fn tags_split_across_chunk_boundaries_parse_the_same() {
        let whole = parse_flv_in_chunks(FLV_FIXTURE_8_FRAMES, FLV_FIXTURE_8_FRAMES.len());
        for chunk_len in [1, 7, 11, 4096] {
            assert!(parse_flv_in_chunks(FLV_FIXTURE_8_FRAMES, chunk_len) == whole, "조각 {chunk_len}바이트");
        }
    }

    #[test]
    fn tag_length_over_the_limit_is_an_error() {
        let mut parser = FlvVideoParser::new();
        parser.feed(&FLV_FIXTURE_8_FRAMES[..FLV_FILE_HEADER_BYTES + FLV_PREVIOUS_TAG_SIZE_BYTES]);
        let over = (FLV_TAG_DATA_MAX_BYTES as u32 + 1).to_be_bytes();
        // 머리 11바이트만 준다 — 본문이 오기 전에 거절해야 한다
        parser.feed(&[FLV_TAG_VIDEO, over[1], over[2], over[3], 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(parser.next_item(), Err(FlvError::TagTooLarge { len: FLV_TAG_DATA_MAX_BYTES + 1 }));

        let mut not_flv = FlvVideoParser::new();
        not_flv.feed(b"\x00\x00\x00\x01\x67\x64\x00\x0b\xac");
        assert_eq!(not_flv.next_item(), Err(FlvError::BadSignature));
    }

    fn flv_video_tag(frame_type_and_codec: u8, avc_packet_type: u8, body: &[u8]) -> Vec<u8> {
        let data_len = (FLV_AVC_VIDEO_HEAD_BYTES + body.len()) as u32;
        let len = data_len.to_be_bytes();
        let mut tag = vec![FLV_TAG_VIDEO, len[1], len[2], len[3], 0, 0, 0, 0, 0, 0, 0, frame_type_and_codec, avc_packet_type, 0, 0, 0];
        tag.extend_from_slice(body);
        tag.extend_from_slice(&(FLV_TAG_HEADER_BYTES as u32 + data_len).to_be_bytes());
        tag
    }

    #[test]
    fn end_of_sequence_and_empty_frames_are_not_emitted() {
        // ffmpeg 는 끝낼 때 "AVC end of sequence"(AVCPacketType 2, 데이터 0바이트)를 쓴다 — 고정 파일의 마지막 태그가 그것이다.
        // 프레임으로 내보내면 뷰어가 빈 청크를 decode() 해 디코더가 닫힌다(M0 V4 에서 실제로 겪었다).
        let last_tag = &FLV_FIXTURE_8_FRAMES[FLV_FIXTURE_8_FRAMES.len() - 20..];
        assert_eq!(last_tag[..16], [FLV_TAG_VIDEO, 0, 0, 5, 0, 0x02, 0xbc, 0, 0, 0, 0, 0x17, 2, 0, 0, 0]);

        let mut parser = FlvVideoParser::new();
        parser.feed(&FLV_FIXTURE_8_FRAMES[..FLV_FILE_HEADER_BYTES + FLV_PREVIOUS_TAG_SIZE_BYTES]);
        parser.feed(&flv_video_tag(0x17, 2, &[]));
        // 종류가 2 인데 본문이 있어도, 종류가 1 인데 본문이 없어도 버린다
        parser.feed(&flv_video_tag(0x17, 2, &[0, 0, 0, 1, 0x65]));
        parser.feed(&flv_video_tag(0x27, FLV_AVC_PACKET_NALU, &[]));
        parser.feed(&flv_video_tag(0x17, 5, &[1, 2, 3]));
        assert_eq!(parser.next_item(), Ok(None));
        parser.feed(&flv_video_tag(0x27, FLV_AVC_PACKET_NALU, &[0, 0, 0, 1, 0x41]));
        assert!(parser.next_item() == Ok(Some(FlvVideoItem::Frame { keyframe: false, ts_ms: 0, data: vec![0, 0, 0, 1, 0x41] })));
    }

    #[test]
    fn only_a_chunk_that_begins_a_capture_run_looks_like_a_new_file() {
        assert!(flv_chunk_starts_new_file(FLV_FIXTURE_8_FRAMES));
        assert!(flv_chunk_starts_new_file(&FLV_FIXTURE_8_FRAMES[..FLV_FILE_HEADER_BYTES]));
        // 머리가 조각 중간에 있거나 다 오지 않았으면 아니다
        assert!(!flv_chunk_starts_new_file(&FLV_FIXTURE_8_FRAMES[..FLV_FILE_HEADER_BYTES - 1]));
        assert!(!flv_chunk_starts_new_file(&FLV_FIXTURE_8_FRAMES[1..]));
        assert!(!flv_chunk_starts_new_file(&FLV_FIXTURE_8_FRAMES[FLV_FILE_HEADER_BYTES + FLV_PREVIOUS_TAG_SIZE_BYTES..]));
        // 서명만 같고 머리 길이·예약 비트가 다르면 아니다
        assert!(!flv_chunk_starts_new_file(b"FLV\x01\x01\x00\x00\x00\x0a"));
        assert!(!flv_chunk_starts_new_file(b"FLV\x01\x03\x00\x00\x00\x09"));
        assert!(flv_chunk_starts_new_file(b"FLV\x01\x05\x00\x00\x00\x09"));
    }

    #[test]
    fn written_flv_parses_back_to_the_same_items() {
        assert!(flv_chunk_starts_new_file(&flv_file_header()));
        let avcc = vec![1, 0x42, 0xc0, 0x28, 0xff, 0xe1, 0, 0];
        let frames: [(bool, u32, Vec<u8>); 5] = [
            (true, 0, vec![0, 0, 0, 2, 0x65, 0x88]),
            (false, 1, vec![0, 0, 0, 2, 0x41, 0x9a]),
            (false, 0x00ff_ffff, vec![0, 0, 0, 1, 0x41]),
            (true, 0x0100_0000, vec![0, 0, 0, 1, 0x65]),
            (false, u32::MAX, vec![0, 0, 0, 3, 0x41, 1, 2]),
        ];
        let mut bytes = flv_file_header();
        bytes.extend(flv_avc_config_tag(&avcc));
        let mut expected = vec![FlvVideoItem::AvcConfig(avcc)];
        for (keyframe, ts_ms, data) in frames {
            bytes.extend(flv_avc_frame_tag(keyframe, ts_ms, &data));
            expected.push(FlvVideoItem::Frame { keyframe, ts_ms, data });
        }
        for chunk_len in [7, 1, bytes.len()] {
            assert!(parse_flv_in_chunks(&bytes, chunk_len) == expected, "조각 {chunk_len}바이트");
        }
    }

    #[test]
    fn truncated_input_asks_for_more() {
        let cut = FLV_FIXTURE_8_FRAMES.len() - 100;
        let mut parser = FlvVideoParser::new();
        parser.feed(&FLV_FIXTURE_8_FRAMES[..cut]);
        let mut items = Vec::new();
        while let Some(item) = parser.next_item().unwrap() {
            items.push(item);
        }
        // avcC + 프레임 7개까지만 — 여덟째는 잘렸다
        assert_eq!(items.len(), 8);
        assert_eq!(parser.next_item(), Ok(None));
        parser.feed(&FLV_FIXTURE_8_FRAMES[cut..]);
        assert!(matches!(parser.next_item(), Ok(Some(FlvVideoItem::Frame { keyframe: false, ts_ms: 700, .. }))));
        assert_eq!(parser.next_item(), Ok(None));

        let mut empty = FlvVideoParser::new();
        empty.feed(b"FL");
        assert_eq!(empty.next_item(), Ok(None));
    }
}
