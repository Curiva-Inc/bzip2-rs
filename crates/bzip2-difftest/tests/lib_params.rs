//! Test 5: parameter validation of Init and of the buffer-to-buffer functions, and output buffers that are too small.
//!
//! Not representable through the safe slice-based Rust API (so not compared): `End` called twice, calls on an
//! uninitialised stream, a compress stream used as a decompress stream, NULL buffers / NULL destLen. Those states cannot
//! be constructed with `bzip2::Compress`/`Decompress` (End is `Drop`, construction is `Init`).

use bzip2_difftest::corpus;
use bzip2_difftest::*;

const BSS: [i32; 8] = [0, 1, 5, 9, 10, -1, i32::MAX, i32::MIN];
const WFS: [i32; 8] = [-1, 0, 30, 250, 251, 1000, i32::MAX, i32::MIN];

fn init_result_c(bs: i32, v: i32, wf: i32) -> i32 {
    CRef::comp_new(bs, v, wf).map(|_| 0).unwrap_or_else(|e| e)
}
fn init_result_s(bs: i32, v: i32, wf: i32) -> i32 {
    Sut::comp_new(bs, v, wf).map(|_| 0).unwrap_or_else(|e| e)
}

#[test]
fn param_compress_init_grid() {
    // verbosity -1,0,4,5 (and beyond): Init itself prints nothing, so these are safe to run in-process
    for bs in BSS {
        for v in [-1, 0, 4, 5, 100, i32::MIN] {
            for wf in WFS {
                let r = init_result_c(bs, v, wf);
                let s = init_result_s(bs, v, wf);
                assert_eq!(
                    r,
                    s,
                    "CompressInit bs={bs} verbosity={v} wf={wf}: C {r} ({}) vs Rust {s} ({})",
                    code_name(r),
                    code_name(s)
                );
            }
        }
    }
    // and the codes C gives, so the grid is known to contain both outcomes
    assert_eq!(init_result_c(0, 0, 30), BZ_PARAM_ERROR);
    assert_eq!(init_result_c(1, 0, 0), BZ_OK);
    assert_eq!(init_result_c(9, 0, 250), BZ_OK);
    assert_eq!(init_result_c(10, 0, 30), BZ_PARAM_ERROR);
    assert_eq!(init_result_c(5, 0, 251), BZ_PARAM_ERROR);
    assert_eq!(init_result_c(5, 0, -1), BZ_PARAM_ERROR);
}

#[test]
fn param_decompress_init_grid() {
    for v in [-1, 0, 1, 4, 5, 100, i32::MIN, i32::MAX] {
        for small in [0, 1, 2, -1, 100, i32::MIN, i32::MAX] {
            let r = CRef::decomp_new(v, small).map(|_| 0).unwrap_or_else(|e| e);
            let s = Sut::decomp_new(v, small).map(|_| 0).unwrap_or_else(|e| e);
            assert_eq!(
                r, s,
                "DecompressInit verbosity={v} small={small}: C {r} vs Rust {s}"
            );
        }
    }
    assert_eq!(CRef::decomp_new(0, 2).err(), Some(BZ_PARAM_ERROR));
    assert_eq!(CRef::decomp_new(5, 0).err(), Some(BZ_PARAM_ERROR));
    assert!(CRef::decomp_new(4, 1).is_ok());
}

#[test]
fn param_b2b_compress_grid() {
    let data = b"parameter validation input, parameter validation input\n".to_vec();
    let mut n = 0;
    for bs in BSS {
        // verbosity: only -1/5/0 here; 1..=4 would print diagnostics (covered by lib_verbosity)
        for v in [-1, 0, 5, i32::MIN] {
            for wf in WFS {
                for cap in [0usize, 1, 20, 4096] {
                    let r = b2b_compress::<CRef>(&data, cap, bs, v, wf);
                    let s = b2b_compress::<Sut>(&data, cap, bs, v, wf);
                    assert_eq!(
                        r.diff(&s),
                        None,
                        "b2b_compress bs={bs} v={v} wf={wf} cap={cap}"
                    );
                    n += 1;
                }
            }
        }
    }
    assert_eq!(n, 8 * 4 * 8 * 4);
    // statuses C gives
    assert_eq!(
        b2b_compress::<CRef>(&data, 4096, 0, 0, 30).ret,
        BZ_PARAM_ERROR
    );
    assert_eq!(
        b2b_compress::<CRef>(&data, 4096, 5, 5, 30).ret,
        BZ_PARAM_ERROR
    );
    assert_eq!(b2b_compress::<CRef>(&data, 4096, 5, 0, 30).ret, BZ_OK);
    assert_eq!(
        b2b_compress::<CRef>(&data, 10, 5, 0, 30).ret,
        BZ_OUTBUFF_FULL
    );
}

