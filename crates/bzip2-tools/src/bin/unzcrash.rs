//! Port of `unzcrash.c`: reads a file, compresses it in memory, then decompresses it once for every possible
//! one-bit error in the compressed data. Output (all on stderr) is the C program's, line for line.

use bzip2_tools::{args_bytes, eprint_parts, restore_sigpipe};
use libc::FILE;

// C: unzcrash.c:33
const M_BLOCK: usize = 1_000_000;
// C: unzcrash.c:36
const M_BLOCK_OUT: usize = M_BLOCK + 1_000_000;

// C: unzcrash.c:49
const BZERRORSTRINGS: [&str; 15] = [
    "OK",
    "SEQUENCE_ERROR",
    "PARAM_ERROR",
    "MEM_ERROR",
    "DATA_ERROR",
    "DATA_ERROR_MAGIC",
    "IO_ERROR",
    "UNEXPECTED_EOF",
    "OUTBUFF_FULL",
    "???",
    "???",
    "???",
    "???",
    "???",
    "???",
];

// C: unzcrash.c:70
fn flip_bit(zbuf: &mut [u8], bit: usize) {
    let byteno = bit / 8;
    let bitno = bit % 8;
    let mask: u8 = 1 << bitno;
    zbuf[byteno] ^= mask;
}

fn ep(parts: &[&str]) {
    let v: Vec<&[u8]> = parts.iter().map(|s| s.as_bytes()).collect();
    eprint_parts(&v);
}

// C: unzcrash.c:81
fn main() {
    restore_sigpipe();
    let argv = args_bytes();
    let mut inbuf = vec![0u8; M_BLOCK];
    let mut outbuf = vec![0u8; M_BLOCK_OUT];
    let mut zbuf = vec![0u8; M_BLOCK + 600 + (M_BLOCK / 100)];

    if argv.len() != 2 {
        ep(&["usage: unzcrash filename\n"]);
        std::process::exit(1);
    }
    let f: *mut FILE = bzip2_tools::fopen(&argv[1], "r");
    if f.is_null() {
        eprint_parts(&[b"unzcrash: can't open ", &argv[1], b"\n"]);
        std::process::exit(1);
    }

    // SAFETY: f is a valid FILE*, inbuf is valid for M_BLOCK bytes.
    let n_in =
        unsafe { libc::fread(inbuf.as_mut_ptr() as *mut libc::c_void, 1, M_BLOCK, f) } as i32;
    ep(&[&n_in.to_string(), " bytes read\n"]);

    let mut n_z: u32 = M_BLOCK as u32;
    let r = bzip2::buff_to_buff_compress(&mut zbuf, &mut n_z, &inbuf[..n_in as usize], 9, 0, 30);
    assert!(r == bzip2::BZ_OK);
    ep(&[&n_z.to_string(), " after compression\n"]);

    for bit in 0..(n_z as usize * 8) {
        ep(&["bit ", &bit.to_string(), "  "]);
        flip_bit(&mut zbuf, bit);
        let mut n_out: u32 = M_BLOCK_OUT as u32;
        let r =
            bzip2::buff_to_buff_decompress(&mut outbuf, &mut n_out, &zbuf[..n_z as usize], 0, 0);
        let name = BZERRORSTRINGS[(-(r as i64)) as usize];
        ep(&[" ", &r.to_string(), "  ", name, " "]);
        if r != bzip2::BZ_OK {
            ep(&["\n"]);
        } else if n_out as i32 != n_in {
            ep(&[
                "nIn/nOut mismatch ",
                &n_in.to_string(),
                " ",
                &n_out.to_string(),
                "\n",
            ]);
            std::process::exit(1);
        } else {
            let n = n_out as usize;
            if let Some(i) = (0..n).find(|&i| inbuf[i] != outbuf[i]) {
                ep(&["mismatch at ", &i.to_string(), "\n"]);
                std::process::exit(1);
            }
            ep(&["really ok!\n"]);
        }
        flip_bit(&mut zbuf, bit);
    }
    ep(&["all ok\n"]);
    std::process::exit(0)
}
