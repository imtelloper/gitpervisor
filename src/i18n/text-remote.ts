// 원격 데스크톱(DOCS/remote-desktop-design.md) — 타이틀바 "원격" 버튼 · 원격 패널 · 설정 "원격" 범주 · 호스트 쪽 모달 ·
// 뷰어 창(원격 제어 화면).
//
// 용어: 호스트(화면을 내주는 PC) / 뷰어(보고 조작하는 쪽) / 기기 추가 / 뷰어 ID / 호스트 주소 / 릴레이 /
// 직접 연결 · 중계. "원격"은 Git 원격과 겹치므로 문장 안에서는 "원격 접속"·"원격 PC"로 풀어 쓴다.
// 뷰어 창에서는 접속한 상대(호스트)를 "원격 PC"라고 부른다 — 그 창을 보는 사람에게 호스트는 저쪽 PC 다.

import type {
  RemoteAuditEntry,
  RemoteConnectionPath,
  RemoteDeniedReason,
  RemoteDisplay,
  RemoteDisplayMode,
  RemoteFileAuditOp,
  RemoteHostNotice,
  RemoteLogonAccessAction,
  RemoteLogonLeaseState,
  RemotePermission,
  RemoteRelayState,
  RemoteScreenProfile,
  RemoteSessionEndReason,
} from "../lib/ipc";
import type { RemoteLogonServiceNotice } from "../lib/remote-logon-access";
import type { RemoteVideoStats } from "../lib/remote-video-decoder";
import type { RemoteViewerEndReason, RemoteViewerFilesAvailability } from "../lib/remote-viewer-session";
import type { RemoteScreenFailureSummary, RemoteScreenGiveUp } from "../lib/screen-codec-client";
import { defineText } from "./define-text";
import { fmtInt, plural } from "./format-locale";

function remoteVideoStatsLine(stats: RemoteVideoStats, decodeWord: string, lagWord: string): string {
  const parts = [`${Math.round(stats.fps)}fps`, stats.kbps >= 1000 ? `${(stats.kbps / 1000).toFixed(1)}Mbps` : `${Math.round(stats.kbps)}kbps`];
  if (stats.codec) parts.unshift(stats.codec);
  if (stats.size) parts.push(`${stats.size.width}×${stats.size.height}`);
  if (stats.decodeMs !== null) parts.push(`${decodeWord} ${Math.round(stats.decodeMs)}ms`);
  if (stats.lagMs !== null) parts.push(`${lagWord} +${Math.round(stats.lagAvgMs ?? 0)}/${Math.round(stats.lagMs)}ms`);
  return parts.join(" · ");
}

function koPermission(permission: RemotePermission): string {
  switch (permission) {
    case "view":
      return "보기";
    case "control":
      return "제어";
    default: {
      const never: never = permission;
      return String(never);
    }
  }
}

function enPermission(permission: RemotePermission): string {
  switch (permission) {
    case "view":
      return "view";
    case "control":
      return "control";
    default: {
      const never: never = permission;
      return String(never);
    }
  }
}

function koPath(path: RemoteConnectionPath): string {
  switch (path) {
    case "direct":
      return "직접 연결";
    case "relayed":
      return "중계";
    default: {
      const never: never = path;
      return String(never);
    }
  }
}

function enPath(path: RemoteConnectionPath): string {
  switch (path) {
    case "direct":
      return "direct";
    case "relayed":
      return "relayed";
    default: {
      const never: never = path;
      return String(never);
    }
  }
}

function koRelayState(state: RemoteRelayState): string {
  switch (state) {
    case "notConfigured":
      return "릴레이 미설정 — 이 PC는 원격에서 접속되지 않습니다";
    case "connecting":
      return "릴레이 연결 중";
    case "connected":
      return "릴레이 연결됨";
    case "failed":
      return "릴레이 연결 실패";
    default: {
      const never: never = state;
      return String(never);
    }
  }
}

function enRelayState(state: RemoteRelayState): string {
  switch (state) {
    case "notConfigured":
      return "No relay set — this PC cannot be reached remotely";
    case "connecting":
      return "Connecting to relay";
    case "connected":
      return "Relay connected";
    case "failed":
      return "Relay connection failed";
    default: {
      const never: never = state;
      return String(never);
    }
  }
}

function koEndReason(reason: RemoteSessionEndReason): string {
  switch (reason) {
    case "hostStopped":
      return "이 PC에서 끊음";
    case "viewerLeft":
      return "상대가 끊음";
    case "connectionLost":
      return "연결 끊김";
    case "peerRemoved":
      return "기기 삭제";
    case "hostDisabled":
      return "받기 끔";
    case "hostHandover":
      return "로그온 화면에서 로그온해 사용자 앱으로 넘김";
    case "consoleUserChanged":
      return "다른 사용자가 로그온해 끊음";
    case "hostShutdown":
      return "앱 종료";
    case "preempted":
      return "다른 기기의 접속으로 끊김";
    case "captureFailed":
      return "화면 캡쳐 실패";
    case "bannerLost":
      return "접속 표시를 띄워 둘 수 없어 끊김(화면 잠금 · 표시 가려짐)";
    case "hostConsentTimedOut":
      return "화면 공유 동의 창에 응답 없음";
    case "idle":
      return "입력이 없어 끊음";
    case "unknown":
      return "알 수 없는 사유";
    default: {
      const never: never = reason;
      return String(never);
    }
  }
}

function enEndReason(reason: RemoteSessionEndReason): string {
  switch (reason) {
    case "hostStopped":
      return "stopped on this PC";
    case "viewerLeft":
      return "viewer left";
    case "connectionLost":
      return "connection lost";
    case "peerRemoved":
      return "device removed";
    case "hostDisabled":
      return "receiving turned off";
    case "hostHandover":
      return "signed in at the sign-in screen and handed over to the user's app";
    case "consoleUserChanged":
      return "another user signed in";
    case "hostShutdown":
      return "app closed";
    case "preempted":
      return "replaced by another device";
    case "captureFailed":
      return "screen capture failed";
    case "bannerLost":
      return "session indicator could not stay on screen (screen locked or indicator covered)";
    case "hostConsentTimedOut":
      return "no answer to the screen sharing dialog";
    case "idle":
      return "ended after no input";
    case "unknown":
      return "unknown reason";
    default: {
      const never: never = reason;
      return String(never);
    }
  }
}

function koDuration(ms: number): string {
  const total = Math.max(0, Math.round(ms / 1000));
  const minutes = Math.floor(total / 60);
  return minutes > 0 ? `${fmtInt(minutes)}분 ${total % 60}초` : `${total}초`;
}

function enDuration(ms: number): string {
  const total = Math.max(0, Math.round(ms / 1000));
  const minutes = Math.floor(total / 60);
  return minutes > 0 ? `${fmtInt(minutes)}m ${total % 60}s` : `${total}s`;
}

function modeText(mode: RemoteDisplayMode): string {
  return `${mode.width}×${mode.height}`;
}

function koAuditLine(entry: RemoteAuditEntry): string {
  switch (entry.kind) {
    case "peerAdded":
      return `기기 추가: ${entry.name}${entry.allowControl ? " (제어 허용)" : ""}`;
    case "peerUpdated":
      return `기기 설정 변경: ${entry.name} (제어 허용 ${entry.allowControl ? "켬" : "끔"} · 승인 없이 바로 접속 ${entry.autoApprove ? "켬" : "끔"})`;
    case "peerRemoved":
      return `기기 삭제: ${entry.name}`;
    case "unknownKeyRefused":
      return `등록하지 않은 기기의 접속 ${fmtInt(entry.count)}건을 끊었습니다`;
    case "peerOutdatedRefused":
      return `옛 판 뷰어 ${entry.name}의 접속을 거절했습니다 — 이 PC가 보낼 수 있는 화면 형식을 그 기기의 Gitpervisor가 풀지 못합니다. 그 PC의 앱을 업데이트하세요`;
    case "sessionStarted":
      return `접속 시작: ${entry.name} · ${koPermission(entry.permission)}${entry.autoApproved ? " · 자동 승인(승인 없이 바로 접속)" : ""}`;
    case "sessionEnded":
      return [
        `접속 종료: ${entry.name}`,
        koPermission(entry.permission),
        koDuration(entry.durationMs),
        koEndReason(entry.reason),
        ...(entry.path ? [koPath(entry.path)] : []),
        ...(entry.locked ? ["이 PC 잠금"] : []),
      ].join(" · ");
    case "sessionDowngraded":
      return `보기 전용으로 낮춤: ${entry.name}`;
    case "displayModeChanged":
      return `해상도 바꿈: ${entry.name} · ${modeText(entry.from)} → ${modeText(entry.to)}`;
    case "hostEnabled":
      return "원격 접속 받기 켬";
    case "hostDisabled":
      return "원격 접속 받기 끔";
    case "relayChanged":
      return entry.relayUrls.length > 0
        ? `릴레이 URL 변경: ${entry.relayUrls.join(" ")}`
        : "릴레이 URL 지움";
    case "portMappingChanged":
      return entry.enabled ? "공유기 포트 열기 요청 켬" : "공유기 포트 열기 요청 끔";
    default: {
      const never: never = entry;
      return String(never);
    }
  }
}

function enAuditLine(entry: RemoteAuditEntry): string {
  switch (entry.kind) {
    case "peerAdded":
      return `Device added: ${entry.name}${entry.allowControl ? " (control allowed)" : ""}`;
    case "peerUpdated":
      return `Device changed: ${entry.name} (control ${entry.allowControl ? "allowed" : "not allowed"} · connect without approval ${entry.autoApprove ? "on" : "off"})`;
    case "peerRemoved":
      return `Device removed: ${entry.name}`;
    case "unknownKeyRefused":
      return `Refused ${fmtInt(entry.count)} ${plural(entry.count, "connection", "connections")} from unregistered devices`;
    case "peerOutdatedRefused":
      return `Refused outdated viewer ${entry.name}: its Gitpervisor cannot decode any screen format this PC can send. Update the app on that PC`;
    case "sessionStarted":
      return `Session started: ${entry.name} · ${enPermission(entry.permission)}${entry.autoApproved ? " · approved automatically (connect without approval)" : ""}`;
    case "sessionEnded":
      return [
        `Session ended: ${entry.name}`,
        enPermission(entry.permission),
        enDuration(entry.durationMs),
        enEndReason(entry.reason),
        ...(entry.path ? [enPath(entry.path)] : []),
        ...(entry.locked ? ["this PC locked"] : []),
      ].join(" · ");
    case "sessionDowngraded":
      return `Lowered to view only: ${entry.name}`;
    case "displayModeChanged":
      return `Resolution changed: ${entry.name} · ${modeText(entry.from)} → ${modeText(entry.to)}`;
    case "hostEnabled":
      return "Receiving turned on";
    case "hostDisabled":
      return "Receiving turned off";
    case "relayChanged":
      return entry.relayUrls.length > 0
        ? `Relay URL changed: ${entry.relayUrls.join(" ")}`
        : "Relay URL cleared";
    case "portMappingChanged":
      return entry.enabled ? "Router port opening turned on" : "Router port opening turned off";
    default: {
      const never: never = entry;
      return String(never);
    }
  }
}

