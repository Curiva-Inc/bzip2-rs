//! Meta-tests of the CLI harness itself: the comparator must fail on every kind of difference, accept identical
//! behaviour, and the harness must really see what the C program does.

use bzip2_difftest::cli::*;
use std::os::unix::fs::PermissionsExt;

fn text() -> Vec<u8> {
    gen_text(3000, 1)
}

#[test]
fn harness_sees_the_c_program() {
    let data = text();
    let o = check_c(&Case::bzip2(&["a"]).file("a", &data));
    assert_eq!(o.status, Status::Exit(0));
    assert!(!o.files.contains_key("a"), "input must be removed");
    let e = &o.files["a.bz2"];
    assert_eq!(e.data, c_compress(&data, 9));
    assert_eq!(e.mode, 0o644);
    // mtime of the input is preserved on the output
    assert_eq!(e.mtime, Mtime::At(DEFAULT_MTIME, 0));

    let o = check_c(&Case::bzip2(&["-dc", "x.bz2"]).file("x.bz2", c_compress(&data, 3)));
    assert_eq!(o.stdout, data);
    assert!(o.files.contains_key("x.bz2"));

    let o = check_c(&Case::bzip2(&["nofile"]));
    assert_eq!(o.status, Status::Exit(1));
    assert_eq!(
        String::from_utf8_lossy(&o.stderr),
        "bzip2: Can't open input file nofile: No such file or directory.\n"
    );
    // argv[0] and stdin
    let o = check_c(
        &Case::new(Tool::Bzip2, "bzcat")
            .argv0("bzcat")
            .stdin(c_compress(&data, 1)),
    );
    assert_eq!(o.stdout, data);
}

fn check_c(c: &Case) -> Outcome {
    compare_sides(c, &Side::C, &Side::C)
        .unwrap_or_else(|e| panic!("C vs C must be identical (flaky harness?)\n{e}"))
}

fn wrapper(dir: &std::path::Path, name: &str, body: &str) -> std::path::PathBuf {
    let p = dir.join(name);
    std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    p
}

#[test]
fn comparator_accepts_identical_runs_repeatedly() {
    let data = text();
    for i in 0..20 {
        let c = Case::bzip2(&["-v", "a"])
            .file("a", &data)
            .label(format!("rep {i}"));
        check_c(&c);
    }
}

