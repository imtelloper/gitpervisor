//! 즐겨찾기 폴더 (태스크 66) — 스크린샷·다운로드 폴더를 앱 안에서 바로 훑어본다.
//!
//! 설계: `DOCS/task/66-favorite-folders-window.md`.
//!
//! **이 파일의 커맨드만 절대경로를 받는다.** 나머지 파일 커맨드(`tree.rs`·`diff.rs`)는 전부
//! `project_id` + 레포 상대경로라 "어디까지 읽어도 되는가"가 프로젝트 목록으로 이미 정해져 있다.
//! 여기는 그 울타리가 없으므로 스스로 정한다 — 답은 `Settings.favorite_folders` 와 등록된
//! 프로젝트 루트이고(파일 트리의 폴더 "새 창으로 열기"가 같은 창을 쓴다), **사용자가 명시적으로
//! 등록한 폴더의 하위만** 허용한다(`allowed`). 그 판정은 반드시
//! canonicalize 뒤에 한다: `..` 와 심볼릭/정션 링크로 루트 밖을 가리키는 경로가 문자열 비교만으로는
//! 통과하기 때문이다.
//!
//! 썸네일이 필수인 이유는 이 앱에 원본 파일을 서빙하는 asset protocol 이 없다는 것이다. 목록
//! 그리드는 여기서 만든 축소본만 받는다 — 전송은 썸네일 전용 스킴(`thumb_protocol.rs`)이 하고,
//! 캐시·디코드는 이 파일의 `thumb_jpeg` 가 한다.

use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, SystemTime};

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine as _;
use serde::Serialize;
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Manager, State};
use tokio::sync::Semaphore;

use super::still_image::StillLane;
use crate::error::{ErrorCode, IpcError};
use crate::git::types::FavoriteFolder;
use crate::i18n::text_files;
use crate::state::AppState;

/// 라이트박스 원본 한도 — `read_file_base64`(diff.rs)와 같은 이유·같은 값이다.
const MAX_READ_BYTES: u64 = 25 * 1024 * 1024;

/// 썸네일 한 변으로 허용하는 값. **이 넷만 받는다** — 프론트의 그리드 S/M/L 과 Ctrl+휠로 키운 칸(640)이고,
/// 임의의 수를 받으면 캐시 디렉터리가 크기마다 한 벌씩 불어난다.
pub(crate) const EDGES: [u32; 4] = [128, 192, 320, 640];

/// 썸네일 디코드 한도 — 헤더만 부풀린 파일 하나가 수 GB 를 할당하게 두지 않는다.
/// 8K 스크린샷(7680×4320 RGBA ≈ 127MiB)은 넉넉히 통과한다. `MAX_DECODE_ALLOC` 은 **입력 파일
/// 크기** 상한도 겸한다 — `Limits` 는 디코더를 만든 뒤에야 걸리는데 JPEG 디코더는 만들면서 파일
/// 전체를 메모리로 읽기 때문이다(`decode_thumb`).
const MAX_DECODE_EDGE: u32 = 16384;
const MAX_DECODE_ALLOC: u64 = 256 * 1024 * 1024;

/// 큰 이미지의 프로세스 전체 동시 디코드 상한. 요청은 창 수·보이는 칸 수만큼 몰려온다 — 디코드
/// 하나가 수백 MiB(픽셀 버퍼 `MAX_DECODE_ALLOC` 에 JPEG 는 입력 전체까지)를 쥘 수 있으므로 여기서 끊는다.
static BIG_DECODE_SLOTS: Semaphore = Semaphore::const_new(3);

/// 헤더 치수로 어림한 픽셀 버퍼(가로×세로×4)가 이 이하면 작은 이미지다 — 스크린샷·프레임 추출(670×1610
/// ≈ 4MiB)이 거의 전부 여기 든다. 8개가 동시에 돌아도 0.5GiB 를 넘지 않는다.
const SMALL_DECODE_ALLOC: u64 = 64 * 1024 * 1024;

/// 작은 이미지는 코어 수만큼 병렬로 푼다(`small_slot_count`). 3천 장 폴더에서 3슬롯이 곧 처리량 상한이었다.
fn small_decode_slots() -> &'static Semaphore {
    static SLOTS: OnceLock<Semaphore> = OnceLock::new();
    SLOTS.get_or_init(|| Semaphore::new(small_slot_count()))
}

/// 코어 하나는 UI·IPC 몫으로 남긴다. 아래로는 큰 이미지 슬롯(3)보다 적지 않게, 위로는 8.
fn small_slot_count() -> usize {
    std::thread::available_parallelism()
        .map_or(3, |n| n.get().saturating_sub(1))
        .clamp(3, 8)
}

/// 이보다 오래 다시 기록되지 않은 썸네일은 거둔다(`prune_thumb_cache`).
const THUMB_MAX_AGE: Duration = Duration::from_secs(30 * 24 * 60 * 60);
/// 기록 도중 죽어 남은 임시 파일 — 쓰기는 수 ms 라 한 시간이면 확실히 고아다.
const TMP_MAX_AGE: Duration = Duration::from_secs(60 * 60);

// ---- 게이트 -------------------------------------------------------------------------

/// 주어진 절대경로가 즐겨찾기 루트 **안**인지 확인하고, canonical 경로를 돌려준다.
///
/// 아래 커맨드들과 썸네일 스킴(`thumb_protocol.rs`)은 전부 첫 단계에서 이것을 부른다. 하나라도
/// 빠뜨리면 그 통로가 파일시스템 전체를 읽는다 — 프론트를 믿고 검사를 생략하지 마라.
///
/// 세 번째 통로: **디스크 열기 허용 폴더**(`disk_scan/open_grant.rs`). 리소스 모니터 창의 `disk_open_grant` 가, 스캔 결과
/// 안의 파일을 사용자가 "열기" 했을 때만 그 부모 폴더를 넣는다. 프로젝트와 같이 `.git` 을 거부하는 쪽 목록에 얹는다.
/// 이 함수(`allowed`)만 본다 — `roots` 로 판정하는 쓰기·삭제·이름 바꾸기 커맨드에는 열리지 않는다.
pub(crate) fn allowed(state: &State<'_, AppState>, path: &str) -> Result<PathBuf, IpcError> {
    let (favs, mut projects) = roots(state);
    projects.extend(crate::disk_scan::open_grant::disk_open_granted_dirs());
    allowed_in(Path::new(path), &favs, &projects)
}

/// `allowed` 가 보는 두 루트 목록 — 즐겨찾기 폴더, 등록된 프로젝트.
fn roots(state: &State<'_, AppState>) -> (Vec<String>, Vec<String>) {
    let favs: Vec<String> = state
        .settings
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .favorite_folders
        .iter()
        .map(|f| f.path.clone())
        .collect();
    let projects: Vec<String> = state
        .projects
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .map(|p| p.path.clone())
        .collect();
    (favs, projects)
}

/// 즐겨찾기 루트, 또는 **등록된 프로젝트 루트** 안인가 — 파일 트리의 폴더 "새 창으로 열기"가 이 창을
/// 쓴다. 프로젝트는 사용자가 명시적으로 등록한 폴더라 즐겨찾기와 같은 신뢰 수준이다(트리 커맨드도 그
/// 안을 전부 읽고 지운다). 다만 프로젝트 아래에서는 `.git` 을 거부한다 — `tree.rs` 파일 커맨드와 같은
/// 규칙이다: `fav_delete` 가 저장소를 깨뜨리고 `fav_open` 이 훅을 건드리는 통로가 되면 안 된다.
pub(super) fn allowed_in(target: &Path, favs: &[String], projects: &[String]) -> Result<PathBuf, IpcError> {
    if let Ok(p) = contained(target, favs) {
        return Ok(p);
    }
    let p = contained(target, projects)?;
    if p.components().any(
        |c| matches!(c, std::path::Component::Normal(os) if super::tree::is_dotgit_component(os)),
    ) {
        return Err(IpcError::new(ErrorCode::Io, text_files::invalid_path()));
    }
    Ok(p)
}

/// `allowed` 의 판정 본체 — `State` 없이 테스트할 수 있게 떼어 냈다.
///
/// **양쪽 다 `std::fs::canonicalize` 로 푼다(`dunce` 가 아니다).** Windows 에서 std 판은 늘
/// `\\?\C:\…`(VerbatimDisk)를 돌려주는데 `dunce` 는 그 접두를 260자 이하일 때만 벗긴다. 그러면
/// 짧은 루트는 `C:\…`(Disk), 깊은 하위 파일은 `\\?\C:\…` 로 갈려 `starts_with` 가 첫 성분(접두)부터
/// 어긋나고, 루트 안의 정당한 파일이 거부된다. 같은 함수로 풀면 접두 종류도 디스크상 대소문자도
/// 같아진다. 비교는 성분 단위라 `<root>-2` 같은 형제 폴더가 문자열 접두로 새지 않는다.
///
/// 돌려주는 값만 `dunce::simplified` 로 벗긴다 — 짧은 경로는 예전과 같은 모양이라 썸네일 캐시
/// 키가 바뀌지 않는다.
fn contained(target: &Path, roots: &[String]) -> Result<PathBuf, IpcError> {
    let target = std::fs::canonicalize(target)
        .map_err(|e| IpcError::new(ErrorCode::NotFound, text_files::fav_path_not_found(e)))?;
    for r in roots {
        // 루트도 canonicalize 한다 — 등록된 문자열이 심링크나 8.3 단축 경로일 수 있다.
        if let Ok(root) = std::fs::canonicalize(r) {
            if target.starts_with(&root) {
                return Ok(dunce::simplified(&target).to_path_buf());
            }
        }
    }
    Err(IpcError::new(
        ErrorCode::Io,
        text_files::fav_folder_not_registered(),
    ))
}

// ---- 목록 ---------------------------------------------------------------------------

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FavEntry {
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
    pub mtime_ms: u64,
    /// 만든 시각 = 이 폴더에 들어온 시각. 다운로드·복사·압축 해제한 파일은 수정 시각이 원본 것 그대로라 "최신순"은
    /// 둘 중 늦은 쪽을 본다(프론트 `favRecentMs`). 못 읽는 파일시스템(일부 Linux)은 0 — 수정 시각만 보게 된다.
    pub created_ms: u64,
    /// 확장자로 가른 종류 — 프론트가 아이콘·썸네일 대상·라이트박스 순서를 이걸로 정한다.
    pub kind: &'static str,
}

fn kind_of(name: &str, is_dir: bool) -> &'static str {
    if is_dir {
        return "dir";
    }
    let ext = Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        // 웹뷰·image 크레이트가 못 여는 것(heic·avif·tif…)은 ffmpeg 로 바꿔 보인다(still_image.rs).
        "png" | "jpg" | "jpeg" | "jfif" | "gif" | "webp" | "bmp" | "svg" | "ico" | "heic" | "heif" | "hif" | "avif"
        | "tif" | "tiff" | "tga" | "psd" | "dds" | "exr" | "qoi" | "jxl" => "image",
        "mp4" | "mov" | "webm" | "mkv" | "avi" => "video",
        _ => "other",
    }
}

fn mtime_ms(meta: &std::fs::Metadata) -> u64 {
    epoch_ms(meta.modified())
}

/// 시각을 못 읽으면 0 — 목록 한 줄의 정렬 키일 뿐이라 항목을 빼거나 목록 전체를 실패시킬 일이 아니다.
fn epoch_ms(t: std::io::Result<std::time::SystemTime>) -> u64 {
    t.ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// 한 폴더의 항목을 나열한다. 정렬·필터는 프론트가 한다(보기 설정이 거기 있다).
///
/// 숨김 파일은 제외한다 — 이 창의 목적은 "방금 찍은 스크린샷 찾기"이지 파일 관리가 아니다.
#[tauri::command(async)]
pub fn fav_list(state: State<'_, AppState>, path: String) -> Result<Vec<FavEntry>, IpcError> {
    let dir = allowed(&state, &path)?;
    let rd = std::fs::read_dir(&dir)
        .map_err(|e| IpcError::new(ErrorCode::Io, text_files::fav_folder_read_failed(e)))?;
    let mut out = Vec::new();
    for entry in rd.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') || is_hidden(&entry) {
            continue;
        }
        let Ok(meta) = entry.metadata() else { continue };
        let is_dir = meta.is_dir();
        out.push(FavEntry {
            kind: kind_of(&name, is_dir),
            name,
            is_dir,
            size: if is_dir { 0 } else { meta.len() },
            mtime_ms: mtime_ms(&meta),
            created_ms: epoch_ms(meta.created()),
        });
    }
    Ok(out)
}

#[cfg(windows)]
fn is_hidden(entry: &std::fs::DirEntry) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
    const FILE_ATTRIBUTE_SYSTEM: u32 = 0x4;
    entry
        .metadata()
        .map(|m| m.file_attributes() & (FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM) != 0)
        .unwrap_or(false)
}

