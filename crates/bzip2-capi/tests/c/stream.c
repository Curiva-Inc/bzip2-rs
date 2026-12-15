/* Low-level stream API: 1-byte windows, flush, parameter errors, state/back-pointer checks. */
#include "common.h"

static void totals(const char *tag, const bz_stream *s)
{
   printf("%s totals in=%u/%u out=%u/%u\n", tag, s->total_in_hi32, s->total_in_lo32,
          s->total_out_hi32, s->total_out_lo32);
}

int main(void)
{
   size_t n = 250000, zn = 0, ip = 0, on = 0, zp = 0;
   unsigned char *src = gen(n, 7), *z = malloc(n * 2 + 1000), *out = malloc(n + 10);
   bz_stream s, t;
   int r;
   long calls = 0, finish_ok = 0;

   /* ---- parameter errors */
   memset(&s, 0, sizeof s);
   printf("init NULL %d\n", BZ2_bzCompressInit(NULL, 1, 0, 0));
   printf("init bs0 %d bs10 %d wf251 %d wf-1 %d\n", BZ2_bzCompressInit(&s, 0, 0, 0),
          BZ2_bzCompressInit(&s, 10, 0, 0), BZ2_bzCompressInit(&s, 1, 0, 251), BZ2_bzCompressInit(&s, 1, 0, -1));
   printf("dinit NULL %d small2 %d verb5 %d verb-1 %d\n", BZ2_bzDecompressInit(NULL, 0, 0),
          BZ2_bzDecompressInit(&s, 0, 2), BZ2_bzDecompressInit(&s, 5, 0), BZ2_bzDecompressInit(&s, -1, 0));
   printf("compress NULL %d decompress NULL %d end NULL %d %d\n", BZ2_bzCompress(NULL, BZ_RUN),
          BZ2_bzDecompress(NULL), BZ2_bzCompressEnd(NULL), BZ2_bzDecompressEnd(NULL));
   memset(&s, 0, sizeof s);
   printf("no-state compress %d decompress %d end %d %d\n", BZ2_bzCompress(&s, BZ_RUN), BZ2_bzDecompress(&s),
          BZ2_bzCompressEnd(&s), BZ2_bzDecompressEnd(&s));

   /* ---- compress, 1-byte in and out windows */
   memset(&s, 0, sizeof s);
   r = BZ2_bzCompressInit(&s, 1, 0, 0);
   printf("init %d state=%s alloc=%s free=%s\n", r, s.state ? "set" : "null", s.bzalloc ? "set" : "null",
          s.bzfree ? "set" : "null");
   t = s; /* a copy: s->strm != &t */
   printf("copy compress %d end %d\n", BZ2_bzCompress(&t, BZ_RUN), BZ2_bzCompressEnd(&t));
   printf("bad action %d\n", BZ2_bzCompress(&s, 7));
   while (ip < n) {
      char ob;
      s.next_in = (char *)src + ip; s.avail_in = 1;
      s.next_out = &ob; s.avail_out = 1;
      r = BZ2_bzCompress(&s, BZ_RUN);
      calls++;
      if (r != BZ_RUN_OK) { printf("run r=%d at %zu\n", r, ip); break; }
      if (s.avail_out == 0) z[zn++] = (unsigned char)ob;
      ip += 1 - s.avail_in;
   }
   printf("run phase calls=%ld in=%zu out=%zu\n", calls, ip, zn);
   totals("run", &s);
   for (;;) {
      char ob;
      s.next_in = NULL; s.avail_in = 0;
      s.next_out = &ob; s.avail_out = 1;
      r = BZ2_bzCompress(&s, BZ_FINISH);
      if (s.avail_out == 0) z[zn++] = (unsigned char)ob;
      if (r == BZ_STREAM_END) break;
      if (r != BZ_FINISH_OK) { printf("finish r=%d\n", r); break; }
      if (finish_ok++ == 0) {
         s.avail_in = 0;
         printf("run after finish %d\n", BZ2_bzCompress(&s, BZ_RUN));
      }
   }
   printf("finish_ok=%ld zn=%zu hash=%llx\n", finish_ok, zn, fnv(z, zn));
   totals("finish", &s);
   printf("after end: compress %d\n", BZ2_bzCompress(&s, BZ_FINISH));
   printf("end %d state=%s end again %d compress %d\n", BZ2_bzCompressEnd(&s), s.state ? "set" : "null",
          BZ2_bzCompressEnd(&s), BZ2_bzCompress(&s, BZ_RUN));

   /* ---- decompress, 1-byte windows */
   memset(&s, 0, sizeof s);
   printf("dinit %d\n", BZ2_bzDecompressInit(&s, 0, 0));
   t = s;
   printf("copy decompress %d dend %d\n", BZ2_bzDecompress(&t), BZ2_bzDecompressEnd(&t));
   calls = 0;
   for (;;) {
      char ob;
      s.next_in = zp < zn ? (char *)z + zp : NULL; s.avail_in = zp < zn ? 1 : 0;
      s.next_out = &ob; s.avail_out = 1;
      r = BZ2_bzDecompress(&s);
      calls++;
      if (zp < zn) zp += 1 - s.avail_in;
      if (s.avail_out == 0) out[on++] = (unsigned char)ob;
      if (r == BZ_STREAM_END) break;
      if (r != BZ_OK) { printf("dec r=%d\n", r); break; }
      if (zp >= zn && s.avail_out == 1) { printf("stall\n"); break; }
   }
   printf("decompress r=%d calls=%ld zp=%zu on=%zu same=%d\n", r, calls, zp, on, on == n && !memcmp(out, src, n));
   totals("dec", &s);
   printf("after stream end: %d\n", BZ2_bzDecompress(&s));
   printf("dend %d again %d\n", BZ2_bzDecompressEnd(&s), BZ2_bzDecompressEnd(&s));

   /* ---- flush */
   {
      unsigned char fz[4000], back[100];
      size_t fn = 0;
      const char *msg = "hello flush world";
      memset(&s, 0, sizeof s);
      BZ2_bzCompressInit(&s, 9, 0, 30);
      s.next_in = (char *)msg; s.avail_in = (unsigned)strlen(msg);
      s.next_out = (char *)fz; s.avail_out = sizeof fz;
      r = BZ2_bzCompress(&s, BZ_RUN);
      printf("flush: run %d avail_in=%u\n", r, s.avail_in);
      r = BZ2_bzCompress(&s, BZ_FLUSH);
      printf("flush: flush %d out=%u\n", r, (unsigned)(sizeof fz - s.avail_out));
      r = BZ2_bzCompress(&s, BZ_FINISH);
      fn = sizeof fz - s.avail_out;
      printf("flush: finish %d total out=%zu hash=%llx\n", r, fn, fnv(fz, fn));
      BZ2_bzCompressEnd(&s);
      memset(&s, 0, sizeof s);
      BZ2_bzDecompressInit(&s, 0, 1);
      s.next_in = (char *)fz; s.avail_in = (unsigned)fn;
      s.next_out = (char *)back; s.avail_out = sizeof back;
      r = BZ2_bzDecompress(&s);
      printf("flush: decompress(small) %d %.*s\n", r, (int)(sizeof back - s.avail_out), back);
      BZ2_bzDecompressEnd(&s);
   }

   /* ---- bad data */
   {
      char bad[] = "this is certainly not bzip2 data";
      char o[100];
      memset(&s, 0, sizeof s);
      BZ2_bzDecompressInit(&s, 0, 0);
      s.next_in = bad; s.avail_in = sizeof bad; s.next_out = o; s.avail_out = sizeof o;
      printf("bad magic %d\n", BZ2_bzDecompress(&s));
      BZ2_bzDecompressEnd(&s);
      z[zn / 2] ^= 0x10;
      memset(&s, 0, sizeof s);
      BZ2_bzDecompressInit(&s, 0, 0);
      s.next_in = (char *)z; s.avail_in = (unsigned)zn; s.next_out = (char *)out; s.avail_out = (unsigned)n + 10;
      printf("corrupt %d\n", BZ2_bzDecompress(&s));
      BZ2_bzDecompressEnd(&s);
   }
   return 0;
}
