//! Differential tests of the Rust bzip2 port (`bzip2`) against the pinned C original (`bzip2-oracle`).
//!
//! This file holds the shared harness of the *library* tests (`tests/lib_*.rs`): a tiny deterministic PRNG, the
//! [`Api`] abstraction that lets one scenario run against both implementations, the call-by-call drivers for the
//! streaming compressor/decompressor that record a [`Trace`] (return code, consumed, produced, totals, a hash of the
//! produced bytes, for every single call) and the comparison helpers.
//!
//! The system under test is [`Sut`]. With the cargo feature `selftest-c` it is the C oracle itself, so the whole
//! suite can be run C-against-C to prove that the harness is sound (`cargo test -p bzip2-difftest --features
//! selftest-c`). Without the feature `Sut` is the Rust port.

pub mod corpus;
pub mod mutate;

use bzip2_oracle as c;
use std::os::raw::{c_char, c_uint};

pub use c::Step;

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

/// Symbolic name of a bzlib return code (for failure messages and the per-code mutant table).
pub fn code_name(r: i32) -> &'static str {
    match r {
        0 => "BZ_OK",
        1 => "BZ_RUN_OK",
        2 => "BZ_FLUSH_OK",
        3 => "BZ_FINISH_OK",
        4 => "BZ_STREAM_END",
        -1 => "BZ_SEQUENCE_ERROR",
        -2 => "BZ_PARAM_ERROR",
        -3 => "BZ_MEM_ERROR",
        -4 => "BZ_DATA_ERROR",
        -5 => "BZ_DATA_ERROR_MAGIC",
        -6 => "BZ_IO_ERROR",
        -7 => "BZ_UNEXPECTED_EOF",
        -8 => "BZ_OUTBUFF_FULL",
        -9 => "BZ_CONFIG_ERROR",
        _ => "BZ_???",
    }
}

// ---------------------------------------------------------------------------------------------------------------
// deterministic PRNG and hashing
// ---------------------------------------------------------------------------------------------------------------

/// xorshift64* (Vigna). Deterministic, dependency free.
#[derive(Clone, Debug)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Rng {
        // splitmix-style scramble so that small seeds do not give correlated streams; state must be non-zero.
        let mut z = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^= z >> 31;
        Rng(if z == 0 { 0x1234_5678_9ABC_DEF1 } else { z })
    }
    pub fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    pub fn next_u32(&mut self) -> u32 {
        (self.next_u64() >> 32) as u32
    }
    /// Uniform-ish in `0..n` (`n > 0`).
    pub fn below(&mut self, n: usize) -> usize {
        debug_assert!(n > 0);
        (self.next_u64() % n as u64) as usize
    }
    pub fn byte(&mut self) -> u8 {
        (self.next_u64() >> 56) as u8
    }
    pub fn fill(&mut self, buf: &mut [u8]) {
        for b in buf {
            *b = self.byte();
        }
    }
    pub fn bytes(&mut self, n: usize) -> Vec<u8> {
        let mut v = vec![0u8; n];
        self.fill(&mut v);
        v
    }
    pub fn pick<'a, T>(&mut self, xs: &'a [T]) -> &'a T {
        &xs[self.below(xs.len())]
    }
}

/// FNV-1a over `bytes`, continuing from `h` (start with [`FNV_INIT`]).
pub fn fnv(mut h: u64, bytes: &[u8]) -> u64 {
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01B3);
    }
    h
}
pub const FNV_INIT: u64 = 0xcbf2_9ce4_8422_2325;

/// First difference between two byte strings, as text (or None when equal).
pub fn bytes_diff(what: &str, a: &[u8], b: &[u8]) -> Option<String> {
    if a == b {
        return None;
    }
    if a.len() != b.len() {
        let common = a.iter().zip(b).take_while(|(x, y)| x == y).count();
        return Some(format!(
            "{what}: length differs (ref {} vs sut {}), first {common} bytes equal",
            a.len(),
            b.len()
        ));
    }
    let i = a.iter().zip(b).position(|(x, y)| x != y).unwrap();
    Some(format!(
        "{what}: byte {i} differs (ref {:#04x} vs sut {:#04x}); {} bytes total",
        a[i],
        b[i],
        a.len()
    ))
}

// ---------------------------------------------------------------------------------------------------------------
// the two implementations behind one trait
// ---------------------------------------------------------------------------------------------------------------

pub trait CompressOps {
    fn step(&mut self, input: &[u8], output: &mut [u8], action: i32) -> Step;
    fn total_in(&self) -> u64;
    fn total_out(&self) -> u64;
}

pub trait DecompressOps {
    fn step(&mut self, input: &[u8], output: &mut [u8]) -> Step;
    fn total_in(&self) -> u64;
    fn total_out(&self) -> u64;
}

/// A bzip2 library: the low-level stream API plus the buffer-to-buffer functions.
pub trait Api {
    type C: CompressOps;
    type D: DecompressOps;
    const NAME: &'static str;
    fn comp_new(block_size_100k: i32, verbosity: i32, work_factor: i32) -> Result<Self::C, i32>;
    fn decomp_new(verbosity: i32, small: i32) -> Result<Self::D, i32>;
    fn b2b_compress(
        dest: &mut [u8],
        dest_len: &mut u32,
        src: &[u8],
        block_size_100k: i32,
        verbosity: i32,
        work_factor: i32,
    ) -> i32;
    fn b2b_decompress(
        dest: &mut [u8],
        dest_len: &mut u32,
        src: &[u8],
        small: i32,
        verbosity: i32,
    ) -> i32;
}

/// The C original (reference).
pub struct CRef;
/// The Rust port.
pub struct Rs;

/// The system under test: the Rust port, or the C oracle again when built with `--features selftest-c`.
#[cfg(not(feature = "selftest-c"))]
pub type Sut = Rs;
#[cfg(feature = "selftest-c")]
pub type Sut = CRef;

