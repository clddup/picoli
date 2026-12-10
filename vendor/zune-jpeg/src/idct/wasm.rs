//! Bit-exact WebAssembly SIMD128 integer IDCT matching `scalar::idct_int`.
#![cfg(all(target_arch = "wasm32", target_feature = "simd128"))]

use core::arch::wasm32::*;

use crate::idct::scalar;

const SCALE_BITS: i32 = 512 + 65536 + (128 << 17);

#[inline(always)]
fn transpose_4x4(r0: v128, r1: v128, r2: v128, r3: v128) -> [v128; 4] {
    let t0 = i32x4_shuffle::<0, 4, 1, 5>(r0, r1);
    let t1 = i32x4_shuffle::<2, 6, 3, 7>(r0, r1);
    let t2 = i32x4_shuffle::<0, 4, 1, 5>(r2, r3);
    let t3 = i32x4_shuffle::<2, 6, 3, 7>(r2, r3);
    [
        i32x4_shuffle::<0, 1, 4, 5>(t0, t2),
        i32x4_shuffle::<2, 3, 6, 7>(t0, t2),
        i32x4_shuffle::<0, 1, 4, 5>(t1, t3),
        i32x4_shuffle::<2, 3, 6, 7>(t1, t3),
    ]
}

#[inline(always)]
fn idct_half_vertical(rows: [v128; 8]) -> [v128; 8] {
    let c2217 = i32x4_splat(2217);
    let cm7567 = i32x4_splat(-7567);
    let c3135 = i32x4_splat(3135);
    let c512 = i32x4_splat(512);
    let c4816 = i32x4_splat(4816);
    let c1223 = i32x4_splat(1223);
    let c8410 = i32x4_splat(8410);
    let c12586 = i32x4_splat(12586);
    let c6149 = i32x4_splat(6149);
    let cm3685 = i32x4_splat(-3685);
    let cm10497 = i32x4_splat(-10497);
    let cm8034 = i32x4_splat(-8034);
    let cm1597 = i32x4_splat(-1597);

    let p2 = rows[2];
    let p3 = rows[6];
    let p1 = i32x4_mul(i32x4_add(p2, p3), c2217);
    let t2 = i32x4_add(p1, i32x4_mul(p3, cm7567));
    let t3 = i32x4_add(p1, i32x4_mul(p2, c3135));

    let p2 = rows[0];
    let p3 = rows[4];
    let t0 = i32x4_shl(i32x4_add(p2, p3), 12);
    let t1 = i32x4_shl(i32x4_sub(p2, p3), 12);

    let x0 = i32x4_add(i32x4_add(t0, t3), c512);
    let x3 = i32x4_add(i32x4_sub(t0, t3), c512);
    let x1 = i32x4_add(i32x4_add(t1, t2), c512);
    let x2 = i32x4_add(i32x4_sub(t1, t2), c512);

    let mut t0 = rows[7];
    let mut t1 = rows[5];
    let mut t2 = rows[3];
    let mut t3 = rows[1];

    let p3 = i32x4_add(t0, t2);
    let p4 = i32x4_add(t1, t3);
    let p1 = i32x4_add(t0, t3);
    let p2 = i32x4_add(t1, t2);
    let p5 = i32x4_mul(i32x4_add(p3, p4), c4816);

    t0 = i32x4_mul(t0, c1223);
    t1 = i32x4_mul(t1, c8410);
    t2 = i32x4_mul(t2, c12586);
    t3 = i32x4_mul(t3, c6149);

    let p1 = i32x4_add(p5, i32x4_mul(p1, cm3685));
    let p2 = i32x4_add(p5, i32x4_mul(p2, cm10497));
    let p3 = i32x4_mul(p3, cm8034);
    let p4 = i32x4_mul(p4, cm1597);

    t3 = i32x4_add(t3, i32x4_add(p1, p4));
    t2 = i32x4_add(t2, i32x4_add(p2, p3));
    t1 = i32x4_add(t1, i32x4_add(p2, p4));
    t0 = i32x4_add(t0, i32x4_add(p1, p3));

    [
        i32x4_shr(i32x4_add(x0, t3), 10),
        i32x4_shr(i32x4_add(x1, t2), 10),
        i32x4_shr(i32x4_add(x2, t1), 10),
        i32x4_shr(i32x4_add(x3, t0), 10),
        i32x4_shr(i32x4_sub(x3, t0), 10),
        i32x4_shr(i32x4_sub(x2, t1), 10),
        i32x4_shr(i32x4_sub(x1, t2), 10),
        i32x4_shr(i32x4_sub(x0, t3), 10),
    ]
}

