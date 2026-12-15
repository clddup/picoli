use crate::Reference;
use image::RgbImage;

// Three residuals modulo eight index a 1.5 KiB table. Only half-step ties
// have multiple legal corners. Break ties by a fixed-point approximation
// of the analysis luma/chroma distance, then by the lower corner index.
const CORNERS: [[u8; 3]; 512] = {
    let mut table = [[0; 3]; 512];
    let mut i = 0;
    while i < table.len() {
        let mut best = i32::MAX;
        let mut mask = 0;
        while mask < 8 {
            let q = [(mask & 4) * 2, (mask & 2) * 4, (mask & 1) * 8];
            let r = q[0] - (i >> 6) as i32;
            let g = q[1] - ((i >> 3) & 7) as i32;
            let b = q[2] - (i & 7) as i32;
            if r.abs() <= 4 && g.abs() <= 4 && b.abs() <= 4 {
                let loss = ((77 * r + 150 * g + 29 * b).pow(2) >> 12)
                    + 4 * (r - b).pow(2)
                    + (2 * g - r - b).pow(2);
                if loss < best {
                    best = loss;
                    table[i] = [q[0] as u8, q[1] as u8, q[2] as u8];
                }
            }
            mask += 1;
        }
        i += 1;
    }
    table
};

fn grid(src: &Reference) -> RgbImage {
    let mut out = src.pixels.clone();
    let w = out.width() as usize;
    let px = out.as_mut();
    let input = src.pixels.as_raw();
    let a = src.alpha.as_ref().map(|v| v.as_raw());
    let lut = &CORNERS;
    for y in 0..src.pixels.height() as usize {
        for x in 0..w {
            let i = y * w + x;
            let p = i * 3;
            if a.is_some_and(|a| a[i] == 0) {
                continue;
            }
            let s = [input[p], input[p + 1], input[p + 2]];
            let idx = ((s[0] as usize & 7) << 6) | ((s[1] as usize & 7) << 3) | (s[2] as usize & 7);
            let mut q: [u8; 3] = core::array::from_fn(|c| {
                if s[c] >= 252 {
                    255
                } else {
                    (s[c] & 248) + lut[idx][c]
                }
            });
            // Prefer a whole repeated pixel only at equal channel error
            // and at most 2.5 units of luma drift. 255 is not a grid tie.
            if s[0] & 7 == 4 || s[1] & 7 == 4 || s[2] & 7 == 4 {
                for (ok, j) in [(x > 0, p.wrapping_sub(3)), (y > 0, p.wrapping_sub(3 * w))] {
                    if !ok {
                        continue;
                    }
                    let alt = [px[j], px[j + 1], px[j + 2]];
                    if (0..3).all(|c| {
                        alt[c] == q[c]
                            || (s[c] & 7 == 4 && s[c] < 252 && s[c].abs_diff(alt[c]) == 4)
                    }) {
                        let [r, g, b] =
                            core::array::from_fn(|k| i32::from(alt[k]) - i32::from(s[k]));
                        if (77 * r + 150 * g + 29 * b).abs() <= 640 {
                            q = alt;
                            break;
                        }
                    }
                }
            }
            px[p..p + 3].copy_from_slice(&q);
        }
    }
    out
}

pub(super) fn refine(reference: &Reference, old: &RgbImage) -> Option<RgbImage> {
    if has_ramp(&reference.pixels) {
        return None;
    }
    let mut proposed = grid(reference);
    let original = reference.pixels.as_raw();
    let out = proposed.as_mut();
    let mut extra = 0i64;
    for ((&x, &a), &b) in original.iter().zip(old.as_raw()).zip(out.iter()) {
        extra += i64::from(x.abs_diff(b)).pow(2) - i64::from(x.abs_diff(a)).pow(2);
    }
    if extra > 0 {
        // Spend at most one exact correction per 1024 channel samples.
        if extra > (original.len() / 64) as i64 {
            return None;
        }
        // Restoring a channel with an error of four removes exactly 16 SSE.
        let count = (extra as usize).div_ceil(16);
        let span = original.len() / count;
        for (s, q) in original.chunks(span).zip(out.chunks_mut(span)).take(count) {
            if let Some(i) = s
                .iter()
                .zip(q.iter())
                .position(|(&a, &b)| a.abs_diff(b) == 4)
            {
                q[i] = s[i];
                extra -= 16;
            }
        }
        if extra > 0 {
            return None;
        }
    }
    Some(proposed)
}

