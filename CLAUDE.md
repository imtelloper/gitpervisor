# Gitpervisor — 작업 지침

멀티 레포 Git 대시보드. Tauri v2 (Rust) + React/TypeScript, Windows·macOS·Linux(x86_64/ARM64).

이 문서는 **모르면 시간을 버리거나 사고가 나는 것**만 담는다. 코드 구조는 코드가, 설계 배경은
`DOCS/*.md`가, 배포 절차는 `.claude/skills/release/`(`/release`)가 설명한다.

---

## 브랜치 — `main`에서 바로 작업한다

**기능 브랜치를 만들지 마라.** 이 줄은 전역 규칙(`~/.claude/CORE.md`의 "Feature branches only")보다
우선한다 — 개발자가 한 명이고 리뷰 단계가 없어서 브랜치는 병합 왕복만 늘린다. 게다가 브랜치를
오가는 `git checkout`/`stash`는 **tauri dev를 통째로 재빌드**시킨다(회차당 ~3분).

예외 하나: 릴리스 번들은 태그 푸시로 **CI가 만든다**(`/release`). 로컬에서 릴리스 번들을 직접
빌드해 봐야 할 때는 **태그 워크트리에서** 빌드한다 — 공유 트리에서 빌드하면 검증한 물건과 실제로
나가는 물건이 달라진다.

다른 세션이 같은 트리를 동시에 고치고 있으면 그때만 별도 워크트리로 격리한다 — 두 세션이 같은
파일을 저장하면 vite HMR이 서로의 e2e 회차를 깬다.

---

## 개발 실행

```bash
npm run dev:app     # = tauri dev --config src-tauri/tauri.dev.conf.json
```

**`npm run tauri dev`를 그냥 쓰지 마라.** 사용자는 설치본(`C:\Program Files\Gitpervisor`)을
평소 작업에 계속 켜 둔 채로 개발한다 — 끄고 시작하는 게 아니라 **나란히 띄우는 게 기본**이다.
single-instance 플러그인은 **릴리스 빌드에만** 있어서 맨 `tauri dev`(디버그)도 뜨긴 뜬다. **그게 함정이다.**

Tauri는 `app_data_dir`/`app_local_data_dir`/`app_log_dir`/WebView2 유저데이터를 **전부
`identifier` 하나에서** 파생시킨다(`tauri-2.11.2/src/path/desktop.rs:247`,
`manager/webview.rs:534`). identifier가 같으면 두 프로세스가:

- `projects.json`·`settings.json`을 양쪽이 **자기 메모리 사본 통째로** 덮어쓴다(디스크는 부팅 때 한 번만
  읽는다) → 나중에 저장한 쪽이 상대 변경분을 말없이 덮는다. 파일 락으로도 못 막는다. `state.rs`의 `SAVE_LOCK`은
  **프로세스 내부** 뮤텍스라 아무 것도 막지 못한다.
- `session.json`을 공유한다 → dev가 뜨는 순간 "지난번에 비정상 종료됐습니다"를 오진한다
  (설치본이 **실행 중**이라 `clean_exit`가 당연히 false다). 반대로 dev를 끄면 설치본의
  세션 기록이 날아간다.

`src-tauri/tauri.dev.conf.json`이 `identifier`만 `com.greathoon.gitpervisor.dev`로 덮는다.
그 한 줄로 위가 전부 갈라진다. `--config` 경로는 **CWD 기준**이라 레포 루트에서 도는 npm
스크립트에 그대로 먹는다. 자동 병합 대상은 `tauri.<platform>.conf.json`뿐이므로
이 파일은 `dev:app`이 명시적으로 넘길 때만 적용된다 — **`tauri build`(릴리스)는 영향 없다.**

### 새 머신에서 한 번만

dev 데이터 디렉터리는 처음엔 비어 있다. 프로젝트 목록을 옮기고 LSP 270MB 재다운로드를 피한다:

```powershell
$dev = "$env:APPDATA\com.greathoon.gitpervisor.dev"
New-Item -ItemType Directory -Force $dev, "$env:LOCALAPPDATA\com.greathoon.gitpervisor.dev" | Out-Null
Copy-Item "$env:APPDATA\com.greathoon.gitpervisor\*.json" $dev
New-Item -ItemType Junction -Path "$env:LOCALAPPDATA\com.greathoon.gitpervisor.dev\lsp" -Target "$env:LOCALAPPDATA\com.greathoon.gitpervisor\lsp"
```

복사 이후로는 두 쪽이 독립이다. Linux/macOS도 구조는 같고 경로만 다르다
(`~/.local/share/<identifier>`, `~/Library/Application Support/<identifier>`).

### 여기 손대지 마라

- **AUMID는 설치본 것(`com.greathoon.gitpervisor`)으로 하드코딩돼 있다**(`lib.rs`의 setup).
  dev identifier에 "맞춰" 고치지 마라 — 그 AUMID로 등록된 시작메뉴 바로가기가 없어서
  **Windows 토스트가 아예 안 뜬다.** 대가로 두 창이 작업표시줄 한 그룹으로 묶이지만,
  창 제목이 `Gitpervisor (dev)`(`cfg!(debug_assertions)`)로 갈라지니 그걸로 구분한다.
- **dev는 자동 업데이트 확인을 건너뛴다**(`App.tsx`, `import.meta.env.DEV`). 이 가드를 빼면
  dev 창에서 누른 "설치"가 **지금 쓰고 있는 설치본을 passive 모드로 갈아엎는다.**
- 같은 레포를 양쪽이 감시하므로 백그라운드 remote fetch는 한쪽만 켠다
  (설정 › `remote_refresh_minutes`). 2026-08 OOM 사건의 그 노브다.
- **dev가 켜져 있으면 `target/debug/conpty/x64/conpty.dll`이 잠긴다** — 그대로 재빌드하면
  tauri-build의 리소스 복사가 `os error 32`로 실패해 빌드가 통째로 막힌다. 그래서 dev는 소스 폴더
  (`src-tauri/resources/conpty/<arch>`, 빌드가 덮어쓰지 않는다)에서 먼저 로드한다
  (`lib.rs`의 `install_bundled_conpty`). 그래도 막히면 그 DLL을 `conpty.dll.locked`로 rename하고 빌드하라.

