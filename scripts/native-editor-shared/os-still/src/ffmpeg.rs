//! 사용자가 받은 FFmpeg 로 열기 — OS 디코더가 없는 Linux 와 이미지 확장이 없는 Windows 에서 HEIC · AVIF · JPEG XL 을, 어디서나 OpenEXR([`exr`]) 을
//! 파일째 넘겨 그림만 돌려받는다. FFmpeg 는 싣지도 받지도 않는다. 부르는 쪽이 경로를 준다. JPEG XL 은 libjxl 을 넣어 만든 FFmpeg 라야 풀고, 투명하면 8.1 이상이라야 한다.
//!
//! 그릇을 우리가 풀지 않으므로, 무엇이 들었는지는 FFmpeg 가 적는 말로 안다. FFmpeg 는 본그림 · 투명 · 깊이 · 손톱 그림을 구별 없이 늘어놓고
//! 아무 말 없이 고르게 하면 가장 큰 한 장을 고르는데, 그것이 아이폰 사진에서는 밝기 보탬 그림이거나 타일 한 장이다(실측 7.0 · 8.0). 그래서 파일이
//! 정한 본그림을 콕 집어 부르고, 확실하지 않으면 열지 않는다.
//!
//! 8.0 보다 낮은 판은 쓰지 않는다(실측): 6.1 은 어느 것이 본그림인지 말하지 않는다. 7.x 는 파일에 적힌 회전 · 뒤집기 · 자르기를 말없이 빼먹고,
//! 그림이 둘 이상이면 이름과 내용을 서로 바꿔 주기도 한다.
//! 인자는 배열로만 넘기고(셸 없음), 읽는 것은 우리가 임시 폴더에 쓴 사본 하나이며, `file` 프로토콜과 이 그릇 말고는 막는다.

use std::ffi::OsString;
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use image::ImageDecoder;
use image::codecs::jpeg::JpegDecoder;

use crate::light::{Chroma, Curve, chroma, to_srgb};
use crate::{DEEP_PIXELS, Error, MAX_PIXELS, Picture, check_size, exr, is_exr, is_jxl, names, names_alpha};

/// 임시 폴더에 두는 사진 사본의 이름.
pub(crate) const PHOTO: &str = "photo";
/// 한 번 부를 때의 시간 상한. 4800만 화소 HEIC 가 5초쯤이다(실측).
const TIME_LIMIT: Duration = Duration::from_secs(60);
/// 타일 수 상한. 4800만 화소 아이폰 사진이 200개 안쪽이고, Windows 의 명령줄 길이(32767자) 안에 들어야 한다.
const MAX_TILES: usize = 1024;
/// 적는 말을 모으는 상한. 타일마다 몇백 바이트씩 적는다.
const MAX_WORDS: u64 = 4 << 20;
/// FFmpeg 8.0 의 libavformat 번호.
const OLDEST: u32 = 62;

pub(crate) fn cannot(why: impl Into<String>) -> Error {
    Error::CannotOpen(why.into())
}

/// `only_deep`: 8비트 그림이면 풀지 않고 거절한다.
pub(crate) fn decode(ffmpeg: &Path, bytes: &[u8], only_deep: bool) -> Result<Picture, Error> {
    // 상대 경로는 지금 폴더의 엉뚱한 실행 파일일 수 있다.
    if !ffmpeg.is_absolute() {
        return Err(cannot("the path of FFmpeg isn't absolute"));
    }
    let folder = Folder::new().map_err(|e| cannot(format!("no temporary folder: {e}")))?;
    let photo = folder.0.join(PHOTO);
    std::fs::write(&photo, bytes).map_err(|e| cannot(format!("{}: {e}", photo.display())))?;

    if is_exr(bytes) {
        return exr::decode(ffmpeg, &folder.0, bytes);
    }
    let kind = if is_jxl(bytes) { "jpegxl_pipe" } else { "mov" };
    let mut look = words(&["-nostdin", "-loglevel", "verbose"]);
    look.extend(input(&folder.0, kind));
    // 내보낼 파일을 주지 않아 늘 실패로 끝난다. 적는 말만 본다.
    let Plan { main, color, alpha } = plan(&run(ffmpeg, &look, 0)?.said, bytes)?;
    if only_deep && !main.deep {
        return Err(cannot("the picture has eight bits"));
    }
    let opened = |graph: &str| render(ffmpeg, &folder.0, kind, &main, graph);
    // 투명을 한 장으로 합치는 필터가 8비트와 16비트에 따로 있다.
    let merge = if main.deep { "mergeplanes=map0p=0:map1p=1:map2p=2:map3s=1:map3p=0:format=gbrap16" } else { "alphamerge" };
    if let Some(alpha) = alpha
        // 자르거나 뒤집은 뒤의 크기가 다르면 합쳐지지 않는다. 그때는 투명 없이 연다.
        && let Ok(picture) = opened(&format!("{color}{}[p];{alpha}[a];[p][a]{merge},format={}", if main.deep { ",format=gbrp16" } else { "" }, main.pixels()))
    {
        return Ok(picture);
    }
    Ok(Picture { alpha_lost: names_alpha(bytes), ..opened(&color)? })
}

