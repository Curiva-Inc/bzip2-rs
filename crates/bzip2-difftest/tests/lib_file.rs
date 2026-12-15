//! Test 7: the high-level (`FILE*`) API against the C original: `BZ2_bzReadOpen`/`bzRead`/`bzReadGetUnused`/
//! `bzReadClose`, `bzWriteOpen`/`bzWrite`/`bzWriteClose`/`bzWriteClose64`, and the zlib-style
//! `bzopen`/`bzread`/`bzwrite`/`bzflush`/`bzclose`/`bzerror` wrappers.
//!
//! Every scenario is a generic driver over [`FileApi`] that records an event log (every return value, every bzerror,
//! a hash of every byte read, the totals of every close) plus the bytes of the file produced. The same driver runs over
//! the C original (`CRefFile`, a real `FILE*`), the port over a plain `std::fs::File` (`SutFile`) and the port over a
//! real `FILE*` (`SutCFile`); the logs and files must be identical. The scenarios that depend on libc stdio semantics
//! (`ferror` on a wrongly-moded `FILE*`, `/dev/full`, buffering) compare the C against `SutCFile` only, where
//! `StdFile`'s unbuffered behaviour legitimately differs.
//!
//! Not representable (undefined behaviour in the C, or unconstructible through the slice API, so not compared): any
//! call on a handle after `bzReadClose`/`bzWriteClose` returned `BZ_OK` (the handle is freed; instead the handle left
//! alive by the *failed* closes is exercised), NULL `bzerror`/`b`/`buf` arguments, negative `len`, negative `nUnused`,
//! a `NULL` mode string, `bzdopen`, and `bzopen("")` (which selects stdin/stdout).

use bzip2_difftest::corpus::{self, Sample};
use bzip2_difftest::fileapi::{CRefFile, FileApi, SutCFile, SutFile};
use bzip2_difftest::mutate;
use bzip2_difftest::*;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

// ---------------------------------------------------------------------------------------------------------------
// plumbing
// ---------------------------------------------------------------------------------------------------------------

struct Dir(PathBuf);