function koViewerDeniedReason(reason: RemoteDeniedReason): string {
  switch (reason) {
    case "busy":
      return "원격 PC에 이미 다른 기기가 접속해 있습니다.";
    case "rejected":
      // 원격 PC 는 사람이 거절한 것과, 거절 · 시간 초과 · 취소 · 승인 대기 중 끊김 뒤에 잠시 요청을 받지 않는 것을 같은 사유로 알린다.
      return "원격 PC에서 접속을 거절했습니다. 방금 취소했거나 끊긴 요청, 거절 · 시간 초과된 요청 바로 뒤에는 원격 PC가 잠시 요청을 받지 않습니다 — 조금 뒤 다시 접속하세요(여러 번 이어졌다면 10분쯤 뒤).";
    case "timeout":
      return "원격 PC에서 제때 승인하지 않아 접속이 거절됐습니다.";
    case "noUi":
      return "원격 PC에 승인 창을 띄울 수 없습니다 — 원격 PC에서 앱이 켜져 있어야 합니다.";
    case "peerOutdated":
      // 최신 판이어도 이 창에서 WebAssembly 가 막혀 자체 화면 코덱을 알리지 못하면 같은 사유로 거절된다.
      return "원격 PC가 보낼 수 있는 화면 형식을 이 PC가 풀지 못해 접속할 수 없습니다 — 이 PC의 Gitpervisor를 업데이트하세요. 이미 최신이면 이 PC에서 WebAssembly가 막혀 있지 않은지 확인하세요.";
    case "unknown":
      return "원격 PC가 접속을 거절했습니다(이 버전이 모르는 사유).";
    default: {
      const never: never = reason;
      return String(never);
    }
  }
}

function enViewerDeniedReason(reason: RemoteDeniedReason): string {
  switch (reason) {
    case "busy":
      return "Another device is already connected to the remote PC.";
    case "rejected":
      return "The connection was rejected on the remote PC. Right after a request that was cancelled, dropped, rejected or timed out, the remote PC refuses new requests for a short while — reconnect a little later (after about 10 minutes if it happened several times).";
    case "timeout":
      return "The remote PC did not approve in time, so the connection was rejected.";
    case "noUi":
      return "The remote PC cannot show the approval dialog — the app must be running on the remote PC.";
    case "peerOutdated":
      return "This PC cannot decode any picture format the remote PC can send, so they cannot connect — update Gitpervisor on this PC. If it is already up to date, check that WebAssembly is not blocked on this PC.";
    case "unknown":
      return "The remote PC rejected the connection (for a reason this version does not know).";
    default: {
      const never: never = reason;
      return String(never);
    }
  }
}

// 접속 기록의 koEndReason 은 호스트가 보는 문구다("이 PC에서 끊음") — 뷰어 창은 반대편에서 본다.
function koViewerByeReason(reason: RemoteSessionEndReason): string {
  switch (reason) {
    case "hostStopped":
      return "원격 PC에서 접속을 끊었습니다.";
    case "viewerLeft":
      return "접속을 끊었습니다.";
    case "connectionLost":
      return "원격 PC와의 연결이 끊겼습니다.";
    case "peerRemoved":
      return "원격 PC에서 이 기기의 등록을 삭제했습니다.";
    case "hostDisabled":
      return "원격 PC에서 원격 접속 받기를 껐습니다.";
    case "hostHandover":
      return "원격 PC에 로그온해 사용자 앱으로 넘겨받는 중입니다 — 잠시 뒤 다시 이어집니다.";
    case "consoleUserChanged":
      return "원격 PC에 다른 사용자가 로그온해 연결을 끝냈습니다.";
    case "hostShutdown":
      return "원격 PC의 앱이 종료됐습니다.";
    case "preempted":
      return "다른 기기가 접속해 이 접속이 끊겼습니다.";
    case "captureFailed":
      return "원격 PC에서 화면 캡쳐에 실패했습니다.";
    case "bannerLost":
      return "원격 PC가 접속 표시를 화면에 띄워 둘 수 없어 접속을 끊었습니다(화면이 잠겼거나 표시가 가려졌습니다).";
    case "hostConsentTimedOut":
      return "원격 PC의 화면 공유 동의 창에 아무도 응답하지 않아 접속이 끝났습니다.";
    case "idle":
      return "입력이 없어 호스트가 연결을 끊었습니다.";
    case "unknown":
      return "원격 PC가 접속을 끝냈습니다(이 버전이 모르는 사유).";
    default: {
      const never: never = reason;
      return String(never);
    }
  }
}

function enViewerByeReason(reason: RemoteSessionEndReason): string {
  switch (reason) {
    case "hostStopped":
      return "The connection was ended on the remote PC.";
    case "viewerLeft":
      return "You disconnected.";
    case "connectionLost":
      return "The connection to the remote PC was lost.";
    case "peerRemoved":
      return "This device was removed from the remote PC's device list.";
    case "hostDisabled":
      return "Receiving remote connections was turned off on the remote PC.";
    case "hostHandover":
      return "The remote PC was signed in and is handing the connection over to the user's app — it will reconnect shortly.";
    case "consoleUserChanged":
      return "Another user signed in on the remote PC, so the connection ended.";
    case "hostShutdown":
      return "The app on the remote PC was closed.";
    case "preempted":
      return "Another device connected and replaced this connection.";
    case "captureFailed":
      return "Screen capture failed on the remote PC.";
    case "bannerLost":
      return "The remote PC could not keep its session indicator on screen and ended the connection (its screen was locked or the indicator was covered).";
    case "hostConsentTimedOut":
      return "No one answered the screen sharing dialog on the remote PC, so the connection ended.";
    case "idle":
      return "The host ended the connection because there was no input.";
    case "unknown":
      return "The remote PC ended the connection (for a reason this version does not know).";
    default: {
      const never: never = reason;
      return String(never);
    }
  }
}

// 화면 코덱 사다리 끝의 요약 — 0 인 칸은 뺀다.
function koScreenFailureSummary(summary: RemoteScreenFailureSummary): string {
  const parts = [
    summary.checksum > 0 ? `확인값 불일치 ${fmtInt(summary.checksum)}번` : null,
    summary.sequence > 0 ? `장 순서 어긋남 ${fmtInt(summary.sequence)}번` : null,
    summary.stalled > 0 ? `디코더 멎음 ${fmtInt(summary.stalled)}번` : null,
    summary.error > 0 ? `디코더 오류 ${fmtInt(summary.error)}번` : null,
    summary.scalar ? "스칼라 판" : null,
  ];
  return parts.filter((part) => part !== null).join(" · ");
}

function enScreenFailureSummary(summary: RemoteScreenFailureSummary): string {
  const parts = [
    summary.checksum > 0 ? `checksum mismatch ×${fmtInt(summary.checksum)}` : null,
    summary.sequence > 0 ? `frames out of order ×${fmtInt(summary.sequence)}` : null,
    summary.stalled > 0 ? `decoder stalled ×${fmtInt(summary.stalled)}` : null,
    summary.error > 0 ? `decoder error ×${fmtInt(summary.error)}` : null,
    summary.scalar ? "scalar build" : null,
  ];
  return parts.filter((part) => part !== null).join(" · ");
}

function koScreenCodecLoadFailed(detail: string): string {
  return `이 창에서 화면 코덱(WebAssembly)을 올리지 못했습니다 — 앱 설치가 깨졌을 수 있습니다. Gitpervisor 를 다시 설치하세요. (${detail})`;
}

function enScreenCodecLoadFailed(detail: string): string {
  return `This window could not load the screen codec (WebAssembly) — the app installation may be damaged. Reinstall Gitpervisor. (${detail})`;
}

function koScreenCodecGaveUp(giveUp: RemoteScreenGiveUp): string {
  if (giveUp.loadDetail !== null) return koScreenCodecLoadFailed(giveUp.loadDetail);
  return `원격 화면을 푸는 데 되풀이해 실패해 접속을 끊었습니다 — [다시 접속]을 누르세요. 또 그러면 이 PC 의 앱 로그에 남은 원인을 확인하세요. (${koScreenFailureSummary(giveUp.summary)})`;
}

function enScreenCodecGaveUp(giveUp: RemoteScreenGiveUp): string {
  if (giveUp.loadDetail !== null) return enScreenCodecLoadFailed(giveUp.loadDetail);
  return `Decoding the remote screen kept failing, so the connection was closed — press [Reconnect]. If it happens again, check the cause recorded in this PC's app log. (${enScreenFailureSummary(giveUp.summary)})`;
}

function koViewerEndReason(reason: RemoteViewerEndReason): string {
  switch (reason.kind) {
    case "stopped":
      return "접속을 끊었습니다.";
    case "denied":
      return koViewerDeniedReason(reason.reason);
    case "bye":
      return koViewerByeReason(reason.reason);
    case "unknownToHost":
      // 등록된 기기도 같은 사유를 받는다: 이 기기의 연결이 이미 여러 개 열려 있거나 원격 PC 가 받는 연결 수가 찼을 때.
      return "원격 PC가 이 기기를 알지 못합니다 — 원격 PC의 설정 › 원격 › 기기 추가에 내 뷰어 ID를 등록해야 합니다. 이미 등록했다면 원격 PC가 한꺼번에 받는 연결 수가 찬 것일 수 있으니 조금 뒤 다시 접속하세요.";
    case "relayRefused":
      return "원격 PC의 릴레이가 이 기기를 받아 주지 않습니다 — 그 릴레이의 allowlist 에 내 뷰어 ID를 추가해야 합니다.";
    case "protocolViolation":
      return "원격 PC가 보낸 화면 데이터가 허용 범위를 벗어나 접속을 끊었습니다.";
    case "connectionLost":
      return "네트워크 연결이 끊겼습니다.";
    case "decoderUnsupported":
      return `이 PC는 원격 화면을 풀 수 없습니다(H.264). 원격 PC의 앱이 옛 버전이면 업데이트하세요 — 새 판끼리는 H.264 없이 자체 화면 코덱으로 보입니다. Linux 에서는 GStreamer H.264 디코더 패키지를 설치하고 Gitpervisor 를 다시 실행해야 합니다(Ubuntu · Debian: sudo apt install gstreamer1.0-libav). (${reason.detail})`;
    case "decoderFailed":
      return reason.screen ? koScreenCodecGaveUp(reason.screen) : "원격 화면을 푸는 중 오류가 되풀이돼 접속을 끊었습니다.";
    case "pinUnsupported":
      return "원격 PC가 PIN을 요구합니다(무인 접속). 이 버전은 PIN 접속을 지원하지 않습니다.";
    case "commandFailed":
      return `접속을 시작하지 못했습니다 — ${reason.message}`;
    default: {
      const never: never = reason;
      return String(never);
    }
  }
}

function enViewerEndReason(reason: RemoteViewerEndReason): string {
  switch (reason.kind) {
    case "stopped":
      return "You disconnected.";
    case "denied":
      return enViewerDeniedReason(reason.reason);
    case "bye":
      return enViewerByeReason(reason.reason);
    case "unknownToHost":
      return "The remote PC does not know this device — register my viewer ID under Settings › Remote desktop › Add device on the remote PC. If it is already registered, the remote PC may be at its limit of simultaneous connections — reconnect a little later.";
    case "relayRefused":
      return "The remote PC's relay does not accept this device — add my viewer ID to that relay's allowlist.";
    case "protocolViolation":
      return "The screen data sent by the remote PC was outside the allowed limits, so the connection was closed.";
    case "connectionLost":
      return "The network connection was lost.";
    case "decoderUnsupported":
      return `This PC cannot decode the remote screen (H.264). If the remote PC runs an older version of the app, update it — current versions on both ends show the screen without H.264, using the built-in screen codec. On Linux, install a GStreamer H.264 decoder package and restart Gitpervisor (Ubuntu / Debian: sudo apt install gstreamer1.0-libav). (${reason.detail})`;
    case "decoderFailed":
      return reason.screen ? enScreenCodecGaveUp(reason.screen) : "Decoding the remote screen kept failing, so the connection was closed.";
    case "pinUnsupported":
      return "The remote PC asks for a PIN (unattended access). This version does not support PIN connections.";
    case "commandFailed":
      return `Could not start the connection — ${reason.message}`;
    default: {
      const never: never = reason;
      return String(never);
    }
  }
}

