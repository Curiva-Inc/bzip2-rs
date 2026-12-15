# bzgrep, bzdiff, bzmore and friends

The scripts `bzgrep` (also installed as `bzfgrep`, `bzegrep`), `bzdiff` (also `bzcmp`) and `bzmore` (also `bzless`)
shipped in `oracle/bzip2` are POSIX `sh` wrappers. They are not part of upstream's `make test` and are **not ported**:
they contain no bzip2 logic. Each one runs the external `bzip2` executable with `-cdfq` (decompress to stdout, force,
quiet) or `-cd` and pipes the result into `grep`, `cmp`/`diff` or `more`/`less`. They therefore work unchanged with the
Rust `bzip2` binary from `crates/bzip2-tools`, which is behaviour-identical to the C one (same flags, same exit
statuses, same output on stdout).

Caveat: the scripts begin with `PATH="/usr/bin:$PATH"` (`bzdiff`: `/usr/bin:/bin:$PATH`). A `bzip2` in `/usr/bin` is
found before one earlier on the caller's `PATH`. To run them with the Rust binary, either install it as
`/usr/bin/bzip2`, or run them where `/usr/bin` has no `bzip2`, or drop that line from a copy of the script.

Verification status: see the "Verification" section below.

## Verification

Run with the Rust `bzip2` (built from `crates/bzip2-tools`) first on `PATH`, using copies of `bzgrep`, `bzdiff` and
`bzmore` with their `PATH=` line removed (see the caveat above):

- `bzgrep kidney a.bz2 b.bz2` prints `a.bz2:beta kidney`; `bzgrep -c a a.bz2` prints `3`; `bzgrep -h gamma a.bz2`
  prints `gamma`.
- `bzdiff a.bz2 b.bz2` prints the expected `2c2` diff and exits 1.
- `MORE=cat bzmore a.bz2` prints the decompressed file under the `------> a.bz2 <------` header.
- `command -v bzip2` inside the scripts' environment resolved to the Rust binary.
