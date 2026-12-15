//! `upstream-tests`: the original C programs of bzip2 1.0.8, compiled unchanged against the Rust build (through the
//! `bzip2-capi` staticlib and the vendored `bzlib.h`), running the upstream `make test` sequence and the extra test
//! programs. The same programs built against the pinned C library serve as the reference where output is compared.
//! See docs/upstream-tests.md.

use crate::util::*;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const LIB_SRC: &[&str] = &[
    "blocksort.c",
    "huffman.c",
    "crctable.c",
    "randtable.c",
    "compress.c",
    "decompress.c",
    "bzlib.c",
];
const PROGRAMS: &[&str] = &[
    "bzip2",
    "bzip2recover",
    "unzcrash",
    "spewG",
    "mk251",
    "dlltest",
];
const CFLAGS: &[&str] = &[
    "-O2",
    "-fno-strict-aliasing",
    "-D_FILE_OFFSET_BITS=64",
    "-w",
];
const SAMPLES: &[&str] = &["sample1", "sample2", "sample3"];

#[derive(Default)]
struct Tally {
    passed: usize,
    failed: usize,
}

impl Tally {
    fn check(&mut self, name: &str, r: Result<()>) {
        match r {
            Ok(()) => {
                self.passed += 1;
                println!("PASS  {name}");
            }
            Err(e) => {
                self.failed += 1;
                println!("FAIL  {name}: {e}");
            }
        }
    }
}

/// One implementation of the programs under test.
struct Variant {
    name: &'static str,
    dir: PathBuf,
}

impl Variant {
    fn exe(&self, prog: &str) -> PathBuf {
        self.dir.join(prog)
    }
}

