//! Score a span of up to 16 RGB samples against the reference tile.
#[allow(clippy::too_many_arguments)]
#[inline(always)]
pub(super) fn score_tile_scalar(
    rgb: &[u8],
    refs: &[[i16; 3]],
    weights: &[u8],
    prev_res: &mut [i32],
    mut left_res: i32,
    is_first_tile: bool,
    has_up: bool,
) -> (u64, u64, u64, i32) {
    // At most 16 pixels of weight <= 8, with channel deltas <= 510.
    let mut tile_px_err = 0i32;
    let mut tile_wt = 0i32;
    let mut edge_err = 0i32;
    let pixels = rgb.chunks_exact(3).zip(refs).zip(weights).zip(prev_res);
    for (x, (((pixel, reference), &w), up)) in pixels.enumerate() {
        let [y, co, cg] = crate::analysis::color([pixel[0], pixel[1], pixel[2]]);
        let res = i32::from(reference[0]) - y;
        let co = i32::from(reference[1]) - co;
        let cg = i32::from(reference[2]) - cg;
        let weight = i32::from(w);
        tile_px_err += weight * (4 * res * res + co * co + cg * cg);
        tile_wt += weight;
        let dx = if is_first_tile && x == 0 {
            0
        } else {
            res - left_res
        };
        let dy = if has_up { res - *up } else { 0 };
        edge_err += weight * (dx * dx + dy * dy);
        *up = res;
        left_res = res;
    }
    (
        tile_px_err as u64,
        tile_wt as u64,
        edge_err as u64,
        left_res,
    )
}

#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
#[inline]
unsafe fn deinterleave_ref8(
    ptr: *const i16,
) -> (
    core::arch::wasm32::v128,
    core::arch::wasm32::v128,
    core::arch::wasm32::v128,
) {
    use core::arch::wasm32::*;
    unsafe {
        let s0 = v128_load(ptr.cast());
        let s1 = v128_load(ptr.add(8).cast());
        let s2 = v128_load(ptr.add(16).cast());
        let y05 = i16x8_shuffle::<0, 3, 6, 9, 12, 15, 0, 0>(s0, s1);
        let y = i16x8_shuffle::<0, 1, 2, 3, 4, 5, 10, 13>(y05, s2);
        let co04 = i16x8_shuffle::<1, 4, 7, 10, 13, 0, 0, 0>(s0, s1);
        let co = i16x8_shuffle::<0, 1, 2, 3, 4, 8, 11, 14>(co04, s2);
        let cg04 = i16x8_shuffle::<2, 5, 8, 11, 14, 0, 0, 0>(s0, s1);
        let cg = i16x8_shuffle::<0, 1, 2, 3, 4, 9, 12, 15>(cg04, s2);
        (y, co, cg)
    }
}

