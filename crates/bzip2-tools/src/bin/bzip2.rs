//! Port of `bzip2.c` (bzip2 1.0.8): the complete command line program. Function names are the C ones in snake_case
//! and appear in the C order; each carries a `// C: bzip2.c:LINE` pointer. Messages, exit statuses and the order of
//! stdio/stderr output are those of the C program. Data goes through the C `FILE*` streams (`bzip2_cfile::CFile`),
//! never through Rust's `std::io`.

use std::cell::UnsafeCell;

use bzip2::{
    BzFile, Stdio, BZ_CONFIG_ERROR, BZ_DATA_ERROR, BZ_DATA_ERROR_MAGIC, BZ_IO_ERROR, BZ_MAX_UNUSED,
    BZ_MEM_ERROR, BZ_OK, BZ_STREAM_END, BZ_UNEXPECTED_EOF,
};
use bzip2_cfile::CFile;
use bzip2_tools::{
    args_bytes, c_stdin, c_stdout, cstr, eprint_parts, errno, exit, fopen, perror, restore_sigpipe,
    stderr_flush, strerror_errno,
};
use libc::{c_char, c_int, FILE};

// C: bzip2.c:59
const EOF: c_int = -1;

// C: bzip2.c:77
const PATH_SEP: u8 = b'/';

// C: bzip2.c:189 source modes; F==file, I==stdin, O==stdout
const SM_I2O: i32 = 1;
const SM_F2O: i32 = 2;
const SM_F2F: i32 = 3;

// C: bzip2.c:194 operation modes
const OM_Z: i32 = 1;
const OM_UNZ: i32 = 2;
const OM_TEST: i32 = 3;

// C: bzip2.c:202
const FILE_NAME_LEN: usize = 1034;

// C: bzip2.c:183-211 — the program's global variables. The C program is single threaded and its signal handlers
// read and write these, so they live in one process-wide cell.
struct Globals {
    verbosity: i32,
    keep_input_files: bool,
    small_mode: bool,
    delete_output_on_interrupt: bool,
    force_overwrite: bool,
    test_fails_exist: bool,
    unz_fails_exist: bool,
    noisy: bool,
    num_file_names: i32,
    num_files_processed: i32,
    block_size_100k: i32,
    exit_value: i32,
    op_mode: i32,
    src_mode: i32,
    longest_file_name: i32,
    in_name: Vec<u8>,
    out_name: Vec<u8>,
    prog_name: Vec<u8>,
    output_handle_just_in_case: *mut FILE,
    work_factor: i32,
    /// C: `static struct stat fileMetaInfo` (bzip2.c:1034)
    file_meta_info: libc::stat,
}

struct GlobalCell(UnsafeCell<Globals>);

// SAFETY: the program is single threaded; the only concurrent access is a signal handler, exactly as in the C.
unsafe impl Sync for GlobalCell {}

static G: GlobalCell = GlobalCell(UnsafeCell::new(Globals {
    verbosity: 0,
    keep_input_files: false,
    small_mode: false,
    delete_output_on_interrupt: false,
    force_overwrite: false,
    test_fails_exist: false,
    unz_fails_exist: false,
    noisy: true,
    num_file_names: 0,
    num_files_processed: 0,
    block_size_100k: 9,
    exit_value: 0,
    op_mode: 0,
    src_mode: 0,
    longest_file_name: 7,
    in_name: Vec::new(),
    out_name: Vec::new(),
    prog_name: Vec::new(),
    output_handle_just_in_case: std::ptr::null_mut(),
    work_factor: 30,
    // SAFETY: an all-zero `struct stat` is a valid value.
    file_meta_info: unsafe { std::mem::zeroed() },
}));

/// Access to the globals. Callers never hold the returned reference across a call into other code.
#[allow(clippy::mut_from_ref)]
fn g() -> &'static mut Globals {
    // SAFETY: single threaded program, see `GlobalCell`.
    unsafe { &mut *G.0.get() }
}

fn prog() -> Vec<u8> {
    g().prog_name.clone()
}

fn zeroed_stat() -> libc::stat {
    // SAFETY: an all-zero `struct stat` is a valid value.
    unsafe { std::mem::zeroed() }
}

// ---------------------------------------------------------------------------------------------------------------
// C: bzip2.c:226 — An implementation of 64-bit ints.  Sigh.
// ---------------------------------------------------------------------------------------------------------------

// C: bzip2.c:232
type UInt64 = [u8; 8];

// C: bzip2.c:237
fn uint64_from_uint32s(lo32: u32, hi32: u32) -> UInt64 {
    let mut n = [0u8; 8];
    n[7] = ((hi32 >> 24) & 0xFF) as u8;
    n[6] = ((hi32 >> 16) & 0xFF) as u8;
    n[5] = ((hi32 >> 8) & 0xFF) as u8;
    n[4] = (hi32 & 0xFF) as u8;
    n[3] = ((lo32 >> 24) & 0xFF) as u8;
    n[2] = ((lo32 >> 16) & 0xFF) as u8;
    n[1] = ((lo32 >> 8) & 0xFF) as u8;
    n[0] = (lo32 & 0xFF) as u8;
    n
}

// C: bzip2.c:251
fn uint64_to_double(n: &UInt64) -> f64 {
    let mut base = 1.0f64;
    let mut sum = 0.0f64;
    for b in n.iter() {
        sum += base * (*b as f64);
        base *= 256.0;
    }
    sum
}

// C: bzip2.c:265
fn uint64_is_zero(n: &UInt64) -> bool {
    n.iter().all(|&b| b == 0)
}

/// C: bzip2.c:275 — Divide *n by 10, and return the remainder.
fn uint64_qrm10(n: &mut UInt64) -> i32 {
    let mut rem: u32 = 0;
    for i in (0..8).rev() {
        let tmp = rem * 256 + n[i] as u32;
        n[i] = (tmp / 10) as u8;
        rem = tmp % 10;
    }
    rem as i32
}

/// C: bzip2.c:294 — decimal digits of `n`.
fn uint64_to_ascii(n: &UInt64) -> Vec<u8> {
    let mut buf: Vec<u8> = Vec::new();
    let mut n_copy = *n;
    loop {
        let q = uint64_qrm10(&mut n_copy);
        buf.push(q as u8 + b'0');
        if uint64_is_zero(&n_copy) {
            break;
        }
    }
    buf.reverse();
    buf
}

/// The `-v` compression ratio line of `compressStream` (bzip2.c:396), formatted by libc's `snprintf` so the
/// floating point text is the C one.
fn format_ratio_line(
    nbytes_in_lo32: u32,
    nbytes_in_hi32: u32,
    nbytes_out_lo32: u32,
    nbytes_out_hi32: u32,
) -> Vec<u8> {
    let nbytes_in = uint64_from_uint32s(nbytes_in_lo32, nbytes_in_hi32);
    let nbytes_out = uint64_from_uint32s(nbytes_out_lo32, nbytes_out_hi32);
    let nbytes_in_d = uint64_to_double(&nbytes_in);
    let nbytes_out_d = uint64_to_double(&nbytes_out);
    let mut buf_nin = uint64_to_ascii(&nbytes_in);
    let mut buf_nout = uint64_to_ascii(&nbytes_out);
    buf_nin.push(0);
    buf_nout.push(0);
    let fmt = b"%6.3f:1, %6.3f bits/byte, %5.2f%% saved, %s in, %s out.\n\0";
    let mut out = vec![0u8; 512];
    // SAFETY: fmt and both digit strings are NUL terminated, the conversions match the argument types
    // (three doubles, two C strings), and `out` is 512 bytes with the length passed to snprintf.
    let n = unsafe {
        libc::snprintf(
            out.as_mut_ptr() as *mut c_char,
            out.len(),
            fmt.as_ptr() as *const c_char,
            nbytes_in_d / nbytes_out_d,
            (8.0 * nbytes_out_d) / nbytes_in_d,
            100.0 * (1.0 - nbytes_out_d / nbytes_in_d),
            buf_nin.as_ptr() as *const c_char,
            buf_nout.as_ptr() as *const c_char,
        )
    };
    out.truncate(n.max(0) as usize);
    out
}

// ---------------------------------------------------------------------------------------------------------------
// C: bzip2.c:312 — Processing of complete files and streams
// ---------------------------------------------------------------------------------------------------------------

// C: bzip2.c:318
fn myfeof(f: *mut FILE) -> bool {
    CFile(f).feof_peek()
}

fn ferror(f: *mut FILE) -> bool {
    CFile(f).ferror()
}

fn is_stdout(f: *mut FILE) -> bool {
    f == c_stdout()
}