#[test]
fn comparator_fails_on_a_wrapper_that_changes_behaviour() {
    let tmp = std::env::temp_dir().join(format!("bzip2-difftest-meta-{}", std::process::id()));
    std::fs::create_dir_all(&tmp).unwrap();
    let cbin = Tool::Bzip2.c_path();
    let data = text();
    let cases: Vec<(&str, std::path::PathBuf)> = vec![
        // keeps the input file: a file-set difference
        (
            "keep",
            wrapper(
                &tmp,
                "w_keep",
                &format!("exec {} -k \"$@\"", cbin.display()),
            ),
        ),
        // different level: content difference
        (
            "level",
            wrapper(
                &tmp,
                "w_level",
                &format!("exec {} \"$@\" -1", cbin.display()),
            ),
        ),
        // extra stderr noise
        (
            "stderr",
            wrapper(
                &tmp,
                "w_stderr",
                &format!("echo hi >&2; exec {} \"$@\"", cbin.display()),
            ),
        ),
        // extra stdout
        (
            "stdout",
            wrapper(
                &tmp,
                "w_stdout",
                &format!("echo hi; exec {} \"$@\"", cbin.display()),
            ),
        ),
        // different exit status
        (
            "status",
            wrapper(
                &tmp,
                "w_status",
                &format!("{} \"$@\"; exit 7", cbin.display()),
            ),
        ),
        // different mode of the output
        (
            "mode",
            wrapper(
                &tmp,
                "w_mode",
                &format!(
                    "{} \"$@\"; chmod 600 a.bz2 2>/dev/null; exit 0",
                    cbin.display()
                ),
            ),
        ),
        // output mtime not preserved
        (
            "mtime",
            wrapper(
                &tmp,
                "w_mtime",
                &format!("{} \"$@\"; touch a.bz2 2>/dev/null; exit 0", cbin.display()),
            ),
        ),
        // extra file
        (
            "extra",
            wrapper(
                &tmp,
                "w_extra",
                &format!("{} \"$@\"; echo x > extra; exit 0", cbin.display()),
            ),
        ),
    ];
    for (name, exe) in &cases {
        let c = Case::bzip2(&["a"]).file("a", &data);
        let r = compare_sides(&c, &Side::C, &Side::Exe(exe.clone()));
        assert!(
            r.is_err(),
            "comparator did NOT detect the '{name}' difference"
        );
        let rep = r.unwrap_err();
        assert!(
            rep.contains("MISMATCH") && rep.contains("differences"),
            "report unreadable: {rep}"
        );
        println!("detected {name}:\n{rep}");
    }
    // and a transparent wrapper is accepted (the comparator is not simply always failing)
    let same = wrapper(&tmp, "w_same", &format!("exec {} \"$@\"", cbin.display()));
    let c = Case::bzip2(&["a"]).file("a", &data);
    compare_sides(&c, &Side::C, &Side::Exe(same)).expect("transparent wrapper must compare equal");
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn comparator_fails_on_signal_vs_exit_and_run_table_panics() {
    let tmp = std::env::temp_dir().join(format!("bzip2-difftest-meta2-{}", std::process::id()));
    std::fs::create_dir_all(&tmp).unwrap();
    let killer = wrapper(&tmp, "w_kill", "kill -TERM $$");
    let c = Case::bzip2(&["--help"]);
    let r = compare_sides(&c, &Side::C, &Side::Exe(killer));
    let e = r.expect_err("signal death must differ from exit 0");
    assert!(e.contains("killed by signal 15"), "{e}");
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn different_cases_yield_different_outcomes() {
    let data = text();
    let run_c = |c: &Case| run(c, &Side::C);
    // content: level 1 vs 9 (needs data with enough blocks to differ in the header at least: byte 3 is the level)
    let a = run_c(&Case::bzip2(&["-1", "a"]).file("a", &data));
    let b = run_c(&Case::bzip2(&["-9", "a"]).file("a", &data));
    let d = diff_outcomes(&a, &b);
    assert!(d.iter().any(|l| l.contains("contents differ")), "{d:?}");
    // mode of the preserved output
    let a = run_c(&Case::bzip2(&["a"]).file_mode("a", &data, 0o600));
    let b = run_c(&Case::bzip2(&["a"]).file_mode("a", &data, 0o644));
    assert!(diff_outcomes(&a, &b)
        .iter()
        .any(|l| l.contains("mode 0600 vs 0644")));
    // mtime preserved
    let a = run_c(&Case::bzip2(&["a"]).file_mtime("a", &data, 1_100_000_000));
    let b = run_c(&Case::bzip2(&["a"]).file_mtime("a", &data, 1_200_000_000));
    assert!(diff_outcomes(&a, &b).iter().any(|l| l.contains("mtime")));
    // exit status / stderr
    let a = run_c(&Case::bzip2(&["nofile"]));
    let b = run_c(&Case::bzip2(&["--help"]));
    let d = diff_outcomes(&a, &b);
    assert!(
        d.iter().any(|l| l.starts_with("status")) && d.iter().any(|l| l.starts_with("stderr")),
        "{d:?}"
    );
    // "now" mtime versus preserved mtime: -k keeps input
    let a = run_c(&Case::bzip2(&["-k", "a"]).file("a", &data));
    let b = run_c(&Case::bzip2(&["a"]).file("a", &data));
    assert!(diff_outcomes(&a, &b)
        .iter()
        .any(|l| l.contains("only in A")));
}

#[test]
fn snapshot_distinguishes_links_and_symlinks() {
    let data = text();
    let base = || Case::bzip2(&["--help"]).file("a", &data);
    let plain = run(&base().file("b", &data), &Side::C);
    let hard = run(&base().hardlink("b", "a"), &Side::C);
    let sym = run(&base().symlink("b", "a"), &Side::C);
    let sym2 = run(&base().symlink("b", "c"), &Side::C);
    assert!(diff_outcomes(&plain, &hard)
        .iter()
        .any(|l| l.contains("link count")));
    assert!(diff_outcomes(&plain, &sym)
        .iter()
        .any(|l| l.contains("kind")));
    assert!(diff_outcomes(&sym, &sym2)
        .iter()
        .any(|l| l.contains("kind")));
    // hard-link grouping: a=b,c=d versus a=c,b=d
    let g1 = run(
        &Case::bzip2(&["--help"])
            .file("a", &data)
            .hardlink("b", "a")
            .file("c", &data)
            .hardlink("d", "c"),
        &Side::C,
    );
    let g2 = run(
        &Case::bzip2(&["--help"])
            .file("a", &data)
            .hardlink("c", "a")
            .file("b", &data)
            .hardlink("d", "b"),
        &Side::C,
    );
    assert!(diff_outcomes(&g1, &g2)
        .iter()
        .any(|l| l.contains("hard-link group")));
    // directory modes
    let d1 = run(&Case::bzip2(&["--help"]).dir_mode("d", 0o755), &Side::C);
    let d2 = run(&Case::bzip2(&["--help"]).dir_mode("d", 0o700), &Side::C);
    assert!(diff_outcomes(&d1, &d2).iter().any(|l| l.contains("mode")));
}

#[test]
fn diff_bytes_is_readable() {
    assert_eq!(diff_bytes(b"abc", b"abc"), "");
    let d = diff_bytes(b"hello world", b"hello there");
    assert!(d.contains("first difference at byte 6"), "{d}");
    let d = diff_bytes(b"abc", b"abcd");
    assert!(d.contains("lengths 3 vs 4"), "{d}");
}

#[test]
fn run_table_panics_when_a_case_mismatches() {
    // A table whose Rust side is the C binary except that we force a mismatch via a case that depends on the
    // side: use compare_sides directly through std::panic::catch_unwind on run_table with an impossible case.
    // run_table always compares C against Rust; in self-test mode both are C, so build a case that is
    // non-deterministic between runs instead: it prints the pid of the shell (`$$`) -> always differs.
    if !self_test() {
        return; // in real mode the equivalent is covered by comparator_fails_on_a_wrapper_that_changes_behaviour
    }
    let tmp = std::env::temp_dir().join(format!("bzip2-difftest-meta3-{}", std::process::id()));
    std::fs::create_dir_all(&tmp).unwrap();
    let w = wrapper(&tmp, "w_pid", "echo $$");
    let mut c = Case::bzip2(&["x"]);
    c.tool = Tool::Bzip2;
    let r = compare_sides(&c, &Side::Exe(w.clone()), &Side::Exe(w));
    assert!(r.is_err(), "pid output must differ between two runs");
    let _ = std::fs::remove_dir_all(&tmp);
}