---

## 코드 규칙

기준은 세 가지다: **grep 한 번에 찾히는가 · 필요한 부분만 읽고 고칠 수 있는가 · 틀리면 컴파일러나
빠른 테스트가 잡는가.** 파일·함수 줄 수 제한은 없다.

**찾기**
- 이름은 저장소 전체에서 구체적이고 고유하게 짓는다(`handle`·`data`·`utils.ts` 금지). 같은 개념은
  Rust·TS·UI 문구·문서에서 같은 단어로 부른다.
- 식별자를 런타임에 조립하지 마라 — `` invoke(`${kind}_open`) ``, 동적 import 경로, 함수를 찍어내는
  매크로는 호출처를 검색에서 지운다. 재수출 전용 `index.ts`·import 별칭도 새로 만들지 않는다.

**IPC 경계 — 컴파일러가 못 보는 유일한 곳**
- 새 커맨드는 `#[tauri::command(async)]` + `Result<T, IpcError>`, TS 쪽은 `src/lib/ipc.ts`의 래퍼로 부른다.
  컴포넌트에서 `invoke`를 직접 부르지 않는다.
- **상태를 바꾸는 커맨드는 `callMutating`, 조회만 `call`.** `call`은 타임아웃(8초)이면 최대 3번까지 다시 호출하고
  같은 인자의 진행 중 호출을 합친다 — 변경 커맨드에 쓰면 두 번 실행된다.
- Rust 구조체 필드를 바꾸면 TS 타입도 **같은 커밋에서** 맞춘다. 어긋나도 양쪽 컴파일은 통과하고
  런타임에 `undefined`로만 드러난다. 인자 키는 Rust `project_id` ↔ TS `projectId`라 둘 다 검색한다.

**타입·실패**
- 새 코드에 `any` 금지, `as`는 DOM·외부 데이터 경계에서만. 상태는 문자열 말고 유니온/enum으로, 분기는
  `never` 검사로 빠짐없이.
- 에러를 삼키지 마라 — 빈 `catch`, `.ok()`로 버리기, `unwrap_or_default()`로 실패를 기본값에 숨기기.
  꼭 삼켜야 하면 이유를 한 줄 주석으로. 에러 메시지에는 대상(경로·id)을 넣는다.
- Rust 락은 `.unwrap_or_else(|e| e.into_inner())`, 뜨거운 커맨드는 `(async)` 유지 — `lib.rs`의
  `no_poison_propagating_unwraps`·`hot_commands_stay_async` 테스트가 잡는다.

**검증 가능하게**
- 계산·파싱·상태 전이는 UI·IPC와 떼어 순수 함수로 둔다. Rust는 같은 파일 `#[cfg(test)]` +
  `cargo test --lib <이름>`. TS는 단위 테스트 러너가 없으니 `tsc --noEmit` + 관련 e2e 스위트.
- 구조 규칙은 린트 도구를 새로 들이지 말고, 테스트에서 소스를 읽어 단언한다(위 두 테스트가 본보기).

**UI 문구(다국어)**
- 사용자에게 보이는 문구는 `src/i18n/text-<도메인>.ts` 카탈로그에 한국어·영어를 나란히 두고 `useMessages()`
  (컴포넌트 밖은 `currentMessages()`)로 부른다 — `msg.<도메인>.<키>`. Rust는 `crate::i18n::text_*`에 문구
  하나 = 함수 하나. 코드에 한글 UI 리터럴을 쓰면 e2e 66(프런트)·`user_facing_korean_lives_in_i18n_modules`
  (Rust)가 빨갛다 — 로그·주석은 제외, UI가 아닌 한글은 줄 끝 `// i18n-ok: <이유>`. 설계 `DOCS/i18n-design.md`,
  용어 `DOCS/i18n-glossary.md`.

**주석·파일**
- 주석은 **왜**만 쓴다 — 사고 이력, 플랫폼 제약, 일부러 한 이상한 선택. 코드를 되풀이하는 주석·
  시그니처 설명 JSDoc은 쓰지 않는다. 함수 하나에만 걸린 함정은 이 문서가 아니라 그 함수 위 주석에 둔다.
- 파일은 **따로 바뀌는 단위**로 나눈다. 2000줄이 넘으면 분할을 검토하고, 나눌 때는 로직 변경 없는
  이동만 담은 커밋으로 분리한다.
- 같은 블록을 세 번째 붙여 넣게 되면 함수로 뺀다(중복은 `Edit` 대상 특정도 막는다).
- 스타일은 주변 코드에 손으로 맞춘다. 포맷터를 파일 전체에 돌리지 않는다(아래 `cargo fmt` 참고).
- 구현 하나짜리 인터페이스·팩토리·계층, 쓰일 곳 없는 옵션·설정값을 만들지 않는다.

---

## 라이선스 — 무조건 확인하고, 걸릴 수 있으면 피한다

사용자 지시(2026-12-15): **라이선스 문제가 될 수 있는 것은 "아마 괜찮다"로 넘기지 말고 무조건 피한다.**
"Material Monokai Pro" 테마가 유료 상품(Monokai Pro)의 이름과 색값을 그대로 옮겨 커밋·푸시까지 나갔다가 Monokai Soft로 바꿨다.

- **넣기 전에 확인한다** — 새 Cargo·npm 의존성, 복사해 온 코드, 아이콘 세트, 폰트, 이미지, 테마 색값 전부.
  - 쓸 수 있는 것: MIT · Apache-2.0 · BSD · ISC · Zlib · Unicode · CC0 · BSL-1.0 · MPL-2.0(그 파일을 고치지 않고 쓸 때).
  - 쓰지 않는 것:
    - GPL · AGPL · LGPL만 있는 라이브러리(Rust는 정적 링크라 LGPL도 걸린다).
    - CC BY-NC · CC BY-SA, 출처가 불분명한 것.
    - 유료·상용 상품의 이름이나 값(테마 · 폰트 · 아이콘).
  - CC BY는 출처 표기 의무가 생기므로 피한다.
