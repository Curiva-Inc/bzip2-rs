//! CLI differential tests: every option alone, in ordered pairs, in hand-written bundles, via the BZIP2/BZIP
//! environment variables and via the program name (argv[0]).  The terminal paths ("won't read/write compressed data
//! to a terminal") need a tty and are NOT tested; only the non-tty behaviour is compared.

use bzip2_difftest::cli::*;

const SINGLE_FLAGS: &[&str] = &[
    "-t",
    "-d",
    "-c",
    "-k",
    "-f",
    "-s",
    "-v",
    "-vv",
    "-vvv",
    "-q",
    "-z",
    "-1",
    "-2",
    "-3",
    "-4",
    "-5",
    "-6",
    "-7",
    "-8",
    "-9",
    "--fast",
    "--best",
    "--stdout",
    "--decompress",
    "--compress",
    "--keep",
    "--force",
    "--test",
    "--small",
    "--quiet",
    "--verbose",
    "--license",
    "-L",
    "--version",
    "-V",
    "--help",
    "-h",
    "--repetitive-fast",
    "--repetitive-best",
    "--exponential",
];

const UNKNOWN_FLAGS: &[&str] = &[
    "-x",
    "--foo",
    "-j",
    "-0",
    "--stdou",
    "--STDOUT",
    "--stdout=1",
    "-9x",
    "-kx",
    "-vx",
    "--",
    "-",
    "---",
    "--fast2",
    "-help",
    "--Help",
    "-?",
    "-H",
    "-l",
    "-p",
];

fn plain() -> Vec<u8> {
    gen_text(3000, 1)
}

/// The three contexts every flag set is run in: plain stdin, compressed stdin, two files (one plain, one compressed).
fn contexts(label: &str, flags: &[&str]) -> Vec<Case> {
    let p = plain();
    let z = c_compress(&p, 9);
    let mk = |ctx: &str| Case::bzip2(flags).label(format!("{label} [{ctx}] {}", flags.join(" ")));
    vec![mk("stdin plain").stdin(&p), mk("stdin bz2").stdin(&z), {
        let mut c = mk("files a b.bz2").file("a", &p).file("b.bz2", &z);
        c.args.push("a".into());
        c.args.push("b.bz2".into());
        c
    }]
}

#[test]
fn every_flag_alone() {
    let mut cases = Vec::new();
    for f in SINGLE_FLAGS.iter().chain(UNKNOWN_FLAGS) {
        cases.extend(contexts("single", &[f]));
    }
    // no flags at all
    cases.extend(contexts("single", &[]));
    let st = run_table("every_flag_alone", cases);
    assert!(
        st.exit0 > 50 && st.exit_nonzero > 20,
        "table looks degenerate: {st:?}"
    );
}

#[test]
fn every_ordered_pair_of_flags() {
    let all: Vec<&str> = SINGLE_FLAGS
        .iter()
        .copied()
        .chain(["-x", "-0", "--"])
        .collect();
    let mut cases = Vec::new();
    for a in &all {
        for b in &all {
            cases.extend(contexts("pair", &[a, b]));
        }
    }
    let st = run_table("every_ordered_pair_of_flags", cases);
    assert!(
        st.exit0 > 1000 && st.exit_nonzero > 500,
        "table looks degenerate: {st:?}"
    );
}

#[test]
fn combined_and_bundled_flags() {
    let bundles: &[&[&str]] = &[
        &["-kc"],
        &["-dc"],
        &["-cd"],
        &["-tv"],
        &["-zk"],
        &["-dfk"],
        &["-1v9"],
        &["-vvq"],
        &["-qv"],
        &["-9", "-1"],
        &["-1", "-9"],
        &["-d", "-z"],
        &["-z", "-d"],
        &["-t", "-d"],
        &["-d", "-t"],
        &["-c", "-t"],
        &["-t", "-c"],
        &["-s", "-d"],
        &["-ds"],
        &["-sd"],
        &["-k", "-f", "--stdout"],
        &["-L", "-V"],
        &["-V", "-L"],
        &["-h", "-V"],
        &["-tvv"],
        &["-tvvv"],
        &["-dvv"],
        &["-dvvv"],
        &["-zvv"],
        &["-zvvv"],
        &["-dkv"],
        &["-dcv"],
        &["-dcvv"],
        &["-fdc"],
        &["-fkz"],
        &["-s", "-1"],
        &["-s", "-9"],
        &["-s9"],
        &["-9s"],
        &["-s", "-z", "-v"],
        &["-q", "-t"],
        &["-qq"],
        &["-qd"],
        &["-cq"],
        &["-fq", "-d"],
        &["-ckv"],
        &["-kvf"],
        &["-2468"],
        &["-123456789"],
        &["-d", "--compress"],
        &["--compress", "--decompress"],
        &["--decompress", "--compress"],
        &["--fast", "--best"],
        &["--best", "--fast"],
        &["--fast", "-9"],
        &["-9", "--fast"],
        &["--small", "--best"],
        &["--repetitive-fast", "--repetitive-best"],
        &["-vv", "-vv"],
        &["-v", "-q"],
        &["-q", "-v"],
        &["--quiet", "--verbose"],
        &["--verbose", "--quiet"],
        &["--", "-d"],
        &["-d", "--"],
        &["--", "--", "a"],
        &["-d", "--", "-c"],
        &["-", "-d"],
        &["-d", "-"],
        &["-c", "-"],
        &["-", "-"],
        &["--exponential", "-9"],
        &["--exponential", "-vv"],
    ];
    let mut cases = Vec::new();
    for b in bundles {
        cases.extend(contexts("bundle", b));
    }
    run_table("combined_and_bundled_flags", cases);
}

