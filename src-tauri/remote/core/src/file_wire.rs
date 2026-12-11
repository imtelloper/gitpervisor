//! 원격 데스크톱 파일 스트림의 메시지와 상한(DOCS/remote-file-transfer-design.md §5).
//!
//! 파일은 제어 스트림 밖에서 흐른다 — 뷰어가 여는 양방향 스트림마다 첫 프레임(`FileStreamOpen`)이 그 스트림의 종류를 정한다.
//! 프레임은 제어 스트림과 같은 `[u32 LE 길이][JSON]`(`wire::encode_wire_frame_within`)이고 상한만 다르다. 날 바이트(받기 · 보내기의
//! 본문)에는 조각 프레임이 없다 — 순서 · 흐름 제어 · 끝은 QUIC 스트림이 준다.

use serde::{Deserialize, Serialize};

/// 스트림의 첫 프레임(`FileStreamOpen`)과 전송 스트림의 응답 머리.
pub const FILE_STREAM_HEAD_MAX_BYTES: usize = 64 * 1024;
/// RPC 스트림의 요청 · 응답 프레임 하나.
pub const FILE_RPC_FRAME_MAX_BYTES: usize = 256 * 1024;
/// `list` 한 페이지의 항목 수 — 수만 개인 폴더(`node_modules`)를 한 프레임에 싣지 않는다.
pub const FILE_LIST_PAGE_MAX_ENTRIES: usize = 1000;
/// 첫 프레임을 기다리는 기한 — 넘기면 호스트가 그 스트림을 reset 한다.
pub const FILE_STREAM_HEAD_TIMEOUT_MS: u64 = 5_000;
/// 전송 중 바이트가 하나도 오가지 않는 기한.
pub const FILE_TRANSFER_IDLE_TIMEOUT_MS: u64 = 60_000;
/// 호스트가 처리하는 RPC 의 초당 건수. 넘는 것은 버리지 않고 늦춘다 — 폴더 걷기는 정상적으로 수천 건을 낸다.
pub const FILE_RPC_PER_SECOND_MAX: u32 = 50;
/// 뷰어 net 이 호스트의 RPC 응답을 기다리는 기한(악성 · 멈춘 호스트).
pub const FILE_RPC_REPLY_TIMEOUT_MS: u64 = 30_000;
/// 뷰어 net 이 GUI 로 보내는 전송 진행 통지의 초당 상한(전송 하나당).
pub const FILE_TRANSFER_PROGRESS_PER_SECOND_MAX: u32 = 10;
/// 받는 중인 파일 이름 뒤에 붙는다 — 크기가 맞을 때만 rename 해서 반쯤 받은 파일이 완성본 이름으로 남지 않는다(FT9).
pub const FILE_PART_SUFFIX: &str = ".gpv-part";

/// 파일 스트림의 첫 프레임(뷰어 → 호스트). 모르는 종류는 호스트가 reset 한다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum FileStreamOpen {
    /// 이 뒤로 양쪽이 `FileRpcRequest` · `FileRpcResponse` 프레임을 주고받는다. 세션에 동시에 하나.
    Rpc,
    /// 호스트 → `FileDownloadHead` → 날 바이트 `size - offset` 개 → FIN.
    Download {
        path: String,
        /// 뷰어가 가진 `.gpv-part` 의 길이(§12 이어받기). 옛 호스트는 모르는 필드라 무시하고 응답 머리에 0 을 답한다.
        #[serde(default, skip_serializing_if = "file_wire_is_zero")]
        offset: u64,
    },
    /// 호스트 → `FileUploadReply`(시작) → 뷰어가 날 바이트 `size - offset` 개 + FIN → 호스트 → `FileUploadReply`(끝).
    Upload {
        dir: String,
        name: String,
        size: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mtime_ms: Option<i64>,
        /// 유닉스 권한 비트(`mode & 0o777`). 보내는 쪽이 Windows 면 없다.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mode: Option<u32>,
        overwrite: bool,
        /// 뷰어가 시작 응답의 `offset` 을 따를 줄 안다(§12). 없으면 호스트는 0 부터 받고 끝내지 못한 조각을 지운다.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        resume: bool,
    },
    /// `dir` 안의 항목 `names`(파일 · 폴더)를 같은 폴더의 `zip_name` 으로 묶는다 — 호스트가 자기 디스크에서 만든다. 뷰어는 머리만 보내고
    /// 송신을 끝낸다. 호스트 → `FileZipFrame`: `started` 한 번 → `progress` 여러 번 → `done` | `err` → FIN. 취소 = 뷰어가 스트림을 놓는다.
    /// 전송(받기 · 보내기)과 같은 자리를 쓴다 — 세션에 동시에 하나.
    Zip { dir: String, names: Vec<String>, zip_name: String },
    #[serde(other)]
    Unknown,
}

