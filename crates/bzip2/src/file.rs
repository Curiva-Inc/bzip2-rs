//! C: bzlib.c, "File I/O stuff" — `BZ2_bzReadOpen` ... `BZ2_bzWriteClose64` and the zlib-style
//! `BZ2_bzopen`/`bzread`/`bzwrite`/`bzflush`/`bzclose`/`bzerror` wrappers.
//!
//! The C code works on `FILE*`; here it works on any [`Stdio`], the subset of `<stdio.h>` that bzlib.c uses, with
//! the same semantics (`fread` returns the number of bytes read, a short count is EOF or error, `ferror` is a sticky
//! flag, ...). `bzip2-cfile` implements [`Stdio`] over a real `FILE*`; [`StdFile`] implements it over
//! `std::fs::File`/stdin/stdout.
//!
//! # Reading and writing a `.bz2` file
//!
//! [`bzopen`] with `bzwrite`/`bzread`/`bzclose` is the short form (results are byte counts, -1 is an error,
//! [`BzFile::bzerror`] says which):
//!
//! ```
//! use bzip2::file::bzopen;
//!
//! let path = std::env::temp_dir().join(format!("bzip2-rs-doc-{}.bz2", std::process::id()));
//! let path = path.to_str().expect("utf-8 path");
//!
//! let mut file = bzopen(Some(path), Some("w9")).expect("create"); // "w" + block size
//! assert_eq!(file.bzwrite(b"hello, file"), 11);
//! file.bzclose(); // finishes the stream
//!
//! let mut file = bzopen(Some(path), Some("r")).expect("open"); // "rs" would select small mode
//! let mut buf = [0u8; 100];
//! assert_eq!(file.bzread(&mut buf), 11);
//! assert_eq!(&buf[..11], b"hello, file");
//! assert_eq!(file.bzread(&mut buf), 0); // end of the stream
//! file.bzclose();
//! # std::fs::remove_file(path).unwrap();
//! ```
//!
//! [`BzFile::write_open`], [`BzFile::write`], [`BzFile::write_close64`] and [`BzFile::read_open`],
//! [`BzFile::read`], [`BzFile::read_close`] are the long form: every call reports a `BZ_*` code, the block
//! size, work factor and small mode are arguments, and after [`BZ_STREAM_END`]
//! [`BzFile::read_get_unused`] returns the bytes read past the end of the stream, to hand to the next
//! `read_open` when a file holds several streams. Both forms work on anything that implements [`Stdio`].
//!
//! # Differences from the C functions
//!
//! Extensions over the original skeleton (a C behaviour could not be expressed otherwise):
//! * `BZ2_bzReadClose` / `BZ2_bzWriteClose64` return early *without freeing* the handle on some errors (the caller
//!   may then call close again, `BZ2_bzclose` does). `read_close`/`write_close64` therefore return
//!   `Result<F, BzFile<F>>` (`Err` = the C left the handle alive). The `*_in_place` variants are the same logic on
//!   `&mut self` for the C ABI layer, which must keep the handle's address stable.
//! * `BZ_SETERR` also writes `bzf->lastErr`; [`BzFile::set_last_err`] and [`BzFile::unused_bytes`] let the C ABI
//!   layer replay `BZ2_bzReadGetUnused`'s argument checks in the C order.

use crate::bzlib::{Compress, Decompress};
use crate::{
    BZ_FINISH, BZ_FINISH_OK, BZ_IO_ERROR, BZ_OK, BZ_PARAM_ERROR, BZ_RUN, BZ_RUN_OK,
    BZ_SEQUENCE_ERROR, BZ_STREAM_END, BZ_UNEXPECTED_EOF,
};

/// Size of a [`BzFile`]'s buffer, and so the most bytes [`BzFile::read_get_unused`] can return or
/// [`BzFile::read_open`] can take as `unused`.
pub const BZ_MAX_UNUSED: usize = 5000;

