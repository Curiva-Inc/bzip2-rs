//! C ABI over the Rust port: every symbol of the original `bzlib.h` (see `include/bzlib.h`, vendored unchanged),
//! with identical signatures and the same observable behaviour (return codes, `bz_stream` field updates, NULL and
//! invalid-state handling). This is the only place besides the `bzip2-tools`/`bzip2-cfile` libc glue where `unsafe`
//! is allowed (PORTING.md rule 4); each block carries a `// SAFETY:` note.
//!
//! Panics never unwind across the ABI boundary: every entry point runs inside `catch_unwind` and maps a panic to
//! `BZ_CONFIG_ERROR` / `-1` / `NULL` plus a message on stderr (last line of defence; the core never panics on
//! malformed input).
//!
//! Deviation (docs/deviations.md): `bzalloc`/`bzfree` are honoured for ONE representative state allocation per
//! stream instead of the C's several block allocations of exact sizes.

use bzip2::file::{parse_open_mode, BzFile};
use bzip2::{Compress, Decompress, Stdio};
use bzip2_cfile::CFile;
use std::ffi::{c_char, c_int, c_uint, c_void, CStr};
use std::panic::{catch_unwind, AssertUnwindSafe};

const BZ_OK: c_int = 0;
const BZ_STREAM_END: c_int = 4;
const BZ_SEQUENCE_ERROR: c_int = -1;
const BZ_PARAM_ERROR: c_int = -2;
const BZ_MEM_ERROR: c_int = -3;
const BZ_CONFIG_ERROR: c_int = -9;
const BZ_MAX_UNUSED: c_int = 5000;

type BzAlloc = unsafe extern "C" fn(*mut c_void, c_int, c_int) -> *mut c_void;
type BzFree = unsafe extern "C" fn(*mut c_void, *mut c_void);

/// `bz_stream`, field for field as in bzlib.h.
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
    pub bzalloc: Option<BzAlloc>,
    pub bzfree: Option<BzFree>,
    pub opaque: *mut c_void,
}

/// Opaque `BZFILE` (a `Box<BzFile<CFile>>` behind the pointer).
pub type BzFileC = c_void;

type Handle = BzFile<CFile>;

/// Runs `body`; a panic prints a message and yields `on_panic`.
fn guarded<T>(name: &str, on_panic: T, body: impl FnOnce() -> T) -> T {
    match catch_unwind(AssertUnwindSafe(body)) {
        Ok(v) => v,
        Err(_) => {
            eprintln!("bzip2-capi: internal error (panic) in {name}");
            on_panic
        }
    }
}

// -------------------------------------------------------------------------------------------------------------
// Low-level stream API (C: bzlib.c:148-880)

enum Kind {
    C(Compress),
    D(Decompress),
}

/// What `strm->state` points to (C: `EState`/`DState`): the stream back-pointer (`s->strm`), the representative
/// `bzalloc` block, and the codec state.
struct State {
    strm: *mut BzStream,
    block: *mut c_void,
    kind: Kind,
}

unsafe extern "C" fn default_bzalloc(
    _opaque: *mut c_void,
    items: c_int,
    size: c_int,
) -> *mut c_void {
    // C: bzlib.c:100 `malloc ( items * size )` (int product, converted to size_t)
    libc::malloc(items.wrapping_mul(size) as isize as usize)
}

unsafe extern "C" fn default_bzfree(_opaque: *mut c_void, addr: *mut c_void) {
    // C: bzlib.c:108
    if !addr.is_null() {
        libc::free(addr);
    }
}

/// Installs the default allocators (C: `if (strm->bzalloc == NULL) strm->bzalloc = default_bzalloc;` ...) and makes
/// the representative allocation. Returns the block, or NULL when `bzalloc` fails.
///
/// # Safety
/// `strm` is valid.
unsafe fn alloc_block(strm: *mut BzStream) -> *mut c_void {
    let s = &mut *strm;
    if s.bzalloc.is_none() {
        s.bzalloc = Some(default_bzalloc);
    }
    if s.bzfree.is_none() {
        s.bzfree = Some(default_bzfree);
    }
    let alloc = s.bzalloc.unwrap_or(default_bzalloc);
    alloc(s.opaque, 1, std::mem::size_of::<State>() as c_int)
}

