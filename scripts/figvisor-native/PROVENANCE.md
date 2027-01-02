# Figvisor 네이티브 판 — 출처 기록

Figvisor 는 오픈소스 FigCraft 의 **데스크톱 앱(`apps/figcraft`)** 을 고쳐 빌드한 것이다. 실행 파일 `figvisor[.exe]` 로
Gitpervisor 설치 파일에 함께 실린다(Tauri externalBin, `src-tauri/binaries/figvisor-<타깃 트리플>[.exe]`).
Gitpervisor 는 그것을 `FIGCRAFT_CONFIG_DIR=<Gitpervisor 데이터>/figvisor` 와 함께, 인자 없이 또는 `--fresh -- <파일>` 로 띄운다
(`src-tauri/src/commands/figvisor.rs`).

이 문서는 무엇을 어디서 가져왔고 무엇을 고쳤는지, 어떤 도구로 빌드했는지를 적는다. 빌드는 `build.mjs` 가 재현하고,
라이선스 검토는 `LICENSES.md`, 설치본에 싣는 고지 전문은 `FIGVISOR-NOTICES.txt`(build.mjs 가 만든다)에 있다.

- 라이선스 선택: FigCraft 는 `MIT OR Apache-2.0` 이고 우리는 **MIT** 를 고른다. 업스트림 `LICENSE-MIT` · `LICENSE-APACHE` ·
  `NOTICE` · `ATTRIBUTION.md` 는 원문 그대로 `FIGVISOR-NOTICES.txt` 에 싣는다(Apache §4(d) 의 NOTICE 조건도 함께 지킨다).
- 웹(WASM) 판으로 시작했다가 버렸다(2026-12-18). 패치 0001~0003 은 그때 만든 것이라 머리 주석이 웹 판 기준이다.

## 업스트림 저장소와 고정 커밋

| 저장소 | 커밋 | 쓰는 방식 |
|---|---|---|
| https://github.com/storytold/figcraft | `8484515ecdaaeb1da86e4a452cad52b4d9bd5857` (태그 v0.21.0, 커밋 날짜 2026-12-16) | 소스를 받아 `patches/` 를 차례로 건 뒤 `-p figcraft` 만 빌드한다 |
| https://github.com/storytold/craft-libs | `6086036ba1adcaca4dc460da2810a870b02a837a` | cargo git 의존성. 고치지 않는다(Cargo.lock 에 고정, 0009 뒤 65개 패키지). `craft-theme` 만 0009 의 `vendor/craft-theme` 사본을 쓴다 |
| https://github.com/storytold/egui | `c4550042e06a4bb43b2c453464b21e247e295dff` | cargo git 의존성(egui 포크, `[patch]`). 고치지 않는다 |
| https://github.com/storytold/winit | `3fd7ae64762f82a73b78bd24f453f82c4291067d` | cargo git 의존성(winit 포크). 고치지 않는다 |
| https://github.com/storytold/craft-ai-integrations | `d94a3593adcff504eaaad9e5aee4c84fd2f07a72` | cargo git 의존성(`craft-ai-agents` 하나). 고치지 않는다 |
| https://github.com/storytold/craft-fonts | — | **쓰지 않는다.** 네이티브 판은 시스템 글꼴을 쓴다(`CRAFT_FONTS_DIR` 을 없는 경로로 덮는다) |

git 의존성 rev 는 업스트림 `Cargo.lock` 의 `source = "git+…?rev=…"` 줄 그대로다. 패치 0004 가 Cargo.lock 에서 패키지 다섯 개
(craft-audio · craft-heif · craft-media · craft-video · heic-rs)를, 0007 이 카메라 RAW · JPEG XL · OpenEXR 구현과 그것만 쓰던
패키지 29개를 뺐고, 0008 이 `os-still`(`vendor/os-still`) 하나를 더했고, 0009 가 `craft-theme` 을 git 의존성에서
`vendor/craft-theme` 사본으로 바꿨을 뿐 rev 는 바꾸지 않는다.

## 패치가 고친 원본 파일

`patches/*.patch` 열여덟 개를 번호순으로 `git apply` 한다(0005 · 0008 · 0010 · 0016 은 바이너리 파일이 있어 `git diff --binary` 형식). 각 패치 머리에
영어로 무엇 · 왜를 적었다. v0.21.0 에 0001→0018 을 차례로 걸면 트리가 `1afc7b94fd1056abf29433270727021e6bd4beff` 이 된다
(2027-01-02 확인 — build.mjs 가 버리는 인덱스에 업스트림 SHA + 패치를 건 트리와 작업 사본 트리를 비교한다. 0001→0017 까지의 트리는 `73d1966f0aee94849a598c1876857e006391c50d`, 0001→0015 까지의 트리는 `ce9530fe56ab4497f6fd9ebac89297f6bb7d424e`, 0001→0014 까지의 트리는 `27e75978f3043e9c227d9daf8b04ed81d5caecc1`, 0001→0013 까지의 트리는 `e4d25a2e9467904e9d45bec9e6c28be1b57968f0`,
0001→0012 까지는 `78a98cc43c74a2f242daf8b4f62296a7b83ed6d6`, 0001→0011 까지는 `7fafba8e9759c69014be69a82ab8f785ce3a7f1a`,
0001→0010 까지는 `59552fba33d7915d9d09861fe1c558b71e0e9f50`, 0001→0009 까지의 트리는 `58146a63cfc1bc4bf1361590b566d7386ef5f1f3`, 0001→0008 까지는
`15587e0f536a155b034ce9821ce846a034adba43`, 0001→0007 까지는
`b957b7b42f7588f194dbe6f1dd36a1792cc8512a`, 0001→0006 까지는
`2d85e89a9c61d30eb2b3024ea11da531eede0d4a`, 0001→0005 까지는 `7dee56f591e8f414a8ed6bf2a47c417159095f38`). `patches/.gitattributes` 의 `*.patch -text` 는
지우지 마라: 0002 의 `framework.rs` 헝크는 업스트림 파일의 CR 을 담고 있어, 루트의 `* text=auto eol=lf` 가 적용되면 CR 이
빠져 패치가 걸리지 않는다.

### 0001-remove-upstream-brand-marks.patch — ArtCraft 표장 제거

근거: 업스트림 `docs/brand/LICENSE-brand.txt` 의 "Forks and modified versions" 절.

| 원본 파일 | 변경 |
|---|---|
| `crates/ui-egui/src/dialogs.rs` | About 에서 스위트 문장 · `getartcraft.com` 링크 · Discord 초대 · "Made by the ArtCraft team" 줄을 빼고, "Based on FigCraft, dual-licensed MIT OR Apache-2.0." 와 `github.com/storytold/figcraft` 링크를 넣었다 |
| `crates/ui-egui/src/app/commands.rs` | 도움말(`open.help`)이 브랜드 사이트 대신 업스트림 README 를 연다 |
| `crates/ui-egui/locales/*.toml` 27개(`es-419` 는 해당 키 없음) | 지운 문자열 셋의 번역 줄을 뺐다(번역문에도 ArtCraft 이름이 있다). 새 문자열 둘은 `en` · `ko` 에만 넣었다 |

