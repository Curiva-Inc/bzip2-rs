//! Differential harness for the command-line programs: the C executables built by `bzip2-oracle` against the Rust
//! executables of `bzip2-tools`.
//!
//! Every [`Case`] is run twice, once per side, in two separate but identically prepared fresh temporary directories
//! (same relative names, the directory is the working directory of the process).  Everything observable is captured
//! and compared byte for byte: how the process ended (exit code or the signal that killed it), stdout, stderr and a
//! recursive snapshot of the directory afterwards (names, kinds, mode bits, contents, symlink targets, link counts
//! with the hard-link grouping, and mtimes).  A mismatch fails with a readable report.
//!
//! # Which Rust binaries
//!
//! The Rust side is `<target>/release/<bin>` of crate `bzip2-tools`, where `<target>` is derived from the test
//! executable (`<target>/<profile>/deps/<test>`).  We always build with `--release` (one-time `Once`, `cargo build
//! --release -p bzip2-tools`) regardless of the profile of the test itself: the CLI tests move megabytes of data and the
//! debug codec would be slow, and a single fixed profile keeps results independent of how the tests were launched.
//!
//! # Self test of the harness
//!
//! `BZIP2_DIFF_SELF_TEST=1` replaces the Rust binaries by the C ones, so the whole suite must pass with the harness
//! alone (see `tests/cli_meta.rs` for the proof that the comparator really fails on differences).
//!
//! # Normalisation (the complete list)
//!
//! 1. The absolute path of the case directory is replaced by `<CWD>` in stdout and stderr (the two sides run in
//!    different directories).  With relative names it never occurs; it only matters if a test passes an absolute path.
//! 2. mtime of a file that the program *created or touched at run time* (its mtime is within two seconds of the start
//!    of the run, whereas every set-up file has a fixed mtime in 2001) is recorded as `<now>`: such values differ between
//!    any two runs.  A file whose mtime the C program preserves from the input (old value) must be preserved by the Rust
//!    program too, and a file that the C leaves "now" must be "now" in the Rust: both directions are still detected.
//! 3. mtime of directories and the mtime/mode of symlinks (a symlink always has mode 0777) are not recorded; atime and
//!    ctime are not recorded at all (they change whenever a file is read or its metadata is updated, and the C program
//!    does not promise them).
//!
//! Nothing else is normalised.
//!
//! Not testable here: the "compressed data on a terminal" refusals (they need a tty); only the non-tty paths are run.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::io::{Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{symlink, FileTypeExt, MetadataExt, PermissionsExt};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Once};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

extern "C" {
    fn kill(pid: i32, sig: i32) -> i32;
    fn geteuid() -> u32;
}

pub const SIGHUP: i32 = 1;
pub const SIGINT: i32 = 2;
pub const SIGTERM: i32 = 15;

/// mtime (seconds since the epoch) given to every set-up file unless the case says otherwise (2001-09-09).
pub const DEFAULT_MTIME: i64 = 1_000_000_000;

/// True when running as root (permission tests are meaningless then).
pub fn is_root() -> bool {
    // SAFETY: geteuid has no preconditions and cannot fail.
    unsafe { geteuid() == 0 }
}

/// `BZIP2_DIFF_SELF_TEST=1`: the "Rust" side is the C binary.
pub fn self_test() -> bool {
    match std::env::var_os("BZIP2_DIFF_SELF_TEST") {
        Some(v) => !v.is_empty() && v != "0",
        None => false,
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Programs under test
// ---------------------------------------------------------------------------------------------------------------

/// A program of the original distribution and its Rust port.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Bzip2,
    Bzip2Recover,
    SpewG,
    Mk251,
    Unzcrash,
}

impl Tool {
    /// Name of the C program (also the default `argv[0]` of both sides).
    pub fn name(self) -> &'static str {
        match self {
            Tool::Bzip2 => "bzip2",
            Tool::Bzip2Recover => "bzip2recover",
            Tool::SpewG => "spewG",
            Tool::Mk251 => "mk251",
            Tool::Unzcrash => "unzcrash",
        }
    }

    fn rust_bin(self) -> &'static str {
        match self {
            Tool::Bzip2 => "bzip2",
            Tool::Bzip2Recover => "bzip2recover",
            Tool::SpewG => "spewg",
            Tool::Mk251 => "mk251",
            Tool::Unzcrash => "unzcrash",
        }
    }

    pub fn c_path(self) -> PathBuf {
        match self {
            Tool::Bzip2 => bzip2_oracle::bin::bzip2(),
            Tool::Bzip2Recover => bzip2_oracle::bin::bzip2recover(),
            Tool::SpewG => bzip2_oracle::bin::spew_g(),
            Tool::Mk251 => bzip2_oracle::bin::mk251(),
            Tool::Unzcrash => bzip2_oracle::bin::unzcrash(),
        }
    }

    pub fn rust_path(self) -> PathBuf {
        if self_test() {
            return self.c_path();
        }
        ensure_rust_built();
        let p = rust_target_dir().join("release").join(self.rust_bin());
        assert!(
            p.exists(),
            "Rust binary {} does not exist after `cargo build --release -p bzip2-tools`",
            p.display()
        );
        p
    }
}

