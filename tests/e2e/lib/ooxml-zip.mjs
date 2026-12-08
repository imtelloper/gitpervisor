// e2e 용 최소 zip 쓰기 · 읽기 — Office(OOXML) 픽스처를 스위트 안에서 문자열로 만들어 묶고, 앱이 저장한 뒤 부품을 꺼내 바이트로 비교한다.
//
// 실제 Office 로 만든 이진 파일을 저장소에 넣지 않으려고 만들었다(작성자 이름 같은 메타데이터가 따라 들어간다).
// 쓰기는 STORE(무압축)만 — 그래야 "안 고친 항목은 압축 바이트 그대로"(DOCS/office-viewer-design.md「④」)를
// 원본 내용과 곧바로 맞대 볼 수 있다. 읽기는 앱이 다시 압축한 항목(deflate)도 푼다. zip64 · 암호는 다루지 않는다.
import { crc32, inflateRawSync } from "node:zlib";

/** entries: [이름, 내용(string | Buffer)][] — 순서 그대로 STORE 로 묶는다. */
export function ooxmlZipWrite(entries) {
  const locals = [];
  const centrals = [];
  let offset = 0;
  for (const [name, body] of entries) {
    const data = Buffer.isBuffer(body) ? body : Buffer.from(body, "utf8");
    const nameBuf = Buffer.from(name, "utf8");
    const crc = crc32(data) >>> 0;
    const local = Buffer.alloc(30);
    local.writeUInt32LE(0x04034b50, 0);
    local.writeUInt16LE(20, 4); // version needed
    local.writeUInt16LE(0x0800, 6); // UTF-8 이름
    local.writeUInt16LE(0, 8); // STORE
    local.writeUInt16LE(0, 10); // 시각 00:00
    local.writeUInt16LE(0x21, 12); // 날짜 1980-01-01
    local.writeUInt32LE(crc, 14);
    local.writeUInt32LE(data.length, 18);
    local.writeUInt32LE(data.length, 22);
    local.writeUInt16LE(nameBuf.length, 26);
    local.writeUInt16LE(0, 28);
    locals.push(local, nameBuf, data);

    const central = Buffer.alloc(46);
    central.writeUInt32LE(0x02014b50, 0);
    central.writeUInt16LE(20, 4); // version made by
    central.writeUInt16LE(20, 6);
    central.writeUInt16LE(0x0800, 8);
    central.writeUInt16LE(0, 10);
    central.writeUInt16LE(0, 12);
    central.writeUInt16LE(0x21, 14);
    central.writeUInt32LE(crc, 16);
    central.writeUInt32LE(data.length, 20);
    central.writeUInt32LE(data.length, 24);
    central.writeUInt16LE(nameBuf.length, 28);
    // extra · comment · disk · 속성 = 0
    central.writeUInt32LE(offset, 42);
    centrals.push(central, nameBuf);
    offset += 30 + nameBuf.length + data.length;
  }
  const cd = Buffer.concat(centrals);
  const eocd = Buffer.alloc(22);
  eocd.writeUInt32LE(0x06054b50, 0);
  eocd.writeUInt16LE(entries.length, 8);
  eocd.writeUInt16LE(entries.length, 10);
  eocd.writeUInt32LE(cd.length, 12);
  eocd.writeUInt32LE(offset, 16);
  return Buffer.concat([...locals, cd, eocd]);
}

/**
 * zip → 항목 배열(중앙 디렉터리 순서) `{ name, method, raw, data }`. raw = 압축된 바이트 그대로, data = 푼 내용.
 * 중앙 디렉터리의 크기를 쓴다(data descriptor 를 쓴 항목은 로컬 헤더 크기가 0 이다). 모르는 압축 방식이면 throw.
 */
export function ooxmlZipRead(buf) {
  let eocd = -1;
  for (let i = buf.length - 22; i >= Math.max(0, buf.length - 22 - 0xffff); i--) {
    if (buf.readUInt32LE(i) === 0x06054b50) {
      eocd = i;
      break;
    }
  }
  if (eocd < 0) throw new Error("zip: 끝 레코드(EOCD)가 없다");
  const count = buf.readUInt16LE(eocd + 10);
  let p = buf.readUInt32LE(eocd + 16);
  const out = [];
  for (let k = 0; k < count; k++) {
    if (buf.readUInt32LE(p) !== 0x02014b50) throw new Error(`zip: 중앙 디렉터리 ${k}번 서명이 틀리다`);
    const method = buf.readUInt16LE(p + 10);
    const csize = buf.readUInt32LE(p + 20);
    const nameLen = buf.readUInt16LE(p + 28);
    const extraLen = buf.readUInt16LE(p + 30);
    const commentLen = buf.readUInt16LE(p + 32);
    const localAt = buf.readUInt32LE(p + 42);
    const name = buf.subarray(p + 46, p + 46 + nameLen).toString("utf8");
    p += 46 + nameLen + extraLen + commentLen;
    if (buf.readUInt32LE(localAt) !== 0x04034b50) throw new Error(`zip: ${name} 로컬 헤더 서명이 틀리다`);
    const dataAt = localAt + 30 + buf.readUInt16LE(localAt + 26) + buf.readUInt16LE(localAt + 28);
    const raw = buf.subarray(dataAt, dataAt + csize);
    let data;
    if (method === 0) data = raw;
    else if (method === 8) data = inflateRawSync(raw);
    else throw new Error(`zip: ${name} 압축 방식 ${method} 은 모른다`);
    out.push({ name, method, raw, data });
  }
  return out;
}
