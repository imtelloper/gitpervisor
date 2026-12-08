// 원격 zip 이름 고르기 단위 테스트 — `npm run test:unit`.

import assert from "node:assert/strict";
import { test } from "node:test";

import { fmZipName } from "../../src/lib/fm-paths.ts";

const file = (name: string) => ({ name, kind: "file" });
const dir = (name: string) => ({ name, kind: "dir" });

test("하나 — 파일은 마지막 확장자를 떼고, 폴더 · 점으로 시작하는 파일은 그대로", () => {
  assert.equal(fmZipName("unix", "/home/me", [file("report.pdf")], []), "report.zip");
  assert.equal(fmZipName("unix", "/home/me", [file("logs.tar.gz")], []), "logs.tar.zip");
  assert.equal(fmZipName("unix", "/home/me", [file("Makefile")], []), "Makefile.zip");
  assert.equal(fmZipName("unix", "/home/me", [file(".env")], []), ".env.zip");
  assert.equal(fmZipName("windows", "C:\\Users", [dir("my.project")], []), "my.project.zip");
});

test("여럿 — 지금 폴더 이름, 루트면 archive", () => {
  assert.equal(fmZipName("windows", "C:\\Users\\me\\Docs", [file("a"), dir("b")], []), "Docs.zip");
  assert.equal(fmZipName("windows", "C:\\", [file("a"), file("b")], []), "archive.zip");
  assert.equal(fmZipName("unix", "/srv/data/", [file("a"), file("b")], []), "data.zip");
  assert.equal(fmZipName("unix", "/", [file("a"), file("b")], []), "archive.zip");
});

test("겹치면 (1), (2) … — windows 는 대소문자 무시, unix 는 구분", () => {
  assert.equal(fmZipName("unix", "/x", [file("a.txt")], ["a.zip", "a (1).zip"]), "a (2).zip");
  assert.equal(fmZipName("windows", "C:\\x", [file("a.txt")], ["A.ZIP"]), "a (1).zip");
  assert.equal(fmZipName("unix", "/x", [file("a.txt")], ["A.ZIP"]), "a.zip");
});
