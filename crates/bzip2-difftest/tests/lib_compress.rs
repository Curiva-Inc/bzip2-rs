//! Tests 2 and 3: compressed bytes identical (one-shot and streaming) over blockSize x workFactor, and the
//! streaming compressor's call-by-call behaviour for every input/output window and action pattern.

use bzip2_difftest::corpus::{self, Sample};
use bzip2_difftest::*;

const WORK_FACTORS: [i32; 11] = [0, 1, 2, 5, 10, 30, 50, 100, 150, 200, 250];
const BIG: usize = 1 << 20;

fn ctx(s: &Sample, bs: i32, wf: i32, what: &str, d: String) -> String {
    format!(
        "input {:?} ({} bytes), bs={bs} wf={wf}, {what}: {d}",
        s.name,
        s.data.len()
    )
}

#[test]
fn compress_oneshot_matrix_all_block_sizes_and_work_factors() {
    let samples = corpus::matrix_subset();
    let mut cases = Vec::new();
    for bs in 1..=9 {
        for &wf in &WORK_FACTORS {
            cases.push((bs, wf));
        }
    }
    let fails = par_check(&cases, |&(bs, wf)| {
        for s in &samples {
            if let Some(d) = check_b2b_compress(&s.data, bs, wf) {
                return Some(ctx(s, bs, wf, "one-shot", d));
            }
        }
        None
    });
    assert_no_mismatch("oneshot_matrix", cases.len(), &fails);
}

#[test]
fn compress_streaming_matrix_all_block_sizes_and_work_factors() {
    let samples = corpus::matrix_subset();
    let mut cases = Vec::new();
    for bs in 1..=9 {
        for &wf in &WORK_FACTORS {
            cases.push((bs, wf));
        }
    }
    let fails = par_check(&cases, |&(bs, wf)| {
        for s in &samples {
            for (take, win) in [(4096usize, 4096usize), (usize::MAX, BIG), (1000, 37)] {
                let ops = std_comp_ops(take, win, 0, 0);
                if let Some(d) = compare_comp(&s.data, bs, 0, wf, &ops) {
                    return Some(ctx(
                        s,
                        bs,
                        wf,
                        &format!("streaming take={take} win={win}"),
                        d,
                    ));
                }
            }
            // the streaming output must also equal the one-shot output (both from C: proves the driver)
            let mut tr = run_comp::<CRef>(&s.data, bs, 0, wf, &std_comp_ops(777, 555, 0, 0));
            let one = c_compress(&s.data, bs, wf);
            if tr.out != one {
                return Some(ctx(s, bs, wf, "driver", "C streaming != C one-shot".into()));
            }
            tr.out.clear();
        }
        None
    });
    assert_no_mismatch("streaming_matrix", cases.len(), &fails);
}

#[test]
fn compress_streaming_matches_oneshot_on_rust_side() {
    // The Rust one-shot and the Rust streaming output are the same bytes as the C one-shot.
    let samples = corpus::matrix_subset();
    let fails = par_check(&samples, |s| {
        for (bs, wf) in [(9, 30), (1, 30), (3, 0), (2, 1)] {
            let c = c_compress(&s.data, bs, wf);
            let tr = run_comp::<Sut>(&s.data, bs, 0, wf, &std_comp_ops(4096, 4096, 0, 0));
            if let Some(d) = bytes_diff("rust streaming vs C one-shot", &c, &tr.out) {
                return Some(ctx(s, bs, wf, "stream", d));
            }
        }
        None
    });
    assert_no_mismatch("stream_vs_oneshot", samples.len(), &fails);
}

const CHUNKS: [usize; 7] = [1, 2, 3, 7, 100, 4096, usize::MAX];
const WINS: [usize; 6] = [1, 2, 5, 100, 4096, BIG];

fn pattern_ops(take: usize, win: usize) -> Vec<(String, Vec<COp>)> {
    let mut v = Vec::new();
    v.push(("run*,finish".to_string(), std_comp_ops(take, win, 0, 0)));
    for fe in [13usize, 500] {
        v.push((
            format!("run+flush-with-chunk every {fe}"),
            std_comp_ops(take, win, fe, 1),
        ));
        v.push((
            format!("run+empty-flush every {fe}"),
            std_comp_ops(take, win, fe, 2),
        ));
    }
    v.push((
        "finish immediately".to_string(),
        vec![COp::Pump {
            action: BZ_FINISH,
            take: usize::MAX,
            win,
        }],
    ));
    // flush at the very start, nothing fed yet
    v.push((
        "flush first".to_string(),
        [
            vec![COp::Pump {
                action: BZ_FLUSH,
                take: 0,
                win,
            }],
            std_comp_ops(take, win, 0, 0),
        ]
        .concat(),
    ));
    v
}

