# Upstream tests (`cargo xtask upstream-tests`)

Runs the original bzip2 1.0.8 C programs, compiled unchanged, against the Rust build.

1. Builds `bzip2-capi` (release) and `bzip2-tools`; copies `libbz2.a` to `out-upstream/c-over-rust/`.
   `bzip2.c`, `bzip2recover.c`, `unzcrash.c`, `spewG.c`, `mk251.c`, `dlltest.c` are compiled from a copy of the
   originals (so `#include "bzlib.h"` resolves to the vendored `crates/bzip2-capi/include/bzlib.h`) and linked with
   the Rust staticlib. The same programs are built against the pinned C library as `out-upstream/c-reference/`.
2. The `test` target of `oracle/bzip2/Makefile`, exactly: `bzip2 -1/-2/-3 < sampleN.ref > sampleN.rb2`,
   `bzip2 -d/-d/-ds < sampleN.bz2 > sampleN.tst`, then the six `cmp`s; `words1`/`words3` are printed. Run for the
   C CLI over the Rust library and, when `target/release/bzip2` (crate bzip2-tools) is no longer the empty stub, for
   the Rust CLI. A stub is reported with a `NOTE` line and its runs are skipped, never counted as passed.
3. Extras: `bzip2 -tvv sample{1,2,3}.bz2` (exit status and stderr identical to the C reference); `spewG` output,
   first MiB, compressed and decompressed (compressed bytes identical to the reference); `mk251` (48.5 MB of byte
   251, the 1.0.0/1.0.1 blocksort assertion) round trip; `bzip2recover sample1.bz2` and `bzip2 -t` of the blocks;
   `unzcrash` (flips every bit of the compressed data in memory, expects no crash and no mismatch) on
   `sample3.ref` (all 1883 bits) and on the first 4096 bytes of `sample1.ref`, with a 240 s cap each, stderr
   (the per-bit result codes) compared with the C reference.
   (`unzcrash` on a whole sample would take hours, as its header says.)
4. Final line `upstream-tests: N passed, M failed`; exit status non-zero on any failure.

## dlltest.c

`dlltest.c` ("minibz2") is the test of the Windows DLL build: under `#ifdef _WIN32` it `LoadLibrary`s
`libbz2-1.0.2.DLL`, resolves every function with `GetProcAddress` and later `FreeLibrary`s it; `bzlib.h` defines
`BZ_API(func)` as a function pointer only under `_WIN32` with `BZ_IMPORT`. That dynamic loading is therefore not
applicable on Linux. (Checked by reading the file: all `windows.h`, `LoadLibrary`, `GetProcAddress` and `FreeLibrary`
code is inside `#ifdef _WIN32` blocks.) Everything outside those blocks is portable stdio code that exercises
`BZ2_bzopen`, `BZ2_bzdopen`, `BZ2_bzread`, `BZ2_bzwrite` and `BZ2_bzclose` on files and on stdin/stdout, so the
runner compiles it as a normal program and checks that the compressed output equals the C reference's and that
it round trips, via file names and via descriptors.

The shared library `libbz2.so` built from `bzip2-capi` also exports exactly the 24 functions of `bzlib.h`
(checked by `crates/bzip2-capi/tests/c_abi.rs`).
