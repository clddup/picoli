use super::*;

// Frozen pre-lookup implementation: keep the original rounding, edge and
// rejection behavior as an independent test oracle, not a production path.
fn map_impl_original(
    reference: &Reference,
    step: u8,
    mut accept: impl FnMut(usize, [u8; 3]) -> bool,
) -> Result<Option<RgbImage>, Error> {
    if !(1..=16).contains(&step) {
        return Err(Error::Argument("predictive step must be 1..=16"));
    }
    if reference
        .alpha
        .as_ref()
        .is_some_and(|a| a.dimensions() != reference.pixels.dimensions())
    {
        return Err(Error::Argument("alpha dimensions differ from RGB"));
    }
    let source = &reference.pixels;
    let width = source.width() as usize;
    let height = source.height() as usize;
    let stride = width * 3;
    let src_raw = source.as_raw();
    let alpha_raw = reference.alpha.as_ref().map(|a| a.as_raw().as_slice());
    let mut dst_raw = vec![0u8; src_raw.len()];
    let step_i16 = i16::from(step);
    let half_step = step_i16 / 2;

    for y in 0..height {
        let row_off = y * stride;
        let prev_off = row_off.saturating_sub(stride);
        for x in 0..width {
            let p_idx = y * width + x;
            let px = row_off + x * 3;
            let rgb = if alpha_raw.is_some_and(|a| a[p_idx] == 0) {
                let r = src_raw[px];
                let g = src_raw[px + 1];
                let b = src_raw[px + 2];
                dst_raw[px] = r;
                dst_raw[px + 1] = g;
                dst_raw[px + 2] = b;
                [r, g, b]
            } else {
                let mut out = [0u8; 3];
                if y == 0 {
                    if x == 0 {
                        for c in 0..3 {
                            let residual = i16::from(src_raw[px + c]);
                            let quantized = ((residual + half_step) / step_i16) * step_i16;
                            let v = quantized.clamp(0, 255) as u8;
                            dst_raw[px + c] = v;
                            out[c] = v;
                        }
                    } else {
                        for c in 0..3 {
                            let predicted = i16::from(dst_raw[px - 3 + c]);
                            let residual = i16::from(src_raw[px + c]) - predicted;
                            let quantized = residual.signum()
                                * ((residual.abs() + half_step) / step_i16)
                                * step_i16;
                            let v = (predicted + quantized).clamp(0, 255) as u8;
                            dst_raw[px + c] = v;
                            out[c] = v;
                        }
                    }
                } else if x == 0 {
                    for c in 0..3 {
                        let predicted = i16::from(dst_raw[prev_off + c]);
                        let residual = i16::from(src_raw[px + c]) - predicted;
                        let quantized = residual.signum()
                            * ((residual.abs() + half_step) / step_i16)
                            * step_i16;
                        let v = (predicted + quantized).clamp(0, 255) as u8;
                        dst_raw[px + c] = v;
                        out[c] = v;
                    }
                } else {
                    for c in 0..3 {
                        let left = dst_raw[px - 3 + c];
                        let up = dst_raw[prev_off + x * 3 + c];
                        let upper_left = dst_raw[prev_off + (x - 1) * 3 + c];
                        let predicted = paeth(left, up, upper_left);
                        let residual = i16::from(src_raw[px + c]) - predicted;
                        let quantized = residual.signum()
                            * ((residual.abs() + half_step) / step_i16)
                            * step_i16;
                        let v = (predicted + quantized).clamp(0, 255) as u8;
                        dst_raw[px + c] = v;
                        out[c] = v;
                    }
                }
                out
            };
            if !accept(p_idx, rgb) {
                return Ok(None);
            }
        }
    }
    let image = RgbImage::from_raw(source.width(), source.height(), dst_raw)
        .ok_or(Error::Encoding("predictive RGB buffer mismatch".into()))?;
    Ok(Some(image))
}

