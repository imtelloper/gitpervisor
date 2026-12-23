// Filmvisor — 설치본에 함께 실린 영상 편집기(오픈소스 FilmCraft(MIT) 기반 · 별도 창).
// 이름 · 문구에 상용 제품 이름을 쓰지 않는다(CLAUDE.md 「라이선스」).

import { defineText } from "./define-text";

const ko = {
  name: "Filmvisor",
  buttonTitle: "Filmvisor — 영상 편집 · 색 보정 · 오디오 · 자막 (별도 창)",
  launchFailed: (reason: string) => `Filmvisor 를 열지 못했습니다: ${reason}`,
};

export const filmvisorText = defineText(ko, {
  en: {
    name: "Filmvisor",
    buttonTitle: "Filmvisor — video editing · color · audio · captions (separate window)",
    launchFailed: (reason) => `Couldn't open Filmvisor: ${reason}`,
  },
});