// `detail` 은 원격 PC 가 준 글자다 — 뜻이 정해진 종류(인코더 이름 · 실패 횟수 · 앱 판)에서만 보이고 나머지에서는 버린다. 앱 판은 Rust 가 판 글자만 남긴 것이다.
function koHostNotice(notice: RemoteHostNotice): string {
  switch (notice.kind) {
    case "elevatedWindow":
      return "원격 PC에서 관리자 권한 창이 앞에 있습니다 — 그 창은 조작할 수 없습니다(원격 PC의 Gitpervisor를 최신 설치본으로 올리면 조작됩니다).";
    case "secureDesktop":
      return "원격 PC가 보안 화면(UAC 확인 · 잠금 화면)에 있습니다 — 그 화면은 보이지 않고 조작할 수 없습니다(원격 PC의 Gitpervisor를 최신 설치본으로 올리면 보이고 조작됩니다).";
    case "controlRestored":
      return "원격 PC를 다시 조작할 수 있습니다.";
    case "permissionNeeded":
      return "원격 PC에서 권한을 허용해야 합니다 — macOS: 화면 기록 · 손쉬운 사용. Linux(Wayland): 화면 공유 동의 창의 원격 조작 허용(끊고 다시 접속하면 그 창이 다시 뜹니다).";
    case "unlocking":
      return "원격 PC의 잠금을 푸는 중입니다…";
    case "needsLocalConsent":
      return "원격 PC 화면에 화면 공유 동의 창이 떠 있습니다 — 그 PC 앞에서 [공유]를 눌러야 화면이 보입니다(조작하려면 그 창의 원격 조작 허용도 켭니다).";
    case "locked":
      return "원격 PC가 잠겼습니다.";
    case "noDisplay":
      return "원격 PC에 켜진 디스플레이가 없습니다 — 모니터를 켜거나 더미 HDMI 플러그를 꽂아야 합니다. 원격 PC가 Linux Wayland 세션이면 그 데스크톱이 화면 공유(원격 데스크톱 포털)를 지원하지 않을 때도 이렇게 보입니다.";
    case "awaitingHostConfirm":
      return "원격 PC에서 확인을 기다리는 중입니다 — 그동안 입력이 전달되지 않습니다.";
    case "encoderFallback":
      return notice.detail
        ? `원격 PC의 인코더가 바뀌었습니다: ${notice.detail}`
        : "원격 PC의 인코더가 바뀌었습니다.";
    case "captureToolMissing":
      // detail "openh264" 는 v0.29 까지의 호스트만 보낸다 — 그 PC 에 쓸 수 있는 H.264 인코더가 없다(그 판은 Cisco 코덱을 받아야 했다).
      // 새 판 호스트는 H.264 인코더가 없으면 자체 화면 코덱으로 보내므로 업데이트를 권한다.
      return notice.detail === "openh264"
        ? "원격 PC의 앱이 옛 버전이라 쓸 수 있는 H.264 인코더가 없습니다 — 모니터 새 창은 H.264로 보냅니다. 그 PC의 앱을 업데이트하세요."
        : "원격 PC의 앱이 오래된 버전입니다 — 업데이트하세요.";
    case "pinFailuresSinceLastSession":
      return notice.detail
        ? `지난 접속 이후 PIN 입력이 ${notice.detail}회 실패했습니다.`
        : "지난 접속 이후 PIN 입력 실패가 있었습니다.";
    case "displayMoved":
      return "원격 PC의 모니터 구성이 바뀌어 보던 화면이 없어졌습니다 — 주 모니터를 보여 줍니다.";
    case "displayModeFailed":
      return "원격 PC 모니터의 해상도를 바꾸지 못했습니다 — 그 모니터가 지원하지 않거나, 방금 바꿨거나(3초에 한 번), 원격 PC가 거절했습니다.";
    case "logonScreen":
      return "원격 PC의 로그온 화면입니다 — 로그온한 사용자가 없습니다. 로그온하면 잠시 끊겼다가 다시 이어집니다.";
    case "handingOver":
      return "원격 PC가 사용자 데스크톱으로 넘겨받는 중입니다 — 그동안 화면이 멈추고 입력이 전달되지 않습니다.";
    case "hostOutdated":
      // detail 이 없으면 앱 판을 알리지 않는 판(v0.29.0 이하)이다
      return `원격 PC의 Gitpervisor(${notice.detail ? `v${notice.detail}` : "v0.29.x 이하"})가 이 PC보다 옛 판입니다. 앞으로 나올 판에서는 이 PC로 그 PC에 접속하지 못할 수 있습니다 — 지금 원격 화면에서 그 PC의 설정 › 업데이트 › [지금 업데이트하고 재시작]을 누르세요.`;
    case "viewerOutdated":
      return `이 PC의 Gitpervisor가 원격 PC${notice.detail ? `(v${notice.detail})` : ""}보다 옛 판입니다 — 이 PC를 업데이트하세요. 그때까지 새 기능 일부가 보이지 않습니다.`;
    case "captureGaveUp":
      return notice.detail
        ? `원격 PC에서 화면 인코더가 되풀이해 멈춰 접속을 끝냅니다(${notice.detail}).`
        : "원격 PC에서 화면 인코더가 되풀이해 멈춰 접속을 끝냅니다.";
    case "unknown":
      return "원격 PC가 이 버전이 모르는 알림을 보냈습니다.";
    default: {
      const never: never = notice.kind;
      return String(never);
    }
  }
}

function enHostNotice(notice: RemoteHostNotice): string {
  switch (notice.kind) {
    case "elevatedWindow":
      return "A window running as administrator is in front on the remote PC — it cannot be controlled (it can once the remote PC runs the latest installed version of Gitpervisor).";
    case "secureDesktop":
      return "The remote PC is showing a secure screen (UAC prompt or lock screen) — it is neither shown nor controllable (it is once the remote PC runs the latest installed version of Gitpervisor).";
    case "controlRestored":
      return "The remote PC can be controlled again.";
    case "permissionNeeded":
      return "A permission must be granted on the remote PC — macOS: Screen Recording and Accessibility. Linux (Wayland): \"Allow Remote Interaction\" in the screen sharing dialog (disconnect and connect again to get that dialog back).";
    case "unlocking":
      return "Unlocking the remote PC…";
    case "needsLocalConsent":
      return "A screen sharing dialog is open on the remote PC — someone at that PC has to press Share before the screen shows (and turn on \"Allow Remote Interaction\" there to control it).";
    case "locked":
      return "The remote PC is locked.";
    case "noDisplay":
      return "The remote PC has no active display — turn on a monitor or plug in a dummy HDMI plug. A Linux PC in a Wayland session also shows up like this when its desktop does not support screen sharing (the remote desktop portal).";
    case "awaitingHostConfirm":
      return "Waiting for confirmation on the remote PC — input is not delivered meanwhile.";
    case "encoderFallback":
      return notice.detail
        ? `The remote PC switched encoders: ${notice.detail}`
        : "The remote PC switched encoders.";
    case "captureToolMissing":
      return notice.detail === "openh264"
        ? "The app on the remote PC is an older version with no H.264 encoder it can use — monitors opened in a new window are sent as H.264. Update the app on that PC."
        : "The app on the remote PC is out of date — update it.";
    case "pinFailuresSinceLastSession":
      return notice.detail
        ? `PIN entry failed ${notice.detail} times since the last connection.`
        : "PIN entry failed since the last connection.";
    case "displayMoved":
      return "The remote PC's monitor layout changed and the screen you were viewing is gone — showing the primary monitor.";
    case "displayModeFailed":
      return "Could not change the remote monitor's resolution — the monitor does not support it, it was just changed (once every 3 seconds), or the remote PC refused.";
    case "logonScreen":
      return "This is the remote PC's sign-in screen — no one is signed in. After signing in, the connection drops briefly and then resumes.";
    case "handingOver":
      return "The remote PC is handing over to the user's desktop — the screen is paused and input is not delivered meanwhile.";
    case "hostOutdated":
      return `Gitpervisor on the remote PC (${notice.detail ? `v${notice.detail}` : "v0.29.x or older"}) is older than this PC's. A future version may no longer be able to connect to it from here — update it now: on the remote screen, open Settings › Updates › [Update now and restart].`;
    case "viewerOutdated":
      return `Gitpervisor on this PC is older than the remote PC's${notice.detail ? ` (v${notice.detail})` : ""} — update this PC. Some new features are unavailable until then.`;
    case "captureGaveUp":
      return notice.detail
        ? `The screen encoder on the remote PC kept stopping, so the connection is ending (${notice.detail}).`
        : "The screen encoder on the remote PC kept stopping, so the connection is ending.";
    case "unknown":
      return "The remote PC sent a notice this version does not know.";
    default: {
      const never: never = notice.kind;
      return String(never);
    }
  }
}

function koLogonLeaseState(state: RemoteLogonLeaseState): string | null {
  switch (state) {
    case "none":
      return null;
    case "starting":
      return "서비스에서 받기를 넘겨받는 중";
    case "held":
      return "로그인해 있는 동안은 이 앱이 받고, 로그아웃하면 서비스가 받습니다";
    case "timedOut":
      return "서비스가 15초 안에 받기를 넘기지 않았습니다 — 이 앱은 그대로 받습니다";
    case "serviceMissing":
      return "서비스가 돌고 있지 않습니다 — 로그아웃 상태에서는 접속되지 않습니다";
    case "notOwner":
      return "이 PC의 다른 사용자가 켠 설정입니다 — 이 사용자의 기기와 상관없습니다";
    case "serverMismatch":
      return "다른 프로그램이 서비스의 연결 이름을 쓰고 있어 넘겨받지 않았습니다";
    case "failed":
      return "서비스에서 받기를 넘겨받지 못했습니다 — 앱 로그에 이유가 있습니다";
    default: {
      const never: never = state;
      return never;
    }
  }
}

function enLogonLeaseState(state: RemoteLogonLeaseState): string | null {
  switch (state) {
    case "none":
      return null;
    case "starting":
      return "Taking over receiving from the service";
    case "held":
      return "While you are signed in this app receives; after you sign out the service does";
    case "timedOut":
      return "The service did not hand over receiving within 15 seconds — this app receives anyway";
    case "serviceMissing":
      return "The service is not running — connections are not possible while signed out";
    case "notOwner":
      return "Another user of this PC turned this on — it does not involve this user's devices";
    case "serverMismatch":
      return "Another program is using the service's connection name, so receiving was not taken over";
    case "failed":
      return "Could not take over receiving from the service — the app log has the reason";
    default: {
      const never: never = state;
      return never;
    }
  }
}