fn is_stdin(f: *mut FILE) -> bool {
    f == c_stdin()
}

fn fileno(f: *mut FILE) -> c_int {
    // SAFETY: f is a valid FILE*.
    unsafe { libc::fileno(f) }
}

fn fclose(f: *mut FILE) -> c_int {
    // SAFETY: f is a valid FILE*, closed exactly once by the callers (as in the C).
    unsafe { libc::fclose(f) }
}

/// Why the body of a stream function left through `goto errhandler` / `goto errhandler_io`.
enum Fail {
    /// `errhandler_io`
    Io,
    /// `errhandler` with this `bzerr`
    Bz(i32),
}

/// C: bzip2.c:329
fn compress_stream(stream: *mut FILE, z_stream: *mut FILE) {
    let mut bzf: Option<BzFile<CFile>> = None;
    let fail = match compress_stream_body(&mut bzf, stream, z_stream) {
        Ok(()) => return,
        Err(f) => f,
    };
    // errhandler:
    match fail {
        Fail::Io => io_error(),
        Fail::Bz(bzerr) => {
            if let Some(b) = bzf.take() {
                let _ = b.write_close64(true);
            }
            match bzerr {
                BZ_CONFIG_ERROR => config_error(),
                BZ_MEM_ERROR => out_of_memory(),
                BZ_IO_ERROR => io_error(),
                _ => panic_("compress:unexpected error"),
            }
        }
    }
}

fn compress_stream_body(
    bzf: &mut Option<BzFile<CFile>>,
    stream: *mut FILE,
    z_stream: *mut FILE,
) -> Result<(), Fail> {
    let mut ibuf = [0u8; 5000];

    if ferror(stream) {
        return Err(Fail::Io);
    }
    if ferror(z_stream) {
        return Err(Fail::Io);
    }

    match BzFile::write_open(
        CFile(z_stream),
        g().block_size_100k,
        g().verbosity,
        g().work_factor,
    ) {
        Ok(b) => *bzf = Some(b),
        Err((bzerr, _)) => return Err(Fail::Bz(bzerr)),
    }
    let mut bzerr = BZ_OK;

    if g().verbosity >= 2 {
        eprint_parts(&[b"\n"]);
    }

    loop {
        if myfeof(stream) {
            break;
        }
        let n_ibuf = CFile(stream).fread(&mut ibuf);
        if ferror(stream) {
            return Err(Fail::Io);
        }
        if n_ibuf > 0 {
            bzerr = bzf.as_mut().expect("open").write(&ibuf[..n_ibuf]);
        }
        if bzerr != BZ_OK {
            return Err(Fail::Bz(bzerr));
        }
    }

    let (bzerr, nbytes_in, nbytes_out, _) = bzf.take().expect("open").write_close64(false);
    if bzerr != BZ_OK {
        return Err(Fail::Bz(bzerr));
    }
    let nbytes_in_lo32 = nbytes_in as u32;
    let nbytes_in_hi32 = (nbytes_in >> 32) as u32;
    let nbytes_out_lo32 = nbytes_out as u32;
    let nbytes_out_hi32 = (nbytes_out >> 32) as u32;

    if ferror(z_stream) {
        return Err(Fail::Io);
    }
    if !CFile(z_stream).fflush() {
        return Err(Fail::Io);
    }
    if !is_stdout(z_stream) {
        let fd = fileno(z_stream);
        if fd < 0 {
            return Err(Fail::Io);
        }
        apply_saved_file_attr_to_output_file(fd);
        let ret = fclose(z_stream);
        g().output_handle_just_in_case = std::ptr::null_mut();
        if ret == EOF {
            return Err(Fail::Io);
        }
    }
    g().output_handle_just_in_case = std::ptr::null_mut();
    if ferror(stream) {
        return Err(Fail::Io);
    }
    let ret = fclose(stream);
    if ret == EOF {
        return Err(Fail::Io);
    }

    if g().verbosity >= 1 {
        if nbytes_in_lo32 == 0 && nbytes_in_hi32 == 0 {
            eprint_parts(&[b" no data compressed.\n"]);
        } else {
            let line = format_ratio_line(
                nbytes_in_lo32,
                nbytes_in_hi32,
                nbytes_out_lo32,
                nbytes_out_hi32,
            );
            eprint_parts(&[&line]);
        }
    }
    Ok(())
}

/// How the main loop of `uncompress_stream` / `test_stream` ended.
enum Loop {
    /// fell out of the loop (`break`), continue at `closeok`
    Done,
    /// `goto trycat`
    TryCat,
    /// `goto errhandler_io`
    Io,
    /// `goto errhandler` with this `bzerr`
    Bz(i32),
}

/// C: bzip2.c:433
fn uncompress_stream(z_stream: *mut FILE, stream: *mut FILE) -> bool {
    let mut bzf: Option<BzFile<CFile>> = None;
    let mut stream_no = 0;

    let outcome = uncompress_stream_loop(&mut bzf, &mut stream_no, z_stream, stream);
    let bzerr = match outcome {
        Loop::Done => return uncompress_closeok(z_stream, stream),
        Loop::Io => io_error(),
        Loop::TryCat => {
            if g().force_overwrite {
                // C: bzip2.c:505
                // SAFETY: z_stream is a valid FILE*.
                unsafe { libc::rewind(z_stream) };
                let mut obuf = [0u8; 5000];
                loop {
                    if myfeof(z_stream) {
                        break;
                    }
                    let nread = CFile(z_stream).fread(&mut obuf);
                    if ferror(z_stream) {
                        io_error();
                    }
                    if nread > 0 {
                        CFile(stream).fwrite(&obuf[..nread]);
                    }
                    if ferror(stream) {
                        io_error();
                    }
                }
                return uncompress_closeok(z_stream, stream);
            }
            BZ_DATA_ERROR_MAGIC
        }
        Loop::Bz(e) => e,
    };

    // errhandler:
    if let Some(b) = bzf.take() {
        let _ = b.read_close();
    }
    match bzerr {
        BZ_CONFIG_ERROR => config_error(),
        BZ_IO_ERROR => io_error(),
        BZ_DATA_ERROR => crc_error(),
        BZ_MEM_ERROR => out_of_memory(),
        BZ_UNEXPECTED_EOF => compressed_stream_eof(),
        BZ_DATA_ERROR_MAGIC => {
            if !is_stdin(z_stream) {
                fclose(z_stream);
            }
            if !is_stdout(stream) {
                fclose(stream);
            }
            if stream_no == 1 {
                false
            } else {
                if g().noisy {
                    eprint_parts(&[
                        b"\n",
                        &prog(),
                        b": ",
                        &g().in_name.clone(),
                        b": trailing garbage after EOF ignored\n",
                    ]);
                }
                true
            }
        }
        _ => panic_("decompress:unexpected error"),
    }
}

fn uncompress_stream_loop(
    bzf: &mut Option<BzFile<CFile>>,
    stream_no: &mut i32,
    z_stream: *mut FILE,
    stream: *mut FILE,
) -> Loop {
    let mut obuf = [0u8; 5000];
    let mut unused = [0u8; BZ_MAX_UNUSED];
    let mut n_unused: usize = 0;

    if ferror(stream) {
        return Loop::Io;
    }
    if ferror(z_stream) {
        return Loop::Io;
    }

    loop {
        match BzFile::read_open(
            CFile(z_stream),
            g().verbosity,
            g().small_mode as i32,
            Some(&unused[..n_unused]),
        ) {
            Ok(b) => *bzf = Some(b),
            Err((bzerr, _)) => return Loop::Bz(bzerr),
        }
        *stream_no += 1;

        let mut bzerr = BZ_OK;
        while bzerr == BZ_OK {
            let (e, nread) = bzf.as_mut().expect("open").read(&mut obuf);
            bzerr = e;
            if bzerr == BZ_DATA_ERROR_MAGIC {
                return Loop::TryCat;
            }
            if (bzerr == BZ_OK || bzerr == BZ_STREAM_END) && nread > 0 {
                CFile(stream).fwrite(&obuf[..nread as usize]);
            }
            if ferror(stream) {
                return Loop::Io;
            }
        }
        if bzerr != BZ_STREAM_END {
            return Loop::Bz(bzerr);
        }

        {
            let (e, un) = bzf.as_mut().expect("open").read_get_unused();
            if e != BZ_OK {
                panic_("decompress:bzReadGetUnused");
            }
            n_unused = un.len();
            unused[..n_unused].copy_from_slice(un);
        }

        let (e, _) = bzf.take().expect("open").read_close();
        if e != BZ_OK {
            panic_("decompress:bzReadGetUnused");
        }

        if n_unused == 0 && myfeof(z_stream) {
            break;
        }
    }
    Loop::Done
}