impl CompressOps for c::Compress {
    fn step(&mut self, input: &[u8], output: &mut [u8], action: i32) -> Step {
        self.compress(input, output, action)
    }
    fn total_in(&self) -> u64 {
        c::Compress::total_in(self)
    }
    fn total_out(&self) -> u64 {
        c::Compress::total_out(self)
    }
}
impl DecompressOps for c::Decompress {
    fn step(&mut self, input: &[u8], output: &mut [u8]) -> Step {
        self.decompress(input, output)
    }
    fn total_in(&self) -> u64 {
        c::Decompress::total_in(self)
    }
    fn total_out(&self) -> u64 {
        c::Decompress::total_out(self)
    }
}
impl CompressOps for bzip2::Compress {
    fn step(&mut self, input: &[u8], output: &mut [u8], action: i32) -> Step {
        let s = self.compress(input, output, action);
        Step {
            ret: s.ret,
            consumed: s.consumed,
            produced: s.produced,
        }
    }
    fn total_in(&self) -> u64 {
        bzip2::Compress::total_in(self)
    }
    fn total_out(&self) -> u64 {
        bzip2::Compress::total_out(self)
    }
}
impl DecompressOps for bzip2::Decompress {
    fn step(&mut self, input: &[u8], output: &mut [u8]) -> Step {
        let s = self.decompress(input, output);
        Step {
            ret: s.ret,
            consumed: s.consumed,
            produced: s.produced,
        }
    }
    fn total_in(&self) -> u64 {
        bzip2::Decompress::total_in(self)
    }
    fn total_out(&self) -> u64 {
        bzip2::Decompress::total_out(self)
    }
}

impl Api for CRef {
    type C = c::Compress;
    type D = c::Decompress;
    const NAME: &'static str = "C";
    fn comp_new(bs: i32, v: i32, wf: i32) -> Result<c::Compress, i32> {
        c::Compress::new(bs, v, wf)
    }
    fn decomp_new(v: i32, small: i32) -> Result<c::Decompress, i32> {
        c::Decompress::new(v, small)
    }
    fn b2b_compress(
        dest: &mut [u8],
        dest_len: &mut u32,
        src: &[u8],
        bs: i32,
        v: i32,
        wf: i32,
    ) -> i32 {
        // SAFETY: dest/src are valid for the lengths passed; dest_len is a valid in/out counter.
        unsafe {
            c::ffi::BZ2_bzBuffToBuffCompress(
                dest.as_mut_ptr() as *mut c_char,
                dest_len as *mut u32 as *mut c_uint,
                src.as_ptr() as *mut c_char,
                src.len() as c_uint,
                bs,
                v,
                wf,
            )
        }
    }
    fn b2b_decompress(dest: &mut [u8], dest_len: &mut u32, src: &[u8], small: i32, v: i32) -> i32 {
        // SAFETY: as above.
        unsafe {
            c::ffi::BZ2_bzBuffToBuffDecompress(
                dest.as_mut_ptr() as *mut c_char,
                dest_len as *mut u32 as *mut c_uint,
                src.as_ptr() as *mut c_char,
                src.len() as c_uint,
                small,
                v,
            )
        }
    }
}

impl Api for Rs {
    type C = bzip2::Compress;
    type D = bzip2::Decompress;
    const NAME: &'static str = "Rust";
    fn comp_new(bs: i32, v: i32, wf: i32) -> Result<bzip2::Compress, i32> {
        bzip2::Compress::new(bs, v, wf)
    }
    fn decomp_new(v: i32, small: i32) -> Result<bzip2::Decompress, i32> {
        bzip2::Decompress::new(v, small)
    }
    fn b2b_compress(
        dest: &mut [u8],
        dest_len: &mut u32,
        src: &[u8],
        bs: i32,
        v: i32,
        wf: i32,
    ) -> i32 {
        bzip2::buff_to_buff_compress(dest, dest_len, src, bs, v, wf)
    }
    fn b2b_decompress(dest: &mut [u8], dest_len: &mut u32, src: &[u8], small: i32, v: i32) -> i32 {
        bzip2::buff_to_buff_decompress(dest, dest_len, src, small, v)
    }
}

// ---------------------------------------------------------------------------------------------------------------
// buffer-to-buffer results
// ---------------------------------------------------------------------------------------------------------------

/// Complete observable result of a `BZ2_bzBuffToBuff*` call: status, the in/out `destLen`, and the *whole* destination
/// buffer (pre-filled with a sentinel, so stray writes past `dest_len` are visible too).
#[derive(Clone, PartialEq, Eq)]
pub struct B2b {
    pub ret: i32,
    pub dest_len: u32,
    pub dest: Vec<u8>,
}

impl std::fmt::Debug for B2b {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "B2b{{ret={} ({}), dest_len={}, dest.len()={}, hash={:016x}}}",
            self.ret,
            code_name(self.ret),
            self.dest_len,
            self.dest.len(),
            fnv(FNV_INIT, &self.dest)
        )
    }
}

impl B2b {
    /// The produced bytes if the call succeeded.
    pub fn output(&self) -> &[u8] {
        &self.dest[..(self.dest_len as usize).min(self.dest.len())]
    }
    pub fn diff(&self, sut: &B2b) -> Option<String> {
        if self.ret != sut.ret || self.dest_len != sut.dest_len {
            return Some(format!("ref {:?} vs sut {:?}", self, sut));
        }
        bytes_diff("dest buffer", &self.dest, &sut.dest)
            .map(|d| format!("{d} (ret={} {})", self.ret, code_name(self.ret)))
    }
}

pub const SENTINEL: u8 = 0xCD;

pub fn b2b_compress<A: Api>(src: &[u8], cap: usize, bs: i32, v: i32, wf: i32) -> B2b {
    let mut dest = vec![SENTINEL; cap];
    let mut dest_len = cap as u32;
    let ret = A::b2b_compress(&mut dest, &mut dest_len, src, bs, v, wf);
    B2b {
        ret,
        dest_len,
        dest,
    }
}

pub fn b2b_decompress<A: Api>(src: &[u8], cap: usize, small: i32, v: i32) -> B2b {
    let mut dest = vec![SENTINEL; cap];
    let mut dest_len = cap as u32;
    let ret = A::b2b_decompress(&mut dest, &mut dest_len, src, small, v);
    B2b {
        ret,
        dest_len,
        dest,
    }
}

/// Generous output bound for compressing `n` bytes: the documented 1% + 600 bytes, plus slack.
pub fn compress_bound(n: usize) -> usize {
    n + n / 100 + 600 + 64
}

/// Compress with the C original (convenience for building inputs of the decompress tests).
pub fn c_compress(src: &[u8], bs: i32, wf: i32) -> Vec<u8> {
    let r = b2b_compress::<CRef>(src, compress_bound(src.len()), bs, 0, wf);
    assert_eq!(
        r.ret,
        BZ_OK,
        "C oracle failed to compress {} bytes",
        src.len()
    );
    r.output().to_vec()
}

// ---------------------------------------------------------------------------------------------------------------
// traces
// ---------------------------------------------------------------------------------------------------------------