/// FFmpeg 에게 시킬 일.
#[derive(Debug)]
pub(crate) struct Plan {
    pub main: Shown,
    /// 본그림을 RGBA 로, 그 투명을 회색으로 내는 필터.
    pub color: String,
    pub alpha: Option<String>,
}

/// FFmpeg 가 `bytes` 를 보고 적은 말(`said`)로 본그림을 부르는 법을 정한다. 바르게 그릴 수 있는지 확실하지 않으면 거절한다.
pub(crate) fn plan(said: &str, bytes: &[u8]) -> Result<Plan, Error> {
    check_version(said)?;
    let mut shown = pictures(said);
    // JPEG XL 은 늘 한 장이라 어느 것이 본그림인지 따로 적지 않는다.
    let [main] = shown
        .extract_if(.., |p| p.main || is_jxl(bytes))
        .collect::<Vec<_>>()
        .try_into()
        .map_err(|_| cannot("FFmpeg doesn't say which picture of the file is the main one"))?;
    check_size(main.size.0, main.size.1)?;
    let mirrored = names(bytes, &[b"imir"]);
    let matrix = match main.matrix.as_str() {
        _ if main.unnamed_709 => "scale=in_color_matrix=bt709,",
        "chroma-derived-nc" => main.renamed(),
        "" | "gbr" | "bt709" | "fcc" | "bt470bg" | "smpte170m" | "smpte240m" | "bt2020nc" => "",
        // FFmpeg 는 모르는 행렬을 말없이 BT.601 로 푼다.
        other => return Err(cannot(format!("FFmpeg would show the picture with the wrong colors ({other})"))),
    };
    // JPEG XL 에는 투명을 색에 미리 곱해 둔 것이 있고 FFmpeg 는 그것을 말없이 그대로 준다(실측). 풀어 달라는 말은 8.1 부터 알아들으므로, 8.0 은
    // 투명한 JPEG XL 을 열지 못한다.
    let straight = if is_jxl(bytes) && main.clear { ":alpha_modes=straight" } else { "" };
    let color = filter(&main, mirrored, &format!("{matrix}format={}{straight}", main.pixels()))
        .ok_or_else(|| cannot("FFmpeg can't put the tiles of the picture together"))?;
    // 투명이라고 적어 주지 않으므로, 투명이 있는 파일에서 본그림과 크기 · 방향이 같은 그림이 하나뿐일 때 그것으로 본다.
    let grays = format!("scale=out_range=full,format={}", if main.deep { "gray16" } else { "gray" });
    let gray = |picture: &Shown| filter(picture, mirrored, &grays);
    let whole: Vec<&Shown> = shown.iter().filter(|p| (p.size, p.turn) == (main.size, main.turn)).collect();
    let alpha = match whole[..] {
        _ if !names_alpha(bytes) => None,
        [one] => gray(one),
        // 투명을 타일마다 따로 붙인 파일은 묶음 없이 늘어놓는다. 타일과 크기 · 수가 같으면 타일과 같은 자리에 놓는다.
        [] if main.group.is_some() && !mirrored => {
            let streams: Vec<_> = shown.iter().filter(|p| p.group.is_none() && p.size == main.streams[0].1).flat_map(|p| p.streams.clone()).collect();
            if streams.len() == main.streams.len() {
                gray(&Shown { streams, size: main.size, turn: main.turn, group: main.group, ..Default::default() })
            } else {
                None
            }
        }
        _ => None,
    };
    Ok(Plan { main, color, alpha })
}