const ko = {
  button: "원격",
  buttonTitle: "원격 — 다른 PC의 화면을 보고 조작하거나, 다른 PC가 이 PC에 접속하게 합니다",
  buttonSessionTitle: (name: string, permission: RemotePermission) =>
    `지금 이 PC에 원격 접속 중 — ${name} · ${koPermission(permission)}`,
  copy: "복사",
  copied: "복사됨",
  retry: "다시 시도",
  loading: "불러오는 중…",
  loadFailed: (error: string) => `불러오지 못했습니다 — ${error}`,
  actionFailed: (error: string) => `처리하지 못했습니다 — ${error}`,
  neverConnected: "접속한 적 없음",
  lastConnected: (when: string) => `마지막 접속 ${when}`,
  // 접속 중 줄(패널 · 설정 공용) 아래 — 릴리스 빌드에만 등록된다(remote_host_panic_stop.rs).
  panicStopHint: "Ctrl+Alt+Shift+F12 를 누르면 어디서든 바로 끊깁니다",
  // 접속 중 줄의 [보기만] — 제어 세션에만 보인다. 되돌리는 버튼은 없다(session-7).
  sessionDowngrade: "보기만",
  sessionDowngradeTitle: "이 접속을 보기 전용으로 바꿉니다 — 상대의 조작 · 클립보드 · 파일이 바로 막힙니다. 다시 제어하려면 끊고 새로 승인해야 합니다",
  // 접속 중 줄 아래 — 이 접속이 이 PC 모니터의 해상도를 바꿨다(§8-N). 접속이 끝나면 되돌아간다.
  sessionDisplayModeChanged: (from: RemoteDisplayMode, to: RemoteDisplayMode) =>
    `해상도 바뀜: ${modeText(from)} → ${modeText(to)}`,
  // 메인 창 닫기 확인 — 터미널 문구(text-windows)와 같이 보일 수 있다.
  closeConfirmHostingTitle: "원격 접속이 진행 중입니다",
  closeConfirmHosting: (n: number) => `원격으로 접속 중인 기기가 ${n}대 있습니다. 닫으면 연결이 끊깁니다.`,
  // 승인 창과 설정 화면이 같은 문장을 그대로 보인다(설계 §5.4 · §10).
  controlWeight:
    "제어 허용 = 이 계정의 전체 권한. 상대는 이 PC에 계속 들어올 수 있는 수단을 심을 수 있습니다. 내 기기일 때만 허용하세요.",
  auditLine: koAuditLine,
  panel: {
    thisPcHeading: "이 PC",
    receiveOff: "받기 꺼짐 — 다른 PC가 이 PC에 접속할 수 없습니다",
    receiveListening: "받는 중 — 등록한 기기가 접속을 요청할 수 있습니다",
    receiveNotListening: "받기가 켜져 있지만 지금은 받지 못하고 있습니다",
    receiveUnavailable: "이 실행에서는 받을 수 없습니다",
    enableInSettings: "설정에서 켜기",
    thisPcAddressLabel: "이 PC의 호스트 주소",
    thisPcAddressMissing:
      "아직 호스트 주소가 없습니다 — 설정에서 릴레이 URL을 넣고 받기를 켜면 만들어집니다",
    sessionActive: (name: string, permission: RemotePermission) =>
      `접속 중: ${name} · ${koPermission(permission)}`,
    sessionStop: "끊기",
    connectHeading: "원격 PC에 접속",
    addressPlaceholder: "호스트 주소 붙여넣기 (gpv-rh1:…)",
    namePlaceholder: "그 PC에 붙일 이름",
    connect: "접속",
    addressIsViewerId: "뷰어 ID를 넣었습니다 — 접속할 PC의 호스트 주소(gpv-rh1:…)를 넣으세요",
    addressBadPrefix: "호스트 주소는 gpv-rh1: 로 시작합니다",
    savedHeading: "저장된 PC",
    savedEmpty: "저장된 PC가 없습니다",
    savedConnectTitle: (name: string) => `${name}에 접속 — 원격 제어 화면에 탭으로 열립니다`,
    rename: "이름 바꾸기",
    renameEmpty: "이름을 입력하세요",
    editRelay: "릴레이 URL 고치기",
    editRelayLabel: "상대가 릴레이 서버 주소를 바꿨을 때 고칩니다 (https://…, 2개까지 공백으로 구분)",
    relayInvalid: "https:// 로 시작하는 주소를 1~2개 넣으세요",
    save: "저장",
    forget: "삭제",
    forgetTitle: "저장된 PC 삭제",
    forgetMessage: (name: string) =>
      `저장된 PC "${name}" 항목을 지웁니다. 다시 접속하려면 호스트 주소를 다시 붙여 넣어야 합니다.`,
    viewerIdHeading: "내 뷰어 ID",
    viewerIdHint: "접속할 PC의 설정 › 원격 › 기기 추가에 넣는 값입니다. 비밀이 아닙니다.",
    viewerIdTail: (tail: string) => `끝 12자: ${tail}`,
    openSettings: "원격 설정",
    fileAuditHeading: "파일 기록",
    fileAuditShow: "최근 파일 기록 보기",
    fileAuditHide: "접기",
    fileAuditHint: "다른 PC가 원격 파일 창으로 이 PC의 파일을 가져가거나 넣거나 바꾼 기록입니다(최근 것부터).",
    fileAuditEmpty: "기록이 없습니다",
    fileAuditFailed: "실패",
    fileAuditOps: {
      download: "가져감",
      upload: "넣음",
      mkdir: "새 폴더",
      rename: "이름 바꿈",
      trash: "휴지통으로",
      zip: "zip 압축",
      unknown: "기타",
    } satisfies Record<RemoteFileAuditOp, string>,
  },
  settings: {
    heading: "원격 접속 받기",
    intro:
      "이 앱이 깔린 다른 PC가 이 PC의 화면을 보고 조작하게 합니다. 여기 등록한 기기만 접속을 요청할 수 있고, 접속할 때마다 이 PC에서 승인해야 합니다. 다른 PC에 접속하는 데에는 켤 것이 없습니다 — 타이틀바의 원격 버튼을 쓰세요.",
    enabled: "원격 접속 받기",
    statusOff: "꺼져 있음",
    statusListening: "받는 중",
    statusNotListening: "켜져 있지만 받지 못하고 있습니다",
    statusUnavailable: "받지 않음 — 이 실행에서는 받을 수 없습니다",
    relayState: koRelayState,
    publicAddressKnown: "공인 주소 확인됨",
    publicAddressUnknown: "공인 주소 확인 안 됨 — 직접 연결이 서지 않고 중계될 수 있습니다",
    sessionLine: (name: string, permission: RemotePermission, path: RemoteConnectionPath | null) =>
      [`접속 중: ${name}`, koPermission(permission), ...(path ? [koPath(path)] : [])].join(" · "),
    sessionStop: "끊기",
    relayLabel: "내 릴레이 URL",
    relayHint:
      "다른 PC가 이 PC를 찾아오는 데 쓰는 릴레이 서버 주소입니다. 처음에는 공개 릴레이(n0)가 들어 있고, 내 릴레이 서버가 있으면 바꿔 넣으세요(https://…, 보통 1개 · 서버를 옮기는 동안만 2개를 공백으로 구분). 비워 두면 이 PC는 원격에서 접속되지 않습니다.",
    relayInvalid: "https:// 로 시작하는 주소를 2개까지 넣으세요",
    relayApply: "적용",
    idleLabel: "입력이 없으면 끊기(분)",
    idleHint:
      "제어 세션에 키보드 · 마우스 입력이 이만큼 없으면 이 PC가 연결을 끊습니다. 0 = 끄기. 보기 전용 세션은 끊지 않습니다. 원격 세션 중이거나 제어 세션이 끝난 뒤 10분 동안은 늘리거나 끌 수 없습니다(줄이기는 언제나 됩니다).",
    idleInvalid: (max: number) => `0~${max} 사이의 정수를 넣으세요`,
    portMapping: "공유기에 포트 열기 요청(UPnP · NAT-PMP · PCP)",
    portMappingOn: "요청하기",
    portMappingHint:
      "상대 PC가 깐깐한 공유기(대칭형 NAT) 뒤에 있어도 직접 연결되도록, 이 PC의 공유기에 바깥 포트를 열어 달라고 요청합니다. 공유기가 이 기능을 지원해야 하고, 통신사 공유기가 한 겹 더 있는 망(CGNAT)에서는 효과가 없습니다. 페어링하지 않은 기기는 열린 포트로 들어와도 연결 전에 버려집니다. 원격 세션 중이거나 제어 세션이 끝난 뒤 10분 동안은 켤 수 없습니다(끄기는 언제나 됩니다).",
    addressLabel: "이 PC의 호스트 주소",
    addressHint: "이 PC에 접속할 기기의 원격 패널에 붙여 넣는 값입니다. 비밀이 아닙니다.",
    addressMissing: "릴레이 URL을 넣고 받기를 켜면 만들어집니다",
    allowlistLabel: "릴레이 allowlist 줄",
    allowlistHint:
      "릴레이를 allowlist 로 운영한다면 이 줄을 릴레이 설정에 넣고 릴레이를 다시 시작하세요. 이 PC와 등록한 기기의 ID가 모두 들어 있습니다.",
    peersHeading: "이 PC에 접속할 수 있는 기기",
    peersEmpty: "등록한 기기가 없습니다 — 등록하지 않은 기기는 접속을 요청할 수도 없습니다",
    addDevice: "기기 추가",
    peerAllowControl: "제어 허용",
    peerAllowControlTitle:
      "끄면 이 기기에는 보기만 허용할 수 있습니다. 켜도 접속할 때마다 승인 창에서 따로 고릅니다.",
    peerAutoApprove: "승인 없이 바로 접속",
    peerAutoApproveTitle:
      "켜면 이 기기가 접속할 때 승인 창 없이 바로 보기·제어가 시작됩니다. 이 기기를 잃어버리면 그 기기로 이 PC를 제어할 수 있으니 주의하세요. 제어 허용이 켜진 기기에서만 켤 수 있고, 원격 세션 중이거나 제어 세션이 끝난 뒤 10분 동안은 켤 수 없습니다. 끄면 다음 접속부터 다시 승인 창이 뜹니다.",
    peerIdTail: (tail: string) => `ID 끝 12자 ${tail}`,
    peerRename: "이름 바꾸기",
    peerRenameEmpty: "이름을 입력하세요",
    peerRemove: "삭제",
    peerRemoveTitle: "기기 삭제",
    peerRemoveMessage: (name: string) =>
      `"${name}" 기기를 지웁니다. 지금 접속 중이면 바로 끊깁니다. 릴레이를 allowlist 로 운영한다면 릴레이 설정에서도 이 기기의 ID를 빼세요.`,
    auditHeading: "접속 기록",
    auditEmpty: "기록이 없습니다",
    limitsHeading: "알아 둘 것",
    limitViewLeaks: "보기만 허용해도 화면에 보이는 것은 그대로 전송됩니다(터미널·DB 비밀번호 포함).",
    limitTraces: "제어를 허용받은 상대는 이 PC의 접속 기록과 접속 표시를 지울 수 있습니다.",
    limitCommon:
      "한 번에 한 기기만 접속하고 모니터 하나만 보입니다. 연결이 끊기면 다시 승인해야 합니다. 이 PC가 절전 중이거나 릴레이가 없으면 접속되지 않습니다.",
    limitWindows:
      "Windows: 관리자 권한으로 뜬 창·UAC 확인 창·잠금 화면도 보이고 조작됩니다(설치본에서만). Ctrl+Alt+Del은 툴바 버튼으로 보냅니다. 로그아웃한 뒤의 로그온 화면은 기기마다 '로그아웃 상태에서도 접속'을 켜야 보입니다.",
    limitMac: "macOS: 처음 접속을 받을 때 화면 기록·손쉬운 사용 권한을 이 PC 앞에서 허용해야 합니다.",
    limitLinux:
      "Linux: Wayland 세션(GNOME — Ubuntu 기본값)은 처음 접속을 받을 때 이 PC 화면에 뜨는 화면 공유 동의 창에서 원격 조작 허용을 켜고 [공유]를 눌러야 합니다(선택은 기억됩니다). X11(Xorg) 세션은 그 창 없이 받습니다.",
    logonAccess: "로그아웃 상태에서도 접속",
    logonAccessTitle:
      "켜면 이 PC에 아무도 로그인하지 않았을 때(로그아웃 · 재부팅 직후)에도 이 기기가 로그인 화면을 보고 조작할 수 있습니다. 켜거나 다시 맞출 때 관리자 권한 확인(UAC)이 한 번 뜹니다. 이 PC가 절전 중이면 접속되지 않습니다.",
    logonAccessNeedsAutoApprove: "제어 허용과 승인 없이 바로 접속을 먼저 켜야 켤 수 있습니다",
    logonAccessMacPending: "macOS의 로그인 창 접속은 준비 중입니다",
    logonAccessLinux:
      "Linux에서는 로그인 화면에 접근할 수 없습니다 — 자동 로그인과 화면 잠금을 쓰면 잠금 화면에서 원격으로 풀 수 있습니다(지원 예정)",
    logonAccessUacTitle: "로그아웃 상태에서도 접속",
    logonAccessEnableMessage: (name: string) =>
      `"${name}" 기기가 이 PC에 아무도 로그인하지 않았을 때에도 접속하게 합니다. 이어서 관리자 권한 확인(UAC)과 대상 기기를 보여 주는 확인 창이 뜹니다.`,
    logonAccessRefreshMessage:
      "로그아웃 상태 접속 설정을 지금의 기기 목록 · 릴레이에 맞춥니다. 이어서 관리자 권한 확인(UAC)과 대상 기기를 보여 주는 확인 창이 뜹니다.",
    logonAccessContinue: "계속",
    logonAccessDisableTitle: "로그아웃 상태 접속 서비스 지우기",
    logonAccessDisableMessage:
      "로그아웃 상태에서 접속할 기기가 더 없습니다. 이 PC에서 그 서비스도 지울까요? 관리자 권한 확인(UAC)이 뜹니다. 지우지 않아도 어떤 기기도 로그아웃 상태에서는 접속할 수 없습니다.",
    logonAccessDisableConfirm: "서비스 지우기",
    logonLeaseState: koLogonLeaseState,
    logonNotice: {
      serviceMissing: "로그아웃 상태에서 접속할 기기를 켜 두었지만 서비스가 설치돼 있지 않습니다.",
      startDisabled: "업데이트 설치가 끝까지 가지 못해 로그아웃 상태 접속 서비스가 꺼진 채 남았습니다.",
      copyMissing: "로그아웃 상태 접속 설정이 비어 있습니다(받기를 껐거나 설정이 지워졌습니다).",
      keyChanged: "이 PC의 원격 키가 바뀌어 로그아웃 상태 접속을 껐습니다.",
      copyStale: "로그아웃 상태 접속 설정이 지금의 기기 목록 · 릴레이와 다릅니다.",
    } satisfies Record<Exclude<RemoteLogonServiceNotice, "none">, string>,
    logonNoticeAction: {
      enable: "다시 켜기",
      refresh: "다시 맞추기",
      disable: "끄기",
    } satisfies Record<RemoteLogonAccessAction, string>,
  },
  addDevice: {
    title: "기기 추가",
    intro:
      "이 PC에 접속을 요청할 수 있는 기기를 등록합니다. 그 기기의 원격 패널에서 뷰어 ID를 복사해 붙여 넣으세요.",
    viewerIdLabel: "뷰어 ID",
    viewerIdPlaceholder: "gpv-rv1:…",
    viewerIdIsHostAddress: "호스트 주소를 넣었습니다 — 등록할 기기의 뷰어 ID(gpv-rv1:…)를 넣으세요",
    viewerIdBadPrefix: "뷰어 ID는 gpv-rv1: 로 시작합니다",
    tailLabel: "ID 끝 12자",
    tailHint: "그 기기의 원격 패널에 보이는 끝 12자와 같은지 확인하세요.",
    nameLabel: "이름",
    namePlaceholder: "예: 집 노트북",
    nameHint: "승인 창과 접속 기록에 이 이름으로 보입니다. 상대가 정하는 이름이 아닙니다.",
    allowControl: "이 기기에 제어(마우스·키보드)를 허용할 수 있게 합니다",
    allowControlHint: "끄면 보기만 허용할 수 있습니다. 켜도 접속할 때마다 승인 창에서 따로 고릅니다.",
    sameWeight: "기기 등록은 SSH 공개키를 authorized_keys 에 넣는 것과 같은 무게입니다.",
    scamWarning:
      "이 창에 무엇을 붙여 넣으라고 요구하는 전화·채팅은 사기입니다. 내 기기의 ID만 넣으세요.",
    add: "추가",
    cancel: "취소",
  },
  approval: {
    title: "원격 접속 요청",
    requestView: (name: string) => `"${name}" 기기가 이 PC의 화면 보기를 요청합니다.`,
    requestControl: (name: string) =>
      `"${name}" 기기가 이 PC의 화면 보기와 제어(마우스·키보드)를 요청합니다.`,
    idTail: (tail: string) => `ID 끝 12자: ${tail}`,
    remaining: (seconds: number) => `${seconds}초 뒤 자동으로 거절됩니다`,
    scamWarning: "이 승인을 요구하는 전화·채팅은 사기입니다.",
    reject: "거절",
    allowView: "보기만 허용",
    allowControl: "제어 허용",
    allowControlWait: (seconds: number) => `제어 허용 (${seconds})`,
    controlNotAllowed: "이 기기는 설정에서 제어 허용이 꺼져 있습니다",
    controlIncludes: "[제어 허용]은 마우스·키보드 조작과 파일 보내기·받기를 허락합니다.",
    rememberControl: "다음부터 이 기기는 묻지 않고 바로 허용",
    rememberControlHint: "[제어 허용]을 누를 때만 적용됩니다. 설정 › 원격의 기기 목록에서 끌 수 있습니다.",
  },
  // 뷰어 창(라벨 "remote-viewer-<n>") — 접속한 원격 PC 의 화면을 보고 조작하는 창. 접속마다 탭 하나.
  viewer: {
    bootstrapFailed: (error: string) => `원격 창을 준비하지 못했습니다 — ${error}`,
    connecting: (name: string) => `${name}에 연결하는 중…`,
    awaitingApproval: (name: string) => `${name}에서 승인을 기다리는 중…`,
    awaitingApprovalHint: "원격 PC 화면에 승인 창이 떠 있습니다. 그쪽에서 허용해야 화면이 보입니다.",
    requestedPermission: (want: RemotePermission) => `요청한 권한: ${koPermission(want)}`,
    waitingForVideo: "화면을 기다리는 중…",
    screenRecovering: "화면을 다시 받는 중…",
    permission: koPermission,
    permissionTitle: (permission: RemotePermission) => {
      switch (permission) {
        case "view":
          return "보기 전용 — 마우스·키보드 입력은 전달되지 않습니다";
        case "control":
          return "제어 — 화면을 클릭한 뒤의 마우스·키보드 입력이 원격 PC로 전달됩니다";
        default: {
          const never: never = permission;
          return String(never);
        }
      }
    },
    pathUnknown: "경로 확인 중",
    pathLine: (path: RemoteConnectionPath, rttMs: number) => `${koPath(path)} · ${fmtInt(rttMs)}ms`,
    pathTitle: (path: RemoteConnectionPath) => {
      switch (path) {
        case "direct":
          return "두 PC가 직접 연결돼 있습니다. 숫자는 왕복 지연입니다.";
        case "relayed":
          return "원격 PC의 릴레이 서버가 암호화된 데이터를 중계하고 있습니다. 숫자는 왕복 지연입니다.";
        default: {
          const never: never = path;
          return String(never);
        }
      }
    },
    appRttTitle: (rttMs: number) => `원격 PC 앱까지의 응답 왕복: ${fmtInt(rttMs)}ms`,
    statsToggleTitle: "누르면 fps · 전송량 · 화질 단 같은 자세한 수치를 펼치거나 접습니다",
    linkUnstable: "연결 불안정",
    linkUnstableTitle:
      "원격 PC에서 2.5초 넘게 아무 응답이 없습니다. 연결은 끊지 않고 기다립니다 — 망이 돌아오면 이 표시가 사라지고, 30초 동안 응답이 없으면 연결이 끊깁니다.",
    videoStatsLine: (stats: RemoteVideoStats) => remoteVideoStatsLine(stats, "디코드", "밀림"),
    inputEchoLine: (medianMs: number) => `입력 ${Math.round(medianMs)}ms`,
    inputEchoTitle: (medianMs: number, maxMs: number, count: number) =>
      `입력한 뒤 화면이 바뀌어 그려지기까지 — 최근 10초의 중앙값 / 최댓값: ${Math.round(medianMs)} / ${Math.round(maxMs)}ms (표본 ${fmtInt(count)}개)`,
    videoStatsTitle:
      "코덱: stc1(자체 화면 코덱, Super Tokki Codec) · stc2 · stc3(그 코덱의 동영상용 · 느린 회선용 프로필 — [화면] 단계에 따라 씁니다) 또는 H.264(옛 버전 원격 PC · 화면 코덱이 실패했을 때) · fps: 1초에 그린 화면 수(화면이 멈춰 있으면 원격 PC가 보내지 않아 낮게 나옵니다) · 받은 데이터량 · 영상 크기(원격 PC가 화질 단을 내리거나 [화면] 단계가 줄여 보내면 작아집니다) · 디코드: 받아서 그리기까지 · 밀림: 이 접속에서 가장 빨랐던 장보다 늦게 그려진 시간의 평균/최대(원격 PC의 인코딩 대기 · 망 · 디코드 포함)",
    qualityLine: (rung: number, boost: boolean, encoderFallback: string | null) =>
      `단 ${rung}${boost ? "+" : ""}${encoderFallback ? ` · ${encoderFallback}` : ""}`,
    qualityTitle:
      "단: 원격 PC가 고른 화질 단(0이 가장 높고, 망이 밀리면 숫자가 커집니다) · +: 직접 연결이라 최고 비트레이트를 두 배로 쓰는 중 · 인코더 이름은 원격 PC가 다른 인코더로 내려갔을 때만 보입니다",
    displayLabel: "모니터",
    displayOption: (index: number, display: RemoteDisplay) =>
      `모니터 ${index} · ${display.width}×${display.height}${display.primary ? " (주 모니터)" : ""}`,
    displayPickerTitle: "보는 모니터를 고릅니다",
    displayCardShowing: "보는 중",
    displayCardNoPicture: "미리보기 없음",
    displayCardNewWindow: "새 창",
    displayCardNewWindowTitle: "이 모니터를 새 창에서 같이 봅니다",
    viewWindowTitle: (hostName: string, displayNumber: number) => `${hostName} · 모니터 ${displayNumber}`,
    viewWindowWaiting: "원격 PC 의 화면을 기다리는 중…",
    viewWindowSilent:
      "원격 PC 에서 화면이 오지 않습니다 — 원격 PC 의 Gitpervisor 가 이 기능이 생기기 전의 판이면 다른 모니터를 새 창으로 볼 수 없습니다. 원격 PC 를 업데이트해 주세요.",
    viewWindowEnded: "이 모니터 창은 끝났습니다 — 원격 PC 가 이 모니터를 더 보내지 않습니다(주 화면이 이 모니터를 골랐거나, 모니터 구성이 바뀌었거나, 원격 PC가 이 모니터를 보낼 수 없습니다 — 주 창의 알림을 보세요).",
    viewWindowReopen: "다시 보기",
    viewWindowAttachFailed: (error: string) => `이 모니터 창을 열지 못했습니다: ${error}`,
    viewWindowScreenCodecGaveUp: (giveUp: RemoteScreenGiveUp) =>
      giveUp.loadDetail !== null
        ? koScreenCodecLoadFailed(giveUp.loadDetail)
        : `이 모니터 창을 풀지 못했습니다 — [다시 보기]를 누르세요. (${koScreenFailureSummary(giveUp.summary)})`,
    viewWindowNeedsH264:
      "원격 PC 가 이 모니터를 H.264 로 보내는데, 이 PC 에는 H.264 디코더가 없습니다. 원격 PC 의 Gitpervisor 가 옛 버전이면 업데이트하세요.",
    pause: "일시정지",
    pauseTitle: "화면 받기를 멈춥니다 — 원격 PC의 화면 캡쳐도 멈추고 입력도 전달되지 않습니다",
    resume: "다시 보기",
    resumeTitle: "화면을 다시 받습니다",
    secureAttention: "Ctrl+Alt+Del",
    secureAttentionTitle: "원격 PC에 Ctrl+Alt+Del을 보냅니다(Windows 원격 PC, 설치본)",
    hangulToggle: "한/영",
    hangulToggleTitle: "원격 PC의 한/영 입력을 바꿉니다 — 내 키보드의 한/영 키가 원격 PC에서 안 먹을 때 씁니다",
    screenProfileLabel: "화면 보내는 방식",
    screenProfileTextFirst: "글자 우선",
    screenProfileVideoSharp: "동영상 선명 · 1080p",
    screenProfileVideoSmooth: "동영상 부드럽게 · 720p",
    screenProfileSlowLink: "느린 회선 · 720p",
    screenProfileTitle: (profile: RemoteScreenProfile, now: { width: number; height: number } | null) => {
      const what = ((): string => {
        switch (profile) {
          case "textFirst":
            return "글자 · 문서가 가장 선명합니다 — 원격 화면을 원래 크기로, 바뀐 곳만 보냅니다(초당 60장까지).";
          case "videoSharp":
            return "동영상용 — 1080p 만큼의 화소로 줄여 초당 30장까지 보냅니다. 원격 화면이 1080p 보다 크면 글자가 흐려집니다.";
          case "videoSmooth":
            return "동영상 · 게임용 — 720p 만큼으로 줄여 초당 60장까지 보냅니다. 움직임이 가장 매끄럽고 글자는 흐립니다.";
          case "slowLink":
            return "회선이 느릴 때 — 720p 만큼으로 줄여 초당 20장까지 보냅니다. 글자는 흐립니다. 원격 PC의 Gitpervisor가 옛 버전이면 432p로 옵니다.";
          default: {
            const unreachable: never = profile;
            return unreachable;
          }
        }
      })();
      return now ? `${what} 지금 ${now.width}×${now.height}.` : what;
    },
    screenProfileH264Fallback: "H.264 로 받는 중",
    screenProfileH264FallbackTitle:
      "화면 코덱이 거듭 실패해 지금은 H.264 로 받고 있습니다 — 단계를 고르면 화면 코덱으로 돌아갑니다.",
    screenRefresh: "새로 고침",
    screenRefreshTitle: "화면 전체를 더 선명하게 다시 받습니다 — 흐릿하게 남은 곳이 있을 때 누르세요",
    scaleLabel: "화면 배율",
    scaleTitle:
      "창에 맞춤: 창 크기에 맞춰 줄이거나 늘립니다 · 100%: 받은 영상의 화소 하나를 이 화면의 화소 하나로 그립니다(원격 PC가 화질 단을 내리면 받은 영상도 작아집니다) · 창보다 크면 스크롤바로 옮겨 봅니다",
    scaleFit: "창에 맞춤",
    scalePercent: (percent: number) => (percent === 100 ? "100% (원본)" : `${percent}%`),
    snapshotTitle: "지금 보이는 원격 화면을 이미지로 클립보드에 복사합니다",
    snapshotCopiedTitle: "원격 화면을 이미지로 복사했습니다",
    snapshotFailedTitle: "원격 화면을 복사하지 못했습니다",
    snapshotSaveTitle: "지금 보이는 원격 화면을 PNG 파일로 저장합니다",
    snapshotSavedTitle: "원격 화면을 파일로 저장했습니다",
    snapshotSaveFailedTitle: "원격 화면을 저장하지 못했습니다",
    cursorLabel: "커서 모양",
    cursorTitle:
      "원격 화면 위에서 보이는 내 마우스 커서 모양입니다 — 원격 모양: 원격 PC 의 커서 모양을 따릅니다(I빔 · 손 등, 원격 PC 가 보내지 않으면 화살표) · 화살표 · 점: 작은 점(원격 화면의 커서가 가려지지 않습니다). 원격 모양에서는 원격 화면에 커서를 그리지 않아 그 PC 앞 사람이 움직이는 커서가 보이지 않습니다 — 그것을 봐야 하면 작은 점을 고르세요. 창을 닫으면 처음(원격 모양)으로 돌아갑니다",
    cursorRemote: "원격 모양",
    cursorArrow: "화살표",
    cursorDot: "작은 점",
    fullscreenEnterTitle: "전체 화면으로 봅니다 — 탭 줄은 화면 위쪽 가장자리에 마우스를 잠깐 대면 나타납니다",
    fullscreenExitTitle: "전체 화면을 끝냅니다",
    clipboardSync: "클립보드",
    clipboardSyncOnTitle:
      "클립보드 공유 켜짐 — 이 창을 보고 있는 동안 복사한 텍스트가 원격 PC와 서로 오갑니다. 누르면 이 탭의 공유를 끕니다",
    clipboardSyncOffTitle: "클립보드 공유 꺼짐 — 누르면 이 탭에서 복사한 텍스트를 원격 PC와 주고받습니다",
    lockNow: "잠그기",
    lockNowTitle: "원격 PC를 지금 잠급니다 — 다시 쓰려면 그 PC의 암호를 입력해야 합니다",
    lockOnEnd: "끝나면 잠그기",
    lockOnEndOnTitle: "끝나면 잠그기 켜짐 — 이 접속이 어떻게 끝나든(망 끊김 포함) 원격 PC를 잠급니다. 누르면 끕니다",
    lockOnEndOffTitle: "끝나면 잠그기 꺼짐 — 누르면 이 접속이 끝날 때 원격 PC를 잠급니다(이번 접속에만)",
    displayModeLabel: "해상도",
    displayModeHint: "세션이 끝나면 원래 해상도로 돌아갑니다",
    files: "파일",
    filesTitle: (availability: RemoteViewerFilesAvailability) => {
      switch (availability) {
        case "ready":
          return "원격 PC의 폴더를 탐색하고 파일을 보내고 받는 창을 엽니다";
        case "viewOnly":
          return "보기 전용 세션에서는 파일을 주고받을 수 없습니다 — 제어 권한으로 접속해야 합니다";
        case "unsupported":
          return "원격 PC의 앱이 파일 전송을 지원하지 않습니다 — 그쪽 앱을 업데이트하세요";
        default: {
          const never: never = availability;
          return String(never);
        }
      }
    },
    clipboardTooLarge: (bytes: number) =>
      `복사한 텍스트가 너무 커서(${fmtInt(Math.ceil(bytes / 1024))}KB) 원격 PC로 보내지 않았습니다 — 최대 128KB까지 보냅니다.`,
    pausedOverlay: "일시정지됨",
    disconnect: "끊기",
    hostNotice: koHostNotice,
    noticeDismiss: "알림 닫기",
    loweredToView: "원격 PC가 이 연결을 보기 전용으로 바꿨습니다 — 화면만 보이고 조작 · 클립보드 · 파일은 막힙니다",
    endedTitle: "원격 접속이 끊겼습니다",
    endReason: koViewerEndReason,
    reconnect: "다시 접속",
    reconnectHint: "다시 접속하면 원격 PC에서 승인을 다시 받아야 합니다.",
    autoReconnectIn: (seconds: number, attempt: number) => `연결이 끊겼습니다 — ${seconds}초 뒤 다시 접속합니다 (${attempt}번째)`,
    autoReconnectNow: (attempt: number) => `다시 접속하는 중… (${attempt}번째)`,
    autoReconnectCancel: "취소",
    handoverReconnecting: (attempt: number) => `원격 PC 사용자 앱으로 넘겨받는 중… (${attempt}번째 접속 시도)`,
    handoverGaveUp: "원격 PC 사용자 앱으로 넘겨받지 못했습니다 — 2분 안에 이어지지 않았거나 원격 PC가 접속을 거절했습니다.",
    hostRestartReconnecting: (attempt: number) => `원격 PC가 꺼지거나 다시 시작하는 중입니다 — 다시 켜지면 이어서 접속합니다… (${attempt}번째 접속 시도)`,
    hostRestartGaveUp: "원격 PC가 2분 안에 다시 켜지지 않았습니다 — 켜진 뒤 [다시 접속]을 누르세요.",
    handingOverOverlay: "원격 PC가 사용자 데스크톱으로 넘겨받는 중…",
    close: "닫기",
    tabsLabel: "원격 접속 탭",
    closeTab: "탭 닫기",
    closeTabTitle: (name: string) => `${name} 탭 닫기 — 그 접속을 끊습니다`,
    moveTabToNewWindow: "새 창으로 띄우기",
  },
};

