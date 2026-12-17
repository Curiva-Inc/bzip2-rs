//! Self-contained tests of the public API: compress with the port, decompress with the port, check the result.
//!
//! These need no C oracle and no test corpus, so they run in a bare `cargo test -p curiva-bzip2`. They do not show
//! exactness with the C library (that is `bzip2-difftest`'s job); they show that the documented entry points
//! work together, that every way of feeding the streaming API gives the same bytes, and that damaged input is
//! reported with the right `BZ_*` code instead of a panic.

use bzip2::file::{bzopen_with, BzFile, Stdio};
use bzip2::{
    buff_to_buff_compress, buff_to_buff_decompress, lib_version, Compress, Decompress,
    BZ_DATA_ERROR, BZ_DATA_ERROR_MAGIC, BZ_FINISH, BZ_FINISH_OK, BZ_FLUSH, BZ_FLUSH_OK, BZ_OK,
    BZ_OUTBUFF_FULL, BZ_PARAM_ERROR, BZ_RUN, BZ_RUN_OK, BZ_SEQUENCE_ERROR, BZ_STREAM_END,
    BZ_UNEXPECTED_EOF,
};

// ---- test data ----

fn rng(seed: u32) -> impl FnMut() -> u32 {
    let mut x = seed.wrapping_mul(2654435761).wrapping_add(0x9E37_79B9) | 1;
    move || {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        x
    }
}

/// Uniform random bytes: incompressible.
fn random(n: usize, seed: u32) -> Vec<u8> {
    let mut next = rng(seed);
    (0..n).map(|_| (next() >> 24) as u8).collect()
}

/// Random bytes in which no two neighbours are equal. bzip2's first stage (run-length coding of runs of 4 or
/// more) leaves such data unchanged, so the number of bytes that go into each block is known exactly.
fn no_runs(n: usize, seed: u32) -> Vec<u8> {
    let mut next = rng(seed);
    let mut prev = 0u8;
    (0..n)
        .map(|_| {
            let mut b = (next() >> 24) as u8;
            if b == prev {
                b = b.wrapping_add(1);
            }
            prev = b;
            b
        })
        .collect()
}

/// English-like text: compresses well, has long repeats.
fn text(n: usize, seed: u32) -> Vec<u8> {
    const WORDS: &[&str] = &[
        "block",
        "sorting",
        "the",
        "quick",
        "brown",
        "fox",
        "huffman",
        "burrows",
        "wheeler",
        "of",
        "and",
        "a",
        "stream",
        "compressor",
        "lazy",
        "dog",
        "\n",
    ];
    let mut next = rng(seed);
    let mut out = Vec::with_capacity(n + 16);
    while out.len() < n {
        out.extend_from_slice(WORDS[next() as usize % WORDS.len()].as_bytes());
        out.push(b' ');
    }
    out.truncate(n);
    out
}

/// A mix of long runs, text and noise, so that every stage of the codec has work to do.
fn mixed(n: usize, seed: u32) -> Vec<u8> {
    let mut next = rng(seed);
    let mut out = Vec::with_capacity(n + 1024);
    while out.len() < n {
        match next() % 3 {
            0 => out.extend(std::iter::repeat_n(
                (next() >> 24) as u8,
                next() as usize % 600,
            )),
            1 => out.extend(text(next() as usize % 900, next())),
            _ => out.extend(random(next() as usize % 300, next())),
        }
    }
    out.truncate(n);
    out
}

// ---- helpers over the public API ----

/// The destination size the bzip2 manual guarantees to be enough: source + 1% + 600 bytes.
fn bound(n: usize) -> usize {
    n + n / 100 + 600
}

fn compress(src: &[u8], level: i32, work_factor: i32) -> Vec<u8> {
    let mut dest = vec![0u8; bound(src.len())];
    let mut n = dest.len() as u32;
    let ret = buff_to_buff_compress(&mut dest, &mut n, src, level, 0, work_factor);
    assert_eq!(
        ret, BZ_OK,
        "compress level {level} work factor {work_factor}"
    );
    dest.truncate(n as usize);
    dest
}

/// One-shot decompression into `cap` bytes: the output on `BZ_OK`, the `BZ_*` code otherwise.
fn decompress(z: &[u8], cap: usize, small: i32) -> Result<Vec<u8>, i32> {
    let mut dest = vec![0u8; cap];
    let mut n = cap as u32;
    match buff_to_buff_decompress(&mut dest, &mut n, z, small, 0) {
        BZ_OK => {
            dest.truncate(n as usize);
            Ok(dest)
        }
        e => Err(e),
    }
}

/// Checks `z` decompresses to `src` with the one-shot call, in normal and in small mode, into an exact-size
/// buffer.
fn assert_decodes_to(z: &[u8], src: &[u8]) {
    for small in [0, 1] {
        let out = decompress(z, src.len(), small).unwrap_or_else(|e| panic!("small={small}: {e}"));
        assert!(
            out == src,
            "small={small}: decompressed data differs ({} bytes)",
            src.len()
        );
    }
}

/// Streaming compression: input offered `in_chunk` bytes at a time, output space `out_chunk` bytes per call.
fn stream_compress(src: &[u8], level: i32, in_chunk: usize, out_chunk: usize) -> Vec<u8> {
    let mut c = Compress::new(level, 0, 0).unwrap();
    let mut buf = vec![0u8; out_chunk];
    let mut out = Vec::new();
    for chunk in src.chunks(in_chunk) {
        let mut pos = 0;
        while pos < chunk.len() {
            let step = c.compress(&chunk[pos..], &mut buf, BZ_RUN);
            assert_eq!(step.ret, BZ_RUN_OK);
            assert!(
                step.consumed + step.produced > 0,
                "BZ_RUN_OK without progress"
            );
            pos += step.consumed;
            out.extend_from_slice(&buf[..step.produced]);
        }
    }
    loop {
        let step = c.compress(&[], &mut buf, BZ_FINISH);
        out.extend_from_slice(&buf[..step.produced]);
        match step.ret {
            BZ_STREAM_END => break,
            BZ_FINISH_OK => assert!(step.produced > 0, "BZ_FINISH_OK without output"),
            e => panic!("finish returned {e}"),
        }
    }
    assert_eq!(c.total_in(), src.len() as u64);
    assert_eq!(c.total_out(), out.len() as u64);
    out
}

