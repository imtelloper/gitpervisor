// 에이전트 채팅 보기(DOCS/agent-chat-view-design.md) — 터미널 칸을 대화로 보는 덮개.

import type { ChatSendResult } from "../lib/agent-chat-send";
import type { SessionAgent } from "../lib/ipc";
import { defineText } from "./define-text";
import { fmtInt, plural } from "./format-locale";
import { agentName } from "./text-git";

const ko = {
  showChat: "채팅으로 보기",
  showTerminal: "터미널로 보기",
  ambiguous: "같은 폴더에 Codex 가 여럿 떠 있어 어느 대화인지 알 수 없습니다",
  empty: "아직 대화가 없습니다. 아래에 써서 시작하세요.",
  older: "이전 대화 보기",
  olderLoading: "불러오는 중…",
  toBottom: "맨 아래로",
  readFailed: (reason: string) => `대화 기록을 읽지 못했습니다 — ${reason}`,
  conversation: (agent: SessionAgent) => `${agentName(agent)} 대화`,
  tools: (n: number) => `도구 ${fmtInt(n)}개`,
  toolsEdited: (n: number) => `파일 ${fmtInt(n)}개 수정`,
  toolsFailed: (n: number) => `${fmtInt(n)}개 실패`,
  toolFailed: "실패",
  toolRunning: "실행 중",
  toolNoOutput: "출력이 없습니다",
  working: "작업 중",
  noticeCompacted: "여기서 대화를 요약해 줄였습니다",
  noticeInterrupted: "여기서 멈췄습니다",
  noticeApiError: "API 오류",
  placeholder: (agent: SessionAgent) => `${agentName(agent)}에게 보낼 말 (Shift+Enter 줄바꿈)`,
  send: "보내기 (Enter)",
  stop: "중지 (Esc)",
  revealTerminal: "아래에 터미널 보기",
  hideTerminal: "아래 터미널 접기",
  waiting: "답을 기다리고 있습니다. 아래 터미널에서 골라 주세요.",
  questionTitle: "답을 기다리는 질문",
  questionAnswering: "답을 전하는 중",
  questionMany: "여러 개 고를 수 있습니다",
  questionOther: "직접 쓰기",
  questionSubmit: "답하기",
  questionSkipped: "답하지 않고 넘어갔습니다",
  answerFirst: "위 질문에 먼저 답해 주세요. 쓴 글은 남아 있습니다.",
  answerStopped: "터미널의 질문 창이 예상과 달라 고르기를 멈췄습니다. 아래 터미널에서 마저 답해 주세요.",
  editCut: "길어서 앞부분만 보입니다",
  fileNotFound: (path: string) => `등록된 프로젝트에서 파일을 찾지 못했습니다 — ${path}`,
  myPrompts: "내가 한 말",
  completeCommands: "명령",
  completeFiles: "파일",
  completeLoading: "불러오는 중…",
  // 프로그램에 든 명령 가운데 채팅에서 쓸 만한 것(2026-12-29 실화면 목록에서). 더해진 스킬 · 명령은 agent_chat_commands 가 준다.
  claudeCommands: {
    clear: "대화를 비우고 새로 시작",
    compact: "대화를 요약해 줄이기",
    model: "모델 바꾸기",
    effort: "생각하는 정도 바꾸기",
    fast: "빠른 모드 켜고 끄기",
    plan: "계획 모드 켜기 · 계획 보기",
    resume: "지난 대화 이어 가기",
    rewind: "코드나 대화를 앞으로 되돌리기",
    branch: "지금 대화에서 갈라져 나가기",
    rename: "대화 이름 바꾸기",
    context: "무엇이 문맥을 차지하는지 보기",
    usage: "사용량과 비용 보기",
    status: "버전 · 계정 · 연결 상태 보기",
    diff: "커밋하지 않은 변경 보기",
    copy: "마지막 답 복사",
    export: "대화를 파일로 내보내기",
    recap: "지금까지의 일을 한 줄로 요약",
    btw: "하던 일을 멈추지 않고 곁다리 질문",
    goal: "멈추기 전에 확인할 목표 정하기",
    tasks: "뒤에서 도는 일 보기",
    memory: "CLAUDE.md · 메모리 고치기",
    permissions: "도구 허용 규칙 관리",
    mcp: "MCP 서버 관리",
    "add-dir": "작업 폴더 더하기",
    skills: "쓸 수 있는 스킬 보기",
    config: "설정 열기",
    help: "도움말",
    exit: "끝내기",
  } as Record<string, string>,
  codexCommands: {
    new: "새 대화 시작",
    compact: "대화를 요약해 줄이기",
    model: "모델과 생각하는 정도 바꾸기",
    fast: "빠른 모드",
    plan: "계획 모드로 바꾸기",
    resume: "지난 대화 이어 가기",
    fork: "지금 대화에서 갈라져 나가기",
    review: "지금 변경을 살펴 문제 찾기",
    diff: "변경 내용 보기",
    status: "설정과 토큰 사용량 보기",
    usage: "계정 사용량 보기",
    recap: "지금까지의 대화 요약",
    side: "곁다리 대화 열기",
    goal: "길게 도는 일의 목표 정하기",
    init: "AGENTS.md 만들기",
    permissions: "허용 범위 정하기",
    skills: "스킬 쓰기",
    presets: "저장한 프롬프트 쓰기",
    rename: "대화 이름 바꾸기",
    copy: "마지막 답 복사",
    export: "대화를 마크다운으로 내보내기",
    config: "설정 바꾸기",
  } as Record<string, string>,
  sending: "보내는 중",
  queued: "대기 중 · 지금 하던 일을 마치면 읽습니다",
  notLanded: "보냈지만 대화 기록에 아직 나타나지 않았습니다. 아래 터미널을 확인해 주세요.",
  sendFailed: (why: Exclude<ChatSendResult, "sent">): string => {
    switch (why) {
      case "noAgent":
        return "에이전트가 끝났거나 확인되지 않아 보내지 않았습니다.";
      case "waiting":
        return "승인이나 질문이 떠 있어 보내지 않았습니다. 아래 터미널에서 먼저 답해 주세요.";
      case "boxNotEmpty":
        return "터미널 입력칸에 쓰다 만 글이 있거나 입력칸을 찾지 못해 보내지 않았습니다.";
      case "notEchoed":
        return "글이 터미널 입력칸에 들어갔는지 확인하지 못해 Enter 를 누르지 않았습니다. 아래 터미널을 확인해 주세요.";
      case "notSubmitted":
        return "Enter 를 눌렀지만 글이 입력칸에 그대로 있습니다. 아래 터미널을 확인해 주세요.";
      default: {
        const never: never = why;
        return never;
      }
    }
  },
};