/// C: the `strm == NULL` / `state == NULL` / `s->strm != strm` prologue of Compress/Decompress/End.
///
/// # Safety
/// `strm` is NULL or valid; a non-NULL `strm->state` was installed by an Init of this crate.
unsafe fn state_of<'a>(strm: *mut BzStream) -> Result<&'a mut State, c_int> {
    if strm.is_null() {
        return Err(BZ_PARAM_ERROR);
    }
    let st = (*strm).state as *mut State;
    if st.is_null() {
        return Err(BZ_PARAM_ERROR);
    }
    if (*st).strm != strm {
        return Err(BZ_PARAM_ERROR);
    }
    Ok(&mut *st)
}

// c_char is i8 or u8 depending on the target: the casts are needed on x86_64.
#[allow(clippy::unnecessary_cast)]
unsafe fn in_slice<'a>(p: *const c_char, n: c_uint) -> &'a [u8] {
    if p.is_null() || n == 0 {
        &[]
    } else {
        std::slice::from_raw_parts(p as *const u8, n as usize)
    }
}

#[allow(clippy::unnecessary_cast)]
unsafe fn out_slice<'a>(p: *mut c_char, n: c_uint) -> &'a mut [u8] {
    if p.is_null() || n == 0 {
        &mut []
    } else {
        std::slice::from_raw_parts_mut(p as *mut u8, n as usize)
    }
}

/// C: bzlib.c:148
///
/// # Safety
/// `strm` is NULL or points to a `bz_stream` whose `bzalloc`/`bzfree`/`opaque` are initialised.
#[no_mangle]
pub unsafe extern "C" fn BZ2_bzCompressInit(
    strm: *mut BzStream,
    block_size_100k: c_int,
    verbosity: c_int,
    work_factor: c_int,
) -> c_int {
    guarded("BZ2_bzCompressInit", BZ_CONFIG_ERROR, || {
        if strm.is_null()
            || !(1..=9).contains(&block_size_100k)
            || !(0..=250).contains(&work_factor)
        {
            return BZ_PARAM_ERROR;
        }
        let work_factor = if work_factor == 0 { 30 } else { work_factor };
        let block = alloc_block(strm);
        if block.is_null() {
            return BZ_MEM_ERROR;
        }
        let free_block = |strm: *mut BzStream, block: *mut c_void| {
            let s = &*strm;
            if let Some(f) = s.bzfree {
                f(s.opaque, block);
            }
        };
        let c = match Compress::new(block_size_100k, verbosity, work_factor) {
            Ok(c) => c,
            Err(code) => {
                free_block(strm, block);
                return code;
            }
        };
        let st = Box::new(State {
            strm,
            block,
            kind: Kind::C(c),
        });
        let s = &mut *strm;
        s.state = Box::into_raw(st) as *mut c_void;
        s.total_in_lo32 = 0;
        s.total_in_hi32 = 0;
        s.total_out_lo32 = 0;
        s.total_out_hi32 = 0;
        BZ_OK
    })
}

/// Hands the windows of `strm` to `f`, then advances the stream fields by what was consumed/produced and refreshes
/// the 64-bit totals (C: the `avail_*`/`next_*`/`total_*` updates in copy_input_until_stop/copy_output_until_stop).
unsafe fn with_windows(
    strm: *mut BzStream,
    f: impl FnOnce(&[u8], &mut [u8]) -> (bzip2::Step, u64, u64),
) -> c_int {
    let s = &mut *strm;
    let input = in_slice(s.next_in, s.avail_in);
    let output = out_slice(s.next_out, s.avail_out);
    let (step, tin, tout) = f(input, output);
    s.next_in = s.next_in.wrapping_add(step.consumed);
    s.avail_in -= step.consumed as c_uint;
    s.next_out = s.next_out.wrapping_add(step.produced);
    s.avail_out -= step.produced as c_uint;
    s.total_in_lo32 = tin as c_uint;
    s.total_in_hi32 = (tin >> 32) as c_uint;
    s.total_out_lo32 = tout as c_uint;
    s.total_out_hi32 = (tout >> 32) as c_uint;
    step.ret
}

