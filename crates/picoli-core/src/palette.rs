//! Content-weighted palette training and spatially coherent pixel assignment.
use crate::{
    Error, Reference,
    analysis::{Analysis, color, distance},
};
use image::RgbImage;

#[derive(Clone)]
struct Bin {
    rgb: [u8; 3],
    value: [i32; 3],
    weight: u64,
    seed_weight: u64,
}

fn key(rgb: [u8; 3]) -> usize {
    ((usize::from(rgb[0]) >> 3) << 10)
        | ((usize::from(rgb[1]) >> 3) << 5)
        | (usize::from(rgb[2]) >> 3)
}

// Detect dense low-contrast detail using at most 4096 samples. This deliberately
// examines pixels, not filenames or document identity, and leaves real Alpha on
// its existing path. Jitter avoids aliasing periodic lines on power-of-two pages.
fn light_detail(reference: &Reference, analysis: &Analysis) -> bool {
    if reference.alpha.is_some() {
        return false;
    }
    let width = reference.pixels.width() as usize;
    let pixels = analysis.colors.len();
    let raw = reference.pixels.as_raw();
    let bright = |i: usize| {
        let p = i * 3;
        let low = raw[p].min(raw[p + 1]).min(raw[p + 2]);
        let high = raw[p].max(raw[p + 1]).max(raw[p + 2]);
        low >= 208 && high - low <= 48
    };
    let (mut samples, mut lights, mut faint, mut flat) = (0usize, 0usize, 0usize, 0usize);
    let stride = pixels.div_ceil(4096).max(1);
    let mut jitter = 0x5049434fu32;
    for start in (0..pixels).step_by(stride) {
        jitter ^= jitter << 13;
        jitter ^= jitter >> 17;
        jitter ^= jitter << 5;
        let i = start + jitter as usize % stride.min(pixels - start);
        samples += 1;
        if !bright(i) {
            continue;
        }
        lights += 1;
        let p = i * 3;
        if !i.is_multiple_of(width)
            && i >= width
            && raw[p..p + 3] == raw[p - 3..p]
            && raw[p..p + 3] == raw[p - width * 3..p - width * 3 + 3]
        {
            flat += 1;
        }
        let y = analysis.colors.at(i)[0];
        let mut detail = false;
        if !i.is_multiple_of(width) && bright(i - 1) {
            detail |= (2..=16).contains(&(y - analysis.colors.at(i - 1)[0]).abs());
        }
        if i >= width && bright(i - width) {
            detail |= (2..=16).contains(&(y - analysis.colors.at(i - width)[0]).abs());
        }
        faint += usize::from(detail);
    }
    samples > 0 && lights * 2 >= samples && faint * 20 >= samples && flat * 5 >= samples
}

fn training_key(rgb: [u8; 3], protect: bool) -> usize {
    if protect && rgb.iter().all(|&channel| channel >= 224) {
        {
            let [y, co, cg] = color(rgb);
            let d = 255 - y;
            let band = if d <= 2 {
                0
            } else if d <= 7 {
                1
            } else if d <= 15 {
                2
            } else {
                3
            };
            32768 + band * 9 + ((co + 48) as usize / 32) * 3 + ((cg + 48) as usize / 32)
        }
    } else {
        key(rgb)
    }
}

pub(crate) struct Histogram {
    bins: Vec<Bin>,
    seen: Vec<u16>,
    cache_has_reuse: bool,
    seeds_256: std::sync::OnceLock<Vec<[u8; 3]>>,
    protect_light_detail: bool,
}

impl Histogram {
    pub(crate) fn protects_light_detail(&self) -> bool {
        self.protect_light_detail
    }

    pub(crate) fn bin_count(&self) -> usize {
        self.bins.len()
    }

    pub(crate) fn new(reference: &Reference, analysis: &Analysis) -> Self {
        let protect_light_detail = light_detail(reference, analysis);
        let mut buckets = vec![[0u64; 4]; 32768 + if protect_light_detail { 36 } else { 0 }];
        let mut seen = Vec::new();
        let mut visited = vec![false; 32768];
        let raw = reference.pixels.as_raw();
        let alpha = reference.alpha.as_ref().map(|a| a.as_raw().as_slice());
        for (i, &w) in analysis.weights.iter().enumerate() {
            let px = i * 3;
            let rgb = [raw[px], raw[px + 1], raw[px + 2]];
            let k = key(rgb);
            if !visited[k] {
                visited[k] = true;
                seen.push(k as u16);
            }
            let protect_weight =
                if protect_light_detail && w <= 2 && rgb.iter().all(|&channel| channel >= 224) {
                    4
                } else {
                    1
                };
            let weight = u64::from(w) * alpha.map_or(1, |a| u64::from(a[i])) * protect_weight;
            let bucket = &mut buckets[training_key(rgb, protect_light_detail && w <= 2)];
            bucket[3] += weight;
            bucket[0] += u64::from(rgb[0]) * weight;
            bucket[1] += u64::from(rgb[1]) * weight;
            bucket[2] += u64::from(rgb[2]) * weight;
        }
        let bins = buckets
            .into_iter()
            .filter(|b| b[3] != 0)
            .map(|b| {
                let rgb = std::array::from_fn(|c| ((b[c] + b[3] / 2) / b[3]) as u8);
                Bin {
                    rgb,
                    value: color(rgb),
                    weight: b[3],
                    seed_weight: b[3].isqrt().max(1),
                }
            })
            .collect();
        let cache_has_reuse = reference.alpha.is_none() && cache_has_reuse(reference);
        Self {
            bins,
            seen,
            cache_has_reuse,
            seeds_256: std::sync::OnceLock::new(),
            protect_light_detail,
        }
    }
}

pub(crate) fn train(reference: &Reference, analysis: &Analysis, count: usize) -> Vec<[u8; 3]> {
    let hist = Histogram::new(reference, analysis);
    train_from_histogram(&hist, count)
}

fn farthest_seeds(bins: &[Bin], count: usize) -> Vec<[u8; 3]> {
    // Deterministic farthest-point seeds with tempered population weighting.
    // Pure population medians can spend all small-palette slots on neutrals and
    // merge rare saturated colors (e.g. a red stamp) into the background.
    let first = bins
        .iter()
        .enumerate()
        .max_by_key(|&(i, bin)| (bin.weight, std::cmp::Reverse(i)))
        .map_or(0, |(i, _)| i);
    let mut palette = vec![bins[first].rgb];
    let mut nearest = vec![u64::MAX; bins.len()];
    while palette.len() < count.min(bins.len()) {
        let last = color(palette[palette.len() - 1]);
        for (bin, error) in bins.iter().zip(&mut nearest) {
            *error = (*error).min(distance(bin.value, last));
        }
        let next = bins
            .iter()
            .enumerate()
            .max_by_key(|&(i, bin)| (nearest[i] * bin.seed_weight, std::cmp::Reverse(i)))
            .map_or(0, |(i, _)| i);
        if nearest[next] == 0 {
            break;
        }
        palette.push(bins[next].rgb);
    }
    palette
}

pub(crate) fn train_from_histogram(hist: &Histogram, count: usize) -> Vec<[u8; 3]> {
    let bins = &hist.bins;
    if bins.is_empty() {
        return vec![[0, 0, 0]];
    }
    // The farthest-point sequence does not depend on the requested final count.
    // Production probes 256 first; reuse its seed prefix, never its refined colors.
    let mut palette = if count == 256 {
        hist.seeds_256
            .get_or_init(|| farthest_seeds(bins, count))
            .clone()
    } else if let Some(seeds) = hist
        .seeds_256
        .get()
        .filter(|seeds| seeds.len() >= count.min(bins.len()).max(1))
    {
        seeds[..count.min(bins.len()).max(1)].to_vec()
    } else {
        farthest_seeds(bins, count)
    };
    // Refine on the weighted histogram, not on every pixel for every iteration.
    for _ in 0..5 {
        let values: Vec<_> = palette.iter().copied().map(color).collect();
        let mut sums = vec![[0u64; 4]; palette.len()];
        for bin in bins {
            let chosen = values
                .iter()
                .enumerate()
                .min_by_key(|&(i, &v)| (distance(v, bin.value), i))
                .map_or(0, |(i, _)| i);
            let sum = &mut sums[chosen];
            for (c, channel) in sum[..3].iter_mut().enumerate() {
                *channel += u64::from(bin.rgb[c]) * bin.weight;
            }
            sum[3] += bin.weight;
        }
        let mut changed = false;
        for (center, sum) in palette.iter_mut().zip(sums) {
            if sum[3] > 0 {
                let new = std::array::from_fn(|c| ((sum[c] + sum[3] / 2) / sum[3]) as u8);
                changed |= *center != new;
                *center = new;
            }
        }
        if !changed {
            break;
        }
    }
    palette.sort_unstable();
    palette.dedup();
    palette
}

/// Bounded per-cell candidate masks, reused for every coherence trial.
/// Exact mode retains every color that can be nearest anywhere in the cell.
/// These integer interval bounds are independent of upstream VP-tree code.
pub(crate) struct Mapper<'a> {
    palette: &'a [[u8; 3]],
    values: Vec<[i32; 3]>,
    masks: Vec<[u64; 4]>,
    cell_cands: Vec<[i16; 4]>,
    cell_idxs: Vec<u8>,
    cell_ranges: Vec<(u32, u32)>,
    // For non-exact mode (`cell_two_nearest`), each cell has at most two
    // candidates; storing them directly avoids 256-bit mask loops.
    two_nearest: Vec<[u8; 2]>,
    // Direct-mapped, bounded cache of exact RGB nearest colors and distance (`u64`:
    // `(rgb24 << 40) | (1 << 39) | (dist << 8) | idx`; 0 means empty).
    // Transparent inputs keep the original all-candidate path to preserve alpha ties.
    nearest_cache: Vec<u64>,
    scratch_err: Vec<u32>,
    scratch_res: Vec<i32>,
    bounded_neighbors: bool,
    captured_tiles: Vec<(u64, u64)>,
    neighbor_ceiling: [u64; 9],
}

fn cache_has_reuse(reference: &Reference) -> bool {
    let count = reference.pixels.width() as usize * reference.pixels.height() as usize;
    let stride = count.div_ceil(4096).max(1);
    let mut keys = vec![u32::MAX; 65536];
    let (mut hits, mut samples) = (0usize, 0usize);
    for p in reference.pixels.pixels().step_by(stride) {
        let key = u32::from(p[0]) << 16 | u32::from(p[1]) << 8 | u32::from(p[2]);
        let slot = (key.wrapping_mul(0x9e3779b1) >> 16) as usize;
        hits += usize::from(keys[slot] == key);
        samples += 1;
        keys[slot] = key;
    }
    samples > 0 && hits * 4 >= samples
}

impl<'a> Mapper<'a> {
    pub(crate) fn take_refit_tiles(&mut self) -> Vec<(u64, u64)> {
        std::mem::take(&mut self.captured_tiles)
    }
    // Bound only optional neighbor substitutions, never exclude the nearest
    // color. Existing global and tile scoring remains authoritative.
    pub(crate) fn set_neighbor_ceiling(&mut self, local_limit: f64) {
        self.neighbor_ceiling = std::array::from_fn(|i| local_limit as u64 / i.max(1) as u64);
    }

    pub(crate) fn new(reference: &Reference, palette: &'a [[u8; 3]], exact: bool) -> Self {
        let mut seen = Vec::new();
        let mut visited = vec![false; 32768];
        for pixel in reference.pixels.pixels() {
            let k = key(pixel.0);
            if !visited[k] {
                visited[k] = true;
                seen.push(k as u16);
            }
        }
        let reuse = exact && reference.alpha.is_none() && cache_has_reuse(reference);
        Self::from_seen(&seen, palette, exact, reuse)
    }