// An image-wide refusal is deliberately conservative. Sample horizontal and
// vertical lines. A long, low-slope monotone RGB ramp can turn into bands even
// if global SSE, peak and gradient error all decrease.
pub(super) fn has_ramp(src: &RgbImage) -> bool {
    let (width, height) = (src.width() as usize, src.height() as usize);
    let pixels = src.as_raw();
    for (length, count, step, line) in
        [(width, height, 3, width * 3), (height, width, width * 3, 3)]
    {
        if length < 64 {
            continue;
        }
        for y in (0..count).step_by(32) {
            'window: for x in (0..=length - 64).step_by(32) {
                let start = y * line + x * step;
                let mut up = 0;
                let mut down = 0;
                for k in 0..3 {
                    let first = pixels[start + k];
                    let last = pixels[start + 63 * step + k];
                    if first.abs_diff(last) >= 4 {
                        up |= u8::from(first < last) << k;
                        down |= u8::from(first > last) << k;
                    }
                }
                if up | down == 0 {
                    continue;
                }
                for i in 0..63 {
                    let p = start + i * step;
                    for k in 0..3 {
                        let a = pixels[p + k];
                        let b = pixels[p + step + k];
                        if a.abs_diff(b) > 1 {
                            continue 'window;
                        }
                        up |= u8::from(a < b) << k;
                        down |= u8::from(a > b) << k;
                        if up & down != 0 {
                            continue 'window;
                        }
                    }
                }
                return true;
            }
        }
    }
    false
}

#[inline(always)]
fn pixel(p: &[u8], i: usize) -> [u8; 3] {
    [p[i], p[i + 1], p[i + 2]]
}
#[inline(always)]
fn hits(a: [u8; 3], b: [u8; 3]) -> i32 {
    let n = i32::from(a[0] == b[0]) + i32::from(a[1] == b[1]) + i32::from(a[2] == b[2]);
    n + 3 * i32::from(n == 3)
}