### 0002-figvisor-display-name.patch — 화면에 보이는 이름을 Figvisor 로

파일 형식(`.figcraft`) · 호스트 메시지(`figcraft:*`) · 저장소 키 · 크레이트 이름은 호환을 위해 그대로 둔다.

| 원본 파일 | 변경 |
|---|---|
| `crates/ui-egui/src/theme.rs` | 두 색 워드마크 "Fig"+"Craft" → "Fig"+"visor" |
| `crates/ui-egui/locales/en.toml`, `ko.toml` | 키는 두고 값만: "About FigCraft" → "About Figvisor" / "Figvisor 정보", 내부 오류 중지 문구 |
| `crates/ui-egui/src/framework.rs` | 프레임워크 대화상자의 앱 이름(`AppInfo.name`). `id: "figcraft"` 는 그대로 |
| `apps/figcraft-web/index.html`, `apps/figcraft-web/src/web.rs` | 웹 판 전용(네이티브 빌드에는 들어가지 않는다) |

### 0003-neutral-app-icon.patch — 카멜레온 아이콘 대신 중립 도형

| 원본 파일 | 변경 |
|---|---|
| `crates/ui-egui/src/theme.rs` | `paint_app_icon` 이 카멜레온 PNG 대신 둥근 사각형 + 프레임 선을 코드로 그린다 |
| `crates/ui-egui/src/icons/draw.rs` | 왼쪽 레일 메인 메뉴 버튼 `Icon::Logo`(카멜레온 꼬리)를 모서리 점이 있는 프레임으로 |

### 0004-no-patent-encumbered-codecs.patch — 특허가 걸린 코덱 제거

근거: CLAUDE.md 「라이선스」(H.264 · HEVC · AAC 같은 코덱을 소스에서 빌드해 배포하지 않는다). 업스트림 데스크톱 판은 이 코덱들을
끄는 피처 없이 컴파일한다. 브라우저 판이 이미 코덱 없이 도는 경로(`video_web.rs` · `audio_web.rs`)를 모든 타깃이 타게 했다.

| 원본 파일 | 변경 |
|---|---|
| `crates/format/Cargo.toml` | craft-video · craft-audio · craft-media · craft-heif 의존성과 코덱 dev-deps 를 뺐다. craft-image-codecs 는 `default` 피처만(`heif` · `avif-decode` 없음). `mp4-encode` · `test-support` 는 부르는 크레이트가 있어 빈 피처로 남겼다 |
| `crates/render/Cargo.toml` | craft-image-codecs `default` 피처만 |
| `crates/engine/Cargo.toml` | dev-dep craft-heif 를 뺐다 |
| `Cargo.lock` | 위 다섯 패키지가 그래프에서 빠졌다(53줄 삭제) |
| `crates/format/src/lib.rs` | `audio` · `video` 모듈이 모든 타깃에서 `*_web.rs` 를 쓴다. HEIF · AVIF 이미지 · MP4/WebM 파일을 이유와 함께 거절한다(HEIF · AVIF 이미지는 0008 이 OS 디코더로 연다). 문서에 이미 든 그런 바이트는 저장 · 열기를 거쳐도 보존된다 |
| `crates/format/src/{audio,video}_web.rs` | 거절 문구에서 "desktop app" 을 뺐다 |
| `crates/engine/src/cmd/animation/video.rs` | `motion.export` MP4/WebM 이 "isn't supported in this version: it has no video encoder" 를 돌려준다. 사운드트랙 인코더를 뺐다 |
| `crates/ui-egui/src/menus.rs` | `platform_hides` 가 `motion.export`(File ▸ Export animation as MP4…)를 모든 타깃에서 숨긴다 |
| `crates/ui-egui/src/dialogs/export.rs` | Export 대화상자의 WebM · MP4 줄을 숨긴다 |
| `crates/ui-egui/src/{lib.rs,control_async.rs,present.rs,motion/sound.rs,motion/sound_output.rs,widgets/video_fill.rs}`, `crates/engine/src/{lib.rs,cmd/animation.rs,cmd/proto_video.rs}`, `crates/format/src/{fig.rs,rest.rs}`, `crates/render/src/lib.rs` | 지운 코덱을 쓰는 테스트 모듈을 `#[cfg(false)]` 로 뺐다 |
| `crates/format/src/codec_free_tests.rs`(새 파일), `crates/engine/src/image_place_queue_tests.rs`, `crates/ui-egui/src/export_preview_tests.rs`, `crates/format/src/fig/export_tests.rs`, `apps/figcraft-cli/src/files.rs`, `crates/mcp/tests/it/main.rs` | 테스트: 거절 · 바이트 보존을 새로 확인하고, 코덱이 필요한 테스트를 뺐다 |

### 0005-native-identity-no-updater.patch — 업데이터 · 링크 등록 · 원본 이름 · 아이콘

근거: Gitpervisor 가 이 수정판을 직접 싣고 갱신한다. 업스트림 업데이터는 시작할 때 GitHub 릴리스를 확인하고 업스트림 설치 파일로
자신을 갈아 끼운다. figcraft:// 등록은 따로 깔린 FigCraft 의 초대 링크를 가로챈다.

| 원본 파일 | 변경 |
|---|---|
| `apps/figcraft/src/main.rs` | 늘 `disable_updates()`. `--finish-update` 도우미를 지웠다. 초대 링크 등록(`links::system()` · `invite_links_startup`)을 지웠다 — 인자로 받은 링크로 참여하는 기능은 그대로 |
| `crates/ui-egui/src/toolbar.rs` | 도움말(?) 메뉴의 "Check for updates…" 를 숨긴다 |
| `crates/ui-egui/src/menus.rs` | `platform_hides()` 가 "Edit in PhotoCraft" 를 메뉴 막대 · 컨텍스트 메뉴 · 팔레트에서 뺀다(0004 가 고친 같은 줄) |
| `crates/engine/src/catalog.rs`, `crates/engine/src/cmd/view.rs` | `help.about` 의 영어 라벨 "About Figvisor"(영어 UI 의 도움말 메뉴 · 팔레트 · MCP). 번역은 id 로 찾으므로 영향 없음 |
| `crates/ui-egui/src/channel.rs` | `name()` 의 stable 값이 "Figvisor" — 창 제목 "<파일> – Figvisor", macOS 앱 메뉴 |
| `apps/figcraft/build.rs` | VERSIONINFO: ProductName · FileDescription "Figvisor", CompanyName "Gitpervisor", OriginalFilename `figvisor.exe`, LegalCopyright "Based on FigCraft © its contributors (MIT OR Apache-2.0)" |
| `apps/figcraft/src/startup.rs`, `crates/ui-egui/src/dialogs.rs` | 그래픽 오류 상자 제목, 예시 명령의 `figvisor.exe` |
| `apps/figcraft/src/services.rs` | `FIGCRAFT_CONFIG_DIR` 이 없을 때의 설정 폴더 이름이 "Figvisor"(원본 FigCraft 설정과 섞이지 않게). 변수 이름은 그대로 |
| `assets/app-icon/figcraft.ico`, `assets/app-icon/figcraft-256.png`, `assets/app-icon/hicolor/{128x128,256x256}/apps/ai.storyteller.figcraft.png` | 0003 의 프레임 도형을 그 크기로 그린 그림(파일 이름은 그대로 — 바이너리가 이 경로로 싣는다) |
| `crates/ui-egui/locales/en.toml`, `ko.toml` | 실행 중인 앱 이름을 부르는 값(창 열기 실패 · 가져오기 안내 · AI 키 안내 · 플러그인 샌드박스 · 플러그인 네트워크 권한 · 잘라내기 토스트 · 다른 창 폴더 충돌 · 동영상 소리 · 가져오기 알림 · 개발 비교 · ko `help.about`). FigCraft 서버 · figcraft:// 링크 · 웹 호스트 페이지 · 출처 표기 문구는 그대로 |
| `crates/ui-egui/src/{i18n/tests.rs,vectorize_menu_tests.rs}`, `apps/figcraft/src/settings_dir_tests.rs` | 위 변경에 맞춘 테스트 |

