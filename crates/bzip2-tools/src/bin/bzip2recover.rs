//! Port of `bzip2recover.c` (bzip2 1.0.8): extracts blocks from damaged .bz2 files. Same messages, same output file
//! names (`rec00001file.bz2`, ...), same bit level scanning with a 64-bit bit counter and a two word bit buffer.

use std::sync::Mutex;

use bzip2_tools::{eprint_parts, errno, exit, fopen, perror, restore_sigpipe, set_errno};
use libc::{c_int, FILE};

// C: bzip2recover.c:60
const BZ_MAX_FILENAME: usize = 2000;

const EOF: c_int = -1;

/// C: `inFileName` and `progName` (bzip2recover.c:62-64); `outFileName` is a local of `main` here.
struct Names {
    in_file_name: Vec<u8>,
    prog_name: Vec<u8>,
}

static NAMES: Mutex<Names> = Mutex::new(Names {
    in_file_name: Vec::new(),
    prog_name: Vec::new(),
});

fn names() -> (Vec<u8>, Vec<u8>) {
    let n = NAMES.lock().expect("names lock");
    (n.prog_name.clone(), n.in_file_name.clone())
}

// C: bzip2recover.c:82-92 header bytes
const BZ_HDR_B: u8 = 0x42;
const BZ_HDR_Z: u8 = 0x5a;
const BZ_HDR_H: u8 = 0x68;
const BZ_HDR_0: u8 = 0x30;

// ---------------------------------------------------------------------------------------------------------------
// C: bzip2recover.c:99 — I/O errors
// ---------------------------------------------------------------------------------------------------------------

/// C: bzip2recover.c:102
fn read_error() -> ! {
    let e = errno();
    let (prog, inf) = names();
    eprint_parts(&[
        &prog,
        b": I/O error reading `",
        &inf,
        b"', possible reason follows.\n",
    ]);
    perror(&prog, Some(e));
    eprint_parts(&[&prog, b": warning: output file(s) may be incomplete.\n"]);
    exit(1)
}

/// C: bzip2recover.c:116 (the message says "reading", as in the C)
fn write_error() -> ! {
    let e = errno();
    let (prog, inf) = names();
    eprint_parts(&[
        &prog,
        b": I/O error reading `",
        &inf,
        b"', possible reason follows.\n",
    ]);
    perror(&prog, Some(e));
    eprint_parts(&[&prog, b": warning: output file(s) may be incomplete.\n"]);
    exit(1)
}

/// C: bzip2recover.c:130
#[allow(dead_code)]
fn malloc_fail(n: i32) -> ! {
    let (prog, _) = names();
    eprint_parts(&[
        &prog,
        b": malloc failed on request for ",
        n.to_string().as_bytes(),
        b" bytes.\n",
    ]);
    eprint_parts(&[&prog, b": warning: output file(s) may be incomplete.\n"]);
    exit(1)
}

/// C: bzip2recover.c:141
fn too_many_blocks(max_handled_blocks: i32) -> ! {
    let (prog, inf) = names();
    eprint_parts(&[
        &prog,
        b": `",
        &inf,
        b"' appears to contain more than ",
        max_handled_blocks.to_string().as_bytes(),
        b" blocks\n",
    ]);
    eprint_parts(&[&prog, b": and cannot be handled.  To fix, increase\n"]);
    eprint_parts(&[
        &prog,
        b": BZ_MAX_HANDLED_BLOCKS in bzip2recover.c, and recompile.\n",
    ]);
    exit(1)
}

// ---------------------------------------------------------------------------------------------------------------
// C: bzip2recover.c:164 — Bit stream I/O
// ---------------------------------------------------------------------------------------------------------------

/// C: `BitStream`
struct BitStream {
    handle: *mut FILE,
    buffer: i32,
    buff_live: i32,
    mode: u8,
}

/// C: bzip2recover.c:175
fn bs_open_read_stream(stream: *mut FILE) -> BitStream {
    BitStream {
        handle: stream,
        buffer: 0,
        buff_live: 0,
        mode: b'r',
    }
}

/// C: bzip2recover.c:190
fn bs_open_write_stream(stream: *mut FILE) -> BitStream {
    BitStream {
        handle: stream,
        buffer: 0,
        buff_live: 0,
        mode: b'w',
    }
}

/// C: bzip2recover.c:205
fn bs_put_bit(bs: &mut BitStream, bit: i32, bytes_out: &mut u64) {
    if bs.buff_live == 8 {
        // SAFETY: bs.handle is a valid open FILE*.
        let ret_val = unsafe { libc::fputc(bs.buffer as u8 as c_int, bs.handle) };
        if ret_val == EOF {
            write_error();
        }
        *bytes_out += 1;
        bs.buff_live = 1;
        bs.buffer = bit & 0x1;
    } else {
        bs.buffer = (bs.buffer << 1) | (bit & 0x1);
        bs.buff_live += 1;
    }
}

