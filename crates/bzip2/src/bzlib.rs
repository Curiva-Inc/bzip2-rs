//! Public streaming API (C: bzip2-1.0.8/bzlib.c).
//!
//! - [`buff_to_buff_compress`] and [`buff_to_buff_decompress`] work on whole buffers in one call.
//! - [`Compress`] and [`Decompress`] are the C `bz_stream` in its two roles. Each call takes an input slice
//!   (`next_in`/`avail_in`) and an output slice (`next_out`/`avail_out`) and returns a [`Step`]: the `BZ_*`
//!   code and how far it got in each slice. Neither slice has to be large; the caller comes back with the
//!   unconsumed input and fresh output space until the stream ends.
//!
//! # Compress piece by piece
//!
//! Feed input with [`BZ_RUN`]; when there is no more, call with [`BZ_FINISH`] until the result is
//! [`BZ_STREAM_END`].
//!
//! ```
//! use bzip2::{Compress, BZ_FINISH, BZ_FINISH_OK, BZ_RUN, BZ_RUN_OK, BZ_STREAM_END};
//!
//! let data = b"streaming, streaming, streaming. ".repeat(3000);
//! let mut stream = Compress::new(9, 0, 0).expect("valid parameters");
//! let mut buf = [0u8; 4096];
//! let mut compressed = Vec::new();
//!
//! for chunk in data.chunks(1000) {
//!     let mut pos = 0;
//!     while pos < chunk.len() {
//!         let step = stream.compress(&chunk[pos..], &mut buf, BZ_RUN);
//!         assert_eq!(step.ret, BZ_RUN_OK);
//!         pos += step.consumed;
//!         compressed.extend_from_slice(&buf[..step.produced]);
//!     }
//! }
//! loop {
//!     let step = stream.compress(&[], &mut buf, BZ_FINISH);
//!     compressed.extend_from_slice(&buf[..step.produced]);
//!     if step.ret == BZ_STREAM_END {
//!         break;
//!     }
//!     assert_eq!(step.ret, BZ_FINISH_OK); // more output is waiting
//! }
//! assert_eq!(stream.total_in(), data.len() as u64);
//! assert_eq!(stream.total_out(), compressed.len() as u64);
//! ```
//!
//! The bytes do not depend on how the input was cut up or how large the output slices were. One exception,
//! inherited from libbz2: when the input ends exactly one byte after a block has filled up, `BZ_RUN` has
//! already closed the full block and the last byte gets a block of its own, while a single `BZ_FINISH` call
//! holding all the input (which is what [`buff_to_buff_compress`] does) still puts that byte into the full
//! block. Both streams are valid and decompress to the same data.
//!
//! [`BZ_FLUSH`] ends the current block early and writes it out; repeat the call until it returns
//! [`BZ_RUN_OK`]. As in libbz2 the last 0..=7 bits of that block stay inside the compressor until more output
//! follows, so a decompressor reading the flushed bytes may not be able to produce the block yet.
//!
//! # Decompress piece by piece
//!
//! ```
//! use bzip2::{Decompress, BZ_OK, BZ_STREAM_END};
//! # let data = b"streaming, streaming, streaming. ".repeat(3000);
//! # let mut compressed = vec![0u8; 2000];
//! # let mut n = 2000u32;
//! # assert_eq!(bzip2::buff_to_buff_compress(&mut compressed, &mut n, &data, 9, 0, 0), BZ_OK);
//! # compressed.truncate(n as usize);
//!
//! let mut stream = Decompress::new(0, 0).expect("valid parameters");
//! let mut buf = [0u8; 4096];
//! let mut restored = Vec::new();
//! let mut pos = 0;
//! let ret = loop {
//!     let end = compressed.len().min(pos + 100); // as if the data arrived 100 bytes at a time
//!     let step = stream.decompress(&compressed[pos..end], &mut buf);
//!     pos += step.consumed;
//!     restored.extend_from_slice(&buf[..step.produced]);
//!     if step.ret != BZ_OK {
//!         break step.ret; // BZ_STREAM_END, or a negative error code
//!     }
//!     if step.consumed == 0 && step.produced == 0 {
//!         break bzip2::BZ_UNEXPECTED_EOF; // out of input before the end of the stream
//!     }
//! };
//! assert_eq!(ret, BZ_STREAM_END);
//! assert_eq!(pos, compressed.len());
//! assert_eq!(restored, data);
//! ```
//!
//! A decompressor reads exactly one stream: at [`BZ_STREAM_END`], [`Step::consumed`] stops at the stream's last
//! byte. To read a file made of several streams (`cat a.bz2 b.bz2`), start a new [`Decompress`] on the bytes
//! that follow. The bytes of a block are handed out before the block's checksum is compared, so after
//! [`BZ_DATA_ERROR`](crate::BZ_DATA_ERROR) the most recent output must not be trusted.

