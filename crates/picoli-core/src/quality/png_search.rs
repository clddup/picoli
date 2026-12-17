//! One palette size: map colors, search coherence, then estimate the encoding cost.
use super::{
    Analysis, Candidate, Error, Limits, Parameters, Reference, Score, palette, predictive,
};
use crate::{analysis::opaque::OpaqueContext, palette_refit};
mod arc;

struct FastTrial {
    fast_bytes: usize,
    id: String,
    coherence: u32,
    exact: bool,
    indices: Vec<u8>,
    ordered_palette: Option<Vec<[u8; 3]>>,
    refit_tiles: Vec<(u64, u64)>,
    order: &'static str,
    sample_filter: &'static str,
    reconstructed: Option<image::RgbImage>,
    score: Score,
}

impl FastTrial {
    fn estimate(
        &self,
        reference: &Reference,
        analysis: &Analysis,
        palette: &[[u8; 3]],
        deferred: bool,
        use_strip: bool,
    ) -> Result<usize, Error> {
        if deferred {
            let arranged = self.ordered_palette.as_deref().unwrap_or(palette);
            palette::final_indexed_preview_price(
                &self.indices,
                arranged,
                reference.pixels.width(),
                reference.pixels.height(),
                analysis.memory_budget_bytes,
            )
        } else if use_strip {
            Ok(self
                .fast_bytes
                .saturating_mul(reference.pixels.height() as usize)
                .div_ceil(128))
        } else {
            Ok(self.fast_bytes)
        }
    }
}

pub(super) struct PreparedPalette {
    trial: FastTrial,
    palette: Vec<[u8; 3]>,
    pub(super) estimated_bytes: usize,
    pub(super) deferred: bool,
}

impl PreparedPalette {
    #[cfg(test)]
    pub(super) fn score(&self) -> &Score {
        &self.trial.score
    }

    pub(super) fn encode(
        self,
        reference: &Reference,
        analysis: &Analysis,
    ) -> Result<Candidate, Error> {
        encode_png_palette_trial(reference, analysis, self.trial, &self.palette)
    }

    pub(super) fn refit(
        &mut self,
        reference: &Reference,
        analysis: &Analysis,
        limits: Limits,
    ) -> Option<palette_refit::Prepared> {
        let trial = &mut self.trial;
        if trial.refit_tiles.is_empty() {
            return None;
        }
        let colors = trial.ordered_palette.as_deref().unwrap_or(&self.palette);
        let mut stats = palette_refit::Statistics::new(colors.len());
        stats.set_tiles(std::mem::take(&mut trial.refit_tiles));
        for (i, &label) in trial.indices.iter().enumerate() {
            stats.record(label, i, reference, analysis);
        }
        palette_refit::prepare(
            stats,
            &trial.indices,
            colors,
            analysis,
            limits,
            &trial.score,
        )
    }
}

pub(super) fn probe(
    reference: &Reference,
    analysis: &Analysis,
    hist: &palette::Histogram,
    colors: usize,
    limits: Limits,
    defer_encoding: bool,
) -> Result<Option<PreparedPalette>, Error> {
    if !(2..=256).contains(&colors) {
        return Err(Error::Argument("palette size must be 2..=256"));
    }
    let palette = palette::train_from_histogram(hist, colors);
    let opaque = if reference.alpha.is_none() {
        OpaqueContext::new(analysis, limits)
            .map(|context| context.with_tiles(defer_encoding && palette.len() >= 17))
    } else {
        None
    };
    let pixels = reference.pixels.width() as usize * reference.pixels.height() as usize;
    let use_strip =
        reference.alpha.is_none() && pixels >= 1_048_576 && reference.pixels.height() >= 192;
    let exact = palette.len() >= 64 || hist.protects_light_detail();
    let mut mapper = palette::Mapper::with_histogram(reference, hist, &palette, exact);
    mapper.set_neighbor_ceiling(limits.pixel * 7.0);

    let mut search = PaletteSearch {
        reference,
        analysis,
        hist,
        limits,
        colors,
        palette: &palette,
        opaque,
        mapper,
        exact,
        use_strip,
        zero_nearest: None,
    };
    let Some(trial) = search.best_trial()? else {
        return Ok(None);
    };
    let deferred = defer_encoding && trial.sample_filter != "auto";
    let estimated_bytes = trial.estimate(reference, analysis, &palette, deferred, use_strip)?;
    Ok(Some(PreparedPalette {
        trial,
        palette,
        estimated_bytes,
        deferred,
    }))
}

