//! Deterministic input corpus for the differential tests. Every generator is a pure function of its parameters and a
//! fixed seed (xorshift64*), so a failure names an input that can be rebuilt exactly.

use crate::Rng;
use std::path::PathBuf;

#[derive(Clone, Debug)]
pub struct Sample {
    pub name: String,
    pub data: Vec<u8>,
}

fn s(name: impl Into<String>, data: Vec<u8>) -> Sample {
    Sample {
        name: name.into(),
        data,
    }
}

const WORDS: &[&str] = &[
    "the", "of", "and", "a", "to", "in", "is", "you", "that", "it", "he", "was", "for", "on", "are", "as", "with",
    "his", "they", "I", "at", "be", "this", "have", "from", "or", "one", "had", "by", "word", "but", "not", "what",
    "all", "were", "we", "when", "your", "can", "said", "there", "use", "an", "each", "which", "she", "do", "how",
    "their", "if", "will", "up", "other", "about", "out", "many", "then", "them", "these", "so", "some", "her",
    "would", "make", "like", "him", "into", "time", "has", "look", "two", "more", "write", "go", "see", "number",
    "no", "way", "could", "people", "my", "than", "first", "water", "been", "call", "who", "oil", "its", "now",
    "find", "long", "down", "day", "did", "get", "come", "made", "may", "part", "clinical", "trial", "patient",
    "compression", "block", "entropy", "Huffman", "transform",
];

/// English-like text of exactly `n` bytes.
pub fn text(seed: u64, n: usize) -> Vec<u8> {
    let mut rng = Rng::new(seed);
    let mut v = Vec::with_capacity(n + 16);
    let mut sentence_start = true;
    while v.len() < n {
        let w = rng.pick(WORDS).as_bytes();
        if sentence_start {
            v.push(w[0].to_ascii_uppercase());
            v.extend_from_slice(&w[1..]);
            sentence_start = false;
        } else {
            v.extend_from_slice(w);
        }
        match rng.below(14) {
            0 => {
                v.extend_from_slice(b". ");
                sentence_start = true;
            }
            1 => v.extend_from_slice(b", "),
            2 => {
                v.extend_from_slice(b".\n");
                sentence_start = true;
            }
            _ => v.push(b' '),
        }
    }
    v.truncate(n);
    v
}

pub fn random_bytes(seed: u64, n: usize) -> Vec<u8> {
    Rng::new(seed).bytes(n)
}

/// Random bytes with no two equal neighbours (no RLE1 runs), so the block fill is exactly `n`.
pub fn no_runs(seed: u64, n: usize) -> Vec<u8> {
    let mut rng = Rng::new(seed);
    let mut v = Vec::with_capacity(n);
    let mut prev = 0u8;
    for i in 0..n {
        let mut b = rng.byte();
        if i > 0 && b == prev {
            b = b.wrapping_add(1);
        }
        v.push(b);
        prev = b;
    }
    v
}

/// Repetition of a `period`-byte pattern (distinct bytes), `n` bytes long.
pub fn periodic(period: usize, n: usize) -> Vec<u8> {
    (0..n)
        .map(|i| b'a'.wrapping_add(((i % period) * 7 % 26) as u8))
        .collect()
}

/// A random `period`-byte pattern repeated up to `n` bytes (many distinct byte values, deep suffix ties).
pub fn repeated_random(seed: u64, period: usize, n: usize) -> Vec<u8> {
    let pat = Rng::new(seed).bytes(period);
    (0..n).map(|i| pat[i % period]).collect()
}

pub fn sorted_bytes(seed: u64, n: usize) -> Vec<u8> {
    let mut v = random_bytes(seed, n);
    v.sort_unstable();
    v
}

/// Binary data with long zero runs between random bursts.
pub fn zero_runs(seed: u64, n: usize) -> Vec<u8> {
    let mut rng = Rng::new(seed);
    let mut v = Vec::with_capacity(n + 600);
    while v.len() < n {
        let z = rng.below(600);
        v.extend(std::iter::repeat(0u8).take(z));
        let b = rng.below(40);
        for _ in 0..b {
            v.push(rng.byte());
        }
    }
    v.truncate(n);
    v
}

