//! Port of `spewG.c`: spew out a thoroughly gigantic, easily compressible file on stdout (about 5 GB). The data
//! depends on glibc's `random()` seeded with `srandom(1)`, so the libc functions are used.

use bzip2_tools::{c_stdout, restore_sigpipe};

// C: spewG.c:35
const MEGABYTES: i32 = 5000;
// C: spewG.c:36
const N_BUF: usize = 1_000_000;

extern "C" {
    fn srandom(seed: libc::c_uint);
    fn random() -> libc::c_long;
}

static mut BUF: [u8; N_BUF] = [0; N_BUF];

const A: &[u8] = b"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const B: &[u8] = b"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const C: &[u8] = b"ccccccccccccccccccccccccccccccccccccc";

fn printf_str(s: &[u8]) {
    // SAFETY: stdout is a valid FILE*, s is valid for s.len() bytes.
    unsafe {
        libc::fwrite(s.as_ptr() as *const libc::c_void, 1, s.len(), c_stdout());
    }
}

// C: spewG.c:38
fn main() {
    restore_sigpipe();
    // SAFETY: srandom/random/setbuffer are plain libc calls; BUF is a static used only as stdout's buffer.
    unsafe {
        srandom(1);
        libc::setvbuf(
            c_stdout(),
            std::ptr::addr_of_mut!(BUF) as *mut libc::c_char,
            libc::_IOFBF,
            N_BUF,
        );
    }
    let mut kk: i32 = 0;
    while kk < MEGABYTES * 515 {
        // SAFETY: plain libc call.
        let p: i32 = 25 + (unsafe { random() } % 50) as i32;
        for _ in 0..p {
            printf_str(A);
        }
        for _ in 0..p - 1 {
            printf_str(B);
        }
        for _ in 0..p + 1 {
            printf_str(C);
        }
        kk += 3;
    }
    // SAFETY: valid FILE*.
    unsafe {
        libc::fflush(c_stdout());
    }
    std::process::exit(0)
}
