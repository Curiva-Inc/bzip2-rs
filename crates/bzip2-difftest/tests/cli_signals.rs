//! CLI differential tests of interruption and of I/O failure: SIGINT/SIGTERM/SIGHUP delivered to a running
//! compression or decompression (the partial output file must be removed, with the same message and exit status),
//! and write failures on stdout (/dev/full).
//!
//! Synchronisation: the signal is sent (with kill(2), to the one child the harness started) only once the child has
//! created its output file and has written something to it, or, for stdin to stdout runs, once at least one output
//! byte arrived.  The input is large enough (seconds of work) that the signal always lands mid-run.
//!
//! The C program installs its handlers only when it processes named files to named files (srcMode F2F); on stdin
//! or with -c the default action applies and the process dies from the signal.  Both are compared.

use bzip2_difftest::cli::*;
use std::sync::Arc;

fn big_random() -> Arc<[u8]> {
    Arc::from(gen_random(14_000_000, 99))
}

fn big_compressed_text() -> Arc<[u8]> {
    // 30 MB of text compressed: decompression takes a second or more
    Arc::from(c_compress(&gen_text(30_000_000, 7), 9))
}

#[test]
fn interrupt_file_to_file_removes_partial_output() {
    let data = big_random();
    let z = big_compressed_text();
    let mut cases = Vec::new();
    for sig in [SIGINT, SIGTERM, SIGHUP] {
        let wait = |f: &str| Interrupt {
            signal: sig,
            wait_file_nonempty: Some(f.to_string()),
            wait_stdout_bytes: 0,
        };
        for flags in [
            &["-9"][..],
            &["-1"],
            &["-k", "-5"],
            &["-v", "-9"],
            &["-s"],
            &["-q"],
        ] {
            let mut args = flags.to_vec();
            args.push("big");
            cases.push(
                Case::bzip2(&args)
                    .label(format!("sig{sig} compress {}", args.join(" ")))
                    .file_arc("big", &data)
                    .interrupt(wait("big.bz2")),
            );
        }
        // several operands: the later ones are never reached (message about unprocessed files)
        cases.push(
            Case::bzip2(&["-9", "big", "other", "third"])
                .label(format!("sig{sig} compress 3 operands"))
                .file_arc("big", &data)
                .file("other", b"other")
                .file("third", b"third")
                .interrupt(wait("big.bz2")),
        );
        for flags in [&["-d"][..], &["-dk"], &["-dv"], &["-ds"], &["-dq"]] {
            let mut args = flags.to_vec();
            args.push("big.bz2");
            cases.push(
                Case::bzip2(&args)
                    .label(format!("sig{sig} decompress {}", args.join(" ")))
                    .file_arc("big.bz2", &z)
                    .interrupt(wait("big")),
            );
        }
        cases.push(
            Case::bzip2(&["-d", "big.bz2", "next.bz2"])
                .label(format!("sig{sig} decompress 2 operands"))
                .file_arc("big.bz2", &z)
                .file("next.bz2", c_compress(b"next", 9))
                .interrupt(wait("big")),
        );
    }
    for c in &cases {
        let r = run(c, &Side::C);
        assert!(
            r.signal_sent,
            "[{}] the signal was never sent (C run ended first?): {:?}",
            c.label, r.status
        );
    }
    let st = run_table("interrupt_file_to_file_removes_partial_output", cases);
    // all reference runs are `exit 1` (handler) and wrote the interrupt message
    assert_eq!(st.exit_nonzero, st.cases, "{st:?}");
}

#[test]
fn interrupt_file_to_file_end_state() {
    // The reference semantics, stated independently of the comparison: input kept, partial output gone, exit 1.
    let data = big_random();
    let c = Case::bzip2(&["-9", "big"])
        .file_arc("big", &data)
        .interrupt(Interrupt {
            signal: SIGINT,
            wait_file_nonempty: Some("big.bz2".into()),
            wait_stdout_bytes: 0,
        });
    let o = check(&c);
    assert_eq!(o.status, Status::Exit(1));
    assert!(
        o.files.contains_key("big") && !o.files.contains_key("big.bz2"),
        "{:?}",
        o.files.keys().collect::<Vec<_>>()
    );
    let err = String::from_utf8_lossy(&o.stderr).into_owned();
    assert!(
        err.contains("Control-C or similar caught, quitting."),
        "{err}"
    );
    assert!(
        err.contains("Deleting output file big.bz2, if it exists."),
        "{err}"
    );
}

