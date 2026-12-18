# 02 — 뷰어 디코드 플랫폼 조사 (자체 화면 코덱을 어디서 풀어 어떻게 올릴까)

> **설계 전 조사(2026-12-16)다.** 실제로 구현한 모양은 브랜치 `screen-codec` 의 `DOCS/remote-screen-codec-design.md` 가 기준이다 — 이 문서의 계획 · 가설 가운데 구현하면서 바뀐 것이 있다.

작성 2026-12-16. 범위: WebView2(Windows) · WKWebView(macOS) · WebKitGTK(Ubuntu 22.04/24.04).
표기: `[웹]` URL 근거 · `[코드]` file:line · `[저장소 실측]` 저장소 문서에 적힌 실측 · **미확인** = 근거를 못 찾음.
여기 나오는 수치 가운데 근거가 붙지 않은 것은 산술(해상도 × 4바이트 등)뿐이다.

---

## 0. 결론 먼저

**권장안 — "WASM 디코더(같은 Rust 크레이트) + 전용 Worker + 스레드 없음 + WebGL2 영속 화면 텍스처"**

1. 디코더는 인코더와 같은 Rust 크레이트를 `wasm32-unknown-unknown` · `cdylib` · `extern "C"`로 빌드한다(wasm-bindgen 없음). SIMD128 판과 스칼라 판 두 개를 내고 런타임에 `WebAssembly.validate`로 고른다.
2. **전용 Worker 안에서만** 컴파일·실행한다(지금 AVIF 와 같은 방식). 릴리스 CSP 아래에서 WebView2 는 실측으로 통과했지만 WebKit 둘은 미확인이라, 그쪽이 막히면 `script-src`에 `'wasm-unsafe-eval'`을 더한다(Safari 16.0+ · Chrome 97+).
3. **WASM threads(SharedArrayBuffer)는 쓰지 않는다.** WebKitGTK 는 COOP/COEP 로 `crossOriginIsolated`가 참이어도 `SharedArrayBuffer`가 undefined 라는 보고가 있고(기본 꺼짐), COEP 는 앱 전체 창의 iframe · 외부 이미지를 깨뜨린다. 병렬이 필요하면 **Worker 여러 개 + 화면 영역/사전 샤드 분할 + transferable**로 한다.
4. relaxed-simd 는 쓰지 않는다 — Safari/WKWebView 미지원(caniuse 27.2까지 Not supported).
5. 화면은 메인 스레드(또는 OffscreenCanvas Worker)의 **WebGL2 영속 텍스처 하나**에 바뀐 사각형만 `texSubImage2D`로 올리고, **스크롤·창 이동 복사는 GPU 안에서**(FBO blit/핑퐁) 한다 — CPU 화소를 건드리지 않는다. Linux 는 지금처럼 2D 폴백(`putImageData`의 dirty 인자)을 남긴다.
6. 장기 타일 사전은 **WASM 선형 메모리(CPU)에, 부호화된 채로** 둔다. GPU 텍스처 아틀라스로 두지 않는다(컨텍스트 손실 시 전부 사라짐, 텍스처 상한).
7. 화면 속 동영상 구간은 같은 WebGL 장면에 `VideoFrame`을 `texImage2D`로 합성할 수 있다 — 이미 지금 코드가 하는 호출이다. 다만 그 구간의 **호스트 인코더**는 특허 규칙(OS 인코더 · Cisco 바이너리만) 안에 있어야 하므로 자체 변환 코덱(2003년 이전 선행기술)을 WASM 으로 푸는 쪽이 일관된다.