pub fn run(args: &[String]) -> Result<()> {
    if !args.is_empty() {
        return Err(format!("upstream-tests: takes no arguments (got {args:?})"));
    }
    let root = root();
    let oracle = root.join("oracle/bzip2");
    if !oracle.join("bzlib.c").exists() {
        return Err("oracle/bzip2 missing: run `cargo xtask fetch-oracle` first".into());
    }
    let out = root.join("out-upstream");
    fs::create_dir_all(&out).map_err(|e| format!("mkdir {}: {e}", out.display()))?;
    let mut tally = Tally::default();

    // (1) build ----------------------------------------------------------------------------------------------
    println!("== building the Rust library and the C programs");
    let target = target_dir(&root);
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    run_cmd(Command::new(&cargo).current_dir(&root).args([
        "build",
        "--release",
        "-p",
        "bzip2-capi",
        "-p",
        "bzip2-tools",
    ]))?;
    let staticlib = target.join("release/libbz2.a");
    if !staticlib.exists() {
        return Err(format!("{} not built", staticlib.display()));
    }
    let rust_dir = out.join("c-over-rust");
    let ref_dir = out.join("c-reference");
    fs::create_dir_all(&rust_dir).map_err(|e| e.to_string())?;
    fs::create_dir_all(&ref_dir).map_err(|e| e.to_string())?;
    fs::copy(&staticlib, rust_dir.join("libbz2.a")).map_err(|e| format!("copy libbz2.a: {e}"))?;

    // The programs are compiled from a copy of the originals, so that `#include "bzlib.h"` resolves to the
    // vendored header of bzip2-capi (a quoted include is searched next to the including file first).
    let csrc = out.join("csrc");
    fs::create_dir_all(&csrc).map_err(|e| e.to_string())?;
    for p in PROGRAMS {
        fs::copy(oracle.join(format!("{p}.c")), csrc.join(format!("{p}.c")))
            .map_err(|e| format!("copy {p}.c: {e}"))?;
    }
    let capi_include = root.join("crates/bzip2-capi/include");
    for p in PROGRAMS {
        let mut cc = Command::new("cc");
        cc.args(CFLAGS)
            .arg("-I")
            .arg(&capi_include)
            .arg(csrc.join(format!("{p}.c")))
            .arg(rust_dir.join("libbz2.a"))
            .args(["-lpthread", "-ldl", "-lm"])
            .arg("-o")
            .arg(rust_dir.join(p));
        run_cmd(&mut cc)?;
        // reference: the same program against the pinned C library (its own bzlib.h is next to the sources)
        let mut cc = Command::new("cc");
        cc.args(CFLAGS)
            .arg("-I")
            .arg(&oracle)
            .arg(oracle.join(format!("{p}.c")));
        for f in LIB_SRC {
            cc.arg(oracle.join(f));
        }
        cc.arg("-o").arg(ref_dir.join(p));
        run_cmd(&mut cc)?;
    }
    println!("built {} programs x 2 in {}", PROGRAMS.len(), out.display());

    let c_over_rust = Variant {
        name: "C CLI over Rust library",
        dir: rust_dir,
    };
    let reference = Variant {
        name: "C CLI over C library (reference)",
        dir: ref_dir,
    };

    // The Rust CLI (bzip2-tools), unless it is still the empty stub.
    let rust_cli_dir = out.join("rust-cli");
    fs::create_dir_all(&rust_cli_dir).map_err(|e| e.to_string())?;
    let rust_cli = target.join("release/bzip2");
    let mut variants: Vec<&Variant> = vec![&c_over_rust];
    let rust_cli_variant = Variant {
        name: "Rust CLI (bzip2-tools)",
        dir: rust_cli_dir.clone(),
    };
    match rust_cli_is_stub(&rust_cli) {
        Ok(false) => {
            fs::copy(&rust_cli, rust_cli_dir.join("bzip2")).map_err(|e| e.to_string())?;
            variants.push(&rust_cli_variant);
        }
        Ok(true) => println!(
            "NOTE  the Rust CLI {} is still the empty stub (no output for -V): its runs are SKIPPED, not passed",
            rust_cli.display()
        ),
        Err(e) => println!("NOTE  Rust CLI {} not usable ({e}): its runs are SKIPPED", rust_cli.display()),
    }

    // (2) the Makefile `test` sequence --------------------------------------------------------------------------
    for v in &variants {
        println!("\n== make test sequence: {}", v.name);
        let work = out.join(format!("work-{}", slug(v.name)));
        recreate(&work)?;
        make_test(&mut tally, v, &oracle, &work);
    }

    // (3) extras ----------------------------------------------------------------------------------------------
    println!("\n== extra checks");
    let work = out.join("work-extra");
    recreate(&work)?;
    for s in SAMPLES {
        for ext in ["bz2", "ref"] {
            fs::copy(
                oracle.join(format!("{s}.{ext}")),
                work.join(format!("{s}.{ext}")),
            )
            .map_err(|e| e.to_string())?;
        }
    }
    for v in &variants {
        for s in SAMPLES {
            let name = format!(
                "[{}] bzip2 -tvv {s}.bz2 identical to the C reference",
                v.name
            );
            tally.check(&name, tvv_same(v, &reference, &work, s));
        }
        tally.check(
            &format!(
                "[{}] spewG | head -c 1MiB round trip, compressed bytes equal the C reference",
                v.name
            ),
            spewg_roundtrip(v, &reference, &c_over_rust, &work),
        );
    }
    tally.check(
        "[C CLI over Rust library] mk251 (48.5 MB of byte 251) round trip",
        mk251_roundtrip(&c_over_rust, &work),
    );
    tally.check(
        "[C CLI over Rust library] bzip2recover sample1.bz2 -> recovered blocks pass bzip2 -t",
        recover_check(&c_over_rust, &work),
    );
    for (what, file) in [
        (
            "sample3.ref (compresses to 235 bytes: every bit)",
            "sample3.ref",
        ),
        ("first 4096 bytes of sample1.ref", "head4k.ref"),
    ] {
        if file == "head4k.ref" {
            let data = fs::read(work.join("sample1.ref")).map_err(|e| e.to_string())?;
            fs::write(work.join(file), &data[..4096]).map_err(|e| e.to_string())?;
        }
        tally.check(
            &format!("[C CLI over Rust library] unzcrash {what}: all ok, stderr identical to the C reference"),
            unzcrash(&c_over_rust, &reference, &work, file),
        );
    }
    tally.check(
        "[C program over Rust library] dlltest (the portable part: bzopen/bzdopen/bzread/bzwrite) equals the C reference and round trips",
        dlltest_roundtrip(&c_over_rust, &reference, &work),
    );

    println!(
        "\nupstream-tests: {} passed, {} failed",
        tally.passed, tally.failed
    );
    if tally.failed > 0 {
        return Err(format!("{} check(s) failed", tally.failed));
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------------------------

fn target_dir(root: &Path) -> PathBuf {
    match std::env::var_os("CARGO_TARGET_DIR") {
        Some(t) => {
            let t = PathBuf::from(t);
            if t.is_absolute() {
                t
            } else {
                root.join(t)
            }
        }
        None => root.join("target"),
    }
}

fn slug(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect()
}

fn recreate(dir: &Path) -> Result<()> {
    if dir.exists() {
        fs::remove_dir_all(dir).map_err(|e| format!("rm {}: {e}", dir.display()))?;
    }
    fs::create_dir_all(dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))
}

fn run_cmd(cmd: &mut Command) -> Result<()> {
    crate::util::run(cmd)
}

/// True when the binary does nothing at all for `-V` (the `fn main(){}` stub); Err when it is missing.
fn rust_cli_is_stub(path: &Path) -> Result<bool> {
    if !path.exists() {
        return Err("binary missing".into());
    }
    let o = Command::new(path)
        .arg("-V")
        .output()
        .map_err(|e| format!("cannot run: {e}"))?;
    Ok(o.status.success() && o.stdout.is_empty() && o.stderr.is_empty())
}

struct Ran {
    status: Option<i32>,
    stderr: Vec<u8>,
}

/// Runs `exe args` in `cwd` with stdin from `stdin` and stdout to `stdout` (files), stderr captured.
fn exec(
    exe: &Path,
    args: &[&str],
    cwd: &Path,
    stdin: Option<&Path>,
    stdout: Option<&Path>,
) -> Result<Ran> {
    let mut c = Command::new(exe);
    c.args(args).current_dir(cwd).stderr(Stdio::piped());
    c.stdin(match stdin {
        Some(p) => Stdio::from(File::open(p).map_err(|e| format!("open {}: {e}", p.display()))?),
        None => Stdio::null(),
    });
    c.stdout(match stdout {
        Some(p) => {
            Stdio::from(File::create(p).map_err(|e| format!("create {}: {e}", p.display()))?)
        }
        None => Stdio::piped(),
    });
    let o = c
        .output()
        .map_err(|e| format!("cannot run {}: {e}", exe.display()))?;
    Ok(Ran {
        status: o.status.code(),
        stderr: o.stderr,
    })
}

fn exec_ok(
    exe: &Path,
    args: &[&str],
    cwd: &Path,
    stdin: Option<&Path>,
    stdout: Option<&Path>,
) -> Result<()> {
    let r = exec(exe, args, cwd, stdin, stdout)?;
    if r.status != Some(0) {
        return Err(format!(
            "{} {args:?} exited {:?}: {}",
            exe.display(),
            r.status,
            String::from_utf8_lossy(&r.stderr)
        ));
    }
    Ok(())
}

/// `cmp a b`: Ok when the files are byte-identical.
fn cmp(a: &Path, b: &Path) -> Result<()> {
    let (x, y) = (
        fs::read(a).map_err(|e| format!("{}: {e}", a.display()))?,
        fs::read(b).map_err(|e| format!("{}: {e}", b.display()))?,
    );
    if x == y {
        return Ok(());
    }
    let at = x.iter().zip(&y).position(|(p, q)| p != q);
    Err(match at {
        Some(i) => format!(
            "{} {} differ: first difference at byte {}",
            a.file_name().unwrap().to_string_lossy(),
            b.file_name().unwrap().to_string_lossy(),
            i + 1
        ),
        None => format!(
            "{} ({} bytes) {} ({} bytes): one is a prefix of the other",
            a.display(),
            x.len(),
            b.display(),
            y.len()
        ),
    })
}

/// The `test` target of oracle/bzip2/Makefile.
fn make_test(t: &mut Tally, v: &Variant, oracle: &Path, work: &Path) {
    for f in SAMPLES
        .iter()
        .flat_map(|s| [format!("{s}.ref"), format!("{s}.bz2")])
    {
        if let Err(e) = fs::copy(oracle.join(&f), work.join(&f)) {
            t.check(&format!("copy {f}"), Err(e.to_string()));
            return;
        }
    }
    if let Ok(w1) = fs::read_to_string(oracle.join("words1")) {
        print!("{w1}");
    }
    let bzip2 = v.exe("bzip2");
    let w = |n: &str| work.join(n);
    let steps: [(&[&str], &str, &str); 6] = [
        (&["-1"], "sample1.ref", "sample1.rb2"),
        (&["-2"], "sample2.ref", "sample2.rb2"),
        (&["-3"], "sample3.ref", "sample3.rb2"),
        (&["-d"], "sample1.bz2", "sample1.tst"),
        (&["-d"], "sample2.bz2", "sample2.tst"),
        (&["-ds"], "sample3.bz2", "sample3.tst"),
    ];
    for (args, i, o) in steps {
        t.check(
            &format!("[{}] bzip2 {} < {i} > {o}", v.name, args[0]),
            exec_ok(&bzip2, args, work, Some(&w(i)), Some(&w(o))),
        );
    }
    for (a, b) in [
        ("sample1.bz2", "sample1.rb2"),
        ("sample2.bz2", "sample2.rb2"),
        ("sample3.bz2", "sample3.rb2"),
        ("sample1.tst", "sample1.ref"),
        ("sample2.tst", "sample2.ref"),
        ("sample3.tst", "sample3.ref"),
    ] {
        t.check(&format!("[{}] cmp {a} {b}", v.name), cmp(&w(a), &w(b)));
    }
    if let Ok(w3) = fs::read_to_string(oracle.join("words3")) {
        print!("{w3}");
    }
}

/// `bzip2 -tvv sampleN.bz2`: exit status, stdout and stderr identical to the reference.
fn tvv_same(v: &Variant, reference: &Variant, work: &Path, s: &str) -> Result<()> {
    let f = format!("{s}.bz2");
    let a = exec(&v.exe("bzip2"), &["-tvv", &f], work, None, None)?;
    let b = exec(&reference.exe("bzip2"), &["-tvv", &f], work, None, None)?;
    if a.status != Some(0) {
        return Err(format!(
            "exit {:?}: {}",
            a.status,
            String::from_utf8_lossy(&a.stderr)
        ));
    }
    if a.status != b.status || a.stderr != b.stderr {
        return Err(format!(
            "differs from the reference:\n--- got\n{}\n--- reference\n{}",
            String::from_utf8_lossy(&a.stderr),
            String::from_utf8_lossy(&b.stderr)
        ));
    }
    Ok(())
}

/// First MiB of spewG's output (spewG writes gigabytes; closing the pipe ends it), compressed and decompressed with
/// `v`, compared with the reference's compressed bytes.
fn spewg_roundtrip(
    v: &Variant,
    reference: &Variant,
    spew_from: &Variant,
    work: &Path,
) -> Result<()> {
    let mut child = Command::new(spew_from.exe("spewG"))
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("spewG: {e}"))?;
    let mut data = vec![0u8; 1 << 20];
    let mut so = child.stdout.take().ok_or("no stdout")?;
    so.read_exact(&mut data)
        .map_err(|e| format!("read spewG: {e}"))?;
    drop(so); // spewG dies of SIGPIPE
    let _ = child.wait();
    let raw = work.join("spew.raw");
    fs::write(&raw, &data).map_err(|e| e.to_string())?;
    let (z, zref, back) = (
        work.join("spew.bz2"),
        work.join("spew.ref.bz2"),
        work.join("spew.back"),
    );
    exec_ok(&v.exe("bzip2"), &["-c"], work, Some(&raw), Some(&z))?;
    exec_ok(
        &reference.exe("bzip2"),
        &["-c"],
        work,
        Some(&raw),
        Some(&zref),
    )?;
    cmp(&z, &zref).map_err(|e| format!("compressed output vs reference: {e}"))?;
    exec_ok(&v.exe("bzip2"), &["-dc"], work, Some(&z), Some(&back))?;
    cmp(&back, &raw).map_err(|e| format!("round trip: {e}"))
}