    pub(crate) fn with_histogram(
        reference: &Reference,
        hist: &Histogram,
        palette: &'a [[u8; 3]],
        exact: bool,
    ) -> Self {
        // A fine light cube has a bounded color domain even when the short
        // reuse sample is cold. Keep the bounded cache for its single mapping pass.
        let reuse = exact
            && reference.alpha.is_none()
            && (hist.cache_has_reuse || hist.protect_light_detail);
        let mut mapper = Self::from_seen(&hist.seen, palette, exact, reuse);
        mapper.bounded_neighbors = exact && hist.protect_light_detail;
        mapper
    }

    fn from_seen(seen: &[u16], palette: &'a [[u8; 3]], exact: bool, reuse: bool) -> Self {
        let values: Vec<_> = palette.iter().copied().map(color).collect();
        let mut masks = if exact {
            vec![[0u64; 4]; 32768]
        } else {
            Vec::new()
        };
        let mut cell_cands = Vec::new();
        let mut cell_idxs = Vec::new();
        let mut cell_ranges = if exact {
            vec![(0u32, 0u32); 32768]
        } else {
            Vec::new()
        };
        let mut two_nearest = if exact {
            Vec::new()
        } else {
            vec![[0u8; 2]; 32768]
        };
        for &k16 in seen {
            let k = usize::from(k16);
            let low = [
                ((k >> 10) & 31) as i32 * 8,
                ((k >> 5) & 31) as i32 * 8,
                (k & 31) as i32 * 8,
            ];
            if exact {
                // An RGB cube maps into this enclosing [2Y, Co, Cg] box.
                // A color whose minimum distance exceeds another color's
                // maximum distance cannot win for any pixel in the cube.
                let [r, g, b] = low;
                let minimum = [
                    2 * ((77 * r + 150 * g + 29 * b) >> 8),
                    r - b - 7,
                    g - ((r + b + 14) >> 1),
                ];
                let maximum = [minimum[0] + 14, r - b + 7, g + 7 - ((r + b) >> 1)];
                let mut bounds = [(0u64, 0u64); 256];
                let mut upper = u64::MAX;
                for (i, &[y, co, cg]) in values.iter().enumerate() {
                    let mut near = 0u64;
                    let mut far = 0u64;
                    for (c, lo, hi) in [2 * y, co, cg]
                        .into_iter()
                        .zip(minimum)
                        .zip(maximum)
                        .map(|((c, lo), hi)| (c, lo, hi))
                    {
                        let d = if c < lo {
                            lo - c
                        } else if c > hi {
                            c - hi
                        } else {
                            0
                        };
                        near += (i64::from(d) * i64::from(d)) as u64;
                        let d = (c - lo).abs().max((c - hi).abs());
                        far += (i64::from(d) * i64::from(d)) as u64;
                    }
                    bounds[i] = (near, far);
                    upper = upper.min(far);
                }
                let start = cell_cands.len() as u32;
                for (i, &(lower, _)) in bounds[..values.len()].iter().enumerate() {
                    if lower <= upper {
                        masks[k][i / 64] |= 1 << (i % 64);
                        let [y, co, cg] = values[i];
                        cell_cands.push([(2 * y) as i16, co as i16, cg as i16, 0]);
                        cell_idxs.push(i as u8);
                    }
                }
                cell_ranges[k] = (start, cell_cands.len() as u32);
            } else {
                let representative = color(low.map(|c| (c + 4) as u8));
                let mut best = [(u64::MAX, 0usize); 2];
                for (i, &v) in values.iter().enumerate() {
                    let entry = (distance(v, representative), i);
                    if entry < best[0] {
                        best[1] = best[0];
                        best[0] = entry;
                    } else if entry < best[1] {
                        best[1] = entry;
                    }
                }
                two_nearest[k] = [best[0].1 as u8, best[1].1 as u8];
            }
        }
        Self {
            palette,
            values,
            masks,
            cell_cands,
            cell_idxs,
            cell_ranges,
            two_nearest,
            nearest_cache: if reuse { vec![0u64; 65536] } else { Vec::new() },
            scratch_err: Vec::new(),
            scratch_res: Vec::new(),
            bounded_neighbors: false,
            captured_tiles: Vec::new(),
            neighbor_ceiling: std::array::from_fn(|i| 256 / i.max(1) as u64),
        }
    }

    #[inline]
    fn nearest_with_dist(&mut self, rgb: [u8; 3], value: [i32; 3], k: usize) -> (u8, u64) {
        let rgb_key = u32::from(rgb[0]) << 16 | u32::from(rgb[1]) << 8 | u32::from(rgb[2]);
        let tag = (u64::from(rgb_key) << 1) | 1;
        let slot = (rgb_key.wrapping_mul(0x9e3779b1) >> 16) as usize;
        let entry = self.nearest_cache[slot];
        if (entry >> 39) == tag {
            return ((entry & 0xff) as u8, (entry >> 8) & 0x00ff_ffff);
        }
        let (nearest, dist) = self.nearest_uncached_cell(value, k);
        self.nearest_cache[slot] = (tag << 39) | (dist << 8) | u64::from(nearest);
        (nearest, dist)
    }

    fn nearest(&mut self, rgb: [u8; 3], value: [i32; 3], mask: [u64; 4]) -> u8 {
        let rgb_key = u32::from(rgb[0]) << 16 | u32::from(rgb[1]) << 8 | u32::from(rgb[2]);
        let tag = (u64::from(rgb_key) << 1) | 1;
        let slot = (rgb_key.wrapping_mul(0x9e3779b1) >> 16) as usize;
        let entry = self.nearest_cache[slot];
        if (entry >> 39) == tag {
            return (entry & 0xff) as u8;
        }
        let nearest = self.nearest_uncached(value, mask);
        let dist = distance(self.values[usize::from(nearest)], value);
        self.nearest_cache[slot] = (tag << 39) | (dist << 8) | u64::from(nearest);
        nearest
    }

    fn nearest_uncached_cell(&self, value: [i32; 3], k: usize) -> (u8, u64) {
        let (start, end) = self.cell_ranges[k];
        if start < end {
            let range = start as usize..end as usize;
            return nearest_uncached_cands(
                value,
                &self.cell_cands[range.clone()],
                &self.cell_idxs[range],
            );
        }
        let mut best = (u64::MAX, 0u8);
        for (index, &v) in self.values.iter().enumerate() {
            best = best.min((distance(v, value), index as u8));
        }
        (best.1, best.0)
    }

    fn nearest_uncached(&self, value: [i32; 3], mask: [u64; 4]) -> u8 {
        let mut best = (u64::MAX, 0u8);
        for (word, mut bits) in mask.into_iter().enumerate() {
            while bits != 0 {
                let bit = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                let index = (word * 64 + bit) as u8;
                best = best.min((distance(self.values[usize::from(index)], value), index));
            }
        }
        best.1
    }

    pub(crate) fn map(
        &mut self,
        reference: &Reference,
        analysis: &Analysis,
        coherence: u32,
    ) -> (Vec<u8>, RgbImage) {
        let (indices, rgb) = self
            .map_impl(
                reference,
                analysis,
                coherence,
                None,
                true,
                false,
                |_, _, _| true,
            )
            .expect("unbounded mapping cannot reject a pixel");
        (indices, rgb.expect("rgb requested"))
    }

    pub(crate) fn map_transparent_scored(
        &mut self,
        reference: &Reference,
        analysis: &Analysis,
        coherence: u32,
        limits: crate::quality::Limits,
    ) -> Option<(Vec<u8>, RgbImage, crate::analysis::Score)> {
        let alpha = reference.alpha.as_ref()?;
        let mut scorer =
            crate::analysis::transparent::TransparentScorer::new(analysis, alpha, Some(limits));
        let (indices, rgb) = self.map_impl(
            reference,
            analysis,
            coherence,
            None,
            true,
            true,
            |_, _, px| scorer.push_rgb(px),
        )?;
        let score = scorer.finish()?;
        Some((indices, rgb.expect("rgb requested"), score))
    }

    #[cfg(test)]
    pub(crate) fn map_scored(
        &mut self,
        reference: &Reference,
        analysis: &Analysis,
        coherence: u32,
        context: &crate::analysis::opaque::OpaqueContext<'_>,
    ) -> Option<(Vec<u8>, RgbImage, crate::analysis::Score)> {
        debug_assert!(reference.alpha.is_none());
        self.captured_tiles.clear();
        let mut scorer = context.start();
        let (indices, rgb) = self.map_impl(
            reference,
            analysis,
            coherence,
            None,
            true,
            true,
            |i, value, _| scorer.push(i, value),
        )?;
        Some((indices, rgb.expect("rgb requested"), scorer.finish()))
    }

    #[cfg(test)]
    pub(crate) fn map_scored_indices(
        &mut self,
        reference: &Reference,
        analysis: &Analysis,
        coherence: u32,
        nearest_indices: Option<&[u8]>,
        context: &crate::analysis::opaque::OpaqueContext<'_>,
    ) -> Option<(Vec<u8>, crate::analysis::Score)> {
        let cached = nearest_indices.map(|indices| (indices, &[][..]));
        let (indices, _, score) =
            self.map_scored_indices_cached(reference, analysis, coherence, cached, false, context)?;
        Some((indices, score))
    }

    #[inline(always)]
    #[allow(clippy::too_many_arguments)]
    fn pick_coherent_pixel<const HAS_LEFT: bool, const HAS_UP: bool>(
        n: u8,
        left: u8,
        up: u8,
        nearest_error: u64,
        w: u64,
        orig: [i32; 3],
        allowed: u64,
        coh: u64,
        values: &[[i32; 3]],
    ) -> (u8, u64, i32) {
        if (!HAS_LEFT || n == left) && (!HAS_UP || n == up) {
            return (n, nearest_error * w, orig[0] - values[usize::from(n)][0]);
        }
        let t_n = u64::from(HAS_LEFT && n != left) + u64::from(HAS_UP && n != up);
        let e_n = nearest_error * w;
        let mut best = (e_n + coh * t_n, n, e_n);
        if HAS_LEFT && left != n {
            let d_l = distance(values[usize::from(left)], orig);
            if d_l <= allowed {
                let t_l = u64::from(HAS_UP && left != up);
                let e_l = d_l * w;
                if (e_l + coh * t_l, left) < (best.0, best.1) {
                    best = (e_l + coh * t_l, left, e_l);
                }
            }
        }
        if HAS_UP && up != n && (!HAS_LEFT || up != left) {
            let d_u = distance(values[usize::from(up)], orig);
            if d_u <= allowed {
                let t_u = u64::from(HAS_LEFT);
                let e_u = d_u * w;
                if (e_u + coh * t_u, up) < (best.0, best.1) {
                    best = (e_u + coh * t_u, up, e_u);
                }
            }
        }
        (best.1, best.2, orig[0] - values[usize::from(best.1)][0])
    }

    #[allow(clippy::too_many_arguments)]
    fn map_zero_coherence_rows<const USE_CACHE: bool, const SAVE_DISTS: bool>(
        &mut self,
        width: usize,
        height: usize,
        raw: &[u8],
        all_ref: &[[i16; 3]],
        weights: &[u8],
        indices: &mut Vec<u8>,
        zero_dists: &mut Vec<u32>,
        scorer: &mut crate::analysis::opaque::OpaqueScorer<'_>,
    ) -> bool {
        for y in 0..height {
            let row_start = y * width;
            indices.resize(row_start + width, 0);
            if SAVE_DISTS {
                zero_dists.resize(row_start + width, 0);
            }
            let cur_idx = &mut indices[row_start..row_start + width];
            let w_row = &weights[row_start..row_start + width];
            let ref_row = &all_ref[row_start..row_start + width];
            let raw_row = &raw[row_start * 3..(row_start + width) * 3];
            for x in 0..width {
                let px = x * 3;
                let pixel = [raw_row[px], raw_row[px + 1], raw_row[px + 2]];
                let k = key(pixel);
                let value = ref_row[x].map(i32::from);
                let (n, dist) = if USE_CACHE {
                    self.nearest_with_dist(pixel, value, k)
                } else {
                    self.nearest_uncached_cell(value, k)
                };
                cur_idx[x] = n;
                if SAVE_DISTS {
                    zero_dists[row_start + x] = dist as u32;
                }
                self.scratch_err[x] = (dist * u64::from(w_row[x])) as u32;
                self.scratch_res[x] = value[0] - self.values[usize::from(n)][0];
            }
            if !scorer.push_precomputed_row(&self.scratch_err, &self.scratch_res) {
                return false;
            }
        }
        true
    }

