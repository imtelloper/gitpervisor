// 오피스 도구(Sheetvisor · Wordvisor · Deckvisor) — 설치본에 함께 실린 편집기 창(오픈소스 GridCraft · WordCraft · DeckCraft(MIT) 기반).
// 이름 · 문구에 상용 제품 이름을 쓰지 않는다(CLAUDE.md 「라이선스」).

import { defineText } from "./define-text";

const ko = {
  names: { sheetvisor: "Sheetvisor", wordvisor: "Wordvisor", deckvisor: "Deckvisor" },
  buttonTitles: {
    sheetvisor: "Sheetvisor — 스프레드시트 · 수식 · 차트 (별도 창)",
    wordvisor: "Wordvisor — 문서 작성 · 편집 (별도 창)",
    deckvisor: "Deckvisor — 발표 자료 만들기 · 슬라이드 쇼 (별도 창)",
  },
  openIn: (tool: string) => `${tool} 로 열기`,
  openFailed: (tool: string, reason: string) => `${tool} 를 열지 못했습니다: ${reason}`,
  closeUnsavedTitle: "저장하지 않은 문서가 있습니다",
  closeUnsaved: (names: string) => `저장하지 않은 변경이 사라집니다: ${names}.`,
  updateBlocked: (names: string) => `저장하지 않은 문서가 있어 업데이트를 시작하지 않았습니다. 저장하거나 닫은 뒤 다시 누르세요: ${names}`,
};

export const officeAppText = defineText(ko, {
  en: {
    names: { sheetvisor: "Sheetvisor", wordvisor: "Wordvisor", deckvisor: "Deckvisor" },
    buttonTitles: {
      sheetvisor: "Sheetvisor — spreadsheets · formulas · charts (separate window)",
      wordvisor: "Wordvisor — write and edit documents (separate window)",
      deckvisor: "Deckvisor — build slides · slide shows (separate window)",
    },
    openIn: (tool) => `Open in ${tool}`,
    openFailed: (tool, reason) => `Couldn't open ${tool}: ${reason}`,
    closeUnsavedTitle: "You have unsaved documents",
    closeUnsaved: (names) => `Unsaved changes will be lost: ${names}.`,
    updateBlocked: (names) => `The update didn't start because of unsaved documents. Save or close them, then try again: ${names}`,
  },
});
