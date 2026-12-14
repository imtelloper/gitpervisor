# 세션 내용 검색 벤치

`DOCS/session-search-design.md` 의 측정용. 사람이 돌린다(CI 아님). 지난 Claude Code · Codex 세션 기록에서
턴을 뽑아 키워드(BM25) · 벡터(bge-m3) · 합친 순위의 적중을 잰다.

**산출물에는 세션 본문이 들어간다 — `--out` 은 반드시 저장소 밖 폴더로.** 이 폴더에는 스크립트와 질의 표만 둔다.

## 파일

| 파일 | 하는 일 |
|---|---|
| `extract.mjs` | `~/.claude/projects/*/<세션>.jsonl`(최상위만) · `~/.codex/sessions`(대화형만) → `turns.jsonl`. 턴마다 `answer`(벡터용)와 `kw`(키워드용 조각) |
| `embed.mjs` | `llama-server --embedding` 을 직접 띄워 메모리 · 콜드 기동 · 처리량 · 실패 입력을 재고 `vectors.f32` · `qvecs.json` 을 쓴다. 끝나면 띄운 서버를 PID 로 거둔다 |
| `eval.mjs` | ① 키워드 본문 구성(answer / keyword 10·20·40KB / 토큰 쪼개기) 비교 ② `(w_vec, w_kw)` 비교 → `eval.md` |
| `rank.mjs` | 토큰화 · BM25 · 가중 RRF · 식별자 모양 판정(앱 구현의 기준값) |
| `queries.json` | A(자연어, 판정 정답 = `세션id:턴번호`) · B(식별자) · partial(식별자 조각). 본문은 없다 |

## 실행

```bash
OUT=<저장소 밖 폴더>    # 예: $TEMP/session-search-bench
node tests/bench/session-search/extract.mjs --out $OUT --prose-full 1 [--since 2026-11-11] [--exclude <세션id,…>]
node tests/bench/session-search/embed.mjs   --out $OUT --server <llama-server> --model <bge-m3-q8_0.gguf> --dev Vulkan0 --ngl 99
node tests/bench/session-search/embed.mjs   --out $OUT --server <llama-server> --model <bge-m3-q8_0.gguf> --dev none --ngl 0 --sample 200 --tag cpu
node tests/bench/session-search/eval.mjs    --out $OUT [--b2 <희귀 식별자 목록 json>] [--kw-cap 20480] [--split 1] [--kw-fuse 0]
```

- 모델: `bge-m3` Q8_0 GGUF(634,553,760 바이트). 서버: 앱이 받아 둔 llama.cpp(`<app_local_data_dir>/llm/llama-b*/llama-server`).
- 포트는 `--port`(기본 18431). `--dev` 는 Windows 에서 외장 GPU 를 고정할 때(`llama-server --list-devices`).
- 메모리 측정(`Get-Process`)은 Windows 만 된다. 다른 OS 에서는 `idle`·`busy` 가 `null` 이다.
- 판정 정답은 2026-12-11 의 `answer` 기반 검색 상위 3건을 사람이 읽고 정한 것이라 **`answer` 쪽에 유리하게 치우쳐 있다.**
  Claude Code 가 오래된 기록을 지우므로(2026-12-14 에 가장 오래된 것 11-09) 시간이 지나면 정답 턴이 사라진다 —
  `eval.md` 머리의 "사라진 판정 정답" 수를 먼저 본다.
- B2(희귀 식별자)는 말뭉치에서 기계적으로 고른다(`rank.mjs` `pickRareIdentifiers`). 세션 내용이라 저장소에 목록을 두지 않는다.

## 결과

### 2026-12-11 (1차, 임시 폴더 스크립트)

턴 1,413 · `answer` 2.7MB · GPU(`-c 16384 -np 2 -b 8192 -ub 8192`) 36초 · 프로세스 3.3GB.
A 18건 중 정답이 색인에 있던 12건, 사람 판정 상위 3건 적중: 벡터 11 · 키워드(answer) 7 · RRF 1:1 10. B 6건은 `answer` 에 0건.

### 2026-12-14 (M0)

대상: mtime ≥ 2026-11-11, Claude 125 파일 + Codex 대화형 2 → 턴 1,804(프롬프트 10자 미만 381턴 포함).

키워드만(BM25, 토큰 쪼개기 켬, `--prose-full 1`). B 는 6건 중 정답이 본문에 있는 5건(`scheduleSizeResync` 는 코드 편집 ·
도구 결과에만 있어 어느 구성에도 없다). B2 는 1차 목록 12건.

| 키워드 본문 | 크기 | A h1/h3 | B h1/h3 | partial h3/h10 | B2 h1 |
|---|---|---|---|---|---|
| answer | 3.2MB | 5/7 | 0/0 | 1/1 | 12 |
| keyword 10KB | 9.9MB | 0/3 | 3/3 | 0/3 | 12 |
| **keyword 20KB** | 13.5MB | 0/3 | 3/4 | 1/3 | 12 |
| keyword 40KB | 16.4MB | 2/6 | 3/4 | 1/3 | 12 |

| 합친 순위(벡터=answer, 키워드=keyword 20KB) | A h1/h3/MRR | B h1/h3 | B2 h1/h3 |
|---|---|---|---|
| 1:0 (벡터만) | 7/10/0.708 | 0/0 | 3/6 |
| 3:1 | 3/9/0.491 | 0/0 | 7/7 |
| 1:1 | 4/8/0.543 | 1/3 | 7/11 |
| 0:1 (키워드만) | 0/3/0.199 | 3/4 | 12/12 |

임베딩 서버(`-c 2048 -np 1 -b 2048 -ub 2048`, RTX 5070 Ti Laptop · 24스레드):

| | 콜드(기동→첫 응답) | 유휴 WS/Private | 처리 후 WS | 턴/초 |
|---|---|---|---|---|
| GPU `-ngl 99 -dev Vulkan0` | 3.2~3.5초 | 603~638 / 721~744MB | 1.9GB | 35.8~38.2 |
| `-ngl 0 -dev Vulkan0` | 2.4초 | 598 / 420MB | 1.9GB | 12.3 (200턴) |
| `-ngl 0 -dev none`(순수 CPU) | 2.3초 | 539 / 353MB | 1.9GB | 0.8 (200턴) |

`answer` 토큰: 중앙 451 · p95 1,004 · 최대 1,305 — 2,048 초과 0, 실패 입력 0.
