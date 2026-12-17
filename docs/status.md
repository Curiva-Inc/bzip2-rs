# Status record

The full record of what was ported, how it was checked and what is not covered. This text was the README until
it was shortened; it is kept here unchanged.

A Rust port of [bzip2 / libbz2 1.0.8](https://sourceware.org/bzip2/) (tag `bzip2-1.0.8`, commit
`6a8690fc8d26c815e798c588f796eabe9d684cf0`). Licence: the bzip2 BSD-style licence of the original is preserved in
`LICENSE.bzip2`; the port's own files are under `LICENSE`.

**Status:** every `.c` file of the original (library, `bzip2`, `bzip2recover`, `spewG`, `mk251`, `unzcrash`, and the
portable part of `dlltest`) has a Rust counterpart. Exactness with the C is checked by differential testing against
the original, not assumed. Every claim is "N cases matched, M mismatches"; what was not checked is in "Known gaps".

## What is Rust and what is not

- **Rust:** the codec and the whole libbz2 API (`crates/bzip2`: low-level stream API, buffer-to-buffer, the
  `BZ2_bzReadOpen`/`bzWrite*` file API, the `bzopen`/`bzread`/`bzwrite` wrappers, small mode), the C ABI
  (`crates/bzip2-capi`), the `bzip2` CLI with its `bzcat`/`bunzip2` `argv[0]` modes, `BZIP2`/`BZIP` environment
  variables and signal handling, `bzip2recover`, ports of `spewG`, `mk251`, `unzcrash` (`crates/bzip2-tools`), the
  differential tests (`crates/bzip2-difftest`) and all scripting (`cargo xtask`; no shell script in the tree).
- **Not Rust, test-side only:**
  - the pinned original C source (git-ignored `oracle/`, fetched by `cargo xtask fetch-oracle`) and the crate
    `bzip2-oracle` that compiles it: this is the reference every comparison is made against;
  - the C test programs in `crates/bzip2-capi/tests/c` (they prove the C ABI by compiling against `bzlib.h`), and the
    original C programs compiled unchanged against the Rust `libbz2` by `cargo xtask upstream-tests`.
- **Shell scripts of the original** (`bzgrep`, `bzdiff`, `bzmore` and their aliases) are not ported; they contain no
  bzip2 logic, only call the `bzip2` executable. See `docs/scripts.md` (verified working with the Rust binary).
- Dependencies: `crates/bzip2` has none and is `#![forbid(unsafe_code)]`. `unsafe` exists only in `bzip2-capi` (ABI
  boundary), `bzip2-cfile` (`FILE*` access), `bzip2-tools` (libc: signals, chmod/utime/isatty) and the oracle and test
  code. Third-party crates: `libc` (tools, capi, difftest) and `cc` (oracle build).

## Layout

| Crate | What |
|---|---|
| `crates/bzip2` | the port: `bzlib.c` -> `bzlib.rs` + `file.rs`, `compress.c`, `decompress.c`, `blocksort.c`, `huffman.c`, `crctable.c`, `randtable.c`; each function carries a `// C: file.c:line` pointer |
| `crates/bzip2-cfile` | `Stdio` implementation over a C `FILE*` (used by the C ABI) |
| `crates/bzip2-capi` | `libbz2` C ABI (cdylib `bz2`, staticlib, rlib) exporting all 24 functions of the original `bzlib.h` (vendored in `include/`) |
| `crates/bzip2-oracle` | builds the original C: libbz2, `bzip2`, `bzip2recover`, `spewG`, `mk251`, `unzcrash` |
| `crates/bzip2-difftest` | differential tests, library and CLI |
| `crates/bzip2-tools` | `bzip2`, `bzip2recover`, `spewg`, `mk251`, `unzcrash` |
| `crates/xtask` | `fetch-oracle`, `upstream-tests` |
| `docs/` | `bzip2.1` manpage, `bzip2.txt`, the XML manual sources, `deviations.md`, `upstream-tests.md`, `scripts.md`, `provenance.md` |

## Test totals (last full run, aarch64 Linux, release)

`cargo test --workspace --release --no-fail-fast`: 159 tests in 39 test binaries (one, bzip2-tools cli_diff, re-run after its flake fix: 26 passed), 0 failed (the bzip2-difftest library
tests are the long ones: every work factor 0..=250 x block sizes 1-9 and the >=20,000-mutant error-code comparisons).
`cargo xtask upstream-tests`: `upstream-tests: 37 passed, 0 failed`. `cargo clippy --workspace --all-targets -- -D
warnings` and `cargo fmt --check` clean.

## How to run

```
cargo xtask fetch-oracle        # clones the pinned C original into oracle/ (needs network once, gcc)
cargo test --workspace --release
cargo xtask upstream-tests      # the original Makefile `test` target and extras, C programs over the Rust libbz2
```

## What the tests check

Library (`bzip2-difftest/tests/lib_*.rs`, against the C library): compressed bytes identical for block sizes 1-9 x
work factors (a sample of 11 values in `lib_compress`, every value 0..=250 in `lib_wf_sweep`), one-shot and streaming,
every input/output window and call pattern including flush/finish sequences and calls after end or error;
decompression incl. small mode and call-by-call progress; the `BZ_*` return code for every error class on truncated,
mutated and garbage streams (fixed-seed mutants, at least 20,000, asserted by the test); parameter errors; verbosity
output on stderr; the high-level file API (`lib_file`).
CLI (`cli_*.rs`): stdout, stderr, exit status and every output file byte-identical between the C and the Rust
`bzip2`/`bzip2recover` over a flag x input matrix (levels, `-d -c -t -k -f -v -q -s -z -L -V`, `--` handling, `BZIP2`
and `BZIP` environment, `bzcat`/`bunzip2` `argv[0]`, multi-file, stdin/stdout, signals, write errors, read-only
and non-regular files, recovery).
Upstream (`cargo xtask upstream-tests`): `sample1-3` compress/decompress comparisons at `-1 -2 -3`, `-d`, `-ds`, `words`
checks, `-tvv`, `spewG`, `mk251`, `unzcrash`, `bzip2recover`, `dlltest` (see `docs/upstream-tests.md`).

## Known gaps and deviations

See `docs/deviations.md`. In short:

- Custom `bzalloc`/`bzfree` are called once per stream instead of C's per-array pattern; tests that count or fail the
  Nth allocation see different numbers.
- A handful of inputs the C dereferences unchecked (NULL handles, wrong-direction streams, out-of-range loop
  indices when a call resumes after an error) give an error code, not UB.
- `StdFile` (the Rust file wrapper) writes unbuffered, so write errors surface at `fwrite`, not `fflush`/`fclose`.
- `dlltest.c`'s Windows `LoadLibrary` path is not applicable on Linux; its portable part runs.
- `unzcrash` on a whole sample (hours by its own header) is run on `sample3.ref` and the first 4 KiB of `sample1.ref`.
- Verified on aarch64 Linux only. No performance claims are made; the port is not tuned.
- Memory-allocation failure is not injectable through the safe API; only `BZ_MEM_ERROR` via the C ABI allocators.
