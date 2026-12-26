# Filmvisor — 출처 기록

Filmvisor 는 오픈소스 FilmCraft 의 **데스크톱 앱(`apps/filmcraft`)** 을 고쳐 빌드한 것이다. 실행 파일 `filmvisor[.exe]` 로 Gitpervisor
설치 파일에 함께 실린다(Tauri externalBin, `src-tauri/binaries/filmvisor-<타깃 트리플>[.exe]`). Gitpervisor 는 그것을
`FILMCRAFT_DATA_DIR=<Gitpervisor 데이터>/filmvisor` 와 함께, 인자 없이 또는 `-- <파일>` 로 띄운다(`src-tauri/src/commands/filmvisor.rs`).
사용자가 받은 FFmpeg 를 찾았으면 그 절대 경로도 `FILMVISOR_FFMPEG` 로 넘긴다(0009 — FFmpeg 는 싣지도 받아 주지도 않는다).

빌드는 `build.mjs` 가 재현하고(공용 부분은 `../native-editor-build.mjs`), 라이선스 검토는 `LICENSES.md`, 설치본에 싣는 고지 전문은
`FILMVISOR-NOTICES.txt`(build.mjs 가 만든다)에 있다.

- 라이선스 선택: FilmCraft 는 `MIT OR Apache-2.0` 이고 우리는 **MIT** 를 고른다. 업스트림 `LICENSE-MIT` · `LICENSE-APACHE` · `NOTICE` ·
  `ATTRIBUTION.md` 는 원문 그대로 고지 파일에 싣는다.
- 이름 · 로고는 오픈소스가 아니다(업스트림 `docs/brand/LICENSE-brand.txt`). 정보 창에 "Based on FilmCraft" 라고 글로만 적는다.

## 업스트림 저장소와 고정 커밋

| 저장소 | 커밋 | 쓰는 방식 |
|---|---|---|
| https://github.com/storytold/filmcraft | `c4e987c11c3b06e9f2d337421b6697ce7bb081d0` (v0.21.1) | 소스를 받아 `patches/` 를 차례로 건 뒤 `-p filmcraft` 만 빌드한다 |
| https://github.com/storytold/craft-libs | `52b9746cbc2f5e2952f63bedda247643cd0614fa` | cargo git 의존성. 고치지 않는다. 0006 이 `crates/aaf` 를 `vendor/craft-aaf` 로, `crates/video` 의 머리 파서를 `crates/stream-headers` 로, 0013 이 `crates/audio` 의 AC-3 디코더를 `vendor/ac3` 로 옮겨 온다. 0015 는 `crates/theme` 의 사본을 `vendor/craft-theme` 에 두고 `[patch]` 로 바꿔 끼운다 |
| https://github.com/storytold/egui | `327a96f97134fe6b677b902a02534d4583043c4c` | cargo git 의존성(egui 포크). 고치지 않는다 |
| https://github.com/storytold/winit | `60d49bec0ab21a0f085dd0f89587771d42fdeda4` | 〃 |
| https://github.com/storytold/cpal | `46a1628163deed5c3304e042897cf061df6e6ab1` | 〃 (소리 출력) |
| https://github.com/storytold/craft-ai-integrations | `d94a3593adcff504eaaad9e5aee4c84fd2f07a72` | 〃 (`craft-ai-agents` 하나. 0004 가 부르는 길을 끊었다) |
| https://github.com/storytold/craft-fonts | — | **쓰지 않는다**(`CRAFT_FONTS_DIR` 을 지운다). 화면 문구와 제목 · 자막(0051)의 한글 · 한자 · 가나는 시스템 글꼴로 그린다 |

## 패치

`patches/*.patch` 를 번호순으로 `git apply` 한다. 무엇을 왜 고쳤는지는 각 패치 머리에 영어로 적었고, 고친 파일 목록은 고지 파일 앞쪽에 있다.
여러 까닭으로 고친 파일은 대개 가장 앞 번호의 패치에 통째로 들어 있다.

