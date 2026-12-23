// 오피스 도구 창의 페이지 — 업스트림 "호스트 모드"의 호스트 쪽이다. 계약은 scripts/office-apps/README.md.
// 파일 경로는 여기 없다: Rust(commands/office_app.rs)가 창마다 들고 있고, 이 페이지는 이름과 바이트만 주고받는다.

const { invoke } = window.__TAURI_INTERNALS__;
const $ = (id) => document.getElementById(id);

const boot = await invoke("office_app_boot");
const { app, text } = boot;
document.documentElement.lang = boot.lang;
document.documentElement.dataset.theme = boot.theme;
$("gpv-loading").textContent = text.loading;
$("gpv-notice-close").textContent = text.close;

// ---- 알림 줄 ----

let retry = null;
function showNotice(message, onRetry, retryLabel = text.retry) {
  retry = onRetry ?? null;
  $("gpv-notice-text").textContent = message;
  $("gpv-notice-retry").textContent = retryLabel;
  $("gpv-notice-retry").hidden = !retry;
  $("gpv-notice").hidden = false;
}
function hideNotice() {
  retry = null;
  $("gpv-notice").hidden = true;
}
// 닫기 = 못 쓴 저장을 버린다. 앱에 그 문서가 아직 있으면 앱의 "저장 안 됨" 표시가 남는다(gpv:unsaved).
$("gpv-notice-close").onclick = () => {
  unsaved.clear();
  hideNotice();
  reportDirty();
  // 누른 단추가 숨으면 초점이 아무 데도 없어 다음에 친 첫 글자가 사라진다
  canvas.focus();
};
$("gpv-notice-retry").onclick = () => {
  const again = retry;
  hideNotice();
  canvas.focus();
  again?.();
};
const reason = (e) => (e && typeof e === "object" && "message" in e ? String(e.message) : String(e));

// ---- 저장 ----
// 앱은 save 를 보낸 순간 저장된 것으로 친다. 디스크에 닿았는지는 gpv:saved · gpv:unsaved 로 알려 주고, 닿지 않은 것은 여기서도 이름별로 들고
// 있는다 — 앱이 그 문서를 이미 닫았으면 남은 사본은 이것뿐이다. 창을 닫을 때 앱이 "바뀐 것 없음"이라고 해도 묻게 한다.

let appDirty = false;
let reported = false;
const unsaved = new Map();
// 이 창이 몇 번째 문서를 들고 있는지 — 못 쓴 저장이 지금 문서의 것인지 가른다.
let documentNo = 0;
function reportDirty() {
  const dirty = appDirty || unsaved.size > 0;
  if (dirty === reported) return;
  reported = dirty;
  invoke("office_app_set_dirty", { dirty }).catch((e) => console.error("office_app_set_dirty", e));
}
const tellApp = (type, name) => canvas.dispatchEvent(new CustomEvent(type, { detail: { name } }));

/** 못 쓴 저장들 중 마지막 것을 알림 줄에 올린다. 없으면 줄을 내린다. */
function showUnsaved() {
  const last = [...unsaved.values()].at(-1);
  if (last) showNotice(last.message, () => enqueueSave(last.detail), last.retryLabel);
  else hideNotice();
}