/// `zip` 스트림에서 호스트가 보내는 프레임(상한 `FILE_STREAM_HEAD_MAX_BYTES`). 묶는 동안 프레임 사이가 `FILE_ZIP_KEEPALIVE_MS` 를 넘지
/// 않는다 — 뷰어 net 은 `FILE_TRANSFER_IDLE_TIMEOUT_MS` 동안 조용하면 끊는다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum FileZipFrame {
    /// 원본을 다 걸었다 — 묶을 파일 바이트의 합(압축 전).
    Started { total_bytes: u64 },
    /// 지금까지 읽어 넣은 원본 바이트(누적).
    Progress { bytes_done: u64 },
    /// zip 이 완성본 이름으로 놓였다 — 그 파일의 크기.
    Done { size: u64 },
    Err(FileWireError),
}

/// 호스트가 `progress` 를 보내는 간격(값이 바뀌었을 때).
pub const FILE_ZIP_PROGRESS_INTERVAL_MS: u64 = 200;
/// 진행이 없어도(큰 폴더를 걷는 중 · 느린 디스크) 이 간격으로는 `progress` 를 보낸다.
pub const FILE_ZIP_KEEPALIVE_MS: u64 = 5_000;
/// zip 하나에 넣는 항목(파일 + 폴더) 수 — 넘으면 `tooManyEntries`.
pub const FILE_ZIP_MAX_ENTRIES: usize = 200_000;

/// 오류 코드 — 양쪽이 같은 enum 을 쓴다. `Unknown` 은 이 코드 뒤에 생긴 값이다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FileWireErrorCode {
    NotFound,
    PermissionDenied,
    Exists,
    NotADirectory,
    /// 절대 경로가 아니다 · `..` · 제어 문자 · 상한 초과 · 쓸 수 없는 이름.
    InvalidPath,
    /// UNC · 장치 경로(FT4) — 호스트가 열지 않는 종류의 경로.
    UnsupportedPath,
    DiskFull,
    TooManyEntries,
    /// 호스트에 휴지통이 없거나 넣지 못했다 — 영구 삭제로 넘어가지 않는다.
    TrashUnavailable,
    Io,
    /// 이 세션은 파일이 되지 않는다(보기 전용 · 옛 호스트) — 뷰어 net 이 GUI 에 답한다.
    FilesNotAllowed,
    #[serde(other)]
    Unknown,
}

/// `message` 는 상대가 고른 문구다 — 보이기 전에 `peer_text::sanitize_peer_text` 를 거친다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileWireError {
    pub code: FileWireErrorCode,
    pub message: String,
}