| 패치 | 내용 |
|---|---|
| 0001 | 업스트림 표장 · Discord · 웹사이트 링크 제거 |
| 0002 | 화면에 보이는 이름을 Filmvisor 로. 소스 문장과 번역 카탈로그의 열쇠를 같이 바꿨다(한쪽만 바뀌면 그 문장만 영어로 나온다) |
| 0003 | 올빼미 아이콘 대신 새로 그린 재생 단추 도형 |
| 0004 | 업데이터 · 에이전트 서버 끄기, 앱 id · 테마 폴더 분리 |
| 0005 | 데이터 폴더 하나당 프로세스 하나. 두 번째 실행은 파일을 떠 있는 창에 넘기고, 넘기지 못하면 알리고 끝난다(같은 프로젝트가 두 창에 열려 저장이 덮이는 것을 막는다) |
| 0006 | H.264 · HEVC · VP8/9 · AV1 · AAC 를 OS 와 그래픽 드라이버 것으로만. ProRes · DNx · APV · MPEG-1/2 비디오(디코드는 0011 이 되살렸다) · MPEG-TS/PS · AC-3(디코드는 0013 이 되살렸다) · E-AC-3 · Opus 구현 제거. 중간 파일과 기본 출력은 Motion JPEG + PCM(중간 파일은 0016 · 0017 뒤로 8비트 불투명일 때만) |
| 0007 | 카메라 RAW · OpenEXR · AVIF · HEIF · JPEG XL 제거(HEIC · AVIF · RAW 는 0014 가 운영체제 디코더로 연다. OpenEXR 의 무손실 압축 읽기는 0018 이 되살렸다) |
| 0008 | 다른 제품 이름을 단 기능 · 패널 · 단축키 세트의 이름, 새 문구의 한국어, JetBrains Mono · Noto Serif 글꼴 제거 |
| 0009 | 이 빌드가 못 읽는 파일을 사용자의 FFmpeg 로 미디어 캐시에 바꿔 놓고 읽는다(`crates/engine/src/ffmpeg_bridge.rs`). 인자는 배열로만, `file` 프로토콜과 허용한 형식만, 결과는 열어 본 뒤 이름을 바꾼다 |
| 0010 | "무압축 10비트 4:2:2(v210)" 내보내기를 이름대로 10비트로. 업스트림의 실수 화소 렌더 길을 v210 에 이었다(업스트림도 8비트 렌더를 10비트 칸에 담았다) |
| 0011 | MPEG-1/2 영상의 디코드만 되살린다(craft-video `mpeg2-decode`). `.m2v` · `.m1v` · `.mpv` 기본 스트림(`crates/codecs/src/mpeg2_es.rs`, 새로 씀)과 MOV · MP4 · MKV 속 MPEG-1/2(XDCAM · IMX · HDV 포함)가 FFmpeg 없이 열린다. 인코더 · MPEG-TS/PS 분리는 계속 뺀다. 가운데서 잘린 녹화의 맨 앞은 처음으로 풀 수 있는 그림으로 채운다(`crates/codecs/src/gop.rs`, 모든 코덱 공통) |
| 0012 | MXF 속 MPEG-2(XDCAM · IMX)와 H.264 8비트 4:2:0 의 그림을 되살린다. MPEG-2 는 0011 의 디코더, H.264 는 OS 디코더로 푼다. MPEG-2 열린 GOP 의 I 그림에서도 건너뛰기를 시작한다(업스트림은 맨 앞부터). ProRes · DNx · CinemaDNG 와 OS 가 받지 않는 H.264 는 이름을 대며 거절하고 0009 의 다리로 보낸다. 예전 변환 사본이 직접 풀리는 그림을 가리지 않게 한다 |
| 0013 | AC-3 소리의 디코드만 되살린다. craft-libs 디코더의 사본 `vendor/ac3`(`filmvisor-ac3`, E-AC-3 갈래 · 프로그램 조립기 · 인코더는 뺐다)가 `.ac3` 파일과 MKV · MP4 · MOV 속 트랙을 푼다. bsid 8 을 넘는 것(반 · 1/4 표본율 AC-3, E-AC-3)은 이름을 대며 거절하고 0009 의 다리로 보낸다. craft-audio 의 `ac3-decode` 는 계속 끈다 |
| 0014 | HEIC · AVIF · 카메라 RAW 사진과 CinemaDNG 폴더를 운영체제의 디코더로 연다(`vendor/os-still` 사본, 디코더는 싣지 않는다). 사진은 FFmpeg 다리로 보내지 않는다. 창에서 가져오는 사진은 취소할 수 있는 작업이 먼저 푼다 |
| 0015 | 내장 색 테마 Adwaita · Breeze 를 뺀다(`vendor/craft-theme` 사본과 `[patch]`). 둘을 골라 둔 설정은 앱 기본 테마로 열린다 |
| 0016 | 10비트 또는 투명 소스의 렌더 미리보기 · 프록시 · 변환본을 자체 형식(`crates/intermediate`, 새로 씀, MOV 의 `fvi1`)으로 만든다. 내보내기 목록에는 없다 |
| 0017 | 자체 중간 형식에 투명을 잇고, 8비트를 넘거나 투명이 있는 원본은 FFmpeg 가 파이프로 보낸 원시 그림을 자체 형식 MOV 사본으로 만든다(`crates/export/src/raw_movie.rs`, `crates/engine/src/ffmpeg_bridge.rs`) |
| 0018 | 무압축 · RLE · ZIPS · ZIP 으로 저장한 OpenEXR 그림 · 시퀀스를 읽는다(`vendor/exr` 사본 `filmvisor-exr`, 읽기만). 다른 압축은 이름을 대며 거절하고, EXR 내보내기는 없다. 블록 위치 표에 빈 칸(0)이 있는 파일은 블록을 차례로 읽어 표를 다시 만든다(블록이 실제로 빠진 파일은 끊긴 파일로 거절한다) |
| 0019 | 실제 녹화 · 방송 파일로 드러난 다리의 결함을 고친다. 알리기만 하고 데이터가 없거나 FFmpeg 가 못 푸는 소리 트랙은 빼고 변환하고(하나라도 있으면 변환 전체가 실패했다), QuickTime 속 DNxHD · DNxHR 의 전체 범위 표시(Avid `ACLR`)를 따르며, 실패 까닭에서 캐시 경로와 뜻 없는 꼬리 줄을 걷는다. `.tp` · `.trp` 도 받는다 |
| 0020 | 못 여는 파일의 안내에서 앞에 붙던 전체 경로(까닭이 파일 이름으로 시작할 때)와 `media: unsupported media:` · `media: decode error:` 를 화면에서 걷고(엔진의 오류 글은 그대로), 지원하지 않는 형식의 거절 문구를 한국어로 보인다 |
| 0021 | 0019 의 소리 트랙 고르기를 보탠다. 20초 뒤에야 시작하는 소리 트랙이 "데이터 없음"으로 빠지던 것을 막고(시각이 아니라 앞 100MB 까지 본다), 그림을 못 풀어 변환하는 MOV · MP4 에 FFmpeg 도 못 푸는 소리(휴대전화 공간 음향 등)가 섞여 있으면 변환 전체가 실패하던 것을 그림만 변환하게 한다. 소리 없이 가져왔다는 알림과 다시 연결 안내도 한국어로 보인다 |
| 0022 | MXF 에서 틀린 소리가 나던 것을 고친다(`crates/codecs/src/mxf.rs`, craft-libs 는 그대로 둔다). 소리 트랙마다 묶음(essence container)이 따로인 파일(OP1b — P2 · AVC-LongG)은 트랙의 조각을 파티션의 묶음 번호로 가르고, 빅엔디언 PCM 은 바이트 순서를 뒤집어 읽는다 — 둘 다 PCM 이라 FFmpeg 없이 옳게 난다. 그림이 표준이 아닌 제조사 고유 키로 들어 있는 파일(EDIUS 의 Canopus HQ · HQX)과 조용히 빠지던 압축 소리(A-law 등)는 이름을 알려 둘 다 0009 의 다리로 보낸다(FFmpeg 가 없는 PC 와 PCM 에 섞인 압축 소리는 0026) |
| 0023 | 투명 층이 든 HEVC 를 연다. Windows 의 Media Foundation 과 NVDEC 에는 기본 층만 넘기고(macOS 경로는 그대로다)(층이 섞이면 Microsoft 디코더가 매 장 실패했다), 투명은 그것을 읽는 FFmpeg 이 있으면 0017 의 투명 사본으로 살리며, 없으면 불투명으로 열고 알린다. 디코더가 있는데도 네 군데(처음 · 1/4 · 1/2 · 3/4)의 장면이 모두 풀리지 않는 그림도 "읽을 수 없음"으로 보이고 다리로 보낸다. 한 군데라도 풀리면 손상된 파일로 보고 그대로 둔다 |
| 0024 | FFmpeg 도 못 푸는 소리가 섞인 파일에서 풀 수 있는 소리까지 무음이 되던 것을 고친다. 뺀 트랙의 번호는 사본 옆의 `.sounds` 파일에 남긴다. 사본에 못 담은 소리 트랙이 있으면 상태 줄에 "소리 트랙 3개 중 2개만 가져왔습니다"처럼 알리고, FFmpeg 의 영어 오류 가운데 흔한 것(허용하지 않은 형식 · 맞는 디코더 없음 · 그림도 소리도 없음)을 한국어 · 영어 한 문장으로 바꾼다. FFmpeg 이 아예 시작하지 못했으면 소리를 못 읽는다고 하지 않고 그 까닭을 그대로 알린다 |
| 0025 | 0022 · 0023 의 조건을 좁힌다. HEVC 투명 층 파일에서 HEVC 디코더가 없는 PC 는 옛 FFmpeg 으로도 불투명 사본을 만들고(0023 은 불투명하게 보인다고만 하고 그림이 없었다), 네 군데를 모두 읽지 못한 파일(드라이브가 빠진 때 등)은 디코더가 없는 것으로 굳히지 않는다. 표본 속에 투명 층의 매개변수 묶음만 있으면 기본 층의 것을 붙이고, 묶음 이름이 없는 MXF 파티션의 소리 조각은 버리지 않는다 |
| 0026 | PCM 과 압축 소리가 섞인 MXF 에서 압축 소리를 트랙으로 보이고 0009 의 다리로 보낸다(PCM 은 계속 직접 읽는다). 그림이 제조사 고유 키로 든 MXF(Canopus HQ · HQX)는 FFmpeg 가 없어도 까닭을 알리면서 소리만으로 열린다 |
| 0027 | QuickTime · AVI 의 무압축 10비트(v210)를 10비트로 읽는다(업스트림은 8비트로 줄였다) |
| 0028 | 변환 사본이 원본보다 뚜렷이 짧으면 "전체 10.0초 중 2.8초만 읽었습니다"처럼 알린다(적힌 길이와 읽은 길이를 견줄 수 있는 파일만 — 「알려진 한계」). 그림을 한 장도 풀지 못하는 파일은 손상되었을 수 있다고 한국어 · 영어로 말한다 |
| 0029 | MKV · TS 속 HEVC 의 투명 층도 알아본다. FFmpeg 가 오류 없이 읽으면 투명 사본으로 살리고, 아니면 불투명하게 보인다고 알린다. 두 눈 영상(MV-HEVC)은 한쪽 눈의 그림만 보인다고 알린다 |
| 0030 | 색 표시가 도중에 예약값으로 바뀌어 FFmpeg 변환이 실패하는 파일(ProRes)은 색 표시를 고정해 한 번 더 변환한다. 처음에 성공하는 파일의 경로는 그대로다 |
| 0031 | Windows 의 VP8 · VP9 디코더가 말없이 건너뛴 그림을 알아채 새 디코더로 다시 푼다. 같은 프로세스의 다른 디코더가 깨진 데이터를 푸는 동안 푼 그림 한 장을 오류 없이 내놓지 않는 OS 결함이다 |
| 0032 | 시험만 바꾼다. 400번만 돌고 포기하던 ui-egui 시험 둘(color_ui · clip_mismatch_ui)이 공용 `wait_for`(2분 기한)를 쓰게 한다 |
| 0033 | 사진 다리(`vendor/os-still`)를 새 사본으로 바꾼다. Windows 11 에서 HEIC · AVIF 의 투명을 살리고, 투명이 빠진 사진과 뒷부분이 잘린 RAW 사진을 "미리보기로 열었습니다"와 같은 자리에 알린다 |
| 0034 | 운영체제 디코더가 투명을 주지 않은 HEIC · AVIF 는 사용자가 받은 FFmpeg 에 파일째 넘겨 투명값만 받는다(색과 방향은 운영체제 것 그대로). 그림이 둘뿐이고 크기와 내용이 맞을 때만 쓰고, 아니면 0033 의 알림으로 남는다 |
| 0035 | 변환 사본이 원본보다 모자란 점(8비트로 줄어듦 · 빠진 소리 트랙 · 짧아진 길이)을 사본 옆 `.sounds` 파일에 JSON 으로 적고, 사본이 이미 있는 파일을 다른 프로젝트에 가져올 때도 알린다 |
| 0036 | FFmpeg 를 실행하지 못한 까닭, 「읽을 수 없음」의 상세 까닭, 작업 목록의 실패 까닭 가운데 영어로 남던 것을 한국어로 보인다. 소스의 문구가 바뀌면 시험이 빨개진다 |
| 0037 | 0028 의 "…초만 읽었습니다"가 멀쩡한 파일에 뜨던 두 경우를 막는다 — 다시 부호화하지 않고 앞뒤를 자른 MOV · MP4(편집 목록이 뺀 그림이 파일에 남아 있다)와 마지막 그림이 오래 머무는 영상. 편집 목록이 보이는 그림만 세고, 그림 수가 열에 아홉 이상이면 짧다고 보지 않는다 |
| 0038 | 0028 의 "파일이 손상되었을 수 있습니다"가 멀쩡한 VP9 4:2:2 · 4:4:4(형식이 첫 그림에만 적힌 MKV · WebM)에 뜨던 것을 고친다. 첫 그림이 말하는 형식을 받는 디코더가 없으면 손상이 아니라 디코더가 없다고 알린다 |
| 0039 | 뒤가 잘린 MOV · MP4 · AVI · MKV · MXF · WMV 가 짧다고 알린다("전체 8.0초 중 3.2초만 읽었습니다"). 그릇이 스스로 적은 값(표본 자리 · RIFF 크기 · Segment 크기 · 꼬리말 파티션 자리 · ASF 머리의 크기와 재생 길이)만 근거로 쓰고, 크기를 적지 않은 파일(녹화 중 · 스트리밍)은 판정하지 않는다. 조각 MP4 는 전체 길이를 몰라 길이 없는 문구로 알린다 |
| 0040 | 그림이 제조사 고유 형식인 MXF 를 FFmpeg 도 풀지 못하면 소리만으로 가져오고 알린다. FFmpeg 없이 소리만 가져온 프로젝트를 FFmpeg 가 있는 PC 에서 열어도 오프라인이 되지 않는다 |
| 0041 | PIZ · PXR24 · B44 · B44A 와 일부 DWAA · DWAB 로 압축한 OpenEXR 그림 · 시퀀스를 사용자의 FFmpeg 에 파일째 넘겨 푼 실수 값을 그대로 받는다. 압축을 푸는 코드는 여전히 갖지 않는다. 창과 투명은 이 앱이 읽은 머리를 따른다 |
| 0042 | 두 눈 영상(MV-HEVC)의 다른 쪽 눈, 또는 두 눈을 나란히 놓은 그림을 프로젝트 패널 오른쪽 메뉴에서 새 항목으로 더한다. FFmpeg 7.1 이상이 만든 사본을 읽고, 프로젝트의 `interpret.eyes` 에 저장한다(없으면 적지 않는다). 두 눈이면서 투명도 있는 파일은 투명이 빠졌다고도 알린다 |
| 0043 | 64MB 를 넘는 `.m2v` 등 색인 없는 MPEG-1/2 스트림을 사진처럼 뒤 스레드가 먼저 열어 창이 멈추지 않는다. 3:2 풀다운과 일반 프레임이 섞인 스트림은 장마다의 표시 시간으로 재생한다 |
| 0044 | HDR(PQ · HLG) 원본의 프록시 · 변환본이 자체 형식일 때 HDR 을 지킨다. 푸티지 해석으로 색 공간을 바꾼 항목의 사본에서 색이 두 번 변환되던 것을 고친다 |
| 0045 | 다운로드가 멈춰 뒤쪽이 0 으로 채워진 H.264 · HEVC 의 MOV · MP4 도 0039 의 알림을 띄운다. 그림 길이 칸이 0 인 끝쪽 표본은 없는 것으로 친다 |
| 0046 | 사진 다리(`vendor/os-still`)를 새 사본으로 바꾼다. 운영체제가 HEIC · AVIF 를 못 열면(이미지 확장이 없는 Windows · Linux) 사용자가 받은 FFmpeg 8.0 이상에 파일째 넘겨 연다. 겉이 보통 TIFF 인 카메라 RAW 와 뒤가 잘린 RAW 를 더 알아본다 |
| 0047 | 열어 둔 정지 사진을 모두 합쳐 1~2.5GiB(컴퓨터 메모리에 따라) 안에 둔다. 본 지 오래된 것부터 메모리에서 내리고 다시 필요하면 파일에서 푼다. 최근 3초 안에 보인 그림은 남긴다 |
| 0048 | 미디어 다시 연결 · 검색 · 바뀐 파일 다시 읽기 · 명령줄로 받은 파일을 다른 스레드에서 먼저 열어 창이 멈추지 않게 한다. 명령의 동작과 실행 취소 단위는 그대로다 |
| 0049 | 64MB 가 넘는 RAW · HEIC · AVIF 도 미디어 브라우저에 썸네일과 정보를 보인다(1GiB 까지) |
| 0050 | "미리보기로 열었습니다" 같은 표시를 프로젝트에 적힌 값이 아니라 이 PC 에서 실제로 연 결과로 보인다 |
| 0051 | 제목 · 자막의 기본 글꼴에 없는 한글 · 가나 · 한자 · 데바나가리를 컴퓨터에 깔린 글꼴로 그린다. 전에는 NO GLYPH 상자로 나오고 그대로 내보내졌다 |
| 0052 | 이벤트 기록 · 작업 이름 · 코덱과 엔진의 까닭 · 못 여는 미디어 자리의 그림 · 공용 대화 상자에 남은 영어를 한국어로 보인다. 소스의 문구가 바뀌면 시험이 빨개진다 |
| 0053 | 채널당 16비트인 PNG · TIFF 를 8비트로 줄이지 않고 읽는다 |
| 0054 | 시험만 바꾼다. 태그가 파일 뒤에 있는 큰 RAW 를 지키는 시험을 더하고, 0051 의 글꼴 시험은 `-p filmcraft-text` 만으로 빌드할 때 돌게 한다 |
| 0055 | DPX 시퀀스 내보내기를 이름대로 10비트로 만든다. v210 · DPX 를 실수 렌더에서 줄 단위로 바로 파일 모양에 담아 v210 의 메모리 3배 사용도 없앤다 |
| 0056 | Intel 인코더를 여러 스레드가 동시에 열면 드라이버 안에서 앱이 죽던 업스트림 결함(시작할 때의 탐침과 내보내기가 겹칠 때)을 막는다. 여는 구간만 하나씩 지나게 잠근다 |
| 0057 | Quick Sync 가 VBR(기본 방식)에서 요청한 비트레이트를 무시하고 2 Mbps 남짓으로 내보내던 업스트림 결함을 고친다. 평균 비트레이트를 방식 · 상한 뒤에 마지막으로 넘긴다 |
| 0058 | HDR(PQ) 내보내기에 원본의 마스터링 화면 밝기를 적는다(MP4 · MKV · 인코더 SEI). 여러 원본이면 가장 밝은 것, 값이 없으면 1000 cd/m² |
| 0059 | 비트레이트 방식에 "CRF (화질 기준)"을 더한다. 코덱 구현 없이 NVENC · Quick Sync · Media Foundation · AMF · VideoToolbox 의 화질 고정 기능을 부른다. NVENC AV1 이 고화질에서 정의되지 않은 레벨 7.3 을 적는 것도 피한다 |
| 0060 | 2.1 · 3.0 · 4.0 · 5.0 AC-3 의 코덱 이름에 원래 배치를 적는다(AC-3 (4.0 in 5.1)) |
| 0061 | 10 · 12 · 16비트 DPX 를 8비트로 줄이지 않고 16비트 프레임으로 연다 |
| 0062 | 0006 뒤로 Linux 에서 platform 단위 시험이 컴파일되지 않던 것을 고친다(시험 빌드에만 걸린다) |
| 0063 | 두 눈 항목(0042)을 다시 연결하면 거절되거나 첫 눈이 보이던 것, 두 눈이 아닌 파일로 바꾸면 오프라인이 되던 것을 고친다 |
| 0064 | 0052 뒤로 이벤트 패널이 기록을 매 프레임 다시 번역해 느려지던 것(1000건에 약 30~40ms, 디버그 빌드)을 한 번 번역한 글을 기억해 막는다. 영어로 남아 있던 변환 작업의 경고 둘을 한국어로 보이고, 모든 OS 에서 "Finder에서 보기"로 나오던 메뉴를 "파일 위치 열기"로 바꾼다 |
| 0065 | macOS 에서 AAC 소리가 하나도 안 나던 것을 고친다(디코더에 AudioToolbox 가 거절하는 설정을 걸어 디코더 등록이 통째로 실패했다). iTunes · afconvert 가 만든 파일의 앞머리 무음(`iTunSMPB` 설명)을 편집 목록처럼 건너뛰어, 모든 OS 에서 44ms 늦던 소리가 맞는다 |
| 0066 | macOS 에서 이름이 `.tif` 인 RAW 가 보통 TIFF 로 열리던 것을 막고(사진 다리 새 사본), 옛 Sony(DSC-F828 · DSLR-A100) RAW 와 확장자 dcr 을 알아본다. 창이 응답하지 않는다는 알림(0005)은 macOS 에서 60초 뒤 스스로 끝난다 |
| 0067 | 공용 대화 상자와 드물게 쓰는 패널의 한국어 문구 640개(하드웨어 인코더 없이 내보낸 까닭 포함) |