pub(crate) fn check_version(said: &str) -> Result<(), Error> {
    if libavformat(said).is_none_or(|version| version < OLDEST) { Err(cannot("this FFmpeg is older than 8.0")) } else { Ok(()) }
}

pub(crate) fn words(all: &[&str]) -> Vec<OsString> {
    all.iter().map(OsString::from).collect()
}

/// `folder` 에 둔 사본을 `kind` 그릇으로 읽게 하는 인자.
pub(crate) fn input(folder: &Path, kind: &str) -> Vec<OsString> {
    let mut args = words(&["-protocol_whitelist", "file", "-format_whitelist", kind, "-f", kind, "-i"]);
    args.push(at(&folder.join(PHOTO)));
    args
}

/// `file:` 를 붙이지 않으면 경로 속 쌍점이 프로토콜 이름으로 읽힐 수 있다.
fn at(path: &Path) -> OsString {
    let mut file = OsString::from("file:");
    file.push(path);
    file
}

/// 필터 `graph` 가 낸 그림. ICC 는 타일을 이어 붙이면 사라져서(실측), 본그림의 첫 스트림을 작은 JPEG 으로 한 번 더 받아 거기서 읽는다.
fn render(ffmpeg: &Path, folder: &Path, kind: &str, main: &Shown, graph: &str) -> Result<Picture, Error> {
    let colors = folder.join("colors.jpg");
    let _ = std::fs::remove_file(&colors);
    // 끊긴 파일에서 읽힌 데까지만 그린 그림이 온전한 척 나오지 않게 첫 오류에서 멈춘다.
    let mut args = words(&["-hide_banner", "-nostdin", "-nostats", "-loglevel", "level+info", "-xerror", "-max_pixels", &MAX_PIXELS.to_string()]);
    if main.group.is_some() {
        // 타일마다 디코더가 하나씩 뜬다. 스레드를 코어 수만큼씩 잡으면 메모리가 세 배가 된다(실측 309 → 926MB).
        args.extend(words(&["-threads", "1"]));
    }
    args.extend(input(folder, kind));
    args.extend(words(&[
        "-filter_complex",
        &format!("{graph}[whole]"),
        "-map",
        "[whole]",
        "-frames:v",
        "1",
        "-c:v",
        "pam",
        "-f",
        "image2pipe",
        "pipe:1",
    ]));
    args.extend(words(&[
        "-map",
        &format!("0:{}", main.streams[0].0),
        "-vf",
        &format!("{}scale=16:16", main.renamed()),
        "-frames:v",
        "1",
        "-c:v",
        "mjpeg",
        "-f",
        "image2pipe",
    ]));
    args.push(at(&colors));

    let most = u64::from(main.size.0) * u64::from(main.size.1) * if main.deep { 8 } else { 4 } + 256;
    let ran = run(ffmpeg, &args, most)?;
    if !ran.well {
        return Err(cannot(format!("FFmpeg: {}", ran.trouble().unwrap_or("it stopped"))));
    }
    let (width, height, pixels) = pam(ran.out).ok_or_else(|| cannot("FFmpeg gave no whole picture"))?;
    check_size(width, height)?;
    // 묶음을 모르는 판은 타일 한 장을 전체인 것처럼 준다.
    let upright = if main.turn.abs() == 90 { (main.size.1, main.size.0) } else { main.size };
    if main.group.is_some() && (width, height) != upright {
        return Err(cannot("FFmpeg gave a part of the picture"));
    }
    let (curve, from) = light(main, &ran.said)?;
    let icc = std::fs::File::open(&colors).ok().and_then(|file| JpegDecoder::new(BufReader::new(file)).ok()?.icc_profile().ok()?);
    // 잉크 넷으로 담은 JPEG XL — 검정은 따로 남고 셋만 온다.
    if icc.as_ref().is_some_and(|icc| icc.get(16..20) == Some(b"CMYK")) {
        return Err(cannot("FFmpeg can't show CMYK pictures"));
    }
    // 프로필은 HDR 의 밝기를 말하지 못한다. HDR 이면 우리가 sRGB 로 옮긴 값에 옛 프로필을 붙이지 않는다.
    let icc = icc.filter(|_| curve == Curve::Srgb);
    let picture = Picture { width, height, icc, ..Picture::default() };
    Ok(match pixels {
        Pixels::Eight(mut rgba) => {
            if picture.icc.is_none() {
                to_srgb(&mut rgba, 255, curve, &from);
            }
            Picture { rgba, ..picture }
        }
        Pixels::Sixteen(mut rgba) => {
            if picture.icc.is_none() {
                to_srgb(&mut rgba, 65535, curve, &from);
            }
            picture.with_deep(rgba)
        }
    })
}