### 0006-single-instance.patch — 설정 폴더 하나당 프로세스 하나

근거: 업스트림 앱에는 단일 인스턴스 장치가 없다. Gitpervisor 가 파일을 열 때마다 새 프로세스(약 850MB)가 떴고, 인자 없이 다시
띄우면 지난 세션을 또 복원해 같은 파일이 두 프로세스에 열렸다(나중에 저장한 쪽이 덮는다).

| 원본 파일 | 변경 |
|---|---|
| `apps/figcraft/src/single_instance.rs`(새 파일) | 첫 실행이 `<설정 폴더>/instance.lock` 에 OS 배타 잠금(`File::try_lock`)을 수명 내내 쥐고, 127.0.0.1 임시 포트와 토큰(craft-control `new_token`)을 `instance.json` 에 원자적으로 쓴다(Unix 0600). 잠금을 못 얻은 실행은 창을 만들기 전에 파일 절대경로를 한 줄 JSON 으로 넘기고 `ok` 를 받으면 exit 0. `ok` 는 받는 쪽의 프레임이 파일을 실제로 연 뒤에만 온다(최대 30초, 0012) — 못 열면 파일을 도로 빼고 답 없이 끊으므로, 첫 프레임 전에 그래픽 재시작 · 크래시 · 멈춤이 난 프로세스에 넘긴 파일이 사라지지 않는다. 30초 동안 잠금 → 전달을 되풀이하고(낡은 instance.json 은 잠금이 풀려 있어 믿지 않는다), 끝내 실패하면 알리고 끝난다(0012). 받는 쪽은 토큰이 맞을 때만 `file.open`(run_user, CLI 파일 인자와 같은 길)으로 열고 주 창을 최소화 해제 · 포커스한다. 메시지 64KiB · 한 줄 전체 2초 제한. Windows 는 보내는 쪽이 `AllowSetForegroundWindow(pid)`(winsafe, 기존 의존성) |
| `apps/figcraft/src/main.rs` | 인자 해석 직후 · 글꼴 · 설정 로드 전에 결정. `--control` / `FIGCRAFT_CONTROL_PORT` · 자동화 루트(`--automation-*-root`) 실행과 설정 폴더 없는 실행은 건너뛴다(루트 실행이 주인이 되면 넘겨받은 파일이 루트 밖이라 거절된다). 초대 링크도 넘긴다(0012). `on_exit` 끝(세션 저장 뒤)과 `graphics.finish` 직전에 잠금을 내려놓는다 — 그래픽 재시작으로 뜬 자식이 죽어 가는 부모에게 파일을 넘기지 않고 스스로 첫 인스턴스가 된다 |

### 0007-no-raw-jxl-exr.patch — 카메라 RAW · JPEG XL · OpenEXR 제거

근거: CLAUDE.md 「라이선스」(걸릴 수 있으면 피한다). 공개된 지 20년이 안 됐거나 제조사 독점 압축이 섞인 형식이라, 하나씩 확인되지
않은 것은 싣지 않는다(2026-12-19 사용자 결정: 걸리는 형식만 빼고 싣는다). 업스트림 데스크톱 판은 이것들을 모두 켜고 컴파일한다. 카메라 RAW 는
형식별 피처 대신 craft-raw 를 통째로 뺐고(남길 형식을 하나씩 확인하지 않아도 된다), exr 크레이트에는 압축 방식 하나만 끄는 피처가
없어 OpenEXR 도 통째로 뺀다. WebP 는 남긴다(사용자 결정 — 본체 앱도 같은 디코더를 싣는다). 아래 표의 거절은 0008(RAW)과
0016(JPEG XL · OpenEXR)이 운영체제나 사용자의 FFmpeg 로 여는 것으로 바꿨다. 디코더는 계속 싣지 않는다.

| 원본 파일 | 변경 |
|---|---|
| `Cargo.toml`, `crates/format/Cargo.toml` | craft-raw · craft-develop 와 그것만 쓰던 craft-color-transform · craft-crop-geom 을 뺐다. RAW 를 알아보려고 craft-tiff(이미 craft-image-codecs 로 그래프에 있다)를 직접 쓴다 |
| `crates/format/Cargo.toml`, `crates/render/Cargo.toml` | craft-image-codecs 가 `default` 대신 기본 피처에서 `exr` · `jxl-encode` 를 뺀 목록 |
| `crates/format/src/raw.rs` | 디코드 · 현상을 지웠다. 제조사 서명과 TIFF 구조(DNGVersion · CFA 표시 · RAW 전용 압축 값)로 RAW 를 알아보고 "camera raw files aren't supported in this version" 으로 거절한다 — TIFF 컨테이너 안의 작은 미리보기로 열리지 않게. 파일 고르기 창에서 RAW 확장자를 뺐다(`openable_extensions` 가 빈 목록). 끌어 놓거나 열면 이유가 뜬다 |
| `crates/format/src/lib.rs` | OpenEXR · JPEG XL 이미지를 HEIF · AVIF(0004)처럼 이유와 함께 거절한다. 문서에 이미 든 그 바이트는 열기 · 저장을 거쳐도 보존된다(업스트림은 RAW 를 넣을 때 JPEG 로 현상해 넣었으므로 문서에 RAW 바이트는 없다) |
| `crates/engine/Cargo.toml`, `crates/engine/src/lib.rs`, `crates/render/src/image_profile_tests.rs`, `crates/format/src/lib.rs` | RAW 시험(`raw_tests` · `raw_gate_tests`)과 OpenEXR 로 부동소수 그림을 만드는 render 시험 둘을 `#[cfg(false)]` 로 뺐다 |
| `crates/format/src/codec_free_tests.rs` | 거절(OpenEXR · JPEG XL 두 꼴 · RAW 서명 여섯 · DNG · CFA TIFF), 보통 TIFF 는 여전히 열림, 바이트 보존을 확인한다 |
| `Cargo.lock` | craft-raw · craft-crw · craft-develop · craft-develop-model · craft-color-transform · craft-crop-geom · craft-cms · md-5 · jxl-oxide 와 jxl-* 12개 · zune-jpegxl · exr · bit_field · lebe · multiversion(-macros) · target-features · zune-inflate 가 빠졌다 |

### 0008-os-still-pictures.patch — HEIC · AVIF · 카메라 RAW 를 운영체제의 디코더로