## 코덱을 누가 맡는가

| 형식 | Windows | macOS | Linux |
|---|---|---|---|
| H.264 · HEVC · VP9 · AV1 읽기 | Media Foundation(GPU → Microsoft 소프트웨어 변환). HEVC · VP9 · AV1 은 Microsoft Store 확장이 있어야 한다 | VideoToolbox(그 Mac 이 지원하는 것) | VA-API · NVDEC |
| H.264 · HEVC · AV1 쓰기 | NVENC · AMF · Quick Sync → H.264 만 Microsoft 소프트웨어 인코더 | VideoToolbox(H.264 · HEVC) | NVENC |
| AAC | Media Foundation(LC 5.1 까지) | AudioToolbox | 없음 — FLAC · MP3 · PCM |
| Motion JPEG · 무압축 · PCM · MP3 · FLAC · Vorbis · ALAC | 내장(순수 Rust) | 〃 | 〃 |
| MPEG-1/2 영상 · AC-3 소리(읽기만) | 내장(순수 Rust) | 〃 | 〃 |
| 자체 중간 형식(`fvi1`, 읽기 · 쓰기) | 내장(순수 Rust) | 〃 | 〃 |
| OpenEXR 무압축 · RLE · ZIPS · ZIP(읽기만) | 내장(순수 Rust) | 〃 | 〃 |
| OpenEXR PIZ · PXR24 · B44 · B44A · 일부 DWAA · DWAB(읽기만) | 사용자의 FFmpeg(0041) | 〃 | 〃 |
| HEIC · AVIF · 카메라 RAW 사진(읽기만) | Windows Imaging Component(Microsoft Store 이미지 확장). 확장이 없으면 HEIC · AVIF 는 사용자의 FFmpeg 8.0 이상 | Image I/O | HEIC · AVIF 는 사용자의 FFmpeg 8.0 이상이 있을 때만. RAW 는 카메라 미리보기만 |

