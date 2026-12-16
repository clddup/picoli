//! Near-lossless predictive RGB quantization without a 256-color ceiling.
//!
//! Quantize the residual against reconstructed neighbors, rather than force
//! every image into a global palette. Alpha and invisible RGB remain exact.
use crate::{
    Error, Reference,
    analysis::{Analysis, Score},
    optimize::{Candidate, Parameters},
    palette,
};
use image::RgbImage;
use std::borrow::Cow;

pub(crate) mod grid;
mod twin;

// Only consider continuous grayscale when no palette qualified. Rounding
// to the nearest multiple of three preserves 0/255 and moves at most one level.
pub(crate) fn mono(
    reference: &Reference,
    analysis: &Analysis,
    limits: crate::quality::Limits,
) -> Result<Option<Candidate>, Error> {
    if reference.alpha.is_some() || limits.edge < 4.0 {
        return Ok(None);
    }
    let src = reference.pixels.as_raw();
    let mut seen = [false; 256];
    let mut flat = 0usize;
    let mut prev = 0;
    for p in src.chunks_exact(3) {
        if p[0] != p[1] || p[1] != p[2] {
            return Ok(None);
        }
        seen[p[0] as usize] = true;
        flat += usize::from(p[0] == prev);
        prev = p[0];
    }
    if seen.iter().filter(|&&v| v).count() < 128
        || flat * 9 >= src.len()
        || grid::has_ramp(&reference.pixels)
    {
        return Ok(None);
    }
    let mut plane = Vec::new();
    let mut rgb = Vec::new();
    if plane.try_reserve_exact(src.len() / 3).is_err() || rgb.try_reserve_exact(src.len()).is_err()
    {
        return Ok(None);
    }
    for &sample in src.iter().step_by(3) {
        let v = (((u16::from(sample) + 1) / 3) * 3) as u8;
        plane.push(v);
        rgb.extend_from_slice(&[v; 3]);
    }
    let (width, height) = reference.pixels.dimensions();
    let image = RgbImage::from_raw(width, height, rgb)
        .ok_or_else(|| Error::Encoding("grayscale buffer mismatch".into()))?;
    let Some(score) = analysis.score_with_limits(&image, limits)? else {
        return Ok(None);
    };
    drop(image);
    if !limits.accepts(&score) {
        return Ok(None);
    }
    let (data, filter) = palette::encode_data(
        &plane,
        width,
        height,
        png::BitDepth::Eight,
        png::ColorType::Grayscale,
        None,
    )?;
    Ok(Some(Candidate {
        id: "png-mono-photo".into(),
        parameters: Parameters::PngMonoPhoto { filter },
        bytes: data.len(),
        data,
        score,
    }))
}

pub(crate) const STEPS: [u8; 7] = [2, 3, 4, 6, 8, 12, 16];

pub(crate) fn steps(reference: &Reference) -> &'static [u8] {
    const EMPTY: u32 = u32::MAX;
    let mut table = [EMPTY; 512];
    let mut unique = 0usize;
    for px in reference.pixels.as_raw().chunks_exact(3) {
        let color = (u32::from(px[0]) << 16) | (u32::from(px[1]) << 8) | u32::from(px[2]);
        let mut slot = ((color.wrapping_mul(0x9e37_79b1)) >> 23) as usize;
        loop {
            let entry = table[slot];
            if entry == color {
                break;
            }
            if entry == EMPTY {
                unique += 1;
                if unique > 256 {
                    return &STEPS;
                }
                table[slot] = color;
                break;
            }
            slot = (slot + 1) & 511;
        }
    }
    // The palette branch already handles discrete-color inputs. Do not invent
    // new RGB values along otherwise exact antialiased alpha edges here.
    &[1]
}

fn paeth(left: u8, up: u8, upper_left: u8) -> i16 {
    let (a, b, c) = (i16::from(left), i16::from(up), i16::from(upper_left));
    let p = a + b - c;
    let (da, db, dc) = ((p - a).abs(), (p - b).abs(), (p - c).abs());
    if da <= db && da <= dc {
        a
    } else if db <= dc {
        b
    } else {
        c
    }
}