/// The `<stdio.h>` operations bzlib.c performs on a `FILE*`.
pub trait Stdio {
    /// `fread(buf, 1, buf.len(), f)`.
    fn fread(&mut self, buf: &mut [u8]) -> usize;
    /// `fwrite(buf, 1, buf.len(), f)`.
    fn fwrite(&mut self, buf: &[u8]) -> usize;
    /// `ferror(f) != 0`.
    fn ferror(&self) -> bool;
    /// `fflush(f)`: true on success (0), false on EOF.
    fn fflush(&mut self) -> bool;
    /// `fgetc(f) == EOF` followed by `ungetc` when a character was read (C: `myfeof`).
    fn feof_peek(&mut self) -> bool;
    /// true when this is `stdin` or `stdout` (bzclose/bzopen must not `fclose` those).
    fn is_std_stream(&self) -> bool;
    /// `fclose(f)`.
    fn fclose(self)
    where
        Self: Sized;
}

/// C: BZ_SETERR on the handle only, as an expression (usable while another field is borrowed).
macro_rules! seterr {
    ($s:expr, $e:expr) => {{
        let e = $e;
        $s.last_err = e;
        e
    }};
}

enum Strm {
    Write(Compress),
    Read(Decompress),
}

/// C: `bzFile`. One type for both directions, exactly as in C (`writing` selects the mode; calling a read function
/// on a write handle is BZ_SEQUENCE_ERROR).
pub struct BzFile<F: Stdio> {
    handle: F,
    /// `buf[BZ_MAX_UNUSED]`: the output staging buffer when writing, the input buffer when reading.
    buf: Box<[u8; BZ_MAX_UNUSED]>,
    /// reading: `strm.next_in` is `buf[in_pos..]`, `strm.avail_in` is `avail_in`.
    in_pos: usize,
    avail_in: usize,
    writing: bool,
    /// `None` once the C would have `free`d the handle (or ended the stream).
    strm: Option<Strm>,
    last_err: i32,
}

impl<F: Stdio> BzFile<F> {
    /// C: BZ2_bzReadOpen (bzlib.c:1085). `Err((bzerror, f))` returns the file (the C returns NULL and leaves `f`
    /// with the caller). `unused: None` is the NULL pointer with `nUnused == 0`.
    pub fn read_open(
        f: F,
        verbosity: i32,
        small: i32,
        unused: Option<&[u8]>,
    ) -> Result<BzFile<F>, (i32, F)> {
        if (small != 0 && small != 1)
            || !(0..=4).contains(&verbosity)
            || unused.is_some_and(|u| u.len() > BZ_MAX_UNUSED)
        {
            return Err((BZ_PARAM_ERROR, f));
        }
        if f.ferror() {
            return Err((BZ_IO_ERROR, f));
        }
        let mut buf = Box::new([0u8; BZ_MAX_UNUSED]);
        let mut buf_n = 0;
        if let Some(u) = unused {
            buf[..u.len()].copy_from_slice(u);
            buf_n = u.len();
        }
        let d = match Decompress::new(verbosity, small) {
            Ok(d) => d,
            Err(ret) => return Err((ret, f)),
        };
        Ok(BzFile {
            handle: f,
            buf,
            in_pos: 0,
            avail_in: buf_n,
            writing: false,
            strm: Some(Strm::Read(d)),
            last_err: BZ_OK,
        })
    }

    /// C: BZ2_bzWriteOpen (bzlib.c:924).
    pub fn write_open(
        f: F,
        block_size_100k: i32,
        verbosity: i32,
        work_factor: i32,
    ) -> Result<BzFile<F>, (i32, F)> {
        if !(1..=9).contains(&block_size_100k)
            || !(0..=250).contains(&work_factor)
            || !(0..=4).contains(&verbosity)
        {
            return Err((BZ_PARAM_ERROR, f));
        }
        if f.ferror() {
            return Err((BZ_IO_ERROR, f));
        }
        let work_factor = if work_factor == 0 { 30 } else { work_factor };
        let c = match Compress::new(block_size_100k, verbosity, work_factor) {
            Ok(c) => c,
            Err(ret) => return Err((ret, f)),
        };
        Ok(BzFile {
            handle: f,
            buf: Box::new([0u8; BZ_MAX_UNUSED]),
            in_pos: 0,
            avail_in: 0,
            writing: true,
            strm: Some(Strm::Write(c)),
            last_err: BZ_OK,
        })
    }