#[cfg(not(windows))]
fn is_hidden(_entry: &std::fs::DirEntry) -> bool {
    false // 유닉스의 숨김은 점 파일뿐이고 그건 호출부가 이미 걸렀다
}

// ---- 썸네일 -------------------------------------------------------------------------

/// 원본 파일의 스탬프 — `fav_list` 가 준 (mtime ms, 크기). 썸네일 URL 이 `v=` 로 들고 온다.
pub(crate) type FileStamp = (u64, u64);

/// 축소본 JPEG 바이트. 같은 (경로·스탬프·edge) 조합은 디스크 캐시에서 **파일 읽기 한 번**으로
/// 나온다 — 메타데이터를 다시 묻지 않고 URL 의 스탬프로 키를 만든다(목록이 방금 읽은 값이다). 스탬프가
/// 거짓이어도 허용 루트 안의 **그 파일** 썸네일이 나갈 뿐이다 — 경로 판정은 호출부의 `allowed` 가 한다.
///
/// 디스크 일은 전부 blocking 풀에서 돈다(async 워커를 잡지 않게). 디코드는 크기별 슬롯 안에서만
/// (`decode_slots_for`) — 캐시 적중은 슬롯을 기다리지 않는다.
///
/// ponytail: 캐시는 나이로만 거둔다 — 30일 넘게 다시 기록되지 않은 항목을 프로세스당 첫 호출 때
/// 지운다(`prune_thumb_cache`). 항목당 수 KB 라 당장은 이걸로 충분하다. 한 달 안에 수만 장을 훑어
/// 용량이 문제가 되면 총량 상한 + 오래된 순 삭제(LRU)로 올린다.
pub(crate) async fn thumb_jpeg(
    app: &AppHandle,
    file: PathBuf,
    stamp: FileStamp,
    edge: u32,
) -> Result<Vec<u8>, IpcError> {
    let cache = thumb_cache_dir(app)
        .map(|d| d.join(format!("{}.jpg", thumb_cache_key(&file, stamp, edge))));
    let hit_path = cache.clone();
    // 읽기 실패는 전부 미스로 친다 — 대부분 "아직 없음"이고, 그 밖의 실패(잠금·권한)도 다시 만들면 된다.
    let hit = run_blocking(move || hit_path.and_then(|p| std::fs::read(p).ok())).await?;
    if let Some(bytes) = hit {
        return Ok(bytes);
    }
    let sniff = file.clone();
    if run_blocking(move || needs_ffmpeg(&sniff)).await? {
        let state = app.state::<AppState>();
        // Windows 의 HEIC 썸네일(≤320)은 그 안에서 WIC 가 먼저 한다 — ffmpeg 는 그게 못 했을 때만 찾는다.
        let find = || super::video::find_ffmpeg(app, state.inner());
        let buf = super::still_image::still_to_jpeg(find, &file, edge, 4, StillLane::Thumb).await?;
        if let Some(p) = cache {
            let bytes = buf.clone();
            // 캐시 기록 실패는 치명적이지 않다 — 다음번에 다시 만들 뿐이다.
            run_blocking(move || {
                if let Some(parent) = p.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                let _ = write_atomic(&p, &bytes);
            })
            .await?;
        }
        return Ok(buf);
    }
    let probe = file.clone();
    let slots = run_blocking(move || decode_slots_for(image_dims(&probe))).await?;
    in_decode_slot(slots, move || {
        let buf = decode_thumb(&file, edge)?;
        // 캐시 기록 실패는 치명적이지 않다 — 다음번에 다시 만들 뿐이다.
        if let Some(p) = &cache {
            if let Some(parent) = p.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let _ = write_atomic(p, &buf);
        }
        Ok(buf)
    })
    .await?
}

/// 캐시 키 — 정규 경로|mtime ms|크기|edge 의 sha256. **식을 바꾸면 기존 캐시가 통째로 무효가 된다**
/// (`tests/bench/folder-thumbs.mjs` 도 같은 식으로 자기 픽스처 키만 지운다).
fn thumb_cache_key(file: &Path, stamp: FileStamp, edge: u32) -> String {
    let mut h = Sha256::new();
    h.update(file.to_string_lossy().as_bytes());
    h.update(format!("|{}|{}|{edge}", stamp.0, stamp.1).as_bytes());
    format!("{:x}", h.finalize())
}

/// `app_cache_dir/thumbs` — 요청마다 OS 에 폴더 위치를 묻지 않게 한 번만 푼다. 첫 호출에 오래된
/// 캐시를 치우러 보낸다(기다리지 않는다 — 치우기가 첫 썸네일을 늦출 이유가 없다).
fn thumb_cache_dir(app: &AppHandle) -> Option<&'static Path> {
    static DIR: OnceLock<Option<PathBuf>> = OnceLock::new();
    DIR.get_or_init(|| {
        let dir = match app.path().app_cache_dir() {
            Ok(d) => d.join("thumbs"),
            Err(e) => {
                // 캐시 없이도 썸네일은 나간다 — 매번 디코드할 뿐이다.
                log::warn!("[thumbs] 캐시 폴더를 알 수 없어 캐시 없이 동작합니다: {e}"); // i18n-ok: 로그
                return None;
            }
        };
        let prune = dir.clone();
        tauri::async_runtime::spawn_blocking(move || {
            let n = prune_thumb_cache(&prune, SystemTime::now());
            if n > 0 {
                log::info!("썸네일 캐시 {n}개를 정리했습니다");
            }
        });
        Some(dir)
    })
    .as_deref()
}

async fn run_blocking<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, IpcError> {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|e| IpcError::new(ErrorCode::Io, text_files::fav_thumb_task_failed(e)))
}

/// `work` 를 `slots` 의 슬롯 하나를 쥔 채 blocking 풀에서 돌린다.
///
/// 슬롯은 blocking 작업 안으로 옮겨 쥔다 — 호출 쪽 future 가 먼저 사라져도(창을 닫아 요청이 끊겨도)
/// 작업이 끝날 때까지 상한이 지켜진다. (`let _ = acquire()` 로 받으면 그 자리에서 놓아 상한이 사라진다.)
async fn in_decode_slot<T: Send + 'static>(
    slots: &'static Semaphore,
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, IpcError> {
    // 세마포어를 닫지 않으므로 acquire 는 실패하지 않는다.
    let permit = slots
        .acquire()
        .await
        .map_err(|e| IpcError::new(ErrorCode::Io, text_files::fav_thumb_wait_failed(e)))?;
    run_blocking(move || {
        let _permit = permit;
        work()
    })
    .await
}

/// 헤더 치수로 픽셀 버퍼를 어림해 슬롯을 고른다. 치수를 모르면 큰 쪽 — 모르는 것은 크다고 친다.
fn decode_slots_for(dims: Option<(u32, u32)>) -> &'static Semaphore {
    match dims {
        Some((w, h)) if u64::from(w) * u64::from(h) * 4 <= SMALL_DECODE_ALLOC => small_decode_slots(),
        _ => &BIG_DECODE_SLOTS,
    }
}

/// 헤더만 읽어 치수를 낸다. 못 읽으면 None — 그 실패는 뒤따르는 `decode_thumb` 가 제 문장으로 알린다.
///
/// JPEG 는 image 를 거치지 않는다: image 의 JPEG 디코더(zune)는 치수만 물어도 생성자에서 **파일 전체를**
/// 읽는다(`decode_thumb` 주석) — 슬롯을 고르기도 전에 큰 파일을 통째로 쥐게 된다.
fn image_dims(file: &Path) -> Option<(u32, u32)> {
    let reader = image::ImageReader::open(file).ok()?.with_guessed_format().ok()?;
    if reader.format() == Some(image::ImageFormat::Jpeg) {
        let mut d = jpeg_decoder::Decoder::new(BufReader::new(File::open(file).ok()?));
        d.read_info().ok()?;
        let info = d.info()?;
        return Some((u32::from(info.width), u32::from(info.height)));
    }
    reader.into_dimensions().ok()
}

/// 파일 하나를 `edge` 안에 들어가게 줄여 JPEG q80 바이트로 만든다(blocking — 호출부가 풀에서 돌린다).
///
/// 디코더는 **내용으로** 고른다(`with_guessed_format`) — 확장자만 믿으면 `.png` 로 저장된 JPEG 가
/// 열리지 않는다. 한도(파일 크기·치수·할당)는 디코드 **전에** 걸고, 걸리면 일반 디코드 실패와 다른
/// 문장으로 알린다.
fn decode_thumb(file: &Path, edge: u32) -> Result<Vec<u8>, IpcError> {
    let open_err =
        |e: String| IpcError::new(ErrorCode::Io, text_files::fav_image_open_failed(e));
    let too_big = |what: String| {
        IpcError::new(
            ErrorCode::Io,
            text_files::fav_thumb_image_too_large(what),
        )
    };
    // 입력 크기는 `Limits` 가 못 막는다 — image 0.25 는 `decode()` 에서 디코더를 먼저 만들고 그 뒤에
    // 한도를 거는데, JPEG 디코더는 생성자에서 파일 전체를 `read_to_end` 한다. 내용 스니핑이라
    // 확장자와 무관하게 FF D8 FF 로 시작하면 전부 그 길을 탄다.
    let len = std::fs::metadata(file)
        .map_err(|e| open_err(e.to_string()))?
        .len();
    if len > MAX_DECODE_ALLOC {
        return Err(too_big(text_files::fav_thumb_file_size_mib(len >> 20)));
    }
    let img = match decode_jpeg_scaled(file, edge) {
        Some(img) => img,
        None => {
            let mut reader = image::ImageReader::open(file)
                .and_then(|r| r.with_guessed_format())
                .map_err(|e| open_err(e.to_string()))?;
            // `Limits` 는 non_exhaustive — 기본값에서 필드만 바꾼다.
            let mut limits = image::Limits::default();
            limits.max_image_width = Some(MAX_DECODE_EDGE);
            limits.max_image_height = Some(MAX_DECODE_EDGE);
            limits.max_alloc = Some(MAX_DECODE_ALLOC);
            reader.limits(limits);
            reader.decode().map_err(|e| match e {
                image::ImageError::Limits(l) => too_big(l.to_string()),
                e => open_err(e.to_string()),
            })?
        }
    }
    .thumbnail(edge, edge);
    let mut buf = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut std::io::Cursor::new(&mut buf), 80)
        .encode_image(&img)
        .map_err(|e| IpcError::new(ErrorCode::Io, text_files::fav_thumb_encode_failed(e)))?;
    Ok(buf)
}

/// JPEG 를 **IDCT 축소 디코드**로 필요한 해상도만 푼다 — 긴 변이 `edge` 이상이 되는 가장 작은 배율
/// (1/8·1/4·1/2·1, `jpeg_decoder::Decoder::scale`). 결과는 호출부가 `thumbnail(edge, edge)` 로 마저 줄이므로
/// "edge 안에 맞춤" 규칙은 전체 디코드와 같다. 670×1610 프레임을 192 로 줄일 때 1/8(84×202)만 풀면 된다
/// — 실측(릴리스, 실제 프레임 300장) 장당 7.2ms → 3.3ms. image 가 쓰는 zune-jpeg 에는 축소 디코드가 없다.
///
/// None = 이 길로 못 푼다(JPEG 아님·CMYK·16비트·손상·한도 초과) — 호출부가 image 로 다시 열어 종전과 같은
/// 결과·같은 오류 문장을 낸다. EXIF 방향은 종전(image `decode`)처럼 반영하지 않는다.
fn decode_jpeg_scaled(file: &Path, edge: u32) -> Option<image::DynamicImage> {
    let mut f = BufReader::new(File::open(file).ok()?);
    // image 의 내용 스니핑과 같은 기준(FF D8 FF) — 읽지 않고 버퍼만 들여다본다.
    if !f.fill_buf().ok()?.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return None;
    }
    let mut d = jpeg_decoder::Decoder::new(f);
    d.set_max_decoding_buffer_size(usize::try_from(MAX_DECODE_ALLOC).ok()?);
    d.read_info().ok()?;
    let info = d.info()?;
    if u32::from(info.width) > MAX_DECODE_EDGE || u32::from(info.height) > MAX_DECODE_EDGE {
        return None; // 한도 위반 문장은 image 경로가 낸다(`Limits`)
    }
    let rgb = match info.pixel_format {
        jpeg_decoder::PixelFormat::RGB24 => true,
        jpeg_decoder::PixelFormat::L8 => false,
        jpeg_decoder::PixelFormat::L16 | jpeg_decoder::PixelFormat::CMYK32 => return None,
    };
    let req = u16::try_from(edge).ok()?;
    let (w, h) = d.scale(req, req).ok()?;
    let px = d.decode().ok()?;
    let (w, h) = (u32::from(w), u32::from(h));
    if rgb {
        image::RgbImage::from_raw(w, h, px).map(image::DynamicImage::ImageRgb8)
    } else {
        image::GrayImage::from_raw(w, h, px).map(image::DynamicImage::ImageLuma8)
    }
}

