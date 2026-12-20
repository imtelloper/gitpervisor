// 원격 뷰어 창의 접속 한 번의 화면 상태(DOCS/remote-desktop-design.md §9.3·§11.1) — Channel 로 온 메시지를
// 화면 상태로 접는 순수 함수들. DOM·IPC 를 모른다.
import type {
  RemoteConnectionPath,
  RemoteDisplay,
  RemoteHostNotice,
  RemoteHostNoticeKind,
  RemoteOs,
  RemotePermission,
  RemoteViewerDisconnectReason,
  ViewerNetToGuiMessage,
} from "./ipc";
import type { RemoteScreenGiveUp } from "./screen-codec-client";

/**
 * 끊긴 사유 — Rust 가 알려 준 것(`RemoteViewerDisconnectReason`)에 이 창이 스스로 끊은 사유를 더한 것.
 * 스스로 끊는 경우는 Rust 가 모른다(디코더는 이 창에만 있다).
 */
export type RemoteViewerEndReason =
  | RemoteViewerDisconnectReason
  /** 이 PC 의 WebView 가 H.264 를 못 푼다 — `detail` 은 브라우저가 준 사유(영문). */
  | { kind: "decoderUnsupported"; detail: string }
  /** 디코더 오류가 새 캡쳐 run 으로도 거듭 되풀이됐다. `screen` = 화면 코덱 사다리의 끝(요약 · 적재 실패) — H.264 실행의 실패면 없다. */
  | { kind: "decoderFailed"; screen?: RemoteScreenGiveUp }
  /** 호스트가 PIN 을 요구한다(무인 접속) — 이 버전에는 PIN 입력이 없다. */
  | { kind: "pinUnsupported" }
  /** `remote_viewer_connect` 자체가 실패했다 — `message` 는 Rust 가 준 문구. */
  | { kind: "commandFailed"; message: string };

export type RemoteViewerLinkView =
  | { phase: "connecting" }
  | { phase: "awaitingApproval" }
  | {
      phase: "connected";
      /** 원격 PC 의 와이어 minor(v0.29.0 이하는 0) — 그 판이 아는 기능만 내놓는다(`remoteScreenProfilesOffered`). */
      minor: number;
      permission: RemotePermission;
      hostOs: RemoteOs;
      displays: RemoteDisplay[];
      files: boolean;
      /** 승인 창 없이 선 세션 — 망 단절 뒤 스스로 다시 접속하는 근거(`remote-viewer-reconnect.ts`). */
      autoApproved: boolean;
      /** 원격 PC 를 잠글 수 있는 제어 세션 — [잠그기] · "끝나면 잠그기"를 그린다(원격 도입 설계서 §8-K). */
      canLock: boolean;
      /** 원격 PC 의 로그온 화면 세션(HelloAck 의 `logonScreen`) — 파일 · 클립보드가 없는 세션이라 그 UI 를 숨긴다(remote-logon-screen §4.5 (1) 4). */
      logonScreen: boolean;
    }
  /** `logonScreen` = 끊긴 세션이 로그온 화면 세션이었다 — 다시 접속해도 승인 창이 없다(허용 기기 · 바로 접속만 받는다). */
  | { phase: "disconnected"; reason: RemoteViewerEndReason; logonScreen: boolean };

export interface RemoteViewerSessionView {
  link: RemoteViewerLinkView;
  path: { path: RemoteConnectionPath; rttMs: number } | null;
  /** 뷰어 net 이 Ping 으로 잰 링크 상태 — 원격 PC 가 Pong 을 안 보내면(옛 앱) 끝까지 null 이다. */
  linkHealth: { rttMs: number | null; unstable: boolean } | null;
  /** 지금 캡쳐 run 의 품질(VideoHeader) — 첫 머리 전에는 null. `boost` 는 이 필드 전의 원격 PC 가 싣지 않는다(false). */
  quality: { rung: number; boost: boolean; fps: number } | null;
  /** 원격 PC 가 내려간 인코더 이름(`encoderFallback` 알림의 detail) — 내려간 적이 없으면 null. 알림을 닫아도 남는다. */
  encoderFallback: string | null;
  /** 종류마다 가장 최근 것 하나. */
  notices: RemoteHostNotice[];
  /** 지금 캡쳐 run 이 보여 주는 디스플레이 — 첫 VideoHeader 전에는 null. */
  displayId: number | null;
  /** 원격 PC 가 세션 도중 보기 전용으로 낮췄다는 알림 줄 — 닫으면 false(권한은 그대로 보기다). */
  loweredToViewNotice: boolean;
  /** "끝나면 잠그기" — 접속 한 번짜리(기본 끔, 저장하지 않는다). 다시 접속하면 새 상태로 꺼진 채 시작한다 — 원격 PC 도 새 세션은 꺼져 있다. */
  lockOnEnd: boolean;
}