**대안 — "뷰어 net 프로세스(이미 GUI 와 다른 프로세스)에서 네이티브 Rust 디코드 → 바뀐 사각형의 RGBA 를 Channel 로 → WebGL 업로드"**
- 장점: 디코더가 JIT 밖(WebKitGTK JSC 의 wasm SIMD 오컴파일 같은 엔진 결함을 안 탄다), 스레드 자유, 사전 크기 제약 적음.
- 한계: 화면 전체가 바뀌면 1440p 한 장이 14.7MB(2560×1440×4), 60fps 면 885MB/s — 지금 Channel(1KiB 이상은 메시지마다 `ipc.localhost` fetch)로는 근거 있는 처리량 수치가 없고, 비공식 보고로 Windows 10MB ≈ 200ms 가 있다. 전체 화면 변경은 fps 를 크게 깎아야 한다. 또 Rust 가 쌓는 큐가 "터미널을 전부 쥔 GUI 프로세스"를 지나간다(역압 8MiB 규칙에 걸린다).
- 그래서 대안은 "WASM 경로가 특정 웹뷰에서 실측으로 실패할 때"의 대비책이다.

---

## 1. WASM SIMD128 · relaxed-simd · threads 지원

| 기능 | WebView2 (Chromium) | WKWebView (macOS) | WebKitGTK (Ubuntu) |
|---|---|---|---|
| SIMD128 | Chrome/Edge 91+ `[웹]` caniuse.com/wasm-simd. 저장소 실측 런타임은 158.0.4370.33 `[저장소 실측]` DOCS/remote-desktop-design.md:1035 | Safari 16.4+ `[웹]` caniuse.com/wasm-simd. WKWebView 는 OS 의 WebKit 프레임워크를 쓰므로 Safari 판 ↔ macOS 판 대응은 **미확인**(Safari 업데이트가 구 macOS 의 시스템 WebKit 을 갈아 끼우는지 근거 못 찾음) | JSC 에 구현은 있다. 2026-03-19 "[JSC] Use wasm SIMD optimizations in x64 too"(309571@main) `[웹]` bugs.webkit.org/show_bug.cgi?id=310072 → 그 직후 **x86_64 Linux 에서 SIMD 쓰는 argon2 모듈이 조용히 틀린 결과**(충돌 없음) 보고, 2026-05-05 수정(312648@main) `[웹]` bugs.webkit.org/show_bug.cgi?id=314024. 배포 판 반영 여부 **미확인** |
| relaxed-simd | Chrome/Edge 114+ `[웹]` caniuse.com/wf-wasm-simd-relaxed | **미지원**(Safari 27.2 · TP 까지 Not supported) `[웹]` 같은 URL | **미확인**(caniuse 에 GTK 항목 없음, JSC 공통이므로 미지원일 가능성 — 추정) |
| threads/atomics | Chrome 74+ `[웹]` caniuse.com/wasm-threads — SAB 는 cross-origin isolation 필요 | Safari 14.1+ `[웹]` 같은 URL. SAB 는 COOP/COEP 있을 때 다시 켜짐 `[웹]` bugs.webkit.org/show_bug.cgi?id=229559 | **기본 꺼짐.** "I think the feature is disabled by default." · COOP/COEP 를 걸어 `crossOriginIsolated`가 true 여도 `typeof SharedArrayBuffer` 가 "undefined" 라는 보고 · 상태 NEW(미해결) · 우회는 환경변수 `JSC_useSharedArrayBuffer=true` `[웹]` bugs.webkit.org/show_bug.cgi?id=269208 |

Ubuntu 버전 축: Ubuntu 22.04 도 보안 업데이트로 WebKitGTK 최신 안정판을 받는다 — jammy 에 2.48.7(2025-10), 2.50.4(2026-01-13) `[웹]` lists.ubuntu.com/archives/jammy-changes/2026-January/043532.html. 저장소의 Ubuntu 24.04.5 VM 은 WebKitGTK 2.52 `[저장소 실측]` DOCS/remote-desktop-design.md:1221. 즉 22.04 와 24.04 의 차이는 "판 번호"보다 "업데이트를 깔았는가"다. 업데이트를 안 한 머신의 판은 미확인.