#[test]
fn compress_call_patterns_small_inputs() {
    let samples = corpus::small_set();
    let mut cases = Vec::new();
    for s in &samples {
        for &take in &CHUNKS {
            for &win in &WINS {
                cases.push((s, take, win));
            }
        }
    }
    let fails = par_check(&cases, |&(s, take, win)| {
        for (bs, wf) in [(9, 30), (1, 1)] {
            for (name, ops) in pattern_ops(take, win) {
                if let Some(d) = compare_comp(&s.data, bs, 0, wf, &ops) {
                    return Some(ctx(
                        s,
                        bs,
                        wf,
                        &format!("take={take} win={win} pattern '{name}'"),
                        d,
                    ));
                }
            }
        }
        None
    });
    assert_no_mismatch("call_patterns_small", cases.len(), &fails);
}

#[test]
fn compress_call_patterns_medium_inputs() {
    let med = vec![
        Sample {
            name: "text-60000".into(),
            data: corpus::text(41, 60000),
        },
        Sample {
            name: "zero-runs-30000".into(),
            data: corpus::zero_runs(42, 30000),
        },
        Sample {
            name: "multi-block-text-250000".into(),
            data: corpus::text(43, 250000),
        },
    ];
    let mut cases = Vec::new();
    for (si, s) in med.iter().enumerate() {
        for &take in &CHUNKS {
            for &win in &WINS {
                // multi-block input with 1-byte chunks / windows is millions of calls: use >= 100 there
                if si == 2 && (take < 100 || win < 100) {
                    continue;
                }
                cases.push((s, take, win));
            }
        }
    }
    let fails = par_check(&cases, |&(s, take, win)| {
        let bs = if s.data.len() > 100000 { 1 } else { 9 };
        for (name, ops) in pattern_ops(take, win) {
            if let Some(d) = compare_comp(&s.data, bs, 0, 30, &ops) {
                return Some(ctx(
                    s,
                    bs,
                    30,
                    &format!("take={take} win={win} pattern '{name}'"),
                    d,
                ));
            }
        }
        None
    });
    assert_no_mismatch("call_patterns_medium", cases.len(), &fails);
}

fn data_for_sequence() -> Vec<u8> {
    corpus::text(51, 5000)
}