    /// C: BZ2_bzRead (bzlib.c:1171): `(bzerror, count)`; the C return value is `count`.
    pub fn read(&mut self, out: &mut [u8]) -> (i32, i32) {
        seterr!(self, BZ_OK);
        if self.writing {
            return (seterr!(self, BZ_SEQUENCE_ERROR), 0);
        }
        let len = out.len();
        if len == 0 {
            return (seterr!(self, BZ_OK), 0);
        }
        let Some(Strm::Read(d)) = self.strm.as_mut() else {
            // a closed handle: the C would be use-after-free; report the sequence error
            return (seterr!(self, BZ_SEQUENCE_ERROR), 0);
        };
        let mut out_pos = 0usize;
        loop {
            if self.handle.ferror() {
                return (seterr!(self, BZ_IO_ERROR), 0);
            }
            if self.avail_in == 0 && !self.handle.feof_peek() {
                let n = self.handle.fread(&mut self.buf[..]);
                if self.handle.ferror() {
                    return (seterr!(self, BZ_IO_ERROR), 0);
                }
                self.avail_in = n;
                self.in_pos = 0;
            }

            let step = d.decompress(
                &self.buf[self.in_pos..self.in_pos + self.avail_in],
                &mut out[out_pos..],
            );
            self.in_pos += step.consumed;
            self.avail_in -= step.consumed;
            out_pos += step.produced;
            let ret = step.ret;
            let avail_out = len - out_pos;

            if ret != BZ_OK && ret != BZ_STREAM_END {
                return (seterr!(self, ret), 0);
            }
            if ret == BZ_OK && self.handle.feof_peek() && self.avail_in == 0 && avail_out > 0 {
                return (seterr!(self, BZ_UNEXPECTED_EOF), 0);
            }
            if ret == BZ_STREAM_END {
                return (seterr!(self, BZ_STREAM_END), out_pos as i32);
            }
            if avail_out == 0 {
                return (seterr!(self, BZ_OK), len as i32);
            }
        }
    }

    /// C: BZ2_bzWrite (bzlib.c:970): the bzerror.
    pub fn write(&mut self, data: &[u8]) -> i32 {
        seterr!(self, BZ_OK);
        if !self.writing {
            return seterr!(self, BZ_SEQUENCE_ERROR);
        }
        if self.handle.ferror() {
            return seterr!(self, BZ_IO_ERROR);
        }
        if data.is_empty() {
            return seterr!(self, BZ_OK);
        }
        let Some(Strm::Write(c)) = self.strm.as_mut() else {
            return seterr!(self, BZ_SEQUENCE_ERROR);
        };
        let mut input = data;
        loop {
            let step = c.compress(input, &mut self.buf[..], BZ_RUN);
            input = &input[step.consumed..];
            if step.ret != BZ_RUN_OK {
                return seterr!(self, step.ret);
            }
            if step.produced > 0 {
                let n = step.produced;
                let n2 = self.handle.fwrite(&self.buf[..n]);
                if n != n2 || self.handle.ferror() {
                    return seterr!(self, BZ_IO_ERROR);
                }
            }
            if input.is_empty() {
                return seterr!(self, BZ_OK);
            }
        }
    }

    /// C: BZ2_bzReadGetUnused (bzlib.c:1236): `(bzerror, unused bytes)`.
    pub fn read_get_unused(&mut self) -> (i32, &[u8]) {
        if self.last_err != BZ_STREAM_END {
            seterr!(self, BZ_SEQUENCE_ERROR);
            return (BZ_SEQUENCE_ERROR, &[]);
        }
        seterr!(self, BZ_OK);
        (BZ_OK, self.unused_bytes())
    }

    /// `strm.next_in[..strm.avail_in]`: the bytes read from the file but not consumed by the decompressor.
    pub fn unused_bytes(&self) -> &[u8] {
        &self.buf[self.in_pos..self.in_pos + self.avail_in]
    }

    /// C: BZ_SETERR's `bzf->lastErr = e`.
    pub fn set_last_err(&mut self, e: i32) {
        self.last_err = e;
    }