**설계 함의**
- SIMD128 은 Safari 16.4 / Chrome 91 바닥이라 넓게 쓸 수 있지만, **스칼라 폴백은 필수**(구 macOS WKWebView 판 미확인 · JSC x86_64 SIMD 경로가 2026 년에 바뀌고 오컴파일 이력).
- 오컴파일은 "충돌 없이 틀린 화소"로 나타난다 → 디코더 출력에 **영역 해시(호스트가 보낸 값과 대조)** 를 두면 SIMD 판을 끄고 스칼라로 내려가는 자가 진단이 된다. 이 코덱은 어차피 사전 해시를 쓰므로(가설 ②) 비용이 거의 없다.
- relaxed-simd 는 WKWebView 미지원이라 넣으면 판이 셋으로 갈라진다. 이득 대비 YAGNI.
- threads 는 Linux 에서 사실상 불가 → 설계 바닥에서 빼야 한다.

## 2. Tauri v2 의 COOP/COEP 헤더

- `app.security.headers`(Tauri 2.1.0+)에 `Cross-Origin-Opener-Policy` · `Cross-Origin-Embedder-Policy` · `Cross-Origin-Resource-Policy`를 넣을 수 있다. 허용 목록 안에 있다. "A header defined in the configuration gets sent along the responses to the webview" · "This doesn't include IPC messages and error responses" · dev 서버에는 못 넣는다("it can only inject headers to the final build output") `[웹]` v2.tauri.app/security/http-headers/
- 이 저장소의 Tauri 는 2.11.2(`CLAUDE.md`가 인용한 `tauri-2.11.2/...` 경로) — 설정 자체는 가능.

**부작용(이 앱 기준)**
- 헤더는 **앱 전체 자산 응답**에 붙는다(창별 설정 근거 못 찾음 — **미확인**). 메인 창이 함께 isolated 가 된다.
- COEP `require-corp`는 CORP/CORS 없는 교차 출처 하위 자원을 막는다. 지금 CSP 가 열어 둔 것: `img-src ... https:`, `frame-src http://localhost:* http://127.0.0.1:*`, `media-src http://localhost:*` `[코드]` src-tauri/tauri.conf.json:15 — 인앱 브라우저의 localhost iframe(`src/components/workspace/BrowserPane.tsx`), 프리뷰 서버 영상, 외부 https 이미지가 깨질 수 있다(각 서버가 CORP 를 안 보내면). `credentialless` 의 WebKit 지원은 **미확인**.
- dev 창은 vite 가 따로 헤더를 줘야 하고, dev/prod 차이가 또 생긴다(AVIF 사고와 같은 유형 — DOCS/remote-desktop-design.md:2106).
- 얻는 것(SAB)이 WebKitGTK 에서 안 생긴다(§1) → **권장: 헤더를 넣지 않는다.**
- 참고: Windows 의 출처는 `http://tauri.localhost` `[코드]` tests/e2e/suites/72-avif-convert.mjs:95. `*.localhost`는 Chromium 에서 신뢰 출처지만, macOS `tauri://localhost` 커스텀 스킴이 secure context/isolated 가 되는지는 **미확인**.

## 3. CSP 에서 WASM 쓰기

