//! `bzip2::file` (BzFile, StdFile, bzopen): behaviour checked against the buffer API and the C semantics.

use bzip2::file::{bzopen, BzFile, StdFile};
use bzip2::{
    buff_to_buff_compress, BZ_DATA_ERROR_MAGIC, BZ_OK, BZ_PARAM_ERROR, BZ_SEQUENCE_ERROR,
    BZ_STREAM_END, BZ_UNEXPECTED_EOF,
};
use std::fs;
use std::path::PathBuf;

fn data(n: usize) -> Vec<u8> {
    let mut x = 12345u32;
    (0..n)
        .map(|i| {
            x = x.wrapping_mul(1664525).wrapping_add(1013904223);
            if i % 7 < 4 {
                b'a'
            } else {
                (x >> 24) as u8 & 0x1f
            }
        })
        .collect()
}

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("bzip2-rs-file-api-{}", std::process::id()));
    fs::create_dir_all(&d).unwrap();
    d.join(name)
}

fn compress(src: &[u8], level: i32) -> Vec<u8> {
    let mut dest = vec![0u8; src.len() * 2 + 1000];
    let mut n = dest.len() as u32;
    assert_eq!(
        buff_to_buff_compress(&mut dest, &mut n, src, level, 0, 30),
        BZ_OK
    );
    dest.truncate(n as usize);
    dest
}

#[test]
fn bzopen_write_matches_buffer_compress_and_reads_back() {
    let src = data(300_000);
    let path = tmp("a.bz2");
    let mut w = bzopen(path.to_str(), Some("w9")).unwrap();
    for chunk in src.chunks(4096) {
        assert_eq!(w.bzwrite(chunk), chunk.len() as i32);
    }
    assert_eq!(w.bzflush(), 0);
    w.bzclose();
    assert_eq!(fs::read(&path).unwrap(), compress(&src, 9));

    let mut r = bzopen(path.to_str(), Some("rs")).unwrap();
    let mut got = vec![];
    let mut buf = [0u8; 6000];
    loop {
        let n = r.bzread(&mut buf);
        assert!(n >= 0);
        if n == 0 {
            break;
        }
        got.extend_from_slice(&buf[..n as usize]);
    }
    assert_eq!(got, src);
    assert_eq!(r.bzerror(), ("OK", 0));
    assert_eq!(r.bzread(&mut buf), 0);
    r.bzclose();
}

#[test]
fn mode_string_and_failures() {
    let path = tmp("m.bz2");
    let p = path.to_str();
    assert!(bzopen(p, None).is_none());
    assert!(bzopen(Some("/nonexistent-dir/x.bz2"), Some("r")).is_none());
    assert!(bzopen(Some("/nonexistent-dir/x.bz2"), Some("w")).is_none());
    // digit 0 is clamped to block size 1, the last digit wins
    for (mode, size) in [("w0", b'1'), ("3w", b'3'), ("w39x7", b'7'), ("w", b'9')] {
        let mut w = bzopen(p, Some(mode)).unwrap();
        assert_eq!(w.bzwrite(b"hello hello hello"), 17);
        w.bzclose();
        assert_eq!(fs::read(&path).unwrap()[3], size, "mode {mode}");
    }
}

#[test]
fn errors_sequence_and_strings() {
    let path = tmp("e.bz2");
    fs::write(&path, b"this is not bzip2 data at all").unwrap();
    let mut r = bzopen(path.to_str(), Some("r")).unwrap();
    let mut buf = [0u8; 100];
    assert_eq!(r.bzread(&mut buf), -1);
    assert_eq!(r.bzerror(), ("DATA_ERROR_MAGIC", BZ_DATA_ERROR_MAGIC));
    assert_eq!(r.bzwrite(b"x"), -1);
    assert_eq!(r.bzerror(), ("SEQUENCE_ERROR", BZ_SEQUENCE_ERROR));
    r.bzclose();

    let mut w = bzopen(path.to_str(), Some("w")).unwrap();
    assert_eq!(w.read(&mut buf), (BZ_SEQUENCE_ERROR, 0));
    assert_eq!(w.write(b""), BZ_OK);
    let (e, w) = w.read_close();
    assert_eq!(e, BZ_SEQUENCE_ERROR);
    let Err(mut w) = w else {
        panic!("handle must stay alive")
    }; // as in C
    assert_eq!(w.write(b"abc"), BZ_OK);
    let (e, n_in, n_out, f) = w.write_close64(false);
    assert_eq!((e, n_in), (BZ_OK, 3));
    assert!(n_out > 10);
    assert!(f.is_ok());

    // truncated stream
    let src = data(50_000);
    let z = compress(&src, 1);
    fs::write(&path, &z[..z.len() / 2]).unwrap();
    let mut r = bzopen(path.to_str(), Some("r")).unwrap();
    let mut big = vec![0u8; 60_000];
    assert_eq!(r.read(&mut big).0, BZ_UNEXPECTED_EOF);
    assert_eq!(r.bzerror(), ("UNEXPECTED_EOF", BZ_UNEXPECTED_EOF));
}

#[test]
fn read_get_unused_and_reopen() {
    let (a, b) = (data(3000), data(7000));
    let (za, zb) = (compress(&a, 3), compress(&b, 3));
    let path = tmp("c.bz2");
    let mut all = za.clone();
    all.extend_from_slice(&zb);
    all.extend_from_slice(b"TRAILER");
    fs::write(&path, &all).unwrap();

    let f = StdFile::open(path.to_str(), false).unwrap();
    let mut r = BzFile::read_open(f, 0, 0, None).ok().unwrap();
    assert_eq!(r.read_get_unused().0, BZ_SEQUENCE_ERROR);
    let mut buf = vec![0u8; 10_000];
    assert_eq!(r.read(&mut buf), (BZ_STREAM_END, a.len() as i32));
    assert_eq!(&buf[..a.len()], &a[..]);
    let (e, unused) = r.read_get_unused();
    assert_eq!(e, BZ_OK);
    let unused = unused.to_vec();
    assert_eq!(unused.len(), zb.len() + 7);
    let (e, f) = r.read_close();
    assert_eq!(e, BZ_OK);
    let mut r = BzFile::read_open(f.ok().unwrap(), 0, 1, Some(&unused))
        .ok()
        .unwrap();
    assert_eq!(r.read(&mut buf), (BZ_STREAM_END, b.len() as i32));
    assert_eq!(&buf[..b.len()], &b[..]);
    assert_eq!(r.read_get_unused().1, b"TRAILER");
    // parameter errors
    let f = StdFile::open(path.to_str(), false).unwrap();
    let (e, f) = BzFile::read_open(f, 0, 2, None).err().unwrap();
    assert_eq!(e, BZ_PARAM_ERROR);
    let big = vec![0u8; 5001];
    assert_eq!(
        BzFile::read_open(f, 0, 0, Some(&big)).err().unwrap().0,
        BZ_PARAM_ERROR
    );
}