fn mk251_roundtrip(v: &Variant, work: &Path) -> Result<()> {
    let (raw, z, back) = (
        work.join("mk251.raw"),
        work.join("mk251.bz2"),
        work.join("mk251.back"),
    );
    exec_ok(&v.exe("mk251"), &[], work, None, Some(&raw))?;
    exec_ok(&v.exe("bzip2"), &["-c"], work, Some(&raw), Some(&z))?;
    exec_ok(&v.exe("bzip2"), &["-dc"], work, Some(&z), Some(&back))?;
    let r = cmp(&back, &raw);
    for f in [&raw, &z, &back] {
        let _ = fs::remove_file(f);
    }
    r
}

fn recover_check(v: &Variant, work: &Path) -> Result<()> {
    let dir = work.join("recover");
    recreate(&dir)?;
    fs::copy(work.join("sample1.bz2"), dir.join("sample1.bz2")).map_err(|e| e.to_string())?;
    let r = exec(&v.exe("bzip2recover"), &["sample1.bz2"], &dir, None, None)?;
    if r.status != Some(0) {
        return Err(format!("bzip2recover exited {:?}", r.status));
    }
    let mut n = 0;
    for e in fs::read_dir(&dir).map_err(|e| e.to_string())? {
        let name = e
            .map_err(|e| e.to_string())?
            .file_name()
            .to_string_lossy()
            .into_owned();
        if name.starts_with("rec") && name.ends_with(".bz2") {
            exec_ok(&v.exe("bzip2"), &["-t", &name], &dir, None, None)?;
            n += 1;
        }
    }
    if n == 0 {
        return Err("bzip2recover produced no blocks".into());
    }
    Ok(())
}

