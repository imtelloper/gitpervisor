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