export const REMOTE_VIEWER_SESSION_START: RemoteViewerSessionView = {
  link: { phase: "connecting" },
  path: null,
  linkHealth: null,
  quality: null,
  encoderFallback: null,
  notices: [],
  displayId: null,
  loweredToViewNotice: false,
  lockOnEnd: false,
};

/** 호스트의 "입력이 닿는가" 상태 하나를 나타내는 종류들 — 새것이 오면 옛것은 이미 지난 상태다. */
const REMOTE_CONTROL_REACH_NOTICE_KINDS: readonly RemoteHostNoticeKind[] = ["elevatedWindow", "secureDesktop", "controlRestored"];

/** 호스트가 아직 화면을 보내지 못하는 까닭을 말하는 종류들 — 영상이 오면 내린다. "넘겨받는 중"은 사용자 데스크톱이 Winlogon 으로
 * 되돌아가면 끝을 알리는 알림 없이 캡쳐만 다시 선다(remote-logon-screen §4.2). */
const REMOTE_NO_PICTURE_NOTICE_KINDS: readonly RemoteHostNoticeKind[] = ["needsLocalConsent", "noDisplay", "handingOver"];

function remoteEncoderFallbackOf(notices: readonly RemoteHostNotice[], before: string | null): string | null {
  let encoder = before;
  for (const notice of notices) if (notice.kind === "encoderFallback" && notice.detail) encoder = notice.detail;
  return encoder;
}

function upsertRemoteHostNotice(notices: RemoteHostNotice[], notice: RemoteHostNotice): RemoteHostNotice[] {
  if (REMOTE_CONTROL_REACH_NOTICE_KINDS.includes(notice.kind)) {
    const others = notices.filter((n) => !REMOTE_CONTROL_REACH_NOTICE_KINDS.includes(n.kind));
    // "풀렸다"는 표시를 내리는 신호일 뿐이다 — 그 자체를 띄우면 사용자가 닫아야 할 줄이 하나 더 생긴다.
    return notice.kind === "controlRestored" ? others : [...others, notice];
  }
  return [...notices.filter((n) => n.kind !== notice.kind), notice];
}

/**
 * 툴바 [파일] 버튼의 상태(DOCS/remote-file-transfer-design.md §4-3) — 연결 전 · 끊긴 뒤 · 로그온 화면 세션에는 버튼이 없다(null). 보기 전용 세션에는 파일이
 * 없고, 제어 세션인데 호스트가 파일을 싣지 않았으면 원격 PC 의 앱이 지원하지 않는 것이다.
 */
export type RemoteViewerFilesAvailability = "ready" | "viewOnly" | "unsupported";

export function remoteViewerFilesAvailability(link: RemoteViewerLinkView): RemoteViewerFilesAvailability | null {
  if (link.phase !== "connected" || link.logonScreen) return null;
  if (link.permission !== "control") return "viewOnly";
  return link.files ? "ready" : "unsupported";
}

/**
 * 툴바 [끊기]가 있는가 — 끝난 접속에만 없다. 자동 재접속(인계 재접속 포함)을 기다리는 동안은 끊긴 상태여도 남긴다: 시도 사이마다
 * 버튼이 사라졌다 다시 생겨, 인계 공백에 누르려던 순간 버튼이 없었다(0.95.14 VM 실기). 그때 누르면 재접속을 멈춘다.
 */
export function remoteViewerDisconnectShown(link: RemoteViewerLinkView, reconnectPending: boolean): boolean {
  return link.phase !== "disconnected" || reconnectPending;
}