/// 본그림의 밝기 곡선과 삼원색. 그릇에 적지 않은 파일은 그림을 풀고서야 알게 되어, 그림을 내보내며 적은 말(`said`)을 먼저 본다.
pub(crate) fn light(main: &Shown, said: &str) -> Result<(Curve, Chroma), Error> {
    let written = said.split_once("Output #0").and_then(|(_, after)| after.lines().find(|line| line.contains(": Video: ")));
    let [_, primaries, transfer] = written.map(colors).unwrap_or_default();
    let transfer = if transfer.is_empty() { &main.transfer } else { &transfer };
    let curve = Curve::named(transfer)
        .ok_or_else(|| cannot(format!("the picture is HDR ({transfer}), which FFmpeg would show with the wrong brightness")))?;
    Ok((curve, chroma(if primaries.is_empty() { &main.primaries } else { &primaries })))
}

/// FFmpeg 가 파일에서 찾았다고 적은 그림 하나.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Shown {
    /// 파일이 정한 본그림이다.
    pub main: bool,
    pub size: (u32, u32),
    /// 바로 세우려면 돌릴 각도(시계 방향이 음수).
    pub turn: i32,
    /// 색을 나눠 담은 행렬을 적지 않은 HEVC 인데 삼원색은 BT.709 다. Windows 의 인코더가 만든 HEIC 가 그렇고, 담은 행렬도 BT.709 다. FFmpeg 는
    /// 적지 않은 것을 BT.601 로 읽어 색이 틀어진다(실측). AVIF 에서는 적지 않은 것이 BT.601 이라는 뜻이다.
    pub unnamed_709: bool,
    /// 값이 8비트를 넘고, 16비트로 받아도 될 크기다.
    pub deep: bool,
    /// 투명이 한 스트림에 같이 들었다.
    pub clear: bool,
    /// 색을 나눠 담은 행렬 · 삼원색 · 밝기 곡선의 이름. 파일이 적지 않았으면 비어 있고, 삼원색과 곡선은 sRGB 로 본다.
    pub matrix: String,
    pub primaries: String,
    pub transfer: String,
    /// 타일로 나뉜 그림이면 묶음의 번호.
    pub group: Option<usize>,
    /// 스트림의 번호와 크기. 타일이면 왼쪽 위부터 줄마다 차례로 여럿이다.
    pub streams: Vec<(usize, (u32, u32))>,
}

impl Shown {
    /// 삼원색에서 셈하는 행렬이면, 같은 값의 이름으로 고쳐 부르는 필터 — FFmpeg 의 크기 필터는 그런 행렬을 받지 않는다(실측).
    /// BT.709 · BT.2020 의 것은 그 표준의 행렬과 같고, P3 의 것은 BT.709 와 색값 넷(255 가운데) 안으로 같다.
    fn renamed(&self) -> &'static str {
        match (self.matrix.as_str(), self.primaries.as_str()) {
            ("chroma-derived-nc", "bt2020") => "setparams=colorspace=bt2020nc,",
            ("chroma-derived-nc", _) => "setparams=colorspace=bt709,",
            _ => "",
        }
    }

    /// FFmpeg 에게 달라고 할 픽셀 형식.
    fn pixels(&self) -> &'static str {
        if self.deep { "rgba64" } else { "rgba" }
    }
}

