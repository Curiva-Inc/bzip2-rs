# Deviations from the C original

Everything observable (return codes, output bytes, `bz_stream` field updates, stderr text of the CLI) is identical to
libbz2 1.0.8. The deviations below are the intentional exceptions.

## bzip2-capi

1. **Custom allocators model one allocation per stream.** The C `BZ2_bzCompressInit` calls `bzalloc` four times
   (`EState`, `arr1`, `arr2`, `ftab`) and `BZ2_bzDecompressInit` once for `DState` plus later for `tt`/`ll16`/`ll4`
   with exact sizes. The port allocates its memory itself; `bzalloc(opaque, 1, size)` is called once per stream for
   a representative block (the size of the wrapper state), `bzfree(opaque, block)` once at `*End`. A `bzalloc` that
   returns NULL gives `BZ_MEM_ERROR` and leaves `strm->state == NULL`, as in C. Tests that count allocations or
   fail the Nth call see different numbers. When `bzalloc`/`bzfree` are NULL the default (malloc/free) functions are
   installed into the stream, as the C does.
2. **Handles that the C dereferences unchecked.** `BZ2_bzread(NULL, ...)` returns -1 and `BZ2_bzerror(NULL, ...)`
   reports `PARAM_ERROR` (-2) instead of crashing; a NULL `errnum` is tolerated.
3. **A stream whose `state` belongs to the other direction** (e.g. `BZ2_bzCompress` on a decompression stream, UB in C)
   returns `BZ_PARAM_ERROR`.
4. **Panics** inside an entry point (a bug, not reachable by valid or malformed input) are caught at the ABI boundary:
   message on stderr, `BZ_CONFIG_ERROR` / -1 / NULL returned.
5. A `BZFILE*` the C leaks (the failing `BZ2_bzWriteClose` path of `BZ2_bzclose`) is freed.

## bzip2::file

* `BzFile::read_close`/`write_close64` return `Result<F, BzFile<F>>` because the C leaves the handle alive on some
  errors; `*_in_place` variants exist for the C ABI layer. `StdFile` writes are unbuffered, so a write error surfaces
  at `fwrite` instead of at `fflush`/`fclose`.
