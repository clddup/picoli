//! Exact streaming opaque scoring for palette mapping; alpha uses the existing
//! background-composited scorer. Only final denominators and complete tiles may
//! reject a candidate. No image-quality threshold is changed here.
use super::{Analysis, Score, distance};
use crate::quality::Limits;

pub(crate) struct OpaqueContext<'a> {
    analysis: &'a Analysis,
    limits: Option<Limits>,
    final_weight: u64,
    capture_tiles: bool,
}

impl<'a> OpaqueContext<'a> {
    pub(crate) fn new(analysis: &'a Analysis, limits: Limits) -> Option<Self> {
        Self::new_optional(analysis, Some(limits))
    }

    pub(crate) fn new_optional(analysis: &'a Analysis, limits: Option<Limits>) -> Option<Self> {
        if analysis.alpha.is_some() {
            return None;
        }
        let final_weight = if limits.is_some() {
            analysis
                .weights
                .iter()
                .map(|&w| u64::from(w))
                .sum::<u64>()
                .max(1)
        } else {
            1
        };
        Some(Self {
            analysis,
            limits,
            capture_tiles: false,
            final_weight,
        })
    }

    pub(crate) fn with_tiles(mut self, enabled: bool) -> Self {
        self.capture_tiles = enabled;
        self
    }

    pub(crate) fn start(&self) -> OpaqueScorer<'a> {
        let width = self.analysis.dimensions.0 as usize;
        OpaqueScorer {
            analysis: self.analysis,
            limits: self.limits,
            final_weight: self.final_weight,
            previous_res: vec![0; width],
            tile_row: vec![(0, 0); width.div_ceil(16)],
            left_res: 0,
            x: 0,
            y: 0,
            pixel_error: 0,
            edge_error: 0,
            total_weight: 0,
            worst_tile_error: 0.0,
            completed_tiles: if self.capture_tiles {
                vec![
                    (0, 0);
                    width.div_ceil(16) * (self.analysis.dimensions.1 as usize).div_ceil(16)
                ]
            } else {
                Vec::new()
            },
        }
    }
}

pub(crate) struct OpaqueScorer<'a> {
    analysis: &'a Analysis,
    limits: Option<Limits>,
    final_weight: u64,
    previous_res: Vec<i32>,
    tile_row: Vec<(u64, u64)>,
    left_res: i32,
    x: usize,
    y: usize,
    pixel_error: u64,
    edge_error: u64,
    total_weight: u64,
    worst_tile_error: f64,
    completed_tiles: Vec<(u64, u64)>,
}

