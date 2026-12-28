// 탭의 [화면] 단계(DOCS/remote-screen-codec-design.md §7)와 H.264 안전망을 호스트에 맞춘다. remote_viewer_screen_profile 은 뷰어 net
// 대기열이 차 있으면 BUSY 로 실패한다 — 장마다 가는 요청 · 입력 묶음이 대기열을 채운 순간이면 고르기와 호스트가 어긋난 채 남고, stc 를
// 포기한 뒤라면 화면이 멎는다. 그래서 실패하면 맞을 때까지 다시 보낸다. 늘 **지금** 바라는 값을 보내므로 늦게 닿아도 되돌리지 않고,
// 호스트는 청할 것이 같으면 아무것도 하지 않는다.

import type { RemoteScreenProfile } from "./ipc";

export const REMOTE_SCREEN_PROFILES: readonly RemoteScreenProfile[] = ["textFirst", "videoSharp", "videoSmooth", "slowLink"];

/** 원격 PC 에서 [화면] 단계가 듣는 와이어 minor — 그 아래 호스트는 단계를 모르거나(1 까지) 화면 코덱의 이름이 달라(2 = v0.30.0) 원래 크기의 H.264 로
 *  보내므로 고르기를 숨긴다. 이 판의 뷰어도 3 이라 `min(원격 PC, 이 PC) ≥ 3` 은 원격 PC 의 minor 만 보면 된다(Rust `REMOTE_WIRE_MINOR`). */
export const REMOTE_SCREEN_PROFILES_MIN_WIRE_MINOR = 3;

export function remoteScreenProfilesOffered(hostMinor: number): boolean {
  return hostMinor >= REMOTE_SCREEN_PROFILES_MIN_WIRE_MINOR;
}

/** 고르기에 늘어놓을 단계 — 숨기면 null. 단계를 모르는 원격 PC 에도 H.264 안전망 중에는 글자 우선(그 PC 가 보내는 원래 크기) 하나를 내놓는다:
 *  안전망에서 화면 코덱으로 돌아오는 길이 고르기뿐이기 때문이다. */
export function remoteScreenProfileChoices(hostMinor: number, h264Fallback: boolean): readonly RemoteScreenProfile[] | null {
  if (remoteScreenProfilesOffered(hostMinor)) return REMOTE_SCREEN_PROFILES;
  return h264Fallback ? ["textFirst"] : null;
}

/** 안전망 중 고르기가 보이는 값 — 어느 단계와도 달라야 한다. native select 는 값이 **바뀔 때만** change 를 내므로, 고른 단계를 그대로 보이면
 *  그 단계를 다시 골라도 아무 일이 없어 안전망에서 못 나온다. */
export const REMOTE_SCREEN_PROFILE_H264_FALLBACK_VALUE = "h264Fallback";

export function parseRemoteScreenProfile(raw: unknown): RemoteScreenProfile {
  return REMOTE_SCREEN_PROFILES.find((profile) => profile === raw) ?? "textFirst";
}

export const REMOTE_SCREEN_PROFILE_RETRY_MS = 1_000;

export interface RemoteScreenProfileWanted {
  profile: RemoteScreenProfile;
  h264Fallback: boolean;
}

export class RemoteViewerScreenProfileSync {
  private readonly send: (wanted: RemoteScreenProfileWanted) => Promise<void>;
  /** 지금 바라는 값 — 보낼 수 없을 때(접속 전 · 끊김)는 null. */
  private readonly wanted: () => RemoteScreenProfileWanted | null;
  private readonly retryMs: number;
  private retryTimer: ReturnType<typeof setTimeout> | null = null;
  private disposed = false;

  constructor(
    send: (wanted: RemoteScreenProfileWanted) => Promise<void>,
    wanted: () => RemoteScreenProfileWanted | null,
    retryMs = REMOTE_SCREEN_PROFILE_RETRY_MS,
  ) {
    this.send = send;
    this.wanted = wanted;
    this.retryMs = retryMs;
  }

  sync(): void {
    if (this.disposed) return;
    const wanted = this.wanted();
    if (wanted === null) return;
    // 실패 사유는 보내는 쪽(enqueueRemoteViewerCommand)이 이미 남긴다 — 여기는 다시 보낼 때를 잡기만 한다
    this.send(wanted).catch(() => {
      if (this.disposed || this.retryTimer !== null) return;
      this.retryTimer = setTimeout(() => {
        this.retryTimer = null;
        this.sync();
      }, this.retryMs);
    });
  }

  dispose(): void {
    this.disposed = true;
    if (this.retryTimer !== null) clearTimeout(this.retryTimer);
    this.retryTimer = null;
  }
}