- **사용자가 상용 제품 이름을 말해도 그대로 가져오지 않는다.** 자체 이름 · 자체 값으로 만들고, 그렇게 했다고 보고한다.
- **고지 파일**: `src-tauri/resources/THIRD_PARTY_NOTICES.txt`를 설치본에 싣고, 설정 › 업데이트 [오픈소스 라이선스]에서 연다.
  - `scripts/third-party-notices.mjs`가 만든다. `npm run build` 끝에서 다시 생성되므로 CI 릴리스는 늘 최신이다.
  - 의존성을 바꿨으면 `npm run build`(또는 `node scripts/third-party-notices.mjs`, vite 빌드 뒤)로 다시 만들어 함께 커밋한다.
    dev 빌드는 커밋된 파일을 싣는다.
  - react-icons 세트는 세트마다 라이선스가 다르다(Font Awesome · Game Icons는 CC BY). 스크립트의 `REACT_ICON_SETS`에
    없는 세트를 import하면 빌드가 멈춘다 — 라이선스를 보고 추가하라.
  - 코드 편집기(Monaco)의 아이콘 글꼴은 원래 것(Codicons, CC BY) 대신 Tabler Icons(MIT)로 만든 `src/assets/fonts/editor-icons.ttf` 를 싣는다
    (`vite.config.ts` 가 바꿔 끼우고, 원래 글꼴이 번들에 들어오면 빌드가 멈춘다). **monaco-editor 를 올리면 `scripts/make-editor-icons.py` 를 다시 돌려라** —
    새 아이콘이 생기면 스크립트는 멈추지만, 안 돌리면 빌드는 통과하고 그 아이콘만 화면에서 빠진다.
  - 분류 요약만 보려면 `node scripts/third-party-notices.mjs --list`.
- **특허는 저작권 고지로 해결되지 않는다.** H.264 · HEVC · AAC 같은 코덱을 소스에서 빌드해 배포하면 특허 사용료 문제가 따로 생긴다.
  코덱은 OS 것(Media Foundation · VideoToolbox)만 쓴다 — macOS 는 VideoToolbox 하나, Windows 는 내장 소프트웨어 MFT 하나,
  Linux 는 H.264 인코더가 없다(설계 `DOCS/remote-native-capture-design.md` §3.1). 원격의 최종 목표는 H.264 의존을 없애는 것이다 —
  2026-12-27 에 걷어낸 하드웨어 MFT(GPU H.264 인코더) 경로를 사용자에게 묻지 않고 되살리지 마라.
  - 예외는 자체 화면 코덱(STC = Super Tokki Codec: stc1 · 동영상 프로필 stc2 · 큰 블록 프로필 stc3 — `src-tauri/remote/screen-codec`. 2026-12-28 까지의 이름은 gsc) 하나다 — 의존성 없이 새로 썼고 원격 화면의 기본이다.
    고치기 전에 `DOCS/remote-screen-codec-design.md` §8(지키는 규칙)과 §4.6(비트열을 바꿀 때)을 읽어라. 남의 코덱 소스에서 표 · 상수를 옮기지 않는다.
  - 원격은 Cisco OpenH264 를 싣지도 실행 중에 받지도 않는다(2026-12-20 걷어냄, 사용자 결정). 되살리지 마라 — 도우미 Cargo.toml 에 openh264 줄이 생기거나
    Cargo.lock 에 openh264 · openh264-sys2 · nasm-rs 가 나타나면 `remote_agent_openh264_is_never_built_from_source` 테스트가 빨갛다.
- **실행 중 받는 외부 도구**(FFmpeg · whisper.cpp · llama.cpp · LSP · Node.js · AI 모델)는 각 배포처에서 직접 받는다.
  우리 릴리스 · 서버에 다시 올려 재배포하지 마라 — 그 순간 GPL 등 그 도구의 배포 의무가 우리에게 온다.

---

## 빌드

```bash
export PATH="$HOME/.cargo/bin:$PATH"    # ← 없으면 cargo를 못 찾는다
npm run tauri build -- --bundles deb    # 로컬 검증은 deb만으로 충분
```

- **`cargo`가 기본 PATH에 없다.** rustup이 `~/.cargo/bin`에 깔았는데 셸 프로필이 PATH에 안 넣는다.
  `npm run tauri build`도 내부적으로 cargo를 부르므로 그냥 실행하면 실패한다.
  도구 호출 사이에 셸 상태가 유지되지 않는 환경이라면 **매 커맨드마다** 붙여야 한다.

- **빌드가 `exit 1`로 끝나도 실패가 아닐 수 있다.** 마지막 서명 단계는 로컬에서 항상 실패한다:
  ```
  Error A public key has been found, but no private key. Make sure to set `TAURI_SIGNING_PRIVATE_KEY`
  ```
  개인키는 CI 시크릿 전용이다. 이 에러 **앞에** `Finished N bundle at: .../*.deb`가 있으면
  설치파일은 완성된 것이다. **성공 판정은 종료 코드가 아니라 번들 파일 존재로 한다.**

- **AppImage는 로컬에서 자주 깨진다** (`failed to run linuxdeploy`). CI는 정상이므로
  로컬 검증에는 `--bundles deb`를 쓴다.

- **`cargo fmt`를 실행하지 마라.** 이 저장소는 rustfmt-clean이 아니라서 전체가 재포맷되고
  무관한 파일 20여 개가 diff에 섞인다(`db.rs`만 400줄+). 실제로 한 번 겪었다.
  포맷팅이 필요하면 별도 커밋으로 분리한다.

