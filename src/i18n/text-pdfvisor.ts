// Pdfvisor — 설치본에 함께 실린 PDF 편집기(오픈소스 PdfCraft(MIT) 기반 · 별도 창).
// 이름 · 문구에 상용 제품 이름을 쓰지 않는다(CLAUDE.md 「라이선스」).

import { defineText } from "./define-text";

const ko = {
  name: "Pdfvisor",
  buttonTitle: "Pdfvisor — PDF 편집 · 페이지 정리 · 양식 · 서명 (별도 창)",
  openFile: "Pdfvisor로 열기",
  launchFailed: (reason: string) => `Pdfvisor 를 열지 못했습니다: ${reason}`,
};

export const pdfvisorText = defineText(ko, {
  en: {
    name: "Pdfvisor",
    buttonTitle: "Pdfvisor — PDF editing · page organizing · forms · signatures (separate window)",
    openFile: "Open in Pdfvisor",
    launchFailed: (reason) => `Couldn't open Pdfvisor: ${reason}`,
  },
});
