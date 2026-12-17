use super::{Analysis, Mapper, Reference, distance, key};
impl Mapper<'_> {
    pub(super) fn map_zero_coherence_rows<const USE_CACHE: bool, const SAVE_DISTS: bool>(
        &mut self,
        reference: &Reference,
        analysis: &Analysis,
        indices: &mut Vec<u8>,
        zero_dists: &mut Vec<u32>,
        scorer: &mut crate::analysis::opaque::OpaqueScorer<'_>,
    ) -> bool {
        let width = reference.pixels.width() as usize;
        let height = reference.pixels.height() as usize;
        let all_ref = analysis.colors.slice();
        let weights = &analysis.weights;
        let raw = reference.pixels.as_raw();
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
    pub(super) fn map_cached_coherence_rows<const HAS_DISTS: bool>(
        &mut self,
        reference: &Reference,
        analysis: &Analysis,
        coh: u64,
        nearest: &[u8],
        cached_dists: &[u32],
        indices: &mut Vec<u8>,
        scorer: &mut crate::analysis::opaque::OpaqueScorer<'_>,
    ) -> bool {
        let width = reference.pixels.width() as usize;
        let height = reference.pixels.height() as usize;
        let all_ref = analysis.colors.slice();
        let weights = &analysis.weights;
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
}
