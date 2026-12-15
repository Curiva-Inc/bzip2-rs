//! CLI differential tests of compression: every level against inputs around the block-size boundaries
//! (`100000*level - 19` bytes per block), file and stdin paths, round trips, work-factor options, and the exact
//! text of the -v ratio line and the -vv / -vvv block messages.

use bzip2_difftest::cli::*;
use std::sync::Arc;

fn periodic(len: usize, period: usize) -> Vec<u8> {
    let pat = gen_random(period, period as u64);
    (0..len).map(|i| pat[i % period]).collect()
}

#[test]
fn compress_levels_against_block_boundaries() {
    let mut cases = Vec::new();
    for lvl in 1..=9usize {
        let b = 100_000 * lvl - 19;
        let mut sizes = vec![
            0usize,
            1,
            2,
            99,
            100,
            101,
            981,
            99_980,
            99_981,
            99_982,
            b - 1,
            b,
            b + 1,
            2 * b + 7,
        ];
        if lvl <= 3 || lvl == 9 {
            sizes.push(1_500_000);
        }
        if lvl == 5 {
            sizes.push(2_100_000);
        }
        sizes.sort();
        sizes.dedup();
        for kind in [Corpus::Text, Corpus::Random, Corpus::Runs] {
            for &n in &sizes {
                let d: Arc<[u8]> = Arc::from(gen(kind, n, (lvl * 1000 + n) as u64));
                let l = format!("L{lvl} {} {n}", kind.name());
                let flag = format!("-{lvl}");
                cases.push(
                    Case::bzip2(&["-c", &flag])
                        .label(format!("{l} stdin -c"))
                        .stdin_arc(&d),
                );
                cases.push(
                    Case::bzip2(&[&flag, "x"])
                        .label(format!("{l} file"))
                        .file_arc("x", &d),
                );
                if n % 2 == 0 {
                    // decompress what the C compressor made, both paths
                    let z: Arc<[u8]> = Arc::from(c_compress(&d, lvl as i32));
                    cases.push(
                        Case::bzip2(&["-dc"])
                            .label(format!("{l} stdin -dc"))
                            .stdin_arc(&z),
                    );
                    cases.push(
                        Case::bzip2(&["-d", "x.bz2"])
                            .label(format!("{l} file -d"))
                            .file_arc("x.bz2", &z),
                    );
                    cases.push(
                        Case::bzip2(&["-dcs", "x.bz2"])
                            .label(format!("{l} file -dcs"))
                            .file_arc("x.bz2", &z),
                    );
                }
            }
        }
    }
    let st = run_table("compress_levels_against_block_boundaries", cases);
    assert!(st.exit0 > 1000, "{st:?}");
}

#[test]
fn work_factor_options_on_repetitive_data() {
    let mut cases = Vec::new();
    let datas: Vec<(String, Vec<u8>)> = vec![
        ("zeros 1M".into(), vec![0u8; 1_000_000]),
        ("period 1".into(), vec![b'a'; 300_000]),
        ("period 2".into(), periodic(300_000, 2)),
        ("period 3".into(), periodic(300_000, 3)),
        ("period 7".into(), periodic(300_000, 7)),
        ("period 255".into(), periodic(300_000, 255)),
        ("period 1000".into(), periodic(500_000, 1000)),
        ("period 4097".into(), periodic(500_000, 4097)),
        ("runs".into(), gen_runs(400_000, 4)),
        ("text".into(), gen_text(400_000, 5)),
        ("mixed".into(), gen_mixed(400_000, 6)),
    ];
    for (l, d) in &datas {
        let d: Arc<[u8]> = Arc::from(d.as_slice());
        for opt in [
            "--repetitive-fast",
            "--repetitive-best",
            "--exponential",
            "--fast",
            "--best",
            "-s",
            "-1",
            "-9",
        ] {
            cases.push(
                Case::bzip2(&["-c", opt])
                    .label(format!("{l} {opt}"))
                    .stdin_arc(&d),
            );
        }
        cases.push(
            Case::bzip2(&["-c", "-2", "--exponential"])
                .label(format!("{l} -2 --exponential"))
                .stdin_arc(&d),
        );
        cases.push(
            Case::bzip2(&["-c", "--repetitive-fast", "-5", "-vv"])
                .label(format!("{l} rep-fast -5 -vv"))
                .stdin_arc(&d),
        );
    }
    run_table("work_factor_options_on_repetitive_data", cases);
}