impl Dir {
    fn new(tag: &str) -> Dir {
        static N: AtomicUsize = AtomicUsize::new(0);
        let p = std::env::temp_dir().join(format!(
            "bzip2-difftest-libfile-{}-{}-{tag}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        Dir(p)
    }
    /// A path no other call of this process has handed out.
    fn fresh(&self, stem: &str) -> PathBuf {
        static N: AtomicUsize = AtomicUsize::new(0);
        self.0
            .join(format!("{}-{stem}", N.fetch_add(1, Ordering::Relaxed)))
    }
    /// A fresh file holding `data`.
    fn file(&self, stem: &str, data: &[u8]) -> PathBuf {
        let p = self.fresh(stem);
        std::fs::write(&p, data).unwrap();
        p
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Event log of one driver run plus the bytes it read/wrote.
#[derive(Default, Debug)]
struct Run {
    ev: Vec<String>,
    out: Vec<u8>,
}

impl Run {
    fn e(&mut self, s: String) {
        self.ev.push(s);
    }
    fn diff(&self, o: &Run) -> Option<String> {
        let n = self.ev.len().min(o.ev.len());
        for i in 0..n {
            if self.ev[i] != o.ev[i] {
                let lo = i.saturating_sub(2);
                return Some(format!(
                    "event {i} differs\n    ref: {}\n    sut: {}\n    preceding: {:?}",
                    self.ev[i],
                    o.ev[i],
                    &self.ev[lo..i]
                ));
            }
        }
        if self.ev.len() != o.ev.len() {
            return Some(format!(
                "event count differs (ref {} vs sut {}); first extra: {:?}",
                self.ev.len(),
                o.ev.len(),
                if self.ev.len() > n {
                    &self.ev[n]
                } else {
                    &o.ev[n]
                }
            ));
        }
        bytes_diff("file/data bytes", &self.out, &o.out)
    }
}

fn hs(b: &[u8]) -> String {
    format!("{}B#{:016x}", b.len(), fnv(FNV_INIT, b))
}

/// Run a driver over the C original, the port over `StdFile` and the port over a real `FILE*`; `(C run, first
/// mismatch)`. The arguments are evaluated once per implementation, so they must be pure.
macro_rules! tri {
    ($f:ident ( $($a:expr),* $(,)? )) => {{
        let rc = $f::<CRefFile>($($a),*);
        let mut bad: Option<String> = None;
        match catch(|| $f::<SutFile>($($a),*)) {
            Ok(r) => {
                if let Some(d) = rc.diff(&r) {
                    bad = Some(format!("{} [Rust over StdFile]: {d}", stringify!($f)));
                }
            }
            Err(p) => bad = Some(format!("{} [Rust over StdFile]: {p}", stringify!($f))),
        }
        if bad.is_none() {
            match catch(|| $f::<SutCFile>($($a),*)) {
                Ok(r) => {
                    if let Some(d) = rc.diff(&r) {
                        bad = Some(format!("{} [Rust over FILE*]: {d}", stringify!($f)));
                    }
                }
                Err(p) => bad = Some(format!("{} [Rust over FILE*]: {p}", stringify!($f))),
            }
        }
        (rc, bad)
    }};
}

/// As [`tri!`] but only the `FILE*` flavour of the port (stdio-semantics scenarios).
macro_rules! duo {
    ($f:ident ( $($a:expr),* $(,)? )) => {{
        let rc = $f::<CRefFile>($($a),*);
        let mut bad: Option<String> = None;
        match catch(|| $f::<SutCFile>($($a),*)) {
            Ok(r) => {
                if let Some(d) = rc.diff(&r) {
                    bad = Some(format!("{} [Rust over FILE*]: {d}", stringify!($f)));
                }
            }
            Err(p) => bad = Some(format!("{} [Rust over FILE*]: {p}", stringify!($f))),
        }
        (rc, bad)
    }};
}

fn comp(data: &[u8], bs: i32, wf: i32) -> Vec<u8> {
    c_compress(data, bs, wf)
}

// ---------------------------------------------------------------------------------------------------------------
// reading drivers
// ---------------------------------------------------------------------------------------------------------------

/// After this many calls the chunk size becomes 65536, so tiny chunk patterns stay cheap on big outputs.
const GUARD: usize = 3000;
const HARD_CAP: usize = 5_000_000;

fn rd_open<A: FileApi>(
    r: &mut Run,
    p: &Path,
    v: i32,
    small: i32,
    unused: Option<&[u8]>,
) -> Option<A::H> {
    let f = A::open_read(p);
    match A::read_open(f, v, small, unused) {
        Ok(h) => {
            r.e("bzReadOpen -> handle".to_string());
            Some(h)
        }
        Err((e, f)) => {
            r.e(format!("bzReadOpen -> NULL err={}", code_name(e)));
            A::file_close(f);
            None
        }
    }
}

/// bzReadClose; the file back unless the C left the handle alive (then `bzclose` finishes it).
fn rd_close_keep<A: FileApi>(r: &mut Run, h: A::H) -> Option<A::F> {
    let (e, c) = A::read_close(h);
    r.e(format!(
        "bzReadClose err={} alive={}",
        code_name(e),
        c.is_err()
    ));
    match c {
        Ok(f) => Some(f),
        Err(h) => {
            A::bzclose(h);
            None
        }
    }
}

fn rd_close<A: FileApi>(r: &mut Run, h: A::H) {
    if let Some(f) = rd_close_keep::<A>(r, h) {
        A::file_close(f);
    }
}

fn note_bzerror<A: FileApi>(r: &mut Run, h: &A::H) {
    let (s, e) = A::bzerror(h);
    r.e(format!("bzerror -> {s} {e}"));
}

fn rd_call<A: FileApi>(r: &mut Run, h: &mut A::H, len: usize) -> i32 {
    let mut buf = vec![0u8; len];
    let (err, n) = A::read(h, &mut buf);
    let got: &[u8] = if n > 0 && (n as usize) <= len {
        &buf[..n as usize]
    } else {
        &[]
    };
    r.e(format!(
        "bzRead(len={len}) -> n={n} err={} data={}",
        code_name(err),
        hs(got)
    ));
    r.out.extend_from_slice(got);
    note_bzerror::<A>(r, h);
    err
}

/// `bzRead` with cycling chunk sizes until it reports anything but `BZ_OK`; that code.
fn read_loop<A: FileApi>(r: &mut Run, h: &mut A::H, sizes: &[usize]) -> i32 {
    let mut i = 0usize;
    loop {
        let len = if i < GUARD {
            sizes[i % sizes.len()]
        } else {
            65536
        };
        i += 1;
        let err = rd_call::<A>(r, h, len);
        if err != BZ_OK {
            return err;
        }
        if i > HARD_CAP || r.out.len() > (1 << 28) {
            r.e("hard cap".to_string());
            return BZ_OK;
        }
    }
}

fn get_unused<A: FileApi>(r: &mut Run, h: &mut A::H) -> Vec<u8> {
    let (e, u) = A::read_get_unused(h);
    r.e(format!(
        "bzReadGetUnused -> err={} unused={}",
        code_name(e),
        hs(&u)
    ));
    note_bzerror::<A>(r, h);
    u
}

/// One handle over the whole file: read to the end or the first error, then probe every follow-up call.
fn read_whole<A: FileApi>(p: &Path, small: i32, sizes: &[usize], post: usize) -> Run {
    let mut r = Run::default();
    let Some(mut h) = rd_open::<A>(&mut r, p, 0, small, None) else {
        return r;
    };
    let err = read_loop::<A>(&mut r, &mut h, sizes);
    if err == BZ_STREAM_END {
        get_unused::<A>(&mut r, &mut h);
        get_unused::<A>(&mut r, &mut h); // second call: lastErr is BZ_OK now -> SEQUENCE_ERROR
        rd_call::<A>(&mut r, &mut h, 16); // read past the end
        get_unused::<A>(&mut r, &mut h);
    } else {
        for _ in 0..post {
            rd_call::<A>(&mut r, &mut h, 64);
        }
        get_unused::<A>(&mut r, &mut h);
    }
    rd_close::<A>(&mut r, h);
    r
}

/// The way `bzip2.c` reads concatenated streams: re-open with the unused bytes until the file ends.
fn multi_stream<A: FileApi>(p: &Path, small: i32, sizes: &[usize]) -> Run {
    let mut r = Run::default();
    let mut f = A::open_read(p);
    let mut unused: Vec<u8> = Vec::new();
    for round in 0..64 {
        r.e(format!("round {round} unused={}", hs(&unused)));
        let un = if unused.is_empty() {
            None
        } else {
            Some(&unused[..])
        };
        let mut h = match A::read_open(f, 0, small, un) {
            Ok(h) => h,
            Err((e, f2)) => {
                r.e(format!("bzReadOpen -> NULL err={}", code_name(e)));
                A::file_close(f2);
                return r;
            }
        };
        let err = read_loop::<A>(&mut r, &mut h, sizes);
        if err != BZ_STREAM_END {
            rd_close::<A>(&mut r, h);
            return r;
        }
        unused = get_unused::<A>(&mut r, &mut h);
        f = match rd_close_keep::<A>(&mut r, h) {
            Some(f) => f,
            None => return r,
        };
        if unused.is_empty() && A::file_feof_peek(&mut f) {
            r.e("clean end of file".to_string());
            A::file_close(f);
            return r;
        }
    }
    r.e("round limit".to_string());
    A::file_close(f);
    r
}

/// Reading through the zlib-style wrappers.
fn bz_read_only<A: FileApi>(p: &Path, mode: &str, sizes: &[usize]) -> Run {
    bz_session::<A>(p, Input::Leave, mode, &[], sizes)
}

enum Input<'a> {
    Bytes(&'a [u8]),
    /// a special file such as /dev/full
    Leave,
}

fn snapshot(p: &Path) -> Vec<u8> {
    if p.is_file() {
        std::fs::read(p).unwrap()
    } else {
        Vec::new()
    }
}

/// `bzopen(p, mode)`, then through the wrapper API: a zero-length read, a read loop, one read past the end, writes
/// (a zero-length one included), `bzflush`, `bzclose`; whichever of these the handle's direction rejects is recorded
/// too. The file left behind is part of the result.
fn bz_session<A: FileApi>(
    p: &Path,
    input: Input,
    mode: &str,
    wdata: &[u8],
    sizes: &[usize],
) -> Run {
    let mut r = Run::default();
    match input {
        Input::Bytes(b) => std::fs::write(p, b).unwrap(),
        Input::Leave => {}
    }
    let Some(mut h) = A::bzopen(p, mode) else {
        r.e(format!("bzopen({mode:?}) -> NULL"));
        r.out = snapshot(p);
        return r;
    };
    r.e(format!("bzopen({mode:?}) -> handle"));
    let n = A::bzread(&mut h, &mut []);
    r.e(format!("bzread(0) -> {n}"));
    note_bzerror::<A>(&mut r, &h);
    let mut i = 0usize;
    loop {
        let len = if i < GUARD {
            sizes[i % sizes.len()]
        } else {
            65536
        };
        i += 1;
        let mut buf = vec![0u8; len];
        let n = A::bzread(&mut h, &mut buf);
        let got: &[u8] = if n > 0 && (n as usize) <= len {
            &buf[..n as usize]
        } else {
            &[]
        };
        r.e(format!("bzread(len={len}) -> {n} data={}", hs(got)));
        r.out.extend_from_slice(got);
        note_bzerror::<A>(&mut r, &h);
        if n <= 0 || i > HARD_CAP || r.out.len() > (1 << 28) {
            break;
        }
    }
    let mut buf = [0u8; 16];
    let n = A::bzread(&mut h, &mut buf);
    r.e(format!("bzread past end -> {n}"));
    note_bzerror::<A>(&mut r, &h);
    let n = A::bzwrite(&mut h, &[]);
    r.e(format!("bzwrite(0) -> {n}"));
    note_bzerror::<A>(&mut r, &h);
    let half = wdata.len() / 2;
    for part in [&wdata[..half], &wdata[half..]] {
        if part.is_empty() {
            continue;
        }
        let n = A::bzwrite(&mut h, part);
        r.e(format!("bzwrite({}) -> {n}", part.len()));
        note_bzerror::<A>(&mut r, &h);
    }
    let n = A::bzflush(&mut h);
    r.e(format!("bzflush -> {n}"));
    note_bzerror::<A>(&mut r, &h);
    A::bzclose(h);
    r.out.extend_from_slice(b"|file|");
    r.out.extend_from_slice(&snapshot(p));
    r
}

// ---------------------------------------------------------------------------------------------------------------
// writing drivers
// ---------------------------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug)]
enum Close {
    C64,
    C32,
    Abandon64,
    Abandon32,
    Wrapper,
}

const CLOSES: [Close; 8] = [
    Close::C64,
    Close::C32,
    Close::C64,
    Close::Wrapper,
    Close::C64,
    Close::Abandon64,
    Close::Abandon32,
    Close::C64,
];

/// Finish a write handle in the given way, record everything, and release the handle and file.
fn wr_finish<A: FileApi>(r: &mut Run, h: A::H, close: Close) {
    let (res, h_or_f) = match close {
        Close::C64 | Close::Abandon64 => {
            let abandon = matches!(close, Close::Abandon64);
            let (e, i, o, c) = A::write_close64(h, abandon);
            (
                format!(
                    "bzWriteClose64(abandon={abandon}) -> err={} in={i} out={o} alive={}",
                    code_name(e),
                    c.is_err()
                ),
                c,
            )
        }
        Close::C32 | Close::Abandon32 => {
            let abandon = matches!(close, Close::Abandon32);
            let (e, i, o, c) = A::write_close(h, abandon);
            (
                format!(
                    "bzWriteClose(abandon={abandon}) -> err={} in={i} out={o} alive={}",
                    code_name(e),
                    c.is_err()
                ),
                c,
            )
        }
        Close::Wrapper => {
            A::bzclose(h);
            r.e("bzclose".to_string());
            return;
        }
    };
    r.e(res);
    match h_or_f {
        Ok(f) => A::file_close(f),
        Err(h) => {
            note_bzerror::<A>(r, &h);
            A::bzclose(h);
        }
    }
}

fn write_file<A: FileApi>(
    dir: &Dir,
    data: &[u8],
    bs: i32,
    v: i32,
    wf: i32,
    chunks: &[usize],
    close: Close,
) -> Run {
    let p = dir.fresh("w.bz2");
    let mut r = Run::default();
    let f = A::open_write(&p);
    match A::write_open(f, bs, v, wf) {
        Err((e, f)) => {
            r.e(format!("bzWriteOpen -> NULL err={}", code_name(e)));
            A::file_close(f);
        }
        Ok(mut h) => {
            r.e("bzWriteOpen -> handle".to_string());
            let mut pos = 0usize;
            let mut i = 0usize;
            loop {
                let len = chunks[i % chunks.len()].min(data.len() - pos);
                i += 1;
                let e = A::write(&mut h, &data[pos..pos + len]);
                pos += len;
                r.e(format!("bzWrite(len={len}) -> err={}", code_name(e)));
                note_bzerror::<A>(&mut r, &h);
                if e != BZ_OK || (pos >= data.len() && (len > 0 || data.is_empty())) {
                    break;
                }
            }
            wr_finish::<A>(&mut r, h, close);
        }
    }
    r.out = snapshot(&p);
    let _ = std::fs::remove_file(&p);
    r
}

// ---------------------------------------------------------------------------------------------------------------
// patterns
// ---------------------------------------------------------------------------------------------------------------

const MAX: usize = usize::MAX;

fn write_patterns(len: usize) -> Vec<&'static [usize]> {
    let mut v: Vec<&'static [usize]> = vec![
        &[MAX],
        &[4999, 1],
        &[5000],
        &[5001, 17, 0, 100000],
        &[65536, 3],
    ];
    if len <= 3000 {
        v.push(&[1]);
        v.push(&[7, 0, 3]);
    }
    v
}

/// Read-chunk patterns for an output of `len` bytes; includes exact-fit and one-too-big reads.
fn read_patterns(len: usize) -> Vec<Vec<usize>> {
    let mut v: Vec<Vec<usize>> = vec![
        vec![1],
        vec![1, 0, 3, 2, 5, 64, 7],
        vec![4999],
        vec![5000],
        vec![5001, 1],
        vec![65536],
        vec![len.max(1)],
        vec![len + 1],
    ];
    if len > 2 {
        v.push(vec![len - 1, 1]);
    }
    v
}

fn pick(v: &[Vec<usize>], i: usize) -> &[usize] {
    &v[i % v.len()]
}

// ---------------------------------------------------------------------------------------------------------------
// writing tests
// ---------------------------------------------------------------------------------------------------------------

struct WCase<'a> {
    name: String,
    data: &'a [u8],
    bs: i32,
    wf: i32,
    chunks: &'static [usize],
    close: Close,
}

fn run_wcase(dir: &Dir, c: &WCase) -> Option<String> {
    let desc = |d: String| {
        format!(
            "{} ({} bytes) bs={} wf={} chunks={:?} close={:?}: {d}",
            c.name,
            c.data.len(),
            c.bs,
            c.wf,
            c.chunks,
            c.close
        )
    };
    let (rc, bad) = tri!(write_file(dir, c.data, c.bs, 0, c.wf, c.chunks, c.close));
    if let Some(b) = bad {
        return Some(desc(b));
    }
    // harness sanity: a completed write decodes (C) to the input, and unless the input ends exactly one byte past a
    // block's capacity (where `BZ_RUN` + `BZ_FINISH` legitimately splits blocks differently from the one-shot
    // buffer API: the RLE1 state holds one pending byte) it is exactly the buffer API's output
    if !matches!(c.close, Close::Abandon64 | Close::Abandon32) {
        let back = b2b_decompress::<CRef>(&rc.out, c.data.len() + 1, 0, 0);
        if back.ret != BZ_OK || back.output() != c.data {
            return Some(desc(format!(
                "C file output does not decode to the input: {back:?}"
            )));
        }
        if !c.name.starts_with("boundary-") {
            let want = comp(c.data, c.bs, c.wf);
            if let Some(d) = bytes_diff("C file output vs C buffer output", &want, &rc.out) {
                return Some(desc(d));
            }
        }
    }
    None
}

#[test]
fn write_small_corpus_all_block_sizes_and_work_factors() {
    let dir = Dir::new("w-small");
    let samples = corpus::small_set();
    let mut cases = Vec::new();
    let mut k = 0usize;
    for s in &samples {
        let pats = write_patterns(s.data.len());
        for bs in 1..=9 {
            for wf in [0, 1, 30, 250] {
                cases.push(WCase {
                    name: s.name.clone(),
                    data: &s.data,
                    bs,
                    wf,
                    chunks: pats[k % pats.len()],
                    close: CLOSES[k % CLOSES.len()],
                });
                k += 1;
            }
        }
    }
    println!("write_small: {} cases x 3 implementations", cases.len());
    let bad = par_check(&cases, |c| run_wcase(&dir, c));
    assert_no_mismatch("write_small_corpus", cases.len(), &bad);
}

#[test]
fn write_standard_corpus() {
    let dir = Dir::new("w-std");
    let samples = corpus::standard();
    let mut cases = Vec::new();
    let mut k = 0usize;
    for s in &samples {
        let pats = write_patterns(s.data.len());
        for bs in [1, 2, 5, 9] {
            for wf in [0, 10, 250] {
                cases.push(WCase {
                    name: s.name.clone(),
                    data: &s.data,
                    bs,
                    wf,
                    chunks: pats[k % pats.len()],
                    close: CLOSES[k % CLOSES.len()],
                });
                k += 1;
            }
        }
    }
    println!("write_standard: {} cases x 3 implementations", cases.len());
    let bad = par_check(&cases, |c| run_wcase(&dir, c));
    assert_no_mismatch("write_standard_corpus", cases.len(), &bad);
}

#[test]
fn write_multiblock_oracle_files_and_fallback_sort() {
    let dir = Dir::new("w-multi");
    let mut samples: Vec<(Sample, Vec<i32>)> = Vec::new();
    for bs in 1..=3 {
        for s in corpus::block_boundary(bs as usize) {
            samples.push((s, vec![bs]));
        }
    }
    for s in corpus::oracle_files() {
        samples.push((s, (1..=9).collect()));
    }
    let mut cases = Vec::new();
    let mut k = 0usize;
    for (s, bss) in &samples {
        for &bs in bss {
            let pats = write_patterns(s.data.len());
            cases.push(WCase {
                name: s.name.clone(),
                data: &s.data,
                bs,
                wf: 30,
                chunks: pats[k % pats.len()],
                close: CLOSES[k % CLOSES.len()],
            });
            k += 1;
        }
    }
    let fb = corpus::fallback_triggers();
    for s in &fb {
        for wf in corpus::LOW_WORK_FACTORS {
            let pats = write_patterns(s.data.len());
            cases.push(WCase {
                name: s.name.clone(),
                data: &s.data,
                bs: 3,
                wf,
                chunks: pats[k % pats.len()],
                close: Close::C64,
            });
            k += 1;
        }
    }
    println!(
        "write_multiblock: {} cases x 3 implementations",
        cases.len()
    );
    let bad = par_check(&cases, |c| run_wcase(&dir, c));
    assert_no_mismatch("write_multiblock", cases.len(), &bad);
}

#[test]
fn write_close_totals_and_late_writes() {
    // exact totals of both close flavours over every size around the limits, plus writes after the stream's first
    // block was flushed (several blocks at block size 1) with the three close kinds
    let dir = Dir::new("w-totals");
    let data = corpus::text(77, 650_000);
    let mut cases = Vec::new();
    for (i, close) in [
        Close::C64,
        Close::C32,
        Close::Abandon64,
        Close::Abandon32,
        Close::Wrapper,
    ]
    .into_iter()
    .enumerate()
    {
        cases.push(WCase {
            name: "text-350000".into(),
            data: &data,
            bs: 1,
            wf: 30,
            chunks: &[65536, 3],
            close,
        });
        cases.push(WCase {
            name: "text-350000".into(),
            data: &data[..100_000 * (i + 1)],
            bs: 1,
            wf: 0,
            chunks: &[MAX],
            close,
        });
    }
    let bad = par_check(&cases, |c| run_wcase(&dir, c));
    assert_no_mismatch("write_close_totals", cases.len(), &bad);
}

// ---------------------------------------------------------------------------------------------------------------
// reading tests
// ---------------------------------------------------------------------------------------------------------------

struct RCase {
    name: String,
    /// the compressed file
    file: Vec<u8>,
    /// length of the decoded data (to size the exact-fit chunk patterns)
    out_len: usize,
}

fn run_rcase(dir: &Dir, c: &RCase, idx: usize) -> Option<String> {
    let p = dir.file("r.bz2", &c.file);
    let pats = read_patterns(c.out_len);
    let mut res = None;
    'o: for small in [0, 1] {
        // every pattern over both flavours would be 18 x 6 runs per case; rotate two patterns per case plus the
        // two extremes so that, over the corpus, each pattern meets each block size and each small flag
        let picks = [0usize, 5, idx % pats.len(), (idx / 2 + 3) % pats.len()];
        for pi in picks {
            let sizes = pick(&pats, pi);
            let (rc, bad) = tri!(read_whole(&p, small, sizes, 2));
            if let Some(b) = bad {
                res = Some(format!("{} small={small} sizes={sizes:?}: {b}", c.name));
                break 'o;
            }
            // harness sanity: the C decodes to what we think it should (only for clean streams)
            if rc.ev.iter().any(|e| e.contains("err=BZ_STREAM_END")) && pi == 0 {
                let want = b2b_decompress::<CRef>(&c.file, c.out_len + 1, small, 0);
                if want.ret == BZ_OK {
                    if let Some(d) =
                        bytes_diff("C bzRead vs C buffer decode", want.output(), &rc.out)
                    {
                        res = Some(format!("{} small={small}: {d}", c.name));
                        break 'o;
                    }
                }
            }
        }
        let (_, bad) = tri!(multi_stream(&p, small, pick(&pats, idx)));
        if let Some(b) = bad {
            res = Some(format!("{} small={small}: {b}", c.name));
            break;
        }
    }
    let _ = std::fs::remove_file(&p);
    res
}

