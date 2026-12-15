//! Test 4: the streaming and one-shot decompressors, call by call, over windows, concatenation, trailing bytes,
//! output buffers that are too small, and truncated inputs.

use bzip2_difftest::corpus::{self, Sample};
use bzip2_difftest::*;

const OUT_CAP: usize = 1 << 25;
const IN_CHUNKS: [usize; 6] = [1, 2, 3, 7, 4096, usize::MAX];
const OUT_WINS: [usize; 5] = [1, 2, 5, 100, 0 /* 0 = whole */];

struct St {
    name: String,
    stream: Vec<u8>,
    plain: Vec<u8>,
}

fn st(name: &str, plain: Vec<u8>, bs: i32, wf: i32) -> St {
    St {
        name: name.to_string(),
        stream: c_compress(&plain, bs, wf),
        plain,
    }
}

/// Small valid streams (cheap enough for every window combination).
fn small_streams() -> Vec<St> {
    let mut v = Vec::new();
    for s in corpus::small_set() {
        v.push(st(&s.name, s.data, 9, 30));
    }
    v.push(st("run-5000", vec![7u8; 5000], 1, 30));
    v.push(st("periodic-7-20000-bs1", corpus::periodic(7, 20000), 1, 1));
    v.push(st("zero-runs-3000", corpus::zero_runs(61, 3000), 2, 250));
    v
}

/// Bigger streams (windows of 1 byte would be millions of calls on some of them; the loops pick windows by size).
fn big_streams() -> Vec<St> {
    let mut v = Vec::new();
    for (z, r) in corpus::oracle_bz2().into_iter().zip(corpus::oracle_files()) {
        v.push(St {
            name: z.name,
            stream: z.data,
            plain: r.data,
        });
    }
    v.push(st(
        "multi-block-bs1-250000",
        corpus::periodic(7, 250_000),
        1,
        30,
    ));
    v.push(st(
        "multi-block-text-bs1-350000",
        corpus::text(62, 350_000),
        1,
        30,
    ));
    v
}

fn win_of(w: usize, plain_len: usize) -> usize {
    if w == 0 {
        plain_len + 64
    } else {
        w
    }
}

fn windows_case(s: &St, small: i32, ic: usize, w: usize) -> Option<String> {
    let win = win_of(w, s.plain.len());
    compare_decomp(&s.stream, small, ic, win, OUT_CAP, true).map(|d| {
        format!(
            "stream {:?} ({} -> {} bytes) small={small} in={ic} out={w}: {d}",
            s.name,
            s.stream.len(),
            s.plain.len()
        )
    })
}

#[test]
fn decompress_windows_small_streams() {
    let streams = small_streams();
    let mut cases = Vec::new();
    for s in &streams {
        for small in [0, 1] {
            for &ic in &IN_CHUNKS {
                for &w in &OUT_WINS {
                    cases.push((s, small, ic, w));
                }
            }
        }
    }
    let fails = par_check(&cases, |&(s, small, ic, w)| windows_case(s, small, ic, w));
    assert_no_mismatch("decompress_windows_small", cases.len(), &fails);
}

#[test]
fn decompress_windows_big_streams() {
    let streams = big_streams();
    let mut cases = Vec::new();
    for s in &streams {
        for small in [0, 1] {
            for &ic in &IN_CHUNKS {
                for &w in &OUT_WINS {
                    // 1-byte windows on both sides of a >100 KB stream: keep one such combination (1/1), skip the
                    // rest of the tiny-window grid for these; every other combination runs.
                    let tiny = |x: usize| x != 0 && x < 100 && x != usize::MAX;
                    if tiny(ic) && tiny(w) && !(ic == 1 && w == 1) {
                        continue;
                    }
                    cases.push((s, small, ic, w));
                }
            }
        }
    }
    let fails = par_check(&cases, |&(s, small, ic, w)| windows_case(s, small, ic, w));
    assert_no_mismatch("decompress_windows_big", cases.len(), &fails);
}