#[test]
fn flat_runs_preserve_source_colors_without_exceeding_quantization_bounds() {
    let reference = Reference {
        pixels: RgbImage::from_fn(64, 64, |x, y| {
            image::Rgb(if x < 40 {
                [234, 227, 216]
            } else {
                [
                    (x * 7 + y * 19) as u8,
                    (y * 11 + x * 3) as u8,
                    (x * 17 + y * 5) as u8,
                ]
            })
        }),
        alpha: None,
        source_format: "png",
        jpeg_metadata: Default::default(),
    };
    assert!(has_flat_runs(reference.pixels.as_raw(), 64));
    for step in 1..=16 {
        let mapped = map(&reference, step).unwrap();
        for (x, y, pixel) in reference.pixels.enumerate_pixels() {
            let after = mapped.get_pixel(x, y);
            if (x > 0 && pixel == reference.pixels.get_pixel(x - 1, y))
                || (y > 0 && pixel == reference.pixels.get_pixel(x, y - 1))
            {
                assert_eq!(pixel, after);
            }
            for c in 0..3 {
                assert!(pixel[c].abs_diff(after[c]) <= step / 2);
            }
        }
    }
    let transparent = Reference {
        alpha: Some(image::GrayImage::from_pixel(64, 64, image::Luma([127]))),
        ..reference
    };
    for step in 1..=16 {
        assert_eq!(
            map(&transparent, step).unwrap(),
            map_impl_original(&transparent, step, |_, _| true)
                .unwrap()
                .unwrap()
        );
    }
}

#[test]
fn lookup_matches_original_mapping_and_rejection_for_every_step() {
    for (width, height) in [(1, 1), (37, 1), (1, 29), (37, 29)] {
        for alpha in [false, true] {
            let reference = Reference {
                pixels: RgbImage::from_fn(width, height, |x, y| {
                    let mut n = (x + y * width)
                        .wrapping_mul(747796405)
                        .wrapping_add(2891336453);
                    n ^= n >> 16;
                    image::Rgb([n as u8, (n >> 8) as u8, (n >> 16) as u8])
                }),
                alpha: alpha.then(|| {
                    image::GrayImage::from_fn(width, height, |x, y| {
                        image::Luma([if (x + y) % 3 == 0 { 0 } else { 128 }])
                    })
                }),
                source_format: "png",
                jpeg_metadata: Default::default(),
            };
            for step in 1..=16 {
                let w = width as usize;
                for stop_row in [0, (height as usize) / 2, (height as usize) - 1] {
                    let stop_px = stop_row * w + (w - 1);
                    let mut before = Vec::new();
                    let mut after = Vec::new();
                    let a = map_impl_original(&reference, step, |i, rgb| {
                        before.extend_from_slice(&rgb);
                        i < stop_px
                    })
                    .unwrap();
                    let b = map_rows(&reference, step, |y, row| {
                        after.extend_from_slice(row);
                        y < stop_row
                    })
                    .unwrap();
                    assert_eq!(a, b, "step={step} alpha={alpha} {width}x{height}");
                    assert_eq!(before, after);
                }
            }
        }
    }
}

use crate::quality::{self, Strength};

fn reference() -> Reference {
    Reference {
        pixels: RgbImage::from_fn(37, 29, |x, y| {
            let mut n = (x + y * 37)
                .wrapping_mul(747796405)
                .wrapping_add(2891336453);
            n ^= n >> 16;
            image::Rgb([n as u8, (n >> 8) as u8, (n >> 16) as u8])
        }),
        alpha: Some(image::GrayImage::from_fn(37, 29, |x, y| {
            image::Luma([((x + y * 37) % 256) as u8])
        })),
        source_format: "png",
        jpeg_metadata: Default::default(),
    }
}

#[test]
fn mono_bounds_gray_samples_and_rejects_alpha_ramps_and_zero_strength() {
    let mut r = reference();
    r.pixels = RgbImage::from_fn(257, 257, |x, y| {
        image::Rgb([((x * 71 + y * 13) % 256) as u8; 3])
    });
    r.alpha = None;
    let a = Analysis::new(&r.pixels).unwrap();
    let limits = crate::quality::Strength::default().limits();
    let c = mono(&r, &a, limits).unwrap().unwrap();
    let decoded = crate::decode_baseline(&c.data).unwrap();
    assert_eq!(c.data[25], 0);
    assert_eq!(decoded.pixels.dimensions(), r.pixels.dimensions());
    assert_ne!(decoded.pixels, r.pixels);
    assert!(
        r.pixels
            .as_raw()
            .iter()
            .zip(decoded.pixels.as_raw())
            .all(|(x, y)| x.abs_diff(*y) <= 1)
    );
    assert!(
        mono(&r, &a, crate::quality::Strength::new(0).unwrap().limits())
            .unwrap()
            .is_none()
    );
    r.alpha = Some(image::GrayImage::new(257, 257));
    assert!(mono(&r, &a, limits).unwrap().is_none());
    r.alpha = None;
    r.pixels = RgbImage::from_fn(256, 257, |x, _| image::Rgb([x as u8; 3]));
    assert!(
        mono(&r, &Analysis::new(&r.pixels).unwrap(), limits)
            .unwrap()
            .is_none()
    );
}