/// unzcrash flips every bit of the in-memory compressed data and decompresses; bounded by a time cap.
fn unzcrash(v: &Variant, reference: &Variant, work: &Path, file: &str) -> Result<()> {
    let run_one = |ex: &Path, tag: &str| -> Result<Vec<u8>> {
        let errf = work.join(format!("unzcrash-{tag}.err"));
        let mut child = Command::new(ex)
            .arg(file)
            .current_dir(work)
            .stdout(Stdio::null())
            .stderr(Stdio::from(File::create(&errf).map_err(|e| e.to_string())?))
            .spawn()
            .map_err(|e| format!("{}: {e}", ex.display()))?;
        let start = Instant::now();
        let cap = Duration::from_secs(240);
        let status = loop {
            if let Some(s) = child.try_wait().map_err(|e| e.to_string())? {
                break s;
            }
            if start.elapsed() > cap {
                let _ = child.kill(); // our own child
                let _ = child.wait();
                return Err(format!("time cap of {}s exceeded", cap.as_secs()));
            }
            std::thread::sleep(Duration::from_millis(50));
        };
        let err = fs::read(&errf).map_err(|e| e.to_string())?;
        if !status.success() {
            let tail = String::from_utf8_lossy(&err[err.len().saturating_sub(300)..]).into_owned();
            return Err(format!("exit {status}; stderr tail: {tail}"));
        }
        if !String::from_utf8_lossy(&err).trim_end().ends_with("all ok") {
            return Err("did not finish with `all ok`".into());
        }
        Ok(err)
    };
    let a = run_one(&v.exe("unzcrash"), "rust")?;
    let b = run_one(&reference.exe("unzcrash"), "ref")?;
    if a != b {
        let (sa, sb) = (String::from_utf8_lossy(&a), String::from_utf8_lossy(&b));
        let line = sa
            .lines()
            .zip(sb.lines())
            .position(|(x, y)| x != y)
            .map(|i| i + 1);
        return Err(format!(
            "stderr differs from the C reference (first differing line {line:?})"
        ));
    }
    println!(
        "      unzcrash {file}: {} lines of per-bit results, identical to the C reference",
        a.iter().filter(|&&c| c == b'\n').count()
    );
    Ok(())
}

