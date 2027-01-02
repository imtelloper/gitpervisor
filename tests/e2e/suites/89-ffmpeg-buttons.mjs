// FFmpeg 를 받는 단추 둘을 마우스로 누른다 — 설정 › 코드 도구의 [ffmpeg 다운로드]와, FFmpeg 없이 Filmvisor 를 열면 뜨는 알림의 [FFmpeg 받기].
// 둘째는 켜 둔 그 Filmvisor 가 방금 받은 것으로 방송용 영상(MPEG-TS)을 여는 데까지 본다.
//
// **네트워크가 필요하다.** `E2E_NET=1` 이 아니면 skip 한다(47 · 65 와 같은 문). Linux · macOS 는 platform-probe.yml 이 webkit.mjs 로 돌린다.
// 받은 도구의 폴더는 dev 앱과 같이 쓴다 — 이미 받아 둔 기계에서는 건너뛰고, 여기서 받은 것만 지운다.
// Filmvisor 는 GPV_FILMVISOR_EXE 가 `--control $GPV_FILMVISOR_CONTROL_PORT` 를 붙여 띄우는 껍데기일 때만 본다(토큰은 FILMCRAFT_CONTROL_TOKEN).
import { execFileSync } from "node:child_process";
import { copyFileSync, existsSync, mkdtempSync, rmSync } from "node:fs";
import { createConnection } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";

export const name = "FFmpeg 받기 단추 (설정 · Filmvisor 를 열 때의 알림 · 켜 둔 Filmvisor 가 바로 쓴다)";

const J = JSON.stringify;
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const until = async (fn, seconds, ms = 200) => {
  for (const end = Date.now() + seconds * 1000; ; await sleep(ms)) {
    const v = await fn();
    if (v || Date.now() > end) return v;
  }
};

/** 켜 둔 Filmvisor 의 자동화 통로에 요청 하나. 그래픽을 못 쓰면 앱이 자신을 다시 띄우므로 요청마다 새로 붙는다. */
const filmvisor = (method, params = {}) =>
  new Promise((done, fail) => {
    const socket = createConnection({ host: "127.0.0.1", port: Number(process.env.GPV_FILMVISOR_CONTROL_PORT) });
    const send = (id, method, params) => socket.write(`${J({ id, method, params })}\n`);
    let text = "";
    socket.setTimeout(60_000, () => socket.destroy(new Error(`${method}: 60초 동안 답이 없다`)));
    socket.on("connect", () => send(1, "auth", { token: process.env.FILMCRAFT_CONTROL_TOKEN }));
    socket.on("error", fail).on("close", () => fail(new Error(`${method}: 연결이 닫혔다`)));
    socket.setEncoding("utf8").on("data", (d) => {
      const lines = (text += d).split("\n");
      text = lines.pop();
      for (const reply of lines.filter(Boolean).map((l) => JSON.parse(l))) {
        if (!reply.ok) fail(new Error(`${method}: ${J(reply.error ?? reply)}`));
        else if (reply.id === 1) send(2, method, params);
        else done(reply.result);
        if (!reply.ok || reply.id === 2) socket.destroy();
      }
    });
  });
const film = (command, params = {}) => filmvisor("engine.execute", { command, params });

