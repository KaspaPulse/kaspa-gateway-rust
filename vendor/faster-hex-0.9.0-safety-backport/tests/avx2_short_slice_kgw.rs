// RUSTSEC-2026-0306 backport regression from upstream 0.10.1 intent.
#[test]
fn unchecked_decode_short_source_never_overreads() {
    for &(src_len, dst_len) in &[(0,32),(1,32),(31,32),(32,32),(63,32),(64,33),(96,64),(127,64),(128,65)] {
        let src = vec![b'a'; src_len];
        let mut dst = vec![0x5a;dst_len];
        let mut expected = dst.clone();
        expected[..(src_len / 2).min(dst_len)].fill(0xaa);
        faster_hex::hex_decode_unchecked(&src,&mut dst);
        assert_eq!(dst,expected,"src={src_len} dst={dst_len}");
    }
}