- **`CARGO_TARGET_DIR`을 작업마다 새로 만들지 마라.** 폴더 하나가 의존성 전체를 처음부터 다시 빌드해 수~수십 GB가
  된다 — 2026-11-27~30 원격 시제품 작업이 `~/.gpvspike/t-*` 10개를 따로 잡아 96GB를 남겼다(12-04 삭제).
  따로 둬야 하면(dev 앱이 target을 잠금 등) `src-tauri/target/<용도>` 하위 폴더 하나를 재사용한다(`e2e-prod`처럼).
  같은 폴더의 동시 빌드는 cargo가 잠금으로 줄 세울 뿐 깨지지 않는다. 레포 밖에 만든 빌드 폴더·워크트리는
  만든 세션이 작업 끝에 지운다(워크트리를 지우면 그 안의 target도 같이 사라진다).

- **루트에 `vite.config.js`가 생기면 지워라 — vite가 `vite.config.ts` 대신 그것을 읽는다.** 2026-09-03에 `tsc -b`가 떨군 것이 12월까지
  남아 그 뒤 `.ts`에 더한 설정이 로컬에서만 빠졌다. 지금은 `tsconfig.node.json`의 `outDir`이 `node_modules/.tmp`로 보내고, npm 스크립트는
  `--config vite.config.ts`로 고정했으며, `.gitignore`에서도 빼서 다시 생기면 `git status`에 보인다.

- **Linux 빌드는 `openssl-sys`를 vendored로 고정**해 뒀다(`src-tauri/Cargo.toml`).
  native-tls(tiberius/sqlx/lettre/redis)가 시스템 openssl을 요구하는데 `libssl-dev`가 없는
  빌드 호스트에서도 통과하게 하기 위함이다. Windows/macOS는 schannel/Security.framework를
  쓰므로 Linux 타깃에만 걸려 있다 — 전역으로 옮기면 그쪽 로컬 빌드가 깨진다.

### 빌드했으면 반드시 `installers/`로 복사한다

```bash
cp src-tauri/target/release/bundle/deb/Gitpervisor_<버전>_amd64.deb installers/
rm -f installers/Gitpervisor_<이전버전>*
```

사용자는 항상 `installers/`의 deb로 설치한다. 복사를 빼먹으면 **사용자가 옛 바이너리를 설치**한
채로 "왜 안 고쳐지냐"며 엉뚱한 버전을 디버깅하게 된다. 설치를 안내하기 전에 버전을 확인하라:
`dpkg-deb -f installers/*.deb Version`

---

## 검증

### 검증 강도는 변경 크기에 맞춘다 — 기본은 **빠르게**

작은 기능 하나에 워크플로·다중 에이전트 교차검증·전체 e2e를 다는 것은 **과잉이다.**
그렇게 하면 30분이면 끝날 일이 3시간이 된다(2026-09-16 사용자 지적). 등급을 이렇게 나눈다:

| 변경 | 검증 | 하지 마라 |
|---|---|---|
| **작은 것** — 파일 1~2개, 기존 패턴 그대로, 되돌리기 쉬움(UI 문구·스타일·옵션·한 줄 가드) | `tsc --noEmit`(+ Rust면 `cargo check`) · 앱에서 그 동작만 눈으로/CDP로 한 번 | 워크플로, 조사→반증 에이전트, 전체 e2e, 변이 검증 |
| **보통** — 한 기능, 파일 3~5개, 기존 계약 안 | 위 + **관련 스위트 1~2개**(`GPV_E2E_ONLY=<n>`) | 전체 e2e |
| **큰 것** — 공유 경로(`ipc.ts`·스토어·러너·워처·IPC 커맨드), 새 서브시스템, 릴리스 | 전체 e2e · 필요하면 워크플로·반증 | — |

- **전체 e2e는 `node tests/e2e/shard.mjs`(기본 앱 3개 병렬)로 약 4.5분이다**(순차 `run.mjs` 는 13~15분).
  드라이버가 `.dev` identifier 로 직접 빌드하고 프로젝트·설정·WebView2 폴더·픽스처를 샤드마다 가른다 —
  dev 앱이 안 떠 있어도 되고 **설치본 폴더는 못 건드린다**(앱이 exit 3). 로그·session.json·캐시는 dev 앱과
  공유한다. 드라이버는 대개 **설치본 터미널 안**에서 돌므로 설치본 응답을 감시하다 무응답이면 스스로 멈춘다
  (2026-09-17 설치본 멈춤 사고). 그래도 릴리스 전, 또는 공유 경로를 건드렸을 때만 돌린다. 그 외에는 `GPV_E2E_ONLY` 로
  좁힌다(스위트 하나는 대개 10~100초 — `GPV_E2E_ONLY=25 node tests/e2e/shard.mjs 1` 이면 깨끗한 새 앱에서).
  **샤딩에서만 깨지는 실패**는 대개 "앞 스위트가 해 둔 것(뷰어 마운트·커밋·클립보드)에 기댐"이다 —
  배치 규칙과 사례는 `tests/e2e/shard.mjs` 머리 주석.
- **전체 e2e 가 초록이어도 릴리스에서만 깨지는 것은 못 본다** — dev 창은 vite 를 직접 로드해 **CSP 가 없고** 번들도
  아니다. AVIF 변환이 v0.3.1~v0.16.8 내내 설치본에서만 전부 실패했다(코덱 WASM 을 메인 스레드에서 컴파일 → 릴리스 CSP 가
  거절. dev·e2e 는 늘 초록, 일괄 변환은 사유도 안 보여 줬다 — 2026-11-25). 그런 것은 `node tests/e2e/shard.mjs prod`
  (프로덕션 번들 + CSP 가 걸린 실제 Tauri 창)로 잰다. **릴리스 전에는 반드시**, 그리고 WASM·Worker·CSP·번들 경로·
  정적 자산을 건드렸을 때 돌린다. 그런 기능을 새로 넣으면 그 동선을 **훅 없이**(DOM·디스크로) 재는 단언을 prod 블록으로
  붙인다 — 본보기 `tests/e2e/suites/72-avif-convert.mjs`.
- **다중 에이전트 조사·반증 워크플로**는 (a) 원인이 정말 안 잡히거나 (b) 되돌리기 어려운 것
  (데이터 유실·보안·공개 릴리스)일 때만. "이 코드가 왜 이러지"를 5분 안에 읽어서 알 수 있으면 그냥 읽어라.
