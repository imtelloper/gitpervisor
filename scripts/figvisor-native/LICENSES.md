# Figvisor 네이티브 판 — 라이선스 검토

이 문서는 Figvisor 실행 파일(FigCraft v0.21.0 `apps/figcraft` + `patches/` 0001~0006)에 실제로 컴파일되는 코드와 에셋의
라이선스를 검토한 결과다. 판정 기준은 `CLAUDE.md` 「라이선스」의 허용 목록이다:
MIT · Apache-2.0 · BSD · ISC · Zlib · Unicode · CC0 · BSL-1.0 · MPL-2.0(파일을 고치지 않고 쓸 때).

판정 규칙: OR 는 허용 라이선스가 하나라도 있으면 통과(그것을 고른다), AND 는 모든 항이 허용돼야 통과.

크레이트 목록은 `node scripts/figvisor-native/license-inventory.mjs <figcraft 작업 사본> --md` 의 출력(맨 아래)이다.
Gitpervisor 가 싣는 다섯 타깃(x86_64-pc-windows-msvc · x86_64-unknown-linux-gnu · aarch64-unknown-linux-gnu ·
aarch64-apple-darwin · x86_64-apple-darwin) 각각의 `cargo metadata --filter-platform` resolve 그래프를 `figcraft` 에서 normal
간선으로 따라간 합집합이고, proc-macro 는 뺐다. cargo 는 피처를 워크스페이스 전체로 합쳐 resolve 하므로 이 목록은 **상한**이다.
각 크레이트의 라이선스 전문은 `FIGVISOR-NOTICES.txt` 에 싣는다(`build.mjs` 가 같은 모듈로 만든다).

## 요약 (2026-12-18, 패치 0001~0005 적용 트리 `7dee56f`. 0006 은 의존성 · 에셋을 바꾸지 않아 숫자가 같다 — 트리 `2d85e89`)

| 구분 | 수 | 판정 |
|---|---|---|
| 컴파일되는 크레이트(다섯 타깃 합집합) | 686 | 아래 6개를 뺀 680개가 허용 목록 안 |
| 허용 목록 밖 크레이트 | 6 | 아래 표 — 모두 조건부 통과, 글꼴만 사용자 확인 필요 |
| 허용 목록 밖 비코드 에셋 | 1 | Inter 글꼴(OFL-1.1, craft-ui-contract 경유) — **사용자 확인 필요**. 「비코드 에셋」 |
| GPL · LGPL · AGPL 만 허용하는 크레이트 | 0 | `self_cell` 은 `Apache-2.0 OR GPL-2.0-only` → Apache-2.0 |
| 특허 코덱 크레이트 | 0 | 0004 이후 craft-video · craft-audio · craft-media · craft-heif · heic-rs 가 다섯 타깃 모두에서 없다. `build.mjs` 가 빌드마다 검사한다 |
| 라이선스 파일이 없는 크레이트 | 52 | SPDX 표현식만 있다(accesskit · objc2 계열 · wasmi 등). 고지 파일에 그 표현식을 싣는다 |

0004 로 그래프에서 빠진 것(Windows 기준, 이전 조사 `license-native/win.json` 과 비교): craft-audio · craft-heif · craft-media ·
craft-video · heic-rs. 모두 MIT OR Apache-2.0 이라 라이선스 판정은 달라지지 않는다 — 뺀 이유는 특허다.

## 허용 목록 밖 크레이트 — 판정

| 크레이트 | 판 | 라이선스 | 들어오는 경로 | 판정 |
|---|---|---|---|---|
| `epaint_default_fonts` | 0.37.0 (egui 포크 @c455004) | (MIT OR Apache-2.0) AND OFL-1.1 AND Ubuntu-font-1.0 | eframe `default_fonts` · egui `monochrome_emoji_fonts` 피처 | **코드는 통과, 글꼴은 사용자 확인 필요.** 크레이트 코드는 MIT. 실행 파일에 Ubuntu Light(UFL-1.0) · Noto Emoji(OFL-1.1) · Hack(MIT + Bitstream Vera) · emoji-icon-font · egui-icons(MIT)가 들어간다(`src/lib.rs` 의 `include_bytes!`). 빼려면 egui 포크를 고쳐야 한다. 조건(전문 동봉 · 수정 없음 · 글꼴 단독 판매 없음)은 지킨다 → 전문은 `FIGVISOR-NOTICES.txt` 「egui default fonts」 |
| `imbl` | 7.0.2 | MPL-2.0+ | figcraft-collab · figcraft-engine | **통과.** MPL-2.0 이고 고치지 않고 쓴다(`~/.cargo/registry` 원본). 파서가 `+` 표기를 몰라 밖으로 잡혔을 뿐이다 |
| `imbl-sized-chunks` | 0.2.0 | MPL-2.0+ | imbl | **통과.** 이유는 imbl 과 같다 |
| `jpeg-encoder` | 0.7.1 | (MIT OR Apache-2.0) AND IJG | craft-image-codecs | **통과(조건 이행).** IJG 는 허용형이다. 실행 파일만 배포할 때는 문서에 "this software is based in part on the work of the Independent JPEG Group" 을 적어야 한다 → `FIGVISOR-NOTICES.txt` 머리에 넣었다 |
| `webpki-roots` | 1.0.11 | CDLA-Permissive-2.0 | figcraft-collab-net · ureq(craft-font-store 등) | **통과(조건 이행).** Mozilla 루트 인증서 목록(데이터)이다. CDLA-Permissive-2.0 은 데이터 공유용 허용형 라이선스로, 배포할 때 라이선스 전문을 함께 주면 된다 → `FIGVISOR-NOTICES.txt` 에 전문이 있다. 허용 목록에 이름이 없으므로 **사용자 확인 권장** |
| `webpki-root-certs` | 1.0.11 | CDLA-Permissive-2.0 | figcraft-agent | 위와 같다 |

업스트림 NOTICE 도 이 둘을 적는다: "OFL for egui's default fonts, CDLA-Permissive-2.0 for the root certificate list
webpki-roots compiles in".

## 비코드 에셋

| 에셋 | 어디서 | 라이선스 | 실행 파일에 들어가는가 | 판정 |
|---|---|---|---|---|
| craft-fonts 글꼴(Figtree · Noto CJK · 문서용 글꼴 등) | craft-fonts | OFL-1.1 | **아니오** — `CRAFT_FONTS_DIR` 을 없는 경로로 준다. 빌드 경고 "craft-fonts fonts/manifest.txt skipped" 로 확인 | 해당 없음. 한국어 등 라틴 밖 글자는 시스템 글꼴로 그린다(맑은 고딕 등으로 나오는 것을 화면으로 확인) |
| **Inter** Regular · SemiBold(라틴 · 그리스 · 키릴 부분 집합) | craft-libs `crates/ui-contract/fonts/inter` | **OFL-1.1** | **예** — craft-ui-contract 의 `build.rs:61-65` 가 `CRAFT_FONTS_DIR` 과 상관없이 OUT_DIR 로 복사하고 데스크톱 판은 `src/fonts/defaults.rs:58-60` 에서 `include_bytes!` 로 싣는다(exe 에서 두 파일의 바이트를 찾아 확인). 영어 UI 의 기본 글꼴이다 | **사용자 확인 필요**(OFL-1.1 은 허용 목록 밖). 조건(저작권 표기 · 전문 동봉 · 수정 없음 · 단독 판매 없음)은 지킨다 → `FIGVISOR-NOTICES.txt` 「Inter … craft-ui-contract」에 `OFL.txt`("Copyright (c) 2016 The Inter Project Authors") 원문 |
| 인터페이스 아이콘 SVG: Lucide · Phosphor · Tabler · IBM Carbon | craft-libs `crates/ui-contract/icons/*`(`icons/icons.toml` 이 고른 파일) | ISC · MIT · MIT · Apache-2.0 | **예** — 네 세트의 path 데이터를 exe 에서 찾아 확인 | 통과(허용 목록 안). 저작권 표기 의무 → 각 세트 `LICENSE` 와 `icons/ATTRIBUTION.md` 원문을 `FIGVISOR-NOTICES.txt` 에 싣는다 |
| 내장 테마 색값(Solarized · Tokyo Night · Nord · One Dark · Gruvbox 등) | craft-libs `crates/theme/themes`, 라이선스 `licenses/` | MIT 등(craft-libs NOTICE) | 예(테마 이름 · 색값) | 통과. craft-libs `ATTRIBUTION.md` 와 `licenses/` 전체를 `FIGVISOR-NOTICES.txt` 에 싣는다 |
| egui 기본 글꼴 5종 | egui 포크 `epaint_default_fonts/fonts` | 위 표 | 예 | 위 표 |
| 앱 아이콘 `figcraft.ico` · hicolor PNG · `figcraft-256.png` | figcraft 저장소, **0005 가 프레임 도형으로 바꿨다** | MIT OR Apache-2.0(업스트림 `assets/app-icon/LICENSE.txt`) | 예(바뀐 그림) | 통과. 원본 카멜레온 그림은 실행 파일에 들어가지 않는다(exe 에서 뽑은 아이콘을 눈으로 확인) |
| 기본 UI 키트 `assets/libraries/ui-kit.figcraft` | figcraft | MIT OR Apache-2.0 | 예 | 통과 |
| UI 번역 카탈로그 | figcraft `crates/ui-egui/locales` | MIT OR Apache-2.0 | 예 | 통과. ArtCraft 가 들어간 번역 줄은 0001 로 뺐다 |
| craft-libs 기본 테마 `themes/artcraft.json` | craft-libs | MIT OR Apache-2.0 | 예 | 저작권 문제 없음. 이름 문자열이 남는다(아래) |
| ArtCraft 이름 · 로고(`docs/brand/`) | figcraft | 오픈소스 아님 | 로고 파일은 컴파일되지 않는다 | 0001 로 화면 문자열 · 링크를 뺐다 |

## 남은 원본 이름 — 실행 파일 문자열 검사(Windows x64, 2026-12-18)

`build.mjs` 의 표장 검사가 UTF-8 · UTF-16LE 두 가지로 센다. 0001 이 뺀 문자열(`discord.gg` · "ArtCraft Crafting Apps" ·
"Made by the ArtCraft")과 업스트림 공유 서버 `collab.craftapps.dev` 는 **0건**이다(0001~0003 만 건 지난 빌드에는 서버 주소가
1건 있었다 — 빈 `FIGCRAFT_DEFAULT_SERVER` 가 먹었다). "artcraft"(대소문자 무시)는 UTF-8 로 25건 남고 UTF-16 은 0건이다. 1건
(figcraft `apps/figcraft/src/profile_root.rs` 의 Nightly 전용 경로 검사)을 빼면 전부 craft-libs(고치지 않는 git 의존성) 안에 있다:

검사는 아래 문장을 **바이트 그대로**만 허용하고, 앞에 공백이 있거나 뒤에 공백 · 문장부호가 붙은 맨 "ArtCraft" 는 실패시킨다.
UI 번역 카탈로그는 Brotli 로 압축돼 실행 파일 검사로는 보이지 않으므로(`crates/ui-egui/build.rs`) 패치를 건 소스의
`crates/ui-egui/locales/*.toml` 에서 "artcraft" 와 금지 문자열을 따로 찾는다(`checkSourceMarks`).

**Linux · macOS 는 아래 허용 목록으로 실패시키지 않는다.** 목록은 Windows x64 실행 파일의 문자열 배치로 만든 것이고, 다른 링커는
같은 craft-libs 상수를 다른 자리에 놓으며 OS 전용 코드(`crates/update/src/install/{linux,macos}.rs` 의 설치 오류 문장 등 — 업데이터를
끈 판에서는 불리지 않는다)의 문장도 다르다. 그 타깃들은 남은 것을 빌드 로그에 적기만 하고, 금지 문자열 · 번역 카탈로그 검사는 똑같이 실패시킨다.

| 문자열 | 건수 | 출처(craft-libs @6086036) | 화면에 나오는가 |
|---|---|---|---|
| 기본 테마의 `"name": "ArtCraft"` · `craft.artcraft` · 파일 키 · 그 id 를 비교하는 기계어 | 1 · 2 · 1 · 3 | `crates/theme` | 아니오 — FigCraft 에는 테마 고르는 화면이 없다 |
| "AI apps such as Claude … ArtCraft Launcher › Settings › AI agents …", "Off: turn on AI agents in ArtCraft Launcher …" | 2 | `crates/automation/src/ui/agents/words.rs:11,17` | **조건부.** 환경설정 › AI 에이전트 화면에서 스위트 `AI-MCP` 플래그(`%LOCALAPPDATA%\ArtCraft\flags.toml`)가 켜졌을 때만(`agents/mod.rs:90`). ArtCraft 스위트를 깐 사용자에게만 해당 |
| "ArtCraft Launcher: agents …", "couldn't watch the ArtCraft Launcher's agents switch …" | 2 | `crates/control/src/agents/switch.rs:76,83` | 로그 문장 |
| `artcraft-launcher` · `https://getartcraft.com/launcher-catalog.toml` · `ARTCRAFT_LAUNCHER_PRETEND_VERSION` | 2 · 2 · 1 | `crates/update` | 아니오 — 업데이터를 끈 판에서는 불리지 않는다(실행 시험에서 원격 연결 0) |
| `Documents/ArtCraft/Agents` | 1 | MCP 도구 설명 | 에이전트(MCP) 클라이언트에게만 |
| 맨 상수 "ArtCraft"(폴더 이름 · 개발사 이름) | 8 | `control/src/agents/folders.rs:20`(Documents\ArtCraft\Agents), `flags/src/lib.rs:109`(%LOCALAPPDATA%\ArtCraft\flags.toml 읽기), `nightly/src/protocol.rs:76`, `update/src/{app.rs:32,msi_migrate.rs,pins.rs:75}`, automation 의 MCP 폴더, figcraft `profile_root.rs` | 폴더 이름으로만. 에이전트 기본 폴더는 사람이 AI 에이전트를 켰을 때 쓰인다(기본은 꺼짐). 실행 시험에서 `Documents\ArtCraft` 는 생기지 않았다 |

그 밖에 화면에 남는 원본 이름(0005 보고 · 이번 확인):
- `help.about` 의 엔진 라벨은 0005 가 "About Figvisor" 로 바꿨다. 영어 UI 의 메인 메뉴 · 명령 팔레트는 이 엔진 라벨을 그대로 쓰므로
  (en.toml 에는 `[commands]` · `[menu]` 표가 없다) 바꾸지 않으면 "About FigCraft" 가 보였다. 한국어는 `[commands]` 의 "Figvisor 정보".
- "Open invite links in FigCraft"(엔진 라벨 · 환경설정 체크박스)는 남는다. 링크 등록을 지워 체크박스가 숨으므로 MCP · control
  응답에만 나온다.
- 번역 값에서 이름을 남긴 것: FigCraft 서버 · figcraft:// 링크("Link copied: it opens the file in FigCraft" — 우리 판은 이 링크를
  등록하지 않으므로 사실이다) · 웹 판 호스트 페이지 문구, 그리고 Figma 토큰 안내 한 줄(en `"Pasted layers normally include …"`).
- About 의 출처 표기 "Based on FigCraft" 와 업스트림 저장소 · 이슈 링크(의도한 것).
- `--version` 콘솔 출력 "FigCraft 0.21.0", Linux 앱 id `ai.storyteller.figcraft`, 에이전트 이름 `APP_NAME "FigCraft"`.

## 크레이트 목록 (license-inventory.mjs 출력)

Crates compiled into the native build (union of 5 targets): 686 (outside the allowlist: 6). Per target: win 525 · linux-x64 591 · linux-arm64 589 · mac-arm64 549 · mac-x64 551.

### Outside the allowlist

| crate | version | licence | source | targets |
|---|---|---|---|---|
| epaint_default_fonts | 0.37.0 | (MIT OR Apache-2.0) AND OFL-1.1 AND Ubuntu-font-1.0 | https://github.com/storytold/egui@c455004 | all |
| imbl | 7.0.2 | MPL-2.0+ | crates.io | all |
| imbl-sized-chunks | 0.2.0 | MPL-2.0+ | crates.io | all |
| jpeg-encoder | 0.7.1 | (MIT OR Apache-2.0) AND IJG | crates.io | all |
| webpki-root-certs | 1.0.11 | CDLA-Permissive-2.0 | crates.io | all |
| webpki-roots | 1.0.11 | CDLA-Permissive-2.0 | crates.io | all |

### All