    #[allow(clippy::too_many_arguments)]
    fn map_cached_coherence_rows<const HAS_DISTS: bool>(
        &mut self,
        width: usize,
        height: usize,
        coh: u64,
        nearest: &[u8],
        cached_dists: &[u32],
        all_ref: &[[i16; 3]],
        weights: &[u8],
        indices: &mut Vec<u8>,
        scorer: &mut crate::analysis::opaque::OpaqueScorer<'_>,
    ) -> bool {
        let values = &self.values;
        let bounded = self.bounded_neighbors;
        let ceil = &self.neighbor_ceiling;
        for y in 0..height {
            let row_start = y * width;
            indices.resize(row_start + width, 0);
            let (prev_all, cur_idx) = indices.split_at_mut(row_start);
            let n_row = &nearest[row_start..row_start + width];
            let w_row = &weights[row_start..row_start + width];
            let ref_row = &all_ref[row_start..row_start + width];
            let err_row = &mut self.scratch_err[..width];
            let res_row = &mut self.scratch_res[..width];
            let d_row = if HAS_DISTS {
                &cached_dists[row_start..row_start + width]
            } else {
                &[]
            };
            if width > 0 {
                let dist0 = if HAS_DISTS {
                    u64::from(d_row[0])
                } else {
                    distance(values[usize::from(n_row[0])], ref_row[0].map(i32::from))
                };
                let n0 = n_row[0];
                let w0_u8 = w_row[0];
                let w0 = u64::from(w0_u8);
                let orig0 = ref_row[0].map(i32::from);
                let allowed0 = if bounded {
                    dist0.max(ceil[usize::from(w0_u8)])
                } else {
                    u64::MAX
                };
                let mut left = if y > 0 {
                    let up0 = prev_all[row_start - width];
                    let (c, e, r) = Self::pick_coherent_pixel::<false, true>(
                        n0, n0, up0, dist0, w0, orig0, allowed0, coh, values,
                    );
                    cur_idx[0] = c;
                    err_row[0] = e as u32;
                    res_row[0] = r;
                    c
                } else {
                    cur_idx[0] = n0;
                    err_row[0] = (dist0 * w0) as u32;
                    res_row[0] = orig0[0] - values[usize::from(n0)][0];
                    n0
                };
                if y > 0 {
                    let prev_row = &prev_all[row_start - width..row_start];
                    for x in 1..width {
                        let n = n_row[x];
                        let up = prev_row[x];
                        let w_u8 = w_row[x];
                        let w = u64::from(w_u8);
                        let orig = ref_row[x].map(i32::from);
                        let dist = if HAS_DISTS {
                            u64::from(d_row[x])
                        } else {
                            distance(values[usize::from(n)], orig)
                        };
                        let (c, e, r) = if n == left && n == up {
                            (n, dist * w, orig[0] - values[usize::from(n)][0])
                        } else {
                            let allowed = if bounded {
                                dist.max(ceil[usize::from(w_u8)])
                            } else {
                                u64::MAX
                            };
                            Self::pick_coherent_pixel::<true, true>(
                                n, left, up, dist, w, orig, allowed, coh, values,
                            )
                        };
                        left = c;
                        cur_idx[x] = c;
                        err_row[x] = e as u32;
                        res_row[x] = r;
                    }
                } else {
                    for x in 1..width {
                        let n = n_row[x];
                        let w_u8 = w_row[x];
                        let w = u64::from(w_u8);
                        let orig = ref_row[x].map(i32::from);
                        let dist = if HAS_DISTS {
                            u64::from(d_row[x])
                        } else {
                            distance(values[usize::from(n)], orig)
                        };
                        let allowed = if bounded {
                            dist.max(ceil[usize::from(w_u8)])
                        } else {
                            u64::MAX
                        };
                        let (c, e, r) = Self::pick_coherent_pixel::<true, false>(
                            n, left, n, dist, w, orig, allowed, coh, values,
                        );
                        left = c;
                        cur_idx[x] = c;
                        err_row[x] = e as u32;
                        res_row[x] = r;
                    }
                }
            }
            if !scorer.push_precomputed_row(&self.scratch_err, &self.scratch_res) {
                return false;
            }
        }
        true
    }

    pub(crate) fn map_scored_indices_cached(
        &mut self,
        reference: &Reference,
        analysis: &Analysis,
        coherence: u32,
        nearest_cached: Option<(&[u8], &[u32])>,
        save_zero_dists: bool,
        context: &crate::analysis::opaque::OpaqueContext<'_>,
    ) -> Option<(Vec<u8>, Option<Vec<u32>>, crate::analysis::Score)> {
        debug_assert!(reference.alpha.is_none());
        self.captured_tiles.clear();
        let width = reference.pixels.width() as usize;
        let height = reference.pixels.height() as usize;
        let len = analysis.colors.len();
        self.scratch_err.resize(width, 0);
        self.scratch_res.resize(width, 0);
        let mut scorer = context.start();
        let mut zero_dists = if save_zero_dists {
            Vec::with_capacity((width * 16).min(len))
        } else {
            Vec::new()
        };
        if nearest_cached.is_some() || self.two_nearest.is_empty() {
            // The exact opaque winner among (mask_i U {left, up}) can only be
            // nearest[i], left, or up. Find nearest on demand when there is no
            // reusable zero-coherence map; don't rebuild a merged bitmask per pixel.
            let mut indices = Vec::with_capacity((width * 16).min(len));
            let coh = u64::from(coherence);
            let weights = &analysis.weights;
            let raw = reference.pixels.as_raw();
            let all_ref = analysis.colors.slice();

            if coh == 0 && nearest_cached.is_none() {
                let ok = match (!self.nearest_cache.is_empty(), save_zero_dists) {
                    (true, true) => self.map_zero_coherence_rows::<true, true>(
                        width,
                        height,
                        raw,
                        all_ref,
                        weights,
                        &mut indices,
                        &mut zero_dists,
                        &mut scorer,
                    ),
                    (true, false) => self.map_zero_coherence_rows::<true, false>(
                        width,
                        height,
                        raw,
                        all_ref,
                        weights,
                        &mut indices,
                        &mut zero_dists,
                        &mut scorer,
                    ),
                    (false, true) => self.map_zero_coherence_rows::<false, true>(
                        width,
                        height,
                        raw,
                        all_ref,
                        weights,
                        &mut indices,
                        &mut zero_dists,
                        &mut scorer,
                    ),
                    (false, false) => self.map_zero_coherence_rows::<false, false>(
                        width,
                        height,
                        raw,
                        all_ref,
                        weights,
                        &mut indices,
                        &mut zero_dists,
                        &mut scorer,
                    ),
                };
                if !ok {
                    return None;
                }
            } else if let Some((nearest, cached_dists)) = nearest_cached {
                let ok = if cached_dists.len() >= len {
                    self.map_cached_coherence_rows::<true>(
                        width,
                        height,
                        coh,
                        nearest,
                        cached_dists,
                        all_ref,
                        weights,
                        &mut indices,
                        &mut scorer,
                    )
                } else {
                    self.map_cached_coherence_rows::<false>(
                        width,
                        height,
                        coh,
                        nearest,
                        cached_dists,
                        all_ref,
                        weights,
                        &mut indices,
                        &mut scorer,
                    )
                };
                if !ok {
                    return None;
                }
            } else {
                let use_cache = !self.nearest_cache.is_empty();
                let bounded = self.bounded_neighbors;
                for y in 0..height {
                    let row_start = y * width;
                    indices.resize(row_start + width, 0);
                    let has_up = y > 0;
                    for x in 0..width {
                        let i = row_start + x;
                        let has_left = x > 0;
                        let px = i * 3;
                        let pixel = [raw[px], raw[px + 1], raw[px + 2]];
                        let k = key(pixel);
                        let orig = all_ref[i].map(i32::from);
                        let (n, nearest_error) = if use_cache {
                            self.nearest_with_dist(pixel, orig, k)
                        } else {
                            self.nearest_uncached_cell(orig, k)
                        };
                        let w_u8 = weights[i];
                        let w = u64::from(w_u8);
                        let left = if has_left { indices[i - 1] } else { n };
                        let up = if has_up { indices[i - width] } else { n };
                        let allowed = if bounded {
                            nearest_error.max(self.neighbor_ceiling[usize::from(w_u8)])
                        } else {
                            u64::MAX
                        };
                        let (c, e, r) = match (has_left, has_up) {
                            (true, true) => Self::pick_coherent_pixel::<true, true>(
                                n,
                                left,
                                up,
                                nearest_error,
                                w,
                                orig,
                                allowed,
                                coh,
                                &self.values,
                            ),
                            (true, false) => Self::pick_coherent_pixel::<true, false>(
                                n,
                                left,
                                up,
                                nearest_error,
                                w,
                                orig,
                                allowed,
                                coh,
                                &self.values,
                            ),
                            (false, true) => Self::pick_coherent_pixel::<false, true>(
                                n,
                                left,
                                up,
                                nearest_error,
                                w,
                                orig,
                                allowed,
                                coh,
                                &self.values,
                            ),
                            (false, false) => (
                                n,
                                nearest_error * w,
                                orig[0] - self.values[usize::from(n)][0],
                            ),
                        };
                        indices[i] = c;
                        self.scratch_err[x] = e as u32;
                        self.scratch_res[x] = r;
                    }
                    if !scorer.push_precomputed_row(&self.scratch_err, &self.scratch_res) {
                        return None;
                    }
                }
            }
            let (score, tiles) = scorer.finish_with_tiles();
            self.captured_tiles = tiles;
            return Some((indices, save_zero_dists.then_some(zero_dists), score));
        }
        if !self.two_nearest.is_empty() {
            // Fast 4-candidate path for opaque non-exact mode (`cell_two_nearest`):
            // exact candidate set is `{c0, c1} U {left, up}`, matching bitmask order.
            let mut indices = Vec::with_capacity((width * 16).min(len));
            let coh = u64::from(coherence);
            let values = &self.values;
            let weights = &analysis.weights;
            let raw = reference.pixels.as_raw();
            let all_ref = analysis.colors.slice();
            for y in 0..height {
                let row_start = y * width;
                indices.resize(row_start + width, 0);
                let has_up = y > 0;
                for x in 0..width {
                    let i = row_start + x;
                    let has_left = x > 0;
                    let px = i * 3;
                    let [c0, c1] = self.two_nearest[key([raw[px], raw[px + 1], raw[px + 2]])];
                    let left = if has_left { indices[i - 1] } else { c0 };
                    let up = if has_up { indices[i - width] } else { c0 };
                    let w = u64::from(weights[i]);
                    let orig = all_ref[i].map(i32::from);
                    let t0 = u64::from(has_left && c0 != left) + u64::from(has_up && c0 != up);
                    let e0 = distance(values[usize::from(c0)], orig) * w;
                    let mut best = (e0 + coh * t0, c0, e0);
                    if c1 != c0 {
                        let t1 = u64::from(has_left && c1 != left) + u64::from(has_up && c1 != up);
                        let e1 = distance(values[usize::from(c1)], orig) * w;
                        if (e1 + coh * t1, c1) < (best.0, best.1) {
                            best = (e1 + coh * t1, c1, e1);
                        }
                    }
                    if has_left && left != c0 && left != c1 {
                        let tl = u64::from(has_up && left != up);
                        let el = distance(values[usize::from(left)], orig) * w;
                        if (el + coh * tl, left) < (best.0, best.1) {
                            best = (el + coh * tl, left, el);
                        }
                    }
                    if has_up && up != c0 && up != c1 && (!has_left || up != left) {
                        let tu = u64::from(has_left);
                        let eu = distance(values[usize::from(up)], orig) * w;
                        if (eu + coh * tu, up) < (best.0, best.1) {
                            best = (eu + coh * tu, up, eu);
                        }
                    }
                    let chosen = best.1;
                    indices[i] = chosen;
                    self.scratch_err[x] = best.2 as u32;
                    self.scratch_res[x] = orig[0] - values[usize::from(chosen)][0];
                }
                if !scorer.push_precomputed_row(&self.scratch_err, &self.scratch_res) {
                    return None;
                }
            }
            let (score, tiles) = scorer.finish_with_tiles();
            self.captured_tiles = tiles;
            return Some((indices, None, score));
        }
        let (indices, _) = self.map_impl(
            reference,
            analysis,
            coherence,
            None,
            false,
            true,
            |i, value, _| scorer.push(i, value),
        )?;
        let (score, tiles) = scorer.finish_with_tiles();
        self.captured_tiles = tiles;
        Some((indices, None, score))
    }

