//! CLI differential tests of `bzip2recover`: damaged, truncated, concatenated, shifted and foreign inputs, usage
//! and I/O errors.  The set of produced `rec*.bz2` files (names, bytes, modes) and every message is compared; then
//! every file recovered by the C program is tested with `bzip2 -t` / `-tvv` / `-dc` through both CLIs.

use bzip2_difftest::cli::*;
use std::sync::Arc;

fn multi_block(level: i32, len: usize, seed: u64) -> Vec<u8> {
    c_compress(&gen_mixed(len, seed), level)
}

/// Shift a byte string right by `k` bits (0 < k < 8), padding with zero bits in front.
fn shift_bits(d: &[u8], k: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity(d.len() + 1);
    let mut carry = 0u8;
    for &b in d {
        out.push(carry | (b >> k));
        carry = b << (8 - k);
    }
    out.push(carry);
    out
}

const BLOCK_MAGIC: [u8; 6] = [0x31, 0x41, 0x59, 0x26, 0x53, 0x59];

/// A file of `n` block-magic-prefixed pseudo blocks (each 6 + 20 bytes, long enough to count as a block).
fn magic_file(n: usize) -> Vec<u8> {
    let mut v = Vec::with_capacity(n * 26 + 4);
    v.extend_from_slice(b"BZh9");
    for _ in 0..n {
        v.extend_from_slice(&BLOCK_MAGIC);
        v.extend_from_slice(&[0u8; 20]);
    }
    v
}