use crate::compress::{EState, BZ_M_FINISHING, BZ_M_FLUSHING, BZ_M_IDLE, BZ_M_RUNNING};
use crate::decompress::{DIo, DState};
use crate::{
    BZ_FINISH, BZ_FINISH_OK, BZ_FLUSH, BZ_FLUSH_OK, BZ_MEM_ERROR, BZ_OK, BZ_OUTBUFF_FULL,
    BZ_PARAM_ERROR, BZ_RUN, BZ_RUN_OK, BZ_SEQUENCE_ERROR, BZ_STREAM_END, BZ_UNEXPECTED_EOF,
};

/// Result of one `compress` / `decompress` call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Step {
    /// The `BZ_*` return value of the C call.
    pub ret: i32,
    /// Bytes taken from the input slice (`next_in` advance).
    pub consumed: usize,
    /// Bytes written to the output slice (`next_out` advance).
    pub produced: usize,
}

#[inline]
fn clamp_u32(n: usize) -> usize {
    n.min(u32::MAX as usize)
}

/// C: bzlib.c:`BZ2_bzlibVersion`.
pub fn lib_version() -> &'static str {
    "1.0.8, 13-Jul-2019"
}

/// Streaming compressor (a `bz_stream` after `BZ2_bzCompressInit`). See the [module documentation](self) for
/// the calling pattern.
pub struct Compress {
    s: Box<EState>,
    total_in: u64,
    total_out: u64,
}

impl Compress {
    /// Starts a compression stream.
    ///
    /// - `block_size_100k`: 1..=9, the block size in units of 100 kB (the `-1`..`-9` of the bzip2 program).
    ///   Larger blocks usually compress better and need more memory, here and in the decompressor.
    /// - `verbosity`: 0 is silent; 1..=4 print progress to stderr.
    /// - `work_factor`: 0..=250, how long the main sort may struggle with repetitive data before the fallback
    ///   sort takes over; 0 selects the default, 30. It affects speed only.
    ///
    /// C: bzlib.c:139 `BZ2_bzCompressInit`.  `Err` carries the `BZ_*` code
    /// ([`BZ_PARAM_ERROR`] for values out of range).
    pub fn new(block_size_100k: i32, verbosity: i32, work_factor: i32) -> Result<Compress, i32> {
        if !(1..=9).contains(&block_size_100k) || !(0..=250).contains(&work_factor) {
            return Err(BZ_PARAM_ERROR);
        }
        let work_factor = if work_factor == 0 { 30 } else { work_factor };
        let s = EState::new(block_size_100k, verbosity, work_factor).ok_or(BZ_MEM_ERROR)?;
        Ok(Compress {
            s,
            total_in: 0,
            total_out: 0,
        })
    }