/// `<target>/` derived from the test executable.  Classic layout: `<target>/<profile>/deps/<test>`; newer cargo with a
/// separate build directory puts it under `<target>/<profile>/build/...`.  Both have the profile directory
/// (`debug`, `release` or a custom profile name) directly below `<target>`: we take the nearest ancestor that is
/// `deps` or `build` and go up two levels.
fn rust_target_dir() -> PathBuf {
    let exe = std::env::current_exe().expect("current_exe");
    let mut dir = exe.parent();
    while let Some(d) = dir {
        if d.file_name().is_some_and(|n| n == "deps" || n == "build") {
            return d
                .parent()
                .and_then(|p| p.parent())
                .expect("target dir above the profile dir")
                .to_path_buf();
        }
        dir = d.parent();
    }
    panic!(
        "cannot find a `deps` or `build` directory above {}",
        exe.display()
    );
}

fn ensure_rust_built() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let cargo = std::env::var_os("CARGO").unwrap_or_else(|| OsString::from("cargo"));
        let manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../Cargo.toml");
        let status = Command::new(cargo)
            .args(["build", "--release", "-p", "bzip2-tools", "--manifest-path"])
            .arg(&manifest)
            .arg("--target-dir")
            .arg(rust_target_dir())
            .status()
            .expect("cannot run cargo");
        assert!(
            status.success(),
            "`cargo build --release -p bzip2-tools` failed"
        );
    });
}

/// Which executable runs a case.
#[derive(Clone, Debug)]
pub enum Side {
    C,
    Rust,
    /// An arbitrary executable (used by the harness meta-tests).
    Exe(PathBuf),
}