/// `path` 를 원자적으로 쓴다 — 같은 폴더의 고유 임시 파일에 쓰고 rename 한다.
///
/// 제자리 `fs::write` 는 도중에 죽으면 잘린 `<key>.jpg` 를 남기고, 키가 원본 mtime 이라 원본이
/// 바뀌기 전까지 캐시 히트가 그 깨진 바이트를 계속 내준다. 임시 이름의 pid·순번은 같은 키를
/// 동시에 만드는 두 호출(두 창, 같은 identifier 로 뜬 두 프로세스)이 서로를 밟지 않게 한다.
fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let tmp = path.with_extension(format!(
        "{}-{}.tmp",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let r = std::fs::write(&tmp, bytes).and_then(|()| std::fs::rename(&tmp, path));
    if r.is_err() {
        // 대상은 건드리지 않는다 — 다른 쪽이 먼저 확정했으면 그걸로 충분하다.
        let _ = std::fs::remove_file(&tmp);
    }
    r
}

/// 썸네일 캐시 폴더를 나이로 거두고 지운 개수를 돌려준다.
///
/// - `*.tmp` 가 `TMP_MAX_AGE` 보다 오래됐으면 — `write_atomic` 도중 죽은 고아다.
/// - `*.jpg` 가 `THUMB_MAX_AGE` 보다 오래 기록되지 않았으면. 캐시 히트는 mtime 을 건드리지 않아
///   자주 보는 썸네일도 한 달에 한 번은 다시 만들어진다 — 디코드 한 번 값이라 싸다.
///
/// 그 밖의 파일과 미래 mtime(시계 되감김 — 나이를 모른다)은 남긴다.
fn prune_thumb_cache(dir: &Path, now: SystemTime) -> usize {
    let Ok(rd) = std::fs::read_dir(dir) else { return 0 };
    let mut removed = 0;
    for entry in rd.flatten() {
        let path = entry.path();
        let max_age = match path.extension().and_then(|e| e.to_str()) {
            Some("tmp") => TMP_MAX_AGE,
            Some("jpg") => THUMB_MAX_AGE,
            _ => continue,
        };
        let Ok(mtime) = entry.metadata().and_then(|m| m.modified()) else { continue };
        if now.duration_since(mtime).is_ok_and(|age| age > max_age)
            && std::fs::remove_file(&path).is_ok()
        {
            removed += 1;
        }
    }
    removed
}

// ---- 원본 읽기 ----------------------------------------------------------------------

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FavBytes {
    pub mime: String,
    pub base64: String,
    /// **원본 파일**의 정체(`diff::stamp_of` — `read_file_base64` 와 같은 값). 변환본(HEIC→JPEG)이어도 원본 것이다 —
    /// 편집기·"회전한 대로 저장"이 `fav_write_image` 의 `expected_stamp` 로 되돌려 준다(태스크 76 D10).
    pub stamp: Option<String>,
    /// 변환본(HEIC→JPEG)일 때만: 원본 EXIF 의 TIFF 블록(base64, `exif::exif_tiff_block`). ffmpeg JPEG 에는 메타데이터가
    /// 없어서, 편집기가 JPEG 로 저장할 때 이것을 APP1 로 옮겨 심는다. 원본 그대로 보낼 때는 프론트가 원본 바이트에서 직접 뜬다.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exif_tiff: Option<String>,
}

/// 원본의 EXIF TIFF 블록(base64 — 앞부분, HEIF 면 끝부분까지). 못 읽으면 None — 메타데이터 때문에 사진 열기를 실패시키지
/// 않는다(같은 파일을 ffmpeg 가 방금 읽었으니 읽기 오류는 여기까지 거의 안 온다).
fn exif_tiff_b64(file: &Path) -> Option<String> {
    use std::io::Read;
    let mut head = Vec::new();
    File::open(file).and_then(|f| f.take(super::exif::EXIF_SCAN_BYTES).read_to_end(&mut head)).ok()?;
    super::exif::exif_in_head_or_heif_tail(file, &head, |b| super::exif::exif_tiff_block(b).map(|t| B64.encode(t)))
}

/// 웹뷰가 못 그리는 형식을 뷰어용으로 바꿀 때의 긴 변·mjpeg 품질(2 = 좋은 쪽). 글자 인식도 **같은 그림**을 읽어야
/// 글자 상자가 화면 그림 위에 맞는다(fav_ocr_image).
const LIGHTBOX_MAX_EDGE: u32 = 4096;
const LIGHTBOX_JPEG_Q: u8 = 2;

/// 라이트박스가 쓰는 원본. 썸네일과 달리 파일 그대로이므로 한도를 건다.
///
/// 웹뷰가 못 그리는 형식(HEIC·AVIF·TIFF…, 확장자가 jpeg 여도 내용이 HEIC 면)은 ffmpeg 로 JPEG 로 바꿔 보낸다 — 긴 변
/// 4096 까지(4K 사진은 원래 크기 그대로). 바꾼 결과는 원본 크기 한도를 받지 않는다(원본은 ffmpeg 가 프로세스 밖에서 읽는다).
#[tauri::command(async)]
pub async fn fav_read(app: AppHandle, state: State<'_, AppState>, path: String) -> Result<FavBytes, IpcError> {
    let file = allowed(&state, &path)?;
    let sniff = file.clone();
    if !run_blocking(move || webview_shows(&sniff)).await? {
        // 스탬프는 변환 **전에** 뜬다 — 변환하는 사이에 바뀌었으면 저장 때 충돌로 잡히게.
        let meta = tokio::fs::metadata(&file)
            .await
            .map_err(|e| IpcError::new(ErrorCode::NotFound, text_files::could_not_read_file(e)))?;
        let find = || super::video::find_ffmpeg(&app, state.inner());
        let jpg = super::still_image::still_to_jpeg(find, &file, LIGHTBOX_MAX_EDGE, LIGHTBOX_JPEG_Q, StillLane::View).await?;
        let exif_file = file.clone();
        return Ok(FavBytes {
            mime: "image/jpeg".into(),
            base64: B64.encode(&jpg),
            stamp: super::diff::stamp_of(&meta),
            exif_tiff: run_blocking(move || exif_tiff_b64(&exif_file)).await?,
        });
    }
    run_blocking(move || {
        let meta = std::fs::metadata(&file)
            .map_err(|e| IpcError::new(ErrorCode::NotFound, text_files::could_not_read_file(e)))?;
        if meta.len() > MAX_READ_BYTES {
            return Err(IpcError::new(ErrorCode::Io, text_files::fav_read_too_large_25mb()));
        }
        let bytes = std::fs::read(&file)
            .map_err(|e| IpcError::new(ErrorCode::Io, text_files::could_not_read_file(e)))?;
        Ok(FavBytes {
            mime: mime_of(&file).to_string(),
            base64: B64.encode(&bytes),
            stamp: super::diff::stamp_of(&meta),
            exif_tiff: None,
        })
    })
    .await?
}

/// ISO-BMFF 정지 이미지(HEIC·HEIF·AVIF)인가 — 4~8 바이트가 `ftyp`. 확장자가 jpeg 인 HEIC(휴대폰 내보내기)도 잡는다.
pub(crate) fn is_isobmff(file: &Path) -> bool {
    use std::io::Read;
    let mut head = [0u8; 8];
    File::open(file).and_then(|mut f| f.read_exact(&mut head)).is_ok() && &head[4..8] == b"ftyp"
}

pub(crate) fn ext_lower(file: &Path) -> String {
    file.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase()
}

/// 웹뷰 `<img>` 가 그대로 그리는가(세 OS 웹뷰 공통 — WebKitGTK 는 HEIC·AVIF 를 못 그린다).
fn webview_shows(file: &Path) -> bool {
    matches!(ext_lower(file).as_str(), "png" | "jpg" | "jpeg" | "jfif" | "gif" | "webp" | "bmp" | "svg" | "ico")
        && !is_isobmff(file)
}

/// 썸네일을 ffmpeg 로 만들어야 하는가 — image 크레이트가 내용으로 형식을 못 알아보거나(heic·avif), 알아봐도 이 빌드에
/// 그 디코더가 없을 때(tif·ico). svg 는 ffmpeg 도 못 그려 종전처럼 아이콘으로 남긴다(실패마다 ffmpeg 를 띄우지 않게).
fn needs_ffmpeg(file: &Path) -> bool {
    if ext_lower(file) == "svg" {
        return false;
    }
    if is_isobmff(file) {
        return true;
    }
    let format = image::ImageReader::open(file).and_then(|r| r.with_guessed_format()).ok().and_then(|r| r.format());
    !format.is_some_and(|f| f.reading_enabled())
}

fn mime_of(p: &Path) -> &'static str {
    match p
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "png" => "image/png",
        "jpg" | "jpeg" | "jfif" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "svg" => "image/svg+xml",
        "ico" => "image/x-icon",
        _ => "application/octet-stream",
    }
}

// ---- 사진 뷰어: 정보 · 글자 인식 (태스크 76 D6·D7) ---------------------------------------

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FavImageInfo {
    /// 내용으로 가른 형식(JPEG·PNG·HEIC…) — 못 가르면 확장자 대문자.
    pub format: String,
    /// **보이는 방향**(EXIF 회전 반영) 기준 치수. image 크레이트가 헤더를 못 읽는 형식(HEIC 등)은 None —
    /// 프론트가 디코드한 그림 크기로 채운다.
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub bytes: u64,
    pub modified_ms: u64,
    pub exif: Option<super::exif::ExifSummary>,
}

/// 사진 뷰어 정보 패널·아래 줄의 형식·해상도. 파일 앞 1MB 만 읽는다(EXIF 는 거기 있다 — 다시 저장된 HEIC 는 끝 1MB).
#[tauri::command(async)]
pub fn fav_image_info(state: State<'_, AppState>, path: String) -> Result<FavImageInfo, IpcError> {
    let file = allowed(&state, &path)?;
    image_info(&file)
}

fn image_info(file: &Path) -> Result<FavImageInfo, IpcError> {
    use std::io::Read;
    let read_err = |e: std::io::Error| IpcError::new(ErrorCode::Io, text_files::could_not_read_file(e));
    let meta = std::fs::metadata(file).map_err(read_err)?;
    let mut head = Vec::new();
    File::open(file)
        .and_then(|f| f.take(super::exif::EXIF_SCAN_BYTES).read_to_end(&mut head))
        .map_err(read_err)?;
    let exif = super::exif::exif_in_head_or_heif_tail(file, &head, super::exif::parse_exif);
    // 웹뷰는 EXIF 방향대로 돌려 그린다 — 옆으로 눕힌 방향(5~8)이면 헤더의 가로·세로가 화면과 뒤바뀐다.
    let sideways = matches!(exif.as_ref().and_then(|e| e.orientation), Some(5..=8));
    let dims = image_dims(file).map(|(w, h)| if sideways { (h, w) } else { (w, h) });
    Ok(FavImageInfo {
        format: format_label(file, &head),
        width: dims.map(|d| d.0),
        height: dims.map(|d| d.1),
        bytes: meta.len(),
        modified_ms: mtime_ms(&meta),
        exif,
    })
}

/// ftyp 브랜드(대표·호환)에 AVIF 가 있는가 — `head` 는 4~8 바이트가 `ftyp` 인 파일 머리. WIC 썸네일도 이걸로 코덱 갈래를
/// 가른다(`still_image_wic.rs`).
pub(crate) fn ftyp_is_avif(head: &[u8]) -> bool {
    let Some(size) = head.get(..4) else { return false };
    let declared = u32::from_be_bytes([size[0], size[1], size[2], size[3]]) as usize;
    // 상자가 선언보다 짧게 잘렸으면 브랜드는 대표 브랜드만 본다(아래 get 이 None).
    let brands = head.get(8..declared.min(head.len())).unwrap_or(&[]);
    brands.chunks_exact(4).any(|b| b == b"avif" || b == b"avis")
}

/// 형식 이름 — ISO-BMFF 는 ftyp 브랜드로 HEIC/AVIF, 그 밖은 image 의 내용 스니핑, 둘 다 모르면 확장자.
/// 확장자만 jpeg 인 HEIC(휴대폰 내보내기)가 "JPEG" 로 보이면 "왜 다른 앱에서 안 열리지"가 된다.
fn format_label(file: &Path, head: &[u8]) -> String {
    if head.get(4..8) == Some(b"ftyp") {
        return if ftyp_is_avif(head) { "AVIF" } else { "HEIC" }.to_string();
    }
    match image::guess_format(head) {
        Ok(f) => format!("{f:?}").to_ascii_uppercase(),
        Err(_) => ext_lower(file).to_ascii_uppercase(),
    }
}

