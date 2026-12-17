//! Streaming: compress or decompress from any reader to any writer with fixed-size buffers, as a filter.
//!
//! ```text
//! cargo run --release -p curiva-bzip2 --example stream
//! cargo run --release -p curiva-bzip2 --example stream -- compress   [input [output]]
//! cargo run --release -p curiva-bzip2 --example stream -- decompress [input [output]]
//! ```
//!
//! Without arguments the example compresses and decompresses data it makes up, and checks the result. With
//! `compress` or `decompress` it works on files; a missing name or `-` means standard input / output, so
//! `... -- compress < file > file.bz2` works like `bzip2 -c`.

use bzip2::{
    Compress, Decompress, BZ_DATA_ERROR_MAGIC, BZ_FINISH, BZ_FINISH_OK, BZ_OK, BZ_RUN, BZ_RUN_OK,
    BZ_STREAM_END,
};
use std::io::{self, Read, Write};

fn bz_error(code: i32) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!("bzip2 error code {code}"),
    )
}

/// Compresses everything `input` yields into `output`. Returns (bytes read, bytes written).
fn compress(mut input: impl Read, mut output: impl Write, level: i32) -> io::Result<(u64, u64)> {
    let mut stream = Compress::new(level, 0, 0).map_err(bz_error)?;
    let mut in_buf = vec![0u8; 64 * 1024];
    let mut out_buf = vec![0u8; 64 * 1024];
    loop {
        let n = input.read(&mut in_buf)?;
        // BZ_RUN while there is input; BZ_FINISH, repeated until BZ_STREAM_END, when there is no more.
        let action = if n == 0 { BZ_FINISH } else { BZ_RUN };
        let mut pos = 0;
        loop {
            let step = stream.compress(&in_buf[pos..n], &mut out_buf, action);
            pos += step.consumed;
            output.write_all(&out_buf[..step.produced])?;
            match step.ret {
                BZ_RUN_OK if pos == n => break, // chunk taken: read the next one
                BZ_RUN_OK | BZ_FINISH_OK => {}  // output buffer was full: call again
                BZ_STREAM_END => return Ok((stream.total_in(), stream.total_out())),
                error => return Err(bz_error(error)),
            }
        }
    }
}

/// Decompresses `input` into `output`. Like the `bzip2` program it accepts several streams one after the
/// other (`cat a.bz2 b.bz2`), and ignores bytes after the last stream that are not bzip2 data. Returns
/// (streams, bytes written).
fn decompress(mut input: impl Read, mut output: impl Write) -> io::Result<(u32, u64)> {
    let mut stream = Decompress::new(0, 0).map_err(bz_error)?;
    let mut in_buf = vec![0u8; 64 * 1024];
    let mut out_buf = vec![0u8; 64 * 1024];
    let (mut streams, mut written) = (0u32, 0u64);
    loop {
        let n = input.read(&mut in_buf)?;
        if n == 0 {
            // End of input: fine between streams, an error inside one.
            return if stream.total_in() == 0 && streams > 0 {
                Ok((streams, written))
            } else {
                Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "bzip2 stream ends early",
                ))
            };
        }
        let mut pos = 0;
        loop {
            let step = stream.decompress(&in_buf[pos..n], &mut out_buf);
            pos += step.consumed;
            output.write_all(&out_buf[..step.produced])?;
            written += step.produced as u64;
            match step.ret {
                // More to do with this chunk, or the output buffer was full: call again.
                BZ_OK if pos < n || step.produced == out_buf.len() => {}
                BZ_OK => break,
                BZ_STREAM_END => {
                    // `pos` is exactly the end of the stream; whatever follows is another stream.
                    streams += 1;
                    stream = Decompress::new(0, 0).map_err(bz_error)?;
                    if pos == n {
                        break;
                    }
                }
                BZ_DATA_ERROR_MAGIC if streams > 0 => return Ok((streams, written)), // trailing garbage
                error => return Err(bz_error(error)),
            }
        }
    }
}

fn open_input(name: Option<&String>) -> Box<dyn Read> {
    match name.map(String::as_str) {
        None | Some("-") => Box::new(io::stdin().lock()),
        Some(path) => Box::new(std::fs::File::open(path).unwrap_or_else(|e| panic!("{path}: {e}"))),
    }
}

fn open_output(name: Option<&String>) -> Box<dyn Write> {
    match name.map(String::as_str) {
        None | Some("-") => Box::new(io::BufWriter::new(io::stdout().lock())),
        Some(path) => {
            Box::new(std::fs::File::create(path).unwrap_or_else(|e| panic!("{path}: {e}")))
        }
    }
}

fn demo() -> io::Result<()> {
    // 3 MB that compress moderately: a counter in text form.
    let mut data = Vec::new();
    for i in 0u32.. {
        if data.len() >= 3_000_000 {
            break;
        }
        writeln!(
            data,
            "record {i} value {}",
            i.wrapping_mul(2654435761) >> 12
        )?;
    }

    let mut compressed = Vec::new();
    let (bytes_in, bytes_out) = compress(&data[..], &mut compressed, 9)?;
    println!("compressed {bytes_in} bytes to {bytes_out} in 64 kB steps");

    let mut restored = Vec::new();
    let (streams, written) = decompress(&compressed[..], &mut restored)?;
    assert!(restored == data);
    println!("decompressed {streams} stream to {written} bytes, identical to the input");

    // Two streams back to back decode as the two inputs back to back, like `cat a.bz2 b.bz2 | bzip2 -d`.
    let mut second = Vec::new();
    compress(&b"and a second stream\n"[..], &mut second, 1)?;
    let both = [&compressed[..], &second[..]].concat();
    let mut restored = Vec::new();
    let (streams, _) = decompress(&both[..], &mut restored)?;
    assert_eq!(streams, 2);
    assert!(restored.ends_with(b"and a second stream\n") && restored.len() == data.len() + 20);
    println!(
        "two concatenated streams decode to {} bytes",
        restored.len()
    );
    Ok(())
}

fn main() -> io::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        None => demo(),
        Some("compress") => {
            let mut output = open_output(args.get(2));
            let (bytes_in, bytes_out) = compress(open_input(args.get(1)), &mut output, 9)?;
            output.flush()?;
            eprintln!("{bytes_in} -> {bytes_out} bytes");
            Ok(())
        }
        Some("decompress") => {
            let mut output = open_output(args.get(2));
            let (streams, written) = decompress(open_input(args.get(1)), &mut output)?;
            output.flush()?;
            eprintln!("{streams} stream(s), {written} bytes");
            Ok(())
        }
        Some(other) => {
            eprintln!("unknown mode {other:?}: use `compress` or `decompress`, or no arguments for the demo");
            std::process::exit(2);
        }
    }
}
