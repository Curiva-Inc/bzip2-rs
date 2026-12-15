//! Differential harness: run the C program (from `bzip2-oracle`) and the Rust port on identical setups in two temp
//! directories and compare exit status, stdout, stderr and the resulting directory contents.
#![allow(dead_code)]

use std::collections::BTreeMap;
use std::io::Write;
use std::os::unix::fs::{symlink, MetadataExt, PermissionsExt};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

static COUNTER: AtomicUsize = AtomicUsize::new(0);

pub enum Pre {
    /// name, content, mode
    File(&'static str, Vec<u8>, u32),
    Symlink(&'static str, &'static str),
    Hardlink(&'static str, &'static str),
    Dir(&'static str),
    /// name, atime/mtime seconds since the epoch
    Times(&'static str, i64),
}

pub struct Case {
    pub arg0: &'static str,
    pub args: Vec<&'static str>,
    pub pre: Vec<Pre>,
    pub stdin: Vec<u8>,
    pub env: Vec<(&'static str, &'static str)>,
}

impl Case {
    pub fn new(args: &[&'static str]) -> Case {
        Case {
            arg0: "bzip2",
            args: args.to_vec(),
            pre: vec![],
            stdin: vec![],
            env: vec![],
        }
    }
    pub fn arg0(mut self, a: &'static str) -> Case {
        self.arg0 = a;
        self
    }
    pub fn file(mut self, name: &'static str, data: &[u8]) -> Case {
        self.pre.push(Pre::File(name, data.to_vec(), 0o644));
        self
    }
    pub fn file_mode(mut self, name: &'static str, data: &[u8], mode: u32) -> Case {
        self.pre.push(Pre::File(name, data.to_vec(), mode));
        self
    }
    pub fn pre(mut self, p: Pre) -> Case {
        self.pre.push(p);
        self
    }
    pub fn stdin(mut self, d: &[u8]) -> Case {
        self.stdin = d.to_vec();
        self
    }
    pub fn env(mut self, k: &'static str, v: &'static str) -> Case {
        self.env.push((k, v));
        self
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Outcome {
    pub code: Option<i32>,
    pub signal: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    /// file name -> (mode, mtime, content, is_symlink/dir marker)
    pub files: BTreeMap<String, (String, u32, i64, Vec<u8>)>,
}

pub fn tempdir(tag: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let d = std::env::temp_dir().join(format!("bzrs-tools-{}-{}-{}", std::process::id(), tag, n));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn set_times(path: &Path, secs: i64) {
    let c = std::ffi::CString::new(path.to_str().unwrap()).unwrap();
    let t = libc::utimbuf {
        actime: secs,
        modtime: secs,
    };
    // SAFETY: valid C string and utimbuf.
    assert_eq!(unsafe { libc::utime(c.as_ptr(), &t) }, 0);
}

fn setup(dir: &Path, pre: &[Pre]) {
    for p in pre {
        match p {
            Pre::File(n, d, m) => {
                std::fs::write(dir.join(n), d).unwrap();
                std::fs::set_permissions(dir.join(n), std::fs::Permissions::from_mode(*m)).unwrap();
            }
            Pre::Symlink(n, t) => symlink(t, dir.join(n)).unwrap(),
            Pre::Hardlink(n, e) => std::fs::hard_link(dir.join(e), dir.join(n)).unwrap(),
            Pre::Dir(n) => std::fs::create_dir(dir.join(n)).unwrap(),
            Pre::Times(n, s) => set_times(&dir.join(n), *s),
        }
    }
    // Files without explicit times would get "now", which differs between the C and the Rust run whenever a second
    // boundary falls between them. Pin them to a fixed old time so that "tool preserved the input's mtime" stays
    // distinguishable from "tool wrote a fresh file" (snapshot() maps every recent mtime to -1).
    for e in std::fs::read_dir(dir).unwrap() {
        let e = e.unwrap();
        let md = std::fs::symlink_metadata(e.path()).unwrap();
        if md.is_file() && md.mtime() > FRESH {
            set_times(&e.path(), 1_600_000_000);
        }
    }
}

/// mtimes above this are "created during the run"; they are compared as one value.
const FRESH: i64 = 1_700_000_000;

fn snapshot(dir: &Path) -> BTreeMap<String, (String, u32, i64, Vec<u8>)> {
    let mut m = BTreeMap::new();
    for e in std::fs::read_dir(dir).unwrap() {
        let e = e.unwrap();
        let name = e.file_name().to_string_lossy().into_owned();
        let md = std::fs::symlink_metadata(e.path()).unwrap();
        let kind = if md.file_type().is_symlink() {
            "symlink"
        } else if md.is_dir() {
            "dir"
        } else {
            "file"
        };
        let content = if md.is_file() {
            std::fs::read(e.path()).unwrap()
        } else {
            vec![]
        };
        m.insert(
            name,
            (
                kind.to_string(),
                md.mode() & 0o7777,
                if md.mtime() > FRESH { -1 } else { md.mtime() },
                content,
            ),
        );
    }
    m
}

pub fn run(exe: &Path, case: &Case, tag: &str) -> Outcome {
    let dir = tempdir(tag);
    setup(&dir, &case.pre);
    let mut cmd = Command::new(exe);
    cmd.arg0(case.arg0)
        .args(&case.args)
        .current_dir(&dir)
        .env_remove("BZIP2")
        .env_remove("BZIP")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in &case.env {
        cmd.env(k, v);
    }
    let mut child = cmd.spawn().unwrap();
    {
        let mut si = child.stdin.take().unwrap();
        let data = case.stdin.clone();
        std::thread::spawn(move || {
            let _ = si.write_all(&data);
        });
    }
    let out = child.wait_with_output().unwrap();
    let files = snapshot(&dir);
    let _ = std::fs::remove_dir_all(&dir);
    Outcome {
        code: out.status.code(),
        signal: out.status.signal(),
        stdout: out.stdout,
        stderr: out.stderr,
        files,
    }
}

/// Run both programs and assert identical outcomes; returns the C outcome for further checks.
pub fn compare(c_exe: &Path, rust_exe: &Path, case: &Case) -> Outcome {
    let c = run(c_exe, case, "c");
    let r = run(rust_exe, case, "rs");
    assert_eq!(
        String::from_utf8_lossy(&r.stderr),
        String::from_utf8_lossy(&c.stderr),
        "stderr differs (left = rust, right = C)"
    );
    assert_eq!(
        r.code, c.code,
        "exit status differs (left = rust, right = C)"
    );
    assert_eq!(r.signal, c.signal, "terminating signal differs");
    assert_eq!(r.stdout, c.stdout, "stdout differs");
    assert_eq!(
        r.files, c.files,
        "directory contents differ (left = rust, right = C)"
    );
    c
}

pub fn sample_text(n: usize, seed: u32) -> Vec<u8> {
    let words = [
        "alpha", "beta", "gamma", "delta", "kidney", "trial", "block", "sort", "\n", "bzip2 ",
    ];
    let mut x = seed.wrapping_mul(2654435761).wrapping_add(12345);
    let mut v = Vec::new();
    while v.len() < n {
        x = x.wrapping_mul(1664525).wrapping_add(1013904223);
        v.extend_from_slice(words[(x >> 24) as usize % words.len()].as_bytes());
        v.push(b' ');
    }
    v.truncate(n);
    v
}

pub fn c_compress(data: &[u8], args: &[&'static str]) -> Vec<u8> {
    let case = Case::new(args).stdin(data);
    run(&bzip2_oracle::bin::bzip2(), &case, "gen").stdout
}
