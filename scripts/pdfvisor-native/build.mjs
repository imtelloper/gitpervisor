// Pdfvisor(PDF 편집기) 실행 파일을 만든다: 오픈소스 PdfCraft 의 데스크톱 앱(apps/pdfcraft)을 고정 커밋으로 받아 patches/ 를 걸고
// 릴리스로 빌드해 src-tauri/binaries/pdfvisor-<타깃 트리플>[.exe] 에 놓는다. Gitpervisor 는 그것을 PDFCRAFT_CONFIG_DIR 과 함께 띄운다
// (src-tauri/src/commands/pdfvisor.rs). 받기 · 빌드 · 검사의 공용 부분과 쓰는 법은 ../native-editor-build.mjs, 고친 까닭은
// PROVENANCE.md, 라이선스 검토는 LICENSES.md.
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { buildNativeEditor, craftNoticeSections, readText } from "../native-editor-build.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));

// 번역 카탈로그(0009)의 열쇠는 영어 원문이라, 패치가 원문만 바꾸면 한국어 화면에 그 문장만 영어로 나오는데 오류는 없다. 0009 · 0010 · 0011 · 0013 · 0031 · 0033 이 원문을
// 바꾸거나 더한 문장이 카탈로그에도 있는지 보고(0012 는 시험만, 0014 는 내장 테마만 — 문구 없음), 표장이 섞이지 않았는지 본다. "PdfCraft" 는 남는다 — 앱이 그릴 때 이름을 바꾼다(0004).
function checkTranslations(src) {
  const dir = path.join(src, "i18n", "locales", "ko");
  const text = ["pdfcraft.tsv", "common.tsv"].map((f) => readText(path.join(dir, f))).join("\n");
  if (/artcraft|discord|acrobat/i.test(text)) throw new Error("brand marks in i18n/locales/ko");
  const known = new Set(text.split("\n").map((l) => l.split("\t")[1]));
  const changed = ["256-bit AES (PDF 2.0)", "Enable document JavaScript", "Source code on GitHub",
    "The built-in text recognition needs model files that this app doesn't include. Install Tesseract and choose it as the engine.",
    "The document is saved, but a comment is still being typed. Post or cancel it, then close.",
    "Korean text needs a Korean font that may be embedded, and this computer has none. Install NanumGothic or Noto Sans CJK, then restart the app.",
    "{chars} can't be written into the PDF yet: Fill & Sign text is Western European or Korean only. Pick a numeric format such as dd.mm.yyyy.",
    "Windows has no text recognition for this language. In Windows Settings › Time & language › Language & region, open the Language options of the language (for example Korean) and install Optical character recognition.",
    "This version of macOS has no text recognition for this language. macOS 13 or later is needed for Korean and most others.",
    "The text recognition that comes with the system",
    "Opening photos…",
    "Opened the preview the camera saved in {name}. It may be smaller than the photo.",
    "This HEIC photo can't be opened. If other HEIC photos don't open either, install HEIF Image Extensions and HEVC Video Extensions from the Microsoft Store, or get FFmpeg in Gitpervisor and restart Pdfvisor. You can also convert the photo to PNG or JPEG.",
    "This AVIF image can't be opened. If other AVIF images don't open either, install HEIF Image Extensions and AV1 Video Extension from the Microsoft Store, or get FFmpeg in Gitpervisor and restart Pdfvisor. You can also convert the image to PNG or JPEG.",
    "This camera raw photo can't be opened, and it has no preview inside. If other raw photos don't open either, install Raw Image Extension from the Microsoft Store.",
    "This Mac can't open this photo. Convert it to PNG or JPEG.",
    "HEIC and AVIF images take FFmpeg 8.0 or later on this system. Get it in Gitpervisor and restart Pdfvisor, or convert the image to PNG or JPEG.",
    "The end of this camera raw file is missing, so it can't be opened. Copy it from the camera or memory card again.",
    "Choose a PNG, JPEG, HEIC, AVIF, JPEG XL, OpenEXR or camera raw image. A PNG or JPEG can be up to 4 MiB. Transparency is preserved.",
    "On this system a camera raw photo opens as the preview its camera saved in it, and this one has none. Convert it to PNG or JPEG.",
    "This photo is too large to open."];
  const missing = changed.filter((s) => !known.has(s));
  if (missing.length) throw new Error(`no Korean for: ${missing.join(" | ")}`);
}