/// C: bzip2.c:482 (`closeok:`)
fn uncompress_closeok(z_stream: *mut FILE, stream: *mut FILE) -> bool {
    if ferror(z_stream) {
        io_error();
    }
    if !is_stdout(stream) {
        let fd = fileno(stream);
        if fd < 0 {
            io_error();
        }
        apply_saved_file_attr_to_output_file(fd);
    }
    let ret = fclose(z_stream);
    if ret == EOF {
        io_error();
    }

    if ferror(stream) {
        io_error();
    }
    if !CFile(stream).fflush() {
        io_error();
    }
    if !is_stdout(stream) {
        let ret = fclose(stream);
        g().output_handle_just_in_case = std::ptr::null_mut();
        if ret == EOF {
            io_error();
        }
    }
    g().output_handle_just_in_case = std::ptr::null_mut();
    if g().verbosity >= 2 {
        eprint_parts(&[b"\n    "]);
    }
    true
}

/// C: bzip2.c:554
fn test_stream(z_stream: *mut FILE) -> bool {
    let mut bzf: Option<BzFile<CFile>> = None;
    let mut stream_no = 0;

    let bzerr = match test_stream_loop(&mut bzf, &mut stream_no, z_stream) {
        Loop::Done => {
            if ferror(z_stream) {
                io_error();
            }
            let ret = fclose(z_stream);
            if ret == EOF {
                io_error();
            }
            if g().verbosity >= 2 {
                eprint_parts(&[b"\n    "]);
            }
            return true;
        }
        Loop::Io | Loop::TryCat => io_error(),
        Loop::Bz(e) => e,
    };

    // errhandler:
    if let Some(b) = bzf.take() {
        let _ = b.read_close();
    }
    if g().verbosity == 0 {
        eprint_parts(&[&prog(), b": ", &g().in_name.clone(), b": "]);
    }
    match bzerr {
        BZ_CONFIG_ERROR => config_error(),
        BZ_IO_ERROR => io_error(),
        BZ_DATA_ERROR => {
            eprint_parts(&[b"data integrity (CRC) error in data\n"]);
            false
        }
        BZ_MEM_ERROR => out_of_memory(),
        BZ_UNEXPECTED_EOF => {
            eprint_parts(&[b"file ends unexpectedly\n"]);
            false
        }
        BZ_DATA_ERROR_MAGIC => {
            if !is_stdin(z_stream) {
                fclose(z_stream);
            }
            if stream_no == 1 {
                eprint_parts(&[b"bad magic number (file not created by bzip2)\n"]);
                false
            } else {
                if g().noisy {
                    eprint_parts(&[b"trailing garbage after EOF ignored\n"]);
                }
                true
            }
        }
        _ => panic_("test:unexpected error"),
    }
}

fn test_stream_loop(
    bzf: &mut Option<BzFile<CFile>>,
    stream_no: &mut i32,
    z_stream: *mut FILE,
) -> Loop {
    let mut obuf = [0u8; 5000];
    let mut unused = [0u8; BZ_MAX_UNUSED];
    let mut n_unused: usize = 0;

    if ferror(z_stream) {
        return Loop::Io;
    }

    loop {
        match BzFile::read_open(
            CFile(z_stream),
            g().verbosity,
            g().small_mode as i32,
            Some(&unused[..n_unused]),
        ) {
            Ok(b) => *bzf = Some(b),
            Err((bzerr, _)) => return Loop::Bz(bzerr),
        }
        *stream_no += 1;

        let mut bzerr = BZ_OK;
        while bzerr == BZ_OK {
            let (e, _) = bzf.as_mut().expect("open").read(&mut obuf);
            bzerr = e;
            if bzerr == BZ_DATA_ERROR_MAGIC {
                return Loop::Bz(bzerr);
            }
        }
        if bzerr != BZ_STREAM_END {
            return Loop::Bz(bzerr);
        }

        {
            let (e, un) = bzf.as_mut().expect("open").read_get_unused();
            if e != BZ_OK {
                panic_("test:bzReadGetUnused");
            }
            n_unused = un.len();
            unused[..n_unused].copy_from_slice(un);
        }

        let (e, _) = bzf.take().expect("open").read_close();
        if e != BZ_OK {
            panic_("test:bzReadGetUnused");
        }
        if n_unused == 0 && myfeof(z_stream) {
            break;
        }
    }
    Loop::Done
}

// ---------------------------------------------------------------------------------------------------------------
// C: bzip2.c:645 — Error [non-] handling grunge
// ---------------------------------------------------------------------------------------------------------------

/// C: bzip2.c:651
fn set_exit(v: i32) {
    if v > g().exit_value {
        g().exit_value = v;
    }
}

/// C: bzip2.c:659
fn cadvise() {
    if g().noisy {
        eprint_parts(&[
            b"\nIt is possible that the compressed file(s) have become corrupted.\n\
You can use the -tvv option to test integrity of such files.\n\n\
You can use the `bzip2recover' program to attempt to recover\n\
data from undamaged sections of corrupted files.\n\n",
        ]);
    }
}

/// C: bzip2.c:674
fn show_file_names() {
    if g().noisy {
        eprint_parts(&[
            b"\tInput file = ",
            &g().in_name.clone(),
            b", output file = ",
            &g().out_name.clone(),
            b"\n",
        ]);
    }
}

/// C: bzip2.c:687
fn clean_up_and_fail(ec: i32) -> ! {
    if g().src_mode == SM_F2F && g().op_mode != OM_TEST && g().delete_output_on_interrupt {
        // Check whether input file still exists.  Delete output file only if input exists to avoid loss of data.
        let mut stat_buf = zeroed_stat();
        let in_c = cstr(&g().in_name);
        // SAFETY: in_c is a valid C string, stat_buf a valid out parameter.
        let ret_val = unsafe { libc::stat(in_c.as_ptr(), &mut stat_buf) };
        if ret_val == 0 {
            if g().noisy {
                eprint_parts(&[
                    &prog(),
                    b": Deleting output file ",
                    &g().out_name.clone(),
                    b", if it exists.\n",
                ]);
            }
            if !g().output_handle_just_in_case.is_null() {
                fclose(g().output_handle_just_in_case);
            }
            let out_c = cstr(&g().out_name);
            // SAFETY: valid C string.
            let ret_val = unsafe { libc::remove(out_c.as_ptr()) };
            if ret_val != 0 {
                eprint_parts(&[
                    &prog(),
                    b": WARNING: deletion of output file (apparently) failed.\n",
                ]);
            }
        } else {
            let p = prog();
            eprint_parts(&[&p, b": WARNING: deletion of output file suppressed\n"]);
            eprint_parts(&[
                &p,
                b":    since input file no longer exists.  Output file\n",
            ]);
            eprint_parts(&[
                &p,
                b":    `",
                &g().out_name.clone(),
                b"' may be incomplete.\n",
            ]);
            eprint_parts(&[
                &p,
                b":    I suggest doing an integrity test (bzip2 -tv) of it.\n",
            ]);
        }
    }

    if g().noisy && g().num_file_names > 0 && g().num_files_processed < g().num_file_names {
        let p = prog();
        eprint_parts(&[
            &p,
            b": WARNING: some files have not been processed:\n",
            &p,
            b":    ",
            g().num_file_names.to_string().as_bytes(),
            b" specified on command line, ",
            (g().num_file_names - g().num_files_processed)
                .to_string()
                .as_bytes(),
            b" not processed yet.\n\n",
        ]);
    }
    set_exit(ec);
    exit(g().exit_value)
}

/// C: bzip2.c:746
fn panic_(s: &str) -> ! {
    eprint_parts(&[
        b"\n",
        &prog(),
        b": PANIC -- internal consistency error:\n\t",
        s.as_bytes(),
        b"\n\tThis is a BUG.  Please report it to:\n\tbzip2-devel@sourceware.org\n",
    ]);
    show_file_names();
    clean_up_and_fail(3)
}

/// C: bzip2.c:761
fn crc_error() -> ! {
    eprint_parts(&[
        b"\n",
        &prog(),
        b": Data integrity error when decompressing.\n",
    ]);
    show_file_names();
    cadvise();
    clean_up_and_fail(2)
}

/// C: bzip2.c:774
fn compressed_stream_eof() -> ! {
    if g().noisy {
        let e = errno();
        eprint_parts(&[
            b"\n",
            &prog(),
            b": Compressed file ends unexpectedly;\n\tperhaps it is corrupted?  *Possible* reason follows.\n",
        ]);
        perror(&prog(), Some(e));
        show_file_names();
        cadvise();
    }
    clean_up_and_fail(2)
}