/// `Stream group #0:1[0x6]: Tile Grid: …, 80x80 (128x128)` 과 그 아래 `Stream #0:4[0x7]: Video: …, 64x64, … (dependent)` 줄들을 읽는다.
pub(crate) fn pictures(said: &str) -> Vec<Shown> {
    let mut all: Vec<Shown> = Vec::new();
    // 9.1 은 투명 · 밝기 보탬도 묶음으로 적고 그 안에 앞에서 적은 그림을 다시 늘어놓는다(실측). 처음 보는 그림과 타일 묶음만 센다.
    let mut new = false;
    for line in said.lines().map(str::trim_start) {
        let number = |rest: &str| rest.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok();
        let shown = |rest: &str| {
            let [matrix, primaries, transfer] = colors(rest);
            let unnamed_709 = matrix.is_empty() && primaries == "bt709" && rest.contains(": hevc");
            let size = size(rest);
            Shown {
                main: rest.contains("(default)"),
                size,
                unnamed_709,
                deep: deep(rest) && u64::from(size.0) * u64::from(size.1) <= DEEP_PIXELS,
                clear: formats(rest).any(|name| name.starts_with("rgba") || name.starts_with("ya")),
                matrix,
                primaries,
                transfer,
                ..Default::default()
            }
        };
        if let Some(rest) = line.strip_prefix("Stream group #0:") {
            let group = number(rest);
            new = rest.contains(": Tile Grid: ") && all.iter().all(|p| p.group != group);
            if new {
                all.push(Shown { group, ..shown(rest) });
            }
        } else if let Some((rest, number)) =
            line.strip_prefix("Stream #0:").filter(|rest| rest.contains(": Video: ")).and_then(|rest| Some((rest, number(rest)?)))
        {
            if !rest.contains("(dependent)") {
                // 사진 파일에 동영상(움직이는 사진 · 연속 사진)이 같이 들었으면 그것도 "(default)" 다. 시간 단위가 1초인 것이 사진이다(실측).
                let still = rest.contains(", 1 tbn");
                new = all.iter().all(|p| p.streams.iter().all(|(stream, _)| *stream != number));
                if new {
                    all.push(Shown { main: still && rest.contains("(default)"), streams: vec![(number, size(rest))], ..shown(rest) });
                }
            } else if let Some(grid) = all.last_mut().filter(|p| new && p.group.is_some()) {
                grid.streams.push((number, size(rest)));
            }
        } else if let Some((_, turn)) = line.split_once("rotation of ")
            && let Some(last) = all.last_mut().filter(|p| new && (p.group.is_none() || p.streams.is_empty()))
        {
            last.turn = turn.split(' ').next().and_then(|degrees| degrees.parse::<f64>().ok()).map_or(0, |degrees| degrees.round() as i32);
        } else if line.starts_with("Mastering ")
            && let Some(last) = all.last_mut().filter(|p| new && p.transfer.is_empty())
        {
            // 그릇에 밝기 곡선이 없으면 이것만 적힌다(실측). 그림을 푼 뒤에도 곡선을 모르면 열지 않는다.
            last.transfer = "mastering display metadata".into();
        }
    }
    all
}

/// 쉼표로 나눈 칸 가운데 `80x80` 으로 시작하는 것. 없으면 0 이라 크기 검사에서 걸린다.
fn size(line: &str) -> (u32, u32) {
    let sized = |item: &str| {
        let (width, height) = item.split(' ').next()?.split_once('x')?;
        Some((width.parse().ok()?, height.parse().ok()?))
    };
    line.split(", ").find_map(sized).unwrap_or_default()
}

/// 쉼표로 나눈 칸마다의 첫 낱말. 그 가운데 하나가 픽셀 형식이다.
fn formats(line: &str) -> impl Iterator<Item = &str> {
    line.split(", ").filter_map(|item| item.split(|c: char| !c.is_ascii_alphanumeric()).next())
}

/// 칸 하나에 두 바이트 넘게 쓰는 픽셀 형식인지. 그런 이름은 `yuv420p10le` · `rgba64le` 처럼 바이트 순서로 끝난다.
fn deep(line: &str) -> bool {
    formats(line).any(|name| name.ends_with("le") || name.ends_with("be"))
}