#[inline(always)]
fn idct_half_horizontal(cols: [v128; 8]) -> [v128; 8] {
    let c2217 = i32x4_splat(2217);
    let cm7567 = i32x4_splat(-7567);
    let c3135 = i32x4_splat(3135);
    let scale_bits = i32x4_splat(SCALE_BITS);
    let c4816 = i32x4_splat(4816);
    let c1223 = i32x4_splat(1223);
    let c8410 = i32x4_splat(8410);
    let c12586 = i32x4_splat(12586);
    let c6149 = i32x4_splat(6149);
    let cm3685 = i32x4_splat(-3685);
    let cm10497 = i32x4_splat(-10497);
    let cm8034 = i32x4_splat(-8034);
    let cm1597 = i32x4_splat(-1597);
    let zero = i32x4_splat(0);
    let max255 = i32x4_splat(255);

    let p2 = cols[2];
    let p3 = cols[6];
    let p1 = i32x4_mul(i32x4_add(p2, p3), c2217);
    let t2 = i32x4_add(p1, i32x4_mul(p3, cm7567));
    let t3 = i32x4_add(p1, i32x4_mul(p2, c3135));

    let p2 = cols[0];
    let p3 = cols[4];
    let t0 = i32x4_shl(i32x4_add(p2, p3), 12);
    let t1 = i32x4_shl(i32x4_sub(p2, p3), 12);

    let x0 = i32x4_add(i32x4_add(t0, t3), scale_bits);
    let x3 = i32x4_add(i32x4_sub(t0, t3), scale_bits);
    let x1 = i32x4_add(i32x4_add(t1, t2), scale_bits);
    let x2 = i32x4_add(i32x4_sub(t1, t2), scale_bits);

    let mut t0 = cols[7];
    let mut t1 = cols[5];
    let mut t2 = cols[3];
    let mut t3 = cols[1];

    let p3 = i32x4_add(t0, t2);
    let p4 = i32x4_add(t1, t3);
    let p1 = i32x4_add(t0, t3);
    let p2 = i32x4_add(t1, t2);
    let p5 = i32x4_mul(i32x4_add(p3, p4), c4816);

    t0 = i32x4_mul(t0, c1223);
    t1 = i32x4_mul(t1, c8410);
    t2 = i32x4_mul(t2, c12586);
    t3 = i32x4_mul(t3, c6149);

    let p1 = i32x4_add(p5, i32x4_mul(p1, cm3685));
    let p2 = i32x4_add(p5, i32x4_mul(p2, cm10497));
    let p3 = i32x4_mul(p3, cm8034);
    let p4 = i32x4_mul(p4, cm1597);

    t3 = i32x4_add(t3, i32x4_add(p1, p4));
    t2 = i32x4_add(t2, i32x4_add(p2, p3));
    t1 = i32x4_add(t1, i32x4_add(p2, p4));
    t0 = i32x4_add(t0, i32x4_add(p1, p3));

    let clamp = |v: v128| i32x4_min(i32x4_max(i32x4_shr(v, 17), zero), max255);
    [
        clamp(i32x4_add(x0, t3)),
        clamp(i32x4_add(x1, t2)),
        clamp(i32x4_add(x2, t1)),
        clamp(i32x4_add(x3, t0)),
        clamp(i32x4_sub(x3, t0)),
        clamp(i32x4_sub(x2, t1)),
        clamp(i32x4_sub(x1, t2)),
        clamp(i32x4_sub(x0, t3)),
    ]
}

