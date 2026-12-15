//! The programs that do not need the codec's file API: bzip2recover, spewg, mk251 (prefix) and the usage paths.

mod common;
use common::*;
use std::io::Read;
use std::process::{Command, Stdio};

fn prefix(exe: &std::path::Path, n: usize) -> Vec<u8> {
    let mut child = Command::new(exe).stdout(Stdio::piped()).spawn().unwrap();
    let mut buf = vec![0u8; n];
    child.stdout.as_mut().unwrap().read_exact(&mut buf).unwrap();
    let _ = child.kill();
    let _ = child.wait();
    buf
}

#[test]
fn spewg_prefix_is_identical() {
    let n = 40 * 1024 * 1024;
    let a = prefix(&bzip2_oracle::bin::spew_g(), n);
    let b = prefix(std::path::Path::new(env!("CARGO_BIN_EXE_spewg")), n);
    assert!(a == b, "spewg output differs in its first {} bytes", n);
}

#[test]
fn mk251_is_identical() {
    let run = |exe: &std::path::Path| Command::new(exe).output().unwrap();
    let a = run(&bzip2_oracle::bin::mk251());
    let b = run(std::path::Path::new(env!("CARGO_BIN_EXE_mk251")));
    assert_eq!(a.status.code(), b.status.code());
    assert_eq!(a.stdout.len(), 48_500_000);
    assert!(a.stdout == b.stdout);
}

fn rec(case: Case) -> Outcome {
    // argv[0] appears in the messages, so both programs get the same arg0 (see `Case::arg0`).
    compare(
        &bzip2_oracle::bin::bzip2recover(),
        std::path::Path::new(env!("CARGO_BIN_EXE_bzip2recover")),
        &case,
    )
}

fn sample(n: &str) -> Vec<u8> {
    std::fs::read(bzip2_oracle::source_dir().join(n)).unwrap()
}

#[test]
fn recover_sample_files() {
    for n in ["sample1.bz2", "sample2.bz2", "sample3.bz2"] {
        let n: &'static str = n;
        let o = rec(Case::new(&[n]).arg0("bzip2recover").file(n, &sample(n)));
        assert_eq!(o.code, Some(0));
        assert!(o.files.keys().any(|k| k.starts_with("rec00001")));
    }
}

#[test]
fn recover_multiblock_and_damaged() {
    // several blocks: compress with -1 so that 250k of text spans three blocks (needs only the C binary here)
    let z = c_compress(&sample_text(250_000, 9), &["-1"]);
    let o = rec(Case::new(&["m.bz2"]).arg0("bzip2recover").file("m.bz2", &z));
    assert_eq!(o.code, Some(0));
    let mut bad = z.clone();
    bad[z.len() / 2] ^= 0x44;
    rec(Case::new(&["dir/../m.bz2"])
        .arg0("bzip2recover")
        .pre(Pre::Dir("dir"))
        .file("m.bz2", &bad));
}

#[test]
fn recover_error_paths() {
    rec(Case::new(&[]).arg0("bzip2recover"));
    rec(Case::new(&["a", "b"]).arg0("bzip2recover"));
    rec(Case::new(&["missing.bz2"]).arg0("bzip2recover"));
    rec(Case::new(&["t"])
        .arg0("bzip2recover")
        .file("t", b"no blocks in here at all"));
    let long: &'static str = Box::leak("x".repeat(1985).into_boxed_str());
    rec(Case::new(&[long]).arg0("bzip2recover"));
}

#[test]
fn bzip2_flag_errors_need_no_codec() {
    let c = bzip2_oracle::bin::bzip2();
    let r = std::path::PathBuf::from(env!("CARGO_BIN_EXE_bzip2"));
    for args in [
        vec!["-h"],
        vec!["-x"],
        vec!["--bogus"],
        vec!["-t", "-c", "f"],
        vec!["nope"],
    ] {
        let args: Vec<&'static str> = args;
        compare(&c, &r, &Case::new(&args).file("f", b"x"));
    }
}

#[test]
fn unzcrash_small_file() {
    let case = Case::new(&["f"])
        .arg0("unzcrash")
        .file("f", &sample_text(40, 4));
    compare(
        &bzip2_oracle::bin::unzcrash(),
        std::path::Path::new(env!("CARGO_BIN_EXE_unzcrash")),
        &case,
    );
    compare(
        &bzip2_oracle::bin::unzcrash(),
        std::path::Path::new(env!("CARGO_BIN_EXE_unzcrash")),
        &Case::new(&[]),
    );
    compare(
        &bzip2_oracle::bin::unzcrash(),
        std::path::Path::new(env!("CARGO_BIN_EXE_unzcrash")),
        &Case::new(&["nofile"]),
    );
}