struct PaletteSearch<'a> {
    reference: &'a Reference,
    analysis: &'a Analysis,
    hist: &'a palette::Histogram,
    limits: Limits,
    colors: usize,
    palette: &'a [[u8; 3]],
    opaque: Option<OpaqueContext<'a>>,
    mapper: palette::Mapper<'a>,
    exact: bool,
    use_strip: bool,
    zero_nearest: Option<(Vec<u8>, Vec<u32>)>,
}

impl PaletteSearch<'_> {
    fn best_trial(&mut self) -> Result<Option<FastTrial>, Error> {
        if self.hist.protects_light_detail() {
            // Keep the nearest-only fallback when spatial mapping exceeds the limits.
            let coherence = (self.limits.pixel * 16.0).min(8192.0) as u32;
            let trial = self.evaluate(coherence, None)?;
            if trial.is_none() && coherence > 0 {
                return self.evaluate(0, None);
            }
            return Ok(trial);
        }
        let Some(mut best_trial) = self.evaluate(0, None)? else {
            return Ok(None);
        };

        if self.palette.len() > 1 {
            // Existing bounded coarse search is unchanged for other images.
            const GRID: [u32; 6] = [64, 256, 1024, 2048, 4096, 8192];
            let mut low = 0usize;
            let mut high = GRID.len();
            while low < high {
                let mid = (low + high) / 2;
                if let Some(trial) = self.evaluate(GRID[mid], Some(&best_trial))? {
                    if (trial.fast_bytes, &trial.id) < (best_trial.fast_bytes, &best_trial.id) {
                        best_trial = trial;
                    }
                    low = mid + 1;
                } else {
                    high = mid;
                }
            }
        }

        self.polish(&mut best_trial);
        Ok(Some(best_trial))
    }

    fn polish(&self, best_trial: &mut FastTrial) {
        let reference = self.reference;
        let pixels = reference.pixels.width() as usize * reference.pixels.height() as usize;
        let limits = self.limits;
        // 256 colors is always the first probe, independent of the batch size.
        if best_trial.fast_bytes > pixels / 5
            && best_trial.coherence <= 64
            && self.exact
            && self.colors == 256
            && (131072..=1048576).contains(&pixels)
            && (36.0..=96.0).contains(&limits.pixel)
            && best_trial.score.weighted_edge_error >= 8.0
            && self.hist.bin_count() > 256
            && reference.alpha.is_none()
            && reference.pixels.width() >= 128
            && reference.pixels.height() >= 128
            && !predictive::has_flat_runs(
                reference.pixels.as_raw(),
                reference.pixels.width() as usize,
            )
            && !predictive::grid::has_ramp(&reference.pixels)
            && let Some((nearest, _)) = self.zero_nearest.as_ref()
        {
            arc::polish(
                best_trial,
                nearest,
                reference,
                self.analysis,
                self.palette,
                limits,
            );
        }
    }

    fn map_pixels(&mut self, coherence: u32) -> Option<(Vec<u8>, Option<image::RgbImage>, Score)> {
        let reference = self.reference;
        let analysis = self.analysis;
        let exact = self.exact;
        let mapper = &mut self.mapper;
        if let Some(context) = &self.opaque {
            let nearest_ref = if exact && coherence > 0 {
                self.zero_nearest
                    .as_ref()
                    .map(|(indices, dists)| (indices.as_slice(), dists.as_slice()))
            } else {
                None
            };
            let save_zero = exact && coherence == 0 && !self.hist.protects_light_detail();
            let (indices, zero_dists, score) = mapper.map_scored_indices_cached(
                reference,
                analysis,
                coherence,
                nearest_ref,
                save_zero,
                context,
            )?;
            if save_zero && let Some(dists) = zero_dists {
                self.zero_nearest = Some((indices.clone(), dists));
            }
            Some((indices, None, score))
        } else {
            let (indices, reconstructed, score) =
                mapper.map_transparent_scored(reference, analysis, coherence, self.limits)?;
            Some((indices, Some(reconstructed), score))
        }
    }

    fn evaluate(
        &mut self,
        coherence: u32,
        previous: Option<&FastTrial>,
    ) -> Result<Option<FastTrial>, Error> {
        let reference = self.reference;
        let exact = self.exact;
        let colors = self.colors;
        let Some((mut indices, reconstructed, score)) = self.map_pixels(coherence) else {
            return Ok(None);
        };
        let (ordered_palette, order, sample_filter) = if self.hist.protects_light_detail() {
            let (arranged, order, filter) = crate::reorder::prepare_opaque_order(
                &mut indices,
                self.palette,
                reference.pixels.width(),
                reference.pixels.height(),
            )?;
            (Some(arranged), order, filter)
        } else {
            (None, "as_generated", "auto")
        };
        let refit_tiles = self.mapper.take_refit_tiles();

        let fast_bytes = self.price(&indices, reconstructed.as_ref(), previous)?;
        let id = if exact {
            format!("png-exact-{colors}-coherence-{coherence}")
        } else {
            format!("png-{colors}-coherence-{coherence}")
        };
        Ok(Some(FastTrial {
            fast_bytes,
            id,
            coherence,
            exact,
            indices,
            ordered_palette,
            refit_tiles,
            order,
            sample_filter,
            reconstructed,
            score,
        }))
    }

    fn price(
        &self,
        indices: &[u8],
        reconstructed: Option<&image::RgbImage>,
        previous: Option<&FastTrial>,
    ) -> Result<usize, Error> {
        if self.hist.protects_light_detail() {
            return Ok(0);
        }
        // Transparent inputs can have different indices but identical encoded RGB.
        if let Some(old) = previous.filter(|old| match (reconstructed, &old.reconstructed) {
            (Some(a), Some(b)) => a == b,
            (None, None) => indices == old.indices,
            _ => false,
        }) {
            return Ok(old.fast_bytes);
        }
        let reference = self.reference;
        if self.use_strip {
            return palette::strip_price_indexed(
                indices,
                self.palette,
                reference.pixels.width(),
                reference.pixels.height(),
            );
        }
        let (data, _) = palette::encode_for_reference_with(
            reference,
            indices,
            self.palette,
            reconstructed,
            true,
        )?;
        Ok(data.len())
    }
}