- **변이 검증**(수정을 되돌려 단언이 빨개지는지)은 **조용히 실패하던 결함**을 고칠 때만. 눈에
  보이는 UI 변경에는 필요 없다.
- 착수 30분이 넘어가면 멈추고 사용자에게 중간 보고한다 — 범위를 줄일지 물어라. 말없이 계속 파는 게 가장 비싸다.
- 사용자가 "빨리"·"간단히"라고 하면 위 등급을 **한 칸 더 내린다.** 반대로 "꼼꼼히"·"전부 확인"이면 올린다.

**그래도 아래 셋은 크기와 무관하게 지킨다**(여기서 아낀 시간이 제일 비싸게 돌아온 자리다):
파일을 쓰거나 지우는 경로 · 보안 경계(경로·스킴·셸 인자) · 릴리스 산출물.

### 통과 판정은 실제 동작으로

**정적 검증만으로 통과시키지 마라.** 이 저장소에서 실제로 배포까지 나갈 뻔했던 결함들이
전부 "컴파일 통과·테스트 통과·CI success" 상태였다. 위 표는 **얼마나 넓게** 볼지를 정하는 것이지,
"안 보고 넘긴다"는 뜻이 아니다 — 좁게 보더라도 **그 동작이 실제로 되는지는 본다.**

- 실행 중인 앱의 프로세스를 볼 때는 **cgroup 기준**으로 센다:
  ```bash
  PID=$(pgrep -x gitpervisor | head -1)
  CG=$(awk -F: '$1=="0"{print $3}' /proc/$PID/cgroup)
  wc -l < "/sys/fs/cgroup${CG}/cgroup.procs"
  ```
  - **`pids.current`를 쓰면 안 된다** — 그건 스레드를 센다(실측: 193 vs 13).
  - **셸에서 앱을 띄우면 안 된다.** 앱이 그 셸의 cgroup을 상속해 측정이 오염된다.
    반드시 GNOME 메뉴/독에서 띄워 `app-gnome-Gitpervisor-<PID>.scope`를 갖게 한다.

- **`/proc/<pid>/stat`은 공백으로 쪼개면 안 된다.** comm에 공백·괄호가 들어간다
  (`notify-rs inoti`). 반드시 **마지막 `)` 뒤부터** 파싱하라. 그 뒤 필드는
  `[0]=state [1]=ppid [2]=pgrp [3]=session`. 코드(`commands/terminal.rs`)는 이미 그렇게 하는데
  검증 스크립트에서 같은 함정에 빠지기 쉽다.

- **`pgrep -f`/`pkill -f`는 자기 자신을 매칭한다.** `pkill -f "sleep 30"`이 그 문자열을 담은
  스크립트 셸까지 죽인다. 대기 루프는 `ps -eo comm | grep -qE '^(cargo|rustc)$'` 처럼
  자기 명령줄과 겹치지 않는 조건을 쓰고, 대상 프로세스는 PID 파일로 정확히 식별하라.

- 로그 타임스탬프는 **UTC**, `session.json`은 **로컬(KST)**이다. 9시간 차를 잊고 비교하면
  "이 시각에 죽었다" 같은 결론이 통째로 어긋난다.

---

## 배포

**`/release` 스킬을 쓴다** (`.claude/skills/release/SKILL.md` — Windows 개발기 전용 주의는 그 끝 절).
절차·함정이 거기 정리돼 있다. 핵심만:

- 버전은 **5곳**을 함께 올린다: `package.json`, `package-lock.json`, `src-tauri/Cargo.toml`,
  `src-tauri/tauri.conf.json`, `src-tauri/Cargo.lock`. 뒤의 둘은 파생 파일이라 도구로 맞춘다
  (`npm install --package-lock-only`, `src-tauri`에서 `cargo metadata --format-version 1`).
  **`package-lock.json`이 오래 빠져 있었다** — v0.5.1 시점에 0.5.0에 멈춰 있었고,
  `npm ci`는 lock의 버전을 그대로 쓰므로 CI 산출물 메타데이터가 조용히 어긋난다.
- 릴리스는 **태그 푸시 → CI** 경로여야 한다. 서명(`.sig`)과 `latest.json`은 CI에서만 생성된다.
  로컬 deb를 릴리스에 수동 업로드하면 자동 업데이트가 깨진다.
- 사이트(gitpervisor.aickyway.com)는 코드 수정이 필요 없다 — 최신 릴리스를 런타임에 읽는다.
  ISR 1시간 캐시가 있으니 **태그를 먼저 밀고, main은 릴리스가 공개된 뒤에** 푸시한다 — 그 푸시가
  사이트를 새로 배포시켜 곧바로 새 버전을 가리킨다(v0.8.1 실측: main 푸시 2분 뒤 반영).
- **릴리스 검증은 에셋 개수가 아니라 `latest.json`의 플랫폼 키로 한다.**
  ```bash
  curl -sL ".../releases/download/v<버전>/latest.json" \
    | python3 -c "import json,sys; print(sorted(json.load(sys.stdin)['platforms']))"
  ```
  darwin/linux/windows가 다 있어야 한다. v0.3.2~v0.3.4는 에셋도 다 생기고 CI도 success였지만
  **macOS만 자동 업데이트가 죽어 있었다** — macOS 매트릭스에 `app` 번들이 빠져 있었기 때문이다
  (업데이터는 `.dmg`가 아니라 `.app.tar.gz`를 쓴다). 겉으로는 아무 문제가 없어 보이는 유형이다.
- **Windows Authenticode 서명은 CI가 번들링 중에 한다** (Azure 서명 시크릿 6개 존재 시 —
  `DOCS/windows-code-signing.md`). **지금은 시크릿이 없어 setup.exe가 무서명(NotSigned)이다.** 무서명 setup.exe는 AhnLab V3 '앱 격리 검사'·SmartScreen에
  걸려 설치가 막힌다(v0.3.5 실사례). **릴리스 에셋을 사후 서명하지 마라** — 파일이 바뀌어
  업데이터 `.sig` 검증이 통째로 깨진다. 이것도 겉으로는 멀쩡해 보이는 유형이다.