struct Decoded {
    /// `BZ_STREAM_END`, an error code, or `BZ_OK` when the input ran out before the end of the stream.
    ret: i32,
    out: Vec<u8>,
    consumed: usize,
}

/// Streaming decompression of one stream, with the given input and output chunk sizes.
fn stream_decompress(z: &[u8], small: i32, in_chunk: usize, out_chunk: usize) -> Decoded {
    let mut d = Decompress::new(0, small).unwrap();
    let mut buf = vec![0u8; out_chunk];
    let mut out = Vec::new();
    let mut pos = 0;
    loop {
        let end = z.len().min(pos + in_chunk);
        let step = d.decompress(&z[pos..end], &mut buf);
        pos += step.consumed;
        out.extend_from_slice(&buf[..step.produced]);
        assert_eq!(d.total_in(), pos as u64);
        assert_eq!(d.total_out(), out.len() as u64);
        if step.ret != BZ_OK || (step.consumed == 0 && step.produced == 0) {
            assert!(
                step.ret != BZ_OK || pos == z.len(),
                "stalled with input left"
            );
            return Decoded {
                ret: step.ret,
                out,
                consumed: pos,
            };
        }
    }
}

/// Number of compressed blocks in a stream: occurrences of the 48-bit block header 0x314159265359 at any bit
/// offset (blocks are not byte aligned).
fn count_blocks(z: &[u8]) -> usize {
    const MAGIC: u64 = 0x3141_5926_5359;
    let mut window = 0u64;
    let mut n = 0;
    for &byte in z {
        for bit in (0..8).rev() {
            window = ((window << 1) | u64::from((byte >> bit) & 1)) & 0xFFFF_FFFF_FFFF;
            n += usize::from(window == MAGIC);
        }
    }
    n
}

/// The block size of a level in bytes (`nblockMAX` of the C): a block is closed when it holds this many.
fn block_capacity(level: i32) -> usize {
    100_000 * level as usize - 19
}

/// Blocks the one-shot call makes from `n` run-free bytes. The run-length stage always holds the latest byte
/// back, and at the end of the input that byte is added to the open block even when the block is full, so the
/// last block can hold `block_capacity + 1` bytes.
fn one_shot_blocks(n: usize, level: i32) -> usize {
    n.saturating_sub(1).div_ceil(block_capacity(level))
}

/// Blocks made when the same bytes arrive through `BZ_RUN` calls and the stream is then finished without
/// further input: a full block is closed as soon as it is full, and the byte held back opens a new one.
fn streamed_blocks(n: usize, level: i32) -> usize {
    n.div_ceil(block_capacity(level))
}

const ERRORS_FOR_DAMAGE: [i32; 4] = [
    BZ_DATA_ERROR,
    BZ_DATA_ERROR_MAGIC,
    BZ_UNEXPECTED_EOF,
    BZ_OUTBUFF_FULL,
];

// ---- one-shot buffer API ----

#[test]
fn empty_input_gives_the_fixed_14_byte_stream() {
    for level in 1..=9 {
        let z = compress(&[], level, 0);
        // "BZh" + level, the end-of-stream marker 0x177245385090, and a combined CRC of zero.
        let mut expected = b"BZh0\x17\x72\x45\x38\x50\x90\0\0\0\0".to_vec();
        expected[3] = b'0' + level as u8;
        assert_eq!(z, expected);
        assert_eq!(count_blocks(&z), 0);
        assert_decodes_to(&z, &[]);
        // No output space at all is still enough for an empty stream.
        assert_eq!(decompress(&z, 0, 0), Ok(vec![]));
    }
}

#[test]
fn one_byte_inputs() {
    for byte in [0u8, 1, b'a', 0x7f, 0x80, 0xff] {
        let z = compress(&[byte], 9, 0);
        assert_eq!(&z[..4], b"BZh9");
        assert_eq!(count_blocks(&z), 1);
        assert_decodes_to(&z, &[byte]);
    }
    // Different bytes must give different streams.
    assert_ne!(compress(b"a", 9, 0), compress(b"b", 9, 0));
}

#[test]
fn run_lengths_around_the_rle_limits() {
    // The first stage codes runs of 4..=255 equal bytes as 4 bytes plus a count, so the interesting lengths are
    // around 4 and around 255.
    for len in [
        2usize, 3, 4, 5, 6, 254, 255, 256, 257, 258, 259, 260, 510, 511, 1000,
    ] {
        let mut src = vec![b'x'; len];
        assert_decodes_to(&compress(&src, 1, 0), &src);
        src.push(b'y');
        src.extend(std::iter::repeat_n(b'z', len));
        assert_decodes_to(&compress(&src, 1, 0), &src);
    }
    let all_bytes: Vec<u8> = (0..=255u8).collect();
    assert_decodes_to(&compress(&all_bytes, 1, 0), &all_bytes);
}

#[test]
fn repetitive_data_shrinks_and_random_data_stays_within_the_documented_bound() {
    let zeros = vec![0u8; 1_000_000];
    let z = compress(&zeros, 9, 0);
    assert!(
        z.len() < 100,
        "1 MB of zeros compressed to {} bytes",
        z.len()
    );
    assert_decodes_to(&z, &zeros);

    let words = text(400_000, 1);
    let z = compress(&words, 9, 0);
    assert!(
        z.len() < words.len() / 3,
        "text compressed to {} of {}",
        z.len(),
        words.len()
    );
    assert_decodes_to(&z, &words);

    let noise = random(400_000, 2);
    let z = compress(&noise, 9, 0);
    assert!(z.len() > noise.len(), "random data cannot shrink");
    assert!(z.len() <= bound(noise.len()));
    assert_decodes_to(&z, &noise);
}