#[test]
fn double_dash_and_files_named_like_flags() {
    let p = plain();
    let z = c_compress(&p, 9);
    let names = [
        "-d", "-k", "--help", "-", "--", "-9", "-v", "-vv", "--stdout", "-t.bz2", "-x.bz2", "-",
    ];
    let mut cases = Vec::new();
    for n in names {
        for pre in [
            &[][..],
            &["-k"][..],
            &["-d"][..],
            &["-dc"][..],
            &["-t"][..],
            &["-f"][..],
        ] {
            for dd in [true, false] {
                let mut args: Vec<&str> = pre.to_vec();
                if dd {
                    args.push("--");
                }
                args.push(n);
                let c = Case::bzip2(&args)
                    .label(format!("flagfile {}", args.join(" ")))
                    .file(n, &p);
                cases.push(c.clone());
                // also a compressed file of that name, and a second file after it
                cases.push(
                    Case::bzip2(&args)
                        .label(format!("flagfile(bz2) {}", args.join(" ")))
                        .file(n, &z)
                        .file("other", &p)
                        .push_arg("other"),
                );
            }
        }
    }
    // flags after `--` are file names; flags after a file name are still flags
    for args in [
        &["a", "-k"][..],
        &["a", "-d"],
        &["-d", "b.bz2", "-k", "-c"],
        &["-c", "a", "-v", "b.bz2"],
        &["--", "a", "-k"],
        &["a", "--", "-k"],
        &["a", "--", "a"],
        &["a", "a"],
        &["b.bz2", "b.bz2", "-d"],
        &["-dk", "b.bz2", "b.bz2"],
        &["-c", "a", "a"],
        &["-t", "b.bz2", "b.bz2", "b.bz2"],
    ] {
        cases.push(
            Case::bzip2(args)
                .label(format!("order {}", args.join(" ")))
                .file("a", &p)
                .file("b.bz2", &z)
                .file("-k", &p),
        );
    }
    run_table("double_dash_and_files_named_like_flags", cases);
}

/// A relative path of exactly `n` bytes made of directory components of at most 100 bytes (Linux limits a single
/// component to 255), so that very long names can exist.
fn longpath(n: usize, ch: char) -> String {
    let mut s = String::new();
    while s.len() < n {
        let take = (n - s.len()).min(100);
        s.extend(std::iter::repeat_n(ch, take));
        if s.len() < n {
            s.push('/');
        }
    }
    s.truncate(n);
    if s.ends_with('/') {
        s.pop();
        s.push(ch);
    }
    s
}

#[test]
fn long_arguments() {
    let p = plain();
    let long = longpath(2000, 'x');
    let longer_ok = longpath(1020, 'y');
    let boundary: Vec<String> = [1010usize, 1015, 1020, 1023, 1024, 1025, 1030, 1034, 1100]
        .iter()
        .map(|n| longpath(*n, 'n'))
        .collect();
    let mut cases = vec![
        Case::bzip2(&[&long]).label("long name 2000 compress"),
        Case::bzip2(&["-d", &long]).label("long name 2000 decompress"),
        Case::bzip2(&["-c", &long])
            .file(&long, &p)
            .label("long name present"),
        Case::bzip2(&[&longer_ok])
            .file(&longer_ok, &p)
            .label("name 1020"),
        Case::bzip2(&["-t", &longer_ok]).label("name 1020 test"),
        Case::bzip2(&["-"]).stdin(&p).label("dash"),
        Case::bzip2(&[&format!("-{long}")]).label("long bad flag"),
        Case::bzip2(&[&format!("--{long}")]).label("long bad long flag"),
        Case::bzip2(&[]).argv0(&long).label("argv0 2000"),
        Case::bzip2(&["-V"]).argv0(&long).label("argv0 2000 -V"),
        Case::bzip2(&["-h"])
            .argv0(&"z".repeat(1030))
            .label("argv0 1030 -h"),
    ];
    for n in &boundary {
        cases.push(Case::bzip2(&[n]).label(format!("name of {} bytes, missing", n.len())));
        cases.push(
            Case::bzip2(&[n])
                .file(n.as_str(), &p)
                .label(format!("name of {} bytes, present", n.len())),
        );
        cases.push(
            Case::bzip2(&["-c", n])
                .file(n.as_str(), &p)
                .label(format!("name of {} bytes, present -c", n.len())),
        );
    }
    run_table("long_arguments", cases);
}

