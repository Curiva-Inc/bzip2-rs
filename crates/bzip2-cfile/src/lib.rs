//! `bzip2::Stdio` implemented on a real C `FILE*`, so the high-level bzlib API behaves exactly as the C does on
//! stdio streams (buffering, sticky `ferror`, `stdin`/`stdout`).

use bzip2::Stdio;
use libc::FILE;

extern "C" {
    static mut stdin: *mut FILE;
    static mut stdout: *mut FILE;
}

/// A borrowed or owned C `FILE*`. Dropping does NOT close it; [`Stdio::fclose`] does.
#[derive(Debug)]
pub struct CFile(pub *mut FILE);

impl CFile {
    /// # Safety
    /// `f` must be a valid open `FILE*` for as long as the `CFile` is used.
    pub unsafe fn from_raw(f: *mut FILE) -> CFile {
        CFile(f)
    }
    pub fn as_ptr(&self) -> *mut FILE {
        self.0
    }
    /// The C `stdin`.
    pub fn stdin() -> CFile {
        // SAFETY: reading the libc global.
        CFile(unsafe { stdin })
    }
    /// The C `stdout`.
    pub fn stdout() -> CFile {
        // SAFETY: reading the libc global.
        CFile(unsafe { stdout })
    }
    /// `fopen(path, writing ? "wb" : "rb")`; None when fopen fails.
    pub fn fopen(path: &std::ffi::CStr, writing: bool) -> Option<CFile> {
        let mode = if writing { c"wb" } else { c"rb" };
        // SAFETY: both strings are NUL-terminated.
        let f = unsafe { libc::fopen(path.as_ptr(), mode.as_ptr()) };
        (!f.is_null()).then_some(CFile(f))
    }
    /// `fdopen(fd, writing ? "wb" : "rb")`; None when fdopen fails.
    pub fn fdopen(fd: libc::c_int, writing: bool) -> Option<CFile> {
        let mode = if writing { c"wb" } else { c"rb" };
        // SAFETY: mode is NUL-terminated; fdopen validates the descriptor itself.
        let f = unsafe { libc::fdopen(fd, mode.as_ptr()) };
        (!f.is_null()).then_some(CFile(f))
    }
}

impl Stdio for CFile {
    fn fread(&mut self, buf: &mut [u8]) -> usize {
        // SAFETY: buf is valid for buf.len() bytes; self.0 is a valid FILE* (CFile invariant).
        unsafe { libc::fread(buf.as_mut_ptr() as *mut libc::c_void, 1, buf.len(), self.0) }
    }
    fn fwrite(&mut self, buf: &[u8]) -> usize {
        // SAFETY: as above.
        unsafe { libc::fwrite(buf.as_ptr() as *const libc::c_void, 1, buf.len(), self.0) }
    }
    fn ferror(&self) -> bool {
        // SAFETY: valid FILE*.
        unsafe { libc::ferror(self.0) != 0 }
    }
    fn fflush(&mut self) -> bool {
        // SAFETY: valid FILE*.
        unsafe { libc::fflush(self.0) == 0 }
    }
    fn feof_peek(&mut self) -> bool {
        // SAFETY: valid FILE*.
        unsafe {
            let c = libc::fgetc(self.0);
            if c == libc::EOF {
                return true;
            }
            libc::ungetc(c, self.0);
            false
        }
    }
    fn is_std_stream(&self) -> bool {
        // SAFETY: reading the libc globals.
        unsafe { self.0 == stdin || self.0 == stdout }
    }
    fn fclose(self) {
        // SAFETY: valid FILE*, consumed.
        unsafe {
            libc::fclose(self.0);
        }
    }
}