- 지금 CSP 의 `script-src 'self' blob:` 에는 `'wasm-unsafe-eval'`이 없다 `[코드]` src-tauri/tauri.conf.json:15. 그래서 메인 스레드 `WebAssembly.compile`은 릴리스에서 거절된다 — 저장소가 양성 대조로 단언한다 `[코드]` tests/e2e/suites/72-avif-convert.mjs:246-257.
- 저장소 방식: **같은 출처 파일로 만든 모듈 Worker**(`new Worker(new URL("./avif-encode.worker.ts", import.meta.url), { type: "module" })`)는 문서 CSP 를 물려받지 않아 WASM 컴파일이 된다. `?worker&inline`/`blob:` Worker 는 물려받아 막힌다 `[코드]` src/lib/avif-worker-client.ts:37-41, src/lib/avif-encode.worker.ts:4-6. **WebView2 prod 창에서만 실측**(e2e 72 prod 블록, CDP 기반 — Windows). 원격 뷰어 창에서도 "WASM 컴파일은 CSP 가 거절" 양성 대조 `[저장소 실측]` DOCS/remote-desktop-design.md:2098-2100.
- WKWebView · WebKitGTK 에서 Worker 가 자기 응답 CSP 를 쓰는지(그리고 Tauri 가 JS 응답에 CSP 를 붙이는지)는 **미확인** — 저장소에도 그쪽 실측 없음(묶음 ②③ 미측정 `[저장소 실측]` DOCS/remote-desktop-design.md:2611).
- 확실한 대비책: `script-src`에 `'wasm-unsafe-eval'` 추가. 지원: Chrome/Edge 97+, Safari 16.0+ `[웹]` caniuse.com/mdn-http_headers_content-security-policy_script-src_wasm-unsafe-eval. 의미는 WASM 컴파일만 허용(문자열 `eval` 은 그대로 막힘). 단 CSP 가 앱 전역이라 모든 창에 적용된다. WebKitGTK 에서의 지원 판은 **미확인**(JSC 공통이므로 같을 것으로 추정).
- 권장: Worker 방식 유지 + WKWebView/WebKitGTK prod 번들에서 먼저 실측, 막히면 `'wasm-unsafe-eval'`.

## 4. 화면 올리기

| 수단 | WebView2 | WKWebView | WebKitGTK | 메모 |
|---|---|---|---|---|
| WebGL2 `texSubImage2D` | 지금 쓰는 경로(Lanczos 화가) `[코드]` src/lib/remote-video-decoder.ts:509-608 | 같은 화가를 맥에도 씀 `[코드]` 같은 곳 :501 | **저장소에서 WebGL2 미측정, 2D 로 그린다** `[코드]` :501 | |
| OffscreenCanvas(Worker) | Chrome 69+ / Edge 79+ `[웹]` caniuse.com/offscreencanvas, 존재는 prod 창 실측 `[저장소 실측]` DOCS/remote-desktop-design.md:1084 | Safari 16.2–16.6 부분, 17.0 전체 `[웹]` caniuse.com/offscreencanvas | 2.45.3(→2.46)에서 기본 켜짐 · 가속 지원 `[웹]` webkitgtk.org/releases/webkitgtk-2.45.3.tar.xz.news | Worker 안 WebGL 지원 범위는 **미확인** |
| WebGPU | Chrome/Edge 113+ `[웹]` caniuse.com/webgpu | Safari 26.0+ 부분 지원 `[웹]` 같은 URL(→ macOS 판 제약) | **근거 없음/미확인** | 바닥으로 못 씀 |
| 2D `putImageData(img, dx, dy, dirtyX, dirtyY, w, h)` | 됨 | 됨 | 됨 | 폴백. 맥에서는 2D `drawImage(VideoFrame)`가 4K 60fps 에서 GPU 프로세스 CPU 112% · 34~94ms 밀림 `[저장소 실측]` src/lib/remote-video-decoder.ts:502-504 — putImageData 의 같은 성질은 미확인 |

**부분 갱신 비용 자료**: 4K 부분 `texSubImage2D` 벤치는 **찾지 못했다**. 오래된 단일 자료: 2016 Firefox 1080p texSubImage2D 업로드 ≈ 16.8ms, 같은 시기 Chrome Canary ≈ 44.9ms `[웹]` Mozilla Bugzilla 의 2016 년 보고(검색 결과 요약에서 본 값 — 정확한 버그 번호는 미확인, 후보 bugzilla.mozilla.org/show_bug.cgi?id=1322691 · 1311642. 현재 판과 무관). 초기화 안 된 텍스처에 부분 업로드하면 브라우저가 먼저 지운다(느림 경고) → 처음에 `texImage2D`/`texStorage2D`로 전체 할당. → **실측 항목.**

산술(근거 = 곱셈): 1440p RGBA 14.7MB, 4K 33.2MB. 텍스트 화면의 전형적 dirty 영역 크기는 미확인이므로 "몇 MB/프레임"은 실측으로 정한다.

