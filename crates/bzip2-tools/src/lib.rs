//! Shared libc plumbing for the ports of the bzip2 programs (`bzip2.c`, `bzip2recover.c`, `spewG.c`, `mk251.c`,
//! `unzcrash.c`). The C programs talk to `stdio` and `errno` directly; the ports do the same through libc so that
//! buffering, ordering of stderr output and `strerror`/`perror` texts are the C ones.

use std::ffi::{CStr, CString};
use std::os::unix::ffi::OsStringExt;

use libc::{c_char, c_int, FILE};

extern "C" {
    #[allow(non_upper_case_globals)]
    pub static mut stdin: *mut FILE;
    #[allow(non_upper_case_globals)]
    pub static mut stdout: *mut FILE;
    #[allow(non_upper_case_globals)]
    pub static mut stderr: *mut FILE;
}

/// The C `stdin`.
pub fn c_stdin() -> *mut FILE {
    // SAFETY: reading the libc global (a plain pointer value, never written by us).
    unsafe { stdin }
}

/// The C `stdout`.
pub fn c_stdout() -> *mut FILE {
    // SAFETY: as above.
    unsafe { stdout }
}

/// The C `stderr`.
pub fn c_stderr() -> *mut FILE {
    // SAFETY: as above.
    unsafe { stderr }
}

/// `errno`.
pub fn errno() -> c_int {
    // SAFETY: __errno_location returns the valid thread-local errno slot.
    unsafe { *libc::__errno_location() }
}

/// `errno = e`.
pub fn set_errno(e: c_int) {
    // SAFETY: as above.
    unsafe {
        *libc::__errno_location() = e;
    }
}

/// `fwrite` of `buf` to the C `stderr` (unbuffered: one write per call, like one `fprintf`).
pub fn stderr_write(buf: &[u8]) {
    // SAFETY: stderr is a valid FILE*, buf is valid for buf.len() bytes.
    unsafe {
        libc::fwrite(
            buf.as_ptr() as *const libc::c_void,
            1,
            buf.len(),
            c_stderr(),
        );
    }
}

/// One `fprintf ( stderr, ... )`: concatenates the already formatted parts and writes them in one go.
pub fn eprint_parts(parts: &[&[u8]]) {
    stderr_write(&parts.concat());
}

/// `fflush(stderr)`.
pub fn stderr_flush() {
    // SAFETY: valid FILE*.
    unsafe {
        libc::fflush(c_stderr());
    }
}

/// A C string from bytes; stops at the first NUL like every C string function would.
pub fn cstr(b: &[u8]) -> CString {
    let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    CString::new(&b[..end]).expect("no NUL before end")
}

/// `strerror(e)` as bytes.
pub fn strerror(e: c_int) -> Vec<u8> {
    // SAFETY: strerror returns a valid NUL-terminated string (static or thread-local buffer).
    unsafe { CStr::from_ptr(libc::strerror(e)).to_bytes().to_vec() }
}

/// `strerror(errno)`, with `errno` read first.
pub fn strerror_errno() -> Vec<u8> {
    let e = errno();
    strerror(e)
}

/// `perror(prefix)`, using the `errno` the caller saved (or the current one when `e` is None).
pub fn perror(prefix: &[u8], e: Option<c_int>) {
    let p = cstr(prefix);
    if let Some(e) = e {
        set_errno(e);
    }
    // SAFETY: p is a valid C string.
    unsafe {
        libc::perror(p.as_ptr());
    }
}

/// argv as raw bytes (C `char*`), whatever the encoding.
pub fn args_bytes() -> Vec<Vec<u8>> {
    std::env::args_os().map(|a| a.into_vec()).collect()
}

/// The Rust runtime ignores SIGPIPE; the C programs die of it. Restore the default action.
pub fn restore_sigpipe() {
    // SAFETY: plain signal(2) call with SIG_DFL.
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
}

/// `exit(code)` (flushes C stdio, like the C `exit`).
pub fn exit(code: i32) -> ! {
    std::process::exit(code)
}

/// `fopen(name, mode)`; NULL on failure with `errno` set.
pub fn fopen(name: &[u8], mode: &str) -> *mut FILE {
    let n = cstr(name);
    let m = cstr(mode.as_bytes());
    // SAFETY: both are valid C strings.
    unsafe { libc::fopen(n.as_ptr(), m.as_ptr() as *const c_char) }
}