impl OpaqueScorer<'_> {
    pub(crate) fn push_rgb_rows(&mut self, start_index: usize, rgb_rows: &[u8]) -> bool {
        let width = self.analysis.dimensions.0 as usize;
        let height = self.analysis.dimensions.1 as usize;
        let mut index = start_index;
        let all_ref = self.analysis.colors.slice();
        let all_weights = &self.analysis.weights;
        for row in rgb_rows.chunks_exact(width * 3) {
            debug_assert_eq!(index, self.y * width);
            let y = self.y;
            let has_up = y > 0;
            let finish_tile_row = (y + 1).is_multiple_of(16) || y + 1 == height;
            let row_ref = &all_ref[index..index + width];
            let row_weights = &all_weights[index..index + width];
            let mut left_res = 0i32;

            for (tx, tile) in self.tile_row.iter_mut().enumerate() {
                let x_start = tx * 16;
                let x_end = (x_start + 16).min(width);

                #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
                let (tile_px_err, tile_wt, chunk_edge_err, next_left_res) =
                    if x_end - x_start == 16 && has_up {
                        // SAFETY: chunk_len == 16 ensures exact 16-pixel bounds for all slices.
                        unsafe {
                            score_tile16_wasm(
                                &row[x_start * 3..x_end * 3],
                                &row_ref[x_start..x_end],
                                &row_weights[x_start..x_end],
                                &mut self.previous_res[x_start..x_end],
                                left_res,
                                tx == 0,
                            )
                        }
                    } else {
                        score_tile_scalar(
                            &row[x_start * 3..x_end * 3],
                            &row_ref[x_start..x_end],
                            &row_weights[x_start..x_end],
                            &mut self.previous_res[x_start..x_end],
                            left_res,
                            tx == 0,
                            has_up,
                        )
                    };

                #[cfg(not(all(target_arch = "wasm32", target_feature = "simd128")))]
                let (tile_px_err, tile_wt, chunk_edge_err, next_left_res) = score_tile_scalar(
                    &row[x_start * 3..x_end * 3],
                    &row_ref[x_start..x_end],
                    &row_weights[x_start..x_end],
                    &mut self.previous_res[x_start..x_end],
                    left_res,
                    tx == 0,
                    has_up,
                );

                left_res = next_left_res;
                tile.0 += tile_px_err;
                tile.1 += tile_wt;
                self.pixel_error += tile_px_err;
                self.total_weight += tile_wt;
                self.edge_error += chunk_edge_err;

                if finish_tile_row {
                    let tile_err = tile.0 as f64 / tile.1.max(1) as f64;
                    if let Some(limits) = self.limits
                        && tile_err > limits.tile
                    {
                        return false;
                    }
                    self.worst_tile_error = self.worst_tile_error.max(tile_err);
                    if !self.completed_tiles.is_empty() {
                        self.completed_tiles[(y >> 4) * width.div_ceil(16) + tx] = *tile;
                    }
                    *tile = (0, 0);
                }
            }

            index += width;
            self.left_res = left_res;
            self.x = 0;
            self.y = y + 1;
            if let Some(limits) = self.limits
                && (self.pixel_error as f64 / self.final_weight as f64 > limits.pixel
                    || self.edge_error as f64 / self.final_weight as f64 > limits.edge)
            {
                return false;
            }
        }
        true
    }

    pub(crate) fn push_precomputed_row(&mut self, row_err: &[u32], row_res: &[i32]) -> bool {
        let width = self.analysis.dimensions.0 as usize;
        let height = self.analysis.dimensions.1 as usize;
        debug_assert_eq!(self.x, 0);
        debug_assert_eq!(row_err.len(), width);
        debug_assert_eq!(row_res.len(), width);
        let y = self.y;
        let index = y * width;
        let has_up = y > 0;
        let finish_tile_row = (y + 1).is_multiple_of(16) || y + 1 == height;
        let row_weights = &self.analysis.weights[index..index + width];
        let mut left_res = 0i32;

        for (tx, tile) in self.tile_row.iter_mut().enumerate() {
            let x_start = tx * 16;
            let x_end = (x_start + 16).min(width);

            #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
            let (tile_px_err, tile_wt, chunk_edge_err, next_left_res) =
                if x_end - x_start == 16 && has_up {
                    // SAFETY: chunk_len == 16 ensures exact 16-pixel bounds for all slices.
                    unsafe {
                        score_precomputed_tile16_wasm(
                            &row_err[x_start..x_end],
                            &row_res[x_start..x_end],
                            &row_weights[x_start..x_end],
                            &mut self.previous_res[x_start..x_end],
                            left_res,
                            tx == 0,
                        )
                    }
                } else {
                    score_precomputed_tile_scalar(
                        &row_err[x_start..x_end],
                        &row_res[x_start..x_end],
                        &row_weights[x_start..x_end],
                        &mut self.previous_res[x_start..x_end],
                        left_res,
                        tx == 0,
                        has_up,
                    )
                };

            #[cfg(not(all(target_arch = "wasm32", target_feature = "simd128")))]
            let (tile_px_err, tile_wt, chunk_edge_err, next_left_res) =
                score_precomputed_tile_scalar(
                    &row_err[x_start..x_end],
                    &row_res[x_start..x_end],
                    &row_weights[x_start..x_end],
                    &mut self.previous_res[x_start..x_end],
                    left_res,
                    tx == 0,
                    has_up,
                );

            left_res = next_left_res;
            tile.0 += tile_px_err;
            tile.1 += tile_wt;
            self.pixel_error += tile_px_err;
            self.total_weight += tile_wt;
            self.edge_error += chunk_edge_err;

            if finish_tile_row {
                let tile_err = tile.0 as f64 / tile.1.max(1) as f64;
                if let Some(limits) = self.limits
                    && tile_err > limits.tile
                {
                    return false;
                }
                self.worst_tile_error = self.worst_tile_error.max(tile_err);
                if !self.completed_tiles.is_empty() {
                    self.completed_tiles[(y >> 4) * width.div_ceil(16) + tx] = *tile;
                }
                *tile = (0, 0);
            }
        }

        self.left_res = left_res;
        self.y = y + 1;
        if let Some(limits) = self.limits
            && (self.pixel_error as f64 / self.final_weight as f64 > limits.pixel
                || self.edge_error as f64 / self.final_weight as f64 > limits.edge)
        {
            return false;
        }
        true
    }

    #[inline]
    pub(crate) fn push(&mut self, index: usize, candidate: [i32; 3]) -> bool {
        debug_assert_eq!(
            index,
            self.y * (self.analysis.dimensions.0 as usize) + self.x
        );
        let reference = self.analysis.colors.at(index);
        let weight = u64::from(self.analysis.weights[index]);
        let error = weight * distance(reference, candidate);
        self.push_precomputed(weight, error, reference[0] - candidate[0])
    }

    #[inline(always)]
    pub(crate) fn push_precomputed(&mut self, weight: u64, error: u64, res: i32) -> bool {
        let width = self.analysis.dimensions.0 as usize;
        let height = self.analysis.dimensions.1 as usize;
        let x = self.x;
        let y = self.y;
        self.pixel_error += error;
        self.total_weight += weight;
        let tile = &mut self.tile_row[x >> 4];
        tile.0 += error;
        tile.1 += weight;
        if x > 0 {
            let delta = i64::from(res - self.left_res);
            self.edge_error += weight * (delta * delta) as u64;
        }
        if y > 0 {
            let delta = i64::from(res - self.previous_res[x]);
            self.edge_error += weight * (delta * delta) as u64;
        }
        self.previous_res[x] = res;
        self.left_res = res;
        // All rows AND columns of this tile are now complete. A partial tile
        // ratio can fall and must never trigger rejection.
        if ((y + 1) & 15 == 0 || y + 1 == height) && ((x + 1) & 15 == 0 || x + 1 == width) {
            let error = tile.0 as f64 / tile.1.max(1) as f64;
            if let Some(limits) = self.limits
                && error > limits.tile
            {
                return false;
            }
            self.worst_tile_error = self.worst_tile_error.max(error);
            if !self.completed_tiles.is_empty() {
                self.completed_tiles[(y >> 4) * width.div_ceil(16) + (x >> 4)] = *tile;
            }
            *tile = (0, 0);
        }
        if x + 1 == width {
            self.x = 0;
            self.y = y + 1;
            if let Some(limits) = self.limits
                && (self.pixel_error as f64 / self.final_weight as f64 > limits.pixel
                    || self.edge_error as f64 / self.final_weight as f64 > limits.edge)
            {
                return false;
            }
        } else {
            self.x = x + 1;
        }
        true
    }

    pub(crate) fn finish(self) -> Score {
        self.finish_with_tiles().0
    }

    pub(crate) fn finish_with_tiles(self) -> (Score, Vec<(u64, u64)>) {
        let weighted_pixel_error = self.pixel_error as f64 / self.total_weight.max(1) as f64;
        let weighted_edge_error = self.edge_error as f64 / self.total_weight.max(1) as f64;
        let worst_tile_error = self.worst_tile_error;
        (
            Score {
                weighted_pixel_error,
                weighted_edge_error,
                worst_tile_error,
                loss: weighted_pixel_error + 2.0 * weighted_edge_error + 0.1 * worst_tile_error,
            },
            self.completed_tiles,
        )
    }
}