/// One recorded call of a streaming `compress`/`decompress`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ev {
    /// 0 = call, 255 = the driver gave up (stall guard)
    pub kind: u8,
    pub action: i32,
    pub offered: usize,
    pub window: usize,
    pub ret: i32,
    pub consumed: usize,
    pub produced: usize,
    pub total_in: u64,
    pub total_out: u64,
    /// FNV of the produced bytes
    pub hash: u64,
    /// false if the implementation wrote into the window beyond what it reported as produced
    pub clean: bool,
}

/// Everything observable about a sequence of calls on one stream.
#[derive(Clone, Debug)]
pub struct Trace {
    /// result of the Init call (0 or an error code)
    pub init: i32,
    pub events: Vec<Ev>,
    /// all bytes produced, concatenated
    pub out: Vec<u8>,
    /// input bytes consumed in total (== final `pos` of the driver)
    pub pos: usize,
    /// the driver stopped because `out` reached its cap
    pub capped: bool,
}

impl Trace {
    pub fn last_ret(&self) -> Option<i32> {
        self.events
            .iter()
            .rev()
            .find(|e| e.kind == 0)
            .map(|e| e.ret)
    }
    /// The first difference between a reference and a system-under-test trace.
    pub fn diff(&self, sut: &Trace) -> Option<String> {
        if self.init != sut.init {
            return Some(format!(
                "Init: ref {} ({}) vs sut {} ({})",
                self.init,
                code_name(self.init),
                sut.init,
                code_name(sut.init)
            ));
        }
        let n = self.events.len().min(sut.events.len());
        for i in 0..n {
            if self.events[i] != sut.events[i] {
                let lo = i.saturating_sub(2);
                let mut s = format!(
                    "call #{i} differs:\n  ref: {:?}\n  sut: {:?}\n  context (ref):",
                    self.events[i], sut.events[i]
                );
                for e in &self.events[lo..i] {
                    s.push_str(&format!("\n    {e:?}"));
                }
                return Some(s);
            }
        }
        if self.events.len() != sut.events.len() {
            return Some(format!(
                "call count differs: ref {} vs sut {} (first {} calls equal)",
                self.events.len(),
                sut.events.len(),
                n
            ));
        }
        if let Some(d) = bytes_diff("concatenated output", &self.out, &sut.out) {
            return Some(d);
        }
        if self.pos != sut.pos {
            return Some(format!(
                "consumed input differs: ref {} vs sut {}",
                self.pos, sut.pos
            ));
        }
        None
    }
}

/// Reusable output window with a guard zone: after every call the bytes just beyond `produced` must still hold the
/// sentinel, i.e. the implementation must not write outside what it reports.
struct Window {
    buf: Vec<u8>,
}

const GUARD: usize = 64;
const WIN_SENTINEL: u8 = 0xA5;

impl Window {
    fn new() -> Window {
        Window { buf: Vec::new() }
    }
    fn slice(&mut self, win: usize) -> &mut [u8] {
        if self.buf.len() < win {
            self.buf.resize(win, WIN_SENTINEL);
        }
        &mut self.buf[..win]
    }
    /// Hash the produced bytes, append them to `out`, check and restore the guard zone.
    fn finish(&mut self, win: usize, produced: usize, out: &mut Vec<u8>) -> (u64, bool) {
        let produced = produced.min(win);
        let h = fnv(FNV_INIT, &self.buf[..produced]);
        out.extend_from_slice(&self.buf[..produced]);
        let zone_end = win.min(produced + GUARD);
        let clean = self.buf[produced..zone_end]
            .iter()
            .all(|&b| b == WIN_SENTINEL);
        for b in &mut self.buf[..zone_end] {
            *b = WIN_SENTINEL;
        }
        (h, clean)
    }
}
const MAX_EVENTS: usize = 12_000_000;
const STALL_LIMIT: u32 = 8;

/// A scripted operation on a compression stream. `take` is how many bytes of the (not yet consumed) input are offered;
/// `win` is the output window size of every call it makes.
#[derive(Clone, Copy, Debug)]
pub enum COp {
    /// exactly one call
    Call {
        action: i32,
        take: usize,
        win: usize,
    },
    /// repeat the same call (re-offering what is left of the chunk) until it is complete: RUN until the chunk is
    /// consumed, FLUSH until BZ_RUN_OK, FINISH until BZ_STREAM_END (or an error, or a stall)
    Pump {
        action: i32,
        take: usize,
        win: usize,
    },
    /// feed all remaining input in chunks of `take` with RUN pumps. `flush_mode`: 0 = never flush; 1 = every
    /// `flush_every` bytes the next chunk is sent with BZ_FLUSH instead of BZ_RUN; 2 = every `flush_every` bytes an
    /// extra empty BZ_FLUSH pump follows the chunk.
    Stream {
        take: usize,
        win: usize,
        flush_every: usize,
        flush_mode: u8,
    },
}

pub struct CompDriver<'a, A: Api> {
    c: Option<A::C>,
    data: &'a [u8],
    pos: usize,
    win: Window,
    t: Trace,
}