/// C: bzlib.c:407
///
/// # Safety
/// `strm` is NULL or a stream initialised by `BZ2_bzCompressInit`, with valid `next_in`/`next_out` windows.
#[no_mangle]
pub unsafe extern "C" fn BZ2_bzCompress(strm: *mut BzStream, action: c_int) -> c_int {
    guarded("BZ2_bzCompress", BZ_CONFIG_ERROR, || {
        let st = match state_of(strm) {
            Ok(s) => s,
            Err(e) => return e,
        };
        let Kind::C(c) = &mut st.kind else {
            return BZ_PARAM_ERROR;
        };
        with_windows(strm, |i, o| {
            let step = c.compress(i, o, action);
            (step, c.total_in(), c.total_out())
        })
    })
}

/// C: bzlib.c:468
///
/// # Safety
/// `strm` is NULL or a stream initialised by `BZ2_bzCompressInit`.
#[no_mangle]
pub unsafe extern "C" fn BZ2_bzCompressEnd(strm: *mut BzStream) -> c_int {
    guarded("BZ2_bzCompressEnd", BZ_CONFIG_ERROR, || {
        let st = match state_of(strm) {
            Ok(s) => s,
            Err(e) => return e,
        };
        if !matches!(st.kind, Kind::C(_)) {
            return BZ_PARAM_ERROR;
        }
        end_state(strm);
        BZ_OK
    })
}

/// Frees the representative block with `bzfree`, drops the codec state, sets `strm->state = NULL`.
unsafe fn end_state(strm: *mut BzStream) {
    let s = &mut *strm;
    let st = Box::from_raw(s.state as *mut State);
    if let Some(f) = s.bzfree {
        f(s.opaque, st.block);
    }
    drop(st);
    s.state = std::ptr::null_mut();
}

/// C: bzlib.c:492
///
/// # Safety
/// `strm` is NULL or points to a `bz_stream` whose `bzalloc`/`bzfree`/`opaque` are initialised.
#[no_mangle]
pub unsafe extern "C" fn BZ2_bzDecompressInit(
    strm: *mut BzStream,
    verbosity: c_int,
    small: c_int,
) -> c_int {
    guarded("BZ2_bzDecompressInit", BZ_CONFIG_ERROR, || {
        if strm.is_null() {
            return BZ_PARAM_ERROR;
        }
        if small != 0 && small != 1 {
            return BZ_PARAM_ERROR;
        }
        if !(0..=4).contains(&verbosity) {
            return BZ_PARAM_ERROR;
        }
        let block = alloc_block(strm);
        if block.is_null() {
            return BZ_MEM_ERROR;
        }
        let d = match Decompress::new(verbosity, small) {
            Ok(d) => d,
            Err(code) => {
                let s = &*strm;
                if let Some(f) = s.bzfree {
                    f(s.opaque, block);
                }
                return code;
            }
        };
        let st = Box::new(State {
            strm,
            block,
            kind: Kind::D(d),
        });
        let s = &mut *strm;
        s.state = Box::into_raw(st) as *mut c_void;
        s.total_in_lo32 = 0;
        s.total_in_hi32 = 0;
        s.total_out_lo32 = 0;
        s.total_out_hi32 = 0;
        BZ_OK
    })
}

/// C: bzlib.c:808
///
/// # Safety
/// `strm` is NULL or a stream initialised by `BZ2_bzDecompressInit`, with valid `next_in`/`next_out` windows.
#[no_mangle]
pub unsafe extern "C" fn BZ2_bzDecompress(strm: *mut BzStream) -> c_int {
    guarded("BZ2_bzDecompress", BZ_CONFIG_ERROR, || {
        let st = match state_of(strm) {
            Ok(s) => s,
            Err(e) => return e,
        };
        let Kind::D(d) = &mut st.kind else {
            return BZ_PARAM_ERROR;
        };
        with_windows(strm, |i, o| {
            let step = d.decompress(i, o);
            (step, d.total_in(), d.total_out())
        })
    })
}

/// C: bzlib.c:851
///
/// # Safety
/// `strm` is NULL or a stream initialised by `BZ2_bzDecompressInit`.
#[no_mangle]
pub unsafe extern "C" fn BZ2_bzDecompressEnd(strm: *mut BzStream) -> c_int {
    guarded("BZ2_bzDecompressEnd", BZ_CONFIG_ERROR, || {
        let st = match state_of(strm) {
            Ok(s) => s,
            Err(e) => return e,
        };
        if !matches!(st.kind, Kind::D(_)) {
            return BZ_PARAM_ERROR;
        }
        end_state(strm);
        BZ_OK
    })
}

