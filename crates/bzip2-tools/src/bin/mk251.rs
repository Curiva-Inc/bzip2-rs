//! Port of `mk251.c`: spew out a long sequence of the byte 251 (48500000 of them) on stdout.

use bzip2_tools::{c_stdout, restore_sigpipe};

// C: mk251.c:20
fn main() {
    restore_sigpipe();
    let out = c_stdout();
    for _ in 0..48_500_000i32 {
        // SAFETY: stdout is a valid FILE*.
        unsafe {
            libc::fputc(251, out);
        }
    }
    std::process::exit(0)
}
