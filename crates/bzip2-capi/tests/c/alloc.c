/* Custom bzalloc/bzfree/opaque. The C allocates several blocks per stream and this port models one, so only
   results that do not depend on the number of allocations are printed. */
#include "common.h"

static int allocs, frees, bad_free, fail_all;
static int token;

static void *my_alloc(void *opaque, int items, int size)
{
   if (opaque != &token) bad_free++;
   allocs++;
   if (fail_all) return NULL;
   return malloc((size_t)items * (size_t)size);
}
static void my_free(void *opaque, void *p)
{
   if (opaque != &token) bad_free++;
   frees++;
   free(p);
}

int main(void)
{
   bz_stream s;
   char in[1000] = "alloc test", out[2000];
   int r;

   memset(&s, 0, sizeof s);
   s.bzalloc = my_alloc; s.bzfree = my_free; s.opaque = &token;
   fail_all = 1;
   printf("compress init, alloc fails: %d state=%s\n", BZ2_bzCompressInit(&s, 5, 0, 0), s.state ? "set" : "null");
   printf("decompress init, alloc fails: %d state=%s\n", BZ2_bzDecompressInit(&s, 0, 0), s.state ? "set" : "null");
   printf("allocator used: %d\n", allocs > 0);
   fail_all = 0;
   allocs = frees = 0;

   r = BZ2_bzCompressInit(&s, 5, 0, 0);
   printf("compress init %d\n", r);
   s.next_in = in; s.avail_in = 11; s.next_out = out; s.avail_out = sizeof out;
   r = BZ2_bzCompress(&s, BZ_FINISH);
   printf("compress %d out=%u\n", r, (unsigned)(sizeof out - s.avail_out));
   printf("end %d\n", BZ2_bzCompressEnd(&s));
   printf("balanced: %d, bad opaque: %d\n", allocs == frees && allocs > 0, bad_free);

   allocs = frees = 0;
   {
      char z[2000], back[100];
      unsigned zn = sizeof out - s.avail_out;
      memcpy(z, out, zn);
      memset(&s, 0, sizeof s);
      s.bzalloc = my_alloc; s.bzfree = my_free; s.opaque = &token;
      printf("dinit %d\n", BZ2_bzDecompressInit(&s, 0, 0));
      s.next_in = z; s.avail_in = zn; s.next_out = back; s.avail_out = sizeof back;
      r = BZ2_bzDecompress(&s);
      printf("decompress %d %.*s\n", r, (int)(sizeof back - s.avail_out), back);
      printf("dend %d\n", BZ2_bzDecompressEnd(&s));
      printf("balanced: %d, bad opaque: %d\n", allocs == frees && allocs > 0, bad_free);
   }
   /* default allocators are installed when the fields are NULL */
   memset(&s, 0, sizeof s);
   BZ2_bzCompressInit(&s, 1, 0, 0);
   printf("defaults installed: alloc=%d free=%d\n", s.bzalloc != NULL, s.bzfree != NULL);
   BZ2_bzCompressEnd(&s);
   return 0;
}