/// C: bzip2.c:791
fn io_error() -> ! {
    let e = errno();
    eprint_parts(&[
        b"\n",
        &prog(),
        b": I/O or other error, bailing out.  Possible reason follows.\n",
    ]);
    perror(&prog(), Some(e));
    show_file_names();
    clean_up_and_fail(1)
}

/// C: bzip2.c:805
extern "C" fn my_signal_catcher(_n: c_int) {
    eprint_parts(&[
        b"\n",
        &prog(),
        b": Control-C or similar caught, quitting.\n",
    ]);
    clean_up_and_fail(1)
}

/// C: bzip2.c:816
extern "C" fn my_sigsegv_or_sigbus_catcher(_n: c_int) {
    let p = prog();
    if g().op_mode == OM_Z {
        eprint_parts(&[
            b"\n",
            &p,
            concat!(
                ": Caught a SIGSEGV or SIGBUS whilst compressing.\n",
                "\n",
                "   Possible causes are (most likely first):\n",
                "   (1) This computer has unreliable memory or cache hardware\n",
                "       (a surprisingly common problem; try a different machine.)\n",
                "   (2) A bug in the compiler used to create this executable\n",
                "       (unlikely, if you didn't compile bzip2 yourself.)\n",
                "   (3) A real bug in bzip2 -- I hope this should never be the case.\n",
                "   The user's manual, Section 4.3, has more info on (1) and (2).\n",
                "   \n",
                "   If you suspect this is a bug in bzip2, or are unsure about (1)\n",
                "   or (2), feel free to report it to: bzip2-devel@sourceware.org.\n",
                "   Section 4.3 of the user's manual describes the info a useful\n",
                "   bug report should have.  If the manual is available on your\n",
                "   system, please try and read it before mailing me.  If you don't\n",
                "   have the manual or can't be bothered to read it, mail me anyway.\n",
                "\n"
            )
            .as_bytes(),
        ]);
    } else {
        eprint_parts(&[
            b"\n",
            &p,
            concat!(
                ": Caught a SIGSEGV or SIGBUS whilst decompressing.\n",
                "\n",
                "   Possible causes are (most likely first):\n",
                "   (1) The compressed data is corrupted, and bzip2's usual checks\n",
                "       failed to detect this.  Try bzip2 -tvv my_file.bz2.\n",
                "   (2) This computer has unreliable memory or cache hardware\n",
                "       (a surprisingly common problem; try a different machine.)\n",
                "   (3) A bug in the compiler used to create this executable\n",
                "       (unlikely, if you didn't compile bzip2 yourself.)\n",
                "   (4) A real bug in bzip2 -- I hope this should never be the case.\n",
                "   The user's manual, Section 4.3, has more info on (2) and (3).\n",
                "   \n",
                "   If you suspect this is a bug in bzip2, or are unsure about (2)\n",
                "   or (3), feel free to report it to: bzip2-devel@sourceware.org.\n",
                "   Section 4.3 of the user's manual describes the info a useful\n",
                "   bug report should have.  If the manual is available on your\n",
                "   system, please try and read it before mailing me.  If you don't\n",
                "   have the manual or can't be bothered to read it, mail me anyway.\n",
                "\n"
            )
            .as_bytes(),
        ]);
    }

    show_file_names();
    if g().op_mode == OM_Z {
        clean_up_and_fail(3)
    } else {
        cadvise();
        clean_up_and_fail(2)
    }
}

/// C: bzip2.c:872
fn out_of_memory() -> ! {
    eprint_parts(&[b"\n", &prog(), b": couldn't allocate enough memory\n"]);
    show_file_names();
    clean_up_and_fail(1)
}

/// C: bzip2.c:884
fn config_error() -> ! {
    eprint_parts(
        &[b"bzip2: I'm not configured correctly for this platform!\n\
\tI require Int32, Int16 and Char to have sizes\n\
\tof 4, 2 and 1 bytes to run properly, and they don't.\n\
\tProbably you can fix this by defining them correctly,\n\
\tand recompiling.  Bye!\n"],
    );
    set_exit(3);
    exit(g().exit_value)
}

// ---------------------------------------------------------------------------------------------------------------
// C: bzip2.c:897 — The main driver machinery
// ---------------------------------------------------------------------------------------------------------------

/// C: bzip2.c:908
fn pad(s: &[u8]) {
    let longest = g().longest_file_name;
    if s.len() as i32 >= longest {
        return;
    }
    let spaces = vec![b' '; (longest - s.len() as i32) as usize];
    eprint_parts(&[&spaces]);
}

/// C: bzip2.c:919 — returns the copy; the C copies into one of the fixed `FILE_NAME_LEN` buffers.
fn copy_file_name(from: &[u8]) -> Vec<u8> {
    let from = &from[..from.iter().position(|&c| c == 0).unwrap_or(from.len())];
    if from.len() > FILE_NAME_LEN - 10 {
        eprint_parts(&[
            b"bzip2: file name\n`",
            from,
            b"'\nis suspiciously (more than ",
            (FILE_NAME_LEN - 10).to_string().as_bytes(),
            b" chars) long.\nTry using a reasonable file name instead.  Sorry! :-)\n",
        ]);
        set_exit(1);
        exit(g().exit_value);
    }
    from.to_vec()
}

/// C: bzip2.c:940
fn file_exists(name: &[u8]) -> bool {
    let tmp = fopen(name, "rb");
    let exists = !tmp.is_null();
    if !tmp.is_null() {
        fclose(tmp);
    }
    exists
}

/// C: bzip2.c:960 — Open an output file safely with O_EXCL and good permissions.
fn fopen_output_safely(name: &[u8], mode: &str) -> *mut FILE {
    let n = cstr(name);
    // SAFETY: n is a valid C string; the mode argument is the (promoted) mode_t the variadic open() expects.
    let fh = unsafe {
        libc::open(
            n.as_ptr(),
            libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL,
            (libc::S_IWUSR | libc::S_IRUSR) as libc::c_uint,
        )
    };
    if fh == -1 {
        return std::ptr::null_mut();
    }
    let m = cstr(mode.as_bytes());
    // SAFETY: fh is an open descriptor, m a valid C string.
    let fp = unsafe { libc::fdopen(fh, m.as_ptr()) };
    if fp.is_null() {
        // SAFETY: fh is an open descriptor we own.
        unsafe { libc::close(fh) };
    }
    fp
}

/// C: bzip2.c:981 — if in doubt, return True
fn not_a_standard_file(name: &[u8]) -> bool {
    let mut stat_buf = zeroed_stat();
    let n = cstr(name);
    // SAFETY: valid C string and out parameter.
    let i = unsafe { libc::lstat(n.as_ptr(), &mut stat_buf) };
    if i != 0 {
        return true;
    }
    if stat_buf.st_mode & libc::S_IFMT == libc::S_IFREG {
        return false;
    }
    true
}

/// C: bzip2.c:998 — rac 11/21/98 see if file has hard links to it
fn count_hard_links(name: &[u8]) -> i32 {
    let mut stat_buf = zeroed_stat();
    let n = cstr(name);
    // SAFETY: valid C string and out parameter.
    let i = unsafe { libc::lstat(n.as_ptr(), &mut stat_buf) };
    if i != 0 {
        return 0;
    }
    (stat_buf.st_nlink as u64).wrapping_sub(1) as i32
}

/// C: bzip2.c:1038
fn save_input_file_meta_info(src_name: &[u8]) {
    let n = cstr(src_name);
    // Note use of stat here, not lstat.
    // SAFETY: valid C string and out parameter.
    let ret_val = unsafe { libc::stat(n.as_ptr(), &mut g().file_meta_info) };
    if ret_val != 0 {
        io_error();
    }
}

/// C: bzip2.c:1050
fn apply_saved_time_info_to_output_file(dst_name: &[u8]) {
    let u_tim_buf = libc::utimbuf {
        actime: g().file_meta_info.st_atime,
        modtime: g().file_meta_info.st_mtime,
    };
    let n = cstr(dst_name);
    // SAFETY: valid C string and utimbuf.
    let ret_val = unsafe { libc::utime(n.as_ptr(), &u_tim_buf) };
    if ret_val != 0 {
        io_error();
    }
}