/// 사진 뷰어의 [글자 인식] — `ocr_image` 와 같은 파이프라인(크기 상한 → 디코드 → 두 패스 인식)을 절대경로로.
///
/// 상자 좌표는 **뷰어가 보는 그림의 px** 여야 뷰어가 그대로 얹는다. 그래서 웹뷰가 못 그리는 형식은 `fav_read` 와
/// 같은 변환(긴 변 4096·q2 — 바꾸면 둘 다 바꿔라)을 거치고, JPEG 는 EXIF 방향을 픽셀에 적용한다: 웹뷰는 방향대로
/// 돌려 그리는데 image 크레이트는 돌리지 않고 풀어, 세로 사진을 옆으로 누운 채 읽고 상자도 어긋난다.
#[tauri::command(async)]
pub async fn fav_ocr_image(
    app: AppHandle,
    state: State<'_, AppState>,
    path: String,
) -> Result<super::ocr::OcrResult, IpcError> {
    use crate::i18n::text_git_net;
    let file = allowed(&state, &path)?;
    let sniff = file.clone();
    let bytes = if run_blocking(move || webview_shows(&sniff)).await? {
        // 크기를 먼저 본다 — 읽고 나서 거절하면 거대 파일도 일단 메모리에 올렸다가 버린다.
        let meta = tokio::fs::metadata(&file)
            .await
            .map_err(|e| IpcError::new(ErrorCode::Io, text_git_net::ocr_file_stat_failed(&path, e)))?;
        if meta.len() > super::diff::MAX_IMAGE_BYTES as u64 {
            return Err(IpcError::new(ErrorCode::Io, text_git_net::ocr_file_too_large()));
        }
        tokio::fs::read(&file)
            .await
            .map_err(|e| IpcError::new(ErrorCode::Io, text_git_net::ocr_file_read_failed(&path, e)))?
    } else {
        // ffmpeg 변환본은 이미 바로 선 그림이고 EXIF 가 없다(still_image.rs 의 회전 적용) — decode_upright 가 손대지 않는다.
        let find = || super::video::find_ffmpeg(&app, state.inner());
        super::still_image::still_to_jpeg(find, &file, LIGHTBOX_MAX_EDGE, LIGHTBOX_JPEG_Q, StillLane::View).await?
    };
    let img = tokio::task::spawn_blocking(move || super::ocr::decode_upright(&bytes))
        .await
        .map_err(super::ocr::join_err)??;
    super::ocr::recognize_any_orientation(img).await
}

// ---- 사진 쓰기: 편집기 경로 모드 · 회전한 대로 저장 (태스크 76 D10·D11) ----------------------

/// 폴더 창의 이미지 편집기(경로 모드)와 사진 뷰어 "회전한 대로 저장"의 저장 — `write_file_bytes` 의 절대경로판.
/// 오류 계약(`Conflict`·`AlreadyExists`·64MB·링크 거부)과 반환(쓴 직후의 새 stamp)이 같다(`tree::checked_write_bytes`).
/// 다른 점은 쓰기가 원자적이라는 것 하나 — 이 창이 다루는 것은 레포 밖 사진(되돌릴 git 이 없다)이라, 도중에 죽어
/// 잘린 원본이 남으면 안 된다.
#[tauri::command(async)]
pub async fn fav_write_image(
    state: State<'_, AppState>,
    path: String,
    base64: String,
    overwrite: bool,
    expected_stamp: Option<String>,
) -> Result<Option<String>, IpcError> {
    let (favs, projects) = roots(&state);
    write_image_in(&path, &base64, overwrite, expected_stamp.as_deref(), &favs, &projects).await
}

/// `fav_write_image` 의 본체 — `State` 없이 테스트할 수 있게 떼어 냈다.
///
/// 게이트는 **상위 폴더**에 건다 — 대상은 아직 없을 수 있다(다른 이름으로 저장). 이름 성분은 트리·`fav_rename` 과 같은
/// 규칙(구분자·`..`·`.git`·예약 장치명)이고, 이름은 다듬지 않고 받은 그대로 쓴다(다듬으면 다른 파일을 덮을 수 있다).
/// 읽기 게이트(`allowed_in`)는 즐겨찾기 아래의 `.git` 을 열어 두지만 쓰기는 상위 경로 어디에도 `.git` 을 받지 않는다 —
/// 트리 커맨드와 같은 규칙이고, 사진 저장이 훅을 심는 통로가 되면 안 된다.
async fn write_image_in(
    path: &str,
    base64: &str,
    overwrite: bool,
    expected_stamp: Option<&str>,
    favs: &[String],
    projects: &[String],
) -> Result<Option<String>, IpcError> {
    let raw = Path::new(path);
    let (Some(parent), Some(name)) = (raw.parent(), raw.file_name().and_then(|n| n.to_str())) else {
        return Err(IpcError::new(ErrorCode::Io, text_files::invalid_path()));
    };
    super::tree::validate_new_name(name)?;
    super::tree::validate_rel_file(name)?;
    let dir = allowed_in(parent, favs, projects)?;
    if dir.components().any(
        |c| matches!(c, std::path::Component::Normal(os) if super::tree::is_dotgit_component(os)),
    ) {
        return Err(IpcError::new(ErrorCode::Io, text_files::invalid_path()));
    }
    let target = dir.join(name);
    let bytes = super::tree::checked_write_bytes(&target, base64, overwrite, expected_stamp).await?;
    let dest = target.clone();
    run_blocking(move || write_atomic(&dest, &bytes))
        .await?
        .map_err(super::tree::write_io_err)?;
    // 메타를 못 읽으면 None — 다음 저장의 충돌 검사를 건너뛸 뿐이다(`write_file_bytes` 와 같다).
    Ok(tokio::fs::metadata(&target).await.ok().as_ref().and_then(super::diff::stamp_of))
}

// ---- OS 로 넘기기 -------------------------------------------------------------------

/// 기본 앱으로 열거나(`default`) 탐색기에서 위치를 보여준다(`reveal`).
///
/// 폴더의 `default` 는 **그 폴더 자체**를 탐색기로 연다(`open_explorer`) — 창 툴바의 "탐색기에서
/// 이 폴더 열기"가 이것이다. `reveal` 은 부모를 열고 항목을 선택하므로 폴더에 쓰면 한 단계 위가
/// 열린다. 파일의 `default` 만 `run_file` 로 간다(리눅스 `run_file` 은 먼저 직접 exec 를 시도하므로
/// 폴더를 넘기면 안 된다).
///
/// **`open.rs` 의 것을 그대로 쓴다.** 새로 `Command::new("explorer")` 를 부르면 안 된다 —
/// 거기엔 `spawn_launcher` 의 systemd-run 위임과 좀비 회수가 들어 있고, 그게 없어서
/// 2026-08-01 에 프로세스가 387개까지 쌓여 앱이 통째로 SIGKILL 당했다(CLAUDE.md).
#[tauri::command(async)]
pub fn fav_open(state: State<'_, AppState>, path: String, how: String) -> Result<(), IpcError> {
    let p = allowed(&state, &path)?;
    match launch_for(&how, p.is_dir()) {
        Launch::Reveal => super::open::reveal(&p),
        Launch::Explorer => super::open::open_explorer(&p),
        Launch::Run => super::open::run_file(&p),
    }
}

/// 즐겨찾기 폴더 안의 항목을 **휴지통으로 보낸다**(영구 삭제가 아니다).
///
/// 미리보기 패널(FolderPeek)의 삭제는 확인창 없이 한 번에 나가는 동선이다 — 그래야 "스크린샷
/// 찍고 바로 정리"가 성립한다. 그 대가로 **되돌릴 수 있어야 한다**: 오발 한 번에 스크린샷이
/// 영영 사라지면 안 되므로 `std::fs::remove_file` 이 아니라 OS 휴지통으로 보낸다
/// (Windows 휴지통 / macOS 휴지통 / freedesktop Trash — `trash` 크레이트가 세 경로를 덮는다).
///
/// 허용 루트 검사는 다른 `fav_*` 와 **같은 `allowed`** 를 쓴다. 이 커맨드만 따로 검사하면
/// 루트 규칙이 두 벌이 되고, 파괴적인 쪽이 느슨해지는 건 시간 문제다.
///
/// 여러 개(폴더 창의 다중 선택)는 **전부 검사한 뒤** 한 번에 보낸다 — 하나라도 루트 밖이면 아무것도 지우지 않는다.
/// 한 번에 보내는 이유: Windows 는 휴지통 이동 하나가 셸 작업 하나라, 수백 장을 하나씩 부르면 그만큼 느리다.
#[tauri::command(async)]
pub fn fav_delete(state: State<'_, AppState>, paths: Vec<String>) -> Result<(), IpcError> {
    let (favs, projects) = roots(&state);
    let ps = fav_delete_targets(&paths, &favs, &projects)?;
    if ps.is_empty() {
        return Ok(());
    }
    trash::delete_all(&ps)
        .map_err(|e| IpcError::new(ErrorCode::Io, text_files::fav_trash_failed(e)))
}

/// 폴더 창 [압축하기] — 고른 항목(같은 폴더)을 그 폴더의 `<이름>.zip`·`<이름>.7z` 로 묶고 만든 파일의 경로를 돌려준다.
/// 원본도 압축 파일이 생길 폴더도 허용 루트 안이어야 한다 — 루트 자신을 고르면 파일이 루트 밖(부모)에 생기므로 그 폴더도 검사한다.
#[tauri::command(async)]
pub async fn fav_archive(
    state: State<'_, AppState>,
    paths: Vec<String>,
    format: crate::file_manager::local_archive::FmArchiveFormat,
    level: crate::file_manager::local_archive::FmArchiveLevel,
) -> Result<String, IpcError> {
    let (favs, projects) = roots(&state);
    let items = fav_delete_targets(&paths, &favs, &projects)?;
    if let Some(dir) = items.first().and_then(|p| p.parent()) {
        allowed_in(dir, &favs, &projects)?;
    }
    tokio::task::spawn_blocking(move || crate::file_manager::local_archive::fm_archive_beside(&items, format, level))
        .await
        .map_err(|e| IpcError::new(ErrorCode::Io, crate::i18n::text_file_manager::fm_zip_failed(&paths.join(", "), &e)))?
        .map(|p| p.to_string_lossy().into_owned())
}

/// 폴더 창 [여기에 풀기] — zip · 7z 옆에 새 폴더를 만들어 푼다(zip 은 파일 매니저의 `fm_local_unzip` 과 같은 본체 · 같은 zip slip 검사).
#[tauri::command(async)]
pub async fn fav_extract(state: State<'_, AppState>, path: String) -> Result<String, IpcError> {
    let (favs, projects) = roots(&state);
    let archive = allowed_in(Path::new(&path), &favs, &projects)?;
    if let Some(dir) = archive.parent() {
        allowed_in(dir, &favs, &projects)?;
    }
    tokio::task::spawn_blocking(move || crate::file_manager::local_unzip::fm_extract_beside(&archive))
        .await
        .map_err(|e| IpcError::new(ErrorCode::Io, crate::i18n::text_file_manager::fm_unzip_failed(&path, &e)))?
        .map(|p| p.to_string_lossy().into_owned())
}

fn fav_delete_targets(paths: &[String], favs: &[String], projects: &[String]) -> Result<Vec<PathBuf>, IpcError> {
    paths.iter().map(|p| allowed_in(Path::new(p), favs, projects)).collect()
}

/// 폴더 창 ⌘C — 고른 항목을 **파일로** 클립보드에 올린다. 탐색기·메신저에 붙이면 고른 개수만큼 붙는다
/// (사용자 요청 2026-11-09: 경로 텍스트만 올라가서 3장을 골라 복사해도 파일로는 붙지 않았다).
///
/// Windows 는 경로 텍스트(`text`)도 같은 클립보드에 함께 둔다 — 텍스트만 받는 곳(외부 터미널의 Claude 프롬프트)이
/// 종전처럼 경로를 받는다. 우리 터미널은 `term_paste` 가 파일 목록을 먼저 보고 경로로 바꾼다.
/// macOS·Linux 는 arboard 가 한 번에 한 형식만 올린다 — 파일 URL 만 두고, 우리 터미널은 `term_paste` 가 읽는다.
///
/// 클립보드에 올리는 건 **넘어온 문자열 그대로**다 — `allowed` 의 canonicalize 결과는 Windows 에서 `\\?\` 가 붙어
/// 탐색기가 못 받는다. 검사는 그대로 거친다(루트 밖 경로를 클립보드로 빼내는 통로가 되지 않게).
#[tauri::command(async)]
pub fn fav_copy_files(state: State<'_, AppState>, paths: Vec<String>, text: String) -> Result<(), IpcError> {
    let (favs, projects) = roots(&state);
    fav_delete_targets(&paths, &favs, &projects)?;
    if paths.is_empty() {
        return Ok(());
    }
    clipboard_set_files(&paths, &text)
        .map_err(|e| IpcError::new(ErrorCode::Io, crate::i18n::text_git_net::clipboard_write_failed(e)))
}