impl<'a, A: Api> CompDriver<'a, A> {
    pub fn new(data: &'a [u8], bs: i32, v: i32, wf: i32) -> CompDriver<'a, A> {
        let (c, init) = match A::comp_new(bs, v, wf) {
            Ok(c) => (Some(c), 0),
            Err(e) => (None, e),
        };
        CompDriver {
            c,
            data,
            pos: 0,
            win: Window::new(),
            t: Trace {
                init,
                events: Vec::new(),
                out: Vec::new(),
                pos: 0,
                capped: false,
            },
        }
    }

    fn end_of(&self, take: usize) -> usize {
        self.pos.saturating_add(take).min(self.data.len())
    }

    fn call(&mut self, action: i32, end: usize, win: usize) -> Step {
        let Some(c) = self.c.as_mut() else {
            return Step {
                ret: i32::MIN,
                consumed: 0,
                produced: 0,
            };
        };
        let input = &self.data[self.pos..end];
        let s = c.step(input, self.win.slice(win), action);
        self.pos += s.consumed.min(input.len());
        let (hash, clean) = self.win.finish(win, s.produced, &mut self.t.out);
        self.t.events.push(Ev {
            kind: 0,
            action,
            offered: input.len(),
            window: win,
            ret: s.ret,
            consumed: s.consumed,
            produced: s.produced,
            total_in: c.total_in(),
            total_out: c.total_out(),
            hash,
            clean,
        });
        s
    }

    fn stalled(&mut self, action: i32, win: usize) {
        self.t.events.push(Ev {
            kind: 255,
            action,
            offered: 0,
            window: win,
            ret: 0,
            consumed: 0,
            produced: 0,
            total_in: 0,
            total_out: 0,
            hash: 0,
            clean: true,
        });
    }

    fn pump(&mut self, action: i32, take: usize, win: usize) {
        let end = self.end_of(take);
        let mut stalls = 0;
        loop {
            let s = self.call(action, end, win);
            if s.ret < 0 || self.c.is_none() {
                break;
            }
            let done = match action {
                BZ_RUN => self.pos == end,
                BZ_FLUSH => s.ret == BZ_RUN_OK,
                BZ_FINISH => s.ret == BZ_STREAM_END,
                _ => true,
            };
            if done {
                break;
            }
            if s.consumed == 0 && s.produced == 0 {
                stalls += 1;
                if stalls >= STALL_LIMIT {
                    self.stalled(action, win);
                    break;
                }
            } else {
                stalls = 0;
            }
            if self.t.events.len() > MAX_EVENTS {
                self.stalled(action, win);
                break;
            }
        }
    }

    pub fn exec(&mut self, op: COp) {
        match op {
            COp::Call { action, take, win } => {
                let end = self.end_of(take);
                self.call(action, end, win);
            }
            COp::Pump { action, take, win } => self.pump(action, take, win),
            COp::Stream {
                take,
                win,
                flush_every,
                flush_mode,
            } => {
                let take = take.max(1);
                let mut next_flush = flush_every;
                while self.pos < self.data.len() && self.t.events.len() <= MAX_EVENTS {
                    let before = self.pos;
                    let flush_now = flush_mode != 0 && flush_every > 0 && self.pos >= next_flush;
                    let action = if flush_now && flush_mode == 1 {
                        BZ_FLUSH
                    } else {
                        BZ_RUN
                    };
                    self.pump(action, take, win);
                    if flush_now {
                        next_flush = self.pos + flush_every;
                    }
                    if flush_mode == 2 && flush_every > 0 && self.pos >= next_flush {
                        self.pump(BZ_FLUSH, 0, win);
                        next_flush = self.pos + flush_every;
                    }
                    if self.pos == before {
                        // no progress at all (zero window, error): stop instead of looping forever
                        self.stalled(action, win);
                        break;
                    }
                }
            }
        }
    }

    pub fn finish(mut self) -> Trace {
        self.t.pos = self.pos;
        self.t
    }
}

/// Run a list of ops against `A`.
pub fn run_comp<A: Api>(data: &[u8], bs: i32, v: i32, wf: i32, ops: &[COp]) -> Trace {
    let mut d = CompDriver::<A>::new(data, bs, v, wf);
    for &op in ops {
        d.exec(op);
    }
    d.finish()
}

/// Run the same ops against the C original and the system under test, return the first difference.
pub fn compare_comp(data: &[u8], bs: i32, v: i32, wf: i32, ops: &[COp]) -> Option<String> {
    let r = run_comp::<CRef>(data, bs, v, wf, ops);
    let s = match catch(|| run_comp::<Sut>(data, bs, v, wf, ops)) {
        Ok(s) => s,
        Err(p) => return Some(format!("system under test panicked: {p}")),
    };
    r.diff(&s)
}

/// Ops for "feed everything in `take`-byte chunks with RUN (and optional flushes), then FINISH".
pub fn std_comp_ops(take: usize, win: usize, flush_every: usize, flush_mode: u8) -> Vec<COp> {
    vec![
        COp::Stream {
            take,
            win,
            flush_every,
            flush_mode,
        },
        COp::Pump {
            action: BZ_FINISH,
            take: 0,
            win,
        },
    ]
}

// ---------------------------------------------------------------------------------------------------------------
// decompression driver
// ---------------------------------------------------------------------------------------------------------------

pub struct DecompDriver<'a, A: Api> {
    d: Option<A::D>,
    data: &'a [u8],
    pos: usize,
    win: Window,
    out_cap: usize,
    pub finished: bool,
    t: Trace,
}

