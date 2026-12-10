//! Fuse the unchanged black/gray/white proxy scores into one pixel traversal.
//! All three backgrounds retain separate integer accumulators and hard bounds.
use super::{Analysis, Score, color};
use crate::{Error, quality::Limits};
use image::{GrayImage, RgbImage};

pub(crate) struct TransparentScorer<'a> {
    analysis: &'a Analysis,
    alpha: &'a GrayImage,
    limits: Option<Limits>,
    w: usize,
    h: usize,
    tile_width: usize,
    tiles: Vec<([u64; 3], u64)>,
    pixel_error: [u64; 3],
    edge_error: [u64; 3],
    total_weight: u64,
    final_weight: u64,
    previous_row: Vec<[i32; 3]>,
    left: [i32; 3],
    x: usize,
    y: usize,
}

impl<'a> TransparentScorer<'a> {
    pub(crate) fn new(
        analysis: &'a Analysis,
        alpha: &'a GrayImage,
        limits: Option<Limits>,
    ) -> Self {
        let (w, h) = (
            analysis.dimensions.0 as usize,
            analysis.dimensions.1 as usize,
        );
        let tile_width = w.div_ceil(16);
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
        Self {
            analysis,
            alpha,
            limits,
            w,
            h,
            tile_width,
            tiles: vec![([0u64; 3], 0u64); tile_width * h.div_ceil(16)],
            pixel_error: [0; 3],
            edge_error: [0; 3],
            total_weight: 0,
            final_weight,
            previous_row: vec![[0; 3]; w],
            left: [0; 3],
            x: 0,
            y: 0,
        }
    }

    #[inline]
    pub(crate) fn push_rgb(&mut self, rgb: [u8; 3]) -> bool {
        let x = self.x;
        let y = self.y;
        let i = y * self.w + x;
        let a = i32::from(self.alpha.as_raw()[i]);
        let reference = self.analysis.colors.at(i);
        let c = color(rgb);
        // Chroma composition is background-independent in the frozen
        // integer proxy. Preserve signed division toward zero exactly.
        let co = i64::from(reference[1] * a / 255 - c[1] * a / 255);
        let cg = i64::from(reference[2] * a / 255 - c[2] * a / 255);
        let chroma_error = (co * co + cg * cg) as u64;
        let ref_numerator = reference[0] * a + 127;
        let c_numerator = c[0] * a + 127;
        let black_ref = ref_numerator / 255;
        let black_c = c_numerator / 255;
        let gray_offset = 128 * (255 - a);
        // White adds the exact integer 255-a to black on BOTH sides.
        let residual = [
            black_ref - black_c,
            (ref_numerator + gray_offset) / 255 - (c_numerator + gray_offset) / 255,
            (black_ref + 255 - a) - (black_c + 255 - a),
        ];
        let weight = u64::from(self.analysis.weights[i]);
        self.total_weight += weight;
        let tile = &mut self.tiles[(y / 16) * self.tile_width + x / 16];
        tile.1 += weight;
        let prev = &mut self.previous_row[x];
        for (b, &delta) in residual.iter().enumerate() {
            let d = i64::from(delta);
            let error = weight * ((4 * d * d) as u64 + chroma_error);
            self.pixel_error[b] += error;
            tile.0[b] += error;
            if x > 0 {
                let edge = i64::from(delta - self.left[b]);
                self.edge_error[b] += weight * (edge * edge) as u64;
            }
            if y > 0 {
                let edge = i64::from(delta - prev[b]);
                self.edge_error[b] += weight * (edge * edge) as u64;
            }
        }
        *prev = residual;
        self.left = residual;

        if x + 1 < self.w {
            self.x = x + 1;
            return true;
        }
        self.x = 0;
        self.left = [0; 3];
        if let Some(limits) = self.limits {
            if self.pixel_error.iter().zip(self.edge_error).any(|(&p, e)| {
                p as f64 / self.final_weight as f64 > limits.pixel
                    || e as f64 / self.final_weight as f64 > limits.edge
            }) {
                return false;
            }
            if (y + 1).is_multiple_of(16) || y + 1 == self.h {
                let start = (y / 16) * self.tile_width;
                if self.tiles[start..start + self.tile_width]
                    .iter()
                    .any(|(errors, w)| {
                        errors
                            .iter()
                            .any(|&e| e as f64 / (*w).max(1) as f64 > limits.tile)
                    })
                {
                    return false;
                }
            }
        }
        self.y = y + 1;
        true
    }

    pub(crate) fn finish(self) -> Option<Score> {
        let mut score = Score {
            weighted_pixel_error: 0.0,
            weighted_edge_error: 0.0,
            worst_tile_error: 0.0,
            loss: 0.0,
        };
        for (b, (&p, &e)) in self.pixel_error.iter().zip(&self.edge_error).enumerate() {
            score.weighted_pixel_error = score
                .weighted_pixel_error
                .max(p as f64 / self.total_weight.max(1) as f64);
            score.weighted_edge_error = score
                .weighted_edge_error
                .max(e as f64 / self.total_weight.max(1) as f64);
            let worst = self
                .tiles
                .iter()
                .map(|(errors, weight)| errors[b] as f64 / (*weight).max(1) as f64)
                .fold(0.0, f64::max);
            score.worst_tile_error = score.worst_tile_error.max(worst);
        }
        score.loss = score.weighted_pixel_error
            + 2.0 * score.weighted_edge_error
            + 0.1 * score.worst_tile_error;
        Some(score).filter(|s| self.limits.is_none_or(|l| l.accepts(s)))
    }
}

impl Analysis {
    pub(super) fn score_transparent_fused(
        &self,
        candidate: &RgbImage,
        limits: Option<Limits>,
    ) -> Result<Option<Score>, Error> {
        if candidate.dimensions() != self.dimensions {
            return Err(Error::Argument("score dimensions differ from analysis"));
        }
        let Some(alpha) = &self.alpha else {
            return self.score_on_background(candidate, 0, limits);
        };
        let mut scorer = TransparentScorer::new(self, alpha, limits);
        for pixel in candidate.pixels() {
            if !scorer.push_rgb(pixel.0) {
                return Ok(None);
            }
        }
        Ok(scorer.finish())
    }
}
