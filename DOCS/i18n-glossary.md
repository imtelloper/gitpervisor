# 다국어 용어집 (한국어 → 영어)

> DOCS/i18n-design.md §7. 번역은 **이 표를 따른다** — 도메인마다 따로 번역하면 같은 기능이 화면마다 다른
> 이름으로 불린다(가장 흔한 실패). 새 용어가 생기면 번역보다 먼저 여기 한 줄을 더한다.
> TS 카탈로그(`src/i18n/text-*.ts`)와 Rust 문구(`i18n.rs` 계열)가 같은 표를 쓴다.

## 1. 앱 고유 기능

| 한국어 | 영어 | 뜻·주의 |
|---|---|---|
| 모아보기 | Aggregate view | 여러 프로젝트의 터미널을 한 화면에 모은 벽 |
| 모아보기 창 (float 모드) | Aggregate window | 모아보기를 별도 OS 창으로 띄운 것. 플로팅 터미널 창과 다르다 |
| 패널 분리 / 분리된 터미널 | Pop out / Floating terminal | 터미널 하나를 새 OS 창으로 떼는 것. 되돌리기는 "Dock back" |
| 탭 모으기 | Group by project | 모아보기 칩 바의 프로젝트 묶음 토글 |
| 자동배치 | Auto layout | 모아보기 셀을 고르게 배치 |
| 히스토리(프롬프트 컬럼) | Prompt history | 터미널 옆 프롬프트 기록 컬럼 |
| 메모장 | Notes | 타이틀바 전역 메모. 프로젝트 메모는 "Project notes" |
| 잔디 | Activity heatmap | GitHub식 날짜별 활동 칸 |
| 리포트 | Report | 작업 리포트 화면 |
| 요약 / 종합 카드 | Summary / Combined summary | 여러 프로젝트를 한 카드로 요약한 것이 종합 |
| 일간 · 주간 · 월간 | Daily · Weekly · Monthly | |
| 즐겨찾기 폴더 | Favorite folders | 타이틀바 [폴더] |
| 리소스 모니터 | Resource monitor | |
| 화면 캡쳐 | Screen capture | |
| 뷰어 / 편집기 | Viewer / Editor | |
| 워크스페이스 | Workspace | 프로젝트를 고르면 보이는 탭 영역 |
| 로컬 LLM · AI | Local LLM · AI | 모델 이름은 번역하지 않는다 |
| 메모리 경보 | Memory alert | health 배너 |
| 코드 지도 | Code map | 저장소를 트리맵 한 장으로 그리고 바뀐 곳을 색으로 겹친 창(DOCS/code-map-design.md) |
| Sheetvisor · Wordvisor · Deckvisor | Sheetvisor · Wordvisor · Deckvisor | 설치본에 함께 실린 오피스 도구(스프레드시트 · 문서 · 발표), 오픈소스 GridCraft · WordCraft · DeckCraft(MIT) 기반 · 별도 창. 묶어 부를 때는 "오피스 도구 / office tools". 이름은 번역하지 않는다. 상용 제품 이름을 쓰지 않는다 |
| Figvisor | Figvisor | 설치본에 함께 실린 디자인 편집기(화면 설계 · 프로토타입 · 벡터 편집), 오픈소스 FigCraft(MIT) 기반 · 별도 창. 기능 모음 버튼과 파일 트리의 .figcraft 더블클릭이 띄운다. 이름은 번역하지 않는다. 상용 제품 이름을 쓰지 않는다 |
| Filmvisor | Filmvisor | 설치본에 함께 실린 영상 편집기(컷 편집 · 색 보정 · 오디오 · 자막), 오픈소스 FilmCraft(MIT) 기반 · 별도 창. 기능 모음 버튼과 파일 트리의 .fcproj 더블클릭이 띄운다. 이름은 번역하지 않는다. 상용 제품 이름을 쓰지 않는다 |
| Pdfvisor | Pdfvisor | 설치본에 함께 실린 PDF 편집기(편집 · 페이지 정리 · 양식 · 서명), 오픈소스 PdfCraft(MIT) 기반 · 별도 창. 기능 모음 버튼과 파일 트리의 .pdf 우클릭 메뉴가 띄운다(더블클릭은 앱 안 뷰어). 이름은 번역하지 않는다. 상용 제품 이름을 쓰지 않는다 |

## 1-1. 영상·자막 (태스크 72)

