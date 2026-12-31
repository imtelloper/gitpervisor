// Filmvisor(영상 편집기) 실행 파일을 만든다: 오픈소스 FilmCraft 의 데스크톱 앱(apps/filmcraft)을 고정 커밋으로 받아 patches/ 를 걸고
// 릴리스로 빌드해 src-tauri/binaries/filmvisor-<타깃 트리플>[.exe] 에 놓는다. Gitpervisor 는 그것을 FILMCRAFT_DATA_DIR 과 함께 띄운다
// (src-tauri/src/commands/filmvisor.rs). 받기 · 빌드 · 검사의 공용 부분과 쓰는 법은 ../native-editor-build.mjs, 고친 까닭은
// PROVENANCE.md, 라이선스 검토는 LICENSES.md.
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { buildNativeEditor, craftNoticeSections, exactBytes, readText } from "../native-editor-build.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));

// 화면 이름이 든 문장은 0002 가 소스와 번역 카탈로그를 같이 바꿨다. 한쪽만 바뀌면 한국어 화면에 그 문장만 영어로 나오는데 오류는 없다.
function checkTranslations(src) {
  const dir = path.join(src, "crates", "ui-egui", "src", "i18n");
  const known = new Set(readText(path.join(dir, "ko.tsv")).split("\n").map((l) => l.split("\t")[1]).filter(Boolean));
  // 업스트림을 가리키는 두 문장(출처 표기 · 저장소 링크)만 원래 이름을 쓴다.
  const old = [...known].filter((s) => /\bFilmCraft\b/.test(s) && !/based on filmcraft|^FilmCraft on GitHub$/i.test(s));
  if (old.length) throw new Error(`ko.tsv still has upstream-named sources: ${old.join(" | ")}`);
  const marks = fs.readdirSync(dir).filter((f) => f.endsWith(".tsv") && /artcraft|discord/i.test(readText(path.join(dir, f))));
  if (marks.length) throw new Error(`brand marks in the translation catalogues: ${marks.join(", ")}`);
}

// 드라이버 헤더에서 옮긴 선언(ffi.rs)은 파일 머리에 그 헤더의 저작권 고지를 달고 있다.
function driverHeaderNotices(platform) {
  const files = fs.readdirSync(platform, { recursive: true }).map(String).filter((f) => path.basename(f) === "ffi.rs").sort();
  const notices = files.map((f) => {
    const lines = readText(path.join(platform, f)).split("\n");
    const head = lines.slice(0, lines.findIndex((l) => !/^\/\/(?![!/])/.test(l))).map((l) => l.replace(/^\/\/ ?/, "")).join("\n").trim();
    if (!/Permission is hereby granted/.test(head)) throw new Error(`${f}: no licence notice at the top; update driverHeaderNotices`);
    return `--- crates/platform/src/${f.replace(/\\/g, "/")}\n${head}\n`;
  });
  if (notices.length < 4) throw new Error(`expected the AMF, NVDEC, NVENC and VA-API headers, found ${files.join(", ")}`);
  return notices.join("\n");
}

