//! Bit-exact WebAssembly SIMD128 YCbCr-to-RGB conversion matching `scalar`.
#![cfg(all(target_arch = "wasm32", target_feature = "simd128"))]

use core::arch::wasm32::*;

use crate::color_convert::scalar::{CB_CF, CR_CF, C_G_CB_COEF_2, C_G_CR_COEF_1, YUV_RND, Y_CF};

#[inline(always)]
fn convert_8(y: v128, cb: v128, cr: v128) -> (v128, v128, v128) {
    let y_cf = i32x4_splat(i32::from(Y_CF));
    let cr_cf = i32x4_splat(i32::from(CR_CF));
    let cb_cf = i32x4_splat(i32::from(CB_CF));
    let cg_cr = i32x4_splat(i32::from(C_G_CR_COEF_1));
    let cg_cb = i32x4_splat(i32::from(C_G_CB_COEF_2));
    let rnd = i32x4_splat(i32::from(YUV_RND));
    let zero = i32x4_splat(0);
    let max255 = i32x4_splat(255);

    let y_lo = i32x4_extend_low_i16x8(y);
    let y_hi = i32x4_extend_high_i16x8(y);
    let cb_lo = i32x4_extend_low_i16x8(cb);
    let cb_hi = i32x4_extend_high_i16x8(cb);
    let cr_lo = i32x4_extend_low_i16x8(cr);
    let cr_hi = i32x4_extend_high_i16x8(cr);

    let y0_lo = i32x4_add(i32x4_mul(y_lo, y_cf), rnd);
    let y0_hi = i32x4_add(i32x4_mul(y_hi, y_cf), rnd);

    let clamp = |v: v128| i32x4_min(i32x4_max(i32x4_shr(v, 14), zero), max255);

    let r_lo = clamp(i32x4_add(y0_lo, i32x4_mul(cr_lo, cr_cf)));
    let r_hi = clamp(i32x4_add(y0_hi, i32x4_mul(cr_hi, cr_cf)));

    let g_lo = clamp(i32x4_add(
        y0_lo,
        i32x4_add(i32x4_mul(cr_lo, cg_cr), i32x4_mul(cb_lo, cg_cb)),
    ));
    let g_hi = clamp(i32x4_add(
        y0_hi,
        i32x4_add(i32x4_mul(cr_hi, cg_cr), i32x4_mul(cb_hi, cg_cb)),
    ));

    let b_lo = clamp(i32x4_add(y0_lo, i32x4_mul(cb_lo, cb_cf)));
    let b_hi = clamp(i32x4_add(y0_hi, i32x4_mul(cb_hi, cb_cf)));

    (
        i16x8_narrow_i32x4(r_lo, r_hi),
        i16x8_narrow_i32x4(g_lo, g_hi),
        i16x8_narrow_i32x4(b_lo, b_hi),
    )
}

#[inline(always)]
fn convert_16_planes(y: &[i16; 16], cb: &[i16; 16], cr: &[i16; 16]) -> (v128, v128, v128) {
    let bias = i16x8_splat(128);
    let (y0, y1, cb0, cb1, cr0, cr1) = unsafe {
        (
            v128_load(y.as_ptr().cast()),
            v128_load(y.as_ptr().add(8).cast()),
            i16x8_sub(v128_load(cb.as_ptr().cast()), bias),
            i16x8_sub(v128_load(cb.as_ptr().add(8).cast()), bias),
            i16x8_sub(v128_load(cr.as_ptr().cast()), bias),
            i16x8_sub(v128_load(cr.as_ptr().add(8).cast()), bias),
        )
    };
    let (r0, g0, b0) = convert_8(y0, cb0, cr0);
    let (r1, g1, b1) = convert_8(y1, cb1, cr1);
    (
        u8x16_narrow_i16x8(r0, r1),
        u8x16_narrow_i16x8(g0, g1),
        u8x16_narrow_i16x8(b0, b1),
    )
}

#[inline(always)]
unsafe fn store_16_rgb_planes<const BGRA: bool>(
    y_ptr: *const i16,
    cb_ptr: *const i16,
    cr_ptr: *const i16,
    out_ptr: *mut u8,
) {
    let (y, cb, cr) = unsafe {
        (
            y_ptr.cast::<[i16; 16]>().as_ref().unwrap_unchecked(),
            cb_ptr.cast::<[i16; 16]>().as_ref().unwrap_unchecked(),
            cr_ptr.cast::<[i16; 16]>().as_ref().unwrap_unchecked(),
        )
    };
    let (r, g, b) = convert_16_planes(y, cb, cr);
    let (c0, c2) = if BGRA { (b, r) } else { (r, b) };

    let c0g_lo = i8x16_shuffle::<0, 16, 1, 17, 2, 18, 3, 19, 4, 20, 5, 21, 6, 22, 7, 23>(c0, g);
    let c0g_hi =
        i8x16_shuffle::<8, 24, 9, 25, 10, 26, 11, 27, 12, 28, 13, 29, 14, 30, 15, 31>(c0, g);

    let out0 = i8x16_shuffle::<0, 1, 16, 2, 3, 17, 4, 5, 18, 6, 7, 19, 8, 9, 20, 10>(c0g_lo, c2);
    let mid =
        i8x16_shuffle::<11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 0, 0, 0, 0, 0>(c0g_lo, c0g_hi);
    let out1 =
        i8x16_shuffle::<0, 21, 1, 2, 22, 3, 4, 23, 5, 6, 24, 7, 8, 25, 9, 10>(mid, c2);
    let out2 =
        i8x16_shuffle::<26, 6, 7, 27, 8, 9, 28, 10, 11, 29, 12, 13, 30, 14, 15, 31>(c0g_hi, c2);

    unsafe {
        let p = out_ptr.cast::<v128>();
        v128_store(p, out0);
        v128_store(p.add(1), out1);
        v128_store(p.add(2), out2);
    }
}

