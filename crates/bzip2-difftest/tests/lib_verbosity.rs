//! Test 7: the diagnostics the libraries print on stderr with verbosity 1..4, byte for byte.
//!
//! The libraries write with `fprintf(stderr, ..)`, so the comparison runs each implementation in a child process (this
//! test binary re-executed with an environment variable selecting the mode) whose stderr is a pipe.

use bzip2_difftest::corpus;
use bzip2_difftest::mutate;
use bzip2_difftest::*;
use std::process::{Command, Stdio};

const ENV: &str = "BZ_DT_VERBOSITY_CHILD";

/// Everything the child does for one implementation and verbosity; markers on stderr keep the two streams aligned.
fn workload<A: Api>(v: i32) {
    let mark = |s: &str| eprintln!("=== {s}");
    let mut inputs: Vec<(String, Vec<u8>, i32, i32)> = vec![
        ("empty".into(), Vec::new(), 9, 30),
        (
            "hello".into(),
            b"hello, hello, hello world\n".to_vec(),
            9,
            30,
        ),
        ("text-3000".into(), corpus::text(1, 3000), 5, 0),
        ("random-2000".into(), corpus::random_bytes(2, 2000), 1, 250),
        ("run-300".into(), vec![b'r'; 300], 2, 30),
        ("zero-runs-40000".into(), corpus::zero_runs(3, 40000), 9, 30),
        (
            "periodic-3-30000-wf1".into(),
            corpus::periodic(3, 30000),
            9,
            1,
        ),
        ("periodic-2-5000".into(), corpus::periodic(2, 5000), 3, 30),
        (
            "repeat-random-60000-wf2".into(),
            corpus::repeated_random(5, 50, 60000),
            9,
            2,
        ),
        (
            "multi-block-bs1".into(),
            corpus::periodic(7, 250_000),
            1,
            30,
        ),
    ];
    inputs.push(("text-250000-bs1".into(), corpus::text(4, 250_000), 1, 30));
    let mut streams = Vec::new();
    for (name, data, bs, wf) in &inputs {
        mark(&format!("b2b-compress {name} bs={bs} wf={wf}"));
        let r = b2b_compress::<A>(data, compress_bound(data.len()), *bs, v, *wf);
        assert_eq!(r.ret, BZ_OK);
        mark(&format!("stream-compress {name} bs={bs} wf={wf}"));
        let t = run_comp::<A>(data, *bs, v, *wf, &std_comp_ops(777, 555, 1000, 1));
        assert_eq!(t.out.len() as u32 > 0, true);
        streams.push((name.clone(), r.output().to_vec(), data.len()));
    }
    for (name, st, plain) in &streams {
        for small in [0, 1] {
            mark(&format!("b2b-decompress {name} small={small}"));
            let r = b2b_decompress::<A>(st, plain + 8, small, v);
            assert_eq!(r.ret, BZ_OK);
            mark(&format!("stream-decompress {name} small={small}"));
            let _ = run_decomp::<A>(st, v, small, 333, 444, 1 << 24, false);
        }
    }
    // damaged streams: error paths print too
    let bases = mutate::base_streams();
    let muts = mutate::generate(&bases, 3000, 99);
    for (i, m) in muts.iter().enumerate().step_by(97) {
        mark(&format!("mutant {i} {}", m.kind));
        let _ = b2b_decompress::<A>(&m.data, 1 << 16, (i % 2) as i32, v);
        let _ = run_decomp::<A>(&m.data, v, 0, 5, 50, 1 << 20, false);
    }
    mark("done");
}

/// Entry point of the child process; a no-op when the environment variable is not set.
#[test]
fn verbosity_child() {
    let Ok(spec) = std::env::var(ENV) else { return };
    let (which, v) = spec.split_once(':').unwrap();
    let v: i32 = v.parse().unwrap();
    match which {
        "ref" => workload::<CRef>(v),
        "sut" => workload::<Sut>(v),
        _ => panic!("bad spec {spec}"),
    }
}

fn run_child(which: &str, v: i32) -> Vec<u8> {
    let out = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "verbosity_child",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(ENV, format!("{which}:{v}"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .expect("spawn child");
    assert!(
        out.status.success(),
        "child {which} v={v} failed: {:?}\nstderr tail: {}",
        out.status,
        String::from_utf8_lossy(&out.stderr[out.stderr.len().saturating_sub(2000)..])
    );
    out.stderr
}

fn first_diff_lines(a: &[u8], b: &[u8]) -> String {
    let (sa, sb) = (String::from_utf8_lossy(a), String::from_utf8_lossy(b));
    let (la, lb): (Vec<&str>, Vec<&str>) = (sa.lines().collect(), sb.lines().collect());
    for i in 0..la.len().max(lb.len()) {
        let (x, y) = (la.get(i), lb.get(i));
        if x != y {
            let lo = i.saturating_sub(3);
            return format!(
                "first differing line {} of ref ({} lines) / sut ({} lines):\n  ref: {:?}\n  sut: {:?}\n  context:\n    {}",
                i + 1,
                la.len(),
                lb.len(),
                x,
                y,
                la[lo..i].join("\n    ")
            );
        }
    }
    "no line difference (trailing bytes differ)".into()
}

fn compare_level(v: i32) {
    let r = run_child("ref", v);
    let s = run_child("sut", v);
    if v == 0 {
        // verbosity 0 prints nothing in C, except what the markers add; both must agree anyway
        assert!(!r.is_empty());
    } else {
        assert!(
            r.len() > 5000,
            "C printed suspiciously little at verbosity {v}: {} bytes",
            r.len()
        );
    }
    if r != s {
        panic!(
            "stderr differs at verbosity {v} (ref {} bytes, sut {} bytes): {}",
            r.len(),
            s.len(),
            first_diff_lines(&r, &s)
        );
    }
}

#[test]
fn verbosity_0_prints_only_markers() {
    compare_level(0);
    let r = String::from_utf8(run_child("ref", 0)).unwrap();
    assert!(
        r.lines().all(|l| l.starts_with("===")),
        "C printed diagnostics at verbosity 0"
    );
}

#[test]
fn verbosity_1_stderr_identical() {
    compare_level(1);
}
#[test]
fn verbosity_2_stderr_identical() {
    compare_level(2);
}
#[test]
fn verbosity_3_stderr_identical() {
    compare_level(3);
}
#[test]
fn verbosity_4_stderr_identical() {
    compare_level(4);
}

#[test]
fn verbosity_output_covers_the_interesting_diagnostics_in_c() {
    // guards the workload: the C output must contain the diagnostics we claim to cover
    let v1 = String::from_utf8(run_child("ref", 1)).unwrap();
    let v2 = String::from_utf8(run_child("ref", 2)).unwrap();
    let v3 = String::from_utf8(run_child("ref", 3)).unwrap();
    let v4 = String::from_utf8(run_child("ref", 4)).unwrap();
    assert!(v2.contains("final combined CRC = 0x"));
    assert!(v2.contains("[1: huff+mtf "), "decompress per-block line");
    assert!(v4.contains("block 1: crc = 0x"), "per-block crc line");
    assert!(
        v4.contains("combined CRCs: stored = 0x"),
        "decompress CRC line"
    );
    assert!(
        v2.contains("too repetitive; using fallback sorting algorithm"),
        "fallbackSort path not reached"
    );
    assert!(v3.contains("pass 1: size is"), "code length passes");
    assert!(v4.len() > v3.len() && v3.len() > v2.len() && v2.len() > v1.len());
}