fn recover_cases() -> Vec<Case> {
    let s1 = multi_block(1, 1_200_000, 31);
    let s2 = multi_block(2, 600_000, 32);
    let s3 = multi_block(1, 600_000, 33);
    let small = c_compress(&gen_text(100, 4), 9);
    let empty = c_compress(b"", 9);
    let mut rng = Rng::new(2024);
    let mut inputs: Vec<(String, Vec<u8>)> = vec![
        ("intact -1 1.2MB".into(), s1.clone()),
        ("intact -2 600k".into(), s2.clone()),
        ("intact small".into(), small.clone()),
        ("intact empty stream".into(), empty.clone()),
        ("s1+s2".into(), [&s1[..], &s2].concat()),
        ("s1+s3+s2".into(), [&s1[..], &s3, &s2].concat()),
        (
            "s1+garbage+s2".into(),
            [&s1[..], &gen_random(777, 3), &s2].concat(),
        ),
        (
            "garbage+s1".into(),
            [&gen_random(1001, 4)[..], &s1].concat(),
        ),
        ("s1 without first 100 bytes".into(), s1[100..].to_vec()),
        ("s1 without header".into(), s1[4..].to_vec()),
        (
            "s1 + trailing garbage".into(),
            [&s1[..], b"trailing garbage".as_slice()].concat(),
        ),
        ("small x 3".into(), small.repeat(3)),
        ("empty file".into(), vec![]),
        ("one byte".into(), vec![b'B']),
        ("BZh9 only".into(), b"BZh9".to_vec()),
        ("text".into(), gen_text(20_000, 5)),
        ("random 10k".into(), gen_random(10_000, 6)),
        ("zeros 10k".into(), vec![0; 10_000]),
        (
            "block magic at end only".into(),
            [b"BZh9".as_slice(), &BLOCK_MAGIC].concat(),
        ),
        (
            "2 block magics adjacent".into(),
            [b"BZh9".as_slice(), &BLOCK_MAGIC, &BLOCK_MAGIC].concat(),
        ),
        ("magic file 3".into(), magic_file(3)),
        ("magic file 1000".into(), magic_file(1000)),
        ("s1 shifted 1 bit".into(), shift_bits(&s1, 1)),
        ("s1 shifted 3 bits".into(), shift_bits(&s1, 3)),
        ("s1 shifted 7 bits".into(), shift_bits(&s1, 7)),
        (
            "s1+s2 shifted 5 bits".into(),
            shift_bits(&[&s1[..], &s2].concat(), 5),
        ),
    ];
    // truncations and damage of the multi-block stream
    for _ in 0..8 {
        let n = rng.below(s1.len() as u64) as usize;
        inputs.push((format!("s1 truncated at {n}"), s1[..n].to_vec()));
    }
    for k in [1usize, 2, 5, 6, 7, 10, 13, 14, 20, 30] {
        inputs.push((format!("s1 minus last {k}"), s1[..s1.len() - k].to_vec()));
    }
    for _ in 0..8 {
        let mut d = s1.clone();
        for _ in 0..3 {
            let i = rng.below(d.len() as u64) as usize;
            d[i] ^= 1 << rng.below(8);
        }
        inputs.push((
            "s1 with 3 bit flips".to_string() + &format!(" #{}", rng.below(1000)),
            d,
        ));
    }
    for _ in 0..5 {
        let mut d = s1.clone();
        let i = rng.below(d.len() as u64 - 6000) as usize;
        d[i..i + 5000].fill(0);
        inputs.push((format!("s1 zeroed 5000 at {i}"), d));
        let mut d = s1.clone();
        let i = rng.below(d.len() as u64) as usize;
        d.remove(i);
        inputs.push((format!("s1 byte removed at {i}"), d));
        let mut d = s1.clone();
        let i = rng.below(d.len() as u64) as usize;
        d.insert(i, 0xa5);
        inputs.push((format!("s1 byte inserted at {i}"), d));
        let mut d = s1.clone();
        let i = rng.below(d.len() as u64 - 30_000) as usize;
        d.drain(i..i + 30_000);
        inputs.push((format!("s1 30000 bytes cut at {i}"), d));
    }
    // a damaged block marker itself
    let mut d = s1.clone();
    let p = d.windows(6).position(|w| w == BLOCK_MAGIC).unwrap();
    d[p + 2] ^= 0x10;
    inputs.push(("s1 first block magic damaged".into(), d.clone()));
    let p2 = d[p + 100..]
        .windows(6)
        .position(|w| w == BLOCK_MAGIC)
        .unwrap()
        + p
        + 100;
    d[p2 + 1] ^= 0x01;
    inputs.push(("s1 two block magics damaged".into(), d));

    let mut cases = Vec::new();
    for (l, d) in inputs {
        let d: Arc<[u8]> = Arc::from(d);
        cases.push(
            Case::recover(&["damaged.bz2"])
                .label(format!("recover {l}"))
                .file_arc("damaged.bz2", &d),
        );
    }
    let z: Arc<[u8]> = Arc::from(s2.clone());
    // names and places
    for (name, label) in [
        ("damaged", "no suffix"),
        ("damaged.bz2", "bz2"),
        ("damaged.BZ2", "upper suffix"),
        ("d.tbz2", "tbz2"),
        ("sub/damaged.bz2", "in sub dir"),
        ("sub/deeper/x", "deep no suffix"),
        ("./damaged.bz2", "dot slash"),
        ("a b.bz2", "space"),
        ("-x.bz2", "dash"),
        ("rec00001damaged.bz2", "named like output"),
        (".bz2", "only suffix"),
        ("x.bz2.bz2", "double suffix"),
    ] {
        cases.push(
            Case::recover(&[name])
                .label(format!("recover name {label}: {name}"))
                .file_arc(name, &z),
        );
    }
    // output collisions
    cases.push(
        Case::recover(&["damaged.bz2"])
            .label("recover existing outputs overwritten")
            .file_arc("damaged.bz2", &z)
            .file("rec00001damaged.bz2", b"OLD")
            .file_mode("rec00002damaged.bz2", b"OLD", 0o444),
    );
    cases.push(
        Case::recover(&["damaged.bz2"])
            .label("recover output is a directory")
            .file_arc("damaged.bz2", &z)
            .dir("rec00001damaged.bz2"),
    );
    cases.push(
        Case::recover(&["damaged.bz2"])
            .label("recover output is a symlink")
            .file_arc("damaged.bz2", &z)
            .file("t", b"T")
            .symlink("rec00001damaged.bz2", "t"),
    );
    cases.push(
        Case::recover(&["damaged.bz2"])
            .label("recover second output blocked")
            .file_arc("damaged.bz2", &z)
            .dir("rec00002damaged.bz2"),
    );
    if !is_root() {
        cases.push(
            Case::recover(&["ro/damaged.bz2"])
                .label("recover into read-only dir")
                .file_arc("ro/damaged.bz2", &z)
                .dir_mode("ro", 0o555),
        );
        cases.push(
            Case::recover(&["damaged.bz2"])
                .label("recover unreadable input")
                .file_mode("damaged.bz2", &z[..], 0o000),
        );
        cases.push(
            Case::recover(&["damaged.bz2"])
                .label("recover write-only input")
                .file_mode("damaged.bz2", &z[..], 0o200),
        );
    }
    // argv handling and messages
    cases.push(Case::recover(&[]).label("recover no args"));
    cases.push(
        Case::recover(&["a", "b"])
            .label("recover two args")
            .file("a", &s1)
            .file("b", &s1),
    );
    cases.push(Case::recover(&["a", "b", "c"]).label("recover three args"));
    cases.push(Case::recover(&["nofile.bz2"]).label("recover missing file"));
    cases.push(Case::recover(&["sub/nofile.bz2"]).label("recover missing dir"));
    cases.push(
        Case::recover(&["dir.bz2"])
            .label("recover directory operand")
            .dir("dir.bz2"),
    );
    cases.push(Case::recover(&["-h"]).label("recover -h"));
    cases.push(Case::recover(&["--help"]).label("recover --help"));
    cases.push(Case::recover(&["-V"]).label("recover -V"));
    cases.push(Case::recover(&["--"]).label("recover --"));
    cases.push(Case::recover(&[""]).label("recover empty name"));
    cases.push(Case::recover(&["-"]).label("recover dash").stdin(&s2[..]));
    cases.push(
        Case::recover(&["l.bz2"])
            .label("recover symlink input")
            .file_arc("t.bz2", &z)
            .symlink("l.bz2", "t.bz2"),
    );
    cases.push(
        Case::recover(&["dangling.bz2"])
            .label("recover dangling symlink")
            .symlink("dangling.bz2", "nowhere"),
    );
    for n in [
        1970usize, 1975, 1979, 1980, 1981, 1990, 1999, 2000, 2500, 5000,
    ] {
        let long = "n".repeat(n);
        cases.push(
            Case::recover(&[&long]).label(format!("recover missing file with name of {n} bytes")),
        );
    }
    for n in [150usize, 240] {
        let name = format!("{}.bz2", "q".repeat(n));
        cases.push(
            Case::recover(&[&name])
                .label(format!("recover long present name {n}"))
                .file_arc(&name, &z),
        );
    }
    // 1960-byte path made of short components (accepted by the length check; output name longer)
    {
        let comp = "d".repeat(90);
        let mut path = String::new();
        while path.len() < 1900 {
            path.push_str(&comp);
            path.push('/');
        }
        path.push_str("f.bz2");
        cases.push(
            Case::recover(&[&path])
                .label(format!("recover deep path of {} bytes", path.len()))
                .file_arc(&path, &small.clone().into_boxed_slice().into()),
        );
    }
    // program name variants (argv[0] is printed verbatim)
    for a0 in [
        "bzip2recover",
        "./bzip2recover",
        "/x/y/bzip2recover",
        "r",
        "",
        &"p".repeat(1999),
        &"p".repeat(2500),
    ] {
        cases.push(
            Case::recover(&["damaged.bz2"])
                .argv0(a0)
                .label(format!("recover argv0 {:?}", &a0[..a0.len().min(30)]))
                .file_arc("damaged.bz2", &z),
        );
        cases.push(
            Case::recover(&[])
                .argv0(a0)
                .label(format!("recover usage argv0 {:?}", &a0[..a0.len().min(30)])),
        );
    }
    // block count limit (50000 blocks)
    for n in [49_999usize, 50_000, 50_001, 50_002] {
        let d: Arc<[u8]> = Arc::from(magic_file(n));
        cases.push(
            Case::recover(&["damaged.bz2"])
                .label(format!("recover {n} block magics"))
                .file_arc("damaged.bz2", &d)
                .timeout(300),
        );
    }
    cases
}

