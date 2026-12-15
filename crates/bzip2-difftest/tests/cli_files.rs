//! CLI differential tests of file handling: suffix rules, existing outputs, special files (directories, symlinks,
//! hard links, empty/unreadable files), -c with files, multiple operands with failures, permissions and mtimes.

use bzip2_difftest::cli::*;

fn plain() -> Vec<u8> {
    gen_text(3000, 1)
}

#[test]
fn suffix_rules_with_and_without_existing_outputs() {
    let p = plain();
    let z = c_compress(&p, 9);
    let names = [
        "x",
        "x.bz2",
        "x.bz",
        "x.tbz2",
        "x.tbz",
        "x.tar",
        "x.out",
        "x.BZ2",
        "x.Bz2",
        "x.bz2.bz2",
        ".bz2",
        "bz2",
        ".bz",
        ".tbz",
        "x.tar.bz2",
        "x.tbz2.tar",
        "x.bz2.out",
        "xbz2",
        "x.bz22",
        ".tbz2",
        "tbz2",
        "x.t bz2",
        "x.bz2 ",
    ];
    let flagsets: &[&[&str]] = &[
        &[],
        &["-f"],
        &["-k"],
        &["-c"],
        &["-d"],
        &["-dk"],
        &["-df"],
        &["-dc"],
        &["-t"],
        &["-v"],
        &["-dv"],
        &["-z"],
        &["-zf"],
        &["-dfk"],
        &["-tv"],
        &["-dq"],
        &["-fq"],
        &["-cd"],
    ];
    let mut cases = Vec::new();
    for n in names {
        for fl in flagsets {
            for content_z in [false, true] {
                for existing in [false, true] {
                    let mut args: Vec<&str> = fl.to_vec();
                    args.push(n);
                    let mut c = Case::bzip2(&args).label(format!(
                        "suffix {} content={} existing={existing}",
                        args.join(" "),
                        if content_z { "bz2" } else { "plain" }
                    ));
                    c = c.file(n, if content_z { &z } else { &p });
                    if existing {
                        let stem = n
                            .rsplit_once('.')
                            .map_or(n.to_string(), |(a, _)| a.to_string());
                        for o in [
                            format!("{n}.bz2"),
                            format!("{n}.out"),
                            stem.clone(),
                            format!("{stem}.tar"),
                            format!("{stem}.bz2"),
                        ] {
                            if !o.is_empty()
                                && o != n
                                && !c
                                    .setup
                                    .iter()
                                    .any(|it| matches!(it, Item::File { path, .. } if *path == o))
                            {
                                c = c.file_mtime(&o, b"OLD CONTENT", 1_300_000_000);
                            }
                        }
                    }
                    cases.push(c);
                }
            }
        }
    }
    let st = run_table("suffix_rules_with_and_without_existing_outputs", cases);
    assert!(st.exit0 > 500 && st.exit_nonzero > 300, "{st:?}");
}

#[test]
fn basic_file_to_file_and_stdout() {
    let p = plain();
    let z = c_compress(&p, 9);
    let q = gen_random(777, 5);
    let zq = c_compress(&q, 3);
    let base = |args: &[&str]| {
        Case::bzip2(args)
            .file("a", &p)
            .file("b", &q)
            .file("a.bz2", &z)
            .file("b.bz2", &zq)
            .file("c.bz2", &z)
    };
    let sets: &[&[&str]] = &[
        &["a"],
        &["b"],
        &["a", "b"],
        &["-k", "a", "b"],
        &["-f", "a"],
        &["-fk", "a", "b"],
        &["-c", "a"],
        &["-c", "a", "b"],
        &["-c", "a", "b", "-k"],
        &["-d", "a.bz2"],
        &["-d", "a.bz2", "b.bz2"],
        &["-dk", "a.bz2"],
        &["-df", "a.bz2"],
        &["-dc", "a.bz2"],
        &["-dc", "a.bz2", "b.bz2"],
        &["-dc", "a.bz2", "c.bz2", "b.bz2"],
        &["-t", "a.bz2"],
        &["-t", "a.bz2", "b.bz2", "c.bz2"],
        &["-t", "a", "b.bz2"],
        &["-tv", "a.bz2", "b.bz2"],
        &["-tvv", "a.bz2"],
        &["a.bz2"],
        &["-f", "a.bz2"],
        &["a", "a"],
        &["-k", "a", "a"],
        &["-c", "a", "a"],
        &["-d", "a", "b"],
        &["-d", "a.bz2", "a.bz2"],
        &["-dc", "a", "b.bz2"],
        &["-cd", "b.bz2", "nofile", "a.bz2"],
        &["-v", "a", "b"],
        &["-vv", "a", "b"],
        &["-dv", "a.bz2", "b.bz2"],
        &["-dvv", "a.bz2", "b.bz2"],
        &["-vvv", "-k", "a"],
        &["-q", "nofile"],
        &["-q", "a.bz2"],
        &["-qq", "-d", "a"],
        &["-s", "a"],
        &["-sd", "a.bz2"],
        &["-1", "a"],
        &["-5", "-k", "a", "b"],
        &["--fast", "a"],
        &["--best", "-c", "a"],
    ];
    let cases: Vec<Case> = sets.iter().map(|a| base(a)).collect();
    run_table("basic_file_to_file_and_stdout", cases);
}