#[test]
fn environment_variables_bzip2_and_bzip() {
    let p = plain();
    let z = c_compress(&p, 9);
    let (b1, b2, b3) = (
        "-v ".repeat(600),
        "x".repeat(1100),
        format!("-k {}", "y".repeat(1050)),
    );
    let values = [
        "-1",
        "-9 -v",
        "-k",
        "-d",
        "-dc",
        "--fast",
        "--best",
        "bad",
        "-Q",
        "",
        "  -v   -k ",
        "-v\t-k",
        "a",
        "--",
        "-",
        "-vv",
        "--help",
        "-h",
        "-V",
        "-L",
        "-t",
        "-s",
        "-z",
        "-c",
        "-f",
        "-q",
        "-1 -2 -3",
        "-d -z",
        "a b",
        "-k a",
        "-k -- a",
        "--stdout",
        "--decompress",
        "-x",
        "-9x",
        "--foo",
        "  ",
        "\t",
        "-k\n-v",
        "--exponential",
        &b1,
        &b2,
        &b3,
    ];
    let mut cases = Vec::new();
    for v in values {
        let short: String = v.chars().take(30).collect();
        for (k1, k2) in [("BZIP2", ""), ("BZIP", ""), ("BZIP2", "BZIP")] {
            let mut ctxs = vec![
                Case::bzip2(&[])
                    .label(format!("env stdin plain {k1}+{k2}={short:?}"))
                    .stdin(&p),
                Case::bzip2(&[])
                    .label(format!("env stdin bz2 {k1}+{k2}={short:?}"))
                    .stdin(&z),
                Case::bzip2(&["a"])
                    .label(format!("env file a {k1}+{k2}={short:?}"))
                    .file("a", &p),
                Case::bzip2(&["b.bz2"])
                    .label(format!("env file b.bz2 {k1}+{k2}={short:?}"))
                    .file("b.bz2", &z),
                Case::bzip2(&["-v", "a", "b.bz2"])
                    .label(format!("env 2 files {k1}+{k2}={short:?}"))
                    .file("a", &p)
                    .file("b.bz2", &z),
            ];
            for c in ctxs.iter_mut() {
                *c = c.clone().env(k1, v);
                if !k2.is_empty() {
                    // the second variable holds a different value so that the order of processing shows
                    *c = c.clone().env(k2, "-v -1");
                }
            }
            cases.extend(ctxs);
        }
    }
    // unrelated variables must not matter, and BZIP alone with command line flags
    cases.push(
        Case::bzip2(&["-k", "a"])
            .file("a", &p)
            .env("BZIP2", "-9")
            .env("BZIP", "-1")
            .label("env both + flag"),
    );
    cases.push(
        Case::bzip2(&["a"])
            .file("a", &p)
            .env("bzip2", "-k")
            .label("env lower case"),
    );
    cases.push(
        Case::bzip2(&["a"])
            .file("a", &p)
            .env("BZIP22", "-k")
            .label("env other name"),
    );
    run_table("environment_variables_bzip2_and_bzip", cases);
}

#[test]
fn program_name_argv0_modes() {
    let p = plain();
    let z = c_compress(&p, 9);
    let names = [
        "bzip2",
        "bunzip2",
        "bzcat",
        "unzip",
        "UNZIP",
        "xunzipx",
        "z2cat",
        "Z2CAT",
        "zcat",
        "ZCAT",
        "xzcatx",
        "xbunzip2x",
        "bzip",
        "BZCAT",
        "Bzcat",
        "BUNZIP2",
        "bzip2recover",
        "/usr/bin/bunzip2",
        "/usr/bin/bzcat",
        "dir/bzcat",
        "./bunzip2",
        "bunzip2/bzip2",
        "bzcat/bzip2",
        "bzip2/bunzip2",
        "zcat/",
        "unzip/",
        "",
        "x",
        "-bunzip2",
        "bzUNZIP",
        "mybzcat2",
        "ubzcat",
        "bz2cat",
        "z2ca",
        "zca t",
        "unz ip",
    ];
    let arg_sets: &[&[&str]] = &[
        &[],
        &["-d"],
        &["-z"],
        &["-c"],
        &["-k", "b.bz2"],
        &["b.bz2"],
        &["a"],
        &["-f", "a", "b.bz2"],
        &["-t", "b.bz2"],
        &["-v", "b.bz2"],
        &["-s"],
        &["--help"],
        &["-V"],
        &["-c", "b.bz2", "a"],
    ];
    let mut cases = Vec::new();
    for n in names {
        for a in arg_sets {
            for plain_in in [false, true] {
                let c = Case::bzip2(a)
                    .argv0(n)
                    .label(format!(
                        "argv0={n:?} {} stdin={}",
                        a.join(" "),
                        if plain_in { "plain" } else { "bz2" }
                    ))
                    .stdin(if plain_in { &p } else { &z })
                    .file("a", &p)
                    .file("b.bz2", &z);
                cases.push(c);
            }
        }
    }
    let st = run_table("program_name_argv0_modes", cases);
    assert!(st.exit0 > 300, "{st:?}");
}