/// 폴더 창에서 고른 항목을 끌어 앱 밖·메인 창 파일 트리로 — OS 네이티브 드래그(복사만). 트리는 탐색기에서 끌어 온
/// 파일처럼 받아 그 폴더에 복사한다(사용자 요청 2026-11-16). `fav_copy_files` 와 같은 이유로 검사만 거치고 넘어온
/// 문자열 그대로 넘긴다(canonicalize 결과의 `\\?\` 는 받는 쪽이 못 읽는다).
#[tauri::command(async)]
pub async fn fav_start_os_drag(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
    paths: Vec<String>,
) -> Result<bool, IpcError> {
    let (favs, projects) = roots(&state);
    fav_delete_targets(&paths, &favs, &projects)?;
    super::tree::start_native_file_drag(app, window, paths.into_iter().map(PathBuf::from).collect()).await
}

#[cfg(windows)]
fn clipboard_set_files(paths: &[String], text: &str) -> Result<(), String> {
    use clipboard_win::{options::NoClear, raw, Clipboard};
    // 다른 프로세스가 OpenClipboard 를 쥔 수십 ms 동안은 열리지 않는다 — capture_to_clipboard 와 같은 백오프.
    // (clipboard-win 의 new_attempts 는 Sleep(0) 이라 그 틈을 못 넘긴다.)
    let mut opened = Clipboard::new();
    for i in 0..8 {
        if opened.is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(40 + i * 10));
        opened = Clipboard::new();
    }
    let _clip = opened.map_err(|e| e.to_string())?;
    raw::empty().map_err(|e| e.to_string())?;
    raw::set_file_list_with(paths, NoClear).map_err(|e| e.to_string())?;
    raw::set_string_with(text, NoClear).map_err(|e| e.to_string())
}

#[cfg(not(windows))]
fn clipboard_set_files(paths: &[String], _text: &str) -> Result<(), String> {
    let mut cb = arboard::Clipboard::new().map_err(|e| e.to_string())?;
    cb.set().file_list(paths).map_err(|e| e.to_string())
}

/// 즐겨찾기 폴더 창의 이름 바꾸기 — 같은 폴더 안에서 이름만 바꾸고 새 절대경로를 돌려준다.
///
/// 검사는 **상위 폴더**에 `allowed` 를 건다(원본 전체를 canonicalize 하지 않는다 — `resolve_in_repo` 와 같은 이유로,
/// 링크를 풀면 링크가 아니라 링크 대상의 이름이 바뀐다). 상위가 루트 안이어야 하므로 등록된 루트 폴더 자신의
/// 이름은 바꿀 수 없다(바뀌면 등록이 끊긴다). 옛 이름·새 이름 모두 트리 커맨드와 같은 성분 규칙(`.git`·예약
/// 장치명·`..`)을 거치고, 충돌·대소문자 판정은 파일 트리와 같은 `rename_in_place` 를 쓴다.
#[tauri::command]
pub async fn fav_rename(
    state: State<'_, AppState>,
    path: String,
    new_name: String,
) -> Result<String, IpcError> {
    let (favs, projects) = roots(&state);
    let r = fav_rename_paths(&path, &new_name, &favs, &projects)?;
    super::tree::rename_in_place(&r.from, &r.to, &r.old_name, &r.new_name).await?;
    Ok(r.to.to_string_lossy().into_owned())
}

struct FavRename {
    from: PathBuf,
    to: PathBuf,
    old_name: String,
    new_name: String,
}

/// `fav_rename` 의 경로 판정 — `State` 없이 테스트할 수 있게 떼어 냈다.
fn fav_rename_paths(
    path: &str,
    new_name: &str,
    favs: &[String],
    projects: &[String],
) -> Result<FavRename, IpcError> {
    let raw = Path::new(path);
    let (Some(parent), Some(old_name)) = (raw.parent(), raw.file_name()) else {
        return Err(IpcError::new(ErrorCode::Io, text_files::invalid_path()));
    };
    let old_name = old_name.to_string_lossy().into_owned();
    super::tree::validate_rel_file(&old_name)?;
    let new_name = super::tree::validate_new_name(new_name)?;
    super::tree::validate_rel_file(new_name)?;
    let dir = allowed_in(parent, favs, projects)?;
    Ok(FavRename {
        from: dir.join(&old_name),
        to: dir.join(new_name),
        old_name,
        new_name: new_name.to_string(),
    })
}

/// `fav_open` 의 분기 — 프로세스를 띄우지 않고 테스트할 수 있게 떼어 냈다.
#[derive(Debug, PartialEq)]
enum Launch {
    Reveal,
    Explorer,
    Run,
}

fn launch_for(how: &str, is_dir: bool) -> Launch {
    match (how, is_dir) {
        ("reveal", _) => Launch::Reveal,
        (_, true) => Launch::Explorer,
        (_, false) => Launch::Run,
    }
}

// ---- 프리셋 -------------------------------------------------------------------------

/// OS 별 스크린샷·다운로드·바탕화면 후보 중 **실제로 존재하는 것만** 돌려준다.
/// 드롭다운이 "아직 등록 안 된 것"만 골라 보여 준다(등록은 프론트가 설정에 쓴다).
#[tauri::command(async)]
pub fn fav_presets() -> Vec<FavoriteFolder> {
    let mut out: Vec<FavoriteFolder> = Vec::new();
    let mut push = |name: &str, p: Option<PathBuf>| {
        if let Some(p) = p {
            if p.is_dir() && !out.iter().any(|f| f.path == p.to_string_lossy()) {
                out.push(FavoriteFolder {
                    path: p.to_string_lossy().to_string(),
                    name: name.to_string(),
                });
            }
        }
    };
    push(text_files::fav_preset_screenshots(), screenshots_dir());
    push(text_files::fav_preset_downloads(), downloads_dir());
    push(text_files::fav_preset_desktop(), desktop_dir());
    out
}

fn home() -> Option<PathBuf> {
    #[cfg(windows)]
    let key = "USERPROFILE";
    #[cfg(not(windows))]
    let key = "HOME";
    std::env::var_os(key).map(PathBuf::from)
}