    #[allow(clippy::too_many_arguments)]
    fn map_impl(
        &mut self,
        reference: &Reference,
        analysis: &Analysis,
        coherence: u32,
        nearest_indices: Option<&[u8]>,
        build_rgb: bool,
        start_small: bool,
        mut accept: impl FnMut(usize, [i32; 3], [u8; 3]) -> bool,
    ) -> Option<(Vec<u8>, Option<RgbImage>)> {
        let width = reference.pixels.width() as usize;
        let len = analysis.colors.len();
        // Start small when early-rejection scoring can abort on the first tile row.
        let mut indices = Vec::with_capacity(if start_small {
            (width * 16).min(len)
        } else {
            len
        });
        let mut rgb_raw = if build_rgb {
            Vec::with_capacity(if start_small {
                (width * 16 * 3).min(len * 3)
            } else {
                len * 3
            })
        } else {
            Vec::new()
        };
        let alpha_raw = reference.alpha.as_ref().map(|a| a.as_raw().as_slice());
        let weights = &analysis.weights;
        for (i, pixel) in reference.pixels.pixels().enumerate() {
            let left = if i % width > 0 { indices[i - 1] } else { 0 };
            let up = if i >= width { indices[i - width] } else { 0 };
            let weight = u64::from(weights[i]);
            let mut mask = if let Some(nearest) = nearest_indices {
                let index = nearest[i];
                let mut m = [0u64; 4];
                m[usize::from(index) / 64] = 1 << (index % 64);
                m
            } else if !self.two_nearest.is_empty() {
                let [c0, c1] = self.two_nearest[key(pixel.0)];
                let mut m = [0u64; 4];
                m[usize::from(c0) / 64] |= 1 << (c0 % 64);
                m[usize::from(c1) / 64] |= 1 << (c1 % 64);
                m
            } else {
                let mut m = self.masks[key(pixel.0)];
                if !self.nearest_cache.is_empty() {
                    let index = self.nearest(pixel.0, analysis.colors.at(i), m);
                    m = [0; 4];
                    m[usize::from(index) / 64] = 1 << (index % 64);
                }
                m
            };
            if i % width > 0 {
                mask[usize::from(left) / 64] |= 1 << (left % 64);
            }
            if i >= width {
                mask[usize::from(up) / 64] |= 1 << (up % 64);
            }
            let allowed = if self.bounded_neighbors {
                let original = analysis.colors.at(i);
                let mut nearest = u64::MAX;
                for (word, mut bits) in mask.into_iter().enumerate() {
                    while bits != 0 {
                        let bit = bits.trailing_zeros() as usize;
                        bits &= bits - 1;
                        nearest = nearest.min(distance(self.values[word * 64 + bit], original));
                    }
                }
                nearest.max(self.neighbor_ceiling[usize::from(weights[i])])
            } else {
                u64::MAX
            };
            let mut best = (u64::MAX, 0u8);
            for (word, mut bits) in mask.into_iter().enumerate() {
                while bits != 0 {
                    let bit = bits.trailing_zeros() as usize;
                    let index = (word * 64 + bit) as u8;
                    bits &= bits - 1;
                    let raw_error =
                        distance(self.values[usize::from(index)], analysis.colors.at(i));
                    if raw_error > allowed {
                        continue;
                    }
                    let mut error = raw_error * weight;
                    if let Some(alpha) = alpha_raw {
                        let a = u64::from(alpha[i]);
                        error = error * a * a / (255 * 255);
                    }
                    let transitions = u64::from(i % width > 0 && index != left)
                        + u64::from(i >= width && index != up);
                    best = best.min((error + u64::from(coherence) * transitions, index));
                }
            }
            let chosen = best.1;
            indices.push(chosen);
            let mapped_rgb = if build_rgb {
                let px = if alpha_raw.is_some_and(|a| a[i] == 0) {
                    pixel.0 // Preserve invisible RGB, independent of the mapped index.
                } else {
                    self.palette[usize::from(chosen)]
                };
                rgb_raw.extend_from_slice(&px);
                px
            } else {
                [0; 3]
            };
            if !accept(i, self.values[usize::from(chosen)], mapped_rgb) {
                return None;
            }
        }
        let rgb = build_rgb.then(|| {
            RgbImage::from_raw(reference.pixels.width(), reference.pixels.height(), rgb_raw)
                .expect("mapped RGB length matches dimensions")
        });
        Some((indices, rgb))
    }
}

pub(crate) fn map(
    reference: &Reference,
    analysis: &Analysis,
    palette: &[[u8; 3]],
    coherence: u32,
) -> (Vec<u8>, RgbImage) {
    Mapper::new(reference, palette, false).map(reference, analysis, coherence)
}

#[cfg(test)]
pub(crate) fn encode(
    indices: &[u8],
    palette: &[[u8; 3]],
    width: u32,
    height: u32,
) -> Result<(Vec<u8>, &'static str), Error> {
    encode_indexed(indices, palette, &[], width, height)
}

pub(crate) fn encode_for_reference(
    reference: &Reference,
    indices: &[u8],
    palette: &[[u8; 3]],
    mapped: &RgbImage,
) -> Result<(Vec<u8>, &'static str), Error> {
    encode_for_reference_with(reference, indices, palette, Some(mapped), false)
}

pub(crate) fn encode_for_reference_with(
    reference: &Reference,
    indices: &[u8],
    palette: &[[u8; 3]],
    mapped: Option<&RgbImage>,
    fast: bool,
) -> Result<(Vec<u8>, &'static str), Error> {
    let Some(alpha) = &reference.alpha else {
        return encode_indexed_with(
            indices,
            palette,
            &[],
            reference.pixels.width(),
            reference.pixels.height(),
            fast,
        );
    };
    let mapped = mapped.ok_or(Error::Argument("missing mapped RGB for transparent PNG"))?;
    let rgba = mapped_rgba(reference, mapped, alpha)?;
    let mut best = encode_data_with(
        rgba.as_raw(),
        rgba.width(),
        rgba.height(),
        png::BitDepth::Eight,
        png::ColorType::Rgba,
        None,
        fast,
    )?;
    let mut lookup = std::collections::BTreeMap::new();
    let mut colors = Vec::new();
    let mut transparencies = Vec::new();
    let mut remapped = Vec::with_capacity(indices.len());
    for p in rgba.pixels() {
        let index = if let Some(&index) = lookup.get(&p.0) {
            index
        } else {
            if colors.len() == 256 {
                return Ok(best);
            } // RGBA fallback, never coarsen alpha.
            let index = colors.len() as u8;
            lookup.insert(p.0, index);
            colors.push([p[0], p[1], p[2]]);
            transparencies.push(p[3]);
            index
        };
        remapped.push(index);
    }
    while transparencies.last() == Some(&255) {
        transparencies.pop();
    }
    let indexed = encode_indexed_with(
        &remapped,
        &colors,
        &transparencies,
        rgba.width(),
        rgba.height(),
        fast,
    )?;
    if indexed.0.len() < best.0.len() {
        best = indexed;
    }
    Ok(best)
}

fn mapped_rgba(
    reference: &Reference,
    mapped: &RgbImage,
    alpha: &image::GrayImage,
) -> Result<image::RgbaImage, Error> {
    if alpha.dimensions() != mapped.dimensions()
        || mapped.dimensions() != reference.pixels.dimensions()
    {
        return Err(Error::Argument("alpha dimensions differ from mapped RGB"));
    }
    Ok(image::RgbaImage::from_fn(
        mapped.width(),
        mapped.height(),
        |x, y| {
            let a = alpha.get_pixel(x, y)[0];
            let rgb = if a == 0 {
                reference.pixels.get_pixel(x, y)
            } else {
                mapped.get_pixel(x, y)
            };
            image::Rgba([rgb[0], rgb[1], rgb[2], a])
        },
    ))
}

pub(crate) fn encode_truecolor(
    reference: &Reference,
    mapped: &RgbImage,
) -> Result<(Vec<u8>, &'static str), Error> {
    encode_truecolor_with(reference, mapped, false)
}

pub(crate) fn encode_truecolor_with(
    reference: &Reference,
    mapped: &RgbImage,
    fast: bool,
) -> Result<(Vec<u8>, &'static str), Error> {
    if mapped.dimensions() != reference.pixels.dimensions() {
        return Err(Error::Argument("mapped dimensions differ from reference"));
    }
    if let Some(alpha) = &reference.alpha {
        let rgba = mapped_rgba(reference, mapped, alpha)?;
        encode_data_with(
            rgba.as_raw(),
            rgba.width(),
            rgba.height(),
            png::BitDepth::Eight,
            png::ColorType::Rgba,
            None,
            fast,
        )
    } else {
        encode_data_with(
            mapped.as_raw(),
            mapped.width(),
            mapped.height(),
            png::BitDepth::Eight,
            png::ColorType::Rgb,
            None,
            fast,
        )
    }
}

pub(crate) fn strip_price_truecolor(mapped: &RgbImage) -> Result<usize, Error> {
    let width = mapped.width();
    let height = mapped.height() as usize;
    let stride = width as usize * 3;
    let raw = mapped.as_raw();
    let strips = 8usize;
    let mut sample = Vec::with_capacity(stride * 16 * strips);
    for s in 0..strips {
        let start = s * (height - 16) / (strips - 1);
        sample.extend_from_slice(&raw[start * stride..(start + 16) * stride]);
    }
    let layout = PngLayout {
        width,
        height: (16 * strips) as u32,
        depth: png::BitDepth::Eight,
        color_type: png::ColorType::Rgb,
        indexed: None,
    };
    Ok(best_filtered(&sample, layout, [true; 5], 1)?.0.len())
}