impl<'a, A: Api> DecompDriver<'a, A> {
    pub fn new(data: &'a [u8], v: i32, small: i32, out_cap: usize) -> DecompDriver<'a, A> {
        let (d, init) = match A::decomp_new(v, small) {
            Ok(d) => (Some(d), 0),
            Err(e) => (None, e),
        };
        DecompDriver {
            d,
            data,
            pos: 0,
            win: Window::new(),
            out_cap,
            finished: false,
            t: Trace {
                init,
                events: Vec::new(),
                out: Vec::new(),
                pos: 0,
                capped: false,
            },
        }
    }

    pub fn pos(&self) -> usize {
        self.pos
    }

    fn end_of(&self, take: usize) -> usize {
        self.pos.saturating_add(take).min(self.data.len())
    }

    /// Exactly one call offering `take` bytes into a `win`-byte window.
    pub fn call(&mut self, take: usize, win: usize) -> Step {
        let end = self.end_of(take);
        let Some(d) = self.d.as_mut() else {
            return Step {
                ret: i32::MIN,
                consumed: 0,
                produced: 0,
            };
        };
        let input = &self.data[self.pos..end];
        let s = d.step(input, self.win.slice(win));
        self.pos += s.consumed.min(input.len());
        let (hash, clean) = self.win.finish(win, s.produced, &mut self.t.out);
        self.t.events.push(Ev {
            kind: 0,
            action: -100,
            offered: input.len(),
            window: win,
            ret: s.ret,
            consumed: s.consumed,
            produced: s.produced,
            total_in: d.total_in(),
            total_out: d.total_out(),
            hash,
            clean,
        });
        s
    }

    /// Offer `take` bytes (re-offering the rest after each partial consumption) until everything offered is consumed and
    /// the output is drained, the stream ended/failed, or no progress is possible.
    pub fn pump(&mut self, take: usize, win: usize) {
        let end = self.end_of(take);
        loop {
            let s = self.call(end - self.pos, win);
            if self.d.is_none() {
                break;
            }
            if s.ret != BZ_OK {
                self.finished = true;
                break;
            }
            if s.consumed == 0 && s.produced == 0 {
                break; // needs more input
            }
            if self.pos == end && s.produced < win {
                break; // all input consumed, nothing pending
            }
            if self.t.out.len() >= self.out_cap {
                self.t.capped = true;
                break;
            }
            if self.t.events.len() > MAX_EVENTS {
                self.stalled(win);
                break;
            }
        }
    }

    fn stalled(&mut self, win: usize) {
        self.t.events.push(Ev {
            kind: 255,
            action: 0,
            offered: 0,
            window: win,
            ret: 0,
            consumed: 0,
            produced: 0,
            total_in: 0,
            total_out: 0,
            hash: 0,
            clean: true,
        });
    }

    /// Feed all input in `in_chunk`-byte pieces, then drain with empty input; stops at the first non-OK status.
    pub fn run_all(&mut self, in_chunk: usize, win: usize) {
        let in_chunk = in_chunk.max(1);
        while self.pos < self.data.len() && !self.finished && !self.t.capped {
            let before = self.pos;
            self.pump(in_chunk, win);
            if self.pos == before && !self.finished {
                break;
            }
        }
        if !self.finished && !self.t.capped {
            self.pump(0, win);
        }
    }

    pub fn finish(mut self) -> Trace {
        self.t.pos = self.pos;
        self.t
    }
}

/// Decode `data` with the given windows; `extra_after_end` adds one more call after the stream ended cleanly (must be
/// BZ_SEQUENCE_ERROR in C).
pub fn run_decomp<A: Api>(
    data: &[u8],
    v: i32,
    small: i32,
    in_chunk: usize,
    win: usize,
    out_cap: usize,
    extra_after_end: bool,
) -> Trace {
    let mut d = DecompDriver::<A>::new(data, v, small, out_cap);
    d.run_all(in_chunk, win);
    if extra_after_end && d.finished {
        d.call(usize::MAX, win.max(1));
    }
    d.finish()
}

pub fn compare_decomp(
    data: &[u8],
    small: i32,
    in_chunk: usize,
    win: usize,
    out_cap: usize,
    extra_after_end: bool,
) -> Option<String> {
    let r = run_decomp::<CRef>(data, 0, small, in_chunk, win, out_cap, extra_after_end);
    let s = match catch(|| {
        run_decomp::<Sut>(data, 0, small, in_chunk, win, out_cap, extra_after_end)
    }) {
        Ok(s) => s,
        Err(p) => return Some(format!("system under test panicked: {p}")),
    };
    r.diff(&s)
}

/// Panic-catching wrapper: the closure result, or a description of the panic (a panic in the system under test is
/// a mismatch to report, never to hide).
pub fn catch<T>(f: impl FnOnce() -> T) -> Result<T, String> {
    use std::cell::Cell;
    use std::sync::Once;
    thread_local!(static SILENT: Cell<bool> = const { Cell::new(false) });
    static HOOK: Once = Once::new();
    HOOK.call_once(|| {
        let prev = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            if !SILENT.with(|s| s.get()) {
                prev(info);
            }
        }));
    });
    SILENT.with(|s| s.set(true));
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f));
    SILENT.with(|s| s.set(false));
    r.map_err(|e| {
        if let Some(s) = e.downcast_ref::<&str>() {
            format!("PANIC: {s}")
        } else if let Some(s) = e.downcast_ref::<String>() {
            format!("PANIC: {s}")
        } else {
            "PANIC".to_string()
        }
    })
}

/// Report an accumulated list of mismatches (each already containing its input description) and fail.
pub fn assert_no_mismatch(test: &str, total: usize, mismatches: &[String]) {
    if mismatches.is_empty() {
        return;
    }
    let show = if std::env::var_os("BZ_DT_ALL").is_some() {
        usize::MAX
    } else {
        8
    };
    let mut s = format!(
        "{test}: {} mismatches in {total} cases; first {}:\n",
        mismatches.len(),
        mismatches.len().min(show)
    );
    for m in mismatches.iter().take(show) {
        s.push_str(m);
        s.push('\n');
    }
    panic!("{s}");
}

// ---------------------------------------------------------------------------------------------------------------
// shared checks
// ---------------------------------------------------------------------------------------------------------------

/// Compare `buff_to_buff_compress` of C and the system under test (whole destination buffer).
pub fn check_b2b_compress(data: &[u8], bs: i32, wf: i32) -> Option<String> {
    let cap = compress_bound(data.len());
    let r = b2b_compress::<CRef>(data, cap, bs, 0, wf);
    let s = match catch(|| b2b_compress::<Sut>(data, cap, bs, 0, wf)) {
        Ok(s) => s,
        Err(p) => return Some(p),
    };
    r.diff(&s)
}

/// Compare `buff_to_buff_decompress` of C and the system under test.
pub fn check_b2b_decompress(stream: &[u8], cap: usize, small: i32) -> Option<String> {
    let r = b2b_decompress::<CRef>(stream, cap, small, 0);
    let s = match catch(|| b2b_decompress::<Sut>(stream, cap, small, 0)) {
        Ok(s) => s,
        Err(p) => return Some(p),
    };
    r.diff(&s)
}

/// Compress with C at (bs, wf), then require: the SUT produces the same bytes; the SUT and C decode them (both
/// `small` modes) to `data`.
pub fn check_full_cycle(data: &[u8], bs: i32, wf: i32) -> Option<String> {
    if let Some(d) = check_b2b_compress(data, bs, wf) {
        return Some(format!("compress bs={bs} wf={wf}: {d}"));
    }
    let st = c_compress(data, bs, wf);
    for small in [0, 1] {
        let cap = data.len() + 1;
        if let Some(d) = check_b2b_decompress(&st, cap, small) {
            return Some(format!("decompress small={small}: {d}"));
        }
        let r = b2b_decompress::<CRef>(&st, cap, small, 0);
        if r.ret != BZ_OK || r.output() != data {
            return Some(format!("C round trip broken (harness bug?): {r:?}"));
        }
    }
    None
}

/// Run `f` over `items` on a few threads; the collected failure messages (in item order).
pub fn par_check<T: Sync>(items: &[T], f: impl Fn(&T) -> Option<String> + Sync) -> Vec<String> {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Mutex;
    let next = AtomicUsize::new(0);
    let res: Mutex<Vec<(usize, String)>> = Mutex::new(Vec::new());
    let nthreads = std::thread::available_parallelism()
        .map_or(2, |n| n.get())
        .clamp(1, 4);
    std::thread::scope(|sc| {
        for _ in 0..nthreads {
            sc.spawn(|| loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                if i >= items.len() {
                    break;
                }
                let r = match catch(|| f(&items[i])) {
                    Ok(r) => r,
                    Err(p) => Some(p),
                };
                if let Some(m) = r {
                    res.lock().unwrap().push((i, m));
                }
            });
        }
    });
    let mut v = res.into_inner().unwrap();
    v.sort_by_key(|x| x.0);
    v.into_iter().map(|x| x.1).collect()
}