#[allow(clippy::too_many_arguments)]
#[inline(always)]
fn score_tile_scalar(
    rgb: &[u8],
    refs: &[[i16; 3]],
    weights: &[u8],
    prev_res: &mut [i32],
    mut left_res: i32,
    is_first_tile: bool,
    has_up: bool,
) -> (u64, u64, u64, i32) {
    let mut tile_px_err = 0u64;
    let mut tile_wt = 0u64;
    let mut edge_err = 0u64;
    for (x, (&w, &ref_ycc)) in weights.iter().zip(refs.iter()).enumerate() {
        let px = x * 3;
        let candidate = super::color([rgb[px], rgb[px + 1], rgb[px + 2]]);
        let reference = ref_ycc.map(i32::from);
        let weight = u64::from(w);
        let error = weight * distance(reference, candidate);
        tile_px_err += error;
        tile_wt += weight;
        let res = reference[0] - candidate[0];
        if !is_first_tile || x > 0 {
            let delta = i64::from(res - left_res);
            edge_err += weight * (delta * delta) as u64;
        }
        if has_up {
            let delta = i64::from(res - prev_res[x]);
            edge_err += weight * (delta * delta) as u64;
        }
        prev_res[x] = res;
        left_res = res;
    }
    (tile_px_err, tile_wt, edge_err, left_res)
}