**설계 결정**
- 화면 = 영속 `RGBA8` 텍스처 1장(4K 33MB GPU). 갱신 명령 3종: ① 사각형 복사(스크롤/이동 — GPU 안 `blitFramebuffer`, 같은 텍스처 겹침 금지라 임시 텍스처 핑퐁) ② 디코드한 사각형 업로드(`texSubImage2D`, WASM 메모리에서 `Uint8Array` 뷰로 바로 — 복사 1회) ③ 동영상 구간 `VideoFrame` 업로드.
- 그다음 지금 Lanczos 패스로 장치 화소에 재표본 — 기존 화가 재사용.
- `preserveDrawingBuffer`는 이미 켜져 있다(:510 주석). WebGL 컨텍스트 손실(`webglcontextlost`) 시 화면 텍스처는 사라지므로 **CPU 쪽 화면 사본(또는 키 상태 재요청)** 이 필요 — 가설 ⑤의 "뷰어 상태 → 최신 상태" 동기화가 "뷰어 상태 = 빈 화면"으로 리셋하면 된다.

## 5. 메모리 상한

- **WASM 선형 메모리**: wasm32 최대 65,536 페이지 = 4GiB `[웹]` chromium.googlesource.com/v8/v8/+/master/src/wasm/wasm-limits.h. Chrome 은 M83 부터 4GB `[웹]` v8.dev/blog/4gb-wasm-memory — 2GB 넘는 주소를 부호 있는 정수로 다루면 깨진다(같은 글). JSC(WKWebView/WebKitGTK)의 실제 할당 가능 최대는 **미확인**(4GB 초과 미지원이라는 버그만 확인 `[웹]` bugs.webkit.org/show_bug.cgi?id=269937).
- **WKWebView WebContent 프로세스**: macOS 고정 상한의 공식 문서는 못 찾았다. 버그에 보이는 값: 테스트 러너의 kill 문턱 4096MB · 16384MB, 2017 제안의 압력 단계 1GB/2GB/4GB, macOS 전경 상한을 r272046 에서 없앴다가 되살리려는 논의 `[웹]` WebKit Bugzilla 검색 결과 요약(후보 bugs.webkit.org/show_bug.cgi?id=221104 · 221530 · 170515 · 173674 — 어느 값이 어느 버그인지 1:1 확인은 미완). 현재 값 **미확인**.
- **WebKitGTK**: 상한 자료 **미확인**.
- **WebGL 텍스처**: 최대 크기는 `MAX_TEXTURE_SIZE`로 런타임 조회(GPU 의존 — 수치 미확인). 4K 화면 1장은 산술상 33MB 로 문제없다.
- 저장소 실측 참고: 맥 4K 2D 경로에서 GPU 프로세스 3.2GB `[저장소 실측]` src/lib/remote-video-decoder.ts:503.

**설계 결정**: "수백 MB 사전"은 WASM 메모리에 **부호화된 채로**(원 화소의 몇 분의 일) 저장하고, 상한을 **양쪽이 합의한 값**(뷰어가 `Hello`에 선언 — 지금 해상도 상한과 같은 방식 DOCS/remote-desktop-design.md:121)으로 둔다. 기본값은 실측 전까지 256MiB 같은 보수적 값으로 시작하고 WKWebView/WebKitGTK 실측 뒤 올린다(값은 가정). 사전 축출(LRU)은 양쪽이 같은 결정적 규칙으로 해야 어긋나지 않는다(호스트가 축출을 명시적으로 알리는 쪽이 안전).

## 6. 네이티브 디코드 후 화소 넘기기