// ---------------------------------------------------------------------------------------------------------------
// the high-level (FILE based) API behind one trait
// ---------------------------------------------------------------------------------------------------------------

pub mod fileapi {
    //! `BZ2_bzReadOpen`/`bzWrite`/... : the C original over a real `FILE*`, the Rust port over `StdFile` (a plain
    //! `std::fs::File`) or over [`CFile`] (a real `FILE*` driven through the same libc, for the buffered-stdio and
    //! `ferror` scenarios where `StdFile`'s unbuffered semantics legitimately differ).

    use super::c;
    use bzip2::file::{parse_open_mode, StdFile};
    use bzip2::{BzFile, Stdio};
    use std::ffi::{c_void, CString};
    use std::os::raw::{c_char, c_int, c_uint};
    use std::path::Path;

    mod cio {
        use std::ffi::c_void;
        use std::os::raw::{c_char, c_int};
        extern "C" {
            pub fn fopen(path: *const c_char, mode: *const c_char) -> *mut c_void;
            pub fn fclose(f: *mut c_void) -> c_int;
            pub fn fread(p: *mut c_void, s: usize, n: usize, f: *mut c_void) -> usize;
            pub fn fwrite(p: *const c_void, s: usize, n: usize, f: *mut c_void) -> usize;
            pub fn ferror(f: *mut c_void) -> c_int;
            pub fn fflush(f: *mut c_void) -> c_int;
            pub fn fgetc(f: *mut c_void) -> c_int;
            pub fn ungetc(c: c_int, f: *mut c_void) -> c_int;
        }
    }

    /// A C `FILE*` (not closed on drop; `Stdio::fclose` closes it).
    pub struct CFile(pub *mut c_void);

    // SAFETY: a FILE* may be moved between threads; each is used by one test thread at a time.
    unsafe impl Send for CFile {}

    fn cpath(p: &Path) -> CString {
        CString::new(p.to_str().unwrap()).unwrap()
    }

    impl CFile {
        pub fn open(p: &Path, mode: &str) -> Option<CFile> {
            let m = CString::new(mode).unwrap();
            // SAFETY: valid NUL-terminated strings.
            let f = unsafe { cio::fopen(cpath(p).as_ptr(), m.as_ptr()) };
            if f.is_null() {
                None
            } else {
                Some(CFile(f))
            }
        }
    }

    impl Stdio for CFile {
        fn fread(&mut self, buf: &mut [u8]) -> usize {
            // SAFETY: buf valid for its length; self.0 a live FILE*.
            unsafe { cio::fread(buf.as_mut_ptr() as *mut c_void, 1, buf.len(), self.0) }
        }
        fn fwrite(&mut self, buf: &[u8]) -> usize {
            // SAFETY: as above.
            unsafe { cio::fwrite(buf.as_ptr() as *const c_void, 1, buf.len(), self.0) }
        }
        fn ferror(&self) -> bool {
            // SAFETY: live FILE*.
            unsafe { cio::ferror(self.0) != 0 }
        }
        fn fflush(&mut self) -> bool {
            // SAFETY: live FILE*.
            unsafe { cio::fflush(self.0) == 0 }
        }
        fn feof_peek(&mut self) -> bool {
            // SAFETY: live FILE*.
            unsafe {
                let ch = cio::fgetc(self.0);
                if ch == -1 {
                    return true;
                }
                cio::ungetc(ch, self.0);
                false
            }
        }
        fn is_std_stream(&self) -> bool {
            false
        }
        fn fclose(self) {
            // SAFETY: live FILE*, consumed.
            unsafe {
                cio::fclose(self.0);
            }
        }
    }

    /// Result of a close: the file back, or the handle when the library left it alive (as the C does on a
    /// SEQUENCE_ERROR close).
    pub type Closed<F, H> = Result<F, H>;

    pub trait FileApi {
        type F;
        type H;
        const NAME: &'static str;
        fn open_read(p: &Path) -> Self::F;
        fn open_write(p: &Path) -> Self::F;
        /// Open with an arbitrary stdio mode string (`"r"`, `"w"`, `"r+"` ...) through C stdio / std (error scenarios).
        fn open_mode(p: &Path, mode: &str) -> Option<Self::F>;
        /// `fread` of `n` bytes straight on the file (to provoke a sticky error), returns bytes read.
        fn file_fread(f: &mut Self::F, n: usize) -> usize;
        fn file_fwrite(f: &mut Self::F, d: &[u8]) -> usize;
        fn file_ferror(f: &Self::F) -> bool;
        fn file_feof_peek(f: &mut Self::F) -> bool;
        fn file_close(f: Self::F);
        fn read_open(
            f: Self::F,
            v: i32,
            small: i32,
            unused: Option<&[u8]>,
        ) -> Result<Self::H, (i32, Self::F)>;
        fn write_open(f: Self::F, bs: i32, v: i32, wf: i32) -> Result<Self::H, (i32, Self::F)>;
        fn read(h: &mut Self::H, buf: &mut [u8]) -> (i32, i32);
        fn write(h: &mut Self::H, buf: &[u8]) -> i32;
        fn read_get_unused(h: &mut Self::H) -> (i32, Vec<u8>);
        fn read_close(h: Self::H) -> (i32, Closed<Self::F, Self::H>);
        fn write_close64(h: Self::H, abandon: bool) -> (i32, u64, u64, Closed<Self::F, Self::H>);
        fn write_close(h: Self::H, abandon: bool) -> (i32, u32, u32, Closed<Self::F, Self::H>);
        fn bzerror(h: &Self::H) -> (String, i32);
        fn bzopen(p: &Path, mode: &str) -> Option<Self::H>;
        fn bzread(h: &mut Self::H, buf: &mut [u8]) -> i32;
        fn bzwrite(h: &mut Self::H, buf: &[u8]) -> i32;
        fn bzflush(h: &mut Self::H) -> i32;
        fn bzclose(h: Self::H);
    }

    // ---------------------------------------------------------------- the C original

    pub struct CRefFile;
    pub struct CH {
        ptr: *mut c::ffi::BzFile,
        f: CFile,
    }

    // SAFETY: used by one thread at a time.
    unsafe impl Send for CH {}