export const agentChatText = defineText(ko, {
  en: {
    showChat: "Show as chat",
    showTerminal: "Show terminal",
    ambiguous: "Several Codex sessions run in this folder, so the conversation can't be identified",
    empty: "No messages yet. Type below to start.",
    older: "Show earlier messages",
    olderLoading: "Loading…",
    toBottom: "Jump to latest",
    readFailed: (reason) => `Couldn't read the conversation — ${reason}`,
    conversation: (agent) => `${agentName(agent)} conversation`,
    tools: (n) => `${fmtInt(n)} ${plural(n, "tool call", "tool calls")}`,
    toolsEdited: (n) => `${fmtInt(n)} ${plural(n, "file", "files")} edited`,
    toolsFailed: (n) => `${fmtInt(n)} failed`,
    toolFailed: "failed",
    toolRunning: "running",
    toolNoOutput: "No output",
    working: "Working",
    noticeCompacted: "The conversation was compacted here",
    noticeInterrupted: "Interrupted here",
    noticeApiError: "API error",
    placeholder: (agent) => `Message ${agentName(agent)} (Shift+Enter for a new line)`,
    send: "Send (Enter)",
    stop: "Stop (Esc)",
    revealTerminal: "Show terminal below",
    hideTerminal: "Hide terminal below",
    waiting: "Waiting for your answer. Choose in the terminal below.",
    questionTitle: "Question waiting for your answer",
    questionAnswering: "Sending your answer",
    questionMany: "Choose one or more",
    questionOther: "Write your own",
    questionSubmit: "Answer",
    questionSkipped: "Skipped without an answer",
    answerFirst: "Answer the question above first. Your text is kept.",
    answerStopped: "The question in the terminal didn't look as expected, so choosing stopped. Finish answering in the terminal below.",
    editCut: "Long change — only the first part is shown",
    fileNotFound: (path) => `File not found in your registered projects — ${path}`,
    myPrompts: "My messages",
    completeCommands: "Commands",
    completeFiles: "Files",
    completeLoading: "Loading…",
    claudeCommands: {
      clear: "Start over with an empty conversation",
      compact: "Summarize the conversation to free space",
      model: "Switch model",
      effort: "Change how hard it thinks",
      fast: "Toggle fast mode",
      plan: "Turn on plan mode or view the plan",
      resume: "Continue an earlier conversation",
      rewind: "Go back to earlier code or conversation",
      branch: "Branch off from this conversation",
      rename: "Rename the conversation",
      context: "See what fills the context",
      usage: "See usage and cost",
      status: "See version, account and connections",
      diff: "See uncommitted changes",
      copy: "Copy the last reply",
      export: "Export the conversation to a file",
      recap: "Summarize the session in one line",
      btw: "Ask a side question without stopping the work",
      goal: "Set a goal to check before stopping",
      tasks: "See background work",
      memory: "Edit CLAUDE.md and memory",
      permissions: "Manage tool permission rules",
      mcp: "Manage MCP servers",
      "add-dir": "Add a working folder",
      skills: "See available skills",
      config: "Open settings",
      help: "Help",
      exit: "Exit",
    },
    codexCommands: {
      new: "Start a new conversation",
      compact: "Summarize the conversation to free space",
      model: "Switch model and thinking level",
      fast: "Fast mode",
      plan: "Switch to plan mode",
      resume: "Continue an earlier conversation",
      fork: "Branch off from this conversation",
      review: "Review current changes for problems",
      diff: "See changes",
      status: "See settings and token usage",
      usage: "See account usage",
      recap: "Summarize the conversation so far",
      side: "Open a side conversation",
      goal: "Set a goal for long-running work",
      init: "Create AGENTS.md",
      permissions: "Choose what it may do",
      skills: "Use skills",
      presets: "Use saved prompts",
      rename: "Rename the conversation",
      copy: "Copy the last reply",
      export: "Export the conversation as markdown",
      config: "Change settings",
    },
    sending: "Sending",
    queued: "Queued · read after the current work",
    notLanded: "Sent, but it hasn't appeared in the conversation yet. Check the terminal below.",
    sendFailed: (why) => {
      switch (why) {
        case "noAgent":
          return "Not sent: the agent has exited or couldn't be confirmed.";
        case "waiting":
          return "Not sent: an approval or question is open. Answer it in the terminal below first.";
        case "boxNotEmpty":
          return "Not sent: the terminal input has unsent text, or the input couldn't be found.";
        case "notEchoed":
          return "Enter wasn't pressed because the text couldn't be confirmed in the terminal input. Check the terminal below.";
        case "notSubmitted":
          return "Enter was pressed, but the text is still in the input. Check the terminal below.";
        default: {
          const never: never = why;
          return never;
        }
      }
    },
  },
});