    /// C: BZ2_bzReadClose (bzlib.c:1146) on `&mut self`: `(bzerror, freed)`. `freed == false` means the C returned
    /// early and left the handle alive (read-close on a write handle).
    pub fn read_close_in_place(&mut self) -> (i32, bool) {
        seterr!(self, BZ_OK);
        if self.writing {
            return (seterr!(self, BZ_SEQUENCE_ERROR), false);
        }
        self.strm = None;
        (BZ_OK, true)
    }

    /// C: BZ2_bzReadClose: `(bzerror, file)`; `Err(handle)` when the C left the handle alive.
    pub fn read_close(mut self) -> (i32, Result<F, BzFile<F>>) {
        let (e, freed) = self.read_close_in_place();
        if freed {
            (e, Ok(self.handle))
        } else {
            (e, Err(self))
        }
    }

    /// C: BZ2_bzWriteClose64 (bzlib.c:1033) on `&mut self`: `(bzerror, nbytes_in, nbytes_out, freed)`. The totals
    /// are only meaningful when `bzerror == BZ_OK` (the C leaves its out-parameters at 0 on later errors and
    /// untouched on the three early errors; the C ABI layer replays that). `freed == false`: the handle stays alive.
    pub fn write_close64_in_place(&mut self, abandon: bool) -> (i32, u64, u64, bool) {
        if !self.writing {
            return (seterr!(self, BZ_SEQUENCE_ERROR), 0, 0, false);
        }
        if self.handle.ferror() {
            return (seterr!(self, BZ_IO_ERROR), 0, 0, false);
        }
        let Some(Strm::Write(c)) = self.strm.as_mut() else {
            return (seterr!(self, BZ_SEQUENCE_ERROR), 0, 0, false);
        };

        if !abandon && self.last_err == BZ_OK {
            loop {
                let step = c.compress(&[], &mut self.buf[..], BZ_FINISH);
                let ret = step.ret;
                if ret != BZ_FINISH_OK && ret != BZ_STREAM_END {
                    return (seterr!(self, ret), 0, 0, false);
                }
                if step.produced > 0 {
                    let n = step.produced;
                    let n2 = self.handle.fwrite(&self.buf[..n]);
                    if n != n2 || self.handle.ferror() {
                        return (seterr!(self, BZ_IO_ERROR), 0, 0, false);
                    }
                }
                if ret == BZ_STREAM_END {
                    break;
                }
            }
        }

        if !abandon && !self.handle.ferror() {
            self.handle.fflush();
            if self.handle.ferror() {
                return (seterr!(self, BZ_IO_ERROR), 0, 0, false);
            }
        }

        let (n_in, n_out) = (c.total_in(), c.total_out());
        seterr!(self, BZ_OK);
        self.strm = None;
        (BZ_OK, n_in, n_out, true)
    }

    /// C: BZ2_bzWriteClose64: `(bzerror, nbytes_in, nbytes_out, file)` (u64 totals); `Err(handle)` when the C
    /// returned early and left the handle alive.
    pub fn write_close64(mut self, abandon: bool) -> (i32, u64, u64, Result<F, BzFile<F>>) {
        let (e, i, o, freed) = self.write_close64_in_place(abandon);
        if freed {
            (e, i, o, Ok(self.handle))
        } else {
            (e, i, o, Err(self))
        }
    }

    /// C: BZ2_bzWriteClose (32-bit counters: `(bzerror, in_lo32, out_lo32, file)`).
    pub fn write_close(self, abandon: bool) -> (i32, u32, u32, Result<F, BzFile<F>>) {
        let (e, i, o, f) = self.write_close64(abandon);
        (e, i as u32, o as u32, f)
    }

    /// C: the `lastErr` field.
    pub fn last_err(&self) -> i32 {
        self.last_err
    }
    /// C: bzFile.writing
    pub fn is_writing(&self) -> bool {
        self.writing
    }
    /// C: `bzf->handle`.
    pub fn handle(&self) -> &F {
        &self.handle
    }
    /// The file, abandoning the compression/decompression state without any output (what a leaked C handle
    /// amounts to).
    pub fn into_handle(self) -> F {
        self.handle
    }