#[test]
fn every_block_size_roundtrips_and_splits_blocks_where_expected() {
    let src = no_runs(950_000, 3);
    let mut sizes = Vec::new();
    for level in 1..=9 {
        let z = compress(&src, level, 0);
        assert_eq!(&z[..3], b"BZh");
        assert_eq!(
            z[3],
            b'0' + level as u8,
            "the header records the block size"
        );
        assert_eq!(
            count_blocks(&z),
            one_shot_blocks(src.len(), level),
            "level {level}"
        );
        assert_decodes_to(&z, &src);
        sizes.push(z.len());
    }
    // Compressible data: a larger block never does worse here, and level 9 beats level 1.
    let words = text(950_000, 4);
    let z1 = compress(&words, 1, 0);
    let z9 = compress(&words, 9, 0);
    assert!(
        z9.len() < z1.len(),
        "level 9 {} vs level 1 {}",
        z9.len(),
        z1.len()
    );
    assert_decodes_to(&z1, &words);
    assert_decodes_to(&z9, &words);
}

#[test]
fn inputs_around_the_block_boundary() {
    for level in [1, 2] {
        let cap = block_capacity(level);
        let src = no_runs(2 * cap + 3, 5 + level as u32);
        for len in [
            cap - 1,
            cap,
            cap + 1,
            cap + 2,
            2 * cap - 1,
            2 * cap,
            2 * cap + 1,
            2 * cap + 2,
        ] {
            let src = &src[..len];
            let z = compress(src, level, 0);
            assert_eq!(
                count_blocks(&z),
                one_shot_blocks(len, level),
                "level {level}, {len} bytes"
            );
            assert_decodes_to(&z, src);

            // Fed through BZ_RUN, the split is the same for every chunking ...
            let streamed = stream_compress(src, level, 4099, 811);
            assert_eq!(
                count_blocks(&streamed),
                streamed_blocks(len, level),
                "level {level}, {len} bytes"
            );
            assert!(stream_compress(src, level, 1, 1 << 20) == streamed);
            assert!(stream_compress(src, level, len, 3) == streamed);
            assert_decodes_to(&streamed, src);
            // ... and equal to the one-shot result, except when the input ends exactly one byte after a
            // block has filled up: then BZ_RUN has already closed the full block (and puts the last byte in a
            // block of its own), while the one-shot call still adds that byte to it. Both are valid streams
            // of the same data; libbz2 behaves the same way.
            let one_byte_over = len % cap == 1;
            assert_eq!(streamed == z, !one_byte_over, "level {level}, {len} bytes");
            assert_eq!(
                count_blocks(&streamed),
                count_blocks(&z) + usize::from(one_byte_over)
            );
        }
    }
    // Sizes around the nominal 100 kB too, with data that does contain runs.
    let src = mixed(200_100, 7);
    for len in [
        99_980, 99_981, 99_982, 100_000, 100_001, 199_999, 200_000, 200_001,
    ] {
        assert_decodes_to(&compress(&src[..len], 1, 0), &src[..len]);
    }
}

#[test]
fn work_factors() {
    // Highly repetitive data is what makes the main sort give up and fall back at a low work factor.
    let mut src = b"abcabcabd".repeat(20_000);
    src.extend(mixed(60_000, 8));
    src.extend(vec![b'q'; 30_000]);
    let default = compress(&src, 2, 30);
    assert!(
        compress(&src, 2, 0) == default,
        "work factor 0 means the default, 30"
    );
    for work_factor in [1, 2, 5, 29, 31, 100, 249, 250] {
        let z = compress(&src, 2, work_factor);
        assert_decodes_to(&z, &src);
        assert_eq!(count_blocks(&z), count_blocks(&default));
    }
}

#[test]
fn small_mode_gives_the_same_bytes_and_the_same_end() {
    for (src, level) in [
        (mixed(250_000, 9), 1),
        (text(120_000, 10), 9),
        (random(5_000, 11), 5),
    ] {
        let z = compress(&src, level, 0);
        assert_eq!(decompress(&z, src.len(), 0), decompress(&z, src.len(), 1));
        let (normal, small) = (
            stream_decompress(&z, 0, 997, 1009),
            stream_decompress(&z, 1, 997, 1009),
        );
        assert_eq!((normal.ret, small.ret), (BZ_STREAM_END, BZ_STREAM_END));
        assert_eq!(normal.consumed, small.consumed);
        assert!(normal.out == src && small.out == src);
    }
}

#[test]
fn output_buffer_too_small() {
    let src = text(20_000, 12);
    let z = compress(&src, 9, 0);

    // Compression into too little space.
    for cap in [0, 1, 13, z.len() - 1] {
        let mut dest = vec![0u8; cap];
        let mut n = cap as u32;
        assert_eq!(
            buff_to_buff_compress(&mut dest, &mut n, &src, 9, 0, 0),
            BZ_OUTBUFF_FULL,
            "cap {cap}"
        );
    }
    // Exactly enough is enough.
    let mut dest = vec![0u8; z.len()];
    let mut n = dest.len() as u32;
    assert_eq!(
        buff_to_buff_compress(&mut dest, &mut n, &src, 9, 0, 0),
        BZ_OK
    );
    assert!(dest == z);

    // Decompression into too little space.
    for cap in [0, 1, src.len() - 1] {
        assert_eq!(decompress(&z, cap, 0), Err(BZ_OUTBUFF_FULL), "cap {cap}");
        assert_eq!(decompress(&z, cap, 1), Err(BZ_OUTBUFF_FULL), "cap {cap}");
    }
    // `dest_len` reports the real size when the buffer is larger than needed.
    assert_eq!(
        decompress(&z, src.len() + 1000, 0).map(|v| v.len()),
        Ok(src.len())
    );
    // A `dest_len` below the slice length limits the output to `dest_len`.
    let mut dest = vec![0u8; src.len()];
    let mut n = 100u32;
    assert_eq!(
        buff_to_buff_decompress(&mut dest, &mut n, &z, 0, 0),
        BZ_OUTBUFF_FULL
    );
}