    impl FileApi for CRefFile {
        type F = CFile;
        type H = CH;
        const NAME: &'static str = "C";
        fn open_read(p: &Path) -> CFile {
            CFile::open(p, "rb").expect("fopen rb")
        }
        fn open_write(p: &Path) -> CFile {
            CFile::open(p, "wb").expect("fopen wb")
        }
        fn open_mode(p: &Path, mode: &str) -> Option<CFile> {
            CFile::open(p, mode)
        }
        fn file_fread(f: &mut CFile, n: usize) -> usize {
            Stdio::fread(f, &mut vec![0u8; n])
        }
        fn file_fwrite(f: &mut CFile, d: &[u8]) -> usize {
            Stdio::fwrite(f, d)
        }
        fn file_ferror(f: &CFile) -> bool {
            Stdio::ferror(f)
        }
        fn file_feof_peek(f: &mut CFile) -> bool {
            Stdio::feof_peek(f)
        }
        fn file_close(f: CFile) {
            Stdio::fclose(f)
        }
        fn read_open(
            f: CFile,
            v: i32,
            small: i32,
            unused: Option<&[u8]>,
        ) -> Result<CH, (i32, CFile)> {
            let mut err: c_int = 0;
            let (up, un) = match unused {
                Some(u) => (u.as_ptr() as *mut c_void, u.len() as c_int),
                None => (std::ptr::null_mut(), 0),
            };
            // SAFETY: f.0 is a live FILE*; the unused buffer is valid for its length.
            let ptr = unsafe { c::ffi::BZ2_bzReadOpen(&mut err, f.0 as *mut _, v, small, up, un) };
            if ptr.is_null() {
                Err((err, f))
            } else {
                Ok(CH { ptr, f })
            }
        }
        fn write_open(f: CFile, bs: i32, v: i32, wf: i32) -> Result<CH, (i32, CFile)> {
            let mut err: c_int = 0;
            // SAFETY: live FILE*.
            let ptr = unsafe { c::ffi::BZ2_bzWriteOpen(&mut err, f.0 as *mut _, bs, v, wf) };
            if ptr.is_null() {
                Err((err, f))
            } else {
                Ok(CH { ptr, f })
            }
        }
        fn read(h: &mut CH, buf: &mut [u8]) -> (i32, i32) {
            let mut err: c_int = 0;
            // SAFETY: valid handle and buffer.
            let n = unsafe {
                c::ffi::BZ2_bzRead(
                    &mut err,
                    h.ptr,
                    buf.as_mut_ptr() as *mut c_void,
                    buf.len() as c_int,
                )
            };
            (err, n)
        }
        fn write(h: &mut CH, buf: &[u8]) -> i32 {
            let mut err: c_int = 0;
            // SAFETY: valid handle and buffer.
            unsafe {
                c::ffi::BZ2_bzWrite(
                    &mut err,
                    h.ptr,
                    buf.as_ptr() as *mut c_void,
                    buf.len() as c_int,
                )
            };
            err
        }
        fn read_get_unused(h: &mut CH) -> (i32, Vec<u8>) {
            let mut err: c_int = 0;
            let mut p: *mut c_void = std::ptr::null_mut();
            let mut n: c_int = 0;
            // SAFETY: valid handle; out-parameters are valid.
            unsafe { c::ffi::BZ2_bzReadGetUnused(&mut err, h.ptr, &mut p, &mut n) };
            let v = if err == 0 && n > 0 {
                // SAFETY: C guarantees p points at n readable bytes inside the handle.
                unsafe { std::slice::from_raw_parts(p as *const u8, n as usize).to_vec() }
            } else {
                Vec::new()
            };
            (err, v)
        }
        fn read_close(h: CH) -> (i32, Closed<CFile, CH>) {
            let mut err: c_int = 0;
            // SAFETY: valid handle. On SEQUENCE_ERROR the C returns without freeing it.
            unsafe { c::ffi::BZ2_bzReadClose(&mut err, h.ptr) };
            if err == super::BZ_SEQUENCE_ERROR {
                (err, Err(h))
            } else {
                (err, Ok(h.f))
            }
        }
        fn write_close64(h: CH, abandon: bool) -> (i32, u64, u64, Closed<CFile, CH>) {
            let mut err: c_int = 0;
            let (mut il, mut ih, mut ol, mut oh): (c_uint, c_uint, c_uint, c_uint) = (0, 0, 0, 0);
            // SAFETY: valid handle; out-parameters valid.
            unsafe {
                c::ffi::BZ2_bzWriteClose64(
                    &mut err,
                    h.ptr,
                    abandon as c_int,
                    &mut il,
                    &mut ih,
                    &mut ol,
                    &mut oh,
                )
            };
            let (i, o) = (
                ((ih as u64) << 32) | il as u64,
                ((oh as u64) << 32) | ol as u64,
            );
            if is_alive_after_write_close(err) {
                (err, i, o, Err(h))
            } else {
                (err, i, o, Ok(h.f))
            }
        }
        fn write_close(h: CH, abandon: bool) -> (i32, u32, u32, Closed<CFile, CH>) {
            let mut err: c_int = 0;
            let (mut i, mut o): (c_uint, c_uint) = (0, 0);
            // SAFETY: valid handle; out-parameters valid.
            unsafe { c::ffi::BZ2_bzWriteClose(&mut err, h.ptr, abandon as c_int, &mut i, &mut o) };
            if is_alive_after_write_close(err) {
                (err, i, o, Err(h))
            } else {
                (err, i, o, Ok(h.f))
            }
        }
        fn bzerror(h: &CH) -> (String, i32) {
            let mut e: c_int = 0;
            // SAFETY: valid handle; returns a static string.
            let s = unsafe { std::ffi::CStr::from_ptr(c::ffi::BZ2_bzerror(h.ptr, &mut e)) };
            (s.to_string_lossy().into_owned(), e)
        }
        fn bzopen(p: &Path, mode: &str) -> Option<CH> {
            let m = CString::new(mode).unwrap();
            // SAFETY: valid strings. BZ2_bzopen owns the FILE (closed by BZ2_bzclose); we keep a dummy CFile.
            let ptr = unsafe { c::ffi::BZ2_bzopen(cpath(p).as_ptr(), m.as_ptr()) };
            if ptr.is_null() {
                None
            } else {
                Some(CH {
                    ptr,
                    f: CFile(std::ptr::null_mut()),
                })
            }
        }
        fn bzread(h: &mut CH, buf: &mut [u8]) -> i32 {
            // SAFETY: valid handle and buffer.
            unsafe {
                c::ffi::BZ2_bzread(h.ptr, buf.as_mut_ptr() as *mut c_void, buf.len() as c_int)
            }
        }
        fn bzwrite(h: &mut CH, buf: &[u8]) -> i32 {
            // SAFETY: valid handle and buffer.
            unsafe { c::ffi::BZ2_bzwrite(h.ptr, buf.as_ptr() as *mut c_void, buf.len() as c_int) }
        }
        fn bzflush(h: &mut CH) -> i32 {
            // SAFETY: valid handle.
            unsafe { c::ffi::BZ2_bzflush(h.ptr) }
        }
        fn bzclose(h: CH) {
            // SAFETY: valid handle; frees it and closes its FILE.
            unsafe { c::ffi::BZ2_bzclose(h.ptr) }
        }
    }

