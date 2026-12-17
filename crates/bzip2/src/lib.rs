//! Rust port of libbz2 1.0.8 (Julian Seward). Output and error behaviour are bit-identical to the C original.
//!
//! The crate has no dependencies and no `unsafe` code. Its API is the C API of `bzlib.h` under Rust names:
//! `BZ2_bzBuffToBuffCompress` is [`buff_to_buff_compress`], a `bz_stream` set up by `BZ2_bzCompressInit` is a
//! [`Compress`], and results are the same `BZ_*` codes. The bzip2 manual therefore applies as it stands.
//!
//! # Quick start
//!
//! ```
//! use bzip2::{buff_to_buff_compress, buff_to_buff_decompress, BZ_OK};
//!
//! let data = b"to be, or not to be, that is the question. ".repeat(200);
//!
//! // Input size + 1% + 600 bytes is always enough room. `len` is the room going in, the size coming out.
//! let mut compressed = vec![0u8; data.len() + data.len() / 100 + 600];
//! let mut len = compressed.len() as u32;
//! // Block size 9 (x 100 kB, the `-9` of the bzip2 program), verbosity 0, work factor 0 = default.
//! assert_eq!(buff_to_buff_compress(&mut compressed, &mut len, &data, 9, 0, 0), BZ_OK);
//! compressed.truncate(len as usize);
//! assert!(compressed.len() < data.len() / 10);
//! assert_eq!(&compressed[..4], b"BZh9");
//!
//! let mut restored = vec![0u8; data.len()];
//! let mut len = restored.len() as u32;
//! assert_eq!(buff_to_buff_decompress(&mut restored, &mut len, &compressed, 0, 0), BZ_OK);
//! assert_eq!(&restored[..len as usize], &data[..]);
//! ```
//!
//! # Where things are
//!
//! | Task | Entry points |
//! |---|---|
//! | Compress or decompress a buffer in one call | [`buff_to_buff_compress`], [`buff_to_buff_decompress`] |
//! | Compress a stream piece by piece | [`Compress::new`], [`Compress::compress`] with [`BZ_RUN`], [`BZ_FLUSH`], [`BZ_FINISH`] |
//! | Decompress a stream piece by piece | [`Decompress::new`], [`Decompress::decompress`] |
//! | Several streams one after the other | a new [`Decompress`] at each [`BZ_STREAM_END`]; [`Step::consumed`] says where the next one starts |
//! | Block size, work factor | the `block_size_100k` and `work_factor` arguments of the compression calls |
//! | Decompress with less memory, more slowly | the `small` argument of the decompression calls |
//! | Read or write a `.bz2` file like a file | [`file::bzopen`], [`BzFile::bzread`], [`BzFile::bzwrite`], [`BzFile::bzclose`] |
//! | The same with a `BZ_*` code at each step | [`BzFile::read_open`], [`BzFile::read`], [`BzFile::write_open`], [`BzFile::write`] |
//! | bzip2 over your own kind of file | implement [`Stdio`] |
//!
//! The streaming calls are described, with examples, in [`bzlib`]; the file calls in [`mod@file`].
//! `crates/bzip2/tests/api_roundtrip.rs` uses each of these end to end, and `crates/bzip2/examples` has runnable
//! programs.
//!
//! # Return values
//!
//! Every call reports the code the C function returns. Codes of zero and above are progress reports
//! ([`BZ_OK`], [`BZ_RUN_OK`], [`BZ_FLUSH_OK`], [`BZ_FINISH_OK`], [`BZ_STREAM_END`]); negative codes are errors.
//! Input that is damaged, truncated or not bzip2 at all gives [`BZ_DATA_ERROR`], [`BZ_DATA_ERROR_MAGIC`] or
//! [`BZ_UNEXPECTED_EOF`], never a panic.
//!
//! ```
//! use bzip2::{buff_to_buff_decompress, BZ_DATA_ERROR_MAGIC};
//!
//! let mut out = [0u8; 100];
//! let mut len = 100u32;
//! assert_eq!(buff_to_buff_decompress(&mut out, &mut len, b"not a bzip2 stream", 0, 0), BZ_DATA_ERROR_MAGIC);
//! ```
//!
//! # Source layout
//!
//! Module paths mirror the C tree: `bzlib.c` -> [`bzlib`] (low-level stream API, utility functions) and
//! [`mod@file`] (the `BZ2_bzRead*`/`BZ2_bzWrite*`/`BZ2_bzopen` family), `compress.c` -> `compress`,
//! `decompress.c` -> `decompress`, `blocksort.c` -> `blocksort`, `huffman.c` -> `huffman`,
//! `crctable.c` -> `crctable`, `randtable.c` -> `randtable` (the last six are private).
#![forbid(unsafe_code)]
// The loops deliberately keep the shape of the C so the code can be diffed against it line by line.
#![allow(
    clippy::needless_range_loop,
    clippy::manual_swap,
    clippy::manual_rotate,
    clippy::int_plus_one,
    clippy::too_many_arguments,
    clippy::manual_memcpy,
    clippy::manual_clamp
)]

