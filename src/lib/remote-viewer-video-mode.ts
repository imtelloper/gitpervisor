// 탭의 [동영상 모드]를 호스트에 맞춘다. remote_viewer_video_mode 는 뷰어 net 대기열이 차 있으면 BUSY 로 실패한다 — 장마다 가는 요청 ·
// 입력 묶음이 대기열을 채운 순간이면 토글과 호스트가 어긋난 채 남고, gsc 를 포기한 뒤라면 화면이 멎는다. 그래서 실패하면 맞을 때까지
// 다시 보낸다. 늘 **지금** 바라는 값을 보내므로 늦게 닿아도 되돌리지 않고, 호스트는 같은 값이면 아무것도 하지 않는다.

export const REMOTE_VIDEO_MODE_RETRY_MS = 1_000;

export class RemoteViewerVideoModeSync {
  private readonly send: (on: boolean) => Promise<void>;
  /** 지금 바라는 값 — 보낼 수 없을 때(접속 전 · 끊김 · H.264 를 푸는지 아직 모름)는 null. */
  private readonly wanted: () => boolean | null;
  private readonly retryMs: number;
  private retryTimer: ReturnType<typeof setTimeout> | null = null;
  private disposed = false;

  constructor(send: (on: boolean) => Promise<void>, wanted: () => boolean | null, retryMs = REMOTE_VIDEO_MODE_RETRY_MS) {
    this.send = send;
    this.wanted = wanted;
    this.retryMs = retryMs;
  }

  sync(): void {
    if (this.disposed) return;
    const on = this.wanted();
    if (on === null) return;
    // 실패 사유는 보내는 쪽(enqueueRemoteViewerCommand)이 이미 남긴다 — 여기는 다시 보낼 때를 잡기만 한다
    this.send(on).catch(() => {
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
