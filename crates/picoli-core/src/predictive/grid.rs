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
fn has_ramp(src: &RgbImage) -> bool {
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