근거: 0004 · 0007 이 디코더를 빼서 휴대폰 · 카메라 사진이 거절됐다. 운영체제가 직접 열게 하고, 빌드에는 여전히 그 형식의 디코더를
싣지 않는다.

| OS | 동작 |
|---|---|
| Windows | WIC + Microsoft Store 의 이미지 확장(없으면 어떤 확장을 받으라는 이유가 뜬다). HDR 은 16비트로 받아 sRGB 로 옮기고(0016), 나머지는 8비트다. HEIC · AVIF 의 투명은 Windows 가 주는 대로 살리고, 주지 않으면 불투명하게 열고 알린다(0010). 이미지 확장이 없어도 FFmpeg 8.0 이상이 있으면 HEIC · AVIF 는 열린다(0011) |
| macOS | ImageIO |
| Linux | HEIC · AVIF 는 Gitpervisor 에서 받은 FFmpeg 가 8.0 이상일 때 열린다(0011). RAW 는 파일 속 카메라 미리보기로만 열린다 |

가져온 사진은 문서에 JPEG(투명이 있으면 PNG)로 들어간다. JPEG XL · OpenEXR 도 0016 부터 같은 길로 연다.

| 원본 파일 | 변경 |
|---|---|
| `vendor/os-still`(새 폴더) | 이 저장소 `scripts/native-editor-shared/os-still`(MIT)의 사본. 원본을 고치면 다시 복사해 패치를 다시 뽑는다(다른 편집기 패치의 사본도 같다) |
| `crates/format/src/system_picture.rs`(새 파일), `crates/format/src/{lib,raw}.rs` | 모든 이미지가 지나는 `prepare_image` · `add_image` 가 거절 대신 변환을 부른다. 파일 고르기 창에 RAW 확장자를 되살렸다 |
| `crates/engine` | 명령 인자에 적힌 사진을 다른 스레드에서 미리 여는 `open_ahead`. 카메라 미리보기만 열렸으면 결과에 `cameraPreview` 를 적는다 |
| `crates/ui-egui`, `apps/figcraft/src/control_server.rs` | 끌어 놓기 · 고르기 · 경로로 연 사진을 스레드에서 연다. 미리보기만 열리면 알린다. 이유 · 알림 문구는 en · ko |
| `Cargo.lock` | `os-still` 하나가 더해졌다. 컴파일되는 크레이트는 658 → 660(os-still, 그리고 macOS 의 objc2-image-io) |

패치는 `git -c core.autocrlf=false diff --binary <0007 커밋> <0008 커밋>` 앞에 머리글을 붙여 뽑는다. `vendor/os-still/testdata` 의
heic · avif 가 바이너리라 `--binary` 가 필수이고, `crates/engine/src/cmd/file/open.rs` 는 업스트림이 CRLF 라 `patches/.gitattributes` 의
`-text` 가 꼭 필요하다.

### 0009-no-adwaita-breeze-themes.patch — Adwaita · Breeze 내장 테마 제거

근거: CLAUDE.md 「라이선스」(출처가 불분명한 것은 쓰지 않는다). craft-theme 은 테마 파일 17개를 실행 파일에 컴파일해 넣는데, 다른
데스크톱 스타일의 이름을 단 이 둘은 craft-libs 의 `NOTICE` · `ATTRIBUTION.md` 에 색값의 출처도 라이선스도 없다. FigCraft 에는 내장
테마를 고르는 화면이 없고 늘 기본 테마를 쓰므로 화면은 달라지지 않는다. 설정 파일에 모르는 테마 이름이 있으면 밝은 테마로
열린다(업스트림 동작).

| 원본 파일 | 변경 |
|---|---|
| `vendor/craft-theme`(새 폴더) | craft-libs `crates/theme` @6086036(MIT OR Apache-2.0)의 사본에서 `themes/adwaita.json` · `themes/breeze.json` 과 `src/builtins.rs` 의 두 줄을 뺐다. 시험 · README · 테마 검사 실행 파일은 두지 않았다(`src/lib.rs` 에 시험 모듈 없음). 나머지 소스는 `src/theme.rs` 의 주석 하나 말고 업스트림 그대로다. `Cargo.toml` 은 craft-libs 워크스페이스가 주던 값을 풀어 적었다. `LICENSE-MIT` · `LICENSE-APACHE` 는 사본, `NOTICE` 는 남은 테마 항목, `licenses/` 는 그 전문 |
| `Cargo.toml` | `[patch]` 로 craft-theme 을 쓰는 모든 크레이트에 사본을 끼운다 |
| `crates/ui-egui/src/theme_startup_tests.rs` | 두 테마가 내장에 없고, 저장된 선택이 둘 중 하나면 기본 테마가 보이는지 확인한다(`[patch]` 가 안 걸리면 Cargo 는 경고만 한다) |
| `Cargo.lock` | craft-theme 의 git `source` 줄이 빠졌다. 다른 변화는 없다 |

같은 이름의 창 단추 모양(craft-window · craft-ui-shell)은 사용자의 데스크톱을 따르는 코드라 남는다.

### 0010-photo-shortfalls.patch — 투명을 살리고, 끊긴 RAW 와 못 읽은 투명을 알린다

근거: 0008 로 연 사진이 투명을 잃거나 뒷부분이 깨져도 아무 말이 없었다.

| 원본 파일 | 변경 |
|---|---|
| `vendor/os-still` | 사본 갱신. Windows 가 주는 투명 그림을 읽고, 투명을 잃었는지(`alpha_lost`)와 RAW 의 뒤가 잘렸는지(`cut_short`)를 알려 준다. 옛 Canon CRW 의 미리보기를 바로 세우고, 센서 데이터를 미리보기로 잘못 고르지 않는다 |
| `crates/format/src/system_picture.rs` | 문서에 남기는 표시를 셋(`Shortfall`)으로 넓혔다 |
| `crates/engine` | 명령 결과에 `cameraPreview` · `fileCutShort` · `transparencyLost` 를 적는다. 보드의 마인드맵 그림 · 테이프도 같다 |
| `crates/ui-egui` | 알림 문구 둘(en · ko) |

끊김은 파일에 적힌 가장 큰 그림(센서 데이터)의 끝이 파일 밖에 있을 때만 알린다. 작은 그림의 자리는 보지 않는다 — 갤럭시 S9 · S10 의 DNG 는
멀쩡한데도 손톱 그림의 길이가 두 배로 적혀 있다. 2026-12-25 에 공개 RAW 1710개로 재니 온전한 파일에 뜬 알림은 0개였고, 절반을 자른 파일은
1519개를 알아봤다.

한계:

- 뒤가 잘려도 알리지 못하는 RAW 가 있다 — 옛 Hasselblad 3FR(거의 다 잘렸을 때만 안다), Sony DSC-F828 · DSLR-A100,
  Minolta RD-175 MDC(Kodak EasyShare KDC, Canon EOS-1D · 1Ds, 라즈베리파이 카메라의 `.raw` 는 0016 부터 안다). 끝이 조금만 잘렸거나 작은 그림만 잘린 파일도 알리지 않는다.
