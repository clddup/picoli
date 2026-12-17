//! Two RGB lattices offset by half a cell. Use a bounded local search only on
//! opaque photos whose existing step-8 trial already passes quality checks.
use crate::{
    Error, Reference,
    analysis::{Analysis, Score},
    optimize::{Candidate, Parameters},
    palette,
    png_encode::lattice,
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

fn table<const N: usize>() -> Option<(Vec<Cell>, Vec<Choice>)> {
    let mut tab = buffer::<Cell>(N * N * N)?;
    // Each phase contributes all 13^3 displacements in [-6, 6]^3 once.
    let mut choices = Vec::new();
    choices.try_reserve_exact(2 * 13usize.pow(3)).ok()?;
    for (i, cell) in tab.iter_mut().enumerate() {
        let s = [i / (N * N), i / N % N, i % N].map(|v| v as i32);
        let mut best = i32::MAX;
        cell.start = choices.len() as u16;
        for off in [0, (N / 2) as i32] {
            let lo = s.map(|v| if v < off { off - N as i32 - v } else { off - v });
            for m in 0..8 {
                let e = [0, 1, 2].map(|k| lo[k] + ((m >> k) & 1) * N as i32);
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
fn cell<const N: usize>(src: &[u8], i: usize) -> usize {
    (src[i] % N as u8) as usize * N * N
        + (src[i + 1] % N as u8) as usize * N
        + (src[i + 2] % N as u8) as usize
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

fn shifted<const N: usize>(i: usize, [a, b, c]: [usize; 3]) -> usize {
    (i / (N * N) + a) % N * N * N + (i / N + b) % N * N + (i + c) % N
}

// Estimate a phase from the entire image. Penalize systematic color shifts.
fn align<const N: usize>(src: &[u8], tab: &[Cell]) -> [usize; 3] {
    let mut counts = [[[0i32; N]; N]; N];
    let hist = counts.as_flattened_mut().as_flattened_mut();
    let mut n = 0i64;
    for i in (0..src.len() / 3).step_by((src.len() / 3).div_ceil(16_384)) {
        let p = px(src, 3 * i);
        if p.iter().all(|v| (6..=249).contains(v)) {
            hist[cell::<N>(src, 3 * i)] += 1;
            n += 1;
        }
    }
    if n < 1024 {
        return [0; 3];
    }
    // A half-cell shift along all three axes exchanges the two phases.
    let mut best = i64::MAX;
    let mut phase = [0; 3];
    for index in 0..N * N * N / 2 {
        let offset = [index / (N * N / 2), index / N % (N / 2), index % N];
        let mut drift = [0i64; 3];
        let mut sum = 0i64;
        for (i, &count) in hist.iter().enumerate() {
            if count == 0 {
                continue;
            }
            let j = shifted::<N>(i, offset);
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
        if index == 0 && drift.iter().all(|e| e.abs() * 4 <= n) {
            return [0; 3];
        }
        let value = sum * n
            + 6 * drift.iter().map(|e| e * e).sum::<i64>()
            + if index == 0 { 0 } else { n * n };
        if value < best {
            phase = offset;
            best = value;
        }
    }
    phase
}

fn quantize<const N: usize>(
    src: &[u8],
    w: usize,
    base: &[Cell],
    choices: &[Choice],
) -> Option<Vec<u8>> {
    let mut dst = buffer(src.len())?;
    let offset = align::<N>(src, base);
    let mut tab = buffer::<Cell>(base.len())?;
    for (i, entry) in tab.iter_mut().enumerate() {
        *entry = base[shifted::<N>(i, offset)];
    }
    let stride = w * 3;
    let len = src.len();
    for i in (0..len).step_by(3) {
        let e = tab[cell::<N>(src, i)].first;
        for k in 0..3 {
            dst[i + k] = (src[i + k] as i16 + e[k]).clamp(0, 255) as u8;
        }
    }
    // Wider cells have fewer legal choices. A single forward sweep
    // uses all four neighbors, including the provisional right/lower ones.
    let passes = if N == 12 { 1 } else { 2 };
    for pass in 0..passes {
        for idx in 0..len / 3 {
            let i = if pass == 0 {
                idx * 3
            } else {
                len - idx * 3 - 3
            };
            let c = tab[cell::<N>(src, i)];
            improve_pixel::<N>(src, &mut dst, i, stride, c, choices);
        }
    }
    Some(dst)
}

fn improve_pixel<const N: usize>(
    src: &[u8],
    dst: &mut [u8],
    i: usize,
    stride: usize,
    c: Cell,
    choices: &[Choice],
) {
    let p = px(src, i);
    let len = src.len();
    let a = if i.is_multiple_of(stride) { i } else { i - 3 };
    let b = if i >= stride { i - stride } else { i };
    let d = if i % stride + 3 < stride { i + 3 } else { i };
    let f = if i + stride < len { i + stride } else { i };
    // Keep all equal connected source neighbors on the same phase.
    if (a != i && px(src, a) == p)
        || (b != i && px(src, b) == p)
        || (d != i && px(src, d) == p)
        || (f != i && px(src, f) == p)
    {
        return;
    }
    let [va, vb, vd, vf] = [a, b, d, f].map(|j| px(dst, j));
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
        let (correlation, reward) = if N == 12 { (3, 40) } else { (1, 20) };
        let cost = 2 * x.cost - correlation * i32::from(dot) - reward * bonus;
        if cost < best {
            best = cost;
            winner = q;
        }
    }
    for k in 0..3 {
        dst[i + k] = winner[k].clamp(0, 255) as u8;
    }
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
) -> Result<Option<Candidate>, Error> {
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
        return Ok(None);
    }
    // Only spend the extra error budget at default or higher strength.
    // Keep the original lattice for tight budgets or a rejected wider grid.
    if limits.pixel >= crate::quality::Strength::default().limits().pixel
        && analysis.memory_budget_bytes >= crate::resources::DEFAULT_MEMORY_BYTES
        && let Some((trial, score)) = attempt::<12>(reference, analysis, old, limits)?
    {
        let (data, zlib_bytes) = lattice::encode(&trial)?;
        return Ok(Some(Candidate {
            id: "png-twin-lattice-12-direct-packed".into(),
            parameters: Parameters::PngDeflatePacked {
                policy: lattice::POLICY,
                zlib_bytes,
            },
            bytes: data.len(),
            data,
            score,
        }));
    }
    let Some((trial, score)) = attempt::<10>(reference, analysis, old, limits)? else {
        return Ok(None);
    };
    let (data, filter) = palette::encode_truecolor(reference, &trial)?;
    Ok(Some(Candidate {
        id: "png-twin-lattice".into(),
        parameters: Parameters::PngTwinLattice { filter },
        bytes: data.len(),
        data,
        score,
    }))
}

fn attempt<const N: usize>(
    reference: &Reference,
    analysis: &Analysis,
    old: &RgbImage,
    limits: Limits,
) -> Result<Option<(RgbImage, Score)>, Error> {
    let Some(out) = trial::<N>(reference.pixels.as_raw(), old) else {
        return Ok(None);
    };
    let Some(score) = analysis.score_with_limits(&out, limits)? else {
        return Ok(None);
    };
    Ok(limits.accepts(&score).then_some((out, score)))
}

fn trial<const N: usize>(src: &[u8], old: &RgbImage) -> Option<RgbImage> {
    let (width, height) = old.dimensions();
    let (w, h) = (width as usize, height as usize);
    let (cells, choices) = table::<N>()?;
    // Reject weak candidates before allocating a second full RGB plane.
    {
        let trial = quantize::<N>(&sample(src, w, h)?, w, &cells, &choices)?;
        if price(&trial, w, 16, 1, 16)? * 100
            > price(&sample(old.as_raw(), w, h)?, w, 16, 1, 16)? * 98
        {
            return None;
        }
    }
    let out = quantize::<N>(src, w, &cells, &choices)?;
    if price(&out, w, h, 4, 12)? * 100 > price(old.as_raw(), w, h, 4, 12)? * 98 {
        return None;
    }
    RgbImage::from_raw(width, height, out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direct_lattice_respects_memory_and_full_resolution_limits() {
        let mut seed = 37u32;
        let reference = Reference {
            pixels: RgbImage::from_fn(512, 256, |_, _| {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                let [_, r, g, b] = seed.to_le_bytes();
                image::Rgb([r, g, b])
            }),
            alpha: None,
            source_format: "png",
            jpeg_metadata: Default::default(),
        };
        // Use an unquantized control so the rate gate admits both grids.
        let run = |budget, limits| {
            let analysis = Analysis::for_reference(&reference, budget).unwrap();
            try_twin(&reference, &analysis, &reference.pixels, limits)
                .unwrap()
                .unwrap()
        };
        let budget = crate::resources::DEFAULT_MEMORY_BYTES;
        let limits = crate::quality::Strength::new(100).unwrap().limits();
        let packed = run(budget, limits);
        assert!(matches!(
            packed.parameters,
            Parameters::PngDeflatePacked { .. }
        ));
        let fallback = run(budget / 2, limits);
        assert!(matches!(
            fallback.parameters,
            Parameters::PngTwinLattice { .. }
        ));
        assert!(fallback.score.worst_tile_error < packed.score.worst_tile_error);
        let tighter = Limits {
            tile: fallback.score.worst_tile_error,
            ..limits
        };
        assert_eq!(run(budget, tighter).data, fallback.data);
    }

    #[test]
    fn every_residue_has_a_bounded_nearest_choice() {
        check_table::<10>();
        check_table::<12>();
    }

    fn check_table<const N: usize>() {
        let (cells, choices) = table::<N>().unwrap();
        assert_eq!(choices.len(), 2 * 13usize.pow(3));
        for cell in cells {
            let range = &choices[cell.start as usize..(cell.start + cell.n) as usize];
            assert_eq!(range.iter().min_by_key(|q| q.cost).unwrap().e, cell.first);
            assert!(range.iter().all(|x| x.e.iter().all(|v| v.abs() <= 6)));
        }
    }

    #[test]
    fn sweeps_preserve_equal_neighbors_and_bound_channels() {
        check_sweeps::<10>();
        check_sweeps::<12>();
    }

    fn check_sweeps<const N: usize>() {
        let (cells, choices) = table::<N>().unwrap();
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
        let dst = quantize::<N>(&src, w, &cells, &choices).unwrap();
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
