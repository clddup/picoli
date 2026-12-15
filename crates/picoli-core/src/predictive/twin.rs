//! Two RGB lattices offset by (5,5,5). Use a bounded local search only on
//! opaque photos whose existing step-8 trial already passes quality checks.
use crate::{
    Reference,
    analysis::{Analysis, Score},
    quality::Limits,
};
use image::RgbImage;
use libdeflater::{CompressionLvl, Compressor};

fn buffer<T: Default + Clone>(len: usize) -> Option<Vec<T>> {
    let mut v = Vec::new();
    v.try_reserve_exact(len).ok()?;
    v.resize(len, T::default());
    Some(v)
}

// Two interleaved cubes on the gray diagonal. For each residue retain
// all lattice points with per-channel absolute error <= 6.
#[derive(Clone, Copy, Default)]
struct Choice {
    e: [i16; 3],
    cost: i32,
}
#[derive(Clone, Copy, Default)]
struct Cell {
    start: u16,
    n: u16,
    first: [i16; 3],
}

fn table() -> Option<(Vec<Cell>, Vec<Choice>)> {
    let mut tab = buffer::<Cell>(1000)?;
    // Each phase contributes all 13^3 displacements in [-6, 6]^3 once.
    let mut choices = Vec::new();
    choices.try_reserve_exact(2 * 13usize.pow(3)).ok()?;
    for (i, cell) in tab.iter_mut().enumerate() {
        let s = [i / 100, i / 10 % 10, i % 10].map(|v| v as i32);
        let mut best = i32::MAX;
        cell.start = choices.len() as u16;
        for off in [0, 5] {
            let lo = s.map(|v| if v < off { off - 10 - v } else { off - v });
            for m in 0..8 {
                let e = [0, 1, 2].map(|k| lo[k] + ((m >> k) & 1) * 10);
                let [r, g, b] = e;
                if r.abs().max(g.abs()).max(b.abs()) > 6 {
                    continue;
                }
                let y = (77 * r + 150 * g + 29 * b + 32) >> 6;
                let cost = 2 * (r * r + g * g + b * b)
                    + y * y / 2
                    + (r - b) * (r - b)
                    + (2 * g - r - b) * (2 * g - r - b) / 4;
                let e = e.map(|v| v as i16);
                if cost < best {
                    best = cost;
                    cell.first = e;
                }
                choices.push(Choice { e, cost });
                cell.n += 1;
            }
        }
    }
    Some((tab, choices))
}

#[inline(always)]
fn px(src: &[u8], i: usize) -> [i16; 3] {
    [src[i] as i16, src[i + 1] as i16, src[i + 2] as i16]
}

#[inline(always)]
fn cell(src: &[u8], i: usize) -> usize {
    (src[i] % 10) as usize * 100 + (src[i + 1] % 10) as usize * 10 + (src[i + 2] % 10) as usize
}

#[inline(always)]
fn benefit(q: [i16; 3], v: [i16; 3]) -> i32 {
    let [x, y, z] = [0, 1, 2].map(|c| q[c] - v[c]);
    let same = (x == 0) as i32 + (y == 0) as i32 + (z == 0) as i32;
    same + 3 * (same == 3) as i32
        + 3 * (x == y && y == z) as i32
        + (x == y) as i32
        + (y == z) as i32
}

