//! Lead's smoke test: the samples compress to the C's bytes and decompress back.
use std::fs;

#[test]
fn samples_match_c() {
    let dir = bzip2_oracle::source_dir();
    for (i, bs) in [(1, 1), (2, 2), (3, 3)] {
        let src = fs::read(dir.join(format!("sample{i}.ref"))).unwrap();
        let cap = src.len() * 2 + 1000;
        let (r, c) = bzip2_oracle::buff_to_buff_compress(&src, cap, bs, 0, 0);
        assert_eq!(r, 0);
        let mut dest = vec![0u8; cap];
        let mut dl = cap as u32;
        let r = bzip2::buff_to_buff_compress(&mut dest, &mut dl, &src, bs, 0, 0);
        assert_eq!(r, 0);
        assert_eq!(&dest[..dl as usize], &c[..], "sample{i} level {bs}");
        let up = fs::read(dir.join(format!("sample{i}.bz2"))).unwrap();
        assert_eq!(up, c);
        for small in 0..2 {
            let mut out = vec![0u8; src.len() + 10];
            let mut ol = out.len() as u32;
            let r = bzip2::buff_to_buff_decompress(&mut out, &mut ol, &up, small, 0);
            assert_eq!(r, 0);
            assert_eq!(&out[..ol as usize], &src[..]);
        }
    }
}
