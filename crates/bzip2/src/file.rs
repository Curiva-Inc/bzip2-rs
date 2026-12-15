//! C: bzlib.c, "File I/O stuff" — `BZ2_bzReadOpen` ... `BZ2_bzWriteClose64` and the zlib-style
//! `BZ2_bzopen`/`bzread`/`bzwrite`/`bzflush`/`bzclose`/`bzerror` wrappers. SKELETON.
//!
//! The C code works on `FILE*`; here it works on any [`Stdio`], the subset of `<stdio.h>` that bzlib.c uses, with
//! the same semantics (`fread` returns the number of bytes read, a short count is EOF or error, `ferror` is a sticky
//! flag, ...). `bzip2-capi` implements [`Stdio`] over a real `FILE*`.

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

/// C: `bzFile`. One type for both directions, exactly as in C (`writing` selects the mode; calling a read function
/// on a write handle is BZ_SEQUENCE_ERROR).
pub struct BzFile<F: Stdio> {
    _f: std::marker::PhantomData<F>,
}

impl<F: Stdio> BzFile<F> {
    /// C: BZ2_bzReadOpen. `Err((bzerror, f))` returns the file (the C returns NULL and leaves `f` with the caller).
    pub fn read_open(
        _f: F,
        _verbosity: i32,
        _small: i32,
        _unused: Option<&[u8]>,
    ) -> Result<BzFile<F>, (i32, F)> {
        todo!()
    }
    /// C: BZ2_bzWriteOpen.
    pub fn write_open(
        _f: F,
        _block_size_100k: i32,
        _verbosity: i32,
        _work_factor: i32,
    ) -> Result<BzFile<F>, (i32, F)> {
        todo!()
    }
    /// C: BZ2_bzRead: `(bzerror, count)`; the C return value is `count`.
    pub fn read(&mut self, _buf: &mut [u8]) -> (i32, i32) {
        todo!()
    }
    /// C: BZ2_bzWrite: the bzerror.
    pub fn write(&mut self, _buf: &[u8]) -> i32 {
        todo!()
    }
    /// C: BZ2_bzReadGetUnused: `(bzerror, unused bytes)`.
    pub fn read_get_unused(&mut self) -> (i32, &[u8]) {
        todo!()
    }
    /// C: BZ2_bzReadClose: `(bzerror, file)`.
    pub fn read_close(self) -> (i32, F) {
        todo!()
    }
    /// C: BZ2_bzWriteClose64: `(bzerror, nbytes_in, nbytes_out, file)` (u64 totals).
    pub fn write_close64(self, _abandon: bool) -> (i32, u64, u64, F) {
        todo!()
    }
    /// C: BZ2_bzWriteClose (32-bit counters: `(bzerror, in_lo32, out_lo32, file)`).
    pub fn write_close(self, _abandon: bool) -> (i32, u32, u32, F) {
        todo!()
    }
    /// C: the `lastErr` field.
    pub fn last_err(&self) -> i32 {
        todo!()
    }
    /// C: bzFile.writing
    pub fn is_writing(&self) -> bool {
        todo!()
    }

    // zlib-compatible wrappers
    /// C: BZ2_bzread
    pub fn bzread(&mut self, _buf: &mut [u8]) -> i32 {
        todo!()
    }
    /// C: BZ2_bzwrite
    pub fn bzwrite(&mut self, _buf: &[u8]) -> i32 {
        todo!()
    }
    /// C: BZ2_bzflush (does nothing, returns 0)
    pub fn bzflush(&mut self) -> i32 {
        0
    }
    /// C: BZ2_bzclose (closes the file unless it is stdin/stdout)
    pub fn bzclose(self) {
        todo!()
    }
    /// C: BZ2_bzerror: `(message, errnum)`.
    pub fn bzerror(&self) -> (&'static str, i32) {
        todo!()
    }
}

/// C: bzopen_or_bzdopen after the `FILE*` has been obtained: parses `mode` ("r", "w", "s", digit) and opens the
/// read or write handle on `fp`; on failure `fp` is closed unless it is stdin/stdout and None is returned.
pub fn bzopen_with<F: Stdio>(_fp: F, _mode: &str) -> Option<BzFile<F>> {
    todo!()
}