impl FileWireError {
    pub fn new(code: FileWireErrorCode, message: impl Into<String>) -> Self {
        Self { code, message: message.into() }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FileWireEntryKind {
    Dir,
    File,
    /// 목록 · `stat` 은 링크를 따라가지 않는다(받기는 따라간다).
    Symlink,
    Other,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileWireEntry {
    pub name: String,
    pub kind: FileWireEntryKind,
    /// 파일이 아니면 0.
    pub size: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mtime_ms: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FilePathStyle {
    Windows,
    Unix,
}

/// RPC 요청의 종류와 인자. `id` 는 바깥(`FileRpcRequest`)에 있다 — 모르는 `op` 에도 id 가 남아 오류로 답할 수 있다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum FileRpcOp {
    Info,
    Roots,
    List {
        path: String,
        /// 앞 페이지의 `next` 그대로.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cursor: Option<String>,
    },
    Stat { path: String },
    Mkdir { path: String },
    Rename { path: String, new_name: String },
    Trash { paths: Vec<String> },
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileRpcRequest {
    pub id: u32,
    #[serde(flatten)]
    pub op: FileRpcOp,
}

/// `ok` 의 몸. 어느 모양인지는 요청이 정한다 — 필드로 가른다(빈 몸 `{}` 이 마지막이다: `mkdir` · `rename` · `trash`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged, rename_all_fields = "camelCase")]
pub enum FileRpcOk {
    Info {
        path_style: FilePathStyle,
        home: String,
    },
    Roots {
        roots: Vec<String>,
    },
    List {
        entries: Vec<FileWireEntry>,
        /// 다음 페이지의 `cursor`. 없으면 마지막 페이지다.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        next: Option<String>,
    },
    Stat {
        kind: FileWireEntryKind,
        size: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mtime_ms: Option<i64>,
    },
    Done {},
}

/// `{ ok: … }` | `{ err: { code, message } }`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FileRpcReply {
    Ok(FileRpcOk),
    Err(FileWireError),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileRpcResponse {
    pub id: u32,
    #[serde(flatten)]
    pub reply: FileRpcReply,
}

/// `download` 의 응답 머리 — `ok` 뒤로 날 바이트 `size - offset` 개가 온다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum FileDownloadHead {
    Ok {
        size: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mtime_ms: Option<i64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mode: Option<u32>,
        /// 호스트가 실제로 건너뛴 길이(§12). 옛 호스트는 싣지 않는다(0).
        #[serde(default, skip_serializing_if = "file_wire_is_zero")]
        offset: u64,
    },
    Err(FileWireError),
}

/// `upload` 의 시작 응답과 끝 응답이 같은 모양이다. `offset` 은 시작 응답에만 뜻이 있다 — 호스트가 가진 조각의 길이(§12).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum FileUploadReply {
    Ok {
        #[serde(default, skip_serializing_if = "file_wire_is_zero")]
        offset: u64,
    },
    Err(FileWireError),
}

fn file_wire_is_zero(value: &u64) -> bool {
    *value == 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire::{decode_control_frame_body, encode_wire_frame_within, wire_frame_body_len_within, RemoteWireError};

    fn json<T: Serialize>(value: &T) -> String {
        serde_json::to_string(value).unwrap()
    }

    #[test]
    fn stream_heads_keep_their_json_shape_and_unknown_kinds_are_tolerated() {
        assert_eq!(json(&FileStreamOpen::Rpc), r#"{"type":"rpc"}"#);
        assert_eq!(json(&FileStreamOpen::Download { path: r"C:\a.txt".into(), offset: 0 }), r#"{"type":"download","path":"C:\\a.txt"}"#);
        let upload = FileStreamOpen::Upload { dir: "/home/me".into(), name: "a.sh".into(), size: 12, mtime_ms: Some(1_700_000_000_000), mode: Some(0o755), overwrite: false, resume: false };
        assert_eq!(json(&upload), r#"{"type":"upload","dir":"/home/me","name":"a.sh","size":12,"mtimeMs":1700000000000,"mode":493,"overwrite":false}"#);
        let frame = encode_wire_frame_within(&upload, FILE_STREAM_HEAD_MAX_BYTES).unwrap();
        assert_eq!(decode_control_frame_body::<FileStreamOpen>(&frame[4..]).unwrap(), upload);
        assert_eq!(serde_json::from_str::<FileStreamOpen>(r#"{"type":"resume","offset":3}"#).unwrap(), FileStreamOpen::Unknown);
        let zip = FileStreamOpen::Zip { dir: "/home/me".into(), names: vec!["a".into(), "사진".into()], zip_name: "a.zip".into() };
        assert_eq!(json(&zip), r#"{"type":"zip","dir":"/home/me","names":["a","사진"],"zipName":"a.zip"}"#);
        assert_eq!(serde_json::from_str::<FileStreamOpen>(&json(&zip)).unwrap(), zip);
        let zip_frames = [
            (FileZipFrame::Started { total_bytes: 10 }, r#"{"started":{"totalBytes":10}}"#),
            (FileZipFrame::Progress { bytes_done: 4 }, r#"{"progress":{"bytesDone":4}}"#),
            (FileZipFrame::Done { size: 7 }, r#"{"done":{"size":7}}"#),
            (FileZipFrame::Err(FileWireError::new(FileWireErrorCode::Exists, "m")), r#"{"err":{"code":"exists","message":"m"}}"#),
        ];
        for (frame, expected) in zip_frames {
            assert_eq!(json(&frame), expected);
            assert_eq!(serde_json::from_str::<FileZipFrame>(expected).unwrap(), frame);
        }

        assert_eq!(json(&FileDownloadHead::Ok { size: 5, mtime_ms: Some(9), mode: None, offset: 0 }), r#"{"ok":{"size":5,"mtimeMs":9}}"#);
        let err = FileDownloadHead::Err(FileWireError::new(FileWireErrorCode::UnsupportedPath, "no"));
        assert_eq!(json(&err), r#"{"err":{"code":"unsupportedPath","message":"no"}}"#);
        assert_eq!(serde_json::from_str::<FileDownloadHead>(&json(&err)).unwrap(), err);
        assert_eq!(json(&FileUploadReply::Ok { offset: 0 }), r#"{"ok":{}}"#);
        assert_eq!(serde_json::from_str::<FileUploadReply>(r#"{"ok":{}}"#).unwrap(), FileUploadReply::Ok { offset: 0 });
    }

    #[test]
    fn resume_fields_ride_only_when_set_and_old_shapes_read_as_defaults() {
        // §12: 새 필드는 값이 있을 때만 실린다 — 옛 상대는 모르는 필드를 무시하고, 옛 모양은 기본값(0 · false)으로 읽힌다
        let download = FileStreamOpen::Download { path: "/a".into(), offset: 4096 };
        assert_eq!(json(&download), r#"{"type":"download","path":"/a","offset":4096}"#);
        assert_eq!(serde_json::from_str::<FileStreamOpen>(&json(&download)).unwrap(), download);
        assert_eq!(serde_json::from_str::<FileStreamOpen>(r#"{"type":"download","path":"/a"}"#).unwrap(), FileStreamOpen::Download { path: "/a".into(), offset: 0 });
        let upload = FileStreamOpen::Upload { dir: "/d".into(), name: "n".into(), size: 9, mtime_ms: Some(5), mode: None, overwrite: true, resume: true };
        assert_eq!(json(&upload), r#"{"type":"upload","dir":"/d","name":"n","size":9,"mtimeMs":5,"overwrite":true,"resume":true}"#);
        assert_eq!(serde_json::from_str::<FileStreamOpen>(&json(&upload)).unwrap(), upload);
        assert!(matches!(
            serde_json::from_str::<FileStreamOpen>(r#"{"type":"upload","dir":"/d","name":"n","size":9,"overwrite":true}"#).unwrap(),
            FileStreamOpen::Upload { resume: false, .. }
        ));
        let head = FileDownloadHead::Ok { size: 10, mtime_ms: Some(9), mode: None, offset: 3 };
        assert_eq!(json(&head), r#"{"ok":{"size":10,"mtimeMs":9,"offset":3}}"#);
        assert_eq!(serde_json::from_str::<FileDownloadHead>(&json(&head)).unwrap(), head);
        assert_eq!(serde_json::from_str::<FileDownloadHead>(r#"{"ok":{"size":10}}"#).unwrap(), FileDownloadHead::Ok { size: 10, mtime_ms: None, mode: None, offset: 0 });
        assert_eq!(json(&FileUploadReply::Ok { offset: 7 }), r#"{"ok":{"offset":7}}"#);
        assert_eq!(serde_json::from_str::<FileUploadReply>(r#"{"ok":{"offset":7}}"#).unwrap(), FileUploadReply::Ok { offset: 7 });
    }

    #[test]
    fn rpc_requests_and_replies_round_trip_and_error_codes_have_stable_names() {
        let request = FileRpcRequest { id: 7, op: FileRpcOp::Rename { path: "/a/b".into(), new_name: "c".into() } };
        assert_eq!(json(&request), r#"{"id":7,"op":"rename","path":"/a/b","newName":"c"}"#);
        assert_eq!(serde_json::from_str::<FileRpcRequest>(&json(&request)).unwrap(), request);
        assert_eq!(json(&FileRpcRequest { id: 1, op: FileRpcOp::List { path: "/".into(), cursor: None } }), r#"{"id":1,"op":"list","path":"/"}"#);
        // 모르는 op 도 id 는 읽힌다
        assert_eq!(serde_json::from_str::<FileRpcRequest>(r#"{"id":3,"op":"chmod","mode":7}"#).unwrap(), FileRpcRequest { id: 3, op: FileRpcOp::Unknown });

        let replies = [
            (FileRpcOk::Info { path_style: FilePathStyle::Windows, home: r"C:\Users\me".into() }, r#"{"id":2,"ok":{"pathStyle":"windows","home":"C:\\Users\\me"}}"#),
            (FileRpcOk::Roots { roots: vec!["/".into()] }, r#"{"id":2,"ok":{"roots":["/"]}}"#),
            (
                FileRpcOk::List { entries: vec![FileWireEntry { name: "a".into(), kind: FileWireEntryKind::Symlink, size: 0, mtime_ms: None }], next: Some("a".into()) },
                r#"{"id":2,"ok":{"entries":[{"name":"a","kind":"symlink","size":0}],"next":"a"}}"#,
            ),
            (FileRpcOk::Stat { kind: FileWireEntryKind::File, size: 3, mtime_ms: Some(4) }, r#"{"id":2,"ok":{"kind":"file","size":3,"mtimeMs":4}}"#),
            (FileRpcOk::Done {}, r#"{"id":2,"ok":{}}"#),
        ];
        for (ok, expected) in replies {
            let response = FileRpcResponse { id: 2, reply: FileRpcReply::Ok(ok) };
            assert_eq!(json(&response), expected);
            assert_eq!(serde_json::from_str::<FileRpcResponse>(expected).unwrap(), response);
        }

        let codes = [
            (FileWireErrorCode::NotFound, "notFound"),
            (FileWireErrorCode::PermissionDenied, "permissionDenied"),
            (FileWireErrorCode::Exists, "exists"),
            (FileWireErrorCode::NotADirectory, "notADirectory"),
            (FileWireErrorCode::InvalidPath, "invalidPath"),
            (FileWireErrorCode::UnsupportedPath, "unsupportedPath"),
            (FileWireErrorCode::DiskFull, "diskFull"),
            (FileWireErrorCode::TooManyEntries, "tooManyEntries"),
            (FileWireErrorCode::TrashUnavailable, "trashUnavailable"),
            (FileWireErrorCode::Io, "io"),
            (FileWireErrorCode::FilesNotAllowed, "filesNotAllowed"),
        ];
        for (code, name) in codes {
            let response = FileRpcResponse { id: 9, reply: FileRpcReply::Err(FileWireError::new(code, "m")) };
            let text = json(&response);
            assert_eq!(text, format!(r#"{{"id":9,"err":{{"code":"{name}","message":"m"}}}}"#));
            assert_eq!(serde_json::from_str::<FileRpcResponse>(&text).unwrap(), response);
        }
        assert_eq!(serde_json::from_str::<FileWireErrorCode>(r#""quotaExceeded""#).unwrap(), FileWireErrorCode::Unknown);
        assert_eq!(serde_json::from_str::<FileWireEntryKind>(r#""socket""#).unwrap(), FileWireEntryKind::Unknown);
    }

    #[test]
    fn head_and_rpc_frames_are_limited_before_their_body_is_read() {
        assert!(matches!(wire_frame_body_len_within((FILE_STREAM_HEAD_MAX_BYTES as u32 + 1).to_le_bytes(), FILE_STREAM_HEAD_MAX_BYTES), Err(RemoteWireError::FrameTooLarge { .. })));
        assert_eq!(wire_frame_body_len_within((FILE_RPC_FRAME_MAX_BYTES as u32).to_le_bytes(), FILE_RPC_FRAME_MAX_BYTES), Ok(FILE_RPC_FRAME_MAX_BYTES));
        let huge_name = FileStreamOpen::Download { path: "a".repeat(FILE_STREAM_HEAD_MAX_BYTES), offset: 0 };
        assert!(encode_wire_frame_within(&huge_name, FILE_STREAM_HEAD_MAX_BYTES).is_err());
        // 한 페이지(1000개)가 이름 255바이트짜리여도 RPC 프레임 안에 든다 — 호스트는 그보다 큰 몫(이스케이프)을 바이트 예산으로 자른다
        let entries = vec![FileWireEntry { name: "가".repeat(85), kind: FileWireEntryKind::File, size: u64::MAX, mtime_ms: Some(i64::MAX) }; FILE_LIST_PAGE_MAX_ENTRIES];
        let page = FileRpcResponse { id: u32::MAX, reply: FileRpcReply::Ok(FileRpcOk::List { entries, next: Some("가".repeat(85)) }) };
        assert!(json(&page).len() > FILE_RPC_FRAME_MAX_BYTES, "이스케이프 없는 최대 페이지도 상한을 넘는다 — 호스트의 바이트 예산이 필요한 이유");
    }
}