buildNativeEditor({
  bin: "filmvisor",
  name: "Filmvisor",
  here,
  upstream: { name: "FilmCraft", url: "https://github.com/storytold/filmcraft", sha: "c4e987c11c3b06e9f2d337421b6697ce7bb081d0", version: "0.21.1" },
  pkg: "filmcraft",
  env(env, { triple, date }) {
    // 일본어 등 craft-fonts 글꼴은 싣지 않는다 — 한글은 OS 글꼴로 그린다(crates/ui-egui/src/cjk.rs).
    for (const k of ["CRAFT_FONTS_DIR", "CRAFT_FONTS_REQUIRED", "FILMCRAFT_VERSION"]) delete env[k];
    env.FILMCRAFT_BUILD_CHANNEL = "stable";
    env.FILMCRAFT_BUILD_SHA = this.upstream.sha;
    env.FILMCRAFT_BUILD_DATE = date;
    // rc.exe 가 없으면 아이콘 · VERSIONINFO 없이 조용히 빌드되는 것을 막는다(apps/filmcraft/build.rs).
    if (triple.endsWith("-windows-msvc")) env.FILMCRAFT_REQUIRE_WINRES = "1";
  },
  leftOut: [
    {
      // 영상 · 소리 코덱의 구현(0006). OS · 그래픽 드라이버의 것만 부른다.
      // MPEG-1/2 영상은 디코드만 0011 이 되살렸다(인코더는 계속 뺀다). MXF 속 MPEG-2 · H.264 는 0012 가 이 디코더와 OS 것에 잇는다.
      // AC-3 소리는 vendor/ac3 사본(filmvisor-ac3, 0013)이 푼다 — craft-audio 의 ac3-decode 는 E-AC-3 와 한 덩어리라 계속 막는다.
      what: "codec implementations patch 0006 leaves out",
      crates: /^(symphonia-codec-aac|symphonia-format-isomp4|rav1e|ravif|av1-.*|dav1d.*|openh264.*|nasm-rs|opus.*|libopus.*|fdk-aac.*|x26[45].*|craft-heif)$/,
      features: {
        "craft-video": ["h264-decode", "h264-encode", "hevc-decode", "hevc-encode", "vp8-decode", "vp8-encode", "vp9-decode", "vp9-encode", "av1-decode", "av1-encode",
          "mpeg2", "mpeg2-encode", "apv", "apv-decode", "apv-encode", "prores", "dnx"],
        "craft-audio": ["aac-decode", "aac-encode", "ac3-decode", "opus-decode", "opus-encode", "decode-native", "symphonia"],
        "craft-media": ["mpegts"],
        symphonia: ["aac", "isomp4"],
      },
    },
    {
      // 카메라 RAW · JPEG XL · OpenEXR · HEIF/AVIF(0007). craft-develop 에는 CC BY 데이터 표도 들어 있다. craft-develop-model 은
      // 보정 설정의 자료형뿐이라(푸는 코드 · 표 없음) 남는다 — 색 보정 화면의 craft-imaging 이 쓴다.
      // HEIC · AVIF · 카메라 RAW 사진은 0014 가 운영체제 디코더로 연다(vendor/os-still).
      // OpenEXR 은 0018 · 0084 · 0085 · 0087 · 0088 이 vendor/exr 사본(filmvisor-exr)으로 무압축 · RLE · ZIPS · ZIP · PIZ · PXR24 · ZSTD 읽기만 되살렸다. exr · craft-exr 는 다른 압축까지 한 덩어리라 계속 막는다.
      what: "image formats patch 0007 leaves out",
      crates: /^(craft-raw|craft-crw|craft-develop|craft-jxl|jxl-.*|zune-jpegxl|exr|craft-exr|filmcraft-dng)$/,
      features: { "craft-image-codecs": ["heif", "avif-decode", "avif-encode", "craft-video", "exr", "jxl", "jxl-encode"] },
    },
  ],
  forbiddenText: [
    "discord.gg", "Join the ArtCraft", "Part of the ArtCraft", "ArtCraft Website",
    "M104.28,49.49L81.55,0h-31.23l-3.17", // ArtCraft 워드마크 SVG 의 path — 이름 검사로는 못 잡는다
    // 상용 제품 이름을 단 단축키 묶음(0008)
    "Premiere Pro Compatible", "Final Cut Pro Compatible", "Avid Media Composer Compatible",
    "JetBrainsMono-Regular", "NotoSerif-Regular", // 사용자 확인을 받지 않은 글꼴 — 시험에서만 쓴다(crates/text 의 test-faces 피처)
    "craft.adwaita", "craft.breeze", // 0015 가 뺀 내장 테마의 id. 맨 이름은 Linux 창 단추 · 데스크톱 이름으로 남을 수 있어 넣지 않는다
  ],
  // 남은 것은 전부 craft-libs(고치지 않는 git 의존성)와 그 crates/theme 의 사본(vendor/craft-theme, 0015) 안에 있다. 출처 · 화면에 나오는 조건은 LICENSES.md 「남은 원본 이름」.
  knownMarks: [
    /"name":\s*"ArtCraft"/g, // 기본 테마 themes/artcraft.json
    /craft\.artcraft/g, // 같은 테마의 id
    /artcraft(?=\{\s*"schema": "craft-design-theme")/g, // 같은 테마의 파일 키
    /craft\.ar[\s\S]{1,4}artcraft/g, // 같은 id 를 x86_64 기계어 즉치값 두 개로 비교하는 코드
    exactBytes("while ArtCraft Launcher › Settings › AI agents › Let AI agents use Craft apps is on."),
    exactBytes("Off: turn on AI agents in ArtCraft Launcher › Settings › AI agents."),
    exactBytes("ArtCraft Launcher: agents "),
    exactBytes("couldn't watch the ArtCraft Launcher's agents switch, so agents stay off: "),
    /artcraft-launche/g, // craft-update 런처 카탈로그 이름 — 업데이터를 끈 판에서는 불리지 않는다
    /https:\/\/getartcraft\.com\/launcher-catalog\.toml/g, // 같은 카탈로그 주소
    /https:\/\/getartcraft\.com\/apps\//g, // craft-update 의 앱 페이지 주소
    /ARTCRAFT_LAUNCHER_PRETEND_VERSION/g, // craft-update 개발용 환경변수 이름
    /Documents\/ArtCraft\/Agents/g, // MCP 도구 설명의 에이전트 기본 폴더
  ],
  checkSource: checkTranslations,
  notices(src, pkgs) {
    const fonts = path.join(src, "assets", "fonts");
    return {
      intro: [
        "Build settings: no craft-fonts input (Korean, Chinese and Japanese use the system's fonts), no updater, no",
        "H.264 / HEVC / AAC / VP8 / VP9 / AV1 / ProRes / DNx / APV / E-AC-3 / Opus implementations, no MPEG-1/2 video or AC-3",
        "encoder, no MPEG-TS, JPEG XL, HEIF / AVIF or camera raw decoders, no OpenEXR B44, DWA or HTJ2K compression",
        "and no OpenEXR writer. Compiled in: MP3, FLAC, Vorbis, ALAC, PCM, Motion JPEG, Filmvisor's own intermediate format",
        "(10 / 12-bit JPEG pictures, ITU-T T.81, with lossless alpha), and for decoding only MPEG-1/2 video, AC-3 and OpenEXR",
        "(uncompressed, RLE, ZIPS, ZIP, PIZ, PXR24, and deep pixels of them).",
        "HEIC, AVIF and camera raw photos are opened by the operating system's own decoders (Windows Imaging Component and",
        "ImageIO; on Linux only the preview a camera saved inside a raw file is opened).",
        "HEIC and AVIF photos the system can't open, and OpenEXR files with other compressions, are read by the user's own",
        "FFmpeg, which is not included.",
        "",
        "Among the crates listed below as \"workspace\", these come from the patches: filmvisor-ac3 is a modified copy of the",
        "AC-3 decoder of craft-libs (https://github.com/storytold/craft-libs, rev 52b9746c, MIT OR Apache-2.0) with its E-AC-3",
        "part, programme assembler and encoder taken out; craft-theme is a copy of the theme crate of the same craft-libs rev",
        "(MIT OR Apache-2.0) without its Adwaita and Breeze built-in themes; filmvisor-exr is a modified copy of the exr crate",
        "1.74.3 (https://github.com/johannesvollmer/exrs, BSD-3-Clause) that only reads files stored uncompressed or with RLE,",
        "ZIPS, ZIP, PIZ or PXR24, with the code of its other compressions and its writers taken out; filmcraft-intermediate and os-still",
        "are Gitpervisor's own crates.",
        "",
        "H.264, HEVC, VP9, AV1 and AAC are decoded and encoded only by the operating system (Media Foundation, VideoToolbox,",
        "AudioToolbox) or the graphics driver (NVENC / NVDEC, AMF, Quick Sync, VA-API) of the computer Filmvisor runs on.",
        "The operating system's licence may limit them to personal, non-commercial use; commercial use may need a licence of",
        "its own.",
        "",
        "Fonts compiled in: Inter (SIL Open Font License 1.1) and egui's defaults (Ubuntu Light, Hack, Noto Emoji,",
        "emoji-icon-font, egui-icons). Interface icons: Lucide (ISC), Phosphor (MIT), Tabler (MIT), IBM",
        "Carbon (Apache-2.0). Their copyright lines and licence texts are below.",
        "",
        "This software is based in part on the work of the Independent JPEG Group (jpeg-encoder crate, IJG licence).",
      ],
      sections: [
        ["Fonts in FilmCraft (assets/fonts, unmodified)", `--- OFL-Inter.txt\n${readText(path.join(fonts, "OFL-Inter.txt"))}\n`],
        ["Driver interfaces declared from vendor headers (no vendor code is included)", driverHeaderNotices(path.join(src, "crates", "platform", "src"))],
        ...craftNoticeSections(pkgs),
      ],
    };
  },
});
