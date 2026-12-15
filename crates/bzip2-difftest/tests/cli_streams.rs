//! CLI differential tests of decompression and testing of good, damaged, concatenated and non-bzip2 inputs, via
//! files and via stdin, with and without -s (small mode) and -v/-vv.

use bzip2_difftest::cli::*;

fn file_modes_full() -> Vec<Vec<&'static str>> {
    vec![
        vec!["-t"],
        vec!["-tv"],
        vec!["-tvv"],
        vec!["-tq"],
        vec!["-d"],
        vec!["-dc"],
        vec!["-dcs"],
        vec!["-dk"],
        vec!["-dkf"],
        vec!["-dcv"],
        vec!["-dcvv"],
        vec!["-ds"],
        vec!["-tvvv"],
        vec!["-dcq"],
        vec!["-df"],
    ]
}

fn stdin_modes_full() -> Vec<Vec<&'static str>> {
    vec![
        vec!["-d"],
        vec!["-t"],
        vec!["-dc"],
        vec!["-ds"],
        vec!["-tvv"],
        vec!["-dv"],
        vec!["-tv", "-s"],
        vec!["-dq"],
        vec!["-cd"],
        vec![],
    ]
}

/// All mode combinations on `data`, as file `f.bz2` and as stdin.
fn full(label: &str, data: &[u8]) -> Vec<Case> {
    let d: std::sync::Arc<[u8]> = std::sync::Arc::from(data);
    let mut v = Vec::new();
    for m in file_modes_full() {
        let mut args = m.clone();
        args.push("f.bz2");
        v.push(
            Case::bzip2(&args)
                .label(format!("{label} file {}", args.join(" ")))
                .file_arc("f.bz2", &d),
        );
    }
    for m in stdin_modes_full() {
        v.push(
            Case::bzip2(&m)
                .label(format!("{label} stdin {}", m.join(" ")))
                .stdin_arc(&d),
        );
    }
    v
}

/// Reduced set for big sweeps.
fn reduced(label: &str, data: &std::sync::Arc<[u8]>) -> Vec<Case> {
    vec![
        Case::bzip2(&["-t", "f.bz2"])
            .label(format!("{label} file -t"))
            .file_arc("f.bz2", data),
        Case::bzip2(&["-dcs", "f.bz2"])
            .label(format!("{label} file -dcs"))
            .file_arc("f.bz2", data),
        Case::bzip2(&["-dc"])
            .label(format!("{label} stdin -dc"))
            .stdin_arc(data),
        Case::bzip2(&["-d", "f.bz2"])
            .label(format!("{label} file -d"))
            .file_arc("f.bz2", data),
    ]
}

#[test]
fn good_streams_all_levels_and_samples() {
    let mut cases = Vec::new();
    for lvl in 1..=9 {
        for (k, n) in [
            (Corpus::Text, 5000usize),
            (Corpus::Random, 1000),
            (Corpus::Runs, 30000),
            (Corpus::Zeros, 100_000),
        ] {
            let z = c_compress(&gen(k, n, lvl as u64), lvl);
            cases.extend(full(&format!("good L{lvl} {} {n}", k.name()), &z));
        }
    }
    cases.extend(full("empty-stream", &c_compress(b"", 9)));
    cases.extend(full("one-byte", &c_compress(b"x", 1)));
    let src = bzip2_oracle::source_dir();
    for n in ["sample1", "sample2", "sample3"] {
        let z = std::fs::read(src.join(format!("{n}.bz2"))).expect("sample bz2");
        let r = std::fs::read(src.join(format!("{n}.ref"))).expect("sample ref");
        cases.extend(full(n, &z));
        // the reference data compressed by the CLI itself, at several levels
        for lvl in ["-1", "-5", "-9", "-s"] {
            cases.push(
                Case::bzip2(&["-c", lvl])
                    .label(format!("compress {n}.ref {lvl}"))
                    .stdin(&r),
            );
            cases.push(
                Case::bzip2(&["-k", lvl, "x"])
                    .label(format!("compress file {n}.ref {lvl}"))
                    .file("x", &r),
            );
        }
    }
    let st = run_table("good_streams_all_levels_and_samples", cases);
    assert!(st.exit0 > 500, "{st:?}");
}

