//! Compress a buffer and decompress it again, each with one call.
//!
//! ```text
//! cargo run --release -p curiva-bzip2 --example buffer [input-file [output.bz2]]
//! ```
//!
//! Without arguments a text is made up in memory. With an input file that file is compressed, and with an
//! output path the compressed bytes are written there (the result is an ordinary `.bz2` file).

use bzip2::{buff_to_buff_compress, buff_to_buff_decompress, BZ_OK, BZ_OUTBUFF_FULL};

/// Compresses `data` at `level` (1..=9, the block size in units of 100 kB).
fn compress(data: &[u8], level: i32) -> Vec<u8> {
    // The bzip2 manual guarantees that the input size plus 1% plus 600 bytes is always enough.
    let mut dest = vec![0u8; data.len() + data.len() / 100 + 600];
    let mut dest_len = dest.len() as u32; // in: space available, out: bytes written
    let ret = buff_to_buff_compress(&mut dest, &mut dest_len, data, level, 0, 0);
    assert_eq!(ret, BZ_OK, "compression cannot fail with these arguments");
    dest.truncate(dest_len as usize);
    dest
}

/// Decompresses a whole `.bz2` stream. The format does not record the decompressed size, so when it is not
/// known the buffer is grown until it fits. `Err` carries the `BZ_*` code.
fn decompress(stream: &[u8]) -> Result<Vec<u8>, i32> {
    let mut capacity = stream.len().max(1024) * 4;
    loop {
        let mut dest = vec![0u8; capacity];
        let mut dest_len = capacity as u32;
        match buff_to_buff_decompress(&mut dest, &mut dest_len, stream, 0, 0) {
            BZ_OK => {
                dest.truncate(dest_len as usize);
                return Ok(dest);
            }
            BZ_OUTBUFF_FULL => capacity *= 4,
            error => return Err(error),
        }
    }
}

fn main() {
    let mut args = std::env::args().skip(1);
    let data = match args.next() {
        Some(path) => std::fs::read(&path).unwrap_or_else(|e| panic!("{path}: {e}")),
        None => "It was the best of times, it was the worst of times. "
            .repeat(4000)
            .into_bytes(),
    };
    // The buffer calls take 32-bit lengths, as in C. Larger inputs go through the streaming API: see the
    // `stream` example.
    assert!(
        data.len() < u32::MAX as usize / 2,
        "too large for the one-shot call"
    );

    let compressed = compress(&data, 9);
    println!("{} bytes -> {} bytes", data.len(), compressed.len());
    assert_eq!(&compressed[..4], b"BZh9"); // signature and block size

    let restored = decompress(&compressed).expect("a stream we just made is valid");
    assert!(restored == data);
    println!(
        "decompressed back to {} bytes, identical to the input",
        restored.len()
    );

    if let Some(path) = args.next() {
        std::fs::write(&path, &compressed).unwrap_or_else(|e| panic!("{path}: {e}"));
        println!("wrote {path}");
    }
}