#[test]
fn parameter_errors() {
    assert_eq!(lib_version(), "1.0.8, 13-Jul-2019");

    for (level, work_factor) in [(0, 30), (10, 30), (-1, 30), (9, -1), (9, 251)] {
        assert_eq!(
            Compress::new(level, 0, work_factor).err(),
            Some(BZ_PARAM_ERROR)
        );
        let mut dest = [0u8; 700];
        let mut n = 700u32;
        assert_eq!(
            buff_to_buff_compress(&mut dest, &mut n, b"abc", level, 0, work_factor),
            BZ_PARAM_ERROR
        );
    }
    for (verbosity, small) in [(0, 2), (0, -1), (5, 0), (-1, 0)] {
        assert_eq!(
            Decompress::new(verbosity, small).err(),
            Some(BZ_PARAM_ERROR)
        );
        let mut dest = [0u8; 700];
        let mut n = 700u32;
        let z = compress(b"abc", 9, 0);
        assert_eq!(
            buff_to_buff_decompress(&mut dest, &mut n, &z, small, verbosity),
            BZ_PARAM_ERROR
        );
    }
    // The buffer call checks the verbosity, as in C.
    let mut dest = [0u8; 700];
    let mut n = 700u32;
    assert_eq!(
        buff_to_buff_compress(&mut dest, &mut n, b"abc", 9, 5, 0),
        BZ_PARAM_ERROR
    );
    // Every valid combination of the limits is accepted.
    for (level, work_factor) in [(1, 0), (9, 250), (1, 250), (9, 0)] {
        assert!(Compress::new(level, 0, work_factor).is_ok());
    }
}

// ---- streaming API ----

#[test]
fn streaming_compress_equals_one_shot_for_every_chunking() {
    // More than one block at level 1, so that chunk edges fall on, before and after a block boundary. (The one
    // input length for which the two differ is in `inputs_around_the_block_boundary`.)
    let src = mixed(260_000, 13);
    let expected = compress(&src, 1, 0);
    assert!(count_blocks(&expected) >= 2);
    for in_chunk in [1, 2, 3, 7, 13, 255, 256, 4096, 65_537, 99_981, src.len()] {
        for out_chunk in [1, 5, 4096, bound(src.len())] {
            let z = stream_compress(&src, 1, in_chunk, out_chunk);
            assert!(
                z == expected,
                "input chunks of {in_chunk}, output chunks of {out_chunk}"
            );
        }
    }
    // Chunk sizes that change from call to call.
    let mut next = rng(14);
    let mut c = Compress::new(1, 0, 0).unwrap();
    let mut z = Vec::new();
    let mut pos = 0;
    while pos < src.len() {
        let end = src.len().min(pos + next() as usize % 5000);
        let mut buf = vec![0u8; 1 + next() as usize % 3000];
        if end == pos {
            continue;
        }
        let step = c.compress(&src[pos..end], &mut buf, BZ_RUN);
        assert_eq!(step.ret, BZ_RUN_OK);
        pos += step.consumed;
        z.extend_from_slice(&buf[..step.produced]);
    }
    loop {
        let mut buf = vec![0u8; 1 + next() as usize % 3000];
        let step = c.compress(&[], &mut buf, BZ_FINISH);
        z.extend_from_slice(&buf[..step.produced]);
        if step.ret == BZ_STREAM_END {
            break;
        }
        assert_eq!(step.ret, BZ_FINISH_OK);
    }
    assert!(z == expected);
}

#[test]
fn streaming_compress_of_small_inputs_equals_one_shot() {
    for len in [0usize, 1, 2, 3, 4, 5, 255, 256, 257, 1000] {
        let src = mixed(len, 15 + len as u32);
        let expected = compress(&src, 9, 0);
        for (in_chunk, out_chunk) in [(1, 1), (1, 4096), (3, 2), (4096, 1)] {
            assert!(
                stream_compress(&src, 9, in_chunk, out_chunk) == expected,
                "{len} bytes"
            );
        }
    }
}

#[test]
fn finish_with_all_the_input_in_one_call_equals_one_shot() {
    let src = mixed(150_000, 16);
    let expected = compress(&src, 3, 0);
    let mut c = Compress::new(3, 0, 0).unwrap();
    let mut out = vec![0u8; bound(src.len())];
    let step = c.compress(&src, &mut out, BZ_FINISH);
    assert_eq!((step.ret, step.consumed), (BZ_STREAM_END, src.len()));
    assert!(out[..step.produced] == expected[..]);
}

#[test]
fn streaming_decompress_equals_one_shot_for_every_chunking() {
    let src = mixed(260_000, 17);
    let z = compress(&src, 1, 0);
    for small in [0, 1] {
        for in_chunk in [1, 2, 3, 7, 13, 4096, 65_537, z.len()] {
            for out_chunk in [1, 5, 4096, src.len() + 10] {
                if in_chunk == 1 && out_chunk == 1 && small == 1 {
                    continue; // covered by the other three corners; keeps the test fast
                }
                let d = stream_decompress(&z, small, in_chunk, out_chunk);
                assert_eq!(
                    d.ret, BZ_STREAM_END,
                    "in {in_chunk} out {out_chunk} small {small}"
                );
                assert_eq!(d.consumed, z.len());
                assert!(d.out == src, "in {in_chunk} out {out_chunk} small {small}");
            }
        }
    }
}

/// Runs `action` (BZ_FLUSH or BZ_FINISH) over `input` until it completes, through a small output window.
fn drive(c: &mut Compress, input: &[u8], action: i32, z: &mut Vec<u8>) -> usize {
    let (pending, done) = if action == BZ_FLUSH {
        (BZ_FLUSH_OK, BZ_RUN_OK)
    } else {
        (BZ_FINISH_OK, BZ_STREAM_END)
    };
    let mut buf = [0u8; 300];
    let (mut pos, mut calls) = (0, 0);
    loop {
        let step = c.compress(&input[pos..], &mut buf, action);
        pos += step.consumed;
        z.extend_from_slice(&buf[..step.produced]);
        calls += 1;
        if step.ret == done {
            assert_eq!(pos, input.len());
            return calls;
        }
        assert_eq!(step.ret, pending);
        // While a flush or finish is in progress, any other action is a sequence error and changes nothing.
        for other in [BZ_RUN, BZ_FLUSH, BZ_FINISH] {
            if other != action {
                let wrong = c.compress(&input[pos..], &mut buf, other);
                assert_eq!(
                    (wrong.ret, wrong.consumed, wrong.produced),
                    (BZ_SEQUENCE_ERROR, 0, 0)
                );
            }
        }
    }
}