    // zlib-compatible wrappers
    /// C: BZ2_bzread (bzlib.c:1472)
    pub fn bzread(&mut self, buf: &mut [u8]) -> i32 {
        if self.last_err == BZ_STREAM_END {
            return 0;
        }
        let (bzerr, nread) = self.read(buf);
        if bzerr == BZ_OK || bzerr == BZ_STREAM_END {
            nread
        } else {
            -1
        }
    }
    /// C: BZ2_bzwrite (bzlib.c:1486)
    pub fn bzwrite(&mut self, buf: &[u8]) -> i32 {
        let bzerr = self.write(buf);
        if bzerr == BZ_OK {
            buf.len() as i32
        } else {
            -1
        }
    }
    /// C: BZ2_bzflush (does nothing, returns 0)
    pub fn bzflush(&mut self) -> i32 {
        0
    }
    /// C: BZ2_bzclose (bzlib.c:1511; closes the file unless it is stdin/stdout)
    pub fn bzclose(mut self) {
        if self.writing {
            let (bzerr, ..) = self.write_close64_in_place(false);
            if bzerr != BZ_OK {
                self.write_close64_in_place(true);
            }
        } else {
            self.read_close_in_place();
        }
        let fp = self.handle;
        if !fp.is_std_stream() {
            fp.fclose();
        }
    }
    /// C: BZ2_bzerror: `(message, errnum)`.
    pub fn bzerror(&self) -> (&'static str, i32) {
        let mut err = self.last_err;
        if err > 0 {
            err = 0;
        }
        (BZERRORSTRINGS[(-err) as usize], err)
    }
}

/// C: `bzerrorstrings` (bzlib.c:1541).
const BZERRORSTRINGS: [&str; 16] = [
    "OK",
    "SEQUENCE_ERROR",
    "PARAM_ERROR",
    "MEM_ERROR",
    "DATA_ERROR",
    "DATA_ERROR_MAGIC",
    "IO_ERROR",
    "UNEXPECTED_EOF",
    "OUTBUFF_FULL",
    "CONFIG_ERROR",
    "???",
    "???",
    "???",
    "???",
    "???",
    "???",
];

/// The parsed `mode` string of `bzopen_or_bzdopen` (bzlib.c:1375): `(block_size_100k, writing, small)`.
pub fn parse_open_mode(mode: &str) -> (i32, bool, bool) {
    let mut block_size_100k = 9;
    let mut writing = false;
    let mut small = false;
    for ch in mode.bytes() {
        match ch {
            b'r' => writing = false,
            b'w' => writing = true,
            b's' => small = true,
            c if c.is_ascii_digit() => block_size_100k = (c - b'0') as i32,
            _ => {}
        }
    }
    (block_size_100k, writing, small)
}

/// C: bzopen_or_bzdopen after the `FILE*` has been obtained: parses `mode` ("r", "w", "s", digit) and opens the
/// read or write handle on `fp`; on failure `fp` is closed unless it is stdin/stdout and None is returned.
pub fn bzopen_with<F: Stdio>(fp: F, mode: &str) -> Option<BzFile<F>> {
    let (mut block_size_100k, writing, small) = parse_open_mode(mode);
    let verbosity = 0;
    let work_factor = 30;
    let r = if writing {
        // Guard against total chaos and anarchy -- JRS
        block_size_100k = block_size_100k.clamp(1, 9);
        BzFile::write_open(fp, block_size_100k, verbosity, work_factor)
    } else {
        BzFile::read_open(fp, verbosity, small as i32, None)
    };
    match r {
        Ok(b) => Some(b),
        Err((_, fp)) => {
            if !fp.is_std_stream() {
                fp.fclose();
            }
            None
        }
    }
}

// ------------------------------------------------------------------------------------------------------------
// StdFile: `Stdio` over std::fs::File / stdin / stdout.

use std::fs::File;
use std::io::{Read, Write};

enum Inner {
    File(File),
    Stdin,
    Stdout,
}

/// A C-`FILE`-like wrapper over a file, stdin or stdout: sticky error flag, `ungetc`-style one byte peek.
/// Writes are unbuffered (errors surface at `fwrite` rather than at `fflush`/`fclose`).
pub struct StdFile {
    inner: Inner,
    peeked: Option<u8>,
    error: bool,
}