#[inline(always)]
fn same_rgb(raw: &[u8], a: usize, b: usize) -> bool {
    raw[a] == raw[b] && raw[a + 1] == raw[b + 1] && raw[a + 2] == raw[b + 2]
}

pub(crate) fn has_flat_runs(raw: &[u8], width: usize) -> bool {
    let pixels = raw.len() / 3;
    let stride = pixels.div_ceil(4096).max(1);
    let (mut flat, mut samples) = (0usize, 0usize);
    for i in (0..pixels).step_by(stride) {
        let px = i * 3;
        let same_left = i % width > 0 && same_rgb(raw, px, px - 3);
        let same_up = i >= width && same_rgb(raw, px, px - width * 3);
        flat += usize::from(same_left || same_up);
        samples += 1;
    }
    samples > 0 && flat * 2 >= samples
}

#[inline(always)]
fn quantize_channel(src: u8, predicted: i16, table: &[i16; 511]) -> u8 {
    let residual = i16::from(src) - predicted;
    let quantized = table[(residual + 255) as usize];
    (predicted + quantized).clamp(0, 255) as u8
}

fn map_rows(
    reference: &Reference,
    step: u8,
    mut accept_row: impl FnMut(usize, &[u8]) -> bool,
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
    let preserve_flat = step > 1 && alpha_raw.is_none() && has_flat_runs(src_raw, width);
    let mut dst_raw = Vec::with_capacity(src_raw.len());
    let step_i16 = i16::from(step);
    let half_step = step_i16 / 2;
    // Every reconstructed neighbor is an 8-bit sample. Compute the exact signed
    // residual mapping once instead of dividing for each image channel.
    let quantized_residual: [i16; 511] = core::array::from_fn(|index| {
        let residual = index as i16 - 255;
        residual.signum() * ((residual.abs() + half_step) / step_i16) * step_i16
    });

    for y in 0..height {
        let row_off = y * stride;
        dst_raw.resize(row_off + stride, 0);
        let transparent_row = alpha_raw.map(|a| &a[y * width..(y + 1) * width]);

        if y == 0 {
            if transparent_row.is_some_and(|a| a[0] == 0) {
                dst_raw[row_off..row_off + 3].copy_from_slice(&src_raw[row_off..row_off + 3]);
            } else {
                for c in 0..3 {
                    dst_raw[row_off + c] =
                        quantize_channel(src_raw[row_off + c], 0, &quantized_residual);
                }
            }
            for x in 1..width {
                let px = row_off + x * 3;
                if transparent_row.is_some_and(|a| a[x] == 0)
                    || (preserve_flat && same_rgb(src_raw, px, px - 3))
                {
                    dst_raw[px..px + 3].copy_from_slice(&src_raw[px..px + 3]);
                } else {
                    for c in 0..3 {
                        let predicted = i16::from(dst_raw[px - 3 + c]);
                        dst_raw[px + c] =
                            quantize_channel(src_raw[px + c], predicted, &quantized_residual);
                    }
                }
            }
        } else {
            let prev_off = row_off - stride;
            if transparent_row.is_some_and(|a| a[0] == 0)
                || (preserve_flat && same_rgb(src_raw, row_off, prev_off))
            {
                dst_raw[row_off..row_off + 3].copy_from_slice(&src_raw[row_off..row_off + 3]);
            } else {
                for c in 0..3 {
                    let predicted = i16::from(dst_raw[prev_off + c]);
                    dst_raw[row_off + c] =
                        quantize_channel(src_raw[row_off + c], predicted, &quantized_residual);
                }
            }
            for x in 1..width {
                let px = row_off + x * 3;
                if transparent_row.is_some_and(|a| a[x] == 0)
                    || (preserve_flat
                        && (same_rgb(src_raw, px, px - 3) || same_rgb(src_raw, px, px - stride)))
                {
                    dst_raw[px..px + 3].copy_from_slice(&src_raw[px..px + 3]);
                } else {
                    let prev_px = prev_off + x * 3;
                    for c in 0..3 {
                        let predicted = paeth(
                            dst_raw[px - 3 + c],
                            dst_raw[prev_px + c],
                            dst_raw[prev_px - 3 + c],
                        );
                        dst_raw[px + c] =
                            quantize_channel(src_raw[px + c], predicted, &quantized_residual);
                    }
                }
            }
        }
        if !accept_row(y, &dst_raw[row_off..row_off + stride]) {
            return Ok(None);
        }
    }
    let image = RgbImage::from_raw(source.width(), source.height(), dst_raw)
        .ok_or(Error::Encoding("predictive RGB buffer mismatch".into()))?;
    Ok(Some(image))
}

