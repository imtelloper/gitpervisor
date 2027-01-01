// Filmvisor — 설치본에 함께 실린 영상 편집기(오픈소스 FilmCraft(MIT) 기반 · 별도 창).
// 이름 · 문구에 상용 제품 이름을 쓰지 않는다(CLAUDE.md 「라이선스」).

import { defineText } from "./define-text";

const ko = {
  name: "Filmvisor",
  buttonTitle: "Filmvisor — 영상 편집 · 색 보정 · 오디오 · 자막 (별도 창)",
  launchFailed: (reason: string) => `Filmvisor 를 열지 못했습니다: ${reason}`,
  ffmpegOffer: "FFmpeg가 없어 캠코더 · 방송용 영상과 일부 OpenEXR 이미지를 열지 못하고, 일부 형식으로는 내보낼 수 없습니다.",
  ffmpegGet: "FFmpeg 받기",
  ffmpegReady: "FFmpeg를 받았습니다. 열려 있는 Filmvisor에서 바로 쓸 수 있습니다.",
  ffmpegFailed: (reason: string) => `FFmpeg를 받지 못했습니다: ${reason}`,
};

export const filmvisorText = defineText(ko, {
  en: {
    name: "Filmvisor",
    buttonTitle: "Filmvisor — video editing · color · audio · captions (separate window)",
    launchFailed: (reason) => `Couldn't open Filmvisor: ${reason}`,
    ffmpegOffer: "Without FFmpeg, camcorder and broadcast footage and some OpenEXR images won't open, and some export formats aren't available.",
    ffmpegGet: "Get FFmpeg",
    ffmpegReady: "FFmpeg is ready. You can use it in Filmvisor right away.",
    ffmpegFailed: (reason) => `Couldn't download FFmpeg: ${reason}`,
  },
});