맡을 코덱이 없으면 까닭과 함께 거절한다. 소리만 못 읽는 파일(E-AC-3 · Opus 등)은 그림만으로 열리고, 가져올 때와 내보낼 때 어느 클립의 소리가
빠지는지 알린다. 자체 화면 코덱(gsc1 · gsc2)은 여기에 쓰지 않는다 — 화면 전송용이라 편집 중간 파일에 필요한 화질 단계 · 다른 도구와의 호환이 없다.

## 알려진 한계

- MPEG-TS(`.ts` · `.mts` · `.m2ts` · `.tp`) · MPEG-PS · ProRes · DNxHD/HR · E-AC-3 · DTS · TrueHD · Opus 와 AVI 속 AC-3 는 스스로 열지 않는다. Gitpervisor 가 FFmpeg 를 넘겨 주면(0009)
  미디어 캐시의 사본으로 읽는다 — 이 앱이 풀 수 있는 그림은 그대로 옮기고, 못 푸는 그림은 8비트 불투명이면 Motion JPEG, 8비트를 넘거나 투명이 있으면 자체 형식(10 · 12비트, 투명 유지) 사본이 된다. 8192x8192 화소를
  넘는 그림과 libvpx 가 없는 FFmpeg 로 연 투명 WebM 은 8비트 Motion JPEG 로 줄고 화면에 그렇게 적힌다.
  FFmpeg 가 없으면 형식 이름과 받는 곳을 알리며 거절한다. 사본은 50GB 까지 두고 오래 안 쓴 것부터 지운다.
  TS/PS 에 든 MPEG-1/2 그림은 다시 압축하지 않고 원본 그대로 옮긴다(0011).
