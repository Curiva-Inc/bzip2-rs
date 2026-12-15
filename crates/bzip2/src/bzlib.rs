//! C: bzlib.c — the low-level stream API (`BZ2_bzCompressInit` ... `BZ2_bzDecompressEnd`) and the buffer-to-buffer
//! utility functions. SKELETON: signatures are the contract the capi/tools/difftest crates build on.
//!
//! Streams mirror `bz_stream`: each call receives the input window and the output window as slices and reports how
//! much of each was consumed/produced (`avail_in`/`avail_out` bookkeeping is the caller's slices). `total_in` /
//! `total_out` are the 64-bit totals (`total_*_lo32` | `total_*_hi32 << 32`). Verbosity output goes to stderr with
//! exactly the C text. Dropping a stream is `BZ2_bz*End`.

/// Result of one `BZ2_bzCompress` / `BZ2_bzDecompress` call: the C return code and the bytes of the input window
/// consumed / of the output window produced.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Step {
    pub ret: i32,
    pub consumed: usize,
    pub produced: usize,
}

/// `EState` + the `bz_stream` counters (compression).
pub struct Compress {
    _private: (),
}

impl Compress {
    /// C: BZ2_bzCompressInit. `Err(code)` is BZ_PARAM_ERROR or BZ_MEM_ERROR.
    pub fn new(_block_size_100k: i32, _verbosity: i32, _work_factor: i32) -> Result<Compress, i32> {
        todo!("core codec")
    }
    /// C: BZ2_bzCompress. `action` is BZ_RUN, BZ_FLUSH or BZ_FINISH.
    pub fn compress(&mut self, _input: &[u8], _output: &mut [u8], _action: i32) -> Step {
        todo!("core codec")
    }
    pub fn total_in(&self) -> u64 {
        todo!("core codec")
    }
    pub fn total_out(&self) -> u64 {
        todo!("core codec")
    }
}

/// `DState` + the `bz_stream` counters (decompression).
pub struct Decompress {
    _private: (),
}

impl Decompress {
    /// C: BZ2_bzDecompressInit. `small` is 0 or 1. `Err(code)` is BZ_PARAM_ERROR or BZ_MEM_ERROR.
    pub fn new(_verbosity: i32, _small: i32) -> Result<Decompress, i32> {
        todo!("core codec")
    }
    /// C: BZ2_bzDecompress.
    pub fn decompress(&mut self, _input: &[u8], _output: &mut [u8]) -> Step {
        todo!("core codec")
    }
    pub fn total_in(&self) -> u64 {
        todo!("core codec")
    }
    pub fn total_out(&self) -> u64 {
        todo!("core codec")
    }
}

/// C: BZ2_bzBuffToBuffCompress. `dest_len` is in/out as in C; returns the status; on BZ_OK `dest_len` is the number
/// of bytes written.
pub fn buff_to_buff_compress(
    _dest: &mut [u8],
    _dest_len: &mut u32,
    _source: &[u8],
    _block_size_100k: i32,
    _verbosity: i32,
    _work_factor: i32,
) -> i32 {
    todo!("core codec")
}

/// C: BZ2_bzBuffToBuffDecompress.
pub fn buff_to_buff_decompress(
    _dest: &mut [u8],
    _dest_len: &mut u32,
    _source: &[u8],
    _small: i32,
    _verbosity: i32,
) -> i32 {
    todo!("core codec")
}

/// C: BZ2_bzlibVersion.
pub fn lib_version() -> &'static str {
    "1.0.8, 13-Jul-2019"
}