    /// Compresses from `input` into `output` and reports in the [`Step`] how much of each was used.
    ///
    /// | `action` | Returns | Meaning |
    /// |---|---|---|
    /// | [`BZ_RUN`] | [`BZ_RUN_OK`] | input was taken and/or output written; pass the unconsumed input again |
    /// | [`BZ_RUN`] | [`BZ_PARAM_ERROR`] | nothing could be done (no input, or no output space while output is due) |
    /// | [`BZ_FLUSH`] | [`BZ_FLUSH_OK`], then [`BZ_RUN_OK`] | block being written out; complete at `BZ_RUN_OK` |
    /// | [`BZ_FINISH`] | [`BZ_FINISH_OK`], then [`BZ_STREAM_END`] | stream being written out; complete at `BZ_STREAM_END` |
    ///
    /// While a flush or finish is in progress the only allowed action is the same one again, with the same
    /// remaining input; anything else, and any call after `BZ_STREAM_END`, is [`BZ_SEQUENCE_ERROR`].
    ///
    /// C: bzlib.c:`BZ2_bzCompress`.  `input` is `next_in/avail_in`, `output` is
    /// `next_out/avail_out`; `action` is `BZ_RUN`, `BZ_FLUSH` or `BZ_FINISH`.
    pub fn compress(&mut self, input: &[u8], output: &mut [u8], action: i32) -> Step {
        let input = &input[..clamp_u32(input.len())];
        let out_len = clamp_u32(output.len());
        let output = &mut output[..out_len];
        let mut in_pos = 0usize;
        let mut out_pos = 0usize;

        let status = self.compress_inner(input, &mut in_pos, output, &mut out_pos, action);
        Step {
            ret: status,
            consumed: in_pos,
            produced: out_pos,
        }
    }

    fn compress_inner(
        &mut self,
        input: &[u8],
        in_pos: &mut usize,
        output: &mut [u8],
        out_pos: &mut usize,
        action: i32,
    ) -> i32 {
        let s = &mut *self.s;
        loop {
            // `preswitch:` in the C
            match s.mode {
                BZ_M_IDLE => return BZ_SEQUENCE_ERROR,
                BZ_M_RUNNING => {
                    if action == BZ_RUN {
                        let progress = s.handle_compress(
                            input,
                            in_pos,
                            output,
                            out_pos,
                            &mut self.total_in,
                            &mut self.total_out,
                        );
                        return if progress { BZ_RUN_OK } else { BZ_PARAM_ERROR };
                    } else if action == BZ_FLUSH {
                        s.avail_in_expect = (input.len() - *in_pos) as u32;
                        s.mode = BZ_M_FLUSHING;
                        continue;
                    } else if action == BZ_FINISH {
                        s.avail_in_expect = (input.len() - *in_pos) as u32;
                        s.mode = BZ_M_FINISHING;
                        continue;
                    } else {
                        return BZ_PARAM_ERROR;
                    }
                }
                BZ_M_FLUSHING => {
                    if action != BZ_FLUSH {
                        return BZ_SEQUENCE_ERROR;
                    }
                    if s.avail_in_expect != (input.len() - *in_pos) as u32 {
                        return BZ_SEQUENCE_ERROR;
                    }
                    let _progress = s.handle_compress(
                        input,
                        in_pos,
                        output,
                        out_pos,
                        &mut self.total_in,
                        &mut self.total_out,
                    );
                    if s.avail_in_expect > 0 || !s.isempty_rl() || s.state_out_pos < s.num_z() {
                        return BZ_FLUSH_OK;
                    }
                    s.mode = BZ_M_RUNNING;
                    return BZ_RUN_OK;
                }
                BZ_M_FINISHING => {
                    if action != BZ_FINISH {
                        return BZ_SEQUENCE_ERROR;
                    }
                    if s.avail_in_expect != (input.len() - *in_pos) as u32 {
                        return BZ_SEQUENCE_ERROR;
                    }
                    let progress = s.handle_compress(
                        input,
                        in_pos,
                        output,
                        out_pos,
                        &mut self.total_in,
                        &mut self.total_out,
                    );
                    if !progress {
                        return BZ_SEQUENCE_ERROR;
                    }
                    if s.avail_in_expect > 0 || !s.isempty_rl() || s.state_out_pos < s.num_z() {
                        return BZ_FINISH_OK;
                    }
                    s.mode = BZ_M_IDLE;
                    return BZ_STREAM_END;
                }
                _ => return BZ_OK,
            }
        }
    }