- 자체 중간 형식 파일은 Filmvisor 에서만 열린다. 4:2:2 사본은 색 해상도가 가로 절반이라, 투명 PNG 등이 얹힌 8비트 구간의 미리보기도 4:4:4 8비트
  Motion JPEG 에서 4:2:2 10비트가 된다. 8192x8192 화소를 넘으면 Motion JPEG 이다.
- 4K 사본은 초당 70~130MB 라, 긴 영상 하나가 50GB 상한을 넘어 디스크가 찰 때까지 쓸 수 있다. 다 차면 오류로 끝나고 쓰던 사본은 지운다.
- HDR 원본의 렌더 미리보기는 SDR(BT.709)이다. 프록시 · 변환본은 PQ · HLG 를 지키지만(0044) 투명이 있는 것과 8비트 Motion JPEG 로 만드는 것(8192x8192 화소 초과 등)은 SDR 이고, 마스터링 메타데이터는 프록시
  · 변환본에 남지 않는다. 0044 앞 판이 만든 프록시는 다시 만들어야 HDR 이 된다. HDR(PQ) 내보내기에는 원본 마스터링 화면의 밝기만 남고(0058), 원색은 BT.2020 으로, MaxCLL/MaxFALL 은 '모름'(0)으로 적는다. 소리가
  늦게 시작하는 원본은 변환하는 동안 FFmpeg 가 메모리를 많이 쓸 수 있다.
- 세로로 돌려 찍은 4:2:2 원본(회전 표시)은 색 해상도가 가로 · 세로 모두 절반이 될 것으로 본다(코드를 읽은 추정, 재지 않았다).
- AVI 속 10비트는 v210 만 10비트로 열고 나머지는 8비트로 다룬다. 옛 프로젝트에 저장된 MKV · AV1 은 파일을 다시 읽기 전까지 10비트 구간도 8비트 미리보기다. 다시
  읽으면 8비트 구간의 기존 미리보기도 한 번 무효가 된다.
- PIZ · PXR24 · B44 · B44A 로 압축한 OpenEXR 은 FFmpeg 가 있어야 열린다. DWAA · DWAB 는 줄로 저장한 half RGB · RGBA 와 float RGB 만 열린다(나머지는 FFmpeg 8.0 · 9.0.1 이 틀린
  그림을 내거나 풀지 못한다). HTJ2K 압축, 깊은(deep) 데이터, 휘도 · 색차(RY · BY) 파일은 거절한다. 표시 창이 큰 파일(6,710만 화소까지)은 한 장에 최대 1GiB 를 잡는다.
