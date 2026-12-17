use super::{Analysis, Mapper, Reference, distance, key};
use crate::analysis::opaque::{OpaqueContext, OpaqueScorer};
mod rows;

impl Mapper<'_> {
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

    pub(crate) fn map_scored_indices_cached(
        &mut self,
        reference: &Reference,
        analysis: &Analysis,
        coherence: u32,
        nearest_cached: Option<(&[u8], &[u32])>,
        save_zero_dists: bool,
        context: &OpaqueContext<'_>,
    ) -> Option<(Vec<u8>, Option<Vec<u32>>, crate::analysis::Score)> {
        debug_assert!(reference.alpha.is_none());
        self.captured_tiles.clear();
        let width = reference.pixels.width() as usize;
        let len = analysis.colors.len();
        self.scratch_err.resize(width, 0);
        self.scratch_res.resize(width, 0);
        let mut scorer = context.start();

        let mut indices = Vec::with_capacity((width * 16).min(len));
        let mut zero_dists = Vec::with_capacity(if save_zero_dists {
            (width * 16).min(len)
        } else {
            0
        });
        // Only the nearest color and the two neighbors can win exact mapping.
        let ok = if let Some((nearest, distances)) = nearest_cached {
            let cached = if distances.len() >= len {
                Self::map_cached_coherence_rows::<true>
            } else {
                Self::map_cached_coherence_rows::<false>
            };
            cached(
                self,
                reference,
                analysis,
                u64::from(coherence),
                nearest,
                distances,
                &mut indices,
                &mut scorer,
            )
        } else if !self.two_nearest.is_empty() {
            self.map_approximate_rows(reference, analysis, coherence, &mut indices, &mut scorer)
        } else if coherence == 0 {
            let zero = match (!self.nearest_cache.is_empty(), save_zero_dists) {
                (true, true) => Self::map_zero_coherence_rows::<true, true>,
                (true, false) => Self::map_zero_coherence_rows::<true, false>,
                (false, true) => Self::map_zero_coherence_rows::<false, true>,
                (false, false) => Self::map_zero_coherence_rows::<false, false>,
            };
            zero(
                self,
                reference,
                analysis,
                &mut indices,
                &mut zero_dists,
                &mut scorer,
            )
        } else {
            self.map_exact_rows(reference, analysis, coherence, &mut indices, &mut scorer)
        };
        if !ok {
            return None;
        }
        let (score, tiles) = scorer.finish_with_tiles();
        self.captured_tiles = tiles;
        Some((
            indices,
            (!zero_dists.is_empty()).then_some(zero_dists),
            score,
        ))
    }

    fn map_exact_rows(
        &mut self,
        reference: &Reference,
        analysis: &Analysis,
        coherence: u32,
        indices: &mut Vec<u8>,
        scorer: &mut OpaqueScorer<'_>,
    ) -> bool {
        let width = reference.pixels.width() as usize;
        let height = reference.pixels.height() as usize;
        let coh = u64::from(coherence);
        let weights = &analysis.weights;
        let raw = reference.pixels.as_raw();
        let all_ref = analysis.colors.slice();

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
                return false;
            }
        }

        true
    }

    fn map_approximate_rows(
        &mut self,
        reference: &Reference,
        analysis: &Analysis,
        coherence: u32,
        indices: &mut Vec<u8>,
        scorer: &mut OpaqueScorer<'_>,
    ) -> bool {
        let width = reference.pixels.width() as usize;
        let height = reference.pixels.height() as usize;
        // Fast 4-candidate path for opaque non-exact mode (`cell_two_nearest`):
        // exact candidate set is `{c0, c1} U {left, up}`, matching bitmask order.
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
                return false;
            }
        }

        true
    }
}