// Estimate a phase from the entire image. Penalize systematic color shifts.
fn align(src: &[u8], tab: &[Cell]) -> [u8; 3] {
    let mut hist = [0i32; 1000];
    let mut n = 0i64;
    for i in (0..src.len() / 3).step_by((src.len() / 3).div_ceil(16_384)) {
        let p = px(src, 3 * i);
        if p.iter().all(|v| (6..=249).contains(v)) {
            hist[cell(src, 3 * i)] += 1;
            n += 1;
        }
    }
    if n < 1024 {
        return [0; 3];
    }
    // Shifting all three axes by five exchanges the two phases.
    let mut best = i64::MAX;
    let mut phase = [0; 3];
    for a in 0..10 {
        for b in 0..5 {
            for c in 0..10 {
                let mut drift = [0i64; 3];
                let mut sum = 0i64;
                for (i, &count) in hist.iter().enumerate() {
                    if count == 0 {
                        continue;
                    }
                    let j = (i / 100 + a) % 10 * 100 + (i / 10 + b) % 10 * 10 + (i + c) % 10;
                    let e = tab[j].first;
                    let [r, g, z] = e.map(i64::from);
                    let y = (77 * r + 150 * g + 29 * z + 32) >> 6;
                    sum += i64::from(count)
                        * (3 * (r * r + g * g + z * z)
                            + y * y / 2
                            + (r - z).pow(2)
                            + (2 * g - r - z).pow(2) / 4);
                    for k in 0..3 {
                        drift[k] += i64::from(count) * i64::from(e[k]);
                    }
                }
                // Keep the neutral lattice unless it predicts a visible color cast.
                if a == 0 && b == 0 && c == 0 && drift.iter().all(|e| e.abs() * 4 <= n) {
                    return [0; 3];
                }
                let value = sum * n
                    + 6 * drift.iter().map(|e| e * e).sum::<i64>()
                    + if a == 0 && b == 0 && c == 0 { 0 } else { n * n };
                if value < best {
                    phase = [a as u8, b as u8, c as u8];
                    best = value;
                }
            }
        }
    }
    phase
}

fn quantize(src: &[u8], w: usize, base: &[Cell], choices: &[Choice]) -> Option<Vec<u8>> {
    let mut dst = buffer(src.len())?;
    let [r, g, b] = align(src, base).map(usize::from);
    let mut tab = buffer::<Cell>(base.len())?;
    for (i, entry) in tab.iter_mut().enumerate() {
        *entry = base[(i / 100 + r) % 10 * 100 + (i / 10 + g) % 10 * 10 + (i + b) % 10];
    }
    let stride = w * 3;
    let len = src.len();
    for i in (0..len).step_by(3) {
        let e = tab[cell(src, i)].first;
        for k in 0..3 {
            dst[i + k] = (src[i + k] as i16 + e[k]).clamp(0, 255) as u8;
        }
    }
    // Sweep in both directions to avoid favoring left and upper neighbors.
    for pass in 0..2 {
        for idx in 0..len / 3 {
            let i = if pass == 0 {
                idx * 3
            } else {
                len - idx * 3 - 3
            };
            let p = px(src, i);
            let c = tab[cell(src, i)];
            let a = if i % stride > 0 { i - 3 } else { i };
            let b = if i >= stride { i - stride } else { i };
            let d = if i % stride + 3 < stride { i + 3 } else { i };
            let f = if i + stride < len { i + stride } else { i };
            // Keep all equal connected source neighbors on the same phase.
            if (a != i && px(src, a) == p)
                || (b != i && px(src, b) == p)
                || (d != i && px(src, d) == p)
                || (f != i && px(src, f) == p)
            {
                continue;
            }
            let va = px(&dst, a);
            let vb = px(&dst, b);
            let vd = px(&dst, d);
            let vf = px(&dst, f);
            let err = [0, 1, 2].map(|k| {
                va[k] + vb[k] + vd[k] + vf[k]
                    - src[a + k] as i16
                    - src[b + k] as i16
                    - src[d + k] as i16
                    - src[f + k] as i16
            });
            let mut best = i32::MAX;
            let mut winner = p;
            for x in &choices[c.start as usize..(c.start + c.n) as usize] {
                let q = [0, 1, 2].map(|k| p[k] + x.e[k]);
                let bonus = benefit(q, va) + benefit(q, vb) + benefit(q, vd) + benefit(q, vf);
                let dot = x.e[0] * err[0] + x.e[1] * err[1] + x.e[2] * err[2];
                // Correlated errors preserve gradients; matching channel deltas
                // make repeated residuals cheaper for Sub and Paeth.
                let cost = 2 * x.cost - i32::from(dot) - 20 * bonus;
                if cost < best {
                    best = cost;
                    winner = q;
                }
            }
            for k in 0..3 {
                dst[i + k] = winner[k].clamp(0, 255) as u8;
            }
        }
    }
    Some(dst)
}