#[test]
fn decompress_output_equals_plain_in_both_implementations() {
    // sanity of the whole grid: the data decoded is the data compressed (C and SUT, streaming)
    let mut all = small_streams();
    all.extend(big_streams());
    for s in &all {
        for small in [0, 1] {
            for (name, t) in [
                (
                    "C",
                    run_decomp::<CRef>(&s.stream, 0, small, 777, 5000, OUT_CAP, false),
                ),
                (
                    "SUT",
                    run_decomp::<Sut>(&s.stream, 0, small, 777, 5000, OUT_CAP, false),
                ),
            ] {
                assert_eq!(
                    t.last_ret(),
                    Some(BZ_STREAM_END),
                    "{name} {} small={small}",
                    s.name
                );
                assert_eq!(t.out, s.plain, "{name} {} small={small}", s.name);
                assert_eq!(t.pos, s.stream.len());
            }
        }
    }
}

#[test]
fn decompress_concatenated_streams_stop_at_stream_end() {
    let a = st("a", corpus::text(71, 3000), 9, 30);
    let b = st("b", corpus::random_bytes(72, 500), 1, 30);
    let e = st("empty", Vec::new(), 5, 30);
    let combos: Vec<Vec<&St>> = vec![
        vec![&a, &b],
        vec![&e, &a],
        vec![&a, &e, &b],
        vec![&b, &b, &b],
    ];
    let mut cases = Vec::new();
    for combo in &combos {
        for small in [0, 1] {
            for &ic in &IN_CHUNKS {
                for &w in &[1usize, 7, 100, 0] {
                    cases.push((combo, small, ic, w));
                }
            }
        }
    }
    let fails = par_check(&cases, |&(combo, small, ic, w)| {
        let cat: Vec<u8> = combo
            .iter()
            .flat_map(|s| s.stream.iter().copied())
            .collect();
        let win = win_of(w, 4000);
        let label = combo
            .iter()
            .map(|s| s.name.as_str())
            .collect::<Vec<_>>()
            .join("+");
        // first stream stops with trailing bytes left over
        let r = run_decomp::<CRef>(&cat, 0, small, ic, win, OUT_CAP, true);
        let s = run_decomp::<Sut>(&cat, 0, small, ic, win, OUT_CAP, true);
        if let Some(d) = r.diff(&s) {
            return Some(format!("concat {label} small={small} in={ic} out={w}: {d}"));
        }
        if r.out != combo[0].plain {
            return Some(format!(
                "harness: C decoded {label} to something other than its first stream"
            ));
        }
        // decode the whole concatenation like bzip2.c does: restart a decoder on whatever was not consumed
        let mut rest = &cat[..];
        for (i, expect) in combo.iter().enumerate() {
            let rr = run_decomp::<CRef>(rest, 0, small, ic, win, OUT_CAP, false);
            let ss = run_decomp::<Sut>(rest, 0, small, ic, win, OUT_CAP, false);
            if let Some(d) = rr.diff(&ss) {
                return Some(format!(
                    "concat {label} part {i} small={small} in={ic} out={w}: {d}"
                ));
            }
            if rr.out != expect.plain {
                return Some(format!(
                    "harness: concat {label} part {i} decoded wrongly by C"
                ));
            }
            rest = &rest[rr.pos..];
        }
        if !rest.is_empty() {
            return Some(format!("harness: bytes left after last stream of {label}"));
        }
        // one-shot: BuffToBuff stops after the first stream as well and reports OK
        check_b2b_decompress(&cat, 1 << 16, small)
            .map(|d| format!("concat {label} one-shot small={small}: {d}"))
    });
    assert_no_mismatch("decompress_concat", cases.len(), &fails);
}

