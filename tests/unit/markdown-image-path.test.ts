// 마크다운 이미지 주소 풀기 — 2026-12-28 `./images/001/phases.png` 가 앱 주소 기준으로 풀려 깨진 그림으로 보였다.
import assert from "node:assert/strict";
import { test } from "node:test";

import { resolveMarkdownImagePath } from "../../src/lib/markdown-image-path.ts";

const DOC = "게임기술/전투연출/001-폭발전응축.md";

test("문서가 있는 폴더를 기준으로 푼다", () => {
  assert.equal(resolveMarkdownImagePath(DOC, "./images/001/phases.png"), "게임기술/전투연출/images/001/phases.png");
  assert.equal(resolveMarkdownImagePath(DOC, "../공용/a.png"), "게임기술/공용/a.png");
  assert.equal(resolveMarkdownImagePath("README.md", "logo.svg"), "logo.svg");
  assert.equal(resolveMarkdownImagePath(DOC, "/assets/a.png"), "assets/a.png");
});

test("퍼센트 인코딩 · 역슬래시 · 쿼리를 디스크의 이름으로 되돌린다", () => {
  assert.equal(resolveMarkdownImagePath("a/b.md", encodeURI("그림 1.png")), "a/그림 1.png");
  assert.equal(resolveMarkdownImagePath("a/b.md", "img%5Cx.png"), "a/img/x.png");
  assert.equal(resolveMarkdownImagePath("a/b.md", "x.png?raw=true#l"), "a/x.png");
  assert.equal(resolveMarkdownImagePath("a/b.md", "c%23.png"), "a/c#.png");
  assert.equal(resolveMarkdownImagePath("a/b.md", "50%zz.png"), "a/50%zz.png");
});

test("파일이 아닌 주소와 프로젝트 밖은 풀지 않는다", () => {
  for (const src of ["https://a.com/x.png", "data:image/png;base64,AA", "//a.com/x.png", "", "#top", "../../../x.png", "..%2F..%2F..%2Fx.png"])
    assert.equal(resolveMarkdownImagePath(DOC, src), null, src);
});