impl StdFile {
    fn new(inner: Inner) -> StdFile {
        StdFile {
            inner,
            peeked: None,
            error: false,
        }
    }
    /// Wraps an open file.
    pub fn from_file(f: File) -> StdFile {
        StdFile::new(Inner::File(f))
    }
    /// Standard input.
    pub fn stdin() -> StdFile {
        StdFile::new(Inner::Stdin)
    }
    /// Standard output.
    pub fn stdout() -> StdFile {
        StdFile::new(Inner::Stdout)
    }
    /// `fopen(path, writing ? "wb" : "rb")`; "" or None select stdin/stdout. None when `fopen` would fail.
    pub fn open(path: Option<&str>, writing: bool) -> Option<StdFile> {
        match path {
            None | Some("") => Some(if writing {
                StdFile::stdout()
            } else {
                StdFile::stdin()
            }),
            Some(p) => {
                let f = if writing {
                    File::create(p)
                } else {
                    File::open(p)
                };
                f.ok().map(StdFile::from_file)
            }
        }
    }
    fn raw_read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match &mut self.inner {
            Inner::File(f) => f.read(buf),
            Inner::Stdin => std::io::stdin().lock().read(buf),
            Inner::Stdout => Err(std::io::Error::from_raw_os_error(9)), // EBADF: read on a write stream
        }
    }
}

impl Stdio for StdFile {
    fn fread(&mut self, buf: &mut [u8]) -> usize {
        let mut n = 0;
        if buf.is_empty() {
            return 0;
        }
        if let Some(b) = self.peeked.take() {
            buf[0] = b;
            n = 1;
        }
        while n < buf.len() {
            match self.raw_read(&mut buf[n..]) {
                Ok(0) => break,
                Ok(k) => n += k,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => {
                    self.error = true;
                    break;
                }
            }
        }
        n
    }
    fn fwrite(&mut self, buf: &[u8]) -> usize {
        let mut n = 0;
        while n < buf.len() {
            let r = match &mut self.inner {
                Inner::File(f) => f.write(&buf[n..]),
                Inner::Stdout => std::io::stdout().lock().write(&buf[n..]),
                Inner::Stdin => Err(std::io::Error::from_raw_os_error(9)),
            };
            match r {
                Ok(0) => {
                    self.error = true;
                    break;
                }
                Ok(k) => n += k,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => {
                    self.error = true;
                    break;
                }
            }
        }
        n
    }
    fn ferror(&self) -> bool {
        self.error
    }
    fn fflush(&mut self) -> bool {
        let r = match &mut self.inner {
            Inner::File(f) => f.flush(),
            Inner::Stdout => std::io::stdout().flush(),
            Inner::Stdin => Ok(()),
        };
        if r.is_err() {
            self.error = true;
        }
        r.is_ok()
    }
    fn feof_peek(&mut self) -> bool {
        if self.peeked.is_some() {
            return false;
        }
        let mut b = [0u8; 1];
        loop {
            match self.raw_read(&mut b) {
                Ok(0) => return true,
                Ok(_) => {
                    self.peeked = Some(b[0]);
                    return false;
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => {
                    self.error = true;
                    return true;
                }
            }
        }
    }
    fn is_std_stream(&self) -> bool {
        matches!(self.inner, Inner::Stdin | Inner::Stdout)
    }
    fn fclose(self) {
        // dropping the File closes it; stdin/stdout are never closed by bzlib
    }
}

/// C: `BZ2_bzopen(path, mode)` over [`StdFile`]: `path` None or "" selects stdin/stdout; `mode` None is NULL.
pub fn bzopen(path: Option<&str>, mode: Option<&str>) -> Option<BzFile<StdFile>> {
    let mode = mode?;
    let (_, writing, _) = parse_open_mode(mode);
    let fp = StdFile::open(path, writing)?;
    bzopen_with(fp, mode)
}

/// C: `BZ2_bzdopen(fd, mode)` over [`StdFile`] (unix: `fdopen` on an owned descriptor).
#[cfg(unix)]
pub fn bzdopen(fd: std::os::fd::OwnedFd, mode: Option<&str>) -> Option<BzFile<StdFile>> {
    let mode = mode?;
    bzopen_with(StdFile::from_file(File::from(fd)), mode)
}