#[test]
fn flush_ends_the_block_and_the_stream_stays_valid() {
    let (a, b, c_part) = (text(30_000, 18), mixed(40_000, 19), random(9_000, 20));
    let mut c = Compress::new(9, 0, 0).unwrap();
    let mut z = Vec::new();

    let mut buf = [0u8; 300];
    let mut pos = 0;
    while pos < a.len() {
        let step = c.compress(&a[pos..], &mut buf, BZ_RUN);
        assert_eq!(
            (step.ret, step.produced),
            (BZ_RUN_OK, 0),
            "the block is still being collected"
        );
        pos += step.consumed;
    }
    // BZ_FLUSH returns BZ_FLUSH_OK while output is pending and BZ_RUN_OK when the flush is complete.
    let calls = drive(&mut c, &[], BZ_FLUSH, &mut z);
    assert!(
        calls > 1,
        "a 300 byte window cannot take the block in one call"
    );
    assert_eq!(count_blocks(&z), 1);
    assert_eq!(c.total_out(), z.len() as u64);

    // The decoder accepts all of it and waits for more. It may not be able to give the block back yet: the
    // compressor keeps the last 0..=7 bits of a flushed block until more output follows, as libbz2 does.
    let so_far = stream_decompress(&z, 0, 4096, 4096);
    assert_eq!((so_far.ret, so_far.consumed), (BZ_OK, z.len()));
    assert!(so_far.out.is_empty() || so_far.out == a);

    // A second flush with nothing new writes nothing.
    let step = c.compress(&[], &mut buf, BZ_FLUSH);
    assert_eq!((step.ret, step.produced), (BZ_RUN_OK, 0));

    // Input can be handed over together with the BZ_FLUSH. Once the next block has started, the one before
    // it is complete in the output and decodes.
    drive(&mut c, &b, BZ_FLUSH, &mut z);
    assert_eq!(count_blocks(&z), 2);
    let so_far = stream_decompress(&z, 0, 4096, 4096);
    assert_eq!((so_far.ret, so_far.consumed), (BZ_OK, z.len()));
    assert!(so_far.out == a || so_far.out == [&a[..], &b[..]].concat());

    // And with the BZ_FINISH.
    drive(&mut c, &c_part, BZ_FINISH, &mut z);
    let whole = [a, b, c_part].concat();
    assert_decodes_to(&z, &whole);
    assert_eq!(
        (c.total_in(), c.total_out()),
        (whole.len() as u64, z.len() as u64)
    );
    // Each flush ended a block early, so the stream has more blocks than the unflushed one and differs.
    let unflushed = compress(&whole, 9, 0);
    assert_eq!((count_blocks(&unflushed), count_blocks(&z)), (1, 3));
    assert!(z != unflushed);
}

#[test]
fn flush_after_every_chunk_still_roundtrips() {
    let src = mixed(50_000, 20);
    let mut c = Compress::new(1, 0, 0).unwrap();
    let mut z = Vec::new();
    let mut chunks = 0;
    let mut before_this_chunk = 0;
    for chunk in src.chunks(3_333) {
        chunks += 1;
        drive(&mut c, chunk, BZ_FLUSH, &mut z);
        assert_eq!(count_blocks(&z), chunks, "one block per flush");
        // Everything up to the previous flush decodes; the chunk just flushed may still miss its last bits.
        let d = stream_decompress(&z, 0, 1000, 1000);
        assert_eq!(d.ret, BZ_OK);
        let all = c.total_in() as usize;
        assert!(
            d.out.len() == before_this_chunk || d.out.len() == all,
            "{} decoded",
            d.out.len()
        );
        assert!(src.starts_with(&d.out));
        before_this_chunk = all;
    }
    drive(&mut c, &[], BZ_FINISH, &mut z);
    assert_eq!(count_blocks(&z), chunks);
    assert_decodes_to(&z, &src);
}

#[test]
fn finish_sequences_and_misuse() {
    let src = text(10_000, 21);
    let expected = compress(&src, 9, 0);
    let mut c = Compress::new(9, 0, 0).unwrap();
    let mut one = [0u8; 1];
    let mut z = Vec::new();

    // BZ_RUN with nothing to do cannot make progress: BZ_PARAM_ERROR, as in C. So is an unknown action.
    assert_eq!(c.compress(&[], &mut one, BZ_RUN).ret, BZ_PARAM_ERROR);
    assert_eq!(c.compress(&src, &mut one, 3).ret, BZ_PARAM_ERROR);
    assert_eq!(c.compress(&src, &mut one, -1).ret, BZ_PARAM_ERROR);
    assert_eq!(c.total_in(), 0);

    // Finish through a one-byte output window: BZ_FINISH_OK until the last byte is out.
    let first = c.compress(&src, &mut one, BZ_FINISH);
    assert_eq!((first.ret, first.consumed), (BZ_FINISH_OK, src.len()));
    z.extend_from_slice(&one[..first.produced]);
    // While finishing: other actions, or more input than announced, are sequence errors and change nothing.
    assert_eq!(c.compress(&[], &mut one, BZ_RUN).ret, BZ_SEQUENCE_ERROR);
    assert_eq!(c.compress(&[], &mut one, BZ_FLUSH).ret, BZ_SEQUENCE_ERROR);
    let extra = c.compress(b"more", &mut one, BZ_FINISH);
    assert_eq!(
        (extra.ret, extra.consumed, extra.produced),
        (BZ_SEQUENCE_ERROR, 0, 0)
    );
    let mut calls = 0;
    loop {
        let step = c.compress(&[], &mut one, BZ_FINISH);
        z.extend_from_slice(&one[..step.produced]);
        calls += 1;
        if step.ret == BZ_STREAM_END {
            break;
        }
        assert_eq!((step.ret, step.produced), (BZ_FINISH_OK, 1));
    }
    assert!(calls >= expected.len() - 1);
    assert!(z == expected);
    assert_eq!(
        (c.total_in(), c.total_out()),
        (src.len() as u64, z.len() as u64)
    );
    assert_eq!(
        (c.total_in_hi32(), c.total_in_lo32()),
        (0, src.len() as u32)
    );
    assert_eq!(
        (c.total_out_hi32(), c.total_out_lo32()),
        (0, z.len() as u32)
    );

    // After the end the stream is idle: every action is a sequence error.
    let mut big = [0u8; 64];
    for action in [BZ_RUN, BZ_FLUSH, BZ_FINISH] {
        let step = c.compress(b"abc", &mut big, action);
        assert_eq!(
            (step.ret, step.consumed, step.produced),
            (BZ_SEQUENCE_ERROR, 0, 0)
        );
    }
}

