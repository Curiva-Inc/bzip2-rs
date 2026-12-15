//! The original C libbz2 1.0.8 (compiled by `build.rs` from `oracle/bzip2`) with thin safe wrappers, plus the paths of
//! the C executables built next to it. Used only as the reference in differential tests.

use std::os::raw::{c_char, c_int, c_uint, c_void};
use std::path::PathBuf;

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

/// Raw C declarations (`bz_stream` and the functions of bzlib.h).
pub mod ffi {
    use super::*;

    #[repr(C)]
    pub struct BzStream {
        pub next_in: *mut c_char,
        pub avail_in: c_uint,
        pub total_in_lo32: c_uint,
        pub total_in_hi32: c_uint,
        pub next_out: *mut c_char,
        pub avail_out: c_uint,
        pub total_out_lo32: c_uint,
        pub total_out_hi32: c_uint,
        pub state: *mut c_void,
        pub bzalloc: Option<unsafe extern "C" fn(*mut c_void, c_int, c_int) -> *mut c_void>,
        pub bzfree: Option<unsafe extern "C" fn(*mut c_void, *mut c_void)>,
        pub opaque: *mut c_void,
    }

    impl BzStream {
        pub fn zeroed() -> BzStream {
            BzStream {
                next_in: std::ptr::null_mut(),
                avail_in: 0,
                total_in_lo32: 0,
                total_in_hi32: 0,
                next_out: std::ptr::null_mut(),
                avail_out: 0,
                total_out_lo32: 0,
                total_out_hi32: 0,
                state: std::ptr::null_mut(),
                bzalloc: None,
                bzfree: None,
                opaque: std::ptr::null_mut(),
            }
        }
    }

    pub type BzFile = c_void;

    extern "C" {
        pub fn BZ2_bzCompressInit(s: *mut BzStream, bs: c_int, v: c_int, wf: c_int) -> c_int;
        pub fn BZ2_bzCompress(s: *mut BzStream, action: c_int) -> c_int;
        pub fn BZ2_bzCompressEnd(s: *mut BzStream) -> c_int;
        pub fn BZ2_bzDecompressInit(s: *mut BzStream, v: c_int, small: c_int) -> c_int;
        pub fn BZ2_bzDecompress(s: *mut BzStream) -> c_int;
        pub fn BZ2_bzDecompressEnd(s: *mut BzStream) -> c_int;

        pub fn BZ2_bzReadOpen(
            err: *mut c_int,
            f: *mut libc::FILE,
            verbosity: c_int,
            small: c_int,
            unused: *mut c_void,
            n_unused: c_int,
        ) -> *mut BzFile;
        pub fn BZ2_bzReadClose(err: *mut c_int, b: *mut BzFile);
        pub fn BZ2_bzReadGetUnused(
            err: *mut c_int,
            b: *mut BzFile,
            unused: *mut *mut c_void,
            n_unused: *mut c_int,
        );
        pub fn BZ2_bzRead(err: *mut c_int, b: *mut BzFile, buf: *mut c_void, len: c_int) -> c_int;
        pub fn BZ2_bzWriteOpen(
            err: *mut c_int,
            f: *mut libc::FILE,
            bs: c_int,
            verbosity: c_int,
            wf: c_int,
        ) -> *mut BzFile;
        pub fn BZ2_bzWrite(err: *mut c_int, b: *mut BzFile, buf: *mut c_void, len: c_int);
        pub fn BZ2_bzWriteClose(
            err: *mut c_int,
            b: *mut BzFile,
            abandon: c_int,
            n_in: *mut c_uint,
            n_out: *mut c_uint,
        );
        pub fn BZ2_bzWriteClose64(
            err: *mut c_int,
            b: *mut BzFile,
            abandon: c_int,
            n_in_lo: *mut c_uint,
            n_in_hi: *mut c_uint,
            n_out_lo: *mut c_uint,
            n_out_hi: *mut c_uint,
        );
        pub fn BZ2_bzBuffToBuffCompress(
            dest: *mut c_char,
            dest_len: *mut c_uint,
            source: *mut c_char,
            source_len: c_uint,
            bs: c_int,
            v: c_int,
            wf: c_int,
        ) -> c_int;
        pub fn BZ2_bzBuffToBuffDecompress(
            dest: *mut c_char,
            dest_len: *mut c_uint,
            source: *mut c_char,
            source_len: c_uint,
            small: c_int,
            v: c_int,
        ) -> c_int;
        pub fn BZ2_bzlibVersion() -> *const c_char;
        pub fn BZ2_bzopen(path: *const c_char, mode: *const c_char) -> *mut BzFile;
        pub fn BZ2_bzdopen(fd: c_int, mode: *const c_char) -> *mut BzFile;
        pub fn BZ2_bzread(b: *mut BzFile, buf: *mut c_void, len: c_int) -> c_int;
        pub fn BZ2_bzwrite(b: *mut BzFile, buf: *mut c_void, len: c_int) -> c_int;
        pub fn BZ2_bzflush(b: *mut BzFile) -> c_int;
        pub fn BZ2_bzclose(b: *mut BzFile);
        pub fn BZ2_bzerror(b: *mut BzFile, errnum: *mut c_int) -> *const c_char;
    }
}