#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
#[inline]
unsafe fn deinterleave_ref8(
    ptr: *const i16,
) -> (
    core::arch::wasm32::v128,
    core::arch::wasm32::v128,
    core::arch::wasm32::v128,
) {
    use core::arch::wasm32::*;
    unsafe {
        let s0 = v128_load(ptr.cast());
        let s1 = v128_load(ptr.add(8).cast());
        let s2 = v128_load(ptr.add(16).cast());
        let y05 = i16x8_shuffle::<0, 3, 6, 9, 12, 15, 0, 0>(s0, s1);
        let y = i16x8_shuffle::<0, 1, 2, 3, 4, 5, 10, 13>(y05, s2);
        let co04 = i16x8_shuffle::<1, 4, 7, 10, 13, 0, 0, 0>(s0, s1);
        let co = i16x8_shuffle::<0, 1, 2, 3, 4, 8, 11, 14>(co04, s2);
        let cg04 = i16x8_shuffle::<2, 5, 8, 11, 14, 0, 0, 0>(s0, s1);
        let cg = i16x8_shuffle::<0, 1, 2, 3, 4, 9, 12, 15>(cg04, s2);
        (y, co, cg)
    }
}

#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
#[inline]
unsafe fn score_tile16_wasm(
    rgb: &[u8],
    refs: &[[i16; 3]],
    weights: &[u8],
    prev_res: &mut [i32],
    left_res: i32,
    is_first_tile: bool,
) -> (u64, u64, u64, i32) {
    use core::arch::wasm32::*;
    debug_assert!(
        rgb.len() == 48 && refs.len() == 16 && weights.len() == 16 && prev_res.len() == 16
    );

    unsafe {
        let rgb_ptr = rgb.as_ptr().cast::<v128>();
        let v0 = v128_load(rgb_ptr);
        let v1 = v128_load(rgb_ptr.add(1));
        let v2 = v128_load(rgb_ptr.add(2));

        let r010 = i8x16_shuffle::<0, 3, 6, 9, 12, 15, 18, 21, 24, 27, 30, 0, 0, 0, 0, 0>(v0, v1);
        let r_u8 = i8x16_shuffle::<0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 17, 20, 23, 26, 29>(r010, v2);
        let g010 = i8x16_shuffle::<1, 4, 7, 10, 13, 16, 19, 22, 25, 28, 31, 0, 0, 0, 0, 0>(v0, v1);
        let g_u8 = i8x16_shuffle::<0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 18, 21, 24, 27, 30>(g010, v2);
        let b09 = i8x16_shuffle::<2, 5, 8, 11, 14, 17, 20, 23, 26, 29, 0, 0, 0, 0, 0, 0>(v0, v1);
        let b_u8 = i8x16_shuffle::<0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 16, 19, 22, 25, 28, 31>(b09, v2);

        let w_u8 = v128_load(weights.as_ptr().cast::<v128>());
        let (ry_lo, rco_lo, rcg_lo) = deinterleave_ref8(refs.as_ptr().cast::<i16>());
        let (ry_hi, rco_hi, rcg_hi) = deinterleave_ref8(refs.as_ptr().add(8).cast::<i16>());

        let c77 = i32x4_splat(77);
        let c150 = i32x4_splat(150);
        let c29 = i32x4_splat(29);

        let mut acc_px = i32x4_splat(0);
        let mut acc_edge = i32x4_splat(0);
        let mut acc_wt = i32x4_splat(0);
        let mut left_vec = i32x4_splat(left_res);

        let r16 = [u16x8_extend_low_u8x16(r_u8), u16x8_extend_high_u8x16(r_u8)];
        let g16 = [u16x8_extend_low_u8x16(g_u8), u16x8_extend_high_u8x16(g_u8)];
        let b16 = [u16x8_extend_low_u8x16(b_u8), u16x8_extend_high_u8x16(b_u8)];
        let w16 = [u16x8_extend_low_u8x16(w_u8), u16x8_extend_high_u8x16(w_u8)];
        let ry16 = [ry_lo, ry_hi];
        let rco16 = [rco_lo, rco_hi];
        let rcg16 = [rcg_lo, rcg_hi];
        let prev_ptr = prev_res.as_mut_ptr().cast::<v128>();

        for half in 0..2 {
            let (r_h, g_h, b_h, w_h) = (r16[half], g16[half], b16[half], w16[half]);
            let (ry_h, rco_h, rcg_h) = (ry16[half], rco16[half], rcg16[half]);

            let parts = [
                (
                    i32x4_extend_low_i16x8(r_h),
                    i32x4_extend_low_i16x8(g_h),
                    i32x4_extend_low_i16x8(b_h),
                    i32x4_extend_low_i16x8(w_h),
                    i32x4_extend_low_i16x8(ry_h),
                    i32x4_extend_low_i16x8(rco_h),
                    i32x4_extend_low_i16x8(rcg_h),
                ),
                (
                    i32x4_extend_high_i16x8(r_h),
                    i32x4_extend_high_i16x8(g_h),
                    i32x4_extend_high_i16x8(b_h),
                    i32x4_extend_high_i16x8(w_h),
                    i32x4_extend_high_i16x8(ry_h),
                    i32x4_extend_high_i16x8(rco_h),
                    i32x4_extend_high_i16x8(rcg_h),
                ),
            ];

            for (sub, (r, g, b, w, ref_y, ref_co, ref_cg)) in parts.into_iter().enumerate() {
                let group = half * 2 + sub;
                let cy = i32x4_shr(
                    i32x4_add(
                        i32x4_add(i32x4_mul(r, c77), i32x4_mul(g, c150)),
                        i32x4_mul(b, c29),
                    ),
                    8,
                );
                let cco = i32x4_sub(r, b);
                let ccg = i32x4_sub(g, i32x4_shr(i32x4_add(r, b), 1));

                let dy = i32x4_sub(ref_y, cy);
                let dco = i32x4_sub(ref_co, cco);
                let dcg = i32x4_sub(ref_cg, ccg);

                let dist = i32x4_add(
                    i32x4_shl(i32x4_mul(dy, dy), 2),
                    i32x4_add(i32x4_mul(dco, dco), i32x4_mul(dcg, dcg)),
                );
                acc_px = i32x4_add(acc_px, i32x4_mul(w, dist));
                acc_wt = i32x4_add(acc_wt, w);

                let prev4 = v128_load(prev_ptr.add(group));
                let up_d = i32x4_sub(dy, prev4);
                let up_e = i32x4_mul(w, i32x4_mul(up_d, up_d));
                v128_store(prev_ptr.add(group), dy);

                let left_prev = i32x4_shuffle::<7, 0, 1, 2>(dy, left_vec);
                let left_d = i32x4_sub(dy, left_prev);
                let lw = if is_first_tile && group == 0 {
                    i32x4_replace_lane::<0>(w, 0)
                } else {
                    w
                };
                let left_e = i32x4_mul(lw, i32x4_mul(left_d, left_d));
                acc_edge = i32x4_add(acc_edge, i32x4_add(up_e, left_e));
                left_vec = dy;
            }
        }

        #[inline(always)]
        fn sum4(v: v128) -> u64 {
            u64::from(u32x4_extract_lane::<0>(v))
                + u64::from(u32x4_extract_lane::<1>(v))
                + u64::from(u32x4_extract_lane::<2>(v))
                + u64::from(u32x4_extract_lane::<3>(v))
        }

        (
            sum4(acc_px),
            sum4(acc_wt),
            sum4(acc_edge),
            i32x4_extract_lane::<3>(left_vec),
        )
    }
}

