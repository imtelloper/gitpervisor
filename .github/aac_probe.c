// macOS 의 AudioConverter 가 우리 설정을 하나씩 받아 주는지와, 풀린 소리가 몇 표본 늦는지 잰다.
#include <AudioToolbox/AudioToolbox.h>
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/wait.h>
#include <unistd.h>
#define N 48000
#define NO_MORE 'more'
static const char *fcc(OSStatus s) {
  static char b[8][16]; static int k; char *o = b[k = (k + 1) % 8]; unsigned u = (unsigned)s;
  int ok = 1; for (int i = 0; i < 4; i++) { unsigned c = (u >> (24 - 8 * i)) & 255; if (c < 32 || c > 126) ok = 0; }
  if (s && ok) snprintf(o, 16, "'%c%c%c%c'", u >> 24, (u >> 16) & 255, (u >> 8) & 255, u & 255); else snprintf(o, 16, "%d", (int)s);
  return o;
}
typedef struct { const unsigned char *p; size_t left, packet; UInt32 ch; AudioStreamPacketDescription d; int last; } In;
static OSStatus supply(AudioConverterRef c, UInt32 *n, AudioBufferList *l, AudioStreamPacketDescription **d, void *u) {
  In *in = u; UInt32 k = (UInt32)(in->left / in->packet); if (k > *n) k = *n; *n = k;
  l->mBuffers[0].mNumberChannels = in->ch; l->mBuffers[0].mDataByteSize = (UInt32)(k * in->packet); l->mBuffers[0].mData = (void *)in->p;
  in->p += k * in->packet; in->left -= k * in->packet;
  if (!k) return in->last ? 0 : NO_MORE;
  if (d) *d = &in->d;
  return 0;
}
static AudioStreamBasicDescription pcm(double r, UInt32 c) { AudioStreamBasicDescription a = {r, kAudioFormatLinearPCM, kAudioFormatFlagsNativeFloatPacked, 4 * c, 1, 4 * c, c, 32, 0}; return a; }
static AudioStreamBasicDescription aac(UInt32 f, double r, UInt32 c, UInt32 unit) { AudioStreamBasicDescription a = {r, f, 0, 0, unit, 0, c, 0, 0}; return a; }
static size_t desc(unsigned char *o, unsigned char tag, const unsigned char *a, size_t n, const unsigned char *b, size_t m) {
  size_t l = n + m; o[0] = tag; o[1] = 0x80 | (l >> 21); o[2] = 0x80 | (l >> 14); o[3] = 0x80 | (l >> 7); o[4] = l & 0x7f;
  memcpy(o + 5, a, n); memcpy(o + 5 + n, b, m); return 5 + l;
}
static size_t es(unsigned char *o, const unsigned char *asc, size_t n) {
  unsigned char d5[64], d4[128], in[256], dec[13] = {0x40, 5 << 2 | 1}, z[3] = {0}, two[1] = {2};
  size_t a = desc(d5, 5, asc, n, 0, 0), b = desc(d4, 4, dec, 13, d5, a); memcpy(in, d4, b); b += desc(in + b, 6, two, 1, 0, 0);
  return desc(o, 3, z, 3, in, b);
}
static float src[2][N]; static unsigned char unit[256][4096]; static size_t ulen[256]; static int units;
static float out[2][N * 3]; static int got;
static void decode_(const char *name, const unsigned char *cookie, size_t cl, int method, int info, UInt32 ch, int perunit) {
  AudioConverterRef c = 0; AudioStreamBasicDescription f = aac(kAudioFormatMPEG4AAC, 48000, ch, 1024), t = pcm(48000, ch);
  OSStatus s = AudioConverterNew(&f, &t, &c); printf("  [%s] new=%s", name, fcc(s)); if (s) { puts(""); return; }
  if (cl) printf(" cookie=%s", fcc(AudioConverterSetProperty(c, kAudioConverterDecompressionMagicCookie, (UInt32)cl, cookie)));
  UInt32 m = 99, z = 4; s = AudioConverterGetProperty(c, kAudioConverterPrimeMethod, &z, &m); printf(" method(get)=%s:%u", fcc(s), m);
  AudioConverterPrimeInfo pi = {9999, 9999}; z = sizeof pi; s = AudioConverterGetProperty(c, kAudioConverterPrimeInfo, &z, &pi); printf(" info(get)=%s:%u,%u", fcc(s), pi.leadingFrames, pi.trailingFrames);
  UInt32 size = 0; Boolean w = 0; s = AudioConverterGetPropertyInfo(c, kAudioConverterPrimeMethod, &size, &w); printf(" method(writable)=%s:%d", fcc(s), w);
  if (method >= 0) { m = method; printf(" method(set %d)=%s", method, fcc(AudioConverterSetProperty(c, kAudioConverterPrimeMethod, 4, &m))); }
  if (info) { pi.leadingFrames = pi.trailingFrames = 0; printf(" info(set 0)=%s", fcc(AudioConverterSetProperty(c, kAudioConverterPrimeInfo, sizeof pi, &pi))); }
  got = 0; int first = -1; static float room[2 * 4096]; OSStatus bad = 0;
  for (int k = 0; k <= units; k++) {
    In in = {k < units ? unit[k] : 0, k < units ? ulen[k] : 0, k < units ? ulen[k] : 1, ch, {0, 0, k < units ? (UInt32)ulen[k] : 0}, k == units};
    for (int guard = 0; guard < 100; guard++) {
      UInt32 n = 2048; AudioBufferList l = {1, {{ch, (UInt32)(n * 4 * ch), room}}}; AudioStreamPacketDescription d;
      s = AudioConverterFillComplexBuffer(c, supply, &in, &n, &l, &d);
      if (n && first < 0) first = k;
      for (UInt32 i = 0; i < n && got < N * 3; i++, got++) for (UInt32 q = 0; q < ch; q++) out[q][got] = room[i * ch + q];
      if (s == NO_MORE || (!s && !n)) break;
      if (s) { bad = s; break; }
    }
    if (bad) break;
  }
  double best = 1e30; int at = -1; double e = 0; for (int i = 0; i < 16384; i++) e += src[0][8192 + i] * src[0][8192 + i];
  for (int d = 0; d < 6000 && d + 8192 + 16384 < got; d++) { double x = 0; for (int i = 0; i < 16384; i += 3) { double v = out[0][d + 8192 + i] - src[0][8192 + i]; x += v * v; } if (x < best) best = x, at = d; }
  printf("\n      첫 출력 유닛=%d 표본=%d(유닛×1024=%d) 오류=%s 늦음=%d 거리=%.4f\n", first, got, units * 1024, fcc(bad), at, best * 3 / e);
  AudioConverterDispose(c);
}
// 하나가 죽어도 나머지를 재려고 자식 프로세스에서 돌린다
static void decode(const char *name, const unsigned char *cookie, size_t cl, int method, int info, UInt32 ch, int perunit) {
  if (!fork()) { decode_(name, cookie, cl, method, info, ch, perunit); _exit(0); }
  int st = 0; wait(&st); if (WIFSIGNALED(st)) printf("\n      !! 신호 %d 로 죽음\n", WTERMSIG(st));
}
int main(void) {
  setbuf(stdout, 0);
  for (UInt32 ch = 1; ch <= 2; ch++) {
    unsigned sd = 1; float lv[2] = {0}; for (int i = 0; i < N; i++) for (int q = 0; q < 2; q++) { sd = sd * 1664525 + 1013904223; lv[q] += (((sd >> 16) / 32768.0f - 1) - lv[q]) * 0.25f; src[q][i] = lv[q]; }
    AudioConverterRef c = 0; AudioStreamBasicDescription f = pcm(48000, ch), t = aac(kAudioFormatMPEG4AAC, 48000, ch, 1024);
    OSStatus s = AudioConverterNew(&f, &t, &c); printf("채널 %u 인코더 new=%s", ch, fcc(s)); if (s) { puts(""); continue; }
    UInt32 br = 96000 * ch, z = 4, mx = 0; printf(" bitrate=%s", fcc(AudioConverterSetProperty(c, kAudioConverterEncodeBitRate, 4, &br)));
    AudioConverterGetProperty(c, kAudioConverterPropertyMaximumOutputPacketSize, &z, &mx); AudioConverterPrimeInfo pi = {0}; z = sizeof pi; AudioConverterGetProperty(c, kAudioConverterPrimeInfo, &z, &pi);
    unsigned char ck[512]; UInt32 cz = sizeof ck; s = AudioConverterGetProperty(c, kAudioConverterCompressionMagicCookie, &cz, ck); printf(" max=%u prime=%u,%u cookie=%s:", mx, pi.leadingFrames, pi.trailingFrames, fcc(s)); for (UInt32 i = 0; !s && i < cz; i++) printf("%02x", ck[i]); puts("");
    static float il[N * 2]; for (int i = 0; i < N; i++) for (UInt32 q = 0; q < ch; q++) il[i * ch + q] = src[q][i];
    In in = {(unsigned char *)il, sizeof(float) * N * ch, 4 * ch, ch, {0}, 1}; units = 0;
    while (units < 256) { UInt32 n = 1; AudioBufferList l = {1, {{ch, 4096, unit[units]}}}; AudioStreamPacketDescription d = {0}; s = AudioConverterFillComplexBuffer(c, supply, &in, &n, &l, &d); if (s || !n) break; ulen[units++] = l.mBuffers[0].mDataByteSize; }
    printf("  유닛 %d 개, 끝 상태 %s\n", units, fcc(s)); AudioConverterDispose(c);
    unsigned char asc[2] = {0x11, (unsigned char)(0x80 | ch << 3)}, e[256]; size_t el = es(e, asc, 2);
    decode("우리 cookie + 방법 None + 정보 0", e, el, 2, 1, ch, 1); decode("우리 cookie + 정보 0", e, el, -1, 1, ch, 1); decode("우리 cookie 만", e, el, -1, 0, ch, 1);
    decode("우리 cookie + 방법 Pre", e, el, 0, 0, ch, 1); decode("macOS cookie 만", ck, cz, -1, 0, ch, 1); decode("asc 를 cookie 로", asc, 2, -1, 0, ch, 1); decode("cookie 없이", 0, 0, -1, 0, ch, 1);
  }
  // 다른 형식: 만들기만 해 본다
  struct { const char *n; UInt32 f; double r; UInt32 c, u; unsigned char a[5]; size_t l; } v[] = {
    {"LC 44.1k 2", kAudioFormatMPEG4AAC, 44100, 2, 1024, {0x12, 0x10}, 2}, {"LC 48k 5.1", kAudioFormatMPEG4AAC, 48000, 6, 1024, {0x11, 0xB0}, 2},
    {"HE 48k(24k) 2", kAudioFormatMPEG4AAC_HE, 48000, 2, 2048, {0x2B, 0x11, 0x88, 0x00}, 4}, {"HEv2 48k(24k) 2", kAudioFormatMPEG4AAC_HE_V2, 48000, 2, 2048, {0xEB, 0x09, 0x88, 0x00}, 4}};
  for (int i = 0; i < 4; i++) {
    if (fork()) { int st = 0; wait(&st); if (WIFSIGNALED(st)) printf("\n      !! 신호 %d 로 죽음\n", WTERMSIG(st)); continue; }
    AudioConverterRef c = 0; AudioStreamBasicDescription f = aac(v[i].f, v[i].r, v[i].c, v[i].u), t = pcm(v[i].r, v[i].c); OSStatus s = AudioConverterNew(&f, &t, &c); printf("%s new=%s", v[i].n, fcc(s)); if (s) { puts(""); _exit(0); }
    unsigned char e[256]; size_t el = es(e, v[i].a, v[i].l); printf(" cookie=%s", fcc(AudioConverterSetProperty(c, kAudioConverterDecompressionMagicCookie, (UInt32)el, e)));
    UInt32 lay[8] = {kAudioChannelLayoutTag_MPEG_5_1_A}, m = 2; if (v[i].c == 6) printf(" 배치=%s", fcc(AudioConverterSetProperty(c, kAudioConverterOutputChannelLayout, 32, lay)));
    printf(" 방법=%s\n", fcc(AudioConverterSetProperty(c, kAudioConverterPrimeMethod, 4, &m))); _exit(0);
  }
  return 0;
}
