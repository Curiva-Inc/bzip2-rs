//! Differential tests of the exported C ABI. Each C program under tests/c is compiled twice with the system `cc`:
//! once against the Rust staticlib (`libbz2.a` of this crate, vendored `include/bzlib.h`) and once against the
//! pinned original C libbz2 (`oracle/bzip2`); the two runs must print the same output. (The Rust and C libraries
//! define the same `BZ2_*` symbols, so they are never linked into one binary.)

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

fn crate_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn work_dir() -> PathBuf {
    let d = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("c-abi");
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn run_ok(cmd: &mut Command) -> String {
    let o = cmd
        .output()
        .unwrap_or_else(|e| panic!("cannot run {cmd:?}: {e}"));
    assert!(
        o.status.success(),
        "{cmd:?} failed: {}\n{}",
        o.status,
        String::from_utf8_lossy(&o.stderr)
    );
    String::from_utf8_lossy(&o.stdout).into_owned()
}

/// `libbz2.a` built from this crate (release).
fn rust_lib() -> &'static Path {
    static LIB: OnceLock<PathBuf> = OnceLock::new();
    LIB.get_or_init(|| {
        let target = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .parent()
            .unwrap()
            .to_path_buf();
        let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
        run_ok(
            Command::new(cargo)
                .args(["build", "--release", "-p", "bzip2-capi", "--target-dir"])
                .arg(&target)
                .current_dir(crate_dir()),
        );
        let lib = target.join("release/libbz2.a");
        assert!(lib.exists(), "{} not built", lib.display());
        lib
    })
}

fn oracle_dir() -> PathBuf {
    let d = crate_dir().join("../../oracle/bzip2");
    assert!(
        d.join("bzlib.c").exists(),
        "oracle/bzip2 missing: run `cargo xtask fetch-oracle`"
    );
    d
}

const CFLAGS: &[&str] = &[
    "-O1",
    "-fno-strict-aliasing",
    "-D_FILE_OFFSET_BITS=64",
    "-w",
];

/// Compiles `tests/c/<prog>.c` against the Rust library (`rust == true`) or the C original.
fn build(prog: &str, rust: bool) -> PathBuf {
    let exe = work_dir().join(format!("{prog}-{}", if rust { "rust" } else { "c" }));
    let src = crate_dir().join(format!("tests/c/{prog}.c"));
    let mut cc = Command::new("cc");
    cc.args(CFLAGS)
        .arg("-I")
        .arg(crate_dir().join("tests/c"))
        .arg(&src);
    if rust {
        cc.arg("-I")
            .arg(crate_dir().join("include"))
            .arg(rust_lib())
            .args(["-lpthread", "-ldl", "-lm"]);
    } else {
        let o = oracle_dir();
        cc.arg("-I").arg(&o);
        for f in [
            "blocksort",
            "huffman",
            "crctable",
            "randtable",
            "compress",
            "decompress",
            "bzlib",
        ] {
            cc.arg(o.join(format!("{f}.c")));
        }
    }
    cc.arg("-o").arg(&exe);
    run_ok(&mut cc);
    exe
}

/// Runs both builds and returns `(rust_stdout, c_stdout)`; each gets its own scratch directory as argv[1].
fn both(prog: &str) -> (String, String) {
    let mut outs = vec![];
    for rust in [true, false] {
        let exe = build(prog, rust);
        let scratch = work_dir().join(format!(
            "{prog}-scratch-{}",
            if rust { "rust" } else { "c" }
        ));
        let _ = std::fs::remove_dir_all(&scratch);
        std::fs::create_dir_all(&scratch).unwrap();
        outs.push(run_ok(Command::new(&exe).arg(&scratch)));
    }
    let c = outs.pop().unwrap();
    let r = outs.pop().unwrap();
    (r, c)
}

fn same(prog: &str) {
    let (r, c) = both(prog);
    assert!(
        r.lines().count() > 5,
        "{prog}: suspiciously short output:\n{r}"
    );
    if r != c {
        let line = r.lines().zip(c.lines()).position(|(a, b)| a != b);
        panic!(
            "{prog}: Rust and C outputs differ (first differing line {:?})\n--- rust\n{r}\n--- c\n{c}",
            line.map(|l| l + 1)
        );
    }
}

#[test]
fn streaming_one_byte_windows_flush_and_state_checks() {
    same("stream");
}

#[test]
fn file_api_read_write_unused_and_error_paths() {
    same("files");
}

#[test]
fn buff_to_buff_and_version() {
    same("buff");
}

#[test]
fn custom_allocator_failure_is_mem_error() {
    same("alloc");
    let (r, _) = both("alloc");
    assert!(r.contains("compress init, alloc fails: -3"), "{r}");
    assert!(r.contains("decompress init, alloc fails: -3"), "{r}");
    assert!(r.contains("balanced: 1, bad opaque: 0"), "{r}");
}

/// Every symbol of the original bzlib.h is exported by the shared library.
#[test]
fn exports_every_symbol_of_bzlib_h() {
    let header = std::fs::read_to_string(crate_dir().join("include/bzlib.h")).unwrap();
    let orig = std::fs::read_to_string(oracle_dir().join("bzlib.h")).unwrap();
    assert_eq!(
        header, orig,
        "vendored bzlib.h must be the original, unchanged"
    );
    let mut names: Vec<String> = header
        .split("BZ_API(")
        .skip(1)
        .map(|s| s.split(')').next().unwrap().to_string())
        .filter(|n| n.starts_with("BZ2_"))
        .collect();
    names.sort();
    names.dedup();
    assert_eq!(names.len(), 24, "{names:?}");
    rust_lib();
    let target = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .parent()
        .unwrap()
        .join("release/libbz2.so");
    let out = run_ok(
        Command::new("nm")
            .arg("-D")
            .arg("--defined-only")
            .arg(&target),
    );
    for n in &names {
        assert!(
            out.lines().any(|l| l.ends_with(&format!(" T {n}"))),
            "{n} not exported by {}",
            target.display()
        );
    }
}