/// Compare two runs whose stdout is allowed to be a *prefix* of the full expected output (the amount flushed before
/// the signal is timing dependent); everything else must be identical.
fn compare_interrupted_stdout(case: &Case, full: &[u8]) -> Result<(), String> {
    let a = run(case, &Side::C);
    let b = run(case, &Side::Rust);
    let mut errs = Vec::new();
    if !a.signal_sent || !b.signal_sent {
        errs.push(format!(
            "signal not sent (C {}, Rust {})",
            a.signal_sent, b.signal_sent
        ));
    }
    for (n, o) in [("C", &a), ("Rust", &b)] {
        if !full.starts_with(&o.stdout) {
            errs.push(format!(
                "{n}: stdout ({} bytes) is not a prefix of the full output",
                o.stdout.len()
            ));
        }
        if o.stdout.is_empty() {
            errs.push(format!("{n}: no stdout at all"));
        }
    }
    let (mut a2, mut b2) = (a.clone(), b.clone());
    a2.stdout.clear();
    b2.stdout.clear();
    errs.extend(diff_outcomes(&a2, &b2));
    if errs.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "MISMATCH [{}] {:?}\n  - {}",
            case.label,
            case.args,
            errs.join("\n  - ")
        ))
    }
}

#[test]
fn interrupt_stdin_and_stdout_modes() {
    let data = big_random();
    let z = big_compressed_text();
    let full_z = c_compress(&data, 9);
    let mut errs = Vec::new();
    let mut n = 0;
    for sig in [SIGINT, SIGTERM, SIGHUP] {
        let wait = Interrupt {
            signal: sig,
            wait_file_nonempty: None,
            wait_stdout_bytes: 1,
        };
        // stdin -> stdout compress
        let c = Case::bzip2(&["-9"])
            .label(format!("sig{sig} stdin compress"))
            .stdin_arc(&data)
            .interrupt(wait.clone());
        n += 1;
        errs.extend(compare_interrupted_stdout(&c, &full_z).err());
        // -c file -> stdout
        let c = Case::bzip2(&["-c", "-9", "big"])
            .label(format!("sig{sig} -c file"))
            .file_arc("big", &data)
            .interrupt(wait.clone());
        n += 1;
        errs.extend(compare_interrupted_stdout(&c, &full_z).err());
        // stdin -> stdout decompress; expected full output is the text itself
        let full_text = gen_text(30_000_000, 7);
        let c = Case::bzip2(&["-d"])
            .label(format!("sig{sig} stdin decompress"))
            .stdin_arc(&z)
            .interrupt(wait.clone());
        n += 1;
        errs.extend(compare_interrupted_stdout(&c, &full_text).err());
        let c = Case::bzip2(&["-dcs", "big.bz2"])
            .label(format!("sig{sig} -dcs file"))
            .file_arc("big.bz2", &z)
            .interrupt(wait.clone());
        n += 1;
        errs.extend(compare_interrupted_stdout(&c, &full_text).err());
    }
    println!("interrupt_stdin_and_stdout_modes: {n} cases");
    assert!(
        errs.is_empty(),
        "{} of {n} cases mismatch:\n{}",
        errs.len(),
        errs.join("\n")
    );
}

#[test]
fn write_errors_on_stdout() {
    let p = gen_text(100_000, 1);
    let z = c_compress(&p, 9);
    let big = gen_random(2_500_000, 5);
    let mut cases = Vec::new();
    for fl in [
        &["-c"][..],
        &["-cv"],
        &["-cq"],
        &["-dc"],
        &["-dcv"],
        &["-1"],
        &["-d"],
        &["-dvv"],
    ] {
        for (n, d) in [
            ("plain", &p),
            ("bz2", &z),
            ("big", &big),
            ("empty", &vec![]),
        ] {
            cases.push(
                Case::bzip2(fl)
                    .label(format!("/dev/full {} stdin {n}", fl.join(" ")))
                    .stdin(d)
                    .stdout_dev_full(),
            );
        }
        let mut a = fl.to_vec();
        a.push("f");
        cases.push(
            Case::bzip2(&a)
                .label(format!("/dev/full {} file plain", a.join(" ")))
                .file("f", &p)
                .stdout_dev_full(),
        );
        let mut a = fl.to_vec();
        a.push("f.bz2");
        cases.push(
            Case::bzip2(&a)
                .label(format!("/dev/full {} file bz2", a.join(" ")))
                .file("f.bz2", &z)
                .stdout_dev_full(),
        );
    }
    // -t and --help write nothing / only to stderr: unaffected by a full stdout
    cases.push(
        Case::bzip2(&["-t"])
            .stdin(&z)
            .stdout_dev_full()
            .label("/dev/full -t"),
    );
    cases.push(
        Case::bzip2(&["--help"])
            .stdout_dev_full()
            .label("/dev/full --help"),
    );
    run_table("write_errors_on_stdout", cases);
}