async function save(detail) {
  const { name, bytes } = detail;
  const isExport = detail.export === true;
  const failed = (message, again = detail, retryLabel = text.retry) => {
    if (isExport) return showNotice(message, () => enqueueSave(again), retryLabel);
    unsaved.set(name, { message, detail: again, retryLabel });
    tellApp("gpv:unsaved", name);
    showUnsaved();
  };
  try {
    const saved = await invoke("office_app_save", bytes instanceof Uint8Array ? bytes : new Uint8Array(bytes), {
      headers: { "gpv-name": encodeURIComponent(name), "gpv-save-as": String(detail.saveAs === true), "gpv-export": String(isExport) },
    });
    if (!saved) {
      if (!isExport) failed(text.saveCancelled);
      return;
    }
    if (!isExport) {
      // 저장 이름은 내용을 따라 바뀐다. 같은 문서를 다른 이름으로 저장했으면 앞서 못 쓴 것은 옛 내용이다 — 남겨 두면 [다시 시도]가 옛 내용을 쓴다.
      for (const [key, left] of unsaved) {
        if (key === name || (left.detail.documentNo === detail.documentNo && left.detail.seq < detail.seq)) unsaved.delete(key);
      }
      tellApp("gpv:saved", name);
      showUnsaved();
    }
  } catch (e) {
    // 밖에서 바뀐 파일은 다시 시도해도 늘 거절된다 — 다른 이름으로 저장하는 길을 준다.
    if (e?.code === "CONFLICT" && !isExport) failed(`${text.saveFailed} ${reason(e)}`, { ...detail, saveAs: true }, text.saveAs);
    else failed(`${text.saveFailed} ${reason(e)}`);
  } finally {
    reportDirty();
  }
}
let saving = Promise.resolve();
let saveSeq = 0;
function enqueueSave(asked) {
  // 다시 시도는 처음 보낼 때의 문서 번호 · 순서를 그대로 쓴다
  const detail = asked.seq ? asked : { ...asked, documentNo, seq: ++saveSeq };
  // 디스크에 닿을 때까지는 "저장 안 됨"이다 — 앱은 곧 깨끗하다고 알리므로, 줄을 서기 전에 먼저 적는다.
  if (detail.export !== true) {
    unsaved.set(detail.name, unsaved.get(detail.name) ?? { message: text.saveCancelled, detail, retryLabel: text.retry });
    reportDirty();
  }
  return (saving = saving.then(() => save(detail)));
}

// 호스트 모드를 거치지 않는 내려받기(<a download>)도 저장 대화상자로 — 웹뷰의 기본 내려받기는 어디에 저장됐는지 보이지 않는다.
const anchorClick = HTMLAnchorElement.prototype.click;
HTMLAnchorElement.prototype.click = function () {
  if (this.hasAttribute("download") && this.href.startsWith("blob:")) {
    const name = this.download || "file";
    fetch(this.href)
      .then((r) => r.arrayBuffer())
      .then((buf) => enqueueSave({ name, bytes: new Uint8Array(buf), saveAs: false, export: true }))
      .catch((e) => showNotice(`${text.saveFailed} ${reason(e)}`));
    return;
  }
  if (/^https?:/.test(this.href)) return void openLink(this.href);
  anchorClick.call(this);
};

// ---- 링크 · 전체 화면 · 웹뷰 단축키 ----

const openLink = (url) => invoke("office_app_open_link", { url: String(url) }).catch((e) => showNotice(reason(e)));
window.open = (url) => {
  if (/^https?:/.test(String(url))) openLink(url);
  return null;
};
document.addEventListener("fullscreenchange", () => {
  invoke("office_app_set_fullscreen", { fullscreen: document.fullscreenElement !== null }).catch((e) => console.error("office_app_set_fullscreen", e));
});
document.addEventListener("contextmenu", (e) => e.preventDefault());
// 웹뷰의 새로고침 · 뒤로 가기는 문서를 통째로 날린다. 기본 동작만 막고 이벤트는 앱까지 보낸다.
window.addEventListener(
  "keydown",
  (e) => {
    const mod = e.ctrlKey || e.metaKey;
    const key = e.key.toLowerCase();
    if (e.key === "F5" || e.key === "F3" || e.key === "F7" || (mod && ["r", "p", "f", "g", "j", "u", "o", "s", "n", "+", "-", "=", "0"].includes(key)) || (e.altKey && ["arrowleft", "arrowright"].includes(key))) {
      e.preventDefault();
    }
  },
  { capture: true },
);

// ---- 글꼴 ----

const fontBytes = async (id) => {
  const r = await fetch(`/fonts/${id}`);
  if (!r.ok) throw new Error(`font ${id}: HTTP ${r.status}`);
  return r;
};
window.queryLocalFonts = async () =>
  boot.fonts.map(({ id, family, fullName, postscriptName, style }) => ({ family, fullName, postscriptName, style, blob: async () => (await fontBytes(id)).blob() }));
