// 표시 설정 컨텍스트 — 노드·엣지가 props 를 거치지 않고 읽는다(nexus EditorContext 이식).

import { createContext, useContext } from "react";
import type { ErdViewMode } from "../../../lib/erd-types";

export type EditorDisplay = {
  viewMode: ErdViewMode;
  displayDomain: boolean;
  displayType: boolean;
  displayNull: boolean;
  displayDefault: boolean;
  displayComment: boolean;
  /** 관계선 호버 시 카디널리티/참조 정보 툴팁 표시 여부 */
  showRelationInfo: boolean;
};

const EditorContext = createContext<EditorDisplay>({
  viewMode: "BOTH",
  displayDomain: false,
  displayType: true,
  displayNull: false,
  displayDefault: false,
  displayComment: false,
  showRelationInfo: true,
});

export const EditorProvider = EditorContext.Provider;
export const useEditorDisplay = () => useContext(EditorContext);