#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
#[inline]
pub(super) unsafe fn score_tile16_wasm(
    rgb: &[u8],
    refs: &[[i16; 3]],
    weights: &[u8],
    prev_res: &mut [i32],
    left_res: i32,
    is_first_tile: bool,
) -> (u64, u64, u64, i32) {
    use core::arch::wasm32::*;
    debug_assert!(
        rgb.len() == 48 && refs.len() == 16 && weights.len() == 16 && prev_res.len() == 16
    );

    unsafe {
        let rgb_ptr = rgb.as_ptr().cast::<v128>();
        let v0 = v128_load(rgb_ptr);
        let v1 = v128_load(rgb_ptr.add(1));
        let v2 = v128_load(rgb_ptr.add(2));

        let r010 = i8x16_shuffle::<0, 3, 6, 9, 12, 15, 18, 21, 24, 27, 30, 0, 0, 0, 0, 0>(v0, v1);
        let r_u8 = i8x16_shuffle::<0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 17, 20, 23, 26, 29>(r010, v2);
        let g010 = i8x16_shuffle::<1, 4, 7, 10, 13, 16, 19, 22, 25, 28, 31, 0, 0, 0, 0, 0>(v0, v1);
        let g_u8 = i8x16_shuffle::<0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 18, 21, 24, 27, 30>(g010, v2);
        let b09 = i8x16_shuffle::<2, 5, 8, 11, 14, 17, 20, 23, 26, 29, 0, 0, 0, 0, 0, 0>(v0, v1);
        let b_u8 = i8x16_shuffle::<0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 16, 19, 22, 25, 28, 31>(b09, v2);

        let w_u8 = v128_load(weights.as_ptr().cast::<v128>());
        let (ry_lo, rco_lo, rcg_lo) = deinterleave_ref8(refs.as_ptr().cast::<i16>());
        let (ry_hi, rco_hi, rcg_hi) = deinterleave_ref8(refs.as_ptr().add(8).cast::<i16>());

        let c77 = i32x4_splat(77);
        let c150 = i32x4_splat(150);
        let c29 = i32x4_splat(29);

        let mut acc_px = i32x4_splat(0);
        let mut acc_edge = i32x4_splat(0);
        let mut acc_wt = i32x4_splat(0);
        let mut left_vec = i32x4_splat(left_res);

        let r16 = [u16x8_extend_low_u8x16(r_u8), u16x8_extend_high_u8x16(r_u8)];
        let g16 = [u16x8_extend_low_u8x16(g_u8), u16x8_extend_high_u8x16(g_u8)];
        let b16 = [u16x8_extend_low_u8x16(b_u8), u16x8_extend_high_u8x16(b_u8)];
        let w16 = [u16x8_extend_low_u8x16(w_u8), u16x8_extend_high_u8x16(w_u8)];
        let ry16 = [ry_lo, ry_hi];
        let rco16 = [rco_lo, rco_hi];
        let rcg16 = [rcg_lo, rcg_hi];
        let prev_ptr = prev_res.as_mut_ptr().cast::<v128>();

        for half in 0..2 {
            let (r_h, g_h, b_h, w_h) = (r16[half], g16[half], b16[half], w16[half]);
            let (ry_h, rco_h, rcg_h) = (ry16[half], rco16[half], rcg16[half]);

            let parts = [
                (
                    i32x4_extend_low_i16x8(r_h),
                    i32x4_extend_low_i16x8(g_h),
                    i32x4_extend_low_i16x8(b_h),
                    i32x4_extend_low_i16x8(w_h),
                    i32x4_extend_low_i16x8(ry_h),
                    i32x4_extend_low_i16x8(rco_h),
                    i32x4_extend_low_i16x8(rcg_h),
                ),
                (
                    i32x4_extend_high_i16x8(r_h),
                    i32x4_extend_high_i16x8(g_h),
                    i32x4_extend_high_i16x8(b_h),
                    i32x4_extend_high_i16x8(w_h),
                    i32x4_extend_high_i16x8(ry_h),
                    i32x4_extend_high_i16x8(rco_h),
                    i32x4_extend_high_i16x8(rcg_h),
                ),
            ];

            for (sub, (r, g, b, w, ref_y, ref_co, ref_cg)) in parts.into_iter().enumerate() {
                let group = half * 2 + sub;
                let cy = i32x4_shr(
                    i32x4_add(
                        i32x4_add(i32x4_mul(r, c77), i32x4_mul(g, c150)),
                        i32x4_mul(b, c29),
                    ),
                    8,
                );
                let cco = i32x4_sub(r, b);
                let ccg = i32x4_sub(g, i32x4_shr(i32x4_add(r, b), 1));

                let dy = i32x4_sub(ref_y, cy);
                let dco = i32x4_sub(ref_co, cco);
                let dcg = i32x4_sub(ref_cg, ccg);

                let dist = i32x4_add(
                    i32x4_shl(i32x4_mul(dy, dy), 2),
                    i32x4_add(i32x4_mul(dco, dco), i32x4_mul(dcg, dcg)),
                );
                acc_px = i32x4_add(acc_px, i32x4_mul(w, dist));
                acc_wt = i32x4_add(acc_wt, w);

                let prev4 = v128_load(prev_ptr.add(group));
                let up_d = i32x4_sub(dy, prev4);
                let up_e = i32x4_mul(w, i32x4_mul(up_d, up_d));
                v128_store(prev_ptr.add(group), dy);

                let left_prev = i32x4_shuffle::<7, 0, 1, 2>(dy, left_vec);
                let left_d = i32x4_sub(dy, left_prev);
                let lw = if is_first_tile && group == 0 {
                    i32x4_replace_lane::<0>(w, 0)
                } else {
                    w
                };
                let left_e = i32x4_mul(lw, i32x4_mul(left_d, left_d));
                acc_edge = i32x4_add(acc_edge, i32x4_add(up_e, left_e));
                left_vec = dy;
            }
        }

        #[inline(always)]
        fn sum4(v: v128) -> u64 {
            u64::from(u32x4_extract_lane::<0>(v))
                + u64::from(u32x4_extract_lane::<1>(v))
                + u64::from(u32x4_extract_lane::<2>(v))
                + u64::from(u32x4_extract_lane::<3>(v))
        }

        (
            sum4(acc_px),
            sum4(acc_wt),
            sum4(acc_edge),
            i32x4_extract_lane::<3>(left_vec),
        )
    }
}