    /// `total_in_lo32` of the C stream.
    pub fn total_in_lo32(&self) -> u32 {
        self.total_in as u32
    }
    /// `total_in_hi32` of the C stream.
    pub fn total_in_hi32(&self) -> u32 {
        (self.total_in >> 32) as u32
    }
    /// `total_out_lo32` of the C stream.
    pub fn total_out_lo32(&self) -> u32 {
        self.total_out as u32
    }
    /// `total_out_hi32` of the C stream.
    pub fn total_out_hi32(&self) -> u32 {
        (self.total_out >> 32) as u32
    }
    /// Total input bytes consumed (`hi32 << 32 | lo32`).
    pub fn total_in(&self) -> u64 {
        self.total_in
    }
    /// Total output bytes produced (`hi32 << 32 | lo32`).
    pub fn total_out(&self) -> u64 {
        self.total_out
    }
}

/// Streaming decompressor (a `bz_stream` after `BZ2_bzDecompressInit`). See the [module documentation](self)
/// for the calling pattern.
pub struct Decompress {
    s: Box<DState>,
}

impl Decompress {
    /// Starts a decompression stream.
    ///
    /// - `verbosity`: 0 is silent; 1..=4 print progress to stderr.
    /// - `small`: 0 or 1. 1 selects libbz2's memory-saving algorithm (the `-s` of the bzip2 program), which
    ///   is slower; the output is the same.
    ///
    /// C: bzlib.c `BZ2_bzDecompressInit`, with the C parameter validation. `Err` carries the `BZ_*` code.
    pub fn new(verbosity: i32, small: i32) -> Result<Decompress, i32> {
        if small != 0 && small != 1 {
            return Err(BZ_PARAM_ERROR);
        }
        if !(0..=4).contains(&verbosity) {
            return Err(BZ_PARAM_ERROR);
        }
        Ok(Decompress {
            s: DState::new(verbosity, small == 1),
        })
    }

    /// Decompresses from `input` into `output` and reports in the [`Step`] how much of each was used.
    ///
    /// Returns [`BZ_OK`] while the stream goes on (call again with the unconsumed input, more input, or more
    /// output space; a call that can do nothing returns `BZ_OK` with a `Step` of zeros), [`BZ_STREAM_END`] when
    /// the end of the stream has been read and its checksum matched, and a negative code for bad data:
    /// [`BZ_DATA_ERROR_MAGIC`](crate::BZ_DATA_ERROR_MAGIC) when the signature is wrong,
    /// [`BZ_DATA_ERROR`](crate::BZ_DATA_ERROR) for damage. Input that simply stops is not an error here: the
    /// caller knows whether more is coming. Any call after `BZ_STREAM_END` is [`BZ_SEQUENCE_ERROR`].
    ///
    /// C: bzlib.c `BZ2_bzDecompress`.
    pub fn decompress(&mut self, input: &[u8], output: &mut [u8]) -> Step {
        let input = &input[..clamp_u32(input.len())];
        let out_len = clamp_u32(output.len());
        let output = &mut output[..out_len];
        let mut io = DIo {
            inp: input,
            in_pos: 0,
            out: output,
            out_pos: 0,
        };
        let status = self.s.bz_decompress(&mut io);
        Step {
            ret: status,
            consumed: io.in_pos,
            produced: io.out_pos,
        }
    }

    /// `total_in_lo32` of the C stream.
    pub fn total_in_lo32(&self) -> u32 {
        self.s.total_in as u32
    }
    /// `total_in_hi32` of the C stream.
    pub fn total_in_hi32(&self) -> u32 {
        (self.s.total_in >> 32) as u32
    }
    /// `total_out_lo32` of the C stream.
    pub fn total_out_lo32(&self) -> u32 {
        self.s.total_out as u32
    }
    /// `total_out_hi32` of the C stream.
    pub fn total_out_hi32(&self) -> u32 {
        (self.s.total_out >> 32) as u32
    }
    /// Total input bytes consumed.
    pub fn total_in(&self) -> u64 {
        self.s.total_in
    }
    /// Total output bytes produced.
    pub fn total_out(&self) -> u64 {
        self.s.total_out
    }
}

