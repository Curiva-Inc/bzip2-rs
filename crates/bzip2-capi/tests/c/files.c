/* The FILE* API (BZ2_bzReadOpen ... BZ2_bzWriteClose64) and the zlib-style wrappers (bzopen ... bzerror). */
#include "common.h"
#include <fcntl.h>
#include <unistd.h>

static const char *dir;
static char path[1024];

static const char *P(const char *name)
{
   snprintf(path, sizeof path, "%s/%s", dir, name);
   return path;
}

/* writes `data` as one bzip2 stream to f with BZ2_bzWrite in chunks; prints the close64 results */
static void write_stream(FILE *f, const unsigned char *data, size_t n, size_t chunk, int bs)
{
   int e = 0;
   size_t i;
   unsigned lo_in = 99, hi_in = 99, lo_out = 99, hi_out = 99;
   void *b = BZ2_bzWriteOpen(&e, f, bs, 0, 0);
   printf("  writeopen %d %s\n", e, b ? "handle" : "NULL");
   for (i = 0; i < n; i += chunk) {
      size_t m = n - i < chunk ? n - i : chunk;
      BZ2_bzWrite(&e, b, (void *)(data + i), (int)m);
      if (e != BZ_OK) { printf("  write err %d at %zu\n", e, i); break; }
   }
   BZ2_bzWriteClose64(&e, b, 0, &lo_in, &hi_in, &lo_out, &hi_out);
   printf("  writeclose64 %d in=%u/%u out=%u/%u\n", e, hi_in, lo_in, hi_out, lo_out);
}

static unsigned char *slurp(FILE *f, size_t *n)
{
   unsigned char *p = malloc(1 << 20);
   fflush(f); rewind(f);
   *n = fread(p, 1, 1 << 20, f);
   rewind(f);
   return p;
}