/// C: bzip2recover.c:225 — Returns 0 or 1, or 2 to indicate EOF.
fn bs_get_bit(bs: &mut BitStream) -> i32 {
    if bs.buff_live > 0 {
        bs.buff_live -= 1;
        (bs.buffer >> bs.buff_live) & 0x1
    } else {
        // SAFETY: bs.handle is a valid open FILE*.
        let ret_val = unsafe { libc::fgetc(bs.handle) };
        if ret_val == EOF {
            if errno() != 0 {
                read_error();
            }
            return 2;
        }
        bs.buff_live = 7;
        bs.buffer = ret_val;
        (bs.buffer >> 7) & 0x1
    }
}

/// C: bzip2recover.c:244
fn bs_close(mut bs: BitStream, bytes_out: &mut u64) {
    if bs.mode == b'w' {
        while bs.buff_live < 8 {
            bs.buff_live += 1;
            bs.buffer <<= 1;
        }
        // SAFETY: valid open FILE*.
        let ret_val = unsafe { libc::fputc(bs.buffer as u8 as c_int, bs.handle) };
        if ret_val == EOF {
            write_error();
        }
        *bytes_out += 1;
        // SAFETY: valid open FILE*.
        let ret_val = unsafe { libc::fflush(bs.handle) };
        if ret_val == EOF {
            write_error();
        }
    }
    // SAFETY: valid open FILE*, closed once.
    let ret_val = unsafe { libc::fclose(bs.handle) };
    if ret_val == EOF {
        if bs.mode == b'w' {
            write_error();
        } else {
            read_error();
        }
    }
}

/// C: bzip2recover.c:269
fn bs_put_uchar(bs: &mut BitStream, c: u8, bytes_out: &mut u64) {
    for i in (0..=7).rev() {
        bs_put_bit(bs, ((c as u32 >> i) & 0x1) as i32, bytes_out);
    }
}

/// C: bzip2recover.c:278
fn bs_put_uint32(bs: &mut BitStream, c: u32, bytes_out: &mut u64) {
    for i in (0..=31).rev() {
        bs_put_bit(bs, ((c >> i) & 0x1) as i32, bytes_out);
    }
}

/// C: bzip2recover.c:288
fn ends_in_bz2(name: &[u8]) -> bool {
    let n = name.len();
    if n <= 4 {
        return false;
    }
    name[n - 4] == b'.' && name[n - 3] == b'b' && name[n - 2] == b'z' && name[n - 1] == b'2'
}

// C: bzip2recover.c:305
const BZ_SPLIT_SYM: u8 = b'/';

// C: bzip2recover.c:308
const BLOCK_HEADER_HI: u32 = 0x0000_3141;
const BLOCK_HEADER_LO: u32 = 0x5926_5359;
const BLOCK_ENDMARK_HI: u32 = 0x0000_1772;
const BLOCK_ENDMARK_LO: u32 = 0x4538_5090;

// C: bzip2recover.c:318
const BZ_MAX_HANDLED_BLOCKS: usize = 50000;

/// The name of the output file for `wr_block` (0 based): `rec%5d` (spaces to zeros) in front of the base name of
/// the input, ".bz2" appended unless it already ends in it. C: bzip2recover.c:446-463
fn out_file_name(in_file_name: &[u8], wr_block: i32) -> Vec<u8> {
    let ofs = match in_file_name.iter().rposition(|&c| c == BZ_SPLIT_SYM) {
        Some(i) => i + 1,
        None => 0,
    };
    let mut out = in_file_name[..ofs].to_vec();
    let rec: Vec<u8> = format!("rec{:5}", wr_block + 1)
        .bytes()
        .map(|c| if c == b' ' { b'0' } else { c })
        .collect();
    out.extend_from_slice(&rec);
    out.extend_from_slice(&in_file_name[ofs..]);
    if !ends_in_bz2(&out) {
        out.extend_from_slice(b".bz2");
    }
    out
}