/// Compresses `source` into `dest` in one call.
///
/// `dest_len` is in/out as in C: the space available going in (at most `dest.len()` is used), the number of
/// bytes written coming out when the result is [`BZ_OK`]. A destination of `source.len()` + 1% + 600 bytes is
/// always large enough; with less the call may return [`BZ_OUTBUFF_FULL`]. `block_size_100k` (1..=9),
/// `verbosity` (0..=4) and `work_factor` (0..=250, 0 = default) are as for [`Compress::new`];
/// [`BZ_PARAM_ERROR`] when one is out of range.
///
/// ```
/// let mut dest = [0u8; 700];
/// let mut dest_len = dest.len() as u32;
/// let ret = bzip2::buff_to_buff_compress(&mut dest, &mut dest_len, b"hello", 9, 0, 0);
/// assert_eq!(ret, bzip2::BZ_OK);
/// assert_eq!(&dest[..3], b"BZh");
/// assert!(dest_len < 700);
/// ```
///
/// C: bzlib.c:`BZ2_bzBuffToBuffCompress`.
pub fn buff_to_buff_compress(
    dest: &mut [u8],
    dest_len: &mut u32,
    source: &[u8],
    block_size_100k: i32,
    verbosity: i32,
    work_factor: i32,
) -> i32 {
    if !(1..=9).contains(&block_size_100k)
        || !(0..=4).contains(&verbosity)
        || !(0..=250).contains(&work_factor)
    {
        return BZ_PARAM_ERROR;
    }
    let work_factor = if work_factor == 0 { 30 } else { work_factor };
    let mut c = match Compress::new(block_size_100k, verbosity, work_factor) {
        Ok(c) => c,
        Err(e) => return e,
    };
    let cap = (*dest_len as usize).min(dest.len());
    let r = c.compress(source, &mut dest[..cap], BZ_FINISH);
    if r.ret == BZ_FINISH_OK {
        return BZ_OUTBUFF_FULL;
    }
    if r.ret != BZ_STREAM_END {
        return r.ret;
    }
    *dest_len = r.produced as u32;
    BZ_OK
}

/// Decompresses the bzip2 stream at the start of `source` into `dest` in one call.
///
/// `dest_len` is in/out as for [`buff_to_buff_compress`]. The format does not record the decompressed size:
/// the caller has to know it or retry with a larger buffer on [`BZ_OUTBUFF_FULL`]. `small` (0 or 1) and
/// `verbosity` (0..=4) are as for [`Decompress::new`].
///
/// Returns [`BZ_OK`], or [`BZ_OUTBUFF_FULL`], [`BZ_UNEXPECTED_EOF`] (the stream is cut short),
/// [`BZ_DATA_ERROR`](crate::BZ_DATA_ERROR) (damaged), [`BZ_DATA_ERROR_MAGIC`](crate::BZ_DATA_ERROR_MAGIC)
/// (not bzip2), [`BZ_PARAM_ERROR`]. Bytes after the end of the first stream are ignored.
///
/// C: bzlib.c:`BZ2_bzBuffToBuffDecompress`.
pub fn buff_to_buff_decompress(
    dest: &mut [u8],
    dest_len: &mut u32,
    source: &[u8],
    small: i32,
    verbosity: i32,
) -> i32 {
    if (small != 0 && small != 1) || !(0..=4).contains(&verbosity) {
        return BZ_PARAM_ERROR;
    }
    let mut d = match Decompress::new(verbosity, small) {
        Ok(d) => d,
        Err(e) => return e,
    };
    let cap = (*dest_len as usize).min(dest.len());
    let r = d.decompress(source, &mut dest[..cap]);
    if r.ret == BZ_OK {
        // output_overflow_or_eof
        if r.produced < cap {
            return BZ_UNEXPECTED_EOF;
        }
        return BZ_OUTBUFF_FULL;
    }
    if r.ret != BZ_STREAM_END {
        return r.ret;
    }
    *dest_len = r.produced as u32;
    BZ_OK
}