/// C: bzip2.c:1065
fn apply_saved_file_attr_to_output_file(fd: c_int) {
    // SAFETY: fd is an open descriptor.
    let ret_val = unsafe { libc::fchmod(fd, g().file_meta_info.st_mode) };
    if ret_val != 0 {
        io_error();
    }
    // chown() will in many cases return with EPERM, which can be safely ignored.
    // SAFETY: fd is an open descriptor.
    let _ = unsafe { libc::fchown(fd, g().file_meta_info.st_uid, g().file_meta_info.st_gid) };
}

/// C: bzip2.c:1083
fn contains_dubious_chars(_name: &[u8]) -> bool {
    // On unix, files can contain any characters and the file expansion is performed by the shell.
    false
}

// C: bzip2.c:1102
const BZ_N_SUFFIX_PAIRS: usize = 4;

// C: bzip2.c:1104
const Z_SUFFIX: [&[u8]; BZ_N_SUFFIX_PAIRS] = [b".bz2", b".bz", b".tbz2", b".tbz"];
const UNZ_SUFFIX: [&[u8]; BZ_N_SUFFIX_PAIRS] = [b"", b"", b".tar", b".tar"];

/// C: bzip2.c:1110
fn has_suffix(s: &[u8], suffix: &[u8]) -> bool {
    let ns = s.len();
    let nx = suffix.len();
    if ns < nx {
        return false;
    }
    s[ns - nx..] == *suffix
}

/// C: bzip2.c:1120
fn map_suffix(name: &mut Vec<u8>, old_suffix: &[u8], new_suffix: &[u8]) -> bool {
    if !has_suffix(name, old_suffix) {
        return false;
    }
    let n = name.len() - old_suffix.len();
    name.truncate(n);
    name.extend_from_slice(new_suffix);
    true
}

/// `fprintf ( stderr, "I won't ... a terminal.\n" ); "For help, type ..."` pair shared by the terminal checks.
fn terminal_refusal(what: &[u8]) {
    let p = prog();
    eprint_parts(&[&p, b": I won't ", what, b" a terminal.\n"]);
    eprint_parts(&[&p, b": For help, type: `", &p, b" --help'.\n"]);
}

fn isatty(fd: c_int) -> bool {
    // SAFETY: plain isatty(3).
    unsafe { libc::isatty(fd) != 0 }
}

/// C: bzip2.c:1133
fn compress(name: Option<&[u8]>) {
    g().delete_output_on_interrupt = false;

    if name.is_none() && g().src_mode != SM_I2O {
        panic_("compress: bad modes\n");
    }

    match g().src_mode {
        SM_I2O => {
            g().in_name = copy_file_name(b"(stdin)");
            g().out_name = copy_file_name(b"(stdout)");
        }
        SM_F2F => {
            let name = name.expect("name");
            g().in_name = copy_file_name(name);
            g().out_name = copy_file_name(name);
            g().out_name.extend_from_slice(b".bz2");
        }
        SM_F2O => {
            g().in_name = copy_file_name(name.expect("name"));
            g().out_name = copy_file_name(b"(stdout)");
        }
        _ => {}
    }

    let p = prog();
    let src_mode = g().src_mode;
    let in_name = g().in_name.clone();
    if src_mode != SM_I2O && contains_dubious_chars(&in_name) {
        if g().noisy {
            eprint_parts(&[&p, b": There are no files matching `", &in_name, b"'.\n"]);
        }
        set_exit(1);
        return;
    }
    if src_mode != SM_I2O && !file_exists(&in_name) {
        eprint_parts(&[
            &p,
            b": Can't open input file ",
            &in_name,
            b": ",
            &strerror_errno(),
            b".\n",
        ]);
        set_exit(1);
        return;
    }
    for z in Z_SUFFIX.iter() {
        if has_suffix(&in_name, z) {
            if g().noisy {
                eprint_parts(&[
                    &p,
                    b": Input file ",
                    &in_name,
                    b" already has ",
                    z,
                    b" suffix.\n",
                ]);
            }
            set_exit(1);
            return;
        }
    }
    if src_mode == SM_F2F || src_mode == SM_F2O {
        let mut stat_buf = zeroed_stat();
        let n = cstr(&in_name);
        // SAFETY: valid C string and out parameter.
        unsafe { libc::stat(n.as_ptr(), &mut stat_buf) };
        if stat_buf.st_mode & libc::S_IFMT == libc::S_IFDIR {
            eprint_parts(&[&p, b": Input file ", &in_name, b" is a directory.\n"]);
            set_exit(1);
            return;
        }
    }
    if src_mode == SM_F2F && !g().force_overwrite && not_a_standard_file(&in_name) {
        if g().noisy {
            eprint_parts(&[&p, b": Input file ", &in_name, b" is not a normal file.\n"]);
        }
        set_exit(1);
        return;
    }
    let out_name = g().out_name.clone();
    if src_mode == SM_F2F && file_exists(&out_name) {
        if g().force_overwrite {
            let n = cstr(&out_name);
            // SAFETY: valid C string.
            unsafe { libc::remove(n.as_ptr()) };
        } else {
            eprint_parts(&[&p, b": Output file ", &out_name, b" already exists.\n"]);
            set_exit(1);
            return;
        }
    }
    if src_mode == SM_F2F && !g().force_overwrite {
        let n = count_hard_links(&in_name);
        if n > 0 {
            eprint_parts(&[
                &p,
                b": Input file ",
                &in_name,
                b" has ",
                n.to_string().as_bytes(),
                b" other link",
                if n > 1 { b"s" } else { b"" },
                b".\n",
            ]);
            set_exit(1);
            return;
        }
    }

    if src_mode == SM_F2F {
        // Save the file's meta-info before we open it.  Doing it later means we mess up the access times.
        save_input_file_meta_info(&in_name);
    }

    let in_str: *mut FILE;
    let out_str: *mut FILE;
    match src_mode {
        SM_I2O => {
            in_str = c_stdin();
            out_str = c_stdout();
            if isatty(fileno(c_stdout())) {
                terminal_refusal(b"write compressed data to");
                set_exit(1);
                return;
            }
        }

        SM_F2O => {
            in_str = fopen(&in_name, "rb");
            out_str = c_stdout();
            if isatty(fileno(c_stdout())) {
                terminal_refusal(b"write compressed data to");
                if !in_str.is_null() {
                    fclose(in_str);
                }
                set_exit(1);
                return;
            }
            if in_str.is_null() {
                eprint_parts(&[
                    &p,
                    b": Can't open input file ",
                    &in_name,
                    b": ",
                    &strerror_errno(),
                    b".\n",
                ]);
                set_exit(1);
                return;
            }
        }

        SM_F2F => {
            in_str = fopen(&in_name, "rb");
            out_str = fopen_output_safely(&out_name, "wb");
            if out_str.is_null() {
                eprint_parts(&[
                    &p,
                    b": Can't create output file ",
                    &out_name,
                    b": ",
                    &strerror_errno(),
                    b".\n",
                ]);
                if !in_str.is_null() {
                    fclose(in_str);
                }
                set_exit(1);
                return;
            }
            if in_str.is_null() {
                eprint_parts(&[
                    &p,
                    b": Can't open input file ",
                    &in_name,
                    b": ",
                    &strerror_errno(),
                    b".\n",
                ]);
                if !out_str.is_null() {
                    fclose(out_str);
                }
                set_exit(1);
                return;
            }
        }

        _ => panic_("compress: bad srcMode"),
    }

    if g().verbosity >= 1 {
        eprint_parts(&[b"  ", &in_name, b": "]);
        pad(&in_name);
        stderr_flush();
    }

    // Now the input and output handles are sane.  Do the Biz.
    g().output_handle_just_in_case = out_str;
    g().delete_output_on_interrupt = true;
    compress_stream(in_str, out_str);
    g().output_handle_just_in_case = std::ptr::null_mut();

    // If there was an I/O error, we won't get here.
    if src_mode == SM_F2F {
        apply_saved_time_info_to_output_file(&out_name);
        g().delete_output_on_interrupt = false;
        if !g().keep_input_files {
            let n = cstr(&in_name);
            // SAFETY: valid C string.
            let ret_val = unsafe { libc::remove(n.as_ptr()) };
            if ret_val != 0 {
                io_error();
            }
        }
    }

    g().delete_output_on_interrupt = false;
}