/// Scripted sequences that provoke the sequence/param error paths.
fn error_scripts() -> Vec<(&'static str, Vec<COp>)> {
    let call = |action, take, win| COp::Call { action, take, win };
    let pump = |action, take, win| COp::Pump { action, take, win };
    vec![
        (
            "calls after STREAM_END",
            vec![
                pump(BZ_RUN, usize::MAX, 100),
                pump(BZ_FINISH, 0, 100),
                call(BZ_RUN, 10, 100),
                call(BZ_FLUSH, 0, 100),
                call(BZ_FINISH, 0, 100),
                call(BZ_FINISH, 0, 0),
                call(7, 0, 100),
                call(-1, 0, 100),
            ],
        ),
        (
            "invalid action first",
            vec![
                call(3, 10, 100),
                call(-1, 10, 100),
                call(99, 0, 0),
                pump(BZ_RUN, 50, 100),
                pump(BZ_FINISH, 0, 4096),
            ],
        ),
        (
            "invalid action after data",
            vec![
                pump(BZ_RUN, 300, 100),
                call(3, 10, 100),
                call(100, 10, 1),
                call(-5, 0, 1),
                pump(BZ_FINISH, 0, 4096),
            ],
        ),
        (
            "RUN/FLUSH after FINISH began",
            vec![
                pump(BZ_RUN, 500, 100),
                call(BZ_FINISH, 0, 1),
                call(BZ_RUN, 0, 100),
                call(BZ_RUN, 5, 100),
                call(BZ_FLUSH, 0, 100),
                call(9, 0, 100),
                call(BZ_FINISH, 0, 1),
                pump(BZ_FINISH, 0, 3),
            ],
        ),
        (
            "FINISH with input then RUN with input",
            vec![
                call(BZ_FINISH, usize::MAX, 1),
                call(BZ_RUN, 7, 1),
                pump(BZ_FINISH, 0, 100),
            ],
        ),
        (
            "RUN/FINISH during FLUSH, FLUSH with changed input",
            vec![
                pump(BZ_RUN, 300, 100),
                call(BZ_FLUSH, 50, 1),
                call(BZ_RUN, 0, 100),
                call(BZ_FINISH, 0, 100),
                call(BZ_FLUSH, 3, 1),
                call(BZ_FLUSH, 0, 1),
                pump(BZ_FLUSH, 0, 1),
                pump(BZ_RUN, 100, 100),
                pump(BZ_FINISH, 0, 100),
            ],
        ),
        (
            "zero-sized output windows",
            vec![
                call(BZ_RUN, 700, 0),
                call(BZ_RUN, 700, 0),
                call(BZ_FLUSH, 0, 0),
                call(BZ_FLUSH, 0, 0),
                pump(BZ_FLUSH, 0, 2),
                call(BZ_RUN, 50, 0),
                call(BZ_FINISH, 0, 0),
                call(BZ_FINISH, 0, 0),
                pump(BZ_FINISH, 0, 1),
                call(BZ_FINISH, 0, 0),
            ],
        ),
        (
            "zero input, zero window, finish",
            vec![
                call(BZ_FINISH, 0, 0),
                call(BZ_FINISH, 0, 0),
                pump(BZ_FINISH, 0, 1000),
            ],
        ),
        (
            "flush empty stream",
            vec![
                call(BZ_FLUSH, 0, 100),
                call(BZ_FLUSH, 0, 100),
                pump(BZ_FLUSH, 0, 1),
                pump(BZ_FINISH, 0, 100),
            ],
        ),
        (
            "run with take 0 repeatedly",
            vec![
                call(BZ_RUN, 0, 0),
                call(BZ_RUN, 0, 100),
                call(BZ_RUN, 0, 1),
                pump(BZ_RUN, usize::MAX, 10),
                pump(BZ_FINISH, 0, 10),
            ],
        ),
        (
            "second flush right after first completed",
            vec![
                pump(BZ_RUN, 100, 7),
                pump(BZ_FLUSH, 0, 7),
                pump(BZ_FLUSH, 0, 7),
                call(BZ_RUN, 1, 7),
                pump(BZ_FLUSH, 0, 1),
                pump(BZ_FINISH, 0, 7),
            ],
        ),
    ]
}

#[test]
fn compress_sequence_and_param_errors() {
    let data = data_for_sequence();
    let mut cases = Vec::new();
    for (name, ops) in error_scripts() {
        for bs in [1, 9] {
            cases.push((name, bs, ops.clone()));
        }
    }
    let fails = par_check(&cases, |(name, bs, ops)| {
        for d in [&data[..], &b""[..], &b"abc"[..]] {
            if let Some(m) = compare_comp(d, *bs, 0, 30, ops) {
                return Some(format!(
                    "script '{name}' bs={bs} input len {}: {m}",
                    d.len()
                ));
            }
        }
        None
    });
    assert_no_mismatch("sequence_errors", cases.len(), &fails);
}

#[test]
fn compress_sequence_error_scripts_produce_the_expected_codes_in_c() {
    // guards the scripts themselves: they must really reach the error codes they are named after
    let data = data_for_sequence();
    let mut seen = std::collections::BTreeSet::new();
    for (_, ops) in error_scripts() {
        let t = run_comp::<CRef>(&data, 9, 0, 30, &ops);
        for e in &t.events {
            seen.insert(e.ret);
        }
    }
    for code in [
        BZ_SEQUENCE_ERROR,
        BZ_PARAM_ERROR,
        BZ_RUN_OK,
        BZ_FLUSH_OK,
        BZ_FINISH_OK,
        BZ_STREAM_END,
    ] {
        assert!(
            seen.contains(&code),
            "scripts never produce {} (saw {seen:?})",
            code_name(code)
        );
    }
}

#[test]
fn compress_init_failure_is_reported_identically() {
    for (bs, wf) in [
        (0, 30),
        (10, 30),
        (-1, 0),
        (5, -1),
        (5, 251),
        (i32::MAX, 0),
        (i32::MIN, 0),
        (1, i32::MAX),
    ] {
        let r = run_comp::<CRef>(b"x", bs, 0, wf, &std_comp_ops(1, 1, 0, 0));
        let s = run_comp::<Sut>(b"x", bs, 0, wf, &std_comp_ops(1, 1, 0, 0));
        assert_eq!(r.init, BZ_PARAM_ERROR);
        assert_eq!(r.diff(&s), None, "bs={bs} wf={wf}");
    }
}