/// SAFETY: Only operates on fixed 64-element `[i32; 64]` input and checks
/// `out_vector` capacity before storing 8-element `i16` rows.
pub unsafe fn idct_wasm(in_vector: &mut [i32; 64], out_vector: &mut [i16], stride: usize) {
    let needed = 7usize.saturating_mul(stride).saturating_add(8);
    if stride == 0 || out_vector.len() < needed {
        scalar::idct_int(in_vector, out_vector, stride);
        return;
    }

    unsafe {
        let ptr = in_vector.as_ptr().cast::<v128>();
        let r0_l = v128_load(ptr);
        let r0_h = v128_load(ptr.add(1));
        let r1_l = v128_load(ptr.add(2));
        let r1_h = v128_load(ptr.add(3));
        let r2_l = v128_load(ptr.add(4));
        let r2_h = v128_load(ptr.add(5));
        let r3_l = v128_load(ptr.add(6));
        let r3_h = v128_load(ptr.add(7));
        let r4_l = v128_load(ptr.add(8));
        let r4_h = v128_load(ptr.add(9));
        let r5_l = v128_load(ptr.add(10));
        let r5_h = v128_load(ptr.add(11));
        let r6_l = v128_load(ptr.add(12));
        let r6_h = v128_load(ptr.add(13));
        let r7_l = v128_load(ptr.add(14));
        let r7_h = v128_load(ptr.add(15));

        let ac_or = v128_or(
            v128_or(
                v128_or(i32x4_replace_lane::<0>(r0_l, 0), r0_h),
                v128_or(r1_l, r1_h),
            ),
            v128_or(v128_or(r2_l, r2_h), v128_or(r3_l, r3_h)),
        );
        let ac_or2 = v128_or(
            v128_or(v128_or(r4_l, r4_h), v128_or(r5_l, r5_h)),
            v128_or(v128_or(r6_l, r6_h), v128_or(r7_l, r7_h)),
        );
        if !v128_any_true(v128_or(ac_or, ac_or2)) {
            scalar::idct_int_1x1(in_vector, out_vector, stride);
            return;
        }

        let v_l = idct_half_vertical([r0_l, r1_l, r2_l, r3_l, r4_l, r5_l, r6_l, r7_l]);
        let v_h = idct_half_vertical([r0_h, r1_h, r2_h, r3_h, r4_h, r5_h, r6_h, r7_h]);

        let tl = transpose_4x4(v_l[0], v_l[1], v_l[2], v_l[3]);
        let bl = transpose_4x4(v_l[4], v_l[5], v_l[6], v_l[7]);
        let tr = transpose_4x4(v_h[0], v_h[1], v_h[2], v_h[3]);
        let br = transpose_4x4(v_h[4], v_h[5], v_h[6], v_h[7]);

        let h_top = idct_half_horizontal([tl[0], tl[1], tl[2], tl[3], tr[0], tr[1], tr[2], tr[3]]);
        let h_bot = idct_half_horizontal([bl[0], bl[1], bl[2], bl[3], br[0], br[1], br[2], br[3]]);

        let out_top_l = transpose_4x4(h_top[0], h_top[1], h_top[2], h_top[3]);
        let out_top_h = transpose_4x4(h_top[4], h_top[5], h_top[6], h_top[7]);
        let out_bot_l = transpose_4x4(h_bot[0], h_bot[1], h_bot[2], h_bot[3]);
        let out_bot_h = transpose_4x4(h_bot[4], h_bot[5], h_bot[6], h_bot[7]);

        let out_ptr = out_vector.as_mut_ptr();
        for row in 0..4 {
            let packed = i16x8_narrow_i32x4(out_top_l[row], out_top_h[row]);
            v128_store(out_ptr.add(row * stride).cast::<v128>(), packed);
        }
        for row in 0..4 {
            let packed = i16x8_narrow_i32x4(out_bot_l[row], out_bot_h[row]);
            v128_store(out_ptr.add((row + 4) * stride).cast::<v128>(), packed);
        }
    }
}