#[test]
fn reconstructed_prediction_has_bounded_error_and_preserves_hidden_rgb() {
    let reference = reference();
    assert_eq!(map(&reference, 1).unwrap(), reference.pixels);
    for step in STEPS {
        let mapped = map(&reference, step).unwrap();
        for ((before, after), a) in reference
            .pixels
            .pixels()
            .zip(mapped.pixels())
            .zip(reference.alpha.as_ref().unwrap().pixels())
        {
            if a[0] == 0 {
                assert_eq!(before, after);
            }
            for c in 0..3 {
                assert!(before[c].abs_diff(after[c]) <= step / 2);
            }
        }
    }
    assert!(map(&reference, 0).is_err());
    assert!(map(&reference, 17).is_err());
}

#[test]
fn encoded_truecolor_matches_mapping_with_all_alpha_levels() {
    let reference = reference();
    let analysis =
        Analysis::for_reference(&reference, crate::resources::DEFAULT_MEMORY_BYTES).unwrap();
    for step in STEPS {
        let result = candidate(&reference, &analysis, step, |_| true)
            .unwrap()
            .unwrap();
        let decoded = crate::decode_baseline(&result.data).unwrap();
        assert_eq!(decoded.pixels, map(&reference, step).unwrap());
        assert_eq!(decoded.alpha, reference.alpha);
        quality::verify_transparency(
            &reference,
            &result.data,
            crate::resources::DEFAULT_MEMORY_BYTES,
        )
        .unwrap();
        assert_eq!(
            analysis.score(&decoded.pixels).unwrap().loss,
            result.score.loss
        );
    }
}

#[test]
fn exact_ramp_keeps_lossless_fallback_when_quantization_is_larger() {
    let reference = Reference {
        pixels: RgbImage::from_fn(64, 64, |x, y| {
            image::Rgb([
                (x * 4 + 1) as u8,
                (y * 4 + 1) as u8,
                ((x + y) * 2 + 1) as u8,
            ])
        }),
        alpha: None,
        source_format: "png",
        jpeg_metadata: Default::default(),
    };
    let source = crate::encode_png_lossless(&reference).unwrap();
    let selected = quality::compress(&source, Strength::default()).unwrap();
    assert!(selected.bytes <= source.len());
    assert_eq!(
        crate::decode_baseline(&selected.data).unwrap().pixels,
        reference.pixels
    );
}

#[test]
fn high_color_noisy_gradient_can_compress_without_a_palette() {
    let reference = Reference {
        pixels: RgbImage::from_fn(64, 64, |x, y| {
            // Exact affine ramps already compress well losslessly. Include
            // bounded irregular residuals to exercise precision reduction.
            let mut n = (x + y * 64)
                .wrapping_mul(747796405)
                .wrapping_add(2891336453);
            n ^= n >> 16;
            image::Rgb([
                (x * 4 + (n & 3)) as u8,
                (y * 4 + ((n >> 2) & 3)) as u8,
                ((x + y) * 2 + ((n >> 4) & 3)) as u8,
            ])
        }),
        alpha: None,
        source_format: "png",
        jpeg_metadata: Default::default(),
    };
    let analysis = Analysis::new(&reference.pixels).unwrap();
    let result = candidate(&reference, &analysis, 4, |s| {
        Strength::default().limits().accepts(s)
    })
    .unwrap()
    .unwrap();
    assert_eq!(
        result.data[25], 2,
        "RGB PNG must not be forced into a palette"
    );
    let decoded = crate::decode_baseline(&result.data).unwrap();
    let distinct: std::collections::BTreeSet<_> = decoded.pixels.pixels().map(|p| p.0).collect();
    assert!(distinct.len() > 256);
    assert!(Strength::default().limits().accepts(&result.score));
    assert!(result.bytes < crate::encode_png_lossless(&reference).unwrap().len());
}
