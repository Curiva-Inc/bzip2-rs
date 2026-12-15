//! Every work factor 0..=250 (not a sample) x every block size 1..=9: compressed bytes identical to the C original,
//! one-shot and streaming, on inputs that make the fallback-sort switch depend on the work factor.

use bzip2_difftest::corpus::{self, Sample};
use bzip2_difftest::*;

fn inputs() -> Vec<Sample> {
    let mk = |name: &str, data: Vec<u8>| Sample {
        name: name.into(),
        data,
    };
    vec![
        mk(
            "repeat-random-1000-120000",
            corpus::repeated_random(811, 1000, 120000),
        ),
        mk("periodic-2-40000", corpus::periodic(2, 40000)),
        mk("text-60000", corpus::text(77, 60000)),
    ]
}

#[test]
fn every_work_factor_every_block_size_matches_c() {
    let samples = inputs();
    let mut cases = Vec::new();
    for bs in 1..=9 {
        for wf in 0..=250 {
            cases.push((bs, wf));
        }
    }
    let fails = par_check(&cases, |&(bs, wf)| {
        for s in &samples {
            if let Some(d) = check_b2b_compress(&s.data, bs, wf) {
                return Some(format!("input {:?}, bs={bs} wf={wf}: {d}", s.name));
            }
            let ops = std_comp_ops(5000, 4099, 0, 0);
            if let Some(d) = compare_comp(&s.data, bs, 0, wf, &ops) {
                return Some(format!(
                    "input {:?}, bs={bs} wf={wf} streaming: {d}",
                    s.name
                ));
            }
        }
        None
    });
    assert_no_mismatch("wf_sweep", cases.len(), &fails);
}
