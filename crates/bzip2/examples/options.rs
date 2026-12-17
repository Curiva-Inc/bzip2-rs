//! The three knobs: block size (1..=9), work factor (0..=250) and the decompressor's small mode.
//!
//! ```text
//! cargo run --release -p curiva-bzip2 --example options [input-file]
//! ```
//!
//! Without an input file 2 MB of text-like data are made up.

use bzip2::{buff_to_buff_compress, buff_to_buff_decompress, BZ_OK, BZ_PARAM_ERROR};
use std::time::Instant;

fn compress(data: &[u8], block_size_100k: i32, work_factor: i32) -> Vec<u8> {
    let mut dest = vec![0u8; data.len() + data.len() / 100 + 600];
    let mut dest_len = dest.len() as u32;
    let ret = buff_to_buff_compress(
        &mut dest,
        &mut dest_len,
        data,
        block_size_100k,
        0,
        work_factor,
    );
    assert_eq!(ret, BZ_OK);
    dest.truncate(dest_len as usize);
    dest
}

fn sample() -> Vec<u8> {
    let words = [
        "alpha", "beta", "gamma", "delta", "epsilon", "zeta", "eta", "theta", "iota", "kappa",
    ];
    let mut state = 1u32;
    let mut out = Vec::new();
    while out.len() < 2_000_000 {
        state = state.wrapping_mul(1664525).wrapping_add(1013904223);
        out.extend_from_slice(words[(state >> 16) as usize % words.len()].as_bytes());
        out.push(if state >> 28 == 0 { b'\n' } else { b' ' });
    }
    out
}

fn main() {
    let data = match std::env::args().nth(1) {
        Some(path) => std::fs::read(&path).unwrap_or_else(|e| panic!("{path}: {e}")),
        None => sample(),
    };
    assert!(
        data.len() < u32::MAX as usize / 2,
        "too large for the one-shot call"
    );
    println!("input: {} bytes", data.len());

    // Block size: the input is cut into blocks of `level` x 100 kB that are compressed independently. Larger
    // blocks usually compress better and need more memory, on both sides. `bzip2 -1` .. `-9` is this number.
    println!("\nblock size   compressed   time");
    let mut by_level = Vec::new();
    for level in 1..=9 {
        let start = Instant::now();
        let compressed = compress(&data, level, 0);
        println!(
            "    {level}      {:>10}   {:.0?}",
            compressed.len(),
            start.elapsed()
        );
        assert_eq!(compressed[3], b'0' + level as u8); // the 4th byte of the file records it
        by_level.push(compressed);
    }

    // Work factor: how long the main sorting algorithm may struggle with repetitive data before the slower
    // but steadier fallback takes over. 0 means the default, 30. It changes speed, never correctness.
    let repetitive = b"abcabcabd".repeat(60_000);
    println!("\nwork factor on {} repetitive bytes", repetitive.len());
    for work_factor in [0, 1, 30, 250] {
        let start = Instant::now();
        let compressed = compress(&repetitive, 9, work_factor);
        println!(
            "    {work_factor:>3}      {:>10}   {:.0?}",
            compressed.len(),
            start.elapsed()
        );
    }

    // Small mode (`bzip2 -s`): libbz2's memory-saving decompression algorithm. It is slower; the output is the
    // same.
    println!("\ndecompression of the level 9 stream");
    let mut outputs = Vec::new();
    for small in [0, 1] {
        let mut dest = vec![0u8; data.len()];
        let mut dest_len = dest.len() as u32;
        let start = Instant::now();
        let ret = buff_to_buff_decompress(&mut dest, &mut dest_len, &by_level[8], small, 0);
        assert_eq!((ret, dest_len as usize), (BZ_OK, data.len()));
        println!("    small = {small}   {:.0?}", start.elapsed());
        outputs.push(dest);
    }
    assert!(outputs[0] == data && outputs[1] == data);

    // Out-of-range settings are refused with BZ_PARAM_ERROR.
    let mut dest = [0u8; 700];
    let mut dest_len = 700u32;
    assert_eq!(
        buff_to_buff_compress(&mut dest, &mut dest_len, b"x", 10, 0, 0),
        BZ_PARAM_ERROR
    );
    assert_eq!(
        buff_to_buff_compress(&mut dest, &mut dest_len, b"x", 9, 0, 251),
        BZ_PARAM_ERROR
    );
    println!(
        "\nblock size 10 and work factor 251 are rejected with BZ_PARAM_ERROR ({BZ_PARAM_ERROR})"
    );
}