/// Empty, 1 byte, every single-byte value, all-same-byte runs of every length 1..=300 (and the interesting lengths with
/// other byte values), and the RLE1 edge cases.
pub fn edge_cases() -> Vec<Sample> {
    let mut v = vec![s("empty", Vec::new())];
    v.push(s("one-byte-0x00", vec![0]));
    for b in 0..=255u8 {
        v.push(s(format!("single-byte-{b:#04x}"), vec![b]));
    }
    for n in 1..=300usize {
        v.push(s(format!("run-a-x{n}"), vec![b'a'; n]));
    }
    for &base in &[4usize, 5, 255, 256, 259, 260] {
        for n in [base - 1, base, base + 1] {
            for &b in &[0x00u8, 0xFF] {
                v.push(s(format!("run-{b:#04x}-x{n}"), vec![b; n]));
            }
        }
    }
    // longer runs around the 255+4 split points of RLE1
    for n in [510, 511, 512, 514, 515, 516, 1000, 1019, 1020, 1021, 4096, 65536, 100000] {
        v.push(s(format!("run-z-x{n}"), vec![b'z'; n]));
    }
    v
}

/// RLE1 edge cases: for every run length r in 4..=255, `x*r, y, z*r, q`; plus the same repeated back to back.
pub fn rle1_edges() -> Vec<Sample> {
    let mut v = Vec::new();
    let mut all = Vec::new();
    for r in 4..=255usize {
        let mut d = vec![b'x'; r];
        d.push(b'y');
        d.extend(std::iter::repeat(b'z').take(r));
        d.push(b'q');
        all.extend_from_slice(&d);
        v.push(s(format!("rle1-{r}"), d));
    }
    // runs of 4 and 5 interleaved with others
    v.push(s("rle1-all-concat", all));
    let mut d = Vec::new();
    for r in [4usize, 5, 6, 255, 256, 257, 258, 259, 260, 261, 3, 2, 1, 8, 9] {
        d.extend(std::iter::repeat(0x55u8).take(r));
        d.push(0xAA);
    }
    v.push(s("rle1-mixed", d));
    v
}

/// Plain mid-size inputs of every character.
pub fn standard() -> Vec<Sample> {
    let mut v = Vec::new();
    for (i, n) in [1usize, 2, 3, 10, 100, 1000, 5000, 20000, 70000].iter().enumerate() {
        v.push(s(format!("random-{n}"), random_bytes(100 + i as u64, *n)));
        v.push(s(format!("text-{n}"), text(200 + i as u64, *n)));
    }
    for p in [1usize, 2, 3, 4, 5, 7, 11, 16, 31, 100, 255, 256, 1000] {
        v.push(s(format!("periodic-{p}-30000"), periodic(p, 30000)));
    }
    for p in [2usize, 3, 7, 50, 1000] {
        v.push(s(format!("repeat-random-{p}-40000"), repeated_random(300 + p as u64, p, 40000)));
    }
    v.push(s("sorted-50000", sorted_bytes(400, 50000)));
    v.push(s("sorted-1000", sorted_bytes(401, 1000)));
    v.push(s("zero-runs-60000", zero_runs(500, 60000)));
    v.push(s("zeros-100000", vec![0u8; 100000]));
    v.push(s("ff-5000", vec![0xFFu8; 5000]));
    let all256: Vec<u8> = (0..=255u8).collect();
    v.push(s("all-256-values", all256.clone()));
    let mut asc = Vec::new();
    for _ in 0..300 {
        asc.extend_from_slice(&all256);
    }
    v.push(s("ascending-cycle-76800", asc));
    v
}

/// Sizes around the real block capacity `nblockMAX = 100000*bs - 19`, for the compressor block size `bs`.
pub fn block_boundary(bs: usize) -> Vec<Sample> {
    let cap = 100000 * bs - 19;
    let mut v = Vec::new();
    for d in -3i64..=3 {
        let n = (cap as i64 + d) as usize;
        v.push(s(format!("boundary-bs{bs}-{n}({d:+})"), no_runs(900 + bs as u64, n)));
    }
    v
}

/// The oracle's own sample files and word lists.
pub fn oracle_files() -> Vec<Sample> {
    let dir: PathBuf = bzip2_oracle::source_dir();
    let mut v = Vec::new();
    for f in ["sample1.ref", "sample2.ref", "sample3.ref", "words0", "words1", "words2", "words3"] {
        let p = dir.join(f);
        let data = std::fs::read(&p).unwrap_or_else(|e| panic!("reading {}: {e}", p.display()));
        v.push(s(f, data));
    }
    v
}