#[test]
fn param_b2b_decompress_grid() {
    let plain = corpus::text(1, 600);
    let st = c_compress(&plain, 5, 30);
    let garbage = vec![0x42u8, 0x5a, 0x68, 0x39, 1, 2, 3];
    for src in [&st[..], &garbage[..], &[][..]] {
        for small in [0, 1, 2, -1, 100, i32::MIN, i32::MAX] {
            for v in [-1, 0, 5, i32::MIN, i32::MAX] {
                for cap in [0usize, 1, 599, 600, 4096] {
                    let r = b2b_decompress::<CRef>(src, cap, small, v);
                    let s = b2b_decompress::<Sut>(src, cap, small, v);
                    assert_eq!(
                        r.diff(&s),
                        None,
                        "b2b_decompress src.len={} small={small} v={v} cap={cap}",
                        src.len()
                    );
                }
            }
        }
    }
}

#[test]
fn param_b2b_compress_dest_too_small_every_size() {
    let cases: Vec<(&str, Vec<u8>)> = vec![
        ("empty", Vec::new()),
        ("one", b"q".to_vec()),
        ("hello", b"hello, hello, hello world\n".to_vec()),
        ("random-200", corpus::random_bytes(2, 200)),
        ("text-3000", corpus::text(3, 3000)),
    ];
    let mut jobs = Vec::new();
    for (name, d) in &cases {
        let full = c_compress(d, 9, 30).len();
        for bs in [1, 9] {
            for cap in 0..=full + 3 {
                jobs.push((*name, d, bs, cap, full));
            }
        }
    }
    let fails = par_check(&jobs, |&(name, d, bs, cap, full)| {
        let r = b2b_compress::<CRef>(d, cap, bs, 0, 30);
        let s = b2b_compress::<Sut>(d, cap, bs, 0, 30);
        r.diff(&s)
            .map(|m| format!("input {name} bs={bs} dest cap={cap} (full output {full}): {m}"))
    });
    assert_no_mismatch("b2b_compress_small_dest", jobs.len(), &fails);
    // the boundary is exactly the output size, in C
    let d = &cases[4].1;
    let full = c_compress(d, 9, 30).len();
    assert_eq!(
        b2b_compress::<CRef>(d, full - 1, 9, 0, 30).ret,
        BZ_OUTBUFF_FULL
    );
    assert_eq!(b2b_compress::<CRef>(d, full, 9, 0, 30).ret, BZ_OK);
}

#[test]
fn param_b2b_compress_dest_too_small_big_inputs() {
    let mut rng = Rng::new(7);
    let mut jobs = Vec::new();
    for s in corpus::matrix_subset()
        .into_iter()
        .filter(|s| s.data.len() > 4000)
    {
        let full = c_compress(&s.data, 3, 30).len();
        let mut caps = vec![0usize, 1, 13, 14, 15, 100, full - 1, full, full + 1];
        for _ in 0..25 {
            caps.push(rng.below(full + 2));
        }
        for cap in caps {
            jobs.push((s.name.clone(), s.data.clone(), cap, full));
        }
    }
    let fails = par_check(&jobs, |(name, d, cap, full)| {
        let r = b2b_compress::<CRef>(d, *cap, 3, 0, 30);
        let s = b2b_compress::<Sut>(d, *cap, 3, 0, 30);
        r.diff(&s)
            .map(|m| format!("input {name} bs=3 cap={cap} (full {full}): {m}"))
    });
    assert_no_mismatch("b2b_compress_small_dest_big", jobs.len(), &fails);
}

#[test]
fn param_zero_lengths() {
    // empty source with every destination size, both directions; empty dest with non-empty source
    for cap in 0..60 {
        let r = b2b_compress::<CRef>(&[], cap, 9, 0, 30);
        let s = b2b_compress::<Sut>(&[], cap, 9, 0, 30);
        assert_eq!(r.diff(&s), None, "empty source cap={cap}");
        let r = b2b_decompress::<CRef>(&[], cap, 0, 0);
        let s = b2b_decompress::<Sut>(&[], cap, 0, 0);
        assert_eq!(r.diff(&s), None, "empty stream cap={cap}");
        if cap > 0 {
            assert_eq!(r.ret, BZ_UNEXPECTED_EOF);
        }
    }
    let empty_stream = c_compress(&[], 9, 30);
    for cap in 0..3 {
        for small in [0, 1] {
            assert_eq!(check_b2b_decompress(&empty_stream, cap, small), None);
        }
    }
    assert_eq!(b2b_decompress::<CRef>(&empty_stream, 0, 0, 0).ret, BZ_OK);
    // streaming: zero-sized windows on both sides, empty stream and empty input
    for small in [0, 1] {
        let mut d = DecompDriver::<CRef>::new(&empty_stream, 0, small, 1 << 20);
        let mut e = DecompDriver::<Sut>::new(&empty_stream, 0, small, 1 << 20);
        for (take, win) in [
            (0usize, 0usize),
            (usize::MAX, 0),
            (1, 0),
            (0, 5),
            (3, 0),
            (usize::MAX, 10),
        ] {
            let a = d.call(take, win);
            let b = e.call(take, win);
            assert_eq!(a, b, "empty stream take={take} win={win} small={small}");
        }
        assert_eq!(d.finish().diff(&e.finish()), None);
    }
}
