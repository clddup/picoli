//! Shared 4:1:1 squared distance, with the palette index breaking ties.
pub(super) fn pack([y, co, cg]: [i32; 3]) -> [i16; 4] {
    [(2 * y) as i16, co as i16, cg as i16, 0]
}

#[inline]
pub(super) fn closest(value: [i32; 3], cands: &[[i16; 4]], idxs: &[u8]) -> (u8, u64) {
    assert_eq!(cands.len(), idxs.len());
    let mut best_key = u32::MAX;
    let mut j = 0usize;

    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    if cands.len() >= 4 {
        use core::arch::wasm32::*;
        unsafe {
            let vy2 = (value[0] * 2) as i16;
            let vco = value[1] as i16;
            let vcg = value[2] as i16;
            let q = i16x8(vy2, vco, vcg, 0, vy2, vco, vcg, 0);
            let mut best4 = i32x4_splat(i32::MAX);
            let chunks = cands.len() / 4;
            let cand_ptr = cands.as_ptr().cast::<v128>();
            while j < chunks {
                let c01 = v128_load(cand_ptr.add(j * 2));
                let c23 = v128_load(cand_ptr.add(j * 2 + 1));
                let d01 = i16x8_sub(c01, q);
                let d23 = i16x8_sub(c23, q);
                let sq01 = i32x4_dot_i16x8(d01, d01);
                let sq23 = i32x4_dot_i16x8(d23, d23);
                let dist01 = i32x4_add(sq01, i32x4_shuffle::<1, 0, 3, 2>(sq01, sq01));
                let dist23 = i32x4_add(sq23, i32x4_shuffle::<1, 0, 3, 2>(sq23, sq23));
                let dists = i32x4_shuffle::<0, 2, 4, 6>(dist01, dist23);
                let idx4 = u32x4_extend_low_u16x8(u16x8_extend_low_u8x16(v128_load32_zero(
                    idxs.as_ptr().add(j * 4).cast(),
                )));
                let keys = v128_or(i32x4_shl(dists, 8), idx4);
                best4 = i32x4_min(best4, keys);
                j += 1;
            }
            let m2 = i32x4_min(best4, i32x4_shuffle::<2, 3, 0, 1>(best4, best4));
            let m1 = i32x4_min(m2, i32x4_shuffle::<1, 0, 3, 2>(m2, m2));
            best_key = i32x4_extract_lane::<0>(m1) as u32;
            j *= 4;
        }
    }

    let (vy2, vco, vcg) = (2 * value[0], value[1], value[2]);
    while j < cands.len() {
        let [cy2, cco, ccg, _] = cands[j];
        let dy = vy2 - i32::from(cy2);
        let dco = vco - i32::from(cco);
        let dcg = vcg - i32::from(ccg);
        let dist = (dy * dy + dco * dco + dcg * dcg) as u32;
        let packed = (dist << 8) | u32::from(idxs[j]);
        best_key = best_key.min(packed);
        j += 1;
    }
    ((best_key & 0xff) as u8, u64::from(best_key >> 8))
}
