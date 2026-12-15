//! Test 1: the corpus, compressed and decompressed through the one-shot API by C and by the system under test.

use bzip2_difftest::corpus::{self, Sample};
use bzip2_difftest::*;

fn run_group(test: &str, samples: &[Sample], bs: i32, wf: i32) {
    let fails = par_check(samples, |s| {
        check_full_cycle(&s.data, bs, wf).map(|d| {
            format!(
                "input {:?} ({} bytes), bs={bs} wf={wf}: {d}",
                s.name,
                s.data.len()
            )
        })
    });
    assert_no_mismatch(test, samples.len(), &fails);
}

#[test]
fn corpus_is_deterministic_and_shaped() {
    let a = corpus::edge_cases();
    let b = corpus::edge_cases();
    assert_eq!(a.len(), b.len());
    assert!(a
        .iter()
        .zip(&b)
        .all(|(x, y)| x.name == y.name && x.data == y.data));
    // empty, 1 byte, 256 single bytes, runs 1..=300 are all present
    assert!(a.iter().any(|s| s.data.is_empty()));
    for n in 1..=300usize {
        assert!(a
            .iter()
            .any(|s| s.name == format!("run-a-x{n}") && s.data.len() == n));
    }
    for b in 0..=255u8 {
        assert!(a.iter().any(|s| s.data == [b]));
    }
    assert_eq!(corpus::rle1_edges().len(), 252 + 2);
    for bs in 1..=9usize {
        let sizes: Vec<usize> = corpus::block_boundary(bs)
            .iter()
            .map(|s| s.data.len())
            .collect();
        let cap = 100000 * bs - 19;
        assert_eq!(sizes, (cap - 3..=cap + 3).collect::<Vec<_>>());
    }
    assert!(corpus::large().iter().all(|s| s.data.len() >= 2_000_000));
    // names are unique within each group
    for g in [
        corpus::edge_cases(),
        corpus::rle1_edges(),
        corpus::standard(),
        corpus::fallback_triggers(),
        corpus::oracle_files(),
    ] {
        let mut n: Vec<&str> = g.iter().map(|s| s.name.as_str()).collect();
        n.sort_unstable();
        n.dedup();
        assert_eq!(n.len(), g.len());
    }
}

#[test]
fn corpus_edge_cases() {
    run_group("edge_cases", &corpus::edge_cases(), 9, 30);
}

#[test]
fn corpus_edge_cases_bs1_wf0() {
    run_group("edge_cases bs1", &corpus::edge_cases(), 1, 0);
}

#[test]
fn corpus_rle1_edges() {
    run_group("rle1_edges", &corpus::rle1_edges(), 9, 30);
    run_group("rle1_edges bs1", &corpus::rle1_edges(), 1, 250);
}

#[test]
fn corpus_standard() {
    run_group("standard", &corpus::standard(), 9, 30);
    run_group("standard bs3", &corpus::standard(), 3, 1);
}

#[test]
fn corpus_oracle_files() {
    let f = corpus::oracle_files();
    for bs in [1, 5, 9] {
        run_group("oracle_files", &f, bs, 30);
    }
    // the shipped sample streams decode to the .ref files, identically (all windows are in lib_decompress)
    let refs = corpus::oracle_files();
    for (z, r) in corpus::oracle_bz2().iter().zip(refs.iter()) {
        for small in [0, 1] {
            let cap = r.data.len() + 10;
            assert_eq!(
                check_b2b_decompress(&z.data, cap, small),
                None,
                "{}",
                z.name
            );
            let s = b2b_decompress::<Sut>(&z.data, cap, small, 0);
            assert_eq!(s.ret, BZ_OK, "{}", z.name);
            assert_eq!(s.output(), &r.data[..], "{} small={small}", z.name);
        }
    }
}

#[test]
fn corpus_block_boundaries_every_block_size() {
    let mut all = Vec::new();
    for bs in 1..=9i32 {
        for s in corpus::block_boundary(bs as usize) {
            all.push((bs, s));
        }
    }
    let fails = par_check(&all, |(bs, s)| {
        // also the neighbouring work factors, since boundary blocks sort differently
        for wf in [30, 0, 250] {
            if let Some(d) = check_b2b_compress(&s.data, *bs, wf) {
                return Some(format!("input {:?} bs={bs} wf={wf}: {d}", s.name));
            }
        }
        check_full_cycle(&s.data, *bs, 30).map(|d| format!("input {:?} bs={bs}: {d}", s.name))
    });
    assert_no_mismatch("block_boundaries", all.len(), &fails);
}