/// C: bzip2.c:1314
fn uncompress(name: Option<&[u8]>) {
    g().delete_output_on_interrupt = false;

    if name.is_none() && g().src_mode != SM_I2O {
        panic_("uncompress: bad modes\n");
    }

    let mut cant_guess = false;
    match g().src_mode {
        SM_I2O => {
            g().in_name = copy_file_name(b"(stdin)");
            g().out_name = copy_file_name(b"(stdout)");
        }
        SM_F2F => {
            let name = name.expect("name");
            g().in_name = copy_file_name(name);
            let mut out = copy_file_name(name);
            let mut guessed = false;
            for i in 0..BZ_N_SUFFIX_PAIRS {
                if map_suffix(&mut out, Z_SUFFIX[i], UNZ_SUFFIX[i]) {
                    guessed = true;
                    break;
                }
            }
            if !guessed {
                cant_guess = true;
                out.extend_from_slice(b".out");
            }
            g().out_name = out;
        }
        SM_F2O => {
            g().in_name = copy_file_name(name.expect("name"));
            g().out_name = copy_file_name(b"(stdout)");
        }
        _ => {}
    }

    // zzz:
    let p = prog();
    let src_mode = g().src_mode;
    let in_name = g().in_name.clone();
    let out_name = g().out_name.clone();
    if src_mode != SM_I2O && contains_dubious_chars(&in_name) {
        if g().noisy {
            eprint_parts(&[&p, b": There are no files matching `", &in_name, b"'.\n"]);
        }
        set_exit(1);
        return;
    }
    if src_mode != SM_I2O && !file_exists(&in_name) {
        eprint_parts(&[
            &p,
            b": Can't open input file ",
            &in_name,
            b": ",
            &strerror_errno(),
            b".\n",
        ]);
        set_exit(1);
        return;
    }
    if src_mode == SM_F2F || src_mode == SM_F2O {
        let mut stat_buf = zeroed_stat();
        let n = cstr(&in_name);
        // SAFETY: valid C string and out parameter.
        unsafe { libc::stat(n.as_ptr(), &mut stat_buf) };
        if stat_buf.st_mode & libc::S_IFMT == libc::S_IFDIR {
            eprint_parts(&[&p, b": Input file ", &in_name, b" is a directory.\n"]);
            set_exit(1);
            return;
        }
    }
    if src_mode == SM_F2F && !g().force_overwrite && not_a_standard_file(&in_name) {
        if g().noisy {
            eprint_parts(&[&p, b": Input file ", &in_name, b" is not a normal file.\n"]);
        }
        set_exit(1);
        return;
    }
    // just a warning, no return
    if cant_guess && g().noisy {
        eprint_parts(&[
            &p,
            b": Can't guess original name for ",
            &in_name,
            b" -- using ",
            &out_name,
            b"\n",
        ]);
    }
    if src_mode == SM_F2F && file_exists(&out_name) {
        if g().force_overwrite {
            let n = cstr(&out_name);
            // SAFETY: valid C string.
            unsafe { libc::remove(n.as_ptr()) };
        } else {
            eprint_parts(&[&p, b": Output file ", &out_name, b" already exists.\n"]);
            set_exit(1);
            return;
        }
    }
    if src_mode == SM_F2F && !g().force_overwrite {
        let n = count_hard_links(&in_name);
        if n > 0 {
            eprint_parts(&[
                &p,
                b": Input file ",
                &in_name,
                b" has ",
                n.to_string().as_bytes(),
                b" other link",
                if n > 1 { b"s" } else { b"" },
                b".\n",
            ]);
            set_exit(1);
            return;
        }
    }

    if src_mode == SM_F2F {
        // Save the file's meta-info before we open it.  Doing it later means we mess up the access times.
        save_input_file_meta_info(&in_name);
    }

    let in_str: *mut FILE;
    let out_str: *mut FILE;
    match src_mode {
        SM_I2O => {
            in_str = c_stdin();
            out_str = c_stdout();
            if isatty(fileno(c_stdin())) {
                terminal_refusal(b"read compressed data from");
                set_exit(1);
                return;
            }
        }

        SM_F2O => {
            in_str = fopen(&in_name, "rb");
            out_str = c_stdout();
            if in_str.is_null() {
                eprint_parts(&[
                    &p,
                    b": Can't open input file ",
                    &in_name,
                    b":",
                    &strerror_errno(),
                    b".\n",
                ]);
                set_exit(1);
                return;
            }
        }

        SM_F2F => {
            in_str = fopen(&in_name, "rb");
            out_str = fopen_output_safely(&out_name, "wb");
            if out_str.is_null() {
                eprint_parts(&[
                    &p,
                    b": Can't create output file ",
                    &out_name,
                    b": ",
                    &strerror_errno(),
                    b".\n",
                ]);
                if !in_str.is_null() {
                    fclose(in_str);
                }
                set_exit(1);
                return;
            }
            if in_str.is_null() {
                eprint_parts(&[
                    &p,
                    b": Can't open input file ",
                    &in_name,
                    b": ",
                    &strerror_errno(),
                    b".\n",
                ]);
                if !out_str.is_null() {
                    fclose(out_str);
                }
                set_exit(1);
                return;
            }
        }

        _ => panic_("uncompress: bad srcMode"),
    }

    if g().verbosity >= 1 {
        eprint_parts(&[b"  ", &in_name, b": "]);
        pad(&in_name);
        stderr_flush();
    }

    // Now the input and output handles are sane.  Do the Biz.
    g().output_handle_just_in_case = out_str;
    g().delete_output_on_interrupt = true;
    let magic_number_ok = uncompress_stream(in_str, out_str);
    g().output_handle_just_in_case = std::ptr::null_mut();

    // If there was an I/O error, we won't get here.
    if magic_number_ok {
        if src_mode == SM_F2F {
            apply_saved_time_info_to_output_file(&out_name);
            g().delete_output_on_interrupt = false;
            if !g().keep_input_files {
                let n = cstr(&in_name);
                // SAFETY: valid C string.
                let ret_val = unsafe { libc::remove(n.as_ptr()) };
                if ret_val != 0 {
                    io_error();
                }
            }
        }
    } else {
        g().unz_fails_exist = true;
        g().delete_output_on_interrupt = false;
        if src_mode == SM_F2F {
            let n = cstr(&out_name);
            // SAFETY: valid C string.
            let ret_val = unsafe { libc::remove(n.as_ptr()) };
            if ret_val != 0 {
                io_error();
            }
        }
    }
    g().delete_output_on_interrupt = false;

    if magic_number_ok {
        if g().verbosity >= 1 {
            eprint_parts(&[b"done\n"]);
        }
    } else {
        set_exit(2);
        if g().verbosity >= 1 {
            eprint_parts(&[b"not a bzip2 file.\n"]);
        } else {
            eprint_parts(&[&p, b": ", &in_name, b" is not a bzip2 file.\n"]);
        }
    }
}

/// C: bzip2.c:1512
fn testf(name: Option<&[u8]>) {
    g().delete_output_on_interrupt = false;

    if name.is_none() && g().src_mode != SM_I2O {
        panic_("testf: bad modes\n");
    }

    g().out_name = copy_file_name(b"(none)");
    match g().src_mode {
        SM_I2O => g().in_name = copy_file_name(b"(stdin)"),
        SM_F2F | SM_F2O => g().in_name = copy_file_name(name.expect("name")),
        _ => {}
    }

    let p = prog();
    let src_mode = g().src_mode;
    let in_name = g().in_name.clone();
    if src_mode != SM_I2O && contains_dubious_chars(&in_name) {
        if g().noisy {
            eprint_parts(&[&p, b": There are no files matching `", &in_name, b"'.\n"]);
        }
        set_exit(1);
        return;
    }
    if src_mode != SM_I2O && !file_exists(&in_name) {
        eprint_parts(&[
            &p,
            b": Can't open input ",
            &in_name,
            b": ",
            &strerror_errno(),
            b".\n",
        ]);
        set_exit(1);
        return;
    }
    if src_mode != SM_I2O {
        let mut stat_buf = zeroed_stat();
        let n = cstr(&in_name);
        // SAFETY: valid C string and out parameter.
        unsafe { libc::stat(n.as_ptr(), &mut stat_buf) };
        if stat_buf.st_mode & libc::S_IFMT == libc::S_IFDIR {
            eprint_parts(&[&p, b": Input file ", &in_name, b" is a directory.\n"]);
            set_exit(1);
            return;
        }
    }

    let in_str: *mut FILE;
    match src_mode {
        SM_I2O => {
            if isatty(fileno(c_stdin())) {
                terminal_refusal(b"read compressed data from");
                set_exit(1);
                return;
            }
            in_str = c_stdin();
        }

        SM_F2O | SM_F2F => {
            in_str = fopen(&in_name, "rb");
            if in_str.is_null() {
                eprint_parts(&[
                    &p,
                    b": Can't open input file ",
                    &in_name,
                    b":",
                    &strerror_errno(),
                    b".\n",
                ]);
                set_exit(1);
                return;
            }
        }

        _ => panic_("testf: bad srcMode"),
    }

    if g().verbosity >= 1 {
        eprint_parts(&[b"  ", &in_name, b": "]);
        pad(&in_name);
        stderr_flush();
    }

    // Now the input handle is sane.  Do the Biz.
    g().output_handle_just_in_case = std::ptr::null_mut();
    let all_ok = test_stream(in_str);

    if all_ok && g().verbosity >= 1 {
        eprint_parts(&[b"ok\n"]);
    }
    if !all_ok {
        g().test_fails_exist = true;
    }
}