| crate | version | licence | source | targets |
|---|---|---|---|---|
| accesskit | 0.25.2 | MIT OR Apache-2.0 | crates.io | all |
| accesskit_atspi_common | 0.21.1 | MIT OR Apache-2.0 | crates.io | linux-x64, linux-arm64 |
| accesskit_consumer | 0.39.2 | MIT OR Apache-2.0 | crates.io | all |
| accesskit_macos | 0.27.2 | MIT OR Apache-2.0 | crates.io | mac-arm64, mac-x64 |
| accesskit_unix | 0.24.1 | MIT OR Apache-2.0 | crates.io | linux-x64, linux-arm64 |
| accesskit_windows | 0.35.2 | MIT OR Apache-2.0 | crates.io | win |
| accesskit_winit | 0.34.2 | Apache-2.0 | crates.io | all |
| adler2 | 2.0.1 | 0BSD OR MIT OR Apache-2.0 | crates.io | all |
| ahash | 0.8.12 | MIT OR Apache-2.0 | crates.io | all |
| aho-corasick | 1.1.5 | Unlicense OR MIT | crates.io | all |
| alloc-no-stdlib | 2.0.4 | BSD-3-Clause | crates.io | all |
| alloc-no-stdlib | 3.0.0 | BSD-3-Clause | crates.io | all |
| alloc-stdlib | 0.2.4 | BSD-3-Clause | crates.io | all |
| alloc-stdlib | 0.3.0 | BSD-3-Clause | crates.io | all |
| allocator-api2 | 0.2.21 | MIT OR Apache-2.0 | crates.io | all |
| ambient-authority | 0.0.2 | Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT | crates.io | all |
| anstream | 1.0.0 | MIT OR Apache-2.0 | crates.io | all |
| anstyle | 1.0.14 | MIT OR Apache-2.0 | crates.io | all |
| anstyle-parse | 1.0.0 | MIT OR Apache-2.0 | crates.io | all |
| anstyle-query | 1.1.5 | MIT OR Apache-2.0 | crates.io | all |
| anstyle-wincon | 3.0.11 | MIT OR Apache-2.0 | crates.io | win |
| arboard | 3.7.0 | MIT OR Apache-2.0 | crates.io | all |
| archery | 1.2.3 | MIT | crates.io | all |
| arrayref | 0.3.9 | BSD-2-Clause | crates.io | all |
| arrayvec | 0.7.8 | MIT OR Apache-2.0 | crates.io | all |
| as-raw-xcb-connection | 1.0.1 | MIT OR Apache-2.0 | crates.io | linux-x64, linux-arm64 |
| ash | 0.38.0+1.3.281 | MIT OR Apache-2.0 | crates.io | all |
| async-broadcast | 0.7.2 | MIT OR Apache-2.0 | crates.io | linux-x64, linux-arm64 |
| async-channel | 2.5.0 | Apache-2.0 OR MIT | crates.io | linux-x64, linux-arm64 |
| async-executor | 1.14.0 | Apache-2.0 OR MIT | crates.io | linux-x64, linux-arm64 |
| async-io | 2.6.0 | Apache-2.0 OR MIT | crates.io | linux-x64, linux-arm64 |
| async-lock | 3.4.2 | Apache-2.0 OR MIT | crates.io | linux-x64, linux-arm64 |
| async-process | 2.5.0 | Apache-2.0 OR MIT | crates.io | linux-x64, linux-arm64 |
| async-signal | 0.2.14 | Apache-2.0 OR MIT | crates.io | linux-x64, linux-arm64 |
| async-task | 4.7.1 | Apache-2.0 OR MIT | crates.io | linux-x64, linux-arm64 |
| atomic-waker | 1.1.2 | Apache-2.0 OR MIT | crates.io | linux-x64, linux-arm64 |
| atspi | 0.29.0 | Apache-2.0 OR MIT | crates.io | linux-x64, linux-arm64 |
| atspi-common | 0.13.0 | Apache-2.0 OR MIT | crates.io | linux-x64, linux-arm64 |
| atspi-proxies | 0.13.0 | Apache-2.0 OR MIT | crates.io | linux-x64, linux-arm64 |
| base64 | 0.22.1 | MIT OR Apache-2.0 | crates.io | all |
| base64 | 0.23.1 | MIT OR Apache-2.0 | crates.io | all |
| base64ct | 1.8.3 | Apache-2.0 OR MIT | crates.io | all |
| bit_field | 0.10.4 | MIT OR Apache-2.0 | crates.io | all |
| bit-set | 0.10.0 | Apache-2.0 OR MIT | crates.io | all |
| bit-vec | 0.9.1 | Apache-2.0 OR MIT | crates.io | all |
| bitflags | 1.3.2 | MIT/Apache-2.0 | crates.io | all |
| bitflags | 2.13.2 | MIT OR Apache-2.0 | crates.io | all |
| block-buffer | 0.10.4 | MIT OR Apache-2.0 | crates.io | all |
| block-buffer | 0.12.1 | MIT OR Apache-2.0 | crates.io | all |
| block2 | 0.5.1 | MIT | crates.io | mac-arm64, mac-x64 |
| block2 | 0.6.2 | MIT | crates.io | mac-arm64, mac-x64 |
| blocking | 1.7.0 | Apache-2.0 OR MIT | crates.io | linux-x64, linux-arm64 |
| brotli | 8.0.4 | BSD-3-Clause AND MIT | crates.io | all |
| brotli-decompressor | 5.0.3 | BSD-3-Clause/MIT | crates.io | all |
| brotli-decompressor | 6.3.2 | BSD-3-Clause/MIT | crates.io | all |
| bumpalo | 3.20.3 | MIT OR Apache-2.0 | crates.io | all |
| bytemuck | 1.25.2 | Zlib OR Apache-2.0 OR MIT | crates.io | all |
| byteorder | 1.5.1 | Unlicense OR MIT | crates.io | linux-x64, linux-arm64 |
| byteorder-lite | 0.1.0 | Unlicense OR MIT | crates.io | all |
| bytes | 1.12.1 | MIT | crates.io | all |
| calendrical_calculations | 0.2.4 | Apache-2.0 | crates.io | all |
| calloop | 0.13.0 | MIT | crates.io | linux-x64, linux-arm64 |
| calloop | 0.14.5 | MIT | crates.io | linux-x64, linux-arm64 |
| calloop-wayland-source | 0.3.0 | MIT | crates.io | linux-x64, linux-arm64 |
| calloop-wayland-source | 0.4.1 | MIT | crates.io | linux-x64, linux-arm64 |
| cap-primitives | 4.0.3 | Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT | crates.io | all |
| cfg-if | 1.0.5 | MIT OR Apache-2.0 | crates.io | all |
| cgl | 0.3.2 | MIT / Apache-2.0 | crates.io | mac-arm64, mac-x64 |
| chacha20 | 0.10.2 | MIT OR Apache-2.0 | crates.io | all |
| chrono | 0.4.45 | MIT OR Apache-2.0 | crates.io | all |
| clipboard-win | 5.4.3 | BSL-1.0 | crates.io | win |
| cobs | 0.3.0 | MIT OR Apache-2.0 | crates.io | all |
| codespan-reporting | 0.13.1 | Apache-2.0 | crates.io | all |
| color | 0.3.3 | Apache-2.0 OR MIT | crates.io | all |
| color_quant | 1.1.0 | MIT | crates.io | all |
| colorchoice | 1.0.5 | MIT OR Apache-2.0 | crates.io | all |
| concurrent-queue | 2.5.0 | Apache-2.0 OR MIT | crates.io | linux-x64, linux-arm64 |
| const-oid | 0.10.2 | Apache-2.0 OR MIT | crates.io | all |
| constant_time_eq | 0.6.2 | CC0-1.0 OR MIT-0 OR Apache-2.0 | crates.io | all |
| cookie | 0.18.3 | MIT OR Apache-2.0 | crates.io | all |
| cookie_store | 0.22.1 | MIT OR Apache-2.0 | crates.io | all |
| core_maths | 0.1.1 | MIT | crates.io | all |
| core-foundation | 0.10.1 | MIT OR Apache-2.0 | crates.io | mac-arm64, mac-x64 |
| core-foundation | 0.9.4 | MIT OR Apache-2.0 | crates.io | mac-arm64, mac-x64 |
| core-foundation-sys | 0.8.7 | MIT OR Apache-2.0 | crates.io | mac-arm64, mac-x64 |
| core-graphics | 0.23.2 | MIT OR Apache-2.0 | crates.io | mac-arm64, mac-x64 |
| core-graphics | 0.25.0 | MIT OR Apache-2.0 | crates.io | mac-arm64, mac-x64 |
| core-graphics-types | 0.1.3 | MIT OR Apache-2.0 | crates.io | mac-arm64, mac-x64 |
| core-graphics-types | 0.2.0 | MIT OR Apache-2.0 | crates.io | mac-arm64, mac-x64 |
| core-text | 22.0.0 | MIT OR Apache-2.0 | crates.io | mac-arm64, mac-x64 |
| coreaudio-rs | 0.14.2 | MIT/Apache-2.0 | crates.io | mac-arm64, mac-x64 |
| cpal | 0.18.2 | Apache-2.0 | crates.io | win, mac-arm64, mac-x64 |
| cpufeatures | 0.2.17 | MIT OR Apache-2.0 | crates.io | all |
| cpufeatures | 0.3.1 | MIT OR Apache-2.0 | crates.io | all |
| craft-ai-agents | 0.1.0 | MIT OR Apache-2.0 | https://github.com/storytold/craft-ai-integrations@d94a359 | all |
| craft-appkit | 0.1.0 | MIT OR Apache-2.0 | https://github.com/storytold/craft-libs@6086036 | mac-arm64, mac-x64 |
| craft-atomic | 0.1.0 | MIT OR Apache-2.0 | https://github.com/storytold/craft-libs@6086036 | all |
| craft-automation | 0.1.0 | MIT OR Apache-2.0 | https://github.com/storytold/craft-libs@6086036 | all |
| craft-behavior | 0.1.0 | MIT OR Apache-2.0 | https://github.com/storytold/craft-libs@6086036 | all |
| craft-cloud-ui | 0.1.0 | MIT OR Apache-2.0 | https://github.com/storytold/craft-libs@6086036 | all |
| craft-cms | 0.1.0 | MIT OR Apache-2.0 | https://github.com/storytold/craft-libs@6086036 | all |
| craft-codepage | 0.1.0 | MIT OR Apache-2.0 | https://github.com/storytold/craft-libs@6086036 | all |
| craft-color | 0.1.0 | MIT OR Apache-2.0 | https://github.com/storytold/craft-libs@6086036 | all |
| craft-color-transform | 0.1.0 | MIT OR Apache-2.0 | https://github.com/storytold/craft-libs@6086036 | all |
| craft-control | 0.1.0 | MIT OR Apache-2.0 | https://github.com/storytold/craft-libs@6086036 | all |
| craft-control-protocol | 0.1.0 | MIT OR Apache-2.0 | https://github.com/storytold/craft-libs@6086036 | all |
| craft-crop-geom | 0.1.0 | MIT OR Apache-2.0 | https://github.com/storytold/craft-libs@6086036 | all |
| craft-crw | 0.1.0 | MIT OR Apache-2.0 | https://github.com/storytold/craft-libs@6086036 | all |
| craft-dds | 0.1.0 | MIT OR Apache-2.0 | https://github.com/storytold/craft-libs@6086036 | all |
| craft-develop | 0.1.0 | MIT OR Apache-2.0 | https://github.com/storytold/craft-libs@6086036 | all |
| craft-develop-model | 0.1.0 | MIT OR Apache-2.0 | https://github.com/storytold/craft-libs@6086036 | all |
| craft-docpath | 0.1.0 | MIT OR Apache-2.0 | https://github.com/storytold/craft-libs@6086036 | all |
| craft-fig | 0.1.0 | MIT OR Apache-2.0 | https://github.com/storytold/craft-libs@6086036 | all |
| craft-figcraft-format | 0.1.0 | MIT OR Apache-2.0 | https://github.com/storytold/craft-libs@6086036 | all |
| craft-figma-rest | 0.1.0 | MIT OR Apache-2.0 | https://github.com/storytold/craft-libs@6086036 | all |
| craft-flags | 0.1.0 | MIT OR Apache-2.0 | https://github.com/storytold/craft-libs@6086036 | all |
| craft-font-catalog | 0.1.0 | MIT OR Apache-2.0 | https://github.com/storytold/craft-libs@6086036 | all |
| craft-font-os-windows | 0.1.0 | MIT OR Apache-2.0 | https://github.com/storytold/craft-libs@6086036 | all |
| craft-font-store | 0.1.0 | MIT OR Apache-2.0 | https://github.com/storytold/craft-libs@6086036 | all |
| craft-fonts-build | 0.1.0 | MIT OR Apache-2.0 | https://github.com/storytold/craft-libs@6086036 | all |
| craft-geom | 0.1.0 | MIT OR Apache-2.0 | https://github.com/storytold/craft-libs@6086036 | all |
| craft-gif | 0.1.0 | MIT OR Apache-2.0 | https://github.com/storytold/craft-libs@6086036 | all |
| craft-host | 0.1.0 | MIT OR Apache-2.0 | https://github.com/storytold/craft-libs@6086036 | all |
| craft-i18n | 0.1.0 | MIT OR Apache-2.0 | https://github.com/storytold/craft-libs@6086036 | all |
| craft-image-codecs | 0.1.0 | MIT OR Apache-2.0 | https://github.com/storytold/craft-libs@6086036 | all |
| craft-jpeg | 0.1.0 | MIT OR Apache-2.0 | https://github.com/storytold/craft-libs@6086036 | all |
| craft-keymap | 0.1.0 | MIT OR Apache-2.0 | https://github.com/storytold/craft-libs@6086036 | all |
| craft-kiwi | 0.1.0 | MIT OR Apache-2.0 | https://github.com/storytold/craft-libs@6086036 | all |
| craft-menu | 0.1.0 | MIT OR Apache-2.0 | https://github.com/storytold/craft-libs@6086036 | mac-arm64, mac-x64 |
| craft-metadata | 0.1.0 | MIT OR Apache-2.0 | https://github.com/storytold/craft-libs@6086036 | all |
| craft-nightly | 0.1.0 | MIT OR Apache-2.0 | https://github.com/storytold/craft-libs@6086036 | all |
| craft-pathops | 0.1.0 | MIT OR Apache-2.0 | https://github.com/storytold/craft-libs@6086036 | all |
| craft-pdf | 0.1.0 | MIT OR Apache-2.0 | https://github.com/storytold/craft-libs@6086036 | all |
| craft-penpot | 0.1.0 | MIT OR Apache-2.0 | https://github.com/storytold/craft-libs@6086036 | all |
| craft-platform | 0.1.0 | MIT OR Apache-2.0 | https://github.com/storytold/craft-libs@6086036 | all |
| craft-quit | 0.1.0 | MIT OR Apache-2.0 | https://github.com/storytold/craft-libs@6086036 | all |
| craft-raw | 0.1.0 | MIT OR Apache-2.0 | https://github.com/storytold/craft-libs@6086036 | all |
| craft-settings | 0.1.0 | MIT OR Apache-2.0 | https://github.com/storytold/craft-libs@6086036 | all |
| craft-sketch | 0.1.0 | MIT OR Apache-2.0 | https://github.com/storytold/craft-libs@6086036 | all |
| craft-svg | 0.1.0 | MIT OR Apache-2.0 | https://github.com/storytold/craft-libs@6086036 | all |
| craft-tablet | 0.1.0 | MIT OR Apache-2.0 | https://github.com/storytold/craft-libs@6086036 | all |
| craft-theme | 0.1.0 | MIT OR Apache-2.0 | https://github.com/storytold/craft-libs@6086036 | all |
| craft-tiff | 0.1.0 | MIT OR Apache-2.0 | https://github.com/storytold/craft-libs@6086036 | all |
| craft-tracked | 0.1.0 | MIT OR Apache-2.0 | https://github.com/storytold/craft-libs@6086036 | all |
| craft-ui | 0.1.0 | MIT OR Apache-2.0 | https://github.com/storytold/craft-libs@6086036 | all |
| craft-ui-canvas | 0.1.0 | MIT OR Apache-2.0 | https://github.com/storytold/craft-libs@6086036 | all |
| craft-ui-contract | 0.1.0 | MIT OR Apache-2.0 | https://github.com/storytold/craft-libs@6086036 | all |
| craft-ui-panels | 0.1.0 | MIT OR Apache-2.0 | https://github.com/storytold/craft-libs@6086036 | all |
| craft-ui-patterns | 0.1.0 | MIT OR Apache-2.0 | https://github.com/storytold/craft-libs@6086036 | all |
| craft-ui-shell | 0.1.0 | MIT OR Apache-2.0 | https://github.com/storytold/craft-libs@6086036 | all |
| craft-ui-widgets | 0.1.0 | MIT OR Apache-2.0 | https://github.com/storytold/craft-libs@6086036 | all |
| craft-update | 0.1.0 | MIT OR Apache-2.0 | https://github.com/storytold/craft-libs@6086036 | all |
| craft-vectordrawable | 0.1.0 | MIT OR Apache-2.0 | https://github.com/storytold/craft-libs@6086036 | all |
| craft-wayland | 0.1.0 | MIT OR Apache-2.0 | https://github.com/storytold/craft-libs@6086036 | linux-x64, linux-arm64 |
| craft-win32 | 0.1.0 | MIT OR Apache-2.0 | https://github.com/storytold/craft-libs@6086036 | win |
| craft-window | 0.1.0 | MIT OR Apache-2.0 | https://github.com/storytold/craft-libs@6086036 | all |
| craft-xml | 0.1.0 | MIT OR Apache-2.0 | https://github.com/storytold/craft-libs@6086036 | all |
| craft-zip | 0.1.0 | MIT OR Apache-2.0 | https://github.com/storytold/craft-libs@6086036 | all |
| crc32fast | 1.5.3 | MIT OR Apache-2.0 | crates.io | all |
| crossbeam-channel | 0.5.17 | MIT OR Apache-2.0 | crates.io | mac-arm64, mac-x64 |
| crossbeam-deque | 0.8.8 | MIT OR Apache-2.0 | crates.io | all |
| crossbeam-epoch | 0.9.21 | MIT OR Apache-2.0 | crates.io | all |
| crossbeam-utils | 0.8.23 | MIT OR Apache-2.0 | crates.io | all |
| crypto-common | 0.1.7 | MIT OR Apache-2.0 | crates.io | all |
| crypto-common | 0.2.2 | MIT OR Apache-2.0 | crates.io | all |
| cursor-icon | 1.2.0 | MIT OR Apache-2.0 OR Zlib | crates.io | all |
| curve25519-dalek | 5.1.0 | BSD-3-Clause | crates.io | all |
| dasp_sample | 0.11.0 | MIT OR Apache-2.0 | crates.io | win, mac-arm64, mac-x64 |
| data-encoding | 2.11.1 | MIT | crates.io | all |
| data-url | 0.3.2 | MIT OR Apache-2.0 | crates.io | all |
| defmt | 1.2.0 | MIT OR Apache-2.0 | crates.io | all |
| der | 0.8.3 | Apache-2.0 OR MIT | crates.io | all |
| deranged | 0.5.9 | MIT OR Apache-2.0 | crates.io | all |
| deunicode | 1.6.2 | BSD-3-Clause | crates.io | all |
| digest | 0.10.7 | MIT OR Apache-2.0 | crates.io | all |
| digest | 0.11.3 | MIT OR Apache-2.0 | crates.io | all |
| dirs | 7.0.0 | MIT OR Apache-2.0 | crates.io | all |
| dirs-sys | 0.5.0 | MIT OR Apache-2.0 | crates.io | all |
| dispatch | 0.2.0 | MIT | crates.io | mac-arm64, mac-x64 |
| dispatch2 | 0.3.1 | Zlib OR Apache-2.0 OR MIT | crates.io | mac-arm64, mac-x64 |
| dlib | 0.5.3 | MIT | crates.io | linux-x64, linux-arm64, mac-arm64, mac-x64 |
| downcast-rs | 1.2.1 | MIT/Apache-2.0 | crates.io | linux-x64, linux-arm64 |
| dpi | 0.1.2 | Apache-2.0 AND MIT | crates.io | all |
| dunce | 1.0.5 | CC0-1.0 OR MIT-0 OR Apache-2.0 | crates.io | win |
| ecolor | 0.37.0 | MIT OR Apache-2.0 | https://github.com/storytold/egui@c455004 | all |
| ed25519 | 3.0.0 | Apache-2.0 OR MIT | crates.io | all |
| ed25519-dalek | 3.0.0 | BSD-3-Clause | crates.io | all |
| eframe | 0.37.0 | MIT OR Apache-2.0 | https://github.com/storytold/egui@c455004 | all |
| egui | 0.37.0 | MIT OR Apache-2.0 | https://github.com/storytold/egui@c455004 | all |
| egui_extras | 0.37.0 | MIT OR Apache-2.0 | https://github.com/storytold/egui@c455004 | all |
| egui_glow | 0.37.0 | MIT OR Apache-2.0 | https://github.com/storytold/egui@c455004 | all |
| egui-wgpu | 0.37.0 | MIT OR Apache-2.0 | https://github.com/storytold/egui@c455004 | all |
| egui-winit | 0.37.0 | MIT OR Apache-2.0 | https://github.com/storytold/egui@c455004 | all |
| either | 1.19.0 | MIT OR Apache-2.0 | crates.io | all |
| emath | 0.37.0 | MIT OR Apache-2.0 | https://github.com/storytold/egui@c455004 | all |
| embedded-io | 0.4.0 | MIT OR Apache-2.0 | crates.io | all |
| embedded-io | 0.6.1 | MIT OR Apache-2.0 | crates.io | all |
| endi | 1.1.1 | MIT | crates.io | linux-x64, linux-arm64 |
| enum-map | 3.1.0 | MIT OR Apache-2.0 | crates.io | all |
| enumflags2 | 0.7.12 | MIT OR Apache-2.0 | crates.io | linux-x64, linux-arm64 |
| env_filter | 2.0.0 | MIT OR Apache-2.0 | crates.io | all |
| env_logger | 0.11.11 | MIT OR Apache-2.0 | crates.io | all |
| epaint | 0.37.0 | MIT OR Apache-2.0 | https://github.com/storytold/egui@c455004 | all |
| epaint_default_fonts | 0.37.0 | (MIT OR Apache-2.0) AND OFL-1.1 AND Ubuntu-font-1.0 | https://github.com/storytold/egui@c455004 | all |
| equivalent | 1.0.3 | Apache-2.0 OR MIT | crates.io | all |
| errno | 0.3.14 | MIT OR Apache-2.0 | crates.io | linux-x64, linux-arm64, mac-arm64, mac-x64 |
| error-code | 3.4.0 | BSL-1.0 | crates.io | win |
| euclid | 0.22.14 | MIT OR Apache-2.0 | crates.io | all |
| event-listener | 5.4.2 | Apache-2.0 OR MIT | crates.io | linux-x64, linux-arm64 |
| event-listener-strategy | 0.5.4 | Apache-2.0 OR MIT | crates.io | linux-x64, linux-arm64 |
| exr | 1.74.3 | BSD-3-Clause | crates.io | all |
| fastrand | 2.5.0 | Apache-2.0 OR MIT | crates.io | all |
| fax | 0.2.7 | MIT | crates.io | all |
| fdeflate | 0.3.7 | MIT OR Apache-2.0 | crates.io | all |
| fearless_simd | 0.4.1 | Apache-2.0 OR MIT | crates.io | all |
| figcraft | 0.21.0 | MIT OR Apache-2.0 | workspace | all |
| figcraft-agent | 0.21.0 | MIT OR Apache-2.0 | workspace | all |
| figcraft-collab | 0.21.0 | MIT OR Apache-2.0 | workspace | all |
| figcraft-collab-net | 0.21.0 | MIT OR Apache-2.0 | workspace | all |
| figcraft-color | 0.21.0 | MIT OR Apache-2.0 | workspace | all |
| figcraft-doc | 0.21.0 | MIT OR Apache-2.0 | workspace | all |
| figcraft-engine | 0.21.0 | MIT OR Apache-2.0 | workspace | all |
| figcraft-format | 0.21.0 | MIT OR Apache-2.0 | workspace | all |
| figcraft-geom | 0.21.0 | MIT OR Apache-2.0 | workspace | all |
| figcraft-layout | 0.21.0 | MIT OR Apache-2.0 | workspace | all |
| figcraft-mcp | 0.21.0 | MIT OR Apache-2.0 | workspace | all |
| figcraft-pathops | 0.21.0 | MIT OR Apache-2.0 | workspace | all |
| figcraft-pdf | 0.21.0 | MIT OR Apache-2.0 | workspace | all |
| figcraft-plugin | 0.21.0 | MIT OR Apache-2.0 | workspace | all |
| figcraft-render | 0.21.0 | MIT OR Apache-2.0 | workspace | all |
| figcraft-svg | 0.21.0 | MIT OR Apache-2.0 | workspace | all |
| figcraft-text | 0.21.0 | MIT OR Apache-2.0 | workspace | all |
| figcraft-ui-egui | 0.21.0 | MIT OR Apache-2.0 | workspace | all |
| figcraft-vectordrawable | 0.21.0 | MIT OR Apache-2.0 | workspace | all |
| filetime | 0.2.29 | MIT/Apache-2.0 | crates.io | all |
| fixed_decimal | 0.7.3 | Unicode-3.0 | crates.io | all |
| fixedbitset | 0.5.7 | MIT OR Apache-2.0 | crates.io | linux-x64, linux-arm64 |
| flate2 | 1.1.10 | MIT OR Apache-2.0 | crates.io | all |
| float-cmp | 0.9.0 | MIT | crates.io | all |
| fmv-macos-events | 0.2.0 | MIT OR Apache-2.0 | crates.io | mac-arm64, mac-x64 |
| foldhash | 0.1.5 | Zlib | crates.io | all |
| foldhash | 0.2.0 | Zlib | crates.io | all |
| font-types | 0.11.3 | MIT OR Apache-2.0 | crates.io | all |
| font-types | 0.12.7 | MIT OR Apache-2.0 | crates.io | all |
| fontconfig-parser | 0.5.8 | MIT | crates.io | linux-x64, linux-arm64 |
| fontdb | 0.24.0 | MIT | crates.io | all |
| fontique | 0.11.1 | Apache-2.0 OR MIT | crates.io | all |
| foreign-types | 0.5.0 | MIT/Apache-2.0 | crates.io | mac-arm64, mac-x64 |
| foreign-types-shared | 0.3.1 | MIT/Apache-2.0 | crates.io | mac-arm64, mac-x64 |
| form_urlencoded | 1.2.2 | MIT OR Apache-2.0 | crates.io | all |
| fs-set-times | 0.20.3 | Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT | crates.io | all |
| futures | 0.3.34 | MIT OR Apache-2.0 | crates.io | linux-x64, linux-arm64 |
| futures-channel | 0.3.34 | MIT OR Apache-2.0 | crates.io | linux-x64, linux-arm64 |
| futures-core | 0.3.34 | MIT OR Apache-2.0 | crates.io | linux-x64, linux-arm64 |
| futures-executor | 0.3.34 | MIT OR Apache-2.0 | crates.io | linux-x64, linux-arm64 |
| futures-io | 0.3.34 | MIT OR Apache-2.0 | crates.io | linux-x64, linux-arm64 |
| futures-lite | 2.6.1 | Apache-2.0 OR MIT | crates.io | linux-x64, linux-arm64 |
| futures-sink | 0.3.34 | MIT OR Apache-2.0 | crates.io | linux-x64, linux-arm64 |
| futures-task | 0.3.34 | MIT OR Apache-2.0 | crates.io | linux-x64, linux-arm64 |
| futures-util | 0.3.34 | MIT OR Apache-2.0 | crates.io | linux-x64, linux-arm64 |
| generic-array | 0.14.7 | MIT | crates.io | all |
| gethostname | 1.1.0 | Apache-2.0 | crates.io | linux-x64, linux-arm64 |
| getrandom | 0.2.17 | MIT OR Apache-2.0 | crates.io | all |
| getrandom | 0.3.4 | MIT OR Apache-2.0 | crates.io | all |
| getrandom | 0.4.3 | MIT OR Apache-2.0 | crates.io | all |
| gif | 0.14.2 | MIT OR Apache-2.0 | crates.io | all |
| glifo | 0.1.1 | Apache-2.0 OR MIT | crates.io | all |
| glifo | 0.3.0 | Apache-2.0 OR MIT | crates.io | all |
| glow | 0.17.0 | MIT OR Apache-2.0 OR Zlib | crates.io | all |
| glutin | 0.32.3 | Apache-2.0 | crates.io | all |
| glutin_egl_sys | 0.7.1 | Apache-2.0 | crates.io | win, linux-x64, linux-arm64 |
| glutin_glx_sys | 0.6.1 | Apache-2.0 | crates.io | linux-x64, linux-arm64 |
| glutin_wgl_sys | 0.6.1 | Apache-2.0 | crates.io | win |
| glutin-winit | 0.5.0 | MIT | crates.io | all |
| gpu-allocator | 0.28.0 | MIT OR Apache-2.0 | crates.io | all |
| guillotiere | 0.7.0 | MIT/Apache-2.0 | crates.io | all |
| half | 2.7.1 | MIT OR Apache-2.0 | crates.io | all |
| harfrust | 0.12.0 | MIT | crates.io | all |
| harfrust | 0.13.3 | MIT | crates.io | all |
| hashbrown | 0.15.5 | MIT OR Apache-2.0 | crates.io | all |
| hashbrown | 0.16.1 | MIT OR Apache-2.0 | crates.io | all |
| hashbrown | 0.17.1 | MIT OR Apache-2.0 | crates.io | all |
| hayro | 0.7.1 | Apache-2.0 OR MIT | https://github.com/storytold/craft-libs@6086036 | all |
| hayro-ccitt | 0.3.0 | Apache-2.0 OR MIT | crates.io | all |
| hayro-cmap | 0.1.2 | Apache-2.0 OR MIT | crates.io | all |
| hayro-interpret | 0.7.0 | Apache-2.0 OR MIT | https://github.com/storytold/craft-libs@6086036 | all |
| hayro-jbig2 | 0.3.0 | Apache-2.0 OR MIT | https://github.com/storytold/craft-libs@6086036 | all |
| hayro-jpeg2000 | 0.3.5 | Apache-2.0 OR MIT | crates.io | all |
| hayro-postscript | 0.2.0 | Apache-2.0 OR MIT | crates.io | all |
| hayro-syntax | 0.7.2 | Apache-2.0 OR MIT | https://github.com/storytold/craft-libs@6086036 | all |
| hex | 0.4.3 | MIT OR Apache-2.0 | crates.io | linux-x64, linux-arm64 |
| hmac | 0.12.1 | MIT OR Apache-2.0 | crates.io | all |
| http | 1.5.0 | MIT OR Apache-2.0 | crates.io | all |
| httparse | 1.10.1 | MIT OR Apache-2.0 | crates.io | all |
| hybrid-array | 0.4.15 | MIT OR Apache-2.0 | crates.io | all |
| iana-time-zone | 0.1.65 | MIT OR Apache-2.0 | crates.io | linux-x64, linux-arm64, mac-arm64, mac-x64 |
| icu_calendar | 2.3.0 | Unicode-3.0 | crates.io | all |
| icu_collator | 2.3.1 | Unicode-3.0 | crates.io | all |
| icu_collections | 2.3.0 | Unicode-3.0 | crates.io | all |
| icu_datetime | 2.3.0 | Unicode-3.0 | crates.io | all |
| icu_decimal | 2.3.0 | Unicode-3.0 | crates.io | all |
| icu_locale_core | 2.3.0 | Unicode-3.0 | crates.io | all |
| icu_locale_fallback | 2.3.0 | Unicode-3.0 | crates.io | all |
| icu_locale_fallback_data | 2.3.0 | Unicode-3.0 | crates.io | all |
| icu_normalizer | 2.3.0 | Unicode-3.0 | crates.io | all |
| icu_normalizer_data | 2.3.0 | Unicode-3.0 | crates.io | all |
| icu_pattern | 0.5.1 | Unicode-3.0 | crates.io | all |
| icu_plurals | 2.3.0 | Unicode-3.0 | crates.io | all |
| icu_properties | 2.3.0 | Unicode-3.0 | crates.io | all |
| icu_properties_data | 2.3.0 | Unicode-3.0 | crates.io | all |
| icu_provider | 2.3.1 | Unicode-3.0 | crates.io | all |
| icu_provider_adapters | 2.3.0 | Unicode-3.0 | crates.io | all |
| icu_provider_blob | 2.3.0 | Unicode-3.0 | crates.io | all |
| icu_segmenter | 2.3.0 | Unicode-3.0 | crates.io | all |
| icu_segmenter_data | 2.3.0 | Unicode-3.0 | crates.io | all |
| icu_time | 2.3.0 | Unicode-3.0 | crates.io | all |
| idna | 1.1.0 | MIT OR Apache-2.0 | crates.io | all |
| idna_adapter | 1.2.2 | Apache-2.0 OR MIT | crates.io | all |
| image | 0.25.10 | MIT OR Apache-2.0 | crates.io | all |
| image-webp | 0.2.4 | MIT OR Apache-2.0 | crates.io | all |
| imagesize | 0.14.0 | MIT | crates.io | all |
| imagesize | 0.15.0 | MIT | crates.io | all |
| imbl | 7.0.2 | MPL-2.0+ | crates.io | all |
| imbl-sized-chunks | 0.2.0 | MPL-2.0+ | crates.io | all |
| indexmap | 2.14.2 | Apache-2.0 OR MIT | crates.io | all |
| inotify | 0.11.5 | ISC | crates.io | linux-x64, linux-arm64 |
| inotify-sys | 0.1.8 | ISC | crates.io | linux-x64, linux-arm64 |
| inventory | 0.3.25 | MIT OR Apache-2.0 | crates.io | all |
| io-extras | 0.19.0 | Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT | crates.io | all |
| io-lifetimes | 2.0.4 | Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT | crates.io | all |
| io-lifetimes | 3.0.1 | Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT | crates.io | all |
| ipnet | 2.12.2 | MIT OR Apache-2.0 | crates.io | all |
| is_terminal_polyfill | 1.70.2 | MIT OR Apache-2.0 | crates.io | all |
| itertools | 0.15.0 | MIT OR Apache-2.0 | crates.io | all |
| itoa | 1.0.18 | MIT OR Apache-2.0 | crates.io | all |
| jiff | 0.2.38 | Unlicense OR MIT | crates.io | all |
| jiff-core | 0.1.1 | Unlicense OR MIT | crates.io | all |
| jpeg-encoder | 0.7.1 | (MIT OR Apache-2.0) AND IJG | crates.io | all |
| jxl-bitstream | 1.1.0 | MIT OR Apache-2.0 | crates.io | all |
| jxl-coding | 1.0.1 | MIT OR Apache-2.0 | crates.io | all |
| jxl-color | 0.11.0 | MIT OR Apache-2.0 | crates.io | all |
| jxl-frame | 0.13.3 | MIT OR Apache-2.0 | crates.io | all |
| jxl-grid | 0.6.2 | MIT OR Apache-2.0 | crates.io | all |
| jxl-image | 0.13.0 | MIT OR Apache-2.0 | crates.io | all |
| jxl-jbr | 0.2.1 | MIT OR Apache-2.0 | crates.io | all |
| jxl-modular | 0.11.3 | MIT OR Apache-2.0 | crates.io | all |
| jxl-oxide | 0.12.6 | MIT OR Apache-2.0 | crates.io | all |
| jxl-oxide-common | 1.0.0 | MIT OR Apache-2.0 | crates.io | all |
| jxl-render | 0.12.4 | MIT OR Apache-2.0 | crates.io | all |
| jxl-threadpool | 1.0.0 | MIT OR Apache-2.0 | crates.io | all |
| jxl-vardct | 0.11.1 | MIT OR Apache-2.0 | crates.io | all |
| keyboard-types | 0.8.3 | MIT OR Apache-2.0 | crates.io | mac-arm64, mac-x64 |
| khronos-egl | 6.0.0 | MIT/Apache-2.0 | crates.io | all |
| krilla | 0.8.2 | MIT OR Apache-2.0 | https://github.com/storytold/craft-libs@6086036 | all |
| kurbo | 0.13.1 | Apache-2.0 OR MIT | crates.io | all |
| lebe | 0.5.3 | BSD-3-Clause | crates.io | all |
| libc | 0.2.191 | MIT OR Apache-2.0 | crates.io | all |
| libloading | 0.8.9 | ISC | crates.io | all |
| libm | 0.2.16 | MIT | crates.io | all |
| linebender_resource_handle | 0.1.1 | Apache-2.0 OR MIT | crates.io | all |
| linesweeper | 0.5.0 | MIT OR Apache-2.0 | crates.io | all |
| linux-raw-sys | 0.12.1 | Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT | crates.io | linux-x64, linux-arm64 |
| linux-raw-sys | 0.4.15 | Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT | crates.io | linux-x64, linux-arm64 |
| litemap | 0.8.3 | Unicode-3.0 | crates.io | all |
| lock_api | 0.4.14 | MIT OR Apache-2.0 | crates.io | all |
| log | 0.4.34 | MIT OR Apache-2.0 | crates.io | all |
| mach2 | 0.6.0 | BSD-2-Clause OR MIT OR Apache-2.0 | crates.io | mac-arm64, mac-x64 |
| maybe-owned | 0.3.4 | MIT OR Apache-2.0 | crates.io | all |
| md-5 | 0.10.6 | MIT OR Apache-2.0 | crates.io | all |
| memchr | 2.8.3 | Unlicense OR MIT | crates.io | all |
| memmap2 | 0.9.12 | MIT OR Apache-2.0 | crates.io | all |
| memoffset | 0.9.1 | MIT | crates.io | all |
| miniz_oxide | 0.8.9 | MIT OR Zlib OR Apache-2.0 | crates.io | all |
| miniz_oxide | 0.9.1 | MIT OR Zlib OR Apache-2.0 | crates.io | all |
| mio | 1.2.5 | MIT | crates.io | linux-x64, linux-arm64 |
| moxcms | 0.8.1 | BSD-3-Clause OR Apache-2.0 | crates.io | all |
| muda | 0.21.2 | Apache-2.0 OR MIT | crates.io | mac-arm64, mac-x64 |
| multiversion | 0.8.1 | MIT OR Apache-2.0 | crates.io | win, linux-x64, mac-x64 |
| naga | 30.0.1 | MIT OR Apache-2.0 | crates.io | all |
| naga-types | 30.0.1 | MIT OR Apache-2.0 | crates.io | all |
| nix | 0.31.3 | MIT | crates.io | mac-arm64, mac-x64 |
| nohash-hasher | 0.2.0 | Apache-2.0 OR MIT | crates.io | all |
| nom | 8.0.0 | MIT | crates.io | linux-x64, linux-arm64 |
| notify | 9.0.0 | CC0-1.0 | crates.io | all |
| notify-types | 2.3.1 | MIT OR Apache-2.0 | crates.io | all |
| ntapi | 0.4.3 | Apache-2.0 OR MIT | crates.io | win |
| num-conv | 0.2.2 | MIT OR Apache-2.0 | crates.io | all |
| num-traits | 0.2.19 | MIT OR Apache-2.0 | crates.io | all |
| objc-sys | 0.3.5 | MIT | crates.io | mac-arm64, mac-x64 |
| objc2 | 0.5.3 | MIT | crates.io | mac-arm64, mac-x64 |
| objc2 | 0.6.5 | MIT | crates.io | mac-arm64, mac-x64 |
| objc2-app-kit | 0.2.2 | MIT | crates.io | mac-arm64, mac-x64 |
| objc2-app-kit | 0.3.2 | Zlib OR Apache-2.0 OR MIT | crates.io | mac-arm64, mac-x64 |
| objc2-audio-toolbox | 0.3.2 | Zlib OR Apache-2.0 OR MIT | crates.io | mac-arm64, mac-x64 |
| objc2-cloud-kit | 0.3.2 | Zlib OR Apache-2.0 OR MIT | crates.io | mac-arm64, mac-x64 |
| objc2-core-audio | 0.3.2 | Zlib OR Apache-2.0 OR MIT | crates.io | mac-arm64, mac-x64 |
| objc2-core-audio-types | 0.3.2 | Zlib OR Apache-2.0 OR MIT | crates.io | mac-arm64, mac-x64 |
| objc2-core-data | 0.2.2 | MIT | crates.io | mac-arm64, mac-x64 |
| objc2-core-data | 0.3.2 | Zlib OR Apache-2.0 OR MIT | crates.io | mac-arm64, mac-x64 |
| objc2-core-foundation | 0.3.2 | Zlib OR Apache-2.0 OR MIT | crates.io | mac-arm64, mac-x64 |
| objc2-core-graphics | 0.3.2 | Zlib OR Apache-2.0 OR MIT | crates.io | mac-arm64, mac-x64 |
| objc2-core-image | 0.2.2 | MIT | crates.io | mac-arm64, mac-x64 |
| objc2-core-image | 0.3.2 | Zlib OR Apache-2.0 OR MIT | crates.io | mac-arm64, mac-x64 |
| objc2-core-services | 0.3.2 | Zlib OR Apache-2.0 OR MIT | crates.io | mac-arm64, mac-x64 |
| objc2-core-text | 0.3.2 | Zlib OR Apache-2.0 OR MIT | crates.io | mac-arm64, mac-x64 |
| objc2-core-video | 0.3.2 | Zlib OR Apache-2.0 OR MIT | crates.io | mac-arm64, mac-x64 |
| objc2-encode | 4.1.0 | MIT | crates.io | mac-arm64, mac-x64 |
| objc2-foundation | 0.2.2 | MIT | crates.io | mac-arm64, mac-x64 |
| objc2-foundation | 0.3.2 | MIT | crates.io | mac-arm64, mac-x64 |
| objc2-io-kit | 0.3.2 | Zlib OR Apache-2.0 OR MIT | crates.io | mac-arm64, mac-x64 |
| objc2-io-surface | 0.3.2 | Zlib OR Apache-2.0 OR MIT | crates.io | mac-arm64, mac-x64 |
| objc2-metal | 0.2.2 | MIT | crates.io | mac-arm64, mac-x64 |
| objc2-metal | 0.3.2 | Zlib OR Apache-2.0 OR MIT | crates.io | mac-arm64, mac-x64 |
| objc2-quartz-core | 0.2.2 | MIT | crates.io | mac-arm64, mac-x64 |
| objc2-quartz-core | 0.3.2 | Zlib OR Apache-2.0 OR MIT | crates.io | mac-arm64, mac-x64 |
| once_cell | 1.21.4 | MIT OR Apache-2.0 | crates.io | all |
| once_cell_polyfill | 1.70.2 | MIT OR Apache-2.0 | crates.io | win |
| openssl-probe | 0.2.1 | MIT OR Apache-2.0 | crates.io | linux-x64, linux-arm64 |
| option-ext | 0.2.0 | MPL-2.0 | crates.io | all |
| ordered-float | 5.5.1 | MIT | crates.io | all |
| ordered-stream | 0.2.0 | MIT OR Apache-2.0 | crates.io | linux-x64, linux-arm64 |
| os_pipe | 1.2.3 | MIT | crates.io | linux-x64, linux-arm64 |
| parking | 2.2.1 | Apache-2.0 OR MIT | crates.io | linux-x64, linux-arm64 |
| parking_lot | 0.12.5 | MIT OR Apache-2.0 | crates.io | all |
| parking_lot_core | 0.9.12 | MIT OR Apache-2.0 | crates.io | all |
| parlance | 0.1.1 | Apache-2.0 OR MIT | crates.io | all |
| pdf-writer | 0.15.0 | MIT OR Apache-2.0 | crates.io | all |
| pem-rfc7468 | 1.0.0 | Apache-2.0 OR MIT | crates.io | all |
| peniko | 0.6.1 | Apache-2.0 OR MIT | crates.io | all |
| percent-encoding | 2.3.2 | MIT OR Apache-2.0 | crates.io | all |
| petgraph | 0.8.3 | MIT OR Apache-2.0 | crates.io | linux-x64, linux-arm64 |
| phf | 0.13.1 | MIT | crates.io | all |
| phf | 0.14.0 | MIT | crates.io | linux-x64, linux-arm64 |
| phf_shared | 0.13.1 | MIT | crates.io | all |
| phf_shared | 0.14.0 | MIT | crates.io | linux-x64, linux-arm64 |
| pic-scale | 0.7.15 | BSD-3-Clause OR Apache-2.0 | crates.io | all |
| pico-args | 0.5.0 | MIT | crates.io | all |
| pin-project-lite | 0.2.17 | Apache-2.0 OR MIT | crates.io | all |
| piper | 0.2.5 | MIT OR Apache-2.0 | crates.io | linux-x64, linux-arm64 |
| pkcs8 | 0.11.0 | Apache-2.0 OR MIT | crates.io | all |
| plist | 1.10.3 | MIT | crates.io | mac-arm64, mac-x64 |
| png | 0.17.16 | MIT OR Apache-2.0 | crates.io | all |
| png | 0.18.1 | MIT OR Apache-2.0 | crates.io | all |
| polling | 3.11.0 | Apache-2.0 OR MIT | crates.io | linux-x64, linux-arm64 |
| pollster | 0.4.0 | Apache-2.0/MIT | crates.io | linux-x64, linux-arm64 |
| pollster | 1.0.1 | Apache-2.0/MIT | crates.io | all |
| polycool | 0.4.0 | MIT OR Apache-2.0 | crates.io | all |
| postcard | 1.1.3 | MIT OR Apache-2.0 | crates.io | all |
| potential_utf | 0.1.6 | Unicode-3.0 | crates.io | all |
| powerfmt | 0.2.1 | MIT OR Apache-2.0 | crates.io | all |
| presser | 0.3.1 | MIT OR Apache-2.0 | crates.io | all |
| proc-macro2 | 1.0.107 | MIT OR Apache-2.0 | crates.io | linux-x64, linux-arm64 |
| profiling | 1.0.18 | MIT OR Apache-2.0 | crates.io | all |
| pulseaudio | 0.3.2 | MIT | crates.io | linux-x64, linux-arm64 |
| pxfm | 0.1.30 | BSD-3-Clause OR Apache-2.0 | crates.io | all |
| qoi | 0.4.1 | MIT/Apache-2.0 | crates.io | all |
| quick-error | 2.0.1 | MIT/Apache-2.0 | crates.io | all |
| quick-xml | 0.41.0 | MIT | crates.io | all |
| quick-xml | 0.42.0 | MIT | crates.io | mac-arm64, mac-x64 |
| quote | 1.0.47 | MIT OR Apache-2.0 | crates.io | linux-x64, linux-arm64 |
| rand | 0.10.3 | MIT OR Apache-2.0 | crates.io | all |
| rand_core | 0.10.1 | MIT OR Apache-2.0 | crates.io | all |
| rand_core | 0.9.5 | MIT OR Apache-2.0 | crates.io | all |
| rand_xoshiro | 0.7.0 | MIT OR Apache-2.0 | crates.io | all |
| range-alloc | 0.1.5 | MIT OR Apache-2.0 | crates.io | win |
| raw-window-handle | 0.6.2 | MIT OR Apache-2.0 OR Zlib | crates.io | all |
| raw-window-metal | 1.1.0 | MIT OR Apache-2.0 | crates.io | mac-arm64, mac-x64 |
| rayon | 1.12.0 | MIT OR Apache-2.0 | crates.io | all |
| rayon-core | 1.13.0 | MIT OR Apache-2.0 | crates.io | all |
| read-fonts | 0.39.2 | MIT OR Apache-2.0 | crates.io | all |
| read-fonts | 0.41.0 | MIT OR Apache-2.0 | crates.io | all |
| read-fonts | 0.43.3 | MIT OR Apache-2.0 | crates.io | all |
| read-fonts | 0.44.0 | MIT OR Apache-2.0 | crates.io | all |
| regex | 1.13.1 | MIT OR Apache-2.0 | crates.io | all |
| regex-automata | 0.4.18 | MIT OR Apache-2.0 | crates.io | all |
| regex-syntax | 0.8.11 | MIT OR Apache-2.0 | crates.io | all |
| renderdoc-sys | 1.1.0 | MIT OR Apache-2.0 | crates.io | all |
| resvg | 0.48.1 | Apache-2.0 OR MIT | crates.io | all |
| rfd | 0.17.2 | MIT | crates.io | all |
| rgb | 0.8.53 | MIT | crates.io | all |
| ring | 0.17.14 | Apache-2.0 AND ISC | crates.io | all |
| roxmltree | 0.20.0 | MIT OR Apache-2.0 | crates.io | linux-x64, linux-arm64 |
| roxmltree | 0.21.2 | MIT OR Apache-2.0 | crates.io | all |
| rustc-hash | 1.1.0 | Apache-2.0/MIT | crates.io | all |
| rustc-hash | 2.1.3 | Apache-2.0 OR MIT | crates.io | all |
| rustix | 0.38.44 | Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT | crates.io | linux-x64, linux-arm64 |
| rustix | 1.1.6 | Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT | crates.io | linux-x64, linux-arm64, mac-arm64, mac-x64 |
| rustix-linux-procfs | 0.1.1 | Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT | crates.io | linux-x64, linux-arm64 |
| rustls | 0.23.46 | Apache-2.0 OR ISC OR MIT | crates.io | all |
| rustls-native-certs | 0.8.5 | Apache-2.0 OR ISC OR MIT | crates.io | all |
| rustls-pki-types | 1.15.1 | MIT OR Apache-2.0 | crates.io | all |
| rustls-platform-verifier | 0.7.1 | MIT OR Apache-2.0 | crates.io | all |
| rustls-webpki | 0.103.16 | ISC | crates.io | all |
| rustybuzz | 0.20.1 | MIT | crates.io | all |
| ruzstd | 0.9.1 | MIT | crates.io | all |
| ryu | 1.0.23 | Apache-2.0 OR BSL-1.0 | crates.io | all |
| safe_arch | 0.7.4 | Zlib OR Apache-2.0 OR MIT | crates.io | all |
| same-file | 1.0.6 | Unlicense/MIT | crates.io | all |
| schannel | 0.1.30 | MIT | crates.io | win |
| scoped-tls | 1.0.1 | MIT/Apache-2.0 | crates.io | all |
| scopeguard | 1.2.0 | MIT OR Apache-2.0 | crates.io | all |
| sctk-adwaita | 0.10.1 | MIT | crates.io | linux-x64, linux-arm64 |
| security-framework | 3.7.0 | MIT OR Apache-2.0 | crates.io | mac-arm64, mac-x64 |
| security-framework-sys | 2.17.0 | MIT OR Apache-2.0 | crates.io | mac-arm64, mac-x64 |
| self_cell | 1.3.0 | Apache-2.0 OR GPL-2.0-only | crates.io | all |
| semver | 1.0.28 | MIT OR Apache-2.0 | crates.io | all |
| serde | 1.0.229 | MIT OR Apache-2.0 | crates.io | all |
| serde_core | 1.0.229 | MIT OR Apache-2.0 | crates.io | all |
| serde_json | 1.0.154 | MIT OR Apache-2.0 | crates.io | all |
| serde_spanned | 1.1.2 | MIT OR Apache-2.0 | crates.io | all |
| sha1 | 0.11.0 | MIT OR Apache-2.0 | crates.io | all |
| sha2 | 0.10.9 | MIT OR Apache-2.0 | crates.io | all |
| sha2 | 0.11.3 | MIT OR Apache-2.0 | crates.io | all |
| signal-hook-registry | 1.4.8 | MIT OR Apache-2.0 | crates.io | linux-x64, linux-arm64 |
| signature | 3.0.0 | Apache-2.0 OR MIT | crates.io | all |
| simd-adler32 | 0.3.10 | MIT | crates.io | all |
| simplecss | 0.2.2 | Apache-2.0 OR MIT | crates.io | all |
| siphasher | 1.0.4 | MIT OR Apache-2.0 | crates.io | all |
| skrifa | 0.42.1 | MIT OR Apache-2.0 | crates.io | all |
| skrifa | 0.44.0 | MIT OR Apache-2.0 | crates.io | all |
| skrifa | 0.47.0 | MIT OR Apache-2.0 | crates.io | all |
| slab | 0.4.12 | MIT | crates.io | linux-x64, linux-arm64 |
| slotmap | 1.1.1 | Zlib | crates.io | all |
| smallvec | 1.16.4 | MIT OR Apache-2.0 | crates.io | all |
| smithay-client-toolkit | 0.19.2 | MIT | crates.io | linux-x64, linux-arm64 |
| smithay-client-toolkit | 0.20.0 | MIT | crates.io | linux-x64, linux-arm64 |
| smithay-clipboard | 0.7.3 | MIT | crates.io | linux-x64, linux-arm64 |
| smol_str | 0.2.2 | MIT OR Apache-2.0 | crates.io | all |
| spin | 0.9.9 | MIT | crates.io | all |
| spirv | 0.4.0+sdk-1.4.341.0 | Apache-2.0 | crates.io | all |
| spki | 0.8.1 | Apache-2.0 OR MIT | crates.io | all |
| stable_deref_trait | 1.2.1 | MIT OR Apache-2.0 | crates.io | all |
| static_assertions | 1.1.0 | MIT OR Apache-2.0 | crates.io | all |
| strict-num | 0.1.1 | MIT | crates.io | all |
| string-interner | 0.19.0 | MIT/Apache-2.0 | crates.io | all |
| stringprep | 0.1.5 | MIT/Apache-2.0 | crates.io | all |
| subsetter | 0.2.6 | MIT OR Apache-2.0 | crates.io | all |
| subtle | 2.6.1 | BSD-3-Clause | crates.io | all |
| svgtypes | 0.16.1 | Apache-2.0 OR MIT | crates.io | all |
| syn | 3.0.9 | MIT OR Apache-2.0 | crates.io | linux-x64, linux-arm64 |
| sys-locale | 0.3.2 | MIT OR Apache-2.0 | crates.io | all |
| sysinfo | 0.39.6 | MIT | crates.io | all |
| tar | 0.4.46 | MIT OR Apache-2.0 | crates.io | all |
| target-features | 0.1.6 | MIT OR Apache-2.0 | crates.io | win, linux-x64, mac-x64 |
| tempfile | 3.27.0 | MIT OR Apache-2.0 | crates.io | all |
| termcolor | 1.4.1 | Unlicense OR MIT | crates.io | all |
| thiserror | 1.0.69 | MIT OR Apache-2.0 | crates.io | linux-x64, linux-arm64 |
| thiserror | 2.0.21 | MIT OR Apache-2.0 | crates.io | all |
| tiff | 0.11.3 | MIT | crates.io | all |
| time | 0.3.55 | MIT OR Apache-2.0 | crates.io | all |
| time-core | 0.1.9 | MIT OR Apache-2.0 | crates.io | all |
| tiny-skia | 0.11.4 | BSD-3-Clause | crates.io | linux-x64, linux-arm64 |
| tiny-skia | 0.12.0 | BSD-3-Clause | crates.io | all |
| tiny-skia-path | 0.11.4 | BSD-3-Clause | crates.io | linux-x64, linux-arm64 |
| tiny-skia-path | 0.12.0 | BSD-3-Clause | crates.io | all |
| tinystr | 0.8.5 | Unicode-3.0 | crates.io | all |
| tinyvec | 1.13.3 | Zlib OR Apache-2.0 OR MIT | crates.io | all |
| toml | 1.1.8+spec-1.1.0 | MIT OR Apache-2.0 | crates.io | all |
| toml_datetime | 1.1.2+spec-1.1.0 | MIT OR Apache-2.0 | crates.io | all |
| toml_edit | 0.25.17+spec-1.1.0 | MIT OR Apache-2.0 | crates.io | all |
| toml_parser | 1.1.5+spec-1.1.0 | MIT OR Apache-2.0 | crates.io | all |
| toml_writer | 1.1.3+spec-1.1.0 | MIT OR Apache-2.0 | crates.io | all |
| tracing | 0.1.44 | MIT | crates.io | all |
| tracing-core | 0.1.36 | MIT | crates.io | all |
| tree_magic_mini | 3.2.2 | MIT | crates.io | linux-x64, linux-arm64 |
| ttf-parser | 0.25.1 | MIT OR Apache-2.0 | crates.io | all |
| tungstenite | 0.30.0 | MIT OR Apache-2.0 | crates.io | all |
| type-map | 0.5.1 | MIT/Apache-2.0 | crates.io | all |
| typed-path | 0.13.0 | MIT OR Apache-2.0 | crates.io | all |
| typeid | 1.0.3 | MIT OR Apache-2.0 | crates.io | all |
| typenum | 1.20.1 | MIT OR Apache-2.0 | crates.io | all |
| uds_windows | 1.2.1 | MIT | crates.io | win |
| unicode-bidi | 0.3.18 | MIT OR Apache-2.0 | crates.io | all |
| unicode-bidi-mirroring | 0.4.0 | MIT/Apache-2.0 | crates.io | all |
| unicode-ccc | 0.4.0 | MIT/Apache-2.0 | crates.io | all |
| unicode-general-category | 1.1.0 | Apache-2.0 | crates.io | all |
| unicode-ident | 1.0.27 | (MIT OR Apache-2.0) AND Unicode-3.0 | crates.io | all |
| unicode-normalization | 0.1.26 | (MIT OR Apache-2.0) AND Unicode-3.0 | crates.io | all |
| unicode-properties | 0.1.4 | MIT/Apache-2.0 | crates.io | all |
| unicode-script | 0.5.8 | MIT OR Apache-2.0 | crates.io | all |
| unicode-segmentation | 1.13.3 | MIT OR Apache-2.0 | crates.io | all |
| unicode-vo | 0.1.0 | MIT/Apache-2.0 | crates.io | all |
| unicode-width | 0.2.2 | MIT OR Apache-2.0 | crates.io | all |
| untrusted | 0.9.0 | ISC | crates.io | all |
| ureq | 3.5.0 | MIT OR Apache-2.0 | crates.io | all |
| ureq-proto | 0.6.5 | MIT OR Apache-2.0 | crates.io | all |
| url | 2.5.8 | MIT OR Apache-2.0 | crates.io | all |
| usvg | 0.48.1 | Apache-2.0 OR MIT | crates.io | all |
| utf16_iter | 1.0.5 | Apache-2.0 OR MIT | crates.io | all |
| utf8_iter | 1.0.4 | Apache-2.0 OR MIT | crates.io | all |
| utf8-zero | 0.8.1 | MIT OR Apache-2.0 | crates.io | all |
| utf8parse | 0.2.2 | Apache-2.0 OR MIT | crates.io | all |
| uuid | 1.29.0 | Apache-2.0 OR MIT | crates.io | all |
| vello_common | 0.0.8 | Apache-2.0 OR MIT | https://github.com/storytold/craft-libs@6086036 | all |
| vello_common | 0.0.9 | Apache-2.0 OR MIT | crates.io | all |
| vello_common | 0.2.0 | Apache-2.0 OR MIT | crates.io | all |
| vello_cpu | 0.0.8 | Apache-2.0 OR MIT | https://github.com/storytold/craft-libs@6086036 | all |
| vello_cpu | 0.2.0 | Apache-2.0 OR MIT | crates.io | all |
| verifysign | 1.0.1 | BSD-3-Clause | crates.io | win |
| walkdir | 2.5.0 | Unlicense/MIT | crates.io | all |
| wasmi | 2.0.0 | MIT/Apache-2.0 | crates.io | all |
| wasmi_collections | 2.0.0 | MIT/Apache-2.0 | crates.io | all |
| wasmi_core | 2.0.0 | MIT/Apache-2.0 | crates.io | all |
| wasmi_ir | 2.0.0 | MIT/Apache-2.0 | crates.io | all |
| wasmparser | 0.228.0 | Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT | crates.io | all |
| wayland-backend | 0.3.17 | MIT | crates.io | linux-x64, linux-arm64 |
| wayland-client | 0.31.15 | MIT | crates.io | linux-x64, linux-arm64 |
| wayland-csd-frame | 0.3.0 | MIT | crates.io | linux-x64, linux-arm64 |
| wayland-cursor | 0.31.14 | MIT | crates.io | linux-x64, linux-arm64 |
| wayland-protocols | 0.32.13 | MIT | crates.io | linux-x64, linux-arm64 |
| wayland-protocols-experimental | 20250721.0.1 | MIT | crates.io | linux-x64, linux-arm64 |
| wayland-protocols-misc | 0.3.12 | MIT | crates.io | linux-x64, linux-arm64 |
| wayland-protocols-wlr | 0.3.12 | MIT | crates.io | linux-x64, linux-arm64 |
| wayland-sys | 0.31.11 | MIT | crates.io | linux-x64, linux-arm64, mac-arm64, mac-x64 |
| web-time | 1.1.0 | MIT OR Apache-2.0 | crates.io | all |
| webbrowser | 1.2.5 | MIT OR Apache-2.0 | crates.io | all |
| webpki-root-certs | 1.0.11 | CDLA-Permissive-2.0 | crates.io | all |
| webpki-roots | 1.0.11 | CDLA-Permissive-2.0 | crates.io | all |
| weezl | 0.1.12 | MIT OR Apache-2.0 | crates.io | all |
| wgpu | 30.0.1 | MIT OR Apache-2.0 | crates.io | all |
| wgpu-core | 30.0.1 | MIT OR Apache-2.0 | crates.io | all |
| wgpu-core-deps-apple | 30.0.1 | MIT OR Apache-2.0 | crates.io | mac-arm64, mac-x64 |
| wgpu-core-deps-windows-linux-android | 30.0.1 | MIT OR Apache-2.0 | crates.io | win, linux-x64, linux-arm64 |
| wgpu-hal | 30.0.2 | MIT OR Apache-2.0 | crates.io | all |
| wgpu-naga-bridge | 30.0.1 | MIT OR Apache-2.0 | crates.io | all |
| wgpu-types | 30.0.1 | MIT OR Apache-2.0 | crates.io | all |
| wide | 0.7.33 | Zlib OR Apache-2.0 OR MIT | crates.io | all |
| widestring | 1.2.1 | MIT OR Apache-2.0 | crates.io | win |
| winapi | 0.3.9 | MIT/Apache-2.0 | crates.io | win |
| winapi-util | 0.1.11 | Unlicense OR MIT | crates.io | win |
| windows | 0.62.2 | MIT OR Apache-2.0 | crates.io | win |
| windows_x86_64_msvc | 0.52.6 | MIT OR Apache-2.0 | crates.io | win |
| windows-collections | 0.3.2 | MIT OR Apache-2.0 | crates.io | win |
| windows-core | 0.62.2 | MIT OR Apache-2.0 | crates.io | win |
| windows-future | 0.3.2 | MIT OR Apache-2.0 | crates.io | win |
| windows-link | 0.2.1 | MIT OR Apache-2.0 | crates.io | win |
| windows-numerics | 0.3.1 | MIT OR Apache-2.0 | crates.io | win |
| windows-registry | 0.6.1 | MIT OR Apache-2.0 | crates.io | win |
| windows-result | 0.4.1 | MIT OR Apache-2.0 | crates.io | win |
| windows-strings | 0.5.1 | MIT OR Apache-2.0 | crates.io | win |
| windows-sys | 0.52.0 | MIT OR Apache-2.0 | crates.io | win |
| windows-sys | 0.59.0 | MIT OR Apache-2.0 | crates.io | win |
| windows-sys | 0.61.2 | MIT OR Apache-2.0 | crates.io | win |
| windows-targets | 0.52.6 | MIT OR Apache-2.0 | crates.io | win |
| windows-threading | 0.2.1 | MIT OR Apache-2.0 | crates.io | win |
| winit | 0.30.13 | Apache-2.0 | https://github.com/storytold/winit@3fd7ae6 | all |
| winnow | 1.0.4 | MIT | crates.io | all |
| winreg | 0.55.0 | MIT | crates.io | win |
| winsafe | 0.0.29 | MIT | crates.io | win |
| winx | 0.36.4 | Apache-2.0 WITH LLVM-exception | crates.io | win |
| wl-clipboard-rs | 0.9.4 | MIT OR Apache-2.0 | crates.io | linux-x64, linux-arm64 |
| write-fonts | 0.48.1 | MIT OR Apache-2.0 | crates.io | all |
| write16 | 1.0.0 | Apache-2.0 OR MIT | crates.io | all |
| writeable | 0.6.4 | Unicode-3.0 | crates.io | all |
| wuff | 0.2.10 | MIT | crates.io | all |
| x11-dl | 2.21.0 | MIT | crates.io | linux-x64, linux-arm64 |
| x11rb | 0.13.2 | MIT OR Apache-2.0 | crates.io | linux-x64, linux-arm64 |
| x11rb-protocol | 0.13.2 | MIT OR Apache-2.0 | crates.io | linux-x64, linux-arm64 |
| xcap | 0.9.8 | Apache-2.0 | crates.io | win |
| xcursor | 0.3.11 | MIT | crates.io | linux-x64, linux-arm64 |
| xkbcommon-dl | 0.4.2 | MIT | crates.io | linux-x64, linux-arm64 |
| xkeysym | 0.2.1 | MIT OR Apache-2.0 OR Zlib | crates.io | linux-x64, linux-arm64 |
| xmlwriter | 0.1.0 | MIT | crates.io | all |
| xmp-writer | 0.3.3 | MIT OR Apache-2.0 | crates.io | all |
| xxhash-rust | 0.8.21 | BSL-1.0 | crates.io | all |
| yeslogic-fontconfig-sys | 6.0.1 | MIT | crates.io | linux-x64, linux-arm64 |
| yoke | 0.8.4 | Unicode-3.0 | crates.io | all |
| zbus | 5.19.0 | MIT | crates.io | linux-x64, linux-arm64 |
| zbus_names | 4.3.5 | MIT | crates.io | linux-x64, linux-arm64 |
| zbus_xml | 5.2.1 | MIT | crates.io | linux-x64, linux-arm64 |
| zbus-lockstep | 0.5.2 | MIT | crates.io | linux-x64, linux-arm64 |
| zcheapstr | 1.1.0 | MIT | crates.io | linux-x64, linux-arm64 |
| zerocopy | 0.8.63 | BSD-2-Clause OR Apache-2.0 OR MIT | crates.io | all |
| zerofrom | 0.1.8 | Unicode-3.0 | crates.io | all |
| zeroize | 1.9.1 | Apache-2.0 OR MIT | crates.io | all |
| zerotrie | 0.2.5 | Unicode-3.0 | crates.io | all |
| zerovec | 0.11.9 | Unicode-3.0 | crates.io | all |
| zip | 9.8.2 | MIT | crates.io | all |
| zlib-rs | 0.6.8 | Zlib | crates.io | all |
| zmij | 1.0.23 | MIT | crates.io | all |
| zune-core | 0.5.3 | MIT OR Apache-2.0 OR Zlib | crates.io | all |
| zune-inflate | 0.2.54 | MIT OR Apache-2.0 OR Zlib | crates.io | all |
| zune-jpeg | 0.5.15 | MIT OR Apache-2.0 OR Zlib | crates.io | all |
| zune-jpegxl | 0.5.2 | MIT OR Apache-2.0 OR Zlib | crates.io | all |
| zvariant | 5.15.1 | MIT | crates.io | linux-x64, linux-arm64 |
| zvariant_utils | 4.2.0 | MIT | crates.io | linux-x64, linux-arm64 |
