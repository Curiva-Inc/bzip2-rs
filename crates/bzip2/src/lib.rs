//! Rust port of libbz2 1.0.8 (Julian Seward). Output and error behaviour are bit-identical to the C original.
//!
//! Module paths mirror the C tree: `bzlib.c` -> [`bzlib`] (low-level stream API, utility functions) and
//! [`file`] (the `BZ2_bzRead*`/`BZ2_bzWrite*`/`BZ2_bzopen` family), `compress.c` -> [`compress`],
//! `decompress.c` -> [`decompress`], `blocksort.c` -> [`blocksort`], `huffman.c` -> [`huffman`],
//! `crctable.c` -> [`crctable`], `randtable.c` -> [`randtable`].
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


pub const BZ_RUN: i32 = 0;
pub const BZ_FLUSH: i32 = 1;
pub const BZ_FINISH: i32 = 2;

pub const BZ_OK: i32 = 0;
pub const BZ_RUN_OK: i32 = 1;
pub const BZ_FLUSH_OK: i32 = 2;
pub const BZ_FINISH_OK: i32 = 3;
pub const BZ_STREAM_END: i32 = 4;
pub const BZ_SEQUENCE_ERROR: i32 = -1;
pub const BZ_PARAM_ERROR: i32 = -2;
pub const BZ_MEM_ERROR: i32 = -3;
pub const BZ_DATA_ERROR: i32 = -4;
pub const BZ_DATA_ERROR_MAGIC: i32 = -5;
pub const BZ_IO_ERROR: i32 = -6;
pub const BZ_UNEXPECTED_EOF: i32 = -7;
pub const BZ_OUTBUFF_FULL: i32 = -8;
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
