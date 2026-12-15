//! ~30 differential cases of the `bzip2` CLI: the C program against the Rust port. They need the file API of the
//! codec (`BzFile`); until it lands they fail at its `todo!()`.

mod common;
use common::*;

fn rust() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_BIN_EXE_bzip2"))
}
fn c() -> std::path::PathBuf {
    bzip2_oracle::bin::bzip2()
}
fn cmp(case: Case) -> Outcome {
    compare(&c(), &rust(), &case)
}

fn text() -> Vec<u8> {
    sample_text(30_000, 1)
}

#[test]
fn compress_file_default() {
    cmp(Case::new(&["a.txt"]).file("a.txt", &text()));
}
#[test]
fn compress_keep() {
    cmp(Case::new(&["-k", "a.txt"]).file("a.txt", &text()));
}
#[test]
fn compress_stdout_flag() {
    cmp(Case::new(&["-c", "a.txt"]).file("a.txt", &text()));
}
#[test]
fn compress_stdin_stdout() {
    cmp(Case::new(&[]).stdin(&text()));
}
#[test]
fn compress_levels_and_small() {
    for lvl in ["-1", "-5", "-9", "--fast", "--best", "-s"] {
        let l: &'static str = lvl;
        cmp(Case::new(&["-c", l, "a.txt"]).file("a.txt", &text()));
    }
}
#[test]
fn compress_verbose() {
    cmp(Case::new(&["-v", "-k", "a.txt", "bb.txt"])
        .file("a.txt", &text())
        .file("bb.txt", b"short"));
}
#[test]
fn compress_very_verbose() {
    cmp(Case::new(&["-vv", "-k", "a.txt"]).file("a.txt", &sample_text(5000, 2)));
}
#[test]
fn compress_empty_file_verbose() {
    cmp(Case::new(&["-v", "e"]).file("e", b""));
}
#[test]
fn compress_existing_output_refused_and_forced() {
    cmp(Case::new(&["a.txt"])
        .file("a.txt", b"x")
        .file("a.txt.bz2", b"old"));
    cmp(Case::new(&["-f", "a.txt"])
        .file("a.txt", b"x")
        .file("a.txt.bz2", b"old"));
}
#[test]
fn compress_already_suffixed_and_quiet() {
    cmp(Case::new(&["a.bz2", "b.tbz"])
        .file("a.bz2", b"x")
        .file("b.tbz", b"y"));
    cmp(Case::new(&["-q", "a.bz2"]).file("a.bz2", b"x"));
}
#[test]
fn compress_missing_directory_symlink_hardlink() {
    cmp(Case::new(&["nope"]));
    cmp(Case::new(&["d"]).pre(Pre::Dir("d")));
    cmp(Case::new(&["l"])
        .file("t", b"data")
        .pre(Pre::Symlink("l", "t")));
    cmp(Case::new(&["-f", "l"])
        .file("t", b"data")
        .pre(Pre::Symlink("l", "t")));
    cmp(Case::new(&["h"])
        .file("h", b"data")
        .pre(Pre::Hardlink("h2", "h")));
    cmp(Case::new(&["-f", "h"])
        .file("h", b"data")
        .pre(Pre::Hardlink("h2", "h")));
}
#[test]
fn compress_preserves_mode_and_mtime() {
    cmp(Case::new(&["a"])
        .file_mode("a", &text(), 0o640)
        .pre(Pre::Times("a", 1_000_000_000)));
}
#[test]
fn decompress_file_roundtrip() {
    let z = c_compress(&text(), &[]);
    cmp(Case::new(&["-d", "a.bz2"]).file("a.bz2", &z));
    cmp(Case::new(&["-dk", "a.bz2"]).file("a.bz2", &z));
}
#[test]
fn decompress_suffix_mapping() {
    let z = c_compress(b"hello hello hello", &[]);
    for n in ["a.bz2", "a.bz", "a.tbz2", "a.tbz", "a.dat", "a"] {
        let n: &'static str = n;
        cmp(Case::new(&["-d", n]).file(n, &z));
    }
}
#[test]
fn decompress_stdout_and_stdin() {
    let z = c_compress(&text(), &[]);
    cmp(Case::new(&["-dc", "a.bz2"]).file("a.bz2", &z));
    cmp(Case::new(&["-d"]).stdin(&z));
}
#[test]
fn decompress_by_program_name() {
    let z = c_compress(&text(), &[]);
    cmp(Case::new(&["a.bz2"]).arg0("bunzip2").file("a.bz2", &z));
    cmp(Case::new(&["a.bz2"]).arg0("bzcat").file("a.bz2", &z));
    cmp(Case::new(&["a.bz2"]).arg0("zcat").file("a.bz2", &z));
    cmp(Case::new(&[]).arg0("bzcat").stdin(&z));
}
#[test]
fn decompress_multistream_and_trailing_garbage() {
    let mut z = c_compress(b"first ", &[]);
    z.extend(c_compress(b"second", &[]));
    cmp(Case::new(&["-dc", "a.bz2"]).file("a.bz2", &z));
    z.extend_from_slice(b"garbage after the streams");
    cmp(Case::new(&["-dc", "a.bz2"]).file("a.bz2", &z));
    cmp(Case::new(&["-dc", "-q", "a.bz2"]).file("a.bz2", &z));
    cmp(Case::new(&["-t", "a.bz2"]).file("a.bz2", &z));
}
#[test]
fn decompress_not_bzip2() {
    cmp(Case::new(&["-d", "a.bz2"]).file("a.bz2", b"this is not bzip2 data"));
    cmp(Case::new(&["-dv", "a.bz2"]).file("a.bz2", b"this is not bzip2 data"));
    cmp(Case::new(&["-dfc", "a.bz2"]).file("a.bz2", b"this is not bzip2 data"));
}
#[test]
fn decompress_truncated_and_corrupt() {
    let z = c_compress(&text(), &[]);
    cmp(Case::new(&["-d", "a.bz2"]).file("a.bz2", &z[..z.len() / 2]));
    let mut bad = z.clone();
    let mid = bad.len() / 2;
    bad[mid] ^= 0x10;
    cmp(Case::new(&["-d", "a.bz2"]).file("a.bz2", &bad));
    cmp(Case::new(&["-dq", "a.bz2"]).file("a.bz2", &bad));
}
#[test]
fn decompress_verbose_and_small() {
    let z = c_compress(&text(), &[]);
    cmp(Case::new(&["-dvv", "-k", "a.bz2"]).file("a.bz2", &z));
    cmp(Case::new(&["-ds", "-c", "a.bz2"]).file("a.bz2", &z));
}
#[test]
fn decompress_existing_output_and_hint() {
    let z = c_compress(b"abc", &[]);
    cmp(Case::new(&["-d", "a.bz2"])
        .file("a.bz2", &z)
        .file("a", b"old"));
    cmp(Case::new(&["-df", "a.bz2"])
        .file("a.bz2", &z)
        .file("a", b"old"));
}
#[test]
fn test_mode() {
    let z = c_compress(&text(), &[]);
    cmp(Case::new(&["-t", "a.bz2"]).file("a.bz2", &z));
    cmp(Case::new(&["-tv", "a.bz2", "b.bz2"])
        .file("a.bz2", &z)
        .file("b.bz2", b"junk"));
    cmp(Case::new(&["-tvv", "a.bz2"]).file("a.bz2", &z[..z.len() - 7]));
    cmp(Case::new(&["-t"]).stdin(&z));
    cmp(Case::new(&["-tc", "a.bz2"]).file("a.bz2", &z));
}
#[test]
fn flags_help_version_bad() {
    cmp(Case::new(&["-h"]));
    cmp(Case::new(&["--help"]));
    cmp(Case::new(&["-V"]));
    cmp(Case::new(&["--license"]));
    cmp(Case::new(&["--version"]));
    cmp(Case::new(&["-x"]));
    cmp(Case::new(&["--bogus"]));
    cmp(Case::new(&[
        "--repetitive-fast",
        "--repetitive-best",
        "--exponential",
        "-c",
    ])
    .stdin(b"abc"));
}
#[test]
fn double_dash_and_env_vars() {
    cmp(Case::new(&["-k", "--", "-weird"]).file("-weird", b"hello"));
    cmp(Case::new(&["a"]).env("BZIP2", "-k -9").file("a", b"hello"));
    cmp(Case::new(&["a"])
        .env("BZIP", "  -k\t--fast ")
        .file("a", b"hello"));
    cmp(Case::new(&["-c"]).env("BZIP2", "--bogus").stdin(b"x"));
}
#[test]
fn many_files_mixed_results() {
    cmp(Case::new(&["a", "missing", "b"])
        .file("a", b"aaa")
        .file("b", b"bbb"));
}
#[test]
fn small_dash_s_caps_block_size() {
    cmp(Case::new(&["-vc", "-s", "-9", "a"]).file("a", &sample_text(300_000, 3)));
}