    /// `BZ2_bzWriteClose*` returns early (handle kept) on exactly these three errors: SEQUENCE_ERROR (read handle),
    /// IO_ERROR from `ferror` before finishing, and IO_ERROR/other errors from the finishing loop.
    /// It only frees the handle after reaching the end; every error leaves the handle alive.
    fn is_alive_after_write_close(err: i32) -> bool {
        err != super::BZ_OK
    }

    // ---------------------------------------------------------------- the Rust port

    /// How a Rust `Stdio` is opened in the tests.
    pub trait OpenFile: Stdio + Sized {
        fn open_r(p: &Path) -> Self;
        fn open_w(p: &Path) -> Self;
        fn open_m(p: &Path, mode: &str) -> Option<Self>;
        fn bzopen(p: &Path, mode: &str) -> Option<BzFile<Self>>;
    }

    impl OpenFile for StdFile {
        fn open_r(p: &Path) -> Self {
            StdFile::open(p.to_str(), false).expect("open r")
        }
        fn open_w(p: &Path) -> Self {
            StdFile::open(p.to_str(), true).expect("open w")
        }
        fn open_m(p: &Path, mode: &str) -> Option<Self> {
            let f = match mode {
                "r" | "rb" => std::fs::File::open(p),
                "w" | "wb" => std::fs::File::create(p),
                _ => panic!("StdFile::open_m: unsupported mode {mode}"),
            };
            f.ok().map(StdFile::from_file)
        }
        fn bzopen(p: &Path, mode: &str) -> Option<BzFile<Self>> {
            bzip2::file::bzopen(p.to_str(), Some(mode))
        }
    }

    impl OpenFile for CFile {
        fn open_r(p: &Path) -> Self {
            CFile::open(p, "rb").expect("fopen rb")
        }
        fn open_w(p: &Path) -> Self {
            CFile::open(p, "wb").expect("fopen wb")
        }
        fn open_m(p: &Path, mode: &str) -> Option<Self> {
            CFile::open(p, mode)
        }
        fn bzopen(p: &Path, mode: &str) -> Option<BzFile<Self>> {
            let (_, writing, _) = parse_open_mode(mode);
            let fp = CFile::open(p, if writing { "wb" } else { "rb" })?;
            bzip2::file::bzopen_with(fp, mode)
        }
    }

    pub struct RsFile<F>(std::marker::PhantomData<F>);

    impl<F: OpenFile> FileApi for RsFile<F> {
        type F = F;
        type H = BzFile<F>;
        const NAME: &'static str = "Rust";
        fn open_read(p: &Path) -> F {
            F::open_r(p)
        }
        fn open_write(p: &Path) -> F {
            F::open_w(p)
        }
        fn open_mode(p: &Path, mode: &str) -> Option<F> {
            F::open_m(p, mode)
        }
        fn file_fread(f: &mut F, n: usize) -> usize {
            f.fread(&mut vec![0u8; n])
        }
        fn file_fwrite(f: &mut F, d: &[u8]) -> usize {
            f.fwrite(d)
        }
        fn file_ferror(f: &F) -> bool {
            f.ferror()
        }
        fn file_feof_peek(f: &mut F) -> bool {
            f.feof_peek()
        }
        fn file_close(f: F) {
            f.fclose()
        }
        fn read_open(
            f: F,
            v: i32,
            small: i32,
            unused: Option<&[u8]>,
        ) -> Result<BzFile<F>, (i32, F)> {
            BzFile::read_open(f, v, small, unused)
        }
        fn write_open(f: F, bs: i32, v: i32, wf: i32) -> Result<BzFile<F>, (i32, F)> {
            BzFile::write_open(f, bs, v, wf)
        }
        fn read(h: &mut BzFile<F>, buf: &mut [u8]) -> (i32, i32) {
            h.read(buf)
        }
        fn write(h: &mut BzFile<F>, buf: &[u8]) -> i32 {
            h.write(buf)
        }
        fn read_get_unused(h: &mut BzFile<F>) -> (i32, Vec<u8>) {
            let (e, u) = h.read_get_unused();
            (e, u.to_vec())
        }
        fn read_close(h: BzFile<F>) -> (i32, Closed<F, BzFile<F>>) {
            h.read_close()
        }
        fn write_close64(h: BzFile<F>, abandon: bool) -> (i32, u64, u64, Closed<F, BzFile<F>>) {
            h.write_close64(abandon)
        }
        fn write_close(h: BzFile<F>, abandon: bool) -> (i32, u32, u32, Closed<F, BzFile<F>>) {
            h.write_close(abandon)
        }
        fn bzerror(h: &BzFile<F>) -> (String, i32) {
            let (s, e) = h.bzerror();
            (s.to_string(), e)
        }
        fn bzopen(p: &Path, mode: &str) -> Option<BzFile<F>> {
            F::bzopen(p, mode)
        }
        fn bzread(h: &mut BzFile<F>, buf: &mut [u8]) -> i32 {
            h.bzread(buf)
        }
        fn bzwrite(h: &mut BzFile<F>, buf: &[u8]) -> i32 {
            h.bzwrite(buf)
        }
        fn bzflush(h: &mut BzFile<F>) -> i32 {
            h.bzflush()
        }
        fn bzclose(h: BzFile<F>) {
            h.bzclose()
        }
    }

    /// Rust port over a plain `std::fs::File`.
    #[cfg(not(feature = "selftest-c"))]
    pub type SutFile = RsFile<StdFile>;
    /// Rust port over a real `FILE*` (same libc stdio as the C original).
    #[cfg(not(feature = "selftest-c"))]
    pub type SutCFile = RsFile<CFile>;
    #[cfg(feature = "selftest-c")]
    pub type SutFile = CRefFile;
    #[cfg(feature = "selftest-c")]
    pub type SutCFile = CRefFile;

    #[allow(unused)]
    fn _unused(_: *const c_char) {}
}

pub mod cli;
