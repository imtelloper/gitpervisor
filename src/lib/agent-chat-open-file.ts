// 채팅 속의 파일 경로를 앱 뷰어로 연다 — 어느 파일인지는 Rust 가 정한다(등록된 프로젝트 안에서만).
import { currentMessages } from "../i18n/ui-language";
import { useUi } from "../stores/ui";
import { parseChatFileRef } from "./agent-chat-file-ref";
import { openDocWindow } from "./floating";
import { errorMessage, ipc } from "./ipc";
import { IS_MAIN_WINDOW } from "../stores/terminals";

export async function openChatFile(termId: string, text: string): Promise<void> {
  const ref = parseChatFileRef(text);
  if (!ref) return;
  const { pushToast } = useUi.getState();
  try {
    const hit = await ipc.agentChatFindFile(termId, ref.path);
    if (!hit) return void pushToast("error", currentMessages().agentChat.fileNotFound(ref.path));
    const ui = useUi.getState();
    // 메인 창의 뷰어는 고른 프로젝트의 것만 보인다. 모아보기에서 열면 뷰어가 모아보기를 닫아 버린다 — 둘 다 새 창으로 연다.
    if (IS_MAIN_WINDOW && !ui.aggregateOpen && ui.selectedProjectId === hit.projectId)
      ui.selectDiff({ mode: "file", path: hit.path, line: ref.line, column: ref.column });
    else openDocWindow(hit.projectId, hit.path, { line: ref.line });
  } catch (e) {
    pushToast("error", errorMessage(e));
  }
}