| 한국어 | 영어 | 뜻·주의 |
|---|---|---|
| 자막 / 자막 줄 | Captions / Caption line | 컨테이너 트랙을 말할 때만 "subtitle track" |
| 자막 만들기 | Generate captions | |
| 음성 인식 | Speech recognition | 설정 경로는 "Settings › AI › Speech recognition" |
| 다시 인식 | Re-transcribe | |
| 대본 / 대본 편집본 | Transcript / Transcript edit | |
| 원본 시각 / 편집본 시각 | Source timing / Transcript edit timing | |
| 자막 입힌 영상 | Captioned video | |
| 번인 / 소프트 자막 | Burn-in / Soft captions | |
| 무음 줄이기 | Silence trimming | |
| 쉼 · 추임새 | Pause · Fillers | |
| 번역 자막 | Translated captions | |
| 용어 힌트 | Vocabulary hint | |
| 자막 문서 | Caption document | |
| 설정 › 코드 도구 | Settings › Code tools | |

## 1-2. 원격 데스크톱 (DOCS/remote-desktop-design.md)

| 한국어 | 영어 | 뜻·주의 |
|---|---|---|
| 원격 (타이틀바 버튼 · 패널) | Remote | 설정 범주 이름은 "Remote desktop" — 경로는 "Settings › Remote desktop". Git의 "원격 브랜치"(§2)와 다른 말이다 |
| 원격 PC / 이 PC | Remote PC / This PC | 접속받는 쪽(호스트) / 지금 앉아 있는 PC. 화면 문구에는 "호스트"보다 이 둘을 쓴다 |
| 저장된 PC | Saved PCs | 내가 접속하는 PC 목록(뷰어 쪽) |
| 기기 · 기기 추가 | Device · Add device | 이 PC에 접속할 수 있게 등록한 상대(호스트 쪽). "페어링"은 화면에 쓰지 않는다 |
| 뷰어 ID | Viewer ID | 접속하는 쪽의 공개 ID(`gpv-rv1:…`). §1의 "뷰어 / 편집기"와 다른 말이다 |
| 호스트 주소 (이 PC의 주소) | Host address | 접속받는 쪽의 주소 문자열(`gpv-rh1:…`) |
| 릴레이 · 내 릴레이 URL | Relay · My relay URL | 번역하지 않고 음차한다. "중계 서버"로 풀지 않는다 |
| 받기 · 받는 중 | Receiving | 호스트 기능이 켜져 접속 요청을 받는 상태 |
| 접속 · 다시 접속 · 끊기 | Connect · Reconnect · Disconnect | "연결"은 경로(직접 연결)에만 쓴다 |
| 직접 연결 · 중계 | direct · relayed | 경로 표시. 형용사로 쓴다 |
| 원격 접속 요청 | Remote connection request | 승인 창의 제목 |
| 거절 · 보기만 허용 · 제어 허용 | Reject · Allow view only · Allow control | 승인 창의 버튼 |
| 접속 기록 | Connection history | 호스트의 감사 로그를 보이는 목록 |
| 접속 표시 · 원격 접속 중 | Session indicator · Remote session active | 접속받는 PC 화면 위쪽에 세션 내내 떠 있는 띠 — "원격 접속 중 — 이름 · 보기/제어 [끊기]". 코드와 설계서는 "세션 배너"라 부른다. 도우미가 그리므로 띠의 문구는 `src-tauri/remote/agent/src/banner_text.rs`에 있고(언어는 OS 표시 언어), 화면 문구에서는 "접속 표시"로 가리킨다 |
| 무인 접속 · 무인 PIN | Unattended access · Unattended PIN | M2 — 지금은 뷰어의 "PIN 미지원" 문구에만 나온다 |
| 화면 (뷰어 툴바의 고르기) · 화면 단계 | Screen setting | 원격 화면을 보내는 방식 넷. 코드 이름은 screen profile(`RemoteScreenProfile`). 고르기의 aria 이름은 "화면 보내는 방식 / How the screen is sent" |
| 글자 우선 · 동영상 선명 · 동영상 부드럽게 · 느린 회선 | Text first · Video, sharp · Video, smooth · Slow connection | 화면 단계의 네 이름. 동영상 둘과 느린 회선은 항목 이름 뒤에 크기("· 1080p" · "· 720p")를 붙인다 |

## 1-3. 프로젝트 — 작업 관리 (DOCS/project-tasks-design.md)