#[test]
fn decompress_after_the_end_is_a_sequence_error() {
    let z = compress(b"hello hello hello", 9, 0);
    let mut d = Decompress::new(0, 0).unwrap();
    let mut out = [0u8; 64];
    let step = d.decompress(&z, &mut out);
    assert_eq!(
        (step.ret, step.consumed, step.produced),
        (BZ_STREAM_END, z.len(), 17)
    );
    assert_eq!(&out[..17], b"hello hello hello");
    assert_eq!((d.total_in_lo32(), d.total_in_hi32()), (z.len() as u32, 0));
    assert_eq!((d.total_out_lo32(), d.total_out_hi32()), (17, 0));
    let again = d.decompress(&z, &mut out);
    assert_eq!(
        (again.ret, again.consumed, again.produced),
        (BZ_SEQUENCE_ERROR, 0, 0)
    );
}

#[test]
fn decompress_with_no_input_or_no_output_space_waits() {
    let src = text(5_000, 22);
    let z = compress(&src, 9, 0);
    let mut d = Decompress::new(0, 0).unwrap();
    let mut out = vec![0u8; src.len()];
    // No input: nothing happens, no error.
    let step = d.decompress(&[], &mut out);
    assert_eq!((step.ret, step.consumed, step.produced), (BZ_OK, 0, 0));
    // No output space: the block is read but nothing is written.
    let step = d.decompress(&z, &mut []);
    assert_eq!((step.ret, step.produced), (BZ_OK, 0));
    let rest = d.decompress(&z[step.consumed..], &mut out);
    assert_eq!((rest.ret, rest.produced), (BZ_STREAM_END, src.len()));
    assert_eq!(step.consumed + rest.consumed, z.len());
    assert!(out == src);
}

// ---- concatenated streams ----

#[test]
fn concatenated_streams_decode_one_after_the_other() {
    let parts = [
        text(30_000, 23),
        Vec::new(),
        random(2_000, 24),
        mixed(120_000, 25),
    ];
    let streams: Vec<Vec<u8>> = parts
        .iter()
        .zip([9, 1, 5, 1])
        .map(|(p, level)| compress(p, level, 0))
        .collect();
    let mut all = streams.concat();
    all.extend_from_slice(b"trailing bytes that are not bzip2");

    // A decompressor stops at the end of its stream and reports exactly how much input belonged to it; the
    // caller starts a new one on the rest.
    for (in_chunk, out_chunk) in [(1, 4096), (977, 1), (all.len(), 200_000)] {
        let mut pos = 0;
        for (part, stream) in parts.iter().zip(&streams) {
            let d = stream_decompress(&all[pos..], 0, in_chunk, out_chunk);
            assert_eq!(d.ret, BZ_STREAM_END);
            assert_eq!(
                d.consumed,
                stream.len(),
                "bytes after the stream end must not be consumed"
            );
            assert!(d.out == *part);
            pos += d.consumed;
        }
        // What follows the last stream is not a bzip2 stream.
        assert_eq!(
            stream_decompress(&all[pos..], 0, in_chunk, out_chunk).ret,
            BZ_DATA_ERROR_MAGIC
        );
    }

    // The one-shot call decodes the first stream and ignores what follows it, as in C.
    assert!(decompress(&all, parts[0].len(), 0).as_deref() == Ok(&parts[0][..]));
}

// ---- damaged input ----

#[test]
fn truncated_input_is_unexpected_eof_at_every_length() {
    let cases = [
        (Vec::new(), 9),
        (b"a".to_vec(), 9),
        (text(3_000, 26), 9),
        (random(700, 27), 1),
        (mixed(230_000, 28), 1), // three blocks
    ];
    for (src, level) in cases {
        let z = compress(&src, level, 0);
        // Every prefix of a short stream; for the long one, every prefix near both ends and a sample between.
        let cuts: Vec<usize> = (0..z.len())
            .filter(|&n| n < 600 || n + 600 > z.len() || n % 487 == 0)
            .collect();
        for cut in cuts {
            for small in [0, 1] {
                assert_eq!(
                    decompress(&z[..cut], src.len() + 1, small),
                    Err(BZ_UNEXPECTED_EOF),
                    "{} of {} bytes, small={small}",
                    cut,
                    z.len()
                );
            }
            // The streaming call never claims the end and never emits a wrong byte.
            let d = stream_decompress(&z[..cut], 0, 4096, 4096);
            assert_eq!(d.ret, BZ_OK, "{cut} of {} bytes", z.len());
            assert_eq!(d.consumed, cut);
            assert!(
                src.starts_with(&d.out),
                "{cut} of {} bytes: output is not a prefix",
                z.len()
            );
        }
    }
}