- **Tauri Channel 경로**: 1,024바이트 이상 Raw 는 메시지마다 상한 없는 큐에 넣고 `webview.eval`로 `ipc.localhost` fetch 를 시킨다(1KiB 미만은 직접 eval) `[저장소 실측]` DOCS/remote-desktop-design.md:1092-1094(tauri-2.11.2 `src/ipc/channel.rs`). 실측된 것은 60fps × 20KB/100KB 의 지연 지터 p95 1.69/2.01ms · 유실 0 `[저장소 실측]` DOCS/remote-desktop-design.md:2612 — 즉 **6MB/s 수준에서 문제없음**만 안다. 처리량 상한은 **미측정**.
- 외부 자료: 공식 MB/s 벤치 없음. 비공식 "10MB 바이너리 IPC: macOS ~5ms, Windows ~200ms" `[웹]` github.com/tauri-apps/tauri/discussions/5690(검색 결과 인용, 비과학적이라고 본인이 밝힘). raw 64KiB 0.375ms vs JSON 5.063ms(제3자 tauri-conduit) `[웹]` docs.rs/crate/tauri-plugin-conduit/2.1.1.
- 필요량(산술): 전체 화면 변경 1440p 60fps = 885MB/s, 4K = 1.99GB/s. Windows 비공식 값(≈50MB/s)과 비교하면 한 자릿수~두 자릿수 차이 → **전체 화면 갱신을 네이티브 화소로 넘기는 설계는 성립하지 않는다**(dirty 가 작을 때만).
- **WebView2 SharedBuffer**: `CreateSharedBuffer` + `PostSharedBufferToScript`로 OS 공유 메모리를 스크립트의 ArrayBuffer 로 노출, 읽기 전용 가능, 런타임 1.0.1661.34 부터 안정 `[웹]` learn.microsoft.com/en-us/microsoft-edge/webview2/reference/win32/icorewebview2sharedbuffer. 처리량 공개 수치 없음. **Windows 전용**이고 WKWebView/WebKitGTK 에 같은 것이 없다(근거 못 찾음) → 세 OS 원칙에 안 맞는다. wry/Tauri 가 감싸 주지 않아 `with_webview` 플랫폼 핸들로 직접 COM 호출이 필요(추정).
- 결론: 네이티브 디코드는 대안으로만.

## 7. Rust → wasm32 빌드

- wasm-bindgen 필수 아님 — "not all uses of wasm32-unknown-unknown are using JavaScript" `[웹]` doc.rust-lang.org/stable/rustc/platform-support/wasm32-unknown-unknown.html. `crate-type = ["cdylib"]`, `#[no_mangle] pub extern "C" fn decode(ptr, len) -> ...`, JS 에서 `WebAssembly.instantiate(bytes, {})` 후 `exports.memory.buffer` 로 읽는다.
- 기본 켜진 제안: multivalue · mutable-globals · reference-types · sign-ext, 1.87+ 에서 nontrapping-fptoint · bulk-memory (같은 URL). `simd128`은 `-Ctarget-feature=+simd128`. relaxed-simd intrinsic 은 Rust 1.82.0 에서 안정 `[웹]` doc.rust-lang.org/stable/core/arch/wasm32/fn.i8x16_relaxed_swizzle.html.
- 문서는 런타임 기능 감지를 다루지 않고 `#[cfg(target_feature = "simd128")]` 조건 컴파일을 권한다(같은 URL). → **두 판(SIMD/스칼라)을 빌드해 JS 가 고른다.** std 를 다시 빌드할 필요는 없다(std 는 SIMD 없이 빌드돼 있어도 우리 코드만 SIMD 면 된다 — 추정, 실측 필요).
- `panic = "abort"`(트랩 → Worker 에서 잡아 Worker 재생성), 할당자는 std 기본(dlmalloc — 추정).
- 같은 크레이트 공유: 코덱 코어를 `no_std + alloc` 친화로 두고, 호스트는 네이티브, 뷰어는 wasm. 플랫폼 코드(캡쳐 등)는 다른 크레이트.
- **Vite**: Worker 는 지금 방식 그대로. `.wasm`은 `new URL("./x.wasm", import.meta.url)` 로 자산화해 Worker 에서 `fetch` → `WebAssembly.compile`(또는 `?url` import). Tauri 자산 프로토콜이 `.wasm`에 `application/wasm`을 주는지는 **미확인** → `compileStreaming` 대신 `arrayBuffer()` + `compile`이면 MIME 무관.
- **CI · 산출물 검증**: 가장 단순한 쪽은 "커밋하지 않고 `npm run build`(beforeBuildCommand)와 dev 시작 스크립트에서 `cargo build --target wasm32-unknown-unknown`"이다. CI 세 OS 에 `rustup target add wasm32-unknown-unknown` 한 줄. 커밋하는 경우엔 CI 가 다시 빌드해 해시를 비교해야 하는데 Rust wasm 빌드의 바이트 재현성(경로 · 툴체인)은 **미확인** → 커밋하지 않는 쪽 권장. 회귀는 `cargo test`(네이티브)로 코덱 왕복을 보고, prod e2e 에 "Worker 에서 wasm 디코드 → 캔버스 화소" 단언을 훅 없이 둔다(72 스위트가 본보기, CLAUDE.md 「검증」).
- 라이선스: Rust 툴체인 · std 는 MIT/Apache-2.0. 새 npm/Cargo 의존성 없음.