// -------------------------------------------------------------------------------------------------------------
// File I/O (C: bzlib.c:880-1370). BZFILE* is a Box<BzFile<CFile>> leaked into a raw pointer; the C `bzFile` is
// freed by ReadClose/WriteClose64 on success.

/// C: `BZ_SETERR` (the `bzf->lastErr` half is done by the Rust `BzFile`, or by `set_last_err`).
unsafe fn set_bzerror(bzerror: *mut c_int, e: c_int) {
    if !bzerror.is_null() {
        *bzerror = e;
    }
}

unsafe fn handle<'a>(b: *mut BzFileC) -> &'a mut Handle {
    &mut *(b as *mut Handle)
}

fn leak(h: Handle) -> *mut BzFileC {
    Box::into_raw(Box::new(h)) as *mut BzFileC
}

/// C: bzlib.c:1085
///
/// # Safety
/// `bzerror` is NULL or writable; `f` is NULL or a valid open `FILE*`; `unused` is NULL or valid for `nUnused`.
#[no_mangle]
pub unsafe extern "C" fn BZ2_bzReadOpen(
    bzerror: *mut c_int,
    f: *mut libc::FILE,
    verbosity: c_int,
    small: c_int,
    unused: *mut c_void,
    n_unused: c_int,
) -> *mut BzFileC {
    guarded("BZ2_bzReadOpen", std::ptr::null_mut(), || {
        set_bzerror(bzerror, BZ_OK);
        if f.is_null()
            || (unused.is_null() && n_unused != 0)
            || (!unused.is_null() && !(0..=BZ_MAX_UNUSED).contains(&n_unused))
        {
            set_bzerror(bzerror, BZ_PARAM_ERROR);
            return std::ptr::null_mut();
        }
        let un = (!unused.is_null())
            .then(|| std::slice::from_raw_parts(unused as *const u8, n_unused as usize));
        match Handle::read_open(CFile::from_raw(f), verbosity, small, un) {
            Ok(h) => leak(h),
            Err((e, _)) => {
                set_bzerror(bzerror, e);
                std::ptr::null_mut()
            }
        }
    })
}

/// C: bzlib.c:1146
///
/// # Safety
/// `bzerror` is NULL or writable; `b` is NULL or a handle from `BZ2_bzReadOpen`/`BZ2_bzWriteOpen`.
#[no_mangle]
pub unsafe extern "C" fn BZ2_bzReadClose(bzerror: *mut c_int, b: *mut BzFileC) {
    guarded("BZ2_bzReadClose", (), || {
        set_bzerror(bzerror, BZ_OK);
        if b.is_null() {
            return;
        }
        let (e, freed) = handle(b).read_close_in_place();
        set_bzerror(bzerror, e);
        if freed {
            drop(Box::from_raw(b as *mut Handle));
        }
    })
}

/// C: bzlib.c:1171
///
/// # Safety
/// `bzerror` is NULL or writable; `b` is NULL or a live handle; `buf` is NULL or valid for `len` bytes.
#[no_mangle]
pub unsafe extern "C" fn BZ2_bzRead(
    bzerror: *mut c_int,
    b: *mut BzFileC,
    buf: *mut c_void,
    len: c_int,
) -> c_int {
    guarded("BZ2_bzRead", 0, || {
        set_bzerror(bzerror, BZ_OK);
        if !b.is_null() {
            handle(b).set_last_err(BZ_OK);
        }
        if b.is_null() || buf.is_null() || len < 0 {
            if !b.is_null() {
                handle(b).set_last_err(BZ_PARAM_ERROR);
            }
            set_bzerror(bzerror, BZ_PARAM_ERROR);
            return 0;
        }
        let out = out_slice(buf as *mut c_char, len as c_uint);
        let (e, n) = handle(b).read(out);
        set_bzerror(bzerror, e);
        n
    })
}