#[test]
fn bad_magic_is_data_error_magic() {
    let src = text(2_000, 29);
    let z = compress(&src, 9, 0);
    let cap = src.len() + 1;

    // "BZh": any change to the three signature bytes.
    for i in 0..3 {
        for bit in 0..8 {
            let mut bad = z.clone();
            bad[i] ^= 1 << bit;
            assert_eq!(
                decompress(&bad, cap, 0),
                Err(BZ_DATA_ERROR_MAGIC),
                "byte {i} bit {bit}"
            );
            assert_eq!(
                decompress(&bad, cap, 1),
                Err(BZ_DATA_ERROR_MAGIC),
                "byte {i} bit {bit}"
            );
            assert_eq!(stream_decompress(&bad, 0, 1, 64).ret, BZ_DATA_ERROR_MAGIC);
        }
    }
    // The block-size digit must be '1'..='9'.
    for digit in [0u8, b'0', b'9' + 1, b'a', 0xff] {
        let mut bad = z.clone();
        bad[3] = digit;
        assert_eq!(
            decompress(&bad, cap, 0),
            Err(BZ_DATA_ERROR_MAGIC),
            "digit {digit:#x}"
        );
    }
    // Any valid digit is accepted when the block fits: the digit only sizes the decoder's buffers.
    for digit in b'1'..=b'9' {
        let mut other = z.clone();
        other[3] = digit;
        assert!(decompress(&other, cap, 0).as_deref() == Ok(&src[..]));
    }
    // Things that are not bzip2 at all.
    let gzip_like = [0x1fu8, 0x8b, 8, 0, 0, 0, 0, 0, 0, 3, 1, 2, 3, 4, 5, 6];
    for garbage in [
        &b"hello, world, this is plain text"[..],
        &[0u8; 64],
        &[0xffu8; 64],
        &gzip_like,
    ] {
        assert_eq!(decompress(garbage, 1000, 0), Err(BZ_DATA_ERROR_MAGIC));
        assert_eq!(decompress(garbage, 1000, 1), Err(BZ_DATA_ERROR_MAGIC));
    }
}

#[test]
fn bad_block_header_is_data_error() {
    let src = text(2_000, 30);
    let z = compress(&src, 9, 0);
    // Bytes 4..10 are the block header 0x314159265359 of the first block.
    assert_eq!(&z[4..10], &[0x31, 0x41, 0x59, 0x26, 0x53, 0x59]);
    for i in 4..10 {
        for bit in 0..8 {
            let mut bad = z.clone();
            bad[i] ^= 1 << bit;
            assert_eq!(
                decompress(&bad, src.len() + 1, 0),
                Err(BZ_DATA_ERROR),
                "byte {i} bit {bit}"
            );
            assert_eq!(
                decompress(&bad, src.len() + 1, 1),
                Err(BZ_DATA_ERROR),
                "byte {i} bit {bit}"
            );
        }
    }
    // A block larger than the header's block size allows is a data error too.
    let big = no_runs(150_000, 31);
    let mut z = compress(&big, 2, 0);
    assert_eq!(count_blocks(&z), 1);
    z[3] = b'1';
    assert_eq!(decompress(&z, big.len() + 1, 0), Err(BZ_DATA_ERROR));
    assert_eq!(decompress(&z, big.len() + 1, 1), Err(BZ_DATA_ERROR));
}

#[test]
fn bad_crc_is_data_error() {
    let src = text(2_000, 32);
    let z = compress(&src, 9, 0);
    let cap = src.len() + 1;

    // Bytes 10..14: the stored CRC of the first block.
    for bit in 0..32 {
        let mut bad = z.clone();
        bad[10 + bit / 8] ^= 1 << (bit % 8);
        assert_eq!(
            decompress(&bad, cap, 0),
            Err(BZ_DATA_ERROR),
            "block CRC bit {bit}"
        );
        assert_eq!(
            decompress(&bad, cap, 1),
            Err(BZ_DATA_ERROR),
            "block CRC bit {bit}"
        );
        // The streaming call has already handed out the block's bytes when it finds the mismatch.
        let d = stream_decompress(&bad, 0, 4096, 4096);
        assert_eq!(d.ret, BZ_DATA_ERROR);
        assert!(d.out == src);
    }
    // The combined CRC is the last 32 bits before 0..=7 bits of padding, so the third byte from the end lies
    // inside it whatever the padding is.
    for bit in 0..8 {
        let mut bad = z.clone();
        let i = bad.len() - 3;
        bad[i] ^= 1 << bit;
        assert_eq!(
            decompress(&bad, cap, 0),
            Err(BZ_DATA_ERROR),
            "combined CRC bit {bit}"
        );
        assert_eq!(
            decompress(&bad, cap, 1),
            Err(BZ_DATA_ERROR),
            "combined CRC bit {bit}"
        );
    }
    // In the stream of an empty input the combined CRC is bytes 10..14.
    let empty = compress(&[], 9, 0);
    for bit in 0..32 {
        let mut bad = empty.clone();
        bad[10 + bit / 8] ^= 1 << (bit % 8);
        assert_eq!(decompress(&bad, 10, 0), Err(BZ_DATA_ERROR));
    }
    // With two blocks the combined CRC is no longer equal to a block CRC; damage to it is a data error too.
    let two = no_runs(block_capacity(1) + 500, 33);
    let mut z2 = compress(&two, 1, 0);
    assert_eq!(count_blocks(&z2), 2);
    let i = z2.len() - 3;
    z2[i] ^= 0x10;
    assert_eq!(decompress(&z2, two.len() + 1, 0), Err(BZ_DATA_ERROR));
}