#[test]
fn special_files() {
    let p = plain();
    let z = c_compress(&p, 9);
    let flagsets: &[&[&str]] = &[
        &[],
        &["-f"],
        &["-k"],
        &["-c"],
        &["-fc"],
        &["-d"],
        &["-df"],
        &["-dc"],
        &["-dfc"],
        &["-t"],
        &["-tf"],
        &["-v"],
        &["-dk"],
    ];
    let mut cases = Vec::new();
    for fl in flagsets {
        let with = |tag: &str, target: &str, content: &[u8], c: Case| -> Case {
            let _ = content;
            let mut args: Vec<&str> = fl.to_vec();
            args.push(target);
            let mut c = c;
            c.args = args.iter().map(Into::into).collect();
            c.label = format!("{tag}: {}", args.join(" "));
            c
        };
        let b = |tag: &str| Case::new(Tool::Bzip2, tag);
        for (cn, content) in [("plain", &p), ("bz2", &z)] {
            // directory operand
            cases.push(with(&format!("dir ({cn})"), "d", content, b("").dir("d")));
            cases.push(with(
                &format!("dir.bz2 ({cn})"),
                "d.bz2",
                content,
                b("").dir("d.bz2"),
            ));
            cases.push(with(
                &format!("dir with file ({cn})"),
                "d",
                content,
                b("").dir("d").file("d/f", content),
            ));
            // symlinks
            cases.push(with(
                &format!("symlink to file ({cn})"),
                "l",
                content,
                b("").file("t", content).symlink("l", "t"),
            ));
            cases.push(with(
                &format!("symlink.bz2 to file ({cn})"),
                "l.bz2",
                content,
                b("").file("t", content).symlink("l.bz2", "t"),
            ));
            cases.push(with(
                &format!("dangling symlink ({cn})"),
                "l",
                content,
                b("").symlink("l", "nowhere"),
            ));
            cases.push(with(
                &format!("symlink to dir ({cn})"),
                "l",
                content,
                b("").dir("d").symlink("l", "d"),
            ));
            cases.push(with(
                &format!("symlink loop ({cn})"),
                "l",
                content,
                b("").symlink("l", "l"),
            ));
            // hard links
            cases.push(with(
                &format!("hardlink ({cn})"),
                "h",
                content,
                b("").file("h", content).hardlink("h2", "h"),
            ));
            cases.push(with(
                &format!("hardlink x3 ({cn})"),
                "h.bz2",
                content,
                b("")
                    .file("h.bz2", content)
                    .hardlink("h2", "h.bz2")
                    .hardlink("h3", "h.bz2"),
            ));
            // empty
            cases.push(with(
                &format!("empty ({cn})"),
                "e",
                content,
                b("").file("e", b""),
            ));
            cases.push(with(
                &format!("empty.bz2 ({cn})"),
                "e.bz2",
                content,
                b("").file("e.bz2", b""),
            ));
            // permissions and times
            for mode in [
                0o600, 0o640, 0o755, 0o444, 0o400, 0o000, 0o200, 0o4755, 0o2644, 0o1777,
            ] {
                cases.push(with(
                    &format!("mode {mode:04o} ({cn})"),
                    "m.bz2",
                    content,
                    b("").file_full(
                        "m.bz2",
                        std::sync::Arc::from(content.as_slice()),
                        mode,
                        1_234_567_890,
                    ),
                ));
                cases.push(with(
                    &format!("mode {mode:04o} plainname ({cn})"),
                    "m",
                    content,
                    b("").file_full(
                        "m",
                        std::sync::Arc::from(content.as_slice()),
                        mode,
                        1_234_567_891,
                    ),
                ));
            }
            // output exists in various forms
            let out_is = |name: &str, c: Case| {
                with(
                    &format!("output {name} exists ({cn})"),
                    "o.bz2",
                    content,
                    c.file("o.bz2", content),
                )
            };
            let out_is2 = |name: &str, c: Case| {
                with(
                    &format!("output {name} exists ({cn})"),
                    "o",
                    content,
                    c.file("o", content),
                )
            };
            cases.push(out_is("as dir", b("").dir("o")));
            cases.push(out_is("as file ro", b("").file_mode("o", b"OLD", 0o444)));
            cases.push(out_is(
                "as symlink",
                b("").file("t", b"OLD").symlink("o", "t"),
            ));
            cases.push(out_is("as dangling symlink", b("").symlink("o", "t")));
            cases.push(out_is("as dir bz2", b("").dir("o.bz2.bz2")));
            cases.push(out_is2("as dir", b("").dir("o.bz2")));
            cases.push(out_is2(
                "as file ro",
                b("").file_mode("o.bz2", b"OLD", 0o444),
            ));
            cases.push(out_is2(
                "as symlink",
                b("").file("t", b"OLD").symlink("o.bz2", "t"),
            ));
            cases.push(out_is2("as dangling symlink", b("").symlink("o.bz2", "t")));
            cases.push(with(
                &format!("output hardlink of input ({cn})"),
                "o",
                content,
                b("").file("o", content).hardlink("o.bz2", "o"),
            ));
            cases.push(out_is2("as dir (o.out)", b("").dir("o.out")));
            cases.push(out_is("as file", b("").file("o", b"OLD")));
            cases.push(out_is2("as file (o.out)", b("").file("o.out", b"OLD")));
        }
    }
    let st = run_table("special_files", cases);
    assert!(st.exit0 > 300 && st.exit_nonzero > 300, "{st:?}");
}