#[test]
fn read_valid_streams_odd_chunks_every_block_size() {
    let dir = Dir::new("r-valid");
    let mut cases = Vec::new();
    let wfs = [0, 1, 30, 250];
    for (i, s) in corpus::small_set().into_iter().enumerate() {
        for bs in 1..=9 {
            cases.push(RCase {
                name: format!("{} bs={bs}", s.name),
                file: comp(&s.data, bs, wfs[(i + bs as usize) % 4]),
                out_len: s.data.len(),
            });
        }
    }
    for (i, s) in corpus::standard().into_iter().enumerate() {
        let bs = 1 + (i as i32 * 4) % 9;
        cases.push(RCase {
            name: format!("{} bs={bs}", s.name),
            file: comp(&s.data, bs, wfs[i % 4]),
            out_len: s.data.len(),
        });
    }
    for bs in [1, 2] {
        for s in corpus::block_boundary(bs) {
            cases.push(RCase {
                name: s.name.clone(),
                file: comp(&s.data, bs as i32, 30),
                out_len: s.data.len(),
            });
        }
    }
    for s in corpus::rle1_edges() {
        cases.push(RCase {
            name: s.name.clone(),
            file: comp(&s.data, 3, 30),
            out_len: s.data.len(),
        });
    }
    println!("read_valid: {} streams", cases.len());
    let idx: Vec<(usize, &RCase)> = cases.iter().enumerate().collect();
    let bad = par_check(&idx, |(i, c)| run_rcase(&dir, c, *i));
    assert_no_mismatch("read_valid", cases.len(), &bad);
}