#[test]
fn decompress_trailing_garbage_after_stream() {
    let s = st("s", corpus::text(73, 2000), 9, 30);
    let mut rng = Rng::new(74);
    let mut tails: Vec<(String, Vec<u8>)> = vec![
        ("1 zero".into(), vec![0]),
        ("BZh9 only".into(), b"BZh9".to_vec()),
        ("BZh".into(), b"BZh".to_vec()),
        ("B".into(), b"B".to_vec()),
        ("newline".into(), b"\n".to_vec()),
        ("100 zeros".into(), vec![0; 100]),
        (
            "BZh9 + block magic".into(),
            b"BZh9\x31\x41\x59\x26\x53\x59".to_vec(),
        ),
    ];
    for i in 0..12 {
        let n = 1 + rng.below(60);
        tails.push((format!("random-{i}-{n}"), rng.bytes(n)));
    }
    let mut cases = Vec::new();
    for t in &tails {
        for small in [0, 1] {
            for &ic in &IN_CHUNKS {
                for &w in &[1usize, 5, 0] {
                    cases.push((t, small, ic, w));
                }
            }
        }
    }
    let fails = par_check(&cases, |&(t, small, ic, w)| {
        let mut d = s.stream.clone();
        d.extend_from_slice(&t.1);
        let win = win_of(w, 2100);
        if let Some(m) = compare_decomp(&d, small, ic, win, OUT_CAP, true) {
            return Some(format!("tail {:?} small={small} in={ic} out={w}: {m}", t.0));
        }
        let r = run_decomp::<CRef>(&d, 0, small, ic, win, OUT_CAP, false);
        if r.out != s.plain || r.last_ret() != Some(BZ_STREAM_END) {
            return Some("harness: C did not decode the stream with a tail".into());
        }
        check_b2b_decompress(&d, 4096, small)
            .map(|m| format!("tail {:?} one-shot small={small}: {m}", t.0))
    });
    assert_no_mismatch("decompress_trailing", cases.len(), &fails);
}

#[test]
fn decompress_b2b_output_buffer_too_small_every_size() {
    // every capacity from 0 to len+2 for small outputs
    let streams: Vec<St> = vec![
        st("empty", Vec::new(), 9, 30),
        st("one", b"z".to_vec(), 9, 30),
        st("hello", b"hello, hello, hello world\n".to_vec(), 9, 30),
        st("run-300", vec![b'r'; 300], 3, 30),
        st("text-1500", corpus::text(81, 1500), 9, 30),
        st("rle-edge", corpus::rle1_edges().remove(3).data, 9, 30),
    ];
    let mut cases = Vec::new();
    for s in &streams {
        for small in [0, 1] {
            for cap in 0..=s.plain.len() + 2 {
                cases.push((s, small, cap));
            }
        }
    }
    let fails = par_check(&cases, |&(s, small, cap)| {
        check_b2b_decompress(&s.stream, cap, small).map(|d| {
            format!(
                "stream {:?} small={small} dest cap={cap} (plain {}): {d}",
                s.name,
                s.plain.len()
            )
        })
    });
    assert_no_mismatch("decompress_b2b_small_dest", cases.len(), &fails);
    // the exact boundary behaviour really is OUTBUFF_FULL below the size and OK at it (checked on C)
    let s = &streams[4];
    assert_eq!(
        b2b_decompress::<CRef>(&s.stream, s.plain.len() - 1, 0, 0).ret,
        BZ_OUTBUFF_FULL
    );
    assert_eq!(
        b2b_decompress::<CRef>(&s.stream, s.plain.len(), 0, 0).ret,
        BZ_OK
    );
}

#[test]
fn decompress_b2b_output_buffer_too_small_big_streams() {
    let mut rng = Rng::new(82);
    let mut cases = Vec::new();
    for s in &big_streams() {
        let n = s.plain.len();
        let mut caps = vec![0usize, 1, 2, 255, 256, 257, 4096, n / 2, n - 1, n, n + 1];
        for _ in 0..30 {
            caps.push(rng.below(n + 2));
        }
        for small in [0, 1] {
            for &c in &caps {
                cases.push((s.name.clone(), s.stream.clone(), small, c, n));
            }
        }
    }
    let fails = par_check(&cases, |(name, stream, small, cap, n)| {
        check_b2b_decompress(stream, *cap, *small)
            .map(|d| format!("stream {name} small={small} cap={cap} (plain {n}): {d}"))
    });
    assert_no_mismatch("decompress_b2b_small_dest_big", cases.len(), &fails);
}

