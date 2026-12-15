//! Rust port of libbz2 1.0.8 (Julian Seward). Output and error behaviour are bit-identical to the C original.
//!
//! Module paths mirror the C tree: `bzlib.c` -> [`bzlib`] (low-level stream API, utility functions) and
//! [`file`] (the `BZ2_bzRead*`/`BZ2_bzWrite*`/`BZ2_bzopen` family), `compress.c` -> [`compress`],
//! `decompress.c` -> [`decompress`], `blocksort.c` -> [`blocksort`], `huffman.c` -> [`huffman`],
//! `crctable.c` -> [`crctable`], `randtable.c` -> [`randtable`].
#![forbid(unsafe_code)]

pub mod bzlib;
pub mod file;

pub use bzlib::{
    buff_to_buff_compress, buff_to_buff_decompress, lib_version, Compress, Decompress, Step,
};
pub use file::{BzFile, Stdio, BZ_MAX_UNUSED};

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