- **macOS 앱은 CI가 자체 서명 인증서로 서명한다** (시크릿 `MACOS_SIGNING_P12`·`_PASSWORD` 존재 시 —
  `DOCS/macos-code-signing.md`). 무서명이면 Downloads 접근 허용 같은 TCC 권한이 저장되지 않아 매번
  다시 뜬다. **인증서를 바꾸지 마라** — 신원이 바뀌면 모든 macOS 사용자에게 권한 창이 한 번씩 다시 뜬다.

---

## 이 앱 특유의 함정

- **"dev는 되는데 설치본만 이상하다" = 거의 항상 런치 환경변수 차이다.**
  GNOME 메뉴/systemd로 띄우면 터미널에서 띄울 때 있던 환경변수가 없다.
  - `TERM` 없음 → PTY 셸의 terminfo 조회 실패 → zsh 자동완성·하이라이트가 입력줄을 깨뜨린다.
    그래서 `term_open`이 `TERM`/`COLORTERM`을 **명시 설정**한다(지우지 마라).
  - `GTK_IM_MODULE` 없음 → 한글 입력 깨짐. `lib.rs`의 `run()` 초입에서 보정한다.
  - 비교 방법: `systemctl --user show-environment` vs 터미널 `env`,
    PTY 셸이 실제 받은 값은 `/proc/<zsh>/environ`.

- **자식 프로세스는 앱의 cgroup을 상속한다.** 2026-08-01에 이것 때문에 프로세스가 387개까지
  쌓여 systemd-oomd가 앱을 통째로 SIGKILL 했다. 새로 외부 프로그램을 띄우는 코드를 쓸 때는
  기존 `spawn_launcher()`(`commands/open.rs`)를 써라 — `systemd-run --user --scope` 위임과
  좀비 회수가 들어 있다. **`--scope`를 `--service-type=exec`로 바꾸지 마라**: service 유닛은
  런처가 종료하는 순간 cgroup을 통째로 SIGTERM 해 방금 띄운 브라우저를 죽이면서
  exit 0을 돌려준다(무성 실패). 회귀 방지 단언이 테스트에 있다.

- **같은 `Channel` 객체를 두 번 `invoke`에 넘기지 마라 — 출력이 조용히 영구 정지한다.**
  Tauri v2의 Channel은 순서 보장을 위해 양쪽에 인덱스 카운터를 둔다. JS는 `nextMessageIndex`가
  아닌 메시지를 `pendingMessages`에 쌓아 두고(`@tauri-apps/api/core.js`), Rust는 `__CHANNEL__:<id>`
  를 역직렬화할 때마다 **카운터 0짜리 새 Channel**을 만든다. 이미 N개를 받은 채널을 다시 넘기면
  이후 메시지 인덱스가 0부터라 전부 대기열로 들어가 **한 줄도 그려지지 않는다.** 예외도 로그도
  없다. 2026-08-28에 `reattachAllTerminals`가 정확히 이 실수를 하고 있었다 — 모아보기 별도 창을
  닫으면 메인 터미널이 멈춘 화면이 됐다. 재연결은 반드시 `attachOutputChannel()`로 새 채널을 만든다.

- **다른 창이 터미널을 가져갔다 돌려주면 크기도 되돌려야 한다.** 저쪽 창이 자기 셀 크기로
  `term_resize`를 보냈는데, 이쪽 xterm은 내내 큰 상태라 `fit()`이 아무것도 안 바꿔 `onResize`가
  발화하지 않는다 → PTY만 작게 남아 TUI가 화면 왼쪽 일부에만 그려진다. `reattachAllTerminals`가
  값이 같아도 `resyncTerminalSizeImpl`로 강제로 다시 보낸다. 회귀 체크는 e2e 14 `#2b`
  (셸에게 `$Host.UI.RawUI.WindowSize.Width`를 직접 물어 진짜 ConPTY 폭을 확인한다).

- **크기 통보를 한 번만 놓쳐도 PTY는 옛 크기에 영구히 박제된다** — `onResize`는 `fit()`이 크기를
  **바꿀 때만** 뜨므로 되돌릴 계기가 없다. 2026-09-23 실사례: 분리 창은 950×1028인데 PTY는 분리
  시점 900×600(37행) 그대로라, Claude Code TUI가 창 위쪽 37행에만 그려진 채 하루를 갔다. 놓치는
  경로가 여럿이라(가려진 창의 ResizeObserver 지연·최소화 중 크기 변경·절전 복귀) 원인을 하나씩
  막는 대신 코어가 자가 복구한다 — 리사이즈가 멎고 250ms 뒤, 그리고 창이 다시 보일 때 마지막
  크기를 한 번 더 보낸다(`lib/terminal.ts`의 `scheduleSizeResync`). 같은 크기 재통보는 사실상
  공짜다(실측: 크기가 바뀌면 재그리기 2.2KB, 같으면 0.1KB 유휴 잡음뿐). 회귀 체크는 e2e 13.

- **PTY를 종료할 때는 셸 PID 하나만 죽이면 안 된다.** 셸의 job들은 다른 프로세스 그룹에 있고,
  `setsid`로 갈라진 자손은 killpg로도 안 닿는다. `terminate_tree()`가 세션 스캔 + ppid 폐포로
  전부 거둔다. 같은 위 사건의 주범이었다.

- **좀비는 `cgroup.procs`에 나타나지 않는다**(커널 6.8 실측). oomd가 세는 개수도 그 기준이므로,
  "프로세스가 몇 개 쌓였나"를 볼 때 좀비는 별도로 `/proc` 스캔해야 한다.

- 배경 원인·수정 내역 전체는 `DOCS/process-leak-postmortem.md`,
  조기경보 설계는 `DOCS/health-watchdog-design.md`에 있다.

---

## Figvisor — 함께 싣는 디자인 도구