## 8. 보안 성질

- **WASM**: 선형 메모리 경계 검사, 임포트로 준 것 외 시스템 접근 없음. 잘못된 입력은 디코더 자기 상태만 망가뜨린다. 남는 위험은 **엔진(JIT) 결함** — 2026 년 JSC x86_64 SIMD 오컴파일이 실례(§1). 렌더러 샌드박스: WebView2 · WKWebView 는 별도 샌드박스 프로세스, **WebKitGTK 는 GTK3 API 에서 샌드박스 기본 꺼짐**이라 렌더러 장악 = 사용자 권한 `[저장소 실측]` DOCS/remote-desktop-design.md:1199-1200, 2278.
- **네이티브 Rust(대안)**: `unsafe` 없이 쓰면 메모리 안전 — 최악이 panic/무한 루프/과할당(DoS). 그러나 JIT 도 샌드박스도 없으므로 `unsafe`(SIMD intrinsic 은 `unsafe`가 흔하다) 한 줄의 결함이 곧 프로세스 장악이다. 뷰어 net 은 GUI 와 다른 프로세스라 GUI 를 바로 쥐지는 않는다.
- 공통 규칙: 해상도 · 사전 크기 · 사각형 수 · 한 메시지의 출력 바이트를 **뷰어가 선언한 상한으로 디코드 전에 검사**(지금 SPS 검사와 같은 원칙 — DOCS/remote-desktop-design.md:121). 결정적 디코드라 네이티브로 퍼징(cargo-fuzz)한 같은 코드가 wasm 에서도 돈다 — 이게 같은 크레이트의 큰 이점.
- WebCodecs 대비: 지금은 깨진 비트스트림 2,000건 중 92%가 "오류 없이 깨진 그림" `[저장소 실측]` DOCS/remote-desktop-design.md:2609 — 자체 코덱은 해시 검증으로 이 "조용한 오염"을 잡을 수 있다.

## 9. WebCodecs 혼합 합성

- 기술적으로 가능: 지금 화가가 이미 `gl.texImage2D(..., frame)`로 `VideoFrame`을 텍스처에 올린다 `[코드]` src/lib/remote-video-decoder.ts:608. 같은 WebGL 장면에서 동영상 구간만 그 텍스처를 그리고 나머지는 타일 화면 텍스처를 쓰면 된다(scissor/viewport 또는 셰이더 마스크).
- 제약: `VideoFrame`은 그린 즉시 `close()` — 하드웨어 디코드는 안 닫은 18장에서 조용히 멈춤 `[저장소 실측]` src/lib/remote-video-decoder.ts:8, 디코더 오류 뒤엔 새 디코더 + 새 run `[저장소 실측]` :6-7. 두 스트림의 동기(타임스탬프 정렬)는 새로 짜야 한다.
- WebKitGTK 의 WebCodecs H.264 는 GStreamer 플러그인에 좌우(기본 설치엔 디코더 0개 → `gstreamer1.0-libav` 필요) `[저장소 실측]` DOCS/remote-desktop-design.md:1221 — 혼합 경로는 Linux 에서 설치 조건이 따라온다.
- 특허: 뷰어 쪽 WebCodecs 디코드는 웹뷰가 제공한다. **호스트 인코더**는 CLAUDE.md 「라이선스」의 OS 인코더 · Cisco 바이너리 규칙 안에서만 가능. 사용자가 "H.264 쳐다볼 필요 없게"를 요구했으므로, 동영상 구간도 자체 변환 코덱(WASM)으로 풀고 WebCodecs 혼합은 **선택적 가속 경로**로만 남기는 것이 요구와 맞는다(판단).
- JPEG baseline(1992) 같은 오래된 형식은 `createImageBitmap(Blob)`로 웹뷰가 풀 수 있다(별도 근거 미수집, 일반 지원 — 미확인 처리).