export const remoteText = defineText(ko, {
  en: {
    button: "Remote",
    buttonTitle: "Remote — view and control another PC, or let another PC connect to this one",
    buttonSessionTitle: (name, permission) =>
      `A remote session is active on this PC — ${name} · ${enPermission(permission)}`,
    copy: "Copy",
    copied: "Copied",
    retry: "Retry",
    loading: "Loading…",
    loadFailed: (error) => `Could not load — ${error}`,
    actionFailed: (error) => `Could not complete — ${error}`,
    neverConnected: "Never connected",
    lastConnected: (when) => `Last connected ${when}`,
    panicStopHint: "Press Ctrl+Alt+Shift+F12 anywhere to disconnect at once",
    sessionDowngrade: "View only",
    sessionDowngradeTitle:
      "Switch this connection to view only — the other side's control, clipboard and files are blocked at once. To control again, disconnect and approve a new connection",
    sessionDisplayModeChanged: (from, to) => `Resolution changed: ${modeText(from)} → ${modeText(to)}`,
    closeConfirmHostingTitle: "A remote session is active",
    closeConfirmHosting: (n) =>
      `${n} ${plural(n, "device is", "devices are")} connected to this PC remotely. Closing ends the connection.`,
    controlWeight:
      "Allowing control = full access to this account. The other side can plant a way to keep getting into this PC. Allow it only for your own devices.",
    auditLine: enAuditLine,
    panel: {
      thisPcHeading: "This PC",
      receiveOff: "Receiving is off — other PCs cannot connect to this PC",
      receiveListening: "Receiving — registered devices can request a connection",
      receiveNotListening: "Receiving is on but not working right now",
      receiveUnavailable: "Can't receive in this run",
      enableInSettings: "Turn on in Settings",
      thisPcAddressLabel: "This PC's host address",
      thisPcAddressMissing:
        "No host address yet — set a relay URL and turn on receiving in Settings to create one",
      sessionActive: (name, permission) => `Connected: ${name} · ${enPermission(permission)}`,
      sessionStop: "Disconnect",
      connectHeading: "Connect to a remote PC",
      addressPlaceholder: "Paste a host address (gpv-rh1:…)",
      namePlaceholder: "Name for that PC",
      connect: "Connect",
      addressIsViewerId: "This is a viewer ID — paste the host address (gpv-rh1:…) of the PC to connect to",
      addressBadPrefix: "A host address starts with gpv-rh1:",
      savedHeading: "Saved PCs",
      savedEmpty: "No saved PCs",
      savedConnectTitle: (name) => `Connect to ${name} — the remote screen opens as a tab`,
      rename: "Rename",
      renameEmpty: "Enter a name",
      editRelay: "Edit relay URL",
      editRelayLabel: "Change this when the other side moved its relay server (https://…, up to 2, space-separated)",
      relayInvalid: "Enter 1 or 2 addresses starting with https://",
      save: "Save",
      forget: "Delete",
      forgetTitle: "Delete saved PC",
      forgetMessage: (name) =>
        `Deletes the saved PC "${name}". To connect again you will need to paste its host address again.`,
      viewerIdHeading: "My viewer ID",
      viewerIdHint: "Enter this under Settings › Remote desktop › Add device on the PC you want to connect to. It is not a secret.",
      viewerIdTail: (tail) => `Last 12 characters: ${tail}`,
      openSettings: "Remote settings",
      fileAuditHeading: "File history",
      fileAuditShow: "Show recent file history",
      fileAuditHide: "Hide",
      fileAuditHint: "Files other PCs took from, put on, or changed on this PC through the remote file window (newest first).",
      fileAuditEmpty: "No history",
      fileAuditFailed: "failed",
      fileAuditOps: {
        download: "Taken",
        upload: "Put",
        mkdir: "New folder",
        rename: "Renamed",
        trash: "To trash",
        zip: "Zipped",
        unknown: "Other",
      },
    },
    settings: {
      heading: "Receive remote connections",
      intro:
        "Lets another PC with this app view and control this PC's screen. Only devices registered here can request a connection, and every connection must be approved on this PC. Nothing needs to be turned on to connect to other PCs — use the Remote button in the title bar.",
      enabled: "Receive remote connections",
      statusOff: "Off",
      statusListening: "Receiving",
      statusNotListening: "On, but not receiving",
      statusUnavailable: "Not receiving — unavailable in this run",
      relayState: enRelayState,
      publicAddressKnown: "Public address confirmed",
      publicAddressUnknown: "Public address not confirmed — the connection may be relayed instead of direct",
      sessionLine: (name, permission, path) =>
        [`Connected: ${name}`, enPermission(permission), ...(path ? [enPath(path)] : [])].join(" · "),
      sessionStop: "Disconnect",
      relayLabel: "My relay URL",
      relayHint:
        "The relay server address other PCs use to find this PC. It starts with a public relay (n0); replace it if you run your own relay (https://…, usually 1 · 2 separated by a space only while moving servers). If empty, this PC cannot be reached remotely.",
      relayInvalid: "Enter up to 2 addresses starting with https://",
      relayApply: "Apply",
      idleLabel: "Disconnect after no input (minutes)",
      idleHint:
        "This PC ends a control session after this many minutes without keyboard or mouse input. 0 = off. View-only sessions are never ended. During a remote session, and for 10 minutes after a control session ends, it can only be lowered, not raised or turned off.",
      idleInvalid: (max) => `Enter a whole number from 0 to ${max}`,
      portMapping: "Ask the router to open a port (UPnP · NAT-PMP · PCP)",
      portMappingOn: "Ask",
      portMappingHint:
        "Asks this PC's router to open an outside port so devices behind strict routers (symmetric NAT) can still connect directly. The router must support it, and it has no effect behind carrier-grade NAT (CGNAT). Unregistered devices reaching the open port are dropped before connecting. During a remote session, and for 10 minutes after a control session ends, it can only be turned off, not on.",
      addressLabel: "This PC's host address",
      addressHint: "Paste this into the Remote panel of the device that will connect to this PC. It is not a secret.",
      addressMissing: "Created once you set a relay URL and turn on receiving",
      allowlistLabel: "Relay allowlist line",
      allowlistHint:
        "If your relay uses an allowlist, put this line in the relay configuration and restart the relay. It contains the IDs of this PC and every registered device.",
      peersHeading: "Devices that can connect to this PC",
      peersEmpty: "No registered devices — an unregistered device cannot even request a connection",
      addDevice: "Add device",
      peerAllowControl: "Allow control",
      peerAllowControlTitle:
        "When off, this device can only be allowed to view. When on, you still choose in the approval dialog on every connection.",
      peerAutoApprove: "Connect without approval",
      peerAutoApproveTitle:
        "When on, this device starts viewing and controlling right away without the approval dialog. If you lose that device, it can be used to control this PC. Only available when control is allowed, and it cannot be turned on during a remote session or for 10 minutes after a control session ends. When turned off, the approval dialog returns from the next connection.",
      peerIdTail: (tail) => `ID ends with ${tail}`,
      peerRename: "Rename",
      peerRenameEmpty: "Enter a name",
      peerRemove: "Delete",
      peerRemoveTitle: "Delete device",
      peerRemoveMessage: (name) =>
        `Deletes the device "${name}". If it is connected now, it is disconnected immediately. If your relay uses an allowlist, remove this device's ID from the relay configuration too.`,
      auditHeading: "Connection history",
      auditEmpty: "No history",
      limitsHeading: "Good to know",
      limitViewLeaks: "Even with view only, everything on screen is transmitted (including terminals and DB passwords).",
      limitTraces: "A side that was allowed control can erase this PC's connection history and session indicator.",
      limitCommon:
        "Only one device connects at a time and only one monitor is shown. After a disconnect, approval is needed again. This PC cannot be reached while asleep or without a relay.",
      limitWindows:
        "Windows: windows running as administrator, UAC prompts and the lock screen are shown and controllable (installed version only). Ctrl+Alt+Del is sent with the toolbar button. The sign-in screen after signing out is shown only for devices with 'Access while signed out' turned on.",
      limitMac:
        "macOS: the first time you receive a connection, Screen Recording and Accessibility permissions must be granted at this PC.",
      limitLinux:
        "Linux: in a Wayland session (GNOME — the Ubuntu default) the first connection opens a screen sharing dialog on this PC — turn on \"Allow Remote Interaction\" there and press Share (the choice is remembered). An X11 (Xorg) session receives without that dialog.",
      logonAccess: "Access while signed out",
      logonAccessTitle:
        "When on, this device can see and control the sign-in screen even when no one is signed in to this PC (after signing out or restarting). Turning it on or re-applying shows an administrator prompt (UAC) once. This PC cannot be reached while asleep.",
      logonAccessNeedsAutoApprove: "Turn on Allow control and Connect without approval first",
      logonAccessMacPending: "Access to the macOS login window is in preparation",
      logonAccessLinux:
        "Linux does not allow access to the sign-in screen — with automatic login and screen locking, the lock screen can be unlocked remotely (planned)",
      logonAccessUacTitle: "Access while signed out",
      logonAccessEnableMessage: (name) =>
        `Lets the device "${name}" connect even when no one is signed in to this PC. An administrator prompt (UAC) and a confirmation listing the devices follow.`,
      logonAccessRefreshMessage:
        "Brings the access-while-signed-out setting in line with the current devices and relay. An administrator prompt (UAC) and a confirmation listing the devices follow.",
      logonAccessContinue: "Continue",
      logonAccessDisableTitle: "Remove the access-while-signed-out service",
      logonAccessDisableMessage:
        "No device is left that may connect while signed out. Remove that service from this PC too? An administrator prompt (UAC) follows. Even if you keep it, no device can connect while signed out.",
      logonAccessDisableConfirm: "Remove service",
      logonLeaseState: enLogonLeaseState,
      logonNotice: {
        serviceMissing: "Devices are set to connect while signed out, but the service is not installed.",
        startDisabled: "An update did not finish installing, so the access-while-signed-out service was left turned off.",
        copyMissing: "The access-while-signed-out setting is empty (receiving was turned off or the setting was removed).",
        keyChanged: "This PC's remote key changed, so access while signed out was turned off.",
        copyStale: "The access-while-signed-out setting differs from the current devices and relay.",
      },
      logonNoticeAction: {
        enable: "Turn on again",
        refresh: "Re-apply",
        disable: "Turn off",
      },
    },
    addDevice: {
      title: "Add device",
      intro:
        "Registers a device that may request a connection to this PC. Copy the viewer ID from that device's Remote panel and paste it here.",
      viewerIdLabel: "Viewer ID",
      viewerIdPlaceholder: "gpv-rv1:…",
      viewerIdIsHostAddress: "This is a host address — paste the viewer ID (gpv-rv1:…) of the device to register",
      viewerIdBadPrefix: "A viewer ID starts with gpv-rv1:",
      tailLabel: "Last 12 characters of the ID",
      tailHint: "Check that they match the last 12 characters shown in that device's Remote panel.",
      nameLabel: "Name",
      namePlaceholder: "e.g. Home laptop",
      nameHint: "Shown in the approval dialog and connection history. The other side does not choose this name.",
      allowControl: "Let this device be allowed to control (mouse and keyboard)",
      allowControlHint: "When off, only viewing can be allowed. When on, you still choose in the approval dialog on every connection.",
      sameWeight: "Registering a device carries the same weight as adding an SSH public key to authorized_keys.",
      scamWarning:
        "A phone call or chat asking you to paste something into this dialog is a scam. Enter only the ID of your own device.",
      add: "Add",
      cancel: "Cancel",
    },
    approval: {
      title: "Remote connection request",
      requestView: (name) => `The device "${name}" asks to view this PC's screen.`,
      requestControl: (name) =>
        `The device "${name}" asks to view and control (mouse and keyboard) this PC.`,
      idTail: (tail) => `ID ends with: ${tail}`,
      remaining: (seconds) => `Rejected automatically in ${seconds}s`,
      scamWarning: "A phone call or chat asking you to approve this is a scam.",
      reject: "Reject",
      allowView: "Allow view only",
      allowControl: "Allow control",
      allowControlWait: (seconds) => `Allow control (${seconds})`,
      controlNotAllowed: "Control is turned off for this device in Settings",
      controlIncludes: "[Allow control] allows mouse and keyboard control and sending and receiving files.",
      rememberControl: "From now on, allow this device right away without asking",
      rememberControlHint: "Applies only when you press [Allow control]. You can turn it off in the device list under Settings › Remote.",
    },
    viewer: {
      bootstrapFailed: (error) => `Could not prepare the remote window — ${error}`,
      connecting: (name) => `Connecting to ${name}…`,
      awaitingApproval: (name) => `Waiting for approval on ${name}…`,
      awaitingApprovalHint:
        "An approval dialog is showing on the remote PC. The screen appears once it is allowed there.",
      requestedPermission: (want) => `Requested permission: ${enPermission(want)}`,
      waitingForVideo: "Waiting for the screen…",
      screenRecovering: "Receiving the screen again…",
      permission: enPermission,
      permissionTitle: (permission) => {
        switch (permission) {
          case "view":
            return "View only — mouse and keyboard input is not delivered";
          case "control":
            return "Control — after you click the screen, mouse and keyboard input goes to the remote PC";
          default: {
            const never: never = permission;
            return String(never);
          }
        }
      },
      pathUnknown: "Checking route",
      pathLine: (path, rttMs) => `${enPath(path)} · ${fmtInt(rttMs)} ms`,
      pathTitle: (path) => {
        switch (path) {
          case "direct":
            return "The two PCs are connected directly. The number is the round-trip delay.";
          case "relayed":
            return "The remote PC's relay server is relaying the encrypted data. The number is the round-trip delay.";
          default: {
            const never: never = path;
            return String(never);
          }
        }
      },
      appRttTitle: (rttMs) => `Round trip to the app on the remote PC: ${fmtInt(rttMs)} ms`,
      statsToggleTitle: "Click to show or hide detailed figures such as fps, bitrate and quality step",
      linkUnstable: "Unstable connection",
      linkUnstableTitle:
        "Nothing has come from the remote PC for over 2.5 s. The connection is kept while waiting — this goes away when the network comes back, and the connection ends after 30 s without a reply.",
      videoStatsLine: (stats) => remoteVideoStatsLine(stats, "decode", "lag"),
      inputEchoLine: (medianMs) => `input ${Math.round(medianMs)}ms`,
      inputEchoTitle: (medianMs, maxMs, count) =>
        `From input to the changed screen being drawn — median / maximum over the last 10 s: ${Math.round(medianMs)} / ${Math.round(maxMs)}ms (${fmtInt(count)} ${plural(count, "sample", "samples")})`,
      videoStatsTitle:
        "codec: stc1 (our screen codec, Super Tokki Codec), stc2 and stc3 (its profiles for video and for slow connections — used depending on the [Screen] setting) or H.264 (older remote PC, or after the screen codec failed) · fps: frames drawn per second (low while the screen is still — the remote PC sends nothing then) · data received · picture size (smaller when the remote PC lowers its quality step or the [Screen] setting scales it down) · decode: from receiving to drawing · lag: average/maximum of how much later than the fastest frame of this connection a frame was drawn (includes encoding wait, network and decode on both sides)",
      qualityLine: (rung, boost, encoderFallback) => `step ${rung}${boost ? "+" : ""}${encoderFallback ? ` · ${encoderFallback}` : ""}`,
      qualityTitle:
        "step: the quality step the remote PC chose (0 is the highest; the number grows when the network backs up) · +: direct connection, using double the top bitrate · the encoder name shows only when the remote PC fell back to another encoder",
      displayLabel: "Monitor",
      displayOption: (index, display) =>
        `Monitor ${index} · ${display.width}×${display.height}${display.primary ? " (primary)" : ""}`,
      displayPickerTitle: "Choose the monitor to view",
      displayCardShowing: "Viewing",
      displayCardNoPicture: "No preview",
      displayCardNewWindow: "New window",
      displayCardNewWindowTitle: "Also view this monitor in a new window",
      viewWindowTitle: (hostName, displayNumber) => `${hostName} · display ${displayNumber}`,
      viewWindowWaiting: "Waiting for the remote PC's screen…",
      viewWindowSilent:
        "The remote PC is not sending this screen — if Gitpervisor on the remote PC is a version from before this feature, it cannot show other monitors in a new window. Please update the remote PC.",
      viewWindowEnded: "This display window has ended — the remote PC no longer sends this monitor (the main view chose it, the monitors changed, or the remote PC cannot send it — see the notice in the main window).",
      viewWindowReopen: "View again",
      viewWindowAttachFailed: (error) => `Could not open this display window: ${error}`,
      viewWindowScreenCodecGaveUp: (giveUp) =>
        giveUp.loadDetail !== null
          ? enScreenCodecLoadFailed(giveUp.loadDetail)
          : `This display window could not be decoded — press [View again]. (${enScreenFailureSummary(giveUp.summary)})`,
      viewWindowNeedsH264: "The remote PC sends this monitor as H.264, which this PC cannot decode. If the remote PC runs an older Gitpervisor, update it.",
      pause: "Pause",
      pauseTitle: "Stop receiving the screen — screen capture on the remote PC stops and input is not delivered",
      resume: "Resume",
      resumeTitle: "Receive the screen again",
      secureAttention: "Ctrl+Alt+Del",
      secureAttentionTitle: "Send Ctrl+Alt+Del to the remote PC (Windows remote PC, installed version)",
      hangulToggle: "Han/Eng",
      hangulToggleTitle: "Switch Korean/English input on the remote PC — use this when your keyboard's Han/Eng key does not work there",
      screenProfileLabel: "How the screen is sent",
      screenProfileTextFirst: "Text first",
      screenProfileVideoSharp: "Video, sharp · 1080p",
      screenProfileVideoSmooth: "Video, smooth · 720p",
      screenProfileSlowLink: "Slow connection · 720p",
      screenProfileTitle: (profile, now) => {
        const what = ((): string => {
          switch (profile) {
            case "textFirst":
              return "Sharpest for text and documents — sends the remote screen at full size, only what changed (up to 60 frames a second).";
            case "videoSharp":
              return "For video — scales down to about 1080p worth of pixels and sends up to 30 frames a second. Text gets blurry if the remote screen is larger than 1080p.";
            case "videoSmooth":
              return "For video and games — scales down to about 720p and sends up to 60 frames a second. Smoothest motion; text is blurry.";
            case "slowLink":
              return "For slow connections — scales down to about 720p and sends up to 20 frames a second. Text is blurry. A remote PC with an older Gitpervisor sends 432p.";
            default: {
              const unreachable: never = profile;
              return unreachable;
            }
          }
        })();
        return now ? `${what} Now ${now.width}×${now.height}.` : what;
      },
      screenProfileH264Fallback: "Receiving as H.264",
      screenProfileH264FallbackTitle:
        "The screen codec kept failing, so the screen is coming as H.264 for now — pick a setting to go back to the screen codec.",
      screenRefresh: "Refresh",
      screenRefreshTitle: "Receive the whole screen again, sharper — press this when some part looks blurry",
      scaleLabel: "Screen scale",
      scaleTitle:
        "Fit to window: shrink or enlarge to the window size · 100%: draw each pixel of the received video as one pixel of this screen (the received video gets smaller when the remote PC lowers its quality step) · when larger than the window, use the scroll bars",
      scaleFit: "Fit to window",
      scalePercent: (percent) => (percent === 100 ? "100% (original)" : `${percent}%`),
      snapshotTitle: "Copy the remote screen as shown now to the clipboard as an image",
      snapshotCopiedTitle: "Copied the remote screen as an image",
      snapshotFailedTitle: "Could not copy the remote screen",
      snapshotSaveTitle: "Save the remote screen as shown now to a PNG file",
      snapshotSavedTitle: "Saved the remote screen to a file",
      snapshotSaveFailedTitle: "Could not save the remote screen",
      cursorLabel: "Cursor shape",
      cursorTitle:
        "The shape of your mouse cursor over the remote screen — Remote shape: follows the remote PC's cursor (I-beam, hand and so on; the arrow if the remote PC does not send one) · Arrow · Dot: a small dot (it does not hide the remote cursor). With the remote shape the remote screen is sent without its cursor, so you do not see the cursor moved by someone at that PC — pick the dot to see it. Closing the window returns it to the remote shape",
      cursorRemote: "Remote shape",
      cursorArrow: "Arrow",
      cursorDot: "Small dot",
      fullscreenEnterTitle: "View full screen — the tab bar appears when you rest the mouse on the top edge of the screen",
      fullscreenExitTitle: "Leave full screen",
      clipboardSync: "Clipboard",
      clipboardSyncOnTitle:
        "Clipboard sharing on — text you copy while this window is in front goes both ways with the remote PC. Click to turn it off for this tab",
      clipboardSyncOffTitle: "Clipboard sharing off — click to exchange copied text with the remote PC in this tab",
      lockNow: "Lock",
      lockNowTitle: "Lock the remote PC now — its password is needed to use it again",
      lockOnEnd: "Lock when done",
      lockOnEndOnTitle: "Lock when done is on — the remote PC is locked however this connection ends (even if the network drops). Click to turn it off",
      lockOnEndOffTitle: "Lock when done is off — click to lock the remote PC when this connection ends (this connection only)",
      displayModeLabel: "Resolution",
      displayModeHint: "The original resolution comes back when the session ends",
      files: "Files",
      filesTitle: (availability) => {
        switch (availability) {
          case "ready":
            return "Open a window to browse the remote PC's folders and send and receive files";
          case "viewOnly":
            return "Files can't be exchanged in a view-only session — connect with control";
          case "unsupported":
            return "The app on the remote PC does not support file transfer — update the app there";
          default: {
            const never: never = availability;
            return String(never);
          }
        }
      },
      clipboardTooLarge: (bytes) =>
        `The copied text is too large (${fmtInt(Math.ceil(bytes / 1024))} KB) and was not sent to the remote PC — up to 128 KB is sent.`,
      pausedOverlay: "Paused",
      disconnect: "Disconnect",
      hostNotice: enHostNotice,
      noticeDismiss: "Dismiss notice",
      loweredToView: "The remote PC switched this connection to view only — you can see the screen, but control, clipboard and files are blocked",
      endedTitle: "The remote connection ended",
      endReason: enViewerEndReason,
      reconnect: "Reconnect",
      reconnectHint: "Reconnecting requires approval on the remote PC again.",
      autoReconnectIn: (seconds, attempt) => `Connection lost — reconnecting in ${seconds}s (attempt ${attempt})`,
      autoReconnectNow: (attempt) => `Reconnecting… (attempt ${attempt})`,
      autoReconnectCancel: "Cancel",
      handoverReconnecting: (attempt) => `Handing over to the user's app on the remote PC… (connection attempt ${attempt})`,
      handoverGaveUp: "Could not hand over to the user's app on the remote PC — it did not resume within 2 minutes or the remote PC refused the connection.",
      hostRestartReconnecting: (attempt) => `The remote PC is shutting down or restarting — the connection resumes when it is back… (connection attempt ${attempt})`,
      hostRestartGaveUp: "The remote PC did not come back within 2 minutes — press [Reconnect] once it is on.",
      handingOverOverlay: "The remote PC is handing over to the user's desktop…",
      close: "Close",
      tabsLabel: "Remote sessions",
      closeTab: "Close tab",
      closeTabTitle: (name) => `Close ${name} — disconnects that session`,
      moveTabToNewWindow: "Open in new window",
    },
  },
});