#[test]
fn verbose_ratio_line_and_block_messages() {
    let p = gen_text(3000, 1);
    let z = c_compress(&p, 9);
    let big = gen_mixed(250_000, 2);
    let zbig = c_compress(&big, 1);
    let mut cases = Vec::new();
    for v in ["-v", "-vv", "-vvv", "-vvvv"] {
        for (n, d) in [
            ("text3000", p.clone()),
            ("empty", vec![]),
            ("one", b"q".to_vec()),
            ("zeros", vec![0; 100_000]),
            ("random", gen_random(777, 4)),
            ("big 3 blocks", big.clone()),
            ("exact ratio 1:1-ish", gen_random(10, 5)),
        ] {
            let dd: Arc<[u8]> = Arc::from(d.as_slice());
            cases.push(
                Case::bzip2(&[v, "-1", "f"])
                    .label(format!("compress {n} {v} file"))
                    .file_arc("f", &dd),
            );
            cases.push(
                Case::bzip2(&[v, "-1", "-k", "f"])
                    .label(format!("compress {n} {v} -k file"))
                    .file_arc("f", &dd),
            );
            cases.push(
                Case::bzip2(&[v, "-1", "-c", "f"])
                    .label(format!("compress {n} {v} -c file"))
                    .file_arc("f", &dd),
            );
            cases.push(
                Case::bzip2(&[v, "-1", "-c"])
                    .label(format!("compress {n} {v} stdin"))
                    .stdin_arc(&dd),
            );
            cases.push(
                Case::bzip2(&[v, "-9", "-c"])
                    .label(format!("compress {n} {v} -9 stdin"))
                    .stdin_arc(&dd),
            );
            cases.push(
                Case::bzip2(&[v, "-s", "f"])
                    .label(format!("compress {n} {v} -s file"))
                    .file_arc("f", &dd),
            );
            let zz: Arc<[u8]> = Arc::from(c_compress(&d, 4));
            cases.push(
                Case::bzip2(&[v, "-d", "f.bz2"])
                    .label(format!("decompress {n} {v} file"))
                    .file_arc("f.bz2", &zz),
            );
            cases.push(
                Case::bzip2(&[v, "-dc", "f.bz2"])
                    .label(format!("decompress {n} {v} -c file"))
                    .file_arc("f.bz2", &zz),
            );
            cases.push(
                Case::bzip2(&[v, "-d"])
                    .label(format!("decompress {n} {v} stdin"))
                    .stdin_arc(&zz),
            );
            cases.push(
                Case::bzip2(&[v, "-ds"])
                    .label(format!("decompress {n} {v} -s stdin"))
                    .stdin_arc(&zz),
            );
            cases.push(
                Case::bzip2(&[v, "-t", "f.bz2"])
                    .label(format!("test {n} {v} file"))
                    .file_arc("f.bz2", &zz),
            );
            cases.push(
                Case::bzip2(&[v, "-ts"])
                    .label(format!("test {n} {v} -s stdin"))
                    .stdin_arc(&zz),
            );
        }
        // several files in one run: the per-file lines and their padding
        cases.push(
            Case::bzip2(&[
                v,
                "a",
                "bb",
                "a-much-longer-file-name-than-others",
                "cccccccccccccccccccccccccccccccccccccccccccccccc",
                "e",
            ])
            .label(format!("compress 5 files {v}"))
            .file("a", &p)
            .file("bb", &big)
            .file("a-much-longer-file-name-than-others", b"")
            .file("cccccccccccccccccccccccccccccccccccccccccccccccc", b"z")
            .file("e", gen_runs(9999, 1)),
        );
        cases.push(
            Case::bzip2(&[
                v,
                "-d",
                "a.bz2",
                "bb.bz2",
                "a-much-longer-file-name-than-others.bz2",
            ])
            .label(format!("decompress 3 files {v}"))
            .file("a.bz2", &z)
            .file("bb.bz2", &zbig)
            .file(
                "a-much-longer-file-name-than-others.bz2",
                c_compress(b"", 9),
            ),
        );
        // damaged streams: the error text after the verbose prefix
        let mut bad = zbig.clone();
        let n = bad.len();
        bad[n / 2] ^= 8;
        cases.push(
            Case::bzip2(&[v, "-t", "bad.bz2"])
                .label(format!("test damaged {v}"))
                .file("bad.bz2", &bad),
        );
        cases.push(
            Case::bzip2(&[v, "-d", "bad.bz2"])
                .label(format!("decompress damaged {v}"))
                .file("bad.bz2", &bad),
        );
        cases.push(
            Case::bzip2(&[v, "-dc", "bad.bz2"])
                .label(format!("decompress -c damaged {v}"))
                .file("bad.bz2", &bad),
        );
        cases.push(
            Case::bzip2(&[v, "-dc", "tr.bz2"])
                .label(format!("decompress truncated {v}"))
                .file("tr.bz2", &zbig[..n - 5]),
        );
    }
    let st = run_table("verbose_ratio_line_and_block_messages", cases);
    assert!(st.stderr_nonempty > 300, "{st:?}");
}

#[test]
fn spewg_and_mk251_data_piped_through_the_cli() {
    // The first megabytes of the real spewG / mk251 output (the full outputs are compared in cli_progs).
    let take = |tool: Tool, n: usize| -> Vec<u8> {
        use std::io::Read;
        use std::os::unix::process::CommandExt;
        let mut ch = std::process::Command::new(tool.c_path())
            .arg0(tool.name())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let mut v = vec![0u8; n];
        ch.stdout.as_mut().unwrap().read_exact(&mut v).unwrap();
        // we started this child: stop it (it would otherwise block on the closed pipe)
        let _ = ch.kill();
        let _ = ch.wait();
        v
    };
    let mut cases = Vec::new();
    for (tool, n) in [
        (Tool::SpewG, 3_000_000usize),
        (Tool::Mk251, 3_000_000),
        (Tool::SpewG, 1_000_001),
    ] {
        let d: Arc<[u8]> = Arc::from(take(tool, n));
        for opt in ["-1", "-9", "--exponential", "-s", "--repetitive-best"] {
            cases.push(
                Case::bzip2(&["-c", opt])
                    .label(format!("{} {n} {opt}", tool.name()))
                    .stdin_arc(&d),
            );
        }
        let z: Arc<[u8]> = Arc::from(c_compress(&d, 9));
        cases.push(
            Case::bzip2(&["-dc"])
                .label(format!("{} {n} -dc", tool.name()))
                .stdin_arc(&z),
        );
        cases.push(
            Case::bzip2(&["-dcs"])
                .label(format!("{} {n} -dcs", tool.name()))
                .stdin_arc(&z),
        );
        cases.push(
            Case::bzip2(&["-tvv", "f.bz2"])
                .label(format!("{} {n} -tvv", tool.name()))
                .file_arc("f.bz2", &z),
        );
    }
    run_table("spewg_and_mk251_data_piped_through_the_cli", cases);
}