/// C: `VPrintfN` of bzlib_private.h (`fprintf(stderr, ...)`); a failed write to stderr is ignored.
macro_rules! vprintf {
    ($($arg:tt)*) => {{
        use std::io::Write as _;
        let _ = std::io::stderr().write_fmt(format_args!($($arg)*));
    }};
}

mod blocksort;
pub mod bzlib;
mod compress;
mod crctable;
mod decompress;
pub mod file;
mod huffman;
mod randtable;

pub use bzlib::{
    buff_to_buff_compress, buff_to_buff_decompress, lib_version, Compress, Decompress, Step,
};
pub use file::{BzFile, Stdio, BZ_MAX_UNUSED};

pub(crate) const BZ_HDR_B: u8 = 0x42;
pub(crate) const BZ_HDR_Z: u8 = 0x5a;
pub(crate) const BZ_HDR_H: u8 = 0x68;
pub(crate) const BZ_HDR_0: u8 = 0x30;

/// Action for [`Compress::compress`]: take input, produce output when a block is full.
pub const BZ_RUN: i32 = 0;
/// Action for [`Compress::compress`]: end the current block and write it out. Repeat until [`BZ_RUN_OK`].
pub const BZ_FLUSH: i32 = 1;
/// Action for [`Compress::compress`]: no input follows; write everything. Repeat until [`BZ_STREAM_END`].
pub const BZ_FINISH: i32 = 2;

/// Success. From [`Decompress::decompress`]: progress was made (or was not possible) and the stream has not
/// ended yet.
pub const BZ_OK: i32 = 0;
/// [`BZ_RUN`] succeeded, or a [`BZ_FLUSH`] is complete.
pub const BZ_RUN_OK: i32 = 1;
/// A [`BZ_FLUSH`] is in progress: call again with more output space.
pub const BZ_FLUSH_OK: i32 = 2;
/// A [`BZ_FINISH`] is in progress: call again with more output space.
pub const BZ_FINISH_OK: i32 = 3;
/// The stream is complete: all output has been written (compression) or the end of the stream was read and
/// its checksum matched (decompression).
pub const BZ_STREAM_END: i32 = 4;
/// A call that is not allowed in the stream's current state, e.g. [`BZ_RUN`] after [`BZ_FINISH`].
pub const BZ_SEQUENCE_ERROR: i32 = -1;
/// An argument is out of range, or [`BZ_RUN`] was called with nothing to do.
pub const BZ_PARAM_ERROR: i32 = -2;
/// Not enough memory.
pub const BZ_MEM_ERROR: i32 = -3;
/// The compressed data is damaged: a checksum does not match, or the data is not a valid block.
pub const BZ_DATA_ERROR: i32 = -4;
/// The data does not start with the bzip2 signature `BZh1`..`BZh9`.
pub const BZ_DATA_ERROR_MAGIC: i32 = -5;
/// Reading or writing the underlying file failed (file API only).
pub const BZ_IO_ERROR: i32 = -6;
/// The compressed data ends before the end of the stream.
pub const BZ_UNEXPECTED_EOF: i32 = -7;
/// The output buffer of a `buff_to_buff_*` call is too small.
pub const BZ_OUTBUFF_FULL: i32 = -8;
/// The C library's "built for the wrong platform" code. Not returned by this crate.
pub const BZ_CONFIG_ERROR: i32 = -9;

pub(crate) const BZ_MAX_ALPHA_SIZE: usize = 258;
pub(crate) const BZ_MAX_CODE_LEN: usize = 23;
pub(crate) const BZ_RUNA: u16 = 0;
pub(crate) const BZ_RUNB: u16 = 1;
pub(crate) const BZ_N_GROUPS: usize = 6;
pub(crate) const BZ_G_SIZE: usize = 50;
pub(crate) const BZ_N_ITERS: usize = 4;
pub(crate) const BZ_MAX_SELECTORS: usize = 2 + (900_000 / BZ_G_SIZE);

pub(crate) const BZ_N_RADIX: i32 = 2;
pub(crate) const BZ_N_QSORT: i32 = 12;
pub(crate) const BZ_N_SHELL: i32 = 18;
pub(crate) const BZ_N_OVERSHOOT: i32 = BZ_N_RADIX + BZ_N_QSORT + BZ_N_SHELL + 2;
