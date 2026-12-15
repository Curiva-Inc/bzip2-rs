//! Differential tests of the test programs shipped with bzip2: spewG and mk251 (full stdout compared in lock step)
//! and unzcrash (stderr of a full bit-flip sweep over a small sample).

use bzip2_difftest::cli::*;
use std::time::Duration;

#[test]
fn spewg_full_output_matches() {
    let n = compare_stream(Tool::SpewG, &[], Duration::from_secs(120))
        .unwrap_or_else(|e| panic!("{e}"));
    println!("spewG: {n} bytes compared identical (full output)");
    assert!(n > 1_000_000_000, "spewG produced only {n} bytes");
}

#[test]
fn mk251_full_output_matches() {
    let n = compare_stream(Tool::Mk251, &[], Duration::from_secs(120))
        .unwrap_or_else(|e| panic!("{e}"));
    println!("mk251: {n} bytes compared identical (full output)");
    assert!(n > 40_000_000, "mk251 produced only {n} bytes");
}

#[test]
fn unzcrash_matches_on_small_samples() {
    let mut cases = Vec::new();
    for (l, d) in [
        ("1 byte", b"x".to_vec()),
        ("empty", vec![]),
        ("text 120", gen_text(120, 1)),
        ("runs 200", gen_runs(200, 2)),
        ("random 150", gen_random(150, 3)),
        ("zeros 300", vec![0; 300]),
    ] {
        cases.push(
            Case::new(Tool::Unzcrash, format!("unzcrash {l}"))
                .args(&["sample"])
                .file("sample", d)
                .timeout(60),
        );
    }
    cases.push(Case::new(Tool::Unzcrash, "unzcrash no args"));
    cases.push(Case::new(Tool::Unzcrash, "unzcrash two args").args(&["a", "b"]));
    cases.push(Case::new(Tool::Unzcrash, "unzcrash missing file").args(&["nofile"]));
    let st = run_table("unzcrash_matches_on_small_samples", cases);
    assert!(st.stderr_nonempty >= 6, "{st:?}");
}