fn encode_png_palette_trial(
    reference: &Reference,
    analysis: &Analysis,
    trial: FastTrial,
    palette: &[[u8; 3]],
) -> Result<Candidate, Error> {
    let arc = trial.ordered_palette.is_some() && trial.order == "as_generated";
    let arranged = trial.ordered_palette.as_deref().unwrap_or(palette);
    let mut packed_info = None;
    let (data, filter) = if trial.sample_filter != "auto" {
        let filtered_size = trial
            .indices
            .len()
            .saturating_add(reference.pixels.height() as usize);
        if (filtered_size as u64) <= analysis.memory_budget_bytes / 4 {
            let level = if filtered_size <= 512 * 1024 { 12 } else { 10 };
            let (data, zlib_bytes) = palette::encode_fixed_indexed_libdeflate(
                &trial.indices,
                arranged,
                reference.pixels.width(),
                reference.pixels.height(),
                trial.sample_filter,
                level,
            )?;
            let policy = if level == 10 {
                "libdeflate10_v1"
            } else {
                "libdeflate12_v1"
            };
            packed_info = Some((policy, zlib_bytes));
            (data, trial.sample_filter)
        } else {
            palette::encode_fixed_indexed(
                &trial.indices,
                arranged,
                reference.pixels.width(),
                reference.pixels.height(),
                trial.sample_filter,
            )?
        }
    } else {
        palette::encode_for_reference_with(
            reference,
            &trial.indices,
            arranged,
            trial.reconstructed.as_ref(),
            false,
        )?
    };
    Ok(Candidate {
        id: if packed_info.is_some() {
            format!("{}-direct-packed", trial.id)
        } else {
            trial.id
        },
        parameters: if let Some((policy, zlib_bytes)) = packed_info {
            Parameters::PngDeflatePacked { policy, zlib_bytes }
        } else {
            Parameters::Png {
                colors: palette.len(),
                coherence: trial.coherence,
                filter,
                mapping: if arc {
                    "spatial_refit"
                } else if trial.exact {
                    "exact_cell_bounds"
                } else {
                    "cell_two_nearest"
                },
                palette_order: trial.order,
            }
        },
        bytes: data.len(),
        data,
        score: trial.score,
    })
}