/// Result of one `BZ2_bzCompress` / `BZ2_bzDecompress` call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Step {
    pub ret: i32,
    pub consumed: usize,
    pub produced: usize,
}

/// A C compression stream (`BZ2_bzCompressInit` ... `BZ2_bzCompressEnd`).
pub struct Compress {
    s: Box<ffi::BzStream>,
    live: bool,
}

impl Compress {
    pub fn new(block_size_100k: i32, verbosity: i32, work_factor: i32) -> Result<Compress, i32> {
        let mut s = Box::new(ffi::BzStream::zeroed());
        // SAFETY: `s` is a valid zeroed bz_stream, as the C API requires (bzalloc = NULL selects malloc).
        let r =
            unsafe { ffi::BZ2_bzCompressInit(&mut *s, block_size_100k, verbosity, work_factor) };
        if r != BZ_OK {
            return Err(r);
        }
        Ok(Compress { s, live: true })
    }

    /// One call with the given input and output windows; `action` is BZ_RUN/BZ_FLUSH/BZ_FINISH.
    pub fn compress(&mut self, input: &[u8], output: &mut [u8], action: i32) -> Step {
        self.s.next_in = input.as_ptr() as *mut c_char;
        self.s.avail_in = input.len() as c_uint;
        self.s.next_out = output.as_mut_ptr() as *mut c_char;
        self.s.avail_out = output.len() as c_uint;
        // SAFETY: the pointers cover exactly the given slices, which outlive the call.
        let ret = unsafe { ffi::BZ2_bzCompress(&mut *self.s, action) };
        let consumed = input.len() - self.s.avail_in as usize;
        let produced = output.len() - self.s.avail_out as usize;
        self.s.next_in = std::ptr::null_mut();
        self.s.next_out = std::ptr::null_mut();
        self.s.avail_in = 0;
        self.s.avail_out = 0;
        Step {
            ret,
            consumed,
            produced,
        }
    }

    pub fn total_in(&self) -> u64 {
        ((self.s.total_in_hi32 as u64) << 32) | self.s.total_in_lo32 as u64
    }
    pub fn total_out(&self) -> u64 {
        ((self.s.total_out_hi32 as u64) << 32) | self.s.total_out_lo32 as u64
    }

    /// `BZ2_bzCompressEnd` explicitly (also done on drop); returns its status.
    pub fn end(&mut self) -> i32 {
        // SAFETY: stream was initialised; calling End twice is a C-level SEQUENCE/PARAM error, not UB.
        let r = unsafe { ffi::BZ2_bzCompressEnd(&mut *self.s) };
        self.live = false;
        r
    }
}

impl Drop for Compress {
    fn drop(&mut self) {
        if self.live {
            self.end();
        }
    }
}

/// A C decompression stream.
pub struct Decompress {
    s: Box<ffi::BzStream>,
    live: bool,
}

impl Decompress {
    pub fn new(verbosity: i32, small: i32) -> Result<Decompress, i32> {
        let mut s = Box::new(ffi::BzStream::zeroed());
        // SAFETY: valid zeroed bz_stream.
        let r = unsafe { ffi::BZ2_bzDecompressInit(&mut *s, verbosity, small) };
        if r != BZ_OK {
            return Err(r);
        }
        Ok(Decompress { s, live: true })
    }

