// gitpervisor 전체 기능 E2E 러너.
//
// 실행 중인 디버그 빌드(원격 디버깅 포트 GPV_E2E_PORT)에 CDP 로 붙어, 격리된 임시 git 픽스처에서
// 모든 Tauri 커맨드(~60개)를 직접 invoke 해 기능을 검증한다. 사용자의 실제 프로젝트/설정/
// DB 연결/메모는 건드리지 않으며(스냅샷 후 복원), 추가한 픽스처는 끝나면 전부 정리한다.
//
//   사용법:  npm run test:e2e          (= shard.mjs — 새 .dev 앱을 직접 빌드·실행해서 붙는다)
//            GPV_E2E_PORT=29222 node tests/e2e/run.mjs   (이미 떠 있는 내 디버그 앱에 붙을 때 — 포트 필수)
//
import { existsSync, mkdirSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";

import { connect } from "./lib/cdp.mjs";
import { createReport } from "./lib/report.mjs";
import { createFixture, FIXTURE_SEEDS, OWNER_FILE } from "./lib/git-fixture.mjs";

const SUITES = [
  "./suites/01-system.mjs",
  "./suites/02-projects-tree.mjs",
  "./suites/03-status-changes.mjs",
  "./suites/04-sync-history.mjs",
  "./suites/05-notes.mjs",
  "./suites/06-terminal.mjs",
  "./suites/07-browser.mjs",
  "./suites/08-apiclient.mjs",
  "./suites/09-db.mjs",
  "./suites/10-codenav.mjs",
  "./suites/11-disk.mjs",
  "./suites/12-new-commands.mjs",
  "./suites/13-float-window.mjs",
  "./suites/14-frontend-dom.mjs",
  "./suites/15-tree-fileops.mjs",
  "./suites/16-browser-session.mjs",
  "./suites/17-remote-freshness.mjs",
  "./suites/18-sysmon.mjs",
  "./suites/19-themes.mjs",
  "./suites/20-occurrence-highlight.mjs",
  "./suites/21-python-outline.mjs",
  "./suites/22-quick-open.mjs",
  "./suites/23-symbol-search.mjs",
  "./suites/24-find-in-files.mjs",
  "./suites/25-find-references.mjs",
  "./suites/26-formatter.mjs",
  "./suites/27-lint.mjs",
  "./suites/28-lsp.mjs",
  "./suites/29-settings-ux.mjs",
  "./suites/30-image-annotate.mjs",
  "./suites/32-disk-usage.mjs",
  "./suites/33-video-split.mjs",
  "./suites/34-image-doc-window.mjs",
  "./suites/35-image-editor-zoom.mjs",
  "./suites/36-image-layer-tree.mjs",
  "./suites/37-image-doc-persist.mjs",
  "./suites/38-image-components-styles.mjs",
  "./suites/39-image-vector-crop.mjs",
  "./suites/40-image-editor-pro-ui.mjs",
  "./suites/43-image-text.mjs",
  "./suites/53-image-pen-node.mjs",
  "./suites/42-image-doc-schema.mjs",
  "./suites/46-image-arrow-nav.mjs",
  "./suites/54-image-ocr.mjs",
  // E2E_NET=1 일 때만 실제로 돈다(런타임 다운로드에 네트워크 필요) — 아니면 전부 skip.
  "./suites/47-llm-runtime.mjs",
  // 음성 인식 자막 — 47과 같은 E2E_NET 게이트(엔진 다운로드). 모델은 E2E_STT_MODEL(ggml-tiny) 주입.
  "./suites/65-stt-captions.mjs",
  // FFmpeg 받기 단추 둘 — 같은 E2E_NET 게이트. 이미 받아 둔 기계에서는 건너뛴다(도구 폴더를 dev 앱과 같이 쓴다).
  "./suites/89-ffmpeg-buttons.mjs",
  "./suites/44-project-logo.mjs",
  "./suites/45-git-dialog.mjs",
  "./suites/50-file-tree-dialog.mjs",
  "./suites/51-viewer-split.mjs",
  "./suites/52-terminal-copy.mjs",
  "./suites/60-favorite-folders.mjs",
  "./suites/61-pdf.mjs",
  "./suites/62-pdf-annotate.mjs",
  // 비-UTF8 파일을 만들었다가 지운다 — 루트 목록·status 개수를 재는 스위트 뒤에 둔다.
  "./suites/63-encoding.mjs",
  // 대본 편집·편집본 내보내기(태스크 72) — 엔진 없이 합성 자막 문서로. 영상 doc 창을 연다.
  "./suites/64-caption-edit-export.mjs",
  // 자막 오디오 트랙·번인 불가 안내(태스크 72 P3) — 두 트랙 영상을 doc 창으로. 엔진 없이.
  "./suites/68-caption-audio-tracks.mjs",
  // 오디오 플레이어(폴더 플레이리스트) — 자기 폴더(e2e-music/)에 사인파 셋을 만들고 메인 창 뷰어로 연다.
  "./suites/69-audio-player.mjs",
  // 조각 MP4 감지·빠른 재생용 사본·배속 16x — 자기 폴더(e2e-fragmented/)에 fMP4·일반 mp4를 만들고 메인 창 뷰어로 연다.
  "./suites/70-video-fragmented.mjs",
  // 할 일 패널 — 전역 메모 팝오버를 열고 닫는다. 자기 id 로만 만들고 지우며 localStorage 키는 되돌린다.
  "./suites/71-todos.mjs",
  // 트리 이미지 → AVIF 일괄 변환. 훅 없이(DOM·디스크) 돌아 prod 모드(shard.mjs prod — 릴리스 번들 + CSP)에서도 같은 단언이 돈다.
  "./suites/72-avif-convert.mjs",
  "./suites/73-agent-resume.mjs",
  // 원격 데스크톱 — 같은 앱이 호스트이자 뷰어(로컬 테스트 릴레이 + 가짜 도우미). 샤드 드라이버가 띄운 앱에서만 돈다.
  "./suites/74-remote-desktop.mjs",
  "./suites/75-erd.mjs",
  // 프로젝트(작업 관리) — 자기 프로젝트(gpv-e2e-pm-*)만 만들고 지운다. MCP 서버를 잠깐 켜므로 설정을 스스로 되돌린다.
  "./suites/76-pm.mjs",
  // git 워크트리 — 자기 전용 최소 레포를 쓴다(묶음 폴더가 레포 옆에 생겨 공유 픽스처와 엉킨다).
  "./suites/77-worktree.mjs",
  // Office 문서 보기 · 셀/문단 저장 — 자기 폴더(gpv-office-*)에 최소 OOXML 셋을 만들고, 백업은 자기 파일 이름 것만 지운다. 훅 없이 돌아 prod 모드에서도 같은 단언.
  "./suites/78-office.mjs",
  // 코드 지도 — 자기 전용 최소 레포(파일 삭제 · 병합 커밋)를 쓰고, 보기 설정(gp:code-map-view)은 되돌린다.
  "./suites/79-code-map.mjs",
  // 세션 내용 검색 — 실제 ~/.claude/projects 에 자기 가짜 세션 폴더 하나만 만들고 지운다. MCP 서버를 잠깐 켜므로 설정을 스스로 되돌린다.
  "./suites/80-session-search.mjs",
  // 프로젝트 창 — 자기 전용 최소 레포와 터미널만 쓰고, 창·저장 키를 스스로 지운다.
  "./suites/81-project-window.mjs",
  // 터미널 나란히 보기 — 자기 전용 최소 레포와 터미널만 쓴다.
  "./suites/82-side-terminal.mjs",
  // 오피스 도구 창 — 자기 폴더(gpv-office-apps-*)에 문서 셋을 만들고, 백업은 자기 파일 이름 것만 지운다. WASM 을 굽지 않은 기계에서는 건너뛴다.
  "./suites/83-office-apps.mjs",
  // 코드 편집기 아이콘 글꼴 — 읽기만 한다. 훅 없이 돌아 prod 모드(CSP · 번들 경로)에서도 같은 단언.
  "./suites/84-editor-icon-font.mjs",
  // 마크다운 상대경로 이미지 — 공유 픽스처에 자기 폴더(md-image) 하나만 만들고 지운다.
  "./suites/85-markdown-image.mjs",
  // 큰 HTML 바로보기 — 공유 픽스처에 자기 폴더(large-html) 하나만 만들고 지운다.
  "./suites/86-large-html.mjs",
  // 프리뷰 외부 링크 — 공유 픽스처에 자기 폴더(preview-links) 하나만 만들고 지운다. 실제 브라우저는 띄우지 않는다.
  "./suites/87-preview-links.mjs",
  // 채팅 보기 — 자기 최소 레포 · 자기 터미널에서 가짜 에이전트를 띄운다. ~/.claude 에는 자기 이름의 파일만 만들고 지운다.
  "./suites/88-agent-chat.mjs",
  // 잔디·요약. 자기 전용 레포를 따로 만들어 쓴다(공유 픽스처엔 앞선 스위트의 오늘 커밋이 쌓인다).
  "./suites/48-report.mjs",
  // 번역 본문 단언은 LLM(런타임+모델)이 준비된 경우에만 — 아니면 그 부분만 skip 한다.
  "./suites/49-translate.mjs",
  // UI 언어 — 소스 가드(한국어 문구 재유입·조립 키·도메인 등록) + 런타임 전환(설정 저장 → 창 즉시 반영).
  "./suites/66-i18n.mjs",
  // 영어 화면 순회 — 보이는 텍스트·title·placeholder 에 한글이 남았는지(설정을 영어로 바꿨다 되돌린다).
  "./suites/67-i18n-english-sweep.mjs",
  // 오버레이가 전체화면·포커스를 가져가므로 마지막에 둔다(31-capture.mjs 상단 주석).
  "./suites/31-capture.mjs",
];

/** 스위트별 소요 시간표(초) — 전체 샤드 회차 로그의 스위트별 초를 보고 **손으로** 갱신한다
 *  (자동 기록기는 없다 — 실패·느린 회차의 시간까지 섞여 표가 오염되기 때문).
 *  샤드 분배의 **유일한 목적**은 균형이다. 표가 낡아도 회차는 정상이고 분배만 나빠진다. */
const TIMES_FILE = new URL("./suite-times.json", import.meta.url);
/** 표에 없는 스위트의 가정값(초). 새로 추가된 스위트가 한 샤드에 몰리지 않을 정도면 된다. */
const DEFAULT_SUITE_SEC = 20;

function readTimes() {
  try {
    return JSON.parse(readFileSync(TIMES_FILE, "utf8"));
  } catch {
    return {}; // 표가 없으면 전부 기본값 — 분배만 거칠어진다
  }
}

/**
 * `GPV_E2E_SHARD=i/N` → 이 프로세스가 맡을 스위트 목록.
 *
 * **라운드로빈으로 나누면 안 된다.** 편차가 커서(가장 긴 스위트 112s, 가장 짧은 것 0.3s)
 * 무거운 것 둘이 한 샤드에 몰리면 그 샤드가 전체 시간을 정한다 — 샤딩의 이득이 그만큼 사라진다.
 * 측정 시간표를 긴 것부터 **가장 한가한 샤드**에 넣는다(LPT 그리디). 실측 915s 기준 4샤드에서
 * 최장 229s, 샤드 간 편차 0s 였다.
 *
 * 바닥은 **가장 긴 스위트 하나**(112s)다 — 스위트는 쪼갤 수 없으므로 6샤드(153s)를 넘기면
 * 이득이 급격히 준다.
 */
/**
 * **머신 전역 자원을 쓰는 스위트** — 샤딩해도 서로 동시에 돌면 안 되므로 **한 샤드에 몰아넣는다.**
 *
 * 클립보드는 OS 에 하나뿐이다. 실측(4샤드 회차)에서 52 의 "사이드바 경로 복사" 단언이
 * `클립="-paste-…bmp"` 로 떨어졌다 — 다른 샤드의 **이미지 복사**가 그 사이에 클립보드를 덮은
 * 것이다. 전역 단축키(`capture` 의 Ctrl+Shift+X)와 전체화면 오버레이도 같은 성질이다.
 *
 * 비용은 거의 없다: 이 목록의 합이 244s 인데 4샤드의 이상적 임계경로가 229s 라 15s 차이다.
 * 대신 **재현 불가능한 간헐**이 사라진다 — 그 거래는 언제나 남는 장사다.
 */
const GLOBAL_RESOURCE = [
  "/06-", // 터미널: 클립보드 붙여넣기
  "/13-", // 플로팅 창: 복사
  "/30-", // 이미지 주석: 이미지 복사
  "/31-", // 캡처: 전역 단축키 + 전체화면 오버레이 + 클립보드
  "/37-", // 이미지 문서 영속: 복사
  "/40-", // 이미지 편집기 셸: PNG 복사
  "/46-", // 이미지 화살표 이동: 전역 키
  "/52-", // 터미널 복사: 클립보드 단언 덩어리
  "/54-", // 이미지 글자 추출: [전체 복사] 클립보드 단언
  "/60-", // 즐겨찾기 폴더: 경로 복사
  "/61-", // PDF: 텍스트 복사
];

/**
 * **앞 스위트가 만든 픽스처 상태에 기대는 사슬** — 같은 샤드에 묶는다.
 *
 * 샤드마다 픽스처가 따로이므로(각자 `mkdtemp`) 사슬이 갈리면 뒤쪽은 **씨앗 커밋만 있는 레포**를
 * 보게 된다. 실측(4샤드): `push: 원격에 커밋 도달 — remote=init: seed fixture`,
 * `get_log: 3개 이상 커밋 — 2개`, `배경 fetch 후 behind≥1 — behind=0`.
 * 03 이 커밋을 만들고 04 가 그걸 push 하고 17 이 그 원격을 fetch 하는 구조다.
 *
 * **이 목록은 "지금까지 관측된 것"이지 완전하지 않다.** 샤딩에서 새 실패가 나오면 먼저
 * "앞 스위트가 만들어 둔 것에 기대는가"를 의심하고, 맞으면 여기 사슬로 선언한다.
 */
const CHAINS = [
  ["/02-", "/03-", "/04-", "/17-"], // 프로젝트 → 커밋 → push/pull → 원격 신선도
];

function pickShard(all) {
  const raw = (process.env.GPV_E2E_SHARD || "").trim();
  if (!raw) return null;
  const m = /^(\d+)\s*\/\s*(\d+)$/.exec(raw);
  if (!m) throw new Error(`GPV_E2E_SHARD 형식은 "i/N" 입니다 (받은 값: ${raw})`);
  const index = Number(m[1]);
  const total = Number(m[2]);
  if (total < 1 || index < 1 || index > total)
    throw new Error(`GPV_E2E_SHARD 범위 오류: ${raw}`);

  const times = readTimes();
  const isGlobal = (p) => GLOBAL_RESOURCE.some((g) => p.includes(g));
  const bins = Array.from({ length: total }, () => ({ sec: 0, suites: [] }));

  // 전역 자원 스위트는 **무조건 1번 샤드**에 — LPT 에 맡기면 회차마다 흩어진다.
  for (const p of all.filter(isGlobal)) {
    bins[0].sec += times[p] ?? DEFAULT_SUITE_SEC;
    bins[0].suites.push(p);
  }
  // 사슬은 **덩어리째** 가장 한가한 샤드로 — 하나라도 갈리면 뒤쪽이 씨앗 레포를 보게 된다.
  const chained = new Set();
  for (const chain of CHAINS) {
    const members = all.filter((p) => chain.some((c) => p.includes(c)) && !isGlobal(p));
    if (!members.length) continue;
    members.forEach((p) => chained.add(p));
    const sec = members.reduce((a, p) => a + (times[p] ?? DEFAULT_SUITE_SEC), 0);
    const bin = bins.reduce((lo, b) => (b.sec < lo.sec ? b : lo), bins[0]);
    bin.sec += sec;
    bin.suites.push(...members);
  }

  // 나머지는 긴 것부터 **가장 한가한 샤드**로(1번도 후보다 — 전역 목록이 가벼우면 놀게 둘 이유가 없다).
  const weighted = all
    .filter((p) => !isGlobal(p) && !chained.has(p))
    .map((p) => ({ p, sec: times[p] ?? DEFAULT_SUITE_SEC }))
    .sort((a, b) => b.sec - a.sec || a.p.localeCompare(b.p)); // 동점은 이름으로 — 회차마다 같아야 한다
  for (const w of weighted) {
    const bin = bins.reduce((lo, b) => (b.sec < lo.sec ? b : lo), bins[0]);
    bin.sec += w.sec;
    bin.suites.push(w.p);
  }
  const mine = bins[index - 1];
  // **원래 순서를 되돌린다.** SUITES 배열 순서에는 이유가 있다(31-capture 는 전체화면을
  // 가져가므로 마지막, 48-report 는 앞선 커밋이 쌓인 뒤 등 — 그 파일 주석 참조).
  return {
    index,
    total,
    estimate: mine.sec,
    suites: all.filter((p) => mine.suites.includes(p)),
  };
}

const report = createReport();

let cdp;
let fix;
let snapshot;

async function takeSnapshot() {
  const settings = await cdp.invoke("get_settings");
  const projects = await cdp.invoke("list_projects");
  const dbConns = await cdp.invoke("db_list_connections");
  const notes = await cdp.invoke("get_notes");
  return {
    settings,
    projectIds: projects.map((p) => p.id),
    dbConnIds: dbConns.map((c) => c.id),
    notesKeys: Object.keys(notes || {}),
  };
}

/** 이 픽스처를 **지금 쓰고 있는 러너가 살아 있는가.** 소유자 PID 파일(`OWNER_FILE`)로 본다.
 *  마커가 없으면(옛 러너가 만든 픽스처) 잔여물로 본다 — 그 시절엔 마커 자체가 없었다. */
function ownedByLiveRunner(dir) {
  let raw;
  try {
    raw = readFileSync(join(dir, OWNER_FILE), "utf8");
  } catch (e) {
    // **마커가 없는 것만** 잔여물로 본다. 여기서 모든 오류를 삼켜 false 를 돌려주면(처음엔
    // 그렇게 썼다) 권한·IO 오류는 물론 이 함수 안의 코드 버그(예: import 누락 ReferenceError)
    // 까지 "잔여물"로 읽혀 **살아 있는 픽스처를 지운다.** 파괴적인 쪽으로 기우는 실패라
    // 방향을 반대로 잡는다 — 모르겠으면 보존한다.
    if (e.code === "ENOENT") return false;
    console.log(`  소유자 확인 실패 — 안전하게 보존: ${dir} (${e.code || e.message})`);
    return true;
  }
  const pid = Number(raw.trim());
  if (!Number.isInteger(pid) || pid <= 0) return false;
  try {
    process.kill(pid, 0); // 신호 0 = 존재 확인만
    return true;
  } catch (e) {
    // EPERM 은 "있는데 못 건드린다" — 살아 있다는 뜻이다. ESRCH 만 죽은 것.
    return e.code === "EPERM";
  }
}

/**
 * 이전 러너가 남긴 픽스처 디렉토리(%TEMP%\gpv-e2e-*) 정리. 앱(파일 워처·LSP)이 잡고 있으면
 * EPERM 이 나는데, 그건 이번 실행의 문제가 아니므로 로그만 남기고 진행한다(best-effort).
 *
 * **"그 시점의 gpv-e2e-* 는 전부 잔여물"이 아니다.** 예전 주석이 그렇게 단정했는데, 러너가
 * 두 개 돌면 거짓이다 — 뒤에 시작한 쪽이 앞 러너의 **살아 있는 픽스처를 통째로 지운다.**
 * 그러면 파일만 사라지고 디렉터리는 열린 핸들 때문에 남아, 앞 러너는 `ENOENT: ...\repo\src\app.txt`
 * 나 빈 파일 트리로 뒤늦게 죽는다. 원인이 자기 로그 어디에도 없어서 추적이 거의 불가능하다.
 *
 * **2026-09-16 실패 8건의 직접 원인은 이 함수가 아니었다** — 다른 세션이 회차 **한가운데**
 * (15:33, 회차는 15:25~15:39) 손으로 `rm -rf /tmp/gpv-e2e-*` 를 돌린 것이었다(그쪽 전사로 확정).
 * 그래도 이 수정은 유효하다: 러너가 둘이면 **코드가 같은 일을 한다.**
 *
 * 그 사건이 남긴 진단 교훈이 더 값지다. 45 의 ENOENT 는 `writeFileSync` 가 낸 것이라 파일이
 * 아니라 **상위 디렉터리(`repo\src`) 부재**를 뜻했고, 그 뒤 45 의 finally 가
 * `git checkout -- src/app.txt` 로 복원에 성공했으므로 `.git` 은 살아 있었다. "통삭제였다면
 * `.git` 도 갔어야 한다"는 반증이 **오히려 진짜 원인을 가리켰다** — 잠긴 것은 못 지우는
 * 외부 `rm` 의 부분 삭제 서명이었던 것이다(그쪽 출력에 `cannot remove …/repo: Device or
 * resource busy` 가 남아 있었다). 편해 보이는 자백을 그대로 받았으면 여기서 멈췄을 것이다.
 *
 * 그래서 **소유자 PID 가 살아 있는 픽스처는 건너뛴다.** 이건 위생 문제만이 아니라
 * **샤딩(여러 러너 동시 실행)의 전제 조건**이다 — 이게 없으면 샤드끼리 서로를 지운다.
 */
function purgeStaleFixtures() {
  const tmp = tmpdir();
  let removed = 0;
  let kept = 0;
  let live = 0;
  for (const entry of readdirSync(tmp).filter((n) => n.startsWith("gpv-e2e-"))) {
    const dir = join(tmp, entry);
    if (ownedByLiveRunner(dir)) {
      live++;
      console.log(`  다른 러너가 쓰는 중 — 건너뜀: ${entry}`);
      continue;
    }
    try {
      rmSync(dir, { recursive: true, force: true, maxRetries: 5 });
      removed++;
    } catch (e) {
      kept++;
      console.log(`  잔여 픽스처 삭제 실패(무시): ${entry} — ${e.code || e.message}`);
    }
  }
  if (removed || kept || live)
    console.log(`  잔여 픽스처 정리: ${removed}개 삭제, ${kept}개 남김, ${live}개 사용중(건너뜀)`);
}

/**
 * 삭제에 실패한 픽스처에 남은 항목 목록 — 실패 메시지에 실어 다음 사람이 이 경로로 범인
 * 프로세스를 찾을 수 있게 한다(남는 건 보통 빈 디렉터리뿐이라 어느 깊이가 CWD 인지가 단서다).
 */
function listLeftover(root) {
  try {
    const names = readdirSync(root, { recursive: true });
    if (!names.length) return "(비어있음)";
    return names.length > 20 ? `${names.slice(0, 20).join(", ")} 외 ${names.length - 20}개` : names.join(", ");
  } catch (e) {
    return `목록 실패: ${e.code || e.message}`;
  }
}

// 재시작 복원 키(태스크 78 D3) — 모아보기 숨김·확대·열림 위치·별도 창 위치. 앞 스위트가 남긴 값이 다음 스위트의
// 모아보기 첫 선택을 바꾸고(숨긴 칸이 안 보인다), 회차 끝에 남으면 다음 기동이 모아보기·별도 창을 저절로 연다.
// 회차를 사용자의 dev 앱에 붙여 돌릴 수도 있다(GPV_E2E_PORT) — 시작 때 값을 받아 두고 정리 끝에 그대로 되돌린다.
const RESTORE_KEYS = ["gp:aggregate-hidden", "gp:aggregate-zoom", "gp:aggregate-view", "gp:aggregate-window-geom"];
let savedRestoreKeys = null;
async function saveRestoreKeys() {
  savedRestoreKeys = await cdp
    .eval(`Object.fromEntries((${JSON.stringify(RESTORE_KEYS)}).map((k) => [k, localStorage.getItem(k)]))`)
    .catch((e) => {
      console.error("재시작 복원 키 백업 경고:", e.message);
      return null;
    });
}
async function clearRestoreKeys() {
  await cdp
    .eval(`(${JSON.stringify(RESTORE_KEYS)}).forEach((k) => localStorage.removeItem(k))`)
    .catch((e) => console.error("재시작 복원 키 정리 경고:", e.message));
}
async function restoreRestoreKeys() {
  if (!savedRestoreKeys) return; // 백업 실패 — 지운 상태로 둔다(다음 기동이 기본 모아보기로 열릴 뿐)
  await cdp
    .eval(
      `Object.entries(${JSON.stringify(savedRestoreKeys)}).forEach(([k, v]) => v === null ? localStorage.removeItem(k) : localStorage.setItem(k, v))`,
    )
    .catch((e) => console.error("재시작 복원 키 되돌리기 경고:", e.message));
}

async function teardown() {
  report.suite("정리 · 사용자 상태 복원 검증");
  await restoreRestoreKeys();
  // 1) 테스트가 만든 자원 강제 정리(방어적 — 스위트가 이미 닫았어도 무해). cdp.try 는 throw 하지 않는다.
  for (const [cmd, args] of [
    ["term_close", { termId: "gpv-e2e-term" }],
    ["browser_close", { browserId: "gpv-e2e-browser" }],
    ["db_delete_connection", { id: "gpv-e2e-conn" }],
    ["db_delete_connection", { id: "gpv-e2e-mongo" }],
  ]) {
    await cdp.try(cmd, args);
  }

  // 2) 픽스처 프로젝트 제거(메모도 함께 정리됨) + 설정 원복 — 복원 invoke 실패를 "조용히" 삼키지 않고
  //    명시적으로 표면화한다(실패해도 아래 스냅샷 대조가 한 번 더 잡는다 — 이중 방어).
  //    remove_project 를 직접 invoke 하면 UI 경로(queries/index.ts 의 removeProject)를 안 타서
  //    localStorage 의 viewerTabs/activeDiffByProject 에 죽은 픽스처 탭이 영구히 쌓인다.
  //    그 경로가 부르는 스토어 액션을 여기서 직접 호출해 준다(dev 전용 window.__gpv).
  if (fix?.projectId) {
    await cdp
      .eval(`window.__gpv?.ui?.getState().closeProjectViewerTabs(${JSON.stringify(fix.projectId)})`)
      .catch((e) => console.error("viewerTabs 정리 경고:", e.message));
  }
  const rmRes = fix?.projectId ? await cdp.try("remove_project", { id: fix.projectId }) : { ok: true };
  const setRes = snapshot?.settings ? await cdp.try("set_settings", { settings: snapshot.settings }) : { ok: true };
  report.check("teardown: remove_project(픽스처) 호출 성공", rmRes.ok, rmRes.code || rmRes.message || "");
  report.check("teardown: set_settings(원복) 호출 성공", setRes.ok, setRes.code || setRes.message || "");

  // 3) 임시 디렉토리 삭제 + **실제로 사라졌는지** 단언. 살아있는 세션 개수 같은 대리 지표가
  //    아니라 결과를 재는 이유: 다른 무엇이 디렉토리를 쥐어도 개수는 통과한다. 남아 있다면
  //    누군가 이 경로를 CWD 로 쥐고 있다는 뜻이다(프로세스 CWD 는 FILE_SHARE_DELETE 없이 열린
  //    디렉터리 핸들이라 안의 파일만 지워지고 디렉터리가 남는다). 회차마다 쌓이면 결국 WebView2
  //    메시지 큐가 터져 렌더러가 죽는다(0x80070578).
  //
  //    **즉시 재면 안 된다.** `remove_project` 는 PTY·LSP 종료를 별도 스레드로 넘기고 바로
  //    반환한다(terminal.rs `spawn_terminate` — 동기로 기다리면 세션 N개 × 300ms 만큼 앱이
  //    통째로 얼어붙는다). 그래서 커맨드가 돌아온 시점엔 셸이 아직 살아 CWD 를 쥐고 있을 수
  //    있다. 계약은 "즉시 지워진다"가 아니라 **"곧 지워진다"** 이므로 그렇게 잰다.
  //    상한을 두므로 진짜 누수(영영 안 놓는 핸들)는 그대로 잡힌다 — 경과 시간을 성공 메시지에
  //    실어 두니, 이 값이 상한에 근접하기 시작하면 종료가 느려졌다는 신호로 읽으면 된다.
  //    throw 하지 않는다 — teardown 의 나머지 복원 검증은 끝까지 돌아야 한다.
  if (fix) {
    const t0 = Date.now();
    let left = true;
    // 상한 15s: 6s 였을 때 느린 회차(프로세스 생성이 유휴의 12배)에서 5.9s 에 걸려 빨개졌다
    // (2026-09-18). 빨리 끝나면 즉시 빠져나오므로 정상 회차 비용은 0이고, 영영 안 놓는 핸들은
    // 그대로 잡힌다.
    for (let i = 0; i < 60 && left; i++) {
      if (i) await new Promise((r) => setTimeout(r, 250));
      fix.cleanup(); // 실패를 삼킨다(경고만) — 판정은 아래 existsSync 로 한다
      left = existsSync(fix.root);
    }
    const ms = Date.now() - t0;
    report.check(
      "teardown: 픽스처 디렉토리 삭제됨(종료는 비동기라 최대 15초 대기)",
      !left,
      left ? `${fix.root} — ${ms}ms 후에도 남음, 남은 항목: ${listLeftover(fix.root)}` : `${ms}ms`,
    );
  }

  // 4) 복원 검증 — 사용자의 실제 상태가 그대로인지 확인
  const projects = await cdp.invoke("list_projects");
  const ids = projects.map((p) => p.id);
  report.check("프로젝트: 픽스처 제거됨", !ids.includes(fix?.projectId), fix?.projectId || "");
  report.check("프로젝트: 원래 목록 보존", snapshot.projectIds.every((id) => ids.includes(id)) && ids.length === snapshot.projectIds.length, `${ids.length} vs ${snapshot.projectIds.length}`);

  const settings = await cdp.invoke("get_settings");
  report.check("설정: 원복됨", settings.theme === snapshot.settings.theme && settings.diffFontSize === snapshot.settings.diffFontSize, `theme=${settings.theme}`);

  const dbConns = (await cdp.invoke("db_list_connections")).map((c) => c.id);
  report.check("DB 연결: 원래 목록과 동일", dbConns.length === snapshot.dbConnIds.length && snapshot.dbConnIds.every((id) => dbConns.includes(id)) && !dbConns.includes("gpv-e2e-conn"), `${dbConns.length}개`);

  const notesKeys = Object.keys((await cdp.invoke("get_notes")) || {});
  report.check("메모: 픽스처 메모 흔적 없음", !notesKeys.includes(fix?.projectId), `keys=${notesKeys.length}`);

  // **가짜 초록의 마지막 문**: 스위트들은 dev 훅이 없으면 `... 미노출` 사유로 통째로 skip 한다.
  // CDP 포트 자체가 debug 빌드 전용이라(lib.rs browser_args) 여기서 훅이 없는 것은 "릴리스 빌드라
  // 어쩔 수 없다"가 아니라 **앱이 덜 떴거나 훅이 사라진 것**이다. 스킵은 요약에서 숫자 하나로만
  // 보이므로 사람 눈으로는 지나간다 — 그래서 러너가 대신 본다.
  // 사유에 적힌 훅 이름을 뽑아 **지금** 있는지 본다. 지금 있으면 그때는 덜 뜬 것이다 — 그 스위트는
  // 한 줄도 안 돌고 초록이 됐다(빨갛게). 지금도 없으면 **아직 안 만든 훅**이라 별개 숙제다
  // (예: 43 `(k)` 가 요구하는 `__gpv.imageEditor.textCss` — 제품에 없다). 그건 적어만 둔다.
  const notReady = [];
  const missing = [];
  for (const s of report.skips().filter((x) => /미노출|없음|아님/.test(x.reason))) {
    const names = [
      ...new Set((s.reason.match(/(?:window\.)?__[A-Za-z][\w.]*/g) || []).map((n) => n.replace(/^window\./, ""))),
    ];
    if (!names.length) continue;
    const live = await cdp
      .eval(
        `(${JSON.stringify(names)}).filter((n) => { try { return n.split('.').reduce((o, k) => o && o[k], window) != null } catch { return false } })`,
      )
      .catch(() => []);
    if (live.length) notReady.push(`${s.name}: ${live.join(",")} 는 지금 있다`);
    else missing.push(`${s.name}: ${names.join(",")}`);
  }
  if (missing.length) report.info(`제품에 없는 훅 때문에 건너뛴 검사(별개 숙제): ${missing.join(" · ")}`);
  report.check(
    "(러너) 훅이 있는데도 건너뛴 스위트 없음 — 앱이 덜 뜬 채 시작하면 그 스위트는 한 줄도 안 돌고 초록이 된다",
    notReady.length === 0,
    notReady.join(" · "),
  );
}

/**
 * 샤드 앱의 메인 웹뷰 포커스를 되돌린다 — 앞 스위트가 연 보조 창(doc-*·git 로그 창)이 닫히면 OS 가 메인
 * 창을 다시 활성화해 주는데, **화면 잠금 중이거나 사용자가 다른 창을 쓰는 중이면 안 해 준다.** 그 상태의
 * 웹뷰는 `document.hasFocus()` 가 false 라 Monaco 가 안 떠 51 이 통째로 깨졌다(2026-09-17 잠금 상태 실측:
 * 34·45·53 뒤의 51). 창 활성화(set_focus → tao 의 Alt 주입)가 아니라 WebView2 MoveFocus 라 전경을 안 뺏는다.
 *
 * 한 번 부르고 끝내면 안 된다 — 보조 창 파괴가 비동기라 직후에 포커스를 다시 가져간다(같은 러너에서 34 바로
 * 뒤에 한 번만 부르면 여전히 깨졌다). **두 번 연속 참**일 때까지 다시 건다. CDP 포커스 에뮬레이션은 쓰지 마라:
 * 페이지만 속여 hasFocus 를 늘 참으로 만들고 WebView2 포커스는 못 메운다(A/B 로 확인).
 */
async function restoreMainWebviewFocus() {
  const focused = () => cdp.eval("document.hasFocus()").catch(() => false);
  // 이미 포커스가 있으면 건드리지 않는다 — 평소(잠금 아님·창 활성) 동작을 바꾸지 않는다.
  if (await focused()) return;
  for (let i = 0; i < 15; i++) {
    await cdp.try("plugin:webview|set_webview_focus", { label: "main" });
    await new Promise((r) => setTimeout(r, 200));
    if (!(await focused())) continue;
    await new Promise((r) => setTimeout(r, 300));
    if (await focused()) return;
  }
}

/**
 * 앞 스위트가 띄운 알림을 치운다. 알림은 6초 동안 화면 오른쪽 아래에 쌓이며 그 자리의 누름을 가져간다. Office(78)가 남긴
 * 여섯 장이 바로 뒤 82 의 오른쪽 터미널 가운데를 덮었는데, 맨 위 장이 사라지는 때와 누르는 때가 거의 같아 빠른 회차에서만
 * 빨갰다(2026-12-25 · 12-28). prod 모드에는 훅이 없어 아무 일도 하지 않는다.
 */
async function clearLeftoverToasts() {
  await cdp
    .eval(`window.__gpv?.ui.setState({ toasts: [] })`)
    .catch((e) => console.error("앞 스위트 알림 정리 경고:", e.message));
}

async function main() {
  console.log(`\x1b[1m\x1b[36mgitpervisor E2E\x1b[0m  — gitpervisor 디버그 창 탐색 중...\n`);

  // 포트 없이 붙으면 cdp.mjs 가 포트를 스캔해 **남의 dev 앱**에 픽스처를 심는다(2026-09-16 사고).
  // 스캔은 bench 같은 수동 도구용으로 남기고, 앱을 바꾸는 러너는 포트를 명시해야만 돈다.
  if (!process.env.GPV_E2E_PORT) {
    throw new Error(
      "GPV_E2E_PORT 가 없습니다 — 스캔으로 붙으면 남의 dev 앱에 픽스처를 심는다(2026-09-16). " +
        "새 앱으로: node tests/e2e/shard.mjs 1 · 떠 있는 내 앱으로: GPV_E2E_PORT=<포트> node tests/e2e/run.mjs",
    );
  }
  // 연결 + 스냅샷 + 픽스처 셋업
  cdp = await connect();
  console.log(`  연결됨: ${cdp.pageUrl}  (CDP ${cdp.cdpPort})`);
  // 막 뜬 앱은 아직 Monaco 가 없다 — DiffViewer 청크는 idle 프리로드(main.tsx)라 몇 초 뒤에 온다.
  // 그 전에 스위트가 돌면 20·21·25·26·27·63 이 "`__monaco` 미노출(dev 아님)"으로 **skip 하고 초록**이
  // 된다(샤드 앱은 준비되자마자 러너가 붙어 실제로 그랬다). 릴리스 빌드면 끝내 없으니 시한만 둔다.
  for (let i = 0; i < 60 && !(await cdp.eval("!!window.__gpv && !!window.__monaco").catch(() => false)); i++) {
    await new Promise((r) => setTimeout(r, 500));
  }
  // 기다린 뒤에도 없으면 **여기서 빨갛게 하지 않고 적어만 둔다.** 훅이 없으면 그것에 기대는 스위트가
  // 통째로 skip 하고 요약은 초록이 되는데(2026-09-18 에 62 가 그렇게 "8 pass / 0 fail / 1 skip" 으로
  // 끝났다 — 그 8 건은 정리 스위트의 것이었고 PDF 게이트는 한 줄도 안 돌았다), 그 **손해는 실제로
  // skip 이 생겼을 때만** 발생한다. 시작 시점에 단정하면 `GPV_E2E_ONLY` 로 좁힌 회차가 Monaco 를
  // 한 번도 안 쓰면서 빨개진다(Monaco 청크는 main.tsx 의 idle 프리로드라 느린 머신에선 30초를 넘긴다).
  // 판정은 teardown 의 `훅 미노출로 통째로 건너뛴 스위트 없음` 이 한다 — 그쪽이 정확하다.
  const hooks = await cdp
    .eval("({ gpv: !!window.__gpv, monaco: !!window.__monaco })")
    .catch((e) => ({ err: e.message }));
  if (!hooks?.gpv || !hooks?.monaco) report.info(`앱 dev 훅이 덜 떴다 — ${JSON.stringify(hooks)}`);
  snapshot = await takeSnapshot();
  await saveRestoreKeys();
  console.log(`  스냅샷: 프로젝트 ${snapshot.projectIds.length} · DB연결 ${snapshot.dbConnIds.length} · 메모키 ${snapshot.notesKeys.length} · 테마 ${snapshot.settings.theme}`);

  // 러너가 도는 동안 주기 배경 fetch를 끈다. fetch_one 은 git fetch 내내 프로젝트 op 락을 쥐므로
  // (fetch_scheduler.rs / state.rs) 사용자 프로젝트 수십 개의 사이클이 스위트의 pull/commit 을
  // OP_IN_PROGRESS 로 튕기고, 세마포어(3) 대기까지 겹치면 폴링 시한을 통째로 잡아먹는다.
  // 17-remote-freshness 는 force=true 로 부르므로 0 이어도 그대로 동작한다 — 0 차단은
  // refresh_remotes 의 !force 분기에만 있고(fetch_scheduler.rs), should_attempt 도 force 면 즉시 true.
  // 원복은 teardown 의 set_settings(snapshot.settings) 가 담당한다(스냅샷은 위에서 이미 떴다).
  const offRes = await cdp.try("set_settings", { settings: { ...snapshot.settings, remoteRefreshMinutes: 0 } });
  console.log(
    `  배경 fetch: remoteRefreshMinutes ${snapshot.settings.remoteRefreshMinutes} → 0` +
      (offRes.ok ? "" : ` (실패: ${offRes.code || offRes.message})`),
  );

  // 이전 러너 잔여 픽스처 정리 — 새 픽스처를 만들기 전에(그래야 "현재 것 제외"가 자명하다).
  purgeStaleFixtures();

  /**
   * 스위트 하나가 끝날 때마다 **픽스처 시드 파일이 아직 있는지** 본다.
   *
   * 왜: 모든 스위트가 픽스처 하나를 공유하므로, 한 스위트가 시드 파일을 지우면 그 뒤 스위트들이
   * 줄줄이 죽는다. 그런데 러너는 **죽은 쪽만** 보여 주므로 원인이 보이지 않는다 — 2026-09-16
   * 회차에서 실패 8건이 났는데(44·45·50·51), 넷 다 격리 실행하면 76/0 으로 멀쩡했다.
   * `src/app.txt` 가 회차 도중 사라진 것이 진짜 사건이었고, **누가 지웠는지는 로그에 없었다.**
   * 여기서 직전 스위트 이름과 함께 빨갛게 찍으면 그 연쇄가 다음부터 한 줄로 끝난다.
   *
   * 확인 뒤 **복원한다.** 안 하면 첫 범인만 보이고 그 뒤 범인은 연쇄에 묻혀 영영 안 보인다
   * (그리고 남은 스위트 수십 개가 무의미해진다). 복원은 시드 내용 그대로다 — 원본 출처는
   * `FIXTURE_SEEDS` 하나라 검사와 생성이 어긋날 수 없다.
   */
  function checkFixture(afterSuite) {
    const missing = Object.keys(FIXTURE_SEEDS).filter(
      (rel) => !existsSync(join(fix.repo, ...rel.split("/"))),
    );
    if (!missing.length) return;
    report.check(
      "픽스처 불변식: 시드 파일이 남아 있다",
      false,
      `사라짐=[${missing.join(", ")}] · 직전 스위트="${afterSuite}" — 이 스위트가 지웠다(복원하고 계속)`,
    );
    for (const rel of missing) {
      try {
        mkdirSync(dirname(join(fix.repo, ...rel.split("/"))), { recursive: true });
        writeFileSync(join(fix.repo, ...rel.split("/")), FIXTURE_SEEDS[rel]);
      } catch (e) {
        report.check("픽스처 복원", false, `${rel}: ${e.message}`);
      }
    }
  }

  fix = createFixture();
  const project = await cdp.invoke("add_project", { path: fix.repo }, { timeoutMs: 30000 });
  fix.projectId = project.id;
  // 원시 invoke 라 앱의 프로젝트 목록 캐시는 모른다 — 안 알리면 `selected` 가 비어 프로젝트에 딸린 화면
  // (KeyboardShortcuts 등)이 마운트되지 않는다. 앞 스위트가 우연히 목록을 다시 읽어 줄 때만 통과하던 순서
  // 의존이었다(2026-11-05: 40 (c-3~5) 가 회차 맨 앞일 때만 실패).
  await cdp.eval(`window.__gpv?.queryClient?.invalidateQueries({ queryKey: ["projects"] })`).catch(() => {});
  console.log(`  픽스처: ${fix.repo}  →  projectId ${fix.projectId}\n`);

  // 스위트 순차 실행(공유 앱·픽스처 → 직렬). 한 스위트가 throw 해도 다음으로 진행.
  //
  // GPV_E2E_ONLY=30,34 처럼 부분집합을 지정하면 그 스위트만 돈다. 한 기능을 고치는 동안
  // 기준선을 반복 확인하려면 전체 44 스위트를 다시 도는 비용이 너무 크다(설계 R10 "격리 실행").
  // 셋업·픽스처·teardown 은 그대로라 결과 해석 조건은 전체 실행과 같다.
  const only = (process.env.GPV_E2E_ONLY || "")
    .split(",")
    .map((s) => s.trim())
    .filter(Boolean);
  let suites = only.length ? SUITES.filter((p) => only.some((o) => p.includes(`/${o}-`))) : SUITES;
  if (only.length) console.log(`  부분 실행: ${suites.length}개 스위트 (GPV_E2E_ONLY=${only.join(",")})\n`);
  const shard = pickShard(suites);
  if (shard) {
    suites = shard.suites;
    console.log(
      `  샤드 ${shard.index}/${shard.total}: ${suites.length}개 스위트 · 예상 ${shard.estimate.toFixed(0)}s\n`,
    );
  }
  // 러너 자체 검사 — 둘 다 "아무것도 안 돌았는데 ALL GREEN" 을 만드는 구멍이다. 샤드 N개가 같은 실패를
  // N번 찍지 않게 1번(또는 비샤드)에서만 본다. "이 샤드에 0개 배정"으로 판정하지 않는 이유: ONLY 와
  // 여러 샤드를 같이 쓰면 빈 샤드가 정상이다.
  if (!shard || shard.index === 1) {
    const onDisk = readdirSync(new URL("./suites/", import.meta.url))
      .filter((n) => n.endsWith(".mjs"))
      .map((n) => `./suites/${n}`);
    const unregistered = onDisk.filter((p) => !SUITES.includes(p));
    const unmatched = only.filter((o) => !SUITES.some((p) => p.includes(`/${o}-`)));
    report.suite("(러너 자체 검사)");
    report.check(
      "suites/ 의 모든 파일이 SUITES 에 등록돼 있다",
      !unregistered.length,
      unregistered.length ? `미등록=[${unregistered.join(", ")}] — run.mjs SUITES 에 넣어라` : "",
    );
    if (only.length)
      report.check(
        "GPV_E2E_ONLY 의 번호가 모두 스위트와 맞는다",
        !unmatched.length,
        unmatched.length ? `맞는 스위트 없음=[${unmatched.join(",")}]` : "",
      );
  }
  for (const path of suites) {
    // import 가 던지면(구문 오류 등) 그 스위트를 **실패로 세고** 다음으로 간다. 예전엔 main 이 통째로
    // 죽어 "치명적 오류" 한 줄만 남고, 이미 돈 teardown 검사만으로 ALL GREEN 이 찍혔다(2026-09-17 실측).
    let mod;
    try {
      mod = await import(path);
    } catch (e) {
      report.suite(path);
      report.check("(스위트 로드 실패)", false, e.message);
      continue;
    }
    report.suite(mod.name || path);
    if (shard) await restoreMainWebviewFocus();
    await clearRestoreKeys();
    await clearLeftoverToasts();
    try {
      await mod.run({ cdp, report, fix, snapshot, port: cdp.cdpPort, devPort: cdp.devPort });
    } catch (e) {
      report.check("(스위트 실행 중 예외)", false, e.message);
    }
    checkFixture(mod.name || path);
  }
}

let exitCode = 1;
try {
  await main();
} catch (e) {
  console.error(`\n\x1b[31m치명적 오류:\x1b[0m ${e.message}\n`);
  // 요약에 실패로 남긴다 — 콘솔 한 줄로만 두면 뒤따르는 teardown 검사가 전부 통과해 초록으로 보인다.
  report.check("(러너 치명적 오류)", false, e.message);
} finally {
  // 셋업이 일부라도 됐으면 항상 정리/복원 시도
  if (cdp && snapshot) {
    try {
      await teardown();
    } catch (e) {
      console.error("teardown 오류:", e.message);
    }
  }
  if (cdp) {
    const { fail } = report.summary();
    exitCode = fail === 0 ? 0 : 1;
    cdp.close();
  }
  process.exit(exitCode);
}