/// 픽셀 형식 뒤 괄호의 `(pc, smpte170m/smpte432/bt709, left)` 에서 행렬 · 삼원색 · 밝기 곡선. 셋이 같으면 이름 하나만 적는다.
fn colors(line: &str) -> [String; 3] {
    let named = || {
        // 다른 괄호 앞에는 빈칸이 있다.
        let open = line.match_indices('(').find(|(at, _)| line[..*at].ends_with(|c: char| c.is_ascii_alphanumeric()))?.0 + 1;
        let items = line[open..].split(')').next()?.split(", ");
        items.into_iter().find(|item| {
            !item.ends_with(" bpc") && !matches!(*item, "tv" | "pc" | "left" | "center" | "topleft" | "top" | "bottomleft" | "bottom" | "progressive")
        })
    };
    let mut names = named().unwrap_or_default().split('/').map(|name| if name == "unknown" { "" } else { name }.to_string());
    let matrix = names.next().unwrap_or_default();
    let primaries = names.next().unwrap_or_else(|| matrix.clone());
    let transfer = names.next().unwrap_or_else(|| primaries.clone());
    [matrix, primaries, transfer]
}

/// 머리말의 `libavformat    62.  3.100 / 62.  3.100` 에서 앞 번호.
pub(crate) fn libavformat(said: &str) -> Option<u32> {
    said.lines()
        .find_map(|line| line.trim_start_matches("[info]").trim_start().strip_prefix("libavformat")?.trim_start().split('.').next()?.parse().ok())
}

/// `picture` 를 바로 세운 한 장으로 만드는 필터. `pixels` 는 픽셀 형식을 바꾸는 필터다.
pub(crate) fn filter(picture: &Shown, mirrored: bool, pixels: &str) -> Option<String> {
    let Some(group) = picture.group else {
        // 스트림 하나는 FFmpeg 가 자르고 세워서 준다.
        return Some(format!("[0:{}]{pixels}", picture.streams.first()?.0));
    };
    let (width, height) = picture.size;
    let tile = picture.streams.first()?.1;
    let (columns, rows) =
        (width.checked_div(tile.0)? + u32::from(width % tile.0 != 0), height.checked_div(tile.1)? + u32::from(height % tile.1 != 0));
    let count = picture.streams.len();
    // 같은 타일을 여러 자리에 쓴 묶음은 스트림이 자리보다 적다.
    if count > MAX_TILES || u64::from(columns) * u64::from(rows) != count as u64 || picture.streams.iter().any(|(_, size)| *size != tile) {
        return None;
    }
    if mirrored {
        // 묶음의 뒤집기는 각도로만 적혀 돌리기와 구별되지 않는다. 묶음째 부르면 새 판은 알아서 세우고, 옛 판이 주는 타일 한 장은 크기로 걸러진다.
        return Some(format!("[0:g:{group}]{pixels}"));
    }
    let turn = match picture.turn {
        0 => "",
        -90 => ",transpose=clock",
        90 => ",transpose=cclock",
        180 | -180 => ",hflip,vflip",
        _ => return None,
    };
    let inputs: String = picture.streams.iter().map(|(stream, _)| format!("[0:{stream}]")).collect();
    let places: Vec<String> = (0..rows).flat_map(|y| (0..columns).map(move |x| format!("{}_{}", x * tile.0, y * tile.1))).collect();
    let stack = if count == 1 { String::new() } else { format!("xstack=inputs={count}:layout={},", places.join("|")) };
    // 색을 나눠 담은 채로 자르면 홀수 크기가 하나 줄어든다.
    Some(format!("{inputs}{stack}{pixels},crop={width}:{height}:0:0{turn}"))
}

#[derive(Debug, PartialEq)]
pub(crate) enum Pixels {
    Eight(Vec<u8>),
    Sixteen(Vec<u16>),
}