- 색만 180도 돌리거나 뒤집고 투명은 그대로 둔 옛 인코더의 HEIC · AVIF 는 투명이 어긋날 수 있고, 투명을 미리 곱해 저장한 파일은 가장자리가
  어둡게 나올 수 있다. 가려내려면 HEIF 상자를 우리 코드로 풀어야 해서 하지 않는다(견본으로 재지 않았다).

패치는 0008 처럼 `git -c core.autocrlf=false diff --binary <0009 커밋> <0010 커밋>` 으로 뽑는다. `vendor/os-still/testdata/quad-alpha.avif` 가
바이너리이고 `crates/engine/src/cmd/file/open.rs` 는 업스트림이 CRLF 다.

### 0011-pictures-through-ffmpeg.patch — 운영체제가 못 여는 HEIC · AVIF 를 사용자가 받은 FFmpeg 로

근거: Linux 와 이미지 확장이 없는 Windows 에서 HEIC · AVIF 가 열리지 않았고, 잘린 RAW 와 겉이 보통 TIFF 인 RAW 를 알아보지 못했다. FFmpeg 는
싣지 않는다. Gitpervisor 가 알려 준 절대 경로의 것만 쓴다 — 띄울 때는 `FIGVISOR_FFMPEG`, 그 뒤로는 `GITPERVISOR_FFMPEG_FILE` 이 가리키는 파일에 적힌 것이다(0019). 아직 없으면 받을 때 놓일 자리를 알려 준다(0018).

| 원본 파일 | 변경 |
|---|---|
| `vendor/os-still` | 사본 갱신. 운영체제가 못 연 HEIC · AVIF 를 FFmpeg 8.0 이상에 파일째 넘겨 받아 열고(인자는 배열로만, file 프로토콜 · mov 그릇만, 한 번에 60초), 운영체제가 주지 않은 투명을 거기서 살린다. 뒷부분이 없어 못 여는 RAW 를 따로 알리고(`CutShort`), 겉이 보통 TIFF 인 RAW(Phase One · Leaf, Canon EOS-1D · 1Ds, Kodak KDC · DCS)를 알아본다 |
| `crates/format/src/{raw,system_picture}.rs` | FFmpeg 경로를 넘긴다. RAW 확장자 iiq · kdc · mos · x3f |
| `crates/ui-egui/locales/{en,ko}.toml` | 안내 문구 |

2026-12-26 에 공개 HEIC · AVIF 418개를 FFmpeg 8.0 과 Windows 디코더로 열어 비교했다. 둘 다 연 230개 중 224개가 같고, 다섯은 색이 조금 다르며
하나는 홀수로 자른 크기가 1픽셀 다르다. Windows 가 못 연 10개를 더 열었고 Windows 만 연 70개는 거절했다(HDR 49, 본그림 불분명 18, 그 밖 3).
공개 RAW 2012개(앞 512KB · 뒤 64KB 로 재구성, 끝 조각을 받지 못한 X3F 18개는 뺐다)와 통째로 받은 75개에서 온전한 파일에 뜬 잘림 알림은 0개다.

한계:

- 여러 장을 합쳐 만든 그림이거나 본그림이 어느 것인지 FFmpeg 가 말하지 않는 파일은 거절한다 — 가려내려면 HEIF 상자를 우리 코드로 풀어야 한다.
- FFmpeg 7.x 이하는 쓰지 않는다. 회전 · 자르기를 말없이 빼먹고, 투명 있는 HEIC 견본에서 본그림과 투명을 서로 바꿔 줬다.
- 본그림과 투명의 방향이 다른 파일은 불투명하게 열고 알린다.
- 초기 Sigma X3F(SD9 · SD10)와 GoPro GPR 은 Windows 도 열지 못하고 파일 안에 JPEG 미리보기도 없어 열리지 않는다. 이때는 이 컴퓨터가
  모르는 카메라 형식이거나 손상된 파일이라고 알린다(0016). 머리 정보가 없는 RAW(CHDK 의 `.crw`, Kodak C330 의 `.raw`)와 Minolta MDC 는 사진으로 알아보지 못한다.

### 0012-one-window-only.patch — 응답 없는 창이 있으면 따로 열지 않는다

근거: 0006 은 첫 창에 파일을 넘기지 못하면 따로 떴다. 그러면 같은 파일이 두 프로세스에 열려 나중 저장이 앞 편집을 덮는다.

| 원본 파일 | 변경 |
|---|---|
| `apps/figcraft/src/single_instance.rs`, `apps/figcraft/src/main.rs` | 30초 동안 넘기지 못하면 뜨지 않고 알림 상자만 띄운 뒤 끝난다. 초대 링크도 첫 창으로 넘긴다 |
| `apps/figcraft/src/{startup,services}.rs` | 알림 상자. 설정 폴더에서는 언어만 읽는다(그 폴더는 다른 창이 쓰는 중이다). macOS 에서는 60초 뒤 스스로 끝난다 |
| `crates/ui-egui/src/dialogs.rs`, `crates/ui-egui/locales/{en,ko}.toml` | 알림 문구 |

### 0013-pictures-under-other-names.patch — 다른 이름을 단 사진

근거: 이름이 `.jpg` 인 HEIC 와 `.tif` 인 RAW 는 창 스레드에서 풀려 창이 잠깐 멈췄고, Sony DSC-F828 · DSLR-A100 의 RAW 는 형식 오류로 거절됐다.

| 원본 파일 | 변경 |
|---|---|
| `crates/engine/src/cmd/create.rs` | jpg · png · webp · tif 이름의 파일은 앞 64바이트를 보고 HEIC · RAW 면 다른 스레드에서 먼저 연다 |
| `crates/format/src/{raw,system_picture}.rs` | 첫 목록에 카메라 이름만 있고 그림 자리가 없는 TIFF 를 RAW 로 본다(F828 · A100). 확장자 dcr, X3F 에 맞는 확장자 |
| `vendor/os-still` | 사본 갱신. Leaf 정보가 남은 컬러 TIFF 를 RAW 로 보지 않는다 |

### 0014-more-korean.patch — 한국어 화면에 남아 있던 영어

근거: 공용 부품(craft-libs 의 글 상자 메뉴 · 색 고르기 · 대화 상자)은 문구를 앱에서 받는데 FigCraft 가 주지 않아 어느 언어에서나 영어였고, 앱의 문구
667개에 한국어가 없거나 어색했다.

| 원본 파일 | 변경 |
|---|---|
| `crates/ui-egui/src/framework.rs`, `crates/ui-egui/src/framework_ko.tsv`(새 파일) | 공용 부품에 한국어 카탈로그를 주고, 화면 언어를 바꾸면 따라 바뀐다. 다른 언어는 업스트림처럼 영어다 |
| `crates/ui-egui/locales/ko.toml` | 640개를 더하고 27개를 고쳤다 |
| `vendor/os-still` | 사본 갱신. macOS 에서 이름이 `.tif` 인 RAW 가 보통 TIFF 로 열리지 않게 한다 |

### 0015-copied-picture-files.patch — 탐색기에서 복사한 그림 파일 붙여넣기

근거: 업스트림은 복사한 파일을 macOS 에서만, 그것도 하나일 때만 읽는다. Windows 에서는 탐색기에서 그림을 복사하고 Ctrl+V 를 누르면 클립보드가 비었다고 했다.