/// `%NAME%` 토큰을 전부 `lookup` 으로 치환한다. 모르는 이름은 그대로 두고, 그 닫는 `%` 는 다음
/// 토큰의 여는 `%` 후보로 다시 본다(ExpandEnvironmentStrings 와 같은 규칙).
///
/// `User Shell Folders` 값에는 `%USERPROFILE%` 만 오지 않는다 — 폴더 리디렉션·OneDrive 이동은
/// `%USERNAME%`·`%HOMEDRIVE%%HOMEPATH%`·`%OneDrive%` 같은 다른 변수를 쓸 수 있다.
#[cfg_attr(not(windows), allow(dead_code))]
fn expand_env_vars(raw: &str, lookup: impl Fn(&str) -> Option<String>) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(open) = rest.find('%') {
        let after = &rest[open + 1..];
        let Some(close) = after.find('%') else { break };
        out.push_str(&rest[..open]);
        match lookup(&after[..close]) {
            Some(v) => {
                out.push_str(&v);
                rest = &after[close + 1..];
            }
            None => {
                out.push_str(&rest[open..=open + close]);
                rest = &after[close..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// `User Shell Folders` 의 값 하나를 경로로 푼다. `name` 은 값 이름 — 옛 폴더는 `Desktop`·
/// `My Pictures` 같은 이름이고, 새 폴더(다운로드·스크린샷)는 KNOWNFOLDERID GUID 다.
#[cfg(windows)]
fn shell_folder(name: &str) -> Option<PathBuf> {
    // `User Shell Folders` 는 사용자가 옮긴 위치를 반영하고 값에 환경변수가 그대로 들어 있을 수
    // 있다 — 그래서 확장이 필요하다(`Shell Folders` 는 확장된 값이지만 옛 캐시라 이동을 못 따라가는
    // 경우가 있다).
    let key = windows_registry::CURRENT_USER
        .open("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\User Shell Folders")
        .ok()?;
    let raw = key.get_string(name).ok()?;
    Some(PathBuf::from(expand_env_vars(&raw, |n| std::env::var(n).ok())))
}

#[cfg(windows)]
pub(crate) fn screenshots_dir() -> Option<PathBuf> {
    // GUID 값이 없으면 **사진 폴더** 아래를 본다 — 스크린샷은 사진의 하위 알려진 폴더라, 사진이
    // OneDrive 등으로 옮겨졌으면 그 아래에 생긴다. `home\Pictures` 는 마지막 폴백이다.
    shell_folder("{B7BEDE81-DF94-4682-A7D8-57A52620B86F}")
        .or_else(|| shell_folder("My Pictures").map(|p| p.join("Screenshots")))
        .or_else(|| home().map(|h| h.join("Pictures").join("Screenshots")))
}

/// Windows 캡처 도구가 화면 녹화를 두는 `동영상\Screen Recordings` — 알려진 폴더 GUID 가 없어 동영상 폴더 아래로 잡는다.
#[cfg(windows)]
pub(crate) fn screen_recordings_dir() -> Option<PathBuf> {
    shell_folder("My Video")
        .or_else(|| home().map(|h| h.join("Videos")))
        .map(|p| p.join("Screen Recordings"))
}

#[cfg(windows)]
fn downloads_dir() -> Option<PathBuf> {
    shell_folder("{374DE290-123F-4565-9164-39C4925E467B}")
        .or_else(|| home().map(|h| h.join("Downloads")))
}

#[cfg(windows)]
fn desktop_dir() -> Option<PathBuf> {
    shell_folder("Desktop").or_else(|| home().map(|h| h.join("Desktop")))
}

#[cfg(target_os = "macos")]
pub(crate) fn screenshots_dir() -> Option<PathBuf> {
    // 사용자가 위치를 바꿨으면 그것을 쓴다(`defaults` 가 유일한 출처다).
    let out = std::process::Command::new("defaults")
        .args(["read", "com.apple.screencapture", "location"])
        .output()
        .ok()?;
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if out.status.success() && !s.is_empty() {
        let expanded = if let Some(rest) = s.strip_prefix("~") {
            home()?.join(rest.trim_start_matches('/'))
        } else {
            PathBuf::from(s)
        };
        return Some(expanded);
    }
    home().map(|h| h.join("Desktop"))
}

#[cfg(target_os = "macos")]
fn downloads_dir() -> Option<PathBuf> {
    home().map(|h| h.join("Downloads"))
}

#[cfg(target_os = "macos")]
fn desktop_dir() -> Option<PathBuf> {
    home().map(|h| h.join("Desktop"))
}

/// `user-dirs.dirs` 본문에서 `XDG_<key>_DIR` 을 찾아 경로로 푼다(`$HOME` 치환). 없거나 비었으면 None.
///
/// XDG 사용자 디렉터리는 로케일에 따라 이름이 다르다(한국어 세션이면 "다운로드"·"바탕화면"·"사진").
/// 이 파일이 그 단일 출처다.
#[cfg_attr(not(all(unix, not(target_os = "macos"))), allow(dead_code))]
fn parse_user_dirs(txt: &str, key: &str, home: &Path) -> Option<PathBuf> {
    let prefix = format!("XDG_{key}_DIR=");
    txt.lines().find_map(|line| {
        let v = line.trim().strip_prefix(&prefix)?.trim().trim_matches('"');
        let v = v.replace("$HOME", &home.to_string_lossy());
        (!v.is_empty()).then(|| PathBuf::from(v))
    })
}

#[cfg(all(unix, not(target_os = "macos")))]
fn xdg_user_dir(key: &str) -> Option<PathBuf> {
    let h = home()?;
    let txt = std::fs::read_to_string(h.join(".config").join("user-dirs.dirs")).ok()?;
    parse_user_dirs(&txt, key, &h)
}

/// GNOME 의 스크린샷 폴더를 고른다. `xdg_pictures` 는 `user-dirs.dirs` 의 사진 폴더(항목이 있으면).
///
/// gnome-shell 42+ 는 `<사진>/<번역된 "Screenshots">` 에 저장한다(`js/ui/screenshot.js`) — 사진 폴더
/// 이름뿐 아니라 **하위 폴더 이름도 번역**돼 한국어 세션이면 `~/사진/스크린샷` 이다. 영어
/// `Screenshots` 가 없으면 사진 폴더 자체를 준다(창에서 한 번 들어가면 된다). `~/Pictures` 는 사진
/// 폴더를 모르거나 그 자리에 없을 때만 쓴다.
///
/// ponytail: 번역된 하위 폴더 이름은 모른다 — 사진 폴더에서 멈춘다. 곧장 들어가야 하면 gnome-shell
/// 번역 카탈로그에서 "Screenshots" 의 번역을 조회한다.
#[cfg_attr(not(all(unix, not(target_os = "macos"))), allow(dead_code))]
fn gnome_screenshots_dir(xdg_pictures: Option<PathBuf>, home: &Path) -> PathBuf {
    let pics = xdg_pictures
        .filter(|p| p.is_dir())
        .unwrap_or_else(|| home.join("Pictures"));
    let shots = pics.join("Screenshots");
    if shots.is_dir() {
        shots
    } else {
        pics
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
pub(crate) fn screenshots_dir() -> Option<PathBuf> {
    Some(gnome_screenshots_dir(xdg_user_dir("PICTURES"), &home()?))
}

#[cfg(all(unix, not(target_os = "macos")))]
fn downloads_dir() -> Option<PathBuf> {
    xdg_user_dir("DOWNLOAD").or_else(|| home().map(|h| h.join("Downloads")))
}

#[cfg(all(unix, not(target_os = "macos")))]
fn desktop_dir() -> Option<PathBuf> {
    xdg_user_dir("DESKTOP").or_else(|| home().map(|h| h.join("Desktop")))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 테스트마다 고유한 빈 임시 폴더 — 이름에 테스트명·pid 를 넣어 병렬 실행·이전 잔재와 섞이지 않게.
    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("gpv-fav-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn kind_is_decided_by_extension_and_dir_flag() {
        assert_eq!(kind_of("a.PNG", false), "image");
        assert_eq!(kind_of("a.mp4", false), "video");
        assert_eq!(kind_of("a.txt", false), "other");
        assert_eq!(kind_of("a.png", true), "dir", "폴더면 확장자를 보지 않는다");
    }

    #[test]
    fn only_listed_thumbnail_edges_are_accepted() {
        // 프론트의 ThumbEdge(fav-thumb.ts)와 짝이다 — 여기가 열리면 캐시가 크기마다 한 벌씩 늘어난다.
        assert_eq!(EDGES, [128, 192, 320, 640]);
        assert!(!EDGES.contains(&256));
    }

    /// image 로 분류한 것은 웹뷰가 원본을 그리거나(mime 필수 — 없으면 라이트박스가 octet-stream data URL 을 받아 빈 화면)
    /// ffmpeg 로 바꾼다. 판정은 확장자가 아니라 내용도 본다 — 확장자만 jpeg 인 HEIC 는 웹뷰가 못 그린다.
    #[test]
    fn image_kinds_are_shown_raw_or_converted() {
        for ext in ["png", "jpg", "jpeg", "jfif", "gif", "webp", "bmp", "svg", "ico"] {
            let p = PathBuf::from(format!("x.{ext}"));
            assert_eq!(kind_of(&format!("x.{ext}"), false), "image");
            assert_ne!(mime_of(&p), "application/octet-stream", "{ext}: 웹뷰가 그리는데 mime 이 없다");
        }
        for ext in ["heic", "HEIC", "heif", "avif", "tif", "tiff"] {
            assert_eq!(kind_of(&format!("x.{ext}"), false), "image", "{ext}");
        }
        let dir = scratch("kinds");
        std::fs::create_dir_all(&dir).unwrap();
        let heic_as_jpeg = dir.join("IMG.jpeg");
        std::fs::write(&heic_as_jpeg, b"\0\0\0\x18ftypheic\0\0\0\0mif1heic").unwrap();
        assert!(!webview_shows(&heic_as_jpeg) && needs_ffmpeg(&heic_as_jpeg), "내용이 HEIC 면 확장자와 무관하게 변환");
        let png = dir.join("a.png");
        std::fs::write(&png, b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR").unwrap();
        assert!(webview_shows(&png) && !needs_ffmpeg(&png), "PNG 는 종전 길(image 크레이트·원본)");
        let tif = dir.join("a.tif");
        std::fs::write(&tif, b"II*\0\x08\0\0\0").unwrap();
        // macOS 는 arboard(core-graphics)가 클립보드 TIFF 때문에 image 의 tiff 피처를 켠다 — 그 빌드는 썸네일을 직접 만든다.
        assert!(!webview_shows(&tif), "웹뷰는 TIFF 를 공통으로 못 그린다고 본다 → 라이트박스는 ffmpeg");
        assert_eq!(needs_ffmpeg(&tif), !image::ImageFormat::Tiff.reading_enabled(), "TIFF 디코더가 없는 빌드만 ffmpeg");
        let svg = dir.join("a.svg");
        std::fs::write(&svg, b"<svg xmlns='http://www.w3.org/2000/svg'/>").unwrap();
        assert!(webview_shows(&svg) && !needs_ffmpeg(&svg), "svg 는 ffmpeg 도 못 그린다 — 띄우지 않는다");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 폴더 창 이름 바꾸기 — 상위 폴더가 루트 안이어야 하고(루트 자신·루트 밖 거부), 새 이름은 한 성분만,
    /// 충돌은 덮어쓰지 않는다. 실제 rename 까지 한 번 돌려 파일이 옮겨졌는지 본다.
    #[tokio::test]
    async fn fav_rename_stays_inside_roots_and_never_overwrites() {
        let base = scratch("fav-rename");
        let root = base.join("root");
        let outside = base.join("outside");
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(root.join("a.png"), b"a").unwrap();
        std::fs::write(root.join("b.png"), b"b").unwrap();
        std::fs::write(outside.join("x.png"), b"x").unwrap();
        let favs = vec![root.to_string_lossy().to_string()];
        let s = |p: &Path| p.to_string_lossy().to_string();

        let r = fav_rename_paths(&s(&root.join("a.png")), "  c.png ", &favs, &[]).unwrap();
        assert_eq!(r.new_name, "c.png", "앞뒤 공백은 다듬는다");
        assert_eq!(r.to.parent(), r.from.parent(), "같은 폴더 안에서만");
        super::super::tree::rename_in_place(&r.from, &r.to, &r.old_name, &r.new_name).await.unwrap();
        assert!(!root.join("a.png").exists() && root.join("c.png").exists(), "실제로 이름이 바뀐다");

        let r = fav_rename_paths(&s(&root.join("c.png")), "b.png", &favs, &[]).unwrap();
        let err = super::super::tree::rename_in_place(&r.from, &r.to, &r.old_name, &r.new_name)
            .await
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::AlreadyExists, "있는 파일을 덮어쓰지 않는다");
        assert_eq!(std::fs::read(root.join("b.png")).unwrap(), b"b");

        assert!(fav_rename_paths(&s(&outside.join("x.png")), "y.png", &favs, &[]).is_err(), "루트 밖");
        assert!(fav_rename_paths(&s(&root), "renamed", &favs, &[]).is_err(), "등록된 루트 자신");
        for bad in ["sub/c.png", "..\\c.png", "..", ".git", "CON.png", ""] {
            assert!(
                fav_rename_paths(&s(&root.join("c.png")), bad, &favs, &[]).is_err(),
                "새 이름 {bad:?} 는 거부"
            );
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    /// 게이트의 핵심 성질 — `allowed` 가 부르는 `contained` 를 직접 친다.
    #[test]
    fn contained_allows_root_and_children_only() {
        const DENIED: &str = "즐겨찾기에 등록되지 않은 폴더입니다";
        let base = scratch("contained");
        let root = base.join("root");
        let child = root.join("inner").join("a.png");
        let sibling = base.join("root-2");
        std::fs::create_dir_all(child.parent().unwrap()).unwrap();
        std::fs::write(&child, b"x").unwrap();
        std::fs::create_dir_all(&sibling).unwrap();
        let roots = vec![root.to_string_lossy().to_string()];

        assert!(contained(&root, &roots).is_ok(), "루트 자신은 허용");
        assert_eq!(
            contained(&child, &roots).unwrap(),
            dunce::canonicalize(&child).unwrap(),
            "짧은 경로는 예전(dunce)과 같은 모양이어야 썸네일 캐시 키가 안 바뀐다"
        );
        // `..` 는 canonicalize 가 풀어 버리므로 루트 밖으로 나간다.
        assert_eq!(contained(&root.join(".."), &roots).unwrap_err().message, DENIED);
        // 문자열 접두 비교였다면 통과했을 형제 폴더 — 성분 단위라 거부된다.
        assert_eq!(contained(&sibling, &roots).unwrap_err().message, DENIED);
        assert_eq!(
            contained(&root.join("nope"), &roots).unwrap_err().code,
            ErrorCode::NotFound
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    /// 프로젝트 루트도 허용하되 그 아래 `.git` 은 거부한다. 즐겨찾기 판정은 그대로다.
    #[test]
    fn allowed_in_accepts_project_roots_but_not_dotgit() {
        let base = scratch("allowed-in");
        let proj = base.join("proj");
        let file = proj.join("data").join("shot.png");
        let hook = proj.join(".git").join("hooks").join("pre-commit");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
        std::fs::write(&file, b"x").unwrap();
        std::fs::write(&hook, b"x").unwrap();
        let outside = base.join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        let projects = vec![proj.to_string_lossy().to_string()];

        assert!(allowed_in(&file, &[], &projects).is_ok(), "프로젝트 안 파일");
        assert!(allowed_in(&proj, &[], &projects).is_ok(), "프로젝트 루트 자신");
        assert!(allowed_in(&hook, &[], &projects).is_err(), ".git 아래는 거부");
        assert!(allowed_in(&proj.join(".git"), &[], &projects).is_err(), ".git 자신도 거부");
        assert!(allowed_in(&outside, &[], &projects).is_err(), "프로젝트 밖");
        assert!(allowed_in(&file, &[], &[]).is_err(), "어디에도 등록 안 됨");
        // 즐겨찾기로 등록된 곳은 종전 그대로(.git 규칙은 프로젝트 판정에만 붙는다).
        let favs = vec![base.to_string_lossy().to_string()];
        assert!(allowed_in(&outside, &favs, &projects).is_ok(), "즐겨찾기 안");

        // 디스크 열기 허용 폴더(`allowed` 가 프로젝트 목록에 얹는다) — 그 안은 통과, 그 안의 .git 은 거부, 밖은 거부.
        let granted = vec![proj.join("data").to_string_lossy().to_string()];
        assert!(allowed_in(&file, &[], &granted).is_ok(), "허용 폴더 안");
        std::fs::create_dir_all(proj.join("data").join(".git")).unwrap();
        assert!(allowed_in(&proj.join("data").join(".git"), &[], &granted).is_err(), "허용 폴더 안의 .git");
        assert!(allowed_in(&hook, &[], &granted).is_err(), "허용 폴더 밖(부모의 .git)");
        assert!(allowed_in(&outside, &[], &granted).is_err(), "허용 폴더 밖");

        // 여러 개 삭제는 전부 통과해야 넘긴다 — 하나라도 밖이면 통째로 거부(안쪽 파일도 지우지 않는다).
        let s = |p: &Path| p.to_string_lossy().to_string();
        assert_eq!(fav_delete_targets(&[s(&file), s(&proj)], &[], &projects).unwrap().len(), 2);
        assert!(fav_delete_targets(&[s(&file), s(&outside)], &[], &projects).is_err(), "밖이 하나 섞임");
        assert!(fav_delete_targets(&[s(&file), s(&hook)], &[], &projects).is_err(), ".git 이 하나 섞임");
        assert!(fav_delete_targets(&[], &[], &projects).unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&base);
    }

    /// 전체 경로가 260자를 넘는 깊은 파일도 루트 안이면 허용해야 한다.
    ///
    /// 옛 코드(양쪽 `dunce::canonicalize`)에서는 실패한다: dunce 는 `\\?\` 접두를 260자 이하일 때만
    /// 벗기므로 짧은 루트는 `C:\…`(Prefix::Disk), 이 파일은 `\\?\C:\…`(Prefix::VerbatimDisk)로 남고
    /// `Path::starts_with` 가 첫 성분부터 다르다며 거부한다. 유닉스에는 접두가 없어 옛 코드도
    /// 통과한다 — 이 회귀는 Windows 에서만 잡힌다.
    #[test]
    fn contained_allows_long_paths_under_root() {
        let base = scratch("contained-long");
        let seg = "d".repeat(60);
        let deep = base.join(&seg).join(&seg).join(&seg).join(&seg);
        std::fs::create_dir_all(&deep).unwrap();
        let file = deep.join("shot.png");
        std::fs::write(&file, b"x").unwrap();
        assert!(
            std::fs::canonicalize(&file).unwrap().as_os_str().len() > 260,
            "전제: MAX_PATH 를 넘어야 이 테스트가 의미 있다"
        );
        #[cfg(windows)]
        assert!(
            !dunce::canonicalize(&file)
                .unwrap()
                .starts_with(dunce::canonicalize(&base).unwrap()),
            "전제: 옛 판정(dunce 양쪽)은 이 파일을 거부한다"
        );
        let roots = vec![base.to_string_lossy().to_string()];
        let got = contained(&file, &roots).expect("루트 안의 깊은 파일은 허용해야 한다");
        assert!(got.ends_with("shot.png"));
        let _ = std::fs::remove_dir_all(&base);
    }

    /// 확장자가 거짓말해도 내용으로 디코더를 고른다. 옛 코드(`image::open`)는 `.png` 를 보고 PNG
    /// 디코더를 골라 시그니처 오류로 실패했다.
    #[test]
    fn decode_thumb_sniffs_content_not_extension() {
        let dir = scratch("sniff");
        let mut jpeg = Vec::new();
        image::DynamicImage::new_rgb8(300, 200)
            .write_to(&mut std::io::Cursor::new(&mut jpeg), image::ImageFormat::Jpeg)
            .unwrap();
        let file = dir.join("x.png");
        std::fs::write(&file, &jpeg).unwrap();
        let out = decode_thumb(&file, 128).expect("JPEG 내용이면 이름이 .png 여도 열려야 한다");
        assert_eq!(image::guess_format(&out).unwrap(), image::ImageFormat::Jpeg);
        let thumb = image::load_from_memory(&out).unwrap();
        assert_eq!(thumb.width(), 128, "긴 변이 edge 로 줄어야 한다");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 치수 한도는 디코드 전에 걸려 구분되는 문장으로 나온다. 옛 코드(`image::open`, 치수 한도
    /// 없음)는 이 파일을 그대로 디코드해 Ok 를 돌려줬다.
    #[test]
    fn decode_thumb_rejects_oversized_dimensions() {
        let dir = scratch("oversize");
        let mut png = Vec::new();
        // 20000×1 — 한 변만 한도(16384)를 넘는다. 픽셀은 6만 바이트라 테스트가 가볍다.
        image::DynamicImage::new_rgb8(20000, 1)
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let file = dir.join("wide.png");
        std::fs::write(&file, &png).unwrap();
        let err = decode_thumb(&file, 128).unwrap_err();
        assert!(
            err.message.starts_with("이미지가 너무 큽니다"),
            "한도 위반은 일반 디코드 실패와 구분돼야 한다: {}",
            err.message
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 입력 파일 크기 한도는 파일을 읽기 전에 걸린다. 크기 검사가 없으면 JPEG 디코더가 생성자에서
    /// 이 파일 256MiB 를 통째로 읽은 뒤(한도는 그 뒤에야 적용) 헤더 파싱 오류로 실패해,
    /// "이미지를 열지 못했습니다" 가 나온다.
    #[test]
    fn decode_thumb_rejects_oversized_file_before_reading_it() {
        let dir = scratch("bigfile");
        let file = dir.join("big.jpg");
        std::fs::write(&file, [0xFF, 0xD8, 0xFF, 0xE0]).unwrap();
        // 끝만 옮긴다 — ext4 는 sparse, NTFS 는 유효 데이터 길이 뒤라 실제로 쓰지 않아 즉시 끝난다.
        std::fs::File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_len(MAX_DECODE_ALLOC + 1)
            .unwrap();
        let err = decode_thumb(&file, 128).unwrap_err();
        assert!(
            err.message.starts_with("이미지가 너무 큽니다"),
            "큰 입력은 읽기 전에 한도로 거부해야 한다: {}",
            err.message
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `slots` 로 `jobs` 개를 동시에 던졌을 때 한꺼번에 돈 최대 수.
    async fn peak_concurrency(slots: &'static Semaphore, jobs: usize) -> usize {
        use std::sync::atomic::AtomicUsize;
        use std::sync::Arc;
        let live = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let all = (0..jobs).map(|_| {
            let (live, peak) = (live.clone(), peak.clone());
            in_decode_slot(slots, move || {
                let n = live.fetch_add(1, Ordering::SeqCst) + 1;
                peak.fetch_max(n, Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(50));
                live.fetch_sub(1, Ordering::SeqCst);
            })
        });
        for r in futures::future::join_all(all).await {
            r.unwrap();
        }
        peak.load(Ordering::SeqCst)
    }

    /// 큰 이미지 슬롯은 프로세스 전체에서 3개다. 세마포어를 빼거나 슬롯을 즉시 놓으면 16개가 한꺼번에
    /// 돌고(peak 16), blocking 풀을 거치지 않고 제자리에서 돌리면 이 테스트 스레드에서 하나씩 돈다(peak 1).
    #[tokio::test]
    async fn big_decode_slots_cap_concurrency_at_three() {
        assert_eq!(peak_concurrency(&BIG_DECODE_SLOTS, 16).await, 3);
    }

    /// 작은 이미지 슬롯은 따로 세고(큰 쪽 3에 묶이지 않는다) 코어 수만큼 병렬이다.
    #[tokio::test]
    async fn small_decode_slots_are_separate_and_wider() {
        let n = small_slot_count();
        assert!((3..=8).contains(&n), "작은 슬롯 수는 3~8: {n}");
        assert_eq!(peak_concurrency(small_decode_slots(), 16).await, n);
    }

    /// 슬롯 선택: 헤더 치수 × 4 가 64MiB 이하면 작은 쪽, 넘거나 치수를 모르면 큰 쪽.
    #[test]
    fn decode_slots_split_by_estimated_pixel_buffer() {
        let small = |d| std::ptr::eq(decode_slots_for(d), small_decode_slots());
        assert!(small(Some((670, 1610))), "프레임 추출 한 장(4MiB)은 작은 이미지");
        assert!(small(Some((4096, 4096))), "경계(정확히 64MiB)는 작은 쪽");
        assert!(!small(Some((4096, 4097))), "64MiB 를 넘으면 큰 쪽");
        assert!(!small(Some((16384, 16384))));
        assert!(!small(None), "치수를 모르면 큰 쪽");
    }

    fn write_jpeg(path: &Path, img: image::DynamicImage) {
        let mut bytes = Vec::new();
        img.write_to(&mut std::io::Cursor::new(&mut bytes), image::ImageFormat::Jpeg)
            .unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    /// 축소 디코드는 긴 변이 edge 이상인 가장 작은 배율로 풀고, 최종 썸네일은 전체 디코드와 같은 규칙
    /// (edge 안에 맞춤·비율 유지)이다. 축소 디코드가 빠지면(전체 디코드) 첫 단언이 670×1610 으로 깨진다.
    #[test]
    fn scaled_jpeg_decode_keeps_the_edge_rule() {
        let dir = scratch("scaled");
        let frame = dir.join("frame.jpg");
        write_jpeg(&frame, image::DynamicImage::new_rgb8(670, 1610));
        for (edge, pre) in [(128, (84, 202)), (192, (84, 202)), (320, (168, 403)), (640, (335, 805))] {
            let raw = decode_jpeg_scaled(&frame, edge).expect("RGB JPEG 는 축소 디코드 길을 탄다");
            assert_eq!((raw.width(), raw.height()), pre, "edge {edge}: 1/8·1/4·1/2 중 긴 변이 edge 이상인 가장 작은 배율");
            let full = image::open(&frame).unwrap().thumbnail(edge, edge);
            let out = image::load_from_memory(&decode_thumb(&frame, edge).unwrap()).unwrap();
            assert_eq!(out.height(), edge, "긴 변이 정확히 edge");
            assert!(
                out.width().abs_diff(full.width()) <= 1,
                "짧은 변은 전체 디코드 결과와 1px 안: {} vs {}",
                out.width(),
                full.width()
            );
        }
        // edge 보다 작은 JPEG 는 배율 1 — 전체 디코드와 똑같이 edge 로 키운다(종전 동작).
        let tiny = dir.join("tiny.jpg");
        write_jpeg(&tiny, image::DynamicImage::new_rgb8(100, 50));
        assert_eq!(decode_jpeg_scaled(&tiny, 192).map(|i| (i.width(), i.height())), Some((100, 50)));
        let out = image::load_from_memory(&decode_thumb(&tiny, 192).unwrap()).unwrap();
        assert_eq!((out.width(), out.height()), (192, 96));
        // 회색조도 같은 길 · JPEG 가 아니면 None(image 경로)
        let gray = dir.join("gray.jpg");
        write_jpeg(&gray, image::DynamicImage::new_luma8(640, 480));
        assert_eq!(decode_jpeg_scaled(&gray, 128).map(|i| (i.width(), i.height())), Some((160, 120)));
        let png = dir.join("p.png");
        image::DynamicImage::new_rgb8(64, 64).save(&png).unwrap();
        assert!(decode_jpeg_scaled(&png, 128).is_none());
        assert_eq!(image_dims(&frame), Some((670, 1610)), "JPEG 치수는 헤더만으로");
        assert_eq!(image_dims(&png), Some((64, 64)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 캐시 키는 경로·스탬프·edge 가 하나만 달라도 갈린다 — 같은 이름으로 다시 쓴 파일(스탬프가 바뀐다)이
    /// 옛 썸네일을 받지 않는다. 식은 벤치(`tests/bench/folder-thumbs.mjs`)와 짝이라 값 자체도 고정한다.
    #[test]
    fn thumb_cache_key_changes_with_stamp_and_edge() {
        let p = Path::new(r"C:\shots\a.png");
        let k = thumb_cache_key(p, (1000, 70), 192);
        assert_ne!(k, thumb_cache_key(p, (1001, 70), 192));
        assert_ne!(k, thumb_cache_key(p, (1000, 71), 192));
        assert_ne!(k, thumb_cache_key(p, (1000, 70), 128));
        assert_ne!(k, thumb_cache_key(Path::new(r"C:\shots\b.png"), (1000, 70), 192));
        let mut h = Sha256::new();
        h.update(r"C:\shots\a.png|1000|70|192".as_bytes());
        assert_eq!(k, format!("{:x}", h.finalize()));
    }

    #[test]
    fn prune_removes_only_stale_entries() {
        let dir = scratch("prune");
        let now = SystemTime::now();
        let hours_ago = |h: u64| now - Duration::from_secs(h * 3600);
        let make = |name: &str, mtime: SystemTime| {
            let p = dir.join(name);
            std::fs::write(&p, b"x").unwrap();
            std::fs::File::options()
                .write(true)
                .open(&p)
                .unwrap()
                .set_modified(mtime)
                .unwrap();
        };
        make("old.jpg", hours_ago(40 * 24)); // 30일 초과 → 삭제
        make("recent.jpg", hours_ago(2)); // tmp 기준(1h)을 jpg 에 쓰면 지워진다 → 남아야 한다
        make("old.1-0.tmp", hours_ago(2)); // 1시간 넘은 고아 → 삭제
        make("fresh.1-1.tmp", now); // 지금 쓰는 중일 수 있다 → 남긴다
        make("keep.txt", hours_ago(40 * 24)); // 우리 것이 아닌 파일은 나이와 무관하게 둔다
        assert_eq!(prune_thumb_cache(&dir, now), 2);
        let mut left: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        assert_eq!(left, ["fresh.1-1.tmp", "keep.txt", "recent.jpg"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 대상을 제자리에서 덮지 않고 **교체**해야 한다 — 끝 상태만 보면 제자리 `fs::write` 도 같으므로
    /// 하드 링크로 가른다. rename 은 디렉터리 항목만 바꿔 링크가 옛 파일("first")을 계속 가리키고,
    /// 제자리 쓰기는 두 이름이 공유하는 파일 자체를 잘라 쓰므로 링크도 "second" 가 된다.
    #[test]
    fn write_atomic_replaces_instead_of_truncating() {
        let dir = scratch("atomic");
        let target = dir.join("k.jpg");
        let alias = dir.join("alias.jpg");
        write_atomic(&target, b"first").unwrap();
        std::fs::hard_link(&target, &alias).unwrap();
        write_atomic(&target, b"second").unwrap(); // 기존 대상 위로도 교체돼야 한다
        assert_eq!(std::fs::read(&target).unwrap(), b"second");
        assert_eq!(
            std::fs::read(&alias).unwrap(),
            b"first",
            "제자리 쓰기면 공유 파일이 잘려 링크까지 바뀐다"
        );
        let mut names: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(names, ["alias.jpg", "k.jpg"], "임시 파일이 남으면 안 된다");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 폴더의 "기본 앱으로 열기"는 폴더 자신을 연다. 옛 코드는 폴더도 `run_file` 로 보냈다
    /// (리눅스에선 폴더를 exec 하려 든다).
    #[test]
    fn folders_open_themselves_unless_revealed() {
        assert_eq!(launch_for("default", true), Launch::Explorer);
        assert_eq!(launch_for("default", false), Launch::Run);
        assert_eq!(launch_for("reveal", true), Launch::Reveal);
        assert_eq!(launch_for("reveal", false), Launch::Reveal);
    }

    #[test]
    fn expand_env_vars_expands_every_known_token() {
        let env = |n: &str| match n {
            "USERPROFILE" => Some(r"C:\Users\u".to_string()),
            "HOMEDRIVE" => Some("C:".to_string()),
            "HOMEPATH" => Some(r"\Users\u".to_string()),
            "OneDrive" => Some(r"C:\Users\u\OneDrive".to_string()),
            _ => None,
        };
        // 옛 코드는 %USERPROFILE% 만 바꿨다 — 아래 둘은 그대로 남아 없는 경로가 됐다.
        assert_eq!(expand_env_vars(r"%OneDrive%\Pictures", env), r"C:\Users\u\OneDrive\Pictures");
        assert_eq!(expand_env_vars(r"%HOMEDRIVE%%HOMEPATH%\Desktop", env), r"C:\Users\u\Desktop");
        assert_eq!(expand_env_vars(r"%USERPROFILE%\Downloads", env), r"C:\Users\u\Downloads");
        // 모르는 이름은 그대로 — 그 닫는 `%` 는 다음 토큰의 여는 `%` 가 될 수 있다.
        assert_eq!(expand_env_vars(r"%NOPE%\x", env), r"%NOPE%\x");
        assert_eq!(expand_env_vars(r"D:\50%-%USERPROFILE%", env), r"D:\50%-C:\Users\u");
        // 변수 없음 · 짝 없는 `%`
        assert_eq!(expand_env_vars(r"D:\Shots", env), r"D:\Shots");
        assert_eq!(expand_env_vars("100%", env), "100%");
    }

    #[test]
    fn user_dirs_parser_reads_any_key() {
        let txt = "# This file is written by xdg-user-dirs-update\n\
                   XDG_DESKTOP_DIR=\"$HOME/바탕화면\"\n\
                   XDG_DOWNLOAD_DIR=\"$HOME/다운로드\"\n\
                   XDG_PICTURES_DIR=\"/mnt/data/사진\"\n\
                   XDG_MUSIC_DIR=\"\"\n";
        let home = Path::new("/home/u");
        assert_eq!(parse_user_dirs(txt, "DESKTOP", home), Some(PathBuf::from("/home/u/바탕화면")));
        assert_eq!(parse_user_dirs(txt, "DOWNLOAD", home), Some(PathBuf::from("/home/u/다운로드")));
        assert_eq!(parse_user_dirs(txt, "PICTURES", home), Some(PathBuf::from("/mnt/data/사진")));
        assert_eq!(parse_user_dirs(txt, "MUSIC", home), None, "빈 값은 없는 것으로 친다");
        assert_eq!(parse_user_dirs(txt, "VIDEOS", home), None);
    }

    /// 한국어 GNOME 은 `~/사진/스크린샷` 에 저장해 영어 `Screenshots` 가 없다. 옛 판정(사진 아래
    /// `Screenshots` 가 없으면 `~/Pictures`)은 첫 단언에서 `home/Pictures` 를 돌려줘 실패한다 —
    /// 한국어 세션엔 그 폴더도 없어 프리셋이 통째로 빠지던 결함이다.
    #[test]
    fn gnome_screenshots_stay_in_localized_pictures_dir() {
        let base = scratch("gnome-shots");
        let home = base.join("home");
        let pics = home.join("사진");
        std::fs::create_dir_all(pics.join("스크린샷")).unwrap();
        assert_eq!(gnome_screenshots_dir(Some(pics.clone()), &home), pics);
        std::fs::create_dir_all(pics.join("Screenshots")).unwrap();
        assert_eq!(
            gnome_screenshots_dir(Some(pics.clone()), &home),
            pics.join("Screenshots")
        );
        // 사진 폴더를 모르거나(항목 없음) 그 자리에 없을 때만 ~/Pictures
        assert_eq!(gnome_screenshots_dir(None, &home), home.join("Pictures"));
        assert_eq!(
            gnome_screenshots_dir(Some(base.join("gone")), &home),
            home.join("Pictures")
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    /// 경로를 받는 커맨드는 전부 **첫 줄에서** 게이트(`allowed`·`roots`)를 지난다 — 새 커맨드(정보·글자 인식)가 검사를
    /// 빠뜨리면 그 통로가 파일시스템 전체를 읽는다. 게이트를 지우거나 뒤로 미루면 그 커맨드 이름으로 실패한다.
    #[test]
    fn every_path_command_checks_the_gate_first() {
        let src = include_str!("favorites.rs");
        let body = &src[..src.find("#[cfg(test)]").unwrap()];
        let mut checked = Vec::new();
        for chunk in body.split("#[tauri::command").skip(1) {
            let open = chunk.find('{').unwrap();
            let sig = &chunk[..open];
            if !(sig.contains("path: String") || sig.contains("paths: Vec<String>")) {
                continue;
            }
            let first = chunk[open + 1..]
                .lines()
                .map(str::trim)
                .find(|l| !l.is_empty() && !l.starts_with("//") && !l.starts_with("use "))
                .unwrap();
            assert!(
                first.contains("allowed(&state, &path)?") || first.contains("roots(&state)"),
                "게이트가 첫 줄이 아니다: {sig}\n첫 줄: {first}"
            );
            checked.push(sig.split("fn ").nth(1).and_then(|s| s.split('(').next()).unwrap_or(sig).to_string());
        }
        for name in [
            "fav_list",
            "fav_read",
            "fav_open",
            "fav_delete",
            "fav_rename",
            "fav_image_info",
            "fav_ocr_image",
            "fav_write_image",
        ] {
            assert!(checked.iter().any(|c| c == name), "{name} 이 검사 대상에 없다: {checked:?}");
        }
    }

    /// JPEG 앞에 EXIF(APP1, 방향 `o`)를 끼운 바이트.
    fn jpeg_with_orientation(w: u32, h: u32, o: u8) -> Vec<u8> {
        let mut jpeg = Vec::new();
        image::DynamicImage::new_rgb8(w, h)
            .write_to(&mut std::io::Cursor::new(&mut jpeg), image::ImageFormat::Jpeg)
            .unwrap();
        // II*\0 · IFD0@8 · 1항목(0x0112 SHORT 1 = o) · 다음 IFD 없음
        let mut tiff = b"II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0".to_vec();
        tiff.extend([o, 0, 0, 0, 0, 0, 0, 0]);
        let mut app1 = b"Exif\0\0".to_vec();
        app1.extend(tiff);
        let len = (app1.len() + 2) as u16;
        let mut out = vec![0xFF, 0xD8, 0xFF, 0xE1];
        out.extend(len.to_be_bytes());
        out.extend(app1);
        out.extend(&jpeg[2..]);
        out
    }

    /// 정보: 형식은 내용으로(확장자만 jpeg 인 HEIC 는 HEIC), 치수는 보이는 방향(EXIF 6 이면 가로·세로가 뒤바뀐다).
    #[test]
    fn image_info_sniffs_format_and_orients_dimensions() {
        let dir = scratch("image-info");
        let shot = dir.join("shot.jpg");
        std::fs::write(&shot, jpeg_with_orientation(40, 30, 6)).unwrap();
        let info = image_info(&shot).unwrap();
        assert_eq!(info.format, "JPEG");
        assert_eq!((info.width, info.height), (Some(30), Some(40)), "방향 6 = 옆으로 누운 원본");
        assert_eq!(info.exif.as_ref().and_then(|e| e.orientation), Some(6));
        assert_eq!(info.bytes, std::fs::metadata(&shot).unwrap().len());

        let upright = dir.join("up.jpg");
        std::fs::write(&upright, jpeg_with_orientation(40, 30, 1)).unwrap();
        assert_eq!((image_info(&upright).unwrap().width, image_info(&upright).unwrap().height), (Some(40), Some(30)));

        let heic = dir.join("IMG.jpeg");
        std::fs::write(&heic, b"\0\0\0\x18ftypheic\0\0\0\0mif1heic").unwrap();
        let info = image_info(&heic).unwrap();
        assert_eq!((info.format.as_str(), info.width, info.exif.is_none()), ("HEIC", None, true));
        assert_eq!(format_label(&heic, b"\0\0\0\x1cftypmif1\0\0\0\0mif1avifmiaf"), "AVIF", "호환 브랜드에 avif");
        assert_eq!(format_label(Path::new("x.svg"), b"<svg xmlns="), "SVG", "못 가르면 확장자");
        assert!(image_info(&dir.join("gone.png")).is_err());

        let json = serde_json::to_value(image_info(&shot).unwrap()).unwrap();
        for key in ["format", "width", "height", "bytes", "modifiedMs", "exif"] {
            assert!(json.get(key).is_some(), "IPC 계약 키 {key} 가 없다: {json}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 사진 쓰기(편집기 경로 모드·회전 저장) — 게이트는 상위 폴더, 이름 성분은 트리 규칙, 오류 계약은 `write_file_bytes` 와 같다.
    #[tokio::test]
    async fn fav_write_image_gates_and_keeps_the_write_contract() {
        let base = scratch("fav-write");
        let root = base.join("root");
        let outside = base.join("outside");
        let proj = base.join("proj");
        for d in [&root, &outside, &root.join(".git"), &proj.join(".git").join("hooks"), &root.join("dir.png")] {
            std::fs::create_dir_all(d).unwrap();
        }
        let favs = vec![root.to_string_lossy().to_string()];
        let projects = vec![proj.to_string_lossy().to_string()];
        let s = |p: &Path| p.to_string_lossy().to_string();
        let b64 = |b: &[u8]| B64.encode(b);
        let write = |p: PathBuf, bytes: &'static [u8], overwrite: bool, stamp: Option<String>| {
            let (favs, projects) = (favs.clone(), projects.clone());
            async move { write_image_in(&s(&p), &b64(bytes), overwrite, stamp.as_deref(), &favs, &projects).await }
        };

        // 새 파일 — 쓴 바이트가 그대로, 돌려준 stamp 는 디스크의 것과 같다.
        let shot = root.join("shot.png");
        let stamp = write(shot.clone(), b"first", false, None).await.unwrap();
        assert_eq!(std::fs::read(&shot).unwrap(), b"first");
        assert_eq!(stamp, super::super::diff::stamp_of(&std::fs::metadata(&shot).unwrap()));
        assert!(stamp.is_some());

        // 있는데 overwrite=false → AlreadyExists, 원본 그대로.
        let err = write(shot.clone(), b"second", false, None).await.unwrap_err();
        assert_eq!(err.code, ErrorCode::AlreadyExists);
        assert_eq!(std::fs::read(&shot).unwrap(), b"first");

        // 읽은 뒤 남이 바꿨으면(옛 stamp) → Conflict, 남의 변경을 덮지 않는다.
        std::fs::write(&shot, b"changed elsewhere").unwrap();
        let err = write(shot.clone(), b"mine", true, stamp.clone()).await.unwrap_err();
        assert_eq!(err.code, ErrorCode::Conflict);
        assert_eq!(std::fs::read(&shot).unwrap(), b"changed elsewhere");

        // 맞는 stamp 로 덮어쓰기 → 성공, 새 stamp 로 다음 저장도 통과.
        let now = super::super::diff::stamp_of(&std::fs::metadata(&shot).unwrap());
        let next = write(shot.clone(), b"mine", true, now).await.unwrap();
        assert_eq!(std::fs::read(&shot).unwrap(), b"mine");
        write(shot.clone(), b"mine again", true, next).await.unwrap();
        assert_eq!(std::fs::read(&shot).unwrap(), b"mine again");

        // 게이트: 루트 밖 · 상위가 .git(즐겨찾기 아래도) · 프로젝트의 .git · 디렉터리 대상.
        assert!(write(outside.join("x.png"), b"x", false, None).await.is_err(), "루트 밖");
        assert!(!outside.join("x.png").exists());
        assert!(write(root.join(".git").join("x.png"), b"x", false, None).await.is_err(), "즐겨찾기 아래 .git");
        assert!(
            write(proj.join(".git").join("hooks").join("pre-commit"), b"x", false, None).await.is_err(),
            "프로젝트 .git"
        );
        assert!(write(root.join("dir.png"), b"x", true, None).await.is_err(), "디렉터리에 쓰지 않는다");
        // 이름 성분: .git · .. · 예약 장치명 · 8.3 단축 .git
        for bad in [".git", "..", "CON.png", "nul", "git~1"] {
            let p = format!("{}{}{bad}", s(&root), std::path::MAIN_SEPARATOR);
            let r = write_image_in(&p, &b64(b"x"), true, None, &favs, &projects).await;
            assert!(r.is_err(), "이름 {bad:?} 는 거부");
        }
        // 프로젝트 안(.git 밖)은 쓴다 — 폴더 창의 프로젝트 모드.
        write(proj.join("p.png"), b"p", false, None).await.unwrap();
        assert_eq!(std::fs::read(proj.join("p.png")).unwrap(), b"p");
        // 임시 파일이 남지 않는다(원자적 쓰기).
        let leftovers: Vec<_> = std::fs::read_dir(&root)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "임시 파일이 남았다");
        let _ = std::fs::remove_dir_all(&base);
    }
}