#[test]
fn not_bzip2_and_bad_headers() {
    let mut inputs: Vec<(String, Vec<u8>)> = vec![
        ("empty".into(), vec![]),
        ("one byte".into(), b"B".to_vec()),
        ("BZ".into(), b"BZ".to_vec()),
        ("BZh".into(), b"BZh".to_vec()),
        ("BZh9".into(), b"BZh9".to_vec()),
        ("BZh0".into(), b"BZh0".to_vec()),
        ("BZh1 only".into(), b"BZh1".to_vec()),
        ("BZh:".into(), b"BZh:".to_vec()),
        ("BZh9 + block magic".into(), b"BZh91AY&SY".to_vec()),
        (
            "BZh9 + end magic".into(),
            b"BZh9\x17\x72\x45\x38\x50\x90\x00\x00\x00\x00".to_vec(),
        ),
        (
            "BZh9 + end magic bad crc".into(),
            b"BZh9\x17\x72\x45\x38\x50\x90\x12\x34\x56\x78".to_vec(),
        ),
        ("BZ0".into(), b"BZ09".to_vec()),
        (
            "bzh9".into(),
            b"bzh9\x17\x72\x45\x38\x50\x90\x00\x00\x00\x00".to_vec(),
        ),
        ("text".into(), b"hello, world\n".to_vec()),
        ("text long".into(), gen_text(5000, 3)),
        ("random".into(), gen_random(5000, 4)),
        ("zeros".into(), vec![0u8; 4096]),
        (
            "gzip".into(),
            vec![
                0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 3, 3, 0, 0, 0, 0, 0, 0, 0, 0, 0,
            ],
        ),
        ("starts with space".into(), b" BZh9".to_vec()),
        ("lots of BZh".into(), b"BZh9BZh9BZh9BZh9BZh9".to_vec()),
    ];
    for b in 0..=255u8 {
        if b % 5 == 0 {
            inputs.push((format!("single byte {b}"), vec![b]));
        }
    }
    let mut cases = Vec::new();
    for (l, d) in &inputs {
        cases.extend(full(&format!("notbz2 {l}"), d));
    }
    run_table("not_bzip2_and_bad_headers", cases);
}

#[test]
fn truncation_at_every_length_of_a_small_stream() {
    let z = c_compress(&gen_text(100, 9), 9);
    let mut cases = Vec::new();
    for n in 0..=z.len() {
        let d: std::sync::Arc<[u8]> = std::sync::Arc::from(&z[..n]);
        cases.extend(reduced(&format!("trunc {n}/{}", z.len()), &d));
    }
    let st = run_table("truncation_at_every_length_of_a_small_stream", cases);
    assert!(st.exit0 >= 4 && st.exit_nonzero > 200, "{st:?}");
}

#[test]
fn bit_and_byte_damage_at_every_position_of_a_small_stream() {
    let z = c_compress(&gen_text(100, 9), 9);
    let mut cases = Vec::new();
    for i in 0..z.len() {
        for (name, x) in [
            ("bit0", 0x01u8),
            ("bit7", 0x80),
            ("byte", 0xff),
            ("bit3", 0x08),
        ] {
            let mut d = z.clone();
            d[i] ^= x;
            let d: std::sync::Arc<[u8]> = std::sync::Arc::from(d);
            cases.push(
                Case::bzip2(&["-t", "f.bz2"])
                    .label(format!("flip {name} @{i} -t"))
                    .file_arc("f.bz2", &d),
            );
            cases.push(
                Case::bzip2(&["-dc"])
                    .label(format!("flip {name} @{i} stdin -dc"))
                    .stdin_arc(&d),
            );
            cases.push(
                Case::bzip2(&["-dcs", "f.bz2"])
                    .label(format!("flip {name} @{i} -dcs"))
                    .file_arc("f.bz2", &d),
            );
            cases.push(
                Case::bzip2(&["-tvv", "f.bz2"])
                    .label(format!("flip {name} @{i} -tvv"))
                    .file_arc("f.bz2", &d),
            );
        }
    }
    let st = run_table(
        "bit_and_byte_damage_at_every_position_of_a_small_stream",
        cases,
    );
    assert!(st.exit_nonzero > 600, "{st:?}");
}

