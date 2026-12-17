//! The `bzopen` / `bzwrite` / `bzread` / `bzclose` calls: a `.bz2` file handled like an ordinary file.
//!
//! ```text
//! cargo run --release -p curiva-bzip2 --example file_api [path.bz2]
//! ```
//!
//! Without an argument the file is made in the system's temporary directory and removed afterwards. With a
//! path the file is written there and kept; `bzip2 -d` can unpack it.

use bzip2::file::{bzopen, BzFile, StdFile};
use bzip2::{BZ_OK, BZ_STREAM_END};

fn main() {
    let (path, keep) = match std::env::args().nth(1) {
        Some(path) => (path, true),
        None => {
            let name = format!("bzip2-rs-example-{}.bz2", std::process::id());
            (
                std::env::temp_dir()
                    .join(name)
                    .to_string_lossy()
                    .into_owned(),
                false,
            )
        }
    };

    // Write. The mode string is "w" plus the block size, as for the C `BZ2_bzopen`.
    let mut file = bzopen(Some(&path), Some("w9")).expect("cannot create the file");
    let mut written = 0;
    for i in 0..50_000 {
        let line = format!("line {i} of a log file that repeats itself\n");
        assert_eq!(file.bzwrite(line.as_bytes()), line.len() as i32); // -1 on error
        written += line.len();
    }
    file.bzclose(); // finishes the stream; without it the file is incomplete
    let on_disk = std::fs::metadata(&path).expect("metadata").len();
    println!("wrote {written} bytes as {on_disk} bytes to {path}");

    // Read it back: `bzread` returns the byte count, 0 at the end of the stream, -1 on error.
    let mut file = bzopen(Some(&path), Some("r")).expect("cannot open the file");
    let mut buf = [0u8; 8192];
    let (mut total, mut lines) = (0, 0);
    loop {
        let n = file.bzread(&mut buf);
        if n < 0 {
            let (message, code) = file.bzerror();
            panic!("read failed: {message} ({code})");
        }
        if n == 0 {
            break;
        }
        total += n as usize;
        lines += buf[..n as usize].iter().filter(|&&b| b == b'\n').count();
    }
    file.bzclose();
    assert_eq!((total, lines), (written, 50_000));
    println!("read back {total} bytes, {lines} lines");

    // The lower-level calls report a `BZ_*` code with every step. `small = 1` (mode "rs" for `bzopen`) selects
    // the memory-saving, slower decompressor.
    let handle = StdFile::open(Some(&path), false).expect("cannot open the file");
    let mut reader = BzFile::read_open(handle, 0, 1, None)
        .ok()
        .expect("valid parameters");
    let mut total = 0;
    loop {
        let (code, n) = reader.read(&mut buf);
        total += n as usize;
        match code {
            BZ_OK => {}
            BZ_STREAM_END => break,
            error => panic!("read failed with code {error}"),
        }
    }
    assert_eq!(reader.read_close().0, BZ_OK);
    assert_eq!(total, written);
    println!("read it again in small mode with BzFile::read: {total} bytes");

    if !keep {
        std::fs::remove_file(&path).expect("remove");
    }
}
