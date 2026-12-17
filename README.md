# bzip2-rs

A Rust port of [bzip2 / libbz2 1.0.8](https://sourceware.org/bzip2/) (tag `bzip2-1.0.8`, commit
`6a8690fc8d26c815e798c588f796eabe9d684cf0`): the compression library, the `bzip2` and `bzip2recover` programs
and a C ABI.

- **No dependencies, no `unsafe`.** The library crate uses only the Rust standard library and is
  `#![forbid(unsafe_code)]`. Using it compiles no C.
- **Same output as the C library.** Compressed bytes, decompressed bytes and error codes are meant to be
  identical to libbz2, and this is checked by running both on the same inputs. See [Status](#status).
- **Same API as the C library.** `BZ2_bzBuffToBuffCompress` is `buff_to_buff_compress`, a `bz_stream` is a
  `Compress` or a `Decompress`, results are the `BZ_*` codes. The bzip2 manual applies as it stands.

## Install

```toml
[dependencies]
curiva-bzip2 = "1.0"
```

The package is `curiva-bzip2` (the `bzip2` crate on crates.io is a different project); the library inside it is
named `bzip2`, so code says `use bzip2::...`.

## Quick start

```rust
use bzip2::{buff_to_buff_compress, buff_to_buff_decompress, BZ_OK};

let data = b"to be, or not to be, that is the question. ".repeat(200);

// Room for the result: input size + 1% + 600 bytes is always enough.
let mut compressed = vec![0u8; data.len() + data.len() / 100 + 600];
let mut len = compressed.len() as u32; // in: room, out: bytes written
// Block size 9 (the `-9` of bzip2), verbosity 0, default work factor.
assert_eq!(buff_to_buff_compress(&mut compressed, &mut len, &data, 9, 0, 0), BZ_OK);
compressed.truncate(len as usize);

let mut restored = vec![0u8; data.len()];
let mut len = restored.len() as u32;
assert_eq!(buff_to_buff_decompress(&mut restored, &mut len, &compressed, 0, 0), BZ_OK);
assert_eq!(&restored[..len as usize], &data[..]);
```

## What to use for what

| Task | Start at | Example |
|---|---|---|
| Compress or decompress a buffer in one call | `buff_to_buff_compress`, `buff_to_buff_decompress` | `buffer` |
| Compress or decompress a stream with fixed buffers, several streams in one file | `Compress`, `Decompress` | `stream` |
| Choose the block size, the work factor, the low-memory decompressor | arguments of the calls above | `options` |
| Deal with damaged, truncated or foreign input | the `BZ_*` return codes | `corrupt` |
| Read and write a `.bz2` file like a file | `file::bzopen`, `BzFile` | `file_api` |

The examples are in `crates/bzip2/examples`. Each runs with no arguments and also accepts file paths:

```
cargo run --release -p curiva-bzip2 --example buffer
cargo run --release -p curiva-bzip2 --example stream -- compress notes.txt notes.txt.bz2
cargo run --release -p curiva-bzip2 --example stream -- decompress notes.txt.bz2 notes.out
cargo doc -p curiva-bzip2 --no-deps        # API documentation, in target/doc/bzip2
```

Damaged input is reported as a negative `BZ_*` code (`BZ_DATA_ERROR`, `BZ_DATA_ERROR_MAGIC`,
`BZ_UNEXPECTED_EOF`), not as a panic.

## Command-line tools

The programs of the original are ported in `crates/bzip2-tools`, with the same options and messages:

```
cargo run --release -p bzip2-tools --bin bzip2 -- -k notes.txt            # writes notes.txt.bz2
cargo run --release -p bzip2-tools --bin bzip2 -- -d -c notes.txt.bz2     # decompresses to stdout
cargo run --release -p bzip2-tools --bin bzip2recover -- notes.txt.bz2    # one file per block
```

Also there: `spewg`, `mk251` and `unzcrash`, the test programs of the original. `bzip2-tools` and `bzip2-capi`
build on Linux; on macOS they currently do not compile (see [Status](#status)).

## Repository layout

| Crate | What it is |
|---|---|
| `crates/bzip2` | The library: codec, stream API, buffer API, file API |
| `crates/bzip2-capi` | C ABI library `libbz2` exporting the 24 functions of the original `bzlib.h` |
| `crates/bzip2-cfile` | The file API over a C `FILE*` (used by the C ABI) |
| `crates/bzip2-tools` | `bzip2`, `bzip2recover`, `spewg`, `mk251`, `unzcrash` |
| `crates/bzip2-oracle`, `crates/bzip2-difftest` | Build the original C and compare the port with it |
| `crates/xtask` | `cargo xtask fetch-oracle`, `cargo xtask upstream-tests` |
| `docs/` | The bzip2 manual and man page, and the notes linked below |

## Tests

```
cargo test --release -p curiva-bzip2        # the library's own tests; nothing to download
```

These compress and decompress with the port itself: every block size, work factors, small mode, the streaming
calls under every chunking, flush and finish sequences, concatenated streams, and truncated or damaged input.

The comparison tests build the original C library and need its source and a C compiler first. The commands are
under "How to run" in [docs/status.md](docs/status.md).

## Status

- Every `.c` file of the original has a Rust counterpart: the library, `bzip2`, `bzip2recover` and the test
  programs. The shell scripts (`bzgrep`, `bzdiff`, `bzmore`) are not ported; they only call `bzip2`.
- The comparison against the C original was done on aarch64 Linux only. Counts per area, what the tests check
  and what was **not** checked are in [docs/status.md](docs/status.md).
- On macOS (Apple silicon) the library crate builds and its own tests pass. `bzip2-tools` and `bzip2-capi` do
  not build there, and no comparison with the C library has been run there.
- No performance claims are made; the port is not tuned.
- Where the port intentionally differs from the C: [docs/deviations.md](docs/deviations.md).

More detail: [docs/status.md](docs/status.md) (full record), [PORTING.md](PORTING.md) (conventions for
contributors), [docs/upstream-tests.md](docs/upstream-tests.md), [docs/provenance.md](docs/provenance.md).

## Licence

Licence: the bzip2 BSD-style licence of the original is preserved in `LICENSE.bzip2`; the port's own files are
under `LICENSE`.