#[test]
fn read_oracle_samples_and_large_streams() {
    let dir = Dir::new("r-oracle");
    let mut cases = Vec::new();
    let refs = corpus::oracle_files();
    for s in corpus::oracle_bz2() {
        let n = s.name.replace(".bz2", ".ref");
        let want = refs.iter().find(|r| r.name == n).unwrap();
        // the shipped streams decode to the shipped .ref files (C and Rust must both say so)
        let d = b2b_decompress::<CRef>(&s.data, want.data.len() + 1, 0, 0);
        assert_eq!(d.output(), &want.data[..], "{} vs {n}", s.name);
        cases.push(RCase {
            name: s.name.clone(),
            file: s.data.clone(),
            out_len: want.data.len(),
        });
    }
    // a mixed multi-block stream well past 1 MB (text, random, a long run)
    let big = &corpus::large()[3].data[..1_500_000];
    cases.push(RCase {
        name: "large-mixed-1.5MB".into(),
        file: comp(big, 9, 30),
        out_len: big.len(),
    });
    let idx: Vec<(usize, &RCase)> = cases.iter().enumerate().collect();
    let bad = par_check(&idx, |(i, c)| run_rcase(&dir, c, *i));
    assert_no_mismatch("read_oracle_samples", cases.len(), &bad);
}

