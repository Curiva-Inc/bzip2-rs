/* Shared helpers of the C test programs (compiled against either the Rust staticlib or the original libbz2). */
#ifndef COMMON_H
#define COMMON_H
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "bzlib.h"

/* deterministic, moderately compressible data */
static unsigned char *gen(size_t n, unsigned seed)
{
   unsigned char *p = malloc(n ? n : 1);
   unsigned x = seed;
   size_t i = 0;
   while (i < n) {
      x = x * 1664525u + 1013904223u;
      size_t run = (x >> 24) % 40;
      unsigned char c = (unsigned char)((x >> 8) & 0x3f) + 'A';
      size_t k;
      for (k = 0; k <= run && i < n; k++) p[i++] = c;
   }
   return p;
}

static unsigned char *rnd(size_t n, unsigned seed)
{
   unsigned char *p = malloc(n ? n : 1);
   unsigned x = seed;
   size_t i;
   for (i = 0; i < n; i++) { x = x * 1664525u + 1013904223u; p[i] = (unsigned char)(x >> 16); }
   return p;
}

static unsigned long long fnv(const void *p, size_t n)
{
   const unsigned char *q = p;
   unsigned long long h = 1469598103934665603ULL;
   size_t i;
   for (i = 0; i < n; i++) { h ^= q[i]; h *= 1099511628211ULL; }
   return h;
}
#endif