- MXF 속 비월 · 10비트 · 4:2:2 H.264 는 직접 풀지 못해 다리로 보낸다(Windows 에서 확인).
- 2.1 · 3.0 · 4.0 · 5.0 AC-3 는 빈 채널이 있는 5.1 로 열린다(앱이 1 · 2 · 6 채널만 안다). 원래 배치는 코덱 이름에 적힌다(AC-3 (4.0 in 5.1)).
- 채널당 16비트인 PNG · TIFF 와 10비트 이상인 DPX 는 16비트로(다시 16비트로 내보내면 렌더를 지나며 최대 9단계 어긋난다, 65535 기준), OpenEXR · HDR 은 실수로 읽는다. 그 밖의 사진과 10비트 HEIC · AVIF 는
  8비트 sRGB 로 들어온다. RAW 의 보정 설정(노출 등)은 적용하지 않는다. 업스트림 프로젝트의 RAW 설정은 보존만 한다.
- HEIC · AVIF 의 투명은 Windows 11(26300)에서 확인했다. 투명을 따로 주지 않는 옛 Windows 에서는 FFmpeg 가 있을 때만 살리고, 못 살리면 불투명하게 열고
  알린다(옛 Windows 에서는 재지 않았다). 본그림과 투명의 방향이 다른 파일은 FFmpeg 로도 살리지 않는다. 회전
  표시가 있는 사진은 FFmpeg 8.0 부터 된다. 미리 곱한 투명(prem)은 구별하지 못한다.
- 뒤가 잘린 카메라 RAW 도 알리지만 알아보지 못하는 형식이 있다(목록은 Figvisor `PROVENANCE.md` 의 0010).
- Linux 는 HEIC · AVIF 를 FFmpeg 8.0 이상이 있을 때만 열고, RAW 는 카메라가 넣어 둔 미리보기만 연다. 미리보기 표시는 그 PC 에서 파일을 연 뒤에 맞게 바뀐다(0050).
- 자동화 명령(`media.relink` · `media.replaceFootage` 등)을 직접 부르면 응답 순서를 지키려고 그 자리에서 열므로, 큰 RAW 면 창이 잠깐 멈출 수 있다.
- 열어 둔 사진은 모두 합쳐 1GiB(컴퓨터 메모리 14GB 이상이면 1.5GiB, 30GB 이상이면 2.5GiB)까지만 푼 채로 두고 나머지는 파일에서 다시 푼다. 그래서 원본을 지우거나 드라이브를 빼면 메모리에서 내린 사진은 보이지 않는다. 사진이 많으면
  다시 연결한 직후 타임라인 썸네일이 몇 초 늦게 찬다. 64MB 가 넘는 보통 TIFF · PSD 는 미디어 브라우저에 썸네일 · 정보가 나오지 않는다.
- 큰 `.m2v` 가 든 프로젝트를 열 때는 색인이 없어 파일을 끝까지 읽느라 창이 잠깐 멈출 수 있다(코드를 읽은 추정, 재지 않았다). 가져오기 · 다시 연결은 뒤 스레드가 연다(0043 · 0048).
- MXF 는 트랙이 시작 전으로 표시한 구간(Origin)을 건너뛰고 읽는다. FFmpeg 은 그 구간까지 내보내므로 소리를 견줄 때 그만큼 어긋난다(빅엔디언 PCM 견본에서 0.36초). 결함이 아니다.
- 투명 층이 든 HEVC 의 투명은 FFmpeg 8.0 이 있을 때만 보인다(MOV · MP4 에서 확인). 투명 층을 읽지 않는 FFmpeg 이거나 FFmpeg 가 없으면 불투명하게 열리고 상태 줄에 알린다. TS 속의 것도 투명 사본으로 열린다.
  FFmpeg 로 옮겨 담은 MKV 에는 투명 층의 매개변수 묶음(SPS · PPS)이 남아 있지 않아(8.0 · 9.0.1 로 만든 것 모두) 다시 담아도 풀 수 없다. 불투명하게 열고 알린다. 두 눈 영상(MV-HEVC)은 처음에 한쪽 눈만 보이고 그렇게
  알린다(MOV · MP4 · MKV 공개 견본으로 확인). 다른 쪽 눈과 나란히 놓은 그림은 FFmpeg 7.1 이상이 있을 때 오른쪽 메뉴로 새 항목에 더한다(0042). 그 사본에는 투명이 없다. 두 눈이면서 투명도 있는 실제 파일은 찾지 못해 합성
  자료로만 확인했다.
- FFmpeg 도 못 푸는 소리 트랙과 앞 100MB 안에 시작하지 않는 소리 트랙은 빼고 변환한다. 몇 개를 가져왔는지는 변환이 끝날 때와, 사본이 이미 있는 파일을
  다시 가져올 때 알린다. 0035 앞 판이 만든 사본은 메모 형식이 달라, 뺀 소리가 있으면 한 번 다시 만들고 8비트로 줄어든 것은 다시 알리지 않는다.
- 감시 녹화기 전용 형식(`iv8` 등)은 허용한 형식이 아니라 다리가 거절하고, 상태 줄에 변환할 수 없는 형식이라고 알린다.
- 2026-12-24 에 공개 견본으로 확인한 것(Windows, 디버그 빌드, FFmpeg 8.0): 카메라 · 방송 MXF 58개, 10 · 12비트와 그 밖의 원본 44개, AC-3 29개,
  MPEG-1/2 · TS · PS · VOB 122개를 FFmpeg 의 같은 장면 · 소리와 견줬고, OpenEXR 은 연 54개 가운데 견줄 수 있는 53개가 FFmpeg 과 같은 값(색), 손상 파일 185개가 모두 거절이었다.
  앱 창에서는 EXR 끌어 놓기와 거절 문구(한국어 · 영어), MXF · TS · VOB · AC-3 재생을 봤다.
- 2026-12-26 릴리스 실행 파일로 본 것: Windows 11 에서 잘린 MP4 의 알림 · 16비트 PNG 가져오기 · 한글과 한자가 든 제목 · 화질 기준 내보내기(번역 다섯 줄을 더 넣기 직전 파일),
  그래픽 카드가 없는 Windows 10(22H2 가상 컴퓨터)에서 데모 프로젝트를 소프트웨어 H.264 로 내보내 다시 가져오기.
- 확인하지 못한 것: 듀얼 모노 · 듀얼 프라임 실제 파일, 이미지 확장이 없는 Windows, 투명을 따로 주지 않는 옛 Windows, macOS · Linux 에서 사람이 쓰는 것(CI 는 데모를 내보내 다시 가져오는 데까지 본다), 앱 창에서의
  자체 형식 재생과 파일 고르기 창 자체(끌어 놓기와 같은 명령을 지나는 것은 코드와 시험으로 확인), 8.0 · 9.0.1 이 아닌 FFmpeg.