- 오픈소스 FigCraft 데스크톱 앱의 **수정판**이다. 릴리스 설치 파일에 메인 exe 옆 별도 실행 파일로 실리고(externalBin,
  `src-tauri/tauri.remote-bins.conf.json`), 앱은 별도 프로세스로 띄운다(`commands/figvisor.rs` — 없으면 버튼이 숨는다).
- 빌드는 `node scripts/figvisor-native/build.mjs [--work <폴더>]` — 업스트림을 고정 커밋으로 **저장소 밖** 작업 폴더에 받아
  `patches/` 를 걸고 검사한 뒤 `src-tauri/binaries/` 에 놓는다. CI 는 `.github/actions/figvisor-bin` 이 캐시에서 꺼내거나 빌드한다.
- 지우지 마라: `patches/.gitattributes` 의 `-text`(0002 에 업스트림 CR 이 있다) · 0004 의 코덱 제거(되살리지 않는다) ·
  0005 의 업데이터 · 링크 등록 끄기 · 0007 의 이미지 디코더 제거(카메라 RAW · JPEG XL · OpenEXR 의 코드는 되살리지 않는다 —
  HEIC · AVIF · RAW 는 0008 이 OS 디코더로 열고, 못 여는 HEIC · AVIF 는 0011 이, JPEG XL · OpenEXR 은 0016 이 OS 디코더나 사용자의 FFmpeg 로 연다) · 0009 의 내장 테마 둘(Adwaita · Breeze) 빼기 — `vendor/craft-theme` 사본은 판을 올릴 때
  다시 만든다(`PROVENANCE.md`) · build.mjs 의 코덱 · 이미지 형식 · 표장 검사.
- 패치 안의 `vendor/os-still` 은 `scripts/native-editor-shared/os-still` 의 사본이다 — 원본을 고치면 다시 복사해 패치를 다시 뽑는다.
- 업스트림 판 올리기는 `scripts/figvisor-native/PROVENANCE.md`. 패치 · build.mjs 를 바꾸면 **main 을 먼저 밀어**
  `figvisor.yml` 이 캐시를 데우고 세 OS 빌드를 확인하게 한 뒤 태그를 민다(태그 실행은 main 캐시만 읽는다).

## Filmvisor — 함께 싣는 영상 편집기

- 오픈소스 FilmCraft 데스크톱 앱의 **수정판**이고 싣는 방식은 Figvisor 와 같다. 두 편집기의 앱 쪽 공용 코드는 `commands/bundled_editor.rs`,
  빌드 공용 코드는 `scripts/native-editor-build.mjs`, CI 는 `.github/actions/native-editor-bin` 과 `native-editors.yml` 이다. 편집기를
  더하려면 이 넷에 얹는다(`figvisor-native/build.mjs` 는 캐시 키라서 아직 옛 모양 그대로다).
- 빌드는 `node scripts/filmvisor-native/build.mjs [--work <폴더>]`. 패치 · build.mjs 를 바꿨을 때의 순서(main 먼저)도 같다.
- Adwaita · Breeze 내장 테마는 `vendor/craft-theme` 사본으로 뺐다(0015). 되살리지 마라 — 판을 올릴 때 사본을 다시 만든다(`PROVENANCE.md`).
- 10비트 · 투명 중간 파일은 자체 형식이다(0016 · 0017, `crates/intermediate`) — 앱 내부용이라 내보내기 목록에 넣지 않는다. 비트열을 고치기 전에 지킬 것:
  띠는 표준 재시작 표시(RSTn)로 찾고(위치 표만으로 찾지 않는다), 화질 값은 호출마다 하나로 고정하며, 산술 부호화 · JPEG-LS 를 넣지 않고,
  남의 코덱 소스에서 표 · 상수를 옮기지 않는다.
- **영상 · 소리 코덱은 OS 와 그래픽 드라이버 것만 부른다.** 예외는 **디코드만** 둘이다 — 0011 이 되살린 MPEG-1/2 영상(인코더 · TS/PS 분리는 계속 금지)과
  0013 의 AC-3 소리(`vendor/ac3` 사본 — E-AC-3 · 인코더는 뺐고 craft-audio 의 `ac3-decode` 는 계속 끈다).
  0006 이 뺀 나머지 구현(H.264 · HEVC · VP8/9 · AV1 · AAC · ProRes · DNx · E-AC-3 · Opus)과 0007 이 뺀 나머지 이미지 형식을 되살리지 마라 —
  build.mjs 의 `leftOut` 검사가 잡는다. OpenEXR 은 0018 · 0084 · 0085 · 0087 · 0088 이 무압축 · RLE · ZIPS · ZIP · PIZ · PXR24 · ZSTD 읽기만 되살렸다(`vendor/exr` 사본 — B44 · DWA · HTJ2K · LJ2K 의
  손실 칸을 푸는 구현과 쓰기는 되살리지 마라). 그 압축은 무손실 부분만 우리가 풀고 손실 칸은 다시 싸서 사용자의 FFmpeg 가 푼다(0087 ~ 0089, `still/exr/packed.rs` · `components.rs`). HEIC · AVIF · RAW 는 0014 가, JPEG XL 은 0073 이 운영체제 디코더로 열고, 운영체제가 못 여는
  HEIC · AVIF · JPEG XL 은 사용자의 FFmpeg 로 연다(0046 · 0073) — HEIF 그릇을 우리 코드로 풀지 않는다(`vendor/os-still` 사본 — 원본을 고치면 다시 복사해 패치를
  다시 뽑는다). `crates/stream-headers` 에는 머리 파서만 둔다(픽셀을 푸는 표 · 코드 금지).