| 원본 파일 | 변경 |
|---|---|
| `apps/figcraft/src/services.rs`, `crates/ui-egui/src/services.rs` | 복사한 파일 목록을 세 OS 에서 모두 읽는다 |
| `crates/ui-egui/src/menus/clipboard.rs` | 그림 하나는 전처럼 고른 레이어의 채우기나 마인드맵 노드로도 들어간다. 여러 개는 한 번의 실행 취소로 되돌릴 수 있게 나란히 놓고, SVG · HEIC · AVIF · RAW 는 끌어다 놓은 것처럼 연다. 그림이 아닌 파일은 건너뛴다 |

### 0016-hdr-jxl-exr-pictures.patch — HDR · JPEG XL · OpenEXR 그림

근거: HDR 사진은 FFmpeg 로 열리지 않았고 Windows 에서는 어둡게 열렸다. JPEG XL 과 OpenEXR 은 언제나 거절됐고, 이미지 확장이 깔린 PC 에서도 못
여는 RAW 에 확장을 설치하라고 했다. 디코더는 여전히 싣지 않는다.

| 원본 파일 | 변경 |
|---|---|
| `vendor/os-still` | 사본 갱신. HDR(PQ · HLG · 선형)을 기준 흰색 203 cd/m² 로 sRGB 에 옮긴다(`src/light.rs`, 공개 표준의 식만). JPEG XL 은 운영체제가, 못 열면 libjxl 이 든 FFmpeg 가 연다. OpenEXR 은 머리글만 읽어 FFmpeg 가 맞게 푸는 모양인지 본 뒤 실수 값을 받아 옮긴다(`src/exr.rs`). 8비트를 넘는 그림의 16비트 값(`rgba16`), 모르는 카메라라는 답(`UnknownCamera`), KDC · EOS-1D · 1Ds · 라즈베리파이 RAW 의 잘림 |
| `crates/format/src/{system_picture,raw,lib,thumbnail}.rs`, `crates/engine/src/cmd/{create,file/load}.rs` | JPEG XL · OpenEXR 을 HEIC 처럼 열어 JPEG 나 PNG 로 담는다. RAW 확장자에 gpr |
| `crates/ui-egui/src/{open,app/files,widgets/colorpicker}.rs`, `crates/ui-egui/locales/{en,ko}.toml` | 열기 · 놓기 · 채우기 목록에 jxl · exr, 안내 문구 |

2026-12-28 에 잰 것: HDR 견본 58개 중 FFmpeg 8.0 만으로 56개가 열렸고, 기준 흰색은 253~255, 그 18% 는 117~118 로 나온다. JPEG XL 46개 중
32개가 열렸다(나머지는 그림이 아닌 파일 13개와 CMYK 1개). RAW 는 온전한 19개에 잘림 알림 0개, 뒤를 자른 38개 중 36개를 알아봤다.

한계:

- FFmpeg 가 없는 Windows 에서는 색을 나누지 않고 RGB 로 담은 HDR AVIF 가 틀린 색으로, 선형 HDR 이 어둡게 열린다. 곡선을 적지 않고 마스터링
  정보만 있는 HDR 은 FFmpeg 로 열지 않는다.
- JPEG XL 은 JPEG XL 이미지 확장이 깔린 Windows, macOS 14 이상, libjxl 을 넣어 만든 FFmpeg 가운데 하나가 있어야 열린다. Gitpervisor 가 받는
  FFmpeg 9.0.1 에는 그 디코더가 없다(Windows essentials, Linux amd64 · macOS arm64 판에서 확인). 투명한 JPEG XL 은 FFmpeg 8.1 이상이 필요하고
  CMYK 는 열지 않는다. macOS 에서 열리는 것은 CI 에서 봤고(2026-12-29), 확장(1.2.73)이 깔린 Windows 11 24H2 에서도 견본이 제 색으로 열렸다(2026-12-30).
- Windows 와 Linux 에서 OpenEXR 은 FFmpeg 8.0 이상이 있어야 열린다. macOS 는 FFmpeg 가 없거나 못 열면 운영체제가 여는데, 이때 흰색보다 밝은
  곳은 잘린다(코드로 본 것이고 macOS 에서 재지는 않았다). 표시 창이 0,0 에서 시작하지 않는 것, 휘도 · 색차로 담은 것, 깊은(deep) 데이터, 타일로
  저장한 DWAA · DWAB 는 FFmpeg 가 틀린 그림을 내므로 거절한다. 여러 장이 든 파일은 색이 있는 첫 장만 연다.
- 투명 칸이 통째로 0 인 OpenEXR 은 불투명한 그림으로 연다.
- macOS 에서 HDR 밝기는 CI 의 합성 견본으로만 본다.

패치는 `git -c core.autocrlf=false diff --binary <0015 커밋> <0016 커밋>` 으로 뽑는다(`vendor/os-still/testdata/hdr-*.avif` 가 바이너리다).

### 0017-exr-parts-hlg-memory-hif.patch — 0016 의 틀린 그림과 큰 메모리, `.hif`

근거: 부분이 여럿인 OpenEXR 은 색이 첫 부분이 아니면 검게 또는 다른 부분의 그림으로 열렸다(FFmpeg 8.0 · 9.0.1 이 오류 없이 그렇게 낸다). FFmpeg 가
없는 Windows 에서는 밝은 곳만 또는 어두운 곳만 있는 HLG 를 PQ 로 잘못 알았다. 100MB 짜리 OpenEXR 이 메모리 3.3GB 를 잡았다.

| 원본 파일 | 변경 |
|---|---|
| `vendor/os-still` | 사본 갱신. 부분이 여럿인 OpenEXR 은 보일 부분만 담은 파일로 고쳐 FFmpeg 에 준다. 부분은 4096개까지, 조각 길이의 합은 파일 크기까지만 받는다. HLG 와 PQ 를 빛의 범위 전체에서 가린다. 셈할 수 없는 색도는 BT.709 로 본다. 1억 3421만 화소(2^27)를 넘는 그림은 8비트로만 받는다. macOS 의 8비트 길에서도 HDR 을 sRGB 로 옮긴다 |
| `crates/format/src/{system_picture,thumbnail}.rs`, `crates/engine/src/cmd/file/load.rs`, `crates/ui-egui/src/{open,app/files,widgets/colorpicker}.rs` | 카메라가 HEIC 에 붙이는 이름 `.hif` 를 그림으로 연다 |

2026-12-28 에 잰 것: 부분이 여럿인 합성 OpenEXR 11개가 FFmpeg 8.0 · 9.0.1 에서 바른 색으로 열렸다. 공개 OpenEXR 94개(12MB 이하) 중 65개가
열렸고 거절한 29개는 모두 까닭이 나왔다. 부분만 잔뜩 적은 100MB 파일의 최대 메모리는 3368MB 에서 96MB 가 됐다. 16384 × 8192 OpenEXR(half)은
24.5초 · 2.6GB 다.

한계:

- 1억 3421만 화소를 넘는 OpenEXR 은 너무 크다고 거절한다. 그보다 큰 HDR HEIC · AVIF 는 8비트로만 받아 색이 조금 틀어지고(9000 × 9000 견본에서
  180 이어야 할 회색이 185 · 174 · 182), FFmpeg 가 없는 Windows 에서는 어둡게 열린다(181 이 172).
- Windows 의 디코더는 큰 HDR AVIF 를 푸는 동안 메모리를 많이 쓴다. 1.4KB 짜리 8192 × 8192 파일이 4.4GB 를 쓴다.
- macOS 의 8비트 HDR 길은 타입 검사만 했고, 카메라가 만든 실제 `.hif` 는 열어 보지 못했다.

### 0018-an-ffmpeg-that-comes-later.patch — 켜 둔 동안 받은 FFmpeg 를 바로 쓴다

근거: 환경변수를 한 번만 읽고, FFmpeg 없이 연 결과를 기억해 두어서 FFmpeg 를 받아도 Figvisor 를 다시 켜야 했다.

| 원본 파일 | 변경 |
|---|---|
| `crates/format/src/system_picture.rs` | 사진을 열 때마다 `FIGVISOR_FFMPEG` 의 자리에 파일이 있는지 본다. FFmpeg 없이 열거나 거절한 결과는 FFmpeg 가 생기면 쓰지 않고 새로 연다 |
| `crates/format/src/system_picture.rs`, `crates/ui-egui/locales/{en,ko}.toml` | 거절 문구 넷에서 Figvisor 를 다시 시작하라는 말을 뺐다. 쓰던 FFmpeg 를 다른 것으로 바꿔야 하는 JPEG XL 문구의 것은 0019 가 뺐다 |

### 0019-an-ffmpeg-chosen-while-the-app-runs.patch — 켜 둔 동안 바꾼 FFmpeg 를 바로 쓴다

근거: Gitpervisor 의 설정에서 FFmpeg 를 다른 것으로 바꾸면 Figvisor 를 다시 켜야 했다.

| 원본 파일 | 변경 |
|---|---|
| `vendor/os-still/src/chosen.rs`(새 파일) | Gitpervisor 가 `GITPERVISOR_FFMPEG_FILE` 의 파일에 적어 둔 경로를 부를 때마다 읽는다. 그 파일이 없으면 전처럼 `FIGVISOR_FFMPEG` 를 쓴다 |
| `crates/format/src/system_picture.rs` | 기억해 둔 결과의 열쇠에 FFmpeg 의 경로와 수정 시각을 넣는다 — 다른 FFmpeg 로 열거나 거절한 사진은 새로 연다 |
| `crates/ui-egui/locales/{en,ko}.toml` | JPEG XL 문구에서 다시 시작하라는 말을 뺐다 |

빌드 환경변수로만 처리하고 패치하지 않은 것: 기본 공유 서버(`FIGCRAFT_DEFAULT_SERVER=` 빈 값 — `crates/engine/src/sharing/live/types.rs`
가 컴파일 때 읽는다).

## 고치지 않고 통째로 컴파일해 쓰는 범위

`apps/figcraft` 에서 normal 의존성을 따라 닿는 패키지의 다섯 타깃 합집합 **660개**(`node license-inventory.mjs <figcraft> --md`,
proc-macro 제외). 타깃별: Windows x64 498 · Linux x64 564 · Linux ARM64 564 · macOS ARM64 525 · macOS x64 525.

- **figcraft 워크스페이스 19개:** figcraft, figcraft-agent, figcraft-collab, figcraft-collab-net, figcraft-color, figcraft-doc,
  figcraft-engine, figcraft-format, figcraft-geom, figcraft-layout, figcraft-mcp, figcraft-pathops, figcraft-pdf, figcraft-plugin,
  figcraft-render, figcraft-svg, figcraft-text, figcraft-ui-egui, figcraft-vectordrawable. 위 표의 파일만 패치로 바꿨다.
- **craft-libs @6086036 의 패키지 62개:** craft-appkit, atomic, automation, behavior, cloud-ui, codepage, color,
  control, control-protocol, dds, docpath, fig, figcraft-format,
  figma-rest, flags, font-catalog, font-os-windows, font-store, fonts-build, geom, gif, host, i18n, image-codecs, jpeg, keymap,
  kiwi, menu, metadata, nightly, pathops, pdf, penpot, platform, quit, settings, sketch, svg, tablet, tiff, tracked,
  ui, ui-canvas, ui-contract, ui-panels, ui-patterns, ui-shell, ui-widgets, update, vectordrawable, wayland, win32, window, xml,
  zip(모두 `craft-` 접두사), 그리고 craft-libs 안의 hayro, hayro-interpret, hayro-jbig2, hayro-syntax, krilla, vello_common 0.0.8,
  vello_cpu 0.0.8.
- **egui 포크 @c455004 의 10개:** ecolor, eframe, egui, egui_extras, egui_glow, egui-wgpu, egui-winit, emath, epaint,
  epaint_default_fonts.
- **winit 포크 @3fd7ae6:** winit. **craft-ai-integrations @d94a359:** craft-ai-agents.
- **crates.io 565개:** 목록과 라이선스는 `LICENSES.md`. **vendor 2개:** os-still(0008), craft-theme(0009).
- craft-update(업데이터)는 그래프에 남아 컴파일된다(Cargo.lock 을 그대로 두어 `--locked` 를 지키려고). 0005 로 실행되지 않는다.

## 시험

실제 OS 디코더를 쓰는 0008 의 시험은 `#[ignore]` 라 평소에는 돌지 않는다. 판을 올릴 때 따로 돌린다:

```
cargo test -p figcraft-format -p figcraft-engine --lib -- --ignored system_picture
```

FFmpeg 길은 `OS_STILL_NO_SYSTEM=1 FIGVISOR_FFMPEG=<8.0 이상의 절대 경로>` 를 주고 `cargo test -p figcraft-format -- --ignored system_picture` 로 잰다
(디버그 빌드에서만 듣는 스위치). RAW 는 FFmpeg 로 보내지 않으므로 DNG 시험 하나는 이때 실패하는 것이 맞다.

Windows 개발 PC 에서 0008 전(2026-12-19 빌드)부터 실패하던 업스트림 시험(원인 미조사 — 다시 조사하지 않는다):

- figcraft-engine: `board_code*` 8건, `dev::codegen` 2건, `board_mindmap_tests` 3건(실행에 따라 붙거나 떨어진다),
  `templates_tests` 의 시간 제한 1건(부하가 있으면 실패),
  `board_table_size_tests::every_cell_of_a_row_is_as_tall_as_the_row` 1건(2026-12-26, 0010 커밋에서도 같은 실패를 확인)
- figcraft-ui-egui: `plugins_browse_tests::a_plugin_that_enables_team_libraries_shows_them_before_it_installs` 1건

못 본 것: 이미지 확장이 없는 Windows, macOS · Linux 에서 사람이 쓰는 것. 실제 카메라 RAW 는 디버그 앱에서 갤럭시 S9 DNG 와, 뒤를 자른 Sony ARW ·
Leica RWL · PowerShot G5 CRW 를 열어 봤다. 이미지 확장이 없는 상태는 디버그 스위치 `OS_STILL_NO_SYSTEM=1` 로만 봤다. macOS 에서 0012 의 알림
상자가 실제로 보이는지는 확인하지 못했다.

