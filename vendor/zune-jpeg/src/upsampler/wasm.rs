//! Bit-exact WebAssembly SIMD128 chroma upsamplers matching `scalar`.
#![cfg(all(target_arch = "wasm32", target_feature = "simd128"))]

use core::arch::wasm32::*;

use crate::upsampler::scalar;

pub fn upsample_horizontal_wasm(
    input: &[i16],
    in_near: &[i16],
    in_far: &[i16],
    scratch: &mut [i16],
    output: &mut [i16],
) {
    assert_eq!(input.len() * 2, output.len());
    assert!(input.len() > 2);

    let len = input.len();
    if len < 10 {
        return scalar::upsample_horizontal(input, in_near, in_far, scratch, output);
    }

    output[0] = input[0];
    output[1] = (input[0] * 3 + input[1] + 2) >> 2;

    let v_three = i16x8_splat(3);
    let v_two = i16x8_splat(2);

    let upsample8 = |inp: &[i16; 10], out: &mut [i16; 16]| unsafe {
        let in_ptr = inp.as_ptr();
        let out_ptr = out.as_mut_ptr();
        let v_prev = v128_load(in_ptr.cast());
        let v_curr = v128_load(in_ptr.add(1).cast());
        let v_next = v128_load(in_ptr.add(2).cast());

        let v_common = i16x8_add(i16x8_mul(v_curr, v_three), v_two);
        let v_even = i16x8_shr(i16x8_add(v_common, v_prev), 2);
        let v_odd = i16x8_shr(i16x8_add(v_common, v_next), 2);

        let v_res_1 = i16x8_shuffle::<0, 8, 1, 9, 2, 10, 3, 11>(v_even, v_odd);
        let v_res_2 = i16x8_shuffle::<4, 12, 5, 13, 6, 14, 7, 15>(v_even, v_odd);

        v128_store(out_ptr.cast(), v_res_1);
        v128_store(out_ptr.add(8).cast(), v_res_2);
    };

    for (inp, out) in input
        .windows(10)
        .step_by(8)
        .zip(output[2..].chunks_exact_mut(16))
    {
        upsample8(inp.try_into().unwrap(), out.try_into().unwrap());
    }

    if let Some(rest_input) = input.last_chunk::<10>() {
        let end = output.len() - 2;
        if let Some(rest_output) = output[..end].last_chunk_mut::<16>() {
            upsample8(rest_input, rest_output);
        }
    }

    output[output.len() - 2] = (3 * input[len - 1] + input[len - 2] + 2) >> 2;
    output[output.len() - 1] = input[len - 1];
}

pub fn upsample_vertical_wasm(
    input: &[i16],
    in_near: &[i16],
    in_far: &[i16],
    scratch: &mut [i16],
    output: &mut [i16],
) {
    assert_eq!(input.len() * 2, output.len());
    assert_eq!(in_near.len(), input.len());
    assert_eq!(in_far.len(), input.len());

    let len = input.len();
    if len < 16 {
        return scalar::upsample_vertical(input, in_near, in_far, scratch, output);
    }

    let middle = output.len() / 2;
    let (out_top, out_bottom) = output.split_at_mut(middle);
    let v_three = i16x8_splat(3);
    let v_two = i16x8_splat(2);

    let upsample8 = |inp: &[i16; 8],
                     near: &[i16; 8],
                     far: &[i16; 8],
                     top: &mut [i16; 8],
                     bottom: &mut [i16; 8]| unsafe {
        let v_in = v128_load(inp.as_ptr().cast());
        let v_near = v128_load(near.as_ptr().cast());
        let v_far = v128_load(far.as_ptr().cast());

        let v_common = i16x8_add(i16x8_mul(v_in, v_three), v_two);
        let v_out_top = i16x8_shr(i16x8_add(v_common, v_near), 2);
        let v_out_bottom = i16x8_shr(i16x8_add(v_common, v_far), 2);

        v128_store(top.as_mut_ptr().cast(), v_out_top);
        v128_store(bottom.as_mut_ptr().cast(), v_out_bottom);
    };

    for ((((inp, near), far), top), bottom) in input
        .chunks_exact(8)
        .zip(in_near.chunks_exact(8))
        .zip(in_far.chunks_exact(8))
        .zip(out_top.chunks_exact_mut(8))
        .zip(out_bottom.chunks_exact_mut(8))
    {
        upsample8(
            inp.try_into().unwrap(),
            near.try_into().unwrap(),
            far.try_into().unwrap(),
            top.try_into().unwrap(),
            bottom.try_into().unwrap(),
        );
    }

    if let (Some(rest), Some(rest_near), Some(rest_far), Some(rest_top), Some(rest_bottom)) = (
        input.last_chunk::<8>(),
        in_near.last_chunk::<8>(),
        in_far.last_chunk::<8>(),
        out_top.last_chunk_mut::<8>(),
        out_bottom.last_chunk_mut::<8>(),
    ) {
        upsample8(rest, rest_near, rest_far, rest_top, rest_bottom);
    }
}

pub fn upsample_hv_wasm(
    input: &[i16],
    in_near: &[i16],
    in_far: &[i16],
    scratch_space: &mut [i16],
    output: &mut [i16],
) {
    assert_eq!(input.len() * 4, output.len());
    assert!(input.len() * 2 <= scratch_space.len());
    let scratch_space = &mut scratch_space[..input.len() * 2];

    upsample_vertical_wasm(input, in_near, in_far, &mut [], scratch_space);
    let scratch_half = scratch_space.len() / 2;
    let output_half = output.len() / 2;
    let (scratch_top, scratch_bottom) = scratch_space.split_at_mut(scratch_half);
    let (out_top, out_bottom) = output.split_at_mut(output_half);

    let mut t = [0];
    upsample_horizontal_wasm(scratch_top, &[], &[], &mut t, out_top);
    upsample_horizontal_wasm(scratch_bottom, &[], &[], &mut t, out_bottom);
}
