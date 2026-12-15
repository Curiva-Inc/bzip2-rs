# Provenance

`crates/bzip2/src/{blocksort,compress,crctable,decompress,huffman,randtable}.rs` were first written by a separate
worker as the crate `rs-bzip2` in the sibling repository `libarchive-rs` (branch `port/bzip2`, commit `3f939f7`,
"rs-bzip2: first full port of bzip2 1.0.8"), as a port of the same pinned C sources. They were copied here
unchanged and then extended in this repository (verbosity diagnostics on stderr, `AssertH` failure text, the
`bzlib.rs` adaptation to the `Compress`/`Decompress`/`Step` API, and the entire high-level file API in `file.rs`).
`git log` of this repository holds every later change.