    pub fn decompress(&mut self, input: &[u8], output: &mut [u8]) -> Step {
        self.s.next_in = input.as_ptr() as *mut c_char;
        self.s.avail_in = input.len() as c_uint;
        self.s.next_out = output.as_mut_ptr() as *mut c_char;
        self.s.avail_out = output.len() as c_uint;
        // SAFETY: the pointers cover exactly the given slices, which outlive the call.
        let ret = unsafe { ffi::BZ2_bzDecompress(&mut *self.s) };
        let consumed = input.len() - self.s.avail_in as usize;
        let produced = output.len() - self.s.avail_out as usize;
        self.s.next_in = std::ptr::null_mut();
        self.s.next_out = std::ptr::null_mut();
        self.s.avail_in = 0;
        self.s.avail_out = 0;
        Step {
            ret,
            consumed,
            produced,
        }
    }

    pub fn total_in(&self) -> u64 {
        ((self.s.total_in_hi32 as u64) << 32) | self.s.total_in_lo32 as u64
    }
    pub fn total_out(&self) -> u64 {
        ((self.s.total_out_hi32 as u64) << 32) | self.s.total_out_lo32 as u64
    }

    pub fn end(&mut self) -> i32 {
        // SAFETY: stream was initialised.
        let r = unsafe { ffi::BZ2_bzDecompressEnd(&mut *self.s) };
        self.live = false;
        r
    }
}

impl Drop for Decompress {
    fn drop(&mut self) {
        if self.live {
            self.end();
        }
    }
}

/// `BZ2_bzBuffToBuffCompress` into a buffer of `dest_cap` bytes: `(status, bytes written)`.
pub fn buff_to_buff_compress(
    src: &[u8],
    dest_cap: usize,
    block_size_100k: i32,
    verbosity: i32,
    work_factor: i32,
) -> (i32, Vec<u8>) {
    let mut dest = vec![0u8; dest_cap];
    let mut dest_len = dest_cap as c_uint;
    // SAFETY: dest/src are valid for the lengths passed.
    let r = unsafe {
        ffi::BZ2_bzBuffToBuffCompress(
            dest.as_mut_ptr() as *mut c_char,
            &mut dest_len,
            src.as_ptr() as *mut c_char,
            src.len() as c_uint,
            block_size_100k,
            verbosity,
            work_factor,
        )
    };
    dest.truncate(if r == BZ_OK { dest_len as usize } else { 0 });
    (r, dest)
}

/// `BZ2_bzBuffToBuffDecompress` into `dest_cap` bytes: `(status, bytes written)`.
pub fn buff_to_buff_decompress(
    src: &[u8],
    dest_cap: usize,
    small: i32,
    verbosity: i32,
) -> (i32, Vec<u8>) {
    let mut dest = vec![0u8; dest_cap];
    let mut dest_len = dest_cap as c_uint;
    // SAFETY: dest/src are valid for the lengths passed.
    let r = unsafe {
        ffi::BZ2_bzBuffToBuffDecompress(
            dest.as_mut_ptr() as *mut c_char,
            &mut dest_len,
            src.as_ptr() as *mut c_char,
            src.len() as c_uint,
            small,
            verbosity,
        )
    };
    dest.truncate(if r == BZ_OK { dest_len as usize } else { 0 });
    (r, dest)
}

/// `BZ2_bzlibVersion()`.
pub fn lib_version() -> String {
    // SAFETY: returns a static NUL-terminated string.
    unsafe {
        std::ffi::CStr::from_ptr(ffi::BZ2_bzlibVersion())
            .to_string_lossy()
            .into_owned()
    }
}

/// Paths of the C executables built from the pinned original.
pub mod bin {
    use super::PathBuf;
    pub fn bzip2() -> PathBuf {
        PathBuf::from(env!("BZ2_ORACLE_BZIP2"))
    }
    pub fn bzip2recover() -> PathBuf {
        PathBuf::from(env!("BZ2_ORACLE_BZIP2RECOVER"))
    }
    pub fn spew_g() -> PathBuf {
        PathBuf::from(env!("BZ2_ORACLE_SPEWG"))
    }
    pub fn mk251() -> PathBuf {
        PathBuf::from(env!("BZ2_ORACLE_MK251"))
    }
    pub fn unzcrash() -> PathBuf {
        PathBuf::from(env!("BZ2_ORACLE_UNZCRASH"))
    }
}

/// The pinned C source directory (for sample files).
pub fn source_dir() -> PathBuf {
    PathBuf::from(env!("BZ2_ORACLE_SRC"))
}
