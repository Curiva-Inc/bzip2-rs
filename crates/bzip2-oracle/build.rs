//! Compiles the pinned original C bzip2 (`oracle/bzip2`, from `cargo xtask fetch-oracle`): libbz2 as a static
//! library, plus the C programs (bzip2, bzip2recover, and the test programs spewG, mk251, unzcrash) as executables
//! in OUT_DIR, whose paths are exported as compile-time environment variables.

use std::path::{Path, PathBuf};

const LIB_SRC: &[&str] = &[
    "blocksort.c",
    "huffman.c",
    "crctable.c",
    "randtable.c",
    "compress.c",
    "decompress.c",
    "bzlib.c",
];

fn main() {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let src = manifest.join("../../oracle/bzip2");
    if !src.join("bzlib.c").exists() {
        panic!(
            "oracle/bzip2 missing: run `cargo xtask fetch-oracle` first ({} not found)",
            src.display()
        );
    }
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let flags = [
        "-O2",
        "-fno-strict-aliasing",
        "-D_FILE_OFFSET_BITS=64",
        "-w",
    ];

    let mut b = cc::Build::new();
    for f in LIB_SRC {
        b.file(src.join(f));
        println!("cargo:rerun-if-changed={}", src.join(f).display());
    }
    b.include(&src);
    for f in flags {
        b.flag(f);
    }
    b.compile("bz2_c");

    // executables: compiled with the same flags, linked against the objects of the static library
    let bin_dir = out.join("bin");
    std::fs::create_dir_all(&bin_dir).unwrap();
    let lib = out.join("libbz2_c.a");
    let compiler = cc::Build::new().get_compiler();
    let build_exe = |name: &str, srcs: &[&str], libs: &[&str]| {
        let exe = bin_dir.join(name);
        let mut cmd = compiler.to_command();
        for f in flags {
            cmd.arg(f);
        }
        cmd.arg("-I").arg(&src);
        for s in srcs {
            cmd.arg(src.join(s));
            println!("cargo:rerun-if-changed={}", src.join(s).display());
        }
        cmd.arg(&lib);
        for l in libs {
            cmd.arg(l);
        }
        cmd.arg("-o").arg(&exe);
        let status = cmd.status().expect("cannot run C compiler");
        assert!(status.success(), "compiling {name} failed");
        println!(
            "cargo:rustc-env=BZ2_ORACLE_{}={}",
            name.to_uppercase(),
            exe.display()
        );
    };
    build_exe("bzip2", &["bzip2.c"], &[]);
    build_exe("bzip2recover", &["bzip2recover.c"], &[]);
    build_exe("spewG", &["spewG.c"], &[]);
    build_exe("mk251", &["mk251.c"], &[]);
    build_exe("unzcrash", &["unzcrash.c"], &[]);
    let _ = Path::new("build.rs");
    println!("cargo:rustc-env=BZ2_ORACLE_SRC={}", src.display());
    println!("cargo:rerun-if-changed=build.rs");
}
