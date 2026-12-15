//! Deterministic generation of damaged bzip2 streams for the error-path tests.

use crate::{c_compress, corpus, Rng};

#[derive(Clone, Debug)]
pub struct Mutant {
    /// mutation kind and parameters, e.g. `bitflip@17.3`
    pub kind: String,
    pub data: Vec<u8>,
    /// index of the base stream (into the slice given to [`generate`]); `usize::MAX` for pure garbage
    pub base: usize,
}

/// Small valid streams (from the C compressor) to damage. Includes a multi-block stream (block size 1, three blocks of
/// a very compressible input) and streams with RLE runs, random data, tiny inputs.
#[allow(clippy::vec_init_then_push)]
pub fn base_streams() -> Vec<Vec<u8>> {
    let mut v = Vec::new();
    v.push(c_compress(b"", 9, 30));
    v.push(c_compress(b"x", 1, 30));
    v.push(c_compress(b"hello, hello, hello world\n", 9, 30));
    v.push(c_compress(&vec![b'a'; 1000], 5, 30));
    v.push(c_compress(&corpus::random_bytes(31, 150), 3, 30));
    v.push(c_compress(&corpus::text(32, 1200), 9, 0));
    v.push(c_compress(&corpus::periodic(7, 900), 2, 1));
    v.push(c_compress(&corpus::zero_runs(33, 900), 9, 250));
    for f in ["words1", "words2"] {
        let d = corpus::oracle_files()
            .into_iter()
            .find(|s| s.name == f)
            .unwrap()
            .data;
        v.push(c_compress(&d, 4, 30));
    }
    // multi-block: 250k of a period-7 pattern at block size 1 gives three tiny blocks
    v.push(c_compress(&corpus::periodic(7, 250_000), 1, 30));
    v
}

/// Index of the multi-block base stream in [`base_streams`] (mutated randomly only, not exhaustively).
pub const MULTI_BLOCK_BASE: usize = 10;

struct Out(Vec<Mutant>);
impl Out {
    fn push_m(&mut self, kind: String, data: Vec<u8>, base: usize) {
        self.0.push(Mutant { kind, data, base });
    }
}

pub fn generate(bases: &[Vec<u8>], total: usize, seed: u64) -> Vec<Mutant> {
    let mut rng = Rng::new(seed);
    let mut out = Out(Vec::new());

    // 1. exhaustive: every single bit flip and every truncation of every (small) base stream
    for (bi, b) in bases.iter().enumerate() {
        if bi == MULTI_BLOCK_BASE {
            continue;
        }
        for i in 0..b.len() {
            for bit in 0..8 {
                let mut d = b.clone();
                d[i] ^= 1 << bit;
                out.push_m(format!("bitflip@{i}.{bit}"), d, bi);
            }
        }
        for n in 0..b.len() {
            out.push_m(format!("truncate@{n}"), b[..n].to_vec(), bi);
        }
    }
    // truncations of the multi-block stream at a sample of lengths (every length of the first 80 bytes + stride)
    {
        let b = &bases[MULTI_BLOCK_BASE.min(bases.len() - 1)];
        for n in (0..b.len()).filter(|n| *n < 60 || n % 3 == 0) {
            out.push_m(format!("truncate@{n}"), b[..n].to_vec(), MULTI_BLOCK_BASE);
        }
    }

    // 2. targeted header / magic damage
    for (bi, b) in bases.iter().enumerate() {
        for pos in 0..4.min(b.len()) {
            for &val in &[
                0u8, 1, b'0', b'1', b'8', b'9', b':', b'A', b'B', b'Z', b'h', 0x7F, 0xFF,
            ] {
                if b[pos] != val {
                    let mut d = b.clone();
                    d[pos] = val;
                    out.push_m(format!("header[{pos}]={val:#04x}"), d, bi);
                }
            }
        }
        // block magic 0x314159265359 (bytes 4..10) and end magic (bit-shifted, hit by random flips below)
        for pos in 4..10.min(b.len()) {
            for bit in 0..8 {
                let mut d = b.clone();
                d[pos] ^= 1 << bit;
                out.push_m(format!("block-magic[{pos}].{bit}"), d, bi);
            }
        }
        // stored block CRC (bytes 10..14) and the trailing combined CRC area (last 5 bytes)
        for pos in (10..14.min(b.len())).chain(b.len().saturating_sub(5)..b.len()) {
            for val in [0u8, 0xFF, 0x55] {
                let mut d = b.clone();
                d[pos] = val;
                out.push_m(format!("crc-byte[{pos}]={val:#04x}"), d, bi);
            }
        }
        // bad block size digit
        for &dg in b"0:/aA" {
            let mut d = b.clone();
            if d.len() > 3 {
                d[3] = dg;
            }
            out.push_m(format!("blocksize-digit={}", dg as char), d, bi);
        }
        for &dg in b"123456789" {
            let mut d = b.clone();
            if d.len() > 3 {
                d[3] = dg;
            }
            out.push_m(format!("blocksize-digit={}", dg as char), d, bi);
        }
    }

    // 3. random mutations until `total`
    let mut i = 0usize;
    while out.0.len() < total {
        i += 1;
        let bi = if i.is_multiple_of(7) {
            MULTI_BLOCK_BASE.min(bases.len() - 1)
        } else {
            rng.below(bases.len())
        };
        let b = &bases[bi];
        let mut d = b.clone();
        let kind = match rng.below(10) {
            0 | 1 => {
                let p = rng.below(d.len());
                let v = rng.byte();
                d[p] = v;
                format!("replace@{p}={v:#04x}")
            }
            2 => {
                let p = rng.below(d.len() + 1);
                let v = rng.byte();
                d.insert(p, v);
                format!("insert@{p}={v:#04x}")
            }
            3 => {
                let p = rng.below(d.len());
                d.remove(p);
                format!("delete@{p}")
            }
            4 => {
                let p = rng.below(d.len());
                let q = rng.below(d.len());
                d.swap(p, q);
                format!("swap@{p},{q}")
            }
            5 => {
                // several bit flips
                let k = 2 + rng.below(4);
                for _ in 0..k {
                    let p = rng.below(d.len());
                    d[p] ^= 1 << rng.below(8);
                }
                format!("multiflip-{k}")
            }
            6 => {
                let p = rng.below(d.len());
                let l = 1 + rng.below(8);
                for x in d.iter_mut().skip(p).take(l) {
                    *x = rng.byte();
                }
                format!("scramble@{p}+{l}")
            }
            7 => {
                // garbage: random bytes only
                let n = rng.below(300);
                d = rng.bytes(n);
                "garbage".to_string()
            }
            8 => {
                // random bytes behind a valid header
                let n = rng.below(300);
                let dg = b'1' + rng.below(9) as u8;
                d = b"BZh".to_vec();
                d.push(dg);
                d.extend(rng.bytes(n));
                "garbage-with-header".to_string()
            }
            _ => {
                // valid header + block magic + random remainder: reaches the block-header paths
                let n = rng.below(200);
                let dg = b'1' + rng.below(9) as u8;
                d = b"BZh".to_vec();
                d.push(dg);
                d.extend_from_slice(&[0x31, 0x41, 0x59, 0x26, 0x53, 0x59]);
                d.extend(rng.bytes(n));
                "garbage-with-block-magic".to_string()
            }
        };
        let kind_base = if kind.starts_with("garbage") {
            usize::MAX
        } else {
            bi
        };
        out.push_m(kind, d, kind_base);
    }
    out.0
}