#[test]
fn unreadable_and_missing_inputs_and_unwritable_directories() {
    if is_root() {
        eprintln!("running as root: permission cases are meaningless, skipped (NOT a pass)");
        return;
    }
    let p = plain();
    let z = c_compress(&p, 9);
    let mut cases = Vec::new();
    for fl in [
        &[][..],
        &["-f"],
        &["-c"],
        &["-d"],
        &["-dc"],
        &["-t"],
        &["-k"],
        &["-dk"],
        &["-df"],
        &["-v"],
        &["-q"],
    ] {
        let mut a: Vec<&str> = fl.to_vec();
        let mk = |files: &[&str], c: Case| {
            let mut args = a.clone();
            args.extend_from_slice(files);
            let mut c = c;
            c.args = args.iter().map(Into::into).collect();
            c.label = format!("{}", args.join(" "));
            c
        };
        let b = Case::new(Tool::Bzip2, "");
        cases.push(mk(&["nofile"], b.clone()));
        cases.push(mk(&["nofile.bz2"], b.clone()));
        cases.push(mk(&["nodir/nofile"], b.clone()));
        cases.push(mk(&["secret"], b.clone().file_mode("secret", &p, 0o000)));
        cases.push(mk(
            &["secret.bz2"],
            b.clone().file_mode("secret.bz2", &z, 0o000),
        ));
        cases.push(mk(
            &["secret", "a", "nofile", "b.bz2"],
            b.clone()
                .file_mode("secret", &p, 0o000)
                .file("a", &p)
                .file("b.bz2", &z),
        ));
        cases.push(mk(&["w-only"], b.clone().file_mode("w-only", &p, 0o200)));
        // read-only directory: output cannot be created
        cases.push(mk(
            &["ro/a"],
            b.clone().file("ro/a", &p).dir_mode("ro", 0o555),
        ));
        cases.push(mk(
            &["ro/a.bz2"],
            b.clone().file("ro/a.bz2", &z).dir_mode("ro", 0o555),
        ));
        cases.push(mk(
            &["ro/a", "ro/b"],
            b.clone()
                .file("ro/a", &p)
                .file("ro/b", &p)
                .dir_mode("ro", 0o555),
        ));
        cases.push(mk(
            &["ro/a.bz2"],
            b.clone()
                .file("ro/a.bz2", &z)
                .file("ro/a", b"OLD")
                .dir_mode("ro", 0o555),
        ));
        // unsearchable directory
        cases.push(mk(
            &["nx/a"],
            b.clone().file("nx/a", &p).dir_mode("nx", 0o600),
        ));
        cases.push(mk(
            &["nx/a"],
            b.clone().file("nx/a", &p).dir_mode("nx", 0o000),
        ));
        // output in a write-only (no search) dir cannot be reached
        cases.push(mk(
            &["wo/a"],
            b.clone().file("wo/a", &p).dir_mode("wo", 0o300),
        ));
        // some files fail, others succeed; exit status and messages
        cases.push(mk(
            &["a", "ro/x", "nofile", "b.bz2", "d"],
            b.clone()
                .file("a", &p)
                .file("ro/x", &p)
                .dir_mode("ro", 0o555)
                .file("b.bz2", &z)
                .dir("d"),
        ));
        a.clear();
    }
    run_table(
        "unreadable_and_missing_inputs_and_unwritable_directories",
        cases,
    );
}