#[test]
fn decompress_truncated_at_every_prefix_small_streams() {
    let streams: Vec<St> = vec![
        st("empty", Vec::new(), 9, 30),
        st("one", b"z".to_vec(), 1, 30),
        st("hello", b"hello, hello, hello world\n".to_vec(), 9, 30),
        st("run-300", vec![b'r'; 300], 3, 30),
        st("text-800", corpus::text(91, 800), 9, 30),
        st("random-300", corpus::random_bytes(92, 300), 9, 30),
    ];
    let mut cases = Vec::new();
    for s in &streams {
        for n in 0..=s.stream.len() {
            cases.push((s, n));
        }
    }
    let fails = par_check(&cases, |&(s, n)| {
        let pre = &s.stream[..n];
        for small in [0, 1] {
            // one-shot: UNEXPECTED_EOF (or MAGIC/OK at the very edges), whatever C says
            if let Some(d) = check_b2b_decompress(pre, s.plain.len() + 16, small) {
                return Some(format!(
                    "stream {:?} truncated to {n}/{} small={small} one-shot: {d}",
                    s.name,
                    s.stream.len()
                ));
            }
            for (ic, w) in [(usize::MAX, 4096usize), (1, 1), (5, 100), (3, 2)] {
                if let Some(d) = compare_decomp(pre, small, ic, w, OUT_CAP, false) {
                    return Some(format!(
                        "stream {:?} truncated to {n}/{} small={small} in={ic} out={w}: {d}",
                        s.name,
                        s.stream.len()
                    ));
                }
            }
        }
        // C-side expectations of the test itself
        let r = b2b_decompress::<CRef>(pre, s.plain.len() + 16, 0, 0);
        if n < s.stream.len() && r.ret == BZ_OK {
            return Some(format!("harness: C accepted {:?} truncated to {n}", s.name));
        }
        None
    });
    assert_no_mismatch("decompress_truncated", cases.len(), &fails);
}

#[test]
fn decompress_truncated_big_streams_strided() {
    let mut cases = Vec::new();
    for s in &big_streams() {
        let l = s.stream.len();
        let mut lens: Vec<usize> = (0..l.min(60)).collect();
        lens.extend((60..l).step_by((l / 150).max(1)));
        lens.push(l - 1);
        lens.push(l);
        for n in lens {
            cases.push((s.name.clone(), s.stream[..n].to_vec(), s.plain.len(), l));
        }
    }
    let fails = par_check(&cases, |(name, pre, plain, l)| {
        for small in [0, 1] {
            if let Some(d) = check_b2b_decompress(pre, plain + 16, small) {
                return Some(format!(
                    "stream {name} truncated to {}/{l} small={small} one-shot: {d}",
                    pre.len()
                ));
            }
            if let Some(d) = compare_decomp(pre, small, 4096, 1000, OUT_CAP, false) {
                return Some(format!(
                    "stream {name} truncated to {}/{l} small={small} streaming: {d}",
                    pre.len()
                ));
            }
        }
        None
    });
    assert_no_mismatch("decompress_truncated_big", cases.len(), &fails);
}

#[test]
fn decompress_truncation_codes_are_as_documented_in_c() {
    // guards the harness: truncation yields BZ_UNEXPECTED_EOF at the buff_to_buff level and BZ_OK while streaming
    let s = st("t", corpus::text(93, 400), 9, 30);
    let pre = &s.stream[..s.stream.len() - 3];
    assert_eq!(
        b2b_decompress::<CRef>(pre, 1000, 0, 0).ret,
        BZ_UNEXPECTED_EOF
    );
    let t = run_decomp::<CRef>(pre, 0, 0, 100, 100, OUT_CAP, false);
    assert_eq!(t.last_ret(), Some(BZ_OK));
    assert_eq!(
        b2b_decompress::<CRef>(&[], 1000, 0, 0).ret,
        BZ_UNEXPECTED_EOF
    );
}

#[test]
fn decompress_oracle_samples_every_window_pair_one_shot() {
    // the three shipped samples, decoded one-shot into exact-size buffers in both modes
    let samples: Vec<Sample> = corpus::oracle_bz2();
    let refs = corpus::oracle_files();
    for (z, r) in samples.iter().zip(&refs) {
        for small in [0, 1] {
            assert_eq!(
                check_b2b_decompress(&z.data, r.data.len(), small),
                None,
                "{}",
                z.name
            );
        }
    }
}