/// C: bzlib.c:1236
///
/// # Safety
/// `bzerror` is NULL or writable; `b` is NULL or a live handle; `unused`/`n_unused` are NULL or writable.
#[no_mangle]
pub unsafe extern "C" fn BZ2_bzReadGetUnused(
    bzerror: *mut c_int,
    b: *mut BzFileC,
    unused: *mut *mut c_void,
    n_unused: *mut c_int,
) {
    guarded("BZ2_bzReadGetUnused", (), || {
        if b.is_null() {
            set_bzerror(bzerror, BZ_PARAM_ERROR);
            return;
        }
        let bzf = handle(b);
        if bzf.last_err() != BZ_STREAM_END {
            bzf.set_last_err(BZ_SEQUENCE_ERROR);
            set_bzerror(bzerror, BZ_SEQUENCE_ERROR);
            return;
        }
        if unused.is_null() || n_unused.is_null() {
            bzf.set_last_err(BZ_PARAM_ERROR);
            set_bzerror(bzerror, BZ_PARAM_ERROR);
            return;
        }
        bzf.set_last_err(BZ_OK);
        set_bzerror(bzerror, BZ_OK);
        let bytes = bzf.unused_bytes();
        *n_unused = bytes.len() as c_int;
        *unused = bytes.as_ptr() as *mut c_void;
    })
}

/// C: bzlib.c:924
///
/// # Safety
/// `bzerror` is NULL or writable; `f` is NULL or a valid open `FILE*`.
#[no_mangle]
pub unsafe extern "C" fn BZ2_bzWriteOpen(
    bzerror: *mut c_int,
    f: *mut libc::FILE,
    block_size_100k: c_int,
    verbosity: c_int,
    work_factor: c_int,
) -> *mut BzFileC {
    guarded("BZ2_bzWriteOpen", std::ptr::null_mut(), || {
        set_bzerror(bzerror, BZ_OK);
        if f.is_null() {
            set_bzerror(bzerror, BZ_PARAM_ERROR);
            return std::ptr::null_mut();
        }
        match Handle::write_open(CFile::from_raw(f), block_size_100k, verbosity, work_factor) {
            Ok(h) => leak(h),
            Err((e, _)) => {
                set_bzerror(bzerror, e);
                std::ptr::null_mut()
            }
        }
    })
}

/// C: bzlib.c:970
///
/// # Safety
/// `bzerror` is NULL or writable; `b` is NULL or a live handle; `buf` is NULL or valid for `len` bytes.
#[no_mangle]
pub unsafe extern "C" fn BZ2_bzWrite(
    bzerror: *mut c_int,
    b: *mut BzFileC,
    buf: *mut c_void,
    len: c_int,
) {
    guarded("BZ2_bzWrite", (), || {
        set_bzerror(bzerror, BZ_OK);
        if !b.is_null() {
            handle(b).set_last_err(BZ_OK);
        }
        if b.is_null() || buf.is_null() || len < 0 {
            if !b.is_null() {
                handle(b).set_last_err(BZ_PARAM_ERROR);
            }
            set_bzerror(bzerror, BZ_PARAM_ERROR);
            return;
        }
        let data = in_slice(buf as *const c_char, len as c_uint);
        let e = handle(b).write(data);
        set_bzerror(bzerror, e);
    })
}

/// C: bzlib.c:1015
///
/// # Safety
/// As `BZ2_bzWriteClose64`.
#[no_mangle]
pub unsafe extern "C" fn BZ2_bzWriteClose(
    bzerror: *mut c_int,
    b: *mut BzFileC,
    abandon: c_int,
    nbytes_in: *mut c_uint,
    nbytes_out: *mut c_uint,
) {
    BZ2_bzWriteClose64(
        bzerror,
        b,
        abandon,
        nbytes_in,
        std::ptr::null_mut(),
        nbytes_out,
        std::ptr::null_mut(),
    )
}