#[test]
fn read_small_mode_large_multiblock() {
    // `small` decodes through a different table layout; compare it on multi-block, multi-megabyte data too
    let dir = Dir::new("r-small");
    let data = corpus::text(5, 1_200_000);
    let file = comp(&data, 2, 30);
    let p = dir.file("big.bz2", &file);
    for small in [0, 1] {
        for sizes in [&[65536usize][..], &[4999, 1], &[1, 3, 0, 17]] {
            let (rc, bad) = tri!(read_whole(&p, small, sizes, 1));
            assert!(
                bad.is_none(),
                "small={small} sizes={sizes:?}: {}",
                bad.unwrap()
            );
            assert_eq!(
                rc.out, data,
                "small={small} sizes={sizes:?}: C decode is not the input"
            );
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------
// concatenated streams, trailing garbage, bzReadGetUnused
// ---------------------------------------------------------------------------------------------------------------

fn trailers() -> Vec<(&'static str, Vec<u8>)> {
    let mut rng = Rng::new(0xbad_f00d);
    let half = comp(&corpus::text(9, 800), 5, 30);
    vec![
        ("none", vec![]),
        ("one-zero", vec![0]),
        ("B", b"B".to_vec()),
        ("BZ", b"BZ".to_vec()),
        ("BZh", b"BZh".to_vec()),
        ("BZh9", b"BZh9".to_vec()),
        ("BZh0", b"BZh0".to_vec()),
        ("BZh9+block-magic", b"BZh9\x31\x41\x59\x26\x53\x59".to_vec()),
        ("BZh9+eos-magic", b"BZh9\x17\x72\x45\x38\x50\x90".to_vec()),
        (
            "text",
            b"this is trailing garbage, not a bzip2 stream\n".to_vec(),
        ),
        ("random-10", rng.bytes(10)),
        ("random-6000", rng.bytes(6000)),
        ("zeros-5000", vec![0; 5000]),
        ("zeros-5001", vec![0; 5001]),
        ("truncated-stream", half[..half.len() / 2].to_vec()),
        ("truncated-minus-1", half[..half.len() - 1].to_vec()),
    ]
}

fn stream_parts() -> Vec<(&'static str, Vec<u8>, usize)> {
    let t = corpus::text(1, 3000);
    let r = corpus::random_bytes(2, 2000);
    let p = corpus::periodic(7, 70_000);
    vec![
        ("text-bs9", comp(&t, 9, 30), t.len()),
        ("random-bs1", comp(&r, 1, 30), r.len()),
        ("empty", comp(b"", 9, 30), 0),
        ("periodic-bs2", comp(&p, 2, 1), p.len()),
    ]
}

#[test]
fn multi_stream_files_with_trailing_garbage() {
    let dir = Dir::new("r-multi");
    let parts = stream_parts();
    let trs = trailers();
    struct M {
        name: String,
        file: Vec<u8>,
        out_len: usize,
    }
    let mut cases = Vec::new();
    // every ordered selection of 1..=3 parts (with repeats cut to keep it small) x every trailer
    let mut combos: Vec<Vec<usize>> = (0..parts.len()).map(|a| vec![a]).collect();
    for a in 0..parts.len() {
        for b in 0..parts.len() {
            combos.push(vec![a, b]);
        }
    }
    combos.push(vec![0, 1, 2, 3]);
    combos.push(vec![2, 2, 2]);
    combos.push(vec![3, 2, 0]);
    for combo in &combos {
        for (tn, tr) in &trs {
            let mut file = Vec::new();
            let mut out_len = 0;
            let mut name = String::new();
            for &i in combo {
                file.extend_from_slice(&parts[i].1);
                out_len += parts[i].2;
                name.push_str(parts[i].0);
                name.push('+');
            }
            file.extend_from_slice(tr);
            cases.push(M {
                name: format!("{name}trailer={tn}"),
                file,
                out_len,
            });
        }
    }
    println!("multi_stream: {} files", cases.len());
    let idx: Vec<(usize, &M)> = cases.iter().enumerate().collect();
    let bad = par_check(&idx, |(i, c)| {
        let p = dir.file("m.bz2", &c.file);
        let pats = read_patterns(c.out_len);
        let mut res = None;
        for small in [0, 1] {
            let sizes = pick(&pats, *i + small as usize);
            let (_, b1) = tri!(multi_stream(&p, small, sizes));
            let (_, b2) = tri!(read_whole(&p, small, sizes, 1));
            let (_, b3) = tri!(read_whole(&p, small, &[1, 1, 2], 1));
            if let Some(b) = b1.or(b2).or(b3) {
                res = Some(format!("{} small={small} sizes={sizes:?}: {b}", c.name));
                break;
            }
        }
        let _ = std::fs::remove_file(&p);
        res
    });
    assert_no_mismatch("multi_stream", cases.len(), &bad);
}

#[test]
fn multi_stream_unused_straddles_the_5000_byte_buffer() {
    // the unused bytes handed back after STREAM_END come from one 5000-byte fread; move the stream end across that
    // boundary (and the 10000 one) so every split of the buffer occurs, with a second stream after it
    let dir = Dir::new("r-straddle");
    let tail = comp(&corpus::text(44, 700), 9, 30);
    let mut cases: Vec<(String, Vec<u8>, usize)> = Vec::new();
    for (lo, hi, step) in [
        (4700usize, 5200usize, 1usize),
        (9700, 10200, 3),
        (14850, 15150, 2),
    ] {
        for n in (lo..hi).step_by(step) {
            let d = corpus::random_bytes(n as u64, n);
            let mut file = comp(&d, 9, 30);
            let first = file.len();
            file.extend_from_slice(&tail);
            cases.push((
                format!("random-{n} (first stream {first} bytes) + tail"),
                file,
                n + 700,
            ));
        }
    }
    println!("straddle: {} files", cases.len());
    let bad = par_check(&cases, |(name, file, out_len)| {
        let p = dir.file("s.bz2", file);
        let mut res = None;
        for small in [0, 1] {
            let (_, b1) = tri!(multi_stream(&p, small, &[*out_len + 1]));
            let (_, b2) = tri!(read_whole(&p, small, &[4096], 0));
            if let Some(b) = b1.or(b2) {
                res = Some(format!("{name} small={small}: {b}"));
                break;
            }
        }
        let _ = std::fs::remove_file(&p);
        res
    });
    assert_no_mismatch("multi_stream_straddle", cases.len(), &bad);
}

/// `bzReadOpen` with a prefix of the stream passed as `unused` and the rest in the file.
fn read_with_unused<A: FileApi>(p: &Path, unused: &[u8], small: i32, sizes: &[usize]) -> Run {
    let mut r = Run::default();
    let Some(mut h) = rd_open::<A>(&mut r, p, 0, small, Some(unused)) else {
        return r;
    };
    let err = read_loop::<A>(&mut r, &mut h, sizes);
    if err == BZ_STREAM_END {
        get_unused::<A>(&mut r, &mut h);
    }
    rd_close::<A>(&mut r, h);
    r
}

#[test]
fn read_open_with_unused_prefix() {
    let dir = Dir::new("r-unused");
    let data = corpus::text(66, 40_000);
    let stream = comp(&data, 9, 30);
    let mut cases: Vec<(usize, i32)> = Vec::new();
    for k in [0usize, 1, 2, 3, 4, 5, 6, 10, 11, 20, 100, 2500, 4999, 5000] {
        for small in [0, 1] {
            cases.push((k, small));
        }
    }
    // the whole stream as `unused` when it fits, an empty file behind it
    let small_stream = comp(b"tiny", 1, 30);
    let bad = par_check(&cases, |&(k, small)| {
        let k = k.min(stream.len());
        let p = dir.file("u.bz2", &stream[k..]);
        let (_, b) = tri!(read_with_unused(&p, &stream[..k], small, &[3000]));
        let p2 = dir.file("u2.bz2", &[]);
        let (_, b2) = tri!(read_with_unused(&p2, &small_stream, small, &[1, 5]));
        let _ = std::fs::remove_file(&p);
        let _ = std::fs::remove_file(&p2);
        b.or(b2)
            .map(|d| format!("unused prefix {k} small={small}: {d}"))
    });
    assert_no_mismatch("read_open_unused", cases.len(), &bad);
    // 5001 bytes of unused is a PARAM_ERROR; exactly 5000 is accepted (garbage, so MAGIC error on first read)
    let p = dir.file("u3.bz2", &stream);
    for n in [4999usize, 5000, 5001, 6000] {
        let junk = vec![b'z'; n];
        let (rc, b) = tri!(read_with_unused(&p, &junk, 0, &[100]));
        assert!(b.is_none(), "{}", b.unwrap());
        let opened = rc.ev[0].contains("-> handle");
        assert_eq!(opened, n <= 5000, "unused of {n} bytes: {:?}", rc.ev);
    }
}

// ---------------------------------------------------------------------------------------------------------------
// damaged files
// ---------------------------------------------------------------------------------------------------------------

#[test]
fn damaged_files_error_codes_match_c() {
    let dir = Dir::new("r-mutants");
    let bases = mutate::base_streams();
    let all = mutate::generate(&bases, 24_000, 0x5eed_f11e_2026_1215);
    let sel: Vec<_> = all.iter().step_by(13).collect();
    assert!(sel.len() >= 300, "only {} mutants selected", sel.len());
    let kinds: std::collections::BTreeSet<&str> = sel
        .iter()
        .map(|m| {
            m.kind
                .split(|c: char| !c.is_ascii_alphabetic() && c != '-')
                .next()
                .unwrap()
        })
        .collect();
    println!("damaged: {} mutants, kinds {kinds:?}", sel.len());
    for k in ["bitflip", "truncate", "garbage", "scramble"] {
        assert!(kinds.contains(k), "no {k} mutants selected: {kinds:?}");
    }
    let counts = std::sync::Mutex::new(std::collections::BTreeMap::<String, usize>::new());
    let bad = par_check(&sel, |m| {
        let p = dir.file("mut.bz2", &m.data);
        let mut res = None;
        for small in [0, 1] {
            for sizes in [&[1usize, 0, 3, 2, 5, 64, 7][..], &[1 << 16], &[4999]] {
                let (rc, bad) = tri!(read_whole(&p, small, sizes, 2));
                if small == 0 && sizes[0] == 1 << 16 {
                    let last = rc
                        .ev
                        .iter()
                        .rev()
                        .find(|e| e.starts_with("bzRead("))
                        .and_then(|e| e.split("err=").nth(1))
                        .and_then(|e| e.split(' ').next())
                        .unwrap_or("none")
                        .to_string();
                    *counts.lock().unwrap().entry(last).or_default() += 1;
                }
                if let Some(b) = bad {
                    res = Some(format!(
                        "mutant {} small={small} sizes={sizes:?}: {b}",
                        m.kind
                    ));
                    break;
                }
            }
            if res.is_some() {
                break;
            }
            let (_, bad) = tri!(multi_stream(&p, small, &[4096]));
            if let Some(b) = bad {
                res = Some(format!("mutant {} small={small} multi-stream: {b}", m.kind));
                break;
            }
        }
        if res.is_none() {
            for mode in ["r", "rs"] {
                let (_, bad) = tri!(bz_read_only(&p, mode, &[4096]));
                if let Some(b) = bad {
                    res = Some(format!("mutant {} bzopen {mode}: {b}", m.kind));
                    break;
                }
            }
        }
        let _ = std::fs::remove_file(&p);
        res
    });
    println!(
        "damaged: final status of the first read pass: {:?}",
        counts.lock().unwrap()
    );
    assert_no_mismatch("damaged_files", sel.len(), &bad);
}

// ---------------------------------------------------------------------------------------------------------------
// parameters, sequence errors, I/O errors
// ---------------------------------------------------------------------------------------------------------------

fn read_open_params<A: FileApi>(p: &Path, v: i32, small: i32, unused: Option<&[u8]>) -> Run {
    let mut r = Run::default();
    let Some(mut h) = rd_open::<A>(&mut r, p, v, small, unused) else {
        return r;
    };
    if v == 0 {
        read_loop::<A>(&mut r, &mut h, &[100]);
    }
    rd_close::<A>(&mut r, h);
    r
}

fn write_open_params<A: FileApi>(dir: &Dir, bs: i32, v: i32, wf: i32) -> Run {
    let p = dir.fresh("wp.bz2");
    let mut r = Run::default();
    match A::write_open(A::open_write(&p), bs, v, wf) {
        Err((e, f)) => {
            r.e(format!("bzWriteOpen -> NULL err={}", code_name(e)));
            A::file_close(f);
        }
        Ok(mut h) => {
            r.e("bzWriteOpen -> handle".to_string());
            let e = A::write(&mut h, b"parameter test parameter test");
            r.e(format!("bzWrite -> {}", code_name(e)));
            wr_finish::<A>(&mut r, h, Close::C64);
        }
    }
    r.out = snapshot(&p);
    let _ = std::fs::remove_file(&p);
    r
}

#[test]
fn bad_parameters_to_open() {
    let dir = Dir::new("params");
    let stream = comp(b"parameters, parameters", 4, 30);
    let p = dir.file("p.bz2", &stream);
    let zeros = vec![0u8; 5000];
    let zeros1 = vec![0u8; 5001];
    let unuseds: Vec<(&str, Option<&[u8]>)> = vec![
        ("NULL", None),
        ("empty", Some(&[])),
        ("5000", Some(&zeros)),
        ("5001", Some(&zeros1)),
        ("stream", Some(&stream)),
    ];
    let mut n = 0;
    for v in [-1, 0, 1, 4, 5, 100, i32::MAX, i32::MIN] {
        for small in [-1, 0, 1, 2, 255, i32::MIN] {
            for (un, u) in &unuseds {
                n += 1;
                let (rc, bad) = tri!(read_open_params(&p, v, small, *u));
                assert!(
                    bad.is_none(),
                    "bzReadOpen v={v} small={small} unused={un}: {}",
                    bad.unwrap()
                );
                let expect_ok = (0..=4).contains(&v) && (small == 0 || small == 1) && *un != "5001";
                assert_eq!(
                    rc.ev[0].contains("-> handle"),
                    expect_ok,
                    "v={v} small={small} unused={un}: {:?}",
                    rc.ev
                );
                if !expect_ok {
                    assert!(rc.ev[0].contains("PARAM_ERROR"), "{:?}", rc.ev);
                }
            }
        }
    }
    for bs in [i32::MIN, -1, 0, 1, 5, 9, 10, 100, i32::MAX] {
        for v in [-1, 0, 5] {
            for wf in [i32::MIN, -1, 0, 1, 30, 250, 251, 1000] {
                n += 1;
                let (rc, bad) = tri!(write_open_params(&dir, bs, v, wf));
                assert!(
                    bad.is_none(),
                    "bzWriteOpen bs={bs} v={v} wf={wf}: {}",
                    bad.unwrap()
                );
                let expect_ok = (1..=9).contains(&bs) && v == 0 && (0..=250).contains(&wf);
                assert_eq!(
                    rc.ev[0].contains("-> handle"),
                    expect_ok,
                    "bs={bs} v={v} wf={wf}: {:?}",
                    rc.ev
                );
            }
        }
    }
    println!("bad_parameters_to_open: {n} combinations x 3 implementations");
}

/// A handle in the wrong direction for the call, in every combination; the handles those errors leave alive are
/// closed properly afterwards.
fn sequence_errors<A: FileApi>(dir: &Dir, variant: usize) -> Run {
    let mut r = Run::default();
    let stream = comp(&corpus::text(3, 5000), 9, 30);
    let rp = dir.file("seq-r.bz2", &stream);
    let wp = dir.fresh("seq-w.bz2");
    match variant {
        0 => {
            // a read handle used for writing and closed as a write handle
            let mut h = rd_open::<A>(&mut r, &rp, 0, 0, None).unwrap();
            let e = A::write(&mut h, b"abc");
            r.e(format!("bzWrite on read handle -> {}", code_name(e)));
            note_bzerror::<A>(&mut r, &h);
            let n = A::bzwrite(&mut h, b"abc");
            r.e(format!("bzwrite on read handle -> {n}"));
            note_bzerror::<A>(&mut r, &h);
            let (e, i, o, c) = A::write_close64(h, false);
            r.e(format!(
                "bzWriteClose64 on read handle -> {} {i} {o} alive={}",
                code_name(e),
                c.is_err()
            ));
            let mut h = c.err().expect("the C leaves the handle alive");
            note_bzerror::<A>(&mut r, &h);
            let (e, i, o, c) = A::write_close(h, true);
            r.e(format!(
                "bzWriteClose(abandon) on read handle -> {} {i} {o} alive={}",
                code_name(e),
                c.is_err()
            ));
            h = c.err().unwrap();
            // and it still reads
            read_loop::<A>(&mut r, &mut h, &[1000]);
            rd_close::<A>(&mut r, h);
        }
        1 => {
            // a write handle used for reading / unused / ReadClose
            let f = A::open_write(&wp);
            let mut h = A::write_open(f, 3, 0, 30).ok().unwrap();
            let mut buf = [0u8; 10];
            let (e, n) = A::read(&mut h, &mut buf);
            r.e(format!("bzRead on write handle -> {} {n}", code_name(e)));
            note_bzerror::<A>(&mut r, &h);
            let n = A::bzread(&mut h, &mut buf);
            r.e(format!("bzread on write handle -> {n}"));
            note_bzerror::<A>(&mut r, &h);
            get_unused::<A>(&mut r, &mut h);
            let (e, c) = A::read_close(h);
            r.e(format!(
                "bzReadClose on write handle -> {} alive={}",
                code_name(e),
                c.is_err()
            ));
            let mut h = c.err().expect("alive");
            note_bzerror::<A>(&mut r, &h);
            let e = A::write(&mut h, &corpus::text(4, 20_000));
            r.e(format!("bzWrite -> {}", code_name(e)));
            wr_finish::<A>(&mut r, h, Close::C64);
            r.out = snapshot(&wp);
        }
        2 => {
            // bzReadGetUnused before the end, mid-stream, at the end, twice
            let mut h = rd_open::<A>(&mut r, &rp, 0, 0, None).unwrap();
            get_unused::<A>(&mut r, &mut h);
            rd_call::<A>(&mut r, &mut h, 10);
            get_unused::<A>(&mut r, &mut h);
            read_loop::<A>(&mut r, &mut h, &[777]);
            get_unused::<A>(&mut r, &mut h);
            get_unused::<A>(&mut r, &mut h);
            rd_call::<A>(&mut r, &mut h, 10);
            rd_close::<A>(&mut r, h);
        }
        3 => {
            // abandoning a read after a few bytes, with the file left mid-way
            let mut h = rd_open::<A>(&mut r, &rp, 0, 0, None).unwrap();
            rd_call::<A>(&mut r, &mut h, 100);
            let (e, c) = A::read_close(h);
            r.e(format!(
                "bzReadClose mid-stream -> {} alive={}",
                code_name(e),
                c.is_err()
            ));
            let mut f = c.ok().unwrap();
            let n = A::file_fread(&mut f, 100_000);
            r.e(format!("fread after close -> {n}"));
            A::file_close(f);
        }
        4 => {
            // an unfinished write abandoned: no footer, partial blocks only
            let f = A::open_write(&wp);
            let mut h = A::write_open(f, 1, 0, 30).ok().unwrap();
            let e = A::write(&mut h, &corpus::random_bytes(8, 250_000));
            r.e(format!("bzWrite -> {}", code_name(e)));
            wr_finish::<A>(&mut r, h, Close::Abandon64);
            r.out = snapshot(&wp);
        }
        5 => {
            // bzclose of a read handle and a write handle that wrote nothing
            let h = rd_open::<A>(&mut r, &rp, 0, 1, None).unwrap();
            A::bzclose(h);
            r.e("bzclose(read)".into());
            let f = A::open_write(&wp);
            let h = A::write_open(f, 9, 0, 0).ok().unwrap();
            A::bzclose(h);
            r.e("bzclose(write, empty)".into());
            r.out = snapshot(&wp);
        }
        _ => unreachable!(),
    }
    let _ = std::fs::remove_file(&rp);
    let _ = std::fs::remove_file(&wp);
    r
}

#[test]
fn wrong_direction_and_sequence_errors() {
    let dir = Dir::new("seq");
    for variant in 0..6 {
        let (rc, bad) = tri!(sequence_errors(&dir, variant));
        assert!(bad.is_none(), "variant {variant}: {}", bad.unwrap());
        println!("sequence variant {variant}: {} events", rc.ev.len());
    }
}

// --- errors that come from the stdio layer (the FILE* flavour of the port only)

fn io_write_on_readonly<A: FileApi>(dir: &Dir, big: bool) -> Run {
    let mut r = Run::default();
    let p = dir.file("ro.bin", b"existing");
    let f = A::open_mode(&p, "r").unwrap();
    let mut h = A::write_open(f, 9, 0, 30).ok().unwrap();
    r.e("bzWriteOpen -> handle".into());
    let data = if big {
        corpus::random_bytes(1, 200_000)
    } else {
        b"hello".to_vec()
    };
    for _ in 0..3 {
        let e = A::write(&mut h, &data);
        r.e(format!("bzWrite -> {}", code_name(e)));
        note_bzerror::<A>(&mut r, &h);
    }
    let n = A::bzwrite(&mut h, &data);
    r.e(format!("bzwrite -> {n}"));
    for abandon in [false, true] {
        let (e, i, o, c) = A::write_close64(h, abandon);
        r.e(format!(
            "bzWriteClose64(abandon={abandon}) -> {} {i} {o} alive={}",
            code_name(e),
            c.is_err()
        ));
        match c {
            Ok(f) => {
                A::file_close(f);
                let _ = std::fs::remove_file(&p);
                return r;
            }
            Err(h2) => {
                note_bzerror::<A>(&mut r, &h2);
                h = h2;
            }
        }
    }
    A::bzclose(h);
    r.out = snapshot(&p);
    let _ = std::fs::remove_file(&p);
    r
}

fn io_read_on_writeonly<A: FileApi>(dir: &Dir) -> Run {
    let mut r = Run::default();
    let p = dir.fresh("wo.bin");
    let f = A::open_mode(&p, "w").unwrap();
    let mut h = A::read_open(f, 0, 0, None).ok().unwrap();
    for _ in 0..3 {
        rd_call::<A>(&mut r, &mut h, 100);
    }
    get_unused::<A>(&mut r, &mut h);
    rd_close::<A>(&mut r, h);
    let _ = std::fs::remove_file(&p);
    r
}

/// `ferror` already set on the FILE when it is handed to bzReadOpen / bzWriteOpen.
fn io_open_with_ferror<A: FileApi>(dir: &Dir, write_handle: bool, bad_param_too: bool) -> Run {
    let mut r = Run::default();
    let p = dir.file("fe.bin", b"data");
    if write_handle {
        let mut f = A::open_mode(&p, "r").unwrap();
        let n = A::file_fwrite(&mut f, b"x");
        r.e(format!(
            "fwrite on read-only FILE -> {n}, ferror={}",
            A::file_ferror(&f)
        ));
        let bs = if bad_param_too { 10 } else { 9 };
        match A::write_open(f, bs, 0, 30) {
            Ok(h) => {
                r.e("bzWriteOpen -> handle".into());
                A::bzclose(h);
            }
            Err((e, f)) => {
                r.e(format!("bzWriteOpen -> NULL {}", code_name(e)));
                A::file_close(f);
            }
        }
    } else {
        let mut f = A::open_mode(&p, "w").unwrap();
        let n = A::file_fread(&mut f, 10);
        r.e(format!(
            "fread on write-only FILE -> {n}, ferror={}",
            A::file_ferror(&f)
        ));
        let small = if bad_param_too { 2 } else { 0 };
        match A::read_open(f, 0, small, None) {
            Ok(h) => {
                r.e("bzReadOpen -> handle".into());
                A::bzclose(h);
            }
            Err((e, f)) => {
                r.e(format!("bzReadOpen -> NULL {}", code_name(e)));
                A::file_close(f);
            }
        }
    }
    let _ = std::fs::remove_file(&p);
    r
}

/// `/dev/full`: `fwrite` succeeds into the stdio buffer and `fflush` (the `bzWriteClose` branch after the finishing
/// loop) or a later `fwrite` fails.
fn io_devfull<A: FileApi>(size: usize, close: Close) -> Run {
    let mut r = Run::default();
    let f = A::open_mode(Path::new("/dev/full"), "w").expect("/dev/full");
    let mut h = A::write_open(f, 9, 0, 30).ok().unwrap();
    let data = corpus::random_bytes(3, size);
    let mut pos = 0;
    while pos < data.len() {
        let len = 3333.min(data.len() - pos);
        let e = A::write(&mut h, &data[pos..pos + len]);
        pos += len;
        r.e(format!("bzWrite(len={len}) -> {}", code_name(e)));
        if e != BZ_OK {
            note_bzerror::<A>(&mut r, &h);
            break;
        }
    }
    for c in [close, Close::Abandon64] {
        let (e, i, o, c) = match c {
            Close::C64 | Close::Abandon64 => A::write_close64(h, matches!(c, Close::Abandon64)),
            Close::C32 | Close::Abandon32 => {
                let (e, i, o, c) = A::write_close(h, matches!(c, Close::Abandon32));
                (e, i as u64, o as u64, c)
            }
            Close::Wrapper => {
                A::bzclose(h);
                r.e("bzclose".into());
                return r;
            }
        };
        r.e(format!(
            "close -> {} {i} {o} alive={}",
            code_name(e),
            c.is_err()
        ));
        match c {
            Ok(f) => {
                A::file_close(f);
                return r;
            }
            Err(h2) => {
                note_bzerror::<A>(&mut r, &h2);
                h = h2;
            }
        }
    }
    A::bzclose(h);
    r.e("bzclose after failed closes".into());
    r
}

fn io_special_read<A: FileApi>(path: &str, mode: &str) -> Run {
    let mut r = Run::default();
    let f = A::open_mode(Path::new(path), mode).expect("special file");
    let mut h = A::read_open(f, 0, 0, None).ok().unwrap();
    read_loop::<A>(&mut r, &mut h, &[512, 1, 4096]);
    get_unused::<A>(&mut r, &mut h);
    rd_close::<A>(&mut r, h);
    r
}

#[test]
fn stdio_level_errors_ferror_and_devices() {
    let dir = Dir::new("io");
    for big in [false, true] {
        let (_, bad) = duo!(io_write_on_readonly(&dir, big));
        assert!(
            bad.is_none(),
            "write on read-only FILE big={big}: {}",
            bad.unwrap()
        );
    }
    let (rc, bad) = duo!(io_read_on_writeonly(&dir));
    assert!(bad.is_none(), "read on write-only FILE: {}", bad.unwrap());
    assert!(
        rc.ev.iter().any(|e| e.contains("IO_ERROR")),
        "scenario does not reach IO_ERROR: {:?}",
        rc.ev
    );
    for wh in [false, true] {
        for bp in [false, true] {
            let (rc, bad) = duo!(io_open_with_ferror(&dir, wh, bp));
            assert!(
                bad.is_none(),
                "open with ferror write={wh} badparam={bp}: {}",
                bad.unwrap()
            );
            let want = if bp { "PARAM_ERROR" } else { "IO_ERROR" };
            assert!(
                rc.ev.iter().any(|e| e.contains(want)),
                "write={wh} bp={bp}: {:?}",
                rc.ev
            );
        }
    }
    let mut saw_io = 0;
    for size in [0usize, 1, 100, 3000, 5000, 20_000, 300_000] {
        for close in [Close::C64, Close::C32, Close::Wrapper] {
            let (rc, bad) = duo!(io_devfull(size, close));
            assert!(
                bad.is_none(),
                "/dev/full size={size} close={close:?}: {}",
                bad.unwrap()
            );
            if rc.ev.iter().any(|e| e.contains("IO_ERROR")) {
                saw_io += 1;
            }
        }
    }
    assert!(
        saw_io > 10,
        "/dev/full scenarios rarely reach IO_ERROR ({saw_io})"
    );
    for (path, mode) in [("/dev/null", "r"), ("/dev/null", "rb"), ("/dev/zero", "rb")] {
        let (rc, bad) = duo!(io_special_read(path, mode));
        assert!(bad.is_none(), "{path}: {}", bad.unwrap());
        assert!(
            rc.ev
                .iter()
                .any(|e| e.contains("UNEXPECTED_EOF") || e.contains("DATA_ERROR_MAGIC")),
            "{path}: {:?}",
            rc.ev
        );
    }
}

// ---------------------------------------------------------------------------------------------------------------
// the zlib-style wrappers: bzopen modes, missing files, empty input
// ---------------------------------------------------------------------------------------------------------------

const MODES: [&str; 31] = [
    "r", "rb", "rs", "rbs", "sr", "w", "wb", "w1", "w2", "w5", "w9", "w0", "w00", "w10", "w19",
    "w91", "wb7", "w1b9", "ws", "ws3", "rw", "wr", "r5", "", "s", "9", "0", "x", "W", "R", "wxyz",
];

#[test]
fn bzopen_mode_strings() {
    let dir = Dir::new("modes");
    let data = corpus::text(12, 30_000);
    let stream = comp(&data, 9, 30);
    let mut n = 0;
    for mode in MODES {
        for (i, sizes) in [&[4096usize][..], &[1, 0, 7, 100000]].iter().enumerate() {
            let p = dir.fresh("mode.bz2");
            let (rc, bad) = tri!(bz_session(
                &p,
                Input::Bytes(&stream),
                mode,
                &data[..20_000],
                sizes
            ));
            assert!(bad.is_none(), "mode {mode:?} sizes#{i}: {}", bad.unwrap());
            let (_, writing, _) = bzip2::file::parse_open_mode(mode);
            if i == 0 && !writing {
                assert!(
                    rc.out.starts_with(&data),
                    "mode {mode:?} did not read the data back"
                );
            }
            n += 1;
            let _ = std::fs::remove_file(&p);
        }
    }
    println!("bzopen_mode_strings: {n} sessions x 3 implementations");
}

#[test]
fn bzopen_write_modes_produce_the_c_bytes() {
    // the digit in the mode is the block size (last digit wins, 0 -> 1, 'r'/'w' last one wins); the bytes written
    // must equal the C buffer API at that block size and work factor 30
    let dir = Dir::new("modes-w");
    let data = corpus::text(13, 250_000);
    for (mode, bs) in [
        ("w", 9),
        ("wb", 9),
        ("w1", 1),
        ("w3", 3),
        ("w9", 9),
        ("w0", 1),
        ("w00", 1),
        ("w19", 9),
        ("w91", 1),
        ("rw5", 5),
        ("wr3w", 3),
    ] {
        let p = dir.fresh("wm.bz2");
        let (rc, bad) = tri!(bz_session(&p, Input::Bytes(b""), mode, &data, &[1]));
        assert!(bad.is_none(), "mode {mode:?}: {}", bad.unwrap());
        let want = comp(&data, bs, 30);
        let got = file_part(&rc.out);
        assert_eq!(
            got,
            &want[..],
            "mode {mode:?} (block size {bs}): file differs from the C buffer API"
        );
        let _ = std::fs::remove_file(&p);
    }
}

/// The file snapshot appended by [`bz_session`] after its `|file|` marker.
fn file_part(out: &[u8]) -> &[u8] {
    let sep = b"|file|";
    let i = out
        .windows(sep.len())
        .rposition(|w| w == sep)
        .expect("marker");
    &out[i + sep.len()..]
}

#[test]
fn bzopen_missing_unopenable_and_special_paths() {
    let dir = Dir::new("paths");
    let missing = dir.0.join("no-such-file.bz2");
    let nodir = dir.0.join("no-such-dir").join("f.bz2");
    let toolong = dir.0.join("x".repeat(5000));
    let sub = dir.0.join("a-directory");
    std::fs::create_dir(&sub).unwrap();
    for mode in ["r", "rb", "rs", "w", "wb", "w5"] {
        let (_, writing, _) = bzip2::file::parse_open_mode(mode);
        for (what, p) in [
            ("missing", &missing),
            ("no such directory", &nodir),
            ("name too long", &toolong),
            ("directory", &sub),
        ] {
            if what == "missing" && writing {
                continue; // opening a missing file for writing creates it
            }
            let (rc, bad) = tri!(bz_session(p, Input::Leave, mode, b"data", &[100]));
            assert!(bad.is_none(), "{what} mode {mode}: {}", bad.unwrap());
            if what != "directory" || writing {
                assert!(
                    rc.ev[0].ends_with("NULL"),
                    "{what} mode {mode}: {:?}",
                    rc.ev
                );
            }
        }
    }
    // reading a directory: fopen succeeds, the first read fails
    let (rc, bad) = tri!(bz_session(&sub, Input::Leave, "r", b"", &[100]));
    assert!(bad.is_none(), "directory: {}", bad.unwrap());
    assert!(rc.ev[0].ends_with("handle"), "{:?}", rc.ev);
    // devices
    for (path, mode) in [
        ("/dev/null", "r"),
        ("/dev/zero", "r"),
        ("/dev/zero", "rs"),
        ("/dev/null", "w"),
        ("/dev/full", "w"),
        ("/dev/full", "w1"),
    ] {
        let (_, bad) = tri!(bz_session(
            Path::new(path),
            Input::Leave,
            mode,
            &corpus::random_bytes(5, 30_000),
            &[4096]
        ));
        // StdFile's unbuffered writes surface /dev/full errors earlier than stdio's buffering does; only compare
        // the FILE* flavour there
        if path == "/dev/full" {
            let (_, bad2) = duo!(bz_session(
                Path::new(path),
                Input::Leave,
                mode,
                &corpus::random_bytes(5, 30_000),
                &[4096]
            ));
            assert!(bad2.is_none(), "{path} {mode}: {}", bad2.unwrap());
        } else {
            assert!(bad.is_none(), "{path} {mode}: {}", bad.unwrap());
        }
    }
}

fn wrapper_roundtrip<A: FileApi>(
    dir: &Dir,
    data: &[u8],
    wmode: &str,
    rmode: &str,
    wchunks: &[usize],
    rchunks: &[usize],
) -> Run {
    let mut r = Run::default();
    let p = dir.fresh("rt.bz2");
    let Some(mut h) = A::bzopen(&p, wmode) else {
        r.e("bzopen(w) NULL".into());
        return r;
    };
    let mut pos = 0;
    let mut i = 0;
    while pos < data.len() {
        let len = wchunks[i % wchunks.len()].min(data.len() - pos);
        i += 1;
        let n = A::bzwrite(&mut h, &data[pos..pos + len]);
        pos += len;
        r.e(format!("bzwrite({len}) -> {n}"));
        if i % 3 == 0 {
            let n = A::bzflush(&mut h);
            r.e(format!("bzflush -> {n}"));
        }
        note_bzerror::<A>(&mut r, &h);
        if n < 0 {
            break;
        }
    }
    A::bzclose(h);
    r.out = snapshot(&p);
    let Some(mut h) = A::bzopen(&p, rmode) else {
        r.e("bzopen(r) NULL".into());
        return r;
    };
    let mut i = 0;
    loop {
        let len = rchunks[i % rchunks.len()];
        i += 1;
        let mut buf = vec![0u8; len];
        let n = A::bzread(&mut h, &mut buf);
        let got: &[u8] = if n > 0 { &buf[..n as usize] } else { &[] };
        r.e(format!("bzread({len}) -> {n} {}", hs(got)));
        note_bzerror::<A>(&mut r, &h);
        r.out.extend_from_slice(got);
        if n <= 0 || i > GUARD {
            break;
        }
    }
    for _ in 0..2 {
        let n = A::bzread(&mut h, &mut [0u8; 8]);
        r.e(format!("bzread after end -> {n}"));
        note_bzerror::<A>(&mut r, &h);
    }
    A::bzclose(h);
    let _ = std::fs::remove_file(&p);
    r
}

#[test]
fn wrapper_api_roundtrips() {
    let dir = Dir::new("rt");
    let samples = corpus::small_set();
    let mut cases = Vec::new();
    for (k, s) in samples.iter().enumerate() {
        for (wmode, rmode) in [("w", "r"), ("w1", "rs"), ("wb5", "rb"), ("w9s", "s")] {
            cases.push((s.name.clone(), s.data.clone(), wmode, rmode, k));
        }
    }
    cases.push((
        "text-300000".to_string(),
        corpus::text(15, 300_000),
        "w2",
        "r",
        1,
    ));
    cases.push((
        "text-300000".to_string(),
        corpus::text(15, 300_000),
        "w1",
        "rs",
        2,
    ));
    let bad = par_check(&cases, |(name, data, wmode, rmode, k)| {
        let w: &[usize] = [&[4096usize][..], &[1, 2, 3], &[5000, 1]][k % 3];
        let rc_: &[usize] = [&[4096usize][..], &[1, 7], &[1000, 3]][(k + 1) % 3];
        let (rc, bad) = tri!(wrapper_roundtrip(&dir, data, wmode, rmode, w, rc_));
        if let Some(b) = bad {
            return Some(format!("{name} {wmode}/{rmode}: {b}"));
        }
        // the C reads back what it wrote
        let tail = &rc.out[rc.out.len() - data.len()..];
        if tail != &data[..] {
            return Some(format!(
                "{name} {wmode}/{rmode}: C wrapper round trip is not the identity"
            ));
        }
        None
    });
    assert_no_mismatch("wrapper_roundtrips", cases.len(), &bad);
}

#[test]
fn empty_inputs() {
    let dir = Dir::new("empty");
    // empty file: every read form must agree (UNEXPECTED_EOF, sticky afterwards)
    let p = dir.file("empty.bz2", b"");
    for small in [0, 1] {
        let (rc, bad) = tri!(read_whole(&p, small, &[100], 3));
        assert!(bad.is_none(), "empty file small={small}: {}", bad.unwrap());
        assert!(
            rc.ev.iter().any(|e| e.contains("UNEXPECTED_EOF")),
            "{:?}",
            rc.ev
        );
        let (_, bad) = tri!(multi_stream(&p, small, &[100]));
        assert!(bad.is_none(), "empty file multi-stream: {}", bad.unwrap());
        let (_, bad) = tri!(read_with_unused(&p, b"", small, &[100]));
        assert!(bad.is_none(), "empty file empty unused: {}", bad.unwrap());
    }
    for mode in ["r", "rs"] {
        let (_, bad) = tri!(bz_session(&p, Input::Bytes(b""), mode, b"", &[100]));
        assert!(bad.is_none(), "empty file bzopen {mode}: {}", bad.unwrap());
    }
    // the empty stream, read with every chunk size including a zero-length read first
    let empty_stream = comp(b"", 9, 30);
    assert_eq!(empty_stream.len(), 14);
    let p = dir.file("empty-stream.bz2", &empty_stream);
    for sizes in [&[0usize, 1][..], &[1], &[100], &[0, 0, 5]] {
        for small in [0, 1] {
            let (rc, bad) = tri!(read_whole(&p, small, sizes, 1));
            assert!(
                bad.is_none(),
                "empty stream small={small} sizes={sizes:?}: {}",
                bad.unwrap()
            );
            assert!(rc.out.is_empty());
            assert!(
                rc.ev.iter().any(|e| e.contains("err=BZ_STREAM_END")),
                "{:?}",
                rc.ev
            );
        }
    }
    // writing nothing / zero-length writes only
    for close in [Close::C64, Close::C32, Close::Wrapper, Close::Abandon64] {
        for bs in [1, 9] {
            let (rc, bad) = tri!(write_file(&dir, b"", bs, 0, 30, &[0, 1], close));
            assert!(
                bad.is_none(),
                "empty write bs={bs} {close:?}: {}",
                bad.unwrap()
            );
            if !matches!(close, Close::Abandon64) {
                assert_eq!(
                    rc.out,
                    empty_stream
                        .iter()
                        .enumerate()
                        .map(|(i, &b)| if i == 3 { b'0' + bs as u8 } else { b })
                        .collect::<Vec<u8>>()
                );
            }
        }
    }
}