export async function run({ cdp, report: r }) {
  if (process.env.E2E_NET !== "1") return r.skip("FFmpeg 받기 단추", "E2E_NET=1 이 아님 — FFmpeg 를 배포처에서 받는다");
  const status = () => cdp.invoke("video_tool_status");
  const before = await status();
  if (!before.downloadHelps) return r.skip("FFmpeg 받기 단추", "이미 받았거나 설정에 경로를 적어 둔 기계다");

  const button = (text) => `[...document.querySelectorAll("button")].find((b) => b.textContent.trim() === ${J(text)} && b.getBoundingClientRect().width > 0)`;
  const visible = (css) => `[...document.querySelectorAll(${J(css)})].find((b) => b.getBoundingClientRect().width > 0)`;
  /** 드러나 있고 켜진 단추를 누른다. 다른 창이 앞에 있으면 첫 클릭은 창을 앞으로 부르는 데 쓰인다(사람도 그렇다) — 눌릴 때까지 세 번. */
  const click = async (what, find) => {
    for (let tries = 1; tries <= 3; tries += 1) {
      const at = await until(
        () =>
          cdp.eval(`(() => {
            const el = ${find};
            if (!el || el.disabled) return null;
            el.scrollIntoView({ block: "nearest" });
            const b = el.getBoundingClientRect();
            const [x, y] = [b.left + b.width / 2, b.top + b.height / 2];
            if (!el.contains(document.elementFromPoint(x, y))) return null;
            window.__pressed = null;
            el.addEventListener("click", (e) => (window.__pressed = e.isTrusted), { once: true, capture: true });
            return { x, y };
          })()`),
        20,
      );
      if (!at) throw new Error(`${what}: 누를 수 있게 드러나지 않는다`);
      await cdp._send("Input.dispatchMouseEvent", { type: "mouseMoved", ...at, button: "none" });
      await cdp._send("Input.dispatchMouseEvent", { type: "mousePressed", ...at, button: "left", buttons: 1, clickCount: 1 });
      await cdp._send("Input.dispatchMouseEvent", { type: "mouseReleased", ...at, button: "left", clickCount: 1 });
      if (await until(() => cdp.eval("window.__pressed"), 2)) return r.info(`${what}: ${tries}번째 클릭에 눌렸다 (${Math.round(at.x)}, ${Math.round(at.y)})`);
    }
    throw new Error(`${what}: 세 번 눌러도 닿지 않았다`);
  };
  /** 끝났다는 말이 나올 때까지 화면의 글을 모은다. */
  const watch = async (read, done) => {
    const seen = [];
    await until(async () => {
      const now = await cdp.eval(read);
      if (now && now !== seen.at(-1)) seen.push(now);
      return done.test(now ?? "");
    }, 600, 50);
    return seen;
  };
  const brief = (seen) => (seen.length > 6 ? [...seen.slice(0, 3), "…", ...seen.slice(-3)] : seen).join(" → ");
  const percents = (seen) => new Set(seen.map((s) => /(\d+)%/.exec(s)?.[1]).filter(Boolean)).size;

  const work = mkdtempSync(join(tmpdir(), "gpv-e2e-ffmpeg-"));
  let received = null;
  try {
    // ── 설정 › 코드 도구 ──
    await click("설정", visible('button[aria-label="설정"]'));
    await click("코드 도구", button("코드 도구"));
    const row = `document.querySelector('[data-setting-key="ffmpegDownload"]')`;
    const line = `${row}?.querySelector("button + span")?.textContent`;
    const asked = await until(() => cdp.eval(line), 20);
    r.check("설정: 받기 전 상태를 보여 준다", before.found ? asked.includes(before.version) : asked.startsWith("미발견 — 약"), asked);
    await click("ffmpeg 다운로드", button("ffmpeg 다운로드"));
    const said = await watch(line, /^(설치 완료|⚠)/);
    const after = await status();
    received = /^(.*[\\/]tools[\\/]ffmpeg-[^\\/]+)[\\/]/.exec(after.path ?? "")?.[1] ?? null;
    r.check("설정: 진행률이 흐르고 설치 완료가 뜬다", percents(said) > 1 && said.at(-1).startsWith("설치 완료 ✓ ("), brief(said));
    r.check("설정: 앱이 받은 것을 쓴다", after.found && after.source === "managed" && after.probeFound && !after.downloadHelps, J(after));
    const version = execFileSync(after.path, ["-version"], { encoding: "utf8" }).split("\n")[0];
    r.check("받은 FFmpeg 가 돈다", version.startsWith("ffmpeg version"), version);
    r.check("설정: 더 받을 것이 없으면 단추가 꺼진다", await until(() => cdp.eval(`${button("ffmpeg 다운로드")}?.disabled`), 10));

    // ── Filmvisor 를 열 때의 알림 ──
    if (!process.env.GPV_FILMVISOR_CONTROL_PORT) return r.skip("Filmvisor 의 알림", "GPV_FILMVISOR_CONTROL_PORT 없음");
    const [early, late] = ["early.ts", "late.ts"].map((file) => join(work, file));
    execFileSync(after.path, ["-v", "error", "-f", "lavfi", "-i", "testsrc=size=640x360:rate=25", "-t", "1", "-c:v", "mpeg2video", "-q:v", "2", early]);
    copyFileSync(early, late);
    rmSync(received, { recursive: true, force: true });
    await cdp.eval("setTimeout(() => location.reload(), 100), window.__gpv = null, 1");
    await until(() => cdp.eval(`!!(window.__gpv?.term && ${visible('button[aria-label="설정"]')})`).catch(() => false), 120, 1000);
    const none = await status();
    if (none.found) return r.skip("Filmvisor 의 알림", `컴퓨터에 깔린 FFmpeg 가 있어 권하지 않는다: ${none.path}`);

    await click("기능 모음", visible('[data-gpv="titlebar-launcher"]'));
    await click("Filmvisor", visible('[data-gpv="filmvisor-tool-button"]'));
    const offer = await until(() => cdp.eval(`${button("FFmpeg 받기")}?.parentElement.textContent`), 20);
    r.check("Filmvisor 를 열면 FFmpeg 를 받으라고 권한다", offer?.startsWith("FFmpeg가 없어"), offer);
    const open = await until(() => filmvisor("ui.inspect").then(() => true, () => false), 180, 1000);
    if (!r.check("기능 모음의 단추로 Filmvisor 가 떴다", open)) return;
    const opens = async (path) => {
      const answer = await film("file.import", { paths: [path] }).then(J, (e) => e.message);
      return { opened: J(await film("project.items")).includes(path.slice(work.length + 1)), answer };
    };
    const refused = await opens(early);
    r.check("받기 전: Filmvisor 가 MPEG-TS 를 열지 못한다", !refused.opened, refused.answer);

    await cdp.invoke("plugin:window|set_focus", { label: "main" });
    await click("FFmpeg 받기", button("FFmpeg 받기"));
    const toasts = `[...document.querySelectorAll("div.shadow-lg > span.select-text")].map((s) => s.textContent).filter((s) => /FFmpeg|다운로드|받는 중|압축/.test(s)).join(" | ")`;
    const told = await watch(toasts, /FFmpeg를 받(았습니다|지 못했습니다)|발견 실패/);
    r.check("알림: 진행률이 흐르고 받았다고 알린다", percents(told) > 1 && told.at(-1).includes("FFmpeg를 받았습니다"), brief(told));
    let used;
    await until(async () => (used = await opens(late)).opened, 30, 2000);
    r.check("받은 뒤: 켜 둔 그 Filmvisor 가 MPEG-TS 를 연다", used.opened, used.answer);
    await filmvisor("app.quit").catch((e) => r.info(`Filmvisor 끝내기: ${e.message}`));
  } finally {
    rmSync(work, { recursive: true, force: true });
    if (received && existsSync(received)) rmSync(received, { recursive: true, force: true });
  }
}