pub fn ycbcr_to_rgb_inner_16_wasm<const BGRA: bool>(
    y: &[i16; 16],
    cb: &[i16; 16],
    cr: &[i16; 16],
    output: &mut [u8],
    pos: &mut usize,
) {
    let opt = output[*pos..]
        .get_mut(0..48)
        .expect("Slice too small cannot write");
    unsafe {
        store_16_rgb_planes::<BGRA>(y.as_ptr(), cb.as_ptr(), cr.as_ptr(), opt.as_mut_ptr());
    }
    *pos += 48;
}

/// Convert a full scanline of YCbCr `i16` planes directly to packed RGB24
/// without per-16-pixel indirect function calls or redundant aligned-width tails.
pub(crate) fn ycbcr_to_rgb_row_wasm(
    y_row: &[i16],
    cb_row: &[i16],
    cr_row: &[i16],
    out: &mut [u8],
    width: usize,
) {
    if width < 16
        || y_row.len() < width
        || cb_row.len() < width
        || cr_row.len() < width
        || out.len() < width * 3
    {
        return;
    }
    let y_ptr = y_row.as_ptr();
    let cb_ptr = cb_row.as_ptr();
    let cr_ptr = cr_row.as_ptr();
    let out_ptr = out.as_mut_ptr();
    let mut x = 0usize;
    while x + 16 <= width {
        unsafe {
            store_16_rgb_planes::<false>(
                y_ptr.add(x),
                cb_ptr.add(x),
                cr_ptr.add(x),
                out_ptr.add(x * 3),
            );
        }
        x += 16;
    }
    if x < width {
        let tail_x = width - 16;
        unsafe {
            store_16_rgb_planes::<false>(
                y_ptr.add(tail_x),
                cb_ptr.add(tail_x),
                cr_ptr.add(tail_x),
                out_ptr.add(tail_x * 3),
            );
        }
    }
}

pub fn ycbcr_to_rgba_inner_16_wasm<const BGRA: bool>(
    y: &[i16; 16],
    cb: &[i16; 16],
    cr: &[i16; 16],
    output: &mut [u8],
    pos: &mut usize,
) {
    let opt = output[*pos..]
        .get_mut(0..64)
        .expect("Slice too small cannot write");
    let (r, g, b) = convert_16_planes(y, cb, cr);
    let (c0, c2) = if BGRA { (b, r) } else { (r, b) };
    let alpha = u8x16_splat(255);

    let c0g_lo = i8x16_shuffle::<0, 16, 1, 17, 2, 18, 3, 19, 4, 20, 5, 21, 6, 22, 7, 23>(c0, g);
    let c0g_hi =
        i8x16_shuffle::<8, 24, 9, 25, 10, 26, 11, 27, 12, 28, 13, 29, 14, 30, 15, 31>(c0, g);
    let c2a_lo =
        i8x16_shuffle::<0, 16, 1, 17, 2, 18, 3, 19, 4, 20, 5, 21, 6, 22, 7, 23>(c2, alpha);
    let c2a_hi =
        i8x16_shuffle::<8, 24, 9, 25, 10, 26, 11, 27, 12, 28, 13, 29, 14, 30, 15, 31>(c2, alpha);

    let out0 = i16x8_shuffle::<0, 8, 1, 9, 2, 10, 3, 11>(c0g_lo, c2a_lo);
    let out1 = i16x8_shuffle::<4, 12, 5, 13, 6, 14, 7, 15>(c0g_lo, c2a_lo);
    let out2 = i16x8_shuffle::<0, 8, 1, 9, 2, 10, 3, 11>(c0g_hi, c2a_hi);
    let out3 = i16x8_shuffle::<4, 12, 5, 13, 6, 14, 7, 15>(c0g_hi, c2a_hi);

    unsafe {
        let p = opt.as_mut_ptr().cast::<v128>();
        v128_store(p, out0);
        v128_store(p.add(1), out1);
        v128_store(p.add(2), out2);
        v128_store(p.add(3), out3);
    }
    *pos += 64;
}