int main(int argc, char **argv)
{
   int e, k, calls;
   size_t n = 200000, got, zn;
   unsigned char *src = gen(n, 11), *buf = malloc(n + 100), *z;
   FILE *f;
   void *b, *unused;
   int nUnused;
   unsigned lo = 7, hi = 7;

   if (argc < 2) return 2;
   dir = argv[1];

   printf("-- open parameter errors\n");
   f = tmpfile();
   e = 123; b = BZ2_bzWriteOpen(&e, NULL, 5, 0, 0); printf("f NULL %d %d\n", e, b == NULL);
   e = 123; b = BZ2_bzWriteOpen(&e, f, 0, 0, 0); printf("bs0 %d %d\n", e, b == NULL);
   e = 123; b = BZ2_bzWriteOpen(&e, f, 10, 0, 0); printf("bs10 %d %d\n", e, b == NULL);
   e = 123; b = BZ2_bzWriteOpen(&e, f, 5, 0, 251); printf("wf251 %d %d\n", e, b == NULL);
   e = 123; b = BZ2_bzWriteOpen(&e, f, 5, 5, 0); printf("verb5 %d %d\n", e, b == NULL);
   b = BZ2_bzWriteOpen(NULL, f, 0, 0, 0); printf("NULL bzerror %d\n", b == NULL);
   e = 123; b = BZ2_bzReadOpen(&e, NULL, 0, 0, NULL, 0); printf("r f NULL %d %d\n", e, b == NULL);
   e = 123; b = BZ2_bzReadOpen(&e, f, 0, 2, NULL, 0); printf("r small2 %d %d\n", e, b == NULL);
   e = 123; b = BZ2_bzReadOpen(&e, f, 5, 0, NULL, 0); printf("r verb5 %d %d\n", e, b == NULL);
   e = 123; b = BZ2_bzReadOpen(&e, f, 0, 0, NULL, 3); printf("r unused NULL,3 %d %d\n", e, b == NULL);
   e = 123; b = BZ2_bzReadOpen(&e, f, 0, 0, buf, 5001); printf("r unused 5001 %d %d\n", e, b == NULL);
   e = 123; b = BZ2_bzReadOpen(&e, f, 0, 0, buf, -1); printf("r unused -1 %d %d\n", e, b == NULL);
   fclose(f);

   printf("-- write and read back\n");
   f = tmpfile();
   write_stream(f, src, n, 777, 5);
   z = slurp(f, &zn);
   printf("file size %zu hash %llx\n", zn, fnv(z, zn));
   b = BZ2_bzReadOpen(&e, f, 0, 0, NULL, 0);
   printf("readopen %d\n", e);
   BZ2_bzReadGetUnused(&e, b, &unused, &nUnused); printf("getunused before end %d\n", e);
   BZ2_bzWrite(&e, b, buf, 10); printf("write on read handle %d\n", e);
   BZ2_bzWriteClose(&e, b, 0, &lo, &hi); printf("writeclose on read handle %d (out params %u %u)\n", e, lo, hi);
   got = 0; calls = 0;
   for (;;) {
      int r = BZ2_bzRead(&e, b, buf + got, 1000);
      calls++;
      got += (size_t)r;
      if (e != BZ_OK) break;
   }
   printf("read end err=%d calls=%d got=%zu same=%d\n", e, calls, got, got == n && !memcmp(buf, src, n));
   BZ2_bzReadGetUnused(&e, b, &unused, &nUnused); printf("getunused after end %d n=%d\n", e, nUnused);
   printf("read after end %d", BZ2_bzRead(&e, b, buf, 10)); printf(" err=%d\n", e);
   BZ2_bzReadGetUnused(&e, b, NULL, &nUnused); printf("getunused NULL arg %d\n", e);
   BZ2_bzReadGetUnused(&e, NULL, &unused, &nUnused); printf("getunused NULL handle %d\n", e);
   BZ2_bzRead(&e, b, NULL, 10); printf("read NULL buf %d\n", e);
   BZ2_bzRead(&e, b, buf, -1); printf("read len -1 %d\n", e);
   BZ2_bzRead(&e, NULL, buf, 10); printf("read NULL handle %d\n", e);
   BZ2_bzReadClose(&e, b); printf("readclose %d\n", e);
   BZ2_bzReadClose(&e, NULL); printf("readclose NULL %d\n", e);
   BZ2_bzWriteClose64(&e, NULL, 0, NULL, NULL, NULL, NULL); printf("writeclose64 NULL %d\n", e);
   fclose(f);

   printf("-- read sizes (small mode, 1 byte, len 0)\n");
   for (k = 0; k < 3; k++) {
      int chunk = k == 0 ? 1 : (k == 1 ? 4999 : 100000), small = k & 1;
      size_t cap = k == 0 ? 3000 : n;
      f = tmpfile();
      fwrite(z, 1, zn, f);
      rewind(f);
      b = BZ2_bzReadOpen(&e, f, 0, small, NULL, 0);
      printf("len0 read %d", BZ2_bzRead(&e, b, buf, 0)); printf(" err=%d\n", e);
      got = 0; calls = 0;
      while (got < cap) {
         int want = chunk;
         int r;
         if ((size_t)want > cap - got) want = (int)(cap - got);
         r = BZ2_bzRead(&e, b, buf + got, want);
         calls++;
         got += (size_t)r;
         if (e != BZ_OK) break;
      }
      printf("chunk=%d small=%d err=%d calls=%d got=%zu same=%d\n", chunk, small, e, calls, got, !memcmp(buf, src, got));
      BZ2_bzReadClose(&e, b);
      fclose(f);
   }

   printf("-- trailing data and concatenated streams\n");
   {
      size_t n1 = 3000, n2 = 5000;
      unsigned char *a = gen(n1, 1), *c = gen(n2, 2), *s1, *s2;
      size_t l1, l2;
      FILE *t = tmpfile();
      write_stream(t, a, n1, 500, 3);
      s1 = slurp(t, &l1);
      fclose(t);
      t = tmpfile();
      write_stream(t, c, n2, 500, 3);
      s2 = slurp(t, &l2);
      fclose(t);
      t = tmpfile();
      fwrite(s1, 1, l1, t); fwrite(s2, 1, l2, t); fwrite("TRAILER-DATA", 1, 12, t);
      rewind(t);
      b = BZ2_bzReadOpen(&e, t, 0, 0, NULL, 0);
      got = (size_t)BZ2_bzRead(&e, b, buf, (int)n1 + 100);
      printf("stream1 err=%d got=%zu same=%d\n", e, got, !memcmp(buf, a, n1));
      BZ2_bzReadGetUnused(&e, b, &unused, &nUnused);
      printf("unused err=%d n=%d (expected %zu) hash=%llx\n", e, nUnused, l2 + 12, fnv(unused, (size_t)nUnused));
      {
         unsigned char keep[5000];
         memcpy(keep, unused, (size_t)nUnused);
         BZ2_bzReadClose(&e, b);
         b = BZ2_bzReadOpen(&e, t, 0, 0, keep, nUnused);
         printf("reopen with unused %d\n", e);
         got = (size_t)BZ2_bzRead(&e, b, buf, (int)n2 + 100);
         printf("stream2 err=%d got=%zu same=%d\n", e, got, !memcmp(buf, c, n2));
         BZ2_bzReadGetUnused(&e, b, &unused, &nUnused);
         printf("unused err=%d n=%d text=%.*s\n", e, nUnused, nUnused, (char *)unused);
         BZ2_bzReadClose(&e, b);
      }
      fclose(t);
   }

   printf("-- bad files\n");
   {
      FILE *t = tmpfile();
      b = BZ2_bzReadOpen(&e, t, 0, 0, NULL, 0);
      got = (size_t)BZ2_bzRead(&e, b, buf, 10);
      printf("empty file err=%d got=%zu\n", e, got);
      BZ2_bzReadClose(&e, b); fclose(t);

      t = tmpfile(); fwrite(z, 1, zn / 2, t); rewind(t);
      b = BZ2_bzReadOpen(&e, t, 0, 0, NULL, 0);
      for (;;) { BZ2_bzRead(&e, b, buf, 4000); if (e != BZ_OK) break; }
      printf("truncated err=%d\n", e);
      BZ2_bzReadClose(&e, b); fclose(t);

      t = tmpfile(); fwrite("this is not a bzip2 file, not at all", 1, 36, t); rewind(t);
      b = BZ2_bzReadOpen(&e, t, 0, 0, NULL, 0);
      BZ2_bzRead(&e, b, buf, 100);
      printf("garbage err=%d\n", e);
      BZ2_bzReadClose(&e, b); fclose(t);

      t = tmpfile(); z[zn / 2] ^= 0x40; fwrite(z, 1, zn, t); rewind(t); z[zn / 2] ^= 0x40;
      b = BZ2_bzReadOpen(&e, t, 0, 0, NULL, 0);
      for (;;) { BZ2_bzRead(&e, b, buf, 4000); if (e != BZ_OK) break; }
      printf("corrupt err=%d\n", e);
      BZ2_bzReadClose(&e, b); fclose(t);

      /* write handle on a read-only stream: IO_ERROR, and close keeps failing like the C */
      f = fopen(P("ro.bin"), "w"); fclose(f);
      f = fopen(P("ro.bin"), "r");
      b = BZ2_bzWriteOpen(&e, f, 1, 0, 0);
      printf("ro writeopen %d\n", e);
      { unsigned char *r = rnd(150000, 5); BZ2_bzWrite(&e, b, r, 150000); printf("ro write %d\n", e); free(r); }
      BZ2_bzWriteClose(&e, b, 0, &lo, &hi); printf("ro writeclose %d\n", e);
      BZ2_bzWriteClose(&e, b, 1, &lo, &hi); printf("ro writeclose abandon %d\n", e);
      fclose(f);
      /* abandon on a healthy handle */
      t = tmpfile();
      b = BZ2_bzWriteOpen(&e, t, 9, 0, 0);
      BZ2_bzWrite(&e, b, src, 1000);
      BZ2_bzWriteClose(&e, b, 1, &lo, &hi); printf("abandon %d in=%u out=%u size=%ld\n", e, lo, hi, (fflush(t), ftell(t)));
      fclose(t);
   }

   printf("-- bzopen family\n");
   {
      void *w = BZ2_bzopen(P("a.bz2"), "w9");
      int r, total = 0;
      printf("open w9 %s\n", w ? "ok" : "NULL");
      printf("bzwrite %d\n", BZ2_bzwrite(w, src, (int)n));
      { int en; const char *m = BZ2_bzerror(w, &en); printf("bzerror after good write %s %d\n", m, en); }
      printf("bzflush %d\n", BZ2_bzflush(w));
      BZ2_bzclose(w);
      w = BZ2_bzopen(P("err.bz2"), "w");
      printf("bzwrite len -1 %d\n", BZ2_bzwrite(w, src, -1));
      { int en; const char *m = BZ2_bzerror(w, &en); printf("bzerror %s %d\n", m, en); }
      printf("bzwrite after error %d\n", BZ2_bzwrite(w, src, 10));
      BZ2_bzclose(w); /* lastErr != OK: closes without writing the stream */
      { FILE *g = fopen(P("a.bz2"), "rb"); size_t l; unsigned char *d = slurp(g, &l); printf("a.bz2 size %zu hash %llx\n", l, fnv(d, l)); fclose(g); }
      w = BZ2_bzopen(P("a.bz2"), "rs");
      printf("open rs %s\n", w ? "ok" : "NULL");
      for (;;) {
         r = BZ2_bzread(w, buf + total, 6000);
         if (r <= 0) break;
         total += r;
      }
      { int en; const char *m = BZ2_bzerror(w, &en); printf("read end r=%d total=%d same=%d bzerror %s %d\n", r, total, !memcmp(buf, src, (size_t)total), m, en); }
      printf("read again %d\n", BZ2_bzread(w, buf, 10));
      BZ2_bzclose(w);
      w = BZ2_bzopen(P("a.bz2"), "r");
      printf("bzread on r, len -1: %d", BZ2_bzread(w, buf, -1));
      { int en; const char *m = BZ2_bzerror(w, &en); printf(" bzerror %s %d\n", m, en); }
      printf("bzwrite on read handle %d", BZ2_bzwrite(w, buf, 10));
      { int en; const char *m = BZ2_bzerror(w, &en); printf(" bzerror %s %d\n", m, en); }
      BZ2_bzclose(w);
      BZ2_bzclose(NULL);
      printf("NULL mode %d\n", BZ2_bzopen(P("a.bz2"), NULL) == NULL);
      printf("missing file %d\n", BZ2_bzopen(P("nonexistent/x.bz2"), "r") == NULL);
      printf("missing file w %d\n", BZ2_bzopen(P("nonexistent/x.bz2"), "w") == NULL);
      /* garbage file */
      { FILE *g = fopen(P("junk.bz2"), "wb"); fputs("junk junk junk junk junk", g); fclose(g); }
      w = BZ2_bzopen(P("junk.bz2"), "r");
      printf("junk read %d", BZ2_bzread(w, buf, 100));
      { int en; const char *m = BZ2_bzerror(w, &en); printf(" bzerror %s %d\n", m, en); }
      BZ2_bzclose(w);
      /* modes: w0 -> block size 1, w with digit anywhere, last digit wins */
      w = BZ2_bzopen(P("b0.bz2"), "w0"); BZ2_bzwrite(w, src, 5000); BZ2_bzclose(w);
      w = BZ2_bzopen(P("b3.bz2"), "3w"); BZ2_bzwrite(w, src, 5000); BZ2_bzclose(w);
      w = BZ2_bzopen(P("b7.bz2"), "w39x7"); BZ2_bzwrite(w, src, 5000); BZ2_bzclose(w);
      w = BZ2_bzopen(P("bd.bz2"), "w"); BZ2_bzwrite(w, src, 5000); BZ2_bzclose(w);
      { const char *nm[] = {"b0.bz2", "b3.bz2", "b7.bz2", "bd.bz2"}; int i;
        for (i = 0; i < 4; i++) {
           FILE *g = fopen(P(nm[i]), "rb"); size_t l; unsigned char *d = slurp(g, &l);
           printf("%s size %zu block-size byte %c hash %llx\n", nm[i], l, d[3], fnv(d, l)); fclose(g); } }
      /* bzdopen */
      { int fd = open(P("d.bz2"), O_WRONLY | O_CREAT | O_TRUNC, 0644);
        w = BZ2_bzdopen(fd, "w5"); printf("bzdopen w %s\n", w ? "ok" : "NULL");
        BZ2_bzwrite(w, src, 30000); BZ2_bzclose(w);
        fd = open(P("d.bz2"), O_RDONLY);
        w = BZ2_bzdopen(fd, "r"); total = 0;
        while ((r = BZ2_bzread(w, buf + total, 5000)) > 0) total += r;
        printf("bzdopen r total=%d same=%d\n", total, !memcmp(buf, src, (size_t)total));
        BZ2_bzclose(w);
        printf("bzdopen bad fd %d\n", BZ2_bzdopen(-1, "r") == NULL); }
      /* error strings through bzerror for each reachable state */
      { void *x = BZ2_bzopen(P("a.bz2"), "r"); int en; const char *m;
        BZ2_bzread(x, buf, 10); m = BZ2_bzerror(x, &en); printf("state after partial read: %s %d\n", m, en);
        BZ2_bzclose(x); }
   }
   return 0;
}