---

## 10. 실측 항목 (우선순위)

1. **WKWebView · WebKitGTK prod 창에서 모듈 Worker 의 WASM 컴파일이 CSP 를 통과하는가**(안 되면 `'wasm-unsafe-eval'`). AVIF e2e 72 의 Worker 단언을 두 OS 에서.
2. **SIMD128 존재 · 정확성**: 세 웹뷰 × (macOS 지원 최저판, Ubuntu 22.04 · 24.04 업데이트 전/후)에서 `WebAssembly.validate(simd)` + 스칼라 판과 출력 바이트 비교(JSC x86_64 오컴파일 탐지).
3. **WASM 디코드 처리량**: 1440p/4K 의 "전체 변경 · 스크롤 · 글자 몇 줄" 세 장면, 스칼라 vs SIMD, 저사양(내장 GPU · 2코어) 포함.
4. **`texSubImage2D` 부분 업로드 비용**: 1440p/4K, dirty 1% · 10% · 100%, WebView2 / WKWebView / WebKitGTK(WebGL2 가 되는지부터). 2D `putImageData(dirty)`와 비교.
5. **GPU 안 사각형 복사(blitFramebuffer 핑퐁) 비용**: 4K 전체 스크롤 1회.
6. **WASM 메모리 실제 상한**: 각 웹뷰에서 `memory.grow`가 몇 GB 까지 되는지 + 그때 프로세스 RSS · 강제 종료 여부(특히 WKWebView WebContent).
7. **Worker N 개 병렬**(SAB 없이 transferable): 2·4 Worker 의 확장성과 메인 스레드 업로드 병목.
8. **OffscreenCanvas + WebGL2 in Worker**: Safari 17+/WebKitGTK 2.46+ 에서 되면 Channel 수신(메인) → Worker 디코드 → Worker 내 업로드로 메인 스레드를 비울 수 있다.
9. (대안용) **Channel 처리량**: 1MB · 4MB · 15MB 메시지를 연속으로 보낼 때 세 OS 의 MB/s 와 로컬 터미널 `[term-perf]` 영향.
10. **WebGL 컨텍스트 손실 복구**: 강제 손실 후 화면 상태 재동기화 시간.

## 11. 위험

- WebKitGTK 가 가장 약하다: SAB 없음 · WebGL2 미측정 · 샌드박스 꺼짐 · JSC SIMD 경로 변동. 설계 바닥은 "스칼라 WASM + 2D putImageData + 단일 Worker"여야 한다.
- 구 macOS 의 WKWebView 판이 SIMD128 을 갖는지 미확인 → 스칼라 폴백 필요.
- CSP · COOP/COEP 는 앱 전역 설정이라 뷰어 하나 때문에 메인 창 동작이 바뀔 수 있다 → 헤더는 넣지 않고, CSP 변경은 `'wasm-unsafe-eval'` 하나로 최소화.
- 사전 크기와 WKWebView 메모리 상한이 미확인 — 사전 크기는 뷰어가 선언하는 협상값이어야 한다.
- dev 창은 CSP 가 없어 이 모든 것이 dev 에서 초록으로 보인다(AVIF 사고) → prod 모드 단언 필수.