fn map(reference: &Reference, step: u8) -> Result<RgbImage, Error> {
    map_rows(reference, step, |_, _| true)?
        .ok_or(Error::Encoding("unbounded predictive map rejected".into()))
}

pub(crate) fn candidate(
    reference: &Reference,
    analysis: &Analysis,
    step: u8,
    accepts: impl FnOnce(&Score) -> bool,
) -> Result<Option<Candidate>, Error> {
    let mapped = map(reference, step)?;
    let score = analysis.score(&mapped)?;
    if !accepts(&score) {
        return Ok(None);
    }
    let (data, filter) = palette::encode_truecolor(reference, &mapped)?;
    Ok(Some(Candidate {
        id: format!("png-predictive-step-{step}"),
        parameters: Parameters::PngPredictive { step, filter },
        bytes: data.len(),
        data,
        score,
    }))
}

pub(crate) fn search_bounded(
    reference: &Reference,
    analysis: &Analysis,
    limits: crate::quality::Limits,
) -> Result<Option<Candidate>, Error> {
    search_bounded_with_target(reference, analysis, limits, None)
}

pub(crate) fn search_bounded_with_target(
    reference: &Reference,
    analysis: &Analysis,
    limits: crate::quality::Limits,
    best_png_bytes: Option<usize>,
) -> Result<Option<Candidate>, Error> {
    if reference
        .alpha
        .as_ref()
        .is_some_and(|a| a.dimensions() != reference.pixels.dimensions())
    {
        return Err(Error::Argument("alpha dimensions differ from RGB"));
    }
    let steps = steps(reference);
    let opaque = if reference.alpha.is_none() && steps != [1] {
        crate::analysis::opaque::OpaqueContext::new(analysis, limits)
    } else {
        None
    };
    let pixels = reference.pixels.width() as usize * reference.pixels.height() as usize;
    let use_strip =
        reference.alpha.is_none() && pixels >= 1_048_576 && reference.pixels.height() >= 192;
    let mut best_trial: Option<(usize, u8, Cow<'_, RgbImage>, Score)> = None;
    let stop_at_first = pixels >= 1_048_576;
    // Probe largest quantization step first. On large images stop at the largest
    // accepted step; on smaller images evaluate all accepted steps so smooth
    // gradients can still pick an aligned smaller step.
    let width = reference.pixels.width() as usize;
    for &step in steps.iter().rev() {
        let (mapped, score) = if step == 1 {
            // An integer residual quantized with step one is always exact.
            let Some(score) = analysis.score_with_limits(&reference.pixels, limits)? else {
                continue;
            };
            (Cow::Borrowed(&reference.pixels), score)
        } else if let Some(ctx) = &opaque {
            let mut scorer = ctx.start();
            let Some(mapped) = map_rows(reference, step, |y, row| {
                scorer.push_rgb_rows(y * width, row)
            })?
            else {
                continue;
            };
            (Cow::Owned(mapped), scorer.finish())
        } else if let Some(mut scorer) = analysis.transparent_scorer(limits) {
            let Some(mapped) = map_rows(reference, step, |_, row| {
                row.chunks_exact(3)
                    .all(|p| scorer.push_rgb([p[0], p[1], p[2]]))
            })?
            else {
                continue;
            };
            let Some(score) = scorer.finish() else {
                continue;
            };
            (Cow::Owned(mapped), score)
        } else {
            let mapped = map(reference, step)?;
            let Some(score) = analysis.score_with_limits(&mapped, limits)? else {
                continue;
            };
            (Cow::Owned(mapped), score)
        };
        // Avoid pricing smaller steps only after both rate probes and the
        // full-resolution quality check pass. Keep competing palettes intact.
        if step == 8
            && best_trial.is_none()
            && best_png_bytes.is_none()
            && limits.pixel >= 36.0
            && let Some((trial, score)) = twin::try_twin(reference, analysis, &mapped, limits)
        {
            let (data, filter) = palette::encode_truecolor(reference, &trial)?;
            return Ok(Some(Candidate {
                id: "png-twin-lattice".into(),
                parameters: Parameters::PngTwinLattice { filter },
                bytes: data.len(),
                data,
                score,
            }));
        }
        let rank_bytes = if best_png_bytes.is_none() && (stop_at_first || steps.len() == 1) {
            // No competing step or palette: the preview cannot affect selection.
            0
        } else if use_strip {
            palette::strip_price_truecolor(&mapped)?
        } else {
            let (fast_data, _) = palette::encode_truecolor_with(reference, &mapped, true)?;
            fast_data.len()
        };
        if step == 8
            && best_trial.is_none()
            && width >= 128
            && reference.pixels.height() >= 128
            && (36.0..=96.0).contains(&limits.pixel)
            && (131072..=1048576).contains(&pixels)
            && reference.alpha.is_none()
            && best_png_bytes.is_some_and(|b| rank_bytes * 10 > b * 12 && b * 5 > pixels)
            && !has_flat_runs(reference.pixels.as_raw(), width)
            && !grid::has_ramp(&reference.pixels)
        {
            return Ok(None);
        }
        if best_trial
            .as_ref()
            .is_none_or(|old| (rank_bytes, step) < (old.0, old.1))
        {
            best_trial = Some((rank_bytes, step, mapped, score));
        }
        if stop_at_first {
            break;
        }
    }
    let Some((rank_bytes, step, mut mapped, mut score)) = best_trial else {
        return Ok(None);
    };
    if let Some(best_known) = best_png_bytes {
        let estimated_fast = if use_strip {
            rank_bytes
                .saturating_mul(reference.pixels.height() as usize)
                .div_ceil(128)
        } else {
            rank_bytes
        };
        if estimated_fast > best_known.saturating_mul(2) {
            return Ok(None);
        }
    }
    // Keep the search and its early exits unchanged. Only reconsider the
    // winning step, within the same two-RGB-buffer peak as the search.
    let mut suffix = "";
    if step == 8
        && pixels >= 65_536
        && (reference.alpha.is_some() || !has_flat_runs(reference.pixels.as_raw(), width))
        && let Some(mut alt) = grid::refine(reference, &mapped)
    {
        let local = reference.alpha.is_none()
            && grid::local(
                reference.pixels.as_raw(),
                alt.as_mut(),
                width,
                pixels / width,
            );
        let bounds = crate::quality::Limits {
            pixel: score.weighted_pixel_error,
            edge: score.weighted_edge_error,
            tile: score.worst_tile_error,
        };
        if let Some(candidate) = analysis.score_with_limits(&alt, bounds)?
            && bounds.accepts(&candidate)
        {
            mapped = Cow::Owned(alt);
            score = candidate;
            suffix = if local { "-grid-local" } else { "-grid" };
        }
    }
    let (data, filter) = palette::encode_truecolor(reference, &mapped)?;
    Ok(Some(Candidate {
        id: format!("png-predictive-step-{step}{suffix}"),
        parameters: Parameters::PngPredictive { step, filter },
        bytes: data.len(),
        data,
        score,
    }))
}

#[cfg(test)]
mod tests {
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
        let distinct: std::collections::BTreeSet<_> =
            decoded.pixels.pixels().map(|p| p.0).collect();
        assert!(distinct.len() > 256);
        assert!(Strength::default().limits().accepts(&result.score));
        assert!(result.bytes < crate::encode_png_lossless(&reference).unwrap().len());
    }
}
