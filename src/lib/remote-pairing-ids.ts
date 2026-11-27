// 페어링 때 사람이 옮기는 두 문자열(DOCS/remote-desktop-design.md §5.1)의 겉모양 검사.
//
// 진짜 해독·검증은 Rust(remote-core)가 한다. 여기서는 **칸을 바꿔 붙여 넣는 실수**(뷰어 ID 칸에 호스트 주소,
// 그 반대)만 입력 단계에서 알려 준다 — 그 실수는 백엔드까지 가면 "형식 오류"로만 보여 원인을 알기 어렵다.

export const REMOTE_VIEWER_ID_PREFIX = "gpv-rv1:";
export const REMOTE_HOST_ADDRESS_PREFIX = "gpv-rh1:";

export type RemotePairingStringKind = "viewerId" | "hostAddress" | "unknown";

export function remotePairingStringKind(text: string): RemotePairingStringKind {
  const t = text.trim();
  if (t.startsWith(REMOTE_VIEWER_ID_PREFIX)) return "viewerId";
  if (t.startsWith(REMOTE_HOST_ADDRESS_PREFIX)) return "hostAddress";
  return "unknown";
}

/** 양쪽 화면에서 눈으로 대조하는 끝 12자(72비트) — 옮기는 경로가 ID를 바꿔치기했는지 가려내는 방어선이다. */
export function remoteIdTail(id: string): string {
  return id.trim().slice(-12);
}

/** 릴레이 URL 입력(공백·쉼표 구분)을 목록으로. 모양 규칙(https·최대 2개)에 어긋나면 null — 최종 검증은 Rust. */
export function parseRemoteRelayUrls(input: string): string[] | null {
  const urls = input.split(/[\s,]+/).filter((u) => u.length > 0);
  if (urls.length > 2) return null;
  return urls.every((u) => u.startsWith("https://") && u.length > "https://".length) ? urls : null;
}
