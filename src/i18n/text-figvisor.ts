// Figvisor — 설치본에 함께 실린 디자인 편집기(오픈소스 FigCraft(MIT) 기반 · 별도 창).
// 이름 · 문구에 상용 제품 이름을 쓰지 않는다(CLAUDE.md 「라이선스」).

import { defineText } from "./define-text";

const ko = {
  name: "Figvisor",
  buttonTitle: "Figvisor — 화면 설계 · 프로토타입 · 벡터 편집 (별도 창)",
  launchFailed: (reason: string) => `Figvisor 를 열지 못했습니다: ${reason}`,
};

export const figvisorText = defineText(ko, {
  en: {
    name: "Figvisor",
    buttonTitle: "Figvisor — screen design · prototyping · vector editing (separate window)",
    launchFailed: (reason) => `Couldn't open Figvisor: ${reason}`,
  },
});