#[test]
fn multi_block_streams_truncated_and_damaged() {
    let data = gen_mixed(450_000, 21);
    let z = c_compress(&data, 1);
    assert!(z.len() > 100_000);
    let mut rng = Rng::new(77);
    let mut cases = Vec::new();
    // truncations: the whole last 40 bytes one by one, plus 40 random cut points
    let mut cuts: Vec<usize> = (z.len().saturating_sub(40)..=z.len()).collect();
    for _ in 0..40 {
        cuts.push(rng.below(z.len() as u64) as usize);
    }
    for n in cuts {
        let d: std::sync::Arc<[u8]> = std::sync::Arc::from(&z[..n]);
        cases.extend(reduced(&format!("mb trunc {n}/{}", z.len()), &d));
    }
    // damage: 50 random byte positions, plus every byte of the tail (end-of-stream magic and combined CRC)
    let mut pos: Vec<usize> = (0..50)
        .map(|_| rng.below(z.len() as u64) as usize)
        .collect();
    pos.extend(z.len() - 14..z.len());
    pos.extend(0..14);
    for i in pos {
        for x in [0x01u8, 0x40, 0xff] {
            let mut d = z.clone();
            d[i] ^= x;
            let d: std::sync::Arc<[u8]> = std::sync::Arc::from(d);
            cases.extend(reduced(&format!("mb flip ^{x:02x} @{i}"), &d));
        }
    }
    // a byte deleted / inserted
    for i in [20usize, 1000, 50_000, z.len() / 2, z.len() - 20] {
        let mut d = z.clone();
        d.remove(i);
        let d: std::sync::Arc<[u8]> = std::sync::Arc::from(d);
        cases.extend(reduced(&format!("mb delete @{i}"), &d));
        let mut d2 = z.clone();
        d2.insert(i, 0x5a);
        let d2: std::sync::Arc<[u8]> = std::sync::Arc::from(d2);
        cases.extend(reduced(&format!("mb insert @{i}"), &d2));
    }
    run_table("multi_block_streams_truncated_and_damaged", cases);
}