// The small preview operates on four concatenated 4-row strips. The final
// check samples four 12-row strips in place, retaining their true upper rows.
fn price(data: &[u8], w: usize, h: usize, strips: usize, rows: usize) -> Option<usize> {
    let stride = w * 3;
    let mut c = Compressor::try_new(CompressionLvl::new(1).ok()?)?;
    let len = (stride + 1) * rows * strips;
    let mut filtered = buffer::<u8>(len)?;
    let mut scratch = buffer::<u8>(c.zlib_compress_bound(len))?;
    let mut best = usize::MAX;
    for filter in [1, 4] {
        filtered.clear();
        for i in 0..strips {
            let y = i * (h - rows) / 3;
            crate::png_rate::filtered_rows_into(
                data,
                &[],
                stride,
                3,
                y..y + rows,
                filter,
                &mut scratch,
            );
            filtered.extend_from_slice(&scratch);
        }
        scratch.resize(c.zlib_compress_bound(len), 0);
        best = best.min(c.zlib_compress(&filtered, &mut scratch).ok()?);
    }
    Some(best)
}

fn sample(data: &[u8], w: usize, h: usize) -> Option<Vec<u8>> {
    let mut out = buffer(16 * w * 3)?;
    for (i, strip) in out.chunks_exact_mut(4 * w * 3).enumerate() {
        let start = (i * (h - 4) / 3) * w * 3;
        strip.copy_from_slice(&data[start..start + 4 * w * 3]);
    }
    Some(out)
}

pub(super) fn try_twin(
    reference: &Reference,
    analysis: &Analysis,
    old: &RgbImage,
    limits: Limits,
) -> Option<(RgbImage, Score)> {
    let (width, height) = old.dimensions();
    let (w, h) = (width as usize, height as usize);
    let src = reference.pixels.as_raw();
    if reference.alpha.is_some()
        || !(128..=4096).contains(&w)
        || h < 128
        || !(131_072..=1_048_576).contains(&(w * h))
        || super::has_flat_runs(src, w)
        || super::grid::has_ramp(&reference.pixels)
    {
        return None;
    }
    let (cells, choices) = table()?;
    // Reject weak candidates before allocating a second full RGB plane.
    {
        let trial = quantize(&sample(src, w, h)?, w, &cells, &choices)?;
        if price(&trial, w, 16, 1, 16)? * 100
            > price(&sample(old.as_raw(), w, h)?, w, 16, 1, 16)? * 98
        {
            return None;
        }
    }
    let out = quantize(src, w, &cells, &choices)?;
    if price(&out, w, h, 4, 12)? * 100 > price(old.as_raw(), w, h, 4, 12)? * 98 {
        return None;
    }
    let out = RgbImage::from_raw(width, height, out)?;
    let score = analysis.score_with_limits(&out, limits).ok()??;
    limits.accepts(&score).then_some((out, score))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_residue_has_a_bounded_nearest_choice() {
        let (cells, choices) = table().unwrap();
        assert_eq!(choices.len(), 2 * 13usize.pow(3));
        for cell in cells {
            let range = &choices[cell.start as usize..(cell.start + cell.n) as usize];
            assert_eq!(range.iter().min_by_key(|q| q.cost).unwrap().e, cell.first);
            assert!(range.iter().all(|x| x.e.iter().all(|v| v.abs() <= 6)));
        }
    }

    #[test]
    fn sweeps_preserve_equal_neighbors_and_bound_channels() {
        let (cells, choices) = table().unwrap();
        let w = 129;
        let mut seed = 13u32;
        let mut src = vec![0u8; w * 131 * 3];
        for v in &mut src {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            *v = (seed >> 24) as u8;
        }
        for i in (0..src.len() - 3 * w).step_by(33) {
            src.copy_within(i..i + 3, i + 3 * w);
            src.copy_within(i..i + 3, i + 3);
        }
        let dst = quantize(&src, w, &cells, &choices).unwrap();
        assert_ne!(src, dst);
        assert!(src.iter().zip(&dst).all(|(a, b)| a.abs_diff(*b) <= 6));
        for i in (0..src.len()).step_by(3) {
            for j in [i + 3, i + w * 3] {
                if j < src.len() && (j != i + 3 || j % (w * 3) != 0) && px(&src, i) == px(&src, j) {
                    assert_eq!(px(&dst, i), px(&dst, j));
                }
            }
        }
    }
}