/// C: bzlib.c:1027
///
/// # Safety
/// `bzerror` and the `nbytes_*` pointers are NULL or writable; `b` is NULL or a live handle.
#[no_mangle]
pub unsafe extern "C" fn BZ2_bzWriteClose64(
    bzerror: *mut c_int,
    b: *mut BzFileC,
    abandon: c_int,
    nbytes_in_lo32: *mut c_uint,
    nbytes_in_hi32: *mut c_uint,
    nbytes_out_lo32: *mut c_uint,
    nbytes_out_hi32: *mut c_uint,
) {
    guarded("BZ2_bzWriteClose64", (), || {
        if b.is_null() {
            set_bzerror(bzerror, BZ_OK);
            return;
        }
        let bzf = handle(b);
        // The C zeroes the out-parameters only after its three early-error checks.
        let entered = bzf.is_writing() && !bzf.handle().ferror();
        let put = |p: *mut c_uint, v: c_uint| {
            if !p.is_null() {
                *p = v;
            }
        };
        if entered {
            put(nbytes_in_lo32, 0);
            put(nbytes_in_hi32, 0);
            put(nbytes_out_lo32, 0);
            put(nbytes_out_hi32, 0);
        }
        let (e, n_in, n_out, freed) = bzf.write_close64_in_place(abandon != 0);
        if e == BZ_OK {
            put(nbytes_in_lo32, n_in as c_uint);
            put(nbytes_in_hi32, (n_in >> 32) as c_uint);
            put(nbytes_out_lo32, n_out as c_uint);
            put(nbytes_out_hi32, (n_out >> 32) as c_uint);
        }
        set_bzerror(bzerror, e);
        if freed {
            drop(Box::from_raw(b as *mut Handle));
        }
    })
}

// -------------------------------------------------------------------------------------------------------------
// Utility functions (C: bzlib.c:1215-1340)

/// C: bzlib.c:1257
///
/// # Safety
/// `dest` is valid for `*dest_len` bytes, `source` for `source_len` bytes (or NULL); `dest_len` is NULL or valid.
#[no_mangle]
pub unsafe extern "C" fn BZ2_bzBuffToBuffCompress(
    dest: *mut c_char,
    dest_len: *mut c_uint,
    source: *mut c_char,
    source_len: c_uint,
    block_size_100k: c_int,
    verbosity: c_int,
    work_factor: c_int,
) -> c_int {
    guarded("BZ2_bzBuffToBuffCompress", BZ_CONFIG_ERROR, || {
        if dest.is_null() || dest_len.is_null() || source.is_null() {
            return BZ_PARAM_ERROR;
        }
        let out = out_slice(dest, *dest_len);
        let src = in_slice(source, source_len);
        bzip2::buff_to_buff_compress(
            out,
            &mut *dest_len,
            src,
            block_size_100k,
            verbosity,
            work_factor,
        )
    })
}

/// C: bzlib.c:1301
///
/// # Safety
/// As `BZ2_bzBuffToBuffCompress`.
#[no_mangle]
pub unsafe extern "C" fn BZ2_bzBuffToBuffDecompress(
    dest: *mut c_char,
    dest_len: *mut c_uint,
    source: *mut c_char,
    source_len: c_uint,
    small: c_int,
    verbosity: c_int,
) -> c_int {
    guarded("BZ2_bzBuffToBuffDecompress", BZ_CONFIG_ERROR, || {
        if dest.is_null() || dest_len.is_null() || source.is_null() {
            return BZ_PARAM_ERROR;
        }
        let out = out_slice(dest, *dest_len);
        let src = in_slice(source, source_len);
        bzip2::buff_to_buff_decompress(out, &mut *dest_len, src, small, verbosity)
    })
}

/// C: bzlib.c:1356
#[no_mangle]
pub extern "C" fn BZ2_bzlibVersion() -> *const c_char {
    c"1.0.8, 13-Jul-2019".as_ptr()
}

/// C: bzlib.c bzopen_or_bzdopen:1375, after the `FILE*` is obtained.
unsafe fn open_with(fp: Option<CFile>, mode: &[u8]) -> *mut BzFileC {
    let Some(fp) = fp else {
        return std::ptr::null_mut();
    };
    let mode = String::from_utf8_lossy(mode);
    match bzip2::file::bzopen_with(fp, &mode) {
        Some(h) => leak(h),
        None => std::ptr::null_mut(),
    }
}

/// C: bzlib.c:1440
///
/// # Safety
/// `path` is NULL or NUL-terminated; `mode` is NULL or NUL-terminated.
#[no_mangle]
pub unsafe extern "C" fn BZ2_bzopen(path: *const c_char, mode: *const c_char) -> *mut BzFileC {
    guarded("BZ2_bzopen", std::ptr::null_mut(), || {
        if mode.is_null() {
            return std::ptr::null_mut();
        }
        let mode = CStr::from_ptr(mode).to_bytes();
        let (_, writing, _) = parse_open_mode(&String::from_utf8_lossy(mode));
        let fp = if path.is_null() || *path == 0 {
            Some(if writing {
                CFile::stdout()
            } else {
                CFile::stdin()
            })
        } else {
            CFile::fopen(CStr::from_ptr(path), writing)
        };
        open_with(fp, mode)
    })
}

