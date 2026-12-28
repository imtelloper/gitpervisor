// Filmvisor 는 캠코더 · 방송용 영상을 사용자의 FFmpeg 로 연다. 편집기는 FFmpeg 를 받지 않으므로(받는 일은 이 앱 몫) 없으면 띄울 때 권한다.
import { currentMessages } from "../i18n/ui-language";
import { useUi } from "../stores/ui";
import { errorMessage, ipc } from "./ipc";

let offered = false;

/** 앱을 켠 동안 한 번만 권한다. Filmvisor 창이 앞에 뜨므로 알림은 사용자가 닫을 때까지 남긴다. */
export async function offerFfmpegForFilmvisor(): Promise<void> {
  if (offered) return;
  offered = true;
  const tool = await ipc.videoToolStatus().catch((e: unknown) => {
    // 못 물어봤으면 권하지 않을 뿐이다 — Filmvisor 는 이미 떴고, 그런 파일을 만나면 스스로 안내한다.
    console.warn("FFmpeg 상태를 읽지 못했다", errorMessage(e));
    return null;
  });
  if (!tool || tool.found || !tool.managedSupported) return;
  const t = currentMessages().filmvisor;
  useUi.getState().pushToast("info", t.ffmpegOffer, { label: t.ffmpegGet, run: () => void download() }, { durationMs: null });
}

async function download(): Promise<void> {
  const { filmvisor: t, settings } = currentMessages();
  const { pushToast, updateToast, dismissToast } = useUi.getState();
  const toastId = pushToast("info", settings.dialog.downloadPreparing, undefined, { durationMs: null });
  try {
    const res = await ipc.videoToolEnsure((p) => {
      if (p.phase === "download") updateToast(toastId, settings.dialog.phaseDownloading(p.percent));
      else if (p.phase === "extract") updateToast(toastId, settings.dialog.phaseExtracting);
    });
    if (res.found) pushToast("success", t.ffmpegReady, undefined, { durationMs: null });
    else pushToast("error", settings.dialog.ffmpegStillMissing);
  } catch (e) {
    pushToast("error", t.ffmpegFailed(errorMessage(e)));
  } finally {
    dismissToast(toastId);
  }
}