- 중간에 잘린 MOV · MP4 · AVI · MKV · MXF · WMV · FLV 는 짧다고 알린다(0028 · 0039). TS · PS 는 길이를 적지 않아 알리지 못한다. 크기를 적지 않은 파일(녹화를 끝내지 못한 AVI, 스트리밍으로 만든
  MKV)은 판정하지 않고, 빠진 것이 0.1초 미만이면 알리지 않는다. 색인(moov)이 뒤에 있는 MOV · MP4 가 잘리면 열지 못한다. 뒤쪽이 0 으로 채워진 H.264 · HEVC 의 MOV · MP4 는 알리지만(0045) 가운데에만 구멍이 난
  것은 알리지 못한다. FFmpeg 없이 그림 자료만 깨진 HEVC(머리와 길이 칸은 멀쩡한 것)를 열면 Windows 디코더가 오류 없이 검은 그림을 내서 알림이 없다.
- Windows 의 VP8 · VP9 디코더가 건너뛴 그림은 새 디코더로 다섯 번까지 다시 푼다(0031). 다섯 번 모두 나오지 않으면 그 스트림을 그림 없는 표본이 있는
  것으로 보고 다시 찾지 않는다.
- 그림이 제조사 고유 형식인 MXF 를 FFmpeg 도 풀지 못하면 소리만으로 열린다(0040, 합성 파일로 확인했고 실제 파일은 찾지 못했다). FFmpeg 가 푸는 파일이면 변환 뒤 그림이 살아나는데, 합쳐져
  있던 PCM 트랙이 트랙마다 갈라진다. 이미 놓은 클립은 첫 트랙의 소리만 날 수 있으니(추정) 그때는 파일을 다시 가져온다.
- 내보내기에 파일 전체를 두 번 도는 2패스 · 10비트 H.264 · MXF 가 없다(맡을 OS 인코더가 없다). \"다중 패스\" 칸은 NVENC 가 그림마다 두 번 보는 기능이고 이득은 거의 없다.
- Linux 는 VA-API · NVIDIA 드라이버가 없으면 H.264 를 읽지도 쓰지도 못한다.
- 한국어 · 일본어 · 중국어 · 힌디어 화면은 컴퓨터에 깔린 글꼴로 그린다(글꼴을 싣지 않는다). 그 글꼴이 없으면 영어로 남고 아래 줄에 까닭이 나온다.
- 한국어 화면에서도 효과 · 형식의 고유 이름과 단위 · 기호, FFmpeg 나 운영체제가 직접 낸 드문 상세 까닭, 자동화 명령을 잘못 불렀을 때의 까닭, 다섯 겹을 넘게 이어진 오류의 끝부분은 영어로 남을 수 있다. v0.21.1 의 한국어 카탈로그에 없던 문구는
  0008 이 채웠고, 공용 부품(craft-ui)의 문구도 화면 언어를 따르게 했다(업스트림은 모든 언어에서 영어).
- 제목 · 자막에서 기본 글꼴에 없는 글자를 깔린 글꼴로 바꿔 그리는 것(0051)은 한글 · 가나 · 한자 · 데바나가리뿐이고 보통 굵기 하나다. 한자 모양은 화면 언어를 따른다. 그런 글꼴이 없으면 상자로 남는다.
- 못 여는 미디어 자리의 그림은 화면 언어로 그려지고 내보낸 파일에도 그대로 들어간다.
- HDR HEIC · AVIF 는 FFmpeg 로 열지 않는다. 이름이 `.TIF` 인 카메라 RAW(Kodak DCS 등)는 창 스레드에서 열릴 수 있다.
- 화질 기준(CRF) 방식에도 NVENC 와 Windows 의 인코더에는 비트레이트 상한이 있다. 화질값으로 예상한 비트레이트의 4배이고, HEVC 는 예상값이 60 Mbps 이하이면 재생 기기의 레벨에 맞춰 40 또는 60 Mbps 다(macOS 에는
  상한이 없다). 같은 숫자라도 인코더마다 크기와 화질이 다르다. 화질 0 · 1 은 파일이 아주 커진다 — 잡음 많은 4K 그림에서 NVENC 약 2 Gbps, Microsoft 소프트웨어 인코더 약 1.5 Gbps, Quick Sync 약 0.5~0.7
  Gbps 였다(2026-12-26).
- 화질 기준 방식은 AMD 의 AV1 과 Intel Mac 에서는 까닭을 적어 거절한다. AMD 와 macOS 의 화질 기준 방식은 실행해 확인하지 못했다(macOS 는 형 검사만).
- Quick Sync 의 화질 기준 방식은 파일에 레벨 4.0 을 적는다. 화질을 높이면 실제 비트레이트가 그 레벨의 한도를 넘어 엄격한 재생 기기가 거절할 수 있다. Microsoft 소프트웨어 H.264 인코더는 잡음이 가득한 그림에서 요청한 비트레이트를 크게 넘는다(인코더의 성질).

## 빌드 도구(빌드에만 쓰고 싣지 않는다)

Rust 1.95 이상(업스트림 `rust-version`), C 컴파일러(`ring` 하나), Windows SDK 의 rc.exe(아이콘 · VERSIONINFO), Node.js, git.
Linux 는 `.github/actions/native-editor-bin/action.yml` 의 apt 목록. 환경변수는 `build.mjs` 의 `env` 가 정한다.

Windows x64 실행 파일은 193.0MB(2026-12-25, Rust 1.95), 의존성이 이미 빌드된 상태에서 업스트림 크레이트를 다시 빌드하는 데 39분(작업 수 3) 걸렸다.

## 업스트림 판 올리기

1. 작업 사본(`<작업 폴더>/filmcraft`)에서 새 태그를 받아 브랜치를 만들고 패치를 번호순으로 `git apply --3way` 한다. 한 패치에 커밋 하나.
2. 0006 의 `crates/stream-headers` 와 `vendor/craft-aaf` 는 새 craft-libs rev 의 `crates/video` · `crates/aaf` 와 견줘 바뀐 곳을 옮긴다.
   머리 파서에 픽셀을 푸는 표 · 코드를 들이지 않는다.
   `vendor/ac3` 는 craft-libs `crates/audio/src/ac3` 의 사본이라 새 rev 에서 다시 만든다. 뺄 것(E-AC-3 갈래 · 프로그램 조립기 · 인코더)과 고친 것
   (bsid 9 · 10 거절, 결합 채널 델타 비트 배분)은 사본의 `Cargo.toml` 주석과 0013 머리글에 있다. `vendor/os-still` 은
   `scripts/native-editor-shared/os-still` 의 사본이다 — 원본을 고치면 다시 복사해 패치를 다시 뽑는다.
   `vendor/craft-theme` 는 새 rev 의 `crates/theme` 에서 다시 만든다. 뺄 것은 테마 JSON 둘(adwaita · breeze), `builtins.rs` 의 그 두 줄과 개수(배열
   길이 · 머리 주석), 시험 · README · bin, `lib.rs` 의 시험 모듈이다. 사본 `Cargo.toml` 의 rev 두 곳과 머리 주석, `appearance.rs` 시험의 개수 15 도
   맞춘다. `vendor/exr` 는 exr 1.74.3 에서 읽기만 남긴 것이라, exr 의 새 판과 견줘 바뀐 곳을 손으로 옮긴다(뺀 것 · 고친 것은 사본의 `Cargo.toml`
   주석). 뺀 압축의 코드와 쓰기는 들이지 않는다.