/// C: bzlib.c:1450
///
/// # Safety
/// `mode` is NULL or NUL-terminated; `fd` is an open descriptor owned by the returned handle.
#[no_mangle]
pub unsafe extern "C" fn BZ2_bzdopen(fd: c_int, mode: *const c_char) -> *mut BzFileC {
    guarded("BZ2_bzdopen", std::ptr::null_mut(), || {
        if mode.is_null() {
            return std::ptr::null_mut();
        }
        let mode = CStr::from_ptr(mode).to_bytes();
        let (_, writing, _) = parse_open_mode(&String::from_utf8_lossy(mode));
        open_with(CFile::fdopen(fd, writing), mode)
    })
}

/// C: bzlib.c:1472 (the C dereferences `b` unchecked; NULL gives -1 here)
///
/// # Safety
/// `b` is a live handle; `buf` is valid for `len` bytes.
#[no_mangle]
pub unsafe extern "C" fn BZ2_bzread(b: *mut BzFileC, buf: *mut c_void, len: c_int) -> c_int {
    guarded("BZ2_bzread", -1, || {
        if b.is_null() {
            return -1;
        }
        let bzf = handle(b);
        if bzf.last_err() == BZ_STREAM_END {
            return 0;
        }
        let mut err = 0;
        let n = BZ2_bzRead(&mut err, b, buf, len);
        if err == BZ_OK || err == BZ_STREAM_END {
            n
        } else {
            -1
        }
    })
}

/// C: bzlib.c:1486
///
/// # Safety
/// `b` is a live handle; `buf` is valid for `len` bytes.
#[no_mangle]
pub unsafe extern "C" fn BZ2_bzwrite(b: *mut BzFileC, buf: *mut c_void, len: c_int) -> c_int {
    guarded("BZ2_bzwrite", -1, || {
        let mut err = 0;
        BZ2_bzWrite(&mut err, b, buf, len);
        if err == BZ_OK {
            len
        } else {
            -1
        }
    })
}

/// C: bzlib.c:1500 (does nothing)
#[no_mangle]
pub extern "C" fn BZ2_bzflush(_b: *mut BzFileC) -> c_int {
    0
}

/// C: bzlib.c:1511
///
/// # Safety
/// `b` is NULL or a live handle, not used afterwards.
#[no_mangle]
pub unsafe extern "C" fn BZ2_bzclose(b: *mut BzFileC) {
    guarded("BZ2_bzclose", (), || {
        if b.is_null() {
            return;
        }
        // Box::from_raw + bzclose: write-close (retrying with abandon), read-close, fclose unless stdin/stdout.
        Box::from_raw(b as *mut Handle).bzclose();
    })
}

/// C: bzlib.c:1555 (the C dereferences `b` and `errnum` unchecked; here NULL `b` reports BZ_PARAM_ERROR)
///
/// # Safety
/// `b` is a live handle; `errnum` is NULL or writable.
#[no_mangle]
pub unsafe extern "C" fn BZ2_bzerror(b: *mut BzFileC, errnum: *mut c_int) -> *const c_char {
    guarded("BZ2_bzerror", c"CONFIG_ERROR".as_ptr(), || {
        let (msg, err) = if b.is_null() {
            ("PARAM_ERROR", BZ_PARAM_ERROR)
        } else {
            handle(b).bzerror()
        };
        if !errnum.is_null() {
            *errnum = err;
        }
        error_cstr(msg).as_ptr()
    })
}

fn error_cstr(msg: &str) -> &'static CStr {
    match msg {
        "OK" => c"OK",
        "SEQUENCE_ERROR" => c"SEQUENCE_ERROR",
        "PARAM_ERROR" => c"PARAM_ERROR",
        "MEM_ERROR" => c"MEM_ERROR",
        "DATA_ERROR" => c"DATA_ERROR",
        "DATA_ERROR_MAGIC" => c"DATA_ERROR_MAGIC",
        "IO_ERROR" => c"IO_ERROR",
        "UNEXPECTED_EOF" => c"UNEXPECTED_EOF",
        "OUTBUFF_FULL" => c"OUTBUFF_FULL",
        "CONFIG_ERROR" => c"CONFIG_ERROR",
        _ => c"???",
    }
}
