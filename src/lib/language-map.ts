const EXT_LANG: Record<string, string> = {
  ts: "typescript",
  tsx: "typescript",
  mts: "typescript",
  js: "javascript",
  jsx: "javascript",
  mjs: "javascript",
  cjs: "javascript",
  rs: "rust",
  py: "python",
  c: "c",
  h: "c",
  cpp: "cpp",
  cc: "cpp",
  cxx: "cpp",
  hpp: "cpp",
  hh: "cpp",
  cs: "csharp",
  java: "java",
  kt: "kotlin",
  go: "go",
  rb: "ruby",
  php: "php",
  zig: "zig",
  swift: "swift",
  json: "json",
  html: "html",
  htm: "html",
  vue: "html",
  svelte: "html",
  css: "css",
  scss: "scss",
  less: "less",
  md: "markdown",
  markdown: "markdown",
  yaml: "yaml",
  yml: "yaml",
  toml: "ini",
  ini: "ini",
  cfg: "ini",
  conf: "ini",
  env: "ini", // production.env 등 — KEY=value + # 주석은 ini 토크나이저가 잘 처리
  properties: "ini",
  xml: "xml",
  svg: "xml",
  sql: "sql",
  sh: "shell",
  bash: "shell",
  ps1: "powershell",
  psm1: "powershell",
  bat: "bat",
  cmd: "bat",
};

export function languageOf(path: string): string {
  const base = path.split("/").pop() ?? path;
  if (/^dockerfile$/i.test(base)) return "dockerfile";
  // .env / .env.local / .env.production … — dotfile이라 확장자 규칙에 안 걸려 별도 처리.
  if (base === ".env" || base.startsWith(".env.")) return "ini";
  const dot = base.lastIndexOf(".");
  if (dot <= 0) return "plaintext";
  return EXT_LANG[base.slice(dot + 1).toLowerCase()] ?? "plaintext";
}

// 뷰어가 이미지로 여는 확장자.
//
// 동영상과 같은 원칙 — **확장자 목록은 "표시를 시도할 대상"이지 디코드 보장이 아니다.**
// tiff/heic는 macOS 웹뷰(WKWebView·ImageIO)에선 그려지지만 Windows(WebView2·Chromium)에선
// 디코드가 실패한다(실측). 그래도 목록에 두는 편이 낫다 — 빼면 "바이너리 파일"이라는 엉뚱한
// 안내가 나오고, 넣으면 macOS에선 제대로 보이고 Windows에선 ImageView가 형식 미지원임을
// 알리며 외부 앱으로 넘겨준다.
export const IMAGE_EXT = new Set([
  "png",
  "jpg",
  "jpeg",
  "gif",
  "webp",
  "bmp",
  "ico",
  "avif",
  "svg",
  "tif",
  "tiff",
  "heic",
  "heif",
]);

/** 이미지로 렌더할 파일인지 (확장자 기준). svg도 이미지로 본다. */
export function isImage(path: string): boolean {
  const base = path.split("/").pop() ?? path;
  const dot = base.lastIndexOf(".");
  if (dot <= 0) return false;
  return IMAGE_EXT.has(base.slice(dot + 1).toLowerCase());
}

// 뷰어가 <video>/<audio>로 재생을 시도하는 확장자.
//
// **확장자는 컨테이너일 뿐 코덱을 보장하지 않는다.** 재생 가능 여부는 앱이 아니라 각 OS의
// 웹뷰 엔진이 정한다(macOS WKWebView는 WebM/VP9가 안 될 수 있고, Linux WebKitGTK는 설치된
// GStreamer 플러그인에 좌우된다). 그래서 이 목록은 "재생을 시도할 대상"이고, 실패는
// MediaView가 코덱 미지원으로 안내하며 외부 앱 열기로 넘긴다.
// avi/mkv/wmv/flv는 웹뷰가 대개 못 푼다 — 그래도 목록에 있어야 뷰어가 열리고, 거기서
// "mp4로 변환해 열기"(ffmpeg)를 제안할 수 있다. `ts`는 넣지 않는다(TypeScript와 충돌).
export const VIDEO_EXT = new Set([
  "mp4",
  "m4v",
  "mov",
  "webm",
  "ogv",
  "avi",
  "mkv",
  "wmv",
  "flv",
  // 녹화기·CCTV 의 원시 스트림 — 웹뷰는 못 틀고 길이·색인도 없어, 플레이어가 순차 변환(hls.rs §순차 모드)으로 넘긴다.
  "h264",
  "264",
  "h265",
  "265",
  "hevc",
]);
export const AUDIO_EXT = new Set(["mp3", "wav", "m4a", "aac", "flac", "oga", "ogg"]);