/// dlltest.c: on Windows it loads libbz2 with LoadLibrary; everything else is plain bzopen/bzdopen/bzread/bzwrite.
fn dlltest_roundtrip(v: &Variant, reference: &Variant, work: &Path) -> Result<()> {
    let raw = work.join("sample2.ref");
    let (zr, zc, back) = (
        work.join("dll.rust.bz2"),
        work.join("dll.c.bz2"),
        work.join("dll.back"),
    );
    let dll = |var: &Variant, args: &[&str], i: Option<&Path>, o: Option<&Path>| {
        exec_ok(&var.exe("dlltest"), args, work, i, o)
    };

    // bzopen (file names) in both directions
    dll(v, &["-5", "sample2.ref", "dll.rust.bz2"], None, None)?;
    dll(reference, &["-5", "sample2.ref", "dll.c.bz2"], None, None)?;
    cmp(&zr, &zc).map_err(|e| format!("bzopen: compressed output vs reference: {e}"))?;
    dll(v, &["-d", "dll.rust.bz2", "dll.back"], None, None)?;
    cmp(&back, &raw).map_err(|e| format!("bzopen: round trip: {e}"))?;

    // bzdopen (stdin/stdout descriptors) in both directions
    dll(v, &["-9"], Some(&raw), Some(&zr))?;
    dll(reference, &["-9"], Some(&raw), Some(&zc))?;
    cmp(&zr, &zc).map_err(|e| format!("bzdopen: compressed output vs reference: {e}"))?;
    dll(v, &["-d"], Some(&zr), Some(&back))?;
    cmp(&back, &raw).map_err(|e| format!("bzdopen: round trip: {e}"))
}
