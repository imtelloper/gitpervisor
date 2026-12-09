import { useEffect, useRef, useState } from "react";

import { errorMessage, ipc } from "../../lib/ipc";
import type { NetConnection } from "../../lib/ipc";
import { useUi } from "../../stores/ui";
import { netAddrsToResolve, type NetHostNames } from "./net-connections";

/** 백엔드 net_resolve_hosts 가 한 번에 받는 주소 수. */
const RESOLVE_CHUNK = 256;

/**
 * [이름 풀기]가 켜져 있으면 화면의 원격 주소 중 아직 모르는 것만 백엔드에 물어 이름을 모은다. 2초 갱신과 따로 돈다 —
 * 느린 DNS 서버에 걸린 주소가 표 갱신을 붙잡지 않게. 백엔드가 3초 안에 못 푼 주소(pending)는 표가 갱신될 때 다시 묻는다.
 * 끄면 모은 이름을 버리지 않는다(다시 켜면 바로 보인다).
 */
export function useNetHostNames(enabled: boolean, conns: readonly NetConnection[]): NetHostNames {
  const [names, setNames] = useState<Map<string, string | null>>(() => new Map());
  const inflight = useRef(new Set<string>());

  useEffect(() => {
    if (!enabled) return;
    const todo = netAddrsToResolve(conns, names, inflight.current);
    for (let i = 0; i < todo.length; i += RESOLVE_CHUNK) {
      const chunk = todo.slice(i, i + RESOLVE_CHUNK);
      for (const a of chunk) inflight.current.add(a);
      ipc
        .netResolveHosts(chunk)
        .then((got) =>
          setNames((prev) => {
            const next = new Map(prev);
            // pending 은 넣지 않는다 — 다음 갱신(2초) 때 다시 물으면 백엔드 캐시에서 온다.
            for (const g of got) if (!g.pending) next.set(g.addr, g.host);
            return next;
          }),
        )
        .catch((e: unknown) => useUi.getState().pushToast("error", errorMessage(e)))
        .finally(() => {
          for (const a of chunk) inflight.current.delete(a);
        });
    }
  }, [enabled, conns, names]);

  return names;
}