/** 툴바 해상도 메뉴(원격 도입 설계서 §8-N) — 지금 보는 모니터 하나의 것. `current` 는 지금 해상도의 `"<폭>x<높이>"`(메뉴 값과 같은 꼴). */
export interface RemoteViewerDisplayModeChoice {
  displayId: number;
  modes: { value: string; width: number; height: number }[];
  current: string;
}

export function remoteDisplayModeValue(width: number, height: number): string {
  return `${width}x${height}`;
}

/** 제어 세션이고, 지금 보는 모니터에 고를 해상도가 둘 이상일 때만 메뉴가 있다(보기 전용 · 옛 호스트 · 못 바꾸는 모니터는 null). */
export function remoteViewerDisplayModeChoice(link: RemoteViewerLinkView, displayId: number | null): RemoteViewerDisplayModeChoice | null {
  if (link.phase !== "connected" || link.permission !== "control") return null;
  // 모니터 메뉴와 같은 고르기 — 첫 VideoHeader 전에는 주 모니터
  const display = link.displays.find((d) => d.id === displayId) ?? link.displays.find((d) => d.primary) ?? link.displays[0];
  const modes = display?.modes ?? [];
  if (!display || modes.length < 2) return null;
  return {
    displayId: display.id,
    modes: modes.map((mode) => ({ value: remoteDisplayModeValue(mode.width, mode.height), width: mode.width, height: mode.height })),
    current: remoteDisplayModeValue(display.width, display.height),
  };
}

export function endRemoteViewerSession(
  view: RemoteViewerSessionView,
  reason: RemoteViewerEndReason,
): RemoteViewerSessionView {
  // 먼저 정해진 사유가 이긴다 — 이 창이 스스로 끊으면 Rust 가 뒤이어 "stopped" 를 보내는데, 그것이 진짜 사유를 덮으면 안 된다.
  if (view.link.phase === "disconnected") return view;
  const logonScreen = view.link.phase === "connected" && view.link.logonScreen;
  return { ...view, link: { phase: "disconnected", reason, logonScreen }, path: null, linkHealth: null };
}

export function dismissRemoteHostNotice(
  view: RemoteViewerSessionView,
  kind: RemoteHostNoticeKind,
): RemoteViewerSessionView {
  return { ...view, notices: view.notices.filter((n) => n.kind !== kind) };
}