pub(crate) fn score_image(
    analysis: &Analysis,
    candidate: &image::RgbImage,
    limits: Option<Limits>,
) -> Option<Score> {
    let context = OpaqueContext::new_optional(analysis, limits)?;
    let mut scorer = context.start();
    if !scorer.push_rgb_rows(0, candidate.as_raw()) {
        return None;
    }
    Some(scorer.finish())
}

#[allow(clippy::too_many_arguments)]
#[inline(always)]
fn score_precomputed_tile_scalar(
    errs: &[u32],
    ress: &[i32],
    weights: &[u8],
    prev_res: &mut [i32],
    mut left_res: i32,
    is_first_tile: bool,
    has_up: bool,
) -> (u64, u64, u64, i32) {
    let mut tile_px_err = 0u64;
    let mut tile_wt = 0u64;
    let mut edge_err = 0u64;
    for (x, ((&err, &res), &w)) in errs.iter().zip(ress.iter()).zip(weights.iter()).enumerate() {
        let weight = u64::from(w);
        tile_px_err += u64::from(err);
        tile_wt += weight;
        if !is_first_tile || x > 0 {
            let delta = i64::from(res - left_res);
            edge_err += weight * (delta * delta) as u64;
        }
        if has_up {
            let delta = i64::from(res - prev_res[x]);
            edge_err += weight * (delta * delta) as u64;
        }
        prev_res[x] = res;
        left_res = res;
    }
    (tile_px_err, tile_wt, edge_err, left_res)
}