#[test]
fn recover_differential_then_test_every_recovered_file() {
    let cases = recover_cases();
    let ncases = cases.len();
    // the 50000-block cases make thousands of files: do not keep their outcomes
    let (big, normal): (Vec<Case>, Vec<Case>) = cases
        .into_iter()
        .partition(|c| c.label.contains("block magics"));
    let r = run_table_keep("recover_differential", normal.clone());
    let r_big = run_table_collect("recover_differential (50000-block limit)", big);

    // follow-up: bzip2 -t on every recovered file, both CLIs
    let mut follow = Vec::new();
    let mut recovered = 0usize;
    let mut tested_ok = 0usize;
    for o in r.outcomes.iter().flatten() {
        for (path, e) in &o.files {
            let base = path.rsplit('/').next().unwrap();
            if base.starts_with("rec") && base.ends_with(".bz2") && e.kind == Kind::File {
                recovered += 1;
                let d: Arc<[u8]> = Arc::from(e.data.as_slice());
                for args in [&["-t"][..], &["-tvv"], &["-dc"], &["-dcs"]] {
                    let mut a = args.to_vec();
                    a.push("f.bz2");
                    follow.push(
                        Case::bzip2(&a)
                            .label(format!("recovered {path}: {}", a.join(" ")))
                            .file_arc("f.bz2", &d),
                    );
                }
            }
        }
    }
    assert!(
        recovered > 100,
        "only {recovered} recovered files: harness degenerate?"
    );
    let rf = run_table_collect("recovered_files_bzip2_t", follow);
    for o in rf.outcomes.iter().flatten() {
        if o.status == Status::Exit(0) {
            tested_ok += 1;
        }
    }
    println!(
        "recover: {ncases} recover cases, {recovered} recovered files tested with 4 modes each"
    );
    let mut failures = r.failures.clone();
    failures.extend(r_big.failures.clone());
    failures.extend(rf.failures.clone());
    if !failures.is_empty() {
        panic!(
            "{} mismatches (first 12 below)\n{}",
            failures.len(),
            failures
                .iter()
                .take(12)
                .cloned()
                .collect::<Vec<_>>()
                .join("\n")
        );
    }
    let _ = tested_ok;
}

#[test]
fn recover_end_state_of_the_reference_is_sane() {
    // Independent check that the harness sees what bzip2recover really does: 1.2 MB at -1 is several blocks, each
    // recovered file is a valid stream and the concatenated decompressions equal the input.
    let data = gen_mixed(1_200_000, 31);
    let z = c_compress(&data, 1);
    let o = check(&Case::recover(&["damaged.bz2"]).file("damaged.bz2", &z));
    assert_eq!(o.status, Status::Exit(0));
    let mut names: Vec<&String> = o.files.keys().filter(|k| k.starts_with("rec")).collect();
    names.sort();
    assert!(names.len() >= 5, "{names:?}");
    assert_eq!(names[0], "rec00001damaged.bz2");
    let mut all = Vec::new();
    for n in names {
        let (r, out) = bzip2_oracle::buff_to_buff_decompress(&o.files[n].data, 2_000_000, 0, 0);
        assert_eq!(r, bzip2_oracle::BZ_OK, "{n}");
        all.extend(out);
    }
    assert_eq!(all, data);
}