/// The `.bz2` samples shipped with the oracle (valid streams for the decompress tests).
pub fn oracle_bz2() -> Vec<Sample> {
    let dir: PathBuf = bzip2_oracle::source_dir();
    ["sample1.bz2", "sample2.bz2", "sample3.bz2"]
        .iter()
        .map(|f| {
            let p = dir.join(f);
            s(*f, std::fs::read(&p).unwrap_or_else(|e| panic!("reading {}: {e}", p.display())))
        })
        .collect()
}

/// A few MB-size inputs.
pub fn large() -> Vec<Sample> {
    let mut mixed = text(700, 1_500_000);
    mixed.extend(random_bytes(701, 400_000));
    mixed.extend(vec![b'm'; 300_000]);
    mixed.extend(text(702, 800_000));
    vec![
        s("large-text-3MB", text(710, 3_000_000)),
        s("large-random-2MB", random_bytes(711, 2_000_000)),
        s("large-zeros-4MB", vec![0u8; 4_000_000]),
        s("large-mixed-3MB", mixed),
        s("large-periodic-3-2MB", periodic(3, 2_000_000)),
    ]
}

/// Inputs that exhaust mainSort's work budget (so blocksort falls back to fallbackSort) when compressed with a low
/// work factor, plus small blocks that use fallbackSort directly (< 10000 bytes).
pub fn fallback_triggers() -> Vec<Sample> {
    let mut v = Vec::new();
    v.push(s("fallback-small-periodic2-5000", periodic(2, 5000)));
    v.push(s("fallback-small-text-9000", text(800, 9000)));
    v.push(s("fallback-small-zeros-9999", vec![0u8; 9999]));
    for p in [2usize, 3, 7, 40] {
        v.push(s(format!("fallback-periodic-{p}-60000"), periodic(p, 60000)));
    }
    v.push(s("fallback-repeat-random-50-80000", repeated_random(810, 50, 80000)));
    v.push(s("fallback-repeat-random-1000-120000", repeated_random(811, 1000, 120000)));
    let chunk = text(812, 700);
    let mut rep = Vec::new();
    for _ in 0..150 {
        rep.extend_from_slice(&chunk);
    }
    v.push(s("fallback-text-chunk-x150", rep));
    v.push(s("fallback-zeros-with-sparks-100000", {
        let mut d = vec![0u8; 100000];
        let mut rng = Rng::new(813);
        for _ in 0..20 {
            let i = rng.below(d.len());
            d[i] = 1 + rng.byte() % 3;
        }
        d
    }));
    v
}

/// Work factors that put the budget at 0 or very low (`budget = nblock * ((wf-1)/3)`), per the task: 1..=10.
pub const LOW_WORK_FACTORS: [i32; 10] = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10];

/// The subset used for the big (blockSize x workFactor) matrix: small enough to run 99 combinations, varied enough to
/// reach every blocksort path.
pub fn matrix_subset() -> Vec<Sample> {
    let o = oracle_files();
    let pick = |n: &str| o.iter().find(|x| x.name == n).unwrap().clone();
    let mut v = vec![
        s("empty", Vec::new()),
        s("one-byte", vec![b'q']),
        s("run-255", vec![b'a'; 255]),
        s("run-256", vec![b'a'; 256]),
        s("run-259", vec![b'a'; 259]),
        s("run-260", vec![b'a'; 260]),
        s("text-20000", text(1, 20000)),
        s("random-5000", random_bytes(2, 5000)),
        s("periodic-3-30000", periodic(3, 30000)),
        s("zero-runs-50000", zero_runs(3, 50000)),
        s("sorted-20000", sorted_bytes(4, 20000)),
        s("repeat-random-50-60000", repeated_random(5, 50, 60000)),
        s("text-250000", text(6, 250000)),
        pick("sample3.ref"),
        pick("sample1.ref"),
        pick("words3"),
    ];
    v.push(rle1_edges().into_iter().find(|x| x.name == "rle1-all-concat").unwrap());
    v
}

/// A set of small, fast inputs for tests that multiply by many API call patterns.
pub fn small_set() -> Vec<Sample> {
    let o = oracle_files();
    let words3 = o.iter().find(|x| x.name == "words3").unwrap().clone();
    vec![
        s("empty", Vec::new()),
        s("one-byte", vec![b'x']),
        s("two-bytes", b"ab".to_vec()),
        s("run-300", vec![b'r'; 300]),
        s("hello", b"hello, hello, hello world\n".to_vec()),
        s("text-1500", text(21, 1500)),
        s("random-700", random_bytes(22, 700)),
        s("periodic-3-2000", periodic(3, 2000)),
        words3,
    ]
}