#[test]
fn mtime_atime_and_ownership_preservation() {
    let p = plain();
    let z = c_compress(&p, 9);
    let mut cases = Vec::new();
    for mt in [
        0i64,
        1,
        946_684_800,
        1_000_000_000,
        1_700_000_000,
        2_000_000_000,
        4_000_000_000,
    ] {
        for (args, name, data) in [
            (vec!["a"], "a", &p),
            (vec!["-k", "a"], "a", &p),
            (vec!["-d", "a.bz2"], "a.bz2", &z),
            (vec!["-dk", "a.bz2"], "a.bz2", &z),
            (vec!["-dc", "a.bz2"], "a.bz2", &z),
            (vec!["-t", "a.bz2"], "a.bz2", &z),
            (vec!["-f", "a"], "a", &p),
        ] {
            cases.push(
                Case::bzip2(&args)
                    .label(format!("mtime {mt}: {}", args.join(" ")))
                    .file_mtime(name, data, mt),
            );
        }
    }
    run_table("mtime_atime_and_ownership_preservation", cases);
}

#[test]
fn many_files_and_mixed_failures() {
    let p = plain();
    let z = c_compress(&p, 9);
    let q = gen_random(500, 8);
    let mut cases = Vec::new();
    let mut base = Case::bzip2(&[])
        .file("good1.bz2", &z)
        .file("good2.bz2", c_compress(&q, 1))
        .file("junk.bz2", &q);
    base = base
        .file("trunc.bz2", &z[..z.len() / 2])
        .file("empty.bz2", b"")
        .file("plain", &p)
        .dir("dir.bz2");
    base = base.symlink("sl.bz2", "good1.bz2").file("plain2", &q);
    for fl in [
        &["-d"][..],
        &["-dk"],
        &["-dc"],
        &["-t"],
        &["-tv"],
        &["-dv"],
        &["-df"],
        &["-dq"],
        &["-tq"],
        &["-dcf"],
    ] {
        for files in [
            &["good1.bz2", "junk.bz2", "good2.bz2"][..],
            &["junk.bz2", "good1.bz2"],
            &["trunc.bz2", "good2.bz2"],
            &["empty.bz2", "good2.bz2"],
            &["good1.bz2", "nofile", "good2.bz2"],
            &["dir.bz2", "good1.bz2"],
            &["sl.bz2", "good1.bz2"],
            &["plain", "good1.bz2", "plain2"],
            &["good1.bz2", "good1.bz2"],
            &[
                "good1.bz2",
                "good2.bz2",
                "junk.bz2",
                "trunc.bz2",
                "empty.bz2",
                "plain",
                "nofile",
                "dir.bz2",
                "sl.bz2",
                "plain2",
            ],
        ] {
            let mut args: Vec<&str> = fl.to_vec();
            args.extend_from_slice(files);
            let mut c = base.clone();
            c.args = args.iter().map(Into::into).collect();
            c.label = format!("many: {}", args.join(" "));
            cases.push(c);
        }
    }
    // compress side: some operands cannot be compressed
    for fl in [&[][..], &["-k"], &["-c"], &["-f"], &["-v"], &["-q"]] {
        for files in [
            &["plain", "plain2"][..],
            &["plain", "nofile", "plain2"],
            &["good1.bz2", "plain"],
            &["dir.bz2", "plain"],
            &["sl.bz2", "plain"],
            &["empty.bz2", "plain"],
            &["plain", "plain"],
        ] {
            let mut args: Vec<&str> = fl.to_vec();
            args.extend_from_slice(files);
            let mut c = base.clone();
            c.args = args.iter().map(Into::into).collect();
            c.label = format!("many(z): {}", args.join(" "));
            cases.push(c);
        }
    }
    run_table("many_files_and_mixed_failures", cases);
}
