//! Test 6: error codes (and every observable count and byte) on damaged streams, in both `small` modes, one-shot and
//! streaming with 1-byte windows.

use bzip2_difftest::mutate::{self, Mutant};
use bzip2_difftest::*;
use std::collections::BTreeMap;
use std::sync::Mutex;

const ONESHOT_CAP: usize = 1 << 18;
const STREAM_CAP: usize = 1 << 20;
const SEED: u64 = 0x5eed_b2b2_2026_1215;
const TOTAL: usize = 24_000;

fn all_mutants() -> (Vec<Vec<u8>>, Vec<Mutant>) {
    let bases = mutate::base_streams();
    let m = mutate::generate(&bases, TOTAL, SEED);
    (bases, m)
}

fn describe(m: &Mutant, small: i32, what: &str, d: String) -> String {
    let head: Vec<String> = m.data.iter().take(24).map(|b| format!("{b:02x}")).collect();
    format!(
        "mutant {} (base {}, {} bytes, starts {}) small={small} {what}: {d}",
        m.kind,
        if m.base == usize::MAX {
            "none".to_string()
        } else {
            m.base.to_string()
        },
        m.data.len(),
        head.join(" ")
    )
}

#[test]
fn mutants_generation_is_large_deterministic_and_varied() {
    let (_, a) = all_mutants();
    let (_, b) = all_mutants();
    assert!(a.len() >= 20_000, "only {} mutants", a.len());
    assert_eq!(a.len(), b.len());
    assert!(a
        .iter()
        .zip(&b)
        .all(|(x, y)| x.kind == y.kind && x.data == y.data));
    let mut kinds: BTreeMap<String, usize> = BTreeMap::new();
    for m in &a {
        let k = m
            .kind
            .split(|c: char| !c.is_ascii_alphabetic() && c != '-')
            .next()
            .unwrap()
            .to_string();
        *kinds.entry(k).or_default() += 1;
    }
    println!("mutant kinds: {kinds:?}");
    for k in [
        "bitflip",
        "truncate",
        "header",
        "block-magic",
        "crc-byte",
        "blocksize-digit",
        "replace",
        "insert",
        "delete",
        "swap",
        "multiflip-",
        "scramble",
        "garbage",
        "garbage-with-header",
        "garbage-with-block-magic",
    ] {
        assert!(
            kinds.keys().any(|x| x == k),
            "no mutants of kind {k}: {kinds:?}"
        );
    }
}

#[test]
fn mutants_error_codes_and_progress_match_c() {
    let (_, mutants) = all_mutants();
    let counts: Mutex<BTreeMap<&'static str, usize>> = Mutex::new(BTreeMap::new());
    let stream_counts: Mutex<BTreeMap<&'static str, usize>> = Mutex::new(BTreeMap::new());
    let fails = par_check(&mutants, |m| {
        for small in [0, 1] {
            // one-shot
            let r = b2b_decompress::<CRef>(&m.data, ONESHOT_CAP, small, 0);
            let s = match catch(|| b2b_decompress::<Sut>(&m.data, ONESHOT_CAP, small, 0)) {
                Ok(s) => s,
                Err(p) => return Some(describe(m, small, "one-shot", p)),
            };
            if let Some(d) = r.diff(&s) {
                return Some(describe(m, small, "one-shot", d));
            }
            if small == 0 {
                *counts.lock().unwrap().entry(code_name(r.ret)).or_default() += 1;
            }
            // streaming with 1-byte windows on both sides
            let tr = run_decomp::<CRef>(&m.data, 0, small, 1, 1, STREAM_CAP, false);
            let ts = match catch(|| run_decomp::<Sut>(&m.data, 0, small, 1, 1, STREAM_CAP, false)) {
                Ok(t) => t,
                Err(p) => return Some(describe(m, small, "streaming 1/1", p)),
            };
            if let Some(d) = tr.diff(&ts) {
                return Some(describe(m, small, "streaming 1/1", d));
            }
            if small == 0 {
                let last = tr.last_ret().map(code_name).unwrap_or("no call");
                *stream_counts.lock().unwrap().entry(last).or_default() += 1;
            }
        }
        None
    });
    let counts = counts.into_inner().unwrap();
    let stream_counts = stream_counts.into_inner().unwrap();
    println!(
        "{} mutants; one-shot result codes (C, small=0):",
        mutants.len()
    );
    for (k, v) in &counts {
        println!("  {k:24} {v}");
    }
    println!("streaming (1-byte windows) final status (C, small=0):");
    for (k, v) in &stream_counts {
        println!("  {k:24} {v}");
    }
    assert_no_mismatch("mutants", mutants.len(), &fails);
    for code in [
        "BZ_DATA_ERROR",
        "BZ_DATA_ERROR_MAGIC",
        "BZ_UNEXPECTED_EOF",
        "BZ_OK",
    ] {
        assert!(
            counts.contains_key(code),
            "no mutant produced {code}; table: {counts:?}"
        );
    }
    assert!(stream_counts.contains_key("BZ_STREAM_END") || stream_counts.contains_key("BZ_OK"));
}

#[test]
fn mutants_other_window_shapes() {
    // the same mutants with less pathological windows (whole input, 4-byte in / 100-byte out), strided subset
    let (_, mutants) = all_mutants();
    let subset: Vec<&Mutant> = mutants.iter().step_by(3).collect();
    let fails = par_check(&subset, |m| {
        for small in [0, 1] {
            for (ic, w) in [(usize::MAX, 1 << 16), (4, 100), (1, 4096), (3000, 1)] {
                if let Some(d) = compare_decomp(&m.data, small, ic, w, STREAM_CAP, false) {
                    return Some(describe(m, small, &format!("in={ic} out={w}"), d));
                }
            }
        }
        None
    });
    assert_no_mismatch("mutants_windows", subset.len(), &fails);
}

#[test]
fn mutants_call_after_error_or_end() {
    // one more call after the decoder reported an error / the end: C's behaviour (re-entering the saved state or
    // BZ_SEQUENCE_ERROR) is part of what the port reproduces
    let (_, mutants) = all_mutants();
    let subset: Vec<&Mutant> = mutants.iter().step_by(7).collect();
    let fails = par_check(&subset, |m| {
        for small in [0, 1] {
            for (ic, w) in [(1usize, 1usize), (usize::MAX, 4096)] {
                if let Some(d) = compare_decomp(&m.data, small, ic, w, STREAM_CAP, true) {
                    return Some(describe(
                        m,
                        small,
                        &format!("extra call after end/error, in={ic} out={w}"),
                        d,
                    ));
                }
            }
        }
        None
    });
    assert_no_mismatch("mutants_after_error", subset.len(), &fails);
}