/// C: bzip2recover.c:324
fn main() {
    restore_sigpipe();
    // The C program starts with errno == 0 (bsGetBit tests it at EOF); the Rust runtime's startup must not leak
    // a stale value into that test.
    set_errno(0);
    let argv = bzip2_tools::args_bytes();
    let argc = argv.len();

    let mut bytes_out: u64 = 0;
    let mut b_start = vec![0u64; BZ_MAX_HANDLED_BLOCKS + 1];
    let mut b_end = vec![0u64; BZ_MAX_HANDLED_BLOCKS + 1];
    let mut rb_start = vec![0u64; BZ_MAX_HANDLED_BLOCKS + 1];
    let mut rb_end = vec![0u64; BZ_MAX_HANDLED_BLOCKS + 1];

    let argv0 = argv.first().cloned().unwrap_or_default();
    let argv0 = &argv0[..argv0.iter().position(|&c| c == 0).unwrap_or(argv0.len())];
    let prog_name: Vec<u8> = argv0[..argv0.len().min(BZ_MAX_FILENAME - 1)].to_vec();
    NAMES.lock().expect("names lock").prog_name = prog_name.clone();

    eprint_parts(&[b"bzip2recover 1.0.8: extracts blocks from damaged .bz2 files.\n"]);

    if argc != 2 {
        eprint_parts(&[
            &prog_name,
            b": usage is `",
            &prog_name,
            b" damaged_file_name'.\n",
        ]);
        // sizeof(MaybeUInt64) == 8
        eprint_parts(&[b"\trestrictions on size of recovered file: None\n"]);
        exit(1);
    }

    let arg1 = &argv[1][..argv[1]
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(argv[1].len())];
    if arg1.len() >= BZ_MAX_FILENAME - 20 {
        eprint_parts(&[
            &prog_name,
            b": supplied filename is suspiciously (>= ",
            arg1.len().to_string().as_bytes(),
            b" chars) long.  Bye!\n",
        ]);
        exit(1);
    }

    let in_file_name: Vec<u8> = arg1.to_vec();
    NAMES.lock().expect("names lock").in_file_name = in_file_name.clone();

    let mut in_file = fopen(&in_file_name, "rb");
    if in_file.is_null() {
        eprint_parts(&[&prog_name, b": can't read `", &in_file_name, b"'\n"]);
        exit(1);
    }

    let mut bs_in = bs_open_read_stream(in_file);
    eprint_parts(&[&prog_name, b": searching for block boundaries ...\n"]);

    let mut bits_read: u64 = 0;
    let mut buff_hi: u32 = 0;
    let mut buff_lo: u32 = 0;
    let mut curr_block: i32 = 0;
    b_start[curr_block as usize] = 0;

    let mut rb_ctr: i32 = 0;

    loop {
        let b = bs_get_bit(&mut bs_in);
        bits_read = bits_read.wrapping_add(1);
        if b == 2 {
            if bits_read >= b_start[curr_block as usize]
                && (bits_read - b_start[curr_block as usize]) >= 40
            {
                b_end[curr_block as usize] = bits_read - 1;
                if curr_block > 0 {
                    eprint_parts(&[
                        b"   block ",
                        curr_block.to_string().as_bytes(),
                        b" runs from ",
                        b_start[curr_block as usize].to_string().as_bytes(),
                        b" to ",
                        b_end[curr_block as usize].to_string().as_bytes(),
                        b" (incomplete)\n",
                    ]);
                }
            } else {
                #[allow(unused_assignments)]
                {
                    curr_block -= 1;
                }
            }
            break;
        }
        buff_hi = (buff_hi << 1) | (buff_lo >> 31);
        buff_lo = (buff_lo << 1) | (b as u32 & 1);
        if ((buff_hi & 0x0000ffff) == BLOCK_HEADER_HI && buff_lo == BLOCK_HEADER_LO)
            || ((buff_hi & 0x0000ffff) == BLOCK_ENDMARK_HI && buff_lo == BLOCK_ENDMARK_LO)
        {
            if bits_read > 49 {
                b_end[curr_block as usize] = bits_read - 49;
            } else {
                b_end[curr_block as usize] = 0;
            }
            if curr_block > 0
                && b_end[curr_block as usize].wrapping_sub(b_start[curr_block as usize]) >= 130
            {
                eprint_parts(&[
                    b"   block ",
                    (rb_ctr + 1).to_string().as_bytes(),
                    b" runs from ",
                    b_start[curr_block as usize].to_string().as_bytes(),
                    b" to ",
                    b_end[curr_block as usize].to_string().as_bytes(),
                    b"\n",
                ]);
                rb_start[rb_ctr as usize] = b_start[curr_block as usize];
                rb_end[rb_ctr as usize] = b_end[curr_block as usize];
                rb_ctr += 1;
            }
            if curr_block >= BZ_MAX_HANDLED_BLOCKS as i32 {
                too_many_blocks(BZ_MAX_HANDLED_BLOCKS as i32);
            }
            curr_block += 1;

            b_start[curr_block as usize] = bits_read;
        }
    }

    bs_close(bs_in, &mut bytes_out);

    // identified blocks run from 1 to rbCtr inclusive.

    if rb_ctr < 1 {
        eprint_parts(&[
            &prog_name,
            b": sorry, I couldn't find any block boundaries.\n",
        ]);
        exit(1);
    }

    eprint_parts(&[&prog_name, b": splitting into blocks\n"]);

    in_file = fopen(&in_file_name, "rb");
    if in_file.is_null() {
        eprint_parts(&[&prog_name, b": can't open `", &in_file_name, b"'\n"]);
        exit(1);
    }
    bs_in = bs_open_read_stream(in_file);

    // placate gcc's dataflow analyser
    let mut block_crc: u32 = 0;
    let mut bs_wr: Option<BitStream> = None;

    bits_read = 0;
    let mut wr_block: i32 = 0;
    loop {
        let b = bs_get_bit(&mut bs_in);
        if b == 2 {
            break;
        }
        buff_hi = (buff_hi << 1) | (buff_lo >> 31);
        buff_lo = (buff_lo << 1) | (b as u32 & 1);
        if bits_read == 47u64.wrapping_add(rb_start[wr_block as usize]) {
            block_crc = (buff_hi << 16) | (buff_lo >> 16);
        }

        if let Some(w) = bs_wr.as_mut() {
            if bits_read >= rb_start[wr_block as usize] && bits_read <= rb_end[wr_block as usize] {
                bs_put_bit(w, b, &mut bytes_out);
            }
        }

        bits_read += 1;

        if bits_read == rb_end[wr_block as usize].wrapping_add(1) {
            if let Some(mut w) = bs_wr.take() {
                bs_put_uchar(&mut w, 0x17, &mut bytes_out);
                bs_put_uchar(&mut w, 0x72, &mut bytes_out);
                bs_put_uchar(&mut w, 0x45, &mut bytes_out);
                bs_put_uchar(&mut w, 0x38, &mut bytes_out);
                bs_put_uchar(&mut w, 0x50, &mut bytes_out);
                bs_put_uchar(&mut w, 0x90, &mut bytes_out);
                bs_put_uint32(&mut w, block_crc, &mut bytes_out);
                bs_close(w, &mut bytes_out);
            }
            if wr_block >= rb_ctr {
                break;
            }
            wr_block += 1;
        } else if bits_read == rb_start[wr_block as usize] {
            // Create the output file name, correctly handling leading paths.
            // (31.10.2001 by Sergey E. Kusikov)
            let out_name = out_file_name(&in_file_name, wr_block);

            eprint_parts(&[
                b"   writing block ",
                (wr_block + 1).to_string().as_bytes(),
                b" to `",
                &out_name,
                b"' ...\n",
            ]);

            let out_file = fopen(&out_name, "wb");
            if out_file.is_null() {
                eprint_parts(&[&prog_name, b": can't write `", &out_name, b"'\n"]);
                exit(1);
            }
            let mut w = bs_open_write_stream(out_file);
            bs_put_uchar(&mut w, BZ_HDR_B, &mut bytes_out);
            bs_put_uchar(&mut w, BZ_HDR_Z, &mut bytes_out);
            bs_put_uchar(&mut w, BZ_HDR_H, &mut bytes_out);
            bs_put_uchar(&mut w, BZ_HDR_0 + 9, &mut bytes_out);
            bs_put_uchar(&mut w, 0x31, &mut bytes_out);
            bs_put_uchar(&mut w, 0x41, &mut bytes_out);
            bs_put_uchar(&mut w, 0x59, &mut bytes_out);
            bs_put_uchar(&mut w, 0x26, &mut bytes_out);
            bs_put_uchar(&mut w, 0x53, &mut bytes_out);
            bs_put_uchar(&mut w, 0x59, &mut bytes_out);
            bs_wr = Some(w);
        }
    }

    eprint_parts(&[&prog_name, b": finished\n"]);
    exit(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn out_names() {
        assert_eq!(out_file_name(b"file.bz2", 0), b"rec00001file.bz2");
        assert_eq!(
            out_file_name(b"dir/sub/file.bz2", 11),
            b"dir/sub/rec00012file.bz2"
        );
        assert_eq!(out_file_name(b"file", 0), b"rec00001file.bz2");
        assert_eq!(out_file_name(b"a/b", 123456), b"a/rec123457b.bz2");
        assert_eq!(out_file_name(b"x/.bz2", 0), b"x/rec00001.bz2");
    }

    #[test]
    fn bz2_suffix() {
        assert!(!ends_in_bz2(b".bz2"));
        assert!(ends_in_bz2(b"a.bz2"));
        assert!(!ends_in_bz2(b"abz2"));
    }
}