/// PAM 의 (가로, 세로, RGBA). 끝까지 오지 않았으면 없다.
pub(crate) fn pam(mut file: Vec<u8>) -> Option<(u32, u32, Pixels)> {
    const END: &[u8] = b"ENDHDR\n";
    let start = file.windows(END.len()).take(256).position(|w| w == END)? + END.len();
    let head = std::str::from_utf8(&file[..start]).ok()?;
    let value = |name: &str| head.lines().find_map(|line| line.strip_prefix(name)?.trim().parse::<u32>().ok());
    let (width, height) = (value("WIDTH ")?, value("HEIGHT ")?);
    let bytes = match value("MAXVAL ")? {
        255 => 1,
        65535 => 2,
        _ => return None,
    };
    if !head.starts_with("P7\n") || value("DEPTH ") != Some(4) || u64::from(width) * u64::from(height) * 4 * bytes != (file.len() - start) as u64 {
        return None;
    }
    let pixels = if bytes == 2 {
        Pixels::Sixteen(file[start..].chunks_exact(2).map(|v| u16::from_be_bytes([v[0], v[1]])).collect())
    } else {
        file.drain(..start);
        Pixels::Eight(file)
    };
    Some((width, height, pixels))
}

pub(crate) struct Ran {
    pub well: bool,
    pub out: Vec<u8>,
    pub said: String,
}

impl Ran {
    /// 잘못됐다고 적은 첫 줄(`-loglevel level+…` 으로 불렀을 때).
    pub(crate) fn trouble(&self) -> Option<&str> {
        self.said.lines().find(|line| line.contains("[error]") || line.contains("[fatal]"))
    }
}

/// FFmpeg 를 끝까지 돌린다. 표준 출력은 `most` 바이트까지만 읽는다 — 더 쓰면 파이프가 끊겨 스스로 끝난다.
pub(crate) fn run(ffmpeg: &Path, args: &[OsString], most: u64) -> Result<Ran, Error> {
    let mut command = Command::new(ffmpeg);
    command.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // 콘솔 창 없이, 앱보다 낮은 우선순위로.
        command.creation_flags(0x0800_0000 | 0x0000_4000);
    }
    let mut child = command.spawn().map_err(|e| cannot(format!("FFmpeg didn't start: {e}")))?;
    let (stdout, stderr) = (child.stdout.take(), child.stderr.take());
    std::thread::scope(|scope| {
        let out = scope.spawn(move || {
            let mut out = Vec::new();
            stdout.map(|pipe| pipe.take(most).read_to_end(&mut out));
            out
        });
        let said = scope.spawn(move || {
            let mut said = Vec::new();
            if let Some(mut pipe) = stderr {
                let _ = pipe.by_ref().take(MAX_WORDS).read_to_end(&mut said);
                // 읽기를 그치면 FFmpeg 가 다음 말을 적다 멈춘다.
                let _ = std::io::copy(&mut pipe, &mut std::io::sink());
            }
            said
        });
        let started = Instant::now();
        let well = loop {
            match child.try_wait() {
                Ok(Some(status)) => break Ok(status.success()),
                Ok(None) if started.elapsed() < TIME_LIMIT => std::thread::sleep(Duration::from_millis(10)),
                // 이미 끝났으면 죽이기가 실패할 뿐이다. 어느 쪽이든 기다려 거둔다.
                stuck => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break Err(cannot(stuck.map_or_else(|e| format!("FFmpeg: {e}"), |_| "FFmpeg took too long".into())));
                }
            }
        };
        let (out, said) = (out.join().unwrap_or_default(), said.join().unwrap_or_default());
        Ok(Ran { well: well?, out, said: String::from_utf8_lossy(&said).into_owned() })
    })
}

/// 사진 사본을 두는, 이 사용자만 볼 수 있는 임시 폴더. 다 쓰면 지운다.
struct Folder(PathBuf);

impl Folder {
    fn new() -> std::io::Result<Self> {
        static COUNT: AtomicU64 = AtomicU64::new(0);
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        // 이미 있으면 남이 만든 것이다 — 그 안에 쓰지 않는다.
        loop {
            let now = std::time::UNIX_EPOCH.elapsed().map_or(0, |t| t.as_nanos());
            let path = std::env::temp_dir().join(format!("os-still-{}-{now:x}-{}", std::process::id(), COUNT.fetch_add(1, Ordering::Relaxed)));
            match builder.create(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e),
            }
        }
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        // 못 지워도 할 일이 없다 — 임시 폴더라 시스템이 치운다.
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