// 이 craft-libs 판은 Solarized 색값을 실으면서 라이선스 전문을 두지 않았다(뒤 판에는 licenses/solarized/ 가 있다).
// 0014 의 vendor/craft-theme 사본에도 같은 전문을 넣었지만 고지에는 이 상수를 싣는다.
const SOLARIZED_LICENSE = `Copyright (c) 2011 Ethan Schoonover

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in
all copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
THE SOFTWARE.`;

buildNativeEditor({
  bin: "pdfvisor",
  name: "Pdfvisor",
  here,
  upstream: { name: "PdfCraft", url: "https://github.com/storytold/pdfcraft", sha: "1955e5635f37405e001a086eb00f06762d3296a7", version: "0.23.2" },
  pkg: "pdfcraft",
  env(env, { work, src, triple }) {
    // 채널 · 판 문자열은 비워 둔다 — 정보 창은 업스트림 Cargo.toml 의 판을 보여 준다.
    for (const k of ["CRAFT_FONTS_REQUIRED", "PDFCRAFT_BUILD_CHANNEL", "PDFCRAFT_VERSION", "PDFCRAFT_BUILD_LABEL", "PDFCRAFT_BUILD_SHA", "PDFCRAFT_BUILD_DATE", "AWS_LC_SYS_CFLAGS"]) delete env[k];
    // craft-fonts(일본어 등 OFL 글꼴)는 싣지 않는다. 비워 두면 build.rs 가 옆 폴더의 사본을 찾아 쓰므로 없는 경로로 덮는다.
    env.CRAFT_FONTS_DIR = path.join(work, "no-craft-fonts-here");
    env.CRAFT_I18N_DIR = path.join(src, "i18n");
    env.CRAFT_I18N_REQUIRED = "1";
    // rc.exe 가 없으면 아이콘 · VERSIONINFO 없이 조용히 빌드되는 것을 막는다(apps/pdfcraft/build.rs).
    if (triple.endsWith("-windows-msvc")) env.PDFCRAFT_REQUIRE_WINRES = "1";
  },
  leftOut: [
    {
      what: "video and audio codecs",
      crates: /^(craft-(video|audio|media|heif)|heic-rs|symphonia.*|rav1e|ravif|av1-.*|dav1d.*|openh264.*|opus.*|libopus.*|fdk-aac.*|minimp3.*|x26[45].*|ffmpeg.*)$/,
      features: {},
    },
    {
      // 카메라 RAW · JPEG XL · OpenEXR · HEIF/AVIF 의 디코더와 PRC 3D(0007). HEIC · AVIF · RAW 사진은 0013 이 운영체제의 디코더로 연다.
      what: "image and 3D formats patch 0007 leaves out",
      crates: /^(craft-raw|craft-crw|craft-develop.*|craft-jxl|jxl-.*|zune-jpegxl|exr|craft-exr|craft-prc|pdfcraft-prc-render)$/,
      features: { "craft-image-codecs": ["heif", "avif", "avif-decode", "craft-video", "exr", "jxl", "jxl-encode"] },
    },
  ],
  forbiddenText: [
    "discord.gg", "Join the ArtCraft", "Part of the ArtCraft", "ArtCraft website",
    "M104.28,49.49L81.55,0h-31.23l-3.17", // ArtCraft 워드마크 SVG 의 path — 이름 검사로는 못 잡는다
    "Dancing Script", "JetBrains Mono", // 0008 이 뺀 글꼴의 이름표
    "craft.adwaita", "craft.breeze", // 0014 가 뺀 내장 테마의 id. 맨 이름은 Linux 창 단추 · 아이콘 테마 이름으로 남을 수 있어 넣지 않는다
  ],
  // 남은 것은 전부 craft-libs(고치지 않는 git 의존성)와 그 crates/theme 의 사본(vendor/craft-theme, 0014) 안에 있다. 출처 · 화면에 나오는 조건은 LICENSES.md 「남은 원본 이름」.
  knownMarks: [
    /"name":\s*"ArtCraft"/g, // 기본 테마 themes/artcraft.json
    /craft\.artcraft/g, // 같은 테마의 id
    /artcraft(?=\{\s*"schema": "craft-design-theme")/g, // 같은 테마의 파일 키
    /craft\.ar[\s\S]{1,4}artcraft/g, // 같은 id 를 x86_64 기계어 즉치값 두 개로 비교하는 코드
    /artcraft-launche/g, // craft-update 런처 카탈로그 이름 — 업데이터를 끈 판에서는 불리지 않는다
    /https:\/\/getartcraft\.com\/launcher-catalog\.toml/g, // 같은 카탈로그 주소
    /https:\/\/getartcraft\.com\/apps\//g, // craft-update 의 앱 페이지 주소
    /ARTCRAFT_LAUNCHER_PRETEND_VERSION/g, // craft-update 개발용 환경변수 이름
  ],
  checkSource: checkTranslations,
  notices(src, pkgs) {
    const dirOf = (name) => {
      const p = pkgs.find((q) => q.name === name);
      if (!p) throw new Error(`${name} is not in the graph; update notices()`);
      return path.dirname(p.manifest_path);
    };
    const files = (root, list) => list.map((f) => `--- ${f}\n${readText(path.join(root, f))}\n`).join("\n");
    const under = (dir) => fs.readdirSync(path.join(src, dir), { recursive: true }).map((f) => `${dir}/${String(f).replace(/\\/g, "/")}`)
      .filter((f) => fs.statSync(path.join(src, f)).isFile()).sort();
    return {
      intro: [
        "Build settings: no craft-fonts input (Korean, Chinese and Japanese use the fonts installed on the computer; none is",
        "included, and Korean text written into a PDF embeds the characters used from such a font), no text recognition",
        "models, no updater, no video or audio codecs, no OpenEXR, JPEG XL, HEIF / AVIF or camera raw decoders, no PRC 3D.",
        "HEIC, AVIF and camera raw photos are opened by the operating system's own decoders (Windows Imaging Component and",
        "ImageIO; on Linux only the preview a camera saved inside a raw file is opened).",
        "HEIC and AVIF photos the system can't open are read by the user's own FFmpeg, which is not included.",
        "",
        "Among the crates listed below as \"workspace\", these come from the patches: craft-image-codecs, craft-theme,",
        "craft-pages and craft-review are copies of the crates of the same craft-libs rev (https://github.com/storytold/craft-libs, rev 9888a585,",
        "MIT OR Apache-2.0) - the first without modules, the second without its Adwaita and Breeze built-in themes, the third",
        "with another way of scrolling documents of mixed page sizes, the fourth with more kinds of photos in its signature",
        "window. egui-winit is a copy of the crate of the same egui rev (https://github.com/storytold/egui, rev f5025284, MIT OR",
        "Apache-2.0) with two later commits of that repository. os-still is Gitpervisor's own crate.",
        "",
        "Fonts compiled in: Inter (SIL Open Font License 1.1), the Foxit substitutes for the standard PDF fonts (BSD-3-Clause)",
        "and egui's defaults (Ubuntu Light, Hack, Noto Emoji, emoji-icon-font, egui-icons). The upstream files below also name",
        "JetBrains Mono, Dancing Script, craft-fonts and the ocrs models: this build does not include them.",
        "",
        "This software is based in part on the work of the Independent JPEG Group (jpeg-encoder crate, IJG licence).",
      ],
      sections: [
        ["PdfCraft — licenses/ (Adobe CMap resources, ICU4X data, Foxit fonts, the hayro PDF backend)", files(src, under("licenses"))],
        ["Inter, Lucide and the freehand-highlighter icon in PdfCraft (assets/, unmodified)", files(src, ["assets/fonts/OFL-Inter.txt", "assets/icons/LICENSE-lucide.txt", "assets/icons/LICENSE-freehand-highlighter.txt"])],
        ["craft-image-codecs, a copy with modules removed (vendor/craft-image-codecs) — NOTICE", files(src, ["vendor/craft-image-codecs/NOTICE"])],
        ["craft-i18n — the Korean interface catalogues, extended (i18n/locales/ko)", files(src, ["i18n/LICENSE-MIT", "i18n/LICENSE-APACHE"])],
        ["SCOWL — the English word list in craft-text", files(dirOf("craft-text"), ["assets/spell/LICENSE-SCOWL.txt"])],
        ["Colour profiles in hayro-jpeg2000", files(dirOf("hayro-jpeg2000"), ["assets/LICENSE.txt"])],
        ["Solarized Dark colours in craft-theme (github.com/altercation/solarized)", SOLARIZED_LICENSE],
        ...craftNoticeSections(pkgs),
      ],
    };
  },
});