export function applyRemoteViewerLinkMessage(
  view: RemoteViewerSessionView,
  message: ViewerNetToGuiMessage,
): RemoteViewerSessionView {
  // 끊긴 뒤에 온 것은 그 접속의 늦은 메시지다(다시 접속은 새 Channel · 새 상태로 시작한다).
  if (view.link.phase === "disconnected") return view;
  switch (message.type) {
    case "State": {
      const state = message.state;
      switch (state.phase) {
        case "connecting":
          return { ...view, link: { phase: "connecting" } };
        case "awaitingApproval":
          return { ...view, link: { phase: "awaitingApproval" } };
        case "pinRequired":
          return endRemoteViewerSession(view, { kind: "pinUnsupported" });
        case "connected":
          return {
            ...view,
            link: {
              phase: "connected",
              minor: state.minor,
              permission: state.permission,
              hostOs: state.hostOs,
              displays: state.displays,
              // 이 필드 전의 뷰어 net(옛 앱) 은 싣지 않는다 — 없으면 파일이 안 되는 세션이다
              files: state.files === true,
              // 옛 호스트 · 옛 뷰어 net 은 싣지 않는다 — 없으면 자동 재접속 없음(지금 동작)
              autoApproved: state.autoApproved === true,
              // 옛 호스트 · 잠글 길이 없는 원격 PC · 보기 전용 세션은 false(뷰어 net 이 이미 걸렀다) — 버튼을 그리지 않는다
              canLock: state.canLock === true,
              logonScreen: state.notices.some((n) => n.kind === "logonScreen"),
            },
            notices: state.notices.reduce(upsertRemoteHostNotice, view.notices),
            encoderFallback: remoteEncoderFallbackOf(state.notices, view.encoderFallback),
          };
        case "disconnected":
          return endRemoteViewerSession(view, state.reason);
        default:
          // 컴파일 때는 빠진 갈래를 잡고, 실행 때 모르는 값이 오면 화면 상태를 그대로 둔다.
          void (state satisfies never);
          return view;
      }
    }
    case "Path":
      return { ...view, path: { path: message.path, rttMs: message.rttMs } };
    case "LinkHealth":
      return { ...view, linkHealth: { rttMs: message.rttMs, unstable: message.unstable } };
    case "VideoHeader":
      // 화면이 왔다 — "아직 화면이 없다"는 알림은 지난 상태다. 남겨 두면 보이는 화면 위에 틀린 줄이 걸린다(동의 창을 누른 뒤의 Linux Wayland 호스트).
      return {
        ...view,
        displayId: message.displayId,
        quality: { rung: message.rung, boost: message.boost === true, fps: message.fps },
        notices: view.notices.filter((n) => !REMOTE_NO_PICTURE_NOTICE_KINDS.includes(n.kind)),
      };
    case "Displays":
      // 호스트의 모니터 구성이 바뀌었다(§11.3). 보던 화면의 새 번호도 같이 오면 바로 맞춘다 — 일시정지 중에는 새 VideoHeader 가
      // 오지 않아 툴바의 선택이 사라진(또는 자리가 바뀐) 번호를 가리킨 채 남는다. 영상을 아직 못 받았으면(null) 그대로 둔다 —
      // null 은 "영상 기다리는 중" 표시의 근거다.
      if (view.link.phase !== "connected") return view;
      return {
        ...view,
        link: { ...view.link, displays: message.displays },
        displayId: view.displayId === null ? null : (message.captureDisplayId ?? view.displayId),
      };
    case "Notice": {
      const notice = { kind: message.kind, detail: message.detail };
      return {
        ...view,
        notices: upsertRemoteHostNotice(view.notices, notice),
        encoderFallback: remoteEncoderFallbackOf([notice], view.encoderFallback),
      };
    }
    case "PermissionChanged":
      // 낮추는 것만 받는다(올리는 길은 없다). 파일 버튼이 꺼지고 입력 수집이 풀린다 — 막는 것은 호스트 · 뷰어 net 이 이미 했다.
      // 자동 재접속도 끈다: 바로 접속 기기가 끊긴 뒤 다시 붙으면 호스트가 제어로 다시 승인해 낮춘 것이 되돌아간다.
      if (view.link.phase !== "connected" || view.link.permission !== "control" || message.permission !== "view") return view;
      // [잠그기] · "끝나면 잠그기"도 내린다 — 원격 PC 가 이 세션의 잠그기를 버린다. 낮추기 전에 켠 "끝나면 잠그기"는 원격 PC 에 남는다.
      return { ...view, link: { ...view.link, permission: "view", files: false, autoApproved: false, canLock: false }, loweredToViewNotice: true };
    case "CursorShape":
      // 커서 모양은 화면 상태가 아니다 — 컴포넌트가 blob URL 캐시로 받는다(remote-viewer-cursor.ts)
      return view;
    case "DisplayThumbnail":
      // 모니터 고르기 카드가 열려 있는 동안만 쓰는 그림이다 — 컴포넌트가 받는다(remote-display-thumbnail.ts)
      return view;
    case "ViewEnded":
      // 보조 화면 창의 몫이다 — Rust 가 그 창으로만 보낸다
      return view;
    default:
      void (message satisfies never);
      return view;
  }
}

/** `data-reason` 에 싣는 한 단어 — 거절·종료는 안쪽 사유까지(`denied:rejected`, `bye:hostStopped`). */
export function remoteViewerEndReasonCode(reason: RemoteViewerEndReason): string {
  switch (reason.kind) {
    case "denied":
    case "bye":
      return `${reason.kind}:${reason.reason}`;
    case "stopped":
    case "unknownToHost":
    case "relayRefused":
    case "protocolViolation":
    case "connectionLost":
    case "decoderUnsupported":
    case "decoderFailed":
    case "pinUnsupported":
    case "commandFailed":
      return reason.kind;
    default: {
      const never: never = reason;
      return never;
    }
  }
}