/// C: bzip2.c:1601
fn license() {
    eprint_parts(&[
        b"bzip2, a block-sorting file compressor.  Version ",
        bzip2::lib_version().as_bytes(),
        concat!(
            ".\n",
            "   \n",
            "   Copyright (C) 1996-2019 by Julian Seward.\n",
            "   \n",
            "   This program is free software; you can redistribute it and/or modify\n",
            "   it under the terms set out in the LICENSE file, which is included\n",
            "   in the bzip2 source distribution.\n",
            "   \n",
            "   This program is distributed in the hope that it will be useful,\n",
            "   but WITHOUT ANY WARRANTY; without even the implied warranty of\n",
            "   MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the\n",
            "   LICENSE file for more details.\n",
            "   \n"
        )
        .as_bytes(),
    ]);
}

/// C: bzip2.c:1626
fn usage(full_prog_name: &[u8]) {
    eprint_parts(&[
        b"bzip2, a block-sorting file compressor.  Version ",
        bzip2::lib_version().as_bytes(),
        b".\n\n   usage: ",
        full_prog_name,
        concat!(
            " [flags and input files in any order]\n",
            "\n",
            "   -h --help           print this message\n",
            "   -d --decompress     force decompression\n",
            "   -z --compress       force compression\n",
            "   -k --keep           keep (don't delete) input files\n",
            "   -f --force          overwrite existing output files\n",
            "   -t --test           test compressed file integrity\n",
            "   -c --stdout         output to standard out\n",
            "   -q --quiet          suppress noncritical error messages\n",
            "   -v --verbose        be verbose (a 2nd -v gives more)\n",
            "   -L --license        display software version & license\n",
            "   -V --version        display software version & license\n",
            "   -s --small          use less memory (at most 2500k)\n",
            "   -1 .. -9            set block size to 100k .. 900k\n",
            "   --fast              alias for -1\n",
            "   --best              alias for -9\n",
            "\n",
            "   If invoked as `bzip2', default action is to compress.\n",
            "              as `bunzip2',  default action is to decompress.\n",
            "              as `bzcat', default action is to decompress to stdout.\n",
            "\n",
            "   If no file names are given, bzip2 compresses or decompresses\n",
            "   from standard input to standard output.  You can combine\n",
            "   short flags, so `-v -4' means the same as -v4 or -4v, &c.\n",
            "\n"
        )
        .as_bytes(),
    ]);
}

/// C: bzip2.c:1670
fn redundant(flag: &[u8]) {
    eprint_parts(&[
        &prog(),
        b": ",
        flag,
        b" is redundant in versions 0.9.5 and above\n",
    ]);
}

// ---------------------------------------------------------------------------------------------------------------
// C: bzip2.c:1680 — the command line "linked list" is a Vec here.
// ---------------------------------------------------------------------------------------------------------------

fn is_space(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r')
}

/// C: bzip2.c:1747 — the flags (whitespace separated words, each cut at `FILE_NAME_LEN-10` bytes) of an
/// environment variable's value.
fn flags_from_env_value(envbase: &[u8]) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    // The C walks a NUL terminated string; a trailing 0 stands in for the terminator.
    let mut s = envbase[..envbase
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(envbase.len())]
        .to_vec();
    s.push(0);
    let mut p = 0usize;
    let mut i = 0usize;
    loop {
        if s[p + i] == 0 {
            break;
        }
        p += i;
        i = 0;
        while is_space(s[p]) {
            p += 1;
        }
        while s[p + i] != 0 && !is_space(s[p + i]) {
            i += 1;
        }
        if i > 0 {
            let mut k = i;
            if k > FILE_NAME_LEN - 10 {
                k = FILE_NAME_LEN - 10;
            }
            out.push(s[p..p + k].to_vec());
        }
    }
    out
}

/// C: bzip2.c:1747
fn add_flags_from_env_var(arg_list: &mut Vec<Vec<u8>>, var_name: &str) {
    let n = cstr(var_name.as_bytes());
    // SAFETY: valid C string; getenv returns NULL or a valid C string.
    let p = unsafe { libc::getenv(n.as_ptr()) };
    if !p.is_null() {
        // SAFETY: p is a valid NUL terminated string.
        let v = unsafe { std::ffi::CStr::from_ptr(p) }.to_bytes().to_vec();
        arg_list.extend(flags_from_env_value(&v));
    }
}

fn is_flag(name: &[u8], s: &[u8]) -> bool {
    name == s
}

fn byte_at(s: &[u8], i: usize) -> u8 {
    s.get(i).copied().unwrap_or(0)
}