pub(crate) fn strip_price_indexed(
    indices: &[u8],
    palette: &[[u8; 3]],
    width: u32,
    height: u32,
) -> Result<usize, Error> {
    let (bits, depth) = match palette.len() {
        1..=2 => (1, png::BitDepth::One),
        3..=4 => (2, png::BitDepth::Two),
        5..=16 => (4, png::BitDepth::Four),
        17..=256 => (8, png::BitDepth::Eight),
        _ => return Err(Error::Argument("palette must have 1..=256 entries")),
    };
    let colors: Vec<u8> = palette.iter().flatten().copied().collect();
    let w = width as usize;
    let h = height as usize;
    let strips = 8usize;
    let sample_h = 16 * strips;
    let sample = if bits == 8 {
        let mut buf = Vec::with_capacity(w * sample_h);
        for s in 0..strips {
            let start = s * (h - 16) / (strips - 1);
            buf.extend_from_slice(&indices[start * w..(start + 16) * w]);
        }
        buf
    } else {
        let stride = (w * bits).div_ceil(8);
        let mut buf = vec![0u8; stride * sample_h];
        let mut out_y = 0usize;
        for s in 0..strips {
            let start = s * (h - 16) / (strips - 1);
            for y in start..start + 16 {
                let row = &indices[y * w..(y + 1) * w];
                let dst = &mut buf[out_y * stride..(out_y + 1) * stride];
                for (x, &index) in row.iter().enumerate() {
                    let bit = x * bits;
                    dst[bit / 8] |= index << (8 - bits - bit % 8);
                }
                out_y += 1;
            }
        }
        buf
    };
    let layout = PngLayout {
        width,
        height: sample_h as u32,
        depth,
        color_type: png::ColorType::Indexed,
        indexed: Some((&colors, &[])),
    };
    Ok(best_filtered(&sample, layout, [true; 5], 1)?.0.len())
}

pub(crate) fn encode_indexed(
    indices: &[u8],
    palette: &[[u8; 3]],
    transparencies: &[u8],
    width: u32,
    height: u32,
) -> Result<(Vec<u8>, &'static str), Error> {
    encode_indexed_with(indices, palette, transparencies, width, height, false)
}

fn encode_indexed_with(
    indices: &[u8],
    palette: &[[u8; 3]],
    transparencies: &[u8],
    width: u32,
    height: u32,
    fast: bool,
) -> Result<(Vec<u8>, &'static str), Error> {
    let (bits, depth) = match palette.len() {
        1..=2 => (1, png::BitDepth::One),
        3..=4 => (2, png::BitDepth::Two),
        5..=16 => (4, png::BitDepth::Four),
        17..=256 => (8, png::BitDepth::Eight),
        _ => return Err(Error::Argument("palette must have 1..=256 entries")),
    };
    let colors: Vec<u8> = palette.iter().flatten().copied().collect();
    if bits == 8 {
        return encode_data_with(
            indices,
            width,
            height,
            depth,
            png::ColorType::Indexed,
            Some((&colors, transparencies)),
            fast,
        );
    }
    let stride = (width as usize * bits).div_ceil(8);
    let mut packed = vec![0u8; stride * height as usize];
    for (i, &index) in indices.iter().enumerate() {
        let (x, y) = (i % width as usize, i / width as usize);
        packed[y * stride + x * bits / 8] |= index << (8 - bits - (x * bits) % 8);
    }
    encode_data_with(
        &packed,
        width,
        height,
        depth,
        png::ColorType::Indexed,
        Some((&colors, transparencies)),
        fast,
    )
}

/// Exact representation changes only; do not train a coarse histogram here.
pub(crate) fn encode_exact(reference: &Reference) -> Result<Option<Vec<u8>>, Error> {
    let (width, height) = reference.pixels.dimensions();
    if reference
        .alpha
        .as_ref()
        .is_some_and(|a| a.dimensions() != (width, height))
    {
        return Err(Error::Argument("alpha dimensions differ from RGB"));
    }
    let mut best = None;
    if reference
        .pixels
        .pixels()
        .all(|p| p[0] == p[1] && p[1] == p[2])
    {
        let mut data = Vec::with_capacity(
            reference.pixels.len() / 3 * if reference.alpha.is_some() { 2 } else { 1 },
        );
        for (i, p) in reference.pixels.pixels().enumerate() {
            data.push(p[0]);
            if let Some(alpha) = &reference.alpha {
                data.push(alpha.as_raw()[i]);
            }
        }
        let color_type = if reference.alpha.is_some() {
            png::ColorType::GrayscaleAlpha
        } else {
            png::ColorType::Grayscale
        };
        best = Some(encode_data(&data, width, height, png::BitDepth::Eight, color_type, None)?.0);
    }
    let mut lookup = std::collections::BTreeMap::new();
    let mut colors = Vec::new();
    let mut transparencies = Vec::new();
    let mut indices = Vec::new();
    for (i, p) in reference.pixels.pixels().enumerate() {
        let a = reference
            .alpha
            .as_ref()
            .map_or(255, |alpha| alpha.as_raw()[i]);
        let key = [p[0], p[1], p[2], a];
        let index = if let Some(&index) = lookup.get(&key) {
            index
        } else {
            if colors.len() == 256 {
                return Ok(best);
            }
            let index = colors.len() as u8;
            lookup.insert(key, index);
            colors.push(p.0);
            transparencies.push(a);
            index
        };
        indices.push(index);
    }
    while transparencies.last() == Some(&255) {
        transparencies.pop();
    }
    let indexed = encode_indexed(&indices, &colors, &transparencies, width, height)?.0;
    if best
        .as_ref()
        .is_none_or(|bytes| indexed.len() < bytes.len())
    {
        best = Some(indexed);
    }
    Ok(best)
}

type IndexedData<'a> = Option<(&'a [u8], &'a [u8])>;
const FILTERS: [(png::Filter, &str); 5] = [
    (png::Filter::NoFilter, "none"),
    (png::Filter::Up, "up"),
    (png::Filter::Sub, "sub"),
    (png::Filter::Paeth, "paeth"),
    (png::Filter::Adaptive, "adaptive"),
];

#[derive(Clone, Copy)]
struct PngLayout<'a> {
    width: u32,
    height: u32,
    depth: png::BitDepth,
    color_type: png::ColorType,
    indexed: IndexedData<'a>,
}

fn encode_with_filter(
    data: &[u8],
    layout: PngLayout<'_>,
    filter: png::Filter,
    level: u8,
) -> Result<Vec<u8>, Error> {
    let mut bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut bytes, layout.width, layout.height);
        encoder.set_depth(layout.depth);
        encoder.set_color(layout.color_type);
        if let Some((colors, transparencies)) = layout.indexed {
            encoder.set_palette(colors);
            if !transparencies.is_empty() {
                encoder.set_trns(transparencies);
            }
        }
        encoder.set_deflate_compression(png::DeflateCompression::Level(level));
        encoder.set_filter(filter);
        let mut writer = encoder
            .write_header()
            .map_err(|e| Error::Encoding(e.to_string()))?;
        writer
            .write_image_data(data)
            .map_err(|e| Error::Encoding(e.to_string()))?;
        writer
            .finish()
            .map_err(|e| Error::Encoding(e.to_string()))?;
    }
    Ok(bytes)
}