#[test]
fn concatenated_streams_and_trailing_garbage() {
    let a = gen_text(2000, 1);
    let b = gen_random(3000, 2);
    let c = gen_runs(50_000, 3);
    let za = c_compress(&a, 9);
    let zb = c_compress(&b, 1);
    let zc = c_compress(&c, 5);
    let ze = c_compress(b"", 9);
    let mut inputs: Vec<(String, Vec<u8>)> = vec![
        ("a+b".into(), [&za[..], &zb].concat()),
        ("a+b+c".into(), [&za[..], &zb, &zc].concat()),
        ("c+a".into(), [&zc[..], &za].concat()),
        ("empty+a".into(), [&ze[..], &za].concat()),
        ("a+empty".into(), [&za[..], &ze].concat()),
        ("empty+empty".into(), [&ze[..], &ze].concat()),
        ("a x 10".into(), za.repeat(10)),
        ("a+trunc b".into(), [&za[..], &zb[..zb.len() / 2]].concat()),
        ("a+b with damaged crc".into(), {
            let mut v = [&za[..], &zb].concat();
            let n = v.len();
            v[n - 3] ^= 1;
            v
        }),
        ("damaged a + b".into(), {
            let mut v = [&za[..], &zb].concat();
            v[za.len() / 2] ^= 4;
            v
        }),
        ("a + b with level changed".into(), {
            let mut v = [&za[..], &zb].concat();
            v[za.len() + 3] = b'9';
            v
        }),
    ];
    let garbage: Vec<(&str, Vec<u8>)> = vec![
        ("newline", b"\n".to_vec()),
        ("x", b"x".to_vec()),
        ("text", b"this is trailing text\n".to_vec()),
        ("B", b"B".to_vec()),
        ("BZ", b"BZ".to_vec()),
        ("BZh", b"BZh".to_vec()),
        ("BZh9", b"BZh9".to_vec()),
        ("BZh0", b"BZh0".to_vec()),
        ("BZh9 junk", b"BZh9junkjunkjunk".to_vec()),
        ("BZh91AY&SY", b"BZh91AY&SY".to_vec()),
        ("zero", vec![0]),
        ("zeros100", vec![0; 100]),
        ("zeros4096", vec![0; 4096]),
        ("random50", gen_random(50, 8)),
        ("random5000", gen_random(5000, 9)),
        ("ff", vec![0xff; 17]),
        ("bzh in middle", b"abcBZh9defBZh9".to_vec()),
    ];
    for (gname, g) in &garbage {
        inputs.push((format!("a + garbage {gname}"), [&za[..], g].concat()));
        inputs.push((format!("a+b + garbage {gname}"), [&za[..], &zb, g].concat()));
        inputs.push((format!("empty + garbage {gname}"), [&ze[..], g].concat()));
        inputs.push((format!("c + garbage {gname}"), [&zc[..], g].concat()));
    }
    let mut cases = Vec::new();
    for (l, d) in &inputs {
        cases.extend(full(&format!("cat {l}"), d));
    }
    let st = run_table("concatenated_streams_and_trailing_garbage", cases);
    assert!(st.exit0 > 500 && st.exit_nonzero > 100, "{st:?}");
}

#[test]
fn test_and_decompress_large_inputs_small_mode() {
    let mut cases = Vec::new();
    for (k, n, lvl) in [
        (Corpus::Mixed, 1_200_000usize, 9),
        (Corpus::Text, 2_000_000, 6),
        (Corpus::Runs, 1_000_000, 2),
        (Corpus::Random, 900_100, 9),
        (Corpus::Zeros, 3_000_000, 9),
    ] {
        let z = c_compress(&gen(k, n, 5), lvl);
        let d: std::sync::Arc<[u8]> = std::sync::Arc::from(z);
        let l = format!("large {} {n} L{lvl}", k.name());
        for m in [
            &["-t"][..],
            &["-ts"],
            &["-dc"],
            &["-dcs"],
            &["-tvv"],
            &["-dcvv"],
            &["-tvvv", "-s"],
        ] {
            let mut args = m.to_vec();
            args.push("f.bz2");
            cases.push(
                Case::bzip2(&args)
                    .label(format!("{l} file {}", args.join(" ")))
                    .file_arc("f.bz2", &d),
            );
        }
        cases.push(
            Case::bzip2(&["-dc"])
                .label(format!("{l} stdin -dc"))
                .stdin_arc(&d),
        );
        cases.push(
            Case::bzip2(&["-dcs"])
                .label(format!("{l} stdin -dcs"))
                .stdin_arc(&d),
        );
        // truncated big stream
        let t: std::sync::Arc<[u8]> = std::sync::Arc::from(&d[..d.len() * 2 / 3]);
        cases.push(
            Case::bzip2(&["-dc"])
                .label(format!("{l} truncated 2/3 stdin -dc"))
                .stdin_arc(&t),
        );
        cases.push(
            Case::bzip2(&["-t", "f.bz2"])
                .label(format!("{l} truncated 2/3 -t"))
                .file_arc("f.bz2", &t),
        );
        cases.push(
            Case::bzip2(&["-d", "f.bz2"])
                .label(format!("{l} truncated 2/3 -d"))
                .file_arc("f.bz2", &t),
        );
    }
    run_table("test_and_decompress_large_inputs_small_mode", cases);
}