#[test]
fn corpus_block_boundary_inputs_cross_block_sizes() {
    // an input sized for block size N compressed with block sizes N-1, N, N+1: one block more or less
    let mut cases = Vec::new();
    for n in 2..=8usize {
        for s in corpus::block_boundary(n).into_iter().step_by(3) {
            for bs in [n as i32 - 1, n as i32, n as i32 + 1] {
                cases.push((bs, s.clone()));
            }
        }
    }
    let fails = par_check(&cases, |(bs, s)| {
        check_b2b_compress(&s.data, *bs, 30).map(|d| format!("input {:?} bs={bs}: {d}", s.name))
    });
    assert_no_mismatch("block_boundary_cross", cases.len(), &fails);
}

#[test]
fn corpus_large() {
    let large = corpus::large();
    let mut cases: Vec<(i32, i32, &Sample)> = large.iter().map(|s| (9, 30, s)).collect();
    cases.push((1, 30, &large[0]));
    cases.push((5, 0, &large[3]));
    cases.push((9, 250, &large[1]));
    let fails = par_check(&cases, |(bs, wf, s)| {
        check_full_cycle(&s.data, *bs, *wf).map(|d| {
            format!(
                "input {:?} ({} bytes) bs={bs} wf={wf}: {d}",
                s.name,
                s.data.len()
            )
        })
    });
    assert_no_mismatch("large", cases.len(), &fails);
}

#[test]
fn corpus_fallback_sort_low_work_factors() {
    let trig = corpus::fallback_triggers();
    let mut cases = Vec::new();
    for s in &trig {
        for &wf in corpus::LOW_WORK_FACTORS.iter().chain([0, 30, 250].iter()) {
            for bs in [9, 1] {
                cases.push((bs, wf, s));
            }
        }
    }
    let fails = par_check(&cases, |(bs, wf, s)| {
        check_b2b_compress(&s.data, *bs, *wf)
            .map(|d| format!("input {:?} bs={bs} wf={wf}: {d}", s.name))
    });
    assert_no_mismatch("fallback_sort", cases.len(), &fails);
    // and the decode side of a few of them
    let fails = par_check(&trig, |s| {
        check_full_cycle(&s.data, 9, 1).map(|d| format!("input {:?}: {d}", s.name))
    });
    assert_no_mismatch("fallback_sort roundtrip", trig.len(), &fails);
}

#[test]
fn corpus_randomised_blocks_decode() {
    // hand-built randomised blocks (see corpus::randomised_stream): C must decode them to the expected data, and the
    // system under test must match C in both `small` modes and every window pattern.
    let mut built = Vec::new();
    for (i, n) in [1usize, 2, 5, 17, 100, 1000, 5000, 20000, 90000]
        .iter()
        .enumerate()
    {
        let mut seed = 1000 + i as u64;
        let (st, expect) = loop {
            if let Some(x) = corpus::randomised_stream(seed, *n, 9) {
                break x;
            }
            seed += 1000;
        };
        // validity of the construction, judged by the C original alone
        for small in [0, 1] {
            let r = b2b_decompress::<CRef>(&st, n + 10, small, 0);
            assert_eq!(
                r.ret, BZ_OK,
                "C rejected the hand-built randomised stream n={n} small={small}"
            );
            assert_eq!(
                r.output(),
                &expect[..],
                "C decoded the randomised stream n={n} to unexpected data"
            );
        }
        built.push((n, st, expect));
    }
    let mut fails = Vec::new();
    for (n, st, expect) in built.iter().map(|(n, a, b)| (**n, a, b)) {
        for small in [0, 1] {
            let s = b2b_decompress::<Sut>(st, n + 10, small, 0);
            if s.ret != BZ_OK || s.output() != &expect[..] {
                fails.push(format!("randomised n={n} small={small}: sut {s:?}"));
            }
            if let Some(d) = check_b2b_decompress(st, n + 10, small) {
                fails.push(format!("randomised n={n} small={small}: {d}"));
            }
            for (ic, w) in [(1usize, 1usize), (3, 7), (4096, 100), (usize::MAX, 1 << 20)] {
                if let Some(d) = compare_decomp(st, small, ic, w.min(n + 10), 1 << 22, true) {
                    fails.push(format!(
                        "randomised n={n} small={small} in={ic} win={w}: {d}"
                    ));
                }
            }
        }
    }
    assert_no_mismatch("randomised", built.len(), &fails);
}