fn best_filtered_libdeflate(
    data: &[u8],
    layout: PngLayout<'_>,
    selected: [bool; 5],
    level: u8,
) -> Result<(Vec<u8>, &'static str), Error> {
    let encode_layout = crate::png_encode::PngLayout {
        width: layout.width,
        height: layout.height,
        depth: layout.depth,
        color_type: layout.color_type,
        indexed: layout.indexed,
    };
    let mut best: Option<(Vec<u8>, &'static str)> = None;
    for (index, &(filter, name)) in FILTERS.iter().enumerate() {
        if !selected[index] {
            continue;
        }
        let bytes = crate::png_encode::encode_with_filter(data, encode_layout, filter, level)?;
        if best.as_ref().is_none_or(|b| bytes.len() < b.0.len()) {
            best = Some((bytes, name));
        }
    }
    best.ok_or(Error::Encoding("no PNG filter candidates".into()))
}

fn best_filtered(
    data: &[u8],
    layout: PngLayout<'_>,
    selected: [bool; 5],
    level: u8,
) -> Result<(Vec<u8>, &'static str), Error> {
    let mut best: Option<(Vec<u8>, &'static str)> = None;
    for (index, &(filter, name)) in FILTERS.iter().enumerate() {
        if !selected[index] {
            continue;
        }
        let bytes = encode_with_filter(data, layout, filter, level)?;
        if best.as_ref().is_none_or(|b| bytes.len() < b.0.len()) {
            best = Some((bytes, name));
        }
    }
    best.ok_or(Error::Encoding("no PNG filter candidates".into()))
}

pub(crate) fn encode_data(
    data: &[u8],
    width: u32,
    height: u32,
    depth: png::BitDepth,
    color_type: png::ColorType,
    indexed: IndexedData<'_>,
) -> Result<(Vec<u8>, &'static str), Error> {
    encode_data_with(data, width, height, depth, color_type, indexed, false)
}

fn encode_data_with(
    data: &[u8],
    width: u32,
    height: u32,
    depth: png::BitDepth,
    color_type: png::ColorType,
    indexed: IndexedData<'_>,
    fast: bool,
) -> Result<(Vec<u8>, &'static str), Error> {
    let layout = PngLayout {
        width,
        height,
        depth,
        color_type,
        indexed,
    };
    let mut selected = [true; 5];
    let use_preview = height >= 192 && data.len() >= 65536;
    if use_preview {
        // Rank filters on first/middle/last row strips. Fast search uses level 1;
        // final candidate generation uses level 4 (followed by libdeflate packing).
        let preview_level = if fast { 1 } else { 4 };
        let stride = data.len() / height as usize;
        let strips = if !fast && u64::from(width) * u64::from(height) >= 1_048_576 {
            8
        } else {
            3
        };
        let mut preview = Vec::with_capacity(stride * 16 * strips);
        for index in 0..strips {
            let start = index * (height as usize - 16) / (strips - 1);
            preview.extend_from_slice(&data[start * stride..(start + 16) * stride]);
        }
        let preview_layout = PngLayout {
            height: (16 * strips) as u32,
            ..layout
        };
        let mut ranked = Vec::with_capacity(FILTERS.len());
        for (index, &(filter, _)) in FILTERS.iter().enumerate() {
            let bytes = encode_with_filter(&preview, preview_layout, filter, preview_level)?;
            ranked.push((bytes.len(), index));
        }
        ranked.sort_unstable();
        selected.fill(false);
        for (rank, &(bytes, index)) in ranked.iter().enumerate() {
            selected[index] = if fast {
                rank == 0
            } else {
                rank == 0 || (rank == 1 && bytes <= ranked[0].0 + ranked[0].0 / 100)
            };
        }
    }
    if fast {
        return best_filtered(data, layout, selected, 1);
    }
    // Rank candidate filters with `png::Encoder` above so filter ranking is
    // unchanged, then encode the chosen 1-2 filters once with libdeflate.
    let level = if data.len() >= 256 * 1024 { 4 } else { 6 };
    if !use_preview && data.len() >= 128 * 1024 {
        let mut ranked = Vec::with_capacity(FILTERS.len());
        for (index, &(filter, _)) in FILTERS.iter().enumerate() {
            let bytes = encode_with_filter(data, layout, filter, 1)?;
            ranked.push((bytes.len(), index));
        }
        ranked.sort_unstable();
        selected.fill(false);
        for (rank, &(bytes, index)) in ranked.iter().enumerate() {
            selected[index] = rank == 0 || (rank == 1 && bytes <= ranked[0].0 + ranked[0].0 / 50);
        }
    }
    best_filtered_libdeflate(data, layout, selected, level)
}

#[cfg(test)]
mod mapping_tests {
    use super::*;

    fn random_rgb(n: u32) -> [u8; 3] {
        let mut n = n.wrapping_mul(747796405).wrapping_add(2891336453);
        n ^= n >> 16;
        [n as u8, (n >> 8) as u8, (n >> 16) as u8]
    }

    #[test]
    fn cache_admission_follows_color_reuse_not_image_identity_or_pixel_limit() {
        let mut reference = Reference {
            pixels: RgbImage::from_pixel(129, 65, image::Rgb([70, 110, 190])),
            alpha: None,
            source_format: "png",
            jpeg_metadata: Default::default(),
        };
        assert!(cache_has_reuse(&reference));
        reference.pixels = RgbImage::from_fn(129, 65, |x, y| image::Rgb(random_rgb(x + y * 129)));
        assert!(!cache_has_reuse(&reference));
    }

    #[test]
    fn nearest_cache_hash_collisions_do_not_reuse_another_colors_index() {
        let second = (1..1u32 << 24)
            .find(|key| key.wrapping_mul(0x9e3779b1) >> 16 == 0)
            .unwrap();
        let colors = [
            [0, 0, 0],
            [(second >> 16) as u8, (second >> 8) as u8, second as u8],
        ];
        let reference = Reference {
            pixels: RgbImage::from_fn(257, 17, |x, y| image::Rgb(colors[((x + y) % 2) as usize])),
            alpha: None,
            source_format: "png",
            jpeg_metadata: Default::default(),
        };
        let analysis = Analysis::new(&reference.pixels).unwrap();
        for palette in [colors, [colors[1], colors[0]]] {
            let mut mapper = Mapper::new(&reference, &palette, true);
            mapper.nearest_cache = vec![0u64; 65536];
            for _ in 0..2 {
                let (_, mapped) = mapper.map(&reference, &analysis, 0);
                assert_eq!(mapped, reference.pixels);
            }
        }
    }

    #[test]
    fn exact_cell_search_keeps_a_third_color_missed_by_center_guesses() {
        let reference = Reference {
            pixels: RgbImage::from_pixel(1, 1, image::Rgb([128; 3])),
            alpha: None,
            source_format: "png",
            jpeg_metadata: Default::default(),
        };
        let analysis = Analysis::new(&reference.pixels).unwrap();
        let palette = [[128; 3], [132; 3], [134, 132, 132]];
        let (_, approximate) =
            Mapper::new(&reference, &palette, false).map(&reference, &analysis, 0);
        assert_ne!(approximate, reference.pixels);
        let (_, exact) = Mapper::new(&reference, &palette, true).map(&reference, &analysis, 0);
        assert_eq!(exact, reference.pixels);
    }

    #[test]
    fn interval_pruning_matches_exhaustive_search_including_coherence_and_ties() {
        let reference = Reference {
            pixels: RgbImage::from_fn(37, 19, |x, y| image::Rgb(random_rgb(x + y * 37))),
            alpha: None,
            source_format: "png",
            jpeg_metadata: Default::default(),
        };
        let analysis = Analysis::new(&reference.pixels).unwrap();
        for count in [1, 2, 3, 16, 64, 128, 256] {
            let palette: Vec<_> = (0..count).map(|n| random_rgb(n + 1111)).collect();
            let values: Vec<_> = palette.iter().copied().map(color).collect();
            let mut mapper = Mapper::new(&reference, &palette, true);
            mapper.nearest_cache.clear();
            let mut cached_mapper = Mapper::new(&reference, &palette, true);
            cached_mapper.nearest_cache = vec![0u64; 65536];
            for coherence in [0u32, 64, 8192] {
                let (indices, _) = mapper.map(&reference, &analysis, coherence);
                let mut expected: Vec<u8> = Vec::new();
                for (i, original) in analysis.colors.iter().enumerate() {
                    let left = if i % 37 > 0 { expected[i - 1] } else { 0 };
                    let up = if i >= 37 { expected[i - 37] } else { 0 };
                    let chosen = values
                        .iter()
                        .enumerate()
                        .min_by_key(|&(index, &v)| {
                            let transitions = u64::from(i % 37 > 0 && index != usize::from(left))
                                + u64::from(i >= 37 && index != usize::from(up));
                            (
                                distance(v, original) * u64::from(analysis.weights[i])
                                    + u64::from(coherence) * transitions,
                                index,
                            )
                        })
                        .unwrap()
                        .0 as u8;
                    expected.push(chosen);
                }
                assert_eq!(indices, expected, "palette={count}, coherence={coherence}");
                let (cached_indices, _) = cached_mapper.map(&reference, &analysis, coherence);
                assert_eq!(
                    cached_indices, expected,
                    "cached palette={count}, coherence={coherence}"
                );
            }
        }
    }

    #[test]
    fn exact_mapping_preserves_alpha_and_hidden_rgb_after_encoding() {
        let reference = Reference {
            pixels: RgbImage::from_fn(37, 19, |x, y| image::Rgb(random_rgb(x + y * 37))),
            alpha: Some(image::GrayImage::from_fn(37, 19, |x, y| {
                image::Luma([((x + y * 37) % 256) as u8])
            })),
            source_format: "png",
            jpeg_metadata: Default::default(),
        };
        let analysis =
            Analysis::for_reference(&reference, crate::resources::DEFAULT_MEMORY_BYTES).unwrap();
        let palette: Vec<_> = (0..256).map(|n| random_rgb(n + 1111)).collect();
        let (indices, mapped) =
            Mapper::new(&reference, &palette, true).map(&reference, &analysis, 64);
        let (data, _) = encode_for_reference(&reference, &indices, &palette, &mapped).unwrap();
        let decoded = crate::decode_baseline(&data).unwrap();
        assert_eq!(decoded.alpha, reference.alpha);
        assert_eq!(decoded.pixels, mapped);
        crate::quality::verify_transparency(
            &reference,
            &data,
            crate::resources::DEFAULT_MEMORY_BYTES,
        )
        .unwrap();
    }

    #[test]
    fn on_demand_exact_mapping_preserves_ties_and_single_axis_boundaries() {
        let palette = [[0; 3], [128; 3], [128; 3], [255; 3]];
        for (width, height) in [(1, 1), (1, 19), (37, 1), (37, 19)] {
            let reference = Reference {
                pixels: RgbImage::from_fn(width, height, |x, y| {
                    image::Rgb([[0; 3], [127; 3], [129; 3], [255; 3]][((x + y) % 4) as usize])
                }),
                alpha: None,
                source_format: "png",
                jpeg_metadata: Default::default(),
            };
            let analysis = Analysis::new(&reference.pixels).unwrap();
            let context = crate::analysis::opaque::OpaqueContext::new(
                &analysis,
                crate::quality::Limits {
                    pixel: 1e12,
                    edge: 1e12,
                    tile: 1e12,
                },
            )
            .unwrap();
            for coherence in [0, 64, 384, 8192] {
                let (expected, _) =
                    Mapper::new(&reference, &palette, true).map(&reference, &analysis, coherence);
                for cached in [false, true] {
                    let mut mapper = Mapper::new(&reference, &palette, true);
                    mapper.nearest_cache = if cached {
                        vec![0u64; 65536]
                    } else {
                        Vec::new()
                    };
                    let (actual, _) = mapper
                        .map_scored_indices(&reference, &analysis, coherence, None, &context)
                        .unwrap();
                    assert_eq!(actual, expected);
                    assert!(
                        !actual.contains(&2),
                        "duplicate color must lose the index tie"
                    );
                }
            }
        }
    }

    #[test]
    fn scored_indices_with_reused_nearest_match_full_map_and_score() {
        let reference = Reference {
            pixels: RgbImage::from_fn(37, 19, |x, y| image::Rgb(random_rgb(x + y * 37))),
            alpha: None,
            source_format: "png",
            jpeg_metadata: Default::default(),
        };
        let analysis = Analysis::new(&reference.pixels).unwrap();
        let high_limits = crate::quality::Limits {
            pixel: 1e12,
            edge: 1e12,
            tile: 1e12,
        };
        let strict_limits = crate::quality::Limits {
            pixel: 1.0,
            edge: 1.0,
            tile: 1.0,
        };
        let high_ctx = crate::analysis::opaque::OpaqueContext::new(&analysis, high_limits).unwrap();
        let strict_ctx =
            crate::analysis::opaque::OpaqueContext::new(&analysis, strict_limits).unwrap();
        for count in [1, 64, 256] {
            let palette: Vec<_> = (0..count).map(|n| random_rgb(n + 2222)).collect();
            let (nearest, nearest_score) = Mapper::new(&reference, &palette, true)
                .map_scored_indices(&reference, &analysis, 0, None, &high_ctx)
                .unwrap();
            let (expected_zero, expected_rgb) =
                Mapper::new(&reference, &palette, true).map(&reference, &analysis, 0);
            assert_eq!(nearest, expected_zero);
            assert_eq!(
                nearest_score.weighted_pixel_error.to_bits(),
                analysis
                    .score(&expected_rgb)
                    .unwrap()
                    .weighted_pixel_error
                    .to_bits()
            );

            for coherence in [0u32, 64, 256, 1024, 2048, 4096, 8192] {
                let (actual_indices, actual_score) = Mapper::new(&reference, &palette, true)
                    .map_scored_indices(&reference, &analysis, coherence, Some(&nearest), &high_ctx)
                    .unwrap();
                let (expected_indices, expected_rgb) =
                    Mapper::new(&reference, &palette, true).map(&reference, &analysis, coherence);
                let expected_score = analysis.score(&expected_rgb).unwrap();
                assert_eq!(
                    actual_indices, expected_indices,
                    "palette={count}, coherence={coherence}"
                );
                assert_eq!(
                    actual_score.weighted_pixel_error.to_bits(),
                    expected_score.weighted_pixel_error.to_bits()
                );
                assert_eq!(
                    actual_score.weighted_edge_error.to_bits(),
                    expected_score.weighted_edge_error.to_bits()
                );
                assert_eq!(
                    actual_score.worst_tile_error.to_bits(),
                    expected_score.worst_tile_error.to_bits()
                );

                // On-demand nearest must match the original full mask search,
                // with and without the RGB cache, including streaming rejection.
                for cached in [false, true] {
                    let mut direct = Mapper::new(&reference, &palette, true);
                    direct.nearest_cache = if cached {
                        vec![0u64; 65536]
                    } else {
                        Vec::new()
                    };
                    let (direct_indices, direct_score) = direct
                        .map_scored_indices(&reference, &analysis, coherence, None, &high_ctx)
                        .unwrap();
                    assert_eq!(direct_indices, expected_indices);
                    assert_eq!(
                        direct_score.weighted_pixel_error.to_bits(),
                        expected_score.weighted_pixel_error.to_bits()
                    );
                    assert_eq!(
                        direct_score.weighted_edge_error.to_bits(),
                        expected_score.weighted_edge_error.to_bits()
                    );
                    assert_eq!(
                        direct_score.worst_tile_error.to_bits(),
                        expected_score.worst_tile_error.to_bits()
                    );
                    assert_eq!(
                        direct
                            .map_scored_indices(&reference, &analysis, coherence, None, &strict_ctx)
                            .is_some(),
                        analysis
                            .score_with_limits(&expected_rgb, strict_limits)
                            .unwrap()
                            .is_some()
                    );
                }

                let strict_actual = Mapper::new(&reference, &palette, true)
                    .map_scored_indices(
                        &reference,
                        &analysis,
                        coherence,
                        Some(&nearest),
                        &strict_ctx,
                    )
                    .map(|(_, s)| s);
                let strict_expected = analysis
                    .score_with_limits(&expected_rgb, strict_limits)
                    .unwrap();
                assert_eq!(strict_actual.is_some(), strict_expected.is_some());

                // Also verify non-exact `two_nearest` direct path matches full `map`.
                let (approx_actual, approx_score) = Mapper::new(&reference, &palette, false)
                    .map_scored_indices(&reference, &analysis, coherence, None, &high_ctx)
                    .unwrap();
                let (approx_expected, approx_rgb) =
                    Mapper::new(&reference, &palette, false).map(&reference, &analysis, coherence);
                let approx_expected_score = analysis.score(&approx_rgb).unwrap();
                assert_eq!(
                    approx_actual, approx_expected,
                    "approx palette={count}, coherence={coherence}"
                );
                assert_eq!(
                    approx_score.weighted_pixel_error.to_bits(),
                    approx_expected_score.weighted_pixel_error.to_bits()
                );
                assert_eq!(
                    approx_score.weighted_edge_error.to_bits(),
                    approx_expected_score.weighted_edge_error.to_bits()
                );
                assert_eq!(
                    approx_score.worst_tile_error.to_bits(),
                    approx_expected_score.worst_tile_error.to_bits()
                );
            }
        }
    }
}

#[cfg(test)]
mod exact_tests {
    use super::*;

    #[test]
    fn rgb_filter_preview_keeps_full_dimensions_and_exact_pixels() {
        let reference = Reference {
            pixels: RgbImage::from_fn(273, 197, |x, y| {
                image::Rgb([(x * 7) as u8, (y * 11) as u8, (x + y * 13) as u8])
            }),
            alpha: None,
            source_format: "png",
            jpeg_metadata: Default::default(),
        };
        let (data, _) = encode_truecolor(&reference, &reference.pixels).unwrap();
        let decoded = crate::decode_baseline(&data).unwrap();
        assert_eq!(decoded.pixels, reference.pixels);
        assert!(decoded.alpha.is_none());
    }

    #[test]
    fn exhaustive_indexed_filters_keep_odd_width_packed_rows_exact() {
        let palette = [[11, 33, 77], [220, 180, 60], [40, 210, 90]];
        let (width, height) = (1025, 257);
        let indices: Vec<_> = (0..width * height)
            .map(|i| ((i * 71 + i / width) % 3) as u8)
            .collect();
        let (data, _) = encode(&indices, &palette, width, height).unwrap();
        let decoded = crate::decode_baseline(&data).unwrap();
        assert_eq!(decoded.pixels.dimensions(), (width, height));
        for (p, index) in decoded.pixels.pixels().zip(indices) {
            assert_eq!(p.0, palette[usize::from(index)]);
        }
    }

    #[test]
    fn exhaustive_rgba_filters_keep_dimensions_and_every_sample_exact() {
        let reference = Reference {
            pixels: RgbImage::from_fn(273, 197, |x, y| {
                image::Rgb([(x * 7) as u8, (y * 11) as u8, (x + y * 13) as u8])
            }),
            alpha: Some(image::GrayImage::from_fn(273, 197, |x, y| {
                image::Luma([(x + y * 273) as u8])
            })),
            source_format: "png",
            jpeg_metadata: Default::default(),
        };
        let (data, _) = encode_truecolor(&reference, &reference.pixels).unwrap();
        assert_eq!(
            crate::decode_baseline(&data).unwrap().rgba().unwrap(),
            reference.rgba().unwrap()
        );
    }

    #[test]
    fn all_gray_levels_survive_exact_representation_optimization() {
        let reference = Reference {
            pixels: RgbImage::from_fn(256, 64, |x, y| {
                let mut n = (x + y * 256)
                    .wrapping_mul(747796405)
                    .wrapping_add(2891336453);
                n ^= n >> 16;
                image::Rgb([n as u8; 3])
            }),
            alpha: None,
            source_format: "png",
            jpeg_metadata: Default::default(),
        };
        let data = crate::encode_png_lossless(&reference).unwrap();
        let decoded = crate::decode_baseline(&data).unwrap();
        assert_eq!(decoded.pixels, reference.pixels);
        assert!(decoded.alpha.is_none());
        assert!(
            data.len()
                < encode_truecolor(&reference, &reference.pixels)
                    .unwrap()
                    .0
                    .len()
        );
        assert_eq!(
            data[25], 0,
            "full-range gray data needs no RGB or palette overhead"
        );
    }

    #[test]
    fn close_sparse_colors_and_alpha_are_not_merged_by_histogram_cells() {
        let colors = [[11, 12, 13], [12, 13, 14], [13, 14, 15], [14, 15, 16]];
        let reference = Reference {
            pixels: RgbImage::from_fn(65, 33, |x, y| {
                image::Rgb(colors[((x + y * 65) % 4) as usize])
            }),
            alpha: Some(image::GrayImage::from_fn(65, 33, |x, y| {
                image::Luma([((x + y) % 7 * 40) as u8])
            })),
            source_format: "png",
            jpeg_metadata: Default::default(),
        };
        let data = crate::encode_png_lossless(&reference).unwrap();
        let decoded = crate::decode_baseline(&data).unwrap();
        assert_eq!(decoded.rgba().unwrap(), reference.rgba().unwrap());
    }
}

#[cfg(test)]
mod seed_reuse_tests {
    use super::*;
    fn original_train_from_histogram(hist: &Histogram, count: usize) -> Vec<[u8; 3]> {
        let bins = &hist.bins;
        if bins.is_empty() {
            return vec![[0, 0, 0]];
        }
        // Deterministic farthest-point seeds with tempered population weighting.
        // Pure population medians can spend all small-palette slots on neutrals and
        // merge rare saturated colors (e.g. a red stamp) into the background.
        let first = bins
            .iter()
            .enumerate()
            .max_by_key(|&(i, bin)| (bin.weight, std::cmp::Reverse(i)))
            .map_or(0, |(i, _)| i);
        let mut palette = vec![bins[first].rgb];
        let mut nearest = vec![u64::MAX; bins.len()];
        while palette.len() < count.min(bins.len()) {
            let last = color(palette[palette.len() - 1]);
            for (bin, error) in bins.iter().zip(&mut nearest) {
                *error = (*error).min(distance(bin.value, last));
            }
            let next = bins
                .iter()
                .enumerate()
                .max_by_key(|&(i, bin)| {
                    (nearest[i] * bin.weight.isqrt().max(1), std::cmp::Reverse(i))
                })
                .map_or(0, |(i, _)| i);
            if nearest[next] == 0 {
                break;
            }
            palette.push(bins[next].rgb);
        }
        // Refine on the weighted histogram, not on every pixel for every iteration.
        for _ in 0..5 {
            let values: Vec<_> = palette.iter().copied().map(color).collect();
            let mut sums = vec![[0u64; 4]; palette.len()];
            for bin in bins {
                let chosen = values
                    .iter()
                    .enumerate()
                    .min_by_key(|&(i, &v)| (distance(v, bin.value), i))
                    .map_or(0, |(i, _)| i);
                let sum = &mut sums[chosen];
                for (c, channel) in sum[..3].iter_mut().enumerate() {
                    *channel += u64::from(bin.rgb[c]) * bin.weight;
                }
                sum[3] += bin.weight;
            }
            let mut changed = false;
            for (center, sum) in palette.iter_mut().zip(sums) {
                if sum[3] > 0 {
                    let new = std::array::from_fn(|c| ((sum[c] + sum[3] / 2) / sum[3]) as u8);
                    changed |= *center != new;
                    *center = new;
                }
            }
            if !changed {
                break;
            }
        }
        palette.sort_unstable();
        palette.dedup();
        palette
    }

    #[test]
    fn cached_training_matches_original_with_all_seed_counts_and_alpha_weights() {
        for alpha_mode in 0..4 {
            let reference = Reference {
                pixels: RgbImage::from_fn(53, 47, |x, y| {
                    image::Rgb([
                        (x * 37 + y * 11) as u8,
                        (y * 19 + x * 7) as u8,
                        (x * 13 + y * 23) as u8,
                    ])
                }),
                alpha: (alpha_mode > 0).then(|| {
                    image::GrayImage::from_fn(53, 47, |x, y| {
                        image::Luma([match alpha_mode {
                            1 => 0,
                            2 => ((x * 17 + y * 31) % 256) as u8,
                            _ => 255,
                        }])
                    })
                }),
                source_format: "png",
                jpeg_metadata: Default::default(),
            };
            let analysis =
                Analysis::for_reference(&reference, crate::resources::DEFAULT_MEMORY_BYTES)
                    .unwrap();
            let hist = Histogram::new(&reference, &analysis);
            for count in [16, 256, 128, 64, 32, 16, 12, 8, 6, 5, 4, 2, 1, 0, 256] {
                assert_eq!(
                    train_from_histogram(&hist, count),
                    original_train_from_histogram(&hist, count),
                    "count={count}, alpha={alpha_mode}"
                );
            }
            for bin in &hist.bins {
                assert_eq!(bin.seed_weight, bin.weight.isqrt().max(1));
            }
        }
    }
}

#[cfg(test)]
mod light_detail_tests {
    use super::*;
    #[test]
    fn bright_pixel_noise_does_not_enable_the_flat_background_policy() {
        let reference = Reference {
            pixels: RgbImage::from_fn(67, 53, |x, y| {
                image::Rgb([
                    224 + ((x * 7 + y * 3) % 32) as u8,
                    224 + ((x * 5 + y * 11) % 32) as u8,
                    224 + ((x * 13 + y * 7) % 32) as u8,
                ])
            }),
            alpha: None,
            source_format: "png",
            jpeg_metadata: Default::default(),
        };
        let a =
            Analysis::for_reference(&reference, crate::resources::DEFAULT_MEMORY_BYTES).unwrap();
        assert!(!light_detail(&reference, &a));
    }
    #[test]
    fn indexed_preview_rejects_bad_dimensions_and_bounds_extremely_wide_rows() {
        let colors = [[255; 3]];
        let budget = crate::resources::DEFAULT_MEMORY_BYTES;
        assert!(final_indexed_preview_price(&[], &colors, 0, 0, budget).is_err());
        assert!(final_indexed_preview_price(&[0], &colors, 2, 1, budget).is_err());
        let wide = vec![0; 600_000];
        assert_eq!(
            final_indexed_preview_price(&wide, &colors, 600_000, 1, budget).unwrap(),
            usize::MAX
        );
    }
    use crate::{analysis::opaque::OpaqueContext, quality::Strength};

    fn faint_lines() -> Reference {
        Reference {
            pixels: RgbImage::from_fn(127, 97, |x, _| {
                let shade = if x % 8 == 3 { 250 } else { 254 };
                image::Rgb([shade; 3])
            }),
            alpha: None,
            source_format: "png",
            jpeg_metadata: Default::default(),
        }
    }

    #[test]
    fn detector_uses_dense_light_structure_not_plain_white_or_transparency() {
        let mut reference = faint_lines();
        let a =
            Analysis::for_reference(&reference, crate::resources::DEFAULT_MEMORY_BYTES).unwrap();
        assert!(light_detail(&reference, &a));
        let hist = Histogram::new(&reference, &a);
        assert!(hist.protects_light_detail());
        assert_ne!(training_key([250; 3], true), training_key([254; 3], true));
        assert_eq!(training_key([250; 3], false), training_key([254; 3], false));
        reference.alpha = Some(image::GrayImage::from_pixel(127, 97, image::Luma([127])));
        let a =
            Analysis::for_reference(&reference, crate::resources::DEFAULT_MEMORY_BYTES).unwrap();
        assert!(!light_detail(&reference, &a));
        reference.alpha = None;
        reference.pixels.fill(255);
        let a =
            Analysis::for_reference(&reference, crate::resources::DEFAULT_MEMORY_BYTES).unwrap();
        assert!(!light_detail(&reference, &a));
    }

    #[test]
    fn sampled_detection_does_not_alias_periodic_faint_lines() {
        for (width, height) in [(512, 128), (1024, 64), (2048, 32)] {
            for phase in 0..8 {
                let reference = Reference {
                    pixels: RgbImage::from_fn(width, height, |x, _| {
                        image::Rgb([if x % 8 == phase { 250 } else { 254 }; 3])
                    }),
                    alpha: None,
                    source_format: "png",
                    jpeg_metadata: Default::default(),
                };
                let analysis =
                    Analysis::for_reference(&reference, crate::resources::DEFAULT_MEMORY_BYTES)
                        .unwrap();
                assert!(
                    light_detail(&reference, &analysis),
                    "{width}x{height} phase={phase}"
                );
            }
        }
    }

    #[test]
    fn protected_mapping_keeps_a_bounded_cache_when_the_reuse_sample_is_cold() {
        let reference = faint_lines();
        let analysis =
            Analysis::for_reference(&reference, crate::resources::DEFAULT_MEMORY_BYTES).unwrap();
        let mut hist = Histogram::new(&reference, &analysis);
        assert!(hist.protects_light_detail());
        hist.cache_has_reuse = false;
        let palette = train_from_histogram(&hist, 32);
        let mut mapper = Mapper::with_histogram(&reference, &hist, &palette, true);
        assert_eq!(mapper.nearest_cache.len(), 65536);
        let context = OpaqueContext::new(&analysis, Strength::default().limits()).unwrap();
        let (_, score) = mapper
            .map_scored_indices(&reference, &analysis, 0, None, &context)
            .unwrap();
        assert_eq!(score.loss, 0.0);
    }

    #[test]
    fn bounded_neighbors_keep_edges_that_legacy_coherence_erases() {
        let reference = Reference {
            pixels: RgbImage::from_fn(127, 97, |x, _| {
                image::Rgb([if x % 24 == 3 { 242 } else { 254 }; 3])
            }),
            alpha: None,
            source_format: "png",
            jpeg_metadata: Default::default(),
        };
        let analysis =
            Analysis::for_reference(&reference, crate::resources::DEFAULT_MEMORY_BYTES).unwrap();
        let hist = Histogram::new(&reference, &analysis);
        assert!(hist.protects_light_detail());
        let palette = train_from_histogram(&hist, 32);
        let limits = Strength::default().limits();
        let mut legacy = Mapper::new(&reference, &palette, true);
        let (_, erased) = legacy.map(&reference, &analysis, 1024);
        assert_ne!(erased, reference.pixels);
        assert!(limits.accepts(&analysis.score(&erased).unwrap()));
        let mut mapper = Mapper::with_histogram(&reference, &hist, &palette, true);
        mapper.set_neighbor_ceiling(limits.pixel * 8.0);
        let expected = mapper.map(&reference, &analysis, 1024);
        assert_eq!(expected.1, reference.pixels);
        let nearest = mapper.map(&reference, &analysis, 0).0;
        let context = OpaqueContext::new(&analysis, limits).unwrap();
        for reused in [None, Some(nearest.as_slice())] {
            let (indices, score) = mapper
                .map_scored_indices(&reference, &analysis, 1024, reused, &context)
                .unwrap();
            assert_eq!(indices, expected.0);
            assert_eq!(score.loss, 0.0);
        }
        let strong = Strength::new(100).unwrap().limits();
        mapper.set_neighbor_ceiling(strong.pixel * 8.0);
        let (_, stronger) = mapper.map(&reference, &analysis, 8192);
        assert_ne!(stronger, reference.pixels);
        assert!(strong.accepts(&analysis.score(&stronger).unwrap()));
    }

    #[test]
    fn compact_light_bins_cover_every_near_white_rgb_without_overflow() {
        for r in 224..=255 {
            for g in 224..=255 {
                for b in 224..=255 {
                    assert!((32768..32804).contains(&training_key([r, g, b], true)));
                }
            }
        }
    }

    #[test]
    fn bounded_fast_and_generic_maps_agree_across_color_counts_and_reused_nearest() {
        let reference = Reference {
            pixels: RgbImage::from_fn(67, 53, |x, y| {
                let x = x / 4;
                let y = y / 4;
                image::Rgb([
                    224 + ((x * 7 + y * 3) % 32) as u8,
                    224 + ((x * 5 + y * 11) % 32) as u8,
                    224 + ((x * 13 + y * 7) % 32) as u8,
                ])
            }),
            alpha: None,
            source_format: "png",
            jpeg_metadata: Default::default(),
        };
        let analysis =
            Analysis::for_reference(&reference, crate::resources::DEFAULT_MEMORY_BYTES).unwrap();
        let hist = Histogram::new(&reference, &analysis);
        assert!(hist.protects_light_detail());
        let limits = Strength::default().limits();
        for count in [2, 4, 16, 32, 64, 256] {
            let palette = train_from_histogram(&hist, count);
            let mut mapper = Mapper::with_histogram(&reference, &hist, &palette, true);
            mapper.set_neighbor_ceiling(limits.pixel * 8.0);
            let nearest = mapper.map(&reference, &analysis, 0).0;
            for coherence in [0, 64, 256, 1024, 8192] {
                let expected = mapper.map(&reference, &analysis, coherence);
                let score = analysis.score(&expected.1).unwrap();
                let context = OpaqueContext::new(&analysis, limits).unwrap();
                for reuse in [None, Some(nearest.as_slice())] {
                    match mapper
                        .map_scored_indices(&reference, &analysis, coherence, reuse, &context)
                    {
                        Some((indices, actual)) => {
                            assert!(limits.accepts(&score));
                            assert_eq!(indices, expected.0, "count={count}, coherence={coherence}");
                            assert!((actual.loss - score.loss).abs() < 1e-9);
                        }
                        None => assert!(!limits.accepts(&score), "unexpected fast rejection"),
                    };
                }
            }
        }
    }
    #[test]
    fn a_tight_neighbor_ceiling_never_excludes_the_nearest_color() {
        let reference = faint_lines();
        let analysis =
            Analysis::for_reference(&reference, crate::resources::DEFAULT_MEMORY_BYTES).unwrap();
        let hist = Histogram::new(&reference, &analysis);
        let palette = [[0; 3], [224; 3]];
        let mut mapper = Mapper::with_histogram(&reference, &hist, &palette, true);
        mapper.set_neighbor_ceiling(0.0);
        let (_, mapped) = mapper.map(&reference, &analysis, 1024);
        assert!(mapped.pixels().all(|p| p.0 == [224; 3]));
    }
}

#[inline]
fn nearest_uncached_cands(value: [i32; 3], cands: &[[i16; 4]], idxs: &[u8]) -> (u8, u64) {
    debug_assert_eq!(cands.len(), idxs.len());
    let mut best_key = u32::MAX;
    let mut j = 0usize;

    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    if cands.len() >= 4 {
        use core::arch::wasm32::*;
        unsafe {
            let vy2 = (value[0] * 2) as i16;
            let vco = value[1] as i16;
            let vcg = value[2] as i16;
            let q = i16x8(vy2, vco, vcg, 0, vy2, vco, vcg, 0);
            let mut best4 = i32x4_splat(i32::MAX);
            let chunks = cands.len() / 4;
            let cand_ptr = cands.as_ptr().cast::<v128>();
            while j < chunks {
                let c01 = v128_load(cand_ptr.add(j * 2));
                let c23 = v128_load(cand_ptr.add(j * 2 + 1));
                let d01 = i16x8_sub(c01, q);
                let d23 = i16x8_sub(c23, q);
                let sq01 = i32x4_dot_i16x8(d01, d01);
                let sq23 = i32x4_dot_i16x8(d23, d23);
                let dist01 = i32x4_add(sq01, i32x4_shuffle::<1, 0, 3, 2>(sq01, sq01));
                let dist23 = i32x4_add(sq23, i32x4_shuffle::<1, 0, 3, 2>(sq23, sq23));
                let dists = i32x4_shuffle::<0, 2, 4, 6>(dist01, dist23);
                let idx4 = u32x4_extend_low_u16x8(u16x8_extend_low_u8x16(v128_load32_zero(
                    idxs.as_ptr().add(j * 4).cast(),
                )));
                let keys = v128_or(i32x4_shl(dists, 8), idx4);
                best4 = i32x4_min(best4, keys);
                j += 1;
            }
            let m2 = i32x4_min(best4, i32x4_shuffle::<2, 3, 0, 1>(best4, best4));
            let m1 = i32x4_min(m2, i32x4_shuffle::<1, 0, 3, 2>(m2, m2));
            best_key = i32x4_extract_lane::<0>(m1) as u32;
            j *= 4;
        }
    }

    let (vy2, vco, vcg) = (2 * value[0], value[1], value[2]);
    while j < cands.len() {
        let [cy2, cco, ccg, _] = cands[j];
        let dy = vy2 - i32::from(cy2);
        let dco = vco - i32::from(cco);
        let dcg = vcg - i32::from(ccg);
        let dist = (dy * dy + dco * dco + dcg * dcg) as u32;
        let packed = (dist << 8) | u32::from(idxs[j]);
        best_key = best_key.min(packed);
        j += 1;
    }
    ((best_key & 0xff) as u8, u64::from(best_key >> 8))
}

pub(crate) fn encode_fixed_indexed(
    indices: &[u8],
    palette: &[[u8; 3]],
    width: u32,
    height: u32,
    filter: &'static str,
) -> Result<(Vec<u8>, &'static str), Error> {
    let colors: Vec<u8> = palette.iter().flatten().copied().collect();
    let layout = PngLayout {
        width,
        height,
        depth: png::BitDepth::Eight,
        color_type: png::ColorType::Indexed,
        indexed: Some((&colors, &[])),
    };
    let kind = FILTERS
        .iter()
        .find(|entry| entry.1 == filter)
        .ok_or(Error::Argument("unknown preview filter"))?
        .0;
    Ok((encode_with_filter(indices, layout, kind, 0)?, filter))
}

pub(crate) fn encode_fixed_indexed_libdeflate(
    indices: &[u8],
    palette: &[[u8; 3]],
    width: u32,
    height: u32,
    filter: &'static str,
    level: u8,
) -> Result<(Vec<u8>, usize), Error> {
    let colors: Vec<u8> = palette.iter().flatten().copied().collect();
    let layout = crate::png_encode::PngLayout {
        width,
        height,
        depth: png::BitDepth::Eight,
        color_type: png::ColorType::Indexed,
        indexed: Some((&colors, &[])),
    };
    let kind = FILTERS
        .iter()
        .find(|entry| entry.1 == filter)
        .ok_or(Error::Argument("unknown preview filter"))?
        .0;
    crate::png_encode::encode_with_filter_stats(indices, layout, kind, level)
}

/// Price only a bounded set of rows with the actual large-PNG backend.
pub(crate) fn final_indexed_preview_price(
    indices: &[u8],
    colors: &[[u8; 3]],
    width: u32,
    height: u32,
    budget: u64,
) -> Result<usize, Error> {
    let w = width as usize;
    let h = height as usize;
    if w == 0 || h == 0 || w.checked_mul(h) != Some(indices.len()) {
        return Err(Error::Argument("invalid indexed preview dimensions"));
    }
    const SAMPLE_BYTES: usize = 512 * 1024;
    if w > SAMPLE_BYTES {
        return Ok(usize::MAX);
    }
    let strips = (SAMPLE_BYTES / w).clamp(1, 8);
    let rows = (SAMPLE_BYTES / w.saturating_mul(strips).max(1))
        .clamp(1, 16)
        .min(h);
    let mut sample = Vec::with_capacity(w * strips * rows);
    for strip in 0..strips {
        let start = strip * (h - rows) / (strips - 1).max(1);
        sample.extend_from_slice(&indices[start * w..(start + rows) * w]);
    }
    let sample_height = strips * rows;
    if sample.len().saturating_add(sample_height) as u64 > budget / 4 {
        return Ok(usize::MAX);
    }
    let (data, zlib_bytes) =
        encode_fixed_indexed_libdeflate(&sample, colors, width, sample_height as u32, "none", 6)?;
    let overhead = data.len().saturating_sub(zlib_bytes);
    Ok(zlib_bytes
        .saturating_mul(h)
        .div_ceil(sample_height)
        .saturating_add(overhead))
}
