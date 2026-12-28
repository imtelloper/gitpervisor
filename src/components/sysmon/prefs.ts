import type { ProcSortKey } from "../../lib/ipc";
import type { ServiceTags } from "./service-selection";

/**
 * 리소스 모니터 설정(gp:sysmon) — 창들이 같은 origin이라 localStorage를 공유한다.
 * 라벨 "sysmon"은 싱글턴이라 파라미터를 실을 수 없으므로(쿼리스트링 불가), 타이틀바가
 * 클릭한 지표를 여기 써두고 팝업이 부팅 시 읽는 핸드오프 채널로 쓴다 (태스크 05 §3.6).
 * 부수 효과로 사용자의 마지막 정렬·그룹 설정이 재오픈 시 유지된다.
 */
const LS_KEY = "gp:sysmon";

/** 팝업의 표시 뷰 — 프로세스 목록 ⇄ 디스크 용량 분석(disk-usage-analyzer 설계 §3.4)
 *  ⇄ 시스템 정보(태스크 31 §3.3). */
export type SysmonView =
  | "proc"
  | "disk"
  | "startup"
  | "tasks"
  | "services"
  | "net"
  | "programs"
  | "health"
  | "info";

const SYSMON_VIEWS: readonly SysmonView[] = [
  "proc",
  "disk",
  "startup",
  "tasks",
  "services",
  "net",
  "programs",
  "health",
  "info",
];

export interface SysmonPrefs {
  sortBy: ProcSortKey;
  groupByName: boolean;
  view: SysmonView;
}

export function loadSysmonPrefs(): SysmonPrefs {
  try {
    const raw = localStorage.getItem(LS_KEY);
    if (raw) {
      const p = JSON.parse(raw) as Partial<SysmonPrefs>;
      const sortBy: ProcSortKey =
        p.sortBy === "ram" || p.sortBy === "gpu" || p.sortBy === "disk"
          ? p.sortBy
          : "cpu";
      return {
        sortBy,
        groupByName: !!p.groupByName,
        view: SYSMON_VIEWS.find((v) => v === p.view) ?? "proc",
      };
    }
  } catch {
    // 손상된 값은 기본값으로
  }
  return { sortBy: "cpu", groupByName: false, view: "proc" };
}

export function saveSysmonPrefs(prefs: SysmonPrefs) {
  try {
    localStorage.setItem(LS_KEY, JSON.stringify(prefs));
  } catch {
    // 저장 실패는 무해 — 다음 오픈이 기본값으로 뜰 뿐
  }
}

/** 타이틀바 지표 클릭 → 초기 정렬 핸드오프. 그룹 토글 등 나머지 설정은 보존한다.
 *  CPU/RAM 등 프로세스 지표 클릭은 뷰도 프로세스로 되돌린다(디스크 뷰에 눌러앉음 방지). */
export function writeSysmonSortKey(sortBy: ProcSortKey) {
  saveSysmonPrefs({ ...loadSysmonPrefs(), sortBy, view: "proc" });
}

/** 서비스 탭에서 사용자가 서비스에 붙인 태그 — 이 기기에서만 쓰는 분류라 다른 설정처럼 localStorage 에 둔다. */
const SERVICE_TAGS_KEY = "gp:sysmon-service-tags";

export function loadServiceTags(): ServiceTags {
  try {
    const p: unknown = JSON.parse(localStorage.getItem(SERVICE_TAGS_KEY) ?? "null");
    if (typeof p !== "object" || p === null) return {};
    const out: ServiceTags = {};
    for (const [name, v] of Object.entries(p)) {
      if (Array.isArray(v)) {
        const tags = v.filter((t): t is string => typeof t === "string" && t.length > 0);
        if (tags.length > 0) out[name] = tags;
      }
    }
    return out;
  } catch {
    // 손상된 값은 빈 태그로 — 태그는 보기 편의라 목록 자체를 막을 이유가 없다.
    return {};
  }
}

/** 저장 실패(사생활 모드·용량)는 호출처가 알린다 — 태그는 사용자가 직접 입력한 것이라 조용히 잃으면 안 된다. */
export function saveServiceTags(tags: ServiceTags): void {
  localStorage.setItem(SERVICE_TAGS_KEY, JSON.stringify(tags));
}

/** 타이틀바 SSD 클릭 → 디스크 분석 뷰 핸드오프(디스크 설계 §3.4). */
export function writeSysmonView(view: SysmonView) {
  saveSysmonPrefs({ ...loadSysmonPrefs(), view });
}

/** 이미 떠 있는 리소스 모니터에 "이 탭으로" — 창은 부팅 때만 prefs 를 읽으므로 storage 이벤트로 따로 알린다.
 *  storage 이벤트는 값이 바뀔 때만 오므로 시각을 붙인다. */
const GOTO_KEY = "gp:sysmon-goto";

export function requestSysmonView(view: SysmonView) {
  writeSysmonView(view);
  try {
    localStorage.setItem(GOTO_KEY, JSON.stringify({ view, at: Date.now() }));
  } catch {
    // 저장 실패면 이미 떠 있는 창만 탭을 못 바꾼다 — 새로 뜨는 창은 위 prefs 로 간다.
  }
}

/** storage 이벤트 → 요청된 탭. 다른 키·깨진 값은 null. */
export function sysmonGotoFromStorage(e: StorageEvent): SysmonView | null {
  if (e.key !== GOTO_KEY || !e.newValue) return null;
  try {
    const p = JSON.parse(e.newValue) as { view?: unknown };
    return SYSMON_VIEWS.find((v) => v === p.view) ?? null;
  } catch {
    return null; // 다른 판이 쓴 깨진 값 — 탭 이동은 편의 기능이다.
  }
}