const uiFonts = [];
for (const { id, name, index } of boot.uiFonts) {
  try {
    uiFonts.push({ name, index, bytes: new Uint8Array(await (await fontBytes(id)).arrayBuffer()) });
  } catch (e) {
    console.error("ui font", name, e);
  }
}
globalThis.gpvOffice = { lang: boot.lang, theme: boot.theme, uiFonts };

// ---- 앱 ----

const canvas = document.createElement("canvas");
canvas.id = `${app}_canvas`;
canvas.tabIndex = 0;
canvas.dataset.host = "page";
document.body.prepend(canvas);
// 글자는 엔진(eframe)이 만든 숨은 입력칸으로만 들어온다. 캔버스를 누르면 브라우저가 초점을 캔버스로 옮기고 엔진은 다음 프레임에야 되돌리는데, 큰 문서를
// 저장하는 동안처럼 프레임이 밀리면 그 사이에 친 한글 첫 글자들이 사라진다(2026-12-22) — 기다리지 않고 바로 넘긴다.
canvas.addEventListener("focus", () => document.querySelector('input:not([type="file"])')?.focus({ preventScroll: true }));
// 캔버스와 숨은 입력칸은 한 자리다. 엔진은 캔버스의 blur 안에서 누가 초점을 가졌는지 묻는데 그 순간에는 아무도 없어 "창이 초점을 잃었다"고 알리고, 누르고
// 있던 마우스를 버린다 — 리본 단추를 눌러도 아무 일이 없다. 엔진보다 먼저(window 캡처) 듣고 이 이동은 알리지 않는다.
window.addEventListener(
  "blur",
  (e) => {
    if (e.target === canvas && e.relatedTarget instanceof HTMLInputElement) e.stopImmediatePropagation();
  },
  { capture: true },
);

async function sendDocument() {
  // 읽는 동안 문서가 갈리면(gpv:replaced) boot.document 가 비워진다
  const name = boot.document;
  try {
    const bytes = new Uint8Array(await invoke("office_app_read_document"));
    documentNo++;
    canvas.dispatchEvent(new CustomEvent(`${app}:open`, { detail: { name, bytes } }));
  } catch (e) {
    showNotice(`${text.openFailed} ${reason(e)}`, sendDocument);
  }
}
const failed = (message) => {
  $("gpv-loading").textContent = `${text.startFailed}\n${message}`;
};
canvas.addEventListener(`${app}:ready`, () => {
  $("gpv-loading").remove();
  // 글꼴 바이트는 앱이 이미 자기 메모리로 옮겼다.
  uiFonts.length = 0;
  canvas.focus();
  if (boot.document) void sendDocument();
});
canvas.addEventListener(`${app}:save`, (e) => void enqueueSave(e.detail));
canvas.addEventListener(`${app}:dirty`, (e) => {
  appDirty = e.detail?.dirty === true;
  reportDirty();
});
canvas.addEventListener(`${app}:failed`, (e) => {
  const message = String(e.detail?.error ?? "");
  if ($("gpv-loading")) failed(message);
  else showNotice(message);
});
// 앱이 문서를 새 문서 · 견본으로 갈아 끼웠다. 앞의 저장이 끝난 뒤에 알린다 — 순서가 바뀌면 그 저장이 옛 문서를 창에 다시 묶는다.
canvas.addEventListener("gpv:replaced", () => {
  boot.document = null;
  documentNo++;
  saving = saving.then(() => invoke("office_app_document_replaced")).catch((e) => console.error("office_app_document_replaced", e));
});
canvas.addEventListener("gpv:pick", async () => {
  try {
    // 이름이 오면 이 창(빈 새 문서)에서 연다. 새 창으로 열렸거나 취소했으면 null 이다.
    const name = await invoke("office_app_pick");
    if (!name) return;
    boot.document = name;
    await sendDocument();
  } catch (e) {
    showNotice(`${text.openFailed} ${reason(e)}`);
  }
});

try {
  const wasm = await import(`/${boot.tool}/app.js`);
  await wasm.default({ module_or_path: fetch(`/${boot.tool}/app.wasm`) });
} catch (e) {
  console.error(e);
  failed(reason(e));
}