#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
#[inline]
unsafe fn score_precomputed_tile16_wasm(
    errs: &[u32],
    ress: &[i32],
    weights: &[u8],
    prev_res: &mut [i32],
    left_res: i32,
    is_first_tile: bool,
) -> (u64, u64, u64, i32) {
    use core::arch::wasm32::*;
    debug_assert!(
        errs.len() == 16 && ress.len() == 16 && weights.len() == 16 && prev_res.len() == 16
    );

    unsafe {
        let err_ptr = errs.as_ptr().cast::<v128>();
        let res_ptr = ress.as_ptr().cast::<v128>();
        let prev_ptr = prev_res.as_mut_ptr().cast::<v128>();
        let w_u8 = v128_load(weights.as_ptr().cast::<v128>());
        let w16_lo = u16x8_extend_low_u8x16(w_u8);
        let w16_hi = u16x8_extend_high_u8x16(w_u8);
        let w_groups = [
            i32x4_extend_low_i16x8(w16_lo),
            i32x4_extend_high_i16x8(w16_lo),
            i32x4_extend_low_i16x8(w16_hi),
            i32x4_extend_high_i16x8(w16_hi),
        ];

        let mut acc_px = i32x4_splat(0);
        let mut acc_wt = i32x4_splat(0);
        let mut acc_edge = i32x4_splat(0);
        let mut left_vec = i32x4_splat(left_res);

        for (group, &w) in w_groups.iter().enumerate() {
            let e = v128_load(err_ptr.add(group));
            let dy = v128_load(res_ptr.add(group));
            acc_px = i32x4_add(acc_px, e);
            acc_wt = i32x4_add(acc_wt, w);

            let prev4 = v128_load(prev_ptr.add(group));
            let up_d = i32x4_sub(dy, prev4);
            let up_e = i32x4_mul(w, i32x4_mul(up_d, up_d));
            v128_store(prev_ptr.add(group), dy);

            let left_prev = i32x4_shuffle::<7, 0, 1, 2>(dy, left_vec);
            let left_d = i32x4_sub(dy, left_prev);
            let lw = if is_first_tile && group == 0 {
                i32x4_replace_lane::<0>(w, 0)
            } else {
                w
            };
            let left_e = i32x4_mul(lw, i32x4_mul(left_d, left_d));
            acc_edge = i32x4_add(acc_edge, i32x4_add(up_e, left_e));
            left_vec = dy;
        }

        #[inline(always)]
        fn sum4(v: v128) -> u64 {
            u64::from(u32x4_extract_lane::<0>(v))
                + u64::from(u32x4_extract_lane::<1>(v))
                + u64::from(u32x4_extract_lane::<2>(v))
                + u64::from(u32x4_extract_lane::<3>(v))
        }

        (
            sum4(acc_px),
            sum4(acc_wt),
            sum4(acc_edge),
            i32x4_extract_lane::<3>(left_vec),
        )
    }
}
