//! What damaged input looks like to the caller: every failure is a `BZ_*` code, never a panic.
//!
//! ```text
//! cargo run --release -p curiva-bzip2 --example corrupt [file.bz2]
//! ```
//!
//! Without arguments a stream is made and damaged in several ways. With a file the example checks it the way
//! `bzip2 -t` does and reports how many bytes could be recovered before the first error.

use bzip2::{
    buff_to_buff_compress, buff_to_buff_decompress, Decompress, BZ_DATA_ERROR, BZ_DATA_ERROR_MAGIC,
    BZ_OK, BZ_OUTBUFF_FULL, BZ_STREAM_END, BZ_UNEXPECTED_EOF,
};

fn name(code: i32) -> &'static str {
    match code {
        BZ_OK => "BZ_OK",
        BZ_STREAM_END => "BZ_STREAM_END",
        BZ_DATA_ERROR => "BZ_DATA_ERROR (damaged data or CRC mismatch)",
        BZ_DATA_ERROR_MAGIC => "BZ_DATA_ERROR_MAGIC (not a bzip2 stream)",
        BZ_UNEXPECTED_EOF => "BZ_UNEXPECTED_EOF (the stream ends early)",
        BZ_OUTBUFF_FULL => "BZ_OUTBUFF_FULL (output buffer too small)",
        _ => "another BZ_* code",
    }
}

/// One-shot decompression into `capacity` bytes: the `BZ_*` code and the output length.
fn one_shot(stream: &[u8], capacity: usize) -> (i32, usize) {
    let mut dest = vec![0u8; capacity];
    let mut dest_len = capacity as u32;
    let ret = buff_to_buff_decompress(&mut dest, &mut dest_len, stream, 0, 0);
    (ret, if ret == BZ_OK { dest_len as usize } else { 0 })
}

/// Streaming decompression that keeps what it gets: the final code and every byte decoded before it.
/// `BZ_OK` as the final code means the input ran out in the middle of the stream.
fn salvage(stream: &[u8]) -> (i32, Vec<u8>) {
    let mut decoder = Decompress::new(0, 0).expect("valid parameters");
    let mut out = Vec::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut pos = 0;
    loop {
        let step = decoder.decompress(&stream[pos..], &mut buf);
        pos += step.consumed;
        out.extend_from_slice(&buf[..step.produced]);
        if step.ret != BZ_OK || (step.consumed == 0 && step.produced == 0) {
            return (step.ret, out);
        }
    }
}

fn demo() {
    // 250 kB at block size 1: three blocks, each with its own CRC.
    let original: Vec<u8> = (0..250_000u32)
        .flat_map(|i| format!("{} ", i % 977).into_bytes())
        .take(250_000)
        .collect();
    let mut stream = vec![0u8; original.len() + original.len() / 100 + 600];
    let mut len = stream.len() as u32;
    assert_eq!(
        buff_to_buff_compress(&mut stream, &mut len, &original, 1, 0, 0),
        BZ_OK
    );
    stream.truncate(len as usize);
    let capacity = original.len();
    println!("{} bytes compressed to {}\n", original.len(), stream.len());

    let (ret, n) = one_shot(&stream, capacity);
    println!("intact:                 {} ({n} bytes)", name(ret));
    assert_eq!((ret, n), (BZ_OK, original.len()));

    let (ret, _) = one_shot(&stream[..stream.len() / 2], capacity);
    println!("cut in half:            {}", name(ret));
    assert_eq!(ret, BZ_UNEXPECTED_EOF);

    let mut bad = stream.clone();
    bad[0] = b'P';
    let (ret, _) = one_shot(&bad, capacity);
    println!("wrong first byte:       {}", name(ret));
    assert_eq!(ret, BZ_DATA_ERROR_MAGIC);

    let (ret, _) = one_shot(b"this is plain text, not bzip2", capacity);
    println!("plain text:             {}", name(ret));
    assert_eq!(ret, BZ_DATA_ERROR_MAGIC);

    let mut bad = stream.clone();
    bad[10] ^= 0x01; // bytes 10..14 hold the CRC of the first block
    let (ret, _) = one_shot(&bad, capacity);
    println!("first block's CRC:      {}", name(ret));
    assert_eq!(ret, BZ_DATA_ERROR);

    let mut bad = stream.clone();
    let middle = bad.len() / 2;
    bad[middle] ^= 0x10;
    let (ret, _) = one_shot(&bad, capacity);
    println!("one bit in the middle:  {}", name(ret));
    assert!(ret == BZ_DATA_ERROR || ret == BZ_OUTBUFF_FULL);

    let (ret, _) = one_shot(&stream, capacity - 1);
    println!("buffer one byte short:  {}", name(ret));
    assert_eq!(ret, BZ_OUTBUFF_FULL);

    // The streaming decoder hands out each block as it is decoded, so the blocks before the damage survive.
    // A block's CRC is checked after its bytes were handed out: on an error, distrust the tail.
    let (ret, salvaged) = salvage(&bad);
    let good = salvaged
        .iter()
        .zip(&original)
        .take_while(|(a, b)| a == b)
        .count();
    println!("\nstreaming over the bit-flipped stream: {}", name(ret));
    println!(
        "{} bytes came out before the error, the first {good} of them correct",
        salvaged.len()
    );
    assert!(ret < 0 && good > 0);
}

fn main() {
    let Some(path) = std::env::args().nth(1) else {
        demo();
        return;
    };
    let stream = std::fs::read(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    match salvage(&stream) {
        (BZ_STREAM_END, out) => println!("{path}: ok, {} bytes in the first stream", out.len()),
        (BZ_OK, out) => println!("{path}: truncated, {} bytes recovered", out.len()),
        (code, out) => {
            println!(
                "{path}: {}, {} bytes came out before the error",
                name(code),
                out.len()
            );
            std::process::exit(2);
        }
    }
}