impl Side {
    fn name(&self) -> String {
        match self {
            Side::C => "C".into(),
            Side::Rust => {
                if self_test() {
                    "Rust(=C, self-test)".into()
                } else {
                    "Rust".into()
                }
            }
            Side::Exe(p) => format!("exe {}", p.display()),
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Cases
// ---------------------------------------------------------------------------------------------------------------

/// One thing to prepare in the working directory before the program runs.
#[derive(Clone, Debug)]
pub enum Item {
    File {
        path: String,
        data: Arc<[u8]>,
        mode: u32,
        mtime: i64,
    },
    Dir {
        path: String,
        mode: u32,
    },
    Symlink {
        path: String,
        target: String,
    },
    Hardlink {
        path: String,
        existing: String,
    },
}

/// Signal to deliver to the child (the process we started, by pid) once a condition holds.
#[derive(Clone, Debug)]
pub struct Interrupt {
    pub signal: i32,
    /// wait until this relative path exists and is non-empty
    pub wait_file_nonempty: Option<String>,
    /// wait until at least this many bytes were read from the child's stdout
    pub wait_stdout_bytes: usize,
}

#[derive(Clone, Debug)]
pub struct Case {
    pub label: String,
    pub tool: Tool,
    pub argv0: Option<String>,
    pub args: Vec<OsString>,
    pub stdin: Arc<[u8]>,
    pub env: Vec<(String, String)>,
    pub setup: Vec<Item>,
    pub timeout: Duration,
    pub interrupt: Option<Interrupt>,
    /// connect stdout to /dev/full (every write fails with ENOSPC) instead of a pipe
    pub stdout_dev_full: bool,
}

impl Case {
    pub fn new(tool: Tool, label: impl Into<String>) -> Case {
        Case {
            label: label.into(),
            tool,
            argv0: None,
            args: Vec::new(),
            stdin: Arc::from(Vec::new()),
            env: Vec::new(),
            setup: Vec::new(),
            timeout: Duration::from_secs(120),
            interrupt: None,
            stdout_dev_full: false,
        }
    }
    /// A `bzip2` case labelled with its own command line.
    pub fn bzip2(args: &[&str]) -> Case {
        Case::new(Tool::Bzip2, args.join(" ")).args(args)
    }
    pub fn recover(args: &[&str]) -> Case {
        Case::new(Tool::Bzip2Recover, format!("recover {}", args.join(" "))).args(args)
    }
    pub fn label(mut self, l: impl Into<String>) -> Case {
        self.label = l.into();
        self
    }
    pub fn args(mut self, a: &[&str]) -> Case {
        self.args = a.iter().map(OsString::from).collect();
        self
    }
    pub fn push_arg(mut self, a: impl Into<OsString>) -> Case {
        self.args.push(a.into());
        self
    }
    pub fn argv0(mut self, a: &str) -> Case {
        self.argv0 = Some(a.to_string());
        self
    }
    pub fn stdin(mut self, d: impl AsRef<[u8]>) -> Case {
        self.stdin = Arc::from(d.as_ref());
        self
    }
    pub fn stdin_arc(mut self, d: &Arc<[u8]>) -> Case {
        self.stdin = d.clone();
        self
    }
    pub fn env(mut self, k: &str, v: &str) -> Case {
        self.env.push((k.to_string(), v.to_string()));
        self
    }
    pub fn timeout(mut self, secs: u64) -> Case {
        self.timeout = Duration::from_secs(secs);
        self
    }
    pub fn file(self, path: &str, data: impl AsRef<[u8]>) -> Case {
        self.file_full(path, Arc::from(data.as_ref()), 0o644, DEFAULT_MTIME)
    }
    pub fn file_arc(self, path: &str, data: &Arc<[u8]>) -> Case {
        self.file_full(path, data.clone(), 0o644, DEFAULT_MTIME)
    }
    pub fn file_mode(self, path: &str, data: impl AsRef<[u8]>, mode: u32) -> Case {
        self.file_full(path, Arc::from(data.as_ref()), mode, DEFAULT_MTIME)
    }
    pub fn file_mtime(self, path: &str, data: impl AsRef<[u8]>, mtime: i64) -> Case {
        self.file_full(path, Arc::from(data.as_ref()), 0o644, mtime)
    }
    pub fn file_full(mut self, path: &str, data: Arc<[u8]>, mode: u32, mtime: i64) -> Case {
        self.setup.push(Item::File {
            path: path.to_string(),
            data,
            mode,
            mtime,
        });
        self
    }
    pub fn dir(self, path: &str) -> Case {
        self.dir_mode(path, 0o755)
    }
    pub fn dir_mode(mut self, path: &str, mode: u32) -> Case {
        self.setup.push(Item::Dir {
            path: path.to_string(),
            mode,
        });
        self
    }
    pub fn symlink(mut self, path: &str, target: &str) -> Case {
        self.setup.push(Item::Symlink {
            path: path.to_string(),
            target: target.to_string(),
        });
        self
    }
    pub fn hardlink(mut self, path: &str, existing: &str) -> Case {
        self.setup.push(Item::Hardlink {
            path: path.to_string(),
            existing: existing.to_string(),
        });
        self
    }
    pub fn stdout_dev_full(mut self) -> Case {
        self.stdout_dev_full = true;
        self
    }
    pub fn interrupt(mut self, i: Interrupt) -> Case {
        self.interrupt = Some(i);
        self
    }

    fn describe(&self) -> String {
        let mut s = String::new();
        s.push_str(&format!("  tool:  {}\n", self.tool.name()));
        s.push_str(&format!(
            "  argv0: {:?}\n",
            self.argv0.as_deref().unwrap_or(self.tool.name())
        ));
        let args: Vec<String> = self.args.iter().map(|a| fmt_arg(a)).collect();
        s.push_str(&format!("  args:  [{}]\n", args.join(", ")));
        s.push_str(&format!(
            "  env:   {:?} (environment otherwise cleared)\n",
            self.env
        ));
        s.push_str(&format!(
            "  stdin: {} bytes{}\n",
            self.stdin.len(),
            preview(&self.stdin)
        ));
        for it in &self.setup {
            match it {
                Item::File {
                    path,
                    data,
                    mode,
                    mtime,
                } => s.push_str(&format!(
                    "  setup: file {path:?} {} bytes mode {mode:04o} mtime {mtime}{}\n",
                    data.len(),
                    preview(data)
                )),
                Item::Dir { path, mode } => {
                    s.push_str(&format!("  setup: dir {path:?} mode {mode:04o}\n"))
                }
                Item::Symlink { path, target } => {
                    s.push_str(&format!("  setup: symlink {path:?} -> {target:?}\n"))
                }
                Item::Hardlink { path, existing } => {
                    s.push_str(&format!("  setup: hardlink {path:?} = {existing:?}\n"))
                }
            }
        }
        s
    }
}

fn fmt_arg(a: &OsString) -> String {
    let b = a.as_bytes();
    if b.len() > 120 {
        format!(
            "{:?}...({} bytes)",
            String::from_utf8_lossy(&b[..60]),
            b.len()
        )
    } else {
        format!("{:?}", String::from_utf8_lossy(b))
    }
}

fn preview(d: &[u8]) -> String {
    if d.is_empty() {
        return String::new();
    }
    let n = d.len().min(24);
    format!(
        "  [{}{}]",
        esc(&d[..n]),
        if d.len() > n { "..." } else { "" }
    )
}

fn esc(b: &[u8]) -> String {
    let mut s = String::new();
    for &c in b {
        match c {
            b'\n' => s.push_str("\\n"),
            b'\t' => s.push_str("\\t"),
            b'\\' => s.push_str("\\\\"),
            0x20..=0x7e => s.push(c as char),
            _ => s.push_str(&format!("\\x{c:02x}")),
        }
    }
    s
}

// ---------------------------------------------------------------------------------------------------------------
// Directory snapshot
// ---------------------------------------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    File,
    Dir,
    Symlink(PathBuf),
    Other(u32),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Mtime {
    /// not recorded (directories, symlinks)
    Skip,
    /// the mtime the file has
    At(i64, i64),
    /// the file was created or modified by the run itself (normalisation 2)
    Now,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub kind: Kind,
    pub mode: u32,
    pub nlink: u64,
    /// index of the hard-link group (regular files with nlink > 1), by order of first path
    pub group: Option<usize>,
    pub mtime: Mtime,
    pub data: Vec<u8>,
}

pub type Snapshot = BTreeMap<String, Entry>;

fn take_snapshot(root: &Path, start_secs: i64) -> Snapshot {
    let mut raw: BTreeMap<String, (Entry, (u64, u64))> = BTreeMap::new();
    walk(root, root, start_secs, &mut raw);
    let mut groups: BTreeMap<(u64, u64), usize> = BTreeMap::new();
    let mut out = Snapshot::new();
    for (p, (mut e, id)) in raw {
        if e.kind == Kind::File && e.nlink > 1 {
            let n = groups.len();
            e.group = Some(*groups.entry(id).or_insert(n));
        }
        out.insert(p, e);
    }
    out
}

fn walk(root: &Path, dir: &Path, start_secs: i64, out: &mut BTreeMap<String, (Entry, (u64, u64))>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    let mut names: Vec<_> = rd.flatten().map(|e| e.path()).collect();
    names.sort();
    for p in names {
        let Ok(md) = fs::symlink_metadata(&p) else {
            continue;
        };
        let rel = p.strip_prefix(root).unwrap().to_string_lossy().into_owned();
        let ft = md.file_type();
        let mut e = Entry {
            kind: Kind::Other(md.mode() & 0o170000),
            mode: md.mode() & 0o7777,
            nlink: md.nlink(),
            group: None,
            mtime: Mtime::Skip,
            data: Vec::new(),
        };
        let file_mtime = if md.mtime() >= start_secs - 2 {
            Mtime::Now
        } else {
            Mtime::At(md.mtime(), md.mtime_nsec())
        };
        if ft.is_symlink() {
            e.kind = Kind::Symlink(fs::read_link(&p).unwrap_or_default());
            e.mode = 0;
        } else if ft.is_dir() {
            e.kind = Kind::Dir;
        } else if ft.is_file() {
            e.kind = Kind::File;
            e.mtime = file_mtime;
            e.data = fs::read(&p).unwrap_or_else(|err| format!("<unreadable: {err}>").into_bytes());
        } else if ft.is_fifo() || ft.is_socket() || ft.is_block_device() || ft.is_char_device() {
            e.mtime = file_mtime;
        }
        let id = (md.dev(), md.ino());
        let is_dir = ft.is_dir();
        out.insert(rel, (e, id));
        if is_dir {
            walk(root, &p, start_secs, out);
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Running
// ---------------------------------------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    Exit(i32),
    Signal(i32),
    TimedOut,
}

#[derive(Clone, Debug)]
pub struct Outcome {
    pub status: Status,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub files: Snapshot,
    /// the interrupt signal was actually delivered
    pub signal_sent: bool,
}

struct TempDir(PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        if std::env::var_os("BZIP2_DIFF_KEEP").is_some() {
            eprintln!("kept {}", self.0.display());
            return;
        }
        make_writable(&self.0);
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn make_writable(p: &Path) {
    if let Ok(md) = fs::symlink_metadata(p) {
        if md.is_dir() {
            let _ = fs::set_permissions(p, fs::Permissions::from_mode(0o700));
            if let Ok(rd) = fs::read_dir(p) {
                for e in rd.flatten() {
                    make_writable(&e.path());
                }
            }
        }
    }
}

fn new_tempdir() -> TempDir {
    static N: AtomicU64 = AtomicU64::new(0);
    let n = N.fetch_add(1, Ordering::SeqCst);
    let p = std::env::temp_dir().join(format!("bzip2-difftest-{}-{}", std::process::id(), n));
    fs::create_dir_all(&p).expect("create case dir");
    TempDir(p)
}

fn apply_setup(root: &Path, items: &[Item]) {
    let mut dir_modes: Vec<(PathBuf, u32)> = Vec::new();
    for it in items {
        match it {
            Item::File {
                path,
                data,
                mode,
                mtime,
            } => {
                let p = root.join(path);
                if let Some(par) = p.parent() {
                    fs::create_dir_all(par).unwrap();
                }
                let mut f =
                    fs::File::create(&p).unwrap_or_else(|e| panic!("setup file {path}: {e}"));
                f.write_all(data).unwrap();
                let t = UNIX_EPOCH + Duration::from_secs(*mtime as u64);
                f.set_times(fs::FileTimes::new().set_accessed(t).set_modified(t))
                    .unwrap();
                drop(f);
                fs::set_permissions(&p, fs::Permissions::from_mode(*mode)).unwrap();
            }
            Item::Dir { path, mode } => {
                let p = root.join(path);
                fs::create_dir_all(&p).unwrap();
                dir_modes.push((p, *mode));
            }
            Item::Symlink { path, target } => {
                let p = root.join(path);
                if let Some(par) = p.parent() {
                    fs::create_dir_all(par).unwrap();
                }
                symlink(target, &p).unwrap_or_else(|e| panic!("setup symlink {path}: {e}"));
            }
            Item::Hardlink { path, existing } => {
                fs::hard_link(root.join(existing), root.join(path))
                    .unwrap_or_else(|e| panic!("setup hardlink {path}: {e}"));
            }
        }
    }
    for (p, m) in dir_modes.iter().rev() {
        fs::set_permissions(p, fs::Permissions::from_mode(*m)).unwrap();
    }
}

fn replace_all(hay: &[u8], needle: &[u8], with: &[u8]) -> Vec<u8> {
    if needle.is_empty() {
        return hay.to_vec();
    }
    let mut out = Vec::with_capacity(hay.len());
    let mut i = 0;
    while i < hay.len() {
        if hay[i..].starts_with(needle) {
            out.extend_from_slice(with);
            i += needle.len();
        } else {
            out.push(hay[i]);
            i += 1;
        }
    }
    out
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

/// Run one case on one side in a fresh temporary directory.
pub fn run(case: &Case, side: &Side) -> Outcome {
    let exe = match side {
        Side::C => case.tool.c_path(),
        Side::Rust => case.tool.rust_path(),
        Side::Exe(p) => p.clone(),
    };
    let td = new_tempdir();
    let root = td.0.clone();
    let start = now_secs();
    apply_setup(&root, &case.setup);

    let mut cmd = Command::new(&exe);
    cmd.arg0(case.argv0.as_deref().unwrap_or(case.tool.name()))
        .args(&case.args)
        .env_clear()
        .envs(case.env.iter().map(|(k, v)| (k, v)))
        .current_dir(&root)
        .stdin(Stdio::piped())
        .stderr(Stdio::piped());
    if case.stdout_dev_full {
        let full = fs::OpenOptions::new()
            .write(true)
            .open("/dev/full")
            .expect("open /dev/full");
        cmd.stdout(Stdio::from(full));
    } else {
        cmd.stdout(Stdio::piped());
    }
    let mut child = cmd
        .spawn()
        .unwrap_or_else(|e| panic!("cannot spawn {}: {e}", exe.display()));
    let pid = child.id() as i32;

    let mut stdin = child.stdin.take().unwrap();
    let data = case.stdin.clone();
    let w = std::thread::spawn(move || {
        // The child may exit (or be killed) before reading everything: ignore EPIPE.
        let _ = stdin.write_all(&data);
    });
    let counter = Arc::new(AtomicUsize::new(0));
    let so = child.stdout.take();
    let c2 = counter.clone();
    let r_out = std::thread::spawn(move || {
        let mut v = Vec::new();
        let Some(mut so) = so else { return v };
        let mut buf = vec![0u8; 1 << 16];
        loop {
            match so.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    v.extend_from_slice(&buf[..n]);
                    c2.store(v.len(), Ordering::SeqCst);
                }
            }
        }
        v
    });
    let mut se = child.stderr.take().unwrap();
    let r_err = std::thread::spawn(move || {
        let mut v = Vec::new();
        let _ = se.read_to_end(&mut v);
        v
    });

    let started = Instant::now();
    let mut sent = false;
    let mut spins = 0u64;
    let mut timed_out = false;
    let st = loop {
        if let Some(st) = child.try_wait().expect("try_wait") {
            break st;
        }
        if let Some(i) = &case.interrupt {
            if !sent {
                let file_ok = match &i.wait_file_nonempty {
                    Some(f) => fs::metadata(root.join(f))
                        .map(|m| m.len() > 0)
                        .unwrap_or(false),
                    None => true,
                };
                if file_ok && counter.load(Ordering::SeqCst) >= i.wait_stdout_bytes {
                    // SAFETY: `pid` is the id of the child process we spawned and have not yet reaped
                    // (try_wait returned None just above), so it cannot have been recycled.
                    unsafe { kill(pid, i.signal) };
                    sent = true;
                }
            }
        }
        if started.elapsed() > case.timeout {
            // Child::kill only ever signals the process this harness started.
            let _ = child.kill();
            timed_out = true;
            break child.wait().expect("wait");
        }
        spins += 1;
        std::thread::sleep(Duration::from_micros((100 + spins * 20).min(2000)));
    };
    let _ = w.join();
    let stdout = r_out.join().unwrap();
    let stderr = r_err.join().unwrap();
    let files = take_snapshot(&root, start);
    let rootb = root.as_os_str().as_bytes().to_vec();
    let status = if timed_out {
        Status::TimedOut
    } else if let Some(sig) = st.signal() {
        Status::Signal(sig)
    } else {
        Status::Exit(st.code().unwrap_or(-1))
    };
    Outcome {
        status,
        stdout: replace_all(&stdout, &rootb, b"<CWD>"),
        stderr: replace_all(&stderr, &rootb, b"<CWD>"),
        files,
        signal_sent: sent,
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Comparison
// ---------------------------------------------------------------------------------------------------------------

/// Describe how two byte strings differ (empty string if equal).
pub fn diff_bytes(a: &[u8], b: &[u8]) -> String {
    if a == b {
        return String::new();
    }
    let first = a
        .iter()
        .zip(b.iter())
        .position(|(x, y)| x != y)
        .unwrap_or(a.len().min(b.len()));
    let lo = first.saturating_sub(24);
    let ctx = |d: &[u8]| -> String {
        let hi = (first + 40).min(d.len());
        if lo >= hi {
            "<ends before here>".to_string()
        } else {
            format!("{:?}", esc(&d[lo..hi]))
        }
    };
    let mut s = format!(
        "lengths {} vs {}, first difference at byte {first}\n        A[{lo}..]: {}\n        B[{lo}..]: {}",
        a.len(),
        b.len(),
        ctx(a),
        ctx(b)
    );
    if a.len() <= 3000 && b.len() <= 3000 {
        s.push_str(&format!(
            "\n        A full: {:?}\n        B full: {:?}",
            esc(a),
            esc(b)
        ));
    }
    s
}

fn fmt_status(s: &Status) -> String {
    match s {
        Status::Exit(c) => format!("exit {c}"),
        Status::Signal(n) => format!("killed by signal {n}"),
        Status::TimedOut => "TIMED OUT".into(),
    }
}

fn fmt_mtime(m: &Mtime) -> String {
    match m {
        Mtime::Skip => "-".into(),
        Mtime::At(s, n) => format!("{s}.{n:09}"),
        Mtime::Now => "<now>".into(),
    }
}

/// Differences between two directory snapshots (A = reference, B = system under test).
pub fn diff_snapshots(a: &Snapshot, b: &Snapshot) -> Vec<String> {
    let mut out = Vec::new();
    let mut paths: Vec<&String> = a.keys().chain(b.keys()).collect();
    paths.sort();
    paths.dedup();
    for p in paths {
        match (a.get(p), b.get(p)) {
            (Some(x), None) => out.push(format!(
                "path {p:?}: only in A ({:?}, {} bytes)",
                x.kind,
                x.data.len()
            )),
            (None, Some(y)) => out.push(format!(
                "path {p:?}: only in B ({:?}, {} bytes)",
                y.kind,
                y.data.len()
            )),
            (Some(x), Some(y)) => {
                if x == y {
                    continue;
                }
                if x.kind != y.kind {
                    out.push(format!("path {p:?}: kind {:?} vs {:?}", x.kind, y.kind));
                }
                if x.mode != y.mode {
                    out.push(format!("path {p:?}: mode {:04o} vs {:04o}", x.mode, y.mode));
                }
                if x.nlink != y.nlink {
                    out.push(format!("path {p:?}: link count {} vs {}", x.nlink, y.nlink));
                }
                if x.group != y.group {
                    out.push(format!(
                        "path {p:?}: hard-link group {:?} vs {:?}",
                        x.group, y.group
                    ));
                }
                if x.mtime != y.mtime {
                    out.push(format!(
                        "path {p:?}: mtime {} vs {}",
                        fmt_mtime(&x.mtime),
                        fmt_mtime(&y.mtime)
                    ));
                }
                if x.data != y.data {
                    out.push(format!(
                        "path {p:?}: contents differ: {}",
                        diff_bytes(&x.data, &y.data)
                    ));
                }
            }
            (None, None) => unreachable!(),
        }
    }
    out
}

/// Differences between two outcomes (A = reference, B = system under test). Empty when identical.
pub fn diff_outcomes(a: &Outcome, b: &Outcome) -> Vec<String> {
    let mut out = Vec::new();
    if a.status != b.status {
        out.push(format!(
            "status: A {} vs B {}",
            fmt_status(&a.status),
            fmt_status(&b.status)
        ));
    }
    if a.stdout != b.stdout {
        out.push(format!("stdout: {}", diff_bytes(&a.stdout, &b.stdout)));
    }
    if a.stderr != b.stderr {
        out.push(format!("stderr: {}", diff_bytes(&a.stderr, &b.stderr)));
    }
    out.extend(diff_snapshots(&a.files, &b.files));
    out
}

fn report(case: &Case, a: &Side, b: &Side, diffs: &[String]) -> String {
    let mut s = format!(
        "MISMATCH [{}]\n  A = {}   B = {}\n",
        case.label,
        a.name(),
        b.name()
    );
    s.push_str(&case.describe());
    s.push_str("  differences:\n");
    for d in diffs {
        s.push_str("    - ");
        s.push_str(d);
        s.push('\n');
    }
    s
}

/// Run `case` on sides `a` (reference) and `b` and return both outcomes, or the report of the differences.
pub fn compare_sides(case: &Case, a: &Side, b: &Side) -> Result<Outcome, String> {
    let oa = run(case, a);
    let ob = run(case, b);
    let mut diffs = diff_outcomes(&oa, &ob);
    if oa.status == Status::TimedOut || ob.status == Status::TimedOut {
        diffs.push("a run timed out".into());
    }
    if diffs.is_empty() {
        Ok(oa)
    } else {
        Err(report(case, a, b, &diffs))
    }
}

/// C against Rust.  Returns the (identical) outcome.
pub fn compare(case: &Case) -> Result<Outcome, String> {
    compare_sides(case, &Side::C, &Side::Rust)
}

/// Like [`compare`] but panics with the report.
pub fn check(case: &Case) -> Outcome {
    match compare(case) {
        Ok(o) => o,
        Err(e) => panic!("{e}"),
    }
}

/// Counters over a table of cases, from the reference (C) outcomes.
#[derive(Default, Debug)]
pub struct Stats {
    pub cases: usize,
    pub exit0: usize,
    pub exit_nonzero: usize,
    pub signalled: usize,
    pub stderr_nonempty: usize,
    pub stdout_nonempty: usize,
}

/// Result of [`run_table_collect`].
pub struct TableResult {
    pub stats: Stats,
    /// the reference (C) outcome of every case that matched, in case order (`None` for mismatching cases)
    pub outcomes: Vec<Option<Outcome>>,
    pub failures: Vec<String>,
}

impl TableResult {
    /// Panic with the first reports if any case mismatched.
    pub fn assert_ok(&self, name: &str) {
        if self.failures.is_empty() {
            return;
        }
        let mut msg = format!("{name}: {} cases MISMATCH\n\n", self.failures.len());
        for f in self.failures.iter().take(12) {
            msg.push_str(f);
            msg.push('\n');
        }
        if self.failures.len() > 12 {
            msg.push_str(&format!("... and {} more\n", self.failures.len() - 12));
        }
        panic!("{msg}");
    }
}

/// Run all cases on several worker threads, print the case count and statistics; never panics on a mismatch.
pub fn run_table_collect(name: &str, cases: Vec<Case>) -> TableResult {
    let n = cases.len();
    let next = AtomicUsize::new(0);
    let failures: Mutex<Vec<String>> = Mutex::new(Vec::new());
    let stats = Mutex::new(Stats::default());
    let outcomes: Mutex<Vec<Option<Outcome>>> = Mutex::new(vec![None; n]);
    let workers = std::thread::available_parallelism()
        .map_or(4, |n| n.get())
        .min(8);
    std::thread::scope(|s| {
        for _ in 0..workers {
            s.spawn(|| loop {
                let i = next.fetch_add(1, Ordering::SeqCst);
                if i >= n {
                    break;
                }
                match compare(&cases[i]) {
                    Ok(o) => {
                        let mut st = stats.lock().unwrap();
                        st.cases += 1;
                        match o.status {
                            Status::Exit(0) => st.exit0 += 1,
                            Status::Exit(_) => st.exit_nonzero += 1,
                            _ => st.signalled += 1,
                        }
                        st.stderr_nonempty += usize::from(!o.stderr.is_empty());
                        st.stdout_nonempty += usize::from(!o.stdout.is_empty());
                        drop(st);
                        if KEEP_OUTCOMES.load(Ordering::SeqCst) {
                            outcomes.lock().unwrap()[i] = Some(o);
                        }
                    }
                    Err(e) => failures.lock().unwrap().push(e),
                }
            });
        }
    });
    let stats = stats.into_inner().unwrap();
    let failures = failures.into_inner().unwrap();
    let mode = if self_test() {
        " [SELF-TEST: Rust side = C binaries]"
    } else {
        ""
    };
    println!(
        "{name}: {n} cases{mode}; reference outcomes: {} exit 0, {} exit != 0, {} killed by signal, {} wrote stderr, {} wrote stdout; {} MISMATCHES",
        stats.exit0,
        stats.exit_nonzero,
        stats.signalled,
        stats.stderr_nonempty,
        stats.stdout_nonempty,
        failures.len()
    );
    TableResult {
        stats,
        outcomes: outcomes.into_inner().unwrap(),
        failures,
    }
}

static KEEP_OUTCOMES: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Like [`run_table_collect`] but keeps the reference outcomes (memory heavy: use for small tables only).
pub fn run_table_keep(name: &str, cases: Vec<Case>) -> TableResult {
    KEEP_OUTCOMES.store(true, Ordering::SeqCst);
    let r = run_table_collect(name, cases);
    KEEP_OUTCOMES.store(false, Ordering::SeqCst);
    r
}

/// Run all cases, print the case count and statistics, and panic with the first reports if any case differs.
pub fn run_table(name: &str, cases: Vec<Case>) -> Stats {
    let r = run_table_collect(name, cases);
    r.assert_ok(name);
    r.stats
}

// ---------------------------------------------------------------------------------------------------------------
// Streaming comparison of programs with huge stdout (spewG, mk251)
// ---------------------------------------------------------------------------------------------------------------

/// Run the C and the Rust program concurrently on the same arguments and compare stdout chunk by chunk in lock step
/// (never holding more than a few MiB), then exit status and stderr.  Returns the number of bytes compared.
/// A watchdog kills (only) the two children we started after `timeout`.
pub fn compare_stream(tool: Tool, args: &[&str], timeout: Duration) -> Result<u64, String> {
    use std::sync::mpsc::sync_channel;
    let spawn = |exe: PathBuf| -> std::process::Child {
        Command::new(&exe)
            .arg0(tool.name())
            .args(args)
            .env_clear()
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap_or_else(|e| panic!("cannot spawn {}: {e}", exe.display()))
    };
    let mut cc = spawn(tool.c_path());
    let mut rc = spawn(tool.rust_path());
    let (cpid, rpid) = (cc.id() as i32, rc.id() as i32);
    let finished = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let timed_out = Arc::new(std::sync::atomic::AtomicBool::new(false));

    let reader = |mut r: Box<dyn Read + Send>| {
        let (tx, rx) = sync_channel::<Vec<u8>>(4);
        let h = std::thread::spawn(move || loop {
            let mut buf = vec![0u8; 1 << 20];
            let mut n = 0;
            while n < buf.len() {
                match r.read(&mut buf[n..]) {
                    Ok(0) | Err(_) => break,
                    Ok(k) => n += k,
                }
            }
            buf.truncate(n);
            let last = n < (1 << 20);
            if tx.send(buf).is_err() || last {
                break;
            }
        });
        (rx, h)
    };
    let (crx, ch) = reader(Box::new(cc.stdout.take().unwrap()));
    let (rrx, rh) = reader(Box::new(rc.stdout.take().unwrap()));
    let mut cerr = cc.stderr.take().unwrap();
    let mut rerr = rc.stderr.take().unwrap();
    let ceh = std::thread::spawn(move || {
        let mut v = Vec::new();
        let _ = cerr.read_to_end(&mut v);
        v
    });
    let reh = std::thread::spawn(move || {
        let mut v = Vec::new();
        let _ = rerr.read_to_end(&mut v);
        v
    });
    let (f2, t2) = (finished.clone(), timed_out.clone());
    let wd = std::thread::spawn(move || {
        let t0 = Instant::now();
        while !f2.load(Ordering::SeqCst) {
            if t0.elapsed() > timeout {
                t2.store(true, Ordering::SeqCst);
                // SAFETY: both pids are children of this process that are only reaped after `finished` is set
                // (see below), so they cannot have been recycled while this loop runs.
                unsafe {
                    kill(cpid, 9);
                    kill(rpid, 9);
                }
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    });

    let mut total = 0u64;
    let mut problem: Option<String> = None;
    loop {
        let a = crx.recv().unwrap_or_default();
        let b = rrx.recv().unwrap_or_default();
        if a != b {
            let first = a
                .iter()
                .zip(b.iter())
                .position(|(x, y)| x != y)
                .unwrap_or(a.len().min(b.len()));
            problem = Some(format!(
                "stdout differs at byte {}: C chunk {} bytes, Rust chunk {} bytes",
                total + first as u64,
                a.len(),
                b.len()
            ));
            break;
        }
        total += a.len() as u64;
        if a.len() < (1 << 20) {
            break;
        }
    }
    if problem.is_some() {
        // Kill only the two children we started; the reader threads then see EOF.
        let _ = cc.kill();
        let _ = rc.kill();
    }
    drop(crx);
    drop(rrx);
    let cs = cc.wait().expect("wait C");
    let rs = rc.wait().expect("wait Rust");
    finished.store(true, Ordering::SeqCst);
    let _ = wd.join();
    let _ = ch.join();
    let _ = rh.join();
    let cerr = ceh.join().unwrap();
    let rerr = reh.join().unwrap();
    let mut diffs = Vec::new();
    if timed_out.load(Ordering::SeqCst) {
        diffs.push(format!("timed out after {timeout:?}"));
    }
    if let Some(p) = problem {
        diffs.push(p);
    }
    let st = |s: &std::process::ExitStatus| match s.signal() {
        Some(n) => Status::Signal(n),
        None => Status::Exit(s.code().unwrap_or(-1)),
    };
    if st(&cs) != st(&rs) && diffs.is_empty() {
        diffs.push(format!(
            "status: C {} vs Rust {}",
            fmt_status(&st(&cs)),
            fmt_status(&st(&rs))
        ));
    }
    if cerr != rerr {
        diffs.push(format!("stderr: {}", diff_bytes(&cerr, &rerr)));
    }
    if diffs.is_empty() {
        Ok(total)
    } else {
        Err(format!(
            "MISMATCH [stream {} {:?}] after {total} bytes\n  {}",
            tool.name(),
            args,
            diffs.join("\n  ")
        ))
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Small deterministic corpus generator (independent of the library tests' corpus)
// ---------------------------------------------------------------------------------------------------------------

/// splitmix64.
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0xD1B5_4A32_D192_ED03)
    }
    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    pub fn below(&mut self, n: u64) -> u64 {
        self.next_u64() % n.max(1)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Corpus {
    Text,
    Random,
    Runs,
    Zeros,
    Mixed,
}

impl Corpus {
    pub fn name(self) -> &'static str {
        match self {
            Corpus::Text => "text",
            Corpus::Random => "random",
            Corpus::Runs => "runs",
            Corpus::Zeros => "zeros",
            Corpus::Mixed => "mixed",
        }
    }
}

pub fn gen_random(len: usize, seed: u64) -> Vec<u8> {
    let mut r = Rng::new(seed);
    let mut v = Vec::with_capacity(len);
    while v.len() < len {
        v.extend_from_slice(&r.next_u64().to_le_bytes());
    }
    v.truncate(len);
    v
}

pub fn gen_text(len: usize, seed: u64) -> Vec<u8> {
    let mut r = Rng::new(seed);
    let vocab: Vec<Vec<u8>> = (0..800)
        .map(|_| {
            let l = 2 + r.below(9) as usize;
            (0..l).map(|_| b'a' + r.below(26) as u8).collect()
        })
        .collect();
    let mut v = Vec::with_capacity(len + 16);
    let mut col = 0;
    while v.len() < len {
        let x = r.below(1 << 20) as f64 / (1u64 << 20) as f64;
        let w = &vocab[((x * x * x) * vocab.len() as f64) as usize];
        v.extend_from_slice(w);
        col += w.len() + 1;
        if col > 70 {
            v.push(b'\n');
            col = 0;
        } else {
            v.push(b' ');
        }
    }
    v.truncate(len);
    v
}

pub fn gen_runs(len: usize, seed: u64) -> Vec<u8> {
    let mut r = Rng::new(seed);
    let mut v = Vec::with_capacity(len + 600);
    while v.len() < len {
        let b = r.below(256) as u8;
        let l = match r.below(8) {
            0 => 1 + r.below(3),
            1 => 4 + r.below(2),
            2 => 250 + r.below(12),
            3 => 1 + r.below(2000),
            _ => 1 + r.below(40),
        } as usize;
        v.extend(std::iter::repeat_n(b, l));
    }
    v.truncate(len);
    v
}

pub fn gen_mixed(len: usize, seed: u64) -> Vec<u8> {
    let mut r = Rng::new(seed);
    let mut v = Vec::with_capacity(len + 70_000);
    let mut k = 0;
    while v.len() < len {
        let l = 1 + r.below(60_000) as usize;
        let s = seed.wrapping_add(k);
        k += 1;
        let seg = match r.below(4) {
            0 => gen_text(l, s),
            1 => gen_random(l, s),
            2 => gen_runs(l, s),
            _ => vec![r.below(256) as u8; l],
        };
        v.extend_from_slice(&seg);
    }
    v.truncate(len);
    v
}

pub fn gen(kind: Corpus, len: usize, seed: u64) -> Vec<u8> {
    match kind {
        Corpus::Text => gen_text(len, seed),
        Corpus::Random => gen_random(len, seed),
        Corpus::Runs => gen_runs(len, seed),
        Corpus::Zeros => vec![0u8; len],
        Corpus::Mixed => gen_mixed(len, seed),
    }
}

/// Compress with the C library (same output as `bzip2 -<level>`: work factor 30).
pub fn c_compress(data: &[u8], level: i32) -> Vec<u8> {
    let (r, v) = bzip2_oracle::buff_to_buff_compress(
        data,
        data.len() + data.len() / 100 + 1000,
        level,
        0,
        30,
    );
    assert_eq!(r, bzip2_oracle::BZ_OK, "C compress failed");
    v
}

/// Compress with the C library as several concatenated streams.
pub fn c_compress_concat(parts: &[(&[u8], i32)]) -> Vec<u8> {
    let mut v = Vec::new();
    for (d, l) in parts {
        v.extend_from_slice(&c_compress(d, *l));
    }
    v
}