0010 까지 넣은 Windows 릴리스 빌드는 2026-12-25 에 만들어 `build.mjs` 의 검사를 통과했고, 그 창에서 투명한 AVIF 가 비쳐 보이는 것과 투명을 못
읽은 AVIF 의 한국어 알림을 봤다. 0014 까지 넣은 것(2026-12-26)에서는 투명한 PNG 와, 환경설정 · AI 에이전트 창이 한국어인 것을 봤고, 그래픽 카드가 없는 Windows 10(22H2 가상 컴퓨터)에서 사진 하나를 열었다.
0015 까지 넣은 것(2026-12-27)은 Windows 11 가상 컴퓨터에서 탐색기로 복사한 파일을 실제 키로 붙여 봤다: 그림 하나, 그림 둘과 txt(그림 둘만 나란히 놓이고 실행 취소 한 번에 둘 다 사라짐).
Linux 는 2026-12-29 에 CI 가 만든 실행 파일(0017 까지)을 화면 없는 X11(Xvfb) · sway · GNOME 의 창 관리자(mutter)에 띄워, 클립보드에 둔 그림 파일 둘과 글 파일 하나를 실제 키로 붙이면 그림 둘이 나란히 놓이는 것을 봤다.
0017 까지 넣은 것(2026-12-28)에서는 FFmpeg 8.0 을 넘겨 주고 PQ · HLG AVIF, 투명한 AVIF, OpenEXR, 이름이 `.hif` 인 HEIC(합성 견본)를 놓은 화면을 봤다.
0018 까지 넣은 것(2027-01-02)은 CI 의 Windows 실행 파일을 FFmpeg 없이 켜서 본 것이다: OpenEXR 을 거절하며 Gitpervisor 에서 받으라고 한국어로 알리고, FFmpeg 8.0 을 놓은 뒤 같은 창에서 같은 파일이 바른 색으로 놓였다.
0019 까지 넣은 것(2027-01-02)은 Gitpervisor 디버그 빌드의 설정 화면에서 [ffmpeg 다운로드]를 누르고, 경로를 FFmpeg 가 아닌 실행 파일로, 다시 FFmpeg 8.0 으로 바꿔 저장하는 동안, 켜 둔 Figvisor(디버그 빌드)가 그때마다 따라와 OpenEXR 을 열거나 거절하는 것을 Windows 에서 봤다.
세 OS 의 CI 가 켜 둔 창에서 FFmpeg 를 없음 → 쓸 수 없는 것 → 쓸 수 있는 것으로 바꿔, 앞의 둘에서는 OpenEXR 을 거절하고 마지막에는 바른 색으로 놓는지 본다(네 러너 모두 통과, Linux 는 X11 · Wayland 둘 다). macOS 는 OpenEXR 을 스스로 열어서, macOS 가 거절하도록 머리 칸 하나의 이름을 바꾼 파일을 쓴다.
세 OS 의 CI(`figvisor.yml`)가 실행 파일마다 창을 띄워 사진을 열고, 복사한 그림 파일 둘과 글 파일 하나를 운영체제의 키로 붙여 그림 둘이 놓이는지 본다(2026-12-29 네 러너 모두 통과). macOS 에서는 JPEG XL 견본의 두 색이 화면에 나오는지도 본다.
Intel Mac 은 손으로 돌리는 `native-editors-intel.yml` 이 같은 것을 한다(2026-12-29 macOS 15 의 x86_64 러너에서 통과). 사진 디코더(`vendor/os-still`)의 HEIC · 투명 AVIF · DNG 시험은 다른 두 편집기의 CI 가 macOS 에서 돌린다.

## 판 올리기

- craft-libs rev 가 바뀌면 `vendor/craft-theme` 을 새 rev 의 `crates/theme` 에서 다시 만들고, 사본 `Cargo.toml` 안의 rev 두 곳
  (`craft-tracked` · `craft-ui-macros`)도 맞춘다.

## 빌드 도구(빌드에만 쓰고 싣지 않는다)

2026-12-18 Windows 11 개발기에서 확인한 판:

| 도구 | 판 |
|---|---|
| Rust | 1.95.0 (`rustc 1.95.0 (59807616e 2026-04-14)`, cargo 1.95.0). 업스트림 `rust-version = "1.95"` |
| MSVC 링커 | 14.44.35230.0 (Visual Studio 2022) · Windows SDK 10.0.26100.0(rc.exe — VERSIONINFO · 아이콘) |
| Node.js | 24.14.0 (build.mjs · license-inventory.mjs, 내장 모듈만) |
| git | 2.49.0.windows.1 |

macOS · Linux 준비물(**실측 없음** — 업스트림 CI 와 cargo 그래프에서 옮긴 것):

- 공통: Node.js, git, Rust 1.95 이상(rustup 이 `~/.cargo/bin` 에 깔았으면 build.mjs 가 PATH 앞에 붙인다), C 컴파일러(ring · cc).
- Linux: 업스트림 `.github/workflows/ci.yml` 의 `libxkbcommon-dev libwayland-dev libx11-dev libxrandr-dev libxi-dev libgl1-mesa-dev
  libgtk-3-dev`, 그리고 `build-essential` · `pkg-config`. 그래프에 wayland-sys · x11rb · yeslogic-fontconfig-sys(fontique)가 있다 —
  fontconfig 개발 패키지가 필요한지는 확인 불가.
- macOS: `rustup target add aarch64-apple-darwin x86_64-apple-darwin`, Xcode Command Line Tools(`lipo`), `--universal`.

빌드 명령과 환경변수(build.mjs 가 정한다):

```
cargo build --release --locked -p figcraft --target <트리플>
CRAFT_FONTS_DIR=<작업 폴더>/no-craft-fonts-here   (없는 경로)
FIGCRAFT_BUILD_CHANNEL=stable
FIGCRAFT_DEFAULT_SERVER=                         (정의돼 있되 빈 값)
FIGCRAFT_BUILD_SHA=8484515ecdaaeb1da86e4a452cad52b4d9bd5857
FIGCRAFT_BUILD_DATE=2026-12-16                   (업스트림 커밋 날짜)
Windows: FIGCRAFT_REQUIRE_WINRES=1, CARGO_TARGET_<트리플>_RUSTFLAGS=-C target-feature=+crt-static
Linux · macOS: CARGO_PROFILE_RELEASE_STRIP=symbols   (심볼 표를 뺀다 — Windows 는 PDB 로 따로 나간다)
지운다: FIGCRAFT_EMBED_CJK, FIGCRAFT_WEB_FONTS, CRAFT_FONTS_REQUIRED, FIGCRAFT_EMBED_SCRIPTS
```

산출물(2026-12-19, x86_64-pc-windows-msvc, 패치 0001~0007): `figvisor-x86_64-pc-windows-msvc.exe` 130,810,368 바이트
(0001~0006 은 136,432,128), sha256 `bfea21c66c72fd4406ae04d6d8d17978f72fb4f24dc7ed19ddf6c4161c2989e3`. 같은 커밋 · 같은 도구여도 바이트 단위 재현은
확인하지 않았다.
