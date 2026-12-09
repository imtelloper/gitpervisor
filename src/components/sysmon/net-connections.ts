// 리소스 모니터 [네트워크] 탭의 순수 계산 — 행 키 · 변화 비교(TCPView 의 초록/노랑/빨강) · 필터 · 상태 요약.

import type { NetConnection, NetTcpState } from "../../lib/ipc";

export type NetRowMark = "new" | "changed" | "removed" | null;

export interface NetRow {
  key: string;
  c: NetConnection;
  mark: NetRowMark;
}

export interface NetFilter {
  query: string;
  tcp4: boolean;
  tcp6: boolean;
  udp4: boolean;
  udp6: boolean;
  establishedOnly: boolean;
}

/** 같은 소켓이면 갱신 사이에도 같은 키 — 상태는 넣지 않는다(바뀌면 "changed" 로 잡아야 하므로). */
export function netRowKey(c: NetConnection): string {
  return [c.protocol, c.ipVersion, c.localAddr, c.localPort, c.remoteAddr ?? "", c.remotePort ?? "", c.pid ?? ""].join("|");
}

export function formatEndpoint(addr: string | null, port: number | null, ipVersion: 4 | 6): string {
  if (addr == null || port == null) return "*:*";
  return ipVersion === 6 ? `[${addr}]:${port}` : `${addr}:${port}`;
}

/**
 * 이전 회차와 비교해 표시 행을 만든다. 처음 회차(prev 가 null)는 전부 표시 없음 — 열자마자 온통 초록이면 뜻이 없다.
 * 사라진 행은 이번 회차에 한 번만 빨강으로 남긴다.
 */
export function diffNetConnections(prev: readonly NetConnection[] | null, cur: readonly NetConnection[]): NetRow[] {
  const before = new Map<string, NetConnection>();
  for (const c of prev ?? []) before.set(netRowKey(c), c);
  const rows: NetRow[] = [];
  const seen = new Set<string>();
  for (const c of cur) {
    const key = netRowKey(c);
    if (seen.has(key)) continue; // 같은 키가 둘이면(드문 커널 경합) 첫 것만 — React 키 중복을 막는다
    seen.add(key);
    const old = before.get(key);
    const mark: NetRowMark = prev == null ? null : !old ? "new" : old.state !== c.state ? "changed" : null;
    rows.push({ key, c, mark });
  }
  if (prev != null) {
    for (const [key, c] of before) if (!seen.has(key)) rows.push({ key, c, mark: "removed" });
  }
  return rows;
}

/** 원격 주소 → 이름(이름 없음은 null). 아직 묻지 않은 주소는 키가 없다. */
export type NetHostNames = ReadonlyMap<string, string | null>;

export function netRowVisible(c: NetConnection, f: NetFilter, names?: NetHostNames): boolean {
  const proto =
    c.protocol === "tcp" ? (c.ipVersion === 4 ? f.tcp4 : f.tcp6) : c.ipVersion === 4 ? f.udp4 : f.udp6;
  if (!proto) return false;
  if (f.establishedOnly && !(c.protocol === "tcp" && c.state === "established")) return false;
  const q = f.query.trim().toLowerCase();
  if (!q) return true;
  const hay = [
    c.processName ?? "",
    c.pid == null ? "" : String(c.pid),
    c.module ?? "",
    formatEndpoint(c.localAddr, c.localPort, c.ipVersion),
    formatEndpoint(c.remoteAddr, c.remotePort, c.ipVersion),
    (c.remoteAddr != null && names?.get(c.remoteAddr)) || "",
  ]
    .join(" ")
    .toLowerCase();
  return hay.includes(q);
}

/** 연결 끊기를 보일 수 있는 행 — ESTABLISHED TCP 만. Windows 는 IPv4 만(OS 에 IPv6 API 가 없다). */
export function netCanClose(c: NetConnection, closeSupported: boolean, windows: boolean): boolean {
  return closeSupported && c.protocol === "tcp" && c.state === "established" && (!windows || c.ipVersion === 4);
}

/** 이름을 물을 원격 주소 — 와일드카드(0.0.0.0 · ::)를 빼고, 이미 답을 받았거나 묻는 중인 것도 뺀다. */
export function netAddrsToResolve(
  conns: readonly NetConnection[],
  names: NetHostNames,
  inflight: ReadonlySet<string>,
): string[] {
  const out = new Set<string>();
  for (const c of conns) {
    const a = c.remoteAddr;
    if (a == null || a === "0.0.0.0" || a === "::" || names.has(a) || inflight.has(a)) continue;
    out.add(a);
  }
  return [...out];
}

/**
 * Whois 로 물을 만한 공인 주소인가 — 백엔드 net_names.rs 의 whois_allowed 와 같은 규칙(메뉴를 미리 끄는 용도이고,
 * 최종 판정은 백엔드가 한다).
 */
export function netIsPublicAddr(addr: string | null): boolean {
  if (addr == null) return false;
  const mapped = /^::ffff:(\d+\.\d+\.\d+\.\d+)$/i.exec(addr);
  if (mapped) return netIsPublicAddr(mapped[1]);
  const v4 = /^(\d+)\.(\d+)\.(\d+)\.(\d+)$/.exec(addr);
  if (v4) {
    const [a, b, c] = [Number(v4[1]), Number(v4[2]), Number(v4[3])];
    return !(
      a === 0 ||
      a === 10 ||
      a === 127 ||
      a >= 224 ||
      (a === 100 && b >= 64 && b <= 127) ||
      (a === 169 && b === 254) ||
      (a === 172 && b >= 16 && b <= 31) ||
      (a === 192 && b === 168) ||
      (a === 192 && b === 0 && c === 2) ||
      (a === 198 && b === 51 && c === 100) ||
      (a === 203 && b === 0 && c === 113)
    );
  }
  if (!addr.includes(":")) return false;
  const lower = addr.toLowerCase();
  if (lower === "::" || lower === "::1") return false;
  const first = lower.startsWith("::") ? 0 : parseInt(lower.split(":")[0], 16);
  if (Number.isNaN(first)) return false;
  const docs = lower.startsWith("2001:db8:") || lower === "2001:db8::";
  return !((first & 0xfe00) === 0xfc00 || (first & 0xffc0) === 0xfe80 || (first & 0xff00) === 0xff00 || first === 0 || docs);
}

/** 하단 요약 — 상태별 개수(TCP 만), 많은 순. */
export function netStateCounts(conns: readonly NetConnection[]): [NetTcpState, number][] {
  const m = new Map<NetTcpState, number>();
  for (const c of conns) if (c.state) m.set(c.state, (m.get(c.state) ?? 0) + 1);
  return [...m.entries()].sort((a, b) => b[1] - a[1]);
}