function extOf(path: string): string {
  const base = path.split("/").pop() ?? path;
  const dot = base.lastIndexOf(".");
  return dot <= 0 ? "" : base.slice(dot + 1).toLowerCase();
}

/** 뷰어에서 재생할 동영상인가. */
export function isVideo(path: string): boolean {
  return VIDEO_EXT.has(extOf(path));
}

/** 뷰어에서 재생할 오디오인가. */
export function isAudio(path: string): boolean {
  return AUDIO_EXT.has(extOf(path));
}

/** 재생 대상(동영상·오디오) 전체 — 라우팅·diff 게이팅에서 함께 쓴다. */
export function isPlayable(path: string): boolean {
  return isVideo(path) || isAudio(path);
}

// Office 문서 — ZIP+XML(또는 OLE) 바이너리다. 뷰어에서 텍스트 diff를 시도하면 "바이너리 파일"이라는
// 막다른 안내만 나오므로 라우팅을 가른다 — OOXML 은 자체 보기(isXlsx·isDocx·isPptx), 구형 이진 형식은
// OS 기본 앱(Word/Excel/PowerPoint)으로. csv는 일부러 뺐다 — 텍스트라 Monaco에서 보는 게 낫다.
const OFFICE_EXT = new Set([
  "doc",
  "docx",
  "docm",
  "xls",
  "xlsx",
  "xlsm",
  "ppt",
  "pptx",
  "pptm",
  "ppsx",
]);

/** Office 문서인가 — 자체 보기 또는 OS 기본 앱 카드로 갈 파일(뷰어 라우팅·diff 게이팅 공용). */
export function isOffice(path: string): boolean {
  return OFFICE_EXT.has(extOf(path));
}

/** 앱 안 시트 보기(XlsxView)로 열 Excel 통합 문서인가 — 구형 이진 `.xls` 는 빠진다(DOCS/office-viewer-design.md). */
export function isXlsx(path: string): boolean {
  const ext = extOf(path);
  return ext === "xlsx" || ext === "xlsm";
}

/** 앱 안 문서 보기(DocxView)로 열 Word 문서인가 — 구형 이진 `.doc` 은 빠진다(DOCS/office-viewer-design.md). */
export function isDocx(path: string): boolean {
  const ext = extOf(path);
  return ext === "docx" || ext === "docm";
}

/** 앱 안 슬라이드 보기(PptxView)로 열 PowerPoint 문서인가 — 구형 이진 `.ppt` 는 빠진다(DOCS/office-viewer-design.md). */
export function isPptx(path: string): boolean {
  const ext = extOf(path);
  return ext === "pptx" || ext === "pptm" || ext === "ppsx";
}

/** 내장 PDF 뷰어로 열 문서인가. */
export function isPdf(path: string): boolean {
  return extOf(path) === "pdf";
}

const PLAIN_TEXT_EXT = new Set(["txt", "log", "csv", "tsv", "text"]);

/** 앱 뷰어(문서 창)에서 볼 만한 파일인가 — 폴더 창의 "Gitpervisor 에서 열기"·더블클릭이 쓴다. 아니면 OS 기본 앱으로 넘긴다. */
export function viewsInApp(path: string): boolean {
  return (
    isImage(path) ||
    isPlayable(path) ||
    isPdf(path) ||
    languageOf(path) !== "plaintext" ||
    PLAIN_TEXT_EXT.has(extOf(path))
  );
}

/** 텍스트 diff를 스폰하지 않고 자기 뷰어로 여는 파일인가 — useDiff·diff 프리페치·문서 창 prefetch 공용 게이트. */
export function opensInOwnViewer(path: string): boolean {
  return isImage(path) || isPlayable(path) || isOffice(path) || isPdf(path);
}

// 브라우저로 렌더 가능한 HTML 문서 확장자만. languageOf(path)==="html"은 .vue/.svelte도
// 잡지만 그건 렌더 가능한 페이지가 아니라 별도로 좁게 판정한다.
const HTML_EXT = new Set(["html", "htm", "xhtml"]);

/** 내장 브라우저로 열 수 있는 HTML 문서인지 (확장자 기준). */
export function isHtml(path: string): boolean {
  const base = path.split("/").pop() ?? path;
  const dot = base.lastIndexOf(".");
  if (dot <= 0) return false;
  return HTML_EXT.has(base.slice(dot + 1).toLowerCase());
}
