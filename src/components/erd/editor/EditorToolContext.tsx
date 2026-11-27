// 현재 도구·관계 프리셋 컨텍스트 — 왼쪽 도구줄이 읽고 쓴다(nexus EditorToolContext 이식).

import { createContext, useContext } from "react";

export type ToolMode = "select" | "marquee" | "pan" | "addTable" | "addMemo" | "relation";

export type EditorToolState = {
  tool: ToolMode;
  setTool: (tool: ToolMode) => void;
  activePresetId: string;
  setActivePresetId: (presetId: string) => void;
};

const EditorToolContext = createContext<EditorToolState>({
  tool: "select",
  setTool: () => {},
  activePresetId: "",
  setActivePresetId: () => {},
});

export const EditorToolProvider = EditorToolContext.Provider;
export const useEditorTool = () => useContext(EditorToolContext);
