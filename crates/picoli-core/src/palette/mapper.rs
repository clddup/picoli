use super::histogram::{Histogram, cache_has_reuse, key};
use crate::{
    Reference,
    analysis::{Analysis, color, distance},
};

mod mapping;
mod scored;

pub(crate) use mapping::map;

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
    pub(super) nearest_cache: Vec<u64>,
    scratch_err: Vec<u32>,
    scratch_res: Vec<i32>,
    bounded_neighbors: bool,
    captured_tiles: Vec<(u64, u64)>,
    neighbor_ceiling: [u64; 9],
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
        let mut mapper = Self {
            palette,
            values,
            masks: vec![[0; 4]; if exact { 32768 } else { 0 }],
            cell_cands: Vec::new(),
            cell_idxs: Vec::new(),
            cell_ranges: vec![(0, 0); if exact { 32768 } else { 0 }],
            two_nearest: vec![[0; 2]; if exact { 0 } else { 32768 }],
            nearest_cache: if reuse { vec![0u64; 65536] } else { Vec::new() },
            scratch_err: Vec::new(),
            scratch_res: Vec::new(),
            bounded_neighbors: false,
            captured_tiles: Vec::new(),
            neighbor_ceiling: std::array::from_fn(|i| 256 / i.max(1) as u64),
        };
        for &cell in seen {
            let k = usize::from(cell);
            let low = [
                ((k >> 10) & 31) as i32 * 8,
                ((k >> 5) & 31) as i32 * 8,
                (k & 31) as i32 * 8,
            ];
            if exact {
                mapper.prepare_exact_cell(k, low);
            } else {
                mapper.prepare_two_nearest(k, low);
            }
        }
        mapper
    }

    fn prepare_exact_cell(&mut self, k: usize, low: [i32; 3]) {
        let values = &self.values;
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
        let mut bounds = [0u64; 256];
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
            bounds[i] = near;
            upper = upper.min(far);
        }
        let start = self.cell_cands.len() as u32;
        for (i, &lower) in bounds[..values.len()].iter().enumerate() {
            if lower <= upper {
                self.masks[k][i / 64] |= 1 << (i % 64);
                let [y, co, cg] = values[i];
                self.cell_cands
                    .push([(2 * y) as i16, co as i16, cg as i16, 0]);
                self.cell_idxs.push(i as u8);
            }
        }
        self.cell_ranges[k] = (start, self.cell_cands.len() as u32);
    }

    fn prepare_two_nearest(&mut self, k: usize, low: [i32; 3]) {
        let representative = color(low.map(|c| (c + 4) as u8));
        let mut best = [(u64::MAX, 0usize); 2];
        for (i, &v) in self.values.iter().enumerate() {
            let entry = (distance(v, representative), i);
            if entry < best[0] {
                best[1] = best[0];
                best[0] = entry;
            } else if entry < best[1] {
                best[1] = entry;
            }
        }
        self.two_nearest[k] = [best[0].1 as u8, best[1].1 as u8];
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

#[cfg(test)]
mod mapping_tests;