// At half-step ties only, prefer repeated colors and correlated RGB residuals.
// Mirroring a channel about the source preserves its absolute error. Keep
// exact corrections, saturated channels and already uniform neighbors intact.
pub(super) fn local(src: &[u8], p: &mut [u8], w: usize, h: usize) -> bool {
    let weight = 3;
    let mut changed = false;
    let stride = w * 3;
    if w < 3 || h < 3 {
        return false;
    }
    for y in 1..h - 1 {
        for x in 1..w - 1 {
            let i = y * stride + 3 * x;
            let s = pixel(src, i);
            let mut mask = usize::from(s[0] & 7 == 4 && s[0] < 252)
                + 2 * usize::from(s[1] & 7 == 4 && s[1] < 252)
                + 4 * usize::from(s[2] & 7 == 4 && s[2] < 252);
            if mask == 0 {
                continue;
            }
            let orig = pixel(p, i);
            for c in 0..3 {
                if orig[c].abs_diff(s[c]) != 4 {
                    mask &= !(1 << c);
                }
            }
            if mask == 0 {
                continue;
            }

            let target = crate::analysis::color(s);
            let error = crate::analysis::distance(target, crate::analysis::color(orig));
            let mut best = (0, orig);
            let mut subset = mask;
            while subset != 0 {
                let mut q = orig;
                for j in 0..3 {
                    if subset & (1 << j) != 0 {
                        q[j] = s[j].wrapping_mul(2).wrapping_sub(q[j]);
                    }
                }
                if crate::analysis::distance(target, crate::analysis::color(q)) <= error {
                    let a = pixel(p, i - 3);
                    let b = pixel(p, i - stride);
                    let c = pixel(p, i + 3);
                    let d = pixel(p, i + stride);
                    let score = |q| hits(a, q) + hits(b, q) + hits(c, q) + hits(d, q);
                    if best.1 == orig
                        && ((a == orig && pixel(src, i - 3) == s)
                            || (b == orig && pixel(src, i - stride) == s)
                            || (c == orig && pixel(src, i + 3) == s)
                            || (d == orig && pixel(src, i + stride) == s))
                    {
                        break;
                    }
                    let mut corr = 0;
                    for channel in 0..3 {
                        if q[channel] != orig[channel] {
                            let j = i + channel;
                            let e = i32::from(a[channel])
                                + i32::from(b[channel])
                                + i32::from(c[channel])
                                + i32::from(d[channel])
                                - i32::from(src[j - 3])
                                - i32::from(src[j - stride])
                                - i32::from(src[j + 3])
                                - i32::from(src[j + stride]);
                            corr += if q[channel] > orig[channel] { e } else { -e };
                        }
                    }
                    let value = (score(q) - score(orig)) * weight + corr * 4;
                    if value > best.0 {
                        best = (value, q);
                    }
                }
                subset = (subset - 1) & mask;
            }
            if best.1 != orig {
                p[i..i + 3].copy_from_slice(&best.1);
                changed = true;
            }
        }
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{GrayImage, Luma, Rgb};

    fn reference(pixels: RgbImage) -> Reference {
        Reference {
            pixels,
            alpha: None,
            source_format: "png",
            jpeg_metadata: Default::default(),
        }
    }

    #[test]
    fn local_ties_preserve_channel_errors_and_uniform_regions() {
        let mut seed = 13u32;
        let source = reference(RgbImage::from_fn(64, 64, |_, _| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let [_, r, g, b] = seed.to_le_bytes();
            Rgb([r, g, b])
        }));
        let old = grid(&source);
        let mut new = old.clone();
        assert!(local(source.pixels.as_raw(), new.as_mut(), 64, 64));
        let src = source.pixels.as_raw();
        for i in (0..src.len()).step_by(3) {
            let s = pixel(src, i);
            let a = pixel(old.as_raw(), i);
            let b = pixel(new.as_raw(), i);
            for k in 0..3 {
                assert_eq!(s[k].abs_diff(a[k]), s[k].abs_diff(b[k]));
            }
            let error =
                |p| crate::analysis::distance(crate::analysis::color(s), crate::analysis::color(p));
            assert!(error(b) <= error(a));
        }
        let flat = reference(RgbImage::from_pixel(8, 8, Rgb([124, 124, 124])));
        let mut mapped = grid(&flat);
        assert!(!local(flat.pixels.as_raw(), mapped.as_mut(), 8, 8));
    }

    #[test]
    fn all_residues_round_to_nearest_and_preserve_hidden_color() {
        let mut source = reference(RgbImage::from_fn(512, 3, |x, y| {
            let base = [0, 120, 248][y as usize];
            Rgb([6, 3, 0].map(|shift| base + ((x >> shift) & 7u32) as u8))
        }));
        source.alpha = Some(GrayImage::from_fn(512, 3, |x, y| {
            Luma([if y == 1 && x % 3 == 0 { 0 } else { 127 }])
        }));
        let result = grid(&source);
        for (x, y, pixel) in result.enumerate_pixels() {
            let src = source.pixels.get_pixel(x, y);
            if source.alpha.as_ref().unwrap().get_pixel(x, y)[0] == 0 {
                assert_eq!(src, pixel);
            } else {
                for (&a, &b) in src.0.iter().zip(&pixel.0) {
                    let nearest = (0..=255u8)
                        .step_by(8)
                        .chain([255])
                        .map(|c| a.abs_diff(c))
                        .min()
                        .unwrap();
                    assert_eq!(a.abs_diff(b), nearest);
                }
            }
        }
    }

    #[test]
    fn reject_horizontal_and_vertical_ramps_even_if_other_rows_are_noisy() {
        for vertical in [true, false] {
            let pixels = RgbImage::from_fn(113, 129, |x, y| {
                let (p, line) = if vertical { (y, x) } else { (x, y) };
                if line == 32 {
                    Rgb([(p / 8) as u8, 255 - (p / 8) as u8, 32])
                } else {
                    Rgb([(x * 19) as u8, (y * 17) as u8, 0])
                }
            });
            let r = reference(pixels);
            assert!(has_ramp(&r.pixels));
            assert!(refine(&r, &grid(&r)).is_none());
        }
    }

    #[test]
    fn sparse_recovery_matches_or_beats_control_sse_and_refuses_large_deficit() {
        let r = reference(RgbImage::from_pixel(512, 1, Rgb([124, 64, 32])));
        let mut old = grid(&r);
        old.get_pixel_mut(511, 0)[0] = 124;
        let candidate = refine(&r, &old).unwrap();
        let sse = |image: &RgbImage| {
            image
                .as_raw()
                .iter()
                .zip(r.pixels.as_raw())
                .map(|(&a, &b)| u64::from(a.abs_diff(b)).pow(2))
                .sum::<u64>()
        };
        assert_eq!(sse(&candidate), sse(&old));
        assert!(refine(&r, &r.pixels).is_none());
    }
}