3. `cargo test` — `filmcraft-stream-headers` · `craft-aaf` · `filmvisor-ac3` · `os-still` · `filmcraft-codecs` · `filmcraft-platform` · `filmcraft-export` · `filmcraft-media` ·
   `filmcraft-engine` · `filmcraft-ui-egui` · `filmcraft` · `filmcraft-intermediate` · `craft-theme`(온전한 사본으로 먼저 돌린 뒤 시험을 뺀다).
   실제 FFmpeg 를 쓰는 시험은 `cargo test -p filmcraft-engine --lib ffmpeg_bridge_tests -- --ignored`. 업스트림이 새로 넣은 문구는
   `cargo test -p filmcraft-ui-egui --lib -- --exact i18n::tests::missing_translations_report --nocapture` 가 알려 준다.
   실제 OS 디코더가 필요한 시험(HEIC · AVIF 등)은 `--ignored` 로 따로 돌린다(`os-still` 의 `real_samples` 는 견본 폴더를 `OS_STILL_SAMPLES` 로 준다).
   개발 PC 에서 실패하는 시험 넷은 패치 탓이 아니다(2026-12-24, 패치 없는 업스트림 고정 커밋을 빌드해 같은 단언에서 실패하는 것을 확인):
   - `filmcraft-codecs` 의 `matroska_audio_is_sample_aligned_with_ffmpeg` — FFmpeg 8.0 · 8.0.1 은 Vorbis MKV 에 `CodecDelay` 를 쓰지 않는다. 9.0.1 로는 통과한다.
   - `filmcraft-platform` 의 `main10_encodes_hdr_signal_and_repeated_keyframes` — 비트열에는 HDR 메타데이터가 있다. libdav1d 가 없는 FFmpeg(essentials 판)의
     ffprobe 는 libaom 으로 풀어 그 값을 보여 주지 않는다. libdav1d 가 든 9.0.1 full 판으로는 통과한다. 이 둘은 `FILMCRAFT_FFMPEG` · `FILMCRAFT_FFPROBE` 에
     full 판을, `FILMCRAFT_FIXTURES_DIR` 에 빈 폴더를 주고 돌린다(만든 파일이 `target/fixtures` 에 남아 옛 판의 것을 다시 쓴다).
   - `filmcraft-gpu` 의 `gpu_effects_match_cpu_exactly_with_fxc` — NVIDIA 드라이버 32.0.15.9613 의 DirectX 12 에서 Transform 의 그림 밖 가장자리 화소에 쓰레기 값이
     나온다. wgpu 가 디버그 빌드에서만 켜는 FXC 최적화 끄기에서만 그렇고, 릴리스 플래그로는 모든 효과가 CPU 와 같다. Intel · WARP 의 Transform 은 두 경우 다 맞다.
   - `filmcraft-export` 의 `gpu_hook_scenarios` — 전체를 한 프로세스에서 돌릴 때 가끔. 렌더러 보관함이 프로세스 전역이라, 같은 때 끝난 다른 내보내기 시험이
     비운다. 업스트림 CI 는 시험마다 프로세스를 나눠(nextest) 돌린다. 혼자 돌리면 통과한다.
   `media_foundation::bit_exact_with_ffmpeg` · `a_mid_stream_failure_leaves_no_trace` 가 가끔 한 장이 빠졌다고 실패하던 것은 0031 이 고쳤다. 같은 프로세스의 다른 시험이
   깨진 스트림을 푸는 동안 Microsoft 의 VP8 · VP9 디코더가 그림 한 장을 내놓지 않는 것이다. 고친 뒤 media_foundation 시험 16개를 8스레드 · 24스레드로 60회씩 돌려
   실패가 없었다(2026-12-25).
   `filmcraft-platform` 의 `nvenc_export` · `nvenc_hevc_export` 몇 건은 함께 돌릴 때만 실패한다(프로세스 전역 인코더 계수기를 다른 시험과 나눠 쓴다. 단독으로는 통과).
   `filmcraft-ui-egui` 의 `--test it` 는 `--test-threads 8` 로 돌린다(948건 통과, 약 5분, 2026-12-26). 24스레드로 한꺼번에 돌리면 프로세스 하나가 메모리 38GB 를 잡고, 기다리는 Rayon
   일꾼이 다른 시험의 렌더 일을 한 스택에 쌓아 넘칠 수 있다. 제품은 프로세스마다 앱이 하나라 해당하지 않는다. 꼭 많은 스레드로 돌려야 하면
   `RUST_MIN_STACK=16777216` 을 준다(업스트림 docs/testing.md).
   `filmcraft-engine` 전체 시험은 CPU 가 바쁘면 기본 스레드 수에서 1~2건 흔들린다(스레드 6개로는 1518건 통과, 2026-12-26). `filmcraft-export` 의 결정성 시험 둘도 가끔 실패한다(`-- --test-threads 1` 이면 통과).
   Windows 에서도 `cargo check --keep-going --tests --target x86_64-unknown-linux-gnu`(와 `aarch64-apple-darwin`)로 `os-still` · `filmcraft-text` · `-codecs` · `-media` · `-export` · `-platform` · `-render` · `-engine` 의 다른 OS 갈래를 볼 수 있다. `filmcraft-ui-egui` 와 앱은 `ring` 의 C 코드 때문에 그 OS 의 C 컴파일러가 있어야 한다.
   macOS 갈래의 시험(`filmcraft-platform` · `os-still`)은 CI 의 `macos-tests` 작업(`native-editors.yml`)이 돌린다.
4. 커밋마다 `patches/000N-*.patch` 를 다시 뽑고(머리글 + `git diff --binary --full-index`), `build.mjs` 의 `sha` · `version` 을 고친 뒤 빌드한다.
   `patches/.gitattributes` 의 `*.patch -text` 는 지우지 않는다(업스트림 바이트를 그대로 담는다).
5. 표장 검사가 모르는 "artcraft" 를 내놓으면 출처를 확인하고 `knownMarks` 와 `LICENSES.md` 「남은 원본 이름」을 함께 고친다.