/// C: bzip2.c:1776
fn main() {
    restore_sigpipe();
    let argv = args_bytes();

    // Initialise
    g().output_handle_just_in_case = std::ptr::null_mut();
    g().small_mode = false;
    g().keep_input_files = false;
    g().force_overwrite = false;
    g().noisy = true;
    g().verbosity = 0;
    g().block_size_100k = 9;
    g().test_fails_exist = false;
    g().unz_fails_exist = false;
    g().num_file_names = 0;
    g().num_files_processed = 0;
    g().work_factor = 30;
    g().delete_output_on_interrupt = false;
    g().exit_value = 0;

    // Set up signal handlers for mem access errors
    // SAFETY: installing handlers with signal(2); the handlers are extern "C" fns with the right signature.
    unsafe {
        libc::signal(
            libc::SIGSEGV,
            my_sigsegv_or_sigbus_catcher as *const () as usize as libc::sighandler_t,
        );
        libc::signal(
            libc::SIGBUS,
            my_sigsegv_or_sigbus_catcher as *const () as usize as libc::sighandler_t,
        );
    }

    g().in_name = copy_file_name(b"(none)");
    g().out_name = copy_file_name(b"(none)");

    let prog_name_really = copy_file_name(argv.first().map(|v| v.as_slice()).unwrap_or(b""));
    let mut prog_start = 0usize;
    for (i, &c) in prog_name_really.iter().enumerate() {
        if c == PATH_SEP {
            prog_start = i + 1;
        }
    }
    g().prog_name = prog_name_really[prog_start..].to_vec();

    // Copy flags from env var BZIP2, and expand filename wildcards in arg list.
    let mut arg_list: Vec<Vec<u8>> = Vec::new();
    add_flags_from_env_var(&mut arg_list, "BZIP2");
    add_flags_from_env_var(&mut arg_list, "BZIP");
    for a in argv.iter().skip(1) {
        // C: snocString copies the argument as a C string.
        arg_list.push(a[..a.iter().position(|&c| c == 0).unwrap_or(a.len())].to_vec());
    }

    // Find the length of the longest filename
    g().longest_file_name = 7;
    g().num_file_names = 0;
    let mut decode = true;
    for aa in arg_list.iter() {
        if is_flag(aa, b"--") {
            decode = false;
            continue;
        }
        if byte_at(aa, 0) == b'-' && decode {
            continue;
        }
        g().num_file_names += 1;
        if g().longest_file_name < aa.len() as i32 {
            g().longest_file_name = aa.len() as i32;
        }
    }

    // Determine source modes; flag handling may change this too.
    g().src_mode = if g().num_file_names == 0 {
        SM_I2O
    } else {
        SM_F2F
    };

    // Determine what to do (compress/uncompress/test/cat).
    // Note that subsequent flag handling may change this.
    g().op_mode = OM_Z;

    let contains = |hay: &[u8], needle: &[u8]| hay.windows(needle.len()).any(|w| w == needle);
    let pn = prog();
    if contains(&pn, b"unzip") || contains(&pn, b"UNZIP") {
        g().op_mode = OM_UNZ;
    }

    if contains(&pn, b"z2cat")
        || contains(&pn, b"Z2CAT")
        || contains(&pn, b"zcat")
        || contains(&pn, b"ZCAT")
    {
        g().op_mode = OM_UNZ;
        g().src_mode = if g().num_file_names == 0 {
            SM_I2O
        } else {
            SM_F2O
        };
    }

    // Look at the flags.
    for aa in arg_list.iter() {
        if is_flag(aa, b"--") {
            break;
        }
        if byte_at(aa, 0) == b'-' && byte_at(aa, 1) != b'-' {
            for &c in aa[1..].iter() {
                match c {
                    b'c' => g().src_mode = SM_F2O,
                    b'd' => g().op_mode = OM_UNZ,
                    b'z' => g().op_mode = OM_Z,
                    b'f' => g().force_overwrite = true,
                    b't' => g().op_mode = OM_TEST,
                    b'k' => g().keep_input_files = true,
                    b's' => g().small_mode = true,
                    b'q' => g().noisy = false,
                    b'1'..=b'9' => g().block_size_100k = (c - b'0') as i32,
                    b'V' | b'L' => license(),
                    b'v' => g().verbosity += 1,
                    b'h' => {
                        usage(&prog());
                        exit(0);
                    }
                    _ => {
                        eprint_parts(&[&prog(), b": Bad flag `", aa, b"'\n"]);
                        usage(&prog());
                        exit(1);
                    }
                }
            }
        }
    }

    // And again ...
    for aa in arg_list.iter() {
        if is_flag(aa, b"--") {
            break;
        }
        if is_flag(aa, b"--stdout") {
            g().src_mode = SM_F2O;
        } else if is_flag(aa, b"--decompress") {
            g().op_mode = OM_UNZ;
        } else if is_flag(aa, b"--compress") {
            g().op_mode = OM_Z;
        } else if is_flag(aa, b"--force") {
            g().force_overwrite = true;
        } else if is_flag(aa, b"--test") {
            g().op_mode = OM_TEST;
        } else if is_flag(aa, b"--keep") {
            g().keep_input_files = true;
        } else if is_flag(aa, b"--small") {
            g().small_mode = true;
        } else if is_flag(aa, b"--quiet") {
            g().noisy = false;
        } else if is_flag(aa, b"--version") || is_flag(aa, b"--license") {
            license();
        } else if is_flag(aa, b"--exponential") {
            g().work_factor = 1;
        } else if is_flag(aa, b"--repetitive-best") || is_flag(aa, b"--repetitive-fast") {
            redundant(aa);
        } else if is_flag(aa, b"--fast") {
            g().block_size_100k = 1;
        } else if is_flag(aa, b"--best") {
            g().block_size_100k = 9;
        } else if is_flag(aa, b"--verbose") {
            g().verbosity += 1;
        } else if is_flag(aa, b"--help") {
            usage(&prog());
            exit(0);
        } else if aa.starts_with(b"--") {
            eprint_parts(&[&prog(), b": Bad flag `", aa, b"'\n"]);
            usage(&prog());
            exit(1);
        }
    }

    if g().verbosity > 4 {
        g().verbosity = 4;
    }
    if g().op_mode == OM_Z && g().small_mode && g().block_size_100k > 2 {
        g().block_size_100k = 2;
    }

    if g().op_mode == OM_TEST && g().src_mode == SM_F2O {
        eprint_parts(&[&prog(), b": -c and -t cannot be used together.\n"]);
        exit(1);
    }

    if g().src_mode == SM_F2O && g().num_file_names == 0 {
        g().src_mode = SM_I2O;
    }

    if g().op_mode != OM_Z {
        g().block_size_100k = 0;
    }

    if g().src_mode == SM_F2F {
        // SAFETY: installing handlers with signal(2).
        unsafe {
            libc::signal(
                libc::SIGINT,
                my_signal_catcher as *const () as usize as libc::sighandler_t,
            );
            libc::signal(
                libc::SIGTERM,
                my_signal_catcher as *const () as usize as libc::sighandler_t,
            );
            libc::signal(
                libc::SIGHUP,
                my_signal_catcher as *const () as usize as libc::sighandler_t,
            );
        }
    }

    if g().op_mode == OM_Z {
        if g().src_mode == SM_I2O {
            compress(None);
        } else {
            decode = true;
            for aa in arg_list.iter() {
                if is_flag(aa, b"--") {
                    decode = false;
                    continue;
                }
                if byte_at(aa, 0) == b'-' && decode {
                    continue;
                }
                g().num_files_processed += 1;
                compress(Some(aa));
            }
        }
    } else if g().op_mode == OM_UNZ {
        g().unz_fails_exist = false;
        if g().src_mode == SM_I2O {
            uncompress(None);
        } else {
            decode = true;
            for aa in arg_list.iter() {
                if is_flag(aa, b"--") {
                    decode = false;
                    continue;
                }
                if byte_at(aa, 0) == b'-' && decode {
                    continue;
                }
                g().num_files_processed += 1;
                uncompress(Some(aa));
            }
        }
        if g().unz_fails_exist {
            set_exit(2);
            exit(g().exit_value);
        }
    } else {
        g().test_fails_exist = false;
        if g().src_mode == SM_I2O {
            testf(None);
        } else {
            decode = true;
            for aa in arg_list.iter() {
                if is_flag(aa, b"--") {
                    decode = false;
                    continue;
                }
                if byte_at(aa, 0) == b'-' && decode {
                    continue;
                }
                g().num_files_processed += 1;
                testf(Some(aa));
            }
        }
        if g().test_fails_exist {
            if g().noisy {
                eprint_parts(&[
                    b"\nYou can use the `bzip2recover' program to attempt to recover\n\
data from undamaged sections of corrupted files.\n\n",
                ]);
            }
            set_exit(2);
            exit(g().exit_value);
        }
    }

    exit(g().exit_value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suffix_mapping_matches_c_tables() {
        let cases: [(&[u8], &[u8], bool); 8] = [
            (b"a.bz2", b"a", true),
            (b"a.bz", b"a", true),
            (b"a.tbz2", b"a.tar", true),
            (b"a.tbz", b"a.tar", true),
            (b"a.tar", b"a.tar.out", false),
            (b".bz2", b"", true),
            (b"bz2", b"bz2.out", false),
            (b"a.bz2.bz", b"a.bz2", true),
        ];
        for (input, want, guessed) in cases {
            let mut out = input.to_vec();
            let mut ok = false;
            for i in 0..BZ_N_SUFFIX_PAIRS {
                if map_suffix(&mut out, Z_SUFFIX[i], UNZ_SUFFIX[i]) {
                    ok = true;
                    break;
                }
            }
            if !ok {
                out.extend_from_slice(b".out");
            }
            assert_eq!(ok, guessed, "{:?}", String::from_utf8_lossy(input));
            assert_eq!(out, want.to_vec(), "{:?}", String::from_utf8_lossy(input));
        }
    }

    #[test]
    fn has_suffix_edge_cases() {
        assert!(has_suffix(b".bz2", b".bz2"));
        assert!(!has_suffix(b"z2", b".bz2"));
        assert!(has_suffix(b"x", b""));
    }

    #[test]
    fn uint64_ascii() {
        assert_eq!(uint64_to_ascii(&uint64_from_uint32s(0, 0)), b"0");
        assert_eq!(uint64_to_ascii(&uint64_from_uint32s(12345, 0)), b"12345");
        assert_eq!(uint64_to_ascii(&uint64_from_uint32s(0, 1)), b"4294967296");
        assert_eq!(
            uint64_to_ascii(&uint64_from_uint32s(u32::MAX, u32::MAX)),
            b"18446744073709551615"
        );
        assert_eq!(uint64_to_double(&uint64_from_uint32s(0, 1)), 4294967296.0);
    }

    #[test]
    fn ratio_line_format() {
        let l = format_ratio_line(1000, 0, 250, 0);
        assert_eq!(
            String::from_utf8(l).unwrap(),
            " 4.000:1,  2.000 bits/byte, 75.00% saved, 1000 in, 250 out.\n"
        );
        let l = format_ratio_line(3, 0, 40, 0);
        assert_eq!(
            String::from_utf8(l).unwrap(),
            " 0.075:1, 106.667 bits/byte, -1233.33% saved, 3 in, 40 out.\n"
        );
    }

    #[test]
    fn env_flag_splitting() {
        let w = |s: &[u8]| flags_from_env_value(s);
        assert_eq!(w(b""), Vec::<Vec<u8>>::new());
        assert_eq!(w(b"   "), Vec::<Vec<u8>>::new());
        assert_eq!(w(b"-v"), vec![b"-v".to_vec()]);
        assert_eq!(
            w(b"  -v \t-k\n--fast  "),
            vec![b"-v".to_vec(), b"-k".to_vec(), b"--fast".to_vec()]
        );
        let long = vec![b'x'; 2000];
        let r = w(&long);
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].len(), FILE_NAME_LEN - 10);
    }
}