- 전체 시험은 `--test-threads 8` 이하로 돌린다. 24스레드면 프로세스 하나가 메모리 38GB 를 잡는다(2026-12-25, `PROVENANCE.md`).
- 10비트 H.264 · 2패스 · MXF 내보내기와, 운영체제 · 드라이버 인코더가 하나도 없는 PC 의 H.264 · HEVC · AAC 쓰기도 사용자의 FFmpeg 에 맡긴다(0068). MXF 속 H.264 에 B 프레임을 되살리지 않는다(0071 — FFmpeg 의 MXF 색인이 표시 순서를 틀리게 적는다).
- 앱이 못 여는 형식(TS/PS · ProRes · DNx · E-AC-3 등)은 사용자가 받은 FFmpeg 로 변환해 연다(0009 의 다리 — 환경변수 `FILMVISOR_FFMPEG` 로 경로를 넘긴다. 켜 둔 뒤에 받거나 바꾼 것은
  `<데이터>/ffmpeg-path.txt` 에 적어 알리고 세 편집기가 따라간다 — 0091 · Figvisor 0019 · Pdfvisor 0069, `commands/bundled_editor.rs`). FFmpeg 를 설치 파일에 싣지 않는다.

## Pdfvisor — 함께 싣는 PDF 편집기

- 오픈소스 PdfCraft 데스크톱 앱의 **수정판**이다. 싣는 방식 · 빌드 · CI · 고치는 순서(main 먼저)는 Filmvisor 와 같다
  (`node scripts/pdfvisor-native/build.mjs [--work <폴더>]`). 앱 안 PDF 뷰어는 그대로 있고, Pdfvisor 는 기능 모음 버튼과 파일 우클릭으로 연다.
- **한글은 컴퓨터에 깔린 한국어 글꼴에서 쓴 글자만 문서에 넣어 쓴다**(0010 — 글꼴은 싣지 않는다. 넣기를 막은 글꼴은 `fsType` 으로 거른다).
  이모지는 앱에 실린 흑백 Noto Emoji 에서, 옛한글은 깔린 글꼴의 자모 기능으로 넣는다(0042 · 0043). 안 되는 것과 한계는 `PROVENANCE.md` 「알려진 한계」.
- **텍스트 인식은 Windows · macOS 에서 운영체제의 글자 인식을 쓴다**(0011, `crates/ocr/src/system.rs`). Linux 는 Tesseract 이고, 모델은 싣지 않는다.
- **HEIC · AVIF · 카메라 RAW 사진은 운영체제의 디코더로 열어 PDF 에 넣는다**(0013 — 디코더는 싣지 않는다. 못 여는 HEIC · AVIF 와 JPEG XL · OpenEXR 은 사용자의 FFmpeg 로, 0031 · 0049). 패치 안의 `vendor/os-still` 은
  `scripts/native-editor-shared/os-still` 의 사본이다 — 원본을 고치면 다시 복사해 패치를 다시 뽑는다.
- Adwaita · Breeze 내장 테마는 `vendor/craft-theme` 사본으로 뺐다(0014). 되살리지 마라 — 판을 올릴 때 사본을 다시 만든다(`PROVENANCE.md`).
- 쪽 보기의 스크롤은 `vendor/craft-pages` 사본에서 고친다(0018 · 0019). 바깥(`crates/ui-egui`)에서 쪽 자리를 보정하는 코드를 다시 넣지 않는다.
- 되살리지 마라: 0007 이 뺀 OpenEXR · JPEG XL · PRC 3D, 0008 이 뺀 글꼴(JetBrains Mono · Dancing Script), OCR 모델(CC BY-SA).
  `vendor/craft-image-codecs` 는 craft-libs 사본이라 판을 올릴 때 새 rev 에서 다시 만든다(`PROVENANCE.md`).

## 오피스 도구 — 함께 싣는 Sheetvisor · Wordvisor · Deckvisor

- 오픈소스 GridCraft · WordCraft · DeckCraft **웹(WASM) 판의 수정판**이다. 별도 창에서 전용 스킴 `gpvoffice` 로 뜬다(`commands/office_app.rs`).
  네이티브로 싣지 않는 이유는 설치 파일 크기다 — 숫자와 계약은 `scripts/office-apps/README.md`.
- 빌드는 `node scripts/office-apps/build.mjs all` → `src-tauri/office-apps/`(gitignore). 없으면 기능 모음의 칸이 숨는다. CI 는 `office-apps` 잡이
  한 번 만들어 네 OS 에 나눠 준다. 입력을 바꾸면 Figvisor 처럼 **main 을 먼저 밀고** `office-apps.yml` 이 끝난 뒤 태그를 민다.
- **그 창에 파일 경로 · capability · 다른 앱 커맨드를 주지 마라.** 남이 만든 문서를 해석하는 창이다. 저장할 곳은 Rust 가 창마다 들고 있다.
- 저장은 문서를 통째로 다시 쓴다 — 도구가 모르는 기능은 사라질 수 있다. `office_app_replace_file` 의 원본 백업(`office-backups`)을 빼지 마라.
- 글꼴은 싣지 않는다(OS 글꼴을 읽어 넘긴다). 코덱 · 이미지 형식 · 표장 · 크기 상한은 build.mjs 가 검사한다.

## 문서 위치

| 무엇 | 어디 |
|---|---|
| 배포 절차·함정 | `.claude/skills/release/SKILL.md` |
| Windows 코드서명(유료·구현완료) | `DOCS/windows-code-signing.md` |
| Windows 코드서명(무료·미구현 설계) | `DOCS/signpath-free-signing-design.md` |
| macOS 코드서명(자체 서명·구현완료) | `DOCS/macos-code-signing.md` |
| OOM 사건 원인·수정 로드맵 | `DOCS/process-leak-postmortem.md` |
| 조기경보(health) 설계 | `DOCS/health-watchdog-design.md` |
| 알려진 증상별 해결 | `DOCS/TROUBLESHOOTING.md` |
| 기능별 설계 | `DOCS/*-design.md` |
| 오피스 도구 계약 · 빌드 · 출처 | `scripts/office-apps/README.md` · `<도구>/PROVENANCE.md` |
| Figvisor 출처 · 패치 · 판 올리기 | `scripts/figvisor-native/PROVENANCE.md` · `LICENSES.md` |
| Filmvisor 출처 · 패치 · 판 올리기 | `scripts/filmvisor-native/PROVENANCE.md` · `LICENSES.md` |
| Pdfvisor 출처 · 패치 · 판 올리기 | `scripts/pdfvisor-native/PROVENANCE.md` · `LICENSES.md` |
