/* BuffToBuff utility functions and the version string. */
#include "common.h"

int main(void)
{
   size_t n = 120000;
   unsigned char *src = gen(n, 3), *z = malloc(n * 2), *back = malloc(n);
   unsigned zl, bl;
   int r;
   printf("version %s\n", BZ2_bzlibVersion());
   zl = (unsigned)(n * 2);
   r = BZ2_bzBuffToBuffCompress((char *)z, &zl, (char *)src, (unsigned)n, 9, 0, 0);
   printf("compress %d len=%u hash=%llx\n", r, zl, fnv(z, zl));
   bl = (unsigned)n;
   r = BZ2_bzBuffToBuffDecompress((char *)back, &bl, (char *)z, zl, 0, 0);
   printf("decompress %d len=%u same=%d\n", r, bl, !memcmp(back, src, n));
   bl = (unsigned)n;
   r = BZ2_bzBuffToBuffDecompress((char *)back, &bl, (char *)z, zl, 1, 0);
   printf("decompress small %d len=%u\n", r, bl);
   /* output too small */
   { unsigned small = 100; r = BZ2_bzBuffToBuffCompress((char *)back, &small, (char *)src, (unsigned)n, 1, 0, 30);
     printf("compress small dest %d\n", r); }
   { unsigned small = 100; r = BZ2_bzBuffToBuffDecompress((char *)back, &small, (char *)z, zl, 0, 0);
     printf("decompress small dest %d\n", r); }
   /* truncated input */
   bl = (unsigned)n;
   r = BZ2_bzBuffToBuffDecompress((char *)back, &bl, (char *)z, zl / 2, 0, 0);
   printf("decompress truncated %d\n", r);
   bl = (unsigned)n;
   r = BZ2_bzBuffToBuffDecompress((char *)back, &bl, (char *)src, 1000, 0, 0);
   printf("decompress not bzip2 %d\n", r);
   /* parameter errors */
   zl = 1000;
   printf("params: %d %d %d %d %d %d %d %d\n",
          BZ2_bzBuffToBuffCompress(NULL, &zl, (char *)src, 10, 1, 0, 0),
          BZ2_bzBuffToBuffCompress((char *)z, NULL, (char *)src, 10, 1, 0, 0),
          BZ2_bzBuffToBuffCompress((char *)z, &zl, NULL, 10, 1, 0, 0),
          BZ2_bzBuffToBuffCompress((char *)z, &zl, (char *)src, 10, 0, 0, 0),
          BZ2_bzBuffToBuffCompress((char *)z, &zl, (char *)src, 10, 10, 0, 0),
          BZ2_bzBuffToBuffCompress((char *)z, &zl, (char *)src, 10, 1, 5, 0),
          BZ2_bzBuffToBuffCompress((char *)z, &zl, (char *)src, 10, 1, 0, 251),
          BZ2_bzBuffToBuffDecompress((char *)z, &zl, (char *)src, 10, 2, 0));
   printf("dparams: %d %d %d %d\n", BZ2_bzBuffToBuffDecompress(NULL, &zl, (char *)src, 10, 0, 0),
          BZ2_bzBuffToBuffDecompress((char *)z, NULL, (char *)src, 10, 0, 0),
          BZ2_bzBuffToBuffDecompress((char *)z, &zl, NULL, 10, 0, 0),
          BZ2_bzBuffToBuffDecompress((char *)z, &zl, (char *)src, 10, 0, 5));
   /* empty input */
   zl = 1000;
   r = BZ2_bzBuffToBuffCompress((char *)z, &zl, (char *)src, 0, 1, 0, 0);
   printf("empty compress %d len=%u hash=%llx\n", r, zl, fnv(z, zl));
   bl = 10;
   r = BZ2_bzBuffToBuffDecompress((char *)back, &bl, (char *)z, zl, 0, 0);
   printf("empty decompress %d len=%u\n", r, bl);
   return 0;
}