| 한국어 | 영어 | 뜻·주의 |
|---|---|---|
| 프로젝트 (타이틀바 버튼 · 기능 전체) | Projects | 작업 관리 화면. 사이드바의 프로젝트(등록 저장소)와 이름만 같고 서로 모른다 |
| 프로젝트 (작업 묶음 하나) | Project | ClickUp 의 List 에 해당 |
| 작업 | Task | 상태바의 백그라운드 작업(TaskCenter)과 다른 것 |
| 하위 작업 | Subtask | |
| 작업 번호 접두어 | Task key | `NQ-12` 의 `NQ` |
| 휴지통 | Trash | 지운 작업이 30일 머무는 곳. 지운 프로젝트는 파일째 데이터 폴더의 `pm/trash` 로 옮겨진다 |
| 담당자 | Assignee | 작업을 맡은 사람. 계정이 아니라 프로젝트가 가진 이름표다 |
| 태그 | Tag | 작업에 붙이는 색 이름표 |
| 에이전트 | Agent | MCP 도구로 작업을 고친 쪽. 이력 · 댓글에 표시 |
| 뷰 · 목록 · 보드 | View · List · Board | 프로젝트 안의 탭. 종류는 목록 · 보드 · 캘린더 · 간트 · 표 |
| 그룹 | Group | 목록 헤더 · 보드 열을 나누는 기준(상태 · 우선순위 · 담당자 · 태그) |
| 숨김 · 중첩 · 독립 행 | Hidden · Nested · Separate rows | 하위 작업 표시 방식. "독립 행"은 하위 작업을 맨 위 작업처럼 따로 한 줄(보드면 한 카드)로 |
| 상태 · 상태 종류 | Status · Kind | 종류는 할 일 · 진행 중 · 완료(To do · In progress · Done). "완료 표시"는 완료 종류를 숨기거나 보인다 |
| 수동 순서 | Manual order | 정렬을 끈 상태 — 끌어 놓은 순서 그대로 |
| 일정 없음 · 기한 지남 | Unscheduled · Overdue | 캘린더 옆 패널의 두 목록. "일정 없음"은 시작일 · 마감일이 둘 다 없는 작업, "기한 지남"은 마감일이 오늘 전인 미완료 작업 |
| 간트 · 눈금 · 요약 막대 | Gantt · Scale · Summary bar | 요약 막대는 하위 작업 기간을 합친 부모의 막대(끌 수 없다) |
| 선행 작업 | Dependency (목록은 Dependencies) | 이 작업보다 먼저 끝나야 하는 작업. 간트의 화살표 |
| 표 · 일괄 변경 · 내보내기 | Table · Bulk edit · Export | 표 뷰에서 여러 줄을 골라 한 번에 바꾸기, 보이는 줄을 CSV 로 저장하기. 담당자 · 태그 일괄은 "바꾸기"가 아니라 더하기 · 빼기 |
| 모든 작업 | All tasks | 사이드바 맨 위 — 모든 프로젝트의 작업을 한 화면에서(프로젝트별 · 마감별). 뷰가 아니라 고정 화면 |

## 2. Git — Git 공식 영어를 따른다

| 한국어 | 영어 |
|---|---|
| 변경 | Changes |
| 스테이지 · 스테이지 해제 | Stage · Unstage |
| 되돌리기 · 롤백 | Discard |
| 추적 안 됨 | Untracked |
| 충돌 | Conflicts |
| 커밋 · 커밋 수정 | Commit · Amend |
| 푸시 · 풀 · 페치 | Push · Pull · Fetch |
| 원격 새로고침 | Remote refresh (배경 fetch) |
| 브랜치 · 원격 브랜치 | Branch · Remote branch |
| 중첩(임베디드) 저장소 | Nested repository |
| 히스토리(git 로그) | History |

## 3. 문체 규칙

- 버튼·메뉴: 동사 원형, 첫 글자만 대문자 — `Save`, `Discard changes`, `Open in new window`.
- 제목·필드 라벨: 명사구, 첫 글자만 대문자 — `Remote refresh interval`.
- 확인 대화상자: 질문형 + 결과 — `Discard changes to 'a.ts'? This cannot be undone.`
- 마침표는 완결 문장에만. 버튼·라벨에는 찍지 않는다.
- 숫자·용량·날짜는 카탈로그 문자열에 박지 말고 형식 헬퍼로(`fmtInt` 등, 설계 §4.2).
- 한국어 "~합니다/~하세요" 체의 안내문은 영어에서 명령형으로 줄인다 — `Set it up in Settings › AI`.