#[test]
fn every_single_bit_flip_is_reported_or_harmless() {
    for (src, level) in [
        (text(600, 34), 9),
        (random(200, 35), 1),
        (vec![7u8; 5_000], 4),
    ] {
        let z = compress(&src, level, 0);
        let cap = src.len() + 100;
        let (mut reported, mut harmless) = (0, 0);
        for bit in 0..z.len() * 8 {
            let mut bad = z.clone();
            bad[bit / 8] ^= 0x80 >> (bit % 8);
            let normal = decompress(&bad, cap, 0);
            assert_eq!(
                normal,
                decompress(&bad, cap, 1),
                "bit {bit}: small mode disagrees"
            );
            match normal {
                // Accepted: then the output must be the original (padding bits, a still-valid level digit,
                // parts of the coding tables that no symbol uses).
                Ok(out) => {
                    assert!(out == src, "bit {bit}: accepted with wrong output");
                    harmless += 1;
                }
                Err(e) => {
                    assert!(
                        ERRORS_FOR_DAMAGE.contains(&e),
                        "bit {bit}: unexpected code {e}"
                    );
                    reported += 1;
                }
            }
            // The streaming call, fed a byte at a time, agrees on whether the stream is good.
            let d = stream_decompress(&bad, 0, 1, 97);
            match normal_code(&bad, cap) {
                BZ_OK => assert_eq!(d.ret, BZ_STREAM_END, "bit {bit}"),
                BZ_UNEXPECTED_EOF => assert_eq!(d.ret, BZ_OK, "bit {bit}"),
                BZ_OUTBUFF_FULL => {}
                e => assert_eq!(d.ret, e, "bit {bit}"),
            }
        }
        // The level digit can change to another valid digit (2 of its 8 flips at most), and up to 7 padding
        // bits follow the combined CRC. Everything else that is accepted must be an unused table entry: rare.
        assert!(
            reported > harmless * 10,
            "{reported} reported, {harmless} harmless"
        );
        assert!(
            harmless >= 1,
            "a flip of the level digit to another valid digit is harmless"
        );
    }
}

fn normal_code(z: &[u8], cap: usize) -> i32 {
    decompress(z, cap, 0).err().unwrap_or(BZ_OK)
}

#[test]
fn random_garbage_after_a_valid_header_never_panics() {
    let mut next = rng(36);
    let mut codes = std::collections::BTreeSet::new();
    for round in 0..3_000 {
        let len = 1 + next() as usize % 300;
        let mut z = b"BZh9\x31\x41\x59\x26\x53\x59".to_vec();
        z.truncate(4 + next() as usize % 7);
        z.extend(random(len, 1000 + round));
        for small in [0, 1] {
            let e = decompress(&z, 100_000, small).expect_err("garbage accepted");
            assert!(ERRORS_FOR_DAMAGE.contains(&e), "round {round}: code {e}");
            codes.insert(e);
        }
    }
    assert!(
        codes.contains(&BZ_DATA_ERROR) && codes.contains(&BZ_UNEXPECTED_EOF),
        "{codes:?}"
    );
}

// ---- file API over a caller-supplied `Stdio` ----

/// An in-memory "FILE": the smallest useful implementation of the `Stdio` trait.
#[derive(Default)]
struct Mem {
    data: Vec<u8>,
    pos: usize,
}

impl Stdio for Mem {
    fn fread(&mut self, buf: &mut [u8]) -> usize {
        let n = buf.len().min(self.data.len() - self.pos);
        buf[..n].copy_from_slice(&self.data[self.pos..self.pos + n]);
        self.pos += n;
        n
    }
    fn fwrite(&mut self, buf: &[u8]) -> usize {
        self.data.extend_from_slice(buf);
        buf.len()
    }
    fn ferror(&self) -> bool {
        false
    }
    fn fflush(&mut self) -> bool {
        true
    }
    fn feof_peek(&mut self) -> bool {
        self.pos >= self.data.len()
    }
    fn is_std_stream(&self) -> bool {
        false
    }
    fn fclose(self) {}
}

#[test]
fn bzfile_over_an_in_memory_stdio() {
    let src = mixed(180_000, 37);
    let expected = compress(&src, 2, 0);

    // Write in odd-sized pieces; the file gets the same bytes as the one-shot call produces.
    let mut w = BzFile::write_open(Mem::default(), 2, 0, 0).ok().unwrap();
    for chunk in src.chunks(1_237) {
        assert_eq!(w.write(chunk), BZ_OK);
    }
    let (ret, n_in, n_out, file) = w.write_close64(false);
    let file = file.ok().expect("handle closed");
    assert_eq!(
        (ret, n_in, n_out),
        (BZ_OK, src.len() as u64, expected.len() as u64)
    );
    assert!(file.data == expected);

    // Read it back in odd-sized pieces, in both modes.
    for small in [0, 1] {
        let mem = Mem {
            data: file.data.clone(),
            pos: 0,
        };
        let mut r = BzFile::read_open(mem, 0, small, None).ok().unwrap();
        let mut out = Vec::new();
        let mut buf = [0u8; 777];
        loop {
            let (ret, n) = r.read(&mut buf);
            out.extend_from_slice(&buf[..n as usize]);
            if ret == BZ_STREAM_END {
                break;
            }
            assert_eq!((ret, n), (BZ_OK, 777));
        }
        assert!(out == src);
        assert_eq!(r.read_close().0, BZ_OK);
    }

    // The zlib-style wrappers on the same trait: "w5" writes at level 5, "rs" reads in small mode.
    let mut w = bzopen_with(Mem::default(), "w5").unwrap();
    assert_eq!(w.bzwrite(&src), src.len() as i32);
    let (ret, _, _, file) = w.write_close64(false);
    assert_eq!(ret, BZ_OK);
    let file = file.ok().unwrap();
    assert!(file.data == compress(&src, 5, 0));
    let mut r = bzopen_with(
        Mem {
            data: file.data,
            pos: 0,
        },
        "rs",
    )
    .unwrap();
    let mut out = vec![0u8; src.len() + 10];
    assert_eq!(r.bzread(&mut out), src.len() as i32);
    assert!(out[..src.len()] == src[..]);

    // A truncated file: the read reports BZ_UNEXPECTED_EOF, and the wrapper returns -1.
    let cut = Mem {
        data: expected[..expected.len() / 2].to_vec(),
        pos: 0,
    };
    let mut r = BzFile::read_open(cut, 0, 0, None).ok().unwrap();
    let mut out = vec![0u8; src.len()];
    assert_eq!(r.read(&mut out), (BZ_UNEXPECTED_EOF, 0));
    assert_eq!(r.bzerror(), ("UNEXPECTED_EOF", BZ_UNEXPECTED_EOF));
    let mut r = bzopen_with(
        Mem {
            data: b"not bzip2 data".to_vec(),
            pos: 0,
        },
        "r",
    )
    .unwrap();
    assert_eq!(r.bzread(&mut out), -1);
    assert_eq!(r.bzerror(), ("DATA_ERROR_MAGIC", BZ_DATA_ERROR_MAGIC));
}
